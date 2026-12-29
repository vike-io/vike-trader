use super::*;
use vike_order_sessions::test_support::key;

#[test]
fn build_limit_buy_matches_literal() {
    let ticket =
        OrderEntryDispatchOrder::limit(vike_model::Venue::Binance, "BTCUSDT", 1, 0.5, 30_000.0);
    let req = build_order_request(&ticket, key("dom-7"));
    // Exactly what the inline `OrderRequest { .. }` literal produced at the DOM Place site.
    let expected = OrderRequest {
        order_client_id: key("dom-7"),
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 0.5,
        order_type: OrderType::Limit,
        price: Some(30_000.0),
        trigger_price: None,
        reduce_only: false,
        ..Default::default()
    };
    assert_eq!(req, expected);
}

#[test]
fn build_stop_matches_dom_place_shape() {
    // DOM Place with stop == true: order_type "stop", price None, trigger_price Some(price).
    let ticket =
        OrderEntryDispatchOrder::stop(vike_model::Venue::Okx, "BTC-USDT", -1, 2.0, 25_000.0);
    let req = build_order_request(&ticket, key("dom-9"));
    assert_eq!(req.order_type, OrderType::Stop);
    assert_eq!(req.price, None);
    assert_eq!(req.trigger_price, Some(25_000.0));
    assert_eq!(req.side, -1);
    assert_eq!(req.venue, vike_model::Venue::Okx);
}

#[test]
fn build_reduce_only_flag_carried() {
    let ticket = OrderEntryDispatchOrder {
        reduce_only: true,
        ..OrderEntryDispatchOrder::limit(vike_model::Venue::Bybit, "ETHUSDT", -1, 1.0, 2000.0)
    };
    let req = build_order_request(&ticket, key("dom-1"));
    assert!(req.reduce_only);
}

#[test]
fn build_options_ticket_shape() {
    // Mirrors the options confirm-ticket site: venue "deribit", limit, price Some, no trigger.
    let ticket = OrderEntryDispatchOrder::limit(
        vike_model::Venue::Deribit,
        "BTC-28MAR25-100000-C",
        1,
        3.0,
        0.045,
    );
    let req = build_order_request(&ticket, key("opt-4"));
    let expected = OrderRequest {
        order_client_id: key("opt-4"),
        venue: vike_model::Venue::Deribit,
        symbol: "BTC-28MAR25-100000-C".into(),
        side: 1,
        qty: 3.0,
        order_type: OrderType::Limit,
        price: Some(0.045),
        ..Default::default()
    };
    assert_eq!(req, expected);
}

/// Every ticket constructor builds one of the kinds the form offers, and the form offers exactly
/// limit, market and stop — the three the deleted ticket-local `OrderKind` spelled.
#[test]
fn every_ticket_constructor_builds_an_offered_order_type() {
    assert_eq!(TICKET_ORDER_TYPES, &[OrderType::Limit, OrderType::Market, OrderType::Stop]);
    for ticket in [
        OrderEntryDispatchOrder::limit(vike_model::Venue::Binance, "BTCUSDT", 1, 1.0, 100.0),
        OrderEntryDispatchOrder::market(vike_model::Venue::Binance, "BTCUSDT", 1, 1.0),
        OrderEntryDispatchOrder::stop(vike_model::Venue::Binance, "BTCUSDT", 1, 1.0, 90.0),
    ] {
        assert!(TICKET_ORDER_TYPES.contains(&ticket.order_type), "{ticket:?}");
        let req = build_order_request(&ticket, key("c"));
        assert_eq!(req.order_type, ticket.order_type, "the request carries the ticket's kind");
    }
}
