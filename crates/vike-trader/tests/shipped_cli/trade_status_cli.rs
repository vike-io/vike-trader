//! End-to-end proof that `vike-trader trade status` actually REACHES the wire verbs — the gap the
//! I10 rehearsal found: `vike_tradehub_client::strategy_status` (split-plane B4) existed, and no
//! CLI called it, so asking a running node "what are you running" meant compiling a throwaway
//! probe (`docs/ops/i10-rehearsal-2026-08-19.md`).
//!
//! ⚠ The command was `vike-trader strategy-status` until ruling 17 of
//! `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md`; it is `trade status`
//! now, and it answers with the trading MODE as well as the registry — so this file drives two
//! wire reads (`Request::StrategyStatus` and `Request::Snapshot`) where it used to drive one.
//!
//! Hermetic and loopback-only, the `tests/shipped_cli/trade_hub_e2e.rs` shape: a REAL paper node
//! (`vike_tradehub_core::test_support::paper_maker` + the real `vike_tradehub::{server, publish}`) on an
//! ephemeral `127.0.0.1:0` port, driven by the SHIPPED bin via `CARGO_BIN_EXE_vike-trader`. No
//! credentials, no venue, no external network; this box's device key is made from an obviously-fake
//! `DUMMY-*` value and written into a throwaway settings directory — deliberately the STORE and not
//! the environment, so every run re-proves the keyring reads this box's `device_key` row.
//!
//! # What each test would have caught
//!
//! - [`trade_status_renders_the_mode_the_node_identity_and_mount_rows`] — the whole feature: the
//!   shipped binary, the observe handshake, BOTH wire reads, and a human output carrying the
//!   trading mode above a table with the daemon identity line plus one row per mount (an I10
//!   multi-mount node, so BOTH rows must appear — a client reading only the identity block would
//!   print one).
//! - [`trade_status_json_nests_the_wire_payload_beside_the_mode`] — the machine surface: `--json`
//!   parses, the registry half carries the wire's own field names under `strategy_status` so a
//!   script written against the node's schema works unchanged, and the mode rides beside it.
//! - [`an_identity_less_node_is_an_honest_error`] — the server-error path: a node publishing no
//!   identity block answers `Response::Error`, and the CLI must exit 1 carrying the server's own
//!   words, never a fabricated empty table — while still printing the MODE, which that same node
//!   answers perfectly well.
//! - [`an_old_node_is_refused_client_side_but_still_answers_the_mode`] — the feature-negotiation
//!   refusal, against a SCRIPTED node whose `Welcome.features` lacks `strategy-verbs` (the real
//!   server always advertises it, so an "old node" must be scripted). Three halves, all essential:
//!   the CLI's message is actionable (names the capability, says to upgrade the node); the scripted
//!   node OBSERVES that no frame follows the handshake on that connection — sending one would hand
//!   an old server an undecodable frame and the operator an opaque decode error instead of a
//!   diagnosis; and the MODE is asked for on a second connection and printed, because
//!   `Request::Snapshot` is a base verb an old node still serves and "is this node halted" is the
//!   half you cannot leave unanswered.
//! - [`a_failed_mode_read_is_a_json_key_and_a_stderr_line`] — the other direction, against a
//!   scripted node that answers the registry and refuses the snapshot: a failed read is a
//!   `trading_state_error` key AND a stderr line, never an omission.
//! - [`a_node_that_has_folded_nothing_is_marked_and_states_no_mode`] — a node's `seq` 0 placeholder says `Active`
//!   whatever its state is, so the verb marks it and states no mode, in both outputs.
//! - [`with_no_observe_key_in_the_store_the_message_names_the_store`] — the honest failure: exit 1
//!   with a message naming the device key, the one place it was looked for, and the store path.
//! - [`an_exported_hub_key_is_refused_at_startup_never_read_and_never_echoed`] — every retired
//!   hub-key VARIABLE (`vike_venues::credential_keys::RETIRED_HUB_KEYS`) is refused by name before the
//!   verb runs (the owner's ruling of 2026-10-31, and since decision 0288 nothing reads those names at all).

use crate::common;
use vike_model::Venue;

use std::net::{SocketAddr, TcpListener};
use std::process::Command;
use std::sync::mpsc;
use std::thread;

use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_model::TradingState;
use vike_tradehub::{publish, server};
use vike_tradehub_client::proto::{NODE_PROTO_VERSION, Request, Response};
use vike_tradehub_client::wire::{
    CoreSnapshotWire, HubIdentityWire, MountViewWire, StrategyStatusWire,
};
use vike_tradehub_core::StrategyCorePaper;

/// The paper mount's symbol. Any string works — nothing resolves it against a venue.
const TOKEN: &str = "CLI_TRADE_STATUS_E2E_TOKEN";
/// Far-future resolution so the A-S horizon is positive (mirrors the trade e2e's mount).
const RESOLUTION_TIMESTAMP: i64 = 3_000_000_000;

/// Obviously fake: a fixture VALUE naming a device (`common::device_for`) the node lists at the
/// `reader` role — and the `DUMMY-` prefix makes it unmistakable in a diff or a process listing
/// that no real credential is involved.
const OBSERVE_KEY: &str = "DUMMY-observe-key-for-the-trade-status-e2e";

/// The identity block the node under test publishes — what the daemon builds from its profile.
fn identity() -> HubIdentityWire {
    HubIdentityWire {
        name: "e2e-hub".to_string(),
        strategy: "spread_maker".into(),
        params: "spread=0.01".to_string(),
        live: false,
        build: "vike-tradehub test-build".into(),
        advertise_addr: String::new(),
        priced_venues: None,
    }
}

/// Two mount rows — an I10 `[[mounts]]` daemon, so the table must carry BOTH.
fn mounts() -> Vec<MountViewWire> {
    vec![
        // The addressing key + typed params a node advertising `strategy-params` fills in; these
        // fixtures keep them EMPTY, which is what a node predating that capability sends — so the
        // table and `--json` assertions below are unchanged by the fields existing.
        MountViewWire {
            order_client_id_code: None,
            strategy: "spread_maker".into(),
            params: "venue=polymarket symbol=TOK-A spread=0.01".to_string(),
            live: false,
            venue: None,
            symbol: None,
            interval: None,
            mount_id: None,
            typed_params: None,
            asset_class: None,
            latched: false,
            stopped: false,
            stop_cause: None,
            route_key: None,
            tier: None,
            not_running: false,
            refused: false,
            building: false,
            sandbox: None,
            error: None,
        },
        MountViewWire {
            order_client_id_code: None,
            strategy: "np".into(),
            params: "venue=polymarket symbol=TOK-B edge=0.02".to_string(),
            live: false,
            venue: None,
            symbol: None,
            interval: None,
            mount_id: None,
            typed_params: None,
            asset_class: None,
            latched: false,
            stopped: false,
            stop_cause: None,
            route_key: None,
            tier: None,
            not_running: false,
            refused: false,
            building: false,
            sandbox: None,
            error: None,
        },
    ]
}

/// Build a PAPER node and serve it on an ephemeral loopback port, observe scope only (no control
/// key, no command sink — this suite drives a READ verb). The returned mount keeps the core alive.
fn spawn_hub(
    identity: Option<HubIdentityWire>,
    mounts: Vec<MountViewWire>,
) -> (StrategyCorePaper, SocketAddr) {
    let mount = vike_tradehub_core::test_support::paper_maker::paper_maker_core(
        vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
        Venue::Polymarket,
        TOKEN,
        Some(RESOLUTION_TIMESTAMP),
    );
    // An idle core publishes only its placeholder (`seq` 0), which this verb marks instead of reading, and these
    // tests are about a node with a built frame. Stamped on the cell: this crate cannot name a command to fold.
    let cell = mount.handle.snapshot_cell();
    let mut built = (*cell.load_full()).clone();
    built.sequence = 1;
    cell.store(std::sync::Arc::new(built));
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let publisher =
        publish::spawn_with_mounts(mount.handle.snapshot_cell(), identity, mounts, Vec::new());
    let keys = HubKeys::new(OBSERVE_KEY.as_bytes().to_vec(), Vec::new())
        .with_access(common::fixture_access(OBSERVE_KEY, ""));
    thread::spawn(move || {
        let _ = server::serve(
            listener,
            publisher,
            keys,
            None,
            server::control::ControlLimitsConfig::default(),
            None,
            // No `AccountAdminSource`: the account capability is an ABSENCE on every box that has
            // not DECLARED a barrier, which is every fixture here and every shipped box today.
            None,
            // No REQ-2 datahub advertisement — this suite exercises the `trade status` read path only.
            None,
        );
    });
    (mount, addr)
}

/// A throwaway `<project>/settings` directory whose settings database exists and holds the device key of
/// `device` (`common::seed_device`), or none — this box's `device_key` row is the one key `trade status` signs
/// with, and the resolution path under test.
fn settings_dir_with_device(device: Option<&str>) -> SettingsFixture {
    let root = tempfile::tempdir().expect("tempdir");
    let settings = root.path().join("settings");
    std::fs::create_dir_all(&settings).expect("create the settings directory");
    match device {
        Some(value) => common::seed_device(&settings, value),
        None => common::seed_store(&settings, &[]),
    }
    SettingsFixture { root, settings }
}

/// A throwaway PROJECT and its `settings/` child — the two halves kept together so the `TempDir`
/// outlives the path handed to the child process.
///
/// ⚠ **The settings directory is a CHILD, never the bare `TempDir`, and that is not tidiness.**
/// `$VIKE_SETTINGS_DIR` is returned VERBATIM by the resolver, and `crates/vike-trader/src/boot.rs`'s
/// `resolve_policy` then takes its PARENT as `<project>` — so a bare temp directory makes the
/// child's `<project>` the SHARED SYSTEM TEMP ROOT, and every project-relative path the CLI touches
/// lands in a directory every user and process on the box shares. For this suite the live one is
/// `<project>/user_data/indicators`: `install_user_indicators` reads it BEFORE any verb runs and
/// prints one `vike-trader: indicator not loaded — …` line per diagnostic to stderr, which is exactly
/// what [`trade_status_renders_the_mode_the_node_identity_and_mount_rows`]'s "nothing lands on
/// stderr" assertion measures. `/tmp/user_data` does not exist today; `vike-trader init` with no
/// `--dir` scaffolds `<project>/user_data`, so the CLI's own verb can create it, and once one bad
/// `.rhai` is in it that assertion is red for whichever user did not put it there — `/tmp` is
/// sticky, so they cannot remove it either. `<project>/bin` and `<project>/tmp` are the same
/// hazard wearing different names, which is why the repair is the PROJECT and not a pin on one
/// variable.
///
/// `crates/vike-trader/tests/shipped_cli/backtest_cli/local.rs`'s `project_with_settings` is the same repair.
struct SettingsFixture {
    /// The project — BOUND, so its `Drop` removes the tree. Also the directory whose
    /// `user_data/` the child resolves.
    root: tempfile::TempDir,
    settings: std::path::PathBuf,
}

impl SettingsFixture {
    /// `<project>/settings` — what `$VIKE_SETTINGS_DIR` must name.
    fn path(&self) -> &std::path::Path {
        &self.settings
    }

    /// `<project>` — the directory the child derives `user_data/`, `bin/` and `tmp/` from.
    fn project(&self) -> &std::path::Path {
        self.root.path()
    }
}

/// What one `vike-trader trade status` run produced.
struct Run {
    stdout: String,
    stderr: String,
    ok: bool,
    /// The exit RUNG (`crates/vike-trader/src/exit.rs`). Kept beside `ok` rather than derived from it
    /// because the distinction this verb has to get right is not success-vs-failure but WHICH
    /// failure: a node that answered and refused is a `1`, and only an unreachable socket is a `3`.
    code: Option<i32>,
}

/// Run the SHIPPED bin against `addr`. The retired hub-key variables are explicitly REMOVED from the
/// child's environment: the configuration under test is "device key in the store, nothing exported",
/// and a developer box still exporting one would be refused at startup instead.
fn run_cli(addr: &str, settings_dir: &std::path::Path, extra: &[&str]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_vike-trader"))
        .args(["trade", "status", "--node", addr])
        .args(extra)
        .env("VIKE_SETTINGS_DIR", settings_dir)
        // ⚠ The user-content directory is left to be DERIVED from the settings directory — this
        // clears an operator box's export so it is, because that derivation (`<project>/user_data`)
        // is half of what [`SettingsFixture`] exists to keep inside the fixture, and
        // [`a_broken_user_indicator_is_reported_from_this_tests_own_project`] asserts on it.
        .env_remove("VIKE_USER_DATA_DIR")
        .env_remove("VIKE_TRADEHUB_OBSERVE_KEY")
        .env_remove("VIKE_TRADEHUB_CONTROL_KEY")
        // The two REMOVED risk variables refuse startup when set — cleared so an operator box's
        // stale export cannot fail an unrelated read verb's test.
        .env_remove("VIKE_MAX_ORDER_NOTIONAL")
        .env_remove("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL")
        .output()
        .expect("run vike-trader trade status");
    Run {
        stdout: String::from_utf8_lossy(&out.stdout).to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        ok: out.status.success(),
        code: out.status.code(),
    }
}

/// The whole feature, through the shipped binary: the trading MODE + identity line + BOTH mount
/// rows, in one output.
///
/// ⚠ The mode assertion is the half ruling 17 added, and it is what proves the SECOND wire read
/// happened. Without it this test passes on a build that only ever sent `Request::StrategyStatus` —
/// which is exactly what the command did before the ruling, and exactly what a regression would
/// look like: a `status` that quietly stops answering "is this node halted".
#[test]
fn trade_status_renders_the_mode_the_node_identity_and_mount_rows() {
    let (_mount, addr) = spawn_hub(Some(identity()), mounts());
    let settings = settings_dir_with_device(Some(OBSERVE_KEY));

    let run = run_cli(&addr.to_string(), settings.path(), &[]);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(run.ok, "expected success:\n{transcript}");

    // The MODE, read off a point-in-time snapshot of a built frame: a fresh paper core is active,
    // printed as the operator's word, never the Debug spelling.
    assert!(run.stdout.contains("trading state: active"), "{transcript}");
    // The daemon identity line: name, what runs, build. This frame is an idle core's placeholder with its `seq` stamped
    // (`spawn_hub`): it holds no engine block, so it reads as running none, whatever the identity's `live` says.
    assert!(
        run.stdout.contains("node e2e-hub — nothing running — build vike-tradehub test-build"),
        "{transcript}"
    );
    assert!(run.stdout.contains("params: spread=0.01"), "{transcript}");
    // One row per mount — both of them, with their own params.
    assert!(run.stdout.contains("spread_maker"), "{transcript}");
    assert!(run.stdout.contains("venue=polymarket symbol=TOK-A spread=0.01"), "{transcript}");
    assert!(run.stdout.contains("venue=polymarket symbol=TOK-B edge=0.02"), "{transcript}");
    // Read-only surface: nothing lands on stderr on the happy path.
    //
    // ⚠ This assertion is the one in this file whose verdict can be decided from OUTSIDE the
    // fixture, which is why [`SettingsFixture`] nests and why
    // [`a_broken_user_indicator_is_reported_from_this_tests_own_project`] exists: a green here is
    // not evidence that `<project>` resolved inside this test's TempDir, because it is also what a
    // box whose shared `/tmp/user_data/indicators` happens to be empty prints.
    assert!(run.stderr.trim().is_empty(), "{transcript}");
}

/// **The POSITIVE proof that `<project>` is this test's own TempDir**, and the reason the fixture
/// above nests a `settings/` child instead of handing the child a bare temp directory.
///
/// `install_user_indicators` reads `<project>/user_data/indicators` before ANY verb runs and prints
/// one `vike-trader: indicator not loaded — …` line per diagnostic, naming the file's full path. So
/// planting one deliberately-broken `.rhai` under THIS test's project and finding its path on
/// stderr proves the directory the CLI read is the one this test created — a claim no green run of
/// the happy path can make, since that passes equally on a box where the shared system temp root
/// simply has no `user_data/` yet.
///
/// Read the failure the other way round too: if the fixture regressed to a bare temp directory,
/// this plant would land somewhere the child never looks and the assertion below would find no
/// diagnostic at all.
#[test]
fn a_broken_user_indicator_is_reported_from_this_tests_own_project() {
    use vike_paths::state_path::{INDICATORS_SUBDIR, LOCAL_USER_ID, user_home};

    let (_mount, addr) = spawn_hub(Some(identity()), mounts());
    let settings = settings_dir_with_device(Some(OBSERVE_KEY));

    let indicators =
        user_home(settings.project(), LOCAL_USER_ID).expect("a plain id").join(INDICATORS_SUBDIR);
    std::fs::create_dir_all(&indicators).expect("create the indicators directory");
    // Not Rhai by any reading — the point is a diagnostic, not a particular compiler message.
    let planted = indicators.join("deliberately_broken.rhai");
    std::fs::write(&planted, "fn (((\n").expect("plant a broken indicator");

    let run = run_cli(&addr.to_string(), settings.path(), &[]);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    // A bad indicator never fails the command — that contract is `install_user_indicators`'s, and
    // it is restated here because this test would otherwise look like it is asserting a failure.
    assert!(run.ok, "a broken indicator must not fail the verb:\n{transcript}");
    assert!(
        run.stderr.contains("indicator not loaded"),
        "the diagnostic must reach stderr:\n{transcript}"
    );
    assert!(
        run.stderr.contains(&planted.display().to_string()),
        "the diagnostic must name the file THIS test planted — that is what proves `<project>` \
         resolved inside this test's own TempDir rather than at the shared system temp root:\n\
         {transcript}"
    );
}

/// `--json` nests the WIRE payload beside the mode: it parses, the registry half carries the
/// wire's own field names under `strategy_status`, and `trading_state` rides at the top level.
#[test]
fn trade_status_json_nests_the_wire_payload_beside_the_mode() {
    let (_mount, addr) = spawn_hub(Some(identity()), mounts());
    let settings = settings_dir_with_device(Some(OBSERVE_KEY));

    let run = run_cli(&addr.to_string(), settings.path(), &["--json"]);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(run.ok, "expected success:\n{transcript}");

    let v: serde_json::Value = serde_json::from_str(&run.stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}):\n{transcript}"));
    assert_eq!(v["trading_state"], "Active", "{transcript}");
    let s = &v["strategy_status"];
    assert_eq!(s["identity"]["name"], "e2e-hub", "{transcript}");
    assert_eq!(s["identity"]["live"], false, "{transcript}");
    assert_eq!(s["effective_params"], "spread=0.01", "{transcript}");
    let rows = s["mounts"].as_array().expect("mounts is an array");
    assert_eq!(rows.len(), 2, "{transcript}");
    assert_eq!(rows[1]["strategy"], "np", "{transcript}");
}

/// A node publishing no identity block answers `Response::Error`; the CLI exits 1 carrying the
/// server's own words — never a fabricated empty table.
///
/// ⚠ The RUNG is the load-bearing half, and it is asserted rather than implied. This node
/// CONNECTED and passed the observe handshake; the refusal came back over the wire as
/// `io::ErrorKind::InvalidData`, and a catch-all that read that as a connect failure would answer
/// `3` — telling a retry wrapper to back off and try again forever against a permanent
/// configuration fact. `crates/vike-trader/src/cmd/trade/status.rs`'s `failure_exit` carries the
/// rule this pins ("the node ANSWERED").
#[test]
fn an_identity_less_node_is_an_honest_error() {
    let (_mount, addr) = spawn_hub(None, Vec::new());
    let settings = settings_dir_with_device(Some(OBSERVE_KEY));

    let run = run_cli(&addr.to_string(), settings.path(), &[]);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(!run.ok, "must fail:\n{transcript}");
    assert!(run.stderr.contains("publishes no identity block"), "{transcript}");
    assert_eq!(run.code, Some(1), "a node that ANSWERED is never the connect rung:\n{transcript}");
    // …and the MODE still comes back. This node answers `Request::Snapshot` perfectly well; the
    // half it cannot answer is the registry, and only that half may go missing.
    assert!(
        run.stdout.contains("trading state: active"),
        "a registry failure may not take the kill-switch reading with it\n{transcript}"
    );
}

/// What one CONNECTION to a scripted node carried, post-handshake: the request kinds it received,
/// in order. An EMPTY vec is the "nothing was sent" observation the old-node contract turns on.
type ConnectionLog = Vec<String>;

/// A SCRIPTED node, serving `connections` short-lived connections in order and recording what each
/// one carried.
///
/// The real server cannot be configured to LACK a capability it serves (it always advertises what
/// it has), and it cannot be made to refuse a `Request::Snapshot` it can answer — so both of the
/// degrade paths below need a double. `features` is what its `Welcome` advertises; `answer` decides
/// what each post-auth request gets back, and `None` means "read the next frame instead of
/// replying", which is how a connection that receives nothing terminates.
///
/// ⚠ `vike-trader trade status` opens ONE connection per wire read, in a fixed order — the registry
/// first, then the mode — so a test reads the connection log positionally and does not have to
/// correlate anything.
///
/// The channel carries one [`ConnectionLog`] per connection, or `Err` with the step that desynced.
fn spawn_scripted_hub(
    features: Vec<String>,
    connections: usize,
    answer: impl Fn(&Request) -> Option<Response> + Send + 'static,
) -> (SocketAddr, mpsc::Receiver<Result<Vec<ConnectionLog>, String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let (tx, rx) = mpsc::channel();
    // Every node a device key can sign to advertises `person-auth` (decision 0288).
    let mut features = features;
    features.push(vike_hub_protocol::access::FEATURE_PERSON_AUTH.to_string());
    thread::spawn(move || {
        let verdict = (|| -> Result<Vec<ConnectionLog>, String> {
            let mut logs = Vec::new();
            for _ in 0..connections {
                let (mut stream, _) = listener.accept().map_err(|e| format!("accept: {e}"))?;
                match read_frame::<_, HandshakeFrame>(&mut stream) {
                    Ok(HandshakeFrame::Hello { .. }) => {}
                    other => return Err(format!("expected Hello, got {other:?}")),
                }
                write_frame(
                    &mut stream,
                    &HandshakeReply::Welcome {
                        proto_version: NODE_PROTO_VERSION,
                        features: features.clone(),
                        nonce: Some([7u8; 32]),
                        catalog: None,
                    },
                )
                .map_err(|e| format!("write Welcome: {e}"))?;
                match read_frame::<_, HandshakeFrame>(&mut stream) {
                    Ok(HandshakeFrame::Auth { .. } | HandshakeFrame::PersonAuth { .. }) => {}
                    other => return Err(format!("expected Auth, got {other:?}")),
                }
                // A scripted double: accept the mac unseen — the client under test signs honestly,
                // and what this node exists to observe is what comes AFTER the auth.
                write_frame(
                    &mut stream,
                    &HandshakeReply::AuthOk { scope: Scope::Read, admitted: None },
                )
                .map_err(|e| format!("write AuthOk: {e}"))?;
                // Then read until the client closes, logging every frame. A connection the client
                // refused CLIENT-side logs nothing at all, which is the contract the old-node test
                // asserts.
                let mut log = ConnectionLog::new();
                while let Ok(req) = read_frame::<_, Request>(&mut stream) {
                    log.push(format!("{req:?}"));
                    if let Some(response) = answer(&req) {
                        write_frame(&mut stream, &response)
                            .map_err(|e| format!("write response: {e}"))?;
                    }
                }
                logs.push(log);
            }
            Ok(logs)
        })();
        let _ = tx.send(verdict);
    });
    (addr, rx)
}

/// Collect the scripted node's verdict, or fail with the step that desynced.
fn scripted_verdict(
    rx: &mpsc::Receiver<Result<Vec<ConnectionLog>, String>>,
    transcript: &str,
) -> Vec<ConnectionLog> {
    rx.recv_timeout(std::time::Duration::from_secs(10))
        .unwrap_or_else(|e| panic!("the scripted node never reported ({e}):\n{transcript}"))
        .unwrap_or_else(|e| panic!("the scripted node desynced: {e}\n{transcript}"))
}

/// The registry payload a scripted node answers `Request::StrategyStatus` with — the same identity
/// and mount rows the REAL node in this file publishes, so a test can vary the SNAPSHOT half
/// without also varying this one.
fn scripted_registry() -> StrategyStatusWire {
    StrategyStatusWire {
        identity: identity(),
        effective_params: "spread=0.01".to_string(),
        mounts: mounts(),
    }
}

/// A snapshot carrying one fact — the trading MODE — for a scripted node to answer with.
fn scripted_snapshot(state: TradingState) -> CoreSnapshotWire {
    let mut snap = CoreSnapshotWire::empty();
    snap.sequence = 1;
    snap.trading_state = state;
    snap
}

/// **The old-node degrade, and it is THREE properties in one run.**
///
/// A node advertising no `strategy-verbs` (what EVERY node looked like before B4 shipped):
///
/// 1. the registry verb is refused CLIENT-side with an actionable message, and the scripted node
///    observes that NOTHING was sent on that connection — an old server's serde cannot decode the
///    frame, so sending one would hand the operator an opaque decode error instead of a diagnosis;
/// 2. **the trading MODE is asked for ANYWAY, on a second connection, and printed.**
///    `Request::Snapshot` is a base verb of the protocol, so a node too old for the registry can
///    still answer the half that says whether it is halted. Until 2026-09-10 this command returned
///    before that read: `trade status` against an old node printed NO MODE AT ALL, which is the
///    silence the whole ruling exists to remove;
/// 3. the exit stays the registry's — a partial answer must not read as a whole one.
#[test]
fn an_old_node_is_refused_client_side_but_still_answers_the_mode() {
    // Pre-B4 features, and a node that answers `Request::Snapshot` as every node always has.
    let (addr, rx) = spawn_scripted_hub(vec!["subscribe".to_string()], 2, |req| match req {
        Request::Snapshot => {
            Some(Response::SnapshotFrame(Box::new(scripted_snapshot(TradingState::Halted))))
        }
        _ => None,
    });
    let settings = settings_dir_with_device(Some(OBSERVE_KEY));

    let run = run_cli(&addr.to_string(), settings.path(), &[]);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(!run.ok, "must fail: the registry half genuinely failed:\n{transcript}");
    assert_eq!(run.code, Some(1), "a node that ANSWERED is never the connect rung:\n{transcript}");
    // The client's own diagnosis names the missing capability…
    assert!(run.stderr.contains("strategy-verbs"), "{transcript}");
    assert!(run.stderr.contains("older vike-tradehub"), "{transcript}");
    // …and the CLI adds the action that fixes it.
    assert!(run.stderr.contains("upgrade the node at"), "{transcript}");

    // (2) THE DEGRADE: the mode is on stdout, from the node, under a verb that could not answer
    // the rest of what it promises.
    assert!(
        run.stdout.contains("trading state: halted"),
        "an old node can still answer whether it is HALTED, and this verb must ask\n{transcript}"
    );
    assert!(
        run.stdout.contains("mounted strategies: UNAVAILABLE"),
        "…and must say plainly which half it could not answer\n{transcript}"
    );

    // (1) The scripted node's own observation, per connection.
    let logs = scripted_verdict(&rx, &transcript);
    assert_eq!(logs.len(), 2, "one connection per wire read:\n{logs:?}\n{transcript}");
    assert!(
        logs[0].is_empty(),
        "a frame arrived at the old node after the handshake — the registry refusal must be \
         client-side, with nothing sent: {:?}\n{transcript}",
        logs[0]
    );
    assert_eq!(logs[1], vec!["Snapshot".to_string()], "…and the second asks for the MODE");
}

/// **A mode read that FAILS may not vanish** — the `--json` half of the same rule.
///
/// The scripted node advertises `strategy-verbs` and answers the registry, then refuses the
/// snapshot with a node-side error. The document must carry `trading_state_error` (never simply
/// omit the mode, which `jq .trading_state` cannot tell from `null`) and the reason must ALSO reach
/// stderr, which is the stream a script's operator actually reads when the JSON looks odd.
#[test]
fn a_failed_mode_read_is_a_json_key_and_a_stderr_line() {
    let (addr, rx) =
        spawn_scripted_hub(vec!["subscribe".to_string(), "strategy-verbs".to_string()], 2, |req| {
            match req {
                Request::StrategyStatus => {
                    Some(Response::StrategyStatus(Box::new(scripted_registry())))
                }
                Request::Snapshot => {
                    Some(Response::Error("snapshot unavailable: no core attached".to_string()))
                }
                _ => None,
            }
        });
    let settings = settings_dir_with_device(Some(OBSERVE_KEY));

    let run = run_cli(&addr.to_string(), settings.path(), &["--json"]);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    // The REGISTRY answered, so the command succeeded — the mode is the best-effort half.
    assert!(run.ok, "the registry answered, so this run succeeds:\n{transcript}");

    let v: serde_json::Value = serde_json::from_str(&run.stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}):\n{transcript}"));
    assert!(v.get("trading_state").is_none(), "no mode may be invented:\n{transcript}");
    assert!(
        v["trading_state_error"].as_str().unwrap_or_default().contains("no core attached"),
        "the failed read must be a KEY carrying the node's own reason:\n{transcript}"
    );
    assert_eq!(v["strategy_status"]["identity"]["name"], "e2e-hub", "{transcript}");
    // …and on stderr, because a `--json` stdout is a document rather than a transcript.
    assert!(
        run.stderr.contains("did not answer a snapshot"),
        "a failed read must not be silent on stderr either:\n{transcript}"
    );

    let logs = scripted_verdict(&rx, &transcript);
    assert_eq!(logs.len(), 2, "{logs:?}\n{transcript}");
    assert_eq!(logs[0], vec!["StrategyStatus".to_string()], "{logs:?}");
    assert_eq!(logs[1], vec!["Snapshot".to_string()], "{logs:?}");
}

/// **A node that has folded nothing is marked, in both outputs.** Its `seq` 0 frame says `Active` whatever the node's
/// state is, so the verb states no mode: stdout carries the `[pre-fold]` line and `UNKNOWN`, `--json` carries
/// `pre_fold: true` with no `trading_state` and the line on stderr. The registry answered, so the exit stays 0.
#[test]
fn a_node_that_has_folded_nothing_is_marked_and_states_no_mode() {
    let settings = settings_dir_with_device(Some(OBSERVE_KEY));
    let run_against_a_placeholder = |extra: &[&str]| {
        let (addr, _rx) = spawn_scripted_hub(
            vec!["subscribe".to_string(), "strategy-verbs".to_string()],
            2,
            |req| match req {
                Request::StrategyStatus => {
                    Some(Response::StrategyStatus(Box::new(scripted_registry())))
                }
                Request::Snapshot => {
                    let mut placeholder = CoreSnapshotWire::empty();
                    placeholder.identity = Some(identity());
                    Some(Response::SnapshotFrame(Box::new(placeholder)))
                }
                _ => None,
            },
        );
        let run = run_cli(&addr.to_string(), settings.path(), extra);
        let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
        assert!(run.ok, "the registry answered, so this run succeeds:\n{transcript}");
        (run, transcript)
    };

    let (human, transcript) = run_against_a_placeholder(&[]);
    assert!(human.stdout.contains("[pre-fold]"), "{transcript}");
    assert!(human.stdout.contains("trading state: UNKNOWN"), "{transcript}");
    assert!(!human.stdout.contains("trading state: active"), "{transcript}");

    let (json, transcript) = run_against_a_placeholder(&["--json"]);
    let v: serde_json::Value = serde_json::from_str(&json.stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}):\n{transcript}"));
    assert_eq!(v["pre_fold"], true, "{transcript}");
    assert!(v.get("trading_state").is_none(), "{transcript}");
    assert_eq!(v["strategy_status"]["identity"]["name"], "e2e-hub", "{transcript}");
    assert!(json.stderr.contains("[pre-fold]"), "a `--json` stdout is a document:\n{transcript}");
}

/// No device key in the store: exit 1 with a message naming the key and the store path — the
/// operator is pointed at how this box gets one, not told "nothing to do" — and NOT at the
/// environment, which is no source.
///
/// ⚠ The path it names is the settings database, and that assertion is the point rather than a
/// detail: `vike-trader backend connect`, this binary's own writer, writes the database. A refusal that
/// names a remedy the writer disagrees with is the defect class this whole split exists to close.
#[test]
fn with_no_observe_key_in_the_store_the_message_names_the_store() {
    // A store that EXISTS but holds no device key — the "present — but…" arm of the message.
    let settings = settings_dir_with_device(None);

    let run = run_cli("127.0.0.1:1", settings.path(), &[]);
    let transcript = format!("--- stdout ---\n{}\n--- stderr ---\n{}", run.stdout, run.stderr);
    assert!(!run.ok, "must fail:\n{transcript}");
    assert!(run.stderr.contains("no device key on this box"), "{transcript}");
    assert!(
        !run.stderr.contains("process environment"),
        "the environment is not a source and must not be offered as one: {transcript}"
    );
    assert!(
        run.stderr.contains(vike_secrets::SETTINGS_DB_FILE),
        "must name the store a key would go IN — the settings database: {transcript}"
    );
    // No connection is attempted without a key, so nothing about the (dead) address is reported.
    assert!(!run.stderr.contains("127.0.0.1:1"), "{transcript}");
}

/// **A retired hub key in the ENVIRONMENT is refused at startup — never read, never echoed — for every
/// name of the one list, even beside a perfectly good device key in the store.**
///
/// The owner's ruling of 2026-10-31 removed the environment as a source, and decision 0288 retired the
/// names outright (a device signs with its own key). The child's store holds a valid device key, so the
/// verb could run; this build refuses the start before it does, and the refusal must (a) name the
/// variable, (b) say it is no longer read, (c) say to unset it, (d) carry no part of the value, and
/// (e) come BEFORE any dial — nothing about the (dead) address is reported. (c) is the refusal's own
/// frame, never its `why`, which `vike_config` words.
#[test]
fn an_exported_hub_key_is_refused_at_startup_never_read_and_never_echoed() {
    const DECOY: &str = "DECOY-must-never-be-printed";
    let settings = settings_dir_with_device(Some(OBSERVE_KEY));
    let names = vike_venues::credential_keys::RETIRED_HUB_KEYS;
    for exported in names {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_vike-trader"));
        cmd.args(["trade", "status", "--node", "127.0.0.1:1"])
            .env("VIKE_SETTINGS_DIR", settings.path())
            .env_remove("VIKE_USER_DATA_DIR")
            .env_remove("VIKE_MAX_ORDER_NOTIONAL")
            .env_remove("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL");
        for name in names {
            cmd.env_remove(name);
        }
        let out = cmd.env(exported, DECOY).output().expect("run vike-trader trade status");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let transcript = format!("--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}");
        assert!(!out.status.success(), "{exported} exported must refuse the start:\n{transcript}");
        assert!(stderr.contains(exported), "the refusal names the variable:\n{transcript}");
        assert!(stderr.contains("NO LONGER READ"), "…says it is not read:\n{transcript}");
        assert!(
            stderr.contains(&format!("then unset {exported}")),
            "…and says to unset it:\n{transcript}"
        );
        assert!(
            !transcript.contains(DECOY),
            "the variable's VALUE reached the transcript:\n{transcript}"
        );
        assert!(
            !stderr.contains("127.0.0.1:1") && !stdout.contains("connected"),
            "the refusal comes before any dial:\n{transcript}"
        );
    }
}
