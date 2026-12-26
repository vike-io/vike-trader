//! The account's tier reaches the credential probe: the tier each account hands a bridge.

use super::*;

// ---- THE ACCOUNT'S TIER reaches the preflight: tested where the registry is ----
//
// The tests that drive ONE credential map arming a real spread of the roster and vary ONLY the
// tier are `crates/vike-gatewayhub/tests/trade_roster/mount_roster/startup.rs`'s, over its `credentialled`.
// The tier tests here drive PLANTED rows over an empty map.

/// `(venue, key set)` for every probe a [`tier_following_probe`] row built.
static HANDED_KEYS: Mutex<Vec<(&'static str, &'static str)>> = Mutex::new(Vec::new());

/// What [`HANDED_KEYS`] recorded for `venue` — each test plants its own venue name.
fn handed_keys_for(venue: &str) -> Vec<&'static str> {
    HANDED_KEYS
        .lock()
        .expect("the keys")
        .iter()
        .filter(|(v, _)| *v == venue)
        .map(|(_, k)| *k)
        .collect()
}

/// A probe binding the tier it is HANDED, like every CEX bridge's `credential_probe`:
/// `AdapterInputs::tier` picks LIVE keys and `AccountTier::Live`, else DEMO. Each call records
/// its key set in [`HANDED_KEYS`], so a test reads what branch 4 HANDED the bridge.
fn tier_following_probe(
    venue: &'static str,
    reads: &'static AtomicUsize,
    inputs: &AdapterInputs<'_>,
) -> Option<vike_bridge_core::venue_adapter::CredentialProbe> {
    let (keys, tier) = match inputs.tier {
        AccountTier::Live => ("LIVE", AccountTier::Live),
        AccountTier::Demo | AccountTier::Paper => ("DEMO", AccountTier::Demo),
    };
    HANDED_KEYS.lock().expect("the keys").push((venue, keys));
    Some(vike_bridge_core::venue_adapter::CredentialProbe::RecordsIdentity {
        client: Box::new(BalanceOnly { balance: Ok(Some(1.0)), reads }),
        bound_tier: tier,
    })
}

static DEMO_TIER_READS: AtomicUsize = AtomicUsize::new(0);
static DEMO_TIER: PlantedAdapter = PlantedAdapter {
    credential_probe: Some(|inputs| tier_following_probe("bybit", &DEMO_TIER_READS, inputs)),
    ..PlantedAdapter::new(vike_model::Venue::Bybit, ARMED_DEMO)
};
static DEMO_TIER_REG: [crate::trade::adapters::registry::VenueAdapterRow; 1] =
    [crate::trade::adapters::registry::VenueAdapterRow::Adapter(&DEMO_TIER)];

/// Branch 4 for a `demo` account: a row ARMED below `live` is still probed, handed the DEMO tier,
/// recorded at DEMO. A branch 4 skipping rows below `live` would silently switch a demo box's
/// credential leg off (no probe = never checked = never demoted). Handing every row
/// the `live` tier would send a demo box's signed balance read to the real-money account
/// with LIVE keys (the defect decision 0095 closed); the tier-following probe makes that visible.
///
/// Its `live` half (non-vacuity) is [`a_live_account_hands_the_probe_the_live_tier`]; the
/// PRESENCE half over the REAL registry is in `crates/vike-gatewayhub/tests/trade_roster/mount_roster/startup.rs`.
#[test]
fn an_armed_venue_is_still_probed_for_a_demo_account() {
    let demo = all_venues_at(AccountTier::Demo);
    assert!(
        crate::trade::adapters::arming::would_go_live_under_policy(
            &DEMO_TIER_REG,
            "bybit",
            &HashMap::new(),
            Some(&snapshot_of(&demo))
        ),
        "precondition: the planted row arms at DEMO for a `demo` account"
    );
    let probes = authed_read_probes_with(
        &DEMO_TIER_REG,
        &HashMap::new(),
        Some(&snapshot_of(&demo)),
        capture,
        None,
    );
    let probe = probes.get("bybit").expect("a row a `demo` account arms is probed");
    assert_eq!(
        handed_keys_for("bybit"),
        vec!["DEMO"],
        "a `demo` account must hand the bridge the DEMO tier, never the LIVE keys"
    );
    assert_eq!(probe(), Ok(()));
    assert_eq!(DEMO_TIER_READS.load(Ordering::SeqCst), 1, "the balance was read");
    assert_eq!(
        recorded_for("bybit"),
        vec![(
            "bybit".to_string(),
            vike_model::accounts::account_keys::AccountLabel::Default,
            AccountTier::Demo,
            true
        )],
        "recorded at the DEMO tier the credentials bind"
    );
}

static LIVE_TIER_READS: AtomicUsize = AtomicUsize::new(0);
static LIVE_TIER: PlantedAdapter = PlantedAdapter {
    credential_probe: Some(|inputs| tier_following_probe("binance", &LIVE_TIER_READS, inputs)),
    ..PlantedAdapter::new(vike_model::Venue::Binance, ARMED_LIVE)
};
static LIVE_TIER_REG: [crate::trade::adapters::registry::VenueAdapterRow; 1] =
    [crate::trade::adapters::registry::VenueAdapterRow::Adapter(&LIVE_TIER)];

/// The other half of [`an_armed_venue_is_still_probed_for_a_demo_account`] (so a probe answering
/// DEMO whatever it is handed cannot pass it): for a `live` account the tier-following probe binds
/// and records LIVE.
#[test]
fn a_live_account_hands_the_probe_the_live_tier() {
    let probes = authed_read_probes_with(
        &LIVE_TIER_REG,
        &HashMap::new(),
        Some(&snapshot_of(&all_live())),
        capture,
        None,
    );
    let probe = probes.get("binance").expect("a row a `live` account arms is probed");
    assert_eq!(handed_keys_for("binance"), vec!["LIVE"], "a `live` account hands the LIVE tier");
    assert_eq!(probe(), Ok(()));
    assert_eq!(LIVE_TIER_READS.load(Ordering::SeqCst), 1, "the balance was read");
    assert_eq!(
        recorded_for("binance"),
        vec![(
            "binance".to_string(),
            vike_model::accounts::account_keys::AccountLabel::Default,
            AccountTier::Live,
            true
        )],
        "recorded at the LIVE tier the credentials bind"
    );
}

static BOUND_LIVE_READS: AtomicUsize = AtomicUsize::new(0);
/// Arms below `live`, then offers a probe BOUND to LIVE whatever it is handed (a bridge ignoring
/// `AdapterInputs::tier`).
static BOUND_LIVE: PlantedAdapter = PlantedAdapter {
    credential_probe: Some(|_| {
        Some(vike_bridge_core::venue_adapter::CredentialProbe::RecordsIdentity {
            client: Box::new(BalanceOnly { balance: Ok(Some(1.0)), reads: &BOUND_LIVE_READS }),
            bound_tier: AccountTier::Live,
        })
    }),
    ..PlantedAdapter::new(vike_model::Venue::Oanda, ARMED_DEMO)
};
static BOUND_LIVE_REG: [crate::trade::adapters::registry::VenueAdapterRow; 1] =
    [crate::trade::adapters::registry::VenueAdapterRow::Adapter(&BOUND_LIVE)];

/// The same LIVE-bound probe on a row that resolves LIVE — the control: a `live` account's probe.
static BOUND_LIVE_AT_LIVE_READS: AtomicUsize = AtomicUsize::new(0);
static BOUND_LIVE_AT_LIVE: PlantedAdapter = PlantedAdapter {
    credential_probe: Some(|_| {
        Some(vike_bridge_core::venue_adapter::CredentialProbe::RecordsIdentity {
            client: Box::new(BalanceOnly {
                balance: Ok(Some(1.0)),
                reads: &BOUND_LIVE_AT_LIVE_READS,
            }),
            bound_tier: AccountTier::Live,
        })
    }),
    ..PlantedAdapter::new(vike_model::Venue::Ig, ARMED_LIVE)
};
static BOUND_LIVE_AT_LIVE_REG: [crate::trade::adapters::registry::VenueAdapterRow; 1] =
    [crate::trade::adapters::registry::VenueAdapterRow::Adapter(&BOUND_LIVE_AT_LIVE)];

/// THE TIER INTERLOCK, startup-probe half: a LIVE-bound `RecordsIdentity` probe for a `demo`
/// account is never built — in the map it would be a signed read against the real-money account
/// the tier forbids. `resolve` answered DEMO, and the other halves watch `resolve` and `start`,
/// neither reached by this leg. Nothing is mapped, read or recorded.
///
/// Control: the same probe on a row that resolves LIVE, for a `live` account, is probed, read
/// once, recorded at LIVE (the tier refused, not the probe's shape).
#[test]
fn a_probe_bound_to_the_live_tier_under_a_demo_tier_is_never_built() {
    let demo = all_venues_at(AccountTier::Demo);
    assert!(
        crate::trade::adapters::arming::would_go_live_under_policy(
            &BOUND_LIVE_REG,
            "oanda",
            &HashMap::new(),
            Some(&snapshot_of(&demo))
        ),
        "precondition: the planted row arms below `live`, so the tier gate lets it through"
    );
    let probes = authed_read_probes_with(
        &BOUND_LIVE_REG,
        &HashMap::new(),
        Some(&snapshot_of(&demo)),
        capture,
        None,
    );
    assert!(!probes.contains_key("oanda"), "a LIVE-bound probe for a demo account is refused");
    assert_eq!(BOUND_LIVE_READS.load(Ordering::SeqCst), 0, "no balance was read");
    assert!(recorded_for("oanda").is_empty(), "nothing was recorded");

    let probes = authed_read_probes_with(
        &BOUND_LIVE_AT_LIVE_REG,
        &HashMap::new(),
        Some(&snapshot_of(&all_live())),
        capture,
        None,
    );
    let probe = probes.get("ig").expect("for a `live` account the same probe is built");
    assert_eq!(probe(), Ok(()));
    assert_eq!(BOUND_LIVE_AT_LIVE_READS.load(Ordering::SeqCst), 1, "the balance was read");
    assert_eq!(
        recorded_for("ig"),
        vec![(
            "ig".to_string(),
            vike_model::accounts::account_keys::AccountLabel::Default,
            AccountTier::Live,
            true
        )],
        "recorded at the LIVE tier the credentials bind"
    );
}

static BOUND_DEMO_AT_LIVE_READS: AtomicUsize = AtomicUsize::new(0);
/// Resolves LIVE, then offers a probe BOUND to DEMO whatever it is handed — the no-downgrade
/// rule's startup shape (a bridge whose probe falls back to its demo keys for a `live` account).
static BOUND_DEMO_AT_LIVE: PlantedAdapter = PlantedAdapter {
    credential_probe: Some(|_| {
        Some(vike_bridge_core::venue_adapter::CredentialProbe::RecordsIdentity {
            client: Box::new(BalanceOnly {
                balance: Ok(Some(1.0)),
                reads: &BOUND_DEMO_AT_LIVE_READS,
            }),
            bound_tier: AccountTier::Demo,
        })
    }),
    ..PlantedAdapter::new(vike_model::Venue::Deribit, ARMED_LIVE)
};
static BOUND_DEMO_AT_LIVE_REG: [crate::trade::adapters::registry::VenueAdapterRow; 1] =
    [crate::trade::adapters::registry::VenueAdapterRow::Adapter(&BOUND_DEMO_AT_LIVE)];

/// THE NO-DOWNGRADE RULE, startup-probe half: a DEMO-bound probe for a `live` account is never
/// built — a live account never signs, or records an identity, at the demo tier.
#[test]
fn a_probe_bound_to_the_demo_tier_for_a_live_account_is_never_built() {
    let probes = authed_read_probes_with(
        &BOUND_DEMO_AT_LIVE_REG,
        &HashMap::new(),
        Some(&snapshot_of(&all_live())),
        capture,
        None,
    );
    assert!(!probes.contains_key("deribit"), "a DEMO-bound probe for a live account is refused");
    assert_eq!(BOUND_DEMO_AT_LIVE_READS.load(Ordering::SeqCst), 0, "no balance was read");
    assert!(recorded_for("deribit").is_empty(), "nothing was recorded");
}
