//! A full close of a position whose size carries float DUST goes out whole on its lot. A fill leaves a raw f64 sum
//! (`vike_model::money::fill`'s `compute_fill`): long 0.3, then 0.1 sold, is `0.19999999999999998`, and long 0.1, then
//! 0.2 bought, is `0.30000000000000004`; each close the core sizes from the book (a flatten, a margin-call liquidation,
//! a fired held stop capped to the book) asks for that. On a 0.1 lot it goes out as 0.2 or 0.3, the venue's whole
//! position: dust under or OVER the lots is no overshoot, and under a halt no trap
//! (`vike_risk::RiskGate::check`'s reduce-only lanes).

use super::*;
use vike_order_sessions::OrderSessions;

/// Long 0.3, then 0.1 sold: the size the book holds.
const DUST: f64 = 0.3 - 0.1;

/// Long 0.1, then 0.2 bought: the size the book holds, dust OVER its three lots.
const UP_DUST: f64 = 0.1 + 0.2;

/// A core on IG's `X` (it takes a reduce-only MARKET, and it holds a reduce-only stop in the core), long [`DUST`] at
/// 100 on a seed of 1, its gate on a 0.1 lot with `block_reduce_only_overshoot` on, as both shipped run profiles set
/// it.
fn dust_core() -> CoreThread<RecordingClient<OrderSessions>> {
    dust_core_of(DUST)
}

/// [`dust_core`], long `size`.
fn dust_core_of(size: f64) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = core_of(
        engine_on(Venue::Ig, "X", RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig { seed_cash: 1.0, ..CoreConfig::default() },
    );
    c.hot.engine.gate = RiskGate::new(RiskLimits {
        lot_size: Some(0.1),
        block_reduce_only_overshoot: true,
        ..RiskLimits::new()
    });
    c.hot.engine.account.positions.insert(
        (vike_model::InstrumentKey::new(Venue::Ig, "X"), vike_model::events::PositionSide::Both),
        vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() },
    );
    c
}

/// A reduce-only SELL of the book on `X`, of `order_type`.
fn close_of_the_book(order_type: vike_model::OrderType) -> OrderRequest {
    close_of(order_type, DUST)
}

/// [`close_of_the_book`] of a book long `size`.
fn close_of(order_type: vike_model::OrderType, size: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key("dust-close"),
        venue: Venue::Ig,
        symbol: "X".into(),
        side: -1,
        qty: size,
        order_type,
        reduce_only: true,
        ..Default::default()
    }
}

/// What reached the venue: each submission's `(side, qty, reduce_only)`.
fn sent(c: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<(i32, f64, bool)> {
    c.hot.engine.client.submissions.iter().map(|o| (o.side, o.qty, o.reduce_only)).collect()
}

/// The one close every path below sends: the venue's whole 0.2, reduce-only.
const WHOLE: (i32, f64, bool) = (-1, 0.2, true);

#[test]
fn a_reduce_only_submit_of_a_dusty_book_goes_out_whole() {
    assert_eq!(DUST, 0.19999999999999998, "the dust under test");
    let mut c = dust_core();
    c.apply_intent(
        OrderIntent::Submit(Box::new(close_of_the_book(vike_model::OrderType::Market))),
        0,
    );
    assert_eq!(sent(&c), vec![WHOLE], "{:?}", c.hot.recent);
}

#[test]
fn a_flatten_of_a_dusty_book_goes_out_whole() {
    let mut c = dust_core();
    c.apply_intent(OrderIntent::Flatten { venue: Venue::Ig, symbol: "X".into(), account: None }, 0);
    assert_eq!(sent(&c), vec![WHOLE], "{:?}", c.hot.recent);
}

#[test]
fn a_margin_call_liquidation_of_a_dusty_book_goes_out_whole() {
    let mut c = dust_core();
    // At 40 the long is down 12 on a seed of 1, against a maintenance requirement of 0.2 · 40 · 0.05.
    c.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(Venue::Ig, "X"),
        40.0,
        40.5,
        1,
    );
    let config = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    c.sweep_margin_call(&config, 3);
    assert_eq!(sent(&c), vec![WHOLE], "{:?}", c.hot.recent);
}

#[test]
fn a_fired_held_stop_over_a_dusty_book_goes_out_whole() {
    let mut c = dust_core();
    let mut stop = close_of_the_book(vike_model::OrderType::Stop);
    stop.trigger_price = Some(95.0);
    c.apply_intent(OrderIntent::Submit(Box::new(stop)), 0);
    assert!(sent(&c).is_empty(), "IG rests no reduce-only stop: the core holds it");
    c.fire_conditionals_at_price("ig", "X", 94.0, 1);
    assert_eq!(sent(&c), vec![WHOLE], "{:?}", c.hot.recent);
}

/// The one close every path below sends of the [`UP_DUST`] book: the venue's whole 0.3, reduce-only.
const WHOLE_UP: (i32, f64, bool) = (-1, 0.3, true);

#[test]
fn a_reduce_only_submit_of_a_book_dusty_over_its_lots_goes_out_whole_even_halted() {
    assert_eq!(UP_DUST, 0.30000000000000004, "the dust under test");
    for state in [TradingState::Active, TradingState::Halted] {
        let mut c = dust_core_of(UP_DUST);
        c.hot.engine.trading_state = state;
        let close = close_of(vike_model::OrderType::Market, UP_DUST);
        c.apply_intent(OrderIntent::Submit(Box::new(close)), 0);
        assert_eq!(sent(&c), vec![WHOLE_UP], "{state:?}: {:?}", c.hot.recent);
    }
}

#[test]
fn a_flatten_of_a_book_dusty_over_its_lots_goes_out_whole_even_halted() {
    for state in [TradingState::Active, TradingState::Halted] {
        let mut c = dust_core_of(UP_DUST);
        c.hot.engine.trading_state = state;
        c.apply_intent(
            OrderIntent::Flatten { venue: Venue::Ig, symbol: "X".into(), account: None },
            0,
        );
        assert_eq!(sent(&c), vec![WHOLE_UP], "{state:?}: {:?}", c.hot.recent);
    }
}

#[test]
fn a_margin_call_liquidation_of_a_book_dusty_over_its_lots_goes_out_whole() {
    let mut c = dust_core_of(UP_DUST);
    // At 40 the long is down 18 on a seed of 1, against a maintenance requirement of 0.3 · 40 · 0.05.
    c.hot.engine.price_board.set_quote(
        vike_model::InstrumentKey::new(Venue::Ig, "X"),
        40.0,
        40.5,
        1,
    );
    let config = vike_model::MarginCallConfig {
        maintenance_margin_requirement: 0.05,
        warn_fraction: 0.05,
        buffer: 0.10,
    };
    c.sweep_margin_call(&config, 3);
    assert_eq!(sent(&c), vec![WHOLE_UP], "{:?}", c.hot.recent);
}

#[test]
fn a_fired_held_stop_over_a_book_dusty_over_its_lots_goes_out_whole() {
    let mut c = dust_core_of(UP_DUST);
    let mut stop = close_of(vike_model::OrderType::Stop, UP_DUST);
    stop.trigger_price = Some(95.0);
    c.apply_intent(OrderIntent::Submit(Box::new(stop)), 0);
    assert!(sent(&c).is_empty(), "IG rests no reduce-only stop: the core holds it");
    c.fire_conditionals_at_price("ig", "X", 94.0, 1);
    assert_eq!(sent(&c), vec![WHOLE_UP], "{:?}", c.hot.recent);
}

#[test]
fn a_market_exit_of_a_book_dusty_over_its_lots_goes_out_whole_even_halted() {
    for state in [TradingState::Active, TradingState::Halted] {
        let mut c = dust_core_of(UP_DUST);
        c.hot.engine.trading_state = state;
        c.apply_intent(OrderIntent::MarketExit { venue: Some(Venue::Ig), account: None }, 0);
        assert_eq!(sent(&c), vec![WHOLE_UP], "{state:?}: {:?}", c.hot.recent);
    }
}
