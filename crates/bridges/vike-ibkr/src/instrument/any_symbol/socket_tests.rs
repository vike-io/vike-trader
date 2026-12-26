//! The socket any-symbol lookup offline: the rows' words, the refusals that dial nothing, a silent gateway, and the kept base currency.

use std::time::Instant;

use ibapi::contracts::{Expiry, PriceIncrement};
use vike_venues::IbkrBackend;

use super::*;
use crate::refusals::RefusalIbkrSymbolId;
use crate::transport::socket::socket_tests::{QUICK, TEST_BOUND, silent_gateway};

/// An ask's bound a test of "no dial, no wait" hands it: a dial or a wait would take it (or `ibapi`'s own 30 s),
/// far past [`QUICK`], so only the defect misses that bound and a slow box does not.
const LONG_ASK: Duration = Duration::from_secs(60);

fn description(
    conid: i32,
    symbol: &str,
    kind: SecurityType,
    currency_value: &str,
) -> ContractDescription {
    ContractDescription {
        contract: Contract {
            contract_id: conid,
            symbol: Symbol::from(symbol),
            security_type: Some(kind),
            primary_exchange: Exchange::from("NASDAQ"),
            currency: Currency::from(currency_value),
            ..Contract::default()
        },
        derivative_security_types: vec![SecurityType::Option],
    }
}

/// The ibapi rows reach the seam in IB's own words: the secType as its wire code, the exchange and
/// currency as text, the optional size rules kept optional, the rule ids as their numbers' text (ibapi 6 parses them).
/// A secType or multiplier the gateway did not send (ibapi 6's `None`) is the empty word ibapi 5 decoded it as.
#[test]
fn ibapi_rows_map_into_the_seams_words() {
    let row = match_row(&description(265_598, "AAPL", SecurityType::Stock, "USD"));
    assert_eq!(
        row,
        MatchRow {
            conid: 265_598,
            symbol: "AAPL".into(),
            sec_type: "STK".into(),
            primary_exchange: "NASDAQ".into(),
            currency: "USD".into(),
        }
    );
    assert_eq!(match_row(&description(1, "ES", SecurityType::Future, "USD")).sec_type, "FUT");
    let mut unset = description(2, "X", SecurityType::Stock, "USD");
    unset.contract.security_type = None;
    assert_eq!(match_row(&unset).sec_type, "", "no secType sent: no class, as ibapi 5 read it");

    let details = ContractDetails {
        contract: Contract {
            contract_id: 265_598,
            symbol: Symbol::from("AAPL"),
            security_type: Some(SecurityType::Stock),
            currency: Currency::from("USD"),
            multiplier: None,
            ..Contract::default()
        },
        price_magnifier: 100,
        min_tick: 0.01,
        min_size: None,
        size_increment: Some(1.0),
        market_rule_ids: vec![26, 26],
        ..ContractDetails::default()
    };
    let row = details_row(&details);
    assert_eq!((row.conid, row.sec_type.as_str(), row.currency.as_str()), (265_598, "STK", "USD"));
    assert_eq!((row.min_tick, row.min_size, row.size_increment), (0.01, None, Some(1.0)));
    assert_eq!(row.price_magnifier, 100, "the gateway's own word reaches the check");
    assert_eq!(row.market_rule_ids, ["26", "26"]);
    assert_eq!(row.multiplier, "", "no multiplier sent: a share's, as ibapi 5 read it");
    assert_eq!(row.routed_rule_id, None, "no valid exchanges sent: no rule pairs with SMART");
    let routed = ContractDetails {
        valid_exchanges: vec!["NYSE".into(), "SMART".into()],
        market_rule_ids: vec![26, 27],
        ..details.clone()
    };
    assert_eq!(details_row(&routed).routed_rule_id, Some(27), "the rule paired with SMART");

    let rule = MarketRule {
        market_rule_id: 26,
        price_increments: vec![
            PriceIncrement { low_edge: 0.0, increment: 0.0001 },
            PriceIncrement { low_edge: 1.0, increment: 0.01 },
        ],
    };
    assert_eq!(
        price_bands(&rule),
        [
            PriceBand { low_edge: 0.0, increment: 0.0001 },
            PriceBand { low_edge: 1.0, increment: 0.01 }
        ]
    );
}

/// A name the grammar or the currency fence refuses never dials: the gateway here is a closed port.
#[test]
fn a_refused_name_dials_nothing() {
    let (_gateway, config) = silent_gateway();
    let source = IbkrPropertiesSource::new(config);
    let began = Instant::now();
    for name in ["AAPL", "EUR.IDEALPRO.USD", "VOD.SMART.GBP"] {
        let got = source.facts_within(name, "USD", LONG_ASK);
        assert!(matches!(got, Err(IbkrPropertiesError::Refused(_))), "{name}: {got:?}");
    }
    assert!(began.elapsed() < QUICK, "refused without dialling: {:?}", began.elapsed());
}

/// A cpapi account is refused by name and nothing is dialled (a cpapi box opens no ibapi socket).
#[test]
fn a_cpapi_account_is_refused_by_name() {
    let (_gateway, mut config) = silent_gateway();
    config.backend = IbkrBackend::Cpapi;
    let got = IbkrPropertiesSource::new(config).facts_within("AAPL.SMART.USD", "USD", TEST_BOUND);
    let Err(IbkrPropertiesError::Refused(why)) = got else {
        panic!("expected a refusal, got {got:?}")
    };
    assert_eq!(why.id(), RefusalIbkrSymbolId::CpapiBackend, "{why}");
}

/// A gateway that takes the connection and never answers ends in "unavailable" within the bound.
#[test]
fn a_silent_gateway_is_unavailable_within_the_bound() {
    let (_gateway, config) = silent_gateway();
    let began = Instant::now();
    let got = IbkrPropertiesSource::new(config).facts_within("AAPL.SMART.USD", "USD", TEST_BOUND);
    assert!(matches!(got, Err(IbkrPropertiesError::Unavailable(_))), "{got:?}");
    assert!(began.elapsed() < QUICK, "waited {:?}", began.elapsed());
}

/// A printed source names the gateway and not the IB account number its config carries.
#[test]
fn a_printed_source_does_not_name_the_account() {
    let (_gateway, mut config) = silent_gateway();
    config.account = "DU1234567".into();
    let (host, port) = (config.host.clone(), config.port);
    let printed = format!(
        "{:?} {:#?}",
        IbkrPropertiesSource::new(config.clone()),
        IbkrPropertiesSource::new(config)
    );
    assert!(!printed.contains("DU1234567"), "{printed}");
    assert!(printed.contains(&format!("{host}:{port}")), "it still names the gateway: {printed}");
}

/// A minor-unit currency (GBP, ILS, ZAR) is refused by name before any dial, whether or not it is the base's
/// own; a bad name is refused before any dial too. The gateway here is a closed port.
#[test]
fn a_rate_read_for_a_minor_unit_currency_or_a_bad_name_dials_nothing() {
    let (_gateway, config) = silent_gateway();
    let source = IbkrPropertiesSource::new(config);
    let began = Instant::now();
    for currency in ["GBP", " gbp ", "ILS", "ZAR"] {
        let got = source.rate_for_within(&source.scope(), currency, LONG_ASK);
        let Err(IbkrPropertiesError::Refused(why)) = got else { panic!("{currency}: {got:?}") };
        assert_eq!(why.id(), RefusalIbkrSymbolId::MinorUnitCurrency, "{currency}: {why}");
    }
    let got = source.facts_any_currency_within(&source.scope(), "EUR.IDEALPRO.USD", LONG_ASK);
    let Err(IbkrPropertiesError::Refused(why)) = got else { panic!("{got:?}") };
    assert_eq!(why.id(), RefusalIbkrSymbolId::ForexIsNotAStock, "{why}");
    assert!(began.elapsed() < QUICK, "refused without dialling: {:?}", began.elapsed());
}

/// A cpapi account is refused by name on every new read, and nothing is dialled.
#[test]
fn a_cpapi_account_is_refused_by_name_on_the_rate_reads_too() {
    let (_gateway, mut config) = silent_gateway();
    config.backend = IbkrBackend::Cpapi;
    let source = IbkrPropertiesSource::new(config);
    for got in [
        source.rate_for_within(&source.scope(), "EUR", TEST_BOUND).map(|_| ()),
        source.account_base_currency_within(TEST_BOUND).map(|_| ()),
        source.facts_any_currency_within(&source.scope(), "SAP.SMART.EUR", TEST_BOUND).map(|_| ()),
    ] {
        let Err(IbkrPropertiesError::Refused(why)) = got else {
            panic!("expected a refusal, got {got:?}")
        };
        assert_eq!(why.id(), RefusalIbkrSymbolId::CpapiBackend, "{why}");
    }
}

/// A gateway that takes the connection and never answers ends every new read in "unavailable" within the
/// bound: never a base currency, never a rate.
#[test]
fn a_silent_gateway_gives_no_base_currency_and_no_rate() {
    let (_gateway, config) = silent_gateway();
    let source = IbkrPropertiesSource::new(config);
    let began = Instant::now();
    let got = source.rate_for_within(&source.scope(), "EUR", TEST_BOUND);
    assert!(matches!(got, Err(IbkrPropertiesError::Unavailable(_))), "{got:?}");
    let got = source.account_base_currency_within(TEST_BOUND);
    assert!(matches!(got, Err(IbkrPropertiesError::Unavailable(_))), "{got:?}");
    assert!(source.base.lock().unwrap().is_none(), "nothing was kept");
    assert_eq!(source.remembered_base(), None, "nothing is remembered either");
    assert!(began.elapsed() < QUICK * 2, "waited {:?}", began.elapsed());
}

/// The kept base currency answers while it is fresh and not once its keep has run out; nothing kept is
/// nothing answered. What the source REMEMBERS has no age: a stock quoted in it needs no connection.
#[test]
fn a_kept_base_currency_is_used_while_fresh_and_a_stale_one_is_not() {
    let kept = Mutex::new(None);
    assert_eq!(fresh_base(&kept, BASE_KEEP), None);
    assert_eq!(known_base(&kept), None);
    *kept.lock().unwrap() = Some((
        Instant::now(),
        AccountCurrency::Stated(vike_model::Asset::from_word("EUR").unwrap()),
    ));
    assert_eq!(fresh_base(&kept, BASE_KEEP).as_deref(), Some("EUR"));
    assert_eq!(fresh_base(&kept, Duration::ZERO), None, "a keep of no time keeps nothing");
    assert_eq!(known_base(&kept).as_deref(), Some("EUR"), "but it is still the one remembered");
}

/// **The rate path knows an assumed currency from a stated one** (A32, decision 0189's "Not built"): a summary
/// that states none is USD, ASSUMED, when no base was ever stated; it is kept for [`BASE_KEEP`] like a read (no
/// second summary request inside it), is NEVER remembered as the engine's anchor (the gatewayhub's start would take
/// it for a statement) and never short-circuits a start's read; and the first STATEMENT replaces it with no
/// "changed" refusal, after which a differing stated base is refused again.
#[test]
fn a_silent_summary_is_an_assumed_usd_that_the_first_statement_replaces() {
    let kept = Mutex::new(None);
    let no_row = || RefusalIbkrSymbol::SummaryNoRow { tag: "NetLiquidation".into() };
    let silent = || Err(IbkrPropertiesError::Unavailable(no_row()));
    assert_eq!(base_or_assumed(&kept, silent()).as_deref(), Ok("USD"), "nothing stated: USD");
    assert_eq!(fresh_assumed(&kept, BASE_KEEP).as_deref(), Some("USD"), "kept as assumed");
    assert_eq!(fresh_assumed(&kept, Duration::ZERO), None, "and aged out like a read");
    assert_eq!(fresh_base(&kept, BASE_KEEP), None, "an assumption is not a statement");
    assert_eq!(known_base(&kept), None, "nor the anchor the source remembers");
    assert!(
        matches!(base_or_assumed(&kept, silent()), Ok(ref usd) if usd == "USD"),
        "a second silent read stays the assumption"
    );

    assert_eq!(
        base_or_assumed(&kept, Ok(" eur ".into())).as_deref(),
        Ok("EUR"),
        "a statement replaces the assumption: no \"changed\" refusal"
    );
    assert_eq!(known_base(&kept).as_deref(), Some("EUR"));
    assert_eq!(fresh_assumed(&kept, BASE_KEEP), None, "no longer assumed");
    let Err(IbkrPropertiesError::Refused(why)) = base_or_assumed(&kept, Ok("GBP".into())) else {
        panic!("a differing STATED base is still refused")
    };
    assert_eq!(
        why,
        RefusalIbkrSymbol::BaseCurrencyChanged { read: "GBP".into(), was: "EUR".into() }
    );
}

/// **A base the venue stated is never downgraded to an assumption** (the gatewayhub's `assumed_currency` rule): a
/// silent summary over a stated base stays "not now", and a refusal (a summary naming no single currency) is
/// never filled in.
#[test]
fn a_stated_base_is_never_downgraded_and_a_refusal_is_never_filled_in() {
    let kept = Mutex::new(Some((
        Instant::now(),
        AccountCurrency::Stated(vike_model::Asset::from_word("EUR").unwrap()),
    )));
    let no_row = || RefusalIbkrSymbol::SummaryNoRow { tag: "NetLiquidation".into() };
    let got = base_or_assumed(&kept, Err(IbkrPropertiesError::Unavailable(no_row())));
    assert_eq!(got, Err(IbkrPropertiesError::Unavailable(no_row())));
    assert_eq!(known_base(&kept).as_deref(), Some("EUR"), "still the stated one");

    let kept = Mutex::new(None);
    let two = || RefusalIbkrSymbol::SummaryManyCurrencies {
        count: 2,
        currencies: "USD, EUR".into(),
        tag: "NetLiquidation".into(),
    };
    let got = base_or_assumed(&kept, Err(IbkrPropertiesError::Refused(two())));
    assert_eq!(got, Err(IbkrPropertiesError::Refused(two())));
    assert!(kept.lock().unwrap().is_none(), "a refusal assumes nothing");
}

/// A read that disagrees with the base currency the source kept is REFUSED (the engine's ledger is anchored
/// to the first and every rate would be in a currency it does not count in); a start's read is the new anchor
/// and replaces it; the same value just refreshes the keep.
#[test]
fn a_base_currency_that_changed_is_refused_unless_it_is_a_start() {
    let kept = Mutex::new(None);
    assert_eq!(
        keep_base(&kept, "USD".into(), false).as_deref(),
        Ok("USD"),
        "the first read stands"
    );
    assert_eq!(keep_base(&kept, " usd ".into(), false).as_deref(), Ok("USD"), "the same word");
    let Err(IbkrPropertiesError::Refused(why)) = keep_base(&kept, "EUR".into(), false) else {
        panic!("a different base is refused")
    };
    assert_eq!(
        why,
        RefusalIbkrSymbol::BaseCurrencyChanged { read: "EUR".into(), was: "USD".into() }
    );
    assert_eq!(known_base(&kept).as_deref(), Some("USD"), "the refused read kept nothing");
    assert_eq!(keep_base(&kept, "EUR".into(), true).as_deref(), Ok("EUR"), "a start re-anchors");
    assert_eq!(known_base(&kept).as_deref(), Some("EUR"));
}

/// The data dials a gateway's gate has admitted: what an ask spent of the lane's hourly budget.
fn dials_spent(config: &IbkrConfig) -> usize {
    crate::transport::gateway_gate::gate_for(&format!("{}:{}", config.host, config.port))
        .data_dials_spent()
}

/// A euro rate read from `EUR.USD`, with that pair beside it.
fn eur_rate() -> (QuoteRate, String) {
    let rate = QuoteRate {
        quote_currency: vike_model::Asset::from_word("EUR").unwrap(),
        account_per_quote: vike_model::AccountPerQuote::new(1.10).unwrap(),
        as_of_ms: 1_700_000_000_000,
    };
    (rate, "EUR.USD".into())
}

/// **A stock quoted in the base currency the source already knows costs NO dial** (it needs no rate, the
/// answer is "your own money"): before this a USD stock on a USD account dialled the gateway to be told so.
/// The gateway here is a silent port, so a dial would be counted (and would time out).
#[test]
fn a_stock_in_the_known_base_currency_spends_no_dial() {
    let (_gateway, config) = silent_gateway();
    let source = IbkrPropertiesSource::new(config.clone());
    *source.base.lock().unwrap() = Some((
        Instant::now(),
        AccountCurrency::Stated(vike_model::Asset::from_word("USD").unwrap()),
    ));
    let began = Instant::now();
    let got = source.rate_for_within(&source.scope(), " usd ", TEST_BOUND);
    assert_eq!(got, Ok(RateAnswer { base: "USD".into(), rate: None }));
    assert_eq!(dials_spent(&config), 0);
    assert!(began.elapsed() < QUICK, "answered from what is kept: {:?}", began.elapsed());
}

/// **A rate read a moment ago is served to the next ask for the same currency, with no dial**: one forex
/// read per currency, not per symbol. An older read, or one expressed in another base, is not served.
#[test]
fn a_rate_read_inside_its_keep_is_reused_for_the_currency_and_costs_no_dial() {
    let (_gateway, config) = silent_gateway();
    let source = IbkrPropertiesSource::new(config.clone());
    *source.base.lock().unwrap() = Some((
        Instant::now(),
        AccountCurrency::Stated(vike_model::Asset::from_word("USD").unwrap()),
    ));
    source.rates.note("EUR", &Ok(("USD".to_string(), eur_rate())));
    let got = source.rate_for_within(&source.scope(), "EUR", TEST_BOUND).expect("served");
    assert_eq!(got, RateAnswer { base: "USD".into(), rate: Some(eur_rate()) });
    assert_eq!(dials_spent(&config), 0);

    assert_eq!(fresh_rate(&source.rates, "USD", "EUR"), Some(eur_rate()));
    assert_eq!(fresh_rate(&source.rates, "GBP", "EUR"), None, "another base's rate");
    assert_eq!(fresh_rate(&source.rates, "USD", "JPY"), None, "another currency");
    let aged = QuoteRateMemory::new(QuoteRateMemoryConfig { reuse: Duration::ZERO, ..RATES_KEPT });
    aged.note("EUR", &Ok(("USD".to_string(), eur_rate())));
    assert_eq!(fresh_rate(&aged, "USD", "EUR"), None, "aged out");
}

/// **An account that never converts costs what it cost before**: the plain lookup (the path of an account with
/// no exposure ceiling) makes one dial, and nothing here reads the account's currency. The several reads of a
/// converting ask spend ONE dial between them: once a silent gateway has taken it (and backed the lane off),
/// the rest of the ask spends nothing more.
#[test]
fn the_plain_lookup_costs_one_dial_and_a_converting_ask_costs_one_between_its_reads() {
    let (_gateway, config) = silent_gateway();
    let plain = IbkrPropertiesSource::new(config.clone());
    let _ = plain.facts_within("AAPL.SMART.USD", "USD", TEST_BOUND);
    assert_eq!(dials_spent(&config), 1, "the old path: one dial");
    assert_eq!(plain.remembered_base(), None, "and the account's currency was never read");

    let (_gateway, config) = silent_gateway();
    let source = IbkrPropertiesSource::new(config.clone());
    let ask = source.scope();
    for _ in 0..2 {
        let _ = source.facts_any_currency_within(&ask, "SAP.SMART.EUR", TEST_BOUND);
        let _ = source.rate_for_within(&ask, "EUR", TEST_BOUND);
    }
    assert_eq!(dials_spent(&config), 1, "four reads, one dial");
}

/// **A rate read that failed is not repeated for a few seconds** (finding 2 of the second IBKR currency review):
/// per currency, only an unavailable read (not a refusal), forgotten when the currency answers, aged out
/// after [`RATE_FAIL_KEEP`].
#[test]
fn a_failed_rate_read_is_remembered_per_currency_for_a_few_seconds() {
    let kept = QuoteRateMemory::new(FAILURES_KEPT);
    assert_eq!(recent_failure(&kept, "EUR"), None);
    let silent = RefusalIbkrSymbol::NoTwoSidedQuote { millis: 6_000 };
    let unavailable = Err(IbkrPropertiesError::Unavailable(silent.clone()));
    note_rate_outcome(&kept, "EUR", &unavailable);
    let why = recent_failure(&kept, "EUR").expect("remembered");
    assert!(
        matches!(&why, RefusalIbkrSymbol::RateReadFailedRecently { why: words, .. } if *words == silent.to_string()),
        "{why}"
    );
    assert_eq!(recent_failure(&kept, "JPY"), None, "another currency asks");
    let aged =
        QuoteRateMemory::new(QuoteRateMemoryConfig { failed: Duration::ZERO, ..FAILURES_KEPT });
    note_rate_outcome(&aged, "EUR", &unavailable);
    assert_eq!(recent_failure(&aged, "EUR"), None, "aged out");

    let no_pair = RefusalIbkrSymbol::NoForexPair {
        quote: "JPY".into(),
        account: "USD".into(),
        base: "USD".into(),
        counter: "JPY".into(),
    };
    note_rate_outcome(&kept, "JPY", &Err(IbkrPropertiesError::Refused(no_pair)));
    assert_eq!(recent_failure(&kept, "JPY"), None, "a refusal is not kept");
    note_rate_outcome(&kept, "EUR", &Ok(RateAnswer { base: "USD".into(), rate: None }));
    assert_eq!(recent_failure(&kept, "EUR"), None, "an answer clears it");
}

/// The second ask for a currency whose read just failed answers at once, dials nothing and waits for nothing:
/// the gateway here is silent, so any dial would be counted and would take the bound.
#[test]
fn a_currency_whose_read_just_failed_is_answered_without_a_dial() {
    let (_gateway, config) = silent_gateway();
    let source = IbkrPropertiesSource::new(config.clone());
    *source.base.lock().unwrap() = Some((
        Instant::now(),
        AccountCurrency::Stated(vike_model::Asset::from_word("USD").unwrap()),
    ));
    note_rate_outcome(
        &source.failures,
        "EUR",
        &Err(IbkrPropertiesError::Unavailable(RefusalIbkrSymbol::PairReadFailed {
            base: "EUR".into(),
            counter: "USD".into(),
            why: "no two-sided quote".into(),
        })),
    );
    let began = Instant::now();
    let got = source.rate_for_within(&source.scope(), "EUR", LONG_ASK);
    let Err(IbkrPropertiesError::Unavailable(why)) = got else { panic!("{got:?}") };
    assert!(
        matches!(
            &why,
            RefusalIbkrSymbol::RateReadFailedRecently { why: words, .. } if words == "EUR.USD: no two-sided quote"
        ),
        "{why}"
    );
    assert_eq!(dials_spent(&config), 0);
    assert!(began.elapsed() < QUICK, "{:?}", began.elapsed());
}

/// **An ask's bound is TOTAL** (finding 4 of the second IBKR currency review): while another ask's dial holds
/// the session (a silent gateway takes the dial's whole bound), a second ask waits for it only as long as ITS
/// OWN bound allows, then answers "unavailable" with nothing dialled and none of the lane's hourly dials
/// spent. Before, it queued on the session's lock for as long as that dial took and only then began its own
/// bound, which an adapter's start (it bounds the base-currency read at 8 s with its lock held) paid for.
#[test]
fn an_ask_does_not_queue_behind_another_asks_dial_past_its_own_bound() {
    let (_gateway, config) = silent_gateway();
    let first = Arc::new(IbkrPropertiesSource::new(config.clone()));
    // The first holds the session past `QUICK` (its bound, or `ibapi`'s own 30 s): a second ask that queued behind
    // it would miss the bound below, and a slow box would not.
    let holder = {
        let first = Arc::clone(&first);
        std::thread::spawn(move || first.account_base_currency_within(LONG_ASK))
    };
    let began = Instant::now();
    while dials_spent(&config) < 1 {
        assert!(began.elapsed() < Duration::from_secs(10), "the first ask never dialled");
        std::thread::sleep(Duration::from_millis(5));
    }
    let second = IbkrPropertiesSource::new(config.clone());
    let asked = Instant::now();
    let got = second.account_base_currency_within(TEST_BOUND);
    assert!(matches!(got, Err(IbkrPropertiesError::Unavailable(_))), "{got:?}");
    assert!(
        asked.elapsed() < QUICK,
        "the second ask ended at its own bound, not behind the first's dial: {:?}",
        asked.elapsed()
    );
    assert_eq!(dials_spent(&config), 1, "the second ask dialled nothing");
    drop(holder); // left to its silent gateway: joining would wait out the first ask's bound
}

/// The source is kept while the account's connection is the same and replaced when it changes.
#[test]
fn a_source_serves_its_own_connection_only() {
    let (_gateway, config) = silent_gateway();
    let source = IbkrPropertiesSource::new(config.clone());
    assert!(source.serves(&config));
    for change in [
        |c: &mut IbkrConfig| c.port += 1,
        |c: &mut IbkrConfig| c.host = "<host>".into(),
        |c: &mut IbkrConfig| c.account = "DU1".into(),
        |c: &mut IbkrConfig| c.data_client_id += 1,
        |c: &mut IbkrConfig| c.client_id += 5,
    ] {
        let mut other = config.clone();
        change(&mut other);
        assert!(!source.serves(&other));
    }
}

/// The ibapi details row of the captured ES December 2026 contract reaches the forex and futures seam in IB's own
/// words: the secType as its wire code, the multiplier as sent, the day from `realExpirationDate` (IB sent the
/// contract's own `lastTradeDateOrContractMonth` as `20261218 08:30:00 US/Central`: ibapi 6 keeps its date there and
/// moves the time to `last_trade_time`), the size rules kept optional.
#[test]
fn a_captured_future_row_maps_into_the_class_seam() {
    let details = ContractDetails {
        contract: Contract {
            contract_id: 515_416_632,
            symbol: Symbol::from("ES"),
            security_type: Some(SecurityType::Future),
            last_trade_date_or_contract_month: Some("20261218".parse().unwrap()),
            multiplier: Some(50.0),
            exchange: Exchange::from("CME"),
            currency: Currency::from("USD"),
            local_symbol: "ESZ6".into(),
            ..Contract::default()
        },
        real_expiration_date: Some("20261218".parse().unwrap()),
        last_trade_time: "08:30:00".into(),
        price_magnifier: 1,
        min_tick: 0.25,
        min_size: Some(1.0),
        size_increment: Some(1.0),
        market_rule_ids: vec![67, 67],
        ..ContractDetails::default()
    };
    let row = class_row(&details);
    assert_eq!(
        (row.conid, row.sec_type.as_str(), row.exchange.as_str()),
        (515_416_632, "FUT", "CME")
    );
    assert_eq!((row.multiplier.as_str(), row.real_expiration.as_str()), ("50", "20261218"));
    assert_eq!(row.last_trade, "20261218");
    // A shape ibapi does not type (`Expiry::Unknown`) reaches the seam verbatim; a missing one is empty.
    let mut odd = details.clone();
    odd.contract.last_trade_date_or_contract_month =
        Some(Expiry::Unknown("20261218 08:30:00 US/Central".into()));
    odd.real_expiration_date = None;
    let odd = class_row(&odd);
    assert_eq!(
        (odd.last_trade.as_str(), odd.real_expiration.as_str()),
        ("20261218 08:30:00 US/Central", "")
    );
    assert_eq!((row.min_tick, row.min_size, row.size_increment), (0.25, Some(1.0), Some(1.0)));
    let pair = ContractDetails {
        contract: Contract {
            contract_id: 12_087_792,
            symbol: Symbol::from("EUR"),
            security_type: Some(SecurityType::ForexPair),
            exchange: Exchange::from("IDEALPRO"),
            currency: Currency::from("USD"),
            ..Contract::default()
        },
        ..ContractDetails::default()
    };
    assert_eq!(class_row(&pair).sec_type, "CASH");
    let pinned_pair = pinned(&class_row(&pair)).expect("a pair pins");
    assert_eq!(pinned_pair.security_type, Some(SecurityType::ForexPair));
    assert_eq!(pinned_pair.contract_id, 12_087_792);
    assert!(pinned(&ClassRow { sec_type: "OPT".into(), ..class_row(&pair) }).is_err());
}

fn tick(tick_type: TickType, price: f64) -> TickTypes {
    use ibapi::market_data::realtime::{TickAttribute, TickPrice};
    TickTypes::Price(TickPrice {
        tick_type,
        price,
        attributes: TickAttribute { can_auto_execute: false, past_limit: false, pre_open: false },
    })
}

/// The reference price of the captured delayed ES ticks: the mid of the delayed bid and ask (7588.5 and 7588.75),
/// else the delayed last; the previous session's close is never one, a crossed book falls back to the last, and a
/// side IB sends as `-1` is read past.
#[test]
fn a_reference_price_is_a_mid_or_a_last_and_never_a_close() {
    let es = [
        tick(TickType::DelayedBid, 7_588.5),
        tick(TickType::DelayedAsk, 7_588.75),
        tick(TickType::DelayedLast, 7_588.75),
        tick(TickType::DelayedClose, 7_754.25),
    ];
    assert_eq!(price_of(&es), Some(7_588.625));
    assert_eq!(price_of(&[tick(TickType::DelayedLast, 7_588.75)]), Some(7_588.75));
    assert_eq!(price_of(&[tick(TickType::DelayedClose, 7_754.25)]), None);
    assert_eq!(
        price_of(&[tick(TickType::Bid, 10.0), tick(TickType::Ask, 9.0), tick(TickType::Last, 9.5)]),
        Some(9.5)
    );
    assert_eq!(price_of(&[tick(TickType::Bid, -1.0), tick(TickType::Ask, -1.0)]), None);
    assert_eq!(price_of(&[]), None);
}
