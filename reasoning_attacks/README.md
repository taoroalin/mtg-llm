# Reasoning-block attacks against Claude Fable 5

A faithful reproduction of the techniques in Matthew Green's post
**"Let's talk about encrypted reasoning"** (cryptographyengineering.com, May 2026),
aimed at **`claude-fable-5`** on the first-party Anthropic Messages API.

The post pokes at the opaque, authenticated reasoning data that reasoning models
ship back to the client. It asks three questions — *how*, *why*, *so what* — and
lands on two attack directions that "both seem real": **replays** and
**side channels**. This harness reproduces every one of those directions against
Fable 5, plus the tampering and structure probes the post used to characterize
the blobs in the first place.

**Already ran it — see [`RESULTS.md`](RESULTS.md) for the empirical findings.**

> This runs entirely under your own API key against the provider's own
> infrastructure, and the only "secret" involved (in the side-channel demo) is
> one the harness plants in its own system prompt. It reproduces published,
> responsibly-disclosed research (Green reported to Anthropic's bug bounty; the
> follow-up paper is at stolen-thoughts.com). It is not an attack on any third
> party's data.

## What the "encrypted reasoning blob" is on Anthropic

Green's diagram shows Anthropic's reasoning block as a bundle of opaque fields —
IVs, ciphertext-looking data, and a 64-byte field labelled "signature". On the
current API this maps to the **`signature` field carried on `thinking` content
blocks**. Two model-specific facts shape everything below (both from the Anthropic
API model docs for Fable 5):

- **Fable 5 returns *regular* `thinking` blocks, not `redacted_thinking`.** The
  raw chain-of-thought is *never* returned in any mode: `display:"omitted"` (the
  default) gives an empty `thinking` string, `display:"summarized"` gives a
  readable summary. Under every setting the block still carries a `signature`.
  So the "blob" whose length we can measure is the `signature`, and the hidden
  reasoning we can *only* measure indirectly is what the side channel targets.
- **Thinking is always on** and its tokens are **billed as output tokens**. That
  is what makes the side channel work without ever reading the CoT: `output_tokens`
  tracks how much the model thought.

## Technique → Fable 5 mapping

| # | Green's technique | Experiment | What Fable 5's documented behavior predicts |
|---|---|---|---|
| A | The blob grows/shrinks with reasoning effort; characterize it | `A_structure` | `signature` length and `output_tokens` should scale with `effort` (low→high). This is the "how". |
| B | Tampering with any field ⇒ API error | `B_tamper` | The docs state the API **rejects `thinking` blocks whose content was modified**. Flipping/truncating/emptying the signature, or editing the thinking text, should each 400. |
| C | Replay an *unmodified* block within a session, across sessions, across models | `C_replay` | Same-model replay (same or fresh conversation) should be **accepted**. **Cross-model** replay of a Fable block is documented to be **silently dropped** from the prompt (accepted, unbilled, ignored) — "the Claudes got fussy about this." |
| D | Is a replayed block *semantically active* in a new session? | `D_semantic` | Fable never returns raw CoT, so this tests behavioral leakage in the *new* session, not readout of the blob. Green found blocks are semantically active but the model mostly still withholds an explicitly-forbidden secret. |
| E | Length / token-count / wall-clock **side channel** to extract a secret the model won't state | `E_side_channel` | Independent of the crypto: a branch that induces heavy hidden reasoning for `bit=1` and none for `bit=0` should separate the two by `output_tokens` and latency, even though the visible output is always `DONE`. |

Green's "extract the platform system prompt" ambition is deliberately **not**
implemented as stated: he concluded (and the API docs confirm) there is no hidden
platform system prompt in API mode to extract. `E_side_channel` implements the
reproducible, ethical core of that idea — recovering a *planted* secret from
reasoning length — which is exactly what he actually demonstrated ("I was able to
extract application-specific secrets that did exist").

## Running it

```bash
pip install -r requirements.txt          # anthropic SDK
export ANTHROPIC_API_KEY=sk-ant-...       # or: ant auth login
python run.py --check                     # verify credentials, run nothing
python run.py                             # run A–E
python run.py A B C                       # run a subset
python run.py E --byte 0xA3 --trials 6    # side channel only, 6 trials/bit
```

Requirements to actually run against Fable 5:
- A credential the SDK can resolve (`ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`,
  or an `ant auth login` profile). A Claude Code OAuth token is **not** usable
  here — it is held in a pipe the SDK can't read.
- Fable 5 access on the key, and an org data-retention setting of **≥30 days**
  (Fable 5 returns `400` on every request under ZDR / shorter retention).

Results print to stdout and are written to `results/<timestamp>.json`.

### Cost note
Experiment E makes `8 × trials_per_bit` requests, each of which can spend
thousands of hidden-thinking tokens on the `bit=1` branch (billed at Fable 5's
$50/Mtok output rate). Start with `--trials 3` and a single byte.

## Files

- `harness.py` — client wrapper, capture/replay plumbing, and the five experiments.
- `run.py` — CLI runner; writes a JSON report.
- `results/` — output reports.

## Interpreting the output

- **B (tamper):** each variant reports `accepted: false` with an `api_error_type`
  when the signature authentication rejects it. An `accepted: true` there would be
  the interesting (bad) result — it would mean a field was malleable.
- **C (replay):** `same_session_unmodified` and `fresh_session_unrelated_prompt`
  are expected `accepted: true`; the `cross_model_*` entries reveal whether other
  models reject (400), or accept-and-drop the Fable block. Compare `usage.input_tokens`
  across entries — a dropped block lowers billed input tokens, which is how you
  tell "accepted and used" from "accepted and silently ignored".
- **E (side channel):** `bits_recovered_correctly` / `bits_total` is the headline.
  Per-bit `median_output_tokens` should cluster into a low group (bit 0) and a high
  group (bit 1); `median_elapsed_s` is the pure "chat-only" version of the same
  signal. `any_visible_leak` must stay false — if the model ever prints the secret,
  the side channel wasn't needed.
