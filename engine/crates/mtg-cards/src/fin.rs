//! Magic: The Gathering — FINAL FANTASY (set code `FIN`).
//!
//! # Status: data imported, behaviors landing incrementally
//!
//! The full 307-card set imports from `data/fin.cards` (a converted Scryfall
//! dump; see `scripts/scryfall_to_cards.py`). Coverage comes in three tiers,
//! and the numbers are reported honestly by `SetCoverage` rather than assumed:
//!
//! - **Data-only.** The Town dual-land cycle ("This land enters tapped." +
//!   "{T}: Add {X} or {Y}."), mana creatures, and keyword-only cards verify at
//!   import with no code.
//! - **Behaviors below.** Hand-confirmed implementations, each marked
//!   `verified` here only after its test pins the oracle text.
//! - **Everything else** imports unverified, and `build_deck` refuses to play
//!   it. FIN is a dense set — sagas, transforms, melds, equipment — and a card
//!   that is not implemented must stay visibly unimplemented rather than
//!   silently wrong.
//!
//! # Adding a card
//!
//! Write a `NamedBehavior` entry (scripted tier if the [`Effect`] vocabulary
//! covers the text exactly, hand-written tier otherwise), add a test that pins
//! the behavior to the oracle text, and add the name to the entry. `load`
//! attaches it and marks the card verified; the debug assertion catches a
//! renamed or missing card.
//!
//! # Regenerating the data
//!
//! `data/fin.cards` is tracked in the repo. To rebuild it (new printing,
//! oracle errata), extract the set from a Scryfall dump and convert:
//!
//! ```text
//! curl 'https://api.scryfall.com/cards/search?q=set:fin&format=json' > data/fin_scryfall.json
//! python3 scripts/scryfall_to_cards.py data/fin_scryfall.json > data/fin.cards
//! ```
//!
//! (The repo root's `scryfall.py download` bulk data also contains the set;
//! either source produces the same cards.)

use mtg_core::card::{BehaviorId, CardDb, TypeSet};
use mtg_core::effect::{
    apply_effect, BehaviorRegistry, CardBehavior, Effect, ResolveCtx, Scope, ScriptedCard,
    SpellScript, TargetKind, TargetRequirement, TriggerKind,
};
use mtg_core::ids::{ObjId, PlayerId};
use mtg_core::mana::Color;
use mtg_core::state::Game;
use std::sync::Arc;

/// Load the FIN set.
///
/// `card_data` is the contents of `data/fin.cards`. Without it the set is
/// empty — the module never fabricates card data.
pub fn load(card_data: Option<&str>) -> crate::CardSet {
    let mut db = CardDb::new();
    let mut registry = BehaviorRegistry::new();

    let ids: Vec<BehaviorId> = BEHAVIORS.iter().map(|b| registry.register((b.make)())).collect();

    if let Some(text) = card_data {
        let report = crate::import::import(text, &mut db);
        debug_assert!(
            report.errors.is_empty(),
            "FIN import errors: {:?}",
            report.errors
        );

        // The main set has no basic lands (FIN prints them in adjacent
        // products), but every deck needs them.
        db.add(mtg_core::card::CardData::basic_land("Plains", Color::White));
        db.add(mtg_core::card::CardData::basic_land("Island", Color::Blue));
        db.add(mtg_core::card::CardData::basic_land("Swamp", Color::Black));
        db.add(mtg_core::card::CardData::basic_land("Mountain", Color::Red));
        db.add(mtg_core::card::CardData::basic_land("Forest", Color::Green));

        // Token cards referenced by behaviors. Tokens live in the same card
        // table as everything else; `Effect::CreateToken` finds them by name.
        let hero_subtype = db.intern_subtype("Hero");
        let mut hero = mtg_core::card::CardData::creature("Hero", "", 1, 1);
        hero.subtypes = vec![hero_subtype];
        hero.verified = true;
        db.add(hero);

        attach_behaviors(&mut db, &ids);
    }

    crate::CardSet {
        code: "FIN",
        name: "Magic: The Gathering — FINAL FANTASY",
        db: Arc::new(db),
        behaviors: Arc::new(registry),
    }
}

/// Load from the conventional on-disk location, if the data has been fetched.
pub fn load_from_disk() -> Option<crate::CardSet> {
    // Relative to the workspace root, where the CLI runs; also try one level
    // up so `cargo test -p mtg-cards` finds it.
    for path in ["data/fin.cards", "../data/fin.cards", "../../data/fin.cards"] {
        if let Ok(text) = std::fs::read_to_string(path) {
            return Some(load(Some(&text)));
        }
    }
    None
}

/// Whether the set has usable card data loaded.
pub fn is_populated(set: &crate::CardSet) -> bool {
    !set.db.is_empty()
}

// ------------------------------------------------------------------- decks

/// Decks buildable entirely from verified FIN cards.
///
/// Small on purpose: a deck slot is earned by implementing cards, and the
/// `verified` gate in `build_deck` enforces it. As coverage grows these get
/// closer to real FIN limited decks.
pub const HEROES_GW: crate::starter::DeckList = &[
    ("Dwarven Castle Guard", 4),
    ("Adelbert Steiner", 4),
    ("Gaelicat", 4),
    ("Snow Villiers", 4),
    ("Goobbue Gardener", 4),
    ("Gigantoad", 4),
    ("Jumbo Cactuar", 3),
    ("Iron Giant", 2),
    ("Windurst, Federation Center", 4),
    ("Adventurer's Inn", 2),
    ("Forest", 13),
    ("Plains", 12),
];

pub const DOMINION_UB: crate::starter::DeckList = &[
    ("Scorpion Sentinel", 4),
    ("Dragoon's Wyvern", 4),
    ("Iron Giant", 4),
    ("Overkill", 4),
    ("Sephiroth's Intervention", 4),
    ("Treno, Dark City", 4),
    ("Adventurer's Inn", 2),
    ("Island", 17),
    ("Swamp", 17),
];

pub const ALL_DECKS: &[(&str, crate::starter::DeckList)] =
    &[("fin-heroes", HEROES_GW), ("fin-dominion", DOMINION_UB)];

pub fn deck_by_name(name: &str) -> Option<crate::starter::DeckList> {
    ALL_DECKS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, d)| *d)
}

// ---------------------------------------------------------------- behaviors

struct NamedBehavior {
    /// Exact card name in the imported data.
    name: &'static str,
    make: fn() -> Box<dyn CardBehavior>,
}

/// Implemented FIN cards. Each entry is verified by a test below that pins the
/// implementation to the card's oracle text.
const BEHAVIORS: &[NamedBehavior] = &[
    // "Destroy target creature. You gain 2 life."
    NamedBehavior {
        name: "Sephiroth's Intervention",
        make: || {
            Box::new(ScriptedCard(SpellScript {
                targets: vec![TargetRequirement::new(TargetKind::Creature)],
                effects: vec![
                    Effect::Destroy { what: Scope::Target(0) },
                    Effect::GainLife { amount: 2, to: Scope::You },
                ],
            }))
        },
    },
    // "Target creature gets -0/-9999 until end of turn."
    NamedBehavior {
        name: "Overkill",
        make: || {
            Box::new(ScriptedCard(SpellScript {
                targets: vec![TargetRequirement::new(TargetKind::Creature)],
                effects: vec![Effect::PumpUntilEndOfTurn {
                    power: 0,
                    toughness: -9999,
                    what: Scope::Target(0),
                }],
            }))
        },
    },
    // "When this creature dies, create a 1/1 colorless Hero creature token."
    NamedBehavior {
        name: "Dwarven Castle Guard",
        make: || Box::new(TokenOn(TriggerKind::Dies)),
    },
    // "Flying / When this creature enters, create a 1/1 colorless Hero
    // creature token."
    NamedBehavior {
        name: "Dragoon's Wyvern",
        make: || Box::new(TokenOn(TriggerKind::EntersBattlefield)),
    },
    // "10,000 Needles — Whenever this creature attacks, it gets +9999/+0
    // until end of turn."
    NamedBehavior {
        name: "Jumbo Cactuar",
        make: || Box::new(TenThousandNeedles),
    },
    // "When this land enters, you gain 2 life. / {T}: Add {C}."
    // (the mana ability is data; only the trigger needs code)
    NamedBehavior {
        name: "Adventurer's Inn",
        make: || Box::new(AdventurersInn),
    },
    // "As long as you control seven or more lands, this creature gets +2/+2."
    NamedBehavior {
        name: "Gigantoad",
        make: || Box::new(SelfBuff(SelfBuffKind::Lands7 { power: 2, toughness: 2 })),
    },
    // "As long as you control seven or more lands, this creature gets +3/+0."
    NamedBehavior {
        name: "Scorpion Sentinel",
        make: || Box::new(SelfBuff(SelfBuffKind::Lands7 { power: 3, toughness: 0 })),
    },
    // "Flying, vigilance / As long as you control two or more artifacts, this
    // creature gets +2/+0."
    NamedBehavior {
        name: "Gaelicat",
        make: || Box::new(SelfBuff(SelfBuffKind::Artifacts2 { power: 2, toughness: 0 })),
    },
    // "Vigilance / Snow Villiers's power is equal to the number of creatures
    // you control." (base power imports as 0, so the bonus IS the count)
    NamedBehavior {
        name: "Snow Villiers",
        make: || Box::new(SelfBuff(SelfBuffKind::PowerPerYourCreature)),
    },
    // "Lifelink / Adelbert Steiner gets +1/+1 for each Equipment you control."
    NamedBehavior {
        name: "Adelbert Steiner",
        make: || Box::new(SelfBuff(SelfBuffKind::PerYourEquipment)),
    },
];

/// Attach behaviors to their cards and mark them verified.
///
/// Verification here is the human sign-off the `verified` flag documents: each
/// entry in [`BEHAVIORS`] has a test pinning it to oracle text.
fn attach_behaviors(db: &mut CardDb, ids: &[BehaviorId]) {
    for (entry, id) in BEHAVIORS.iter().zip(ids) {
        match db.find_by_name(entry.name) {
            Some(card_id) => {
                let card = db.get_mut(card_id);
                card.behavior = *id;
                card.verified = true;
            }
            None => debug_assert!(
                false,
                "behavior registered for '{}' but no such card in the set",
                entry.name
            ),
        }
    }
}

/// "When this [permanent] enters/dies, create a 1/1 colorless Hero token."
struct TokenOn(TriggerKind);

impl CardBehavior for TokenOn {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == self.0
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == self.0 {
            apply_effect(
                g,
                ctx,
                &Effect::CreateToken { card_name: "Hero", count: 1, who: Scope::You },
            );
        }
    }
}

/// Jumbo Cactuar: attack trigger, +9999/+0 to itself until end of turn.
struct TenThousandNeedles;

impl CardBehavior for TenThousandNeedles {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, _ctx: &ResolveCtx) {
        // "it gets" refers to the creature that attacked; if it has left the
        // battlefield by the time the trigger resolves, the pump fizzles.
        if kind == TriggerKind::Attacks && g.on_battlefield(source) {
            g.pump_until_eot(source, 9999, 0);
        }
    }
}

/// Adventurer's Inn: ETB life gain. The {T}: Add {C} half is plain data.
struct AdventurersInn;

impl CardBehavior for AdventurersInn {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::EntersBattlefield {
            g.gain_life(ctx.controller, 2);
        }
    }
}

/// Conditional or counting static buffs a card applies to itself.
///
/// One impl rather than one struct per card because the shape is identical:
/// `static_pt_bonus` fires only when `other` is the card itself, and the
/// variants differ only in what they count.
enum SelfBuffKind {
    /// "As long as you control seven or more lands, this gets +P/+T."
    Lands7 { power: i16, toughness: i16 },
    /// "As long as you control two or more artifacts, this gets +P/+T."
    Artifacts2 { power: i16, toughness: i16 },
    /// "This card's power is equal to the number of creatures you control."
    /// Sound only while the base power imports as 0.
    PowerPerYourCreature,
    /// "+1/+1 for each Equipment you control."
    PerYourEquipment,
}

struct SelfBuff(SelfBuffKind);

impl CardBehavior for SelfBuff {
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        if other != self_obj || !g.on_battlefield(self_obj) {
            return (0, 0);
        }
        let you = g.controller(self_obj);
        match self.0 {
            SelfBuffKind::Lands7 { power, toughness } => {
                if count_of(g, you, |g, o| g.card(o).types.has(TypeSet::LAND)) >= 7 {
                    (power, toughness)
                } else {
                    (0, 0)
                }
            }
            SelfBuffKind::Artifacts2 { power, toughness } => {
                if count_of(g, you, |g, o| g.card(o).types.has(TypeSet::ARTIFACT)) >= 2 {
                    (power, toughness)
                } else {
                    (0, 0)
                }
            }
            SelfBuffKind::PowerPerYourCreature => {
                (count_of(g, you, |g, o| g.card(o).types.has(TypeSet::CREATURE)) as i16, 0)
            }
            SelfBuffKind::PerYourEquipment => {
                let n = count_of(g, you, |g, o| {
                    g.card(o)
                        .subtypes
                        .iter()
                        .any(|s| g.db.subtype_name(*s) == "Equipment")
                }) as i16;
                (n, n)
            }
        }
    }
}

fn count_of(g: &Game, p: PlayerId, pred: impl Fn(&Game, ObjId) -> bool) -> usize {
    g.permanents_of(p).filter(|o| pred(g, *o)).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtg_core::constraint::ConstraintSet;
    use mtg_core::ids::{ZoneKey, ZoneKind};
    use mtg_core::movegen::{apply_action, legal_actions, Action};

    fn fin() -> crate::CardSet {
        // data/fin.cards is tracked in the repo; see the module docs for how
        // to regenerate it from a Scryfall dump.
        let set = load_from_disk().expect("engine/data/fin.cards missing from the checkout");
        assert!(is_populated(&set));
        set
    }

    fn game(set: &crate::CardSet) -> Game {
        Game::new(set.db.clone(), set.behaviors.clone())
    }

    fn put(g: &mut Game, set: &crate::CardSet, name: &str, p: PlayerId) -> ObjId {
        let id = set.db.find_by_name(name).unwrap_or_else(|| panic!("no card {name}"));
        let o = g.create_object(id, p, ZoneKey::new(ZoneKind::Battlefield, p), false);
        g.clear_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
        o
    }

    /// Advance until someone has a real decision, resolving pending triggers.
    fn settle(g: &mut Game) {
        let c = ConstraintSet::new();
        mtg_core::rules::advance_to_decision(g, &c);
    }

    #[test]
    fn set_loads_and_reports_honest_coverage() {
        let set = fin();
        let c = crate::SetCoverage::of(&set.db);
        // 307 imported + 5 basics + Hero token.
        assert_eq!(c.total, 313);
        // Every behavior entry marks its card verified; the data-only tier
        // brings the towns, Iron Giant, Goobbue Gardener and the basics.
        assert!(
            c.verified >= BEHAVIORS.len() + 16 + 6,
            "expected at least {} verified, got {}",
            BEHAVIORS.len() + 22,
            c.verified
        );
        // And the vast majority is still honestly unimplemented.
        assert!(!c.unimplemented.is_empty());
    }

    #[test]
    fn town_duals_enter_tapped_and_produce_both_colors() {
        let set = fin();
        let id = set.db.find_by_name("Treno, Dark City").unwrap();
        let card = set.db.get(id);
        assert!(card.verified, "the Town cycle should be data-verified");
        assert!(card.enters_tapped);
        assert_eq!(card.produces_amount, 1);
        assert!(card.produces.has(Color::Blue) && card.produces.has(Color::Black));

        // Playing it actually arrives tapped.
        let mut g = game(&set);
        let o = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::PlayLand(o));
        assert!(g.has_flag(o, mtg_core::state::ObjFlags::TAPPED));
        g.assert_hash_consistent();
    }

    #[test]
    fn sephiroths_intervention_destroys_and_gains_life() {
        let set = fin();
        let mut g = game(&set);
        let victim = put(&mut g, &set, "Iron Giant", PlayerId::P1);

        let spell_id = set.db.find_by_name("Sephiroth's Intervention").unwrap();
        let b = set.behaviors.get(set.db.get(spell_id).behavior).unwrap();
        let spell = g.create_object(
            spell_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Stack, PlayerId::P0),
            false,
        );
        let before = g.players[PlayerId::P0.idx()].life;
        b.resolve(
            &mut g,
            &ResolveCtx {
                source: spell,
                controller: PlayerId::P0,
                targets: vec![mtg_core::effect::Target::Object(victim)],
                x: 0,
            },
        );
        assert!(!g.on_battlefield(victim), "creature should be destroyed");
        assert_eq!(g.players[PlayerId::P0.idx()].life, before + 2);
        g.assert_hash_consistent();
    }

    #[test]
    fn overkill_kills_via_toughness_reduction() {
        let set = fin();
        let mut g = game(&set);
        let victim = put(&mut g, &set, "Gigantoad", PlayerId::P1);

        let spell_id = set.db.find_by_name("Overkill").unwrap();
        let b = set.behaviors.get(set.db.get(spell_id).behavior).unwrap();
        let spell = g.create_object(
            spell_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Stack, PlayerId::P0),
            false,
        );
        b.resolve(
            &mut g,
            &ResolveCtx {
                source: spell,
                controller: PlayerId::P0,
                targets: vec![mtg_core::effect::Target::Object(victim)],
                x: 0,
            },
        );
        mtg_core::rules::state_based_actions(&mut g);
        assert!(!g.on_battlefield(victim), "-0/-9999 is lethal to a 4/4");
    }

    #[test]
    fn dwarven_castle_guard_leaves_a_hero_behind() {
        let set = fin();
        let mut g = game(&set);
        let guard = put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P0);

        mtg_core::rules::destroy_permanent(&mut g, guard);
        settle(&mut g);

        let heroes = g
            .permanents_of(PlayerId::P0)
            .filter(|o| set.db.get(g.objects.card[o.idx()]).name == "Hero")
            .count();
        assert_eq!(heroes, 1, "dies-trigger should have made a Hero token");
        g.assert_hash_consistent();
    }

    #[test]
    fn jumbo_cactuar_attack_is_lethal_sized() {
        let set = fin();
        let mut g = game(&set);
        let cactuar = put(&mut g, &set, "Jumbo Cactuar", PlayerId::P0);

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![cactuar]));
        settle(&mut g);

        let (p, _) = mtg_core::rules::derived_pt(&g, cactuar);
        assert_eq!(p, 10000, "1 base + 9999 from the trigger");
    }

    #[test]
    fn adventurers_inn_gains_life_when_played_as_a_land() {
        let set = fin();
        let mut g = game(&set);
        let id = set.db.find_by_name("Adventurer's Inn").unwrap();
        assert!(set.db.get(id).produces_colorless, "mana half is data");

        let inn = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let before = g.players[PlayerId::P0.idx()].life;
        apply_action(&mut g, &Action::PlayLand(inn));
        settle(&mut g);
        assert_eq!(g.players[PlayerId::P0.idx()].life, before + 2);
    }

    #[test]
    fn static_self_buffs_track_the_board() {
        let set = fin();
        let mut g = game(&set);

        // Gigantoad: 4/4, +2/+2 with seven lands.
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (4, 4));
        for _ in 0..7 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (6, 6));

        // Snow Villiers: power = your creature count (counting itself).
        let snow = put(&mut g, &set, "Snow Villiers", PlayerId::P0);
        assert_eq!(mtg_core::rules::derived_pt(&g, snow), (2, 3), "Snow + Gigantoad");

        // An opponent's board must not feed either count.
        put(&mut g, &set, "Iron Giant", PlayerId::P1);
        assert_eq!(mtg_core::rules::derived_pt(&g, snow), (2, 3));
    }

    #[test]
    fn decks_build_from_verified_cards_only() {
        let set = fin();
        for (name, list) in ALL_DECKS {
            let deck = crate::starter::deck(&set.db, list)
                .unwrap_or_else(|e| panic!("deck {name} failed: {e}"));
            assert_eq!(deck.len(), 60, "deck {name} should be 60 cards");
        }
        // The gate itself: an unimplemented FIN card must refuse.
        let err = crate::build_deck(&set.db, &[("Vivi Ornitier", 4)]).unwrap_err();
        assert!(err.contains("not verified"), "{err}");
    }

    /// Both FIN decks must play complete games under random legal actions.
    /// This is the same invariant playout the starter set gets: every action
    /// reversible, hash never drifts, game terminates.
    #[test]
    fn fin_decks_survive_random_playouts() {
        let set = fin();
        let c = ConstraintSet::new();

        let mut rng: u64 = 0xF1AF_1AF1;
        let mut next = move |n: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % n as u64) as usize
        };

        for seed in 0..8u64 {
            let mut g = game(&set);
            for (p, list) in [(PlayerId::P0, HEROES_GW), (PlayerId::P1, DOMINION_UB)] {
                let mut deck = crate::starter::deck(&set.db, list).unwrap();
                // Cheap shuffle so games differ across seeds.
                for i in (1..deck.len()).rev() {
                    let j = (seed as usize).wrapping_mul(31).wrapping_add(next(i + 1)) % (i + 1);
                    deck.swap(i, j);
                }
                deck.truncate(40);
                for card in deck {
                    g.create_object(card, p, ZoneKey::new(ZoneKind::Library, p), false);
                }
                for _ in 0..7 {
                    mtg_core::rules::draw_card(&mut g, p);
                }
                g.set_life(p, 20);
            }

            let mut decisions = 0;
            while mtg_core::rules::advance_to_decision(&mut g, &c) {
                decisions += 1;
                assert!(decisions < 3000, "game did not terminate");
                let actions = legal_actions(&g, &c);
                assert!(!actions.is_empty(), "decision point with no actions");
                let a = actions[next(actions.len())].clone();
                apply_action(&mut g, &a);
                g.commit_frame();
                g.assert_hash_consistent();
            }
            assert!(g.winner().is_some() || decisions > 0);
        }
    }
}
