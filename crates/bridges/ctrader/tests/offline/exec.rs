//! Scripted integration test for the exec path (Task 5): `connect_and_auth_execution` against the
//! in-process fake cTrader server, a `ExecutionClientCtrader` submits a market order, the fake replies with
//! `EXECUTION_EVENT(ORDER_ACCEPTED)` then `EXECUTION_EVENT(ORDER_FILLED)` (see
//! `src/test_support/serve.rs::new_order_exec_events`), and the actor thread decodes+routes them onto the
//! ingest lane. Asserts the ingest channel saw `OrderSubmitted, OrderAccepted, OrderFilled` in that
//! order — the emitter split end to end (Rust emits Submitted synchronously; the venue emits the
//! rest) — proving the whole actor-owns-the-EventSender wiring, not just the pure mapper (see
//! `tests/offline/execution_mapper.rs`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_ctrader::transport::connection::{ConnectionConfig, connect_and_auth_execution};
use vike_execution::{ExecutionClient, event_channel};
use vike_model::events::Event;
use vike_order_sessions::test_support::{key, table};

use vike_ctrader::drain;
use vike_ctrader::test_support::{
    self, FAKE_FILL_PRICE, FAKE_ORDER_ID, FakeCtrader, NoopSink, market_buy,
};

#[test]
fn submit_market_order_yields_submitted_accepted_filled_in_order() {
    let server = FakeCtrader::start_scripted();
    let config = ConnectionConfig::for_test(server.addr(), "cid", "secret", "token");
    let (events, mut ingest) = event_channel(64);
    let handle =
        connect_and_auth_execution(config, Arc::new(NoopSink), events.clone()).expect("auth ok");
    let mut exec =
        test_support::execution_with_no_halt(handle, events, &std::env::temp_dir(), module_path!());

    exec.submit(&market_buy("c-1"), &table()).unwrap();

    // Poll the ingest lane until all FOUR events land (venue events arrive asynchronously after the
    // NewOrder round-trips through the fake server and back). The FILLED execution event
    // DUAL-PUBLISHES [Event::Fill, Event::OrderFilled], so the full sequence is 4 events, not 3.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut got: Vec<Event> = Vec::new();
    while got.len() < 4 && Instant::now() < deadline {
        got.extend(drain!(ingest));
        if got.len() < 4 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    let kinds: Vec<&str> = got
        .iter()
        .map(|e| match e {
            Event::OrderSubmitted(_) => "Submitted",
            Event::OrderAccepted(_) => "Accepted",
            Event::Fill(_) => "Fill",
            Event::OrderFilled(_) => "Filled",
            _ => "other",
        })
        .collect();
    // The bare `Event::Fill` (Account fold) is published FIRST, then the `Event::OrderFilled` wrap.
    assert_eq!(kinds, vec!["Submitted", "Accepted", "Fill", "Filled"], "got events: {got:?}");

    // Field-level assertions: order client id carried throughout, venue order id + fill descaled.
    match &got[0] {
        Event::OrderSubmitted(s) => assert_eq!(s.order_client_id, key("c-1")),
        other => panic!("expected OrderSubmitted, got {other:?}"),
    }
    match &got[1] {
        Event::OrderAccepted(a) => {
            assert_eq!(a.order_client_id, key("c-1"));
            assert_eq!(
                a.venue_order_id.as_ref().map(|v| v.as_str()),
                Some(FAKE_ORDER_ID.to_string().as_str())
            );
        }
        other => panic!("expected OrderAccepted, got {other:?}"),
    }
    // [2] is the bare Fill the core Account folds into position/PnL.
    match &got[2] {
        Event::Fill(fill) => {
            assert_eq!(fill.order_client_id, key("c-1"));
            assert_eq!(fill.symbol.as_str(), "EURUSD");
            assert_eq!(fill.side, 1);
            assert_eq!(fill.last_qty, 1000.0); // 100_000 centi / 100
            assert_eq!(fill.last_price, FAKE_FILL_PRICE);
        }
        other => panic!("expected Event::Fill, got {other:?}"),
    }
    // [3] is the OrderFilled wrap carrying the same fill for the OMS FSM.
    match &got[3] {
        Event::OrderFilled(f) => {
            assert_eq!(f.order_client_id, key("c-1"));
            assert_eq!(f.fill.symbol.as_str(), "EURUSD");
            assert_eq!(f.fill.side, 1);
            assert_eq!(f.fill.last_qty, 1000.0); // 100_000 centi / 100
            assert_eq!(f.fill.last_price, FAKE_FILL_PRICE);
        }
        other => panic!("expected OrderFilled, got {other:?}"),
    }

    server.assert_saw(&["NEW_ORDER_REQ"]);

    // F3 fix 2: the ORDER_FILLED is a DEFINITELY-TERMINAL event, so the order client id→orderId entry the
    // ORDER_ACCEPTED inserted is now PRUNED (it would otherwise linger forever and make every
    // reconnect's reconcile gap-diff warn for this historically-completed order client id). Map resolution for
    // a still-LIVE order — the path cancel/modify need — is covered by
    // `connection_reconnect.rs::reconcile_rebuilds_order_client_id_order_map_on_reconnect` (a real CANCEL_ORDER_REQ
    // resolves off the map) and `terminal_fill_prunes_order_client_id_from_map` below.
    assert_eq!(
        exec.venue_order_id(&"c-1".into()),
        None,
        "a full fill must prune the order client id from the map"
    );
}

/// F3 fix 2 (dedicated): a filled order's order client id must be pruned from the order client id→orderId map on the
/// terminal `ORDER_FILLED` — so a later reconnect's reconcile gap-diff no longer warns for it (the
/// map used to accumulate every order client id forever, spamming a "possible gap fill/cancel" warn for every
/// historically-completed order on every reconnect). Submits a market order, waits for the whole
/// Submitted→Accepted→Filled sequence, then asserts the map no longer resolves the order client id.
#[test]
fn terminal_fill_prunes_order_client_id_from_map() {
    let server = FakeCtrader::start_scripted();
    let config = ConnectionConfig::for_test(server.addr(), "cid", "secret", "token");
    let (events, mut ingest) = event_channel(64);
    let handle =
        connect_and_auth_execution(config, Arc::new(NoopSink), events.clone()).expect("auth ok");
    let mut exec =
        test_support::execution_with_no_halt(handle, events, &std::env::temp_dir(), module_path!());

    exec.submit(&market_buy("prune-1"), &table()).unwrap();

    // Wait for the terminal fill to land (Submitted + Accepted + Filled) before asserting on the
    // map — the ACCEPTED inserts the order client id, the terminal FILLED prunes it.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_fill = false;
    while !saw_fill && Instant::now() < deadline {
        for e in drain!(ingest) {
            if let Event::OrderFilled(f) = e
                && f.order_client_id == key("prune-1")
            {
                saw_fill = true;
            }
        }
        if !saw_fill {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(saw_fill, "expected the market order to fill");

    assert_eq!(
        exec.venue_order_id(&"prune-1".into()),
        None,
        "the terminal fill must prune the order client id so reconnect gap-diff does not warn for it"
    );
}
