//! Card data import.
//!
//! Consumes a compact line-based card format rather than JSON directly, for two
//! reasons: the engine stays dependency-free (a search engine has no business
//! pulling in a JSON parser), and the intermediate format is human-readable, so
//! a card definition can be reviewed and corrected by hand.
//!
//! `scripts/scryfall_to_cards.py` converts a Scryfall set dump into this format.
//!
//! # Format
//!
//! One card per record, fields separated by `|`, records by newline:
//!
//! ```text
//! name | mana_cost | type_line | P/T | keywords | oracle_text
//! Grizzly Bears | {1}{G} | Creature — Bear | 2/2 |  |
//! Serra Angel | {3}{W}{W} | Creature — Angel | 4/4 | Flying,Vigilance |
//! Plains |  | Basic Land — Plains |  |  | ({T}: Add {W}.)
//! ```
//!
//! A card is auto-marked **verified** only when its oracle text is fully
//! accounted for — empty, reminder-text only, or exactly the keywords already
//! parsed from the keyword field. Anything with real rules text imports
//! unverified and needs a behavior written before a deck may use it.

use mtg_core::card::{CardData, CardDb, Keywords, SuperTypes, TypeSet};
use mtg_core::mana::{Color, ColorSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: usize,
    /// Cards whose text was fully covered by data and keywords.
    pub auto_verified: usize,
    /// Cards that parsed but need a hand-written behavior.
    pub needs_behavior: Vec<String>,
    pub errors: Vec<String>,
}

impl ImportReport {
    pub fn summary(&self) -> String {
        format!(
            "imported {} cards: {} auto-verified from data alone, {} need behaviors, {} errors",
            self.imported,
            self.auto_verified,
            self.needs_behavior.len(),
            self.errors.len()
        )
    }
}

/// Parse the card format into a database.
pub fn import(text: &str, db: &mut CardDb) -> ImportReport {
    let mut report = ImportReport {
        imported: 0,
        auto_verified: 0,
        needs_behavior: Vec::new(),
        errors: Vec::new(),
    };

    let mut links: Vec<(mtg_core::ids::CardId, String)> = Vec::new();
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match parse_line(line, db) {
            Ok((card, back_name)) => {
                if card.verified {
                    report.auto_verified += 1;
                } else {
                    report.needs_behavior.push(card.name.clone());
                }
                let id = db.add(card);
                if let Some(back) = back_name {
                    links.push((id, back));
                }
                report.imported += 1;
            }
            Err(e) => report
                .errors
                .push(format!("line {}: {e} ({raw:?})", lineno + 1)),
        }
    }
    // Transform links resolve after every face exists; a dangling link is an
    // error, not a silently un-transformable card.
    for (front, back_name) in links {
        // "ADV:<name>" links an Adventure spell face (CR 715) instead of a
        // transform back.
        if let Some(face_name) = back_name.strip_prefix("ADV:") {
            match db.find_by_name(face_name) {
                Some(face) => {
                    db.get_mut(front).adventure_face = Some(face);
                    db.get_mut(face).adventure_from = Some(front);
                }
                None => report
                    .errors
                    .push(format!("adventure face not found: {face_name}")),
            }
            continue;
        }
        match db.find_by_name(&back_name) {
            Some(back) => {
                db.get_mut(front).transforms_into = Some(back);
                db.get_mut(back).transforms_from = Some(front);
            }
            None => report
                .errors
                .push(format!("transform back face not found: {back_name}")),
        }
    }
    report
}

fn parse_line(line: &str, db: &mut CardDb) -> Result<(CardData, Option<String>), String> {
    let f: Vec<&str> = line.split('|').map(|s| s.trim()).collect();
    if f.len() < 3 {
        return Err("expected at least name|cost|type_line".into());
    }
    let (name, cost, type_line) = (f[0], f[1], f[2]);
    let pt = f.get(3).copied().unwrap_or("");
    let kw_field = f.get(4).copied().unwrap_or("");
    let oracle = f.get(5).copied().unwrap_or("");
    let back = f.get(6).copied().filter(|s| !s.is_empty()).map(String::from);

    if name.is_empty() {
        return Err("empty card name".into());
    }

    let (types, supertypes, subtypes) = parse_type_line(type_line, db)?;
    let mut card = CardData::new(name, cost, types);
    card.supertypes = supertypes;
    card.subtypes = subtypes;
    card.oracle = oracle.to_string();

    // Anything with a printed P/T box gets it — creatures, and Vehicles,
    // whose P/T applies whenever they are animated (CR 208.3).
    if types.has(TypeSet::CREATURE) || !pt.is_empty() {
        let (p, t) = parse_pt(pt)?;
        card.power = p;
        card.toughness = t;
    }

    let mut keywords = Keywords::EMPTY;
    let mut unknown_keywords = Vec::new();
    for k in kw_field.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        match Keywords::parse_one(k) {
            Some(kw) => keywords = keywords.union(kw),
            // A keyword the engine does not model is not a parse error — it is a
            // card that needs a behavior. Silently dropping it would be the bug.
            None => unknown_keywords.push(k.to_string()),
        }
    }
    card.keywords = keywords;

    // Basic lands tap for their namesake color; this is the one piece of
    // "rules text" safe to infer, because it is fixed by the card type itself.
    if supertypes.has(SuperTypes::BASIC) && types.has(TypeSet::LAND) {
        if let Some(c) = basic_land_color(&card.subtypes, db) {
            card.produces = ColorSet::of(c);
            card.produces_amount = 1;
        }
    }

    // Some oracle lines *are* data once the engine has a field for them.
    // Absorbing them here is what makes a dual-land cycle import verified with
    // no code: "This land enters tapped." and "{T}: Add {B} or {G}." together
    // describe the whole card. Each pattern gates on the card types it makes
    // sense for; "can't be countered" applies to spells too.
    for clause in oracle.split(['\n', ';']) {
        absorb_data_line(clause.trim(), &mut card);
    }

    card.verified =
        unknown_keywords.is_empty() && text_is_fully_covered(oracle, keywords, &card, db);
    Ok((card, back))
}

/// If `clause` states a fact the data model has a field for, set the field and
/// return true. The clause list here must match `covered_data_line` exactly:
/// absorbing a line without covering it would leave good cards unverified, and
/// covering one without absorbing it would verify cards whose rules are ignored.
fn absorb_data_line(clause: &str, card: &mut CardData) -> bool {
    if clause == "This land enters tapped." && card.types.has(TypeSet::LAND) {
        card.enters_tapped = true;
        return true;
    }
    if clause == "This spell can't be countered." {
        card.cant_be_countered = true;
        return true;
    }
    if card.types.is_permanent() {
        if let Some(produced) = parse_mana_ability(clause) {
            // A second mana line (e.g. "{T}: Add {C}" plus a conditional filter
            // line) cannot be represented; keep the first and let verification
            // fail on the second, which imports the card unverified.
            if card.produces_amount == 0 && !card.produces_colorless {
                card.produces_amount = 1;
                match produced {
                    Produced::Colors(set) => card.produces = set,
                    Produced::AnyColor => {
                        card.produces = ColorSet::ALL;
                    }
                    Produced::ColorlessAmount(n) => {
                        card.produces_colorless = true;
                        card.produces_amount = n;
                    }
                }
                return true;
            }
        }
    }
    false
}

fn covered_data_line(clause: &str, card: &CardData) -> bool {
    (clause == "This land enters tapped." && card.types.has(TypeSet::LAND))
        || clause == "This spell can't be countered."
        || parse_mana_ability(clause).is_some()
}

enum Produced {
    Colors(ColorSet),
    AnyColor,
    ColorlessAmount(u8),
}

/// Parse "{T}: Add {G}." / "{T}: Add {W} or {U}." / "{T}: Add {C}.".
///
/// Anything beyond one mana of a fixed choice of colors — amounts over one,
/// "any color", riders like "spend this only on..." — returns None and the card
/// goes through the behavior path instead.
fn parse_mana_ability(clause: &str) -> Option<Produced> {
    let rest = clause.strip_prefix("{T}: Add ")?;
    let rest = rest.strip_suffix('.')?;
    if rest == "one mana of any color" {
        return Some(Produced::AnyColor);
    }
    if rest.chars().count() % 3 == 0 && !rest.is_empty() && rest.split("{C}").all(|s| s.is_empty()) {
        let n = (rest.len() / 3) as u8;
        return Some(Produced::ColorlessAmount(n));
    }
    let mut set = ColorSet::EMPTY;
    for part in rest.split(" or ") {
        let sym = part.strip_prefix('{')?.strip_suffix('}')?;
        let color = match sym {
            "W" => Color::White,
            "U" => Color::Blue,
            "B" => Color::Black,
            "R" => Color::Red,
            "G" => Color::Green,
            _ => return None,
        };
        set = set.union(ColorSet::of(color));
    }
    if set == ColorSet::EMPTY {
        None
    } else {
        Some(Produced::Colors(set))
    }
}

/// Whether a card's oracle text adds nothing beyond what the data already
/// encodes.
///
/// Conservative by construction: anything not recognized returns `false`, so an
/// unhandled card imports unverified rather than silently entering a deck with
/// its rules text ignored. That direction matters — a wrong `true` here produces
/// a search that is confidently wrong.
fn text_is_fully_covered(oracle: &str, keywords: Keywords, card: &CardData, db: &CardDb) -> bool {
    let text = oracle.trim();
    if text.is_empty() {
        return true;
    }

    for clause in text.split(['\n', ';']) {
        let c = clause.trim();
        if c.is_empty() {
            continue;
        }
        // Reminder text in parentheses restates a keyword and adds nothing.
        if c.starts_with('(') && c.ends_with(')') {
            continue;
        }
        // Lines that were absorbed into data fields ("enters tapped", plain
        // mana abilities) are covered by construction.
        if covered_data_line(c, card) {
            continue;
        }
        // A line that is just keywords we already parsed. Reminder text comes
        // off *before* the comma split — "Prowess (Whenever you cast a
        // noncreature spell, ...)" contains commas that are not separators.
        let stripped = strip_parentheticals(c);
        let all_known = stripped
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .all(|part| Keywords::parse_one(part).map_or(false, |k| keywords.has(k)));
        if all_known && !stripped.trim().is_empty() {
            continue;
        }
        // Basic land reminder text.
        if card.supertypes.has(SuperTypes::BASIC) && basic_land_color(&card.subtypes, db).is_some()
        {
            continue;
        }
        return false;
    }
    true
}

/// Remove parenthesized reminder text. Parentheses do not nest in oracle text.
fn strip_parentheticals(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0u32;
    for ch in s.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

fn basic_land_color(subtypes: &[mtg_core::card::SubtypeId], db: &CardDb) -> Option<Color> {
    for s in subtypes {
        match db.subtype_name(*s) {
            "Plains" => return Some(Color::White),
            "Island" => return Some(Color::Blue),
            "Swamp" => return Some(Color::Black),
            "Mountain" => return Some(Color::Red),
            "Forest" => return Some(Color::Green),
            _ => {}
        }
    }
    None
}

fn parse_pt(s: &str) -> Result<(i16, i16), String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok((0, 0));
    }
    let (p, t) = s
        .split_once('/')
        .ok_or_else(|| format!("malformed power/toughness: {s:?}"))?;
    // `*` and other variable P/T need a characteristic-defining ability, which
    // means a behavior; parse as 0 and let verification catch it.
    let parse = |v: &str| v.trim().parse::<i16>().unwrap_or(0);
    Ok((parse(p), parse(t)))
}

fn parse_type_line(
    line: &str,
    db: &mut CardDb,
) -> Result<(TypeSet, SuperTypes, Vec<mtg_core::card::SubtypeId>), String> {
    // Scryfall uses an em dash between types and subtypes; accept a hyphen too.
    let (left, right) = match line.split_once('—') {
        Some((l, r)) => (l, r),
        None => match line.split_once(" - ") {
            Some((l, r)) => (l, r),
            None => (line, ""),
        },
    };

    let mut types = TypeSet::default();
    let mut supers = SuperTypes(0);
    for word in left.split_whitespace() {
        match word {
            "Basic" => supers = SuperTypes(supers.0 | SuperTypes::BASIC.0),
            "Legendary" => supers = SuperTypes(supers.0 | SuperTypes::LEGENDARY.0),
            "Snow" => supers = SuperTypes(supers.0 | SuperTypes::SNOW.0),
            "World" => supers = SuperTypes(supers.0 | SuperTypes::WORLD.0),
            "Token" => {}
            other => match TypeSet::parse_one(other) {
                Some(t) => types = types.union(t),
                None => return Err(format!("unknown card type {other:?}")),
            },
        }
    }
    if types.0 == 0 {
        return Err(format!("no card type found in {line:?}"));
    }

    let subtypes = right
        .split_whitespace()
        .map(|s| db.intern_subtype(s))
        .collect();
    Ok((types, supers, subtypes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_a_vanilla_creature_as_verified() {
        let mut db = CardDb::new();
        let r = import("Grizzly Bears | {1}{G} | Creature — Bear | 2/2 | |", &mut db);
        assert_eq!(r.imported, 1);
        assert_eq!(r.auto_verified, 1, "{:?}", r);
        let c = db.get(db.find_by_name("Grizzly Bears").unwrap());
        assert_eq!((c.power, c.toughness), (2, 2));
        assert!(c.verified);
        assert!(c.behavior.is_none(), "vanilla creature should need no behavior");
    }

    #[test]
    fn imports_keyword_only_creatures_as_verified() {
        let mut db = CardDb::new();
        let r = import(
            "Serra Angel | {3}{W}{W} | Creature — Angel | 4/4 | Flying,Vigilance | Flying, vigilance",
            &mut db,
        );
        assert_eq!(r.auto_verified, 1, "{:?}", r);
        let c = db.get(db.find_by_name("Serra Angel").unwrap());
        assert!(c.keywords.has(Keywords::FLYING));
        assert!(c.keywords.has(Keywords::VIGILANCE));
    }

    #[test]
    fn basic_lands_produce_their_color() {
        let mut db = CardDb::new();
        import("Forest | | Basic Land — Forest | | | ({T}: Add {G}.)", &mut db);
        let c = db.get(db.find_by_name("Forest").unwrap());
        assert_eq!(c.produces, ColorSet::of(Color::Green));
        assert_eq!(c.produces_amount, 1);
        assert!(c.verified);
    }

    /// The critical safety property: a card with real rules text must NOT be
    /// auto-verified, because nothing has implemented that text.
    #[test]
    fn cards_with_real_text_import_unverified() {
        let mut db = CardDb::new();
        let r = import(
            "Lightning Bolt | {R} | Instant | | | Lightning Bolt deals 3 damage to any target.",
            &mut db,
        );
        assert_eq!(r.auto_verified, 0);
        assert_eq!(r.needs_behavior, vec!["Lightning Bolt".to_string()]);
        assert!(!db.get(db.find_by_name("Lightning Bolt").unwrap()).verified);
    }

    /// An unmodelled keyword must also block verification rather than being
    /// silently dropped.
    #[test]
    fn unknown_keywords_block_verification() {
        let mut db = CardDb::new();
        let r = import(
            "Weird Thing | {2} | Creature — Robot | 2/2 | Landwalk,Flying | Landwalk, flying",
            &mut db,
        );
        assert_eq!(r.auto_verified, 0, "unknown keyword was silently ignored");
        assert!(!db.get(db.find_by_name("Weird Thing").unwrap()).verified);
    }

    #[test]
    fn malformed_lines_are_reported_not_skipped() {
        let mut db = CardDb::new();
        let r = import("garbage\nAlso | Bad", &mut db);
        assert_eq!(r.imported, 0);
        assert_eq!(r.errors.len(), 2, "{:?}", r.errors);
    }

    #[test]
    fn unknown_card_types_are_errors() {
        let mut db = CardDb::new();
        let r = import("Thing | {1} | Frobnicator — Widget | | |", &mut db);
        assert_eq!(r.imported, 0);
        assert!(r.errors[0].contains("unknown card type"), "{:?}", r.errors);
    }
}
