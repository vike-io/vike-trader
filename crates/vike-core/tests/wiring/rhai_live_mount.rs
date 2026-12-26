//! Task 9: proves `RhaiStrategy` satisfies the live runtime's mount type —
//! `Mount.strategy: Box<dyn Strategy<LiveBroker> + Send>` (`runtime/mount/mount_types.rs`) — and that
//! driving `on_bar` through a directly-constructed `LiveBroker` buffers a real order. The `Box`
//! coercion below is itself the compile-time `Send` proof: it would fail to compile if
//! `RhaiStrategy` were not `Send`.

use vike_core::{BarHistory, LiveBroker, LiveBrokerState};
use vike_marketdata::Bar;
use vike_model::Strategy;
use vike_rhai::RhaiStrategy;

fn live_broker(position: f64, close: f64) -> LiveBrokerState {
    let mut b = LiveBrokerState::default();
    b.price = close;
    b.equity = 10_000.0;
    b.bars = BarHistory::from(vec![bar(close)]);
    b.set_position(position, 0.0);
    b.set_quote_rate(1.0);
    b
}

fn bar(c: f64) -> Bar {
    Bar { timestamp: 0, open: c, high: c, low: c, close: c, volume: 0.0, symbol: Some("X".into()) }
}

#[test]
fn rhai_strategy_boxes_as_send_live_strategy_and_buffers() {
    let src = r#"
fn on_bar(strategy) {
    if close() > 100.0 && strategy.position() == 0.0 {
        strategy.order(Long).label("buy").size(2.0);
    }
}
"#;
    // 1. it satisfies the live mount type
    let mut strat: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send> =
        Box::new(RhaiStrategy::compile(src).unwrap());
    // 2. drive on_bar through a real LiveBroker and observe the buffered order
    let mut b = live_broker(0.0, 101.0);
    let mut b = LiveBroker::new(&mut b);
    strat.on_bar(&mut b, &bar(101.0));
    assert_eq!(b.submissions.len(), 1);
}
