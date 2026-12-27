//! The rate and its orientation, a quote that gives no usable rate, and the quote's own time.

use super::*;
use crate::refusals::RefusalFxcmSymbolId;
use crate::test_support::offer;

// ---- the rate and its orientation ----------------------------------------------------------------------

/// **The 22,500x bug.** USD account, a USD/JPY pair at 150.10: one yen is worth 1/150.10 of a dollar, and
/// 10,000 yen of gain on a closed 100,000-unit position (a 0.10 move) is 66.62 USD, never 10,000 and never
/// 1,501,000.
#[test]
fn a_yen_quoted_close_books_66_dollars_not_ten_thousand() {
    let offers = [offer("USD/JPY", 150.08, 150.12)];
    let r = quote_rate(&offers, "JPY", "USD", 7).expect("a rate");
    assert_eq!(r.quote_currency.word(), "JPY");
    assert_eq!(r.as_of_ms, 7);
    let per_yen = r.account_per_quote.get();
    assert!((per_yen - 1.0 / 150.10).abs() < 1e-15, "{per_yen}");
    assert!(
        per_yen < 0.01,
        "an account-per-quote-unit of a yen is a fraction of a dollar: {per_yen}"
    );

    let gain_usd = r.account_per_quote.to_account(10_000.0);
    assert!((gain_usd - 66.622_251_832_111_9).abs() < 1e-9, "{gain_usd}");
    assert!(gain_usd > 66.0 && gain_usd < 67.0);
    // …and the two ways it goes wrong.
    assert!((10_000.0_f64 - gain_usd).abs() > 9_000.0, "par would book 10,000");
    assert!((10_000.0 * 150.10 - gain_usd).abs() > 1_000_000.0, "the flipped rate would book 1.5M");
}

/// A quote currency that IS the pair's base (GBP in GBP/USD on a USD account) takes the mid as it stands.
#[test]
fn a_pair_whose_base_is_the_quote_currency_is_taken_as_it_stands() {
    let offers = [offer("GBP/USD", 1.3498, 1.3502)];
    let r = quote_rate(&offers, "GBP", "USD", 7).expect("a rate");
    assert!((r.account_per_quote.get() - 1.35).abs() < 1e-12);
    // EUR/GBP: 85,000 GBP at 1.35 is 114,750 USD (the engine design's EURGBP golden).
    assert!((r.account_per_quote.to_account(85_000.0) - 114_750.0).abs() < 1e-6);
}

/// A non-USD account: the same rule, with the account currency on either side of the pair.
#[test]
fn a_non_usd_account_is_converted_in_both_orientations() {
    // EUR account, USD-quoted (EUR/USD): the account currency is the pair's base, so EUR per USD = 1 / mid.
    let eurusd = [offer("EUR/USD", 1.0998, 1.1002)];
    assert!((rate(&eurusd, "USD", "EUR") - 1.0 / 1.10).abs() < 1e-12);
    // EUR account, yen-quoted: EUR/JPY, base = account.
    let eurjpy = [offer("EUR/JPY", 164.98, 165.02)];
    assert!((rate(&eurjpy, "JPY", "EUR") - 1.0 / 165.0).abs() < 1e-12);
    // GBP account, EUR-quoted: EUR/GBP, base = QUOTE currency, taken as it stands.
    let eurgbp = [offer("EUR/GBP", 0.8498, 0.8502)];
    assert!((rate(&eurgbp, "EUR", "GBP") - 0.85).abs() < 1e-12);
}

/// **Both directions of one pair multiply to one**, so neither orientation can drift from the other.
#[test]
fn the_two_directions_of_a_pair_are_reciprocal() {
    let offers = [offer("EUR/GBP", 0.8498, 0.8502)];
    let eur_in_gbp = rate(&offers, "EUR", "GBP");
    let gbp_in_eur = rate(&offers, "GBP", "EUR");
    assert!((eur_in_gbp * gbp_in_eur - 1.0).abs() < 1e-15);
    assert!(eur_in_gbp < 1.0 && gbp_in_eur > 1.0, "{eur_in_gbp} {gbp_in_eur}");
}

/// The rate is a MID (never the ask or bid alone), so a wide spread moves it by half the spread.
#[test]
fn the_rate_is_the_mid_of_a_two_sided_quote() {
    let wide = [offer("GBP/USD", 1.30, 1.40)];
    assert!((rate(&wide, "GBP", "USD") - 1.35).abs() < 1e-12);
    // A locked quote (bid == ask) is a quote.
    let locked = [offer("GBP/USD", 1.35, 1.35)];
    assert!((rate(&locked, "GBP", "USD") - 1.35).abs() < 1e-12);
}

// ---- no usable rate is no rate --------------------------------------------------------------------------

#[test]
fn a_missing_pair_is_refused_in_words() {
    let no_pair = RefusalFxcmSymbol::NoPair { from: owned("JPY"), to: owned("USD") };
    assert_eq!(quote_rate(&[offer("EUR/USD", 1.1, 1.1)], "JPY", "USD", 7), Err(no_pair.clone()));
    assert_eq!(quote_rate(&[], "JPY", "USD", 7), Err(no_pair));
}

#[test]
fn a_pair_that_is_not_subscribed_is_refused_not_priced() {
    for status in ["V", "D", ""] {
        let mut o = offer("USD/JPY", 150.0, 150.1);
        o.subscription = status.to_string();
        let why = quote_rate(&[o], "JPY", "USD", 7).unwrap_err();
        assert!(matches!(why, RefusalFxcmSymbol::PairNotSubscribed { .. }), "{status:?}: {why}");
    }
}

/// Two candidate pairs (`Q/A` and `A/Q`) are ambiguous and NEITHER is chosen, subscribed or not: a pair listed both
/// ways round is refused (the owner's ruling of 2026-11-22, `vike_model::ConversionRoute::pick`).
#[test]
fn two_candidate_pairs_are_ambiguous() {
    let both = [offer("USD/JPY", 150.0, 150.1), offer("JPY/USD", 0.00666, 0.00667)];
    let why = quote_rate(&both, "JPY", "USD", 7).unwrap_err();
    assert_eq!(why, RefusalFxcmSymbol::BothListed { from: owned("JPY"), to: owned("USD") });
    // An UNSUBSCRIBED twin is listed all the same: still no guess.
    let mut twin = offer("JPY/USD", 0.00666, 0.00667);
    twin.subscription = "V".to_string();
    let one = [offer("USD/JPY", 150.0, 150.1), twin];
    assert!(matches!(quote_rate(&one, "JPY", "USD", 7), Err(RefusalFxcmSymbol::BothListed { .. })));
}

/// A pair whose class is not forex is never a conversion pair, whatever its name.
#[test]
fn only_a_forex_instrument_can_be_a_conversion_pair() {
    let mut index = offer("USD/JPY", 150.0, 150.1);
    index.instrument_type = 2;
    let why = quote_rate(&[index], "JPY", "USD", 7).unwrap_err();
    assert!(matches!(why, RefusalFxcmSymbol::NoPair { .. }), "{why}");
}

#[test]
fn a_quote_that_is_not_live_two_sided_and_uncrossed_is_refused() {
    let case = |tweak: &dyn Fn(&mut Offer)| {
        let mut o = offer("USD/JPY", 150.0, 150.1);
        tweak(&mut o);
        quote_rate(&[o], "JPY", "USD", 7).unwrap_err()
    };
    let id = |tweak: &dyn Fn(&mut Offer)| case(tweak).id();
    assert_eq!(id(&|o| o.trading_status = "C".to_string()), RefusalFxcmSymbolId::MarketNotOpen);
    assert_eq!(id(&|o| o.bid_tradable = "N".to_string()), RefusalFxcmSymbolId::SideNotTradable);
    assert_eq!(id(&|o| o.ask_tradable = "N".to_string()), RefusalFxcmSymbolId::SideNotTradable);
    // an INDICATIVE side is not tradable either, and neither is a flag nobody set or nobody knows
    for flag in ["I", "", "X", "t"] {
        assert_eq!(
            id(&|o| o.bid_tradable = flag.to_string()),
            RefusalFxcmSymbolId::SideNotTradable,
            "bid flag {flag:?}"
        );
        assert_eq!(
            id(&|o| o.ask_tradable = flag.to_string()),
            RefusalFxcmSymbolId::SideNotTradable,
            "ask flag {flag:?}"
        );
    }
    assert_eq!(id(&|o| o.bid = 0.0), RefusalFxcmSymbolId::NotTwoSided);
    assert_eq!(id(&|o| o.ask = 0.0), RefusalFxcmSymbolId::NotTwoSided);
    assert_eq!(id(&|o| o.bid = -150.0), RefusalFxcmSymbolId::NotTwoSided);
    assert_eq!(id(&|o| o.ask = f64::NAN), RefusalFxcmSymbolId::NotTwoSided);
    assert_eq!(id(&|o| o.bid = f64::INFINITY), RefusalFxcmSymbolId::NotTwoSided);
    let crossed = id(&|o| {
        o.bid = 150.2;
        o.ask = 150.1;
    });
    assert_eq!(crossed, RefusalFxcmSymbolId::Crossed);
}

/// The `trading_status` letters as the venue writes them: an exact match, so nothing is trimmed or case-folded into
/// an open or a closed market.
#[test]
fn a_trading_status_letter_reads_as_its_market_state() {
    assert_eq!(market_state("O"), MarketState::Open);
    assert_eq!(market_state("C"), MarketState::Closed);
    for odd in ["X", "", "o", "OPEN"] {
        assert_eq!(market_state(odd), MarketState::Unknown, "{odd:?}");
    }
}

/// A `trading_status` the bridge does not know is not an open market, and the refusal prints it as the venue wrote
/// it (`C` is `a_quote_that_is_not_live_two_sided_and_uncrossed_is_refused`'s).
#[test]
fn an_unknown_trading_status_letter_is_refused_as_not_open_in_the_venues_letter() {
    for letter in ["X", "", "o", "OPEN"] {
        let mut o = offer("USD/JPY", 150.0, 150.1);
        o.trading_status = owned(letter);
        let why = live_sides(&o).unwrap_err();
        let not_open = RefusalFxcmSymbol::MarketNotOpen {
            instrument: owned("USD/JPY"),
            status: owned(letter),
        };
        assert_eq!(why, not_open);
        assert!(why.to_string().contains(&format!("(trading status `{letter}`)")), "{why}");
    }
}

/// A side that is indicative (`I`), unavailable (`N`) or flagged with a letter nobody knows is no quote, and the
/// refusal prints BOTH sides' letters as the venue wrote them.
#[test]
fn a_side_that_is_not_tradable_is_refused_with_both_letters_as_the_venue_wrote_them() {
    for (bid, ask) in [("I", "T"), ("T", "N"), ("N", "I"), ("X", "")] {
        let mut o = offer("USD/JPY", 150.0, 150.1);
        (o.bid_tradable, o.ask_tradable) = (owned(bid), owned(ask));
        let why = live_sides(&o).unwrap_err();
        let not_tradable = RefusalFxcmSymbol::SideNotTradable {
            instrument: owned("USD/JPY"),
            bid: owned(bid),
            ask: owned(ask),
        };
        assert_eq!(why, not_tradable);
        assert!(why.to_string().contains(&format!("(bid `{bid}`, ask `{ask}`;")), "{why}");
    }
}

// ---- the quote's own time ------------------------------------------------------------------------------

/// **The stamp is the QUOTE's moment, not the ask's** (finding 4 of the second review). A quote 30 s old at the
/// read is stamped 30 s before the ask, so the node's 120 s staleness check measures the real age; one that is
/// frozen past the limit while the status still says `O` is refused, as is one with no time or one that reads
/// hours ahead of the server (the two times are then not in one frame, and no age is trusted).
#[test]
fn a_rate_is_stamped_with_its_quotes_own_time_and_a_stale_or_untimed_quote_is_refused() {
    let aged = |age: Option<i64>| {
        let mut o = offer("USD/JPY", 150.0, 150.1);
        o.quote_age_ms = age;
        quote_rate(&[o], "JPY", "USD", 1_000_000)
    };
    assert_eq!(aged(Some(0)).unwrap().as_of_ms, 1_000_000);
    assert_eq!(aged(Some(30_000)).unwrap().as_of_ms, 970_000, "stamped at the quote, not the ask");
    let ttl = vike_execution::DEFAULT_QUOTE_RATE_TTL_MS;
    assert_eq!(aged(Some(ttl)).unwrap().as_of_ms, 1_000_000 - ttl);
    assert_eq!(
        aged(Some(-3_000)).unwrap().as_of_ms,
        1_000_000,
        "jitter ahead is no older than now"
    );

    let stale =
        |age_s| RefusalFxcmSymbol::QuoteStale { instrument: owned("USD/JPY"), age_s, limit_s: 120 };
    assert_eq!(aged(Some(ttl + 1_000)), Err(stale(121)));
    assert_eq!(aged(Some(2 * 24 * 3_600_000)), Err(stale(172_800)), "the weekend gap is refused");
    assert_eq!(aged(None), Err(RefusalFxcmSymbol::QuoteUntimed { instrument: owned("USD/JPY") }));
    assert_eq!(
        aged(Some(-5 * 3_600_000)),
        Err(RefusalFxcmSymbol::QuoteAhead { instrument: owned("USD/JPY"), ahead_s: 18_000 })
    );
}

/// The refusal reaches the facts as the RATE's failure (the node forgets it and asks again), while the symbol's
/// own grid needs no time at all: a quote with no time costs the conversion, never the instrument.
#[test]
fn a_stale_conversion_quote_is_a_rate_failure_and_an_untimed_symbol_still_has_its_grid() {
    let mut offers = usd_offers();
    for o in &mut offers {
        o.quote_age_ms = Some(vike_execution::DEFAULT_QUOTE_RATE_TTL_MS + 1);
    }
    let err = facts_from_offers(&offers, "EURGBP", &venue("USD"), 1).unwrap_err();
    assert!(err.is_rate(), "{err}");

    for o in &mut offers {
        o.quote_age_ms = None;
    }
    let at_par = facts_from_offers(&offers, "EURUSD", &venue("USD"), 1).expect("quoted in USD");
    assert!(at_par.quote.is_none() && at_par.properties.step_size > 0.0);
}
