//! **A pass's cash figure is ordered by its READ, not by the pass's start** (`ReconcileReports::balance_read_ms`): a
//! fill that reached the core between the two is in the figure the venue returned, so equity counts its cost once.

use super::paid_holdings::{READ, cash_pass_on, close, equity, fill_at, live_core, mark, row};
use super::*;
use vike_model::MarginMode;

/// Binance (`flags.reconcile_balance` off): USDT 10 000; a pass starts at `READ`, a buy of 0.19 BTC at 50 000 (commission
/// 9.5) reaches the core at `READ + 5`, and the pass reads the cash at `READ + 8`: 490.5. The venue holds 9 990.5.
/// Ordered by the start, the buy would count as not yet paid out of a figure that paid it: 481.
#[test]
fn a_pass_figure_read_after_a_buy_holds_it() {
    const SPOT: &str = "BTCUSDT";
    let mut c = live_core(Venue::Binance, SPOT);
    c.engine_mut(0).account.admit_margin_mode(SPOT, Some(MarginMode::Cash));
    tick(&mut c, READ - PASS_MS, cash_pass_on(Venue::Binance, false, 10_000.0, Vec::new()));
    c.hot.engine.now_ms = READ + 5;
    c.publish_to(0, fill_at(Venue::Binance, SPOT, "buy", 1, 0.19, 50_000.0, 9.5, READ + 3));
    mark(&mut c, Venue::Binance, SPOT, 50_000.0, READ);
    let rows = vec![row(Venue::Binance, SPOT, 0.19, 0.0, MarginMode::Cash)];
    let reports = ReconcileReports {
        fetch_started_ms: Some(READ),
        balance_read_ms: Some(READ + 8),
        ..cash_pass_on(Venue::Binance, false, 490.5, rows)
    };
    tick(&mut c, READ + 10, reports);
    let eq = equity(&c);
    assert!(
        close(eq, 9_990.5),
        "binance, a pass read after a buy reached the core: equity {eq}; correct: 9990.5"
    );
}
