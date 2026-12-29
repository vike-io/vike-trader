//! **A Studio's runs over a real socket, as the Studio sends them since its own verbs were retired** (the
//! research-cloud plan's row 5.4): an unsaved Rhai buffer saved as a DRAFT file (`vike_strategy::file::draft`) and run through the
//! profile verbs, summarized (decision 0078's amendments of 2026-11-16 and 2026-12-10). A Run's trades page back whole
//! and in close order and its curve keeps each point's time; its results table rides without trades or curves; a
//! walk-forward answers its windows with the stitched curve thinned and timed; a search's point, run alone as its own
//! profile (`vike_studio_core::studio_profile::point_profile`), is that point; and the funding switch is a profile key.
//!
//! Hermetic: an ephemeral listener over a `HistoryStoreDataFusion` seeded on a temp dir. The held runs are each
//! daemon's own (`vike_backtesthub`'s `run_summary`, newest 8 kept), and each test here starts its own daemon and makes
//! fewer than 8 of them.

use std::path::Path;
use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use tempfile::TempDir;
use vike_analytics::metric_catalog::MetricId;
use vike_backtesthub::test_support::{rhai_draft_profile, spawn_hub_over, spawn_server_over};
use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::client::ParamscanProfileAnswer;
use vike_backtesthub_client::summary::{CURVE_POINTS, TRADES_PAGE_SIZE, downsample};
use vike_data::{HistoryStore, TimestampRange};
use vike_model::params::{ParamValue, Params};
use vike_store::HistoryStoreDataFusion;
use vike_studio_core::DataSlice;
use vike_studio_core::studio_profile::{
    StudioProfileRun, StudioProfileStrategy, point_profile, slice_profile_text,
};
use vike_studio_core::test_support::cross_script::LONG_CROSS_SCRIPT;
use vike_studio_core::test_support::sweep_script::SWEEP_SCRIPT;
use vike_studio_core::test_support::walk::random_walk_bars;

/// 3,000 one-minute bars of a deterministic walk: more than [`CURVE_POINTS`], so the curve is thinned.
fn seeded_bar_store() -> (TempDir, Arc<dyn HistoryStore + Send + Sync>) {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let bars = random_walk_bars(3_000, 60_000, Some("BTCUSDT"));
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &bars,
            None,
        )
        .unwrap();
    (dir, Arc::new(store))
}

/// A hub over the seeded bars reading its strategy files (the Studio's drafts) under `strategies`.
fn hub(strategies: &Path) -> (TempDir, BacktesthubClient) {
    let (dir, store) = seeded_bar_store();
    let addr = spawn_hub_over(store, strategies.to_path_buf());
    (dir, BacktesthubClient::connect(addr).expect("connect"))
}

/// The profile of `file` over the seeded slice (binance `BTCUSDT` 1m, unbounded) at `params`, run as `run`: what the
/// Studio writes.
fn studio_profile(file: &str, params: &Params, run: StudioProfileRun<'_>) -> String {
    let slice = DataSlice::bars("binance", "BTCUSDT", "1m", TimestampRange::all());
    let strategy = StudioProfileStrategy { file, sdk: None, params };
    slice_profile_text(&slice, None, false, strategy, run).expect("a profile")
}

/// A Studio Run of an unsaved buffer: its summary keeps each kept point's time over the whole curve, its trades page
/// back whole and in close order, and its whole curve reads back page by page.
#[test]
fn a_run_of_a_draft_is_summarized_and_its_trades_and_curve_page_back() {
    let strategies = tempfile::tempdir().unwrap();
    let (_dir, mut client) = hub(strategies.path());
    let profile = rhai_draft_profile(strategies.path(), LONG_CROSS_SCRIPT);
    let remote = client.run_backtest_summary(&profile).expect("the summary");
    assert!(!remote.run.is_empty());
    assert!(remote.strategy_file.starts_with("drafts/"), "{}", remote.strategy_file);
    assert_eq!(remote.curve_len, 3_000);
    assert!(remote.curve.len() <= CURVE_POINTS + 4);
    let (equity, timestamp) = client.read_whole_curve(&remote.run).expect("the whole curve");
    assert_eq!((equity.len(), timestamp.len()), (3_000, 3_000));
    // The curve's times (2026-11-20): each kept point's own, rising, from the slice's first bar to its last.
    let kept: Vec<i64> = remote.curve.iter().map(|&(step, _)| timestamp[step]).collect();
    assert_eq!(remote.curve_timestamp, kept);
    assert!(remote.curve_timestamp.windows(2).all(|pair| pair[0] < pair[1]));
    let bars = random_walk_bars(3_000, 60_000, Some("BTCUSDT"));
    let window = (bars[0].timestamp, bars[bars.len() - 1].timestamp);
    let ends = (remote.curve_timestamp[0], remote.curve_timestamp[remote.curve.len() - 1]);
    assert_eq!(ends, window, "the curve's times span the run's window");
    assert!(remote.n_trades > 0, "the cross trades over the walk");
    let mut paged = Vec::new();
    for page in 0.. {
        let cut = client.read_trades(&remote.run, None, page, TRADES_PAGE_SIZE).expect("a page");
        assert_eq!(cut.total, remote.n_trades);
        if cut.trades.is_empty() {
            break;
        }
        paged.extend(cut.trades);
    }
    assert_eq!(paged.len(), remote.n_trades, "the pages, joined, are every trade once");
    assert!(paged.windows(2).all(|pair| pair[0].exit_timestamp <= pair[1].exit_timestamp));
    let gone =
        client.read_trades("0-0", None, 0, TRADES_PAGE_SIZE).expect_err("not held").to_string();
    assert!(gone.contains("no summarized run"), "{gone}");
    let pages = client.read_curve(&remote.run, 0, 1_000).expect("a page");
    assert_eq!((pages.total, pages.equity.len()), (3_000, 1_000), "a page is one page");
}

/// A summary carries its RESULTS TABLE for a comparison (decision 0078's amendment, the owner's word of 2026-11-19):
/// without its trades and curves, and small.
#[test]
fn a_summary_carries_the_results_table_without_trades_or_curves() {
    let strategies = tempfile::tempdir().unwrap();
    let (_dir, mut client) = hub(strategies.path());
    let profile = rhai_draft_profile(strategies.path(), LONG_CROSS_SCRIPT);
    let remote = client.run_backtest_summary(&profile).expect("the summary");
    let results = remote.results.as_ref().expect("this server sends the results table");
    assert_eq!(results.n_trades, remote.n_trades);
    assert!(results.n_trades > 0, "the cross trades over the walk");
    let closed = results.closed_trades.as_ref().expect("the closed-trade statistics");
    assert!(
        closed.trades.is_empty()
            && closed.open_trades.is_empty()
            && closed.buy_hold_curve.is_empty()
    );
    let bytes = serde_json::to_vec(results).expect("encodes").len();
    eprintln!("the results table of a {}-trade run: {bytes} bytes", results.n_trades);
    // 8 KiB since 2026-11-19 (decision 0078's amendment of that day): the table carries its run's closed-trade
    // statistics.
    assert!(bytes < 8_192, "a row of the compare table costs a few kilobytes at most: {bytes}");
}

/// A summarized walk-forward of a draft answers its steps and overall results as the plain walk does, its stitched
/// curve thinned, each window's times its bars', and each kept sample's time (which the plain report drops).
/// Compared as their JSON: a results' source and period do not cross the wire.
#[test]
fn a_summarized_walk_forward_is_the_plain_walk_with_its_curve_thinned_and_timed() {
    let strategies = tempfile::tempdir().unwrap();
    let (_dir, mut client) = hub(strategies.path());
    let draft = vike_strategy::file::draft::draft_of(LONG_CROSS_SCRIPT, &[]).expect("a draft");
    std::fs::create_dir_all(strategies.path().join("drafts")).unwrap();
    std::fs::write(strategies.path().join(&draft.file), &draft.text).unwrap();
    let walk = StudioProfileRun::Walkforward { n_splits: 2, grid: &[] };
    let profile = studio_profile(&draft.file, &Params::new(), walk);

    let plain: serde_json::Value =
        serde_json::from_str(&client.run_walkforward_profile(&profile).expect("the plain walk"))
            .expect("its report");
    let remote = client.run_walkforward_profile_summary(&profile).expect("the summarized walk");
    assert_eq!(serde_json::to_value(&remote.steps).unwrap(), plain["steps"]);
    assert_eq!(serde_json::to_value(&remote.overall).unwrap(), plain["overall"]);
    assert_eq!(remote.steps.len(), 2);
    let whole: Vec<f64> = serde_json::from_value(plain["equity_curve"].clone()).expect("a curve");
    assert_eq!(remote.equity_curve_len, whole.len());
    assert_eq!(remote.equity_curve, downsample(&whole, CURVE_POINTS));

    // The window times (2026-11-20): each half's first and last bar, as its bar range says.
    let bars = random_walk_bars(3_000, 60_000, Some("BTCUSDT"));
    for step in &remote.steps {
        let (start, end) = step.test_range;
        let times = step.window_times.expect("every window holds bars");
        assert_eq!(
            (times.test_start, times.test_end),
            (bars[start].timestamp, bars[end - 1].timestamp)
        );
        assert_eq!(
            times.train_end,
            Some(bars[start - 1].timestamp),
            "the train half ends where the test begins"
        );
        assert_eq!(
            times.train_start,
            Some(bars[0].timestamp),
            "the anchored walk trains from the first bar"
        );
    }
    // The stitched curve's times: rising, inside the tested bars.
    let kept = &remote.equity_curve_timestamp;
    assert_eq!(kept.len(), remote.equity_curve.len());
    assert!(kept.windows(2).all(|pair| pair[0] <= pair[1]), "{kept:?}");
    let first_tested = bars[remote.steps[0].test_range.0].timestamp;
    assert_eq!((kept[0], kept[kept.len() - 1]), (first_tested, bars[bars.len() - 1].timestamp));
}

/// **A search's point, opened, IS that point** (the Studio's Sweep since row 5.4): the point's own profile
/// (`point_profile`, the search's profile at the point's overrides with no grid) run alone answers the very final
/// equity and trade count the search's row carries, the commission and slippage among its overrides priced as
/// strategy params; and the overrides take effect (the bare draft runs another curve).
#[test]
fn a_search_point_run_alone_is_the_same_point() {
    let strategies = tempfile::tempdir().unwrap();
    let (_dir, mut client) = hub(strategies.path());
    let draft = vike_strategy::file::draft::draft_of(SWEEP_SCRIPT, &["fast"]).expect("a draft");
    std::fs::create_dir_all(strategies.path().join("drafts")).unwrap();
    std::fs::write(strategies.path().join(&draft.file), &draft.text).unwrap();
    let grid = vec![
        ("fast".to_string(), vec![ParamValue::Float(7.0), ParamValue::Float(9.0)]),
        ("commission.percent".to_string(), vec![ParamValue::Float(0.1)]),
        ("slippage.percent".to_string(), vec![ParamValue::Float(0.05)]),
    ];
    let search = studio_profile(&draft.file, &Params::new(), StudioProfileRun::Paramscan(&grid));
    let ParamscanProfileAnswer::Summary(scan) =
        client.run_paramscan_profile_answer(&search, None, None, false).expect("the search")
    else {
        panic!("this backtesthub advertises the summary");
    };
    let nine = ("fast".to_string(), ParamValue::Float(9.0));
    // A row's overrides are its values under the search's names (protocol 10's axes), as the Studio zips them.
    let overrides = |row: &vike_backtesthub_client::summary::ParamscanRowSummaryWire| {
        vike_backtesthub_client::summary::point_overrides(&scan.axes, &row.values)
    };
    let row = scan.rows.iter().find(|row| overrides(row).contains(&nine)).expect("fast = 9");
    let table = row.report.as_ref().expect("the point ran");

    let point = point_profile(&search, &overrides(row)).expect("its profile");
    let run = client.run_backtest_summary(&point).expect("the point alone");
    let metric = |id| table.metric(id).expect("recorded");
    assert_eq!(run.final_equity.to_bits(), metric(MetricId::FinalEquity).to_bits(), "its equity");
    assert_eq!(run.n_trades as f64, metric(MetricId::NTrades), "and its trades");
    let stamp = run.cost_model.as_ref().expect("a single run is stamped");
    assert_eq!(stamp.source, "override", "the commission param priced it");
    assert!(stamp.commissions_paid > 0.0, "{stamp:?}");

    let bare = studio_profile(&draft.file, &Params::new(), StudioProfileRun::Single);
    let plain = client.run_backtest_summary(&bare).expect("the bare draft");
    assert_ne!(
        plain.final_equity.to_bits(),
        run.final_equity.to_bits(),
        "the overrides took effect"
    );
}

/// [`LONG_CROSS_SCRIPT`] stating no size on its entry, so each entry takes the run's trade size.
const UNSIZED_LONG_CROSS: &str = r#"
fn on_bar(strategy) {
    let f = sma(5); let s = sma(20);
    if s.is_nan() { return; }
    if f > s {
        strategy.entry(Long).label("Long");
    } else if strategy.position() > 0.0 {
        strategy.close(Long);
    }
}
"#;

/// **A Studio size sweep sweeps the size** (the owner's «yes» of 2026-12-27): the draft of a buffer whose grid varies
/// `size.order_units` declares the `size` param, so the scan is not refused as an undeclared axis, and each point runs
/// at its own size: the same signals, so the same trade count, at another size, so another final equity.
#[test]
fn a_studio_size_sweep_runs_each_point_at_its_own_size() {
    let strategies = tempfile::tempdir().unwrap();
    let (_dir, mut client) = hub(strategies.path());
    let axis = "size.order_units";
    let draft = vike_strategy::file::draft::draft_of(UNSIZED_LONG_CROSS, &[axis]).expect("a draft");
    std::fs::create_dir_all(strategies.path().join("drafts")).unwrap();
    std::fs::write(strategies.path().join(&draft.file), &draft.text).unwrap();
    let grid = vec![(axis.to_string(), vec![ParamValue::Float(1.0), ParamValue::Float(2.0)])];
    let search = studio_profile(&draft.file, &Params::new(), StudioProfileRun::Paramscan(&grid));
    let ParamscanProfileAnswer::Summary(scan) = client
        .run_paramscan_profile_answer(&search, None, None, false)
        .expect("a size axis the draft declares is not refused")
    else {
        panic!("this backtesthub advertises the summary");
    };
    assert_eq!(scan.rows.len(), 2, "both points ran");
    let at = |units: f64| {
        let point = [(axis.to_string(), ParamValue::Float(units))];
        let row = scan
            .rows
            .iter()
            .find(|row| {
                vike_backtesthub_client::summary::point_overrides(&scan.axes, &row.values) == point
            })
            .expect("the point");
        let chosen = row.trade_size.expect("the point's size");
        assert_eq!(chosen.size, vike_model::order_units(units), "the point's own size");
        assert_eq!(chosen.from, vike_model::TradeSizeFrom::Run);
        let table = row.report.as_ref().expect("the point ran");
        let metric = |id| table.metric(id).expect("recorded");
        (metric(MetricId::NTrades), metric(MetricId::FinalEquity))
    };
    let (one, two) = (at(1.0), at(2.0));
    assert!(one.0 > 0.0, "the cross trades over the walk");
    assert_eq!(one.0, two.0, "the same signals at both sizes");
    assert_ne!(one.1.to_bits(), two.1.to_bits(), "another size, another final equity");
}

/// The Studio's funding switch is the profile's `[run] attach_funding` (2026-11-20): the same perpetual slice pays
/// its stored funding with the switch on and none with it off (the key absent, as the Studio writes it).
#[test]
fn a_run_with_its_funding_switch_off_pays_no_funding_over_the_wire() {
    use vike_marketdata::Bar;
    use vike_marketdata::test_support::flat_bar_zero_volume;
    const HOUR: i64 = 3_600_000;
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let ramp: Vec<Bar> = (0..48)
        .map(|i| {
            let (open, close) = (100.0 + i as f64, 101.0 + i as f64);
            Bar { open, high: close, low: open, close, ..flat_bar_zero_volume(i * HOUR, open) }
        })
        .collect();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Bybit),
            "BTCUSDT.P",
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &ramp,
            None,
        )
        .unwrap();
    let funding: Vec<vike_marketdata::PerpMetric> = (1..=5)
        .map(|k| vike_marketdata::PerpMetric {
            ts: k * 8 * HOUR,
            funding_rate: Some(1e-4 * k as f64),
            ..vike_marketdata::PerpMetric::default()
        })
        .collect();
    store
        .append_perp_metrics(SeriesOrigin::venue(Venue::Bybit), "BTCUSDT.P", &funding, None)
        .unwrap();
    let addr = spawn_server_over(Arc::new(store), vike_strategy_lab::stand_in);
    let mut client = BacktesthubClient::connect(addr).expect("connect");
    let mut params = Params::new();
    let units: Params = [("order_units", ParamValue::Float(1.0))].into_iter().collect();
    params.insert("size", ParamValue::Table(units));
    params.insert("symbol", ParamValue::Str("BTCUSDT.P".to_string()));
    let slice = DataSlice::bars("bybit", "BTCUSDT.P", "1h", TimestampRange::all());
    let mut run = |attach_funding: bool| {
        let strategy =
            StudioProfileStrategy { file: "trend/buy_hold.rs", sdk: None, params: &params };
        let profile =
            slice_profile_text(&slice, None, attach_funding, strategy, StudioProfileRun::Single)
                .expect("a profile");
        let report: serde_json::Value =
            serde_json::from_str(&client.run_backtest(&profile).expect("the run")).expect("json");
        report["funding_paid"].as_f64().expect("a funding line")
    };
    let charged = run(true);
    assert!(charged < 0.0, "a perpetual pays its funding with the switch on: {charged}");
    assert_eq!(run(false), 0.0, "the switch off pays none");
}
