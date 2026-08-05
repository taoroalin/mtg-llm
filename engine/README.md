# mtg-engine

A Magic: The Gathering rules engine in Rust, built for brute-force search.

## Design

Four decisions carry most of the weight. Each is documented at its
implementation site.

**Undo journal, not state cloning** (`mtg-core/src/state.rs`). Copying kilobytes
per node destroys throughput and cache locality. Every mutation funnels through
a journaling setter; a typical action records a few dozen 8-byte entries.
Measured at **3.9M make/unmake cycles per second**.

**Permutation-invariant hashing of unordered zones** (`Objects::signature`). The
reachable state graph in Magic is far smaller than the game tree, because move
orders converge. Capturing that requires two battlefield permutations to hash
identically — object signatures deliberately do not depend on `ObjId`, and
combine by wrapping addition. Ordered zones (library, stack, graveyard) fold in
position; unordered ones do not. Without this the transposition table never hits
and search degenerates to tree size.

**Per-match card interning and specialization** (`card::MatchProfile`). A game
sees a few hundred distinct cards, not a corpus. Knowing that closed world lets
the engine skip machinery the card pool provably cannot trigger — no instants
means priority collapses; no first strike means one damage step. Every field
defaults to "nothing happens" and is only set by evidence, so uncertainty always
costs performance rather than correctness.

**Actions over equivalence classes** (`movegen.rs`). Four identical creatures
give four attack choices, not 2^4. Five Plains give one way to pay `{W}`, not
five. Mana payment is solved, not searched: only payments that are
Pareto-optimal with respect to remaining untapped capability survive.

## Rules coverage

Implemented and pinned by tests in `mtg-core/tests/rules_conformance.rs`:

- **Triggered abilities use the stack** (CR 603). A trigger becomes a real
  ability object in a pending zone, goes on the stack in APNAP order the next
  time a player would receive priority, and resolves from there. Its controller
  orders their own simultaneous triggers when they are distinguishable.
- **Separate first-strike damage step** (CR 510.4), skipped entirely when
  nothing in combat has first or double strike, with priority between the two.
- **Cleanup discard to hand size** (CR 514.1), generated as a real choice.
- **Legend rule** (CR 704.5j), per player.
- **Damage assignment order** (CR 509.2) chosen by the attacking player, and only
  asked for when the blockers are actually distinguishable.
- **Mana routed through the pool** (CR 106.4), so leftover mana floats.
- Combat with first/double strike, deathtouch, trample, lifelink, vigilance,
  menace, flying/reach and the other evasion keywords; state-based actions to a
  fixed point.

Genuinely not implemented — listed in full at the top of `rules.rs`: X in mana
costs, the CR 613 layer system (no timestamps or dependency resolution),
replacement effects, more than two target slots, mulligans, and the legend rule's
choice when duplicates differ.

## Correctness

Three invariants, asserted on every node of thousands of randomized full games
(`mtg-core/tests/playout.rs`):

1. The incremental hash never drifts from the recomputed hash.
2. Every action is exactly reversible — checked against *every* legal action at
   each node, not just the one taken.
3. Games always terminate and never reach an illegal state.

Both invariants 1 and 3 caught real bugs during development.

## Honesty about results

A search that quietly narrowed its own space is a search that lies. Constraints
count every branch they suppress; `SearchStats::exhaustive()` and
`LethalResult::is_proof_of_absence()` distinguish a proof from "nothing found
within limits". `solve_lethal` is explicitly optimistic — it assumes the opponent
does not interact — so its negative results are proofs and its positive results
are not.

## Card sets

Three tiers, and the goal is to keep as much of a set in tier 1 as possible:

1. **Data only** — vanilla and keyword-only cards need no code at all.
2. **Generic script** — a short `Vec<Effect>` for common removal/burn/pump.
3. **Hand-written Rust** — a `CardBehavior` impl, no expressiveness ceiling.

Cards import unverified unless their oracle text is fully covered by data and
evergreen keywords, and `build_deck` refuses unverified cards.

**Final Fantasy (FIN) status: all 357 faces imported, 356 verified (99.7%).**
The one unverified face is Vanille, Cheerful l'Cie, whose meld mechanic is
deliberately out of scope; she doubles as the deck-builder's sentinel for
rejecting unverified cards.
The data lives at `data/fin.cards` (tracked, regenerable from a Scryfall dump —
see `crates/mtg-cards/src/fin.rs`), both faces of every transforming card
included. Data-only cards verify at import; 90+ cards carry hand-confirmed
behaviors, each pinned by a test. Two all-verified decks ship — `fin-heroes`
(GW) and `fin-dominion` (UB) — and work in `watch`, `winrate` and the harness:

```text
cargo run --release -p mtg-cli -- fin           # coverage + a 20-game smoke match
cargo run --release -p mtg-cli -- watch fin-heroes fin-dominion
```

The engine grew seven capability passes for this set: activated abilities
(CR 602) with tap/sacrifice/life costs, equipment with attach and static
P/T/keyword/subtype grants, sagas with lore counters and chapter triggers
(CR 714), transforming DFCs with a journaled card swap (CR 712), cast
triggers carrying mana spent (with prowess implemented generically at the
same hook), observed-event triggers (landfall, creature/artifact watch, life
gain, deaths, combat damage to players), and Treasure on the mana-solver
fast path. On top of those: mid-resolution player choices as first-class
decision nodes (discard, scry/surveil, library search), modal spells with
the mode chosen at cast (CR 601.2b) including Tiered per-mode costs, X costs
enumerated per affordable value (CR 107.3), kicker as modes with non-mana
additional costs paid at cast, and cycling/landcycling as hand-activated
abilities (CR 702.29), stun counters with the untap replacement
(CR 122.1c, 703.4m), keyword counters (CR 122.1f), begin-of-combat
triggers, and last-known-information snapshots for sacrifice-powered
abilities (CR 608.2h). Zone changes now strip battlefield state (CR 121.2,
400.7) — counters, damage, tapped-ness, and combat flags no longer follow
a card into another zone. Cards can carry several triggered
abilities on one event (instance-encoded, with the intervening "if" checked
as the trigger would fire, CR 603.4), and costed mana abilities resolve
without the stack (CR 605.3). Vehicles crew through the stack
(CR 702.121) into an until-end-of-turn animation the whole engine sees
through one derived `is_creature`. Spells carry up to three targets,
the same object never fills two slots of one spell (CR 601.4d), and
batteries of identical "up to N" targets generate only their canonical
left-packed forms. Casting costs run through one reduction
funnel (affinity on the spell, color-statics on the battlefield, CR 601.2f)
that move generation and the cast action share, and a small replacement
family (CR 614) covers doubled life gain, doubled +1/+1 counters,
mills-plus-four, and combat-damage immunity; token copies and delayed
"sacrifice at the next end step" one-shots (CR 603.7) resolve as real
stack triggers. Deaths can be replaced from the
battlefield ('instead exile it', CR 614.6) with the exiled card tracked to
its taker, and surveil decomposes into exact per-card picks. Flashback casts run through the
same pipeline as hand casts, marked so they exile on the way out and so
'if cast from a graveyard' riders can see it (CR 702.34). The remaining
~170 cards import unverified and `build_deck` refuses them — what is left
genuinely needs machinery that does not exist yet — and ward is no longer
among it: targeting a warded opposing permanent queues a real trigger
whose resolution makes the caster pay, in mana or life, or watch the
spell die (CR 702.21). Cards now play from
elsewhere: continuous top-of-library and graveyard grants (with life
taxes and finality riders), and impulse exiles playable until your next
end step. Still missing: characteristic-modified copies,
cast-during-resolution, extra combat phases, granted triggered abilities,
damage redirection, coin flips, adventures, and meld. Coverage grows card by card, and only
through the verified gate.

## Measured results

All numbers from this machine (4 cores), full 60-card decks, 20 life, per-matchup
card tables.

**How much can we actually solve?** `mtg frontier` searches the same opening
position at increasing depth and reports what fraction of leaves were *proven*
(the game ended there) versus *estimated* (a depth cutoff):

```
depth |      nodes |   proven | estimated | coverage | time
   12 |       9584 |        0 |      4497 |     0.0% |   62ms
   16 |     126542 |        0 |     57376 |     0.0% |  512ms
   20 |    1221181 |        0 |    548434 |     0.0% | 4583ms
   22 |    3329134 |        0 |   1421530 |     0.0% |12006ms
```

Coverage is **0% throughout**: from turn 1 with real decks, nothing is solved.
Effective branching is ~1.8×/ply, and a real game needs roughly 50–90 decision
points to reach a terminal state — about `1.8^60`, which is not happening. The
honest boundary is that full-game solving works on *reduced* games (short
libraries, low life, `mtg solve` proves one in 540 nodes) and on end-of-turn
lethal, not on opening positions.

Depth is counted in decision points, so it is **not comparable across matchups**:
the burn deck's extra priority windows mean its depth 24 covers fewer game turns
than the creature matchup's depth 22.

**Win rates.** The match tables previously published here were measured on an
engine with two since-fixed bugs — the first-turn draw skip was hardcoded to P0
(handing P0 every decking race in both orientations), and the evaluation was
blind to combat (one-ply policies never attacked, so decking races were how
games ended). Those numbers measured the bugs, not the decks, and are
withdrawn. A post-fix 30-game greedy check of the creature mirror lands at
15–15; re-measuring the full table at search depth is pending.

## Brute force with no heuristic

`mtg exact` runs exhaustive search with no evaluation function anywhere. Its
result is three-valued — Win / Loss / Draw / **Unknown** — so a search that runs
out of budget says so instead of returning a guess that looks like a proof.

The wall is sharp (green-stompy vs red-beats, 3M node budget):

```
lib life |  outcome | nodes      | terminal   | states
   6    6 | win      |        131 |         19 |         88
   8    6 | win      |       2203 |        447 |       1494
  10   10 | unknown  |    3000063 |    1203371 |    1521854
  16   20 | unknown  |    3000111 |     696759 |    1905993
```

Eight-card libraries resolve in 2,203 nodes; ten cards exhaust 3M without
resolving. Three orders of magnitude for two extra cards.

## Learned evaluator

`mtg train` fits a linear model over 35 named features by logistic regression
and then validates it the only way that counts: by making it play.

**Result at 8,000 games (15,810 samples, all three matchups, both
orientations, 4 threads): 74.6% held-out accuracy vs a 50.0% baseline with a
near-zero train/test gap, and the trained model driving equal-depth search
(d3) beats the handcrafted evaluator 55/80 (68.8%) — 70.0% as green, 67.5% as
red, p < 0.001.** The trained weights are saved to `data/model.txt` (named
per-feature, refused on load if the feature set has drifted) and are picked up
automatically by `mtg watch`. At the earlier 800-game scale the same pipeline
managed 66.6% accuracy and a 60.0% head-to-head; the extra data converted
weak evidence of parity into clear superiority.

The pipeline design encodes everything that failed on the way there:

- **Diversity and labels are separated.** Each rollout starts with a random-
  length random prefix (diversity), then plays out with deterministic greedy
  (the label). Labels from noisy play measure the noise; a 35%-random policy
  produced labels no feature could predict.
- **Mirrored pairs, balanced by construction.** Each position is recorded from
  both perspectives with flipped labels, sharing a game id so the game-aware
  splitter can never separate the twins.
- **Life totals are scrambled in half the samples.** Life and board advantage
  are collinear on natural trajectories, and the regression once parked all of
  life's variance on board features: life_diff carried +0.17 raw correlation
  yet fitted to ~0.00, producing a model that would not block or race.
  Scrambled-life positions are the counterfactuals that force the causal
  assignment; the weight recovered to +0.69.
- **Confounds get their own columns** (`on_the_play_me`), so their variance
  cannot leak into action-relevant weights; being action-invariant, they can
  never distort a ranking.
- **The model evaluates only settled positions.** It is trained on
  decision-point states, so it is consulted as a *leaf evaluator inside
  search*, where depth resolves the transients first. The same weights used at
  one ply — ranking post-action states the training distribution barely
  contains — lost 0/10.

Three ways this pipeline produced a model whose test accuracy looked fine while
its play was broken, each now guarded by a test or a printed check:

1. **The constant predictor**: single-label corpus → 100% accuracy vs 100%
   baseline. Guard: label balance printed, baseline always reported.
2. **Saturation ties**: ranking by clamped win probability made every action
   equal once the fit got confident, and "pass" won every tie — the *better*
   model played worse. Guard: rank by raw logit; regression test.
3. **Collinearity drain**: prediction is indifferent to how correlated features
   share weight, but play is not. Guard: validation-by-play is part of `train`.

The general lesson, earned three times: **test accuracy is not play strength.**
Nothing about a value model's fit tells you it can rank actions until it plays.

## Starter decks and full-game solving

Two mono-colour, low-choice decks (`mtg-cards/src/starter.rs`) exist to test the
design's central claim. They contain no instants, no flash, no activated
abilities and no targeting, so priority collapses and the branching factor stays
small — and a complete game becomes solvable outright:

```
$ mtg solve
P0 wins with perfect play
540 nodes in 51ms, TT hit rate 18.1%, exhaustive
```

`exhaustive` there means zero depth cutoffs and zero constraint pruning: the
result is a proof of the game's value, not an evaluation. The cards are
deliberately invented rather than real ones, because this environment cannot
reach Scryfall to verify real card data and the `verified` gate would be
meaningless if filled with half-remembered printings.

## Game viewer

`mtg watch [deck_a] [deck_b] [seed] [out.html]` plays one game — the trained
model versus the handcrafted evaluator at equal search depth — and writes a
**single self-contained HTML replay viewer**, MTGA-style: dark arena board,
life orbs, hand / lands / creature rows per side, tapped cards rotated,
attackers and blockers glowing, the stack and phase strip across the middle,
and a clickable action log with step/play/seek controls. No external assets;
open the file in any browser.

## Usage

```
cargo run --release -p mtg-cli -- solve          # exhaustively solve a reduced game
cargo run --release -p mtg-cli -- frontier a b   # depth-by-depth solve coverage
cargo run --release -p mtg-cli -- winrate a b 200 2   # match win rate with CI
cargo run --release -p mtg-cli -- exact          # heuristic-free exhaustive solve
cargo run --release -p mtg-cli -- exact-scan     # where brute force stops working
cargo run --release -p mtg-cli -- train 8000 80  # fit + validate the evaluator
cargo run --release -p mtg-cli -- watch          # emit an HTML game replay
cargo run --release -p mtg-cli -- undo-bench     # undo journal vs state cloning
cargo run --release -p mtg-cli -- starter        # starter decks and coverage
cargo run --release -p mtg-cli -- profile        # branching + transposition rate
cargo run --release -p mtg-cli -- lethal 7       # lethal solver
cargo run --release -p mtg-cli -- bench          # make/unmake throughput
cargo run --release -p mtg-cli -- import <file>  # import cards, report coverage
```
