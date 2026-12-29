//! The POSITIVE argv pins of decision 0155 for this crate's `backtesthub` binary and its research bins:
//! every command line an operator, a deployed unit or `vike-trader`'s spawn could write BEFORE `clap`
//! read it must still be ACCEPTED, with the same meaning, AFTER.
//!
//! ⚠ **Written against the hand-rolled readers FIRST and run unchanged against `clap`'s.** A case
//! here therefore asserts only what is true of both: a marker that proves the argv got PAST the
//! reader (an error that can only come from the step after it, such as `failed to load profile`
//! for a profile that does not exist), never the wording of a usage refusal, which `clap` owns now.
//! A refusal that exists to be refused stays in `flags.rs` and its siblings.
//!
//! ⚠ **The deployed spellings are in here by name**: `backtesthub --addr` (a flag with NO value, last
//! on the line, `deploy/vike-backtesthub.service`'s `ExecStart=`), `--addr HOST:PORT`,
//! `--addr=HOST:PORT`, and the argv `vike-trader` spawns the engine with
//! (`crates/vike-trader/src/cmd/backtest/execute.rs`'s `execute_local` and the `data` engine argv
//! builders under `crates/vike-trader/src/cmd/data/hist/`).

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use super::*;

// ---------------------------------------------------------------------------- the run verb

/// The marker of an argv the reader ACCEPTED and the profile load then failed on: the file does not
/// exist. It is printed by the step AFTER every flag has been read and every search rule applied,
/// so it is present exactly when the whole command line was accepted.
const GOT_PAST_THE_FLAGS: &str = "failed to load profile";

fn accepted_up_to_the_profile_load(project: &engine::Scratch, args: &[&str]) {
    let out = project
        .engine()
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("run backtest {args:?}: {e}"));
    let stderr = stderr_of(&out);
    assert_eq!(out.status.code(), Some(2), "`backtest {args:?}` stderr: {stderr:?}");
    assert!(
        stderr.contains(GOT_PAST_THE_FLAGS),
        "`backtest {args:?}` must be ACCEPTED by the argv reader and fail only on the profile \
         file that does not exist; stderr: {stderr:?}"
    );
}

/// Every spelling of the profile and of every search flag, spaced and inline, before and after the
/// positional. The profile `nope.toml` does not exist, so acceptance is visible without a store.
#[test]
fn every_run_spelling_an_operator_wrote_is_still_accepted() {
    let cases: &[&[&str]] = &[
        &["nope.toml"],
        &["--profile", "nope.toml"],
        &["--profile=nope.toml"],
        &["nope.toml", "--json"],
        &["--json", "nope.toml"],
        &["nope.toml", "--rank-by", "return"],
        &["nope.toml", "--rank-by=return"],
        &["nope.toml", "--rank-by", "SHARPE"],
        &["--rank-by", "max_dd", "nope.toml"],
        &["nope.toml", "--rank-by", "multi", "--json"],
        &["nope.toml", "--optimizer", "grid"],
        &["nope.toml", "--optimizer", "tpe", "--trials", "8", "--seed", "3"],
        &["nope.toml", "--optimizer=tpe", "--trials=8", "--seed=3"],
        &["nope.toml", "--optimizer", "TPE"],
        &["--optimizer", "tpe", "nope.toml"],
        &["nope.toml", "--optimizer", "euler", "--euler-depth", "2"],
        &["nope.toml", "--optimizer=euler", "--euler-depth=2"],
        &["nope.toml", "--optimizer", "genetic", "--seed", "7"],
        &["nope.toml", "--keep-trials", "returns"],
        &["nope.toml", "--keep-trials=none"],
        &["nope.toml", "--keep-trials", "scalars", "--resume", "20260101T000000-abc"],
        &["nope.toml", "--min-trades", "50"],
        &["nope.toml", "--min-trades=0"],
        &["nope.toml", "--progress", "json"],
        &["nope.toml", "--progress=none"],
        // The argv `vike-trader backtest run --local` spawns: `--profile` first, the search flags
        // spelled as themselves, then `--json`.
        &[
            "--profile",
            "nope.toml",
            "--rank-by",
            "return",
            "--optimizer",
            "tpe",
            "--trials",
            "9",
            "--seed",
            "1",
            "--json",
        ],
    ];
    // ONE scratch project for every spelling, each still its own spawn of the shipped binary: none gets
    // past the profile load, so none saves a run. Making a scratch's settings store was nearly all of
    // this test's time (MEASURED 2026-12-28 on a the latency box lane at load ~100: 45.5 s of 49.8 s for 26
    // scratches; the 26 children took 1.7 s), and 26 of them in a row met nextest's 240 s kill in CI.
    let project = engine::Scratch::project();
    for args in cases {
        accepted_up_to_the_profile_load(&project, args);
    }
}

/// `--list` and `--list-optimizers [--json]` answer without a store or a profile.
#[test]
fn the_listing_flags_are_still_accepted() {
    let out = run(&["--list"]);
    assert!(out.status.success(), "stderr: {:?}", stderr_of(&out));
    assert!(!out.stdout.is_empty());

    let out = run(&["--list-optimizers"]);
    assert!(out.status.success(), "stderr: {:?}", stderr_of(&out));
    let plain = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(plain.contains("tpe"), "{plain:?}");

    let out = run(&["--list-optimizers", "--json"]);
    assert!(out.status.success(), "stderr: {:?}", stderr_of(&out));
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("--json prints one JSON document");
    assert!(json.is_object(), "{json}");
}

/// Help and version, every spelling, answer on STDOUT with exit 0 and an empty STDERR.
#[test]
fn help_and_version_answer_on_stdout_in_every_spelling() {
    for flag in ["--help", "-h"] {
        let out = run(&[flag]);
        assert!(out.status.success(), "{flag}: {:?}", stderr_of(&out));
        assert!(stderr_of(&out).trim().is_empty(), "{flag}: {:?}", stderr_of(&out));
        let stdout = String::from_utf8_lossy(&out.stdout).to_lowercase();
        assert!(stdout.contains("usage"), "{flag}: {stdout:?}");
        assert!(stdout.contains("--optimizer"), "{flag}: {stdout:?}");
    }
    for flag in ["--version", "-V"] {
        let out = run(&[flag]);
        assert!(out.status.success(), "{flag}: {:?}", stderr_of(&out));
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(stdout.starts_with("backtesthub "), "{flag}: {stdout:?}");
        assert!(stdout.contains(vike_buildinfo::VERSION), "{flag}: {stdout:?}");
    }
}

/// `--store` on the run path is REFUSED BY NAME, in both spellings the old reader saw.
#[test]
fn the_store_flag_on_the_run_path_is_still_refused_by_name() {
    let (_dir, profile, store) = scratch(SINGLE_PROFILE);
    for args in
        [vec![profile.as_str(), "--store", store.as_str()], vec![profile.as_str(), "--store=x"]]
    {
        let out = run(&args);
        let stderr = stderr_of(&out);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {stderr:?}");
        assert!(stderr.contains("no longer reads history locally"), "{args:?}: {stderr:?}");
        assert!(!Path::new(&store).exists(), "a refusal opens nothing: {store}");
    }
}

/// `--search` keeps answering BY NAME in every spelling.
#[test]
fn the_retired_search_flag_is_still_refused_by_name() {
    for args in
        [vec!["x.toml", "--search", "tpe"], vec!["x.toml", "--search=tpe"], vec!["--search"]]
    {
        let out = run(&args);
        let stderr = stderr_of(&out);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr:?}");
        assert!(stderr.contains("--search is retired"), "{args:?}: {stderr:?}");
    }
}

// ---------------------------------------------------------------------------- the daemon

/// Spawn `backtest` as the daemon with the given argv, wait for `needle` on its stderr, then kill
/// it. The scratch project's `config.backtest_addr` row is `row` (the address a BARE `--addr`
/// serves on), so the test never binds the box's real compute port.
fn daemon_says(args: &[&str], row: &str, needle: &str) {
    let scratch = daemon_project(row);
    let mut child = scratch
        .engine()
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("spawn backtest {args:?}: {e}"));
    let stderr = child.stderr.take().expect("a piped stderr");
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut seen = Vec::new();
    let found = loop {
        match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(line) => {
                let hit = line.contains(needle);
                seen.push(line);
                if hit {
                    break true;
                }
            }
            Err(_) => break false,
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    assert!(found, "`backtest {args:?}` must print {needle:?}; stderr: {seen:#?}");
}

/// A scratch project whose `config.backtest_addr` row is `row`, with a datahub nobody listens on and
/// the rolling file off.
fn daemon_project(row: &str) -> engine::Scratch {
    let scratch = engine::Scratch::project();
    vike_secrets::plant_settings_rows(
        &scratch.path().join(vike_paths::state_path::PROJECT_SETTINGS_DIR),
        &vike_secrets::StoredSettings {
            settings: vec![
                vike_secrets::SettingRow {
                    section: "config".to_string(),
                    key: "datahub_addr".to_string(),
                    value: serde_json::Value::String(NO_DATAHUB.to_string()).to_string(),
                },
                vike_secrets::SettingRow {
                    section: "config".to_string(),
                    key: "backtest_addr".to_string(),
                    value: serde_json::Value::String(row.to_string()).to_string(),
                },
                vike_secrets::SettingRow {
                    section: "preferences".to_string(),
                    key: "log_file_level".to_string(),
                    value: "\"off\"".to_string(),
                },
            ],
            ..Default::default()
        },
    )
    .expect("plant the daemon's settings");
    scratch
}

/// The deployed unit is `backtesthub --addr` with NOTHING after it; the other spellings are the ones
/// an operator types. Every one becomes the daemon, on the address the line (or the row) names.
#[test]
fn every_address_spelling_becomes_the_daemon() {
    // BARE and last: the address is the `config.backtest_addr` row.
    daemon_says(&["--addr"], "127.0.0.1:0", "listening on 127.0.0.1:0");
    // BARE, followed by another flag: still no value.
    daemon_says(&["--addr", "--json"], "127.0.0.1:0", "listening on 127.0.0.1:0");
    daemon_says(&["--json", "--addr"], "127.0.0.1:0", "listening on 127.0.0.1:0");
    // A value: spaced and inline, and the row loses.
    daemon_says(&["--addr", "127.0.0.1:0"], "127.0.0.1:1", "listening on 127.0.0.1:0");
    daemon_says(&["--addr=127.0.0.1:0"], "127.0.0.1:1", "listening on 127.0.0.1:0");
    daemon_says(&["--json", "--addr", "127.0.0.1:0"], "127.0.0.1:1", "listening on");
}

/// A blank `--addr` is refused, never read as "the configured address".
#[test]
fn a_blank_address_is_still_refused() {
    for args in [vec!["--addr", ""], vec!["--addr="]] {
        let out = run(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {:?}", stderr_of(&out));
        assert!(!stderr_of(&out).contains("listening on"), "{args:?}");
    }
}

/// A NON-LOOPBACK `config.backtest_addr` without its consent row is a refused configuration, which a
/// restart meets again: the daemon exits `OPERATOR_NEEDED_EXIT`, the status the unit and the server
/// install's supervisor park on, and binds nothing. (The blank `--addr` above stays a usage error, 2.)
#[test]
fn a_non_loopback_row_refuses_the_daemon_with_operator_needed() {
    let scratch = daemon_project("0.0.0.0:0");
    let out = scratch.engine().arg("--addr").stdin(Stdio::null()).output().expect("run the daemon");
    let stderr = stderr_of(&out);
    assert_eq!(
        out.status.code(),
        Some(i32::from(vike_utility::cli::OPERATOR_NEEDED_EXIT)),
        "stderr: {stderr:?}"
    );
    assert!(stderr.contains("NOT loopback"), "the refusal names its cause: {stderr:?}");
    assert!(!stderr.contains("listening on"), "nothing was bound: {stderr:?}");
}

// ---------------------------------------------------------------------------- `trials`

/// `trials <id>` with every flag it takes, spaced and inline: the run (a FULL id, so it reaches the lookup) does not
/// exist, so the refusal is the lookup's — proof the argv was read.
#[test]
fn trials_accepts_every_spelling_up_to_the_run_lookup() {
    const NOPE: &str = "1756000000-nope-0";
    for args in [
        vec!["trials", NOPE],
        vec!["trials", NOPE, "--sort", "sharpe", "--top", "3"],
        vec!["trials", NOPE, "--sort=max_dd", "--top=3", "--json"],
        vec!["trials", NOPE, "--export-params", "p.toml"],
        vec!["trials", NOPE, "--export-params=p.toml", "--sort", "SCORE"],
    ] {
        let out = run(&args);
        let stderr = stderr_of(&out);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {stderr:?}");
        assert!(stderr.contains(&format!("no run \"{NOPE}\"")), "{args:?}: {stderr:?}");
    }
    let out = run(&["trials", "--help"]);
    assert!(out.status.success(), "{:?}", stderr_of(&out));
    assert!(String::from_utf8_lossy(&out.stdout).to_lowercase().contains("usage"));
}

// ---------------------------------------------------------------------------- the research bins

/// A bin spawned in a scratch directory with `args`; its stderr.
fn bin_stderr(exe: &str, args: &[&str]) -> (Option<i32>, String) {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let out = Command::new(exe)
        .current_dir(dir.path())
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("run {exe} {args:?}: {e}"));
    (out.status.code(), String::from_utf8_lossy(&out.stderr).to_string())
}

/// `cheap_np_askgate` reads its argv, then its entries file: a file that does not exist is the
/// marker. Every flag it takes is on the first line.
#[test]
fn cheap_np_askgate_accepts_every_flag_it_took() {
    let exe = env!("CARGO_BIN_EXE_cheap_np_askgate");
    for args in [
        vec![
            "--entries",
            "nope.csv",
            "--venue",
            "polymarket",
            "--theta",
            "0.05",
            "--size",
            "2",
            "--delay-ms",
            "100",
            "--live-ms",
            "1,2",
            "--out",
            "o.csv",
            "--json",
        ],
        vec!["--entries=nope.csv", "--theta=0.05", "--live-ms=1,2"],
    ] {
        let (code, stderr) = bin_stderr(exe, &args);
        assert!(code.is_some_and(|c| c != 0), "{args:?}: {stderr:?}");
        assert!(stderr.contains("--entries:"), "{args:?} must reach the entries read: {stderr:?}");
    }
    let (code, stderr) = bin_stderr(exe, &["--entries", "nope.csv", "--store", "x"]);
    assert!(code.is_some_and(|c| c != 0), "{stderr:?}");
    assert!(stderr.contains("no longer reads history locally"), "{stderr:?}");
    // No `--entries` is refused and the refusal names it.
    let (code, stderr) = bin_stderr(exe, &["--json"]);
    assert!(code.is_some_and(|c| c != 0), "{stderr:?}");
    assert!(stderr.contains("--entries"), "{stderr:?}");
}

#[test]
fn cheap_np_depth_accepts_every_flag_it_took() {
    let exe = env!("CARGO_BIN_EXE_cheap_np_depth");
    for args in [
        vec![
            "--entries",
            "nope.csv",
            "--venue",
            "polymarket",
            "--sizes",
            "10,50",
            "--theta",
            "0.05",
            "--order",
            "local_timestamp",
            "--consume-trades",
            "--out",
            "o.csv",
            "--json",
        ],
        vec!["--entries=nope.csv", "--sizes=10,50", "--order=local_timestamp"],
    ] {
        let (code, stderr) = bin_stderr(exe, &args);
        assert!(code.is_some_and(|c| c != 0), "{args:?}: {stderr:?}");
        assert!(stderr.contains("--entries:"), "{args:?} must reach the entries read: {stderr:?}");
    }
    let (code, stderr) = bin_stderr(exe, &["--entries", "nope.csv", "--store=x"]);
    assert!(code.is_some_and(|c| c != 0), "{stderr:?}");
    assert!(stderr.contains("no longer reads history locally"), "{stderr:?}");
}
