//! Mana costs, pools, and the payment solver.
//!
//! Design note: **mana payment is not a search dimension.** Which lands you tap
//! for `{1}{U}{B}` is almost always strategically irrelevant, but enumerating it
//! naively multiplies the branching factor by hundreds. The solver here answers
//! "can I pay?" and returns only payments that are *Pareto-optimal with respect
//! to what the remaining untapped sources could still produce*. If payment A
//! leaves you able to make a superset of what payment B leaves, B is dominated
//! and never reaches the move generator.

use crate::ids::ObjId;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
#[repr(u8)]
pub enum Color {
    White = 0,
    Blue = 1,
    Black = 2,
    Red = 3,
    Green = 4,
}

pub const NUM_COLORS: usize = 5;
pub const COLORS: [Color; NUM_COLORS] = [
    Color::White,
    Color::Blue,
    Color::Black,
    Color::Red,
    Color::Green,
];

impl Color {
    #[inline(always)]
    pub const fn bit(self) -> u8 {
        1u8 << (self as u8)
    }
    pub const fn symbol(self) -> char {
        match self {
            Color::White => 'W',
            Color::Blue => 'U',
            Color::Black => 'B',
            Color::Red => 'R',
            Color::Green => 'G',
        }
    }
}

/// A set of colors as a 5-bit mask. Used for both card color and "what can this
/// source produce", which lets the payment solver work in pure bit operations.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct ColorSet(pub u8);

impl ColorSet {
    pub const EMPTY: ColorSet = ColorSet(0);
    pub const ALL: ColorSet = ColorSet(0b11111);

    #[inline(always)]
    pub const fn of(c: Color) -> Self {
        ColorSet(c.bit())
    }
    #[inline(always)]
    pub const fn has(self, c: Color) -> bool {
        self.0 & c.bit() != 0
    }
    #[inline(always)]
    pub const fn union(self, o: ColorSet) -> Self {
        ColorSet(self.0 | o.0)
    }
    #[inline(always)]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
    #[inline(always)]
    pub fn count(self) -> u32 {
        self.0.count_ones()
    }
    /// Superset test — the core of dominance pruning in the payment solver.
    #[inline(always)]
    pub const fn contains_all(self, o: ColorSet) -> bool {
        self.0 & o.0 == o.0
    }
}

/// A mana cost. Colorless (`{C}`) is tracked separately from generic (`{2}`)
/// because generic can be paid with anything and colorless specifically cannot
/// be paid with colored mana.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct ManaCost {
    pub colored: [u8; NUM_COLORS],
    pub generic: u8,
    pub colorless: u8,
}

impl ManaCost {
    pub const FREE: ManaCost = ManaCost {
        colored: [0; NUM_COLORS],
        generic: 0,
        colorless: 0,
    };

    pub fn generic(n: u8) -> Self {
        ManaCost {
            generic: n,
            ..Default::default()
        }
    }

    pub fn with(mut self, c: Color, n: u8) -> Self {
        self.colored[c as usize] += n;
        self
    }

    /// Mana value (CR 202.3). Colorless and generic both count 1 each.
    pub fn mana_value(&self) -> u8 {
        self.generic + self.colorless + self.colored.iter().sum::<u8>()
    }

    pub fn total_colored(&self) -> u8 {
        self.colored.iter().sum()
    }

    pub fn is_free(&self) -> bool {
        self.mana_value() == 0
    }

    /// Parse a cost string like "{2}{W}{U}" or the shorthand "2WU".
    pub fn parse(s: &str) -> Option<ManaCost> {
        let mut c = ManaCost::default();
        let cleaned: String = s.chars().filter(|ch| *ch != '{' && *ch != '}').collect();
        let mut digits = String::new();
        for ch in cleaned.chars() {
            if ch.is_ascii_digit() {
                digits.push(ch);
                continue;
            }
            if !digits.is_empty() {
                c.generic += digits.parse::<u8>().ok()?;
                digits.clear();
            }
            match ch.to_ascii_uppercase() {
                'W' => c.colored[Color::White as usize] += 1,
                'U' => c.colored[Color::Blue as usize] += 1,
                'B' => c.colored[Color::Black as usize] += 1,
                'R' => c.colored[Color::Red as usize] += 1,
                'G' => c.colored[Color::Green as usize] += 1,
                'C' => c.colorless += 1,
                'X' => {} // X is bound at cast time, not part of the printed cost.
                ' ' | '/' => {}
                _ => return None,
            }
        }
        if !digits.is_empty() {
            c.generic += digits.parse::<u8>().ok()?;
        }
        Some(c)
    }
}

impl core::fmt::Display for ManaCost {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        if self.generic > 0 {
            write!(f, "{{{}}}", self.generic)?;
        }
        for _ in 0..self.colorless {
            write!(f, "{{C}}")?;
        }
        for c in COLORS {
            for _ in 0..self.colored[c as usize] {
                write!(f, "{{{}}}", c.symbol())?;
            }
        }
        if self.mana_value() == 0 {
            write!(f, "{{0}}")?;
        }
        Ok(())
    }
}

/// Floating mana. Same shape as a cost minus the generic slot, since produced
/// mana is always a concrete color or colorless.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct ManaPool {
    pub colored: [u8; NUM_COLORS],
    pub colorless: u8,
}

impl ManaPool {
    pub fn total(&self) -> u8 {
        self.colorless + self.colored.iter().sum::<u8>()
    }
    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }
    pub fn add(&mut self, c: Color, n: u8) {
        self.colored[c as usize] += n;
    }
    pub fn add_colorless(&mut self, n: u8) {
        self.colorless += n;
    }

    /// Spend from the pool, colored requirements first, then colorless, then
    /// generic from whatever is left. Returns false and leaves the pool
    /// untouched if the cost cannot be met.
    pub fn try_spend(&mut self, cost: &ManaCost) -> bool {
        let saved = *self;
        for c in COLORS {
            let need = cost.colored[c as usize];
            if self.colored[c as usize] < need {
                *self = saved;
                return false;
            }
            self.colored[c as usize] -= need;
        }
        if self.colorless < cost.colorless {
            *self = saved;
            return false;
        }
        self.colorless -= cost.colorless;

        // Generic: spend colorless first, then colors we have most of, so we keep
        // scarce colors available. This is a heuristic on an already-committed
        // pool, not a search decision.
        let mut generic = cost.generic;
        let take = generic.min(self.colorless);
        self.colorless -= take;
        generic -= take;
        while generic > 0 {
            let Some(best) = COLORS
                .iter()
                .copied()
                .filter(|c| self.colored[*c as usize] > 0)
                .max_by_key(|c| self.colored[*c as usize])
            else {
                *self = saved;
                return false;
            };
            let take = generic.min(self.colored[best as usize]);
            self.colored[best as usize] -= take;
            generic -= take;
        }
        true
    }
}

/// One way a permanent can produce mana. A source with several modes (a dual
/// land, a filter) contributes several `ManaOption`s under the same `source`.
#[derive(Clone, Copy, Debug)]
pub struct ManaOption {
    pub source: ObjId,
    /// Colors this mode can make. A mode making one fixed color has a single bit.
    pub produces: ColorSet,
    /// Amount produced; `2` for a Sol Ring style source.
    pub amount: u8,
    /// True if the mode makes colorless mana rather than colored.
    pub colorless: bool,
}

/// A concrete decision to tap a set of sources for specific colors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Payment {
    /// `(source, color_or_none)` pairs. `None` means the source was tapped for
    /// colorless.
    pub taps: Vec<(ObjId, Option<Color>)>,
}

impl Payment {
    pub fn sources(&self) -> impl Iterator<Item = ObjId> + '_ {
        self.taps.iter().map(|(o, _)| *o)
    }
}

/// Solves "which sources do I tap to pay this cost".
///
/// Two entry points, both important:
/// - [`ManaSolver::can_pay`] — a fast yes/no used constantly by move generation
///   to filter uncastable spells. This runs on every candidate spell at every
///   node, so it must not allocate.
/// - [`ManaSolver::payments`] — the *pruned* set of meaningful payments, used
///   only when a payment must actually be committed.
pub struct ManaSolver;

impl ManaSolver {
    /// Fast feasibility check. Greedy on scarcity: requirements that the fewest
    /// sources can satisfy are assigned first, which makes the greedy choice
    /// optimal for the overwhelmingly common case of basic lands and duals, and
    /// falls back to backtracking when sources are genuinely ambiguous.
    pub fn can_pay(options: &[ManaOption], cost: &ManaCost, available_pool: &ManaPool) -> bool {
        // Fold any floating mana in as zero-cost pseudo-sources.
        let mut reqs: Vec<ColorSet> = Vec::new();
        for c in COLORS {
            let have = available_pool.colored[c as usize];
            let need = cost.colored[c as usize];
            let unmet = need.saturating_sub(have);
            for _ in 0..unmet {
                reqs.push(ColorSet::of(c));
            }
        }

        // Colorless requirements can only be met by colorless-producing sources.
        let colorless_need = cost
            .colorless
            .saturating_sub(available_pool.colorless) as usize;

        // Generic can be met by anything at all.
        let spent_on_colored: u8 = COLORS
            .iter()
            .map(|c| cost.colored[*c as usize].min(available_pool.colored[*c as usize]))
            .sum();
        let pool_left = available_pool
            .total()
            .saturating_sub(spent_on_colored)
            .saturating_sub(cost.colorless.min(available_pool.colorless));
        let generic_need = cost.generic.saturating_sub(pool_left) as usize;

        Self::assign(options, &reqs, colorless_need, generic_need)
    }

    /// Bipartite feasibility: can we assign distinct sources to every colored
    /// requirement, then cover colorless and generic from the remainder?
    ///
    /// Sources are small in number (lands in play), so exact backtracking with
    /// most-constrained-first ordering is both correct and fast. We never
    /// approximate here — a wrong "can't pay" would silently prune real lines.
    fn assign(
        options: &[ManaOption],
        reqs: &[ColorSet],
        colorless_need: usize,
        generic_need: usize,
    ) -> bool {
        // Group options by source: a source can only be tapped once, but may
        // appear as several modes.
        let mut sources: Vec<(ObjId, ColorSet, bool, u8)> = Vec::new();
        for o in options {
            if let Some(s) = sources.iter_mut().find(|s| s.0 == o.source) {
                s.1 = s.1.union(o.produces);
                s.2 |= o.colorless;
                s.3 = s.3.max(o.amount);
            } else {
                sources.push((o.source, o.produces, o.colorless, o.amount));
            }
        }

        let total_mana: u8 = sources.iter().map(|s| s.3).sum();
        if (total_mana as usize) < reqs.len() + colorless_need + generic_need {
            return false;
        }

        let mut used = vec![false; sources.len()];

        // Order requirements by how few sources can satisfy them. Rare colors
        // get committed first, which is what makes the search shallow.
        let mut order: Vec<usize> = (0..reqs.len()).collect();
        order.sort_by_key(|&i| {
            sources
                .iter()
                .filter(|s| s.1.contains_all(reqs[i]))
                .count()
        });

        fn backtrack(
            k: usize,
            order: &[usize],
            reqs: &[ColorSet],
            sources: &[(ObjId, ColorSet, bool, u8)],
            used: &mut [bool],
            colorless_need: usize,
            generic_need: usize,
        ) -> bool {
            if k == order.len() {
                // Colored requirements all met. Now check the remainder covers
                // colorless (needs colorless-capable sources) and generic (any).
                let mut free_colorless = 0usize;
                let mut free_any = 0usize;
                for (i, s) in sources.iter().enumerate() {
                    if used[i] {
                        continue;
                    }
                    free_any += s.3 as usize;
                    if s.2 {
                        free_colorless += s.3 as usize;
                    }
                }
                return free_colorless >= colorless_need
                    && free_any >= colorless_need + generic_need;
            }
            let req = reqs[order[k]];
            for i in 0..sources.len() {
                if used[i] || !sources[i].1.contains_all(req) {
                    continue;
                }
                used[i] = true;
                if backtrack(k + 1, order, reqs, sources, used, colorless_need, generic_need) {
                    used[i] = false;
                    return true;
                }
                used[i] = false;
            }
            false
        }

        backtrack(
            0,
            &order,
            reqs,
            &sources,
            &mut used,
            colorless_need,
            generic_need,
        )
    }

    /// Enumerate only *meaningful* payments.
    ///
    /// Dominance rule: a payment is kept only if no other payment leaves a
    /// strictly better residual capability — where "residual capability" is the
    /// multiset of colors the still-untapped sources can produce. Two payments
    /// that leave the same residual are the same decision as far as any future
    /// line is concerned, so only one survives.
    ///
    /// In practice this collapses "which of my six lands do I tap" from dozens
    /// of options to one or two.
    pub fn payments(options: &[ManaOption], cost: &ManaCost, limit: usize) -> Vec<Payment> {
        let mut sources: Vec<(ObjId, ColorSet, bool)> = Vec::new();
        for o in options {
            if let Some(s) = sources.iter_mut().find(|s| s.0 == o.source) {
                s.1 = s.1.union(o.produces);
                s.2 |= o.colorless;
            } else {
                sources.push((o.source, o.produces, o.colorless));
            }
        }

        let mut reqs: Vec<Option<Color>> = Vec::new();
        for c in COLORS {
            for _ in 0..cost.colored[c as usize] {
                reqs.push(Some(c));
            }
        }
        for _ in 0..cost.colorless {
            reqs.push(None);
        }
        let generic = cost.generic as usize;

        let mut out: Vec<(Payment, ResidualKey)> = Vec::new();
        let mut used = vec![false; sources.len()];
        let mut cur = Payment::default();

        Self::enumerate(
            0,
            &reqs,
            generic,
            &sources,
            &mut used,
            &mut cur,
            &mut out,
            limit,
        );

        out.into_iter().map(|(p, _)| p).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn enumerate(
        k: usize,
        reqs: &[Option<Color>],
        generic: usize,
        sources: &[(ObjId, ColorSet, bool)],
        used: &mut [bool],
        cur: &mut Payment,
        out: &mut Vec<(Payment, ResidualKey)>,
        limit: usize,
    ) {
        if out.len() >= limit {
            return;
        }
        if k == reqs.len() + generic {
            let key = residual_key(sources, used);
            // Dominance: drop this payment if an existing one leaves a residual
            // capability that is a superset. Also drop existing ones this
            // dominates, so the surviving set is a genuine Pareto frontier.
            if out.iter().any(|(_, k2)| k2.dominates(&key)) {
                return;
            }
            out.retain(|(_, k2)| !key.dominates(k2));
            out.push((cur.clone(), key));
            return;
        }

        let want: Option<Color> = if k < reqs.len() { reqs[k] } else { None };
        let is_generic = k >= reqs.len();

        let mut tried: Vec<(ColorSet, bool)> = Vec::new();
        for i in 0..sources.len() {
            if used[i] {
                continue;
            }
            let (id, produces, can_colorless) = sources[i];

            // Symmetry reduction: two untapped sources with identical production
            // profiles are interchangeable, so only branch on the first one.
            let profile = (produces, can_colorless);
            if tried.contains(&profile) {
                continue;
            }
            tried.push(profile);

            let choices: Vec<Option<Color>> = if is_generic {
                // For generic, tapping for any color it can make is equivalent
                // from the cost's perspective; pick a canonical one.
                if can_colorless {
                    vec![None]
                } else {
                    COLORS
                        .iter()
                        .copied()
                        .find(|c| produces.has(*c))
                        .map(|c| vec![Some(c)])
                        .unwrap_or_default()
                }
            } else if let Some(c) = want {
                if produces.has(c) {
                    vec![Some(c)]
                } else {
                    vec![]
                }
            } else if can_colorless {
                vec![None]
            } else {
                vec![]
            };

            for ch in choices {
                used[i] = true;
                cur.taps.push((id, ch));
                Self::enumerate(k + 1, reqs, generic, sources, used, cur, out, limit);
                cur.taps.pop();
                used[i] = false;
            }
        }
    }
}

/// The capability left over after a payment: how many untapped sources can make
/// each color, plus a total. This is the equivalence key for payment dominance.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ResidualKey {
    per_color: [u8; NUM_COLORS],
    colorless: u8,
    total: u8,
}

impl ResidualKey {
    /// `self` dominates `other` if it leaves at least as much of everything.
    fn dominates(&self, other: &ResidualKey) -> bool {
        self.total >= other.total
            && self.colorless >= other.colorless
            && COLORS
                .iter()
                .all(|c| self.per_color[*c as usize] >= other.per_color[*c as usize])
            && self != other
    }
}

fn residual_key(sources: &[(ObjId, ColorSet, bool)], used: &[bool]) -> ResidualKey {
    let mut k = ResidualKey {
        per_color: [0; NUM_COLORS],
        colorless: 0,
        total: 0,
    };
    for (i, s) in sources.iter().enumerate() {
        if used[i] {
            continue;
        }
        k.total += 1;
        if s.2 {
            k.colorless += 1;
        }
        for c in COLORS {
            if s.1.has(c) {
                k.per_color[c as usize] += 1;
            }
        }
    }
    k
}

#[cfg(test)]
mod tests {
    use super::*;

    fn basic(id: u16, c: Color) -> ManaOption {
        ManaOption {
            source: ObjId(id),
            produces: ColorSet::of(c),
            amount: 1,
            colorless: false,
        }
    }

    #[test]
    fn parses_costs() {
        let c = ManaCost::parse("{2}{W}{U}").unwrap();
        assert_eq!(c.generic, 2);
        assert_eq!(c.mana_value(), 4);
        assert_eq!(c.to_string(), "{2}{W}{U}");
    }

    #[test]
    fn feasibility_respects_colors() {
        let srcs = vec![basic(0, Color::White), basic(1, Color::White)];
        let pool = ManaPool::default();
        assert!(ManaSolver::can_pay(&srcs, &ManaCost::parse("{1}{W}").unwrap(), &pool));
        // Two Plains cannot pay {W}{U}.
        assert!(!ManaSolver::can_pay(&srcs, &ManaCost::parse("{W}{U}").unwrap(), &pool));
    }

    #[test]
    fn duals_resolve_via_backtracking() {
        // Both sources make W or U; cost needs one of each. Greedy assignment
        // in the wrong order would fail here, backtracking must recover.
        let dual = |id| ManaOption {
            source: ObjId(id),
            produces: ColorSet::of(Color::White).union(ColorSet::of(Color::Blue)),
            amount: 1,
            colorless: false,
        };
        let srcs = vec![dual(0), dual(1)];
        assert!(ManaSolver::can_pay(
            &srcs,
            &ManaCost::parse("{W}{U}").unwrap(),
            &ManaPool::default()
        ));
    }

    #[test]
    fn dominance_collapses_equivalent_payments() {
        // Five identical Plains paying {W}: all payments leave an identical
        // residual, so exactly one survives.
        let srcs: Vec<_> = (0..5).map(|i| basic(i, Color::White)).collect();
        let ps = ManaSolver::payments(&srcs, &ManaCost::parse("{W}").unwrap(), 64);
        assert_eq!(ps.len(), 1, "identical sources must collapse to one payment");
    }

    #[test]
    fn dominance_keeps_genuinely_different_payments() {
        // A Plains and an Island paying {1}. Tapping the Plains leaves blue
        // available; tapping the Island leaves white. Neither residual dominates
        // the other, so both must survive as genuinely different decisions.
        let srcs = vec![basic(0, Color::White), basic(1, Color::Blue)];
        let ps = ManaSolver::payments(&srcs, &ManaCost::generic(1), 64);
        assert_eq!(ps.len(), 2, "distinct residuals must not be collapsed: {ps:?}");
    }

    #[test]
    fn dominance_drops_strictly_worse_payments() {
        // Plains, Island, and a W/U dual paying {W}. Tapping the Plains leaves
        // {U, WU}, which can produce everything tapping the dual would leave
        // ({W, U}) and more. The dual payment is strictly worse and must be
        // pruned — this is the case that collapses real branching factor.
        let srcs = vec![
            basic(0, Color::White),
            basic(1, Color::Blue),
            ManaOption {
                source: ObjId(2),
                produces: ColorSet::of(Color::White).union(ColorSet::of(Color::Blue)),
                amount: 1,
                colorless: false,
            },
        ];
        let ps = ManaSolver::payments(&srcs, &ManaCost::parse("{W}").unwrap(), 64);
        assert_eq!(ps.len(), 1, "dominated payment survived: {ps:?}");
        assert_eq!(ps[0].taps[0].0, ObjId(0), "should keep the Plains payment");
    }

    #[test]
    fn pool_spending_prefers_keeping_scarce_colors() {
        let mut p = ManaPool::default();
        p.add(Color::White, 1);
        p.add(Color::Green, 3);
        // Paying {2} should eat green (abundant), keeping the lone white.
        assert!(p.try_spend(&ManaCost::generic(2)));
        assert_eq!(p.colored[Color::White as usize], 1);
        assert_eq!(p.colored[Color::Green as usize], 1);
    }
}
