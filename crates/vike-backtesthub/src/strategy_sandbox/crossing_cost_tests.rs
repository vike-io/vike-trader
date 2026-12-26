//! **MEASURED: what a sandboxed run's protocol pays to cross its BULK, part by part, through the pipe and through
//! shared memory** (decision 0281's amendment of 2026-12-10 on shared memory): the bars DOWN (one 100,000-bar read, the
//! parent's [`super::answer`] to the child's `PipeHistStore::load_bars`) and the result UP (the child's last frames,
//! `PipeHistStore::send_studio_run`, `send_summary` and `send_answer`, read by the parent's [`super::read_frames`]),
//! each between two threads of this process over real pipes, interleaved, with and without a shared region
//! (`super::super::bulk`). The run itself is the Rhai SMA cross starter over 100,000 random-walk bars, answered here
//! (`answer_here`, `answer_whole_here`) before each round, untimed. Then the codecs alone: the answer's frame and the
//! event log's, as the pipe carried them before and as they cross now, and the bar columns' encode and decode.
//! Ignored; run it alone, release.

use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_backtesthub_client::proto::{Request, Response};
use vike_data::{HistoryStore, HistoryStoreMemory, TimestampRange};
use vike_datahub_client::proto::BAR_COLUMNS;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{SeriesOrigin, Venue};

use super::super::bulk::{self, Bulk};
use super::super::pipe_store::PipeHistStore;
use super::super::wire::{ChildFrame, log_events, push_bar_part};
use crate::backtesthub_server::StudyDirs;
use crate::backtesthub_server::dispatch::{answer_here, answer_whole_here};
use crate::studio_run::StrategyFiles;

const INTERVAL: BarInterval = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Binance);

fn store(n: usize) -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    let bars = vike_studio_core::test_support::walk::random_walk_bars(n, 60_000, Some("BTCUSDT"));
    store.append_bars(VENUE, "BTCUSDT", INTERVAL, &bars, None).expect("seed bars");
    Arc::new(store)
}

/// The folder the runs below read their DRAFT from (a Studio buffer runs as one since row 5.4), for the process.
fn drafts() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| tempfile::tempdir().expect("a strategies folder")).path()
}

fn run_slice(script: &str) -> Request {
    Request::RunBacktest(crate::test_support::rhai_draft_profile(drafts(), script))
}

/// The SMA cross starter of this checkout's strategy library (`starter = true`, U33).
fn sma_cross() -> String {
    let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    vike_strategy::file::scan::starters(&library)
        .into_iter()
        .find(|(name, _)| name == "trend/sma_cross.rhai")
        .expect("the library's SMA cross starter")
        .1
}

fn study() -> StudyDirs {
    let roots = vike_strategy::file::scan::StrategyRoots::mine_only(drafts().to_path_buf());
    StudyDirs { strategies: StrategyFiles::hub(roots), ..StudyDirs::working_directory() }
}

/// A region and its child half when `shared`.
fn region(shared: bool, room: Option<u64>) -> (Option<Bulk>, Option<bulk::ChildBulk>) {
    if !shared {
        return (None, None);
    }
    let parent = Bulk::create().expect("a shared region");
    let file = parent.child_file().expect("its file");
    let child = match room {
        Some(room) => Some(bulk::ChildBulk::limited(file, room)),
        None => bulk::child_half(Some(file)),
    };
    (Some(parent), child)
}

/// What the child writes last for `request`, answered here (untimed), as `serve_child` writes it.
fn last_frames(
    request: &Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
) -> Box<dyn FnOnce(&PipeHistStore) + Send> {
    let study = study();
    match request {
        Request::Summarized(inner) => {
            let periods = crate::run_summary::periods_of_request(inner, &study.strategies.roots)
                .expect("periods");
            let (whole, mut run, held) = answer_whole_here((**inner).clone(), store, &study, None);
            let mut summary = crate::run_summary::summarize_answer(whole, held, periods);
            super::super::pinned_log(&mut summary, run.as_mut(), store.as_ref());
            Box::new(move |pipe: &PipeHistStore| {
                let last = pipe.send_summary(summary).expect("summary");
                if let Some(run) = run {
                    pipe.send_studio_run(run).expect("studio run");
                }
                pipe.send_last(last).expect("answer");
            })
        }
        request => {
            let (response, run) = answer_here(request.clone(), store, &study, None);
            assert!(!matches!(response, Response::Error(_) | Response::Refused(_)), "{response:?}");
            Box::new(move |pipe: &PipeHistStore| {
                if let Some(run) = run {
                    pipe.send_studio_run(run).expect("studio run");
                }
                pipe.send_answer(response).expect("answer");
            })
        }
    }
}

/// The child's last frames for `request` ([`last_frames`]), written by a `PipeHistStore` on one thread and read by the
/// parent's `read_frames` on this one, through a real pipe and, when `shared`, a region (its writes ending at `room`
/// when given, as a jail's `RLIMIT_FSIZE` ends them): the time from the first write to the answer held, the bytes that
/// crossed the pipe, and the answer.
fn result_up(
    request: &Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    shared: bool,
    room: Option<u64>,
) -> (Duration, usize, Response) {
    let send = last_frames(request, store);
    let (parent, child) = region(shared, room);
    let (from_child, child_out) = std::io::pipe().expect("pipe up");
    let mut counted = Counted { inner: from_child, bytes: 0 };
    let serving = request.clone();
    let started = Instant::now();
    let half = std::thread::spawn(move || {
        let pipe = PipeHistStore::serving(
            &serving,
            Box::new(std::io::empty()),
            Box::new(child_out),
            child,
        );
        send(&pipe);
    });
    let answered = super::read_frames(
        &mut counted,
        None,
        |_, _| Ok(()),
        parent.as_ref(),
        super::MAX_HELD_BYTES,
    );
    let took = started.elapsed();
    half.join().expect("the child's half");
    let answered = answered.ok().expect("the answer came up");
    (took, counted.bytes, answered.response)
}

/// The bytes read through a reader, counted.
struct Counted<R> {
    inner: R,
    bytes: usize,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes += n;
        Ok(n)
    }
}

/// One FIRST read of every bar of `store` by a fresh child's store over fresh pipes (the down pipe widened, as
/// `super::run` widens it, the child's input behind `std::io::stdin`'s 8 KiB buffer), its columns through a region
/// when `shared`: the time to its rows, and the rows.
fn bars_down(
    store: &Arc<dyn HistoryStore + Send + Sync>,
    request: &Request,
    shared: bool,
) -> (Duration, Vec<vike_marketdata::Bar>) {
    let (parent, child) = region(shared, None);
    let (mut from_child, child_out) = std::io::pipe().expect("pipe up");
    let (child_in, mut to_child) = std::io::pipe().expect("pipe down");
    vike_sandbox::widen_pipe(&to_child);
    let parent_store = Arc::clone(store);
    let answering = std::thread::spawn(move || {
        while let Ok(ChildFrame::Read(read)) =
            vike_hub_protocol::child_pipe::read_message(&mut from_child)
        {
            super::answer(&mut to_child, parent_store.as_ref(), read, parent.as_ref())
                .expect("answer");
        }
    });
    let input = std::io::BufReader::new(child_in);
    let pipe = PipeHistStore::serving(request, Box::new(input), Box::new(child_out), child);
    let started = Instant::now();
    let rows = pipe.load_bars(VENUE, "BTCUSDT", INTERVAL, TimestampRange::all()).expect("bars");
    let took = started.elapsed();
    drop(pipe);
    answering.join().expect("the parent's half");
    (took, rows)
}

fn median(mut runs: Vec<Duration>) -> Duration {
    runs.sort();
    runs[runs.len() / 2]
}

/// The bars down and the results up through the pipe and a region give the same rows and the same answers, and so do
/// last frames the region has no room for past its first few kB (the rest on the pipe, the region's named first).
#[test]
fn the_bulk_crosses_a_region_as_it_crosses_the_pipe() {
    let small = store(3_000);
    let cross = run_slice(&sma_cross());
    assert_eq!(bars_down(&small, &cross, false).1, bars_down(&small, &cross, true).1);
    for request in [cross.clone(), Request::Summarized(Box::new(cross))] {
        let (_, piped, through_pipe) = result_up(&request, &small, false, None);
        let (_, named, through_region) = result_up(&request, &small, true, None);
        let (_, spilled, through_both) = result_up(&request, &small, true, Some(4096));
        assert!(spilled > named, "past 4 kB the pipe took the rest: {spilled} B");
        assert!(
            named < piped / 10,
            "the region carried the bulk: {named} B on the pipe, {piped} B before"
        );
        assert!(
            matches!(through_pipe, Response::Report(_) | Response::RunSummary(_)),
            "a run's answer: {through_pipe:?}"
        );
        // A summarized run's answer names nothing held yet here, so the two are equal whole.
        let json = |response: &Response| serde_json::to_vec(response).expect("encode");
        assert!(json(&through_pipe) == json(&through_region), "the same answer either way");
        assert!(json(&through_pipe) == json(&through_both), "the same answer split across the two");
    }
}

#[test]
#[ignore = "a measurement: cargo test --release -p vike-backtesthub --lib measure_the_crossing_by_part -- --ignored --nocapture"]
fn measure_the_crossing_by_part() {
    let big = store(100_000);
    let cross = run_slice(&sma_cross());
    let summarized = Request::Summarized(Box::new(cross.clone()));
    let n = 9;
    // [down, up, summarized up] x [pipe, shared memory], interleaved a round at a time.
    let mut took: [[Vec<Duration>; 2]; 3] = Default::default();
    let mut piped = [[0; 2]; 3];
    for _ in 0..n {
        for shared in [false, true] {
            let at = usize::from(shared);
            took[0][at].push(bars_down(&big, &cross, shared).0);
            let (up, bytes, _) = result_up(&cross, &big, shared, None);
            took[1][at].push(up);
            piped[1][at] = bytes;
            let (up, bytes, _) = result_up(&summarized, &big, shared, None);
            took[2][at].push(up);
            piped[2][at] = bytes;
        }
    }
    let [down, up, up_summary] = took.map(|ways| ways.map(median));
    println!(
        "MEASURE crossing (medians of {n}): bars down pipe {:?} shm {:?} | result up pipe {:?} ({} B on the pipe) shm \
         {:?} ({} B) | summarized up pipe {:?} ({} B) shm {:?} ({} B)",
        down[0],
        down[1],
        up[0],
        piped[1][0],
        up[1],
        piped[1][1],
        up_summary[0],
        piped[2][0],
        up_summary[1],
        piped[2][1],
    );

    // The codecs alone: the answer's frame and the event log's, the pipe's form before and the form now.
    let (response, run) = answer_here(cross.clone(), &big, &study(), None);
    let run = run.expect("a Studio run leaves its saved run");
    let piece = |what: &str, encode: &dyn Fn() -> Vec<u8>, decode: &dyn Fn(&[u8])| {
        let body = encode();
        let (mut enc, mut dec) = (Vec::new(), Vec::new());
        for _ in 0..n {
            let at = Instant::now();
            drop(encode());
            enc.push(at.elapsed());
            let at = Instant::now();
            decode(&body);
            dec.push(at.elapsed());
        }
        println!(
            "MEASURE piece {what}: {} B, encode {:?}, decode {:?}",
            body.len(),
            median(enc),
            median(dec)
        );
    };
    piece(
        "the answer, before (ChildFrame::Answer of a RunResult)",
        &|| {
            rmp_serde::to_vec_named(&ChildFrame::Answer(Box::new(response.clone())))
                .expect("encode")
        },
        &|body| drop(rmp_serde::from_slice::<ChildFrame>(body).expect("decode")),
    );
    // A profile run answers a report; a whole record is what a summarized run crosses as (`ChildFrame::Run`).
    if let Response::RunResult(record) = &response {
        piece(
            "the answer, now (ChildFrame::Run)",
            &|| {
                let mut record = record.clone();
                let trades = std::mem::take(&mut record.trades);
                rmp_serde::to_vec_named(&ChildFrame::Run(record, trades)).expect("encode")
            },
            &|body| drop(rmp_serde::from_slice::<ChildFrame>(body).expect("decode")),
        );
    }
    let log = run.equity_log.clone().expect("a single bar run's log");
    piece(
        "the event log, before (its serde)",
        &|| rmp_serde::to_vec_named(&log).expect("encode"),
        &|body| {
            drop(
                rmp_serde::from_slice::<vike_backtest::run::equity_log::EquityLog>(body)
                    .expect("decode"),
            );
        },
    );
    piece(
        "the event log, now (log_events)",
        &|| {
            let mut out = Vec::new();
            log_events::serialize(
                &log,
                &mut rmp_serde::Serializer::new(&mut out).with_struct_map(),
            )
            .expect("encode");
            out
        },
        &|body| {
            drop(log_events::deserialize(&mut rmp_serde::Deserializer::new(body)).expect("decode"));
        },
    );
    let bars = big.load_bars(VENUE, "BTCUSDT", INTERVAL, TimestampRange::all()).expect("bars");
    let columns = crate::bar_cache::encoded(&BAR_COLUMNS, bars.clone());
    let runs = crate::bar_cache::runs_of(&columns, 0, columns.len());
    let mut body = Vec::new();
    vike_datahub_client::proto::splice_columns_within::<vike_marketdata::Bar>(
        &mut body,
        &BAR_COLUMNS,
        &runs,
        usize::MAX,
    )
    .expect("splice");
    piece(
        "100,000 bars as columns (encoded from rows; decoded into rows)",
        &|| {
            let columns = crate::bar_cache::encoded(&BAR_COLUMNS, bars.clone());
            let runs = crate::bar_cache::runs_of(&columns, 0, columns.len());
            let mut body = Vec::new();
            vike_datahub_client::proto::splice_columns_within::<vike_marketdata::Bar>(
                &mut body,
                &BAR_COLUMNS,
                &runs,
                usize::MAX,
            )
            .expect("splice");
            body
        },
        &|body| {
            let mut rows = Vec::with_capacity(100_000);
            push_bar_part(body, &mut rows).expect("decode");
        },
    );
    println!(
        "MEASURE sizes: report {} B, events {} B, bar columns {} B",
        match &run.answer {
            Response::Report(report) => report.whole_text().map_or(0, |text| text.len()),
            _ => 0,
        },
        log.events.len(),
        body.len()
    );
}
