//! `vike-backend ctrader-authorize` reaches REAL code — the cTrader one-time OAuth sign-in a release
//! ships — proven by running the compiled multicall as a subprocess rather than by reading `TOOLS`.
//!
//! `gatewayhub_verb_dispatches.rs`'s twin. A misnamed or missing row is `ToolRoute::Usage(2)`: exit 2
//! with the dispatcher's tool list, which every case below tells apart from the tool's own answer.
//!
//! ⚠ Every invocation here is one the tool answers from its command line alone (`--help`,
//! `--version`, a refused command line), BEFORE it reads the environment or opens the credential
//! store, so none touches a settings directory, a socket or a venue, and none sets
//! `VIKE_SETTINGS_DIR`. The flow itself (the store, the exchange) is never run by a test.
//!
//! ⚠ Whole-file gated on the `vike-gatewayhub` feature, the switch `crates/vike-backend/Cargo.toml`'s
//! row is behind, as the gateway daemon's is.
#![cfg(feature = "vike-gatewayhub")]

use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// How long an invocation that must ANSWER may take: a regression that made `--help` wait on a
/// listener or on standard input fails here with a diagnosis rather than parking a CI job.
const EXIT_DEADLINE: Duration = Duration::from_secs(30);

/// Run `vike-backend <args>` with no standard input and REQUIRE it to exit.
fn run(args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_vike-backend"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("spawn vike-backend {args:?}: {e}"));
    let deadline = Instant::now() + EXIT_DEADLINE;
    loop {
        match child.try_wait().expect("poll the child") {
            Some(_) => break,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "`vike-backend {}` did not exit within {EXIT_DEADLINE:?} — it is still RUNNING, \
                     which for this tool means it went past its command line",
                    args.join(" ")
                );
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    child.wait_with_output().expect("collect the exited child's output")
}

/// The dispatcher's own usage text opens with this phrase; the tool's never does.
const DISPATCHER_USAGE: &str = "vike-backend — one executable";

/// The command a release user types, which the tool's own texts must print.
const VERB: &str = "vike-backend ctrader-authorize";

/// The multicall's `--help` NAMES the verb.
#[test]
fn the_tool_list_names_ctrader_authorize() {
    let out = run(&["--help"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("ctrader-authorize"),
        "vike-backend --help does not list ctrader-authorize — TOOLS row missing or the feature was \
         not compiled in. Full output:\n{stdout}"
    );
}

/// `vike-backend ctrader-authorize --help` is the TOOL's page: exit 0 on stdout, under the release
/// command's name, naming the account flag and the headless `--paste` — not the dispatcher's list.
#[test]
fn the_verb_reaches_the_tools_own_help() {
    let out = run(&["ctrader-authorize", "--help"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "`ctrader-authorize --help` must exit 0; stderr: {stderr}");
    for needle in [VERB, "--account-id", "--paste", "--redirect-uri"] {
        assert!(stdout.contains(needle), "the tool's help names `{needle}`: {stdout:?}");
    }
    assert!(
        !stdout.contains(DISPATCHER_USAGE),
        "`ctrader-authorize --help` printed the DISPATCHER'S usage — the row did not resolve: \
         {stdout:?}"
    );
}

/// `--version` is answered by the tool (the image smoke probes every link with it).
#[test]
fn the_verb_answers_version() {
    let out = run(&["ctrader-authorize", "--version"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "`ctrader-authorize --version` must exit 0");
    assert!(stdout.contains("ctrader_authorize"), "the tool's own identity line: {stdout:?}");
}

/// No account named is the TOOL's refusal (decision 0156 item 6), on stderr with exit 2, under the
/// release command's name — never the dispatcher's usage, and before any store is opened.
#[test]
fn an_unnamed_account_is_the_tools_refusal_not_the_dispatchers() {
    let out = run(&["ctrader-authorize", "--paste"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "a refused command line exits 2; stderr: {stderr:?}");
    assert!(stderr.starts_with(&format!("{VERB}: ")), "named by the release command: {stderr:?}");
    assert!(stderr.contains("name the account"), "the refusal says what is missing: {stderr:?}");
    assert!(
        !stdout.contains(DISPATCHER_USAGE) && !stderr.contains(DISPATCHER_USAGE),
        "the dispatcher's own usage text appeared — the verb did not resolve. stdout: {stdout:?} \
         stderr: {stderr:?}"
    );
}
