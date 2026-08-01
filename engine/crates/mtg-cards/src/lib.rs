//! Card sets, and the machinery for adding them.
//!
//! # How a card gets implemented
//!
//! Three tiers, and the goal is to keep as much of a set as possible in tier 1:
//!
//! 1. **Data only.** Vanilla creatures, basic lands, and anything whose entire
//!    rules text is evergreen keywords. These need *no code*: the importer reads
//!    printed characteristics and the generic rules engine does the rest. This
//!    is the majority of any set.
//! 2. **Generic script.** A short list of [`Effect`]s covering the common
//!    removal / burn / pump / draw patterns. Still data, still no bespoke code.
//! 3. **Hand-written Rust.** A `CardBehavior` impl with the full engine
//!    available. No expressiveness ceiling, no interpreter to extend, and the
//!    compiler checks it.
//!
//! Cards are only admitted to a deck once marked `verified`, so a search can
//! never silently run on rules nobody confirmed. [`SetCoverage`] reports where a
//! set stands.

pub mod import;
pub mod fin;
pub mod starter;

use mtg_core::card::CardDb;
use mtg_core::effect::BehaviorRegistry;
use std::sync::Arc;

/// A card set: its card data plus the behaviors its cards reference.
pub struct CardSet {
    pub code: &'static str,
    pub name: &'static str,
    pub db: Arc<CardDb>,
    pub behaviors: Arc<BehaviorRegistry>,
}

/// How much of a set is actually implemented and confirmed.
///
/// Reported rather than assumed. A partially implemented set is normal and fine;
/// a partially implemented set that *claims* to be complete is how a search ends
/// up producing confidently wrong answers.
#[derive(Debug, Clone, Default)]
pub struct SetCoverage {
    pub total: usize,
    /// Cards fully described by their printed data — no code needed.
    pub data_only: usize,
    /// Cards with a hand-written or scripted behavior attached.
    pub with_behavior: usize,
    /// Cards checked against oracle text.
    pub verified: usize,
    /// Names of cards present in the data but not yet implemented.
    pub unimplemented: Vec<String>,
}

impl SetCoverage {
    pub fn of(db: &CardDb) -> SetCoverage {
        let mut c = SetCoverage {
            total: db.len(),
            ..Default::default()
        };
        for (_, card) in db.iter() {
            if card.verified {
                c.verified += 1;
            } else {
                c.unimplemented.push(card.name.clone());
            }
            if card.behavior.is_none() {
                c.data_only += 1;
            } else {
                c.with_behavior += 1;
            }
        }
        c
    }

    pub fn percent_verified(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            self.verified as f64 * 100.0 / self.total as f64
        }
    }

    pub fn summary(&self) -> String {
        format!(
            "{}/{} verified ({:.1}%), {} data-only, {} with behavior, {} unimplemented",
            self.verified,
            self.total,
            self.percent_verified(),
            self.data_only,
            self.with_behavior,
            self.unimplemented.len()
        )
    }
}

/// Build a deck, rejecting unverified cards.
///
/// The rejection is the point: an unverified card in a deck means every search
/// result from that game is unsound in a way nothing downstream would detect.
pub fn build_deck(db: &CardDb, list: &[(&str, usize)]) -> Result<Vec<mtg_core::ids::CardId>, String> {
    let mut out = Vec::new();
    for (name, count) in list {
        let id = db
            .find_by_name(name)
            .ok_or_else(|| format!("card not in set: {name}"))?;
        if !db.get(id).verified {
            return Err(format!(
                "card '{name}' is not verified against its oracle text; \
                 refusing to build a deck that would produce unsound search results"
            ));
        }
        for _ in 0..*count {
            out.push(id);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtg_core::card::CardData;
    use mtg_core::mana::Color;

    #[test]
    fn coverage_counts_correctly() {
        let mut db = CardDb::new();
        db.add(CardData::basic_land("Forest", Color::Green)); // verified, data-only
        db.add(CardData::creature("Unchecked", "{1}", 1, 1)); // unverified
        let c = SetCoverage::of(&db);
        assert_eq!(c.total, 2);
        assert_eq!(c.verified, 1);
        assert_eq!(c.data_only, 2);
        assert_eq!(c.unimplemented, vec!["Unchecked".to_string()]);
    }

    #[test]
    fn deck_building_rejects_unverified_cards() {
        let mut db = CardDb::new();
        db.add(CardData::basic_land("Forest", Color::Green));
        db.add(CardData::creature("Unchecked", "{1}", 1, 1));
        assert!(build_deck(&db, &[("Forest", 24)]).is_ok());
        let err = build_deck(&db, &[("Unchecked", 4)]).unwrap_err();
        assert!(err.contains("not verified"), "{err}");
        assert!(build_deck(&db, &[("Nonexistent", 1)]).is_err());
    }
}
