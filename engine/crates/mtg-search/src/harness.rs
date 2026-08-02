//! Match simulation and measurement.
//!
//! Two questions this answers, both of which need many complete games rather
//! than one deep search:
//!
//! - **How much of the game can we actually solve?** [`frontier_scan`] walks
//!   depth by depth and reports where proof gives way to guessing.
//! - **Which deck is favoured?** [`play_match`] runs games under a policy and
//!   reports a win rate with a confidence interval, so the number carries its own
//!   error bar instead of being quoted as if exact.

use crate::{best_action, SearchStats};
use mtg_core::constraint::ConstraintSet;
use mtg_core::ids::PlayerId;
use mtg_core::movegen::{apply_action, legal_actions, Action};
use mtg_core::rules;
use mtg_core::state::Game;

/// How a simulated player picks actions.
#[derive(Clone, Copy, Debug)]
pub enum Policy {
    /// Uniformly random among legal actions. The baseline: any policy that
    /// cannot beat this is not doing anything.
    Random,
    /// One-ply greedy on the static evaluation.
    Greedy,
    /// Alpha-beta to a fixed depth.
    Search { depth: u8, tt_mb: usize },
    /// Greedy, but taking a uniformly random action with probability
    /// `epsilon/100`.
    EpsilonGreedy { epsilon: u32 },
    /// One-ply greedy on a trained [`crate::learn::LinearModel`], supplied via
    /// the `model` parameter of [`choose_action`] / [`play_match`].
    ///
    /// Known-flawed by construction and kept as the cautionary baseline: the
    /// model is trained on settled positions, and at one ply it must rank
    /// transient post-action states it has barely seen. Prefer
    /// [`Policy::ModelSearch`].
    ModelGreedy,
    /// Alpha-beta with the trained model as leaf evaluator. Depth resolves the
    /// transients (stack, combat) before the model is consulted, so the model
    /// evaluates the kind of position it was fitted on.
    ModelSearch { depth: u8, tt_mb: usize },
}

impl Policy {
    pub fn name(&self) -> String {
        match self {
            Policy::Random => "random".into(),
            Policy::Greedy => "greedy".into(),
            Policy::Search { depth, .. } => format!("search(d{depth})"),
            Policy::EpsilonGreedy { epsilon } => format!("eps-greedy({epsilon}%)"),
            Policy::ModelGreedy => "model-greedy".into(),
            Policy::ModelSearch { depth, .. } => format!("model-search(d{depth})"),
        }
    }
}

/// Deterministic PRNG, so a reported win rate is reproducible from its seed.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

/// Pick an action under a policy. Public so the training-data generator can
/// drive games with the same code paths the match harness uses.
/// Returns the chosen action and the number of search nodes spent choosing it
/// (zero for the one-ply policies).
pub fn choose_action(
    g: &mut Game,
    c: &ConstraintSet,
    p: Policy,
    me: PlayerId,
    rng: &mut Rng,
    model: Option<&crate::learn::LinearModel>,
) -> (Action, u64) {
    let actions = legal_actions(g, c);
    choose_action_from(g, c, p, me, rng, model, actions)
}

/// [`choose_action`] with a pre-generated action list.
///
/// The turn machine already built the legal actions to find the decision point;
/// regenerating them inside the policy doubled move generation on the two
/// hottest paths in the engine (match play and training-data rollouts).
#[allow(clippy::too_many_arguments)]
pub fn choose_action_from(
    g: &mut Game,
    c: &ConstraintSet,
    p: Policy,
    me: PlayerId,
    rng: &mut Rng,
    model: Option<&crate::learn::LinearModel>,
    actions: Vec<Action>,
) -> (Action, u64) {
    match p {
        Policy::Random => (actions[rng.below(actions.len())].clone(), 0),
        Policy::Greedy => (one_ply_best(g, &actions, |g| crate::evaluate(g, me)), 0),
        Policy::ModelGreedy => {
            let m = model.expect("Policy::ModelGreedy requires a model");
            (one_ply_best(g, &actions, |g| m.evaluate(g, me)), 0)
        }
        Policy::Search { depth, tt_mb } => {
            let (a, _, stats) = best_action(g, c, me, depth, tt_mb);
            (a.unwrap_or_else(|| actions[0].clone()), stats.nodes)
        }
        Policy::ModelSearch { depth, tt_mb } => {
            let m = model.expect("Policy::ModelSearch requires a model");
            let eval = |g: &Game, me: PlayerId| m.evaluate(g, me);
            let (a, _, stats) = crate::best_action_eval(g, c, me, depth, tt_mb, &eval);
            (a.unwrap_or_else(|| actions[0].clone()), stats.nodes)
        }
        Policy::EpsilonGreedy { epsilon } => {
            if rng.below(100) < epsilon as usize {
                (actions[rng.below(actions.len())].clone(), 0)
            } else {
                choose_action_from(g, c, Policy::Greedy, me, rng, model, actions)
            }
        }
    }
}

fn one_ply_best(
    g: &mut Game,
    actions: &[Action],
    mut eval: impl FnMut(&Game) -> crate::Score,
) -> Action {
    let mut best = (actions[0].clone(), crate::Score::MIN);
    for a in actions {
        apply_action(g, a);
        let v = eval(g);
        mtg_core::movegen::undo_action(g);
        if v > best.1 {
            best = (a.clone(), v);
        }
    }
    best.0
}

/// The outcome of a series of games.
#[derive(Debug, Clone, Default)]
pub struct MatchResult {
    pub games: u32,
    pub wins_a: u32,
    pub wins_b: u32,
    pub draws: u32,
    /// Games that hit the safety limit without ending. Reported rather than
    /// silently dropped: a stalled game is evidence of a rules bug or a policy
    /// that refuses to act, and folding it into "draws" would hide that.
    pub unfinished: u32,
    pub total_nodes: u64,
    pub elapsed_ms: u128,
}

impl MatchResult {
    /// Deck A's win rate among decided games.
    pub fn win_rate_a(&self) -> f64 {
        let decided = self.wins_a + self.wins_b;
        if decided == 0 {
            0.5
        } else {
            self.wins_a as f64 / decided as f64
        }
    }

    /// Wald 95% confidence interval on the win rate.
    ///
    /// Quoted alongside the point estimate because at these sample sizes the
    /// interval is wide, and a bare "58%" would imply a precision the data does
    /// not have.
    pub fn ci95(&self) -> (f64, f64) {
        let n = (self.wins_a + self.wins_b) as f64;
        if n < 2.0 {
            return (0.0, 1.0);
        }
        let p = self.win_rate_a();
        let se = (p * (1.0 - p) / n).sqrt();
        ((p - 1.96 * se).max(0.0), (p + 1.96 * se).min(1.0))
    }

    pub fn summary(&self, name_a: &str, name_b: &str) -> String {
        let (lo, hi) = self.ci95();
        format!(
            "{name_a} vs {name_b}: {}-{} ({} draws, {} unfinished) over {} games — \
             {name_a} wins {:.1}% [95% CI {:.1}–{:.1}%], {} nodes, {}ms",
            self.wins_a,
            self.wins_b,
            self.draws,
            self.unfinished,
            self.games,
            self.win_rate_a() * 100.0,
            lo * 100.0,
            hi * 100.0,
            self.total_nodes,
            self.elapsed_ms
        )
    }
}

/// Play one game to completion under the given policies.
///
/// Returns the winner, or `None` for a draw. `Err` means the game did not finish
/// within `max_decisions`.
pub fn play_game(
    g: &mut Game,
    c: &ConstraintSet,
    policy_a: Policy,
    policy_b: Policy,
    rng: &mut Rng,
    max_decisions: u32,
    model: Option<&crate::learn::LinearModel>,
) -> Result<(Option<PlayerId>, u64), ()> {
    let mut decisions = 0;
    let mut nodes = 0u64;
    while let Some(actions) = rules::advance_to_decision_actions(g, c) {
        decisions += 1;
        if decisions > max_decisions {
            return Err(());
        }
        let me = g.priority;
        let policy = if me == PlayerId::P0 { policy_a } else { policy_b };
        let (action, n) = choose_action_from(g, c, policy, me, rng, model, actions);
        nodes += n;
        apply_action(g, &action);
        g.commit_frame();
    }
    Ok((g.winner(), nodes))
}

/// Run a series of games between two decks.
///
/// `make_game(seed, a_plays_first)` builds a fresh game. Play order alternates
/// across games, because in Magic it is worth a real amount and a match measured
/// with one deck always on the play is measuring the wrong thing.
pub fn play_match(
    make_game: impl FnMut(u64, bool) -> Game,
    c: &ConstraintSet,
    policy_a: Policy,
    policy_b: Policy,
    games: u32,
    seed: u64,
    max_decisions: u32,
) -> MatchResult {
    play_match_with(make_game, c, policy_a, policy_b, games, seed, max_decisions, None)
}

/// As [`play_match`], with a model available to any [`Policy::ModelGreedy`]
/// participant.
#[allow(clippy::too_many_arguments)]
pub fn play_match_with(
    mut make_game: impl FnMut(u64, bool) -> Game,
    c: &ConstraintSet,
    policy_a: Policy,
    policy_b: Policy,
    games: u32,
    seed: u64,
    max_decisions: u32,
    model: Option<&crate::learn::LinearModel>,
) -> MatchResult {
    let start = std::time::Instant::now();
    let mut r = MatchResult {
        games,
        ..Default::default()
    };
    let mut rng = Rng(seed | 1);

    for i in 0..games {
        let a_first = i % 2 == 0;
        let mut g = make_game(seed.wrapping_add(i as u64).wrapping_mul(0x9E37_79B9), a_first);
        // Deck A is always P0; only who takes the first turn alternates.
        match play_game(&mut g, c, policy_a, policy_b, &mut rng, max_decisions, model) {
            Ok((Some(PlayerId::P0), n)) => {
                r.wins_a += 1;
                r.total_nodes += n;
            }
            Ok((Some(_), n)) => {
                r.wins_b += 1;
                r.total_nodes += n;
            }
            Ok((None, n)) => {
                r.draws += 1;
                r.total_nodes += n;
            }
            Err(()) => r.unfinished += 1,
        }
    }
    r.elapsed_ms = start.elapsed().as_millis();
    r
}

/// One row of a depth-by-depth feasibility scan.
#[derive(Debug, Clone)]
pub struct FrontierRow {
    pub depth: u8,
    pub stats: SearchStats,
}

/// Search the same position at increasing depth, recording where proof gives
/// way to estimation.
///
/// This is the direct answer to "how many states can we not evaluate": each row
/// reports how many leaves were terminal (exact) versus depth-limited (guessed),
/// and the node count shows how fast the cost grows.
pub fn frontier_scan(
    make_game: impl Fn() -> Game,
    c: &ConstraintSet,
    me: PlayerId,
    max_depth: u8,
    node_budget: u64,
) -> Vec<FrontierRow> {
    let mut rows = Vec::new();
    for depth in 1..=max_depth {
        let mut g = make_game();
        let (_, _, stats) = best_action(&mut g, c, me, depth, 64);
        let nodes = stats.nodes;
        rows.push(FrontierRow { depth, stats });
        if nodes > node_budget {
            break;
        }
    }
    rows
}

/// Render a frontier scan as a table.
pub fn render_frontier(rows: &[FrontierRow]) -> String {
    let mut s = String::from("depth |      nodes |   proven | estimated | coverage | time\n");
    s.push_str("------+------------+----------+-----------+----------+------\n");
    for r in rows {
        s.push_str(&format!(
            "{:5} | {:10} | {:8} | {:9} | {:7.1}% | {:4}ms\n",
            r.depth,
            r.stats.nodes,
            r.stats.terminal_nodes,
            r.stats.depth_cutoffs,
            r.stats.coverage() * 100.0,
            r.stats.elapsed_ms
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// End-to-end: a trained (here hand-set) model must actually be able to
    /// drive play. With all weight on life_diff, the model policy must choose
    /// the lethal attack over passing.
    #[test]
    fn model_greedy_plays_toward_its_evaluation() {
        use mtg_core::card::{CardData, CardDb};
        use mtg_core::effect::BehaviorRegistry;
        use mtg_core::ids::{Step, ZoneKey, ZoneKind};
        use mtg_core::state::ObjFlags;
        use std::sync::Arc;

        let mut db = CardDb::new();
        let bear = db.add(CardData::creature("Bear", "{1}{G}", 2, 2).verified());
        let forest = db.add(CardData::basic_land("Forest", mtg_core::mana::Color::Green));
        let db = Arc::new(db);
        let mut g = Game::new(db, Arc::new(BehaviorRegistry::new()));
        let o = g.create_object(
            bear,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
            false,
        );
        g.clear_flag(o, ObjFlags::SUMMONING_SICK);
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..5 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        g.set_step(Step::DeclareAttackers);
        g.set_priority(PlayerId::P0);

        // Weight on unblocked attacker power: visible the moment attackers are
        // declared, which is what makes a one-ply policy able to attack at all.
        let mut model = crate::learn::LinearModel::default();
        let i = crate::learn::FEATURE_NAMES
            .iter()
            .position(|n| *n == "unblocked_power_me")
            .unwrap();
        model.weights[i] = 5.0;

        let c = ConstraintSet::new();
        let mut rng = Rng(1);
        let (a, _) = choose_action(&mut g, &c, Policy::ModelGreedy, PlayerId::P0, &mut rng, Some(&model));
        assert!(
            matches!(a, Action::DeclareAttackers(_)),
            "a life-diff model must attack rather than pass, chose {a:?}"
        );
    }

    /// The evaluation must make developing your position look good.
    ///
    /// This is the regression guard for the bug where a card in hand outscored a
    /// land in play: a greedy player simply never acted, and every game ran to
    /// decking with an untouched board. Checking the win rate would not have
    /// caught it — the games "completed" and produced a clean-looking 100%.
    #[test]
    fn playing_a_land_is_an_improvement() {
        use mtg_core::card::{CardData, CardDb};
        use mtg_core::effect::BehaviorRegistry;
        use mtg_core::ids::{ZoneKey, ZoneKind};
        use mtg_core::mana::Color;
        use std::sync::Arc;

        let mut db = CardDb::new();
        let forest = db.add(CardData::basic_land("Forest", Color::Green));
        let mut g = Game::new(Arc::new(db), Arc::new(BehaviorRegistry::new()));
        let card = g.create_object(
            forest,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );

        let before = crate::evaluate(&g, PlayerId::P0);
        apply_action(&mut g, &Action::PlayLand(card));
        let after = crate::evaluate(&g, PlayerId::P0);
        mtg_core::movegen::undo_action(&mut g);

        assert!(
            after > before,
            "playing a land must improve the evaluation ({before} -> {after}); \
             otherwise a greedy player never develops"
        );
    }
}
