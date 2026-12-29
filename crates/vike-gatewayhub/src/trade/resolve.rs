//! `WireIds` and `ResolveOrders`: the two QUERY-ONLY request frames of a lease.
//!
//! Neither places, cancels or modifies anything. Both run on the account's dispatch thread (the one that
//! owns the `ExecutionClient`), in order with the commands before them, and answer through the lease that
//! asked. Both name their orders by KEY in the daemon's table.
//!
//! * **`WireIds{order_client_ids}`** is the boot prefetch of restored orders: for every order whose wire id
//!   (`ExecutionClient::wire_id_for`) is a pure function of its order client id and NOT that id itself (hyperliquid's
//!   `cloid = keccak(order client id)`), an `(order key, wire id)` pair. An order the venue echoes verbatim is left out.
//! * **`ResolveOrders{order_client_ids}`** is the query-only resolution of Written-but-unacknowledged submits after
//!   an epoch change (B.7 of the wave-2 plan). Per order the daemon says what it did: the order is one it
//!   TRACKS (its events flow, or already flowed), it launched the venue's re-query by order client id
//!   (`confirm`), or the venue has no such lookup and the order stays UNKNOWN until reconcile. It never
//!   sends anything a second time and never invents an event.

use vike_gatewayhub_client::proto::{OrderResolution, ResolveState};
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;

/// What to do about one order, from the two facts the daemon has.
pub fn resolution_of(tracked: bool, venue_resolves_by_order_client_id: bool) -> ResolveState {
    if tracked {
        ResolveState::Tracked
    } else if venue_resolves_by_order_client_id {
        ResolveState::Querying
    } else {
        ResolveState::NoResolver
    }
}

/// The `(order key, wire id)` pairs of `keys` whose wire id (`wire_id_for`, its key in `sessions`, the daemon's table)
/// is not the order's own, in the caller's order, each wire id rendered for the frame. A cold path: a boot prefetch,
/// once per restored order.
pub fn wire_pairs(
    keys: &[OrderIdKey],
    sessions: &OrderSessions,
    wire_id_for: impl Fn(OrderIdKey) -> Option<OrderIdKey>,
) -> Vec<(OrderIdKey, String)> {
    keys.iter()
        .filter_map(|&key| {
            let wire = wire_id_for(key)?;
            (wire != key).then(|| (key, sessions.render(wire).to_string()))
        })
        .collect()
}

/// One row per order asked, in the caller's order. `tracked` is asked by each key; `confirm` is handed the key of ONLY
/// the orders that come out `Querying` (so a test sees exactly which re-queries were launched).
pub fn resolve_rows(
    keys: &[OrderIdKey],
    tracked: impl Fn(OrderIdKey) -> bool,
    venue_resolves_by_order_client_id: bool,
    mut confirm: impl FnMut(OrderIdKey),
) -> Vec<OrderResolution> {
    keys.iter()
        .map(|&key| {
            let state = resolution_of(tracked(key), venue_resolves_by_order_client_id);
            if state == ResolveState::Querying {
                confirm(key);
            }
            OrderResolution { order_client_id: key, state }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vike_order_sessions::test_support::{key, keys, table};

    #[test]
    fn a_tracked_order_is_never_re_queried_and_a_resolverless_venue_says_so() {
        assert_eq!(resolution_of(true, true), ResolveState::Tracked);
        assert_eq!(resolution_of(true, false), ResolveState::Tracked);
        assert_eq!(resolution_of(false, true), ResolveState::Querying);
        assert_eq!(resolution_of(false, false), ResolveState::NoResolver);
    }

    #[test]
    fn only_the_querying_orders_are_confirmed_and_the_rows_keep_the_callers_order() {
        let asked = keys(&["a", "b", "c"]);
        let b = key("b");
        let mut confirmed = Vec::new();
        let rows = resolve_rows(&asked, |k| k == b, true, |k| confirmed.push(k));
        assert_eq!(confirmed, keys(&["a", "c"]));
        let got: Vec<_> = rows.iter().map(|r| (r.order_client_id, r.state)).collect();
        assert_eq!(
            got,
            vec![
                (key("a"), ResolveState::Querying),
                (key("b"), ResolveState::Tracked),
                (key("c"), ResolveState::Querying)
            ]
        );
        let mut none = Vec::new();
        let rows = resolve_rows(&asked, |_| false, false, |k| none.push(k));
        assert!(none.is_empty());
        assert!(rows.iter().all(|r| r.state == ResolveState::NoResolver));
    }

    #[test]
    fn wire_pairs_leave_out_the_orders_the_venue_echoes_verbatim() {
        let sessions = table();
        let pairs = wire_pairs(&keys(&["hl-1", "plain", "hl-2"]), &sessions, |k| {
            let c = sessions.render(k);
            match c.as_str() {
                "hl-1" | "hl-2" => Some(key(&format!("0x{c}"))),
                "plain" => Some(key("plain")),
                _ => None,
            }
        });
        assert_eq!(
            pairs,
            vec![(key("hl-1"), "0xhl-1".to_string()), (key("hl-2"), "0xhl-2".to_string())]
        );
    }
}
