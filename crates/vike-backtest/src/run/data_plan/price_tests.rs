use super::*;
use crate::search::select::SearchMethod;
use vike_backtesthub_client::data_plan::PLAN_SCHEMA;
use vike_data::{SeriesCoverage, SeriesId};
use vike_marketdata::interval::BarInterval;
use vike_model::{SeriesOrigin, StoreKindId, Venue};

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const YEAR: i64 = 365 * DAY;

/// `symbol`'s bars at `interval`, one every `step` ms over `[0, span)`, as the plan joins them to the store's facts.
fn held(venue: Venue, symbol: &str, interval: &str, step: i64, span: i64) -> DataPlanSeries {
    let id = SeriesId::per_symbol(
        StoreKindId::Bar,
        SeriesOrigin::venue(venue),
        symbol,
        BarInterval::from_word(interval),
    );
    let rows = u64::try_from(span / step).unwrap();
    let coverage = SeriesCoverage {
        first_timestamp: 0,
        last_timestamp: span - step,
        rows,
        bytes: 1,
        parts: 1,
        dates: 1,
    };
    DataPlanSeries {
        id,
        role: DataPlanSeriesRole::Price,
        coverage: Some(coverage),
        missing: Vec::new(),
        input: None,
        conversion: None,
    }
}

/// A plan over `[0, to]` of `series`.
fn plan(series: Vec<DataPlanSeries>, to: i64) -> DataPlan {
    DataPlan {
        schema: PLAN_SCHEMA,
        store: "remote".to_string(),
        store_rung: None,
        store_rung_why: None,
        from_ms: Some(0),
        to_ms: Some(to),
        kind: "bar".to_string(),
        interval: "1m".to_string(),
        enumerable: true,
        gaps_unknown: false,
        series,
        notes: Vec::new(),
    }
}

fn stocks(n: usize) -> Vec<DataPlanSeries> {
    (0..n).map(|i| held(Venue::Alpaca, &format!("S{i}"), "1d", DAY, 10 * YEAR)).collect()
}

fn btc(interval: &str, step: i64, span: i64) -> DataPlan {
    plan(vec![held(Venue::Binance, "BTCUSDT", interval, step, span)], span - 1)
}

/// The sum of every instrument's passes.
fn passes(plan: &DataPlan, kind: &RunKind) -> u64 {
    run_events(plan, kind).iter().map(|i| i.passes).sum()
}

/// The owner's table of 2026-12-08, each row counted from its plan alone: the passes the old run price divided by
/// 100,000 events and rounded up (the units spec's 4.1: the same math without the ceil).
#[test]
fn the_owners_examples_count_their_raw_event_passes() {
    let backtest = |p: &DataPlan| passes(p, &RunKind::Backtest);
    assert_eq!(backtest(&plan(stocks(1), 10 * YEAR - 1)), 3_650, "1 stock, daily, 10y");
    assert_eq!(backtest(&plan(stocks(10), 10 * YEAR - 1)), 36_500, "a 10-stock portfolio");
    assert_eq!(backtest(&btc("1m", MINUTE, YEAR)), 525_600, "BTC 1m, 1y");
    assert_eq!(backtest(&btc("1m", MINUTE, 2 * YEAR)), 1_051_200, "BTC 1m, 2y");
    assert_eq!(backtest(&btc("4h", 4 * HOUR, 2 * YEAR)), 4_380, "BTC 4h, 2y");
    assert_eq!(backtest(&btc("1s", SECOND, 30 * DAY)), 2_592_000, "BTC 1s bars for a month");
    let sweep = RunKind::Sweep { variants: 160 };
    assert_eq!(
        passes(&plan(stocks(10), 10 * YEAR - 1), &sweep),
        160 * 36_500,
        "160 variants x 10 stocks"
    );
}

#[test]
fn each_instrument_carries_its_events_and_its_passes() {
    let rows = run_events(&btc("1m", MINUTE, YEAR), &RunKind::Sweep { variants: 3 });
    let [only] = &rows[..] else { panic!("one instrument: {rows:?}") };
    assert_eq!((only.symbol.as_str(), only.events, only.passes), ("BTCUSDT", 525_600, 3 * 525_600));
    assert_eq!(only.venue, SeriesOrigin::venue(Venue::Binance));
}

/// Half the held span is half the rows, counted from the store's facts with no bar read.
#[test]
fn a_window_counts_its_share_of_the_held_rows() {
    let mut first_year = btc("1m", MINUTE, 2 * YEAR);
    first_year.to_ms = Some(YEAR - 1);
    let rows = run_events(&first_year, &RunKind::Backtest);
    assert!(rows[0].events.abs_diff(525_600) <= 1, "{rows:?}");
    assert_eq!(rows[0].passes, rows[0].events);
    // A window the series does not reach holds none of its rows.
    first_year.from_ms = Some(3 * YEAR);
    first_year.to_ms = Some(4 * YEAR);
    let rows = run_events(&first_year, &RunKind::Backtest);
    assert_eq!((rows[0].events, rows[0].passes), (0, 0));
}

/// The detail tape is passed over with its instrument's bars; funding and a grouped series are read beside the run.
#[test]
fn the_detail_tape_counts_and_funding_and_a_group_do_not() {
    let mut detail = held(Venue::Binance, "BTCUSDT", "1m", MINUTE, YEAR);
    detail.role = DataPlanSeriesRole::Detail;
    let mut funding = held(Venue::Binance, "BTCUSDT", "1m", MINUTE, YEAR);
    funding.role = DataPlanSeriesRole::Funding;
    let mut grouped = held(Venue::Binance, "", "1m", MINUTE, YEAR);
    grouped.id.group = Some("all".to_string());
    let hourly = held(Venue::Binance, "BTCUSDT", "1h", HOUR, YEAR);
    let rows =
        run_events(&plan(vec![hourly, detail, funding, grouped], YEAR - 1), &RunKind::Backtest);
    let [only] = &rows[..] else { panic!("one instrument: {rows:?}") };
    assert_eq!((only.events, only.passes), (8_760 + 525_600, 8_760 + 525_600));
}

#[test]
fn a_run_answered_from_a_saved_one_passes_over_nothing() {
    let rows = run_events(&plan(stocks(10), 10 * YEAR - 1), &RunKind::Saved);
    assert!(rows.iter().all(|i| i.passes == 0 && i.events == 3_650), "{rows:?}");
}

/// A year of minute bars walked in `walk`, read as the backtesthub reads the profile: its passes.
fn walked(walk: &str) -> u64 {
    let toml = format!(
        r#"
[data]
venue = "binance"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "1m"
from = "0"
to = "{to}"

[account]
initial_capital = 1000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
symbol = "BTCUSDT"

[paramscan]
size.order_units = [1.0, 2.0]

[walkforward]
{walk}
"#,
        to = YEAR - 1
    );
    let profile =
        ProfileBacktest::from_toml_str(&toml).unwrap().with_stand_in(vike_strategy_lab::stand_in);
    let plan = btc("1m", MINUTE, YEAR);
    passes(&plan, &RunKind::of_profile(&profile, &plan, SearchMethod::Grid).unwrap())
}

/// `n_splits = 4` cuts five chunks of 105,120 bars: the fixed walk passes over its four test halves; the searched walk
/// adds its anchored train halves (1 to 4 chunks: ten chunks) once per grid point.
#[test]
fn a_walk_passes_per_window() {
    assert_eq!(walked("n_splits = 4"), 4 * 105_120);
    assert_eq!(walked("n_splits = 4\nsearch = \"paramscan\""), 4 * 105_120 + 2 * 10 * 105_120);
}

/// `groups = 6`, `test_groups = 2`: 15 splits, each passing over its 2 test groups of 87,600 bars, and when searched
/// its 350,400 training bars once per grid point.
#[test]
fn a_combinatorial_walk_passes_per_split() {
    assert_eq!(walked("groups = 6\ntest_groups = 2"), 30 * 87_600);
    assert_eq!(
        walked("groups = 6\ntest_groups = 2\nsearch = \"paramscan\""),
        30 * 87_600 + 15 * 2 * 350_400
    );
}

/// A walk's windows each pass over their share of the events times their passes, and a window of no steps none.
#[test]
fn a_walks_window_passes_over_its_share() {
    let year = btc("1m", MINUTE, YEAR);
    let windows = vec![RunWindow { steps: 25, times: 2 }, RunWindow { steps: 0, times: 9 }];
    let walk = RunKind::Walkforward { axis: 100, windows };
    assert_eq!(passes(&year, &walk), 2 * 131_400, "a quarter of the events, passed twice");
}

#[test]
fn choose_counts_the_splits() {
    assert_eq!((choose(6, 2), choose(4, 2), choose(2, 3), choose(5, 0)), (15, 6, 0, 1));
}
