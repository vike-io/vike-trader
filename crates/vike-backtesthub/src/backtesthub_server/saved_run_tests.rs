use vike_analytics::paramscan::{ParamscanReport, ParamscanRow, RankBy, RankMetric};
use vike_analytics::permutation::PermutationTestReport;
use vike_analytics::walkforward::{CombinatorialWalkforwardReport, WalkforwardResults};
use vike_model::params::ParamValue;

use super::*;
use crate::scratch_runs::{ScratchRuns, every_run};

/// `results` as a single backtest's whole answer, its `forecasts` and `trade_ledger` with it.
fn single(
    results: TradingResults,
    forecasts: Option<RunForecasts>,
    trade_ledger: Option<RunTrades>,
) -> Box<ReportWire> {
    let series = None;
    ReportKindWire::Backtest(Box::new(BacktestReportWire {
        results,
        forecasts,
        trade_ledger,
        series,
    }))
    .into_report()
}

/// A permutation test's report, `trained` or not, naming `strategy_file` and its `strategy_sha256`.
fn permutation_report(
    trained: bool,
    strategy_file: &str,
    strategy_sha256: &str,
) -> Box<ReportWire> {
    ReportKindWire::Permutation(Box::new(PermutationTestReport {
        trained,
        seed: 1,
        real_score: 0.5,
        real_params: None,
        permuted_scores: vec![0.1, 0.2, 0.3],
        at_or_above: 0,
        p_value: 0.25,
        data_warnings: Vec::new(),
        strategy_file: strategy_file.to_string(),
        strategy_sha256: strategy_sha256.to_string(),
    }))
    .into_report()
}

/// A walk's stitched results whose overall results name `strategy_file` and its `strategy_sha256`.
fn walk_results(strategy_file: &str, strategy_sha256: &str) -> WalkforwardResults {
    WalkforwardResults {
        steps: Vec::new(),
        overall: TradingResults {
            strategy_file: strategy_file.to_string(),
            strategy_sha256: strategy_sha256.to_string(),
            ..a_report()
        },
        equity_curve: vec![1_000.0, 1_010.0],
        equity_timestamp: Vec::new(),
        profitable_step_share: 1.0,
        account_currency: None,
        engine: Default::default(),
    }
}

/// A combinatorial walk of `paths`.
fn combinatorial_report(paths: Vec<WalkforwardResults>) -> Box<ReportWire> {
    ReportKindWire::CombinatorialWalkforward(Box::new(CombinatorialWalkforwardReport {
        groups: 4,
        test_groups: 2,
        embargo_bars: 0,
        splits: 6,
        equity_curve_stride: 1,
        equity_curve_len: 2,
        paths,
    }))
    .into_report()
}

/// A scan's table of the strategy file: a row of [`a_report`] per `fast` value, best first.
fn scan_report(fast: &[i64]) -> Box<ReportWire> {
    let row = |fast: &i64| ParamscanRow {
        overrides: vec![("fast".to_string(), ParamValue::Int(*fast))],
        report: Some(a_report()),
        error: None,
        score: None,
    };
    ReportKindWire::Paramscan(Box::new(ParamscanReport {
        rows: fast.iter().map(row).collect(),
        rank_by: RankBy::Metric(RankMetric::Sharpe),
        summary: None,
        account_currency: None,
        engine: Default::default(),
        strategy_file: "trend/sma_cross.rs".to_string(),
        strategy_sha256: "ab".repeat(32),
        strategy_sdk: None,
        overfit: None,
    }))
    .into_report()
}

/// `report.json` of the saved run in `dir` (made from its sections), as a value.
fn report_json(dir: &Path) -> Value {
    serde_json::from_slice(&vike_runs::read_document(dir, vike_runs::REPORT_FILE).unwrap()).unwrap()
}

/// **`report.json` as the saver wrote it before the results container** (decision 0078's amendment of 2026-12-15):
/// `answer`'s whole text parsed, its `forecasts` taken out, written pretty with its keys sorted and a newline. What a
/// saved run's `report.json` is made into on read, byte for byte.
fn report_json_before(answer: &ReportWire) -> String {
    let mut report: Value = serde_json::from_str(&answer.whole_text().unwrap()).unwrap();
    report.as_object_mut().unwrap().remove("forecasts");
    let mut text = serde_json::to_string_pretty(&report).unwrap();
    text.push('\n');
    text
}

/// **`forecasts.json` as the saver wrote it before**: the forecasts pretty and a newline.
fn forecasts_json_before(forecasts: &RunForecasts) -> String {
    let mut text = serde_json::to_string_pretty(forecasts).unwrap();
    text.push('\n');
    text
}

/// `report`'s document, as a value.
fn document_of(report: &ReportWire) -> Value {
    serde_json::from_str(&report.whole_text().unwrap()).unwrap()
}

/// A clock frozen at `secs`.
fn at(secs: i64) -> impl Fn() -> i64 {
    move || secs * 1000
}

const PROFILE: &str = "name = \"perm\"\n[permutation]\npermutations = 3\n";

/// A permutation answer leaves one run: kind `backtest`, its protocol under `detail`, the profile as
/// `config.toml`, the answer as `report.json`, and the manifest that marks it finished.
#[test]
fn a_permutation_answer_is_saved_as_a_backtest_run_of_its_protocol() {
    let runs = ScratchRuns::new();
    let request = Request::RunBacktest(PROFILE.to_string());
    let answer = permutation_report(true, "", "");
    let response = Response::PermutationReport(answer.clone());
    let back = save(
        response,
        None,
        None,
        start(&request, &at(1_800_000_000)),
        runs.path(),
        &at(1_800_000_060),
        None,
    );
    assert!(matches!(back, Response::PermutationReport(ref report) if *report == answer));

    let scan = vike_runs::scan_runs(runs.path());
    assert_eq!(scan.runs.len(), 1, "{:?}", scan.diagnostics);
    let run = &scan.runs[0];
    assert_eq!(run.manifest.kind, BACKTEST_RUN_KIND);
    assert_eq!(run.manifest.detail["protocol"], "permutation_training");
    assert_eq!(run.manifest.config.name.as_deref(), Some("perm"));
    assert_eq!(run.manifest.started_at, utc_rfc3339(1_800_000_000));
    assert_eq!(run.manifest.finished_at, utc_rfc3339(1_800_000_060));
    assert_eq!(vike_runs::read_config_toml(&run.dir).unwrap(), PROFILE);
    assert_eq!(report_json(&run.dir), document_of(&answer), "report.json is the report's document");
}

/// **A saved run keeps the text of the file it ran** (`vike_runs::SOURCE_FILE`, the owner's word of 2026-12-15), read
/// under the strategies folder before the run and kept when the answer names its sha256; an answer naming another text
/// (the file saved again under the run) keeps none, and the run is saved.
#[test]
fn a_saved_run_keeps_the_text_of_the_file_it_ran() {
    let (runs, folder) = (ScratchRuns::new(), tempfile::tempdir().unwrap());
    let text = "// sma\nfn on_bar() {}\n";
    std::fs::write(folder.path().join("sma.rhai"), text).unwrap();
    let roots = StrategyRoots::mine_only(folder.path().to_path_buf());
    let request = Request::RunBacktest(format!("{PROFILE}[strategy]\nfile = \"sma.rhai\"\n"));
    let sha = vike_hub_protocol::hash::sha256_hex(text.as_bytes());
    for (named, second) in [(sha.as_str(), 1_800_000_000), ("ab", 1_800_000_001)] {
        let answer = Response::PermutationReport(permutation_report(true, "sma.rhai", named));
        let start = start(&request, &at(second)).map(|start| start.with_strategy_text(&roots));
        save(answer, None, None, start, runs.path(), &at(second), None);
    }

    let scan = vike_runs::scan_runs(runs.path());
    assert_eq!(scan.runs.len(), 2, "both saved: {:?}", scan.diagnostics);
    let kept = |dir: &Path| vike_runs::read_document(dir, vike_runs::SOURCE_FILE).ok();
    assert_eq!(kept(&scan.runs[0].dir).as_deref(), Some(text.as_bytes()), "the text that ran");
    assert_eq!(kept(&scan.runs[1].dir), None, "another text is not kept");
}

/// Every walk-forward answer is saved under its own protocol (the owner's word: every backtest is a run), and so is a
/// scan's table; a walk's data plan (a `Report` to a walk), an error and a request that carries no profile save nothing.
#[test]
fn every_walk_and_scan_answer_is_saved_and_a_plan_or_an_error_is_not() {
    let runs = ScratchRuns::new();
    let walk = Request::RunWalkforwardProfile { profile_toml: "[walkforward]\n".to_string() };
    let scan_request = Request::RunParamscanProfile {
        profile_toml: "[paramscan]\nsize = [1.0, 2.0]\n".to_string(),
        rank_by: None,
        search: None,
    };
    let clock = at(1_800_000_000);
    let walked = ReportKindWire::Walkforward(Box::new(walk_results("trend/sma_cross.rs", "")));
    for response in [
        Response::CombinatorialWalkforwardReport(combinatorial_report(Vec::new())),
        Response::WalkforwardReport(walked.into_report()),
        Response::Report(single(a_report(), None, None)),
        Response::Error("refused".to_string()),
    ] {
        save(response, None, None, start(&walk, &clock), runs.path(), &clock, None);
    }
    save(
        Response::ParamscanReport(scan_report(&[])),
        None,
        None,
        start(&scan_request, &clock),
        runs.path(),
        &clock,
        None,
    );
    save(
        Response::PermutationReport(permutation_report(false, "", "")),
        None,
        None,
        start(&Request::Ping, &clock),
        runs.path(),
        &clock,
        None,
    );

    let scan = vike_runs::scan_runs(runs.path());
    let mut saved: Vec<(String, Option<String>)> = scan
        .runs
        .iter()
        .map(|run| {
            let detail = &run.manifest.detail;
            let file = detail.get("strategy_file").and_then(Value::as_str).map(str::to_string);
            (detail["protocol"].as_str().unwrap().to_string(), file)
        })
        .collect();
    saved.sort();
    let file = Some("trend/sma_cross.rs".to_string());
    assert_eq!(
        saved,
        [
            ("combinatorial_walkforward".to_string(), None),
            ("paramscan".to_string(), file.clone()),
            ("walkforward".to_string(), file),
        ],
        "{:?}",
        scan.diagnostics
    );
    assert!(
        scan.runs.iter().all(|run| run.manifest.config.name.is_none()),
        "no name, none recorded"
    );
}

/// A report over a two-sample curve, with the strategy file named, as `verbs::run_backtest` builds one.
fn a_report() -> TradingResults {
    let result = vike_analytics::TradingRecord {
        equity_curve: vec![1_000.0, 1_010.0],
        final_equity: 1_010.0,
        ..Default::default()
    };
    TradingResults::from_record(Some("sma".to_string()), &result, 365.0).with_strategy(
        "trend/sma_cross.rs",
        &"ab".repeat(32),
        None,
    )
}

fn forecasts() -> RunForecasts {
    let row = |timestamp| vike_model::ForecastRow {
        timestamp,
        symbol: "BTCUSDT".to_string(),
        forecast: vike_model::Forecast::new(0.01, 86_400_000, None).unwrap(),
    };
    RunForecasts::bounded(&[row(1), row(2)]).unwrap()
}

/// Book W35, the owner's word: a single backtest's answer is saved as a run, its forecasts taken out of the report
/// into `forecasts.json`, the report written as the plain report, and the strategy file and its sha256 named in
/// `detail`. The answer goes back unchanged, forecasts and all.
#[test]
fn a_single_backtest_is_saved_with_its_forecasts_in_their_own_document() {
    let runs = ScratchRuns::new();
    let profile = "name = \"sma\"\n[strategy]\nfile = \"trend/sma_cross.rs\"\n";
    let request = Request::RunBacktest(profile.to_string());
    let answer = single(a_report(), Some(forecasts()), None);
    let text = answer.whole_text().unwrap();
    assert!(
        text.ends_with(r#""source_len":2}}"#),
        "the forecasts ride LAST in its document: {text}"
    );
    let back = save(
        Response::Report(answer.clone()),
        None,
        None,
        start(&request, &at(1_800_000_000)),
        runs.path(),
        &at(1_800_000_009),
        None,
    );
    assert!(matches!(back, Response::Report(ref report) if *report == answer));

    let scan = vike_runs::scan_runs(runs.path());
    assert_eq!(scan.runs.len(), 1, "{:?}", scan.diagnostics);
    let run = &scan.runs[0];
    assert_eq!(run.manifest.kind, BACKTEST_RUN_KIND);
    assert_eq!(run.manifest.detail["protocol"], "single");
    assert_eq!(run.manifest.detail["strategy_file"], "trend/sma_cross.rs");
    assert_eq!(run.manifest.detail["strategy_sha256"], "ab".repeat(32));
    assert_eq!(vike_runs::read_config_toml(&run.dir).unwrap(), profile);
    assert_eq!(vike_runs::read_forecasts(&run.dir).unwrap().forecasts, forecasts().forecasts);
    let plain: Value = serde_json::from_str(&serde_json::to_string(&a_report()).unwrap()).unwrap();
    assert_eq!(
        report_json(&run.dir),
        plain,
        "report.json is the report, the forecasts are not in it"
    );
    // Made on read, byte for byte the documents the saver wrote before (decision 0078's amendment of 2026-12-15).
    let report = vike_runs::read_document(&run.dir, vike_runs::REPORT_FILE).unwrap();
    assert_eq!(String::from_utf8(report).unwrap(), report_json_before(&answer));
    let forecasts_document = vike_runs::read_document(&run.dir, vike_runs::FORECASTS_FILE).unwrap();
    assert_eq!(String::from_utf8(forecasts_document).unwrap(), forecasts_json_before(&forecasts()));
}

/// A run that published none answers the bytes it always did and saves no `forecasts.json`; a data plan
/// (`[data] explain = true`) is a `Report` too and saves nothing.
#[test]
fn a_quiet_backtest_answers_its_old_bytes_and_a_data_plan_is_no_run() {
    let report = a_report();
    let quiet_answer = single(report.clone(), None, None);
    assert_eq!(quiet_answer.whole_text().unwrap(), serde_json::to_string(&report).unwrap());

    let runs = ScratchRuns::new();
    let clock = at(1_800_000_000);
    let quiet = Request::RunBacktest("name = \"q\"\n".to_string());
    save(
        Response::Report(quiet_answer),
        None,
        None,
        start(&quiet, &clock),
        runs.path(),
        &clock,
        None,
    );
    let plan = Request::RunBacktest("[data]\nexplain = true\n".to_string());
    let explained = Box::new(vike_backtesthub_client::test_support::explained_data_plan());
    let plan_answer = Response::Report(ReportKindWire::DataPlan(explained).into_report());
    save(plan_answer, None, None, start(&plan, &clock), runs.path(), &clock, None);

    let scan = vike_runs::scan_runs(runs.path());
    assert_eq!(scan.runs.len(), 1, "the backtest, not the plan: {:?}", scan.diagnostics);
    let forecasts = vike_runs::run_document_bit(vike_runs::FORECASTS_FILE);
    assert_eq!(
        vike_runs::held_documents(&scan.runs[0].dir) & forecasts,
        0,
        "no forecast, no document"
    );
}

/// A two-trade ledger, the second closed short.
fn ledger() -> RunTrades {
    let trade = |entry: i64, is_long: bool, pnl: f64| vike_model::Trade {
        entry_price: 100.0,
        exit_price: 100.0 + pnl,
        size: 1.5,
        pnl,
        commissions: 0.03,
        entry_timestamp: entry,
        exit_timestamp: entry + 60_000,
        symbol: "BTCUSDT".to_string(),
        mae: 0.0,
        mfe: 0.0,
        is_long,
    };
    RunTrades {
        schema: vike_runs::TRADES_SCHEMA,
        trades: vec![trade(0, true, 2.5), trade(120_000, false, -0.125)],
        source_len: 2,
    }
}

/// Book chapter 22: the ledger rides a single backtest's answer and the one strip gives back EXACTLY the answer
/// without it (with forecasts and without), whose document never held it; the ledger taken is the ledger. An answer
/// that carries none, and every other answer, pass the strip untouched.
#[test]
fn the_trade_ledger_strip_gives_back_the_answer_without_it() {
    for forecasts in [None, Some(forecasts())] {
        let answer = single(a_report(), forecasts.clone(), None);
        let carried = single(a_report(), forecasts, Some(ledger()));
        assert_eq!(carried.whole_text().unwrap(), answer.whole_text().unwrap(), "no ledger in it");
        let (back, taken) = take_trade_ledger(Response::Report(carried));
        assert!(matches!(back, Response::Report(ref report) if *report == answer), "{back:?}");
        assert_eq!(taken, Some(ledger()));
    }
    let plain = single(a_report(), None, None);
    let (back, taken) = take_trade_ledger(Response::Report(plain.clone()));
    assert!(matches!(back, Response::Report(ref report) if *report == plain) && taken.is_none());
    let test = permutation_report(false, "", "");
    let (back, taken) = take_trade_ledger(Response::PermutationReport(test.clone()));
    assert!(matches!(back, Response::PermutationReport(ref r) if *r == test) && taken.is_none());
}

/// **A daemon's single backtest keeps its equity series** (PORT-3: the saved run's `RunExtras` had no `series`, so a
/// daemon run lost each slot's curve and kept no benchmark): the strip takes the series off the answer, the client's
/// answer is the plain one, and the saver writes it as the single run's `series.json`; a walk keeps none.
#[test]
fn a_single_backtest_saves_the_series_it_carried_as_series_json() {
    let record = vike_analytics::TradingRecord {
        equity_curve: vec![1_000.0, 1_010.0, 990.0],
        per_symbol_curves: vec![
            ("BTCUSDT".to_string(), vec![0.0, 15.0, -5.0]),
            ("ETHUSDT".to_string(), vec![0.0, -5.0, -5.0]),
        ],
        benchmark_curve: Some(("basket".to_string(), vec![1_000.0, 1_005.0, 1_002.0])),
        ..Default::default()
    };
    let series = crate::backtest_cli::run_record::run_series_from(&record, 100);
    let plain = single(a_report(), None, None);
    let mut carried = plain.clone();
    let ReportKindWire::Backtest(one) = &mut carried.kind else {
        unreachable!("a single backtest")
    };
    one.series = Some(series.clone());
    assert_eq!(carried.whole_text().unwrap(), plain.whole_text().unwrap(), "no series in it");
    let (back, taken) = take_series(Response::Report(carried));
    assert!(matches!(back, Response::Report(ref report) if *report == plain), "{back:?}");
    assert_eq!(taken.as_ref(), Some(&series));

    let runs = ScratchRuns::new();
    let clock = at(1_800_000_000);
    let request = Request::RunBacktest("name = \"sma\"\n".to_string());
    save(back, None, taken, start(&request, &clock), runs.path(), &clock, None);
    let walk = Request::RunWalkforwardProfile { profile_toml: "[walkforward]\n".to_string() };
    let combinatorial = Response::CombinatorialWalkforwardReport(combinatorial_report(Vec::new()));
    save(
        combinatorial,
        None,
        Some(series.clone()),
        start(&walk, &clock),
        runs.path(),
        &clock,
        None,
    );
    let scan = vike_runs::scan_runs(runs.path());
    assert_eq!(scan.runs.len(), 2, "{:?}", scan.diagnostics);
    for run in &scan.runs {
        let kept = vike_runs::read_series(&run.dir);
        match run.manifest.detail["protocol"].as_str() {
            Some("single") => {
                let kept = kept.unwrap();
                assert_eq!(kept.per_symbol_equity, record.per_symbol_curves);
                assert_eq!(kept.benchmark_equity, vec![1_000.0, 1_005.0, 1_002.0]);
            }
            _ => assert!(matches!(kept, Err(vike_runs::RunReadError::Missing { .. }))),
        }
    }
}

/// The saver writes the ledger it is handed as the single run's `trades.json`, and the validation answers keep none.
#[test]
fn a_single_backtest_saves_the_ledger_it_carried_as_trades_json() {
    let runs = ScratchRuns::new();
    let clock = at(1_800_000_000);
    let request = Request::RunBacktest("name = \"sma\"\n".to_string());
    let answer = single(a_report(), None, None);
    let back = save(
        Response::Report(answer.clone()),
        Some(ledger()),
        None,
        start(&request, &clock),
        runs.path(),
        &clock,
        None,
    );
    assert!(matches!(back, Response::Report(ref report) if *report == answer));
    let walk = Request::RunWalkforwardProfile { profile_toml: "[walkforward]\n".to_string() };
    let combinatorial = Response::CombinatorialWalkforwardReport(combinatorial_report(Vec::new()));
    save(combinatorial, Some(ledger()), None, start(&walk, &clock), runs.path(), &clock, None);

    let scan = vike_runs::scan_runs(runs.path());
    assert_eq!(scan.runs.len(), 2, "{:?}", scan.diagnostics);
    for run in &scan.runs {
        let kept = vike_runs::read_trades(&run.dir);
        match run.manifest.detail["protocol"].as_str() {
            Some("single") => assert_eq!(kept.unwrap().trades, ledger().trades),
            _ => assert!(matches!(kept, Err(vike_runs::RunReadError::Missing { .. }))),
        }
    }
}

/// `config.saved_runs_per_strategy`: after three saved single backtests of ONE strategy file, a retention of 2 removes
/// the oldest, so the key this saver writes under `detail` is the one the rule counts by. The combinatorial walk-forward
/// names no strategy file and is never counted.
#[test]
fn the_retention_counts_the_runs_this_saver_writes_and_removes_the_oldest() {
    let runs = ScratchRuns::new();
    let request = Request::RunBacktest("name = \"sma\"\n".to_string());
    let answer = single(a_report(), None, None);
    for secs in [1_800_000_000, 1_800_000_100, 1_800_000_200] {
        let clock = at(secs);
        save(
            Response::Report(answer.clone()),
            None,
            None,
            start(&request, &clock),
            runs.path(),
            &clock,
            None,
        );
    }
    let walk = Request::RunWalkforwardProfile { profile_toml: "[walkforward]\n".to_string() };
    let clock = at(1_700_000_000);
    let combinatorial = Response::CombinatorialWalkforwardReport(combinatorial_report(Vec::new()));
    save(combinatorial, None, None, start(&walk, &clock), runs.path(), &clock, None);
    let oldest = vike_runs::scan_runs(runs.path())
        .runs
        .iter()
        .find(|run| run.manifest.finished_at == utc_rfc3339(1_800_000_000))
        .expect("the first single run was saved")
        .run_id
        .clone();

    let retention = vike_runs::RunRetention {
        keep_per_strategy: 2,
        // No mark store: nothing is marked.
        marks_root: runs.folder().join("absent-marks"),
    };
    prune(&retention, runs.path());

    let scan = vike_runs::scan_runs(runs.path());
    assert_eq!(scan.runs.len(), 3, "{:?}", scan.diagnostics);
    assert!(scan.runs.iter().all(|run| run.run_id != oldest), "{oldest} was not removed");
    assert_eq!(
        scan.runs.iter().filter(|run| run.manifest.detail["protocol"] == "single").count(),
        2
    );
}

/// REVIEW-LIVE-MONEY H1: below the optional writers' free-space floor (`vike_boot::disk_floor`, here over a FAKE
/// reader of a disk with 1 GiB of 100 free) a single backtest is answered with the same bytes and NOTHING is written
/// under the runs root; with room, the same answer is saved as before.
#[test]
fn below_the_free_space_floor_the_answer_returns_and_nothing_is_saved() {
    let runs = ScratchRuns::new();
    let clock = at(1_800_000_000);
    let request = Request::RunBacktest("name = \"sma\"\n".to_string());
    let answer = single(a_report(), None, None);
    let floor = vike_boot::disk_floor::DiskFloor::of_mib(10_240);
    let disk = |available: u64| {
        move |_: &Path| {
            Ok::<_, String>(vike_boot::disk_floor::FilesystemSpace {
                available_bytes: available,
                total_bytes: 100 << 30,
            })
        }
    };
    let full = floor.refusal_with(runs.path(), disk(1 << 30));
    assert!(full.is_some(), "the premise: 1 GiB free is below a 10 GiB floor");
    let back = save(
        Response::Report(answer.clone()),
        None,
        None,
        start(&request, &clock),
        runs.path(),
        &clock,
        full,
    );
    assert!(
        matches!(back, Response::Report(ref report) if *report == answer),
        "the answer is untouched"
    );
    assert!(!runs.path().exists(), "nothing written: no runs database");

    let room = floor.refusal_with(runs.path(), disk(50 << 30));
    assert_eq!(room, None);
    save(Response::Report(answer), None, None, start(&request, &clock), runs.path(), &clock, room);
    assert_eq!(vike_runs::scan_runs(runs.path()).runs.len(), 1, "with room it is saved");
}

/// The profile of one backtest of the strategy file, as a summarized run's request carries it.
const SMA_PROFILE: &str = "[strategy]\nfile = \"trend/sma_cross.rs\"\n";

/// A summarized `RunBacktest` of [`SMA_PROFILE`]: what a Studio Run sends (the research-cloud plan's row 5.4).
fn summarized_backtest() -> Request {
    Request::Summarized(Box::new(Request::RunBacktest(SMA_PROFILE.to_string())))
}

/// A parameter search of the strategy file over an empty grid.
fn profile_scan() -> Request {
    Request::RunParamscanProfile {
        profile_toml: format!("{SMA_PROFILE}[paramscan]\nfast = [5, 9]\n"),
        rank_by: None,
        search: None,
    }
}

/// What a summarized run of the strategy file leaves: its profile, and `RunBacktest`'s answer for it, its ledger with it.
fn studio_run() -> StudioRun {
    StudioRun {
        profile_toml: SMA_PROFILE.to_string(),
        answer: Response::Report(single(a_report(), Some(forecasts()), Some(ledger()))),
        equity_log: None,
    }
}

/// A summarized run is saved as the plain run it wraps, through the one saver: kind `backtest`, `single`, the file and
/// its sha256 under `detail` (the key the retention counts by), its profile as `config.toml`, the plain report, its
/// forecasts and its trade ledger in their own documents. With saving off nothing is written.
#[test]
fn a_summarized_run_is_saved_as_the_profile_run_it_left() {
    let runs = ScratchRuns::new();
    let request = summarized_backtest();
    save_studio(
        studio_run(),
        None,
        None,
        None,
        start(&request, &at(1_800_000_000)),
        runs.path(),
        &at(1_800_000_009),
        None,
    );

    let scan = vike_runs::scan_runs(runs.path());
    assert_eq!(scan.runs.len(), 1, "{:?}", scan.diagnostics);
    let run = &scan.runs[0];
    assert_eq!(run.manifest.kind, BACKTEST_RUN_KIND);
    assert_eq!(run.manifest.detail["protocol"], "single");
    assert_eq!(run.manifest.detail["strategy_file"], "trend/sma_cross.rs");
    assert_eq!(run.manifest.detail["strategy_sha256"], "ab".repeat(32));
    assert_eq!(run.manifest.started_at, utc_rfc3339(1_800_000_000));
    assert_eq!(vike_runs::read_config_toml(&run.dir).unwrap(), studio_run().profile_toml);
    assert_eq!(vike_runs::read_forecasts(&run.dir).unwrap().forecasts, forecasts().forecasts);
    assert_eq!(vike_runs::read_trades(&run.dir).unwrap().trades, ledger().trades);
    let plain: Value = serde_json::from_str(&serde_json::to_string(&a_report()).unwrap()).unwrap();
    assert_eq!(report_json(&run.dir), plain, "report.json is the report alone");
    let Response::Report(answer) = studio_run().answer else { panic!("a single run's answer") };
    let report = vike_runs::read_document(&run.dir, vike_runs::REPORT_FILE).unwrap();
    assert_eq!(String::from_utf8(report).unwrap(), report_json_before(&answer), "byte for byte");
    let mut ledger_before = serde_json::to_string_pretty(&ledger()).unwrap();
    ledger_before.push('\n');
    let ledger_now = vike_runs::read_document(&run.dir, vike_runs::TRADES_FILE).unwrap();
    assert_eq!(String::from_utf8(ledger_now).unwrap(), ledger_before, "trades.json, byte for byte");

    save_studio(studio_run(), None, None, None, None, runs.path(), &at(1_800_000_100), None);
    assert_eq!(vike_runs::scan_runs(runs.path()).runs.len(), 1, "saving off writes nothing");
}

/// **A summarized single run keeps its whole curve in the run it is saved as** (decision 0078's amendment of
/// 2026-11-18), a summarized `RunBacktest` as a Studio Run does: `vike_runs::EQUITY_CURVE_SECTION` reads back as the curve
/// handed to the saver, the saver answers the run's id and [`with_saved_run`] writes it into the summary. A scan keeps
/// no whole curve even when one is handed.
#[test]
fn a_summarized_single_run_is_saved_with_its_whole_curve_and_named_in_its_summary() {
    let runs = ScratchRuns::new();
    let clock = at(1_800_000_000);
    let curve = RunEquityCurve {
        equity: vec![1000.0, 1000.5, 999.25],
        timestamp: vec![0, 60_000, 120_000],
    };
    let request = Request::Summarized(Box::new(Request::RunBacktest(
        "[strategy]\nfile = \"trend/sma_cross.rs\"\n".to_string(),
    )));
    let saved = save_studio(
        studio_run(),
        Some(&curve),
        None,
        None,
        start(&request, &clock),
        runs.path(),
        &clock,
        None,
    )
    .expect("saved");
    let dir = vike_runs::finished_run_dir(runs.path(), &saved).expect("a finished run");
    assert_eq!(vike_runs::read_equity_curve(&dir).unwrap(), curve);
    assert_eq!(vike_runs::read_trades(&dir).unwrap().trades, ledger().trades);

    let summary = vike_backtesthub_client::summary::RunSummaryWire::default();
    let named = with_saved_run(Response::RunSummary(Box::new(summary)), Some(saved.clone()));
    assert!(matches!(named, Response::RunSummary(s) if s.saved_run == saved));
    assert!(matches!(with_saved_run(Response::Pong, Some(saved)), Response::Pong));

    let scanned = save_studio(
        scan_run_for_curve(),
        Some(&curve),
        None,
        None,
        start(&profile_scan(), &clock),
        runs.path(),
        &clock,
        None,
    )
    .expect("saved");
    let dir = vike_runs::finished_run_dir(runs.path(), &scanned).expect("a finished run");
    assert!(vike_runs::read_equity_curve(&dir).is_err(), "a scan keeps no whole curve");
}

/// A two-series recipe of a curve hashing `fnv`, each series stamped over `days` UTC days (the second series' last day
/// provisional, and a stamp past `i64`'s range, so the round trip is tested where JSON and msgpack differ).
fn stamped_recipe(fnv: String, days: i64) -> vike_backtest::run::equity_log::EquityLogRecipe {
    use vike_backtest::run::equity_log::{EquityLogRecipe, EquityLogSeries};
    let series = |symbol: &str, last_provisional: bool| EquityLogSeries {
        venue: "binance".into(),
        symbol: symbol.into(),
        source: None,
        interval: "1m".into(),
        from: Some(0),
        to: None,
        splits: Vec::new(),
        first_bar: 0,
        last_bar: (days - 1) * 86_400_000,
        closes_fnv: "00000000000000ff".into(),
        days: Some(
            (0..days)
                .map(|day| BarDay {
                    day: 20_000 + day,
                    stamp: u64::MAX - day as u64,
                    provisional: last_provisional && day == days - 1,
                })
                .collect(),
        ),
    };
    EquityLogRecipe {
        format: 1,
        build: Some("aaaaaaa".into()),
        steps: 3,
        curve_fnv: fnv,
        cash: 1000.0,
        currency: "USD".into(),
        decide: "sequential".into(),
        symbols: vec!["BTCUSDT".into(), "ETHUSDT".into()],
        values: vec![vike_model::ContractValue::linear(1.0); 2],
        series: vec![series("BTCUSDT", false), series("ETHUSDT", true)],
    }
}

/// **A summarized single bar run keeps its EVENT LOG in the curve's place** (decision 0078's amendment of
/// 2026-11-19), its recipe as the manifest's `detail.equity_log_recipe` and its day stamps as
/// `vike_runs::DAY_STAMPS_SECTION` (the amendment's second line of that day: no stamp in the manifest), when that log
/// rebuilds the very curve the run is held with ([`curve_fnv`]); a log that names another curve is not trusted, and
/// the run keeps its curve.
#[test]
fn a_bar_run_saves_its_event_log_in_place_of_the_curve_it_rebuilds() {
    use vike_backtest::run::equity_log::{EquityLog, curve_fnv};
    let runs = ScratchRuns::new();
    let clock = at(1_800_000_000);
    let curve = RunEquityCurve {
        equity: vec![1000.0, 1000.5, 999.25],
        timestamp: vec![0, 60_000, 120_000],
    };
    let log = |fnv: String| EquityLog {
        recipe: stamped_recipe(fnv, 184),
        events: b"vikeelg1\0\0\0\0\0\0\0\0".to_vec(),
    };
    let request = Request::Summarized(Box::new(Request::RunBacktest(
        "[strategy]\nfile = \"trend/sma_cross.rs\"\n".to_string(),
    )));
    let kept = log(curve_fnv(&curve.equity, &curve.timestamp));
    let run = StudioRun { equity_log: Some(kept.clone()), ..studio_run() };
    let saved = save_studio(
        run,
        Some(&curve),
        None,
        None,
        start(&request, &clock),
        runs.path(),
        &clock,
        None,
    )
    .expect("saved");
    let dir = vike_runs::finished_run_dir(runs.path(), &saved).expect("a finished run");
    assert_eq!(vike_runs::read_equity_log(&dir).unwrap(), kept.events);
    assert!(vike_runs::read_equity_curve(&dir).is_err(), "the log, in the curve's place");
    let manifest = vike_runs::read_manifest(&dir).unwrap();
    assert_eq!(saved_recipe(&dir, &manifest.detail).unwrap(), kept.recipe, "every stamp, back");
    assert_eq!(manifest.detail["protocol"], "single");
    let text = String::from_utf8(vike_runs::read_document(&dir, vike_runs::MANIFEST_FILE).unwrap())
        .unwrap();
    assert!(!text.contains("\"stamp\"") && manifest.detail.get(INLINE_RECIPE_KEY).is_none());
    assert_eq!(manifest.detail[EQUITY_LOG_RECIPE_KEY]["day_stamps"]["count"], 2 * 184);
    let sidecar = vike_runs::read_day_stamps(&dir).unwrap();
    println!("SIZE: manifest {} bytes, day stamps {} bytes", text.len(), sidecar.len());

    // Not this run's day stamps (a manifest naming another run's, or whose count was edited): refused.
    let mut edited = manifest.detail.clone();
    edited[EQUITY_LOG_RECIPE_KEY]["day_stamps"]["fnv"] = "0".repeat(16).into();
    let why = saved_recipe(&dir, &edited).unwrap_err();
    assert!(why.contains("day_stamps hashes"), "{why}");
    let mut edited = manifest.detail.clone();
    edited[EQUITY_LOG_RECIPE_KEY]["day_stamps"]["count"] = 1.into();
    let why = saved_recipe(&dir, &edited).unwrap_err();
    assert!(why.contains("holds 368 day stamps of 2 series"), "{why}");

    let other = StudioRun { equity_log: Some(log("0".repeat(16))), ..studio_run() };
    let saved = save_studio(
        other,
        Some(&curve),
        None,
        None,
        start(&request, &clock),
        runs.path(),
        &clock,
        None,
    )
    .expect("saved");
    let dir = vike_runs::finished_run_dir(runs.path(), &saved).expect("a finished run");
    assert_eq!(
        vike_runs::read_equity_curve(&dir).unwrap(),
        curve,
        "an untrusted log keeps the curve"
    );
    assert!(vike_runs::read_equity_log(&dir).is_err());
    assert!(vike_runs::read_day_stamps(&dir).is_err());
    let detail = vike_runs::read_manifest(&dir).unwrap().detail;
    assert!(detail.get(EQUITY_LOG_RECIPE_KEY).is_none() && detail.get(INLINE_RECIPE_KEY).is_none());
    // A run that keeps no day stamps, read with the recipe of one that does: refused in words.
    let why = saved_recipe(&dir, &manifest.detail).unwrap_err();
    assert!(why.contains("no day_stamps"), "{why}");
}

/// **A `.rs` file's run held as its EVENT LOG** (its child pinned the bars and sent no curve: decision 0078's
/// amendment of 2026-11-19 on what the hub holds) is saved with that log, its recipe and day stamps, and no curve
/// file; a run's own log with no curve held (a run that was not summarized) keeps neither file, as before.
#[test]
fn a_run_held_as_its_log_is_saved_with_it_and_a_log_beside_no_curve_is_not() {
    use vike_backtest::run::equity_log::EquityLog;
    let runs = ScratchRuns::new();
    let clock = at(1_800_000_000);
    let held = EquityLog {
        recipe: stamped_recipe("0123456789abcdef".into(), 31),
        events: b"vikeelg1\0\0\0\0\0\0\0\0".to_vec(),
    };
    let summarized = start(&summarized_backtest(), &clock);
    let saved =
        save_studio(studio_run(), None, Some(&held), None, summarized, runs.path(), &clock, None)
            .expect("saved");
    let dir = vike_runs::finished_run_dir(runs.path(), &saved).expect("a finished run");
    assert_eq!(vike_runs::read_equity_log(&dir).unwrap(), held.events);
    assert!(vike_runs::read_equity_curve(&dir).is_err(), "no curve came up, none is written");
    let manifest = vike_runs::read_manifest(&dir).unwrap();
    assert_eq!(saved_recipe(&dir, &manifest.detail).unwrap(), held.recipe, "every stamp, back");

    let unsummarized = StudioRun { equity_log: Some(held), ..studio_run() };
    let plain = start(&Request::RunBacktest(SMA_PROFILE.to_string()), &clock);
    let saved = save_studio(unsummarized, None, None, None, plain, runs.path(), &clock, None)
        .expect("saved");
    let dir = vike_runs::finished_run_dir(runs.path(), &saved).expect("a finished run");
    assert!(vike_runs::read_equity_log(&dir).is_err(), "a log beside no curve is not kept");
    assert!(vike_runs::read_equity_curve(&dir).is_err());
}

/// **A summarized `RunBacktest`'s `config.toml` is the profile this process read off the request**, not the copy its
/// run (a sandboxed child) sent up: a curve rebuild reads that file.
#[test]
fn a_profile_runs_config_is_the_requests_profile_not_the_runs_copy() {
    let runs = ScratchRuns::new();
    let clock = at(1_800_000_000);
    let sent = "[strategy]\nfile = \"trend/sma_cross.rs\"\n";
    let request = Request::Summarized(Box::new(Request::RunBacktest(sent.to_string())));
    let copy = StudioRun { profile_toml: format!("{sent}# the run's own copy\n"), ..studio_run() };
    let saved =
        save_studio(copy, None, None, None, start(&request, &clock), runs.path(), &clock, None)
            .expect("saved");
    let dir = vike_runs::finished_run_dir(runs.path(), &saved).expect("a finished run");
    assert_eq!(vike_runs::read_config_toml(&dir).unwrap(), sent);
}

/// **A recipe written with its day stamps INLINE** (`detail.equity_log`, before they went apart) reads exactly as it
/// always did, with no section beside it; and the same recipe saved now reads back equal, so the two layouts hand a
/// rebuild one recipe. Nothing rewrites the manifest.
#[test]
fn a_run_saved_with_its_day_stamps_inline_reads_the_recipe_it_always_did() {
    let recipe = stamped_recipe("0123456789abcdef".into(), 31);
    let runs = ScratchRuns::new();
    let begun = start(&Request::RunBacktest(SMA_PROFILE.to_string()), &at(1_800_000_001)).unwrap();
    let dir = runs.path().join("1800000000-a-0");
    let inline = json!({ "protocol": "single", INLINE_RECIPE_KEY: recipe });
    let old = manifest_of("1800000000-a-0", inline.clone(), &begun, 1_800_000_000, &json!({}));
    vike_runs::RunWriter::create_in(&dir).unwrap().finish_run(&old).unwrap();
    let before = vike_runs::read_document(&dir, vike_runs::MANIFEST_FILE).unwrap();
    assert_eq!(saved_recipe(&dir, &inline).unwrap(), recipe);
    assert_eq!(vike_runs::read_document(&dir, vike_runs::MANIFEST_FILE).unwrap(), before);
    assert_eq!(
        vike_runs::run_sections(&dir).unwrap(),
        Some(Vec::new()),
        "nothing is added beside it"
    );

    let (apart, bytes) = day_stamps_apart(&recipe).unwrap();
    let now = json!({ "protocol": "single", EQUITY_LOG_RECIPE_KEY: apart });
    let apart_dir = runs.path().join("1800000001-a-0");
    let mut results = vike_runs::RunWriter::create_in(&apart_dir).unwrap();
    results.section(vike_runs::DAY_STAMPS_SECTION, &bytes).unwrap();
    let manifest = manifest_of("1800000001-a-0", now.clone(), &begun, 1_800_000_001, &json!({}));
    results.finish_run(&manifest).unwrap();
    assert_eq!(saved_recipe(&apart_dir, &now).unwrap(), recipe, "both layouts, one recipe");
    let why = saved_recipe(&dir, &json!({ "protocol": "single" })).unwrap_err();
    assert_eq!(why, "its manifest records no recipe");
}

/// A scan's saved run, for [`a_summarized_single_run_is_saved_with_its_whole_curve_and_named_in_its_summary`].
fn scan_run_for_curve() -> StudioRun {
    StudioRun {
        profile_toml: "[strategy]\nfile = \"trend/sma_cross.rs\"\n".to_string(),
        answer: Response::ParamscanReport(scan_report(&[])),
        equity_log: None,
    }
}

/// REVIEW-LIVE-MONEY H1 for a summarized run: below the free-space floor nothing is written under the runs root, and
/// the skip is logged at `error`.
#[test]
fn below_the_free_space_floor_a_summarized_run_is_not_saved_and_the_skip_is_logged() {
    let runs = ScratchRuns::new();
    let clock = at(1_800_000_000);
    let request = summarized_backtest();
    let floor = vike_boot::disk_floor::DiskFloor::of_mib(10_240);
    let full = floor.refusal_with(runs.path(), |_: &Path| {
        Ok::<_, String>(vike_boot::disk_floor::FilesystemSpace {
            available_bytes: 1 << 30,
            total_bytes: 100 << 30,
        })
    });
    assert!(full.is_some(), "the premise: 1 GiB free is below a 10 GiB floor");
    let ((), events) = vike_log::capture::captured(|| {
        save_studio(
            studio_run(),
            None,
            None,
            None,
            start(&request, &clock),
            runs.path(),
            &clock,
            full,
        );
    });
    assert!(!runs.path().exists(), "nothing written: no runs database");
    assert!(
        events.iter().any(|e| e.level == tracing::Level::ERROR && e.message.contains("NOT saved")),
        "the skip is logged at error: {events:?}"
    );
}

/// A parameter search is ONE run whose `report.json` is its table (every point's overrides and report, best first), and
/// the retention counts it under its strategy file with that file's other runs: three scans and a retention of 1
/// leave the newest and the one a person TAGGED, never more.
#[test]
fn a_scan_is_one_run_the_retention_counts_and_a_tagged_scan_is_kept() {
    let runs = ScratchRuns::new();
    let table = scan_report(&[5, 9]);
    let scan_run = || StudioRun {
        profile_toml: "[strategy]\nfile = \"trend/sma_cross.rs\"\n[paramscan]\nfast = [5, 9]\n"
            .into(),
        answer: Response::ParamscanReport(table.clone()),
        equity_log: None,
    };
    for secs in [1_800_000_000, 1_800_000_100, 1_800_000_200] {
        let clock = at(secs);
        let scan = start(&profile_scan(), &clock);
        save_studio(scan_run(), None, None, None, scan, runs.path(), &clock, None);
    }
    let by_age = runs_by_age;
    let saved = by_age(runs.path());
    assert_eq!(saved.len(), 3, "one run per scan, not one per point");
    for run in &saved {
        assert_eq!(run.manifest.detail["protocol"], "paramscan");
        assert_eq!(run.manifest.strategy_file(), Some("trend/sma_cross.rs"));
        assert_eq!(report_json(&run.dir), document_of(&table), "report.json is the scan's table");
    }
    vike_runs::add_tags(&saved[0].dir, &["keep".to_string()], None, 1_800_000_300).unwrap();

    let retention = vike_runs::RunRetention {
        keep_per_strategy: 1,
        marks_root: runs.folder().join("absent-marks"),
    };
    prune(&retention, runs.path());
    let left: Vec<String> = by_age(runs.path()).iter().map(|run| run.run_id.clone()).collect();
    assert_eq!(
        left,
        [saved[0].run_id.clone(), saved[2].run_id.clone()],
        "the tagged and the newest"
    );
}

/// The saved runs under `runs`, oldest first.
fn runs_by_age(runs: &Path) -> Vec<std::sync::Arc<vike_runs::ScannedRun>> {
    let mut scan = vike_runs::scan_runs(runs).runs;
    scan.sort_by(|a, b| a.manifest.finished_at.cmp(&b.manifest.finished_at));
    scan
}

/// The combinatorial walk-forward and the permutation test are counted too (nothing saved grows without bound): each
/// names its strategy file (a combinatorial walk on its paths, a permutation test at its top), so they count with the
/// file's other runs under the SAME never-delete rules. Over a retention of 1, the tagged, the marked and the
/// referenced one (a study's run names it) stay with the newest, and only the unprotected oldest goes.
#[test]
fn a_combinatorial_walk_and_a_permutation_test_count_under_the_retentions_rules() {
    let runs = ScratchRuns::new();
    let marks = tempfile::tempdir().unwrap();
    let (file, sha) = ("trend/sma_cross.rs", "ab".repeat(32));
    let combinatorial =
        combinatorial_report(vec![walk_results(file, &sha), walk_results(file, "")]);
    let permutation = |trained: bool| permutation_report(trained, file, &sha);
    let walk =
        Request::RunWalkforwardProfile { profile_toml: "[walkforward]\ngroups = 4\n".into() };
    let test = Request::RunBacktest("[permutation]\npermutations = 3\n".into());
    let answers = [
        (Response::CombinatorialWalkforwardReport(combinatorial.clone()), &walk),
        (Response::PermutationReport(permutation(false)), &test),
        (Response::CombinatorialWalkforwardReport(combinatorial.clone()), &walk),
        (Response::PermutationReport(permutation(true)), &test),
        (Response::CombinatorialWalkforwardReport(combinatorial), &walk),
    ];
    for (n, (answer, request)) in answers.into_iter().enumerate() {
        let clock = at(1_800_000_000 + 100 * n as i64);
        save(answer, None, None, start(request, &clock), runs.path(), &clock, None);
    }
    let saved = runs_by_age(runs.path());
    assert_eq!(saved.len(), 5);
    for run in &saved {
        assert_eq!(run.manifest.strategy_file(), Some(file), "{:?}", run.manifest.detail);
        assert_eq!(run.manifest.detail["strategy_sha256"], sha.as_str());
    }
    vike_runs::add_tags(&saved[1].dir, &["keep".to_string()], None, 1_800_000_500).unwrap();
    vike_runs::write_mark(marks.path(), "baseline/sma", &saved[2].run_id, None, 1_800_000_500)
        .unwrap();
    // A study's run that names the fourth (as a study names the runs it read).
    let study = create_run_dir(runs.path(), 1_800_000_350, None).unwrap();
    let manifest = RunManifest {
        schema: MANIFEST_SCHEMA,
        run_id: study.run_id.clone(),
        kind: "study".to_string(),
        produced_by: "test".to_string(),
        started_at: utc_rfc3339(1_800_000_350),
        finished_at: utc_rfc3339(1_800_000_350),
        git_sha: None,
        strategy_sdk: None,
        fingerprint: None,
        config: RunConfig { path: None, name: None },
        detail: json!({}),
        kept_rows: Vec::new(),
        cost: None,
    };
    let reads = json!({ "runs": [saved[3].run_id] });
    vike_runs::write_run_with(&study.path, &manifest, &reads, &RunExtras::default()).unwrap();

    let retention =
        vike_runs::RunRetention { keep_per_strategy: 1, marks_root: marks.path().to_path_buf() };
    prune(&retention, runs.path());
    let left: Vec<String> = runs_by_age(runs.path())
        .iter()
        .filter(|run| run.manifest.kind == BACKTEST_RUN_KIND)
        .map(|run| run.run_id.clone())
        .collect();
    let kept: Vec<String> = saved[1..].iter().map(|run| run.run_id.clone()).collect();
    assert_eq!(
        left, kept,
        "the tagged, the marked, the referenced and the newest; the oldest went"
    );
}

// --- a summarized profile search's save, row by row (decision 0078's amendment of 2026-11-19) -------------------

/// The start `handle_request` takes for a summarized profile search.
fn search_start(clock: &dyn Clock) -> Option<SavedRunStart> {
    let search = Request::RunParamscanProfile {
        profile_toml: "name = \"scan\"\n[paramscan]\nfast = [1, 2]\n".to_string(),
        rank_by: None,
        search: None,
    };
    start(&Request::Summarized(Box::new(search)), clock)
}

/// One row of a search's whole report, as the search hands it over.
const SEARCH_ROW: &str = r#"{"overrides":[["fast",1]],"report":null,"error":"no bars"}"#;

/// The search's whole report with no rows.
const SEARCH_TAIL: &str = r#"{"rows":[],"rank_by":"sharpe","strategy_file":"trend/momentum.rs"}"#;

/// The summary the search answers its client.
fn search_summary() -> Response {
    Response::ParamscanProfileSummary(Box::new(
        vike_backtesthub_client::summary::ParamscanProfileSummaryWire {
            run: "a-1".to_string(),
            saved_run: String::new(),
            total: 2,
            page_size: 1000,
            axes: Vec::new(),
            rows: Vec::new(),
            rank_by: "sharpe".to_string(),
            summary: None,
            account_currency: None,
            engine: Default::default(),
            strategy_file: "trend/momentum.rs".to_string(),
            strategy_sha256: String::new(),
            strategy_sdk: None,
            data_warnings: Vec::new(),
            strategy_failures: Default::default(),
            answered_from_saved_run: String::new(),
            overfit: None,
        },
    ))
}

/// The saved run `response` names, or `None` when it names none.
fn saved_run_of(response: &Response) -> Option<String> {
    match response {
        Response::ParamscanProfileSummary(summary) if !summary.saved_run.is_empty() => {
            Some(summary.saved_run.clone())
        }
        _ => None,
    }
}

/// Every run of the runs database `runs`, finished or not.
fn entries(runs: &Path) -> Vec<String> {
    every_run(runs)
}

/// The rows arrive one at a time and the run is the plain verb's: its `report.json` the whole report's compact text,
/// protocol `paramscan`, counted under its file, named in the summary; its sections are the report and its config and
/// nothing else (its rows are made from the report), and it keeps no file of its own (decision 0078's amendments of
/// 2026-12-15).
#[test]
fn a_summarized_search_is_saved_as_its_rows_arrive() {
    let runs = ScratchRuns::new();
    let mut save = ParamscanSave::new(search_start(&at(1_800_000_000)), runs.path(), None);
    save.row(Some(SEARCH_ROW)).expect("under the caps");
    save.row(Some(SEARCH_ROW)).expect("under the caps");
    save.tail(SEARCH_TAIL.to_string());
    let answer = save.finish(search_summary(), &at(1_800_000_060));

    let id = saved_run_of(&answer).expect("the summary names its saved run");
    let dir = vike_runs::finished_run_dir(runs.path(), &id).expect("a finished run");
    let report = vike_runs::read_document(&dir, vike_runs::REPORT_FILE).unwrap();
    let rest = SEARCH_TAIL.strip_prefix("{\"rows\":[]").unwrap();
    let whole = format!("{{\"rows\":[{SEARCH_ROW},{SEARCH_ROW}]{rest}\n");
    assert_eq!(String::from_utf8(report).unwrap(), whole);
    let sections = vike_runs::run_sections(&dir).unwrap().expect("a container");
    assert_eq!(sections, [vike_runs::REPORT_SECTION, vike_runs::CONFIG_SECTION]);
    assert_eq!(vike_runs::run_files(&dir).unwrap(), Some(Vec::new()), "no file of its own");
    assert!(runs.path().is_file(), "the runs root is ONE database file");
    let manifest = vike_runs::read_manifest(&dir).unwrap();
    assert_eq!(manifest.detail["protocol"], "paramscan");
    assert_eq!(manifest.strategy_file(), Some("trend/momentum.rs"));
    assert_eq!(manifest.config.name.as_deref(), Some("scan"));
}

/// A point whose whole report could not cross the child's pipe (over its 64 MiB frame cap, so past the row cap too):
/// the search is refused, the run already begun is REMOVED, not left a half-written document no prune would ever
/// count, and nothing is written after.
#[test]
fn a_row_over_the_frame_cap_removes_the_run_it_began() {
    let runs = ScratchRuns::new();
    let mut save = ParamscanSave::new(search_start(&at(1_800_000_000)), runs.path(), None);
    save.row(Some(SEARCH_ROW)).expect("under the caps");
    assert_eq!(entries(runs.path()).len(), 1, "the run is begun at its first row");
    let refused = RefusalUserWrite::SearchRowOverCap { cap_mib: MAX_SAVED_ROW_BYTES >> 20 };
    assert_eq!(save.row(None), Err(refused.clone()));
    assert_eq!(save.over_cap(), Some(&refused), "the cap is the search's answer");
    assert!(entries(runs.path()).is_empty(), "and removed when it cannot be finished");
    save.row(Some(SEARCH_ROW)).expect("a stopped save refuses nothing more");
    save.tail(SEARCH_TAIL.to_string());
    let answer = save.finish(search_summary(), &at(1_800_000_060));
    assert_eq!(saved_run_of(&answer), None, "the answer goes back, naming no run");
    assert!(entries(runs.path()).is_empty(), "nothing begins again after the stop");
}

/// A search that ends without its summary (cancelled, or its child died mid-answer) answers its error, and the run
/// it began is removed; so is one whose save is dropped unfinished.
#[test]
fn a_search_that_ends_without_its_summary_removes_the_run_it_began() {
    let runs = ScratchRuns::new();
    let mut save = ParamscanSave::new(search_start(&at(1_800_000_000)), runs.path(), None);
    save.row(Some(SEARCH_ROW)).expect("under the caps");
    let answer = save.finish(Response::Error("cancelled".to_string()), &at(1_800_000_060));
    assert!(matches!(answer, Response::Error(ref why) if why == "cancelled"));
    assert!(entries(runs.path()).is_empty(), "{:?}", entries(runs.path()));

    let mut dropped = ParamscanSave::new(search_start(&at(1_800_000_000)), runs.path(), None);
    dropped.row(Some(SEARCH_ROW)).expect("under the caps");
    drop(dropped);
    assert!(entries(runs.path()).is_empty(), "{:?}", entries(runs.path()));
}

/// The free-space floor is asked before the first byte and again as the report grows: refusing part-way removes
/// the run begun, and refusing at the start begins none.
#[test]
fn the_free_space_floor_is_asked_as_the_report_grows() {
    let runs = ScratchRuns::new();
    let asked = std::cell::Cell::new(0);
    let room = |_: &Path| {
        asked.set(asked.get() + 1);
        (asked.get() > 2).then(|| "the disk is full".to_string())
    };
    let mut save =
        ParamscanSave::new(search_start(&at(1_800_000_000)), runs.path(), Some(Box::new(room)));
    // Asked at every row once a row's bytes are written, as a real save is every `ROOM_CHECK_BYTES`.
    save.room_every = 1;
    save.row(Some(SEARCH_ROW)).expect("under the caps");
    save.row(Some(SEARCH_ROW)).expect("under the caps");
    assert_eq!(
        (asked.get(), entries(runs.path()).len()),
        (2, 1),
        "two rows, two looks, one run begun"
    );
    // The floor's refusal saves nothing more and costs the search nothing: no cap refused it.
    save.row(Some(SEARCH_ROW)).expect("a floor's refusal is no cap");
    assert_eq!(asked.get(), 3);
    assert!(entries(runs.path()).is_empty(), "the refusal removed what was begun");
    save.tail(SEARCH_TAIL.to_string());
    assert_eq!(saved_run_of(&save.finish(search_summary(), &at(1_800_000_060))), None);

    let full = |_: &Path| Some("the disk is full".to_string());
    let mut save =
        ParamscanSave::new(search_start(&at(1_800_000_000)), runs.path(), Some(Box::new(full)));
    save.row(Some(SEARCH_ROW)).expect("a floor's refusal is no cap");
    save.tail(SEARCH_TAIL.to_string());
    assert_eq!(saved_run_of(&save.finish(search_summary(), &at(1_800_000_060))), None);
    assert!(entries(runs.path()).is_empty(), "a refusal at the start writes nothing");
    assert_eq!(ROOM_CHECK_BYTES, 64 << 20, "the real save looks every 64 MiB");
}

/// One row past [`MAX_SAVED_ROW_BYTES`], or the report past [`MAX_SAVED_REPORT_BYTES`] (its rows or its closing tail),
/// REFUSES the search (scaled caps here, the real ones below): its run is removed, nothing more is written, the cap
/// is kept as its answer, and the runs database still reads.
#[test]
fn a_search_past_its_caps_is_refused_and_writes_nothing() {
    let runs = ScratchRuns::new();
    let start = || search_start(&at(1_800_000_000));
    let mut save = ParamscanSave::new(start(), runs.path(), None).capped(1 << 20, 2 << 20);
    save.row(Some(SEARCH_ROW)).expect("under the caps");
    let wide = format!(r#"{{"error":"{}"}}"#, "x".repeat(1 << 20));
    assert_eq!(save.row(Some(&wide)), Err(RefusalUserWrite::SearchRowOverCap { cap_mib: 1 }));
    assert!(entries(runs.path()).is_empty(), "the run begun is removed");

    // Rows of half a MiB: the fourth passes 2 MiB with the opening and the commas.
    let half = format!(r#"{{"error":"{}"}}"#, "x".repeat((1 << 19) - 12));
    let mut save = ParamscanSave::new(start(), runs.path(), None).capped(1 << 20, 2 << 20);
    for _ in 0..3 {
        save.row(Some(&half)).expect("under the caps");
    }
    let refused = RefusalUserWrite::SearchOverCap { cap_mib: 2 };
    assert_eq!(save.row(Some(&half)), Err(refused.clone()));
    assert_eq!(save.over_cap(), Some(&refused));
    assert!(entries(runs.path()).is_empty(), "the run begun is removed");
    save.row(Some(&half)).expect("a stopped save refuses nothing more");
    save.tail(SEARCH_TAIL.to_string());
    assert_eq!(saved_run_of(&save.finish(search_summary(), &at(1_800_000_060))), None);
    assert!(entries(runs.path()).is_empty(), "nothing is written after");

    // A tail that would carry the report past its cap is refused the same way.
    let mut save = ParamscanSave::new(start(), runs.path(), None).capped(1 << 20, 1 << 20);
    save.row(Some(&half)).expect("under the caps");
    save.tail(format!(r#"{{"rows":[],"x":"{}"}}"#, "y".repeat(1 << 19)));
    assert_eq!(save.over_cap(), Some(&RefusalUserWrite::SearchOverCap { cap_mib: 1 }));
    assert_eq!(saved_run_of(&save.finish(search_summary(), &at(1_800_000_060))), None);
    assert!(entries(runs.path()).is_empty(), "the runs database reads, and holds no run");
}

/// **The largest honest search is saved whole under the REAL caps**: the largest grid one may run
/// (`PARAMSCAN_POINTS_MAX`, 50,000 points), each row as wide as the widest measured on the CI box (23.5 kB), lands as one
/// finished run with every row, and a row at the row cap itself is admitted.
#[test]
fn the_largest_honest_search_is_saved_under_the_real_caps() {
    use vike_backtesthub_client::summary::PARAMSCAN_POINTS_MAX;
    const WIDEST_ROW: usize = 23_500;
    let runs = ScratchRuns::new();
    let mut save = ParamscanSave::new(search_start(&at(1_800_000_000)), runs.path(), None);
    let shell = r#"{"overrides":[["fast",1]],"report":null,"error":""}"#;
    let padding = "x".repeat(WIDEST_ROW - shell.len());
    let row = format!(r#"{{"overrides":[["fast",1]],"report":null,"error":"{padding}"}}"#);
    assert_eq!(row.len(), WIDEST_ROW);
    for _ in 0..PARAMSCAN_POINTS_MAX {
        save.row(Some(&row)).expect("an honest row under the caps");
    }
    save.tail(SEARCH_TAIL.to_string());
    assert_eq!(save.over_cap(), None);
    let answer = save.finish(search_summary(), &at(1_800_000_060));
    let id = saved_run_of(&answer).expect("the largest search is saved");
    vike_runs::finished_run_dir(runs.path(), &id).expect("a finished run");
    let peak = (PARAMSCAN_POINTS_MAX * (WIDEST_ROW + 1)) as u64;
    assert!(peak * 3 / 2 < MAX_SAVED_REPORT_BYTES, "the cap leaves the peak ({peak} bytes) room");

    let mut save = ParamscanSave::new(search_start(&at(1_800_000_000)), runs.path(), None);
    let at_cap = format!(r#"{{"error":"{}"}}"#, "x".repeat(MAX_SAVED_ROW_BYTES as usize - 12));
    assert_eq!(at_cap.len() as u64, MAX_SAVED_ROW_BYTES);
    save.row(Some(&at_cap)).expect("a row AT the row cap is admitted");
}

/// A saved VECTOR run's manifest names its engine, whichever protocol it is: a search and a walk by their own field
/// (a combinatorial walk by its first path's), a single run by its stamp. An event run's manifest carries no such key.
#[test]
fn a_vector_runs_manifest_names_its_engine_and_an_event_runs_does_not() {
    let stamped =
        |engine: &str| json!({"realism": {"schema": 1, "values": {"run.engine": engine}}});
    for (protocol, report) in [
        ("single", stamped("vector")),
        ("paramscan", json!({"engine": "vector", "rows": []})),
        ("walkforward", json!({"engine": "vector", "overall": {}})),
        ("combinatorial_walkforward", json!({"paths": [{"engine": "vector"}]})),
    ] {
        assert_eq!(detail_of(protocol, &report)["engine"], "vector", "{protocol}");
    }
    for report in [
        stamped("events"),
        json!({"rows": []}),
        json!({"paths": [{}]}),
        json!({"engine": "events"}),
    ] {
        assert_eq!(detail_of("single", &report).get("engine"), None, "{report}");
    }
}

#[path = "saved_run_measure_tests.rs"]
#[cfg(test)]
mod saved_run_measure_tests;
