//! `--local`: the spawned standalone engine, its search order, the request it is handed and the
//! flag sets.

use std::path::PathBuf;
use std::process::Command;

use super::{MINIMAL_BAR_PROFILE, spawn_server_with_a_bar, write_temp_profile};
use vike_trader::test_support;

/// The report a stand-in engine answers (a typed report since protocol 10: a permutation test's), as its document is
/// written, so a `--json` run prints it verbatim.
#[cfg(unix)]
const STAND_IN_REPORT: &str = r#"{"trained":false,"seed":0,"real_score":0.0,"real_params":null,"permuted_scores":[],"at_or_above":0,"p_value":1.0,"data_warnings":[],"strategy_file":"","strategy_sha256":""}"#;

// ── --local: driving the standalone engine ──────────────────────────────────────────────────────

/// Run `vike-trader` with an environment that resolves no project settings, so `resolve_policy` (which
/// runs before every subcommand) cannot pick up this machine's real `policy` rows — and so that
/// `<project>/bin` resolves inside the case's own scratch rather than on the developer's box.
/// A project directory this test OWNS, plus the `settings/` child to hand [`run_cli`].
///
/// ⚠ **THE INVARIANT THIS EXISTS TO MAKE STRUCTURAL, because getting it wrong is invisible on the
/// box that writes the test.** [`run_cli`] sets `VIKE_SETTINGS_DIR`, and
/// `crates/vike-trader/src/boot.rs`'s `resolve_policy` computes `<project>` as that directory's
/// **PARENT**. So handing it a BARE `TempDir` makes `<project>` the SHARED SYSTEM TEMP ROOT, and
/// every `<project>/…` path a case reaches (`bin/`, and `tmp/` while a `--local` run still staged
/// its profile there) a path owned by whichever user created it first, on a `/tmp` that is 1777
/// sticky.
///
/// That is not hypothetical. `local_without_the_engine_binary_says_so` passed on a the CI box
/// verification lane as one user and FAILED in CI as another on the SAME box, with
/// `cannot create a scratch directory under /tmp/tmp: Permission denied (os error 13)` — the lane
/// had created `/tmp/tmp` at 0775 earlier the same day. The direction is SYMMETRIC: whoever runs
/// first locks the other out, so the test that "passes locally" proves nothing about the other user.
///
/// Returning the `settings` CHILD forces `<project>` to be the TempDir itself — owned by this test,
/// on every box and every user — and every case uses it, so the file has ONE pattern.
fn project_with_settings() -> (tempfile::TempDir, PathBuf) {
    let project = tempfile::tempdir().expect("tempdir");
    let settings = project.path().join("settings");
    std::fs::create_dir_all(&settings).expect("create settings");
    (project, settings)
}

/// The runner every case that PLANTS a stand-in engine under `<project>/bin/` goes through, so all
/// three inherit the `ETXTBSY` retry without having to know it exists.
///
/// ⚠ It is NOT the only spawn in this file, and that is why the rule is a check rather than a
/// convention: more than a dozen cases below call `Command::new(env!("CARGO_BIN_EXE_vike-trader"))`
/// directly, every one of them legitimately — they want the AMBIENT environment, which several are
/// asserting about, where this runner deliberately redirects the settings directory. None of them
/// plants an engine, and `planted_binary_retry.rs`'s
/// `a_case_that_plants_an_engine_may_not_spawn_the_cli_itself` is what keeps a new one from
/// copying the majority idiom into a case that does.
///
/// ⚠ The three planted cases are exec'd by the CHILD, which is why a lost coin toss has never
/// looked like a spawn error here: measured 2026-09-14,
/// `the_project_bin_engine_is_the_one_that_runs` failed on "the child's stdout is INHERITED, not
/// captured:" with an EMPTY value, because the `vike-trader` it drives could not exec the file this
/// test had just written. `test_support`'s module doc carries the mechanism; the predicate is the errno
/// alone, and a spawn failure that is not that errno still panics on the first attempt exactly as
/// this function did before.
fn run_cli(settings_dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    run_cli_with(settings_dir, args, &|_| {})
}

/// [`run_cli`], letting a case shape the child further — a working directory, a variable set or
/// removed — on top of the pinned settings directory. ONE runner underneath both, so a case that
/// needs more than the default environment still goes through the `ETXTBSY` retry rather than
/// growing a spawn of its own.
fn run_cli_with(
    settings_dir: &std::path::Path,
    args: &[&str],
    shape: &dyn Fn(&mut Command),
) -> std::process::Output {
    test_support::output_retrying_etxtbsy(&format!("run vike-trader {args:?}"), || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_vike-trader"));
        c.args(args)
            .env("VIKE_SETTINGS_DIR", settings_dir)
            .env_remove("VIKE_MAX_ORDER_NOTIONAL")
            .env_remove("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL");
        shape(&mut c);
        c
    })
}

/// `--local` with an engine that is not there is a CONNECT-class failure naming what is missing and
/// how to get it — not a panic, and not a usage error the user cannot act on.
///
/// ⚠ The engine is NAMED with `--engine` rather than left to the search. That is the only hermetic
/// way to test the miss: the search's third rung looks beside THIS executable, and a lane that has
/// also built `-p vike-backtesthub` into the same `target/` really does
/// have a `backtesthub` binary sitting there — so a test that relied on the search finding nothing
/// would pass on a developer box and fail in the full CI matrix, for a reason having nothing to do
/// with this code.
#[test]
fn local_without_the_engine_binary_says_so() {
    // ⚠ The `settings/` CHILD, never the bare TempDir — see `project_with_settings`.
    let (project, settings) = project_with_settings();
    let profile = write_temp_profile(MINIMAL_BAR_PROFILE, "local_missing");
    let absent = project.path().join("no-such-engine");

    let out = run_cli(
        &settings,
        &[
            "backtest",
            "run",
            "--local",
            "--engine",
            absent.to_str().expect("utf-8 temp path"),
            "--profile",
            profile.to_str().expect("utf-8 temp path"),
        ],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "a missing engine is a connect-class failure: {err}");
    assert!(err.contains("backtest"), "the message must name the missing engine: {err}");
    assert!(err.contains("--engine"), "…and how to point at one: {err}");
    // No profile is staged any more: the request goes to the engine on its stdin.
    assert!(!project.path().join("tmp").exists(), "nothing is written under <project>/tmp: {err}");
}

/// The two run MODES are exclusive, and each of the other's flags is REFUSED rather than ignored:
/// an `--engine` that reached a remote run would name a binary on the wrong machine, and an
/// `--addr` typed beside `--local` says the operator believes they are talking to a server.
/// (`--store` was the first example here until 2026-09-25, when it was refused on BOTH arms — see
/// `the_store_flag_is_refused_on_both_arms`.)
#[test]
fn the_local_and_remote_flag_sets_refuse_each_other() {
    // ⚠ Every row here is refused inside `parse_args`, which runs BEFORE `execute`, so this test
    // never reaches staging and its verdict could not flip on the `/tmp/tmp` ownership hazard. It
    // uses `project_with_settings` anyway so the file has ONE pattern — see that helper.
    let (_project, settings) = project_with_settings();
    let profile = write_temp_profile(MINIMAL_BAR_PROFILE, "local_modes");
    let p = profile.to_str().expect("utf-8 temp path");

    for (args, needle) in [
        (vec!["backtest", "run", "--local", "--profile", p, "--addr", "127.0.0.1:1"], "--addr"),
        (vec!["backtest", "run", "--profile", p, "--engine", "/tmp/backtest"], "--engine"),
        // ⚠ The three SEARCH rows that used to live here — `--optimizer tpe`, `--rank-by multi`,
        // `--trials 8` — are GONE with stage 7: the wire carries a method now
        // (`Request::RunParamscanProfile`'s `search`), so none of them is a usage error any more.
        // Their replacement is `crates/vike-trader/tests/cli_verbs/search_walkforward_cli.rs`'s
        // `every_search_knob_now_reaches_the_dial`, which asserts the OPPOSITE property against an
        // unreachable address. Deleting a row without replacing it would have left the widening
        // unasserted on this surface. What stays below is the SPELLING check, which is still a
        // local usage error on both routes and still costs no round trip.
        (vec!["backtest", "run", "--local", "--profile", p, "--rank-by", "bogus"], "--rank-by"),
        (vec!["backtest", "run", "--local", "--profile", p, "--optimizer", "bogus"], "--optimizer"),
    ] {
        let out = run_cli(&settings, &args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?} must be a usage error: {err}");
        assert!(err.contains(needle), "{args:?} must name the offending flag: {err}");
    }
}

/// `--store` is refused on BOTH arms since 2026-09-25, as a usage error that names the one command
/// which replaces it: every history read goes through a datahub (decision 0084), so files on this
/// machine are read through a key-less loopback one started on them.
#[test]
fn the_store_flag_is_refused_on_both_arms() {
    let (_project, settings) = project_with_settings();
    let profile = write_temp_profile(MINIMAL_BAR_PROFILE, "store_refused");
    let p = profile.to_str().expect("utf-8 temp path");
    for args in [
        vec!["backtest", "run", "--profile", p, "--store", "/tmp/store"],
        vec!["backtest", "run", "--local", "--profile", p, "--store", "/tmp/store"],
    ] {
        let out = run_cli(&settings, &args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?} must be a usage error: {err}");
        assert!(err.contains("--store"), "{args:?} must name the flag: {err}");
        assert!(err.contains("vike-backend datahub --store DIR"), "…and its replacement: {err}");
    }
}

/// A walk-forward and a permutation test run with `--local` too (the cloud plan's (щ)): the engine is
/// handed the verb the remote arm sends for each (`RunWalkforwardProfile`, and `RunBacktest` for the
/// `[permutation]` program) and its answer is printed as a served one's. A stand-in engine echoes the
/// request it was handed on stderr and answers [`STAND_IN_REPORT`] under that tag.
#[cfg(unix)]
#[test]
fn a_walkforward_and_a_permutation_test_reach_the_local_engine_as_their_served_verbs() {
    for (table, verb, answer) in [
        ("[walkforward]\nn_splits = 2\n", "RunWalkforwardProfile", "WalkforwardReport"),
        ("[permutation]\nhistories = 2\n", "RunBacktest", "PermutationReport"),
    ] {
        let (project, settings) = project_with_settings();
        let bin = project.path().join("bin");
        std::fs::create_dir_all(&bin).expect("create bin");
        test_support::plant_engine(
            &bin,
            "backtesthub",
            &format!(
                "#!/bin/sh\nprintf 'request=' >&2\ncat >&2\necho >&2\n\
                 printf '%s' '{{\"{answer}\":{{\"kind\":{{\"Permutation\":{STAND_IN_REPORT}}}}}}}'\n"
            ),
        );
        let profile =
            write_temp_profile(&format!("{MINIMAL_BAR_PROFILE}\n{table}"), "local_program");
        let p = profile.to_str().expect("utf-8 temp path");

        let out = run_cli(&settings, &["backtest", "run", "--local", "--profile", p, "--json"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{verb}: {stderr}");
        let request = stderr
            .lines()
            .find_map(|l| l.strip_prefix("request="))
            .unwrap_or_else(|| panic!("{verb}: the stand-in was handed no request: {stderr}"));
        let request: serde_json::Value =
            serde_json::from_str(request).expect("the request is JSON");
        assert!(request.get(verb).is_some(), "the engine was asked {verb}: {request}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert_eq!(stdout.trim(), STAND_IN_REPORT, "its report, verbatim");
        let _ = std::fs::remove_file(&profile);
    }
}

/// The engine found under `<project>/bin/` is the one that runs — the rung that answers on an
/// ordinary install, and the only one this crate can point at without an absolute path.
///
/// ⚠ A SCRIPT stands in for the engine, so this test asserts the plumbing (which binary, which
/// argv, whose exit code) without needing a DataFusion build in a `vike-trader` test lane. It is
/// unix-only for exactly that reason: a `#!` line is what makes a text file executable, and
/// Windows has no equivalent that `Command::new` will run.
#[cfg(unix)]
#[test]
fn the_project_bin_engine_is_the_one_that_runs() {
    let (project, settings) = project_with_settings();
    let bin = project.path().join("bin");
    std::fs::create_dir_all(&bin).expect("create bin");

    // The stand-in echoes its argv on stderr (its stdout is the answer this process reads) and exits
    // 7 — a code neither ladder assigns a meaning to, so seeing it proves this process ran THIS file
    // and folded ITS status rather than inventing one.
    test_support::plant_engine(
        &bin,
        "backtesthub",
        "#!/bin/sh\ncat >/dev/null\necho \"argv: $*\" >&2\nexit 7\n",
    );

    let profile = write_temp_profile(MINIMAL_BAR_PROFILE, "local_found");
    let out = run_cli(
        &settings,
        &[
            "backtest",
            "run",
            "--local",
            "--profile",
            profile.to_str().expect("utf-8 temp path"),
            "--json",
        ],
    );
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert!(stderr.contains("argv:"), "the child's stderr is INHERITED: {stderr}");
    assert!(stderr.contains("--request-stdin"), "the request goes on its stdin: {stderr}");
    assert!(
        stderr.contains("--profile-dir"),
        "…with the profile file's directory, where its own files are read: {stderr}"
    );
    assert_eq!(out.status.code(), Some(1), "an unclassified child code folds to 1: {stderr}");
    assert!(stderr.contains("exited 7"), "…and the real one is named: {stderr}");
}

/// **`run --local` saves where `backtest ls` reads.** The engine is TOLD the `user_data` directory
/// the reading verbs use, rather than left to find one — and an operator's own
/// `VIKE_USER_DATA_DIR` still wins exactly as it did.
///
/// # The defect this pins (measured on #2179's review)
///
/// The engine resolves its runs root for itself (`vike_paths::state_path::user_runs_db_from`): the
/// override, else a walk up from ITS working directory — and that walk does not read
/// `VIKE_SETTINGS_DIR`. The reader is `Resolved::user_data_dir`, the sibling of the settings
/// directory the boot resolved WITH that override. So this fixture — `VIKE_SETTINGS_DIR` naming
/// one project while the operator stands in another, whose `settings/` directory is a project
/// marker the engine's walk stops at — had the run saved in the project the operator stood in and
/// listed from the named one.
///
/// # What the two halves are, and why neither is a copy of the other
///
/// The stand-in engine prints the one variable it was handed; the READER's answer comes from the
/// same shipped binary under the same environment and working directory (`backtest show @last --local` over
/// an empty tree names the tree it looked in: `--local` reads this machine's runs, a plain read the
/// backtesthub's). The test hardcodes neither resolution — it asserts they are the
/// same directory. A stand-in cannot replay the engine's WALK, and needs not: a non-blank
/// `VIKE_USER_DATA_DIR` is honoured outright by the engine, so the variable IS the engine's answer.
///
/// ⚠ Three rows, and the BLANK one is not decoration: every resolver ignores a whitespace-only
/// value, so an empty `Environment=` line is the unset case — and an inherited blank used to reach
/// the engine as-is, which then walked. On a tree without the fix the first row fails on
/// `user_data=<unset>`.
#[cfg(unix)]
#[test]
fn the_local_engine_is_told_the_user_data_directory_a_local_read_reads() {
    use vike_paths::state_path::USER_DATA_DIR_ENV;

    let tmp = tempfile::tempdir().expect("tempdir");
    // The project `VIKE_SETTINGS_DIR` names…
    let named = tmp.path().join("named");
    let settings = named.join("settings");
    std::fs::create_dir_all(&settings).expect("create the named project");
    // …and the one the operator is standing in. Its `settings/` DIRECTORY is what makes the
    // engine's own walk stop here rather than climb to the named one.
    let standing = tmp.path().join("standing");
    std::fs::create_dir_all(standing.join("settings")).expect("create the other project");
    let elsewhere = tmp.path().join("strategy-library");

    // `${NAME-<unset>}`: the value when the variable is SET (blank included), the marker when not.
    // On stderr: its stdout is the answer this process reads, [`STAND_IN_REPORT`].
    let engine = test_support::plant_engine(
        tmp.path(),
        "backtesthub",
        &format!(
            "#!/bin/sh\ncat >/dev/null\necho \"user_data=${{{USER_DATA_DIR_ENV}-<unset>}}\" >&2\n\
             printf '%s' '{{\"Report\":{{\"kind\":{{\"Permutation\":{STAND_IN_REPORT}}}}}}}'\n"
        ),
    );
    let profile = write_temp_profile(MINIMAL_BAR_PROFILE, "local_user_data");
    let p = profile.to_str().expect("utf-8 temp path");

    // The user's home, `users/local`: where the runs are since they moved out of `user_data/`.
    let named_user_data = named.join("users").join("local");
    let elsewhere_str = elsewhere.to_str().expect("utf-8 temp path");
    let rows: [(&str, Option<&str>, &std::path::Path); 3] = [
        ("unset", None, named_user_data.as_path()),
        ("blank", Some("   "), named_user_data.as_path()),
        ("named outright by the operator", Some(elsewhere_str), elsewhere.as_path()),
    ];
    for (label, ambient, expected) in rows {
        let shape = |c: &mut Command| {
            c.current_dir(&standing);
            match ambient {
                None => c.env_remove(USER_DATA_DIR_ENV),
                Some(v) => c.env(USER_DATA_DIR_ENV, v),
            };
        };

        // The READER first, so a failure below cannot be blamed on the fixture: `--local` looks where
        // this row expects, and finds nothing there (exit 1, the tree named).
        let read = run_cli_with(&settings, &["backtest", "show", "@last", "--local"], &shape);
        let listing = String::from_utf8_lossy(&read.stderr);
        let read_root = expected
            .join(vike_paths::state_path::RUNS_SUBDIR)
            .join(vike_paths::state_path::RUNS_DB_FILE);
        assert_eq!(read.status.code(), Some(1), "{label}: {listing}");
        assert!(
            listing.contains(&read_root.display().to_string()),
            "{label}: `backtest show --local` must look in {} — {listing}",
            read_root.display()
        );

        // …then the WRITER: what the engine was told.
        let out = run_cli_with(
            &settings,
            &["backtest", "run", "--local", "--engine", engine.arg(), "--profile", p],
            &shape,
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{label}: {stderr}");
        let told = stderr
            .lines()
            .find_map(|l| l.strip_prefix("user_data="))
            .unwrap_or_else(|| panic!("{label}: the stand-in printed nothing: {stderr}"));
        assert_eq!(
            std::path::Path::new(told)
                .join(vike_paths::state_path::RUNS_SUBDIR)
                .join(vike_paths::state_path::RUNS_DB_FILE),
            read_root,
            "{label}: the engine was told `user_data={told}`, so it would save its run somewhere \
             `backtest ls` does not look"
        );
    }

    let _ = std::fs::remove_file(&profile);
}

/// `--preset` is applied CLIENT-SIDE in both modes, and the local arm hands the engine the
/// REWRITTEN profile inside the request the remote arm would send — the property that makes
/// `--local` a rehearsal for a remote run rather than a second, subtly different one.
#[cfg(unix)]
#[test]
fn a_preset_reaches_the_local_engine_as_a_rewritten_profile() {
    let (project, settings) = project_with_settings();
    let bin = project.path().join("bin");
    std::fs::create_dir_all(&bin).expect("create bin");

    // This stand-in prints the request it was handed on stderr, one line, so the test can read what
    // the child saw, and answers [`STAND_IN_REPORT`].
    test_support::plant_engine(
        &bin,
        "backtesthub",
        &format!(
            "#!/bin/sh\nprintf 'request=' >&2\ncat >&2\necho >&2\n\
             printf '%s' '{{\"Report\":{{\"kind\":{{\"Permutation\":{STAND_IN_REPORT}}}}}}}'\n"
        ),
    );

    let profile = write_temp_profile(MINIMAL_BAR_PROFILE, "local_preset");
    let preset = write_temp_profile("size = { order_units = 42.0 }\n", "local_preset_knobs");

    let out = run_cli(
        &settings,
        &[
            "backtest",
            "run",
            "--local",
            "--profile",
            profile.to_str().expect("utf-8 temp path"),
            "--preset",
            preset.to_str().expect("utf-8 temp path"),
        ],
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");

    let request = stderr
        .lines()
        .find_map(|l| l.strip_prefix("request="))
        .unwrap_or_else(|| panic!("the stand-in was handed no request: {stderr}"));
    let request: serde_json::Value = serde_json::from_str(request).expect("the request is JSON");
    let text = request["RunBacktest"].as_str().expect("a single run's request carries its profile");
    let seen: toml::Value = toml::from_str(text).expect("the child was handed valid TOML");
    assert_eq!(
        seen["strategy"]["params"]["size"]["order_units"].as_float(),
        Some(42.0),
        "the preset's knob reached the engine: {text}"
    );
    // …and the operator's own profile is untouched on disk.
    assert_eq!(std::fs::read_to_string(&profile).expect("read back"), MINIMAL_BAR_PROFILE);
}

/// THE INVERSION, end to end: no file anywhere, a profile built entirely from flags, through the
/// real loopback backtesthub.
///
/// The store holds one bar of the series (a series with no bar in the window is refused) — this asserts
/// the flags → profile → wire → engine → report path, not a result.
#[test]
fn a_profile_built_entirely_from_flags_reaches_the_engine() {
    let addr = spawn_server_with_a_bar();
    let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args([
            "backtest",
            "run",
            "--addr",
            &addr.to_string(),
            "--venue",
            "binance",
            "--symbol",
            "BTCUSDT",
            "--interval",
            "1d",
            "--from",
            "0",
            "--to",
            "100000",
            "--strategy",
            "trend/buy_hold.rs",
            "--cash",
            "1000",
            "--set",
            "strategy.params.size.order_units=1.0",
            "--set",
            "strategy.params.symbol=BTCUSDT",
            "--json",
        ])
        .output()
        .expect("run vike-trader backtest");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "a flags-only run must succeed; stderr: {stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("final_equity"), "a real report came back: {stdout}");
}

/// `--show-effective` prints the built profile and RUNS NOTHING: exit 0, no dial, no engine.
///
/// ⚠ `--addr 127.0.0.1:1` is a port nothing listens on. A run would exit 3; exit 0 with a profile
/// on stdout is what proves the flag stopped before the socket.
#[test]
fn show_effective_prints_a_usable_profile_and_never_dials() {
    let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args([
            "backtest",
            "run",
            "--addr",
            "127.0.0.1:1",
            "--venue",
            "binance",
            "--symbol",
            "BTCUSDT",
            "--interval",
            "1d",
            "--from",
            "0",
            "--to",
            "100000",
            "--strategy",
            "trend/buy_hold.rs",
            "--cash",
            "1000",
            "--show-effective",
        ])
        .output()
        .expect("run vike-trader backtest");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "--show-effective is a success; stderr: {stderr}");
    assert!(!stderr.contains("cannot connect"), "it must not have dialled: {stderr}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let v: toml::Value = toml::from_str(&stdout).unwrap_or_else(|e| panic!("{e}; {stdout}"));
    assert_eq!(v["data"]["venue"].as_str(), Some("binance"));
    assert_eq!(v["data"]["kind"].as_str(), Some("bar"), "the implied default is in the document");
}

/// `--write-profile` writes what the flags built, and refuses to clobber an existing file.
#[test]
fn write_profile_writes_a_runnable_file_and_refuses_to_clobber() {
    // ⚠ A self-deleting handle, held for the whole test. This file's `journal_scratch_gate` row is
    // pinned `file-only`, so a hand-minted temp DIRECTORY here would change the shape that pin
    // recorded without the gate saying so.
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("written.toml");
    let p = path.to_str().expect("utf-8 temp path");

    let base = [
        "backtest",
        "run",
        "--venue",
        "binance",
        "--symbol",
        "BTCUSDT",
        "--interval",
        "1d",
        "--from",
        "0",
        "--to",
        "100000",
        "--strategy",
        "trend/buy_hold.rs",
        "--cash",
        "1000",
        "--show-effective",
        "--write-profile",
    ];
    let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args(base)
        .arg(p)
        .output()
        .expect("run vike-trader backtest");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let written = std::fs::read_to_string(&path).expect("the file was written");
    let v: toml::Value = toml::from_str(&written).expect("written TOML");
    assert_eq!(v["account"]["initial_capital"].as_integer(), Some(1000));
    assert!(!written.starts_with('#'), "the WRITTEN file is the bare document, no origin header");

    // …and a second write onto the same path refuses rather than clobbering.
    let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args(base)
        .arg(p)
        .output()
        .expect("run vike-trader backtest");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "clobbering is a usage error; stderr: {stderr}");
    assert!(stderr.contains(p), "the refusal names the path: {stderr}");
}

/// A `--local` run whose profile came from FLAGS needs NO PROJECT: the request goes to the engine on
/// its stdin, so there is no file to stage and nowhere it must be staged. It reaches the engine (here
/// a missing one, the connect rung) with no project above it.
///
/// ⚠ The absence of a project is ARITHMETIC, not the filesystem's: a RELATIVE `VIKE_SETTINGS_DIR`
/// has `""` as its parent, which `crates/vike-trader/src/boot.rs`'s `resolve_policy` drops, so
/// `project_root` is `None` on every box whatever sits above the system temp directory.
#[test]
fn local_with_a_flags_built_profile_needs_no_project() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let absent = cwd.path().join("no-such-engine");
    let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args([
            "backtest",
            "run",
            "--local",
            "--engine",
            absent.to_str().expect("utf-8 temp path"),
            "--venue",
            "binance",
            "--symbol",
            "BTCUSDT",
            "--from",
            "0",
            "--to",
            "100000",
            "--strategy",
            "trend/buy_hold.rs",
            "--cash",
            "1000",
        ])
        .current_dir(cwd.path())
        .env("VIKE_SETTINGS_DIR", "settings")
        .env_remove("VIKE_MAX_ORDER_NOTIONAL")
        .env_remove("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL")
        .output()
        .expect("run vike-trader backtest");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "it reaches the (missing) engine: {stderr}");
    assert!(!stderr.contains("stage"), "…and stages nothing: {stderr}");
}

/// ⚠ THE §15.1 ONE-ROSTER GATE'S CLI LEG. Every method the protocol names must be ACCEPTED by this
/// binary's arg parser on BOTH routes — `--local` and remote — because `OPTIMIZERS` was a
/// three-element array refusing `genetic` at parse time, on both, and a spelling check that has
/// drifted from the roster is invisible until somebody types the missing name.
///
/// Acceptance is proven NEGATIVELY: a usage error is exit 2, so "not 2" means the parser let it
/// through. What happens afterwards (an unreachable daemon, a missing engine) is not this test's
/// business — which is exactly why it asserts on the rung rather than on success.
///
/// ⚠ **The local route NAMES an engine that is not there**, and it did not until 2026-09-26. Left to
/// the search, `--local` found whatever `backtest` sat beside this executable — a real one, on any
/// lane that had also built `-p vike-backtesthub` into the same `target/`
/// — and a real engine spawned from here inherits `cargo test`'s working directory, resolves the
/// CHECKOUT as its project, and saves whatever it runs there. That is not hypothetical for this
/// file: three single runs of its profile, handed over through `--local`'s staged copy, were found
/// in a the CI box lane checkout. Today's engine refuses a search over a profile with no grid, so this
/// case saves nothing even when it finds one; it still ran a real engine the file never meant to.
/// `test_support`'s `PlantedEngine::arg` doc already states the rule — no case may rely on the search —
/// and an absent `--engine` is the cheapest way to obey it here.
#[test]
fn every_roster_method_is_accepted_on_both_routes() {
    let (project, settings) = project_with_settings();
    let profile = write_temp_profile(MINIMAL_BAR_PROFILE, "roster");
    let p = profile.to_str().expect("utf-8 temp path");
    let absent = project.path().join("no-such-engine");
    let no_engine = absent.to_str().expect("utf-8 temp path");

    for name in vike_model::run_request::search_methods::SEARCH_METHODS {
        for route in [vec!["--addr", "127.0.0.1:1"], vec!["--local", "--engine", no_engine]] {
            let mut args = vec!["backtest", "run", "--profile", p, "--optimizer", name];
            args.extend(route.iter().copied());
            // genetic refuses an absent seed by design — supply one so the ROSTER, not the seed
            // rule, is what this test measures.
            if name == "genetic" {
                args.extend(["--seed", "7"]);
            }
            let out = run_cli(&settings, &args);
            let err = String::from_utf8_lossy(&out.stderr);
            assert_ne!(
                out.status.code(),
                Some(2),
                "--optimizer {name} must not be a USAGE error on {route:?}: {err}"
            );
        }
    }

    // …and the check is real: a name outside the roster IS a usage error, on both routes.
    for route in [vec!["--addr", "127.0.0.1:1"], vec!["--local", "--engine", no_engine]] {
        let mut args = vec!["backtest", "run", "--profile", p, "--optimizer", "bogus"];
        args.extend(route.iter().copied());
        let out = run_cli(&settings, &args);
        assert_eq!(out.status.code(), Some(2), "{}", String::from_utf8_lossy(&out.stderr));
    }

    let _ = std::fs::remove_file(&profile);
}
