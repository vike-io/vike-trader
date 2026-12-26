//! hyperliquid, polymarket, deribit and alpaca, and fxcm's converted answer on the wire.

use super::*;

// ---- hyperliquid ------------------------------------------------------------------------------------------------------

#[test]
fn hyperliquid_answers_and_refuses_by_the_rows_class_and_the_symbols_text() {
    crate::testkit::fixtures::hold_hyperliquid_kept_rows();
    let rows = vec![
        perp("hyperliquid", "kPEPE", Margining::Linear, "USDC", None, grid(0.000001, 1.0)),
        perp("hyperliquid", "RLB", Margining::Linear, "USDC", None, grid(0.0001, 1.0))
            .with_venue_word("onlyIsolated"),
        perp("hyperliquid", "OLD", Margining::Linear, "USDC", None, grid(0.01, 0.1))
            .with_venue_word("isDelisted"),
        spot("hyperliquid", "HYPE/USDC", "USDC", grid(0.001, 0.01)),
        spot("hyperliquid", "ABC/USDH", "USDH", grid(0.01, 1.0)),
        future(
            "hyperliquid",
            "FUT",
            Margining::Linear,
            "USDC",
            None,
            1_900_000_000_000,
            grid(0.1, 1.0),
        ),
    ];
    let (f, calls) = facts(rows);
    // Asked by USER name (decision 0290), in any case: the row is the kept row's listing name, case kept (`kPEPE`).
    assert_eq!(f.facts("hyperliquid", "kpepeusdc.p"), plain(grid(0.000001, 1.0)));
    assert_eq!(
        f.facts("hyperliquid", "RLBUSDC.P"),
        Ok(SymbolPropertiesWire {
            properties: grid(0.0001, 1.0),
            margin_mode: Some(MarginMode::Isolated),
            ..SymbolPropertiesWire::default()
        })
    );
    assert_eq!(f.facts("hyperliquid", "HYPEUSDC"), cash(grid(0.001, 0.01)));
    assert_eq!(
        f.facts("hyperliquid", "OLDUSDC.P"),
        refused_by(
            "hyperliquid.properties.delisted",
            "hyperliquid: `OLDUSDC.P` is delisted; no order can open on it"
        )
    );
    assert_eq!(
        f.facts("hyperliquid", "ABCUSDH"),
        refused_by(
            "hyperliquid.properties.spot_not_usdc_quoted",
            "hyperliquid: `ABCUSDH` is quoted in USDH, and only a pair quoted in USDC is admitted (the engine's \
             ledger is one currency)"
        )
    );
    assert_eq!(
        f.facts("hyperliquid", "FUTUSDC.P"),
        refused_by(
            "hyperliquid.properties.neither_perp_nor_spot",
            "this venue's adapter does not answer symbol facts: hyperliquid `FUTUSDC.P` is neither a perpetual nor \
             a spot pair"
        )
    );
    taken(&calls);
    assert_eq!(
        f.facts("hyperliquid", "@107"),
        refused_by(
            "hyperliquid.properties.wire_name",
            "this venue's adapter does not answer symbol facts: hyperliquid `@107` is the venue's wire name of a \
             spot pair; write the pair's base and quote (for example HYPEUSDC)"
        )
    );
    // An old spelling (the listing name itself) names no kept row: refused in the translator's words.
    for old in ["kPEPE", "HYPE/USDC", "test:ABC"] {
        let why = f.facts("hyperliquid", old).expect_err(old).reason;
        assert!(why.starts_with(NOT_ANSWERED) && why.contains("carries no row"), "{old}: {why}");
    }
    assert!(taken(&calls).is_empty(), "`@N` and an old spelling are refused before any read");
}

// ---- polymarket -------------------------------------------------------------------------------------------------------

#[test]
fn polymarket_answers_an_outcome_cash_and_refuses_a_market_that_takes_no_orders() {
    let outcome = |token: &str| {
        Instrument::new(
            Venue::Polymarket,
            token,
            "Yes",
            "USDC",
            Contract::PredictionOutcome(vike_model::ContractPredictionOutcome {
                condition_id: "0xrain".into(),
                outcome: "Yes".into(),
                token_id: vike_model::PolymarketTokenId::from_word(token).unwrap(),
                resolution_ms: None,
                neg_risk: Some(true),
            }),
        )
        .with_description("Will it rain? — Yes")
        .with_properties(grid(0.001, 0.01))
    };
    let (f, _) = facts(vec![outcome("123"), outcome("456").with_venue_word("notAcceptingOrders")]);
    assert_eq!(f.facts("polymarket", "123"), cash(grid(0.001, 0.01)));
    assert_eq!(
        f.facts("polymarket", "456"),
        refused_by(
            "polymarket.properties.not_accepting_orders",
            "polymarket: the market of `456` («Will it rain? — Yes») takes no orders right now (Gamma lists it \
             closed, inactive or with acceptingOrders false)"
        )
    );
}

// ---- deribit ----------------------------------------------------------------------------------------------------------

#[test]
fn deribit_answers_by_the_money_model_and_refuses_the_rest_by_name() {
    let btc_spot = spot("deribit", "BTC_USDC", "USDC", grid(0.5, 0.0001));
    let rows = vec![
        perp("deribit", "BTC-PERPETUAL", Margining::Inverse, "BTC", None, grid(0.5, 10.0)),
        perp("deribit", "BTC_USDC-PERPETUAL", Margining::Linear, "USDC", None, grid(0.5, 0.001)),
        future(
            "deribit",
            "BTC-27NOV26",
            Margining::Inverse,
            "BTC",
            None,
            1_900_000_000_000,
            grid(2.5, 10.0),
        ),
        perp("deribit", "BTC_QNT-PERPETUAL", Margining::Quanto, "BTC", None, grid(0.5, 10.0)),
        // Options deliver in 2037: the delivery guard reads an option's day off its name against the real clock.
        option("deribit", "BTC_USDC-1JAN37-100000-C", Margining::Linear, "USDC"),
        option("deribit", "BTC-1JAN37-100000-C", Margining::Inverse, "btc"),
        btc_spot.clone(),
    ];
    let (f, _) = facts(rows);
    let inverse = |p| {
        Ok(SymbolPropertiesWire {
            properties: p,
            contract_value: Some(ContractValue::inverse(1.0)),
            ..SymbolPropertiesWire::default()
        })
    };
    assert_eq!(f.facts("deribit", "btc-perpetual"), inverse(grid(0.5, 10.0)));
    assert_eq!(f.facts("deribit", "BTC-27NOV26"), inverse(grid(2.5, 10.0)));
    assert_eq!(f.facts("deribit", "BTC_USDC-PERPETUAL"), plain(grid(0.5, 0.001)));
    assert_eq!(
        f.facts("deribit", "BTC_USDC-1JAN37-100000-C"),
        Ok(SymbolPropertiesWire {
            properties: grid(0.0001, 1.0),
            margin_rate: Some(1.0),
            ..SymbolPropertiesWire::default()
        })
    );
    assert_eq!(
        f.facts("deribit", "BTC-1JAN37-100000-C"),
        refused_by(
            "deribit.properties.coin_settled_option",
            "deribit: BTC-1JAN37-100000-C is a coin-settled option: its premium is quoted in BTC, so its notional \
             and PnL are coin amounts that an account's one-currency ledger would book as dollars. Trade the \
             USDC-settled options of the same underlying"
        )
    );
    assert_eq!(
        f.facts("deribit", "BTC_USDC"),
        refused_by(
            "deribit.properties.not_a_derivative",
            &format!(
                "deribit: BTC_USDC is {}, not a perpetual, a dated future or a USDC option; a spot pair has no position \
             at the venue (a holding is only a currency balance), so the gatewayhub does not admit one",
                btc_spot.asset_class().sql_word()
            )
        )
    );
    assert_eq!(
        f.facts("deribit", "BTC_QNT-PERPETUAL"),
        refused_by(
            "deribit.properties.quanto",
            "deribit: BTC_QNT-PERPETUAL is a quanto contract, whose notional is not valued"
        )
    );
}

// ---- alpaca -----------------------------------------------------------------------------------------------------------

#[test]
fn alpaca_answers_whole_cents_and_refuses_a_finer_price_grid_after_the_grid_check() {
    let rows = vec![
        equity("alpaca", "AAPL", grid(0.01, 1.0)),
        equity("alpaca", "NOTICK", grid(0.0, 1.0)),
        Instrument::new(Venue::Alpaca, "BTC/USD", "BTC", "USD", Contract::CryptoSpot)
            .with_properties(grid(1.0, 0.000000001)),
        Instrument::new(Venue::Alpaca, "SHIB/USD", "SHIB", "USD", Contract::CryptoSpot)
            .with_properties(grid(0.000001, 1.0)),
    ];
    let lister: AccountLister = Arc::new(move |_| Ok(rows.clone()));
    let ask = |symbol: &str| {
        SymbolPropertiesCacheAccount::new().facts("A/demo", "alpaca", symbol, Arc::clone(&lister))
    };
    assert_eq!(ask("aapl"), plain(grid(0.01, 1.0)));
    assert_eq!(ask("BTC/USD"), plain(grid(1.0, 0.000000001)));
    assert_eq!(
        ask("SHIB/USD"),
        refused_by(
            "alpaca.properties.not_whole_cents",
            "alpaca: SHIB/USD has a price increment of 0.000001, and this adapter writes a price to the cent only, \
             so an instrument whose price grid is not whole cents is not admitted"
        )
    );
    assert_eq!(
        ask("NOTICK"),
        refused(
            "alpaca: instrument NOTICK: the venue's instrument list carries no tick size (missing or zero)"
        )
    );
}

// ---- fxcm's converted answer on the wire (its facts are `vike_fxcm::symbol_properties`) ------------------------------

/// An Offers row as the shim's `forex_connect_offers` writes it (docs-shaped, as `vike_fxcm`'s own tests build it): a forex
/// pair, or (`cfd`) a metal or CFD quoted in USD with the venue's own smallest and largest order and no margin stated.
fn fxcm_offer(name: &str, kind: i64, cfd: bool) -> serde_json::Value {
    let mut row = serde_json::json!({
        "instrument": name, "bid": 1.0998, "ask": 1.1002, "digits": 5, "instrument_type": kind,
        "contract_currency": name.split('/').next().unwrap_or_default(), "contract_multiplier": 1.0,
        "subscription": "T", "trading_status": "O", "bid_tradable": "T", "ask_tradable": "T",
        "base_unit": 1000, "quote_age_ms": 0
    });
    if cfd {
        row["contract_currency"] = serde_json::json!("USD");
        row["base_unit"] = serde_json::json!(1);
        row["min_qty"] = serde_json::json!(1);
        row["max_qty"] = serde_json::json!(4000);
        row["mmr"] = serde_json::json!(-1.0);
    }
    row
}

/// **What the wire writes of an fxcm answer** (moved here from the old `fxcm_rate_tests.rs`, the wire being this
/// crate's): a pair at par writes no quote fields (byte-identical to an older daemon's answer), a metal of multiplier 1
/// writes its absent contract value as `null` and no margin rate; the bridge's refusals reach the wire through the one
/// `worded`, the tier's as its own sentence and the rate's with the wire's not-now marker.
#[test]
fn an_fxcm_answer_is_written_as_the_wire_writes_every_venues() {
    use vike_fxcm::account::quote_rate::{
        FxcmPropertiesError, PropertiesRead, account_ccy, facts_from_offers, parse_offers,
    };
    // A USER name finds its Offers row through the kept list (decision 0290).
    vike_fxcm::instrument::names::kept_list_for_tests();
    let usd = account_ccy(PropertiesRead::Json(r#"{"BASE_CRNCY":"USD"}"#.to_string())).unwrap();
    let body = serde_json::Value::Array(vec![
        fxcm_offer("EUR/USD", 1, false),
        fxcm_offer("XAU/USD", 5, true),
    ])
    .to_string();
    let read = |symbol: &str| {
        vike_fxcm::symbol_properties::quoted_facts::<super::WireAnswer>("", symbol, |_, symbol| {
            let offers = parse_offers(&body).map_err(FxcmPropertiesError::Rate)?;
            facts_from_offers(&offers, symbol, &usd, 1_700_000_000_000)
        })
        .map(|answer| answer.0)
    };
    let par = serde_json::to_string(&read("EURUSD").expect("facts")).unwrap();
    for key in ["quote_currency", "quote_rate", "rate_as_of_ms"] {
        assert!(!par.contains(key), "{key} is not written at par: {par}");
    }
    let gold = serde_json::to_string(&read("XAUUSD").expect("facts")).unwrap();
    assert!(gold.contains("\"contract_value\":null") && !gold.contains("margin_rate"), "{gold}");
    let facts_for = |tier, account| {
        vike_fxcm::symbol_properties::facts_for::<super::WireAnswer>(tier, account, "USDJPY")
            .map(|answer| answer.0)
            .map_err(|e| super::worded("fxcm", e))
    };
    assert_eq!(
        facts_for(vike_model::AccountTier::Live, None),
        refused_by(
            "fxcm.symbol.demo_only",
            "fxcm: this adapter trades its demo account only (a `demo` account), so no instrument is looked up \
             for any other tier"
        )
    );
    let why = facts_for(vike_model::AccountTier::Demo, Some("ZZPINNONE")).expect_err("no session");
    assert_eq!(why.code, SymbolPropertiesRefusalCode::RateUnavailable, "{why}");
    assert!(
        why.reason.starts_with("fxcm: the venue's quote-currency rate could not be fetched: "),
        "{why}"
    );
}
