//! **`vike-trader backtest run --local` is a served run with no socket** (the cloud plan's (щ)): the engine's
//! `--request-stdin` arm (`crates/vike-backtesthub/src/backtest_cli/request_stdin.rs`, what `--local` spawns) and a
//! backtesthub answering the SAME request over a socket give the same answer JSON, byte for byte, and leave the same
//! saved run, part for part, but for its id, its clock and what its CPU measured (the manifest's `run_id`,
//! `started_at`, `finished_at` and its `cost` but for the event-passes, the job record's `submitted_ms`): a single run,
//! a search and a walk-forward. The ONE difference is pinned too: a
//! profile that names a file on the operator's machine (`data.file`) runs locally and is refused when served.
//!
//! Both sides read one store through one datahub (`tests/support/local_datahub.rs`) and one strategy file (the
//! scratch's `trend/buy_hold.rhai`, in its user's folder); the served side is the daemon's own `serve_authed` over a
//! `StudyDirs` that saves into a runs root of the test's, dialled by the shipped client.

use std::collections::BTreeMap;
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use serde_json::Value;
use vike_backtesthub::backtesthub_server::{StudyDirs, serve_authed};
use vike_backtesthub::studio_run::StrategyFiles;
use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::proto::{Request, Response};

use crate::{engine, local_datahub};

/// One buy of `size` held over the demo tape's `synthetic/BTCUSDT/1h` series; [`GRID`] makes it a search.
const PROFILE: &str = r#"
name = "local-equals-served"

[data]
venue = "synthetic"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "1h"
from = "2025-01-01T00"
to = "2025-07-01T00"

[account]
initial_capital = 10000.0

[strategy]
file = "trend/buy_hold.rhai"
[strategy.params]
size = { order_units = 1.0 }
"#;

/// The grid a search over [`PROFILE`] walks.
const GRID: &str = "\n[paramscan]\nsize.order_units = [1.0, 2.0, 3.0]\n";

/// The fields of a saved run's documents that name its id or its clock, by part ([`documents`]' names): everything else
/// must match.
const VOLATILE: [(&str, &[&str]); 2] = [
    ("manifest.json", &["run_id", "started_at", "finished_at"]),
    ("section/job", &["submitted_ms"]),
];

/// A backtesthub over the datahub at `hub` that reads its strategy files under `strategies` and saves every run under
/// `runs_root`, served from a thread of this test: its address.
fn serve(hub: &str, strategies: PathBuf, runs_root: PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let addr = listener.local_addr().expect("its address").to_string();
    let store: Arc<dyn vike_data::HistoryStore + Send + Sync> =
        Arc::new(vike_datahub_client::HistoryStoreDatahub::new(hub));
    let study = StudyDirs {
        runs_root,
        strategies: StrategyFiles::hub(vike_strategy::file::scan::StrategyRoots::mine_only(
            strategies,
        )),
        save_backtest_runs: true,
        ..StudyDirs::working_directory()
    };
    let timeout = vike_hub_protocol::limits::SERVER_IDLE_READ_TIMEOUT;
    std::thread::spawn(move || serve_authed(listener, store, study, None, timeout));
    addr
}

/// The user's strategies folder of `scratch`'s project (`users/local/strategies`), where it planted
/// `trend/buy_hold.rhai`.
fn strategies_of(scratch: &engine::Scratch) -> PathBuf {
    let settings = scratch.path().join(vike_paths::state_path::PROJECT_SETTINGS_DIR);
    vike_paths::state_path::strategies_dir_beside(Some(&settings))
        .expect("a settings directory has a parent")
}

/// `request` answered by the shipped engine's `--request-stdin` arm in `scratch`, `extra` after it on the line.
fn answer_locally(scratch: &engine::Scratch, request: &Request, extra: &[&str]) -> Response {
    let mut child = scratch
        .engine()
        .arg("--request-stdin")
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn the engine");
    let body = serde_json::to_vec(request).expect("a request serializes");
    child.stdin.take().expect("its stdin").write_all(&body).expect("hand it the request");
    let out = child.wait_with_output().expect("the engine exits");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "the engine answered; stderr: {stderr}");
    assert!(stderr.contains("backtesthub: run saved to"), "…and says where it saved: {stderr}");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("an answer on stdout ({e}); stderr: {stderr}"))
}

/// The one saved run of the runs database `runs_root`: its address.
fn only_run(runs_root: &Path) -> PathBuf {
    let scan = vike_runs::scan_runs(runs_root);
    let runs: Vec<PathBuf> = scan.runs.iter().map(|run| run.dir.clone()).collect();
    assert_eq!(runs.len(), 1, "exactly one saved run in {}: {scan:?}", runs_root.display());
    runs.into_iter().next().expect("one")
}

/// Every part of the saved run `dir` by name (its manifest, each file it keeps, each section inflated as
/// `section/<name>`), the [`VOLATILE`] fields of a JSON one taken out.
fn documents(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let manifest = vike_runs::read_document(dir, vike_runs::MANIFEST_FILE).expect("its manifest");
    let mut parts: Vec<(String, Vec<u8>)> = vec![(vike_runs::MANIFEST_FILE.to_string(), manifest)];
    for name in vike_runs::run_files(dir).expect("its files").unwrap_or_default() {
        let bytes = vike_runs::read_run_file(dir, &name).expect("a run's file");
        parts.push((name, bytes));
    }
    for section in vike_runs::run_sections(dir).expect("its sections").unwrap_or_default() {
        let bytes = vike_runs::read_section(dir, &section).expect("a section");
        parts.push((format!("section/{section}"), bytes));
    }
    for (name, bytes) in parts {
        let text = String::from_utf8(bytes).expect("a run's document is text");
        let volatile = VOLATILE.iter().find(|(file, _)| *file == name).map(|(_, keys)| *keys);
        let text = match volatile {
            Some(keys) => {
                let mut doc: Value = serde_json::from_str(&text).expect("a JSON document");
                for key in keys {
                    let removed = doc.as_object_mut().and_then(|doc| doc.remove(*key));
                    assert!(removed.is_some(), "{name} carries `{key}`");
                }
                // What the run's CPU measured is never the same twice; what it passed over (`events`) is.
                if let Some(cost) = doc.get_mut("cost").and_then(Value::as_object_mut) {
                    cost.remove("cpu_ms");
                    cost.remove("peak_rss_bytes");
                }
                doc.to_string()
            }
            None => text,
        };
        out.insert(name, text);
    }
    out
}

/// One request through both pipes: the answers are one text, and the saved runs one set of documents.
fn same_answer_and_same_saved_run(request: Request) {
    let scratch = engine::Scratch::project();
    let store = scratch.path().join("store");
    let hub = local_datahub::serve(&store);
    assert!(local_datahub::seed_demo(&store) > 0, "precondition: the demo tape is in the store");
    scratch.dial(&hub);
    let served_folder = tempfile::tempdir().expect("the served runs' folder");
    let served_runs = served_folder
        .path()
        .join(vike_paths::state_path::RUNS_SUBDIR)
        .join(vike_paths::state_path::RUNS_DB_FILE);
    let addr = serve(&hub, strategies_of(&scratch), served_runs.clone());

    let local = answer_locally(&scratch, &request, &[]);
    let mut client = BacktesthubClient::connect(addr.as_str()).expect("dial the backtesthub");
    let (local, served) = match &request {
        Request::RunBacktest(profile) => {
            let Response::Report(local) = local else { panic!("a report locally: {local:?}") };
            (local, client.run_backtest(profile).expect("a served report"))
        }
        Request::RunParamscanProfile { profile_toml, .. } => {
            let Response::ParamscanReport(local) = local else {
                panic!("a search report locally: {local:?}")
            };
            let served = client.run_paramscan_profile(profile_toml, None, None);
            (local, served.expect("a served search report"))
        }
        Request::RunWalkforwardProfile { profile_toml } => {
            let Response::WalkforwardReport(local) = local else {
                panic!("a walk-forward report locally: {local:?}")
            };
            let served = client.run_walkforward_profile(profile_toml);
            (local, served.expect("a served walk-forward report"))
        }
        other => panic!("not a case: {other:?}"),
    };
    let local = local.whole_text().expect("its document");
    assert_eq!(local, served, "one request, one answer, whichever pipe carried it");

    let (local_run, served_run) = (only_run(&scratch.runs_root()), only_run(&served_runs));
    let (local_docs, served_docs) = (documents(&local_run), documents(&served_run));
    // Its record folded into its sections when the run finished (`vike_runs::JOB_SECTION`).
    let job = format!("section/{}", vike_runs::JOB_SECTION);
    assert!(local_docs.contains_key(&job), "the local run is a job's: {local_docs:?}");
    assert_eq!(
        local_docs.keys().collect::<Vec<_>>(),
        served_docs.keys().collect::<Vec<_>>(),
        "the same documents"
    );
    for (name, text) in &local_docs {
        assert_eq!(text, &served_docs[name], "{name} is the served run's");
    }
}

#[test]
fn a_local_single_run_answers_and_saves_what_a_served_one_does() {
    same_answer_and_same_saved_run(Request::RunBacktest(PROFILE.to_string()));
}

#[test]
fn a_local_search_answers_and_saves_what_a_served_one_does() {
    same_answer_and_same_saved_run(Request::RunParamscanProfile {
        profile_toml: format!("{PROFILE}{GRID}"),
        rank_by: None,
        search: None,
    });
}

/// `vike-trader backtest run --local` sends a `[walkforward]` profile as this verb (it was refused before (щ)).
#[test]
fn a_local_walk_forward_answers_and_saves_what_a_served_one_does() {
    let profile_toml = format!("{PROFILE}\n[walkforward]\nn_splits = 2\n");
    same_answer_and_same_saved_run(Request::RunWalkforwardProfile { profile_toml });
}

/// A CSV of `n` hourly bars from 2026-01-01T00 whose closes wander, as `data.file` reads one (decision 0268).
fn csv_bars(n: i64) -> String {
    let t0 = vike_utility::calendar::days_from_civil(2026, 1, 1) * 86_400_000;
    let mut text = String::from("time,open,high,low,close,volume\n");
    for i in 0..n {
        let close = 97.0 + (i % 7) as f64 + i as f64 * 0.05;
        let open = close - 0.25;
        let (ts, high, low) = (t0 + i * 3_600_000, close + 1.0, open - 1.0);
        text.push_str(&format!("{ts},{open},{high},{low},{close},10\n"));
    }
    text
}

/// ⚠ **The ONE allowance a local run has and a served one never does**: a profile that names a file on the
/// operator's own machine (`data.file`, a relative path read beside the profile, `--profile-dir`) runs locally, and
/// the very same request is refused by a served backtesthub.
#[test]
fn a_local_run_reads_the_file_its_profile_names_and_a_served_one_refuses_it() {
    let scratch = engine::Scratch::project();
    let hub = local_datahub::serve(&scratch.path().join("store"));
    scratch.dial(&hub);
    let profile_dir = scratch.path().join("profiles");
    std::fs::create_dir_all(&profile_dir).expect("the profile's directory");
    std::fs::write(profile_dir.join("bars.csv"), csv_bars(48)).expect("the CSV beside the profile");
    let profile = r#"
name = "local-file"

[data]
venue = "user"
symbols = ["TESTUSDT"]
kind = "bar"
interval = "1h"
from = "2026-01-01T00"
to = "2026-01-03T00"
file = "bars.csv"

[account]
initial_capital = 10000.0

[strategy]
file = "trend/buy_hold.rhai"
[strategy.params]
size = { order_units = 1.0 }
"#;
    let request = Request::RunBacktest(profile.to_string());

    let dir = profile_dir.to_str().expect("a UTF-8 scratch path");
    let Response::Report(local) = answer_locally(&scratch, &request, &["--profile-dir", dir])
    else {
        panic!("the local run answers a report");
    };
    let local = local.whole_text().expect("its document");
    assert!(local.contains("bars.csv"), "…over the file beside the profile: {local}");

    let served_folder = tempfile::tempdir().expect("the served runs' folder");
    let served_runs = served_folder
        .path()
        .join(vike_paths::state_path::RUNS_SUBDIR)
        .join(vike_paths::state_path::RUNS_DB_FILE);
    let addr = serve(&hub, strategies_of(&scratch), served_runs.clone());
    let mut client = BacktesthubClient::connect(addr.as_str()).expect("dial the backtesthub");
    let refused = client
        .run_backtest(profile)
        .expect_err("a served daemon opens no file of a profile")
        .to_string();
    assert!(refused.contains("`data.file`"), "it names the key: {refused}");
}

/// A deterministic walk of 64-bit states (xorshift): bytes deflate cannot shrink, and a price path every run reads
/// the same.
fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// **The one-run arm opens its runs database with NO whole-file scan** (`vike_runs::RunsDatabaseCheck::NoScan`, said
/// by `crates/vike-backtesthub/src/backtest_cli/request_stdin.rs`'s `answer` before anything reads or writes a run): a
/// database damaged where only that scan, or a read of the one damaged part, meets it is REFUSED by an open that scans,
/// as a hub's does, and the local run still saves its run into it. A local run that scanned would save nothing.
#[test]
fn a_local_run_does_not_scan_its_runs_database() {
    let scratch = engine::Scratch::project();
    let store = scratch.path().join("store");
    let hub = local_datahub::serve(&store);
    assert!(local_datahub::seed_demo(&store) > 0, "precondition: the demo tape is in the store");
    scratch.dial(&hub);
    // One run whose record is 6 MiB deflate cannot shrink: its one transaction passes the 1000 pages at which SQLite
    // checkpoints by itself, so the FILE holds every page. Then two pages of the record are overwritten.
    let folder = tempfile::tempdir().expect("the damaged database's folders");
    let source = folder.path().join("source").join("runs.db");
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let record: Vec<u8> = (0..6 << 20).map(|_| xorshift(&mut state).to_le_bytes()[0]).collect();
    vike_runs::open_run(&source, 1_756_000_000, &record, None).expect("a run with a record");
    let mut bytes = std::fs::read(&source).expect("its file");
    assert!(bytes.len() > record.len(), "precondition: the checkpoint put the record in the file");
    let middle = bytes.len() / 2 / 4096 * 4096;
    bytes[middle..middle + 8192].fill(0xff);
    let scanned = folder.path().join("scanned").join("runs.db");
    for runs in [&scanned, &scratch.runs_root()] {
        std::fs::create_dir_all(runs.parent().expect("its folder")).expect("the runs folder");
        std::fs::write(runs, &bytes).expect("the damaged database");
    }

    let scan = vike_runs::scan_runs(&scanned);
    assert!(
        matches!(&scan.diagnostics[..], [vike_runs::ScanDiagnostic::RootUnreadable { .. }]),
        "precondition: an open that scans refuses this file: {scan:?}"
    );
    // [`answer_locally`] asserts that the engine answered and said where it saved the run.
    let answer = answer_locally(&scratch, &Request::RunBacktest(PROFILE.to_string()), &[]);
    assert!(matches!(answer, Response::Report(_)), "the run is answered: {answer:?}");
}

/// **A MEASUREMENT's first half, not a check** (on a lane, by name, `-- --ignored --nocapture`): a 250,560-bar run
/// (174 days of one-minute bars read from a file, the repository's `strategies/trend/sma_cross.rhai` at 10/50) saved by
/// the one-run arm, as `vike-trader backtest run --local` saves one. Every part of the saved run is left, inflated, as
/// a file of the workspace's `tmp/runs-250k-parts/`, where `crates/vike-runs/src/tests/store.rs`'s
/// `measure_the_deflate_levels_on_a_saved_250k_bar_run` deflates each at every level.
#[test]
#[ignore = "a measurement: run it by name on a lane, -- --ignored --nocapture"]
fn measure_leave_the_parts_of_a_250k_bar_run() {
    const BARS: i64 = 174 * 1440;
    let scratch = engine::Scratch::project();
    let hub = local_datahub::serve(&scratch.path().join("store"));
    scratch.dial(&hub);
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = std::fs::read(workspace.join("strategies/trend/sma_cross.rhai"))
        .expect("the library's SMA cross");
    std::fs::write(strategies_of(&scratch).join("trend").join("sma_cross.rhai"), script)
        .expect("the strategy in the user's folder");
    let profile_dir = scratch.path().join("profiles");
    std::fs::create_dir_all(&profile_dir).expect("the profile's directory");
    // One-minute bars from 2026-01-01T00 whose closes walk at random from 100, a cent at the finest.
    let t0 = vike_utility::calendar::days_from_civil(2026, 1, 1) * 86_400_000;
    let (mut state, mut close) = (0x9e37_79b9_7f4a_7c15_u64, 100.0_f64);
    let mut csv = String::from("time,open,high,low,close,volume\n");
    for i in 0..BARS {
        let open = close;
        let step = (xorshift(&mut state) >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
        close = (open * (1.0 + step * 0.002) * 100.0).round() / 100.0;
        let (ts, high, low) = (t0 + i * 60_000, open.max(close) + 0.01, open.min(close) - 0.01);
        csv.push_str(&format!("{ts},{open},{high:.2},{low:.2},{close},10\n"));
    }
    std::fs::write(profile_dir.join("bars.csv"), csv).expect("the CSV beside the profile");
    let profile = r#"
name = "measure-250k"

[data]
venue = "user"
symbols = ["TESTUSDT"]
kind = "bar"
interval = "1m"
from = "2026-01-01T00"
to = "2026-06-24T00"
file = "bars.csv"

[account]
initial_capital = 10000.0

[strategy]
file = "trend/sma_cross.rhai"
[strategy.params]
fast = 10.0
slow = 50.0
size = { order_units = 10.0 }
"#;
    let dir = profile_dir.to_str().expect("a UTF-8 scratch path");
    let request = Request::RunBacktest(profile.to_string());
    let answer = answer_locally(&scratch, &request, &["--profile-dir", dir]);
    assert!(matches!(answer, Response::Report(_)), "the run is answered");

    let run = only_run(&scratch.runs_root());
    let manifest = vike_runs::read_document(&run, vike_runs::MANIFEST_FILE).expect("its manifest");
    let mut parts = vec![(vike_runs::MANIFEST_FILE.to_string(), manifest)];
    for name in vike_runs::run_files(&run).expect("its files").unwrap_or_default() {
        let bytes = vike_runs::read_run_file(&run, &name).expect("a run's file");
        parts.push((format!("file-{name}"), bytes));
    }
    for name in vike_runs::run_sections(&run).expect("its sections").unwrap_or_default() {
        let bytes = vike_runs::read_section(&run, &name).expect("a section");
        parts.push((format!("section-{name}"), bytes));
    }
    let left = workspace.join("tmp").join("runs-250k-parts");
    // Re-derivable scratch of this checkout: the last measurement's parts go first.
    let _ = std::fs::remove_dir_all(&left);
    std::fs::create_dir_all(&left).expect("the workspace's scratch folder");
    for (name, bytes) in &parts {
        println!("{name}: {} bytes", bytes.len());
        std::fs::write(left.join(name), bytes).expect("a part left for the deflate measurement");
    }
    println!("left in {}", left.display());
}
