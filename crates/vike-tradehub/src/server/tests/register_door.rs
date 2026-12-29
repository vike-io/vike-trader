//! The invitation's registration door (decision 0288 item 7.3) over a real store: a loopback peer with the secret is
//! granted ONE row once, and every other case is `invitation refused` with nothing spent. The door's transaction is
//! the gatewayhub's (row 1.3), so each test runs a real one over the same store (`super::key_gateway`); a gatewayhub
//! that does not answer refuses the guest and writes nothing.

use std::net::SocketAddr;

use super::register::{INVITATION_REFUSED, register};
use super::{down_gateway, key_gateway};
use vike_hub_protocol::access::{DeviceKey, invite_auth_secret, invite_proof};
use vike_hub_protocol::handshake::Registration;
use vike_tradehub_client::proto::NODE_PROTO_VERSION;

const NONCE: [u8; 32] = [3u8; 32];
const INVITE: &str = "0a1b2c3d";
const SSH_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBeY8sZr3o6R0x8T1v9Kc2QmN4yXh7pJwLfGd5uVbE0a";

fn loopback() -> Option<SocketAddr> {
    Some("127.0.0.1:50000".parse().unwrap())
}

/// Plant one `observe` invitation `id` for `alice` whose secret is `s3cret`, alive until `expires_ms`.
fn invite(dir: &std::path::Path, id: &str, expires_ms: i64) {
    let added = vike_secrets::access::add_access_invite(
        dir,
        id,
        "alice",
        "observe",
        &invite_auth_secret("s3cret"),
        expires_ms,
    )
    .expect("the invitation is written");
    assert!(added);
}

/// A store holding the invitation [`INVITE`], alive until `expires_ms`.
fn store_with_invite(expires_ms: i64) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    vike_secrets::create_store(Some(dir.path().to_str().expect("utf-8 temp path")))
        .expect("an empty settings database");
    invite(dir.path(), INVITE, expires_ms);
    dir
}

fn registration_of(id: &str, device: &str, key: &DeviceKey, secret: &str) -> Registration {
    Registration {
        invite: id.into(),
        proof: invite_proof(secret, &NONCE, NODE_PROTO_VERSION),
        device: device.into(),
        public_key: key.public_key().to_vec(),
        ssh_key: SSH_KEY.into(),
    }
}

fn registration(device: &str, key: &DeviceKey, secret: &str) -> Registration {
    registration_of(INVITE, device, key, secret)
}

#[test]
fn a_loopback_registration_with_the_secret_grants_one_row_and_only_once() {
    let dir = store_with_invite(i64::MAX);
    let (_gw, link) = key_gateway(dir.path());
    let (key, _) = DeviceKey::generate().unwrap();
    let granted = register(
        dir.path(),
        Some(&link),
        loopback(),
        registration("macbook", &key, "s3cret"),
        &NONCE,
        1_000,
    )
    .expect("granted");
    assert_eq!(
        (granted.person.as_str(), granted.device.as_str(), granted.role.as_str()),
        ("alice", "macbook", "reader")
    );
    assert_eq!(granted.key_id, key.key_id(), "the id is the door's, from the public bytes");
    let row = vike_secrets::access::find_access_key(dir.path(), &key.key_id())
        .expect("the store reads")
        .expect("the row is in");
    assert_eq!(
        (row.person.as_str(), row.device.as_str(), row.role.as_str()),
        ("alice", "macbook", "observe"),
        "the store keeps the stored word every list takes"
    );
    assert_eq!(row.public_key, key.public_key().to_vec());
    assert_eq!(row.revoked_ms, None);

    let (another, _) = DeviceKey::generate().unwrap();
    let again = register(
        dir.path(),
        Some(&link),
        loopback(),
        registration("laptop", &another, "s3cret"),
        &NONCE,
        1_001,
    );
    assert_eq!(again, Err(INVITATION_REFUSED), "an invitation registers ONE device");
    assert!(
        vike_secrets::access::find_access_key(dir.path(), &another.key_id()).unwrap().is_none()
    );

    // The grant is ONE `access` record in the change journal beside the store (decision 0288 item 5), written by
    // this door; the refusal is none.
    let changes = dir.path().join("state").join("changes");
    let records: Vec<serde_json::Value> = std::fs::read_dir(&changes)
        .expect("the change journal exists")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .flat_map(|p| {
            std::fs::read_to_string(p)
                .expect("read")
                .lines()
                .map(|l| serde_json::from_str(l).expect("one JSON object"))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(records.len(), 1, "{records:#?}");
    let target = &records[0]["target"];
    assert_eq!(records[0]["kind"], "access");
    assert_eq!(target["verb"], "register");
    assert_eq!(target["person"], "alice");
    assert_eq!(target["device"], "macbook");
    assert_eq!(target["role"], "reader");
    assert_eq!(target["key_id"], key.key_id().as_str());
    assert_eq!(records[0]["actor"]["origin"], "wire");
    assert_eq!(records[0]["actor"]["person"], "alice");
}

#[test]
fn every_other_registration_is_refused_and_spends_nothing() {
    const EXPIRED: &str = "0a1b2c3e";
    const SECOND: &str = "0a1b2c3f";
    let dir = store_with_invite(i64::MAX);
    invite(dir.path(), EXPIRED, 1);
    invite(dir.path(), SECOND, i64::MAX);
    let (_gw, link) = key_gateway(dir.path());
    let (key, _) = DeviceKey::generate().unwrap();
    let door =
        |peer, registration| register(dir.path(), Some(&link), peer, registration, &NONCE, 1);

    // Off loopback, or with no peer at all: the hub wire is plaintext, only the tunnel may carry it.
    for peer in [
        Some("<host>:50000".parse().unwrap()),
        Some("[::ffff:<host>]:1".parse().unwrap()),
        None,
    ] {
        assert_eq!(door(peer, registration("pc", &key, "s3cret")), Err(INVITATION_REFUSED));
    }
    // The shapes, checked here before the gatewayhub is asked.
    let shaped = |edit: fn(&mut Registration)| {
        let mut r = registration("pc", &key, "s3cret");
        edit(&mut r);
        r
    };
    for bad in [
        shaped(|r| r.device = "PC".into()),
        shaped(|r| r.device = "a b".into()),
        shaped(|r| r.ssh_key = format!("{SSH_KEY} guest@pc")),
        shaped(|r| r.ssh_key = format!("command=\"/bin/sh\" {SSH_KEY}")),
        shaped(|r| r.public_key.truncate(31)),
        shaped(|r| r.invite = "0A1B2C3D".into()),
        shaped(|r| r.invite = "zz".into()),
    ] {
        assert_eq!(door(loopback(), bad), Err(INVITATION_REFUSED));
    }
    // The gatewayhub's answers, each `invitation refused`: no such invitation, an expired one, the wrong secret.
    let unknown = registration_of("ffffffff", "pc", &key, "s3cret");
    assert_eq!(door(loopback(), unknown), Err(INVITATION_REFUSED));
    let expired = registration_of(EXPIRED, "pc", &key, "s3cret");
    assert_eq!(door(loopback(), expired), Err(INVITATION_REFUSED));
    assert_eq!(door(loopback(), registration("pc", &key, "wrong")), Err(INVITATION_REFUSED));
    // No link to the gatewayhub, or one that does not answer: refused, and nothing written here instead.
    let no_link =
        register(dir.path(), None, loopback(), registration("pc", &key, "s3cret"), &NONCE, 1);
    assert_eq!(no_link, Err(INVITATION_REFUSED));
    let down = down_gateway();
    let unanswered = register(
        dir.path(),
        Some(&down),
        loopback(),
        registration("pc", &key, "s3cret"),
        &NONCE,
        1,
    );
    assert_eq!(unanswered, Err(INVITATION_REFUSED));
    assert!(vike_secrets::access::find_access_key(dir.path(), &key.key_id()).unwrap().is_none());

    // None of it spent the invitation: with its secret, it still grants.
    assert!(door(loopback(), registration("pc", &key, "s3cret")).is_ok());
    // A second invitation of the same person cannot take a device a live row holds.
    let (other, _) = DeviceKey::generate().unwrap();
    let taken = registration_of(SECOND, "pc", &other, "s3cret");
    assert_eq!(door(loopback(), taken), Err(INVITATION_REFUSED));
    assert!(vike_secrets::access::find_access_key(dir.path(), &other.key_id()).unwrap().is_none());
}
