"""Scryfall bulk data: download it, index it, and look cards up by name.

Scryfall asks that programs use the nightly bulk files instead of hammering the
per-card endpoints, so everything here is built around a local copy. Nothing in
this module talks to the API at request time; `download_bulk` is the only thing
that goes to the network, and it is meant to be run from `install.sh` or a cron.

Two artifacts get built out of the raw dumps:

  cards.json      one entry per *oracle* card (~30k). Gameplay fields in the
                  same shape `game_state.CardInfo` already uses, plus the
                  Scryfall image URIs so the UI never has to look a card up.
  printings.json  every printing of every card, for choosing art. Optional
                  because it is ~10x the size and only the art picker wants it.

Names are the join key between our decklists, the game state and Scryfall, and
players do not type names the way Scryfall spells them. `normalize_name` is
therefore the single place that decides two names are the same card: it folds
case, accents, curly quotes and the various dashes, and drops the back face of a
double-faced card so "Delver of Secrets" finds "Delver of Secrets // Insectile
Aberration".

CLI:
    python scryfall.py download            # oracle cards + index
    python scryfall.py download --all      # also every printing (slow, ~2GB)
    python scryfall.py lookup "Llanowar Elves"
"""

from __future__ import annotations

import argparse
import difflib
import gzip
import json
import re
import shutil
import sys
import unicodedata
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Iterator, Optional

API_BASE = "https://api.scryfall.com"
USER_AGENT = "mtg-llm/0.1 (https://github.com/taoroalin/mtg-llm)"

DATA_DIR = Path(__file__).parent / "data" / "scryfall"

# The bulk kinds we know how to consume. "oracle_cards" is one object per
# distinct card and is all the rules engine needs; "default_cards" is one per
# printing and exists only so we can pick art.
ORACLE_CARDS = "oracle_cards"
DEFAULT_CARDS = "default_cards"
RULINGS = "rulings"

CARDS_INDEX = DATA_DIR / "cards.json"
PRINTINGS_INDEX = DATA_DIR / "printings.json"

COLOR_NAMES = {
    "W": "WHITE",
    "U": "BLUE",
    "B": "BLACK",
    "R": "RED",
    "G": "GREEN",
}

# Formats worth remembering. Scryfall tracks two dozen; carrying them all into
# every card object triples the index size for data no deckbuilder here reads.
LEGALITIES_TO_KEEP = (
    "standard",
    "pioneer",
    "modern",
    "legacy",
    "vintage",
    "pauper",
    "commander",
    "brawl",
)

# Layouts whose "card" is really an art object, a checklist, or a rules insert.
# They share names with real cards and would shadow them in the index.
NON_GAME_LAYOUTS = {
    "art_series",
    "double_faced_token",
    "emblem",
    "planar",
    "scheme",
    "token",
    "vanguard",
}


# --------------------------------------------------------------------------
# name normalization
# --------------------------------------------------------------------------

_DASHES = dict.fromkeys(map(ord, "‐‑‒–—―−"), "-")
_QUOTES = {
    ord("‘"): "'",
    ord("’"): "'",
    ord("“"): '"',
    ord("”"): '"',
}


def normalize_name(name: str) -> str:
    """Fold a card name to the key used for lookups.

    Accents come off because people type "Jotun Grunt" for "Jötun Grunt";
    punctuation is kept but canonicalized, because "Yawgmoth's Will" and
    "Yawgmoths Will" should agree while "Fire // Ice" and "Fire" should not
    collide by accident.
    """
    name = name.strip()
    name = name.translate(_DASHES).translate(_QUOTES)
    name = unicodedata.normalize("NFKD", name)
    name = "".join(c for c in name if not unicodedata.combining(c))
    name = re.sub(r"\s+", " ", name)
    return name.casefold()


def loose_name(name: str) -> str:
    """A name with all punctuation removed, for a last-resort match.

    People type "Atraxa Praetors Voice" and "Yawgmoths Will". Dropping
    punctuation entirely resolves those, but it also merges names that differ
    only in punctuation, so this is only ever consulted after `normalize_name`
    has already missed.
    """
    return re.sub(r"[^a-z0-9 ]", "", normalize_name(name)).strip()


def front_face(name: str) -> str:
    """The half of a split/transform name that players actually say."""
    return name.split("//")[0].strip()


# --------------------------------------------------------------------------
# downloading
# --------------------------------------------------------------------------


def _get_json(url: str) -> Any:
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, "Accept": "application/json"})
    with urllib.request.urlopen(request) as response:
        return json.load(response)


def bulk_metadata(kind: str) -> dict:
    """Describe one bulk file, including where to download it from."""
    for entry in _get_json(f"{API_BASE}/bulk-data")["data"]:
        if entry["type"] == kind:
            return entry
    raise KeyError(f"Scryfall has no bulk data of type {kind!r}")


def _download_uri(meta: dict) -> str:
    """Scryfall serves gzipped JSONL now and plain JSON historically."""
    uri = meta.get("jsonl_download_uri") or meta.get("download_uri")
    if not uri:
        raise KeyError(f"bulk entry {meta.get('type')!r} has no download URI")
    return uri


def _local_path(kind: str, uri: str) -> Path:
    suffix = ".jsonl.gz" if ".jsonl" in uri else ".json"
    return DATA_DIR / f"{kind}{suffix}"


def download_bulk(kind: str, force: bool = False) -> Path:
    """Fetch a bulk file, skipping the transfer when our copy is current.

    Scryfall regenerates these nightly and they are hundreds of megabytes, so
    the `updated_at` stamp is compared before spending the bandwidth.
    """
    DATA_DIR.mkdir(parents=True, exist_ok=True)
    meta = bulk_metadata(kind)
    uri = _download_uri(meta)
    path = _local_path(kind, uri)
    stamp_path = DATA_DIR / f"{kind}.meta.json"

    if not force and path.exists() and stamp_path.exists():
        previous = json.loads(stamp_path.read_text())
        if previous.get("updated_at") == meta["updated_at"]:
            print(f"{kind}: up to date ({meta['updated_at']})")
            return path

    size = meta.get("compressed_size") or meta.get("size") or 0
    print(f"{kind}: downloading {size / 1e6:.0f} MB from {uri}")
    request = urllib.request.Request(uri, headers={"User-Agent": USER_AGENT})
    temporary = path.with_suffix(path.suffix + ".part")
    with urllib.request.urlopen(request) as response, temporary.open("wb") as out:
        shutil.copyfileobj(response, out, length=1 << 20)
    temporary.replace(path)
    stamp_path.write_text(json.dumps(meta, indent=2))
    print(f"{kind}: saved {path} ({path.stat().st_size / 1e6:.0f} MB)")
    return path


def iter_bulk(kind: str) -> Iterator[dict]:
    """Stream card objects out of a downloaded bulk file.

    Streams rather than `json.load`s because default_cards is several gigabytes
    once decompressed and holding it all in memory to build a small index is
    pure waste.
    """
    candidates = [DATA_DIR / f"{kind}.jsonl.gz", DATA_DIR / f"{kind}.json"]
    path = next((p for p in candidates if p.exists()), None)
    if path is None:
        raise FileNotFoundError(
            f"No local copy of Scryfall {kind}. Run: python scryfall.py download"
        )

    if path.suffix == ".gz":
        with gzip.open(path, "rt", encoding="utf-8") as handle:
            for line in handle:
                line = line.strip()
                if line:
                    yield json.loads(line)
    else:
        with path.open(encoding="utf-8") as handle:
            for card in json.load(handle):
                yield card


# --------------------------------------------------------------------------
# index building
# --------------------------------------------------------------------------


def _image_uris(card: dict) -> dict:
    """Image URLs for a card, reaching into the front face when it has one.

    Transform and modal DFCs put `image_uris` on each face instead of the card,
    so a naive `card["image_uris"]` silently yields nothing for exactly the
    cards whose art matters most to get right.
    """
    if card.get("image_uris"):
        return card["image_uris"]
    for face in card.get("card_faces", []):
        if face.get("image_uris"):
            return face["image_uris"]
    return {}


def _face_value(card: dict, key: str) -> Any:
    """Read a printed characteristic off the card or its front face."""
    if key in card:
        return card[key]
    faces = card.get("card_faces") or []
    if faces and key in faces[0]:
        return faces[0][key]
    return None


def _split_type_line(type_line: str) -> tuple[list[str], list[str], list[str]]:
    """Split "Legendary Creature — Elf Druid" into super/types/subtypes."""
    type_line = (type_line or "").split("//")[0].strip()
    left, _, right = type_line.partition("—")
    if not right:
        left, _, right = type_line.partition("-")
    words = left.split()
    supertypes = [w for w in words if w in ("Basic", "Legendary", "Snow", "World", "Ongoing", "Host", "Elite")]
    types = [w for w in words if w not in supertypes]
    subtypes = right.split()
    return supertypes, types, subtypes


def card_to_gameplay_info(card: dict) -> dict:
    """Project a Scryfall card onto the `CardInfo` shape the engine already uses.

    Keeping the existing field names means prompting, deckbuilding and the game
    state keep working unchanged when the database swaps from MTGJSON to
    Scryfall — the swap is meant to change where data comes from, not what the
    rest of the program sees.
    """
    supertypes, types, subtypes = _split_type_line(card.get("type_line", ""))
    text = _face_value(card, "oracle_text") or ""
    if card.get("card_faces") and not card.get("oracle_text"):
        # Both halves are gameplay-relevant for split, adventure and MDFCs.
        text = "\n//\n".join(f.get("oracle_text", "") for f in card["card_faces"])

    legalities = [
        fmt
        for fmt in LEGALITIES_TO_KEEP
        if card.get("legalities", {}).get(fmt) == "legal"
    ]

    info: dict[str, Any] = {
        "name": card["name"],
        "manaCost": _face_value(card, "mana_cost") or "",
        # Scryfall reports cmc as a float; only un-cards have a fractional one,
        # and CardInfo has always declared it an int.
        "manaValue": int(cmc) if (cmc := card.get("cmc", 0)) == int(cmc) else cmc,
        "colors": [COLOR_NAMES[c] for c in (_face_value(card, "colors") or []) if c in COLOR_NAMES],
        "colorIdentity": card.get("color_identity", []),
        "types": types,
        "text": text,
        "legalities": legalities,
        "layout": card.get("layout", "normal"),
        "scryfall_id": card.get("id"),
        "set": card.get("set"),
        "number": card.get("collector_number"),
        "image_uris": {
            key: uri
            for key, uri in _image_uris(card).items()
            if key in ("small", "normal", "large", "art_crop", "png")
        },
    }
    if supertypes:
        info["supertypes"] = supertypes
    if subtypes:
        info["subtypes"] = subtypes
    for key, scryfall_key in (("power", "power"), ("toughness", "toughness"), ("loyalty", "loyalty")):
        value = _face_value(card, scryfall_key)
        if value is not None:
            info[key] = value
    return info


def _is_game_card(card: dict) -> bool:
    if card.get("layout") in NON_GAME_LAYOUTS:
        return False
    # Un-sets and other joke products are not playable in any format we care
    # about and collide with real card names ("Look at Me, I'm the DCI").
    if card.get("set_type") == "funny":
        return False
    return True


def build_card_index(include_funny: bool = False) -> Path:
    """Turn the oracle_cards dump into `cards.json`."""
    cards: dict[str, dict] = {}
    skipped = 0
    for card in iter_bulk(ORACLE_CARDS):
        if not include_funny and not _is_game_card(card):
            skipped += 1
            continue
        cards[card["name"]] = card_to_gameplay_info(card)

    DATA_DIR.mkdir(parents=True, exist_ok=True)
    CARDS_INDEX.write_text(json.dumps({"data": cards}, ensure_ascii=False))
    print(f"cards.json: {len(cards)} cards ({skipped} non-game objects skipped)")
    return CARDS_INDEX


def build_printings_index() -> Path:
    """Turn the default_cards dump into `printings.json`, keyed by card name.

    Only the fields the art picker sorts on are kept. The full dump is ~2GB
    decompressed; this comes out around 1% of that.
    """
    printings: dict[str, list[dict]] = {}
    for card in iter_bulk(DEFAULT_CARDS):
        if not _is_game_card(card):
            continue
        images = _image_uris(card)
        if not images.get("normal"):
            continue
        price = card.get("prices", {}).get("usd")
        printings.setdefault(card["name"], []).append(
            {
                "set": card.get("set"),
                "set_name": card.get("set_name"),
                "number": card.get("collector_number"),
                "artist": card.get("artist"),
                "full_art": bool(card.get("full_art")),
                "lang": card.get("lang"),
                "released_at": card.get("released_at"),
                "price": float(price) if price else None,
                "image": images["normal"],
                "image_small": images.get("small"),
            }
        )

    DATA_DIR.mkdir(parents=True, exist_ok=True)
    PRINTINGS_INDEX.write_text(json.dumps(printings, ensure_ascii=False))
    total = sum(len(v) for v in printings.values())
    print(f"printings.json: {total} printings across {len(printings)} cards")
    return PRINTINGS_INDEX


# --------------------------------------------------------------------------
# lookup
# --------------------------------------------------------------------------


@dataclass
class CardDatabase:
    """Name -> card lookup over the built index.

    Lookup is deliberately forgiving on the way in (normalized keys, front-face
    aliases) and exact on the way out: `resolve` always returns Scryfall's
    spelling, so everything downstream — decklists, game state, image URLs —
    agrees on one canonical name per card.
    """

    cards: dict[str, dict] = field(default_factory=dict)
    _by_key: dict[str, str] = field(default_factory=dict, repr=False)
    _by_loose: dict[str, str] = field(default_factory=dict, repr=False)
    _printings: Optional[dict[str, list[dict]]] = field(default=None, repr=False)

    @classmethod
    def load(cls, path: Path = CARDS_INDEX) -> "CardDatabase":
        if not path.exists():
            raise FileNotFoundError(
                f"{path} not found. Run: python scryfall.py download"
            )
        data = json.loads(path.read_text())
        cards = data["data"] if "data" in data else data
        return cls.from_cards(cards)

    @classmethod
    def from_cards(cls, cards: dict[str, dict]) -> "CardDatabase":
        self = cls(cards=cards)
        # Full names first, face aliases second, so an alias can never shadow a
        # card that really is named that ("Ice" the alias vs. a card named Ice).
        for name in cards:
            self._register_name(name)
        for name in cards:
            self._register_faces(name)
        return self

    def _register(self, name: str) -> None:
        self._register_name(name)
        self._register_faces(name)

    def _register_name(self, name: str) -> None:
        self._by_key[normalize_name(name)] = name
        self._by_loose[loose_name(name)] = name

    def _register_faces(self, name: str) -> None:
        """Alias each half of a split/transform/adventure name to the whole."""
        for face in (part.strip() for part in name.split("//")):
            if face and face != name:
                self._by_key.setdefault(normalize_name(face), name)
                self._by_loose.setdefault(loose_name(face), name)

    def add(self, name: str, info: dict) -> None:
        """Register a card the dump does not have, such as a token."""
        self.cards[name] = info
        self._register(name)

    def __contains__(self, name: str) -> bool:
        return normalize_name(name) in self._by_key

    def __len__(self) -> int:
        return len(self.cards)

    def resolve(self, name: str) -> Optional[str]:
        """Canonical Scryfall name for a user-typed name, or None."""
        for key in (name, front_face(name)):
            canonical = self._by_key.get(normalize_name(key))
            if canonical is not None:
                return canonical
        for key in (name, front_face(name)):
            canonical = self._by_loose.get(loose_name(key))
            if canonical is not None:
                return canonical
        return None

    def get(self, name: str) -> Optional[dict]:
        canonical = self.resolve(name)
        return self.cards[canonical] if canonical else None

    def suggest(self, name: str, limit: int = 5) -> list[str]:
        """Close names, for telling a user what they probably meant."""
        matches = difflib.get_close_matches(
            normalize_name(name), self._by_key.keys(), n=limit, cutoff=0.7
        )
        return [self._by_key[m] for m in matches]

    def image_url(self, name: str, size: str = "normal") -> Optional[str]:
        info = self.get(name)
        if not info:
            return None
        images = info.get("image_uris") or {}
        return images.get(size) or images.get("normal")

    # -- printings -------------------------------------------------------

    @property
    def printings(self) -> dict[str, list[dict]]:
        """Every printing per card; empty when the optional index is absent."""
        if self._printings is None:
            if PRINTINGS_INDEX.exists():
                self._printings = json.loads(PRINTINGS_INDEX.read_text())
            else:
                self._printings = {}
        return self._printings

    def printings_for(self, name: str) -> list[dict]:
        canonical = self.resolve(name)
        if canonical is None:
            return []
        return self.printings.get(canonical, [])


_DATABASE: Optional[CardDatabase] = None


def database() -> CardDatabase:
    """Process-wide card database, loaded once."""
    global _DATABASE
    if _DATABASE is None:
        _DATABASE = CardDatabase.load()
    return _DATABASE


def is_available() -> bool:
    return CARDS_INDEX.exists()


# --------------------------------------------------------------------------
# CLI
# --------------------------------------------------------------------------


def main(argv: Optional[list[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)

    download = sub.add_parser("download", help="download bulk data and build the index")
    download.add_argument("--all", action="store_true", help="also download every printing (~2GB) for art selection")
    download.add_argument("--force", action="store_true", help="re-download even if the local copy is current")

    index = sub.add_parser("index", help="rebuild indexes from already-downloaded dumps")
    index.add_argument("--all", action="store_true", help="also rebuild the printings index")

    lookup = sub.add_parser("lookup", help="print what we know about a card")
    lookup.add_argument("name")

    args = parser.parse_args(argv)

    if args.command == "download":
        download_bulk(ORACLE_CARDS, force=args.force)
        build_card_index()
        if args.all:
            download_bulk(DEFAULT_CARDS, force=args.force)
            build_printings_index()
        return 0

    if args.command == "index":
        build_card_index()
        if args.all:
            build_printings_index()
        return 0

    if args.command == "lookup":
        db = database()
        info = db.get(args.name)
        if info is None:
            suggestions = db.suggest(args.name)
            print(f"No card named {args.name!r}.", file=sys.stderr)
            if suggestions:
                print("Did you mean: " + ", ".join(suggestions), file=sys.stderr)
            return 1
        print(json.dumps(info, indent=2, ensure_ascii=False))
        return 0

    return 1


if __name__ == "__main__":
    sys.exit(main())
