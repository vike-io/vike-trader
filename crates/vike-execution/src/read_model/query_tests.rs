use super::*;
use vike_model::{OrderStatus, TradingState};

fn ov(order_client_id: &str, symbol: &str, status: OrderStatus) -> OrderView {
    OrderView {
        data_delay: None,
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        venue: vike_model::Venue::Sim.into(),
        account: None,
        symbol: symbol.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1.0),
        trigger_price: None,
        status,
        venue_order_id: None,
        filled_qty: 0.0,
        average_fill_price: 0.0,
        pending_price: None,
        trail: None,
        limit_offset: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        release: None,
        display_quantity: None,
        error: None,
        reduce_only: false,
        mount: None,
    }
}

fn snap() -> CoreSnapshot {
    let mut s = CoreSnapshot::empty("sim", "BTCUSDT", vike_order_sessions::test_support::table());
    s.orders = vec![
        ov("a", "BTCUSDT", OrderStatus::Accepted).into(),
        ov("b", "ETHUSDT", OrderStatus::Filled).into(),
    ];
    s.positions = vec![PositionView {
        venue: "sim".into(),
        symbol: "BTCUSDT".into(),
        position_side: vike_model::events::PositionSide::Both,
        size: 2.0,
        average_price: 100.0,
        unrealized: 0.0,
        mark_source: None,
        leverage: 0.0,
        liquidation_price: 0.0,
        margin_mode: vike_model::MarginMode::Cross,
        isolated_margin: None,
        shares: Vec::new(),
        lot: None,
    }];
    s.marks = vec![("sim".into(), "BTCUSDT".into(), 101.0)];
    s.portfolio.equity_total = 1234.0;
    s.trading_state = TradingState::Halted;
    s
}

#[test]
fn accessors_read_the_existing_vecs() {
    let s = snap();
    assert_eq!(s.orders_for("BTCUSDT").count(), 1);
    assert_eq!(s.order("b").unwrap().symbol, "ETHUSDT");
    assert!(s.open_order("a").is_some(), "Accepted is non-terminal");
    assert!(s.open_order("b").is_none(), "Filled is terminal");
    assert!(s.order("never-keyed").is_none(), "a text the table holds no key for names no order");
    assert_eq!(s.position("sim", "BTCUSDT").unwrap().size, 2.0);
    assert!(s.position("sim", "NOPE").is_none());
    assert_eq!(s.last_mark("sim", "BTCUSDT"), Some(101.0));
    assert_eq!(s.last_mark("sim", "NOPE"), None);
    assert_eq!(s.equity(), 1234.0);
    assert_eq!(s.trading_state(), TradingState::Halted);
}
