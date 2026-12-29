//! Copied from `crates/vike-strategy/tests/funding_capture_engine.rs`, driving the shipped
//! `strategies/funding/funding_capture.rs`.
//!
//! `FundingCapture` END-TO-END gate: the funding-harvest reference strategy folded through the
//! REAL [`StrategyEngine`] over a funding-carrying bar series.
//!
//! The engine sits ABOVE `vike-strategy`, so these run here (the pure tests stay beside the
//! strategy). Each pins the one observable proving the funding-COLLECTING side: net funding
//! RECEIVED (`funding_paid`, received-positive) ends above zero, under both signs of the rate.

use super::funding_capture::{FUNDING_INPUT, FundingCapture};
use vike_marketdata::{Bar, FundingRatePoint, PerpMetric};
use vike_simulator::{InputSeries, Inputs, StrategyEngine, StrategyEngineConfig};

const SYMBOL: &str = "BTCUSDT";

fn bar(timestamp: i64, close: f64) -> Bar {
    Bar {
        timestamp,
        open: close,
        high: close,
        low: close,
        close,
        volume: 0.0,
        symbol: Some(SYMBOL.into()),
    }
}

/// Run `strategy` over eight one-minute bars, a settlement of `funding` at each bar's open: the strategy's signal is
/// its `perp_metrics` input (decision 0328), and the engine charges the same rate through its funding schedule
/// (`StrategyEngineConfig::funding_schedule`; `Bar` carries prices only).
fn run_with_funding(strategy: FundingCapture, funding: f64) -> vike_analytics::TradingRecord {
    let bars: Vec<Bar> = (0..8).map(|i| bar(60_000 * i, 100.0)).collect();
    let schedule: Vec<FundingRatePoint> = (0..8)
        .map(|i| FundingRatePoint {
            timestamp_ms: 60_000 * i,
            rate: funding,
            premium: None,
            mark: None,
        })
        .collect();
    let rows = (0..8)
        .map(|i| PerpMetric {
            ts: 60_000 * i,
            funding_rate: Some(funding),
            ..PerpMetric::default()
        })
        .collect();
    let series = InputSeries {
        name: FUNDING_INPUT.to_string(),
        interval_ms: 0,
        bars: Vec::new(),
        perp_metrics: rows,
        of_symbol: None,
    };
    let config = StrategyEngineConfig {
        inputs: Inputs { bar_ms: 60_000, series: vec![series] },
        funding_schedule: vec![(SYMBOL.to_string(), schedule.into())],
        ..Default::default()
    };
    StrategyEngine::new(vec![(SYMBOL.to_string(), bars)], strategy, config).run()
}

#[test]
fn runs_end_to_end_and_collects_positive_funding_as_a_short() {
    // POSITIVE funding on every bar ⇒ the collecting side is SHORT. A market order from bar i's
    // on_bar fills in bar i+1's fill phase, BEFORE that bar's funding charge, so from the second
    // funding bar on the short is charged NEGATIVE funding (a receipt).
    let result = run_with_funding(
        FundingCapture { threshold: 0.0, qty: 5.0, ..FundingCapture::default() },
        0.01,
    );
    assert_eq!(result.equity_curve.len(), 8, "runs every bar");
    assert!(
        result.funding_paid > 0.0,
        "a short under positive funding must NET-RECEIVE funding, got funding_paid = {}",
        result.funding_paid
    );
}

#[test]
fn negative_funding_pays_when_forced_long_but_collecting_side_is_long() {
    // Sanity mirror: with NEGATIVE funding the collecting side is LONG, and a held long under
    // negative funding also NET-RECEIVES (funding_paid > 0). Proves the sign flip end-to-end.
    let result = run_with_funding(
        FundingCapture { threshold: 0.0, qty: 4.0, ..FundingCapture::default() },
        -0.01,
    );
    assert!(
        result.funding_paid > 0.0,
        "a long under negative funding must NET-RECEIVE funding, got funding_paid = {}",
        result.funding_paid
    );
}
