//! The pass's rules, one test per refusal id, plus the seams the door calls (the module doc).

use ring::signature::{Ed25519KeyPair, KeyPair as _};

use super::*;
use crate::access::LOCAL_USER_ID;

/// The door's clock in every test: a fixed instant, so nothing here reads a clock.
const NOW: i64 = 1_765_400_000;
/// The door's public URL, its passes' audience.
const AUD: &str = "https://door.example.org";
/// The site key's id.
const SITE_KID: &str = "site-1";
/// The local key's id.
const LOCAL_KID: &str = "local-1";

/// A TEST key pair from a fixed seed.
fn pair(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).expect("a seed is a key")
}

fn key(kid: &str, issuer: Issuer, pair: &Ed25519KeyPair) -> PassKey {
    let mut public_key = [0u8; 32];
    public_key.copy_from_slice(pair.public_key().as_ref());
    PassKey { kid: kid.to_string(), issuer, public_key }
}

/// A door with one site key (seed 1) and one local key (seed 2).
fn door() -> Judge {
    Judge::new(
        vec![key(SITE_KID, Issuer::Site, &pair(1)), key(LOCAL_KID, Issuer::Local, &pair(2))],
        Some(AUD.to_string()),
    )
}

/// A site's claims for `sub`, issued now, living an hour.
fn claims(sub: &str) -> Value {
    json!({ "iss": "https://site.example.org", "aud": AUD, "sub": sub, "tariff": "pro",
            "iat": NOW, "exp": NOW + 3600, "jti": "j-1" })
}

/// `header` and `claims` (JSON text) signed by `pair`: `b64(header).b64(claims).b64(signature)`.
fn signed(pair: &Ed25519KeyPair, header: &str, claims: &str) -> String {
    let unsigned = format!("{}.{}", URL_SAFE_NO_PAD.encode(header), URL_SAFE_NO_PAD.encode(claims));
    let signature = pair.sign(unsigned.as_bytes());
    format!("{unsigned}.{}", URL_SAFE_NO_PAD.encode(signature.as_ref()))
}

/// `claims` under `header`, signed by `pair`.
fn pass_with(pair: &Ed25519KeyPair, header: &Value, claims: &Value) -> String {
    signed(pair, &header.to_string(), &claims.to_string())
}

/// `claims` signed by the site key.
fn site(claims: &Value) -> String {
    pass_with(&pair(1), &json!({ "alg": "EdDSA", "kid": SITE_KID, "typ": "JWT" }), claims)
}

/// `claims` signed by the local key.
fn local(claims: &Value) -> String {
    pass_with(&pair(2), &json!({ "alg": "EdDSA", "kid": LOCAL_KID }), claims)
}

/// `claims` with `field` set to `value`.
fn with(mut claims: Value, field: &str, value: Value) -> Value {
    claims[field] = value;
    claims
}

fn refused(pass: &str, route: Route) -> RefusalPassId {
    door().check(pass, route, NOW).expect_err("refused").id()
}

#[test]
fn a_valid_pass_names_its_user_and_tariff_and_the_tariff_reaches_the_quota_seam() {
    let pass = door().check(&site(&claims("u42")), Route::Mcp, NOW).expect("a valid pass");
    assert_eq!(pass.caller, Caller { sub: "u42".into(), tariff: Some("pro".into()) });
    assert_eq!((pass.jti.as_str(), pass.exp_s, pass.issuer), ("j-1", NOW + 3600, Issuer::Site));
    // What row 10.4's `HubKeys::acting_for(user, tariff)` carries to the backtesthub's `with_tariff` (row 4.6).
    assert_eq!(pass.caller.acting_for(), ("u42", Some("pro")));
    let no_tariff = with(claims("u43"), "tariff", Value::Null);
    let pass = door().check(&site(&no_tariff), Route::Mcp, NOW).expect("no tariff");
    assert_eq!(pass.caller.acting_for(), ("u43", None), "no tariff: no quota");
}

/// The site's own library (PyJWT 2.15.1 with `cryptography`, `jwt.encode(payload, key, algorithm="EdDSA",
/// headers={"kid": "site-2026"})`) signed this pass with the TEST key of seed `0, 1, …, 31`: the door reads what the
/// site writes, byte for byte, header order and `typ` included.
#[test]
fn a_pass_signed_by_pyjwt_passes() {
    const PYJWT_PUBLIC: &str = "A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg";
    const PYJWT_PASS: &str = "eyJhbGciOiJFZERTQSIsImtpZCI6InNpdGUtMjAyNiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJodHRwczovL3NpdGUuZXhhbXBsZS5vcmciLCJhdWQiOiJodHRwczovL2Rvb3IuZXhhbXBsZS5vcmciLCJzdWIiOiJ1NDIiLCJ0YXJpZmYiOiJwcm8iLCJpYXQiOjE3NjU0MDAwMDAsImV4cCI6MTc2NTQwMzYwMCwianRpIjoiNGYxYzJiN2UtMGQxYS00YTViLTljM2UtMTExMTIyMjIzMzMzIn0.34SX-SKHwzvkrybrXiaJ1ybjzpIXI-CHMUnP8dnNcwr75pJMiYKyhIXDWKiryrDXGTwRejfmFp-I8J0_ql55Cg";
    let keys = parse_pass_issuers(&format!("site-2026:site:{PYJWT_PUBLIC}")).expect("the row");
    let pass = Judge::new(keys, Some(AUD.into()))
        .check(PYJWT_PASS, Route::Mcp, NOW + 10)
        .expect("PyJWT's pass passes");
    assert_eq!(pass.caller, Caller { sub: "u42".into(), tariff: Some("pro".into()) });
    assert_eq!(pass.jti, "4f1c2b7e-0d1a-4a5b-9c3e-111122223333");
}

#[test]
fn another_alg_and_alg_none_are_refused() {
    for alg in ["HS256", "none", "RS256"] {
        let pass = pass_with(&pair(1), &json!({ "alg": alg, "kid": SITE_KID }), &claims("u42"));
        assert_eq!(refused(&pass, Route::Mcp), RefusalPassId::Alg, "{alg}");
    }
    // `alg: none` with no signature at all is refused before any key is looked at.
    let unsigned = format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(r#"{"alg":"none","kid":"site-1"}"#),
        URL_SAFE_NO_PAD.encode(claims("u42").to_string())
    );
    assert_eq!(refused(&unsigned, Route::Mcp), RefusalPassId::Alg);
}

#[test]
fn a_header_field_beyond_alg_kid_and_typ_is_refused() {
    for field in ["jku", "jwk", "x5u", "crit"] {
        let header = with(
            json!({ "alg": "EdDSA", "kid": SITE_KID }),
            field,
            json!("https://evil.example.org/k"),
        );
        let e = door().check(&pass_with(&pair(1), &header, &claims("u42")), Route::Mcp, NOW);
        assert_eq!(e, Err(RefusalPass::HeaderField { field: field.to_string() }), "{field}");
    }
}

/// Lock 1 of the seven that hold the door at `backtester`: a pass has no role field, and an unknown field is refused.
#[test]
fn a_role_or_any_unknown_claim_is_refused() {
    for (field, value) in
        [("role", json!("admin")), ("scope", json!("trade")), ("roles", json!(["admin"]))]
    {
        let e = door().check(&site(&with(claims("u42"), field, value)), Route::Mcp, NOW);
        assert_eq!(e, Err(RefusalPass::UnknownField { field: field.to_string() }), "{field}");
    }
}

#[test]
fn an_unknown_key_and_a_wrong_key_are_refused() {
    let header = json!({ "alg": "EdDSA", "kid": "nobody" });
    assert_eq!(
        refused(&pass_with(&pair(1), &header, &claims("u42")), Route::Mcp),
        RefusalPassId::UnknownKey
    );
    // Signed by another key under the site key's id.
    let forged = pass_with(&pair(9), &json!({ "alg": "EdDSA", "kid": SITE_KID }), &claims("u42"));
    assert_eq!(refused(&forged, Route::Mcp), RefusalPassId::Signature);
}

#[test]
fn a_tampered_signature_or_body_is_refused() {
    let pass = site(&claims("u42"));
    let (unsigned, sig) = pass.rsplit_once('.').expect("three parts");
    let mut bad = URL_SAFE_NO_PAD.decode(sig).expect("b64");
    bad[0] ^= 1;
    let tampered = format!("{unsigned}.{}", URL_SAFE_NO_PAD.encode(bad));
    assert_eq!(refused(&tampered, Route::Mcp), RefusalPassId::Signature);
    // The body swapped for another user's under the same signature.
    let (head, rest) = pass.split_once('.').expect("parts");
    let (_, sig) = rest.split_once('.').expect("parts");
    let swapped = format!("{head}.{}.{sig}", URL_SAFE_NO_PAD.encode(claims("u43").to_string()));
    assert_eq!(refused(&swapped, Route::Mcp), RefusalPassId::Signature);
}

#[test]
fn another_audience_or_no_audience_is_refused() {
    let other = with(claims("u42"), "aud", json!("https://other.example.org"));
    assert_eq!(refused(&site(&other), Route::Mcp), RefusalPassId::Audience);
    let keys = vec![key(SITE_KID, Issuer::Site, &pair(1))];
    let e = Judge::new(keys, None).check(&site(&claims("u42")), Route::Mcp, NOW);
    assert_eq!(e, Err(RefusalPass::Audience), "a door with no public URL admits no pass");
}

#[test]
fn the_clock_is_held_to_sixty_seconds_of_skew() {
    let at = |iat: i64, exp: i64| with(with(claims("u42"), "iat", json!(iat)), "exp", json!(exp));
    let check = |c: &Value| door().check(&site(c), Route::Mcp, NOW).map(|_| ());
    assert_eq!(check(&at(NOW - 3600, NOW - 61)), Err(RefusalPass::Expired), "expired 61 s ago");
    assert_eq!(check(&at(NOW - 3600, NOW - 59)), Ok(()), "59 s is skew");
    assert_eq!(check(&at(NOW + 61, NOW + 600)), Err(RefusalPass::FromFuture), "issued 61 s ahead");
    assert_eq!(check(&at(NOW + 59, NOW + 600)), Ok(()), "59 s ahead is skew");
    let nbf = with(claims("u42"), "nbf", json!(NOW + 61));
    assert_eq!(check(&nbf), Err(RefusalPass::NotYet));
    assert_eq!(
        check(&at(NOW, NOW)),
        Err(RefusalPass::Malformed { why: "its exp is not after its iat" })
    );
}

#[test]
fn a_life_beyond_its_key_and_route_is_refused() {
    let lives = |seconds: i64| with(claims("u42"), "exp", json!(NOW + seconds));
    let e = door().check(&site(&lives(3601)), Route::Mcp, NOW);
    assert_eq!(e, Err(RefusalPass::Lifetime { seconds: 3601, limit: SITE_MCP_LIFETIME_S }));
    assert_eq!(
        refused(&site(&lives(121)), Route::Ws),
        RefusalPassId::Lifetime,
        "a page's pass: 120 s"
    );
    assert!(door().check(&site(&lives(120)), Route::Ws, NOW).is_ok());
}

#[test]
fn a_subject_a_home_cannot_be_named_by_or_a_bad_tariff_is_refused() {
    let long = "u".repeat(65);
    for sub in ["u1/../local", "..", "a/b", "", "é", long.as_str()] {
        assert_eq!(refused(&site(&claims(sub)), Route::Mcp), RefusalPassId::Subject, "{sub:?}");
    }
    for tariff in ["Pro", "pro plan", "-pro", ""] {
        let c = with(claims("u42"), "tariff", json!(tariff));
        assert_eq!(refused(&site(&c), Route::Mcp), RefusalPassId::Tariff, "{tariff:?}");
    }
}

/// **No pass names the install's own user, and the door takes no local key's pass** (the owner's ruling of
/// 2026-12-13): `local`, and every other spelling of it (its home on a case-insensitive filesystem), is refused under a
/// site key; a local key, which signed for `local` alone, is refused whatever it names and on every route.
#[test]
fn no_pass_names_local_and_the_door_takes_no_local_keys_pass() {
    for spelled in [LOCAL_USER_ID, "Local", "LOCAL", "lOcAl"] {
        let c = with(claims(spelled), "tariff", Value::Null);
        assert_eq!(refused(&site(&c), Route::Mcp), RefusalPassId::SiteSignsLocal, "{spelled}");
        for route in [Route::Mcp, Route::Ws] {
            assert_eq!(refused(&local(&c), route), RefusalPassId::LocalSignsUser, "{spelled}");
        }
    }
    assert_eq!(refused(&local(&claims("u1")), Route::Mcp), RefusalPassId::LocalSignsUser);
    for user in ["locale", "local1", "u_local"] {
        assert!(door().check(&site(&claims(user)), Route::Mcp, NOW).is_ok(), "{user}");
    }
}

#[test]
fn a_single_use_pass_is_refused_the_second_time_and_a_full_log_says_not_now() {
    let log = ReplayLog::default();
    let pass = door()
        .check(&site(&with(claims("u42"), "exp", json!(NOW + 100))), Route::Ws, NOW)
        .expect("a page's pass");
    assert_eq!(log.admit(&pass, NOW), Ok(()));
    let again = log.admit(&pass, NOW).expect_err("replayed");
    assert_eq!(again.id(), RefusalPassId::Replayed);
    // Full of LIVE passes: not now; once they are spent, room again.
    let log = ReplayLog::default();
    for n in 0..REPLAY_LOG_MAX {
        let mut live = pass.clone();
        live.jti = n.to_string();
        log.admit(&live, NOW).expect("room");
    }
    let full = log.admit(&pass, NOW).expect_err("full");
    assert_eq!(full.id(), RefusalPassId::ReplayFull);
    assert_eq!(full.id().failure_outcome(), vike_utility::errors::FailureOutcome::NotNow);
    assert_eq!(log.admit(&pass, NOW + 100 + CLOCK_SKEW_S), Ok(()), "the spent ones are dropped");
}

#[test]
fn a_pass_over_two_kib_or_not_three_parts_is_refused_unparsed() {
    let long = "a".repeat(MAX_PASS_BYTES + 1);
    assert_eq!(
        door().check(&long, Route::Mcp, NOW),
        Err(RefusalPass::TooLong { bytes: MAX_PASS_BYTES + 1 })
    );
    for bad in ["", "a.b", "a.b.c.d", "!!.!!.!!"] {
        assert_eq!(refused(bad, Route::Mcp), RefusalPassId::Malformed, "{bad:?}");
    }
}

#[test]
fn a_logged_path_never_holds_a_pass() {
    let pass = local(&with(claims("local"), "tariff", Value::Null));
    for path in [format!("/mcp/{pass}"), format!("/mcp/{pass}?a=b"), format!("/mcp/{pass}/x")] {
        let line = format!("accesshub: GET {} 200", redacted_path(&path));
        assert_eq!(line, "accesshub: GET /mcp/<pass> 200");
        assert!(!line.contains(&pass) && !line.contains(pass.split('.').next().expect("a part")));
    }
    for path in ["/mcp", "/status", "/.well-known/oauth-protected-resource"] {
        assert_eq!(redacted_path(path), path, "nothing to hide");
    }
}

#[test]
fn the_bearer_header_carries_the_pass() {
    let pass = site(&claims("u42"));
    let judge = door();
    for header in [format!("Bearer {pass}"), format!("bearer {pass}"), format!("BEARER  {pass} ")] {
        assert!(judge.bearer(Some(&header), NOW).is_ok(), "{header}");
    }
    for header in [None, Some("Basic dXNlcjpwYXNz"), Some("Bearer"), Some("Bearer   ")] {
        assert_eq!(judge.bearer(header, NOW), Err(RefusalPass::Missing), "{header:?}");
    }
}

#[test]
fn a_session_holds_one_user_and_one_tariff() {
    let opened = Caller { sub: "u42".into(), tariff: Some("pro".into()) };
    assert_eq!(opened.binds(&opened), Ok(()));
    let other_user = Caller { sub: "u43".into(), ..opened.clone() };
    assert_eq!(other_user.binds(&opened), Err(RefusalPass::OtherUser));
    let other_tariff = Caller { tariff: Some("basic".into()), ..opened.clone() };
    assert_eq!(other_tariff.binds(&opened), Err(RefusalPass::OtherTariff));
}

#[test]
fn the_key_row_has_one_grammar() {
    let keys = vec![key(SITE_KID, Issuer::Site, &pair(1)), key("nk-0a1b", Issuer::Local, &pair(2))];
    let row = pass_issuers_row(&keys);
    assert_eq!(parse_pass_issuers(&row), Ok(keys), "the row reads back");
    assert_eq!(parse_pass_issuers(""), Ok(Vec::new()), "the empty row: no key");
    let good = key("k", Issuer::Site, &pair(1)).entry();
    for bad in [
        "k:site".to_string(),
        "k:admin:AAAA".to_string(),
        "k:site:AAAA".to_string(),
        format!("k k{}", &good[1..]),
        format!("{good},"),
        format!(" {good}"),
    ] {
        assert_eq!(
            parse_pass_issuers(&bad).map_err(|e| e.id()),
            Err(RefusalPassId::IssuersEntry),
            "{bad:?}"
        );
    }
    assert_eq!(
        parse_pass_issuers(&format!("{good},{good}")),
        Err(RefusalPass::IssuersTwice { kid: "k".into() })
    );
}

#[test]
fn a_revoked_pass_is_refused_from_the_next_request() {
    let (pass, key) = (site(&claims("u42")), key(SITE_KID, Issuer::Site, &pair(1)));
    let row = Arc::new(Mutex::new(pass_issuers_row(std::slice::from_ref(&key))));
    let commits = Arc::new(Mutex::new(false));
    let (row_read, commit_read) = (Arc::clone(&row), Arc::clone(&commits));
    let live = LiveJudge::new(
        Box::new(move || std::mem::take(&mut *commit_read.lock().expect("lock"))),
        Box::new(move || {
            let keys = parse_pass_issuers(&row_read.lock().expect("lock")).ok()?;
            Some(Judge::new(keys, Some(AUD.into())))
        }),
    );
    assert!(live.current().check(&pass, Route::Mcp, NOW).is_ok());
    // The site's key rotated out: the entry leaves the row and the store commits.
    *row.lock().expect("lock") = String::new();
    *commits.lock().expect("lock") = true;
    let e = live.current().check(&pass, Route::Mcp, NOW).expect_err("revoked");
    assert_eq!(e.id(), RefusalPassId::UnknownKey);
    // A row the load refuses fails CLOSED, and is read again at the next request.
    *row.lock().expect("lock") = "not a key".into();
    *commits.lock().expect("lock") = true;
    assert!(live.current().check(&pass, Route::Mcp, NOW).is_err());
    *row.lock().expect("lock") = pass_issuers_row(&[key]);
    assert!(live.current().check(&pass, Route::Mcp, NOW).is_ok(), "retried with no new commit");
}

#[test]
fn the_metadata_and_the_challenge_name_the_sites_oauth() {
    assert_eq!(challenge(None), "Bearer");
    assert_eq!(
        challenge(Some("https://door.example.org/")),
        r#"Bearer resource_metadata="https://door.example.org/.well-known/oauth-protected-resource""#
    );
    assert_eq!(resource_metadata(Some(AUD), None, ""), None, "an own install serves none");
    assert_eq!(resource_metadata(None, Some("https://site.example.org"), ""), None);
    let doc =
        resource_metadata(Some(AUD), Some("https://site.example.org"), "/mcp").expect("served");
    let doc: Value = serde_json::from_str(&doc).expect("JSON");
    assert_eq!(doc["resource"], "https://door.example.org/mcp");
    assert_eq!(doc["authorization_servers"], json!(["https://site.example.org"]));
}

/// **A device confirmation's two claims ride on its own route and on no other** (the cloud plan's row 11.3): a pass
/// naming `dev` and `user_code`, living two minutes, passes `/v1/device/confirm` with both handed back; the very same
/// pass is refused on `/mcp` and on `/v1/ws` by its unknown claim, as a `role` is; a confirmation missing either claim
/// is refused by its own id, and one living longer than `/v1/ws` allows is refused by its life.
#[test]
fn the_device_claims_pass_on_the_confirm_route_alone() {
    let device = with(
        with(
            with(claims("u42"), "exp", json!(NOW + WS_LIFETIME_S)),
            "dev",
            json!("nk-0011223344556677"),
        ),
        "user_code",
        json!("BCDF-GHJK"),
    );
    let pass = door().check(&site(&device), Route::DeviceConfirm, NOW).expect("a confirmation");
    assert_eq!(
        pass.device,
        Some(DeviceClaim { dev: "nk-0011223344556677".into(), user_code: "BCDF-GHJK".into() })
    );
    assert_eq!(pass.caller.acting_for(), ("u42", Some("pro")));
    for route in [Route::Mcp, Route::Ws] {
        let refusal = door().check(&site(&device), route, NOW).expect_err("not this route");
        assert!(
            matches!(&refusal, RefusalPass::UnknownField { field } if field == "dev" || field == "user_code"),
            "{route:?}: {refusal:?}"
        );
    }
    let plain = door().check(&site(&with(claims("u42"), "exp", json!(NOW + 60))), Route::Ws, NOW);
    assert_eq!(plain.expect("a page's pass").device, None, "no device on any other route");

    for missing in ["dev", "user_code"] {
        let mut lacking = device.clone();
        lacking.as_object_mut().expect("an object").remove(missing);
        assert_eq!(
            refused(&site(&lacking), Route::DeviceConfirm),
            RefusalPassId::DeviceClaim,
            "{missing}"
        );
    }
    let long = with(device, "exp", json!(NOW + WS_LIFETIME_S + 1));
    assert_eq!(refused(&site(&long), Route::DeviceConfirm), RefusalPassId::Lifetime);
}
