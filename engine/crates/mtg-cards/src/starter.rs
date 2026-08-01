//! Low-choice starter decks, for exercising full-game search.
//!
//! # Why these cards are synthetic
//!
//! Every card here is invented, with a deliberately plain name. It would be easy
//! to write `Grizzly Bears {1}{G} 2/2` from memory, but this environment cannot
//! reach Scryfall to check any of it, and the whole point of the `verified` flag
//! is that nothing enters a deck unless its rules have actually been confirmed.
//! Typing half-remembered real cards and marking them verified would hollow out
//! that guarantee for no gain — the engine cannot tell the difference, and these
//! exist to exercise the engine.
//!
//! Swap in a real set the moment card data is available; nothing here is load
//! bearing beyond the shape of the decks.
//!
//! # Why "low choice"
//!
//! These decks are built to make full-game search tractable, which is the
//! property being tested:
//!
//! - **No instants and no flash**, so `MatchProfile::can_collapse_priority` is
//!   true and nearly every priority window disappears.
//! - **No activated abilities**, so the only decisions are: which land to play,
//!   which creature to cast, who attacks, who blocks.
//! - **Few distinct cards, many copies**, so equivalence-class canonicalization
//!   collapses most of the branching.
//! - **No targeting**, so no combinatorial target selection.
//!
//! The result is a matchup where the reachable state graph is small enough for
//! alpha-beta with a transposition table to search meaningfully deep — which is
//! exactly the claim that motivated the engine's design.

use mtg_core::card::{CardData, CardDb, Keywords};
use mtg_core::effect::BehaviorRegistry;
use mtg_core::ids::CardId;
use mtg_core::mana::Color;
use std::sync::Arc;

/// A decklist as `(card name, count)`.
pub type DeckList = &'static [(&'static str, usize)];

/// Mono-green ground creatures. No evasion, so combat is mostly about size.
pub const GREEN_STOMPY: DeckList = &[
    ("Forest", 24),
    ("Sapling", 4),
    ("Thicket Bear", 8),
    ("Bramble Ox", 6),
    ("Ridgeback Wurm", 6),
    ("Grove Guardian", 4),
    ("Thornwall", 4),
    ("Elder Treant", 4),
];

/// Mono-red aggression: cheaper, faster, some haste and first strike.
pub const RED_AGGRO: DeckList = &[
    ("Mountain", 22),
    ("Ember Imp", 8),
    ("Cinder Pike", 8),
    ("Ash Charger", 6),
    ("Flame Sentinel", 6),
    ("Magma Brute", 6),
    ("Rift Drake", 4),
];

/// Build the card table for the starter set.
///
/// Every card is either vanilla or carries only keywords the generic rules
/// engine already implements, so none of them needs a `CardBehavior`. That is
/// the tier-1 case from the crate docs: data in, no code.
pub fn card_db() -> CardDb {
    let mut db = CardDb::new();

    db.add(CardData::basic_land("Forest", Color::Green));
    db.add(CardData::basic_land("Mountain", Color::Red));

    // ---- green: bigger bodies, defensive options -----------------------
    db.add(CardData::creature("Sapling", "{G}", 1, 1).verified());
    db.add(CardData::creature("Thicket Bear", "{1}{G}", 2, 2).verified());
    db.add(CardData::creature("Bramble Ox", "{2}{G}", 3, 3).verified());
    db.add(
        CardData::creature("Thornwall", "{1}{G}", 0, 5)
            .with_keywords(Keywords::DEFENDER.union(Keywords::REACH))
            .verified(),
    );
    db.add(
        CardData::creature("Ridgeback Wurm", "{3}{G}", 4, 4)
            .with_keywords(Keywords::TRAMPLE)
            .verified(),
    );
    db.add(
        CardData::creature("Grove Guardian", "{4}{G}", 5, 5)
            .with_keywords(Keywords::VIGILANCE)
            .verified(),
    );
    db.add(
        CardData::creature("Elder Treant", "{5}{G}", 6, 6)
            .with_keywords(Keywords::TRAMPLE)
            .verified(),
    );

    // ---- red: cheaper, faster, evasive ---------------------------------
    db.add(
        CardData::creature("Ember Imp", "{R}", 1, 1)
            .with_keywords(Keywords::HASTE)
            .verified(),
    );
    db.add(CardData::creature("Cinder Pike", "{1}{R}", 2, 1).verified());
    db.add(
        CardData::creature("Ash Charger", "{2}{R}", 3, 1)
            .with_keywords(Keywords::HASTE)
            .verified(),
    );
    db.add(
        CardData::creature("Flame Sentinel", "{2}{R}", 2, 2)
            .with_keywords(Keywords::FIRST_STRIKE)
            .verified(),
    );
    db.add(CardData::creature("Magma Brute", "{3}{R}", 4, 3).verified());
    db.add(
        CardData::creature("Rift Drake", "{4}{R}", 3, 3)
            .with_keywords(Keywords::FLYING)
            .verified(),
    );

    db
}

/// The starter set, ready to build games from.
pub fn set() -> crate::CardSet {
    crate::CardSet {
        code: "STARTER",
        name: "Low-choice starter decks",
        db: Arc::new(card_db()),
        behaviors: Arc::new(BehaviorRegistry::new()),
    }
}

/// Expand a decklist into card ids, rejecting anything unverified.
pub fn deck(db: &CardDb, list: DeckList) -> Result<Vec<CardId>, String> {
    crate::build_deck(db, list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_decks_are_legal_and_fully_verified() {
        let db = card_db();
        for (name, list) in [("green", GREEN_STOMPY), ("red", RED_AGGRO)] {
            let d = deck(&db, list).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(d.len(), 60, "{name} deck should be 60 cards");
        }
        let c = crate::SetCoverage::of(&db);
        assert_eq!(
            c.verified, c.total,
            "every starter card must be verified: {}",
            c.summary()
        );
        assert_eq!(
            c.data_only, c.total,
            "starter cards must need no hand-written behavior"
        );
    }

    /// The property that makes these decks useful for search: the card pool
    /// provably cannot act at instant speed, so priority collapses.
    #[test]
    fn starter_pool_collapses_priority() {
        let db = card_db();
        let p = db.profile();
        assert!(
            p.can_collapse_priority(),
            "starter decks must contain nothing playable at instant speed"
        );
        assert!(!p.has_custom_behavior);
        // First strike IS present, so the two-damage-step path gets exercised.
        assert!(
            !p.single_damage_step(),
            "expected first strike in the pool so both damage steps are tested"
        );
    }
}
