//! The wire-id cache behind `ExecutionClient::wire_id_for`.
//!
//! `wire_id_for` is called per restored entry on the fold thread, at reconcile time
//! (`vike_core::runtime::cold::restore`'s `join_pass_rows`), and the contract says it is **pure, cheap and
//! never blocks or touches the network**. A hyperliquid answer is `keccak(order client id)`, which a keyless
//! remote client cannot compute (the signer crates sit behind the bridge). So the answers are fetched
//! BEFORE the fold runs: the composition root knows the restored order client ids at boot (the ownership file and
//! the journal restore load them before `spawn_core`), asks for them by their keys in ONE `WireIds` request on the
//! boot thread, keys each wire id the daemon answers in the lease's table (the core's) as the answer arrives, and the
//! cache answers the fold key for key (`vike_execution::OrderKeyIndex`), so the fold parses nothing. An order client id nobody asked about is a cache MISS, which is an
//! invariant violation and is logged loudly (once) rather than answered as "the venue echoes the order client id":
//! a silent `None` there would restore nothing and look healthy.
//!
//! **Until the prefetch succeeded, a reconcile is not attempted** (`ReconcileClientGateway` answers
//! "not ready"): the restore must never plan against an empty translation map, because the planner
//! reads an empty report as cancellation.

use std::sync::atomic::{AtomicBool, Ordering};

use vike_execution::OrderKeyIndex;
use vike_model::orders::client_id::OrderIdKey;

/// Whether the boot prefetch is owed, and whether it has been paid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Prefetch {
    /// Nobody asked for a prefetch (a fresh account with nothing restored).
    NotRequested,
    /// Asked for, and the daemon has not answered yet (or the ask failed).
    Pending,
    /// Answered: every asked order has an answer in the cache.
    Ready,
}

/// What the cache says about one order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Lookup {
    /// The venue names this order by the id of this key (the lease's table).
    Wire(OrderIdKey),
    /// Asked about, and the venue echoes the order client id itself.
    Echo,
    /// Never asked about (or the prefetch is still owed): an invariant violation.
    Miss,
}

/// The wire-id cache of one lease.
#[derive(Debug)]
pub(crate) struct WireIds {
    state: Prefetch,
    wanted: Vec<OrderIdKey>,
    asked: OrderKeyIndex<()>,
    map: OrderKeyIndex<OrderIdKey>,
    /// A miss has been said for THIS lease (one `error` line per account, not per process).
    miss_said: AtomicBool,
}

impl Default for WireIds {
    fn default() -> Self {
        Self {
            state: Prefetch::NotRequested,
            wanted: Vec::new(),
            asked: OrderKeyIndex::default(),
            map: OrderKeyIndex::default(),
            miss_said: AtomicBool::new(false),
        }
    }
}

impl WireIds {
    /// The boot thread is about to ask for `keys`: the prefetch is owed until `filled`.
    pub fn want(&mut self, keys: &[OrderIdKey]) {
        self.state = Prefetch::Pending;
        self.wanted = keys.to_vec();
    }

    /// The daemon answered: `pairs` are `(order key, wire id's key)` for every asked order whose wire id is not its
    /// order client id itself. Every wanted order is now ANSWERED (an absent one echoes).
    pub fn filled(&mut self, pairs: Vec<(OrderIdKey, OrderIdKey)>) {
        for key in self.wanted.drain(..) {
            self.asked.insert(key, ());
        }
        for (key, wire) in pairs {
            self.map.insert(key, wire);
        }
        self.state = Prefetch::Ready;
    }

    /// The orders still to fetch (empty once `filled`).
    pub fn wanted(&self) -> &[OrderIdKey] {
        &self.wanted
    }

    /// Whether the prefetch is owed and unpaid.
    pub fn is_pending(&self) -> bool {
        self.state == Prefetch::Pending
    }

    /// The prefetch state.
    #[cfg(test)]
    pub fn state(&self) -> Prefetch {
        self.state
    }

    /// Whether this is the first miss this lease says: the caller logs it at `error`, once per ACCOUNT (a
    /// process-wide `Once` hid a second account's miss).
    pub fn first_miss(&self) -> bool {
        !self.miss_said.swap(true, Ordering::Relaxed)
    }

    /// Answer one order from the cache. Not `lookup`: that name is the order table's text door
    /// (`vike_model::orders::client_id::OrderSessionsRead::lookup`), and a key is not a text.
    pub fn answer(&self, key: OrderIdKey) -> Lookup {
        if let Some(&wire) = self.map.get(key) {
            return Lookup::Wire(wire);
        }
        if self.asked.contains_key(key) { Lookup::Echo } else { Lookup::Miss }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_order_sessions::test_support::{key, keys};

    #[test]
    fn nothing_is_answered_before_the_prefetch_and_the_gate_is_owed() {
        let mut ids = WireIds::default();
        assert_eq!(ids.state(), Prefetch::NotRequested);
        assert!(!ids.is_pending());
        ids.want(&keys(&["a", "b"]));
        assert!(ids.is_pending());
        assert_eq!(ids.wanted(), keys(&["a", "b"]));
        assert_eq!(ids.answer(key("a")), Lookup::Miss, "a cache miss is not an echo");
    }

    #[test]
    fn a_prefetch_answers_wire_ids_and_echoes_and_everything_else_is_a_miss() {
        let mut ids = WireIds::default();
        ids.want(&keys(&["hl1", "bn1"]));
        ids.filled(vec![(key("hl1"), key("0xabc"))]);
        assert!(!ids.is_pending());
        assert_eq!(ids.state(), Prefetch::Ready);
        assert!(ids.wanted().is_empty());
        assert_eq!(ids.answer(key("hl1")), Lookup::Wire(key("0xabc")));
        assert_eq!(
            ids.answer(key("bn1")),
            Lookup::Echo,
            "asked, and the venue echoes the order client id"
        );
        assert_eq!(ids.answer(key("never-asked")), Lookup::Miss);
    }

    #[test]
    fn a_second_prefetch_keeps_what_the_first_learned() {
        let mut ids = WireIds::default();
        ids.want(&keys(&["a"]));
        ids.filled(vec![(key("a"), key("wa"))]);
        ids.want(&keys(&["b"]));
        assert!(ids.is_pending());
        ids.filled(vec![(key("b"), key("wb"))]);
        assert_eq!(ids.answer(key("a")), Lookup::Wire(key("wa")));
        assert_eq!(ids.answer(key("b")), Lookup::Wire(key("wb")));
    }
}
