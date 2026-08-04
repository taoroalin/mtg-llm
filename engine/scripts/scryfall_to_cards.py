#!/usr/bin/env python3
"""Convert a Scryfall set dump into the engine's card import format.

Usage:
    curl 'https://api.scryfall.com/cards/search?q=set:fin&format=json' > data/fin.json
    python3 scripts/scryfall_to_cards.py data/fin.json > data/fin.cards

Handles Scryfall's paginated search output (`{"data": [...], "has_more": ...}`),
a bare list of card objects, or several concatenated pages.

Deliberately does not try to interpret rules text. Its job is to move printed
characteristics across faithfully; the Rust importer then decides which cards are
fully described by that data and which need a behavior written. Guessing here
would defeat the whole point of the `verified` gate.
"""

import json
import sys


def flatten(doc):
    """Yield card objects from whatever shape the dump is in."""
    if isinstance(doc, list):
        for item in doc:
            yield from flatten(item)
    elif isinstance(doc, dict):
        if "data" in doc and isinstance(doc["data"], list):
            for c in doc["data"]:
                yield c
        elif "object" in doc and doc["object"] == "card":
            yield doc
        else:
            # An unrecognized object is reported rather than dropped: silently
            # skipping cards would produce a quietly incomplete set.
            print(f"warning: skipping unrecognized object", file=sys.stderr)


def clean(s):
    """Strip field separators and newlines so one card stays on one line."""
    if not s:
        return ""
    return s.replace("|", "/").replace("\n", "; ").replace("\r", "").strip()


def card_faces(card):
    """Yield (name, face, parent, transforms_into) per face.

    Transforming cards emit BOTH faces as separate rows; the front face's
    seventh column names the back face so the importer can link them.
    """
    if "card_faces" in card and card.get("layout") in (
        "transform",
        "modal_dfc",
        "double_faced_token",
    ):
        faces = card["card_faces"]
        names = [f.get("name", "") for f in faces]
        rows = []
        for i, face in enumerate(faces):
            link = names[1] if i == 0 and card.get("layout") == "transform" else ""
            rows.append((names[i], face, card, link))
        return rows
    return [(card.get("name", ""), card, card, "")]


def main():
    if len(sys.argv) < 2:
        print(__doc__, file=sys.stderr)
        return 2

    with open(sys.argv[1]) as fh:
        text = fh.read()

    # Accept concatenated JSON documents (one per Scryfall page).
    docs = []
    decoder = json.JSONDecoder()
    idx = 0
    while idx < len(text):
        while idx < len(text) and text[idx].isspace():
            idx += 1
        if idx >= len(text):
            break
        obj, end = decoder.raw_decode(text, idx)
        docs.append(obj)
        idx = end

    seen = set()
    emitted = 0
    print("# name | mana_cost | type_line | P/T | keywords | oracle_text | transforms_into")
    for doc in docs:
        for card in flatten(doc):
            # Scryfall returns one object per printing; the engine wants one per
            # distinct card.
            for name, face, parent, link in card_faces(card):
                if not name or name in seen:
                    continue
                seen.add(name)

                pt = ""
                if "power" in face and "toughness" in face:
                    pt = f"{face['power']}/{face['toughness']}"

                keywords = ",".join(parent.get("keywords", []) or [])

                row = " | ".join(
                    [
                        clean(name),
                        clean(face.get("mana_cost", "")),
                        clean(face.get("type_line", "")),
                        clean(pt),
                        clean(keywords),
                        clean(face.get("oracle_text", "")),
                        clean(link),
                    ]
                )
                print(row)
                emitted += 1

    print(f"converted {emitted} distinct cards", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
