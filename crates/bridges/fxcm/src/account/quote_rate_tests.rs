//! Tests of `crate::account::quote_rate`: the account's currency, an instrument's quote currency, the rate and
//! the facts. DOCS-SHAPED, NOT MEASURED: every row below is what the ForexConnect documentation says an Offers
//! row or the system properties hold (`IO2GSystemPropertiesReader`'s `BASE_CRNCY`, the Offers table page:
//! `ContractCurrency` is the BASE currency, a forex price is "the counter currency per one unit of base
//! currency", `InstrumentType` 1 is forex) and nothing here has been read off a live FXCM session. The
//! numbers are goldens in the sense of decision 0021: never widen a tolerance to make one pass.

use super::*;
use crate::test_support::offer;

fn owned(word: &str) -> String {
    word.to_string()
}

fn venue(code: &str) -> AccountCurrency {
    AccountCurrency::Stated(vike_model::Asset::from_word(code).expect("a currency"))
}

fn rate(offers: &[Offer], quote: &str, account: &str) -> f64 {
    quote_rate(offers, quote, account, 7).expect("a rate").account_per_quote.get()
}

fn usd_offers() -> Vec<Offer> {
    let mut usdjpy = offer("USD/JPY", 150.08, 150.12);
    usdjpy.digits = 3;
    vec![
        offer("EUR/USD", 1.0998, 1.1002),
        usdjpy,
        offer("GBP/USD", 1.3498, 1.3502),
        offer("EUR/GBP", 0.8148, 0.8152),
        offer("EUR/JPY", 165.0, 165.1),
    ]
}

/// The 48 regular forex rows of the EUR demo login's Offers table as read on 2026-10-26 (measured, not docs-shaped):
/// FXCM lists no pair of EUR with HKD, ZAR, MXN or CNH, which was the door's "lists no HKD/EUR or EUR/HKD pair".
const EUR_DEMO: &str = include_str!("../../tests/fixtures/eur_demo_offers.json");

fn eur_demo() -> Vec<Offer> {
    let fixture: serde_json::Value = serde_json::from_str(EUR_DEMO).expect("the fixture is JSON");
    parse_offers(&fixture["offers"].to_string()).expect("the fixture's rows are the shim's shape")
}

fn mid(offers: &[Offer], name: &str) -> f64 {
    let o = offers.iter().find(|o| o.instrument == name).expect(name);
    (o.bid + o.ask) / 2.0
}

fn tweak(offers: &mut [Offer], name: &str, f: impl FnOnce(&mut Offer)) {
    f(offers.iter_mut().find(|o| o.instrument == name).expect(name));
}

/// **EVERY non-forex row** of the EUR demo's Offers table (449 of 497), MEASURED 2026-10-30 19:56 UTC through the live
/// smoke `tests/fxcm_smokes/fxcm_classes_smoke.rs`: the fixture is the shim's `forex_connect_offers` rows with the terms keys.
const CLASSES: &str = include_str!("../../tests/fixtures/offers_classes.json");

fn classes() -> Vec<Offer> {
    let fixture: serde_json::Value = serde_json::from_str(CLASSES).expect("the fixture is JSON");
    let rows = fixture["offers"].as_array().expect("an array").len();
    let parsed = parse_offers(&fixture["offers"].to_string()).expect("the shim's shape");
    assert_eq!(parsed.len(), rows, "a captured row was skipped by the parser");
    parsed
}

/// The 48 forex rows (the conversion pairs) beside the 449 class rows: the table a EUR account's facts are judged on.
fn whole_table() -> Vec<Offer> {
    let mut table = eur_demo();
    table.extend(classes());
    table
}

#[path = "quote_rate_tests/class_rows.rs"]
#[cfg(test)]
mod class_rows;
#[path = "quote_rate_tests/currency.rs"]
#[cfg(test)]
mod currency;
#[path = "quote_rate_tests/facts.rs"]
#[cfg(test)]
mod facts;
#[path = "quote_rate_tests/rates.rs"]
#[cfg(test)]
mod rates;
#[path = "quote_rate_tests/through_usd.rs"]
#[cfg(test)]
mod through_usd;
