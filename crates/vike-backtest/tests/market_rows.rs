//! A backtest of a provider's MARKET (`[data] market`, provider + market part c): tardis' `binance` series reads its
//! market's leaves, never the series that names no market nor binance's own candles, and binance's tables judge it.
//! The before/after number of the declared behaviour change is the funding this run is charged: a provider that is
//! no venue publishes no funding schedule, binance does.

use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::DataProvider;
use vike_model::SeriesOrigin;

use vike_backtest::run::{profile::ProfileBacktest, run_backtest};
use vike_data::HistoryStore;
use vike_marketdata::Bar;
use vike_marketdata::test_support::flat_bar_zero_volume;
use vike_model::{Market, Venue};
use vike_store::HistoryStoreDataFusion;

const HOUR: i64 = 3_600_000;
const SYMBOL: &str = "BTCUSDT.P";

/// `buy_hold` over tardis' `BTCUSDT.P`, `attach_funding = true`, naming `market` when given.
fn profile(market: Option<&str>) -> ProfileBacktest {
    let market = market.map_or_else(String::new, |m| format!("market = \"{m}\""));
    ProfileBacktest::from_toml_str(&format!(
        r#"
[data]
venue = "tardis"
{market}
symbols = ["{SYMBOL}"]
kind = "bar"
interval = "1h"
from = "0"
to = "1000000000"

[account]
initial_capital = 100000.0

[run]
attach_funding = true

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
symbol = "{SYMBOL}"
"#
    ))
    .unwrap()
    .with_stand_in(vike_strategy_lab::stand_in)
}

/// Ten hourly bars, each flat at `price(i)`.
fn bars(price: impl Fn(i64) -> f64) -> Vec<Bar> {
    (0..10).map(|i| flat_bar_zero_volume(i * HOUR, price(i))).collect()
}

/// One store, four series of one symbol: the market-less tardis leaf flat at 100, tardis' binance market rising
/// 100..109, binance's own candles flat at 500, and binance's own funding series (1 % at 5h, no mark).
fn seeded() -> (tempfile::TempDir, Arc<HistoryStoreDataFusion>) {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    store
        .append_bars(
            SeriesOrigin::Data(DataProvider::Tardis),
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &bars(|_| 100.0),
            None,
        )
        .unwrap();
    let binance = store.in_market(Market::Venue(Venue::Binance));
    binance
        .append_bars(
            SeriesOrigin::Data(DataProvider::Tardis),
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &bars(|i| 100.0 + i as f64),
            None,
        )
        .unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &bars(|_| 500.0),
            None,
        )
        .unwrap();
    let funding = vike_marketdata::PerpMetric {
        ts: 5 * HOUR,
        funding_rate: Some(0.01),
        ..vike_marketdata::PerpMetric::default()
    };
    store
        .append_perp_metrics(SeriesOrigin::venue(Venue::Binance), SYMBOL, &[funding], None)
        .unwrap();
    (dir, Arc::new(store))
}

/// **THE BEFORE/AFTER NUMBER.** Without `data.market` the run reads the market-less tardis leaf (flat: no PnL) and,
/// judged by tardis' word, finds no funding schedule: equity 100 000.00, funding 0. With `market = "binance"` it
/// reads the binance market's leaf (bought at 101, the bar after the first, held to 109: +8) and binance's funding
/// schedule charges the 5h settlement on the 1 BTC held at that bar's open, 105: -1.05, so 100 006.95. Neither run
/// reads binance's own candles at 500.
#[test]
fn a_known_market_reads_its_leaves_and_its_venues_funding_schedule() {
    let (_dir, store) = seeded();
    let before = run_backtest(&profile(None), store.clone()).unwrap();
    assert_eq!(before.funding_paid, 0.0, "a provider's word publishes no funding schedule");
    assert!((before.final_equity - 100_000.0).abs() < 1e-9, "{}", before.final_equity);

    let after = run_backtest(&profile(Some("binance")), store).unwrap();
    assert!((after.funding_paid - (-1.05)).abs() < 1e-9, "{}", after.funding_paid);
    assert!((after.final_equity - 100_006.95).abs() < 1e-9, "{}", after.final_equity);
}

/// **No fallback**: a market with no leaf in the store reads nothing, never the market-less leaf (rising here, so a
/// run that borrowed it would hold +8).
#[test]
fn a_market_with_no_leaf_borrows_no_other_series() {
    let (_dir, store) = seeded();
    // The newest write of each bar time is the one a read answers: the market-less leaf now rises too.
    store
        .append_bars(
            SeriesOrigin::Data(DataProvider::Tardis),
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &bars(|i| 100.0 + i as f64),
            None,
        )
        .unwrap();
    assert!(
        (run_backtest(&profile(None), store.clone()).unwrap().final_equity - 100_008.0).abs()
            < 1e-9
    );
    match run_backtest(&profile(Some("bybit")), store) {
        Err(_) => {}
        Ok(r) => assert!((r.final_equity - 100_000.0).abs() < 1e-9, "borrowed: {}", r.final_equity),
    }
}
