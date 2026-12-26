//! **Every run the daemon saves LISTS with its kind and its numbers** (decision 0331, the web Studio's change 1, row 2):
//! over a real socket against a saving backtesthub, each answer leaves a row of `vike_runs::list_runs` whose kind is
//! its protocol's, whose series, interval and window are its profile's, whose units its job counted, and whose
//! figures are the answer's own numbers. A number a kind does not have stays ABSENT, never zero.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use vike_analytics::metric_catalog::MetricId;
use vike_backtesthub::test_support::spawn_server_over_saving_to;
use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::client::ParamscanProfileAnswer;
use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{SeriesOrigin, Venue};
use vike_runs::{RunDataSeries, RunFigures, RunKind, RunListed};

/// A saving daemon over 400 one-minute BTCUSDT bars of the seeded walk, its runs database in a temp dir.
fn saving_daemon() -> (tempfile::TempDir, PathBuf, BacktesthubClient) {
    let store = HistoryStoreMemory::new();
    let walk = vike_studio_core::test_support::walk::random_walk_bars(400, 60_000, Some("BTCUSDT"));
    let one_minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
    store
        .append_bars(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", one_minute, &walk, None)
        .expect("seed the bars");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(store);
    let home = tempfile::tempdir().expect("a home");
    let runs = home.path().join("runs").join("runs.db");
    let addr = spawn_server_over_saving_to(store, vike_strategy_lab::stand_in, runs.clone());
    (home, runs, BacktesthubClient::connect(addr).expect("connect"))
}

/// Momentum over the walk, its positions closed by their time barrier, and `extra` (a validation table) after it.
fn profile(extra: &str) -> String {
    format!(
        "name = \"listed\"\n\n[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\n\
         interval = \"1m\"\nfrom = \"0\"\nto = \"2000000000\"\n\n[account]\ninitial_capital = 1000.0\n\n[strategy]\n\
         file = \"trend/momentum.rs\"\n[strategy.params]\nqty = 1.0\ntime_limit_ms = 180000\n\
         venue = \"binance\"\n{extra}"
    )
}

/// Every run of the runs database `runs`, newest first.
fn rows(runs: &Path) -> Vec<RunListed> {
    let all = vike_runs::RunFilter::default();
    vike_runs::list_runs(runs, &all, vike_runs::RunSort::Newest, 0, 100).expect("the list").runs
}

/// The one row of `rows` of `kind` that `pick` holds.
fn row_of(rows: &[RunListed], kind: RunKind, pick: impl Fn(&RunListed) -> bool) -> &RunListed {
    let mut found = rows.iter().filter(|row| row.run_kind == Some(kind) && pick(row));
    let row = found.next().unwrap_or_else(|| panic!("a {kind:?} row"));
    assert!(found.next().is_none(), "one {kind:?} row");
    row
}

/// The numbers of a report document's results object (`results`, a single run's document or a walk's `overall`), a
/// non-finite one written `null` read absent; the win rate the report's AFTER costs, absent with no closed-trade block.
fn figures_of(results: &serde_json::Value) -> RunFigures {
    RunFigures {
        total_return: results["total_return"].as_f64(),
        max_drawdown: results["max_drawdown"].as_f64(),
        win_rate: results["closed_trades"]["all"]["percent_profitable"].as_f64(),
        sharpe: results["sharpe"].as_f64(),
        n_trades: results["n_trades"].as_u64(),
        ..RunFigures::default()
    }
}

/// Every row lists the profile's slice and its job's units.
fn holds_the_slice(row: &RunListed) {
    let listing = &row.listing;
    let series = RunDataSeries { venue: "binance".into(), symbol: "BTCUSDT".into() };
    assert_eq!(listing.series, [series], "{}", row.run_id);
    assert_eq!(listing.interval_ms, Some(60_000));
    let at = |text: &str| vike_data::store::hist::parse_timestamp(text).ok();
    assert_eq!((listing.from_ms, listing.to_ms), (at("0"), at("2000000000")));
    assert!(listing.units.is_some(), "a job's run counts its units: {}", row.run_id);
}

/// A single backtest lists its report's numbers: a plain run with no curve (its answer holds none), a summarized one
/// with its summary's curve thinned to the list's bound, its last point the run's last equity.
#[test]
fn a_single_run_lists_its_reports_numbers_plain_and_summarized() {
    let (_home, runs, mut client) = saving_daemon();
    let plain: serde_json::Value =
        serde_json::from_str(&client.run_backtest(&profile("")).expect("the run")).expect("json");
    let summary = client.run_backtest_summary(&profile("")).expect("the summarized run");
    assert!(summary.n_trades > 0, "the momentum trades over the walk");

    let rows = rows(&runs);
    let summarized = row_of(&rows, RunKind::Backtest, |row| row.run_id == summary.saved_run);
    let whole = row_of(&rows, RunKind::Backtest, |row| row.run_id != summary.saved_run);
    holds_the_slice(whole);
    assert_eq!(whole.listing.figures, figures_of(&plain));

    holds_the_slice(summarized);
    let figures = &summarized.listing.figures;
    assert_eq!(figures.total_return, summary.total_return, "the summary's numbers are the row's");
    assert_eq!(figures.sharpe, summary.sharpe);
    assert_eq!(figures.n_trades, Some(summary.n_trades as u64));
    assert!(summary.curve.len() > RunFigures::CURVE_POINTS, "a curve the list thins");
    assert!(figures.curve.len() <= RunFigures::CURVE_POINTS, "{}", figures.curve.len());
    let last = summary.curve.last().map(|&(_, equity)| equity as f32);
    assert_eq!(figures.curve.last().copied(), last, "the run's last equity");
    assert_eq!(figures.curve.first().copied(), summary.curve.first().map(|p| p.1 as f32));
}

/// **A run's listed win rate is its report's AFTER costs** (the site's 60% in the list beside 55% in the report): with
/// a commission that turns gross winners into losers, the row's `win_rate` is the report's closed-trade
/// `percent_profitable`, below the gross `win_rate` the report also carries.
#[test]
fn a_listed_win_rate_is_the_reports_after_costs() {
    let (_home, runs, mut client) = saving_daemon();
    let charged = profile("commission = { percent = 0.1 }\n");
    let report: serde_json::Value =
        serde_json::from_str(&client.run_backtest(&charged).expect("the run")).expect("json");

    let rows = rows(&runs);
    let row = row_of(&rows, RunKind::Backtest, |_| true);
    let after_costs = report["closed_trades"]["all"]["percent_profitable"].as_f64();
    let after_costs = after_costs.expect("the run armed its closed-trade block");
    let listed = row.listing.figures.win_rate;
    assert_eq!(listed, Some(after_costs), "the list shows the report's number");
    let gross = report["win_rate"].as_f64().expect("the gross win rate");
    assert!(gross > after_costs, "costs turned winners into losers: {gross} vs {after_costs}");
}

/// A walk lists its overall numbers, its share of profitable steps and its stitched curve; a search its best row's
/// (plain: row 0 of its report; summarized: its summary's first row); a permutation test its p-value alone; a
/// combinatorial walk none.
#[test]
fn a_walk_a_search_and_the_validations_list_their_own_numbers() {
    let (_home, runs, mut client) = saving_daemon();
    let walk = client.run_walkforward_profile(&profile("\n[walkforward]\nn_splits = 2\n"));
    let walk: serde_json::Value = serde_json::from_str(&walk.expect("the walk")).expect("json");
    let grid = "\n[paramscan]\ntime_limit_ms = [60000, 180000, 300000]\n";
    let search = client.run_paramscan_profile(&profile(grid), None, None).expect("the search");
    let search: serde_json::Value = serde_json::from_str(&search).expect("json");
    let ParamscanProfileAnswer::Summary(scan) =
        client.run_paramscan_profile_answer(&profile(grid), None, None, false).expect("the scan")
    else {
        panic!("this backtesthub advertises the summary");
    };
    let test = profile("\n[permutation]\npermutations = 5\nseed = 3\n");
    let test: serde_json::Value =
        serde_json::from_str(&client.run_permutation_profile(&test).expect("the test")).unwrap();
    let paths = profile("\n[walkforward]\ngroups = 4\ntest_groups = 2\n");
    client.run_combinatorial_walkforward_profile(&paths).expect("the combinatorial walk");

    let rows = rows(&runs);
    rows.iter().for_each(holds_the_slice);

    let walked = row_of(&rows, RunKind::Walkforward, |_| true);
    let stitched: Vec<f64> = serde_json::from_value(walk["equity_curve"].clone()).unwrap();
    let figures = &walked.listing.figures;
    assert_eq!(
        RunFigures { profitable_step_share: None, curve: Vec::new(), ..figures.clone() },
        figures_of(&walk["overall"])
    );
    assert_eq!(figures.profitable_step_share, walk["profitable_step_share"].as_f64());
    assert!(!figures.curve.is_empty() && figures.curve.len() <= RunFigures::CURVE_POINTS);
    assert_eq!(figures.curve.last().copied(), stitched.last().map(|&equity| equity as f32));

    let searched = row_of(&rows, RunKind::Paramscan, |row| row.run_id != scan.saved_run);
    assert_eq!(searched.listing.figures, figures_of(&search["rows"][0]["report"]));
    let summarized = row_of(&rows, RunKind::Paramscan, |row| row.run_id == scan.saved_run);
    let best = scan.rows[0].report.as_ref().expect("the best point ran");
    let figures = &summarized.listing.figures;
    assert_eq!(figures.total_return, best.metric(MetricId::TotalReturn), "the summary's first row");
    assert_eq!(figures.n_trades.map(|n| n as f64), best.metric(MetricId::NTrades));
    assert!(figures.curve.is_empty(), "no row keeps a curve");

    let permuted = row_of(&rows, RunKind::Permutation, |_| true);
    let p_value = RunFigures { p_value: test["p_value"].as_f64(), ..RunFigures::default() };
    assert_eq!(permuted.listing.figures, p_value, "its p-value, and nothing it does not have");
    let combinatorial = row_of(&rows, RunKind::CombinatorialWalkforward, |_| true);
    assert_eq!(combinatorial.listing.figures, RunFigures::default(), "no one path is its result");
}
