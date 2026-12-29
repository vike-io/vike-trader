//! **A run is a JOB with an id** (decision 0078's amendment of 2026-12-10, the cloud plan's row 4.2): submitted, it is
//! answered its id at once and runs on a thread of its own, held by no connection; its state, its answer and its
//! cancel are asked by that id from any connection of its user (`Request::JobStatus`, `JobResult`, `CancelJob`). A
//! closed connection stops nobody's run any more: a stop is `CancelJob`, the job's flag ([`Jobs::cancel`]), which the
//! run reads where the peer-gone flag used to reach it.
//!
//! - **Every run is a job.** A run verb sent plainly (a client from before `FEATURE_JOBS`) is submitted here too, and
//!   its connection waits for the answer with no progress frame; a submit (`Request::SubmitJob`) answers the id, and
//!   `JobResult` waits with progress frames (`vike_hub_protocol::progress`).
//! - **The job is its open run directory** (u18): a request this daemon saves opens its run directory at submit
//!   (`vike_runs::open_run`, the job's record first, and its row's kind, strategy file, series and window from the
//!   request, `vike_runs::RunOpening`), and its id IS the job's: one id from submit to the saved run, and the runs
//!   folder is the record of every job (a directory with no manifest is one still running, or one a stopped daemon
//!   left). A request that saves nothing (a data plan, a study, a test daemon) gets an id of this
//!   process (`job-<second>-<n>`), and a run that ends unsaved removes the directory it opened
//!   (`super::saved_run::MintedRun`).
//! - **The same request twice is one job** (u19): a run the backtesthub may answer from a saved one
//!   (`vike_backtesthub_client::proto::may_answer_from_saved`) is keyed by its user, the request as the saved-answer
//!   key reads it (`super::answer_from_saved::keyed_request`: its profile PARSED, so another spacing, key order or
//!   comment is the same request, and its name only where the answer names it) and the sha256 of every strategy file
//!   it names; while a job of that key waits or runs, a submit of it answers that job
//!   (`JobWire::attached`). A finished one is the saved-answer key's (`super::answer_from_saved`); a request asked
//!   fresh is never keyed.
//! - **Who reads a job**: its user, the one its connection works for (the user its handshake named,
//!   `vike_hub_protocol::access::acting_for`: `local` for the install's own devices, a site user's id for the research
//!   cloud's door), reading under the same `vike_model::DataRule` (the research cloud's row 9.1): a job runs over its
//!   store behind the rule of the connection that submitted it, so a connection under another rule neither attaches to
//!   it nor reads it. Another user's job is `backtest.job.unknown`, as one never submitted, for its status, its answer
//!   and its cancel alike. Its results (a summarized run's trades, points, rows and curve) are read by the same id, its
//!   user's alone ([`run_is_users`], `crate::run_summary`'s `read`).
//! - **Whose home a job runs in**: its connection's (`super::StudyDirs::for_user`, handed to [`Jobs::submit`]). Its key
//!   hashes that user's strategy files, its run directory opens under that user's runs root, and its run reads and
//!   saves there: so `ListRuns` of one user never lists another's job.
//! - **What is held**: every waiting and running job (at most [`MAX_LIVE_JOBS`]: past it a submit is
//!   `backtest.job.full`, NOT NOW), and the newest [`ENDED_KEPT`] ended ones with their answers; an older one is
//!   unknown here, its saved run still listed by `ListRuns`. ⚠ **A research-cloud user holds at most
//!   [`MAX_LIVE_JOBS_PER_USER`]** (`backtest.job.user_full`), **and the cloud's users together at most
//!   [`MAX_LIVE_JOBS_OF_USERS`]** (`backtest.job.cloud_full`): before, one user's submits filled the table and every
//!   other submit, the box owner's own, was refused `backtest.job.full`. The box's own `local` is held to the table
//!   alone.
//!
//! # The queue and the caps (the cloud plan's row 4.3, `super::RunLimits`)
//!
//! - **A fixed number RUN at once** (`RunLimits::runs_at_once`); every other job WAITS, `Queued`, its place in
//!   `JobWire::queue_position` (1 starts next). Each run's cores are its own sweep pool (`super::RunLimits`' doc), so
//!   the runs at once times that pool is what the queue takes of the box.
//! - **The owner first**: a waiting job of the box's one person ([`LOCAL_USER_ID`]) starts before any other user's, each
//!   in submit order ([`Priority`]: the strategy builder's `live → owner → user` idea, without its type). A running
//!   job is never stopped for another.
//! - **A cancel of a waiting job removes it**: it ends at once, `backtest.job.cancelled`, nothing run, its run
//!   directory removed.
//! - **The deadline** (`RunLimits::deadline`) counts from the start, not the submit: past it the job's stop flag is set
//!   as a cancel sets it, and it answers `backtest.job.deadline`. Its watch is the job's `bt-deadline` thread
//!   ([`Job::watch`], `meter`), which also watches a metered job's units every second.
//! - **The memory cap** (`RunLimits::child_address_space_bytes`) is each sandboxed child's `RLIMIT_AS`: a child whose
//!   allocation is refused dies naming it, and its job answers `backtest.job.memory`; the daemon goes on.
//! - **What a run cost** (u26): each sandboxed child's CPU time and peak resident memory, read once where it is reaped
//!   (`crate::strategy_sandbox::relay`'s `end`), summed into its job ([`Job::charge`]), shown by `JobStatus` and written
//!   into its saved run's manifest (`vike_runs::RunManifest::cost`). Its CPU also holds (the research-cloud units
//!   spec's 2.2) this daemon's threads while they work AS the job (measured from the outermost [`running_as`] on each
//!   thread to its end, so a nested one adds nothing: the job thread, the relay's store answers, a study's answer
//!   threads) and the builds it waited for that compiled ([`Job::built`]); the manifest also records the run's
//!   event-passes, counted at its submit from its data plan (`vike_backtest::run::data_plan::run_events`, none for a
//!   request that is no profile run), so a strategy's CPU per event-pass collects from every run.
//! - **What it spent in UNITS** ([`Job::units_now`]: 1 unit = 1 CPU-second, the whole CPU rounded up once, at least 1
//!   for a job that started a process, a sandboxed child, a trainer or a build that compiled, else 0: an answer from a
//!   saved run, a run in this process), shown live by `JobStatus` (`JobWire::units`), and once it ended under a
//!   tariff what it was charged.
//! - **A job's OWN CGROUP** (row 4.3b, where the daemon has them: `super::StudyDirs::job_cgroups`): opened as its run
//!   starts and removed as it ends ([`Job::open_leaf`], [`Job::close_leaf`]), every process its run starts is put
//!   there the moment it started ([`Job::adopt`]: its sandboxed children, its study's trainers), bounded TOGETHER
//!   (`super::RunLimits::leaf`: the memory cap as `memory.max`, its sweep pool's cores, `super::JOB_TASKS`). Then a
//!   child carries no `RLIMIT_AS`, the memory verdict is the cgroup's out-of-memory kill, a cancel and the deadline
//!   end every process of the run at once (`cgroup.kill`, [`Job::kill_processes`]), and what it cost is the cgroup's
//!   own count, live while it runs ([`Job::cost`]). A job whose cgroup could not be opened runs as above.
//!
//! A run's sandboxed children find their job through [`running`]: the job thread runs as its job, and a thread a run
//! starts for its work hands it on ([`running_as`]).
//!
//! - **A tariff's units** (the cloud plan's row 4.6, in CPU units since decision 0330, `super::quota` and `meter`'s
//!   module doc): every job's submit is ESTIMATED (`super::estimate`, its event-passes recorded for its cost); a NEW job
//!   of a connection under a tariff is refused past its tariff's cap or what its user has left (an attached one costs
//!   nothing), watched every second while it runs (stopped at its cap or its user's last unit), and SETTLED once when it
//!   ends ([`Job::settle_units`]: `min(units, cap, left)`; nothing for an answer from a saved run, a cancel while it
//!   waited or a fault of the server). Its user runs at most its tariff's `at_once` jobs at once. A connection with no
//!   tariff, every one of an own install, is charged nothing.
//!
//! ⚠ Not here: a restart that re-runs what a stopped daemon left.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use vike_backtesthub_client::job::{JobStateWire, JobWire, RunPhasesWire};
use vike_backtesthub_client::proto::{
    Request, Response, is_run, may_answer_from_saved, request_kind,
};
use vike_backtesthub_client::refusals::RefusalBacktesthub;
use vike_backtesthub_client::study::RunStateWire;
use vike_data::HistoryStore;
use vike_hub_protocol::access::LOCAL_USER_ID;
use vike_hub_protocol::progress::{HubProgress, ProgressState, progress_every_ms};
use vike_model::{Clock, DataRule};
use vike_runs::RunCost;

use super::quota::Quota;
use super::ruled_store;
use super::saved_run::MintedRun;
use super::{RunLimits, StudyDirs};

// A metered job's units: checked at submit, watched while it runs, settled at its end (decision 0330).
mod meter;

/// How many jobs one research-cloud user (any user but [`LOCAL_USER_ID`]) holds WAITING or RUNNING: a person
/// queues a few runs, never the table. Past it that user's submit is refused, `backtest.job.user_full`.
pub(super) const MAX_LIVE_JOBS_PER_USER: usize = 8;

/// How many jobs the research cloud's users hold TOGETHER, waiting or running: the rest of [`MAX_LIVE_JOBS`] is the
/// box owner's, whom no crowd of users can refuse. Past it a user's submit is refused, `backtest.job.cloud_full`.
pub(super) const MAX_LIVE_JOBS_OF_USERS: usize = MAX_LIVE_JOBS * 3 / 4;

const _: () = assert!(
    MAX_LIVE_JOBS_PER_USER > 0
        && MAX_LIVE_JOBS_PER_USER <= MAX_LIVE_JOBS_OF_USERS
        && MAX_LIVE_JOBS_OF_USERS < MAX_LIVE_JOBS,
    "a user holds a few jobs, the users together less than the whole table"
);

/// How many jobs this daemon holds WAITING or RUNNING: the connection cap, which bounded the runs while each held a
/// connection. Past it a submit is refused, `backtest.job.full`.
pub(super) const MAX_LIVE_JOBS: usize = super::MAX_CONNECTIONS;

/// How many ENDED jobs, with their answers, are held for a later `JobResult`: the newest.
pub(super) const ENDED_KEPT: usize = 64;

/// The signal a child under its address-space cap dies of when an allocation is refused: `std::alloc::handle_alloc_error`'s
/// default hook ABORTS (`SIGABRT`, in this binary and in a strategy file's own std alike), and a strategy's panic does
/// not (the guest catches it at the C ABI, `vike_rust_strategy`'s `guest`). Its EXIT says so, never its words: a
/// strategy may print anything on the reason pipe. Linux's number, the only box a sandboxed child runs on.
const ALLOCATION_REFUSED_SIGNAL: i32 = 6;

/// Who goes first in the queue: the box's owner, then everyone else. A running job is never stopped for another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Priority {
    /// The box's one person ([`LOCAL_USER_ID`]): its owner, an admin, and the operator of a `--request-stdin` run
    /// (`crate::backtest_cli`). Every other user is one the research cloud's door named.
    Owner,
    /// A user of the research cloud (a `backtester`).
    User,
}

impl Priority {
    /// `user`'s priority.
    ///
    /// shortcut: by the user's name; read the connection's role (`admin` before `backtester`) when users land (row 3.x).
    fn of(user: &str) -> Self {
        if user == LOCAL_USER_ID { Priority::Owner } else { Priority::User }
    }
}

/// The jobs of one daemon: what [`super::serve_authed`] hands every connection.
pub(crate) struct Jobs {
    shared: Arc<Shared>,
}

/// What every job thread of a daemon shares: it starts the next waiting job when its own ends.
struct Shared {
    store: Arc<dyn HistoryStore + Send + Sync>,
    study: Arc<StudyDirs>,
    table: Mutex<Table>,
}

/// The jobs held, the queue, and how many run.
#[derive(Default)]
struct Table {
    /// Every job held: waiting, running, and the newest [`ENDED_KEPT`] ended ones.
    jobs: Vec<Arc<Job>>,
    /// The waiting jobs in the order they start: by [`Priority`], then by submit.
    waiting: Vec<Waiting>,
    /// How many run now.
    running: usize,
    /// The last process id handed a job that opened no run directory.
    minted: u64,
}

/// A job that waits, with what its run needs once it starts: its user's directories among them.
struct Waiting {
    job: Arc<Job>,
    request: Request,
    minted: Option<MintedRun>,
    study: Arc<StudyDirs>,
}

/// One job.
pub(crate) struct Job {
    id: String,
    user: String,
    /// What its run may not read: the rule of the connection that submitted it (`super::ruled_store`).
    rule: DataRule,
    verb: &'static str,
    /// Its key while it waits or runs (the module doc's u19): `None` for a request that is never one job with another.
    key: Option<String>,
    /// When it was submitted, by the daemon's clock (`vike_model::ClockLive`: this crate reads no ambient time).
    submitted_ms: i64,
    priority: Priority,
    /// Its daemon's limits when it was submitted.
    limits: RunLimits,
    /// What its submit estimated it would spend, in units (`super::estimate`): `None` when no estimate could be made.
    estimate: Option<u64>,
    /// Its connection's tariff and its user's ledger at its submit: `None`, an unmetered job (`meter`'s module doc).
    quota: Option<Quota>,
    /// The run's stop flag: `CancelJob`, the deadline and a metered job's watch set it.
    cancel: AtomicBool,
    state: Mutex<State>,
    changed: Condvar,
}

/// Where a job is, and what it holds once its run answered.
#[derive(Default)]
struct State {
    /// When its run started, by the daemon's clock: `None` while it waits.
    started_ms: Option<i64>,
    /// Its deadline passed before its run answered: its answer is `backtest.job.deadline`.
    past_deadline: bool,
    /// It spent more than its tariff's cap and was stopped: its answer is `backtest.job.unit_cap`.
    past_unit_cap: bool,
    /// Its user's units ran out while it ran and it was stopped, the units it had spent and when the next are credited:
    /// its answer is `backtest.quota.ran_out`.
    out_of_units: Option<(u64, String)>,
    /// A sandboxed child of its run had an allocation refused under its cap: its answer is `backtest.job.memory`.
    over_memory: bool,
    /// What its sandboxed children cost, once reaped (the module doc's u26), or its own cgroup's count once closed.
    cost: Option<RunCost>,
    /// The CPU this daemon's threads spent working as it, in microseconds, each added as its outermost [`running_as`]
    /// ended: `None` until one did (never off Linux, where no thread's CPU is read).
    daemon_cpu_us: Option<u64>,
    /// The CPU of the builds it waited for that compiled, in milliseconds: what the builder answered ([`Job::built`]).
    build_cpu_ms: u64,
    /// It started a process: a sandboxed child or a trainer ([`Job::adopt`]), or a build that compiled. Without one it
    /// spends no unit ([`Job::units_now`]).
    started_process: bool,
    /// Its run's event-passes, counted at its submit (the module doc's "What a run cost"): what its cost records.
    events: u64,
    /// Its own cgroup while it runs (the module doc's row 4.3b); `None` without one, and once closed.
    leaf: Option<vike_sandbox::cgroup::JobLeaf>,
    /// The answer (shared with every reader of it, never copied: a report can be megabytes), its state and how long the
    /// run took, in milliseconds; `None` until it ended.
    answer: Option<(Arc<Response>, JobStateWire, u64)>,
    /// The saved-run retention ran after the answer: the next request of the connection that waited sees the pruned
    /// root, as before jobs.
    settled: bool,
    /// It is charged nothing whatever it spent ([`Job::charge_nothing`]).
    free: bool,
    /// The units its user's ledger was charged as it ended ([`Job::settle_units`]): `None` until then, and for an
    /// unmetered job.
    charged: Option<u64>,
    /// How long its single backtest's phases took ([`record_phases`]): `None` for any other run.
    phases: Option<RunPhasesWire>,
}

impl State {
    /// What its run cost so far: its processes' (its own cgroup's count while it has one, live, else its reaped
    /// children's), plus this daemon's threads' (those ended, and `in_flight_us` of the asking thread still working as
    /// it) and its builds' CPU, and its event-passes; `None` while nothing was measured.
    fn cost_now(&self, in_flight_us: Option<u64>) -> Option<RunCost> {
        let leaf = self.leaf.as_ref().and_then(vike_sandbox::cgroup::JobLeaf::cost);
        let processes = leaf
            .map(|spent| RunCost {
                cpu_ms: spent.cpu_ms,
                peak_rss_bytes: spent.peak_bytes,
                events: 0,
            })
            .or(self.cost);
        let daemon_us = match (self.daemon_cpu_us, in_flight_us) {
            (None, None) => None,
            (ended, now) => Some(ended.unwrap_or(0).saturating_add(now.unwrap_or(0))),
        };
        if processes.is_none() && daemon_us.is_none() && self.build_cpu_ms == 0 {
            return None;
        }
        let processes = processes.unwrap_or_default();
        let cpu_ms = processes
            .cpu_ms
            .saturating_add(self.build_cpu_ms)
            .saturating_add(daemon_us.unwrap_or(0) / 1000);
        Some(RunCost { cpu_ms, events: self.events, ..processes })
    }

    /// [`Job::units_now`]'s count, of the threads that ended.
    fn units(&self) -> u64 {
        if !self.started_process {
            return 0;
        }
        self.cost_now(None).map_or(0, |cost| cost.cpu_ms).div_ceil(1000).max(1)
    }
}

/// Whether a child that ended with `exit` died of [`ALLOCATION_REFUSED_SIGNAL`]. Off Unix no sandboxed child runs.
fn aborted(exit: std::process::ExitStatus) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        exit.signal() == Some(ALLOCATION_REFUSED_SIGNAL)
    }
    #[cfg(not(unix))]
    {
        let _ = (exit, ALLOCATION_REFUSED_SIGNAL);
        false
    }
}

/// A poisoned lock is a job thread that panicked holding it; the data stays usable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

thread_local! {
    /// The job this thread works for: its job thread's, and a thread its run started that [`running_as`] handed it.
    static RUNNING: RefCell<Option<Arc<Job>>> = const { RefCell::new(None) };
    /// This thread's CPU clock (`vike_sandbox::thread_cpu_us`) when its OUTERMOST [`running_as`] for a job began: `None`
    /// outside one, and off Linux.
    static METERED_FROM: Cell<Option<u64>> = const { Cell::new(None) };
    /// The phases a run of this thread recorded outside a job ([`record_phases`]), until taken.
    static RECORDED_PHASES: Cell<Option<RunPhasesWire>> = const { Cell::new(None) };
}

/// **How long a single backtest's phases took** (`JobWire::phases`), recorded by the run that measured them: into the
/// job this thread works for, else held on this thread ([`take_recorded_phases`]) for a sandboxed child, which runs
/// no job, to carry up beside its report or its summarized run's saved run (`crate::strategy_sandbox`'s frames of
/// either), where its parent's relay records them into its own. Never into the answer: they are not deterministic.
pub(crate) fn record_phases(phases: RunPhasesWire) {
    match running() {
        Some(job) => lock(&job.state).phases = Some(phases),
        None => RECORDED_PHASES.set(Some(phases)),
    }
}

/// The phases [`record_phases`] held on this thread outside a job, taken.
pub(crate) fn take_recorded_phases() -> Option<RunPhasesWire> {
    RECORDED_PHASES.take()
}

/// The job this thread works for: what a sandboxed child's parent reads its caps, its stop and where its cost goes
/// from. `None` outside a job (a one-shot CLI run, a sandboxed child, a test that answers a request itself).
pub(crate) fn running() -> Option<Arc<Job>> {
    RUNNING.with_borrow(Clone::clone)
}

/// What the job this thread works for has cost so far ([`Job::cost`]), `None` outside a job: what a saved run's
/// manifest records (`super::saved_run`, a study's through `vike_study_runner::study_run::StudyRunRequest::cost`).
pub(crate) fn running_cost() -> Option<RunCost> {
    running().and_then(|job| job.cost())
}

/// Run `work` for `job` on this thread ([`running`] answers it meanwhile): what a thread a run starts hands its work.
/// The OUTERMOST call for a job on a thread (no job before it) measures the thread's CPU across `work` and adds it to
/// the job's ([`Job::cost`], the module doc's "What a run cost"); a nested one adds nothing, its time being its outer
/// one's.
pub(crate) fn running_as<R>(job: Option<Arc<Job>>, work: impl FnOnce() -> R) -> R {
    struct Restore {
        before: Option<Arc<Job>>,
        metered_from: Option<u64>,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            let job = RUNNING.replace(self.before.take());
            let Some(from) = self.metered_from else { return };
            METERED_FROM.set(None);
            if let (Some(job), Some(now)) = (job, vike_sandbox::thread_cpu_us()) {
                job.worked(now.saturating_sub(from));
            }
        }
    }
    let outermost = job.is_some() && RUNNING.with_borrow(Option::is_none);
    let metered_from = outermost.then(vike_sandbox::thread_cpu_us).flatten();
    if metered_from.is_some() {
        METERED_FROM.set(metered_from);
    }
    let _restore = Restore { before: RUNNING.replace(job), metered_from };
    work()
}

/// The CPU this thread has spent so far in its outermost [`running_as`] for `job`, in microseconds: `None` when it
/// works for no job, for another one, or off Linux.
fn in_flight_us(job: &Job) -> Option<u64> {
    let from = METERED_FROM.get()?;
    let mine =
        RUNNING.with_borrow(|running| running.as_deref().is_some_and(|r| std::ptr::eq(r, job)));
    let now = mine.then(vike_sandbox::thread_cpu_us).flatten()?;
    Some(now.saturating_sub(from))
}

impl Jobs {
    /// The jobs of a daemon over `store` and `study`, its limits `study.limits`.
    pub(crate) fn new(store: Arc<dyn HistoryStore + Send + Sync>, study: Arc<StudyDirs>) -> Self {
        Jobs { shared: Arc::new(Shared { store, study, table: Mutex::new(Table::default()) }) }
    }

    /// **Submit `request` as a job of `user`, run over `study`, that user's directories** (its connection's, the module
    /// doc's "whose home a job runs in"), under `rule`, metered by `quota` (its connection's tariff, `None`: no quota):
    /// the job, waiting or running, and whether it was ALREADY there (the same request of the same user under the same
    /// rule, the module doc's u19, charged nothing), or the refusal (nothing queued; this daemon already holds
    /// [`MAX_LIVE_JOBS`]; under a tariff, its estimate cannot be made, or passes the tariff's cap or what is left, or
    /// the run would go uncounted, `meter`'s `admit`).
    pub(crate) fn submit(
        &self,
        request: Request,
        user: &str,
        study: &Arc<StudyDirs>,
        quota: Option<&Quota>,
        rule: &DataRule,
    ) -> Result<(Arc<Job>, bool), RefusalBacktesthub> {
        if !is_run(&request) {
            return Err(RefusalBacktesthub::NotARun { verb: request_kind(&request) });
        }
        let shared = &self.shared;
        // Estimated before the table's lock: its plan asks the datahub its series facts, over the store behind `rule` as
        // its run reads it (`super::ruled_store`), over its user's strategy files and runs. Every job records its
        // event-passes (none for a request whose estimate cannot be made); under a tariff a request with no estimate is
        // refused as its run would be, so a closed read is refused, nothing queued.
        let store = ruled_store::under(Arc::clone(&shared.store), rule);
        let estimated = super::estimate::estimate(&request, study, &store);
        let events = estimated.as_ref().map_or(0, |price| price.passes);
        let estimate = match (estimated, quota) {
            (Ok(price), _) => Some(price.units),
            (Err(refusal), Some(_)) => return Err(refusal),
            (Err(_), None) => None,
        };
        let key = key_of(&request, user, study);
        let mut table = lock(&shared.table);
        if let Some(key) = &key
            && let Some(live) = table
                .jobs
                .iter()
                .find(|job| job.is_of(user, rule) && job.key.as_ref() == Some(key) && !job.ended())
        {
            return Ok((Arc::clone(live), true));
        }
        if let Some(full) = table_full(&table.jobs, user) {
            return Err(full);
        }
        if let Some(quota) = quota {
            // Under the table's lock: the user's running jobs are read as they stand.
            meter::admit(&table.jobs, user, quota, estimate.unwrap_or(0), &request, study)?;
        }
        let submitted_ms = vike_model::ClockLive.now_ms();
        forget_ended(&mut table.jobs);
        let minted = open_run(&request, user, submitted_ms, study);
        let id = match &minted {
            Some(minted) => minted.run_id().to_string(),
            None => {
                table.minted += 1;
                format!("job-{}-{}", submitted_ms / 1000, table.minted)
            }
        };
        let job = Arc::new(Job {
            id,
            user: user.to_string(),
            rule: rule.clone(),
            verb: request_kind(&request),
            key,
            submitted_ms,
            priority: Priority::of(user),
            limits: shared.study.limits,
            estimate,
            quota: quota.cloned(),
            cancel: AtomicBool::new(false),
            state: Mutex::new(State { events, ..State::default() }),
            changed: Condvar::new(),
        });
        table.jobs.push(Arc::clone(&job));
        let at = table
            .waiting
            .iter()
            .position(|waiting| waiting.job.priority > job.priority)
            .unwrap_or(table.waiting.len());
        let study = Arc::clone(study);
        table.waiting.insert(at, Waiting { job: Arc::clone(&job), request, minted, study });
        start_waiting(shared, &mut table);
        Ok((job, false))
    }

    /// The units `user`'s RUNNING jobs spent so far, not yet settled: what `Request::Quota` states beside what is left.
    pub(crate) fn units_in_use(&self, user: &str) -> u64 {
        meter::in_use(&lock(&self.shared.table).jobs, user, None)
    }

    /// The job `id` of `user` under `rule`: `None` for one never submitted here, another user's, one submitted under
    /// another rule, or one no longer held.
    pub(crate) fn find(&self, id: &str, user: &str, rule: &DataRule) -> Option<Arc<Job>> {
        lock(&self.shared.table)
            .jobs
            .iter()
            .find(|job| job.id == id && job.is_of(user, rule))
            .cloned()
    }

    /// **Where the job of the run `id` is**, as the runs list states an unfinished run (`crate::study_files::runs_page`):
    /// waiting or running, a job of `user`'s under `rule` ([`Self::find`]); `None` for no such job, or one that ended
    /// (its run is finished, or it stopped and saved none).
    pub(crate) fn run_state(&self, id: &str, user: &str, rule: &DataRule) -> Option<RunStateWire> {
        let job = self.find(id, user, rule)?;
        match self.wire(&job, false).state {
            JobStateWire::Queued => Some(RunStateWire::Queued),
            JobStateWire::Running => Some(RunStateWire::Running),
            JobStateWire::Done | JobStateWire::Failed | JobStateWire::Cancelled => None,
        }
    }

    /// The refusal of an id [`Self::find`] does not know.
    pub(crate) fn unknown(id: &str) -> RefusalBacktesthub {
        RefusalBacktesthub::JobUnknown { job: id.to_string(), kept: ENDED_KEPT }
    }

    /// **Cancel `job`**: a waiting one leaves the queue and ends at once, its run never started and its run directory
    /// removed; a running one is stopped at its next point, series load or window (a `.rs` file's child is killed). An
    /// ended job changes nothing.
    pub(crate) fn cancel(&self, job: &Arc<Job>) {
        job.cancel.store(true, Ordering::Relaxed);
        let mut table = lock(&self.shared.table);
        let Some(at) = table.waiting.iter().position(|waiting| Arc::ptr_eq(&waiting.job, job))
        else {
            return;
        };
        // Its run directory, opened at submit, is removed with its `MintedRun`.
        drop(table.waiting.remove(at));
        drop(table);
        let stopped = "it was cancelled while it waited in the queue, so nothing ran".to_string();
        job.finish(Response::Refused(RefusalBacktesthub::Cancelled { stopped }.into()));
        job.settle();
    }

    /// `job` as the wire states it; `attached` only on a submit that found it waiting or running.
    pub(crate) fn wire(&self, job: &Job, attached: bool) -> JobWire {
        let units = job.units_now();
        // The queue, then the job: the order a submit locks them in.
        let table = lock(&self.shared.table);
        let place = table.waiting.iter().position(|waiting| std::ptr::eq(&*waiting.job, job));
        let state = lock(&job.state);
        drop(table);
        let (wire_state, elapsed_ms) = match (&state.answer, state.started_ms) {
            (Some((_, ended, ran_ms)), _) => (*ended, *ran_ms),
            (None, None) => (JobStateWire::Queued, 0),
            (None, Some(started_ms)) => (JobStateWire::Running, ms_since(started_ms)),
        };
        JobWire {
            job: job.id.clone(),
            verb: job.verb.to_string(),
            state: wire_state,
            submitted_ms: job.submitted_ms,
            elapsed_ms,
            attached,
            queue_position: place.map(|at| u32::try_from(at + 1).unwrap_or(u32::MAX)),
            cpu_ms: state.cost_now(None).map(|cost| cost.cpu_ms),
            peak_rss_bytes: state.cost_now(None).map(|cost| cost.peak_rss_bytes),
            units: state.started_ms.map(|_| state.charged.unwrap_or(units)),
            units_estimate: job.estimate,
            unit_cap: job.quota.as_ref().map(|quota| quota.tariff.cap),
            phases: state.phases,
        }
    }
}

/// The key of `request` from `user` while it waits or runs (the module doc's u19), over that user's strategy files:
/// `None` for a request never answered from a saved run, and so never one job with another (a request asked fresh
/// among them). The request is the saved-answer key's own basis (`super::answer_from_saved::keyed_request`), and its
/// profile's name joins it only where the answer names the profile, as a saved answer's does.
fn key_of(request: &Request, user: &str, study: &StudyDirs) -> Option<String> {
    if !may_answer_from_saved(request) {
        return None;
    }
    let (asked, name) = super::answer_from_saved::keyed_request(request)?;
    let name = name.filter(|_| super::answer_from_saved::names_profile(request));
    let files = crate::strategy_sandbox::named_file_hashes(request, &study.strategies);
    let keyed = format!("{user}\n{asked}\n{name:?}\n{}", files.join("\n"));
    Some(vike_hub_protocol::hash::sha256_hex(keyed.as_bytes()))
}

/// The run directory a request this daemon SAVES opens at submit under `user`'s runs root, its job's record first (the
/// module doc's u18), with what the runs list shows of it while it works (`super::verbs::opening`: its kind, its
/// strategy file, its series and window, so `ListRuns` and its filter by kind or file hold it before it ends): `None`
/// for a daemon that saves nothing, a request it saves nothing of, or a directory that could not be made (the run then
/// mints its own at the end, as before jobs).
fn open_run(
    request: &Request,
    user: &str,
    submitted_ms: i64,
    study: &StudyDirs,
) -> Option<MintedRun> {
    let run = match request {
        Request::Fresh(inner) => &**inner,
        request => request,
    };
    if !study.save_backtest_runs || !super::saved_run::saves(run) {
        return None;
    }
    let record = serde_json::json!({
        "user": user,
        "verb": request_kind(request),
        "submitted_ms": submitted_ms,
        "request": request,
    });
    let started_at = submitted_ms / 1000;
    let bytes = serde_json::to_vec_pretty(&record).ok()?;
    let opening = super::verbs::opening(run);
    match vike_runs::open_run(&study.runs_root, started_at, &bytes, opening.as_ref()) {
        Ok(run) => Some(MintedRun::new(run, started_at)),
        Err(e) => {
            tracing::warn!(
                "backtesthub: a job's run directory could not be opened at submit ({e}); its run is saved at its end"
            );
            None
        }
    }
}

/// Start the next waiting job (`meter`'s `next_startable`: in the queue's order, its user under its tariff's jobs at
/// once) while fewer than `runs_at_once` run (at least one), each on a thread of its own.
fn start_waiting(shared: &Arc<Shared>, table: &mut Table) {
    while table.running < shared.study.limits.runs_at_once.max(1) {
        let Some(at) = meter::next_startable(table) else { break };
        let Waiting { job, request, minted, study } = table.waiting.remove(at);
        lock(&job.state).started_ms = Some(vike_model::ClockLive.now_ms());
        table.running += 1;
        let (running, shared_ref) = (Arc::clone(&job), Arc::clone(shared));
        let spawned = thread::Builder::new()
            .name("bt-job".into())
            .spawn(move || run(&shared_ref, &running, request, minted, &study));
        if let Err(e) = spawned {
            // The closure, and the directory it held, dropped with the failed spawn.
            table.running -= 1;
            let refusal = RefusalBacktesthub::JobUnstarted { why: e.to_string() };
            job.finish(Response::Refused(refusal.into()));
            job.settle();
        }
    }
}

/// The field of a job's record ([`open_run`]'s `vike_runs::JOB_FILE`, folded into its finished run's container:
/// `vike_runs::read_job`) a reader of its run checks.
#[derive(serde::Deserialize)]
struct JobRecordUser {
    user: String,
}

/// **Whether `user` may read the finished run in `dir`** (`crate::run_summary`'s reads): the user its job's record names
/// when a job opened it (a record that does not read names nobody), else any user of the runs root it is in, which is
/// its user's (a run saved before jobs, or minted at its end). Another user's run is no run of this one's.
pub(crate) fn run_is_users(dir: &std::path::Path, user: &str) -> bool {
    match vike_runs::read_job(dir) {
        Ok(bytes) => serde_json::from_slice::<JobRecordUser>(&bytes).is_ok_and(|r| r.user == user),
        Err(e) => matches!(e, vike_runs::RunReadError::Missing { .. }),
    }
}

/// Why a NEW job of `user` may not join `jobs` (the module doc's "What is held"): the table is full, or `user`, a
/// research-cloud user, holds its [`MAX_LIVE_JOBS_PER_USER`], or the cloud's users hold their [`MAX_LIVE_JOBS_OF_USERS`];
/// `None` when it may.
fn table_full(jobs: &[Arc<Job>], user: &str) -> Option<RefusalBacktesthub> {
    let live = || jobs.iter().filter(|job| !job.ended());
    if live().count() >= MAX_LIVE_JOBS {
        return Some(RefusalBacktesthub::JobsFull { limit: MAX_LIVE_JOBS });
    }
    if user == LOCAL_USER_ID {
        return None;
    }
    if live().filter(|job| job.user == user).count() >= MAX_LIVE_JOBS_PER_USER {
        return Some(RefusalBacktesthub::UserJobsFull { limit: MAX_LIVE_JOBS_PER_USER });
    }
    (live().filter(|job| job.user != LOCAL_USER_ID).count() >= MAX_LIVE_JOBS_OF_USERS)
        .then_some(RefusalBacktesthub::CloudJobsFull { shared: MAX_LIVE_JOBS_OF_USERS })
}

/// Keep every waiting and running job and the newest [`ENDED_KEPT`] ended ones.
fn forget_ended(jobs: &mut Vec<Arc<Job>>) {
    let ended = jobs.iter().filter(|job| job.ended()).count();
    let mut drop_oldest = ended.saturating_sub(ENDED_KEPT);
    jobs.retain(|job| {
        let forget = drop_oldest > 0 && job.ended();
        drop_oldest -= usize::from(forget);
        !forget
    });
}

/// The job thread: the run as its job's over its user's `study` (its deadline, and a metered job's units, watched beside
/// it), its units settled, its answer, the retention its save left (a panic is answered in words, as a connection's
/// was), then its slot to the next waiting job. A metered job whose own cgroup could not be made runs nothing
/// (`backtest.job.unmetered`, charged nothing).
fn run(
    shared: &Arc<Shared>,
    job: &Arc<Job>,
    request: Request,
    minted: Option<MintedRun>,
    study: &StudyDirs,
) {
    // The daemon's store behind the rule of the connection that submitted it (`super::ruled_store`).
    let store = ruled_store::under(Arc::clone(&shared.store), &job.rule);
    let (store, verb) = (&store, job.verb);
    // A summarized run is held under the job's id, for its user, in the runs root that id was minted in: the reads go
    // by that id (`crate::run_summary`).
    let held = crate::run_summary::HeldAs {
        held: &study.held,
        runs_root: &study.runs_root,
        run: &job.id,
        user: &job.user,
    };
    job.open_leaf(study.job_cgroups.as_deref());
    let retention = if job.quota.is_some() && !job.in_cgroup() {
        // A metered job runs only where it is counted live and stopped (decision 0330); its directory goes with
        // `minted`.
        drop(minted);
        job.charge_nothing();
        job.finish(Response::Refused(RefusalBacktesthub::JobUnmetered.into()));
        None
    } else {
        thread::scope(|scope| {
            let watch = thread::Builder::new()
                .name("bt-deadline".into())
                .spawn_scoped(scope, || job.watch(shared));
            if let Err(e) = watch {
                tracing::warn!(job = job.id.as_str(), error = %e, "backtesthub: a job runs with no deadline watch");
            }
            let answered = running_as(Some(Arc::clone(job)), || {
                catch_unwind(AssertUnwindSafe(|| {
                    super::dispatch::handle_request(
                        request,
                        store,
                        study,
                        Some(&job.cancel),
                        minted,
                        Some(held),
                    )
                }))
            });
            let (answer, retention) = answered.unwrap_or_else(|payload| {
                let text: String =
                    vike_utility::panic::payload_text(&*payload).chars().take(400).collect();
                tracing::error!(
                    job = job.id.as_str(),
                    verb,
                    panic = text.as_str(),
                    "backtesthub: a job panicked"
                );
                // A defect of the server: its user is charged nothing.
                job.charge_nothing();
                let answer =
                    Response::Refused(RefusalBacktesthub::JobPanicked { verb, text }.into());
                (answer, None)
            });
            // Its processes end with it, and its cgroup's verdict and count are read first, then its units settled, so
            // its answer states what it was charged; inside the scope, since the answer is what releases the watch.
            job.close_leaf();
            job.settle_units();
            job.finish(answer);
            retention
        })
    };
    if let Some(retention) = retention {
        super::saved_run::prune(retention, &study.runs_root);
    }
    job.settle();
    let mut table = lock(&shared.table);
    table.running = table.running.saturating_sub(1);
    start_waiting(shared, &mut table);
}

/// Milliseconds since `since_ms`, by the daemon's clock.
fn ms_since(since_ms: i64) -> u64 {
    u64::try_from(vike_model::ClockLive.now_ms() - since_ms).unwrap_or(0)
}

impl Job {
    /// The job's id.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// Whether it is `user`'s job, submitted under `rule`: who may attach to it and read it.
    fn is_of(&self, user: &str, rule: &DataRule) -> bool {
        self.user == user && self.rule == *rule
    }

    /// Whether its run answered (or it was cancelled while it waited).
    pub(crate) fn ended(&self) -> bool {
        lock(&self.state).answer.is_some()
    }

    /// A progress frame of the job that has not ended: waiting or running, how long it has run, the promise of the
    /// next frame.
    pub(crate) fn progress(&self) -> HubProgress {
        let (state, elapsed_ms) = match lock(&self.state).started_ms {
            Some(started_ms) => (ProgressState::Running, ms_since(started_ms)),
            None => (ProgressState::Queued, 0),
        };
        HubProgress { state, elapsed_ms, next_in_ms: progress_every_ms() }
    }

    /// Wait up to `timeout` for the answer: `Some` once it is there, `None` when the wait ran out first.
    pub(crate) fn answer_within(&self, timeout: Duration) -> Option<Arc<Response>> {
        let state = lock(&self.state);
        let (state, _) = self
            .changed
            .wait_timeout_while(state, timeout, |state| state.answer.is_none())
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.answer.as_ref().map(|(answer, _, _)| Arc::clone(answer))
    }

    /// Wait until the retention after its answer ran ([`State::settled`]).
    pub(crate) fn wait_settled(&self) {
        let state = lock(&self.state);
        drop(
            self.changed
                .wait_while(state, |state| !state.settled)
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
    }

    /// The address space each sandboxed child of its run gets (`vike_sandbox::ADDRESS_SPACE_ARG`), `None` for none:
    /// in its own cgroup, which holds the whole job, none.
    pub(crate) fn child_address_space(&self) -> Option<u64> {
        self.limits.child_address_space_bytes.filter(|_| !self.in_cgroup())
    }

    /// Whether its run has a cgroup of its own (the module doc's row 4.3b).
    pub(crate) fn in_cgroup(&self) -> bool {
        lock(&self.state).leaf.is_some()
    }

    /// **Open its own cgroup under `cgroups`** as its run starts (the module doc's row 4.3b). One that cannot be opened
    /// is said, and its run goes on under the per-child caps.
    fn open_leaf(&self, cgroups: Option<&vike_sandbox::cgroup::JobCgroups>) {
        let Some(cgroups) = cgroups else { return };
        match cgroups.leaf(&self.limits.leaf()) {
            Ok(leaf) => lock(&self.state).leaf = Some(leaf),
            Err(e) => tracing::warn!(
                job = self.id.as_str(),
                error = %e,
                "backtesthub: a job's cgroup could not be made; its run keeps the per-child caps"
            ),
        }
    }

    /// **Put process `pid`, just started for its run, in its own cgroup** (none: nothing to do).
    ///
    /// # Errors
    /// The kernel's refusal: the process would run outside its job's caps, so its starter stops it.
    pub(crate) fn adopt(&self, pid: u32) -> std::io::Result<()> {
        let mut state = lock(&self.state);
        state.started_process = true;
        state.leaf.as_ref().map_or(Ok(()), |leaf| leaf.place(pid))
    }

    /// **A build its run waited for answered**, `cpu_ms` the CPU the builder says it is chargeable for (0: a cache hit,
    /// a work directory's first build): added to its CPU, and a build that compiled is a process it started.
    pub(crate) fn built(&self, cpu_ms: u64) {
        let mut state = lock(&self.state);
        state.build_cpu_ms = state.build_cpu_ms.saturating_add(cpu_ms);
        state.started_process |= cpu_ms > 0;
    }

    /// One of this daemon's threads ended its outermost [`running_as`] for it, having spent `us` of CPU.
    fn worked(&self, us: u64) {
        let mut state = lock(&self.state);
        state.daemon_cpu_us = Some(state.daemon_cpu_us.unwrap_or(0).saturating_add(us));
    }

    /// **What its run has spent so far, in UNITS** (the research-cloud units spec's 2.1: 1 unit = 1 CPU-second of
    /// the CI box): its whole CPU ([`Self::cost`]'s, of the threads that ended) rounded up ONCE, at least 1 when it started a
    /// process (a sandboxed child, a trainer, a build that compiled), else 0 (an answer from a saved run, a run in this
    /// process). Measured only: nothing charges by it yet.
    pub(crate) fn units_now(&self) -> u64 {
        lock(&self.state).units()
    }

    /// **End every process of its run at once** (`cgroup.kill` of its own cgroup): its cancel or its deadline. Without
    /// a cgroup each child's watcher kills its own.
    pub(crate) fn kill_processes(&self) {
        if let Some(leaf) = &lock(&self.state).leaf {
            leaf.kill();
        }
    }

    /// **Close its own cgroup as its run answered**: whether the kernel killed a process there past its memory (its
    /// answer is then `backtest.job.memory`) and what its processes cost are read, then every process still there is
    /// killed and the cgroup removed.
    fn close_leaf(&self) {
        let Some(leaf) = lock(&self.state).leaf.take() else { return };
        let (cost, out_of_memory) = (leaf.cost(), leaf.out_of_memory());
        // Removed outside the lock: it waits for its last process to leave.
        drop(leaf);
        let mut state = lock(&self.state);
        state.over_memory |= out_of_memory;
        if let Some(spent) = cost {
            state.cost =
                Some(RunCost { cpu_ms: spent.cpu_ms, peak_rss_bytes: spent.peak_bytes, events: 0 });
        }
    }

    /// Its run's stop flag, what a sandboxed child's watcher kills it on.
    pub(crate) fn stop_flag(&self) -> &AtomicBool {
        &self.cancel
    }

    /// Add what one of its sandboxed children cost, read where it was reaped (u26).
    pub(crate) fn charge(&self, cost: RunCost) {
        let mut state = lock(&self.state);
        state.cost = Some(state.cost.map_or(cost, |before| before.and(cost)));
    }

    /// What its run cost so far (its own cgroup's count, else its reaped children's, with this daemon's threads and its
    /// builds, and its event-passes): what its saved run's manifest records. Asked on a thread still working as it
    /// (the job thread, as it saves), that thread's CPU so far is in it too.
    pub(crate) fn cost(&self) -> Option<RunCost> {
        let in_flight = in_flight_us(self);
        lock(&self.state).cost_now(in_flight)
    }

    /// A sandboxed child of its run failed with `exit`: one that ABORTED under its cap had an allocation refused
    /// ([`ALLOCATION_REFUSED_SIGNAL`]) and makes the job's answer `backtest.job.memory`. In its own cgroup a child has
    /// no such cap: the cgroup's out-of-memory kill is the verdict ([`Self::close_leaf`]).
    pub(crate) fn child_failed(&self, exit: std::process::ExitStatus) {
        if self.child_address_space().is_some() && aborted(exit) {
            lock(&self.state).over_memory = true;
        }
    }

    /// Hold `answer`: a run stopped by its deadline, its unit cap, its user's last unit or its memory cap answers that
    /// refusal, `Failed`; any other refusal or error is `Cancelled` when its cancel was asked, else `Failed`; the rest
    /// `Done`.
    fn finish(&self, answer: Response) {
        let mut state = lock(&self.state);
        let failed = matches!(answer, Response::Error(_) | Response::Refused(_));
        let cap = self.quota.as_ref().map_or(0, |quota| quota.tariff.cap);
        let limit = if failed && state.past_deadline {
            Some(RefusalBacktesthub::Deadline { seconds: self.limits.deadline.as_secs() })
        } else if failed && state.past_unit_cap {
            Some(RefusalBacktesthub::JobUnitCap { cap })
        } else if let Some((used, credit_at)) = state.out_of_units.clone().filter(|_| failed) {
            Some(RefusalBacktesthub::UnitsRanOut { used, credit_at })
        } else if failed && state.over_memory {
            let bytes = self.limits.child_address_space_bytes.unwrap_or_default();
            Some(RefusalBacktesthub::OverMemory { mib: bytes >> 20 })
        } else {
            None
        };
        let (answer, ended) = match limit {
            Some(refusal) => (Response::Refused(refusal.into()), JobStateWire::Failed),
            None if !failed => (answer, JobStateWire::Done),
            None if self.cancel.load(Ordering::Relaxed) => (answer, JobStateWire::Cancelled),
            None => (answer, JobStateWire::Failed),
        };
        let ran_ms = state.started_ms.map_or(0, ms_since);
        state.answer = Some((Arc::new(answer), ended, ran_ms));
        self.changed.notify_all();
    }

    /// Mark the retention after the answer done.
    fn settle(&self) {
        lock(&self.state).settled = true;
        self.changed.notify_all();
    }
}

#[cfg(test)]
#[path = "jobs_tests.rs"]
mod jobs_tests;
