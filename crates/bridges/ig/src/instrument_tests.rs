use serde_json::{Value, json};
use vike_model::{ContractValue, SymbolProperties};

use super::*;
use crate::refusals::RefusalIgSymbolId;
use crate::transport::IG_HTTP;

const EPIC: &str = "CS.D.EURUSD.MINI.IP";

/// EUR/USD mini in the documented `GET /markets/{epic}` shape. HAND-WRITTEN: no capture of this
/// endpoint is checked in, so what these tests prove is the handling of the shape, never IG's numbers.
fn eurusd() -> Value {
    json!({
        "instrument": {
            "epic": EPIC, "expiry": "-", "name": "EUR/USD Mini", "type": "CURRENCIES",
            "unit": "CONTRACTS", "lotSize": 1.0, "marketId": "EURUSD",
            "currencies": [{ "code": "USD", "symbol": "$", "isDefault": true }],
            "onePipMeans": "0.0001 USD/EUR", "contractSize": "10000", "valueOfOnePip": "1"
        },
        "dealingRules": { "minDealSize": { "unit": "POINTS", "value": 0.1 } },
        "snapshot": { "marketStatus": "TRADEABLE", "decimalPlacesFactor": 5 }
    })
}

fn edited(edit: impl FnOnce(&mut Value)) -> Value {
    let mut market = eurusd();
    edit(&mut market);
    market
}

fn refused(epic: &str, market: &Value, account: &str) -> RefusalIgSymbol {
    market_facts(epic, market, account).expect_err("must be refused")
}

#[test]
fn a_usd_quoted_currencies_epic_on_a_usd_account_is_admitted_on_its_own_price_step() {
    let facts = market_facts(EPIC, &eurusd(), "USD").expect("admitted");
    assert_eq!(
        facts.properties,
        SymbolProperties {
            tick_size: 0.00001,
            step_size: 0.1,
            min_qty: 0.1,
            ..SymbolProperties::default()
        },
        "tick = 10^-decimalPlacesFactor (a tenth of the pip), step = minimum = minDealSize, nothing else \
         claimed (contract_size 0: the multiplier rides the contract value, so it is not scaled twice)"
    );
    assert_eq!(facts.contract_value, ContractValue::linear(10_000.0));
    // numbers or strings, as the venue quotes either
    let numeric = edited(|m| {
        m["instrument"]["contractSize"] = json!(10_000);
        m["instrument"]["valueOfOnePip"] = json!(1.0);
    });
    assert_eq!(market_facts(EPIC, &numeric, "usd").expect("admitted"), facts);
}

/// **The tick is the body's own `decimalPlacesFactor`, or none**: on EUR/USD (pip 0.0001) 5 places is 0.00001 and 4
/// the pip itself. A body that states none, a negative count, a fraction, a word, more places than the five-decimal
/// wire writes, or a step the pip is no whole number of (3 places, 0 places) states NO tick (the door refuses the
/// epic gridless), never the pip in its place. A whole unit at 0 places is a whole-point epic's (the class table's
/// NG and BITCOIN).
#[test]
fn the_tick_is_the_stated_decimal_places_or_none() {
    let tick = |places: Value| {
        let market = edited(|m| m["snapshot"]["decimalPlacesFactor"] = places);
        market_facts(EPIC, &market, "USD")
            .expect("the tick is the door's to judge")
            .properties
            .tick_size
    };
    assert_eq!(tick(json!(5)), 0.00001);
    assert_eq!(tick(json!(4)), 0.0001);
    for none in [Value::Null, json!(6), json!(-1), json!(4.5), json!("5"), json!(3), json!(0)] {
        assert_eq!(tick(none.clone()), 0.0, "{none}");
    }
}

/// **A pip-scaled EUR/USD body never yields a 0.1 tick on the pair**: IG can quote a pair's
/// levels in pips (`scalingFactor` 1, bid 11166.3 at one place) while `onePipMeans` still says 0.0001. One place is a
/// 0.1 step in THAT scale, which the pair's price grid is not: the facts carry no tick, so the door refuses the epic
/// gridless instead of rounding a 1.1166 order onto a 0.1 grid.
#[test]
fn a_pip_scaled_pair_states_no_tick() {
    let market = edited(|m| {
        m["snapshot"] = json!({
            "marketStatus": "TRADEABLE", "decimalPlacesFactor": 1, "scalingFactor": 1,
            "bid": 11166.3, "offer": 11167.0
        });
    });
    let facts = market_facts(EPIC, &market, "USD").expect("the tick is the door's to judge");
    assert_eq!(facts.properties.tick_size, 0.0, "no tick, never 0.1");
    assert_eq!(
        vike_model::SymbolGrid::from_properties(&facts.properties).tick_size,
        None,
        "the door's grid has no tick: `plan_submit_symbol` refuses it as gridless"
    );
}

/// IG's `marginFactor` rides the facts as the epic's own margin rate (a fraction of notional), and only when it is
/// stated as a PERCENTAGE of a rate anybody could hold: an absent factor, an absent or other unit (`POINTS`) and a
/// figure outside (0, 100] percent state no rate, and the epic is margined at the engine's own, as before.
///
/// MUTATION PROOF: make `margin_rate` return `None` - the stated cases below come back `None`.
#[test]
fn the_margin_factor_is_carried_as_a_fraction_only_when_it_is_a_percentage() {
    let rate = |factor: Value, unit: Option<&str>| {
        let market = edited(|m| {
            m["instrument"]["marginFactor"] = factor;
            if let Some(unit) = unit {
                m["instrument"]["marginFactorUnit"] = json!(unit);
            }
        });
        market_facts(EPIC, &market, "USD").expect("admitted").margin_rate
    };
    let near = |got: Option<f64>, want: f64| got.is_some_and(|x| (x - want).abs() < 1e-12);
    assert!(near(rate(json!(3.33), Some("PERCENTAGE")), 0.0333));
    assert!(near(rate(json!("5"), Some("percentage")), 0.05), "a numeric string, any case");
    assert!(near(rate(json!(100), Some("PERCENTAGE")), 1.0), "no leverage at all is a rate");
    for (factor, unit) in [
        (json!(3.33), None),
        (json!(3.33), Some("POINTS")),
        (json!(0), Some("PERCENTAGE")),
        (json!(-1), Some("PERCENTAGE")),
        (json!(100.5), Some("PERCENTAGE")),
        (json!("lots"), Some("PERCENTAGE")),
        (json!(null), Some("PERCENTAGE")),
    ] {
        assert_eq!(rate(factor.clone(), unit), None, "{factor} {unit:?}");
    }
    assert_eq!(
        market_facts(EPIC, &eurusd(), "USD").expect("admitted").margin_rate,
        None,
        "a table that states no factor states no rate"
    );
}

/// The type words whose size was MEASURED (2026-10-28 and 2026-10-30) pass to the payload checks; every other word is
/// refused by its own name, with its family's own reason (a share, an option, a binary, any other word), and the
/// refusal lists the admitted words.
#[test]
fn every_type_whose_size_was_not_measured_is_refused_by_name() {
    let reason = |class: &str| match refused(
        EPIC,
        &edited(|m| m["instrument"]["type"] = json!(class)),
        "USD",
    ) {
        RefusalIgSymbol::TypeNotMeasured { class: named, what, admitted, .. } => {
            assert_eq!(named, class);
            assert_eq!(admitted, "CURRENCIES, INDICES, COMMODITIES, RATES", "{class}");
            what
        }
        other => panic!("{class}: {other:?}"),
    };
    let share = reason("SHARES");
    let option = reason("OPT_SHARES");
    let binary = reason("SPRINT_MARKET");
    let unmeasured = reason("CRYPTOCURRENCY");
    for (class, family) in [
        ("OPT_INDICES", option),
        ("UNKNOWN", option),
        ("BINARY", binary),
        ("BUNGEE_INDICES", binary),
        ("BONDS", unmeasured),
        ("", unmeasured),
    ] {
        assert_eq!(reason(class), family, "{class}");
    }
    let families = [share, option, binary, unmeasured];
    for (n, a) in families.iter().enumerate() {
        assert!(families[n + 1..].iter().all(|b| a != b), "each family has its own reason: {a}");
    }
    for class in ["CURRENCIES", "INDICES", "COMMODITIES", "RATES"] {
        assert!(
            market_facts(EPIC, &edited(|m| m["instrument"]["type"] = json!(class)), "USD").is_ok(),
            "{class}"
        );
    }
}

/// An epic IG says it does not stream to this account (`instrument.streamingPricesAvailable` is `false`)
/// would be admitted, subscribed, ACKed or refused, and priced never: the door would hold every order for
/// a price that cannot come. It is refused by name at admission instead. Only an explicit `false` is a
/// verdict (the measured FX Minis say `true`; the hand-written fixtures here omit the key).
#[test]
fn an_epic_with_no_streaming_price_on_this_account_is_refused_by_name() {
    let none = edited(|m| m["instrument"]["streamingPricesAvailable"] = json!(false));
    let why = refused(EPIC, &none, "USD");
    assert_eq!(why, RefusalIgSymbol::NoStreamingPrice { epic: EPIC.to_string() });
    let streamed = edited(|m| m["instrument"]["streamingPricesAvailable"] = json!(true));
    assert!(market_facts(EPIC, &streamed, "USD").is_ok());
    assert!(market_facts(EPIC, &eurusd(), "USD").is_ok(), "an absent key is no verdict");
}

#[test]
fn every_other_fence_has_its_own_words() {
    let jpy = "CS.D.USDJPY.MINI.IP";
    let usdjpy = edited(|m| {
        m["instrument"]["epic"] = json!(jpy);
        m["instrument"]["onePipMeans"] = json!("0.01 JPY/USD");
        m["instrument"]["valueOfOnePip"] = json!("100");
    });
    let eurgbp = "CS.D.EURGBP.MINI.IP";
    let gbp = edited(|m| {
        m["instrument"]["epic"] = json!(eurgbp);
        m["instrument"]["onePipMeans"] = json!("0.0001 GBP/EUR");
    });
    let rows: Vec<(&str, &str, Value, &str, RefusalIgSymbolId)> = vec![
        ("no instrument block", EPIC, json!({}), "USD", RefusalIgSymbolId::NoInstrumentBlock),
        (
            "another epic answered",
            "CS.D.GBPUSD.MINI.IP",
            eurusd(),
            "USD",
            RefusalIgSymbolId::AnsweredForAnotherEpic,
        ),
        (
            "another case answered",
            EPIC,
            edited(|m| m["instrument"]["epic"] = json!(EPIC.to_lowercase())),
            "USD",
            RefusalIgSymbolId::AnsweredForAnotherEpic,
        ),
        (
            "spread bet",
            EPIC,
            edited(|m| m["instrument"]["expiry"] = json!("DFB")),
            "USD",
            RefusalIgSymbolId::SpreadBet,
        ),
        (
            "an expiry that is no contract's word",
            EPIC,
            edited(|m| m["instrument"]["expiry"] = json!("jun 26")),
            "USD",
            RefusalIgSymbolId::ExpiryUnknown,
        ),
        (
            "stake unit",
            EPIC,
            edited(|m| m["instrument"]["unit"] = json!("AMOUNT")),
            "USD",
            RefusalIgSymbolId::NotSizedInContracts,
        ),
        (
            "unreadable pip",
            EPIC,
            edited(|m| m["instrument"]["onePipMeans"] = json!("one pip")),
            "USD",
            RefusalIgSymbolId::NoLevelGrid,
        ),
        (
            "pair swapped",
            EPIC,
            edited(|m| m["instrument"]["onePipMeans"] = json!("0.0001 EUR/USD")),
            "USD",
            RefusalIgSymbolId::PairNotNamed,
        ),
        ("quoted in JPY", jpy, usdjpy, "USD", RefusalIgSymbolId::QuotedInAnotherCurrency),
        ("a GBP account", eurgbp, gbp, "GBP", RefusalIgSymbolId::AccountNotInWireCurrency),
        (
            "not dealt in USD",
            EPIC,
            edited(|m| m["instrument"]["currencies"] = json!([{ "code": "EUR" }])),
            "USD",
            RefusalIgSymbolId::NoWireCurrency,
        ),
        (
            "no contract size",
            EPIC,
            edited(|m| m["instrument"]["contractSize"] = json!(0)),
            "USD",
            RefusalIgSymbolId::NoContractSize,
        ),
        (
            "no value of a pip",
            EPIC,
            edited(|m| {
                m["instrument"].as_object_mut().unwrap().remove("valueOfOnePip");
            }),
            "USD",
            RefusalIgSymbolId::NoContractSize,
        ),
        (
            "size semantics disagree",
            EPIC,
            edited(|m| m["instrument"]["valueOfOnePip"] = json!("0.5")),
            "USD",
            RefusalIgSymbolId::SizeNotContracts,
        ),
        (
            "no minimum deal size",
            EPIC,
            edited(|m| m["dealingRules"] = json!({})),
            "USD",
            RefusalIgSymbolId::NoMinimumDeal,
        ),
        (
            "a pip finer than the wire",
            EPIC,
            edited(|m| {
                m["instrument"]["onePipMeans"] = json!("0.000001 USD/EUR");
                m["instrument"]["valueOfOnePip"] = json!("0.01");
            }),
            "USD",
            RefusalIgSymbolId::PipOffWireGrid,
        ),
        (
            "a pip off the wire's grid",
            EPIC,
            edited(|m| {
                m["instrument"]["onePipMeans"] = json!("0.000025 USD/EUR");
                m["instrument"]["valueOfOnePip"] = json!("0.25");
            }),
            "USD",
            RefusalIgSymbolId::PipOffWireGrid,
        ),
    ];
    for (what, epic, market, account, id) in rows {
        let why = refused(epic, &market, account);
        assert_eq!(why.id(), id, "{what}: {why}");
    }
    let RefusalIgSymbol::SizeNotContracts { per_pip, .. } =
        refused(EPIC, &edited(|m| m["instrument"]["valueOfOnePip"] = json!("0.5")), "USD")
    else {
        panic!("the size semantics refusal");
    };
    assert_eq!(per_pip, 0.5, "the refusal states what valueOfOnePip said");
}

/// The currency fence is stated before the account fence and before any grid word: a JPY pair on a JPY
/// account is refused for the wire currency, a JPY pair on a USD account for the quote.
#[test]
fn the_quote_currency_is_judged_before_the_wire_currency() {
    let usdjpy = edited(|m| {
        m["instrument"]["epic"] = json!("CS.D.USDJPY.MINI.IP");
        m["instrument"]["onePipMeans"] = json!("0.01 JPY/USD");
        m["instrument"]["valueOfOnePip"] = json!("100");
    });
    let on_jpy = refused("CS.D.USDJPY.MINI.IP", &usdjpy, "JPY");
    assert_eq!(on_jpy, RefusalIgSymbol::AccountNotInWireCurrency { account: "JPY".to_string() });
    let on_usd = refused("CS.D.USDJPY.MINI.IP", &usdjpy, "USD");
    assert!(
        matches!(&on_usd, RefusalIgSymbol::QuotedInAnotherCurrency { quote, .. } if quote == "JPY"),
        "{on_usd}"
    );
}

// ---- the CAPTURED bodies (IG demo gateway, 2026-10-28 and 2026-10-30): the classes beyond a currency pair ------------

/// A `GET /markets/{epic}` (v3) body as the demo gateway answered it (`tests/fixtures/markets/`; the market bodies
/// carry no account id).
macro_rules! captured {
    ($epic:literal) => {
        serde_json::from_str::<Value>(include_str!(concat!(
            "../tests/fixtures/markets/",
            $epic,
            ".json"
        )))
        .expect("a captured body parses")
    };
}

/// The conversion pairs the demo gateway answered, for the converting door's `helper`: EUR/USD and GBP/USD Mini.
fn captured_pairs(name: &str) -> Result<Option<Value>, IgPropertiesError> {
    Ok(match name {
        "CS.D.EURUSD.MINI.IP" => Some(captured!("CS.D.EURUSD.MINI.IP")),
        "CS.D.GBPUSD.MINI.IP" => Some(captured!("CS.D.GBPUSD.MINI.IP")),
        _ => None,
    })
}

fn near(got: f64, want: f64) -> bool {
    (got - want).abs() <= 1e-9 * want.abs().max(1.0)
}

/// **Every class whose minimum deal was booked on the demo is admitted on a USD account, on the numbers it booked.**
/// An index, a commodity, a coin and a bond future (typed CURRENCIES, INDICES, COMMODITIES or RATES), undated or
/// dated: the tick is the body's own price step (`10^-decimalPlacesFactor`), the minimum is `minDealSize`, one unit of size is worth
/// `contractSize` of the epic's money per level, and the margin is IG's base factor. Each row is a deal that was
/// placed and closed 2026-10-28 / 2026-10-30 (the margin and the P/L matched `size x contractSize x level`), except
/// the two marked: same shape, never dealt.
///
/// RED on the base: `class_refusal` refused every type but CURRENCIES, and an epic that is no pair was refused for
/// its `onePipMeans`.
#[test]
fn a_usd_contract_epic_of_every_measured_class_is_admitted_on_the_numbers_the_demo_booked() {
    // The tick is each body's `decimalPlacesFactor` (2, 1 or 0 places), never the whole point of the pip.
    for (epic, market, tick, min, multiplier, margin) in [
        ("IX.D.SPTRD.IFD.IP", captured!("IX.D.SPTRD.IFD.IP"), 0.01, 1.0, 250.0, 0.005),
        ("IX.D.SPTRD.IFMM.IP", captured!("IX.D.SPTRD.IFMM.IP"), 0.01, 1.0, 1.0, 0.005),
        ("IX.D.DOW.BMU.IP", captured!("IX.D.DOW.BMU.IP"), 0.1, 0.1, 1.0, 0.005),
        ("IX.D.DOW.IFD.IP", captured!("IX.D.DOW.IFD.IP"), 0.1, 0.2, 10.0, 0.005), // never dealt
        ("IX.D.DAX.IFMS.IP", captured!("IX.D.DAX.IFMS.IP"), 0.1, 0.5, 1.0, 0.005),
        ("CC.D.CL.BMU.IP", captured!("CC.D.CL.BMU.IP"), 0.1, 0.01, 1.0, 0.015),
        ("CC.D.NG.BMU.IP", captured!("CC.D.NG.BMU.IP"), 1.0, 0.5, 1.0, 0.03), // never dealt
        ("CS.D.BITCOIN.CFD.IP", captured!("CS.D.BITCOIN.CFD.IP"), 1.0, 0.001, 1.0, 0.10),
        ("CS.D.CFDGOLD.BMU.IP", captured!("CS.D.CFDGOLD.BMU.IP"), 0.01, 0.1, 1.0, 0.005),
        ("IR.D.BOND100.FBMU2.IP", captured!("IR.D.BOND100.FBMU2.IP"), 0.1, 1.0, 1.0, 0.005),
        ("MT.D.GC.FBMU3.IP", captured!("MT.D.GC.FBMU3.IP"), 0.01, 0.5, 1.0, 0.005),
    ] {
        let facts =
            market_facts(epic, &market, "USD").unwrap_or_else(|why| panic!("{epic}: {why}"));
        assert_eq!(
            facts.properties,
            SymbolProperties {
                tick_size: tick,
                step_size: min,
                min_qty: min,
                ..SymbolProperties::default()
            },
            "{epic}"
        );
        assert_eq!(facts.contract_value, ContractValue::linear(multiplier), "{epic}");
        assert!(
            facts.margin_rate.is_some_and(|m| near(m, margin)),
            "{epic}: {:?}",
            facts.margin_rate
        );
    }
}

/// **An index or a bond quoted in another money is rated through IG's FX Mini family**: the DAX and the Bund in euros,
/// the FTSE in pounds, on a USD account, each converted at the inverse of its own table's `baseExchangeRate` (the
/// reading the demo gateway's tables fit), believed because the conversion pair's mid (EUR/USD, GBP/USD Mini) agrees
/// within 2%. The plain door still refuses them in words (nothing converts a quote currency there).
///
/// RED on the base: none of them was admitted.
#[test]
fn an_index_in_euros_or_pounds_is_rated_through_the_fx_mini_conversion_pair() {
    for (epic, market, quote, min, multiplier) in [
        ("IX.D.DAX.IFD.IP", captured!("IX.D.DAX.IFD.IP"), "EUR", 0.1, 25.0),
        ("IX.D.DAX.FBMU1.IP", captured!("IX.D.DAX.FBMU1.IP"), "EUR", 0.5, 1.0),
        ("IR.D.FGBL.FWM2.IP", captured!("IR.D.FGBL.FWM2.IP"), "EUR", 1.0, 2.0),
        ("IX.D.FTSE.CFD.IP", captured!("IX.D.FTSE.CFD.IP"), "GBP", 0.5, 10.0),
    ] {
        let mut helper = |name: &str| captured_pairs(name);
        let got = quoted_market_facts(epic, &market, "USD", 5_000, &mut helper)
            .unwrap_or_else(|why| panic!("{epic}: {}", why.text()));
        assert_eq!(got.account_currency, "USD");
        assert_eq!(got.contract_value, Some(ContractValue::linear(multiplier)), "{epic}");
        assert_eq!(got.properties.min_qty, min, "{epic}");
        assert_eq!(got.properties.tick_size, 0.1, "{epic}: one decimal place, not the whole point");
        let (rate, reading) =
            got.quote.unwrap_or_else(|| panic!("{epic}: a foreign money needs a rate"));
        assert_eq!(rate.quote_currency.word(), quote, "{epic}");
        let base = market["instrument"]["currencies"][0]["baseExchangeRate"].as_f64().unwrap();
        let x = rate.account_per_quote.get();
        assert!(near(x, 1.0 / base), "{epic}: {x}");
        assert_eq!(reading, quote_rate::QuoteRateReading::BaseRowInverse, "{epic}");
        assert_eq!(rate.as_of_ms, 5_000, "{epic}: stamped with the ask");

        let why = refused(epic, &market, "USD");
        assert_eq!(
            why,
            RefusalIgSymbol::QuotedInAnotherCurrency {
                epic: epic.to_string(),
                quote: quote.to_string(),
                account_currency: "USD".to_string(),
            }
        );
    }
    // no conversion pair to witness the rate: refused in words, never valued at par
    let mut none = |_: &str| Ok(None);
    let why = quoted_market_facts(
        "IX.D.FTSE.CFD.IP",
        &captured!("IX.D.FTSE.CFD.IP"),
        "USD",
        1,
        &mut none,
    )
    .expect_err("no witness");
    assert_eq!(
        why,
        IgPropertiesError::NoRate(Box::new(RefusalIgRate::NoPairListed {
            what: "IX.D.FTSE.CFD.IP is quoted in GBP on a USD account".to_string(),
            first: "CS.D.GBPUSD.MINI.IP".to_string(),
            second: "CS.D.USDGBP.MINI.IP".to_string(),
        }))
    );
}

/// **USDJPY Mini is admitted** (its `lotSize` 100 is no fence: measured 2026-10-28, margin 0.2 x 10000 x 0.5% and the
/// P/L 0.2 x 10000 JPY per 1.0 of price, `lotSize` playing no part) on the converting door, in yen at the price's rate.
///
/// RED on the base: refused for `lotSize` 100.
#[test]
fn usdjpy_mini_with_its_lot_of_100_is_admitted_in_yen() {
    let epic = "CS.D.USDJPY.MINI.IP";
    let market = captured!("CS.D.USDJPY.MINI.IP");
    let mut helper = |name: &str| captured_pairs(name);
    let got = quoted_market_facts(epic, &market, "USD", 1, &mut helper).expect("admitted");
    assert_eq!(got.contract_value, Some(ContractValue::linear(10_000.0)));
    assert_eq!((got.properties.tick_size, got.properties.min_qty), (0.001, 0.2), "three decimals");
    let (rate, _) = got.quote.expect("yen need a rate");
    assert_eq!(rate.quote_currency.word(), "JPY");
    let x = rate.account_per_quote.get();
    assert!(x > 0.006 && x < 0.007, "{x}");
}

/// **What is refused is refused by name, from the bodies IG answered**: a share (the commission measured on one Apple
/// share, and no stream), a UK share, the options (type UNKNOWN), a spread-bet epic (its DFB deal answered 403 on this
/// CFD login) and gold's DFB epic (named for the spread bet, not for its missing stream).
///
/// RED on the base for the spread bets (the sentence did not carry the 403) and the shares (no commission figure).
#[test]
fn a_share_an_option_and_a_spread_bet_are_refused_by_name_from_the_captured_bodies() {
    let reason = |epic: &str, market: Value| match refused(epic, &market, "USD") {
        RefusalIgSymbol::TypeNotMeasured { what, .. } => what,
        other => panic!("{epic}: {other:?}"),
    };
    let share = reason("UA.D.AAPL.CASH.IP", captured!("UA.D.AAPL.CASH.IP"));
    let option = reason("OP.D.FTSE2.8300C.IP", captured!("OP.D.FTSE2.8300C.IP"));
    assert_ne!(share, option, "a share and an option each have their own reason");
    for (epic, market, id, reason) in [
        (
            "UA.D.AAPL.CASH.IP",
            captured!("UA.D.AAPL.CASH.IP"),
            RefusalIgSymbolId::TypeNotMeasured,
            Some(share),
        ),
        (
            "UD.D.VODUS.CASH.IP",
            captured!("UD.D.VODUS.CASH.IP"),
            RefusalIgSymbolId::TypeNotMeasured,
            Some(share),
        ),
        (
            "KA.D.VOD.CASH.IP",
            captured!("KA.D.VOD.CASH.IP"),
            RefusalIgSymbolId::TypeNotMeasured,
            Some(share),
        ),
        (
            "OP.D.FTSE2.8300C.IP",
            captured!("OP.D.FTSE2.8300C.IP"),
            RefusalIgSymbolId::TypeNotMeasured,
            Some(option),
        ),
        (
            "OP.D.SPX1.5000P.IP",
            captured!("OP.D.SPX1.5000P.IP"),
            RefusalIgSymbolId::TypeNotMeasured,
            Some(option),
        ),
        (
            "IX.D.SPTRD.DAILY.IP",
            captured!("IX.D.SPTRD.DAILY.IP"),
            RefusalIgSymbolId::SpreadBet,
            None,
        ),
        (
            "CS.D.USCGC.TODAY.IP",
            captured!("CS.D.USCGC.TODAY.IP"),
            RefusalIgSymbolId::SpreadBet,
            None,
        ),
    ] {
        let why = refused(epic, &market, "USD");
        let (named, what) = match &why {
            RefusalIgSymbol::TypeNotMeasured { epic, what, .. } => (epic.as_str(), Some(*what)),
            RefusalIgSymbol::SpreadBet { epic } => (epic.as_str(), None),
            other => panic!("{epic}: {other:?}"),
        };
        assert_eq!((why.id(), named, what), (id, epic, reason), "{epic}: {why}");
    }
}

/// **The identity the contract shape rests on holds on every body captured**: `contractSize` equals `valueOfOnePip`
/// x `snapshot.scalingFactor` (IG quotes levels in pips, so a pip of one contract is worth `valueOfOnePip`). It is why
/// the cross-check needs no `onePipMeans` words ("1 Index Point", "1 cent per barrel", "0.001 $ per MMBtu", "1").
#[test]
fn the_contract_size_is_the_value_of_a_pip_times_the_scaling_factor_on_every_captured_epic() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/markets");
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).expect("the fixture directory") {
        let path = entry.expect("entry").path();
        let body: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let i = &body["instrument"];
        if i["type"] == "SHARES" {
            continue; // a share carries neither a contract size nor a value of a pip
        }
        let (cs, vop, sf) = (
            get_f64(i, "contractSize"),
            get_f64(i, "valueOfOnePip"),
            body["snapshot"]["scalingFactor"].as_f64().unwrap(),
        );
        assert!(
            near(cs, vop * sf),
            "{}: contractSize {cs} vs valueOfOnePip {vop} x scalingFactor {sf}",
            path.display()
        );
        seen += 1;
    }
    assert!(seen >= 20, "{seen} bodies read");
}

/// **No committed IG value is newly refused by the one guard** (decision 0346, row 56): every captured market body's pip
/// (its pair's `onePipMeans`, else `1 / scalingFactor`, as `market_facts` reads it) is on the wire's grid and its stated
/// decimals are its tick, and every `scalingFactor` the committed search and category bodies state gives a pip on the
/// grid. No body was refused here before either: the same test passes under the old millionth of a step.
#[test]
fn every_committed_pip_and_price_step_is_on_the_grid_as_before() {
    fn scalings(v: &Value, out: &mut Vec<f64>) {
        match v {
            Value::Object(fields) => fields.iter().for_each(|(k, v)| match k.as_str() {
                "scalingFactor" => out.extend(v.as_f64()),
                _ => scalings(v, out),
            }),
            Value::Array(items) => items.iter().for_each(|v| scalings(v, out)),
            _ => {}
        }
    }
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let read = |path: &std::path::Path| -> Value {
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    };
    let mut bodies = 0;
    for entry in std::fs::read_dir(fixtures.join("markets")).expect("the fixture directory") {
        let path = entry.expect("entry").path();
        let body = read(&path);
        let pip = pip_and_pair(body["instrument"]["onePipMeans"].as_str().unwrap_or(""))
            .map_or_else(|| 1.0 / body["snapshot"]["scalingFactor"].as_f64().unwrap(), |p| p.0);
        let places = body["snapshot"]["decimalPlacesFactor"].as_u64().unwrap();
        assert!(whole_steps(pip, WIRE_PRICE_STEP), "{}: pip {pip}", path.display());
        let step = 1.0 / 10f64.powi(i32::try_from(places).unwrap());
        assert_eq!(price_step(&body, pip), step, "{}: pip {pip}", path.display());
        bodies += 1;
    }
    assert!(bodies >= 28, "{bodies} bodies read");
    let mut stated = Vec::new();
    for name in ["markets_search.json", "markets_search_pairs.json", "categories/pages.json"] {
        scalings(&read(&fixtures.join(name)), &mut stated);
    }
    assert!(stated.len() >= 46, "{} scaling factors read", stated.len());
    for scaling in stated {
        assert!(whole_steps(1.0 / scaling, WIRE_PRICE_STEP), "scalingFactor {scaling}");
    }
}

/// The contract shape's own refusals, from the DAX body: an epic that is no pair needs its snapshot's scaling factor
/// (its pip), exactly one dealing currency (the money its levels are in), and a `valueOfOnePip` that agrees.
#[test]
fn a_contract_epic_whose_grid_or_money_is_not_stated_is_refused_in_words() {
    let epic = "IX.D.DAX.IFMS.IP"; // quoted in USD: the plain door is enough
    let edited = |edit: &dyn Fn(&mut Value)| {
        let mut market = captured!("IX.D.DAX.IFMS.IP");
        edit(&mut market);
        market
    };
    let two = || {
        edited(&|m| {
            m["instrument"]["currencies"] = json!([{ "code": "USD" }, { "code": "EUR" }]);
        })
    };
    let rows: Vec<(&str, Value, RefusalIgSymbolId)> = vec![
        (
            "no scaling factor",
            edited(&|m| {
                m["snapshot"].as_object_mut().unwrap().remove("scalingFactor");
            }),
            RefusalIgSymbolId::NoLevelGrid,
        ),
        (
            "a zero scaling factor",
            edited(&|m| m["snapshot"]["scalingFactor"] = json!(0)),
            RefusalIgSymbolId::NoLevelGrid,
        ),
        (
            "no currency",
            edited(&|m| m["instrument"]["currencies"] = json!([])),
            RefusalIgSymbolId::NoDealingCurrency,
        ),
        ("two currencies", two(), RefusalIgSymbolId::SeveralDealingCurrencies),
        (
            "a value of a pip that disagrees",
            edited(&|m| m["instrument"]["valueOfOnePip"] = json!("25.00")),
            RefusalIgSymbolId::SizeNotContracts,
        ),
        (
            "a scaling factor that breaks the identity",
            edited(&|m| m["snapshot"]["scalingFactor"] = json!(100)),
            RefusalIgSymbolId::SizeNotContracts,
        ),
        (
            "sized in shares",
            edited(&|m| m["instrument"]["unit"] = json!("SHARES")),
            RefusalIgSymbolId::NotSizedInContracts,
        ),
    ];
    for (what, market, id) in rows {
        let why = refused(epic, &market, "USD");
        assert_eq!(why.id(), id, "{what}: {why}");
    }
    assert_eq!(
        refused(epic, &two(), "USD"),
        RefusalIgSymbol::SeveralDealingCurrencies {
            epic: epic.to_string(),
            count: 2,
            listed: "USD, EUR".to_string(),
        }
    );
}

/// **The price step must divide the pip on an epic that is no pair too**: the DAX body rescaled to quote in tenths
/// (`scalingFactor` 10, a pip of 0.1, `valueOfOnePip` 0.1 so the money identity still holds) is admitted at one place
/// (0.1) and two (0.01), and states no tick at none: a whole point is coarser than its pip.
#[test]
fn a_contract_epics_step_must_divide_its_pip() {
    let tick = |places: u64| {
        let mut market = captured!("IX.D.DAX.IFMS.IP");
        market["snapshot"]["scalingFactor"] = json!(10);
        market["snapshot"]["decimalPlacesFactor"] = json!(places);
        market["instrument"]["valueOfOnePip"] = json!("0.1");
        market_facts("IX.D.DAX.IFMS.IP", &market, "USD").expect("admitted").properties.tick_size
    };
    assert_eq!((tick(1), tick(2), tick(0)), (0.1, 0.01, 0.0));
}

/// **A pip is on the wire's grid by the one guard** (decision 0346, row 56): `0.000100000001` is 10.0000001 wire steps,
/// a ten-millionth of a step off the grid. BEFORE, a millionth of a step forgave it: the epic was admitted at a tick of
/// 0.00001 and its pip a ten-millionth off its levels' grid. NOW it is refused as off the wire's grid. Every pip on the
/// grid is admitted as before (`0.0001` here, a contract epic's `1 / scalingFactor` in
/// `a_contract_epics_step_must_divide_its_pip`, the captured epics in
/// `the_contract_size_is_the_value_of_a_pip_times_the_scaling_factor_on_every_captured_epic`).
#[test]
fn a_pip_off_the_wire_grid_past_the_guard_is_refused() {
    let market = edited(|m| m["instrument"]["onePipMeans"] = json!("0.000100000001 USD/EUR"));
    assert_eq!(refused(EPIC, &market, "USD").id(), RefusalIgSymbolId::PipOffWireGrid);
    let on = edited(|m| m["instrument"]["onePipMeans"] = json!("0.0001 USD/EUR"));
    assert_eq!(market_facts(EPIC, &on, "USD").expect("admitted").properties.tick_size, 0.00001);
}

/// A market that is not `TRADEABLE` is named in words at the admission (and admitted all the same); a tradeable
/// one and one that states no status say nothing.
#[test]
fn a_market_that_is_not_tradeable_is_named_and_a_tradeable_one_is_silent() {
    assert_eq!(not_tradeable_words(EPIC, &eurusd()), None, "TRADEABLE");
    let mut closed = eurusd();
    closed["snapshot"]["marketStatus"] = json!("CLOSED");
    let words = not_tradeable_words(EPIC, &closed).expect("CLOSED is named");
    assert!(words.contains(EPIC) && words.contains("`CLOSED`"), "{words}");
    assert!(market_facts(EPIC, &closed, "USD").is_ok(), "the facts are the same: it is only said");
    let mut unstated = eurusd();
    unstated["snapshot"] = json!({});
    assert_eq!(not_tradeable_words(EPIC, &unstated), None, "no status is no verdict");
    assert_eq!(not_tradeable_words(EPIC, &json!({})), None);
}

/// The admission's three-way split: a STATED word that is not `TRADEABLE` is named as IG wrote it, a word this
/// build does not know included; `TRADEABLE` is silent in any case and padding; a blank or unreadable word is no
/// statement (`CLOSED` and an absent status are
/// `a_market_that_is_not_tradeable_is_named_and_a_tradeable_one_is_silent`'s).
#[test]
fn only_a_stated_status_that_is_not_tradeable_is_named_whatever_its_case() {
    let words = |status: Value| {
        not_tradeable_words(EPIC, &edited(|m| m["snapshot"]["marketStatus"] = status))
    };
    for named in [
        "HALTED",
        "closed",
        "EDITS_ONLY",
        " OFFLINE ",
        "ON_AUCTION",
        "ON_AUCTION_NO_EDITS",
        "SUSPENDED",
    ] {
        let said = words(json!(named)).unwrap_or_else(|| panic!("{named:?} is named"));
        let word = named.trim();
        assert!(said.contains(&format!("marketStatus `{word}`, not TRADEABLE")), "{said}");
    }
    for silent in
        [json!("tradeable"), json!(" Tradeable "), json!(""), json!("   "), Value::Null, json!(7)]
    {
        assert_eq!(words(silent.clone()), None, "{silent}");
    }
}

#[test]
fn the_account_currency_is_the_rows_own_and_never_a_guess() {
    let accounts = json!({ "accounts": [
        { "accountId": "A", "currency": "GBP" },
        { "accountId": "B", "currency": " usd " },
        { "accountId": "C" },
        { "accountId": "D", "currency": "dollars" },
    ] });
    assert_eq!(parse_account_currency(&accounts, "B"), Ok(vike_model::Asset::USD));
    assert_eq!(
        parse_account_currency(&accounts, "A").as_ref().map(vike_model::Asset::word),
        Ok("GBP")
    );
    let unreadable =
        |id: &str| RefusalIgSymbol::AccountCurrencyUnreadable { account_id: id.into() };
    for (id, refusal) in [
        ("C", unreadable("C")),
        ("D", unreadable("D")),
        ("Z", RefusalIgSymbol::AccountNotListed { account_id: "Z".to_string() }),
    ] {
        assert_eq!(parse_account_currency(&accounts, id), Err(refusal), "{id}");
    }
    assert!(parse_account_currency(&json!({}), "A").is_err(), "no first-row fallback, no default");
}

/// The account's type is the row's own, upper-cased, and absent when the row states none (it is a refusal
/// only when it says something other than CFD, on the door that converts).
#[test]
fn the_account_type_is_the_rows_own_or_absent() {
    let accounts = json!({ "accounts": [
        { "accountId": "A", "accountType": "CFD" },
        { "accountId": "B", "accountType": " spreadbet " },
        { "accountId": "C" },
        { "accountId": "D", "accountType": "" },
    ] });
    assert_eq!(parse_account_type(&accounts, "A").as_deref(), Some("CFD"));
    assert_eq!(parse_account_type(&accounts, "B").as_deref(), Some("SPREADBET"));
    for id in ["C", "D", "Z"] {
        assert_eq!(parse_account_type(&accounts, id), None, "{id}");
    }
    assert_eq!(parse_account_type(&json!({}), "A"), None);
}

/// Only an epic stands in a URL path: the one epic-shape rule (`non_epic_refusal`, over `vike_catalog::is_ig_epic`).
#[test]
fn only_an_epics_own_characters_stand_in_a_path() {
    for ok in [EPIC, "IX.D.SPTRD.DAILY.IP", "CS.D.EUR_USD.1.IP"] {
        assert_eq!(non_epic_refusal(ok), None, "{ok}");
    }
    let long = "A".repeat(65);
    for bad in ["", "a b", "CS.D.EURUSD/../x", "A?x=1", "é", long.as_str()] {
        assert!(non_epic_refusal(bad).is_some(), "{bad:?}");
    }
}

// ---- the conversion-pair memory, the key's allowance, the failure classes (vendor-doc review) -----------------

fn source() -> IgPropertiesSource {
    use vike_model::secret::Secret;
    IgPropertiesSource::new(IgConfig {
        api_key: Secret::new("k".to_string()),
        identifier: Secret::new("i".to_string()),
        password: Secret::new("p".to_string()),
        rest_base: "http://127.0.0.1:1".to_string(),
        account_pin: None,
        fx_clock: None,
    })
}

/// What a read of a pair that was asked for and must not have been would be.
fn not_asked() -> Result<Value, IgPropertiesError> {
    panic!("the pair was remembered: IG must not be asked")
}

/// **IG's "no such epic" for a conversion pair is believed for an hour only when its `errorCode` SAYS the epic is
/// missing**; any other 400/404 (a generic `invalid.input`, a gateway's bare 404, a code this adapter has never
/// seen) is believed for five minutes. It used to be an hour for ANY 400/404 by status alone, so one hiccup on
/// `CS.D.GBPUSD.MINI.IP` made every pound-quoted cross `NoRate` for 3,600 s against an engine that denies opening
/// orders at 120 s. The codes are the documented `error.public-api.epic-not-found` (labs.ig.com, markets-epic) and
/// the older spelling this crate's tests were written against.
#[test]
fn a_pair_ig_says_is_no_epic_is_remembered_for_an_hour_and_any_other_400_or_404_for_five_minutes() {
    let name = "CS.D.GBPUSD.MINI.IP";
    let t0 = Instant::now();
    for (what, status, code, keep) in [
        ("the documented code", 404, "error.public-api.epic-not-found", MISSING_SPELLING_KEEP),
        (
            "the older spelling",
            404,
            "error.service.marketdata.instrument.epic.unavailable",
            MISSING_SPELLING_KEEP,
        ),
        ("a generic 400", 400, "invalid.input", UNCODED_MISSING_KEEP),
        ("a bare 404", 404, "{}", UNCODED_MISSING_KEEP),
        ("a gateway page", 404, "<html>Not Found</html>", UNCODED_MISSING_KEEP),
        // the code is read WHOLE: words that merely contain it are no code (they once matched as a substring)
        (
            "a code inside words",
            404,
            "proxy: error.public-api.epic-not-found",
            UNCODED_MISSING_KEEP,
        ),
    ] {
        let src = source();
        let said = || Err(market_read_failed(name, &IG_HTTP.error(status, code)));
        assert_eq!(src.remembered_pair(name, t0, said), Ok(None), "{what}");
        let just_inside = t0 + keep - Duration::from_secs(1);
        assert_eq!(src.remembered_pair(name, just_inside, not_asked), Ok(None), "{what}");
        // past the keep IG is asked again: and answers this time
        let past = t0 + keep + Duration::from_secs(1);
        let body = json!({ "instrument": { "epic": name } });
        let answered = src.remembered_pair(name, past, || Ok(body.clone()));
        assert_eq!(answered, Ok(Some(body)), "{what}");
    }
    assert!(UNCODED_MISSING_KEEP <= Duration::from_secs(300));
    assert!(UNCODED_MISSING_KEEP < MISSING_SPELLING_KEEP);
}

/// **A successful read of the name forgets what was remembered about it**: the five minutes are not a sentence.
/// (`market` does the forgetting for every path that reads a name, the pair's own refresh included.)
#[test]
fn a_successful_read_of_a_pair_forgets_the_memory_of_its_absence() {
    let name = "CS.D.GBPUSD.MINI.IP";
    let t0 = Instant::now();
    let src = source();
    assert_eq!(
        src.remembered_pair(name, t0, || Err(IgPropertiesError::Refused(
            RefusalIgSymbol::MarketReadFailed {
                epic: name.to_string(),
                why: "IG error 404: {}".into()
            }
        ))),
        Ok(None)
    );
    assert!(src.conversion.lock().unwrap().missing.contains_key(name));
    // a read of the same name by another path succeeded meanwhile (a held GBPUSD position's own refresh)
    src.conversion.lock().unwrap().missing.remove(name);
    let body = json!({ "instrument": { "epic": name } });
    assert_eq!(
        src.remembered_pair(name, t0 + Duration::from_secs(1), || Ok(body.clone())),
        Ok(Some(body))
    );
    // other failures (a 503, a cap spent) are not an answer about the pair at all: nothing is remembered
    let src = source();
    let failed = IgPropertiesError::Unavailable(
        RefusalIgSymbol::MarketReadFailed { epic: name.to_string(), why: "IG error 503".into() },
        ErrorKind::ServerError,
    );
    let err = src.remembered_pair(name, t0, || Err(failed.clone()));
    assert_eq!(err, Err(failed), "the failure is handed on with its kind");
    assert!(src.conversion.lock().unwrap().missing.is_empty());
}

/// **The cap follows the key's own allowance**: two thirds of `allowanceAccountOverall` (30 by default is the 20 this
/// adapter chose), read from the object or from the list row of OUR key, and a figure that is not a positive number
/// is no figure (the fallback stands).
#[test]
fn the_keys_allowance_is_read_from_either_shape_and_never_guessed() {
    assert_eq!(parse_account_allowance(&json!({ "allowanceAccountOverall": 30 }), "k"), Some(30));
    assert_eq!(
        parse_account_allowance(
            &json!([
                { "apiKey": "other", "allowanceAccountOverall": 5 },
                { "apiKey": "K", "allowanceAccountOverall": "60" }
            ]),
            "k"
        ),
        Some(60),
        "our key's row, the key compared without case, a numeric string a number"
    );
    for (what, body) in [
        ("our key is not listed", json!([{ "apiKey": "other", "allowanceAccountOverall": 5 }])),
        ("an empty list", json!([])),
        ("no figure", json!({ "allowanceApplicationOverall": 60 })),
        ("zero", json!({ "allowanceAccountOverall": 0 })),
        ("negative", json!({ "allowanceAccountOverall": -3 })),
        ("text", json!({ "allowanceAccountOverall": "plenty" })),
        ("a string body", json!("busy")),
        ("null", Value::Null),
    ] {
        assert_eq!(parse_account_allowance(&body, "k"), None, "{what}");
    }
    assert_eq!(
        allowance_cap(30),
        MAX_READS_PER_MINUTE,
        "IG's default allowance is this adapter's 20"
    );
    assert_eq!(allowance_cap(60), 40);
    assert_eq!(
        allowance_cap(1),
        MIN_READS_PER_MINUTE,
        "a tiny figure does not switch the reads off"
    );
    assert_eq!(allowance_cap(1_000_000), MAX_READS_CEILING);
}

/// **Which login failures only a CHANGE cures**: the details refused (401), a malformed request (400) and a key
/// refused for another reason than its allowance (403). A timeout, a reset, a 429, a 5xx and an allowance 403
/// are "not now".
#[test]
fn only_a_refused_login_is_a_failure_to_remember() {
    assert!(login_refused_for_good(401, "error.security.invalid-details"));
    assert!(login_refused_for_good(401, "error.security.too-many-failed-attempts"));
    assert!(login_refused_for_good(400, "invalid.input"));
    assert!(login_refused_for_good(403, "error.security.api-key-disabled"));
    assert!(!login_refused_for_good(403, "error.public-api.exceeded-api-key-allowance"));
    for status in [0, 1, 429, 500, 502, 503, 504] {
        assert!(!login_refused_for_good(status, "x"), "{status}");
    }
}

/// **IG's 403s are decided on the CODE, read whole** (`IgErrorCode`): each documented key refusal is for good and
/// final, each documented allowance is "not now" and a rate limit, as before. A code this bridge does not know (a
/// renamed allowance, a proxy's page) neither parks the login for good nor makes the start final: it is asked again.
/// MUTATION PROOF: answer `Unknown` as `refuses_the_key` and the renamed allowance parks the account.
#[test]
fn an_unknown_403_code_never_parks_the_account_for_good() {
    let refusals = [
        "error.security.api-key-disabled",
        "error.security.api-key-invalid",
        "error.security.api-key-restricted",
        "error.security.api-key-revoked",
        "endpoint.unavailable.for.api-key",
        "error.public-api.failure.stockbroking-not-supported",
    ];
    for code in refusals {
        assert!(IgErrorCode::of(code).refuses_the_key(), "{code}");
        assert!(login_refused_for_good(403, code), "{code}");
        assert_eq!(call_kind(&IG_HTTP.error(403, code)), ErrorKind::Auth, "{code}");
    }
    let allowances = [
        "error.public-api.exceeded-account-allowance",
        "error.public-api.exceeded-account-trading-allowance",
        "error.public-api.exceeded-api-key-allowance",
        "error.public-api.exceeded-account-historical-data-allowance",
    ];
    for code in allowances {
        assert!(IgErrorCode::of(code).is_allowance(), "{code}");
        assert!(!login_refused_for_good(403, code), "{code}");
        assert_eq!(call_kind(&IG_HTTP.error(403, code)), ErrorKind::RateLimited, "{code}");
    }
    for unknown in [
        "error.public-api.exceeded-account-request-limit",
        "error.public-api.rate-limit",
        "<html>Forbidden</html>",
    ] {
        assert_eq!(IgErrorCode::of(unknown), IgErrorCode::Unknown(unknown.to_string()));
        assert!(!login_refused_for_good(403, unknown), "{unknown}: not for good");
        let kind = call_kind(&IG_HTTP.error(403, unknown));
        assert_eq!(kind, ErrorKind::UnmappedCode, "{unknown}");
        assert!(!kind.is_terminal(), "{unknown}: the start is asked again, never parked");
    }
    // Only the WHOLE code is a code: one inside other words is not.
    assert_eq!(
        IgErrorCode::of("proxy: error.security.api-key-disabled"),
        IgErrorCode::Unknown("proxy: error.security.api-key-disabled".to_string())
    );
    // Every known code reads back to itself, and the other statuses are untouched.
    for code in IgErrorCode::KNOWN {
        assert_eq!(IgErrorCode::of(code.as_str()), code);
    }
    assert_eq!(call_kind(&IG_HTTP.error(401, "anything")), ErrorKind::Auth);
    assert_eq!(call_kind(&IG_HTTP.error(400, "anything")), ErrorKind::InvalidRequest);
}

/// **The market list takes at most half of the first looks, and its reads ARE first looks** (`LISTING_SHARE_DIVISOR`):
/// a first look at an epic the account trades always has the other half while the list is read, and the refresh
/// reserve stays whole. MUTATION PROOF: count a list read as `Full` and the first looks after it get ten, not five.
#[test]
fn the_market_list_spends_half_the_first_looks_and_leaves_the_rest_and_the_reserve() {
    let s = source();
    let first_look_cap = MAX_READS_PER_MINUTE - MAX_READS_PER_MINUTE / REFRESH_RESERVE_DIVISOR;
    let listing_cap = first_look_cap / LISTING_SHARE_DIVISOR;
    assert_eq!((first_look_cap, listing_cap), (10, 5), "at the default cap of 20");
    for _ in 0..listing_cap {
        s.spend_read(ReadBudget::Listing).expect("within the list's share");
    }
    assert!(s.spend_read(ReadBudget::Listing).is_err(), "the list's share is spent");
    for _ in listing_cap..first_look_cap {
        s.spend_read(ReadBudget::FirstLook).expect("a first look has the other half");
    }
    assert!(
        s.spend_read(ReadBudget::FirstLook).is_err(),
        "the list's reads counted as first looks"
    );
    for _ in first_look_cap..MAX_READS_PER_MINUTE {
        s.spend_read(ReadBudget::Full).expect("the refresh reserve is whole");
    }
    assert!(s.spend_read(ReadBudget::Full).is_err(), "the cap is the cap");
}
