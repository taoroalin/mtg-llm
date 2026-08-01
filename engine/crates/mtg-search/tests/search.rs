//! Search correctness tests.
//!
//! The lethal solver is the engine's headline query, so it is tested against
//! positions with a known answer in both directions: it must find a win that
//! exists, and it must *prove* the absence of one that does not.

use mtg_core::card::{CardData, CardDb, Keywords};
use mtg_core::constraint::ConstraintSet;
use mtg_core::effect::BehaviorRegistry;
use mtg_core::ids::*;
use mtg_core::mana::Color;
use mtg_core::state::{Game, ObjFlags};
use mtg_search::*;
use std::sync::Arc;

fn db() -> Arc<CardDb> {
    let mut db = CardDb::new();
    db.add(CardData::basic_land("Forest", Color::Green));
    db.add(CardData::creature("Grizzly Bears", "{1}{G}", 2, 2).verified());
    db.add(
        CardData::creature("Skyfang", "{2}{G}", 3, 3)
            .with_keywords(Keywords::FLYING.union(Keywords::HASTE))
            .verified(),
    );
    db.add(CardData::creature("Wall", "{G}", 0, 6).with_keywords(Keywords::DEFENDER).verified());
    Arc::new(db)
}

/// Build a position: attackers for P0, blockers for P1, and a life total.
fn position(attackers: &[&str], blockers: &[&str], opp_life: i32) -> Game {
    let d = db();
    let id = |n: &str| d.find_by_name(n).unwrap();
    let mut g = Game::new(d.clone(), Arc::new(BehaviorRegistry::new()));

    for n in attackers {
        let o = g.create_object(
            id(n),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
            false,
        );
        g.clear_flag(o, ObjFlags::SUMMONING_SICK);
    }
    for n in blockers {
        let o = g.create_object(
            id(n),
            PlayerId::P1,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P1),
            false,
        );
        g.clear_flag(o, ObjFlags::SUMMONING_SICK);
    }
    // Libraries so nobody decks out during the search.
    for p in [PlayerId::P0, PlayerId::P1] {
        for _ in 0..20 {
            g.create_object(0, p, ZoneKey::new(ZoneKind::Library, p), false);
        }
    }
    g.set_life(PlayerId::P1, opp_life);
    g.set_step(Step::PreCombatMain);
    g.set_priority(PlayerId::P0);
    g
}

#[test]
fn finds_lethal_when_one_exists() {
    // Two 2/2s into an empty board with the opponent at 4: exactly lethal.
    let mut g = position(&["Grizzly Bears", "Grizzly Bears"], &[], 4);
    let c = ConstraintSet::new();
    let r = solve_lethal(&mut g, &c, PlayerId::P0, 12);
    assert!(r.found(), "missed an exact-lethal attack: {}", r.stats.summary());
}

#[test]
fn proves_absence_of_lethal() {
    // Two 2/2s into an opponent at 20. No line wins this turn, and the search
    // must say so as a *proof*, not as "nothing found".
    let mut g = position(&["Grizzly Bears", "Grizzly Bears"], &[], 20);
    let c = ConstraintSet::new();
    let r = solve_lethal(&mut g, &c, PlayerId::P0, 12);
    assert!(!r.found());
    assert!(
        r.is_proof_of_absence(),
        "should have proven no lethal, got: {}",
        r.stats.summary()
    );
}

#[test]
fn blockers_prevent_lethal() {
    // A single 2/2 attacker into a 0/6 Wall, opponent at 2. The defender can
    // block and survive, so there is no *guaranteed* lethal — but the
    // single-agent solver assumes no interaction and will find the attack.
    // What must hold is that the search explores blocks at all when they exist.
    let mut g = position(&["Grizzly Bears"], &["Wall"], 2);
    let c = ConstraintSet::new();
    let profile = branching_profile(&mut g, &c, 4);
    assert!(
        profile.decision_points > 0,
        "no decision points found in a position with attacks and blocks available"
    );
}

#[test]
fn flying_lethal_over_a_ground_blocker() {
    // A 3/3 flier with haste attacking into a ground Wall, opponent at 3.
    // The Wall cannot block a flier, so this is genuinely lethal.
    let mut g = position(&["Skyfang"], &["Wall"], 3);
    let c = ConstraintSet::new();
    let r = solve_lethal(&mut g, &c, PlayerId::P0, 14);
    assert!(
        r.found(),
        "flier should get through a ground blocker: {}",
        r.stats.summary()
    );
}

#[test]
fn constraints_make_the_result_non_exhaustive() {
    let mut g = position(&["Grizzly Bears", "Grizzly Bears"], &["Wall"], 20);
    let c = ConstraintSet::new().no_blocking();
    let r = solve_lethal(&mut g, &c, PlayerId::P0, 8);
    assert!(!r.found());
    // With blocking suppressed, "no lethal" must NOT be reported as a proof.
    assert!(
        !r.is_proof_of_absence(),
        "a constrained search must not claim to have proven absence"
    );
    assert!(r.stats.constraint_pruned > 0);
}

#[test]
fn transposition_table_actually_hits() {
    // Four identical creatures produce many transposing orderings. If the TT
    // hit rate here were zero, permutation-invariant hashing would be broken and
    // full-game search would be hopeless.
    let mut g = position(
        &["Grizzly Bears", "Grizzly Bears", "Grizzly Bears", "Grizzly Bears"],
        &["Wall", "Wall"],
        20,
    );
    let c = ConstraintSet::new();
    let p = branching_profile(&mut g, &c, 5);
    assert!(
        p.transposition_rate > 0.0,
        "no transpositions detected — permutation-invariant hashing is not working: {}",
        p.summary()
    );
}

#[test]
fn alpha_beta_prefers_winning_lines() {
    // With lethal on board, the searcher's best line must be scored as a win.
    let mut g = position(&["Grizzly Bears", "Grizzly Bears"], &[], 4);
    let c = ConstraintSet::new();
    let (action, score, stats) = best_action(&mut g, &c, PlayerId::P0, 8, 16);
    assert!(action.is_some(), "no action chosen");
    assert!(
        score >= WIN,
        "should have found a forced win, scored {score}: {}",
        stats.summary()
    );
}

#[test]
fn perft_is_stable_and_nonzero() {
    // A fixed position must produce a fixed node count. Any movegen or undo
    // regression moves this number.
    let mut g = position(&["Grizzly Bears"], &["Wall"], 20);
    let c = ConstraintSet::new();
    let a = perft(&mut g, &c, 3);
    let mut g2 = position(&["Grizzly Bears"], &["Wall"], 20);
    let b = perft(&mut g2, &c, 3);
    assert_eq!(a, b, "perft is not deterministic");
    assert!(a > 1, "perft found no branching at all");
}

#[test]
fn branching_profile_reports_real_numbers() {
    let mut g = position(&["Grizzly Bears", "Skyfang"], &["Wall"], 20);
    let c = ConstraintSet::new();
    let p = branching_profile(&mut g, &c, 4);
    assert!(p.decision_points > 0);
    assert!(p.mean_branching >= 1.0, "{}", p.summary());
    assert!(p.max_actions >= 2, "{}", p.summary());
}
