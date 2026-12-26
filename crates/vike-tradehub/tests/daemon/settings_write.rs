//! The `SetSetting` verb end-to-end (split-plane REQ-7, write half): a real PAPER node
//! ([`vike_tradehub_core::test_support::paper_maker`]) + the real [`vike_tradehub::server`] with a CONTROL key,
//! the core's `CommandSink` and a [`vike_tradehub::server::settings::SettingsShowSource`] over a REAL
//! settings directory, driven through the REAL client verb
//! ([`vike_tradehub_client::set_setting`]) under [`Scope::Write`].
//!
//! ⚠ **This used to drive a real settings FILE end to end — comment preservation, the typed-confirm
//! ceremony — and both are gone with the file layer** (`docs/decisions/0086`): the daemon now
//! writes through `vike_config::write_setting_row` into the
//! settings DATABASE, over its own control channel, with no confirm ceremony for any key. This file
//! seeds a real `vike.db` (`vike_secrets::plant_settings_rows`) instead of a `config.toml`/
//! `policy.toml`, and its assertions read ROWS back rather than file bytes.
//!
//! What is proven:
//! - **Advertisement:** `Welcome.features` carries `"settings-write"`, so the client verb sends.
//! - **A valid write lands in the row it names**, and the OTHER row is untouched; the reply carries
//!   `restart_required: true`, and a follow-up `SettingsShow` (the read half's re-read freshness)
//!   serves the NEW value.
//! - **The loader gates the write:** an unknown key is refused with the loader's own message and
//!   the settings database is byte-identical afterwards.
//! - **A credential-shaped key is refused before the database is opened**, in the words
//!   `vike-trader config set` uses (`vike_config::refuse_credential_key`, the planner's own refusal),
//!   for both arms of the shared predicate, even with the database's write lock held.
//! - **No confirm is needed for any key, including policy** (0086 point 7): a `policy` write
//!   with no confirm at all lands, and the sealed-policy doctrine (restart-required) is unaffected.
//!   (The old→new AUDIT record for that accepted policy write is asserted in
//!   `tests/settings_write_audit.rs`, which owns the process-global capture subscriber this
//!   grouped binary must not install.)
//! - **A busy database refuses the peer with this daemon's own wait budget**, and NOTHING moves.
//! - **Scope:** an [`Scope::Read`]-authenticated peer's `SetSetting` is denied read-only —
//!   the same gate every `Request::Command` faces, pinned here for THIS verb.
//! - **The no-source shape:** a node started without a settings source refuses the write
//!   honestly (feature advertised, command decoded, refusal named).
//!
//! Grouped into the `daemon` binary: plain tests, no `#[ignore]`, no crate-level `#![cfg]`, and
//! no process-global mutation — the settings directory is a `tempfile::TempDir`, so nothing
//! touches `std::env` or the CWD.

use std::net::{SocketAddr, TcpStream};

use vike_hub_protocol::auth::{HubKeys, Scope};
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_hub_protocol::handshake::{HandshakeFrame, HandshakeReply};
use vike_tradehub::server;
use vike_tradehub_client::proto::{FEATURE_SETTINGS_WRITE, NODE_PROTO_VERSION, Request, Response};
use vike_tradehub_client::wire::CommandWire;
use vike_tradehub_client::{auth, set_setting, settings_show};
use vike_tradehub_core::StrategyCorePaper;

use crate::support::{
    authed_stream, settings_rows, spawn_maker_hub, spawn_maker_hub_with_keys, stored_value,
};

const TOKEN: &str = "SETTINGS_WRITE_TOKEN";
/// ⚠ **Deliberately not an English phrase, and this is not cosmetic.**
/// [`the_change_journal_names_the_key_that_authenticated_the_write`] asserts that no four-byte
/// window of either key appears in the ledger file. These were spelled
/// `settings-write-{observe,control}-key`, which shares windows (`sett`, `ting`, `cont`, `trol`)
/// with the record's OWN vocabulary — `{"kind":"set_setting", … "scope":"control"}` — so that
/// assertion would have failed on a file containing no leak at all. Nothing else depends on the
/// bytes: they are arbitrary signing material.
const OBSERVE_KEY: &[u8] = b"ZqXvNbKdMsWtYrHjPlGf";
const CONTROL_KEY: &[u8] = b"TcRxSaUeObJwLiVnEyDu";

/// A node over a REAL settings database seeded with the fixture's two `config` rows — the 0086
/// database-native twin of the old comment-carrying `config.toml` (there is no settings file any
/// more, so there is nothing left to preserve the comments OF; these tests now pin the ROW
/// mechanics instead).
fn spawn_hub_with_dir() -> (StrategyCorePaper, SocketAddr, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("temp settings dir");
    let rows = settings_rows(
        "config",
        &[("tradehub_addr", "\"127.0.0.1:7979\""), ("log_dir", "\"/var/tmp/vike-logs\"")],
    );
    vike_secrets::plant_settings_rows(dir.path(), &rows).expect("seed the settings database");
    let settings = server::settings::SettingsShowSource {
        settings_dir: Some(dir.path().to_path_buf()),
        // No hot-apply seam wired: this file pins the WRITE mechanics (the loader gate, the
        // byte-identical refusal), and every key it writes is restart-class anyway. The hot half
        // lives in `settings_hot_reload.rs`, which wires a real seam.
        hot: None,
        key_writer: None,
        activity: None,
    };
    let (mount, addr) = spawn_maker_hub(TOKEN, OBSERVE_KEY, Some(CONTROL_KEY), Some(settings));
    (mount, addr, dir)
}

/// ⚠ THE ROW-WRITE PROOF, over the wire: a valid write through the REAL client verb lands in the
/// settings database (0086: there is no file to preserve comments IN any more, so this used to be
/// the comment-preserving proof and is now the row-mechanics one), the OTHER row is untouched, the
/// reply says restart-to-apply, and the read half's re-read freshness serves the NEW value on the
/// very next `SettingsShow`.
#[test]
fn a_valid_config_write_lands_in_the_database() {
    let (_mount, addr, dir) = spawn_hub_with_dir();

    let restart = set_setting(
        addr,
        CONTROL_KEY,
        "config.toml",
        "config.tradehub_addr",
        "127.0.0.1:9100",
        None,
        Some("moving the node port"),
    )
    .expect("a valid config write lands");
    assert!(
        restart,
        "`config.tradehub_addr` is a RESTART-class key (`vike_tradehub::hot_reload`): the \
         address a listener is already bound to cannot be re-pointed mid-flight"
    );

    assert_eq!(
        stored_value(dir.path(), "config", "tradehub_addr"),
        "\"127.0.0.1:9100\"",
        "the edited row carries the new value"
    );
    assert_eq!(
        stored_value(dir.path(), "config", "log_dir"),
        "\"/var/tmp/vike-logs\"",
        "the OTHER row this write did not name is untouched"
    );

    // The read half re-reads the rows per request (its documented freshness), so the fetch the GUI
    // runs after a write shows the NEW value.
    let show = settings_show(addr, OBSERVE_KEY).expect("the read half serves");
    let row =
        show.rows.iter().find(|r| r.key == "config.tradehub_addr").expect("the tradehub_addr row");
    assert_eq!(row.value, "127.0.0.1:9100");
}

/// The loader gates the write: an unknown key is refused with the loader's OWN message (naming
/// the key, `deny_unknown_fields`' vocabulary) and the settings database is byte-identical
/// afterwards — the design's own invariant (a refusal must leave the store untouched), checked
/// here on the real file rather than assumed from the unit tests that already pin it.
#[test]
fn an_unknown_key_is_refused_with_the_loaders_text_and_no_byte_changes() {
    let (_mount, addr, dir) = spawn_hub_with_dir();
    let db = vike_secrets::db_path_in(dir.path());
    let before = std::fs::read(&db).expect("read the settings database");

    let err = set_setting(addr, CONTROL_KEY, "config.toml", "config.tradehub_adr", "x", None, None)
        .expect_err("an unknown key must refuse");
    assert!(matches!(err, vike_hub_protocol::call::HubCallError::Refused { .. }), "{err:?}");
    let msg = err.to_string();
    assert!(msg.contains("tradehub_adr"), "names the offending key: {msg}");
    assert!(msg.contains("unknown field"), "the loader's own vocabulary: {msg}");

    let after = std::fs::read(&db).expect("read the settings database");
    assert_eq!(before, after, "a refused write changes NO byte");
}

/// What the credential-fence tests below send as the VALUE: distinctive, so the refusal can be
/// checked for never repeating it.
const PLANTED_VALUE: &str = "zq-planted-value-7c41";

/// Send `key` over the wire with [`PLANTED_VALUE`] and assert the CREDENTIAL refusal
/// (`vike_config::refuse_credential_key`, run by `vike_config::write_setting_row` before it opens
/// the database): the shared refusal's own words, never the loader's unknown-key text (which
/// refuses the same key today, and is what would answer if the fence were gone), never the value,
/// a database byte-identical afterwards, and no change-journal row.
fn assert_refused_as_a_credential(addr: SocketAddr, dir: &std::path::Path, key: &str) {
    let db = vike_secrets::db_path_in(dir);
    let before = std::fs::read(&db).expect("read the settings database");

    let section = key.split('.').next().expect("a dotted key");
    let err = set_setting(
        addr,
        CONTROL_KEY,
        &format!("{section}.toml"),
        key,
        PLANTED_VALUE,
        None,
        Some("a credential must never travel as a settings row"),
    )
    .expect_err("a credential-shaped key must be refused on the wire");
    assert!(matches!(err, vike_hub_protocol::call::HubCallError::Refused { .. }), "{err:?}");
    let msg = err.to_string();
    assert!(msg.contains("credential-shaped"), "the shared refusal's own words: {msg}");
    assert!(msg.contains(key), "it names the key: {msg}");
    assert!(
        msg.contains("secrets set") && msg.contains("stdin"),
        "it names the credential writer: {msg}"
    );
    // secret-absent: the value planted for a credential-shaped key
    assert!(!msg.contains(PLANTED_VALUE), "a refusal never repeats the value: {msg}");
    assert!(
        msg.contains(&format!(
            "`{key}` has a credential-shaped name and no settings write will take one."
        )),
        "refused by the credential fence, not by the loader's unknown-key check: {msg}"
    );

    let after = std::fs::read(&db).expect("read the settings database");
    assert_eq!(before, after, "a refused write changes NO byte");
    assert!(
        !dir.join("state").join("changes").exists(),
        "a refused wire write appends no change-journal row (`accept_command`'s declared rule)"
    );
}

/// ⚠ **A credential never travels as a settings row from the WIRE either** (decision 0036; 0086
/// point 6 made this daemon a settings writer). The SUFFIX arm of the shared predicate: a leaf that
/// ENDS in a credential shape (`bot_token`). Before the fence moved into the planner, `vike-trader`
/// refused this key and this daemon answered only the loader's "unknown field".
#[test]
fn a_credential_shaped_key_is_refused_on_the_wire_and_writes_nothing() {
    let (_mount, addr, dir) = spawn_hub_with_dir();
    assert_refused_as_a_credential(addr, dir.path(), "config.bot_token");
}

/// …and the BARE arm: a leaf that IS a credential word (`password`), with no prefix before it.
#[test]
fn a_bare_credential_word_is_refused_on_the_wire_and_writes_nothing() {
    let (_mount, addr, dir) = spawn_hub_with_dir();
    assert_refused_as_a_credential(addr, dir.path(), "flags.password");
}

/// **The refusal runs BEFORE the database is opened**, proven without a stopwatch: with the
/// database's write lock HELD by another connection, an ordinary write is refused as busy
/// ([`a_held_settings_database_refuses_the_peer_with_this_daemons_own_budget`]), while a
/// credential-shaped key is still refused as a credential, because it never reaches the lock.
#[test]
fn a_credential_shaped_key_is_refused_before_the_database_lock_is_taken() {
    let (_mount, addr, dir) = spawn_hub_with_dir();
    let held = vike_secrets::hold_write_lock(dir.path());
    assert_refused_as_a_credential(addr, dir.path(), "config.bot_token");
    drop(held);
}

/// ⚠ **THE RETYPE CONFIRM IS DELETED, server-side, for every key** (0086 point 7: *"confirmation
/// over confirmation … a nightmare"*) — this used to demand and enforce it for `policy.toml`
/// specifically and is now the test that a policy write with NO confirm at all lands cleanly, the
/// row renders the RESOLVED `Option<f64>` ("250.0", because the read half serves effective values,
/// not raw input), and the sealed-policy doctrine (restart-required) is unaffected by any of this.
#[test]
fn a_policy_write_needs_no_confirm_and_lands() {
    let (_mount, addr, dir) = spawn_hub_with_dir();
    let key = "policy.order_value_max";

    let restart = set_setting(addr, CONTROL_KEY, "policy.toml", key, "250", None, None)
        .expect("a policy write with no confirm at all lands (0086 point 7)");
    assert!(
        restart,
        "policy is always restart-required — the sealed-policy doctrine, decision 0005"
    );

    assert_eq!(
        stored_value(dir.path(), "policy", "order_value_max"),
        "250",
        "the row holds the caller's JSON scalar"
    );

    let show = settings_show(addr, OBSERVE_KEY).expect("read back");
    let shown = show.rows.iter().find(|r| r.key == key).expect("the policy row");
    assert_eq!(shown.value, "250.0", "the effective row renders the resolved f64");
}

/// ⚠⚠ **THE ACTOR, END TO END: the ledger names the KEY that authenticated the socket.**
///
/// `crates/vike-tradehub/tests/daemon/settings_write_journal.rs` drives
/// [`vike_tradehub::audit::record_settings_write`] directly, so it can prove the record's SHAPE but
/// never that the server hands it the right identity. This one goes through the real listener, the
/// real handshake (a mac signed with [`CONTROL_KEY`], verified against the server's own
/// [`HubKeys`]) and the real `accept_command`, then reads the file off disk.
///
/// What it pins, and each is a distinct way the wiring could be wrong:
/// - the recorded `key_id` is the fingerprint of `CONTROL_KEY` — the key that actually signed;
/// - it is NOT `OBSERVE_KEY`'s, so a server that fingerprinted the wrong slot fails here;
/// - neither key's BYTES reach the file, which a ledger nothing rotates away must guarantee.
#[test]
fn the_change_journal_names_the_key_that_authenticated_the_write() {
    let (_mount, addr, dir) = spawn_hub_with_dir();
    let key = "policy.order_value_max";
    set_setting(addr, CONTROL_KEY, "policy.toml", key, "250", None, Some("arming the cap"))
        .expect("no confirm is needed any more (0086 point 7) and the write lands");

    // The ledger sits under the SAME settings directory the write landed in, in the CURRENT
    // month's file — found by listing rather than by computing a month, so this test reads no
    // clock of its own.
    let changes = dir.path().join("state").join("changes");
    let file = std::fs::read_dir(&changes)
        .unwrap_or_else(|e| panic!("no journal directory at {} ({e})", changes.display()))
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .expect("one monthly journal file");
    let raw = std::fs::read_to_string(&file).expect("read the ledger");
    let record: serde_json::Value =
        serde_json::from_str(raw.lines().next().expect("one record")).expect("one JSON object");

    let keys = HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec());
    let control_id = keys.key_id(Scope::Write).expect("the control key has a fingerprint");
    let observe_id = keys.key_id(Scope::Read).expect("…and so does the observe key");
    assert_ne!(control_id, observe_id, "precondition: the two keys are distinguishable");

    assert_eq!(record["actor"]["origin"], "wire");
    assert_eq!(record["actor"]["scope"], "control");
    assert_eq!(
        record["actor"]["key_id"], control_id,
        "the ledger must name the key that SIGNED the handshake"
    );
    assert_ne!(
        record["actor"]["key_id"], observe_id,
        "…and never the other slot's key: a server fingerprinting the wrong one fails here"
    );
    // The write itself is in the same record, so the identity is attached to a real change.
    assert_eq!(record["kind"], "set_setting");
    assert_eq!(record["target"]["key"], key);
    assert_eq!(record["target"]["new"], "250");

    // ⚠ And no key material anywhere in the file — asserted on the BYTES, and on four-byte windows
    // of them, because a partial leak is a leak and this file is append-only.
    //
    // Windowed HEX is checked in `tests/daemon/settings_write_journal.rs`'s twin rather than here: this
    // record's `proc.bin` is the test binary's stem, which carries a per-BUILD hex hash, and an
    // 8-character hex needle could in principle collide with it. The raw-byte windows below cannot
    // — letters do not appear in a hex hash — so this file gets the deterministic half.
    let hex = vike_utility::hex::hex_lower;
    for k in [OBSERVE_KEY, CONTROL_KEY] {
        let text = std::str::from_utf8(k).expect("the fixture keys are ASCII");
        assert!(!raw.contains(text), "a hub key reached the ledger: {raw}");
        assert!(!raw.contains(&hex(k)), "a hub key's hex reached the ledger: {raw}");
        for w in k.windows(4) {
            let w_text = std::str::from_utf8(w).expect("ASCII");
            assert!(!raw.contains(w_text), "a 4-byte window of a hub key leaked: {raw}");
        }
    }
    // ⚠ The anti-vacuity control, keyed on a precondition INDEPENDENT of the leak question: the
    // detector can fire at all, and it fires on these very fixtures. Without it every `!contains`
    // above would pass against an empty string.
    let planted = format!("{}|{}", std::str::from_utf8(OBSERVE_KEY).unwrap(), hex(CONTROL_KEY));
    assert!(OBSERVE_KEY.windows(4).all(|w| planted.contains(std::str::from_utf8(w).unwrap())));
    assert!(planted.contains(&hex(CONTROL_KEY)));
}

/// An [`Scope::Read`]-authenticated peer cannot `SetSetting`: the same read-only `AuthDenied`
/// every `Request::Command` gets, pinned for THIS verb (the write is a control action; the
/// observe key must never sign one).
#[test]
fn an_observe_peer_cannot_set_setting() {
    let (_mount, addr, dir) = spawn_hub_with_dir();
    let db = vike_secrets::db_path_in(dir.path());
    let before = std::fs::read(&db).expect("read the settings database");

    // Hand-rolled observe handshake (the client verb always authenticates Control, which is the
    // point — so this speaks raw frames).
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(&mut stream, &HandshakeFrame::Hello { proto_version: NODE_PROTO_VERSION })
        .expect("hello");
    let (nonce, features) = match read_frame::<_, HandshakeReply>(&mut stream).expect("welcome") {
        HandshakeReply::Welcome { nonce: Some(nonce), features, .. } => (nonce, features),
        other => panic!("expected Welcome, got {other:?}"),
    };
    assert!(
        features.iter().any(|f| f == FEATURE_SETTINGS_WRITE),
        "the node advertises settings-write: {features:?}"
    );
    let mac = auth::sign(OBSERVE_KEY, &nonce, NODE_PROTO_VERSION, Scope::Read);
    write_frame(&mut stream, &HandshakeFrame::Auth { scope: Scope::Read, mac }).expect("auth");
    match read_frame::<_, HandshakeReply>(&mut stream).expect("authok") {
        HandshakeReply::AuthOk { scope: Scope::Read, .. } => {}
        other => panic!("expected observe AuthOk, got {other:?}"),
    }

    write_frame(
        &mut stream,
        &Request::Command {
            command: CommandWire::SetSetting {
                file: "config.toml".into(),
                key: "config.tradehub_addr".into(),
                value: "0.0.0.0:1".into(),
                confirm: None,
            },
            reason: None,
        },
    )
    .expect("send the write");
    match read_frame::<_, Response>(&mut stream).expect("reply") {
        Response::AuthDenied { reason } => {
            assert!(reason.contains("read-only"), "the observe scope gate: {reason}")
        }
        other => panic!("an observe peer's SetSetting must be AuthDenied, got {other:?}"),
    }
    let after = std::fs::read(&db).expect("read the settings database");
    assert_eq!(before, after, "nothing was written");
}

/// **A `SetSetting` that names NO `file` and NO `confirm` decodes on the daemon and LANDS** — step 1
/// of taking the file era out of the settings wire. A write is one row in `<settings>/db/vike.db`,
/// named by its KEY alone: the node derives the section from the key and has read neither field
/// since `docs/decisions/0086` (points 6 and 7), so a client that stops sending them must be
/// understood rather than refused at decode. Deleting the fields outright is step 2, after a release
/// carrying this tolerance is deployed — the released v0.1.35 daemon still requires `file`, which is
/// why every client in this tree keeps sending one for now.
///
/// The frame is written RAW, because the typed `CommandWire` cannot omit a field: it is the typed
/// request serialized, with the two fields then DELETED from the JSON, so this test spells nothing
/// about the enum's tagging and fails loudly if either field was not there to delete.
#[test]
fn a_settings_write_with_no_file_and_no_confirm_lands() {
    let (_mount, addr, dir) = spawn_hub_with_dir();

    let mut stream = authed_stream(addr, CONTROL_KEY, Scope::Write);

    let mut frame = serde_json::to_value(Request::Command {
        command: CommandWire::SetSetting {
            file: String::new(),
            key: "config.tradehub_addr".into(),
            value: "127.0.0.1:9100".into(),
            confirm: None,
        },
        reason: None,
    })
    .expect("serialize the typed request");
    let shape = frame.to_string();
    let body = frame["Command"]["command"]["SetSetting"]
        .as_object_mut()
        .unwrap_or_else(|| panic!("the SetSetting body, in the frame's own tagging: {shape}"));
    assert!(body.remove("file").is_some(), "`file` was on the frame to delete");
    assert!(body.remove("confirm").is_some(), "`confirm` was on the frame to delete");
    write_frame(&mut stream, &frame).expect("send the file-less write");

    match read_frame::<_, Response>(&mut stream).expect("reply") {
        Response::SettingsWritten { restart_required } => assert!(
            restart_required,
            "`config.tradehub_addr` is restart-class: a bound listener is not re-pointed live"
        ),
        other => panic!("a write naming only its key must be applied, got {other:?}"),
    }
    assert_eq!(
        stored_value(dir.path(), "config", "tradehub_addr"),
        "\"127.0.0.1:9100\"",
        "the row the KEY names carries the new value"
    );
}

/// A node started WITHOUT a settings source still advertises + decodes the verb and refuses it
/// honestly — the read half's no-source shape, on the write.
#[test]
fn a_node_without_a_settings_source_refuses_the_write_honestly() {
    let (_mount, addr) = spawn_maker_hub(TOKEN, OBSERVE_KEY, Some(CONTROL_KEY), None);
    let err = set_setting(
        addr,
        CONTROL_KEY,
        "config.toml",
        "config.tradehub_addr",
        "127.0.0.1:9100",
        None,
        None,
    )
    .expect_err("no source ⇒ refuse");
    assert!(err.to_string().contains("settings write unavailable"), "{err}");
}

/// …and a node whose source resolved NO settings directory (no project above the working
/// directory) refuses with its own honest message — distinct from the no-source shape, because
/// the operator's fix is different (set `VIKE_SETTINGS_DIR` / run under a project).
#[test]
fn a_node_without_a_settings_directory_refuses_the_write_honestly() {
    let settings = server::settings::SettingsShowSource {
        settings_dir: None,
        hot: None,
        key_writer: None,
        activity: None,
    };
    let (_mount, addr) = spawn_maker_hub(TOKEN, OBSERVE_KEY, Some(CONTROL_KEY), Some(settings));
    let err = set_setting(
        addr,
        CONTROL_KEY,
        "config.toml",
        "config.tradehub_addr",
        "127.0.0.1:9100",
        None,
        None,
    )
    .expect_err("no settings dir ⇒ refuse");
    assert!(err.to_string().contains("no settings directory"), "{err}");
}

/// **THE BUDGET THIS DAEMON ASKED FOR, proven over the wire and without a stopwatch.**
///
/// `apply_set_setting` runs on a CONNECTION THREAD with a peer on the far end. The budget is this
/// daemon's own ([`server::settings::SETTINGS_LOCK_BUDGET`]), passed straight through to the settings
/// DATABASE's write lock now (0086 — there is no settings-FILE sentinel to hold any more):
///
/// 1. it is neither of the silent wrong answers: strictly positive (a millisecond overlap with this
///    box's own `vike-trader config set` must not cost the peer a rate token) and bounded well inside
///    the client's own `CONTROL_REPLY_TIMEOUT`, which the compile-time assertion beside the const
///    holds in both directions;
/// 2. with the database's write lock genuinely HELD, the peer gets a `Busy` REFUSAL — which is only
///    possible if the production arm passed the budget through at all — and no byte of the database
///    moves.
///
/// The lock is taken here the way another PROCESS would take it:
/// [`vike_secrets::hold_write_lock`], a second connection's own `BEGIN IMMEDIATE`.
#[test]
fn a_held_settings_database_refuses_the_peer_with_this_daemons_own_budget() {
    assert!(
        server::settings::SETTINGS_LOCK_BUDGET.max_wait_ms() > 0,
        "a peer has a retry loop but also a rate token — a zero budget spends one on a race \
         nobody was in"
    );
    assert!(
        server::settings::SETTINGS_LOCK_BUDGET.max_wait_ms()
            < vike_tradehub_client::liveness::CONTROL_REPLY_TIMEOUT.as_millis() as u64,
        "blocking past the peer's own reply deadline would land a write nobody is left to hear \
         the answer to"
    );

    let (_mount, addr, dir) = spawn_hub_with_dir();
    let db = vike_secrets::db_path_in(dir.path());
    let before = std::fs::read(&db).expect("read the settings database");
    let held = vike_secrets::hold_write_lock(dir.path());

    let err = set_setting(
        addr,
        CONTROL_KEY,
        "config.toml",
        "config.tradehub_addr",
        "127.0.0.1:9100",
        None,
        None,
    )
    .expect_err("a held settings database must refuse the peer");
    let msg = err.to_string();
    assert!(
        msg.contains("another process is writing the settings database"),
        "it names the contention: {msg}"
    );
    assert!(msg.contains("NOTHING was written"), "{msg}");
    let after = std::fs::read(&db).expect("read the settings database");
    assert_eq!(before, after, "a busy refusal changes NO byte");
    drop(held);

    // …and the same write lands once the holder releases, so what was proven is the CONTENTION arm
    // rather than a permanently refusing node.
    set_setting(
        addr,
        CONTROL_KEY,
        "config.toml",
        "config.tradehub_addr",
        "127.0.0.1:9100",
        None,
        None,
    )
    .expect("the same write lands once the database is free");
}

/// **A settings write needs the ADMIN role** (the owner's ruling of 2026-11-16, decision 0288's amendment):
/// over the real client verb a `trader` device (stored `control`) is refused by the command table in the approved
/// words, under the loop's id, and a `reader` device at the door, and an `admin` device writes. On ONE open connection an admin
/// lowered to `trader` is refused its next write: the row is re-read per write. A refusal writes nothing.
#[test]
fn a_settings_write_needs_the_admin_role_re_read_per_write() {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use vike_hub_protocol::access::{AccessEntry, AccessList, DeviceKey};
    use vike_tradehub_client::proto::SETTINGS_NEED_ADMIN;

    let dir = tempfile::tempdir().expect("temp settings dir");
    let seeded = settings_rows("config", &[("tradehub_addr", "\"127.0.0.1:7979\"")]);
    vike_secrets::plant_settings_rows(dir.path(), &seeded).expect("seed the settings database");
    let [observe, control, admin] = ["observe", "control", "admin"].map(|role| {
        let (key, _) = DeviceKey::generate().expect("a device key");
        (key, role)
    });
    let rows: Arc<Mutex<HashMap<String, AccessEntry>>> = Arc::new(Mutex::new(
        [&observe, &control, &admin]
            .into_iter()
            .map(|(key, role)| {
                let entry = AccessEntry {
                    person: "alice".into(),
                    device: (*role).into(),
                    role: (*role).into(),
                    public_key: key.public_key().to_vec(),
                    revoked: false,
                };
                (key.key_id(), entry)
            })
            .collect(),
    ));
    let list = {
        let rows = Arc::clone(&rows);
        AccessList::new(move |key_id| rows.lock().unwrap().get(key_id).cloned())
    };
    let keys = HubKeys::new(OBSERVE_KEY.to_vec(), CONTROL_KEY.to_vec()).with_access(list);
    let project = tempfile::tempdir().expect("the activity journal's project");
    let process = vike_change_journal::ChangeProcess::new("vike-tradehub", 1, "0");
    let settings = server::settings::SettingsShowSource {
        settings_dir: Some(dir.path().to_path_buf()),
        hot: None,
        key_writer: None,
        activity: Some(vike_change_journal::ChangeJournal::activity_in(project.path(), process)),
    };
    let (_mount, addr) =
        spawn_maker_hub_with_keys("SETTINGS_ADMIN_TOKEN", keys, true, Some(settings));
    let write = |key: &DeviceKey, value: &str| {
        set_setting(addr, key, "config", "config.tradehub_addr", value, None, None)
    };
    let stored = || stored_value(dir.path(), "config", "tradehub_addr");

    let err = write(&control.0, "127.0.0.1:9101").expect_err("control changes no setting");
    assert!(matches!(err, vike_hub_protocol::call::HubCallError::Refused { .. }), "{err:?}");
    assert!(err.to_string().contains(SETTINGS_NEED_ADMIN), "{err}");
    let err = write(&observe.0, "127.0.0.1:9102").expect_err("observe writes nothing");
    assert!(matches!(err, vike_hub_protocol::call::HubCallError::AccessDenied(_)), "{err:?}");
    assert_eq!(stored(), "\"127.0.0.1:7979\"", "a refusal writes nothing");
    write(&admin.0, "127.0.0.1:9103").expect("an admin device writes");
    assert_eq!(stored(), "\"127.0.0.1:9103\"");

    // ONE open connection of the admin device, by hand: its role lowered refuses its next write.
    let mut stream = TcpStream::connect(addr).expect("connect");
    write_frame(&mut stream, &HandshakeFrame::Hello { proto_version: NODE_PROTO_VERSION })
        .expect("hello");
    let nonce = match read_frame::<_, HandshakeReply>(&mut stream).expect("welcome") {
        HandshakeReply::Welcome { nonce: Some(nonce), .. } => nonce,
        other => panic!("expected a keyed Welcome, got {other:?}"),
    };
    let sig = admin.0.sign(auth::DOMAIN, &nonce, NODE_PROTO_VERSION, Scope::Write);
    let (key_id, scope) = (admin.0.key_id(), Scope::Write);
    let person = HandshakeFrame::PersonAuth { key_id, scope, sig, user: None, tariff: None };
    write_frame(&mut stream, &person).expect("person auth");
    let granted = read_frame::<_, HandshakeReply>(&mut stream).expect("auth answer");
    assert!(matches!(granted, HandshakeReply::AuthOk { scope: Scope::Write, .. }), "{granted:?}");
    let mut set = |value: &str| {
        let command = CommandWire::SetSetting {
            file: "config".into(),
            key: "config.tradehub_addr".into(),
            value: value.into(),
            confirm: None,
        };
        write_frame(&mut stream, &Request::Command { command, reason: None }).expect("command");
        read_frame::<_, Response>(&mut stream).expect("the answer")
    };
    assert!(matches!(set("127.0.0.1:9104"), Response::SettingsWritten { .. }));
    rows.lock().unwrap().get_mut(&admin.0.key_id()).unwrap().role = "control".into();
    let answer = set("127.0.0.1:9105");
    assert!(
        matches!(&answer, Response::Error(why) if why == SETTINGS_NEED_ADMIN),
        "a lowered role refuses the next settings write: {answer:?}"
    );
    assert_eq!(stored(), "\"127.0.0.1:9104\"", "the refused write wrote nothing");

    // The ACTIVITY journal (row 11.1): ONE record per accepted write, naming the admin device, none for the three
    // refused, and no value written or refused anywhere in the file.
    let activity = project.path().join(vike_change_journal::ACTIVITY_DIR);
    let month = std::fs::read_dir(&activity)
        .expect("the activity journal")
        .map(|e| e.expect("entry").path())
        .find(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .expect("a month file");
    let raw = std::fs::read_to_string(month).expect("read");
    let lines: Vec<serde_json::Value> =
        raw.lines().map(|l| serde_json::from_str(l).expect("JSON")).collect();
    assert_eq!(lines.len(), 2, "{raw}");
    for line in &lines {
        assert_eq!(line["target"]["verb"], "set_setting", "{line}");
        assert_eq!(line["actor"]["person"], "alice", "{line}");
        assert_eq!(line["actor"]["device"], "admin", "{line}");
        assert_eq!(line["actor"]["key_id"], admin.0.key_id(), "{line}");
    }
    // A value is looked for in a field of its own (a text, an object key, a number), never as digits anywhere in the
    // file: a record's timestamp (`1797091023063`) holds "9102" and is no value.
    let (mut texts, mut numbers) = (Vec::new(), Vec::new());
    for line in &lines {
        fields_of(line, &mut texts, &mut numbers);
    }
    for port in 9101..=9105_u64 {
        let (value, port_text) = (format!("127.0.0.1:{port}"), port.to_string());
        assert!(
            !texts.iter().any(|t| t.contains(&value) || **t == port_text)
                && !numbers.iter().any(|n| n.as_u64() == Some(port)),
            "no value reaches the journal: {value} in {raw}"
        );
    }
    assert!(
        !texts.iter().any(|t| t.contains("tradehub_addr")),
        "no key reaches the journal: tradehub_addr in {raw}"
    );
}

/// Every text (each string and each object key, at any depth) and every number `value` holds.
fn fields_of<'a>(
    value: &'a serde_json::Value,
    texts: &mut Vec<&'a str>,
    numbers: &mut Vec<&'a serde_json::Number>,
) {
    match value {
        serde_json::Value::String(s) => texts.push(s),
        serde_json::Value::Number(n) => numbers.push(n),
        serde_json::Value::Array(items) => {
            for item in items {
                fields_of(item, texts, numbers);
            }
        }
        serde_json::Value::Object(map) => {
            for (key, item) in map {
                texts.push(key);
                fields_of(item, texts, numbers);
            }
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) => {}
    }
}
