//! The rules engine: turn structure, priority, the stack, combat, and
//! state-based actions.
//!
//! The public entry point for search is [`advance_to_decision`], which runs the
//! game forward through everything automatic and stops only when a player faces
//! a real choice. Search nodes exist only at those points; every skipped
//! priority window is a node that never gets allocated.

use crate::card::{Keywords, TypeSet};
use crate::effect::ResolveCtx;
use crate::ids::*;
use crate::state::{Game, ObjFlags};

// ---------------------------------------------------------------- primitives

/// Draw a card. Drawing from an empty library does not lose the game
/// immediately; it sets a flag that state-based actions act on (CR 104.3c).
pub fn draw_card(g: &mut Game, p: PlayerId) {
    // Library is stored bottom-first, so the top card is the tail.
    let Some(&top) = g.library(p).last() else {
        g.set_drew_from_empty(p, true);
        return;
    };
    g.move_to_zone(top, ZoneKey::new(ZoneKind::Hand, p));
}

pub fn mill_card(g: &mut Game, p: PlayerId) {
    let Some(&top) = g.library(p).last() else {
        return;
    };
    g.move_to_zone(top, ZoneKey::new(ZoneKind::Graveyard, p));
}

/// Move a permanent to its owner's graveyard, firing death triggers.
///
/// Tokens cease to exist rather than landing in a graveyard (CR 111.7); we send
/// them to exile, which is unobservable and keeps the object arena stable.
pub fn move_to_graveyard(g: &mut Game, o: ObjId) {
    let owner = g.objects.owner[o.idx()];
    let behavior = g.card(o).behavior;

    if g.has_flag(o, ObjFlags::TOKEN) {
        g.move_to_zone(o, ZoneKey::new(ZoneKind::Exile, owner));
    } else {
        g.move_to_zone(o, ZoneKey::new(ZoneKind::Graveyard, owner));
    }

    // Simplification, recorded deliberately: death triggers resolve immediately
    // rather than using the stack. Correct for the overwhelming majority of
    // triggers; wrong when a death trigger must be responded to. Revisit when
    // the card pool contains triggers worth responding to.
    if let Some(b) = g.behaviors.clone().get(behavior) {
        b.on_dies(g, o);
    }
}

pub fn destroy_permanent(g: &mut Game, o: ObjId) {
    if g.keywords(o).has(Keywords::INDESTRUCTIBLE) {
        return;
    }
    move_to_graveyard(g, o);
}

/// Static P/T bonuses granted to `o` by other permanents (lord effects).
///
/// Scans the battlefield, which is only correct to do lazily because the
/// battlefield is small. If a matchup ever makes this hot, the result is a
/// natural candidate for an epoch-invalidated cache.
pub fn static_pt_bonus(g: &Game, o: ObjId) -> (i16, i16) {
    if !g.profile.has_custom_behavior {
        return (0, 0);
    }
    let (mut dp, mut dt) = (0i16, 0i16);
    for other in g.battlefield() {
        let Some(b) = g.behaviors.get(g.card(*other).behavior) else {
            continue;
        };
        let (p, t) = b.static_pt_bonus(g, *other, o);
        dp += p;
        dt += t;
    }
    (dp, dt)
}

/// Full derived power/toughness including static bonuses from other permanents.
pub fn derived_pt(g: &Game, o: ObjId) -> (i16, i16) {
    let (p, t) = g.pt(o);
    let (dp, dt) = static_pt_bonus(g, o);
    (p + dp, t + dt)
}

/// Full derived keywords including grants from other permanents.
pub fn derived_keywords(g: &Game, o: ObjId) -> Keywords {
    let mut k = g.keywords(o);
    if g.profile.has_custom_behavior {
        for other in g.battlefield() {
            if let Some(b) = g.behaviors.get(g.card(*other).behavior) {
                k = k.union(b.static_keyword_grant(g, *other, o));
            }
        }
    }
    k
}

// ------------------------------------------------------- state-based actions

/// Run state-based actions to a fixed point (CR 704).
///
/// Returns true if anything changed. Repeats until stable because one action can
/// enable another (a creature dying can shrink a lord, killing more creatures).
pub fn state_based_actions(g: &mut Game) -> bool {
    let mut any = false;
    loop {
        let mut changed = false;

        for p in [PlayerId::P0, PlayerId::P1] {
            let ps = &g.players[p.idx()];
            if !ps.lost && (ps.life <= 0 || ps.drew_from_empty || ps.poison >= 10) {
                g.set_lost(p, true);
                changed = true;
            }
        }
        if g.is_game_over() {
            return true;
        }

        // Lethal damage and zero toughness. Collected first, then applied, so
        // the battlefield is not mutated mid-scan.
        let mut dying: Vec<ObjId> = Vec::new();
        for &o in g.battlefield() {
            if !g.card(o).types.has(TypeSet::CREATURE) {
                continue;
            }
            let (_, t) = derived_pt(g, o);
            let dmg = g.objects.damage[o.idx()] as i16;
            let deathtouched = g.has_flag(o, ObjFlags::DEALT_DEATHTOUCH);
            let indestructible = derived_keywords(g, o).has(Keywords::INDESTRUCTIBLE);

            if t <= 0 {
                // Zero toughness is not destruction; indestructible does not
                // save it (CR 704.5a).
                dying.push(o);
            } else if !indestructible && (dmg >= t || (deathtouched && dmg > 0)) {
                dying.push(o);
            }
        }
        for o in dying {
            move_to_graveyard(g, o);
            changed = true;
        }

        // Auras and Equipment attached to something that is gone.
        let orphaned: Vec<ObjId> = g
            .battlefield()
            .iter()
            .copied()
            .filter(|&o| {
                let a = g.objects.attached_to[o.idx()];
                a.is_some() && !g.on_battlefield(a)
            })
            .collect();
        for o in orphaned {
            if g.card(o).types.has(TypeSet::ENCHANTMENT) {
                move_to_graveyard(g, o); // Aura with nothing to enchant.
            } else {
                g.set_attached_to(o, ObjId::NONE); // Equipment simply unattaches.
            }
            changed = true;
        }

        any |= changed;
        if !changed {
            return any;
        }
    }
}

// -------------------------------------------------------------------- combat

/// Whether `blocker` may legally block `attacker` (CR 509.1b).
pub fn can_block(g: &Game, blocker: ObjId, attacker: ObjId) -> bool {
    if g.has_flag(blocker, ObjFlags::TAPPED) {
        return false;
    }
    let ak = derived_keywords(g, attacker);
    let bk = derived_keywords(g, blocker);

    if ak.has(Keywords::FLYING) && !(bk.has(Keywords::FLYING) || bk.has(Keywords::REACH)) {
        return false;
    }
    if ak.has(Keywords::HORSEMANSHIP) && !bk.has(Keywords::HORSEMANSHIP) {
        return false;
    }
    if ak.has(Keywords::FEAR)
        && !(g.card(blocker).types.has(TypeSet::ARTIFACT)
            || g.card(blocker).colors.has(crate::mana::Color::Black))
    {
        return false;
    }
    if ak.has(Keywords::SKULK) {
        let (ap, _) = derived_pt(g, attacker);
        let (bp, _) = derived_pt(g, blocker);
        if bp > ap {
            return false;
        }
    }
    true
}

/// Whether a creature can be declared as an attacker.
pub fn can_attack(g: &Game, o: ObjId) -> bool {
    g.on_battlefield(o)
        && g.card(o).types.has(TypeSet::CREATURE)
        && !g.has_flag(o, ObjFlags::TAPPED)
        && !derived_keywords(g, o).has(Keywords::DEFENDER)
        && (!g.has_flag(o, ObjFlags::SUMMONING_SICK)
            || derived_keywords(g, o).has(Keywords::HASTE))
}

/// Number of blockers an attacker requires, from menace and similar.
pub fn min_blockers(g: &Game, attacker: ObjId) -> usize {
    if derived_keywords(g, attacker).has(Keywords::MENACE) {
        2
    } else {
        1
    }
}

/// Deal combat damage for one strike step.
///
/// `first_strike_step` selects which creatures deal damage: the first pass is
/// for first and double strikers, the second for everyone else plus double
/// strikers again (CR 510.4).
pub fn combat_damage(g: &mut Game, first_strike_step: bool) {
    // Snapshot the assignment before dealing anything: damage is simultaneous,
    // so a creature dying must not remove damage it was going to deal.
    let attackers: Vec<ObjId> = g
        .battlefield()
        .iter()
        .copied()
        .filter(|&o| g.has_flag(o, ObjFlags::ATTACKING))
        .collect();

    struct Hit {
        target: Option<ObjId>,
        player: Option<PlayerId>,
        amount: i16,
        deathtouch: bool,
        /// Controller of the damage source, credited when it has lifelink.
        lifelink_to: Option<PlayerId>,
    }
    let mut hits: Vec<Hit> = Vec::new();

    for &a in &attackers {
        let ak = derived_keywords(g, a);
        let strikes = if first_strike_step {
            ak.has(Keywords::FIRST_STRIKE) || ak.has(Keywords::DOUBLE_STRIKE)
        } else {
            !ak.has(Keywords::FIRST_STRIKE) || ak.has(Keywords::DOUBLE_STRIKE)
        };
        if !strikes {
            continue;
        }

        let (power, _) = derived_pt(g, a);
        if power <= 0 {
            continue;
        }
        let controller = g.controller(a);
        let blockers: Vec<ObjId> = g
            .battlefield()
            .iter()
            .copied()
            .filter(|&b| {
                g.has_flag(b, ObjFlags::BLOCKING) && g.objects.attached_to[b.idx()] == a
            })
            .collect();

        if blockers.is_empty() {
            if g.has_flag(a, ObjFlags::WAS_BLOCKED) {
                // Blocked but all blockers removed: deals no damage unless it
                // has trample (CR 510.1a).
                if !ak.has(Keywords::TRAMPLE) {
                    continue;
                }
            }
            hits.push(Hit {
                target: None,
                player: Some(controller.opponent()),
                amount: power,
                deathtouch: ak.has(Keywords::DEATHTOUCH),
                lifelink_to: ak.has(Keywords::LIFELINK).then_some(controller),
            });
            continue;
        }

        // Damage assignment order. With deathtouch, one point per blocker is
        // lethal (CR 702.2c), which is what makes deathtouch + trample work.
        let mut remaining = power;
        for &b in &blockers {
            if remaining <= 0 {
                break;
            }
            let (_, bt) = derived_pt(g, b);
            let lethal = if ak.has(Keywords::DEATHTOUCH) {
                1
            } else {
                (bt - g.objects.damage[b.idx()] as i16).max(1)
            };
            let assign = if ak.has(Keywords::TRAMPLE) {
                lethal.min(remaining)
            } else {
                remaining
            };
            hits.push(Hit {
                target: Some(b),
                player: None,
                amount: assign,
                deathtouch: ak.has(Keywords::DEATHTOUCH),
                lifelink_to: ak.has(Keywords::LIFELINK).then_some(controller),
            });
            remaining -= assign;
        }
        if remaining > 0 && ak.has(Keywords::TRAMPLE) {
            hits.push(Hit {
                target: None,
                player: Some(controller.opponent()),
                amount: remaining,
                deathtouch: false,
                lifelink_to: ak.has(Keywords::LIFELINK).then_some(controller),
            });
        }
    }

    // Blockers deal damage back to the attacker they are blocking.
    let blockers: Vec<ObjId> = g
        .battlefield()
        .iter()
        .copied()
        .filter(|&o| g.has_flag(o, ObjFlags::BLOCKING))
        .collect();
    for &b in &blockers {
        let bk = derived_keywords(g, b);
        let strikes = if first_strike_step {
            bk.has(Keywords::FIRST_STRIKE) || bk.has(Keywords::DOUBLE_STRIKE)
        } else {
            !bk.has(Keywords::FIRST_STRIKE) || bk.has(Keywords::DOUBLE_STRIKE)
        };
        if !strikes {
            continue;
        }
        let (power, _) = derived_pt(g, b);
        if power <= 0 {
            continue;
        }
        let a = g.objects.attached_to[b.idx()];
        if a.is_some() && g.on_battlefield(a) {
            hits.push(Hit {
                target: Some(a),
                player: None,
                amount: power,
                deathtouch: bk.has(Keywords::DEATHTOUCH),
                lifelink_to: bk.has(Keywords::LIFELINK).then_some(g.controller(b)),
            });
        }
    }

    for h in hits {
        if let Some(t) = h.target {
            if g.on_battlefield(t) {
                g.add_damage(t, h.amount.max(0) as u16);
                if h.deathtouch {
                    g.add_flag(t, ObjFlags::DEALT_DEATHTOUCH);
                }
            }
        }
        if let Some(p) = h.player {
            g.lose_life(p, h.amount as i32);
        }
        // Lifelink gains life for damage actually dealt (CR 702.15a).
        if let Some(p) = h.lifelink_to {
            g.gain_life(p, h.amount.max(0) as i32);
        }
    }
}

/// Clear all combat flags at end of combat (CR 511.3).
pub fn end_combat(g: &mut Game) {
    let objs: Vec<ObjId> = g.battlefield().to_vec();
    for o in objs {
        let was_blocking = g.has_flag(o, ObjFlags::BLOCKING);
        if was_blocking {
            // Blockers record what they blocked in `attached_to`; clear it so it
            // is not mistaken for an aura/equipment attachment afterwards.
            g.set_attached_to(o, ObjId::NONE);
        }
        g.clear_flag(
            o,
            ObjFlags::ATTACKING
                .with(ObjFlags::BLOCKING)
                .with(ObjFlags::WAS_BLOCKED),
        );
    }
}

// --------------------------------------------------------------- the stack

/// Resolve the top object of the stack.
pub fn resolve_top(g: &mut Game) {
    let Some(&top) = g.stack().last() else {
        return;
    };
    let controller = g.controller(top);
    let card = g.card(top);
    let is_permanent = card.types.is_permanent();
    let behavior = card.behavior;

    // Targets were stored on the stack object via `attached_to` for the single
    // target case; multi-target spells carry them in the pending-target table.
    let targets = g.stack_targets(top);
    let ctx = ResolveCtx {
        source: top,
        controller,
        targets,
        x: 0,
    };

    let registry = g.behaviors.clone();
    if is_permanent {
        let owner = g.objects.owner[top.idx()];
        g.move_to_zone(top, ZoneKey::new(ZoneKind::Battlefield, owner));
        g.set_controller(top, controller);
        if g.card(top).types.has(TypeSet::CREATURE) {
            g.add_flag(top, ObjFlags::SUMMONING_SICK);
        }
        let ts = g.next_timestamp();
        g.set_obj_timestamp(top, ts);
        if let Some(b) = registry.get(behavior) {
            b.on_enter_battlefield(g, top);
        }
    } else {
        if let Some(b) = registry.get(behavior) {
            b.resolve(g, &ctx);
        }
        let owner = g.objects.owner[top.idx()];
        g.move_to_zone(top, ZoneKey::new(ZoneKind::Graveyard, owner));
    }

    // Resolving anything resets the pass count: players get priority again.
    g.set_passes(0);
    g.set_priority(g.active);
    state_based_actions(g);
}

// ------------------------------------------------------------ turn structure

/// Perform the automatic parts of entering a step.
fn begin_step(g: &mut Game) {
    match g.step {
        Step::Untap => {
            let ap = g.active;
            let objs: Vec<ObjId> = g.permanents_of(ap).collect();
            for o in objs {
                g.clear_flag(o, ObjFlags::TAPPED);
                g.clear_flag(o, ObjFlags::SUMMONING_SICK);
                g.clear_flag(o, ObjFlags::ATTACKED_THIS_TURN);
            }
            g.set_lands_played(ap, 0);
        }
        Step::Upkeep => {
            let objs: Vec<ObjId> = g.permanents_of(g.active).collect();
            let registry = g.behaviors.clone();
            for o in objs {
                let b = g.card(o).behavior;
                if let Some(b) = registry.get(b) {
                    b.on_upkeep(g, o);
                }
            }
        }
        Step::Draw => {
            // The player who goes first skips their first draw (CR 103.7a).
            if !(g.turn == 1 && g.active == PlayerId::P0) {
                let ap = g.active;
                draw_card(g, ap);
            }
        }
        Step::CombatDamage => {
            if !g.profile.single_damage_step() {
                combat_damage(g, true);
                state_based_actions(g);
            }
            combat_damage(g, false);
            state_based_actions(g);
        }
        Step::EndCombat => end_combat(g),
        Step::Cleanup => {
            // Damage wears off and until-end-of-turn effects end (CR 514.2).
            let objs: Vec<ObjId> = g.battlefield().to_vec();
            for o in objs {
                g.set_damage(o, 0);
                g.clear_flag(o, ObjFlags::DEALT_DEATHTOUCH);
            }
            g.clear_eot_effects();
        }
        _ => {}
    }
    for p in [PlayerId::P0, PlayerId::P1] {
        g.empty_pool(p);
    }
    g.set_passes(0);

    // The defending player declares blockers before anyone receives priority in
    // that step (CR 509.1), so the declare-blockers step starts with the
    // non-active player to act. Every other step starts with the active player
    // (CR 117.3a). Getting this wrong is silent: blocks simply never get
    // generated, and combat looks like it works because attackers still connect.
    let first_to_act = if g.step == Step::DeclareBlockers {
        g.active.opponent()
    } else {
        g.active
    };
    g.set_priority(first_to_act);
}

/// Advance to the next step, or to the next turn after cleanup.
fn advance_step(g: &mut Game) {
    match g.step.next() {
        Some(next) => {
            g.set_step(next);
            begin_step(g);
        }
        None => {
            let next_player = g.active.opponent();
            let turn = g.turn + 1;
            g.set_turn(turn);
            g.set_active(next_player);
            g.set_step(Step::Untap);
            begin_step(g);
        }
    }
}

/// Run the game forward until a player faces a genuine decision.
///
/// This is the search's stepping function. Everything automatic — untapping,
/// drawing, empty priority windows, resolving the stack when both players pass —
/// happens here without creating a search node. Nodes are only spent where a
/// choice actually exists.
///
/// Returns `false` if the game ended.
pub fn advance_to_decision(g: &mut Game, filter: &crate::constraint::ConstraintSet) -> bool {
    let mut guard = 0u32;
    loop {
        guard += 1;
        assert!(
            guard < 100_000,
            "turn machine failed to make progress — a step is not advancing"
        );

        state_based_actions(g);
        if g.is_game_over() {
            return false;
        }

        if g.step.skips_priority() {
            advance_step(g);
            continue;
        }

        // Two consecutive passes resolve the stack, or move to the next step
        // when it is empty (CR 117.4).
        if g.consecutive_passes >= 2 {
            if g.stack().is_empty() {
                advance_step(g);
            } else {
                resolve_top(g);
            }
            continue;
        }

        // If the player with priority has no meaningful choice, pass for them.
        // This is the single largest node reduction in the engine: most priority
        // windows in a real game have exactly one sensible action.
        let actions = crate::movegen::legal_actions(g, filter);
        if actions.len() <= 1 {
            // Only "pass" is available.
            let p = g.priority;
            g.set_passes(g.consecutive_passes + 1);
            g.set_priority(p.opponent());
            continue;
        }
        return true;
    }
}
