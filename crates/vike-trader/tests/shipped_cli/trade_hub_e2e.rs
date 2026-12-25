//! End-to-end proof that `vike-trader trade` can actually PLACE AN ORDER — the two defects a clean
//! install found, gated together because one user hits them in sequence in one session.
//!
//! Hermetic and loopback-only, the same shape as `tests/shipped_cli/backtest_cli.rs` one layer up: a REAL
//! PAPER node (`crates/vike-tradehub/src/test_support.rs`'s `spawn_paper_node`: the maker of
//! `vike_tradehub_core::test_support::paper_maker` and the real `vike_tradehub::{server, publish}`,
//! the harness `crates/vike-tradehub/tests/control_roundtrip.rs` established) bound on an ephemeral
//! `127.0.0.1:0` port, driven by the SHIPPED bin via `CARGO_BIN_EXE_vike-trader`. No credentials, no
//! venue, no external network; this box's device key is made from an obviously-fake `DUMMY-*` value
//! and written into a throwaway settings directory. The paper mount has no feed, so the maker never quotes and the
//! ONLY orders in the node's book are the ones the REPL placed.
//!
//! # What each test would have caught
//!
//! - [`repl_submit_places_an_order_end_to_end`] — **both defects at once, through the shipped
//!   binary.** The device key exists ONLY in the settings database (the process environment is
//!   explicitly scrubbed of them), so a client that reads `std::env::var` and nothing else prints
//!   "nothing to do" and exits 1 — DEFECT 2. Past that, the `submit` line must arrive at the node
//!   with a pre-minted `order_client_id`, or the server answers "remote submit requires a
//!   pre-minted order_client_id" and books nothing — DEFECT 1. The assertion is not the printed
//!   line alone: the order is read back off a SEPARATE observe connection to the node's own pushed
//!   snapshot, so it proves an order exists, not that a message was formatted.
//! - [`repl_with_no_key_anywhere_names_the_store_it_looked_in`] — the honest failure. With no
//!   device key in the store the command still exits 1, but the message NAMES the store path and
//!   how this box gets a key. The old message said "not set in the environment" while the keys sat
//!   unread in that file.
//! - [`two_submits_in_one_session_book_two_distinct_orders`] — the mint is per ORDER, not per
//!   session. The node refuses a repeated id (it used to book ONE order and silently drop the
//!   second); only counting the orders at the node catches a regression.
//! - [`a_node_with_control_disabled_says_so_instead_of_blaming_the_key`] — the write refusal named
//!   the wrong cause. With the node's `tradehub_control` off and a VALID key in the store, every
//!   write once blamed a missing key, sending the operator after a key that was never the problem.
//!   The wiring is what broke — all three causes produced `control: None` — so only a real refused
//!   handshake proves the right one is reported.
//! - [`submit_refuses_an_unmintable_order_client_id_while_cancel_warns_and_still_sends`] — `submit` and
//!   `cancel` taught different rules about the same field. Both speak about the charset now, with
//!   deliberately different force; the test pins BOTH halves, because making them agree by
//!   tightening `cancel` would leave an order placed through another surface uncancellable here.
//! - [`the_preview_prints_typed_numbers_without_a_float_tail`] — `0.4 * 3` reached the guardrail
//!   line as `1.2000000000000002`. The renderer's own tests live in `vike_client::verbs`; this proves the
//!   REPL uses it, on both preview lines.
//!
//! # The ONE-SHOT kill switch (`vike-trader trade halt` / `resume`)
//!
//! ⚠ **These three exist because the write path they drive shipped with no test that reached it.**
//! Ruling 17 gave `halt`/`resume` their own argv verbs — a command a runbook or a unit file can run
//! against a LIVE order-signing daemon — and every test of it was a unit test of the PARSER. A
//! parser test cannot see the four things that actually stop a node: that the resolved command
//! reaches the wire, that the node applies it, that the confirm gate is between them, and what the
//! exit code is. All three below run the SHIPPED binary against the same in-process paper node the
//! REPL tests use, and each asserts the mode the node ENDS IN — read back off an independent
//! observe connection, never off a printed line.
//!
//! - [`the_one_shot_halt_and_resume_change_the_nodes_trading_mode`] — the write path end to end,
//!   both directions, with the exit code. A `halt` that printed "accepted" and left the node Active
//!   passes every other test in this repository.
//! - [`a_one_shot_halt_with_a_closed_stdin_aborts_and_halts_nothing`] — the confirm gate: EOF is a
//!   NO, the exit is non-zero, and **the node is still Active afterwards**. Asserting the printed
//!   "aborted" line alone would pass on a build that sent the command and then said otherwise.
//! - [`a_piped_confirmation_halts_the_node_without_yes`] — the TRUE behaviour of a non-terminal
//!   stdin, pinned because the shipped `--help` and `docs/ops/kill-switches.md` both claimed the
//!   opposite ("a piped stdin reads as NO") until 2026-09-10. It is a `read_line`: `y` on a pipe
//!   confirms. This test fails the day that stops being true, which is the day those words have to
//!   change back — see `crates/vike-trader/src/cmd/trade/write.rs`'s `confirm_stdin`.
//!
//! # A settings write asks ONE question (`docs/decisions/0086` point 7)
//!
//! - [`a_policy_set_setting_goes_out_after_one_confirm`] — the REPL used to ask a SECOND question
//!   after the `y/N`, a retype of the key that `--yes` could not answer. Over a pipe that prompt ate
//!   whatever line came next, so a `set-setting …` / `y` / `quit` session wrote NOTHING. Judged by
//!   the ROW on the node's own settings database, not by a printed line — and the `old → new` line
//!   the operator confirms against must print before the write's result does.
//! - [`a_policy_set_setting_under_yes_goes_out_with_no_prompt`] — `--yes` covers the settings
//!   write like every other write verb; nothing is left for a script to be unable to answer.
//!
//! ⚠ These drive the REPL over a PIPE, not a terminal. `rustyline` falls back to plain line reads
//! when stdin is not a tty, which is what makes the shipped binary testable at all; `--yes` skips
//! the interactive confirm. A pipe also means the harness's own writes RACE the child, and one of
//! these tests expects the binary to be GONE before it reads anything — so [`run_trade`] takes a
//! [`Liveness`] declaring which case it is. See that enum for why a blanket "ignore `BrokenPipe`"
//! would be the wrong fix.
//!
//! [`repl_submit_places_an_order_end_to_end`]: repl::repl_submit_places_an_order_end_to_end
//! [`repl_with_no_key_anywhere_names_the_store_it_looked_in`]: repl::repl_with_no_key_anywhere_names_the_store_it_looked_in
//! [`two_submits_in_one_session_book_two_distinct_orders`]: repl::two_submits_in_one_session_book_two_distinct_orders
//! [`a_node_with_control_disabled_says_so_instead_of_blaming_the_key`]: repl::a_node_with_control_disabled_says_so_instead_of_blaming_the_key
//! [`submit_refuses_an_unmintable_order_client_id_while_cancel_warns_and_still_sends`]: repl::submit_refuses_an_unmintable_order_client_id_while_cancel_warns_and_still_sends
//! [`the_preview_prints_typed_numbers_without_a_float_tail`]: repl::the_preview_prints_typed_numbers_without_a_float_tail
//! [`the_one_shot_halt_and_resume_change_the_nodes_trading_mode`]: one_shot::the_one_shot_halt_and_resume_change_the_nodes_trading_mode
//! [`a_one_shot_halt_with_a_closed_stdin_aborts_and_halts_nothing`]: one_shot::a_one_shot_halt_with_a_closed_stdin_aborts_and_halts_nothing
//! [`a_piped_confirmation_halts_the_node_without_yes`]: one_shot::a_piped_confirmation_halts_the_node_without_yes
//! [`a_policy_set_setting_goes_out_after_one_confirm`]: set_setting::a_policy_set_setting_goes_out_after_one_confirm
//! [`a_policy_set_setting_under_yes_goes_out_with_no_prompt`]: set_setting::a_policy_set_setting_under_yes_goes_out_with_no_prompt

use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Command, Stdio};
use vike_model::Venue;

use vike_hub_protocol::auth::HubKeys;
use vike_model::TradingState;
use vike_tradehub::server;
use vike_tradehub_client::TradehubCoreHandle;
use vike_tradehub_core::StrategyCorePaper;

use crate::common;
use std::time::Duration;
use vike_log::poll::wait_until;

/// The paper mount's symbol. Any string works — nothing resolves it against a venue.
const TOKEN: &str = "CLI_TRADE_E2E_TOKEN";

/// Obviously-fake key VALUES, each naming a fixture device (`common::device_for`) the node lists at a
/// role — and the `DUMMY-` prefix makes it unmistakable in a diff or a process listing that no real
/// credential is involved.
const OBSERVE_KEY: &str = "DUMMY-observe-key-for-the-vike-trader-e2e";
const CONTROL_KEY: &str = "DUMMY-control-key-for-the-vike-trader-e2e";

/// A resting limit far from any market: with no feed it stays WORKING forever, so the node's
/// snapshot deterministically carries exactly what the REPL placed.
const SUBMIT_LINE: &str = "submit polymarket CLI_TRADE_E2E_TOKEN buy 20 @0.40";

/// Build a PAPER node and serve it on an ephemeral loopback port, the client's device listed at a
/// writing role and the core's `CommandSink` threaded in (control ENABLED). The returned mount keeps the core alive.
fn spawn_hub() -> (StrategyCorePaper, SocketAddr) {
    spawn_hub_with_control(true)
}

/// [`spawn_hub`], with the node's CONTROL scope on or off.
///
/// `control_enabled = false` reproduces a node that refuses the CONTROL scope (a node started WITHOUT
/// `flags.tradehub_control`): the client's device is listed at `observe` alone, so its `Scope::Write`
/// handshake is refused while its reads pass. The client still holds a perfectly good key — which is
/// the entire point of the case.
fn spawn_hub_with_control(control_enabled: bool) -> (StrategyCorePaper, SocketAddr) {
    // No settings source: these cases drive the TRADE path; the SettingsShow arm's answer shape is
    // pinned in vike-tradehub's tests/daemon/settings_show.rs.
    spawn_hub_serving(control_enabled, None, "control")
}

/// [`spawn_hub`], with the node serving a SETTINGS source over `settings_dir` — the node-side
/// store a `set-setting` line writes into (`docs/decisions/0086`: one row in
/// `<settings_dir>/db/vike.db`), read and written by the same arm the shipped daemon runs. The
/// client's device is listed at the ADMIN role: a settings write needs it (decision 0288, the owner's "1A").
fn spawn_hub_with_settings(settings_dir: &Path) -> (StrategyCorePaper, SocketAddr) {
    spawn_hub_serving(
        true,
        Some(server::settings::SettingsShowSource {
            settings_dir: Some(settings_dir.to_path_buf()),
            // No hot-apply seam: every key these cases write is restart-class anyway (policy is
            // never hot), which is the `applies at the next restart` answer they read back.
            hot: None,
            key_writer: None,
            activity: None,
        }),
        "admin",
    )
}

/// The keys the two above differ by, over the one node spawner (`crates/vike-tradehub/src/test_support.rs`'s
/// `spawn_paper_node`). `writer_role` is the role the client's (CONTROL value's) device is listed at when control is on.
fn spawn_hub_serving(
    control_enabled: bool,
    settings: Option<server::settings::SettingsShowSource>,
    writer_role: &str,
) -> (StrategyCorePaper, SocketAddr) {
    let control_key = if control_enabled { CONTROL_KEY.as_bytes().to_vec() } else { Vec::new() };
    // The client signs with the device its store's CONTROL value names (`common::seed_device`); a node with control
    // off lists that device at `observe` alone, so its write is refused for the scope and its reads still pass.
    let access = if control_enabled {
        common::fixture_access_at(&[(OBSERVE_KEY, "observe"), (CONTROL_KEY, writer_role)])
    } else {
        common::fixture_access(CONTROL_KEY, "")
    };
    let keys = HubKeys::new(OBSERVE_KEY.as_bytes().to_vec(), control_key).with_access(access);
    let (mount, addr, _publisher) = vike_tradehub::test_support::spawn_paper_node(
        vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
        Venue::Polymarket,
        TOKEN,
        keys,
        settings,
        None,
        Vec::new(),
    );
    (mount, addr)
}

/// The NODE's own settings store, seeded with ONE policy row so a write has a real OLD value to
/// report. A separate directory from the CLIENT's key store (`common::device_settings_dir`), the way a
/// real node's `<project>/settings` is on a different box from the operator's.
fn node_settings_with_ceiling(value: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    vike_secrets::plant_settings_rows(
        dir.path(),
        &vike_secrets::StoredSettings {
            settings: vec![vike_secrets::SettingRow {
                section: "policy".into(),
                key: "order_value_max".into(),
                value: value.into(),
            }],
            venue: Vec::new(),
        },
    )
    .expect("seed the node's settings database");
    dir
}

/// What the node's settings DATABASE holds for the ceiling row — the node's truth, read off the
/// store itself rather than off anything the REPL printed.
fn stored_ceiling(dir: &Path) -> Option<String> {
    let source = vike_secrets::read_settings_in(dir).expect("read the node's settings database");
    let rows = &source.rows().expect("rows").settings;
    rows.iter()
        .find(|r| r.section == "policy" && r.key == "order_value_max")
        .map(|r| r.value.clone())
}

/// What one `vike-trader trade` run produced.
struct Run {
    stdout: String,
    stderr: String,
    ok: bool,
    /// The exit code, for a case that names the rung.
    code: Option<i32>,
}

/// Whether the child is expected to be READING when the harness feeds it the session's lines.
///
/// This is the one fact that decides whether a closed stdin is a normal outcome or a real defect,
/// and it is a statement about what the binary under test is supposed to DO — not a tolerance knob
/// and not a retry. Writing to a pipe whose reader has exited fails with `BrokenPipe`; swallowing
/// that everywhere would also swallow "the session died with lines still unwritten", which is
/// precisely the class of defect these tests exist to catch.
#[derive(Clone, Copy)]
enum Liveness {
    /// The child resolves a key, connects, and sits in the REPL's read loop until it is told to
    /// quit — so every line the harness writes MUST land. A `BrokenPipe` here means the session
    /// died early, and [`run_trade`] fails with the child's own transcript attached.
    ReadsEveryLine,
    /// The child is expected to EXIT BEFORE it reads anything: `vike-trader trade`'s `!keys.has_any()`
    /// arm (`crates/vike-trader/src/cmd/trade.rs`'s `run`) prints its message and returns
    /// `ExitCode::FAILURE` above the connects and above the REPL. The harness's `quit` is therefore
    /// racing an exit that is the whole POINT of the test, and which side wins is pure scheduling:
    /// measured on the CI box at 0/36 failures on an idle 32-core box and 24/36 with the same 12-way
    /// soak pinned to two cores. So `BrokenPipe` — and ONLY `BrokenPipe` — is a normal outcome
    /// here; the harness stops writing and the run is judged on the exit status and the transcript,
    /// which is all this case asserts anyway. That is what bounds the tolerance: a child that died
    /// for some OTHER reason still closes the pipe, but it does not print the store path, so the
    /// caller's own assertions fail on the transcript rather than on the write.
    ExitsBeforeReading,
}

/// Run the SHIPPED `vike-trader trade` bin against `addr`, feeding `lines` (then `quit`) on stdin and
/// reading the session's output back. `liveness` says whether the child is expected to still be
/// reading while that happens.
///
/// The two retired hub-key variables are explicitly REMOVED from the child's environment: each
/// refuses the start when set, and the configuration under test is precisely "device key in the
/// store, nothing in the environment".
fn run_trade(
    addr: SocketAddr,
    settings_dir: &std::path::Path,
    lines: &[&str],
    liveness: Liveness,
) -> Run {
    run_trade_with(addr, settings_dir, &["--yes"], lines, liveness)
}

/// [`run_trade`] with the REPL's own flags spelled by the caller. `&[]` is a session WITHOUT
/// `--yes`, which is the only way a test reaches the `confirm? [y/N]` prompt at all — every other
/// case in this file skips it, and each `y`/`n` then has to be one of `lines`.
fn run_trade_with(
    addr: SocketAddr,
    settings_dir: &std::path::Path,
    flags: &[&str],
    lines: &[&str],
    liveness: Liveness,
) -> Run {
    let node = addr.to_string();
    let mut argv = vec!["trade", "--node", node.as_str()];
    argv.extend_from_slice(flags);
    let mut child = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args(&argv)
        .env("VIKE_SETTINGS_DIR", settings_dir)
        .env_remove("VIKE_TRADEHUB_OBSERVE_KEY")
        .env_remove("VIKE_TRADEHUB_CONTROL_KEY")
        // The advisory preview guardrail's one remaining env knob — cleared so a developer box's
        // value cannot flag the test order as over-limit and change the printed lines.
        .env_remove("VIKE_MAX_ORDER_QTY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn vike-trader trade");
    // Taken OUT of the child rather than borrowed, so the failure arm below can reap the child for
    // its transcript, and so the write end is closed here by name — EOF is the REPL's other stop
    // trigger, and leaving it to `wait_with_output` would hide that.
    let mut stdin = child.stdin.take().expect("piped stdin");
    for line in lines.iter().copied().chain(std::iter::once("quit")) {
        match writeln!(stdin, "{line}") {
            Ok(()) => {}
            // The child was SUPPOSED to be gone. Stop writing (every later line meets the same
            // closed pipe) and let the exit status and the transcript carry the verdict.
            Err(e)
                if e.kind() == std::io::ErrorKind::BrokenPipe
                    && matches!(liveness, Liveness::ExitsBeforeReading) =>
            {
                break;
            }
            // The child was supposed to be READING. Reap it and report with its own output, which
            // is the only thing that says why it died.
            Err(e) => {
                drop(stdin);
                let out = child.wait_with_output().expect("wait for vike-trader trade");
                panic!(
                    "the REPL's stdin closed with {line:?} still unwritten ({e}) — the session was \
                     expected to be reading, so it exited early with {}\n--- stdout ---\n{}\n\
                     --- stderr ---\n{}",
                    out.status,
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
    }
    drop(stdin);
    let out = child.wait_with_output().expect("wait for vike-trader trade");
    Run {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        ok: out.status.success(),
        code: out.status.code(),
    }
}

/// A fresh paper node at `addr` holding one resting order, and an id it never held that its door still lets by:
/// another number of the session row the node minted that order's id in. A cancel of it is Acked and the CORE then
/// says it holds no such order (an id of no row the node knows is refused at the door instead:
/// `crates/vike-trader/tests/shipped_cli/trade_hub_e2e/recent_events.rs`'s
/// `a_cancel_of_an_id_the_node_knows_no_row_of_is_refused_at_the_door`).
fn never_held_id_of_a_known_row(addr: SocketAddr, settings: &Path) -> String {
    let placed = ["order", "submit", "polymarket", TOKEN, "buy", "20", "@0.40", "--yes", "--json"];
    let run = run_trade_once(addr, settings, &placed, "");
    assert!(run.ok, "the order rests: {}\n{}", run.stdout, run.stderr);
    let doc: serde_json::Value = serde_json::from_str(run.stdout.trim()).expect("one JSON object");
    let held = doc["order_client_id"].as_str().expect("the Ack names the minted id");
    let parts = vike_model::orders::client_id::OrderIdKeyParts::split(held).expect("a minted id");
    let never = vike_model::orders::client_id::OrderIdKeyParts { value: parts.value + 7, ..parts };
    never.render().expect("the row's form holds it").as_str().to_owned()
}

/// Run the SHIPPED bin ONE-SHOT — `vike-trader trade <verb> …`, no REPL — feeding `stdin` verbatim and
/// closing the pipe afterwards.
///
/// ⚠ Separate from [`run_trade`] rather than a flag on it, because the two differ in the one thing
/// that matters here: [`run_trade`] appends `quit` and passes `--yes` for the session, and both of
/// those would silence exactly the gate these tests exist to exercise. `stdin` is written and the
/// pipe is then dropped, so `""` IS the EOF case — the child sees a closed stdin with nothing on it.
fn run_trade_once(
    addr: SocketAddr,
    settings_dir: &std::path::Path,
    args: &[&str],
    stdin: &str,
) -> Run {
    let mut child = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args(["trade"])
        .args(args)
        .arg("--node")
        .arg(addr.to_string())
        .env("VIKE_SETTINGS_DIR", settings_dir)
        .env_remove("VIKE_TRADEHUB_OBSERVE_KEY")
        .env_remove("VIKE_TRADEHUB_CONTROL_KEY")
        .env_remove("VIKE_MAX_ORDER_QTY")
        // The two REMOVED risk variables refuse startup when set — cleared so an operator box's
        // stale export cannot fail a kill-switch test for an unrelated reason.
        .env_remove("VIKE_MAX_ORDER_NOTIONAL")
        .env_remove("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn vike-trader trade one-shot");
    {
        let mut pipe = child.stdin.take().expect("piped stdin");
        // A one-shot that took `--yes` never reads, so its pipe may already be gone. That is the
        // expected shape for that case and not a failure of anything — the verdict is the exit
        // status, the transcript, and (above all) the mode the NODE ends in.
        let _ = pipe.write_all(stdin.as_bytes());
    }
    let out = child.wait_with_output().expect("wait for vike-trader trade one-shot");
    Run {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        ok: out.status.success(),
        code: out.status.code(),
    }
}

/// The bound for "this mode must ARRIVE" — the same 10s the order assertions use.
const MODE_ARRIVES: u64 = 10;
/// The bound for "this mode must NEVER arrive". A command the CLI decided not to send has already
/// not been written to the socket by the time the child exits, so anything past a publish round
/// trip is only wall clock; 2s is ~100 poll passes of headroom over a localhost fold.
const MODE_STAYS_AWAY: u64 = 2;

#[path = "trade_hub_e2e/one_shot.rs"]
mod one_shot;
#[path = "trade_hub_e2e/recent_events.rs"]
mod recent_events;
#[path = "trade_hub_e2e/repl.rs"]
mod repl;
#[path = "trade_hub_e2e/set_setting.rs"]
mod set_setting;
