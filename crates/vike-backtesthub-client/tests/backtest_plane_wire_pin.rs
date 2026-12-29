//! **The backtest plane's bytes, frozen before its protocol left this crate.** Every `Request` and
//! `Response` variant the backtesthub speaks, built with every optional field both present and absent,
//! encodes to EXACTLY the line committed for it, and that line decodes and re-encodes to itself. The files'
//! first lines are the handshake's, held through `vike_hub_protocol::handshake`'s types, so the deletion of
//! this protocol's copies (decision 0288's amendment of 2026-11-21) is proven to have moved no byte.
//!
//! Exact string equality, not `tests/wire_tag_fixtures.rs`' subset: this guards a MOVE, where a key
//! that changed its order or a field that appeared is the defect. A legitimate additive field later
//! adds a new line here; it never edits one.
//!
//! The expected bytes sit in `fixtures/`, out of reach of an edit under `crates/`. A mismatch prints
//! this build's whole encoding, so the capture is a run of this test; re-capturing to make it pass is
//! the failure this file exists to catch.

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use vike_analytics::metric_catalog::MetricId;
use vike_analytics::overfit::OverfitStats;
use vike_analytics::paramscan::{ParamscanReport, ParamscanRow, RankBy, RankMetric};
use vike_analytics::permutation::PermutationTestReport;
use vike_analytics::record::{NoteAnalyticsInvalid, NoteAnalyticsLabel};
use vike_analytics::results::{
    TradingResults, TradingResultsExtendedMetrics, TradingResultsHonesty,
};
use vike_analytics::walkforward::{
    CombinatorialWalkforwardReport, WalkforwardResults, WalkforwardResultsStep,
    WalkforwardWindowTimes,
};
use vike_analytics::zero_trade::{DenialDetail, DenialExample};
use vike_analytics::{
    TRADING_RESULTS_TABLE_SCHEMA, TradingResultsTable, TradingResultsTableMetricValues,
};
use vike_backtesthub_client::home_files::{HomeFileAnswer, HomeFileRequest, WireHomeEntry};
use vike_backtesthub_client::job::{
    JobStateWire, JobWire, QuotaPeriodWire, QuotaWire, RunPhasesWire, TariffLeftWire,
};
use vike_backtesthub_client::msgpack_body::write_reply;
use vike_backtesthub_client::price::{PriceBasis, ReferenceCase, RunPrice, RunPriceInstrument};
use vike_backtesthub_client::proto::{
    Request, Response, SearchSelectionWire, StrategyFileBuildWire, StudyRunRequestWire,
    WireMigratedStrategyFile, WireReferenceRow, WireSpelling, WireStrategyCatalog,
    WireStrategyFile,
};
use vike_backtesthub_client::refusals::RefusalBacktesthubLegacy;
use vike_backtesthub_client::report::{BacktestReportWire, ReportKindWire, ReportWire};
use vike_backtesthub_client::sdk_source::{WireSdk, WireSdkEntry, WireSdkFile, WireSdkListing};
use vike_backtesthub_client::study::{
    RunStateWire, StudyTierWire, WireListedRun, WireListedStudy, WirePrunableRun, WirePrunableRuns,
    WireRunArtifact, WireRunList, WireRunMark, WireRunTagged, WireStudyArtifact, WireStudyListing,
    WireStudyReport,
};
use vike_backtesthub_client::summary::{
    CurvePageWire, ParamscanProfileSummaryWire, ParamscanRowSummaryWire, ParamscanRowsPageWire,
    RefusedRowWire, ReturnsHistogramWire, RunSummaryWire, TradesPageWire, WalkforwardSummaryWire,
};
use vike_backtesthub_client::wire_studio::{
    CostModelStampWire, TradingRecordWire, WalkforwardResultsWire,
};
use vike_errors::{ErrorCode, ErrorId, KeptError};
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::frame::{BodyCodec, decode_body, encode_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_hub_protocol::progress::{HubProgress, ProgressState};
use vike_hub_protocol::refusal::HubRefusal;
use vike_model::params::ParamValue;
use vike_model::run_request::engine::RunEngine;
use vike_model::{OrderDrop, Trade};
use vike_runs::{RunDataSeries, RunFigures, RunFilter, RunKind, RunSort};
use vike_utility::errors::{DiagnosticSeverity, SourceDiagnostic};

const REQUEST_LINES: &str = "fixtures/datahub_wire/v7_backtest_plane_requests.jsonl";
const RESPONSE_LINES: &str = "fixtures/datahub_wire/v7_backtest_plane_responses.jsonl";

/// A sample SDK file's path, spelled in two literals: xtask's scan for another crate's `.rs` read as text
/// (`xtask/src/ci/tables/readers.rs`'s `SOURCES_READ_AS_TEXT`) would take a whole one for a read of the real
/// file, and the path-key gate (`crates/vike-ops/tests/hygiene/path_key_gate.rs`) for a key git must track.
const TACTICS_LIB: &str = concat!("crates", "/vike-tactics/src/lib.rs");

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn golden_lines(rel: &str) -> Vec<String> {
    let text = std::fs::read_to_string(repo_root().join(rel))
        .unwrap_or_else(|e| panic!("{rel} could not be read ({e}): restore it from git"));
    text.lines().filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// Encode `samples` and hold them to `golden` (lines of `rel`), line for line and in both directions.
fn assert_frozen<T: Serialize + DeserializeOwned>(samples: &[T], golden: &[String], rel: &str) {
    let actual: Vec<String> =
        samples.iter().map(|s| serde_json::to_string(s).expect("the wire types encode")).collect();
    assert_eq!(
        actual,
        golden,
        "THE BACKTEST PLANE'S BYTES CHANGED: {rel} is frozen. Fix the code, not the file.\nTHIS BUILD \
         ENCODES:\n{}\n",
        actual.join("\n")
    );
    for line in golden {
        let decoded: T = serde_json::from_str(line)
            .unwrap_or_else(|e| panic!("a frozen frame no longer decodes ({e}): {line}"));
        assert_eq!(&serde_json::to_string(&decoded).expect("re-encode"), line);
    }
}

/// The handshake's frames, the first lines of [`REQUEST_LINES`]: `vike_hub_protocol::handshake`'s types since this
/// protocol's copies were deleted (decision 0288's amendment of 2026-11-21), and the same bytes.
fn handshake_requests() -> Vec<HandshakeFrame> {
    vec![
        HandshakeFrame::Hello { proto_version: 7 },
        HandshakeFrame::Auth { scope: Scope::Read, mac: vec![1, 2, 3] },
        HandshakeFrame::Auth { scope: Scope::Write, mac: vec![] },
    ]
}

/// The replies to them, the first lines of [`RESPONSE_LINES`].
fn handshake_responses() -> Vec<HandshakeReply> {
    vec![
        HandshakeReply::Welcome {
            proto_version: 7,
            features: vec!["backtest".to_string(), "auth".to_string()],
            nonce: None,
            catalog: None,
        },
        HandshakeReply::Welcome {
            proto_version: 7,
            features: vec![],
            nonce: Some([7u8; 32]),
            catalog: None,
        },
        HandshakeReply::AuthOk { scope: Scope::Read, admitted: None },
        HandshakeReply::AuthOk { scope: Scope::Write, admitted: None },
        HandshakeReply::AuthDenied { reason: "bad mac".to_string() },
    ]
}

fn requests() -> Vec<Request> {
    // 2026-12-10: the Studio's three verbs' thirteen request lines and `ReadPoint`'s one went with the verbs (the
    // research-cloud plan's row 5.4): the Studio runs a profile.
    vec![
        Request::Ping,
        Request::RunBacktest("[data]\nvenue = \"binance\"\n".to_string()),
        Request::RunParamscanProfile {
            profile_toml: "[paramscan]\nfast = [5, 10]\n".to_string(),
            rank_by: None,
            search: None,
        },
        Request::RunParamscanProfile {
            profile_toml: "[paramscan]\nfast = [5, 10]\n".to_string(),
            rank_by: Some("multi".to_string()),
            search: Some(SearchSelectionWire {
                optimizer: Some("tpe".to_string()),
                euler_depth: Some("2".to_string()),
                trials: Some("128".to_string()),
                seed: Some("7".to_string()),
            }),
        },
        Request::RunWalkforwardProfile {
            profile_toml: "[walkforward]\nn_splits = 3\n".to_string(),
        },
        Request::RunStudy(Box::new(StudyRunRequestWire {
            study: "cohort".to_string(),
            recipe_toml: "[learner]\nnum_iterations = 400\n".to_string(),
            from: "2026-04-07T05".to_string(),
            to: "1785906000".to_string(),
            ..StudyRunRequestWire::default()
        })),
        Request::ListStrategies,
        // 2026-12-10: the named run's two request lines went with the verbs (decision 0064's status).
        // Added 2026-11-13: the strategy-file list and read (`FEATURE_STRATEGY_FILES`), new lines.
        Request::ListStrategyFiles,
        Request::ReadStrategyFile { file: "trend/momentum.rs".to_string() },
        Request::SaveStrategyFile {
            file: "trend/momentum.rs".to_string(),
            text: "//! Momentum.\npub fn build() {}\n".to_string(),
            confirm_live: false,
        },
        // Added 2026-11-16: the Studio's Build through this daemon (`FEATURE_BUILD_STRATEGY_FILE`), a new line.
        Request::BuildStrategyFile {
            file: "trend/momentum.rs".to_string(),
            text: "//! Momentum.\npub fn build() {}\n".to_string(),
            sdk: None,
            migrate: false,
        },
        // Added 2026-11-16: the summarized Studio runs (`FEATURE_RUN_SUMMARY`), new lines.
        Request::ReadTrades { run: "18f2a3-1".to_string(), point: None, page: 2, page_size: 200 },
        Request::ReadTrades {
            run: "18f2a3-1".to_string(),
            point: Some(3),
            page: 0,
            page_size: 200,
        },
        // Added 2026-11-18: the whole curve on request (`FEATURE_RUN_CURVE`), new lines.
        Request::Summarized(Box::new(Request::RunBacktest("name = 'sma'".to_string()))),
        Request::ReadCurve { run: "18f2a3-1".to_string(), page: 1, page_size: 100_000 },
        Request::ReadCurve { run: "1763424000-18f2a3-0".to_string(), page: 0, page_size: 500_000 },
        // Added 2026-11-19: a study client that reads a result the server could not save
        // (`report_unsaved_result`), a new line.
        Request::RunStudy(Box::new(StudyRunRequestWire {
            study: "cohort".to_string(),
            recipe_toml: "[learner]\nnum_iterations = 400\n".to_string(),
            from: "2026-04-07T05".to_string(),
            to: "1785906000".to_string(),
            report_unsaved_result: true,
            ..StudyRunRequestWire::default()
        })),
        // Added 2026-11-19: the server's studies and saved runs (`FEATURE_STUDY_FILES`,
        // `FEATURE_RUN_FILES`), new lines.
        Request::RunStudy(Box::new(StudyRunRequestWire {
            study: "fixture_bars".to_string(),
            recipe_toml: String::new(),
            from: String::new(),
            to: "1785906000".to_string(),
            report_unsaved_result: true,
            tier: Some(StudyTierWire::Rhai),
            recipe: Some("baseline.toml".to_string()),
        })),
        Request::ListStudies,
        Request::ListRuns {
            page: 1,
            page_size: 200,
            whole: false,
            filter: RunFilter::default(),
            sort: RunSort::Newest,
        },
        Request::ReadRunArtifact {
            run_id: "1763424000-18f2a3-0".to_string(),
            file: "fold_scores.csv".to_string(),
            offset: 65_536,
            length: 0,
        },
        // Added 2026-11-19: the SDK a Studio Build names (`FEATURE_STRATEGY_SDK`), a new line.
        Request::BuildStrategyFile {
            file: "trend/momentum.rs".to_string(),
            text: "//! Momentum.\npub fn build() {}\n".to_string(),
            sdk: Some(4),
            migrate: false,
        },
        // Added 2026-11-19: the versioned strategy SDK's source (`FEATURE_SDK_SOURCE`, decision 0296),
        // new lines.
        Request::ListSdks,
        Request::ReadSdkFile { sdk: "sdk-3".to_string(), path: TACTICS_LIB.to_string() },
        // Added 2026-11-19: a profile's summarized search (`FEATURE_PARAMSCAN_PROFILE_SUMMARY`), new lines.
        Request::Summarized(Box::new(Request::RunParamscanProfile {
            profile_toml: "[paramscan]\nfast = [5, 10]\n".to_string(),
            rank_by: Some("return".to_string()),
            search: None,
        })),
        Request::ReadParamscanRows { run: "18f2a3-1".to_string(), page: 1, page_size: 1000 },
        // Added 2026-11-20: a run asked fresh (`FEATURE_RUN_FROM_SAVED`, decision 0078's amendment of that day), a new line.
        Request::Fresh(Box::new(Request::Summarized(Box::new(Request::RunBacktest(
            "[data]\n".to_string(),
        ))))),
        // Added 2026-11-25: the Rhai authoring reads MCP's strategy tools ask the server (`FEATURE_RHAI_AUTHORING`),
        // new lines.
        Request::CheckRhai {
            script: "let fast = param(\"fast\", 10);\nfn on_bar() {}".to_string(),
            file: None,
        },
        Request::StrategyCatalog,
        // Added 2026-12-10: a profile's summarized walk-forward (`FEATURE_WALKFORWARD_PROFILE_SUMMARY`), a new line.
        Request::Summarized(Box::new(Request::RunWalkforwardProfile {
            profile_toml: "[walkforward]\nn_splits = 4\n".to_string(),
        })),
        // Added 2026-12-10: the server's in-memory migrate (`FEATURE_MIGRATE_STRATEGY_FILE`, decision 0296's
        // amendment of that day), new lines.
        Request::BuildStrategyFile {
            file: "trend/momentum.rs".to_string(),
            text: "//! Momentum.\npub fn build() {}\n".to_string(),
            sdk: None,
            migrate: true,
        },
        Request::MigrateStrategyFile {
            file: "trend/momentum.rs".to_string(),
            text: "//! Momentum.\npub fn build() {}\n".to_string(),
            to: None,
        },
        Request::MigrateStrategyFile {
            file: "trend/momentum.rs".to_string(),
            text: "//! Momentum.\npub fn build() {}\n".to_string(),
            to: Some(7),
        },
        // Added 2026-12-10: the jobs (`FEATURE_JOBS`, decision 0078's amendment of that day), new lines.
        Request::SubmitJob(Box::new(Request::Summarized(Box::new(Request::RunBacktest(
            "[data]\n".to_string(),
        ))))),
        Request::JobStatus { job: "1763424000-1".to_string() },
        Request::JobResult { job: "1763424000-1".to_string() },
        Request::CancelJob { job: "1763424000-1".to_string() },
        // Added 2026-12-10: the saved runs as a reader reads them (`FEATURE_RUN_READS`, the cloud plan's row 4.5), new
        // lines.
        Request::ListRuns {
            page: 0,
            page_size: 1000,
            whole: true,
            filter: RunFilter::default(),
            sort: RunSort::Newest,
        },
        Request::TagRun {
            run_id: "1763424000-1".to_string(),
            add: vec!["ci".to_string()],
            note: Some("fee fix".to_string()),
            mark: Some("baseline/momentum".to_string()),
        },
        Request::TagRun {
            run_id: "1763424000-1".to_string(),
            add: Vec::new(),
            note: None,
            mark: None,
        },
        Request::ListPrunableRuns,
        // Added 2026-12-11: the caller's runs left (`FEATURE_QUOTA`, the cloud plan's row 4.6), a new line.
        Request::Quota,
        // Added 2026-12-11: a run's price before it runs (`FEATURE_RUN_PRICE`, the cloud plan's row 4.7), a new line.
        Request::PriceRun(Box::new(Request::RunWalkforwardProfile {
            profile_toml: "p".to_string(),
        })),
        // Added 2026-12-11: the one file service of a user's home (`FEATURE_HOME_FILES`, the cloud plan's row
        // 11.5), new lines.
        Request::HomeFile(HomeFileRequest::List { folder: "indicators".to_string() }),
        Request::HomeFile(HomeFileRequest::Read { path: "indicators/band.rhai".to_string() }),
        Request::HomeFile(HomeFileRequest::Save {
            path: "strategies/trend/sma.rs".to_string(),
            text: "fn main() {}\n".to_string(),
            confirm_live: true,
        }),
        Request::HomeFile(HomeFileRequest::Save {
            path: "research/notes.md".to_string(),
            text: String::new(),
            confirm_live: false,
        }),
        Request::HomeFile(HomeFileRequest::Delete {
            path: "runs/1763424000-1".to_string(),
            confirm_live: false,
        }),
        // Added 2026-12-16 with backtesthub protocol 12 (the runs list's numbers, decision 0331): a runs page asked
        // with a filter and a sort, a new line; a default one keeps the two lines above.
        Request::ListRuns {
            page: 2,
            page_size: 50,
            whole: false,
            filter: RunFilter {
                strategy_file: Some("trend/sma.rs".to_string()),
                kind: Some(RunKind::Walkforward),
                tag: Some("ci".to_string()),
            },
            sort: RunSort::Drawdown,
        },
        // Added 2026-12-16: a check of the text as the FILE a run reads (the run's header and params checks), a new
        // line; a check without it keeps the bytes above.
        Request::CheckRhai {
            script: "let fast = param(\"fast\", 10);\nfn on_bar() {}".to_string(),
            file: Some("trend/fast.rhai".to_string()),
        },
    ]
}

/// The note a migrate walk that reached SDK `sdk` answers (`vike_backtesthub::strategy_migrate`'s
/// `NoteBacktesthubMigrateReached::Sdk`, which this crate does not link): its id by its word, the SDK its param.
fn reached_sdk(sdk: u32) -> KeptError {
    let id = ErrorId(vike_utility::fnv::fnv1a64(b"backtesthub.migrate.reached.sdk"));
    KeptError::from(ErrorCode::of(id, [vike_errors::ParamValue::Uint(u64::from(sdk))]))
}

/// A text the migrate walk moved from SDK 5 to SDK 7, as the server answers it.
fn migrated() -> WireMigratedStrategyFile {
    WireMigratedStrategyFile {
        text: "//! sdk = 7\n".to_string(),
        reached: reached_sdk(7),
        diff: "@@ line 1 @@\n-//! sdk = 5\n+//! sdk = 7\n".to_string(),
        log: vec!["SDK 5 to 6: 0 edit(s)".to_string(), "SDK 6 to 7: 1 edit(s)".to_string()],
        stopped: None,
    }
}

fn run_result() -> TradingRecordWire {
    TradingRecordWire {
        strategy_file: String::new(),
        strategy_sha256: String::new(),
        trade_size: None,
        equity_curve: vec![1000.0, 1010.25],
        equity_timestamp: vec![1, 2],
        final_equity: 1010.25,
        n_trades: 1,
        per_symbol_pnl: vec![("BTCUSDT".to_string(), 10.25)],
        trades: vec![Trade {
            entry_price: 100.0,
            exit_price: 110.5,
            size: 1.0,
            pnl: 10.5,
            commissions: 0.25,
            entry_timestamp: 1,
            exit_timestamp: 2,
            symbol: "BTCUSDT".to_string(),
            mae: 0.01,
            mfe: 0.02,
            is_long: true,
        }],
        stale_deferrals: 3,
        session_deferrals: 4,
        cost_model: Some(cost_model()),
        data_warnings: Vec::new(),
        funding_paid: 0.0,
        settle_price: None,
        refused_orders: Vec::new(),
    }
}

fn cost_model() -> CostModelStampWire {
    CostModelStampWire {
        source: "derived".to_string(),
        lane: Some("binance-perp".to_string()),
        variant: "PercentMakerTaker".to_string(),
        maker_rate: 0.0002,
        taker_rate: 0.0005,
        reason: Some("why".to_string()),
        maker_fills: 5,
        taker_fills: 6,
        commissions_paid: -1.5,
        rank_metric: Some("sharpe".to_string()),
        not_modelled: vec![note("studio.cost.not_modelled.impact")],
    }
}

/// A step's or a walk's results, built by hand so its bytes are the wire type's alone (no metric
/// function runs): the required scalars, an infinite profit factor (written `null`), and every
/// optional block absent.
fn results(final_equity: f64, total_return: f64, sharpe: f64) -> TradingResults {
    TradingResults {
        name: None,
        final_equity,
        total_return,
        n_trades: 1,
        win_rate: 1.0,
        sharpe,
        max_drawdown: 0.0,
        profit_factor: f64::INFINITY,
        funding_paid: 0.0,
        per_symbol_pnl: Vec::new(),
        zero_trade: None,
        invalid: None,
        extended: None,
        honesty: None,
        realism: None,
        data_warnings: Vec::new(),
        in_dollars: None,
        closed_trades: None,
        strategy_file: String::new(),
        strategy_sha256: String::new(),
        strategy_sdk: None,
        trade_size: None,
        returns_interval_ms: None,
        mounts: None,
        strategy_failures: Default::default(),
        benchmark: None,
        ranked_metric: None,
        source: None,
        period: None,
    }
}

/// The two steps of a searched walk: a fixed one and one that chose `fast = 8`.
fn walkforward_steps() -> Vec<WalkforwardResultsStep> {
    vec![
        WalkforwardResultsStep {
            test_range: (0, 10),
            window_times: None,
            chosen_params: None,
            results: results(1050.5, 0.0505, 1.25),
        },
        WalkforwardResultsStep {
            test_range: (10, 20),
            window_times: None,
            chosen_params: Some(vec![("fast".to_string(), ParamValue::Int(8))]),
            results: results(500.0, -0.5, -2.0),
        },
    ]
}

/// [`walkforward_steps`] with each window's times (2026-11-20): the first window's train half from 0, the second a
/// combinatorial path's, with no train half.
fn timed_walkforward_steps() -> Vec<WalkforwardResultsStep> {
    let mut steps = walkforward_steps();
    steps[0].window_times = Some(WalkforwardWindowTimes {
        train_start: Some(0),
        train_end: Some(540_000),
        test_start: 600_000,
        test_end: 1_140_000,
    });
    steps[1].window_times = Some(WalkforwardWindowTimes {
        train_start: None,
        train_end: None,
        test_start: 1_200_000,
        test_end: 1_740_000,
    });
    steps
}

/// A walk's overall results with every block the walk fills: its data warnings, its funding, its
/// strategy file, and the extended metrics with an infinite `calmar` (written `null`, read back).
fn walkforward_overall() -> TradingResults {
    TradingResults {
        funding_paid: -0.25,
        extended: Some(TradingResultsExtendedMetrics {
            calmar: f64::INFINITY,
            ..TradingResultsExtendedMetrics::default()
        }),
        data_warnings: vec![vike_analytics::record::DataWarning::words_only(
            "BTCUSDT.P: no funding history".to_string(),
        )],
        strategy_file: "trend/momentum.rs".to_string(),
        strategy_sha256: "0123456789abcdef".repeat(4),
        ..results(1050.5, 0.0505, 1.5)
    }
}

/// A searched walk's stitched results, as its whole report carries them.
fn walkforward_results() -> WalkforwardResults {
    WalkforwardResults {
        steps: walkforward_steps(),
        overall: walkforward_overall(),
        equity_curve: vec![1000.0, 1050.5],
        equity_timestamp: Vec::new(),
        profitable_step_share: 0.5,
        account_currency: None,
        engine: Default::default(),
    }
}

fn responses() -> Vec<Response> {
    vec![
        Response::Pong,
        // RE-CAPTURED with backtesthub protocol 10 (V7): the whole reports are typed, no JSON text inside.
        Response::Report(
            ReportKindWire::Backtest(Box::new(BacktestReportWire {
                results: TradingResults { name: Some("a".to_string()), ..results(1010.25, 0.01025, 1.5) },
                forecasts: None,
                trade_ledger: None,
                series: None,
            }))
            .into_report(),
        ),
        Response::RunResult(Box::new(run_result())),
        Response::RunResult(Box::default()),
        Response::RunResult(Box::new(TradingRecordWire {
            funding_paid: -0.5,
            ..TradingRecordWire::default()
        })),
        // Added 2026-11-11: a coin ledger's settle price (A14 (3)), a new line, no edit.
        Response::RunResult(Box::new(TradingRecordWire {
            settle_price: Some(66_000.0),
            ..TradingRecordWire::default()
        })),
        // Added 2026-11-12: the orders a run refused, grouped (owner ruling, part C), a new line,
        // no edit: the two frames above with no refusal keep their bytes.
        // RE-CAPTURED 2026-12-13, the owner's third point of the typed drop reason (decision 0078's amendment of that
        // day): the drop's `reason` is its refusal's id and figures, a type no build can write as the sentence it was.
        // `RunResult` is the daemon's internal whole answer, sent on no client's connection.
        Response::RunResult(Box::new(TradingRecordWire {
            refused_orders: vec![(
                OrderDrop {
                    symbol: "BTCUSDT".into(),
                    reason: spot_refusal(),
                    size: 2.0,
                    weight: 1.0,
                },
                3,
            )],
            ..TradingRecordWire::default()
        })),
        // 2026-12-10: the Studio scan's two `ParamscanResult` lines went with its verb (the research-cloud plan's
        // row 5.4).
        // RE-CAPTURED with backtesthub protocol 9 (package 2 step 4, the walk-forward results
        // through the shared `TradingResults`): the one sanctioned edit of this file's walk-forward
        // lines, where five lines of `windows` and four numbers stood. The walk's data warnings,
        // funding and strategy file now ride its `overall`, so one line holds what three held.
        Response::WalkforwardResult(Box::new(WalkforwardResultsWire {
            steps: walkforward_steps(),
            overall: walkforward_overall(),
            equity_curve: vec![1000.0, 1050.5],
            equity_timestamp: Vec::new(),
            profitable_step_share: 0.5,
            account_currency: None,
        engine: Default::default(),
            cost_model: Some(cost_model()),
        })),
        Response::WalkforwardResult(Box::new(WalkforwardResultsWire {
            steps: vec![],
            overall: results(0.0, 0.0, 0.0),
            equity_curve: vec![],
            equity_timestamp: Vec::new(),
            profitable_step_share: 0.0,
            account_currency: None,
        engine: Default::default(),
            cost_model: None,
        })),
        Response::WalkforwardResult(Box::new(WalkforwardResultsWire {
            steps: vec![],
            overall: results(0.0, 0.0, 0.0),
            equity_curve: vec![],
            equity_timestamp: Vec::new(),
            profitable_step_share: 0.0,
            account_currency: Some("JPY".to_string()),
            engine: Default::default(),
            cost_model: None,
        })),
        // RE-CAPTURED with backtesthub protocol 10 (V7), as the `Report` line above.
        Response::ParamscanReport(
            ReportKindWire::Paramscan(Box::new(ParamscanReport {
                rows: vec![
                    ParamscanRow {
                        overrides: vec![("fast".to_string(), ParamValue::Int(5))],
                        report: Some(results(1050.5, 0.0505, 1.25)),
                        error: None,
                        score: None,
                    },
                    ParamscanRow {
                        overrides: vec![("fast".to_string(), ParamValue::Int(8))],
                        report: None,
                        error: Some("the point failed".to_string()),
                        score: None,
                    },
                ],
                rank_by: RankBy::Metric(RankMetric::TotalReturn),
                summary: None,
                account_currency: None,
        engine: Default::default(),
                strategy_file: "trend/momentum.rs".to_string(),
                strategy_sha256: String::new(),
                strategy_sdk: Some(14),
                overfit: None,
            }))
            .into_report(),
        ),
        Response::WalkforwardReport(
            ReportKindWire::Walkforward(Box::new(walkforward_results())).into_report(),
        ),
        // RE-CAPTURED with backtesthub protocol 10 (V5): the typed body, the owner's unified typed report (its study's
        // metrics the report's tree, a NaN its kind), no JSON text inside.
        Response::StudyReport(Box::new(WireStudyReport {
            run_id: Some("r".to_string()),
            dir: Some("/srv/runs/r".to_string()),
            study: "cohort".to_string(),
            report: ReportWire::study(&[
                ("sharpe".to_string(), f64::NAN),
                ("hit_rate".to_string(), 0.5),
            ]),
            artifacts: vec![WireStudyArtifact { name: "a.csv".to_string(), bytes: 17 }],
            ..WireStudyReport::default()
        })),
        Response::Error("compile: nope".to_string()),
        Response::Strategies(vec!["buy_hold".to_string(), "grid".to_string()]),
        // 2026-12-10: the named run's six reply lines went with the verbs (decision 0064's status).
        // Added 2026-11-13: the strategy-file list and read (`FEATURE_STRATEGY_FILES`), new lines. The list and the
        // save RE-CAPTURED with backtesthub protocol 10 (V4): `build` the typed state, absent for a `.rhai` file.
        Response::StrategyFiles(vec![
            WireStrategyFile {
                file: "trend/momentum.rs".to_string(),
                build: Some(StrategyFileBuildWire::Built { sha256: "0123456789abcdef".repeat(4) }),
                broken: String::new(),
                edited: true,
            },
            WireStrategyFile {
                file: "other/note.rhai".to_string(),
                build: None,
                broken: "no header: the file has no ```toml block".to_string(),
                edited: false,
            },
        ]),
        Response::StrategyFileText {
            file: "trend/momentum.rs".to_string(),
            text: "//! Momentum.\npub fn build() {}\n".to_string(),
        },
        Response::StrategyFileSaved {
            sha256: "0123456789abcdef".repeat(4),
            file: WireStrategyFile {
                file: "trend/momentum.rs".to_string(),
                build: Some(StrategyFileBuildWire::NotBuilt),
                broken: String::new(),
                edited: false,
            },
        },
        // Added 2026-11-16: the Studio's Build through this daemon (`FEATURE_BUILD_STRATEGY_FILE`), a new line.
        Response::StrategyFileBuilt { sha256: "0123456789abcdef".repeat(4), migrated: None },
        // Added 2026-11-16: the summarized Studio runs (`FEATURE_RUN_SUMMARY`), new lines. The first
        // and the scan's `best` RE-CAPTURED with backtesthub protocol 9 for the summary's
        // `source_label` (the one label of the results). Every `RunSummary` line RE-CAPTURED with protocol 10
        // (`run_summary`): no `rows`, its label, warnings and stamp notes ids, its refused rows one list. The first
        // RE-CAPTURED again (V6) as a new run answers: its data warning its note's id, not carried words.
        Response::RunSummary(Box::new(RunSummaryWire {
            data_warnings: vec![funding_warning()],
            ..run_summary()
        })),
        Response::RunSummary(Box::default()),
        // 2026-12-10: the Studio scan's `ParamscanSummary` lines went with its verb (row 5.4).
        // RE-CAPTURED with backtesthub protocol 9, as the `WalkforwardResult` lines above.
        Response::WalkforwardSummary(Box::new(WalkforwardSummaryWire {
            steps: walkforward_steps()[..1].to_vec(),
            overall: walkforward_overall(),
            equity_curve: vec![(0, 1000.0), (9, 1050.5)],
            equity_curve_timestamp: Vec::new(),
            equity_curve_len: 10,
            profitable_step_share: 0.5,
            cost_model: None,
            answered_from_saved_run: String::new(),
            engine: Default::default(),
        })),
        Response::TradesPage(TradesPageWire {
            total: 401,
            page: 2,
            page_size: 200,
            trades: run_result().trades,
        }),
        // Added 2026-11-16: the combinatorial walk's paths and the permutation test (book C1), new lines.
        // RE-CAPTURED with backtesthub protocol 10 (V7), as the `Report` line above.
        Response::CombinatorialWalkforwardReport(
            ReportKindWire::CombinatorialWalkforward(Box::new(CombinatorialWalkforwardReport {
                groups: 4,
                test_groups: 2,
                embargo_bars: 0,
                splits: 6,
                equity_curve_stride: 1,
                equity_curve_len: 2,
                paths: vec![walkforward_results()],
            }))
            .into_report(),
        ),
        Response::PermutationReport(
            ReportKindWire::Permutation(Box::new(PermutationTestReport {
                trained: true,
                seed: 42,
                real_score: 1.5,
                real_params: Some(vec![("fast".to_string(), ParamValue::Int(8))]),
                permuted_scores: vec![0.5, 1.75],
                at_or_above: 1,
                p_value: 0.6666666666666666,
                data_warnings: Vec::new(),
                strategy_file: "trend/momentum.rs".to_string(),
                strategy_sha256: String::new(),
            }))
            .into_report(),
        ),
        // Added 2026-11-18: the whole curve on request (`FEATURE_RUN_CURVE`), new lines.
        Response::CurvePage(CurvePageWire {
            total: 3,
            page: 1,
            page_size: 2,
            equity: vec![1010.25],
            timestamp: vec![120_000],
        }),
        Response::CurvePage(CurvePageWire {
            total: 2,
            page: 0,
            page_size: 100_000,
            equity: vec![1000.0, 1010.25],
            timestamp: Vec::new(),
        }),
        Response::RunSummary(Box::new(RunSummaryWire {
            saved_run: "1763424000-18f2a3-0".to_string(),
            ..run_summary()
        })),
        // Added 2026-11-19: the server's studies and saved runs (`FEATURE_STUDY_FILES`,
        // `FEATURE_RUN_FILES`), new lines. The runs page, the artifact page and the SDK list RE-CAPTURED with
        // backtesthub protocol 10 (V4): `started_ms`, the bytes under `data` (base64 only in JSON), no SDK `name`.
        Response::Studies(WireStudyListing {
            root: "/srv/vike/user_data/research/studies".to_string(),
            studies: vec![
                WireListedStudy {
                    name: "fixture_bars".to_string(),
                    tier: StudyTierWire::Rhai,
                    recipes: vec!["baseline.toml".to_string()],
                },
                WireListedStudy {
                    name: "cohort".to_string(),
                    tier: StudyTierWire::Rust,
                    recipes: Vec::new(),
                },
            ],
            diagnostics: vec!["rhai/stray.rhai: a study is a FOLDER".to_string()],
        }),
        // RE-CAPTURED with backtesthub protocol 12 (decision 0331): the row's kind its number, its state, its figures.
        Response::Runs(WireRunList {
            root: "/srv/vike/user_data/runs".to_string(),
            total: 3,
            page: 0,
            page_size: 200,
            runs: vec![listed_run("1763424000-18f2a3-0", RunKind::Study)],
            diagnostics: vec!["1763424001-1: unfinished".to_string()],
            diagnostic_total: 1,
            marks: Vec::new(),
        }),
        Response::RunArtifact(WireRunArtifact {
            run_id: "1763424000-18f2a3-0".to_string(),
            file: "fold_scores.csv".to_string(),
            offset: 0,
            total: 11,
            data: b"fold,score\n".to_vec(),
        }),
        // Added 2026-11-19: the versioned strategy SDK's source (`FEATURE_SDK_SOURCE`, decision 0296),
        // new lines.
        Response::Sdks(WireSdkListing {
            root: "/srv/vike/vendor/vike-strategy-source".to_string(),
            sdks: vec![
                WireSdk {
                    number: Some(3),
                    commit: "a3ca741107".to_string(),
                    abi_version: Some(14),
                    usable: true,
                    why_unusable: String::new(),
                },
                WireSdk {
                    number: Some(1),
                    commit: String::new(),
                    abi_version: None,
                    usable: false,
                    why_unusable: "its marker cannot be read".to_string(),
                },
            ],
        }),
        Response::SdkFile(WireSdkFile {
            sdk: "sdk-3".to_string(),
            path: TACTICS_LIB.to_string(),
            folder: false,
            text: "//! Tactics.\n".to_string(),
            entries: Vec::new(),
        }),
        Response::SdkFile(WireSdkFile {
            sdk: "sdk-dev".to_string(),
            path: "crates".to_string(),
            folder: true,
            text: String::new(),
            entries: vec![
                WireSdkEntry { name: "vike-tactics".to_string(), folder: true },
                WireSdkEntry { name: "README.md".to_string(), folder: false },
            ],
        }),
        // Added 2026-11-19: a profile's summarized search (`FEATURE_PARAMSCAN_PROFILE_SUMMARY`), new lines: a point
        // that ran (its metric table, three numbers recorded) and one that failed, then a page. The summary
        // RE-CAPTURED with backtesthub protocol 10: its data warning a note (carried, as a report keeps its words).
        // Both lines RE-CAPTURED again (V2): the rows' override names once (`axes`), each row its values by position.
        // The summary RE-CAPTURED again (V6) as a new search answers: its data warning its note's id.
        Response::ParamscanProfileSummary(Box::new(ParamscanProfileSummaryWire {
            run: "18f2a3-1".to_string(),
            saved_run: "1763424000-18f2a3-0".to_string(),
            total: 2,
            page_size: 1000,
            axes: vec!["fast".to_string()],
            rows: vec![ran_row(), failed_row()],
            rank_by: "total_return".to_string(),
            summary: None,
            account_currency: None,
        engine: Default::default(),
            strategy_file: "trend/momentum.rs".to_string(),
            strategy_sha256: String::new(),
            strategy_sdk: None,
            data_warnings: vec![funding_warning()],
            strategy_failures: Default::default(),
            answered_from_saved_run: String::new(),
            overfit: None,
        })),
        Response::ParamscanRows(ParamscanRowsPageWire {
            total: 2,
            page: 0,
            page_size: 2,
            axes: vec!["fast".to_string()],
            rows: vec![ran_row(), ran_row()],
        }),
        // A search of a file built against SDK 1: the summary states the SDK the whole report states.
        Response::ParamscanProfileSummary(Box::new(ParamscanProfileSummaryWire {
            run: "18f2a3-2".to_string(),
            saved_run: String::new(),
            total: 0,
            page_size: 1000,
            axes: Vec::new(),
            rows: Vec::new(),
            rank_by: "sharpe".to_string(),
            summary: None,
            account_currency: None,
        engine: Default::default(),
            strategy_file: "trend/momentum.rs".to_string(),
            strategy_sha256: String::new(),
            strategy_sdk: Some(1),
            data_warnings: Vec::new(),
            strategy_failures: Default::default(),
            answered_from_saved_run: String::new(),
            overfit: None,
        })),
        // Added 2026-11-20: a summary answered from the run the backtesthub saved (`FEATURE_RUN_FROM_SAVED`), a new
        // line.
        Response::RunSummary(Box::new(RunSummaryWire {
            saved_run: "1763424000-18f2a3-0".to_string(),
            answered_from_saved_run: "1763424000-18f2a3-0".to_string(),
            ..run_summary()
        })),
        // Added 2026-11-20: the summaries' curve times, a scan point's drawdown and a walk's window times (reply
        // fields, decision 0112 verdict 3: no word), new lines.
        Response::RunSummary(Box::new(RunSummaryWire {
            curve_timestamp: vec![60_000, 120_000],
            ..run_summary()
        })),
        Response::WalkforwardSummary(Box::new(WalkforwardSummaryWire {
            steps: timed_walkforward_steps()[..1].to_vec(),
            overall: walkforward_overall(),
            equity_curve: vec![(0, 1000.0), (9, 1050.5)],
            equity_curve_timestamp: vec![600_000, 1_140_000],
            equity_curve_len: 10,
            profitable_step_share: 0.5,
            cost_model: None,
            answered_from_saved_run: String::new(),
            engine: Default::default(),
        })),
        Response::WalkforwardResult(Box::new(WalkforwardResultsWire {
            steps: timed_walkforward_steps(),
            overall: walkforward_overall(),
            equity_curve: vec![1000.0, 1050.5],
            // In memory only: the whole answer carries no stitched times.
            equity_timestamp: Vec::new(),
            profitable_step_share: 0.5,
            account_currency: None,
        engine: Default::default(),
            cost_model: Some(cost_model()),
        })),
        // Added 2026-11-25: the Rhai authoring reads (`FEATURE_RHAI_AUTHORING`), new lines. The rows' keys are
        // written in the order a JSON map sorts them.
        Response::RhaiChecked {
            params: vec![("fast".to_string(), 10.0), ("slow".to_string(), 20.5)],
            error: None,
            diagnostics: Vec::new(),
        },
        Response::RhaiChecked {
            params: Vec::new(),
            error: Some("Syntax error: Expecting ')' (line 1, position 12)".to_string()),
            diagnostics: Vec::new(),
        },
        Response::StrategyCatalog(WireStrategyCatalog {
            templates: vec![("SMA cross".to_string(), "fn on_bar(strategy) {}\n".to_string())],
            indicators: vec![serde_json::json!({
                "accessors": [],
                "bare_call": true,
                "category": "Overlap",
                "name": "sma",
                "outputs": ["sma"],
                "params": [{ "default": 20.0, "max": 500.0, "min": 1.0, "name": "period" }],
                "pretty": "Simple Moving Average",
            })],
            held_back: vec![("zigzag".to_string(), "it repaints".to_string())],
            user_indicators: vec![serde_json::json!({
                "accessors": [],
                "bare_call": true,
                "name": "my_band",
                "params": [{ "default": 20.0, "name": "period" }],
                "source": "user_data/indicators",
            })],
            reference: Vec::new(),
            // a reply field (decision 0112, verdict 3): `0`, a server older than it, writes no key
            proto_version: 0,
        }),
        Response::StrategyCatalog(WireStrategyCatalog::default()),
        // Added 2026-12-10: a summarized search's overfitting statistics, the whole report's `overfit` block (a reply
        // field, decision 0112 verdict 3: no word), a new line. One trial short of a PBO reads `null`, never `0.0`.
        Response::ParamscanProfileSummary(Box::new(ParamscanProfileSummaryWire {
            run: "18f2a3-3".to_string(),
            saved_run: String::new(),
            total: 0,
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
            overfit: Some(OverfitStats {
                buckets: 512,
                requested_buckets: 512,
                trials: 4,
                excluded: 0,
                splits: 16,
                pbo: None,
                effective_n: Some(2.5),
                deflated_sharpe: Some(0.75),
                observed_sharpe: Some(0.125),
                observations: 512,
                verdict: "medium".to_string(),
            }),
        })),
        // Added 2026-12-10: the server's in-memory migrate (`FEATURE_MIGRATE_STRATEGY_FILE`), new lines. All three
        // RE-CAPTURED with backtesthub protocol 10 (V4): `reached` a note, the SDK its param.
        Response::StrategyFileBuilt {
            sha256: "0123456789abcdef".repeat(4),
            migrated: Some(Box::new(migrated())),
        },
        Response::StrategyFileMigrated(migrated()),
        Response::StrategyFileMigrated(WireMigratedStrategyFile {
            text: "//! sdk = 6\n".to_string(),
            reached: reached_sdk(6),
            diff: String::new(),
            log: Vec::new(),
            stopped: Some("the step to SDK 7 does not build".to_string()),
        }),
        // Added 2026-12-10: the hubs' refusal frame (`FEATURE_REFUSAL_FRAME`) and the jobs (`FEATURE_JOBS`, decision
        // 0078's amendment of that day), new lines.
        Response::Refused(HubRefusal::new(
            "backtest.job.full",
            "this backtesthub already runs 64 jobs: nothing was started. Submit it again once one has ended",
        )),
        Response::Job(JobWire {
            job: "1763424000-1".to_string(),
            verb: "Summarized".to_string(),
            state: JobStateWire::Running,
            submitted_ms: 1_763_424_000_000,
            elapsed_ms: 1200,
            attached: false,
            queue_position: None,
            cpu_ms: None,
            peak_rss_bytes: None,
            units: None,
            units_estimate: None,
            unit_cap: None,
            phases: None,
        }),
        Response::Progress(HubProgress {
            state: ProgressState::Running,
            elapsed_ms: 1200,
            next_in_ms: 5000,
        }),
        // Added 2026-12-10: the saved runs as a reader reads them (`FEATURE_RUN_READS`, the cloud plan's row 4.5), new
        // lines. A `serde_json::Value` encodes its keys sorted (no `preserve_order`), so these are written sorted. The
        // page, the first mark written and the prunable list RE-CAPTURED with backtesthub protocol 10 (V4): the times
        // epoch ms (`started_ms`, `marked_ms`, `finished_ms`), the documents a bitset.
        // RE-CAPTURED with backtesthub protocol 12 (decision 0331), as the page above.
        Response::Runs(WireRunList {
            root: "/srv/vike/user_data/runs".to_string(),
            total: 1,
            page: 0,
            page_size: 1000,
            runs: vec![WireListedRun {
                manifest: Some(serde_json::json!({ "kind": "backtest", "run_id": "1763424000-1" })),
                // `manifest.json` and `report.json`: bits 0 and 1 of `vike_runs::RUN_DOCUMENTS`.
                documents: 0b11,
                ..listed_run("1763424000-1", RunKind::Backtest)
            }],
            diagnostics: Vec::new(),
            diagnostic_total: 0,
            marks: vec![WireRunMark {
                name: "baseline/momentum".to_string(),
                document: serde_json::json!({ "name": "baseline/momentum", "run_id": "1763424000-1" }),
            }],
        }),
        Response::RunTagged(WireRunTagged {
            tags: vec!["ci".to_string()],
            previous: Some("1763423000-1".to_string()),
            marked_ms: Some(1_763_424_000_000),
        }),
        Response::RunTagged(WireRunTagged::default()),
        Response::PrunableRuns(WirePrunableRuns {
            keep_per_strategy: Some(3),
            runs: vec![WirePrunableRun {
                run_id: "1763420000-1".to_string(),
                strategy_file: "trend/sma.rs".to_string(),
                finished_ms: Some(1_763_337_600_000),
            }],
        }),
        Response::PrunableRuns(WirePrunableRuns::default()),
        // Added 2026-12-10: the queue's place and what a run cost (the cloud plan's row 4.3), new lines; a job
        // without them keeps the bytes above.
        Response::Job(JobWire {
            job: "1763424000-2".to_string(),
            verb: "RunBacktest".to_string(),
            state: JobStateWire::Queued,
            submitted_ms: 1_763_424_000_000,
            elapsed_ms: 0,
            attached: false,
            queue_position: Some(2),
            cpu_ms: None,
            peak_rss_bytes: None,
            units: None,
            units_estimate: None,
            unit_cap: None,
            phases: None,
        }),
        Response::Job(JobWire {
            job: "1763424000-1".to_string(),
            verb: "Summarized".to_string(),
            state: JobStateWire::Done,
            submitted_ms: 1_763_424_000_000,
            elapsed_ms: 4200,
            attached: false,
            queue_position: None,
            cpu_ms: Some(3950),
            peak_rss_bytes: Some(268_435_456),
            units: None,
            units_estimate: None,
            unit_cap: None,
            phases: None,
        }),
        // Added 2026-12-11: who the connection is and its tariff's units left (`FEATURE_QUOTA`, the cloud plan's row
        // 4.6), new lines; the tariff's RE-CAPTURED with backtesthub protocol 11 (CPU units, decision 0330).
        Response::Quota(QuotaWire { user: "local".to_string(), tariff: None }),
        Response::Quota(QuotaWire {
            user: "alice".to_string(),
            tariff: Some(TariffLeftWire {
                name: "basic".to_string(),
                units_left: 3,
                units_per_credit: 50,
                next_credit_ms: 1_763_510_400_000,
                period: QuotaPeriodWire::Day,
                at_once: 1,
                cap: 60,
                units_in_use: 2,
            }),
        }),
        // Added 2026-12-11: a run's price (the cloud plan's row 4.7), a new line; RE-CAPTURED with backtesthub
        // protocol 11 as its estimate in CPU units.
        Response::RunPrice(RunPrice {
            units: 4,
            basis: PriceBasis::History { runs: 3 },
            passes: 1_051_200,
            build_units: 0,
            per_instrument: vec![RunPriceInstrument {
                venue: vike_model::SeriesOrigin::from_word("binance").expect("a provider's word"),
                symbol: "BTCUSDT".to_string(),
                events: 1_051_200,
                passes: 1_051_200,
            }],
        }),
        // Added 2026-12-11: the one file service of a user's home (the cloud plan's row 11.5), new lines.
        Response::HomeFile(HomeFileAnswer::Listed {
            folder: "indicators".to_string(),
            entries: vec![
                WireHomeEntry { name: "band.rhai".to_string(), bytes: Some(812) },
                WireHomeEntry { name: "old".to_string(), bytes: None },
            ],
            truncated: true,
        }),
        Response::HomeFile(HomeFileAnswer::Listed {
            folder: "research".to_string(),
            entries: Vec::new(),
            truncated: false,
        }),
        Response::HomeFile(HomeFileAnswer::Text {
            path: "indicators/band.rhai".to_string(),
            text: "fn band() {}\n".to_string(),
        }),
        Response::HomeFile(HomeFileAnswer::Saved {
            path: "research/notes.md".to_string(),
            sha256: "0123456789abcdef".repeat(4),
        }),
        Response::HomeFile(HomeFileAnswer::Deleted { path: "runs/1763424000-1".to_string() }),
        // Added 2026-12-11: a check's rows (u29, the cloud plan's row 11.4), new lines; a check or a refusal without
        // them keeps the bytes above.
        Response::RhaiChecked {
            params: Vec::new(),
            error: Some("Syntax error: Expecting ')' (line 1, position 12)".to_string()),
            diagnostics: vec![SourceDiagnostic {
                file: None,
                line: Some(1),
                column: Some(12),
                severity: DiagnosticSeverity::Error,
                message: "Expecting ')'".to_string(),
                code: None,
            }],
        },
        Response::Refused(
            HubRefusal::new(
                "strategy.build.compile_failed",
                "compile failed:\nerror[E0425]: cannot find value `x` in this scope\n  --> trend/a.rs:3:5\n",
            )
            .with_diagnostics(vec![SourceDiagnostic {
                file: Some("trend/a.rs".to_string()),
                line: Some(3),
                column: Some(5),
                severity: DiagnosticSeverity::Warning,
                message: "cannot find value `x` in this scope".to_string(),
                code: Some("E0425".to_string()),
            }]),
        ),
        // Added 2026-12-13: a refused order's typed refusal (decision 0078's amendment of that day), new lines: a
        // summary's row and a report's honesty block. The summary's line RE-CAPTURED with backtesthub protocol 10 as
        // an older SAVED run answers: its refused row's sentence carried with its numbers, and an INVALID run's note.
        Response::RunSummary(Box::new(RunSummaryWire {
            invalid: Some(KeptError::from(
                NoteAnalyticsInvalid::OnDay { day: "1970-01-01".to_string() }
                    .checked_error()
                    .expect("the note renders back"),
            )),
            refused: vec![RefusedRowWire {
                count: 3,
                detail: DenialDetail {
                    first_ms: None,
                    last_ms: None,
                    examples: vec![DenialExample {
                        symbol: "BTCUSDT".to_string(),
                        size: Some(2.0),
                        numbers: vec!["1".to_string(), "2".to_string()],
                        says: Some(RefusalBacktesthubLegacy::carry("it has 1, this sells 2")),
                        at_ms: None,
                    }],
                },
            }],
            ..run_summary()
        })),
        Response::WalkforwardResult(Box::new(WalkforwardResultsWire {
            steps: vec![],
            overall: TradingResults {
                honesty: Some(TradingResultsHonesty {
                    denials: vec![(spot_refusal().id().0.to_string(), 3)],
                    denial_details: vec![spot_detail()],
                    ..TradingResultsHonesty::default()
                }),
                ..walkforward_overall()
            },
            equity_curve: vec![1000.0, 1050.5],
            equity_timestamp: Vec::new(),
            profitable_step_share: 0.5,
            account_currency: None,
        engine: Default::default(),
            cost_model: None,
        })),
        // Added with backtesthub protocol 10 (V7), a new line: a profile's data plan (`data.explain`), answered as a
        // `Report`, typed since V9 (its line re-captured then), and a whole report answered from a saved run (its id
        // the document's last key).
        Response::Report(
            ReportKindWire::DataPlan(Box::new(
                vike_backtesthub_client::test_support::explained_data_plan(),
            ))
            .into_report(),
        ),
        Response::PermutationReport(Box::new(ReportWire {
            answered_from_saved_run: "1763424000-a-0".to_string(),
            ..*ReportKindWire::Permutation(Box::new(PermutationTestReport {
                trained: false,
                seed: 7,
                real_score: 0.25,
                real_params: None,
                permuted_scores: vec![0.5],
                at_or_above: 1,
                p_value: 1.0,
                data_warnings: Vec::new(),
                strategy_file: String::new(),
                strategy_sha256: String::new(),
            }))
            .into_report()
        })),
        // Added 2026-12-15: the CPU units a job has spent (the research-cloud units spec's PR-1, measured, nothing
        // charged), a new line; a job without them keeps the bytes above.
        Response::Job(JobWire {
            job: "1763424000-3".to_string(),
            verb: "RunBacktest".to_string(),
            state: JobStateWire::Done,
            submitted_ms: 1_763_424_000_000,
            elapsed_ms: 4200,
            attached: false,
            queue_position: None,
            cpu_ms: Some(3950),
            peak_rss_bytes: Some(268_435_456),
            units: Some(4),
            units_estimate: None,
            unit_cap: None,
            phases: None,
        }),
        // Added 2026-12-15 with backtesthub protocol 11 (CPU units, decision 0330): a metered job's estimate and cap,
        // a new line; a run's estimate with no history, a new line.
        Response::Job(JobWire {
            job: "1763424000-4".to_string(),
            verb: "RunBacktest".to_string(),
            state: JobStateWire::Done,
            submitted_ms: 1_763_424_000_000,
            elapsed_ms: 4200,
            attached: false,
            queue_position: None,
            cpu_ms: Some(3950),
            peak_rss_bytes: Some(268_435_456),
            units: Some(4),
            units_estimate: Some(5),
            unit_cap: Some(600),
            phases: None,
        }),
        Response::RunPrice(RunPrice {
            units: 5,
            basis: PriceBasis::Reference { case: ReferenceCase::RustBars },
            passes: 1_051_200,
            build_units: 3,
            per_instrument: Vec::new(),
        }),
        // Added 2026-12-16 with backtesthub protocol 12 (the runs list's numbers, decision 0331): a walk-forward's row
        // with every field the list shows, a new line; an unfinished run's (no producer, no number), a new line.
        Response::Runs(WireRunList {
            root: "/srv/vike/users/alice/runs/runs.db".to_string(),
            total: 2,
            page: 0,
            page_size: 200,
            runs: vec![
                WireListedRun {
                    duration_ms: Some(4200),
                    strategy_file: Some("trend/sma.rs".to_string()),
                    series: vec![RunDataSeries {
                        venue: "binance".to_string(),
                        symbol: "BTCUSDT.P".to_string(),
                    }],
                    interval_ms: Some(3_600_000),
                    from_ms: Some(1_764_547_200_000),
                    to_ms: Some(1_796_083_200_000),
                    units: Some(4),
                    figures: RunFigures {
                        total_return: Some(0.125),
                        max_drawdown: Some(0.25),
                        win_rate: Some(0.5),
                        sharpe: Some(1.5),
                        profitable_step_share: Some(0.75),
                        p_value: None,
                        n_trades: Some(12),
                        curve: vec![10_000.0, 10_500.0, 11_250.0],
                    },
                    tags: vec!["ci".to_string()],
                    baseline: true,
                    has_source: true,
                    ..listed_run("1763424000-2", RunKind::Walkforward)
                },
                WireListedRun {
                    produced_by: None,
                    state: RunStateWire::Running,
                    has_report: false,
                    figures: RunFigures::default(),
                    ..listed_run("1763424001-3", RunKind::Other)
                },
            ],
            diagnostics: Vec::new(),
            diagnostic_total: 0,
            marks: Vec::new(),
        }),
        // Added 2026-12-16: the catalog's language reference (a reply field, decision 0112 verdict 3: no word), a new
        // line; a catalog without it keeps the bytes above. A row with no Rust spelling carries no `rust` key.
        Response::StrategyCatalog(WireStrategyCatalog {
            reference: vec![
                WireReferenceRow {
                    name: "on_bar".to_string(),
                    kind: "hook".to_string(),
                    rhai: Some(WireSpelling {
                        call: "fn on_bar(strategy)".to_string(),
                        returns: "nothing".to_string(),
                        note: "once per bar: \"Long\" is a name, never text.".to_string(),
                    }),
                    rust: None,
                },
                WireReferenceRow {
                    name: "entry".to_string(),
                    kind: "strategy-verb".to_string(),
                    rhai: Some(WireSpelling {
                        call: "strategy.entry(name)".to_string(),
                        returns: "Entry".to_string(),
                        note: "an entry under name, on its side.".to_string(),
                    }),
                    rust: Some(WireSpelling {
                        call: "strategy.entry(Long)".to_string(),
                        returns: "&mut TacticsEntry".to_string(),
                        note: "an entry under name, on its side.".to_string(),
                    }),
                },
            ],
            ..WireStrategyCatalog::default()
        }),
        // Added 2026-12-21: how long a single backtest's phases took (a reply field, decision 0112 verdict 3: no word),
        // a new line; a job without them keeps the bytes above.
        Response::Job(JobWire {
            job: "1763424000-5".to_string(),
            verb: "RunBacktest".to_string(),
            state: JobStateWire::Done,
            submitted_ms: 1_763_424_000_000,
            elapsed_ms: 930,
            attached: false,
            queue_position: None,
            cpu_ms: Some(910),
            peak_rss_bytes: Some(268_435_456),
            units: Some(1),
            units_estimate: None,
            unit_cap: None,
            phases: Some(RunPhasesWire { load_ms: 140, engine_ms: 610, report_ms: 25 }),
        }),
        // Added 2026-12-28: the LABEL of a search and of a walk of the vectorized kernel (`engine`, a reply field,
        // decision 0112 verdict 3: no word), new lines: each is an answer above with the label, its word here and its
        // number in a msgpack body. An event answer carries no key and keeps the bytes above.
        Response::WalkforwardResult(Box::new(WalkforwardResultsWire {
            steps: vec![],
            overall: results(0.0, 0.0, 0.0),
            equity_curve: vec![],
            equity_timestamp: Vec::new(),
            profitable_step_share: 0.0,
            account_currency: None,
            engine: RunEngine::Vector,
            cost_model: None,
        })),
        Response::WalkforwardSummary(Box::new(WalkforwardSummaryWire {
            steps: walkforward_steps()[..1].to_vec(),
            overall: walkforward_overall(),
            equity_curve: vec![(0, 1000.0), (9, 1050.5)],
            equity_curve_timestamp: Vec::new(),
            equity_curve_len: 10,
            profitable_step_share: 0.5,
            cost_model: None,
            answered_from_saved_run: String::new(),
            engine: RunEngine::Vector,
        })),
        Response::ParamscanProfileSummary(Box::new(ParamscanProfileSummaryWire {
            run: "18f2a3-2".to_string(),
            saved_run: String::new(),
            total: 0,
            page_size: 1000,
            axes: Vec::new(),
            rows: Vec::new(),
            rank_by: "sharpe".to_string(),
            summary: None,
            account_currency: None,
            engine: RunEngine::Vector,
            strategy_file: "trend/momentum.rs".to_string(),
            strategy_sha256: String::new(),
            strategy_sdk: Some(1),
            data_warnings: Vec::new(),
            strategy_failures: Default::default(),
            answered_from_saved_run: String::new(),
            overfit: None,
        })),
        Response::ParamscanReport(
            ReportKindWire::Paramscan(Box::new(ParamscanReport {
                rows: vec![ParamscanRow {
                    overrides: vec![("fast".to_string(), ParamValue::Int(8))],
                    report: None,
                    error: Some("the point failed".to_string()),
                    score: None,
                }],
                rank_by: RankBy::Metric(RankMetric::TotalReturn),
                summary: None,
                account_currency: None,
                engine: RunEngine::Vector,
                strategy_file: "trend/momentum.rs".to_string(),
                strategy_sha256: String::new(),
                strategy_sdk: Some(14),
                overfit: None,
            }))
            .into_report(),
        ),
    ]
}

/// A finished run of `kind` as the runs list shows it with nothing but its producer, its start and its report.
fn listed_run(run_id: &str, kind: RunKind) -> WireListedRun {
    WireListedRun {
        run_id: run_id.to_string(),
        kind,
        produced_by: Some("vike-backend backtesthub".to_string()),
        state: RunStateWire::Finished,
        started_ms: Some(1_763_424_000_000),
        duration_ms: None,
        strategy_file: None,
        series: Vec::new(),
        interval_ms: None,
        from_ms: None,
        to_ms: None,
        units: None,
        figures: RunFigures::default(),
        tags: Vec::new(),
        baseline: false,
        has_report: true,
        has_source: false,
        manifest: None,
        documents: 0,
    }
}

/// The spot sell rule's refusal with 1 held and 2 sold (`execution.risk.cash_oversell`), as a drop carries it.
fn spot_refusal() -> KeptError {
    let id = ErrorId(vike_utility::fnv::fnv1a64(b"execution.risk.cash_oversell"));
    let figures = [vike_errors::ParamValue::Float(1.0), vike_errors::ParamValue::Float(2.0)];
    KeptError::from(ErrorCode::of(id, figures))
}

/// The detail of [`spot_refusal`]'s row: its first and last time and one example saying it.
fn spot_detail() -> DenialDetail {
    DenialDetail {
        first_ms: Some(60_000),
        last_ms: Some(120_000),
        examples: vec![DenialExample {
            symbol: "BTCUSDT".to_string(),
            size: Some(2.0),
            numbers: Vec::new(),
            says: Some(spot_refusal()),
            at_ms: Some(60_000),
        }],
    }
}

/// A summarized search's point that ran: its metric table with three numbers recorded and the rest not.
fn ran_row() -> ParamscanRowSummaryWire {
    let mut metrics = TradingResultsTableMetricValues::unrecorded();
    for (id, value) in
        [(MetricId::FinalEquity, 1010.25), (MetricId::NTrades, 3.0), (MetricId::Sharpe, 1.25)]
    {
        metrics.set(id, Some(value));
    }
    ParamscanRowSummaryWire {
        values: vec![ParamValue::Int(5)],
        report: Some(TradingResultsTable {
            schema: TRADING_RESULTS_TABLE_SCHEMA,
            name: None,
            invalid: None,
            metrics,
        }),
        error: None,
        score: None,
        trade_size: None,
    }
}

/// A summarized search's point that failed, ranked by an objective.
fn failed_row() -> ParamscanRowSummaryWire {
    ParamscanRowSummaryWire {
        values: vec![ParamValue::Int(10)],
        report: None,
        error: Some("strategy: no bars".to_string()),
        score: Some(-0.5),
        trade_size: None,
    }
}

/// A note this plane carries with no figure, by its id's word (a cost stamp's `not_modelled`).
fn note(word: &str) -> KeptError {
    KeptError::from(ErrorCode::of(ErrorId(vike_utility::fnv::fnv1a64(word.as_bytes())), []))
}

/// A new run's data warning as protocol 10 sends it: its note's id and params (`vike_backtest`'s
/// `backtest.data.no_funding_attached`, a crate this one cannot link), never its words.
fn funding_warning() -> KeptError {
    let id = ErrorId(vike_utility::fnv::fnv1a64(b"backtest.data.no_funding_attached"));
    KeptError::from(ErrorCode::of(id, [vike_errors::ParamValue::text("BTCUSDT")]))
}

/// A summary as protocol 10 sends it: its label a note, its data warning carried (an older saved run's words; the
/// first `RunSummary` line carries a new run's id), its refused row typed, its stamp's notes ids. No results table and no times, so the line stays short; the
/// results' own bytes are the walk-forward lines'.
fn run_summary() -> RunSummaryWire {
    let label = NoteAnalyticsLabel::BacktestSpan {
        file: "trend/momentum.rs".to_string(),
        from: "1970-01-01 00:00".to_string(),
        to: "1970-01-01 00:00".to_string(),
    };
    RunSummaryWire {
        run: "18f2a3-1".to_string(),
        saved_run: String::new(),
        point: None,
        invalid: None,
        sharpe: Some(1.25),
        total_return: Some(0.010_25),
        final_equity: 1010.25,
        n_trades: 1,
        probabilistic_sharpe: None,
        curve: vec![(0, 1000.0), (1, 1010.25)],
        curve_timestamp: Vec::new(),
        curve_len: 2,
        returns_histogram: ReturnsHistogramWire { low: 0.010_25, width: 1e-9, counts: vec![1, 0] },
        refused: vec![RefusedRowWire { count: 3, detail: spot_detail() }],
        data_warnings: vec![RefusalBacktesthubLegacy::carry("BTCUSDT: a gap")],
        cost_model: Some(cost_model()),
        strategy_file: "trend/momentum.rs".to_string(),
        strategy_sha256: "0123456789abcdef".repeat(4),
        source_label: Some(KeptError::from(label.checked_error().expect("the label renders back"))),
        results: None,
        answered_from_saved_run: String::new(),
    }
}

/// `rel`'s lines, split after the handshake's `frames` first ones: (the handshake's, the verbs').
fn split_golden(rel: &str, frames: usize) -> (Vec<String>, Vec<String>) {
    let mut handshake = golden_lines(rel);
    let verbs = handshake.split_off(frames);
    (handshake, verbs)
}

#[test]
fn every_backtest_plane_request_keeps_its_bytes() {
    let (handshake, verbs) = split_golden(REQUEST_LINES, handshake_requests().len());
    assert_frozen(&handshake_requests(), &handshake, REQUEST_LINES);
    assert_frozen(&requests(), &verbs, REQUEST_LINES);
}

#[test]
fn every_backtest_plane_response_keeps_its_bytes() {
    let (handshake, verbs) = split_golden(RESPONSE_LINES, handshake_responses().len());
    assert_frozen(&handshake_responses(), &handshake, RESPONSE_LINES);
    assert_frozen(&responses(), &verbs, RESPONSE_LINES);
}

/// **The msgpack body** ("JSON only at the edges", 2026-11-19): every pinned message crosses msgpack, plain and
/// LZ4 (a response as the backtesthub writes it, `write_reply`), and reads back the very value. Its JSON
/// line is the pinned one, so nothing a JSON reader sees moved, and its `Debug` holds every float to its shortest
/// round trip.
#[test]
fn every_backtest_plane_message_round_trips_through_msgpack() {
    let (_, request_lines) = split_golden(REQUEST_LINES, handshake_requests().len());
    let (_, response_lines) = split_golden(RESPONSE_LINES, handshake_responses().len());
    for codec in [BodyCodec::Msgpack, BodyCodec::MsgpackLz4] {
        for (request, line) in requests().iter().zip(request_lines.iter().cloned()) {
            let back: Request = decode_body(&encode_frame(codec, request).expect("encodes")[4..])
                .unwrap_or_else(|e| panic!("{codec:?} {line}: {e}"));
            assert_eq!(serde_json::to_string(&back).expect("re-encode"), line, "{codec:?}");
            assert_eq!(format!("{back:?}"), format!("{request:?}"), "{codec:?}");
        }
        for (response, line) in responses().iter().zip(response_lines.iter().cloned()) {
            let mut frame = Vec::new();
            write_reply(&mut frame, codec, response).expect("encodes");
            let back: Response =
                decode_body(&frame[4..]).unwrap_or_else(|e| panic!("{codec:?} {line}: {e}"));
            assert_eq!(serde_json::to_string(&back).expect("re-encode"), line, "{codec:?}");
            assert_eq!(format!("{back:?}"), format!("{response:?}"), "{codec:?}");
        }
    }
}

/// **The text the backtest plane writes, each row with its reason** (`vike_hub_protocol`'s `wire_text`), over
/// [`requests`] and [`responses`]. A `DEBT` or a `PERSON` row is a word of ours the refusal frame still owes a number
/// for (`crates/vike-ops/tests/hygiene/hub_frame_words_gate.rs` holds each on its ledger with the PR that takes it);
/// the other reasons are another party's or a setting's words, which no number replaces.
const BACKTESTHUB_TEXT: &[(&str, &str)] = {
    use vike_hub_protocol::test_support::wire_text::{DEBT, PERSON, SETTINGS, USER, VENUE};
    const ID: &str = "an id or a hash this side minted (a run's, a job's, an order's, a file's): a key, never words";
    const SERVED: &str = "served content: a document or a reference card the hub serves to be read";
    &[
        ("(root): Request variant", DEBT),
        ("(root): Response variant", DEBT),
        ("CostModelStampWire.lane: text", DEBT),
        ("CostModelStampWire.rank_metric: text", DEBT),
        ("CostModelStampWire.reason: text", PERSON),
        ("CostModelStampWire.source: text", DEBT),
        ("CostModelStampWire.variant: text", DEBT),
        ("DataPlan.interval: text", DEBT),
        ("DataPlan.kind: text", DEBT),
        ("DataPlan.notes: text", PERSON),
        ("DataPlan.store: text", DEBT),
        ("DataPlanSeries.role: DataPlanSeriesRole variant", DEBT),
        ("DenialExample.numbers: text", PERSON),
        ("DenialExample.symbol: text", VENUE),
        ("ErrorCode.params: text", PERSON),
        ("ExplainedDataPlan.coverage_lines: text", PERSON),
        ("HomeFileAnswer::Deleted.path: text", USER),
        ("HomeFileAnswer::Listed.folder: text", USER),
        ("HomeFileAnswer::Saved.path: text", USER),
        ("HomeFileAnswer::Saved.sha256: text", ID),
        ("HomeFileAnswer::Text.path: text", USER),
        ("HomeFileAnswer::Text.text: text", USER),
        ("HomeFileRequest::Delete.path: text", USER),
        ("HomeFileRequest::List.folder: text", USER),
        ("HomeFileRequest::Read.path: text", USER),
        ("HomeFileRequest::Save.path: text", USER),
        ("HomeFileRequest::Save.text: text", USER),
        ("HubProgress.state: ProgressState variant", DEBT),
        ("HubRefusal.text: text", PERSON),
        ("JobWire.job: text", ID),
        ("JobWire.state: JobStateWire variant", DEBT),
        ("JobWire.verb: text", DEBT),
        ("OrderDrop.symbol: text", VENUE),
        ("OverfitStats.verdict: text", PERSON),
        ("ParamscanProfileSummaryWire.axes: text", SETTINGS),
        ("ParamscanProfileSummaryWire.rank_by: text", DEBT),
        ("ParamscanProfileSummaryWire.rows key: text", DEBT),
        ("ParamscanProfileSummaryWire.rows: text", DEBT),
        ("ParamscanProfileSummaryWire.run: text", ID),
        ("ParamscanProfileSummaryWire.saved_run: text", ID),
        ("ParamscanProfileSummaryWire.strategy_file: text", USER),
        ("ParamscanReport.rank_by: RankMetric variant", DEBT),
        ("ParamscanReport.strategy_file: text", USER),
        ("ParamscanRow.error: text", PERSON),
        ("ParamscanRow.overrides: text", SETTINGS),
        ("ParamscanRowsPageWire.axes: text", SETTINGS),
        ("ParamscanRowsPageWire.rows: text", DEBT),
        ("PermutationTestReport.real_params: text", SETTINGS),
        ("PermutationTestReport.strategy_file: text", USER),
        ("PermutationTestReport.strategy_sha256: text", ID),
        ("PriceBasis::Reference.case: ReferenceCase variant", DEBT),
        ("QuotaWire.user: text", USER),
        ("ReportLabelWire::Author.0: text", USER),
        ("ReportNodeWire.label: ReportLabelWire variant", DEBT),
        ("ReportNodeWire.value: ReportValueWire variant", DEBT),
        ("ReportValueWire::NonFinite.0: NonFiniteWire variant", DEBT),
        ("ReportWire.answered_from_saved_run: text", ID),
        ("ReportWire.kind: ReportKindWire variant", DEBT),
        ("Request::BuildStrategyFile.file: text", USER),
        ("Request::BuildStrategyFile.text: text", USER),
        ("Request::CancelJob.job: text", USER),
        ("Request::CheckRhai.file: text", USER),
        ("Request::CheckRhai.script: text", USER),
        ("Request::Fresh.0: Request variant", DEBT),
        ("Request::HomeFile.0: HomeFileRequest variant", DEBT),
        ("Request::JobResult.job: text", USER),
        ("Request::JobStatus.job: text", USER),
        ("Request::ListRuns.sort: RunSort variant", DEBT),
        ("Request::MigrateStrategyFile.file: text", USER),
        ("Request::MigrateStrategyFile.text: text", USER),
        ("Request::PriceRun.0: Request variant", DEBT),
        ("Request::ReadCurve.run: text", USER),
        ("Request::ReadParamscanRows.run: text", USER),
        ("Request::ReadRunArtifact.file: text", USER),
        ("Request::ReadRunArtifact.run_id: text", USER),
        ("Request::ReadSdkFile.path: text", USER),
        ("Request::ReadSdkFile.sdk: text", USER),
        ("Request::ReadStrategyFile.file: text", USER),
        ("Request::ReadTrades.run: text", USER),
        ("Request::RunBacktest.0: text", USER),
        ("Request::RunParamscanProfile.profile_toml: text", SETTINGS),
        ("Request::RunParamscanProfile.rank_by: text", USER),
        ("Request::RunWalkforwardProfile.profile_toml: text", SETTINGS),
        ("Request::SaveStrategyFile.file: text", USER),
        ("Request::SaveStrategyFile.text: text", USER),
        ("Request::SubmitJob.0: Request variant", DEBT),
        ("Request::Summarized.0: Request variant", DEBT),
        ("Request::TagRun.add: text", USER),
        ("Request::TagRun.mark: text", USER),
        ("Request::TagRun.note: text", USER),
        ("Request::TagRun.run_id: text", USER),
        ("Response::Error.0: text", PERSON),
        ("Response::HomeFile.0: HomeFileAnswer variant", DEBT),
        ("Response::RhaiChecked.error: text", PERSON),
        ("Response::RhaiChecked.params: text", SETTINGS),
        ("Response::Strategies.0: text", USER),
        ("Response::StrategyFileBuilt.sha256: text", ID),
        ("Response::StrategyFileSaved.sha256: text", ID),
        ("Response::StrategyFileText.file: text", USER),
        ("Response::StrategyFileText.text: text", USER),
        ("RunDataSeries.symbol: text", VENUE),
        ("RunDataSeries.venue: text", DEBT),
        ("RunFilter.strategy_file: text", USER),
        ("RunFilter.tag: text", USER),
        ("RunPrice.basis: PriceBasis variant", DEBT),
        ("RunPriceInstrument.symbol: text", VENUE),
        ("RunPriceInstrument.venue: text", DEBT),
        ("RunSummaryWire.answered_from_saved_run: text", ID),
        ("RunSummaryWire.run: text", ID),
        ("RunSummaryWire.saved_run: text", ID),
        ("RunSummaryWire.strategy_file: text", USER),
        ("RunSummaryWire.strategy_sha256: text", ID),
        ("SearchSelectionWire.euler_depth: text", USER),
        ("SearchSelectionWire.optimizer: text", USER),
        ("SearchSelectionWire.seed: text", USER),
        ("SearchSelectionWire.trials: text", USER),
        ("SeriesId.interval: text", DEBT),
        ("SeriesId.kind: StoreKindId variant", DEBT),
        ("SeriesId.symbol: text", VENUE),
        ("SeriesId.venue: text", DEBT),
        ("SeriesMissingSpan.kind: SeriesShortfall variant", DEBT),
        ("SourceDiagnostic.code: text", DEBT),
        ("SourceDiagnostic.file: text", USER),
        ("SourceDiagnostic.message: text", PERSON),
        ("SourceDiagnostic.severity: DiagnosticSeverity variant", DEBT),
        ("StrategyFileBuildWire::Built.sha256: text", ID),
        ("StudyRunRequestWire.from: text", USER),
        ("StudyRunRequestWire.recipe: text", USER),
        ("StudyRunRequestWire.recipe_toml: text", SETTINGS),
        ("StudyRunRequestWire.study: text", USER),
        ("StudyRunRequestWire.tier: StudyTierWire variant", DEBT),
        ("StudyRunRequestWire.to: text", USER),
        ("TariffLeftWire.name: text", DEBT),
        ("TariffLeftWire.period: QuotaPeriodWire variant", DEBT),
        ("TradesPageWire.trades key: text", DEBT),
        ("TradesPageWire.trades: text", DEBT),
        ("TradingRecordWire.per_symbol_pnl: text", DEBT),
        ("TradingRecordWire.trades key: text", DEBT),
        ("TradingRecordWire.trades: text", DEBT),
        ("TradingResults.data_warnings: text", PERSON),
        ("TradingResults.name: text", USER),
        ("TradingResults.strategy_file: text", USER),
        ("TradingResults.strategy_sha256: text", ID),
        ("TradingResultsHonesty.denials: text", PERSON),
        ("WalkforwardResultsStep.chosen_params: text", SETTINGS),
        ("WalkforwardResultsWire.account_currency: text", DEBT),
        ("WireHomeEntry.name: text", USER),
        ("WireListedRun.manifest key: text", DEBT),
        ("WireListedRun.manifest: text", DEBT),
        ("WireListedRun.produced_by: text", USER),
        ("WireListedRun.run_id: text", ID),
        ("WireListedRun.state: RunStateWire variant", DEBT),
        ("WireListedRun.strategy_file: text", USER),
        ("WireListedRun.tags: text", USER),
        ("WireListedStudy.name: text", USER),
        ("WireListedStudy.recipes: text", USER),
        ("WireListedStudy.tier: StudyTierWire variant", DEBT),
        ("WireMigratedStrategyFile.diff: text", USER),
        ("WireMigratedStrategyFile.log: text", PERSON),
        ("WireMigratedStrategyFile.stopped: text", PERSON),
        ("WireMigratedStrategyFile.text: text", USER),
        ("WirePrunableRun.run_id: text", ID),
        ("WirePrunableRun.strategy_file: text", USER),
        ("WireReferenceRow.kind: text", SERVED),
        ("WireReferenceRow.name: text", SERVED),
        ("WireRunArtifact.file: text", USER),
        ("WireRunArtifact.run_id: text", ID),
        ("WireRunList.diagnostics: text", PERSON),
        ("WireRunList.root: text", DEBT),
        ("WireRunMark.document key: text", USER),
        ("WireRunMark.document: text", USER),
        ("WireRunMark.name: text", USER),
        ("WireRunTagged.previous: text", ID),
        ("WireRunTagged.tags: text", USER),
        ("WireSdk.commit: text", ID),
        ("WireSdk.why_unusable: text", PERSON),
        ("WireSdkEntry.name: text", SERVED),
        ("WireSdkFile.path: text", SERVED),
        ("WireSdkFile.sdk: text", DEBT),
        ("WireSdkFile.text: text", SERVED),
        ("WireSdkListing.root: text", DEBT),
        ("WireSpelling.call: text", SERVED),
        ("WireSpelling.note: text", SERVED),
        ("WireSpelling.returns: text", SERVED),
        ("WireStrategyCatalog.held_back: text", PERSON),
        ("WireStrategyCatalog.indicators key: text", SERVED),
        ("WireStrategyCatalog.indicators: text", SERVED),
        ("WireStrategyCatalog.templates: text", SERVED),
        ("WireStrategyCatalog.user_indicators key: text", USER),
        ("WireStrategyCatalog.user_indicators: text", USER),
        ("WireStrategyFile.broken: text", PERSON),
        ("WireStrategyFile.build: StrategyFileBuildWire variant", DEBT),
        ("WireStrategyFile.file: text", USER),
        ("WireStudyArtifact.name: text", USER),
        ("WireStudyListing.diagnostics: text", PERSON),
        ("WireStudyListing.root: text", DEBT),
        ("WireStudyReport.dir: text", DEBT),
        ("WireStudyReport.run_id: text", ID),
        ("WireStudyReport.study: text", USER),
    ]
};

/// Every text on the backtest plane is on [`BACKTESTHUB_TEXT`], both ways: a new enum crossing by its variant NAME,
/// or a new string field, fails here until it has a number or a row with its reason.
#[test]
fn every_text_on_the_backtest_plane_is_pinned() {
    use vike_hub_protocol::test_support::wire_text::{assert_pinned, text_sites_of};
    let mut found = text_sites_of(&requests());
    found.extend(text_sites_of(&responses()));
    assert_pinned("backtesthub wire", &found, BACKTESTHUB_TEXT);
}
