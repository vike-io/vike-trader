//! `backtesthub --help` is a SUCCESS whose text is STDOUT — the shipped-binary gate for the `backtesthub`
//! bin, the sibling of `crates/vike-trader/tests/help_cli.rs`.
//!
//! `--help` was not recognised AT ALL. The flag fell straight through to the required-argument
//! check, so `backtest --help` printed
//!
//! ```text
//! backtest: --profile <path> is required (or --list to show strategies)
//! ```
//!
//! to **stderr** and exited **2** — the worst of the four surfaces this PR fixes, because it does
//! not merely fail: it tells the user they forgot a flag they never meant to pass, while the help
//! text they asked for demonstrably exists (`--list` already printed to stdout and exited 0).
//!
//! It spawns the `backtesthub` bin (`CARGO_BIN_EXE_backtesthub`) — it used to be
//! behind `#![cfg(feature = "datafusion-store")]` while the bin carried `required-features`, a gate that died with the feature.
//! CI runs it in the roster `test` job. With the gate gone it is plain, so it is a module of the
//! `engine_cli` group binary (`tests/engine_cli.rs`), which compiles the shared spawn helper once.

use std::process::Output;

use crate::engine;

/// Nothing here persists a run, and it still goes through the scratch spawn: that is the one
/// spelling of an engine child in this crate's tests (`tests/support/engine.rs` says why), and a
/// bare invocation still initialises the file log under whatever project its directory resolves.
fn run(args: &[&str]) -> Output {
    engine::Scratch::project()
        .engine()
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("run backtest {args:?}: {e}"))
}

/// Both spellings: exit 0, usage on stdout, stderr quiet — and specifically NOT the
/// missing-`--profile` diagnostic, which is the wrong answer to this question.
#[test]
fn help_exits_zero_with_usage_on_stdout() {
    for flag in ["--help", "-h"] {
        let out = run(&[flag]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "`backtest {flag}` must exit 0 — a non-zero --help breaks `set -e` and every packaging \
             smoke test. status: {:?}, stderr: {stderr}",
            out.status.code()
        );
        assert!(
            stdout.to_lowercase().contains("usage:"),
            "`backtest {flag}` must print its usage to STDOUT; stdout: {stdout:?}, \
             stderr: {stderr:?}"
        );
        assert!(
            !stderr.contains("is required"),
            "`backtest {flag}` must not answer a help request by naming a missing argument — that \
             is the defect this gate exists for; stderr: {stderr:?}"
        );
        assert!(
            stderr.trim().is_empty(),
            "…and nothing on stderr at all: a successful --help produces no diagnostics; \
             stderr: {stderr:?}"
        );
    }
}

/// ⚠ **The usage text names the section by the name the profile FIELD has**, and it did not.
///
/// Ruling R2 renamed the parameter-search section `[sweep]` → `[paramscan]`
/// (`crates/vike-backtest/src/run/profile.rs`'s `ProfileBacktest::paramscan`), and this
/// binary's own `--help` went on telling operators to write `[sweep]` — deliberately at the time,
/// because the rename's operator-facing scope was `vike-trader`. A help text that names the OLD
/// spelling of a section is how an operator learns the old spelling, so the exclusion was
/// withdrawn and this is what holds it.
///
/// ⚠ **It asserts nothing about what the binary ACCEPTS**, and must not: `[sweep]` is a PERMANENT
/// serde alias and every profile written with it still loads —
/// `crates/vike-backtesthub/tests/engine_cli/search_persist_cli.rs`'s fixture is spelled that way on purpose so
/// the alias is exercised rather than merely promised. The help text mentioning the alias by name
/// is therefore correct and is not what this gate forbids; SPELLING THE SECTION AS `[sweep]` while
/// never naming `[paramscan]` is.
#[test]
fn the_usage_names_the_paramscan_section_rather_than_its_old_spelling() {
    let stdout = String::from_utf8_lossy(&run(&["--help"]).stdout).to_string();
    assert!(
        stdout.contains("[paramscan]"),
        "`backtest --help` must name the section as the profile field spells it: {stdout:?}"
    );
    assert!(
        stdout.contains("alias"),
        "…and must still tell an operator that their existing [paramscan] profiles keep working, \
         because the alias is permanent and a silent rename reads as a breaking change: {stdout:?}"
    );
}

/// `--version`/`-V`: the crate version on stdout, exit 0. It used to hit the same
/// missing-`--profile` arm as `--help`.
#[test]
fn version_prints_the_crate_version_on_stdout() {
    for flag in ["--version", "-V"] {
        let out = run(&[flag]);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "`backtest {flag}` must exit 0; status: {:?}, stderr: {stderr}",
            out.status.code()
        );
        assert!(
            stdout.contains(env!("CARGO_PKG_VERSION")),
            "`backtest {flag}` must print the version {:?} on stdout; stdout: {stdout:?}",
            env!("CARGO_PKG_VERSION")
        );
        assert!(
            stdout.starts_with("backtesthub "),
            "…named as the BINARY was invoked (`backtesthub`), not as the package \
             (`vike-backtest`) — a bug report quotes what it ran; stdout: {stdout:?}"
        );
    }
}

/// The negative half, so "exit 0 on --help" is never bought by making everything exit 0: a bare
/// invocation still fails, still on stderr, and still says what is missing.
#[test]
fn a_missing_profile_still_exits_non_zero_on_stderr() {
    let out = run(&[]);
    assert!(!out.status.success(), "a missing --profile must exit non-zero");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("--profile"), "the usage error still names it: {stderr:?}");
    assert!(out.stdout.is_empty(), "and prints nothing on stdout: {:?}", out.stdout);
}

/// A user indicator that does not load is said ONCE, under the binary's name: the line
/// `vike_rhai::load_and_install_user_indicators` hands back already says what it is, and the binary
/// used to say it again (`backtesthub: indicator not loaded — indicator not loaded — …`). A bare
/// invocation reaches the load: it runs before the missing-profile refusal.
#[test]
fn a_rejected_indicator_is_said_under_one_prefix() {
    let scratch = engine::Scratch::project();
    let indicators = scratch
        .path()
        .join(vike_paths::state_path::PROJECT_USER_DATA_DIR)
        .join(vike_paths::state_path::INDICATORS_SUBDIR);
    std::fs::create_dir_all(&indicators).expect("the indicators folder");
    // No `fn on_bar`, so the indicator does not compile.
    std::fs::write(indicators.join("broken.rhai"), "fn nope() { 1 }").expect("a broken indicator");
    let out = scratch.engine().output().expect("run backtest");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let line = stderr
        .lines()
        .find(|line| line.contains("broken.rhai"))
        .unwrap_or_else(|| panic!("the rejected file is said: {stderr:?}"));
    assert!(line.starts_with("backtesthub: indicator not loaded — "), "{line:?}");
    assert_eq!(line.matches("indicator not loaded").count(), 1, "{line:?}");
}

/// `--list` was already correct (stdout, exit 0) and is the reason the broken `--help` was so
/// misleading — the help text existed in spirit. Pinned so the fix cannot regress its reference.
#[test]
fn list_stays_a_success_on_stdout() {
    let out = run(&["--list"]);
    assert!(out.status.success(), "`backtest --list` must exit 0");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.trim().is_empty(), "…and print the registered strategies: {stdout:?}");
}
