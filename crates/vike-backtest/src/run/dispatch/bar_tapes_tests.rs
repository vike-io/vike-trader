use super::*;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{SeriesOrigin, Venue};

use vike_data::{HistoryStoreError, TimestampRange};
use vike_marketdata::TickTrade;
use vike_model::params::ParamValue;

use crate::run::data_notes::NoteBacktestEvents;
use crate::run::profile::EventsEngine;
use crate::run::tick_replay::SeriesKind;
use crate::run::{KeptRows, StrategySource, run_backtest};
use crate::search::optimize::{SearchEvaluator, SearchEvaluatorStore};
use crate::search::paramscan::{
    ParamscanExecution, expand_paramscan_overrides, profile_with_overrides,
};
use vike_analytics::paramscan::RankMetric;
use vike_analytics::record::DataWarning;

const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Bybit);
const SYMBOL: &str = "BTCUSDT";
/// 2023-11-15 00:00 UTC.
const DAY0: i64 = 1_700_006_400_000;
const DAY: i64 = 86_400_000;
const MINUTE: i64 = 60_000;

/// A long-or-short SMA cross whose fast length is the searched param, so the points part.
const SCRIPT: &str = r#"
let fast = param("fast", 5.0);
fn on_bar(strategy) {
    let f = sma(fast.to_int()); let s = sma(20);
    if s.is_nan() { return; }
    if f > s {
        strategy.entry(Long).size(1.0);
    } else {
        strategy.entry(Short).size(1.0);
    }
}
"#;

/// One series' synthetic history, counting the reads of it: `1m` bars (and the `5m` bars they make), an 8-hourly
/// funding series (its `perp_metrics` rows), and a trade tape counted from its first trade. Any other read is empty
/// and not counted.
struct SweepBars {
    minutes: Vec<Bar>,
    funding: Vec<vike_marketdata::PerpMetric>,
    trades: Vec<TickTrade>,
    reads: AtomicUsize,
}

impl SweepBars {
    fn days(days: i64) -> Arc<SweepBars> {
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as f64 / (1u64 << 31) as f64 - 0.5
        };
        let mut price = 37_000.0;
        let minutes = (0..days * DAY / MINUTE)
            .map(|i| {
                let open = price;
                price += next() * 40.0;
                let (high, low) = (open.max(price) + 5.0, open.min(price) - 5.0);
                Bar::ohlcv(DAY0 + i * MINUTE, open, high, low, price, 1.0 + next().abs())
            })
            .collect();
        let funding = (0..days * 3)
            .map(|i| vike_marketdata::PerpMetric {
                ts: DAY0 + i * 8 * 3_600_000,
                funding_rate: Some(0.0001 * next()),
                ..vike_marketdata::PerpMetric::default()
            })
            .collect();
        let trades = (0..days * 3_000)
            .map(|i| TickTrade {
                timestamp: DAY0 + i * (DAY / 3_000),
                local_timestamp: 0,
                price: {
                    price += next() * 10.0;
                    price
                },
                size: 0.01,
                is_buyer_maker: next() > 0.0,
                symbol: SYMBOL.into(),
            })
            .collect();
        Arc::new(SweepBars { minutes, funding, trades, reads: AtomicUsize::new(0) })
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

fn within(range: TimestampRange, t: i64) -> bool {
    range.start.is_none_or(|s| t >= s) && range.end.is_none_or(|e| t <= e)
}

impl HistoryStore for SweepBars {
    fn load_bars(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: TimestampRange,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        let bars = match (venue == VENUE && symbol == SYMBOL, interval) {
            (true, BarInterval::Time { count: 1, unit: TimeUnit::Minute }) => self.minutes.clone(),
            (true, BarInterval::Time { count: 5, unit: TimeUnit::Minute }) => {
                vike_marketdata::resample(&self.minutes, 5 * MINUTE)
            }
            _ => return Ok(Vec::new()),
        };
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(bars.into_iter().filter(|b| within(range, b.timestamp)).collect())
    }
    fn scan_perp_metrics(
        &self,
        venue: SeriesOrigin,
        symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<vike_marketdata::PerpMetric>, HistoryStoreError> {
        if venue != VENUE || symbol != SYMBOL {
            return Ok(Vec::new());
        }
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.funding.iter().filter(|r| within(range, r.ts)).copied().collect())
    }
    fn scan_trades(
        &self,
        _venue: SeriesOrigin,
        _symbol: &str,
        range: TimestampRange,
    ) -> Result<Vec<TickTrade>, HistoryStoreError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(self.trades.iter().filter(|t| within(range, t.timestamp)).cloned().collect())
    }
    fn trade_ordinal(
        &self,
        _venue: SeriesOrigin,
        _symbol: &str,
        at: i64,
    ) -> Result<Option<i64>, HistoryStoreError> {
        Ok(Some(self.trades.partition_point(|t| t.timestamp < at) as i64))
    }
    vike_data::hist_store_stubs!(inert: writes, scan_quotes, scan_book_updates,
        scan_symbol_properties, scan_equity, scan_exec_fills, scan_exec_orders);
}

/// [`SCRIPT`] searched over `fast` on [`SYMBOL`]'s `interval` bars over `[DAY0, DAY0 + days)`, `extra` added to
/// its `[data]` and `engine` after its `[account]` keys (account keys, then whole tables).
fn swept(interval: &str, days: i64, extra: &str, engine: &str) -> ProfileBacktest {
    let text = format!(
        r#"
[data]
venue = "{VENUE}"
symbols = ["{SYMBOL}"]
kind = "bar"
interval = "{interval}"
from = "{DAY0}"
to = "{}"
{extra}

[account]
initial_capital = 1000000.0
{engine}

[strategy]
file = "sweep.rhai"

[paramscan]
fast = [3.0, 5.0, 8.0, 13.0]
"#,
        DAY0 + days * DAY - 1
    );
    let mut profile = ProfileBacktest::from_toml_str(&text).expect("the sweep profile loads");
    profile.strategy.as_mut().unwrap().source = Some(StrategySource::of(SCRIPT.to_string()));
    profile
}

/// `base`'s sweep on the bounded pool against each of its points run alone (`run_backtest`: its own load and its own
/// parse of the script), on the engine `base` names (the core's record says so in a line): every point's whole record
/// is the point's alone, and the WHOLE sweep reads the store as often as ONE run does (its bars loaded once while the
/// other workers waited). Answers how many distinct records the points made.
fn sweep_against_each_point_alone(base: &ProfileBacktest, history: &Arc<SweepBars>) -> usize {
    let on_core = base.events_engine().expect("a known word") == EventsEngine::Core;
    let unread = DataWarning::of(&NoteBacktestEvents::CoreForecastsUnread);
    let store: Arc<dyn HistoryStore + Send + Sync> = history.clone();
    let (rank, parallel) = (RankMetric::Sharpe, ParamscanExecution::Parallel);
    let sweep =
        SearchEvaluatorStore::classic(base, Arc::clone(&store), rank, parallel).with_results();
    let points = expand_paramscan_overrides(base).expect("the grid expands");
    assert_eq!(points.len(), 4);
    for point in sweep.evaluate(points.clone()) {
        assert!(point.row.error.is_none(), "{:?}: {:?}", point.row.overrides, point.row.error);
    }
    let swept_reads = history.reads();
    assert!(swept_reads > 0, "the sweep read its bars");
    let mut swept = sweep.take_results();
    let mut records = BTreeSet::new();
    for point in points {
        let before = history.reads();
        let (mut profile, _) = profile_with_overrides(base, point.clone());
        profile.strategy.as_mut().unwrap().source = Some(StrategySource::of(SCRIPT.to_string()));
        let alone = run_backtest(&profile, Arc::clone(&store)).expect("it runs alone");
        assert_eq!(alone.data_warnings.contains(&unread), on_core, "{point:?}: the engine named");
        assert_eq!(
            history.reads() - before,
            swept_reads,
            "the whole sweep read what one run reads"
        );
        let point_of_sweep = swept.remove(&point).expect("the sweep kept the point");
        let alone_record = format!("{alone:?}");
        assert_eq!(format!("{point_of_sweep:?}"), alone_record, "{point:?}");
        records.insert(alone_record);
    }
    records.len()
}

/// **A bar sweep loads its bars once, and each point is that point run alone**, record for record (trades, curve and
/// its stamps, equity, commissions, funding, warnings): time bars with their intrabar detail tape, the funding schedule and
/// an operator's split (its report line said once).
#[test]
fn a_bar_sweep_loads_once_and_each_point_is_that_point_run_alone() {
    let history = SweepBars::days(3);
    let mut base = swept("5m", 3, "detail_interval = \"1m\"", "[run]\nattach_funding = true");
    let split = StockSplit {
        venue: VENUE.to_string(),
        symbol: SYMBOL.to_string(),
        date: "2023-11-16".to_string(),
        ratio: 2.0,
    };
    base.kept = KeptRows { splits: vec![split], ..KeptRows::default() };
    assert!(sweep_against_each_point_alone(&base, &history) > 1, "the points part");
}

/// ...and on the core (`run.events = "core"`, on a margin account: the core carries no spot law), each point is that
/// point's own run on the core, over the one load: the detail tape, the funding schedule and the split as above.
#[test]
fn a_bar_sweep_loads_once_and_each_point_is_that_point_run_alone_on_the_core() {
    let history = SweepBars::days(3);
    let account = "margin_mode = \"Cross\"\n[run]\nattach_funding = true\nevents = \"core\"";
    let mut base = swept("5m", 3, "detail_interval = \"1m\"", account);
    let split = StockSplit {
        venue: VENUE.to_string(),
        symbol: SYMBOL.to_string(),
        date: "2023-11-16".to_string(),
        ratio: 2.0,
    };
    base.kept = KeptRows { splits: vec![split], ..KeptRows::default() };
    assert!(sweep_against_each_point_alone(&base, &history) > 1, "the points part");
}

/// ...and a trade-count sweep (`"60t"`, decision 0315) folds the tape once: each point is that point run alone.
#[test]
fn a_count_bar_sweep_folds_the_tape_once_and_each_point_is_that_point_run_alone() {
    let history = SweepBars::days(6);
    assert!(sweep_against_each_point_alone(&swept("60t", 6, "", ""), &history) > 1);
}

/// **The key is every data input a load reads and nothing of the run** (`BarKey`): a profile that differs in ONE of
/// them never shares the first's bars; one that differs only in what the RUN reads does.
#[test]
fn the_key_is_every_data_input_and_nothing_of_the_run() {
    let base = swept("5m", 3, "detail_interval = \"1m\"", "[run]\nattach_funding = true");
    let first = BarKey::of(&base);
    type Change = fn(&mut ProfileBacktest);
    let data: [(&str, Change); 15] = [
        ("venue", |p| p.data.venue = Some("okx".to_string())),
        ("symbols", |p| p.data.symbols = vec!["ETHUSDT".to_string()]),
        ("market", |p| p.data.market = Some("binance".to_string())),
        ("series", |p| p.data.series = vec![ProfileDataSeries::new(VENUE.word(), SYMBOL)]),
        ("reference", |p| {
            p.data.reference = vec![ProfileDataReference {
                venue: "okx".to_string(),
                symbol: SYMBOL.to_string(),
                kind: SeriesKind::Quote,
                trade: true,
                delay_ms: None,
            }]
        }),
        ("interval", |p| p.data.interval = "15m".to_string()),
        ("from", |p| p.data.from = (DAY0 + DAY).to_string()),
        ("to", |p| p.data.to = (DAY0 + DAY).to_string()),
        ("detail_interval", |p| p.data.detail_interval = None),
        ("source", |p| p.data.source = Some("recorder".to_string())),
        ("file", |p| p.data.file = Some("bars.csv".to_string())),
        ("file_format", |p| p.data.file_format = Some(CsvBarsFormatWords::default())),
        ("run.attach_funding", |p| p.run.attach_funding = None),
        ("a split", |p| {
            p.kept.splits = vec![StockSplit {
                venue: VENUE.to_string(),
                symbol: SYMBOL.to_string(),
                date: "2023-11-16".to_string(),
                ratio: 2.0,
            }]
        }),
        ("base_dir", |p| p.base_dir = Some(PathBuf::from("elsewhere"))),
    ];
    for (named, change) in data {
        let mut changed = base.clone();
        change(&mut changed);
        assert!(BarKey::of(&changed) != first, "{named}: bars of its own");
    }
    let run_half: [(&str, Change); 3] = [
        ("a strategy param", |p| {
            p.strategy.as_mut().unwrap().params.insert("fast", ParamValue::Float(21.0));
        }),
        ("account.initial_capital", |p| p.account.initial_capital = 5.0),
        ("data.warmup", |p| p.data.warmup = Some("10bars".to_string())),
    ];
    for (named, change) in run_half {
        let mut changed = base.clone();
        change(&mut changed);
        assert!(BarKey::of(&changed) == first, "{named} is the run's");
    }
}

/// A store whose every read fails, as a datahub that went away answers.
struct Gone;

fn gone(verb: &'static str) -> HistoryStoreError {
    HistoryStoreError::Query(format!("{verb}: the datahub went away"))
}

impl HistoryStore for Gone {
    vike_data::hist_store_stubs!(refuse(gone): all);
}

/// **A failed load keeps nothing; the next point loads, and the one after shares**: the single flight's failure rule.
#[test]
fn a_failed_load_keeps_nothing_then_one_loads_and_the_next_shares() {
    let tapes = BarTapes::default();
    let failing: Arc<dyn HistoryStore + Send + Sync> = Arc::new(Gone);
    let profile = swept("5m", 3, "", "");
    assert!(tapes.bars(&profile, &failing).is_err(), "the failure is the point's");
    assert_eq!(tapes.loaded(), 0, "a failed load keeps nothing");
    let store: Arc<dyn HistoryStore + Send + Sync> = SweepBars::days(3);
    let first = tapes.bars(&profile, &store).expect("the next point loads");
    let second = tapes.bars(&profile, &store).expect("the one after shares");
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(tapes.loaded(), 1);
}
