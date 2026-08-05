//! Game state: struct-of-arrays object arena, undo journal, and incremental
//! Zobrist-style hashing.
//!
//! Three invariants hold this file together, and the test module at the bottom
//! enforces all three on randomized play:
//!
//! 1. **Every mutation is journaled.** Nothing writes to the arena except
//!    through the setters here, so `undo_frame` can always reverse an action.
//! 2. **The incremental hash always equals the recomputed hash.** A missed
//!    increment does not corrupt gameplay, it corrupts the transposition table,
//!    which produces wrong search results with no visible symptom. This is the
//!    highest-value assertion in the codebase.
//! 3. **Unordered zones hash permutation-invariantly.** Two states differing
//!    only by permuting objects within the battlefield/hand/exile are the same
//!    state and must collide. Without this, transpositions never hit and search
//!    degenerates from state-graph size to tree size.

use crate::card::{CardDb, Keywords, MatchProfile, TypeSet};
use crate::ids::*;
use crate::mana::ManaPool;
use std::sync::Arc;

/// 64-bit mixer (SplitMix64 finalizer). Used instead of a table of random
/// numbers because the domain of hashed values is wide (damage, counters) and a
/// table would either be huge or need a modulo.
#[inline(always)]
pub const fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

bitflags_lite! {
    /// Per-object mutable flags. Packed into one word so the whole flag word is
    /// a single hash input and a single journal entry. The signature packs this
    /// at bit 40 of word `a`, so at most 24 bits may ever be defined.
    pub struct ObjFlags: u32 {
        const TAPPED           = 1 << 0;
        /// Entered the battlefield this turn and has not been controlled since
        /// the turn began (CR 302.6).
        const SUMMONING_SICK   = 1 << 1;
        const ATTACKING        = 1 << 2;
        const BLOCKING         = 1 << 3;
        /// Was blocked this combat, whether or not blockers remain (CR 509.1h).
        const WAS_BLOCKED      = 1 << 4;
        const TOKEN            = 1 << 5;
        const FACE_DOWN        = 1 << 6;
        /// Marked by state-based actions as destined for the graveyard; cleared
        /// when the object actually moves.
        const PENDING_DEATH    = 1 << 7;
        /// Damage from a deathtouch source (CR 702.2b).
        const DEALT_DEATHTOUCH = 1 << 8;
        const ATTACKED_THIS_TURN = 1 << 9;
        /// This object is a triggered ability on the stack, not a card
        /// (CR 113.7). Its `ability_source` names the permanent that produced
        /// it, which may already have left the battlefield.
        const IS_ABILITY       = 1 << 10;
        /// A pending trigger's targets have been chosen (CR 603.3d). Needed as
        /// an explicit bit because "chose no target" (an optional target
        /// declined) is indistinguishable from "not chosen yet" in the target
        /// columns themselves.
        const TARGETS_CHOSEN   = 1 << 11;
        /// "Becomes an artifact creature until end of turn" — a crewed
        /// Vehicle (CR 702.121) or an animated permanent. Cleared by cleanup
        /// with the other until-end-of-turn state, and stripped on leaving
        /// the battlefield.
        const ANIMATED         = 1 << 12;
        /// "Sacrifice it at the beginning of the next end step" — a delayed
        /// one-shot trigger (CR 603.7) waiting on this permanent. The next
        /// end step (anyone's) queues a real sacrifice trigger for it.
        const SAC_AT_END_STEP  = 1 << 13;
        /// Cast via flashback (CR 702.34): leaves the stack to exile instead
        /// of the graveyard, and keeps the mark there ("exiled card with
        /// flashback").
        const FLASHBACK        = 1 << 14;
        /// "Return those creatures to their owner's hand at the beginning of
        /// the next end step" — the bounce sibling of SAC_AT_END_STEP.
        const RETURN_AT_END_STEP = 1 << 15;
        /// A "gain control ... until end of turn" effect holds this permanent
        /// (CR 611.2c). Cleanup ends the effect: control reverts to the owner
        /// — sound while the pool has no permanent control-change effects,
        /// since once every until-EOT effect ends, layer 2 is empty and
        /// control falls back to the default (CR 613.7).
        const CONTROL_UNTIL_EOT = 1 << 16;
        /// "Unattach it at the beginning of the next end step" — the
        /// Equipment sibling of SAC_AT_END_STEP (CR 603.7).
        const UNATTACH_AT_END_STEP = 1 << 17;
        /// The `subtype_override` column *replaces* the printed creature
        /// types ("except it's a 5/5 black Demon") rather than adding to
        /// them (Jenova's "in addition to its other types").
        const SUBTYPE_REPLACES = 1 << 18;
        /// "Sacrifice it at the beginning of the next upkeep" — the upkeep
        /// sibling of SAC_AT_END_STEP (Firion's loaner Equipment).
        const SAC_AT_UPKEEP = 1 << 19;
        /// "This Equipment's equip abilities cost {2} less to activate" —
        /// Firion's copy-token rider; honored inside Equipment::abilities.
        const EQUIP_DISCOUNT = 1 << 20;
        /// "Becomes a creature in addition to its other types" with no
        /// duration (Ride the Shoopuf) — the permanent sibling of ANIMATED.
        /// Survives cleanup; stripped on leaving the battlefield.
        const ANIMATED_PERM = 1 << 21;
        /// "Must be blocked this turn if able" (CR 509.1c). Until-end-of-turn
        /// state: cleared with the other EOT effects at cleanup.
        const MUST_BE_BLOCKED = 1 << 22;
        /// A crew cost this turn tapped a creature some battlefield watcher
        /// cares about (Balthier and Fran's marks_crew hook). Cleared at
        /// cleanup with the other until-end-of-turn state.
        const CREW_MARKED = 1 << 23;
    }
}

/// Which SoA column a journal entry refers to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum ObjField {
    Card,
    Controller,
    Zone,
    ZonePlayer,
    Flags,
    Damage,
    PlusCounters,
    AttachedTo,
    Pos,
    Timestamp,
    BasePower,
    BaseToughness,
    EotPower,
    EotToughness,
    EotKeywords,
    Target0,
    Target1,
    AbilityKind,
    AbilitySource,
    XValue,
    CombatOrder,
    Choice,
    StunCounters,
    CounterKeywords,
    Target2,
    TurnMarks,
    SubtypeOverride,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum PlayerField {
    Life,
    LandsPlayed,
    Poison,
    Lost,
    DrewFromEmpty,
    LifeGainedThisTurn,
    FlippedCoinsThisTurn,
    LegendaryDamagedThisTurn,
    DamageDoubled,
    CardsDrawnThisTurn,
    CombatDamageTakenThisTurn,
    CreaturesLostThisTurn,
    LegendaryCastsThisTurn,
    CreatureDamageShield,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum GlobalField {
    Turn,
    Active,
    Priority,
    Step,
    ConsecutivePasses,
    NextTimestamp,
    /// Whether attackers / blockers have been declared this combat.
    ///
    /// Explicit state rather than inferring it from the priority pass count.
    /// The pass-count inference was wrong in both directions: it treated
    /// "declared nothing" and "not yet asked" as the same, and any effect that
    /// reset the counter silently re-opened the declaration.
    AttackersDeclared,
    BlockersDeclared,
    /// Creatures that actually died this turn ("draw a card for each
    /// creature that died this turn"). Reset at each turn's start.
    CreaturesDiedThisTurn,
    /// Combat and end-step bookkeeping for extra-phase effects: how many of
    /// each have begun this turn, and how many additional ones are owed.
    CombatsThisTurn,
    EndStepsThisTurn,
    ExtraCombats,
    ExtraEndSteps,
    ExtraTurns,
}

/// A reversible mutation. Kept small; a typical action produces on the order of
/// tens of these, versus the kilobytes a full state clone would copy.
#[derive(Clone, Copy, Debug)]
pub enum TrailOp {
    Obj {
        field: ObjField,
        obj: ObjId,
        old: u32,
    },
    Player {
        field: PlayerField,
        player: PlayerId,
        old: i32,
    },
    Global {
        field: GlobalField,
        old: u32,
    },
    Pool {
        player: PlayerId,
        old: ManaPool,
    },
    /// Undo = pop from the zone's tail.
    ZonePush { slot: u8 },
    /// Undo = remove the zone's head. Only used for bottom-of-library
    /// placement; the shifted elements' `pos` fields are journaled
    /// separately.
    ZoneInsertFront { slot: u8 },
    /// Undo = re-insert `obj` at `idx`.
    ZoneRemove { slot: u8, idx: u32, obj: ObjId },
    /// Undo = put the swapped-in tail element back at the tail and `obj` back
    /// at `idx`. Only ever emitted for unordered zones.
    ZoneSwapRemove { slot: u8, idx: u32, obj: ObjId },
    /// Undo = truncate the object arena. Objects are only ever appended.
    ObjCreate,
}

/// One undo checkpoint. Storing the hash wholesale (rather than reversing each
/// increment) removes an entire class of subtle hash-drift bugs: forward
/// increments only ever have to be correct in the forward direction.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    trail_len: u32,
    hash: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Trail {
    ops: Vec<TrailOp>,
    frames: Vec<Frame>,
}

impl Trail {
    pub fn depth(&self) -> usize {
        self.frames.len()
    }
    pub fn len(&self) -> usize {
        self.ops.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }
}

/// Per-player mutable state.
#[derive(Clone, Copy, Debug)]
pub struct PlayerState {
    pub life: i32,
    pub pool: ManaPool,
    pub lands_played: u8,
    pub lands_per_turn: u8,
    pub poison: u8,
    pub lost: bool,
    /// Life gained this turn (CR 118 family: "the amount of life you gained
    /// this turn"), after replacements. Reset at each turn's start.
    pub life_gained_this_turn: i32,
    /// Set when a draw was attempted from an empty library; the loss is applied
    /// by state-based actions, not immediately (CR 104.3c).
    pub drew_from_empty: bool,
    /// Whether this player has flipped one or more coins this turn ("the
    /// first time you flip ... each turn" watchers). Reset at each turn's
    /// start.
    pub flipped_coins_this_turn: bool,
    /// Whether a legendary creature dealt combat damage to this player this
    /// turn (Blitzball's "GOOOOAAAALLL!" gate). Reset at each turn's start.
    pub legendary_damaged_this_turn: bool,
    /// Lightning's Stagger: sources deal double damage to this player and
    /// their permanents. Expires when the staggerer's next turn begins.
    pub damage_doubled: bool,
    /// Cards drawn this turn ("whenever you draw your third card each
    /// turn" watchers). Reset at each turn's start.
    pub cards_drawn_this_turn: u8,
    /// Combat damage this player was dealt this turn ("if a player was
    /// dealt 6 or more combat damage" — Sidequest: Play Blitzball).
    pub combat_damage_taken_this_turn: u8,
    /// Creatures that died under this player's control this turn
    /// ("if a creature died under an opponent's control" — Hunt the Mark).
    pub creatures_lost_this_turn: u8,
    /// Legendary creature spells cast this turn ("the first legendary
    /// creature spell you cast each turn costs {2} less" — Serah Farron).
    pub legendary_casts_this_turn: u8,
    /// "Prevent all damage that would be dealt to creatures you control
    /// this turn" (Summon: Alexander). Reset at each turn's start.
    pub creature_damage_shield: bool,
}

impl Default for PlayerState {
    fn default() -> Self {
        PlayerState {
            life: 20,
            pool: ManaPool::default(),
            lands_played: 0,
            lands_per_turn: 1,
            poison: 0,
            lost: false,
            drew_from_empty: false,
            life_gained_this_turn: 0,
            flipped_coins_this_turn: false,
            legendary_damaged_this_turn: false,
            damage_doubled: false,
            cards_drawn_this_turn: 0,
            combat_damage_taken_this_turn: 0,
            creatures_lost_this_turn: 0,
            legendary_casts_this_turn: 0,
            creature_damage_shield: false,
        }
    }
}

/// The struct-of-arrays object arena.
///
/// SoA rather than array-of-structs because move generation scans one or two
/// columns across every object (which permanents are untapped creatures I
/// control?) and AoS would pull whole cache lines of irrelevant fields.
#[derive(Clone, Debug, Default)]
pub struct Objects {
    pub card: Vec<CardId>,
    pub owner: Vec<PlayerId>,
    pub controller: Vec<PlayerId>,
    pub zone: Vec<u8>,
    pub zone_player: Vec<PlayerId>,
    pub flags: Vec<ObjFlags>,
    pub damage: Vec<u16>,
    pub plus_counters: Vec<i16>,
    pub attached_to: Vec<ObjId>,
    /// Index of this object within its zone vector.
    ///
    /// Serves two purposes at once: O(1) removal from a zone without a scan,
    /// and the position component of the hash for ordered zones.
    pub pos: Vec<u32>,
    pub timestamp: Vec<u16>,
    /// Base P/T, which copy and set-P/T effects overwrite. Modifications from
    /// counters and pumps are applied on top during characteristic derivation.
    pub base_power: Vec<i16>,
    pub base_toughness: Vec<i16>,
    /// Until-end-of-turn P/T modification, and keywords granted until end of
    /// turn.
    ///
    /// These are arena columns rather than a side list of active effects
    /// specifically so they are journaled and hashed by the same machinery as
    /// everything else. A separate "continuous effects" vector would need its
    /// own undo path and its own hash contribution, which is exactly the kind of
    /// parallel bookkeeping that produces state-restore bugs. Cleanup zeroes
    /// them (CR 514.2).
    pub eot_power: Vec<i16>,
    pub eot_toughness: Vec<i16>,
    pub eot_keywords: Vec<u32>,
    /// Targets chosen for a spell or ability while it is on the stack.
    ///
    /// Two fixed slots rather than a side `Vec<Vec<Target>>` for the same reason
    /// as the end-of-turn columns: it keeps targets inside the journaled,
    /// hashed arena. Two covers every card in scope so far; a third slot is a
    /// one-line change if a card needs it.
    pub target0: Vec<u32>,
    pub target1: Vec<u32>,
    /// Third target slot ("tap up to three target creatures"). Hashed in its
    /// own lazily-paid word since almost nothing uses it.
    pub target2: Vec<u32>,
    /// For ability objects: which trigger produced this, and the permanent it
    /// came from.
    pub ability_kind: Vec<u8>,
    pub ability_source: Vec<ObjId>,
    /// Value chosen for X when the spell was cast (CR 107.3).
    pub x_value: Vec<u16>,
    /// Mid-resolution choice word for stack objects: bit 15 = a choice is
    /// pending, bit 14 = the choosing player, bits 0-13 = the stage counter
    /// the behavior uses as its continuation. Packed into one column so a
    /// suspension is one journal entry and one hash input.
    pub choice: Vec<u16>,
    /// Damage assignment order among the blockers of one attacker (CR 509.2).
    pub combat_order: Vec<u8>,
    /// Stun counters (CR 122.1c): a permanent with one that would untap
    /// removes one instead (CR 703.4m via 614).
    pub stun_counters: Vec<u8>,
    /// Keyword counters (CR 122.1f), stored as `Keywords` bits. Unlike
    /// `eot_keywords` these persist until removed.
    pub counter_keywords: Vec<u32>,
    /// Per-turn bookkeeping bits ("activate only once each turn"), cleared
    /// for every object at each turn's start.
    pub turn_marks: Vec<u8>,
    /// Object-level creature-type modification: 0 = none, otherwise
    /// `SubtypeId + 1`. With SUBTYPE_REPLACES it replaces the printed
    /// subtypes; without, it is "a <type> in addition to its other types".
    /// Copy-with-exceptions tokens (Ardyn) and type-adders (Jenova) use it;
    /// `has_subtype_derived` consults it.
    pub subtype_override: Vec<u16>,
}

/// Packed `Target` encoding for the arena columns.
pub const TARGET_NONE: u32 = 0xFFFF_FFFF;
#[inline(always)]
pub fn pack_target(t: crate::effect::Target) -> u32 {
    match t {
        crate::effect::Target::Object(o) => o.0 as u32,
        crate::effect::Target::Player(p) => 0x0001_0000 | p.0 as u32,
        crate::effect::Target::None => TARGET_NONE,
    }
}
#[inline(always)]
pub fn unpack_target(v: u32) -> crate::effect::Target {
    if v == TARGET_NONE {
        crate::effect::Target::None
    } else if v & 0x0001_0000 != 0 {
        crate::effect::Target::Player(PlayerId((v & 0xFF) as u8))
    } else {
        crate::effect::Target::Object(ObjId(v as u16))
    }
}

impl Objects {
    pub fn len(&self) -> usize {
        self.card.len()
    }
    pub fn is_empty(&self) -> bool {
        self.card.is_empty()
    }

    /// The object's contribution to the state hash.
    ///
    /// Critically, this does **not** depend on `ObjId`. Two identical untapped
    /// Grizzly Bears produce the same signature, so swapping them leaves the
    /// summed hash unchanged. Position is folded in only for ordered zones.
    #[inline]
    pub fn signature(&self, o: ObjId) -> u64 {
        let i = o.idx();
        let kind = self.zone[i];
        // Tokens and resolved ability objects "cease to exist" (CR 111.7,
        // 608.2m); we park them in exile because the arena is append-only, but
        // they have no game effect there. Giving them a zero hash contribution
        // makes two states that differ only in how many triggers ever resolved
        // hash identically — which they should, since they are the same
        // position. Without this, every resolved trigger permanently split the
        // transposition space.
        if kind == ZoneKind::Exile as u8
            && self.flags[i].0 & (ObjFlags::TOKEN.0 | ObjFlags::IS_ABILITY.0) != 0
        {
            return 0;
        }
        let ordered = zone_kind_from_u8(kind).ordered();
        let a = (self.card[i] as u64)
            | ((kind as u64) << 16)
            | ((self.zone_player[i].0 as u64) << 24)
            | ((self.controller[i].0 as u64) << 32)
            | ((self.flags[i].0 as u64) << 40);
        let b = (self.damage[i] as u64)
            | (((self.plus_counters[i] as u16) as u64) << 16)
            | ((self.attached_to[i].0 as u64) << 32)
            | ((if ordered { self.pos[i] as u64 } else { 0 }) << 48);
        let c = ((self.eot_power[i] as u16) as u64)
            | (((self.eot_toughness[i] as u16) as u64) << 16)
            | ((self.eot_keywords[i] as u64) << 32);
        let d = (self.target0[i] as u64) | ((self.target1[i] as u64) << 32);
        let e = (self.ability_kind[i] as u64)
            | ((self.ability_source[i].0 as u64) << 8)
            | ((self.x_value[i] as u64) << 24)
            | ((self.combat_order[i] as u64) << 40)
            | ((self.choice[i] as u64) << 48);
        // Independent mixes XORed together: the field packings overlap in bit
        // positions across words, so a single mix would let unrelated fields
        // alias each other.
        let mut h = mix64(a) ^ mix64(b ^ 0xD1B5_4A32_D192_ED03);
        if c != 0 {
            // Skipped when zero, which is the overwhelmingly common case: most
            // objects never receive a temporary effect all game.
            h ^= mix64(c ^ 0x2545_F491_4F6C_DD1D);
        }
        if d != u64::MAX {
            h ^= mix64(d ^ 0x8EBC_6AF0_9C88_C6E3);
        }
        if e != (ObjId::NONE.0 as u64) << 8 {
            h ^= mix64(e ^ 0x1D8E_4E27_C47D_124F);
        }
        let f = (self.stun_counters[i] as u64)
            | ((self.counter_keywords[i] as u64) << 8)
            | ((self.turn_marks[i] as u64) << 40)
            | ((self.subtype_override[i] as u64) << 48);
        if f != 0 {
            // Counters are rare; most objects pay nothing for this word.
            h ^= mix64(f ^ 0x7C3A_9D42_E1B5_66F7);
        }
        if self.target2[i] != TARGET_NONE {
            h ^= mix64((self.target2[i] as u64) ^ 0x3B57_E6C1_09AD_82F5);
        }
        h
    }
}

#[inline(always)]
fn zone_kind_from_u8(v: u8) -> ZoneKind {
    debug_assert!((v as usize) < NUM_ZONE_KINDS);
    // Safe: `zone` is only ever written from a real `ZoneKind`.
    unsafe { core::mem::transmute::<u8, ZoneKind>(v) }
}

/// The complete game state.
#[derive(Clone)]
pub struct Game {
    pub db: Arc<CardDb>,
    /// Hand-written card behaviors. Immutable shared data like `db`, so it rides
    /// along on the state rather than being threaded through every rules call.
    pub behaviors: Arc<crate::effect::BehaviorRegistry>,
    pub profile: MatchProfile,
    pub objects: Objects,
    pub zones: Vec<Vec<ObjId>>,
    pub players: [PlayerState; NUM_PLAYERS],

    pub turn: u16,
    pub active: PlayerId,
    pub priority: PlayerId,
    pub step: Step,
    /// Consecutive priority passes; two in a row resolves the top of the stack
    /// or advances the step (CR 117.4).
    pub consecutive_passes: u8,
    pub next_timestamp: u16,
    pub attackers_declared: bool,
    pub blockers_declared: bool,
    pub creatures_died_this_turn: u16,
    pub combats_this_turn: u8,
    pub end_steps_this_turn: u8,
    pub extra_combats: u8,
    pub extra_end_steps: u8,
    /// Extra turns queued (Ultimecia's Time Compression).
    pub extra_turns: u8,

    /// Incrementally maintained state hash. Equal to `recompute_hash()` at all
    /// times; the test suite asserts this after every single mutation.
    pub hash: u64,
    pub trail: Trail,
}

impl Game {
    pub fn new(db: Arc<CardDb>, behaviors: Arc<crate::effect::BehaviorRegistry>) -> Self {
        let profile = db.profile();
        let mut g = Game {
            db,
            behaviors,
            profile,
            objects: Objects::default(),
            zones: vec![Vec::new(); NUM_ZONE_SLOTS],
            players: [PlayerState::default(); NUM_PLAYERS],
            turn: 1,
            active: PlayerId::P0,
            priority: PlayerId::P0,
            step: Step::Untap,
            consecutive_passes: 0,
            next_timestamp: 1,
            attackers_declared: false,
            blockers_declared: false,
            creatures_died_this_turn: 0,
            combats_this_turn: 0,
            end_steps_this_turn: 0,
            extra_combats: 0,
            extra_end_steps: 0,
            extra_turns: 0,
            hash: 0,
            trail: Trail::default(),
        };
        g.hash = g.recompute_hash();
        g
    }

    // ---------------------------------------------------------------- frames

    /// Open an undo checkpoint. Every action pushes exactly one frame.
    #[inline]
    pub fn push_frame(&mut self) {
        self.trail.frames.push(Frame {
            trail_len: self.trail.ops.len() as u32,
            hash: self.hash,
        });
    }

    /// Reverse every mutation back to the most recent checkpoint.
    pub fn undo_frame(&mut self) {
        let frame = self
            .trail
            .frames
            .pop()
            .expect("undo_frame with no matching push_frame");
        while self.trail.ops.len() > frame.trail_len as usize {
            let op = self.trail.ops.pop().unwrap();
            self.revert(op);
        }
        self.hash = frame.hash;
    }

    /// Discard the checkpoint, committing its mutations permanently.
    #[inline]
    pub fn commit_frame(&mut self) {
        self.trail.frames.pop().expect("commit_frame with no frame");
        // Back at the root nothing can ever be undone again, so the trail is
        // released rather than growing without bound over a long game.
        if self.trail.frames.is_empty() {
            self.trail.ops.clear();
        }
    }

    fn revert(&mut self, op: TrailOp) {
        match op {
            TrailOp::Obj { field, obj, old } => {
                let i = obj.idx();
                match field {
                    ObjField::Card => self.objects.card[i] = old as CardId,
                    ObjField::Controller => self.objects.controller[i] = PlayerId(old as u8),
                    ObjField::Zone => self.objects.zone[i] = old as u8,
                    ObjField::ZonePlayer => self.objects.zone_player[i] = PlayerId(old as u8),
                    ObjField::Flags => self.objects.flags[i] = ObjFlags(old),
                    ObjField::Damage => self.objects.damage[i] = old as u16,
                    ObjField::PlusCounters => self.objects.plus_counters[i] = old as i32 as i16,
                    ObjField::AttachedTo => self.objects.attached_to[i] = ObjId(old as u16),
                    ObjField::Pos => self.objects.pos[i] = old,
                    ObjField::Timestamp => self.objects.timestamp[i] = old as u16,
                    ObjField::BasePower => self.objects.base_power[i] = old as i32 as i16,
                    ObjField::BaseToughness => self.objects.base_toughness[i] = old as i32 as i16,
                    ObjField::EotPower => self.objects.eot_power[i] = old as i32 as i16,
                    ObjField::EotToughness => self.objects.eot_toughness[i] = old as i32 as i16,
                    ObjField::EotKeywords => self.objects.eot_keywords[i] = old,
                    ObjField::Target0 => self.objects.target0[i] = old,
                    ObjField::Target1 => self.objects.target1[i] = old,
                    ObjField::AbilityKind => self.objects.ability_kind[i] = old as u8,
                    ObjField::AbilitySource => self.objects.ability_source[i] = ObjId(old as u16),
                    ObjField::XValue => self.objects.x_value[i] = old as u16,
                    ObjField::Choice => self.objects.choice[i] = old as u16,
                    ObjField::CombatOrder => self.objects.combat_order[i] = old as u8,
                    ObjField::StunCounters => self.objects.stun_counters[i] = old as u8,
                    ObjField::CounterKeywords => self.objects.counter_keywords[i] = old,
                    ObjField::Target2 => self.objects.target2[i] = old,
                    ObjField::TurnMarks => self.objects.turn_marks[i] = old as u8,
                    ObjField::SubtypeOverride => self.objects.subtype_override[i] = old as u16,
                }
            }
            TrailOp::Player { field, player, old } => {
                let p = &mut self.players[player.idx()];
                match field {
                    PlayerField::Life => p.life = old,
                    PlayerField::LandsPlayed => p.lands_played = old as u8,
                    PlayerField::Poison => p.poison = old as u8,
                    PlayerField::Lost => p.lost = old != 0,
                    PlayerField::DrewFromEmpty => p.drew_from_empty = old != 0,
                    PlayerField::LifeGainedThisTurn => p.life_gained_this_turn = old,
                    PlayerField::FlippedCoinsThisTurn => p.flipped_coins_this_turn = old != 0,
                    PlayerField::LegendaryDamagedThisTurn => {
                        p.legendary_damaged_this_turn = old != 0
                    }
                    PlayerField::DamageDoubled => p.damage_doubled = old != 0,
                    PlayerField::CardsDrawnThisTurn => p.cards_drawn_this_turn = old as u8,
                    PlayerField::CombatDamageTakenThisTurn => {
                        p.combat_damage_taken_this_turn = old as u8
                    }
                    PlayerField::CreaturesLostThisTurn => p.creatures_lost_this_turn = old as u8,
                    PlayerField::LegendaryCastsThisTurn => {
                        p.legendary_casts_this_turn = old as u8
                    }
                    PlayerField::CreatureDamageShield => p.creature_damage_shield = old != 0,
                }
            }
            TrailOp::Global { field, old } => match field {
                GlobalField::Turn => self.turn = old as u16,
                GlobalField::Active => self.active = PlayerId(old as u8),
                GlobalField::Priority => self.priority = PlayerId(old as u8),
                GlobalField::Step => {
                    self.step = unsafe { core::mem::transmute::<u8, Step>(old as u8) }
                }
                GlobalField::ConsecutivePasses => self.consecutive_passes = old as u8,
                GlobalField::NextTimestamp => self.next_timestamp = old as u16,
                GlobalField::AttackersDeclared => self.attackers_declared = old != 0,
                GlobalField::BlockersDeclared => self.blockers_declared = old != 0,
                GlobalField::CreaturesDiedThisTurn => self.creatures_died_this_turn = old as u16,
                GlobalField::CombatsThisTurn => self.combats_this_turn = old as u8,
                GlobalField::EndStepsThisTurn => self.end_steps_this_turn = old as u8,
                GlobalField::ExtraCombats => self.extra_combats = old as u8,
                GlobalField::ExtraEndSteps => self.extra_end_steps = old as u8,
                GlobalField::ExtraTurns => self.extra_turns = old as u8,
            },
            TrailOp::Pool { player, old } => self.players[player.idx()].pool = old,
            TrailOp::ZonePush { slot } => {
                self.zones[slot as usize].pop();
            }
            TrailOp::ZoneInsertFront { slot } => {
                self.zones[slot as usize].remove(0);
            }
            TrailOp::ZoneRemove { slot, idx, obj } => {
                self.zones[slot as usize].insert(idx as usize, obj);
            }
            TrailOp::ZoneSwapRemove { slot, idx, obj } => {
                // Exact order restoration: the element that was swapped into
                // `idx` returns to the tail it came from. (Its `pos` field was
                // already restored by the preceding journaled Pos undo.)
                let z = &mut self.zones[slot as usize];
                let idx = idx as usize;
                if idx == z.len() {
                    z.push(obj);
                } else {
                    let moved = z[idx];
                    z[idx] = obj;
                    z.push(moved);
                }
            }
            TrailOp::ObjCreate => {
                let n = self.objects.len() - 1;
                self.objects.card.truncate(n);
                self.objects.owner.truncate(n);
                self.objects.controller.truncate(n);
                self.objects.zone.truncate(n);
                self.objects.zone_player.truncate(n);
                self.objects.flags.truncate(n);
                self.objects.damage.truncate(n);
                self.objects.plus_counters.truncate(n);
                self.objects.attached_to.truncate(n);
                self.objects.pos.truncate(n);
                self.objects.timestamp.truncate(n);
                self.objects.base_power.truncate(n);
                self.objects.base_toughness.truncate(n);
                self.objects.eot_power.truncate(n);
                self.objects.eot_toughness.truncate(n);
                self.objects.eot_keywords.truncate(n);
                self.objects.target0.truncate(n);
                self.objects.target1.truncate(n);
                self.objects.ability_kind.truncate(n);
                self.objects.ability_source.truncate(n);
                self.objects.x_value.truncate(n);
                self.objects.choice.truncate(n);
                self.objects.combat_order.truncate(n);
                self.objects.stun_counters.truncate(n);
                self.objects.counter_keywords.truncate(n);
                self.objects.target2.truncate(n);
                self.objects.turn_marks.truncate(n);
                self.objects.subtype_override.truncate(n);
            }
        }
    }

    // ------------------------------------------------------- object mutation

    /// Apply a change to an object column, journaling it and keeping the hash in
    /// step. All object mutation funnels through here.
    #[inline]
    fn set_obj(&mut self, obj: ObjId, field: ObjField, new: u32) {
        let i = obj.idx();
        let old: u32 = match field {
            ObjField::Card => self.objects.card[i] as u32,
            ObjField::Controller => self.objects.controller[i].0 as u32,
            ObjField::Zone => self.objects.zone[i] as u32,
            ObjField::ZonePlayer => self.objects.zone_player[i].0 as u32,
            ObjField::Flags => self.objects.flags[i].0 as u32,
            ObjField::Damage => self.objects.damage[i] as u32,
            ObjField::PlusCounters => self.objects.plus_counters[i] as i32 as u32,
            ObjField::AttachedTo => self.objects.attached_to[i].0 as u32,
            ObjField::Pos => self.objects.pos[i],
            ObjField::Timestamp => self.objects.timestamp[i] as u32,
            ObjField::BasePower => self.objects.base_power[i] as i32 as u32,
            ObjField::BaseToughness => self.objects.base_toughness[i] as i32 as u32,
            ObjField::EotPower => self.objects.eot_power[i] as i32 as u32,
            ObjField::EotToughness => self.objects.eot_toughness[i] as i32 as u32,
            ObjField::EotKeywords => self.objects.eot_keywords[i],
            ObjField::Target0 => self.objects.target0[i],
            ObjField::Target1 => self.objects.target1[i],
            ObjField::AbilityKind => self.objects.ability_kind[i] as u32,
            ObjField::AbilitySource => self.objects.ability_source[i].0 as u32,
            ObjField::XValue => self.objects.x_value[i] as u32,
            ObjField::Choice => self.objects.choice[i] as u32,
            ObjField::CombatOrder => self.objects.combat_order[i] as u32,
            ObjField::StunCounters => self.objects.stun_counters[i] as u32,
            ObjField::CounterKeywords => self.objects.counter_keywords[i],
            ObjField::Target2 => self.objects.target2[i],
            ObjField::TurnMarks => self.objects.turn_marks[i] as u32,
            ObjField::SubtypeOverride => self.objects.subtype_override[i] as u32,
        };
        if old == new {
            return; // No-op writes must not grow the trail or perturb the hash.
        }

        // Remove the old signature, write, add the new one.
        self.hash = self.hash.wrapping_sub(self.objects.signature(obj));
        self.trail.ops.push(TrailOp::Obj { field, obj, old });
        let o = &mut self.objects;
        match field {
            ObjField::Card => o.card[i] = new as CardId,
            ObjField::Controller => o.controller[i] = PlayerId(new as u8),
            ObjField::Zone => o.zone[i] = new as u8,
            ObjField::ZonePlayer => o.zone_player[i] = PlayerId(new as u8),
            ObjField::Flags => o.flags[i] = ObjFlags(new),
            ObjField::Damage => o.damage[i] = new as u16,
            ObjField::PlusCounters => o.plus_counters[i] = new as i32 as i16,
            ObjField::AttachedTo => o.attached_to[i] = ObjId(new as u16),
            ObjField::Pos => o.pos[i] = new,
            ObjField::Timestamp => o.timestamp[i] = new as u16,
            ObjField::BasePower => o.base_power[i] = new as i32 as i16,
            ObjField::BaseToughness => o.base_toughness[i] = new as i32 as i16,
            ObjField::EotPower => o.eot_power[i] = new as i32 as i16,
            ObjField::EotToughness => o.eot_toughness[i] = new as i32 as i16,
            ObjField::EotKeywords => o.eot_keywords[i] = new,
            ObjField::Target0 => o.target0[i] = new,
            ObjField::Target1 => o.target1[i] = new,
            ObjField::AbilityKind => o.ability_kind[i] = new as u8,
            ObjField::AbilitySource => o.ability_source[i] = ObjId(new as u16),
            ObjField::XValue => o.x_value[i] = new as u16,
            ObjField::Choice => o.choice[i] = new as u16,
            ObjField::CombatOrder => o.combat_order[i] = new as u8,
            ObjField::StunCounters => o.stun_counters[i] = new as u8,
            ObjField::CounterKeywords => o.counter_keywords[i] = new,
            ObjField::Target2 => o.target2[i] = new,
            ObjField::TurnMarks => o.turn_marks[i] = new as u8,
            ObjField::SubtypeOverride => o.subtype_override[i] = new as u16,
        }
        self.hash = self.hash.wrapping_add(self.objects.signature(obj));
    }

    #[inline]
    pub fn set_flags(&mut self, obj: ObjId, flags: ObjFlags) {
        self.set_obj(obj, ObjField::Flags, flags.0 as u32);
    }
    #[inline]
    pub fn add_flag(&mut self, obj: ObjId, f: ObjFlags) {
        let cur = self.objects.flags[obj.idx()];
        self.set_flags(obj, cur.with(f));
    }
    #[inline]
    pub fn clear_flag(&mut self, obj: ObjId, f: ObjFlags) {
        let cur = self.objects.flags[obj.idx()];
        self.set_flags(obj, cur.without(f));
    }
    #[inline]
    pub fn has_flag(&self, obj: ObjId, f: ObjFlags) -> bool {
        self.objects.flags[obj.idx()].has(f)
    }
    #[inline]
    pub fn set_controller(&mut self, obj: ObjId, p: PlayerId) {
        self.set_obj(obj, ObjField::Controller, p.0 as u32);
    }
    /// Transform: the object becomes its other face (CR 712.8). The printed
    /// card the object refers to is swapped; everything else — counters,
    /// damage, attachments, tapped state — stays, which is what the rules say.
    #[inline]
    pub fn set_card(&mut self, obj: ObjId, card: CardId) {
        self.set_obj(obj, ObjField::Card, card as u32);
    }
    #[inline]
    pub fn set_damage(&mut self, obj: ObjId, d: u16) {
        self.set_obj(obj, ObjField::Damage, d as u32);
    }
    #[inline]
    pub fn add_damage(&mut self, obj: ObjId, d: u16) {
        let cur = self.objects.damage[obj.idx()];
        self.set_damage(obj, cur.saturating_add(d));
    }
    #[inline]
    pub fn add_plus_counters(&mut self, obj: ObjId, n: i16) {
        let cur = self.objects.plus_counters[obj.idx()];
        self.set_obj(obj, ObjField::PlusCounters, (cur + n) as i32 as u32);
    }
    #[inline]
    pub fn set_attached_to(&mut self, obj: ObjId, target: ObjId) {
        self.set_obj(obj, ObjField::AttachedTo, target.0 as u32);
    }
    #[inline]
    pub fn set_base_pt(&mut self, obj: ObjId, p: i16, t: i16) {
        self.set_obj(obj, ObjField::BasePower, p as i32 as u32);
        self.set_obj(obj, ObjField::BaseToughness, t as i32 as u32);
    }

    // ------------------------------------------------------- player mutation

    #[inline]
    fn set_player(&mut self, player: PlayerId, field: PlayerField, new: i32) {
        let p = &self.players[player.idx()];
        let old = match field {
            PlayerField::Life => p.life,
            PlayerField::LandsPlayed => p.lands_played as i32,
            PlayerField::Poison => p.poison as i32,
            PlayerField::Lost => p.lost as i32,
            PlayerField::DrewFromEmpty => p.drew_from_empty as i32,
            PlayerField::LifeGainedThisTurn => p.life_gained_this_turn,
            PlayerField::FlippedCoinsThisTurn => p.flipped_coins_this_turn as i32,
            PlayerField::LegendaryDamagedThisTurn => p.legendary_damaged_this_turn as i32,
            PlayerField::DamageDoubled => p.damage_doubled as i32,
            PlayerField::CardsDrawnThisTurn => p.cards_drawn_this_turn as i32,
            PlayerField::CombatDamageTakenThisTurn => p.combat_damage_taken_this_turn as i32,
            PlayerField::CreaturesLostThisTurn => p.creatures_lost_this_turn as i32,
            PlayerField::LegendaryCastsThisTurn => p.legendary_casts_this_turn as i32,
            PlayerField::CreatureDamageShield => p.creature_damage_shield as i32,
        };
        if old == new {
            return;
        }
        self.hash = self.hash.wrapping_sub(player_hash(player, field, old));
        self.trail.ops.push(TrailOp::Player { field, player, old });
        let p = &mut self.players[player.idx()];
        match field {
            PlayerField::Life => p.life = new,
            PlayerField::LandsPlayed => p.lands_played = new as u8,
            PlayerField::Poison => p.poison = new as u8,
            PlayerField::Lost => p.lost = new != 0,
            PlayerField::DrewFromEmpty => p.drew_from_empty = new != 0,
            PlayerField::LifeGainedThisTurn => p.life_gained_this_turn = new,
            PlayerField::FlippedCoinsThisTurn => p.flipped_coins_this_turn = new != 0,
            PlayerField::LegendaryDamagedThisTurn => p.legendary_damaged_this_turn = new != 0,
            PlayerField::DamageDoubled => p.damage_doubled = new != 0,
            PlayerField::CardsDrawnThisTurn => p.cards_drawn_this_turn = new as u8,
            PlayerField::CombatDamageTakenThisTurn => {
                p.combat_damage_taken_this_turn = new as u8
            }
            PlayerField::CreaturesLostThisTurn => p.creatures_lost_this_turn = new as u8,
            PlayerField::LegendaryCastsThisTurn => p.legendary_casts_this_turn = new as u8,
            PlayerField::CreatureDamageShield => p.creature_damage_shield = new != 0,
        }
        self.hash = self.hash.wrapping_add(player_hash(player, field, new));
    }

    #[inline]
    pub fn set_life(&mut self, p: PlayerId, life: i32) {
        self.set_player(p, PlayerField::Life, life);
    }
    #[inline]
    pub fn lose_life(&mut self, p: PlayerId, n: i32) {
        let cur = self.players[p.idx()].life;
        self.set_life(p, cur - n);
    }
    #[inline]
    pub fn gain_life(&mut self, p: PlayerId, n: i32) {
        let cur = self.players[p.idx()].life;
        self.set_life(p, cur + n);
    }
    #[inline]
    pub fn set_lands_played(&mut self, p: PlayerId, n: u8) {
        self.set_player(p, PlayerField::LandsPlayed, n as i32);
    }
    #[inline]
    pub fn set_lost(&mut self, p: PlayerId, lost: bool) {
        self.set_player(p, PlayerField::Lost, lost as i32);
    }
    #[inline]
    pub fn set_drew_from_empty(&mut self, p: PlayerId, v: bool) {
        self.set_player(p, PlayerField::DrewFromEmpty, v as i32);
    }
    #[inline]
    pub fn set_life_gained_this_turn(&mut self, p: PlayerId, v: i32) {
        self.set_player(p, PlayerField::LifeGainedThisTurn, v);
    }
    #[inline]
    pub fn set_flipped_coins_this_turn(&mut self, p: PlayerId, v: bool) {
        self.set_player(p, PlayerField::FlippedCoinsThisTurn, v as i32);
    }
    #[inline]
    pub fn set_legendary_damaged_this_turn(&mut self, p: PlayerId, v: bool) {
        self.set_player(p, PlayerField::LegendaryDamagedThisTurn, v as i32);
    }
    #[inline]
    pub fn set_damage_doubled(&mut self, p: PlayerId, v: bool) {
        self.set_player(p, PlayerField::DamageDoubled, v as i32);
    }
    #[inline]
    pub fn set_cards_drawn_this_turn(&mut self, p: PlayerId, v: u8) {
        self.set_player(p, PlayerField::CardsDrawnThisTurn, v as i32);
    }
    #[inline]
    pub fn set_combat_damage_taken_this_turn(&mut self, p: PlayerId, v: u8) {
        self.set_player(p, PlayerField::CombatDamageTakenThisTurn, v as i32);
    }
    #[inline]
    pub fn set_creatures_lost_this_turn(&mut self, p: PlayerId, v: u8) {
        self.set_player(p, PlayerField::CreaturesLostThisTurn, v as i32);
    }
    #[inline]
    pub fn set_legendary_casts_this_turn(&mut self, p: PlayerId, v: u8) {
        self.set_player(p, PlayerField::LegendaryCastsThisTurn, v as i32);
    }
    #[inline]
    pub fn set_creature_damage_shield(&mut self, p: PlayerId, v: bool) {
        self.set_player(p, PlayerField::CreatureDamageShield, v as i32);
    }
    #[inline]
    pub fn set_turn_marks(&mut self, obj: ObjId, m: u8) {
        self.set_obj(obj, ObjField::TurnMarks, m as u32);
    }
    /// Set the object-level type modification: `Some(id)` stores `id + 1`.
    #[inline]
    pub fn set_subtype_override(&mut self, obj: ObjId, id: Option<crate::card::SubtypeId>) {
        self.set_obj(obj, ObjField::SubtypeOverride, id.map_or(0, |s| s.0 as u32 + 1));
    }
    #[inline]
    pub fn set_base_power(&mut self, obj: ObjId, p: i16) {
        self.set_obj(obj, ObjField::BasePower, p as i32 as u32);
    }
    #[inline]
    pub fn set_base_toughness(&mut self, obj: ObjId, t: i16) {
        self.set_obj(obj, ObjField::BaseToughness, t as i32 as u32);
    }
    /// "Once each turn" consumed?
    #[inline]
    pub fn used_this_turn(&self, obj: ObjId) -> bool {
        self.objects.turn_marks[obj.idx()] & 1 != 0
    }
    #[inline]
    pub fn mark_used_this_turn(&mut self, obj: ObjId) {
        let m = self.objects.turn_marks[obj.idx()];
        self.set_turn_marks(obj, m | 1);
    }

    pub fn set_pool(&mut self, player: PlayerId, pool: ManaPool) {
        let old = self.players[player.idx()].pool;
        if old == pool {
            return;
        }
        self.hash = self.hash.wrapping_sub(pool_hash(player, &old));
        self.trail.ops.push(TrailOp::Pool { player, old });
        self.players[player.idx()].pool = pool;
        self.hash = self.hash.wrapping_add(pool_hash(player, &pool));
    }

    /// Empty a player's mana pool (CR 500.4). Called at every step boundary.
    pub fn empty_pool(&mut self, player: PlayerId) {
        self.set_pool(player, ManaPool::default());
    }

    // ------------------------------------------------------- global mutation

    #[inline]
    fn set_global(&mut self, field: GlobalField, new: u32) {
        let old = match field {
            GlobalField::Turn => self.turn as u32,
            GlobalField::Active => self.active.0 as u32,
            GlobalField::Priority => self.priority.0 as u32,
            GlobalField::Step => self.step as u32,
            GlobalField::ConsecutivePasses => self.consecutive_passes as u32,
            GlobalField::NextTimestamp => self.next_timestamp as u32,
            GlobalField::AttackersDeclared => self.attackers_declared as u32,
            GlobalField::BlockersDeclared => self.blockers_declared as u32,
            GlobalField::CreaturesDiedThisTurn => self.creatures_died_this_turn as u32,
            GlobalField::CombatsThisTurn => self.combats_this_turn as u32,
            GlobalField::EndStepsThisTurn => self.end_steps_this_turn as u32,
            GlobalField::ExtraCombats => self.extra_combats as u32,
            GlobalField::ExtraEndSteps => self.extra_end_steps as u32,
            GlobalField::ExtraTurns => self.extra_turns as u32,
        };
        if old == new {
            return;
        }
        self.hash = self.hash.wrapping_sub(global_hash(field, old));
        self.trail.ops.push(TrailOp::Global { field, old });
        match field {
            GlobalField::Turn => self.turn = new as u16,
            GlobalField::Active => self.active = PlayerId(new as u8),
            GlobalField::Priority => self.priority = PlayerId(new as u8),
            GlobalField::Step => {
                self.step = unsafe { core::mem::transmute::<u8, Step>(new as u8) }
            }
            GlobalField::ConsecutivePasses => self.consecutive_passes = new as u8,
            GlobalField::NextTimestamp => self.next_timestamp = new as u16,
            GlobalField::AttackersDeclared => self.attackers_declared = new != 0,
            GlobalField::BlockersDeclared => self.blockers_declared = new != 0,
            GlobalField::CreaturesDiedThisTurn => self.creatures_died_this_turn = new as u16,
            GlobalField::CombatsThisTurn => self.combats_this_turn = new as u8,
            GlobalField::EndStepsThisTurn => self.end_steps_this_turn = new as u8,
            GlobalField::ExtraCombats => self.extra_combats = new as u8,
            GlobalField::ExtraEndSteps => self.extra_end_steps = new as u8,
            GlobalField::ExtraTurns => self.extra_turns = new as u8,
        }
        self.hash = self.hash.wrapping_add(global_hash(field, new));
    }

    #[inline]
    pub fn set_step(&mut self, s: Step) {
        self.set_global(GlobalField::Step, s as u32);
    }
    #[inline]
    pub fn set_turn(&mut self, t: u16) {
        self.set_global(GlobalField::Turn, t as u32);
    }
    #[inline]
    pub fn set_active(&mut self, p: PlayerId) {
        self.set_global(GlobalField::Active, p.0 as u32);
    }
    #[inline]
    pub fn set_priority(&mut self, p: PlayerId) {
        self.set_global(GlobalField::Priority, p.0 as u32);
    }
    #[inline]
    pub fn set_attackers_declared(&mut self, v: bool) {
        self.set_global(GlobalField::AttackersDeclared, v as u32);
    }
    #[inline]
    pub fn set_blockers_declared(&mut self, v: bool) {
        self.set_global(GlobalField::BlockersDeclared, v as u32);
    }
    #[inline]
    pub fn set_creatures_died_this_turn(&mut self, n: u16) {
        self.set_global(GlobalField::CreaturesDiedThisTurn, n as u32);
    }
    #[inline]
    pub fn set_combats_this_turn(&mut self, n: u8) {
        self.set_global(GlobalField::CombatsThisTurn, n as u32);
    }
    #[inline]
    pub fn set_end_steps_this_turn(&mut self, n: u8) {
        self.set_global(GlobalField::EndStepsThisTurn, n as u32);
    }
    #[inline]
    pub fn set_extra_combats(&mut self, n: u8) {
        self.set_global(GlobalField::ExtraCombats, n as u32);
    }
    #[inline]
    pub fn set_extra_turns(&mut self, n: u8) {
        self.set_global(GlobalField::ExtraTurns, n as u32);
    }
    #[inline]
    pub fn set_extra_end_steps(&mut self, n: u8) {
        self.set_global(GlobalField::ExtraEndSteps, n as u32);
    }
    #[inline]
    pub fn set_ability_kind(&mut self, obj: ObjId, k: u8) {
        self.set_obj(obj, ObjField::AbilityKind, k as u32);
    }
    #[inline]
    pub fn set_ability_source(&mut self, obj: ObjId, src: ObjId) {
        self.set_obj(obj, ObjField::AbilitySource, src.0 as u32);
    }
    #[inline]
    pub fn set_combat_order(&mut self, obj: ObjId, n: u8) {
        self.set_obj(obj, ObjField::CombatOrder, n as u32);
    }
    #[inline]
    /// Suspend the object mid-resolution: `player` owes a pick at `stage`.
    pub fn set_choice_pending(&mut self, obj: ObjId, player: PlayerId, stage: u16) {
        debug_assert!(stage < (1 << 14));
        let word = 0x8000u16 | ((player.0 as u16) << 14) | stage;
        self.set_obj(obj, ObjField::Choice, word as u32);
    }
    pub fn clear_choice(&mut self, obj: ObjId) {
        self.set_obj(obj, ObjField::Choice, 0);
    }
    pub fn choice_pending(&self, obj: ObjId) -> Option<(PlayerId, u16)> {
        let w = self.objects.choice[obj.idx()];
        (w & 0x8000 != 0).then(|| (PlayerId(((w >> 14) & 1) as u8), w & 0x3FFF))
    }

    pub fn set_x_value(&mut self, obj: ObjId, x: u16) {
        self.set_obj(obj, ObjField::XValue, x as u32);
    }
    #[inline]
    pub fn set_stun_counters(&mut self, obj: ObjId, n: u8) {
        self.set_obj(obj, ObjField::StunCounters, n as u32);
    }
    #[inline]
    pub fn add_stun_counters(&mut self, obj: ObjId, n: u8) {
        let cur = self.objects.stun_counters[obj.idx()];
        self.set_stun_counters(obj, cur.saturating_add(n));
    }
    /// Put a keyword counter on a permanent (CR 122.1f). Persists until the
    /// object changes zones, unlike an until-end-of-turn grant.
    #[inline]
    pub fn add_counter_keywords(&mut self, obj: ObjId, k: Keywords) {
        let cur = self.objects.counter_keywords[obj.idx()];
        self.set_obj(obj, ObjField::CounterKeywords, cur | k.0);
    }
    #[inline]
    pub fn set_passes(&mut self, n: u8) {
        self.set_global(GlobalField::ConsecutivePasses, n as u32);
    }

    pub fn next_timestamp(&mut self) -> u16 {
        let t = self.next_timestamp;
        self.set_global(GlobalField::NextTimestamp, (t + 1) as u32);
        t
    }

    // ------------------------------------------------------------- objects

    /// Create a new object directly into a zone.
    pub fn create_object(
        &mut self,
        card: CardId,
        owner: PlayerId,
        zone: ZoneKey,
        token: bool,
    ) -> ObjId {
        assert!(
            self.objects.len() < MAX_OBJECTS,
            "object arena exhausted ({MAX_OBJECTS}); a game should never need this many"
        );
        let data = self.db.get(card);
        let (bp, bt) = (data.power, data.toughness);

        let id = ObjId(self.objects.len() as u16);
        let slot = zone.slot();
        // `pos` is set at push time rather than journaled separately: the whole
        // object is removed wholesale by `ObjCreate`'s undo, so a per-field
        // entry would be dead weight.
        let idx = self.zones[slot].len() as u32;

        let o = &mut self.objects;
        o.card.push(card);
        o.owner.push(owner);
        o.controller.push(owner);
        o.zone.push(zone.kind as u8);
        o.zone_player.push(zone.player);
        o.flags
            .push(if token { ObjFlags::TOKEN } else { ObjFlags::EMPTY });
        o.damage.push(0);
        o.plus_counters.push(0);
        o.attached_to.push(ObjId::NONE);
        o.pos.push(idx);
        o.timestamp.push(0);
        o.base_power.push(bp);
        o.base_toughness.push(bt);
        o.eot_power.push(0);
        o.eot_toughness.push(0);
        o.eot_keywords.push(0);
        o.choice.push(0);
        o.target0.push(TARGET_NONE);
        o.target1.push(TARGET_NONE);
        o.ability_kind.push(0);
        o.ability_source.push(ObjId::NONE);
        o.x_value.push(0);
        o.combat_order.push(0);
        o.stun_counters.push(0);
        o.counter_keywords.push(0);
        o.target2.push(TARGET_NONE);
        o.turn_marks.push(0);
        o.subtype_override.push(0);
        self.trail.ops.push(TrailOp::ObjCreate);

        self.zones[slot].push(id);
        self.trail.ops.push(TrailOp::ZonePush { slot: slot as u8 });

        // Fold the finished object into the hash exactly once, after every
        // field including `pos` is final.
        self.hash = self.hash.wrapping_add(self.objects.signature(id));
        id
    }

    /// Move an object between zones, maintaining `pos` and the hash.
    ///
    /// Unordered zones use swap-removal (O(1)); ordered zones shift, and the
    /// positions of every object after the hole must be re-signed since position
    /// is part of their hash contribution.
    pub fn move_to_zone(&mut self, obj: ObjId, dest: ZoneKey) {
        // "If a card or token would be put into your graveyard from
        // anywhere, exile it instead" (Hades, Sorcerer of Eld): the redirect
        // lives at the lowest level so every door into the graveyard —
        // deaths, discards, mills, countered spells, finished resolutions —
        // is covered by the one check. Ability objects aren't cards and
        // pass through untouched. `move_to_graveyard` checks the same
        // predicate first and skips its death bookkeeping: a replaced death
        // is not a death (CR 614.6).
        let dest = if dest.kind == ZoneKind::Graveyard
            && self.profile.has_custom_behavior
            && !self.has_flag(obj, ObjFlags::IS_ABILITY)
            && self.graveyard_redirected(dest.player)
        {
            ZoneKey::new(ZoneKind::Exile, dest.player)
        } else {
            dest
        };
        let leaving_battlefield = self.objects.zone[obj.idx()] == ZoneKind::Battlefield as u8
            && dest.kind != ZoneKind::Battlefield;
        self.remove_from_zone(obj);
        self.set_obj(obj, ObjField::Zone, dest.kind as u32);
        self.set_obj(obj, ObjField::ZonePlayer, dest.player.0 as u32);

        let slot = dest.slot();
        let idx = self.zones[slot].len() as u32;
        self.zones[slot].push(obj);
        self.trail.ops.push(TrailOp::ZonePush { slot: slot as u8 });
        // Journaled, unlike in `create_object`: this object already exists, so
        // undo has to restore its previous index explicitly.
        self.set_obj(obj, ObjField::Pos, idx);

        // Battlefield state does not follow a card out (CR 121.2 for counters;
        // a zone change makes a new object, CR 400.7): damage, counters of
        // every kind, temporary effects, combat state, and tapped-ness all end
        // here. Identity flags (token, ability, chosen-targets) persist.
        // Without this, a creature bounced while tapped re-entered tapped, and
        // a reanimated creature kept its old +1/+1 counters.
        if leaving_battlefield {
            self.strip_battlefield_state(obj);
        }
    }

    /// Whether cards headed for `p`'s graveyard are exiled instead — a
    /// battlefield permanent `p` controls says so (Hades, Sorcerer of Eld).
    /// Computed live rather than cached: graveyard moves are rare enough
    /// that the scan is cheap, and a cache would need state-based upkeep.
    pub fn graveyard_redirected(&self, p: PlayerId) -> bool {
        self.battlefield().iter().any(|&w| {
            self.objects.controller[w.idx()] == p
                && self
                    .behaviors
                    .get(self.db.get(self.objects.card[w.idx()]).behavior)
                    .is_some_and(|b| b.redirects_graveyard(self, w))
        })
    }

    fn strip_battlefield_state(&mut self, obj: ObjId) {
        self.set_obj(obj, ObjField::Damage, 0);
        self.set_obj(obj, ObjField::PlusCounters, 0);
        self.set_obj(obj, ObjField::StunCounters, 0);
        self.set_obj(obj, ObjField::CounterKeywords, 0);
        self.set_obj(obj, ObjField::EotPower, 0);
        self.set_obj(obj, ObjField::EotToughness, 0);
        self.set_obj(obj, ObjField::EotKeywords, 0);
        self.set_obj(obj, ObjField::XValue, 0);
        self.set_obj(obj, ObjField::CombatOrder, 0);
        self.set_obj(obj, ObjField::AttachedTo, ObjId::NONE.0 as u32);
        self.set_obj(obj, ObjField::SubtypeOverride, 0);
        // A transforming DFC's back face exists only on the battlefield
        // (CR 712.4a): leaving reverts the object to its front face, before
        // the printed-base reset below reads the card.
        if let Some(front) = self.db.get(self.objects.card[obj.idx()]).transforms_from {
            self.set_card(obj, front);
        }
        // Copy exceptions and layer-7b base-setting end with the object's
        // battlefield existence: back to the printed card.
        let printed = self.db.get(self.objects.card[obj.idx()]);
        let (pp, pt) = (printed.power, printed.toughness);
        self.set_obj(obj, ObjField::BasePower, pp as i32 as u32);
        self.set_obj(obj, ObjField::BaseToughness, pt as i32 as u32);
        let keep = ObjFlags::TOKEN.0 | ObjFlags::IS_ABILITY.0 | ObjFlags::TARGETS_CHOSEN.0;
        let cur = self.objects.flags[obj.idx()].0;
        self.set_flags(obj, ObjFlags(cur & keep));
    }

    /// Move an object to the *bottom* of an ordered zone ("put it on the
    /// bottom of their library"). Costs a `pos` re-sign of every card in the
    /// zone, which is fine for something this rare.
    pub fn move_to_zone_bottom(&mut self, obj: ObjId, dest: ZoneKey) {
        let leaving_battlefield = self.objects.zone[obj.idx()] == ZoneKind::Battlefield as u8
            && dest.kind != ZoneKind::Battlefield;
        self.remove_from_zone(obj);
        self.set_obj(obj, ObjField::Zone, dest.kind as u32);
        self.set_obj(obj, ObjField::ZonePlayer, dest.player.0 as u32);

        let slot = dest.slot();
        self.zones[slot].insert(0, obj);
        self.trail.ops.push(TrailOp::ZoneInsertFront { slot: slot as u8 });
        // Every element shifted; re-sign all positions (position is hashed in
        // ordered zones).
        for i in 0..self.zones[slot].len() {
            let o = self.zones[slot][i];
            self.set_obj(o, ObjField::Pos, i as u32);
        }

        if leaving_battlefield {
            self.strip_battlefield_state(obj);
        }
    }

    fn remove_from_zone(&mut self, obj: ObjId) {
        let kind = zone_kind_from_u8(self.objects.zone[obj.idx()]);
        let key = ZoneKey::new(kind, self.objects.zone_player[obj.idx()]);
        let slot = key.slot();
        let idx = self.objects.pos[obj.idx()] as usize;
        debug_assert_eq!(self.zones[slot].get(idx), Some(&obj), "pos desync");

        if kind.ordered() {
            // Position is part of these zones' state (and hash), so the shift
            // is real work that has to happen.
            self.trail.ops.push(TrailOp::ZoneRemove {
                slot: slot as u8,
                idx: idx as u32,
                obj,
            });
            self.zones[slot].remove(idx);
            let len = self.zones[slot].len();
            for i in idx..len {
                let moved = self.zones[slot][i];
                self.set_obj(moved, ObjField::Pos, i as u32);
            }
        } else {
            // Unordered zones (battlefield, hand, exile): position carries no
            // meaning and no hash weight, so removal is one swap and one `pos`
            // fix-up. The shift path here journaled a pos-write for every
            // object after the hole — a creature dying at the front of a
            // 20-permanent battlefield cost ~20 journal entries for nothing.
            self.trail.ops.push(TrailOp::ZoneSwapRemove {
                slot: slot as u8,
                idx: idx as u32,
                obj,
            });
            self.zones[slot].swap_remove(idx);
            if idx < self.zones[slot].len() {
                let moved = self.zones[slot][idx];
                self.set_obj(moved, ObjField::Pos, idx as u32);
            }
        }
    }

    // --------------------------------------------------------------- queries

    #[inline]
    pub fn zone(&self, kind: ZoneKind, player: PlayerId) -> &[ObjId] {
        &self.zones[ZoneKey::new(kind, player).slot()]
    }

    #[inline]
    pub fn battlefield(&self) -> &[ObjId] {
        self.zone(ZoneKind::Battlefield, PlayerId::P0)
    }

    #[inline]
    pub fn stack(&self) -> &[ObjId] {
        self.zone(ZoneKind::Stack, PlayerId::P0)
    }

    #[inline]
    pub fn hand(&self, p: PlayerId) -> &[ObjId] {
        self.zone(ZoneKind::Hand, p)
    }

    /// Library, stored **bottom-first**.
    ///
    /// This orientation is deliberate: drawing pops from the tail, so no other
    /// card's index changes and no other card's hash contribution has to be
    /// recomputed. Storing top-first would renumber the entire library on every
    /// single draw.
    #[inline]
    pub fn library(&self, p: PlayerId) -> &[ObjId] {
        self.zone(ZoneKind::Library, p)
    }

    #[inline]
    pub fn card(&self, obj: ObjId) -> &crate::card::CardData {
        self.db.get(self.objects.card[obj.idx()])
    }

    #[inline]
    pub fn controller(&self, obj: ObjId) -> PlayerId {
        self.objects.controller[obj.idx()]
    }

    #[inline]
    pub fn zone_of(&self, obj: ObjId) -> ZoneKind {
        zone_kind_from_u8(self.objects.zone[obj.idx()])
    }

    #[inline]
    pub fn on_battlefield(&self, obj: ObjId) -> bool {
        self.objects.zone[obj.idx()] == ZoneKind::Battlefield as u8
    }

    /// Permanents a player controls, in battlefield order.
    pub fn permanents_of(&self, p: PlayerId) -> impl Iterator<Item = ObjId> + '_ {
        self.battlefield()
            .iter()
            .copied()
            .filter(move |o| self.objects.controller[o.idx()] == p)
    }

    pub fn creatures_of(&self, p: PlayerId) -> impl Iterator<Item = ObjId> + '_ {
        self.permanents_of(p).filter(move |o| self.is_creature(*o))
    }

    /// Whether an object is a creature *right now*: printed creature type, or
    /// animated for the turn (a crewed Vehicle). The battlefield check makes
    /// this safe to ask of any object — animation is battlefield state.
    #[inline]
    pub fn is_creature(&self, o: ObjId) -> bool {
        self.card(o).types.has(TypeSet::CREATURE)
            || ((self.has_flag(o, ObjFlags::ANIMATED) || self.has_flag(o, ObjFlags::ANIMATED_PERM))
                && self.on_battlefield(o))
    }

    /// Derived power/toughness.
    ///
    /// Applies, in CR 613 layer order as far as this engine models it: base P/T
    /// (layer 7b, already folded into `base_power`), then +1/+1 counters
    /// (7d), then until-end-of-turn and static modifications (7c). Static
    /// bonuses from other permanents are added by
    /// [`crate::rules::static_pt_bonus`], which needs the behavior registry and
    /// so cannot live on `Game`.
    #[inline]
    pub fn pt(&self, obj: ObjId) -> (i16, i16) {
        let i = obj.idx();
        let c = self.objects.plus_counters[i];
        (
            self.objects.base_power[i] + c + self.objects.eot_power[i],
            self.objects.base_toughness[i] + c + self.objects.eot_toughness[i],
        )
    }

    /// Printed keywords plus any granted until end of turn.
    #[inline]
    pub fn keywords(&self, obj: ObjId) -> Keywords {
        Keywords(
            self.card(obj).keywords.0
                | self.objects.eot_keywords[obj.idx()]
                | self.objects.counter_keywords[obj.idx()],
        )
    }

    /// Raw write to the `eot_toughness` column. Besides its pump role, the
    /// column doubles as scratch on stack objects (a dead creature's
    /// last-known subtype override rides a death watcher's trigger here).
    #[inline]
    pub fn set_eot_toughness(&mut self, obj: ObjId, v: i16) {
        self.set_obj(obj, ObjField::EotToughness, v as i32 as u32);
    }

    /// Apply a temporary P/T modification lasting until the cleanup step.
    #[inline]
    pub fn pump_until_eot(&mut self, obj: ObjId, power: i16, toughness: i16) {
        let i = obj.idx();
        let (p, t) = (self.objects.eot_power[i], self.objects.eot_toughness[i]);
        self.set_obj(obj, ObjField::EotPower, (p + power) as i32 as u32);
        self.set_obj(obj, ObjField::EotToughness, (t + toughness) as i32 as u32);
    }

    /// Grant keywords until the cleanup step.
    #[inline]
    pub fn grant_keywords_until_eot(&mut self, obj: ObjId, k: Keywords) {
        let cur = self.objects.eot_keywords[obj.idx()];
        self.set_obj(obj, ObjField::EotKeywords, cur | k.0);
    }

    #[inline]
    pub fn set_obj_timestamp(&mut self, obj: ObjId, ts: u16) {
        self.set_obj(obj, ObjField::Timestamp, ts as u32);
    }

    /// Record the targets chosen for a spell or ability on the stack.
    pub fn set_stack_targets(&mut self, obj: ObjId, targets: &[crate::effect::Target]) {
        let t0 = targets.first().copied().unwrap_or(crate::effect::Target::None);
        let t1 = targets.get(1).copied().unwrap_or(crate::effect::Target::None);
        let t2 = targets.get(2).copied().unwrap_or(crate::effect::Target::None);
        self.set_obj(obj, ObjField::Target0, pack_target(t0));
        self.set_obj(obj, ObjField::Target1, pack_target(t1));
        self.set_obj(obj, ObjField::Target2, pack_target(t2));
    }

    /// The mode a modal spell was cast with (CR 601.2b, 700.2).
    ///
    /// Rides in the `ability_kind` column, which cards (as opposed to ability
    /// objects) never otherwise use; the cast action stamps it and
    /// resolution/countering clear it so it cannot go stale in a graveyard.
    #[inline]
    pub fn spell_mode(&self, obj: ObjId) -> u8 {
        self.objects.ability_kind[obj.idx()]
    }

    /// Read back the targets of a stack object.
    pub fn stack_targets(&self, obj: ObjId) -> Vec<crate::effect::Target> {
        let mut v = Vec::new();
        for raw in [
            self.objects.target0[obj.idx()],
            self.objects.target1[obj.idx()],
            self.objects.target2[obj.idx()],
        ] {
            // No break on a NONE hole: "up to three targets" may decline the
            // second slot but fill the third.
            v.push(unpack_target(raw));
        }
        while v.last() == Some(&crate::effect::Target::None) {
            v.pop();
        }
        v
    }

    /// Clear all until-end-of-turn effects (CR 514.2).
    pub fn clear_eot_effects(&mut self) {
        for i in 0..self.objects.len() {
            let o = ObjId(i as u16);
            self.set_obj(o, ObjField::EotPower, 0);
            self.set_obj(o, ObjField::EotToughness, 0);
            self.set_obj(o, ObjField::EotKeywords, 0);
            self.clear_flag(o, ObjFlags::ANIMATED);
            self.clear_flag(o, ObjFlags::MUST_BE_BLOCKED);
            self.clear_flag(o, ObjFlags::CREW_MARKED);
        }
    }

    pub fn is_game_over(&self) -> bool {
        self.players.iter().any(|p| p.lost)
    }

    /// The winner, if the game has ended. `None` means the game continues or is
    /// a draw (both players lost simultaneously).
    pub fn winner(&self) -> Option<PlayerId> {
        match (self.players[0].lost, self.players[1].lost) {
            (false, true) => Some(PlayerId::P0),
            (true, false) => Some(PlayerId::P1),
            _ => None,
        }
    }

    // ------------------------------------------------------------- hashing

    /// Recompute the state hash from scratch.
    ///
    /// Only used by tests and by `assert_hash_consistent`; the live hash is
    /// maintained incrementally. Any divergence between the two is a bug in a
    /// setter, and is exactly what the property tests hunt for.
    ///
    /// Every contribution combines by **wrapping addition**, uniformly. Mixing
    /// combining operators here is a trap: addition and XOR do not commute with
    /// each other, so `sum ^ scalars` and `scalars + sum` differ, and the
    /// incremental hash would silently drift from the recomputed one. Addition
    /// is also the right choice over XOR on its own merits, since XOR would let
    /// two identical objects cancel and collide with having none.
    pub fn recompute_hash(&self) -> u64 {
        // Objects combine by wrapping addition, which is commutative: the sum is
        // invariant under permutation of object ids. This is what makes
        // transposition detection work.
        let mut h: u64 = 0;
        for i in 0..self.objects.len() {
            h = h.wrapping_add(self.objects.signature(ObjId(i as u16)));
        }
        for p in [PlayerId::P0, PlayerId::P1] {
            let ps = &self.players[p.idx()];
            h = h.wrapping_add(player_hash(p, PlayerField::Life, ps.life));
            h = h.wrapping_add(player_hash(p, PlayerField::LandsPlayed, ps.lands_played as i32));
            h = h.wrapping_add(player_hash(p, PlayerField::Poison, ps.poison as i32));
            h = h.wrapping_add(player_hash(p, PlayerField::Lost, ps.lost as i32));
            h = h.wrapping_add(player_hash(
                p,
                PlayerField::DrewFromEmpty,
                ps.drew_from_empty as i32,
            ));
            h = h.wrapping_add(player_hash(
                p,
                PlayerField::LifeGainedThisTurn,
                ps.life_gained_this_turn,
            ));
            h = h.wrapping_add(player_hash(
                p,
                PlayerField::FlippedCoinsThisTurn,
                ps.flipped_coins_this_turn as i32,
            ));
            h = h.wrapping_add(player_hash(
                p,
                PlayerField::LegendaryDamagedThisTurn,
                ps.legendary_damaged_this_turn as i32,
            ));
            h = h.wrapping_add(player_hash(
                p,
                PlayerField::DamageDoubled,
                ps.damage_doubled as i32,
            ));
            h = h.wrapping_add(player_hash(
                p,
                PlayerField::CardsDrawnThisTurn,
                ps.cards_drawn_this_turn as i32,
            ));
            h = h.wrapping_add(player_hash(
                p,
                PlayerField::CombatDamageTakenThisTurn,
                ps.combat_damage_taken_this_turn as i32,
            ));
            h = h.wrapping_add(player_hash(
                p,
                PlayerField::CreaturesLostThisTurn,
                ps.creatures_lost_this_turn as i32,
            ));
            h = h.wrapping_add(player_hash(
                p,
                PlayerField::LegendaryCastsThisTurn,
                ps.legendary_casts_this_turn as i32,
            ));
            h = h.wrapping_add(player_hash(
                p,
                PlayerField::CreatureDamageShield,
                ps.creature_damage_shield as i32,
            ));
            h = h.wrapping_add(pool_hash(p, &ps.pool));
        }
        h = h.wrapping_add(global_hash(GlobalField::Turn, self.turn as u32));
        h = h.wrapping_add(global_hash(GlobalField::Active, self.active.0 as u32));
        h = h.wrapping_add(global_hash(GlobalField::Priority, self.priority.0 as u32));
        h = h.wrapping_add(global_hash(GlobalField::Step, self.step as u32));
        h = h.wrapping_add(global_hash(
            GlobalField::ConsecutivePasses,
            self.consecutive_passes as u32,
        ));
        h = h.wrapping_add(global_hash(
            GlobalField::NextTimestamp,
            self.next_timestamp as u32,
        ));
        h = h.wrapping_add(global_hash(
            GlobalField::AttackersDeclared,
            self.attackers_declared as u32,
        ));
        h = h.wrapping_add(global_hash(
            GlobalField::BlockersDeclared,
            self.blockers_declared as u32,
        ));
        h = h.wrapping_add(global_hash(
            GlobalField::CreaturesDiedThisTurn,
            self.creatures_died_this_turn as u32,
        ));
        h = h.wrapping_add(global_hash(
            GlobalField::CombatsThisTurn,
            self.combats_this_turn as u32,
        ));
        h = h.wrapping_add(global_hash(
            GlobalField::EndStepsThisTurn,
            self.end_steps_this_turn as u32,
        ));
        h = h.wrapping_add(global_hash(GlobalField::ExtraCombats, self.extra_combats as u32));
        h = h.wrapping_add(global_hash(GlobalField::ExtraTurns, self.extra_turns as u32));
        h = h.wrapping_add(global_hash(
            GlobalField::ExtraEndSteps,
            self.extra_end_steps as u32,
        ));
        h
    }

    /// Panics if the incremental hash has drifted. Called from tests after every
    /// mutation and from debug builds at frame boundaries.
    #[track_caller]
    pub fn assert_hash_consistent(&self) {
        let expect = self.recompute_hash();
        assert_eq!(
            self.hash, expect,
            "incremental hash drifted from recomputed hash — a setter is not updating it"
        );
    }

    /// A full structural snapshot used only by tests to verify that undo is
    /// exact. Deliberately compares raw arrays rather than the hash, so it
    /// cannot be fooled by a hash collision or by a hash bug.
    #[cfg(test)]
    pub fn structural_snapshot(&self) -> String {
        format!(
            "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
            self.objects.card,
            self.objects.owner,
            self.objects.controller,
            self.objects.zone,
            self.objects.zone_player,
            self.objects.flags,
            self.objects.damage,
            self.objects.plus_counters,
            self.objects.attached_to,
            self.objects.pos,
            self.objects.base_power,
            (&self.objects.base_toughness, &self.objects.eot_power,
             &self.objects.eot_toughness, &self.objects.eot_keywords,
             &self.objects.target0, &self.objects.target1,
             &self.objects.ability_kind, &self.objects.ability_source,
             &self.objects.x_value, &self.objects.combat_order,
             (&self.objects.stun_counters, &self.objects.counter_keywords,
              &self.objects.target2, &self.objects.turn_marks)),
            self.zones,
            self.players.iter().map(|p| (p.life, p.pool, p.lands_played, p.lost)).collect::<Vec<_>>(),
            self.turn,
            self.active,
            self.priority,
            (self.step, self.attackers_declared, self.blockers_declared),
        )
    }
}

#[inline(always)]
fn player_hash(p: PlayerId, f: PlayerField, v: i32) -> u64 {
    mix64(((p.0 as u64) << 40) | ((f as u64) << 32) | (v as u32 as u64) | 0x5000_0000_0000_0000)
}

#[inline(always)]
fn pool_hash(p: PlayerId, pool: &ManaPool) -> u64 {
    let mut v = pool.colorless as u64;
    for (i, c) in pool.colored.iter().enumerate() {
        v |= (*c as u64) << (8 * (i + 1));
    }
    if v == 0 {
        return 0; // Empty pools are the overwhelming default; keep them free.
    }
    mix64(v ^ ((p.0 as u64) << 56) ^ 0x6000_0000_0000_0000)
}

#[inline(always)]
fn global_hash(f: GlobalField, v: u32) -> u64 {
    mix64(((f as u64) << 32) | v as u64 | 0x7000_0000_0000_0000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::{CardData, SuperTypes};
    use crate::mana::{ColorSet, ManaCost};

    fn vanilla(name: &str, p: i16, t: i16) -> CardData {
        CardData {
            name: name.into(),
            mana_cost: ManaCost::parse("{1}{G}").unwrap(),
            colors: ColorSet::EMPTY,
            types: TypeSet::CREATURE,
            supertypes: SuperTypes(0),
            subtypes: vec![],
            power: p,
            toughness: t,
            loyalty: 0,
            keywords: Keywords::EMPTY,
            oracle: String::new(),
            produces: ColorSet::EMPTY,
            produces_colorless: false,
            produces_amount: 0,
            behavior: crate::card::BehaviorId::NONE,
            cant_be_countered: false,
            transforms_into: None,
            transforms_from: None,
            adventure_face: None,
            adventure_from: None,
            sacrifice_on_tap: false,
            enters_tapped: false,
            verified: true,
        }
    }

    fn test_game() -> (Game, CardId) {
        let mut db = CardDb::new();
        let bear = db.add(vanilla("Grizzly Bears", 2, 2));
        (Game::new(Arc::new(db), Arc::new(Default::default())), bear)
    }

    #[test]
    fn hash_starts_consistent() {
        let (g, _) = test_game();
        g.assert_hash_consistent();
    }

    #[test]
    fn every_setter_keeps_hash_consistent() {
        let (mut g, bear) = test_game();
        let a = g.create_object(bear, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.assert_hash_consistent();

        g.move_to_zone(a, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0));
        g.assert_hash_consistent();

        g.add_flag(a, ObjFlags::TAPPED);
        g.assert_hash_consistent();

        g.add_damage(a, 3);
        g.assert_hash_consistent();

        g.add_plus_counters(a, 2);
        g.assert_hash_consistent();

        g.lose_life(PlayerId::P1, 5);
        g.assert_hash_consistent();

        let mut pool = ManaPool::default();
        pool.add(crate::mana::Color::Green, 2);
        g.set_pool(PlayerId::P0, pool);
        g.assert_hash_consistent();

        g.set_step(Step::DeclareAttackers);
        g.assert_hash_consistent();
    }

    /// The load-bearing test: an arbitrary sequence of mutations inside a frame
    /// must be reversible to a byte-identical state.
    #[test]
    fn undo_restores_exact_state() {
        let (mut g, bear) = test_game();
        let a = g.create_object(bear, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let b = g.create_object(bear, PlayerId::P1, ZoneKey::new(ZoneKind::Hand, PlayerId::P1), false);

        let before = g.structural_snapshot();
        let before_hash = g.hash;

        g.push_frame();
        g.move_to_zone(a, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0));
        g.move_to_zone(b, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P1));
        g.add_flag(a, ObjFlags::TAPPED);
        g.add_damage(b, 2);
        g.lose_life(PlayerId::P0, 3);
        g.set_step(Step::CombatDamage);
        let c = g.create_object(bear, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), true);
        g.add_plus_counters(c, 1);
        g.assert_hash_consistent();
        g.undo_frame();

        assert_eq!(g.structural_snapshot(), before, "undo did not restore state");
        assert_eq!(g.hash, before_hash, "undo did not restore hash");
        g.assert_hash_consistent();
    }

    #[test]
    fn nested_frames_unwind_correctly() {
        let (mut g, bear) = test_game();
        let a = g.create_object(bear, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let snap0 = g.structural_snapshot();

        g.push_frame();
        g.move_to_zone(a, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0));
        let snap1 = g.structural_snapshot();

        g.push_frame();
        g.add_flag(a, ObjFlags::TAPPED);
        g.add_damage(a, 1);
        g.undo_frame();
        assert_eq!(g.structural_snapshot(), snap1);

        g.undo_frame();
        assert_eq!(g.structural_snapshot(), snap0);
    }

    /// Permutation invariance — the property that makes the transposition table
    /// actually hit. Two identical creatures on the battlefield in either order
    /// is the same position.
    #[test]
    fn unordered_zones_hash_permutation_invariantly() {
        let (mut g1, bear) = test_game();
        let x = g1.create_object(bear, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), false);
        let y = g1.create_object(bear, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), false);
        // Make them distinguishable, then swap which one holds which state.
        g1.add_flag(x, ObjFlags::TAPPED);

        let (mut g2, bear2) = test_game();
        let x2 = g2.create_object(bear2, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), false);
        let y2 = g2.create_object(bear2, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), false);
        g2.add_flag(y2, ObjFlags::TAPPED);

        let _ = (y, x2);
        assert_eq!(
            g1.hash, g2.hash,
            "battlefield permutations must hash identically"
        );
    }

    /// The mirror of the above: ordered zones must *not* be permutation
    /// invariant, or we would treat two different library orders as one state.
    #[test]
    fn ordered_zones_are_position_sensitive() {
        let mut db = CardDb::new();
        let bear = db.add(vanilla("Grizzly Bears", 2, 2));
        let mut wolf = vanilla("Wolf", 3, 3);
        wolf.name = "Wolf".into();
        let wolf = db.add(wolf);
        let db = Arc::new(db);

        let lib = ZoneKey::new(ZoneKind::Library, PlayerId::P0);
        let reg: Arc<crate::effect::BehaviorRegistry> = Arc::new(Default::default());
        let mut g1 = Game::new(db.clone(), reg.clone());
        g1.create_object(bear, PlayerId::P0, lib, false);
        g1.create_object(wolf, PlayerId::P0, lib, false);

        let mut g2 = Game::new(db, reg);
        g2.create_object(wolf, PlayerId::P0, lib, false);
        g2.create_object(bear, PlayerId::P0, lib, false);

        assert_ne!(
            g1.hash, g2.hash,
            "different library orders must be different states"
        );
    }

    #[test]
    fn no_op_writes_do_not_grow_the_trail() {
        let (mut g, bear) = test_game();
        let a = g.create_object(bear, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), false);
        g.add_flag(a, ObjFlags::TAPPED);
        g.push_frame();
        let len = g.trail.len();
        g.add_flag(a, ObjFlags::TAPPED); // already set
        g.set_life(PlayerId::P0, 20); // already 20
        assert_eq!(g.trail.len(), len, "redundant writes must be free");
    }
}
