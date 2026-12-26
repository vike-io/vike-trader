//! **The key-material writes the tradehub forwards** (row 1.3): `Request::CredentialWrite` and
//! `Request::RegisterInvite` over the real server, on a trade daemon whose lane has a settings directory. Served under
//! `Scope::Trade` alone (a Read or Write connection, which is all the datahub's link holds, writes nothing), the name
//! asked again by the tradehub's own rule, the value in no `Debug` and no reply, and every registration outcome
//! answered as its own word.
#![cfg(feature = "trade")]

use std::path::Path;

use vike_gatewayhub::server::limits::ServerConfig;
use vike_gatewayhub::testkit::data::DataLaneScript;
use vike_gatewayhub::testkit::gateway::{LoopbackGateway, TradeKit, keys, trade_keys};
use vike_gatewayhub::testkit::raw_peer::Raw;
use vike_gatewayhub::testkit::rest::RestLaneScript;
use vike_gatewayhub::testkit::trade::TradeLaneScript;
use vike_gatewayhub_client::proto::{ActorWire, InviteOutcome, Request, Response};
use vike_gatewayhub_client::trade::rpc;
use vike_hub_protocol::access::{DeviceKey, invite_auth_secret, invite_proof};
use vike_hub_protocol::auth::Scope;
use vike_hub_protocol::call::HubCallError;
use vike_hub_protocol::handshake::Registration;
use vike_model::secret::Secret;

/// The value these tests send: no reply, refusal or `Debug` may contain it.
const VALUE: &str = "zzz-value-that-must-never-be-echoed-zzz";
const NONCE: [u8; 32] = [5u8; 32];
const VERSION: u32 = 12;
const SSH_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBeY8sZr3o6R0x8T1v9Kc2QmN4yXh7pJwLfGd5uVbE0a";

/// A temp project holding an empty settings database.
fn store() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a temp dir");
    vike_secrets::create_store(Some(dir.path().to_str().expect("utf-8 temp path")))
        .expect("an empty settings database");
    dir
}

/// A trade daemon whose key writes land under `dir` (`None`: it resolved no settings directory).
fn gateway(dir: Option<&Path>) -> LoopbackGateway {
    LoopbackGateway::start_trade_with(
        DataLaneScript::new(&[]),
        RestLaneScript::new(),
        TradeLaneScript::new(&["binance"]),
        ServerConfig::PRODUCTION,
        TradeKit { settings_dir: dir.map(Path::to_path_buf), ..TradeKit::default() },
    )
}

/// A name the tradehub's wire may set: a data-provider key.
fn provider_key() -> &'static str {
    vike_venues::credential_keys::DATA_PROVIDER_KEYS[0]
}

/// Whether the store under `dir` holds `name` live (a presence read: no value becomes a Rust value).
fn held(dir: &Path, name: &str) -> bool {
    vike_secrets::CredentialStore::open(
        Some(vike_secrets::StoreLocation::new(dir)),
        vike_secrets::CredentialScope::Full,
    )
    .present_names(&vike_secrets::CredentialKeyScope::of([name]))
    .expect("the store reads")
    .contains(name)
}

fn actor() -> ActorWire {
    ActorWire {
        peer: Some("127.0.0.1:50001".into()),
        scope: Some("admin".into()),
        key_id: Some("nk-0123456789abcdef".into()),
        person: Some("alice".into()),
        device: Some("macbook".into()),
    }
}

fn credential_write(key: &str) -> Request {
    Request::CredentialWrite { key: key.into(), value: Secret::new(VALUE.into()), actor: actor() }
}

fn register_invite(invite: &str, device: &str, key: &DeviceKey, secret: &str) -> Request {
    Request::RegisterInvite {
        invite: invite.into(),
        proof: invite_proof(secret, &NONCE, VERSION),
        nonce: NONCE,
        proto_version: VERSION,
        device: device.into(),
        public_key: key.public_key().to_vec(),
        key_id: key.key_id(),
        ssh_key: SSH_KEY.into(),
    }
}

/// **Only the Trade scope writes a key**: on a Read and on a Write connection (the datahub's link holds those, never
/// the Trade key) both verbs are refused before any store is touched; on the Trade connection the value lands, the
/// reply names the store and never the value, and the record names the person the request carried.
#[test]
fn both_key_writes_are_served_under_the_trade_scope_alone() {
    let dir = store();
    let gw = gateway(Some(dir.path()));
    let (device, _) = DeviceKey::generate().expect("a device key");
    let added = vike_secrets::access::add_access_invite(
        dir.path(),
        "0a1b2c3d",
        "alice",
        "observe",
        &invite_auth_secret("s3cret"),
        i64::MAX,
    )
    .expect("the invitation is written");
    assert!(added);

    for scope in [Scope::Read, Scope::Write] {
        for request in
            [credential_write(provider_key()), register_invite("0a1b2c3d", "pc", &device, "s3cret")]
        {
            let mut raw = Raw::open(gw.addr(), &keys(), scope);
            raw.send(&request);
            let answer = raw.recv::<Response>();
            assert!(
                matches!(answer, Response::Error(_) | Response::Refused(_)),
                "{scope:?} must be refused: {answer:?}"
            );
            assert!(!format!("{answer:?}").contains(VALUE), "{answer:?}");
        }
    }
    assert!(!held(dir.path(), provider_key()), "a Read/Write connection wrote a key");
    assert!(
        vike_secrets::access::find_access_key(dir.path(), &device.key_id()).unwrap().is_none(),
        "a Read/Write connection registered a device"
    );

    let mut raw = Raw::open(gw.addr(), &trade_keys(), Scope::Trade);
    raw.send(&credential_write(provider_key()));
    match raw.recv::<Response>() {
        Response::CredentialWritten { store } => {
            assert!(!store.contains(VALUE), "{store}");
        }
        other => panic!("the Trade scope writes the key: {other:?}"),
    }
    assert!(held(dir.path(), provider_key()));
    let changes = dir.path().join("state").join(vike_change_journal::CHANGES_SUBDIR);
    let ledger: String = std::fs::read_dir(&changes)
        .expect("the change journal exists")
        .map(|e| std::fs::read_to_string(e.expect("entry").path()).expect("a ledger file"))
        .collect();
    assert!(!ledger.contains(VALUE), "the record carried the value: {ledger}");
    let record: serde_json::Value = ledger
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).expect("one JSON object"))
        .find(|r| r["kind"] == vike_change_journal::KIND_CREDENTIAL_WRITE)
        .expect("the write is recorded");
    assert_eq!(record["actor"]["person"], "alice", "{record}");
    assert_eq!(record["actor"]["device"], "macbook", "{record}");
    assert_eq!(record["actor"]["key_id"], "nk-0123456789abcdef", "{record}");
}

/// **The name is asked again by the tradehub's rule, and the value is in no `Debug`**: a venue's credential name, a
/// near miss and an empty name are refused and nothing is written; a daemon that resolved no settings directory
/// refuses every key write; the frame's `Debug` prints the key and never the value.
#[test]
fn a_name_outside_the_settable_rule_is_refused_and_nothing_written() {
    let dir = store();
    let gw = gateway(Some(dir.path()));
    let link = gw.trade_link();
    let near_miss = format!("{}_HEDGE", provider_key());
    let venue_name = concat!("BINANCE", "_LIVE", "_API_KEY");
    for key in [near_miss.as_str(), venue_name, ""] {
        let err = rpc::credential_write(&link, key, Secret::new(VALUE.into()), actor())
            .expect_err("a name the wire may not set");
        assert!(matches!(err, HubCallError::Refused { .. }), "{err:?}");
        let text = err.to_string();
        assert!(text.contains("gatewayhub.key_write.name_not_settable"), "{text}");
        assert!(!text.contains(VALUE), "the refusal named the value: {text}");
        assert!(!held(dir.path(), key), "{key} was written");
    }
    let changes = dir.path().join("state").join(vike_change_journal::CHANGES_SUBDIR);
    assert!(!changes.exists(), "a refusal recorded something");

    let nowhere = gateway(None);
    let err = rpc::credential_write(
        &nowhere.trade_link(),
        provider_key(),
        Secret::new(VALUE.into()),
        actor(),
    )
    .expect_err("no settings directory, no key write");
    assert!(err.to_string().contains("gatewayhub.key_write.no_key_store"), "{err}");

    let rendered =
        format!("{:?} {:#?}", credential_write(provider_key()), credential_write(provider_key()));
    assert!(!rendered.contains(VALUE), "Debug printed the value: {rendered}");
    assert!(rendered.contains(provider_key()), "…and still names the key: {rendered}");
}

/// **Every registration outcome is answered as its own word**, and only `Registered` wrote anything: the grant, the
/// invitation used again, an unknown one, an expired one, the wrong secret, a device a live row holds; and a
/// malformed registration is refused before the store.
#[test]
fn every_registration_outcome_is_answered_as_its_own_word() {
    let dir = store();
    let gw = gateway(Some(dir.path()));
    let link = gw.trade_link();
    for (id, expires_ms) in [("0a1b2c3d", i64::MAX), ("0a1b2c3e", 1), ("0a1b2c3f", i64::MAX)] {
        let secret = invite_auth_secret("s3cret");
        let added = vike_secrets::access::add_access_invite(
            dir.path(),
            id,
            "alice",
            "observe",
            &secret,
            expires_ms,
        )
        .expect("the invitation is written");
        assert!(added);
    }
    let (first, _) = DeviceKey::generate().expect("a device key");
    let (second, _) = DeviceKey::generate().expect("a device key");
    let register = |invite: &str, device: &str, key: &DeviceKey, secret: &str| {
        let registration = Registration {
            invite: invite.into(),
            proof: invite_proof(secret, &NONCE, VERSION),
            device: device.into(),
            public_key: key.public_key().to_vec(),
            ssh_key: SSH_KEY.into(),
        };
        rpc::register_invite(&link, registration, &NONCE, VERSION, &key.key_id())
    };

    assert_eq!(register("ffffffff", "pc", &first, "s3cret").ok(), Some(InviteOutcome::Unknown));
    assert_eq!(register("0a1b2c3e", "pc", &first, "s3cret").ok(), Some(InviteOutcome::Expired));
    assert_eq!(register("0a1b2c3d", "pc", &first, "wrong").ok(), Some(InviteOutcome::WrongProof));
    assert!(vike_secrets::access::find_access_key(dir.path(), &first.key_id()).unwrap().is_none());

    let granted = register("0a1b2c3d", "pc", &first, "s3cret").expect("answered");
    assert_eq!(
        granted,
        InviteOutcome::Registered { person: "alice".into(), role: "observe".into() }
    );
    let row = vike_secrets::access::find_access_key(dir.path(), &first.key_id())
        .expect("the store reads")
        .expect("the row is in");
    assert_eq!((row.person.as_str(), row.device.as_str()), ("alice", "pc"));
    assert_eq!(
        register("0a1b2c3d", "laptop", &second, "s3cret").ok(),
        Some(InviteOutcome::AlreadyRegistered)
    );
    assert_eq!(
        register("0a1b2c3f", "pc", &second, "s3cret").ok(),
        Some(InviteOutcome::DeviceTaken)
    );
    assert!(vike_secrets::access::find_access_key(dir.path(), &second.key_id()).unwrap().is_none());

    // A registration whose key id is not its public key's is refused before the store, by name.
    let lying = Registration {
        invite: "0a1b2c3f".into(),
        proof: invite_proof("s3cret", &NONCE, VERSION),
        device: "laptop".into(),
        public_key: second.public_key().to_vec(),
        ssh_key: SSH_KEY.into(),
    };
    let err = rpc::register_invite(&link, lying, &NONCE, VERSION, &first.key_id())
        .expect_err("a key id that is not the key's");
    assert!(err.to_string().contains("gatewayhub.key_write.registration_malformed"), "{err}");
    assert!(vike_secrets::access::find_access_key(dir.path(), &second.key_id()).unwrap().is_none());
}
