//! An operator's read through the lane, and the verbs after it: polymarket's Gamma refusal, the broker code length and the held listing.

use super::*;

// ---- an operator's read ----------------------------------------------------------------------------

/// A venue whose bridge answers an operator's read, recording the tier, the account and the kind it was
/// handed (so the test can see the lane built the inputs of THIS account, not another's).
struct Reads {
    asked: std::sync::Mutex<Vec<(AccountTier, Option<String>, vike_model::VenueReadKind)>>,
}

impl VenueAdapter for Reads {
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
    fn venue_read(
        &self,
        inputs: &AdapterInputs<'_>,
        kind: vike_model::VenueReadKind,
    ) -> Result<vike_model::VenueRead, vike_utility::errors::CarriedRefusal> {
        self.asked.lock().expect("asked").push((
            inputs.tier,
            inputs.account.text().map(str::to_string),
            kind,
        ));
        Ok(vike_model::VenueRead::Balance(vike_model::VenueReadBalance {
            asset: "USDT".to_string(),
            balance: 7.5,
            allowances: Vec::new(),
            other_assets: Vec::new(),
        }))
    }
}

static READS: Reads = Reads { asked: std::sync::Mutex::new(Vec::new()) };
static READS_REG: [VenueAdapterRow; 1] = [VenueAdapterRow::Adapter(&READS)];

/// **The lane forwards an operator's read to the registry bridge** with the inputs of THE target (its tier
/// and its account's label), builds nothing and starts nothing; a bridge that implements none answers the
/// one `not offered` sentence; a venue this build carries no adapter for is an error in words, and the bridge
/// is never asked. (An account the wire cannot spell never reaches the lane: the decode refuses it.)
#[test]
fn an_operators_read_reaches_the_bridge_with_the_targets_inputs_and_a_silent_bridge_is_not_offered()
{
    use vike_model::VenueReadKind::{Balance, OpenOrders};
    let policy = vike_tradehub_core::AdapterPolicy::default();
    let reading = lane(&READS_REG, &policy);
    let named = account_key("bybit#ALT");
    assert!(matches!(
        reading.venue_read(named, AccountTier::Live, Balance),
        Ok(vike_model::VenueRead::Balance(_))
    ));
    assert!(reading.venue_read(account_key("bybit"), AccountTier::Demo, OpenOrders).is_ok());
    assert_eq!(
        *READS.asked.lock().expect("asked"),
        [
            (AccountTier::Live, Some("ALT".to_string()), Balance),
            (AccountTier::Demo, None, OpenOrders)
        ]
    );

    // A bridge that offers none: the trait default's sentence, byte for byte.
    let silent = lane(&MIXED_REG, &policy);
    assert_eq!(
        silent.venue_read(account_key("binance"), AccountTier::Demo, OpenOrders),
        Err(vike_model::not_offered_words("binance", OpenOrders).into())
    );
    // A venue this build does not carry: words, and no bridge asked.
    let absent = silent.venue_read(account_key("ibkr"), AccountTier::Demo, Balance).unwrap_err();
    assert!(absent.text().contains("this build carries no adapter"), "{absent}");
    assert_eq!(READS.asked.lock().expect("asked").len(), 2, "the refusal never reached the bridge");
}

/// **A Gamma READ that failed is "not now", a refusal of the NAME is a verdict** (polymarket's market-name
/// resolution): decided by the bridge's variant (`MarketNameRefusal`), never by the words, so a verdict that
/// opens with `network:` stays a verdict; the node remembers a definitive refusal for a while but asks again
/// after a failed read.
#[test]
fn a_failed_gamma_read_is_not_a_verdict_on_the_name() {
    use vike_polymarket::catalog::market_ref::MarketNameRefusal;
    for read in ["network: http status: 429", "a keyset page with no `data`"] {
        let said =
            super::bridge_trade::unavailable_if_unread(MarketNameRefusal::Unread(read.to_string()));
        assert_eq!(said.code, SymbolPropertiesRefusalCode::ListUnavailable, "{said}");
        assert!(said.reason.starts_with("polymarket: ") && said.reason.ends_with(read), "{said}");
    }
    for verdict in [
        "network: Gamma lists no market with the slug `network:Yes`; check the spelling",
        "polymarket: the market `rain` is CLOSED (resolved), so none of its tokens can be traded any more",
    ] {
        let said = super::bridge_trade::unavailable_if_unread(MarketNameRefusal::Refused(
            verdict.to_string(),
        ));
        assert_eq!(
            said,
            super::symbol_facts::verdict(verdict),
            "a verdict is said as the bridge said it, coded a verdict"
        );
    }
}

/// **The broker code's LENGTH reaches the node, the code never does** (decision 0270): a lane whose deployment rows
/// hold a Binance code answers the code's length, logs nothing holding it, and the reply the session builds with it
/// carries no part of it, in `Debug` or on the wire. A venue whose attribution is not an order client id prefix (bybit's is a
/// header) and a lane with no code answer `0`, the fit for no code.
#[test]
fn the_broker_code_length_leaves_this_process_and_the_code_never_does() {
    const CODE: &str = "Zx9SeCRet7";
    let vars = HashMap::from([
        ("BINANCE_BROKER_CODE".to_string(), CODE.to_string()),
        ("BYBIT_BROKER_CODE".to_string(), CODE.to_string()),
    ]);
    let policy = vike_tradehub_core::AdapterPolicy::default();
    let coded =
        TradeLaneBridge::with_snapshot(&MIXED_REG, vars, super::testutil::snapshot_of(&policy));
    let binance = account_key("binance");
    let (len, events) =
        vike_log::capture::captured(|| coded.broker_code_len(binance, AccountTier::Demo, &start()));
    assert_eq!(usize::from(len), CODE.len());
    assert!(!format!("{events:?}").contains(CODE), "a log line held the code: {events:?}");
    let reply = vike_gatewayhub_client::proto::AdapterReply::Running {
        bound_tier: AccountTier::Demo,
        grid: None,
        contract_value: None,
        margin_mode: None,
        leg_grids: Vec::new(),
        reconcile: false,
        leverage_cap: None,
        account_currency: None,
        account_currency_assumed: false,
        native_time_release: false,
        broker_code_len: len,
    };
    assert!(!format!("{reply:?}").contains(CODE));
    assert!(!serde_json::to_string(&reply).expect("serialises").contains(CODE));
    assert_eq!(coded.broker_code_len(account_key("bybit"), AccountTier::Demo, &start()), 0);
    assert_eq!(
        lane(&MIXED_REG, &policy).broker_code_len(binance, AccountTier::Demo, &start()),
        0,
        "no code"
    );
}

/// **A running account's listing is kept as its venue's held list, and an empty read is not** (decision 0062's
/// decision 3, amended 2026-11-13): an empty list would answer the datahub as a venue that lists nothing. The venue
/// key is this test's own: the slot is process-wide.
#[test]
fn a_listing_the_facts_read_is_held_for_the_kept_list_and_an_empty_one_is_not() {
    const VENUE: &str = "hold-listing-test";
    super::bridge_trade::hold_listing(VENUE, &[]);
    assert_eq!(vike_catalog::held_list::held(VENUE), None, "an empty read holds nothing");
    // The slot key is the test's own; the row's venue is a real one (a slot stores rows as given).
    let row = vike_model::Instrument::new(
        vike_model::Venue::Sim,
        "EUR_USD",
        "EUR",
        "USD",
        vike_model::Contract::Fx(vike_model::ContractFx::default()),
    );
    super::bridge_trade::hold_listing(VENUE, std::slice::from_ref(&row));
    assert_eq!(vike_catalog::held_list::held(VENUE), Some(vec![row]));
}
