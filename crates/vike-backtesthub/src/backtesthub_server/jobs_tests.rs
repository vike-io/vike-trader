//! The jobs in this process, no socket: a run is answered its id at once and its answer when it ends, saved INTO the
//! run directory its submit opened (one id from submit to the saved run); a request that is no run is refused; a job
//! is its user's alone; the queue (one run at a time here, the owner's first, a waiting job's cancel) and the
//! deadline. The wire half (a closed connection that stops nothing, a cancel by id, one job for a request sent twice)
//! is `crates/vike-backtesthub/tests/backtesthub_cancel.rs`'s; a sandboxed child's memory cap, its deadline's kill and
//! its cost are `crates/vike-backend/tests/strategy_file_run.rs`'s, where the child's binary exists.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use vike_backtesthub_client::job::JobStateWire;
use vike_backtesthub_client::proto::{Request, Response};
use vike_backtesthub_client::refusals::RefusalBacktesthub;
use vike_data::{HistoryStore, HistoryStoreError, HistoryStoreMemory, TimestampRange};
use vike_hub_protocol::access::LOCAL_USER_ID;
use vike_marketdata::Bar;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{DataRule, SeriesOrigin, SymbolProperties, Venue};

use super::{Job, Jobs};
use crate::backtesthub_server::{RunLimits, StudyDirs};
use crate::scratch_runs::ScratchRuns;
use crate::studio_run::StrategyFiles;

/// A store of 400 one-minute BTCUSDT bars.
fn seeded() -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    let bars = vike_studio_core::test_support::walk::random_walk_bars(400, 60_000, Some("BTCUSDT"));
    let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
    store
        .append_bars(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", minute, &bars, None)
        .expect("seed");
    Arc::new(store)
}

/// A Studio run of an editor buffer, as the Studio sends one since row 5.4: its DRAFT saved under `strategies`, and
/// a `RunBacktest` of that file.
fn studio_run(strategies: &std::path::Path) -> Request {
    let buffer = vike_studio_core::test_support::cross_script::LONG_CROSS_SCRIPT;
    Request::RunBacktest(crate::test_support::rhai_draft_profile(strategies, buffer))
}

/// A daemon's directories over the strategies folder `strategies`.
fn reading(strategies: &std::path::Path) -> StudyDirs {
    let roots = vike_strategy::file::scan::StrategyRoots::mine_only(strategies.to_path_buf());
    StudyDirs { strategies: StrategyFiles::hub(roots), ..StudyDirs::working_directory() }
}

/// **One id from submit to the saved run** (u18): the submit opens the run directory with the job's record first, the
/// answer comes when the run ends, and the run is saved into that very directory.
#[test]
fn a_job_is_saved_into_the_run_its_submit_opened() {
    let (runs, files) = (ScratchRuns::new(), tempfile::tempdir().expect("a folder"));
    let study = Arc::new(StudyDirs {
        runs_root: runs.path().to_path_buf(),
        save_backtest_runs: true,
        ..reading(files.path())
    });
    let jobs = Jobs::new(seeded(), Arc::clone(&study));
    let (job, attached) = jobs
        .submit(studio_run(files.path()), LOCAL_USER_ID, &study, None, &DataRule::default())
        .expect("a run is a job");
    assert!(!attached, "the first submit is a job of its own");
    let dir = runs.path().join(job.id());
    assert!(vike_runs::run_exists(&dir), "opened at submit");
    let answer = job.answer_within(Duration::from_secs(120)).expect("the run ends");
    assert!(matches!(*answer, Response::Report(_)), "the run answers: {answer:?}");
    job.wait_settled();
    let wire = jobs.wire(&job, false);
    assert_eq!(wire.state, JobStateWire::Done);
    // ...and how long its phases took, beside its answer and never in it (`super::record_phases`).
    assert!(wire.phases.is_some(), "a single backtest's job states its phases: {wire:?}");
    let scanned = vike_runs::scan_runs(runs.path());
    let saved: Vec<String> = scanned.runs.iter().map(|run| run.run_id.clone()).collect();
    assert_eq!(saved, [job.id().to_string()], "saved under the job's id, and nowhere else");
    // Its record, written at submit, is folded into the finished run's sections (`vike_runs::read_job`).
    let record: serde_json::Value =
        serde_json::from_slice(&vike_runs::read_job(&dir).unwrap()).unwrap();
    assert_eq!(record["user"], LOCAL_USER_ID, "{record}");
    assert!(vike_runs::read_run_file(&dir, vike_runs::JOB_FILE).is_err(), "the record's file went");
    assert!(record.get("request").is_none(), "the request is the run's config again: {record}");
    // Its manifest records the event-passes its submit counted, with the CPU it spent: this run is in process, so its
    // job thread's (the research-cloud units spec's 2.2 b), which only Linux reads.
    if cfg!(target_os = "linux") {
        let cost = scanned.runs[0].manifest.cost.expect("its job thread's CPU, measured");
        assert!(cost.events > 0, "its event-passes are recorded: {cost:?}");
        assert_eq!(job.units_now(), 0, "it started no process: no unit");
    }
}

/// **A thread working as its job is counted ONCE, however nested** (the research-cloud units spec's 2.2 b): the CPU a
/// thread spends in its outermost `running_as` is added to its job as it ends, an inner one adding nothing, and asked
/// on that thread while it works the cost holds it too. And the UNITS rule (2.1): none for a job that started no
/// process, then the whole CPU rounded up once, at least 1.
#[cfg(target_os = "linux")]
#[test]
fn a_thread_working_as_its_job_is_counted_once_and_units_need_a_process() {
    use std::sync::atomic::AtomicBool;

    use super::running_as;

    let job = Arc::new(Job {
        id: "job-0-1".to_string(),
        user: LOCAL_USER_ID.to_string(),
        rule: DataRule::default(),
        verb: "RunBacktest",
        key: None,
        submitted_ms: 0,
        priority: super::Priority::of(LOCAL_USER_ID),
        limits: RunLimits::of_this_box(),
        estimate: None,
        quota: None,
        cancel: AtomicBool::new(false),
        state: Mutex::new(super::State::default()),
        changed: Condvar::new(),
    });
    let thread_us = || vike_sandbox::thread_cpu_us().expect("Linux reads a thread's CPU");
    let burn = |us: u64| {
        let from = thread_us();
        while thread_us() - from < us {}
    };
    let in_flight = running_as(Some(Arc::clone(&job)), || {
        running_as(Some(Arc::clone(&job)), || burn(300_000));
        job.cost().expect("measured while it works").cpu_ms
    });
    assert!(in_flight >= 300, "the working thread's own CPU, asked on it: {in_flight} ms");
    let spent = job.cost().expect("measured").cpu_ms;
    assert!(
        (300..600).contains(&spent),
        "300 ms burned in two nested calls, counted once: {spent} ms"
    );
    assert_eq!(job.units_now(), 0, "no process started: no unit, whatever the CPU");
    job.adopt(4242).expect("no cgroup: nothing to place");
    assert_eq!(job.units_now(), 1, "a process started: its CPU, under a second, is one unit");
    job.built(1_800);
    assert_eq!(
        job.units_now(),
        3,
        "a build's 1.8 s added: {} ms rounds up once",
        job.cost().unwrap().cpu_ms
    );
}

/// **A SUMMARIZED single backtest's job states its phases too** (`super::record_phases`), as the plain verb's does: what
/// a client's default answer of a fresh run reads them from (`BacktesthubClient::last_run_phases`).
#[test]
fn a_summarized_runs_job_states_its_phases() {
    let files = tempfile::tempdir().expect("a strategies folder");
    let study = Arc::new(reading(files.path()));
    let jobs = Jobs::new(seeded(), Arc::clone(&study));
    let run = Request::Summarized(Box::new(studio_run(files.path())));
    let (job, _) =
        jobs.submit(run, LOCAL_USER_ID, &study, None, &DataRule::default()).expect("a job");
    let answer = job.answer_within(Duration::from_secs(120)).expect("the run ends");
    assert!(matches!(*answer, Response::RunSummary(_)), "the run answers its summary: {answer:?}");
    let wire = jobs.wire(&job, false);
    assert!(wire.phases.is_some(), "a summarized backtest's job states its phases: {wire:?}");
}

/// A request that is no run is refused as a job, and a job is its user's alone: another user's id is unknown.
#[test]
fn only_a_run_is_a_job_and_only_its_user_reads_it() {
    let files = tempfile::tempdir().expect("a strategies folder");
    let study = Arc::new(reading(files.path()));
    let jobs = Jobs::new(seeded(), Arc::clone(&study));
    let refused = jobs
        .submit(Request::ListStrategies, LOCAL_USER_ID, &study, None, &DataRule::default())
        .err();
    assert_eq!(refused, Some(RefusalBacktesthub::NotARun { verb: "ListStrategies" }));
    let (job, _) = jobs
        .submit(studio_run(files.path()), LOCAL_USER_ID, &study, None, &DataRule::default())
        .expect("a run is a job");
    assert!(
        job.id().starts_with("job-"),
        "a daemon that saves nothing names its own: {}",
        job.id()
    );
    assert!(jobs.find(job.id(), LOCAL_USER_ID, &DataRule::default()).is_some());
    assert!(
        jobs.find(job.id(), "someone-else", &DataRule::default()).is_none(),
        "another user's job is unknown"
    );
    assert!(job.answer_within(Duration::from_secs(120)).is_some(), "the run ends");
}

/// **A job is its user's, in its user's home** (the cloud plan's row 10.4): a job the door submits for `u42` opens,
/// runs and saves under `u42`'s runs root, never the daemon's own; neither `u43` nor the box's owner finds it by its id
/// (so `JobStatus`, `JobResult` and `CancelJob` answer it as unknown), and the same request of `u43` is a job of its own.
#[test]
fn a_job_runs_in_its_users_home_and_no_other_user_reaches_it() {
    let (own, u42_runs, files) =
        (ScratchRuns::new(), ScratchRuns::new(), tempfile::tempdir().expect("a folder"));
    let daemon = Arc::new(StudyDirs {
        runs_root: own.path().to_path_buf(),
        save_backtest_runs: true,
        ..reading(files.path())
    });
    let u42 = Arc::new(StudyDirs { runs_root: u42_runs.path().to_path_buf(), ..(*daemon).clone() });
    let jobs = Jobs::new(seeded(), Arc::clone(&daemon));
    let (run, open) = (studio_run(files.path()), DataRule::default());
    let (job, _) = jobs.submit(run.clone(), "u42", &u42, None, &open).expect("a run is a job");
    assert!(vike_runs::run_exists(&u42_runs.path().join(job.id())), "opened in u42's home");
    assert!(jobs.find(job.id(), "u42", &open).is_some());
    assert!(jobs.find(job.id(), "u43", &open).is_none(), "another user's job is unknown to u43");
    assert!(jobs.find(job.id(), LOCAL_USER_ID, &open).is_none(), "and to the box's owner");
    let (other, attached) = jobs.submit(run, "u43", &daemon, None, &open).expect("a run is a job");
    // Its own job, though its id may be the same word: each user's runs root mints its own ids, and a job is found by
    // its id AND its user.
    assert!(!attached && !Arc::ptr_eq(&other, &job), "the same request of u43 is a job of its own");
    for job in [&job, &other] {
        assert!(job.answer_within(Duration::from_secs(120)).is_some(), "the run ends");
        job.wait_settled();
    }
    let saved = |root: &std::path::Path| -> Vec<String> {
        vike_runs::scan_runs(root).runs.iter().map(|run| run.run_id.clone()).collect()
    };
    assert_eq!(saved(u42_runs.path()), [job.id().to_string()], "saved in u42's home");
    assert_eq!(saved(own.path()), [other.id().to_string()], "u42's run is not in the daemon's own");
}

/// A job runs under the rule of the connection that submitted it (the research cloud's row 9.1): its reads of a closed
/// provider are refused by name, and a connection under another rule neither finds it nor attaches to it.
#[test]
fn a_job_runs_and_is_read_under_its_connections_rule() {
    let files = tempfile::tempdir().expect("a strategies folder");
    let study = Arc::new(reading(files.path()));
    let jobs = Jobs::new(seeded(), Arc::clone(&study));
    let closed = DataRule::parse("binance").expect("a rule");
    let open = DataRule::default();
    let (job, _) =
        jobs.submit(studio_run(files.path()), LOCAL_USER_ID, &study, None, &closed).expect("a job");
    assert!(jobs.find(job.id(), LOCAL_USER_ID, &closed).is_some(), "its own rule reads it");
    assert!(jobs.find(job.id(), LOCAL_USER_ID, &open).is_none(), "another rule's job is unknown");
    let answer = job.answer_within(Duration::from_secs(120)).expect("the run ends");
    let shown = format!("{answer:?}");
    assert!(shown.contains("data.rule.provider_closed"), "refused by name, never empty: {shown}");
    let (again, attached) =
        jobs.submit(studio_run(files.path()), LOCAL_USER_ID, &study, None, &open).expect("a job");
    assert!(!attached && again.id() != job.id(), "an open connection's run is a job of its own");
    let answer = again.answer_within(Duration::from_secs(120)).expect("the run ends");
    assert!(matches!(*answer, Response::Report(_)), "the open rule reads the bars: {answer:?}");
}

/// A store whose `load_bars` of a symbol waits until the test OPENS it (`*` opens every one), then sleeps `delay` and
/// counts the read, answering ten flat hourly bars: a run holds its slot while it waits. Properties: none.
#[derive(Default)]
struct Gated {
    open: Mutex<Vec<String>>,
    opened: Condvar,
    delay: Duration,
    reads: AtomicUsize,
}

impl Gated {
    fn open(&self, symbol: &str) {
        self.open.lock().expect("the gate").push(symbol.to_string());
        self.opened.notify_all();
    }
}

impl HistoryStore for Gated {
    fn load_bars(
        &self,
        _v: SeriesOrigin,
        symbol: &str,
        _i: BarInterval,
        _r: TimestampRange,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        let open = self.open.lock().expect("the gate");
        drop(
            self.opened
                .wait_while(open, |open| !open.iter().any(|s| s == symbol || s == "*"))
                .expect("the gate"),
        );
        std::thread::sleep(self.delay);
        self.reads.fetch_add(1, Ordering::SeqCst);
        let flat = |i: i64| Bar {
            timestamp: i * 3_600_000,
            open: 100.0,
            high: 100.0,
            low: 100.0,
            close: 100.0,
            volume: 0.0,
            symbol: None,
        };
        Ok((0..10).map(flat).collect())
    }
    fn scan_symbol_properties(
        &self,
        _v: SeriesOrigin,
        _s: &str,
        _r: TimestampRange,
    ) -> Result<Vec<(i64, SymbolProperties)>, HistoryStoreError> {
        Ok(Vec::new())
    }
    vike_data::hist_store_stubs!(inert: writes, scan_quotes, scan_trades, scan_book_updates,
        scan_equity, scan_exec_fills, scan_exec_orders);
}

/// A bar-mode `buy_hold` backtest over `symbols`, one `load_bars` each, one after another.
fn backtest_of(symbols: &[&str]) -> Request {
    let names: Vec<String> = symbols.iter().map(|s| format!("\"{s}\"")).collect();
    Request::RunBacktest(format!(
        r#"
name = "queue_probe"

[data]
venue = "user"
symbols = [{}]
kind = "bar"
interval = "1h"
from = "0"
to = "36000000"

[account]
initial_capital = 1000000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
symbol = "{}"
"#,
        names.join(", "),
        symbols[0]
    ))
}

/// The jobs of a daemon over `store` under `limits`, its `.rs` files the shipped ones built in this process, and the
/// directories every user's job of these tests runs over.
fn jobs_over(store: &Arc<Gated>, limits: RunLimits) -> (Jobs, Arc<StudyDirs>) {
    let study = Arc::new(StudyDirs {
        strategies: StrategyFiles::stand_in(vike_strategy_lab::stand_in),
        limits,
        ..StudyDirs::working_directory()
    });
    let store = Arc::clone(store) as Arc<dyn HistoryStore + Send + Sync>;
    (Jobs::new(store, Arc::clone(&study)), study)
}

/// `job`'s state and place in the queue, as `JobStatus` states them.
fn where_is(jobs: &Jobs, job: &Job) -> (JobStateWire, Option<u32>) {
    let wire = jobs.wire(job, false);
    (wire.state, wire.queue_position)
}

/// **N+1 jobs: one waits, then runs; the owner's first; a waiting job's cancel removes it.** One run at a time: the
/// owner's first job runs and holds its slot (its series is closed); a user's job and then the owner's second wait,
/// the owner's AHEAD of the user's submitted before it. The first ends, its slot goes to the owner's second, never the
/// user's; the user's, cancelled while it waits, ends at once and nothing of it runs.
#[test]
fn one_more_job_than_slots_waits_its_turn_the_owners_first() {
    let store = Arc::new(Gated::default());
    let limits = RunLimits { runs_at_once: 1, ..RunLimits::of_this_box() };
    let (jobs, study) = jobs_over(&store, limits);
    let open = DataRule::default();
    let (first, _) =
        jobs.submit(backtest_of(&["A"]), LOCAL_USER_ID, &study, None, &open).expect("a job");
    let (users, _) =
        jobs.submit(backtest_of(&["B"]), "someone-else", &study, None, &open).expect("a job");
    let (second, _) =
        jobs.submit(backtest_of(&["C"]), LOCAL_USER_ID, &study, None, &open).expect("a job");
    assert_eq!(where_is(&jobs, &first), (JobStateWire::Running, None), "one runs");
    assert_eq!(where_is(&jobs, &second), (JobStateWire::Queued, Some(1)), "the owner's next");
    assert_eq!(where_is(&jobs, &users), (JobStateWire::Queued, Some(2)), "the user's after it");

    store.open("A");
    assert!(
        matches!(
            first.answer_within(Duration::from_secs(120)).as_deref(),
            Some(Response::Report(_))
        ),
        "the first runs to its report"
    );
    let started = (0..3000).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        where_is(&jobs, &second).0 == JobStateWire::Running
    });
    assert!(started, "the freed slot goes to the owner's waiting job");
    assert_eq!(where_is(&jobs, &users), (JobStateWire::Queued, Some(1)), "the user's still waits");

    jobs.cancel(&users);
    assert_eq!(
        where_is(&jobs, &users),
        (JobStateWire::Cancelled, None),
        "out of the queue at once"
    );
    match users.answer_within(Duration::ZERO).as_deref() {
        Some(Response::Refused(refusal)) => assert_eq!(refusal.id, "backtest.job.cancelled"),
        other => panic!("a waiting job's cancel answers the cancellation: {other:?}"),
    }
    store.open("C");
    assert!(matches!(
        second.answer_within(Duration::from_secs(120)).as_deref(),
        Some(Response::Report(_))
    ));
    assert_eq!(store.reads.load(Ordering::SeqCst), 2, "the cancelled job read nothing");
}

/// **The runs list states an unfinished run by its job** (`Jobs::run_state`, what `ListRuns` asks): one run at a time,
/// the running job's run lists `Running` and the waiting one's `Queued`, both opened at submit; another user's job is
/// not this user's, and a run no job runs (a daemon stopped under it) lists `Stopped`. Once the jobs end, their runs
/// list `Finished`.
#[test]
fn the_runs_list_states_an_unfinished_run_by_its_job() {
    use vike_backtesthub_client::study::RunStateWire;
    let store = Arc::new(Gated::default());
    let runs = ScratchRuns::new();
    let study = Arc::new(StudyDirs {
        strategies: StrategyFiles::stand_in(vike_strategy_lab::stand_in),
        limits: RunLimits { runs_at_once: 1, ..RunLimits::of_this_box() },
        runs_root: runs.path().to_path_buf(),
        save_backtest_runs: true,
        ..StudyDirs::working_directory()
    });
    let store_dyn = Arc::clone(&store) as Arc<dyn HistoryStore + Send + Sync>;
    let jobs = Jobs::new(store_dyn, Arc::clone(&study));
    let open = DataRule::default();
    let (running, _) =
        jobs.submit(backtest_of(&["A"]), LOCAL_USER_ID, &study, None, &open).expect("a job");
    let (queued, _) =
        jobs.submit(backtest_of(&["B"]), LOCAL_USER_ID, &study, None, &open).expect("a job");
    let stopped = vike_runs::create_run_dir(runs.path(), 1_000, None).expect("a run").run_id;
    let states = |user: &str| -> Vec<(String, RunStateWire)> {
        let all = vike_runs::RunFilter::default();
        let live = |id: &str| jobs.run_state(id, user, &open);
        crate::study_files::runs_page(runs.path(), &all, Default::default(), 0, 0, false, live)
            .runs
            .into_iter()
            .map(|row| (row.run_id, row.state))
            .collect()
    };
    let mine = states(LOCAL_USER_ID);
    let state_of = |id: &str| mine.iter().find(|(run, _)| run == id).map(|(_, state)| *state);
    assert_eq!(state_of(running.id()), Some(RunStateWire::Running), "{mine:?}");
    assert_eq!(state_of(queued.id()), Some(RunStateWire::Queued), "{mine:?}");
    assert_eq!(state_of(&stopped), Some(RunStateWire::Stopped), "{mine:?}");
    assert!(
        states("someone-else").iter().all(|(_, state)| *state == RunStateWire::Stopped),
        "another user's list knows none of these jobs"
    );
    store.open("*");
    for job in [&running, &queued] {
        assert!(job.answer_within(Duration::from_secs(120)).is_some(), "the job ends");
        job.wait_settled();
    }
    let ended = states(LOCAL_USER_ID);
    let finished = ended.iter().filter(|(_, state)| *state == RunStateWire::Finished).count();
    assert_eq!(finished, 2, "{ended:?}");
}

/// **A running job's run lists its kind and file before it ends, to its user alone** (`super::super::verbs`'
/// `opening`, written at submit): the owner's walk-forward, held at its first series, lists `Running` as a walk-forward
/// of its file with its profile's series and interval and no number, and a filter by its kind or by its file finds it.
/// Another user's running backtest opened its run in that user's own home (`StudyDirs::for_user`), so it is no row of
/// the owner's list, and the owner's walk no row of theirs.
#[test]
fn a_running_walk_lists_its_kind_and_file_to_its_user_alone() {
    use vike_backtesthub_client::study::{RunStateWire, WireRunList};
    use vike_runs::{RunDataSeries, RunFigures, RunFilter, RunKind};
    let store = Arc::new(Gated::default());
    let (runs, project) = (ScratchRuns::new(), tempfile::tempdir().expect("a project"));
    let study = Arc::new(StudyDirs {
        strategies: StrategyFiles::stand_in(vike_strategy_lab::stand_in),
        limits: RunLimits { runs_at_once: 2, ..RunLimits::of_this_box() },
        runs_root: runs.path().to_path_buf(),
        save_backtest_runs: true,
        project_root: Some(project.path().to_path_buf()),
        ..StudyDirs::working_directory()
    });
    let theirs = Arc::new(study.for_user("someone-else").expect("their home"));
    let store_dyn = Arc::clone(&store) as Arc<dyn HistoryStore + Send + Sync>;
    let jobs = Jobs::new(store_dyn, Arc::clone(&study));
    let open = DataRule::default();
    let Request::RunBacktest(profile) = backtest_of(&["A"]) else { unreachable!("a backtest") };
    let profile_toml = format!("{profile}\n[walkforward]\nn_splits = 2\n");
    let walk = Request::RunWalkforwardProfile { profile_toml };
    let (walking, _) = jobs.submit(walk, LOCAL_USER_ID, &study, None, &open).expect("a job");
    let (other, _) =
        jobs.submit(backtest_of(&["B"]), "someone-else", &theirs, None, &open).expect("a job");
    let page = |root: &std::path::Path, user: &str, filter: &RunFilter| -> WireRunList {
        let live = |id: &str| jobs.run_state(id, user, &open);
        crate::study_files::runs_page(root, filter, Default::default(), 0, 0, false, live)
    };

    let mine = page(runs.path(), LOCAL_USER_ID, &RunFilter::default());
    assert_eq!(mine.total, 1, "the owner's own job alone: {mine:?}");
    let row = &mine.runs[0];
    assert_eq!((row.run_id.as_str(), row.state), (walking.id(), RunStateWire::Running));
    assert_eq!(row.kind, RunKind::Walkforward, "its real kind, not unknown");
    assert_eq!(row.strategy_file.as_deref(), Some("trend/buy_hold.rs"));
    assert_eq!(row.series, [RunDataSeries { venue: "user".into(), symbol: "A".into() }]);
    assert_eq!(row.interval_ms, Some(3_600_000));
    assert_eq!(row.figures, RunFigures::default(), "no number before it ends");
    let walks = RunFilter { kind: Some(RunKind::Walkforward), ..RunFilter::default() };
    let file = RunFilter { strategy_file: Some("trend/buy_hold.rs".into()), ..walks.clone() };
    for filter in [&walks, &file] {
        let found = page(runs.path(), LOCAL_USER_ID, filter);
        let ids: Vec<&str> = found.runs.iter().map(|row| row.run_id.as_str()).collect();
        assert_eq!((found.total, ids), (1, vec![walking.id()]), "{filter:?}");
    }
    let singles = RunFilter { kind: Some(RunKind::Backtest), ..RunFilter::default() };
    assert_eq!(page(runs.path(), LOCAL_USER_ID, &singles).total, 0, "the other user's is not mine");

    let listed = page(&theirs.runs_root, "someone-else", &RunFilter::default());
    assert_eq!(listed.total, 1, "their own job alone: {listed:?}");
    assert_eq!(listed.runs[0].kind, RunKind::Backtest, "their backtest, not the owner's walk");
    assert_eq!(page(&theirs.runs_root, "someone-else", &walks).total, 0);

    store.open("*");
    for job in [&walking, &other] {
        assert!(job.answer_within(Duration::from_secs(120)).is_some(), "the job ends");
        job.wait_settled();
    }
}

/// **A run past its deadline is stopped and answers it**: eight series of 100 ms each is 800 ms of run; a 250 ms
/// deadline sets its stop, the run stops at its next series load, and the job answers `backtest.job.deadline`, Failed.
#[test]
fn a_run_past_its_deadline_is_stopped_and_answers_its_deadline() {
    let store = Arc::new(Gated { delay: Duration::from_millis(100), ..Gated::default() });
    store.open("*");
    let limits = RunLimits { deadline: Duration::from_millis(250), ..RunLimits::of_this_box() };
    let (jobs, study) = jobs_over(&store, limits);
    let symbols = ["S0", "S1", "S2", "S3", "S4", "S5", "S6", "S7"];
    let (job, _) = jobs
        .submit(backtest_of(&symbols), LOCAL_USER_ID, &study, None, &DataRule::default())
        .expect("a job");
    match job.answer_within(Duration::from_secs(120)).as_deref() {
        Some(Response::Refused(refusal)) => assert_eq!(refusal.id, "backtest.job.deadline"),
        other => panic!("a run past its deadline answers the deadline: {other:?}"),
    }
    assert_eq!(jobs.wire(&job, false).state, JobStateWire::Failed);
    let reads = store.reads.load(Ordering::SeqCst);
    assert!(reads < symbols.len(), "it stopped before its last series: {reads} reads");
}

/// **A metered submit is checked against its estimate and never runs uncounted** (decision 0330, `meter`'s `admit`
/// wired into the queue): a ledger with nothing left refuses the run, NOT NOW, naming its estimate and what is
/// available; with units left the run passes the checks and is still refused, because these tests' strategy files run
/// in this process, where nothing could count or stop it (`backtest.quota.unmetered`). Nothing queued either way.
#[test]
fn a_metered_submit_is_refused_past_what_is_left_and_never_runs_uncounted() {
    use crate::backtesthub_server::quota::{Quota, UNITS_FILE};
    use vike_config::tariffs::{QuotaPeriod, Tariff};
    use vike_model::Clock;
    let store = Arc::new(Gated::default());
    let (jobs, study) =
        jobs_over(&store, RunLimits { runs_at_once: 1, ..RunLimits::of_this_box() });
    let home = tempfile::tempdir().expect("a home");
    // A month's credit, so no 00:00 UTC lands mid-test.
    let tariff = Tariff {
        name: "basic".to_string(),
        id: "basic".to_string(),
        units: 2,
        period: QuotaPeriod::Month,
        at_once: 1,
        cap: 2,
    };
    let quota = Quota { tariff, ledger: home.path().join(UNITS_FILE) };
    let submit = |symbol: &str| {
        jobs.submit(backtest_of(&[symbol]), "u42", &study, Some(&quota), &DataRule::default())
    };
    let refused = submit("A").err();
    assert!(
        matches!(&refused, Some(RefusalBacktesthub::Unmetered { .. })),
        "an estimate of one unit within two passes, and runs here: {refused:?}"
    );
    quota.settle(2, vike_model::ClockLive.now_ms());
    let refused = submit("A").err();
    assert!(
        matches!(
            refused,
            Some(RefusalBacktesthub::QuotaExhausted { estimate: 1, available: 0, .. })
        ),
        "none left: {refused:?}"
    );
    assert_eq!(jobs.units_in_use("u42"), 0, "nothing queued");
}

/// **One request is one job however its text spells it** (the module doc's u19, over the saved-answer key's basis): a
/// summarized run sent again with other spacing and another name attaches to the first; a whole report, which names
/// its profile, attaches across spacing alone, so another name is a job of its own.
#[test]
fn a_request_spelled_another_way_is_one_job() {
    let store = Arc::new(Gated::default());
    let (jobs, study) =
        jobs_over(&store, RunLimits { runs_at_once: 1, ..RunLimits::of_this_box() });
    let submit =
        |request: Request| jobs.submit(request, LOCAL_USER_ID, &study, None, &DataRule::default());
    let Request::RunBacktest(text) = backtest_of(&["A"]) else { unreachable!("a backtest") };
    let respaced = text.replace(" = ", "=");
    let renamed = respaced.replace("queue_probe", "another_name");
    let summarized = |text: &str| Request::Summarized(Box::new(Request::RunBacktest(text.into())));

    let (first, _) = submit(summarized(&text)).expect("a job");
    let (again, attached) = submit(summarized(&renamed)).expect("the same job");
    assert!(attached && Arc::ptr_eq(&again, &first), "another spacing and name: one job");
    let (report, attached) = submit(Request::RunBacktest(text.clone())).expect("a job");
    assert!(!attached, "a whole report is another answer than a summary: a job of its own");
    let (same, attached) = submit(Request::RunBacktest(respaced)).expect("the same job");
    assert!(attached && Arc::ptr_eq(&same, &report), "another spacing: one job");
    let (other, attached) = submit(Request::RunBacktest(renamed)).expect("a job");
    assert!(!attached, "a report names its profile, so another name is a new job");
    store.open("*");
    for job in [first, report, other] {
        assert!(job.answer_within(Duration::from_secs(120)).is_some(), "the run ends");
    }
}

/// **Over its memory cap is the child's EXIT, never its words** (the strings audit's §6 D4): a child under a cap that
/// ABORTED (std's refused allocation) answers `backtest.job.memory`; one whose strategy PRINTED the allocator's words
/// and then failed on its own (an exit code) keeps its own answer, where the old `contains("memory allocation of")`
/// over the child's last words took it for over-memory; and an abort with no cap is no memory verdict.
#[cfg(unix)]
#[test]
fn only_a_child_that_aborted_under_its_cap_answers_the_memory_cap() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;
    use std::sync::atomic::AtomicBool;

    let capped_at = |cap: Option<u64>| Job {
        id: "job-0-1".to_string(),
        user: LOCAL_USER_ID.to_string(),
        rule: DataRule::default(),
        verb: "RunBacktest",
        key: None,
        submitted_ms: 0,
        priority: super::Priority::of(LOCAL_USER_ID),
        limits: RunLimits { child_address_space_bytes: cap, ..RunLimits::of_this_box() },
        estimate: None,
        quota: None,
        cancel: AtomicBool::new(false),
        state: Mutex::new(super::State::default()),
        changed: Condvar::new(),
    };
    let printed =
        "strategy: the sandbox failed (exit status: 1): memory allocation of 8 bytes failed";
    let answer_of = |cap: Option<u64>, exit: ExitStatus| {
        let job = capped_at(cap);
        job.child_failed(exit);
        job.finish(Response::Error(printed.to_string()));
        job.answer_within(Duration::ZERO).expect("answered")
    };
    let cap = Some(1 << 30);
    // A wait status: a signal's number as it is, an exit code shifted left by 8.
    let (aborted, exited) = (ExitStatus::from_raw(6), ExitStatus::from_raw(1 << 8));
    match &*answer_of(cap, aborted) {
        Response::Refused(refusal) => assert_eq!(refusal.id, "backtest.job.memory"),
        other => panic!("an abort under its cap answers the cap: {other:?}"),
    }
    for (cap, exit) in [(cap, exited), (None, aborted)] {
        match &*answer_of(cap, exit) {
            Response::Error(words) => assert_eq!(words, printed),
            other => panic!("no memory verdict without an abort under a cap: {other:?}"),
        }
    }
}

/// **A job with a cgroup of its own** (row 4.3b) answers from it: its children carry no address-space cap, a process
/// it starts is put there, an out-of-memory kill there answers `backtest.job.memory` whatever its child's exit, and
/// what it cost is the cgroup's count, live and once closed. Over a FAKE cgroup folder (plain files where the
/// kernel's are); the kernel's half is `crates/vike-sandbox/tests/job_cgroup.rs`'s.
#[cfg(unix)]
#[test]
fn a_job_in_a_cgroup_of_its_own_answers_from_it() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;
    use std::sync::atomic::AtomicBool;

    let root = tempfile::tempdir().expect("scratch");
    let me = std::process::id();
    let fake =
        [("cgroup.controllers", "cpu memory pids"), ("cgroup.kill", ""), ("memory.peak", "0")];
    for (file, text) in fake.into_iter().chain([("cgroup.procs", &*me.to_string())]) {
        std::fs::write(root.path().join(file), text).expect("a fake cgroup file");
    }
    let cgroups = vike_sandbox::cgroup::JobCgroups::claim_in(root.path(), me).expect("claimed");
    let job = Job {
        id: "job-0-1".to_string(),
        user: LOCAL_USER_ID.to_string(),
        rule: DataRule::default(),
        verb: "RunBacktest",
        key: None,
        submitted_ms: 0,
        priority: super::Priority::of(LOCAL_USER_ID),
        limits: RunLimits { child_address_space_bytes: Some(1 << 30), ..RunLimits::of_this_box() },
        estimate: None,
        quota: None,
        cancel: AtomicBool::new(false),
        state: Mutex::new(super::State::default()),
        changed: Condvar::new(),
    };
    assert_eq!(job.child_address_space(), Some(1 << 30), "no cgroup yet: each child's own cap");
    job.open_leaf(Some(&cgroups));
    assert!(job.in_cgroup());
    assert_eq!(job.child_address_space(), None, "in its own cgroup a child carries no cap");
    let leaf = root.path().join("jobs").join("job-1");
    let read = |file: &str| std::fs::read_to_string(leaf.join(file)).expect("a leaf file");
    assert_eq!(read("memory.max"), (1u64 << 30).to_string(), "the memory cap is the job's");
    assert_eq!(read("pids.max"), crate::backtesthub_server::JOB_TASKS.to_string());
    assert_eq!(job.cost(), None, "nothing placed, nothing spent");
    job.adopt(4242).expect("placed");
    assert_eq!(read("cgroup.procs"), "4242");
    std::fs::write(leaf.join("cpu.stat"), "usage_usec 2500000\nuser_usec 2000000\n")
        .expect("cpu.stat");
    std::fs::write(leaf.join("memory.peak"), "1048576\n").expect("memory.peak");
    std::fs::write(leaf.join("memory.events"), "max 3\noom 1\noom_kill 1\n")
        .expect("memory.events");
    let spent = vike_runs::RunCost { cpu_ms: 2500, peak_rss_bytes: 1 << 20, events: 0 };
    assert_eq!(job.cost(), Some(spent), "live, from its cgroup");
    // The kernel's kill is a SIGKILL, never the abort the per-child cap dies of.
    job.child_failed(ExitStatus::from_raw(9));
    job.close_leaf();
    assert!(!job.in_cgroup(), "closed");
    job.finish(Response::Error("strategy: the sandbox failed (signal: 9)".to_string()));
    match &*job.answer_within(Duration::ZERO).expect("answered") {
        Response::Refused(refusal) => assert_eq!(refusal.id, "backtest.job.memory"),
        other => panic!("an out-of-memory kill in its cgroup answers the cap: {other:?}"),
    }
    assert_eq!(job.cost(), Some(spent), "kept once its cgroup is gone");
}

/// **A research-cloud user holds a few jobs, and the users together never the whole table** (`super::table_full`): a
/// user at `MAX_LIVE_JOBS_PER_USER` is refused `backtest.job.user_full` while another user is not; the users together
/// at `MAX_LIVE_JOBS_OF_USERS` are refused `backtest.job.cloud_full` while the box's own `local` still queues; an
/// ended job holds no place; and the whole table refuses `local` too. Before, one user's submits filled the table and
/// the owner's own run was refused. MUTATION PROOF: drop the per-user count, or the users' share, and a refusal fails.
#[test]
fn a_cloud_user_holds_a_few_jobs_and_the_users_never_the_whole_table() {
    use std::sync::atomic::AtomicBool;

    use super::{MAX_LIVE_JOBS, MAX_LIVE_JOBS_OF_USERS, MAX_LIVE_JOBS_PER_USER, table_full};

    let job_of = |user: &str| {
        Arc::new(Job {
            id: format!("job-0-{user}"),
            user: user.to_string(),
            rule: DataRule::default(),
            verb: "RunBacktest",
            key: None,
            submitted_ms: 0,
            priority: super::Priority::of(user),
            limits: RunLimits::of_this_box(),
            estimate: None,
            quota: None,
            cancel: AtomicBool::new(false),
            state: Mutex::new(super::State::default()),
            changed: Condvar::new(),
        })
    };
    let id = |refusal: Option<RefusalBacktesthub>| refusal.map(|r| r.id().word());

    let jobs: Vec<Arc<Job>> = (0..MAX_LIVE_JOBS_PER_USER).map(|_| job_of("alice")).collect();
    assert_eq!(id(table_full(&jobs, "alice")), Some("backtest.job.user_full"));
    assert_eq!(id(table_full(&jobs, "bob")), None, "another user still queues");
    assert_eq!(id(table_full(&jobs, LOCAL_USER_ID)), None, "the owner still queues");
    jobs[0].finish(Response::Pong);
    assert_eq!(id(table_full(&jobs, "alice")), None, "an ended job holds no place");

    let mut users: Vec<Arc<Job>> =
        (0..MAX_LIVE_JOBS_OF_USERS).map(|n| job_of(&format!("user-{n}"))).collect();
    assert_eq!(id(table_full(&users, "carol")), Some("backtest.job.cloud_full"));
    assert_eq!(id(table_full(&users, LOCAL_USER_ID)), None, "the rest of the table is the owner's");
    users.extend((MAX_LIVE_JOBS_OF_USERS..MAX_LIVE_JOBS).map(|_| job_of(LOCAL_USER_ID)));
    assert_eq!(id(table_full(&users, LOCAL_USER_ID)), Some("backtest.job.full"));
}
