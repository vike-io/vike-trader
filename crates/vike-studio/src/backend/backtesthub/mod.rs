//! PR-5 — the Studio run BACKEND: dispatch a Run/Sweep/Walk-Forward to the REMOTE backtesthub
//! (`vike-backend backtesthub --addr`) over TCP instead of running it in-process.
//!
//! ⚠ This said `vike-datahub` until 2026-09-20 and the code agreed with it, which is the part that
//! mattered — see the tombstone where `DEFAULT_REMOTE_ADDR` stood. Ruling 7 moved every `Run*` verb
//! onto the backtest plane; the data daemon serves the STORE reads a remote slice needs and refuses
//! the run itself.
//!
//! Every `spawn_backtesthub_*` here answers on a `Receiver` the shell polls (`StudioState::poll`), and
//! every answer is the run's SUMMARY (decision 0078's amendments of 2026-11-16 and 2026-11-18): a Run, a
//! Sweep, a Walk-Forward and each row of the Saved pane's "Compare all"; the trades and a single run's whole
//! equity curve stay on the server and are paged on request. (The AI chat's runs are the `vike-mcp` tools',
//! `crate::panes::chat`'s module doc.) Every
//! failure — connect fault, server error, or protocol desync — arrives as an `Err(RunError)` on that
//! receiver (never a panic / `unwrap`).
//!
//! # A Studio run IS a profile run
//!
//! The research-cloud plan's row 5.4 (the owner's "yes" of 2026-12-09: one run request, the profile): every run this
//! module sends is the PROFILE `vike_studio_core::studio_profile` writes of the picked slice, the test conditions and
//! a strategy FILE, through the profile verbs every client sends (`RunBacktest`, `RunParamscanProfile`,
//! `RunWalkforwardProfile`, summarized). A strategy file of the server's folder is named as it is; an unsaved Rhai
//! editor buffer is saved FIRST as its DRAFT (`vike_strategy::file::draft`: `drafts/<16 hex>.rhai`, the hex its
//! text's sha256, its header `runs_on = "backtest"` so no node mounts it), on the same Write connection, and the
//! profile names that file ([`profile_on`]). A scan's point, the best one included, is that point run as its own
//! profile (`vike_studio_core::studio_profile::point_profile`). This module DIALS; it writes no profile key of its
//! own and decodes nothing of its own.
//!
//! Its children: `strategy_files` (the server's
//! strategy files: the list, Open, Save and Build), `studies` (the server's studies and saved runs:
//! the Research pane's lists, a Run study and an artifact's first page), `sdk_source` (the server's
//! strategy SDKs: the SDK source view's list and file reads), `authoring` (a Rhai text checked on the server: the
//! editor's verdict and its parameters) and `build` (a Build's pre-dial refusals). The two dials they share,
//! [`connect`] (the one Write dial) and [`connect_observe`], stay here.

use std::sync::mpsc::{Receiver, Sender};

use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::client::ParamscanProfileAnswer;
use vike_backtesthub_client::price::RunPrice;
use vike_backtesthub_client::proto::{Request, WireStrategyCatalog};
use vike_backtesthub_client::summary::{
    ParamscanSummaryWire, RunSummaryWire, TRADES_PAGE_SIZE, TradesPageWire, WalkforwardSummaryWire,
    point_overrides,
};
// The backtesthub's address, the default for [`StudioRunBackend::Source`]: `vike-backend backtesthub
// --addr`, a DIFFERENT process from the datahub, on a different port. ⚠ The two ports are the single
// most likely thing to get wrong here: the `Run*` verbs moved to the backtesthub at 7880 (ruling 7),
// while the store verbs stayed on the datahub at 7878 (`vike_config::DEFAULT_DATAHUB_ADDRESS`, which
// this module has no use for).
use vike_config::DEFAULT_BACKTEST_ADDRESS;
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::frame::{BodyCodec, HubDial};
use vike_hub_protocol::plane::Plane;
use vike_model::params::{ParamValue, Params};
use vike_studio_core::studio_profile::{
    StudioProfileRun, StudioProfileStrategy, point_profile, slice_profile_text,
};
use vike_studio_core::{DataSlice, RunError, StrategySpec, spawn_outcome};

/// A run as the results pane shows it: its summary. Its trades stay on the server, and the Trades tab
/// pages them (`crate::panes::results::StudioResultsTradesPager`). The run's answer, not a pane's, so it
/// lives beside the dials that produce it.
#[derive(Debug, Clone)]
pub struct StudioRunView {
    pub summary: RunSummaryWire,
}

/// A run's outcome as the Studio holds it.
pub(crate) type StudioRunViewOutcome = Result<StudioRunView, RunError>;

/// **The engine settings every Studio run writes into its profile** (the Param scan pane's test conditions): the
/// starting capital (`None`, the run default) and the funding switch, OFF unless ticked (the owner's ruling of
/// 2026-11-20: a backtest charges no funding unless he asks). A Run, a scan, a walk-forward and each Compare-all row
/// write it (`vike_studio_core::studio_profile::slice_profile_text`'s `[engine]`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StudioRunSettings {
    pub cash: Option<f64>,
    pub funding: bool,
}

/// What a built strategy artifact named by its name and sha is told: no hub loads one, a `.rs` FILE runs in a
/// sandboxed child.
const ARTIFACT_RUNS_AS_ITS_FILE: &str = "a built strategy artifact is not run by its name and sha: \
     run the strategy FILE it was built from (a .rs file runs in a sandboxed child on the server)";

/// A scan answered whole: the server predates the summarized parameter search.
const SEARCH_NOT_SUMMARIZED: &str = "This backtest server predates the summarized parameter search, \
     so a scan's points cannot be read here: update the server.";

/// **The strategy FILE a run of `spec` names in its profile** (the research-cloud plan's row 5.4): its path under the
/// server's `strategies/` folder, its SDK pin, its params, and, for an unsaved Rhai editor buffer, the DRAFT text that
/// path holds, saved before the run ([`profile_on`]). The draft declares every key the run hands the file: its params'
/// and `grid`'s axes (`vike_strategy::file::draft::draft_of`, which leaves the cost keys out). Pure: it dials nothing.
pub(crate) fn run_file_of(
    spec: &StrategySpec,
    grid: &[(String, Vec<ParamValue>)],
) -> Result<StudioRunFile, RunError> {
    let draft = |source: &str, params: &Params| -> Result<StudioRunFile, RunError> {
        let keys: Vec<&str> =
            params.keys().map(String::as_str).chain(grid.iter().map(|(k, _)| k.as_str())).collect();
        let draft =
            vike_strategy::file::draft::draft_of(source, &keys).map_err(RunError::Strategy)?;
        Ok(StudioRunFile {
            file: draft.file,
            sdk: None,
            params: params.clone(),
            draft: Some(draft.text),
        })
    };
    match spec {
        StrategySpec::Rhai(source) => draft(source, &Params::new()),
        StrategySpec::RhaiWithParameters { source, parameters } => draft(source, parameters),
        StrategySpec::File { file, params, sdk } => {
            Ok(StudioRunFile { file: file.clone(), sdk: *sdk, params: params.clone(), draft: None })
        }
        StrategySpec::StrategyFile { .. } => {
            Err(RunError::Strategy(ARTIFACT_RUNS_AS_ITS_FILE.to_string()))
        }
    }
}

/// [`run_file_of`]'s answer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StudioRunFile {
    /// The path the profile's `[strategy] file` names.
    pub(crate) file: String,
    /// The `[strategy] sdk` pin.
    pub(crate) sdk: Option<u32>,
    /// The `[strategy.params]` table.
    pub(crate) params: Params,
    /// A Rhai buffer's draft text, saved at [`Self::file`] before the run; `None` for a file of the folder.
    pub(crate) draft: Option<String>,
}

/// **The profile TEXT a run of `spec` over `slice` sends** on `client`: [`run_file_of`]'s file (a Rhai buffer's draft
/// saved first, on this Write connection, `Request::SaveStrategyFile`), written with the slice and `engine` as `run`
/// (`vike_studio_core::studio_profile::slice_profile_text`).
fn profile_on(
    client: &mut BacktesthubClient,
    spec: &StrategySpec,
    slice: &DataSlice,
    engine: StudioRunSettings,
    run: StudioProfileRun<'_>,
) -> Result<String, RunError> {
    let grid: &[(String, Vec<ParamValue>)] = match run {
        StudioProfileRun::Single | StudioProfileRun::Permutation { .. } => &[],
        StudioProfileRun::Paramscan(grid) | StudioProfileRun::Walkforward { grid, .. } => grid,
    };
    let file = run_file_of(spec, grid)?;
    if let Some(text) = &file.draft {
        client.save_strategy_file(&file.file, text).map_err(refused)?;
    }
    let strategy = StudioProfileStrategy { file: &file.file, sdk: file.sdk, params: &file.params };
    slice_profile_text(slice, engine.cash, engine.funding, strategy, run).map_err(RunError::Data)
}

/// Point `point` of the scan run as `profile`, at its `overrides`, as its own summarized backtest on `client`
/// (`vike_studio_core::studio_profile::point_profile`): what the Studio shows of a point, the best one's included.
fn point_on(
    client: &mut BacktesthubClient,
    profile: &str,
    overrides: &[(String, ParamValue)],
    point: usize,
) -> Result<RunSummaryWire, RunError> {
    let text = point_profile(profile, overrides).map_err(RunError::Data)?;
    let mut summary = client.run_backtest_summary(&text).map_err(refused)?;
    summary.point = Some(point);
    Ok(summary)
}

// ⚠ **`DEFAULT_REMOTE_ADDR` stood here and is DELETED (2026-09-20).** It was
// `"127.0.0.1:7878"` — the DATA daemon — and it was a guaranteed refusal rather than a stale
// comment: ruling 7 moved every `Run*` verb onto the backtest plane, and
// `crates/vike-datahub/src/server/connection.rs`'s `handle_connection` consults
// `vike_hub_protocol::plane::foreign_verb` BEFORE the scope check, so a user who
// clicked "Remote" and pressed Run got a wrong-plane error from a daemon that has not served the
// verb since. The address field is editable, so what broke was the DEFAULT, not the path — typing
// 7880 always worked, which is why nothing reported it.
//
// It is not re-pointed under its own name because that would leave TWO names for one value:
// `vike_config::DEFAULT_BACKTEST_ADDRESS` (imported above) is the address for BOTH backends now, since the two
// differ in what they may ASK for and never in which daemon answers. Two further things the old
// constant got wrong are worth keeping, because each is a shape that recurs: its doc claimed the
// value matched "`vike-trader`'s own default", which the same ruling had made false (`vike-trader
// backtest run` dials `config.backtest_addr` → 7880); and it was a hand-copied literal rather than
// a reference to `vike_config::DEFAULT_DATAHUB_ADDRESS`, which is why nothing moved it when the
// authority moved.

/// WHERE a Studio Run/Sweep/Walk-Forward executes.
///
/// [`StudioRunBackend::Source`] is the default: every run leaves this process for the COMPUTE daemon over TCP (the
/// compute-to-data path): the run's profile goes out, only its summary comes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StudioRunBackend {
    /// Offload the run to the backtesthub listening at `address` (`host:port`) —
    /// `vike-backend backtesthub --addr`, [`DEFAULT_BACKTEST_ADDRESS`].
    ///
    /// ⚠ **Not the datahub**, which this said until 2026-09-20: the profile verbs this variant sends
    /// (`RunBacktest`, `RunParamscanProfile`, `RunWalkforwardProfile`) are all `Plane::Backtest`, and the data daemon
    /// refuses them by plane. See the tombstone above the constant for what the wrong default cost.
    Source {
        /// The backtesthub's address, e.g. [`DEFAULT_BACKTEST_ADDRESS`].
        address: String,
    },
    // ⚠ A second variant, `Named` (a strategy the SERVER already holds, run at the Read scope), stood
    // here and is deleted with the named run (`docs/decisions/0064-a-named-run-carries-no-source.md`'s
    // status): one way to run is left. The enum stays so the many `Source { address }` sites keep
    // their spelling.
}

/// The backtesthub, always.
///
/// ⚠ There used to be a `Local` variant and it was this default: the run happened in-process over
/// the GUI's own store. It is GONE, on the owner's decision - every Studio run goes through the
/// backtesthub now. What that removed is not a second ENGINE (there never was one: the local
/// path called `vike_backtest::run::tick_replay::replay_ticks`, the same function the daemon reaches
/// through a profile run on the backtesthub) but a second SURFACE - a path on which a run's inputs and answers
/// were never marshalled, beside one on which they always are, with nothing holding the two equal.
///
/// The cost is stated rather than hidden: a Studio with no daemon reachable now runs NOTHING. That
/// is a cliff, not a slowdown, and it is the price of the single surface.
impl Default for StudioRunBackend {
    fn default() -> Self {
        StudioRunBackend::Source { address: DEFAULT_BACKTEST_ADDRESS.to_string() }
    }
}

impl StudioRunBackend {
    /// The DEFAULT Source backend - `DEFAULT_BACKTEST_ADDRESS`, nothing typed.
    ///
    /// ⚠ It is NOT what a backend switch installed while there was one (Source and Named): calling a
    /// hard-coded default from the switch silently reset a hand-entered box back to 127.0.0.1:7880.
    /// This is what `no_offloading_backend_defaults_to_the_datahub` measures.
    ///
    /// ⚠ This exists so the DEFAULT can be tested. While the choice was spelled inline in
    /// `StudioState::ui`, the only test that could see an address was one that PASSED the address
    /// in — so `no_offloading_backend_defaults_to_the_datahub` could not have caught the
    /// 7878 default it now exists to catch, and did not, for as long as that default stood.
    #[must_use]
    pub fn source_default() -> Self {
        Self::Source { address: DEFAULT_BACKTEST_ADDRESS.to_string() }
    }

    /// The address this backend dials.
    ///
    /// ⚠ This returned `Option<&str>` while `Local` existed, because that variant dialled
    /// nothing. Every remaining variant carries an address, so the `None` arm became
    /// unreachable and the only caller was answering it with an `.expect`. Returning `&str`
    /// deletes both.
    #[must_use]
    pub fn address(&self) -> &str {
        let Self::Source { address } = self;
        address.as_str()
    }

    /// The catalog key a code this backend sent renders under: the hub and the address it dials
    /// (`vike_hub_protocol::conn::hub_key`).
    #[must_use]
    pub fn catalog_key(&self) -> vike_errors::HubKey {
        vike_hub_protocol::conn::hub_key(vike_errors::Producer::Backtesthub, self.address())
    }
}

// ⚠ `remote_store_tick_refusal` STOOD HERE and is DELETED WITH ITS CAUSE, not instead of it. It
// existed for exactly one combination - a REMOTE store, a TICK slice, and the `Local` backend -
// because a local tick replay would have had to pull the raw tick tape over the wire, which the
// compute-to-data rule refuses. With `Local` gone that combination cannot arise, so the guard
// could only ever answer `None`; a guard that cannot fire is worse than no guard, because the
// next reader trusts it. Its three UI call sites went with it.

// ---- the KEY every backtesthub dial signs with (decision 0288) --------------------------------
//
// This PC's own DEVICE key, in the `HubKeys` the desktop builds around it for every hub dial
// (`vike_app_core::backend::registry::datahub_dial_keys`). The server's access list
// decides what it may do: `reader` admits the Read dials ([`connect_observe`]), `backtester` and `trader`
// the Write ones ([`connect`]: a run, a draft's Save, a Save and a Build). Until the cutover a Run signed with a shared datahub CONTROL key the
// launcher filed as the `VIKE_STUDIO_BACKTEST_KEY` row (decision 0083, question 1); no hub reads
// that key any more, and nothing here reads the row.

/// Spawn a REMOTE single-slice Run on a worker thread; its `StudioRunViewOutcome` arrives on the returned
/// receiver (`StudioState::run_rx`).
///
/// `key` is this PC's device key ([`crate::StudioState::hub_keys`]), `None` when it holds none — see
/// `connect` for what each does.
///
/// The profile carries no cost of its own: a run's commission and slippage are strategy params, in `spec`'s params
/// (the owner's ruling of 2026-11-18), defaulting to the strategy's own, else none. It carries `engine`, the
/// starting capital and the funding switch ([`profile_on`]).
///
/// The answer is the run's SUMMARY (decision 0078's amendment of 2026-11-16, a summarized `RunBacktest`): every metric
/// and the equity curve thinned to about two thousand points; the trades stay on the server for
/// `spawn_backtesthub_trades_page`. `fresh` (the toolbar's Recompute) runs it even when the server saved an identical
/// run it would answer from (decision 0078's amendment of 2026-11-20); the summary says when it did. Its price in runs
/// goes to `price` before it runs ([`send_price`]).
pub fn spawn_backtesthub_run(
    address: HubDial,
    key: Option<HubKeys>,
    spec: StrategySpec,
    slice: DataSlice,
    engine: StudioRunSettings,
    fresh: bool,
    price: Sender<RunPrice>,
) -> Receiver<StudioRunViewOutcome> {
    spawn_outcome(move || {
        let mut client = connect(&address, key.as_ref())?;
        client.set_fresh(fresh);
        let profile = profile_on(&mut client, &spec, &slice, engine, StudioProfileRun::Single)?;
        send_price(&mut client, Request::RunBacktest(profile.clone()), &price);
        let summary = client.run_backtest_summary(&profile).map_err(refused)?;
        Ok(StudioRunView { summary })
    })
}

/// **The price of the Run [`spawn_backtesthub_run`] would send, asked before the click** (`Request::PriceRun`), on a
/// worker: the same profile on the same Write dial, so a Rhai buffer's draft is saved first as a run saves it
/// ([`profile_on`]; content-addressed and pruned, `vike_strategy::file::draft`), and nothing runs. `None` when there is
/// no price: a server older than the verb, a dial or a save refused. Never an error: the Run says its own.
pub(crate) fn spawn_backtesthub_price(
    address: HubDial,
    key: Option<HubKeys>,
    spec: StrategySpec,
    slice: DataSlice,
    engine: StudioRunSettings,
) -> Receiver<Option<RunPrice>> {
    spawn_outcome(move || {
        let mut client = connect(&address, key.as_ref()).ok()?;
        let profile =
            profile_on(&mut client, &spec, &slice, engine, StudioProfileRun::Single).ok()?;
        client.run_price(&Request::RunBacktest(profile)).ok()
    })
}

/// Spawn a REMOTE parameter scan on a worker thread: the profile's search, summarized (each point's numbers), and the
/// best point run as its own profile for its summary; [`spawn_backtesthub_point`] opens another point. A point that
/// failed fails the scan when it is the best, as a failed point always failed the Studio's scan. No cost, `engine`
/// and `fresh`, and its price, as [`spawn_backtesthub_run`].
pub fn spawn_backtesthub_sweep(
    address: HubDial,
    key: Option<HubKeys>,
    spec: StrategySpec,
    slice: DataSlice,
    grid: Vec<(String, Vec<ParamValue>)>,
    engine: StudioRunSettings,
    fresh: bool,
    price: Sender<RunPrice>,
) -> Receiver<Result<ParamscanSummaryWire, RunError>> {
    spawn_outcome(move || {
        let mut client = connect(&address, key.as_ref())?;
        client.set_fresh(fresh);
        // The grid holds a Rhai script's values and costs as axes (`StudioState::held_rows`); the server prices every
        // point itself, by the strategy's commission and slippage params.
        let run = StudioProfileRun::Paramscan(&grid);
        let profile = profile_on(&mut client, &spec, &slice, engine, run)?;
        let search = Request::RunParamscanProfile {
            profile_toml: profile.clone(),
            rank_by: None,
            search: None,
        };
        send_price(&mut client, search, &price);
        let answer =
            client.run_paramscan_profile_answer(&profile, None, None, false).map_err(refused)?;
        let search = match answer {
            ParamscanProfileAnswer::Summary(search) => *search,
            ParamscanProfileAnswer::Whole(_) => {
                return Err(RunError::Data(SEARCH_NOT_SUMMARIZED.to_string()));
            }
        };
        // A row's overrides are its values under the search's names (protocol 10's axes), zipped back.
        let best = match search.rows.first() {
            Some(row) => {
                let overrides = point_overrides(&search.axes, &row.values);
                Some(point_on(&mut client, &profile, &overrides, 0)?)
            }
            None => None,
        };
        Ok(ParamscanSummaryWire::of_profile(search, best, profile))
    })
}

/// Spawn a REMOTE walk-forward validation on a worker thread: the windows and the stitched curve,
/// thinned (a summarized `RunWalkforwardProfile`). `n_splits` windows, each searching `grid` on its training half when
/// it is not empty (the Sweep pane's search), else the fixed walk. `fresh` and its price as [`spawn_backtesthub_run`]'s.
pub fn spawn_backtesthub_walkforward(
    address: HubDial,
    key: Option<HubKeys>,
    spec: StrategySpec,
    slice: DataSlice,
    n_splits: usize,
    grid: Vec<(String, Vec<ParamValue>)>,
    engine: StudioRunSettings,
    fresh: bool,
    price: Sender<RunPrice>,
) -> Receiver<Result<WalkforwardSummaryWire, RunError>> {
    spawn_outcome(move || {
        let mut client = connect(&address, key.as_ref())?;
        client.set_fresh(fresh);
        // As the scan's: the walk's grid holds the script's values as axes, and the server prices every window.
        let run = StudioProfileRun::Walkforward { n_splits, grid: &grid };
        let profile = profile_on(&mut client, &spec, &slice, engine, run)?;
        let walk = Request::RunWalkforwardProfile { profile_toml: profile.clone() };
        send_price(&mut client, walk, &price);
        client.run_walkforward_profile_summary(&profile).map_err(refused)
    })
}

/// A luck test's answer ([`spawn_backtesthub_luck`], and a saved one's report read back): how often a shuffled
/// history did as well as the real one, and every shuffled history's score beside the real one's.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct StudioLuck {
    /// The share of shuffled histories that scored at least the real one: small means the result is not luck.
    pub(crate) p_value: f64,
    /// How many shuffled histories ran.
    pub(crate) permutations: usize,
    /// The real history's score (the test's ranking metric, the Sharpe by default); NaN when not read.
    pub(crate) real_score: f64,
    /// Each shuffled history's score, as the report lists them; a score that is no number is left out.
    pub(crate) scores: Vec<f64>,
}

/// A luck test's report document (`vike_analytics::permutation::PermutationTestReport`'s JSON) as the Studio
/// shows it; `None` when it carries no p-value. Read by key, so a report of an older or newer shape that
/// still names them reads too.
pub(crate) fn luck_of_document(text: &str) -> Option<StudioLuck> {
    let report = serde_json::from_str::<serde_json::Value>(text).ok()?;
    let number = |key: &str| report.get(key).and_then(serde_json::Value::as_f64);
    let scores: Vec<f64> = report
        .get("permuted_scores")
        .and_then(serde_json::Value::as_array)
        .map(|scores| scores.iter().filter_map(serde_json::Value::as_f64).collect())
        .unwrap_or_default();
    let listed = report.get("permuted_scores").and_then(serde_json::Value::as_array);
    Some(StudioLuck {
        p_value: number("p_value")?,
        permutations: listed.map_or(0, Vec::len),
        real_score: number("real_score").unwrap_or(f64::NAN),
        scores,
    })
}

/// Spawn a REMOTE luck test on a worker thread: the profile's permutation test over `permutations` shuffled
/// histories (`BacktesthubClient::run_permutation_profile`). `engine` and its price as [`spawn_backtesthub_run`]'s.
pub(crate) fn spawn_backtesthub_luck(
    address: HubDial,
    key: Option<HubKeys>,
    spec: StrategySpec,
    slice: DataSlice,
    permutations: usize,
    engine: StudioRunSettings,
    price: Sender<RunPrice>,
) -> Receiver<Result<StudioLuck, RunError>> {
    spawn_outcome(move || {
        let mut client = connect(&address, key.as_ref())?;
        let run = StudioProfileRun::Permutation { permutations };
        let profile = profile_on(&mut client, &spec, &slice, engine, run)?;
        send_price(&mut client, Request::RunBacktest(profile.clone()), &price);
        let text = client.run_permutation_profile(&profile).map_err(refused)?;
        luck_of_document(&text).ok_or_else(|| RunError::Data(LUCK_NOT_READ.to_string()))
    })
}

/// [`spawn_backtesthub_luck`]'s words for a report with no p-value in it (the peer's bug).
const LUCK_NOT_READ: &str = "the luck test's report carries no p-value";

/// **`run`'s price in runs, asked before it runs** (`Request::PriceRun`, the research-cloud plan's row 4.7) and sent to
/// the toolbar (`StudioState::run_price`). A server that cannot price it (one older than the verb) sends nothing, and
/// the run goes on: the price is shown, never a gate here.
fn send_price(client: &mut BacktesthubClient, run: Request, price: &Sender<RunPrice>) {
    if let Ok(answer) = client.run_price(&run) {
        // A dropped receiver (the run abandoned) discards it, as every answer of this module is.
        let _ = price.send(answer);
    }
}

/// Spawn the fetch of page `page` of a summarized run's trades (`run`): what the Trades tab shows, two hundred a page.
/// Every held run is ONE run (a scan's point is run as its own profile), so no point is named.
pub(crate) fn spawn_backtesthub_trades_page(
    address: HubDial,
    key: Option<HubKeys>,
    run: String,
    page: usize,
) -> Receiver<Result<TradesPageWire, RunError>> {
    spawn_outcome(move || {
        connect(&address, key.as_ref())?
            .read_trades(&run, None, page, TRADES_PAGE_SIZE)
            .map_err(refused)
    })
}

/// Spawn the run of point `point` of a scan whose profile is `profile`, at its `overrides`, as its own summarized
/// backtest ([`point_on`]): what the Studio shows when the user opens a point other than the best.
pub(crate) fn spawn_backtesthub_point(
    address: HubDial,
    key: Option<HubKeys>,
    profile: String,
    overrides: Vec<(String, ParamValue)>,
    point: usize,
) -> Receiver<StudioRunViewOutcome> {
    spawn_outcome(move || {
        let mut client = connect(&address, key.as_ref())?;
        let summary = point_on(&mut client, &profile, &overrides, point)?;
        Ok(StudioRunView { summary })
    })
}

/// One saved row's outcome from the Saved pane's "Compare all", by row name: the run's SUMMARY, or its
/// [`RunError`] already a sentence, so the pane's `saved_compare_rows` needs no error type.
pub(crate) type StudioSavedCompareOutcome = Vec<(String, Result<RunSummaryWire, String>)>;

/// Spawn "Compare all" on a worker thread: ONE summarized `RunBacktest` per saved row, the very
/// request a Run of that row sends ([`run_backtesthub_slice_summary`]), so a row's numbers in the compare
/// table are the numbers a Run of it shows — priced by the hub, never by an in-process simulator — and its
/// answer is a summary whatever the slice's length (decision 0078's amendment of 2026-11-18). Every row runs
/// under `engine`, the test conditions' capital and funding switch, as a Run does.
pub(crate) fn spawn_backtesthub_compare(
    address: HubDial,
    key: Option<HubKeys>,
    rows: Vec<(String, StrategySpec)>,
    slice: DataSlice,
    engine: StudioRunSettings,
) -> Receiver<StudioSavedCompareOutcome> {
    spawn_outcome(move || {
        compare_each(rows, |spec| {
            run_backtesthub_slice_summary(&address, key.as_ref(), spec, &slice, engine)
        })
    })
}

/// Every row through `run`, in order, a failed row kept as its sentence rather than dropped.
fn compare_each(
    rows: Vec<(String, StrategySpec)>,
    run: impl Fn(&StrategySpec) -> Result<RunSummaryWire, RunError>,
) -> StudioSavedCompareOutcome {
    rows.into_iter().map(|(name, spec)| (name, run(&spec).map_err(|e| e.to_string()))).collect()
}

/// Dial `address`, ship the profile a Run sends, summarized ([`spawn_backtesthub_run`]'s request), and answer the
/// run's summary. The profile carries no cost of its own, and the spec and `engine` exactly as a Run writes them
/// ([`profile_on`]).
///
/// The Saved pane's "Compare all" asked for the WHOLE answer until decision 0078's amendment of 2026-11-18: the
/// compare table ranks by the summary's Sharpe, which is computed over the whole curve on the server.
fn run_backtesthub_slice_summary(
    address: &HubDial,
    key: Option<&HubKeys>,
    spec: &StrategySpec,
    slice: &DataSlice,
    engine: StudioRunSettings,
) -> Result<RunSummaryWire, RunError> {
    let mut client = connect(address, key)?;
    let profile = profile_on(&mut client, spec, slice, engine, StudioProfileRun::Single)?;
    client.run_backtest_summary(&profile).map_err(refused)
}

/// **A backtesthub call's failure as the [`RunError`] the Studio shows** (the strings audit's D1): the call error's
/// words, `error [<id>]: <text>` for a refusal, the id the server's frame carried (as the CLI and MCP show it). No class
/// is read back out of the words; the server's template already names it (`backtest.run.strategy`'s `strategy: …`).
fn refused(error: HubCallError) -> RunError {
    RunError::Data(error.to_string())
}

/// Connect to the backtesthub for a Run, Sweep, Walk-Forward (a Rhai buffer's draft saved first), a strategy file's
/// Save or a Build. A
/// transport fault, a protocol-version mismatch or a refusal becomes a [`RunError::Data`] naming the
/// address, surfaced in the Studio's existing error banner rather than an `unwrap`.
///
/// - **With this PC's device key** (`keys`, decision 0288) — `BacktesthubClient::connect_authed_on` at
///   `Scope::Write` (every `Run*` verb, the Save and the Build are Control-scoped), and ONLY to a server
///   whose pre-auth `Welcome` names the BACKTEST plane. ⚠ The plane is the reason it is this constructor:
///   the same device at `trader` on the datahub's list would open a Write session that carries
///   `Backfill` and `DeleteSeries`, which is exactly what the address regression
///   `crates/vike-desktop/src/main.rs` records (Studio's compute address overwritten with the datahub's)
///   or a hand-typed 7878 in the Backend field would do. Refused there, nothing but the `Hello` has been
///   sent. The server's access list decides the rest: the device must be listed at `backtester`, `trader` or
///   `admin`.
/// - **Without one** — the plain connect, unchanged against a key-less daemon. ⚠ A key-less daemon refuses every
///   strategy-file save, a Rhai buffer's draft included ([`profile_on`]), so there only a file of its folder runs.
///
/// A KEYED backtesthub's refusal is [`device_refusal_message`]: how this PC's device gets on the list.
///
/// `address` is the backtesthub's paired with this PC's `config.hub_proxy` ([`crate::StudioState::backend_dial`],
/// decision 0342); every message names the hub's own address, `address.target`.
fn connect(address: &HubDial, keys: Option<&HubKeys>) -> Result<BacktesthubClient, RunError> {
    let dialled = match keys {
        Some(keys) => {
            BacktesthubClient::connect_authed_on(address, keys, Scope::Write, Plane::Backtest)
        }
        None => BacktesthubClient::connect(address),
    };
    let target = address.target.as_str();
    dialled.map(thin_link).map_err(|e| {
        if matches!(e, HubCallError::AccessDenied(_)) {
            return RunError::Data(device_refusal_message(target, keys.is_some(), &e.to_string()));
        }
        RunError::Data(format!("connect to the backtesthub at {target} failed: {e}"))
    })
}

/// Both dials' body: msgpack in LZ4 toward a backtesthub that speaks msgpack ("JSON only at the edges", 2026-11-19),
/// since the Studio reaches it over the ssh tunnel, a thin link; JSON toward an older one. A reply LZ4 cannot shrink
/// comes back plain.
fn thin_link(mut client: BacktesthubClient) -> BacktesthubClient {
    client.prefer_body(BodyCodec::MsgpackLz4);
    client
}

/// What a keyed backtesthub's refusal of this Studio means — pure, so the sentence an operator reads is
/// unit-tested. Studio signs with this PC's own device key (decision 0288), so the cure is always the
/// server's access list: register the device, or raise its role to `backtester`. Both cures are named as
/// the desktop around Studio offers them (`crates/vike-app-core/src/ui/windows/backend/mod.rs`'s
/// `server_section` and `access_section`, the group `registry::no_device_key` points at), never
/// as a `vike-trader` verb a desktop user does not have. `held` is whether this PC holds a device key at
/// all; `why` is the server's own word. No restart is asked for: the desktop seeds
/// `StudioState::hub_keys` again when a connect makes or changes the key (`StudioState::hub_keys_due`).
fn device_refusal_message(address: &str, held: bool, why: &str) -> String {
    let what = if held {
        format!("refused this PC's device key ({why})")
    } else {
        format!("REQUIRES authentication, and this PC holds no device key ({why})")
    };
    format!(
        "the backtesthub at {address} {what}. Studio's Run, Sweep, Walk-Forward, Save and Build sign \
         with this PC's device key, and the server's access list must hold this device at the role \
         `backtester`, `trader` or `admin`. Register it in Data Manager → Backend → Server: press \
         Connect over ssh or Connect the server on this computer (a guest pastes the owner's invitation \
         and presses Join). A device listed as `reader` is raised by the server's owner in Data Manager \
         → Backend → Access: the person/device, the role `backtester`, Set role."
    )
}

/// **Does the backtest server at `address` answer this PC?** One Read dial ([`connect_observe`]) and a
/// `Ping`, on a worker: the toolbar's server status. `Ok` is "connected", with the features the server
/// advertises (what the panes may offer: the funding switch, a Rhai buffer's parameters) and its strategy
/// catalogue, read over the same dial so the panes hold one per connection: the starters and the indicators a
/// strategy can call THERE, or why not (a server that predates it among them). The outer `Err` is why not
/// connected, in the dial's own words (unreachable, or the server's refusal of this PC's device key).
pub(crate) fn spawn_backtesthub_check(
    address: HubDial,
    keys: Option<HubKeys>,
) -> Receiver<Result<StudioServerCheck, String>> {
    spawn_outcome(move || {
        let mut client = connect_observe(&address, keys.as_ref()).map_err(|e| e.to_string())?;
        client
            .ping()
            .map_err(|e| format!("the backtesthub at {} did not answer: {e}", address.target))?;
        let catalog = client.strategy_catalog().map_err(|e| e.to_string());
        // The role the server's list holds this PC at, as its `AuthOk` said; an older node's stored word reads too.
        let role = client
            .admitted()
            .and_then(|admitted| vike_hub_protocol::access::Role::from_stored(&admitted.role));
        Ok(StudioServerCheck { features: client.features().to_vec(), catalog, role })
    })
}

/// A backtest server that answered [`spawn_backtesthub_check`]: what it advertises, its strategy catalogue or why
/// it gave none, and the role its access list holds this PC at (`None`: a key-less server, or one that says none).
#[derive(Debug)]
pub(crate) struct StudioServerCheck {
    pub(crate) features: Vec<String>,
    pub(crate) catalog: Result<WireStrategyCatalog, String>,
    pub(crate) role: Option<vike_hub_protocol::access::Role>,
}

/// Dial as OBSERVE when a key is present, unauthenticated when it is not.
///
/// ⚠ The unauthenticated arm is not a fallback that hides a problem: a key-LESS backtesthub
/// authenticates nothing and serves the loopback socket (`docs/decisions/0050`), and a KEYED one
/// answers a connect-time error naming the keys. Both are legible.
fn connect_observe(dial: &HubDial, keys: Option<&HubKeys>) -> Result<BacktesthubClient, RunError> {
    BacktesthubClient::connect_with_keys(dial, keys, Scope::Read).map(thin_link).map_err(|e| {
        RunError::Data(format!(
            "connect to the backtesthub {} failed: {e} — the Run* verbs are served by \
             `vike-backend backtesthub --addr` (default {DEFAULT_BACKTEST_ADDRESS}), NOT by the datahub",
            dial.target
        ))
    })
}

// The backtest server's strategy files: the Strategy pane's list, Open and Save, and a Build.
pub(crate) mod strategy_files;
// The backtest server's studies and saved runs: the Research pane is their thin client.
pub(crate) mod studies;
// A saved run read back for its result page, its trades' results, its log and its removal.
pub(crate) mod saved_run;
// The backtest server's strategy SDKs: the SDK source view's list and its file reads (decision 0296).
pub(crate) mod sdk_source;
// A Rhai text checked on the backtest server: the editor's verdict and the Param scan pane's rows.
pub(crate) mod authoring;
// Flow step 2 of the runtime-strategy-file design: a Build's pre-dial refusals.
mod build;

#[cfg(test)]
mod tests;
