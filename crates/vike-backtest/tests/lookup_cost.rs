//! **What the harness's per-run lookups cost** (`#[ignore]`d: measurements, never checks). Each test makes one lookup
//! site's calls inside ONE `#[inline(never)]` function, so callgrind collects exactly them and nothing of the set-up:
//!
//! `valgrind --tool=callgrind --toggle-collect='*lookup_cost::twelve_rows*' <integration binary> --ignored --exact lookup_cost::kept_rows_over_a_whole_list`
//!
//! - `KeptRows::row`, 12 lookups of the run's series, as one search point makes them (`bar_search_cost`, measured):
//!   over a store that keeps no list (`bar_search_cost`'s own), over a crypto run's own row, and over alpaca's whole
//!   list of 10,000 rows (a session venue: `KeptRows::rows` keeps every row of it);
//! - `KeptRows::grid_source`'s answer, asked 1,000 times (`exchange.snap_to_properties` asks it at every fill;
//!   `thousand_asks`).

use std::hint::black_box;

use vike_backtest::run::KeptRows;
use vike_backtest::run::tick_replay::ProfileDataSeries;
use vike_model::{Contract, ContractEquity, Instrument, SymbolProperties, Venue};

/// The lookups one search point makes of its one series.
const LOOKUPS: usize = 12;
/// 2023-11-15 00:00 UTC.
const DAY0: i64 = 1_700_006_400_000;

#[inline(never)]
fn twelve_rows(kept: &KeptRows, venue: &str, symbol: &str) -> usize {
    (0..LOOKUPS)
        .filter(|_| black_box(kept).row(black_box(venue), black_box(symbol)).is_some())
        .count()
}

#[inline(never)]
fn thousand_asks(
    source: &(dyn Fn(&str, &str, i64) -> Option<SymbolProperties> + Send + Sync),
) -> usize {
    (0..1_000)
        .filter(|i| source(black_box("bybit"), black_box("BTCUSDT"), black_box(DAY0 + i)).is_some())
        .count()
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release, under callgrind"]
fn kept_rows_over_no_list() {
    assert_eq!(twelve_rows(&KeptRows::default(), "bybit", "BTCUSDT"), 0);
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release, under callgrind"]
fn kept_rows_over_the_runs_own_row() {
    let row = Instrument::new(Venue::Binance, "BTCUSDT", "BTC", "USDT", Contract::CryptoSpot);
    let series = [("binance".to_string(), "BTCUSDT".to_string())];
    let kept = KeptRows::of(&vike_catalog::spelled(vec![row]), &series);
    assert_eq!(twelve_rows(&kept, "binance", "BTCUSDT"), LOOKUPS);
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release, under callgrind"]
fn kept_rows_over_a_whole_list() {
    let share = |i: usize| {
        let ticker = format!("S{i:04}");
        let etf = Contract::Etf(ContractEquity::default());
        Instrument::new(Venue::Alpaca, ticker.clone(), ticker, "USD", etf)
    };
    let all = vike_catalog::spelled((0..10_000).map(share).collect());
    let user = vike_catalog::user_name_of_row(&all[5_000]).expect("an alpaca share is named");
    let store = vike_paths::store_path::store_name_of_user_name(&user);
    let kept = KeptRows::of(&all, &[("alpaca".to_string(), store.clone())]);
    assert_eq!(kept.rows.len(), 10_000, "a session venue keeps its whole list");
    assert_eq!(twelve_rows(&kept, "alpaca", &store), LOOKUPS);
}

#[test]
#[ignore = "a measurement: run by hand on a lane, in release, under callgrind"]
fn kept_grid_asked_a_thousand_times() {
    let grid = SymbolProperties { tick_size: 0.1, step_size: 0.001, ..Default::default() };
    let row = Instrument::new(Venue::Bybit, "BTCUSDT", "BTC", "USDT", Contract::CryptoSpot)
        .with_properties(grid);
    let series = [("bybit".to_string(), "BTCUSDT".to_string())];
    let kept = KeptRows::of(&vike_catalog::spelled(vec![row]), &series);
    let source = kept.grid_source(&[ProfileDataSeries::new("bybit", "BTCUSDT")]).expect("a row");
    assert_eq!(thousand_asks(&*source), 1_000);
}
