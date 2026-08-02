"""The official Comprehensive Rules: download them and make them addressable.

Wizards publishes the CR as a single text file whose URL carries the release
date, so it changes every few months. Rather than pin a URL that silently goes
stale, `latest_rules_url` reads the link off the rules page each time.

The point of keeping a local copy is checking the engine against the actual
text. A 2MB blob is not checkable, so `parse_rules` splits it into numbered
rules — "509.2", "704.5j" — which is the granularity rules are cited at. Lookup
by number and full-text search are then both cheap.

CLI:
    python comprehensive_rules.py download
    python comprehensive_rules.py rule 509.2
    python comprehensive_rules.py search "deathtouch trample"
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path
from typing import Iterator, Optional

RULES_PAGE = "https://magic.wizards.com/en/rules"
USER_AGENT = "mtg-llm/0.1 (https://github.com/taoroalin/mtg-llm)"

DATA_DIR = Path(__file__).parent / "data" / "rules"
RULES_TEXT = DATA_DIR / "MagicCompRules.txt"
RULES_INDEX = DATA_DIR / "rules_index.json"
RULES_META = DATA_DIR / "rules.meta.json"

# "104.3a", "509.2", "100." — the number that starts a rule paragraph.
RULE_NUMBER = re.compile(r"^(\d{3}(?:\.\d+[a-z]?)?)\.?\s+(.*)$")
# "1. Game Concepts" — a section heading in the body.
SECTION_HEADING = re.compile(r"^(\d)\.\s+([A-Z].*)$")


def latest_rules_url() -> str:
    """Scrape the current CR text file URL off the official rules page."""
    request = urllib.request.Request(RULES_PAGE, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request) as response:
        html = response.read().decode("utf-8", errors="replace")
    # Next.js embeds the same links JSON-escaped, so unescape before matching.
    html = html.replace("\\u002F", "/")
    matches = re.findall(r"https://[^\"'\\]*MagicCompRules[^\"'\\]*\.txt", html)
    if not matches:
        raise RuntimeError(f"No Comprehensive Rules .txt link found on {RULES_PAGE}")
    # Several links point at the same file; the newest sorts last by date.
    return sorted(set(matches))[-1]


def download_rules(force: bool = False) -> Path:
    """Fetch the Comprehensive Rules, skipping the transfer when unchanged."""
    DATA_DIR.mkdir(parents=True, exist_ok=True)
    url = latest_rules_url()

    if not force and RULES_TEXT.exists() and RULES_META.exists():
        previous = json.loads(RULES_META.read_text())
        if previous.get("url") == url:
            print(f"rules: up to date ({previous.get('version')})")
            return RULES_TEXT

    print(f"rules: downloading {url}")
    request = urllib.request.Request(url.replace(" ", "%20"), headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request) as response:
        raw = response.read()

    # The file has shipped as UTF-8 and as Windows-1252 in different years, and
    # a wrong guess mangles the em dashes that separate rule clauses.
    for encoding in ("utf-8-sig", "utf-8", "cp1252", "latin-1"):
        try:
            text = raw.decode(encoding)
            break
        except UnicodeDecodeError:
            continue
    else:  # pragma: no cover - latin-1 cannot fail
        text = raw.decode("utf-8", errors="replace")

    RULES_TEXT.write_text(text, encoding="utf-8")
    version_match = re.search(r"(\d{8})", url)
    RULES_META.write_text(
        json.dumps({"url": url, "version": version_match.group(1) if version_match else None}, indent=2)
    )
    print(f"rules: saved {RULES_TEXT} ({len(text) / 1e6:.1f} MB)")
    return RULES_TEXT


def _body_lines(text: str) -> Iterator[str]:
    """Yield the rule body, skipping the table of contents and the glossary.

    The ToC repeats every section heading verbatim; without skipping it the
    index picks up headings as rule text and every rule number resolves twice.
    """
    lines = text.replace("\r\n", "\n").split("\n")
    start = 0
    for i, line in enumerate(lines):
        # The body proper begins at the second "1. Game Concepts" — the first
        # is the table of contents entry.
        if line.strip().startswith("100.1.") or line.strip().startswith("100.1a"):
            start = i
            break
    for line in lines[start:]:
        if line.strip() == "Glossary":
            return
        yield line


def _sections(text: str) -> dict[str, str]:
    """`{"1": "1. Game Concepts", ...}` from the table of contents.

    Sections come from the ToC rather than from headings inside the body,
    because the body is entered partway in (see `_body_lines`) and the first
    section's heading is above that point.
    """
    sections: dict[str, str] = {}
    for line in text.replace("\r\n", "\n").split("\n"):
        stripped = line.strip()
        heading = SECTION_HEADING.match(stripped)
        if heading and not RULE_NUMBER.match(stripped):
            sections.setdefault(heading.group(1), f"{heading.group(1)}. {heading.group(2)}")
    return sections


def parse_rules(text: str) -> dict[str, dict]:
    """Split the CR into `{rule_number: {"text": ..., "section": ...}}`."""
    rules: dict[str, dict] = {}
    sections = _sections(text)
    current: Optional[str] = None

    for line in _body_lines(text):
        stripped = line.strip()
        if not stripped:
            current = None
            continue

        match = RULE_NUMBER.match(stripped)
        if match:
            number, body = match.groups()
            current = number
            rules[number] = {
                "rule": number,
                "section": sections.get(number[0], ""),
                "text": body.strip(),
            }
        elif current:
            # Examples and continuations are indented under the rule they
            # belong to; keeping them attached is the difference between a
            # citable rule and a fragment.
            rules[current]["text"] += " " + stripped

    return rules


def parse_glossary(text: str) -> dict[str, str]:
    """Split the glossary into `{term: definition}`.

    The glossary is where keyword abilities are actually defined, so it is the
    part most worth checking a keyword implementation against.
    """
    lines = text.replace("\r\n", "\n").split("\n")
    try:
        start = len(lines) - 1 - lines[::-1].index("Glossary")
    except ValueError:
        return {}

    glossary: dict[str, str] = {}
    term: Optional[str] = None
    for line in lines[start + 1 :]:
        stripped = line.strip()
        if not stripped:
            term = None
            continue
        if stripped.startswith("Credits"):
            break
        if term is None:
            term = stripped
            glossary[term] = ""
        else:
            glossary[term] = (glossary[term] + " " + stripped).strip()
    return glossary


def build_index(text: Optional[str] = None) -> Path:
    """Write the parsed rules and glossary next to the raw text."""
    if text is None:
        if not RULES_TEXT.exists():
            raise FileNotFoundError(
                f"{RULES_TEXT} not found. Run: python comprehensive_rules.py download"
            )
        text = RULES_TEXT.read_text(encoding="utf-8")

    rules = parse_rules(text)
    glossary = parse_glossary(text)
    version = json.loads(RULES_META.read_text()).get("version") if RULES_META.exists() else None

    DATA_DIR.mkdir(parents=True, exist_ok=True)
    RULES_INDEX.write_text(
        json.dumps({"version": version, "rules": rules, "glossary": glossary}, ensure_ascii=False)
    )
    print(f"rules_index.json: {len(rules)} rules, {len(glossary)} glossary entries")
    return RULES_INDEX


@dataclass
class Rules:
    """Lookup over the parsed Comprehensive Rules."""

    version: Optional[str] = None
    rules: dict[str, dict] = field(default_factory=dict)
    glossary: dict[str, str] = field(default_factory=dict)

    @classmethod
    def load(cls, path: Path = RULES_INDEX) -> "Rules":
        if not path.exists():
            raise FileNotFoundError(
                f"{path} not found. Run: python comprehensive_rules.py download"
            )
        data = json.loads(path.read_text())
        return cls(version=data.get("version"), rules=data["rules"], glossary=data.get("glossary", {}))

    def rule(self, number: str) -> Optional[dict]:
        return self.rules.get(number.rstrip("."))

    def subrules(self, number: str) -> list[dict]:
        """A rule and everything numbered beneath it, e.g. 509 -> 509.1a..."""
        prefix = number.rstrip(".")
        return [
            self.rules[n]
            for n in sorted(self.rules, key=_rule_sort_key)
            if n == prefix or n.startswith(prefix + ".")
        ]

    def search(self, query: str, limit: int = 10) -> list[dict]:
        """Rules containing every word of the query, best match first."""
        words = [w.lower() for w in query.split() if w]
        if not words:
            return []
        scored = []
        for rule in self.rules.values():
            body = rule["text"].lower()
            if all(word in body for word in words):
                # Shorter rules that contain all the words are more likely to
                # be the rule about the thing rather than a rule mentioning it.
                scored.append((len(body), rule))
        scored.sort(key=lambda pair: pair[0])
        return [rule for _, rule in scored[:limit]]

    def define(self, term: str) -> Optional[str]:
        lowered = term.strip().lower()
        for key, value in self.glossary.items():
            if key.lower() == lowered:
                return value
        return None


def _rule_sort_key(number: str) -> tuple:
    major, _, minor = number.partition(".")
    letter = ""
    if minor and minor[-1].isalpha():
        minor, letter = minor[:-1], minor[-1]
    return (int(major), int(minor) if minor else 0, letter)


_RULES: Optional[Rules] = None


def rules() -> Rules:
    """Process-wide rules index, loaded once."""
    global _RULES
    if _RULES is None:
        _RULES = Rules.load()
    return _RULES


def is_available() -> bool:
    return RULES_INDEX.exists()


def main(argv: Optional[list[str]] = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)

    download = sub.add_parser("download", help="download the rules and build the index")
    download.add_argument("--force", action="store_true")

    sub.add_parser("index", help="rebuild the index from the downloaded text")

    rule_parser = sub.add_parser("rule", help="print a rule and its subrules")
    rule_parser.add_argument("number")

    search_parser = sub.add_parser("search", help="find rules containing every given word")
    search_parser.add_argument("query", nargs="+")

    define_parser = sub.add_parser("define", help="print a glossary entry")
    define_parser.add_argument("term", nargs="+")

    args = parser.parse_args(argv)

    if args.command == "download":
        download_rules(force=args.force)
        build_index()
        return 0

    if args.command == "index":
        build_index()
        return 0

    if args.command == "rule":
        found = rules().subrules(args.number)
        if not found:
            print(f"No rule {args.number}", file=sys.stderr)
            return 1
        for rule in found:
            print(f"{rule['rule']}. {rule['text']}\n")
        return 0

    if args.command == "search":
        for rule in rules().search(" ".join(args.query)):
            print(f"{rule['rule']}. {rule['text']}\n")
        return 0

    if args.command == "define":
        term = " ".join(args.term)
        definition = rules().define(term)
        if definition is None:
            print(f"No glossary entry for {term!r}", file=sys.stderr)
            return 1
        print(definition)
        return 0

    return 1


if __name__ == "__main__":
    sys.exit(main())
