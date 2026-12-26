//! Keyed WS-send gates for Deribit (net-hardening spec §A). Deribit runs TWO independent sockets,
//! metered by separate credit pools, so it gets two gates:
//!
//! - the **order** socket ([`DeribitTransport`](crate::transport::client::DeribitTransport)) sends
//!   `private/buy|sell|cancel|edit` JSON-RPC — **matching-engine** requests, limited per docs to
//!   ~5 req/s sustained on the default tier (Tier4, <$1M 7-day volume; higher tiers allow more). Its
//!   auth + reconcile reads are non-matching-engine. → [`order_websocket_gate`].
//! - the **fill stream** ([`crate::execution::user_data::open_deribit_user_data_websocket`]) sends auth + `subscribe` —
//!   **non-matching-engine** (~20 req/s sustained). → [`websocket_rate_gate`].
//!
//! The order gate is the load-bearing one: it paces a market-maker's cancel/replace burst to the
//! sustainable ~5/s instead of racing into `too_many_requests` rejections (stale quotes → adverse
//! fills). Built once per transport/pump; persists across reconnects.
//!
//! **The numbers live in [`vike_venues::venue_rate_limits`], not here** — see that module for why a
//! venue's published cap is a fact rather than a setting. This module is only the WIRING: table
//! row -> `RateGate`. The `DERIBIT` row maps the two credit pools onto its two meters —
//! `orders` = matching-engine, `websocket_sends` = non-matching-engine — and records one thing worth
//! knowing about this venue: its matching-engine gate sits at **exactly** the published 5/s, one of
//! the two zero-margin meters on the roster (the other is hyperliquid's `rest_ip_weight`;
//! `crates/vike-venues/src/venue_rate_limits_tests.rs`'s `zero_margin_meters_are_pinned` pins both).
//! That is why the table's compile-time invariant is `admitted <= published` and not a strict
//! inequality, and it is checkable now only because the published cap is stored beside the admitted
//! rate instead of being divided out into one integer.

use vike_bridge_core::ratelimit::{RateGate, RateGatePerKey};
use vike_venues::venue_rate_limits::DERIBIT;

/// Gate for the Deribit **order** socket: key `"order"` → matching-engine 5/s; everything else
/// (`"login"`, reconcile reads) → the non-matching-engine default.
pub fn order_websocket_gate() -> RateGatePerKey {
    let me = DERIBIT.orders;
    let non_me = DERIBIT.websocket_sends;
    RateGatePerKey::new(
        "deribit",
        vec![("order", RateGate::new(me.admitted(), me.window()))],
        Some(RateGate::new(non_me.admitted(), non_me.window())),
    )
}

/// Gate for the Deribit **fill-stream** pump: auth + subscribe are non-matching-engine (~20/s),
/// so a single shared default suffices.
pub fn websocket_rate_gate() -> RateGatePerKey {
    let m = DERIBIT.websocket_sends;
    RateGatePerKey::new("deribit", vec![], Some(RateGate::new(m.admitted(), m.window())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The gates are built from the table, so this pins the WIRING: the literals are the budgets
    /// these gates carried as local consts before the per-venue table existed.
    #[test]
    fn the_gates_are_built_from_the_venue_tables_deribit_row() {
        // Matching engine: gated at EXACTLY the published rate — one of the roster's two zero-margin
        // gates (see the module doc).
        assert_eq!(DERIBIT.orders.admitted(), 5);
        assert_eq!(DERIBIT.orders.published(), 5);
        assert_eq!(DERIBIT.orders.window(), Duration::from_secs(1));
        // Non-matching engine: 20/s published, gated ~10% under.
        assert_eq!(DERIBIT.websocket_sends.admitted(), 18);
        assert_eq!(DERIBIT.websocket_sends.published(), 20);
        assert_eq!(DERIBIT.websocket_sends.window(), Duration::from_secs(1));
    }

    /// **The order socket's request pacing is its own, untouched by the market-data engine's** (decision 0333's step
    /// 4): a public `subscribe` costs 3,000 credits, so the engine paces those at 9 per 3 s from the market-data row
    /// (`crate::feed::engine_row_for_tests`, the gatewayhub's `DERIBIT` row's numbers), never from this socket's gate.
    /// In one window the order socket still takes 18 reads (the 19th waits) and 5 orders (the 6th waits), and the fill
    /// stream 18 sends: the rates it had before the engine moved.
    #[test]
    fn the_order_sockets_request_pacing_is_unchanged_by_the_market_data_engine() {
        let order_socket = order_websocket_gate();
        for read in 0..18 {
            assert!(order_socket.try_gate("read"), "read {read} of the window");
        }
        assert!(!order_socket.try_gate("read"), "the 19th read waits");
        for order in 0..5 {
            assert!(order_socket.try_gate("order"), "order {order} of the window");
        }
        assert!(!order_socket.try_gate("order"), "the 6th order waits");
        let fill_stream = websocket_rate_gate();
        assert_eq!((0..19).filter(|_| fill_stream.try_gate("subscribe")).count(), 18);
        let market = crate::feed::engine_row_for_tests(1).subscribe_pacing.expect("paced");
        assert_eq!(
            (market.messages, market.window),
            (9, Duration::from_secs(3)),
            "the engine's own"
        );
    }
}
