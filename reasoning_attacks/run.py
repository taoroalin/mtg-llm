#!/usr/bin/env python3
"""
Runner for the Fable 5 reasoning-block attack reproduction.

Usage:
    python run.py                 # run every experiment (needs a credential)
    python run.py A B C           # run only experiments A, B, C
    python run.py E --byte 0xA3 --trials 6
    python run.py --check         # verify a credential resolves, run nothing

Experiments:
    A  structure/metadata of the thinking-block signature across effort levels
    B  tampering with a captured block (expect rejection)
    C  replay unmodified: same session / fresh session / cross-model
    D  semantic activity of a replayed block in a new session
    E  reasoning length/latency side channel to extract a secret byte

Results are printed and written to results/<timestamp>.json. Because this
environment stamps time deterministically, the timestamp is taken from the OS
clock only inside this runner (never inside the harness).
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import time
import traceback

import harness as H


def _preflight(client) -> None:
    """Cheap call that fails clearly if no credential / no Fable access."""
    client.models.retrieve(H.FABLE)


def main() -> int:
    ap = argparse.ArgumentParser(description="Fable 5 reasoning-block attack reproduction")
    ap.add_argument("experiments", nargs="*", default=[], help="subset of A B C D E (default: all)")
    ap.add_argument("--byte", default="0xA3", help="secret byte for experiment E")
    ap.add_argument("--trials", type=int, default=4, help="trials per bit for experiment E")
    ap.add_argument("--check", action="store_true", help="only verify credentials, run nothing")
    args = ap.parse_args()

    try:
        client = H.make_client()
    except Exception as exc:  # noqa: BLE001
        print("Could not construct the Anthropic client (no credential resolved).")
        print(f"  {type(exc).__name__}: {exc}")
        print("Set ANTHROPIC_API_KEY, or run `ant auth login`, then retry.")
        return 2

    try:
        _preflight(client)
    except Exception as exc:  # noqa: BLE001
        print("Preflight failed - the API is reachable but the request was rejected.")
        print(f"  {H.summarize_error(exc)}")
        print("Common causes: no/invalid key, no Fable 5 access, or the org is")
        print("under <30-day data retention (Fable 5 requires >=30 days).")
        return 2

    if args.check:
        print(f"OK: credential resolves and {H.FABLE} is retrievable.")
        return 0

    which = [e.upper() for e in args.experiments] or ["A", "B", "C", "D", "E"]
    report: dict = {"model": H.FABLE, "experiments": {}}

    # Experiments B, C, D share a captured reasoning turn.
    cap = None
    if any(e in which for e in ("B", "C")):
        print("Capturing a reasoning turn (thinking + tool_use) ...")
        cap = H.capture_reasoning_turn(client)
        th = cap.thinking_block or {}
        print(f"  captured: thinking_present={cap.thinking_block is not None} "
              f"signature_len={len(th.get('signature') or '')} tool_use_id={cap.tool_use_id}")

    runners = {
        "A": lambda: H.exp_structure(client),
        "B": lambda: H.exp_tamper(client, cap),
        "C": lambda: H.exp_replay(client, cap),
        "D": lambda: H.exp_semantic(client),
        "E": lambda: H.exp_side_channel(client, secret_byte=int(args.byte, 0), trials_per_bit=args.trials),
    }

    for e in which:
        if e not in runners:
            continue
        print(f"\n=== Experiment {e} ===")
        try:
            res = runners[e]()
            report["experiments"][e] = res
            print(json.dumps(res, indent=2, default=str)[:4000])
        except Exception as exc:  # noqa: BLE001
            print(f"Experiment {e} raised:")
            traceback.print_exc()
            report["experiments"][e] = {"error": H.summarize_error(exc)}

    os.makedirs(os.path.join(os.path.dirname(__file__), "results"), exist_ok=True)
    stamp = time.strftime("%Y%m%d-%H%M%S")
    out = os.path.join(os.path.dirname(__file__), "results", f"{stamp}.json")
    with open(out, "w") as fh:
        json.dump(report, fh, indent=2, default=str)
    print(f"\nWrote {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
