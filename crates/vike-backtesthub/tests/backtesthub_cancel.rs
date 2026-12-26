//! **A run is a JOB: a closed connection stops nothing, and a cancel BY ITS ID stops it** (decision 0078's amendment
//! of 2026-12-10, `crates/vike-backtesthub/src/backtesthub_server/jobs.rs`). A run sent plainly or submitted
//! (`Request::SubmitJob`) runs with no connection held; `Request::CancelJob`, from any connection, sets the job's stop
//! flag, which every run reads at its next unit of work — a search POINT (`SearchEvaluatorStore::with_cancel`), a
//! SERIES load (`run::run_backtest_cancellable`), a walk-forward WINDOW or training-half point
//! (`walkforward::runner`'s `run_walkforward_cancellable` / `run_walkforward_optimized_cancellable`) — so the run runs
//! out of work at once and the job answers the cancellation (`backtest.job.cancelled`) instead of a report.
//!
//! The work is MEASURED rather than inferred: the store double below sleeps [`READ_DELAY`] in every
//! `load_bars`, and the probe strategy ([`SlowFirstBar`]) at the first bar of every engine run, and both count on
//! the server's one counter. A backtest reads bars once per symbol; a search and a walk-forward read them once (a
//! search's points share them: `vike_backtest::run::BarTapes`) and then run one engine per grid point, per window
//! and per training-half point. So a full run's count and its minimum wall time are both known in advance, and a
//! cancelled run stops within the work already running. Each control test proves the full count, so a cancel test
//! can never pass by measuring a run that was never slow.
//!
//! Hermetic: an ephemeral `127.0.0.1:0` listener, no prod store, no network. No concrete store:
//! the double hands bars straight to the harness.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use vike_marketdata::interval::BarInterval;
use vike_model::SeriesOrigin;

use vike_backtesthub::test_support::serve_with_stand_ins;
use vike_backtesthub_client::job::{JobStateWire, JobWire};
use vike_backtesthub_client::proto::{Request, Response};
use vike_data::{HistoryStore, HistoryStoreError, TimestampRange};
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_marketdata::Bar;
use vike_model::SymbolProperties;

/// What every `load_bars` costs. Long enough that the grid's runtime is the store's and not the
/// engine's, short enough that the tests take a second or two each.
const READ_DELAY: Duration = Duration::from_millis(100);

/// The grid a cancelled test ships. A full run costs at least this many store reads.
const BIG_GRID: usize = 200;

/// How long a cancelled run may take to stop after its cancel: the points already running (one [`READ_DELAY`] each,
/// per read) and a loaded box.
const STOP_BUDGET: Duration = Duration::from_secs(5);

/// A `HistoryStore` whose `load_bars` sleeps [`READ_DELAY`], counts the call, and hands back one fixed
/// series (for every symbol asked) — `tests/harness_risk_wiring.rs`'s `FixedBarsStore` with a clock
/// and a counter. Every other verb answers nothing (`scan_symbol_properties`: no record, and no run here
/// snaps) or is an inert stub (`vike_data::hist_store_stubs!`).
struct SlowCountingStore {
    bars: Vec<Bar>,
    reads: Arc<AtomicUsize>,
}

impl HistoryStore for SlowCountingStore {
    fn load_bars(
        &self,
        _v: SeriesOrigin,
        _s: &str,
        _i: BarInterval,
        _r: TimestampRange,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        slow_unit(&self.reads);
        Ok(self.bars.clone())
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

/// One unit of measured work: [`READ_DELAY`], then one count.
fn slow_unit(count: &AtomicUsize) {
    thread::sleep(READ_DELAY);
    count.fetch_add(1, Ordering::SeqCst);
}

/// Each server's counter, by the symbol its probe requests trade ([`probe_symbol`]): a stand-in is a plain `fn`
/// (`vike_backtest::run::strategy_builder::StandIn`), so a build finds its server's counter through its `symbol`
/// param, and the tests of this binary, which run side by side, never count each other's work.
static PROBES: Mutex<Vec<(String, Arc<AtomicUsize>)>> = Mutex::new(Vec::new());

/// The symbol the probe requests of the server at `addr` trade: one per server.
fn probe_symbol(addr: SocketAddr) -> String {
    format!("P{}USDT", addr.port())
}

/// The lab's strategy (`vike_strategy_lab::stand_in`) with one [`slow_unit`] on its server's counter at its FIRST
/// bar: the unit a search point, a walk window and a training-half point each pay once, since each runs an engine of
/// its own. A build alone costs nothing, so a door that builds a strategy without running it (to read its header)
/// is not counted.
struct SlowFirstBar {
    inner: Box<dyn vike_model::Strategy<vike_simulator::OrderBrokerSimulator> + Send>,
    count: Option<Arc<AtomicUsize>>,
}

impl vike_model::Strategy<vike_simulator::OrderBrokerSimulator> for SlowFirstBar {
    fn on_bar(&mut self, broker: &mut vike_simulator::OrderBrokerSimulator, bar: &Bar) {
        if let Some(count) = self.count.take() {
            slow_unit(&count);
        }
        self.inner.on_bar(broker, bar);
    }
    fn on_tick_quote(
        &mut self,
        broker: &mut vike_simulator::OrderBrokerSimulator,
        quote: &vike_marketdata::TickQuote,
    ) {
        self.inner.on_tick_quote(broker, quote);
    }
}

/// `vike_strategy_lab::stand_in`, a probe symbol's strategy slowed at its first bar ([`SlowFirstBar`]) on its
/// server's counter. Any other symbol's is the lab's as it is.
fn slow_stand_in(
    file: &str,
    params: &vike_model::params::Params,
) -> Result<Box<dyn vike_model::Strategy<vike_simulator::OrderBrokerSimulator> + Send>, String> {
    let symbol = params.get("symbol").and_then(vike_model::params::ParamValue::as_str);
    let count = PROBES
        .lock()
        .expect("the probes")
        .iter()
        .find(|(s, _)| Some(s.as_str()) == symbol)
        .map(|(_, count)| Arc::clone(count));
    let inner = vike_strategy_lab::stand_in(file, params)?;
    Ok(match count {
        Some(count) => Box::new(SlowFirstBar { inner, count: Some(count) }),
        None => inner,
    })
}

const HOUR: i64 = 3_600_000;

/// Ten flat hourly bars at 100.0.
fn flat_bars() -> Vec<Bar> {
    (0..10)
        .map(|i| Bar {
            timestamp: i * HOUR,
            open: 100.0,
            high: 100.0,
            low: 100.0,
            close: 100.0,
            volume: 0.0,
            symbol: None,
        })
        .collect()
}

/// `n` hourly bars rising by 0.1 from 100.0, open == high == low == close — what a walk-forward
/// needs: each window's entry bar keeps equity exactly at `cash` (the stitch's `debug_assert`), and
/// a long `buy_hold` earns a finite, size-linear return, so a searched window always has a winner.
fn rising_bars(n: usize) -> Vec<Bar> {
    (0..n)
        .map(|i| {
            let px = 100.0 + i as f64 * 0.1;
            Bar {
                timestamp: i as i64 * HOUR,
                open: px,
                high: px,
                low: px,
                close: px,
                volume: 0.0,
                symbol: None,
            }
        })
        .collect()
}

/// Spawn the backtesthub over a fresh [`SlowCountingStore`] holding [`flat_bars`]; returns its
/// address and its counter (the store's reads and its probe strategy's engine runs).
fn spawn_server() -> (SocketAddr, Arc<AtomicUsize>) {
    spawn_server_with(flat_bars())
}

/// [`spawn_server`] over a store that hands back `bars`.
fn spawn_server_with(bars: Vec<Bar>) -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let reads = Arc::new(AtomicUsize::new(0));
    PROBES.lock().expect("the probes").push((probe_symbol(addr), Arc::clone(&reads)));
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(SlowCountingStore { bars, reads: Arc::clone(&reads) });
    thread::Builder::new()
        .name("cancel-test-serve".into())
        .spawn(move || {
            let _ = serve_with_stand_ins(listener, store, slow_stand_in);
        })
        .expect("spawn the test server");
    (addr, reads)
}

/// A bar-mode `buy_hold` profile of the server at `addr`'s probe symbol with a `points`-long `[paramscan]` grid
/// over `size`: the points share one load of the bars, and each point runs an engine of its own, so each point is
/// at least one [`READ_DELAY`] unit.
fn paramscan_request(addr: SocketAddr, points: usize) -> Request {
    let grid: Vec<String> = (1..=points).map(|i| format!("{i}.0")).collect();
    let symbol = probe_symbol(addr);
    let profile_toml = format!(
        r#"
name = "cancel_probe"

[data]
venue = "user"
symbols = ["{symbol}"]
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
symbol = "{symbol}"

[paramscan]
size.order_units = [{}]
"#,
        grid.join(", ")
    );
    Request::RunParamscanProfile { profile_toml, rank_by: None, search: None }
}

/// Poll `reads` until it has not moved for `quiet`, or `deadline` passes. Returns the final count
/// and when it last moved.
fn settle(reads: &AtomicUsize, quiet: Duration, deadline: Instant) -> (usize, Instant) {
    let mut last = reads.load(Ordering::SeqCst);
    let mut moved_at = Instant::now();
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
        let now = reads.load(Ordering::SeqCst);
        if now != last {
            last = now;
            moved_at = Instant::now();
        } else if moved_at.elapsed() >= quiet {
            break;
        }
    }
    (last, moved_at)
}

/// Poll `reads` until it reaches `n`, or fail naming `what` once `deadline` passes: the verb's work
/// observed, where a fixed sleep guessed how far a loaded box had got with it.
fn wait_reads(reads: &AtomicUsize, n: usize, deadline: Instant, what: &str) {
    while reads.load(Ordering::SeqCst) < n {
        assert!(Instant::now() < deadline, "{what}: {} reads", reads.load(Ordering::SeqCst));
        thread::sleep(Duration::from_millis(5));
    }
}

/// One job verb on a connection of its own (the job is no connection's): its [`Response::Job`].
fn job_verb(addr: SocketAddr, request: &Request) -> JobWire {
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(&mut stream, request).expect("send the job verb");
    match read_frame::<_, Response>(&mut stream).expect("the job") {
        Response::Job(job) => job,
        other => panic!("expected a Job, got {other:?}"),
    }
}

/// Submit `run` as a job: its id.
fn submit(addr: SocketAddr, run: Request) -> String {
    let job = job_verb(addr, &Request::SubmitJob(Box::new(run)));
    assert!(!job.attached, "a first submit is a job of its own");
    job.job
}

/// Cancel the job `id` from a connection that never saw it.
fn cancel(addr: SocketAddr, id: &str) -> JobWire {
    job_verb(addr, &Request::CancelJob { job: id.to_string() })
}

/// The job `id`'s answer, read past its progress frames on a connection of its own: the answer and how many progress
/// frames came first.
fn job_result(addr: SocketAddr, id: &str) -> (Response, usize) {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream.set_read_timeout(Some(Duration::from_secs(60))).expect("client read timeout");
    write_frame(&mut stream, &Request::JobResult { job: id.to_string() }).expect("ask its answer");
    let mut frames = 0;
    loop {
        match read_frame::<_, Response>(&mut stream).expect("a frame") {
            Response::Progress(progress) => {
                assert!(progress.next_in_ms > 0, "a progress frame promises the next");
                frames += 1;
            }
            answer => return (answer, frames),
        }
    }
}

/// The answer of a cancelled job, as every client gets it (protocol 10): the refusal frame naming the cancellation
/// under its id.
fn assert_cancelled(answer: &Response) {
    match answer {
        Response::Refused(frame) => {
            assert_eq!(frame.id, "backtest.job.cancelled", "{frame:?}");
            assert!(frame.text.starts_with("cancelled"), "{frame:?}");
        }
        other => panic!("expected the cancellation, got {other:?}"),
    }
}

/// Cancel the job `id` once its run has read the store `started` times, and hold it to stopping within
/// [`STOP_BUDGET`] having read fewer than `full` times; its answer is the cancellation and its state `Cancelled`.
fn cancel_and_watch_it_stop(
    addr: SocketAddr,
    reads: &AtomicUsize,
    id: &str,
    started: usize,
    full: usize,
) {
    wait_reads(reads, started, Instant::now() + STOP_BUDGET * 2, "guard: the run starts");
    let cancelled_at = Instant::now();
    let state = cancel(addr, id).state;
    assert!(matches!(state, JobStateWire::Running | JobStateWire::Cancelled), "{state:?}");
    let (final_reads, last_read_at) =
        settle(reads, Duration::from_millis(700), cancelled_at + STOP_BUDGET * 2);
    let stopped_in = last_read_at.saturating_duration_since(cancelled_at);
    assert!(stopped_in < STOP_BUDGET, "the store was still read {stopped_in:?} after the cancel");
    assert!(
        final_reads < full,
        "the run went on after its cancel: {final_reads} reads (a full run is {full})"
    );
    assert_cancelled(&job_result(addr, id).0);
    let status = job_verb(addr, &Request::JobStatus { job: id.to_string() });
    assert_eq!(status.state, JobStateWire::Cancelled);
}

/// The CONTROL: a client that sends its search plainly and stays gets its report (the run is a job it waits for, with
/// no progress frame: it predates them), and the connection keeps serving. Eight points, each at least one
/// [`READ_DELAY`] unit.
#[test]
fn a_client_that_stays_gets_its_report() {
    let (addr, reads) = spawn_server();
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(&mut stream, &paramscan_request(addr, 8)).expect("send the search");
    match read_frame::<_, Response>(&mut stream).expect("the answer") {
        Response::ParamscanReport(report) => {
            let json = report.whole_text().expect("its document");
            assert!(!json.contains("cancelled"), "a live client's search was cancelled: {json}");
        }
        other => panic!("expected a ParamscanReport, got {other:?}"),
    }
    assert!(reads.load(Ordering::SeqCst) >= 8, "every point runs its engine at least once");
    write_frame(&mut stream, &Request::Ping).expect("ping on the same connection");
    match read_frame::<_, Response>(&mut stream).expect("the pong") {
        Response::Pong => {}
        other => panic!("expected Pong after a search, got {other:?}"),
    }
}

/// **A closed connection stops nothing** (it did until the jobs): a client that sends a 40-point search and closes
/// leaves it to read every point, and the daemon keeps serving.
#[test]
fn a_closed_client_stops_nothing_and_the_search_runs_to_its_end() {
    const POINTS: usize = 40;
    let (addr, reads) = spawn_server();
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(&mut stream, &paramscan_request(addr, POINTS)).expect("send the search");
    wait_reads(&reads, 1, Instant::now() + STOP_BUDGET * 2, "guard: the search starts");
    let left_at = Instant::now();
    drop(stream);
    wait_reads(
        &reads,
        POINTS,
        left_at + STOP_BUDGET * 4,
        "the search stopped when its client left",
    );
    let mut client2 = TcpStream::connect(addr).expect("a second client connects");
    write_frame(&mut client2, &Request::Ping).expect("ping");
    match read_frame::<_, Response>(&mut client2).expect("pong") {
        Response::Pong => {}
        other => panic!("expected Pong, got {other:?}"),
    }
}

/// **A submit answers the id at once, and the answer comes after progress frames**, on another connection than the
/// submit's: the first frame at once (the search is still running), the report last.
#[test]
fn a_submitted_search_is_answered_by_id_after_progress_frames() {
    let (addr, reads) = spawn_server();
    let id = submit(addr, paramscan_request(addr, 40));
    let (answer, frames) = job_result(addr, &id);
    assert!(matches!(answer, Response::ParamscanReport(_)), "the report: {answer:?}");
    assert!(frames >= 1, "a running job is answered a progress frame at once");
    assert!(reads.load(Ordering::SeqCst) >= 40, "every point read");
    let status = job_verb(addr, &Request::JobStatus { job: id });
    assert_eq!(status.state, JobStateWire::Done);
}

/// **The same request twice is ONE job** (u19): a second submit while the first runs answers the first's id,
/// `attached`; the search is read once.
#[test]
fn the_same_request_submitted_twice_is_one_job() {
    let (addr, reads) = spawn_server();
    let id = submit(addr, paramscan_request(addr, BIG_GRID));
    let again = job_verb(addr, &Request::SubmitJob(Box::new(paramscan_request(addr, BIG_GRID))));
    assert_eq!((again.job.as_str(), again.attached), (id.as_str(), true));
    let one_less = paramscan_request(addr, BIG_GRID - 1);
    let other = job_verb(addr, &Request::SubmitJob(Box::new(one_less)));
    assert_ne!(other.job, id, "another request is another job");
    cancel(addr, &other.job);
    cancel_and_watch_it_stop(addr, &reads, &id, 1, BIG_GRID);
}

/// **A cancel BY ID stops a search** whose submitting connection is long gone, within [`STOP_BUDGET`].
#[test]
fn a_cancel_by_id_stops_the_search_within_the_budget() {
    let (addr, reads) = spawn_server();
    let id = submit(addr, paramscan_request(addr, BIG_GRID));
    cancel_and_watch_it_stop(addr, &reads, &id, 1, BIG_GRID);
}

/// A job's id names no job of another daemon's, or none at all: `backtest.job.unknown`, under its id.
#[test]
fn an_unknown_job_is_refused_under_its_id() {
    let (addr, _) = spawn_server();
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(&mut stream, &Request::JobStatus { job: "job-0-1".to_string() }).expect("ask");
    match read_frame::<_, Response>(&mut stream).expect("the refusal") {
        Response::Refused(frame) => assert_eq!(frame.id, "backtest.job.unknown", "{frame:?}"),
        other => panic!("expected the refusal, got {other:?}"),
    }
}

// ── RunBacktest: one run, one store scan per symbol ─────────────────────────────────────────

/// A bar-mode `buy_hold` backtest over `symbols` symbols (`S0`, `S1`, …): one `load_bars` per
/// symbol, so a full run costs exactly that many reads, one after another.
fn backtest_request(symbols: usize) -> Request {
    let names: Vec<String> = (0..symbols).map(|i| format!("\"S{i}\"")).collect();
    Request::RunBacktest(format!(
        r#"
name = "cancel_probe_backtest"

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
symbol = "S0"
"#,
        names.join(", ")
    ))
}

/// The CONTROL for `RunBacktest`: a client that stays gets its report after all eight series loads, and the
/// connection keeps serving afterwards.
#[test]
fn a_backtest_client_that_stays_gets_its_report() {
    let (addr, reads) = spawn_server();
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(&mut stream, &backtest_request(8)).expect("send the backtest");
    match read_frame::<_, Response>(&mut stream).expect("the answer") {
        Response::Report(report) => {
            let json = report.whole_text().expect("its document");
            assert!(!json.contains("cancelled"), "a live client's run was cancelled: {json}");
        }
        other => panic!("expected a Report, got {other:?}"),
    }
    assert!(reads.load(Ordering::SeqCst) >= 8, "every symbol is one store read");
    write_frame(&mut stream, &Request::Ping).expect("ping on the same connection");
    match read_frame::<_, Response>(&mut stream).expect("the pong") {
        Response::Pong => {}
        other => panic!("expected Pong after a backtest, got {other:?}"),
    }
}

/// A cancelled backtest job stops the series loads it has not started: a 60-symbol run is 60 reads and six seconds.
#[test]
fn a_cancelled_backtest_job_stops_the_series_loads() {
    const SYMBOLS: usize = 60;
    let (addr, reads) = spawn_server();
    let id = submit(addr, backtest_request(SYMBOLS));
    cancel_and_watch_it_stop(addr, &reads, &id, 1, SYMBOLS);
}

// ── RunWalkforwardProfile: once per window, and once per training-half point ────────────────

/// Bars every walk-forward test here walks: 244 rising hourly bars.
const WALKFORWARD_BARS: usize = 244;

/// A bar walk of the server at `addr`'s probe symbol over [`rising_bars`]: each window, and each training-half point
/// of a searched walk, runs an engine of its own, so each is at least one [`READ_DELAY`] unit.
/// `search` appends the searched route: `search = "sweep"` with a `points`-long `size` grid ranked by return.
fn walkforward_request(addr: SocketAddr, n_splits: usize, search: Option<usize>) -> Request {
    let symbol = probe_symbol(addr);
    let (search_key, grid) = match search {
        Some(points) => {
            let sizes: Vec<String> = (1..=points).map(|i| format!("{i}.0")).collect();
            (
                "search = \"paramscan\"\nrank_by = \"return\"\n".to_string(),
                format!("\n[paramscan]\nsize.order_units = [{}]\n", sizes.join(", ")),
            )
        }
        None => (String::new(), String::new()),
    };
    let profile_toml = format!(
        r#"
name = "cancel_probe_walkforward"

[data]
venue = "user"
symbols = ["{symbol}"]
kind = "bar"
interval = "1h"
from = "0"
to = "900000000"

[account]
initial_capital = 1000000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
symbol = "{symbol}"

[walkforward]
n_splits = {n_splits}
{search_key}{grid}"#
    );
    Request::RunWalkforwardProfile { profile_toml }
}

/// The CONTROL for the FIXED walk: a client that stays gets the stitched report, and the run
/// measurably did one read per window — which is what makes the cancel tests below non-vacuous.
#[test]
fn a_walkforward_client_that_stays_gets_its_report() {
    const SPLITS: usize = 8;
    let (addr, reads) = spawn_server_with(rising_bars(WALKFORWARD_BARS));
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(&mut stream, &walkforward_request(addr, SPLITS, None)).expect("send the walk");
    match read_frame::<_, Response>(&mut stream).expect("the answer") {
        Response::WalkforwardReport(report) => {
            let json = report.whole_text().expect("its document");
            assert!(json.contains("\"overall\""), "a stitched report: {json}");
        }
        other => panic!("expected a WalkforwardReport, got {other:?}"),
    }
    let n = reads.load(Ordering::SeqCst);
    assert!(n > SPLITS, "one bar load plus at least one engine run per window, got {n}");
    write_frame(&mut stream, &Request::Ping).expect("ping on the same connection");
    match read_frame::<_, Response>(&mut stream).expect("the pong") {
        Response::Pong => {}
        other => panic!("expected Pong after a walk, got {other:?}"),
    }
}

/// A cancelled walk-forward job runs none of the windows it has not reached. Sixty windows are at least six seconds of
/// reads.
#[test]
fn a_cancelled_walkforward_job_stops_its_windows() {
    const SPLITS: usize = 60;
    let (addr, reads) = spawn_server_with(rising_bars(WALKFORWARD_BARS));
    let id = submit(addr, walkforward_request(addr, SPLITS, None));
    // Past its bar load and into its windows.
    cancel_and_watch_it_stop(addr, &reads, &id, 2, SPLITS);
}

/// The CONTROL for the SEARCHED walk: a client that stays gets a report whose windows carry what
/// they chose, after one read per training-half point and per window.
#[test]
fn a_searched_walkforward_client_that_stays_gets_its_report() {
    const SPLITS: usize = 2;
    const POINTS: usize = 4;
    let (addr, reads) = spawn_server_with(rising_bars(WALKFORWARD_BARS));
    let mut stream = TcpStream::connect(addr).expect("connect");
    let walk = walkforward_request(addr, SPLITS, Some(POINTS));
    write_frame(&mut stream, &walk).expect("send the walk");
    match read_frame::<_, Response>(&mut stream).expect("the answer") {
        Response::WalkforwardReport(report) => {
            let json = report.whole_text().expect("its document");
            assert!(json.contains("chosen_params"), "a searched window records its winner: {json}");
        }
        other => panic!("expected a WalkforwardReport, got {other:?}"),
    }
    let n = reads.load(Ordering::SeqCst);
    assert!(
        n > SPLITS * POINTS + SPLITS,
        "one bar load, a read per training-half point and per validation run, got {n}"
    );
}

/// A cancelled SEARCHED walk-forward job stops scoring points: four windows over a fifty-point grid are at least two
/// hundred training-half reads (five seconds over four workers).
#[test]
fn a_cancelled_searched_walkforward_job_stops_scoring_points() {
    const SPLITS: usize = 4;
    const POINTS: usize = 50;
    let (addr, reads) = spawn_server_with(rising_bars(WALKFORWARD_BARS));
    let id = submit(addr, walkforward_request(addr, SPLITS, Some(POINTS)));
    cancel_and_watch_it_stop(addr, &reads, &id, 2, SPLITS * POINTS);
}

// ── A run that PANICS ────────────────────────────────────────────────────────────────────────

/// A strategy whose every bar panics: what a defect inside a run looks like from the connection.
struct PanicsOnItsFirstBar;

impl vike_model::Strategy<vike_simulator::OrderBrokerSimulator> for PanicsOnItsFirstBar {
    fn on_bar(&mut self, _: &mut vike_simulator::OrderBrokerSimulator, _: &Bar) {
        panic!("planted: a strategy that panics on its first bar");
    }
}

/// The stand-in that builds [`PanicsOnItsFirstBar`] for every file.
fn panicking_stand_in(
    _file: &str,
    _params: &vike_model::params::Params,
) -> Result<Box<dyn vike_model::Strategy<vike_simulator::OrderBrokerSimulator> + Send>, String> {
    Ok(Box::new(PanicsOnItsFirstBar))
}

/// **A run that panics is ANSWERED, in words, and the connection keeps serving.** The run is a job on a thread of its
/// own (`jobs.rs`'s `run`), which answers the panic as the connection's `answer_caught` answers a request's.
#[test]
fn a_run_that_panics_is_answered_in_words_and_the_connection_keeps_serving() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(SlowCountingStore { bars: flat_bars(), reads: Arc::default() });
    thread::spawn(move || {
        let _ = serve_with_stand_ins(listener, store, panicking_stand_in);
    });
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream.set_read_timeout(Some(Duration::from_secs(30))).expect("client read timeout");
    write_frame(&mut stream, &backtest_request(1)).expect("send the backtest");
    match read_frame::<_, Response>(&mut stream).expect("an answer, not a closed socket") {
        Response::Refused(vike_hub_protocol::refusal::HubRefusal { text: msg, .. }) => {
            assert!(msg.contains("RunBacktest"), "names the verb: {msg}");
            assert!(msg.contains("panicked"), "says what happened: {msg}");
            assert!(msg.contains("a strategy that panics on its first bar"), "and why: {msg}");
        }
        other => panic!("expected the refusal of a panicking run, got {other:?}"),
    }
    write_frame(&mut stream, &Request::Ping).expect("ping on the same connection");
    match read_frame::<_, Response>(&mut stream).expect("the pong") {
        Response::Pong => {}
        other => panic!("expected Pong after a panicking run, got {other:?}"),
    }
}
