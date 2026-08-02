//! A trainable linear evaluator.
//!
//! The handcrafted evaluation in [`crate::evaluate`] has weights I picked by
//! hand, and one of them was badly wrong in a way that silently broke every
//! simulated game (a card in hand outscored a land in play, so nobody ever
//! developed). The fix for that class of error is not more careful hand-tuning;
//! it is to fit the weights to data and let the fit tell you when a feature is
//! pulling the wrong way.
//!
//! The model is deliberately linear. Not because linear is best, but because the
//! weights stay readable: `dump_weights` prints a signed number per named
//! feature, so a wrong sign is visible rather than buried in a network. The
//! feature extractor is where the modelling effort goes.
//!
//! Training data comes from self-play: every sampled position is labelled with
//! the game's eventual winner, and the model fits `P(the player to move wins)`
//! by logistic regression.

use mtg_core::card::{Keywords, TypeSet};
use mtg_core::ids::{PlayerId, ZoneKind};
use mtg_core::rules;
use mtg_core::state::{Game, ObjFlags};

/// Named features, in extraction order.
///
/// Kept as a const array rather than inline strings so the names and the
/// extractor cannot drift apart — [`extract`] pushes exactly one value per name
/// and a debug assertion checks the count.
pub const FEATURE_NAMES: &[&str] = &[
    "life_diff",
    "life_me",
    "life_opp",
    "creatures_me",
    "creatures_opp",
    "power_me",
    "power_opp",
    "toughness_me",
    "toughness_opp",
    "biggest_power_me",
    "biggest_power_opp",
    "mana_me",
    "mana_opp",
    "untapped_mana_me",
    "hand_me",
    "hand_opp",
    "library_me",
    "library_opp",
    "graveyard_me",
    "graveyard_opp",
    "untapped_creatures_me",
    "untapped_creatures_opp",
    "evasive_power_me",
    "evasive_power_opp",
    "summoning_sick_me",
    "stack_size",
    "is_my_turn",
    "turn",
    "stack_power_me",
    "stack_toughness_me",
    "stack_power_opp",
    "stack_toughness_opp",
    "unblocked_power_me",
    "unblocked_power_opp",
    "on_the_play_me",
];

pub const NUM_FEATURES: usize = FEATURE_NAMES.len();

/// Extract the feature vector for `me`.
///
/// Values are scaled to roughly unit range so that a single learning rate works
/// across all of them; unscaled features would let life totals dominate the
/// gradient purely because they are numerically larger.
pub fn extract(g: &Game, me: PlayerId) -> Vec<f32> {
    let opp = me.opponent();
    let mut f = Vec::with_capacity(NUM_FEATURES);

    let life_me = g.players[me.idx()].life as f32;
    let life_opp = g.players[opp.idx()].life as f32;
    f.push((life_me - life_opp) / 20.0);
    f.push(life_me / 20.0);
    f.push(life_opp / 20.0);

    for p in [me, opp] {
        f.push(g.creatures_of(p).count() as f32 / 5.0);
    }
    for p in [me, opp] {
        let power: i32 = g.creatures_of(p).map(|o| rules::derived_pt(g, o).0 as i32).sum();
        f.push(power as f32 / 10.0);
    }
    for p in [me, opp] {
        let tou: i32 = g.creatures_of(p).map(|o| rules::derived_pt(g, o).1 as i32).sum();
        f.push(tou as f32 / 10.0);
    }
    for p in [me, opp] {
        let biggest = g
            .creatures_of(p)
            .map(|o| rules::derived_pt(g, o).0 as i32)
            .max()
            .unwrap_or(0);
        f.push(biggest as f32 / 6.0);
    }

    for p in [me, opp] {
        f.push(g.permanents_of(p).filter(|&o| g.card(o).is_mana_source()).count() as f32 / 6.0);
    }
    // Mana actually available right now, which is what gates casting.
    f.push(
        g.permanents_of(me)
            .filter(|&o| g.card(o).is_mana_source() && !g.has_flag(o, ObjFlags::TAPPED))
            .count() as f32
            / 6.0,
    );

    for p in [me, opp] {
        f.push(g.hand(p).len() as f32 / 7.0);
    }
    for p in [me, opp] {
        f.push(g.library(p).len() as f32 / 40.0);
    }
    for p in [me, opp] {
        f.push(g.zone(ZoneKind::Graveyard, p).len() as f32 / 10.0);
    }

    // Untapped creatures are potential blockers, which is a different resource
    // from creature count.
    for p in [me, opp] {
        f.push(
            g.creatures_of(p)
                .filter(|&o| !g.has_flag(o, ObjFlags::TAPPED))
                .count() as f32
                / 5.0,
        );
    }

    // Power that is hard to block is worth more than raw power.
    for p in [me, opp] {
        let evasive: i32 = g
            .creatures_of(p)
            .filter(|&o| {
                let k = rules::derived_keywords(g, o);
                k.has(Keywords::FLYING) || k.has(Keywords::MENACE) || k.has(Keywords::TRAMPLE)
            })
            .map(|o| rules::derived_pt(g, o).0 as i32)
            .sum();
        f.push(evasive as f32 / 8.0);
    }

    f.push(
        g.creatures_of(me)
            .filter(|&o| g.has_flag(o, ObjFlags::SUMMONING_SICK))
            .count() as f32
            / 3.0,
    );

    // Spells on the stack: pending value that board features cannot see.
    let stack: i32 = g
        .stack()
        .iter()
        .map(|&o| {
            let sign = if g.controller(o) == me { 1 } else { -1 };
            let c = g.card(o);
            sign * if c.types.has(TypeSet::CREATURE) { 2 } else { 1 }
        })
        .sum();
    f.push(stack as f32 / 3.0);

    f.push(if g.active == me { 1.0 } else { 0.0 });
    f.push(g.turn as f32 / 20.0);

    // Pending creatures on the stack, as real stats rather than a lump count.
    // These features exist because of a distribution-shift failure: a policy
    // ranks *post-action* states — spell on the stack, mana just tapped — but
    // positions sampled at decision points almost never have an occupied
    // stack, so a lump "stack_size" feature learned ~zero weight and the model
    // refused to ever cast (it could see the mana leaving but not the creature
    // arriving). The sampler now also records post-action states so these
    // features actually appear in training data.
    for p in [me, opp] {
        let (mut sp, mut st) = (0i32, 0i32);
        for &o in g.stack() {
            if g.controller(o) != p || g.has_flag(o, ObjFlags::IS_ABILITY) {
                continue;
            }
            let card = g.card(o);
            if card.types.has(TypeSet::CREATURE) {
                sp += card.power as i32;
                st += card.toughness as i32;
            }
        }
        f.push(sp as f32 / 8.0);
        f.push(st as f32 / 8.0);
    }

    // Declared, unblocked attackers: the combat damage about to happen. The
    // handcrafted evaluator was blind to this and it made one-ply play
    // combat-free; the learner gets the same signal so it can weight it itself.
    for p in [me, opp] {
        let unblocked: i32 = g
            .battlefield()
            .iter()
            .filter(|&&o| {
                g.controller(o) == p
                    && g.has_flag(o, ObjFlags::ATTACKING)
                    && !g.has_flag(o, ObjFlags::WAS_BLOCKED)
            })
            .map(|&o| rules::derived_pt(g, o).0.max(0) as i32)
            .sum();
        f.push(unblocked as f32 / 8.0);
    }

    // Whether `me` took the first turn, recovered from turn parity (two-player
    // alternation: the starter is active on odd turns). This is a *confound
    // control*, not a play signal: being on the play predicts winning, and when
    // that variance had no feature of its own, logistic regression paid for it
    // by draining the life weights to ~zero — producing a model whose test
    // accuracy was unchanged but which had become indifferent to the life race
    // and lost every validation game. Giving the confound its own column lets
    // it absorb its own variance; being action-invariant, it can never distort
    // an action ranking.
    let starter_active = g.turn % 2 == 1;
    let me_active = g.active == me;
    f.push(if starter_active == me_active { 1.0 } else { 0.0 });

    debug_assert_eq!(
        f.len(),
        NUM_FEATURES,
        "feature count drifted from FEATURE_NAMES"
    );
    f
}

/// A linear model over [`extract`]'s features.
#[derive(Clone, Debug)]
pub struct LinearModel {
    pub weights: Vec<f32>,
    pub bias: f32,
}

impl Default for LinearModel {
    fn default() -> Self {
        LinearModel {
            weights: vec![0.0; NUM_FEATURES],
            bias: 0.0,
        }
    }
}

impl LinearModel {
    /// Raw linear output (a logit).
    pub fn logit(&self, features: &[f32]) -> f32 {
        let mut z = self.bias;
        for (w, x) in self.weights.iter().zip(features) {
            z += w * x;
        }
        z
    }

    /// Predicted probability that `me` wins.
    pub fn win_probability(&self, g: &Game, me: PlayerId) -> f32 {
        sigmoid(self.logit(&extract(g, me)))
    }

    /// Evaluation in the search's score units.
    ///
    /// Maps the win probability onto the same scale the handcrafted evaluator
    /// uses, so the two are interchangeable inside alpha-beta. Clamped short of
    /// `WIN`/`LOSS`, because those are reserved for *proven* results and a model
    /// output must never be mistaken for a proof.
    pub fn evaluate(&self, g: &Game, me: PlayerId) -> crate::Score {
        let p = self.win_probability(g, me).clamp(0.001, 0.999);
        let centred = (p - 0.5) * 2.0; // -1..1
        (centred * 500_000.0) as crate::Score
    }

    /// Print weights sorted by magnitude, with names.
    ///
    /// The point of a linear model: a wrong sign is legible here. Anything whose
    /// sign contradicts basic game sense is either a feature bug or evidence the
    /// training data never explored that dimension.
    pub fn dump_weights(&self) -> String {
        let mut idx: Vec<usize> = (0..self.weights.len()).collect();
        idx.sort_by(|&a, &b| {
            self.weights[b]
                .abs()
                .partial_cmp(&self.weights[a].abs())
                .unwrap()
        });
        let mut s = format!("bias {:+.3}\n", self.bias);
        for i in idx {
            s.push_str(&format!("{:+.3}  {}\n", self.weights[i], FEATURE_NAMES[i]));
        }
        s
    }
}

#[inline]
fn sigmoid(z: f32) -> f32 {
    1.0 / (1.0 + (-z.clamp(-30.0, 30.0)).exp())
}

/// One labelled training position.
#[derive(Clone, Debug)]
pub struct Sample {
    pub features: Vec<f32>,
    /// 1.0 if the player the features are relative to went on to win.
    pub label: f32,
    /// Which self-play game this came from.
    ///
    /// Needed because positions within a game share a label and differ by a card
    /// or two, so they must never be split across train and test — doing so
    /// leaks the answer and reports an accuracy that collapses on new games.
    pub game: u32,
}

/// Generate labelled training positions from diverse, deterministic rollouts.
///
/// The previous sampler was broken at the data level, in two ways that a bare
/// accuracy number hid completely. First, deterministic self-play in a matchup
/// one side dominates produced a corpus with a single label, and the model
/// "achieved" 100% accuracy by predicting the constant. Second, the fix of
/// injecting 35% random actions *throughout* the game meant the label measured
/// the exploration noise, not the position — features cannot predict a coin
/// flip, and the model duly failed to beat the baseline on held-out games.
///
/// This sampler separates the two concerns that were conflated:
///
/// - **Diversity comes from the prefix.** Each game starts with a random-length
///   run (0..=`max_prefix`) of uniformly random actions, scattering the games
///   across genuinely different regions of the state space.
/// - **The label comes from a deterministic continuation.** From the sampled
///   position onward, both sides play plain greedy. The label is therefore a
///   deterministic function of the position — "who wins from here under
///   consistent play" — which is exactly the thing a value function is supposed
///   to predict, and is learnable in principle.
///
/// One position is recorded per game (the state where the prefix ended), as
/// **two** mirrored samples: features from P0's perspective labelled "P0 won",
/// and features from P1's perspective with the flipped label. The mirror doubles
/// the data and teaches the perspective-symmetry directly. Both halves share a
/// game id so the splitter can never put one twin in train and the other in
/// test, which would be leakage of the purest kind.
///
/// Games that end during the prefix, exceed `max_decisions`, or draw are
/// discarded: there is no honest label to give them.
pub fn generate_diverse_samples(
    make_game: impl Fn(u64) -> Game + Sync,
    c: &mtg_core::constraint::ConstraintSet,
    games: u32,
    max_prefix: u32,
    seed: u64,
    max_decisions: u32,
) -> Vec<Sample> {
    generate_diverse_samples_parallel(make_game, c, games, max_prefix, seed, max_decisions, 1)
}

/// As [`generate_diverse_samples`], fanned out over `threads` OS threads.
///
/// Each game derives its RNG from `(seed, game index)` rather than drawing from
/// one shared stream, so the corpus is byte-identical whatever the thread
/// count — a corpus that changed with parallelism would make every training
/// result unreproducible.
pub fn generate_diverse_samples_parallel(
    make_game: impl Fn(u64) -> Game + Sync,
    c: &mtg_core::constraint::ConstraintSet,
    games: u32,
    max_prefix: u32,
    seed: u64,
    max_decisions: u32,
    threads: usize,
) -> Vec<Sample> {
    let threads = threads.max(1);
    let make_game = &make_game;
    let mut out: Vec<Sample> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for t in 0..threads {
            handles.push(scope.spawn(move || {
                let mut local = Vec::new();
                let mut i = t as u32;
                while i < games {
                    if let Some((a, b)) =
                        generate_one_game(make_game, c, i, seed, max_prefix, max_decisions)
                    {
                        local.push(a);
                        local.push(b);
                    }
                    i += threads as u32;
                }
                local
            }));
        }
        handles
            .into_iter()
            .flat_map(|h| h.join().expect("sampler thread panicked"))
            .collect()
    });
    // Deterministic order regardless of thread interleaving.
    out.sort_by_key(|s| s.game);
    out
}

/// Run one rollout: random prefix for diversity, optional life scramble for
/// counterfactual identification, one post-action sample, deterministic greedy
/// continuation for the label. Returns the mirrored sample pair.
fn generate_one_game(
    make_game: &(impl Fn(u64) -> Game + Sync),
    c: &mtg_core::constraint::ConstraintSet,
    i: u32,
    seed: u64,
    max_prefix: u32,
    max_decisions: u32,
) -> Option<(Sample, Sample)> {
    let game_seed = seed.wrapping_add(i as u64).wrapping_mul(0x9E37_79B9);
    let mut g = make_game(game_seed);
    let mut rng = crate::harness::Rng(game_seed ^ 0xD1B5_4A32_D192_ED03 | 1);
    let prefix = rng.below(max_prefix as usize + 1) as u32;

    // Random phase: diversity only, nothing recorded.
    for _ in 0..prefix {
        if !mtg_core::rules::advance_to_decision(&mut g, c) {
            return None;
        }
        let me = g.priority;
        let (a, _) = crate::harness::choose_action(
            &mut g,
            c,
            crate::harness::Policy::Random,
            me,
            &mut rng,
            None,
        );
        mtg_core::movegen::apply_action(&mut g, &a);
        g.commit_frame();
    }
    if g.is_game_over() {
        return None;
    }

    // Half the time, scramble both life totals before sampling.
    //
    // Life and board advantage are strongly collinear on natural trajectories,
    // so a regression is free to park their shared variance entirely on the
    // board features. It did: life_diff carried +0.17 raw correlation with
    // winning yet fitted to ~zero weight, and the resulting model would not
    // block or race. Scrambled-life positions are legitimate game states whose
    // continuations are labelled like any other; they are the counterfactuals
    // ("great board, 2 life") that give life its own identifying variance.
    if rng.below(2) == 0 {
        for p in [PlayerId::P0, PlayerId::P1] {
            g.set_life(p, 1 + rng.below(20) as i32);
        }
    }

    // Sample *after* one more random action, so the transient states a policy
    // must rank (occupied stack, declared attackers, freshly tapped mana)
    // appear in the training distribution at all.
    {
        let me = g.priority;
        let (a, _) = crate::harness::choose_action(
            &mut g,
            c,
            crate::harness::Policy::Random,
            me,
            &mut rng,
            None,
        );
        mtg_core::movegen::apply_action(&mut g, &a);
        g.commit_frame();
    }
    if g.is_game_over() {
        return None;
    }
    let f_p0 = extract(&g, PlayerId::P0);
    let f_p1 = extract(&g, PlayerId::P1);

    // Deterministic greedy continuation: the label source. The action list the
    // turn machine built is handed straight to the policy — regenerating it
    // was doubling move generation across the entire training corpus.
    let mut decisions = 0u32;
    while let Some(actions) = mtg_core::rules::advance_to_decision_actions(&mut g, c) {
        decisions += 1;
        if decisions > max_decisions {
            return None;
        }
        let me = g.priority;
        let (a, _) = crate::harness::choose_action_from(
            &mut g,
            c,
            crate::harness::Policy::Greedy,
            me,
            &mut rng,
            None,
            actions,
        );
        mtg_core::movegen::apply_action(&mut g, &a);
        g.commit_frame();
    }
    if !g.is_game_over() {
        return None;
    }
    let p0_won = match g.winner() {
        Some(PlayerId::P0) => 1.0,
        Some(_) => 0.0,
        None => return None,
    };

    Some((
        Sample {
            features: f_p0,
            label: p0_won,
            game: i,
        },
        Sample {
            features: f_p1,
            label: 1.0 - p0_won,
            game: i,
        },
    ))
}

impl LinearModel {
    /// Serialise to a small named-weight text format.
    ///
    /// Named rather than positional so a model trained against one feature set
    /// cannot silently load against another — [`LinearModel::load_from_str`]
    /// refuses on any name or count mismatch.
    pub fn save_string(&self) -> String {
        let mut s = String::from("mtg-linear-model v1\n");
        s.push_str(&format!("bias {}\n", self.bias));
        for (n, w) in FEATURE_NAMES.iter().zip(&self.weights) {
            s.push_str(&format!("{n} {w}\n"));
        }
        s
    }

    pub fn load_from_str(text: &str) -> Result<LinearModel, String> {
        let mut lines = text.lines();
        if lines.next() != Some("mtg-linear-model v1") {
            return Err("not a mtg-linear-model v1 file".into());
        }
        let bias_line = lines.next().ok_or("missing bias line")?;
        let bias: f32 = bias_line
            .strip_prefix("bias ")
            .ok_or("malformed bias line")?
            .parse()
            .map_err(|e| format!("bad bias: {e}"))?;
        let mut weights = Vec::with_capacity(NUM_FEATURES);
        for (i, line) in lines.filter(|l| !l.trim().is_empty()).enumerate() {
            let (name, w) = line.split_once(' ').ok_or_else(|| format!("bad line: {line}"))?;
            let expect = FEATURE_NAMES
                .get(i)
                .ok_or_else(|| format!("too many weights at {name}"))?;
            if name != *expect {
                return Err(format!(
                    "feature mismatch at {i}: file has {name}, engine expects {expect} — \
                     the model was trained against a different feature set"
                ));
            }
            weights.push(w.parse().map_err(|e| format!("bad weight {name}: {e}"))?);
        }
        if weights.len() != NUM_FEATURES {
            return Err(format!(
                "expected {NUM_FEATURES} weights, found {}",
                weights.len()
            ));
        }
        Ok(LinearModel { weights, bias })
    }
}

/// Fraction of samples labelled as wins.
///
/// The first thing to look at after generating data. A value at 0 or 1 means
/// every game had the same result, and any model fitted on it will report
/// perfect accuracy while having learned nothing — it predicts the constant.
pub fn label_balance(samples: &[Sample]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.iter().filter(|s| s.label >= 0.5).count() as f64 / samples.len() as f64
}

/// Whether a fitted model actually beat predicting the majority class.
///
/// Reported so a degenerate corpus cannot masquerade as a perfect model — 100%
/// accuracy against a 100% baseline is a constant predictor, not a good one.
pub fn beats_baseline(m: &Metrics) -> bool {
    m.accuracy > m.baseline + 0.01
}

/// Split samples into train and test sets by **game**, not by position.
///
/// Positions from one game are highly correlated — consecutive turns differ by a
/// card or two, and every one carries the same label — so a per-position split
/// puts near-duplicates on both sides and reports an accuracy that will not
/// survive contact with a new game. Whole games go to one side or the other.
///
/// Games are assigned round-robin rather than by a contiguous cut, so both sides
/// see the full spread of game lengths and deck orientations. A contiguous cut
/// puts only the last few games in the test set, which for long games can mean a
/// test set of two or three.
pub fn split(samples: &[Sample], train_frac: f64) -> (Vec<Sample>, Vec<Sample>) {
    let period = (1.0 / (1.0 - train_frac.clamp(0.0, 0.99))).round().max(2.0) as u32;
    let mut train = Vec::new();
    let mut test = Vec::new();
    for s in samples {
        if s.game % period == 0 {
            test.push(s.clone());
        } else {
            train.push(s.clone());
        }
    }
    (train, test)
}

/// How many distinct games a sample set covers.
pub fn game_count(samples: &[Sample]) -> usize {
    let mut ids: Vec<u32> = samples.iter().map(|s| s.game).collect();
    ids.sort_unstable();
    ids.dedup();
    ids.len()
}

/// Fit by logistic regression with plain SGD.
///
/// Logistic rather than least squares because the label is a binary outcome and
/// the quantity wanted is a win probability, not a score. L2 regularisation
/// keeps weights from running away on features that happen to be nearly constant
/// in a small self-play corpus.
pub fn train_logistic(
    samples: &[Sample],
    epochs: usize,
    lr: f32,
    l2: f32,
    seed: u64,
) -> LinearModel {
    let mut m = LinearModel::default();
    if samples.is_empty() {
        return m;
    }
    let mut rng = crate::harness::Rng(seed | 1);
    let mut order: Vec<usize> = (0..samples.len()).collect();

    for _ in 0..epochs {
        // Shuffle each epoch so the model does not learn game ordering.
        for i in (1..order.len()).rev() {
            order.swap(i, rng.below(i + 1));
        }
        for &i in &order {
            let s = &samples[i];
            let p = sigmoid(m.logit(&s.features));
            let err = p - s.label;
            for (w, x) in m.weights.iter_mut().zip(&s.features) {
                *w -= lr * (err * x + l2 * *w);
            }
            m.bias -= lr * err;
        }
    }
    m
}

/// Accuracy and log loss on a held-out set.
#[derive(Debug, Clone, Copy)]
pub struct Metrics {
    pub accuracy: f64,
    pub log_loss: f64,
    pub n: usize,
    /// Accuracy of always predicting the majority class. The number to beat —
    /// a model below this has learned nothing.
    pub baseline: f64,
}

impl Metrics {
    pub fn summary(&self) -> String {
        format!(
            "n={} accuracy {:.1}% (majority-class baseline {:.1}%), log loss {:.4}",
            self.n,
            self.accuracy * 100.0,
            self.baseline * 100.0,
            self.log_loss
        )
    }
}

pub fn evaluate_model(m: &LinearModel, samples: &[Sample]) -> Metrics {
    if samples.is_empty() {
        return Metrics {
            accuracy: 0.0,
            log_loss: 0.0,
            n: 0,
            baseline: 0.0,
        };
    }
    let mut correct = 0usize;
    let mut loss = 0.0f64;
    let mut positives = 0usize;
    for s in samples {
        let p = sigmoid(m.logit(&s.features)).clamp(1e-6, 1.0 - 1e-6);
        if (p >= 0.5) == (s.label >= 0.5) {
            correct += 1;
        }
        loss -= (s.label as f64) * (p as f64).ln()
            + (1.0 - s.label as f64) * (1.0 - p as f64).ln();
        if s.label >= 0.5 {
            positives += 1;
        }
    }
    let n = samples.len();
    let majority = positives.max(n - positives) as f64 / n as f64;
    Metrics {
        accuracy: correct as f64 / n as f64,
        log_loss: loss / n as f64,
        n,
        baseline: majority,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtg_core::card::{CardData, CardDb};
    use mtg_core::effect::BehaviorRegistry;
    use mtg_core::ids::ZoneKey;
    use mtg_core::mana::Color;
    use std::sync::Arc;

    fn tiny_game() -> Game {
        let mut db = CardDb::new();
        db.add(CardData::basic_land("Forest", Color::Green));
        db.add(CardData::creature("Bear", "{1}{G}", 2, 2).verified());
        Game::new(Arc::new(db), Arc::new(BehaviorRegistry::new()))
    }

    #[test]
    fn feature_count_matches_names() {
        let g = tiny_game();
        assert_eq!(extract(&g, PlayerId::P0).len(), NUM_FEATURES);
        assert_eq!(FEATURE_NAMES.len(), NUM_FEATURES);
    }

    /// Features must be antisymmetric where the game is: swapping perspective
    /// should flip the life differential.
    #[test]
    fn perspective_flips_differential_features() {
        let mut g = tiny_game();
        g.set_life(PlayerId::P1, 10);
        let a = extract(&g, PlayerId::P0);
        let b = extract(&g, PlayerId::P1);
        let i = FEATURE_NAMES.iter().position(|n| *n == "life_diff").unwrap();
        assert!((a[i] + b[i]).abs() < 1e-6, "life_diff must be antisymmetric");
    }

    /// The trainer must actually learn a separable signal.
    #[test]
    fn training_learns_a_simple_pattern() {
        // Label depends only on feature 0 being positive.
        let mut samples = Vec::new();
        for i in 0..400 {
            let mut f = vec![0.0f32; NUM_FEATURES];
            let positive = i % 2 == 0;
            f[0] = if positive { 1.0 } else { -1.0 };
            samples.push(Sample {
                features: f,
                label: if positive { 1.0 } else { 0.0 },
                game: i as u32,
            });
        }
        let m = train_logistic(&samples, 30, 0.1, 1e-5, 7);
        let metrics = evaluate_model(&m, &samples);
        assert!(
            metrics.accuracy > 0.95,
            "should separate a trivially separable set: {}",
            metrics.summary()
        );
        assert!(m.weights[0] > 0.0, "weight sign should follow the label");
    }

    #[test]
    fn untrained_model_is_neutral() {
        let g = tiny_game();
        let m = LinearModel::default();
        assert_eq!(m.evaluate(&g, PlayerId::P0), 0);
    }

    /// Feature names must point at the values they claim. The count assertion
    /// cannot catch reordering — and reordering happened: new features were
    /// appended to the name list but inserted mid-sequence in the extractor,
    /// silently rebinding every downstream name to the wrong column.
    #[test]
    fn feature_names_match_extraction_semantics() {
        use mtg_core::card::{CardData, CardDb};
        use mtg_core::effect::BehaviorRegistry;
        use mtg_core::ids::{ZoneKey, ZoneKind};
        use mtg_core::state::ObjFlags;

        let mut db = CardDb::new();
        let bear = db.add(CardData::creature("Bear", "{1}{G}", 2, 3).verified());
        let mut g = Game::new(Arc::new(db), Arc::new(BehaviorRegistry::new()));
        let idx = |n: &str| FEATURE_NAMES.iter().position(|x| *x == n).unwrap();

        // A 2/3 on P0's stack must appear in exactly the stack features.
        let spell = g.create_object(bear, PlayerId::P0, ZoneKey::new(ZoneKind::Stack, PlayerId::P0), false);
        let f = extract(&g, PlayerId::P0);
        assert!((f[idx("stack_power_me")] - 2.0 / 8.0).abs() < 1e-6);
        assert!((f[idx("stack_toughness_me")] - 3.0 / 8.0).abs() < 1e-6);
        assert_eq!(f[idx("unblocked_power_me")], 0.0);
        // And in the opponent's view it is the opponent's pending threat.
        let f1 = extract(&g, PlayerId::P1);
        assert!((f1[idx("stack_power_opp")] - 2.0 / 8.0).abs() < 1e-6);

        // Move it to the battlefield attacking: stack empties, unblocked fills.
        g.move_to_zone(spell, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0));
        g.add_flag(spell, ObjFlags::ATTACKING);
        let f = extract(&g, PlayerId::P0);
        assert_eq!(f[idx("stack_power_me")], 0.0);
        assert!((f[idx("unblocked_power_me")] - 2.0 / 8.0).abs() < 1e-6);
        assert!((f[idx("power_me")] - 2.0 / 10.0).abs() < 1e-6);

        // Life differential lands where its name says.
        g.set_life(PlayerId::P1, 12);
        let f = extract(&g, PlayerId::P0);
        assert!((f[idx("life_diff")] - 8.0 / 20.0).abs() < 1e-6);
    }

    /// The mirror pair from one position must be perfectly antisymmetric in
    /// label, share a game id (so the splitter cannot separate them), and the
    /// corpus must contain both labels — the degeneracies that broke the first
    /// two training runs.
    #[test]
    fn diverse_sampler_produces_balanced_mirrored_pairs() {
        use mtg_core::card::{CardData, CardDb};
        use mtg_core::effect::BehaviorRegistry;
        use mtg_core::ids::{ZoneKey, ZoneKind};
        use mtg_core::mana::Color;

        let mut db = CardDb::new();
        let forest = db.add(CardData::basic_land("Forest", Color::Green));
        let bear = db.add(CardData::creature("Bear", "{1}{G}", 2, 2).verified());
        let db = Arc::new(db);
        let reg: Arc<BehaviorRegistry> = Arc::new(BehaviorRegistry::new());

        let c = mtg_core::constraint::ConstraintSet::new();
        let samples = generate_diverse_samples(
            |seed| {
                let mut g = Game::new(db.clone(), reg.clone());
                for p in [PlayerId::P0, PlayerId::P1] {
                    for i in 0..14u64 {
                        let card = if (seed + i) % 2 == 0 { forest } else { bear };
                        g.create_object(card, p, ZoneKey::new(ZoneKind::Library, p), false);
                    }
                    for _ in 0..5 {
                        mtg_core::rules::draw_card(&mut g, p);
                    }
                    g.set_life(p, 8);
                }
                g
            },
            &c,
            60,
            10,
            0x1234,
            600,
        );
        assert!(samples.len() >= 20, "sampler produced almost nothing: {}", samples.len());
        assert_eq!(samples.len() % 2, 0, "samples must come in mirror pairs");
        for pair in samples.chunks(2) {
            assert_eq!(pair[0].game, pair[1].game, "twins must share a game id");
            assert!(
                (pair[0].label + pair[1].label - 1.0).abs() < 1e-6,
                "mirror labels must sum to 1"
            );
        }
        let b = label_balance(&samples);
        // Mirroring makes the corpus exactly balanced by construction.
        assert!((b - 0.5).abs() < 1e-6, "mirrored corpus must be balanced, got {b}");
    }

    #[test]
    fn model_save_load_roundtrips_and_rejects_mismatch() {
        let mut m = LinearModel::default();
        m.bias = 0.5;
        m.weights[0] = -1.25;
        m.weights[NUM_FEATURES - 1] = 3.0;
        let text = m.save_string();
        let m2 = LinearModel::load_from_str(&text).unwrap();
        assert_eq!(m.bias, m2.bias);
        assert_eq!(m.weights, m2.weights);

        // A renamed feature must refuse to load, not silently misbind.
        let bad = text.replace("life_diff", "life_delta");
        assert!(LinearModel::load_from_str(&bad).is_err());
        // A truncated file must refuse too.
        let short: String = text.lines().take(5).collect::<Vec<_>>().join("\n");
        assert!(LinearModel::load_from_str(&short).is_err());
    }

    /// Thread count must not change the corpus: per-game RNG derivation is what
    /// makes parallel training runs reproducible at all.
    #[test]
    fn parallel_sampler_is_thread_count_invariant() {
        use mtg_core::card::{CardData, CardDb};
        use mtg_core::effect::BehaviorRegistry;
        use mtg_core::ids::{ZoneKey, ZoneKind};
        use mtg_core::mana::Color;

        let mut db = CardDb::new();
        let forest = db.add(CardData::basic_land("Forest", Color::Green));
        let bear = db.add(CardData::creature("Bear", "{1}{G}", 2, 2).verified());
        let db = Arc::new(db);
        let reg: Arc<BehaviorRegistry> = Arc::new(BehaviorRegistry::new());
        let mk = |seed: u64| {
            let mut g = Game::new(db.clone(), reg.clone());
            for p in [PlayerId::P0, PlayerId::P1] {
                for i in 0..12u64 {
                    let card = if (seed + i) % 2 == 0 { forest } else { bear };
                    g.create_object(card, p, ZoneKey::new(ZoneKind::Library, p), false);
                }
                for _ in 0..5 {
                    mtg_core::rules::draw_card(&mut g, p);
                }
                g.set_life(p, 8);
            }
            g
        };
        let c = mtg_core::constraint::ConstraintSet::new();
        let one = generate_diverse_samples_parallel(mk, &c, 40, 8, 42, 600, 1);
        let four = generate_diverse_samples_parallel(mk, &c, 40, 8, 42, 600, 4);
        assert_eq!(one.len(), four.len());
        for (a, b) in one.iter().zip(&four) {
            assert_eq!(a.game, b.game);
            assert_eq!(a.label, b.label);
            assert_eq!(a.features, b.features);
        }
    }

    /// A model score must never be mistaken for a proven result.
    #[test]
    fn model_output_never_reaches_proof_values() {
        let g = tiny_game();
        let mut m = LinearModel::default();
        m.bias = 100.0; // Saturate the sigmoid.
        let s = m.evaluate(&g, PlayerId::P0);
        assert!(s < crate::WIN, "model output must stay below a proven win");
        m.bias = -100.0;
        assert!(m.evaluate(&g, PlayerId::P0) > crate::LOSS);
    }
}
