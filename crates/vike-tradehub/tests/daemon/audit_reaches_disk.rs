//! An accepted control command must leave a record ON DISK — at the file level the live box
//! actually runs, which is a `preferences.log_file_level` row of `warn`.
//!
//! Every other audit test in this crate asserts the line's CONTENT through an in-memory subscriber
//! (`control_roundtrip.rs`'s `mod audit_capture`, `settings_write_audit.rs`'s twin). None of them
//! asserts it reached a FILE, and that is the exact gap that let the defect ship: `audit::record`
//! emits at `info`, the live box runs its `preferences.log_file_level` row at `warn` to bound the
//! write rate, and that row is `LogConfig::file_level`. Measured on the live
//! the CI box box: a 23 MB daemon log held 53,160 ERROR lines, 1,928 WARN lines and ZERO INFO. A capture
//! subscriber cannot see any of that, because it never consults an `EnvFilter` at all.
//!
//! So this drives the REAL binary — `crates/vike-tradehub/tests/daemon/help_and_log_dir.rs`'s spawn
//! shape, `crates/vike-tradehub/tests/control_roundtrip.rs`'s handshake — with the
//! `preferences.log_file_level` row at `warn` in its settings database, and reads the rolling JSON
//! file back off disk.
//! The fix it holds is `vike_tradehub::audit::FILE_PIN`, armed by `tradehub_cli::run`: remove
//! either half and this test fails.
//!
//! ⚠ **A GROUPED member, and the first draft was standalone for a reason that does not hold.** It
//! read "a process-global filter question in a binary full of process-global filter mutations" —
//! but the filter under test belongs to a CHILD PROCESS, composed by that process's own
//! `vike_log::init` from the settings and environment this file hands it. No in-process subscriber any sibling
//! installs can reach it. By `crates/vike-backtest/CLAUDE.md`'s eligibility rule this file is plain
//! — no crate-level `#![cfg]`, no `#[ignore]`, no proptest sidecar, no process-global mutation (it
//! sets the child's environment through `Command`, never this process's) — so it groups like any
//! other member, and the exclusion list in `crates/vike-tradehub/tests/daemon.rs` stays a list of
//! real verdicts rather than gaining a decorative one.
//!
//! ⚠ The negative half is what makes it a proof rather than a coincidence. Asserting only that the
//! audit line is present would also pass on a daemon whose file level was `info` for some unrelated
//! reason — the very state the fix is NOT. So the test also asserts that the audit target is the
//! ONLY target with an `INFO` record in the file: everything else really is filtered at `warn`, and
//! the pin raised exactly one target and no more.

use std::io::{BufRead, BufReader};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use vike_hub_protocol::access::{DeviceKey, Signer};
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply, auth_answer};
use vike_log::reaper::Reaper;
use vike_secrets::profile_store::{ProfileKind, ProfileOperatorWrite, set_active, store_profile};
use vike_tradehub::config::ProfileDaemon;
use vike_tradehub::profile_rows::daemon_profile_to_rows;
use vike_tradehub_client::auth;
use vike_tradehub_client::proto::{NODE_PROTO_VERSION, Request, Response};
use vike_tradehub_client::wire::CommandWire;

/// How long to wait for the daemon to bind, and for a written line to appear in the rolling file.
/// Generous: every assertion here is about WHETHER something happens, never how fast.
const PATIENCE: Duration = Duration::from_secs(30);

/// The one device this test's peer signs with (decision 0288: the daemon reads no shared key, a person
/// reaches it by a device key the access list holds), minted once per test process and listed with the
/// `control` role by [`seed_profile_and_device`].
fn device() -> &'static DeviceKey {
    static DEVICE: std::sync::OnceLock<DeviceKey> = std::sync::OnceLock::new();
    DEVICE.get_or_init(|| DeviceKey::generate().expect("a device key").0)
}

/// The rationale the one command carries: a distinctive string, so finding it in the file beside the verb proves the
/// WHOLE record survived the filter rather than some other `info` line that happens to mention the daemon.
const REASON: &str = "flattening ahead of the audit-trail proof";

/// A started daemon and the tree it runs in.
struct Daemon {
    /// ⚠ Declared BEFORE the `TempDir`: fields drop in declaration order, and on Windows a running
    /// process's working directory cannot be removed at all.
    _child: Reaper,
    /// Held so its `Drop` removes the tree — after the reaper above has reaped the child.
    _root: tempfile::TempDir,
    addr: SocketAddr,
    log_dir: PathBuf,
    stderr: Arc<Mutex<String>>,
}

impl Daemon {
    /// Everything the daemon reads is a temp directory or an explicit environment value, so this
    /// run cannot reach the developer's real settings, credential store or logs.
    ///
    /// The two gates and the file level are rows of the temp settings database
    /// (`config.tradehub_addr`, `flags.tradehub_control`, `preferences.log_file_level`). What is
    /// NOT negotiable is the file level of `warn` — that is the live box's own value and the entire
    /// subject of this test.
    fn start() -> Self {
        Self::start_with_control(true)
    }

    /// [`Daemon::start`] with the control gate as a PARAMETER.
    ///
    /// `false` exists for one caller — the test that proves the gate refuses a `Control` handshake
    /// ([`a_daemon_without_control_refuses_the_control_handshake`]).
    ///
    /// The node server binds `127.0.0.1:0`, so the KERNEL picks the port and only the daemon knows
    /// it: this returns once the daemon's `tradehub server listening` line has named it (`bound=`).
    /// A port claimed here and dropped for the child to bind could be taken by a sibling test's
    /// listener in between, and the handshake would then reach that listener (measured twice as
    /// `AuthDenied { reason: "control disabled on this node" }` from a sibling's daemon, and once as
    /// a reset, CI run 39101808818).
    fn start_with_control(control: bool) -> Self {
        let root = tempfile::Builder::new()
            .prefix("vike_tradehub_audit_disk_")
            .tempdir()
            .expect("create the temp project root");
        let dir = root.path().to_path_buf();
        let settings = dir.join("settings");
        // The directory exists because the CREDENTIAL STORE is written into it on the next line,
        // and `settings/state` is the daemon's state root: the log home this test reads hangs off
        // it (`tradehub_cli`'s `state_dir` is the settings directory's `state/`, decision 0111).
        std::fs::create_dir_all(settings.join("state")).expect("create the temp state dir");
        // The strategy FILE the profile names, in `<project>/users/local/strategies/`, where the daemon reads it.
        crate::strategy_files::write_into(
            &vike_paths::state_path::user_home(&dir, vike_paths::state_path::LOCAL_USER_ID)
                .expect("a plain id")
                .join(vike_paths::state_path::PROJECT_STRATEGIES_DIR),
            &[("nothing.rhai", crate::strategy_files::NOTHING)],
        );
        // ⚠ 0086: the daemon reads its profile from the settings database, and the access list lives
        // in that SAME store. The daemon reads it from the store, not from its environment.
        seed_profile_and_device(
            &settings,
            "audit-disk",
            // A minimal PAPER profile: a symbol and a strategy file. The summary cadence is
            // turned up only so the daemon is visibly alive without a long wait.
            "symbol = \"AUDIT_DISK_TOKEN\"\n\
             asset_class = \"PredictionMarket\"\n\
             [strategy]\n\
             file = \"nothing.rhai\"\n\
             [daemon]\n\
             summary_ms = 300\n\
             shutdown_deadline_ms = 5000\n",
            device(),
        );

        // The node server's address and control gate are ROWS (decision 0111: `VIKE_TRADEHUB_ADDR`
        // and `VIKE_TRADEHUB_CONTROL` refuse startup). Planted after the store exists; the plant
        // replaces the settings tables only, so the access list and the profile stay.
        let mut rows = vec![
            vike_secrets::SettingRow {
                section: "config".to_string(),
                key: "tradehub_addr".to_string(),
                value: "\"127.0.0.1:0\"".to_string(),
            },
            // ⚠ THE SUBJECT: the file level the live box runs.
            vike_secrets::SettingRow {
                section: "preferences".to_string(),
                key: "log_file_level".to_string(),
                value: "\"warn\"".to_string(),
            },
        ];
        // Planted either way: the flag defaults ON since decision 0280, so "control off" is a
        // stored `false`, and `true` is written too so the case stays explicit.
        rows.push(vike_secrets::SettingRow {
            section: "flags".to_string(),
            key: "tradehub_control".to_string(),
            value: control.to_string(),
        });
        vike_secrets::plant_settings_rows(
            &settings,
            &vike_secrets::StoredSettings { settings: rows, ..Default::default() },
        )
        .expect("plant the node-server rows");
        let state_root = settings.join("state");

        let mut child = Command::new(env!("CARGO_BIN_EXE_vike-tradehub"))
            .current_dir(&dir)
            // The background-host shape: EOF at once on stdin, and that is NOT a stop.
            .stdin(Stdio::null())
            // Stdout is this daemon's PROTOCOL (a periodic JSON summary line). Discarded rather
            // than piped: nothing here reads it, and an undrained pipe would eventually fill and
            // BLOCK the daemon, which would look exactly like a daemon that never audited.
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .env("VIKE_SETTINGS_DIR", &settings)
            .env_remove("VIKE_STATE_ROOT")
            .env_remove("VIKE_TRADEHUB_ADDR")
            .env_remove("VIKE_TRADEHUB_CONTROL")
            // A retired variable is a startup REFUSAL; the level is the row planted above.
            .env_remove("VIKE_LOG_FILE_LEVEL")
            // `$VIKE_LOG_DIR` outranks the state root, so it must be absent for the log to land
            // where this test reads it.
            .env_remove("VIKE_LOG_DIR")
            // A set removed-ceiling variable is a deliberate startup REFUSAL, and the harness's own
            // environment must not decide that for the daemon.
            .env_remove("VIKE_MAX_ORDER_NOTIONAL")
            .env_remove("VIKE_TRADEHUB_MAX_ORDER_NOTIONAL")
            .env_remove("VIKE_TRADEHUB_LIVE")
            .env_remove("VIKE_RECONCILE")
            .env_remove("RUST_LOG")
            .env_remove("VIKE_LOG")
            .spawn()
            .expect("spawn vike-tradehub");

        let stderr = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&stderr);
        let err_pipe = child.stderr.take().expect("piped stderr");
        // Reaped (and the tree removed after it) even when the wait below panics.
        let child = Reaper(child);
        let (bound_tx, bound_rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(err_pipe).lines().map_while(Result::ok) {
                if let Some(bound) = bound_address(&line) {
                    let _ = bound_tx.send(bound);
                }
                let mut buffer = sink.lock().expect("stderr buffer");
                buffer.push_str(&line);
                buffer.push('\n');
            }
        });
        // `Disconnected` at once when the daemon exits first: its stderr closed and the reader ended.
        let addr = bound_rx.recv_timeout(PATIENCE).unwrap_or_else(|e| {
            panic!(
                "the daemon never named the address its node server bound ({e}); stderr:\n{}",
                stderr.lock().expect("stderr buffer")
            )
        });

        Daemon { _child: child, _root: root, addr, log_dir: state_root.join("logs"), stderr }
    }

    /// Everything the daemon has written to stderr so far — the diagnostic every failure below
    /// carries, because a daemon that refused to start is the likeliest cause of any of them.
    fn log(&self) -> String {
        self.stderr.lock().expect("stderr buffer").clone()
    }

    /// Connect once the daemon's control server is listening, or fail naming what it logged.
    ///
    /// The log line only NAMES the port ([`Daemon::start_with_control`]); the connect is what proves
    /// a listener answers there, so a daemon that logged the line and stopped serving still fails.
    fn connect_when_listening(&self) -> TcpStream {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Ok(s) = TcpStream::connect(self.addr) {
                return s;
            }
            assert!(
                Instant::now() < deadline,
                "the daemon never accepted a connection on {} within {PATIENCE:?}; stderr:\n{}",
                self.addr,
                self.log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Seed an ACTIVE daemon-profile row AND `device`'s access row (`owner/audit-disk`, role `control`) into ONE
/// fresh store under `settings_dir`, folded into one call because the profile row and the access list live in
/// the one settings database.
///
/// `vike_secrets::create_store` creates the store and `vike_secrets::access::add_access_key` lists the device in
/// it; the profile row is then stored and activated through the SAME production path the daemon takes at boot
/// (`ProfileDaemon::from_toml_str` → `profile_rows::daemon_profile_to_rows` →
/// `store_profile`/`set_active`).
///
/// This has exactly one caller in this crate — every OTHER spawn test either needs no hub keys
/// (`crates/vike-tradehub/tests/daemon_spawn/daemon_profile_seed.rs`'s plain
/// `seed_active_daemon_profile`) or no profile at all — so it stays local rather than growing that
/// shared module with a second entry point nothing else would call.
fn seed_profile_and_device(
    settings_dir: &Path,
    name: &str,
    profile_toml: &str,
    device: &DeviceKey,
) {
    std::fs::create_dir_all(settings_dir).expect("create the settings dir");
    vike_secrets::create_store(settings_dir.to_str()).expect("create an empty settings store");
    // After the creation: the layout's file (a store is born split, `rows/settings.db`).
    let db = vike_secrets::db_path_in(settings_dir);
    vike_secrets::access::add_access_key(
        settings_dir,
        &vike_secrets::access::AccessKeyRow {
            key_id: device.key_id(),
            person: "owner".to_string(),
            device: "audit-disk".to_string(),
            role: "control".to_string(),
            public_key: device.public_key().to_vec(),
            granted_ms: 0,
            revoked_ms: None,
        },
    )
    .expect("list the test's device");

    let profile = ProfileDaemon::from_toml_str(profile_toml)
        .unwrap_or_else(|e| panic!("the seeded profile TOML must parse: {e}\n{profile_toml}"));
    let stored = daemon_profile_to_rows(name, &profile)
        .unwrap_or_else(|e| panic!("the seeded profile must lower to rows: {e}"));
    let write = ProfileOperatorWrite::claim("vike-tradehub test seed");
    store_profile(&db, &stored, &write, 0, vike_model::AssetClass::SQL_WORDS)
        .unwrap_or_else(|e| panic!("store the seeded profile: {e}"));
    set_active(&db, ProfileKind::Daemon, name, &write, 0, vike_model::AssetClass::SQL_WORDS)
        .unwrap_or_else(|e| panic!("activate the seeded profile: {e}"));
    // A paper DEFAULT-account row per mounted venue, stating the symbol the venue's first mount names: decision
    // 0156 — an account no row names does not run, nor (its 2026-11-13 amendment) one that states no symbol
    // (polymarket's engine is account-wide and states none), and a daemon whose mount has no engine refuses to start.
    let mut venues: Vec<(String, String)> = profile
        .mount_rows()
        .iter()
        .map(|m| {
            let venue = m.venue.clone().unwrap_or_else(|| "polymarket".to_string());
            (venue, m.mount_symbol().to_string())
        })
        .collect();
    venues.sort_by(|a, b| a.0.cmp(&b.0));
    venues.dedup_by(|later, first| later.0 == first.0);
    for (venue, symbol) in venues {
        let created = vike_secrets::edit_account_in_unjournalled(
            settings_dir,
            vike_secrets::AccountEdit::Create {
                venue: &venue,
                tier: vike_model::AccountTier::Paper,
                label: None,
            },
        )
        .unwrap_or_else(|e| panic!("seed a paper account row for {venue}: {e:?}"));
        if venue == "polymarket" {
            continue;
        }
        let id = created.after.expect("a created row").id;
        vike_secrets::edit_account_in_unjournalled(
            settings_dir,
            vike_secrets::AccountEdit::SetSymbol { id, symbol: Some(&symbol) },
        )
        .unwrap_or_else(|e| panic!("state the {venue} paper account's symbol: {e:?}"));
    }
}

/// Every rolling log file the daemon wrote, concatenated — and, separately, every read that
/// FAILED.
///
/// ⚠ The two must not be conflated, which is what an `unwrap_or_default()` per file would do. A
/// read can fail for reasons that have nothing to do with the filter under test — a partially
/// flushed multi-byte sequence at the tail comes back `InvalidData`, and a handle or permission
/// fault comes back as itself — and every one of them yields an empty string for that file. The
/// caller's failure message asserts the M2 defect by name, so a swallowed read error would send
/// the next engineer to bisect a logging-filter regression that did not happen. Errors are
/// returned beside the body and printed instead.
///
/// An ABSENT directory is not an error: the daemon has simply not written yet, and the caller polls.
fn log_body(dir: &Path) -> (String, Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (String::new(), Vec::new());
    };
    let mut body = String::new();
    let mut errors = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("vike-tradehub.") {
            continue;
        }
        match std::fs::read_to_string(entry.path()) {
            Ok(text) => body.push_str(&text),
            Err(e) => errors.push(format!("{}: {e}", entry.path().display())),
        }
    }
    (body, errors)
}

/// The address a stderr line of the daemon says its node server bound: the `bound=` field of its
/// `tradehub server listening` line (`vike_tradehub::hub_server`'s `start_observe_server`), or
/// `None` for any other line.
fn bound_address(line: &str) -> Option<SocketAddr> {
    if !line.contains("tradehub server listening") {
        return None;
    }
    line.split_whitespace().find_map(|word| word.strip_prefix("bound="))?.parse().ok()
}

/// The words a daemon refuses a `Control` handshake with when its own `flags.tradehub_control` is
/// off: the `true` row [`Daemon::start`] plants and the `false` row `Daemon::start_with_control(false)`
/// plants (the default is ON since decision 0280).
const CONTROL_OFF_REASON: &str = "control disabled on this node";

/// Complete the `Control` handshake: `true` on `AuthOk`, `false` on an `AuthDenied` carrying
/// [`CONTROL_OFF_REASON`] verbatim. Every other outcome panics, a broken exchange included, so a
/// genuine authentication regression fails here loudly.
fn authenticate_control(stream: &mut TcpStream) -> bool {
    write_frame(stream, &HandshakeFrame::Hello { proto_version: NODE_PROTO_VERSION })
        .expect("the handshake broke off at `hello`");
    let welcome =
        read_frame::<_, HandshakeReply>(stream).expect("the handshake broke off at `welcome`");
    let (nonce, features) = match welcome {
        HandshakeReply::Welcome { nonce: Some(nonce), features, .. } => (nonce, features),
        other => panic!("expected Welcome, got {other:?}"),
    };
    let answer = auth_answer(
        Signer::Device(device()),
        auth::DOMAIN,
        &nonce,
        NODE_PROTO_VERSION,
        Scope::Write,
        &features,
        None,
    )
    .expect("the daemon advertises person-auth");
    write_frame(stream, &answer).expect("the handshake broke off at `auth`");
    let authok =
        read_frame::<_, HandshakeReply>(stream).expect("the handshake broke off at `authok`");
    match authok {
        HandshakeReply::AuthOk { scope: Scope::Write, .. } => true,
        HandshakeReply::AuthDenied { reason } if reason == CONTROL_OFF_REASON => false,
        other => panic!("expected AuthOk(Control), got {other:?}"),
    }
}

/// **A daemon of OUR OWN, with an authenticated `Control` stream.** The port is the one the daemon
/// bound itself ([`Daemon::start_with_control`]), so the peer is ours and a refusal is a failure.
fn daemon_with_control() -> (Daemon, TcpStream) {
    let daemon = Daemon::start();
    let mut control = daemon.connect_when_listening();
    assert!(
        authenticate_control(&mut control),
        "a daemon started WITH the `flags.tradehub_control` row refused the Control handshake \
         ({CONTROL_OFF_REASON}); daemon stderr:\n{}",
        daemon.log()
    );
    (daemon, control)
}

/// **The M2 gate.** One accepted control command against the real daemon, at the real file level.
///
/// A bare `MassCancel` deliberately, rather than a submit: it lowers unconditionally, needs no mount, no price, no venue
/// and no order the node holds (a `Cancel` of an id the node holds no order under is refused at the door:
/// `crates/vike-tradehub/src/server/control/lowering.rs`'s `unknown_order_refusal`), and is audited by exactly the same
/// `audit::record` call every other accepted verb reaches. The subject here is the FILE LAYER, so the command should contribute as few reasons to
/// fail as possible.
#[test]
fn an_accepted_command_is_on_disk_even_at_file_level_warn() {
    let (daemon, mut control) = daemon_with_control();

    write_frame(
        &mut control,
        &Request::Command {
            command: CommandWire::MassCancel { venue: None, symbol: None, account: None },
            reason: Some(REASON.to_string()),
        },
    )
    .expect("send the control command");
    match read_frame::<_, Response>(&mut control).expect("response") {
        Response::Ack { order_client_id, .. } => {
            assert_eq!(order_client_id, "", "the command was ACCEPTED, naming no order")
        }
        other => panic!(
            "the command must be accepted before its record can be asserted, got {other:?}; \
             stderr:\n{}",
            daemon.log()
        ),
    }

    // The non-blocking appender writes on its own thread, so the record lands a moment after the
    // ack. Polled rather than slept: the file is the observable, and waiting for it is honest where
    // a fixed sleep would be a guess that gets tuned until it passes.
    //
    // ⚠ What is waited FOR is a COMPLETE, PARSEABLE record on the pinned target, not a substring.
    // A rolling file read while the daemon is still running can end mid-line, and a torn tail that
    // happens to contain the message would break this loop with a body the negative half below
    // cannot parse — reported as "the pin raised nothing", which is a lie about the subject.
    let deadline = Instant::now() + PATIENCE;
    let (body, read_errors) = loop {
        let (body, read_errors) = log_body(&daemon.log_dir);
        if json_records(&body).iter().any(|r| {
            level_of(r) == Some("INFO") && target_of(r) == vike_tradehub::audit::FILE_PIN.0
        }) {
            break (body, read_errors);
        }
        if Instant::now() >= deadline {
            panic!(
                "an accepted command left NO parseable record on disk at file level warn — this is \
                 the M2 defect UNLESS a read failed, which is why the failed reads are listed \
                 first. {} held {} bytes; reads that failed: {read_errors:?}\n{body:.2000}\n\
                 --- daemon stderr:\n{}",
                daemon.log_dir.display(),
                body.len(),
                daemon.log()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // A read that failed is not evidence about the filter either way, but it silently shrinks the
    // body every assertion below reads — so it is reported rather than swallowed.
    assert!(read_errors.is_empty(), "a log file could not be read: {read_errors:?}");

    // …and the WHOLE record survived, not merely SOME record on the pinned target.
    assert!(
        body.contains("vike-tradehub control: command accepted"),
        "the pinned target reached disk but not with the accepted-command line:\n{body:.2000}"
    );
    assert!(
        body.contains("mass_cancel"),
        "the audit record must carry the verb it took:\n{body:.2000}"
    );
    assert!(
        body.contains(REASON),
        "…and the operator's rationale, which is the half an incident review reads:\n{body:.2000}"
    );

    // THE NEGATIVE HALF. `warn` really was in effect, and the pin raised EXACTLY one target HERE: the
    // only `INFO` records in the file are the audit trail's own. (`audit::FILE_PINS` also carries
    // the core's confirm-verdict target; a `MassCancel` makes the core log nothing on it, and the
    // directive-level pairing is `audit`'s `confirm_verdict_pin_reaches_the_file_directive`.) Without
    // this, a daemon running at
    // `info` for an unrelated reason would pass the assertions above while proving nothing. The
    // list cannot be EMPTY here — the loop above already found an `INFO` record on the pinned
    // target in this same body — so the only failure this can report is an EXTRA target.
    let mut info_targets: Vec<String> = Vec::new();
    for record in json_records(&body) {
        if level_of(&record) == Some("INFO") {
            let target = target_of(&record).to_string();
            if !info_targets.contains(&target) {
                info_targets.push(target);
            }
        }
    }
    assert_eq!(
        info_targets,
        vec![vike_tradehub::audit::FILE_PIN.0.to_string()],
        "at a `warn` file level the ONLY info-level target in the file must be the pinned \
         audit target — a second one means the global level was not really `warn`, and the pin \
         proved nothing. File:\n{body:.2000}"
    );
}

/// Every COMPLETE JSON record in a log body, in order.
///
/// A partially-written trailing line is possible while the daemon is still running; it is not
/// evidence about the filter either way, so it is skipped rather than failed on.
fn json_records(body: &str) -> Vec<serde_json::Value> {
    body.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .collect()
}

/// The `tracing` JSON layer's level field ("INFO", "WARN", …), or `None` when the record has none.
fn level_of(record: &serde_json::Value) -> Option<&str> {
    record.get("level").and_then(|l| l.as_str())
}

/// The record's target, or a placeholder — a record with no target is still a record whose presence
/// at `INFO` would falsify the negative half, so it must not be silently dropped.
fn target_of(record: &serde_json::Value) -> &str {
    record.get("target").and_then(|t| t.as_str()).unwrap_or("<no target>")
}

/// **The control gate REFUSES**: a daemon started with a `flags.tradehub_control = false` row answers
/// a `Control` handshake with [`CONTROL_OFF_REASON`] verbatim (any other refusal panics in
/// [`authenticate_control`]). The negative twin of the M2 gate's `AuthOk`: that `AuthOk` comes from
/// the row, not from a daemon that admits every Control peer.
#[test]
fn a_daemon_without_control_refuses_the_control_handshake() {
    let daemon = Daemon::start_with_control(false);
    let mut control = daemon.connect_when_listening();
    assert!(
        !authenticate_control(&mut control),
        "a daemon started with flags.tradehub_control = false admitted a Control handshake — \
         either the gate stopped gating, or this fixture stopped planting the false row; \
         stderr:\n{}",
        daemon.log()
    );
}
