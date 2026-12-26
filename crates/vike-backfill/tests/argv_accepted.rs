//! **Every command line an operator or a deployed unit could write for a `vike-backfill` bin and
//! have ACCEPTED stays accepted** (decision 0155 verdict 6), pinned over the SHIPPED binaries.
//!
//! Written against the hand-rolled argv code (the `CliSpec::triage` gate plus one-flag `arg` lookups) BEFORE the
//! bins moved to `clap`, run there, and run again unchanged after: a process boundary is the only
//! seam both generations share.
//!
//! ## How "accepted" is observed without doing the work
//!
//! A bin that accepts its argv goes on to do something, and the something must be harmless here. So
//! each case carries an argument that makes the run stop LOCALLY, after the argv was read and before
//! any network call or store write, with an exit code and a message that belong to the PROGRAM and
//! not to the argv reader: a `--start` that is not a date, an absent credential (the sandbox below has
//! no store, so the live gate refuses). A usage error from the argv reader exits 2 with different
//! words, so the exit code plus the program's own answer discriminate: a refusal's id
//! (`vike_backfill::refusals::RefusalBackfillBinId`, printed as `error [<id>]`, which no argv reader
//! prints).
//!
//! ## The sandbox
//!
//! The child gets an EMPTY environment but `VIKE_SETTINGS_DIR`, a temp project as its working
//! directory, and `--store` inside it, so no case reads a real credential store, a real hist store
//! or a log directory of the checkout.
//!
//! The deployed line is `deploy/vike-cohort-collector@.service`'s `ExecStart=`:
//! `vike-backend vikedata --exchange %i --schedule --catch-up 3 --store <dir>`, the multicall row over the SAME body
//! (`vike_backfill::vikedata_backfill_cli::run`) this file drives through the `vikedata_backfill` shim.
//!
//! `vikedata_backfill` is the one argv bin left (2026-11-28: the vendor, data.vike.io and trade-history bins are the
//! datahub's now), so the suite is the `vikedata` build's.

#![cfg(feature = "vikedata")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use vike_backfill::refusals::RefusalBackfillBinId;

const DEADLINE: Duration = Duration::from_secs(60);

/// One flag of a case: `Some(value)` for a valued flag, `None` for a switch.
type Flag = (&'static str, Option<String>);

struct Case {
    exe: &'static str,
    bin: &'static str,
    /// Where the argv comes from, for a failure message.
    origin: &'static str,
    flags: Vec<Flag>,
    code: i32,
    /// A substring of stdout + stderr that only the PROGRAM (not the argv reader) prints.
    said: &'static str,
}

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
    settings: PathBuf,
    store: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a temp project");
        let root = dir.path().to_path_buf();
        let settings = root.join("settings");
        std::fs::create_dir_all(&settings).expect("settings dir");
        Self { store: root.join("hist"), _dir: dir, root, settings }
    }
}

fn s(path: &Path) -> String {
    path.to_str().expect("utf-8 temp path").to_owned()
}

fn v(text: &str) -> Option<String> {
    Some(text.to_owned())
}

fn run(case: &Case, sandbox: &Sandbox, args: &[String]) -> Output {
    let mut child = Command::new(case.exe)
        .args(args)
        .env_clear()
        // A coverage run's profile path, else an instrumented child writes its profile in its cwd.
        .envs(std::env::var_os("LLVM_PROFILE_FILE").map(|path| ("LLVM_PROFILE_FILE", path)))
        // The name through its constant, not a literal: a literal here is a sighting the settings
        // registry scores against the `vike-backfill` row (`Naming::Literal` there), and a
        // `Command::env` is no read.
        .env(vike_secrets::SETTINGS_DIR_ENV, &sandbox.settings)
        .current_dir(&sandbox.root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("spawn {} {args:?}: {e}", case.bin));
    let deadline = Instant::now() + DEADLINE;
    loop {
        match child.try_wait().expect("poll the child") {
            Some(_) => break,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "`{} {}` ({}) did not exit within {DEADLINE:?}: it is doing real work, which a \
                     case in this file must never reach",
                    case.bin,
                    args.join(" "),
                    case.origin
                );
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    child.wait_with_output().expect("collect the exited child's output")
}

/// `--flag value` for a valued flag, `--flag` for a switch.
fn spaced(flags: &[Flag]) -> Vec<String> {
    flags
        .iter()
        .flat_map(|(flag, value)| {
            std::iter::once((*flag).to_owned()).chain(value.iter().cloned()).collect::<Vec<_>>()
        })
        .collect()
}

/// `--flag=value` for a valued flag, `--flag` for a switch.
fn equals(flags: &[Flag]) -> Vec<String> {
    flags
        .iter()
        .map(|(flag, value)| match value {
            Some(value) => format!("{flag}={value}"),
            None => (*flag).to_owned(),
        })
        .collect()
}

fn judge(case: &Case, sandbox: &Sandbox, args: &[String]) {
    let out = run(case, sandbox, args);
    let text =
        format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        out.status.code(),
        Some(case.code),
        "`{} {}` ({}) must be ACCEPTED and then stop on the program's own rule with exit {}; \
         output: {text}",
        case.bin,
        args.join(" "),
        case.origin,
        case.code
    );
    assert!(
        text.contains(case.said),
        "`{} {}` ({}) must stop on {:?}, not on the argv reader; output: {text}",
        case.bin,
        args.join(" "),
        case.origin,
        case.said
    );
}

fn cases(sb: &Sandbox) -> Vec<Case> {
    let store = s(&sb.store);
    // (The `exec_trade_backfill` case stood here: the bin was deleted on 2026-11-28, and a trade-history export is
    // the datahub's `ImportExecFills` verb, `vike-trader data history import binance-my-trades --file PATH --symbol S`.)
    let mut all: Vec<Case> = Vec::new();
    {
        // The deployed unit's ExecStart, byte for byte apart from the store path.
        all.push(Case {
            exe: env!("CARGO_BIN_EXE_vikedata_backfill"),
            bin: "vikedata_backfill",
            origin: "deploy/vike-cohort-collector@.service ExecStart=",
            flags: vec![
                ("--exchange", v("hyperliquid")),
                ("--schedule", None),
                ("--catch-up", v("3")),
                ("--store", Some(store.clone())),
            ],
            // The sandbox's project writes no `config.vikedata_hl_*` row, so the run polls nothing, says so and
            // exits 0 before any credential is read.
            code: 0,
            said: "attempts=0",
        });
        all.push(Case {
            exe: env!("CARGO_BIN_EXE_vikedata_backfill"),
            bin: "vikedata_backfill",
            origin: "docs/ops/cohort-collector.md: a narrowed refill",
            flags: vec![
                ("--schedule", None),
                ("--since", v("2026-09-08")),
                ("--until", v("2026-09-25")),
                ("--kind", v("funding")),
                ("--asset", v("MEME")),
                ("--store", Some(store.clone())),
            ],
            code: 0,
            said: "attempts=0",
        });
        all.push(Case {
            exe: env!("CARGO_BIN_EXE_vikedata_backfill"),
            bin: "vikedata_backfill",
            origin: "bin docs: periodic --days",
            flags: vec![
                ("--asset", v("BTC")),
                ("--axis", v("size")),
                ("--days", v("30")),
                ("--exchange", v("hyperliquid")),
                ("--api-base", v("http://127.0.0.1:9/v1")),
                ("--store", Some(store.clone())),
            ],
            code: 1,
            said: RefusalBackfillBinId::VikedataApiKeyMissing.word(),
        });
        all.push(Case {
            exe: env!("CARGO_BIN_EXE_vikedata_backfill"),
            bin: "vikedata_backfill",
            origin: "bin docs: ad-hoc --axis --grading --start --end",
            flags: vec![
                ("--asset", v("BTC")),
                ("--axis", v("pnl")),
                ("--grading", v("unrealized")),
                ("--start", v("2026-04-01")),
                ("--end", v("2026-04-08")),
                ("--store", Some(store.clone())),
            ],
            code: 1,
            said: RefusalBackfillBinId::VikedataApiKeyMissing.word(),
        });
        all.push(Case {
            exe: env!("CARGO_BIN_EXE_vikedata_backfill"),
            bin: "vikedata_backfill",
            origin: "bin usage: --panel --start --end",
            flags: vec![
                ("--asset", v("BTC")),
                ("--panel", None),
                ("--start", v("2026-04-01")),
                ("--end", v("2026-04-08")),
                ("--store", Some(store.clone())),
            ],
            code: 1,
            said: RefusalBackfillBinId::VikedataApiKeyMissing.word(),
        });
        // A program rule, reached only because the argv was read: still exit 2, still its own words.
        all.push(Case {
            exe: env!("CARGO_BIN_EXE_vikedata_backfill"),
            bin: "vikedata_backfill",
            origin: "the schedule's safety refusal",
            flags: vec![("--asset", v("BTC")), ("--schedule", None), ("--days", v("30"))],
            code: 2,
            said: RefusalBackfillBinId::VikedataScheduleWithBoundary.word(),
        });
    }

    // (The `vike_archive_backfill` and `events_api_backfill` cases stood here: both bins were deleted on 2026-11-28,
    // and data.vike.io's archive and events API are the datahub's `vike-archive` and `vike-events` vendor rows.)

    all
}

/// The spelling every deployed unit and every doc uses: `--flag value`.
#[test]
fn every_deployed_and_documented_argv_is_accepted() {
    let sandbox = Sandbox::new();
    let cases = cases(&sandbox);
    // Only the `vikedata` build carries an argv bin (the file's `cfg`): a featureless build compiles this suite out.
    assert!(!cases.is_empty(), "the table must not go empty");
    for case in &cases {
        judge(case, &sandbox, &spaced(&case.flags));
    }
}

/// Decision 0155 verdict 3: `--flag=value` is read everywhere. The hand-rolled bins REFUSED it
/// (`CliSpec::triage` called it an unknown argument), so this test is the one that is red on the old
/// code and green after the migration; the test above is green on both.
#[test]
fn the_equals_spelling_reads_the_same_as_the_spaced_one() {
    let sandbox = Sandbox::new();
    for case in &cases(&sandbox) {
        judge(case, &sandbox, &equals(&case.flags));
    }
}
