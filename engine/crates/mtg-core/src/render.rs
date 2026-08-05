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
    if g.is_creature(o) {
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
    if g.has_flag(o, ObjFlags::SUMMONING_SICK) && g.is_creature(o) {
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
        Action::ActivateFromHand { card, .. } => {
            format!("cycle {}", g.card(*card).name)
        }
        Action::Crew { vehicle, crew } => {
            let names: Vec<String> = crew.iter().map(|&o| g.card(o).name.clone()).collect();
            format!("crew {} with {}", g.card(*vehicle).name, names.join(", "))
        }
        Action::CastSpell { card, targets, mode, x, cost_object, .. } => {
            let mut s = format!("cast {}", g.card(*card).name);
            if g.behaviors.get(g.card(*card).behavior).map_or(false, |b| b.has_x_cost()) {
                s.push_str(&format!(" with X={x}"));
            }
            if let Some(co) = cost_object {
                s.push_str(&format!(", paying {}", g.card(*co).name));
            }
            // Only modal cards render their mode; for everything else the
            // zero is meaningless and would just be noise.
            let is_modal = g
                .behaviors
                .get(g.card(*card).behavior)
                .map_or(false, |b| b.modes(g, *card) > 0);
            if is_modal {
                let labels = g
                    .behaviors
                    .get(g.card(*card).behavior)
                    .map(|b| b.mode_labels())
                    .unwrap_or(&[]);
                match labels.get(*mode as usize) {
                    Some(l) => s.push_str(&format!(" ({l})")),
                    None => s.push_str(&format!(" (mode {mode})")),
                }
            }
            if !targets.is_empty() {
                let ts: Vec<String> = targets.iter().map(|t| render_target(g, *t)).collect();
                s.push_str(&format!(" targeting {}", ts.join(" and ")));
            }
            s
        }
        Action::TapForMana(o) => format!("tap {} for mana", g.card(*o).name),
        Action::ChooseTriggerTargets { ability, targets } => {
            let ts: Vec<String> = targets.iter().map(|t| render_target(g, *t)).collect();
            format!("target {} with {}", ts.join(" and "), g.card(*ability).name)
        }
        Action::MakeChoice { object, pick } => {
            let what = match pick {
                crate::effect::Pick::Object(o) => g.card(*o).name.clone(),
                crate::effect::Pick::Index(i) => format!("option {i}"),
                crate::effect::Pick::Decline => "decline".to_string(),
            };
            format!("choose {what} for {}", g.card(*object).name)
        }
        Action::ActivateAbility { source, sacrifice, targets, .. } => {
            let mut s = format!("activate {}", g.card(*source).name);
            if let Some(sac) = sacrifice {
                s.push_str(&format!(", sacrificing {}", g.card(*sac).name));
            }
            if !targets.is_empty() {
                let ts: Vec<String> = targets.iter().map(|t| render_target(g, *t)).collect();
                s.push_str(&format!(" targeting {}", ts.join(" and ")));
            }
            s
        }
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

// ------------------------------------------------------------------- JSON

/// Serialize one game state as a JSON frame for the replay viewer.
///
/// Hand-built rather than serde so the core stays dependency-free; the shape is
/// consumed only by the bundled viewer. Both hands are emitted face-up — this
/// is an analysis tool, and hiding information from the person debugging the
/// engine would be theater.
pub fn frame_json(g: &Game, action: Option<&str>, actor: Option<PlayerId>) -> String {
    let mut s = String::with_capacity(2048);
    s.push('{');
    push_kv(&mut s, "turn", &g.turn.to_string());
    s.push(',');
    push_kstr(&mut s, "step", g.step.name());
    s.push(',');
    push_kv(&mut s, "active", &g.active.0.to_string());
    s.push(',');
    push_kv(&mut s, "priority", &g.priority.0.to_string());
    s.push(',');
    match action {
        Some(a) => push_kstr(&mut s, "action", a),
        None => push_kstr(&mut s, "action", "game start"),
    }
    s.push(',');
    push_kv(
        &mut s,
        "actor",
        &actor.map(|p| p.0 as i32).unwrap_or(-1).to_string(),
    );
    s.push(',');

    s.push_str("\"players\":[");
    for p in [PlayerId::P0, PlayerId::P1] {
        if p == PlayerId::P1 {
            s.push(',');
        }
        s.push('{');
        push_kv(&mut s, "life", &g.players[p.idx()].life.to_string());
        s.push(',');
        push_kv(&mut s, "library", &g.library(p).len().to_string());
        s.push(',');
        s.push_str("\"graveyard\":[");
        for (i, &o) in g.zone(ZoneKind::Graveyard, p).iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push('"');
            escape_into(&mut s, &g.card(o).name);
            s.push('"');
        }
        s.push_str("],\"hand\":[");
        for (i, &o) in g.hand(p).iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            card_json(g, o, &mut s);
        }
        s.push_str("],\"battlefield\":[");
        let mut first = true;
        for o in g.permanents_of(p) {
            if !first {
                s.push(',');
            }
            first = false;
            card_json(g, o, &mut s);
        }
        s.push_str("]}");
    }
    s.push_str("],\"stack\":[");
    for (i, &o) in g.stack().iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push('{');
        push_kjson(&mut s, "name", &g.card(o).name);
        s.push(',');
        push_kv(
            &mut s,
            "ability",
            if g.has_flag(o, ObjFlags::IS_ABILITY) { "true" } else { "false" },
        );
        s.push(',');
        push_kv(&mut s, "controller", &g.controller(o).0.to_string());
        s.push('}');
    }
    s.push_str("]}");
    s
}

fn card_json(g: &Game, o: ObjId, s: &mut String) {
    let c = g.card(o);
    s.push('{');
    push_kjson(s, "name", &c.name);
    s.push(',');
    push_kjson(s, "cost", &c.mana_cost.to_string());
    s.push(',');
    let kind = if c.types.has(TypeSet::LAND) {
        "land"
    } else if c.types.has(TypeSet::CREATURE) {
        "creature"
    } else {
        "spell"
    };
    push_kstr(s, "kind", kind);
    s.push(',');
    // Colour identity drives the card frame in the viewer; lands take it from
    // what they produce.
    let mut ci = String::new();
    for col in crate::mana::COLORS {
        if c.colors.has(col) || (c.types.has(TypeSet::LAND) && c.produces.has(col)) {
            ci.push(col.symbol());
        }
    }
    push_kstr(s, "ci", &ci);
    if c.types.has(TypeSet::CREATURE) {
        let (p, t) = crate::rules::derived_pt(g, o);
        s.push(',');
        push_kv(s, "p", &p.to_string());
        s.push(',');
        push_kv(s, "t", &t.to_string());
        let dmg = g.objects.damage[o.idx()];
        if dmg > 0 {
            s.push(',');
            push_kv(s, "dmg", &dmg.to_string());
        }
    }
    for (flag, name) in [
        (ObjFlags::TAPPED, "tapped"),
        (ObjFlags::ATTACKING, "attacking"),
        (ObjFlags::BLOCKING, "blocking"),
        (ObjFlags::SUMMONING_SICK, "sick"),
    ] {
        if g.has_flag(o, flag) {
            s.push(',');
            push_kv(s, name, "true");
        }
    }
    s.push('}');
}

fn push_kv(s: &mut String, k: &str, raw: &str) {
    s.push('"');
    s.push_str(k);
    s.push_str("\":");
    s.push_str(raw);
}

fn push_kstr(s: &mut String, k: &str, v: &str) {
    push_kjson(s, k, v)
}

fn push_kjson(s: &mut String, k: &str, v: &str) {
    s.push('"');
    s.push_str(k);
    s.push_str("\":\"");
    escape_into(s, v);
    s.push('"');
}

fn escape_into(s: &mut String, v: &str) {
    for ch in v.chars() {
        match ch {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            c if (c as u32) < 0x20 => s.push_str(&format!("\\u{:04x}", c as u32)),
            c => s.push(c),
        }
    }
}
