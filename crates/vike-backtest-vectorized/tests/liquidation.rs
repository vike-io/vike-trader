//! **The margin call of a sized run** (`VectorBacktestEngine::run_sized` with a `vike_model::MarginCallConfig`), held
//! to the LAW itself and to nothing else: `vike_risk::margin_call::check_margin_call`, the core's rule, asked over
//! the rows this file gathers as the kernel's module doc says it gathers them ("A sized run": one Cross row a traded
//! column in first-fill order, the close as the mark, the pool's maintenance `gross_notional · rate` summed plainly),
//! from a replay of the run's own fills (`vike_model::TradeFold::apply_value`, the fold the kernel books by) and the
//! run's own equity. A close the kernel made is compared with the law's intent by its bits; the decimals a person
//! works out by hand stand beside them to `HAND`.
//!
//! 1. `the_kernel_closes_what_the_law_says_at_the_next_open`: a partial close of the excess alone, then the rest,
//!    each at the open after the bar the law judged, and no close on a bar the law calls healthy.
//! 2. `no_config_and_no_maintenance_ask_nothing`: without a config the same run is never closed; a rate of zero and
//!    a healthy account are the run without one, bit for bit.
//! 3. `the_laws_close_is_not_replaced_by_a_signal`: a reversal signalled on the bar the law closes on does not act.
//! 4. `an_intent_closes_the_column_of_its_row`: rows are in first-fill order, not column order, and the loser the
//!    law names is the column that closes.
//!
//! ```text
//! <cargo> test -p vike-backtest-vectorized --test liquidation
//! ```

use vike_analytics::TradingRecord;
use vike_backtest_vectorized::{Matrix, VectorBacktestEngine};
use vike_model::events::PositionSide;
use vike_model::{
    Commission, ContractValue, Costs, MarginCallConfig, MarginMode, TradeFold, TradeSize, Venue,
    order_units,
};
use vike_risk::margin_call::{MarginCall, MarginPosition, check_margin_call};

const HOUR: i64 = 3_600_000;
const CASH: f64 = 1_000.0;
const NAN: f64 = f64::NAN;
/// How near a decimal worked by hand stands to the law's bits: never a parity bound.
const HAND: f64 = 1e-9;

/// The kernel's one contract: linear, a unit of 1.
const VALUE: ContractValue = ContractValue::linear(1.0);

/// A sized run of `names.len()` columns (each matrix row-major, a row a bar) with no costs, the trade list kept.
fn run(
    names: &[&str],
    opens: &[f64],
    closes: &[f64],
    sides: &[f64],
    sizes: &[TradeSize],
    margin_call: Option<&MarginCallConfig>,
) -> TradingRecord {
    let (columns, bars) = (names.len(), closes.len() / names.len());
    let matrix = |cells: &[f64]| Matrix::new(cells.to_vec(), bars, columns);
    let ts: Vec<i64> = (0..bars as i64).map(|i| i * HOUR).collect();
    let sizes: Vec<(TradeSize, Option<f64>)> = sizes.iter().map(|size| (*size, None)).collect();
    let names: Vec<String> = names.iter().map(|name| (*name).to_string()).collect();
    let free = Costs {
        commission: Commission::None,
        commission_set: false,
        slippage: None,
        slippage_set: false,
    };
    VectorBacktestEngine::run_sized(
        &matrix(opens),
        &matrix(closes),
        &matrix(&vec![1_000.0; closes.len()]),
        &matrix(&vec![0.0; closes.len()]),
        &ts,
        &matrix(sides),
        &sizes,
        Commission::None,
        &free,
        CASH,
        1.0,
        &names,
        true,
        &[],
        HOUR,
        &[],
        &[],
        margin_call,
        None,
    )
    .expect("a sized run")
}

/// The row of a held column as the kernel gathers it at a bar's `close`.
fn row(symbol: &str, size: f64, average_price: f64, close: f64) -> MarginPosition {
    MarginPosition {
        venue: Venue::Sim,
        symbol: symbol.into(),
        position_side: PositionSide::Both,
        margin_mode: MarginMode::Cross,
        size,
        isolated_margin: None,
        price: Some(close),
        unrealized_pnl: VALUE.unrealized_pnl(average_price, close, size),
        maintenance: 0.0,
        unit: VALUE.gross_notional(1.0, close),
    }
}

/// Every closed trade of a run: when it closed and the bits of its size.
fn closed(record: &TradingRecord) -> Vec<(i64, u64)> {
    record.trades.iter().map(|trade| (trade.exit_timestamp, trade.size.to_bits())).collect()
}

fn bits(curve: &[f64]) -> Vec<u64> {
    curve.iter().map(|equity| equity.to_bits()).collect()
}

/// 100 units bought at 100 on 1,000 of cash, ten times the account: 94 breaches the line by a little, 80 by
/// more than the account holds.
const OPENS: [f64; 7] = [100.0, 100.0, 100.0, 94.0, 94.0, 80.0, 80.0];
const CLOSES: [f64; 7] = [100.0, 100.0, 94.0, 94.0, 80.0, 80.0, 80.0];
const LONG_AT_BAR_0: [f64; 7] = [1.0, NAN, NAN, NAN, NAN, NAN, NAN];

/// What the LAW closes over [`OPENS`] and [`CLOSES`], asked at each bar's close over a replay of the fills, with
/// the equity `record` states: each close as `(the open it fills at, the bits of its quantity)`.
fn closes_by_law(record: &TradingRecord, config: &MarginCallConfig) -> Vec<(i64, u64)> {
    let mut fold =
        TradeFold { size: 0.0, average_price: 0.0, entry_commission: 0.0, entry_timestamp: 0 };
    let mut queued: Option<(i32, f64)> = None;
    let mut by_law = Vec::new();
    for t in 0..CLOSES.len() {
        if let Some((side, qty)) = queued.take() {
            let step = fold.apply_value(side, qty, OPENS[t], 0.0, t as i64 * HOUR, VALUE);
            if let Some(close) = step.closed {
                by_law.push((close.exit_timestamp, close.size.to_bits()));
            }
        }
        if t == 0 {
            queued = Some((1, 100.0)); // the entry bar 0's signal decides
        }
        if t + 1 < CLOSES.len() && fold.size != 0.0 {
            let rows = [row("BTCUSDT", fold.size, fold.average_price, CLOSES[t])];
            let used =
                VALUE.gross_notional(fold.size, CLOSES[t]) * config.maintenance_margin_requirement;
            if let MarginCall::Liquidate(intents) =
                check_margin_call(&rows, record.equity_curve[t], used, config)
            {
                let [intent] = intents.as_slice() else { panic!("one row, one intent") };
                queued = Some((intent.side, intent.qty));
            }
        }
    }
    by_law
}

#[test]
fn the_kernel_closes_what_the_law_says_at_the_next_open() {
    let config = MarginCallConfig::default();
    let record =
        run(&["BTCUSDT"], &OPENS, &CLOSES, &LONG_AT_BAR_0, &[order_units(100.0)], Some(&config));
    let by_law = closes_by_law(&record, &config);
    assert_eq!(closed(&record), by_law, "the kernel's closes are the law's, to the bit");

    // By hand. Bar 2 (close 94): equity 400 under a maintenance of 470, past the buffer (470 > 440): the excess
    // of 70 at 4.7 a unit, filled at bar 3's open. Bar 3: equity 400, maintenance 400: no call. Bar 4 (close
    // 80): the equity is under zero, so all that is left closes at bar 5's open. Nothing after: flat.
    let [(first_at, first), (second_at, second)] = by_law.as_slice() else {
        panic!("two closes by the law, got {}", by_law.len())
    };
    let excess = 70.0 / 4.7;
    assert_eq!((*first_at, *second_at), (3 * HOUR, 5 * HOUR));
    assert!((f64::from_bits(*first) - excess).abs() < HAND);
    assert!((f64::from_bits(*second) - (100.0 - excess)).abs() < HAND);
    assert!(record.trades.iter().all(|trade| trade.is_long), "a close, never a reversal");
}

#[test]
fn no_config_and_no_maintenance_ask_nothing() {
    let sizes = [order_units(100.0)];
    let unasked = run(&["BTCUSDT"], &OPENS, &CLOSES, &LONG_AT_BAR_0, &sizes, None);
    // Never closed: the 100 units ride to 80 and the account ends 1,000 under zero.
    assert_eq!((unasked.n_trades, unasked.final_equity), (0, -1_000.0));

    // A maintenance rate of zero holds no margin: no call, the run without a config.
    let no_rate = MarginCallConfig { maintenance_margin_requirement: 0.0, ..Default::default() };
    let zero = run(&["BTCUSDT"], &OPENS, &CLOSES, &LONG_AT_BAR_0, &sizes, Some(&no_rate));
    assert_eq!((zero.n_trades, bits(&zero.equity_curve)), (0, bits(&unasked.equity_curve)));

    // One unit on the same tape is a tenth of the account: healthy on every bar, with a config or without.
    let config = MarginCallConfig::default();
    let one = [order_units(1.0)];
    let healthy = run(&["BTCUSDT"], &OPENS, &CLOSES, &LONG_AT_BAR_0, &one, Some(&config));
    let plain = run(&["BTCUSDT"], &OPENS, &CLOSES, &LONG_AT_BAR_0, &one, None);
    assert_eq!((healthy.n_trades, bits(&healthy.equity_curve)), (0, bits(&plain.equity_curve)));
}

#[test]
fn the_laws_close_is_not_replaced_by_a_signal() {
    let config = MarginCallConfig::default();
    let sizes = [order_units(100.0)];
    // A short signalled at bar 2, the bar the law closes the excess on.
    let short_at_bar_2 = [1.0, NAN, -1.0, NAN, NAN, NAN, NAN];
    let called = run(&["BTCUSDT"], &OPENS, &CLOSES, &short_at_bar_2, &sizes, Some(&config));
    let silent = run(&["BTCUSDT"], &OPENS, &CLOSES, &LONG_AT_BAR_0, &sizes, Some(&config));
    assert_eq!(closed(&called), closed(&silent), "the law's close stands, the signal does not act");
    assert_eq!(bits(&called.equity_curve), bits(&silent.equity_curve));

    // With no margin call the same signal does act: the whole long closes at bar 3's open, into a short.
    let unasked = run(&["BTCUSDT"], &OPENS, &CLOSES, &short_at_bar_2, &sizes, None);
    assert_eq!(closed(&unasked), [(3 * HOUR, 100.0_f64.to_bits())]);
}

#[test]
fn an_intent_closes_the_column_of_its_row() {
    // Column B (the second) fills first, at bar 1; column A, the loser, at bar 2: the rows are B then A.
    let names = ["A", "B"];
    let sides = [NAN, 1.0, 1.0, NAN, NAN, NAN, NAN, NAN, NAN, NAN, NAN, NAN, NAN, NAN];
    // B stays at 100. A closes bar 3 at 94 and trades there from bar 4 on: both entries filled at 100.
    let (mut opens, mut closes) = ([100.0; 14], [100.0; 14]);
    for bar in 3..7 {
        closes[bar * 2] = 94.0;
    }
    for bar in 4..7 {
        opens[bar * 2] = 94.0;
    }
    let config = MarginCallConfig::default();
    let sizes = [order_units(100.0), order_units(10.0)];
    let record = run(&names, &opens, &closes, &sides, &sizes, Some(&config));

    // Bar 3: equity 400 under a maintenance of 50 (B) + 470 (A), past the buffer. Losers first: A, the second row,
    // for the excess of 120 at 4.7 a unit.
    let (rows, row_names) =
        ([row("B", 10.0, 100.0, 100.0), row("A", 100.0, 100.0, 94.0)], ["B", "A"]);
    let rate = config.maintenance_margin_requirement;
    let used = VALUE.gross_notional(10.0, 100.0) * rate + VALUE.gross_notional(100.0, 94.0) * rate;
    let MarginCall::Liquidate(intents) =
        check_margin_call(&rows, record.equity_curve[3], used, &config)
    else {
        panic!("a margin call at bar 3")
    };
    assert_eq!(intents[0].row, 1, "the loser is the second row");
    assert!((intents[0].qty - 120.0 / 4.7).abs() < HAND);

    // Every intent closed the column of ITS row at bar 4's open (the kernel fills in column order: A, then B),
    // never the column of that number; and nothing else closed.
    let mut by_law: Vec<(&str, u64)> =
        intents.iter().map(|intent| (row_names[intent.row], intent.qty.to_bits())).collect();
    by_law.sort_unstable();
    let closed: Vec<(&str, u64)> =
        record.trades.iter().map(|trade| (trade.symbol.as_str(), trade.size.to_bits())).collect();
    assert_eq!(closed, by_law);
    assert!(record.trades.iter().all(|trade| trade.exit_timestamp == 4 * HOUR && trade.is_long));
}
