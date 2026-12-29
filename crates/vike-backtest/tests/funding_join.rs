//! `run.attach_funding` — the market funding-rate charge and its accrual-correctness proof.
//!
//! The market funding-rate backfill (#761) stores `(venue, symbol)` `perp_metrics` rows (decision 0328)
//! where each `funding_rate = Some(rate)` sits at a funding-event ts. `run.attach_funding` hands those rates
//! to the engine as its funding SCHEDULE (`vike_simulator::StrategyEngineConfig::funding_schedule`), each
//! charged once at its own instant. (Until sdk-15 they were also window-joined onto the price bars'
//! `Bar.funding` for a strategy to read; a strategy reads them as a `perp_metrics` input now.)
//!
//! The correctness crux: the charge fires ONCE PER EVENT, never once per bar — a per-bar charge would be a
//! catastrophic over-charge.
//!
//! Store-backed: it builds a concrete `HistoryStoreDataFusion` (the `vike-store` dev dependency).

use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::{SeriesOrigin, Venue};

use vike_backtest::run::{profile::ProfileBacktest, run_backtest};
use vike_data::HistoryStore;
use vike_marketdata::Bar;
use vike_marketdata::test_support::flat_bar_zero_volume;
use vike_store::HistoryStoreDataFusion;

const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Binance);
const SYMBOL: &str = "BTCUSDT";
const HOUR: i64 = 3_600_000; // 1h in epoch-ms

// Every price bar below is `flat_bar_zero_volume`: a flat OHLC at a constant price keeps the
// funding arithmetic exact (`charge = size · price · rate · mult`).

/// A row of the stored market funding series: a `perp_metrics` row carrying `funding_rate =
/// Some(rate)` at a funding-event `ts` (the shape the funding collector writes since decision 0328).
fn funding_row(ts: i64, rate: f64) -> vike_marketdata::PerpMetric {
    vike_marketdata::PerpMetric {
        ts,
        funding_rate: Some(rate),
        ..vike_marketdata::PerpMetric::default()
    }
}

/// A bar-mode buy-hold profile over `SYMBOL`; `extra_engine` injects `[run]` lines.
/// `snap_to_properties` stays OFF, so bars keep their bare symbol and the explicit
/// `strategy.params.symbol` routes buy_hold onto the same key `OrderBrokerSimulator` indexes the position by.
fn profile_toml(extra_engine: &str) -> String {
    format!(
        r#"
[data]
venue = "{VENUE}"
symbols = ["{SYMBOL}"]
kind = "bar"
interval = "1h"
from = "0"
to = "1000000000"

[account]
initial_capital = 100000.0

[run]
{extra_engine}

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
symbol = "{SYMBOL}"
"#
    )
}

/// THE CORRECTNESS PROOF: accrual fires ONCE PER EVENT, not once per bar. A held perp long over
/// 24 hourly bars with three funding events; the total funding charged is exactly the three
/// events' charges, not 24 bars' worth.
///
/// Events are at bars 8/12/16 — all AFTER the buy_hold market fills (submitted on bar 0, fills on
/// bar 1's NEXT-bar-open), so the 1.0-unit position is held through every event.
///   charge/event = size(1.0) · close(100.0) · rate(0.01) · mult(1.0) = 1.0
///   funding_paid = −(3 · 1.0) = −3.0   (a LONG PAYS positive funding; `funding_paid -= charge`)
#[test]
fn accrual_fires_once_per_event_not_per_bar() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());

    let price: Vec<Bar> = (0..24).map(|i| flat_bar_zero_volume(i * HOUR, 100.0)).collect();
    store
        .append_bars(
            VENUE,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &price,
            None,
        )
        .unwrap();

    let funding = vec![
        funding_row(8 * HOUR, 0.01),
        funding_row(12 * HOUR, 0.01),
        funding_row(16 * HOUR, 0.01),
    ];
    store.append_perp_metrics(VENUE, SYMBOL, &funding, None).unwrap();

    let profile = ProfileBacktest::from_toml_str(&profile_toml("attach_funding = true"))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    let result = run_backtest(&profile, store).unwrap();

    assert!(
        (result.funding_paid - (-3.0)).abs() < 1e-9,
        "expected -3.0 (3 events x 1.0), got {} — a per-BAR charge would be ~-16 (16 held bars)",
        result.funding_paid
    );
}

/// Off / absent / on-but-empty are all a no-op: no funding is ever charged.
#[test]
fn attach_funding_off_or_empty_is_a_noop() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());

    let price: Vec<Bar> = (0..24).map(|i| flat_bar_zero_volume(i * HOUR, 100.0)).collect();
    store
        .append_bars(
            VENUE,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &price,
            None,
        )
        .unwrap();
    // A funding series EXISTS, to prove the flag — not its mere presence — is what reads it.
    let funding = vec![funding_row(8 * HOUR, 0.01), funding_row(16 * HOUR, 0.01)];
    store.append_perp_metrics(VENUE, SYMBOL, &funding, None).unwrap();

    // flag OFF: the funding series is never read.
    let p = ProfileBacktest::from_toml_str(&profile_toml("attach_funding = false"))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    assert_eq!(run_backtest(&p, store.clone()).unwrap().funding_paid, 0.0, "off must not charge");

    // flag ABSENT: same.
    let p = ProfileBacktest::from_toml_str(&profile_toml(""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    assert_eq!(run_backtest(&p, store).unwrap().funding_paid, 0.0, "absent must not charge");
}

/// On, but no stored funding data at all: a warning, NEVER an error or a charge.
#[test]
fn attach_funding_on_with_no_funding_series_is_a_warn_noop() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());

    let price: Vec<Bar> = (0..24).map(|i| flat_bar_zero_volume(i * HOUR, 100.0)).collect();
    store
        .append_bars(
            VENUE,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &price,
            None,
        )
        .unwrap();
    // NO "funding" series is written — an absent series must load as empty, not error.

    let p = ProfileBacktest::from_toml_str(&profile_toml("attach_funding = true"))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    let result = run_backtest(&p, store).expect("absent funding data is a no-op, not an error");
    assert_eq!(result.funding_paid, 0.0, "no funding data must charge nothing");
}
