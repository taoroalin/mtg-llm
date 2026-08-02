"""Tests for the Scryfall card database, decklists and the rules index.

The name-resolution tests use a hand-built database rather than the downloaded
one so they pin behavior — that "Fire" resolves to "Fire // Ice" is a decision,
not an accident of whatever Scryfall shipped last night. The tests that do need
the real download skip themselves when it is absent.
"""

import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import comprehensive_rules
import decklist
import scryfall


def make_card(name, **overrides):
    card = {
        "name": name,
        "manaCost": "{R}",
        "manaValue": 1,
        "colors": ["RED"],
        "types": ["Instant"],
        "text": "",
        "image_uris": {"normal": f"https://cards.scryfall.io/normal/{name}.jpg"},
    }
    card.update(overrides)
    return card


@pytest.fixture
def db():
    return scryfall.CardDatabase.from_cards(
        {
            name: make_card(name)
            for name in [
                "Lightning Bolt",
                "Fire // Ice",
                "Jötun Grunt",
                "Yawgmoth's Will",
                "Atraxa, Praetors' Voice",
                "Mountain",
            ]
        }
    )


class TestNameResolution:
    def test_exact(self, db):
        assert db.resolve("Lightning Bolt") == "Lightning Bolt"

    def test_case_insensitive(self, db):
        assert db.resolve("lightning bolt") == "Lightning Bolt"

    def test_accents_optional(self, db):
        assert db.resolve("Jotun Grunt") == "Jötun Grunt"

    def test_apostrophes_optional(self, db):
        assert db.resolve("Yawgmoths Will") == "Yawgmoth's Will"
        assert db.resolve("Atraxa, Praetors Voice") == "Atraxa, Praetors' Voice"

    def test_curly_apostrophe(self, db):
        assert db.resolve("Yawgmoth’s Will") == "Yawgmoth's Will"

    def test_either_half_of_a_split_card(self, db):
        assert db.resolve("Fire") == "Fire // Ice"
        assert db.resolve("Ice") == "Fire // Ice"
        assert db.resolve("Fire // Ice") == "Fire // Ice"

    def test_unknown(self, db):
        assert db.resolve("Not A Card") is None

    def test_suggestions_for_a_typo(self, db):
        assert "Lightning Bolt" in db.suggest("Lightnin Bolt")

    def test_a_real_card_beats_a_face_alias(self):
        # "Ice" as a card in its own right must win over the alias from
        # "Fire // Ice", whichever order they are registered in.
        db = scryfall.CardDatabase.from_cards(
            {"Fire // Ice": make_card("Fire // Ice"), "Ice": make_card("Ice")}
        )
        assert db.resolve("Ice") == "Ice"

    def test_image_url(self, db):
        assert db.image_url("lightning bolt").endswith("Lightning Bolt.jpg")
        assert db.image_url("Not A Card") is None

    def test_added_cards_are_resolvable(self, db):
        db.add("Goblin", make_card("Goblin", isToken=True))
        assert db.resolve("goblin") == "Goblin"


class TestGameplayProjection:
    def test_type_line_split(self):
        card = scryfall.card_to_gameplay_info(
            {
                "name": "Steel Leaf Champion",
                "type_line": "Legendary Creature — Elf Druid",
                "cmc": 3.0,
                "mana_cost": "{G}{G}{G}",
                "colors": ["G"],
                "power": "5",
                "toughness": "4",
                "oracle_text": "Menace",
                "legalities": {"modern": "legal", "standard": "not_legal"},
            }
        )
        assert card["supertypes"] == ["Legendary"]
        assert card["types"] == ["Creature"]
        assert card["subtypes"] == ["Elf", "Druid"]
        assert card["manaValue"] == 3
        assert isinstance(card["manaValue"], int)
        assert card["colors"] == ["GREEN"]
        assert card["legalities"] == ["modern"]

    def test_double_faced_card_uses_the_front_face(self):
        card = scryfall.card_to_gameplay_info(
            {
                "name": "Delver of Secrets // Insectile Aberration",
                "type_line": "Creature — Human Wizard // Creature — Human Insect",
                "cmc": 1.0,
                "layout": "transform",
                "card_faces": [
                    {
                        "mana_cost": "{U}",
                        "oracle_text": "Front text",
                        "power": "1",
                        "toughness": "1",
                        "colors": ["U"],
                        "image_uris": {"normal": "front.jpg"},
                    },
                    {"oracle_text": "Flying", "power": "3", "toughness": "2"},
                ],
            }
        )
        assert card["manaCost"] == "{U}"
        assert card["power"] == "1"
        assert card["image_uris"]["normal"] == "front.jpg"
        # Both halves are gameplay-relevant, so both texts are carried.
        assert "Front text" in card["text"] and "Flying" in card["text"]


class TestDecklistParsing:
    def test_counts_and_names(self):
        entries = decklist.parse_decklist_text("4 Lightning Bolt\n2x Mountain\nSol Ring\n")
        assert [(e.count, e.name) for e in entries] == [
            (4, "Lightning Bolt"),
            (2, "Mountain"),
            (1, "Sol Ring"),
        ]

    def test_set_and_collector_number_are_stripped(self):
        entry = decklist.parse_decklist_text("4 Goblin Guide (ZEN) 125 *F*")[0]
        assert entry.name == "Goblin Guide"
        assert entry.set_code == "ZEN"
        assert entry.number == "125"

    def test_comments_are_ignored(self):
        assert decklist.parse_decklist_text("// a deck\n# also a comment\n4 Mountain\n")[0].name == "Mountain"

    def test_explicit_sideboard_header(self):
        entries = decklist.parse_decklist_text("Deck\n4 Mountain\n\nSideboard\n2 Pyroblast\n")
        assert entries[-1].section == decklist.SIDEBOARD

    def test_mtgo_per_line_sideboard(self):
        entries = decklist.parse_decklist_text("4 Mountain\nSB: 2 Pyroblast\n")
        assert entries[-1].section == decklist.SIDEBOARD
        assert entries[-1].name == "Pyroblast"

    def test_arena_blank_line_starts_the_sideboard(self):
        entries = decklist.parse_decklist_text("4 Mountain\n\n2 Pyroblast\n")
        assert entries[-1].section == decklist.SIDEBOARD

    def test_maybeboard_is_dropped(self):
        entries = decklist.parse_decklist_text("Deck\n4 Mountain\nMaybeboard\n1 Black Lotus\n")
        assert [e.name for e in entries] == ["Mountain"]

    def test_a_name_only_line_is_not_invented_from_junk(self):
        # A URL is not a card, and guessing one from it is worse than dropping.
        entries = decklist.parse_decklist_text("4 Mountain\n")
        assert len(entries) == 1


class TestDecklistResolution:
    def test_duplicate_lines_accumulate(self, db):
        deck = decklist.resolve_decklist_text("2 Mountain\n2 Mountain\n", db=db)
        assert deck.mainboard == {"Mountain": 4}

    def test_names_come_back_canonical(self, db):
        deck = decklist.resolve_decklist_text("4 jotun grunt\n", db=db)
        assert deck.mainboard == {"Jötun Grunt": 4}

    def test_unknown_cards_are_reported_not_raised(self, db):
        deck = decklist.resolve_decklist_text("4 Lightnin Bolt\n", db=db)
        assert not deck.is_valid
        assert deck.unresolved[0].name == "Lightnin Bolt"
        assert "Lightning Bolt" in deck.unresolved[0].suggestions

    def test_raise_for_unresolved(self, db):
        deck = decklist.resolve_decklist_text("4 Lightnin Bolt\n", db=db)
        with pytest.raises(ValueError, match="Lightnin Bolt"):
            deck.raise_for_unresolved()

    def test_commander_is_also_in_the_library(self, db):
        deck = decklist.resolve_decklist_text(
            "Commander\n1 Atraxa, Praetors Voice\n\nDeck\n1 Mountain\n", db=db
        )
        assert deck.commanders == ["Atraxa, Praetors' Voice"]
        assert deck.mainboard["Atraxa, Praetors' Voice"] == 1


class TestRulesParsing:
    TEXT = "\n".join(
        [
            "Magic: The Gathering Comprehensive Rules",
            "",
            "1. Game Concepts",
            "5. Turn Structure",
            "",
            "100.1. These Magic rules apply to any Magic game.",
            "100.1a A two-player game is a game that begins with only two players.",
            "",
            "509.2. Second, the active player gets priority.",
            "    Example: an indented continuation.",
            "",
            "Glossary",
            "",
            "Deathtouch",
            "A keyword ability that causes damage to be especially effective.",
            "",
            "Credits",
        ]
    )

    def test_rules_are_split_by_number(self):
        rules = comprehensive_rules.parse_rules(self.TEXT)
        assert rules["100.1"]["text"].startswith("These Magic rules apply")
        assert rules["100.1a"]["text"].startswith("A two-player game")

    def test_section_comes_from_the_rule_number(self):
        rules = comprehensive_rules.parse_rules(self.TEXT)
        assert rules["100.1"]["section"] == "1. Game Concepts"
        assert rules["509.2"]["section"] == "5. Turn Structure"

    def test_continuation_lines_stay_with_their_rule(self):
        rules = comprehensive_rules.parse_rules(self.TEXT)
        assert "Example: an indented continuation." in rules["509.2"]["text"]

    def test_glossary(self):
        glossary = comprehensive_rules.parse_glossary(self.TEXT)
        assert glossary["Deathtouch"].startswith("A keyword ability")
        assert "Credits" not in glossary

    def test_subrules_are_ordered(self):
        rules = comprehensive_rules.Rules(rules=comprehensive_rules.parse_rules(self.TEXT))
        assert [r["rule"] for r in rules.subrules("100")] == ["100.1", "100.1a"]

    def test_search_requires_every_word(self):
        rules = comprehensive_rules.Rules(rules=comprehensive_rules.parse_rules(self.TEXT))
        assert [r["rule"] for r in rules.search("active player priority")] == ["509.2"]
        assert rules.search("active player nonexistent") == []


@pytest.mark.skipif(not scryfall.is_available(), reason="Scryfall data not downloaded")
class TestAgainstRealData:
    def test_well_known_cards_resolve(self):
        db = scryfall.database()
        for name in ["Lightning Bolt", "Black Lotus", "Sol Ring", "Island"]:
            assert db.resolve(name) == name
            assert db.image_url(name)

    def test_shipped_decks_are_valid(self):
        decks = decklist.available_decks()
        assert decks, "no decks found"
        for name in decks:
            deck = decklist.load(name)
            assert deck.is_valid, decklist.format_report(deck)


@pytest.mark.skipif(not comprehensive_rules.is_available(), reason="Rules not downloaded")
class TestAgainstRealRules:
    def test_rules_the_engine_cites(self):
        rules = comprehensive_rules.rules()
        # These are the rules `engine/README.md` claims conformance with; if a
        # rule number moves, the claim needs re-checking rather than trusting.
        for number in ["603.1", "510.4", "514.1", "704.5j", "509.2", "106.4"]:
            assert rules.rule(number), f"missing rule {number}"

    def test_glossary_defines_keywords(self):
        rules = comprehensive_rules.rules()
        for keyword in ["Deathtouch", "Trample", "Flying", "Lifelink"]:
            assert rules.define(keyword), f"missing glossary entry for {keyword}"
