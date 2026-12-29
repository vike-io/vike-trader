//! The tools that dial the backtesthub — `run_backtest`, `run_sweep`, `run_walk_forward`,
//! `list_strategies`, and the strategy-authoring four, `validate_strategy`, `discover_params`,
//! `list_templates` and `list_indicators` — and the argument helpers they share.
//!
//! None of them takes `&Server`: each is handed the daemon's dial (its address through this box's
//! `config.hub_proxy`, `vike_client::resolved::hub_dial`), the box's hub keys and the JSON arguments, so the
//! plane a tool dials is visible at its signature (`Server::call_tool` passes `Server::backtest_dial`, never the
//! data server's). Split out of `src/lib.rs` (code-layout phase 2, task 9).
//!
//! Each dials through the one dial `vike-trader` makes too (`vike_backtesthub_client::BacktesthubClient::dial`, its
//! failure the one `RefusalBacktesthubDial::shown` sentence): under this box's device key when it holds one, plain when it holds
//! none, and a verb that compiles client-supplied Rhai (a run, a check) asks for [`Scope::Write`].
//!
//! ⚠ **The authoring four answer FROM THE SERVER** (the owner's "server, not PC" of 2026-11-25): the
//! backtesthub that runs a strategy says whether it compiles, what it declares, what it may start from and
//! call, so a check cannot pass on this box's build and fail on the server's, and a `.rs` file is checked at
//! all. This crate links no Rhai engine. With no backtesthub they answer the dial's refusal, and the `offline`
//! ring, which opens no socket, does not serve them.
//!
//! The three RUN tools and `validate_strategy` (whose `.rs` Build takes as long as a `cargo build`) also take a
//! [`CancelToken`], and that is what lets them leave the event loop's thread: `serve` runs them on a worker
//! (`super::protocol`'s `run_deferred`), and a `notifications/cancelled` closes their daemon socket through the
//! token. The other four are one-frame reads and stay inline.
//!
//! ⚠ **A run called with `background: true` is a JOB of the backtesthub** (decision 0078's amendment of 2026-12-10, the
//! cloud plan's row 4.5): [`start_in_the_background`] submits the request the foreground call sends and answers its
//! `run_id` at once, and [`tool_run_status`] and [`tool_cancel_run`] ask the daemon by that id. Nothing of it is held in
//! this process: the job outlives the session, and any later session reads it by the same id while the daemon holds
//! it. A run's three ways in share ONE body, [`RunCall`]'s: the foreground answer, the submit and the answer read back.
//! Under the `user` ring a foreground run is such a job too, which the call itself polls ([`run_as_job`]).

use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vike_analytics::zero_trade::{DenialDetail, denial_row_sentence};
use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::client::{
    BacktestAnswer, ParamscanProfileAnswer, RefusalBacktesthubDial,
};
use vike_backtesthub_client::job::{JobStateWire, JobWire, QuotaPeriodWire, QuotaWire};
use vike_backtesthub_client::price::REFERENCE;
use vike_backtesthub_client::proto::{Request, SearchSelectionWire, WireStrategyCatalog};
use vike_backtesthub_client::summary::{TRADES_PAGE_SIZE, TRADES_PAGE_SIZE_MAX};
use vike_client::refusals::{
    RefusalClientBackgroundRun, RefusalClientBacktestCall, RefusalClientIndicatorList,
};
use vike_errors::HubKey;
use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::frame::HubDial;
use vike_model::time::epoch_ms_to_utc_timestamp;

use super::cancel::CancelToken;
use super::protocol::{BACKGROUND_TOOLS, CANCELLED_DETAIL};
use super::tool_args::{
    DiscoverParamsArgs, ListIndicatorsArgs, ReadTradesArgs, RunBacktestArgs, RunIdArgs,
    RunSweepArgs, RunWalkForwardArgs, ValidateStrategyArgs, parse_args,
};

/// A run tool's arguments read into its struct `T` ([`parse_args`]), each refusal in the words the
/// tool has always used. `script` and `rank_by` read as absent when they are no text, so they refuse
/// nothing.
pub(super) fn run_args<T: DeserializeOwned>(tool: &str, args: &Value) -> Result<T, String> {
    parse_args(args, |key, got| match key {
        "profile" => no_profile(tool),
        "fresh" | "include_curve" | "price" | "whole" => {
            format!("`{key}` must be true or false, got {got}")
        }
        "background" => RefusalClientBackgroundRun::NotABoolean { got: got.to_string() }.rendered(),
        "optimizer" => format!("{tool}: `optimizer` must be a string, got {got}"),
        // `trials`, `seed` and `euler_depth`: the search TOKENS (`tool_args.rs`'s `search_token`).
        _ => format!("{tool}: `{key}` must be an integer (or its decimal string), got {got}"),
    })
}

/// What a run tool says of a `profile` it cannot read, absent or not text.
fn no_profile(tool: &str) -> String {
    match tool {
        "run_backtest" => "run_backtest requires a `profile` string argument".to_string(),
        _ => format!("{tool} requires a `profile` string argument (a backtest profile TOML)"),
    }
}

/// The cancellable tools' one way to open their daemon connection (the three runs here, and
/// `super::strategy_files`' build): connect, then hand the
/// connection's [`BacktesthubClient::cancel_handle`](vike_hub_protocol::conn::HubConnection::cancel_handle) to `token`, so `notifications/cancelled` can close
/// it while the verb is blocked on the reply. The call's `fresh` argument asks every run fresh
/// ([`BacktesthubClient::set_fresh`]: decision 0078's amendment of 2026-11-20).
///
/// ⚠ A token cancelled BEFORE this point refuses the registration, and the fresh client is dropped
/// here with NOTHING sent — the cancel-before-connect race `super::cancel`'s module doc names. The
/// `Err` text is never shown to the client: a cancelled call gets no response.
pub(super) fn connect_cancellable(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    fresh: Option<bool>,
    token: &CancelToken,
) -> Result<BacktesthubClient, String> {
    let fresh = fresh.unwrap_or(false);
    let mut client = BacktesthubClient::dial(backtest_addr, keys, Scope::Write)
        .map_err(|refusal| refusal.shown())?;
    let waiting = client
        .cancel_handle()
        .map_err(|e| format!("cannot arm the cancel for the backtest daemon connection: {e}"))?;
    let cancel = JobCancel {
        addr: backtest_addr.clone(),
        keys: keys.cloned(),
        job: client.job_in_flight(),
        waiting,
    };
    token
        .register(Box::new(cancel))
        .map_err(|_| "cancelled by the client before the request was sent".to_string())?;
    client.set_fresh(fresh);
    Ok(client)
}

/// **What `notifications/cancelled` does to a daemon tool's run** (decision 0078's amendment of 2026-12-10: a closed
/// connection no longer stops a run on the backtesthub): the job the client waits on is cancelled BY ITS ID, over a
/// connection of its own, then the waiting connection is shut so the tool returns at once. Toward a daemon that
/// predates jobs there is no id, and the shut connection stops the run as it always did.
///
/// shortcut: a cancel that lands between the submit and its answer finds no id yet and only shuts the connection,
/// so that one run goes to its end; close the gap by cancelling the id the submit answers when a user meets it.
struct JobCancel {
    addr: HubDial,
    keys: Option<HubKeys>,
    job: vike_backtesthub_client::client::JobInFlight,
    waiting: vike_hub_protocol::conn::CancelHandle,
}

impl super::cancel::Shutdown for JobCancel {
    fn shutdown(&self) {
        if let Some(job) = self.job.current() {
            cancel_on_a_thread(self.addr.clone(), self.keys.clone(), job);
        }
        self.waiting.shutdown();
    }
}

/// The cancel of a run the `user` ring polls ([`run_as_job`]): no connection is held between polls, so only the job,
/// by its id.
struct JobById {
    addr: HubDial,
    keys: Option<HubKeys>,
    job: String,
}

impl super::cancel::Shutdown for JobById {
    fn shutdown(&self) {
        cancel_on_a_thread(self.addr.clone(), self.keys.clone(), self.job.clone());
    }
}

/// [`cancel_job_now`] on its own thread: a dial must not hold the session's event loop.
fn cancel_on_a_thread(addr: HubDial, keys: Option<HubKeys>, job: String) {
    let spawned = std::thread::Builder::new()
        .name("mcp-job-cancel".into())
        .spawn(move || cancel_job_now(&addr, keys.as_ref(), &job));
    if let Err(e) = spawned {
        eprintln!("vike-mcp: no thread to cancel a cancelled call's job: {e}");
    }
}

/// The daemon cancels `job` (`CancelJob`), over a connection of its own; a failure is said on stderr.
fn cancel_job_now(addr: &HubDial, keys: Option<&HubKeys>, job: &str) {
    let cancelled = BacktesthubClient::dial(addr, keys, Scope::Write)
        .map_err(|refusal| refusal.shown())
        .and_then(|mut client| client.cancel_job(job).map_err(|e| e.to_string()));
    // stderr, never stdout: stdout is this server's protocol.
    if let Err(why) = cancelled {
        eprintln!("vike-mcp: the cancelled call's job {job} was not cancelled: {why}");
    }
}

/// The catalog key a code the backtesthub dialled at `addr` sent renders under (`vike_hub_protocol::conn::hub_key`).
pub(super) fn backtesthub_key(addr: &HubDial) -> HubKey {
    vike_hub_protocol::conn::hub_key(vike_errors::Producer::Backtesthub, &addr.target)
}

/// One run tool's call (`run_backtest`, `run_sweep` or `run_walk_forward`), read and checked before any socket opens:
/// its `fresh`, and what its BODY ([`RunCall::answer`]) sends on a connected client and how the reply is shaped. The
/// foreground call ([`tool_run`]), the background submit ([`start_in_the_background`]) and the answer read back
/// ([`tool_run_status`]) all run this one body.
struct RunCall {
    fresh: Option<bool>,
    /// `price: true`: the body asks the run's estimate in CPU units (`Request::PriceRun`, decision 0330) and runs
    /// nothing.
    price: bool,
    run: Run,
}

/// What a run tool sends, its arguments read.
enum Run {
    /// `whole`: the whole report, not the summary ([`BacktesthubClient::run_backtest_answer`]).
    Backtest {
        profile: String,
        whole: bool,
    },
    Sweep {
        profile: String,
        rank_by: Option<String>,
        search: Option<SearchSelectionWire>,
    },
    WalkForward {
        profile: String,
        include_curve: bool,
    },
}

impl RunCall {
    /// The tool's body on `client`: [`backtest_body`], [`paramscan_body`] or [`walk_forward_body`], its refusals in the
    /// words of the catalog `key` (the backtesthub dialled, [`backtesthub_key`]) picks.
    fn answer(&self, key: HubKey, client: &mut BacktesthubClient) -> Result<Value, String> {
        if self.price {
            return client
                .run_price(&self.request())
                .map(|price| json!(price))
                .map_err(|e| e.to_string());
        }
        match &self.run {
            Run::Backtest { profile, whole } => backtest_body(key, client, profile, *whole),
            Run::Sweep { profile, rank_by, search } => {
                paramscan_body(key, client, profile, rank_by.as_deref(), search.as_ref())
            }
            Run::WalkForward { profile, include_curve } => {
                walk_forward_body(client, profile, *include_curve)
            }
        }
    }

    /// The run the body sends, what a `price: true` call asks the price of.
    fn request(&self) -> Request {
        match &self.run {
            Run::Backtest { profile, .. } => Request::RunBacktest(profile.clone()),
            Run::Sweep { profile, rank_by, search } => Request::RunParamscanProfile {
                profile_toml: profile.clone(),
                rank_by: rank_by.clone(),
                search: search.clone(),
            },
            Run::WalkForward { profile, .. } => {
                Request::RunWalkforwardProfile { profile_toml: profile.clone() }
            }
        }
    }
}

/// `tool`'s [`RunCall`] off its arguments, refused in the tool's own words.
fn run_call(tool: &str, args: &Value) -> Result<RunCall, String> {
    match tool {
        "run_backtest" => {
            let args: RunBacktestArgs = run_args(tool, args)?;
            let price = args.price.unwrap_or(false);
            let profile = shipped_profile(tool, args.profile, args.script)?;
            let run = Run::Backtest { profile, whole: args.whole.unwrap_or(false) };
            Ok(RunCall { fresh: args.fresh, price, run })
        }
        "run_sweep" => {
            let args: RunSweepArgs = run_args(tool, args)?;
            let search = search_from(&args);
            let price = args.price.unwrap_or(false);
            let profile = shipped_profile(tool, args.profile, args.script)?;
            let run = Run::Sweep { profile, rank_by: args.rank_by, search };
            Ok(RunCall { fresh: args.fresh, price, run })
        }
        // The third run tool, `run_walk_forward` (the callers route only the three).
        _ => {
            let args: RunWalkForwardArgs = run_args(tool, args)?;
            let price = args.price.unwrap_or(false);
            let profile = shipped_profile(tool, args.profile, args.script)?;
            let include_curve = args.include_curve.unwrap_or(false);
            let run = Run::WalkForward { profile, include_curve };
            Ok(RunCall { fresh: args.fresh, price, run })
        }
    }
}

/// A run tool in the FOREGROUND: its call, then its body over the cancellable connection ([`connect_cancellable`]);
/// with `as_job` (the `user` ring) a job this call submits and polls ([`run_as_job`]).
pub(super) fn tool_run(
    tool: &str,
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
    token: &CancelToken,
    as_job: bool,
) -> Result<Value, String> {
    let call = run_call(tool, args)?;
    if as_job {
        return run_as_job(&call, backtest_addr, keys, token);
    }
    let mut client = connect_cancellable(backtest_addr, keys, call.fresh, token)?;
    call.answer(backtesthub_key(backtest_addr), &mut client)
}

/// How often a polled run ([`run_as_job`]) asks its job's state.
const POLL_EVERY: Duration = Duration::from_secs(2);
/// How often a polled run's wait between two polls reads its cancel.
const POLL_TICK: Duration = Duration::from_millis(50);
/// How long a polled run's daemon may leave its polls unanswered before the call ends on the last failure.
const POLL_LOST_AFTER: Duration = Duration::from_secs(300);

/// **A run in the `user` ring** (the cloud plan's row 10.2): SUBMITTED as a job on a short connection, its state then
/// asked every [`POLL_EVERY`], each time on a new short connection, and once it ended its answer read back through
/// the tool's own body, so it is exactly the foreground call's. No connection is held for the run (a door's hub slots
/// are held per request, row 10.5), and neither a dropped client nor a restarted door ends it: it is the daemon's
/// job. A poll the daemon did not answer (a dial or a read that failed, a NOT NOW) is asked again, and past
/// [`POLL_LOST_AFTER`] of them the call ends on the last one's failure. `notifications/cancelled` cancels the job by
/// its id ([`JobById`]).
///
/// shortcut: a call that gives up on a lost daemon does not name the job it left running, so `run_status` cannot
/// reach it; name its run id in a typed refusal when a user meets it.
fn run_as_job(
    call: &RunCall,
    addr: &HubDial,
    keys: Option<&HubKeys>,
    token: &CancelToken,
) -> Result<Value, String> {
    if token.is_cancelled() {
        return Err(CANCELLED_DETAIL.to_string());
    }
    let mut client = dial_inline(addr, keys, Scope::Write, super::HUB_READ_WAIT)?;
    client.set_detached().map_err(|e| e.to_string())?;
    client.set_fresh(call.fresh.unwrap_or(false));
    let submitted = client.job_in_flight();
    // Detached, the body's reply check fails on the submit's `Job`, as `start_in_the_background`'s does.
    let answered = call.answer(backtesthub_key(addr), &mut client);
    // The submit's connection closes here: none is held while the job runs.
    drop(client);
    let Some(job) = submitted.current() else {
        return answered;
    };
    let cancel = JobById { addr: addr.clone(), keys: keys.cloned(), job: job.clone() };
    if token.register(Box::new(cancel)).is_err() {
        // The cancel came while the submit was in flight: the job exists, so it is cancelled here.
        cancel_job_now(addr, keys, &job);
        return Err(CANCELLED_DETAIL.to_string());
    }
    let mut lost: Option<Instant> = None;
    loop {
        let next = Instant::now() + POLL_EVERY;
        while Instant::now() < next {
            if token.is_cancelled() {
                return Err(CANCELLED_DETAIL.to_string());
            }
            std::thread::sleep(POLL_TICK);
        }
        match poll_job(addr, keys, &job) {
            Ok((_, JobStateWire::Queued | JobStateWire::Running)) => lost = None,
            Ok((mut client, _)) => {
                client.resume_job(&job);
                return call.answer(backtesthub_key(addr), &mut client);
            }
            Err((again, why)) => {
                let since = lost.get_or_insert_with(Instant::now);
                if !again || since.elapsed() > POLL_LOST_AFTER {
                    return Err(why);
                }
            }
        }
    }
}

/// One poll of a [`run_as_job`]: a new connection and `job`'s state on it. `Err` says whether asking again may be
/// answered (the daemon unreachable, the reply lost, NOT NOW) and why this one was not.
fn poll_job(
    addr: &HubDial,
    keys: Option<&HubKeys>,
    job: &str,
) -> Result<(BacktesthubClient, JobStateWire), (bool, String)> {
    let ask_again = |e: &HubCallError| {
        matches!(
            e,
            HubCallError::NotSent(_)
                | HubCallError::OutcomeUnknown(_)
                | HubCallError::NotNow { .. }
        )
    };
    let mut client = BacktesthubClient::dial(addr, keys, Scope::Write).map_err(|refusal| {
        let again =
            matches!(&refusal, RefusalBacktesthubDial::CannotConnect { e, .. } if ask_again(e));
        (again, refusal.shown())
    })?;
    client.set_reply_timeout(Some(super::HUB_READ_WAIT));
    let wire = client.job_status(job).map_err(|e| (ask_again(&e), e.to_string()))?;
    Ok((client, wire.state))
}

/// **A run tool called with `background: true`**: its call read as the foreground's, its request SUBMITTED as a job on
/// a detached client (`BacktesthubClient::set_detached`) and answered at once as `run_status` answers it, its
/// `run_id` `<tool>:<job id>`. Refused before anything is sent: what the tool refuses, `include_curve`
/// ([`RefusalClientBackgroundRun::CurveInTheForegroundOnly`]), and a daemon that runs no jobs.
pub(super) fn start_in_the_background(
    tool: &str,
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
    reply_wait: std::time::Duration,
) -> Result<Value, String> {
    let call = run_call(tool, args)?;
    if matches!(call.run, Run::WalkForward { include_curve: true, .. }) {
        return Err(RefusalClientBackgroundRun::CurveInTheForegroundOnly.rendered());
    }
    let mut client = dial_inline(backtest_addr, keys, Scope::Write, reply_wait)?;
    client.set_detached().map_err(|e| e.to_string())?;
    client.set_fresh(call.fresh.unwrap_or(false));
    let submitted = client.job_in_flight();
    // Detached, the body's reply check fails on the submit's `Job`: its error means something only when nothing was
    // submitted (a refusal before the write).
    let answered = call.answer(backtesthub_key(backtest_addr), &mut client);
    let Some(job) = submitted.current() else {
        return answered;
    };
    let wire = client.job_status(&job).map_err(|e| e.to_string())?;
    Ok(json!(RunStatusAnswer::of(tool, &wire)))
}

/// `run_status`: the job `run_id` names, as its daemon holds it now; once it ended, its answer read back through the
/// tool's own body on a resumed client (`BacktesthubClient::resume_job`), so it is exactly the foreground call's.
pub(super) fn tool_run_status(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
    reply_wait: std::time::Duration,
) -> Result<Value, String> {
    let (tool, job) = background_run("run_status", args)?;
    let mut client = dial_inline(backtest_addr, keys, Scope::Write, reply_wait)?;
    let wire = client.job_status(&job).map_err(|e| e.to_string())?;
    let mut status = RunStatusAnswer::of(tool, &wire);
    if matches!(wire.state, JobStateWire::Done | JobStateWire::Failed) {
        // The body sends nothing on a resumed client: the profile's place only lets the call read. A job answers
        // what it ran (a `whole: true` run its report), so no argument of the submit is needed here.
        let call = run_call(tool, &json!({ "profile": "" }))?;
        client.resume_job(&job);
        match call.answer(backtesthub_key(backtest_addr), &mut client).and_then(as_a_tree) {
            Ok(answer) => status.answer = Some(answer),
            Err(error) => {
                status.state = "failed";
                status.error = Some(error);
            }
        }
    }
    Ok(json!(status))
}

/// `cancel_run`: the daemon cancels the job `run_id` names (`CancelJob`) and answers it as it stands: `cancelled` for a
/// job still queued, `running` for one that stops only at its next point, or the state it had ended in, which a
/// cancel changes nothing of.
pub(super) fn tool_cancel_run(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
    reply_wait: std::time::Duration,
) -> Result<Value, String> {
    let (tool, job) = background_run("cancel_run", args)?;
    let wire = dial_inline(backtest_addr, keys, Scope::Write, reply_wait)?
        .cancel_job(&job)
        .map_err(|e| e.to_string())?;
    Ok(json!(RunStatusAnswer::of(tool, &wire)))
}

/// The run tool and the job a `run_status` or `cancel_run` call (`asked`) names: its `run_id`, `<tool>:<job id>` as
/// [`start_in_the_background`] answered it. Refused, nothing dialled, when there is none or it is no such id.
fn background_run(asked: &'static str, args: &Value) -> Result<(&'static str, String), String> {
    let run_id = parse_args::<RunIdArgs>(args, |_, _| String::new())
        .ok()
        .and_then(|args| args.run_id)
        .ok_or_else(|| RefusalClientBackgroundRun::NoRunId { tool: asked }.rendered())?;
    let named = run_id.split_once(':').and_then(|(tool, job)| {
        let tool = BACKGROUND_TOOLS.iter().find(|known| **known == tool)?;
        (!job.is_empty()).then(|| (*tool, job.to_string()))
    });
    named.ok_or_else(|| RefusalClientBackgroundRun::NotARunId { run_id }.rendered())
}

/// One background run as its daemon holds it: the answer of a `background: true` call, of `run_status` and of
/// `cancel_run`, their `outputSchema` too.
#[derive(Serialize, JsonSchema)]
pub(super) struct RunStatusAnswer {
    /// `<tool>:<job id>`: what run_status and cancel_run take, in this session or a later one
    run_id: String,
    /// the run tool it runs
    tool: String,
    /// queued | running | finished | failed | cancelled
    state: &'static str,
    /// how long it has run, or ran, by the daemon's clock
    elapsed_ms: u64,
    /// finished: exactly what the tool would have answered in the foreground
    #[serde(skip_serializing_if = "Option::is_none")]
    answer: Option<Value>,
    /// failed: its refusal or failure, in the tool's words
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// the CPU units it has spent so far; once it ended under a tariff, what it was charged
    #[serde(skip_serializing_if = "Option::is_none")]
    units: Option<u64>,
    /// the units its submit estimated it would spend
    #[serde(skip_serializing_if = "Option::is_none")]
    units_estimate: Option<u64>,
    /// the most units it may spend under your tariff: past it it is stopped
    #[serde(skip_serializing_if = "Option::is_none")]
    unit_cap: Option<u64>,
}

impl RunStatusAnswer {
    fn of(tool: &str, job: &JobWire) -> Self {
        let state = match job.state {
            JobStateWire::Queued => "queued",
            JobStateWire::Running => "running",
            JobStateWire::Done => "finished",
            JobStateWire::Failed => "failed",
            JobStateWire::Cancelled => "cancelled",
        };
        Self {
            run_id: format!("{tool}:{}", job.job),
            tool: tool.to_string(),
            state,
            elapsed_ms: job.elapsed_ms,
            answer: None,
            error: None,
            units: job.units,
            units_estimate: job.units_estimate,
            unit_cap: job.unit_cap,
        }
    }
}

/// Run ONE backtest on the remote backtesthub over its `run_backtest` verb: `run_backtest`'s body.
///
/// ⚠ **It answers the run's SUMMARY unless the call says `whole: true`** (decision 0078's amendment of 2026-12-28):
/// `{summary, refused_said?, phases?}`, the summary as its DOCUMENT (the CLI's `--json`: every metric, the thinned
/// curve, the results table without trades), whose `run` names the run [`tool_read_trades`] pages. `whole: true`
/// answers the daemon's report text UNPARSED ([`whole_answer`]). The choice is the client's, the CLI's too
/// ([`BacktesthubClient::run_backtest_answer`]).
///
/// ⚠ **A profile that declares a `[paramscan]` grid is REFUSED, by the daemon.**
/// `crates/vike-backtesthub/src/backtesthub_server/verbs.rs`'s `run_backtest` answers such a profile with
/// an error naming `run_sweep` rather than a single backtest that silently ignored the grid, which
/// is what this tool used to hand an agent as the answer. The refusal is the SERVER's, like every
/// other profile-shape error here (one parser, one error source); the tool description says so,
/// so a model reading `tools/list` reaches for `run_sweep` first.
fn backtest_body(
    key: HubKey,
    client: &mut BacktesthubClient,
    profile_toml: &str,
    whole: bool,
) -> Result<Value, String> {
    let answer = client.run_backtest_answer(profile_toml, whole).map_err(|e| e.to_string())?;
    // Beside the answer and never in it: the job's wall clock of the run's phases (`JobWire::phases`), absent for an
    // answer from a saved run.
    let phases = client.last_run_phases().map(|phases| json!(phases));
    let summary = match answer {
        BacktestAnswer::Summary(summary) => summary,
        BacktestAnswer::Whole(report) => return whole_answer(key, &report, phases),
    };
    let words = |note: &vike_errors::KeptError| Some(vike_errors_table::words_of(key, note));
    let document = summary.to_document(&words);
    let said = refused_said(key, &document.refused, &document.refused_detail);
    let engine =
        document.results.as_ref().and_then(vike_analytics::results::TradingResults::engine_label);
    let mut answer = json!({ "summary": document });
    if let Some(said) = said {
        answer["refused_said"] = said;
    }
    if let Some(engine) = engine {
        answer[vike_analytics::ENGINE_LABEL] = vector_engine(engine);
    }
    if let Some(phases) = phases {
        answer["phases"] = phases;
    }
    Ok(answer)
}

/// The two blocks of a whole report [`whole_answer`] reads; serde skips every other key without building it.
#[derive(Deserialize)]
struct ReportHonesty {
    #[serde(default)]
    honesty: Value,
    #[serde(default)]
    realism: Value,
}

/// `run_backtest`'s answer with `whole: true`: `{"report":<the daemon's text>,"refused_said":…,"engine":…,"phases":…}`,
/// the report put in AS THE DAEMON WROTE IT (no tree of it, no second rendering), as a JSON string, which
/// `crate::protocol`'s `tool_ok` sends as the text alone. Only its honesty block (for `refused_said`) and its realism
/// stamp (for `engine`, [`vector_engine`]) are read; that read is also the check that the text is one JSON value, so
/// the answer joined around it is one too.
pub(super) fn whole_answer(
    key: HubKey,
    report: &str,
    phases: Option<Value>,
) -> Result<Value, String> {
    let ReportHonesty { honesty, realism } = serde_json::from_str(report)
        .map_err(|e| format!("server report was not valid JSON: {e}"))?;
    let engine = vike_analytics::RealismStamp::engine_label_in(&realism).map(vector_engine);
    let mut answer = String::with_capacity(report.len() + 1024);
    answer.push_str("{\"report\":");
    answer.push_str(report);
    let said = [
        ("refused_said", honesty_said(key, &honesty)),
        (vike_analytics::ENGINE_LABEL, engine),
        ("phases", phases),
    ];
    for (name, value) in said {
        if let Some(value) = value {
            answer.push_str(&format!(",{}:{value}", json!(name)));
        }
    }
    answer.push('}');
    Ok(Value::String(answer))
}

/// `engine`, the label of a VECTOR run beside a backtest's summary or report (read off its realism stamp,
/// `vike_analytics::RealismStamp::engine_label_in` / `TradingResults::engine_label`), so an agent need not find
/// `run.engine` among the stamp's keys to say what made the numbers. Absent for an event run. A sweep's and a
/// walk-forward's document carries its own `engine` key.
fn vector_engine(engine: vike_model::run_request::engine::RunEngine) -> Value {
    json!(engine.word())
}

/// A run tool's answer as the tree `run_status` holds (its `answer` is a structured field): a whole report's text
/// ([`whole_answer`]) parsed once, any other answer as it is.
fn as_a_tree(answer: Value) -> Result<Value, String> {
    match answer {
        Value::String(text) => serde_json::from_str(&text).map_err(|e| e.to_string()),
        answer => Ok(answer),
    }
}

/// Beside `holder`'s `report` (a whole sweep's row): `refused_said`, its honesty block's refused rows said
/// ([`refused_said`]). Nothing when it refused none.
pub(super) fn say_refused(key: HubKey, holder: &mut Value) {
    if let Some(said) = honesty_said(key, &holder["report"]["honesty"]) {
        holder["refused_said"] = said;
    }
}

/// [`refused_said`] of a report's `honesty` block, its `denials` and `denial_details`; a block it cannot read refused
/// none.
fn honesty_said(key: HubKey, honesty: &Value) -> Option<Value> {
    let rows: Vec<(String, u64)> =
        serde_json::from_value(honesty["denials"].clone()).unwrap_or_default();
    let details: Vec<DenialDetail> =
        serde_json::from_value(honesty["denial_details"].clone()).unwrap_or_default();
    refused_said(key, &rows, &details)
}

/// `refused_said`, `[[sentence, count]]`: each refused row (a report's honesty block, a summary's `refused`) said as
/// the first order it refused said it (`vike_analytics::zero_trade::denial_row_sentence`, the screens' words through
/// `vike_errors_table::words_of` under `key`), since a row's own label is its refusal's id number (decision 0078's
/// amendment of 2026-12-13). `None` when it refused none.
fn refused_said(key: HubKey, rows: &[(String, u64)], details: &[DenialDetail]) -> Option<Value> {
    let said: Vec<(String, u64)> = rows
        .iter()
        .enumerate()
        .map(|(i, (label, count))| {
            let said = denial_row_sentence(label, details.get(i), |says| {
                Some(vike_errors_table::words_of(key, says))
            });
            (said, *count)
        })
        .collect();
    (!said.is_empty()).then(|| json!(said))
}

/// `read_trades`: page `page` of the trades of the run a `run_backtest` summary names (`summary.run`), `page_size` a
/// page, off a Write dial as `run_status`'s (`Request::ReadTrades` is that scope's read). The daemon holds the size at
/// its bound and answers the asking user's runs alone.
pub(super) fn tool_read_trades(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
    reply_wait: std::time::Duration,
) -> Result<Value, String> {
    let page_refused = |argument, got: &Value| {
        RefusalClientBackgroundRun::PageNotANumber { argument, got: got.to_string() }.rendered()
    };
    let args: ReadTradesArgs = parse_args(args, |key, got| match key {
        "run" => RefusalClientBackgroundRun::NoRun.rendered(),
        "page" => page_refused("page", got),
        _ => page_refused("page_size", got),
    })?;
    let run = args.run.ok_or_else(|| RefusalClientBackgroundRun::NoRun.rendered())?;
    let page_size = args.page_size.unwrap_or(TRADES_PAGE_SIZE);
    let page = dial_inline(backtest_addr, keys, Scope::Write, reply_wait)?
        .read_trades(&run, None, args.page.unwrap_or(0), page_size)
        .map_err(|e| e.to_string())?;
    let trades = page.trades.iter().map(|trade| json!(trade)).collect();
    Ok(json!(ReadTradesAnswer {
        total: page.total,
        page: page.page,
        page_size: page.page_size,
        trades
    }))
}

// `ReadTradesArgs::page_size`'s description says both numbers.
const _: () = assert!(TRADES_PAGE_SIZE == 200 && TRADES_PAGE_SIZE_MAX == 1000);

/// `read_trades`' answer, its `outputSchema` too: `TradesPageWire`'s fields.
#[derive(Serialize, JsonSchema)]
pub(super) struct ReadTradesAnswer {
    /// how many trades the run holds in all
    total: usize,
    /// which page this is, from 0
    page: usize,
    /// the page size it was cut at
    page_size: usize,
    /// the page's trades in close order, each one round trip: entry_price, exit_price, size, pnl (gross),
    /// commissions, entry_timestamp, exit_timestamp (epoch ms), symbol, mae, mfe, is_long
    trades: Vec<Value>,
}

/// List the strategy files of the remote `vike-backend backtesthub --addr` daemon's `strategies/` folder
/// (`Request::ListStrategies`) — each by its path under that folder, the value a profile's
/// `[strategy] file` names, so an agent can discover which strategies exist before authoring a profile. Connects
/// to the backtesthub like `run_backtest`; a connect failure or a server-side error is a clean tool
/// error.
pub(super) fn tool_list_strategies(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    reply_wait: std::time::Duration,
) -> Result<Value, String> {
    let strategies = dial_inline(backtest_addr, keys, Scope::Read, reply_wait)?
        .list_strategies()
        .map_err(|e| e.to_string())?;
    Ok(json!(ListStrategiesAnswer { strategies }))
}

/// `quota`: what the connection's tariff leaves it (`Request::Quota`, the cloud plan's row 4.6), as the daemon counts
/// it for the user the connection works for: a door's session reads its own pass's ledger and no other. Changes
/// nothing; an own install has no quota and answers no tariff.
pub(super) fn tool_quota(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    reply_wait: std::time::Duration,
) -> Result<Value, String> {
    let quota = dial_inline(backtest_addr, keys, Scope::Read, reply_wait)?
        .quota()
        .map_err(|e| e.to_string())?;
    Ok(json!(QuotaAnswer::of(quota)))
}

/// `quota`'s answer, its `outputSchema` too: flat, so each field carries its own description; every tariff field is
/// absent with the tariff.
#[derive(Serialize, JsonSchema)]
pub(super) struct QuotaAnswer {
    /// the user the backtest daemon counts the units for: this session's own
    user: String,
    /// the tariff's name; absent: no quota here (an own install), and none of the fields below
    #[serde(skip_serializing_if = "Option::is_none")]
    tariff: Option<String>,
    /// the CPU units left now (1 unit = 1 CPU-second of the server, measured per run); a run estimated at more than
    /// this minus units_in_use is refused until the next credit
    #[serde(skip_serializing_if = "Option::is_none")]
    units_left: Option<u64>,
    /// the units your running jobs have spent so far, charged when each ends
    #[serde(skip_serializing_if = "Option::is_none")]
    units_in_use: Option<u64>,
    /// day (credited at 00:00 UTC, replacing what was left) | month (credited monthly, added to what was left)
    #[serde(skip_serializing_if = "Option::is_none")]
    period: Option<&'static str>,
    /// the units each credit brings
    #[serde(skip_serializing_if = "Option::is_none")]
    units_per_credit: Option<u64>,
    /// when the next units are credited, UTC
    #[serde(skip_serializing_if = "Option::is_none")]
    next_credit: Option<String>,
    /// how many of your jobs run at once; the rest wait in the queue
    #[serde(skip_serializing_if = "Option::is_none")]
    at_once: Option<u32>,
    /// the most units one job may spend: past it the job is stopped, backtest.job.unit_cap
    #[serde(skip_serializing_if = "Option::is_none")]
    cap: Option<u64>,
    /// what typical runs spend, in units, measured on the server
    #[serde(skip_serializing_if = "Option::is_none")]
    reference: Option<Vec<ReferenceLine>>,
}

/// One row of `quota`'s `reference`: an example run and what it spends.
#[derive(Serialize, JsonSchema)]
pub(super) struct ReferenceLine {
    /// the example run
    example: &'static str,
    /// the fewest units it spends
    units_min: u64,
    /// the most units it spends
    units_max: u64,
}

impl QuotaAnswer {
    pub(super) fn of(quota: QuotaWire) -> Self {
        let left = quota.tariff.as_ref();
        let reference = || {
            REFERENCE
                .iter()
                .map(|row| ReferenceLine {
                    example: row.example.words(),
                    units_min: row.units_min,
                    units_max: row.units_max,
                })
                .collect()
        };
        Self {
            user: quota.user,
            units_left: left.map(|t| t.units_left),
            units_in_use: left.map(|t| t.units_in_use),
            period: left.map(|t| match t.period {
                QuotaPeriodWire::Day => "day",
                QuotaPeriodWire::Month => "month",
            }),
            units_per_credit: left.map(|t| t.units_per_credit),
            next_credit: left.map(|t| epoch_ms_to_utc_timestamp(t.next_credit_ms)),
            at_once: left.map(|t| t.at_once),
            cap: left.map(|t| t.cap),
            reference: left.map(|_| reference()),
            tariff: quota.tariff.map(|t| t.name),
        }
    }
}

/// An inline tool's dial: its reply waits `reply_wait`, not the verb's default, because the loop's thread waits with it.
fn dial_inline(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    scope: Scope,
    reply_wait: std::time::Duration,
) -> Result<BacktesthubClient, String> {
    let mut client =
        BacktesthubClient::dial(backtest_addr, keys, scope).map_err(|refusal| refusal.shown())?;
    client.set_reply_timeout(Some(reply_wait));
    Ok(client)
}

/// The `script` a check tool takes, read into its struct `T`: absent or no text is the one refusal; another
/// argument of the wrong type is refused by its own name.
fn script_arg<T: DeserializeOwned>(tool: &str, args: &Value) -> Result<T, String> {
    parse_args(args, |key, got| match key {
        "strategy" => format!("{tool}: `strategy` must be a path string, got {got}"),
        _ => no_script(tool),
    })
}

/// What a check tool says of a `script` it cannot read, absent or not text.
fn no_script(tool: &str) -> String {
    format!("{tool} requires a `script` string argument")
}

/// `validate_strategy`: the SERVER's check of `script`. Rhai (no `strategy`, or a `.rhai` path) is compiled and
/// its top level run once by the backtesthub, as a mount does (`Request::CheckRhai`), and a `.rhai` path is then judged
/// as that file by the run's own header and params checks (the request's `file`); any other `strategy` path is
/// BUILT there as that file (`Request::BuildStrategyFile`, the Studio's Build), so a `.rs` file passes or fails as
/// the server's builder says. A bad script is an `ok: false` ANSWER, the server's words (a Build's with its id),
/// never a tool error: the agent reads the error and fixes the script. A call the server did not answer (no
/// daemon, a link that died, one too old for the verb) is the tool error.
pub(super) fn tool_validate_strategy(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
    token: &CancelToken,
) -> Result<Value, String> {
    let tool = "validate_strategy";
    let args: ValidateStrategyArgs = script_arg(tool, args)?;
    let script = args.script.ok_or_else(|| no_script(tool))?;
    let mut client = connect_cancellable(backtest_addr, keys, None, token)?;
    let file = args.strategy.filter(|file| !file.trim().is_empty());
    let error = match file.as_deref() {
        // Only the daemon's answer is the verdict: a link that died mid-Build, or a daemon too old for it, is the
        // tool error.
        Some(file) if !file.ends_with(".rhai") => client
            .build_strategy_file(file, &script, None)
            .map_err(|e| e.to_string())?
            .err()
            .map(|refused| refused.text),
        // A `.rhai` path is also judged as that FILE a run reads (its header, every knob declared), refused in the
        // run's words under its id; with none, the compile alone.
        // shortcut: the answer carries the words only; the rows (`CheckRefused::diagnostics`) would need an
        // outputSchema change and its regenerated fixtures, worth it when an MCP client underlines.
        rhai_file => {
            let checked = match rhai_file {
                Some(file) => client.check_rhai_file(&script, file),
                None => client.check_rhai(&script),
            };
            checked.map_err(|e| e.to_string())?.err().map(|refused| refused.text)
        }
    };
    Ok(json!(ValidateStrategyAnswer { ok: error.is_none(), error }))
}

/// `validate_strategy`'s answer, its `outputSchema` too.
#[derive(Serialize, JsonSchema)]
pub(super) struct ValidateStrategyAnswer {
    /// true: the server compiled the script and ran its top level (Rhai), or built the file (.rs)
    ok: bool,
    /// why it did not, in the server's words
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// `discover_params`: the `param(name, default)` knobs the SERVER's check of `script` read off its top level
/// (`Request::CheckRhai`), in declaration order; a script that does not compile there is a tool error.
pub(super) fn tool_discover_params(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
    reply_wait: std::time::Duration,
) -> Result<Value, String> {
    let tool = "discover_params";
    let args: DiscoverParamsArgs = script_arg(tool, args)?;
    let script = args.script.ok_or_else(|| no_script(tool))?;
    let mut client = dial_inline(backtest_addr, keys, Scope::Write, reply_wait)?;
    let params = client
        .check_rhai(&script)
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("rhai compile error: {e}"))?;
    let params: Vec<Value> = params
        .into_iter()
        .map(|(name, default)| json!({ "name": name, "default": default }))
        .collect();
    Ok(json!(DiscoverParamsAnswer { params }))
}

/// `discover_params`' answer, its `outputSchema` too.
#[derive(Serialize, JsonSchema)]
pub(super) struct DiscoverParamsAnswer {
    /// the top level's param() knobs, each {name, default}, in declaration order
    params: Vec<Value>,
}

/// The server's strategy catalogue (`Request::StrategyCatalog`), what the two listing tools read.
fn catalog(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    reply_wait: std::time::Duration,
) -> Result<WireStrategyCatalog, String> {
    dial_inline(backtest_addr, keys, Scope::Read, reply_wait)?
        .strategy_catalog()
        .map_err(|e| e.to_string())
}

/// `list_templates`: the server's starter Rhai strategies, as `{name, code}` rows. Each is parameterized via
/// `param()` so it drops straight into `run_sweep`; `crates/vike-backtesthub/tests/templates_execute.rs` holds
/// that every one TRADES through the real run pipeline, because an agent COPIES this list and a script whose
/// every call sits inside `fn on_bar()` compiles perfectly while failing on every bar.
pub(super) fn tool_list_templates(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    reply_wait: std::time::Duration,
) -> Result<Value, String> {
    let templates: Vec<Value> = catalog(backtest_addr, keys, reply_wait)?
        .templates
        .into_iter()
        .map(|(name, code)| json!({ "name": name, "code": code }))
        .collect();
    Ok(json!(ListTemplatesAnswer { templates }))
}

/// `list_templates`' answer, its `outputSchema` too.
#[derive(Serialize, JsonSchema)]
pub(super) struct ListTemplatesAnswer {
    /// the starter strategies, each {name, code}
    templates: Vec<Value>,
}

/// `list_indicators`: the indicators a Rhai strategy can call on the SERVER, narrowed here from its catalogue.
/// The rows are `vike_rhai::indicator_rows`', the ones `vike-trader indicators --json` prints: the HOST-BOUND set,
/// never the whole registry, because a script calling a name the host does not bind hits a function-not-found
/// error every bar and self-disables, so a roster that over-advertises hands an agent a strategy that looks
/// mounted and never trades.
///
/// # ⚠ TIERED, because this roster is long
///
/// The bound set was three names when this tool was written and is the near-whole catalog now, so one full
/// answer would be tens of kilobytes inside an agent's context, most of it about indicators it will not use. So
/// the DEFAULT is the compact roster (name + category, the two fields that make a list navigable) beside the
/// user's own in full, and detail is pulled per `name` (the user's own searched FIRST: callable by the same
/// spelling as a built-in) or per `category` (a user indicator has none). The `tools/list` DESCRIPTION names none
/// of the set (`tools_spec`), because that text ships in every session whether the tool is called or not. A miss
/// is an [`RefusalClientIndicatorList`], the one `vike-trader indicators` gives for the same miss.
pub(super) fn tool_list_indicators(
    backtest_addr: &HubDial,
    keys: Option<&HubKeys>,
    args: &Value,
    reply_wait: std::time::Duration,
) -> Result<Value, String> {
    // Both read as absent when they are no text, so the parse refuses nothing.
    let args: ListIndicatorsArgs = parse_args(args, |_, _| String::new())?;
    let name = args.name.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let category = args.category.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let catalog = catalog(backtest_addr, keys, reply_wait)?;
    let named = |rows: &[Value], name: &str| rows.iter().find(|row| row["name"] == name).cloned();
    if let Some(name) = name {
        if let Some(user) = named(&catalog.user_indicators, name) {
            return Ok(ListIndicatorsAnswer::of(Vec::new(), vec![user], None));
        }
        if let Some(row) = named(&catalog.indicators, name) {
            return Ok(ListIndicatorsAnswer::of(vec![row], Vec::new(), None));
        }
        let why = catalog.held_back.iter().find(|(held, _)| held == name).map(|(_, why)| why);
        return Err(RefusalClientIndicatorList::missed(name, why.map(String::as_str)).rendered());
    }
    let category_of = |row: &Value| row["category"].as_str().unwrap_or_default().to_string();
    if let Some(category) = category {
        let family: Vec<Value> = catalog
            .indicators
            .iter()
            .filter(|row| category_of(row).eq_ignore_ascii_case(category))
            .cloned()
            .collect();
        if family.is_empty() {
            let mut known: Vec<String> = catalog.indicators.iter().map(category_of).collect();
            known.sort_unstable();
            known.dedup();
            let (category, known) = (category.to_string(), known.join(", "));
            return Err(RefusalClientIndicatorList::NoSuchCategory { category, known }.rendered());
        }
        return Ok(ListIndicatorsAnswer::of(family, Vec::new(), None));
    }
    let roster: Vec<Value> = catalog
        .indicators
        .iter()
        .map(|row| json!({ "name": row["name"], "category": row["category"] }))
        .collect();
    Ok(ListIndicatorsAnswer::of(roster, catalog.user_indicators, Some(ROSTER_NOTE)))
}

/// `list_indicators`' answer, its `outputSchema` too.
#[derive(Serialize, JsonSchema)]
pub(super) struct ListIndicatorsAnswer {
    /// how many rows the two lists hold
    count: usize,
    /// the host-bound indicators: the compact roster, or the ones `name` or `category` asked for in full
    indicators: Vec<Value>,
    /// your own, in full, from your home's indicators folder (users/local/indicators on a single-person install)
    user_indicators: Vec<Value>,
    /// the compact roster's: how to ask for more
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'static str>,
}

impl ListIndicatorsAnswer {
    fn of(
        indicators: Vec<Value>,
        user_indicators: Vec<Value>,
        note: Option<&'static str>,
    ) -> Value {
        let count = indicators.len() + user_indicators.len();
        json!(Self { count, indicators, user_indicators, note })
    }
}

/// The compact roster's `note`.
const ROSTER_NOTE: &str = "the callable roster, compact, and your own (`user_indicators`, in full, from your home's indicators folder: users/local/indicators on a single-person install). Call again with `name` for one indicator in full (its parameters with their defaults, and the value it returns) or with `category` for a whole built-in family. A name absent from both lists is NOT callable: rhai resolves a function name when the line runs, so a script naming it compiles and then fails on every bar until the strategy switches itself off. `name` on such a name answers with the reason it is held back.";

/// `list_strategies`' answer, its `outputSchema` too.
#[derive(Serialize, JsonSchema)]
pub(super) struct ListStrategiesAnswer {
    /// each file's path under the daemon's strategies/ folder: what a profile's [strategy] file names
    strategies: Vec<String>,
}

/// The profile TOML a run tool ships: the required `profile` string, as TEXT — the run tools ship it
/// verbatim, exactly like the subcommands, so the SERVER's `BacktestProfile::from_toml_str` is the only
/// profile parser.
///
/// ⚠ A `script` is REFUSED first, before any socket: a strategy is a FILE the profile names by
/// `[strategy] file`, and the inline source this argument injected as `[strategy.params].src` was dropped
/// unread by the run, which then went ahead on the file and said nothing
/// (`vike_client::refusals::RefusalClientBacktestCall`).
fn shipped_profile(
    tool: &str,
    profile: Option<String>,
    script: Option<Value>,
) -> Result<String, String> {
    if script.is_some() {
        let argument = "the `script` argument";
        return Err(RefusalClientBacktestCall::ScriptUnsupported { argument }.rendered());
    }
    profile.ok_or_else(|| no_profile(tool))
}

/// The search SELECTION a tool call asks for, or `None` when it asks for none.
///
/// The four values cross the wire as tokens (the numbers a model sent rendered, by `tool_args.rs`'s
/// `search_token`) and are judged ONCE, by
/// `vike_backtest::search::select` on the server — including the ownership rule (`trials`
/// belongs to tpe, `euler_depth` to euler, `seed` to tpe and genetic). ⚠ That module's refusals name
/// the CLI FLAG rather than this tool's argument (`--trials is a tpe or genetic flag`), which is the
/// accepted cost of one spelling for two surfaces; the schema below names the flag beside each
/// argument so a model can connect the two.
pub(super) fn search_from(args: &RunSweepArgs) -> Option<SearchSelectionWire> {
    let search = SearchSelectionWire {
        optimizer: args.optimizer.clone(),
        euler_depth: args.euler_depth.clone(),
        trials: args.trials.clone(),
        seed: args.seed.clone(),
    };
    (!search.is_empty()).then_some(search)
}

/// Run a remote parameter-grid search on the remote `vike-backend backtesthub --addr` daemon — the
/// absorbed `vike-mcp` `run_sweep`, gone remote: EXACTLY the request `vike-trader backtest` builds for
/// a profile carrying a `[sweep]` table (the SAME profile TOML over the SAME `run_paramscan_profile`
/// wire verb), so the tool and the human command can never drift. The optional `rank_by` argument
/// names the server-side metric.
///
/// ⚠ **The TOOL keeps its name while the human VERB was deleted, and that is ruling 13's own
/// split.** `vike-trader sweep` is retired (`crates/vike-trader/src/lib.rs`'s `RETIRED_COMMANDS`) because a second verb is a
/// second word for one operation; `RunSweep` is the PROTOCOL, not the prompt, and the ruling says
/// outright that the wire verb keeps its own name. Nothing here routed through that subcommand —
/// this dials the daemon directly — so the deletion changes no behaviour on this surface.
///
/// NOTE the trade this shares with `run_backtest`: shipping the TOML verbatim means a profile-SHAPE
/// error (no `[paramscan]` table, bad range, unknown strategy) now surfaces from the SERVER rather
/// than before the connect. One parser, one error source.
///
/// ⚠ **The tool names its own METHOD since stage 7, and before that every agent was a grid-search
/// user.** `optimizer`/`trials`/`seed`/`euler_depth` cross as the TOKENS a model sent (rendered
/// from JSON numbers by `tool_args.rs`'s `search_token`) and are judged ONCE, server-side, by
/// `vike_backtest::search::select` — including the ownership rule, so a `trials` under
/// `optimizer: "euler"` is refused BY NAME rather than discarded. An agent talking to a daemon that
/// does not advertise `vike_backtesthub_client::proto::FEATURE_SEARCH_METHOD` is told so by name, with nothing
/// sent, rather than handed a grid it did not ask for.
///
/// `run_sweep`'s body; its arguments were read before the connect ([`run_call`]): an argument this boundary cannot
/// read is a bad CALL, not a bad daemon, and it costs no socket.
fn paramscan_body(
    key: HubKey,
    client: &mut BacktesthubClient,
    profile_toml: &str,
    rank_by: Option<&str>,
    search: Option<&SearchSelectionWire>,
) -> Result<Value, String> {
    // ⚠ The SUMMARIZED search where the daemon has it (decision 0078's amendment of 2026-11-19): every point's
    // overrides and metric table under the whole report's own keys, and `saved_run`, the run that keeps each point
    // whole; a daemon without it answers the whole report, as before (the client's one fallback, `vike-trader`'s too).
    // The summary answers as its DOCUMENT (backtesthub protocol 10: the wire's ids in the screens' words), the JSON an
    // agent always read.
    match client
        .run_paramscan_profile_answer(profile_toml, rank_by, search, false)
        .map_err(|e| e.to_string())?
    {
        ParamscanProfileAnswer::Summary(summary) => {
            let words =
                |note: &vike_errors::KeptError| Some(vike_errors_table::words_of(key, note));
            let document = summary.to_document(&words);
            Ok(json!({ "sweep": document }))
        }
        ParamscanProfileAnswer::Whole(report_json) => {
            let mut report: Value = serde_json::from_str(&report_json)
                .map_err(|e| format!("server sweep report was not valid JSON: {e}"))?;
            // A summarized point carries no refused rows; a whole row's report does.
            if let Some(rows) = report.get_mut("rows").and_then(Value::as_array_mut) {
                rows.iter_mut().for_each(|row| say_refused(key, row));
            }
            Ok(json!({ "sweep": report }))
        }
    }
}

/// Run a remote out-of-sample walk-forward on the remote `vike-backend backtesthub --addr` daemon — the absorbed `vike-mcp`
/// `run_walk_forward`, gone remote: the SAME request the `walkforward` subcommand builds (the
/// profile TOML over the `run_walkforward_profile` wire verb).
///
/// The WHOLE protocol rides in the profile's `[walkforward]` table — the split count, and since the
/// optimizing driver landed, whether each window re-searches its own training half (`search`), the
/// training shape (`mode`) and how a window scores its candidates (`rank_by`). This function
/// therefore gains no argument and needs none: `crates/vike-backtesthub/src/backtesthub_server/verbs.rs`'s
/// `run_walkforward_profile` reads that table and picks the driver, so a tool argument here would
/// be a second place to say it and a second thing for an agent to get wrong.
///
/// ⚠ The consequence for the ADVERTISED description (`tools_spec` below), which is what a model
/// actually reads: the default — `n_splits` alone — is still the FIXED-parameter stability walk, so
/// the description has to say both what this can do and what it did not do, or a model reports an
/// optimization it never ran. The answer distinguishes them: only a window that searched carries
/// `chosen_params`.
///
/// `run_walk_forward`'s body.
fn walk_forward_body(
    client: &mut BacktesthubClient,
    profile_toml: &str,
    include_curve: bool,
) -> Result<Value, String> {
    let report_json = client.run_walkforward_profile(profile_toml).map_err(|e| e.to_string())?;
    let report: Value = serde_json::from_str(&report_json)
        .map_err(|e| format!("server walk-forward report was not valid JSON: {e}"))?;
    Ok(bounded_walkforward(report, include_curve))
}

/// The walk-forward answer an agent reads: the daemon's report, its stitched `equity_curve` (one point a bar,
/// nearly all of the text) left out unless the call asked for it, as `run_sweep` answers no curve (decision
/// 0078's amendments of 2026-11-19 and 2026-11-24). Every other key of the report stays.
pub(super) fn bounded_walkforward(mut report: Value, include_curve: bool) -> Value {
    if !include_curve && let Some(fields) = report.as_object_mut() {
        fields.remove("equity_curve");
    }
    json!({ "walkforward": report })
}
