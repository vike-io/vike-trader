//! A quote currency the ledger has no pair with: the rate composed through USD, leg by leg.

use super::*;
use crate::refusals::RefusalFxcmSymbolId;
use crate::test_support::offer;

/// The leg a rate composed through USD names, and that leg's own refusal.
fn leg_of(refusal: &RefusalFxcmSymbol) -> (&str, &str, &RefusalFxcmSymbol) {
    let RefusalFxcmSymbol::ThroughHub { from, to, why, .. } = refusal else {
        panic!("not a composed rate's refusal: {refusal}")
    };
    (from, to, why)
}

// ---- a quote currency the ledger has no pair with: composed through USD ---------------------------------------

/// **The measured defect (v0.1.93, EUR demo): USDHKD, USDZAR, USDMXN and USDCNH were refused.** The rate of one
/// unit of the quote currency in euro is made of the two legs through USD: `1 / mid(USD/Q)` (dollars per quote
/// unit) times `1 / mid(EUR/USD)` (euro per dollar).
#[test]
fn a_quote_currency_with_no_pair_of_the_ledger_is_composed_through_usd() {
    let offers = eur_demo();
    assert_eq!(offers.len(), 48);
    let eur_per_usd = 1.0 / mid(&offers, "EUR/USD");
    for (symbol, usd_pair, quote_ccy) in [
        ("USDHKD", "USD/HKD", "HKD"),
        ("USDZAR", "USD/ZAR", "ZAR"),
        ("USDMXN", "USD/MXN", "MXN"),
        ("USDCNH", "USD/CNH", "CNH"),
    ] {
        let facts = facts_from_offers(&offers, symbol, &venue("EUR"), 1_000_000)
            .unwrap_or_else(|e| panic!("{symbol}: {e}"));
        let quote = facts.quote.expect("quoted in another currency than the ledger's");
        assert_eq!(quote.quote_currency.word(), quote_ccy);
        assert_eq!(facts.account_currency, "EUR");
        let expected = (1.0 / mid(&offers, usd_pair)) * eur_per_usd;
        assert!(
            (quote.account_per_quote.get() - expected).abs() < 1e-15,
            "{symbol}: {} against {expected}",
            quote.account_per_quote.get()
        );
        assert_eq!(quote.as_of_ms, 1_000_000 - 150, "stamped at the quote, as for one pair");
        assert!((facts.properties.tick_size - 1e-5).abs() < 1e-15);
        assert_eq!(facts.properties.step_size, 1000.0);
    }
    // In numbers: USD/HKD 7.84425/7.84477 (mid 7.84451) and EUR/USD 1.11799/1.11808 (mid 1.118035) make one Hong Kong
    // dollar worth 0.114019407 euro (1 EUR = 8.7704 HKD): a gain of 10,000 HKD books 1,140.19 EUR.
    let hkd = quote_rate(&offers, "HKD", "EUR", 7).expect("a rate");
    assert!((hkd.account_per_quote.get() - 0.114_019_407_458).abs() < 1e-12);
    assert!((hkd.account_per_quote.to_account(10_000.0) - 1_140.194_074_58).abs() < 1e-7);
}

/// **The orientation, checked against the venue's own direct pair**: where FXCM lists a direct EUR cross, the same
/// rate composed through USD (that row taken out of the table) agrees with it to the spread, so neither leg is
/// inverted the wrong way (a flipped leg is off by a factor of the dollar's rate, 1.12 squared or 157).
#[test]
fn the_composed_rate_agrees_with_the_listed_direct_cross_to_the_spread() {
    let mut offers = eur_demo();
    tweak(&mut offers, "USD/HUF", |o| o.subscription = "T".to_string());
    for (quote, direct_pair) in
        [("JPY", "EUR/JPY"), ("TRY", "EUR/TRY"), ("HUF", "EUR/HUF"), ("CHF", "EUR/CHF")]
    {
        let direct =
            quote_rate(&offers, quote, "EUR", 7).expect(direct_pair).account_per_quote.get();
        let without: Vec<Offer> =
            offers.iter().filter(|o| o.instrument != direct_pair).cloned().collect();
        let composed = quote_rate(&without, quote, "EUR", 7).expect(quote).account_per_quote.get();
        assert!(
            (composed / direct - 1.0).abs() < 0.002,
            "{quote}: composed {composed} against {direct_pair} {direct}"
        );
    }
}

/// The rate is as old as its OLDEST leg (the engine judges staleness on the stamp), and each leg is held to the 120 s
/// window by itself.
#[test]
fn a_composed_rate_is_stamped_with_its_oldest_leg_and_each_leg_must_be_fresh() {
    let aged = |hkd_leg: i64, eur_leg: i64| {
        let mut offers = eur_demo();
        tweak(&mut offers, "USD/HKD", |o| o.quote_age_ms = Some(hkd_leg));
        tweak(&mut offers, "EUR/USD", |o| o.quote_age_ms = Some(eur_leg));
        quote_rate(&offers, "HKD", "EUR", 1_000_000)
    };
    assert_eq!(aged(0, 0).unwrap().as_of_ms, 1_000_000);
    assert_eq!(aged(30_000, 90_000).unwrap().as_of_ms, 910_000, "the euro leg is older");
    assert_eq!(aged(90_000, 30_000).unwrap().as_of_ms, 910_000, "the dirham leg is older");
    let ttl = vike_execution::DEFAULT_QUOTE_RATE_TTL_MS;
    assert_eq!(aged(ttl, 0).unwrap().as_of_ms, 1_000_000 - ttl);

    let stale = |instrument: &str| RefusalFxcmSymbol::QuoteStale {
        instrument: owned(instrument),
        age_s: 121,
        limit_s: 120,
    };
    let hkd_stale = aged(ttl + 1_000, 0).unwrap_err();
    assert_eq!(leg_of(&hkd_stale), ("HKD", "USD", &stale("USD/HKD")));
    let eur_stale = aged(0, ttl + 1_000).unwrap_err();
    assert_eq!(leg_of(&eur_stale), ("USD", "EUR", &stale("EUR/USD")));
    let untimed = {
        let mut offers = eur_demo();
        tweak(&mut offers, "EUR/USD", |o| o.quote_age_ms = None);
        quote_rate(&offers, "HKD", "EUR", 7).unwrap_err()
    };
    let no_time = RefusalFxcmSymbol::QuoteUntimed { instrument: owned("EUR/USD") };
    assert_eq!(leg_of(&untimed), ("USD", "EUR", &no_time));
}

/// A leg that is not subscribed, not live or not listed refuses the conversion with the LEG named, and the refusal
/// reaches the facts as the RATE's failure (the node forgets it), never as a verdict on the symbol.
#[test]
fn a_leg_that_is_not_a_live_subscribed_listed_quote_is_refused_naming_the_leg() {
    let refused = |name: &str, f: &dyn Fn(&mut Offer)| {
        let mut offers = eur_demo();
        tweak(&mut offers, name, f);
        quote_rate(&offers, "HKD", "EUR", 7).unwrap_err()
    };
    let why = refused("EUR/USD", &|o| o.subscription = "V".to_string());
    let unsubscribed = RefusalFxcmSymbol::PairNotSubscribed {
        from: owned("USD"),
        to: owned("EUR"),
        instrument: owned("EUR/USD"),
        subscription: owned("V"),
    };
    assert_eq!(leg_of(&why), ("USD", "EUR", &unsubscribed));
    let why = refused("USD/HKD", &|o| o.trading_status = "C".to_string());
    let (from, to, leg) = leg_of(&why);
    assert!((from, to) == ("HKD", "USD") && matches!(leg, RefusalFxcmSymbol::MarketNotOpen { .. }));
    let why = refused("USD/HKD", &|o| o.ask_tradable = "I".to_string());
    let (from, to, leg) = leg_of(&why);
    assert!((from, to) == ("HKD", "USD") && leg.id() == RefusalFxcmSymbolId::SideNotTradable);
    let why = refused("EUR/USD", &|o| o.bid = 0.0);
    let (from, to, leg) = leg_of(&why);
    assert!((from, to) == ("USD", "EUR") && leg.id() == RefusalFxcmSymbolId::NotTwoSided);

    let unlisted =
        |from: &str, to: &str| RefusalFxcmSymbol::NoPair { from: owned(from), to: owned(to) };
    let mut no_eurusd = eur_demo();
    no_eurusd.retain(|o| o.instrument != "EUR/USD");
    let why = quote_rate(&no_eurusd, "HKD", "EUR", 7).unwrap_err();
    assert_eq!(leg_of(&why), ("USD", "EUR", &unlisted("USD", "EUR")));
    let why = facts_from_offers(&no_eurusd, "USDZAR", &venue("EUR"), 7).unwrap_err();
    assert!(why.is_rate(), "{why}");
    assert_eq!(leg_of(why.refusal()), ("USD", "EUR", &unlisted("USD", "EUR")));

    let mut no_hkd = eur_demo();
    no_hkd.retain(|o| o.instrument != "USD/HKD");
    let why = quote_rate(&no_hkd, "HKD", "EUR", 7).unwrap_err();
    assert_eq!(leg_of(&why), ("HKD", "USD", &unlisted("HKD", "USD")));

    // A ledger FXCM lists no USD pair for cannot be reached at all, and the refusal names the leg.
    let why = quote_rate(&eur_demo(), "JPY", "XTS", 7).unwrap_err();
    assert_eq!(leg_of(&why), ("USD", "XTS", &unlisted("USD", "XTS")));
}

/// **Where a direct pair is listed nothing changes**: the same rate to the last bit and the same stamp, a listed
/// but unsubscribed direct pair stays a refusal (the bridge subscribes it; it is never bypassed through USD), and a
/// USD ledger is never composed.
#[test]
fn a_listed_direct_pair_is_used_as_before_and_never_bypassed_through_usd() {
    let offers = eur_demo();
    for (quote, pair) in [
        ("USD", "EUR/USD"),
        ("JPY", "EUR/JPY"),
        ("GBP", "EUR/GBP"),
        ("CHF", "EUR/CHF"),
        ("AUD", "EUR/AUD"),
        ("CAD", "EUR/CAD"),
        ("TRY", "EUR/TRY"),
        ("HUF", "EUR/HUF"),
    ] {
        let got = quote_rate(&offers, quote, "EUR", 1_000_000).expect(quote);
        assert_eq!(
            got.account_per_quote.get(),
            1.0 / mid(&offers, pair),
            "{quote}: one pair, as before"
        );
        assert_eq!(got.as_of_ms, 1_000_000 - 150, "{quote}");
    }
    // EUR/NZD is listed and disabled: that is a subscription's to fix, not a reason to compose.
    let why = quote_rate(&offers, "NZD", "EUR", 7).unwrap_err();
    assert_eq!(
        why,
        RefusalFxcmSymbol::PairNotSubscribed {
            from: owned("NZD"),
            to: owned("EUR"),
            instrument: owned("EUR/NZD"),
            subscription: owned("D"),
        },
        "the direct pair's own refusal, never a route through USD"
    );
    // Both orientations listed and subscribed stays ambiguous.
    let mut both = eur_demo();
    both.push(offer("GBP/EUR", 1.19, 1.1902));
    assert!(matches!(
        quote_rate(&both, "GBP", "EUR", 7),
        Err(RefusalFxcmSymbol::BothListed { .. })
    ));
    // A USD ledger: the one pair of the quote currency and USD, or the old refusal, never a composition.
    assert_eq!(rate(&offers, "JPY", "USD"), 1.0 / mid(&offers, "USD/JPY"));
    assert_eq!(rate(&offers, "GBP", "USD"), mid(&offers, "GBP/USD"));
    let mut no_hkd = eur_demo();
    no_hkd.retain(|o| o.instrument != "USD/HKD");
    let why = quote_rate(&no_hkd, "HKD", "USD", 7).unwrap_err();
    assert_eq!(
        why,
        RefusalFxcmSymbol::NoPair { from: owned("HKD"), to: owned("USD") },
        "the old refusal, never a route through USD"
    );
}

/// Any ledger, not only the euro: a pound ledger reaches SEK (no GBP/SEK) through USD and JPY directly; a yen ledger
/// reaches HUF (no JPY/HUF) through USD and EUR directly.
#[test]
fn a_ledger_that_is_not_the_euro_composes_the_same_way() {
    let mut offers = eur_demo();
    tweak(&mut offers, "USD/HUF", |o| o.subscription = "T".to_string());
    // GBP: SEK -> USD (1 / mid USD/SEK), USD -> GBP (1 / mid GBP/USD)
    let sek = rate(&offers, "SEK", "GBP");
    assert!(
        (sek - (1.0 / mid(&offers, "USD/SEK")) * (1.0 / mid(&offers, "GBP/USD"))).abs() < 1e-15
    );
    assert_eq!(
        rate(&offers, "JPY", "GBP"),
        1.0 / mid(&offers, "GBP/JPY"),
        "GBP/JPY is listed: direct"
    );
    // JPY: HUF -> USD (1 / mid USD/HUF), USD -> JPY (mid USD/JPY: the ledger is the pair's QUOTE side)
    let huf = rate(&offers, "HUF", "JPY");
    assert!((huf - (1.0 / mid(&offers, "USD/HUF")) * mid(&offers, "USD/JPY")).abs() < 1e-12);
    assert_eq!(rate(&offers, "EUR", "JPY"), mid(&offers, "EUR/JPY"), "EUR/JPY is listed: direct");
    // and the whole facts path, on a pound ledger
    let facts = facts_from_offers(&offers, "USDSEK", &venue("GBP"), 1_000).expect("USDSEK on GBP");
    assert_eq!(facts.quote.expect("SEK").quote_currency.word(), "SEK");
    assert_eq!(facts.account_currency, "GBP");
}
