//! `Command::SetMargin`, the operator's leverage pill, on the test thread: the rate lands on its venue's engine, and a
//! symbol the engine books `Cash` (every symbol of a cash account, decision 0338) is margined at no less than 1x
//! (`vike_model::MarginMode::margin_rate_floor`).

use super::*;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_marketdata::Symbol;
use vike_order_sessions::OrderSessions;

use crate::runtime::test_support::core_of;

fn pill(c: &mut CoreThread<RecordingClient<OrderSessions>>, symbol: &str, rate: f64) {
    c.dispatch(Ingest::Command(Command::SetMargin(Box::new(MarginUpdate {
        venue: vike_model::Venue::Alpaca,
        symbol: symbol.to_string(),
        initial_margin_requirement: rate,
    }))));
}

/// **A rate below 1 lends a cash account nothing**: on an engine that books AAPL `Cash`, the pill's 4x (0.25) is
/// written as 1x, and 1x or more as it is; MSFT, which the engine margins `Cross`, takes the 4x.
#[test]
fn the_leverage_pill_lends_a_cash_symbol_nothing() {
    let mut engine =
        engine_on(vike_model::Venue::Alpaca, "AAPL", RecordingClient::<OrderSessions>::default());
    engine.account.admit_margin_mode("AAPL", Some(vike_model::MarginMode::Cash));
    let mut c = core_of(engine, Vec::new(), CoreConfig::default());
    let rate = |c: &CoreThread<RecordingClient<OrderSessions>>, symbol| {
        c.hot.engine.gate.limits.symbol_rows.initial_margin(Symbol::new(symbol))
    };
    pill(&mut c, "AAPL", 0.25);
    assert_eq!(rate(&c, "AAPL"), Some(1.0), "a cash symbol margins at 1x, not the pill's 4x");
    pill(&mut c, "AAPL", 2.0);
    assert_eq!(rate(&c, "AAPL"), Some(2.0), "a rate at or over 1 is written as stated");
    pill(&mut c, "MSFT", 0.25);
    assert_eq!(rate(&c, "MSFT"), Some(0.25), "a margined symbol takes the pill's 4x, as before");
}
