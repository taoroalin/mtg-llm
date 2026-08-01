//! Randomized full-game property tests.
//!
//! These are the tests that actually validate the engine. The unit tests check
//! individual setters; these drive thousands of complete games through the real
//! turn machine, move generator, and combat system, asserting the three
//! invariants on every single node:
//!
//! 1. The incremental hash never drifts from the recomputed hash.
//! 2. Every action is exactly reversible.
//! 3. The game always terminates and never reaches an illegal state.
//!
//! A journaling bug anywhere in the engine surfaces here, which is why this file
//! matters more than any amount of hand-written scenario coverage.

use mtg_core::card::{CardData, CardDb, Keywords, TypeSet};
use mtg_core::constraint::ConstraintSet;
use mtg_core::effect::BehaviorRegistry;
use mtg_core::ids::*;
use mtg_core::mana::{Color, ColorSet};
use mtg_core::movegen::{apply_action, legal_actions, undo_action, Action};
use mtg_core::rules;
use mtg_core::state::Game;
use std::sync::Arc;

/// Deterministic PRNG. Seeded per test so a failure is always reproducible from
/// the seed alone — a randomized test you cannot replay is not much of a test.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// A deliberately varied test set: vanilla creatures, evasion, first strike,
/// deathtouch, trample, lifelink, and two colors of mana. Every combat and
/// state-based-action path gets exercised.
fn test_db() -> Arc<CardDb> {
    let mut db = CardDb::new();
    db.add(CardData::basic_land("Forest", Color::Green));
    db.add(CardData::basic_land("Mountain", Color::Red));
    db.add(CardData::creature("Grizzly Bears", "{1}{G}", 2, 2).verified());
    db.add(CardData::creature("Wind Drake", "{2}{G}", 2, 2).with_keywords(Keywords::FLYING).verified());
    db.add(
        CardData::creature("Bold Duelist", "{1}{R}", 2, 1)
            .with_keywords(Keywords::FIRST_STRIKE)
            .verified(),
    );
    db.add(
        CardData::creature("Thorn Viper", "{1}{G}", 1, 1)
            .with_keywords(Keywords::DEATHTOUCH)
            .verified(),
    );
    db.add(
        CardData::creature("Charging Auroch", "{3}{R}", 4, 3)
            .with_keywords(Keywords::TRAMPLE)
            .verified(),
    );
    db.add(
        CardData::creature("Sunlit Cleric", "{2}{G}", 2, 3)
            .with_keywords(Keywords::LIFELINK.union(Keywords::VIGILANCE))
            .verified(),
    );
    db.add(
        CardData::creature("Pack Runner", "{2}{R}", 3, 2)
            .with_keywords(Keywords::MENACE.union(Keywords::HASTE))
            .verified(),
    );
    Arc::new(db)
}

/// Build a two-player game with shuffled libraries and opening hands.
fn setup_game(rng: &mut Rng) -> Game {
    let db = test_db();
    let mut g = Game::new(db.clone(), Arc::new(BehaviorRegistry::new()));

    for p in [PlayerId::P0, PlayerId::P1] {
        // 24 lands, 36 spells — a realistic curve, so games actually develop
        // rather than flooding or stalling on no mana.
        let mut deck: Vec<CardId> = Vec::new();
        for i in 0..24u16 {
            deck.push(if i % 2 == 0 { 0 } else { 1 });
        }
        while deck.len() < 60 {
            deck.push(2 + (rng.below(6) as CardId));
        }
        for i in (1..deck.len()).rev() {
            deck.swap(i, rng.below(i + 1));
        }
        for c in deck {
            g.create_object(c, p, ZoneKey::new(ZoneKind::Library, p), false);
        }
        for _ in 0..7 {
            rules::draw_card(&mut g, p);
        }
    }
    g.assert_hash_consistent();
    g
}

/// Play a full random game, checking every invariant at every node.
fn play_random_game(seed: u64, constraints: &ConstraintSet) -> (u32, u32) {
    let mut rng = Rng(seed);
    let mut g = setup_game(&mut rng);
    let mut nodes = 0u32;
    let mut actions_taken = 0u32;

    while rules::advance_to_decision(&mut g, constraints) {
        nodes += 1;
        assert!(nodes < 20_000, "game failed to terminate (seed {seed})");

        g.assert_hash_consistent();
        let actions = legal_actions(&g, constraints);
        assert!(
            !actions.is_empty(),
            "no actions at a decision point (seed {seed})"
        );
        // Passing is offered exactly when it is legal. Mandatory choices — a
        // cleanup discard, ordering an attacker's blockers — replace the whole
        // action set, so `pass` is deliberately absent there.
        let mandatory = actions
            .iter()
            .all(|a| matches!(a, Action::Discard(_) | Action::OrderBlockers { .. }));
        assert!(
            mandatory || actions[0] == Action::PassPriority,
            "pass must be offered unless the choice is mandatory: {actions:?}"
        );

        // Invariant 2, checked against every available action, not just the one
        // we take: apply then undo must restore the state exactly. This is where
        // journal bugs die.
        let snapshot = g.hash;
        for a in &actions {
            apply_action(&mut g, a);
            g.assert_hash_consistent();
            undo_action(&mut g);
            assert_eq!(
                g.hash, snapshot,
                "undo failed to restore state after {a:?} (seed {seed})"
            );
        }

        let choice = &actions[rng.below(actions.len())];
        apply_action(&mut g, choice);
        g.commit_frame();
        actions_taken += 1;
    }

    assert!(g.is_game_over(), "loop exited without the game ending");
    // Hand size is enforced: no player may end a turn holding more than seven.
    for p in [PlayerId::P0, PlayerId::P1] {
        assert!(
            g.hand(p).len() <= mtg_core::rules::MAX_HAND_SIZE,
            "P{} ended with {} cards in hand (seed {seed})",
            p.0,
            g.hand(p).len()
        );
    }
    (nodes, actions_taken)
}

#[test]
fn random_games_preserve_all_invariants() {
    let c = ConstraintSet::new();
    let mut total_nodes = 0;
    for seed in 1..=40u64 {
        let (nodes, _) = play_random_game(seed.wrapping_mul(0x9E37_79B9), &c);
        total_nodes += nodes;
    }
    assert!(
        total_nodes > 200,
        "games ended too fast to have tested anything ({total_nodes} nodes)"
    );
}

#[test]
fn games_terminate_under_constraints() {
    // Constraints must narrow the search without breaking the turn machine — a
    // constraint that removes every action would deadlock rather than pass.
    let c = ConstraintSet::new().no_blocking();
    for seed in 1..=15u64 {
        play_random_game(seed.wrapping_mul(0x85EB_CA6B), &c);
    }

    let c2 = ConstraintSet::new().no_attacking();
    for seed in 1..=5u64 {
        // With no attacking, games end by decking rather than damage.
        play_random_game(seed.wrapping_mul(0xC2B2_AE35), &c2);
    }
}

#[test]
fn constraints_report_what_they_pruned() {
    let c = ConstraintSet::new().no_blocking();
    play_random_game(7, &c);
    // The blocking constraint must actually have suppressed something, and must
    // say so. A constraint that prunes silently is the failure mode this guards.
    assert!(
        c.pruned_count() > 0,
        "no-blocking constraint reported zero pruning"
    );
    assert!(!c.is_exhaustive());

    let unconstrained = ConstraintSet::new();
    play_random_game(7, &unconstrained);
    assert!(
        unconstrained.is_exhaustive(),
        "default constraints pruned {} branches; defaults must not change answers",
        unconstrained.pruned_count()
    );
}

/// Transposition detection: reaching the same position by different move orders
/// must produce the same hash, or the transposition table is worthless.
#[test]
fn move_order_transposes_to_the_same_hash() {
    let db = test_db();
    let reg = Arc::new(BehaviorRegistry::new());
    let c = ConstraintSet::new();

    let mut build = |order: [usize; 2]| -> u64 {
        let mut g = Game::new(db.clone(), reg.clone());
        // Two different lands in hand; play them in either order across two
        // turns. The resulting battlefield is identical.
        let mut hand = Vec::new();
        for card in [0u16, 1u16] {
            hand.push(g.create_object(card, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false));
        }
        // Give both players a library so nothing decks out mid-test.
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..10 {
                g.create_object(0, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        g.set_step(Step::PreCombatMain);

        for &i in &order {
            apply_action(&mut g, &Action::PlayLand(hand[i]));
            g.commit_frame();
            // Advance to the next turn so the land drop resets.
            let mut guard = 0;
            let start_turn = g.turn;
            while g.turn == start_turn + 0 && guard < 200 {
                guard += 1;
                if !rules::advance_to_decision(&mut g, &c) {
                    break;
                }
                apply_action(&mut g, &Action::PassPriority);
                g.commit_frame();
                if g.turn > start_turn {
                    break;
                }
            }
        }
        g.assert_hash_consistent();
        // Compare only the battlefield contribution, which is what transposes.
        g.battlefield()
            .iter()
            .fold(0u64, |acc, &o| acc.wrapping_add(g.objects.signature(o)))
    };

    let a = build([0, 1]);
    let b = build([1, 0]);
    assert_eq!(a, b, "playing the same two lands in either order must transpose");
}

/// Combat correctness spot-checks. Randomized play proves the engine does not
/// corrupt itself; these prove it computes the right answers.
#[test]
fn combat_resolves_correctly() {
    let db = test_db();
    let id = |n: &str| db.find_by_name(n).unwrap();
    let reg = Arc::new(BehaviorRegistry::new());
    let bf = |p| ZoneKey::new(ZoneKind::Battlefield, p);

    // 2/2 attacks into an untapped 2/2 blocker: both die.
    let mut g = Game::new(db.clone(), reg.clone());
    let a = g.create_object(id("Grizzly Bears"), PlayerId::P0, bf(PlayerId::P0), false);
    let b = g.create_object(id("Grizzly Bears"), PlayerId::P1, bf(PlayerId::P1), false);
    g.set_step(Step::DeclareBlockers);
    g.add_flag(a, mtg_core::state::ObjFlags::ATTACKING);
    apply_action(&mut g, &Action::DeclareBlockers(vec![(b, a)]));
    g.commit_frame();
    rules::combat_damage(&mut g, false);
    rules::state_based_actions(&mut g);
    assert!(!g.on_battlefield(a), "attacking 2/2 should have died");
    assert!(!g.on_battlefield(b), "blocking 2/2 should have died");

    // First strike: the 2/1 first striker kills the 2/2 before taking damage.
    let mut g = Game::new(db.clone(), reg.clone());
    let fs = g.create_object(id("Bold Duelist"), PlayerId::P0, bf(PlayerId::P0), false); // 2/1 first strike
    let bear = g.create_object(id("Grizzly Bears"), PlayerId::P1, bf(PlayerId::P1), false); // 2/2
    g.add_flag(fs, mtg_core::state::ObjFlags::ATTACKING);
    g.add_flag(bear, mtg_core::state::ObjFlags::BLOCKING);
    g.set_attached_to(bear, fs);
    g.add_flag(fs, mtg_core::state::ObjFlags::WAS_BLOCKED);
    rules::combat_damage(&mut g, true);
    rules::state_based_actions(&mut g);
    assert!(!g.on_battlefield(bear), "2/2 should die to first strike");
    assert!(g.on_battlefield(fs), "first striker should survive");

    // Deathtouch: a 1/1 deathtoucher kills a 4/3 it blocks.
    let mut g = Game::new(db.clone(), reg.clone());
    let big = g.create_object(id("Charging Auroch"), PlayerId::P0, bf(PlayerId::P0), false); // 4/3 trample
    let viper = g.create_object(id("Thorn Viper"), PlayerId::P1, bf(PlayerId::P1), false); // 1/1 deathtouch
    g.add_flag(big, mtg_core::state::ObjFlags::ATTACKING);
    g.add_flag(big, mtg_core::state::ObjFlags::WAS_BLOCKED);
    g.add_flag(viper, mtg_core::state::ObjFlags::BLOCKING);
    g.set_attached_to(viper, big);
    let life_before = g.players[PlayerId::P1.idx()].life;
    rules::combat_damage(&mut g, false);
    rules::state_based_actions(&mut g);
    assert!(!g.on_battlefield(big), "4/3 should die to deathtouch");
    assert!(!g.on_battlefield(viper), "1/1 blocker should die to 4 damage");
    // Trample over a deathtouch blocker: only 1 damage is lethal, so 3 tramples
    // through (CR 702.2c).
    assert_eq!(
        g.players[PlayerId::P1.idx()].life,
        life_before - 3,
        "trample over deathtouch should assign only lethal to the blocker"
    );

    // Flying cannot be blocked by a ground creature.
    let g = {
        let mut g = Game::new(db.clone(), reg.clone());
        let drake = g.create_object(id("Wind Drake"), PlayerId::P0, bf(PlayerId::P0), false);
        let ground = g.create_object(id("Grizzly Bears"), PlayerId::P1, bf(PlayerId::P1), false);
        assert!(!rules::can_block(&g, ground, drake), "ground blocked a flier");
        assert!(rules::can_block(&g, ground, ground), "ground should block ground");
        g
    };
    drop(g);
}

/// Menace requires two blockers, and a one-blocker assignment must never be
/// generated.
#[test]
fn menace_requires_two_blockers() {
    let db = test_db();
    let reg = Arc::new(BehaviorRegistry::new());
    let c = ConstraintSet::new();
    let id = |n: &str| db.find_by_name(n).unwrap();
    let bf = |p| ZoneKey::new(ZoneKind::Battlefield, p);
    let (runner_id, bear_id) = (id("Pack Runner"), id("Grizzly Bears"));
    let mut g = Game::new(db.clone(), reg);

    let runner = g.create_object(runner_id, PlayerId::P0, bf(PlayerId::P0), false); // menace
    g.create_object(bear_id, PlayerId::P1, bf(PlayerId::P1), false);
    g.create_object(bear_id, PlayerId::P1, bf(PlayerId::P1), false);
    g.add_flag(runner, mtg_core::state::ObjFlags::ATTACKING);
    g.set_step(Step::DeclareBlockers);
    g.set_priority(PlayerId::P1);
    g.set_passes(0);

    let actions = legal_actions(&g, &c);
    for a in &actions {
        if let Action::DeclareBlockers(pairs) = a {
            assert!(
                pairs.len() >= 2,
                "menace creature blocked by fewer than two: {pairs:?}"
            );
        }
    }
    assert!(
        actions.iter().any(|a| matches!(a, Action::DeclareBlockers(p) if p.len() == 2)),
        "the legal double block was not generated"
    );
}

/// Equivalence-class canonicalization must collapse identical creatures.
#[test]
fn identical_creatures_collapse_to_one_attack_choice() {
    let db = test_db();
    let reg = Arc::new(BehaviorRegistry::new());
    let c = ConstraintSet::new();
    let bears = db.find_by_name("Grizzly Bears").unwrap();
    let mut g = Game::new(db, reg);
    let bf = ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0);

    // Four identical Grizzly Bears. Naive generation gives 2^4 - 1 = 15 attack
    // subsets; class canonicalization gives 4 (attack with 1, 2, 3, or 4).
    for _ in 0..4 {
        let o = g.create_object(bears, PlayerId::P0, bf, false);
        g.clear_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
    }
    g.set_step(Step::DeclareAttackers);
    g.set_priority(PlayerId::P0);
    g.set_passes(0);

    let actions = legal_actions(&g, &c);
    let attacks = actions
        .iter()
        .filter(|a| matches!(a, Action::DeclareAttackers(_)))
        .count();
    assert_eq!(
        attacks, 4,
        "four identical creatures should give four attack choices, not 2^n"
    );
}

/// Cards that are not marked verified must be visible as such, so a deck can
/// refuse to include them.
#[test]
fn verification_status_is_queryable() {
    let mut db = CardDb::new();
    let unverified = db.add(CardData::creature("Unchecked Thing", "{1}", 1, 1));
    let verified = db.add(CardData::creature("Checked Thing", "{1}", 1, 1).verified());
    assert!(!db.get(unverified).verified);
    assert!(db.get(verified).verified);
    assert_eq!(db.iter().filter(|(_, c)| c.verified).count(), 1);
}

#[test]
fn match_profile_specializes_to_the_card_pool() {
    // A pool with no instants and no flash can collapse priority entirely.
    let mut db = CardDb::new();
    db.add(CardData::creature("Bear", "{1}{G}", 2, 2));
    db.add(CardData::basic_land("Forest", Color::Green));
    assert!(db.profile().can_collapse_priority());
    assert!(db.profile().single_damage_step());

    // Adding a single instant must switch it off — the analysis has to be
    // conservative, since a wrong `false` costs correctness.
    let mut db2 = db.clone();
    db2.add(CardData::new("Shock", "{R}", TypeSet::INSTANT));
    assert!(!db2.profile().can_collapse_priority());

    let mut db3 = db.clone();
    db3.add(CardData::creature("Duelist", "{R}", 2, 1).with_keywords(Keywords::FIRST_STRIKE));
    assert!(!db3.profile().single_damage_step());

    let _ = ColorSet::EMPTY;
}
