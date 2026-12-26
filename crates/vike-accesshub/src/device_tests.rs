//! The registration's three steps without a network: what `start` refuses, a confirmation's every refusal, and the
//! token answered once. The real pass check and the tunnel it opens are `e2e_tests.rs`'s.

use vike_hub_protocol::access::{DeviceKey, registration_proof};
use vike_hub_protocol::pass::{Caller, DeviceClaim, Issuer, Pass, RefusalPass};

use super::*;

/// The door's clock in these tests.
const NOW: i64 = 1_765_400_000;

/// A pass check whose confirmation pass is `<sub>/<dev>/<user_code>/<jti>`, for `sub` under `basic`.
struct Confirms;

impl PassCheck for Confirms {
    fn has_keys(&self) -> bool {
        true
    }

    fn caller(&self, _: Option<&str>, _: &str) -> Option<Caller> {
        None
    }

    fn ws_pass(&self, _: &str) -> Result<Pass, RefusalPass> {
        Err(RefusalPass::Signature)
    }

    fn device_pass(&self, pass: &str) -> Result<Pass, RefusalPass> {
        let [sub, dev, user_code, jti] = pass.split('/').collect::<Vec<_>>()[..] else {
            return Err(RefusalPass::DeviceClaim);
        };
        Ok(Pass {
            caller: Caller { sub: sub.into(), tariff: Some("basic".into()) },
            jti: jti.into(),
            exp_s: NOW + 60,
            issuer: Issuer::Site,
            device: Some(DeviceClaim { dev: dev.into(), user_code: user_code.into() }),
        })
    }
}

/// Registrations sent to a test page, recorded under a fresh folder (kept alive by the caller).
fn registrations() -> (Registrations, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("a state root");
    let devices = vike_secrets::cloud_devices::devices_path(dir.path());
    (Registrations::new("https://site.example/device".into(), devices), dir)
}

/// A start request of `key` as `device`, signed at `at`.
fn start_body(key: &DeviceKey, device: &str, at: i64) -> Vec<u8> {
    serde_json::to_vec(&StartRequest {
        public_key: vike_utility::hex::hex_lower(&key.public_key()),
        device: device.into(),
        issued_at: at,
        proof: vike_utility::hex::hex_lower(&registration_proof(key, device, at)),
    })
    .unwrap()
}

/// The `error` word and description of a refused answer.
fn refused(answer: &Answer) -> (u16, String, String) {
    let body: Refused = serde_json::from_str(&answer.body).expect("a refusal body");
    (answer.status, body.error, body.error_description)
}

fn started(regs: &Registrations, key: &DeviceKey) -> StartAnswer {
    let answer = start(Some(regs), &start_body(key, "laptop", NOW), NOW);
    assert_eq!(answer.status, 200, "{}", answer.body);
    serde_json::from_str(&answer.body).expect("a start answer")
}

fn confirm_as(regs: &Registrations, replay: &ReplayLog, pass: &str) -> Answer {
    let body = serde_json::to_vec(&ConfirmRequest { pass: pass.into() }).unwrap();
    confirm(Some(regs), &Confirms, replay, &body, NOW)
}

fn token_of(regs: &Registrations, device_code: &str) -> Answer {
    token(
        Some(regs),
        &serde_json::to_vec(&TokenRequest { device_code: device_code.into() }).unwrap(),
    )
}

/// No page row, no registration: every route is `registration_off`, 404.
#[test]
fn a_door_with_no_page_registers_nothing() {
    let (key, _) = DeviceKey::generate().unwrap();
    for answer in [
        start(None, &start_body(&key, "laptop", NOW), NOW),
        token(None, b"{\"device_code\":\"x\"}"),
        confirm(None, &Confirms, &ReplayLog::default(), b"{\"pass\":\"x\"}", NOW),
    ] {
        let (status, word, _) = refused(&answer);
        assert_eq!((status, word.as_str()), (404, error::REGISTRATION_OFF));
    }
}

/// `start` takes a key only with its holder's fresh proof, a device name that is a name, and a body that is the request.
#[test]
fn start_takes_a_key_only_with_its_holders_fresh_proof() {
    let (regs, _dir) = registrations();
    let (key, _) = DeviceKey::generate().unwrap();
    let (other, _) = DeviceKey::generate().unwrap();
    let mut stolen: StartRequest =
        serde_json::from_slice(&start_body(&other, "laptop", NOW)).unwrap();
    stolen.public_key = vike_utility::hex::hex_lower(&key.public_key());
    let stale = start_body(&key, "laptop", NOW - REGISTRATION_PROOF_SKEW_S - 1);
    for (body, why) in [
        (serde_json::to_vec(&stolen).unwrap(), "does not verify"),
        (stale, "not signed now"),
        (start_body(&key, "Laptop!", NOW), "device name"),
        (b"{\"public_key\":\"00\"}".to_vec(), "missing field"),
        (b"{\"public_key\":\"x\",\"device\":\"d\",\"issued_at\":1,\"proof\":\"p\",\"role\":\"admin\"}".to_vec(), "unknown field"),
    ] {
        let (status, word, said) = refused(&start(Some(&regs), &body, NOW));
        assert_eq!((status, word.as_str()), (400, error::INVALID_REQUEST), "{why}: {said}");
        assert!(said.contains("accesshub.device.request") && said.contains(why), "{why}: {said}");
    }
    let answer = started(&regs, &key);
    assert_eq!(answer.verification_uri, "https://site.example/device");
    let expected = format!(
        "https://site.example/device?user_code={}&dev={}&device=laptop",
        answer.user_code,
        key.key_id()
    );
    assert_eq!(answer.verification_uri_complete, expected);
    let letters: String = answer.user_code.chars().filter(|c| *c != '-').collect();
    assert!(
        letters.len() == 8 && letters.bytes().all(|b| LETTERS.contains(&b)),
        "{}",
        answer.user_code
    );
    assert_eq!((answer.expires_in, answer.interval), (DEVICE_CODE_LIFE_S, POLL_INTERVAL_S));
}

/// **The whole of a registration, and each refusal a page can show**: before the confirmation the token is pending;
/// a wrong code, another key's pass and an expired code are refused by their own words; the confirmation records the
/// key for the pass's user and tariff; a second confirmation is refused; the token then answers once and is spent.
#[test]
fn a_registration_is_confirmed_once_and_answered_once() {
    let (regs, dir) = registrations();
    let replay = ReplayLog::default();
    let (key, _) = DeviceKey::generate().unwrap();
    let answer = started(&regs, &key);
    let dev = key.key_id();

    let (status, word, _) = refused(&token_of(&regs, &answer.device_code));
    assert_eq!((status, word.as_str()), (400, error::AUTHORIZATION_PENDING));
    let (_, word, _) = refused(&token_of(&regs, "not-a-code"));
    assert_eq!(word, error::INVALID_GRANT);

    let (status, word, _) = refused(&confirm_as(&regs, &replay, &format!("u1/{dev}/BCDF-BCDF/j1")));
    assert_eq!((status, word.as_str()), (400, error::INVALID_USER_CODE));
    let wrong_key = format!("u1/nk-0000000000000000/{}/j2", answer.user_code);
    let (_, word, _) = refused(&confirm_as(&regs, &replay, &wrong_key));
    assert_eq!(word, error::DEVICE_MISMATCH);
    let (status, word, said) = refused(&confirm_as(&regs, &replay, "no-claims"));
    assert_eq!((status, word.as_str()), (401, error::INVALID_PASS));
    assert!(said.contains("accesshub.pass.device_claim"), "{said}");

    // Typed in lower case and without its dash, the code is the same code.
    let typed = answer.user_code.replace('-', "").to_lowercase();
    let confirmed = confirm_as(&regs, &replay, &format!("u1/{dev}/{typed}/j3"));
    assert_eq!(confirmed.status, 200, "{}", confirmed.body);
    let registered: Registered = serde_json::from_str(&confirmed.body).unwrap();
    assert_eq!((registered.sub.as_str(), registered.tariff.as_deref()), ("u1", Some("basic")));
    assert_eq!(registered.expires_at, NOW + REGISTRATION_DAYS * 24 * 3600);
    let row = vike_secrets::cloud_devices::find(&regs.devices, &dev).unwrap().expect("recorded");
    assert_eq!((row.sub.as_str(), row.public_key.as_slice()), ("u1", &key.public_key()[..]));
    assert!(dir.path().join("accesshub").join("devices.db").exists());

    let (status, word, _) = refused(&confirm_as(&regs, &replay, &format!("u2/{dev}/{typed}/j4")));
    assert_eq!((status, word.as_str()), (409, error::ALREADY_CONFIRMED));
    let replayed = confirm_as(&regs, &replay, &format!("u1/{dev}/{typed}/j3"));
    assert!(refused(&replayed).2.contains("accesshub.pass.replayed"), "a pass is taken once");

    let given = token_of(&regs, &answer.device_code);
    assert_eq!(given.status, 200, "{}", given.body);
    assert_eq!(serde_json::from_str::<Registered>(&given.body).unwrap(), registered);
    let (_, word, _) = refused(&token_of(&regs, &answer.device_code));
    assert_eq!(word, error::INVALID_GRANT, "the code is spent once answered");
}

/// **A revoked key is never registered again**: a key revoked while its renewal's code waited is refused at the
/// confirmation by its own words and its row stays revoked; its next start is refused the same, so the PC hears it.
#[test]
fn a_revoked_key_is_never_registered_again() {
    let (regs, _dir) = registrations();
    let replay = ReplayLog::default();
    let (key, _) = DeviceKey::generate().unwrap();
    let dev = key.key_id();
    let first = started(&regs, &key);
    let confirmed = confirm_as(&regs, &replay, &format!("u1/{dev}/{}/j1", first.user_code));
    assert_eq!(confirmed.status, 200, "{}", confirmed.body);

    let renewal = started(&regs, &key);
    let revoked = vike_secrets::cloud_devices::revoke(&regs.devices, &dev).unwrap();
    assert!(revoked, "the owner revokes it");
    let (status, word, said) =
        refused(&confirm_as(&regs, &replay, &format!("u1/{dev}/{}/j2", renewal.user_code)));
    assert_eq!((status, word.as_str()), (400, error::INVALID_REQUEST));
    assert!(said.contains("accesshub.device.revoked") && said.contains(&dev), "{said}");
    let row = find(&regs.devices, &dev).unwrap().expect("the row stays");
    assert!(row.revoked, "and stays revoked");

    let (status, _, said) = refused(&start(Some(&regs), &start_body(&key, "laptop", NOW), NOW));
    assert_eq!(status, 400);
    assert!(said.contains("accesshub.device.revoked"), "{said}");
}

/// A code past its life is refused at the confirmation and at the token, and a second start of one key replaces its
/// first.
#[test]
fn an_expired_code_is_refused_and_a_new_start_replaces_the_old() {
    let (regs, _dir) = registrations();
    let replay = ReplayLog::default();
    let (key, _) = DeviceKey::generate().unwrap();
    let first = started(&regs, &key);
    let second = started(&regs, &key);
    let (_, word, _) = refused(&token_of(&regs, &first.device_code));
    assert_eq!(word, error::INVALID_GRANT, "replaced by the second start");

    lock(&regs.waiting)[0].until = Instant::now() - Duration::from_secs(1);
    let pass = format!("u1/{}/{}/j1", key.key_id(), second.user_code);
    let (status, word, _) = refused(&confirm_as(&regs, &replay, &pass));
    assert_eq!((status, word.as_str()), (400, error::EXPIRED_TOKEN));

    let third = started(&regs, &key);
    lock(&regs.waiting)[0].until = Instant::now() - Duration::from_secs(1);
    let (_, word, _) = refused(&token_of(&regs, &third.device_code));
    assert_eq!(word, error::EXPIRED_TOKEN);
}
