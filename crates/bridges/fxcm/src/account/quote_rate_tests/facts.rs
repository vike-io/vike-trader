//! A symbol's facts over the Offers table: its grid, its ledger currency and the rate that converts it.

use super::*;
use crate::refusals::RefusalFxcmSymbolId;
use crate::test_support::offer;

// ---- a symbol's facts ---------------------------------------------------------------------------------

#[test]
fn a_symbol_quoted_in_the_accounts_currency_converts_nothing() {
    let facts = facts_from_offers(&usd_offers(), "EURUSD", &venue("USD"), 7).expect("facts");
    assert_eq!(facts.quote, None, "quoted in the account's own money: nothing converts");
    assert!((facts.properties.tick_size - 1e-5).abs() < 1e-15);
    assert_eq!(facts.properties.step_size, 1000.0);
    assert_eq!(
        facts.properties.min_qty, 0.0,
        "a row with no terms states no minimum: none, not the lot"
    );
}

/// The answer carries the ledger currency it is expressed in (review 2: the gatewayhub stamps it on the wire so the
/// node can refuse a rate in a currency its engine was not anchored to), converted or at par, assumed or stated.
#[test]
fn the_facts_carry_the_ledger_currency_they_are_expressed_in() {
    for (symbol, code) in [("EURUSD", "USD"), ("USDJPY", "USD"), ("EURGBP", "USD")] {
        let facts = facts_from_offers(&usd_offers(), symbol, &venue(code), 7).expect("facts");
        assert_eq!(facts.account_currency, code, "{symbol}");
    }
    let assumed = account_ccy(PropertiesRead::Unreadable("old shim".to_string())).unwrap();
    let facts = facts_from_offers(&usd_offers(), "USDJPY", &assumed, 9).expect("facts");
    assert_eq!(facts.account_currency, "USD");
}

/// The JPY pair is on its own price grid (three decimals), and is converted through ITS OWN pair.
#[test]
fn a_yen_pair_has_its_own_grid_and_a_rate() {
    let facts = facts_from_offers(&usd_offers(), "USDJPY", &venue("USD"), 7).expect("facts");
    assert!((facts.properties.tick_size - 0.001).abs() < 1e-15);
    let quote = facts.quote.expect("a rate for a yen quote");
    assert_eq!(quote.quote_currency.word(), "JPY");
    assert!((quote.account_per_quote.get() - 1.0 / 150.10).abs() < 1e-15);
    assert_eq!(quote.as_of_ms, 7);
}

/// A cross: EUR/GBP on a USD account is converted through GBP/USD, a pair the symbol itself is not.
#[test]
fn a_cross_is_converted_through_the_pair_of_its_quote_currency() {
    let facts = facts_from_offers(&usd_offers(), "EURGBP", &venue("USD"), 7).expect("facts");
    let quote = facts.quote.expect("a rate");
    assert_eq!(quote.quote_currency.word(), "GBP");
    assert!((quote.account_per_quote.get() - 1.35).abs() < 1e-12);
}

/// **An ASSUMED-USD account still converts a non-USD-quoted pair through the conversion pair**, with the
/// orientation intact: the assumption changes how the currency is KNOWN, not how a rate is derived.
#[test]
fn an_assumed_usd_account_still_converts_through_the_pair_rate() {
    let assumed = account_ccy(PropertiesRead::Unreadable("old shim".to_string())).unwrap();
    assert!(assumed.is_assumed());
    let facts = facts_from_offers(&usd_offers(), "USDJPY", &assumed, 9).expect("facts");
    let quote = facts.quote.expect("a rate");
    assert_eq!(quote.quote_currency.word(), "JPY");
    assert!((quote.account_per_quote.get() - 1.0 / 150.10).abs() < 1e-15, "never 150.10");
    let gbp = facts_from_offers(&usd_offers(), "EURGBP", &assumed, 9).unwrap().quote.unwrap();
    assert!((gbp.account_per_quote.get() - 1.35).abs() < 1e-12, "never 1/1.35");
}

#[test]
fn a_symbol_the_venue_does_not_offer_or_cannot_describe_is_refused() {
    let account = venue("USD");
    // (the words, whether the failure is the RATE's: a verdict on the symbol is remembered by the node, a
    // rate that is unavailable now must not be)
    let why = |symbol: &str, offers: &[Offer]| {
        let e = facts_from_offers(offers, symbol, &account, 7).expect_err(symbol);
        (e.refusal().clone(), e.is_rate())
    };
    let symbol_verdict = |(refusal, is_rate): (RefusalFxcmSymbol, bool),
                          id: RefusalFxcmSymbolId| {
        assert_eq!(refusal.id(), id, "{refusal}");
        assert!(!is_rate, "a verdict on the symbol, not on the rate: {refusal}");
    };
    symbol_verdict(why("EURCHF", &usd_offers()), RefusalFxcmSymbolId::NotInOffers);

    let mut unsubscribed = usd_offers();
    unsubscribed[0].subscription = "V".to_string();
    symbol_verdict(why("EURUSD", &unsubscribed), RefusalFxcmSymbolId::NotSubscribed);

    let mut unnamed = usd_offers();
    unnamed.push({
        let mut odd = offer("ZZZ/USD", 2000.0, 2000.5);
        odd.instrument_type = 42;
        odd
    });
    // A row of no class the SDK names has no user name (decision 0290), so no name finds it.
    symbol_verdict(why("ZZZUSD", &unnamed), RefusalFxcmSymbolId::NotInOffers);

    let mut no_lot = usd_offers();
    no_lot[0].base_unit = 0;
    symbol_verdict(why("EURUSD", &no_lot), RefusalFxcmSymbolId::NoBaseUnit);

    let mut bad_digits = usd_offers();
    bad_digits[0].digits = 9;
    symbol_verdict(why("EURUSD", &bad_digits), RefusalFxcmSymbolId::UnusablePrecision);

    // The instrument is fine but the conversion pair is not: no rate, no facts, and the failure is the RATE's.
    let mut closed = usd_offers();
    closed[1].trading_status = "C".to_string();
    let (refusal, is_rate) = why("USDJPY", &closed);
    assert!(matches!(refusal, RefusalFxcmSymbol::MarketNotOpen { .. }) && is_rate, "{refusal}");
    // A yen cross with no USD/JPY (or JPY/USD) in the table has nothing to convert through.
    let eurjpy_alone = [usd_offers().remove(4)];
    let (refusal, is_rate) = why("EURJPY", &eurjpy_alone);
    assert_eq!(refusal, RefusalFxcmSymbol::NoPair { from: owned("JPY"), to: owned("USD") });
    assert!(is_rate, "{refusal}");
}

/// A row whose subscription reads disabled (`D`) or a letter the bridge does not know is not admitted, and the
/// refusal carries the letter as the venue wrote it (`V` is the test above's).
#[test]
fn a_disabled_or_unknown_subscription_letter_is_refused_in_the_venues_letter() {
    for letter in ["D", "X", "", "t"] {
        let mut offers = usd_offers();
        offers[0].subscription = owned(letter);
        let why = facts_from_offers(&offers, "EURUSD", &venue("USD"), 7).expect_err(letter);
        let not_subscribed = RefusalFxcmSymbol::NotSubscribed {
            name: owned("EUR/USD"),
            subscription: owned(letter),
        };
        assert_eq!(why, FxcmPropertiesError::Symbol(not_subscribed), "{letter:?}");
    }
}
