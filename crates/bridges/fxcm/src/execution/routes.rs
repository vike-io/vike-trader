//! Which of our orders a venue order id is: the session's bounded routing table, and which of its routes this process placed.

use super::*;

/// How many venue-order-id → order-client-id routing rows the session keeps.
///
/// The map exists so a LATER async fill can be routed back to the order that placed it, and until
/// this bound existed nothing ever removed a row that had filled — one row per accepted order, for
/// the life of the session. The cap is a MEMORY bound, not a correctness one: evicting the oldest
/// row makes a very old order's late fill unroutable, which is the same declared hole a restart
/// already opens (see [`event_mapper::map_drained_event`]) and which reconcile is what recovers from. Sized so a
/// session placing an order a second still keeps a day of them.
pub(super) const MAX_ROUTES: usize = 100_000;

/// Venue order id → our order's key, bounded FIFO (the shared [`FifoMap`], see [`MAX_ROUTES`]), with the host's session
/// table the keys come from (`AdapterInputs::order_sessions`): what a drained envelope is decoded under, and what the
/// reconcile listing's text binding is rendered from.
///
/// Insertion-ordered eviction, not LRU: the question a route answers is "did THIS process place
/// this order", and recency of USE says nothing about that — an order that has been resting
/// untouched for hours is exactly as live as one that just filled. Age of PLACEMENT is the only
/// signal available, so it is the one used.
pub(super) struct RouteTable {
    map: FifoMap<OrderIdKey, MAX_ROUTES, OrderVenueId>,
    /// The routed ids a PREVIOUS process placed ([`Self::insert_taught`]): routed like any other, but not this process's
    /// own, so an exit among them is still one a new exit of its rate may take over (`crate::execution::exit`'s `takeable`).
    pub(super) taught: HashSet<OrderVenueId>,
    pub(super) sessions: Arc<OrderSessions>,
}

/// The tests' table: the process's test table (`vike_order_sessions::test_support::table`), so a key a test reads with
/// `vike_order_sessions::test_support::key` renders in every table it builds.
#[cfg(test)]
impl Default for RouteTable {
    fn default() -> Self {
        RouteTable::new(vike_order_sessions::test_support::table())
    }
}

impl RouteTable {
    pub(super) fn new(sessions: Arc<OrderSessions>) -> Self {
        RouteTable { map: FifoMap::default(), taught: HashSet::new(), sessions }
    }

    /// Route `venue_order_id` to the order keyed `key`, and bind it where the reconcile listing reads it
    /// ([`crate::execution::registry`], by TEXT: its module doc says why), so the venue's row of this order names our
    /// order client id.
    pub(super) fn insert(&mut self, venue_order_id: OrderVenueId, key: OrderIdKey) {
        crate::execution::registry::process().bind(&venue_order_id, &self.sessions.render(key));
        self.taught.remove(&venue_order_id);
        self.map.insert(venue_order_id, key);
    }

    /// Route an order a previous process placed, as the core re-taught it after a restart (`adopt_taught`).
    pub(super) fn insert_taught(&mut self, venue_order_id: OrderVenueId, key: OrderIdKey) {
        self.insert(venue_order_id.clone(), key);
        self.taught.insert(venue_order_id);
    }

    /// Drop the row for `venue_order_id` (from the map and its queue: [`FifoMap::remove`] says why the scan), and its
    /// binding.
    pub(super) fn remove(&mut self, venue_order_id: &OrderVenueId) {
        crate::execution::registry::process().forget(venue_order_id);
        self.taught.remove(venue_order_id);
        self.map.remove(venue_order_id);
    }

    pub(super) fn routes(&self) -> &HashMap<OrderVenueId, OrderIdKey> {
        self.map.as_map()
    }

    /// Whether THIS process placed `venue_order_id` (a placement's, a leg's or a takeover's answer routed it), the
    /// question an exit's takeover asks. A re-taught route is not: it is still a previous process's order, unless
    /// [`adopt_taught`] rebuilt it as an exit of the order that taught it (a second order client id must not take that one over).
    pub(super) fn placed_here(&self, venue_order_id: &OrderVenueId) -> bool {
        self.map.as_map().contains_key(venue_order_id) && !self.taught.contains(venue_order_id)
    }
}
