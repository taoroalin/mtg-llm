//! Move generation.
//!
//! The governing principle: **actions are generated over equivalence classes of
//! objects, not over objects.** Two untapped Grizzly Bears offer one attack
//! decision between them, not two; five Plains offer one way to pay `{W}`, not
//! five. Without this the branching factor for blocking alone is `(a+1)^b` and
//! nothing else in the engine matters.
//!
//! Every generator here also consults the [`ConstraintSet`], and every branch a
//! constraint suppresses is counted. A search that silently narrowed its own
//! space is a search that lies about its result, so the pruning is always
//! reportable.

use crate::card::TypeSet;
use crate::constraint::ConstraintSet;
use crate::effect::{Target, TargetKind, TargetRequirement};
use crate::ids::*;
use crate::mana::{ManaOption, ManaSolver, Payment};

/// `mode` sentinel for casting a card's Adventure spell face (CR 715).
pub const ADVENTURE_MODE: u8 = 99;
use crate::rules;
use crate::state::{Game, ObjFlags};

/// A decision a player can make.
///
/// Attacks and blocks are declared as whole assignments rather than one creature
/// at a time, matching the rules (they are simultaneous) and letting the
/// generator canonicalize the entire assignment at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    PassPriority,
    PlayLand(ObjId),
    CastSpell {
        card: ObjId,
        payment: Payment,
        targets: Vec<Target>,
        /// Chosen mode for a modal spell (CR 601.2b); zero for non-modal cards.
        mode: u8,
        /// Chosen value of X (CR 107.3); zero for spells without `{X}`.
        x: u8,
        /// Object consumed by a non-mana additional cost chosen at cast time
        /// (kicker's sacrifice/bounce); the behavior's `pay_extra_cost` spends
        /// it.
        cost_object: Option<ObjId>,
    },
    /// Activate an ability of a card in hand — cycling (CR 702.29). The card
    /// is discarded as part of the cost.
    ActivateFromHand {
        card: ObjId,
        index: u8,
        payment: Payment,
    },
    /// Crew a Vehicle (CR 702.121): tap `crew` (total power >= crew cost);
    /// the ability goes on the stack and animates the Vehicle on resolution.
    Crew { vehicle: ObjId, crew: Vec<ObjId> },
    /// Tap a permanent for mana. Only generated when mana could not simply be
    /// folded into a cast (the search never taps lands "just because").
    TapForMana(ObjId),
    DeclareAttackers(Vec<ObjId>),
    /// `(blocker, attacker)` pairs.
    DeclareBlockers(Vec<(ObjId, ObjId)>),
    /// Discard during cleanup to reach the maximum hand size (CR 514.1).
    Discard(ObjId),
    /// Order the blockers of one attacker for damage assignment (CR 509.2).
    OrderBlockers { attacker: ObjId, order: Vec<ObjId> },
    /// Order simultaneous triggered abilities before they go on the stack
    /// (CR 603.3b).
    OrderTriggers(Vec<ObjId>),
    /// Answer the pick a suspended resolution is waiting on.
    MakeChoice { object: ObjId, pick: crate::effect::Pick },
    /// Choose targets for a pending triggered ability (CR 603.3d).
    ChooseTriggerTargets { ability: ObjId, targets: Vec<Target> },
    /// Activate a non-mana activated ability (CR 602). `index` selects among
    /// the source's abilities; `sacrifice` names the extra permanent(s) a
    /// "sacrifice another ..." / "sacrifice two ..." cost consumes.
    ActivateAbility {
        source: ObjId,
        index: u8,
        payment: Payment,
        sacrifice: Vec<ObjId>,
        targets: Vec<Target>,
        /// Chosen X for an {X}-costed ability (CR 602.2a); zero otherwise.
        x: u8,
    },
}

/// An object's equivalence class for move-generation purposes.
///
/// Two objects with the same key are interchangeable: any line available through
/// one is available through the other, and the resulting states are identical.
/// The key deliberately includes everything that could make them behave
/// differently and nothing that could not.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ClassKey {
    card: CardId,
    flags: u32,
    damage: u16,
    counters: i16,
    eot_power: i16,
    eot_toughness: i16,
    attached: bool,
    stun: u8,
    kw_counters: u32,
    /// For pending-trigger objects: which ability this is (same-kind
    /// instances differ here) and what it carries/targets. Constant for
    /// non-ability objects, so permanent/hand classes are unaffected.
    ability_kind: u8,
    x_value: u16,
    target0: u32,
    target1: u32,
    target2: u32,
}

pub fn class_key(g: &Game, o: ObjId) -> ClassKey {
    let i = o.idx();
    ClassKey {
        card: g.objects.card[i],
        // Flags that do not affect what this object can do are masked out so
        // they cannot split a class spuriously.
        flags: g.objects.flags[i].0 & !(ObjFlags::WAS_BLOCKED.0),
        damage: g.objects.damage[i],
        counters: g.objects.plus_counters[i],
        eot_power: g.objects.eot_power[i],
        eot_toughness: g.objects.eot_toughness[i],
        attached: g.objects.attached_to[i].is_some(),
        stun: g.objects.stun_counters[i],
        kw_counters: g.objects.counter_keywords[i],
        ability_kind: g.objects.ability_kind[i],
        x_value: g.objects.x_value[i],
        target0: g.objects.target0[i],
        target1: g.objects.target1[i],
        target2: g.objects.target2[i],
    }
}

/// Group objects into equivalence classes, preserving a canonical representative
/// order so generated actions are deterministic.
fn group_by_class(g: &Game, objs: &[ObjId]) -> Vec<(ClassKey, Vec<ObjId>)> {
    let mut groups: Vec<(ClassKey, Vec<ObjId>)> = Vec::new();
    for &o in objs {
        let k = class_key(g, o);
        match groups.iter_mut().find(|(gk, _)| *gk == k) {
            Some((_, v)) => v.push(o),
            None => groups.push((k, vec![o])),
        }
    }
    groups.sort_by_key(|(k, _)| *k);
    groups
}

/// All mana a player could produce right now, as solver options.
pub fn mana_options(g: &Game, p: PlayerId) -> Vec<ManaOption> {
    let mut out = Vec::new();
    for o in g.permanents_of(p) {
        if g.has_flag(o, ObjFlags::TAPPED) {
            continue;
        }
        let c = g.card(o);
        if !c.is_mana_source() {
            continue;
        }
        if rules::abilities_locked(g, o) {
            continue; // mana abilities are activated abilities too
        }
        // A land that entered this turn can still tap for mana; summoning
        // sickness only restricts abilities with the tap symbol on creatures
        // (CR 302.6).
        if g.is_creature(o) && g.has_flag(o, ObjFlags::SUMMONING_SICK) {
            continue;
        }
        // A blighted land (Ultima) loses its abilities and instead has
        // "{T}: Add {C}".
        if c.types.has(crate::card::TypeSet::LAND)
            && crate::card::Keywords(g.objects.counter_keywords[o.idx()])
                .has(crate::card::Keywords::BLIGHT)
        {
            out.push(ManaOption {
                source: o,
                produces: crate::mana::ColorSet::EMPTY,
                amount: 1,
                colorless: true,
            });
            continue;
        }
        out.push(ManaOption {
            source: o,
            produces: c.produces,
            amount: c.produces_amount,
            colorless: c.produces_colorless,
        });
    }
    // Granted mana abilities: "Other permanents you control have '{T}: Add
    // one mana of any color.'" (A Realm Reborn). The grant is a real mana
    // ability on the grantee, so tapped/locked/summoning-sick checks apply
    // to the grantee, and the mana is unrestricted — usable for anything,
    // ward costs included.
    if g.profile.has_custom_behavior {
        // Behavior-side tap modes the printed data cannot express
        // (Crossroads Village's stored color choice).
        for o in g.permanents_of(p) {
            if g.has_flag(o, ObjFlags::TAPPED)
                || rules::abilities_locked(g, o)
                || (g.is_creature(o) && g.has_flag(o, ObjFlags::SUMMONING_SICK))
            {
                continue;
            }
            if let Some(opt) = g
                .behaviors
                .get(g.card(o).behavior)
                .and_then(|b| b.behavior_mana_option(g, o))
            {
                out.push(opt);
            }
        }
        let granters: Vec<ObjId> = g
            .permanents_of(p)
            .filter(|&w| {
                g.behaviors
                    .get(g.card(w).behavior)
                    .is_some_and(|b| b.grants_any_color_mana_to_others())
            })
            .collect();
        if !granters.is_empty() {
            for o in g.permanents_of(p) {
                if g.has_flag(o, ObjFlags::TAPPED)
                    || rules::abilities_locked(g, o)
                    || (g.is_creature(o) && g.has_flag(o, ObjFlags::SUMMONING_SICK))
                {
                    continue;
                }
                let granted = granters.iter().any(|&w| {
                    g.behaviors
                        .get(g.card(w).behavior)
                        .is_some_and(|b| b.grants_any_color_mana(g, w, o))
                });
                if granted {
                    out.push(ManaOption {
                        source: o,
                        produces: crate::mana::ColorSet::ALL,
                        amount: 1,
                        colorless: false,
                    });
                }
            }
        }
    }
    out
}

/// Permanents of `p` whose behavior carries a "Spend this mana only ..."
/// mana ability and which could tap for it right now. The purpose-specific
/// filter happens in [`restricted_mana_extras`]; this list exists so the
/// common no-restricted-sources case costs one pass, not one per candidate
/// payment.
pub fn restricted_mana_ready(g: &Game, p: PlayerId) -> Vec<ObjId> {
    if !g.profile.has_custom_behavior {
        return Vec::new();
    }
    g.permanents_of(p)
        .filter(|&o| {
            !g.has_flag(o, ObjFlags::TAPPED)
                && !(g.is_creature(o) && g.has_flag(o, ObjFlags::SUMMONING_SICK))
                && !rules::abilities_locked(g, o)
                && g.behaviors
                    .get(g.card(o).behavior)
                    .is_some_and(|b| b.has_restricted_mana())
        })
        .collect()
}

/// Total "equip abilities you activate that target X cost {N} less"
/// discount for one activation (Cloud, Planet's Champion). Zero unless the
/// spec is an equip ability and its first target enjoys a discount.
fn equip_target_discount(
    g: &Game,
    p: PlayerId,
    spec: &crate::effect::AbilitySpec,
    targets: &[Target],
) -> u8 {
    if !spec.is_equip || !g.profile.has_custom_behavior {
        return 0;
    }
    let Some(Target::Object(t)) = targets.first() else {
        return 0;
    };
    g.permanents_of(p)
        .filter_map(|w| {
            g.behaviors
                .get(g.card(w).behavior)
                .map(|b| b.equip_discount_for_target(g, w, *t))
        })
        .sum()
}

/// Generate activations of graveyard abilities (Relentless X-ATM092's
/// "{8}: Return this card from your graveyard to the battlefield").
fn gen_graveyard_activated(
    g: &Game,
    c: &ConstraintSet,
    p: PlayerId,
    sorcery_speed: bool,
    options: &[ManaOption],
    restricted: &[ObjId],
    pool: &crate::mana::ManaPool,
    out: &mut Vec<Action>,
) {
    if !g.profile.has_custom_behavior {
        return;
    }
    let yard: Vec<ObjId> = g.zone(ZoneKind::Graveyard, p).to_vec();
    for (_, group) in group_by_class(g, &yard) {
        let o = group[0];
        let Some(b) = g.behaviors.get(g.card(o).behavior) else {
            continue;
        };
        for (index, spec) in b.graveyard_abilities(g, o).into_iter().enumerate() {
            if spec.sorcery_only && !sorcery_speed {
                continue;
            }
            let options: std::borrow::Cow<[ManaOption]> = if restricted.is_empty() {
                std::borrow::Cow::Borrowed(options)
            } else {
                std::borrow::Cow::Owned(restricted_mana_extras(
                    g,
                    options,
                    restricted,
                    crate::effect::SpendPurpose::Ability { source: o, equip: false },
                ))
            };
            if !ManaSolver::can_pay(&options, &spec.mana, pool) {
                continue;
            }
            for payment in ManaSolver::payments(&options, &spec.mana, c.max_payments) {
                out.push(Action::ActivateAbility {
                    source: o,
                    index: index as u8,
                    payment,
                    sacrifice: Vec::new(),
                    targets: Vec::new(),
                    x: 0,
                });
            }
        }
    }
}

/// Base options plus whatever restricted sources allow for this purpose.
fn restricted_mana_extras(
    g: &Game,
    base: &[ManaOption],
    ready: &[ObjId],
    purpose: crate::effect::SpendPurpose,
) -> Vec<ManaOption> {
    let mut out = base.to_vec();
    for &o in ready {
        if let Some(opt) = g
            .behaviors
            .get(g.card(o).behavior)
            .and_then(|b| b.restricted_mana(g, o, purpose))
        {
            out.push(opt);
        }
    }
    out
}

/// Legal targets for one requirement.
pub fn legal_targets_for(g: &Game, req: &TargetRequirement, caster: PlayerId) -> Vec<Target> {
    let mut out = Vec::new();
    let want_controller = if req.opponent_only {
        Some(caster.opponent())
    } else if req.your_only {
        Some(caster)
    } else {
        None
    };

    match req.kind {
        TargetKind::Player => {
            for p in [PlayerId::P0, PlayerId::P1] {
                if want_controller.map_or(true, |w| w == p)
                    && !rules::player_untargetable_by(g, p, caster)
                {
                    out.push(Target::Player(p));
                }
            }
        }
        TargetKind::AnyTarget | TargetKind::CreatureOrPlaneswalker => {
            if req.kind == TargetKind::AnyTarget {
                for p in [PlayerId::P0, PlayerId::P1] {
                    if want_controller.map_or(true, |w| w == p)
                        && !rules::player_untargetable_by(g, p, caster)
                    {
                        out.push(Target::Player(p));
                    }
                }
            }
            push_permanent_targets(g, &mut out, want_controller, |g, o| {
                g.is_creature(o) || g.card(o).types.has(TypeSet::PLANESWALKER)
            });
        }
        TargetKind::Creature => push_permanent_targets(g, &mut out, want_controller, |g, o| {
            g.is_creature(o)
        }),
        TargetKind::Permanent => push_permanent_targets(g, &mut out, want_controller, |_, _| true),
        TargetKind::NonlandPermanent => {
            push_permanent_targets(g, &mut out, want_controller, |g, o| {
                !g.card(o).types.has(TypeSet::LAND)
            })
        }
        TargetKind::Artifact => push_permanent_targets(g, &mut out, want_controller, |g, o| {
            g.card(o).types.has(TypeSet::ARTIFACT)
        }),
        TargetKind::Enchantment => push_permanent_targets(g, &mut out, want_controller, |g, o| {
            g.card(o).types.has(TypeSet::ENCHANTMENT)
        }),
        TargetKind::ArtifactOrEnchantment => {
            push_permanent_targets(g, &mut out, want_controller, |g, o| {
                let t = g.card(o).types;
                t.has(TypeSet::ARTIFACT) || t.has(TypeSet::ENCHANTMENT)
            })
        }
        TargetKind::ArtifactOrCreature => {
            push_permanent_targets(g, &mut out, want_controller, |g, o| {
                g.card(o).types.has(TypeSet::ARTIFACT) || g.is_creature(o)
            })
        }
        TargetKind::Land => push_permanent_targets(g, &mut out, want_controller, |g, o| {
            g.card(o).types.has(TypeSet::LAND)
        }),
        TargetKind::SpellOnStack => {
            for &o in g.stack() {
                out.push(Target::Object(o));
            }
        }
        TargetKind::CardInGraveyard => {
            for p in [PlayerId::P0, PlayerId::P1] {
                if want_controller.map_or(true, |w| w == p) {
                    for &o in g.zone(ZoneKind::Graveyard, p) {
                        out.push(Target::Object(o));
                    }
                }
            }
        }
        TargetKind::CardInExile => {
            for &o in g.zone(ZoneKind::Exile, PlayerId::P0) {
                // Spent ability objects and dead tokens are parked here too;
                // they are not cards and can never be targets.
                if !g.has_flag(o, ObjFlags::IS_ABILITY) && !g.has_flag(o, ObjFlags::TOKEN) {
                    out.push(Target::Object(o));
                }
            }
        }
    }
    out
}

fn push_permanent_targets(
    g: &Game,
    out: &mut Vec<Target>,
    want_controller: Option<PlayerId>,
    pred: impl Fn(&Game, ObjId) -> bool,
) {
    // Hexproof and shroud are checked against the *caster*, which the caller
    // encodes in `want_controller`; a permanent with shroud is never targetable
    // by anyone (CR 702.18).
    let mut candidates: Vec<ObjId> = Vec::new();
    for &o in g.battlefield() {
        if let Some(w) = want_controller {
            if g.controller(o) != w {
                continue;
            }
        }
        if !pred(g, o) {
            continue;
        }
        let k = rules::derived_keywords(g, o);
        if k.has(crate::card::Keywords::SHROUD) {
            continue;
        }
        if k.has(crate::card::Keywords::HEXPROOF) && want_controller.is_some() {
            continue;
        }
        candidates.push(o);
    }
    // One target per equivalence class: targeting either of two identical
    // untapped Bears produces the same successor state.
    for (_, group) in group_by_class(g, &candidates) {
        out.push(Target::Object(group[0]));
    }
}

/// Cartesian product of per-requirement target choices, capped.
///
/// `behavior`/`source` let the card veto individual choices via
/// `CardBehavior::target_legal` — "target creature card", "target nonland
/// permanent" and similar refinements the `TargetKind` grid does not encode.
fn target_combinations(
    g: &Game,
    reqs: &[TargetRequirement],
    caster: PlayerId,
    cap: usize,
    behavior: Option<(&dyn crate::effect::CardBehavior, ObjId)>,
) -> Vec<Vec<Target>> {
    target_combinations_filtered(g, reqs, caster, cap, |g, idx, t| match behavior {
        Some((b, src)) => b.target_legal(g, src, idx, t),
        None => true,
    })
}

fn target_combinations_filtered(
    g: &Game,
    reqs: &[TargetRequirement],
    caster: PlayerId,
    cap: usize,
    legal: impl Fn(&Game, usize, Target) -> bool,
) -> Vec<Vec<Target>> {
    if reqs.is_empty() {
        return vec![Vec::new()];
    }
    let mut combos: Vec<Vec<Target>> = vec![Vec::new()];
    for (idx, req) in reqs.iter().enumerate() {
        let mut opts = legal_targets_for(g, req, caster);
        opts.retain(|t| legal(g, idx, *t));
        if req.optional {
            opts.push(Target::None);
        }
        if opts.is_empty() {
            return Vec::new(); // A required target with no legal choice: uncastable.
        }
        let mut next = Vec::new();
        for c in &combos {
            for o in &opts {
                if next.len() >= cap {
                    break;
                }
                // The same object cannot fill two target slots of one spell
                // or ability (CR 601.4d).
                if matches!(o, Target::Object(_)) && c.contains(o) {
                    continue;
                }
                // Canonicalize "up to N" batteries of identical requirements:
                // filling a later slot while an identical earlier slot was
                // declined is the same choice re-spelled, so only the
                // left-packed form is generated.
                if !matches!(o, Target::None) {
                    let earlier_identical_declined = c
                        .iter()
                        .enumerate()
                        .any(|(i, t)| *t == Target::None && reqs[i] == *req);
                    if earlier_identical_declined {
                        continue;
                    }
                }
                let mut v = c.clone();
                v.push(*o);
                next.push(v);
            }
        }
        combos = next;
    }
    combos
}

/// Generate every legal action for the player with priority.
///
/// Element 0 is always `PassPriority`, so `len() == 1` means "no real choice"
/// and the turn machine can auto-pass without creating a search node.
pub fn legal_actions(g: &Game, c: &ConstraintSet) -> Vec<Action> {
    let mut out = vec![Action::PassPriority];
    if g.is_game_over() {
        return out;
    }
    let p = g.priority;

    // A required cleanup discard replaces every other action: it is mandatory,
    // so passing is not among the choices (CR 514.1).
    if rules::must_discard(g) {
        let hand: Vec<ObjId> = g.hand(g.active).to_vec();
        out.clear();
        for (_, group) in group_by_class(g, &hand) {
            out.push(Action::Discard(group[0]));
        }
        debug_assert!(!out.is_empty(), "discard required but hand is empty");
        return out;
    }

    // A pick owed to a suspended resolution preempts everything, including
    // passing priority — the game cannot proceed without it (CR 608.2's
    // resolution is atomic from the outside; only the chooser acts).
    if let Some((obj, _, stage)) = rules::pending_choice(g) {
        // Ward ransoms are rules-level picks, not behavior stages.
        if g.has_flag(obj, ObjFlags::IS_ABILITY)
            && g.objects.ability_kind[obj.idx()] == rules::WARD_KIND
        {
            out.clear();
            for pick in rules::ward_picks(g, obj) {
                out.push(Action::MakeChoice { object: obj, pick });
            }
            debug_assert!(!out.is_empty(), "a ward must always offer at least Decline");
            return out;
        }
        let source = if g.has_flag(obj, ObjFlags::IS_ABILITY) {
            g.objects.ability_source[obj.idx()]
        } else {
            obj
        };
        out.clear();
        if let Some(b) = g.behaviors.get(g.card(obj).behavior) {
            let mut picks = b.choice_options(g, source, stage);
            // Object picks collapse over equivalence classes like everything
            // else: discarding either of two identical cards is one action.
            // One extra split: whether anything on the stack already targets
            // the object. Two otherwise-identical cards are *not*
            // interchangeable as retarget picks when one is about to be hit
            // by the original — spreading copies differs from stacking them.
            let stack_targeted: Vec<ObjId> = g
                .stack()
                .iter()
                .flat_map(|&s| g.stack_targets(s))
                .filter_map(|t| t.object())
                .collect();
            let mut seen: Vec<(ClassKey, bool)> = Vec::new();
            picks.retain(|p| match p {
                crate::effect::Pick::Object(o) => {
                    let k = (class_key(g, *o), stack_targeted.contains(o));
                    if seen.contains(&k) {
                        false
                    } else {
                        seen.push(k);
                        true
                    }
                }
                _ => true,
            });
            for pick in picks {
                out.push(Action::MakeChoice { object: obj, pick });
            }
        }
        debug_assert!(!out.is_empty(), "a suspension must offer at least one pick");
        return out;
    }

    // A pending trigger with a real target choice: the controller picks as it
    // goes on the stack (CR 603.3d), before anything else happens.
    if let Some(ability) = rules::trigger_needing_targets(g) {
        let source = g.objects.ability_source[ability.idx()];
        let controller = g.objects.controller[ability.idx()];
        let raw = g.objects.ability_kind[ability.idx()];
        out.clear();
        if let (Some(kind), Some(b)) = (
            crate::effect::TriggerKind::from_u8(raw & 0x1F),
            g.behaviors.get(g.card(ability).behavior),
        ) {
            let reqs = b.trigger_targets_n(g, kind, raw >> 5, source);
            for targets in
                target_combinations_filtered(g, &reqs, controller, c.max_target_combos, |g2, idx, t| {
                    b.trigger_target_legal(g2, kind, source, idx, t)
                })
            {
                out.push(Action::ChooseTriggerTargets { ability, targets });
            }
        }
        if out.is_empty() {
            // No legal target for a required trigger target: it will resolve
            // and fizzle, which stacking targetless models exactly.
            out.push(Action::ChooseTriggerTargets { ability, targets: vec![Target::None] });
        }
        return out;
    }

    // Simultaneous triggers are ordered by their controller before they reach
    // the stack, and that choice precedes every other action.
    if let Some(owner) = rules::player_ordering_triggers(g) {
        let pending = g.zone(ZoneKind::PendingTrigger, owner).to_vec();
        out.clear();
        for order in distinct_orderings(g, &pending, c.max_block_orderings) {
            out.push(Action::OrderTriggers(order));
        }
        debug_assert!(!out.is_empty(), "trigger ordering required but none generated");
        return out;
    }

    // Once blockers are declared, the attacking player orders each attacker's
    // blockers for damage assignment before anyone gets priority (CR 509.2).
    if p == g.active {
        if let Some(&attacker) = rules::attackers_needing_block_order(g).first() {
            out.clear();
            let blockers = rules::blockers_of(g, attacker);
            for order in distinct_orderings(g, &blockers, c.max_block_orderings) {
                out.push(Action::OrderBlockers { attacker, order });
            }
            debug_assert!(!out.is_empty(), "blockers need ordering but none generated");
            return out;
        }
    }

    // Declaring attackers and blockers are special: they replace the normal
    // priority action set for that step.
    if g.step == Step::DeclareAttackers && p == g.active && !g.attackers_declared {
        gen_attacks(g, c, &mut out);
        return out;
    }
    if g.step == Step::DeclareBlockers && p == g.active.opponent() && !g.blockers_declared {
        gen_blocks(g, c, &mut out);
        // A satisfiable "must be blocked" requirement removes the option of
        // declaring no blockers (CR 509.1c) — the pass stays only as a
        // fallback when enumeration caps produced nothing else.
        if out.len() > 1 && rules::block_requirement_open(g) {
            out.retain(|a| !matches!(a, Action::PassPriority));
        }
        return out;
    }

    let sorcery_speed = g.stack().is_empty() && p == g.active && g.step.is_main();

    // Lands. Battlefield statics can add drops ("you may play an additional
    // land on each of your turns").
    let mut lands_per_turn = g.players[p.idx()].lands_per_turn;
    if g.profile.has_custom_behavior {
        for o in g.permanents_of(p) {
            if let Some(b) = g.behaviors.get(g.card(o).behavior) {
                lands_per_turn = lands_per_turn.saturating_add(b.extra_land_drops(g, o));
            }
        }
    }
    if sorcery_speed && g.players[p.idx()].lands_played < lands_per_turn {
        let mut lands: Vec<ObjId> = g
            .hand(p)
            .iter()
            .copied()
            .filter(|&o| g.card(o).types.has(TypeSet::LAND))
            .collect();
        if g.profile.has_custom_behavior {
            // Lands playable from exile grants or off the library's top.
            // Exile slots are keyed by owner: a stolen card sits in its
            // owner's slot, so both are scanned.
            for owner in [PlayerId::P0, PlayerId::P1] {
                for &o in g.zone(ZoneKind::Exile, owner) {
                    if g.objects.turn_marks[o.idx()] & rules::MARK_PLAYABLE_EXILE != 0
                        && g.objects.controller[o.idx()] == p
                        && g.card(o).types.has(TypeSet::LAND)
                    {
                        lands.push(o);
                    }
                }
            }
            if let Some(&top) = g.library(p).last() {
                if g.card(top).types.has(TypeSet::LAND) && play_from_top_granted(g, p, top) {
                    lands.push(top);
                }
            }
            // Lands playable from the graveyard under a battlefield grant
            // (Hades' "you may play cards from your graveyard" — the grant
            // hook covers plays, not just casts).
            for &o in g.zone(ZoneKind::Graveyard, p) {
                if g.card(o).types.has(TypeSet::LAND) && grave_cast_grant_for(g, p, o).is_some() {
                    lands.push(o);
                }
            }
        }
        // One action per distinct land card: two Plains in hand are one choice.
        for (_, group) in group_by_class(g, &lands) {
            if c.allows_play_land(g, group[0]) {
                out.push(Action::PlayLand(group[0]));
            } else {
                c.note_pruned(1);
            }
        }
    }

    // Spells.
    let options = mana_options(g, p);
    let restricted = restricted_mana_ready(g, p);
    let pool = g.players[p.idx()].pool;
    let hand: Vec<ObjId> = g.hand(p).to_vec();
    for (_, group) in group_by_class(g, &hand) {
        let o = group[0];
        let card = g.card(o);
        if card.types.has(TypeSet::LAND) {
            // An Adventure's spell face casts from the hand while the card
            // waits to be played as a land (CR 715.3a).
            if let Some(face_id) = card.adventure_face {
                let face = g.db.get(face_id);
                let face_speed = face.types.has(TypeSet::INSTANT);
                if (face_speed || sorcery_speed) && c.allows_cast(g, o) {
                    let cost = rules::effective_cast_cost(g, p, o, face.mana_cost);
                    let opts: std::borrow::Cow<[ManaOption]> = if restricted.is_empty() {
                        std::borrow::Cow::Borrowed(&options)
                    } else {
                        std::borrow::Cow::Owned(restricted_mana_extras(
                            g,
                            &options,
                            &restricted,
                            crate::effect::SpendPurpose::Cast(o),
                        ))
                    };
                    if ManaSolver::can_pay(&opts, &cost, &pool) {
                        let fb = g.behaviors.get(face.behavior);
                        let reqs = fb.map_or(Vec::new(), |b| b.targets(g, o));
                        let combos = target_combinations(
                            g,
                            &reqs,
                            p,
                            c.max_target_combos,
                            fb.map(|b| (b, o)),
                        );
                        for payment in ManaSolver::payments(&opts, &cost, c.max_payments) {
                            for targets in &combos {
                                out.push(Action::CastSpell {
                                    card: o,
                                    payment: payment.clone(),
                                    targets: targets.clone(),
                                    mode: ADVENTURE_MODE,
                                    x: 0,
                                    cost_object: None,
                                });
                            }
                        }
                    }
                }
            }
            continue;
        }
        let instant_speed =
            card.types.has(TypeSet::INSTANT) || card.keywords.has(crate::card::Keywords::FLASH);
        if !instant_speed && !sorcery_speed {
            continue;
        }
        let behavior = g.behaviors.get(card.behavior);
        if let Some(b) = behavior {
            if !b.castable(g, o) {
                continue;
            }
        }
        // Restricted mana joins the pool of options only for the spells its
        // rider names ("Spend this mana only to cast an Equipment spell").
        let options: std::borrow::Cow<[ManaOption]> = if restricted.is_empty() {
            std::borrow::Cow::Borrowed(&options)
        } else {
            std::borrow::Cow::Owned(restricted_mana_extras(
                g,
                &options,
                &restricted,
                crate::effect::SpendPurpose::Cast(o),
            ))
        };

        // Modal spells: the mode is part of the cast (CR 601.2b), so one
        // action exists per affordable mode x target combination. Each mode
        // carries its own total cost ("Tiered"), checked per mode — the
        // printed cost is only the cheapest tier.
        let n_modes = behavior.map_or(0, |b| b.modes(g, o));
        if n_modes > 0 {
            let b = behavior.unwrap();
            if !c.allows_cast(g, o) {
                c.note_pruned(1);
                continue;
            }
            for mode in 0..n_modes {
                let cost = rules::effective_cast_cost(
                    g, p, o, b.mode_cost(g, o, mode).unwrap_or(card.mana_cost),
                );
                if !ManaSolver::can_pay(&options, &cost, &pool) {
                    continue;
                }
                // Kicker and friends: a non-mana additional cost consumes one
                // of the candidate objects, one action per candidate class.
                let cost_choices: Vec<Option<ObjId>> = match b.extra_cost_candidates(g, o, mode) {
                    None => vec![None],
                    Some(cands) => {
                        if cands.is_empty() {
                            continue; // cost cannot be paid: mode unavailable
                        }
                        group_by_class(g, &cands)
                            .into_iter()
                            .map(|(_, members)| Some(members[0]))
                            .collect()
                    }
                };
                let reqs = b.mode_targets(g, o, mode);
                let combos = target_combinations_filtered(g, &reqs, p, c.max_target_combos, |g2, idx, t| {
                    b.mode_target_legal(g2, o, mode, idx, t)
                });
                if combos.is_empty() {
                    continue; // A mode without a legal required target cannot be chosen.
                }
                for payment in ManaSolver::payments(&options, &cost, c.max_payments) {
                    for cost_object in &cost_choices {
                        for targets in &combos {
                            out.push(Action::CastSpell {
                                card: o,
                                payment: payment.clone(),
                                targets: targets.clone(),
                                mode,
                                x: 0,
                                cost_object: *cost_object,
                            });
                        }
                    }
                }
            }
            continue;
        }

        // X spells: one cast action per affordable X (CR 601.2b). The break is
        // sound because cost is monotone in X.
        if behavior.map_or(false, |b| b.has_x_cost()) {
            let b = behavior.unwrap();
            if !c.allows_cast(g, o) {
                c.note_pruned(1);
                continue;
            }
            let reqs = b.targets(g, o);
            let combos = target_combinations(g, &reqs, p, c.max_target_combos, Some((b, o)));
            if combos.is_empty() {
                continue;
            }
            for x in 0..=MAX_X {
                let mut cost = card.mana_cost;
                cost.generic = cost.generic.saturating_add(x);
                let cost = rules::effective_cast_cost(g, p, o, cost);
                if !ManaSolver::can_pay(&options, &cost, &pool) {
                    break;
                }
                for payment in ManaSolver::payments(&options, &cost, c.max_payments) {
                    for targets in &combos {
                        out.push(Action::CastSpell {
                            card: o,
                            payment: payment.clone(),
                            targets: targets.clone(),
                            mode: 0,
                            x,
                            cost_object: None,
                        });
                    }
                }
            }
            continue;
        }

        let eff_cost = rules::effective_cast_cost(g, p, o, card.mana_cost);
        if !ManaSolver::can_pay(&options, &eff_cost, &pool) {
            continue;
        }
        if !c.allows_cast(g, o) {
            c.note_pruned(1);
            continue;
        }

        let reqs = match behavior {
            Some(b) => b.targets(g, o),
            None => Vec::new(),
        };

        let payments = ManaSolver::payments(&options, &eff_cost, c.max_payments);
        let combos =
            target_combinations(g, &reqs, p, c.max_target_combos, behavior.map(|b| (b, o)));
        if combos.is_empty() {
            continue;
        }
        for payment in payments {
            for targets in &combos {
                out.push(Action::CastSpell {
                    card: o,
                    payment: payment.clone(),
                    targets: targets.clone(),
                    mode: 0,
                    x: 0,
                    cost_object: None,
                });
            }
        }
    }

    // Flashback (CR 702.34): cards castable from the graveyard for their
    // flashback cost. The same modal/extra-cost enumeration as hand casts;
    // the flashback cost replaces every mode's cost.
    if g.profile.has_custom_behavior {
        let yard: Vec<ObjId> = g.zone(ZoneKind::Graveyard, p).to_vec();
        for (_, group) in group_by_class(g, &yard) {
            let o = group[0];
            let card = g.card(o);
            let Some(b) = g.behaviors.get(card.behavior) else { continue };
            let Some(fb) = b.flashback_cost(g, o) else { continue };
            let instant_speed = card.types.has(TypeSet::INSTANT);
            if !instant_speed && !sorcery_speed {
                continue;
            }
            if !b.castable(g, o) {
                continue;
            }
            if !c.allows_cast(g, o) {
                c.note_pruned(1);
                continue;
            }
            let cost = rules::effective_cast_cost(g, p, o, fb);
            if !ManaSolver::can_pay(&options, &cost, &pool) {
                continue;
            }
            let n_modes = b.modes(g, o).max(1);
            for mode in 0..n_modes {
                let cost_choices: Vec<Option<ObjId>> = match b.extra_cost_candidates(g, o, mode) {
                    None => vec![None],
                    Some(cands) => {
                        if cands.is_empty() {
                            continue;
                        }
                        group_by_class(g, &cands)
                            .into_iter()
                            .map(|(_, members)| Some(members[0]))
                            .collect()
                    }
                };
                let reqs = if b.modes(g, o) > 0 { b.mode_targets(g, o, mode) } else { b.targets(g, o) };
                let combos = target_combinations_filtered(g, &reqs, p, c.max_target_combos, |g2, idx, t| {
                    b.mode_target_legal(g2, o, mode, idx, t)
                });
                if combos.is_empty() {
                    continue;
                }
                for payment in ManaSolver::payments(&options, &cost, c.max_payments) {
                    for cost_object in &cost_choices {
                        for targets in &combos {
                            out.push(Action::CastSpell {
                                card: o,
                                payment: payment.clone(),
                                targets: targets.clone(),
                                mode,
                                x: 0,
                                cost_object: *cost_object,
                            });
                        }
                    }
                }
            }
        }
    }

    // Casts granted from elsewhere: marked exile cards, the library's top,
    // and battlefield graveyard-cast grants. All pay printed costs (plus any
    // grant tax), through the same reduction funnel as everything else.
    if g.profile.has_custom_behavior {
        let mut elsewhere: Vec<ObjId> = Vec::new();
        for owner in [PlayerId::P0, PlayerId::P1] {
            for &o in g.zone(ZoneKind::Exile, owner) {
                let marked = g.objects.turn_marks[o.idx()] & rules::MARK_PLAYABLE_EXILE != 0
                    && g.objects.controller[o.idx()] == p;
                // "You may play that card for as long as you control ~":
                // exile-with grants keyed to a battlefield permanent.
                let linked = {
                    let a = g.objects.attached_to[o.idx()];
                    a.is_some()
                        && g.on_battlefield(a)
                        && g.controller(a) == p
                        && g.behaviors
                            .get(g.card(a).behavior)
                            .is_some_and(|b| b.grants_play_exiled_with(g, a))
                };
                if (marked || linked) && !g.card(o).types.has(TypeSet::LAND) {
                    elsewhere.push(o);
                }
            }
        }
        if let Some(&top) = g.library(p).last() {
            if !g.card(top).types.has(TypeSet::LAND) && play_from_top_granted(g, p, top) {
                elsewhere.push(top);
            }
        }
        let yard: Vec<ObjId> = g.zone(ZoneKind::Graveyard, p).to_vec();
        for (_, group) in group_by_class(g, &yard) {
            let o = group[0];
            if grave_cast_grant_for(g, p, o).is_some()
                && g.behaviors.get(g.card(o).behavior).and_then(|b| b.flashback_cost(g, o)).is_none()
            {
                elsewhere.push(o);
            }
        }
        for o in elsewhere {
            let card = g.card(o);
            let instant_speed =
                card.types.has(TypeSet::INSTANT) || card.keywords.has(crate::card::Keywords::FLASH);
            if !instant_speed && !sorcery_speed {
                continue;
            }
            let behavior = g.behaviors.get(card.behavior);
            if let Some(b) = behavior {
                if !b.castable(g, o) {
                    continue;
                }
            }
            if !c.allows_cast(g, o) {
                c.note_pruned(1);
                continue;
            }
            if let Some(grant) = grave_cast_grant_for(g, p, o) {
                if g.zone_of(o) == ZoneKind::Graveyard
                    && g.players[p.idx()].life <= grant.extra_life
                {
                    continue;
                }
            }
            // A marked exile card may carry a grant: free or any-type mana
            // (its x_value bits, set when the permission was given).
            let bits = if g.zone_of(o) == ZoneKind::Exile
                && g.objects.turn_marks[o.idx()] & rules::MARK_PLAYABLE_EXILE != 0
            {
                g.objects.x_value[o.idx()]
            } else {
                0
            };
            let free = bits & rules::EXILE_GRANT_FREE != 0;
            let cost = if free {
                crate::mana::ManaCost::FREE
            } else if bits & rules::EXILE_GRANT_ANY != 0 {
                let mut c0 = crate::mana::ManaCost::FREE;
                c0.generic = card.mana_cost.mana_value();
                rules::effective_cast_cost(g, p, o, c0)
            } else {
                rules::effective_cast_cost(g, p, o, card.mana_cost)
            };
            if !ManaSolver::can_pay(&options, &cost, &pool) {
                continue;
            }
            let reqs = behavior.map(|b| b.targets(g, o)).unwrap_or_default();
            let combos =
                target_combinations(g, &reqs, p, c.max_target_combos, behavior.map(|b| (b, o)));
            if combos.is_empty() {
                continue;
            }
            let payments = if cost == crate::mana::ManaCost::FREE {
                vec![Payment::default()]
            } else {
                ManaSolver::payments(&options, &cost, c.max_payments)
            };
            for payment in payments {
                for targets in &combos {
                    out.push(Action::CastSpell {
                        card: o,
                        payment: payment.clone(),
                        targets: targets.clone(),
                        mode: 0,
                        x: 0,
                        cost_object: None,
                    });
                }
            }
        }
    }

    gen_hand_activated(g, c, p, &options, &restricted, &pool, &mut out);
    gen_graveyard_activated(g, c, p, sorcery_speed, &options, &restricted, &pool, &mut out);

    gen_activated(g, c, p, sorcery_speed, &options, &restricted, &pool, &mut out);
    gen_crew(g, c, p, &mut out);

    out
}

/// Generate crew activations (CR 702.121c: any time the controller has
/// priority). Only *minimal* crews are offered — tapping more creatures than
/// needed is strictly dominated, the same Pareto rule the mana solver uses.
fn gen_crew(g: &Game, c: &ConstraintSet, p: PlayerId, out: &mut Vec<Action>) {
    if !g.profile.has_custom_behavior {
        return;
    }
    let vehicles: Vec<ObjId> = g.permanents_of(p).collect();
    for (_, group) in group_by_class(g, &vehicles) {
        let v = group[0];
        let Some(b) = g.behaviors.get(g.card(v).behavior) else { continue };
        let n = b.crew_cost() as i16;
        if n == 0 || g.has_flag(v, ObjFlags::ANIMATED) || rules::abilities_locked(g, v) {
            continue;
        }
        // Untapped creatures — including other animated Vehicles.
        let crews: Vec<ObjId> = g
            .creatures_of(p)
            .filter(|&o| !g.has_flag(o, ObjFlags::TAPPED))
            .collect();
        let groups = group_by_class(g, &crews);
        // Singles first: one action per class whose power suffices.
        let mut any_single = false;
        for (_, members) in &groups {
            let m = members[0];
            if rules::derived_pt(g, m).0 >= n {
                out.push(Action::Crew { vehicle: v, crew: vec![m] });
                any_single = true;
            }
        }
        if any_single {
            continue; // Pairs would tap a second creature for nothing.
        }
        // Pairs, allowing two members of one class.
        let mut candidates: Vec<ObjId> = Vec::new();
        for (_, members) in &groups {
            candidates.extend(members.iter().take(2));
        }
        let mut found_pair = false;
        for i in 0..candidates.len() {
            for j in (i + 1)..candidates.len() {
                let (a, b2) = (candidates[i], candidates[j]);
                if rules::derived_pt(g, a).0 + rules::derived_pt(g, b2).0 >= n {
                    out.push(Action::Crew { vehicle: v, crew: vec![a, b2] });
                    found_pair = true;
                }
            }
        }
        // Larger crews than two exist in principle; if the total power could
        // reach the cost but pairs cannot, the omission is counted.
        if !found_pair {
            let total: i16 = crews.iter().map(|&o| rules::derived_pt(g, o).0.max(0)).sum();
            if total >= n {
                c.note_pruned(1);
            }
        }
    }
}

/// Whether any battlefield permanent lets `p` play `card` off the top of
/// their library.
fn play_from_top_granted(g: &Game, p: PlayerId, card: ObjId) -> bool {
    g.battlefield().iter().any(|&o| {
        g.behaviors
            .get(g.card(o).behavior)
            .map_or(false, |b| b.grants_play_from_top(g, o, p, card))
    })
}

/// The first graveyard-cast grant applying to `card` for caster `p`.
fn grave_cast_grant_for(g: &Game, p: PlayerId, card: ObjId) -> Option<crate::effect::GraveCastGrant> {
    if g.zone_of(card) != ZoneKind::Graveyard || g.objects.owner[card.idx()] != p {
        return None;
    }
    for o in g.battlefield() {
        if let Some(b) = g.behaviors.get(g.card(*o).behavior) {
            if let Some(gr) = b.grave_cast_grant(g, *o, p, card) {
                return Some(gr);
            }
        }
    }
    None
}

/// Ceiling on enumerated X values. High enough that any reachable board can
/// express its full mana into X; a bound at all so a degenerate state cannot
/// make move generation itself unbounded.
const MAX_X: u8 = 12;

/// Tap payment sources, add their mana to the pool, and consume any
/// sacrifice-on-tap sources (Treasure). Shared by casting and activation.
/// Public because effects that let a player pay mana mid-resolution
/// (Syncopate's "unless its controller pays {X}") execute the same payments.
pub fn pay_taps(g: &mut Game, payment: &Payment, pool: &mut crate::mana::ManaPool) {
    for (src, color) in &payment.taps {
        g.add_flag(*src, ObjFlags::TAPPED);
        let cd = g.card(*src);
        // A tap the printed data explains uses the printed amount; anything
        // else (a granted "{T}: Add one mana of any color", a restricted
        // behavior-side mana ability) adds exactly one mana.
        match color {
            Some(c) => {
                let native =
                    !cd.produces_colorless && cd.produces.has(*c) && cd.produces_amount > 0;
                pool.add(*c, if native { cd.produces_amount } else { 1 });
            }
            None => {
                let native = cd.produces_colorless && cd.produces_amount > 0;
                let mut n = if native { cd.produces_amount } else { 1 };
                // "Whenever you tap a land for {C}, add an additional {C}"
                // (Ultima, Origin of Oblivion).
                if cd.types.has(crate::card::TypeSet::LAND) && g.profile.has_custom_behavior {
                    let p = g.controller(*src);
                    let bonus: u8 = g
                        .permanents_of(p)
                        .filter_map(|w| {
                            g.behaviors
                                .get(g.card(w).behavior)
                                .map(|b| b.extra_colorless_on_land_tap(g, w))
                        })
                        .sum();
                    n = n.saturating_add(bonus);
                }
                pool.add_colorless(n);
            }
        }
        if cd.sacrifice_on_tap {
            rules::sacrifice_permanent(g, *src);
        }
    }
}

/// Generate activations of hand abilities — cycling (CR 702.29). Instant
/// speed: any time the player has priority.
fn gen_hand_activated(
    g: &Game,
    c: &ConstraintSet,
    p: PlayerId,
    options: &[ManaOption],
    restricted: &[ObjId],
    pool: &crate::mana::ManaPool,
    out: &mut Vec<Action>,
) {
    if !g.profile.has_custom_behavior {
        return;
    }
    let hand: Vec<ObjId> = g.hand(p).to_vec();
    for (_, group) in group_by_class(g, &hand) {
        let o = group[0];
        let Some(b) = g.behaviors.get(g.card(o).behavior) else {
            continue;
        };
        for (index, spec) in b.hand_abilities(g, o).into_iter().enumerate() {
            let options: std::borrow::Cow<[ManaOption]> = if restricted.is_empty() {
                std::borrow::Cow::Borrowed(options)
            } else {
                std::borrow::Cow::Owned(restricted_mana_extras(
                    g,
                    options,
                    restricted,
                    crate::effect::SpendPurpose::Ability { source: o, equip: false },
                ))
            };
            if !ManaSolver::can_pay(&options, &spec.mana, pool) {
                continue;
            }
            for payment in ManaSolver::payments(&options, &spec.mana, c.max_payments) {
                out.push(Action::ActivateFromHand { card: o, index: index as u8, payment });
            }
        }
    }
}

/// Generate activations of non-mana activated abilities (CR 602).
fn gen_activated(
    g: &Game,
    c: &ConstraintSet,
    p: PlayerId,
    sorcery_speed: bool,
    options: &[ManaOption],
    restricted: &[ObjId],
    pool: &crate::mana::ManaPool,
    out: &mut Vec<Action>,
) {
    if !g.profile.has_custom_behavior {
        return;
    }
    let sources: Vec<ObjId> = g.permanents_of(p).collect();
    for (_, group) in group_by_class(g, &sources) {
        let o = group[0];
        let behavior = g.behaviors.get(g.card(o).behavior);
        let Some(b) = behavior else { continue };
        if rules::abilities_locked(g, o) {
            continue; // "its activated abilities can't be activated"
        }
        for (index, spec) in b.abilities(g, o).into_iter().enumerate() {
            if spec.sorcery_only && !sorcery_speed {
                continue;
            }
            if spec.once_per_turn && g.used_this_turn(o) {
                continue;
            }
            if spec.your_turn_only && p != g.active {
                continue;
            }
            if spec.available.is_some_and(|f| !f(g, o)) {
                continue;
            }
            if spec.tap_self {
                if g.has_flag(o, ObjFlags::TAPPED) {
                    continue;
                }
                // {T} costs on creatures respect summoning sickness (CR 302.6).
                if g.is_creature(o) && g.has_flag(o, ObjFlags::SUMMONING_SICK) {
                    continue;
                }
            }
            if spec.life > 0 && g.players[p.idx()].life <= spec.life {
                continue;
            }
            // The source cannot tap for mana and be tapped as a cost at once.
            let mut usable: Vec<ManaOption> = if spec.tap_self || spec.sacrifice_self || spec.exile_self {
                options.iter().filter(|m| m.source != o).cloned().collect()
            } else {
                options.to_vec()
            };
            // Restricted mana that names activations ("... or activate an
            // equip ability", "... an ability of an artifact source").
            if !restricted.is_empty() {
                let purpose =
                    crate::effect::SpendPurpose::Ability { source: o, equip: spec.is_equip };
                let consumed = spec.tap_self || spec.sacrifice_self || spec.exile_self;
                for &r in restricted {
                    if consumed && r == o {
                        continue;
                    }
                    if let Some(opt) = g
                        .behaviors
                        .get(g.card(r).behavior)
                        .and_then(|b| b.restricted_mana(g, r, purpose))
                    {
                        usable.push(opt);
                    }
                }
            }
            // Equip specs skip this fast-path filter: a per-target discount
            // (Cloud) can make an otherwise unpayable cost payable, and the
            // per-tier can_pay below is exact.
            if !(spec.is_equip && g.profile.has_custom_behavior)
                && !ManaSolver::can_pay(&usable, &spec.mana, pool)
            {
                continue;
            }

            // "Sacrifice another <filter>" cost: one action per candidate
            // class — or per unordered pair of classes for two-permanent
            // costs ("Sacrifice two artifacts").
            let sac_choices: Vec<Vec<ObjId>> = match spec.sacrifice_other {
                None => vec![Vec::new()],
                Some(f) => {
                    let cands: Vec<ObjId> = g
                        .permanents_of(p)
                        .filter(|&x| x != o && f(g, x))
                        .collect();
                    if cands.len() < spec.sacrifice_other_n as usize {
                        continue; // cost cannot be paid
                    }
                    let groups = group_by_class(g, &cands);
                    match spec.sacrifice_other_n {
                        1 => groups.into_iter().map(|(_, m)| vec![m[0]]).collect(),
                        2 => {
                            let mut out = Vec::new();
                            for i in 0..groups.len() {
                                if groups[i].1.len() >= 2 {
                                    out.push(vec![groups[i].1[0], groups[i].1[1]]);
                                }
                                for j in i + 1..groups.len() {
                                    out.push(vec![groups[i].1[0], groups[j].1[0]]);
                                }
                            }
                            out
                        }
                        n => unimplemented!("sacrifice_other_n = {n} has no enumerator yet"),
                    }
                }
            };

            let reqs = spec.targets.clone();
            let filters = spec.target_filters.clone();
            let combos = target_combinations_filtered(
                g,
                &reqs,
                p,
                c.max_target_combos,
                |g, idx, t| match (filters.get(idx).copied().flatten(), t) {
                    (Some(f), Target::Object(obj)) => f(g, o, obj),
                    _ => true,
                },
            );
            if combos.is_empty() {
                continue;
            }
            // {X} in the activation cost: one enumeration per affordable X
            // (CR 602.2a), mirroring X spells. Weight 0 is the plain case.
            let x_values: Vec<u8> = if spec.x_weight == 0 {
                vec![0]
            } else {
                (spec.x_min..=12).collect()
            };
            // Per-target equip discounts (Cloud, Planet's Champion) make
            // the cost depend on the chosen target: group combos by their
            // discount and enumerate payments per group.
            let discounts: Vec<u8> =
                combos.iter().map(|t| equip_target_discount(g, p, &spec, t)).collect();
            let mut discount_tiers: Vec<u8> = discounts.clone();
            discount_tiers.sort_unstable();
            discount_tiers.dedup();
            for x in x_values {
                for &d in &discount_tiers {
                    let mut cost = spec.mana;
                    cost.generic = cost.generic.saturating_add(x.saturating_mul(spec.x_weight));
                    cost.generic = cost.generic.saturating_sub(d);
                    if !ManaSolver::can_pay(&usable, &cost, pool) {
                        continue;
                    }
                    let payments = ManaSolver::payments(&usable, &cost, c.max_payments);
                    for payment in &payments {
                        for sac in &sac_choices {
                            for (targets, &td) in combos.iter().zip(&discounts) {
                                if td != d {
                                    continue;
                                }
                                out.push(Action::ActivateAbility {
                                    source: o,
                                    index: index as u8,
                                    payment: payment.clone(),
                                    sacrifice: sac.clone(),
                                    targets: targets.clone(),
                                    x,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
}

// Declaration state is now explicit on `Game`; see `GlobalField::AttackersDeclared`.

/// Generate attack declarations over equivalence classes.
///
/// With `n` creatures in `k` classes of sizes `s_1..s_k`, this produces
/// `prod(s_i + 1)` assignments instead of `2^n`. Eight identical tokens go from
/// 256 options to 9.
fn gen_attacks(g: &Game, c: &ConstraintSet, out: &mut Vec<Action>) {
    if c.never_attack {
        c.note_pruned(1);
        return;
    }
    let eligible: Vec<ObjId> = g
        .creatures_of(g.active)
        .filter(|&o| rules::can_attack(g, o))
        .filter(|&o| c.allows_attack(g, o))
        .collect();
    if eligible.is_empty() {
        return;
    }

    let groups = group_by_class(g, &eligible);
    // Counts per class, enumerated as a mixed-radix odometer.
    let mut counts = vec![0usize; groups.len()];
    let mut generated = 0usize;
    loop {
        let mut atk = Vec::new();
        for (i, (_, members)) in groups.iter().enumerate() {
            atk.extend_from_slice(&members[..counts[i]]);
        }
        if !atk.is_empty() {
            out.push(Action::DeclareAttackers(atk));
            generated += 1;
            if generated >= c.max_attack_assignments {
                c.note_pruned(1);
                return;
            }
        }
        // Increment the odometer.
        let mut i = 0;
        loop {
            if i == groups.len() {
                return;
            }
            if counts[i] < groups[i].1.len() {
                counts[i] += 1;
                break;
            }
            counts[i] = 0;
            i += 1;
        }
    }
}

/// Generate block assignments over equivalence classes.
///
/// This is the worst offender in Magic for branching factor, so it is both
/// class-canonicalized and hard-capped. When the cap bites, the omission is
/// recorded rather than silently swallowed.
fn gen_blocks(g: &Game, c: &ConstraintSet, out: &mut Vec<Action>) {
    if c.never_block {
        c.note_pruned(1);
        return;
    }
    let defender = g.active.opponent();
    let attackers: Vec<ObjId> = g
        .battlefield()
        .iter()
        .copied()
        .filter(|&o| g.has_flag(o, ObjFlags::ATTACKING))
        .collect();
    if attackers.is_empty() {
        return;
    }
    let blockers: Vec<ObjId> = g
        .creatures_of(defender)
        .filter(|&o| !g.has_flag(o, ObjFlags::TAPPED))
        .filter(|&o| c.allows_block(g, o))
        .collect();
    if blockers.is_empty() {
        return;
    }

    // Canonicalize both sides: one representative per class on each side, then
    // enumerate assignments of blocker-classes to attacker-classes.
    let bgroups = group_by_class(g, &blockers);
    let agroups = group_by_class(g, &attackers);

    let mut assignment: Vec<(ObjId, ObjId)> = Vec::new();
    let mut used: Vec<usize> = vec![0; bgroups.len()];
    let mut count = 0usize;
    let mut truncated = false;

    // Depth-first over blocker classes: each class member either does not block,
    // or blocks the representative of some attacker class it legally can.
    fn rec(
        g: &Game,
        bi: usize,
        bgroups: &[(ClassKey, Vec<ObjId>)],
        agroups: &[(ClassKey, Vec<ObjId>)],
        used: &mut Vec<usize>,
        assignment: &mut Vec<(ObjId, ObjId)>,
        out: &mut Vec<Action>,
        count: &mut usize,
        truncated: &mut bool,
        cap: usize,
    ) {
        if *count >= cap {
            *truncated = true;
            return;
        }
        if bi == bgroups.len() {
            if !assignment.is_empty() && legal_block_assignment(g, assignment) {
                out.push(Action::DeclareBlockers(assignment.clone()));
                *count += 1;
            }
            return;
        }
        let members = &bgroups[bi].1;
        // How many of this class block, and what they block. Members are
        // interchangeable, so we only choose "how many go to attacker class j".
        fn distribute(
            g: &Game,
            bi: usize,
            mi: usize,
            bgroups: &[(ClassKey, Vec<ObjId>)],
            agroups: &[(ClassKey, Vec<ObjId>)],
            used: &mut Vec<usize>,
            assignment: &mut Vec<(ObjId, ObjId)>,
            out: &mut Vec<Action>,
            count: &mut usize,
            truncated: &mut bool,
            cap: usize,
        ) {
            let members = &bgroups[bi].1;
            if mi == members.len() {
                rec(
                    g, bi + 1, bgroups, agroups, used, assignment, out, count, truncated, cap,
                );
                return;
            }
            let b = members[mi];
            // Option: this creature does not block.
            distribute(
                g, bi, mi + 1, bgroups, agroups, used, assignment, out, count, truncated, cap,
            );
            if *count >= cap {
                *truncated = true;
                return;
            }
            // Option: block the representative of each attacker class.
            for (_, amembers) in agroups {
                let a = amembers[0];
                if !rules::can_block(g, b, a) {
                    continue;
                }
                assignment.push((b, a));
                distribute(
                    g, bi, mi + 1, bgroups, agroups, used, assignment, out, count, truncated, cap,
                );
                assignment.pop();
                if *count >= cap {
                    *truncated = true;
                    return;
                }
            }
        }
        let _ = members;
        distribute(
            g, bi, 0, bgroups, agroups, used, assignment, out, count, truncated, cap,
        );
    }

    rec(
        g,
        0,
        &bgroups,
        &agroups,
        &mut used,
        &mut assignment,
        out,
        &mut count,
        &mut truncated,
        c.max_block_assignments,
    );
    if truncated {
        c.note_pruned(1);
    }
}

/// Permutations of `objs` that are actually distinct.
///
/// Two orderings that only swap interchangeable creatures produce identical
/// damage assignment, so only one representative of each is generated. For the
/// common case of several identical blockers this collapses `n!` to 1.
fn distinct_orderings(g: &Game, objs: &[ObjId], cap: usize) -> Vec<Vec<ObjId>> {
    let mut out: Vec<Vec<ObjId>> = Vec::new();
    let mut seen: Vec<Vec<ClassKey>> = Vec::new();
    let mut cur: Vec<ObjId> = Vec::new();
    let mut used = vec![false; objs.len()];

    fn rec(
        g: &Game,
        objs: &[ObjId],
        used: &mut Vec<bool>,
        cur: &mut Vec<ObjId>,
        out: &mut Vec<Vec<ObjId>>,
        seen: &mut Vec<Vec<ClassKey>>,
        cap: usize,
    ) {
        if out.len() >= cap {
            return;
        }
        if cur.len() == objs.len() {
            let sig: Vec<ClassKey> = cur.iter().map(|&o| class_key(g, o)).collect();
            if !seen.contains(&sig) {
                seen.push(sig);
                out.push(cur.clone());
            }
            return;
        }
        for i in 0..objs.len() {
            if used[i] {
                continue;
            }
            used[i] = true;
            cur.push(objs[i]);
            rec(g, objs, used, cur, out, seen, cap);
            cur.pop();
            used[i] = false;
        }
    }
    rec(g, objs, &mut used, &mut cur, &mut out, &mut seen, cap);
    out
}

/// Menace and similar restrictions apply to the assignment as a whole, so they
/// are checked once a complete candidate exists (CR 509.1c).
fn legal_block_assignment(g: &Game, assignment: &[(ObjId, ObjId)]) -> bool {
    let mut attackers: Vec<ObjId> = assignment.iter().map(|(_, a)| *a).collect();
    attackers.sort();
    attackers.dedup();
    for a in attackers {
        let n = assignment.iter().filter(|(_, x)| *x == a).count();
        if n < rules::min_blockers(g, a) {
            return false;
        }
    }
    // Blocking requirements (CR 509.1c): a "must be blocked if able"
    // attacker may stay unblocked only when nobody able to block it is
    // still free in this assignment.
    if g.profile.has_custom_behavior || g.profile.has_attachments {
        let defender = g.active.opponent();
        for &a in g.battlefield() {
            if !g.has_flag(a, ObjFlags::ATTACKING)
                || !rules::must_be_blocked(g, a)
                || assignment.iter().any(|(_, x)| *x == a)
            {
                continue;
            }
            let free_able = g.creatures_of(defender).any(|b| {
                !g.has_flag(b, ObjFlags::TAPPED)
                    && rules::can_block(g, b, a)
                    && !assignment.iter().any(|(bb, _)| *bb == b)
            });
            if free_able {
                return false;
            }
        }
    }
    true
}

// ------------------------------------------------------------------ applying

/// Apply an action, opening an undo frame.
///
/// Always paired with [`undo_action`] in search; call `Game::commit_frame`
/// instead to keep it.
pub fn apply_action(g: &mut Game, a: &Action) {
    g.push_frame();
    let p = g.priority;

    match a {
        Action::PassPriority => {
            g.set_passes(g.consecutive_passes + 1);
            g.set_priority(p.opponent());
        }
        Action::PlayLand(o) => {
            let m = g.objects.turn_marks[o.idx()];
            if m & rules::MARK_PLAYABLE_EXILE != 0 {
                g.set_turn_marks(*o, m & !rules::MARK_PLAYABLE_EXILE);
            }
            let owner = g.objects.owner[o.idx()];
            // A land played from the graveyard is a graveyard exit
            // (LeftGraveyard watchers fire, same as a graveyard cast).
            let from_yard = g.zone_of(*o) == ZoneKind::Graveyard;
            g.move_to_zone(*o, ZoneKey::new(ZoneKind::Battlefield, owner));
            if from_yard {
                rules::on_left_graveyard(g, owner);
            }
            if g.card(*o).enters_tapped {
                g.add_flag(*o, ObjFlags::TAPPED);
            }
            // Lands carry the marker too: one that transforms into a Vehicle
            // the turn it was played has not been controlled since the turn
            // began (CR 302.6). Mana production never consults the flag.
            g.add_flag(*o, ObjFlags::SUMMONING_SICK);
            let n = g.players[p.idx()].lands_played;
            g.set_lands_played(p, n + 1);
            let ts = g.next_timestamp();
            g.set_obj_timestamp(*o, ts);
            // Lands skip the stack but still enter the battlefield, and
            // "when this land enters" and landfall triggers are real cards
            // (CR 603.6a).
            crate::rules::on_permanent_entered(g, *o);
            // Playing a land does not use the stack and does not pass priority.
            g.set_passes(0);
        }
        Action::CastSpell {
            card,
            payment,
            targets,
            mode,
            x,
            cost_object,
        } => {
            perform_cast(g, p, *card, payment, targets, *mode, *x, *cost_object, None);
        }
        Action::MakeChoice { object, pick } => {
            rules::apply_pick(g, *object, *pick);
        }
        Action::ChooseTriggerTargets { ability, targets } => {
            g.set_stack_targets(*ability, targets);
            // Explicit marker: declining an optional target writes nothing to
            // the target columns, so "chosen" needs its own bit.
            g.add_flag(*ability, ObjFlags::TARGETS_CHOSEN);
            let actor = g.objects.controller[ability.idx()];
            rules::fire_ward_triggers(g, *ability, actor);
        }
        Action::ActivateAbility {
            source,
            index,
            payment,
            sacrifice,
            targets,
            x,
        } => {
            let behavior_id = g.card(*source).behavior;
            // A graveyard card activates its graveyard ability list
            // (Relentless X-ATM092's self-return); battlefield permanents
            // their normal one.
            let in_graveyard = g.zone_of(*source) == ZoneKind::Graveyard;
            let spec = g
                .behaviors
                .get(behavior_id)
                .map(|b| {
                    if in_graveyard {
                        b.graveyard_abilities(g, *source)
                    } else {
                        b.abilities(g, *source)
                    }
                })
                .and_then(|specs| specs.get(*index as usize).cloned())
                .expect("activated an ability the card does not have");

            // Last-known information (CR 608.2h): an ability that reads its
            // source's characteristics after the source is sacrificed sees
            // them as they last existed on the battlefield. Snapshot power
            // before any cost is paid; the ability object carries it in
            // x_value, and the +1/+1 counter count in combat_order (Zack
            // Fair moves his counters, not his power).
            let (last_power, _) = rules::derived_pt(g, *source);
            let last_counters = g.objects.plus_counters[source.idx()].clamp(0, 255) as u8;

            // Costs are paid on activation (CR 602.2b), before resolution.
            let mut pool = g.players[p.idx()].pool;
            pay_taps(g, payment, &mut pool);
            let mut cost = spec.mana;
            cost.generic = cost.generic.saturating_add(x.saturating_mul(spec.x_weight));
            // Per-target equip discounts (Cloud, Planet's Champion) were
            // applied at generation; mirror them so the spend balances.
            cost.generic = cost
                .generic
                .saturating_sub(equip_target_discount(g, p, &spec, targets));
            let paid = pool.try_spend(&cost);
            debug_assert!(paid, "move generator produced an unpayable activation");
            g.set_pool(p, pool);
            if spec.life > 0 {
                rules::lose_life(g, p, spec.life);
            }
            if spec.tap_self {
                g.add_flag(*source, ObjFlags::TAPPED);
            }
            for sac in sacrifice {
                rules::sacrifice_permanent(g, *sac);
            }
            if spec.sacrifice_self {
                rules::sacrifice_permanent(g, *source);
            }

            if spec.exile_self {
                // A cost, not a death: no dies triggers fire, and it is paid
                // before resolution — including before a mana ability's
                // immediate resolution (CR 602.2b, 605.3).
                let owner = g.objects.owner[source.idx()];
                g.move_to_zone(*source, ZoneKey::new(ZoneKind::Exile, owner));
            }
            if spec.once_per_turn {
                g.mark_used_this_turn(*source);
            }
            // A mana ability resolves immediately, with no stack object and
            // no priority round (CR 605.3): the mana is simply in the pool.
            if spec.adds_mana.is_some() || !spec.adds_mana_multi.is_empty() {
                let mut pool = g.players[p.idx()].pool;
                if let Some(color) = spec.adds_mana {
                    pool.add(color, 1);
                }
                for (color, n) in &spec.adds_mana_multi {
                    pool.add(*color, *n);
                }
                g.set_pool(p, pool);
                // "Add {U}. When you next cast ..." — the rider is part of
                // the mana ability's resolution (Ether).
                if let Some(b) = g.behaviors.clone().get(behavior_id) {
                    b.mana_ability_rider(g, *source, *index as usize);
                }
                g.set_passes(0);
                rules::state_based_actions(g);
                return;
            }
            // The ability becomes a real object on the stack (CR 602.2a).
            let card = g.objects.card[source.idx()];
            let ability = g.create_object(card, p, ZoneKey::new(ZoneKind::Stack, p), true);
            g.add_flag(ability, ObjFlags::IS_ABILITY);
            let base = if in_graveyard {
                rules::GRAVE_ACTIVATED_BASE
            } else {
                rules::ACTIVATED_BASE
            };
            g.set_ability_kind(ability, base + *index);
            g.set_ability_source(ability, *source);
            g.set_stack_targets(ability, targets);
            // x_value carries the chosen X for {X} abilities; otherwise the
            // last-known-power snapshot (CR 608.2h) for sacrifice-powered
            // ones. No ability needs both.
            if spec.x_weight > 0 {
                g.set_x_value(ability, *x as u16);
            } else {
                g.set_x_value(ability, last_power.max(0) as u16);
            }
            g.set_combat_order(ability, last_counters);
            // Post-cost snapshot hook (Zack Fair records his Equipment
            // before state-based actions orphan it).
            if let Some(b) = g.behaviors.clone().get(behavior_id) {
                b.on_activation_paid(g, ability, *source);
            }
            rules::fire_ward_triggers(g, ability, p);
            g.set_passes(0);
            g.set_priority(p);
        }
        Action::ActivateFromHand { card, index, payment } => {
            let spec = g
                .behaviors
                .clone()
                .get(g.card(*card).behavior)
                .map(|b| b.hand_abilities(g, *card))
                .and_then(|specs| specs.get(*index as usize).cloned())
                .expect("activated a hand ability the card does not have");

            let mut pool = g.players[p.idx()].pool;
            pay_taps(g, payment, &mut pool);
            let paid = pool.try_spend(&spec.mana);
            debug_assert!(paid, "move generator produced an unpayable cycling");
            g.set_pool(p, pool);

            // Discarding the card is part of the cost (CR 702.29b), so it is
            // in the graveyard before the ability is even on the stack.
            let owner = g.objects.owner[card.idx()];
            g.move_to_zone(*card, ZoneKey::new(ZoneKind::Graveyard, owner));

            let cid = g.objects.card[card.idx()];
            let ability = g.create_object(cid, p, ZoneKey::new(ZoneKind::Stack, p), true);
            g.add_flag(ability, ObjFlags::IS_ABILITY);
            g.set_ability_kind(ability, rules::HAND_ACTIVATED_BASE + *index);
            g.set_ability_source(ability, *card);
            g.set_passes(0);
            g.set_priority(p);
        }
        Action::Crew { vehicle, crew } => {
            // Tapping the crew is the cost, paid on activation (CR 601.2h via
            // 602.2b); the animation happens on resolution.
            for &o in crew {
                g.add_flag(o, ObjFlags::TAPPED);
                // "A Vehicle crewed by ~ this turn" watchers mark the ride.
                if g.profile.has_custom_behavior {
                    let marked = g.battlefield().iter().any(|&w| {
                        g.behaviors
                            .get(g.card(w).behavior)
                            .is_some_and(|b| b.marks_crew(g, w, o))
                    });
                    if marked {
                        g.add_flag(*vehicle, ObjFlags::CREW_MARKED);
                    }
                }
            }
            let card = g.objects.card[vehicle.idx()];
            let ability = g.create_object(card, p, ZoneKey::new(ZoneKind::Stack, p), true);
            g.add_flag(ability, ObjFlags::IS_ABILITY);
            g.set_ability_kind(ability, rules::CREW_KIND);
            g.set_ability_source(ability, *vehicle);
            g.set_passes(0);
            g.set_priority(p);
        }
        Action::TapForMana(o) => {
            g.add_flag(*o, ObjFlags::TAPPED);
            let c = g.card(*o);
            let (produces, amount, colorless) =
                (c.produces, c.produces_amount, c.produces_colorless);
            let mut pool = g.players[p.idx()].pool;
            if colorless {
                pool.add_colorless(amount);
            } else if let Some(col) = crate::mana::COLORS.iter().find(|c| produces.has(**c)) {
                pool.add(*col, amount);
            }
            g.set_pool(p, pool);
        }
        Action::DeclareAttackers(atk) => {
            for &o in atk {
                g.add_flag(o, ObjFlags::ATTACKING);
                g.add_flag(o, ObjFlags::ATTACKED_THIS_TURN);
                if !rules::derived_keywords(g, o).has(crate::card::Keywords::VIGILANCE) {
                    g.add_flag(o, ObjFlags::TAPPED);
                }
                rules::queue_trigger(g, o, crate::effect::TriggerKind::Attacks, None);
                // "Whenever equipped creature attacks" lives on the equipment;
                // fire it for everything attached to the attacker.
                let attached: Vec<ObjId> = g
                    .battlefield()
                    .iter()
                    .copied()
                    .filter(|&e| g.objects.attached_to[e.idx()] == o)
                    .collect();
                for e in attached {
                    rules::queue_trigger(g, e, crate::effect::TriggerKind::Attacks, None);
                }
                // Third-party attack watchers ("whenever a Vehicle crewed by
                // ~ attacks"): the payload names the attacker.
                if g.profile.has_custom_behavior {
                    let watchers: Vec<ObjId> = g
                        .battlefield()
                        .iter()
                        .copied()
                        .filter(|&w| {
                            g.behaviors
                                .get(g.card(w).behavior)
                                .is_some_and(|b| b.attacks_watcher(g, w, o))
                        })
                        .collect();
                    for w in watchers {
                        rules::queue_trigger(
                            g,
                            w,
                            crate::effect::TriggerKind::Attacks,
                            Some(o.0),
                        );
                    }
                }
            }
            // "Whenever you attack" fires once per combat, only when at
            // least one creature attacked (CR 508.1).
            if !atk.is_empty() && g.profile.has_custom_behavior {
                let watchers: Vec<ObjId> = g.permanents_of(g.active).collect();
                for w in watchers {
                    rules::queue_trigger(g, w, crate::effect::TriggerKind::YouAttack, None);
                }
            }
            // Declaring attackers is not a priority action; the active player
            // then receives priority in the same step.
            g.set_attackers_declared(true);
            g.set_passes(0);
            g.set_priority(g.active);
        }
        Action::OrderTriggers(order) => {
            // Re-seat in the chosen order, then put them on the stack at once.
            // Ordering used to only re-seat, which left the "needs ordering"
            // predicate still true and the turn machine demanding the same
            // choice forever.
            for &t in order {
                let owner = g.objects.controller[t.idx()];
                g.move_to_zone(t, ZoneKey::new(ZoneKind::PendingTrigger, owner));
            }
            if let Some(&first) = order.first() {
                let owner = g.objects.controller[first.idx()];
                rules::stack_pending_of(g, owner);
            }
        }
        Action::Discard(o) => {
            let owner = g.objects.owner[o.idx()];
            g.move_to_zone(*o, ZoneKey::new(ZoneKind::Graveyard, owner));
        }
        Action::OrderBlockers { attacker, order } => {
            // 1-based: zero means "no order was ever needed".
            for (i, b) in order.iter().enumerate() {
                g.set_combat_order(*b, (i + 1) as u8);
            }
            let _ = attacker;
        }
        Action::DeclareBlockers(pairs) => {
            for (b, a) in pairs {
                g.add_flag(*b, ObjFlags::BLOCKING);
                // `attached_to` doubles as "what this creature is blocking";
                // combat clears it at end of combat.
                g.set_attached_to(*b, *a);
                g.add_flag(*a, ObjFlags::WAS_BLOCKED);
            }
            g.set_blockers_declared(true);
            g.set_passes(0);
            g.set_priority(g.active);
        }
    }

    rules::state_based_actions(g);
}

/// Reverse the most recent [`apply_action`].
#[inline]
pub fn undo_action(g: &mut Game) {
    g.undo_frame();
}


/// How a resolution-time cast is paid ("you may cast it ...").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CastGrant {
    /// "... without paying its mana cost".
    pub free: bool,
    /// "... and mana of any type can be spent to cast it".
    pub any_color: bool,
    /// "If that spell would be put into a graveyard, exile it instead" —
    /// carried by the same FLASHBACK mark real graveyard casts use.
    pub exile_after: bool,
}

/// The one door every cast walks through: pay, move to the stack, stamp
/// mode and X, fire wards and cast watchers. `grant` marks a cast made as
/// part of a resolution (CR 608.2f) — timing rules don't apply and the
/// grant decides the cost.
#[allow(clippy::too_many_arguments)]
pub fn perform_cast(
    g: &mut Game,
    p: PlayerId,
    card: ObjId,
    payment: &Payment,
    targets: &[Target],
    mode: u8,
    x: u8,
    cost_object: Option<ObjId>,
    grant: Option<CastGrant>,
) {
    // A cast off a marked exile grant reconstructs how it is paid from the
    // bits stored with the permission.
    let grant = grant.or_else(|| {
        if g.zone_of(card) == ZoneKind::Exile
            && g.objects.turn_marks[card.idx()] & rules::MARK_PLAYABLE_EXILE != 0
        {
            let bits = g.objects.x_value[card.idx()];
            (bits != 0).then_some(CastGrant {
                free: bits & rules::EXILE_GRANT_FREE != 0,
                any_color: bits & rules::EXILE_GRANT_ANY != 0,
                exile_after: false,
            })
        } else {
            None
        }
    });
    // A card cast out of exile drops any exile-link bookkeeping it carried.
    if g.zone_of(card) == ZoneKind::Exile && g.objects.attached_to[card.idx()].is_some() {
        g.set_attached_to(card, ObjId::NONE);
    }
    // Mana abilities resolve first, putting mana into the pool; the
    // cost is then paid from the pool (CR 601.2g-h). Routing through the
    // pool rather than cancelling taps against the cost directly is what
    // makes leftover mana float for the rest of the step.
    let mut pool = g.players[p.idx()].pool;
    pay_taps(g, payment, &mut pool);
    let registry = g.behaviors.clone();
    // An Adventure cast swaps the object to its spell face for the whole
    // trip up the stack; resolution and countering revert it (CR 715.3).
    let mut mode = mode;
    if mode == ADVENTURE_MODE {
        if let Some(face) = g.card(card).adventure_face {
            g.set_card(card, face);
            g.add_flag(card, ObjFlags::FLASHBACK); // exiles on the way out
        }
        mode = 0;
    }
    let from_graveyard = g.zone_of(card) == ZoneKind::Graveyard;
    let fb = registry
        .get(g.card(card).behavior)
        .and_then(|b| b.flashback_cost(g, card));
    // A graveyard cast without flashback rides a battlefield grant (or a
    // resolution grant): pay its tax and remember any finality rider.
    if from_graveyard && fb.is_none() && grant.is_none() {
        let g2 = grave_cast_grant_for(g, p, card)
            .expect("a graveyard cast with neither flashback nor a grant");
        if g2.extra_life > 0 {
            rules::lose_life(g, p, g2.extra_life);
        }
        if g2.finality {
            let m = g.objects.turn_marks[card.idx()];
            g.set_turn_marks(card, m | rules::MARK_FINALITY_ON_ENTER);
        }
    }
    let mut cost = if let Some(gr) = grant {
        if gr.free {
            crate::mana::ManaCost::FREE
        } else {
            let base = registry
                .get(g.card(card).behavior)
                .and_then(|b| b.mode_cost(g, card, mode))
                .unwrap_or(g.card(card).mana_cost);
            if gr.any_color {
                let mut c = crate::mana::ManaCost::FREE;
                c.generic = base.mana_value();
                c
            } else {
                base
            }
        }
    } else if from_graveyard && fb.is_some() {
        fb.expect("checked")
    } else {
        registry
            .get(g.card(card).behavior)
            .and_then(|b| b.mode_cost(g, card, mode))
            .unwrap_or(g.card(card).mana_cost)
    };
    cost.generic = cost.generic.saturating_add(x);
    // Cost reducers apply to any cast that pays mana (CR 601.2f); a free
    // cast has nothing to reduce.
    let cost = if grant.is_some_and(|gr| gr.free) {
        cost
    } else {
        rules::effective_cast_cost(g, p, card, cost)
    };
    let paid = pool.try_spend(&cost);
    debug_assert!(paid, "cast enumeration produced an unpayable payment");
    g.set_pool(p, pool);

    // Non-mana additional cost (kicker's sacrifice/bounce): paid while
    // casting (CR 601.2h), before anyone can respond.
    if let Some(co) = cost_object {
        if let Some(b) = registry.get(g.card(card).behavior) {
            b.pay_extra_cost(g, card, mode, co);
        }
    }

    {
        let m = g.objects.turn_marks[card.idx()];
        if m & rules::MARK_PLAYABLE_EXILE != 0 {
            g.set_turn_marks(card, m & !rules::MARK_PLAYABLE_EXILE);
        }
    }
    g.move_to_zone(card, ZoneKey::new(ZoneKind::Stack, p));
    if from_graveyard {
        // A flashback cast is a graveyard exit (Fang's watchers).
        rules::on_left_graveyard(g, g.objects.owner[card.idx()]);
    }
    g.set_controller(card, p);
    g.set_stack_targets(card, targets);
    // The chosen mode and X live on the stack object; resolution reads
    // them back and finishing clears them. A flashback or exile-after cast
    // is marked so it leaves the stack to exile (CR 702.34a) and so "if
    // this spell was cast from a graveyard" riders can see it.
    g.set_ability_kind(card, mode);
    g.set_x_value(card, x as u16);
    // Overflow target slot: the columns hold three targets; a spell with
    // no X in its cost carries a fourth object target as id+1 in x_value
    // (Clash of the Eikons' all-three-modes cast). Ward triggers do not see
    // the overflow target — acceptable for FIN, where the fourth target is
    // always a Saga.
    if targets.len() > 3 && x == 0 {
        if let Some(o) = targets[3].object() {
            g.set_x_value(card, o.0 + 1);
        }
    }
    if from_graveyard || grant.is_some_and(|gr| gr.exile_after) {
        g.add_flag(card, ObjFlags::FLASHBACK);
    }
    // A cast of a card you don't own has its own watchers (Vaan).
    if p != g.objects.owner[card.idx()] && g.profile.has_custom_behavior {
        let watchers: Vec<ObjId> = g.permanents_of(p).collect();
        for w in watchers {
            rules::queue_trigger(g, w, crate::effect::TriggerKind::YouCastUnowned, None);
        }
    }
    // Warded opposing targets get their say (CR 702.21a).
    rules::fire_ward_triggers(g, card, p);
    if g.profile.has_custom_behavior
        && g.card(card).supertypes.has(crate::card::SuperTypes::LEGENDARY)
    {
        // "The first legendary creature spell you cast each turn costs
        // {2} less" (Serah) reads this count at enumeration; incremented
        // after effective_cast_cost has already been applied to this cast.
        // (Only creature casts feed Serah's count, but "whenever you cast
        // a legendary spell" watchers see every legendary cast.)
        if g.card(card).types.has(TypeSet::CREATURE) {
            let n = g.players[p.idx()].legendary_casts_this_turn.saturating_add(1);
            g.set_legendary_casts_this_turn(p, n);
        }
        let watchers: Vec<ObjId> = g.permanents_of(p).collect();
        for w in watchers {
            rules::queue_trigger(
                g,
                w,
                crate::effect::TriggerKind::YouCastLegendary,
                Some(card.0),
            );
        }
    }
    if !g.card(card).types.has(TypeSet::CREATURE) {
        rules::on_cast_noncreature(g, p, card);
    } else if g.profile.has_custom_behavior {
        // "Whenever you cast a (your first) creature spell" watchers
        // (Torgal). The payload names the spell.
        let watchers: Vec<ObjId> = g.permanents_of(p).collect();
        for w in watchers {
            rules::queue_trigger(g, w, crate::effect::TriggerKind::YouCastCreature, Some(card.0));
        }
    }
    // Floating "when you next cast" watchers see every cast.
    rules::fire_cast_watchers(g, p, card);
    g.set_passes(0);
    g.set_priority(p);
}

/// Every legal way to cast one specific card right now under a resolution
/// grant (CR 608.2f): one action per mode x payment x target combination.
/// X stays 0 — a cast "without paying its mana cost" fixes X at zero
/// (CR 107.3i), and no granted cast in the pool wants a paid X.
pub fn casts_of_card(g: &Game, o: ObjId, p: PlayerId, grant: CastGrant) -> Vec<Action> {
    let card = g.card(o);
    let registry = &g.behaviors;
    let behavior = registry.get(card.behavior);
    let mut options = mana_options(g, p);
    let ready = restricted_mana_ready(g, p);
    if !ready.is_empty() {
        options =
            restricted_mana_extras(g, &options, &ready, crate::effect::SpendPurpose::Cast(o));
    }
    let pool = g.players[p.idx()].pool;
    let modes = behavior.map_or(0, |b| b.modes(g, o));
    let mode_list: Vec<u8> = if modes == 0 { vec![0] } else { (0..modes).collect() };
    let mut out = Vec::new();
    for mode in mode_list {
        let base = behavior
            .and_then(|b| b.mode_cost(g, o, mode))
            .unwrap_or(card.mana_cost);
        let cost = if grant.free {
            crate::mana::ManaCost::FREE
        } else if grant.any_color {
            let mut c = crate::mana::ManaCost::FREE;
            c.generic = base.mana_value();
            rules::effective_cast_cost(g, p, o, c)
        } else {
            rules::effective_cast_cost(g, p, o, base)
        };
        if !ManaSolver::can_pay(&options, &cost, &pool) {
            continue;
        }
        let payments = if cost == crate::mana::ManaCost::FREE {
            vec![Payment::default()]
        } else {
            ManaSolver::payments(&options, &cost, 4)
        };
        let reqs = if modes == 0 {
            behavior.map_or(Vec::new(), |b| b.targets(g, o))
        } else {
            behavior.map_or(Vec::new(), |b| b.mode_targets(g, o, mode))
        };
        let combos =
            target_combinations(g, &reqs, p, 16, behavior.map(|b| (b, o)));
        for payment in &payments {
            for targets in &combos {
                out.push(Action::CastSpell {
                    card: o,
                    payment: payment.clone(),
                    targets: targets.clone(),
                    mode,
                    x: 0,
                    cost_object: None,
                });
            }
        }
    }
    out
}
