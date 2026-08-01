//! User-supplied search constraints.
//!
//! This is the lever that turns an infeasible search into a feasible one. The
//! caller — often an LLM reasoning about the position — declares strategic
//! priors ("never block", "only cast removal in combat", "cap block assignments
//! at 64") and the engine brute-forces exhaustively *within* those bounds.
//!
//! Two properties are non-negotiable:
//!
//! 1. **Declarative and serializable**, so a model can write them as text.
//! 2. **Self-reporting.** Every suppressed branch is counted, and results carry
//!    that count. A search that quietly narrowed its own space and then reported
//!    "no lethal found" would be actively misleading; with the count, the caller
//!    knows the answer is conditional and on what.

use crate::card::TypeSet;
use crate::ids::{ObjId, Step, NUM_STEPS};
use crate::state::Game;
use std::sync::atomic::{AtomicU64, Ordering};

/// A bitmask over steps, so "only during combat" is one AND.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StepMask(pub u16);

impl StepMask {
    pub const ALL: StepMask = StepMask((1 << NUM_STEPS) - 1);
    pub const NONE: StepMask = StepMask(0);

    pub fn of(steps: &[Step]) -> Self {
        let mut m = 0;
        for s in steps {
            m |= 1 << (*s as u16);
        }
        StepMask(m)
    }
    #[inline(always)]
    pub fn has(self, s: Step) -> bool {
        self.0 & (1 << (s as u16)) != 0
    }
    pub fn main_phases() -> Self {
        StepMask::of(&[Step::PreCombatMain, Step::PostCombatMain])
    }
    pub fn combat() -> Self {
        StepMask::of(&[
            Step::BeginCombat,
            Step::DeclareAttackers,
            Step::DeclareBlockers,
            Step::FirstStrikeDamage,
            Step::CombatDamage,
            Step::EndCombat,
        ])
    }
}

/// A restriction on when a named card may be cast or played.
#[derive(Clone, Debug)]
pub struct CardRule {
    /// Matched case-insensitively against the card name.
    pub name: String,
    /// Steps in which casting is permitted.
    pub allowed_steps: StepMask,
    /// If true, the card is never cast at all.
    pub forbidden: bool,
}

/// The full constraint set applied to move generation.
#[derive(Debug)]
pub struct ConstraintSet {
    pub never_attack: bool,
    pub never_block: bool,
    /// Creatures with power at or below this never attack. Expresses the common
    /// "don't chump attack" prior without naming cards.
    pub min_attack_power: i16,
    /// Steps in which spells may be cast at all.
    pub cast_steps: StepMask,
    pub card_rules: Vec<CardRule>,

    /// Hard caps. Reaching one is recorded in `pruned`.
    pub max_attack_assignments: usize,
    pub max_block_assignments: usize,
    pub max_payments: usize,
    /// Cap on distinct damage-assignment orderings generated per attacker.
    pub max_block_orderings: usize,
    pub max_target_combos: usize,

    /// Count of branches suppressed. Atomic so parallel searches sharing one
    /// constraint set still produce a truthful total.
    pruned: AtomicU64,
}

impl Clone for ConstraintSet {
    fn clone(&self) -> Self {
        ConstraintSet {
            never_attack: self.never_attack,
            never_block: self.never_block,
            min_attack_power: self.min_attack_power,
            cast_steps: self.cast_steps,
            card_rules: self.card_rules.clone(),
            max_attack_assignments: self.max_attack_assignments,
            max_block_assignments: self.max_block_assignments,
            max_payments: self.max_payments,
            max_block_orderings: self.max_block_orderings,
            max_target_combos: self.max_target_combos,
            pruned: AtomicU64::new(self.pruned.load(Ordering::Relaxed)),
        }
    }
}

impl Default for ConstraintSet {
    /// Unconstrained except for caps that only bite in genuinely pathological
    /// positions. The defaults must never change a small search's *answer*, only
    /// bound a huge one.
    fn default() -> Self {
        ConstraintSet {
            never_attack: false,
            never_block: false,
            min_attack_power: i16::MIN,
            cast_steps: StepMask::ALL,
            card_rules: Vec::new(),
            max_attack_assignments: 4096,
            max_block_assignments: 4096,
            max_payments: 8,
            max_block_orderings: 24,
            max_target_combos: 64,
            pruned: AtomicU64::new(0),
        }
    }
}

impl ConstraintSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sorcery-speed-only play: the single most effective constraint for making
    /// a full-game solve tractable, because it collapses nearly every priority
    /// window in the turn.
    pub fn sorcery_speed_only(mut self) -> Self {
        self.cast_steps = StepMask::main_phases();
        self
    }

    pub fn no_blocking(mut self) -> Self {
        self.never_block = true;
        self
    }

    pub fn no_attacking(mut self) -> Self {
        self.never_attack = true;
        self
    }

    pub fn forbid(mut self, name: &str) -> Self {
        self.card_rules.push(CardRule {
            name: name.to_string(),
            allowed_steps: StepMask::NONE,
            forbidden: true,
        });
        self
    }

    pub fn only_during(mut self, name: &str, steps: StepMask) -> Self {
        self.card_rules.push(CardRule {
            name: name.to_string(),
            allowed_steps: steps,
            forbidden: false,
        });
        self
    }

    #[inline]
    pub fn note_pruned(&self, n: u64) {
        self.pruned.fetch_add(n, Ordering::Relaxed);
    }

    /// How many branches these constraints have suppressed. Report this
    /// alongside any search result.
    pub fn pruned_count(&self) -> u64 {
        self.pruned.load(Ordering::Relaxed)
    }

    pub fn reset_pruned(&self) {
        self.pruned.store(0, Ordering::Relaxed);
    }

    /// Whether these constraints could have changed the answer.
    pub fn is_exhaustive(&self) -> bool {
        self.pruned_count() == 0
    }

    fn rule_for(&self, g: &Game, o: ObjId) -> Option<&CardRule> {
        let name = &g.card(o).name;
        self.card_rules
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(name))
    }

    pub fn allows_cast(&self, g: &Game, o: ObjId) -> bool {
        if !self.cast_steps.has(g.step) {
            return false;
        }
        match self.rule_for(g, o) {
            Some(r) if r.forbidden => false,
            Some(r) => r.allowed_steps.has(g.step),
            None => true,
        }
    }

    pub fn allows_play_land(&self, g: &Game, o: ObjId) -> bool {
        match self.rule_for(g, o) {
            Some(r) if r.forbidden => false,
            _ => true,
        }
    }

    pub fn allows_attack(&self, g: &Game, o: ObjId) -> bool {
        if self.never_attack {
            return false;
        }
        if self.min_attack_power > i16::MIN {
            let (p, _) = crate::rules::derived_pt(g, o);
            if p < self.min_attack_power {
                return false;
            }
        }
        true
    }

    pub fn allows_block(&self, _g: &Game, _o: ObjId) -> bool {
        !self.never_block
    }

    /// Parse the text form, one rule per line. Unknown lines are errors rather
    /// than being ignored: a typo that silently disables a constraint would be
    /// worse than a hard failure.
    ///
    /// ```text
    /// never block
    /// never attack
    /// sorcery speed only
    /// min attack power 2
    /// forbid Lightning Bolt
    /// only during combat: Giant Growth
    /// cap blocks 256
    /// ```
    pub fn parse(text: &str) -> Result<ConstraintSet, String> {
        let mut c = ConstraintSet::new();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let lower = line.to_ascii_lowercase();
            let err = |m: &str| Err(format!("line {}: {} ({raw:?})", n + 1, m));

            if lower == "never block" {
                c.never_block = true;
            } else if lower == "never attack" {
                c.never_attack = true;
            } else if lower == "sorcery speed only" {
                c.cast_steps = StepMask::main_phases();
            } else if let Some(rest) = lower.strip_prefix("min attack power ") {
                match rest.trim().parse::<i16>() {
                    Ok(v) => c.min_attack_power = v,
                    Err(_) => return err("expected an integer"),
                }
            } else if let Some(rest) = lower.strip_prefix("cap blocks ") {
                match rest.trim().parse::<usize>() {
                    Ok(v) => c.max_block_assignments = v,
                    Err(_) => return err("expected an integer"),
                }
            } else if let Some(rest) = lower.strip_prefix("cap attacks ") {
                match rest.trim().parse::<usize>() {
                    Ok(v) => c.max_attack_assignments = v,
                    Err(_) => return err("expected an integer"),
                }
            } else if let Some(rest) = line.strip_prefix("forbid ") {
                c.card_rules.push(CardRule {
                    name: rest.trim().to_string(),
                    allowed_steps: StepMask::NONE,
                    forbidden: true,
                });
            } else if let Some(rest) = line.strip_prefix("only during combat: ") {
                c.card_rules.push(CardRule {
                    name: rest.trim().to_string(),
                    allowed_steps: StepMask::combat(),
                    forbidden: false,
                });
            } else if let Some(rest) = line.strip_prefix("only during main: ") {
                c.card_rules.push(CardRule {
                    name: rest.trim().to_string(),
                    allowed_steps: StepMask::main_phases(),
                    forbidden: false,
                });
            } else {
                return err("unrecognized constraint");
            }
        }
        Ok(c)
    }
}

/// Convenience: creatures whose only role is mana are never worth attacking
/// with, a prior common enough to be built in.
pub fn is_mana_creature(g: &Game, o: ObjId) -> bool {
    let c = g.card(o);
    c.types.has(TypeSet::CREATURE) && c.is_mana_source()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_documented_dsl() {
        let c = ConstraintSet::parse(
            "never block\nsorcery speed only\nmin attack power 2\nforbid Lightning Bolt\ncap blocks 128\n# comment\n",
        )
        .unwrap();
        assert!(c.never_block);
        assert_eq!(c.cast_steps, StepMask::main_phases());
        assert_eq!(c.min_attack_power, 2);
        assert_eq!(c.max_block_assignments, 128);
        assert_eq!(c.card_rules.len(), 1);
    }

    #[test]
    fn typos_are_errors_not_silent_no_ops() {
        assert!(ConstraintSet::parse("nevr block").is_err());
        assert!(ConstraintSet::parse("min attack power x").is_err());
    }

    #[test]
    fn pruning_is_tracked() {
        let c = ConstraintSet::new();
        assert!(c.is_exhaustive());
        c.note_pruned(3);
        assert_eq!(c.pruned_count(), 3);
        assert!(!c.is_exhaustive());
    }
}
