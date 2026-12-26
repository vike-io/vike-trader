//! The account's currency, the Offers table's parse and an instrument's quote currency.

use super::*;
use crate::test_support::offer;
use serde_json::json;

// ---- the account's currency ----------------------------------------------------------------------

/// **API-reported EUR account: EUR is used, as the venue states it, and nothing is assumed.**
#[test]
fn a_currency_the_venue_states_is_used_and_never_assumed() {
    let body = r#"{"BASE_CRNCY":"EUR","BASE_UNIT_SIZE":"1000","BASE_TIME_ZONE":"UTC"}"#;
    let got = account_ccy(PropertiesRead::Json(body.to_string())).expect("a currency");
    assert_eq!(got, venue("EUR"));
    assert!(!got.is_assumed());

    // Spelled the way a human or an older server might: padded, lower case.
    let padded =
        account_ccy(PropertiesRead::Json(r#"{"BASE_CRNCY":" gbp "}"#.to_string())).unwrap();
    assert_eq!(padded, venue("GBP"));
}

/// **The API cannot give it: USD, ASSUMED, flagged, and the reason travels with it.** Three ways the API can
/// stay silent: the property is absent or blank, and the read itself was not possible (a shim installed before
/// `forex_connect_system_properties`, no session).
#[test]
fn a_currency_the_api_cannot_give_is_usd_assumed_and_flagged() {
    for body in
        [r#"{}"#, r#"{"BASE_UNIT_SIZE":"1000"}"#, r#"{"BASE_CRNCY":""}"#, r#"{"BASE_CRNCY":"  "}"#]
    {
        let got =
            account_ccy(PropertiesRead::Json(body.to_string())).expect("assumed, not refused");
        assert_eq!(got.word(), "USD", "{body}");
        assert!(got.is_assumed(), "{body}");
        let AccountCurrency::Assumed { why } = &got else { panic!("{body}: not assumed") };
        assert!(
            why.text().contains(BASE_CURRENCY_PROPERTY),
            "the reason names the property: {why}"
        );
    }
    // The reason's words, whole: they reach the warn line (`crate::account::reads`' `assumed_words`).
    assert_eq!(
        account_ccy(PropertiesRead::Json(r#"{"BASE_UNIT_SIZE":"1000"}"#.to_string())),
        Ok(AccountCurrency::Assumed {
            why: "the venue's system properties carry no BASE_CRNCY (1 properties read)".into()
        })
    );
    let unreadable = "the shim exports no `forex_connect_system_properties`; reinstall it";
    let got = account_ccy(PropertiesRead::Unreadable(unreadable.to_string())).unwrap();
    assert_eq!(got.word(), vike_model::DEFAULT_CURRENCY);
    assert_eq!(got, AccountCurrency::Assumed { why: unreadable.into() });
}

/// A statement that is not a currency is NOT silence: the fallback is for an API that cannot say, not for
/// one that said something wrong. A code is the engine's (`vike_model::currency_code`, ruling 6): any word the
/// venue states, a settlement coin included, is the account's currency as stated.
#[test]
fn a_malformed_statement_is_refused_and_not_assumed_over() {
    for (body, code) in [(r#"{"BASE_CRNCY":"USDT"}"#, "USDT"), (r#"{"BASE_CRNCY":" us "}"#, "US")] {
        assert_eq!(account_ccy(PropertiesRead::Json(body.to_string())), Ok(venue(code)), "{body}");
    }
    for body in [r#"["BASE_CRNCY","USD"]"#, "not json"] {
        let why = account_ccy(PropertiesRead::Json(body.to_string()))
            .expect_err(&format!("{body} must be refused"));
        assert!(
            matches!(
                why,
                RefusalFxcmSymbol::PropertiesNotObject
                    | RefusalFxcmSymbol::PropertiesNotJson { .. }
            ),
            "{body}: {why}"
        );
    }
}

// ---- the Offers table ------------------------------------------------------------------------------

/// The shim's own row shape (`forex_connect_offers`) parses into the typed row, and a damaged row costs only itself.
#[test]
fn the_shims_offers_array_parses_and_a_damaged_row_costs_only_itself() {
    let row = |name: &str| {
        json!({
            "instrument": name, "bid": 150.08, "ask": 150.12, "digits": 3, "instrument_type": 1,
            "contract_currency": "USD", "contract_multiplier": 1.0, "subscription": "T",
            "trading_status": "O", "bid_tradable": "T", "ask_tradable": "T", "base_unit": 1000,
            "quote_age_ms": 120
        })
    };
    let mut damaged = row("EUR/JPY");
    damaged.as_object_mut().unwrap().remove("ask");
    let body = serde_json::Value::Array(vec![row("USD/JPY"), damaged, row("EUR/USD")]).to_string();
    let offers = parse_offers(&body).expect("an array");
    let names: Vec<&str> = offers.iter().map(|o| o.instrument.as_str()).collect();
    assert_eq!(names, ["USD/JPY", "EUR/USD"], "the row missing `ask` is skipped, the others kept");
    assert_eq!(offers[0].digits, 3);
    assert_eq!(offers[0].base_unit, 1000);

    assert!(parse_offers("{}").is_err(), "an object is not an Offers table");
    assert!(parse_offers("nope").is_err());
    assert_eq!(
        parse_offers("[]").unwrap(),
        Vec::<Offer>::new(),
        "an empty table is empty, not an error"
    );
    // Every key the parser needs is in the published key list, and the list holds no more.
    let first = row("USD/JPY");
    let mut keys: Vec<&str> = first.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    let mut declared = OFFER_KEYS.to_vec();
    declared.sort_unstable();
    assert_eq!(keys, declared);
}

// ---- an instrument's quote currency -----------------------------------------------------------------

#[test]
fn a_forex_pairs_quote_currency_is_the_second_half_of_its_name() {
    assert_eq!(quote_currency_of(&offer("EUR/USD", 1.0, 1.0)), Ok("USD".to_string()));
    assert_eq!(quote_currency_of(&offer("USD/JPY", 1.0, 1.0)), Ok("JPY".to_string()));
    assert_eq!(quote_currency_of(&offer("EUR/GBP", 1.0, 1.0)), Ok("GBP".to_string()));
}

/// A type the SDK does not name is no class: refused by name, whatever the row looks like.
#[test]
fn a_type_the_sdk_does_not_name_has_no_determinable_quote_currency() {
    for kind in [0, 10, 99, -1] {
        let mut o = offer("XAU/USD", 1.0, 1.0);
        o.instrument_type = kind;
        o.contract_currency = "USD".to_string();
        let why = quote_currency_of(&o).expect_err("an unknown type");
        let unknown =
            RefusalFxcmSymbol::UnknownType { instrument: owned("XAU/USD"), instrument_type: kind };
        assert_eq!(why, unknown, "type {kind}");
        assert!(InstrumentType::of(kind).is_none());
    }
    for (kind, class) in [
        (1, InstrumentType::Forex),
        (2, InstrumentType::Index),
        (3, InstrumentType::Commodity),
        (4, InstrumentType::Treasury),
        (5, InstrumentType::Bullion),
        (6, InstrumentType::Share),
        (7, InstrumentType::FxIndex),
        (8, InstrumentType::CfdShare),
        (9, InstrumentType::Crypto),
    ] {
        assert_eq!(InstrumentType::of(kind), Some(class), "the SDK's O2GInstrumentType {kind}");
    }
}

/// **A CFD-class row is quoted in its own `ContractCurrency`**, cross-checked against a pair-shaped name, and its
/// multiplier must be a positive number.
#[test]
fn a_cfd_class_row_is_quoted_in_its_contract_currency() {
    let cfd = |name: &str, kind: i32, currency: &str, mult: f64| {
        let mut o = offer(name, 1.0, 1.0);
        o.instrument_type = kind;
        o.contract_currency = currency.to_string();
        o.contract_multiplier = mult;
        o
    };
    assert_eq!(quote_currency_of(&cfd("XAU/USD", 5, "USD", 1.0)), Ok("USD".to_string()));
    assert_eq!(quote_currency_of(&cfd("GER30", 2, "EUR", 0.1)), Ok("EUR".to_string()));
    assert_eq!(quote_currency_of(&cfd("JPN225", 2, "JPY", 1.0)), Ok("JPY".to_string()));
    assert_eq!(quote_currency_of(&cfd("USOil", 3, "USD", 10.0)), Ok("USD".to_string()));
    assert_eq!(quote_currency_of(&cfd("BTC/EUR", 9, "EUR", 0.01)), Ok("EUR".to_string()));
    assert_eq!(quote_currency_of(&cfd("ETH/BTC", 9, "BTC", 0.1)), Ok("BTC".to_string()));
    assert_eq!(quote_currency_of(&cfd("NVDA.ext", 8, "USD", 0.1)), Ok("USD".to_string()));
    // a pair-shaped name that disagrees with the column is not trusted
    let why = quote_currency_of(&cfd("BTC/EUR", 9, "USD", 0.01)).unwrap_err();
    assert!(matches!(why, RefusalFxcmSymbol::CfdNameDisagrees { .. }), "{why}");
    // the column must be a currency code, the multiplier a positive number
    assert!(matches!(
        quote_currency_of(&cfd("GER30", 2, "", 0.1)),
        Err(RefusalFxcmSymbol::CfdCurrencyNotACode { .. })
    ));
    assert_eq!(
        quote_currency_of(&cfd("GER30", 2, "usdt", 0.1)),
        Ok("USDT".to_string()),
        "ruling 6"
    );
    for mult in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let why = quote_currency_of(&cfd("GER30", 2, "EUR", mult)).unwrap_err();
        assert!(matches!(why, RefusalFxcmSymbol::CfdMultiplier { .. }), "{mult}: {why}");
    }
}

#[test]
fn a_forex_pair_keeps_its_old_rules() {
    let mut copper = offer("EUR/USD", 1.0, 1.0);
    copper.contract_multiplier = 25_000.0;
    assert!(matches!(quote_currency_of(&copper), Err(RefusalFxcmSymbol::ForexMultiplier { .. })));

    let mut odd = offer("EUR/USD", 1.0, 1.0);
    odd.contract_currency = "GBP".to_string();
    assert!(matches!(
        quote_currency_of(&odd),
        Err(RefusalFxcmSymbol::ContractCurrencyDisagrees { .. })
    ));
    odd.contract_currency = String::new();
    assert!(quote_currency_of(&odd).is_err(), "no ContractCurrency, no cross-check, no trust");

    for name in ["EURUSD", "eur/usd", "EUR/", "/USD", ""] {
        assert!(quote_currency_of(&offer(name, 1.0, 1.0)).is_err(), "{name:?} names no pair");
    }
    // A currency code is the engine's (ruling 6): a settlement coin is one too.
    assert_eq!(quote_currency_of(&offer("EUR/USDT", 1.0, 1.0)), Ok("USDT".to_string()));
}
