//! **A metered job's units** (decision 0330, the research-cloud units spec's section 3): checked at its submit, watched
//! once a second while it runs, settled once when it ends. A job of a connection under a tariff
//! (`super::super::quota::Quota`) is METERED; every other job (an own install's, the box owner's `local`) runs this
//! module's deadline alone.
//!
//! - **At submit** ([`admit`], under the table's lock): refused, nothing queued, when its estimate
//!   (`super::super::estimate`) passes its tariff's `cap` (`backtest.job.over_unit_cap`) or what its user has left
//!   beside the units its RUNNING jobs spent so far (`backtest.quota.exhausted`, NOT NOW); its user's waiting jobs
//!   reserve nothing. A request that would run the strategy in this process is refused too (`backtest.quota.unmetered`):
//!   nothing could count it live or stop it.
//! - **While it runs** ([`Job::watch`], the job's `bt-deadline` thread): every [`TICK`] its units are read; past its cap
//!   it is stopped (`backtest.job.unit_cap`), and past what its user has left beside its other running jobs
//!   (`backtest.quota.ran_out`): all of a user's running jobs see the same sum, so they stop together. A stop is the
//!   deadline's (`RunLimits::deadline`, the last guard for every job): a state flag, the job's cancel, and its cgroup's
//!   kill. The overshoot is at most one tick times the job's cores, and is never charged.
//! - **At its end** ([`Job::settle_units`]): `min(units, cap, left)` taken from its user's ledger
//!   (`super::super::quota::Quota::settle`), what [`super::Jobs::wire`] then states as its units. A job that ran
//!   nothing it answers for is charged nothing ([`Job::charge_nothing`]: an answer from a saved run, a fault of the
//!   server); a cancel while it waited settles nothing; a daemon restarted mid-run settles nothing.
//! - **Jobs at once** ([`next_startable`]): the first waiting job whose user runs fewer than its tariff's `at_once`
//!   starts; a job under no tariff has no such bound. The queue's order is kept.

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use vike_backtesthub_client::proto::Request;
use vike_backtesthub_client::refusals::RefusalBacktesthub;
use vike_model::Clock;
use vike_model::time::epoch_ms_to_utc_timestamp;

use super::super::StudyDirs;
use super::super::quota::Quota;
use super::{Job, Shared, Table, lock};

/// How often a metered job's units are read while it runs.
pub(super) const TICK: Duration = Duration::from_secs(1);

/// Why a job's watch stopped it.
enum Stop {
    Deadline,
    UnitCap,
    /// Its user's units ran out: the units it spent, and when the next are credited (UTC).
    RanOut(u64, String),
}

/// **Whether a NEW metered job of `user` estimated at `estimate` units may queue** under `quota` beside `jobs` (the
/// module doc's "At submit"), `request` and `study` its run and its user's directories.
pub(super) fn admit(
    jobs: &[Arc<Job>],
    user: &str,
    quota: &Quota,
    estimate: u64,
    request: &Request,
    study: &StudyDirs,
) -> Result<(), RefusalBacktesthub> {
    let cap = quota.tariff.cap;
    if estimate > cap {
        return Err(RefusalBacktesthub::JobOverUnitCap { estimate, cap });
    }
    let (left, next_credit_ms) = quota.left(vike_model::ClockLive.now_ms());
    let available = left.saturating_sub(in_use(jobs, user, None));
    if available < estimate {
        return Err(RefusalBacktesthub::QuotaExhausted {
            estimate,
            available,
            tariff: quota.tariff.name.clone(),
            credit_at: epoch_ms_to_utc_timestamp(next_credit_ms),
        });
    }
    if crate::strategy_sandbox::runs_in_this_process(request, &study.strategies) {
        let why =
            "it would run the strategy in the backtesthub's own process, outside a job's cgroup"
                .to_string();
        return Err(RefusalBacktesthub::Unmetered { why });
    }
    Ok(())
}

/// The units `user`'s RUNNING jobs among `jobs` spent so far, not yet settled (`except` left out): what its ledger
/// will lose when they end.
pub(super) fn in_use(jobs: &[Arc<Job>], user: &str, except: Option<&Job>) -> u64 {
    jobs.iter()
        .filter(|job| {
            job.user == user && !except.is_some_and(|e| std::ptr::eq(Arc::as_ptr(job), e))
        })
        .map(|job| {
            let state = lock(&job.state);
            let running = state.started_ms.is_some() && state.answer.is_none();
            if running && state.charged.is_none() { state.units() } else { 0 }
        })
        .fold(0, u64::saturating_add)
}

/// **The waiting job that starts next** (the module doc's "Jobs at once"): the first in the queue's order whose user
/// runs fewer of its jobs than its tariff's `at_once`; `None` when every waiting job's user is at its bound.
pub(super) fn next_startable(table: &Table) -> Option<usize> {
    table.waiting.iter().position(|waiting| {
        let Some(quota) = &waiting.job.quota else { return true };
        let at_once = usize::try_from(quota.tariff.at_once).unwrap_or(usize::MAX);
        let running = table
            .jobs
            .iter()
            .filter(|job| job.user == waiting.job.user)
            .filter(|job| {
                let state = lock(&job.state);
                state.started_ms.is_some() && state.answer.is_none()
            })
            .count();
        running < at_once
    })
}

impl Job {
    /// **Watch its run until it answers** (the module doc's "While it runs"): its deadline, and, metered, its units
    /// every [`TICK`]; a stop sets its flag, its cancel and its cgroup's kill. The job's `bt-deadline` thread.
    pub(super) fn watch(&self, shared: &Shared) {
        loop {
            let ran_ms = lock(&self.state).started_ms.map_or(0, super::ms_since);
            let deadline_ms = u64::try_from(self.limits.deadline.as_millis()).unwrap_or(u64::MAX);
            let left = Duration::from_millis(deadline_ms.saturating_sub(ran_ms));
            let wait = if self.quota.is_some() { left.min(TICK) } else { left };
            let state = lock(&self.state);
            let (state, _) = self
                .changed
                .wait_timeout_while(state, wait, |state| state.answer.is_none())
                .unwrap_or_else(PoisonError::into_inner);
            let past_deadline = state.started_ms.map_or(0, super::ms_since) >= deadline_ms;
            if state.answer.is_some() {
                return;
            }
            drop(state);
            let stop = if past_deadline { Some(Stop::Deadline) } else { self.metered_stop(shared) };
            let Some(stop) = stop else { continue };
            let mut state = lock(&self.state);
            if state.answer.is_some() {
                return;
            }
            match stop {
                Stop::Deadline => state.past_deadline = true,
                Stop::UnitCap => state.past_unit_cap = true,
                Stop::RanOut(used, credit_at) => state.out_of_units = Some((used, credit_at)),
            }
            self.cancel.store(true, Ordering::Relaxed);
            drop(state);
            self.kill_processes();
            return;
        }
    }

    /// Why a metered job stops now: it spent more than its cap, or more than its user has left beside its other running
    /// jobs; `None` for an unmetered one, and while it may go on.
    fn metered_stop(&self, shared: &Shared) -> Option<Stop> {
        let quota = self.quota.as_ref()?;
        let used = self.units_now();
        if used > quota.tariff.cap {
            return Some(Stop::UnitCap);
        }
        let others = in_use(&lock(&shared.table).jobs, &self.user, Some(self));
        let (left, next_credit_ms) = quota.left(vike_model::ClockLive.now_ms());
        (used > left.saturating_sub(others))
            .then(|| Stop::RanOut(used, epoch_ms_to_utc_timestamp(next_credit_ms)))
    }

    /// **Charge it nothing** whatever it spent: an answer from a saved run, a fault of the server (a panic, a thread or
    /// a cgroup that could not be made). Before [`Self::settle_units`].
    pub(crate) fn charge_nothing(&self) {
        lock(&self.state).free = true;
    }

    /// **Settle its units to its user's ledger as it ends** (the module doc's "At its end"): `min(units, cap, left)`,
    /// 0 when it is charged nothing; the units charged, which its wire states from then on. Nothing for an unmetered
    /// job.
    pub(crate) fn settle_units(&self) -> u64 {
        let Some(quota) = &self.quota else { return 0 };
        let mut state = lock(&self.state);
        let units = if state.free { 0 } else { state.units() };
        // Under its state's lock, so no reader counts it both in the ledger and as in use.
        let charged =
            if units == 0 { 0 } else { quota.settle(units, vike_model::ClockLive.now_ms()) };
        state.charged = Some(charged);
        charged
    }

    /// A metered job of `user` under `quota` that no queue runs: what a test of a path that settles it runs as
    /// ([`super::running_as`]).
    #[cfg(test)]
    pub(crate) fn metered(user: &str, quota: Quota) -> Arc<Job> {
        Arc::new(Job {
            id: "job-0-1".to_string(),
            user: user.to_string(),
            rule: vike_model::DataRule::default(),
            verb: "RunBacktest",
            key: None,
            submitted_ms: 0,
            priority: super::Priority::of(user),
            limits: super::RunLimits::of_this_box(),
            estimate: Some(1),
            quota: Some(quota),
            cancel: std::sync::atomic::AtomicBool::new(false),
            state: std::sync::Mutex::new(super::State::default()),
            changed: std::sync::Condvar::new(),
        })
    }
}

#[cfg(test)]
#[path = "meter_tests.rs"]
mod meter_tests;
