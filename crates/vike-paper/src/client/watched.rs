//! **The writers' one door to a state the idle bar reads** (spec D, 2026-12-12). `ExecutionClientPaper::busy` is one
//! byte the book reads on every own bar instead of its seven idle tests (`ExecutionClientPaper::keep_idle_bar`). Its
//! law runs one way only: `busy == 0` means no quote since the last own bar, `pending`, `post_only_at_release`,
//! `combos`, `leg_marks` and `expiry` empty, and no term the bars work by in `terms` ([`BUSY_TERMS`]). It may say
//! "busy" of an idle book, never "idle" of a busy one.
//!
//! Each of those six states is a [`Watched`], and [`Watched::edit`] is the only `&mut` to it: it sets
//! [`BUSY_STALE`] BEFORE it lends the state out, so no change can land unseen, and while the lent state lives the borrow
//! checker lets nothing else take `&mut self` (no settle in between). Reads go through `Deref`. Only
//! `ExecutionClientPaper::settle_idle` writes `busy = 0`, and only after it read every state. The quote since the last
//! own bar is the word's other bit ([`BUSY_QUOTED`]), the fact itself, not a copy, and so is a term the bars work by
//! ([`BUSY_TERMS`]): `terms` may hold the facts of the book's money alone, which no bar reads.
//!
//! Not vike-core's `Rare`: that keeps an exact bit per container after a change; this keeps one pessimistic bit set
//! before it, so a door computes nothing and a removal needs no reasoning.
//!
//! The same door marks [`BUSY_REACH`], so the quote reach (`client/reach.rs`) is read again after every change of
//! the book. It is set only with `BUSY_STALE` and dropped with it by `settle_idle`, so `busy == 0` means what it meant.
//!
//! The door of the four states only a rare order kind fills (`expiry`, `combos`, `leg_marks`, `post_only_at_release`,
//! each a `Watched<_, true>`) marks [`BUSY_KIND_LISTS`] too, by the same law: clear means all four are empty, so the
//! bar of a book that never held such an order asks the bit where it asked each list
//! (`ExecutionClientPaper::on_bar_eager`, `ExecutionClientPaper::lists_idle`). It may say "may hold" of four empty
//! lists (the last entry left, and no bar has ended since: the bar that finds all four empty drops the bit,
//! `ExecutionClientPaper::on_bar_with_kind_lists`), never "empty" of one that holds something.
//! An edit that ADDS NOTHING to one of them (a cancel's, a sweep's, a pass that forgets) goes by
//! [`Watched::edit_held`], which lends the list only while it holds something: the bit is raised over an empty list
//! by an inserter alone, so a cancel on a book of plain orders leaves the plain bar body in place.
//!
//! [`BUSY_KIND_RESTING`] is the same word about the orders in `pending`: clear means every resting order is a market
//! or a limit with no adjustment, so the bar's pass over such a book compiles none of the tests only another kind
//! answers (`ExecutionClientPaper::judge_order`'s `KIND_ORDERS`). The two doors that rest an order of a kind set it
//! (`ExecutionClientPaper::submit_as`, `ExecutionClientPaper::rest_journaled`); the bar that leaves `pending` empty
//! drops it. While it alone is set, the bar's body is the list-free one with the pass's kind tests, in line
//! (`ExecutionClientPaper::on_bar_eager`), never the cold body of the four lists. It may say "rests" of a book that rests none, never "none" of a book one rests on.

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

/// `ExecutionClientPaper::busy`'s bit: a rare-kind list (`expiry`, `combos`, `leg_marks`, `post_only_at_release`) may
/// hold something. Set by every [`Watched::edit`] of one of the four, with [`BUSY_STALE`], and by
/// [`Watched::edit_held`] of one that holds something (where it stands already); clear at construction (all four
/// are empty), cleared by the bar that finds all four empty (`ExecutionClientPaper::on_bar_with_kind_lists`) and by
/// `ExecutionClientPaper::settle_idle` once it found every state empty.
pub(super) const BUSY_KIND_LISTS: u8 = 8;

/// `ExecutionClientPaper::busy`'s bit: an order of a kind may rest in `pending`, anything but a market or a limit (a
/// trigger or trailing kind, a to-limit or auction kind, an order at a close). Set where such an order rests
/// (`ExecutionClientPaper::submit_as`, `ExecutionClientPaper::rest_journaled`); clear at construction (nothing rests),
/// cleared by the bar that leaves `pending` empty (`ExecutionClientPaper::on_bar_eager`, and
/// `ExecutionClientPaper::on_bar_with_kind_lists` for a book whose lists hold something too) and by
/// `ExecutionClientPaper::settle_idle`. While it is clear the bar's pass asks no resting order the kind tests
/// (`ExecutionClientPaper::judge_order`).
pub(super) const BUSY_KIND_RESTING: u8 = 16;

/// `ExecutionClientPaper::busy`'s bit, the fact itself as [`BUSY_QUOTED`] is: the book holds an opt-in term its bars
/// and quotes work by (every term but the facts of its money: the account's currency, the currency its fills state
/// their commission in, which a submit and a fill read alone). Set by the builders' door
/// (`ExecutionClientPaper::terms_mut`) and never cleared (a term is never taken back), so a book given one never idles
/// and its bars and quotes take the terms' cold doors (`ExecutionClientPaper::on_bar_eager`,
/// `ExecutionClientPaper::quote_now`'s); a book told only its money's facts keeps the plain doors.
pub(super) const BUSY_TERMS: u8 = 32;

/// A state the idle bar reads, changed only through [`Self::edit`]: no `DerefMut`, no `Default`, no `Clone`, and
/// [`Self::empty`] the one constructor (called only in `ExecutionClientPaper::new`). `KIND_LIST`: one of the four
/// states [`BUSY_KIND_LISTS`] stands for.
#[repr(transparent)]
pub(super) struct Watched<T, const KIND_LIST: bool = false>(T);

impl<T: Default, const KIND_LIST: bool> Watched<T, KIND_LIST> {
    /// An empty state (`T::default()`: an empty list, `None`).
    pub(super) fn empty() -> Self {
        Watched(T::default())
    }
}

impl<T, const KIND_LIST: bool> Watched<T, KIND_LIST> {
    /// The state to change, the book's `busy` marked [`BUSY_STALE`] and [`BUSY_REACH`] first, and
    /// [`BUSY_KIND_LISTS`] with them for a `KIND_LIST` (one constant either way).
    #[inline]
    pub(super) fn edit(&mut self, busy: &mut u8) -> &mut T {
        *busy |= if KIND_LIST {
            BUSY_STALE | BUSY_REACH | BUSY_KIND_LISTS
        } else {
            BUSY_STALE | BUSY_REACH
        };
        &mut self.0
    }
}

impl<T> Watched<T, true>
where
    for<'a> &'a T: IntoIterator,
{
    /// A kind list for an edit that ADDS NOTHING (a removal, a rewrite of what it holds): `None`, the list untouched
    /// and no bit set, when it holds nothing; else [`Self::edit`]'s. So [`BUSY_KIND_LISTS`] is raised over an empty
    /// list by [`Self::edit`] alone, the inserters' door, and whatever this one lends was marked when it was filled.
    /// How often: once per cancel, sweep or due deadline, never per bar of a book that rests an order.
    #[inline]
    pub(super) fn edit_held(&mut self, busy: &mut u8) -> Option<&mut T> {
        // a list that holds nothing (no first entry, of a `Vec` and of an `IndexMap` alike) is lent to nobody
        (&self.0).into_iter().next()?;
        Some(self.edit(busy))
    }
}

impl<T, const KIND_LIST: bool> Deref for Watched<T, KIND_LIST> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}
