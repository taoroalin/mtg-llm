//! Conformance tests for the rules that were previously shortcut.
//!
//! Each test here pins down a rule that the engine used to approximate. They are
//! written so that reverting to the shortcut fails the test — checking the
//! observable consequence, not the implementation.

use mtg_core::card::{CardData, CardDb, Keywords, SuperTypes, TypeSet};
use mtg_core::constraint::ConstraintSet;
use mtg_core::effect::{BehaviorRegistry, CardBehavior, ResolveCtx, TriggerKind};
use mtg_core::ids::*;
use mtg_core::mana::Color;
use mtg_core::movegen::{apply_action, legal_actions, Action};
use mtg_core::rules;
use mtg_core::state::{Game, ObjFlags};
use std::sync::Arc;

/// A creature whose death trigger drains the opponent for 2.
struct DrainOnDeath;
impl CardBehavior for DrainOnDeath {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Dies
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _src: ObjId, ctx: &ResolveCtx) {
        assert_eq!(kind, TriggerKind::Dies);
        g.lose_life(ctx.controller.opponent(), 2);
    }
}

/// A creature with an enters-the-battlefield trigger that gains 3 life.
struct GainOnEtb;
impl CardBehavior for GainOnEtb {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger(&self, g: &mut Game, _k: TriggerKind, _s: ObjId, ctx: &ResolveCtx) {
        g.gain_life(ctx.controller, 3);
    }
}

fn bf(p: PlayerId) -> ZoneKey {
    ZoneKey::new(ZoneKind::Battlefield, p)
}

// ------------------------------------------------------------------ triggers

/// A death trigger must go on the stack, not resolve inline. The observable
/// difference: immediately after the creature dies, the life total has NOT
/// changed yet and there is an ability waiting.
#[test]
fn death_triggers_use_the_stack() {
    let mut db = CardDb::new();
    let mut reg = BehaviorRegistry::new();
    let b = reg.register(Box::new(DrainOnDeath));
    let drainer = db.add(
        CardData::creature("Drainer", "{1}{B}", 1, 1)
            .with_behavior(b)
            .verified(),
    );
    let mut g = Game::new(Arc::new(db), Arc::new(reg));

    let o = g.create_object(drainer, PlayerId::P0, bf(PlayerId::P0), false);
    let before = g.players[PlayerId::P1.idx()].life;

    // Kill it via a state-based action.
    g.add_damage(o, 5);
    rules::state_based_actions(&mut g);
    assert!(!g.on_battlefield(o), "creature should have died");

    assert_eq!(
        g.players[PlayerId::P1.idx()].life,
        before,
        "the trigger must NOT have resolved yet — it belongs on the stack first"
    );
    assert_eq!(
        g.zone(ZoneKind::PendingTrigger, PlayerId::P0).len(),
        1,
        "the death trigger should be waiting to go on the stack"
    );

    // Now let the turn machine put it on the stack and resolve it.
    let c = ConstraintSet::new();
    rules::advance_to_decision(&mut g, &c);
    assert_eq!(
        g.players[PlayerId::P1.idx()].life,
        before - 2,
        "the trigger should have resolved off the stack"
    );
    g.assert_hash_consistent();
}

/// A trigger sitting on the stack must be visible there, which is what makes it
/// respondable.
#[test]
fn triggers_are_visible_on_the_stack_before_resolving() {
    let mut db = CardDb::new();
    let mut reg = BehaviorRegistry::new();
    let b = reg.register(Box::new(DrainOnDeath));
    let drainer = db.add(
        CardData::creature("Drainer", "{1}{B}", 1, 1)
            .with_behavior(b)
            .verified(),
    );
    let mut g = Game::new(Arc::new(db), Arc::new(reg));
    let o = g.create_object(drainer, PlayerId::P0, bf(PlayerId::P0), false);
    g.add_damage(o, 5);
    rules::state_based_actions(&mut g);

    assert!(rules::put_triggers_on_stack(&mut g));
    assert_eq!(g.stack().len(), 1, "trigger should be on the stack");
    let top = g.stack()[0];
    assert!(
        g.has_flag(top, ObjFlags::IS_ABILITY),
        "the stack object must be an ability, not a card"
    );
    assert_eq!(
        g.objects.ability_source[top.idx()],
        o,
        "the ability must remember the permanent that produced it"
    );
    g.assert_hash_consistent();
}

/// ETB triggers go through the same path.
#[test]
fn etb_triggers_use_the_stack() {
    let mut db = CardDb::new();
    let mut reg = BehaviorRegistry::new();
    let b = reg.register(Box::new(GainOnEtb));
    db.add(CardData::basic_land("Forest", Color::Green));
    let etb = db.add(
        CardData::creature("Greeter", "{G}", 1, 1)
            .with_behavior(b)
            .verified(),
    );
    let mut g = Game::new(Arc::new(db), Arc::new(reg));

    // Put it on the stack as a spell and let it resolve onto the battlefield.
    let spell = g.create_object(etb, PlayerId::P0, ZoneKey::new(ZoneKind::Stack, PlayerId::P0), false);
    let before = g.players[PlayerId::P0.idx()].life;
    rules::resolve_top(&mut g);
    assert!(g.on_battlefield(spell));
    assert_eq!(
        g.players[PlayerId::P0.idx()].life,
        before,
        "ETB trigger must not resolve during the spell's own resolution"
    );
    assert!(rules::put_triggers_on_stack(&mut g));
    rules::resolve_top(&mut g);
    assert_eq!(g.players[PlayerId::P0.idx()].life, before + 3);
    g.assert_hash_consistent();
}

/// Undo has to reverse trigger creation too — the trigger object is real state.
#[test]
fn trigger_creation_is_undoable() {
    let mut db = CardDb::new();
    let mut reg = BehaviorRegistry::new();
    let b = reg.register(Box::new(DrainOnDeath));
    let drainer = db.add(
        CardData::creature("Drainer", "{1}{B}", 1, 1)
            .with_behavior(b)
            .verified(),
    );
    let mut g = Game::new(Arc::new(db), Arc::new(reg));
    let o = g.create_object(drainer, PlayerId::P0, bf(PlayerId::P0), false);

    let snapshot = g.hash;
    g.push_frame();
    g.add_damage(o, 5);
    rules::state_based_actions(&mut g);
    rules::put_triggers_on_stack(&mut g);
    assert_eq!(g.stack().len(), 1);
    g.undo_frame();

    assert_eq!(g.hash, snapshot, "undo must reverse the trigger object");
    assert!(g.stack().is_empty());
    assert!(g.on_battlefield(o));
    g.assert_hash_consistent();
}

// -------------------------------------------------------------- first strike

/// The first-strike damage step must be a real step with priority after it, not
/// a second pass folded into the regular damage step.
#[test]
fn first_strike_is_a_separate_step() {
    let mut db = CardDb::new();
    let fs = db.add(
        CardData::creature("Duelist", "{1}{R}", 2, 1)
            .with_keywords(Keywords::FIRST_STRIKE)
            .verified(),
    );
    let bear = db.add(CardData::creature("Bear", "{1}{G}", 2, 2).verified());
    // The defender holds a flash creature and an untapped land, so they have a
    // real option at every priority window. Without that the whole combat runs
    // inside one `advance_to_decision` call and no step is ever observable —
    // which is the point: the rule being tested is that players *receive
    // priority* in the first-strike step.
    let forest = db.add(CardData::basic_land("Forest", Color::Green));
    let flash = db.add(
        CardData::creature("Ambusher", "{G}", 1, 1)
            .with_keywords(Keywords::FLASH)
            .verified(),
    );
    let db = Arc::new(db);
    let mut g = Game::new(db, Arc::new(BehaviorRegistry::new()));

    g.create_object(forest, PlayerId::P1, bf(PlayerId::P1), false);
    g.create_object(flash, PlayerId::P1, ZoneKey::new(ZoneKind::Hand, PlayerId::P1), false);

    let a = g.create_object(fs, PlayerId::P0, bf(PlayerId::P0), false);
    let d = g.create_object(bear, PlayerId::P1, bf(PlayerId::P1), false);
    g.clear_flag(a, ObjFlags::SUMMONING_SICK);
    g.clear_flag(d, ObjFlags::SUMMONING_SICK);
    g.add_flag(a, ObjFlags::ATTACKING);
    g.add_flag(a, ObjFlags::WAS_BLOCKED);
    g.add_flag(d, ObjFlags::BLOCKING);
    g.set_attached_to(d, a);

    assert!(rules::has_first_strikers(&g));

    // Walk from declare blockers; the first-strike step must be entered.
    g.set_step(Step::DeclareBlockers);
    g.set_blockers_declared(true);
    let c = ConstraintSet::new();
    let mut saw_first_strike_priority = false;
    for _ in 0..60 {
        if !rules::advance_to_decision(&mut g, &c) {
            break;
        }
        // Reaching a decision point while in the first-strike step is the
        // observable consequence of it being a real step rather than a second
        // pass folded into regular damage.
        if g.step == Step::FirstStrikeDamage {
            saw_first_strike_priority = true;
        }
        if g.step == Step::EndCombat || g.step == Step::PostCombatMain {
            break;
        }
        apply_action(&mut g, &Action::PassPriority);
        g.commit_frame();
    }
    assert!(
        saw_first_strike_priority,
        "no player ever received priority in the first-strike damage step"
    );
    // The 2/2 died to first strike; the 2/1 survived because the blocker was
    // already gone when regular damage would have been dealt.
    assert!(!g.on_battlefield(d), "blocker should die to first strike");
    assert!(g.on_battlefield(a), "first striker should survive");
}

/// With no first strikers the step is skipped entirely — no wasted node.
#[test]
fn first_strike_step_is_skipped_when_unneeded() {
    let mut db = CardDb::new();
    let bear = db.add(CardData::creature("Bear", "{1}{G}", 2, 2).verified());
    let mut g = Game::new(Arc::new(db), Arc::new(BehaviorRegistry::new()));
    let a = g.create_object(bear, PlayerId::P0, bf(PlayerId::P0), false);
    g.add_flag(a, ObjFlags::ATTACKING);
    assert!(!rules::has_first_strikers(&g));

    g.set_step(Step::DeclareBlockers);
    g.set_blockers_declared(true);
    let c = ConstraintSet::new();
    for _ in 0..40 {
        assert_ne!(
            g.step,
            Step::FirstStrikeDamage,
            "first-strike step should be skipped with no first strikers"
        );
        if g.step == Step::EndCombat {
            break;
        }
        if !rules::advance_to_decision(&mut g, &c) {
            break;
        }
        apply_action(&mut g, &Action::PassPriority);
        g.commit_frame();
    }
}

// -------------------------------------------------------------------- cleanup

#[test]
fn cleanup_discards_to_hand_size() {
    let mut db = CardDb::new();
    let bear = db.add(CardData::creature("Bear", "{1}{G}", 2, 2).verified());
    let mut g = Game::new(Arc::new(db), Arc::new(BehaviorRegistry::new()));

    for _ in 0..10 {
        g.create_object(bear, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
    }
    g.set_step(Step::EndStep);
    let c = ConstraintSet::new();

    for _ in 0..60 {
        if !rules::advance_to_decision(&mut g, &c) {
            break;
        }
        let actions = legal_actions(&g, &c);
        // A required discard must not offer "pass" as an escape.
        if rules::must_discard(&g) {
            assert!(
                actions.iter().all(|a| matches!(a, Action::Discard(_))),
                "a mandatory discard must not offer other actions: {actions:?}"
            );
        }
        apply_action(&mut g, &actions[0]);
        g.commit_frame();
        if g.turn > 1 {
            break;
        }
    }
    assert_eq!(
        g.hand(PlayerId::P0).len(),
        rules::MAX_HAND_SIZE,
        "should have discarded down to the maximum hand size"
    );
    g.assert_hash_consistent();
}

// ---------------------------------------------------------------- legend rule

#[test]
fn legend_rule_keeps_exactly_one() {
    let mut db = CardDb::new();
    let mut legend = CardData::creature("Unique Hero", "{2}{W}", 3, 3).verified();
    legend.supertypes = SuperTypes::LEGENDARY;
    let legend = db.add(legend);
    let plain = db.add(CardData::creature("Plain Guy", "{1}{W}", 2, 2).verified());
    let mut g = Game::new(Arc::new(db), Arc::new(BehaviorRegistry::new()));

    g.create_object(legend, PlayerId::P0, bf(PlayerId::P0), false);
    g.create_object(legend, PlayerId::P0, bf(PlayerId::P0), false);
    g.create_object(plain, PlayerId::P0, bf(PlayerId::P0), false);
    // The opponent may control their own copy of the same legend.
    g.create_object(legend, PlayerId::P1, bf(PlayerId::P1), false);

    rules::state_based_actions(&mut g);

    assert_eq!(
        g.permanents_of(PlayerId::P0)
            .filter(|&o| g.card(o).name == "Unique Hero")
            .count(),
        1,
        "legend rule should leave exactly one copy"
    );
    assert_eq!(
        g.permanents_of(PlayerId::P1)
            .filter(|&o| g.card(o).name == "Unique Hero")
            .count(),
        1,
        "the legend rule is per player, not global"
    );
    assert_eq!(
        g.permanents_of(PlayerId::P0)
            .filter(|&o| g.card(o).name == "Plain Guy")
            .count(),
        1,
        "non-legendary duplicates are unaffected"
    );
    g.assert_hash_consistent();
}

// ------------------------------------------------------- damage assignment

/// With two differing blockers the attacker's controller must be asked for a
/// damage assignment order, and the order must change the outcome.
#[test]
fn blocker_damage_order_is_a_real_choice() {
    let mut db = CardDb::new();
    let big = db.add(CardData::creature("Big", "{3}{G}", 3, 3).verified());
    let small = db.add(CardData::creature("Small", "{G}", 1, 1).verified());
    let tough = db.add(CardData::creature("Tough", "{2}{G}", 1, 3).verified());
    let db = Arc::new(db);
    let mut g = Game::new(db, Arc::new(BehaviorRegistry::new()));

    let a = g.create_object(big, PlayerId::P0, bf(PlayerId::P0), false);
    let b1 = g.create_object(small, PlayerId::P1, bf(PlayerId::P1), false);
    let b2 = g.create_object(tough, PlayerId::P1, bf(PlayerId::P1), false);
    g.add_flag(a, ObjFlags::ATTACKING);
    g.add_flag(a, ObjFlags::WAS_BLOCKED);
    for b in [b1, b2] {
        g.add_flag(b, ObjFlags::BLOCKING);
        g.set_attached_to(b, a);
    }
    g.set_step(Step::DeclareBlockers);
    g.set_blockers_declared(true);
    g.set_priority(PlayerId::P0);

    let needing = rules::attackers_needing_block_order(&g);
    assert_eq!(needing, vec![a], "differing blockers must require an order");

    let c = ConstraintSet::new();
    let actions = legal_actions(&g, &c);
    assert!(
        actions
            .iter()
            .all(|x| matches!(x, Action::OrderBlockers { .. })),
        "ordering is mandatory before anything else: {actions:?}"
    );
    assert_eq!(actions.len(), 2, "two distinct orders for two distinct blockers");
}

/// Identical blockers are interchangeable, so no order is asked for — this is
/// what stops the ordering rule from multiplying the branching factor.
#[test]
fn identical_blockers_need_no_damage_order() {
    let mut db = CardDb::new();
    let big = db.add(CardData::creature("Big", "{3}{G}", 3, 3).verified());
    let small = db.add(CardData::creature("Small", "{G}", 1, 1).verified());
    let db = Arc::new(db);
    let mut g = Game::new(db, Arc::new(BehaviorRegistry::new()));

    let a = g.create_object(big, PlayerId::P0, bf(PlayerId::P0), false);
    g.add_flag(a, ObjFlags::ATTACKING);
    g.add_flag(a, ObjFlags::WAS_BLOCKED);
    for _ in 0..3 {
        let b = g.create_object(small, PlayerId::P1, bf(PlayerId::P1), false);
        g.add_flag(b, ObjFlags::BLOCKING);
        g.set_attached_to(b, a);
    }
    assert!(
        rules::attackers_needing_block_order(&g).is_empty(),
        "interchangeable blockers must not create a decision"
    );
}

// ------------------------------------------------------------------ mana pool

/// Mana goes through the pool, so paying a cheap spell with a big source leaves
/// the remainder floating for the rest of the step (CR 106.4).
#[test]
fn leftover_mana_floats_in_the_pool() {
    let mut db = CardDb::new();
    let mut rock = CardData::new("Big Rock", "", TypeSet::ARTIFACT);
    rock.produces = mtg_core::mana::ColorSet::of(Color::Green);
    rock.produces_amount = 3;
    rock.verified = true;
    let rock = db.add(rock);
    let bear = db.add(CardData::creature("Bear", "{G}", 2, 2).verified());
    let db = Arc::new(db);
    let mut g = Game::new(db, Arc::new(BehaviorRegistry::new()));

    let src = g.create_object(rock, PlayerId::P0, bf(PlayerId::P0), false);
    let card = g.create_object(bear, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
    g.set_step(Step::PreCombatMain);
    g.set_priority(PlayerId::P0);

    apply_action(
        &mut g,
        &Action::CastSpell {
            card,
            payment: mtg_core::mana::Payment {
                taps: vec![(src, Some(Color::Green))],
            },
            targets: vec![],
            mode: 0,
            x: 0,
            cost_object: None,
        },
    );
    g.commit_frame();

    assert_eq!(
        g.players[PlayerId::P0.idx()].pool.colored[Color::Green as usize],
        2,
        "the two unused mana must still be floating"
    );
    g.assert_hash_consistent();
}

/// Damage-assignment orders are per-combat state. This pins the bug where a
/// creature that blocked once kept its order number forever, causing later
/// combats to silently skip the mandatory ordering choice.
#[test]
fn combat_order_is_cleared_at_end_of_combat() {
    let mut db = CardDb::new();
    let big = db.add(CardData::creature("Big", "{3}{G}", 3, 3).verified());
    let small = db.add(CardData::creature("Small", "{G}", 1, 1).verified());
    let tough = db.add(CardData::creature("Tough", "{2}{G}", 1, 3).verified());
    let db = Arc::new(db);
    let mut g = Game::new(db, Arc::new(BehaviorRegistry::new()));

    let a = g.create_object(big, PlayerId::P0, bf(PlayerId::P0), false);
    let b1 = g.create_object(small, PlayerId::P1, bf(PlayerId::P1), false);
    let b2 = g.create_object(tough, PlayerId::P1, bf(PlayerId::P1), false);
    g.add_flag(a, ObjFlags::ATTACKING);
    g.add_flag(a, ObjFlags::WAS_BLOCKED);
    for b in [b1, b2] {
        g.add_flag(b, ObjFlags::BLOCKING);
        g.set_attached_to(b, a);
    }
    // The attacker's controller orders the blockers.
    g.set_combat_order(b1, 1);
    g.set_combat_order(b2, 2);
    rules::end_combat(&mut g);

    assert_eq!(g.objects.combat_order[b1.idx()], 0, "order must not survive combat");
    assert_eq!(g.objects.combat_order[b2.idx()], 0);
    // And a fresh combat with the same creatures must ask for the order again.
    g.add_flag(a, ObjFlags::ATTACKING);
    g.add_flag(a, ObjFlags::WAS_BLOCKED);
    for b in [b1, b2] {
        g.add_flag(b, ObjFlags::BLOCKING);
        g.set_attached_to(b, a);
    }
    assert_eq!(
        rules::attackers_needing_block_order(&g),
        vec![a],
        "a new combat must not inherit last combat's ordering"
    );
    g.assert_hash_consistent();
}

/// A resolved token/ability corpse in exile has no game effect, so a state that
/// once contained a token must hash identically to one that never did, once the
/// token is gone. Without this, every resolved trigger permanently split the
/// transposition space.
#[test]
fn dead_tokens_do_not_split_the_hash() {
    let mut db = CardDb::new();
    let bear = db.add(CardData::creature("Bear", "{1}{G}", 2, 2).verified());
    let db = Arc::new(db);
    let reg: Arc<BehaviorRegistry> = Arc::new(BehaviorRegistry::new());

    let mut with_token = Game::new(db.clone(), reg.clone());
    with_token.create_object(bear, PlayerId::P0, bf(PlayerId::P0), false);
    let baseline = Game::new(db, reg);
    let baseline_extra = {
        let mut g = baseline.clone();
        g.create_object(bear, PlayerId::P0, bf(PlayerId::P0), false);
        g.hash
    };
    assert_eq!(with_token.hash, baseline_extra, "sanity: same construction, same hash");

    // Now: a token that lived and died must leave no trace in the hash —
    // except the creatures-died-this-turn counter, which is real state for
    // the rest of the turn ("for each creature that died this turn") and
    // resets at the next turn's start.
    let t = with_token.create_object(bear, PlayerId::P0, bf(PlayerId::P0), true);
    assert_ne!(with_token.hash, baseline_extra, "live token must affect the hash");
    rules::move_to_graveyard(&mut with_token, t); // tokens route to exile
    assert_ne!(
        with_token.hash, baseline_extra,
        "within the turn, the death itself is visible state"
    );
    // What the turn boundary does: both the global and the per-player
    // death counters reset.
    with_token.set_creatures_died_this_turn(0);
    with_token.set_creatures_lost_this_turn(PlayerId::P0, 0);
    assert_eq!(
        with_token.hash, baseline_extra,
        "once the turn's death counts reset, the dead token leaves no trace"
    );
    with_token.assert_hash_consistent();
}
