//! The card behavior framework.
//!
//! Deliberately **not** a bytecode VM. Two mechanisms, and a card uses whichever
//! fits:
//!
//! 1. [`Effect`] — a plain enum of the things cards commonly do, interpreted
//!    directly. A card whose text is "deal 3 damage to any target" is one line
//!    of data and needs no code at all. Most of any set lands here.
//! 2. [`CardBehavior`] — a trait with a `resolve` method written in ordinary
//!    Rust. Anything the enum does not express cleanly gets a hand-written impl
//!    with the full engine available. No expressiveness ceiling, no interpreter
//!    to extend, and the compiler type-checks it.
//!
//! The enum exists to keep the long tail of simple cards from being 300 nearly
//! identical `impl` blocks — not to be a universal language. When a card starts
//! to strain it, write the Rust.

use crate::ids::{ObjId, PlayerId, ZoneKind};
use crate::state::{Game, ObjFlags};

/// The events that can trigger an ability.
///
/// A card declares which of these it cares about via
/// [`CardBehavior::triggers_on`]; the rules engine then creates a real ability
/// object and puts it on the stack (CR 603.3), rather than running the effect
/// inline at the moment of the event. That distinction is observable whenever a
/// player could respond to the trigger, so it is not a detail worth cutting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum TriggerKind {
    EntersBattlefield = 1,
    Dies = 2,
    Upkeep = 3,
    Attacks = 4,
    EndStep = 5,
    /// The controller cast a noncreature spell. `ResolveCtx::x` carries the
    /// mana spent to cast it, for the "if at least four mana was spent" family.
    CastNoncreature = 6,
    /// A land entered under the watcher's controller ("landfall").
    /// `ResolveCtx::x` carries the entering object's id.
    YourLandEnters = 7,
    /// Another creature entered under the watcher's controller.
    /// `ResolveCtx::x` carries the entering object's id.
    OtherCreatureEnters = 8,
    /// The watcher's controller gained life. `ResolveCtx::x` is the amount.
    YouGainLife = 9,
    /// A permanent died — fired to every permanent, including (specially) the
    /// dead one itself. `ResolveCtx::x` carries the dead object's id; the
    /// watcher decides whether it cares.
    SomethingDied = 10,
    /// A creature of the watcher's controller dealt combat damage to a player.
    /// `ResolveCtx::x` carries the dealing creature's id.
    CombatDamageToPlayer = 11,
    /// A saga chapter (CR 714). `ResolveCtx::x` is the chapter number.
    Chapter = 12,
    /// Beginning of combat on the watcher's controller's turn (CR 507.1).
    BeginCombat = 13,
    /// The watcher's controller attacked with one or more creatures — fired
    /// once per combat, not per attacker ("whenever you attack", CR 508.1).
    YouAttack = 14,
    /// An artifact entered under the watcher's controller.
    /// `ResolveCtx::x` carries the entering object's id.
    YourArtifactEnters = 15,
    /// An opponent of the watcher's controller gained control of a permanent
    /// from that controller ("whenever an opponent gains control of a
    /// permanent from you"). Fired to the loser's permanents *after* the
    /// change, per CR 603.3a's post-event evaluation — so the moved permanent
    /// itself, now under the opponent, does not see its own departure.
    /// `ResolveCtx::x` carries the moved object's id. Fired for any control
    /// change, including an until-end-of-turn effect expiring at cleanup
    /// (reverting is the *owner* gaining control from the thief).
    LosesControl = 16,
    /// A battlefield object was dealt damage (combat or otherwise).
    /// `ResolveCtx::x` carries the damaged object's id; the watcher decides
    /// whether it cares (Sleep Magic's "when enchanted creature is dealt
    /// damage").
    TookDamage = 17,
    /// The watcher's controller cast a spell they don't own (Vaan's
    /// "whenever you cast a spell you don't own").
    YouCastUnowned = 18,
    /// The watcher's controller scried or surveiled — fired once per
    /// scry/surveil event via `rules::on_scry_or_surveil` (Matoya).
    YouSurveil = 19,
    /// A player sacrificed a creature. `ResolveCtx::x` carries the
    /// sacrificed object's id; the watcher decides whether it cares
    /// (Zodiark's "whenever a player sacrifices another creature"). Fired
    /// to every battlefield watcher via `rules::sacrifice_permanent`.
    CreatureSacrificed = 20,
    /// A reflexive trigger ("When you do ...", "When you search your
    /// library this way ..."), queued explicitly by the behavior that owns
    /// it mid-resolution. `ResolveCtx::x` is a behavior-defined payload;
    /// targets come from `trigger_targets` as usual.
    Reflexive = 21,
    /// The watcher's controller cast a creature spell. `ResolveCtx::x`
    /// carries the spell object's id (Torgal's "your first Human creature
    /// spell each turn", gated by `once_per_turn_trigger`).
    YouCastCreature = 22,
    /// The watcher's controller drew their third card this turn — fired
    /// exactly once, at the third draw (Astrologian's Planisphere).
    ThirdDraw = 23,
    /// One or more cards left the watcher's controller's graveyard —
    /// fired once per event via `rules::on_left_graveyard` (Fang).
    LeftGraveyard = 24,
    /// End of combat on the watcher's controller's turn (CR 511) —
    /// Sidequest: Play Blitzball's transform check.
    EndCombat = 25,
    /// Beginning of the watcher's controller's precombat main phase
    /// ("your first main phase" — Sidequest: Raise a Chocobo).
    FirstMain = 26,
    /// An opponent of the watcher's controller lost life. `ResolveCtx::x`
    /// is the amount; fired via `rules::lose_life` (Kefka, Ruler of Ruin's
    /// "whenever an opponent loses life during your turn").
    OpponentLostLife = 27,
    /// The watcher's controller cast a legendary spell, any type.
    /// `ResolveCtx::x` carries the spell object's id (Venat's once-a-turn
    /// draw).
    YouCastLegendary = 28,
    /// This object dealt damage. `ResolveCtx::x` is the amount actually
    /// dealt by the event (Cecil, Dark Knight's Darkness). Fired from the
    /// combat damage loop and the fight helper — the two doors through
    /// which a creature itself deals damage.
    DealtDamage = 29,
}

impl TriggerKind {
    pub const ALL: [TriggerKind; 29] = [
        TriggerKind::EntersBattlefield,
        TriggerKind::Dies,
        TriggerKind::Upkeep,
        TriggerKind::Attacks,
        TriggerKind::EndStep,
        TriggerKind::CastNoncreature,
        TriggerKind::YourLandEnters,
        TriggerKind::OtherCreatureEnters,
        TriggerKind::YouGainLife,
        TriggerKind::SomethingDied,
        TriggerKind::CombatDamageToPlayer,
        TriggerKind::Chapter,
        TriggerKind::BeginCombat,
        TriggerKind::YouAttack,
        TriggerKind::YourArtifactEnters,
        TriggerKind::LosesControl,
        TriggerKind::TookDamage,
        TriggerKind::YouCastUnowned,
        TriggerKind::YouSurveil,
        TriggerKind::CreatureSacrificed,
        TriggerKind::Reflexive,
        TriggerKind::YouCastCreature,
        TriggerKind::ThirdDraw,
        TriggerKind::LeftGraveyard,
        TriggerKind::EndCombat,
        TriggerKind::FirstMain,
        TriggerKind::OpponentLostLife,
        TriggerKind::YouCastLegendary,
        TriggerKind::DealtDamage,
    ];

    #[inline(always)]
    pub fn from_u8(v: u8) -> Option<TriggerKind> {
        match v {
            1 => Some(TriggerKind::EntersBattlefield),
            2 => Some(TriggerKind::Dies),
            3 => Some(TriggerKind::Upkeep),
            4 => Some(TriggerKind::Attacks),
            5 => Some(TriggerKind::EndStep),
            6 => Some(TriggerKind::CastNoncreature),
            7 => Some(TriggerKind::YourLandEnters),
            8 => Some(TriggerKind::OtherCreatureEnters),
            9 => Some(TriggerKind::YouGainLife),
            10 => Some(TriggerKind::SomethingDied),
            11 => Some(TriggerKind::CombatDamageToPlayer),
            12 => Some(TriggerKind::Chapter),
            13 => Some(TriggerKind::BeginCombat),
            14 => Some(TriggerKind::YouAttack),
            15 => Some(TriggerKind::YourArtifactEnters),
            16 => Some(TriggerKind::LosesControl),
            17 => Some(TriggerKind::TookDamage),
            18 => Some(TriggerKind::YouCastUnowned),
            19 => Some(TriggerKind::YouSurveil),
            20 => Some(TriggerKind::CreatureSacrificed),
            21 => Some(TriggerKind::Reflexive),
            22 => Some(TriggerKind::YouCastCreature),
            23 => Some(TriggerKind::ThirdDraw),
            24 => Some(TriggerKind::LeftGraveyard),
            25 => Some(TriggerKind::EndCombat),
            26 => Some(TriggerKind::FirstMain),
            27 => Some(TriggerKind::OpponentLostLife),
            28 => Some(TriggerKind::YouCastLegendary),
            29 => Some(TriggerKind::DealtDamage),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            TriggerKind::EntersBattlefield => "enters the battlefield",
            TriggerKind::Dies => "dies",
            TriggerKind::Upkeep => "at upkeep",
            TriggerKind::Attacks => "attacks",
            TriggerKind::EndStep => "at end step",
            TriggerKind::CastNoncreature => "cast a noncreature spell",
            TriggerKind::YourLandEnters => "a land entered",
            TriggerKind::OtherCreatureEnters => "another creature entered",
            TriggerKind::YouGainLife => "gained life",
            TriggerKind::SomethingDied => "a permanent died",
            TriggerKind::CombatDamageToPlayer => "dealt combat damage to a player",
            TriggerKind::Chapter => "chapter",
            TriggerKind::BeginCombat => "at the beginning of combat",
            TriggerKind::YouAttack => "you attacked",
            TriggerKind::YourArtifactEnters => "an artifact entered",
            TriggerKind::LosesControl => "an opponent gained control from you",
            TriggerKind::TookDamage => "took damage",
            TriggerKind::YouCastUnowned => "cast a spell you don't own",
            TriggerKind::YouSurveil => "scried or surveiled",
            TriggerKind::CreatureSacrificed => "a creature was sacrificed",
            TriggerKind::Reflexive => "when you do",
            TriggerKind::YouCastCreature => "cast a creature spell",
            TriggerKind::ThirdDraw => "drew a third card",
            TriggerKind::LeftGraveyard => "cards left the graveyard",
            TriggerKind::EndCombat => "at end of combat",
            TriggerKind::FirstMain => "at the first main phase",
            TriggerKind::OpponentLostLife => "an opponent lost life",
            TriggerKind::YouCastLegendary => "cast a legendary spell",
            TriggerKind::DealtDamage => "dealt damage",
        }
    }
}

/// What a spell or ability can point at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TargetKind {
    AnyTarget,
    Creature,
    CreatureOrPlaneswalker,
    Player,
    Permanent,
    NonlandPermanent,
    Artifact,
    Enchantment,
    ArtifactOrEnchantment,
    ArtifactOrCreature,
    Land,
    SpellOnStack,
    CardInGraveyard,
    /// A card in exile. Almost always combined with a source-aware filter
    /// ("exiled with this").
    CardInExile,
}

/// One target requirement on a spell or ability. Multi-target spells list
/// several; `optional` covers "up to one target".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetRequirement {
    pub kind: TargetKind,
    pub optional: bool,
    /// Restrict to permanents controlled by the opponent of the caster, which
    /// covers the very common "target creature an opponent controls".
    pub opponent_only: bool,
    /// Restrict to the caster's own permanents ("target creature you control").
    pub your_only: bool,
}

impl TargetRequirement {
    pub fn new(kind: TargetKind) -> Self {
        TargetRequirement {
            kind,
            optional: false,
            opponent_only: false,
            your_only: false,
        }
    }
    pub fn opponent(mut self) -> Self {
        self.opponent_only = true;
        self
    }
    pub fn yours(mut self) -> Self {
        self.your_only = true;
        self
    }
    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }
}

/// A battlefield grant to cast a specific card out of the graveyard.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GraveCastGrant {
    /// Life paid in addition to the spell's other costs.
    pub extra_life: i32,
    /// "That artifact enters with a finality counter on it."
    pub finality: bool,
}

/// What a ward asks of the spell's controller (CR 702.21).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WardCost {
    /// "Ward {N}" — generic mana.
    Mana(u8),
    /// "Ward—Pay life equal to this creature's power."
    LifeEqualPower,
}

/// A chosen target: either an object or a player.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Object(ObjId),
    Player(PlayerId),
    None,
}

impl Target {
    pub fn object(self) -> Option<ObjId> {
        match self {
            Target::Object(o) => Some(o),
            _ => None,
        }
    }
    pub fn player(self) -> Option<PlayerId> {
        match self {
            Target::Player(p) => Some(p),
            _ => None,
        }
    }
}

/// Which objects an effect applies to when it is not targeted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    /// The nth declared target of the spell.
    Target(u8),
    /// The permanent the ability is printed on.
    SelfPermanent,
    AllCreatures,
    CreaturesYouControl,
    CreaturesOpponentControls,
    AllPermanents,
    You,
    Opponent,
    EachPlayer,
}

/// The generic effect vocabulary.
///
/// New variants are added when several cards want the same thing. A one-off goes
/// in a `CardBehavior` impl instead — that boundary keeps the enum from turning
/// into an accidental programming language.
#[derive(Clone, Debug)]
pub enum Effect {
    DealDamage { amount: i32, to: Scope },
    GainLife { amount: i32, to: Scope },
    LoseLife { amount: i32, to: Scope },
    DrawCards { count: u32, who: Scope },
    Destroy { what: Scope },
    Exile { what: Scope },
    Tap { what: Scope },
    Untap { what: Scope },
    /// Pump until end of turn. The duration is handled by the end-of-turn
    /// cleanup rather than by a persistent effect list, which keeps the common
    /// case off the layer machinery entirely.
    PumpUntilEndOfTurn { power: i16, toughness: i16, what: Scope },
    PutPlusCounters { count: i16, what: Scope },
    ReturnToHand { what: Scope },
    Mill { count: u32, who: Scope },
    /// Create `count` copies of a token described by a card in the match table.
    CreateToken { card_name: &'static str, count: u32, who: Scope },
    /// Grant keywords until end of turn ("gains trample until end of turn").
    GrantKeywordsUntilEndOfTurn { keywords: crate::card::Keywords, what: Scope },
    /// Counter the targeted spell.
    CounterSpell { target: u8 },
    /// Sequence several effects. Present so a single `Effect` can be the unit of
    /// composition without every card carrying a `Vec`.
    Sequence(Vec<Effect>),
}

/// How one step of a resolution ended.
///
/// # Mid-resolution choices
///
/// The engine never parks a continuation on the Rust call stack — the undo
/// journal could not reverse it and the hash could not see it. Instead a
/// resolution that needs a player's input returns [`Resolution::NeedsChoice`]:
/// the object stays on top of the stack with a journaled choice word (who
/// picks, and a stage counter), the turn machine surfaces the pick as an
/// ordinary decision, and each pick applies its consequences immediately and
/// returns the next `Resolution`. Because every pick takes effect at once, the
/// stage counter is the *entire* continuation — there is no side buffer, so
/// suspension is exactly reversible and hashes like any other state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Resolution {
    Done,
    /// `player` must pick; `stage` is handed back to the behavior.
    NeedsChoice { player: PlayerId, stage: u16 },
}

/// One selectable option for a pending choice.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    /// A concrete object — a card in hand to discard, a permanent to
    /// sacrifice, a card found in a library.
    Object(ObjId),
    /// A small ordinal — a mode, a scry position, an amount.
    Index(u8),
    /// Decline an optional part ("you may ...").
    Decline,
}

/// Everything an effect needs to know about why it is running.
#[derive(Clone, Debug)]
pub struct ResolveCtx {
    /// The spell or ability object being resolved.
    pub source: ObjId,
    pub controller: PlayerId,
    pub targets: Vec<Target>,
    /// Value chosen for `X` at cast time, if any.
    pub x: u32,
}

impl ResolveCtx {
    pub fn target(&self, i: u8) -> Target {
        self.targets.get(i as usize).copied().unwrap_or(Target::None)
    }
}

/// Resolve a `Scope` to the concrete objects it covers.
pub fn resolve_scope(g: &Game, ctx: &ResolveCtx, scope: Scope) -> Vec<ObjId> {
    let you = ctx.controller;
    match scope {
        Scope::Target(i) => ctx.target(i).object().into_iter().collect(),
        Scope::SelfPermanent => vec![ctx.source],
        Scope::AllCreatures => g
            .battlefield()
            .iter()
            .copied()
            .filter(|o| g.is_creature(*o))
            .collect(),
        Scope::CreaturesYouControl => g.creatures_of(you).collect(),
        Scope::CreaturesOpponentControls => g.creatures_of(you.opponent()).collect(),
        Scope::AllPermanents => g.battlefield().to_vec(),
        Scope::You | Scope::Opponent | Scope::EachPlayer => vec![],
    }
}

/// Resolve a `Scope` to the players it covers.
pub fn resolve_scope_players(ctx: &ResolveCtx, scope: Scope) -> Vec<PlayerId> {
    let you = ctx.controller;
    match scope {
        Scope::You => vec![you],
        Scope::Opponent => vec![you.opponent()],
        Scope::EachPlayer => vec![you, you.opponent()],
        Scope::Target(i) => ctx.target(i).player().into_iter().collect(),
        _ => vec![],
    }
}

/// Interpret one generic effect.
pub fn apply_effect(g: &mut Game, ctx: &ResolveCtx, effect: &Effect) {
    match effect {
        Effect::Sequence(list) => {
            for e in list {
                apply_effect(g, ctx, e);
            }
        }
        Effect::DealDamage { amount, to } => {
            let mut dealt = 0i32;
            let deathtouch = g.keywords(ctx.source).has(crate::card::Keywords::DEATHTOUCH);
            for o in resolve_scope(g, ctx, *to) {
                if !g.on_battlefield(o) {
                    continue;
                }
                let (vo, _, amt) =
                    crate::rules::replace_damage(g, ctx.source, Some(o), None, *amount);
                if let Some(v) = vo {
                    if g.on_battlefield(v) && amt > 0 {
                        g.add_damage(v, amt as u16);
                        crate::rules::on_damage_dealt(g, v);
                        if deathtouch {
                            g.add_flag(v, ObjFlags::DEALT_DEATHTOUCH);
                        }
                        dealt += amt;
                    }
                }
            }
            for p in resolve_scope_players(ctx, *to) {
                let (vo, vp, amt) =
                    crate::rules::replace_damage(g, ctx.source, None, Some(p), *amount);
                if let Some(v) = vo {
                    if g.on_battlefield(v) && amt > 0 {
                        g.add_damage(v, amt as u16);
                        crate::rules::on_damage_dealt(g, v);
                        if deathtouch {
                            g.add_flag(v, ObjFlags::DEALT_DEATHTOUCH);
                        }
                        dealt += amt;
                    }
                }
                if let Some(p) = vp {
                    crate::rules::lose_life(g, p, amt);
                    dealt += amt;
                }
            }
            // Lifelink applies to damage from any source with the keyword
            // (CR 702.15), including non-combat damage — for the amount
            // actually dealt after replacements.
            if dealt > 0 && g.keywords(ctx.source).has(crate::card::Keywords::LIFELINK) {
                crate::rules::gain_life(g, ctx.controller, dealt);
            }
        }
        Effect::GainLife { amount, to } => {
            for p in resolve_scope_players(ctx, *to) {
                crate::rules::gain_life(g, p, *amount);
            }
        }
        Effect::LoseLife { amount, to } => {
            for p in resolve_scope_players(ctx, *to) {
                crate::rules::lose_life(g, p, *amount);
            }
        }
        Effect::DrawCards { count, who } => {
            for p in resolve_scope_players(ctx, *who) {
                for _ in 0..*count {
                    crate::rules::draw_card(g, p);
                }
            }
        }
        Effect::Destroy { what } => {
            for o in resolve_scope(g, ctx, *what) {
                if g.on_battlefield(o)
                    && !g.keywords(o).has(crate::card::Keywords::INDESTRUCTIBLE)
                {
                    crate::rules::destroy_permanent(g, o);
                }
            }
        }
        Effect::Exile { what } => {
            for o in resolve_scope(g, ctx, *what) {
                let owner = g.objects.owner[o.idx()];
                g.move_to_zone(o, crate::ids::ZoneKey::new(ZoneKind::Exile, owner));
            }
        }
        Effect::Tap { what } => {
            for o in resolve_scope(g, ctx, *what) {
                if g.on_battlefield(o) {
                    g.add_flag(o, ObjFlags::TAPPED);
                }
            }
        }
        Effect::Untap { what } => {
            for o in resolve_scope(g, ctx, *what) {
                if g.on_battlefield(o) {
                    // Through the stun-aware path (CR 703.4m).
                    crate::rules::untap(g, o);
                }
            }
        }
        Effect::PumpUntilEndOfTurn {
            power,
            toughness,
            what,
        } => {
            for o in resolve_scope(g, ctx, *what) {
                if g.on_battlefield(o) {
                    g.pump_until_eot(o, *power, *toughness);
                }
            }
        }
        Effect::PutPlusCounters { count, what } => {
            for o in resolve_scope(g, ctx, *what) {
                if g.on_battlefield(o) {
                    crate::rules::put_plus_counters(g, o, *count);
                }
            }
        }
        Effect::ReturnToHand { what } => {
            for o in resolve_scope(g, ctx, *what) {
                let owner = g.objects.owner[o.idx()];
                if g.has_flag(o, ObjFlags::TOKEN) {
                    // A token that leaves the battlefield ceases to exist
                    // (CR 111.7); moving it to a hand would be wrong.
                    g.move_to_zone(o, crate::ids::ZoneKey::new(ZoneKind::Exile, owner));
                } else {
                    g.move_to_zone(o, crate::ids::ZoneKey::new(ZoneKind::Hand, owner));
                }
            }
        }
        Effect::Mill { count, who } => {
            for p in resolve_scope_players(ctx, *who) {
                crate::rules::mill_cards(g, p, *count);
            }
        }
        Effect::CreateToken {
            card_name,
            count,
            who,
        } => {
            let Some(card) = g.db.find_by_name(card_name) else {
                debug_assert!(false, "token '{card_name}' missing from match card table");
                return;
            };
            for p in resolve_scope_players(ctx, *who) {
                for _ in 0..*count {
                    let t = g.create_object(
                        card,
                        p,
                        crate::ids::ZoneKey::new(ZoneKind::Battlefield, p),
                        true,
                    );
                    g.add_flag(t, ObjFlags::SUMMONING_SICK);
                    crate::rules::on_permanent_entered(g, t);
                }
                if *count > 0 {
                    // One creation event per player scope: replacements may
                    // append a bonus token (Quina, CR 614.5).
                    crate::rules::token_event_bonus(g, p);
                }
            }
        }
        Effect::GrantKeywordsUntilEndOfTurn { keywords, what } => {
            for o in resolve_scope(g, ctx, *what) {
                if g.on_battlefield(o) {
                    g.grant_keywords_until_eot(o, *keywords);
                }
            }
        }
        Effect::CounterSpell { target } => {
            if let Some(o) = ctx.target(*target).object() {
                // "This spell can't be countered" is printed data (CR 608.2).
                if g.card(o).cant_be_countered {
                    return;
                }
                if g.zone_of(o) == ZoneKind::Stack {
                    let owner = g.objects.owner[o.idx()];
                    // A countered spell's mode and X stamps must not follow it
                    // to the graveyard, or two otherwise-identical states
                    // would hash apart on how a dead spell was once cast.
                    g.set_ability_kind(o, 0);
                    g.set_x_value(o, 0);
                    // A flashbacked spell leaving the stack goes to exile
                    // instead, countered or not (CR 702.34a).
                    let zone = if g.has_flag(o, ObjFlags::FLASHBACK) {
                        ZoneKind::Exile
                    } else {
                        ZoneKind::Graveyard
                    };
                    g.move_to_zone(o, crate::ids::ZoneKey::new(zone, owner));
                }
            }
        }
    }
}

/// One activated ability: costs, targets, effects (CR 602).
///
/// Mana abilities do NOT go through this — they stay in `CardData::produces`,
/// on the mana-solver fast path. This is for everything with a colon that does
/// more than add mana.
#[derive(Clone)]
pub struct AbilitySpec {
    pub mana: crate::mana::ManaCost,
    /// {T} in the cost. Implies untapped, and no summoning sickness for
    /// creatures (CR 302.6).
    pub tap_self: bool,
    /// "..., Sacrifice this <thing>:" in the cost.
    pub sacrifice_self: bool,
    /// "..., Exile this <thing>:" in the cost. Unlike sacrificing, exiling as
    /// a cost is not a death: no dies triggers, straight to exile.
    pub exile_self: bool,
    /// "Sacrifice another <filter>:" — the activation chooses which.
    pub sacrifice_other: Option<fn(&Game, ObjId) -> bool>,
    /// How many permanents `sacrifice_other` consumes ("Sacrifice two
    /// artifacts:" is the same filter with a count of 2). Ignored when
    /// `sacrifice_other` is `None`.
    pub sacrifice_other_n: u8,
    /// "Pay N life:".
    pub life: i32,
    /// "Activate only as a sorcery."
    pub sorcery_only: bool,
    pub targets: Vec<TargetRequirement>,
    /// Per-target refinements beyond the `TargetKind` grid. The second
    /// argument is the ability's source, so a filter can express
    /// relationships like "exiled with this permanent".
    pub target_filters: Vec<Option<fn(&Game, ObjId, ObjId) -> bool>>,
    /// Run on resolution unless the behavior overrides `resolve_activated`.
    pub effects: Vec<Effect>,
    /// A mana ability (CR 605): activating adds this color to the pool
    /// immediately, with no stack object and no priority round. Used for
    /// costed mana abilities the tap-solver cannot fold in
    /// ("{1}, {T}: Add one mana of any color" is five of these, one per
    /// color).
    pub adds_mana: Option<crate::mana::Color>,
    /// Multi-mana variant ("add X in any combination of {U} and/or {R}" is
    /// one spec per split). Non-empty implies a mana ability.
    pub adds_mana_multi: Vec<(crate::mana::Color, u8)>,
    /// "Activate only once each turn."
    pub once_per_turn: bool,
    /// "Activate only during your turn."
    pub your_turn_only: bool,
    /// "Activate only if <game condition>" — an arbitrary availability gate
    /// checked at activation time (Blitzball's "only if an opponent was
    /// dealt combat damage by a legendary creature this turn").
    pub available: Option<fn(&Game, ObjId) -> bool>,
    /// X in the activation cost: each point of X costs `x_weight` generic
    /// mana ({X}{X} is weight 2). Zero means no X in the cost.
    pub x_weight: u8,
    /// The smallest X the activation may choose ("X can't be 0" is 1).
    pub x_min: u8,
    /// An equip ability (CR 702.6). Only consulted by restricted-mana
    /// riders that name equip abilities ("Spend this mana only to cast an
    /// Equipment spell or activate an equip ability").
    pub is_equip: bool,
}

/// What a mana payment is paying for. Restricted mana ("Spend this mana
/// only ...") is filtered against this at enumeration time.
#[derive(Clone, Copy, Debug)]
pub enum SpendPurpose {
    /// Casting this card object (hand, graveyard, exile — wherever it sits).
    Cast(ObjId),
    /// Activating ability `index` of `source`; `equip` mirrors the spec's
    /// `is_equip` marker.
    Ability { source: ObjId, equip: bool },
}

impl AbilitySpec {
    pub fn new(mana: &str) -> Self {
        AbilitySpec {
            mana: crate::mana::ManaCost::parse(mana).unwrap_or_default(),
            tap_self: false,
            sacrifice_self: false,
            exile_self: false,
            sacrifice_other: None,
            sacrifice_other_n: 1,
            life: 0,
            sorcery_only: false,
            targets: Vec::new(),
            target_filters: Vec::new(),
            effects: Vec::new(),
            adds_mana: None,
            adds_mana_multi: Vec::new(),
            once_per_turn: false,
            your_turn_only: false,
            available: None,
            x_weight: 0,
            x_min: 0,
            is_equip: false,
        }
    }
    pub fn equip(mut self) -> Self {
        self.is_equip = true;
        self
    }
    pub fn tap(mut self) -> Self {
        self.tap_self = true;
        self
    }
    pub fn sac_self(mut self) -> Self {
        self.sacrifice_self = true;
        self
    }
    pub fn exile_self_cost(mut self) -> Self {
        self.exile_self = true;
        self
    }
    pub fn sac_other(mut self, f: fn(&Game, ObjId) -> bool) -> Self {
        self.sacrifice_other = Some(f);
        self
    }
    pub fn sac_others(mut self, f: fn(&Game, ObjId) -> bool, n: u8) -> Self {
        self.sacrifice_other = Some(f);
        self.sacrifice_other_n = n;
        self
    }
    pub fn only_if(mut self, f: fn(&Game, ObjId) -> bool) -> Self {
        self.available = Some(f);
        self
    }
    pub fn x_cost(mut self, weight: u8, min: u8) -> Self {
        self.x_weight = weight;
        self.x_min = min;
        self
    }
    pub fn pay_life(mut self, n: i32) -> Self {
        self.life = n;
        self
    }
    pub fn sorcery(mut self) -> Self {
        self.sorcery_only = true;
        self
    }
    pub fn target(mut self, t: TargetRequirement) -> Self {
        self.targets.push(t);
        self.target_filters.push(None);
        self
    }
    pub fn target_filtered(mut self, t: TargetRequirement, f: fn(&Game, ObjId, ObjId) -> bool) -> Self {
        self.targets.push(t);
        self.target_filters.push(Some(f));
        self
    }
    pub fn effect(mut self, e: Effect) -> Self {
        self.effects.push(e);
        self
    }
    pub fn mana(mut self, c: crate::mana::Color) -> Self {
        self.adds_mana = Some(c);
        self
    }
    pub fn mana_multi(mut self, v: Vec<(crate::mana::Color, u8)>) -> Self {
        self.adds_mana_multi = v;
        self
    }
    pub fn once_per_turn(mut self) -> Self {
        self.once_per_turn = true;
        self
    }
    pub fn your_turn(mut self) -> Self {
        self.your_turn_only = true;
        self
    }
}

/// A card whose entire behavior is "declare some targets, then run some
/// effects". This covers the large majority of removal, burn, pump, and
/// card-draw spells with no bespoke code.
#[derive(Clone, Debug, Default)]
pub struct SpellScript {
    pub targets: Vec<TargetRequirement>,
    pub effects: Vec<Effect>,
}

/// Hand-written behavior for a card the data cannot describe.
///
/// Every method has a default, so an impl only overrides the parts it needs.
/// `&self` is shared across threads during parallel search, hence `Sync`.
pub trait CardBehavior: Send + Sync {
    /// Target requirements when cast or activated. Move generation uses this to
    /// enumerate legal target sets.
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        Vec::new()
    }

    /// Additional restriction on whether a specific target is legal, beyond the
    /// `TargetKind` filter. Used for things like "target creature with power 3
    /// or less".
    fn target_legal(&self, _g: &Game, _source: ObjId, _idx: usize, _t: Target) -> bool {
        true
    }

    /// Whether this spell/ability can legally be put on the stack at all.
    fn castable(&self, _g: &Game, _source: ObjId) -> bool {
        true
    }

    // ---- modal spells (CR 700.2) ------------------------------------------
    //
    // The mode is chosen while casting (CR 601.2b): move generation enumerates
    // one cast action per mode x target combination, the chosen mode is
    // stamped on the stack object, and everyone can respond knowing it. A
    // choice made at *resolution* is different machinery (`Resolution`).

    /// Number of modes, zero for a non-modal card. A modal card's `resolve`
    /// reads the chosen mode back with [`Game::spell_mode`].
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        0
    }

    /// Target requirements for one mode. Only consulted when `modes() > 0`;
    /// non-modal cards use [`Self::targets`].
    fn mode_targets(&self, _g: &Game, _source: ObjId, _mode: u8) -> Vec<TargetRequirement> {
        Vec::new()
    }

    /// Total cost to cast in this mode, when it differs from the printed cost.
    /// This is what "Tiered" is: per-mode additional costs, folded here into
    /// one total so the mana solver needs no cost arithmetic.
    fn mode_cost(&self, _g: &Game, _source: ObjId, _mode: u8) -> Option<crate::mana::ManaCost> {
        None
    }

    /// Human-readable mode names for rendering ("Thunder", "Thundara", ...).
    /// Empty means modes render by number.
    fn mode_labels(&self) -> &'static [&'static str] {
        &[]
    }

    /// Flashback (CR 702.34): the alternative cost to cast this card from
    /// its owner's graveyard. `None` means no flashback.
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<crate::mana::ManaCost> {
        None
    }

    /// Whether the printed cost contains `{X}` (CR 107.3). Move generation
    /// enumerates each affordable value as its own cast action; the choice is
    /// stamped in the `x_value` column and read back as `ResolveCtx::x`.
    fn has_x_cost(&self) -> bool {
        false
    }

    /// Non-mana additional cost for casting in `mode` — the kicker family.
    /// `None`: no such cost. `Some(candidates)`: the cast must consume one of
    /// them (empty = this mode cannot be cast at all). Kicker itself is two
    /// modes: unkicked with `None`, kicked with the candidates.
    fn extra_cost_candidates(&self, _g: &Game, _source: ObjId, _mode: u8) -> Option<Vec<ObjId>> {
        None
    }

    /// Pay the chosen extra cost. Runs inside the cast action, before the
    /// spell reaches the stack — costs are paid while casting (CR 601.2h),
    /// so a countered kicked spell stays paid.
    fn pay_extra_cost(&self, _g: &mut Game, _source: ObjId, _mode: u8, _obj: ObjId) {}

    /// Activated abilities usable from the hand — cycling and its land
    /// variants (CR 702.29). Discarding the card is an implicit part of every
    /// such cost and is paid by the activation action itself.
    fn hand_abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        Vec::new()
    }

    /// Activated abilities that work from the graveyard ("{8}: Return this
    /// card from your graveyard to the battlefield" — Relentless X-ATM092).
    /// Mana-and-life costs only: the card is not on the battlefield, so
    /// tap/sacrifice-self costs make no sense here.
    fn graveyard_abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        Vec::new()
    }

    /// Resolve graveyard ability `index`. The source may have left the
    /// graveyard by resolution (it fizzles by its own zone check).
    fn resolve_graveyard_activated(
        &self,
        _g: &mut Game,
        _index: usize,
        _source: ObjId,
        _ctx: &ResolveCtx,
    ) {
    }

    /// "If a <filter> you control would deal damage to a permanent or
    /// player, it deals double that damage instead" (Trance Kuja's Flare
    /// Star). Consulted in the damage replacement chain for every source.
    fn doubles_damage_from(&self, _g: &Game, _self_obj: ObjId, _source: ObjId) -> bool {
        false
    }

    /// "Whenever you tap a land for {C}, add an additional {C}" (Ultima,
    /// Origin of Oblivion) — consulted in `pay_taps` for colorless land
    /// taps by this permanent's controller.
    fn extra_colorless_on_land_tap(&self, _g: &Game, _self_obj: ObjId) -> u8 {
        0
    }

    /// A behavior-side state check run in the state-based-action loop
    /// ("when the chosen creature leaves the battlefield, transform Zenos"
    /// — a leave-watch the trigger system cannot express). Return true if
    /// anything changed; the loop reruns to a fixed point as usual. Must be
    /// idempotent once its condition has been consumed.
    fn battlefield_state_check(&self, _g: &mut Game, _self_obj: ObjId) -> bool {
        false
    }

    /// Called right after an activation's costs are paid, before
    /// state-based actions run — the one moment a behavior can snapshot
    /// state its costs just changed (Zack Fair records which Equipment was
    /// attached to him before his own sacrifice orphans it). `ability` is
    /// the stack object; stash on it with journaled setters only.
    fn on_activation_paid(&self, _g: &mut Game, _ability: ObjId, _source: ObjId) {}

    /// Resolve hand ability `index`; may suspend. The default replays the
    /// spec's effect list, which covers plain cycling's "draw a card".
    fn resolve_hand_activated_staged(
        &self,
        g: &mut Game,
        index: usize,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let specs = self.hand_abilities(g, source);
        if let Some(spec) = specs.get(index) {
            for e in &spec.effects {
                apply_effect(g, ctx, e);
            }
        }
        Resolution::Done
    }

    /// Resolve the spell or ability. The default runs `script()` if present.
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        if let Some(s) = self.script() {
            for e in &s.effects {
                apply_effect(g, ctx, e);
            }
        }
    }

    /// Data-driven description, if this card is expressible that way.
    fn script(&self) -> Option<&SpellScript> {
        None
    }

    /// "This spell costs {N} less to cast for each ..." — affinity and its
    /// cousins (CR 601.2f). Consulted on the spell's own behavior; reduces
    /// only the generic component, never below zero.
    fn self_cost_reduction(&self, _g: &Game, _spell: ObjId) -> u8 {
        0
    }

    /// "<color> spells you cast cost {1} less" — a static on a permanent,
    /// applied to its controller's casts.
    fn spell_cost_reduction(&self, _g: &Game, _self_obj: ObjId, _spell: ObjId) -> u8 {
        0
    }

    /// Mode-aware target veto; the default ignores the mode. Needed when a
    /// mode restricts targets the other modes allow (a discounted mode that
    /// may only hit tapped creatures).
    fn mode_target_legal(&self, g: &Game, source: ObjId, _mode: u8, idx: usize, t: Target) -> bool {
        self.target_legal(g, source, idx, t)
    }

    /// Replacement: "if you would gain life, ..." (CR 614). Consulted on the
    /// gaining player's permanents, in battlefield order.
    fn replace_life_gain(&self, _g: &Game, _self_obj: ObjId, amount: i32) -> i32 {
        amount
    }

    /// Replacement: "if one or more +1/+1 counters would be put on ..., ...".
    fn replace_plus_counters(&self, _g: &Game, _self_obj: ObjId, _target: ObjId, n: i16) -> i16 {
        n
    }

    /// Replacement: "if a player would mill one or more cards, ...".
    fn replace_mill(&self, _g: &Game, _self_obj: ObjId, _victim: PlayerId, n: u32) -> u32 {
        n
    }

    /// "Prevent all combat damage that would be dealt to this creature."
    fn combat_damage_immune(&self) -> bool {
        false
    }

    /// "You may play that card for as long as you control ~" — this
    /// battlefield permanent lets its controller play cards exiled with it
    /// (tracked in the exiled card's attached_to), paying normal costs.
    fn grants_play_exiled_with(&self, _g: &Game, _self_obj: ObjId) -> bool {
        false
    }

    /// "As long as equipped creature is attacking, it must be blocked if
    /// able" (The Masamune) — a blocking requirement on `attacker`
    /// (CR 509.1c), consulted at blocker declaration.
    fn attacker_must_be_blocked(&self, _g: &Game, _self_obj: ObjId, _attacker: ObjId) -> bool {
        false
    }

    /// Crew bookkeeping: does this watcher care that `crewer` just crewed a
    /// Vehicle? A true answer marks the Vehicle CREW_MARKED for the turn
    /// (Balthier and Fran's "a Vehicle crewed by ~ this turn").
    fn marks_crew(&self, _g: &Game, _self_obj: ObjId, _crewer: ObjId) -> bool {
        false
    }

    /// Extra Attacks-trigger listeners: fire this watcher's Attacks trigger
    /// when `attacker` is declared, even though the watcher itself is not
    /// attacking (Balthier and Fran watching their Vehicle). The payload x
    /// carries the attacker's id.
    fn attacks_watcher(&self, _g: &Game, _self_obj: ObjId, _attacker: ObjId) -> bool {
        false
    }

    /// Replacement: redirect damage that would be dealt to `victim_obj` or
    /// `victim_player` to another object instead (Ancient Adamantoise's
    /// "all damage that would be dealt to you and other permanents you
    /// control is dealt to this creature instead"). `None` = no redirect.
    fn redirect_damage(
        &self,
        _g: &Game,
        _self_obj: ObjId,
        _victim_obj: Option<ObjId>,
        _victim_player: Option<PlayerId>,
    ) -> Option<ObjId> {
        None
    }

    /// "Damage isn't removed from this creature during cleanup steps."
    fn keeps_damage_at_cleanup(&self) -> bool {
        false
    }

    /// "You have protection from each of your opponents" — this permanent's
    /// controller can't be dealt damage or targeted by anything an opponent
    /// controls (Absolute Virtue).
    fn grants_you_protection(&self, _g: &Game, _self_obj: ObjId) -> bool {
        false
    }

    /// "Lands you control enter untapped" (The Wandering Minstrel) —
    /// consulted for lands entering under this permanent's controller,
    /// overriding tapped-entry instructions and abilities (CR 613.10).
    fn lands_enter_untapped(&self, _g: &Game, _self_obj: ObjId) -> bool {
        false
    }

    /// Replacement: "if one or more tokens would be created under your
    /// control, those tokens plus a <name> token are created instead"
    /// (Quina). Consulted once per token-creation event; the bonus token is
    /// part of the same event and does not re-trigger the replacement.
    fn bonus_token(
        &self,
        _g: &Game,
        _self_obj: ObjId,
        _token_controller: PlayerId,
    ) -> Option<&'static str> {
        None
    }

    /// This card is an Aura (CR 303.4): its spell targets what it will
    /// enchant, it enters the battlefield attached, and it dies when its
    /// subject becomes illegal instead of unattaching.
    fn enchants(&self) -> bool {
        false
    }

    /// What this Aura may legally be attached to ("enchant creature" is the
    /// default; Stuck in Summoner's Sanctum widens it). Consulted by the
    /// orphaned-attachment state-based action.
    fn enchant_legal(&self, g: &Game, _self_obj: ObjId, target: ObjId) -> bool {
        g.is_creature(target)
    }

    /// "Enchanted permanent doesn't untap during its controller's untap
    /// step" — consulted for every battlefield permanent at untap.
    fn prevents_untap(&self, _g: &Game, _self_obj: ObjId, _o: ObjId) -> bool {
        false
    }

    /// "Its activated abilities can't be activated" — consulted before
    /// offering activations (including mana abilities) of `o`.
    fn locks_abilities(&self, _g: &Game, _self_obj: ObjId, _o: ObjId) -> bool {
        false
    }

    /// Floating-watcher filter: does this card's armed "when you next cast"
    /// watcher care about `spell`? Consulted for watchers this card armed
    /// via `rules::arm_cast_watcher`.
    fn cast_watch_matches(&self, _g: &Game, _watcher: ObjId, _spell: ObjId) -> bool {
        false
    }

    /// Resolve a fired cast watcher. `ctx.source` is the watcher object,
    /// `ctx.targets[0]` the matched spell (still on the stack, above which
    /// this resolves), `ctx.x` the rider payload stored when arming.
    fn resolve_cast_watch_staged(&self, _g: &mut Game, _ctx: &ResolveCtx) -> Resolution {
        Resolution::Done
    }

    /// Rider on a mana ability ("Add {U}. When you next cast ..."): runs as
    /// the mana ability resolves, which is immediately (CR 605.3).
    fn mana_ability_rider(&self, _g: &mut Game, _source: ObjId, _index: usize) {}

    /// Static marker: this card has a "Spend this mana only ..." mana
    /// ability. Move generation pre-filters on this before asking
    /// `restricted_mana` per payment purpose, so the common no-restricted
    /// case stays one virtual call per permanent.
    fn has_restricted_mana(&self) -> bool {
        false
    }

    /// Restricted mana (CR 106.6a): the option this untapped permanent can
    /// contribute toward the given payment purpose, or `None` if its "Spend
    /// this mana only ..." rider excludes it. Never consulted for ward
    /// payments or other special costs — a restriction names casts and
    /// activations, and those are the only doors this mana enters through.
    fn restricted_mana(
        &self,
        _g: &Game,
        _self_obj: ObjId,
        _purpose: SpendPurpose,
    ) -> Option<crate::mana::ManaOption> {
        None
    }

    /// Static marker sibling of `grants_any_color_mana`: cheap existence
    /// probe so `mana_options` only pays for the grantee scan when a granter
    /// is actually on the battlefield.
    fn grants_any_color_mana_to_others(&self) -> bool {
        false
    }

    /// "Other permanents you control have '{T}: Add one mana of any
    /// color.'" (A Realm Reborn). `other` is a candidate grantee; the hook
    /// decides scope (other-than-self, same controller, type filters).
    fn grants_any_color_mana(&self, _g: &Game, _self_obj: ObjId, _other: ObjId) -> bool {
        false
    }

    /// A behavior-side unrestricted tap-for-mana mode the card's printed
    /// data cannot express ("Add one mana of the chosen color" — Crossroads
    /// Village, reading its stored as-enters choice). Folded into
    /// `mana_options` with the usual tapped/locked/summoning-sick checks.
    fn behavior_mana_option(
        &self,
        _g: &Game,
        _self_obj: ObjId,
    ) -> Option<crate::mana::ManaOption> {
        None
    }

    /// "Can't be blocked except by N or more creatures" (Relentless
    /// X-ATM092). Combined with menace by maximum in `rules::min_blockers`.
    fn blockers_required(&self, _g: &Game, _self_obj: ObjId) -> usize {
        1
    }

    /// "Equip abilities you activate that target Cloud cost {2} less to
    /// activate" — a per-target discount on equip activations, consulted
    /// for each candidate target of an `is_equip` ability the controller
    /// of `self_obj` activates.
    fn equip_discount_for_target(&self, _g: &Game, _self_obj: ObjId, _target: ObjId) -> u8 {
        0
    }

    /// Replacement: "the first time you flip one or more coins each turn,
    /// those coins come up heads and you win those flips" (Edgar's
    /// Two-Headed Coin). Consulted on the battlefield when `p` flips for the
    /// first time in a turn; any `true` makes every coin in that flip event a
    /// won flip.
    fn rigs_first_coin_flip(&self, _g: &Game, _self_obj: ObjId, _p: PlayerId) -> bool {
        false
    }

    /// "This creature can attack as though it didn't have defender."
    fn attacks_despite_defender(&self, _g: &Game, _self_obj: ObjId) -> bool {
        false
    }

    /// Permission to cast `card` from its owner's graveyard, granted by this
    /// battlefield permanent to `caster` (Noctis-style). The grant can tax
    /// life and mark the arrival with a finality counter.
    fn grave_cast_grant(
        &self,
        _g: &Game,
        _self_obj: ObjId,
        _caster: PlayerId,
        _card: ObjId,
    ) -> Option<GraveCastGrant> {
        None
    }

    /// "If a card or token would be put into your graveyard from anywhere,
    /// exile it instead" (Hades, Sorcerer of Eld). While this permanent is
    /// on the battlefield, every move into its controller's graveyard is
    /// redirected to exile at the lowest level (`Game::move_to_zone`), so
    /// the replacement really does apply from anywhere — deaths, discards,
    /// mills, countered spells, and spells finishing resolution alike.
    fn redirects_graveyard(&self, _g: &Game, _self_obj: ObjId) -> bool {
        false
    }

    /// Permission for `caster` to play `card` off the top of their library,
    /// granted by this battlefield permanent (Lunar Whale, Traveling
    /// Chocobo).
    fn grants_play_from_top(&self, _g: &Game, _self_obj: ObjId, _caster: PlayerId, _card: ObjId) -> bool {
        false
    }

    /// Extra land drops this permanent grants its controller.
    fn extra_land_drops(&self, _g: &Game, _self_obj: ObjId) -> u8 {
        0
    }

    /// This permanent's own ward (CR 702.21), if any.
    fn ward_cost(&self, _g: &Game, _self_obj: ObjId) -> Option<WardCost> {
        None
    }

    /// Ward granted by this permanent to another ("has ward {1}").
    fn granted_ward(&self, _g: &Game, _self_obj: ObjId, _other: ObjId) -> Option<WardCost> {
        None
    }

    /// Death replacement watched from the battlefield: "if a creature would
    /// die, instead ..." (CR 614.6). Performs the replacement itself and
    /// returns true; a replaced death fires no dies triggers. `self_obj` is
    /// the watching permanent, `dying` the creature that would die.
    fn replace_death(&self, _g: &mut Game, _self_obj: ObjId, _dying: ObjId) -> bool {
        false
    }

    /// Crew N (CR 702.121): nonzero marks this card as a Vehicle whose crew
    /// ability move generation should offer. Crewing taps your creatures with
    /// total power N and animates the Vehicle until end of turn.
    fn crew_cost(&self) -> u8 {
        0
    }

    /// Adjustments applied as this permanent enters the battlefield —
    /// "enters tapped with a stun counter on it" and similar as-enters state
    /// (CR 614.12 territory, without general replacement machinery). Runs
    /// before any enters-the-battlefield triggers are queued.
    fn enters_adjust(&self, _g: &mut Game, _obj: ObjId) {}

    /// Whether this card has a triggered ability for `kind`.
    ///
    /// Consulted at the moment the event happens, to decide whether to create a
    /// trigger object. Kept separate from [`Self::resolve_trigger`] because the
    /// two happen at different times: the condition is checked when the event
    /// occurs, but the effect runs later, when the ability resolves off the
    /// stack, by which point the source may be gone and the board changed.
    fn triggers_on(&self, _kind: TriggerKind) -> bool {
        false
    }

    /// How many separate triggered abilities this card has for `kind`.
    /// Almost always one; Ultros-style cards with two same-event triggers
    /// override this and read the instance back with
    /// `rules::trigger_instance`.
    fn trigger_instances(&self, _kind: TriggerKind) -> u8 {
        1
    }

    /// The intervening "if" (CR 603.4), checked with the event's payload as
    /// the trigger would fire. Returning false means this instance never
    /// goes on the stack at all.
    fn trigger_fires(
        &self,
        _g: &Game,
        _kind: TriggerKind,
        _instance: u8,
        _source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        true
    }

    /// "This ability triggers only once each turn" for `kind` — consumed at
    /// queue time via the source's per-turn mark.
    fn once_per_turn_trigger(&self, _kind: TriggerKind) -> bool {
        false
    }

    /// Targets a triggered ability chooses as it goes on the stack (CR 603.3d).
    fn trigger_targets(
        &self,
        _g: &Game,
        _kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        Vec::new()
    }

    /// Per-target veto for a triggered ability's targets, beyond the
    /// `TargetKind` grid ("target attacking equipped creature"). Consulted
    /// both by the auto-fill in `queue_trigger` and by move generation.
    fn trigger_target_legal(
        &self,
        _g: &Game,
        _kind: TriggerKind,
        _source: ObjId,
        _idx: usize,
        _t: Target,
    ) -> bool {
        true
    }

    /// "That ability triggers an additional time" (CR 603.14 territory):
    /// extra copies of `source`'s `kind` trigger granted by the watching
    /// permanent `self_obj`. Each copy is its own ability object.
    fn extra_trigger_copies(
        &self,
        _g: &Game,
        _self_obj: ObjId,
        _source: ObjId,
        _kind: TriggerKind,
        _x: Option<u16>,
    ) -> u8 {
        0
    }

    /// Instance-aware variant of [`Self::trigger_targets`]. The default gives
    /// instance zero the plain targets and later instances none, which is
    /// right whenever only the first of a card's same-kind triggers targets.
    fn trigger_targets_n(
        &self,
        g: &Game,
        kind: TriggerKind,
        instance: u8,
        source: ObjId,
    ) -> Vec<TargetRequirement> {
        if instance == 0 {
            self.trigger_targets(g, kind, source)
        } else {
            Vec::new()
        }
    }

    /// Resolve a triggered ability this card put on the stack.
    ///
    /// `ctx.source` is the ability object; `source` is the permanent it came
    /// from, which may already have left the battlefield — a death trigger
    /// always resolves after its source is in the graveyard.
    fn resolve_trigger(
        &self,
        _g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        _ctx: &ResolveCtx,
    ) {
    }

    /// Static power/toughness modification this permanent grants to others
    /// (a lord effect). Returns the delta to apply to `other`.
    fn static_pt_bonus(&self, _g: &Game, _self_obj: ObjId, _other: ObjId) -> (i16, i16) {
        (0, 0)
    }

    /// Activated abilities this card offers while on the battlefield.
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        Vec::new()
    }

    /// Resolve activated ability number `index`. The default replays the
    /// spec's effect list; cards with dynamic amounts override this.
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        let specs = self.abilities(g, source);
        if let Some(spec) = specs.get(index) {
            for e in &spec.effects {
                apply_effect(g, ctx, e);
            }
        }
    }

    // ---- mid-resolution choices ------------------------------------------
    //
    // A behavior that needs input overrides the three staged hooks. The
    // unstaged `resolve*` methods above stay the common case; their staged
    // wrappers default to running them to completion.

    /// Begin resolving a spell; may suspend.
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        self.resolve(g, ctx);
        Resolution::Done
    }

    /// Begin resolving a triggered ability; may suspend.
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        self.resolve_trigger(g, kind, source, ctx);
        Resolution::Done
    }

    /// Begin resolving an activated ability; may suspend.
    fn resolve_activated_staged(
        &self,
        g: &mut Game,
        index: usize,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        self.resolve_activated(g, index, source, ctx);
        Resolution::Done
    }

    /// The legal picks for a suspended resolution. Must be nonempty — a stage
    /// with nothing to pick should not have suspended. Optional stages include
    /// [`Pick::Decline`] themselves.
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        Vec::new()
    }

    /// Apply one pick and continue: run the pick's consequences immediately
    /// and either finish or suspend again at the next stage.
    fn resume(&self, _g: &mut Game, _ctx: &ResolveCtx, _stage: u16, _pick: Pick) -> Resolution {
        Resolution::Done
    }

    /// Static keywords this permanent grants to others.
    fn static_keyword_grant(
        &self,
        _g: &Game,
        _self_obj: ObjId,
        _other: ObjId,
    ) -> crate::card::Keywords {
        crate::card::Keywords::EMPTY
    }

    /// Number of chapters if this card is a Saga (CR 714); zero otherwise.
    /// Nonzero is what marks a permanent for lore-counter bookkeeping.
    fn saga_chapters(&self) -> u8 {
        0
    }

    /// Subtypes this permanent grants to another ("... is a Wizard in
    /// addition to its other types"). Layer 4 in miniature — enough for
    /// equipment-granted classes, which is what modern sets actually print.
    fn granted_subtypes(&self, _g: &Game, _self_obj: ObjId, _other: ObjId) -> Vec<crate::card::SubtypeId> {
        Vec::new()
    }
}

/// Blanket behavior for a purely data-described card.
pub struct ScriptedCard(pub SpellScript);

impl CardBehavior for ScriptedCard {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        self.0.targets.clone()
    }
    fn script(&self) -> Option<&SpellScript> {
        Some(&self.0)
    }
}

/// Registry mapping `BehaviorId` to implementations.
///
/// Lives here rather than in `mtg-cards` so that `mtg-core` can resolve spells
/// without depending on the card set — sets are plugged in, not baked in.
#[derive(Default)]
pub struct BehaviorRegistry {
    behaviors: Vec<Box<dyn CardBehavior>>,
}

impl BehaviorRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, b: Box<dyn CardBehavior>) -> crate::card::BehaviorId {
        self.behaviors.push(b);
        crate::card::BehaviorId((self.behaviors.len() - 1) as u16)
    }

    pub fn get(&self, id: crate::card::BehaviorId) -> Option<&dyn CardBehavior> {
        if id.is_none() {
            None
        } else {
            self.behaviors.get(id.0 as usize).map(|b| b.as_ref())
        }
    }

    pub fn len(&self) -> usize {
        self.behaviors.len()
    }
    pub fn is_empty(&self) -> bool {
        self.behaviors.is_empty()
    }
}
