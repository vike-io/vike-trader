//! A JOB's wire vocabulary (decision 0078's amendment of 2026-12-10): a run submitted with
//! [`Request::SubmitJob`](crate::proto::Request::SubmitJob) is a job with an id from that moment, read and cancelled
//! by that id from any connection of its user ([`Request::JobStatus`](crate::proto::Request::JobStatus),
//! [`Request::JobResult`](crate::proto::Request::JobResult), [`Request::CancelJob`](crate::proto::Request::CancelJob)),
//! and a closed connection no longer stops it. Negotiated by [`crate::proto::FEATURE_JOBS`]. What a caller's tariff
//! leaves it to submit is [`QuotaWire`] (the research-cloud plan's row 4.6), in CPU units since protocol 11.

use serde::{Deserialize, Serialize};

/// Where a job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum JobStateWire {
    /// Waiting for its turn in its daemon's queue ([`JobWire::queue_position`]; a daemon from before the queue starts
    /// every job at once).
    Queued,
    /// Its run is running.
    Running,
    /// Its run answered: [`Request::JobResult`](crate::proto::Request::JobResult) reads the answer.
    Done,
    /// Its run answered a refusal or an error: the answer says why.
    Failed,
    /// It was cancelled before its run ended.
    Cancelled,
}

impl JobStateWire {
    /// Whether the job ended: its answer is there to read.
    #[must_use]
    pub const fn ended(self) -> bool {
        matches!(self, JobStateWire::Done | JobStateWire::Failed | JobStateWire::Cancelled)
    }
}

/// One job as its daemon holds it: [`Request::SubmitJob`](crate::proto::Request::SubmitJob)'s,
/// [`Request::JobStatus`](crate::proto::Request::JobStatus)'s and
/// [`Request::CancelJob`](crate::proto::Request::CancelJob)'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct JobWire {
    /// The job's id: the run directory it saves into when the daemon saves runs (one id from submit to the saved run,
    /// `vike_runs::open_run`), else the daemon's own.
    pub job: String,
    /// The submitted run's verb, its wire tag (`RunBacktest`, `Summarized`, …).
    pub verb: String,
    /// Where it is.
    pub state: JobStateWire,
    /// When it was submitted, unix milliseconds.
    pub submitted_ms: i64,
    /// How long it has run, or ran, in milliseconds, from its start: 0 while it waits.
    pub elapsed_ms: u64,
    /// The submit found the SAME request of the same user already waiting or running and answered that job (one job
    /// for a request sent twice, a retry or a double click): only a
    /// [`Request::SubmitJob`](crate::proto::Request::SubmitJob) answer sets it.
    pub attached: bool,
    /// Its place in the queue while it waits, 1 starting next (the owner's jobs before a user's, each in submit
    /// order); absent once it runs, and from a daemon from before the queue. Skipped when absent, like the two below,
    /// so an older reader reads the bytes it always did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_position: Option<u32>,
    /// The CPU time its run took, user and system, in milliseconds (`vike_runs::RunCost::cpu_ms`): its processes'
    /// (its own cgroup's count, live, or each sandboxed child's where it was reaped), the daemon's threads' while they
    /// worked as the job (each counted as it ends) and its builds' that compiled. Absent until any is measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u64>,
    /// The highest peak resident memory of its run's sandboxed children, in bytes (`vike_runs::RunCost::peak_rss_bytes`),
    /// absent as [`Self::cpu_ms`] is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_rss_bytes: Option<u64>,
    /// The CPU UNITS its run has spent so far (1 unit = 1 CPU-second): [`Self::cpu_ms`] rounded up once, at least 1
    /// for a job that started a process (a sandboxed child, a trainer, a build that compiled), 0 for one that started
    /// none (an answer from a saved run). Once it ended under a tariff, what was CHARGED (never past its
    /// [`Self::unit_cap`] nor what its user had left; 0 for an answer from a saved run, a cancel while it waited and a
    /// fault of the server). Absent while it waits. Skipped when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units: Option<u64>,
    /// What its submit ESTIMATED it would spend, in units (`crate::price::RunPrice::units`, the same number
    /// `Request::PriceRun` answers), so a client shows "≈ N units" from the submit answer with no extra call. Absent
    /// for a request that has no estimate (a run whose plan cannot be made). Skipped when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub units_estimate: Option<u64>,
    /// The most units it may spend, its tariff's `cap` at its submit: past it the job is stopped,
    /// `backtest.job.unit_cap`. Absent for a job under no tariff. Skipped when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_cap: Option<u64>,
    /// How long its single backtest's phases took ([`RunPhasesWire`]), once its run answered: absent for any other
    /// run, an answer from a saved run and a run that answered no report. Skipped when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phases: Option<RunPhasesWire>,
}

/// **How long a single backtest's phases took**, wall clock in milliseconds, each read at the run's stage boundaries
/// (never per bar): what is left of [`JobWire::elapsed_ms`] beside them is the job's fixed cost (its profile, its
/// strategy's build and load, a sandboxed child's start). Not deterministic, so it is a JOB's fact and never in the
/// report, its document or the saved run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct RunPhasesWire {
    /// Reading its data: the bars or the ticks, its inputs and conversion pairs, its intrabar detail.
    pub load_ms: u64,
    /// Its engine's run over them: the bar engine or the tick replay.
    pub engine_ms: u64,
    /// Building its report from the engine's record.
    pub report_ms: u64,
}

/// [`Request::Quota`](crate::proto::Request::Quota)'s answer (the research-cloud plan's row 4.6): who the connection is
/// and what its tariff leaves it. Negotiated by [`crate::proto::FEATURE_QUOTA`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct QuotaWire {
    /// The user the connection works for, its handshake's (`local` on an own install).
    pub user: String,
    /// Its tariff and the units left of it; absent: no quota (an own install, or a caller with no tariff).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tariff: Option<TariffLeftWire>,
}

/// How often a tariff's units are credited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum QuotaPeriodWire {
    /// Every UTC day at 00:00: the day's units REPLACE what was left.
    Day,
    /// Every month from the tariff's start: the month's units are ADDED to what was left.
    Month,
}

/// A caller's tariff and what is left of it now, in CPU UNITS (1 unit = 1 CPU-second of the research cloud's box,
/// measured per job, decision 0330). A job is charged what it spent when it ends, never past its tariff's
/// [`Self::cap`] nor past what is left; a repeat answered from a saved run costs nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct TariffLeftWire {
    /// The tariff's name, the word the server's table holds it under.
    pub name: String,
    /// The units left now, the user's running jobs not yet charged (they are [`Self::units_in_use`]): a job estimated
    /// at more than this minus those is refused, `backtest.quota.exhausted`.
    pub units_left: u64,
    /// The units credited at [`Self::next_credit_ms`] and at each period after it.
    pub units_per_credit: u64,
    /// When the next units are credited, unix milliseconds (UTC).
    pub next_credit_ms: i64,
    /// How often they are credited: a day's replace what was left, a month's are added to it.
    pub period: QuotaPeriodWire,
    /// How many of the user's jobs RUN at once; the rest wait in the queue.
    pub at_once: u32,
    /// The most units one job may spend: past it the job is stopped, `backtest.job.unit_cap`.
    pub cap: u64,
    /// The units the user's RUNNING jobs have spent so far, charged when each ends.
    pub units_in_use: u64,
}
