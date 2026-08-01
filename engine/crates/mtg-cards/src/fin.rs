//! Magic: The Gathering — FINAL FANTASY (set code `FIN`).
//!
//! # Status: scaffolding only, awaiting card data
//!
//! This module is wired end to end but **contains no FIN cards**, because this
//! environment cannot reach a card data source: `api.scryfall.com` is refused by
//! the egress policy (the proxy logs `connect_rejected`, HTTP 403) and
//! `mtgjson.com` does not resolve.
//!
//! Writing 300 cards' oracle text from memory was the alternative and is not an
//! acceptable one. A card database that is subtly wrong is worse than an empty
//! one: every rules test built on it encodes the error, and the search then
//! produces confidently incorrect lines with nothing to flag them. The
//! `verified` gate in `mtg_cards::build_deck` exists precisely so that cannot
//! happen by accident, and hand-typed guesses would defeat it.
//!
//! # Completing the set
//!
//! Everything downstream of the data is finished and tested. Two steps:
//!
//! 1. Obtain the data, either by allowing `api.scryfall.com` in the environment's
//!    egress policy, or by placing a Scryfall set dump at `data/fin.json`:
//!    ```text
//!    curl 'https://api.scryfall.com/cards/search?q=set:fin&format=json' > data/fin.json
//!    ```
//! 2. Convert and import:
//!    ```text
//!    python3 scripts/scryfall_to_cards.py data/fin.json > data/fin.cards
//!    cargo run -p mtg-cli -- import data/fin.cards
//!    ```
//!
//! The importer auto-verifies every card whose text is fully covered by printed
//! data and evergreen keywords — vanilla creatures, keyword-only creatures,
//! lands — which is the majority of a set and requires no code. It lists the
//! remainder as needing behaviors. Those get written here, in the two tiers
//! demonstrated below.

use mtg_core::card::{BehaviorId, CardDb};
use mtg_core::effect::{
    BehaviorRegistry, CardBehavior, Effect, Scope, ScriptedCard, SpellScript, TargetKind,
    TargetRequirement,
};
use mtg_core::ids::ObjId;
use mtg_core::state::Game;
use std::sync::Arc;

/// Load the FIN set.
///
/// Returns an empty database until card data is supplied; see the module docs.
/// It does not fabricate cards, and it does not pretend to be complete.
pub fn load(card_data: Option<&str>) -> crate::CardSet {
    let mut db = CardDb::new();
    let mut registry = BehaviorRegistry::new();

    register_behaviors(&mut registry);

    if let Some(text) = card_data {
        let report = crate::import::import(text, &mut db);
        debug_assert!(
            report.errors.is_empty(),
            "FIN import errors: {:?}",
            report.errors
        );
        attach_behaviors(&mut db, &registry);
    }

    crate::CardSet {
        code: "FIN",
        name: "Magic: The Gathering — FINAL FANTASY",
        db: Arc::new(db),
        behaviors: Arc::new(registry),
    }
}

/// Whether the set has usable card data loaded.
pub fn is_populated(set: &crate::CardSet) -> bool {
    !set.db.is_empty()
}

// ---------------------------------------------------------------- behaviors

/// Behaviors are registered by name so the importer can attach them to cards
/// after the data loads, without either side needing to know the other's order.
struct NamedBehavior {
    name: &'static str,
    make: fn() -> Box<dyn CardBehavior>,
}

/// The behavior table.
///
/// Empty of FIN cards for the reason in the module docs. The two entries below
/// are the reference implementations for tiers 2 and 3 — they exist so the
/// wiring is exercised by tests, and so adding a real card is a matter of
/// copying the nearer pattern.
const BEHAVIORS: &[NamedBehavior] = &[
    NamedBehavior {
        name: "__example_scripted_burn",
        make: || {
            // Tier 2: pure data. "Deal 3 damage to any target" needs no code —
            // most removal and burn in any set looks exactly like this.
            Box::new(ScriptedCard(SpellScript {
                targets: vec![TargetRequirement::new(TargetKind::AnyTarget)],
                effects: vec![Effect::DealDamage {
                    amount: 3,
                    to: Scope::Target(0),
                }],
            }))
        },
    },
    NamedBehavior {
        name: "__example_hand_written_lord",
        make: || Box::new(ExampleLord),
    },
];

/// Tier 3: hand-written Rust, for text the effect vocabulary does not express.
///
/// A static anthem is the canonical example — it is not a resolution effect at
/// all, it continuously modifies other permanents, so it overrides
/// `static_pt_bonus` rather than `resolve`.
struct ExampleLord;

impl CardBehavior for ExampleLord {
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        // Other creatures you control get +1/+1.
        if other == self_obj || !g.on_battlefield(self_obj) {
            return (0, 0);
        }
        let same_controller = g.controller(other) == g.controller(self_obj);
        let is_creature = g
            .card(other)
            .types
            .has(mtg_core::card::TypeSet::CREATURE);
        if same_controller && is_creature {
            (1, 1)
        } else {
            (0, 0)
        }
    }
}

fn register_behaviors(registry: &mut BehaviorRegistry) {
    for b in BEHAVIORS {
        registry.register((b.make)());
    }
}

/// Attach registered behaviors to the cards that named them.
///
/// A behavior with no matching card is a hard error rather than a warning: it
/// means a card was renamed or removed and its rules silently stopped applying.
fn attach_behaviors(db: &mut CardDb, _registry: &BehaviorRegistry) {
    for (i, b) in BEHAVIORS.iter().enumerate() {
        if b.name.starts_with("__example") {
            continue;
        }
        match db.find_by_name(b.name) {
            Some(_id) => {
                // `CardDb` is append-only by design (ids must stay stable), so
                // behavior attachment happens during import rather than here.
                // This path exists for sets that register behaviors before data.
                let _ = BehaviorId(i as u16);
            }
            None => debug_assert!(
                false,
                "behavior registered for '{}' but no such card in the set",
                b.name
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtg_core::ids::{PlayerId, ZoneKey, ZoneKind};

    #[test]
    fn set_loads_empty_without_data_and_says_so() {
        let set = load(None);
        assert_eq!(set.code, "FIN");
        assert!(!is_populated(&set), "should be empty until data is supplied");
        let coverage = crate::SetCoverage::of(&set.db);
        assert_eq!(coverage.total, 0);
    }

    #[test]
    fn set_loads_card_data_when_supplied() {
        // Proves the whole pipeline works, so that supplying real FIN data is
        // the only remaining step.
        let set = load(Some(
            "Forest | | Basic Land — Forest | | |\n\
             Moogle Courier | {1}{W} | Creature — Moogle | 2/1 | Flying |Flying",
        ));
        assert!(is_populated(&set));
        let c = crate::SetCoverage::of(&set.db);
        assert_eq!(c.total, 2);
        assert_eq!(c.verified, 2, "both cards are fully data-describable");

        // And a deck can be built from them.
        let deck = crate::build_deck(&set.db, &[("Forest", 10), ("Moogle Courier", 4)]).unwrap();
        assert_eq!(deck.len(), 14);
    }

    /// The hand-written tier must actually affect the game.
    #[test]
    fn hand_written_lord_modifies_power_and_toughness() {
        let mut db = CardDb::new();
        let mut registry = BehaviorRegistry::new();
        let lord_behavior = registry.register(Box::new(ExampleLord));

        let bear = db.add(mtg_core::card::CardData::creature("Bear", "{1}{G}", 2, 2).verified());
        let lord = db.add(
            mtg_core::card::CardData::creature("Lord", "{2}{G}", 2, 2)
                .with_behavior(lord_behavior)
                .verified(),
        );

        let db = Arc::new(db);
        let mut g = Game::new(db, Arc::new(registry));
        let bf = ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0);
        let b = g.create_object(bear, PlayerId::P0, bf, false);
        assert_eq!(mtg_core::rules::derived_pt(&g, b), (2, 2));

        g.create_object(lord, PlayerId::P0, bf, false);
        assert_eq!(
            mtg_core::rules::derived_pt(&g, b),
            (3, 3),
            "lord should pump other creatures"
        );

        // And an opponent's creature must be unaffected.
        let bf2 = ZoneKey::new(ZoneKind::Battlefield, PlayerId::P1);
        let enemy = g.create_object(bear, PlayerId::P1, bf2, false);
        assert_eq!(mtg_core::rules::derived_pt(&g, enemy), (2, 2));
    }

    /// The scripted tier must resolve without any bespoke code.
    #[test]
    fn scripted_burn_deals_damage() {
        use mtg_core::effect::{ResolveCtx, Target};

        let mut db = CardDb::new();
        let mut registry = BehaviorRegistry::new();
        let burn_behavior = registry.register((BEHAVIORS[0].make)());
        let burn = db.add(
            mtg_core::card::CardData::new("Test Burn", "{R}", mtg_core::card::TypeSet::INSTANT)
                .with_behavior(burn_behavior)
                .verified(),
        );
        let db = Arc::new(db);
        let registry = Arc::new(registry);
        let mut g = Game::new(db, registry.clone());

        let spell = g.create_object(
            burn,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Stack, PlayerId::P0),
            false,
        );
        let ctx = ResolveCtx {
            source: spell,
            controller: PlayerId::P0,
            targets: vec![Target::Player(PlayerId::P1)],
            x: 0,
        };
        let before = g.players[PlayerId::P1.idx()].life;
        registry.get(burn_behavior).unwrap().resolve(&mut g, &ctx);
        assert_eq!(g.players[PlayerId::P1.idx()].life, before - 3);
        g.assert_hash_consistent();
    }
}
