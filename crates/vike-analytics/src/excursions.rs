//! Trade-level excursion analytics — port of `analysis/excursions.py`.
//!
//! Pure functions over the trade list and OHLC bars. MAE/MFE (Maximum Adverse/Favorable
//! Excursion) are derived by scanning bars between each trade's entry and exit timestamps.

use vike_marketdata::Bar;
use vike_model::Trade;

/// Infer +1 (long) / -1 (short) from an unsigned-size `Trade` — THE single source of truth.
///
/// `Trade.size` is recorded as `abs` (side is lost at the engine level), so `size >= 0` is NOT
/// a side test. A profit on a price rise is a long; a profit on a price fall is a short. The
/// degenerate `pnl == 0` / `exit == entry` case defaults to long.
pub fn trade_direction(trade: &Trade) -> i32 {
    if (trade.pnl >= 0.0) == (trade.exit_price >= trade.entry_price) { 1 } else { -1 }
}

/// Returns `(mae, mfe)` as non-negative fractions of entry price over the trade's bar window.
///
/// MAE = worst adverse excursion, MFE = best favorable excursion, between `entry_timestamp` and
/// `exit_timestamp` (inclusive). `direction` overrides the inferred long/short side.
///
/// Each bar's fraction is monotone in its price, so over a positive entry the largest is the window's least low's
/// and greatest high's: one pass with no division per bar, the bits of every bar's fraction folded
/// (`tests::the_extremes_are_every_bars_fraction_folded`). A negative entry (a spread) turns the fractions over, and
/// folds each bar's.
pub fn mae_mfe(trade: &Trade, bars: &[Bar], direction: Option<i32>) -> (f64, f64) {
    let window = bars
        .iter()
        .filter(|b| trade.entry_timestamp <= b.timestamp && b.timestamp <= trade.exit_timestamp);
    excursions(trade, window, direction)
}

/// [`mae_mfe`] over bars a caller already cut to the trade's window (every one stamped from its entry to its exit,
/// both included), which it reads without testing their stamps: the simulator, which finds each trade's window in
/// its series itself, after the run. The stamp test of every bar is what it saves: the simulator's measure through
/// [`mae_mfe`] over the same cut cost `xv-sim 100000` +12.1 instructions a step and `sim 1000000` +8.8 a bar more
/// (F0 2026-12-21). A debug build checks the cut at its edges.
#[inline]
pub fn mae_mfe_window(trade: &Trade, window: &[Bar], direction: Option<i32>) -> (f64, f64) {
    debug_assert!(
        window.first().is_none_or(|b| trade.entry_timestamp <= b.timestamp)
            && window.last().is_none_or(|b| b.timestamp <= trade.exit_timestamp),
        "a window cut to the trade's entry..=exit"
    );
    excursions(trade, window.iter(), direction)
}

/// The one excursion law of [`mae_mfe`] and [`mae_mfe_window`], over the bars of the trade's window.
fn excursions<'a>(
    trade: &Trade,
    window: impl Iterator<Item = &'a Bar>,
    direction: Option<i32>,
) -> (f64, f64) {
    let entry = trade.entry_price;
    if entry == 0.0 {
        return (0.0, 0.0);
    }
    let d = direction.unwrap_or_else(|| trade_direction(trade));
    // how far a price is under the entry, and over it, as fractions of it
    let under = |p: f64| (entry - p) / entry;
    let over = |p: f64| (p - entry) / entry;
    // an empty window is (0, 0) on both paths: an infinite extreme's fraction is -inf
    let (fell, rose) = if entry > 0.0 {
        // the least low folded as the greatest NEGATED low (exact either way, as a tie keeps the one it has), so both
        // folds ask one comparison and LLVM takes them as one pair (`maxpd`), not a pair of blends
        let (high, sunk) =
            window.fold((f64::NEG_INFINITY, f64::NEG_INFINITY), |(high, sunk), b| {
                (
                    if b.high > high { b.high } else { high },
                    if -b.low > sunk { -b.low } else { sunk },
                )
            });
        (f64::max(0.0, under(-sunk)), f64::max(0.0, over(high)))
    } else {
        window.fold((0.0, 0.0), |(fell, rose): (f64, f64), b| {
            (fell.max(under(b.low)), rose.max(over(b.high)))
        })
    };
    // long: adverse = the fall under the entry, favorable = the rise over it; short: the other way round
    if d > 0 { (fell, rose) } else { (rose, fell) }
}

/// Mean MFE / mean MAE across `trades` — entry-quality (>1 favors profitable excursions).
///
/// 0.0 with no trades; `inf` when mean MAE is 0 and mean MFE is positive.
pub fn edge_ratio(trades: &[Trade], bars: &[Bar]) -> f64 {
    if trades.is_empty() {
        return 0.0;
    }
    let pairs: Vec<(f64, f64)> = trades.iter().map(|t| mae_mfe(t, bars, None)).collect();
    let mean_mae = vike_math::statistics::mean(pairs.iter().map(|&(m, _)| m));
    let mean_mfe = vike_math::statistics::mean(pairs.iter().map(|&(_, f)| f));
    if mean_mae == 0.0 {
        return if mean_mfe > 0.0 { f64::INFINITY } else { 0.0 };
    }
    mean_mfe / mean_mae
}

/// One row of [`expanding_trade_metrics`]'s running series.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpandingMetric {
    pub n: usize,
    pub win_rate: f64,
    pub profit_factor: f64,
    pub average_pnl: f64,
}

/// Running metrics after each trade: `n`, `win_rate`, `profit_factor`, `average_pnl`.
///
/// `profit_factor` is `inf` while there are no losing trades and gross profit is positive.
pub fn expanding_trade_metrics(trades: &[Trade]) -> Vec<ExpandingMetric> {
    let mut out = Vec::with_capacity(trades.len());
    let mut wins = 0usize;
    let mut gross_profit = 0.0;
    let mut gross_loss = 0.0;
    let mut total_pnl = 0.0;
    for (i, t) in trades.iter().enumerate() {
        let n = i + 1;
        if t.pnl > 0.0 {
            wins += 1;
            gross_profit += t.pnl;
        } else if t.pnl < 0.0 {
            gross_loss += -t.pnl;
        }
        total_pnl += t.pnl;
        let pf = if gross_loss == 0.0 {
            if gross_profit > 0.0 { f64::INFINITY } else { 0.0 }
        } else {
            gross_profit / gross_loss
        };
        out.push(ExpandingMetric {
            n,
            win_rate: wins as f64 / n as f64,
            profit_factor: pf,
            average_pnl: total_pnl / n as f64,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trade(entry: f64, exit: f64, pnl: f64, entry_ts: i64, exit_ts: i64) -> Trade {
        Trade {
            entry_price: entry,
            exit_price: exit,
            size: 1.0,
            pnl,
            commissions: 0.0,
            entry_timestamp: entry_ts,
            exit_timestamp: exit_ts,
            symbol: String::new(),
            mae: 0.0,
            mfe: 0.0,
            is_long: false,
        }
    }

    use vike_marketdata::test_support::mid_bar;

    // 4 bars at ts 0,100,200,300; bar index 2 carries the extreme low/high.
    fn window_bars(low_at_2: f64, high_at_2: f64) -> Vec<Bar> {
        vec![
            mid_bar(0, 101.0, 99.0),
            mid_bar(100, 102.0, 98.0),
            mid_bar(200, high_at_2, low_at_2),
            mid_bar(300, 101.0, 99.0),
        ]
    }

    #[test]
    fn mae_mfe_long() {
        // long: entry 100, exit 110, profit on a rise -> direction +1
        let t = trade(100.0, 110.0, 10.0, 0, 300);
        let bars = window_bars(95.0, 115.0);
        let (mae, mfe) = mae_mfe(&t, &bars, None);
        assert!((mae - 0.05).abs() < 1e-9); // (100-95)/100
        assert!((mfe - 0.15).abs() < 1e-9); // (115-100)/100
    }

    #[test]
    fn mae_mfe_short() {
        // short: entry 100, exit 90, profit on a fall -> direction -1
        let t = trade(100.0, 90.0, 10.0, 0, 300);
        let bars = window_bars(85.0, 105.0);
        let (mae, mfe) = mae_mfe(&t, &bars, None);
        assert!((mae - 0.05).abs() < 1e-9); // adverse = high: (105-100)/100
        assert!((mfe - 0.15).abs() < 1e-9); // favorable = low: (100-85)/100
    }

    #[test]
    fn mae_mfe_no_window_bars_is_zero() {
        let t = trade(100.0, 110.0, 10.0, 1000, 2000);
        let bars = window_bars(95.0, 115.0); // all ts < 1000
        assert_eq!(mae_mfe(&t, &bars, None), (0.0, 0.0));
    }

    /// The law as it was written before the extremes: every bar's fraction folded.
    fn every_bar_folded(trade: &Trade, bars: &[Bar], d: i32) -> (f64, f64) {
        let entry = trade.entry_price;
        let window = bars.iter().filter(|b| {
            trade.entry_timestamp <= b.timestamp && b.timestamp <= trade.exit_timestamp
        });
        let fell = window.clone().map(|b| (entry - b.low) / entry).fold(0.0, f64::max);
        let rose = window.map(|b| (b.high - entry) / entry).fold(0.0, f64::max);
        if d > 0 { (fell, rose) } else { (rose, fell) }
    }

    #[test]
    fn the_extremes_are_every_bars_fraction_folded() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut draw = move || {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        for case in 0..2_000 {
            let entry = if case % 10 == 9 { -(1.0 + 99.0 * draw()) } else { 0.001 + 1e5 * draw() };
            let n = (draw() * 12.0) as i64;
            let bars: Vec<Bar> = (0..n)
                .map(|i| {
                    let (a, b) = (entry * (0.8 + 0.4 * draw()), entry * (0.8 + 0.4 * draw()));
                    let low = if draw() < 0.05 { f64::NAN } else { a.min(b) };
                    mid_bar(((i * 7 + case) % 13) * 100, a.max(b), low)
                })
                .collect();
            let t = trade(entry, entry, 0.0, 200, 900);
            // the window cut by hand, for `mae_mfe_window`
            let cut: Vec<Bar> =
                bars.iter().filter(|b| (200..=900).contains(&b.timestamp)).cloned().collect();
            for d in [1, -1] {
                let want = every_bar_folded(&t, &bars, d);
                for got in [mae_mfe(&t, &bars, Some(d)), mae_mfe_window(&t, &cut, Some(d))] {
                    assert_eq!(
                        (got.0.to_bits(), got.1.to_bits()),
                        (want.0.to_bits(), want.1.to_bits())
                    );
                }
            }
        }
    }

    #[test]
    fn edge_ratio_mean_mfe_over_mean_mae() {
        // two identical long trades, each MAE 0.05 / MFE 0.15 -> edge 3.0
        let bars = window_bars(95.0, 115.0);
        let t = trade(100.0, 110.0, 10.0, 0, 300);
        assert!((edge_ratio(&[t.clone(), t], &bars) - 3.0).abs() < 1e-9);
    }

    #[test]
    fn edge_ratio_empty_is_zero() {
        assert_eq!(edge_ratio(&[], &[]), 0.0);
    }

    #[test]
    fn edge_ratio_inf_when_no_adverse() {
        // a trade whose window never goes below entry -> mean MAE 0 -> inf
        let bars = vec![mid_bar(0, 120.0, 100.0), mid_bar(100, 130.0, 105.0)];
        let t = trade(100.0, 120.0, 20.0, 0, 100);
        assert_eq!(edge_ratio(&[t], &bars), f64::INFINITY);
    }

    #[test]
    fn expanding_trade_metrics_running_series() {
        let trades = vec![
            trade(100.0, 110.0, 10.0, 0, 0),
            trade(100.0, 95.0, -5.0, 0, 0),
            trade(100.0, 120.0, 20.0, 0, 0),
        ];
        let out = expanding_trade_metrics(&trades);
        assert_eq!(out.iter().map(|r| r.n).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert!((out[0].win_rate - 1.0).abs() < 1e-9);
        assert_eq!(out[0].profit_factor, f64::INFINITY);
        assert!((out[0].average_pnl - 10.0).abs() < 1e-9);
        assert!((out[1].win_rate - 0.5).abs() < 1e-9);
        assert!((out[1].profit_factor - 10.0 / 5.0).abs() < 1e-9);
        assert!((out[1].average_pnl - 2.5).abs() < 1e-9);
        assert!((out[2].win_rate - 2.0 / 3.0).abs() < 1e-9);
        assert!((out[2].profit_factor - 30.0 / 5.0).abs() < 1e-9);
        assert!((out[2].average_pnl - 25.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn expanding_trade_metrics_empty() {
        assert_eq!(expanding_trade_metrics(&[]), vec![]);
    }
}
