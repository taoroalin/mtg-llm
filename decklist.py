"""Decklists written as card names, resolved against the Scryfall database.

A deck should be something you can paste in from Arena, MTGO, Moxfield or a
forum post. Those formats differ in punctuation, not in substance, so
`parse_decklist_text` accepts all of them and throws away the parts that only
matter to a collection tracker (set codes, collector numbers, foil markers).

Resolution is separated from parsing on purpose. Parsing tells you what the
player wrote; resolution tells you which of those are real cards. A deck with a
typo in it is not an error to raise and forget — `ResolvedDeck.unresolved`
carries every failure along with suggestions, so a UI can show "did you mean
Lightning Bolt?" instead of a stack trace.

CLI:
    python decklist.py check assets/decks/burn.txt
    python decklist.py convert assets/decks/burn.txt -o assets/decks/burn.json
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Iterable, Optional

import scryfall

# Decks live in two places: `decks/` holds the ones checked into the repo, and
# `assets/example_decks/` holds whatever `process_assets.py` generated locally.
# Searching both means a fresh clone has decks to play with before anything has
# been downloaded.
DECK_DIRS = (
    Path(__file__).parent / "decks",
    Path(__file__).parent / "assets" / "example_decks",
)

MAINBOARD = "mainboard"
SIDEBOARD = "sideboard"
COMMANDER = "commander"

# Headers that switch which pile the following lines go into. Arena writes
# "Deck"/"Sideboard"/"Commander"; MTGO and Moxfield exports vary the wording.
SECTION_HEADERS = {
    "deck": MAINBOARD,
    "deck:": MAINBOARD,
    "main": MAINBOARD,
    "maindeck": MAINBOARD,
    "mainboard": MAINBOARD,
    "sideboard": SIDEBOARD,
    "sideboard:": SIDEBOARD,
    "sb": SIDEBOARD,
    "commander": COMMANDER,
    "commander:": COMMANDER,
}

# Piles we parse but do not play with.
IGNORED_SECTIONS = {"maybeboard", "considering", "tokens"}

# "4 Lightning Bolt (M10) 146 *F*" and every simpler form of the same line.
LINE = re.compile(
    r"""^
    (?:(?P<count>\d+)\s*[xX]?\s+)?      # count, optionally "4x"
    (?P<name>.+?)                        # the card name
    (?:\s+\((?P<set>[A-Za-z0-9_]{2,6})\)  # optional (SET) collector-number
       (?:\s+(?P<number>[A-Za-z0-9\-★]+))?)?
    (?:\s+\*[^*]*\*)*                    # optional *F*, *E* style markers
    \s*$""",
    re.VERBOSE,
)


@dataclass
class DeckEntry:
    """One line of a decklist, before we know whether the card exists."""

    name: str
    count: int
    section: str = MAINBOARD
    set_code: Optional[str] = None
    number: Optional[str] = None


@dataclass
class UnresolvedCard:
    """A name that is not in the database, and what it might have meant."""

    name: str
    count: int
    section: str
    suggestions: list[str] = field(default_factory=list)

    def __str__(self) -> str:
        hint = f" Did you mean: {', '.join(self.suggestions)}?" if self.suggestions else ""
        return f"{self.count} {self.name!r} ({self.section}) is not a known card.{hint}"


@dataclass
class ResolvedDeck:
    """A decklist whose names have been checked against the card database."""

    mainboard: dict[str, int] = field(default_factory=dict)
    sideboard: dict[str, int] = field(default_factory=dict)
    commanders: list[str] = field(default_factory=list)
    unresolved: list[UnresolvedCard] = field(default_factory=list)
    name: str = ""

    @property
    def is_valid(self) -> bool:
        return not self.unresolved

    @property
    def size(self) -> int:
        return sum(self.mainboard.values())

    def raise_for_unresolved(self) -> "ResolvedDeck":
        if self.unresolved:
            raise ValueError(
                f"{len(self.unresolved)} unknown card(s) in decklist {self.name or '<text>'}:\n  "
                + "\n  ".join(str(card) for card in self.unresolved)
            )
        return self

    def to_dict(self) -> dict:
        return {"mainboard": self.mainboard, "sideboard": self.sideboard}

    def to_decklist(self):
        """Build the `game_state.DeckList` the engine plays with.

        Imported lazily so decklists can be parsed and validated by tools that
        have no reason to pull in the whole game state module.
        """
        import game_state

        self.raise_for_unresolved()
        return game_state.DeckList(mainboard=dict(self.mainboard), sideboard=dict(self.sideboard))


def parse_decklist_text(text: str) -> list[DeckEntry]:
    """Read a decklist in any of the common text formats.

    Unparseable lines are dropped rather than guessed at; a line that does not
    look like "<count> <name>" is almost always a title, a URL or a price
    column, and inventing a card from it is worse than ignoring it.
    """
    entries: list[DeckEntry] = []
    section = MAINBOARD
    # Arena exports separate the maindeck from the sideboard with a blank line
    # and no header at all, so a blank line arms an implicit switch.
    blank_run = 0

    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line:
            blank_run += 1
            continue
        if line.startswith("//") or line.startswith("#"):
            continue

        # "SB: 4 Lightning Bolt" — MTGO marks sideboard per line.
        forced_section = None
        if line.upper().startswith("SB:"):
            forced_section = SIDEBOARD
            line = line[3:].strip()

        header = line.rstrip(":").strip().lower()
        if header in SECTION_HEADERS:
            section = SECTION_HEADERS[header]
            blank_run = 0
            continue
        if header in IGNORED_SECTIONS:
            section = header
            blank_run = 0
            continue
        if section in IGNORED_SECTIONS:
            continue

        match = LINE.match(line)
        if not match:
            continue
        name = match.group("name").strip().strip(",")
        if not name:
            continue

        if forced_section is None and blank_run and section == MAINBOARD and entries:
            section = SIDEBOARD
        blank_run = 0

        entries.append(
            DeckEntry(
                name=name,
                count=int(match.group("count") or 1),
                section=forced_section or section,
                set_code=match.group("set"),
                number=match.group("number"),
            )
        )

    return entries


def parse_decklist_json(data: dict) -> list[DeckEntry]:
    """Read the `{"mainboard": {...}, "sideboard": {...}}` form we store."""
    entries = []
    for section in (MAINBOARD, SIDEBOARD, COMMANDER):
        for name, count in (data.get(section) or {}).items():
            entries.append(DeckEntry(name=name, count=int(count), section=section))
    return entries


def resolve_entries(
    entries: Iterable[DeckEntry],
    db: Optional[scryfall.CardDatabase] = None,
    name: str = "",
) -> ResolvedDeck:
    """Map parsed names onto canonical card names.

    Counts accumulate rather than overwrite: decklists routinely list the same
    card twice when copies come from different printings, and silently keeping
    the last line would quietly build a 56-card deck.
    """
    db = db or scryfall.database()
    deck = ResolvedDeck(name=name)

    for entry in entries:
        canonical = db.resolve(entry.name)
        if canonical is None:
            deck.unresolved.append(
                UnresolvedCard(
                    name=entry.name,
                    count=entry.count,
                    section=entry.section,
                    suggestions=db.suggest(entry.name),
                )
            )
            continue

        if entry.section == COMMANDER:
            deck.commanders.append(canonical)
            # A commander is part of the deck's 100 cards, so it also belongs in
            # the library the engine shuffles.
            deck.mainboard[canonical] = deck.mainboard.get(canonical, 0) + entry.count
        elif entry.section == SIDEBOARD:
            deck.sideboard[canonical] = deck.sideboard.get(canonical, 0) + entry.count
        else:
            deck.mainboard[canonical] = deck.mainboard.get(canonical, 0) + entry.count

    return deck


def resolve_decklist_text(text: str, db: Optional[scryfall.CardDatabase] = None, name: str = "") -> ResolvedDeck:
    return resolve_entries(parse_decklist_text(text), db=db, name=name)


def find_deck(name: str) -> Optional[Path]:
    """Locate a deck by bare name, e.g. `find_deck("Boros Energy")`."""
    for directory in DECK_DIRS:
        for suffix in (".txt", ".json"):
            candidate = directory / f"{name}{suffix}"
            if candidate.exists():
                return candidate
    return None


def load(path: str | Path, db: Optional[scryfall.CardDatabase] = None) -> ResolvedDeck:
    """Load a deck from a `.txt` or `.json` file, or by name, and resolve it."""
    path = Path(path)
    if not path.exists():
        found = find_deck(path.stem if path.suffix else path.name)
        if found is not None:
            path = found
    if not path.exists():
        raise FileNotFoundError(f"No decklist at {path}")

    if path.suffix.lower() == ".json":
        entries = parse_decklist_json(json.loads(path.read_text()))
    else:
        entries = parse_decklist_text(path.read_text())
    return resolve_entries(entries, db=db, name=path.stem)


def available_decks() -> list[str]:
    """Names of every deck we can load."""
    names = set()
    for directory in DECK_DIRS:
        if directory.exists():
            names.update(p.stem for p in directory.iterdir() if p.suffix.lower() in (".json", ".txt"))
    return sorted(names)


def format_report(deck: ResolvedDeck) -> str:
    lines = [
        f"{deck.name or 'decklist'}: {deck.size} cards"
        f" ({len(deck.mainboard)} distinct), sideboard {sum(deck.sideboard.values())}"
    ]
    if deck.commanders:
        lines.append("commander: " + ", ".join(deck.commanders))
    # A miscounted deck resolves perfectly cleanly, so the size is worth saying
    # out loud — it is the mistake that actually happens when hand-editing.
    legal_sizes = (100,) if deck.commanders else (40, 60)
    if deck.size not in legal_sizes:
        lines.append(f"  warning: {deck.size} cards in the maindeck (expected {' or '.join(map(str, legal_sizes))})")
    if sum(deck.sideboard.values()) > 15:
        lines.append(f"  warning: {sum(deck.sideboard.values())} cards in the sideboard (max 15)")
    for card in deck.unresolved:
        lines.append("  " + str(card))
    return "\n".join(lines)


def main(argv: Optional[list[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)

    check = sub.add_parser("check", help="resolve a decklist and report unknown cards")
    check.add_argument("path")

    convert = sub.add_parser("convert", help="convert a text decklist to our JSON form")
    convert.add_argument("path")
    convert.add_argument("-o", "--output")

    sub.add_parser("list", help="list every deck we can load")

    args = parser.parse_args(argv)

    if args.command == "list":
        for name in available_decks():
            print(name)
        return 0

    deck = load(args.path)

    if args.command == "check":
        print(format_report(deck))
        return 0 if deck.is_valid else 1

    if args.command == "convert":
        if not deck.is_valid:
            print(format_report(deck), file=sys.stderr)
            return 1
        output = Path(args.output) if args.output else Path(args.path).with_suffix(".json")
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(json.dumps(deck.to_dict(), indent=4))
        print(f"wrote {output}")
        return 0

    return 1


if __name__ == "__main__":
    sys.exit(main())
