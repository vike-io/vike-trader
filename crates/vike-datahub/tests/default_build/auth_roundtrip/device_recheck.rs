//! Decision 0288 item 4 on the data plane: a connection a DEVICE key signed has its access row read again before
//! every WRITE verb, so a lowered role or a revoke refuses the next write with `access denied` while its reads go
//! on; a read is never re-checked. The two writes on the Read side (a CSV upload, a chart gap seed) are re-checked
//! too. And the login itself is bound to THIS hub: one signed for another hub is refused (0288's amendment).

use std::collections::HashMap;
use std::sync::Mutex;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use super::*;
use vike_datahub::test_support::{device_stream, person_auth};
use vike_datahub_client::archive::ImportTarget;
use vike_datahub_client::proto::{request_kind, writes_under_read_scope};
use vike_datahub_client::upload::CsvUploadSpec;
use vike_hub_protocol::access::{
    ACCESS_DENIED, AccessEntry, AccessList, DeviceKey, NO_DEVICE_REGISTERED,
};
use vike_hub_protocol::auth::{BACKTESTHUB_DOMAIN, Domain};

type Rows = Arc<Mutex<HashMap<String, AccessEntry>>>;

/// One live row for `key` under `role`, and the list that reads it afresh at every call (as a hub's does).
fn listed(key: &DeviceKey, role: &str) -> (Rows, AccessList) {
    let rows: Rows = Arc::new(Mutex::new(HashMap::from([(
        key.key_id(),
        AccessEntry {
            person: "alice".into(),
            device: "macbook".into(),
            role: role.into(),
            public_key: key.public_key().to_vec(),
            revoked: false,
        },
    )])));
    let list = {
        let rows = Arc::clone(&rows);
        AccessList::new(move |key_id| rows.lock().unwrap().get(key_id).cloned())
    };
    (rows, list)
}

/// A dry-run removal: a WRITE verb (`Scope::Write`) this server answers without touching anything.
fn write_verb() -> Request {
    Request::DeleteSeries {
        selector: SeriesSelector::new(StoreKindId::Bar, SeriesOrigin::venue(Venue::Binance)),
        produced_by: Some("klines:".to_string()),
        dry_run: true,
    }
}

fn is_access_denied(response: &Response) -> bool {
    matches!(response, Response::Error(reason) if reason == ACCESS_DENIED)
}

#[test]
fn a_lowered_role_or_a_revoke_refuses_the_next_write_and_reads_go_on() {
    let (key, _) = DeviceKey::generate().expect("a device key");
    let (rows, list) = listed(&key, "control");
    let addr = spawn(Some(keys().with_access(list)));
    let mut s = device_stream(addr, &key, Scope::Write);

    let first = exchange(&mut s, &write_verb());
    assert!(!is_access_denied(&first), "a live control device's write is served: {first:?}");

    rows.lock().unwrap().get_mut(&key.key_id()).unwrap().role = "observe".into();
    assert!(is_access_denied(&exchange(&mut s, &write_verb())), "a lowered role refuses the write");
    assert!(matches!(exchange(&mut s, &Request::Ping), Response::Pong), "reads go on");

    {
        let mut rows = rows.lock().unwrap();
        let row = rows.get_mut(&key.key_id()).unwrap();
        row.role = "control".into();
        row.revoked = true;
    }
    assert!(is_access_denied(&exchange(&mut s, &write_verb())), "a revoke refuses the write");
    assert!(
        !matches!(exchange(&mut s, &Request::ListSeries), Response::Error(_)),
        "reads go on after a revoke"
    );
}

/// **The command table on the data plane** (decision 0288's amendment of 2026-12-10): a `backtester` device reads the
/// store's catalog on a Write connection, and is refused the gatewayhub's state and a store removal, each under the
/// loop's one refusal naming the roles that may; the connection survives both.
#[test]
fn a_backtester_reads_the_catalog_and_is_refused_what_the_table_closes() {
    let (key, _) = DeviceKey::generate().expect("a device key");
    let (_rows, list) = listed(&key, "backtester");
    let addr = spawn(Some(keys().with_access(list)));
    let mut s = device_stream(addr, &key, Scope::Write);
    let refused = |response: Response, verb: &str, may: &str| match response {
        Response::Error(why) => assert_eq!(
            why,
            format!("{verb} requires the role {may}; this connection holds the role backtester")
        ),
        other => panic!("{verb}: {other:?}"),
    };
    assert!(
        !matches!(exchange(&mut s, &Request::ListSeries), Response::Error(_)),
        "the table opens the catalog"
    );
    refused(exchange(&mut s, &Request::GatewayStatus), "GatewayStatus", "reader, trader or admin");
    refused(exchange(&mut s, &write_verb()), "DeleteSeries", "trader or admin");
    assert!(matches!(exchange(&mut s, &Request::Ping), Response::Pong), "the connection survives");
}

/// Decision 0288 item 8 (the owner: never cut security): the SERVED datahub always authenticates, by the list over
/// its settings directory (`vike_datahub::server::access_list`). An EMPTY list refuses every device, saying how to
/// register the first; the list is read at every handshake, never decided once at boot, so the first row written
/// admits its device on the SAME running server.
#[test]
fn an_empty_access_list_refuses_every_device_until_its_first_row_is_written() {
    let dir = tempfile::tempdir().expect("a temp settings dir");
    vike_secrets::create_store(Some(dir.path().to_str().expect("utf-8 temp path")))
        .expect("an empty settings database");
    let list = vike_datahub::server::access_list(dir.path().to_path_buf());
    let addr = spawn(Some(HubKeys::new(Vec::new(), Vec::new()).with_access(list)));
    let (key, _) = DeviceKey::generate().expect("a device key");

    match person_auth(addr, &key, DATAHUB_DOMAIN, Scope::Read).1 {
        HandshakeReply::AuthDenied { reason } => assert_eq!(reason, NO_DEVICE_REGISTERED),
        other => panic!("an empty list admits nobody: {other:?}"),
    }

    vike_secrets::access::add_access_key(
        dir.path(),
        &vike_secrets::access::AccessKeyRow {
            key_id: key.key_id(),
            person: "owner".into(),
            device: "pc".into(),
            role: "observe".into(),
            public_key: key.public_key().to_vec(),
            granted_ms: 1,
            revoked_ms: None,
        },
    )
    .expect("the first row is written");
    let mut s = device_stream(addr, &key, Scope::Read);
    assert!(matches!(exchange(&mut s, &Request::Ping), Response::Pong), "the listed device reads");
}

/// **The writes on the Read side are re-checked too** (finding 6): an observe device's CSV upload and chart gap seed
/// reach their lanes (unmounted here, so each lane answers for itself), and once the device is revoked the SAME open
/// connection is refused both with `access denied`, before either lane is asked; its reads go on.
#[test]
fn a_revoke_refuses_the_next_upload_and_seed_on_the_open_connection() {
    let (key, _) = DeviceKey::generate().expect("a device key");
    let (rows, list) = listed(&key, "observe");
    let addr = spawn(Some(keys().with_access(list)));
    let mut s = device_stream(addr, &key, Scope::Read);

    let upload = Request::CsvUpload(CsvUploadSpec {
        target: ImportTarget {
            venue: "user".into(),
            symbol: "USDT-USD".into(),
            interval: "1d".into(),
            label: "rates".into(),
            file_format: Default::default(),
            columns: None,
            sparse: false,
            allow_coarse_grid: false,
        },
        bytes: 10,
        dry_run: true,
        head: false,
    });
    let mut writes: Vec<Request> =
        every_request().into_iter().filter(writes_under_read_scope).collect();
    writes.push(upload);
    let kinds: Vec<&str> = writes.iter().map(request_kind).collect();
    assert_eq!(kinds, ["SeedSeries", "CsvUpload"], "the sample set's read-side writes");

    for write in &writes {
        let answer = exchange(&mut s, write);
        assert!(!is_access_denied(&answer), "a live device reaches the lane: {answer:?}");
    }
    rows.lock().unwrap().get_mut(&key.key_id()).unwrap().revoked = true;
    for write in &writes {
        let answer = exchange(&mut s, write);
        assert!(is_access_denied(&answer), "a revoked device's {write:?} answered {answer:?}");
    }
    assert!(matches!(exchange(&mut s, &Request::Ping), Response::Pong), "reads go on");
}

/// **One signature domain per hub** (decision 0288's amendment): a device's login signed for the BACKTESTHUB or the
/// tradehub, over this server's own nonce and version, is refused here, so a client lured into signing a nonce
/// relayed from this hub cannot be replayed onto it. The same login signed for the datahub is admitted.
#[test]
fn a_login_signed_for_another_hub_is_refused_and_one_for_this_hub_admitted() {
    let (key, _) = DeviceKey::generate().expect("a device key");
    let (_rows, list) = listed(&key, "control");
    let addr = spawn(Some(keys().with_access(list)));
    // The tradehub's separator, spelled out: this crate takes no edge to that client.
    for other in [BACKTESTHUB_DOMAIN, Domain::new(b"vike-tradehub-auth\0")] {
        let (_, answer) = person_auth(addr, &key, other, Scope::Write);
        assert!(
            matches!(&answer, HandshakeReply::AuthDenied { reason } if reason == ACCESS_DENIED),
            "{other:?}: {answer:?}"
        );
    }
    let (_, answer) = person_auth(addr, &key, DATAHUB_DOMAIN, Scope::Write);
    assert!(matches!(answer, HandshakeReply::AuthOk { scope: Scope::Write, .. }), "{answer:?}");
}

/// **The desktop's dial, against the SERVED datahub** (the CI box, 2026-11-16): the keys a desktop signs every datahub
/// dial with are its device key alone (`vike_app_core::backend::registry::datahub_dial_keys`), and the
/// served datahub holds no shared key, only the list. That dial is admitted at `Read`, the scope every desktop
/// datahub path asks for. The dial a desktop made before its key existed carries none: it hangs up after the
/// `Welcome`, and is the refusal that line now names.
#[test]
fn the_desktops_device_key_dial_is_admitted_and_a_keyless_one_refused() {
    let (key, _) = DeviceKey::generate().expect("a device key");
    let (_rows, list) = listed(&key, "admin");
    let addr = spawn(Some(HubKeys::new(Vec::new(), Vec::new()).with_access(list)));

    let desktop = HubKeys::of_device(key);
    let client = DatahubClient::connect_with_keys(addr, Some(&desktop), Scope::Read)
        .expect("the desktop's device-key dial is admitted");
    assert_eq!(client.authenticated_scope(), Some(Scope::Read));

    let refused = DatahubClient::connect_with_keys(addr, None, Scope::Read)
        .expect_err("a key-less dial is refused by a keyed datahub");
    assert!(
        matches!(refused, vike_hub_protocol::call::HubCallError::AccessDenied(_)),
        "{refused:?}"
    );
}

/// **The activity journal on the data plane** (the research-cloud plan's row 11.1): a device's accepted write leaves
/// ONE record naming its person, device and key, and the verb's name alone; its reads, and the same write once its
/// role is lowered, leave none; no key and no request payload reaches the file.
#[test]
fn an_accepted_write_leaves_one_activity_record_and_a_refused_one_none() {
    use vike_change_journal::{ACTIVITY_DIR, ChangeJournal, ChangeProcess};
    use vike_datahub::server::{ServerLanes, ServerTimings, serve_with_lanes};

    let project = tempfile::tempdir().expect("a project");
    let (key, _) = DeviceKey::generate().expect("a device key");
    let (rows, list) = listed(&key, "control");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let process = ChangeProcess::new("vike-datahub", 1, "0");
    let lanes = ServerLanes {
        activity: Some(ChangeJournal::activity_in(project.path(), process)),
        ..ServerLanes::default()
    };
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    let served = keys().with_access(list);
    thread::spawn(move || {
        let timings = ServerTimings::PRODUCTION;
        let _ =
            serve_with_lanes(listener, store, None, Some(served), None, None, lanes, None, timings);
    });
    let mut s = device_stream(addr, &key, Scope::Write);

    let first = exchange(&mut s, &write_verb());
    assert!(!matches!(first, Response::Error(_) | Response::Refused(_)), "served: {first:?}");
    assert!(matches!(exchange(&mut s, &Request::Ping), Response::Pong), "a read");
    rows.lock().unwrap().get_mut(&key.key_id()).unwrap().role = "observe".into();
    assert!(is_access_denied(&exchange(&mut s, &write_verb())), "a lowered role refuses the write");

    let month = std::fs::read_dir(project.path().join(ACTIVITY_DIR))
        .expect("the activity journal")
        .map(|e| e.expect("entry").path())
        .find(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .expect("a month file");
    let raw = std::fs::read_to_string(month).expect("read");
    let lines: Vec<serde_json::Value> =
        raw.lines().map(|l| serde_json::from_str(l).expect("JSON")).collect();
    assert_eq!(lines.len(), 1, "one accepted write, no read, no refusal: {raw}");
    assert_eq!(lines[0]["kind"], "wire_command");
    assert_eq!(lines[0]["target"]["verb"], "DeleteSeries");
    assert_eq!(lines[0]["actor"]["person"], "alice");
    assert_eq!(lines[0]["actor"]["device"], "macbook");
    assert_eq!(lines[0]["actor"]["key_id"], key.key_id());
    for secret in ["datahub-observe-key", "datahub-control-key", "klines:"] {
        assert!(!raw.contains(secret), "no key and no payload in the journal: {secret} in {raw}");
    }
}

/// **A delete of a symbol list the user holds none of leaves no activity record** (a loop of them would grow the bounded
/// monthly file with nothing done): a save and the delete of its list leave one record each, and three deletes of names
/// the user holds no list of leave none, each still answered the lists as before.
///
/// MUTATION PROOF: record every accepted write as before; the three deletes then leave three more records.
#[test]
fn a_delete_that_removes_no_symbol_list_leaves_no_activity_record() {
    use vike_change_journal::{ACTIVITY_DIR, ChangeJournal, ChangeProcess};
    use vike_datahub::server::{ServerLanes, ServerTimings, serve_with_lanes};
    use vike_secrets::{CredentialScope, CredentialStore, StoreLocation};

    let project = tempfile::tempdir().expect("a project");
    let settings = tempfile::tempdir().expect("a settings store");
    vike_secrets::create_store(Some(settings.path().to_str().expect("utf-8"))).expect("a store");
    let (key, _) = DeviceKey::generate().expect("a device key");
    let (_rows, list) = listed(&key, "control");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral loopback");
    let addr = listener.local_addr().expect("resolve assigned port");
    let process = ChangeProcess::new("vike-datahub", 1, "0");
    let lanes = ServerLanes {
        activity: Some(ChangeJournal::activity_in(project.path(), process)),
        settings_store: Some(CredentialStore::open(
            Some(StoreLocation::new(settings.path())),
            CredentialScope::Full,
        )),
        ..ServerLanes::default()
    };
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HistoryStoreMemory::new());
    let served = keys().with_access(list);
    thread::spawn(move || {
        let timings = ServerTimings::PRODUCTION;
        let _ =
            serve_with_lanes(listener, store, None, Some(served), None, None, lanes, None, timings);
    });
    let mut s = device_stream(addr, &key, Scope::Write);

    let set = vike_data::datasets::SymbolSet {
        name: "Majors".into(),
        symbols: vec!["BTCUSDT".into()],
        provider: "Auto".into(),
        interval: "1h".into(),
        benchmark: String::new(),
        user: true,
    };
    let lists = |answer: Response| matches!(answer, Response::SymbolSets(_));
    assert!(lists(exchange(&mut s, &Request::SetSymbolSet { set })), "saved");
    for name in ["Nothing", "Nobody's", "Majors2", "Majors"] {
        let answer = exchange(&mut s, &Request::DeleteSymbolSet { name: name.into() });
        assert!(lists(answer), "{name}: answered the lists");
    }

    let month = std::fs::read_dir(project.path().join(ACTIVITY_DIR))
        .expect("the activity journal")
        .map(|e| e.expect("entry").path())
        .find(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .expect("a month file");
    let raw = std::fs::read_to_string(month).expect("read");
    let verbs: Vec<String> = raw
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).expect("JSON"))
        .map(|line| line["target"]["verb"].as_str().expect("a verb").to_string())
        .collect();
    assert_eq!(verbs, ["SetSymbolSet", "DeleteSymbolSet"], "{raw}");
}
