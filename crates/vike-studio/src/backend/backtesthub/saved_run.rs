//! A SAVED run read back for its result page (the pages shell's Backtests and Walk-forward lists, Home's
//! recent rows): nothing runs, every dial is a read of what the server kept
//! (`docs/decisions/0335-the-studio-has-one-structure-on-the-site-and-in-the-desktop.md`). Each is a Write dial
//! with this PC's device key ([`connect`]): only a client that may run something reads results back.
//!
//! - **A backtest**: its `report.json` (the results the run saved, `BacktestReportWire::read_document`), its
//!   whole equity curve (`BacktesthubClient::read_whole_curve`), and from the two the summary the result tabs
//!   draw ([`summary_of_saved`]: the server's own summary document built again from its saved parts, then
//!   `RunSummaryDocument::to_wire`). The thinning, the return histogram and the PSR are the client crate's
//!   and `vike_analytics`' own functions over the saved curve: an analysis of finished data, no engine.
//!   ⚠ Never by sending the run's profile again: a run the server no longer answers from its saved copy would
//!   RUN, and cost units, for a click that only opens a page.
//! - **A walk-forward**: its `report.json` is the whole walk, its stitched curve thinned here as the server
//!   thins it for a fresh one (`vike_backtesthub_client::summary::downsample`).
//! - **A luck test**: its `report.json`'s scores ([`super::luck_of_document`]).
//! - **A search**: its rows, read a page at a time (`BacktesthubClient::read_paramscan_rows`).
//!
//! Beside them: every trade's result for the Monte Carlo tab ([`spawn_backtesthub_trade_results`]), what the
//! run's strategy printed ([`spawn_backtesthub_run_log`]) and a run's removal ([`spawn_backtesthub_run_delete`]).

use std::sync::mpsc::Receiver;

use vike_analytics::results::TradingResults;
use vike_analytics::walkforward::WalkforwardResults;
use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::document::RunSummaryDocument;
use vike_backtesthub_client::home_files::{HomeFileAnswer, HomeFileRequest};
use vike_backtesthub_client::report::BacktestReportWire;
use vike_backtesthub_client::study::RUN_ARTIFACT_PAGE;
use vike_backtesthub_client::summary::{
    CURVE_POINTS, PARAMSCAN_POINTS_MAX, PARAMSCAN_ROWS_PAGE_SIZE, ParamscanPointWire,
    ParamscanSummaryWire, ReturnsHistogramWire, RunSummaryWire, TRADES_PAGE_SIZE_MAX,
    WalkforwardSummaryWire, downsample, finite,
};
use vike_hub_protocol::auth::HubKeys;
use vike_hub_protocol::frame::HubDial;
use vike_runs::{REPORT_FILE, RunKind, SCRIPT_OUTPUT_FILE};
use vike_studio_core::spawn_outcome;

use super::{StudioLuck, connect, luck_of_document};

/// The most bytes of a saved report this window reads (64 KiB a round trip): a larger one is refused in
/// words, never read for minutes.
const SAVED_REPORT_MAX: u64 = 32 * 1024 * 1024;

/// The most trades read for the Analysis and Monte Carlo tabs, a thousand a round trip. A memory guard
/// only (16 bytes a trade): a run of some 400,000 trades is read whole, and a run past the guard says it
/// was cut on both tabs.
const TRADE_RESULTS_MAX: usize = 1_000_000;

/// Why a saved report was not opened: it is larger than [`SAVED_REPORT_MAX`].
const REPORT_TOO_LARGE: &str = "This run's saved report is too large to open in this window.";

/// Why a kind of run has no result page.
const NO_PAGE_FOR_KIND: &str = "Studio shows backtests, walk-forwards, luck tests and searches. This run is \
     another kind: open it in the program that made it.";

/// A saved run as its result page draws it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StudioSavedRun {
    Backtest(Box<RunSummaryWire>),
    Walkforward(Box<WalkforwardSummaryWire>),
    Luck(StudioLuck),
    /// A parameter search's rows. Its profile is not read, so a point of it is not opened from here.
    Search(Box<ParamscanSummaryWire>),
}

/// What the run's strategy printed (`vike_runs::SCRIPT_OUTPUT_FILE`), as the log shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StudioRunLog {
    /// The text it printed.
    Printed(String),
    /// The run keeps no output file: the strategy printed nothing.
    Nothing,
    /// The server predates the home files (`FEATURE_HOME_FILES`): nothing was asked.
    OlderServer,
    /// The server refused the read, in its words (a log too large for one read among them).
    Refused(String),
}

/// The whole text of the document `file` of the saved run `run`, read a page at a time.
fn whole_document(client: &mut BacktesthubClient, run: &str, file: &str) -> Result<String, String> {
    let mut bytes: Vec<u8> = Vec::new();
    loop {
        let page = client
            .read_run_artifact(run, file, bytes.len() as u64, RUN_ARTIFACT_PAGE)
            .map_err(|e| e.to_string())?;
        if page.total > SAVED_REPORT_MAX {
            return Err(REPORT_TOO_LARGE.to_string());
        }
        let got = page.data.len();
        bytes.extend(page.data);
        if got == 0 || bytes.len() as u64 >= page.total {
            break;
        }
    }
    String::from_utf8(bytes).map_err(|e| e.to_string())
}

/// **A saved backtest's summary from its saved parts**: `results` (its `report.json`) and its whole curve
/// (`equity`, with each step's `timestamp` or none), assembled as the server assembles a fresh run's summary
/// document (`vike_backtesthub_client::summary`'s `summarize`) and converted by the one conversion
/// (`RunSummaryDocument::to_wire`). The denials move out of the results' honesty block into the summary's one
/// list, the trades and curves are dropped from the table, and an INVALID run carries no Sharpe, return, PSR
/// or histogram, exactly as there.
pub(crate) fn summary_of_saved(
    run: &str,
    file: &str,
    results: TradingResults,
    equity: &[f64],
    timestamp: &[i64],
) -> RunSummaryWire {
    let returns = vike_analytics::metrics::returns(equity);
    let psr = match &results.extended {
        Some(extended) => extended.sharpe_moments(returns.len()).psr(),
        None => vike_analytics::overfit::psr_of_curve(equity),
    };
    let invalid = results.invalid.clone();
    let valid = |v: f64| finite(v).filter(|_| invalid.is_none());
    let curve = downsample(equity, CURVE_POINTS);
    let curve_timestamp = match timestamp.len() == equity.len() {
        true => curve.iter().map(|&(step, _)| timestamp[step]).collect(),
        false => Vec::new(),
    };
    let mut table = results;
    let (refused, refused_detail) = table
        .honesty
        .as_mut()
        .map(|honesty| {
            (std::mem::take(&mut honesty.denials), std::mem::take(&mut honesty.denial_details))
        })
        .unwrap_or_default();
    if let Some(closed) = table.closed_trades.as_mut() {
        closed.trades.clear();
        closed.open_trades.clear();
        closed.buy_hold_curve.clear();
    }
    RunSummaryDocument {
        run: run.to_string(),
        saved_run: run.to_string(),
        sharpe: valid(table.sharpe),
        total_return: valid(table.total_return),
        final_equity: table.final_equity,
        n_trades: table.n_trades,
        probabilistic_sharpe: valid(psr),
        curve,
        curve_timestamp,
        curve_len: equity.len(),
        returns_histogram: match invalid {
            None => ReturnsHistogramWire::of(&returns),
            Some(_) => ReturnsHistogramWire::default(),
        },
        refused,
        refused_detail,
        invalid,
        strategy_file: file.to_string(),
        results: Some(table),
        ..RunSummaryDocument::default()
    }
    .to_wire()
}

/// Read the saved run `run` of kind `kind` (its list row's; `file` the strategy file that row names) for its
/// result page, on a worker.
pub(crate) fn spawn_backtesthub_saved_run(
    address: HubDial,
    key: Option<HubKeys>,
    run: String,
    kind: RunKind,
    file: String,
) -> Receiver<Result<StudioSavedRun, String>> {
    spawn_outcome(move || {
        let mut client = connect(&address, key.as_ref()).map_err(|e| e.to_string())?;
        match kind {
            RunKind::Backtest => {
                let text = whole_document(&mut client, &run, REPORT_FILE)?;
                let report = BacktestReportWire::read_document(&text).map_err(|e| e.to_string())?;
                let (equity, timestamp) =
                    client.read_whole_curve(&run).map_err(|e| e.to_string())?;
                let summary = summary_of_saved(&run, &file, report.results, &equity, &timestamp);
                Ok(StudioSavedRun::Backtest(Box::new(summary)))
            }
            RunKind::Walkforward => {
                let text = whole_document(&mut client, &run, REPORT_FILE)?;
                // The saved document is the analytics report itself, which keeps no time a sample.
                let whole: WalkforwardResults =
                    vike_backtesthub_client::json_nan::read(&text).map_err(|e| e.to_string())?;
                Ok(StudioSavedRun::Walkforward(Box::new(WalkforwardSummaryWire {
                    equity_curve: downsample(&whole.equity_curve, CURVE_POINTS),
                    equity_curve_timestamp: Vec::new(),
                    equity_curve_len: whole.equity_curve.len(),
                    steps: whole.steps,
                    overall: whole.overall,
                    profitable_step_share: whole.profitable_step_share,
                    cost_model: None,
                    answered_from_saved_run: String::new(),
                    engine: whole.engine,
                })))
            }
            RunKind::Permutation => {
                let text = whole_document(&mut client, &run, REPORT_FILE)?;
                luck_of_document(&text).map(StudioSavedRun::Luck).ok_or_else(luck_unread)
            }
            RunKind::Paramscan => {
                let (mut axes, mut points) = (Vec::new(), Vec::new());
                for page in 0.. {
                    let rows = client
                        .read_paramscan_rows(&run, page, PARAMSCAN_ROWS_PAGE_SIZE)
                        .map_err(|e| e.to_string())?;
                    let got = rows.rows.len();
                    points.extend(rows.rows.iter().map(ParamscanPointWire::of_row));
                    axes = rows.axes;
                    if got == 0 || points.len() >= rows.total.min(PARAMSCAN_POINTS_MAX) {
                        break;
                    }
                }
                // The best point as a scan ranks by default: the highest Sharpe of the valid ones.
                let best_index = points
                    .iter()
                    .enumerate()
                    .filter(|(_, point)| point.invalid.is_none())
                    .filter_map(|(index, point)| Some((index, point.sharpe?)))
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .map_or(0, |(index, _)| index);
                // A vector search's label is its manifest's (`detail.engine`): the rows' pages carry none.
                let manifest = whole_document(&mut client, &run, vike_runs::MANIFEST_FILE)?;
                let manifest: vike_runs::RunManifest =
                    serde_json::from_str(&manifest).map_err(|e| e.to_string())?;
                let engine = manifest
                    .detail
                    .get(vike_analytics::ENGINE_LABEL)
                    .and_then(|engine| serde_json::from_value(engine.clone()).ok())
                    .unwrap_or_default();
                Ok(StudioSavedRun::Search(Box::new(ParamscanSummaryWire {
                    run,
                    profile: String::new(),
                    axes,
                    points,
                    best: None,
                    dsr: None,
                    pbo: None,
                    best_index,
                    cost_model: None,
                    answered_from_saved_run: String::new(),
                    engine,
                })))
            }
            RunKind::CombinatorialWalkforward
            | RunKind::Study
            | RunKind::Forward
            | RunKind::Other => Err(NO_PAGE_FOR_KIND.to_string()),
        }
    })
}

/// [`spawn_backtesthub_saved_run`]'s words for a luck test whose report reads no p-value.
fn luck_unread() -> String {
    super::LUCK_NOT_READ.to_string()
}

/// A run's closed trades as the Analysis and Monte Carlo tabs read them.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct StudioTradeResults {
    /// Each closed trade's close time (epoch ms, `0` when the run recorded none) and its result after commissions,
    /// in close order.
    pub(crate) closed: Vec<(i64, f64)>,
    /// The run closed more trades than [`TRADE_RESULTS_MAX`]: these are its first.
    pub(crate) truncated: bool,
}

/// Every closed trade's close time and result after commissions of the run `run`, in close order, on a worker: what
/// the Monte Carlo tab shuffles and the Analysis tab sums by month. At most [`TRADE_RESULTS_MAX`].
pub(crate) fn spawn_backtesthub_trade_results(
    address: HubDial,
    key: Option<HubKeys>,
    run: String,
) -> Receiver<Result<StudioTradeResults, String>> {
    spawn_outcome(move || {
        let mut client = connect(&address, key.as_ref()).map_err(|e| e.to_string())?;
        let mut results: Vec<(i64, f64)> = Vec::new();
        for page in 0.. {
            let trades = client
                .read_trades(&run, None, page, TRADES_PAGE_SIZE_MAX)
                .map_err(|e| e.to_string())?;
            let got = trades.trades.len();
            let closed =
                |trade: &vike_model::Trade| (trade.exit_timestamp, trade.pnl - trade.commissions);
            results.extend(trades.trades.iter().map(closed));
            if got == 0 || results.len() >= trades.total {
                return Ok(StudioTradeResults { closed: results, truncated: false });
            }
            if results.len() >= TRADE_RESULTS_MAX {
                break;
            }
        }
        Ok(StudioTradeResults { closed: results, truncated: true })
    })
}

/// What the strategy of the saved run `run` printed, on a worker: the run's folder listed, and its output
/// file read when it is there. A refusal is the log's own state, in the server's words.
pub(crate) fn spawn_backtesthub_run_log(
    address: HubDial,
    key: Option<HubKeys>,
    run: String,
) -> Receiver<StudioRunLog> {
    spawn_outcome(move || {
        let read = || -> Result<StudioRunLog, String> {
            let mut client = connect(&address, key.as_ref()).map_err(|e| e.to_string())?;
            let folder = format!("runs/{run}");
            let listed = client
                .home_file(HomeFileRequest::List { folder: folder.clone() })
                .map_err(|e| e.to_string())?;
            let printed = match listed {
                HomeFileAnswer::Listed { entries, .. } => {
                    entries.iter().any(|entry| entry.name == SCRIPT_OUTPUT_FILE)
                }
                _ => false,
            };
            if !printed {
                return Ok(StudioRunLog::Nothing);
            }
            let path = format!("{folder}/{SCRIPT_OUTPUT_FILE}");
            match client.home_file(HomeFileRequest::Read { path }).map_err(|e| e.to_string())? {
                HomeFileAnswer::Text { text, .. } => Ok(StudioRunLog::Printed(text)),
                _ => Ok(StudioRunLog::Nothing),
            }
        };
        read().unwrap_or_else(StudioRunLog::Refused)
    })
}

/// Remove the saved run `run` from the server for good (`HomeFileRequest::Delete` of its folder), on a worker.
pub(crate) fn spawn_backtesthub_run_delete(
    address: HubDial,
    key: Option<HubKeys>,
    run: String,
) -> Receiver<Result<String, String>> {
    spawn_outcome(move || {
        let path = format!("runs/{run}");
        connect(&address, key.as_ref())
            .map_err(|e| e.to_string())?
            .home_file(HomeFileRequest::Delete { path, confirm_live: false })
            .map_err(|e| e.to_string())?;
        Ok(run)
    })
}
