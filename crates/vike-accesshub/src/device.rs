//! **`/v1/device/*`: a PC's device key registered through the browser** (the research-cloud plan's row 11.3; the flow
//! and its JSON are `vike_hub_protocol::device`'s module doc).
//!
//! - `start`: the PC's public key, its device name and its proof of holding the private half
//!   (`vike_hub_protocol::access::registration_proof_verifies`, signed within
//!   `vike_hub_protocol::access::REGISTRATION_PROOF_SKEW_S` of the door's clock), so nobody registers a key they do not
//!   hold. Answered a secret `device_code` (256 random bits) and a `user_code` of eight letters from twenty consonants
//!   (RFC 8628 section 6.1's alphabet), and the site's page (`config.accesshub_device_page`) plain and with the code,
//!   the key's id and the device in its query. At most [`MAX_WAITING`] wait at once, each [`DEVICE_CODE_LIFE_S`];
//!   a second start of one key replaces its first. A key revoked at this door is refused here, so the PC hears it.
//! - `confirm`: the page's pass (`crate::pass::PassCheck::device_pass`, single use like `/v1/ws`'s) names the user,
//!   the key (`dev`) and the code (`user_code`). The key must be the one the code registers: another key is answered
//!   as a code no registration waits under, so the answer tells a code's guesser nothing. The door then records the
//!   key for the pass's user and tariff for `vike_hub_protocol::device::REGISTRATION_DAYS` in its own file
//!   (`vike_secrets::cloud_devices`), the one place a tunnel's handshake reads. A revoked key is never recorded again
//!   (`RefusalDevice::Revoked`): its PC makes a new key.
//! - `token`: the PC asks until the code is confirmed (once answered, the code is spent), expired or unknown.
//!
//! Every refusal is `crate::refusals::RefusalDevice`'s line under RFC 6749's `error` word. Pending registrations live
//! in memory: a restart of the door forgets them, and the PC starts again.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use vike_hub_protocol::access::{
    REGISTRATION_PROOF_SKEW_S, registration_proof_verifies, valid_name,
};
use vike_hub_protocol::auth::key_fingerprint;
use vike_hub_protocol::device::{
    ConfirmRequest, DEVICE_CODE_LIFE_S, POLL_INTERVAL_S, REGISTRATION_DAYS, Refused, Registered,
    StartAnswer, StartRequest, TokenRequest, error,
};
use vike_hub_protocol::pass::ReplayLog;
use vike_secrets::cloud_devices::{CloudDevice, Recorded, find, record};
use vike_utility::mutex::lock;

use crate::pass::PassCheck;
use crate::refusals::RefusalDevice;

/// The most registrations waiting to be confirmed at once.
pub(crate) const MAX_WAITING: usize = 1024;
/// RFC 8628 section 6.1's alphabet: no vowel (no word spelled by chance), no letter that reads as a digit.
const LETTERS: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";

/// The door's registrations: the site's page, the file it records into and those waiting.
pub(crate) struct Registrations {
    page: String,
    devices: PathBuf,
    waiting: Mutex<Vec<Waiting>>,
}

/// One registration waiting to be confirmed, or confirmed and not yet asked for.
struct Waiting {
    device_code: String,
    user_code: String,
    key_id: String,
    public_key: [u8; 32],
    device: String,
    until: Instant,
    confirmed: Option<Registered>,
}

/// A device route's answer: its status and its JSON body.
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) body: String,
}

impl Answer {
    fn ok(body: &impl Serialize) -> Answer {
        Answer { status: 200, body: serde_json::to_string(body).unwrap_or_default() }
    }
}

impl From<RefusalDevice> for Answer {
    fn from(refusal: RefusalDevice) -> Answer {
        let (status, word) = match &refusal {
            RefusalDevice::Off => (404, error::REGISTRATION_OFF),
            RefusalDevice::Request { .. } => (400, error::INVALID_REQUEST),
            RefusalDevice::Busy { .. } => (503, error::TEMPORARILY_UNAVAILABLE),
            RefusalDevice::Pending => (400, error::AUTHORIZATION_PENDING),
            RefusalDevice::Expired => (400, error::EXPIRED_TOKEN),
            RefusalDevice::UnknownDeviceCode => (400, error::INVALID_GRANT),
            RefusalDevice::Pass { .. } => (401, error::INVALID_PASS),
            RefusalDevice::UnknownUserCode => (400, error::INVALID_USER_CODE),
            RefusalDevice::DeviceMismatch => (400, error::DEVICE_MISMATCH),
            RefusalDevice::AlreadyConfirmed => (409, error::ALREADY_CONFIRMED),
            RefusalDevice::Revoked { .. } => (400, error::INVALID_REQUEST),
            RefusalDevice::Record { .. } => (500, error::SERVER_ERROR),
        };
        let body = Refused { error: word.to_string(), error_description: refusal.rendered() };
        Answer { status, body: serde_json::to_string(&body).unwrap_or_default() }
    }
}

impl Registrations {
    /// Registrations sent to `page` (`config.accesshub_device_page`), recorded in `devices`
    /// (`vike_secrets::cloud_devices::devices_path`).
    pub(crate) fn new(page: String, devices: PathBuf) -> Registrations {
        Registrations { page, devices, waiting: Mutex::default() }
    }
}

/// `body` read as `T`, or the refusal naming why not.
fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, RefusalDevice> {
    serde_json::from_slice(body).map_err(|e| RefusalDevice::Request { why: e.to_string() })
}

/// `text`'s bytes when it is lower-case hex of `n` bytes.
fn unhex(text: &str, n: usize) -> Option<Vec<u8>> {
    let hex = text.len() == 2 * n
        && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    hex.then(|| {
        (0..n).filter_map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()).collect()
    })
}

/// `n` bytes from the OS generator.
fn random(n: usize) -> Option<Vec<u8>> {
    let mut bytes = vec![0u8; n];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes).ok()?;
    Some(bytes)
}

/// A fresh user code, `XXXX-XXXX` of [`LETTERS`]: each letter from one byte below 240, so all twenty are equally
/// likely.
fn user_code() -> Option<String> {
    let mut letters = Vec::with_capacity(8);
    while letters.len() < 8 {
        for byte in random(16)? {
            if byte < 240 && letters.len() < 8 {
                letters.push(LETTERS[usize::from(byte % 20)]);
            }
        }
    }
    let (head, tail) = letters.split_at(4);
    Some(format!("{}-{}", String::from_utf8_lossy(head), String::from_utf8_lossy(tail)))
}

/// A code as typed or signed, compared as its letters alone, upper case.
fn canonical(code: &str) -> String {
    code.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect()
}

/// **`POST /v1/device/start`** at `now_s`.
pub(crate) fn start(registrations: Option<&Registrations>, body: &[u8], now_s: i64) -> Answer {
    started(registrations, body, now_s).map_or_else(Answer::from, |answer| Answer::ok(&answer))
}

fn started(
    registrations: Option<&Registrations>,
    body: &[u8],
    now_s: i64,
) -> Result<StartAnswer, RefusalDevice> {
    let registrations = registrations.ok_or(RefusalDevice::Off)?;
    let asked: StartRequest = read(body)?;
    let refused = |why: &str| RefusalDevice::Request { why: why.to_string() };
    let public_key: [u8; 32] = unhex(&asked.public_key, 32)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| refused("public_key is not 64 lower-case hex characters"))?;
    if !valid_name(&asked.device) {
        return Err(refused(
            "the device name is not a lower-case letter or digit then up to 31 of a-z, 0-9, _ and -",
        ));
    }
    if (asked.issued_at - now_s).abs() > REGISTRATION_PROOF_SKEW_S {
        return Err(refused("the proof was not signed now: check this computer's clock"));
    }
    let proof = unhex(&asked.proof, 64)
        .ok_or_else(|| refused("proof is not 128 lower-case hex characters"))?;
    if !registration_proof_verifies(&public_key, &asked.device, asked.issued_at, &proof) {
        return Err(refused("the proof does not verify under the key"));
    }
    let key_id = key_fingerprint(&public_key);
    let row = find(&registrations.devices, &key_id).map_err(|why| RefusalDevice::Record { why })?;
    if row.is_some_and(|row| row.revoked) {
        return Err(RefusalDevice::Revoked { key_id });
    }
    let now = Instant::now();
    let mut waiting = lock(&registrations.waiting);
    waiting.retain(|w| w.until > now && w.key_id != key_id);
    if waiting.len() >= MAX_WAITING {
        return Err(RefusalDevice::Busy { most: MAX_WAITING });
    }
    let no_random = || RefusalDevice::Record { why: "the OS random generator failed".to_string() };
    let device_code = vike_utility::hex::hex_lower(&random(32).ok_or_else(no_random)?);
    let user_code = user_code().ok_or_else(no_random)?;
    let page = &registrations.page;
    let complete = format!("{page}?user_code={user_code}&dev={key_id}&device={}", asked.device);
    waiting.push(Waiting {
        device_code: device_code.clone(),
        user_code: user_code.clone(),
        key_id,
        public_key,
        device: asked.device,
        until: now + Duration::from_secs(DEVICE_CODE_LIFE_S),
        confirmed: None,
    });
    Ok(StartAnswer {
        device_code,
        user_code,
        verification_uri: page.clone(),
        verification_uri_complete: complete,
        expires_in: DEVICE_CODE_LIFE_S,
        interval: POLL_INTERVAL_S,
    })
}

/// **`POST /v1/device/token`**: the registration once confirmed (the code spent), else why not.
pub(crate) fn token(registrations: Option<&Registrations>, body: &[u8]) -> Answer {
    tokened(registrations, body).map_or_else(Answer::from, |registered| Answer::ok(&registered))
}

fn tokened(
    registrations: Option<&Registrations>,
    body: &[u8],
) -> Result<Registered, RefusalDevice> {
    let registrations = registrations.ok_or(RefusalDevice::Off)?;
    let asked: TokenRequest = read(body)?;
    let mut waiting = lock(&registrations.waiting);
    let at = waiting
        .iter()
        .position(|w| w.device_code == asked.device_code)
        .ok_or(RefusalDevice::UnknownDeviceCode)?;
    if waiting[at].until <= Instant::now() {
        waiting.remove(at);
        return Err(RefusalDevice::Expired);
    }
    if waiting[at].confirmed.is_none() {
        return Err(RefusalDevice::Pending);
    }
    waiting.remove(at).confirmed.ok_or(RefusalDevice::Pending)
}

/// **`POST /v1/device/confirm`** at `now_s`: the page's pass checked by `pass`, taken once in `replay`, then the key
/// recorded for its user.
pub(crate) fn confirm(
    registrations: Option<&Registrations>,
    pass: &dyn PassCheck,
    replay: &ReplayLog,
    body: &[u8],
    now_s: i64,
) -> Answer {
    confirmed(registrations, pass, replay, body, now_s)
        .map_or_else(Answer::from, |registered| Answer::ok(&registered))
}

fn confirmed(
    registrations: Option<&Registrations>,
    pass: &dyn PassCheck,
    replay: &ReplayLog,
    body: &[u8],
    now_s: i64,
) -> Result<Registered, RefusalDevice> {
    let registrations = registrations.ok_or(RefusalDevice::Off)?;
    let asked: ConfirmRequest = read(body)?;
    let refused = |e: vike_hub_protocol::pass::RefusalPass| RefusalDevice::Pass {
        id: e.id().word().to_string(),
    };
    let admitted = pass.device_pass(&asked.pass).map_err(refused)?;
    replay.admit(&admitted, now_s).map_err(refused)?;
    let claim =
        admitted.device.ok_or(RefusalDevice::Pass { id: "accesshub.pass.device_claim".into() })?;
    let mut waiting = lock(&registrations.waiting);
    let code = canonical(&claim.user_code);
    let at = waiting
        .iter()
        .position(|w| canonical(&w.user_code) == code)
        .ok_or(RefusalDevice::UnknownUserCode)?;
    if waiting[at].until <= Instant::now() {
        waiting.remove(at);
        return Err(RefusalDevice::Expired);
    }
    let found = &mut waiting[at];
    if found.key_id != claim.dev {
        return Err(RefusalDevice::DeviceMismatch);
    }
    if found.confirmed.is_some() {
        return Err(RefusalDevice::AlreadyConfirmed);
    }
    let expires_at = now_s + REGISTRATION_DAYS * 24 * 3600;
    let caller = admitted.caller;
    let row = CloudDevice {
        key_id: found.key_id.clone(),
        public_key: found.public_key.to_vec(),
        device: found.device.clone(),
        sub: caller.sub.clone(),
        tariff: caller.tariff.clone(),
        expires_ms: expires_at.saturating_mul(1000),
        revoked: false,
    };
    match record(&registrations.devices, &row).map_err(|why| RefusalDevice::Record { why })? {
        Recorded::Written => {}
        Recorded::Revoked => return Err(RefusalDevice::Revoked { key_id: row.key_id }),
    }
    let registered = Registered {
        key_id: row.key_id,
        device: row.device,
        sub: caller.sub,
        tariff: caller.tariff,
        expires_at,
    };
    tracing::info!(key_id = %registered.key_id, sub = %registered.sub, "accesshub: a device was registered");
    found.confirmed = Some(registered.clone());
    Ok(registered)
}

#[cfg(test)]
#[path = "device_tests.rs"]
mod tests;
