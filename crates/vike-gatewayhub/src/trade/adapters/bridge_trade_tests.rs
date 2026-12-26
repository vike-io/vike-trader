//! `TradeLaneBridge`'s own behaviour: what it adds to the moved venue half (the wire-shaped answers), over PLANTED
//! rows. The venue half's rules are `contract_tests/`, `exclusive_*tests` and `startup_tests/`; the real
//! bridges' arming is `tests/trade_roster/`.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use vike_execution::testing::account_key;

use vike_bridge_core::venue_adapter::{
    AdapterInputs, AdapterOutcome, AdapterRequest, ArmingNotRunningCause, ArmingResolution,
    ClockAuthentication, ClockDeclaration, VenueAdapter, VenueAdapterDeclaration,
    VenueAdapterExecutionOutcome, VenueAdapterExecutionRunning,
};
use vike_bridge_core::venue_adapter_fixture::{PLANTED_DECLARATION, PlantedAdapter};
use vike_gatewayhub_client::proto::{
    AdapterStart, CredentialGapWire, NetReadingWire, PROPERTIES_LIST_UNAVAILABLE,
    PROPERTIES_RATE_UNAVAILABLE, PreflightLegWire, PreflightStep, ServerTimeGapWire,
    SymbolPropertiesRefusalCode, SymbolPropertiesWire, VenueLinkWire,
};
use vike_model::ArmingBlock;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{AccountTier, ClockRisk};

use super::bridge_trade::TradeLaneBridge;
use super::probe::{clock_result, credential_result, network_result};
use super::registry::VenueAdapterRow;
use super::{assumed_currency, bridge_trade, symbol_facts, testutil};
use crate::trade::lane::{TradeLane, account_currency_wire};
use vike_model::{CredentialGap, NetReading};

/// A venue that is present, resolves paper for want of credentials and counts how often its bridge was asked
/// to speak for an account that will not start.
struct Speaks {
    spoke: AtomicUsize,
}

impl VenueAdapter for Speaks {
    fn venue(&self) -> vike_model::Venue {
        vike_model::Venue::Bybit
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        PLANTED_DECLARATION
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials)
    }
    fn start(&self, _req: AdapterRequest<'_>) -> AdapterOutcome {
        AdapterOutcome::paper()
    }
    fn report_not_running_account(&self, _inputs: &AdapterInputs<'_>) {
        self.spoke.fetch_add(1, Ordering::SeqCst);
    }
}

static SPEAKS: Speaks = Speaks { spoke: AtomicUsize::new(0) };
static SPEAKS_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&SPEAKS)];

static PLAIN: PlantedAdapter = PlantedAdapter::new(
    vike_model::Venue::Binance,
    ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
);
static MIXED_REG: [VenueAdapterRow; 2] = [
    VenueAdapterRow::Adapter(&PLAIN),
    VenueAdapterRow::FeatureAbsent { venue: vike_model::Venue::Ibkr, feature: "ibkr" },
];

fn lane(
    registry: &'static [VenueAdapterRow],
    policy: &vike_tradehub_core::AdapterPolicy,
) -> TradeLaneBridge {
    TradeLaneBridge::with_snapshot(registry, HashMap::new(), super::testutil::snapshot_of(policy))
}

fn start() -> AdapterStart {
    AdapterStart {
        rid: 1,
        symbol: "BTCUSDT".to_string(),
        declared_legs: Vec::new(),
        reconcile_enabled: false,
        takes_trigger: false,
        risk: None,
        market_slippage: None,
        halt_admit: vike_model::HaltAdmit::Admit,
        withhold: None,
        account_leverage: None,
        read_account_currency: false,
        route_key: vike_execution::testing::account_key("binance"),
    }
}

/// A start from a node that ARMED the conversion for the account (`read_account_currency`: demo, an exposure ceiling).
fn start_reading_currency() -> AdapterStart {
    AdapterStart { read_account_currency: true, ..start() }
}

fn events() -> vike_execution::EventSender {
    vike_execution::event_channel(8).0
}

/// `venues()` is a BUILD fact: the adapters this build carries, never a `FeatureAbsent` row.
#[test]
fn venues_are_the_adapter_rows_only() {
    let lane = lane(&MIXED_REG, &vike_tradehub_core::AdapterPolicy::default());
    assert_eq!(lane.venues(), [vike_model::Venue::Binance]);
}

/// The default account of a table with no rows has no row: the lane never guesses a tier.
#[test]
fn a_missing_row_is_no_account_row() {
    let lane = lane(&MIXED_REG, &vike_tradehub_core::AdapterPolicy::default());
    assert!(lane.account_tier(vike_execution::testing::account_key("binance")).is_err());
}

#[test]
fn the_tier_is_the_account_rows() {
    let policy = vike_tradehub_core::AdapterPolicy::default().with_account(
        "binance",
        &AccountLabel::Default,
        AccountTier::Demo,
    );
    let lane = lane(&MIXED_REG, &policy);
    assert_eq!(
        lane.account_tier(vike_execution::testing::account_key("binance")),
        Ok(AccountTier::Demo)
    );
}

/// **A row is followed by its id across a rename** (`row_of`, `row_label`): the row an account runs on is named by
/// its id, and after a rename that row carries its NEW label while the old label names no row. A paper tier,
/// another venue and an unknown id name nothing.
#[test]
fn a_row_is_followed_by_its_id_across_a_rename() {
    let row = |label: &str| vike_secrets::AccountRow {
        id: 2,
        venue: "binance".to_string(),
        tier: AccountTier::Demo,
        label: Some(label.to_string()),
        venue_account_id: None,
        parent_id: None,
        active: true,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: vike_secrets::fixture_account_symbol("binance").map(str::to_string),
        margin_mode: None,
        facts: Default::default(),
    };
    let policy = |label| vike_tradehub_core::AdapterPolicy::default().with_account_row(row(label));
    let before = lane(&MIXED_REG, &policy("OLD"));
    assert_eq!(before.row_of(account_key("binance#OLD"), AccountTier::Demo), Some(2));
    assert_eq!(before.row_of(account_key("binance#OLD"), AccountTier::Paper), None);
    let after = lane(&MIXED_REG, &policy("NEW"));
    assert_eq!(
        after.account_tier(vike_execution::testing::account_key("binance#OLD")),
        Err(ArmingBlock::NoAccountRow)
    );
    assert_eq!(
        after.row_label(vike_model::Venue::Binance, 2),
        Some(AccountLabel::parse("NEW").expect("a label"))
    );
    assert_eq!(
        after.account_tier(vike_execution::testing::account_key("binance#NEW")),
        Ok(AccountTier::Demo)
    );
    assert_eq!(after.row_label(vike_model::Venue::Bybit, 2), None);
    assert_eq!(after.row_label(vike_model::Venue::Binance, 3), None);
}

/// A start on a venue this build does not carry is a refusal in the word of the block, never a paper stand-in.
#[test]
fn a_start_on_an_absent_venue_is_a_refusal_in_words() {
    let policy = vike_tradehub_core::AdapterPolicy::default();
    let lane = lane(&MIXED_REG, &policy);
    let absent = lane
        .start_adapter(account_key("ibkr"), AccountTier::Demo, &start(), events(), None)
        .expect_err("ibkr is not carried");
    assert_eq!(absent.block, ArmingBlock::FeatureAbsent);
}

/// **A (re)start of the account's adapter is a new lifetime for its kept leverage caps**
/// (`TradeLane::leverage_cap` keeps a confirmed figure until then): the next ask reads the venue again,
/// and an ask before the restart does not.
#[test]
fn a_start_forgets_the_accounts_kept_leverage_capabilities() {
    let policy = vike_tradehub_core::AdapterPolicy::default();
    let lane = lane(&MIXED_REG, &policy);
    let reads = std::cell::Cell::new(0);
    let ask = || {
        lane.leverage_capabilities_for_test()
            .confirmed("", AccountTier::Demo, "BTC", 10.0, || {
                reads.set(reads.get() + 1);
                Ok(10.0)
            })
            .expect("confirmed")
    };
    ask();
    ask();
    assert_eq!(reads.get(), 1, "a re-ask while the adapter lives reads nothing");
    // even a refused start is a new attempt: nothing kept from before it is trusted
    let _ = lane.start_adapter(account_key("ibkr"), AccountTier::Demo, &start(), events(), None);
    ask();
    assert_eq!(reads.get(), 2, "the next ask after a start reads the venue again");
}

/// An account that does not arm is NOT RUNNING with its block as a word AND a sentence an operator can act
/// on (the account row's remedy), not an empty string.
#[test]
fn a_refusal_carries_the_blocks_sentence() {
    let policy = vike_tradehub_core::AdapterPolicy::default().with_account(
        "binance",
        &AccountLabel::Default,
        AccountTier::Demo,
    );
    let lane = lane(&MIXED_REG, &policy);
    let refusal = lane
        .start_adapter(account_key("binance"), AccountTier::Demo, &start(), events(), None)
        .expect_err("no credentials, so the planted bridge resolves paper");
    assert_eq!(refusal.block, ArmingBlock::NoCredentials);
    assert!(refusal.refusal_text.contains("binance"), "{}", refusal.refusal_text);
    assert_ne!(refusal.refusal_text, refusal.block.word());
}

/// The first arming table of a process says what each bridge has to say about the accounts that will not
/// start, ONCE; the quiet table never does.
#[test]
fn the_not_running_report_is_said_once_per_process_by_the_first_arming_table() {
    let policy = vike_tradehub_core::AdapterPolicy::default().with_account(
        "bybit",
        &AccountLabel::Default,
        AccountTier::Demo,
    );
    let lane = lane(&SPEAKS_REG, &policy);
    let before = SPEAKS.spoke.load(Ordering::SeqCst);
    let _ = lane.arming_table_quiet();
    assert_eq!(SPEAKS.spoke.load(Ordering::SeqCst), before, "the quiet table says nothing");
    let _ = lane.arming_table();
    let once = SPEAKS.spoke.load(Ordering::SeqCst);
    assert_eq!(once, before + 1, "the first table speaks for the one account that will not start");
    let _ = lane.arming_table();
    assert_eq!(SPEAKS.spoke.load(Ordering::SeqCst), once, "…and only once");
}

/// An armed venue whose `start` counts the times its bridge was asked, and comes up empty.
struct Counting {
    started: AtomicUsize,
}

impl VenueAdapter for Counting {
    fn venue(&self) -> vike_model::Venue {
        vike_model::Venue::Ig
    }
    fn declaration(&self) -> VenueAdapterDeclaration {
        VenueAdapterDeclaration { addresses_accounts: true, ..PLANTED_DECLARATION }
    }
    fn resolve(&self, _inputs: &AdapterInputs<'_>) -> ArmingResolution {
        ArmingResolution::Armed { tier: AccountTier::Demo, held_below_live: None }
    }
    fn start(&self, _req: AdapterRequest<'_>) -> AdapterOutcome {
        self.started.fetch_add(1, Ordering::SeqCst);
        AdapterOutcome::paper()
    }
}

static COUNTING: Counting = Counting { started: AtomicUsize::new(0) };
static COUNTING_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&COUNTING)];

/// **A start on a snapshot whose `venue_setting` rows could not be read is refused in words and never
/// reaches the bridge** (review 15, finding 6): the empty map such a read leaves is not "no rows". The
/// control: the same lane over a snapshot that read its table reaches the bridge's `start`.
#[test]
fn a_start_on_unread_venue_settings_is_refused_and_the_bridge_is_not_asked() {
    let policy = vike_tradehub_core::AdapterPolicy::default().with_account(
        "ig",
        &AccountLabel::Default,
        AccountTier::Demo,
    );
    let ig = account_key("ig");

    let before = COUNTING.started.load(Ordering::SeqCst);
    let read = lane(&COUNTING_REG, &policy);
    let _ = read.start_adapter(ig, AccountTier::Demo, &start(), events(), None);
    assert_eq!(
        COUNTING.started.load(Ordering::SeqCst),
        before + 1,
        "control: a table that was read reaches the bridge"
    );

    let mut snapshot = super::testutil::snapshot_of(&policy);
    snapshot.venue_settings_unread = Some("the settings database is locked".to_string());
    let unread = TradeLaneBridge::with_snapshot(&COUNTING_REG, HashMap::new(), snapshot);
    let refusal = unread
        .start_adapter(ig, AccountTier::Demo, &start(), events(), None)
        .expect_err("a start on defaults the operator did not choose is refused");
    assert_eq!(refusal.block, ArmingBlock::AdapterFailed);
    assert!(
        refusal.refusal_text.contains("venue_setting") && refusal.refusal_text.contains("locked"),
        "the reason is named: {}",
        refusal.refusal_text
    );
    assert_eq!(
        COUNTING.started.load(Ordering::SeqCst),
        before + 1,
        "the bridge was not asked to start on built-in defaults"
    );
}

/// A lane whose PUBLIC list is a trap: alpaca's facts must never be asked of it. Its addresses are the
/// release seed's, as a seeded box's are.
/// ig's refusal of an account with no credentials, whether it asks plainly or converting:
/// `TradeLaneBridge::ig_account_source`'s words, before any login.
const IG_HOLDS_NO_CREDENTIALS: &str = "ig: this account holds no usable credentials (API_KEY, \
     IDENTIFIER and PASSWORD), so no epic is looked up for it";

fn facts_lane(registry: &'static [VenueAdapterRow]) -> TradeLaneBridge {
    use super::symbol_facts::SymbolPropertiesCache;
    let policy = vike_tradehub_core::AdapterPolicy {
        venue_settings: vike_secrets::venue_setting::seeded_venue_settings(),
        ..vike_tradehub_core::AdapterPolicy::default()
    };
    lane(registry, &policy).with_symbol_facts(std::sync::Arc::new(SymbolPropertiesCache::new(
        std::sync::Arc::new(|venue| Err(format!("{venue}: the public list must not be asked for"))),
    )))
}

static OANDA: PlantedAdapter = PlantedAdapter::new(
    vike_model::Venue::Oanda,
    ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
);
static OANDA_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&OANDA)];

static IG: PlantedAdapter = PlantedAdapter::new(
    vike_model::Venue::Ig,
    ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
);
static IG_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&IG)];

#[cfg(feature = "ibkr")]
static IBKR: PlantedAdapter = PlantedAdapter::new(
    vike_model::Venue::Ibkr,
    ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
);
#[cfg(feature = "ibkr")]
static IBKR_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&IBKR)];

static DUKASCOPY: PlantedAdapter = PlantedAdapter::new(
    vike_model::Venue::Dukascopy,
    ArmingResolution::NotRunning(ArmingNotRunningCause::NoCredentials),
);
static DUKASCOPY_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&DUKASCOPY)];

#[cfg(test)]
mod preflight;
// ---- the supervised link (decision 0164 verdict 7(b)) -------------------------------------------------------
#[cfg(test)]
mod currency;
#[cfg(test)]
mod keyed_facts;
#[cfg(test)]
mod link_watch;
#[cfg(test)]
mod listed_facts;
#[cfg(test)]
mod operator_read;
