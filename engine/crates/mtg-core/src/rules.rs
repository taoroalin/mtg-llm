//! The rules engine: turn structure, priority, the stack, combat, and
//! state-based actions.
//!
//! The public entry point for search is [`advance_to_decision`], which runs the
//! game forward through everything automatic and stops only when a player faces
//! a real choice. Search nodes exist only at those points; every skipped
//! priority window is a node that never gets allocated.
//!
//! # Known gaps
//!
//! Kept here, in one place, rather than scattered as inline apologies. Each is a
//! genuine incompleteness, not an approximation pretending to be a rule:
//!
//! - **The layer system** (CR 613). Characteristics are derived as base plus
//!   counters plus until-end-of-turn plus static bonuses, in that fixed order.
//!   That is correct for everything the current card pool can express, but it is
//!   not the real seven-layer pipeline: there are no timestamps ordering
//!   competing effects and no dependency resolution. General type-changing,
//!   ability-removing, base-P/T-setting, and copy effects would need it.
//! - **Replacement effects** (CR 614) exist only as named funnels — life gain,
//!   +1/+1 counters, mill, death-to-exile, stun on untap, rigged coin flips —
//!   each intercepting exactly one event at its single mutation site. There is
//!   no general replacement pipeline, no ordering choice when several would
//!   apply (CR 616), and events without a funnel cannot be replaced.
//! - **Auras** (CR 303.4). Attachments exist (Equipment, with the orphan SBA
//!   below), but nothing implements "enchant", targeting on cast as an Aura, or
//!   entering attached.
//! - **Control-change effects are until-end-of-turn only.** `gain_control`
//!   reverts to the *owner* at cleanup, which is exact while no permanent
//!   control-change effect exists in the pool — layer 2 is empty once the
//!   until-EOT effects end (CR 613.7).
//! - **Mulligans** (CR 103.4). Games start from a dealt opening hand.
//! - **The legend rule's choice** (CR 704.5j). When a player's duplicate legends
//!   are interchangeable the rule is exact, since no choice exists. When they
//!   genuinely differ — different counters, different auras — one is kept rather
//!   than the controller being offered the decision.
//! - **X is enumerated, not unbounded** (CR 107.3): movegen offers X up to
//!   `MAX_X` (12), a search cap rather than a rules limit.
//! - **Determinism where the rules randomize.** Shuffles, coin flips, and
//!   "random order" all derive from the state hash (no RNG in the state, so
//!   make/unmake stays exact). Within one game the outcome is a pure function
//!   of the position — a searcher that reaches the same state always sees the
//!   same flip, where real Magic would re-roll.

use crate::card::{Keywords, TypeSet};
use crate::effect::{ResolveCtx, TriggerKind};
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
    let n = g.players[p.idx()].cards_drawn_this_turn.saturating_add(1);
    g.set_cards_drawn_this_turn(p, n);
    // "Whenever you draw your third card each turn" (Astrologian's
    // Planisphere) — fired exactly at the third, not on later draws.
    if n == 3 && g.profile.has_custom_behavior {
        let watchers: Vec<ObjId> = g.permanents_of(p).collect();
        for w in watchers {
            queue_trigger(g, w, TriggerKind::ThirdDraw, None);
        }
    }
}

/// Untap a permanent, honoring stun counters: a permanent with one that would
/// become untapped removes a counter instead (CR 122.1c, 703.4m). Every untap
/// in the engine — turn-based or effect-driven — goes through here.
pub fn untap(g: &mut Game, o: ObjId) {
    if !g.has_flag(o, ObjFlags::TAPPED) {
        return; // Not "becoming untapped": stun counters stay.
    }
    let stun = g.objects.stun_counters[o.idx()];
    if stun > 0 {
        g.set_stun_counters(o, stun - 1);
    } else {
        g.clear_flag(o, ObjFlags::TAPPED);
    }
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

    // "If this creature would die this turn, exile it instead" (Suplex and
    // family): a replacement, so it never dies — no dies triggers, no death
    // watchers. The marker rides `eot_keywords`, which cleanup clears, giving
    // exactly the "this turn" duration.
    if g.on_battlefield(o) && g.keywords(o).has(Keywords::EXILES_WHEN_DYING) {
        g.move_to_zone(o, ZoneKey::new(ZoneKind::Exile, owner));
        return;
    }

    // Hades' graveyard redirect (checked again inside `move_to_zone` for
    // every other door): the object is exiled instead, so it never dies —
    // no death count, no dies triggers, no watchers. Checked before the
    // other death replacements; with at most one such effect per game the
    // CR 616.1 ordering choice never actually arises.
    if g.profile.has_custom_behavior && g.graveyard_redirected(owner) {
        g.move_to_zone(o, ZoneKey::new(ZoneKind::Exile, owner));
        return;
    }

    // Battlefield statics that replace deaths outright ("instead exile it
    // and you gain 2 life", CR 614.6). A replaced death is not a death: no
    // dies triggers, no death watchers.
    if g.on_battlefield(o) && g.profile.has_custom_behavior {
        let watchers: Vec<ObjId> = g.battlefield().to_vec();
        for w in watchers {
            if w == o {
                continue;
            }
            if let Some(b) = g.behaviors.clone().get(g.card(w).behavior) {
                if b.replace_death(g, w, o) {
                    return;
                }
            }
        }
    }

    // An actual death (not a replaced one): count it for the turn,
    // globally and per controlling player (Hunt the Mark's "died under an
    // opponent's control").
    if g.on_battlefield(o) && g.is_creature(o) {
        let n = g.creatures_died_this_turn;
        g.set_creatures_died_this_turn(n.saturating_add(1));
        let c = g.controller(o);
        let lost = g.players[c.idx()].creatures_lost_this_turn.saturating_add(1);
        g.set_creatures_lost_this_turn(c, lost);
    }

    // Last-known information (CR 608.2h): the zone change strips counters,
    // so the dies trigger carries the count it died with in `x` (Aerith's
    // "where X is the number of +1/+1 counters on ~"). Death watchers get a
    // wider snapshot stamped onto their trigger objects below.
    let last_counters = g.objects.plus_counters[o.idx()].max(0) as u16;
    let last_power = derived_pt(g, o).0.clamp(0, 255) as u8;
    let last_subtype_override = g.objects.subtype_override[o.idx()];
    // The face it died as: leaving the battlefield reverts a transformed
    // DFC to its front face, but "When Galian Beast dies" needs to know.
    let died_as = g.objects.card[o.idx()];

    if g.has_flag(o, ObjFlags::TOKEN) {
        g.move_to_zone(o, ZoneKey::new(ZoneKind::Exile, owner));
    } else {
        g.move_to_zone(o, ZoneKey::new(ZoneKind::Graveyard, owner));
    }

    let _ = behavior;
    for t in queue_trigger(g, o, TriggerKind::Dies, Some(last_counters)) {
        // eot_toughness doubles as scratch on trigger objects: the card id
        // of the face this object died as.
        g.set_eot_toughness(t, died_as as i16);
    }

    // Death watchers, everywhere. The dead object itself is offered the
    // trigger too ("when this or another creature you control dies").
    // Each watcher's trigger object carries the dead object's last-known
    // power (combat_order) and subtype override (eot_toughness) — Jenova's
    // "whenever a Mutant you control dies ... draw cards equal to its
    // power" reads both after the strip has erased them from the corpse.
    if g.profile.has_custom_behavior {
        let mut watchers: Vec<ObjId> = g.battlefield().to_vec();
        watchers.push(o);
        for w in watchers {
            for t in queue_trigger(g, w, TriggerKind::SomethingDied, Some(o.0)) {
                g.set_combat_order(t, last_power);
                g.set_eot_toughness(t, last_subtype_override as i16);
            }
        }
        // Floating "when <watched> dies" watchers (Galuf's Final Act):
        // consumed into a Reflexive pending trigger carrying the dead
        // creature's last-known power. Emblems (Sephiroth's Super Nova)
        // fire on every creature death and never expire.
        let was_creature_death = g.card(o).types.has(crate::card::TypeSet::CREATURE);
        for p in [PlayerId::P0, PlayerId::P1] {
            let fired: Vec<ObjId> = g
                .zone(ZoneKind::Command, p)
                .iter()
                .copied()
                .filter(|&w| {
                    let k = g.objects.ability_kind[w.idx()];
                    (k == DEATH_WATCH_KIND && g.objects.x_value[w.idx()] == o.0)
                        || (k == EMBLEM_KIND && was_creature_death)
                })
                .collect();
            for w in fired {
                let consumed = g.objects.ability_kind[w.idx()] == DEATH_WATCH_KIND;
                queue_trigger(g, w, TriggerKind::Reflexive, Some(last_power as u16));
                if consumed {
                    let owner = g.objects.owner[w.idx()];
                    g.move_to_zone(w, ZoneKey::new(ZoneKind::Exile, owner));
                }
            }
        }
    }
}

/// Sacrifice a permanent: the normal death path plus "whenever a player
/// sacrifices a creature" watchers (Zodiark). Every true sacrifice routes
/// here — activation costs, delayed sacrifices, saga completion (CR 714.4),
/// edicts. Destruction and state-based deaths do not: sacrificing is its
/// own game action (CR 701.17).
pub fn sacrifice_permanent(g: &mut Game, o: ObjId) {
    let was_creature = g.on_battlefield(o) && g.is_creature(o);
    let id = o.0;
    move_to_graveyard(g, o);
    if was_creature && g.profile.has_custom_behavior {
        let watchers: Vec<ObjId> = g.battlefield().to_vec();
        for w in watchers {
            queue_trigger(g, w, TriggerKind::CreatureSacrificed, Some(id));
        }
    }
}

/// "Whenever you scry or surveil" (Matoya): fired once per scry/surveil
/// event, for watchers the surveiling player controls. Queued when the
/// event begins; since pending triggers only resolve after the current
/// resolution finishes, the watcher's effect still lands after the
/// scry/surveil completes (its reminder-text ordering).
pub fn on_scry_or_surveil(g: &mut Game, p: PlayerId) {
    if !g.profile.has_custom_behavior {
        return;
    }
    let watchers: Vec<ObjId> = g.permanents_of(p).collect();
    for w in watchers {
        queue_trigger(g, w, TriggerKind::YouSurveil, None);
    }
}

// ------------------------------------------------------- triggered abilities

/// Create a triggered ability object if `source` has a trigger for `kind`.
///
/// The ability waits in the pending zone and is put on the stack the next time a
/// player would receive priority (CR 603.3). It does **not** run here: between
/// the event and the ability resolving, players get priority and the board can
/// change, which is exactly what makes running triggers inline wrong.
pub fn queue_trigger(g: &mut Game, source: ObjId, kind: TriggerKind, x: Option<u16>) -> Vec<ObjId> {
    let card = g.objects.card[source.idx()];
    let behavior = g.db.get(card).behavior;
    let registry = g.behaviors.clone();
    let Some(b) = registry.get(behavior) else {
        return Vec::new();
    };
    if !b.triggers_on(kind) {
        return Vec::new();
    }
    // "This ability triggers only once each turn": consumed at queue time —
    // a second qualifying event the same turn creates nothing, even before
    // the first copy resolves.
    let once = b.once_per_turn_trigger(kind);
    if once && g.used_this_turn(source) {
        return Vec::new();
    }

    // A card may have several triggered abilities for the same event (Ultros
    // has two cast triggers with different thresholds). Each instance is its
    // own ability object; the instance number rides above the five kind bits
    // of `ability_kind` (kinds stay below 32, and 5 * 32 + 31 < TRIGGER_ENCODING_LIMIT).
    let controller = g.objects.controller[source.idx()];
    // "That ability triggers an additional time": battlefield watchers can
    // add whole extra copies of each instance.
    let mut extra = 0u8;
    if g.profile.has_custom_behavior {
        for w in g.battlefield() {
            if let Some(wb) = registry.get(g.card(*w).behavior) {
                extra = extra.saturating_add(wb.extra_trigger_copies(g, *w, source, kind, x));
            }
        }
    }
    let mut out = Vec::new();
    for instance in 0..b.trigger_instances(kind) {
        debug_assert!(instance < 6, "trigger instance encoding overflows into the special kinds");
        // The intervening "if" is checked as the trigger would fire
        // (CR 603.4): a condition that is false with the event's payload
        // means no ability exists at all.
        if !b.trigger_fires(g, kind, instance, source, x) {
            continue;
        }
        for _copy in 0..=extra {
            let ability = g.create_object(
                card,
                controller,
                ZoneKey::new(ZoneKind::PendingTrigger, controller),
                true,
            );
            g.add_flag(ability, ObjFlags::IS_ABILITY);
            g.set_ability_kind(ability, kind as u8 | (instance << 5));
            g.set_ability_source(ability, source);
            if let Some(v) = x {
                g.set_x_value(ability, v);
            }

            // Targets are chosen as the ability goes on the stack (CR 603.3d).
            // Only the single-target, single-option case is auto-chosen here;
            // anything with a real choice surfaces through move generation
            // instead. An *optional* target is never auto-filled: declining it
            // is always a second option.
            let reqs = b.trigger_targets_n(g, kind, instance, source);
            if reqs.len() == 1 && !reqs[0].optional {
                let mut opts = crate::movegen::legal_targets_for(g, &reqs[0], controller);
                opts.retain(|t| b.trigger_target_legal(g, kind, source, 0, *t));
                if opts.len() == 1 {
                    g.set_stack_targets(ability, &opts);
                    g.add_flag(ability, ObjFlags::TARGETS_CHOSEN);
                }
            }
            out.push(ability);
        }
    }
    if once && !out.is_empty() {
        g.mark_used_this_turn(source);
    }
    out
}

/// Which instance of a same-kind trigger an ability object is (zero for the
/// common single-trigger case). Only meaningful for trigger objects.
#[inline]
pub fn trigger_instance(g: &Game, ability: ObjId) -> u8 {
    let raw = g.objects.ability_kind[ability.idx()];
    if raw < TRIGGER_ENCODING_LIMIT { raw >> 5 } else { 0 }
}

/// A permanent arrived on the battlefield: fire its own ETB trigger and any
/// landfall / creature-watch triggers of its controller's other permanents.
///
/// Every entry path calls this — playing a land, a permanent spell resolving,
/// a token being created, an effect reanimating — so watchers cannot miss an
/// entry through one door.
pub fn on_permanent_entered(g: &mut Game, o: ObjId) {
    // As-enters adjustments ("enters tapped with a stun counter") happen
    // before any trigger sees the permanent.
    if let Some(b) = g.behaviors.clone().get(g.card(o).behavior) {
        b.enters_adjust(g, o);
    }
    // "Lands you control enter untapped" (The Wandering Minstrel) overrides
    // every tapped-entry instruction and ability (CR 613.10) — applied here,
    // the one door every entry path walks through, before triggers look.
    if g.profile.has_custom_behavior
        && g.card(o).types.has(TypeSet::LAND)
        && g.has_flag(o, ObjFlags::TAPPED)
    {
        let c = g.controller(o);
        let unhurried = g.battlefield().iter().any(|&w| {
            g.controller(w) == c
                && g.behaviors
                    .get(g.card(w).behavior)
                    .is_some_and(|b| b.lands_enter_untapped(g, w))
        });
        if unhurried {
            g.clear_flag(o, ObjFlags::TAPPED);
        }
    }
    queue_trigger(g, o, TriggerKind::EntersBattlefield, None);
    // A saga enters with its first lore counter (CR 714.3). Lore lives in the
    // x_value column, which permanents otherwise never use — the +1/+1 counter
    // column is taken, since these sagas are also creatures.
    if let Some(b) = g.behaviors.clone().get(g.card(o).behavior) {
        if b.saga_chapters() > 0 {
            g.set_x_value(o, 1);
            queue_trigger(g, o, TriggerKind::Chapter, Some(1));
        }
    }
    if !g.profile.has_custom_behavior {
        return;
    }
    let controller = g.objects.controller[o.idx()];
    let is_land = g.card(o).types.has(TypeSet::LAND);
    let is_creature = g.card(o).types.has(TypeSet::CREATURE);
    let is_artifact = g.card(o).types.has(TypeSet::ARTIFACT);
    if !is_land && !is_creature && !is_artifact {
        return;
    }
    let watchers: Vec<ObjId> = g.permanents_of(controller).filter(|&w| w != o).collect();
    for w in watchers {
        if is_land {
            queue_trigger(g, w, TriggerKind::YourLandEnters, Some(o.0));
        }
        if is_creature {
            queue_trigger(g, w, TriggerKind::OtherCreatureEnters, Some(o.0));
        }
        if is_artifact {
            queue_trigger(g, w, TriggerKind::YourArtifactEnters, Some(o.0));
        }
    }
}

/// Transform a double-faced permanent to its other face (CR 712.8).
///
/// The object keeps counters, damage, attachments and tapped state; the card
/// it refers to and its printed base P/T change. Returns false if the card has
/// no back face.
pub fn transform(g: &mut Game, o: ObjId) -> bool {
    let Some(back) = g.card(o).transforms_into else {
        return false;
    };
    g.set_card(o, back);
    let card = g.db.get(back);
    let (p, t) = (card.power, card.toughness);
    g.set_base_pt(o, p, t);
    true
}

/// Shuffle a library deterministically, keyed on the current state hash.
///
/// The engine is a perfect-information solver: a shuffle only has to produce
/// *some* well-defined order, reproducibly, so search results are stable. A
/// state-keyed xorshift permutation does that without carrying an RNG in the
/// game state.
pub fn shuffle_library(g: &mut Game, p: PlayerId) {
    let n = g.library(p).len();
    if n < 2 {
        return;
    }
    let mut seed = g.hash | 1;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    // Fisher-Yates over zone positions, expressed as journaled re-appends:
    // draw out a random card and push it to the back, n times.
    for _ in 0..n {
        let lib = g.zone(ZoneKind::Library, p);
        let idx = (next() % lib.len() as u64) as usize;
        let card = lib[idx];
        g.move_to_zone(card, ZoneKey::new(ZoneKind::Library, p));
    }
}

/// Arm a floating "when you next cast ..." watcher for `controller`
/// (CR 603.7a). The watcher is a real object in the Command zone: journaled,
/// hashed, undone like everything else. `x` is the card's rider payload.
pub fn arm_cast_watcher(
    g: &mut Game,
    card: crate::ids::CardId,
    controller: PlayerId,
    x: u16,
) -> ObjId {
    let w =
        g.create_object(card, controller, ZoneKey::new(ZoneKind::Command, controller), true);
    g.add_flag(w, ObjFlags::IS_ABILITY);
    g.set_ability_kind(w, CAST_WATCH_KIND);
    g.set_ability_source(w, w);
    g.set_x_value(w, x);
    w
}

/// A spell was cast: every armed watcher of its caster whose filter matches
/// consumes itself and becomes a pending trigger above the spell. Called for
/// *every* cast, creature or not.
/// Life loss with watchers: "whenever an opponent loses life" (Kefka,
/// Ruler of Ruin) fires to the other player's permanents. Every rules-level
/// life loss — combat damage, burn, effects — routes through here; direct
/// `g.lose_life` remains only for internals with no event semantics.
pub fn lose_life(g: &mut Game, p: PlayerId, n: i32) {
    if n <= 0 {
        return;
    }
    g.lose_life(p, n);
    if g.profile.has_custom_behavior {
        let watchers: Vec<ObjId> = g.permanents_of(p.opponent()).collect();
        for w in watchers {
            queue_trigger(
                g,
                w,
                TriggerKind::OpponentLostLife,
                Some(n.clamp(0, u16::MAX as i32) as u16),
            );
        }
    }
}

/// "Whenever one or more cards leave your graveyard" (Fang): fired once
/// per event, to permanents controlled by the graveyard's owner. Every
/// graveyard-exit path calls this — casts from the graveyard, returns to
/// hand or battlefield, exiles from the graveyard, shuffles back into the
/// library. Milling and discarding are arrivals, not exits.
pub fn on_left_graveyard(g: &mut Game, whose: PlayerId) {
    if !g.profile.has_custom_behavior {
        return;
    }
    let watchers: Vec<ObjId> = g.permanents_of(whose).collect();
    for w in watchers {
        queue_trigger(g, w, TriggerKind::LeftGraveyard, None);
    }
}

/// Move one card out of the graveyard, firing the leave-graveyard watchers.
/// Multi-card exits (Elixir's shuffle-back) should instead move the cards
/// and call [`on_left_graveyard`] once — "one or more cards" is one event.
pub fn leave_graveyard(g: &mut Game, o: ObjId, dest: ZoneKey) {
    debug_assert_eq!(g.zone_of(o), ZoneKind::Graveyard, "not a graveyard exit");
    let whose = g.objects.zone_player[o.idx()];
    g.move_to_zone(o, dest);
    on_left_graveyard(g, whose);
}

/// Arm a floating "when <watched> dies this turn" watcher (Galuf's Final
/// Act's granted dies-trigger). Lives in the command zone; when the watched
/// object dies, `move_to_graveyard` turns it into a `Reflexive` pending
/// trigger of `card`'s behavior (payload: last-known power), and cleanup
/// expires it with the turn.
pub fn arm_death_watcher(
    g: &mut Game,
    card: crate::ids::CardId,
    controller: PlayerId,
    watched: ObjId,
) -> ObjId {
    let w =
        g.create_object(card, controller, ZoneKey::new(ZoneKind::Command, controller), true);
    g.add_flag(w, ObjFlags::IS_ABILITY);
    g.set_ability_kind(w, DEATH_WATCH_KIND);
    g.set_ability_source(w, w);
    g.set_x_value(w, watched.0);
    w
}

pub fn fire_cast_watchers(g: &mut Game, caster: PlayerId, spell: ObjId) {
    if !g.profile.has_custom_behavior {
        return;
    }
    let watchers: Vec<ObjId> = g.zone(ZoneKind::Command, caster).to_vec();
    let registry = g.behaviors.clone();
    for w in watchers {
        if g.objects.ability_kind[w.idx()] != CAST_WATCH_KIND {
            continue;
        }
        let matched = registry
            .get(g.card(w).behavior)
            .is_some_and(|b| b.cast_watch_matches(g, w, spell));
        if matched {
            g.move_to_zone(w, ZoneKey::new(ZoneKind::PendingTrigger, caster));
            g.set_stack_targets(w, &[crate::effect::Target::Object(spell)]);
            g.add_flag(w, ObjFlags::TARGETS_CHOSEN);
        }
    }
}

/// Copy a spell onto the stack (CR 707.10): same card identity, controller
/// `controller`, same mode, X, and targets. The copy is marked TOKEN so it
/// ceases instead of hitting a graveyard when it leaves the stack.
pub fn copy_spell(g: &mut Game, spell: ObjId, controller: PlayerId) -> ObjId {
    let card = g.objects.card[spell.idx()];
    let c = g.create_object(card, controller, ZoneKey::new(ZoneKind::Stack, controller), true);
    g.set_ability_kind(c, g.objects.ability_kind[spell.idx()]);
    g.set_x_value(c, g.objects.x_value[spell.idx()]);
    let t = g.stack_targets(spell);
    g.set_stack_targets(c, &t);
    if g.has_flag(spell, ObjFlags::TARGETS_CHOSEN) {
        g.add_flag(c, ObjFlags::TARGETS_CHOSEN);
    }
    c
}

/// Copy an activated or triggered ability on the stack (CR 707.10b): same
/// card identity, kind, source, payload, and targets, marked TOKEN so it
/// ceases off the stack like every ability.
pub fn copy_ability(g: &mut Game, ability: ObjId, controller: PlayerId) -> ObjId {
    let card = g.objects.card[ability.idx()];
    let c = g.create_object(card, controller, ZoneKey::new(ZoneKind::Stack, controller), true);
    g.add_flag(c, ObjFlags::IS_ABILITY);
    g.set_ability_kind(c, g.objects.ability_kind[ability.idx()]);
    g.set_ability_source(c, g.objects.ability_source[ability.idx()]);
    g.set_x_value(c, g.objects.x_value[ability.idx()]);
    let t = g.stack_targets(ability);
    g.set_stack_targets(c, &t);
    if g.has_flag(ability, ObjFlags::TARGETS_CHOSEN) {
        g.add_flag(c, ObjFlags::TARGETS_CHOSEN);
    }
    c
}

/// Create a token that's a copy of `card` under `controller`'s control
/// (CR 111.5, 707.2): same card identity, so name, cost, printed abilities,
/// and behavior all come along. Exceptions (a copy that is "a 5/5 black
/// Demon") are applied by the caller through the base-P/T and
/// subtype-override columns before the enter triggers fire.
pub fn token_copy(
    g: &mut Game,
    card: crate::ids::CardId,
    controller: PlayerId,
    tapped: bool,
) -> ObjId {
    let t = g.create_object(card, controller, ZoneKey::new(ZoneKind::Battlefield, controller), true);
    g.add_flag(t, ObjFlags::SUMMONING_SICK);
    if tapped {
        g.add_flag(t, ObjFlags::TAPPED);
    }
    // A copy-token creation is its own event: bonus-token replacements apply.
    token_event_bonus(g, controller);
    t
}

/// Put the top `count` cards of `p`'s library on the bottom of that library
/// "in a random order" — the ubiquitous tail of look-at-the-top effects.
///
/// Deterministic like [`shuffle_library`] and [`flip_coins`]: a hash-keyed
/// xorshift picks which of the remaining window cards goes down next, so no
/// RNG rides in the game state and make/unmake stays exact. The window is
/// always the top `remaining` cards, since moving one to the bottom leaves
/// the rest of the window on top.
pub fn bottom_in_random_order(g: &mut Game, p: PlayerId, count: usize) {
    let mut remaining = count.min(g.library(p).len());
    let mut seed = g.hash | 1;
    while remaining > 0 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let idx = ((seed >> 24) % remaining as u64) as usize;
        let lib = g.zone(ZoneKind::Library, p);
        let card = lib[lib.len() - remaining + idx];
        g.move_to_zone_bottom(card, ZoneKey::new(ZoneKind::Library, p));
        remaining -= 1;
    }
}

/// The total cost to cast a spell after every applicable reduction
/// (CR 601.2f): the spell's own affinity-style reduction plus statics on the
/// caster's permanents. Move generation and the cast action both call this,
/// so they cannot disagree. Only the generic component shrinks.
pub fn effective_cast_cost(
    g: &Game,
    caster: PlayerId,
    spell: ObjId,
    base: crate::mana::ManaCost,
) -> crate::mana::ManaCost {
    if !g.profile.has_custom_behavior {
        return base;
    }
    let mut reduction: u32 = 0;
    if let Some(b) = g.behaviors.get(g.card(spell).behavior) {
        reduction += b.self_cost_reduction(g, spell) as u32;
    }
    for o in g.permanents_of(caster) {
        if let Some(b) = g.behaviors.get(g.card(o).behavior) {
            reduction += b.spell_cost_reduction(g, o, spell) as u32;
        }
    }
    let mut c = base;
    c.generic = c.generic.saturating_sub(reduction.min(u8::MAX as u32) as u8);
    c
}

/// Put +1/+1 counters through the replacement funnel ("twice that many
/// instead", CR 614.1c). Every effect that *puts* counters uses this; direct
/// `add_plus_counters` remains for removal and for setup code.
pub fn put_plus_counters(g: &mut Game, target: ObjId, n: i16) {
    let mut n = n;
    if n > 0 && g.profile.has_custom_behavior {
        let watchers: Vec<ObjId> = g.battlefield().to_vec();
        for w in watchers {
            if let Some(b) = g.behaviors.clone().get(g.card(w).behavior) {
                n = b.replace_plus_counters(g, w, target, n);
            }
        }
    }
    g.add_plus_counters(target, n);
}

/// Mill as one event, so "mills that many plus four instead" sees the whole
/// amount (CR 614.1c) rather than firing once per card.
pub fn mill_cards(g: &mut Game, p: PlayerId, count: u32) {
    let mut count = count;
    if count > 0 && g.profile.has_custom_behavior {
        let watchers: Vec<ObjId> = g.battlefield().to_vec();
        for w in watchers {
            if let Some(b) = g.behaviors.clone().get(g.card(w).behavior) {
                count = b.replace_mill(g, w, p, count);
            }
        }
    }
    for _ in 0..count {
        mill_card(g, p);
    }
}

/// Gain life and notify "whenever you gain life" watchers (CR 603.2, 118.16).
pub fn gain_life(g: &mut Game, p: PlayerId, amount: i32) {
    // Replacements first ("you gain twice that much life instead", CR 614):
    // watchers below see the replaced amount, which is what actually happened.
    let mut amount = amount;
    if amount > 0 && g.profile.has_custom_behavior {
        let repl: Vec<ObjId> = g.permanents_of(p).collect();
        for w in repl {
            if let Some(b) = g.behaviors.clone().get(g.card(w).behavior) {
                amount = b.replace_life_gain(g, w, amount);
            }
        }
    }
    g.gain_life(p, amount);
    if amount > 0 {
        let cur = g.players[p.idx()].life_gained_this_turn;
        g.set_life_gained_this_turn(p, cur + amount);
    }
    if amount <= 0 || !g.profile.has_custom_behavior {
        return;
    }
    let watchers: Vec<ObjId> = g.permanents_of(p).collect();
    for w in watchers {
        queue_trigger(g, w, TriggerKind::YouGainLife, Some(amount.min(u16::MAX as i32) as u16));
    }
}

/// "Must be blocked if able" (CR 509.1c): the flag set by one-shot effects
/// (Magitek Scythe), or a battlefield static (The Masamune on an attacking
/// bearer).
pub fn must_be_blocked(g: &Game, attacker: ObjId) -> bool {
    if g.has_flag(attacker, ObjFlags::MUST_BE_BLOCKED) {
        return true;
    }
    if !g.profile.has_custom_behavior {
        return false;
    }
    g.battlefield().iter().any(|&w| {
        g.behaviors
            .get(g.card(w).behavior)
            .is_some_and(|b| b.attacker_must_be_blocked(g, w, attacker))
    })
}

/// Whether some attacking "must be blocked if able" creature has an able,
/// untapped defender — in which case declaring no blockers is not a legal
/// choice (CR 509.1c).
pub fn block_requirement_open(g: &Game) -> bool {
    let defender = g.active.opponent();
    g.battlefield().iter().any(|&a| {
        g.has_flag(a, ObjFlags::ATTACKING)
            && must_be_blocked(g, a)
            && g.creatures_of(defender)
                .any(|b| !g.has_flag(b, ObjFlags::TAPPED) && can_block(g, b, a))
    })
}

/// End the turn (CR 728, Ultima): every object on the stack and every
/// pending trigger is exiled — spell copies and abilities simply cease
/// there — and the game skips straight to the cleanup step, where damage
/// wears off and until-end-of-turn effects end through the normal door.
pub fn end_the_turn(g: &mut Game) {
    for p in [PlayerId::P0, PlayerId::P1] {
        for zone in [ZoneKind::Stack, ZoneKind::PendingTrigger] {
            let objs: Vec<ObjId> = g.zone(zone, p).to_vec();
            for o in objs {
                let owner = g.objects.owner[o.idx()];
                g.move_to_zone(o, ZoneKey::new(ZoneKind::Exile, owner));
            }
        }
    }
    g.set_extra_combats(0);
    g.set_extra_end_steps(0);
    g.set_step(Step::Cleanup);
    begin_step(g);
}

/// "Its activated abilities can't be activated" — any battlefield watcher
/// may lock a permanent's activations, mana abilities included
/// (Stuck in Summoner's Sanctum).
pub fn abilities_locked(g: &Game, o: ObjId) -> bool {
    if !g.profile.has_custom_behavior {
        return false;
    }
    g.battlefield().iter().any(|&w| {
        g.behaviors
            .get(g.card(w).behavior)
            .is_some_and(|b| b.locks_abilities(g, w, o))
    })
}

/// The damage replacement chain (CR 614.10): protection prevents, then
/// redirects move the victim, then Stagger doubles. The fixed order is
/// exact while at most one effect of each kind exists in the pool; a
/// genuine CR 616 ordering choice would need the affected player to pick.
pub fn replace_damage(
    g: &Game,
    source: ObjId,
    victim_obj: Option<ObjId>,
    victim_player: Option<PlayerId>,
    amount: i32,
) -> (Option<ObjId>, Option<PlayerId>, i32) {
    if amount <= 0 || !g.profile.has_custom_behavior {
        return (victim_obj, victim_player, amount);
    }
    let mut vo = victim_obj;
    let mut vp = victim_player;
    let mut amt = amount;
    // "Prevent all damage that would be dealt to creatures you control
    // this turn" (Summon: Alexander).
    if let Some(o) = vo {
        if g.is_creature(o) && g.players[g.controller(o).idx()].creature_damage_shield {
            return (None, None, 0);
        }
    }
    // Protection from players: damage from an opponent's source to the
    // protected player is prevented outright (CR 702.16e).
    if let Some(p) = vp {
        let src = g.controller(source);
        let protected = src != p
            && g.battlefield().iter().any(|&w| {
                g.controller(w) == p
                    && g.behaviors
                        .get(g.card(w).behavior)
                        .is_some_and(|b| b.grants_you_protection(g, w))
            });
        if protected {
            vp = None;
            if vo.is_none() {
                return (None, None, 0);
            }
        }
    }
    // Redirects: the first battlefield watcher that claims the damage.
    for &w in g.battlefield() {
        if let Some(b) = g.behaviors.get(g.card(w).behavior) {
            if let Some(to) = b.redirect_damage(g, w, vo, vp) {
                vo = Some(to);
                vp = None;
                break;
            }
        }
    }
    // Stagger: sources deal double to the marked player and their permanents.
    let doubled = match (vo, vp) {
        (_, Some(p)) => g.players[p.idx()].damage_doubled,
        (Some(o), _) => g.players[g.controller(o).idx()].damage_doubled,
        _ => false,
    };
    if doubled {
        amt *= 2;
    }
    // Source-side doublers ("if a Wizard you control would deal damage ...
    // it deals double that damage instead" — Trance Kuja). At most one such
    // effect exists in the pool, so a single doubling is exact.
    let source_doubled = g.battlefield().iter().any(|&w| {
        g.behaviors
            .get(g.card(w).behavior)
            .is_some_and(|b| b.doubles_damage_from(g, w, source))
    });
    if source_doubled {
        amt *= 2;
    }
    (vo, vp, amt)
}

/// "You have protection from each of your opponents": `p` can't be
/// targeted by anything `actor` controls when some permanent of `p`'s
/// grants the protection and `actor` is an opponent (CR 702.16).
pub fn player_untargetable_by(g: &Game, p: PlayerId, actor: PlayerId) -> bool {
    if actor == p || !g.profile.has_custom_behavior {
        return false;
    }
    g.battlefield().iter().any(|&w| {
        g.controller(w) == p
            && g.behaviors
                .get(g.card(w).behavior)
                .is_some_and(|b| b.grants_you_protection(g, w))
    })
}

/// One token-creation event just finished for `controller`: battlefield
/// replacements may append a bonus token to it (Quina's Frog). The bonus is
/// part of the same event, so it cannot recurse (CR 614.5).
pub fn token_event_bonus(g: &mut Game, controller: PlayerId) {
    if !g.profile.has_custom_behavior {
        return;
    }
    let registry = g.behaviors.clone();
    let bonuses: Vec<&'static str> = g
        .battlefield()
        .iter()
        .filter_map(|&w| {
            registry.get(g.card(w).behavior).and_then(|b| b.bonus_token(g, w, controller))
        })
        .collect();
    for name in bonuses {
        let Some(card) = g.db.find_by_name(name) else { continue };
        let t =
            g.create_object(card, controller, ZoneKey::new(ZoneKind::Battlefield, controller), true);
        g.add_flag(t, ObjFlags::SUMMONING_SICK);
        on_permanent_entered(g, t);
    }
}

/// A battlefield object was dealt damage: tell the watchers (Sleep Magic's
/// "when enchanted creature is dealt damage"). Both damage doors — combat
/// and effects — call this after applying the damage.
pub fn on_damage_dealt(g: &mut Game, victim: ObjId) {
    if !g.profile.has_custom_behavior {
        return;
    }
    let watchers: Vec<ObjId> = g.battlefield().to_vec();
    for w in watchers {
        queue_trigger(g, w, TriggerKind::TookDamage, Some(victim.0));
    }
}

/// Fire everything that watches "you cast a noncreature spell" (CR 603.2).
///
/// Called from the cast action itself. Prowess is implemented here generically —
/// it is the same event, and doing it per-card would mean a behavior for every
/// prowess creature in every set.
pub fn on_cast_noncreature(g: &mut Game, caster: PlayerId, spell: ObjId) {
    if !g.profile.has_prowess && !g.profile.has_custom_behavior {
        return;
    }
    let mana_spent = g.card(spell).mana_cost.mana_value() as u16;
    let watchers: Vec<ObjId> = g.permanents_of(caster).collect();
    for o in watchers {
        if g.keywords(o).has(Keywords::PROWESS) {
            g.pump_until_eot(o, 1, 1);
        }
        // The payload carries the mana spent, both for the intervening-if
        // check as the trigger fires and for re-checking at resolution.
        queue_trigger(g, o, TriggerKind::CastNoncreature, Some(mana_spent));
    }
    // Cards that watch casts from the graveyard (Shambling Cie'th's
    // "return this card from your graveyard"). The behavior's own
    // trigger_fires gates on the zone, so ordinary cards cost nothing here.
    if g.profile.has_custom_behavior {
        let dead: Vec<ObjId> = g.zone(ZoneKind::Graveyard, caster).to_vec();
        for o in dead {
            queue_trigger(g, o, TriggerKind::CastNoncreature, Some(mana_spent));
        }
    }
}

/// A player who must choose the order of their own simultaneous triggers
/// (CR 603.3b), or `None` if no such choice exists.
///
/// Only a player with two or more *distinguishable* waiting triggers has a real
/// choice. Identical triggers resolve identically in any order, so forcing a
/// decision there would multiply the branching factor for nothing.
pub fn player_ordering_triggers(g: &Game) -> Option<PlayerId> {
    // Strict APNAP: the active player's pending triggers are dealt with
    // completely — ordered if needed, stacked either way — before the
    // opponent's zone is even considered. The first player with a nonempty
    // pending zone is therefore the only candidate.
    for p in [g.active, g.active.opponent()] {
        let pending = g.zone(ZoneKind::PendingTrigger, p);
        if pending.is_empty() {
            continue;
        }
        return pending_needs_ordering(g, p).then_some(p);
    }
    None
}

fn pending_needs_ordering(g: &Game, p: PlayerId) -> bool {
    let pending = g.zone(ZoneKind::PendingTrigger, p);
    if pending.len() < 2 {
        return false;
    }
    let first = crate::movegen::class_key(g, pending[0]);
    pending
        .iter()
        .any(|&o| crate::movegen::class_key(g, o) != first)
}

/// Move one player's pending triggers onto the stack in their zone order,
/// stopping if one still owes a target choice (CR 603.3d).
pub fn stack_pending_of(g: &mut Game, p: PlayerId) {
    loop {
        let Some(&first) = g.zone(ZoneKind::PendingTrigger, p).first() else {
            break;
        };
        if trigger_owes_targets(g, first) {
            break;
        }
        g.move_to_zone(first, ZoneKey::new(ZoneKind::Stack, p));
    }
    g.set_passes(0);
    g.set_priority(g.active);
}

/// Whether a pending trigger still needs its targets chosen. `queue_trigger`
/// auto-fills the single-option case; two or more legal options are a real
/// decision for the controller, made as the ability goes on the stack.
fn trigger_owes_targets(g: &Game, ability: ObjId) -> bool {
    if g.has_flag(ability, ObjFlags::TARGETS_CHOSEN) {
        return false;
    }
    let raw = g.objects.ability_kind[ability.idx()];
    if raw >= TRIGGER_ENCODING_LIMIT {
        return false;
    }
    let Some(kind) = TriggerKind::from_u8(raw & 0x1F) else {
        return false;
    };
    let source = g.objects.ability_source[ability.idx()];
    let Some(b) = g.behaviors.get(g.db.get(g.objects.card[ability.idx()]).behavior) else {
        return false;
    };
    !b.trigger_targets_n(g, kind, raw >> 5, source).is_empty()
}

/// The first pending trigger, APNAP, that owes a target choice.
pub fn trigger_needing_targets(g: &Game) -> Option<ObjId> {
    for p in [g.active, g.active.opponent()] {
        if let Some(&first) = g.zone(ZoneKind::PendingTrigger, p).first() {
            if trigger_owes_targets(g, first) {
                return Some(first);
            }
        }
    }
    None
}

/// Move every waiting trigger onto the stack in APNAP order (CR 603.3b).
///
/// Returns true if anything moved. The active player's triggers go on the stack
/// first, which means they resolve *last* — the stack is last-in-first-out.
///
/// Only called once any ordering choice has been made; see
/// [`player_ordering_triggers`].
pub fn put_triggers_on_stack(g: &mut Game) -> bool {
    let mut moved = false;
    for p in [g.active, g.active.opponent()] {
        if g.zone(ZoneKind::PendingTrigger, p).is_empty() {
            continue;
        }
        if pending_needs_ordering(g, p) {
            // This player's ordering choice is still owed; stop here so the
            // decision surfaces before anything later in APNAP order stacks.
            break;
        }
        stack_pending_of(g, p);
        moved = true;
    }
    moved
}

/// `ability_kind` values below this are a trigger encoding: kind in the low
/// five bits, same-kind instance number shifted above it. Kinds stay below
/// 32 and instances below 6, so encodings stay under `5 * 32 + 31 = 191`.
pub const TRIGGER_ENCODING_LIMIT: u8 = 192;

/// `ability_kind` values at or above this encode "activated ability number
/// `kind - ACTIVATED_BASE`" rather than a [`TriggerKind`].
pub const ACTIVATED_BASE: u8 = 200;

/// `ability_kind` values at or above this encode "hand ability number
/// `kind - HAND_ACTIVATED_BASE`" — cycling and friends (CR 702.29).
pub const HAND_ACTIVATED_BASE: u8 = 228;

/// `ability_kind` values at or above this encode "graveyard ability number
/// `kind - GRAVE_ACTIVATED_BASE`" (Relentless X-ATM092's self-return).
pub const GRAVE_ACTIVATED_BASE: u8 = 240;

/// `ability_kind` for a crew ability on the stack (CR 702.121b). Sits below
/// ACTIVATED_BASE but above every kind-and-instance encoding.
pub const CREW_KIND: u8 = 199;

/// `ability_kind` for a floating "when <watched> dies this turn" watcher in
/// the command zone (Galuf's Final Act). Never on the stack: firing turns
/// it into a normal `Reflexive` pending trigger of its card's behavior.
pub const DEATH_WATCH_KIND: u8 = 193;

/// `ability_kind` for an emblem in the command zone (Sephiroth's Super
/// Nova). Like a death watcher but permanent — never expires — and fires
/// on every creature death, dispatching a `Reflexive` trigger to its
/// card's behavior with the dead object's id as payload.
pub const EMBLEM_KIND: u8 = 192;

/// "You get an emblem with ..." (CR 114): a permanent command-zone object
/// whose card's behavior interprets the fired Reflexive triggers.
pub fn arm_emblem(g: &mut Game, card: crate::ids::CardId, controller: PlayerId) -> ObjId {
    let w =
        g.create_object(card, controller, ZoneKey::new(ZoneKind::Command, controller), true);
    g.add_flag(w, ObjFlags::IS_ABILITY);
    g.set_ability_kind(w, EMBLEM_KIND);
    g.set_ability_source(w, w);
    w
}

/// `ability_kind` for a delayed "sacrifice it at the beginning of the next
/// end step" trigger (CR 603.7). A real stack object: players can respond.
pub const DELAYED_SAC_KIND: u8 = 198;

/// `ability_kind` for a delayed "return it to its owner's hand at the
/// beginning of the next end step" trigger (CR 603.7).
pub const DELAYED_RETURN_KIND: u8 = 197;

/// `ability_kind` for a ward trigger (CR 702.21): counter the targeting
/// spell unless its controller pays. The ward ability's target0 names the
/// targeting spell; x_value carries the cost (values below 1000 are generic
/// mana, 1000+n is "pay n life").
pub const WARD_KIND: u8 = 196;

/// `ability_kind` for a floating "when you next cast ..." delayed one-shot
/// (CR 603.7a). Armed watchers wait in the Command zone (journaled and
/// hashed like any object), move to PendingTrigger when a matching cast
/// happens — resolving *before* the spell — and expire at cleanup.
/// `x_value` carries a per-card rider payload; `target0` the matched spell.
pub const CAST_WATCH_KIND: u8 = 194;

/// `ability_kind` for a delayed "unattach it" trigger (CR 603.7): x_value 0
/// unattaches unconditionally (Unexpected Request's end-step rider); 1 only
/// if the Equipment is attached to a creature the trigger's controller
/// controls (Stolen Uniform's lose-control rider).
pub const DELAYED_UNATTACH_KIND: u8 = 195;

/// Bit 1 of `turn_marks`: this exiled card may be played by its controller
/// ("exile the top card; you may play it until your next end step"). The
/// mark expires at the beginning of that player's end step.
pub const MARK_PLAYABLE_EXILE: u8 = 1 << 1;
/// Bit 2 of `turn_marks` on a stack object: the permanent enters with a
/// finality counter (a Noctis-taxed graveyard cast).
pub const MARK_FINALITY_ON_ENTER: u8 = 1 << 2;
/// Bit 6 of `turn_marks` on a stack object: the permanent gains haste until
/// end of turn as it enters (Brynhildr's Gestalt Mode rider).
pub const MARK_HASTE_ON_ENTER: u8 = 1 << 6;
/// Bit 7 of `turn_marks` on a stack object: the permanent enters with an
/// additional +1/+1 counter (Fenrir's Heavenward Howl rider).
pub const MARK_PLUS_ON_ENTER: u8 = 1 << 7;

/// Bit 3 of `turn_marks`: a "when you lose control of that Equipment this
/// turn, if it's attached to a creature you control, unattach it" delayed
/// trigger (Stolen Uniform) is armed on this permanent. One-shot: consumed
/// by the first control loss, whether or not the intervening "if" lets the
/// trigger exist (CR 603.7b). Expires with the turn like every turn mark.
pub const MARK_UNATTACH_ON_LOSS: u8 = 1 << 3;

/// Grant `p` permission to play `card` from exile until their next end step.
pub fn mark_playable_from_exile(g: &mut Game, card: ObjId, p: PlayerId) {
    g.set_controller(card, p);
    let m = g.objects.turn_marks[card.idx()];
    g.set_turn_marks(card, m | MARK_PLAYABLE_EXILE);
}

/// Bit 0 of a marked exile card's x_value: the grant says "without paying
/// its mana cost".
pub const EXILE_GRANT_FREE: u16 = 1;
/// Bit 1: "mana of any type can be spent to cast it".
pub const EXILE_GRANT_ANY: u16 = 2;
/// Bit 3: an Adventure's main face waiting in exile (CR 715.3f) — the
/// play permission never expires, unlike the until-your-next-end-step
/// grants that share the mark.
pub const EXILE_ADVENTURE: u16 = 8;
/// Bit 2: exiled "until <the linked permanent> leaves the battlefield"
/// (White Auracite). The link lives in `attached_to`; the state-based scan
/// returns the card to the battlefield once the link is broken (CR 610.3).
pub const EXILE_RETURN_ON_LEAVE: u16 = 4;

/// As [`mark_playable_from_exile`], carrying how the cast is paid.
pub fn mark_playable_from_exile_with(
    g: &mut Game,
    card: ObjId,
    p: PlayerId,
    free: bool,
    any_color: bool,
) {
    mark_playable_from_exile(g, card, p);
    let bits = (free as u16) * EXILE_GRANT_FREE + (any_color as u16) * EXILE_GRANT_ANY;
    g.set_x_value(card, bits);
}

/// A player takes control of a battlefield permanent (CR 701.7). Every
/// control change funnels through here: the "steal until end of turn"
/// spells, and cleanup's revert when those effects end.
///
/// The permanent becomes summoning-sick — it has not been under the new
/// controller's control since their most recent turn began (CR 302.6) — and
/// leaves combat if it was in it (CR 506.4c). If `until_eot`, cleanup gives
/// it back to its owner; that revert is itself a control change, so
/// "an opponent gains control of a permanent from you" watchers (Zidane) and
/// the armed Stolen-Uniform unattach rider fire on it like any other.
pub fn gain_control(g: &mut Game, obj: ObjId, to: PlayerId, until_eot: bool) {
    if !g.on_battlefield(obj) {
        return;
    }
    if until_eot && to != g.objects.owner[obj.idx()] {
        g.add_flag(obj, ObjFlags::CONTROL_UNTIL_EOT);
    }
    let from = g.controller(obj);
    if from == to {
        // The effect applies, but no control-change *event* occurs, so no
        // watcher sees anything ("gain control of a permanent you already
        // control" rulings).
        return;
    }
    g.set_controller(obj, to);
    g.add_flag(obj, ObjFlags::SUMMONING_SICK);
    if g.has_flag(obj, ObjFlags::BLOCKING) {
        // Blockers record what they block in `attached_to`; clear both.
        g.clear_flag(obj, ObjFlags::BLOCKING);
        g.set_attached_to(obj, ObjId::NONE);
    }
    g.clear_flag(obj, ObjFlags::ATTACKING);

    // Stolen Uniform's armed rider: "when you lose control of that Equipment
    // this turn, if it's attached to a creature you control, unattach it."
    // One-shot — the first loss consumes the mark (CR 603.7b); the
    // intervening "if" decides whether a trigger exists at all (CR 603.4).
    if g.objects.turn_marks[obj.idx()] & MARK_UNATTACH_ON_LOSS != 0 {
        let m = g.objects.turn_marks[obj.idx()];
        g.set_turn_marks(obj, m & !MARK_UNATTACH_ON_LOSS);
        let a = g.objects.attached_to[obj.idx()];
        if a.is_some() && g.on_battlefield(a) && g.controller(a) == from {
            let card = g.objects.card[obj.idx()];
            let ability =
                g.create_object(card, from, ZoneKey::new(ZoneKind::PendingTrigger, from), true);
            g.add_flag(ability, ObjFlags::IS_ABILITY);
            g.set_ability_kind(ability, DELAYED_UNATTACH_KIND);
            g.set_ability_source(ability, obj);
            g.set_x_value(ability, 1);
        }
    }

    // "Whenever an opponent gains control of a permanent from you" — the
    // event is evaluated after the change (CR 603.3a), so the moved permanent
    // itself, now the opponent's, is not among the loser's watchers.
    if g.profile.has_custom_behavior {
        let watchers: Vec<ObjId> = g.permanents_of(from).collect();
        for w in watchers {
            queue_trigger(g, w, TriggerKind::LosesControl, Some(obj.0));
        }
    }
}

/// Flip `n` coins for `p` as one flip event (CR 705): the number `p` won.
///
/// Deterministic like [`shuffle_library`]: a state-keyed xorshift stream, no
/// RNG in the game state. "The first time you flip one or more coins each
/// turn" watchers (Edgar's Two-Headed Coin) are consulted before the flip;
/// any rigger turns the whole event into won flips.
pub fn flip_coins(g: &mut Game, p: PlayerId, n: u8) -> u8 {
    let first = !g.players[p.idx()].flipped_coins_this_turn;
    g.set_flipped_coins_this_turn(p, true);
    if first && g.profile.has_custom_behavior {
        let registry = g.behaviors.clone();
        let rigged = g.battlefield().iter().any(|&o| {
            registry
                .get(g.card(o).behavior)
                .is_some_and(|b| b.rigs_first_coin_flip(g, o, p))
        });
        if rigged {
            return n;
        }
    }
    let mut seed = g.hash | 1;
    let mut wins = 0;
    for _ in 0..n {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        // A middle bit rather than bit 0: xorshift's low bits are its weakest.
        if (seed >> 32) & 1 == 1 {
            wins += 1;
        }
    }
    wins
}

/// The ward protecting a permanent, if any: its own behavior's, or one
/// granted from the battlefield.
pub fn ward_of(g: &Game, o: ObjId) -> Option<crate::effect::WardCost> {
    if !g.profile.has_custom_behavior {
        return None;
    }
    if let Some(b) = g.behaviors.get(g.card(o).behavior) {
        if let Some(w) = b.ward_cost(g, o) {
            return Some(w);
        }
    }
    for other in g.battlefield() {
        if let Some(b) = g.behaviors.get(g.card(*other).behavior) {
            if let Some(w) = b.granted_ward(g, *other, o) {
                return Some(w);
            }
        }
    }
    None
}

/// A spell or ability just chose targets on the stack: fire ward triggers
/// for each warded permanent an *opponent* of its controller targeted
/// (CR 702.21a). The cost is snapshotted onto the trigger.
pub fn fire_ward_triggers(g: &mut Game, stack_obj: ObjId, actor: PlayerId) {
    if !g.profile.has_custom_behavior {
        return;
    }
    let targets = g.stack_targets(stack_obj);
    for t in targets {
        let Some(o) = t.object() else { continue };
        if !g.on_battlefield(o) || g.controller(o) == actor {
            continue;
        }
        let Some(w) = ward_of(g, o) else { continue };
        let x = match w {
            crate::effect::WardCost::Mana(n) => n as u16,
            crate::effect::WardCost::LifeEqualPower => 1000 + derived_pt(g, o).0.max(0) as u16,
        };
        let controller = g.controller(o);
        let card = g.objects.card[o.idx()];
        let ability = g.create_object(
            card,
            controller,
            ZoneKey::new(ZoneKind::PendingTrigger, controller),
            true,
        );
        g.add_flag(ability, ObjFlags::IS_ABILITY);
        g.add_flag(ability, ObjFlags::TARGETS_CHOSEN);
        g.set_ability_kind(ability, WARD_KIND);
        g.set_ability_source(ability, o);
        g.set_x_value(ability, x);
        g.set_stack_targets(ability, &[crate::effect::Target::Object(stack_obj)]);
    }
}

/// The pay-or-lose picks a resolving ward offers the spell's controller.
pub fn ward_picks(g: &Game, ward: ObjId) -> Vec<crate::effect::Pick> {
    use crate::effect::Pick;
    let Some(spell) = g.stack_targets(ward).first().and_then(|t| t.object()) else {
        return vec![Pick::Decline];
    };
    let payer = g.controller(spell);
    let x = g.objects.x_value[ward.idx()];
    let mut picks = Vec::new();
    if x >= 1000 {
        let life = (x - 1000) as i32;
        if g.players[payer.idx()].life >= life {
            picks.push(Pick::Index(0));
        }
    } else {
        let options = crate::movegen::mana_options(g, payer);
        let mut cost = crate::mana::ManaCost::FREE;
        cost.generic = x.min(u8::MAX as u16) as u8;
        let n = crate::mana::ManaSolver::payments(&options, &cost, 4).len();
        for i in 0..n.min(u8::MAX as usize) {
            picks.push(Pick::Index(i as u8));
        }
    }
    picks.push(Pick::Decline);
    picks
}

/// Counter a spell on the stack, honoring "can't be countered" and
/// flashback's exile-instead (CR 702.34a).
pub fn counter_stack_object(g: &mut Game, spell: ObjId) {
    if g.zone_of(spell) != ZoneKind::Stack {
        return;
    }
    // A countered ability simply ceases (CR 701.5a); "can't be countered" is
    // a property of spells, read off the card only for actual cards.
    if g.has_flag(spell, ObjFlags::IS_ABILITY) {
        let owner = g.objects.owner[spell.idx()];
        g.move_to_zone(spell, ZoneKey::new(ZoneKind::Exile, owner));
        return;
    }
    if g.card(spell).cant_be_countered {
        return;
    }
    let owner = g.objects.owner[spell.idx()];
    g.set_ability_kind(spell, 0);
    g.set_x_value(spell, 0);
    // A countered Adventure goes to the graveyard as its main face
    // (CR 715.3d) — only a *resolving* Adventure earns the exile.
    let adventure_front = g.db.get(g.objects.card[spell.idx()]).adventure_from;
    let zone = if adventure_front.is_none() && g.has_flag(spell, ObjFlags::FLASHBACK) {
        ZoneKind::Exile
    } else {
        ZoneKind::Graveyard
    };
    g.move_to_zone(spell, ZoneKey::new(zone, owner));
    if let Some(front) = adventure_front {
        g.set_card(spell, front);
        g.clear_flag(spell, ObjFlags::FLASHBACK);
    }
}

/// Rebuild the ResolveCtx a suspended or resolving stack object implies.
fn ctx_for(g: &Game, obj: ObjId) -> ResolveCtx {
    ResolveCtx {
        source: obj,
        controller: g.controller(obj),
        targets: g.stack_targets(obj),
        x: g.objects.x_value[obj.idx()] as u32,
    }
}

/// Finish a fully resolved stack object: spells to the graveyard, abilities
/// out of existence (CR 608.2m).
fn finish_resolution(g: &mut Game, obj: ObjId) {
    if g.zone_of(obj) != ZoneKind::Stack {
        // The resolution already moved it ("end the turn" exiles the stack,
        // Ultima included) — nothing left to finish.
        return;
    }
    let owner = g.objects.owner[obj.idx()];
    let zone = if g.has_flag(obj, ObjFlags::IS_ABILITY) || g.has_flag(obj, ObjFlags::TOKEN) {
        // Abilities and spell copies cease to exist off the stack
        // (CR 608.2m, 707.10a) — parked in exile with a zero hash.
        ZoneKind::Exile
    } else {
        // A modal spell's mode stamp and an X spell's chosen X are
        // stack-lifetime state; a card in the graveyard must not remember
        // them or identical graveyards hash apart.
        g.set_ability_kind(obj, 0);
        g.set_x_value(obj, 0);
        if g.has_flag(obj, ObjFlags::FLASHBACK) {
            // Flashback: exile instead, and the mark stays — "exiled card
            // with flashback" is targetable state (CR 702.34a).
            ZoneKind::Exile
        } else {
            ZoneKind::Graveyard
        }
    };
    let caster = g.objects.controller[obj.idx()];
    g.move_to_zone(obj, ZoneKey::new(zone, owner));
    // A resolved Adventure reverts to its main face in exile and may be
    // played from there indefinitely (CR 715.3f).
    if zone == ZoneKind::Exile {
        if let Some(front) = g.db.get(g.objects.card[obj.idx()]).adventure_from {
            g.set_card(obj, front);
            g.clear_flag(obj, ObjFlags::FLASHBACK);
            mark_playable_from_exile(g, obj, caster);
            let v = g.objects.x_value[obj.idx()];
            g.set_x_value(obj, v | EXILE_ADVENTURE);
        }
    }
    g.set_passes(0);
    g.set_priority(g.active);
    state_based_actions(g);
}

/// Handle a resolution step's outcome: either finish, or suspend in place.
fn settle_resolution(g: &mut Game, obj: ObjId, r: crate::effect::Resolution) {
    match r {
        crate::effect::Resolution::Done => finish_resolution(g, obj),
        crate::effect::Resolution::NeedsChoice { player, stage } => {
            // The object stays on top of the stack; nothing else may resolve
            // until the pick is made. Priority moves to the chooser so a
            // harness driving both seats asks the right one.
            g.set_choice_pending(obj, player, stage);
            g.set_priority(player);
        }
    }
}

/// The stack object with a pick owed, if any. Usually the top — but an
/// object created *during* a suspended resolution (a spell copy made before
/// its retarget pick) legitimately sits above its suspended creator, and
/// the suspension still owns the game: nothing resolves until the pick is
/// made (CR 608.2's atomicity).
pub fn pending_choice(g: &Game) -> Option<(ObjId, PlayerId, u16)> {
    g.stack()
        .iter()
        .rev()
        .find_map(|&o| g.choice_pending(o).map(|(player, stage)| (o, player, stage)))
}

/// Apply a pick to the suspended object on top of the stack.
pub fn apply_pick(g: &mut Game, obj: ObjId, pick: crate::effect::Pick) {
    let Some((_, stage)) = g.choice_pending(obj) else {
        debug_assert!(false, "pick applied with no choice pending");
        return;
    };
    g.clear_choice(obj);

    // Ward picks are handled by the rules, not a card behavior: the ward
    // ability object shares its card with the warded permanent, whose own
    // choice stages must not be confused with this one.
    if g.has_flag(obj, ObjFlags::IS_ABILITY) && g.objects.ability_kind[obj.idx()] == WARD_KIND {
        if let Some(spell) = g.stack_targets(obj).first().and_then(|t| t.object()) {
            match pick {
                crate::effect::Pick::Decline => counter_stack_object(g, spell),
                crate::effect::Pick::Index(i) => {
                    let payer = g.controller(spell);
                    let x = g.objects.x_value[obj.idx()];
                    if x >= 1000 {
                        lose_life(g, payer, (x - 1000) as i32);
                    } else {
                        let options = crate::movegen::mana_options(g, payer);
                        let mut cost = crate::mana::ManaCost::FREE;
                        cost.generic = x.min(u8::MAX as u16) as u8;
                        let payments = crate::mana::ManaSolver::payments(&options, &cost, 4);
                        if let Some(payment) = payments.get(i as usize) {
                            let mut pool = g.players[payer.idx()].pool;
                            crate::movegen::pay_taps(g, payment, &mut pool);
                            let paid = pool.try_spend(&cost);
                            debug_assert!(paid, "offered an unpayable ward ransom");
                            g.set_pool(payer, pool);
                        }
                    }
                }
                crate::effect::Pick::Object(_) => {}
            }
        }
        finish_resolution(g, obj);
        return;
    }

    let card = g.objects.card[obj.idx()];
    let behavior = g.db.get(card).behavior;
    let ctx = ctx_for(g, obj);
    let registry = g.behaviors.clone();
    if let Some(b) = registry.get(behavior) {
        let r = b.resume(g, &ctx, stage, pick);
        settle_resolution(g, obj, r);
    } else {
        debug_assert!(false, "suspended object has no behavior");
        finish_resolution(g, obj);
    }
}

/// Resolve a triggered or activated ability object off the top of the stack.
fn resolve_ability(g: &mut Game, ability: ObjId) {
    let raw_kind = g.objects.ability_kind[ability.idx()];
    let source = g.objects.ability_source[ability.idx()];
    let card = g.objects.card[ability.idx()];
    let behavior = g.db.get(card).behavior;
    let ctx = ctx_for(g, ability);

    let r = if raw_kind == WARD_KIND {
        // Ward resolving: the targeting spell's controller pays or it dies.
        let spell = g.stack_targets(ability).first().and_then(|t| t.object());
        match spell {
            Some(sp) if g.zone_of(sp) == ZoneKind::Stack && !g.card(sp).cant_be_countered => {
                let payer = g.controller(sp);
                // No way to pay: countered outright, no decision to offer.
                if ward_picks(g, ability).len() <= 1 {
                    counter_stack_object(g, sp);
                    crate::effect::Resolution::Done
                } else {
                    crate::effect::Resolution::NeedsChoice { player: payer, stage: 0 }
                }
            }
            _ => crate::effect::Resolution::Done,
        }
    } else if raw_kind == DELAYED_RETURN_KIND {
        if g.on_battlefield(source) {
            g.clear_flag(source, ObjFlags::RETURN_AT_END_STEP);
            let owner = g.objects.owner[source.idx()];
            if g.has_flag(source, ObjFlags::TOKEN) {
                g.move_to_zone(source, ZoneKey::new(ZoneKind::Exile, owner));
            } else {
                g.move_to_zone(source, ZoneKey::new(ZoneKind::Hand, owner));
            }
        }
        crate::effect::Resolution::Done
    } else if raw_kind == DELAYED_SAC_KIND {
        if g.on_battlefield(source) {
            g.clear_flag(source, ObjFlags::SAC_AT_END_STEP);
            g.clear_flag(source, ObjFlags::SAC_AT_UPKEEP);
            sacrifice_permanent(g, source);
        }
        crate::effect::Resolution::Done
    } else if raw_kind == CAST_WATCH_KIND {
        match g.behaviors.clone().get(behavior) {
            Some(b) => b.resolve_cast_watch_staged(g, &ctx),
            None => crate::effect::Resolution::Done,
        }
    } else if raw_kind == DELAYED_UNATTACH_KIND {
        if g.on_battlefield(source) {
            g.clear_flag(source, ObjFlags::UNATTACH_AT_END_STEP);
            let a = g.objects.attached_to[source.idx()];
            // x_value 1: only "if it's attached to a creature you control"
            // (you = the trigger's controller, re-checked on resolution per
            // CR 603.4). x_value 0: unattach wherever it sits.
            let ok = if g.objects.x_value[ability.idx()] == 1 {
                let who = g.objects.controller[ability.idx()];
                a.is_some() && g.on_battlefield(a) && g.controller(a) == who
            } else {
                a.is_some()
            };
            if ok {
                g.set_attached_to(source, ObjId::NONE);
            }
        }
        crate::effect::Resolution::Done
    } else if raw_kind == CREW_KIND {
        // Crew resolving: the Vehicle becomes an artifact creature for the
        // turn — if it is still around (CR 702.121b).
        if g.on_battlefield(source) {
            g.add_flag(source, ObjFlags::ANIMATED);
        }
        crate::effect::Resolution::Done
    } else if raw_kind >= GRAVE_ACTIVATED_BASE {
        let index = (raw_kind - GRAVE_ACTIVATED_BASE) as usize;
        if let Some(b) = g.behaviors.clone().get(behavior) {
            b.resolve_graveyard_activated(g, index, source, &ctx);
        }
        crate::effect::Resolution::Done
    } else if raw_kind >= HAND_ACTIVATED_BASE {
        let index = (raw_kind - HAND_ACTIVATED_BASE) as usize;
        match g.behaviors.clone().get(behavior) {
            Some(b) => b.resolve_hand_activated_staged(g, index, source, &ctx),
            None => crate::effect::Resolution::Done,
        }
    } else if raw_kind >= ACTIVATED_BASE {
        let index = (raw_kind - ACTIVATED_BASE) as usize;
        match g.behaviors.clone().get(behavior) {
            Some(b) => b.resolve_activated_staged(g, index, source, &ctx),
            None => crate::effect::Resolution::Done,
        }
    } else {
        // Low five bits are the kind; the bits above them the same-kind
        // instance number.
        match (TriggerKind::from_u8(raw_kind & 0x1F), g.behaviors.clone().get(behavior)) {
            (Some(kind), Some(b)) => b.resolve_trigger_staged(g, kind, source, &ctx),
            _ => crate::effect::Resolution::Done,
        }
    };
    settle_resolution(g, ability, r);
}

pub fn destroy_permanent(g: &mut Game, o: ObjId) {
    // Derived, not raw: statically granted indestructibility (Cloud armed
    // on his turn, Hydaelyn's blessing) protects too.
    if derived_keywords(g, o).has(Keywords::INDESTRUCTIBLE) {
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

/// Whether an object has a subtype, printed or granted (CR 613, layer 4).
pub fn has_subtype_derived(g: &Game, o: ObjId, name: &str) -> bool {
    let Some(id) = g.db.find_subtype(name) else {
        return false;
    };
    // A blighted land loses all land types (Ultima's blight counter); lands
    // carry no other subtype class, so the blanket answer is exact.
    if g.card(o).types.has(crate::card::TypeSet::LAND)
        && crate::card::Keywords(g.objects.counter_keywords[o.idx()])
            .has(Keywords::BLIGHT)
    {
        return false;
    }
    // Object-level type modification (copy exceptions, "becomes a Mutant in
    // addition to its other types") sits between printed and granted.
    let ov = g.objects.subtype_override[o.idx()];
    if ov != 0 && ov - 1 == id.0 {
        return true;
    }
    let printed_replaced =
        ov != 0 && g.has_flag(o, ObjFlags::SUBTYPE_REPLACES);
    if !printed_replaced && g.card(o).subtypes.contains(&id) {
        return true;
    }
    if g.profile.has_custom_behavior {
        for other in g.battlefield() {
            if let Some(b) = g.behaviors.get(g.card(*other).behavior) {
                if b.granted_subtypes(g, *other, o).contains(&id) {
                    return true;
                }
            }
        }
    }
    false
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
            if !g.is_creature(o) {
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

        // Legend rule (CR 704.5j): a player controlling two or more legendary
        // permanents — statically impossible when the pool holds none, so the
        // scan is gated on the match profile.
        // permanents with the same name keeps one and the rest go to the
        // graveyard.
        //
        // Which one to keep is the controller's choice. When the duplicates are
        // interchangeable — same card, same counters, damage, and attachments —
        // there is no choice to make and keeping any of them is exactly correct.
        // When they genuinely differ, this keeps the most recently seen one; see
        // the module docs for why that case is not yet a search branch.
        for p in [PlayerId::P0, PlayerId::P1] {
            if !g.profile.has_legendary {
                break;
            }
            let legends: Vec<ObjId> = g
                .permanents_of(p)
                .filter(|&o| g.card(o).supertypes.has(crate::card::SuperTypes::LEGENDARY))
                .collect();
            let mut doomed: Vec<ObjId> = Vec::new();
            for (i, &a) in legends.iter().enumerate() {
                for &b in &legends[i + 1..] {
                    if g.card(a).name == g.card(b).name && !doomed.contains(&a) {
                        doomed.push(a);
                    }
                }
            }
            for o in doomed {
                move_to_graveyard(g, o);
                changed = true;
            }
        }

        // Sagas with their final chapter done are sacrificed (CR 714.4),
        // once no chapter ability of theirs is still pending or on the stack.
        if g.profile.has_custom_behavior {
            let sagas: Vec<(ObjId, u8)> = g
                .battlefield()
                .iter()
                .filter_map(|&o| {
                    g.behaviors
                        .get(g.card(o).behavior)
                        .map(|b| (o, b.saga_chapters()))
                        .filter(|(_, n)| *n > 0)
                })
                .collect();
            for (saga, chapters) in sagas {
                if g.objects.x_value[saga.idx()] < chapters as u16 {
                    continue;
                }
                let chapter_pending = (0..g.objects.card.len()).any(|i| {
                    let o = ObjId(i as u16);
                    g.has_flag(o, ObjFlags::IS_ABILITY)
                        && g.objects.ability_source[i] == saga
                        && g.objects.ability_kind[i] < TRIGGER_ENCODING_LIMIT
                        && g.objects.ability_kind[i] & 0x1F == TriggerKind::Chapter as u8
                        && matches!(
                            g.zone_of(o),
                            ZoneKind::Stack | ZoneKind::PendingTrigger
                        )
                });
                if !chapter_pending {
                    sacrifice_permanent(g, saga);
                    changed = true;
                }
            }
        }

        // Auras and Equipment attached to something that is gone. Gated: a pool
        // with nothing that attaches cannot orphan anything. (`attached_to` is
        // also reused as combat bookkeeping for blockers, but that is cleared
        // at end of combat and never dangles across an SBA check... except
        // mid-combat, where the attacker a blocker points at may have died —
        // which is exactly why the blocking case is excluded below.)
        let orphaned: Vec<ObjId> = if !g.profile.has_attachments {
            Vec::new()
        } else {
            g
            .battlefield()
            .iter()
            .copied()
            .filter(|&o| {
                let a = g.objects.attached_to[o.idx()];
                if !a.is_some() || g.has_flag(o, ObjFlags::BLOCKING) {
                    return false;
                }
                if !g.on_battlefield(a) {
                    return true;
                }
                // Still there: is the attachment legal? Auras ask their
                // behavior ("enchant artifact or creature" differs from
                // "enchant creature"); Equipment needs a creature
                // (a Vehicle whose animation ended orphans it, CR 704.5q).
                if g.card(o).types.has(TypeSet::ENCHANTMENT) {
                    !g.behaviors
                        .get(g.card(o).behavior)
                        .is_some_and(|b| b.enchant_legal(g, o, a))
                } else {
                    !g.is_creature(a)
                }
            })
            .collect()
        };
        for o in orphaned {
            if g.card(o).types.has(TypeSet::ENCHANTMENT) {
                move_to_graveyard(g, o); // Aura with nothing to enchant.
            } else {
                g.set_attached_to(o, ObjId::NONE); // Equipment simply unattaches.
            }
            changed = true;
        }

        // Cards exiled "until <the linked permanent> leaves the battlefield"
        // (White Auracite) come home the moment the link breaks (CR 610.3).
        // The return is an entry: timestamped, summoning-sick, ETB triggers.
        if g.profile.has_custom_behavior {
            let returning: Vec<ObjId> = [PlayerId::P0, PlayerId::P1]
                .iter()
                .flat_map(|&p| g.zone(ZoneKind::Exile, p).iter().copied())
                .filter(|&o| {
                    // Spent ability objects and dead tokens park in exile
                    // with arbitrary x_value; only real cards carry the bit.
                    // The link must also EXIST and be off the battlefield:
                    // a card countered off the stack can carry a stale
                    // x_value, but never a stale exile-link too (leaving the
                    // battlefield strips both, and the exiler sets both).
                    !g.has_flag(o, ObjFlags::IS_ABILITY)
                        && !g.has_flag(o, ObjFlags::TOKEN)
                        && g.objects.x_value[o.idx()] & EXILE_RETURN_ON_LEAVE != 0
                        && {
                            let link = g.objects.attached_to[o.idx()];
                            link.is_some() && !g.on_battlefield(link)
                        }
                })
                .collect();
            for o in returning {
                let owner = g.objects.owner[o.idx()];
                g.set_x_value(o, 0);
                g.set_attached_to(o, ObjId::NONE);
                g.move_to_zone(o, ZoneKey::new(ZoneKind::Battlefield, owner));
                g.set_controller(o, owner);
                let ts = g.next_timestamp();
                g.set_obj_timestamp(o, ts);
                g.add_flag(o, ObjFlags::SUMMONING_SICK);
                on_permanent_entered(g, o);
                changed = true;
            }

            // Behavior-side state checks (Zenos's leave-watch on his
            // chosen friend), part of the same fixed point.
            let checked: Vec<ObjId> = g.battlefield().to_vec();
            let registry = g.behaviors.clone();
            for o in checked {
                if !g.on_battlefield(o) {
                    continue;
                }
                if let Some(b) = registry.get(g.card(o).behavior) {
                    if b.battlefield_state_check(g, o) {
                        changed = true;
                    }
                }
            }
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
    if ak.has(Keywords::UNBLOCKABLE) {
        return false;
    }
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
    // "Can attack as though it didn't have defender" is the card's own call.
    let defender_stops = derived_keywords(g, o).has(Keywords::DEFENDER)
        && !g
            .behaviors
            .get(g.card(o).behavior)
            .map_or(false, |b| b.attacks_despite_defender(g, o));
    g.on_battlefield(o)
        && g.is_creature(o)
        && !g.has_flag(o, ObjFlags::TAPPED)
        && !defender_stops
        && (!g.has_flag(o, ObjFlags::SUMMONING_SICK)
            || derived_keywords(g, o).has(Keywords::HASTE))
}

/// Number of blockers an attacker requires, from menace and similar.
pub fn min_blockers(g: &Game, attacker: ObjId) -> usize {
    let base = if derived_keywords(g, attacker).has(Keywords::MENACE) {
        2
    } else {
        1
    };
    // "Can't be blocked except by three or more creatures" (Relentless
    // X-ATM092) — behavior-side floor, combined with menace by maximum.
    let floor = g
        .behaviors
        .get(g.card(attacker).behavior)
        .map_or(1, |b| b.blockers_required(g, attacker));
    base.max(floor)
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
        source: ObjId,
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
        let mut blockers: Vec<ObjId> = g
            .battlefield()
            .iter()
            .copied()
            .filter(|&b| {
                g.has_flag(b, ObjFlags::BLOCKING) && g.objects.attached_to[b.idx()] == a
            })
            .collect();
        // Damage is assigned in the order the attacking player chose
        // (CR 509.2). `combat_order` is 1-based; 0 means no order was needed
        // because the blockers are interchangeable.
        blockers.sort_by_key(|&b| g.objects.combat_order[b.idx()]);

        if blockers.is_empty() {
            if g.has_flag(a, ObjFlags::WAS_BLOCKED) {
                // Blocked but all blockers removed: deals no damage unless it
                // has trample (CR 510.1a).
                if !ak.has(Keywords::TRAMPLE) {
                    continue;
                }
            }
            hits.push(Hit {
                source: a,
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
                source: a,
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
                source: a,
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
                source: b,
                target: Some(a),
                player: None,
                amount: power,
                deathtouch: bk.has(Keywords::DEATHTOUCH),
                lifelink_to: bk.has(Keywords::LIFELINK).then_some(g.controller(b)),
            });
        }
    }

    for h in hits {
        // Damage actually dealt by this hit, for lifelink (CR 702.15a).
        let mut dealt = 0i32;
        if let Some(t) = h.target {
            // "Prevent all combat damage that would be dealt to ..." — the
            // whole hit evaporates, including its lifelink (no damage was
            // dealt, CR 702.15a).
            if g.profile.has_custom_behavior
                && g.behaviors
                    .clone()
                    .get(g.card(t).behavior)
                    .map_or(false, |b| b.combat_damage_immune())
            {
                continue;
            }
            let (vo, _, amt) = replace_damage(g, h.source, Some(t), None, h.amount as i32);
            if let Some(v) = vo {
                if g.on_battlefield(v) && amt > 0 {
                    g.add_damage(v, amt as u16);
                    if h.deathtouch {
                        g.add_flag(v, ObjFlags::DEALT_DEATHTOUCH);
                    }
                    on_damage_dealt(g, v);
                    dealt += amt;
                }
            }
        }
        if let Some(p) = h.player {
            let (vo, vp, amt) = replace_damage(g, h.source, None, Some(p), h.amount as i32);
            if let Some(v) = vo {
                // Redirected onto a permanent instead of the player.
                if g.on_battlefield(v) && amt > 0 {
                    g.add_damage(v, amt as u16);
                    if h.deathtouch {
                        g.add_flag(v, ObjFlags::DEALT_DEATHTOUCH);
                    }
                    on_damage_dealt(g, v);
                    dealt += amt;
                }
            }
            if let Some(p) = vp {
                lose_life(g, p, amt);
                dealt += amt;
                // "If a player was dealt 6 or more combat damage this turn"
                // (Sidequest: Play Blitzball) — tracked per victim.
                if amt > 0 {
                    let taken = g.players[p.idx()]
                        .combat_damage_taken_this_turn
                        .saturating_add(amt.clamp(0, 255) as u8);
                    g.set_combat_damage_taken_this_turn(p, taken);
                }
                // "An opponent was dealt combat damage by a legendary
                // creature this turn" (Blitzball).
                if amt > 0
                    && g.card(h.source).supertypes.has(crate::card::SuperTypes::LEGENDARY)
                {
                    g.set_legendary_damaged_this_turn(p, true);
                }
                // "Whenever a creature you control deals combat damage to a
                // player" watchers, with the dealer's identity for "this
                // creature"-scoped versions on equipment.
                if amt > 0 && g.profile.has_custom_behavior {
                    let dealer_controller = g.objects.controller[h.source.idx()];
                    let watchers: Vec<ObjId> = g.permanents_of(dealer_controller).collect();
                    for w in watchers {
                        let queued =
                            queue_trigger(g, w, TriggerKind::CombatDamageToPlayer, Some(h.source.0));
                        // The damage amount rides the trigger's combat_order
                        // column ("mana value less than or equal to that
                        // damage" riders, Buster Sword) — x already carries
                        // the dealer's identity.
                        for a in queued {
                            g.set_combat_order(a, amt.min(u8::MAX as i32) as u8);
                        }
                    }
                }
            }
        }
        // "Whenever this creature deals damage" watchers on the source
        // itself (Cecil, Dark Knight's Darkness), with the amount actually
        // dealt by this hit riding the payload.
        if dealt > 0 && g.profile.has_custom_behavior {
            queue_trigger(
                g,
                h.source,
                TriggerKind::DealtDamage,
                Some(dealt.clamp(0, u16::MAX as i32) as u16),
            );
        }
        if let Some(p) = h.lifelink_to {
            gain_life(g, p, dealt.max(0));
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
        // Damage assignment orders are per-combat state. Left uncleared, a
        // creature that blocked once kept its number forever: the next combat's
        // ordering check saw a nonzero order, silently skipped the mandatory
        // choice, and sorted damage by stale values.
        g.set_combat_order(o, 0);
    }
}

// --------------------------------------------------------------- the stack

/// Resolve the top object of the stack.
pub fn resolve_top(g: &mut Game) {
    let Some(&top) = g.stack().last() else {
        return;
    };
    if g.has_flag(top, ObjFlags::IS_ABILITY) {
        // `settle_resolution` inside handles priority: back to the active
        // player when done, to the chooser when suspended.
        resolve_ability(g, top);
        return;
    }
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
        x: g.objects.x_value[top.idx()] as u32,
    };

    let registry = g.behaviors.clone();
    if is_permanent {
        let owner = g.objects.owner[top.idx()];
        // An Aura resolves attached to its target (CR 303.4). If the target
        // is gone or illegal by now, the Aura doesn't resolve: straight to
        // its owner's graveyard (CR 608.3b... the fizzle rule for Auras).
        let enchant_target = if registry.get(behavior).is_some_and(|b| b.enchants()) {
            let t = ctx.targets.first().and_then(|t| t.object());
            match t {
                Some(a)
                    if g.on_battlefield(a)
                        && registry
                            .get(behavior)
                            .is_some_and(|b| b.enchant_legal(g, top, a)) =>
                {
                    Some(a)
                }
                _ => {
                    g.set_ability_kind(top, 0);
                    g.set_x_value(top, 0);
                    g.move_to_zone(top, ZoneKey::new(ZoneKind::Graveyard, owner));
                    g.set_passes(0);
                    g.set_priority(g.active);
                    state_based_actions(g);
                    return;
                }
            }
        } else {
            None
        };
        // Mode and X stamps do not survive the stack. Cleared before entry so
        // saga bookkeeping (which reuses x_value for lore) starts clean.
        g.set_ability_kind(top, 0);
        g.set_x_value(top, 0);
        let m0 = g.objects.turn_marks[top.idx()];
        let finality = m0 & MARK_FINALITY_ON_ENTER != 0;
        let haste = m0 & MARK_HASTE_ON_ENTER != 0;
        let plus = m0 & MARK_PLUS_ON_ENTER != 0;
        if finality || haste || plus {
            g.set_turn_marks(
                top,
                m0 & !(MARK_FINALITY_ON_ENTER | MARK_HASTE_ON_ENTER | MARK_PLUS_ON_ENTER),
            );
        }
        g.move_to_zone(top, ZoneKey::new(ZoneKind::Battlefield, owner));
        if finality {
            g.add_counter_keywords(top, Keywords::EXILES_WHEN_DYING);
        }
        if haste {
            g.grant_keywords_until_eot(top, Keywords::HASTE);
        }
        if plus {
            // "Enters with additional +1/+1 counters" — through the
            // replacement funnel, so doublers apply. combat_order carries a
            // count above one (Torgal's per-Dog/Wolf bonus); zero means the
            // legacy single counter.
            let n = (g.objects.combat_order[top.idx()] as i16).max(1);
            g.set_combat_order(top, 0);
            put_plus_counters(g, top, n);
        }
        g.set_controller(top, controller);
        // Every permanent gets the marker: a Vehicle that entered this turn
        // and is crewed later today is a creature that has not been under its
        // controller's control since the turn began (CR 302.6). Non-creatures
        // never consult the flag, so it is free for them.
        g.add_flag(top, ObjFlags::SUMMONING_SICK);
        if g.card(top).enters_tapped {
            g.add_flag(top, ObjFlags::TAPPED);
        }
        let ts = g.next_timestamp();
        g.set_obj_timestamp(top, ts);
        if let Some(a) = enchant_target {
            g.set_attached_to(top, a);
        }
        on_permanent_entered(g, top);
    } else {
        let r = match registry.get(behavior) {
            Some(b) => b.resolve_staged(g, &ctx),
            None => crate::effect::Resolution::Done,
        };
        settle_resolution(g, top, r);
        return;
    }

    // Resolving anything resets the pass count: players get priority again.
    g.set_passes(0);
    g.set_priority(g.active);
    state_based_actions(g);
}

/// Maximum hand size (CR 402.2). A card that changes it would override this per
/// player; nothing in scope does yet.
pub const MAX_HAND_SIZE: usize = 7;

/// Whether the active player must still discard during cleanup (CR 514.1).
pub fn must_discard(g: &Game) -> bool {
    g.step == Step::Cleanup && g.hand(g.active).len() > MAX_HAND_SIZE
}

// ------------------------------------------------------------ turn structure

/// Perform the automatic parts of entering a step.
fn begin_step(g: &mut Game) {
    match g.step {
        Step::PreCombatMain => {
            // "At the beginning of your first main phase" watchers
            // (Sidequest: Raise a Chocobo).
            if g.profile.has_custom_behavior {
                let ap = g.active;
                let watchers: Vec<ObjId> = g.permanents_of(ap).collect();
                for w in watchers {
                    queue_trigger(g, w, TriggerKind::FirstMain, None);
                }
            }
        }
        Step::BeginCombat => {
            let n = g.combats_this_turn;
            g.set_combats_this_turn(n.saturating_add(1));
            g.set_attackers_declared(false);
            g.set_blockers_declared(false);
            // "At the beginning of combat on your turn" (CR 507.1) — offered
            // to the active player's permanents, mirroring upkeep.
            if g.profile.has_custom_behavior {
                let objs: Vec<ObjId> = g.permanents_of(g.active).collect();
                for o in objs {
                    queue_trigger(g, o, TriggerKind::BeginCombat, None);
                }
            }
        }
        Step::Untap => {
            // Turn boundary: per-turn marks and life-gained counters reset
            // for everyone, not just the active player. The playable-from-
            // exile bit survives — "until your next end step" can cross the
            // boundary — and expires at its owner's end step below.
            for i in 0..g.objects.len() {
                let o = ObjId(i as u16);
                let m = g.objects.turn_marks[i];
                g.set_turn_marks(o, m & MARK_PLAYABLE_EXILE);
            }
            for p in [PlayerId::P0, PlayerId::P1] {
                g.set_life_gained_this_turn(p, 0);
                g.set_flipped_coins_this_turn(p, false);
                g.set_legendary_damaged_this_turn(p, false);
                g.set_cards_drawn_this_turn(p, 0);
                g.set_combat_damage_taken_this_turn(p, 0);
                g.set_creatures_lost_this_turn(p, 0);
                g.set_legendary_casts_this_turn(p, 0);
                g.set_creature_damage_shield(p, false);
            }
            g.set_creatures_died_this_turn(0);
            g.set_combats_this_turn(0);
            g.set_end_steps_this_turn(0);
            g.set_extra_combats(0);
            g.set_extra_end_steps(0);
            let ap = g.active;
            // Stagger expires as its owner's next turn begins: the marked
            // player is always the staggerer's opponent in two players.
            g.set_damage_doubled(ap.opponent(), false);
            let objs: Vec<ObjId> = g.permanents_of(ap).collect();
            let registry = g.behaviors.clone();
            for o in objs {
                // "Doesn't untap during its controller's untap step" — any
                // battlefield watcher may veto (Sleep Magic).
                let vetoed = g.profile.has_custom_behavior
                    && g.battlefield().iter().any(|&w| {
                        registry
                            .get(g.card(w).behavior)
                            .is_some_and(|b| b.prevents_untap(g, w, o))
                    });
                if !vetoed {
                    // Through the stun-aware path: a stunned permanent spends
                    // a counter instead of untapping (CR 703.4m).
                    untap(g, o);
                }
                g.clear_flag(o, ObjFlags::SUMMONING_SICK);
                g.clear_flag(o, ObjFlags::ATTACKED_THIS_TURN);
            }
            g.set_lands_played(ap, 0);
        }
        Step::Upkeep => {
            // Every permanent on the battlefield can have an upkeep trigger, not
            // just the active player's; the trigger condition is "at the
            // beginning of your upkeep", which each controller checks.
            let objs: Vec<ObjId> = g.permanents_of(g.active).collect();
            for o in objs {
                queue_trigger(g, o, TriggerKind::Upkeep, None);
            }
            // "Sacrifice it at the beginning of the next upkeep" — whoever's
            // upkeep comes first (CR 603.7a), as a real stack trigger.
            let doomed: Vec<ObjId> = g
                .battlefield()
                .iter()
                .copied()
                .filter(|&o| g.has_flag(o, ObjFlags::SAC_AT_UPKEEP))
                .collect();
            for o in doomed {
                let controller = g.objects.controller[o.idx()];
                let card = g.objects.card[o.idx()];
                let ability = g.create_object(
                    card,
                    controller,
                    ZoneKey::new(ZoneKind::PendingTrigger, controller),
                    true,
                );
                g.add_flag(ability, ObjFlags::IS_ABILITY);
                g.set_ability_kind(ability, DELAYED_SAC_KIND);
                g.set_ability_source(ability, o);
            }
        }
        Step::Draw => {
            // Sagas add a lore counter after their controller's draw step
            // begins (CR 714.3b), each queuing its next chapter.
            if g.profile.has_custom_behavior {
                let sagas: Vec<(ObjId, u8)> = g
                    .permanents_of(g.active)
                    .filter_map(|o| {
                        g.behaviors
                            .get(g.card(o).behavior)
                            .map(|b| (o, b.saga_chapters()))
                            .filter(|(_, n)| *n > 0)
                    })
                    .collect();
                for (saga, chapters) in sagas {
                    let lore = g.objects.x_value[saga.idx()] + 1;
                    g.set_x_value(saga, lore);
                    if lore <= chapters as u16 {
                        queue_trigger(g, saga, TriggerKind::Chapter, Some(lore));
                    }
                }
            }
            // The player who takes the first turn skips their first draw
            // (CR 103.7a) — *whoever* that is. This was hardcoded to P0, which
            // handed P0 every decking race in both orientations: under
            // non-attacking policies, every "win rate" measured was really this
            // bug plus draw-order arithmetic.
            if g.turn != 1 {
                let ap = g.active;
                draw_card(g, ap);
            }
        }
        Step::FirstStrikeDamage => {
            // Only a real step when something in combat has first or double
            // strike (CR 510.4). Players receive priority afterwards, before the
            // regular damage step, which is why this cannot be folded into one
            // pass.
            combat_damage(g, true);
            state_based_actions(g);
        }
        Step::CombatDamage => {
            combat_damage(g, false);
            state_based_actions(g);
        }
        Step::EndCombat => {
            end_combat(g);
            // "At end of combat on your turn" watchers (Sidequest: Play
            // Blitzball's transform check).
            if g.profile.has_custom_behavior {
                let ap = g.active;
                let watchers: Vec<ObjId> = g.permanents_of(ap).collect();
                for w in watchers {
                    queue_trigger(g, w, TriggerKind::EndCombat, None);
                }
            }
        }
        Step::EndStep => {
            let n = g.end_steps_this_turn;
            g.set_end_steps_this_turn(n.saturating_add(1));
            // "Until your next end step" grants expire as the granting
            // player's end step begins.
            for i in 0..g.objects.len() {
                let o = ObjId(i as u16);
                let m = g.objects.turn_marks[i];
                if m & MARK_PLAYABLE_EXILE != 0
                    && g.objects.controller[i] == g.active
                    && g.objects.x_value[i] & EXILE_ADVENTURE == 0
                {
                    g.set_turn_marks(o, m & !MARK_PLAYABLE_EXILE);
                }
            }
            let objs: Vec<ObjId> = g.battlefield().to_vec();
            for o in objs {
                queue_trigger(g, o, TriggerKind::EndStep, None);
                // Delayed one-shots fire at the *next* end step, whoever's
                // turn it is (CR 603.7a) — as real triggers, not culls.
                for (flag, kind) in [
                    (ObjFlags::SAC_AT_END_STEP, DELAYED_SAC_KIND),
                    (ObjFlags::RETURN_AT_END_STEP, DELAYED_RETURN_KIND),
                    (ObjFlags::UNATTACH_AT_END_STEP, DELAYED_UNATTACH_KIND),
                ] {
                    if g.has_flag(o, flag) {
                        let controller = g.objects.controller[o.idx()];
                        let card = g.objects.card[o.idx()];
                        let ability = g.create_object(
                            card,
                            controller,
                            ZoneKey::new(ZoneKind::PendingTrigger, controller),
                            true,
                        );
                        g.add_flag(ability, ObjFlags::IS_ABILITY);
                        g.set_ability_kind(ability, kind);
                        g.set_ability_source(ability, o);
                    }
                }
            }
        }
        Step::Cleanup => {
            // Damage wears off and until-end-of-turn effects end (CR 514.2).
            // Discarding to hand size happens first (CR 514.1) and is a real
            // choice, so it is generated as an action rather than done here; by
            // the time cleanup's automatic part runs, the hand is already legal.
            let objs: Vec<ObjId> = g.battlefield().to_vec();
            let registry = g.behaviors.clone();
            for o in objs {
                // "Damage isn't removed from this creature during cleanup
                // steps" (Ancient Adamantoise).
                let keeps = g.profile.has_custom_behavior
                    && registry
                        .get(g.card(o).behavior)
                        .is_some_and(|b| b.keeps_damage_at_cleanup());
                if !keeps {
                    g.set_damage(o, 0);
                }
                g.clear_flag(o, ObjFlags::DEALT_DEATHTOUCH);
            }
            g.clear_eot_effects();
            // Floating "when you next cast ... this turn" watchers and
            // "when <it> dies this turn" death watchers expire with the
            // turn (CR 603.7a): ceased like resolved abilities.
            for p in [PlayerId::P0, PlayerId::P1] {
                let watchers: Vec<ObjId> = g.zone(ZoneKind::Command, p).to_vec();
                for w in watchers {
                    let k = g.objects.ability_kind[w.idx()];
                    if k == CAST_WATCH_KIND || k == DEATH_WATCH_KIND {
                        let owner = g.objects.owner[w.idx()];
                        g.move_to_zone(w, ZoneKey::new(ZoneKind::Exile, owner));
                    }
                }
            }
            // "Gain control ... until end of turn" ends now (CR 514.2):
            // control reverts to the owner — with no permanent control
            // effects in the pool, ending every until-EOT effect leaves
            // layer 2 empty (CR 613.7). The revert is a real control-change
            // event: it can queue triggers (Zidane's Treasure), which open a
            // cleanup priority round below (CR 514.3a).
            let stolen: Vec<ObjId> = g
                .battlefield()
                .iter()
                .copied()
                .filter(|&o| g.has_flag(o, ObjFlags::CONTROL_UNTIL_EOT))
                .collect();
            for o in stolen {
                g.clear_flag(o, ObjFlags::CONTROL_UNTIL_EOT);
                let owner = g.objects.owner[o.idx()];
                gain_control(g, o, owner, false);
            }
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

/// Attackers whose blockers still need a damage assignment order (CR 509.2).
///
/// Only attackers with two or more blockers that are *not* interchangeable need
/// one: if every blocker is in the same equivalence class, every order produces
/// the same result and forcing a choice would just multiply the branching factor
/// for nothing.
pub fn attackers_needing_block_order(g: &Game) -> Vec<ObjId> {
    let mut out = Vec::new();
    for &a in g.battlefield() {
        if !g.has_flag(a, ObjFlags::ATTACKING) {
            continue;
        }
        let blockers: Vec<ObjId> = g
            .battlefield()
            .iter()
            .copied()
            .filter(|&b| g.has_flag(b, ObjFlags::BLOCKING) && g.objects.attached_to[b.idx()] == a)
            .collect();
        if blockers.len() < 2 {
            continue;
        }
        if blockers.iter().any(|&b| g.objects.combat_order[b.idx()] != 0) {
            continue; // Already ordered.
        }
        let first = crate::movegen::class_key(g, blockers[0]);
        if blockers
            .iter()
            .any(|&b| crate::movegen::class_key(g, b) != first)
        {
            out.push(a);
        }
    }
    out
}

/// Blockers assigned to one attacker.
pub fn blockers_of(g: &Game, attacker: ObjId) -> Vec<ObjId> {
    g.battlefield()
        .iter()
        .copied()
        .filter(|&b| g.has_flag(b, ObjFlags::BLOCKING) && g.objects.attached_to[b.idx()] == attacker)
        .collect()
}

/// Whether any creature in combat has first or double strike (CR 510.4).
pub fn has_first_strikers(g: &Game) -> bool {
    g.battlefield().iter().any(|&o| {
        (g.has_flag(o, ObjFlags::ATTACKING) || g.has_flag(o, ObjFlags::BLOCKING)) && {
            let k = derived_keywords(g, o);
            k.has(Keywords::FIRST_STRIKE) || k.has(Keywords::DOUBLE_STRIKE)
        }
    })
}

/// Advance to the next step, or to the next turn after cleanup.
fn advance_step(g: &mut Game) {
    // Owed extra phases splice in before the normal successor (CR 500.7):
    // an additional combat after end of combat, an additional end step
    // after the end step.
    if g.step == Step::EndCombat && g.extra_combats > 0 {
        let n = g.extra_combats;
        g.set_extra_combats(n - 1);
        g.set_step(Step::BeginCombat);
        begin_step(g);
        return;
    }
    if g.step == Step::EndStep && g.extra_end_steps > 0 {
        let n = g.extra_end_steps;
        g.set_extra_end_steps(n - 1);
        g.set_step(Step::EndStep);
        begin_step(g);
        return;
    }
    match g.step.next() {
        Some(mut next) => {
            // The first-strike damage step only exists if a creature in combat
            // has first or double strike; otherwise it is skipped entirely.
            if next == Step::FirstStrikeDamage && !has_first_strikers(g) {
                next = Step::CombatDamage;
            }
            g.set_step(next);
            begin_step(g);
        }
        None => {
            // An extra turn (Ultimecia's Time Compression) keeps the same
            // active player for the next turn.
            let next_player = if g.extra_turns > 0 {
                g.set_extra_turns(g.extra_turns - 1);
                g.active
            } else {
                g.active.opponent()
            };
            let turn = g.turn + 1;
            g.set_turn(turn);
            g.set_active(next_player);
            g.set_step(Step::Untap);
            begin_step(g);
        }
    }
}

/// State-based actions after a step advance, but only for the steps whose
/// turn-based actions can actually change SBA-relevant state. The combat damage
/// arms run SBA themselves inside `begin_step`; untapping, upkeep, and the
/// mains cannot kill anything or lose anyone the game. Draw can set the
/// drew-from-empty flag and cleanup ends until-end-of-turn effects, so those
/// two pay for the check.
#[inline]
fn sba_after_step(g: &mut Game) {
    if matches!(g.step, Step::Draw | Step::Cleanup) {
        state_based_actions(g);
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
    advance_to_decision_actions(g, filter).is_some()
}

/// As [`advance_to_decision`], but hands back the action list it generated.
///
/// Deciding whether to auto-pass requires generating the legal actions, and move
/// generation is the dominant cost per search node — several times what
/// make/unmake costs. Returning the list instead of discarding it removes an
/// entire redundant generation per node, which is a much larger saving than any
/// amount of tuning the undo path could yield.
pub fn advance_to_decision_actions(
    g: &mut Game,
    filter: &crate::constraint::ConstraintSet,
) -> Option<Vec<crate::movegen::Action>> {
    // State-based actions run once on entry (the caller may hand us a dirty
    // state) and then only after something actually mutates the board — a step
    // advancing or the stack resolving (which runs them internally). They used
    // to run at the top of every loop iteration, which meant ~30 no-op fixpoint
    // scans per decision just to shepherd auto-passes through empty priority
    // windows; that alone was a measurable slice of total simulation time.
    state_based_actions(g);
    let mut guard = 0u32;
    loop {
        guard += 1;
        assert!(
            guard < 100_000,
            "turn machine failed to make progress — a step is not advancing"
        );

        if g.is_game_over() {
            return None;
        }

        // A suspended resolution owns the game: nothing else may happen until
        // the owed pick is made, so it is the first decision checked.
        if pending_choice(g).is_some() {
            return Some(crate::movegen::legal_actions(g, filter));
        }

        // Trigger machinery only exists when something in the pool can trigger;
        // custom behaviors are the sole source of pending triggers.
        if g.profile.has_custom_behavior {
            // A pending trigger with a real target choice stops the machine
            // until its controller picks (CR 603.3d).
            if trigger_needing_targets(g).is_some() {
                return Some(crate::movegen::legal_actions(g, filter));
            }
            // A player with several distinguishable triggers waiting chooses
            // the order they go on the stack (CR 603.3b) before anything moves.
            if player_ordering_triggers(g).is_some() {
                return Some(crate::movegen::legal_actions(g, filter));
            }

            // Triggered abilities go on the stack immediately before a player
            // would receive priority (CR 603.3). Re-loop afterwards so
            // state-based actions run again and any trigger that triggered off
            // *those* is caught too.
            if put_triggers_on_stack(g) {
                continue;
            }
        }

        // Cleanup normally skips priority, but a required discard is a genuine
        // choice and has to be offered (CR 514.1).
        if must_discard(g) {
            return Some(crate::movegen::legal_actions(g, filter));
        }

        // Untap and cleanup normally skip priority — but a trigger during
        // cleanup (a control-until-EOT effect ending) puts something on the
        // stack, and then players DO receive priority in that cleanup step
        // (CR 514.3a). Fall through to the normal priority machinery in that
        // case instead of advancing over a live stack.
        if g.step.skips_priority() && g.stack().is_empty() {
            advance_step(g);
            sba_after_step(g);
            continue;
        }

        // Two consecutive passes resolve the stack, or move to the next step
        // when it is empty (CR 117.4).
        if g.consecutive_passes >= 2 {
            if g.stack().is_empty() {
                if g.step == Step::Cleanup {
                    // A cleanup that saw triggers repeats once the round
                    // closes (CR 514.3a): damage wear-off and until-EOT
                    // expiry run again for anything the round created, and
                    // the hand-size check is re-offered. `begin_step` on the
                    // same step is exactly that repeat.
                    begin_step(g);
                    sba_after_step(g);
                } else {
                    advance_step(g);
                    sba_after_step(g);
                }
            } else {
                // resolve_top runs state-based actions itself.
                resolve_top(g);
            }
            continue;
        }

        // The specialization this engine was designed around, finally wired in:
        // when the card pool provably cannot act at instant speed, a priority
        // window is only meaningful in the handful of places a sorcery-speed
        // player can act at all. Everywhere else, pass without paying for move
        // generation to discover that "pass" was the only action. Ordering
        // choices and the cleanup discard were already handled above,
        // and this sits after the two-passes check so the passes it generates
        // actually resolve the stack and advance steps. (Placed before that
        // check, the passes ping-ponged forever and overflowed the counter —
        // caught immediately by the debug-build overflow check in the
        // randomized playout tests.)
        if g.profile.can_collapse_priority() {
            let p = g.priority;
            let has_window = (g.step.is_main() && p == g.active && g.stack().is_empty())
                || (g.step == Step::DeclareAttackers && p == g.active && !g.attackers_declared)
                || (g.step == Step::DeclareBlockers
                    && p == g.active.opponent()
                    && !g.blockers_declared);
            if !has_window {
                g.set_passes(g.consecutive_passes + 1);
                g.set_priority(p.opponent());
                continue;
            }
        }


        // If the player with priority has no meaningful choice, pass for them.
        // This is the single largest node reduction in the engine: most priority
        // windows in a real game have exactly one sensible action.
        let actions = crate::movegen::legal_actions(g, filter);
        if actions.len() == 1 && actions[0] == crate::movegen::Action::PassPriority {
            // No real choice: pass without spending a search node.
            let p = g.priority;
            g.set_passes(g.consecutive_passes + 1);
            g.set_priority(p.opponent());
            continue;
        }
        assert!(!actions.is_empty(), "no legal action at a decision point");
        return Some(actions);
    }
}
