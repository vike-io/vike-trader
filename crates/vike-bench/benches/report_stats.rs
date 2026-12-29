//! **The report statistics of one backtest, each measured apart**: `TradingResults::from_record` over a seeded
//! record (an equity curve of POINTS, one a bar, and TRADES closed trades), called as the backtest route calls it
//! (`crates/vike-backtesthub/src/backtesthub_server/saved_run.rs`'s `shared_report`), and every statistic that report
//! holds through its own public door.
//!
//! One mode a process, so a mode's `instructions:u` less `gen`'s (the record alone) is that mode's own count:
//! `crates/vike-bench/benches/report_stats.sh` runs every mode that way on a lane. A mode prints one line: `ns`,
//! its FIRST call in the process (fresh pages, as a backtest's sandboxed child pays it once), `ns_warm`, the fastest of
//! REPS more calls (`0` with none), and `hash`, the answer's bits, which a change that keeps the numbers does not move.
//!
//! A door builds what it reads (the curve's returns), so its count holds that build: `returns` is that build alone
//! and `k_ratio_logs` the logarithms `k_ratio` fits. `returns_clone` and `returns_sorted` are what the report paid
//! until 2026-12-27 (a second copy of the returns, sorted whole) and no door pays since: the tail metrics select
//! their percentiles. They stay as the yardstick a later change is read against.
//!
//! ```sh
//! cargo bench -p vike-bench --bench report_stats                        # `report` on 250 000 points, 3 000 trades
//! cargo bench -p vike-bench --bench report_stats -- k_ratio 250000 3000 9   # one mode, its sizes, 9 warm calls
//! cargo bench -p vike-bench --bench report_stats -- modes               # every mode's name
//! ```

use std::time::Instant;

use vike_analytics::results::{TradingResults, TradingResultsExtendedMetrics};
use vike_analytics::zero_trade::ZeroTradeReport;
use vike_analytics::{TradingRecord, metrics};
use vike_model::Trade;

/// One-minute bars of a market that never closes: the annualization the route gives this curve.
const PERIODS_PER_YEAR: f64 = 525_600.0;

/// One statistic through its public door: the number it answers.
type Door = fn(&TradingRecord) -> f64;

/// Every mode but `gen`, `report`, `search_point` and `modes`, in the order `from_record` reads them.
const DOORS: &[(&str, Door)] = &[
    ("total_return", |r| metrics::total_return(&r.equity_curve)),
    ("sharpe", |r| metrics::sharpe(&r.equity_curve, PERIODS_PER_YEAR)),
    ("max_drawdown", TradingRecord::max_drawdown),
    ("zero_trade", |r| f64::from(u8::from(ZeroTradeReport::analyze(r).is_some()))),
    ("equity_reached_zero", |r| f64::from(u8::from(r.equity_reached_zero().is_some()))),
    ("extended", |r| TradingResultsExtendedMetrics::from_result(r, PERIODS_PER_YEAR).k_ratio),
    ("trades", trade_statistics),
    ("returns", |r| metrics::returns(&r.equity_curve).len() as f64),
    ("returns_clone", |r| {
        let returns = metrics::returns(&r.equity_curve);
        returns.clone().len() as f64 + returns.len() as f64
    }),
    // The whole sort the tail metrics read their percentiles off until 2026-12-27.
    ("returns_sorted", |r| {
        let mut returns = metrics::returns(&r.equity_curve);
        returns.sort_unstable_by(f64::total_cmp);
        returns.first().copied().unwrap_or(0.0)
    }),
    ("sortino", |r| metrics::sortino(&r.equity_curve, PERIODS_PER_YEAR)),
    ("calmar", |r| metrics::calmar(&r.equity_curve, PERIODS_PER_YEAR)),
    ("cagr", |r| metrics::cagr(&r.equity_curve, PERIODS_PER_YEAR)),
    ("recovery_factor", |r| metrics::recovery_factor(&r.equity_curve)),
    ("ulcer_index", |r| metrics::ulcer_index(&r.equity_curve)),
    ("ulcer_performance_index", |r| {
        metrics::ulcer_performance_index(&r.equity_curve, PERIODS_PER_YEAR)
    }),
    ("k_ratio", |r| metrics::k_ratio(&r.equity_curve)),
    ("k_ratio_logs", |r| {
        let logs: Vec<f64> =
            r.equity_curve.iter().filter(|&&v| v > 0.0).map(|&v| libm::log(v)).collect();
        logs.last().copied().unwrap_or(0.0)
    }),
    ("risk_return_ratio", |r| metrics::risk_return_ratio(&r.equity_curve)),
    ("returns_volatility", |r| metrics::returns_volatility(&r.equity_curve, PERIODS_PER_YEAR)),
    ("returns_skewness", |r| metrics::returns_skewness(&r.equity_curve)),
    ("returns_kurtosis", |r| metrics::returns_kurtosis(&r.equity_curve)),
    ("tail_ratio", |r| metrics::tail_ratio(&r.equity_curve)),
    ("omega", |r| metrics::omega(&r.equity_curve, 0.0)),
    ("value_at_risk", |r| metrics::value_at_risk(&r.equity_curve, 0.95)),
    ("expected_shortfall", |r| metrics::expected_shortfall(&r.equity_curve, 0.95)),
];

/// The sixteen statistics `from_record` reads off the closed trades, summed (each a pass or two over them).
fn trade_statistics(r: &TradingRecord) -> f64 {
    let t = &r.trades;
    metrics::win_rate(t)
        + metrics::profit_factor(t)
        + metrics::net_profit(t)
        + metrics::gross_profit(t)
        + metrics::gross_loss(t)
        + metrics::total_commissions(t)
        + metrics::average_win(t)
        + metrics::average_loss(t)
        + metrics::largest_win(t)
        + metrics::largest_loss(t)
        + metrics::payoff_ratio(t)
        + metrics::expected_payoff(t)
        + metrics::consecutive_wins(t) as f64
        + metrics::consecutive_losses(t) as f64
        + metrics::sqn(t)
        + metrics::long_ratio(t)
}

/// The next draw of the one seeded stream, uniform in `[-0.5, 0.5)`.
fn draw(state: &mut u64) -> f64 {
    *state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    (*state >> 11) as f64 / (1_u64 << 53) as f64 - 0.5
}

/// A backtest's record: `points` of equity from 10 000 (flat for the first fifty, a strategy's warm-up, then a
/// step of up to 0.1% either way a bar), their one-minute stamps, and `trades` closed trades.
fn record(points: usize, trades: usize) -> TradingRecord {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut equity = 10_000.0;
    let equity_curve: Vec<f64> = (0..points)
        .map(|i| {
            if i >= 50 {
                equity *= 1.0 + draw(&mut state) * 0.002;
            }
            equity
        })
        .collect();
    let trades: Vec<Trade> = (0..trades)
        .map(|i| {
            let pnl = draw(&mut state) * 100.0 + 1.0;
            Trade {
                entry_price: 100.0,
                exit_price: 100.0 + pnl,
                size: 1.0,
                pnl,
                commissions: 0.05,
                entry_timestamp: i as i64 * 60_000,
                exit_timestamp: (i as i64 + 1) * 60_000,
                symbol: "BTCUSDT.P".to_string(),
                mae: 0.0,
                mfe: 0.0,
                is_long: i % 2 == 0,
            }
        })
        .collect();
    TradingRecord {
        final_equity: equity,
        n_trades: trades.len(),
        equity_timestamp: (0..points as i64).map(|i| 1_767_225_600_000 + i * 60_000).collect(),
        equity_curve,
        trades,
        ..TradingRecord::default()
    }
}

/// `call` once, then `reps` more times: the first call's nanoseconds, the fastest later call's (`0` with none) and
/// the first answer.
fn timed<T>(reps: usize, mut call: impl FnMut() -> T) -> (u128, u128, T) {
    let started = Instant::now();
    let answer = call();
    let first = started.elapsed().as_nanos();
    let warm = (0..reps)
        .map(|_| {
            let started = Instant::now();
            std::hint::black_box(call());
            started.elapsed().as_nanos()
        })
        .min()
        .unwrap_or(0);
    (first, warm, answer)
}

fn main() {
    // `cargo bench` passes `--bench`; every flag is cargo's, the rest is `[mode] [points] [trades] [reps]`.
    let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with("--")).collect();
    let mode = args.first().map_or("report", String::as_str);
    let number = |at: usize, default: usize| {
        args.get(at).map_or(default, |s| s.parse().expect("points, trades, reps: counts"))
    };
    let (points, trades, reps) = (number(1, 250_000), number(2, 3_000), number(3, 0));
    if mode == "modes" {
        let doors: Vec<&str> = DOORS.iter().map(|(name, _)| *name).collect();
        println!("gen report search_point {}", doors.join(" "));
        return;
    }
    let record = record(points, trades);
    let (ns, ns_warm, hash) = match mode {
        "gen" => (0, 0, format!("{:016x}", record.final_equity.to_bits())),
        "report" => {
            let (ns, warm, report) = timed(reps, || {
                TradingResults::from_record(None, std::hint::black_box(&record), PERIODS_PER_YEAR)
            });
            let text = serde_json::to_string(&report).expect("a report serializes");
            (ns, warm, vike_utility::fnv::fnv1a64_hex(text.as_bytes()))
        }
        // A searched point's report: the scalars alone, a search's per-point cost.
        "search_point" => {
            let (ns, warm, report) = timed(reps, || {
                let record = std::hint::black_box(&record);
                TradingResults::from_record_search_point(None, record, PERIODS_PER_YEAR, None)
            });
            let text = serde_json::to_string(&report).expect("a report serializes");
            (ns, warm, vike_utility::fnv::fnv1a64_hex(text.as_bytes()))
        }
        door => {
            let call = DOORS
                .iter()
                .find(|(name, _)| *name == door)
                .unwrap_or_else(|| panic!("no mode {door}: `modes` lists them"))
                .1;
            let (ns, warm, answer) = timed(reps, || call(std::hint::black_box(&record)));
            (ns, warm, format!("{:016x}", answer.to_bits()))
        }
    };
    println!(
        "report_stats mode={mode} points={points} trades={trades} ns={ns} ns_warm={ns_warm} hash={hash}"
    );
}
