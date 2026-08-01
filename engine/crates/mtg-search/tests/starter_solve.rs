//! Full-game search on the low-choice starter decks.
//!
//! This is the test of the claim that motivated the engine's design: that with a
//! known library order and a card pool that cannot act at instant speed, a
//! complete game of Magic is small enough to solve outright — because the
//! reachable *state graph* is far smaller than the game tree, and the
//! transposition table converts one into the other.

use mtg_cards::starter;
use mtg_core::constraint::ConstraintSet;
use mtg_core::ids::*;
use mtg_core::state::Game;
use mtg_search::*;
use std::sync::Arc;

/// Deterministic shuffle, so every run of the test searches the same game.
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

/// Build a starter-deck game.
///
/// `library` bounds each player's deck size and `life` their starting total;
/// shrinking both is what makes a *complete* game small enough to solve
/// exhaustively while still exercising the whole rules engine.
fn starter_game(seed: u64, library: usize, life: i32, hand: usize) -> Game {
    // Per-matchup card table: the profile can only specialize if the table holds
    // just this pairing's cards.
    let set = starter::matchup_set(starter::GREEN_STOMPY, starter::RED_BEATS);
    let mut rng = Rng(seed);
    let mut g = Game::new(set.db.clone(), set.behaviors.clone());

    for (p, list) in [
        (PlayerId::P0, starter::GREEN_STOMPY),
        (PlayerId::P1, starter::RED_BEATS),
    ] {
        let mut deck = starter::deck(&set.db, list).expect("starter deck must be legal");
        for i in (1..deck.len()).rev() {
            deck.swap(i, rng.below(i + 1));
        }
        deck.truncate(library.min(deck.len()));
        for c in deck {
            g.create_object(c, p, ZoneKey::new(ZoneKind::Library, p), false);
        }
        for _ in 0..hand.min(library) {
            mtg_core::rules::draw_card(&mut g, p);
        }
        g.set_life(p, life);
    }
    g.assert_hash_consistent();
    g
}

#[test]
fn starter_decks_build_and_play() {
    let mut g = starter_game(1, 20, 20, 7);
    let c = ConstraintSet::new();
    assert!(g.profile.can_collapse_priority());

    // Play it out with a trivial policy to prove the matchup runs end to end.
    let mut nodes = 0;
    while mtg_core::rules::advance_to_decision(&mut g, &c) {
        nodes += 1;
        assert!(nodes < 5000, "starter game failed to terminate");
        let actions = mtg_core::movegen::legal_actions(&g, &c);
        mtg_core::movegen::apply_action(&mut g, actions.last().unwrap());
        g.commit_frame();
    }
    assert!(g.is_game_over());
    assert!(nodes > 10, "game ended without meaningful decisions");
}

/// The headline result: a complete game, solved.
///
/// Small libraries and low life keep the state graph inside what a single-
/// threaded search can enumerate, but nothing is faked — the full turn machine,
/// combat, state-based actions, and cleanup all run. A result with zero depth
/// cutoffs and zero constraint pruning is a *proof* of the game's value, not an
/// estimate.
#[test]
fn a_complete_starter_game_is_solvable() {
    let mut g = starter_game(7, 6, 4, 2);
    let c = ConstraintSet::new();

    let (action, score, stats) = best_action(&mut g, &c, PlayerId::P0, 40, 64);

    println!("solve: score={score} {}", stats.summary());
    assert!(action.is_some(), "no action at the root");
    assert!(
        stats.exhaustive(),
        "search was not exhaustive, so this is not a solve: {}",
        stats.summary()
    );
    assert!(
        score >= WIN || score <= LOSS,
        "an exhaustive search of a finite game must return a proven result, got {score}"
    );
}

/// Transpositions are what make the above possible. If this rate were zero, the
/// permutation-invariant hashing would be broken and the solve above would be
/// pure tree search.
#[test]
fn starter_games_transpose_heavily() {
    let mut g = starter_game(3, 10, 20, 4);
    let c = ConstraintSet::new();
    let p = branching_profile(&mut g, &c, 6);

    println!("starter branching: {}", p.summary());
    assert!(p.decision_points > 0);
    assert!(
        p.transposition_rate > 0.05,
        "expected meaningful transposition, got {}",
        p.summary()
    );
    // Low-choice decks should have a genuinely small branching factor; that is
    // the property that makes them "low choice" in the first place.
    assert!(
        p.mean_branching < 12.0,
        "starter decks should be low-branching, got {}",
        p.summary()
    );
}

/// Constraints must move a search from infeasible to feasible without changing
/// the answer where they do not bind.
#[test]
fn constraints_shrink_the_search_space() {
    let c_free = ConstraintSet::new();
    let mut g1 = starter_game(11, 12, 20, 5);
    let free = branching_profile(&mut g1, &c_free, 5);

    let c_tight = ConstraintSet::new().no_blocking();
    let mut g2 = starter_game(11, 12, 20, 5);
    let tight = branching_profile(&mut g2, &c_tight, 5);

    println!("unconstrained: {}", free.summary());
    println!("no blocking:   {}", tight.summary());
    assert!(
        tight.total_actions <= free.total_actions,
        "a constraint must not enlarge the search space"
    );
    assert!(
        c_free.is_exhaustive(),
        "the unconstrained run must report itself exhaustive"
    );
}

/// Perft is deterministic across runs, which is what makes it a regression
/// tripwire for move generation and undo.
#[test]
fn starter_perft_is_deterministic() {
    let c = ConstraintSet::new();
    let a = perft(&mut starter_game(5, 8, 20, 3), &c, 4);
    let b = perft(&mut starter_game(5, 8, 20, 3), &c, 4);
    assert_eq!(a, b, "perft must be reproducible");
    assert!(a > 1, "perft found no branching");
    println!("starter perft(4) = {a}");
}

/// Every full game must still satisfy the engine's core invariants — the rules
/// additions (triggers on the stack, cleanup discard, the extra damage step) all
/// create and destroy state, and any of them could break undo.
#[test]
fn starter_games_preserve_undo_and_hash_invariants() {
    let c = ConstraintSet::new();
    for seed in 1..=6u64 {
        let mut g = starter_game(seed * 0x9E37, 16, 20, 6);
        let mut guard = 0;
        while mtg_core::rules::advance_to_decision(&mut g, &c) {
            guard += 1;
            assert!(guard < 3000, "seed {seed} failed to terminate");
            g.assert_hash_consistent();

            let actions = mtg_core::movegen::legal_actions(&g, &c);
            let snapshot = g.hash;
            for a in &actions {
                mtg_core::movegen::apply_action(&mut g, a);
                g.assert_hash_consistent();
                mtg_core::movegen::undo_action(&mut g);
                assert_eq!(g.hash, snapshot, "undo failed after {a:?} (seed {seed})");
            }
            mtg_core::movegen::apply_action(&mut g, &actions[actions.len() / 2]);
            g.commit_frame();
        }
        assert!(g.is_game_over());
    }
}

/// A cheap sanity check that the search actually prefers winning: given a
/// board it can win from, it should not choose to pass.
#[test]
fn search_prefers_a_winning_line_over_passing() {
    let set = starter::matchup_set(starter::GREEN_STOMPY, starter::RED_BEATS);
    let id = |n: &str| set.db.find_by_name(n).unwrap();
    let mut g = Game::new(set.db.clone(), set.behaviors.clone());

    // Three 2/3 Elvish Warriors against an empty board, opponent at 6: attacking
    // is exactly lethal, passing is not.
    for _ in 0..3 {
        let o = g.create_object(
            id("Elvish Warrior"),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
            false,
        );
        g.clear_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
    }
    for p in [PlayerId::P0, PlayerId::P1] {
        for _ in 0..8 {
            g.create_object(id("Forest"), p, ZoneKey::new(ZoneKind::Library, p), false);
        }
    }
    g.set_life(PlayerId::P1, 6);
    g.set_step(Step::PreCombatMain);
    g.set_priority(PlayerId::P0);

    let c = ConstraintSet::new();
    let r = solve_lethal(&mut g, &c, PlayerId::P0, 20);
    assert!(r.found(), "missed exact lethal: {}", r.stats.summary());

    let (action, score, stats) = best_action(&mut g, &c, PlayerId::P0, 12, 32);
    println!("best_action: {action:?} score={score} {}", stats.summary());
    assert!(score >= WIN, "should see the forced win: {}", stats.summary());
}

/// Move generation must actually produce the options a real board offers.
///
/// The branching numbers above are small because a shallow search only reaches
/// the first turn or two; this pins down that the generator is not simply
/// under-producing, which would make every profile above meaningless.
#[test]
fn move_generation_offers_every_castable_spell() {
    let set = starter::matchup_set(starter::GREEN_STOMPY, starter::RED_BEATS);
    let id = |n: &str| set.db.find_by_name(n).unwrap();
    let mut g = Game::new(set.db.clone(), set.behaviors.clone());

    for _ in 0..4 {
        let l = g.create_object(
            id("Forest"),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
            false,
        );
        g.clear_flag(l, mtg_core::state::ObjFlags::SUMMONING_SICK);
    }
    for n in [
        "Forest",
        "Llanowar Elves",
        "Grizzly Bears",
        "Elvish Warrior",
        "Canopy Spider",
        "Giant Spider",
    ] {
        g.create_object(id(n), PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
    }
    for p in [PlayerId::P0, PlayerId::P1] {
        for _ in 0..10 {
            g.create_object(id("Forest"), p, ZoneKey::new(ZoneKind::Library, p), false);
        }
    }
    g.set_step(Step::PreCombatMain);
    g.set_priority(PlayerId::P0);

    let c = ConstraintSet::new();
    let actions = mtg_core::movegen::legal_actions(&g, &c);
    // pass, the land drop, and all five creatures castable off four Forests.
    assert_eq!(
        actions.len(),
        7,
        "expected pass + land + 5 castable creatures:\n{}",
        mtg_core::render::render_actions(&g, &actions)
    );
}

/// The starter set must remain fully verified; an unverified card would make
/// every result above unsound.
#[test]
fn starter_set_is_fully_verified() {
    let set = starter::set();
    let cov = mtg_cards::SetCoverage::of(&set.db);
    assert_eq!(cov.verified, cov.total, "{}", cov.summary());
    let _ = Arc::strong_count(&set.db);
}
