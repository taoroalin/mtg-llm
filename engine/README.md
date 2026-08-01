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

**Final Fantasy (FIN) status: scaffolding complete, no card data.** This
environment's egress policy refuses `api.scryfall.com`. See
`crates/mtg-cards/src/fin.rs` for the two commands that complete the set.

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

## Usage

```
cargo run --release -p mtg-cli -- solve          # exhaustively solve a starter game
cargo run --release -p mtg-cli -- starter        # starter decks and coverage
cargo run --release -p mtg-cli -- profile        # branching + transposition rate
cargo run --release -p mtg-cli -- lethal 7       # lethal solver
cargo run --release -p mtg-cli -- bench          # make/unmake throughput
cargo run --release -p mtg-cli -- import <file>  # import cards, report coverage
```
