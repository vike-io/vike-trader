//! A modify OKX accepted and then FAILED keeps the order's OLD terms (offline).
//!
//! `amend-order`'s `sCode` 0 is only "request accepted", and `VenueRestOkx::modify_order` folds it as an
//! `OrderModified` of the new terms. OKX documents that the modify can still fail after it: the `orders`
//! push then carries `amendResult` `-1` (the orders channel's field table). The mapper ignored the field,
//! so the engine held the new price and size while the venue kept the old ones. No failed modify has been
//! captured: the frame is the captured `live` row of `tests/fixtures/orders_channel/limit_fine_tick_live.json`
//! with the documented fields set (its `code` and `msg` are placeholders, not measured words).

use serde_json::Value;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_execution::testing::{RecordingClient, fold};
use vike_execution::{Account, BalanceMode, Engine};
use vike_model::Venue;
use vike_model::events::{Event, OrderModified};
use vike_model::{OrderRecord, OrderRequest, OrderStatus, OrderType, RiskLimits};
use vike_okx::execution::event_mapper::{map_okx_perp, map_okx_perp_by_instrument};
use vike_okx::refusals::RefusalOkxOrder;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, table};
use vike_risk::RiskGate;

const LIVE: &str = include_str!("../fixtures/orders_channel/limit_fine_tick_live.json");
const ORDER_CLIENT_ID: &str = "b98mk025511b";
const SYMBOL: &str = "BTC-USDT-SWAP";
/// BTC-USDT-SWAP's `ctVal`: the row's `sz` of 0.01 contracts is 0.0001 BTC.
const CT_VAL: f64 = 0.01;
/// The terms the captured row rests on.
const OLD_PRICE: f64 = 80925.93;
const OLD_QTY: f64 = 0.0001;
/// The terms of the modify whose REST success already folded.
const NEW_PRICE: f64 = 80900.0;
const NEW_QTY: f64 = 0.0002;
const VENUE_WORDS: &str = "Order modification failed.";

/// The captured `live` row with `fields` set (`None` removes the key).
fn push(fields: &[(&str, Option<&str>)]) -> Value {
    let mut frame: Value = serde_json::from_str(LIVE).expect("the capture is JSON");
    let row = frame["data"][0].as_object_mut().expect("one row");
    for (key, value) in fields {
        match value {
            Some(v) => row.insert((*key).to_string(), Value::String((*v).to_string())),
            None => row.remove(*key),
        };
    }
    frame
}

fn failed_modify() -> Value {
    push(&[("amendResult", Some("-1")), ("code", Some("1")), ("msg", Some(VENUE_WORDS))])
}

/// An engine holding the captured order, then the modify's REST success folded (what
/// `VenueRestOkx::modify_order` returns on `sCode` 0).
fn engine_after_the_modify_ack() -> Engine<RecordingClient<OrderSessions>> {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Okx, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Okx,
        SYMBOL,
    );
    // the engine reads keys in the table the mappers key in
    engine.share_sessions(table());
    let mut order = OrderRecord::new(OrderRequest {
        order_client_id: key(ORDER_CLIENT_ID),
        venue: vike_model::Venue::Okx,
        symbol: SYMBOL.into(),
        side: 1,
        qty: OLD_QTY,
        price: Some(OLD_PRICE),
        order_type: OrderType::Limit,
        ..Default::default()
    });
    order.status = OrderStatus::Accepted;
    engine.registry.insert(key(ORDER_CLIENT_ID), order);
    fold(
        &mut engine,
        &[Event::OrderModified(OrderModified {
            order_client_id: key(ORDER_CLIENT_ID),
            venue_order_id: Some("4048466779407560705".into()),
            new_qty: Some(NEW_QTY),
            new_price: Some(NEW_PRICE),
            new_trigger_price: None,
            timestamp: 1_793_156_112_200,
        })],
    );
    engine
}

fn terms(engine: &Engine<RecordingClient<OrderSessions>>) -> (OrderStatus, f64, Option<f64>) {
    let order = &engine.registry[&key(ORDER_CLIENT_ID)];
    (order.status, order.request.qty, order.request.price)
}

#[test]
fn a_failed_modify_puts_the_old_terms_back_and_says_why_in_the_venues_words() {
    let events = map_okx_perp(&failed_modify(), vike_model::Venue::Okx, SYMBOL, CT_VAL, &table());
    let [Event::OrderModified(restore), Event::OrderModifyRejected(refusal)] = events.as_slice()
    else {
        panic!("a restore of the venue's terms, then the refusal: {events:?}");
    };
    assert_eq!(restore.order_client_id, key(ORDER_CLIENT_ID));
    assert_eq!(restore.new_price, Some(OLD_PRICE));
    let qty = restore.new_qty.expect("the row states its size");
    assert!((qty - OLD_QTY).abs() < 1e-12, "0.01 contracts x ctVal: {qty}");
    assert_eq!(restore.venue_order_id, None);
    let said = RefusalBridgeCoreOrder::Said { words: VENUE_WORDS.to_string() };
    assert_eq!(
        (refusal.order_client_id, refusal.error.map(vike_errors::NestedError::written)),
        (key(ORDER_CLIENT_ID), said.checked_error()),
        "the venue's words"
    );

    let mut engine = engine_after_the_modify_ack();
    assert_eq!(terms(&engine), (OrderStatus::Accepted, NEW_QTY, Some(NEW_PRICE)));
    fold(&mut engine, &events);
    let (status, qty, price) = terms(&engine);
    assert_eq!(
        (status, price),
        (OrderStatus::Accepted, Some(OLD_PRICE)),
        "still live, at the old price"
    );
    assert!((qty - OLD_QTY).abs() < 1e-12, "the old size: {qty}");
    assert_eq!(
        engine.rejection(&key(ORDER_CLIENT_ID)).map(vike_errors::KeptError::code),
        refusal.error.map(vike_errors::NestedError::written)
    );
}

#[test]
fn a_failed_modify_with_no_message_is_refused_in_our_words() {
    let events = map_okx_perp(
        &push(&[("amendResult", Some("-1"))]),
        vike_model::Venue::Okx,
        SYMBOL,
        CT_VAL,
        &table(),
    );
    let Some(Event::OrderModifyRejected(refusal)) = events.last() else {
        panic!("the refusal goes last: {events:?}");
    };
    assert_eq!(
        refusal.error.map(vike_errors::NestedError::written),
        RefusalOkxOrder::ModifyFailed.checked_error()
    );
}

/// A size whose `ctVal` cannot be read is left out of the restore; the price and the refusal still go.
#[test]
fn a_failed_modify_of_an_unsized_instrument_restores_the_price_alone() {
    let events = map_okx_perp_by_instrument(
        &failed_modify(),
        vike_model::Venue::Okx,
        SYMBOL,
        |_| None,
        &table(),
    );
    let [Event::OrderModified(restore), Event::OrderModifyRejected(_)] = events.as_slice() else {
        panic!("a restore, then the refusal: {events:?}");
    };
    assert_eq!((restore.new_qty, restore.new_price), (None, Some(OLD_PRICE)));
}

/// The fast path: an absent, empty or `0` `amendResult` (a successful modify's push states the NEW terms)
/// maps exactly as the captured row does, and the terms the REST success folded stand.
#[test]
fn a_modify_result_that_is_absent_empty_or_zero_maps_as_it_always_did() {
    let captured = map_okx_perp(&push(&[]), vike_model::Venue::Okx, SYMBOL, CT_VAL, &table());
    assert!(matches!(captured.as_slice(), [Event::OrderAccepted(_)]), "{captured:?}");
    for modify_result in [None, Some(""), Some("0")] {
        let frame =
            push(&[("amendResult", modify_result), ("px", Some("80900")), ("sz", Some("0.02"))]);
        let events = map_okx_perp(&frame, vike_model::Venue::Okx, SYMBOL, CT_VAL, &table());
        assert_eq!(events, captured, "amendResult {modify_result:?}");
        let mut engine = engine_after_the_modify_ack();
        fold(&mut engine, &events);
        assert_eq!(terms(&engine), (OrderStatus::Accepted, NEW_QTY, Some(NEW_PRICE)));
    }
}

/// Every captured `orders` push carries `amendResult` `""`: each still decodes as it did without the field.
#[test]
fn every_captured_orders_push_decodes_as_it_did_without_the_field() {
    let captures = [
        include_str!("../fixtures/orders_channel/limit_fine_tick_live.json"),
        include_str!("../fixtures/orders_channel/market_buy_live.json"),
        include_str!("../fixtures/orders_channel/market_buy_filled.json"),
        include_str!("../fixtures/orders_channel/market_reduce_only_sell_live.json"),
        include_str!("../fixtures/algo/ws_orders_child_live.json"),
        include_str!("../fixtures/algo/ws_orders_child_filled.json"),
        include_str!("../fixtures/algo/ws_orders_child_canceled.json"),
        include_str!("../fixtures/algo/ws_orders_ordinary_filled.json"),
    ];
    for capture in captures {
        let frame: Value = serde_json::from_str(capture).expect("the capture is JSON");
        let mut without = frame.clone();
        for row in without["data"].as_array_mut().expect("rows") {
            assert_eq!(row["amendResult"], "", "the capture states the field empty");
            row.as_object_mut().expect("a row").remove("amendResult");
        }
        let events = map_okx_perp(&frame, vike_model::Venue::Okx, SYMBOL, CT_VAL, &table());
        assert_eq!(
            events,
            map_okx_perp(&without, vike_model::Venue::Okx, SYMBOL, CT_VAL, &table())
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, Event::OrderModified(_) | Event::OrderModifyRejected(_))),
            "{events:?}"
        );
    }
}
