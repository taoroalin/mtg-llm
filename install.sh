#!/bin/sh
set -e

uv sync

# Every card, from Scryfall's nightly bulk export. Replaces the old MTGJSON
# AtomicCards download: Scryfall is where the UI's art comes from, and having
# one source for both means a card can never render but fail to resolve.
# Re-running is cheap — the transfer is skipped when the local copy is current.
uv run python scryfall.py download

# The official Comprehensive Rules, for prompts and for checking the engine's
# behavior against the actual text.
uv run python comprehensive_rules.py download

# Optional: every printing of every card (~2GB decompressed). Only the art
# picker needs it; without it the UI uses each card's default printing.
#   uv run python scryfall.py download --all

cd mtg-llm-web && npm install
