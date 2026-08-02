//! Adversarial search over game states.
//!
//! Four entry points rather than one general-purpose search, because the useful
//! queries have genuinely different shapes and a single search would be mediocre
//! at all of them:
//!
//! - [`solve_lethal`] — "can I win this turn?" Depth-limited to end of turn.
//!   The highest-value query in practice and the most reliably tractable.
//! - [`best_action`] / [`alpha_beta`] — general adversarial search with a
//!   transposition table.
//! - [`branching_profile`] — measures the actual branching factor and
//!   transposition rate of a position, so a caller can decide whether a full
//!   solve is worth attempting instead of guessing.
//! - [`perft`] — node counting for correctness and benchmarking.
//!
//! Full-game solving is tractable more often than raw tree arithmetic suggests,
//! because Magic transposes heavily: casting A then B reaches the same state as
//! B then A, and most turns end in a handful of distinct board configurations
//! regardless of path. The reachable *state graph* is far smaller than the game
//! tree, and the transposition table is what converts one into the other. That
//! only works because `mtg-core` hashes unordered zones permutation-invariantly.

pub mod harness;
pub mod learn;
pub mod exact;
pub use exact::{solve_exact, Outcome};
pub use learn::{LinearModel, Sample};
pub use harness::{play_match, frontier_scan, render_frontier, MatchResult, Policy};

use mtg_core::constraint::ConstraintSet;
use mtg_core::ids::{PlayerId, Step};
use mtg_core::movegen::{apply_action, legal_actions, undo_action, Action};
use mtg_core::rules;
use mtg_core::state::Game;
use std::collections::HashSet;
#[allow(unused_imports)]
use std::collections::HashMap;

pub type Score = i32;

pub const WIN: Score = 1_000_000;
pub const LOSS: Score = -1_000_000;

const TT_EXACT: u8 = 0;
const TT_LOWER: u8 = 1;
const TT_UPPER: u8 = 2;

#[derive(Clone, Copy, Default)]
struct TtEntry {
    key: u64,
    depth: u8,
    flag: u8,
    score: Score,
}

/// Fixed-size, power-of-two transposition table with depth-preferred
/// replacement.
///
/// No locking and no generation counter: a stale entry can only cost a
/// re-search, never correctness, because the full 64-bit key is verified on
/// probe.
pub struct TranspositionTable {
    entries: Vec<TtEntry>,
    mask: usize,
    pub hits: u64,
    pub probes: u64,
    pub stores: u64,
}

impl TranspositionTable {
    pub fn with_capacity_mb(mb: usize) -> Self {
        let bytes = mb.max(1) * 1024 * 1024;
        let n = (bytes / std::mem::size_of::<TtEntry>()).next_power_of_two();
        TranspositionTable {
            entries: vec![TtEntry::default(); n],
            mask: n - 1,
            hits: 0,
            probes: 0,
            stores: 0,
        }
    }

    #[inline]
    fn probe(&mut self, key: u64, depth: u8, alpha: Score, beta: Score) -> Option<Score> {
        self.probes += 1;
        let e = self.entries[(key as usize) & self.mask];
        if e.key != key || e.depth < depth {
            return None;
        }
        self.hits += 1;
        match e.flag {
            TT_EXACT => Some(e.score),
            TT_LOWER if e.score >= beta => Some(e.score),
            TT_UPPER if e.score <= alpha => Some(e.score),
            _ => None,
        }
    }

    #[inline]
    fn store(&mut self, key: u64, depth: u8, flag: u8, score: Score) {
        let slot = (key as usize) & self.mask;
        // Depth-preferred: a deeper result is worth more than a newer one.
        if self.entries[slot].key == key && self.entries[slot].depth > depth {
            return;
        }
        self.stores += 1;
        self.entries[slot] = TtEntry {
            key,
            depth,
            flag,
            score,
        };
    }

    pub fn hit_rate(&self) -> f64 {
        if self.probes == 0 {
            0.0
        } else {
            self.hits as f64 / self.probes as f64
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SearchStats {
    pub nodes: u64,
    pub tt_hits: u64,
    pub tt_probes: u64,
    /// Times the depth limit stopped the search short. Non-zero means the
    /// result is a heuristic estimate, not a proof.
    pub depth_cutoffs: u64,
    /// Branches suppressed by user constraints.
    pub constraint_pruned: u64,
    /// Nodes whose value is a *proof*: the game ended there.
    pub terminal_nodes: u64,
    pub elapsed_ms: u128,
}

impl SearchStats {
    /// Whether the result is a proof rather than an estimate.
    ///
    /// A search that hit the depth limit, or had branches removed by
    /// constraints, proved nothing about what it did not look at. Callers must
    /// be able to tell the two apart, so this is always reported.
    pub fn exhaustive(&self) -> bool {
        self.depth_cutoffs == 0 && self.constraint_pruned == 0
    }

    pub fn tt_hit_rate(&self) -> f64 {
        if self.tt_probes == 0 {
            0.0
        } else {
            self.tt_hits as f64 / self.tt_probes as f64
        }
    }

    /// Fraction of leaf nodes whose value was *proven* rather than estimated.
    ///
    /// A leaf is either terminal (the game ended — the value is exact) or a
    /// depth cutoff (the value is whatever the heuristic guessed). This ratio is
    /// the honest answer to "how much of this search did we actually solve";
    /// 1.0 means the position was solved outright, 0.0 means every leaf was a
    /// guess.
    pub fn coverage(&self) -> f64 {
        let leaves = self.terminal_nodes + self.depth_cutoffs;
        if leaves == 0 {
            1.0
        } else {
            self.terminal_nodes as f64 / leaves as f64
        }
    }

    /// Leaves the search could not evaluate exactly and had to guess at.
    pub fn unevaluated_states(&self) -> u64 {
        self.depth_cutoffs
    }

    pub fn summary(&self) -> String {
        let nps = if self.elapsed_ms > 0 {
            self.nodes as f64 * 1000.0 / self.elapsed_ms as f64
        } else {
            0.0
        };
        let status = if self.exhaustive() {
            "exhaustive".to_string()
        } else {
            format!(
                "NOT exhaustive ({} depth cutoffs, {} constraint-pruned branches)",
                self.depth_cutoffs, self.constraint_pruned
            )
        };
        format!(
            "{} nodes in {}ms ({nps:.0} nodes/s), TT hit {:.1}%, coverage {:.1}% \
             ({} proven / {} estimated), {status}",
            self.nodes,
            self.elapsed_ms,
            self.tt_hit_rate() * 100.0,
            self.coverage() * 100.0,
            self.terminal_nodes,
            self.depth_cutoffs,
        )
    }
}

/// Static evaluation from `me`'s perspective.
///
/// Deliberately simple. The premise of this engine is that search does the work;
/// a heavy evaluator would both mask search bugs and slow the hot loop.
///
/// The weights are not arbitrary, and one relationship in particular is
/// load bearing: **a resource in play must be worth more than the same card in
/// hand.** An earlier version valued a card in hand at 50 and a land in play at
/// 30, which made playing a land a net loss — a greedy player using it never
/// developed at all, and every game ran to turn ~107 and ended by decking with
/// both players still at 20 life and an empty board. Any evaluation where
/// developing your position scores worse than passing is broken regardless of
/// how the rest of the terms are tuned.
pub fn evaluate(g: &Game, me: PlayerId) -> Score {
    if g.players[me.idx()].lost {
        return LOSS;
    }
    if g.players[me.opponent().idx()].lost {
        return WIN;
    }

    let mut score = (g.players[me.idx()].life - g.players[me.opponent().idx()].life) * 100;
    for p in [me, me.opponent()] {
        let sign = if p == me { 1 } else { -1 };
        for o in g.creatures_of(p) {
            let (pow, tou) = rules::derived_pt(g, o);
            score += sign * (pow as Score * 60 + tou as Score * 40);
        }
        // Spells on the stack count toward what they will become. Without this a
        // one-ply evaluation sees casting a creature as pure card loss — the
        // card leaves hand and the permanent does not exist yet — so a greedy
        // player never casts anything. The stack is not a detail an evaluator
        // can ignore in a game that has one.
        for &o in g.stack() {
            if g.controller(o) != p || g.has_flag(o, mtg_core::state::ObjFlags::IS_ABILITY) {
                continue;
            }
            let card = g.card(o);
            if card.types.has(mtg_core::card::TypeSet::CREATURE) {
                score += sign * (card.power as Score * 60 + card.toughness as Score * 40);
            } else {
                score += sign * 60;
            }
        }
        // Optionality, but strictly less than having the thing on the board.
        score += sign * g.hand(p).len() as Score * 20;
        // Mana is the resource everything else is bought with, so a land in play
        // has to outweigh the card it came from.
        score += sign
            * g.permanents_of(p)
                .filter(|&o| g.card(o).is_mana_source())
                .count() as Score
            * 70;

        // Imminent combat damage: a declared, unblocked attacker will connect
        // unless something changes. Without this term a one-ply policy is blind
        // to combat entirely — declaring attackers changes nothing else the
        // evaluation can see, so greedy never attacked, never blocked, and
        // games were silently decided by the decking race instead. The
        // defender's coefficient is slightly larger so blocking looks
        // worthwhile at one ply.
        let unblocked: Score = g
            .battlefield()
            .iter()
            .filter(|&&o| {
                g.controller(o) == p
                    && g.has_flag(o, mtg_core::state::ObjFlags::ATTACKING)
                    && !g.has_flag(o, mtg_core::state::ObjFlags::WAS_BLOCKED)
            })
            .map(|&o| rules::derived_pt(g, o).0.max(0) as Score)
            .sum();
        score += sign * unblocked * if p == me { 90 } else { 95 };
    }
    score
}

/// A leaf evaluation function, so a trained model can drive the same search as
/// the handcrafted evaluator.
///
/// This exists because of how the learned model failed at one ply: it is
/// trained on settled decision-point positions, but a one-ply policy ranks
/// transient post-action states — spell on the stack, attackers declared but
/// unblocked — which are rare in any training corpus. Inside a search deep
/// enough to resolve those transients, the model only ever evaluates the kind
/// of position it was actually fitted on.
pub type EvalFn<'a> = &'a (dyn Fn(&Game, PlayerId) -> Score + Sync);

/// Alpha-beta with a transposition table.
///
/// `depth` counts *decision points*, not turns: the turn machine collapses every
/// automatic step, so a depth of 10 covers far more game than it sounds like.
#[allow(clippy::too_many_arguments)]
pub fn alpha_beta(
    g: &mut Game,
    tt: &mut TranspositionTable,
    c: &ConstraintSet,
    me: PlayerId,
    depth: u8,
    alpha: Score,
    beta: Score,
    stats: &mut SearchStats,
) -> Score {
    alpha_beta_eval(g, tt, c, me, depth, alpha, beta, stats, &evaluate)
}

/// [`alpha_beta`] with a pluggable leaf evaluator.
#[allow(clippy::too_many_arguments)]
pub fn alpha_beta_eval(
    g: &mut Game,
    tt: &mut TranspositionTable,
    c: &ConstraintSet,
    me: PlayerId,
    depth: u8,
    mut alpha: Score,
    mut beta: Score,
    stats: &mut SearchStats,
    eval: EvalFn,
) -> Score {
    stats.nodes += 1;

    // Reuse the action list the turn machine already had to build; regenerating
    // it here would double the dominant per-node cost.
    let Some(actions) = rules::advance_to_decision_actions(g, c) else {
        // Terminal: exact regardless of remaining depth.
        stats.terminal_nodes += 1;
        return if g.players[me.idx()].lost {
            LOSS
        } else if g.players[me.opponent().idx()].lost {
            WIN
        } else {
            0
        };
    };

    if depth == 0 {
        stats.depth_cutoffs += 1;
        return eval(g, me);
    }

    let key = g.hash;
    if let Some(s) = tt.probe(key, depth, alpha, beta) {
        return s;
    }

    let maximizing = g.priority == me;
    let alpha_orig = alpha;
    let beta_orig = beta;
    let mut best = if maximizing { LOSS - 1 } else { WIN + 1 };

    for a in &actions {
        apply_action(g, a);
        let score = alpha_beta_eval(g, tt, c, me, depth - 1, alpha, beta, stats, eval);
        undo_action(g);

        if maximizing {
            best = best.max(score);
            alpha = alpha.max(best);
        } else {
            best = best.min(score);
            beta = beta.min(best);
        }
        if alpha >= beta {
            break;
        }
    }

    let flag = if best <= alpha_orig {
        TT_UPPER
    } else if best >= beta_orig {
        TT_LOWER
    } else {
        TT_EXACT
    };
    tt.store(key, depth, flag, best);
    best
}

/// The result of a lethal search.
#[derive(Debug, Clone)]
pub struct LethalResult {
    /// The winning line, in order, if one exists.
    pub line: Option<Vec<Action>>,
    pub stats: SearchStats,
}

impl LethalResult {
    pub fn found(&self) -> bool {
        self.line.is_some()
    }

    /// Whether "no lethal" is a proof, or merely "none found within limits".
    ///
    /// This distinction is the whole reason pruning is tracked. Reporting "no
    /// lethal" from a search that never examined half the branches would be
    /// actively misleading, so callers get to know which one they have.
    pub fn is_proof_of_absence(&self) -> bool {
        self.line.is_none() && self.stats.exhaustive()
    }

    pub fn describe(&self, g: &Game) -> String {
        match &self.line {
            Some(line) => {
                let steps: Vec<String> = line
                    .iter()
                    .map(|a| mtg_core::render::render_action(g, a))
                    .collect();
                format!(
                    "lethal line found (assumes the opponent does not interact — \
                     NOT a proof of a forced win): {}\n{}",
                    steps.join(" -> "),
                    self.stats.summary()
                )
            }
            None if self.is_proof_of_absence() => {
                // Sound in this direction: no line wins even with a cooperative
                // opponent, so none wins against a hostile one.
                format!(
                    "no lethal exists this turn, even against a cooperative opponent (proven)\n{}",
                    self.stats.summary()
                )
            }
            None => format!(
                "no lethal found, but the search was not exhaustive — this is not a proof\n{}",
                self.stats.summary()
            ),
        }
    }
}

/// Search for a line that wins this turn, assuming the opponent cooperates.
///
/// **This is an optimistic solver, not a proof of a forced win.** It is a pure
/// reachability search: when it reaches a node where the opponent chooses — a
/// block assignment, an instant-speed response — it explores those branches the
/// same way it explores its own and accepts the first that leads to lethal. So a
/// "lethal found" result means *a line exists that wins if the opponent lets
/// it*, which is the question you actually want answered when the opponent is
/// tapped out or has no blockers, and not the question you want otherwise.
///
/// Being single-agent is what makes it cheap enough to run to real depth. The
/// adversarial version is [`best_action`], which minimaxes properly at the cost
/// of a much smaller feasible depth.
///
/// The negative result is stronger than the positive one: if no line wins even
/// with a cooperative opponent, then none wins against a hostile one either. So
/// [`LethalResult::is_proof_of_absence`] is sound, while a positive result needs
/// the caveat above.
pub fn solve_lethal(g: &mut Game, c: &ConstraintSet, me: PlayerId, max_depth: u8) -> LethalResult {
    let start = std::time::Instant::now();
    let mut stats = SearchStats::default();
    let start_turn = g.turn;
    let mut line = Vec::new();
    let mut visited: std::collections::HashMap<u64, u8> = std::collections::HashMap::new();
    let pruned_before = c.pruned_count();

    let found = lethal_dfs(
        g,
        c,
        me,
        max_depth,
        start_turn,
        &mut line,
        &mut stats,
        &mut visited,
    );

    stats.elapsed_ms = start.elapsed().as_millis();
    stats.constraint_pruned = c.pruned_count() - pruned_before;
    LethalResult {
        line: found.then_some(line),
        stats,
    }
}

#[allow(clippy::too_many_arguments)]
fn lethal_dfs(
    g: &mut Game,
    c: &ConstraintSet,
    me: PlayerId,
    depth: u8,
    start_turn: u16,
    line: &mut Vec<Action>,
    stats: &mut SearchStats,
    visited: &mut std::collections::HashMap<u64, u8>,
) -> bool {
    stats.nodes += 1;

    if g.players[me.opponent().idx()].lost {
        return true;
    }
    if g.players[me.idx()].lost {
        return false;
    }
    if !rules::advance_to_decision(g, c) {
        return g.players[me.opponent().idx()].lost;
    }
    if g.players[me.opponent().idx()].lost {
        return true;
    }
    // Past our own turn: outside the scope of the question.
    if g.turn != start_turn {
        return false;
    }
    if depth == 0 {
        stats.depth_cutoffs += 1;
        return false;
    }

    // Transposition pruning, keyed by remaining depth. "Failed to yield lethal"
    // is only a property of the position *given at least as much budget as the
    // failed attempt had*: a position first reached with one ply left and marked
    // dead would wrongly prune a later visit that arrives via a shorter path
    // with budget to spare. That was a real bug — it silently missed lethals —
    // so the entry records the depth it failed at and only prunes revisits with
    // no more depth than that.
    stats.tt_probes += 1;
    match visited.get(&g.hash) {
        Some(&d) if d >= depth => {
            stats.tt_hits += 1;
            return false;
        }
        _ => {}
    }
    visited.insert(g.hash, depth);

    for a in legal_actions(g, c) {
        apply_action(g, &a);
        line.push(a);
        if lethal_dfs(g, c, me, depth - 1, start_turn, line, stats, visited) {
            undo_action(g);
            return true;
        }
        line.pop();
        undo_action(g);
    }
    false
}

/// Measured branching characteristics of a position.
///
/// Reported rather than assumed: whether a full solve is feasible is a property
/// of the position and the constraints, and the only honest way to answer it is
/// to measure it.
#[derive(Debug, Clone, Default)]
pub struct BranchingProfile {
    pub decision_points: u64,
    pub total_actions: u64,
    pub max_actions: usize,
    pub distinct_states: usize,
    pub mean_branching: f64,
    /// Fraction of visited states already seen. A high rate means the
    /// transposition table will carry most of the load, and a full solve is far
    /// more tractable than the branching factor alone suggests.
    pub transposition_rate: f64,
}

impl BranchingProfile {
    pub fn summary(&self) -> String {
        format!(
            "{} decision points, mean branching {:.1} (max {}), {} distinct states, {:.0}% transposition rate",
            self.decision_points,
            self.mean_branching,
            self.max_actions,
            self.distinct_states,
            self.transposition_rate * 100.0
        )
    }
}

pub fn branching_profile(g: &mut Game, c: &ConstraintSet, depth: u8) -> BranchingProfile {
    let mut p = BranchingProfile::default();
    let mut seen = HashSet::new();
    let (mut revisits, mut visits) = (0u64, 0u64);
    profile_dfs(g, c, depth, &mut p, &mut seen, &mut revisits, &mut visits);
    if p.decision_points > 0 {
        p.mean_branching = p.total_actions as f64 / p.decision_points as f64;
    }
    if visits > 0 {
        p.transposition_rate = revisits as f64 / visits as f64;
    }
    p.distinct_states = seen.len();
    p
}

fn profile_dfs(
    g: &mut Game,
    c: &ConstraintSet,
    depth: u8,
    p: &mut BranchingProfile,
    seen: &mut HashSet<u64>,
    revisits: &mut u64,
    visits: &mut u64,
) {
    if depth == 0 || !rules::advance_to_decision(g, c) {
        return;
    }
    *visits += 1;
    if !seen.insert(g.hash) {
        *revisits += 1;
        return;
    }

    let actions = legal_actions(g, c);
    p.decision_points += 1;
    p.total_actions += actions.len() as u64;
    p.max_actions = p.max_actions.max(actions.len());

    for a in &actions {
        apply_action(g, a);
        profile_dfs(g, c, depth - 1, p, seen, revisits, visits);
        undo_action(g);
    }
}

/// Count leaf nodes at a fixed depth.
///
/// The standard correctness-and-speed benchmark borrowed from chess engines: a
/// perft number that changes when it should not is an immediate signal of a
/// move-generation or undo regression.
pub fn perft(g: &mut Game, c: &ConstraintSet, depth: u8) -> u64 {
    if depth == 0 || !rules::advance_to_decision(g, c) {
        return 1;
    }
    let mut total = 0;
    for a in &legal_actions(g, c) {
        apply_action(g, a);
        total += perft(g, c, depth - 1);
        undo_action(g);
    }
    total
}

/// Pick the best action at the root.
pub fn best_action(
    g: &mut Game,
    c: &ConstraintSet,
    me: PlayerId,
    depth: u8,
    tt_mb: usize,
) -> (Option<Action>, Score, SearchStats) {
    best_action_eval(g, c, me, depth, tt_mb, &evaluate)
}

/// [`best_action`] with a pluggable leaf evaluator.
pub fn best_action_eval(
    g: &mut Game,
    c: &ConstraintSet,
    me: PlayerId,
    depth: u8,
    tt_mb: usize,
    eval: EvalFn,
) -> (Option<Action>, Score, SearchStats) {
    let start = std::time::Instant::now();
    let mut tt = TranspositionTable::with_capacity_mb(tt_mb);
    let mut stats = SearchStats::default();
    let pruned_before = c.pruned_count();

    if !rules::advance_to_decision(g, c) {
        return (None, eval(g, me), stats);
    }
    let actions = legal_actions(g, c);
    let mut best: (Option<Action>, Score) = (None, LOSS - 1);

    for a in &actions {
        apply_action(g, a);
        let score = alpha_beta_eval(g, &mut tt, c, me, depth, LOSS - 1, WIN + 1, &mut stats, eval);
        undo_action(g);
        if score > best.1 {
            best = (Some(a.clone()), score);
        }
    }

    stats.tt_hits = tt.hits;
    stats.tt_probes = tt.probes;
    stats.elapsed_ms = start.elapsed().as_millis();
    stats.constraint_pruned = c.pruned_count() - pruned_before;
    (best.0, best.1, stats)
}

/// Iterative deepening until a depth or wall-clock budget runs out.
pub fn search_with_budget(
    g: &mut Game,
    c: &ConstraintSet,
    me: PlayerId,
    max_depth: u8,
    budget_ms: u128,
) -> (Option<Action>, Score, SearchStats) {
    let start = std::time::Instant::now();
    let mut best = (None, 0, SearchStats::default());
    for d in 1..=max_depth {
        if start.elapsed().as_millis() > budget_ms {
            break;
        }
        best = best_action(g, c, me, d, 64);
        // A proven win or loss cannot improve with more depth.
        if best.1 >= WIN || best.1 <= LOSS {
            break;
        }
    }
    best.2.elapsed_ms = start.elapsed().as_millis();
    best
}

/// Whether the position is in a step where a lethal search is worth running.
pub fn worth_checking_lethal(g: &Game, me: PlayerId) -> bool {
    g.active == me && !matches!(g.step, Step::Cleanup | Step::Untap)
}
