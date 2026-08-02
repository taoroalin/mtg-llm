# MTG-LLM

## Goals of this project

Make an MTG playing agent with high ELO that can operate in paper or online

I want it to operate in paper or online because i want to use it with friends, who play in paper.

I only play online in Arena and making Arena integration is likely against TOS and harder to show off to people.

## Setup

```sh
./install.sh
```

That syncs dependencies and downloads two things into `data/` (gitignored):

- **Every Magic card**, from Scryfall's nightly bulk export
  (`python scryfall.py download`). This is the card database: gameplay
  characteristics *and* the art the UI renders, from one source, so a card can
  never display but fail to resolve.
- **The official Comprehensive Rules**, scraped from
  `magic.wizards.com/en/rules` (`python comprehensive_rules.py download`) and
  split into ~3300 numbered rules plus the glossary, so the engine's behavior
  can be checked against the actual text.

Both skip the transfer when the local copy is already current, so re-running is
cheap. Every printing of every card (~2GB, only the art picker wants it) is
opt-in: `python scryfall.py download --all`.

## Cards

```sh
python scryfall.py lookup "Llanowar Elves"
```

Lookup is forgiving about how a name is written — case, accents, apostrophes,
and either half of a split or transform card all resolve to the one canonical
Scryfall spelling:

```python
import scryfall
db = scryfall.database()
db.resolve("jotun grunt")        # "Jötun Grunt"
db.resolve("Yawgmoths Will")     # "Yawgmoth's Will"
db.resolve("Ice")                # "Fire // Ice"
db.suggest("Lightnin Bolt")      # ["Lightning Bolt", ...]
```

## Rules

```sh
python comprehensive_rules.py rule 704.5j
python comprehensive_rules.py search "deathtouch trample"
python comprehensive_rules.py define "Deathtouch"
```

## Decks

A deck is a list of card names. Drop a text file into `decks/` in any of the
usual formats — Arena, MTGO, Moxfield, or bare `4 Lightning Bolt` lines — and
it becomes playable; the names are resolved against the card database when the
game starts.

```sh
python decklist.py list
python decklist.py check "Mono Red Burn"
python decklist.py convert my_deck.txt
```

A mistyped name is reported, not raised: `ResolvedDeck.unresolved` carries each
failure with suggestions, which is what the UI and the `/api/decks/resolve`
endpoint show.

## Server API

Beyond the game endpoints, the server answers out of the local database so the
web app never calls `api.scryfall.com` per card:

| Endpoint | What it does |
| --- | --- |
| `GET /api/cards?q=` | name search, for autocomplete |
| `GET /api/cards/{name}` | one card, with suggestions on a 404 |
| `POST /api/cards` | many cards in one request |
| `GET /api/cards/{name}/image?size=` | card art, cached on disk, served with a long max-age |
| `GET /api/cards/{name}/printings` | every printing, for the art picker |
| `GET /api/decks` · `GET /api/decks/{name}` | the decks in `decks/` |
| `POST /api/decks/resolve` | resolve a pasted decklist |
| `GET /api/rules/{number}` · `GET /api/rules?q=` | Comprehensive Rules lookup and search |

## Tests

```sh
uv run pytest tests/
```

### Random things to try

when someone wins, generate an image representing how they won (with dalle)

Generate playmats for each player (with dalle)

Generate player avatars

Accept voice input

Read aloud action descriptions