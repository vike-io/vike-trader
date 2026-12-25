//! The measured class rows (metals, indices, commodities, treasuries, FX indices, share and crypto CFDs).

use super::*;
use crate::refusals::RefusalFxcmSymbolId;
use crate::test_support::offer;
use serde_json::json;

// ---- the classes: metals, indices, commodities, treasuries, FX indices, share and crypto CFDs -----------------

fn tradable(offers: &mut [Offer], name: &str) {
    tweak(offers, name, |o| o.subscription = "T".to_string());
}

#[test]
fn every_measured_class_row_has_a_class_a_quote_currency_and_terms() {
    let rows = classes();
    assert_eq!(rows.len(), 449);
    let mut seen = std::collections::BTreeMap::new();
    for o in &rows {
        let class = InstrumentType::of(o.instrument_type)
            .unwrap_or_else(|| panic!("{}: type", o.instrument));
        assert_ne!(
            class,
            InstrumentType::Forex,
            "{}: a forex row in the class fixture",
            o.instrument
        );
        *seen.entry(o.instrument_type).or_insert(0) += 1;
        assert_eq!(
            quote_currency_of(o).unwrap_or_else(|why| panic!("{}: {why}", o.instrument)),
            o.contract_currency,
            "{}: a CFD is quoted in its ContractCurrency",
            o.instrument
        );
        let terms = o.terms.as_ref().unwrap_or_else(|| panic!("{}: no terms", o.instrument));
        assert!(
            terms.min_qty >= 1 && terms.max_qty >= terms.min_qty,
            "{}: {terms:?}",
            o.instrument
        );
        assert_eq!(terms.min_qty % o.base_unit, 0, "{}: the minimum is whole lots", o.instrument);
        assert_eq!(terms.margin_per_lot, None, "{}: the demo states no margin", o.instrument);
        assert!((0..=8).contains(&o.digits) && o.base_unit >= 1, "{}", o.instrument);
    }
    // 14 indices, 19 commodities, 10 treasuries, 2 bullion, 3 FX indices, 374 share CFDs, 27 crypto CFDs
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        [(2, 14), (3, 19), (4, 10), (5, 2), (7, 3), (8, 374), (9, 27)]
    );
    // every row has a user name and no two rows share one: a symbol names one row (decision 0290)
    let mut names: Vec<String> = rows
        .iter()
        .map(|o| {
            crate::instrument::names::user_name_of_offer(o)
                .unwrap_or_else(|| panic!("{}: no user name", o.instrument))
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), rows.len());
}

/// **The catalog's value of a name agrees with the row's** (decision 0170's catalog amendment): over every row of
/// the measured table, a currency pair's user name is linear 1.0 in `vike_catalog::contract_value` (what a
/// paper book and a backtest read) and in [`contract_value_of`] (what the live facts lane forwards), and every
/// CFD-class row, whose `ContractMultiplier` only the row states, gets no catalog value.
#[test]
fn the_catalogs_value_of_a_name_is_the_rows_or_none() {
    let table = whole_table();
    let mut pairs = 0;
    for o in &table {
        let name = crate::instrument::names::user_name_of_offer(o).expect("a user name");
        let catalog = vike_catalog::contract_value("fxcm", &name);
        if InstrumentType::of(o.instrument_type) == Some(InstrumentType::Forex) {
            assert_eq!(catalog, Some(contract_value_of(o).unwrap_or_default()), "{name}");
            pairs += 1;
        } else {
            assert_eq!(catalog, None, "{name}: a CFD's unit is its row's");
        }
    }
    assert_eq!(pairs, 48, "the 48 forex rows of the EUR demo");
}

/// **The user name finds the venue's row** (decision 0290, the translator over the row the catalog makes of it, ignoring
/// ASCII case): `USOIL.CFD` is `USOil`, `XAUUSD` is `XAU/USD`, `NVDA.EXT.CFD` is `NVDA.ext`, `COPPER.CFD` is `Copper`.
/// The venue's own spelling and the old engine spellings are no user name and find nothing.
#[test]
fn the_user_name_finds_the_venues_row() {
    let table = whole_table();
    let named = |symbol: &str| row_for(&table, symbol).unwrap().map(|o| o.instrument.as_str());
    assert_eq!(named("USOIL.CFD"), Some("USOil"));
    assert_eq!(named("usoil.cfd"), Some("USOil"));
    assert_eq!(named("XAUUSD"), Some("XAU/USD"));
    assert_eq!(named("NVDA.EXT.CFD"), Some("NVDA.ext"));
    assert_eq!(named("COPPER.CFD"), Some("Copper"));
    assert_eq!(named("10USNOTE.CFD"), Some("10USNote"));
    assert_eq!(named("EURUSD"), Some("EUR/USD"));
    assert_eq!(named("NOTALISTING"), None);
    for old in ["USOIL", "xau/usd", "NVDA.EXT", "COPPER", "COP/PER", "EUR/USD", "USOil"] {
        assert_eq!(named(old), None, "{old} is no user name");
    }
    // a coin CFD is base + quote + `.CFD`, and the row states its own money
    for (user, listed) in
        [("DOGEUSD.CFD", "DOGE/USD"), ("AVAXUSD.CFD", "AVAX/USD"), ("LINKUSD.CFD", "LINK/USD")]
    {
        assert_eq!(named(user), Some(listed));
        let row = row_for(&table, user).unwrap().expect(listed);
        assert_eq!(quote_currency_of(row).as_deref(), Ok("USD"), "{listed}");
    }
    // two rows with one user name are never guessed between
    let both = [offer("EUR/USD", 1.0, 1.0), offer("EUR/USD", 1.0, 1.0)];
    assert!(matches!(row_for(&both, "EURUSD"), Err(RefusalFxcmSymbol::SeveralRows { .. })));
    let why = facts_from_offers(&both, "EURUSD", &venue("USD"), 1).unwrap_err();
    assert!(!why.is_rate(), "{why}");
    assert_eq!(why.refusal().id(), RefusalFxcmSymbolId::SeveralRows, "{why}");
}

/// **The facts of a metal, an index, a commodity, a treasury, a crypto and a share CFD on the EUR account**, read off
/// the measured table: the grid is `10^-digits`, the lot the base unit, the order bounds the venue's, the money the
/// row's ContractCurrency converted to euro by the table's own pairs, and the multiplier the contract value.
#[test]
fn the_facts_of_each_class_are_the_rows_own_numbers() {
    let eur = venue("EUR");
    let eur_per_usd = 1.0 / mid(&eur_demo(), "EUR/USD");
    let mut table = whole_table();
    for name in
        ["USOil", "Copper", "GasolineF", "XRP/USD", "NVDA.ext", "Bund", "BTC/JPY", "ETH/BTC"]
    {
        tradable(&mut table, name);
    }
    let facts = |symbol: &str| facts_from_offers(&table, symbol, &eur, 1_000).expect(symbol);

    // a metal (type 5): a lot of 1, no multiplier, quoted in dollars
    let gold = facts("XAUUSD");
    assert_eq!(
        (gold.properties.tick_size, gold.properties.step_size, gold.properties.min_qty),
        (0.01, 1.0, 1.0)
    );
    assert_eq!(gold.properties.max_qty, 50_000_000.0);
    assert_eq!(gold.contract_value, None, "a multiplier of 1 is the default");
    let usd = gold.quote.expect("dollars on a euro account");
    assert_eq!(usd.quote_currency.word(), "USD");
    assert!((usd.account_per_quote.get() - eur_per_usd).abs() < 1e-15, "euro per ONE dollar");
    assert_eq!(gold.account_currency, "EUR");
    assert_eq!(facts("XAGUSD").properties.tick_size, 0.001);

    // an index quoted in the ledger's own money: par, no rate; one in dollars: a rate. Both carry the multiplier.
    let dax = facts("GER30.CFD");
    assert_eq!(dax.quote, None, "EUR in a EUR ledger");
    assert_eq!(dax.contract_value, Some(ContractValue::linear(0.1)));
    assert_eq!((dax.properties.step_size, dax.properties.max_qty), (1.0, 1_000.0));
    let dow = facts("US30.CFD");
    assert_eq!(dow.quote.expect("USD").quote_currency.word(), "USD");
    assert_eq!(dow.contract_value, Some(ContractValue::linear(0.1)));
    assert_eq!(dow.properties.max_qty, 4_000.0);
    // a commodity (`Copper`), a lot of 25 and one of 1
    assert_eq!(facts("COPPER.CFD").contract_value, Some(ContractValue::linear(100.0)));
    assert_eq!(facts("COPPER.CFD").properties.tick_size, 0.0001);
    let gasoline = facts("GASOLINEF.CFD");
    assert_eq!((gasoline.properties.step_size, gasoline.properties.min_qty), (25.0, 25.0));
    assert_eq!(facts("USOIL.CFD").contract_value, Some(ContractValue::linear(10.0)));
    // a treasury, a crypto with a lot of 100, a crypto in yen (digits 0: a tick of 1), a share CFD
    assert_eq!(facts("BUND.CFD").quote, None, "EUR");
    let xrp = facts("XRPUSD.CFD");
    assert_eq!(
        (xrp.properties.step_size, xrp.properties.min_qty, xrp.properties.max_qty),
        (100.0, 100.0, 10_000.0)
    );
    let btcjpy = facts("BTCJPY.CFD");
    assert_eq!(btcjpy.properties.tick_size, 1.0);
    assert_eq!(btcjpy.quote.expect("JPY").quote_currency.word(), "JPY");
    assert_eq!(btcjpy.contract_value, Some(ContractValue::linear(0.01)));
    let nvda = facts("NVDA.EXT.CFD");
    assert_eq!(nvda.contract_value, Some(ContractValue::linear(0.1)));
    assert_eq!(nvda.quote.expect("USD").quote_currency.word(), "USD");
}

/// A quote currency FXCM lists no forex pair for (the BTC of `ETH/BTC`) has no conversion: refused by name as a verdict
/// on the symbol; and a closed market is not a refusal of the FACTS (the row keeps its terms, the order is the venue's).
#[test]
fn a_crypto_quote_has_no_conversion_and_a_closed_market_still_has_facts() {
    let mut table = whole_table();
    tradable(&mut table, "ETH/BTC");
    let why = facts_from_offers(&table, "ETHBTC.CFD", &venue("EUR"), 1_000).unwrap_err();
    assert!(!why.is_rate(), "a verdict, the node remembers it: {why}");
    assert!(
        matches!(why.refusal(), RefusalFxcmSymbol::NoForexForQuote { quote, .. } if quote == "BTC"),
        "{why}"
    );

    tradable(&mut table, "HKG33");
    let hkg = table.iter().find(|o| o.instrument == "HKG33").unwrap();
    assert_eq!(hkg.trading_status, "C", "closed at the measurement");
    let facts = facts_from_offers(&table, "HKG33.CFD", &venue("EUR"), 1_000)
        .expect("closed, still admitted");
    assert_eq!(facts.quote.as_ref().expect("HKD").quote_currency.word(), "HKD");
    assert_eq!(facts.properties.max_qty, 300.0);
}

/// A shim older than the terms sends none: a metal, an index or a CFD is not admitted without its minimum and maximum
/// (a failure of the SHIM, not a verdict on the symbol: the node forgets it), while a forex pair is as it always was.
#[test]
fn a_cfd_class_row_without_terms_is_not_admitted_and_a_forex_pair_is() {
    let mut table = whole_table();
    tradable(&mut table, "US30");
    tweak(&mut table, "US30", |o| o.terms = None);
    let why = facts_from_offers(&table, "US30.CFD", &venue("EUR"), 1_000).unwrap_err();
    assert!(why.is_rate(), "{why}");
    assert!(
        matches!(why.refusal(), RefusalFxcmSymbol::NoTerms { class: "an index CFD", .. }),
        "{why}"
    );
    let eurusd =
        facts_from_offers(&table, "EURUSD", &venue("EUR"), 1_000).expect("forex needs none");
    assert_eq!(
        (eurusd.properties.min_qty, eurusd.properties.max_qty),
        (0.0, 0.0),
        "no terms: no minimum and no maximum stated, neither made up from the lot"
    );
    assert_eq!((eurusd.contract_value, eurusd.margin_rate), (None, None));
}

/// A forex pair that carries terms takes the venue's own maximum (GBP/NZD reads 200000, not the 50 million of the majors).
#[test]
fn a_forex_pair_with_terms_takes_the_venues_maximum() {
    let mut table = eur_demo();
    tradable(&mut table, "EUR/NZD"); // the pair NZD converts through
    tweak(&mut table, "GBP/NZD", |o| {
        o.subscription = "T".to_string();
        o.terms = Some(Terms { min_qty: 1000, max_qty: 200_000, margin_per_lot: Some(5.0) });
    });
    let facts = facts_from_offers(&table, "GBPNZD", &venue("EUR"), 1_000).expect("GBPNZD");
    assert_eq!((facts.properties.min_qty, facts.properties.max_qty), (1000.0, 200_000.0));
    assert_eq!(facts.margin_rate, None, "a forex pair keeps the engine's margin rate");
}

/// **The venue's margin becomes the symbol's margin rate**, in the account's currency, over the lot's value: US30 at the
/// measured quote is worth `mid * 1 * 0.1 * (euro per dollar)` euro a lot, and a margin of a twentieth of that is 5 percent.
#[test]
fn the_margin_the_venue_states_becomes_a_rate_of_the_lots_value() {
    let mut table = whole_table();
    tradable(&mut table, "US30");
    let us30 = table.iter().find(|o| o.instrument == "US30").unwrap().clone();
    let mid_price = (us30.bid + us30.ask) / 2.0;
    let eur_per_usd = 1.0 / mid(&table, "EUR/USD");
    let lot_value = mid_price * 1.0 * 0.1 * eur_per_usd;
    let terms = |margin: Option<f64>| Terms { min_qty: 1, max_qty: 4000, margin_per_lot: margin };
    let mut rate = |margin: Option<f64>| {
        tweak(&mut table, "US30", |o| o.terms = Some(terms(margin)));
        facts_from_offers(&table, "US30.CFD", &venue("EUR"), 1_000).unwrap().margin_rate
    };
    let five = rate(Some(lot_value / 20.0)).expect("a rate");
    assert!((five - 0.05).abs() < 1e-12, "{five}");
    assert_eq!(rate(None), None, "the demo states none: the engine keeps its own");
    assert_eq!(rate(Some(lot_value * 2.0)), None, "more than the whole value is no rate");
    assert_eq!(rate(Some(0.0)), None);
}

/// The terms half of a shim row: sizes are base units, and the margin is the entry margin of a three-level account, else
/// the minimum margin requirement; a figure the SDK could not give (-1) is none; a row without sizes has no terms.
#[test]
fn the_terms_half_of_a_shim_row_parses_into_terms_or_none() {
    let row = |extra: serde_json::Value| {
        let mut r = json!({
            "instrument": "US30", "bid": 100.0, "ask": 101.0, "digits": 2, "instrument_type": 2,
            "contract_currency": "USD", "contract_multiplier": 0.1, "subscription": "T",
            "trading_status": "O", "bid_tradable": "T", "ask_tradable": "T", "base_unit": 1,
            "quote_age_ms": 120
        });
        r.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        parse_offers(&serde_json::Value::Array(vec![r]).to_string()).unwrap().remove(0)
    };
    assert_eq!(row(json!({})).terms, None, "an older shim");
    assert_eq!(row(json!({"min_qty": 0, "max_qty": 10})).terms, None, "a minimum below one unit");
    assert_eq!(row(json!({"min_qty": 5, "max_qty": 4})).terms, None, "a maximum below the minimum");
    assert_eq!(
        row(json!({"min_qty": 1, "max_qty": 4000, "mmr": -1.0})).terms,
        Some(Terms { min_qty: 1, max_qty: 4000, margin_per_lot: None })
    );
    assert_eq!(
        row(json!({"min_qty": 1, "max_qty": 4000, "mmr": 12.5, "three_level": 0})).terms,
        Some(Terms { min_qty: 1, max_qty: 4000, margin_per_lot: Some(12.5) })
    );
    assert_eq!(
        row(json!({"min_qty": 1, "max_qty": 4000, "mmr": 12.5, "three_level": 1, "emr": 30.0}))
            .terms,
        Some(Terms { min_qty: 1, max_qty: 4000, margin_per_lot: Some(30.0) }),
        "a three-level account opens on its ENTRY margin"
    );
    assert_eq!(
        row(json!({"min_qty": 1, "max_qty": 4000, "mmr": 12.5, "three_level": 1, "emr": -1.0}))
            .terms
            .unwrap()
            .margin_per_lot,
        None
    );
}
