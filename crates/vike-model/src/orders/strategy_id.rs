//! **[`OrderStrategyId`]: the id a strategy holds for one of its orders** (decision 0313; the `Order<Kind>Id` family:
//! `OrderClientId` is our text id at the venue, `OrderVenueId` the venue's own, `OrderCoreId` the core's slab handle,
//! this the strategy's). Every placing verb of `crate::OrderBroker` returns one; `modify` and `cancel` take it; a
//! `crate::Fill` and a `crate::OrderEvent` carry it back.
//!
//! **Minted at the broker door, by the mount's own counter ([`OrderStrategyIds`]).** The n-th order a strategy places
//! is id n on the simulator, on the live core and in a sandboxed child alike, so a backtest and a live run of the same
//! decisions hand the strategy the same ids. A mount never hands an id out twice: a restart resumes its counter
//! above every id it used (the ownership file's `oid`), and a sandboxed child's ids are taken only while they rise.
//!
//! **It is a number, never text, and it decides nothing about the order but which one it is.** A strategy's LABEL for
//! the order (the `&str` beside it on every placing verb) is free text for people and is compared nowhere.
//!
//! Unlike `OrderCoreId` it IS written: the ownership file, the rebalance's journal records and a strategy's own saved
//! state carry it, as a plain number (`serde(transparent)`).

use std::fmt;
use std::num::NonZeroU64;

/// One order of one mount, as its strategy names it (the module doc). Never zero, so an `Option` of it is 8 bytes.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct OrderStrategyId(NonZeroU64);

impl OrderStrategyId {
    /// The id no mount's counter ever mints (`u64::MAX`: a counter that starts at 1 never reaches it), so it names no
    /// order: what a strategy file reads a placing slot's failed answer as (its host's broker failed the call, the
    /// dispatch poisoned) and what a host reads a file's id 0 as. A modify of it is refused `NoSuchOrder`, a cancel of
    /// it reaches nothing.
    pub const NEVER_MINTED: OrderStrategyId = OrderStrategyId(NonZeroU64::MAX);

    /// The id `n`; `None` for `0`, which names no order (the ABI's and the pipe's "none").
    #[inline]
    pub const fn new(n: u64) -> Option<OrderStrategyId> {
        match NonZeroU64::new(n) {
            Some(n) => Some(OrderStrategyId(n)),
            None => None,
        }
    }

    /// The id as a number.
    #[inline]
    pub const fn get(self) -> u64 {
        self.0.get()
    }

    /// The id `k` places after this one: an order list's leg `k`, whose ids a broker mints in a row from its first.
    #[inline]
    pub fn nth(self, k: usize) -> OrderStrategyId {
        OrderStrategyId(self.0.saturating_add(k as u64))
    }
}

impl fmt::Display for OrderStrategyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// **A mount's counter of the ids its broker hands out** (the module doc): the one law every broker mints by, so no
/// engine counts its own way. Starts at nothing used; [`Self::mint`] hands out the next id, [`Self::next_is`] lines
/// the next mint up with one minted elsewhere (a sandboxed child mints its own, mirrored) only above every id used,
/// and [`Self::resume_above`] raises the floor past an id a restart restored.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct OrderStrategyIds {
    /// The highest id used, `0` for none.
    last: u64,
}

impl OrderStrategyIds {
    /// The next id: one above every id used.
    #[inline]
    pub fn mint(&mut self) -> OrderStrategyId {
        self.last = self.last.saturating_add(1);
        OrderStrategyId(NonZeroU64::new(self.last).unwrap_or(NonZeroU64::MAX))
    }

    /// Make the next [`Self::mint`] answer `id`, minted by a mirror of this counter (a sandboxed child, whose ids its
    /// parent replays through the same verbs): `true` when `id` is above every id used (a gap is fine: the mirror
    /// spent ids its parent never applied), `false` and nothing changed for one that is not new, which names an
    /// order already placed.
    #[inline]
    pub fn next_is(&mut self, id: OrderStrategyId) -> bool {
        if id.get() <= self.last {
            return false;
        }
        self.last = id.get() - 1;
        true
    }

    /// Raise the floor so no id at or below `id` is minted again (a restored order's, a mirror's spent one).
    #[inline]
    pub fn resume_above(&mut self, id: OrderStrategyId) {
        self.last = self.last.max(id.get());
    }

    /// The highest id used, `None` before the first: what a mirror resumes from.
    #[inline]
    pub fn last(&self) -> Option<OrderStrategyId> {
        OrderStrategyId::new(self.last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_counter_mints_from_one_and_never_twice() {
        let mut ids = OrderStrategyIds::default();
        assert_eq!(ids.last(), None);
        let first = ids.mint();
        assert_eq!(first.get(), 1);
        assert_eq!(ids.mint().get(), 2);
        assert_eq!(ids.last().map(OrderStrategyId::get), Some(2));
        assert_eq!(first.nth(3).get(), 4, "a list's leg 3 is three after its first");
    }

    #[test]
    fn a_mirrored_id_is_minted_next_only_while_ids_rise() {
        let mut ids = OrderStrategyIds::default();
        let five = OrderStrategyId::new(5).unwrap();
        assert!(ids.next_is(five), "a gap is fine: the child spent ids the parent never applied");
        assert_eq!(ids.mint(), five);
        assert!(!ids.next_is(five), "an id already used names an order already placed");
        assert!(!ids.next_is(OrderStrategyId::new(3).unwrap()));
        assert_eq!(ids.mint().get(), 6);
    }

    #[test]
    fn a_restart_resumes_above_every_restored_id() {
        let mut ids = OrderStrategyIds::default();
        ids.resume_above(OrderStrategyId::new(41).unwrap());
        ids.resume_above(OrderStrategyId::new(7).unwrap());
        assert_eq!(ids.mint().get(), 42);
        assert_eq!(OrderStrategyId::new(0), None);
    }

    #[test]
    fn it_serializes_as_a_plain_number() {
        let id = OrderStrategyId::new(17).unwrap();
        assert_eq!(serde_json::to_string(&id).unwrap(), "17");
        assert_eq!(serde_json::from_str::<OrderStrategyId>("17").unwrap(), id);
        assert!(serde_json::from_str::<OrderStrategyId>("0").is_err(), "zero names no order");
        assert_eq!(std::mem::size_of::<Option<OrderStrategyId>>(), 8);
    }
}
