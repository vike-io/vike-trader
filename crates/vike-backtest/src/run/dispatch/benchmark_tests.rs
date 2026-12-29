//! A bar run that names a benchmark (`report.benchmark`) carries its curve on the record, one point per equity point
//! and starting at the first, built from the run's own bars; its report states the comparison; a run that names none
//! carries none.

use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_analytics::results::TradingResults;
use vike_data::HistoryStoreMemory;
use vike_marketdata::Bar;
use vike_rhai::RhaiStrategy;

use super::*;
use crate::run::strategy_builder::StrategyBuilder;

/// A UTC midnight.
const S: i64 = 19_675 * 86_400_000;
const MINUTE: i64 = 60_000;

/// BTCUSDT's close at bar `i`: it rises one dollar a minute from 100.
fn btc_close(i: i64) -> f64 {
    100.0 + i as f64
}

/// ETHUSDT's close at bar `i`: it falls one dollar a minute from 200.
fn eth_close(i: i64) -> f64 {
    200.0 - i as f64
}

/// Twelve one-minute bars each of BTCUSDT ([`btc_close`]) and ETHUSDT ([`eth_close`]).
fn store() -> Arc<HistoryStoreMemory> {
    let s = HistoryStoreMemory::new();
    let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
    for (symbol, close) in [("BTCUSDT", btc_close as fn(i64) -> f64), ("ETHUSDT", eth_close)] {
        let bars: Vec<Bar> = (0..12)
            .map(|i| Bar::ohlcv(S + i * MINUTE, close(i), close(i), close(i), close(i), 1.0))
            .collect();
        s.append_bars(SeriesOrigin::venue(Venue::Binance), symbol, minute, &bars, None).unwrap();
    }
    Arc::new(s)
}

/// The twelve-minute run of a script that never trades over both symbols, with `report` as its `[report]` table.
fn run(report: &str) -> TradingRecord {
    let toml = format!(
        "[data]\nkind = \"bar\"\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\", \"ETHUSDT\"]\ninterval = \"1m\"\n\
         from = \"{S}\"\nto = \"{}\"\n[account]\ninitial_capital = 10000.0\n{report}\n\n[strategy]\n\
         file = \"other/x.rhai\"\n",
        S + 12 * MINUTE - 1
    );
    let mut p = ProfileBacktest::from_toml_str(&toml).unwrap_or_else(|e| panic!("{e}\n{toml}"));
    p.strategy.as_mut().unwrap().builder = Some(StrategyBuilder::new(move |_| {
        Ok(Box::new(RhaiStrategy::compile("fn on_bar() { let x = close(); }").expect("compiles")))
    }));
    run_backtest(&p, store()).expect("the run runs")
}

#[test]
fn a_slot_benchmark_is_that_slot_held_at_each_equity_point() {
    let record = run("[report]\nbenchmark = \"ETHUSDT\"");
    let (of, curve) = record.benchmark_curve.clone().expect("a benchmark curve");
    assert_eq!(of, "ETHUSDT");
    assert_eq!(curve.len(), record.equity_curve.len(), "one point per equity point");
    assert_eq!(curve[0], record.equity_curve[0], "it starts at the run's first equity");
    let first = (record.equity_timestamp[0] - S) / MINUTE;
    let last = (record.equity_timestamp[curve.len() - 1] - S) / MINUTE;
    let held = eth_close(last) / eth_close(first);
    assert!((curve[curve.len() - 1] / curve[0] - held).abs() < 1e-12, "{curve:?}");
    let report = TradingResults::from_record(None, &record, 252.0);
    assert_eq!(report.benchmark.map(|b| b.of).as_deref(), Some("ETHUSDT"), "the report states it");
}

#[test]
fn a_basket_benchmark_pairs_with_the_equity_and_none_is_carried_without_the_key() {
    let record = run("[report]\nbenchmark = \"basket\"");
    let (of, curve) = record.benchmark_curve.clone().expect("a benchmark curve");
    assert_eq!((of.as_str(), curve.len()), ("basket", record.equity_curve.len()));
    assert!(TradingResults::from_record(None, &record, 252.0).benchmark.is_some());
    let plain = run("");
    assert_eq!(plain.benchmark_curve, None);
    assert_eq!(TradingResults::from_record(None, &plain, 252.0).benchmark, None);
}
