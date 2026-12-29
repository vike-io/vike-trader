//! An operator's cancel that the order registry cannot act on is SAID, not accepted in silence
//! (`CoreThread::report_unheld_cancel`, called from the external `Command::Order` arm of `dispatch`).
//!
//! # The defect these gate
//!
//! Measured on the production box on v0.1.84 after a restart (seven venues): an order the operator
//! placed through the node is held as an `UnknownOrder` row and is NOT in the engine registry, so
//! `cancel <order client id>` and `mass-cancel <venue>` were Acked, logged `command accepted`, sent nothing to
//! the venue and emitted no event; the order kept resting and the operator could not tell.
//!
//! White-box for the reason `recon_held.rs` states: the held-row store and the dispatch arm are private
//! to `super`. Each case drives `dispatch` (the same call a `Command` makes) on a synchronous core.

use super::*;
use tracing_test::traced_test;
use vike_execution::testing::RecordingClient;
use vike_model::Venue;
use vike_model::{OrderRequest, OrderStatus, OrderStatusReport};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use crate::runtime::test_support::core_of;
use vike_execution::testing::engine_on;

#[path = "unheld_cancel/cancel_report.rs"]
#[cfg(test)]
mod cancel_report;

#[path = "unheld_cancel/reconcile_cancel.rs"]
#[cfg(test)]
mod reconcile_cancel;

const VENUE: Venue = Venue::Bybit;
const SYMBOL: &str = "BTCUSDT";

fn core() -> CoreThread<RecordingClient<OrderSessions>> {
    core_of(
        engine_on(VENUE, SYMBOL, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig::default(),
    )
}

/// A resting venue order that no registry of ours holds, as the venue's open-order read reports it.
/// `order_client_id` is what the venue echoes back: ours (IBKR, Bybit) or its own spelling (Hyperliquid's hex).
pub(super) fn venue_order(venue_id: &str, order_client_id: &str) -> OrderStatusReport {
    OrderStatusReport {
        venue: VENUE,
        symbol: SYMBOL.into(),
        venue_order_id: venue_id.into(),
        order_client_id: Some(key(order_client_id)),
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 1.0,
        filled_qty: 0.0,
        average_price: 0.0,
        status: OrderStatus::Accepted,
        timestamp: 1_000,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    }
}

/// One pass under `quarantine` (what the CI box runs): every unknown order is HELD, none adopted.
fn pass(orders: Vec<OrderStatusReport>) -> ReconcileReports {
    pass_on(VENUE, orders)
}

/// [`pass`] of `venue`'s sole account.
pub(super) fn pass_on(venue: Venue, orders: Vec<OrderStatusReport>) -> ReconcileReports {
    ReconcileReports {
        venue,
        since: 0,
        orders,
        fills: Vec::new(),
        positions: Vec::new(),
        policy: vike_execution::recon::ReconcilePolicy {
            default: vike_execution::recon::ReconcileMode::Quarantine,
            ..Default::default()
        },
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance::default(),
        route_key: None,
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }
}

/// The ids of the held `UnknownOrder` rows after two passes in a row (the ids `trade recon ls` prints; a
/// divergence is held only on its second pass: decision 0043 as amended 2026-11-21).
pub(super) fn hold(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    orders: Vec<OrderStatusReport>,
) -> Vec<u64> {
    c.reconcile_reports(pass(orders.clone()));
    c.reconcile_reports(pass(orders));
    c.cold
        .reconcile_alerts
        .iter()
        .filter(|(_, h)| h.kind == ReconcileDivergenceKind::UnknownOrder)
        .map(|(&id, _)| id)
        .collect()
}

/// A live order in the engine registry, placed the way a CLI submit is.
fn rest(c: &mut CoreThread<RecordingClient<OrderSessions>>, order_client_id: &str) {
    rest_on(c, order_client_id, SYMBOL);
}

/// [`rest`] on another symbol of the same venue.
fn rest_on(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    order_client_id: &str,
    symbol: &str,
) {
    c.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key(order_client_id),
            venue: VENUE,
            symbol: symbol.into(),
            side: 1,
            qty: 1.0,
            price: Some(100.0),
            order_type: vike_model::OrderType::Limit,
            ..Default::default()
        })),
        0,
    );
}

/// The ring lines (what `recent` shows) that start with `prefix`.
fn lines(c: &CoreThread<RecordingClient<OrderSessions>>, prefix: &str) -> Vec<String> {
    c.hot.recent.iter().filter(|l| l.starts_with(prefix)).map(|l| l.to_string()).collect()
}

/// The errors the typed twins of the ring's `OrderCancelRejected` lines for `id` carry: a line names the order and
/// carries no words (SPEC_NO_TEXT Q4), its twin carries the refusal.
pub(super) fn refusals_of(
    c: &CoreThread<RecordingClient<OrderSessions>>,
    id: &str,
) -> Vec<Option<vike_errors::ErrorCode>> {
    let id = key(id);
    c.cold
        .recent_notes
        .iter()
        .filter_map(|n| match &n.line {
            vike_execution::RecentLine::Order {
                kind: vike_model::events::EventKind::OrderCancelRejected,
                order_client_id,
                error,
            } if *order_client_id == id => Some(error.as_deref().map(vike_errors::KeptError::code)),
            _ => None,
        })
        .collect()
}

/// The helpers `dispatch` reaches only on a miss stay out of line (`#[inline(never)]`, as
/// `crates/vike-core/CLAUDE.md` asks of every cold helper `dispatch` calls); inlined, their
/// `format!`s and iterator chains would grow the function the core-hop gate measures. This pins the
/// attribute; what it buys is measured by the `latency` job, not here.
#[test]
fn the_cold_helpers_stay_out_of_line_of_dispatch() {
    let src = include_str!("../refusals/unheld.rs");
    let all: Vec<&str> = src.lines().collect();
    for name in [
        "report_unheld_cancel",
        "report_unheld_modify",
        "report_unreached_rows",
        "unheld_cancel_reason",
        "cancel_reconcile_order",
        "refuse_reconcile_cancel",
        "announce_recovered_orders",
    ] {
        let at = all
            .iter()
            .position(|l| l.contains(&format!("fn {name}(")))
            .unwrap_or_else(|| panic!("{name} not found in refusals/unheld.rs"));
        assert_eq!(all[at - 1].trim(), "#[inline(never)]", "{name} lost its attribute");
    }
}
