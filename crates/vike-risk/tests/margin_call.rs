//! `vike_risk::margin_call::check_margin_call` over hand-made rows, black-box: the verdict of each pool
//! (cross: the LEAN buffer and the losers-first, excess-only plan; isolated: a zero-buffer full close; cash: never),
//! the LEAN skip of an unpriced row, the release order and the NaN refusal. The bit-identity of the gather against
//! the `Account` is `crates/vike-execution/src/margin_call_tests.rs`'s. Then the backtest's two own modes, pure:
//! the venue-style trigger and the shortfall-cover cut (the simulator's runs of them are
//! `crates/vike-simulator/tests/laws/liquidation_law.rs`'s and `crates/vike-simulator/tests/laws/shortfall_cover_law.rs`'s).

use vike_model::events::PositionSide;
use vike_model::{MarginCallConfig, MarginMode, Venue};
use vike_risk::margin_call::{
    LiquidationIntent, MarginCall, MarginPosition, check_margin_call, shortfall_cover_cut,
    shortfall_cover_short, shortfall_cover_skips, venue_style_closes_account,
    venue_style_closes_symbol,
};

const RATE: f64 = 0.05;

/// A unit-1 linear row: an Isolated one's maintenance is `|size|·px·RATE`, a Cross one's unit is `px`, as the
/// gather prices them at the default config.
fn row(
    symbol: &str,
    mode: MarginMode,
    size: f64,
    price: Option<f64>,
    unrealized_pnl: f64,
) -> MarginPosition {
    MarginPosition {
        venue: Venue::Binance,
        symbol: symbol.into(),
        position_side: PositionSide::Both,
        margin_mode: mode,
        size,
        isolated_margin: None,
        price,
        unrealized_pnl,
        maintenance: match (mode, price) {
            (MarginMode::Isolated, Some(px)) => size.abs() * px * RATE,
            _ => 0.0,
        },
        unit: match (mode, price) {
            (MarginMode::Cross, Some(px)) => px,
            _ => 0.0,
        },
    }
}

fn isolated(symbol: &str, size: f64, px: f64, unrealized_pnl: f64, wallet: f64) -> MarginPosition {
    MarginPosition {
        isolated_margin: Some(wallet),
        ..row(symbol, MarginMode::Isolated, size, Some(px), unrealized_pnl)
    }
}

/// The close of row `row`.
fn close(symbol: &str, row: usize, side: i32, qty: f64) -> LiquidationIntent {
    LiquidationIntent {
        venue: Venue::Binance,
        symbol: symbol.into(),
        position_side: PositionSide::Both,
        side,
        qty,
        row,
    }
}

fn judge(rows: &[MarginPosition], equity: f64, margin_used: f64) -> MarginCall {
    check_margin_call(rows, equity, margin_used, &MarginCallConfig::default())
}

#[test]
fn comfortable_margin_is_healthy() {
    // 1 @ 100, used 5; equity 1000 → remaining 995 ≫ 1000·0.05
    let rows = [row("BTC", MarginMode::Cross, 1.0, Some(100.0), 0.0)];
    assert_eq!(judge(&rows, 1_000.0, 5.0), MarginCall::Healthy);
    assert_eq!(judge(&[], 1_000.0, 0.0), MarginCall::Healthy, "a flat account");
}

#[test]
fn warning_fires_inside_the_band_before_any_close() {
    // used 50; equity 52 → remaining 2 ≤ 52·0.05 = 2.6, and 50 ≤ 52·1.1 so nothing closes
    let rows = [row("BTC", MarginMode::Cross, 10.0, Some(100.0), 0.0)];
    assert_eq!(
        judge(&rows, 52.0, 50.0),
        MarginCall::Warning { margin_used: 50.0, margin_remaining: 2.0 }
    );
    // equity 48: remaining −2 ≤ 0 but 50 ≤ 48·1.1 = 52.8 → the LEAN buffer holds it at a warning
    assert!(matches!(judge(&rows, 48.0, 50.0), MarginCall::Warning { .. }));
}

#[test]
fn the_cross_plan_closes_the_biggest_loser_first_and_only_the_excess() {
    // used 100 (two rows of 10 @ 100), equity 20 → excess 80, 5 freed per unit: the loser B closes all 10
    // (frees 50), then A closes 6 (frees 30) and the plan stops.
    let rows = [
        row("A", MarginMode::Cross, 10.0, Some(100.0), 0.0),
        row("B", MarginMode::Cross, 10.0, Some(100.0), -200.0),
    ];
    assert_eq!(
        judge(&rows, 20.0, 100.0),
        MarginCall::Liquidate(vec![close("B", 1, -1, 10.0), close("A", 0, -1, 6.0)])
    );
    // a short closes by buying
    let short = [row("S", MarginMode::Cross, -10.0, Some(100.0), -100.0)];
    assert_eq!(judge(&short, 20.0, 50.0), MarginCall::Liquidate(vec![close("S", 0, 1, 6.0)]));
    // two rows of ONE symbol: the intent names the loser's row, not the first row of its name
    let twins = [
        row("A", MarginMode::Cross, 10.0, Some(100.0), 0.0),
        row("A", MarginMode::Cross, 10.0, Some(100.0), -200.0),
    ];
    assert_eq!(judge(&twins, 70.0, 100.0), MarginCall::Liquidate(vec![close("A", 1, -1, 6.0)]));
}

#[test]
fn a_breached_isolated_pool_closes_in_full_and_its_wallet_never_backs_the_cross_pool() {
    // wallet 5 + uPnL −10 = −5 against maintenance 2·100·0.05 = 10, zero buffer → the whole position closes
    let rows = [isolated("ISO", 2.0, 100.0, -10.0, 5.0)];
    assert_eq!(judge(&rows, 1_000.0, 0.0), MarginCall::Liquidate(vec![close("ISO", 0, -1, 2.0)]));
    // a healthy isolated pool (wallet 1000) is subtracted from the account: the cross pool is left 50 against 50
    let rows = [
        isolated("ISO", 2.0, 100.0, 0.0, 1_000.0),
        row("X", MarginMode::Cross, 10.0, Some(100.0), 0.0),
    ];
    assert_eq!(
        judge(&rows, 1_050.0, 50.0),
        MarginCall::Warning { margin_used: 50.0, margin_remaining: 0.0 }
    );
}

#[test]
fn a_cash_position_never_closes() {
    let rows = [row("SPOT", MarginMode::Cash, 10.0, Some(1.0), -990.0)];
    assert_eq!(judge(&rows, -100.0, 0.0), MarginCall::Healthy);
}

#[test]
fn an_unpriced_or_flat_row_is_skipped() {
    // the unpriced cross row is no candidate: only the priced one closes, for the whole excess it can cover
    let rows = [
        row("NOMARK", MarginMode::Cross, 10.0, None, 0.0),
        row("FLAT", MarginMode::Cross, 0.0, Some(100.0), 0.0),
        row("A", MarginMode::Cross, 10.0, Some(100.0), 0.0),
    ];
    assert_eq!(judge(&rows, 20.0, 50.0), MarginCall::Liquidate(vec![close("A", 2, -1, 6.0)]));
    // an isolated row with no wallet, or no price, is not judged (and a flat one is not either)
    let rows = [
        row("NOWALLET", MarginMode::Isolated, 2.0, Some(100.0), -50.0),
        MarginPosition {
            isolated_margin: Some(1.0),
            ..row("NOPRICE", MarginMode::Isolated, 2.0, None, 0.0)
        },
        isolated("FLAT", 0.0, 100.0, 0.0, 0.0),
    ];
    assert_eq!(judge(&rows, 1_000.0, 0.0), MarginCall::Healthy);
}

#[test]
fn a_no_wallet_isolated_row_still_takes_its_unrealized_pnl_out_of_the_cross_pool() {
    // Not judged (no wallet), but its uPnL leaves the cross pool's equity before the skip: a −100 loss
    // RAISES the cross equity to 20 + 100 = 120 against 50 used → healthy. Without the subtraction the
    // cross pool would sit at 20 and close 6 of A.
    let cross = row("A", MarginMode::Cross, 10.0, Some(100.0), 0.0);
    let losing = row("NOWALLET", MarginMode::Isolated, 2.0, Some(100.0), -100.0);
    assert_eq!(judge(&[cross, losing], 20.0, 50.0), MarginCall::Healthy);
    // a +950 gain LOWERS it to 1000 − 950 = 50 against 50 used → a warning, where 1000 would be healthy
    let winning = row("NOWALLET", MarginMode::Isolated, 2.0, Some(100.0), 950.0);
    assert_eq!(
        judge(&[cross, winning], 1_000.0, 50.0),
        MarginCall::Warning { margin_used: 50.0, margin_remaining: 0.0 }
    );
    // the unpriced sibling carries a 0.0 uPnL (the gather's silent zero) and moves nothing: A closes 6
    let unpriced = row("NOPRICE", MarginMode::Isolated, 2.0, None, 0.0);
    assert_eq!(
        judge(&[cross, unpriced], 20.0, 50.0),
        MarginCall::Liquidate(vec![close("A", 0, -1, 6.0)])
    );
}

#[test]
fn the_cross_plan_comes_before_the_isolated_closes() {
    // the isolated row is first in insertion order, but the release order is the cross plan, then the isolated
    let rows = [
        isolated("ISO", 2.0, 100.0, -10.0, 5.0),
        row("A", MarginMode::Cross, 10.0, Some(100.0), 0.0),
    ];
    // cross equity = 30 − (5 − 10) = 35 against 50 used: excess 15 → 3 of A
    assert_eq!(
        judge(&rows, 30.0, 50.0),
        MarginCall::Liquidate(vec![close("A", 1, -1, 3.0), close("ISO", 0, -1, 2.0)])
    );
}

#[test]
fn nan_refuses_to_liquidate() {
    let rows = [row("A", MarginMode::Cross, 10.0, Some(100.0), 0.0)];
    assert_eq!(judge(&rows, f64::NAN, 50.0), MarginCall::Healthy);
    assert_eq!(judge(&rows, 20.0, f64::NAN), MarginCall::Healthy);
    let rows =
        [MarginPosition { maintenance: f64::NAN, ..isolated("ISO", 2.0, 100.0, -10.0, 5.0) }];
    assert_eq!(judge(&rows, 1_000.0, 0.0), MarginCall::Healthy);
}

#[test]
fn the_venue_style_mode_closes_at_the_bare_trigger_with_no_buffer() {
    // equity 95 against 0.05 · 1980 = 99: under the line but inside the LEAN buffer (99 ≤ 95 · 1.1), where the rule
    // holds at a warning and the venue-style mode closes
    let rows = [row("A", MarginMode::Cross, 19.8, Some(100.0), 0.0)];
    assert!(matches!(judge(&rows, 95.0, 99.0), MarginCall::Warning { .. }));
    assert!(venue_style_closes_account(95.0, 1_980.0, RATE));
    assert!(venue_style_closes_symbol(95.0, 1_980.0, RATE));
    // above the line neither closes
    assert!(!venue_style_closes_account(100.0, 1_980.0, RATE));
    assert!(!venue_style_closes_symbol(100.0, 1_980.0, RATE));
    // a pool with no notional: the account's trigger still fires at no equity, the symbol's never does
    assert!(venue_style_closes_account(0.0, 0.0, RATE));
    assert!(!venue_style_closes_symbol(0.0, 0.0, RATE));
}

#[test]
fn the_shortfall_cover_cut_is_a_multiple_of_the_just_enough_size() {
    // equity 900 against margin 1000 at the rate 0.5, one unit worth 100: just enough is 100 / 0.5 / 100 = 2
    let available = shortfall_cover_short(900.0, 1_000.0).expect("short by 100");
    assert_eq!(available, -100.0);
    let cut = |size, cover, step| shortfall_cover_cut(size, 0.5, available, 100.0, cover, step);
    assert_eq!(cut(10.0, 1.0, 0.0), 2.0, "cover 1 closes just enough");
    assert_eq!(cut(10.0, 4.0, 0.0), 8.0, "cover 4 closes four times that");
    assert_eq!(cut(-5.0, 4.0, 0.0), 5.0, "never more than the position holds, a short's too");
    assert_eq!(cut(10.0, 4.0, 0.5), 8.0, "floored to the step first: 4 steps of 0.5");
    // a shortfall below one step (0.2 against 0.5) closes one whole unit, or the step when that is larger
    assert_eq!(shortfall_cover_cut(10.0, 0.5, -10.0, 100.0, 4.0, 0.5), 1.0);
    assert_eq!(shortfall_cover_cut(10.0, 0.5, -10.0, 100.0, 4.0, 2.0), 2.0);
    // just enough 15 / 0.5 / 100 = 0.3 is 3 steps of 0.1, not the 2 of `(0.3 / 0.1).floor()` (2.9999999999999996)
    assert_eq!(shortfall_cover_cut(10.0, 0.5, -15.0, 100.0, 1.0, 0.1), 0.3);
    // one dust guard (decision 0346): just enough 14.5 / 0.5 / 100 = 0.29 is 29 steps of 0.01, not the 28 of a bare
    // floor (0.29 * 100 is 28.999999999999996)
    assert_eq!(shortfall_cover_cut(10.0, 0.5, -14.5, 100.0, 1.0, 0.01), 0.29);
    // no cut: the margin covered (exactly, too), a zero rate, a flat position
    assert_eq!(shortfall_cover_short(1_000.0, 1_000.0), None);
    assert!(shortfall_cover_skips(10.0, 0.0));
    assert!(shortfall_cover_skips(0.0, 0.5));
    assert!(!shortfall_cover_skips(-5.0, 0.5));
}
