"""A local cache of Scryfall card images.

Scryfall's guidelines ask that programs not re-fetch the same image on every
render, and the UI renders the same forty cards hundreds of times over a game.
So the server fetches each image once, writes it under `cache/card_images/`,
and serves it from there forever after — which also means a game keeps its art
when the network is gone.

Images are keyed by the Scryfall URL, not the card name: the same card has
several printings and several sizes, and they must not overwrite each other.
"""

from __future__ import annotations

import hashlib
import os
import urllib.request
from pathlib import Path
from typing import Optional

import anyio

import scryfall

CACHE_DIR = Path(__file__).parent / "cache" / "card_images"
USER_AGENT = scryfall.USER_AGENT

SIZES = ("small", "normal", "large", "png", "art_crop")

_CONTENT_TYPES = {".jpg": "image/jpeg", ".png": "image/png"}


def _cache_path(url: str) -> Path:
    digest = hashlib.sha256(url.encode()).hexdigest()[:32]
    suffix = ".png" if ".png" in url.split("?")[0] else ".jpg"
    return CACHE_DIR / f"{digest}{suffix}"


def content_type(path: Path) -> str:
    return _CONTENT_TYPES.get(path.suffix, "application/octet-stream")


def _fetch(url: str) -> bytes:
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=30) as response:
        return response.read()


async def fetch_image(url: str) -> tuple[bytes, str]:
    """Return the bytes of a Scryfall image, downloading it only once.

    The download runs in a worker thread because it is blocking IO and the
    server is otherwise cooperatively scheduled; a card image on a cold cache
    would stall every other game in the process.
    """
    path = _cache_path(url)
    if path.exists():
        return await anyio.to_thread.run_sync(path.read_bytes), content_type(path)

    data = await anyio.to_thread.run_sync(_fetch, url)
    CACHE_DIR.mkdir(parents=True, exist_ok=True)
    # Write-then-rename so a killed process cannot leave a truncated image in
    # the cache to be served as valid forever.
    temporary = path.with_suffix(path.suffix + ".part")
    await anyio.to_thread.run_sync(temporary.write_bytes, data)
    temporary.replace(path)
    return data, content_type(path)


async def fetch_card_image(name: str, size: str = "normal") -> Optional[tuple[bytes, str]]:
    """Image bytes for a card by name, or None if we have no such card."""
    url = scryfall.database().image_url(name, size=size)
    if not url:
        return None
    return await fetch_image(url)


def is_cached(url: str) -> bool:
    return _cache_path(url).exists()


def cache_size() -> tuple[int, int]:
    """`(file count, bytes)` currently cached."""
    if not CACHE_DIR.exists():
        return (0, 0)
    files = [p for p in CACHE_DIR.iterdir() if p.is_file() and p.suffix in _CONTENT_TYPES]
    return (len(files), sum(p.stat().st_size for p in files))


def prefetch(names, size: str = "normal") -> int:
    """Warm the cache for a list of card names. Returns how many were fetched.

    Worth running once per deck before a game starts so the first turn does not
    stutter while forty images come down one at a time.
    """
    db = scryfall.database()
    fetched = 0
    for name in names:
        url = db.image_url(name, size=size)
        if not url or is_cached(url):
            continue
        try:
            data = _fetch(url)
        except Exception as error:  # a missing image must not abort the warm-up
            print(f"card_images: could not fetch {name}: {error}")
            continue
        CACHE_DIR.mkdir(parents=True, exist_ok=True)
        _cache_path(url).write_bytes(data)
        fetched += 1
    return fetched


if __name__ == "__main__":
    import sys

    if len(sys.argv) > 1:
        import decklist

        deck = decklist.load(sys.argv[1])
        names = list(deck.mainboard) + list(deck.sideboard)
        print(f"prefetching {len(names)} cards from {deck.name}")
        print(f"fetched {prefetch(names)} new images")
    count, size = cache_size()
    print(f"cache: {count} images, {size / 1e6:.1f} MB")
