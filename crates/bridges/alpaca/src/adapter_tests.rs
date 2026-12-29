//! `VenueAdapterAlpaca`'s tests, offline. First the declaration rows and `resolve`: an account below
//! `live` holding the whole trio arms demo-only, half a trio does not run, and a `live` account's
//! complete trio does not run as `LiveTierNotWired`. Then what the arm says about that live account:
//! one `error!` naming the account, never a credential value, while a demo account starts exactly
//! as before and says nothing about a live tier.

use super::*;
use vike_bridge_core::venue_adapter::ArmingNotRunningCause;
use vike_bridge_core::venue_adapter_fixture::{
    AdapterFixture, assert_demo_only_resolve, assert_never_resolves_live, assert_quiet_demo_start,
    found_tier_events,
};
use vike_log::capture::{CapturedEvent, captured};
use vike_model::accounts::account_keys::AccountLabel;
use vike_order_sessions::OrderSessions;

/// The whole trio `load_alpaca_config_from` requires, by FIELD.
const KEYS: &[(&str, &str)] =
    &[("CLIENT_ID", "cid"), ("CLIENT_SECRET", "csecret"), ("ACCOUNT_ID", "acct-1")];

/// The rows `vike-tradehub-core`'s tables carried for alpaca, pinned as the capability-map playbook pins
/// a matrix: a change to any of them is a deliberate edit here too.
#[test]
fn the_declaration_is_the_rows_the_tradehub_core_carried() {
    let d = VenueAdapterAlpaca.declaration();
    assert_eq!(VenueAdapterAlpaca.venue(), vike_model::Venue::Alpaca);
    assert!(d.addresses_accounts);
    assert!(d.process_exclusive.is_none());
    assert_eq!(d.grid_source, GridSource::NoGrid);
    assert_eq!(
        d.book_identity,
        BookIdentityRule::Named { name_fields: &["ACCOUNT_ID"], evm_key_fields: &[] }
    );
    // The reason is the text an operator reads in the preflight's clock row, so it is pinned
    // whole rather than by shape.
    assert_eq!(
        d.clock,
        ClockDeclaration::NotWired {
            reason: "its /v1/clock needs the OAuth2 client-credentials Bearer, i.e. a second token \
                     exchange before any measurement, and alpaca stamps no timestamp on a request",
            unmeasured_risk: None,
        }
    );
}

/// The arming-probe row: the whole trio on an account below `live` arms a demo-only arm; a `live`
/// account's whole trio is `LiveTierNotWired`; anything less stays `NoCredentials` at every tier.
#[test]
fn resolve_is_the_arms_own_gate() {
    assert_demo_only_resolve(&VenueAdapterAlpaca, KEYS, &[&KEYS[..2]]);
}

/// Review Focus 2 at this venue: no tier makes this arm resolve `Live` — it has no live arm.
#[test]
fn no_tier_ever_resolves_live() {
    assert_never_resolves_live(&VenueAdapterAlpaca, KEYS);
}

/// The stay-paper half of the same fact at the START: a live account's trio does NOT RUN, offline,
/// with nothing to reconcile — the cause and the loudness say why, the outcome is paper.
#[test]
fn a_live_accounts_trio_starts_paper_offline() {
    let fx = AdapterFixture::new(KEYS);
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut req = fx.request(AccountTier::Live, "AAPL", &tx);
    req.reconcile_enabled = true;
    let out = VenueAdapterAlpaca.start(req);
    assert!(matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning));
    assert!(out.reconcile.is_none() && out.identity.is_none());
}

/// Absent credentials: paper, nothing to reconcile, no probe row — and nothing was built.
#[test]
fn with_no_credentials_the_start_is_paper_and_offline() {
    let fx = AdapterFixture::new(&[]);
    let (tx, _rx) = vike_execution::event_channel(8);
    let out = VenueAdapterAlpaca.start(fx.request(AccountTier::Demo, "AAPL", &tx));
    assert!(matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning));
    assert!(out.reconcile.is_none() && out.identity.is_none());
    assert!(VenueAdapterAlpaca.credential_probe(&fx.inputs(AccountTier::Demo)).is_none());
}

/// With a demo account's trio the probe row exists, built without the network (the OAuth2 mint
/// happens on the first request). A `live` account's trio is never sent to the sandbox hosts: no
/// probe.
#[test]
fn credentialed_alpaca_offers_a_read_only_probe() {
    let fx = seeded(AdapterFixture::new(KEYS));
    assert!(matches!(
        VenueAdapterAlpaca.credential_probe(&fx.inputs(AccountTier::Demo)),
        Some(CredentialProbe::ReadOnly(_))
    ));
    assert!(VenueAdapterAlpaca.credential_probe(&fx.inputs(AccountTier::Live)).is_none());
    // No sandbox rows: a probe that FAILS in the refusal's words, asking nothing (owner ruling B-19),
    // as the start refuses the same row.
    let bare = AdapterFixture::new(KEYS);
    let Some(CredentialProbe::ReadOnly(probe)) =
        VenueAdapterAlpaca.credential_probe(&bare.inputs(AccountTier::Demo))
    else {
        panic!("a refused row is a failing probe, never none");
    };
    let why = probe().expect_err("a refused row fails the leg");
    assert!(why.text.contains("no address row for demo login rest"), "{why}");
}

/// The demo trio on sandbox rows whose OAuth2 mint is `authx` (the broker and data rows: nothing listens there).
fn minting_at(authx: &str) -> AdapterFixture {
    use vike_secrets::venue_setting::VenueSettings;
    use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlType, VenueUrls};
    let rows = [
        (VENUE.word(), UrlType::Demo, UrlChannel::Login, UrlProtocol::Rest, "", authx),
        (
            VENUE.word(),
            UrlType::Demo,
            UrlChannel::Trade,
            UrlProtocol::Rest,
            "",
            "http://127.0.0.1:9",
        ),
        (
            VENUE.word(),
            UrlType::Demo,
            UrlChannel::Data,
            UrlProtocol::Websocket,
            "",
            "ws://127.0.0.1:9",
        ),
    ];
    let mut fx = AdapterFixture::new(KEYS);
    fx.settings = VenueSettings::default().with_urls(VenueUrls::from_rows(VENUE.word(), rows));
    fx
}

/// A loopback OAuth2 mint that reads each request whole (its head and the form body it declares, so no unread byte
/// resets the reply) and answers it `401`. Returns its base.
fn refusing_mint() -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    std::thread::spawn(move || {
        for mut conn in listener.incoming().flatten() {
            let (mut request, mut chunk) = (Vec::new(), [0_u8; 4096]);
            loop {
                let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let declared = text
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok())
                        .unwrap_or(0);
                    if request.len() >= head_end + 4 + declared {
                        break;
                    }
                }
                match conn.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&chunk[..n]),
                }
            }
            let _ =
                conn.write_all(b"HTTP/1.1 401 X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
        }
    });
    base
}

/// **A probe that never reached Alpaca WARNS, a refused key FAILS** (owner, 2026-11-16): the probe's answer carries
/// `NotSent` exactly when its read never got an answer, and `Refused` for the mint's 401, which is all the preflight
/// decides on.
#[test]
fn a_probe_that_never_reached_alpaca_is_not_sent_and_a_401_is_refused() {
    use vike_utility::errors::FailureOutcome;
    let answer = |fx: AdapterFixture| {
        let Some(CredentialProbe::ReadOnly(probe)) =
            VenueAdapterAlpaca.credential_probe(&fx.inputs(AccountTier::Demo))
        else {
            panic!("a demo trio is probed");
        };
        probe().expect_err("no balance is read")
    };
    let unsent = answer(minting_at("http://127.0.0.1:9"));
    assert_eq!(unsent.outcome, FailureOutcome::NotSent, "{unsent}");
    let refused = answer(minting_at(&refusing_mint()));
    assert_eq!(refused.outcome, FailureOutcome::Refused, "{refused}");
    assert!(refused.text.starts_with("alpaca HTTP 401"), "{refused}");
}

/// `fx` carrying alpaca's rows of the release's seed (`VENUE_URL_SEED`).
fn seeded(mut fx: AdapterFixture) -> AdapterFixture {
    fx.settings = vike_secrets::venue_setting::VenueSettings::default()
        .with_urls(vike_venues::venue_urls::VenueUrls::seed(VENUE.word()));
    fx
}

/// A demo account's trio with no sandbox rows does NOT RUN and says which row; nothing is built.
#[test]
fn a_demo_trio_without_its_rows_is_not_running_and_names_the_row() {
    let mut fx = AdapterFixture::new(KEYS);
    fx.account = AccountLabel::parse("NOROWS").expect("a legal label");
    let (tx, _rx) = vike_execution::event_channel(8);
    let (out, events) = captured(|| {
        start_with(
            fx.request(AccountTier::Demo, "AAPL", &tx),
            |_, _, _| panic!("no row, so no reconcile client"),
            |_, _, _| panic!("no row, so no exec client"),
        )
    });
    assert!(matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning));
    assert!(
        events.iter().any(|e| e.level == tracing::Level::ERROR
            && format!("{e:?}").contains("no address row for demo login rest")),
        "the refusal names the row: {events:?}"
    );
}

// ── what the arm says about a LIVE account it will not use ──────────────────────────────────────

/// A distinctive stand-in for a secret, so "no value was logged" is an assertion that can fail.
const SECRET: &str = "SECRET-VALUE-do-not-log";

/// The whole trio for `label`, every value [`SECRET`].
fn secret_trio(label: &str) -> AdapterFixture {
    let mut fx = AdapterFixture::new(&[
        ("CLIENT_ID", SECRET),
        ("CLIENT_SECRET", SECRET),
        ("ACCOUNT_ID", SECRET),
    ]);
    fx.account = AccountLabel::parse(label).expect("a legal label");
    seeded(fx)
}

/// The offline doubles `start_with` takes: no reconcile client, a recording exec client.
fn start_offline(fx: &AdapterFixture, tier: AccountTier) -> (AdapterOutcome, Vec<CapturedEvent>) {
    let (tx, _rx) = vike_execution::event_channel(8);
    captured(|| {
        start_with(
            fx.request(tier, "AAPL", &tx),
            |_, _, _| None,
            |_, _, _| Box::new(vike_execution::testing::RecordingClient::<OrderSessions>::default()),
        )
    })
}

/// A demo account's trio — the ordinary case — starts the sandbox, bound at DEMO, announces the
/// start at the tier it bound, and says nothing about a live tier.
#[test]
fn a_demo_account_starts_the_sandbox_and_says_nothing_about_a_live_tier() {
    let (out, events) = start_offline(&secret_trio("ALONE"), AccountTier::Demo);
    assert_quiet_demo_start(out, &events, SECRET);
}

/// A `live` account holding the whole trio used to read as an empty store. It does NOT RUN — none
/// of the three network steps is taken — and says so once, at `error!`, naming the account and
/// never a value.
#[test]
fn a_live_accounts_trio_is_said_once_and_the_start_is_paper() {
    let fx = secret_trio("LIVEACCT");
    let (tx, _rx) = vike_execution::event_channel(8);
    let (out, events) = captured(|| {
        start_with(
            fx.request(AccountTier::Live, "AAPL", &tx),
            |_, _, _| panic!("a live account mounts no sandbox, so no reconcile client"),
            |_, _, _| panic!("a live account mounts no sandbox, so no exec client"),
        )
    });
    assert!(matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning));
    let said = found_tier_events(&events);
    assert_eq!(said.len(), 1, "exactly one line about the live account: {events:?}");
    let e = said[0];
    assert_eq!(e.level, tracing::Level::ERROR, "{e:?}");
    assert_eq!((e.field("venue"), e.field("account")), (Some("alpaca"), Some("LIVEACCT")), "{e:?}");
    assert_eq!(e.field("found_tier"), Some("live"), "{e:?}");
    assert!(e.field("tier").is_none(), "a diagnostic carries `found_tier`, never `tier`: {e:?}");
    assert!(
        // secret-absent: the planted trio value never reaches a line
        events.iter().all(|e| !format!("{e:?}").contains(SECRET)),
        "no credential VALUE may reach a line: {events:?}"
    );
}

/// Half a trio on a `live` account is what the loader calls absent: paper, `NoCredentials`, and
/// silent — the arm names no field it does not have a line for.
#[test]
fn a_half_written_set_is_no_credentials_and_says_nothing() {
    let mut fx = AdapterFixture::new(&KEYS[..2]);
    fx.account = AccountLabel::parse("HALF").expect("a legal label");
    let (tx, _rx) = vike_execution::event_channel(8);
    let (out, events) = captured(|| {
        start_with(
            fx.request(AccountTier::Live, "AAPL", &tx),
            |_, _, _| panic!("no complete trio, so no reconcile client"),
            |_, _, _| panic!("no complete trio, so no exec client"),
        )
    });
    assert!(matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning));
    assert!(found_tier_events(&events).is_empty(), "{events:?}");
    assert_eq!(
        VenueAdapterAlpaca.resolve(&fx.inputs(AccountTier::Live)),
        ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials)
    );
}

/// A LABELLED account is started only when it armed, so a `live` one never reaches `start` and said
/// nothing at all — `vike-tradehub-core` asks the arm to speak for it instead, and the arm says exactly
/// what `start` says for the default account. A half-written, an empty and a demo account are
/// silent.
#[test]
fn an_account_that_is_never_started_is_spoken_for_in_the_same_words() {
    let live = secret_trio("UNMNT");
    let (_, events) =
        captured(|| VenueAdapterAlpaca.report_not_running_account(&live.inputs(AccountTier::Live)));
    let said = found_tier_events(&events);
    assert_eq!(said.len(), 1, "{events:?}");
    assert_eq!(said[0].level, tracing::Level::ERROR, "{events:?}");
    assert_eq!(said[0].field("account"), Some("UNMNT"), "{events:?}");

    let mut half = AdapterFixture::new(&KEYS[..1]);
    half.account = AccountLabel::parse("UNMNT").expect("a legal label");
    for (quiet, tier) in [
        (&half, AccountTier::Live),
        (&AdapterFixture::new(&[]), AccountTier::Live),
        (&live, AccountTier::Demo),
    ] {
        let (_, events) =
            captured(|| VenueAdapterAlpaca.report_not_running_account(&quiet.inputs(tier)));
        assert!(events.is_empty(), "silent ({tier}): {events:?}");
    }
}
