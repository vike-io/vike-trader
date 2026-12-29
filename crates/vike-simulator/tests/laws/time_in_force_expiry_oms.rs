//! TIF expiry through the OMS, not just the paper book: a `Gtd` order whose deadline passes must
//! terminalize in `Engine`'s `OrderRecord` FSM as `OrderStatus::Expired` (not
//! `Canceled`), exactly ONCE, and must surface to a mounted strategy as
//! `OrderEventKind::Expired` — the documented seam for a GTD elapse, and the whole reason the
//! paper client emits `Event::OrderExpired` rather than a stringly-reasoned cancel.
//!
//! The unit tests in `paper.rs` only prove which EVENT is emitted; this proves the OMS accepts
//! that event on the transition the live venues use (`Accepted -> Expired`).

use std::assert_matches;
use vike_execution::testing::pump;
use vike_execution::{Account, BalanceMode, Engine, EventBusOutbox, ExecutionClient};
use vike_marketdata::Bar;
use vike_model::OrderStatus;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::events::Event;
use vike_model::{OrderClientId, OrderEventKind, OrderRequest, TimeInForce};
use vike_order_sessions::test_support::key;
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";

fn bar(ts: i64) -> Bar {
    // low 95: never trades down to the 90 limit — the order rests until it expires
    vike_simulator::test_support::bar(ts, 100.0, 101.0, 95.0, 100.0, 0.0)
}

fn engine() -> Engine<ExecutionClientPaper> {
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0),
        VENUE,
        SYMBOL,
    );
    // what the runtime sets iff a strategy is mounted — makes `order_events` observable here
    engine.collect_applied_fills = true;
    engine
}

#[test]
fn a_gtd_order_terminalizes_as_expired_in_the_oms_exactly_once() {
    let mut engine = engine();
    let mut outbox = EventBusOutbox::default();

    let request = OrderRequest {
        order_client_id: key("gtd-1"),
        venue: VENUE,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(90.0),
        time_in_force: TimeInForce::Gtd,
        gtd_expiry: Some(2_000),
        timestamp: 0,
        ..Default::default()
    };
    engine.submit_order(&request, 0, &mut outbox);
    pump(&mut engine, &mut outbox);
    let gtd = OrderClientId::new("gtd-1");
    assert_eq!(
        engine.registry[&vike_order_sessions::test_support::key(gtd.as_str())].status,
        OrderStatus::Accepted,
        "the paper book accepts and rests it"
    );

    // a bar before the deadline changes nothing
    engine.client.on_bar(&bar(1_000));
    pump(&mut engine, &mut outbox);
    assert_eq!(
        engine.registry[&vike_order_sessions::test_support::key(gtd.as_str())].status,
        OrderStatus::Accepted,
        "still live"
    );

    // the deadline bar expires it — in the FSM, on the venue's own Expired transition
    engine.client.on_bar(&bar(2_000));
    pump(&mut engine, &mut outbox);
    assert_eq!(
        engine.registry[&vike_order_sessions::test_support::key(gtd.as_str())].status,
        OrderStatus::Expired,
        "terminalized as EXPIRED, not CANCELED — the live venues' status for a GTD elapse"
    );

    // the strategy-facing lifecycle seam saw it, exactly once
    let expiries: Vec<_> = engine
        .order_events
        .iter()
        .filter(|o| o.event.kind == OrderEventKind::Expired)
        .map(|o| o.order_client_id)
        .collect();
    assert_eq!(expiries, vec![key("gtd-1")], "one OrderEventKind::Expired delivery");

    // later bars re-emit nothing at all: no second expiry, no dropped-terminal accounting
    let before = engine.order_events.len();
    for ts in [3_000, 4_000, 5_000] {
        engine.client.on_bar(&bar(ts));
        pump(&mut engine, &mut outbox);
    }
    assert_eq!(engine.order_events.len(), before, "expiry fires exactly once");
    assert_eq!(engine.closing_events_dropped_order_still_live, 0, "no lost terminal");
    assert_eq!(
        engine.events_dropped_order_already_closed, 0,
        "nothing executed after the terminal"
    );
}

/// The default TIF (`Gtc`) is what every in-tree producer builds — it must never expire, at any
/// horizon. A `Gtc` that expired would move the sacred parity fixtures.
#[test]
fn a_gtc_order_never_expires_in_the_oms() {
    let mut engine = engine();
    let mut outbox = EventBusOutbox::default();

    let request = OrderRequest {
        order_client_id: key("gtc-1"),
        venue: VENUE,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(90.0),
        // time_in_force deliberately omitted: the Default is Gtc
        timestamp: 0,
        ..Default::default()
    };
    assert_matches!(request.time_in_force, TimeInForce::Gtc, "the default must stay Gtc");
    engine.submit_order(&request, 0, &mut outbox);
    pump(&mut engine, &mut outbox);

    for day in 0..10 {
        engine.client.on_bar(&bar(day * 86_400_000));
        pump(&mut engine, &mut outbox);
    }
    assert_eq!(
        engine.registry[&key("gtc-1")].status,
        OrderStatus::Accepted,
        "still resting and live after ten days"
    );
    assert!(
        !engine.order_events.iter().any(|o| o.event.kind == OrderEventKind::Expired),
        "no expiry event on the Gtc path"
    );
    // and the client emitted no expiry/cancel at all
    let mut saw_terminal = false;
    while let Some(event) = engine.client.poll_events() {
        saw_terminal |= matches!(event, Event::OrderExpired(_) | Event::OrderCanceled(_));
    }
    assert!(!saw_terminal, "the Gtc path is byte-identical: no expiry, no cancel");
}
