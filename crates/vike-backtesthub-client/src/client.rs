//! The blocking backtesthub client: a [`HubConnection`] that speaks the [`crate::proto`] request/response
//! protocol. The `Run*` family (`run_backtest`, `run_paramscan_profile`, `run_study`,
//! `run_walkforward_profile`), the strategy roster
//! (`list_strategies`), the server's studies
//! and saved runs (`list_studies`, `list_runs`, `read_run_artifact`) and its strategy SDKs' source
//! (`list_sdks`, `read_sdk_file`).
//!
//! Connecting, authenticating and bounding a reply are [`HubConnection`]'s, shared with the datahub's client
//! (`crates/vike-hub-protocol/src/conn.rs`'s module doc carries each rule). [`BacktesthubClient`] derefs to
//! it, so `features`, `set_reply_timeout`, `cancel_handle`, `is_usable`, `requires_auth` and
//! `authenticated_scope` are called on the client itself.
//!
//! Every capability check here refuses BEFORE the write, sending nothing
//! (`docs/decisions/0112-an-additive-verb-is-negotiated-by-a-feature-string-never-by-a-version-bump.md`).

use std::io;
use std::ops::{Deref, DerefMut};
use std::time::Duration;

use vike_hub_protocol::auth::{BACKTESTHUB_DOMAIN, HubKeys, Scope};
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::conn::HubConnection;
use vike_hub_protocol::features::FEATURE_WIRE_MSGPACK;
use vike_hub_protocol::frame::{BodyCodec, HubAddress, HubDial};
use vike_hub_protocol::plane::Plane;

use vike_hub_protocol::progress::{PROGRESS_STALL_FLOOR, stall_bound};

use crate::home_files::{HomeFileAnswer, HomeFileRequest};
use crate::job::{JobWire, RunPhasesWire};
use crate::proto::{
    FEATURE_BUILD_STRATEGY_FILE, FEATURE_MIGRATE_STRATEGY_FILE, FEATURE_PARAMSCAN_PROFILE_SUMMARY,
    FEATURE_RHAI_AUTHORING, FEATURE_RUN_CURVE, FEATURE_RUN_FILES, FEATURE_RUN_FROM_SAVED,
    FEATURE_RUN_SUMMARY, FEATURE_SDK_SOURCE, FEATURE_SEARCH_METHOD, FEATURE_STRATEGY_FILES,
    FEATURE_STRATEGY_SDK, FEATURE_STUDY, FEATURE_STUDY_FILES, PROTO_VERSION, Request, Response,
    SearchSelectionWire, StudyRunRequestWire, WireMigratedStrategyFile, WireStrategyCatalog,
    WireStrategyFile, may_answer_from_saved, reply_wait, request_kind,
};
use crate::proto::{
    FEATURE_HOME_FILES, FEATURE_JOBS, FEATURE_QUOTA, FEATURE_RUN_PRICE, FEATURE_RUN_READS, is_run,
};
use crate::refusals::{CheckRefused, call_error, check_refused};
use crate::report::ReportWire;
use crate::sdk_source::{WireSdkFile, WireSdkListing};
use crate::study::{
    WirePrunableRuns, WireRunArtifact, WireRunList, WireRunPage, WireRunTagged, WireStudyListing,
    WireStudyReport,
};
use crate::summary::{
    CURVE_PAGE_SIZE_MAX, CurvePageWire, ParamscanProfileSummaryWire, ParamscanRowsPageWire,
    RunSummaryWire, TradesPageWire, WalkforwardSummaryWire,
};

/// A connected backtesthub client: a [`HubConnection`] speaking this protocol. Drop it to close the
/// connection.
#[derive(Debug)]
pub struct BacktesthubClient {
    conn: HubConnection,
    /// Every run this client sends is asked FRESH ([`Self::set_fresh`]).
    fresh: bool,
    /// The job a run of this client is waiting on ([`Self::job_in_flight`]).
    job: JobInFlight,
    /// Every run is submitted and not waited for ([`Self::set_detached`]).
    detached: bool,
    /// The job the next run reads its answer from instead of submitting ([`Self::resume_job`]).
    resumed: Option<String>,
    /// The last run's submit answer ([`Self::last_submit`]), boxed: the client is moved around whole.
    submitted: Option<Box<JobWire>>,
    /// The job whose answer the last run read ([`Self::last_run_phases`]).
    answered: Option<String>,
}

/// **The job a client's run is waiting on**, shared with another thread (decision 0078's amendment of 2026-12-10): a
/// closed connection no longer stops a run, so a caller that must stop one (`vike-mcp`'s `notifications/cancelled`)
/// reads the id here and sends `CancelJob` on a connection of its own ([`BacktesthubClient::cancel_job`]).
#[derive(Debug, Clone, Default)]
pub struct JobInFlight(std::sync::Arc<std::sync::Mutex<Option<String>>>);

impl JobInFlight {
    /// The job's id, between its submit and its answer; `None` otherwise (nothing submitted yet, or answered).
    #[must_use]
    pub fn current(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn set(&self, job: Option<String>) {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = job;
    }
}

impl Deref for BacktesthubClient {
    type Target = HubConnection;

    fn deref(&self) -> &HubConnection {
        &self.conn
    }
}

impl DerefMut for BacktesthubClient {
    fn deref_mut(&mut self) -> &mut HubConnection {
        &mut self.conn
    }
}

/// What a profile's parameter search answered ([`BacktesthubClient::run_paramscan_profile_answer`]).
#[derive(Debug)]
pub enum ParamscanProfileAnswer {
    /// The SUMMARIZED search, every page of its rows read.
    Summary(Box<ParamscanProfileSummaryWire>),
    /// The whole report's JSON text: asked whole, from a daemon without the summary, or a data plan.
    Whole(String),
}

/// What a single backtest answered ([`BacktesthubClient::run_backtest_answer`]).
#[derive(Debug)]
pub enum BacktestAnswer {
    /// The SUMMARIZED run: its trades and whole curve stay on the daemon, read by `read_trades` and `read_curve`.
    Summary(Box<RunSummaryWire>),
    /// The whole report's JSON text, exactly as the daemon sent it: asked whole, or a data plan.
    Whole(String),
}

/// `why` a page of a summarized search was lost, with where the search itself is: it FINISHED, and the run the daemon
/// saved holds every point whole (a page is lost when the daemon dropped the search from memory, for newer runs).
/// Its id and its kind are kept: the words grow by the saved run's sentence, the same words a person read before.
fn with_the_saved_run(why: HubCallError, summary: &ParamscanProfileSummaryWire) -> HubCallError {
    let more = |why: &dyn std::fmt::Display| match summary.saved_run.as_str() {
        "" => format!("{why} (the search finished; the daemon saved no run of it)"),
        id => format!(
            "{why}. The search finished: its whole report, every point, is the saved run {id} \
             (`vike-trader backtest show {id}`)"
        ),
    };
    match why {
        HubCallError::Refused { id, text, error } => {
            HubCallError::Refused { id, text: more(&text), error }
        }
        HubCallError::NotNow { id, text, error } => {
            HubCallError::NotNow { id, text: more(&text), error }
        }
        HubCallError::NotOffered { feature, text } => {
            HubCallError::NotOffered { feature, text: more(&text) }
        }
        other => HubCallError::Protocol(more(&other).into()),
    }
}

/// A verb the daemon does not advertise (`feature`), refused HERE with nothing sent: `text` is what a person reads.
fn not_offered(feature: &str, text: String) -> HubCallError {
    HubCallError::NotOffered { feature: feature.to_string(), text }
}

/// A reply other than the `expected` one, as the call error a caller decides on: an older server's `Error` words a
/// `Refused` with no id, anything else the peer's desync.
fn unexpected(expected: &str, reply: Response) -> HubCallError {
    match reply {
        Response::Error(text) => HubCallError::Refused { id: None, text, error: None },
        // not-a-refusal: a reply to another verb is the peer's bug, nobody's input
        other => HubCallError::Protocol(
            format!("protocol desync: expected {expected}, got {}", response_kind(&other)).into(),
        ),
    }
}

/// A whole report's document, the JSON text the verb answered before protocol 10 ([`ReportWire::whole_text`]). A
/// report of a kind that has none (a study's, sent to a run verb) is the peer's bug.
fn whole_text(report: &ReportWire) -> Result<String, HubCallError> {
    // not-a-refusal: a reply no document can be made of is the peer's bug, nobody's input
    report.whole_text().map_err(|e| HubCallError::Protocol(format!("protocol desync: {e}").into()))
}

/// The variant NAME of a response (no payload), its wire tag, for protocol-desync error messages, so we
/// never stringify a whole (possibly large) `RunResult` payload just to report "unexpected variant".
fn response_kind(r: &Response) -> &'static str {
    match r {
        Response::Pong => "Pong",
        Response::Report(_) => "Report",
        Response::RunResult(_) => "RunResult",
        Response::WalkforwardResult(_) => "WalkforwardResult",
        Response::ParamscanReport(_) => "ParamscanReport",
        Response::WalkforwardReport(_) => "WalkforwardReport",
        Response::CombinatorialWalkforwardReport(_) => "CombinatorialWalkforwardReport",
        Response::PermutationReport(_) => "PermutationReport",
        Response::StudyReport(_) => "StudyReport",
        Response::Error(_) => "Error",
        Response::Strategies(_) => "Strategies",
        Response::StrategyFiles(_) => "StrategyFiles",
        Response::StrategyFileText { .. } => "StrategyFileText",
        Response::StrategyFileSaved { .. } => "StrategyFileSaved",
        Response::StrategyFileBuilt { .. } => "StrategyFileBuilt",
        Response::StrategyFileMigrated(_) => "StrategyFileMigrated",
        Response::RunSummary(_) => "RunSummary",
        Response::WalkforwardSummary(_) => "WalkforwardSummary",
        Response::TradesPage(_) => "TradesPage",
        Response::ParamscanProfileSummary(_) => "ParamscanProfileSummary",
        Response::ParamscanRows(_) => "ParamscanRows",
        Response::CurvePage(_) => "CurvePage",
        Response::Studies(_) => "Studies",
        Response::Runs(_) => "Runs",
        Response::RunArtifact(_) => "RunArtifact",
        Response::Sdks(_) => "Sdks",
        Response::SdkFile(_) => "SdkFile",
        Response::RhaiChecked { .. } => "RhaiChecked",
        Response::StrategyCatalog(_) => "StrategyCatalog",
        Response::Status(_) => "Status",
        Response::Refused(_) => "Refused",
        Response::Job(_) => "Job",
        Response::Progress(_) => "Progress",
        Response::RunTagged(_) => "RunTagged",
        Response::PrunableRuns(_) => "PrunableRuns",
        Response::Quota(_) => "Quota",
        Response::RunPrice(_) => "RunPrice",
        Response::HomeFile(_) => "HomeFile",
    }
}

vike_errors::error_enum! {
    /// A Rhai authoring read ([`BacktesthubClient::check_rhai`], [`BacktesthubClient::strategy_catalog`]) of a
    /// backtest server that does not advertise [`FEATURE_RHAI_AUTHORING`]: it predates them, and nothing was sent.
    #[derive(Debug)]
    pub enum RefusalBacktesthubAuthoring with ids RefusalBacktesthubAuthoringId {
        Unserved { address: String } => "backtest.rhai_authoring.unserved":
            "the backtest server at {address} does not advertise `rhai_authoring` (it predates the strategy \
             checks on the server): deploy the server. Nothing was sent.",
    }
}

vike_errors::error_enum! {
    /// A [`BacktesthubClient::migrate_strategy_file`] this client refused: a backtest server that does not advertise
    /// [`FEATURE_MIGRATE_STRATEGY_FILE`] (it predates the server's migrate, and nothing was sent), or an answer of
    /// another shape.
    #[derive(Debug)]
    pub enum RefusalBacktesthubMigrateCall with ids RefusalBacktesthubMigrateCallId {
        Unserved { advertised: String } => "backtest.migrate.unserved":
            "this backtest daemon does not advertise `migrate_strategy_file` (advertised: {advertised}) — nothing \
             was sent. It is older than the server's migrate: run a newer `vike-backend backtesthub --addr`.",
        Desync { got: &'static str } => "backtest.migrate.protocol_desync":
            "protocol desync: expected StrategyFileMigrated, got {got}",
    }
}

vike_errors::error_enum! {
    /// A [`BacktesthubClient::dial`] that reached no backtesthub: ONE sentence for `vike-trader` and `vike-mcp`
    /// (decision 0252: neither links the other), naming the invocation that serves this plane. Its id is the one
    /// `vike-trader`'s flag reference published first.
    #[derive(Debug)]
    pub enum RefusalBacktesthubDial with ids RefusalBacktesthubDialId {
        /// The dial or its handshake failed; `e` is what the call DID, the door's exit rung decides on it.
        CannotConnect { addr: String, e: HubCallError } => "cli.backtest.addr.cannot_connect":
            "cannot connect to the backtest daemon at {addr}: {e} (start it with `vike-backend backtesthub --addr`)",
    }
}

impl RefusalBacktesthubDial {
    /// What a door shows, under ONE id: a door's refusal of this box keeps its own (`hub.access.denied`, the
    /// daemon answered, so "start it" would mislead); any other failure is this refusal, rendered.
    #[must_use]
    pub fn shown(&self) -> String {
        match self {
            RefusalBacktesthubDial::CannotConnect {
                addr,
                e: e @ HubCallError::AccessDenied(_),
            } => {
                format!("the backtest daemon at {addr} refused this box: {e}")
            }
            RefusalBacktesthubDial::CannotConnect { .. } => self.rendered(),
        }
    }
}

impl BacktesthubClient {
    /// [`HubConnection::connect`], speaking [`PROTO_VERSION`]. Against a KEYED server this fails HERE, with an
    /// actionable message; use [`connect_authed`](Self::connect_authed) for those.
    pub fn connect<A: HubAddress>(addr: A) -> Result<Self, HubCallError> {
        Ok(Self::negotiated(HubConnection::connect(addr, Plane::Backtest, PROTO_VERSION)?))
    }

    /// A freshly handshaken connection as this plane's client: msgpack toward a daemon that advertises
    /// [`FEATURE_WIRE_MSGPACK`], JSON toward an older one ([`prefer_body`](Self::prefer_body)).
    fn negotiated(conn: HubConnection) -> Self {
        let mut client = Self {
            conn,
            fresh: false,
            job: JobInFlight::default(),
            submitted: None,
            detached: false,
            resumed: None,
            answered: None,
        };
        client.prefer_body(BodyCodec::Msgpack);
        client
    }

    /// **Choose the body every later request is written in**, and so every reply (the daemon answers in the
    /// request's codec): `wanted` when the daemon advertises [`FEATURE_WIRE_MSGPACK`], JSON when it does not (an
    /// older daemon reads only JSON). Every constructor asks [`BodyCodec::Msgpack`]; a client on a THIN link
    /// (the desktop over its ssh tunnel) asks [`BodyCodec::MsgpackLz4`], and a caller may ask
    /// [`BodyCodec::Json`] back. Answers the codec now in force. Nothing is sent.
    pub fn prefer_body(&mut self, wanted: BodyCodec) -> BodyCodec {
        let served = self.conn.features().iter().any(|f| f == FEATURE_WIRE_MSGPACK);
        self.conn.set_body_codec(if served { wanted } else { BodyCodec::Json });
        self.conn.body_codec()
    }

    /// [`HubConnection::connect_authed`], speaking [`PROTO_VERSION`]. ⚠ A KEY-LESS server is a successful
    /// unauthenticated connect, not an error; a caller that must be sure it authenticated checks
    /// `authenticated_scope`.
    pub fn connect_authed<A: HubAddress>(
        addr: A,
        keys: &HubKeys,
        scope: Scope,
    ) -> Result<Self, HubCallError> {
        Ok(Self::negotiated(HubConnection::connect_authed(
            addr,
            keys,
            scope,
            BACKTESTHUB_DOMAIN,
            PROTO_VERSION,
        )?))
    }

    /// [`HubConnection::connect_authed_on`], speaking [`PROTO_VERSION`]: refused before the first byte of
    /// `Auth` unless the `Welcome` names `plane`. One device key is on both daemons' access list, so the
    /// guard names a dial to the wrong port before anything is signed (the signature itself, under
    /// [`BACKTESTHUB_DOMAIN`], would be refused by the data daemon).
    pub fn connect_authed_on<A: HubAddress>(
        addr: A,
        keys: &HubKeys,
        scope: Scope,
        plane: Plane,
    ) -> Result<Self, HubCallError> {
        Ok(Self::negotiated(HubConnection::connect_authed_on(
            addr,
            keys,
            scope,
            plane,
            BACKTESTHUB_DOMAIN,
            PROTO_VERSION,
        )?))
    }

    /// [`HubConnection::connect_with_keys`], speaking [`PROTO_VERSION`]: `connect_authed` under `scope` when
    /// `keys` is `Some`, plain `connect` when it is `None`. ⚠ UNGUARDED on the plane: a caller holding a
    /// key for ONE plane dials [`connect_authed_on`](Self::connect_authed_on) instead.
    pub fn connect_with_keys<A: HubAddress>(
        addr: A,
        keys: Option<&HubKeys>,
        scope: Scope,
    ) -> Result<Self, HubCallError> {
        Ok(Self::negotiated(HubConnection::connect_with_keys(
            addr,
            keys,
            scope,
            BACKTESTHUB_DOMAIN,
            PROTO_VERSION,
        )?))
    }

    /// **The one dial `vike-trader` and `vike-mcp` make for a backtesthub verb**: [`connect_with_keys`](Self::connect_with_keys)
    /// at `addr` (directly, or through this box's one SOCKS5 port, decision 0342) under `scope` (a run COMPILES
    /// client-supplied Rhai, so [`Scope::Write`]; a roster read [`Scope::Read`]), a failure as
    /// [`RefusalBacktesthubDial::CannotConnect`] naming the hub.
    pub fn dial(
        addr: &HubDial,
        keys: Option<&HubKeys>,
        scope: Scope,
    ) -> Result<Self, RefusalBacktesthubDial> {
        Self::connect_with_keys(addr, keys, scope)
            .map_err(|e| RefusalBacktesthubDial::CannotConnect { addr: addr.target.clone(), e })
    }

    /// The idle reply bound a verb arms for `request` on this client before writing it: the caller's
    /// `set_reply_timeout` value, else the per-verb default ([`crate::proto::reply_wait`]'s class).
    pub fn reply_timeout_for(&self, request: &Request) -> Option<Duration> {
        self.conn.reply_bound(reply_wait(request).default_bound())
    }

    /// **Ask every later run FRESH** (decision 0078's amendment of 2026-11-20): a backtesthub that advertises
    /// [`FEATURE_RUN_FROM_SAVED`] answers a run identical to one it saved from that saved run; `fresh` makes it run each
    /// one again (a measurement, or a strategy known to answer otherwise each time), wrapping it in
    /// [`Request::Fresh`]. Toward an older backtesthub nothing is wrapped: it answers no run from a saved one. Off by
    /// default; nothing is sent.
    pub fn set_fresh(&mut self, fresh: bool) {
        self.fresh = fresh;
    }

    /// **The ONE post-handshake exchange of this protocol**: [`HubConnection::exchange_frame`] under the verb's
    /// wire tag and its [`crate::proto::reply_wait`] class. Every positional verb goes through here; a run goes
    /// in [`Request::Fresh`] when [`Self::set_fresh`] asked for it and the backtesthub reads it.
    ///
    /// ⚠ **A run toward a daemon that runs jobs is SUBMITTED, then waited for** (decision 0078's amendment of
    /// 2026-12-10, [`FEATURE_JOBS`]): [`Self::submit_job`], then [`Self::job_result`] over its progress frames, so a
    /// link that dies does not stop the run, and the job's id is [`Self::job_in_flight`]'s meanwhile. Every `run_*`
    /// verb answers as it always did. A refusal FRAME is the shared call error under its id
    /// ([`crate::refusals::call_error`]: `NotNow` or `Refused`).
    fn exchange(&mut self, request: &Request) -> Result<Response, HubCallError> {
        let served = |client: &Self, word: &str| client.features().iter().any(|f| f == word);
        let fresh;
        let request =
            if self.fresh && may_answer_from_saved(request) && served(self, FEATURE_RUN_FROM_SAVED)
            {
                fresh = Request::Fresh(Box::new(request.clone()));
                &fresh
            } else {
                request
            };
        if is_run(request) && served(self, FEATURE_JOBS) {
            return self.run_as_job(request);
        }
        self.exchange_one(request)
    }

    /// One request, one reply, a refusal frame as the shared call error ([`crate::refusals::call_error`]).
    fn exchange_one(&mut self, request: &Request) -> Result<Response, HubCallError> {
        match self.reply_to(request)? {
            Response::Refused(refusal) => Err(call_error(refusal)),
            reply => Ok(reply),
        }
    }

    /// One request, one reply, a refusal frame AS IT CAME: for a verb whose frame says more than the call error keeps
    /// (a refused Build's rows, [`Self::build_strategy_file`]).
    fn reply_to(&mut self, request: &Request) -> Result<Response, HubCallError> {
        self.conn.exchange_frame(
            request_kind(request),
            reply_wait(request).default_bound(),
            request,
        )
    }

    /// A run submitted as a job and its answer waited for, the job's id held in [`Self::job_in_flight`] meanwhile. A
    /// [`Self::resume_job`] reads that job's answer instead of submitting; a [`Self::set_detached`] client answers the
    /// submit's [`Response::Job`] and leaves the id in [`Self::job_in_flight`].
    fn run_as_job(&mut self, run: &Request) -> Result<Response, HubCallError> {
        let job = match self.resumed.take() {
            Some(job) => job,
            None => {
                let job = self.submit_job(run.clone())?;
                self.submitted = Some(Box::new(job.clone()));
                if self.detached {
                    self.job.set(Some(job.job.clone()));
                    return Ok(Response::Job(job));
                }
                job.job
            }
        };
        self.job.set(Some(job.clone()));
        let answer = self.job_result(&job);
        self.job.set(None);
        self.answered = Some(job);
        answer
    }

    /// The job a `run_*` verb of this client is waiting on, readable from another thread (a cancel that sends
    /// [`Self::cancel_job`] on a connection of its own, as `vike-mcp`'s does): an id only between its submit and its
    /// answer.
    #[must_use]
    pub fn job_in_flight(&self) -> JobInFlight {
        self.job.clone()
    }

    /// **The last run's submit answer** (`None` before any run was submitted): under a tariff its estimate and cap
    /// (`JobWire::units_estimate`, `JobWire::unit_cap`, decision 0330), so a caller says «≈ N units» and reads what was
    /// charged from the job's final [`Self::job_status`] with no extra call before the run.
    #[must_use]
    pub fn last_submit(&self) -> Option<&JobWire> {
        self.submitted.as_deref()
    }

    /// **How long the phases of the last run whose answer this client read took** (`JobWire::phases`): that job's
    /// state, asked once more. `None` for a run that was no job, one that ran no single backtest or answered from a
    /// saved run, and a state that could not be read: the run's answer stands without it.
    pub fn last_run_phases(&mut self) -> Option<RunPhasesWire> {
        let job = self.answered.clone()?;
        self.job_status(&job).ok()?.phases
    }

    /// The jobs' verbs are refused LOCALLY, nothing sent, by a daemon that does not advertise [`FEATURE_JOBS`].
    fn refuse_unserved_jobs(&self) -> Result<(), HubCallError> {
        if self.features().iter().any(|f| f == FEATURE_JOBS) {
            return Ok(());
        }
        Err(HubCallError::NotOffered {
            feature: FEATURE_JOBS.to_string(),
            text: crate::refusals::RefusalBacktesthub::JobsUnserved.rendered(),
        })
    }

    /// **Submit `run` as a JOB** ([`Request::SubmitJob`]): its id and state at once, while it runs with no connection
    /// held (decision 0078's amendment of 2026-12-10). The same request of this user already running answers that
    /// job (`attached`): a submit whose answer was lost (`OutcomeUnknown`) is safe to send again.
    pub fn submit_job(&mut self, run: Request) -> Result<JobWire, HubCallError> {
        self.refuse_unserved_jobs()?;
        self.job_reply(&Request::SubmitJob(Box::new(run)))
    }

    /// A job's state by its id ([`Request::JobStatus`]).
    pub fn job_status(&mut self, job: &str) -> Result<JobWire, HubCallError> {
        self.refuse_unserved_jobs()?;
        self.job_reply(&Request::JobStatus { job: job.to_string() })
    }

    /// Cancel a job by its id ([`Request::CancelJob`]): its state now. Its run stops at its next point, series load
    /// or window.
    pub fn cancel_job(&mut self, job: &str) -> Result<JobWire, HubCallError> {
        self.refuse_unserved_jobs()?;
        self.job_reply(&Request::CancelJob { job: job.to_string() })
    }

    /// **A job's answer by its id** ([`Request::JobResult`]): the very answer its run verb gives, read after the
    /// progress frames the daemon sends until then, each bounding the wait for the next by its promise
    /// (`vike_hub_protocol::progress::stall_bound`). A refusal answer (the job was cancelled, its id unknown) is the
    /// shared call error; so is a failed run's refusal.
    pub fn job_result(&mut self, job: &str) -> Result<Response, HubCallError> {
        self.refuse_unserved_jobs()?;
        let mut reply = self.exchange_one(&Request::JobResult { job: job.to_string() })?;
        while let Response::Progress(progress) = reply {
            let bound = stall_bound(PROGRESS_STALL_FLOOR, progress.next_in_ms);
            reply = match self.conn.read_next_frame("JobResult", bound)? {
                Response::Refused(refusal) => return Err(call_error(refusal)),
                next => next,
            };
        }
        Ok(reply)
    }

    /// A job verb's [`Response::Job`].
    fn job_reply(&mut self, request: &Request) -> Result<JobWire, HubCallError> {
        match self.exchange_one(request)? {
            Response::Job(job) => Ok(job),
            Response::Error(text) => Err(HubCallError::Refused { id: None, text, error: None }),
            other => {
                let (asked, got) = (request_kind(request), response_kind(&other));
                // not-a-refusal: a reply to another verb is the peer's bug, nobody's input
                Err(HubCallError::Protocol(
                    format!("protocol desync: expected Job to {asked}, got {got}").into(),
                ))
            }
        }
    }

    /// **Submit every later run and wait for none** (`vike-mcp`'s `background: true`): a run is submitted as a job and
    /// answered its [`Response::Job`], its id left in [`Self::job_in_flight`], so the `run_*` verb that sent it fails
    /// its reply check while the job runs on with no connection held. Refused, nothing changed and nothing sent, by a
    /// daemon that does not advertise [`FEATURE_JOBS`]: it would run the request on this connection.
    pub fn set_detached(&mut self) -> Result<(), HubCallError> {
        self.refuse_unserved_jobs()?;
        self.detached = true;
        Ok(())
    }

    /// **Read the job `job`'s answer at the next run** instead of submitting one ([`Self::job_result`]): the `run_*`
    /// verb that submitted the job, called again, shapes that answer exactly as it shaped its own (a search's rows
    /// paged in). Nothing of its request is sent, so its arguments decide only which reply it expects.
    pub fn resume_job(&mut self, job: &str) {
        self.resumed = Some(job.to_string());
    }

    /// Liveness probe: send [`Request::Ping`] and assert the server answers [`Response::Pong`].
    /// A non-`Pong` reply is an [`io::ErrorKind::InvalidData`] protocol error.
    pub fn ping(&mut self) -> io::Result<()> {
        match self.exchange(&Request::Ping)? {
            Response::Pong => Ok(()),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("expected Pong, got {}", response_kind(&other)),
            )),
        }
    }

    /// Ship a backtest profile (its TOML text) to the server, run it there, and return the report
    /// as JSON text — its document ([`ReportWire::whole_text`]), the same JSON the `backtest --json` bin emits,
    /// which `serde_json::from_str::<TradingResults>` parses.
    ///
    /// A transport failure, the daemon's refusal (its id kept) and a reply of another verb all surface as the ONE
    /// [`HubCallError`], so a caller has a single place to handle "no report".
    pub fn run_backtest(&mut self, profile_toml: &str) -> Result<String, HubCallError> {
        let request = Request::RunBacktest(profile_toml.to_string());
        match self.exchange(&request)? {
            Response::Report(report) => whole_text(&report),
            other => Err(unexpected("Report", other)),
        }
    }

    /// Page `page` of a summarized run's trades ([`Request::ReadTrades`]), `page_size` a page. `run`
    /// and `point` are the summary's own. Refused LOCALLY, nothing sent, by a daemon that does not advertise
    /// [`FEATURE_RUN_SUMMARY`].
    pub fn read_trades(
        &mut self,
        run: &str,
        point: Option<usize>,
        page: usize,
        page_size: usize,
    ) -> Result<TradesPageWire, HubCallError> {
        self.refuse_unadvertised_run_summary()?;
        let request = Request::ReadTrades { run: run.to_string(), point, page, page_size };
        match self.exchange(&request)? {
            Response::TradesPage(page) => Ok(page),
            other => Err(unexpected("TradesPage", other)),
        }
    }

    /// [`run_backtest`](Self::run_backtest), answered as its SUMMARY ([`Request::Summarized`] around
    /// [`Request::RunBacktest`], decision 0078's amendment of 2026-11-18): the summarizer a Studio Run
    /// gets, the trades and the whole equity curve held on the daemon for
    /// [`read_trades`](Self::read_trades) and [`read_curve`](Self::read_curve). Refused LOCALLY, nothing
    /// sent, by a daemon that does not advertise [`FEATURE_RUN_CURVE`]; errors otherwise as
    /// `run_backtest`'s. A profile that asks for its data plan has no run to summarize: send it whole.
    pub fn run_backtest_summary(
        &mut self,
        profile_toml: &str,
    ) -> Result<RunSummaryWire, HubCallError> {
        self.refuse_unadvertised_run_curve()?;
        let run = Request::RunBacktest(profile_toml.to_string());
        match self.exchange(&Request::Summarized(Box::new(run)))? {
            Response::RunSummary(summary) => Ok(*summary),
            other => Err(unexpected("RunSummary", other)),
        }
    }

    /// **A single backtest, SUMMARIZED unless asked whole** (decision 0078's amendments of 2026-11-18 and 2026-12-28):
    /// THE ONE CHOICE both doors make (`vike-trader backtest run`, the MCP `run_backtest`). `whole`, or a profile that
    /// asks for its data plan ([`asks_for_a_plan`](crate::data_plan::asks_for_a_plan): no run to summarize), sends the
    /// plain verb and answers [`run_backtest`](Self::run_backtest)'s report text, untouched; anything else is
    /// [`run_backtest_summary`](Self::run_backtest_summary)'s request, refused LOCALLY by a daemon without
    /// [`FEATURE_RUN_CURVE`]. A job read back (`resume_job`) answers what it ran: a whole job's report is `Whole`.
    pub fn run_backtest_answer(
        &mut self,
        profile_toml: &str,
        whole: bool,
    ) -> Result<BacktestAnswer, HubCallError> {
        if whole || crate::data_plan::asks_for_a_plan(profile_toml) {
            return self.run_backtest(profile_toml).map(BacktestAnswer::Whole);
        }
        self.refuse_unadvertised_run_curve()?;
        let run = Request::RunBacktest(profile_toml.to_string());
        match self.exchange(&Request::Summarized(Box::new(run)))? {
            Response::RunSummary(summary) => Ok(BacktestAnswer::Summary(summary)),
            Response::Report(report) => whole_text(&report).map(BacktestAnswer::Whole),
            other => Err(unexpected("RunSummary", other)),
        }
    }

    /// Page `page` of a summarized single run's WHOLE equity curve ([`Request::ReadCurve`]),
    /// `page_size` steps a page. `run` is the summary's [`RunSummaryWire::run`], the id of the run the
    /// daemon saved (read from its memory or from that run). Refused LOCALLY,
    /// nothing sent, by a daemon that does not advertise [`FEATURE_RUN_CURVE`].
    pub fn read_curve(
        &mut self,
        run: &str,
        page: usize,
        page_size: usize,
    ) -> Result<CurvePageWire, HubCallError> {
        self.refuse_unadvertised_run_curve()?;
        let request = Request::ReadCurve { run: run.to_string(), page, page_size };
        match self.exchange(&request)? {
            Response::CurvePage(page) => Ok(page),
            other => Err(unexpected("CurvePage", other)),
        }
    }

    /// A summarized single run's WHOLE equity curve, `(equity, timestamp)`, read page by page with
    /// [`read_curve`](Self::read_curve) at [`CURVE_PAGE_SIZE_MAX`] steps a page: no frame carries the
    /// whole curve, so a run of any length reads back, bit for bit. Refused as `read_curve` is.
    pub fn read_whole_curve(&mut self, run: &str) -> Result<(Vec<f64>, Vec<i64>), HubCallError> {
        let (mut equity, mut timestamp) = (Vec::new(), Vec::new());
        for page in 0.. {
            let part = self.read_curve(run, page, CURVE_PAGE_SIZE_MAX)?;
            if part.equity.is_empty() && equity.len() < part.total {
                // not-a-refusal: a page the peer said it holds came back empty, the peer's bug
                return Err(HubCallError::Protocol(
                    format!(
                        "run {run}'s curve page {page} came back empty at step {} of {}",
                        equity.len(),
                        part.total
                    )
                    .into(),
                ));
            }
            equity.extend(part.equity);
            timestamp.extend(part.timestamp);
            if equity.len() >= part.total {
                break;
            }
        }
        Ok((equity, timestamp))
    }

    /// The whole curve's one local refusal: a daemon that does not advertise [`FEATURE_RUN_CURVE`]
    /// holds no run's whole curve and summarizes no `RunBacktest`.
    fn refuse_unadvertised_run_curve(&self) -> Result<(), HubCallError> {
        if self.features().iter().any(|f| f == FEATURE_RUN_CURVE) {
            return Ok(());
        }
        let text = format!(
            "this backtesthub does not advertise `{FEATURE_RUN_CURVE}` (advertised: {:?}) — nothing \
             was sent. It is older than this client, which asks for a backtest's summary and reads its \
             whole equity curve in pages: deploy the backtesthub of this client's release, or ask \
             for the whole answer (`vike-trader backtest run --whole`, the MCP `whole: true`).",
            self.features()
        );
        Err(not_offered(FEATURE_RUN_CURVE, text))
    }

    /// The held runs' one local refusal: a daemon that does not advertise [`FEATURE_RUN_SUMMARY`] is older than
    /// this desktop, which ships with its backtesthub.
    fn refuse_unadvertised_run_summary(&self) -> Result<(), HubCallError> {
        if self.features().iter().any(|f| f == FEATURE_RUN_SUMMARY) {
            return Ok(());
        }
        let text = format!(
            "this backtesthub does not advertise `{FEATURE_RUN_SUMMARY}` (advertised: {:?}) — nothing \
             was sent. It is older than this desktop, which asks for a run's summary and pages its \
             trades: the desktop and the backtesthub ship together, so deploy the backtesthub of this \
             desktop's release (or run the desktop of the server's).",
            self.features()
        );
        Err(not_offered(FEATURE_RUN_SUMMARY, text))
    }

    /// Ship a profile (its TOML text) to be run as a PARAMETER SWEEP over its own `[sweep]` table
    /// and return the RANKED report as JSON text — the sweep sibling of
    /// [`run_backtest`](Self::run_backtest).
    ///
    /// `rank_by` names the server-side ranking (`"sharpe"` / `"return"` / `"max_dd"` / `"equity"` or any
    /// metric id of the catalog, case-insensitive, or `"multi"` — the composite objective); `None` = the
    /// `sharpe` default.
    /// Rows come back ALREADY ordered best-first, each carrying its own `TradingResults`, so a
    /// caller renders server-computed stats rather than re-implementing a metric.
    ///
    /// `search` names WHICH METHOD walks the grid, and that method's own knobs, as the TOKENS the
    /// operator typed — see [`crate::proto::SearchSelectionWire`] for why they are strings rather than typed
    /// scalars (one parser, `vike_backtest::search::select`, on whichever side runs).
    ///
    /// ⚠ **A selector an older daemon would silently DOWNGRADE is refused here, WITHOUT SENDING.**
    /// [`Request`] has no `deny_unknown_fields`, so a daemon predating the field drops it, runs the
    /// exhaustive grid and answers a normal report — there is no reply to inspect. The refusal
    /// names [`crate::proto::FEATURE_SEARCH_METHOD`]. An ordinary grid search — no selector, or an
    /// explicit `grid` — is SENT unchanged to every peer.
    ///
    /// It carries the WHOLE profile, so every run section applies — the `fee` schedule included —
    /// and a LEAN server serves it too. Errors as [`run_backtest`](Self::run_backtest)'s.
    pub fn run_paramscan_profile(
        &mut self,
        profile_toml: &str,
        rank_by: Option<&str>,
        search: Option<&SearchSelectionWire>,
    ) -> Result<String, HubCallError> {
        let request = self.paramscan_profile_request(profile_toml, rank_by, search)?;
        match self.exchange(&request)? {
            Response::ParamscanReport(report) => whole_text(&report),
            other => Err(unexpected("SweepReport", other)),
        }
    }

    /// [`run_paramscan_profile`](Self::run_paramscan_profile)'s request, or its refusal before the write.
    fn paramscan_profile_request(
        &self,
        profile_toml: &str,
        rank_by: Option<&str>,
        search: Option<&SearchSelectionWire>,
    ) -> Result<Request, HubCallError> {
        // ⚠ THE REFUSAL IS BEFORE THE WRITE (`run_paramscan_profile`'s doc). `rank_by == "multi"` joins it
        // for a different reason: an old daemon resolves that string through `RankMetric::from_str_ci`,
        // whose four arms have no `multi`, and answers an error naming a set this client offers
        // five of.
        let needs_capability = search.is_some_and(SearchSelectionWire::needs_capability)
            || rank_by.is_some_and(|r| r.eq_ignore_ascii_case("multi"));
        if needs_capability && !self.features().iter().any(|f| f == FEATURE_SEARCH_METHOD) {
            let text = format!(
                "backtest daemon does not advertise `{FEATURE_SEARCH_METHOD}` (advertised: {:?}) \
                 — nothing was sent. A search METHOD (--optimizer/--euler-depth/--trials/--seed) \
                 and --rank-by multi need a newer `vike-backend backtesthub --addr`; this verb is \
                 capability-negotiated, not version-gated. An older daemon would DROP the field, \
                 run the exhaustive grid and report success, which is the silent downgrade this \
                 refusal exists to prevent — upgrade the daemon, or drop the flag to search the \
                 grid on the server.",
                self.features()
            );
            return Err(not_offered(FEATURE_SEARCH_METHOD, text));
        }
        Ok(Request::RunParamscanProfile {
            profile_toml: profile_toml.to_string(),
            rank_by: rank_by.map(str::to_string),
            // An EMPTY selector serializes as `None`: an ordinary grid search's frame is
            // byte-identical to one from before the field existed.
            search: search.filter(|s| !s.is_empty()).cloned(),
        })
    }

    /// **A profile's parameter search, SUMMARIZED where the daemon can summarize it** (decision 0078's amendment of
    /// 2026-11-19): [`Request::Summarized`] around [`run_paramscan_profile`](Self::run_paramscan_profile)'s request,
    /// toward a daemon that advertises [`FEATURE_PARAMSCAN_PROFILE_SUMMARY`], answered by each point's overrides and
    /// metric table and every page after the first read here ([`read_paramscan_rows`](Self::read_paramscan_rows)),
    /// so no frame carries more than one page however many points the search has; the whole report stays in the
    /// run the daemon saved ([`ParamscanProfileSummaryWire::saved_run`]).
    ///
    /// THE ONE FALLBACK, both doors' (`vike-trader backtest run`, the MCP `run_sweep`): `whole`, or a daemon that does
    /// not advertise the summary, sends the plain verb and answers its whole report as before; so does a profile that
    /// asks for its data plan, which the daemon answers as it does alone. Refusals and errors as
    /// `run_paramscan_profile`'s.
    pub fn run_paramscan_profile_answer(
        &mut self,
        profile_toml: &str,
        rank_by: Option<&str>,
        search: Option<&SearchSelectionWire>,
        whole: bool,
    ) -> Result<ParamscanProfileAnswer, HubCallError> {
        if whole || !self.features().iter().any(|f| f == FEATURE_PARAMSCAN_PROFILE_SUMMARY) {
            return self
                .run_paramscan_profile(profile_toml, rank_by, search)
                .map(ParamscanProfileAnswer::Whole);
        }
        let plain = self.paramscan_profile_request(profile_toml, rank_by, search)?;
        let mut summary = match self.exchange(&Request::Summarized(Box::new(plain)))? {
            Response::ParamscanProfileSummary(summary) => summary,
            Response::Report(plan) => return whole_text(&plan).map(ParamscanProfileAnswer::Whole),
            other => return Err(unexpected("ParamscanProfileSummary", other)),
        };
        // A page the peer holds that came back empty or naming other axes is the peer's bug.
        let desync = |why: String| HubCallError::Protocol(why.into());
        for page in 1.. {
            if summary.rows.len() >= summary.total {
                break;
            }
            let part = self
                .read_paramscan_rows(&summary.run, page, summary.page_size)
                .map_err(|why| with_the_saved_run(why, &summary))?;
            if part.rows.is_empty() {
                let why = format!(
                    "search {}'s rows page {page} came back empty at row {} of {}",
                    summary.run,
                    summary.rows.len(),
                    summary.total
                );
                return Err(with_the_saved_run(desync(why), &summary));
            }
            // Each page names its rows' overrides once; one search's pages name the same ones.
            if part.axes != summary.axes {
                let why = format!(
                    "search {}'s rows page {page} names the parameters {:?}, its first page {:?}",
                    summary.run, part.axes, summary.axes
                );
                return Err(with_the_saved_run(desync(why), &summary));
            }
            summary.rows.extend(part.rows);
        }
        Ok(ParamscanProfileAnswer::Summary(summary))
    }

    /// Page `page` of a summarized profile search's rows ([`Request::ReadParamscanRows`]), `page_size` a page; `run`
    /// is the summary's own. Refused LOCALLY, nothing sent, by a daemon that does not advertise
    /// [`FEATURE_PARAMSCAN_PROFILE_SUMMARY`].
    pub fn read_paramscan_rows(
        &mut self,
        run: &str,
        page: usize,
        page_size: usize,
    ) -> Result<ParamscanRowsPageWire, HubCallError> {
        if !self.features().iter().any(|f| f == FEATURE_PARAMSCAN_PROFILE_SUMMARY) {
            let text = format!(
                "this backtesthub does not advertise `{FEATURE_PARAMSCAN_PROFILE_SUMMARY}` (advertised: \
                 {:?}) — nothing was sent. It holds no summarized search's rows.",
                self.features()
            );
            return Err(not_offered(FEATURE_PARAMSCAN_PROFILE_SUMMARY, text));
        }
        let request = Request::ReadParamscanRows { run: run.to_string(), page, page_size };
        match self.exchange(&request)? {
            Response::ParamscanRows(page) => Ok(page),
            other => Err(unexpected("ParamscanRows", other)),
        }
    }

    /// Ask the backtesthub to run one study FILE (built and run sandboxed on its box) over the store
    /// IT holds, and return the minted run's typed report ([`Response::StudyReport`]; its words through
    /// [`WireStudyReport::to_document`]).
    ///
    /// ⚠ `crates/vike-trader/src/cmd/research/study.rs` checks the same advertisement first and prints the
    /// richer refusal (the `vike-backend study` escape hatch with this run's arguments filled in);
    /// this one exists for every OTHER caller, so the rule lives with the protocol.
    ///
    /// ⚠ [`crate::proto::FEATURE_STUDY`] is MOUNT-conditional on an OLDER serving side: such a
    /// backtesthub advertised it only when a study runner was injected into it. See that constant.
    ///
    /// A request that names a tier or a recipe FILE ([`StudyRunRequestWire::needs_study_files`]) is
    /// refused too, nothing sent, by a server that does not advertise [`FEATURE_STUDY_FILES`]: it
    /// would drop both and run the Rust study of that name.
    pub fn run_study(
        &mut self,
        study: &StudyRunRequestWire,
    ) -> Result<WireStudyReport, HubCallError> {
        if !self.features().iter().any(|f| f == FEATURE_STUDY) {
            let text = format!(
                "backtest daemon does not advertise `{FEATURE_STUDY}` (advertised: {:?}) — nothing \
                 was sent. A study is served by `vike-backend backtesthub --addr` with the study \
                 runner MOUNTED; this verb is capability-negotiated, not version-gated. Run it on \
                 the box that holds the store instead: `vike-backend study`.",
                self.features()
            );
            return Err(not_offered(FEATURE_STUDY, text));
        }
        if study.needs_study_files() {
            self.refuse_unadvertised_server_files(FEATURE_STUDY_FILES)?;
        }
        match self.exchange(&Request::RunStudy(Box::new(study.clone())))? {
            Response::StudyReport(report) => Ok(*report),
            other => Err(unexpected("StudyReport", other)),
        }
    }

    /// The studies of the server's study folder, both tiers, with their recipe file names
    /// ([`Request::ListStudies`]). Refused LOCALLY, nothing sent, by a server that does not advertise
    /// [`FEATURE_STUDY_FILES`].
    pub fn list_studies(&mut self) -> Result<WireStudyListing, HubCallError> {
        self.refuse_unadvertised_server_files(FEATURE_STUDY_FILES)?;
        match self.exchange(&Request::ListStudies)? {
            Response::Studies(listing) => Ok(listing),
            other => Err(unexpected("Studies", other)),
        }
    }

    /// Page `page` of the server's saved runs, newest page first ([`Request::ListRuns`]), `page_size`
    /// a page (0 is [`crate::study::RUNS_PAGE_SIZE`]), in protocol 11's shape (its finished runs, oldest first within
    /// the page: [`WireRunPage`]'s doc), which the desktop's runs list reads. Refused LOCALLY, nothing sent, by a server
    /// that does not advertise [`FEATURE_RUN_FILES`].
    pub fn list_runs(
        &mut self,
        page: usize,
        page_size: usize,
    ) -> Result<WireRunPage, HubCallError> {
        self.refuse_unadvertised_server_files(FEATURE_RUN_FILES)?;
        self.runs_page(page, page_size, false, Default::default(), Default::default())
            .map(WireRunPage::from)
    }

    /// Page `page` of the saved runs `filter` holds, in `sort`'s order, each row with its numbers
    /// (`crate::study::WireListedRun::figures`): the page a runs list shows (decision 0331), small rows, never asked
    /// `whole`. Refused LOCALLY, nothing sent, by a server that does not advertise [`FEATURE_RUN_FILES`].
    pub fn list_runs_filtered(
        &mut self,
        page: usize,
        page_size: usize,
        filter: vike_runs::RunFilter,
        sort: vike_runs::RunSort,
    ) -> Result<WireRunList, HubCallError> {
        self.refuse_unadvertised_server_files(FEATURE_RUN_FILES)?;
        self.runs_page(page, page_size, false, filter, sort)
    }

    /// Page `page` of the server's saved runs asked `whole`, newest first: each row its manifest and the documents it
    /// holds, the page every mark (what a reader of the runs resolves a selector over, `vike-trader backtest ls/show/…`).
    /// Refused LOCALLY, nothing sent, by a server that does not advertise [`FEATURE_RUN_READS`].
    pub fn list_runs_whole(
        &mut self,
        page: usize,
        page_size: usize,
    ) -> Result<WireRunList, HubCallError> {
        self.refuse_unadvertised_server_files(FEATURE_RUN_READS)?;
        self.runs_page(page, page_size, true, Default::default(), Default::default())
    }

    fn runs_page(
        &mut self,
        page: usize,
        page_size: usize,
        whole: bool,
        filter: vike_runs::RunFilter,
        sort: vike_runs::RunSort,
    ) -> Result<WireRunList, HubCallError> {
        let request = Request::ListRuns { page, page_size, whole, filter, sort };
        match self.exchange(&request)? {
            Response::Runs(runs) => Ok(runs),
            other => Err(unexpected("Runs", other)),
        }
    }

    /// Tag the finished run `run_id` of the server ([`Request::TagRun`]): `add` labels and a `note` into its sidecar, and
    /// a `mark` pointed at it. Refused LOCALLY, nothing sent, by a server that does not advertise [`FEATURE_RUN_READS`].
    pub fn tag_run(
        &mut self,
        run_id: &str,
        add: &[String],
        note: Option<&str>,
        mark: Option<&str>,
    ) -> Result<WireRunTagged, HubCallError> {
        self.refuse_unadvertised_server_files(FEATURE_RUN_READS)?;
        let request = Request::TagRun {
            run_id: run_id.to_string(),
            add: add.to_vec(),
            note: note.map(str::to_string),
            mark: mark.map(str::to_string),
        };
        match self.exchange(&request)? {
            Response::RunTagged(tagged) => Ok(tagged),
            other => Err(unexpected("RunTagged", other)),
        }
    }

    /// **What `run` is estimated to spend, in CPU units, with nothing run** ([`Request::PriceRun`], decision 0330):
    /// `run` is the very profile run verb the caller is about to send. Refused LOCALLY, nothing sent, by a server that
    /// does not advertise [`FEATURE_RUN_PRICE`]; the server refuses a request that runs no profile in words.
    pub fn run_price(&mut self, run: &Request) -> Result<crate::price::RunPrice, HubCallError> {
        if !self.features().iter().any(|f| f == FEATURE_RUN_PRICE) {
            let text = crate::refusals::RefusalBacktesthub::PriceUnserved.rendered();
            return Err(not_offered(FEATURE_RUN_PRICE, text));
        }
        let request = Request::PriceRun(Box::new(run.clone()));
        match self.exchange(&request)? {
            Response::RunPrice(price) => Ok(price),
            other => Err(unexpected("RunPrice", other)),
        }
    }

    /// One operation of the server's file service over the connection's user's home ([`Request::HomeFile`]): its
    /// answer, or the server's refusal with its id kept (its words `error [<id>]: …`). Refused LOCALLY, nothing sent,
    /// by a server that does not advertise [`FEATURE_HOME_FILES`].
    pub fn home_file(
        &mut self,
        operation: HomeFileRequest,
    ) -> Result<HomeFileAnswer, HubCallError> {
        self.refuse_unadvertised_server_files(FEATURE_HOME_FILES)?;
        match self.exchange(&Request::HomeFile(operation))? {
            Response::HomeFile(answer) => Ok(answer),
            other => Err(unexpected("HomeFile", other)),
        }
    }

    /// The saved runs the server's retention would remove after its next save ([`Request::ListPrunableRuns`]); it
    /// removes none. Refused LOCALLY, nothing sent, by a server that does not advertise [`FEATURE_RUN_READS`].
    pub fn prunable_runs(&mut self) -> Result<WirePrunableRuns, HubCallError> {
        self.refuse_unadvertised_server_files(FEATURE_RUN_READS)?;
        match self.exchange(&Request::ListPrunableRuns)? {
            Response::PrunableRuns(runs) => Ok(runs),
            other => Err(unexpected("PrunableRuns", other)),
        }
    }

    /// Who this connection is and what its tariff leaves it ([`Request::Quota`]; no tariff: no quota). Refused
    /// LOCALLY, nothing sent, by a server that does not advertise [`FEATURE_QUOTA`].
    pub fn quota(&mut self) -> Result<crate::job::QuotaWire, HubCallError> {
        self.refuse_unadvertised_server_files(FEATURE_QUOTA)?;
        match self.exchange(&Request::Quota)? {
            Response::Quota(quota) => Ok(quota),
            other => Err(unexpected("Quota", other)),
        }
    }

    /// `length` bytes from `offset` of the file `file` of the saved run `run_id`
    /// ([`Request::ReadRunArtifact`]; 0 and anything above it is [`crate::study::RUN_ARTIFACT_PAGE`]).
    /// Refused LOCALLY, nothing sent, by a server that does not advertise [`FEATURE_RUN_FILES`].
    pub fn read_run_artifact(
        &mut self,
        run_id: &str,
        file: &str,
        offset: u64,
        length: u64,
    ) -> Result<WireRunArtifact, HubCallError> {
        self.refuse_unadvertised_server_files(FEATURE_RUN_FILES)?;
        let request = Request::ReadRunArtifact {
            run_id: run_id.to_string(),
            file: file.to_string(),
            offset,
            length,
        };
        match self.exchange(&request)? {
            Response::RunArtifact(artifact) => Ok(artifact),
            other => Err(unexpected("RunArtifact", other)),
        }
    }

    /// The versioned strategy SDKs the server holds, newest first ([`Request::ListSdks`]). Refused
    /// LOCALLY, nothing sent, by a server that does not advertise [`FEATURE_SDK_SOURCE`].
    pub fn list_sdks(&mut self) -> Result<WireSdkListing, HubCallError> {
        self.refuse_unadvertised_sdk_source()?;
        match self.exchange(&Request::ListSdks)? {
            Response::Sdks(listing) => Ok(listing),
            other => Err(unexpected("Sdks", other)),
        }
    }

    /// The file or folder `path` (under the SDK's root, `crates/…`) of the server's SDK `sdk`
    /// ([`Request::ReadSdkFile`]): a file's text, or a folder's entries. Refused LOCALLY, nothing sent,
    /// by a server that does not advertise [`FEATURE_SDK_SOURCE`].
    pub fn read_sdk_file(&mut self, sdk: &str, path: &str) -> Result<WireSdkFile, HubCallError> {
        self.refuse_unadvertised_sdk_source()?;
        let request = Request::ReadSdkFile { sdk: sdk.to_string(), path: path.to_string() };
        match self.exchange(&request)? {
            Response::SdkFile(file) => Ok(file),
            other => Err(unexpected("SdkFile", other)),
        }
    }

    /// Compile `script` on the server and run its top level once ([`Request::CheckRhai`]): its `param()` knobs
    /// in declaration order, or `Ok(Err(..))` with the script's own error, its words and its row (u29: the
    /// [`CheckRefused`] a Rust Build answers too; no row from an older server). The outer `Err` is a call that was not
    /// checked (refused LOCALLY, nothing sent, without [`FEATURE_RHAI_AUTHORING`]; a transport failure; the
    /// server's refusal).
    pub fn check_rhai(
        &mut self,
        script: &str,
    ) -> Result<Result<Vec<(String, f64)>, CheckRefused>, HubCallError> {
        self.check_rhai_request(Request::CheckRhai { script: script.to_string(), file: None })
    }

    /// [`Self::check_rhai`] of `script` as the FILE `file` a run reads ([`Request::CheckRhai`]'s `file`): also that
    /// run's header and params checks, a refusal answered under the run's id (its row's `code`). A server older than
    /// the field answers the compile alone.
    pub fn check_rhai_file(
        &mut self,
        script: &str,
        file: &str,
    ) -> Result<Result<Vec<(String, f64)>, CheckRefused>, HubCallError> {
        let file = Some(file.to_string());
        self.check_rhai_request(Request::CheckRhai { script: script.to_string(), file })
    }

    /// One [`Request::CheckRhai`] sent and its answer read (the two checks above).
    fn check_rhai_request(
        &mut self,
        request: Request,
    ) -> Result<Result<Vec<(String, f64)>, CheckRefused>, HubCallError> {
        self.refuse_unadvertised_authoring()?;
        match self.exchange(&request)? {
            Response::RhaiChecked { error: Some(text), diagnostics, .. } => {
                Ok(Err(CheckRefused { text, diagnostics }))
            }
            Response::RhaiChecked { params, error: None, .. } => Ok(Ok(params)),
            other => Err(unexpected("RhaiChecked", other)),
        }
    }

    /// What a Rhai strategy may start from and call on the server ([`Request::StrategyCatalog`]): its templates
    /// and its indicators, everything in full. Refused LOCALLY, nothing sent, without [`FEATURE_RHAI_AUTHORING`].
    pub fn strategy_catalog(&mut self) -> Result<WireStrategyCatalog, HubCallError> {
        self.refuse_unadvertised_authoring()?;
        match self.exchange(&Request::StrategyCatalog)? {
            Response::StrategyCatalog(catalog) => Ok(catalog),
            other => Err(unexpected("StrategyCatalog", other)),
        }
    }

    /// The Rhai authoring reads' one local refusal ([`RefusalBacktesthubAuthoring`]), rendered: the door shows it as it is.
    fn refuse_unadvertised_authoring(&self) -> Result<(), HubCallError> {
        if self.features().iter().any(|f| f == FEATURE_RHAI_AUTHORING) {
            return Ok(());
        }
        let address = self.stream().peer_addr().map_or_else(|_| "?".to_string(), |a| a.to_string());
        let text = RefusalBacktesthubAuthoring::Unserved { address }.rendered();
        Err(not_offered(FEATURE_RHAI_AUTHORING, text))
    }

    /// The SDK source verbs' one local refusal: a server that does not advertise
    /// [`FEATURE_SDK_SOURCE`] is older than the versioned strategy SDK.
    fn refuse_unadvertised_sdk_source(&self) -> Result<(), HubCallError> {
        if self.features().iter().any(|f| f == FEATURE_SDK_SOURCE) {
            return Ok(());
        }
        let address = self.stream().peer_addr().map_or_else(|_| "?".to_string(), |a| a.to_string());
        let text = format!(
            "the backtest server at {address} does not advertise `{FEATURE_SDK_SOURCE}` (it predates \
             the versioned strategy SDK): deploy the server. Nothing was sent."
        );
        Err(not_offered(FEATURE_SDK_SOURCE, text))
    }

    /// The server's studies' and runs' one local refusal ([`FEATURE_STUDY_FILES`], [`FEATURE_RUN_FILES`],
    /// [`FEATURE_RUN_READS`]): a server that does not advertise `feature` predates those reads.
    fn refuse_unadvertised_server_files(&self, feature: &str) -> Result<(), HubCallError> {
        if self.features().iter().any(|f| f == feature) {
            return Ok(());
        }
        let address = self.stream().peer_addr().map_or_else(|_| "?".to_string(), |a| a.to_string());
        let predates = match feature {
            FEATURE_RUN_READS => "saved-run reads",
            FEATURE_QUOTA => "tariff quotas",
            FEATURE_HOME_FILES => "the home file service",
            _ => "server-side studies",
        };
        let text = format!(
            "the backtest server at {address} does not advertise `{feature}` (it predates \
             {predates}): deploy the server. Nothing was sent."
        );
        Err(not_offered(feature, text))
    }

    /// Ship a profile (its TOML text) to be WALKED FORWARD over its own `[walkforward].n_splits`
    /// anchored out-of-sample windows and return the stitched results as JSON text
    /// (`vike_analytics::walkforward::WalkforwardResults`) — the walk-forward sibling of
    /// [`run_backtest`](Self::run_backtest).
    ///
    /// The split count lives IN the profile (there is no wire override), so one file describes the
    /// whole run. Server-side this is bar-mode + single-series only; a tick or multi-symbol profile
    /// comes back as the daemon's refusal (its id kept in the call error), like every other failure.
    pub fn run_walkforward_profile(&mut self, profile_toml: &str) -> Result<String, HubCallError> {
        let request = Request::RunWalkforwardProfile { profile_toml: profile_toml.to_string() };
        match self.exchange(&request)? {
            Response::WalkforwardReport(report) => whole_text(&report),
            other => Err(unexpected("WalkforwardReport", other)),
        }
    }

    /// [`run_walkforward_profile`](Self::run_walkforward_profile), answered as its SUMMARY ([`Request::Summarized`]
    /// around [`Request::RunWalkforwardProfile`]): the Studio walk's own [`WalkforwardSummaryWire`], so a walk reads the
    /// same whichever verb ran it, its thinned curve WITH each kept sample's time (the JSON report drops the times) and
    /// its cost stamp. A backtesthub that does not advertise
    /// [`FEATURE_WALKFORWARD_PROFILE_SUMMARY`](crate::proto::FEATURE_WALKFORWARD_PROFILE_SUMMARY) refuses it in
    /// words before it walks anything, keeping the connection (decision 0112's third leg); a caller with another
    /// route reads [`features`](HubConnection::features) first. A combinatorial profile has no one stitched walk to
    /// summarize: it answers its paths
    /// ([`run_combinatorial_walkforward_profile`](Self::run_combinatorial_walkforward_profile)), here a desync.
    pub fn run_walkforward_profile_summary(
        &mut self,
        profile_toml: &str,
    ) -> Result<WalkforwardSummaryWire, HubCallError> {
        let run = Request::RunWalkforwardProfile { profile_toml: profile_toml.to_string() };
        match self.exchange(&Request::Summarized(Box::new(run)))? {
            Response::WalkforwardSummary(summary) => Ok(*summary),
            other => Err(unexpected("WalkforwardSummary", other)),
        }
    }

    /// Ship a profile whose `[walkforward]` declares the COMBINATORIAL form (`groups`/
    /// `test_groups`) and return its paths as JSON text — the same verb as
    /// [`run_walkforward_profile`](Self::run_walkforward_profile), which the profile turns into the
    /// combinatorial walk on the far side, answered by [`Response::CombinatorialWalkforwardReport`].
    pub fn run_combinatorial_walkforward_profile(
        &mut self,
        profile_toml: &str,
    ) -> Result<String, HubCallError> {
        let request = Request::RunWalkforwardProfile { profile_toml: profile_toml.to_string() };
        match self.exchange(&request)? {
            Response::CombinatorialWalkforwardReport(report) => whole_text(&report),
            other => Err(unexpected("CombinatorialWalkforwardReport", other)),
        }
    }

    /// Ship a profile that declares a `[permutation]` table and return its permutation test as
    /// JSON text — the same verb as [`run_backtest`](Self::run_backtest), which the table turns into
    /// the test on the far side, answered by [`Response::PermutationReport`].
    pub fn run_permutation_profile(&mut self, profile_toml: &str) -> Result<String, HubCallError> {
        let request = Request::RunBacktest(profile_toml.to_string());
        match self.exchange(&request)? {
            Response::PermutationReport(report) => whole_text(&report),
            other => Err(unexpected("PermutationReport", other)),
        }
    }

    /// Enumerate the strategy files the daemon's `strategies/` folder holds — the paths a profile's
    /// `[strategy] file` can name. Errors as [`run_backtest`](Self::run_backtest)'s.
    pub fn list_strategies(&mut self) -> Result<Vec<String>, HubCallError> {
        match self.exchange(&Request::ListStrategies)? {
            Response::Strategies(v) => Ok(v),
            other => Err(unexpected("Strategies", other)),
        }
    }

    /// The strategy files of the daemon's `strategies/` folder with their states
    /// ([`Request::ListStrategyFiles`]). Refused LOCALLY, nothing sent, by a daemon that does not
    /// advertise [`FEATURE_STRATEGY_FILES`].
    pub fn list_strategy_files(&mut self) -> Result<Vec<WireStrategyFile>, HubCallError> {
        self.refuse_unadvertised_strategy_files()?;
        match self.exchange(&Request::ListStrategyFiles)? {
            Response::StrategyFiles(files) => Ok(files),
            other => Err(unexpected("StrategyFiles", other)),
        }
    }

    /// One strategy file's text, by its path under the daemon's `strategies/` folder
    /// ([`Request::ReadStrategyFile`]). Refused LOCALLY, nothing sent, by a daemon that does not
    /// advertise [`FEATURE_STRATEGY_FILES`].
    pub fn read_strategy_file(&mut self, file: &str) -> Result<String, HubCallError> {
        self.refuse_unadvertised_strategy_files()?;
        let request = Request::ReadStrategyFile { file: file.to_string() };
        match self.exchange(&request)? {
            Response::StrategyFileText { text, .. } => Ok(text),
            other => Err(unexpected("StrategyFileText", other)),
        }
    }

    /// Write one strategy file of the daemon's `strategies/` folder ([`Request::SaveStrategyFile`]):
    /// the sha256 of the text written and the file's states as the list now shows them. Needs a
    /// connection authenticated at the Control scope; refused LOCALLY, nothing sent, by a daemon
    /// that does not advertise [`FEATURE_STRATEGY_FILES`]. A file a live mount trades is refused
    /// (`crate::strategy_save`): [`Self::save_strategy_file_confirmed_live`] is the save its person confirmed.
    pub fn save_strategy_file(
        &mut self,
        file: &str,
        text: &str,
    ) -> Result<(String, WireStrategyFile), HubCallError> {
        self.save_strategy_file_as(file, text, false)
    }

    /// [`Self::save_strategy_file`] of a file a LIVE mount trades, its person having confirmed it (`confirm_live`):
    /// written for a `trader`, an `admin` or the box's own key, refused for every other role
    /// (`crate::strategy_save`'s table).
    pub fn save_strategy_file_confirmed_live(
        &mut self,
        file: &str,
        text: &str,
    ) -> Result<(String, WireStrategyFile), HubCallError> {
        self.save_strategy_file_as(file, text, true)
    }

    fn save_strategy_file_as(
        &mut self,
        file: &str,
        text: &str,
        confirm_live: bool,
    ) -> Result<(String, WireStrategyFile), HubCallError> {
        self.refuse_unadvertised_strategy_files()?;
        let request = Request::SaveStrategyFile {
            file: file.to_string(),
            text: text.to_string(),
            confirm_live,
        };
        match self.exchange(&request)? {
            Response::StrategyFileSaved { sha256, file } => Ok((sha256, file)),
            other => Err(unexpected("StrategyFileSaved", other)),
        }
    }

    /// Build `text` as the Rust strategy file `file` ([`Request::BuildStrategyFile`]): the daemon forwards
    /// it to the strategy builder and answers the text's sha256, which names the artifact. The inner `Err` is the
    /// daemon's ANSWER: the compiler's diagnostics verbatim with each finding's row (u29, [`CheckRefused`]: no path
    /// of the server in either), or why the builder did not answer. The outer `Err` is a call nobody answered (a
    /// link that died, a desync) or one refused LOCALLY, nothing sent ([`HubCallError::NotOffered`]), by a daemon
    /// that does not advertise [`FEATURE_BUILD_STRATEGY_FILE`]: so no caller reads a dead link as the Build's
    /// verdict. BLOCKING for as long as the compile takes (the reply wait is unbounded). Needs a connection
    /// authenticated at the Control scope. `sdk` builds against that SDK over the text's own pin (`None`: as the
    /// text says), refused locally by a daemon without [`FEATURE_STRATEGY_SDK`].
    pub fn build_strategy_file(
        &mut self,
        file: &str,
        text: &str,
        sdk: Option<u32>,
    ) -> Result<Result<String, CheckRefused>, HubCallError> {
        Ok(self.build(file, text, sdk, false)?.map(|(sha256, _)| sha256))
    }

    /// [`Self::build_strategy_file`] that asks the daemon to MOVE a text whose own pin it no longer builds
    /// (decision 0296's amendment of 2026-12-10, the Studio's and MCP's Build): `Ok` is the sha256 built and,
    /// when the pin was moved, the text that sha256 is of ([`WireMigratedStrategyFile`]), the file untouched.
    /// Toward a daemon that does not advertise [`FEATURE_MIGRATE_STRATEGY_FILE`] it asks no move, and the
    /// pin's refusal is what it answers.
    pub fn build_or_migrate_strategy_file(
        &mut self,
        file: &str,
        text: &str,
        sdk: Option<u32>,
    ) -> Result<(String, Option<WireMigratedStrategyFile>), CheckRefused> {
        let migrate = sdk.is_none() && self.serves(FEATURE_MIGRATE_STRATEGY_FILE);
        // Its callers show either failure as words, so a call nobody answered is its words here.
        self.build(file, text, sdk, migrate).unwrap_or_else(|failed| Err(failed.to_string().into()))
    }

    /// The one Build exchange of [`Self::build_strategy_file`] and [`Self::build_or_migrate_strategy_file`].
    fn build(
        &mut self,
        file: &str,
        text: &str,
        sdk: Option<u32>,
        migrate: bool,
    ) -> Result<Result<(String, Option<WireMigratedStrategyFile>), CheckRefused>, HubCallError>
    {
        self.refuse_unserved_sdk(sdk)?;
        if !self.serves(FEATURE_BUILD_STRATEGY_FILE) {
            let text = format!(
                "this backtest daemon does not advertise `{FEATURE_BUILD_STRATEGY_FILE}` (advertised: \
                 {:?}) — nothing was sent. It is older than the Build it forwards to the strategy \
                 builder: run a newer `vike-backend backtesthub --addr`.",
                self.features()
            );
            return Err(not_offered(FEATURE_BUILD_STRATEGY_FILE, text));
        }
        let (file, text) = (file.to_string(), text.to_string());
        let request = Request::BuildStrategyFile { file, text, sdk, migrate };
        // The frame as it came: a refused Build's rows ride it (`check_refused`).
        match self.reply_to(&request)? {
            Response::StrategyFileBuilt { sha256, migrated } => {
                Ok(Ok((sha256, migrated.map(|m| *m))))
            }
            Response::Refused(refusal) => Ok(Err(check_refused(refusal))),
            Response::Error(msg) => Ok(Err(msg.into())),
            // not-a-refusal: a reply to another verb is the peer's bug, nobody's input
            other => Err(HubCallError::Protocol(
                format!(
                    "protocol desync: expected StrategyFileBuilt, got {}",
                    response_kind(&other)
                )
                .into(),
            )),
        }
    }

    /// Move `text`, built as the strategy file `file`, to SDK `to` (`None`: the newest the server holds) IN
    /// MEMORY ([`Request::MigrateStrategyFile`], decision 0296's amendment of 2026-12-10): the server's walk, each
    /// step built there. Nothing is written anywhere: keeping the answer's text is the caller's act. BLOCKING
    /// for as long as the builds take. Needs a connection at the Control scope; refused LOCALLY, nothing sent,
    /// by a daemon that does not advertise [`FEATURE_MIGRATE_STRATEGY_FILE`].
    pub fn migrate_strategy_file(
        &mut self,
        file: &str,
        text: &str,
        to: Option<u32>,
    ) -> Result<WireMigratedStrategyFile, HubCallError> {
        if !self.serves(FEATURE_MIGRATE_STRATEGY_FILE) {
            let advertised = format!("{:?}", self.features());
            let text = RefusalBacktesthubMigrateCall::Unserved { advertised }.rendered();
            return Err(not_offered(FEATURE_MIGRATE_STRATEGY_FILE, text));
        }
        let request =
            Request::MigrateStrategyFile { file: file.to_string(), text: text.to_string(), to };
        match self.exchange(&request)? {
            Response::StrategyFileMigrated(migrated) => Ok(migrated),
            Response::Error(text) => Err(HubCallError::Refused { id: None, text, error: None }),
            other => {
                let desync = RefusalBacktesthubMigrateCall::Desync { got: response_kind(&other) };
                Err(HubCallError::Protocol(desync.rendered().into()))
            }
        }
    }

    /// Whether the daemon advertised `feature` in its `Welcome`.
    fn serves(&self, feature: &str) -> bool {
        self.features().iter().any(|f| f == feature)
    }

    /// The strategy-file verbs' one local refusal: a daemon that does not advertise
    /// [`FEATURE_STRATEGY_FILES`] is older than them.
    fn refuse_unadvertised_strategy_files(&self) -> Result<(), HubCallError> {
        if self.features().iter().any(|f| f == FEATURE_STRATEGY_FILES) {
            return Ok(());
        }
        let text = format!(
            "this backtest daemon does not advertise `{FEATURE_STRATEGY_FILES}` (advertised: {:?}) — \
             nothing was sent. It is older than the strategy-file list: run a newer \
             `vike-backend backtesthub --addr`.",
            self.features()
        );
        Err(not_offered(FEATURE_STRATEGY_FILES, text))
    }

    /// `Err`, with nothing sent, when a request names an SDK (`sdk`) and this daemon does not advertise
    /// [`FEATURE_STRATEGY_SDK`]: an older daemon drops the field and builds the file's own SDK.
    fn refuse_unserved_sdk(&self, sdk: Option<u32>) -> Result<(), HubCallError> {
        match sdk {
            Some(sdk) if !self.features().iter().any(|f| f == FEATURE_STRATEGY_SDK) => {
                let text = format!(
                    "backtest daemon does not advertise `{FEATURE_STRATEGY_SDK}` (advertised: {:?}) — \
                 nothing was sent. Building against SDK {sdk} needs a newer `vike-backend backtesthub \
                 --addr`: an older daemon would drop the SDK and build the file's own.",
                    self.features()
                );
                Err(not_offered(FEATURE_STRATEGY_SDK, text))
            }
            _ => Ok(()),
        }
    }
}

#[path = "client_tests.rs"]
#[cfg(test)]
mod client_tests;
