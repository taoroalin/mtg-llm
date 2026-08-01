//! `mtg-core` — game state, rules engine, and move generation.
//!
//! The engine is built for one workload above all others: **classic adversarial
//! search**. Alpha-beta with a transposition table, millions of make/unmake
//! cycles per second, and a state small enough to hash on every node. Every
//! data structure decision below follows from that.
//!
//! The four choices that matter most:
//!
//! - **Undo journal instead of state cloning.** Copying kilobytes per node
//!   destroys both throughput and cache locality; a typical action journals a
//!   few dozen 8-byte entries instead. See [`state::Trail`].
//! - **Permutation-invariant hashing of unordered zones.** The reachable *state
//!   graph* in Magic is vastly smaller than the game tree, because move orders
//!   converge. Capturing that requires two battlefield permutations to hash
//!   identically. See [`state::Objects::signature`].
//! - **Per-match card interning plus specialization.** A game sees a few hundred
//!   distinct cards, not a whole corpus. Knowing the closed world lets the rules
//!   engine skip machinery the card pool provably cannot trigger. See
//!   [`card::MatchProfile`].
//! - **Actions over equivalence classes, not objects.** Move generation emits
//!   one action per class of interchangeable objects, which is the only thing
//!   that keeps blocking and targeting from exploding. See [`movegen`].

#[macro_export]
macro_rules! bitflags_lite {
    ($(#[$m:meta])* pub struct $name:ident : $ty:ty { $($(#[$cm:meta])* const $c:ident = $v:expr;)* }) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
        #[repr(transparent)]
        pub struct $name(pub $ty);
        impl $name {
            pub const EMPTY: $name = $name(0);
            $($(#[$cm])* pub const $c: $name = $name($v);)*
            #[inline(always)]
            pub const fn has(self, o: $name) -> bool { self.0 & o.0 != 0 }
            #[inline(always)]
            pub const fn with(self, o: $name) -> $name { $name(self.0 | o.0) }
            #[inline(always)]
            pub const fn without(self, o: $name) -> $name { $name(self.0 & !o.0) }
            #[inline(always)]
            pub const fn is_empty(self) -> bool { self.0 == 0 }
        }
    };
}

pub mod ids;
pub mod mana;
pub mod card;
pub mod state;
pub mod effect;
pub mod rules;
pub mod movegen;
pub mod constraint;
pub mod render;

pub use ids::{ObjId, PlayerId, Step, ZoneKey, ZoneKind};
pub use state::Game;
