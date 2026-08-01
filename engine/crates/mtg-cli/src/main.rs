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

        _ => {
            println!("mtg — Magic search engine\n");
            println!("  import <file>   import a card file, report coverage");
            println!("  profile         measure branching and transposition rate");
            println!("  lethal [life]   solve for lethal on a demo position");
            println!("  bench           make/unmake throughput");
        }
    }
}
