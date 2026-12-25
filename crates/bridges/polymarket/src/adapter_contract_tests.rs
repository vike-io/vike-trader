use super::*;
use std::assert_matches;
use std::sync::atomic::{AtomicUsize, Ordering};

use vike_bridge_core::venue_adapter_fixture::{AdapterFixture, ExecutionClientInert};
use vike_execution::recon::ReconcileClientFake;

// `ReconcileClient`, `AccountLabel`, `PolymarketLiveRuntime`, `TickRegime` and the
// contract types arrive through `super::*`.
use crate::config::PRIVATE_KEY;

/// The exec gate on (`flags.poly_exec`), every other flag off.
const EXEC: AdapterFlags = AdapterFlags {
    poly_exec: true,
    poly_reconcile: false,
    hyperliquid_hip3: false,
    allow_withdraw_keys: false,
};
/// Both Polymarket gates on.
const EXEC_AND_RECONCILE: AdapterFlags = AdapterFlags {
    poly_exec: true,
    poly_reconcile: true,
    hyperliquid_hip3: false,
    allow_withdraw_keys: false,
};

/// A syntactically valid secp256k1 key that is NOT a real account — the one `vike-tradehub-core`'s
/// polymarket tests used. Every test here that holds it returns before anything is signed with it.
const KEY: &str = "0xc85ef7d79691fe79573b1a7064c19c1a9819ebdbd1faaab1a8ec92344438aaf4";

fn alt() -> AccountLabel {
    AccountLabel::parse("ALT").expect("a legal label")
}

/// The exec flag (`flags.poly_exec`) plus the started account's (`label`'s) own
/// `PRIVATE_KEY` field.
fn keyed(label: &AccountLabel) -> AdapterFixture {
    let mut fx = AdapterFixture::new(&[(PRIVATE_KEY, KEY)]).with_flags(EXEC);
    fx.account = *label;
    fx
}

/// The exec flag and nothing else.
fn flag_only() -> AdapterFixture {
    AdapterFixture::new(&[]).with_flags(EXEC)
}

fn stub() -> Option<Box<dyn ReconcileClient>> {
    Some(Box::new(ReconcileClientFake::default()))
}

/// The rows `vike-tradehub-core`'s tables carried for polymarket, pinned as the capability-map playbook
/// pins a matrix: a change to any of them is a deliberate edit here too. The clock row's two
/// sentences are spelled out in full because the preflight prints them word for word.
#[test]
fn the_declaration_is_the_rows_the_tradehub_core_carried() {
    let d = VenueAdapterPolymarket.declaration();
    assert_eq!(VenueAdapterPolymarket.venue(), vike_model::Venue::Polymarket);
    assert!(d.addresses_accounts);
    assert!(d.process_exclusive.is_none());
    assert_eq!(d.grid_source, GridSource::NoGrid);
    assert_eq!(
        d.book_identity,
        BookIdentityRule::Named {
            name_fields: &["ADDRESS", "FUNDER"],
            evm_key_fields: &["PRIVATE_KEY"],
        }
    );
    assert_eq!(
        d.clock,
        ClockDeclaration::NotWired {
            reason: concat!(
                "its CLOB is reachable only through the SOCKS egress proxy that the live mount ",
                "builds after this step, so there is nothing this preflight can read yet"
            ),
            unmeasured_risk: Some(concat!(
                "polymarket signs POLY_TIMESTAMP into every authenticated CLOB request, so a ",
                "drifted host clock is on the ORDER path here and this leg does not measure it"
            )),
        }
    );
}

/// The arming-probe row as it was, conjunct by conjunct: the ceiling first (no testnet, so nothing
/// below `live` arms), then the exec flag, then a key. The flag ALONE is not intent — with no key
/// nothing can ever start live — and a key alone is not intent either.
///
/// The ORDER is part of the row: the first conjunct that fails is what the arming screen reports,
/// so an empty store under a `demo` ceiling reads `LiveOnlyArm`, never `ExecFlagUnset`.
#[test]
fn resolve_arms_live_only_with_a_live_ceiling_the_execution_flag_and_a_key() {
    let armed = keyed(&AccountLabel::Default);
    assert_eq!(
        VenueAdapterPolymarket.resolve(&armed.inputs(AccountTier::Demo)),
        ArmingResolution::NotRunning(ArmingNotRunningCause::LiveOnlyArm)
    );
    assert_eq!(
        VenueAdapterPolymarket.resolve(&AdapterFixture::new(&[]).inputs(AccountTier::Demo)),
        ArmingResolution::NotRunning(ArmingNotRunningCause::LiveOnlyArm),
        "the ceiling is asked BEFORE the exec flag"
    );
    let key_only = AdapterFixture::new(&[(PRIVATE_KEY, KEY)]);
    assert_eq!(
        VenueAdapterPolymarket.resolve(&key_only.inputs(AccountTier::Live)),
        ArmingResolution::NotRunning(ArmingNotRunningCause::ExecFlagUnset)
    );
    assert_eq!(
        VenueAdapterPolymarket.resolve(&flag_only().inputs(AccountTier::Live)),
        ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials)
    );
    assert_eq!(
        VenueAdapterPolymarket.resolve(&armed.inputs(AccountTier::Live)),
        ArmingResolution::Armed { tier: AccountTier::Live, held_below_live: None }
    );
    // A PRESENT-but-unusable key IS intent (the arming row's stance, shared with hyperliquid's):
    // it arms here so the pre-connect budget refusal can fire; the start then declines the key.
    let bad = AdapterFixture::new(&[(PRIVATE_KEY, "not-a-key")]).with_flags(EXEC);
    assert_matches!(
        VenueAdapterPolymarket.resolve(&bad.inputs(AccountTier::Live)),
        ArmingResolution::Armed { tier: AccountTier::Live, .. }
    );
}

/// Review Focus 2 at this venue: below `live` this arm resolves nothing armed at all.
#[test]
fn a_ceiling_below_live_never_resolves_live() {
    let fx = keyed(&AccountLabel::Default);
    assert!(!matches!(
        VenueAdapterPolymarket.resolve(&fx.inputs(AccountTier::Demo)),
        ArmingResolution::Armed { .. }
    ));
}

/// A labelled account arms on its OWN fields, and a deployment value spelled like the field word
/// arms nothing — the account's fields are the only credential the start reads, so no account ever
/// signs with another wallet's key: on a venue with no testnet, the whole safety property.
#[test]
fn only_the_accounts_own_fields_arm() {
    assert_matches!(
        VenueAdapterPolymarket.resolve(&keyed(&alt()).inputs(AccountTier::Live)),
        ArmingResolution::Armed { tier: AccountTier::Live, .. }
    );
    let deployment_only =
        AdapterFixture::new(&[]).with_flags(EXEC).with_vars(&[(PRIVATE_KEY, KEY)]);
    assert_eq!(
        VenueAdapterPolymarket.resolve(&deployment_only.inputs(AccountTier::Live)),
        ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
        "a deployment's named values are never an account's credential"
    );
}

/// Absent key: paper, nothing to reconcile and no identity, under either ceiling and with both gates
/// on. It is also OFFLINE — `live_runtime_for_account` and `reconcile_client_for_account` each return
/// through `?` on `load_polymarket_credentials_from` before the geoblock pre-flight and the L2
/// round-trip — but that half rests on review, not on this test: a factory that dialled out before
/// checking the key would still return `Err(None)` and pass every assertion here.
#[test]
fn with_no_key_the_start_is_paper_whatever_the_gates_say() {
    let fx = AdapterFixture::new(&[]).with_flags(EXEC_AND_RECONCILE);
    let (tx, _rx) = vike_execution::event_channel(8);
    for live in [AccountTier::Demo, AccountTier::Live] {
        let mut req = fx.request(live, "0", &tx);
        req.reconcile_enabled = true;
        let out = VenueAdapterPolymarket.start(req);
        assert!(matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning), "tier = {live}");
        assert!(out.reconcile.is_none() && out.identity.is_none(), "tier = {live}");
    }
}

/// THE CEILING AND `flags.poly_exec` ARE BOTH REQUIRED: below `live`, and with the flag off, the
/// real-money factory — key derivation, the geoblock pre-flight, the L2 round-trip — is never
/// CALLED. The property is the laziness, which no assertion on the returned `Option` can see, so
/// the factory here counts its calls; and the decision is driven through the start's real inputs —
/// the flag read out of the deployment's named values, the tier as `AdapterInputs::tier` — so each
/// conjunct has a row that goes red without it: the flag's is row 2, the ceiling's is row 3.
#[test]
fn the_execution_factory_runs_only_when_the_flag_and_the_ceiling_both_permit_it() {
    let flag_on = flag_only();
    let flag_off = AdapterFixture::new(&[]);
    for (fx, tier, expected, row) in [
        (&flag_off, AccountTier::Demo, 0, "row 1: neither permits it"),
        (
            &flag_off,
            AccountTier::Live,
            0,
            "row 2: a `live` ceiling alone must not arm exec — flag required",
        ),
        (
            &flag_on,
            AccountTier::Demo,
            0,
            "row 3: the flag alone must not arm exec below `live` — no testnet",
        ),
        (&flag_on, AccountTier::Live, 1, "row 4: both permit it, so the factory runs exactly once"),
    ] {
        let calls = AtomicUsize::new(0);
        let runtime = execution_if_permitted(&fx.inputs(tier), || {
            calls.fetch_add(1, Ordering::SeqCst);
            Err(None)
        });
        assert!(matches!(runtime, Err(None)), "{row}");
        assert_eq!(calls.load(Ordering::SeqCst), expected, "{row}");
    }
}

/// Review Focus 4 at this venue: with no live exec start and reconcile wanted, the outcome is a
/// PAPER engine that carries the recon-only client; not wanted, the recon-only factory never runs.
#[test]
fn a_paper_outcome_keeps_the_reconcile_only_client() {
    let built = AtomicUsize::new(0);
    let out = outcome_of(Err(None), true, || {
        built.fetch_add(1, Ordering::SeqCst);
        stub()
    });
    assert!(
        matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning),
        "recon-only is a PAPER engine"
    );
    assert!(out.reconcile.is_some(), "…WITH the reconcile client");
    assert!(out.identity.is_none());
    assert_eq!(built.load(Ordering::SeqCst), 1);
    let skipped = outcome_of(Err(None), false, || {
        built.fetch_add(1, Ordering::SeqCst);
        stub()
    });
    assert!(
        matches!(skipped.exec, VenueAdapterExecutionOutcome::NotRunning)
            && skipped.reconcile.is_none()
    );
    assert_eq!(built.load(Ordering::SeqCst), 1, "not wanted ⇒ the factory never runs");
}

/// An exec start whose L2 handshake failed is classified by the handshake's kind (owner, 2026-11-16): one a
/// later try can pass (a network failure, a timeout, a 5xx, a rate limit) is `Unreachable`, asked again until
/// it starts; a declined signature, a refused request or an unknown failure is `NotRunning`, which waits for
/// the operator. Either way the reconcile-only client is handed back as before.
#[test]
fn a_failed_handshake_is_asked_again_only_when_a_later_try_can_pass() {
    let transient =
        [ErrorKind::Network, ErrorKind::Timeout, ErrorKind::ServerError, ErrorKind::RateLimited];
    let refusals = [ErrorKind::Auth, ErrorKind::InvalidRequest, ErrorKind::Unknown];
    for (kind, asked_again) in
        transient.into_iter().map(|k| (k, true)).chain(refusals.into_iter().map(|k| (k, false)))
    {
        let out = outcome_of(Err(Some(kind)), true, stub);
        let unreachable = matches!(out.exec, VenueAdapterExecutionOutcome::Unreachable);
        let parked = matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning);
        assert_eq!((unreachable, parked), (asked_again, !asked_again), "{kind}");
        assert!(out.reconcile.is_some() && out.identity.is_none(), "{kind}");
    }
}

/// The LIVE half of the same `match`, which no offline start can reach: the factory's client and
/// its shared-registry reconcile client come out together, the recon-only factory never runs, and
/// the exec half is what the arm folded — the bound tier is `Live` and no grid, contract size or
/// leg grid is set, so `vike-tradehub-core` keeps the permissive limits the arm left. The margin
/// mode is `Cash`, this venue's only one: an outcome share is bought outright and never liquidated.
#[test]
fn a_live_outcome_carries_the_factorys_reconcile_and_no_grid() {
    let runtime = PolymarketLiveRuntime {
        client: Box::new(ExecutionClientInert),
        reconcile: stub(),
        tick_regime: TickRegime::new(),
    };
    let out = outcome_of(Ok(runtime), true, || -> Option<Box<dyn ReconcileClient>> {
        panic!("a mounted exec must not call the recon-only factory")
    });
    let VenueAdapterExecutionOutcome::Running(live) = out.exec else {
        panic!("a mounted factory is a LIVE outcome");
    };
    assert_eq!(live.bound_tier, AccountTier::Live);
    assert!(live.grid.is_none() && live.contract_value.is_none());
    assert_eq!(live.margin_mode, Some(vike_model::MarginMode::Cash));
    assert!(live.leg_grids.is_empty());
    assert!(out.reconcile.is_some(), "the factory's shared-registry reconcile client rides along");
    assert!(out.identity.is_none());
}

/// POLYMARKET'S OWN COMPOSITION, all four rows — the venue that is gated TWICE, pinned as a
/// matrix so neither gate can be dropped without a red test. MOVED from `vike-tradehub-core`'s
/// reconcile-gate tests with the function (docs/decisions/0096).
///
/// The whole matrix is the assertion rather than the one `true` row: dropping the master gate
/// (the shipped spelling until 2026-09-06, `poly_reconcile` alone) leaves row 2 green and only
/// row 3 red, and dropping the venue gate leaves row 3 green and only row 2 red. Asserting the
/// `true` row alone would pass with either gate removed, which is the shape of test this
/// workspace treats as a bug.
///
/// It is a pure function precisely because the real start cannot be exercised in either
/// direction: reaching it needs a real Polygon key and a reachable CLOB (the same reason
/// `vike_bridge_core::venue_adapter::reconcile_if_enabled` is extracted). What CANNOT be asserted here
/// is that the START calls it — that rests on review, and on
/// `crates/vike-gatewayhub/tests/trade_roster/polymarket_adapter.rs`'s
/// `polymarket_without_the_gates_is_inert_and_offline`, which runs the real start with the master
/// gate ON and both venue gates off.
#[test]
fn polymarket_wants_a_reconcile_client_only_when_both_gates_are_on() {
    assert!(
        polymarket_reconcile_wanted(true, true),
        "master gate on + flags.poly_reconcile ⇒ the venue's reconcile client is built — since S2 \
             the master gate is on by DEFAULT for a live mount, so this is the row a running \
             account with flags.poly_reconcile on takes"
    );
    assert!(
        !polymarket_reconcile_wanted(true, false),
        "the venue gate is still an act nobody else needs: no POLY_RECONCILE ⇒ Polymarket \
             reconciles nothing, whatever the master gate says"
    );
    assert!(
        !polymarket_reconcile_wanted(false, true),
        "THE REGRESSION ROW: a refused or paper mount (flags.reconcile_off, or nothing armed \
             live) must do NO authenticated Polymarket work — the arm used to build the client \
             here anyway and let the driver-less root drop it"
    );
    assert!(!polymarket_reconcile_wanted(false, false), "neither gate ⇒ nothing, as before");
}

/// The polymarket row's PREMISE, asserted rather than asserted-about: this venue really does sign
/// a timestamp into every authenticated request. It reads this crate's own header builder, so the
/// row cannot outlive the fact it claims. MOVED from `vike-tradehub-core`'s clock tests with the row
/// (docs/decisions/0096).
#[test]
fn the_polymarket_row_is_at_risk_because_that_venue_signs_a_timestamp() {
    let creds = crate::config::PolymarketConfig {
        secret: "cG9seW1hcmtldC1sMi1zZWNyZXQta2V5LTEyMzQ1Njc4".to_string().into(),
        address: "0xabc".to_string(),
        api_key: "key-1".to_string().into(),
        passphrase: "pass-1".to_string().into(),
        ..Default::default()
    };
    let headers =
        crate::transport::sign::l2::l2_auth_headers(&creds, 1_700_000_000, "GET", "/x", "")
            .expect("the fixture secret is valid base64url");
    assert!(
        headers.iter().any(|(k, _)| k == "POLY_TIMESTAMP"),
        "polymarket's row claims its clock is on the order path — prove it"
    );
    let ClockDeclaration::NotWired { unmeasured_risk, .. } =
        VenueAdapterPolymarket.declaration().clock
    else {
        panic!("polymarket is declared, not wired");
    };
    assert!(unmeasured_risk.is_some(), "…so its row must declare the risk, not shrug");
}
