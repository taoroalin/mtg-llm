//! Static (printed) card data and the per-match card table.
//!
//! Everything here is immutable for the duration of a game and shared by
//! reference. Mutable per-object state lives in `state.rs`. Keeping the split
//! strict is what allows the mutable state to stay tiny enough to hash and
//! journal cheaply.

use crate::ids::CardId;
use crate::mana::{ColorSet, ManaCost};

/// Card types (CR 205.2) as a bitmask, so "is this a creature spell" is one AND.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct TypeSet(pub u16);

macro_rules! types {
    ($($name:ident = $bit:expr, $label:expr;)*) => {
        impl TypeSet {
            $(pub const $name: TypeSet = TypeSet(1 << $bit);)*
            pub fn names(self) -> Vec<&'static str> {
                let mut v = Vec::new();
                $(if self.has(TypeSet::$name) { v.push($label); })*
                v
            }
            pub fn parse_one(s: &str) -> Option<TypeSet> {
                match s {
                    $($label => Some(TypeSet::$name),)*
                    _ => None,
                }
            }
        }
    };
}

types! {
    ARTIFACT     = 0, "Artifact";
    CREATURE     = 1, "Creature";
    ENCHANTMENT  = 2, "Enchantment";
    INSTANT      = 3, "Instant";
    LAND         = 4, "Land";
    PLANESWALKER = 5, "Planeswalker";
    SORCERY      = 6, "Sorcery";
    BATTLE       = 7, "Battle";
    KINDRED      = 8, "Kindred";
}

impl TypeSet {
    #[inline(always)]
    pub const fn has(self, t: TypeSet) -> bool {
        self.0 & t.0 != 0
    }
    #[inline(always)]
    pub const fn union(self, t: TypeSet) -> TypeSet {
        TypeSet(self.0 | t.0)
    }
    /// Permanent types (CR 110.4). Instants and sorceries never stay on the
    /// battlefield.
    #[inline(always)]
    pub const fn is_permanent(self) -> bool {
        self.0 & (TypeSet::INSTANT.0 | TypeSet::SORCERY.0) == 0
    }
}

/// Supertypes (CR 205.4).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct SuperTypes(pub u8);

impl SuperTypes {
    pub const BASIC: SuperTypes = SuperTypes(1);
    pub const LEGENDARY: SuperTypes = SuperTypes(2);
    pub const SNOW: SuperTypes = SuperTypes(4);
    pub const WORLD: SuperTypes = SuperTypes(8);
    pub const SAGA: SuperTypes = SuperTypes(16);

    #[inline(always)]
    pub const fn has(self, t: SuperTypes) -> bool {
        self.0 & t.0 != 0
    }
}

/// Evergreen and deciduous keyword abilities that the generic rules engine
/// implements directly.
///
/// This is the "make generic code generic" line: any card whose entire rules
/// text is a combination of these needs zero bespoke code — it falls out of the
/// data. Cards with text beyond this get a hand-written behavior.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Keywords(pub u32);

macro_rules! keywords {
    ($($name:ident = $bit:expr, $label:expr;)*) => {
        impl Keywords {
            $(pub const $name: Keywords = Keywords(1 << $bit);)*
            pub fn names(self) -> Vec<&'static str> {
                let mut v = Vec::new();
                $(if self.has(Keywords::$name) { v.push($label); })*
                v
            }
            /// Parse a single keyword line, case-insensitively.
            pub fn parse_one(s: &str) -> Option<Keywords> {
                let s = s.trim();
                $(if s.eq_ignore_ascii_case($label) { return Some(Keywords::$name); })*
                None
            }
        }
    };
}

keywords! {
    FLYING        =  0, "Flying";
    FIRST_STRIKE  =  1, "First strike";
    DOUBLE_STRIKE =  2, "Double strike";
    DEATHTOUCH    =  3, "Deathtouch";
    LIFELINK      =  4, "Lifelink";
    TRAMPLE       =  5, "Trample";
    VIGILANCE     =  6, "Vigilance";
    HASTE         =  7, "Haste";
    REACH         =  8, "Reach";
    MENACE        =  9, "Menace";
    DEFENDER      = 10, "Defender";
    HEXPROOF      = 11, "Hexproof";
    SHROUD        = 12, "Shroud";
    INDESTRUCTIBLE= 13, "Indestructible";
    FLASH         = 14, "Flash";
    PROWESS       = 15, "Prowess";
    WARD          = 16, "Ward";
    FEAR          = 17, "Fear";
    INTIMIDATE    = 18, "Intimidate";
    SKULK         = 19, "Skulk";
    HORSEMANSHIP  = 20, "Horsemanship";
    // EXILES_WHEN_DYING is not a printed keyword: it is the marker for "if
    // this creature would die this turn, exile it instead", granted until end
    // of turn through the same `eot_keywords` column as real keyword grants,
    // so it is journaled, hashed, and cleared by cleanup like "gains flying".
    EXILES_WHEN_DYING = 21, "Exiles when dying";
    // Likewise a marker, not a printed keyword: "can't be blocked this
    // turn", granted until end of turn.
    UNBLOCKABLE   = 22, "Can't be blocked";
    // Marker: "until end of turn, whenever a <tribe> creature attacks, draw
    // a card" is armed by granting this to the watcher until end of turn
    // (Summon: Leviathan's chapters II/III).
    TRIBE_ATTACK_DRAW = 23, "Tribal attack draw";
    // Marker for a blight counter (Ultima, Origin of Oblivion): held in
    // counter_keywords ("for as long as that land has a blight counter"),
    // it strips the land's types and abilities and leaves "{T}: Add {C}".
    BLIGHT = 24, "Blighted";
}

impl Keywords {
    pub const EMPTY: Keywords = Keywords(0);
    #[inline(always)]
    pub const fn has(self, k: Keywords) -> bool {
        self.0 & k.0 != 0
    }
    #[inline(always)]
    pub const fn union(self, k: Keywords) -> Keywords {
        Keywords(self.0 | k.0)
    }
    #[inline(always)]
    pub const fn without(self, k: Keywords) -> Keywords {
        Keywords(self.0 & !k.0)
    }
    /// Evasion keywords, which combat blocking legality has to consult.
    pub const EVASION: Keywords = Keywords(
        Keywords::FLYING.0
            | Keywords::MENACE.0
            | Keywords::FEAR.0
            | Keywords::INTIMIDATE.0
            | Keywords::SKULK.0
            | Keywords::HORSEMANSHIP.0,
    );
}

/// Interned creature/land/other subtypes. Subtypes are open-ended and set
/// specific, so they are interned per match rather than enumerated globally.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct SubtypeId(pub u16);

/// A subtype set as a sorted small vector. Kept as a `Vec` rather than a bitset
/// because sets like Final Fantasy introduce many one-off creature types and a
/// fixed bitset width would be a maintenance trap.
pub type Subtypes = Vec<SubtypeId>;

/// Identifies the hand-written behavior for a card, if any.
///
/// `NONE` means the card is fully described by its data: a vanilla creature, a
/// basic land, or a creature whose only text is keywords. Those cost nothing to
/// add. Anything else points into the behavior registry in `mtg-cards`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct BehaviorId(pub u16);

impl BehaviorId {
    pub const NONE: BehaviorId = BehaviorId(u16::MAX);
    pub fn is_none(self) -> bool {
        self == BehaviorId::NONE
    }
}

/// Printed characteristics of one card.
#[derive(Clone, Debug)]
pub struct CardData {
    pub name: String,
    pub mana_cost: ManaCost,
    /// Printed color identity from the mana cost, overridden by color indicator.
    pub colors: ColorSet,
    pub types: TypeSet,
    pub supertypes: SuperTypes,
    pub subtypes: Subtypes,
    /// Base power/toughness. Meaningless unless `types.has(CREATURE)`.
    pub power: i16,
    pub toughness: i16,
    pub loyalty: u8,
    /// Keywords the generic engine handles with no bespoke code.
    pub keywords: Keywords,
    /// Full oracle text, retained for display and for the LLM-facing renderer.
    pub oracle: String,
    /// Mana this permanent can produce by tapping. `amount == 0` means it is
    /// not a mana source.
    ///
    /// Data rather than an activated ability because mana abilities are on the
    /// hottest path in the engine — move generation asks "what can I pay for"
    /// at every single node — and routing that through generic ability
    /// resolution would dominate the profile.
    pub produces: ColorSet,
    pub produces_colorless: bool,
    pub produces_amount: u8,
    /// Hand-written behavior, or `NONE` if the data alone is sufficient.
    pub behavior: BehaviorId,
    /// "This spell can't be countered."
    pub cant_be_countered: bool,
    /// The back face this card transforms into, if it is a transforming DFC.
    pub transforms_into: Option<CardId>,
    /// The front face this card transformed from, if it is a back face. A
    /// back face exists only on the battlefield (CR 712.4a): leaving it
    /// reverts the object to this card.
    pub transforms_from: Option<CardId>,
    /// The Adventure spell face of this card (CR 715), castable from the
    /// hand while the card waits to be played as its main face.
    pub adventure_face: Option<CardId>,
    /// The main face this Adventure spell belongs to; set on the spell
    /// face. After the Adventure resolves and exiles, the object reverts to
    /// this card and may be played from exile.
    pub adventure_from: Option<CardId>,
    /// Sacrificed as part of tapping for mana — Treasure and its relatives.
    /// Folding the sacrifice into the tap keeps these on the mana-solver fast
    /// path instead of forcing a stack round-trip for every cost payment.
    pub sacrifice_on_tap: bool,
    /// "This permanent enters the battlefield tapped."
    ///
    /// Data rather than a behavior for the same reason `produces` is: it is
    /// what makes an entire cycle of dual lands data-only, and a dual land
    /// cycle appears in every modern set.
    pub enters_tapped: bool,
    /// Set to true once a human (or a test) has confirmed the implementation
    /// matches oracle text. Cards below this bar are excluded from decks by
    /// default so a search never silently runs on unverified rules.
    pub verified: bool,
}

impl CardData {
    /// A card whose rules text is entirely captured by its printed data.
    pub fn is_data_complete(&self) -> bool {
        self.behavior.is_none()
    }

    pub fn is_permanent(&self) -> bool {
        self.types.is_permanent()
    }

    #[inline(always)]
    pub fn is_mana_source(&self) -> bool {
        self.produces_amount > 0
    }
}

/// The per-match card table.
///
/// Built once per game from the two decklists. Cards are interned to a dense
/// `CardId` range so the whole table is contiguous and cache-friendly, and so
/// the match specializer below can precompute what this pool of cards can
/// actually do.
#[derive(Clone, Debug, Default)]
pub struct CardDb {
    cards: Vec<CardData>,
    subtype_names: Vec<String>,
}

impl CardDb {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, card: CardData) -> CardId {
        let id = self.cards.len() as CardId;
        self.cards.push(card);
        id
    }

    #[inline(always)]
    pub fn get(&self, id: CardId) -> &CardData {
        &self.cards[id as usize]
    }

    /// Mutable access, for a set module attaching behaviors after import.
    ///
    /// Only card *contents* may change; ids are positional, so cards must
    /// never be removed or reordered.
    pub fn get_mut(&mut self, id: CardId) -> &mut CardData {
        &mut self.cards[id as usize]
    }

    pub fn len(&self) -> usize {
        self.cards.len()
    }
    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (CardId, &CardData)> {
        self.cards
            .iter()
            .enumerate()
            .map(|(i, c)| (i as CardId, c))
    }

    pub fn find_by_name(&self, name: &str) -> Option<CardId> {
        self.cards
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(name))
            .map(|i| i as CardId)
    }

    pub fn intern_subtype(&mut self, name: &str) -> SubtypeId {
        if let Some(i) = self.subtype_names.iter().position(|s| s == name) {
            return SubtypeId(i as u16);
        }
        self.subtype_names.push(name.to_string());
        SubtypeId((self.subtype_names.len() - 1) as u16)
    }

    pub fn subtype_name(&self, id: SubtypeId) -> &str {
        &self.subtype_names[id.0 as usize]
    }

    pub fn find_subtype(&self, name: &str) -> Option<SubtypeId> {
        self.subtype_names
            .iter()
            .position(|s| s == name)
            .map(|i| SubtypeId(i as u16))
    }

    /// Analyze the closed world of this match and record what the rules engine
    /// can skip.
    ///
    /// This is the specialization pass: a matchup with no continuous P/T effects
    /// never needs to run layer 7c; one with no flash and no instants can
    /// collapse nearly every priority window. Paying the full generality tax on
    /// every event when the card pool provably cannot trigger it is the single
    /// largest avoidable cost in an engine like this.
    pub fn profile(&self) -> MatchProfile {
        let mut p = MatchProfile::default();
        for (_, c) in self.iter() {
            if c.types.has(TypeSet::INSTANT) || c.keywords.has(Keywords::FLASH) {
                p.has_instant_speed = true;
            }
            if c.keywords.0 & (Keywords::FIRST_STRIKE.0 | Keywords::DOUBLE_STRIKE.0) != 0 {
                p.has_first_strike = true;
            }
            if c.keywords.has(Keywords::DEATHTOUCH) {
                p.has_deathtouch = true;
            }
            if c.keywords.has(Keywords::TRAMPLE) {
                p.has_trample = true;
            }
            if c.keywords.0 & Keywords::EVASION.0 != 0 {
                p.has_evasion = true;
            }
            if c.keywords.has(Keywords::PROWESS) {
                p.has_prowess = true;
            }
            if c.types.has(TypeSet::PLANESWALKER) {
                p.has_planeswalkers = true;
            }
            if c.supertypes.has(crate::card::SuperTypes::LEGENDARY) {
                p.has_legendary = true;
            }
            if c.types.has(TypeSet::ENCHANTMENT) {
                p.has_attachments = true;
            }
            if !c.behavior.is_none() {
                // Any bespoke behavior is assumed to be able to do anything
                // until it declares otherwise; conservative by construction, so
                // specialization can never make the engine wrong.
                p.has_custom_behavior = true;
                p.has_attachments = true;
            }
        }
        p
    }
}

/// What this match's card pool can actually do.
///
/// Every field defaults to `false` (nothing happens) and is only ever set *on*
/// by evidence. That direction matters: an incorrect `true` costs performance,
/// an incorrect `false` costs correctness, so the analysis is built so that
/// uncertainty always produces `true`.
#[derive(Clone, Copy, Debug, Default)]
pub struct MatchProfile {
    pub has_instant_speed: bool,
    pub has_first_strike: bool,
    pub has_deathtouch: bool,
    pub has_trample: bool,
    pub has_evasion: bool,
    pub has_planeswalkers: bool,
    pub has_custom_behavior: bool,
    /// Any prowess in the pool. Prowess is implemented generically at the
    /// cast-a-noncreature-spell hook, so this gates that sweep.
    pub has_prowess: bool,
    /// Any legendary card in the pool. Off → the legend-rule scan in
    /// state-based actions is provably dead work.
    pub has_legendary: bool,
    /// Anything in the pool that attaches (auras, equipment). Off → the
    /// orphaned-attachment scan is provably dead work.
    pub has_attachments: bool,
}

impl MatchProfile {
    /// If nothing in the pool can act at instant speed, the only priority
    /// windows that matter are the active player's main phases. This single
    /// check removes the large majority of nodes in a starter-deck matchup and
    /// is what makes full-game solving tractable there.
    pub fn can_collapse_priority(&self) -> bool {
        // Custom behaviors are included conservatively: none today grants an
        // instant-speed action, but the flag is cheap insurance against one
        // that does.
        !self.has_instant_speed && !self.has_custom_behavior
    }

    /// The combat damage step can be a single pass when no first/double strike
    /// exists in the pool (CR 510.4).
    pub fn single_damage_step(&self) -> bool {
        !self.has_first_strike
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_masks_behave() {
        let t = TypeSet::CREATURE.union(TypeSet::ARTIFACT);
        assert!(t.has(TypeSet::CREATURE));
        assert!(t.is_permanent());
        assert!(!TypeSet::INSTANT.is_permanent());
    }

    #[test]
    fn keyword_parsing_roundtrips() {
        assert_eq!(Keywords::parse_one("flying"), Some(Keywords::FLYING));
        assert_eq!(Keywords::parse_one("First strike"), Some(Keywords::FIRST_STRIKE));
        assert_eq!(Keywords::parse_one("Nonsense"), None);
    }

    #[test]
    fn profile_defaults_to_no_specialization() {
        // An empty pool must not claim capabilities it cannot support, but it is
        // also free to collapse everything.
        let db = CardDb::new();
        let p = db.profile();
        assert!(p.can_collapse_priority());
        assert!(p.single_damage_step());
    }
}

// ------------------------------------------------------------------ builders

impl CardData {
    /// Base constructor. Every field a card does not use stays at its inert
    /// default, so adding a new field later cannot silently change existing
    /// cards' behavior.
    pub fn new(name: &str, cost: &str, types: TypeSet) -> Self {
        let mana_cost = ManaCost::parse(cost).unwrap_or_default();
        let mut colors = ColorSet::EMPTY;
        for c in crate::mana::COLORS {
            if mana_cost.colored[c as usize] > 0 {
                colors = colors.union(ColorSet::of(c));
            }
        }
        CardData {
            name: name.to_string(),
            mana_cost,
            colors,
            types,
            supertypes: SuperTypes(0),
            subtypes: Vec::new(),
            power: 0,
            toughness: 0,
            loyalty: 0,
            keywords: Keywords::EMPTY,
            oracle: String::new(),
            produces: ColorSet::EMPTY,
            produces_colorless: false,
            produces_amount: 0,
            behavior: BehaviorId::NONE,
            cant_be_countered: false,
            transforms_into: None,
            transforms_from: None,
            adventure_face: None,
            adventure_from: None,
            sacrifice_on_tap: false,
            enters_tapped: false,
            verified: false,
        }
    }

    pub fn creature(name: &str, cost: &str, power: i16, toughness: i16) -> Self {
        let mut c = Self::new(name, cost, TypeSet::CREATURE);
        c.power = power;
        c.toughness = toughness;
        c
    }

    /// A basic land. Fully described by data — no behavior needed.
    pub fn basic_land(name: &str, color: crate::mana::Color) -> Self {
        let mut c = Self::new(name, "", TypeSet::LAND);
        c.supertypes = SuperTypes::BASIC;
        c.produces = ColorSet::of(color);
        c.produces_amount = 1;
        c.verified = true;
        c
    }

    pub fn with_keywords(mut self, k: Keywords) -> Self {
        self.keywords = self.keywords.union(k);
        self
    }
    pub fn with_oracle(mut self, text: &str) -> Self {
        self.oracle = text.to_string();
        self
    }
    pub fn with_behavior(mut self, b: BehaviorId) -> Self {
        self.behavior = b;
        self
    }

    pub fn with_enters_tapped(mut self) -> Self {
        self.enters_tapped = true;
        self
    }
    pub fn with_mana(mut self, produces: ColorSet, amount: u8) -> Self {
        self.produces = produces;
        self.produces_amount = amount;
        self
    }
    /// Mark the card as checked against its oracle text. Only verified cards are
    /// admitted to a deck by default, so a search never silently runs on rules
    /// nobody confirmed.
    pub fn verified(mut self) -> Self {
        self.verified = true;
        self
    }
}
