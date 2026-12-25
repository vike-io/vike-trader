//! **The writers' one door to a state the idle bar reads** (spec D, 2026-12-12). `ExecutionClientPaper::busy` is one
//! byte the book reads on every own bar instead of its seven idle tests (`ExecutionClientPaper::keep_idle_bar`). Its
//! law runs one way only: `busy == 0` means no quote since the last own bar, `pending`, `post_only_at_release`,
//! `combos`, `leg_marks` and `expiry` empty, and `terms` `None`. It may say "busy" of an idle book, never "idle" of a
//! busy one.
//!
//! Each of those six states is a [`Watched`], and [`Watched::edit`] is the only `&mut` to it: it sets
//! [`BUSY_STALE`] BEFORE it lends the state out, so no change can land unseen, and while the lent state lives the borrow
//! checker lets nothing else take `&mut self` (no settle in between). Reads go through `Deref`. Only
//! `ExecutionClientPaper::settle_idle` writes `busy = 0`, and only after it read every state. The quote since the last
//! own bar is the word's other bit ([`BUSY_QUOTED`]), the fact itself, not a copy.
//!
//! Not vike-core's `Rare`: that keeps an exact bit per container after a change; this keeps one pessimistic bit set
//! before it, so a door computes nothing and a removal needs no reasoning.
//!
//! The same door marks [`BUSY_REACH`], so the quote reach (`client/reach.rs`) is read again after every change of
//! the book. It is set only with `BUSY_STALE` and dropped with it by `settle_idle`, so `busy == 0` means what it meant.

use std::ops::Deref;

/// `ExecutionClientPaper::busy`'s bit: a quote judged the book since its last own bar (decision 0285's amendment of
/// 2026-11-16; `ExecutionClientPaper::quoted`).
pub(super) const BUSY_QUOTED: u8 = 1;

/// `ExecutionClientPaper::busy`'s bit: a watched state may hold something. Set by every [`Watched::edit`] and at
/// construction, cleared only by `ExecutionClientPaper::settle_idle` once it found every state empty.
pub(super) const BUSY_STALE: u8 = 2;

/// `ExecutionClientPaper::busy`'s bit: a watched state may have changed since the quote reach was read
/// (`ExecutionClientPaper::reach`). Set by every [`Watched::edit`], with [`BUSY_STALE`]; cleared by the reach's read
/// (`client/reach.rs`'s `read_reach`) and by `settle_idle` (a settled book rests nothing, so no quote asks the reach
/// before an edit marks it again).
pub(super) const BUSY_REACH: u8 = 4;

/// A state the idle bar reads, changed only through [`Self::edit`]: no `DerefMut`, no `Default`, no `Clone`, and
/// [`Self::empty`] the one constructor (called only in `ExecutionClientPaper::new`).
#[repr(transparent)]
pub(super) struct Watched<T>(T);

impl<T: Default> Watched<T> {
    /// An empty state (`T::default()`: an empty list, `None`).
    pub(super) fn empty() -> Self {
        Watched(T::default())
    }
}

impl<T> Watched<T> {
    /// The state to change, the book's `busy` marked [`BUSY_STALE`] and [`BUSY_REACH`] first.
    #[inline]
    pub(super) fn edit(&mut self, busy: &mut u8) -> &mut T {
        *busy |= BUSY_STALE | BUSY_REACH;
        &mut self.0
    }
}

impl<T> Deref for Watched<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}
