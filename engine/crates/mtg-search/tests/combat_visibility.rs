//! Regression guards for one-ply combat visibility.
//!
//! The handcrafted evaluation shipped twice without the imminent-combat term
//! actually applied (a patch that silently failed to match), and the symptom
//! both times was invisible in unit tests: games completed, win rates printed,
//! and everything was secretly decided by decking races because nobody ever
//! attacked. This test fails loudly instead: greedy facing an empty board must
//! prefer attacking to passing.

use mtg_cards::starter;
use mtg_core::constraint::ConstraintSet;
use mtg_core::ids::*;
use mtg_core::state::Game;
use mtg_search::harness::{Policy, Rng};

#[test]
fn greedy_attacks_into_an_empty_board() {
    use mtg_core::state::ObjFlags;
    let set = starter::matchup_set(starter::GREEN_STOMPY, starter::RED_BEATS);
    let id = |n: &str| set.db.find_by_name(n).unwrap();
    let mut g = Game::new(set.db.clone(), set.behaviors.clone());
    let o = g.create_object(id("Grizzly Bears"), PlayerId::P0,
        ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), false);
    g.clear_flag(o, ObjFlags::SUMMONING_SICK);
    for p in [PlayerId::P0, PlayerId::P1] {
        for _ in 0..5 { g.create_object(id("Forest"), p, ZoneKey::new(ZoneKind::Library, p), false); }
    }
    g.set_step(Step::DeclareAttackers);
    g.set_priority(PlayerId::P0);
    let c = ConstraintSet::new();
    let actions = mtg_core::movegen::legal_actions(&g, &c);
    println!("actions: {actions:?}");
    for a in &actions {
        mtg_core::movegen::apply_action(&mut g, a);
        println!("  {a:?} -> eval {}", mtg_search::evaluate(&g, PlayerId::P0));
        mtg_core::movegen::undo_action(&mut g);
    }
    let mut rng = Rng(1);
    let (a, _) = mtg_search::harness::choose_action(&mut g, &c, Policy::Greedy, PlayerId::P0, &mut rng, None);
    println!("greedy chose: {a:?}");
    assert!(matches!(a, mtg_core::movegen::Action::DeclareAttackers(_)));
}
