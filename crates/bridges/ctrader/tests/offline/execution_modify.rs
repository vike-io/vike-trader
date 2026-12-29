//! The cTrader MODIFY path end to end, against the in-process fake server: a resting limit order is placed,
//! `ExecutionClient::modify` writes a real `AMEND_ORDER_REQ`, and every way the venue can answer comes back as
//! exactly the event the engine needs.
//!
//! * `ORDER_REPLACED` -> `OrderModified` carrying the confirmed quantity and price (the proof the request
//!   reached the wire with the right volume in centi-units and the snapped price);
//! * an `ERROR_RES` echoing the request -> a NON-terminal `OrderModifyRejected`. It used to be a TERMINAL
//!   `OrderRejected` of an order that is still working: the verb is not in an `ERROR_RES`, and the request's
//!   `clientMsgId` was the bare order client id, the same as a submit's;
//! * an `ORDER_ERROR_EVENT` naming the order -> `OrderModifyRejected`, where it used to read as a CANCEL
//!   rejection.
//!
//! The venue's own behaviour (does a real demo account replace a resting order the way the fake does) is a live
//! proof, not this file's.

use std::sync::Arc;
use std::time::Duration;

use vike_ctrader::transport::connection::{ConnectionConfig, connect_and_auth_execution};
use vike_execution::{ExecutionClient, event_channel};
use vike_model::OrderRequest;
use vike_model::events::Event;
use vike_order_sessions::test_support::{key, table};

use vike_ctrader::drain;
use vike_ctrader::test_support::{
    self, FAKE_ORDER_ID, FakeCtrader, ModifyReply, NoopSink, collect,
};

/// The venue's own refusal of a request, in its `code: description`.
fn venue_said(words: &str) -> Option<vike_errors::ErrorCode> {
    vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said { words: words.into() }.checked_error()
}

fn resting_limit(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Ctrader,
        symbol: "EURUSD".into(),
        side: 1,
        qty: 1000.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1.10),
        ..Default::default()
    }
}

/// A started exec client with `order_client_id` resting at the fake (submitted + accepted, the Submitted/Accepted pair read).
fn with_resting_order(
    reply: ModifyReply,
    order_client_id: &str,
) -> (
    FakeCtrader,
    vike_ctrader::execution::ExecutionClientCtrader,
    tokio::sync::mpsc::Receiver<vike_execution::Ingest>,
    OrderRequest,
) {
    let server = FakeCtrader::start_resting_modifies(reply);
    let config = ConnectionConfig::for_test(server.addr(), "cid", "secret", "token");
    let (events, mut ingest) = event_channel(64);
    let handle =
        connect_and_auth_execution(config, Arc::new(NoopSink), events.clone()).expect("auth ok");
    let mut exec =
        test_support::execution_with_no_halt(handle, events, &std::env::temp_dir(), module_path!());
    let order = resting_limit(order_client_id);
    exec.submit(&order, &table()).unwrap();
    let got = collect(&mut ingest, 2);
    assert!(matches!(got[0], Event::OrderSubmitted(_)), "{got:?}");
    assert!(matches!(got[1], Event::OrderAccepted(_)), "{got:?}");
    assert_eq!(
        exec.venue_order_id(&order_client_id.into()),
        Some(FAKE_ORDER_ID),
        "the modify resolves off this map"
    );
    (server, exec, ingest, order)
}

#[test]
fn a_modify_reaches_the_wire_and_the_replaced_event_becomes_order_modified() {
    let (server, mut exec, mut ingest, order) =
        with_resting_order(ModifyReply::Replaced, "c-modify");

    // 2000 units -> volume 200_000 centi-units on the wire; the noisy price is snapped to the 5 digits.
    let noisy = f64::from_bits(1.1234_f64.to_bits() + 1);
    exec.modify(&order, &table(), Some(2000.0), Some(noisy)).unwrap();

    let got = collect(&mut ingest, 1);
    match got.as_slice() {
        [Event::OrderModified(m)] => {
            assert_eq!(m.order_client_id, key("c-modify"));
            assert_eq!(
                m.venue_order_id.as_ref().map(|v| v.as_str()),
                Some(FAKE_ORDER_ID.to_string().as_str())
            );
            assert_eq!(
                m.new_qty,
                Some(2000.0),
                "volume 200_000 centi-units came back as 2000 units"
            );
            assert_eq!(m.new_price, Some(1.1234), "the wire price is the snapped decimal");
        }
        other => panic!("expected exactly one OrderModified, got {other:?}"),
    }
    server.assert_saw(&["NEW_ORDER_REQ", "AMEND_ORDER_REQ"]);
}

#[test]
fn a_venue_error_res_on_a_modify_refuses_the_modify_and_never_terminalizes_the_order() {
    let (server, mut exec, mut ingest, order) = with_resting_order(ModifyReply::ErrorRes, "c-err");

    exec.modify(&order, &table(), None, Some(1.2)).unwrap();
    let got = collect(&mut ingest, 1);
    // give a (wrong) terminal reject the time it would need to arrive
    std::thread::sleep(Duration::from_millis(300));
    let late = drain!(ingest);
    match got.as_slice() {
        [Event::OrderModifyRejected(r)] => {
            assert_eq!(
                r.order_client_id,
                key("c-err"),
                "the order client id, not the wire's modify-prefixed id"
            );
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                venue_said("INVALID_REQUEST: modify refused by the scripted venue"),
                "the venue's refusal (order.venue_refused)"
            );
        }
        other => panic!("expected exactly one OrderModifyRejected, got {other:?}"),
    }
    assert!(
        !late.iter().any(|e| matches!(e, Event::OrderRejected(_) | Event::OrderCancelRejected(_))),
        "a refused modify must be neither a terminal reject nor a cancel reject: {late:?}"
    );
    server.assert_saw(&["NEW_ORDER_REQ", "AMEND_ORDER_REQ"]);
}

#[test]
fn an_order_error_event_on_a_modify_is_a_modify_rejection_not_a_cancel_rejection() {
    let (_server, mut exec, mut ingest, order) =
        with_resting_order(ModifyReply::OrderError, "c-bad");

    exec.modify(&order, &table(), Some(2000.0), None).unwrap();
    let got = collect(&mut ingest, 1);
    std::thread::sleep(Duration::from_millis(300));
    let late = drain!(ingest);
    match got.as_slice() {
        [Event::OrderModifyRejected(r)] => {
            assert_eq!(r.order_client_id, key("c-bad"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                venue_said("TRADING_BAD_VOLUME: volume is off the symbol's grid"),
                "the venue's refusal (order.venue_refused)"
            );
        }
        other => panic!("expected exactly one OrderModifyRejected, got {other:?}"),
    }
    assert!(
        !late.iter().any(|e| matches!(e, Event::OrderCancelRejected(_) | Event::OrderRejected(_))),
        "{late:?}"
    );
}
