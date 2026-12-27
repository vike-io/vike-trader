//! **The per-write re-check and the journal's person** (decision 0288 items 4 and 5), on a real paper node's
//! session over a real loopback socket: a device connection's row is read again before every write, so a lowered
//! role or a revoke refuses the next write at once while its reads go on, and an accepted command lands in the
//! change journal naming the person and the device.
//!
//! The session is entered with its person already in hand (`serve_session`'s `authed`), as the handshake hands it
//! over: what is under test is the session's write path, not the signature, which `vike_hub_protocol::access`'s
//! own tests hold.

use std::collections::HashMap;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use vike_model::Venue;

use vike_hub_protocol::access::{ACCESS_DENIED, AccessEntry, AccessList, Person, Role};
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::frame::{read_frame, write_frame};
use vike_tradehub_client::proto::{Request, Response};
use vike_tradehub_client::wire::{AccountRequestWire, AccountVerbWire};
use vike_tradehub_core::StrategyCorePaper;

use super::control::ControlLimitsConfig;
use super::settings::SettingsShowSource;
use super::*;
use crate::publish;

const TOKEN: &str = "ACCESS_RECHECK_TOKEN";
const RESOLUTION_TIMESTAMP: i64 = 3_000_000_000;
const KEY_ID: &str = "nk-5e44000000000001";

type Rows = Arc<Mutex<HashMap<String, AccessEntry>>>;

/// Alice's device as the handshake hands it over: its row's role, read at connect.
fn alice(role: Role) -> Person {
    let user = vike_hub_protocol::access::LOCAL_USER_ID.into();
    let (person, device) = ("alice".into(), "macbook".into());
    Person { key_id: KEY_ID.into(), person, device, role, user, tariff: None }
}

fn set_role(rows: &Rows, role: &str) {
    rows.lock().unwrap().get_mut(KEY_ID).unwrap().role = role.into();
}

/// A paper node whose session is entered as alice's device at `scope`, over an access list the test edits, with a
/// settings source over `<project>/settings` whose activity journal is `<project>/activity`.
fn session_as_alice(
    scope: Scope,
    role: &str,
    project: &std::path::Path,
) -> (StrategyCorePaper, Rows, TcpStream) {
    let settings_dir = &project.join("settings");
    let mount = vike_tradehub_core::test_support::paper_maker::paper_maker_core(
        vike_strategy_lab::makers::spread_maker::SpreadMaker::from_params,
        Venue::Polymarket,
        TOKEN,
        Some(RESOLUTION_TIMESTAMP),
    );
    let rows: Rows = Arc::new(Mutex::new(HashMap::from([(
        KEY_ID.to_string(),
        AccessEntry {
            person: "alice".into(),
            device: "macbook".into(),
            role: role.into(),
            public_key: vec![0; 32],
            revoked: false,
        },
    )])));
    let list = {
        let rows = Arc::clone(&rows);
        AccessList::new(move |key_id| rows.lock().unwrap().get(key_id).cloned())
    };
    let person = alice(Role::from_stored(role).expect("a stored role word"));
    let publisher = publish::spawn(mount.handle.snapshot_cell(), None);
    let commands = Some(mount.handle.command_sink());
    let settings = Arc::new(SettingsShowSource {
        settings_dir: Some(settings_dir.to_path_buf()),
        hot: None,
        key_writer: None,
        activity: SettingsShowSource::activity_beside(Some(settings_dir)),
    });
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr: SocketAddr = listener.local_addr().expect("resolve assigned port");
    thread::spawn(move || {
        let (stream, peer) = listener.accept().expect("accept");
        serve_session(
            stream,
            publisher,
            Some(&list),
            Some(KEY_ID.to_string()),
            Some(person),
            commands,
            ControlLimitsConfig::default(),
            Some(settings),
            None,
            scope,
            Some(peer),
            LinkPolicy::PRODUCTION,
        );
    });
    (mount, rows, TcpStream::connect(addr).expect("connect"))
}

fn ask(stream: &mut TcpStream, request: &Request) -> Response {
    write_frame(stream, request).expect("send");
    read_frame::<_, Response>(stream).expect("the node answers")
}

fn submit(order_client_id: &str) -> Request {
    Request::Command {
        command: vike_tradehub_client::test_support::commands::resting_submit(
            order_client_id,
            TOKEN,
        ),
        reason: Some("checking the door".into()),
    }
}

fn is_access_denied(response: &Response) -> bool {
    matches!(response, Response::AuthDenied { reason } if reason == ACCESS_DENIED)
}

/// Every activity journal line under `<project>/activity`, outside `settings/`.
fn journal_lines(project: &std::path::Path) -> Vec<serde_json::Value> {
    let dir = project.join(vike_change_journal::ACTIVITY_DIR);
    let mut lines = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("the activity journal exists") {
        let path = entry.expect("entry").path();
        if path.extension().is_some_and(|e| e == "jsonl") {
            let text = std::fs::read_to_string(&path).expect("read the journal");
            lines.extend(text.lines().map(|l| serde_json::from_str(l).expect("one JSON object")));
        }
    }
    lines
}

/// An accepted command leaves ONE activity record (row 11.1) under alice's device, outside `settings/`, naming the
/// verb and the order and never the reason; reads leave none; her role lowered to `observe`, the next command is
/// refused while a snapshot and a ping are still answered; revoked, the same; and no refused command is journalled.
#[test]
fn a_lowered_role_or_a_revoke_refuses_the_next_write_and_reads_go_on() {
    vike_log::test_init();
    let dir = tempfile::tempdir().expect("project dir");
    let (_mount, rows, mut stream) = session_as_alice(Scope::Write, "control", dir.path());

    match ask(&mut stream, &submit("recheck-1")) {
        Response::Ack { order_client_id, .. } => assert_eq!(order_client_id, "recheck-1"),
        other => panic!("a live control device's command must ack, got {other:?}"),
    }
    assert!(matches!(ask(&mut stream, &Request::Ping), Response::Pong), "a read");
    let lines = journal_lines(dir.path());
    assert_eq!(lines.len(), 1, "one record for the write, none for the read: {lines:#?}");
    let record = &lines[0];
    assert_eq!(record["kind"], "wire_command");
    assert_eq!(record["target"]["verb"], "submit");
    assert_eq!(record["target"]["order_client_id"], "recheck-1");
    assert!(record.get("reason").is_none(), "names and ids only: {record}");
    assert!(!dir.path().join("settings").join("state").exists(), "nothing under settings/");
    assert_eq!(record["actor"]["origin"], "wire");
    assert_eq!(record["actor"]["scope"], "control");
    assert_eq!(record["actor"]["key_id"], KEY_ID);
    assert_eq!(record["actor"]["person"], "alice");
    assert_eq!(record["actor"]["device"], "macbook");

    set_role(&rows, "observe");
    assert!(
        is_access_denied(&ask(&mut stream, &submit("recheck-2"))),
        "a lowered role refuses the write"
    );
    assert!(
        matches!(ask(&mut stream, &Request::Snapshot), Response::SnapshotFrame(_)),
        "reads go on"
    );
    assert!(matches!(ask(&mut stream, &Request::Ping), Response::Pong));

    set_role(&rows, "control");
    rows.lock().unwrap().get_mut(KEY_ID).unwrap().revoked = true;
    assert!(
        is_access_denied(&ask(&mut stream, &submit("recheck-3"))),
        "a revoke refuses the write"
    );
    assert!(
        matches!(ask(&mut stream, &Request::Snapshot), Response::SnapshotFrame(_)),
        "reads go on"
    );

    let journalled =
        journal_lines(dir.path()).iter().filter(|v| v["kind"] == "wire_command").count();
    assert_eq!(journalled, 1, "a refused command is journalled nowhere");
}

/// An `admin` device's account verb passes the re-check to the account plane's own admission (this node declares
/// no barrier, so that refusal is the plane's words); its role lowered to `control`, the verb is refused at the
/// re-check instead.
#[test]
fn an_admin_lowered_to_control_is_refused_the_account_plane() {
    vike_log::test_init();
    let dir = tempfile::tempdir().expect("settings dir");
    let (_mount, rows, mut stream) = session_as_alice(Scope::Account, "admin", dir.path());
    let list = || {
        Request::Account(Box::new(AccountRequestWire {
            verb: AccountVerbWire::List,
            confirm: None,
        }))
    };

    match ask(&mut stream, &list()) {
        Response::Error(reason) => {
            assert_ne!(reason, ACCESS_DENIED, "the admission's words, not the re-check's")
        }
        other => panic!("an undeclared box refuses the account plane, got {other:?}"),
    }
    set_role(&rows, "control");
    match ask(&mut stream, &list()) {
        Response::Error(reason) => assert_eq!(reason, ACCESS_DENIED),
        other => panic!("a lowered admin is refused at the re-check, got {other:?}"),
    }
}

/// **The command table on the trading hub** (decision 0288's amendment of 2026-12-10): a `backtester` device is
/// refused every request, a read and a ping included, and a `reader` device every command, each under every hub's loop
/// refusal naming the roles that may; the connection survives each.
#[test]
fn a_backtester_is_refused_every_request_and_a_reader_every_command() {
    vike_log::test_init();
    let dir = tempfile::tempdir().expect("settings dir");
    let (_mount, _rows, mut stream) = session_as_alice(Scope::Write, "backtester", dir.path());
    for (request, verb) in
        [(Request::Snapshot, "Snapshot"), (Request::Ping, "Ping"), (submit("table-1"), "submit")]
    {
        match ask(&mut stream, &request) {
            Response::Error(why) => assert!(
                why.starts_with(&format!("{verb} requires the role "))
                    && why.ends_with("; this connection holds the role backtester"),
                "{why}"
            ),
            other => panic!("{verb}: {other:?}"),
        }
    }
    let (_mount, _rows, mut stream) = session_as_alice(Scope::Read, "observe", dir.path());
    match ask(&mut stream, &submit("table-2")) {
        Response::Error(why) => assert_eq!(
            why,
            "submit requires the role trader or admin; this connection holds the role reader"
        ),
        other => panic!("a reader's command: {other:?}"),
    }
    assert!(matches!(ask(&mut stream, &Request::Ping), Response::Pong), "reads go on");
}
