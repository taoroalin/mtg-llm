//! Command-line driver for the engine.
//!
//! Subcommands:
//! - `import <file>` — import a card file and report coverage
//! - `profile`       — measure branching and transposition rate on a demo position
//! - `lethal [life]` — run the lethal solver on a demo position
//! - `bench`         — make/unmake throughput

use mtg_core::card::{CardData, CardDb, Keywords};
use mtg_core::constraint::ConstraintSet;
use mtg_core::effect::BehaviorRegistry;
use mtg_core::ids::*;
use mtg_core::mana::Color;
use mtg_core::movegen::{apply_action, legal_actions, undo_action};
use mtg_core::state::{Game, ObjFlags};
use std::sync::Arc;

fn demo_db() -> Arc<CardDb> {
    let mut db = CardDb::new();
    db.add(CardData::basic_land("Forest", Color::Green));
    db.add(CardData::basic_land("Mountain", Color::Red));
    db.add(CardData::creature("Grizzly Bears", "{1}{G}", 2, 2).verified());
    db.add(
        CardData::creature("Skyfang", "{2}{G}", 3, 3)
            .with_keywords(Keywords::FLYING.union(Keywords::HASTE))
            .verified(),
    );
    db.add(
        CardData::creature("Wall of Roots", "{G}", 0, 5)
            .with_keywords(Keywords::DEFENDER)
            .verified(),
    );
    Arc::new(db)
}

fn demo_position(opp_life: i32) -> Game {
    let db = demo_db();
    let id = |n: &str| db.find_by_name(n).unwrap();
    let mut g = Game::new(db.clone(), Arc::new(BehaviorRegistry::new()));

    for n in ["Grizzly Bears", "Grizzly Bears", "Skyfang"] {
        let o = g.create_object(
            id(n),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
            false,
        );
        g.clear_flag(o, ObjFlags::SUMMONING_SICK);
    }
    g.create_object(
        id("Wall of Roots"),
        PlayerId::P1,
        ZoneKey::new(ZoneKind::Battlefield, PlayerId::P1),
        false,
    );
    for p in [PlayerId::P0, PlayerId::P1] {
        for _ in 0..30 {
            g.create_object(id("Forest"), p, ZoneKey::new(ZoneKind::Library, p), false);
        }
    }
    g.set_life(PlayerId::P1, opp_life);
    g.set_step(Step::PreCombatMain);
    g.set_priority(PlayerId::P0);
    g
}

/// Build a game between two named decks.
///
/// Deck names starting with `fin-` come from the FINAL FANTASY set and require
/// `data/fin.cards` on disk. The two decks must come from the same set: a
/// starter card and a FIN card live in different card tables, and a game holds
/// exactly one.
fn matchup(
    deck_a: &str,
    deck_b: &str,
    seed: u64,
    library: usize,
    life: i32,
    hand: usize,
    a_first: bool,
) -> Game {
    let fin_a = deck_a.starts_with("fin-");
    let fin_b = deck_b.starts_with("fin-");
    assert!(
        fin_a == fin_b,
        "cannot mix a starter deck with a FIN deck in one game ({deck_a} vs {deck_b})"
    );
    if fin_a {
        return fin_matchup(deck_a, deck_b, seed, library, life, hand, a_first);
    }
    let list_a = mtg_cards::starter::deck_by_name(deck_a)
        .unwrap_or_else(|| panic!("unknown deck: {deck_a}"));
    let list_b = mtg_cards::starter::deck_by_name(deck_b)
        .unwrap_or_else(|| panic!("unknown deck: {deck_b}"));
    // Per-matchup card table, so the profile specializes to this pairing.
    let set = mtg_cards::starter::matchup_set(list_a, list_b);
    let mut g = Game::new(set.db.clone(), set.behaviors.clone());
    let mut s = seed | 1;
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    for (p, list) in [(PlayerId::P0, list_a), (PlayerId::P1, list_b)] {
        let mut deck = mtg_cards::starter::deck(&set.db, list).expect("deck is legal");
        for i in (1..deck.len()).rev() {
            let j = (next() % (i as u64 + 1)) as usize;
            deck.swap(i, j);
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
    if !a_first {
        g.set_active(PlayerId::P1);
        g.set_priority(PlayerId::P1);
    }
    g
}

fn fin_matchup(
    deck_a: &str,
    deck_b: &str,
    seed: u64,
    library: usize,
    life: i32,
    hand: usize,
    a_first: bool,
) -> Game {
    let set = mtg_cards::fin::load_from_disk().unwrap_or_else(|| {
        panic!(
            "FIN decks need data/fin.cards — run:\n  \
             python3 scripts/scryfall_to_cards.py data/fin_scryfall.json > data/fin.cards"
        )
    });
    let list_a = mtg_cards::fin::deck_by_name(deck_a)
        .unwrap_or_else(|| panic!("unknown FIN deck: {deck_a}"));
    let list_b = mtg_cards::fin::deck_by_name(deck_b)
        .unwrap_or_else(|| panic!("unknown FIN deck: {deck_b}"));
    let mut g = Game::new(set.db.clone(), set.behaviors.clone());
    let mut s = seed | 1;
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    for (p, list) in [(PlayerId::P0, list_a), (PlayerId::P1, list_b)] {
        let mut deck = mtg_cards::starter::deck(&set.db, list).expect("deck is legal");
        for i in (1..deck.len()).rev() {
            let j = (next() % (i as u64 + 1)) as usize;
            deck.swap(i, j);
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
    if !a_first {
        g.set_active(PlayerId::P1);
        g.set_priority(PlayerId::P1);
    }
    g
}

fn starter_game(library: usize, life: i32, hand: usize) -> Game {
    matchup("green-stompy", "red-beats", 0x9E37_79B9, library, life, hand, true)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");

    match cmd {
        "import" => {
            let Some(path) = args.get(1) else {
                eprintln!("usage: mtg import <cards-file>");
                std::process::exit(2);
            };
            let text = match std::fs::read_to_string(path) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("cannot read {path}: {e}");
                    std::process::exit(1);
                }
            };
            let mut db = CardDb::new();
            let report = mtg_cards::import::import(&text, &mut db);
            println!("{}", report.summary());
            println!("{}", mtg_cards::SetCoverage::of(&db).summary());
            if !report.errors.is_empty() {
                println!("\nerrors:");
                for e in report.errors.iter().take(20) {
                    println!("  {e}");
                }
            }
            if !report.needs_behavior.is_empty() {
                println!(
                    "\n{} cards need hand-written behaviors, first 20:",
                    report.needs_behavior.len()
                );
                for n in report.needs_behavior.iter().take(20) {
                    println!("  {n}");
                }
            }
        }

        "profile" => {
            let c = ConstraintSet::new();
            for depth in 2..=5 {
                let mut g = demo_position(20);
                let p = mtg_search::branching_profile(&mut g, &c, depth);
                println!("depth {depth}: {}", p.summary());
            }
        }

        "lethal" => {
            let life: i32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(7);
            let mut g = demo_position(life);
            let c = ConstraintSet::new();
            print!("{}", mtg_core::render::render_state(&g, PlayerId::P0));
            let r = mtg_search::solve_lethal(&mut g, &c, PlayerId::P0, 16);
            println!("{}", r.describe(&g));
        }

        "solve" => {
            // A complete starter-deck game, small enough to search exhaustively.
            let lib: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(6);
            let life: i32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(4);
            let mut g = starter_game(lib, life, 2);
            let c = ConstraintSet::new();
            println!("{}", mtg_core::render::render_state(&g, PlayerId::P0));
            let (action, score, stats) =
                mtg_search::best_action(&mut g, &c, PlayerId::P0, 40, 64);
            let verdict = if score >= mtg_search::WIN {
                "P0 wins with perfect play"
            } else if score <= mtg_search::LOSS {
                "P0 loses against perfect play"
            } else {
                "not resolved within the search"
            };
            println!(
                "{verdict}\nbest: {}\n{}",
                action
                    .as_ref()
                    .map(|a| mtg_core::render::render_action(&g, a))
                    .unwrap_or_else(|| "(none)".into()),
                stats.summary()
            );
        }

        "fin" => {
            // FINAL FANTASY set status: coverage, deck legality, and a smoke
            // match so "it works" is a demonstrated claim.
            let Some(set) = mtg_cards::fin::load_from_disk() else {
                eprintln!(
                    "data/fin.cards not found. Fetch and convert the set:\n  \
                     python3 scripts/scryfall_to_cards.py data/fin_scryfall.json > data/fin.cards"
                );
                std::process::exit(1);
            };
            println!("{} ({})", set.name, set.code);
            println!("{}", mtg_cards::SetCoverage::of(&set.db).summary());
            for (name, list) in mtg_cards::fin::ALL_DECKS {
                let n: usize = list.iter().map(|(_, c)| c).sum();
                match mtg_cards::starter::deck(&set.db, list) {
                    Ok(_) => println!("  deck {name}: {n} cards, all verified"),
                    Err(e) => println!("  deck {name}: ILLEGAL — {e}"),
                }
            }

            let mut c = ConstraintSet::new();
            c.max_block_assignments = 64;
            c.max_attack_assignments = 64;
            let r = mtg_search::harness::play_match(
                |seed, a_first| matchup("fin-heroes", "fin-dominion", seed, 60, 20, 7, a_first),
                &c,
                mtg_search::Policy::Search { depth: 3, tt_mb: 16 },
                mtg_search::Policy::Search { depth: 3, tt_mb: 16 },
                20,
                0xF17A_57A5,
                4000,
            );
            println!("\nfin-heroes vs fin-dominion, search(d3) both sides:");
            println!("  {}", r.summary("fin-heroes", "fin-dominion"));
        }

        "starter" => {
            let set = mtg_cards::starter::set();
            println!("{} ({})", set.name, set.code);
            println!("{}", mtg_cards::SetCoverage::of(&set.db).summary());
            for (label, list) in mtg_cards::starter::ALL_DECKS {
                let n: usize = list.iter().map(|(_, c)| c).sum();
                let instants = mtg_cards::starter::deck(&set.db, list)
                    .map(|d| {
                        d.iter()
                            .filter(|&&id| {
                                set.db.get(id).types.has(mtg_core::card::TypeSet::INSTANT)
                            })
                            .count()
                    })
                    .unwrap_or(0);
                println!(
                    "  {label:<14} {n} cards, {instants} instants{}",
                    if instants == 0 { " (low choice)" } else { "" }
                );
            }
        }

        "frontier" => {
            // How deep can we search before proof gives way to guessing?
            let a = args.get(1).cloned().unwrap_or_else(|| "green-stompy".into());
            let b = args.get(2).cloned().unwrap_or_else(|| "red-beats".into());
            let max_depth: u8 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(12);
            let budget: u64 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(3_000_000);
            let c = ConstraintSet::new();
            println!("frontier scan: {a} vs {b} (full 60-card decks, 20 life)\n");
            let rows = mtg_search::frontier_scan(
                || matchup(&a, &b, 42, 60, 20, 7, true),
                &c,
                PlayerId::P0,
                max_depth,
                budget,
            );
            print!("{}", mtg_search::render_frontier(&rows));
        }

        "winrate" => {
            let a = args.get(1).cloned().unwrap_or_else(|| "green-stompy".into());
            let b = args.get(2).cloned().unwrap_or_else(|| "red-beats".into());
            let games: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(200);
            let depth: u8 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(0);
            let c = ConstraintSet::new();
            let policy = if depth == 0 {
                mtg_search::Policy::Greedy
            } else {
                mtg_search::Policy::Search { depth, tt_mb: 16 }
            };
            println!("{a} vs {b}, {games} games, policy {}", policy.name());
            let r = mtg_search::play_match(
                |seed, a_first| matchup(&a, &b, seed, 60, 20, 7, a_first),
                &c,
                policy,
                policy,
                games,
                0xC0FFEE,
                4000,
            );
            println!("{}", r.summary(&a, &b));
        }

        "undo-bench" => {
            // Undo journal versus whole-state cloning, on the same position.
            let mut g = starter_game(60, 20, 7);
            let c = ConstraintSet::new();
            mtg_core::rules::advance_to_decision(&mut g, &c);
            let actions = legal_actions(&g, &c);
            let iters = 500_000u64;

            let start = std::time::Instant::now();
            for i in 0..iters {
                let a = &actions[(i as usize) % actions.len()];
                apply_action(&mut g, a);
                undo_action(&mut g);
            }
            let undo_time = start.elapsed();

            let start = std::time::Instant::now();
            for i in 0..iters {
                let a = &actions[(i as usize) % actions.len()];
                let mut copy = g.clone();
                apply_action(&mut copy, a);
                std::hint::black_box(&copy);
            }
            let clone_time = start.elapsed();

            // How much work does one undo actually do?
            let before = g.trail.len();
            apply_action(&mut g, &actions[actions.len() - 1]);
            let entries = g.trail.len() - before;
            undo_action(&mut g);

            println!("objects in arena: {}", g.objects.len());
            println!(
                "undo journal : {iters} apply+undo in {undo_time:?} ({:.2}M/s)",
                iters as f64 / undo_time.as_secs_f64() / 1e6
            );
            println!(
                "state clone  : {iters} clone+apply in {clone_time:?} ({:.2}M/s)",
                iters as f64 / clone_time.as_secs_f64() / 1e6
            );
            println!(
                "clone is {:.1}x slower",
                clone_time.as_secs_f64() / undo_time.as_secs_f64()
            );
            println!("journal entries for one action: {entries}");
        }

        "exact" => {
            // Brute force with no evaluation function at all.
            let lib: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(8);
            let life: i32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(6);
            let budget: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(5_000_000);
            let c = ConstraintSet::new();
            let mut g = matchup("green-stompy", "red-beats", 42, lib, life, 2, true);
            println!("{}", mtg_core::render::render_state(&g, PlayerId::P0));
            let (outcome, stats) =
                mtg_search::exact::solve_exact(&mut g, &c, PlayerId::P0, budget);
            println!("outcome for P0: {}", outcome.name());
            println!("{}", stats.summary());
            if !outcome.is_proven() {
                println!(
                    "NOTE: unresolved. With no heuristic there is no fallback estimate — \
                     the search either proves a result or reports that it could not."
                );
            }
        }

        "exact-scan" => {
            // Where does heuristic-free brute force stop working?
            let budget: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(2_000_000);
            let c = ConstraintSet::new();
            println!("lib life |  outcome | nodes      | terminal   | states     | time");
            println!("---------+----------+------------+------------+------------+------");
            for (lib, life) in [
                (4, 2), (4, 4), (6, 4), (6, 6), (8, 6), (8, 10), (10, 10), (12, 12), (16, 20),
            ] {
                let mut g = matchup("green-stompy", "red-beats", 42, lib, life, 2, true);
                let (outcome, stats) =
                    mtg_search::exact::solve_exact(&mut g, &c, PlayerId::P0, budget);
                println!(
                    "{lib:3} {life:4} | {:8} | {:10} | {:10} | {:10} | {:4}ms",
                    outcome.name(),
                    stats.nodes,
                    stats.terminal,
                    stats.distinct_states,
                    stats.elapsed_ms
                );
            }
        }

        "train" => {
            let games: u32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(8000);
            let epochs: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(80);
            // Capped combat enumeration. One-ply greedy applies and evaluates
            // every generated action, so uncapped block assignments (up to
            // 4096 per decision) make each rollout ~10x slower for no gain in
            // label quality — the labels need consistent play, not exhaustive
            // enumeration. Both sides of every rollout and validation game use
            // the same caps, so the comparison stays fair.
            let mut c = ConstraintSet::new();
            c.max_block_assignments = 64;
            c.max_attack_assignments = 64;

            let threads = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1);
            println!("generating diverse rollouts from {games} games on {threads} threads...");
            println!("  (random prefix 0..=50, all three matchups, both orientations,");
            println!("   life scrambling, then deterministic greedy for the label)");
            // Diversity across every axis the position space has: which decks
            // are playing, who is on the play, how deep into the game the
            // sample is, and (half the time) scrambled life totals. The
            // confound feature and life counterfactuals are what make the
            // orientation and matchup mixing safe — mixing them without those
            // was what drained the life weights to zero.
            let pairings = [
                ("green-stompy", "red-beats"),
                ("green-stompy", "red-burn"),
                ("red-beats", "red-burn"),
            ];
            let samples = mtg_search::learn::generate_diverse_samples_parallel(
                |seed| {
                    let (a, b) = pairings[(seed / 2 % 3) as usize];
                    matchup(a, b, seed, 60, 20, 7, seed % 2 == 0)
                },
                &c,
                games,
                50,
                0xBEEF,
                3000,
                threads,
            );
            let balance = mtg_search::learn::label_balance(&samples);
            println!(
                "{} samples from {} games, {:.1}% labelled win",
                samples.len(),
                mtg_search::learn::game_count(&samples),
                balance * 100.0
            );
            if samples.len() < 100 {
                println!("too few samples to fit anything meaningful");
                return;
            }
            if !(0.02..=0.98).contains(&balance) {
                println!(
                    "WARNING: labels are almost entirely one class; any fit on this \
                     predicts the constant and learns nothing."
                );
            }

            let (train, test) = mtg_search::learn::split(&samples, 0.8);
            println!(
                "split by game: {} train from {} games, {} test from {} games",
                train.len(),
                mtg_search::learn::game_count(&train),
                test.len(),
                mtg_search::learn::game_count(&test)
            );
            let model = mtg_search::learn::train_logistic(&train, epochs, 0.02, 5e-3, 1234);
            let tr = mtg_search::learn::evaluate_model(&model, &train);
            let te = mtg_search::learn::evaluate_model(&model, &test);
            println!("train: {}", tr.summary());
            println!("test : {}", te.summary());
            if mtg_search::learn::beats_baseline(&te) {
                println!(
                    "-> beats the majority-class baseline by {:.1} points on held-out games",
                    (te.accuracy - te.baseline) * 100.0
                );
            } else {
                println!(
                    "-> does NOT beat the majority-class baseline: this model has not \
                     learned anything useful, whatever its raw accuracy says"
                );
            }
            println!("\nlearned weights (largest magnitude first):");
            print!("{}", model.dump_weights());

            std::fs::create_dir_all("data").ok();
            match std::fs::write("data/model.txt", model.save_string()) {
                Ok(()) => println!("\nmodel saved to data/model.txt"),
                Err(e) => println!("\nWARNING: could not save model: {e}"),
            }

            // The real test: make it play. As a leaf evaluator inside equal-
            // depth search on both sides — the model is trained on settled
            // decision-point positions, and search depth is what resolves the
            // transient states (stack, mid-combat) before the model is asked.
            // At one ply the very same weights lost every game.
            println!("\nvalidation: search(d3)+model vs search(d3)+handcrafted, both orientations");
            let mp = mtg_search::Policy::ModelSearch { depth: 3, tt_mb: 16 };
            let hp = mtg_search::Policy::Search { depth: 3, tt_mb: 16 };
            let m1 = mtg_search::harness::play_match_with(
                |seed, first| matchup("green-stompy", "red-beats", seed, 60, 20, 7, first),
                &c,
                mp,
                hp,
                40,
                0xACE1,
                4000,
                Some(&model),
            );
            println!("  model as green: {}", m1.summary("model", "handcrafted"));
            let m2 = mtg_search::harness::play_match_with(
                |seed, first| matchup("green-stompy", "red-beats", seed, 60, 20, 7, first),
                &c,
                hp,
                mp,
                40,
                0xACE2,
                4000,
                Some(&model),
            );
            println!("  model as red  : {}", m2.summary("handcrafted", "model"));
            let model_wins = m1.wins_a + m2.wins_b;
            let decided = m1.wins_a + m1.wins_b + m2.wins_a + m2.wins_b;
            if decided > 0 {
                println!(
                    "  combined: model wins {}/{} decided games ({:.1}%)",
                    model_wins,
                    decided,
                    model_wins as f64 * 100.0 / decided as f64
                );
            }
        }

        "watch" => {
            // Play one game and produce a self-contained MTGA-style replay
            // viewer as a single HTML file.
            let a = args.get(1).cloned().unwrap_or_else(|| "green-stompy".into());
            let b = args.get(2).cloned().unwrap_or_else(|| "red-beats".into());
            let seed: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(42);
            let out = args.get(4).cloned().unwrap_or_else(|| "game.html".into());

            let mut c = ConstraintSet::new();
            c.max_block_assignments = 64;
            c.max_attack_assignments = 64;

            // P0 plays with the trained model if one is on disk; both sides get
            // equal search depth so the replay shows evaluator differences, not
            // lookahead differences.
            let model = std::fs::read_to_string("data/model.txt")
                .ok()
                .and_then(|t| match mtg_search::learn::LinearModel::load_from_str(&t) {
                    Ok(m) => Some(m),
                    Err(e) => {
                        eprintln!("ignoring data/model.txt: {e}");
                        None
                    }
                });
            let (pa, pa_name): (mtg_search::Policy, &str) = if model.is_some() {
                (mtg_search::Policy::ModelSearch { depth: 3, tt_mb: 16 }, "search(d3)+trained model")
            } else {
                (mtg_search::Policy::Search { depth: 3, tt_mb: 16 }, "search(d3)+handcrafted")
            };
            let pb = mtg_search::Policy::Search { depth: 3, tt_mb: 16 };
            println!("{a} [{pa_name}] vs {b} [search(d3)+handcrafted], seed {seed}");

            let mut g = matchup(&a, &b, seed, 60, 20, 7, true);
            let mut frames = vec![mtg_core::render::frame_json(&g, None, None)];
            let mut rng = mtg_search::harness::Rng(seed | 1);
            let mut decisions = 0;
            while mtg_core::rules::advance_to_decision(&mut g, &c) {
                decisions += 1;
                if decisions > 2000 {
                    println!("game hit the decision cap; truncating replay");
                    break;
                }
                let me = g.priority;
                let policy = if me == PlayerId::P0 { pa } else { pb };
                let (action, _) = mtg_search::harness::choose_action(
                    &mut g, &c, policy, me, &mut rng, model.as_ref(),
                );
                let text = format!("P{}: {}", me.0, mtg_core::render::render_action(&g, &action));
                mtg_core::movegen::apply_action(&mut g, &action);
                g.commit_frame();
                frames.push(mtg_core::render::frame_json(&g, Some(&text), Some(me)));
            }

            let result = match g.winner() {
                Some(p) => format!("P{} ({}) wins on turn {}", p.0, if p == PlayerId::P0 { &a } else { &b }, g.turn),
                None => "no result".into(),
            };
            println!("{result} — {} decisions, {} frames", decisions, frames.len());

            let data = format!(
                "{{\"meta\":{{\"decks\":[\"{a}\",\"{b}\"],\"policies\":[\"{pa_name}\",\"search(d3)+handcrafted\"],\"result\":\"{result}\"}},\"frames\":[{}]}}",
                frames.join(",")
            );
            let html = include_str!("../assets/viewer.html").replace("/*__GAME_DATA__*/", &data);
            match std::fs::write(&out, html) {
                Ok(()) => println!("replay written to {out} — open it in a browser"),
                Err(e) => eprintln!("cannot write {out}: {e}"),
            }
        }

        "perf" => {
            // Instrumented profile of the simulation workload: where does the
            // time actually go during greedy rollouts (the training data path)
            // and search. Hand-rolled because the container has no `perf`.
            use std::hint::black_box;
            use std::time::{Duration, Instant};

            let mut c = ConstraintSet::new();
            c.max_block_assignments = 64;
            c.max_attack_assignments = 64;
            let games: u32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(120);
            let pairings = [
                ("green-stompy", "red-beats"),
                ("green-stompy", "red-burn"),
                ("red-beats", "red-burn"),
            ];

            let (mut t_adv, mut t_apply, mut t_undo, mut t_eval) =
                (Duration::ZERO, Duration::ZERO, Duration::ZERO, Duration::ZERO);
            let (mut decisions, mut total_actions, mut applies, mut journal_ops) =
                (0u64, 0u64, 0u64, 0u64);
            let mut sampled: Vec<Game> = Vec::new();
            let wall = Instant::now();

            for i in 0..games {
                let (a, b) = pairings[(i % 3) as usize];
                let mut g = matchup(a, b, 0xACE0 + i as u64, 60, 20, 7, i % 2 == 0);
                let mut steps = 0u32;
                loop {
                    steps += 1;
                    if steps > 4000 {
                        break;
                    }
                    let t0 = Instant::now();
                    let actions = mtg_core::rules::advance_to_decision_actions(&mut g, &c);
                    t_adv += t0.elapsed();
                    let Some(actions) = actions else { break };
                    decisions += 1;
                    total_actions += actions.len() as u64;
                    if sampled.len() < 240 && decisions % 11 == 0 {
                        sampled.push(g.clone());
                    }
                    let me = g.priority;
                    let mut best = (actions[0].clone(), i32::MIN);
                    for a in &actions {
                        let t = Instant::now();
                        mtg_core::movegen::apply_action(&mut g, a);
                        t_apply += t.elapsed();
                        journal_ops += g.trail.len() as u64;
                        applies += 1;
                        let t = Instant::now();
                        let v = mtg_search::evaluate(&g, me);
                        t_eval += t.elapsed();
                        let t = Instant::now();
                        mtg_core::movegen::undo_action(&mut g);
                        t_undo += t.elapsed();
                        if v > best.1 {
                            best = (a.clone(), v);
                        }
                    }
                    mtg_core::movegen::apply_action(&mut g, &best.0);
                    g.commit_frame();
                }
            }
            let wall = wall.elapsed();
            let pct = |d: Duration| d.as_secs_f64() * 100.0 / wall.as_secs_f64();
            let per = |d: Duration, n: u64| if n == 0 { 0.0 } else { d.as_nanos() as f64 / n as f64 };
            println!("== macro: {games} greedy games, {:.2}s wall ==", wall.as_secs_f64());
            println!("decisions {decisions}  actions/decision {:.2}  applies {applies}  journal-ops/apply {:.1}",
                total_actions as f64 / decisions.max(1) as f64,
                journal_ops as f64 / applies.max(1) as f64);
            println!("{:<28}{:>9}{:>13}", "phase", "% wall", "ns/call");
            println!("{:<28}{:>8.1}%{:>13.0}", "advance_to_decision", pct(t_adv), per(t_adv, decisions));
            println!("{:<28}{:>8.1}%{:>13.0}", "apply_action", pct(t_apply), per(t_apply, applies));
            println!("{:<28}{:>8.1}%{:>13.0}", "evaluate (handcrafted)", pct(t_eval), per(t_eval, applies));
            println!("{:<28}{:>8.1}%{:>13.0}", "undo_action", pct(t_undo), per(t_undo, applies));
            let acc = t_adv + t_apply + t_eval + t_undo;
            println!("{:<28}{:>8.1}%   (choose/commit/build)", "unaccounted", pct(wall - acc.min(wall)));

            // Micro-benches over sampled, settled decision states.
            println!("\n== micro: {} sampled decision states ==", sampled.len());
            let bench = |name: &str, reps: u32, mut f: Box<dyn FnMut() + '_>| {
                let t = Instant::now();
                for _ in 0..reps {
                    f();
                }
                let e = t.elapsed();
                println!(
                    "{:<28}{:>10.0} ns/state",
                    name,
                    e.as_nanos() as f64 / (reps as u64 * sampled.len().max(1) as u64) as f64
                );
            };
            let ss: Vec<Game> = sampled.clone();
            bench("legal_actions", 40, Box::new(|| {
                for g in &ss {
                    black_box(mtg_core::movegen::legal_actions(g, &c));
                }
            }));
            let mut ss2 = sampled.clone();
            bench("state_based_actions", 40, Box::new(|| {
                for g in &mut ss2 {
                    black_box(mtg_core::rules::state_based_actions(g));
                }
            }));
            bench("evaluate (handcrafted)", 200, Box::new(|| {
                for g in &ss {
                    black_box(mtg_search::evaluate(g, PlayerId::P0));
                }
            }));
            bench("learn::extract (35 feat)", 200, Box::new(|| {
                for g in &ss {
                    black_box(mtg_search::learn::extract(g, PlayerId::P0));
                }
            }));
            bench("mana_options+can_pay hand", 40, Box::new(|| {
                for g in &ss {
                    let opts = mtg_core::movegen::mana_options(g, g.priority);
                    let pool = g.players[g.priority.idx()].pool;
                    for &o in g.hand(g.priority) {
                        black_box(mtg_core::mana::ManaSolver::can_pay(
                            &opts, &g.card(o).mana_cost, &pool));
                    }
                }
            }));
            let mut ss3 = sampled.clone();
            bench("apply+undo first action", 40, Box::new(|| {
                for g in &mut ss3 {
                    let acts = mtg_core::movegen::legal_actions(g, &c);
                    mtg_core::movegen::apply_action(g, &acts[0]);
                    mtg_core::movegen::undo_action(g);
                }
            }));

            // Search throughput on the same states.
            let t = Instant::now();
            let mut nodes = 0u64;
            for g in sampled.iter_mut().take(12) {
                let (_, _, st) = mtg_search::best_action(g, &c, g.priority, 3, 16);
                nodes += st.nodes;
            }
            let e = t.elapsed();
            println!("\n== search: best_action d3 on 12 states ==");
            println!("{nodes} nodes in {:.2}s = {:.0}k nodes/s", e.as_secs_f64(),
                nodes as f64 / e.as_secs_f64() / 1000.0);
        }

        "bench" => {
            let mut g = demo_position(20);
            let c = ConstraintSet::new();
            mtg_core::rules::advance_to_decision(&mut g, &c);
            let actions = legal_actions(&g, &c);
            let iters = 2_000_000u64;
            let start = std::time::Instant::now();
            for i in 0..iters {
                let a = &actions[(i as usize) % actions.len()];
                apply_action(&mut g, a);
                undo_action(&mut g);
            }
            let el = start.elapsed();
            println!(
                "{iters} make/unmake cycles in {el:?} ({:.2}M/s)",
                iters as f64 / el.as_secs_f64() / 1e6
            );
            g.assert_hash_consistent();
        }

        // Sampling profile of the real workload, emitted as a flamegraph.
        //
        // `perf` (the subcommand above) answers "how much time is in the four
        // phases I thought to instrument". This answers "where is the time",
        // including in the functions nobody thought to wrap in an `Instant`.
        // The two are complementary and they cross-check each other.
        //
        // The container has no `perf(1)`, so the sampling happens in-process:
        // pprof installs a SIGPROF handler and walks the stack on each tick.
        #[cfg(feature = "profiling")]
        "flame" => {
            let workload = args.get(1).cloned().unwrap_or_else(|| "all".into());
            let scale: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(60);
            let out = args.get(3).cloned().unwrap_or_else(|| "flame.svg".into());
            // `best_action_eval` builds a transposition table per call, so the
            // table size is a per-decision cost, not a one-off. Exposed as a
            // knob because that is the cheapest way to see how much it costs.
            let tt_mb: usize = std::env::var("MTG_TT_MB")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(16);

            let mut c = ConstraintSet::new();
            c.max_block_assignments = 64;
            c.max_attack_assignments = 64;
            let model = std::fs::read_to_string("data/model.txt")
                .ok()
                .and_then(|t| mtg_search::learn::LinearModel::load_from_str(&t).ok());

            // 999Hz rather than a round 1000: a sampling rate that shares a
            // factor with a periodic workload aliases onto the same phase of
            // the loop every time and reports a distorted profile.
            let guard = pprof::ProfilerGuardBuilder::default()
                .frequency(999)
                // libc is deliberately NOT blocklisted. The usual advice is to
                // exclude it, but the allocator is 22% of the rollout profile —
                // hiding those frames does not remove the cost, it just
                // reattributes it to whichever engine function called malloc.
                .blocklist(&["vdso"])
                .build()
                .expect("cannot start the profiler");

            let pairings = [
                ("green-stompy", "red-beats"),
                ("green-stompy", "red-burn"),
                ("red-beats", "red-burn"),
            ];
            let start = std::time::Instant::now();
            let mut games = 0u32;
            let mut nodes = 0u64;

            if workload == "rollout" || workload == "all" {
                // The training-data path: greedy self-play, evaluator-bound.
                for i in 0..scale {
                    let (a, b) = pairings[(i % 3) as usize];
                    let mut g = matchup(a, b, 0xF1A0 + i as u64, 60, 20, 7, i % 2 == 0);
                    let mut rng = mtg_search::harness::Rng(0xF1A0 + i as u64 | 1);
                    if let Ok((_, n)) = mtg_search::harness::play_game(
                        &mut g,
                        &c,
                        mtg_search::Policy::Greedy,
                        mtg_search::Policy::Greedy,
                        &mut rng,
                        4000,
                        model.as_ref(),
                    ) {
                        nodes += n;
                    }
                    games += 1;
                }
            }

            if workload == "search" || workload == "all" {
                // The move-selection path: alpha-beta, movegen- and TT-bound.
                // A tenth of the rollout count because each game costs ~50x.
                for i in 0..(scale / 10).max(2) {
                    let (a, b) = pairings[(i % 3) as usize];
                    let mut g = matchup(a, b, 0xB1A0 + i as u64, 60, 20, 7, i % 2 == 0);
                    let mut rng = mtg_search::harness::Rng(0xB1A0 + i as u64 | 1);
                    if let Ok((_, n)) = mtg_search::harness::play_game(
                        &mut g,
                        &c,
                        mtg_search::Policy::Search { depth: 3, tt_mb },
                        mtg_search::Policy::Search { depth: 3, tt_mb },
                        &mut rng,
                        4000,
                        model.as_ref(),
                    ) {
                        nodes += n;
                    }
                    games += 1;
                }
            }

            let elapsed = start.elapsed();
            let report = guard.report().build().expect("cannot build the report");
            drop(guard);

            println!(
                "workload {workload} (tt {tt_mb}MB): {games} games, {nodes} nodes, {:.2}s = {:.0}k nodes/s",
                elapsed.as_secs_f64(),
                nodes as f64 / elapsed.as_secs_f64() / 1000.0
            );

            match std::fs::File::create(&out) {
                Ok(file) => {
                    report.flamegraph(file).expect("cannot write the flamegraph");
                    println!("flamegraph written to {out}");
                }
                Err(e) => eprintln!("cannot write {out}: {e}"),
            }

            // Folded stacks alongside the SVG: it is the format every other
            // flamegraph tool reads, and it is greppable when the SVG is not
            // (in CI, in a diff, from a machine with no browser).
            let folded_path = format!("{out}.folded");
            let mut folded: Vec<(String, isize)> = report
                .data
                .iter()
                .map(|(frames, count)| {
                    let mut stack: Vec<String> = frames
                        .frames
                        .iter()
                        .rev()
                        .flat_map(|level| level.iter().map(|s| s.to_string()))
                        .collect();
                    stack.dedup();
                    (stack.join(";"), *count as isize)
                })
                .collect();
            folded.sort_by(|a, b| b.1.cmp(&a.1));
            let text: String = folded
                .iter()
                .map(|(stack, count)| format!("{stack} {count}\n"))
                .collect();
            if let Err(e) = std::fs::write(&folded_path, text) {
                eprintln!("cannot write {folded_path}: {e}");
            } else {
                let total: isize = folded.iter().map(|(_, n)| n).sum();
                println!("{total} samples, {} distinct stacks -> {folded_path}", folded.len());
            }
        }

        _ => {
            println!("mtg — Magic search engine\n");
            println!("  import <file>   import a card file, report coverage");
            println!("  profile         measure branching and transposition rate");
            println!("  lethal [life]   solve for lethal on a demo position");
            println!("  solve [lib] [life]  exhaustively solve a starter-deck game");
            println!("  starter         show the starter decks and coverage");
            println!("  fin             FINAL FANTASY set coverage + a smoke match");
            println!("                  (fin-heroes / fin-dominion work in watch & winrate too)");
            println!("  frontier [a] [b]     depth-by-depth solve coverage");
            println!("  winrate [a] [b] [n] [depth]  match win rate with CI");
            println!("  exact [lib] [life] [budget]  heuristic-free exhaustive solve");
            println!("  exact-scan [budget]  where brute force stops working");
            println!("  train [games] [epochs]  fit a linear evaluator on self-play");
            println!("  watch [a] [b] [seed] [out]  play a game, emit an HTML replay viewer");
            println!("  perf [games]    instrumented profile of the sim workload");
            println!("  flame [rollout|search|all] [scale] [out]  sampling profile -> flamegraph SVG");
            println!("                  (needs --features profiling --profile profiling)");
            println!("  undo-bench      undo journal vs state cloning");
            println!("  bench           make/unmake throughput");
        }
    }
}
