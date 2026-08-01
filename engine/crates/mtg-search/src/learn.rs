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

/// Generate labelled training positions by self-play.
///
/// Every sampled position is labelled with the game's eventual result, from
/// P0's perspective. That is the standard target for a value function: not "is
/// this position pretty" but "does the player to move go on to win".
///
/// Draws and unfinished games are discarded rather than labelled 0.5. A model
/// fitted on invented intermediate labels learns the invention.
pub fn generate_samples(
    mut make_game: impl FnMut(u64) -> Game,
    c: &mtg_core::constraint::ConstraintSet,
    policy: crate::harness::Policy,
    games: u32,
    seed: u64,
    max_decisions: u32,
) -> Vec<Sample> {
    let mut out = Vec::new();
    let mut rng = crate::harness::Rng(seed | 1);
    let mut wins = 0usize;
    let mut losses = 0usize;

    for i in 0..games {
        let mut g = make_game(seed.wrapping_add(i as u64).wrapping_mul(0x9E37_79B9));
        let mut positions: Vec<Vec<f32>> = Vec::new();
        let mut decisions = 0u32;

        while mtg_core::rules::advance_to_decision(&mut g, c) {
            decisions += 1;
            if decisions > max_decisions {
                break;
            }
            positions.push(extract(&g, PlayerId::P0));
            let me = g.priority;
            let action = crate::harness::choose_action(&mut g, c, policy, me, &mut rng);
            mtg_core::movegen::apply_action(&mut g, &action);
            g.commit_frame();
        }
        if !g.is_game_over() {
            continue; // Unfinished: no label to give it.
        }
        let label = match g.winner() {
            Some(PlayerId::P0) => {
                wins += 1;
                1.0
            }
            Some(_) => {
                losses += 1;
                0.0
            }
            None => continue, // Draw: skip rather than invent a target.
        };
        for features in positions {
            out.push(Sample {
                features,
                label,
                game: i,
            });
        }
    }
    debug_assert!(
        wins == 0 || losses == 0 || out.len() > 10,
        "sample generation produced too little data to be useful"
    );
    let _ = (wins, losses);
    out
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
/// Reported so a degenerate corpus cannot masquerade as a perfect model. This
/// is exactly the trap a bare accuracy number sets: 100% accuracy against a
/// 100% baseline is a constant predictor, not a good one.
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
