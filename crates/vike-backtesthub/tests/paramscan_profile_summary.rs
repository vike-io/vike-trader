//! **A profile's SUMMARIZED parameter search** (decision 0078's amendment of 2026-11-19, the owner's "do 1-7"), over a
//! real socket against the real backtesthub: each point answers its overrides and its metric table, the very numbers
//! the whole search reports for it; the run the daemon saves is the whole report, byte for byte the plain verb's but for
//! each point's trade list (the owner's word of 2026-12-15: opening a point runs it again); and a
//! search of thousands of points answers a page at a time.

use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_analytics::TradingResultsTable;
use vike_analytics::metric_catalog::MetricId;
use vike_analytics::paramscan::RankMetric;
use vike_backtest::run::profile::ProfileBacktest;
use vike_backtest::search::driver::{SweepPlan, sweep};
use vike_backtest::search::select::{RankChoice, SearchMethod};
use vike_backtesthub::test_support::{spawn_server_over, spawn_server_over_saving_to};
use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::client::ParamscanProfileAnswer;
use vike_backtesthub_client::summary::{
    PARAMSCAN_ROWS_PAGE_SIZE, ParamscanProfileSummaryWire, ParamscanRowsPageWire, point_overrides,
};
use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_hub_protocol::frame::{BodyCodec, MAX_FRAME_LEN};

/// `bars` one-minute BTCUSDT bars of the seeded walk, in a memory store.
fn store_of(bars: usize) -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    let walk =
        vike_studio_core::test_support::walk::random_walk_bars(bars, 60_000, Some("BTCUSDT"));
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &walk,
            None,
        )
        .expect("seed the bars");
    Arc::new(store)
}

/// Momentum over the store, its every position closed by its time barrier, and `grid` as its `[paramscan]`.
fn search_profile(time_limit_ms: i64, grid: &str) -> String {
    format!(
        "name = \"summarized_search\"\n\n[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\n\
         interval = \"1m\"\nfrom = \"0\"\nto = \"2000000000\"\n\n[account]\ninitial_capital = 1000.0\n\n[strategy]\n\
         file = \"trend/momentum.rs\"\n[strategy.params]\nqty = 1.0\ntime_limit_ms = {time_limit_ms}\n\
         venue = \"binance\"\n\n[paramscan]\n{grid}\n"
    )
}

/// The summarized answer of `profile`, by the client's one fallback toward a daemon that has the summary.
fn summarized(client: &mut BacktesthubClient, profile: &str) -> ParamscanProfileSummaryWire {
    match client
        .run_paramscan_profile_answer(profile, None, None, false)
        .expect("the search answers")
    {
        ParamscanProfileAnswer::Summary(summary) => *summary,
        ParamscanProfileAnswer::Whole(_) => panic!("this backtesthub advertises the summary"),
    }
}

/// The saved run `summary` names: its `report.json` text and its manifest.
fn saved(
    runs: &std::path::Path,
    summary: &ParamscanProfileSummaryWire,
) -> (String, vike_runs::RunManifest) {
    let dir =
        vike_runs::finished_run_dir(runs, &summary.saved_run).expect("the saved run is finished");
    let report = vike_runs::read_document(&dir, vike_runs::REPORT_FILE).expect("its report");
    let report = String::from_utf8(report).expect("its report is text");
    (report, vike_runs::read_manifest(&dir).expect("its manifest"))
}

/// Each point of a summarized search is the whole search's point: the same overrides, rank and every metric-catalog
/// number of its report (`TradingResultsTable::from_report` over the in-process search's own rows), and the run the
/// daemon saved is the plain verb's whole report, byte for byte, kind `backtest`, protocol `paramscan`, the profile
/// as its `config.toml`. The rows read back in pages are the first page's continuation.
#[test]
fn each_point_answers_the_whole_searchs_numbers_and_the_saved_run_is_the_whole_report() {
    let store = store_of(400);
    let runs_folder = tempfile::tempdir().expect("a runs' folder");
    let runs = runs_folder
        .path()
        .join(vike_paths::state_path::RUNS_SUBDIR)
        .join(vike_paths::state_path::RUNS_DB_FILE);
    let saving =
        spawn_server_over_saving_to(Arc::clone(&store), vike_strategy_lab::stand_in, runs.clone());
    let plain = spawn_server_over(Arc::clone(&store), vike_strategy_lab::stand_in);
    let profile = search_profile(180_000, "time_limit_ms = [60000, 120000, 180000, 300000]");

    let summary = summarized(&mut BacktesthubClient::connect(saving).expect("connect"), &profile);
    let mut json_client = BacktesthubClient::connect(plain).expect("connect");
    assert_eq!(json_client.prefer_body(BodyCodec::Json), BodyCodec::Json);
    let whole = json_client.run_paramscan_profile(&profile, None, None).expect("the whole search");

    // The one sweep driver, as the daemon plans it: its deflated Sharpe and PBO armed.
    let plan = SweepPlan::new(
        SearchMethod::Grid,
        RankChoice::Metric(RankMetric::Sharpe),
        vike_backtest::search::paramscan::paramscan_execution(),
    );
    let local = sweep(
        &ProfileBacktest::from_toml_str(&profile)
            .expect("the profile parses")
            .with_stand_in(vike_strategy_lab::stand_in),
        Arc::clone(&store),
        plan,
    )
    .expect("the in-process search runs")
    .report;
    assert_eq!(
        serde_json::to_string(&local).expect("encodes"),
        whole,
        "the same search three ways"
    );

    assert_eq!((summary.total, summary.rows.len()), (4, 4), "one row a point");
    assert_eq!(summary.rank_by, "sharpe");
    let overfit =
        local.overfit.as_ref().expect("four trials over 400 bars give a measurable matrix");
    assert_eq!(overfit.trials, 4, "the statistics judge every trial");
    assert_eq!(
        summary.overfit.as_ref(),
        Some(overfit),
        "the summary carries the whole report's block"
    );
    assert_eq!(summary.strategy_file, "trend/momentum.rs");
    for (at, (row, point)) in summary.rows.iter().zip(&local.rows).enumerate() {
        assert_eq!(
            point_overrides(&summary.axes, &row.values),
            point.overrides,
            "point {at} is ranked where the whole search ranks it"
        );
        let table = point.report.as_ref().map(TradingResultsTable::from_report);
        // Through JSON, where a non-finite number reads `null` on both sides.
        let as_json = |t: &Option<TradingResultsTable>| serde_json::to_value(t).expect("encodes");
        assert_eq!(as_json(&row.report), as_json(&table), "point {at}'s metric table");
        assert_eq!(row.error, point.error);
        let report = row.report.as_ref().expect("every point ran");
        assert!(report.metric(MetricId::NTrades).is_some_and(|n| n > 0.0), "point {at} traded");
        assert!(
            report.metric(MetricId::Sharpe).is_some()
                && report.metric(MetricId::MaxDrawdown).is_some()
        );
    }

    let (text, manifest) = saved(&runs, &summary);
    assert_eq!(summary.run, summary.saved_run, "its rows are read by the saved run's id");
    // The saved report is the whole report, byte for byte, each point's closed-trade LIST left out.
    let mut kept = local.clone();
    for row in &mut kept.rows {
        if let Some(closed) = row.report.as_mut().and_then(|r| r.closed_trades.as_mut()) {
            closed.trades.clear();
        }
    }
    let kept = serde_json::to_string(&kept).expect("encodes");
    assert_eq!(
        text,
        format!("{kept}\n"),
        "the saved report is the whole report but its points' trades"
    );
    assert_eq!(manifest.kind, vike_runs::BACKTEST_RUN_KIND);
    assert_eq!(manifest.detail["protocol"], "paramscan");
    assert_eq!(
        manifest.strategy_file(),
        Some("trend/momentum.rs"),
        "the retention counts it by its file"
    );
    let dir = vike_runs::finished_run_dir(&runs, &summary.saved_run).expect("the run");
    assert_eq!(vike_runs::read_config_toml(&dir).expect("its config"), profile);

    // The rows a page at a time: the summary's own first page, then the rest.
    let mut client = BacktesthubClient::connect(saving).expect("connect");
    let pages: Vec<_> = (0..2)
        .map(|page| client.read_paramscan_rows(&summary.run, page, 3).expect("a page").rows)
        .collect();
    assert_eq!(pages.concat(), summary.rows, "two pages of three hold the four rows in order");
}

/// **A search of thousands of points answers its summary a page at a time** (here three pages of metric tables), and
/// its saved run holds every point. The plain verb's answer is the whole report in one frame (its JSON text in a JSON
/// frame and on a sandboxed child's pipe, which carries it as one string), which a report over the 64 MiB cap cannot
/// cross; the summary's pages do not grow with the search.
///
/// ⚠ This search was planted OVER that cap by each point's closed trades (about 44 kB a point, every one whole in its
/// closed-trade block). Since decision 0078's amendment of 2026-12-29 a searched point keeps no closed-trade block,
/// `[report] closed_trades_list = true` included, so the same search's whole report is under 2 MB and the cap is
/// reached only by a grid of some 200 000 points, too slow for a test: what this holds is the paging and the saved
/// document over thousands of points, and that no point's report carries a trade list. The point count is just past
/// `OVERFIT_TRIALS_MAX`: a search at or under it pays the overfit statistics (about 0.1 s a trial in a debug build),
/// which this test does not exercise.
#[test]
fn a_search_of_thousands_of_points_answers_its_summary_a_page_at_a_time() {
    let store = store_of(300);
    let runs_folder = tempfile::tempdir().expect("a runs' folder");
    let runs = runs_folder
        .path()
        .join(vike_paths::state_path::RUNS_SUBDIR)
        .join(vike_paths::state_path::RUNS_DB_FILE);
    let saving =
        spawn_server_over_saving_to(Arc::clone(&store), vike_strategy_lab::stand_in, runs.clone());
    // Thousands of points, each its whole report in the plain verb's answer.
    let points = vike_backtest::search::optimize::OVERFIT_TRIALS_MAX + 100;
    let qty: Vec<String> =
        (0..points).map(|i| format!("{:.4}", 1.0 + i as f64 / 10_000.0)).collect();
    // A point would keep its trade list here (`[report] closed_trades_list`) if a searched point kept one.
    let profile = format!(
        "{}\n[report]\nclosed_trades_list = true\n",
        search_profile(60_000, &format!("qty = [{}]", qty.join(", ")))
    );
    let summary = summarized(&mut BacktesthubClient::connect(saving).expect("connect"), &profile);

    assert_eq!(
        (summary.total, summary.rows.len()),
        (points, points),
        "every point, over every page"
    );
    assert_eq!(summary.page_size, PARAMSCAN_ROWS_PAGE_SIZE, "read in pages of the default size");
    assert!(points > summary.page_size, "the rows cross in more than one page");
    let held: Vec<_> = summary.rows.iter().map(|row| row.to_document(&summary.axes)).collect();
    let page = ParamscanRowsPageWire::of(&held, 0, summary.page_size).expect("one name list");
    let frame = serde_json::to_vec(&page).expect("encodes").len();
    assert!(
        frame < (MAX_FRAME_LEN / 8) as usize,
        "a page of metric tables is a small frame: {frame} bytes"
    );
    // The whole report, as the plain verb would answer it (the in-process search, every point's trades in it).
    let plan = SweepPlan::new(
        SearchMethod::Grid,
        RankChoice::Metric(RankMetric::Sharpe),
        vike_backtest::search::paramscan::paramscan_execution(),
    );
    let profile_run = ProfileBacktest::from_toml_str(&profile).expect("the profile parses");
    let local =
        sweep(&profile_run.with_stand_in(vike_strategy_lab::stand_in), Arc::clone(&store), plan)
            .expect("the in-process search runs")
            .report;
    let whole = serde_json::to_vec(&local).expect("encodes").len();
    assert!(
        local.rows.iter().all(|row| row.report.as_ref().is_some_and(|r| r.closed_trades.is_none())),
        "a searched point keeps no closed-trade block, its trade list included"
    );
    let (text, _) = saved(&runs, &summary);
    // One JSON document, written a row at a time (read through without building it), every point in it.
    let document: serde_json::Value =
        serde_json::from_str(&text).expect("the saved report is one document");
    assert_eq!(document["rows"].as_array().map(Vec::len), Some(points), "every point is saved");
    assert!(summary.rows.iter().all(|row| row.report.is_some()), "every point ran");
    let database = std::fs::metadata(&runs).map_or(0, |m| m.len());
    println!(
        "SIZE: whole report {whole} bytes (cap {MAX_FRAME_LEN}), saved report {} bytes in a {database}-byte \
         runs database; {points} points; a page of rows {frame} bytes",
        text.len()
    );
}
