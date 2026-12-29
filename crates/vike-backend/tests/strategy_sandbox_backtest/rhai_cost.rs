//! **MEASURED: what a Rhai script's run pays in a sandboxed child, part by part** (decision 0281's amendment of
//! 2026-12-10). Each case runs five ways over one store: HERE (the hub's own dispatch in this process,
//! `answer_here_reading`, or the `.rs` file loaded here, `answer_in_this_process`), PIPED (the child's half,
//! `serve_child`, on a thread of this process behind the parent's relay, `relay_over`: the protocol without the spawn
//! and the jail) and in a real CHILD (`answer_in_a_child`), each of the last two with its bulk through the pipe and
//! through SHARED MEMORY (`vike_backtesthub::strategy_sandbox::bulk`). Piped minus here is the protocol (the bars down,
//! the answer up, both codecs); child minus piped is the process (spawn, jail, a fresh heap). The CPU and the minor
//! faults each run takes are read off `/proc/self/stat`: this process's own, and its reaped children's (a tick is
//! 10 ms). A child run is timed from no child alive (`wait_for_the_last_child` before it: an answered run's child is
//! reaped on a thread of its own, which the next run waits for) and its usage counted once it is reaped. The `.rs`
//! file over the same bars is the comparison. Ignored; run it alone.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use vike_backtesthub::strategy_sandbox::bulk::{Bulk, use_shared_memory};
use vike_backtesthub::strategy_sandbox::{relay_over, serve_child, wait_for_the_last_child};
use vike_backtesthub::studio_run::StrategyFileBuild;
use vike_backtesthub::test_support::{
    answer_here_reading, answer_in_a_child, answer_in_this_process,
};
use vike_backtesthub_client::proto::{Request, Response};
use vike_data::HistoryStore;

use super::strategy_file::{
    SOURCE, build_the_artifact, enter_a_project_holding, file_profile, seeded_store,
    use_the_multicall_as_the_sandbox,
};
use super::{loaded_here, median};

/// The build both halves of a PIPED run state.
const PIPED: &str = "piped";

/// `request` answered by the child's half on a thread of THIS process over two pipes, its history relayed from `store`
/// by the parent's half: a sandboxed run's protocol, no process, its bulk through a shared region when `shared`.
/// `build` is a `.rs` file's (`None`: a script's run).
fn piped(
    request: &Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    build: Option<StrategyFileBuild>,
    text: &str,
    shared: bool,
) -> Response {
    let (child_in, mut to_child) = std::io::pipe().expect("a pipe");
    let (mut from_child, child_out) = std::io::pipe().expect("a pipe");
    let builds = build.into_iter().map(|build| (Ok((build, None, None)), None)).collect();
    let bulk = shared.then(|| Bulk::create().expect("a shared region"));
    let region = bulk.as_ref().map(|bulk| bulk.child_file().expect("the region's file"));
    let half = std::thread::spawn(move || {
        serve_child(Box::new(child_in), Box::new(child_out), region, PIPED, builds)
    });
    let answered = relay_over(
        &mut to_child,
        &mut from_child,
        PIPED,
        request,
        text,
        store.as_ref(),
        bulk.as_ref(),
    );
    drop(to_child);
    let _ = half.join();
    answered.expect("the piped half answered").0
}

/// This process's user and system CPU ticks, its reaped children's, and the minor faults of each (`/proc/self/stat`'s
/// fields 14 to 17, then 10 and 11).
fn usage() -> [u64; 6] {
    let stat = std::fs::read_to_string("/proc/self/stat").expect("/proc/self/stat");
    let fields: Vec<u64> = stat
        .rsplit_once(')')
        .expect("a stat line")
        .1
        .split_whitespace()
        .map(|field| field.parse().unwrap_or(0))
        .collect();
    [fields[11], fields[12], fields[13], fields[14], fields[7], fields[8]]
}

/// One case, five ways, `n` runs each: the medians, the CPU and faults per run, the answer's size and trades. A whole
/// (unsummarized) answer is checked byte for byte against here's each way, once, before the rounds (a summarized
/// answer names a run held by its hub, so it is checked by `a_sandboxed_run_writes_the_bytes_the_in_process_run_writes`).
fn measure(
    what: &str,
    n: usize,
    here: impl Fn() -> Response,
    over_pipes: impl Fn(bool) -> Response,
    child: impl Fn(bool) -> Response,
    reap: &dyn Fn(),
) {
    let answer = here();
    assert!(!matches!(answer, Response::Error(_) | Response::Refused(_)), "{what}: {answer:?}");
    let trades = match &answer {
        Response::RunResult(r) => r.n_trades.to_string(),
        Response::RunSummary(s) => s.n_trades.to_string(),
        _ => "-".to_string(),
    };
    let bytes = serde_json::to_vec(&answer).expect("encode");
    if let Response::RunResult(_) = &answer {
        for shared in [false, true] {
            let piped = serde_json::to_vec(&over_pipes(shared)).expect("encode");
            use_shared_memory(shared);
            let there = serde_json::to_vec(&child(shared)).expect("encode");
            reap();
            assert!(
                piped == bytes && there == bytes,
                "{what}: not here's bytes (shared memory: {shared})"
            );
        }
    }
    // Interleaved, one of each a round, so the box's load moves the five alike; the usage of the here and the child
    // runs summed over the rounds (`reap` waits until the last child is reaped, before a child run and after it).
    let mut took: [Vec<Duration>; 5] = Default::default();
    let (mut here_used, mut child_used) = ([0; 6], [[0; 6]; 2]);
    let add = |into: &mut [u64; 6], from: [u64; 6]| {
        let to = usage();
        into.iter_mut().zip(from.iter().zip(to)).for_each(|(sum, (a, b))| *sum += b - a);
    };
    for _ in 0..n {
        let at = usage();
        took[0].push(median(1, || drop(here())));
        add(&mut here_used, at);
        for shared in [false, true] {
            took[1 + usize::from(shared)].push(median(1, || drop(over_pipes(shared))));
        }
        for shared in [false, true] {
            use_shared_memory(shared);
            reap();
            let at = usage();
            took[3 + usize::from(shared)].push(median(1, || drop(child(shared))));
            reap();
            add(&mut child_used[usize::from(shared)], at);
        }
    }
    let [here_took, piped_pipe, piped_shm, child_pipe, child_shm] = took.map(|mut runs| {
        runs.sort();
        runs[runs.len() / 2]
    });
    let per_run = |ticks: u64| ticks * 10 / n as u64;
    let [pipe_used, shm_used] = child_used;
    println!(
        "MEASURE rhai-part {what}: {trades} trades, answer {} B as JSON, n {n} | here {here_took:?} \
         (cpu user {} sys {} ms, faults {}) | piped pipe {piped_pipe:?} shm {piped_shm:?} | child pipe \
         {child_pipe:?} (child cpu user {} sys {} ms, faults {}) shm {child_shm:?} (child cpu user {} sys {} ms, \
         faults {})",
        bytes.len(),
        per_run(here_used[0]),
        per_run(here_used[1]),
        here_used[4] / n as u64,
        per_run(pipe_used[2]),
        per_run(pipe_used[3]),
        pipe_used[5] / n as u64,
        per_run(shm_used[2]),
        per_run(shm_used[3]),
        shm_used[5] / n as u64,
    );
}

/// A Rhai case, three ways ([`measure`]), its files (a buffer's DRAFT) under `strategies`.
fn rhai_case(
    what: &str,
    n: usize,
    request: &Request,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    strategies: &Path,
    reap: &dyn Fn(),
) {
    measure(
        what,
        n,
        || answer_here_reading(request.clone(), store, strategies.to_path_buf()),
        |shared| piped(request, store, None, "", shared),
        |_| answer_in_a_child(request, store, strategies.to_path_buf()).expect("routed to a child"),
        reap,
    );
}

#[test]
#[ignore = "a measurement: run it alone with --ignored --nocapture, release build, on a lane"]
fn measure_a_rhai_runs_cost_by_part() {
    let _ = vike_boot::descriptors::mark_inherited_close_on_exec();
    use_the_multicall_as_the_sandbox();
    let (small, big) = (seeded_store(400), seeded_store(100_000));
    let check = |script: &str| Request::CheckRhai { script: script.to_string(), file: None };
    let reap = wait_for_the_last_child;
    // A buffer runs as the Studio's DRAFT (row 5.4): saved under `drafts`, run by its profile.
    let drafts = tempfile::tempdir().expect("a strategies folder");
    let buffer = |source: &str| {
        Request::RunBacktest(vike_backtesthub::test_support::rhai_draft_profile(
            drafts.path(),
            source,
        ))
    };
    let summarized = |run: Request| Request::Summarized(Box::new(run));
    let starters = super::checkout_starters();
    let cross = &starters
        .iter()
        .find(|(name, _)| name == "trend/sma_cross.rhai")
        .expect("the library's SMA cross starter")
        .1;
    rhai_case("a check", 21, &check(cross), &small, drafts.path(), &reap);
    rhai_case(
        "an empty buffer, 400 bars",
        21,
        &buffer("fn on_bar() {}"),
        &small,
        drafts.path(),
        &reap,
    );
    rhai_case("the SMA cross, 400 bars", 21, &buffer(cross), &small, drafts.path(), &reap);
    rhai_case(
        "an empty buffer, 100,000 bars",
        9,
        &buffer("fn on_bar() {}"),
        &big,
        drafts.path(),
        &reap,
    );
    rhai_case("the SMA cross, 100,000 bars", 9, &buffer(cross), &big, drafts.path(), &reap);
    let summary = summarized(buffer(cross));
    rhai_case("the SMA cross, 100,000 bars, summarized", 9, &summary, &big, drafts.path(), &reap);

    // The comparison: a `.rs` file over the same bars, on the path Rust already takes.
    let artifact = build_the_artifact();
    let (_project, strategies, restore) = enter_a_project_holding(&artifact);
    let pulse = Request::RunBacktest(file_profile(20, 0, ""));
    for (what, request) in
        [("pulse.rs, 100,000 bars", pulse.clone()), ("pulse.rs, summarized", summarized(pulse))]
    {
        measure(
            what,
            9,
            || answer_in_this_process(request.clone(), &big, loaded_here(&artifact), SOURCE.into()),
            |shared| piped(&request, &big, Some(loaded_here(&artifact)), SOURCE, shared),
            |_| answer_in_a_child(&request, &big, strategies.clone()).expect("a .rs file run"),
            &reap,
        );
    }
    std::env::set_current_dir(restore).expect("restore the working directory");
}
