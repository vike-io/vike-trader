//! The published orders: the account each names, a refusal's reason, a refused modify's reason, a modify in flight.

use super::*;

/// Every order names the account whose book it rests in: none for the default account, the label
/// for a labelled one. Otherwise a two-account venue's ladders would mix (Trade window spec §4.3).
#[test]
fn an_order_names_the_account_its_engine_holds() {
    let req = vike_model::OrderRequest {
        order_client_id: key("c-1"),
        venue: vike_model::Venue::Binance,
        symbol: "BTC".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(99.0),
        ..Default::default()
    };
    let mut e = engine_with_position();
    e.submit_order(&req, 0, &mut vike_execution::EventBusOutbox::default());
    assert_eq!(build_snap(&e, 1_000.0).orders[0].account, None, "the default account names none");
    e.route_key = vike_execution::testing::account_key("binance#SUB");
    let snap = build_snap(&e, 1_000.0);
    assert_eq!(snap.orders[0].account.as_ref().map(ToString::to_string).as_deref(), Some("SUB"));
}

/// A refused order publishes WHY it was refused (`OrderView::error`): the error its `OrderRejected` carried. Every
/// other order, and a refusal that carried no error, publishes `None`.
#[test]
fn a_rejected_order_publishes_the_error_its_rejection_carried() {
    use vike_execution::EventHandler;
    use vike_model::events::{Event, OrderRejected};
    let req = |order_client_id: &str| vike_model::OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Binance,
        symbol: "BTC".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(99.0),
        ..Default::default()
    };
    let mut e = engine_with_position();
    let mut outbox = vike_execution::EventBusOutbox::default();
    for order_client_id in ["c-ok", "c-bad", "c-mute"] {
        e.submit_order(&req(order_client_id), 0, &mut outbox);
    }
    let refusal = vike_errors::ErrorCode::of(vike_errors::ErrorId(1), []);
    let reject = |order_client_id: &str, error: Option<vike_errors::ErrorCode>| {
        Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: key(order_client_id),
            timestamp: 1,
            error: error.map(vike_errors::NestedError::new),
        })
    };
    e.on_event(&reject("c-bad", Some(refusal)), &mut outbox);
    e.on_event(&reject("c-mute", None), &mut outbox);

    let snap = build_snap(&e, 1_000.0);
    let row = |order_client_id: &str| {
        let o = snap.orders.iter().find(|o| o.order_client_id == key(order_client_id)).unwrap();
        o.error.as_ref().map(|kept| kept.code())
    };
    assert_eq!(row("c-bad"), Some(refusal));
    assert_eq!(row("c-mute"), None, "a refusal with no error publishes none");
    assert_eq!(row("c-ok"), None, "an order that was not refused has none");
}

/// A LIVE order whose modify was refused publishes that reason too (`order ls` REASON), and the
/// order stays live with its terms; an order that was never refused still has none.
#[test]
fn a_live_order_publishes_the_reason_its_modify_was_refused() {
    use vike_execution::EventHandler;
    use vike_model::events::{Event, OrderAccepted, OrderModifyRejected, OrderSubmitted};
    let req = |order_client_id: &str| vike_model::OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Binance,
        symbol: "BTC".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(99.0),
        ..Default::default()
    };
    let mut e = engine_with_position();
    let mut outbox = vike_execution::EventBusOutbox::default();
    for order_client_id in ["c-1", "c-2"] {
        e.submit_order(&req(order_client_id), 0, &mut outbox);
        e.on_event(
            &Event::OrderSubmitted(OrderSubmitted {
                order_client_id: key(order_client_id),
                timestamp: 1,
            }),
            &mut outbox,
        );
        e.on_event(
            &Event::OrderAccepted(OrderAccepted {
                order_client_id: key(order_client_id),
                venue_order_id: Some("v".into()),
                timestamp: 2,
            }),
            &mut outbox,
        );
    }
    e.on_event(
        &Event::OrderModifyRejected(OrderModifyRejected {
            order_client_id: key("c-1"),
            timestamp: 3,
            denial: Some(vike_model::RefusalOrderDenial::InsufficientMargin),
            error: Some(vike_errors::NestedError::new(
                vike_model::RefusalOrderDenial::InsufficientMargin.error_code(),
            )),
        }),
        &mut outbox,
    );

    let snap = build_snap(&e, 1_000.0);
    let find = |order_client_id: &str| {
        snap.orders.iter().find(|o| o.order_client_id == key(order_client_id)).unwrap()
    };
    assert_eq!(
        vike_execution::testing::said(
            find("c-1").error.as_ref().map(|kept| kept.code()).as_ref(),
            ""
        ),
        "insufficient-margin",
        "the refusal's error, in the words it always carried"
    );
    assert_eq!(find("c-1").status, vike_model::OrderStatus::Accepted, "non-terminal");
    assert_eq!(find("c-2").error, None);
}

/// A modify the node sent and the venue has not answered publishes its LIMIT price beside the order
/// (`OrderView::pending_price`, what the control door sizes a qty-only modify at), whichever surface
/// sent it; the answer clears it, and an order with no modify in flight publishes `None`.
#[test]
fn an_order_publishes_the_price_of_a_modify_in_flight() {
    use vike_execution::EventHandler;
    use vike_model::events::{Event, OrderAccepted, OrderModified, OrderSubmitted};
    let req = |order_client_id: &str| vike_model::OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Binance,
        symbol: "BTC".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(99.0),
        ..Default::default()
    };
    let mut e = engine_with_position();
    let mut outbox = vike_execution::EventBusOutbox::default();
    for order_client_id in ["c-1", "c-2"] {
        e.submit_order(&req(order_client_id), 0, &mut outbox);
        e.on_event(
            &Event::OrderSubmitted(OrderSubmitted {
                order_client_id: key(order_client_id),
                timestamp: 1,
            }),
            &mut outbox,
        );
        e.on_event(
            &Event::OrderAccepted(OrderAccepted {
                order_client_id: key(order_client_id),
                venue_order_id: Some("v".into()),
                timestamp: 2,
            }),
            &mut outbox,
        );
    }
    e.modify_order(&"c-1".into(), None, Some(120.0), 3, &mut outbox);

    let snap = build_snap(&e, 1_000.0);
    let find = |snap: &CoreSnapshot, order_client_id: &str| {
        snap.orders.iter().find(|o| o.order_client_id == key(order_client_id)).unwrap().clone()
    };
    assert_eq!(find(&snap, "c-1").pending_price, Some(120.0), "sent, not answered");
    assert_eq!(find(&snap, "c-1").price, Some(99.0), "the resting price has not moved yet");
    assert_eq!(find(&snap, "c-2").pending_price, None, "no modify in flight on the other order");

    e.on_event(
        &Event::OrderModified(OrderModified {
            order_client_id: key("c-1"),
            venue_order_id: None,
            new_qty: None,
            new_price: Some(120.0),
            new_trigger_price: None,
            timestamp: 4,
        }),
        &mut outbox,
    );
    let snap = build_snap(&e, 1_000.0);
    assert_eq!(find(&snap, "c-1").pending_price, None, "the venue answered");
    assert_eq!(find(&snap, "c-1").price, Some(120.0), "and the resting price moved");
}
