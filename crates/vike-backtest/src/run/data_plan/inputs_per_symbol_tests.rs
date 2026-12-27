//! The short form `perp_metrics` in a run of several symbols (decision 0328's amendment of 2026-12-16): one series per
//! run symbol, planned and read through the harness, each symbol reading its own rows through
//! `OrderBroker::perp_metrics_of`, and a member with no row inside the window refused by its name.

use std::sync::{Arc, Mutex};

use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_marketdata::{Bar, PerpMetric};
use vike_model::{InputId, OrderBroker, SeriesOrigin, Strategy, Venue};
use vike_simulator::OrderBrokerSimulator;

use super::*;
use crate::run::data_plan::plan_data;
use crate::run::run_backtest;
use crate::run::strategy_builder::StrategyBuilder;
use vike_backtesthub_client::data_plan::DataPlanSeriesRole;

/// A UTC midnight.
const S: i64 = 19_675 * DAY;
const HALF: i64 = 1_800_000;
const EIGHT: i64 = 8 * 3_600_000;
const DAY: i64 = 86_400_000;
const SYMBOLS: [&str; 3] = ["BTCUSDT", "ETHUSDT", "SOLUSDT"];

/// Each symbol's funding rate, by its place in [`SYMBOLS`]: its rows say whose they are.
fn rate(k: usize) -> f64 {
    0.1 * (k + 1) as f64
}

/// A day of 30-minute bars of each of [`SYMBOLS`] from `S`, and the perp rows of the first `perps` of them: one
/// before the window and one at 8:00, each carrying its symbol's [`rate`].
fn store(perps: usize) -> Arc<HistoryStoreMemory> {
    let s = HistoryStoreMemory::new();
    let half = BarInterval::Time { count: 30, unit: TimeUnit::Minute };
    let bar = |ts| Bar {
        timestamp: ts,
        open: 100.0,
        high: 100.0,
        low: 100.0,
        close: 100.0,
        volume: 1.0,
        symbol: None,
    };
    let price: Vec<Bar> = (0..48).map(|i| bar(S + i * HALF)).collect();
    for (k, symbol) in SYMBOLS.iter().enumerate() {
        s.append_bars(SeriesOrigin::venue(Venue::Binance), symbol, half, &price, None).unwrap();
        if k < perps {
            let row = |ts| PerpMetric { ts, funding_rate: Some(rate(k)), ..PerpMetric::default() };
            let rows = [row(S - DAY), row(S + EIGHT)];
            s.append_perp_metrics(SeriesOrigin::venue(Venue::Binance), symbol, &rows, None)
                .unwrap();
        }
    }
    Arc::new(s)
}

/// What one decision read: its bar's open, its symbol, each run symbol's (by name) last funding rate and rows seen,
/// and how many rows the short form's PLACE answered.
type Look = (i64, String, Vec<(String, Option<f64>, usize)>, usize);
type Seen = Arc<Mutex<Vec<Look>>>;

/// Declares the short form and reads every run symbol's own perp by its id.
struct BasketReader(Seen);

impl Strategy<OrderBrokerSimulator> for BasketReader {
    fn inputs(&self) -> Vec<String> {
        vec!["perp_metrics".to_string()]
    }
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, bar: &Bar) {
        let each = b
            .symbols()
            .map(|id| {
                let rows = b.perp_metrics_of(id).len();
                let last = b.perp_metric_of(id).and_then(|r| r.funding_rate);
                (b.symbol_name(id).to_string(), last, rows)
            })
            .collect();
        let symbol = bar.symbol.map(|s| s.as_str().to_string()).unwrap_or_default();
        let place = b.perp_metrics(InputId::nth(0)).len();
        self.0.lock().unwrap().push((bar.timestamp, symbol, each, place));
    }
}

/// A bar run of one day over the three symbols whose strategy reads its symbols' perp metrics.
fn basket(seen: &Seen) -> ProfileBacktest {
    let toml = format!(
        "[data]\nkind = \"bar\"\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\", \"ETHUSDT\", \"SOLUSDT\"]\n\
         interval = \"30m\"\nfrom = \"{S}\"\nto = \"{}\"\n\n[account]\ninitial_capital = 10000.0\n\n[run]\n\
         attach_funding = false\n\n[strategy]\nfile = \"other/input_reader.rs\"\n",
        S + DAY - 1
    );
    let mut p = ProfileBacktest::from_toml_str(&toml)
        .unwrap_or_else(|e| panic!("{e}\n{toml}"))
        .with_stand_in(vike_strategy_lab::stand_in);
    let seen = Arc::clone(seen);
    p.strategy.as_mut().unwrap().builder =
        Some(StrategyBuilder::new(move |_| Ok(Box::new(BasketReader(Arc::clone(&seen))))));
    p
}

/// **The short form plans one series per run symbol** (`data.explain` too), each its symbol's own perp on its venue.
#[test]
fn the_short_form_plans_one_perp_metrics_series_per_run_symbol() {
    let p = basket(&Seen::default());
    let inputs = resolve_inputs(&p, &["perp_metrics".to_string()]).unwrap();
    let read: Vec<(String, Option<String>)> =
        inputs.iter().map(|i| (i.spec(), i.of_symbol.clone())).collect();
    let want: Vec<(String, Option<String>)> = SYMBOLS
        .iter()
        .map(|s| (format!("perp_metrics:binance:{s}"), Some(s.to_string())))
        .collect();
    assert_eq!(read, want);
    assert!(inputs.iter().all(|i| i.name == "perp_metrics" && i.interval_ms == 0));
    let held = store(3);
    let plan = plan_data(&p, &declared_inputs(&p).unwrap(), held.as_ref(), "test", None).unwrap();
    let rows = plan.series.iter().filter(|s| s.role == DataPlanSeriesRole::Input).count();
    assert_eq!(rows, 3, "one input row per symbol");
}

/// **Each symbol reads its own rows** through `perp_metrics_of`, under the as-of rule (the 8:00 row once a close
/// reaches it), and the short form's place answers none: three series carry its name.
#[test]
fn each_run_symbol_reads_its_own_perp_metrics() {
    let seen = Seen::default();
    run_backtest(&basket(&seen), store(3) as Arc<dyn HistoryStore + Send + Sync>).expect("the run");
    let looks = seen.lock().unwrap().clone();
    assert_eq!(looks.len(), 3 * 48, "every symbol's every bar");
    for (ts, symbol, each, place) in &looks {
        assert_eq!(*place, 0, "the short form's place reads no one series ({symbol} at {ts})");
        let rows = if ts + HALF >= S + EIGHT { 2 } else { 1 };
        let want: Vec<(String, Option<f64>, usize)> =
            SYMBOLS.iter().enumerate().map(|(k, s)| (s.to_string(), Some(rate(k)), rows)).collect();
        assert_eq!(each, &want, "{symbol} at {ts}");
    }
}

/// **A member with no row inside the window refuses the run by its name**, before the strategy runs, and the members
/// that hold rows are not named.
#[test]
fn a_run_symbol_without_perp_metrics_is_refused_by_name() {
    let seen = Seen::default();
    let err = run_backtest(&basket(&seen), store(2) as Arc<dyn HistoryStore + Send + Sync>)
        .unwrap_err()
        .to_string();
    assert!(err.contains("Nothing ran"), "{err}");
    let line = "input \"perp_metrics\" (read as \"perp_metrics:binance:SOLUSDT\"): the store holds no \
                perp_metrics row of binance SOLUSDT inside the window";
    assert!(err.contains(line), "{err}");
    assert_eq!(err.matches("input \"perp_metrics\"").count(), 1, "the one member named: {err}");
    assert!(seen.lock().unwrap().is_empty(), "the strategy never ran");
}
