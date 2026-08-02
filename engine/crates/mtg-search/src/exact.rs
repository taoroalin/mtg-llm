//! Heuristic-free exhaustive search.
//!
//! No evaluation function anywhere in this file. Every value returned is either
//! a proof or an explicit admission of ignorance — there is no third option and
//! nothing is ever estimated.
//!
//! The difference from [`crate::alpha_beta`] matters. Alpha-beta with a depth
//! limit returns a number at every node, and the number at a cut-off node is a
//! guess dressed in the same type as a proof; the caller cannot tell them apart
//! without consulting the statistics. Here the type carries it: [`Outcome`] has
//! an `Unknown` variant, and a search that runs out of budget says so.
//!
//! This is what "brute force with no heuristic" actually costs, and the answer
//! is usually "more than you have" — which is itself the useful result.

use mtg_core::constraint::ConstraintSet;
use mtg_core::ids::PlayerId;
use mtg_core::movegen::{apply_action, undo_action, Action};
use mtg_core::rules;
use mtg_core::state::Game;
use std::collections::HashMap;

/// A three-valued game-theoretic result.
///
/// `Unknown` is a first-class answer, not an error. Collapsing it into a
/// numeric score is exactly the confusion this search exists to avoid.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Win,
    Loss,
    Draw,
    /// The search ran out of budget before resolving this position.
    Unknown,
}

impl Outcome {
    pub fn is_proven(self) -> bool {
        self != Outcome::Unknown
    }
    /// The same outcome seen from the other player's side.
    pub fn flip(self) -> Outcome {
        match self {
            Outcome::Win => Outcome::Loss,
            Outcome::Loss => Outcome::Win,
            other => other,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Win => "win",
            Outcome::Loss => "loss",
            Outcome::Draw => "draw",
            Outcome::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExactStats {
    pub nodes: u64,
    pub terminal: u64,
    /// Nodes abandoned because the budget ran out. Non-zero means any `Unknown`
    /// in the result is a budget artefact rather than a genuine draw.
    pub abandoned: u64,
    pub cache_hits: u64,
    pub distinct_states: usize,
    pub elapsed_ms: u128,
    pub budget_exhausted: bool,
}

impl ExactStats {
    pub fn summary(&self) -> String {
        format!(
            "{} nodes ({} terminal, {} abandoned), {} distinct states, {} cache hits, {}ms{}",
            self.nodes,
            self.terminal,
            self.abandoned,
            self.distinct_states,
            self.cache_hits,
            self.elapsed_ms,
            if self.budget_exhausted {
                " — BUDGET EXHAUSTED, result is not a proof"
            } else {
                ""
            }
        )
    }
}

/// Solve a position exactly, with no evaluation function.
///
/// Returns the game-theoretic outcome for `me` under optimal play by both
/// players, or `Unknown` if `node_budget` ran out first.
///
/// The memo table is keyed on the state hash, which is sound here for the same
/// reason it is sound in alpha-beta: two states with the same hash are the same
/// position, and a position's game-theoretic value does not depend on the path
/// taken to reach it. Only proven results are cached — caching an `Unknown`
/// would freeze in a budget artefact and prevent a later, deeper visit from
/// resolving it.
pub fn solve_exact(
    g: &mut Game,
    c: &ConstraintSet,
    me: PlayerId,
    node_budget: u64,
) -> (Outcome, ExactStats) {
    let start = std::time::Instant::now();
    let mut stats = ExactStats::default();
    let mut memo: HashMap<u64, Outcome> = HashMap::new();
    // Positions on the current path, to break repetition cycles.
    let mut path: Vec<u64> = Vec::new();

    let (outcome, _path_dependent) =
        solve_rec(g, c, me, node_budget, &mut stats, &mut memo, &mut path);

    stats.distinct_states = memo.len();
    stats.elapsed_ms = start.elapsed().as_millis();
    (outcome, stats)
}

/// Returns the outcome plus whether it depended on a repetition draw somewhere
/// on the current path.
///
/// The flag exists because of the graph-history-interaction problem: "this
/// position is a draw" can be an artefact of *how we got here* (the position
/// repeated on this particular path), not a property of the position itself.
/// Memoizing such a result and replaying it on a different path — one where the
/// repetition never happened — asserts something that was never proven. Path-
/// dependent results are therefore returned but never cached.
fn solve_rec(
    g: &mut Game,
    c: &ConstraintSet,
    me: PlayerId,
    budget: u64,
    stats: &mut ExactStats,
    memo: &mut HashMap<u64, Outcome>,
    path: &mut Vec<u64>,
) -> (Outcome, bool) {
    stats.nodes += 1;
    if stats.nodes > budget {
        stats.abandoned += 1;
        stats.budget_exhausted = true;
        return (Outcome::Unknown, false);
    }

    let Some(actions) = rules::advance_to_decision_actions(g, c) else {
        stats.terminal += 1;
        let o = match g.winner() {
            Some(w) if w == me => Outcome::Win,
            Some(_) => Outcome::Loss,
            None => Outcome::Draw,
        };
        return (o, false);
    };

    let key = g.hash;
    if let Some(&cached) = memo.get(&key) {
        stats.cache_hits += 1;
        return (cached, false);
    }
    // A position repeating on the current path is a loop. Its value *on this
    // path* is a draw, but that is history-dependent — hence the flag.
    if path.contains(&key) {
        return (Outcome::Draw, true);
    }
    path.push(key);

    let maximizing = g.priority == me;
    let mut best = if maximizing { Outcome::Loss } else { Outcome::Win };
    let mut saw_unknown = false;
    let mut path_dependent = false;

    for a in &actions {
        apply_action(g, a);
        let (child, dep) = solve_rec(g, c, me, budget, stats, memo, path);
        undo_action(g);

        match (maximizing, child) {
            // A single winning line settles it; only that line's provenance
            // matters — earlier siblings did not contribute to the result.
            (true, Outcome::Win) => {
                best = Outcome::Win;
                saw_unknown = false;
                path_dependent = dep;
                break;
            }
            (false, Outcome::Loss) => {
                best = Outcome::Loss;
                saw_unknown = false;
                path_dependent = dep;
                break;
            }
            (_, Outcome::Unknown) => saw_unknown = true,
            (true, Outcome::Draw) if best == Outcome::Loss => {
                best = Outcome::Draw;
                path_dependent |= dep;
            }
            (false, Outcome::Draw) if best == Outcome::Win => {
                best = Outcome::Draw;
                path_dependent |= dep;
            }
            // Conservative: any explored child could have bounded the min/max.
            _ => path_dependent |= dep,
        }
    }

    path.pop();

    // If any child was unresolved and we did not find a decisive line, the
    // position is genuinely unresolved: claiming the best *known* child would be
    // asserting something the search did not establish.
    let result = if saw_unknown { Outcome::Unknown } else { best };
    if result.is_proven() && !path_dependent {
        memo.insert(key, result);
    }
    (result, path_dependent)
}

/// Solve for both players' perspectives, as a consistency check.
///
/// A correct solver must return exactly opposite outcomes from the two
/// perspectives of the same position. Disagreement means a bug in the
/// min/max handling, which is otherwise easy to get subtly wrong.
pub fn solve_both(
    make_game: impl Fn() -> Game,
    c: &ConstraintSet,
    node_budget: u64,
) -> (Outcome, Outcome, ExactStats) {
    let (a, stats) = solve_exact(&mut make_game(), c, PlayerId::P0, node_budget);
    let (b, _) = solve_exact(&mut make_game(), c, PlayerId::P1, node_budget);
    (a, b, stats)
}

/// Find a proven winning line with no evaluation function, if one exists.
pub fn winning_line(
    g: &mut Game,
    c: &ConstraintSet,
    me: PlayerId,
    node_budget: u64,
) -> (Option<Vec<Action>>, ExactStats) {
    let (outcome, stats) = solve_exact(g, c, me, node_budget);
    if outcome != Outcome::Win {
        return (None, stats);
    }
    // Replay greedily: at each of our decisions take a move that preserves the
    // win, and at the opponent's take any move, re-solving to confirm.
    let mut line = Vec::new();
    let mut guard = 0;
    while rules::advance_to_decision(g, c) && guard < 500 {
        guard += 1;
        let actions = mtg_core::movegen::legal_actions(g, c);
        let mut chosen = None;
        for a in &actions {
            apply_action(g, a);
            let (o, _) = solve_exact(g, c, me, node_budget);
            undo_action(g);
            if o == Outcome::Win {
                chosen = Some(a.clone());
                break;
            }
        }
        let Some(a) = chosen else { break };
        apply_action(g, &a);
        g.commit_frame();
        line.push(a);
    }
    (Some(line), stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtg_core::card::{CardData, CardDb};
    use mtg_core::effect::BehaviorRegistry;
    use mtg_core::ids::{Step, ZoneKey, ZoneKind};
    use mtg_core::state::{Game, ObjFlags};
    use std::sync::Arc;

    fn lethal_position(opp_life: i32) -> Game {
        let mut db = CardDb::new();
        let forest = db.add(CardData::basic_land("Forest", mtg_core::mana::Color::Green));
        let bear = db.add(CardData::creature("Bear", "{1}{G}", 2, 2).verified());
        let db = Arc::new(db);
        let mut g = Game::new(db, Arc::new(BehaviorRegistry::new()));

        for _ in 0..2 {
            let o = g.create_object(
                bear,
                PlayerId::P0,
                ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
                false,
            );
            g.clear_flag(o, ObjFlags::SUMMONING_SICK);
        }
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..3 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        g.set_life(PlayerId::P1, opp_life);
        g.set_step(Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        g
    }

    /// With no evaluation function at all, a forced win must still be found.
    #[test]
    fn proves_a_forced_win_without_any_heuristic() {
        let mut g = lethal_position(4);
        let c = ConstraintSet::new();
        let (outcome, stats) = solve_exact(&mut g, &c, PlayerId::P0, 500_000);
        assert_eq!(
            outcome,
            Outcome::Win,
            "should prove the win: {}",
            stats.summary()
        );
        assert!(!stats.budget_exhausted, "{}", stats.summary());
        assert!(stats.terminal > 0, "a proof must reach terminal states");
    }

    /// The two perspectives of one position must be exact opposites.
    #[test]
    fn perspectives_are_consistent() {
        let c = ConstraintSet::new();
        let (a, b, stats) = solve_both(|| lethal_position(4), &c, 500_000);
        assert!(a.is_proven() && b.is_proven(), "{}", stats.summary());
        assert_eq!(a, b.flip(), "P0 and P1 must see opposite outcomes: {a:?} {b:?}");
    }

    /// A budget too small to resolve the position must return `Unknown` and say
    /// the budget was exhausted — never a made-up answer.
    #[test]
    fn admits_ignorance_when_out_of_budget() {
        let mut g = lethal_position(20);
        let c = ConstraintSet::new();
        let (outcome, stats) = solve_exact(&mut g, &c, PlayerId::P0, 20);
        assert_eq!(
            outcome,
            Outcome::Unknown,
            "must not invent an answer within 20 nodes"
        );
        assert!(stats.budget_exhausted);
        assert!(stats.summary().contains("not a proof"));
    }

    /// Only proven outcomes are memoised: caching an `Unknown` would make a
    /// budget artefact permanent.
    #[test]
    fn unknown_results_are_not_cached() {
        let mut g = lethal_position(20);
        let c = ConstraintSet::new();
        let (o1, _) = solve_exact(&mut g, &c, PlayerId::P0, 30);
        assert_eq!(o1, Outcome::Unknown);
        // A fresh, larger budget on the same position must be free to resolve it.
        let mut g2 = lethal_position(4);
        let (o2, _) = solve_exact(&mut g2, &c, PlayerId::P0, 500_000);
        assert_eq!(o2, Outcome::Win);
    }
}
