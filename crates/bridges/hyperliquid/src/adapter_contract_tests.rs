use super::*;
use std::assert_matches;
use vike_bridge_core::venue_adapter::ArmingNotRunningCause;
use vike_bridge_core::venue_adapter_fixture::{
    AdapterFixture, ExecutionClientInert, assert_one_key_set_resolves_its_tier,
};
use vike_execution::recon::ReconcileClientFake;

/// A value for the account's `PRIVATE_KEY` field that does not parse as a secp256k1 key. Key
/// PRESENCE is the arming question; a key that does not parse is declined before any transport
/// exists, which is what lets the paper paths below run with no network.
const UNPARSEABLE_KEY: &str = "0xnotakey";

fn alt() -> AccountLabel {
    AccountLabel::parse("ALT").expect("a legal label")
}

/// A fixture whose started account (`label`) holds a private key in its `PRIVATE_KEY` field.
fn keyed(label: &AccountLabel) -> AdapterFixture {
    let mut fx = AdapterFixture::new(&[(config::PRIVATE_KEY, UNPARSEABLE_KEY)]);
    fx.account = *label;
    fx
}

/// The REAL `exchangeStatus` body, captured from the CI box on 2026-08-09 (moved from `vike-tradehub-core`,
/// whose `fixture()` helper read it).
fn clock_body() -> serde_json::Value {
    serde_json::from_str(include_str!("../tests/fixtures/server_time/hyperliquid.json"))
        .expect("the captured fixture is valid JSON")
}

fn grid(tick: f64) -> vike_model::SymbolProperties {
    vike_model::SymbolProperties {
        tick_size: tick,
        step_size: 0.001,
        min_qty: 0.001,
        max_qty: 1_000_000.0,
        min_notional: 10.0,
        ..Default::default()
    }
}

/// A live attempt as `live_runtime_for_account` returns one: an isolated-only started asset and two
/// declared legs, inserted in declaration order.
fn live_attempt(master: Option<MasterOutcome>) -> LiveRuntimeAttempt {
    let mut legs = IndexMap::new();
    legs.insert("ETHUSDC.P".to_string(), grid(0.01));
    legs.insert("SOLUSDC.P".to_string(), grid(0.001));
    LiveRuntimeAttempt {
        live: Some(LiveRuntime {
            client: Box::new(ExecutionClientInert),
            reconcile: Box::new(ReconcileClientFake::default()),
            grid: Some(grid(0.1)),
            margin_mode: vike_model::MarginMode::Isolated,
            declared_leg_properties: legs,
        }),
        master,
        failed: None,
    }
}

/// The rows `vike-tradehub-core`'s tables carried for hyperliquid, pinned as a matrix.
#[test]
fn the_declaration_is_the_rows_the_tradehub_core_carried() {
    let d = VenueAdapterHyperliquid.declaration();
    assert_eq!(VenueAdapterHyperliquid.venue(), vike_model::Venue::Hyperliquid);
    assert!(d.addresses_accounts && d.process_exclusive.is_none());
    assert_eq!(d.grid_source, GridSource::InHand);
    assert_eq!(
        d.book_identity,
        BookIdentityRule::Named {
            name_fields: &["ACCOUNT_ADDRESS"],
            evm_key_fields: &["PRIVATE_KEY"]
        }
    );
    assert_eq!(
        d.clock,
        ClockDeclaration::Wired {
            endpoint: "POST /info {\"type\":\"exchangeStatus\"} (public)",
            auth: ClockAuthentication::Public,
            risk: ClockRisk::NonceWindow,
        }
    );
}

/// THE MATRIX (decision 0095, decision 0156 item 6): the account's tier alone picks the network,
/// and the account's own key arms it — was `vike-tradehub-core`'s `would_go_live` and its arming-probe
/// row. Under a `live` tier a missing key is `LiveCredentialsAbsent`; below it, `NoCredentials`. A
/// master address with no key is no key.
#[test]
fn resolve_arms_the_accounts_own_tier() {
    let no_live_key = ArmingResolution::NotRunning(ArmingNotRunningCause::LiveCredentialsAbsent);
    let no_demo_key = ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials);
    let empty = AdapterFixture::new(&[]);
    let address_only = AdapterFixture::new(&[(config::ACCOUNT_ADDRESS, "0xmaster")]);
    let key = keyed(&AccountLabel::Default);
    for fx in [&empty, &address_only] {
        assert_eq!(VenueAdapterHyperliquid.resolve(&fx.inputs(AccountTier::Demo)), no_demo_key);
        assert_eq!(VenueAdapterHyperliquid.resolve(&fx.inputs(AccountTier::Live)), no_live_key);
    }
    assert_eq!(
        VenueAdapterHyperliquid.resolve(&key.inputs(AccountTier::Demo)),
        ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: None }
    );
    assert_eq!(
        VenueAdapterHyperliquid.resolve(&key.inputs(AccountTier::Live)),
        ArmingResolution::Armed { tier: AccountTier::Live, held_below_live: None }
    );
}

/// The shared one-key-set matrix at EVERY tier, `Paper` included: `live` alone is mainnet, and a
/// master address with no key is no key.
#[test]
fn every_tier_arms_the_network_it_names() {
    let absent =
        [AdapterFixture::new(&[]), AdapterFixture::new(&[(config::ACCOUNT_ADDRESS, "0xmaster")])];
    let key = keyed(&AccountLabel::Default);
    assert_one_key_set_resolves_its_tier(&VenueAdapterHyperliquid, absent, &key);
}

/// Review Focus 2 at this venue: an account below `live` never resolves `Live`, whatever it holds.
#[test]
fn a_tier_below_live_never_resolves_live() {
    let key = keyed(&AccountLabel::Default);
    for tier in [AccountTier::Demo, AccountTier::Paper] {
        assert!(!matches!(
            VenueAdapterHyperliquid.resolve(&key.inputs(tier)),
            ArmingResolution::Armed { tier: AccountTier::Live, .. }
        ));
    }
}

/// The account's FIELDS are the only credential the start reads: a labelled account arms on its
/// own key, and a deployment value spelled like the field word arms nothing — so no account ever
/// signs with a key that is not its own.
#[test]
fn only_the_accounts_own_fields_arm() {
    assert_matches!(
        VenueAdapterHyperliquid.resolve(&keyed(&alt()).inputs(AccountTier::Demo)),
        ArmingResolution::Armed { .. }
    );
    let deployment_only =
        AdapterFixture::new(&[]).with_vars(&[(config::PRIVATE_KEY, UNPARSEABLE_KEY)]);
    assert_eq!(
        VenueAdapterHyperliquid.resolve(&deployment_only.inputs(AccountTier::Demo)),
        ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
        "a deployment's named values are never an account's credential"
    );
}

/// No key: paper, nothing to reconcile, nothing recorded — a master address alone is no key at
/// all. (Every case here stops before a transport exists, which is why it runs with no network.)
#[test]
fn without_the_accounts_key_the_start_is_paper() {
    let (tx, _rx) = vike_execution::event_channel(8);
    let empty = AdapterFixture::new(&[]);
    let address_only = AdapterFixture::new(&[(config::ACCOUNT_ADDRESS, "0xmaster")]);
    for (fx, tier) in [
        (&empty, AccountTier::Demo),
        (&empty, AccountTier::Live),
        (&address_only, AccountTier::Live),
    ] {
        let out = VenueAdapterHyperliquid.start(fx.request(tier, "BTCUSDC.P", &tx));
        assert!(matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning));
        assert!(out.reconcile.is_none() && out.identity.is_none());
    }
}

/// INTENT at `resolve`, outcome at `start` — the stance the old probe row took on purpose: a key
/// the operator wrote arms (so `vike-tradehub-core`'s budget refusal fires before any session), and
/// `start` then declines a key that does not parse — into paper, before any transport exists.
#[test]
fn an_unparseable_key_is_intent_at_resolve_and_paper_at_start() {
    let (tx, _rx) = vike_execution::event_channel(8);
    let fx = keyed(&AccountLabel::Default);
    assert_eq!(
        VenueAdapterHyperliquid.resolve(&fx.inputs(AccountTier::Demo)),
        ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: None }
    );
    let out = VenueAdapterHyperliquid.start(fx.request(AccountTier::Demo, "BTCUSDC.P", &tx));
    assert!(matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning));
    assert!(out.reconcile.is_none() && out.identity.is_none());
}

/// THE OUT-PARAMETERS, AS OUTCOME FIELDS: every venue fact the old arm took through `&mut`
/// (limits, margin mode) or folded itself (leg grids, recon) reaches `VenueAdapterExecutionRunning`, in order — over a
/// hand-built `LiveRuntime`. The `RuntimeFacts` tests below fill one from a real instruments load, and
/// `adapter_tests.rs`'s `an_isolated_only_asset_resolves_isolated_and_an_ordinary_one_stays_cross`
/// names every link of the margin-mode wiring gate.
#[test]
fn a_live_attempt_folds_every_venue_fact_into_the_outcome() {
    let out = outcome_from_attempt(live_attempt(None), vike_model::VenueNetwork::Testnet);
    assert!(out.reconcile.is_some(), "HL's recon is always built on a live mount");
    assert!(out.identity.is_none(), "no probe answer, nothing to record");
    let VenueAdapterExecutionOutcome::Running(live) = out.exec else {
        panic!("a live attempt is a live outcome")
    };
    assert_eq!(live.bound_tier, AccountTier::Demo, "testnet is the DEMO tier");
    assert_eq!(live.grid, Some(grid(0.1)), "the mounted symbol's grid");
    assert_eq!(live.margin_mode, Some(vike_model::MarginMode::Isolated));
    assert_eq!(live.contract_value, None, "HL sizes in the base asset");
    assert_eq!(
        live.leg_grids,
        vec![("ETHUSDC.P".to_string(), grid(0.01)), ("SOLUSDC.P".to_string(), grid(0.001))],
        "the declared legs, in declaration order"
    );
}

/// A start that stopped at its `meta`/`spotMeta` load with `failed`, after the venue CONFIRMED the
/// account's `userRole`.
fn meta_failed_after_a_confirmed_master(failed: Option<ErrorKind>) -> AdapterOutcome {
    let master = MasterOutcome { address: "0xmaster".to_string(), confirmed: true };
    outcome_from_attempt(
        LiveRuntimeAttempt { live: None, master: Some(master), failed },
        vike_model::VenueNetwork::Mainnet,
    )
}

/// The `userRole` probe runs BEFORE `meta`, so a start can fail AFTER the venue confirmed the
/// account — and the old arm recorded that confirmation anyway. So does the outcome: identity on a
/// PAPER exec, with no recon.
#[test]
fn a_confirmed_master_is_reported_even_when_the_start_fell_to_paper() {
    let out = meta_failed_after_a_confirmed_master(None);
    assert!(matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning));
    assert!(out.reconcile.is_none());
    let id = out.identity.expect("a confirmed answer is worth recording");
    assert_eq!(
        (id.book.as_str(), id.evidence, id.tier),
        ("0xmaster", "`userRole`", AccountTier::Live)
    );
}

/// A `meta` load that failed on the NETWORK (DNS, refused, TLS), timed out, or met a 5xx or a rate limit
/// past the read's own retries: the account does not run YET and the tradehub asks again until it starts
/// (owner, 2026-11-16) — and the confirmed identity is still carried.
#[test]
fn a_meta_load_that_fails_on_the_network_is_asked_again() {
    for kind in
        [ErrorKind::Network, ErrorKind::Timeout, ErrorKind::ServerError, ErrorKind::RateLimited]
    {
        let out = meta_failed_after_a_confirmed_master(Some(kind));
        assert!(matches!(out.exec, VenueAdapterExecutionOutcome::Unreachable), "{kind}");
        assert!(out.reconcile.is_none(), "{kind}");
        assert!(out.identity.is_some(), "{kind}: the confirmed answer is still recorded");
    }
}

/// A `meta` load the venue REFUSED (a 4xx, an unclassified answer) parks the account until the operator
/// acts: a refusal is not asked again.
#[test]
fn a_meta_load_the_venue_refuses_parks_the_account() {
    for kind in [ErrorKind::Auth, ErrorKind::InvalidRequest, ErrorKind::Unknown] {
        let out = meta_failed_after_a_confirmed_master(Some(kind));
        assert!(matches!(out.exec, VenueAdapterExecutionOutcome::NotRunning), "{kind}");
        assert!(out.reconcile.is_none(), "{kind}");
    }
}

/// An unanswered or contradicted probe (`confirmed: false`) records nothing — on a live outcome
/// too.
#[test]
fn an_unconfirmed_master_records_nothing() {
    let master = MasterOutcome { address: "0xsigner".to_string(), confirmed: false };
    assert!(
        outcome_from_attempt(live_attempt(Some(master)), vike_model::VenueNetwork::Testnet)
            .identity
            .is_none()
    );
}

/// The recorded tier and the bound tier are the NETWORK the handshake ran on — never a ceiling
/// in scope (the trap `vike-tradehub-core`'s `confirmation_for_account` doc describes).
#[test]
fn the_identity_and_the_bound_tier_follow_the_network() {
    for (network, tier) in [
        (vike_model::VenueNetwork::Testnet, AccountTier::Demo),
        (vike_model::VenueNetwork::Mainnet, AccountTier::Live),
    ] {
        let master = MasterOutcome { address: "0xm".to_string(), confirmed: true };
        let out = outcome_from_attempt(live_attempt(Some(master)), network);
        assert_eq!(out.identity.expect("confirmed").tier, tier);
        let VenueAdapterExecutionOutcome::Running(live) = out.exec else { panic!("live") };
        assert_eq!(live.bound_tier, tier);
    }
}

// ---- the facts ONE instruments load hands a live start (`RuntimeFacts`) -------------------------

/// A universe as the venue's `meta`/`spotMeta` answer it: BTC and ETH perps (`BTCUSDC.P`, `ETHUSDC.P`) and the
/// PURR/USDC spot pair (`PURRUSDC`) as `instruments_tests.rs` spells them, plus CASHCAT (`CASHCATUSDC.P`), the
/// isolated-only perp `adapter_tests.rs` derives from.
fn universe() -> crate::instrument::properties::HyperliquidInstruments {
    let meta = serde_json::json!({"universe": [
        {"name": "BTC", "szDecimals": 5, "maxLeverage": 40},
        {"name": "ETH", "szDecimals": 4, "maxLeverage": 25},
        {"name": "CASHCAT", "szDecimals": 0, "maxLeverage": 3, "onlyIsolated": true}
    ]});
    let spot = serde_json::json!({
        "tokens": [
            {"name": "USDC", "szDecimals": 8, "index": 0},
            {"name": "PURR", "szDecimals": 0, "index": 1}
        ],
        "universe": [
            {"name": "PURR/USDC", "tokens": [1, 0], "index": 0, "isCanonical": true}
        ]
    });
    crate::instrument::properties::HyperliquidInstruments::build(&meta, &spot, None)
}

/// What `live_runtime_for_account` assembles once its two clients exist — the facts `symbol` reads
/// off `instruments` — as the contract's `VenueAdapterExecutionRunning`.
fn started_execution(
    instruments: &crate::instrument::properties::HyperliquidInstruments,
    symbol: &str,
    legs: &[String],
) -> VenueAdapterExecutionRunning {
    let live = RuntimeFacts::of(instruments, symbol, legs).into_live_runtime(
        Box::new(ExecutionClientInert),
        Box::new(ReconcileClientFake::default()),
    );
    let attempt = LiveRuntimeAttempt { live: Some(live), master: None, failed: None };
    let VenueAdapterExecutionOutcome::Running(exec) =
        outcome_from_attempt(attempt, vike_model::VenueNetwork::Testnet).exec
    else {
        panic!("a live mount is a live outcome")
    };
    exec
}

/// The engine symbol's grid is the VENUE'S own, off the one instruments load — and every declared
/// leg the venue lists rides beside it in declaration order, the unlisted one with no row.
#[test]
fn the_primary_grid_and_the_legs_grids_are_the_venues_own() {
    let instruments = universe();
    let venue_grid = *instruments.properties("CASHCATUSDC.P").expect("CASHCAT is listed");
    let legs = ["ETHUSDC.P".to_string(), "NOT-LISTED".to_string(), "PURRUSDC".to_string()];
    let exec = started_execution(&instruments, "CASHCATUSDC.P", &legs);
    assert_eq!(exec.grid, Some(venue_grid), "a listed symbol mounts the venue's grid");
    let listed = |leg: &str| (leg.to_string(), *instruments.properties(leg).expect("listed"));
    assert_eq!(
        exec.leg_grids,
        vec![listed("ETHUSDC.P"), listed("PURRUSDC")],
        "the legs the venue lists, in declaration order; the one it does not list gets no row"
    );
}

/// …and so does its RULING margin mode: an isolated-only asset reaches `VenueAdapterExecutionRunning::margin_mode` as
/// `Isolated` — the construction link between `adapter_tests.rs`'s derivation and `vike-tradehub-core`'s fold.
#[test]
fn the_engine_symbols_ruling_margin_mode_reaches_the_outcome() {
    let venue_default =
        vike_venues::capabilities_for(crate::transport::consts::VENUE).default_margin_mode;
    assert_ne!(
        venue_default,
        vike_model::MarginMode::Isolated,
        "precondition: the per-venue default is not the mode an isolated-only asset rules in"
    );
    let exec = started_execution(&universe(), "CASHCATUSDC.P", &[]);
    assert_eq!(exec.margin_mode, Some(vike_model::MarginMode::Isolated));
}

/// A symbol `meta` does not list starts with NO grid (the permissive default: never a guessed one, owner
/// 2026-11-13; the exec client refuses its orders in words) and the per-VENUE margin mode, and the
/// reconcile class follows the engine symbol — perp when it is not listed.
#[test]
fn an_unlisted_symbol_starts_with_no_grid_and_the_venues_default_mode() {
    let instruments = universe();
    let exec = started_execution(&instruments, "NOT-LISTED", &[]);
    assert_eq!(exec.grid, None, "no fallback grid");
    assert_eq!(
        exec.margin_mode,
        Some(vike_venues::capabilities_for(crate::transport::consts::VENUE).default_margin_mode)
    );
    let class = |symbol: &str| RuntimeFacts::of(&instruments, symbol, &[]).asset_class;
    assert_eq!(class("NOT-LISTED"), vike_model::AssetClass::CryptoPerp);
    assert_eq!(class("CASHCATUSDC.P"), vike_model::AssetClass::CryptoPerp);
    assert_eq!(class("PURRUSDC"), vike_model::AssetClass::CryptoSpot);
}

// ---- the clock PARSE, against the real captured body (moved from vike-tradehub-core) -------------------

#[test]
fn the_parser_reads_the_real_captured_body() {
    assert_eq!(parse_server_time(&clock_body()), Ok(1_786_242_384_206));
}

#[test]
fn a_body_without_the_stamp_names_the_missing_field() {
    assert_eq!(parse_server_time(&serde_json::json!({})), Err(missing_time_field("time")));
}
