//! The recent-submit set: `Submit` is deduplicated by order client id inside one account.
//!
//! The order client id is minted by the tradehub's core (the pre-minted rule), so every retry of an order names the
//! same id, and a second `Submit` carrying an id the account has already seen is a retry, not a new
//! order: it is acknowledged (`CommandAck`, the transport ack) and NOT sent to the venue again.
//!
//! The set holds each id as its KEY in the daemon's session table (`AccountSessions::order_sessions`, decision 0317's
//! N5″ amendment): two keys are equal exactly when their texts are, so it answers what a set of texts answered.
//!
//! # What it is not
//!
//! * **Not durable.** The set lives in the adapter's dispatch thread; a gatewayhub restart empties it
//!   (the wave-2 plan's B.7 records the residual: after a restart the only protection against a double
//!   send is that nobody re-sends, and the venue's own uniqueness of the client id where it enforces one).
//! * **Bounded.** The oldest id is forgotten past the bound. An id forgotten and re-submitted is sent: a
//!   retry that old is a new decision of the core's, not a transport retry.
//! * Cancels and modifies are not in it: they carry absolute terms and are idempotent by content.

use std::collections::VecDeque;

use vike_execution::OrderKeyIndex;
use vike_model::orders::client_id::OrderIdKey;

/// A bounded set of order keys, forgetting the oldest first.
#[derive(Debug)]
pub struct DedupSet {
    cap: usize,
    order: VecDeque<OrderIdKey>,
    seen: OrderKeyIndex<()>,
}

impl DedupSet {
    /// An empty set holding at most `cap` ids (at least one).
    pub fn new(cap: usize) -> Self {
        Self { cap: cap.max(1), order: VecDeque::new(), seen: OrderKeyIndex::default() }
    }

    /// Remember `key`. `true` = it was NEW (send the order), `false` = already seen (a duplicate).
    pub fn first_sight(&mut self, key: OrderIdKey) -> bool {
        if self.seen.insert(key, ()).is_some() {
            return false;
        }
        self.order.push_back(key);
        while self.order.len() > self.cap {
            if let Some(old) = self.order.pop_front() {
                self.seen.remove(old);
            }
        }
        true
    }

    /// Whether `key` is remembered.
    pub fn contains(&self, key: OrderIdKey) -> bool {
        self.seen.contains_key(key)
    }

    /// How many ids are remembered.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Whether nothing is remembered.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use vike_model::orders::client_id::OrderSessions;

    use super::*;

    fn id(sessions: &OrderSessions, text: &str) -> OrderIdKey {
        sessions.parse(text)
    }

    #[test]
    fn a_second_sight_of_an_order_client_id_is_a_duplicate() {
        let s = OrderSessions::new();
        let mut set = DedupSet::new(8);
        assert!(set.is_empty());
        assert!(set.first_sight(id(&s, "a")));
        assert!(!set.first_sight(id(&s, "a")));
        assert!(set.first_sight(id(&s, "b")));
        assert!(
            set.contains(id(&s, "a")) && set.contains(id(&s, "b")) && !set.contains(id(&s, "c"))
        );
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn the_oldest_id_is_forgotten_past_the_bound_and_may_be_sent_again() {
        let s = OrderSessions::new();
        let mut set = DedupSet::new(2);
        assert!(set.first_sight(id(&s, "a")));
        assert!(set.first_sight(id(&s, "b")));
        assert!(set.first_sight(id(&s, "c")));
        assert_eq!(set.len(), 2);
        assert!(!set.contains(id(&s, "a")));
        // `b` and `c` are still duplicates; `a` is new again.
        assert!(!set.first_sight(id(&s, "b")));
        assert!(!set.first_sight(id(&s, "c")));
        assert!(set.first_sight(id(&s, "a")));
    }

    #[test]
    fn a_bound_of_zero_still_holds_one_id() {
        let s = OrderSessions::new();
        let mut set = DedupSet::new(0);
        assert!(set.first_sight(id(&s, "a")));
        assert!(!set.first_sight(id(&s, "a")));
    }
}
