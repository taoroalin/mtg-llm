//! Identifier types.
//!
//! Everything is a small integer index into a flat arena. No `Rc`, no `RefCell`,
//! no pointers between game objects anywhere in the core: the whole state must be
//! trivially copyable, hashable, and journalable, and pointer-chasing would defeat
//! all three.

/// Index into the per-match card table (`CardDb`).
///
/// Deliberately `u16` and deliberately *per-match*: a game only ever sees the
/// cards in the two decks plus whatever they can produce, which is a couple
/// hundred entries, not the tens of thousands in a full set corpus. Interning to
/// a dense per-match range is what lets the card table live in L1/L2.
pub type CardId = u16;

/// A game object: a card, token, or copy on the stack.
///
/// `u16` gives room for two 60-card decks plus a wide token board with an order
/// of magnitude of headroom, while keeping the object arrays small enough that
/// the whole hot state fits in L1.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ObjId(pub u16);

impl ObjId {
    pub const NONE: ObjId = ObjId(u16::MAX);
    #[inline(always)]
    pub fn is_none(self) -> bool {
        self.0 == u16::MAX
    }
    #[inline(always)]
    pub fn is_some(self) -> bool {
        self.0 != u16::MAX
    }
    #[inline(always)]
    pub fn idx(self) -> usize {
        self.0 as usize
    }
}

/// Maximum objects in one game. Sized so every hot SoA column is a small,
/// cache-resident array; exceeding it is a hard error rather than a realloc,
/// because a realloc mid-search would invalidate the arena assumptions.
pub const MAX_OBJECTS: usize = 512;

/// Two-player only for now. Multiplayer changes priority order, the APNAP rule,
/// and combat targeting in ways that are not worth abstracting over before the
/// two-player case is correct.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct PlayerId(pub u8);

impl PlayerId {
    pub const P0: PlayerId = PlayerId(0);
    pub const P1: PlayerId = PlayerId(1);
    pub const NONE: PlayerId = PlayerId(u8::MAX);

    #[inline(always)]
    pub fn idx(self) -> usize {
        self.0 as usize
    }
    /// Two-player opponent. Cheaper than a lookup and branchless.
    #[inline(always)]
    pub fn opponent(self) -> PlayerId {
        PlayerId(self.0 ^ 1)
    }
    #[inline(always)]
    pub fn is_none(self) -> bool {
        self.0 == u8::MAX
    }
}

pub const NUM_PLAYERS: usize = 2;

/// The zones a game object can occupy (CR 400).
///
/// The `ordered()` distinction is the single most important property here: it
/// decides whether a zone's contribution to the state hash is
/// permutation-invariant. Getting this wrong silently destroys transposition
/// table hit rate, which is the difference between solving a position and not.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[repr(u8)]
pub enum ZoneKind {
    Library = 0,
    Hand = 1,
    Battlefield = 2,
    Graveyard = 3,
    Exile = 4,
    Stack = 5,
    Command = 6,
    /// Triggered abilities that have triggered but not yet been put on the
    /// stack (CR 603.3).
    ///
    /// Not a real zone in the rules — a triggered ability is nowhere until it
    /// goes on the stack. Modelling it as one means the waiting abilities are
    /// journaled, hashed, and undone by exactly the same machinery as
    /// everything else, instead of needing a parallel queue with its own undo
    /// path. Ordered, per-player, so APNAP ordering falls out directly.
    PendingTrigger = 7,
}

pub const NUM_ZONE_KINDS: usize = 8;

impl ZoneKind {
    /// Whether the position of an object within the zone is part of game state.
    ///
    /// Library order matters (you draw off the top). Stack order matters (LIFO).
    /// Graveyard order matters for a small number of cards, and we pay for it
    /// rather than be subtly wrong.
    ///
    /// Hand, battlefield, and exile are unordered: two states that differ only by
    /// permuting objects within them are *the same state*, and must hash
    /// identically or search will re-explore transpositions forever.
    #[inline(always)]
    pub const fn ordered(self) -> bool {
        matches!(
            self,
            ZoneKind::Library
                | ZoneKind::Stack
                | ZoneKind::Graveyard
                | ZoneKind::PendingTrigger
        )
    }

    /// Whether objects in this zone are publicly visible to both players.
    /// Drives which zones need hidden-information handling.
    #[inline(always)]
    pub const fn public(self) -> bool {
        matches!(
            self,
            ZoneKind::Battlefield | ZoneKind::Graveyard | ZoneKind::Stack | ZoneKind::Command
        )
    }
}

/// A concrete zone instance: a kind plus the player it belongs to.
///
/// The shared zones (battlefield, stack, exile) are stored under `PlayerId::P0`
/// by convention so that every zone is addressable by the same `(kind, player)`
/// pair and the zone table stays a flat array.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ZoneKey {
    pub kind: ZoneKind,
    pub player: PlayerId,
}

impl ZoneKey {
    #[inline(always)]
    pub fn new(kind: ZoneKind, player: PlayerId) -> Self {
        // Shared zones collapse to a single slot regardless of the caller's
        // player, so callers never have to remember which zones are shared.
        let player = if kind.shared() { PlayerId::P0 } else { player };
        ZoneKey { kind, player }
    }
    #[inline(always)]
    pub fn slot(self) -> usize {
        self.kind as usize * NUM_PLAYERS + self.player.idx()
    }
}

impl ZoneKind {
    #[inline(always)]
    pub const fn shared(self) -> bool {
        matches!(self, ZoneKind::Battlefield | ZoneKind::Stack | ZoneKind::Exile)
    }
}

pub const NUM_ZONE_SLOTS: usize = NUM_ZONE_KINDS * NUM_PLAYERS;

/// Steps and phases (CR 500). Ordered so `as u8` comparisons express turn
/// progression directly, which the constraint system relies on for rules like
/// "never act before combat".
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[repr(u8)]
pub enum Step {
    Untap = 0,
    Upkeep = 1,
    Draw = 2,
    PreCombatMain = 3,
    BeginCombat = 4,
    DeclareAttackers = 5,
    DeclareBlockers = 6,
    /// The first-strike combat damage step (CR 510.4). Only exists when a
    /// creature in combat has first or double strike; otherwise skipped, and
    /// players receive priority between the two damage steps.
    FirstStrikeDamage = 7,
    CombatDamage = 8,
    EndCombat = 9,
    PostCombatMain = 10,
    EndStep = 11,
    Cleanup = 12,
}

pub const NUM_STEPS: usize = 13;

impl Step {
    /// Steps where no player receives priority unless something is waiting
    /// (CR 502.1, 514.1). Skipping these outright removes a large fraction of
    /// nodes from the search tree for free.
    #[inline(always)]
    pub const fn skips_priority(self) -> bool {
        matches!(self, Step::Untap | Step::Cleanup)
    }

    #[inline(always)]
    pub const fn is_main(self) -> bool {
        matches!(self, Step::PreCombatMain | Step::PostCombatMain)
    }

    #[inline(always)]
    pub const fn is_combat(self) -> bool {
        matches!(
            self,
            Step::BeginCombat
                | Step::DeclareAttackers
                | Step::DeclareBlockers
                | Step::FirstStrikeDamage
                | Step::CombatDamage
                | Step::EndCombat
        )
    }

    /// The next step in turn order, or `None` at end of turn.
    #[inline(always)]
    pub fn next(self) -> Option<Step> {
        if self == Step::Cleanup {
            None
        } else {
            // Safe: every discriminant below Cleanup has a successor, and the
            // enum is a contiguous 0..=12 range.
            Some(unsafe { core::mem::transmute::<u8, Step>(self as u8 + 1) })
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Step::Untap => "untap",
            Step::Upkeep => "upkeep",
            Step::Draw => "draw",
            Step::PreCombatMain => "main1",
            Step::BeginCombat => "begin_combat",
            Step::DeclareAttackers => "declare_attackers",
            Step::DeclareBlockers => "declare_blockers",
            Step::FirstStrikeDamage => "first_strike_damage",
            Step::CombatDamage => "combat_damage",
            Step::EndCombat => "end_combat",
            Step::PostCombatMain => "main2",
            Step::EndStep => "end",
            Step::Cleanup => "cleanup",
        }
    }
}
