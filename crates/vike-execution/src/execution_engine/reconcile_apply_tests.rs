//! The reconcile surface: the local view a diff reads, orders re-registered from venue reports, adopted fills.

use super::*;
use crate::bus::EventHandler;
use vike_model::events::OrderFilled;
use vike_order_sessions::OrderSessions;

/// `local_view()` must report the registered order client id, the folded trade_id, and the net position
/// after one submit+fill — the owned read `recon::diff` consumes across the reconcile driver's
/// thread boundary.
#[test]
fn local_view_reports_order_fill_and_position() {
    let mut engine_under_test = engine();
    let mut outbox = EventBusOutbox::default();

    let req = OrderRequest {
        order_client_id: key("c1"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        timestamp: 1,
        ..Default::default()
    };
    engine_under_test.submit_order(&req, 1, &mut outbox);
    assert!(
        engine_under_test.registry.contains_key(&key("c1")),
        "submit registers the order client id"
    );

    let fill = FillEvent {
        trade_id: "t1".into(),
        order_client_id: key("c1"),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: Some(100.0),
        position_side: vike_model::events::PositionSide::Both,
    };
    // Real venue adapters emit both the bare fold lane and the FSM wrap for one fill (see
    // price_board_wiring.rs's comment on the same idiom).
    engine_under_test.on_event(&Event::Fill(fill.clone()), &mut outbox);
    engine_under_test.on_event(
        &Event::OrderFilled(OrderFilled { order_client_id: key("c1"), fill, timestamp: 1 }),
        &mut outbox,
    );

    let owned = engine_under_test.local_view();
    assert_eq!(owned.venue, "sim");
    assert!(owned.orders.contains_key(&key("c1")), "order client id present in orders");
    assert!(owned.seen_trade_ids.contains("t1"), "trade_id present in seen set");
    assert_eq!(
        owned.positions.get(&("BTCUSDT".to_string(), vike_model::events::PositionSide::Both)),
        Some(&1.0),
        "net position folded"
    );

    // as_view borrows the same content back out as a ReconcileLocalView.
    let view = owned.as_view();
    assert_eq!(view.venue, "sim");
    assert!(view.orders.contains_key(&key("c1")));
    assert!(view.seen_trade_ids.contains("t1"));
    assert_eq!(
        view.positions.get(&("BTCUSDT".to_string(), vike_model::events::PositionSide::Both)),
        Some(&1.0)
    );
}

fn order_report(
    order_client_id: &str,
    status: OrderStatus,
    filled: f64,
) -> vike_model::OrderStatusReport {
    vike_model::OrderStatusReport {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        venue_order_id: "v7".into(),
        order_client_id: Some(key(order_client_id)),
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 2.0,
        filled_qty: filled,
        average_price: if filled > 0.0 { 100.0 } else { 0.0 },
        status,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    }
}

/// Whether `outbox` holds an `OrderModifyRejected` that says the order's lifetime is the reason.
fn refused_over_its_lifetime(outbox: &EventBusOutbox) -> bool {
    outbox.0.iter().any(|event| {
        matches!(event, Event::OrderModifyRejected(r)
            if crate::testing::said(r.error.map(vike_errors::NestedError::written).as_ref(), "").contains("lifetime"))
    })
}

/// **An order rebuilt from a venue report has no lifetime anybody knows** (a report carries none), and the
/// registry's default `gtc` is no knowledge. A venue whose modify sends the lifetime again would change it in silence,
/// so that modify is REFUSED by name with nothing sent; a venue whose modify leaves the lifetime alone takes it as
/// it always did. Unknown venue strings are refused: nobody has read their modify.
#[test]
fn a_modify_of_an_order_rebuilt_from_a_report_is_refused_where_the_venue_resends_its_lifetime() {
    for (venue, sent) in [
        (Venue::Oanda, false),
        (Venue::Ibkr, false),
        (Venue::Hyperliquid, false),
        (Venue::Binance, false),
        (Venue::Deribit, false),
        (Venue::Bybit, true),
        (Venue::Okx, true),
        (Venue::Sim, false),
    ] {
        let mut engine = crate::testing::engine_on(
            venue,
            "BTCUSDT",
            RecordingClient::<OrderSessions>::default(),
        );
        assert_eq!(
            engine.reregister_orders(&[order_report("lost", OrderStatus::Accepted, 0.0)]),
            1
        );
        let mut outbox = EventBusOutbox::default();
        engine.modify_order(key("lost"), None, Some(99.0), 5, &mut outbox);
        assert_eq!(!engine.client.modifies.is_empty(), sent, "{venue}: {:?}", outbox.0);
        assert_eq!(refused_over_its_lifetime(&outbox), !sent, "{venue}: {:?}", outbox.0);
    }
}

/// A cancel-then-new modify PLACES the order again on every venue, so the unknown lifetime is refused on all of them.
#[test]
fn a_replacement_of_an_order_rebuilt_from_a_report_is_refused_on_every_venue() {
    for venue in [Venue::Oanda, Venue::Bybit] {
        let mut engine = crate::testing::engine_on(
            venue,
            "BTCUSDT",
            RecordingClient::<OrderSessions>::default(),
        );
        engine.reregister_orders(&[order_report("lost", OrderStatus::Accepted, 0.0)]);
        let mut outbox = EventBusOutbox::default();
        let plan = engine.plan_replacement(key("lost"), None, Some(99.0), None, 5, &mut outbox);
        assert!(plan.is_none(), "{venue}: {plan:?}");
        assert!(refused_over_its_lifetime(&outbox), "{venue}: {:?}", outbox.0);
    }
}

/// PRESERVE: once the lifetime is known (`vike-core`'s restore clears the flag), and for an order placed through the
/// engine, the modify goes out on the same venue.
#[test]
fn a_modify_of_an_order_whose_lifetime_is_known_is_sent() {
    let mut engine = crate::testing::engine_on(
        Venue::Oanda,
        "BTCUSDT",
        RecordingClient::<OrderSessions>::default(),
    );
    engine.reregister_orders(&[order_report("lost", OrderStatus::Accepted, 0.0)]);
    engine.registry.get_mut(&key("lost")).unwrap().lifetime_unknown = false;
    let mut outbox = EventBusOutbox::default();
    engine.modify_order(key("lost"), None, Some(99.0), 5, &mut outbox);
    assert_eq!(engine.client.modifies.len(), 1, "{:?}", outbox.0);
    assert!(!refused_over_its_lifetime(&outbox), "{:?}", outbox.0);
}

/// A fill row `id` of `qty`, naming its order by `order_client_id`, or by the venue order id `v7` when `order_client_id` is `None`.
fn fill_row(id: &str, order_client_id: Option<&str>, qty: f64) -> vike_model::FillReport {
    vike_model::FillReport {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        trade_id: vike_model::events::TradeId::new(id).unwrap(),
        venue_order_id: "v7".into(),
        order_client_id: order_client_id.map(key),
        side: 1,
        last_qty: qty,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: vike_model::events::LiquiditySide::Maker,
        timestamp: 5,
    }
}

/// `mark_adopted_fills`' judgement, read off the FSM's dedup set: the rows an adopted report holds are marked, by order client id
/// or by venue order id; another order's are not; and a report that lags its own rows marks none of them, because a
/// fill marked but not in the report would never be counted.
#[test]
fn only_the_fills_inside_an_adopted_report_are_marked() {
    let seen = |report: vike_model::OrderStatusReport, fills: &[vike_model::FillReport]| {
        let mut engine_under_test = engine();
        engine_under_test.mark_adopted_fills(&[report], fills);
        // the account's ledger is empty, so the FSM set is all of its difference
        engine_under_test.snapshot_state().fsm_only_trade_ids
    };
    let held = || order_report("a", OrderStatus::PartiallyFilled, 0.5);
    assert_eq!(seen(held(), &[fill_row("e1", Some("a"), 0.5)]), ["e1"]);
    assert_eq!(seen(held(), &[fill_row("e1", None, 0.2)]), ["e1"], "joined by the venue order id");
    assert!(seen(held(), &[fill_row("e1", Some("b"), 0.2)]).is_empty(), "another order's row");
    assert!(
        seen(held(), &[fill_row("e1", Some("a"), 0.5), fill_row("e2", Some("a"), 0.2)]).is_empty(),
        "the rows exceed the report"
    );
    let no_venue_id = vike_model::OrderStatusReport { venue_order_id: "".into(), ..held() };
    let bare = vike_model::FillReport { venue_order_id: "".into(), ..fill_row("e1", None, 0.2) };
    assert!(seen(no_venue_id, &[bare]).is_empty(), "two empty ids join nothing");
}

/// Order-loss recovery (recon JournalDivergence confirm): `reregister_orders` INSERT-ONLY re-seeds
/// a lost order from its venue report (status/filled/venue_id restored, `created_ms: None` adopted),
/// never clobbers an order client id already present, and skips reports with no order_client_id.
#[test]
fn reregister_orders_reseeds_lost_order_insert_only() {
    let mut engine_under_test = engine();

    // an order local already knows must NOT be clobbered by a re-register.
    let mut outbox = EventBusOutbox::default();
    let req = OrderRequest {
        order_client_id: key("keep"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    };
    engine_under_test.submit_order(&req, 1, &mut outbox);
    let keep_before = engine_under_test.registry.get(&key("keep")).cloned().unwrap();

    // one lost order to recover + one no-order-client-id report (skipped) + the already-known "keep".
    let no_order_client_id = vike_model::OrderStatusReport {
        order_client_id: None,
        ..order_report("x", OrderStatus::Accepted, 0.0)
    };
    let n = engine_under_test.reregister_orders(&[
        order_report("lost", OrderStatus::PartiallyFilled, 0.5),
        no_order_client_id,
        order_report("keep", OrderStatus::Canceled, 0.0), // already known → must be left untouched
    ]);
    assert_eq!(n, 1, "only the genuinely-lost order is re-registered");

    let lost = engine_under_test.registry.get(&key("lost")).expect("lost order re-registered");
    assert_eq!(lost.status, OrderStatus::PartiallyFilled, "status reconstructed from the report");
    assert_eq!(lost.filled_qty, 0.5);
    assert_eq!(lost.average_fill_price, 100.0);
    assert_eq!(lost.venue_order_id.as_ref().map(|v| v.as_str()), Some("v7"));
    assert_eq!(lost.created_ms, None, "adopted order is never swept by the stuck watchdog");

    assert_eq!(
        engine_under_test.registry.get(&key("keep")),
        Some(&keep_before),
        "existing order untouched"
    );
    assert!(
        !engine_under_test.registry.contains_key(&key("x")),
        "a no-order-client-id report is skipped"
    );

    // idempotent: a second pass with the same lost report (now present) re-registers nothing.
    assert_eq!(
        engine_under_test.reregister_orders(&[order_report("lost", OrderStatus::Filled, 2.0)]),
        0
    );
    assert_eq!(
        engine_under_test.registry.get(&key("lost")).unwrap().status,
        OrderStatus::PartiallyFilled,
        "not clobbered"
    );
}

/// A lost STOP re-registered from a report that states its terms rests at its trigger again (and a trailing
/// order with its distance), not at no price: the terms ride `OrderRecord::from_status_report`.
#[test]
fn reregister_orders_rebuilds_a_stop_with_its_trigger() {
    let mut engine_under_test = engine();
    let stop = vike_model::OrderStatusReport {
        side: -1,
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(95.0),
        ..order_report("stop", OrderStatus::Accepted, 0.0)
    };
    let trailing = vike_model::OrderStatusReport {
        venue_order_id: "v8".into(),
        order_type: vike_model::OrderType::Trailing,
        trigger_price: Some(110.0),
        trail_percent: Some(1.5),
        ..order_report("trail", OrderStatus::Accepted, 0.0)
    };
    assert_eq!(engine_under_test.reregister_orders(&[stop, trailing]), 2);
    let stop = &engine_under_test.registry.get(&key("stop")).expect("re-registered").request;
    assert_eq!((stop.order_type.clone(), stop.side), (vike_model::OrderType::Stop, -1));
    assert_eq!((stop.price, stop.trigger_price), (None, Some(95.0)), "it rests at its trigger");
    let trail = &engine_under_test.registry.get(&key("trail")).expect("re-registered").request;
    assert_eq!(
        (trail.trigger_price, trail.trail, trail.trail_percent),
        (Some(110.0), None, Some(1.5))
    );
}
