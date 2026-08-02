//! Stable text rendering of game state and actions.
//!
//! This is the LLM-facing surface. Two requirements drive it: the output must be
//! **deterministic** (same state renders byte-identically, so a model is not
//! perturbed by incidental ordering) and **compact** (it is re-sent every turn).

use crate::card::TypeSet;
use crate::effect::Target;
use crate::ids::*;
use crate::movegen::Action;
use crate::state::{Game, ObjFlags};

pub fn render_state(g: &Game, viewer: PlayerId) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "turn {} | {} | active: P{} | priority: P{}\n",
        g.turn,
        g.step.name(),
        g.active.0,
        g.priority.0
    ));
    for p in [PlayerId::P0, PlayerId::P1] {
        let ps = &g.players[p.idx()];
        s.push_str(&format!(
            "P{}: {} life, {} cards in hand, {} in library\n",
            p.0,
            ps.life,
            g.hand(p).len(),
            g.library(p).len()
        ));
    }

    for p in [PlayerId::P0, PlayerId::P1] {
        let perms: Vec<String> = g.permanents_of(p).map(|o| render_permanent(g, o)).collect();
        if !perms.is_empty() {
            s.push_str(&format!("P{} battlefield: {}\n", p.0, perms.join(", ")));
        }
    }

    // Only the viewer's own hand is shown; hidden information stays hidden even
    // in the renderer, so a rendered state can be handed to a player directly.
    let hand: Vec<String> = g
        .hand(viewer)
        .iter()
        .map(|&o| g.card(o).name.clone())
        .collect();
    s.push_str(&format!("your hand: {}\n", join_or_none(&hand)));

    if !g.stack().is_empty() {
        let items: Vec<String> = g
            .stack()
            .iter()
            .rev()
            .map(|&o| {
                // An ability on the stack is not the card; conflating them in
                // the rendering misleads whoever (or whatever) reads it.
                if g.has_flag(o, ObjFlags::IS_ABILITY) {
                    format!("{} (triggered ability)", g.card(o).name)
                } else {
                    g.card(o).name.clone()
                }
            })
            .collect();
        s.push_str(&format!("stack (top first): {}\n", items.join(", ")));
    }
    s
}

fn render_permanent(g: &Game, o: ObjId) -> String {
    let c = g.card(o);
    let mut s = c.name.clone();
    if c.types.has(TypeSet::CREATURE) {
        let (p, t) = crate::rules::derived_pt(g, o);
        s.push_str(&format!(" {p}/{t}"));
        let dmg = g.objects.damage[o.idx()];
        if dmg > 0 {
            s.push_str(&format!(" ({dmg} dmg)"));
        }
    }
    if g.has_flag(o, ObjFlags::TAPPED) {
        s.push_str(" [T]");
    }
    if g.has_flag(o, ObjFlags::SUMMONING_SICK) && c.types.has(TypeSet::CREATURE) {
        s.push_str(" [sick]");
    }
    if g.has_flag(o, ObjFlags::ATTACKING) {
        s.push_str(" [attacking]");
    }
    if g.has_flag(o, ObjFlags::BLOCKING) {
        s.push_str(" [blocking]");
    }
    s
}

fn join_or_none(v: &[String]) -> String {
    if v.is_empty() {
        "(empty)".to_string()
    } else {
        v.join(", ")
    }
}

pub fn render_action(g: &Game, a: &Action) -> String {
    match a {
        Action::PassPriority => "pass".to_string(),
        Action::PlayLand(o) => format!("play {}", g.card(*o).name),
        Action::CastSpell { card, targets, .. } => {
            let mut s = format!("cast {}", g.card(*card).name);
            if !targets.is_empty() {
                let ts: Vec<String> = targets.iter().map(|t| render_target(g, *t)).collect();
                s.push_str(&format!(" targeting {}", ts.join(" and ")));
            }
            s
        }
        Action::TapForMana(o) => format!("tap {} for mana", g.card(*o).name),
        Action::DeclareAttackers(v) => {
            let names: Vec<String> = v.iter().map(|&o| g.card(o).name.clone()).collect();
            format!("attack with {}", names.join(", "))
        }
        Action::Discard(o) => format!("discard {}", g.card(*o).name),
        Action::OrderTriggers(order) => {
            let names: Vec<String> = order.iter().map(|&o| g.card(o).name.clone()).collect();
            format!("order triggers: {}", names.join(", "))
        }
        Action::OrderBlockers { attacker, order } => {
            let names: Vec<String> = order.iter().map(|&o| g.card(o).name.clone()).collect();
            format!(
                "order blockers of {}: {}",
                g.card(*attacker).name,
                names.join(", ")
            )
        }
        Action::DeclareBlockers(v) => {
            let pairs: Vec<String> = v
                .iter()
                .map(|(b, a)| format!("{} blocks {}", g.card(*b).name, g.card(*a).name))
                .collect();
            format!("block: {}", pairs.join("; "))
        }
    }
}

pub fn render_target(g: &Game, t: Target) -> String {
    match t {
        Target::Object(o) => g.card(o).name.clone(),
        Target::Player(p) => format!("P{}", p.0),
        Target::None => "(none)".to_string(),
    }
}

/// Numbered action list for a model to choose from.
pub fn render_actions(g: &Game, actions: &[Action]) -> String {
    actions
        .iter()
        .enumerate()
        .map(|(i, a)| format!("{i}. {}", render_action(g, a)))
        .collect::<Vec<_>>()
        .join("\n")
}
