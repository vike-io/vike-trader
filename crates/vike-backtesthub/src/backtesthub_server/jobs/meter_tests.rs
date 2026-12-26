//! A metered job's units with no run behind them: the submit's checks (`admit`), the 1-second watch stopping a job past
//! its cap or past its user's last unit (two jobs of one user together), the settle never charging past the cap or
//! what is left, and a tariff's jobs at once letting another user's later job start first.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use vike_backtesthub_client::proto::{Request, Response};
use vike_backtesthub_client::refusals::RefusalBacktesthub;
use vike_config::tariffs::{QuotaPeriod, Tariff};
use vike_model::Clock;
use vike_runs::RunCost;

use super::super::{Job, Shared, State, Table, Waiting};
use super::{admit, in_use, next_startable};
use crate::backtesthub_server::StudyDirs;
use crate::backtesthub_server::quota::{Quota, UNITS_FILE};

/// `user`'s quota of `units` a month, `cap` a job, `at_once` at once, its ledger in `home`.
fn quota(home: &std::path::Path, units: u64, cap: u64, at_once: u32) -> Quota {
    let tariff = Tariff {
        name: "plus".to_string(),
        id: "plus".to_string(),
        units,
        period: QuotaPeriod::Month,
        at_once,
        cap,
    };
    Quota { tariff, ledger: home.join(UNITS_FILE) }
}

/// A metered job of `user` RUNNING, having started a process and spent `cpu_ms`.
fn running(user: &str, quota: &Quota, cpu_ms: u64) -> Arc<Job> {
    let job = Job::metered(user, quota.clone());
    job.adopt(4242).expect("no cgroup: nothing to place");
    job.charge(RunCost { cpu_ms, peak_rss_bytes: 0, events: 0 });
    lock_state(&job).started_ms = Some(vike_model::ClockLive.now_ms());
    job
}

fn lock_state(job: &Job) -> std::sync::MutexGuard<'_, State> {
    job.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The jobs' daemon around `jobs`, every one in its table.
fn shared_of(jobs: &[Arc<Job>]) -> Arc<Shared> {
    Arc::new(Shared {
        store: Arc::new(vike_data::HistoryStoreMemory::new()),
        study: Arc::new(StudyDirs::working_directory()),
        table: Mutex::new(Table { jobs: jobs.to_vec(), ..Table::default() }),
    })
}

/// Every one of `jobs`' watches run AT ONCE to its stop, then each run's answer (a cancelled run's): the answers' ids
/// as the jobs hold them, and how long the watches took, ms.
fn watched(jobs: &[&Arc<Job>], shared: &Arc<Shared>) -> (Vec<String>, i64) {
    let from = vike_model::ClockLive.now_ms();
    let watches: Vec<_> = jobs
        .iter()
        .map(|job| {
            let (watching, daemon) = (Arc::clone(job), Arc::clone(shared));
            std::thread::spawn(move || watching.watch(&daemon))
        })
        .collect();
    for watch in watches {
        watch.join().expect("the watch");
    }
    let took = vike_model::ClockLive.now_ms() - from;
    let ids = jobs
        .iter()
        .map(|job| {
            assert!(job.cancel.load(Ordering::Relaxed), "a stop sets the job's cancel");
            let stopped = "it was stopped".to_string();
            job.finish(Response::Refused(RefusalBacktesthub::Cancelled { stopped }.into()));
            let answer = job.answer_within(std::time::Duration::ZERO).expect("answered");
            let Response::Refused(refusal) = &*answer else { panic!("a refusal: {answer:?}") };
            refusal.id.clone()
        })
        .collect();
    (ids, took)
}

/// **At submit** (the units spec's 3.2): an estimate past the cap is refused naming both; past what is left beside the
/// user's RUNNING jobs (another user's not counted) refused NOT NOW naming what is available; within both a request
/// that runs here is refused as unmetered.
#[test]
fn admit_refuses_past_the_cap_and_past_what_is_left_beside_running_jobs() {
    let home = tempfile::tempdir().expect("a home");
    let quota = quota(home.path(), 10, 4, 2);
    let study = StudyDirs::working_directory();
    let request = Request::Ping;
    let refused = admit(&[], "bob", &quota, 5, &request, &study).unwrap_err();
    assert_eq!(refused, RefusalBacktesthub::JobOverUnitCap { estimate: 5, cap: 4 });
    let jobs = [running("bob", &quota, 7_200), running("carol", &quota, 9_000)];
    assert_eq!(in_use(&jobs, "bob", None), 8, "7.2 CPU-s rounds up once");
    let refused = admit(&jobs, "bob", &quota, 3, &request, &study).unwrap_err();
    assert!(
        matches!(refused, RefusalBacktesthub::QuotaExhausted { estimate: 3, available: 2, .. }),
        "{refused:?}"
    );
    assert_eq!(refused.id().failure_outcome(), vike_utility::errors::FailureOutcome::NotNow);
    assert_eq!(admit(&jobs, "bob", &quota, 2, &request, &study), Ok(()), "a ping runs no strategy");
    let files = tempfile::tempdir().expect("a folder");
    let draft = crate::test_support::rhai_draft_profile(files.path(), "fn on_bar() {}");
    let roots = vike_strategy::file::scan::StrategyRoots::mine_only(files.path().to_path_buf());
    let here = StudyDirs { strategies: crate::studio_run::StrategyFiles::hub(roots), ..study };
    let refused = admit(&jobs, "bob", &quota, 2, &Request::RunBacktest(draft), &here).unwrap_err();
    assert!(matches!(refused, RefusalBacktesthub::Unmetered { .. }), "{refused:?}");
}

/// **A running job past its cap is stopped within two ticks** (the units spec's 3.3) and answers
/// `backtest.job.unit_cap`; it is charged its cap, never what it spent past it.
#[test]
fn a_running_job_past_its_cap_stops_within_two_ticks_charged_its_cap() {
    let home = tempfile::tempdir().expect("a home");
    let quota = quota(home.path(), 100, 5, 2);
    let job = running("bob", &quota, 6_500);
    let shared = shared_of(&[Arc::clone(&job)]);
    let (ids, took) = watched(&[&job], &shared);
    assert_eq!(ids, ["backtest.job.unit_cap"]);
    assert!(took < 2 * 1_000 + 500, "stopped at its first tick: {took} ms");
    assert_eq!(job.settle_units(), 5, "7 units spent, its cap charged");
    assert_eq!(quota.left(vike_model::ClockLive.now_ms()).0, 95);
}

/// **Two jobs of one user stop together when its units run out** (the units spec's 3.3): each sees the other's units
/// beside what is left, so both stop; settled one after the other, the ledger never goes below zero.
#[test]
fn two_jobs_of_one_user_stop_together_when_its_units_run_out() {
    let home = tempfile::tempdir().expect("a home");
    let quota = quota(home.path(), 10, 60, 2);
    let (first, second) = (running("bob", &quota, 5_500), running("bob", &quota, 5_100));
    let shared = shared_of(&[Arc::clone(&first), Arc::clone(&second)]);
    let (ids, _) = watched(&[&first, &second], &shared);
    assert_eq!(ids, ["backtest.quota.ran_out", "backtest.quota.ran_out"]);
    assert_eq!(first.settle_units(), 6, "within what was left");
    assert_eq!(second.settle_units(), 4, "what was left, never below zero");
    assert_eq!(quota.left(vike_model::ClockLive.now_ms()).0, 0);
}

/// **A job within its cap and what is left goes on** until it answers: the watch ends with it, nothing stopped.
#[test]
fn a_job_within_its_cap_and_what_is_left_is_not_stopped() {
    let home = tempfile::tempdir().expect("a home");
    let quota = quota(home.path(), 10, 5, 2);
    let job = running("bob", &quota, 4_200);
    let shared = shared_of(&[Arc::clone(&job)]);
    let (watching, daemon) = (Arc::clone(&job), Arc::clone(&shared));
    let watch = std::thread::spawn(move || watching.watch(&daemon));
    std::thread::sleep(std::time::Duration::from_millis(1_500));
    job.finish(Response::Pong);
    watch.join().expect("the watch ends with the answer");
    assert!(!job.cancel.load(Ordering::Relaxed), "nothing stopped it");
    assert_eq!(job.settle_units(), 5);
}

/// **Jobs at once** (the units spec's 3.5): `at_once = 1` holds a user's second job while its first runs and lets
/// another user's LATER job start first; a job under no tariff has no such bound.
#[test]
fn at_once_one_lets_another_users_later_job_start_first() {
    let home = tempfile::tempdir().expect("a home");
    let one = quota(home.path(), 100, 60, 1);
    let first = running("bob", &one, 0);
    let (second, carols) = (Job::metered("bob", one.clone()), Job::metered("carol", one));
    let waiting = |job: &Arc<Job>| Waiting {
        job: Arc::clone(job),
        request: Request::Ping,
        minted: None,
        study: Arc::new(StudyDirs::working_directory()),
    };
    let mut table = Table {
        jobs: vec![Arc::clone(&first), Arc::clone(&second), Arc::clone(&carols)],
        waiting: vec![waiting(&second), waiting(&carols)],
        ..Table::default()
    };
    assert_eq!(next_startable(&table), Some(1), "carol's later job, bob running his one");
    first.finish(Response::Pong);
    assert_eq!(next_startable(&table), Some(0), "bob's first ended: his second starts, in order");
    table.waiting.clear();
    assert_eq!(next_startable(&table), None, "nothing waits");
}

/// **A metered job counted live in its OWN cgroup is stopped there past its cap** (the units spec's 3.3 over row
/// 4.3b): the watch reads the leaf's `cpu.stat` while the job runs, stops it at its first tick past the cap, and kills
/// every process of the leaf at once (`cgroup.kill`); closed, its units are the leaf's count, charged its cap. Over a
/// FAKE cgroup folder (plain files where the kernel's are); the kernel's half is `crates/vike-sandbox/tests/job_cgroup.rs`'s.
#[cfg(unix)]
#[test]
fn a_job_in_its_own_cgroup_past_its_cap_is_stopped_and_its_cgroup_killed() {
    let root = tempfile::tempdir().expect("scratch");
    let me = std::process::id();
    let fake =
        [("cgroup.controllers", "cpu memory pids"), ("cgroup.kill", ""), ("memory.peak", "0")];
    for (file, text) in fake.into_iter().chain([("cgroup.procs", &*me.to_string())]) {
        std::fs::write(root.path().join(file), text).expect("a fake cgroup file");
    }
    let cgroups = vike_sandbox::cgroup::JobCgroups::claim_in(root.path(), me).expect("claimed");
    let home = tempfile::tempdir().expect("a home");
    let quota = quota(home.path(), 100, 5, 1);
    let job = Job::metered("bob", quota.clone());
    job.open_leaf(Some(&cgroups));
    assert!(job.in_cgroup(), "its own cgroup");
    job.adopt(4242).expect("placed");
    let leaf = root.path().join("jobs").join("job-1");
    std::fs::write(leaf.join("cpu.stat"), "usage_usec 7000000\n").expect("cpu.stat");
    lock_state(&job).started_ms = Some(vike_model::ClockLive.now_ms());
    assert_eq!(job.units_now(), 7, "live, from its cgroup");
    let shared = shared_of(&[Arc::clone(&job)]);
    let (watching, daemon) = (Arc::clone(&job), Arc::clone(&shared));
    std::thread::spawn(move || watching.watch(&daemon)).join().expect("the watch");
    assert!(job.cancel.load(Ordering::Relaxed), "stopped");
    let killed = std::fs::read_to_string(leaf.join("cgroup.kill")).expect("cgroup.kill");
    assert_eq!(killed.trim(), "1", "every process of its cgroup killed at once");
    job.close_leaf();
    assert_eq!(job.settle_units(), 5, "7 units spent, its cap charged");
    let stopped = "it was stopped".to_string();
    job.finish(Response::Refused(RefusalBacktesthub::Cancelled { stopped }.into()));
    let answer = job.answer_within(std::time::Duration::ZERO).expect("answered");
    let Response::Refused(refusal) = &*answer else { panic!("a refusal: {answer:?}") };
    assert_eq!(refusal.id, "backtest.job.unit_cap");
}
