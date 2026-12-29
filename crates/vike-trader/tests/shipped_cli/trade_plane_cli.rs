//! Shipped-binary behaviour for the `trade` plane's GROUP LAYER: a bare group, an unknown verb
//! inside a built group, an UNBUILT group refused by name, a RETIRED REPL word naming its one-shot
//! replacement, `--help` at group level, an unreachable node on a read, and a `--json` read's
//! stdout shape — plus, since stage 5 of the order-payload design deleted the CLI's own
//! labelled-book write refusal, where each labelled WRITE is refused now (the node's edge for
//! `submit` on a node advertising `account-scoped-submit`, and the client's capability gate for a
//! `submit` to a node that does not and for the three risk-reducing verbs), measured against a real
//! node — or, for the released node that discards the account, a scripted one advertising exactly
//! what those releases advertise.
//!
//! `crate::cmd::trade::plane::claim_group` and the three group routers
//! (`crate::cmd::trade::{order,position,strategy}`) already carry pure unit tests over these exact
//! classifications — this file exists because a unit test of a `Result<_, CliError>` cannot see the
//! real process EXIT CODE, the real stdout/stderr STREAMS, or the argv parsing that reaches those
//! functions in the first place. Task 10 of the trade-CLI-plane is that shipped-binary proof.
//!
//! ⚠ **Two of this task's asks were already live before this file existed, and are deliberately NOT
//! duplicated here — a duplicated assertion is not coverage, it is two things to keep in step:**
//! - [`Exit::Refused`]'s READ producer (a labelled book selector the read wire cannot address) and
//!   [`Exit::Venue`]'s `venue_refusal` case (a real paper node refusing a venue it does not run) are
//!   already asserted over the shipped binary by `tests/shipped_cli/exit_codes.rs`'s
//!   `an_unaddressable_book_is_four` and `a_node_rejection_is_five`. (This called each the rung's
//!   ONLY producer, which stopped being true for both: the client's capability refusal and the
//!   node's account refusal are asserted further down this file.) The second already spins up a
//!   genuine paper `vike-tradehub` node over the exact `StrategyCorePaper`/`server::serve` harness this
//!   file's own fixture below duplicates for its OWN cases, per that file's own note on why the
//!   fixture stays out of the shared `tests/common/mod.rs` both files declare.
//! - The PLANE-level `trade --help` (success, stdout, no leaked sentinel) is already asserted by
//!   `tests/cli_verbs/help_cli.rs`'s `the_already_correct_surfaces_stay_correct`. What that file does NOT
//!   cover is the GROUP level (`trade order --help` / `trade position --help` / `trade strategy
//!   --help`): those routes never reach `crate::cmd::trade::run`'s own `cfg.help` arm at all — they
//!   go through each group's OWN `parse` plus `crate::cmd::args::exit_for_parse_error`, a SECOND
//!   mechanism this file is the first shipped-binary proof of.
//!
//! ⚠ Every invocation redirects the settings directory ON THE CHILD (`Command::env`, never
//! `std::env::set_var`, which is unsafe under threads and leaks across this binary's parallel
//! cases), pointed at a fresh, empty temp directory — the same isolation property
//! `tests/shipped_cli/exit_codes.rs` and `tests/cli_verbs/help_cli.rs` both state: without it a run on a developer box
//! resolves the real project settings and reads a real credential store into these assertions.

use std::process::Output;

use crate::common;
use common::run;

use std::time::Duration;
use vike_log::poll::wait_until;
use vike_trader::exit::Exit;

// -------------------------------------------------------------------------------------------
// A `--json` READ against a REAL node.
// -------------------------------------------------------------------------------------------

/// A minimal real paper `vike-tradehub` node: `crates/vike-tradehub/src/test_support.rs`'s `spawn_paper_node` over
/// `tests/common/mod.rs`'s `fixture_keys` (the pair `tests/shipped_cli/exit_codes.rs`'s `venue_reject_fixture` uses
/// too) and this file's venue, token and keys.
mod json_read_fixture {
    use std::net::SocketAddr;

    use vike_tradehub_core::StrategyCorePaper;

    pub(super) const TOKEN: &str = "TRADE_PLANE_CLI_JSON_TOKEN";
    /// The `venue` this fixture hands `vike_tradehub_core::test_support::paper_maker::paper_maker_core` — the book the warm-up order
    /// lands under, and the book this file's read narrows to.
    pub(super) const VENUE: &str = "polymarket";
    pub(super) const OBSERVE_KEY: &str = "DUMMY-observe-key-for-trade-plane-cli-json";
    pub(super) const CONTROL_KEY: &str = "DUMMY-control-key-for-trade-plane-cli-json";

    pub(super) fn spawn() -> (StrategyCorePaper, SocketAddr) {
        let (mount, addr, _publisher) = vike_tradehub::test_support::spawn_paper_node(
            vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
            vike_model::Venue::from_word(VENUE).expect("a venue word"),
            TOKEN,
            crate::common::fixture_keys(OBSERVE_KEY, CONTROL_KEY),
            None,
            None,
            Vec::new(),
        );
        (mount, addr)
    }

    /// The throwaway `<project>/settings` `VIKE_SETTINGS_DIR` is pointed at, its settings database
    /// holding the CONTROL-role device key.
    pub(super) fn settings_dir() -> tempfile::TempDir {
        crate::common::device_settings_dir(CONTROL_KEY)
    }
}

/// A SCRIPTED node advertising exactly what a released `vike-tradehub` that DISCARDS a `Submit`'s
/// account advertises — `account-routing` among the rest, and no `account-scoped-submit`. The
/// capability set is `served_features`' own list, which is identical from `v0.1.27` through
/// `v0.1.34` (measured over the tags); what changed at `v0.1.33` is BEHAVIOUR — the account started
/// reaching the order — with no string to say so, which is why a string the fleet already ships
/// could not be repaired and a new one had to be issued.
///
/// It accepts the mac unseen (the CLI signs honestly; what this double exists to observe is what
/// comes AFTER the auth), answers a `Command` with an `Ack` so a regression reads as a success
/// rather than a hang, and reports every post-auth frame once the client hangs up.
mod account_dropping_node {
    use std::net::{SocketAddr, TcpListener};
    use std::sync::mpsc;
    use std::thread;

    use vike_hub_protocol::frame::{read_frame, write_frame};
    use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
    use vike_tradehub_client::proto::{
        FEATURE_ACCOUNT_ROUTING, FEATURE_ACCOUNT_SCOPED_SUBMIT, FEATURE_MOUNT_ACCOUNT,
        FEATURE_MOUNT_CLASS, FEATURE_MOUNT_VERBS, FEATURE_OBSERVE_HEARTBEAT,
        FEATURE_ONE_ACCOUNT_VENUE, FEATURE_SETTINGS_SHOW, FEATURE_SETTINGS_WRITE,
        FEATURE_STRATEGY_PARAMS, FEATURE_STRATEGY_VERBS, FEATURE_VENUE_ROUTING,
    };
    use vike_tradehub_client::proto::{NODE_PROTO_VERSION, Request, Response};

    /// What the released node advertises; with `scoped`, also `account-scoped-submit` (a node that
    /// ROUTES a submit's account, which a plain `submit` needs: the noting node below).
    fn features(scoped: bool) -> Vec<String> {
        let mut features: Vec<String> = [
            "observe",
            "subscribe",
            "snapshot",
            "preview",
            FEATURE_STRATEGY_VERBS,
            FEATURE_SETTINGS_SHOW,
            FEATURE_SETTINGS_WRITE,
            FEATURE_MOUNT_VERBS,
            FEATURE_MOUNT_ACCOUNT,
            FEATURE_OBSERVE_HEARTBEAT,
            FEATURE_STRATEGY_PARAMS,
            FEATURE_MOUNT_CLASS,
            FEATURE_VENUE_ROUTING,
            FEATURE_ACCOUNT_ROUTING,
            vike_hub_protocol::access::FEATURE_PERSON_AUTH,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        if scoped {
            features.push(FEATURE_ACCOUNT_SCOPED_SUBMIT.to_string());
            features.push(FEATURE_ONE_ACCOUNT_VENUE.to_string());
        }
        features
    }

    /// One connection. The channel carries the Debug rendering of every post-auth frame, and is
    /// dropped unsent if the handshake desyncs — which the caller reads as a failure.
    pub(super) fn spawn() -> (SocketAddr, mpsc::Receiver<Vec<String>>) {
        spawn_with(false, Vec::new())
    }

    /// A node that ROUTES a submit's account (it advertises `account-scoped-submit`, so a plain `submit` is
    /// sent) and answers it with an `Ack` carrying `notes` (`Response::Ack`'s `notes`): the node of the
    /// closed-market note.
    pub(super) fn spawn_answering(notes: Vec<String>) -> (SocketAddr, mpsc::Receiver<Vec<String>>) {
        spawn_with(true, notes)
    }

    /// A node that routes a submit's account and predates the door's one-account rule: every release until it.
    pub(super) fn spawn_scoped_without_the_door() -> (SocketAddr, mpsc::Receiver<Vec<String>>) {
        spawn_features(
            features(true).into_iter().filter(|f| f != FEATURE_ONE_ACCOUNT_VENUE).collect(),
            Vec::new(),
        )
    }

    /// A node that serves every connection (a write that stops at its confirm opens several) and answers a
    /// `Preview` with `notes`.
    pub(super) fn spawn_previewing(notes: Vec<String>) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
        let addr = listener.local_addr().expect("resolve assigned port");
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let notes = notes.clone();
                thread::spawn(move || {
                    let Ok(HandshakeFrame::Hello { .. }) =
                        read_frame::<_, HandshakeFrame>(&mut stream)
                    else {
                        return;
                    };
                    let welcome = HandshakeReply::Welcome {
                        proto_version: NODE_PROTO_VERSION,
                        features: features(true),
                        nonce: Some([7u8; 32]),
                        catalog: None,
                    };
                    let Ok(()) = write_frame(&mut stream, &welcome) else { return };
                    let Ok(
                        HandshakeFrame::Auth { scope, .. }
                        | HandshakeFrame::PersonAuth { scope, .. },
                    ) = read_frame::<_, HandshakeFrame>(&mut stream)
                    else {
                        return;
                    };
                    let Ok(()) =
                        write_frame(&mut stream, &HandshakeReply::AuthOk { scope, admitted: None })
                    else {
                        return;
                    };
                    while let Ok(req) = read_frame::<_, Request>(&mut stream) {
                        let reply = match req {
                            Request::Preview(_) => Response::Preview {
                                accepted: true,
                                reason: None,
                                refusal_id: None,
                                notes: notes.clone(),
                            },
                            Request::Ping => Response::Pong,
                            _ => Response::Error("unscripted request".to_string()),
                        };
                        if write_frame(&mut stream, &reply).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        addr
    }

    fn spawn_with(scoped: bool, notes: Vec<String>) -> (SocketAddr, mpsc::Receiver<Vec<String>>) {
        spawn_features(features(scoped), notes)
    }

    fn spawn_features(
        features: Vec<String>,
        notes: Vec<String>,
    ) -> (SocketAddr, mpsc::Receiver<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
        let addr = listener.local_addr().expect("resolve assigned port");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else { return };
            if !matches!(
                read_frame::<_, HandshakeFrame>(&mut stream),
                Ok(HandshakeFrame::Hello { .. })
            ) {
                return;
            }
            let welcome = HandshakeReply::Welcome {
                proto_version: NODE_PROTO_VERSION,
                features,
                nonce: Some([7u8; 32]),
                catalog: None,
            };
            if write_frame(&mut stream, &welcome).is_err() {
                return;
            }
            let Ok(HandshakeFrame::Auth { scope, .. } | HandshakeFrame::PersonAuth { scope, .. }) =
                read_frame::<_, HandshakeFrame>(&mut stream)
            else {
                return;
            };
            if write_frame(&mut stream, &HandshakeReply::AuthOk { scope, admitted: None }).is_err()
            {
                return;
            }
            let mut seen = Vec::new();
            while let Ok(req) = read_frame::<_, Request>(&mut stream) {
                seen.push(format!("{req:?}"));
                let reply = match req {
                    Request::Command { .. } => Response::Ack {
                        order_client_id: String::new(),
                        notes: notes.clone(),
                        emulated: None,
                    },
                    Request::Ping => Response::Pong,
                    _ => Response::Error("unscripted request".to_string()),
                };
                if write_frame(&mut stream, &reply).is_err() {
                    break;
                }
            }
            let _ = tx.send(seen);
        });
        (addr, rx)
    }
}

/// `trade order ls <account> --node <addr> --json` against a real node holding one real order: stdout
/// must be ONE parseable JSON document naming that order, with nothing else mixed into it.
///
/// The order is placed by a genuine one-shot `submit` first, and its arrival is confirmed off a
/// FRESH observe connection before the read under test runs — otherwise this could race the node's
/// first-publish window and read an empty snapshot (see `tests/shipped_cli/exit_codes.rs`'s
/// `a_node_rejection_is_five` doc, which measured the identical race directly on the write side).
///
/// Catches: a regression that makes `order::run_ls` share the REPL session's own
/// `println!("connected: OBSERVE …")` diagnostic — that line would land on stdout ahead of the JSON
/// array and break `serde_json::from_str` on the WHOLE of stdout, which a mere `contains("[")` check
/// could not detect. Also catches the JSON rows silently losing a field (each is asserted against
/// what was actually submitted, not merely "the array is non-empty").
#[test]
fn a_json_read_produces_one_parseable_stdout_document_and_no_diagnostics() {
    let (_mount, addr) = json_read_fixture::spawn();
    let settings = json_read_fixture::settings_dir();
    let address_str = addr.to_string();
    let settings_str = settings.path().to_str().expect("utf-8 tempdir path");

    let observer = vike_tradehub_client::TradehubCoreHandle::connect(
        addr,
        json_read_fixture::OBSERVE_KEY.as_bytes(),
    )
    .expect("observe connect");

    let submit = run(
        &[
            "trade",
            "order",
            "submit",
            json_read_fixture::VENUE,
            json_read_fixture::TOKEN,
            "buy",
            "1",
            "@market",
            "--node",
            &address_str,
            "--yes",
        ],
        &[("VIKE_SETTINGS_DIR", settings_str)],
    );
    assert_eq!(
        submit.status.code(),
        Some(0),
        "the fixture's own warm-up order must be accepted, or this test would prove nothing about \
         the read below; stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&submit.stdout),
        String::from_utf8_lossy(&submit.stderr)
    );
    assert!(
        wait_until(Duration::from_secs(10), || !observer.snapshot().orders.is_empty()),
        "the warm-up order never reached the node's own published snapshot"
    );

    let out = run(
        &["trade", "order", "ls", json_read_fixture::VENUE, "--node", &address_str, "--json"],
        &[("VIKE_SETTINGS_DIR", settings_str)],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout: {stdout}\nstderr: {stderr}");
    assert!(stderr.is_empty(), "a successful read must print no diagnostics: {stderr}");

    let doc: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "stdout must be ONE parseable JSON document with nothing else mixed in (e.g. a \
             REPL-style \"connected: …\" line would break exactly this parse): {e}\nstdout: {stdout}"
        )
    });
    let rows = doc.as_array().expect("rows_json always renders a top-level array");
    assert!(!rows.is_empty(), "the submitted order must be visible: {stdout}");
    let row = &rows[0];
    assert_eq!(row["venue"], json_read_fixture::VENUE);
    assert_eq!(row["symbol"], json_read_fixture::TOKEN);
    assert_eq!(row["side"], "buy");
    assert_eq!(row["qty"], 1.0);
    assert!(
        row["order_client_id"].as_str().is_some_and(|c| !c.is_empty()),
        "a real order client id: {stdout}"
    );
}

#[path = "trade_plane_cli/group_layer.rs"]
mod group_layer;
#[path = "trade_plane_cli/reads.rs"]
mod reads;
#[path = "trade_plane_cli/writes.rs"]
mod writes;
