//! oanda: the account's own list, fenced to the account's currency, and the quoted answer to a node that converts.

use super::*;

// --- oanda: the account's own list, fenced to the account's currency -----------------------------

/// A pair quoted in the account's currency is answered from the account's own rows, linear
/// (`contract_value` None), on its own grid, by its USER name in any case (decision 0290), and one listing
/// (the instruments and the currency) serves every symbol asked meanwhile. A name the kept list carries but this
/// account's list does not is the not-found sentence; the venue's own spelling and a name no kept row carries are
/// refused in the kept list's words before anything is read.
#[test]
fn oanda_answers_a_pair_quoted_in_the_accounts_currency_from_one_listing() {
    let (lister, calls) = oanda_lister("USD", oanda_rows());
    let facts = oanda_facts();
    for typed in ["GBPUSD", "gbpusd", "EURUSD"] {
        let got =
            facts.facts(typed, Arc::clone(&lister)).unwrap_or_else(|e| panic!("{typed}: {e}"));
        assert_eq!((got.properties.tick_size, got.properties.step_size), (0.00001, 1.0), "{typed}");
        assert_eq!(got.contract_value, None, "{typed}: units x price in the quote IS the exposure");
    }
    let unlisted = facts.facts("XAGUSD", Arc::clone(&lister)).expect_err("unlisted");
    assert_eq!(unlisted.code, SymbolPropertiesRefusalCode::NoInstrument, "{unlisted}");
    assert_eq!(
        unlisted.reason,
        "oanda: no instrument XAGUSD in the venue's instrument list (the instruments this \
         account's own OANDA list carries; a CFD, metal or index is listed only if OANDA offers it \
         to the account)",
        "named as the engine spelled it"
    );
    for unkept in ["GBP_USD", "NOPEUSD"] {
        let why = facts.facts(unkept, Arc::clone(&lister)).expect_err(unkept).reason;
        assert!(why.contains(unkept) && why.contains("kept list"), "{unkept}: {why}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1, "one listing for six asks");
}

/// **The currency fence**: USDJPY on a USD account is refused BY NAME (nothing converts a quote currency;
/// overstated PnL is the dangerous direction), a cross like EURGBP too, and the same cross is admitted on
/// a GBP account: the fence is the ACCOUNT's, one set of oanda facts per account.
#[test]
fn oanda_refuses_an_instrument_not_quoted_in_the_accounts_currency() {
    let (usd, _) = oanda_lister("USD", oanda_rows());
    let usd_facts = oanda_facts();
    let jpy = usd_facts.facts("USDJPY", Arc::clone(&usd)).expect_err("quoted in JPY").reason;
    assert!(
        jpy.contains("USD_JPY is quoted in JPY") && jpy.contains("account's currency is USD"),
        "{jpy}"
    );
    let cross = usd_facts.facts("EURGBP", Arc::clone(&usd)).expect_err("quoted in GBP");
    assert!(cross.reason.contains("EUR_GBP is quoted in GBP"), "{cross}");
    assert_eq!(cross.code, SymbolPropertiesRefusalCode::Verdict, "a verdict, not a retry: {cross}");

    let (gbp, _) = oanda_lister("GBP", oanda_rows());
    let gbp_facts = oanda_facts();
    gbp_facts.facts("EURGBP", Arc::clone(&gbp)).expect("quoted in the account's own currency");
    let usd_pair = gbp_facts.facts("GBPUSD", gbp).expect_err("a USD quote on a GBP account").reason;
    assert!(
        usd_pair.contains("quoted in USD") && usd_pair.contains("currency is GBP"),
        "{usd_pair}"
    );
}

/// **The quoted answer** (decision 0183, phase 1): a node that converts is answered a cross with its quote
/// currency and the rate, in the orientation the engine takes (account units per ONE quote unit: a pound is
/// MORE than a dollar), the rate asked NOW for each ask (the listing is kept, the rate is not), and a pair
/// quoted in the account's own currency is answered as before, with no rate and no question asked of the
/// rate source.
#[test]
fn oanda_answers_a_cross_with_its_quote_currency_and_rate_to_a_node_that_converts() {
    let (lister, calls) = oanda_lister("USD", oanda_rows());
    let (rate, asked) = rates(&[("GBP", 1.35), ("JPY", 1.0 / 150.0)], 1_700_000_000_000);
    let facts = oanda_facts();

    let cross = facts.facts_quoted("EURGBP", Arc::clone(&lister), &rate).expect("a priced cross");
    assert_eq!(cross.quote_currency.as_ref().map(vike_model::Asset::word), Some("GBP"));
    assert_eq!(cross.quote_rate, Some(1.35), "account units per ONE pound, never the inverse");
    assert_eq!(cross.rate_as_of_ms, Some(1_700_000_000_000));
    assert_eq!(cross.properties.tick_size, 0.00001, "the pair's own grid");
    assert_eq!(cross.contract_value, None, "the unit is 1: the engine multiplies the rate in");

    let own = facts.facts_quoted("GBPUSD", Arc::clone(&lister), &rate).expect("quoted in USD");
    assert_eq!((&own.quote_currency, own.quote_rate, own.rate_as_of_ms), (&None, None, None));
    assert_eq!(
        asked.load(Ordering::SeqCst),
        2,
        "the rate is asked for every ask, even a pair that needs none"
    );

    facts.facts_quoted("EURGBP", Arc::clone(&lister), &rate).expect("again");
    assert_eq!(
        asked.load(Ordering::SeqCst),
        3,
        "a rate is never served from the listing's keep time"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "one listing for all three asks");

    // The plain ask of the same account still refuses the cross: a node that does not convert is not handed it.
    let plain = facts.facts("EURGBP", lister).expect_err("the interim fence stands");
    assert!(plain.reason.contains("EUR_GBP is quoted in GBP"), "{plain}");
}

/// **No rate, no admission**: a currency the source holds no rate for, a pair that names no quote currency
/// and a source that fails each refuse the symbol, and the adapter's own fence still runs: USDJPY has a
/// three-decimal price grid the adapter cannot write, so it stays refused even WITH a rate.
#[test]
fn oanda_refuses_a_cross_it_cannot_price_and_keeps_the_adapters_own_fence() {
    let (lister, _) = oanda_lister("USD", oanda_rows());
    let facts = oanda_facts();

    let (no_gbp, _) = rates(&[("JPY", 1.0 / 150.0)], 1);
    let why = facts.facts_quoted("EURGBP", Arc::clone(&lister), &no_gbp).expect_err("no GBP rate");
    assert!(why.reason.contains("no rate for GBP in USD"), "{why}");

    // The rate source's refusal is answered as it came, its code included.
    let failing: RateSource = Arc::new(|_: &str, _: &str| {
        Err(super::coded(SymbolPropertiesRefusalCode::RateUnavailable, "oanda: the venue is down"))
    });
    let down = facts.facts_quoted("EURGBP", Arc::clone(&lister), &failing).expect_err("down");
    assert_eq!(
        down,
        super::coded(SymbolPropertiesRefusalCode::RateUnavailable, "oanda: the venue is down")
    );

    let (with_jpy, _) = rates(&[("JPY", 1.0 / 150.0)], 1);
    let jpy = facts.facts_quoted("USDJPY", Arc::clone(&lister), &with_jpy).expect_err("grid");
    assert!(
        jpy.reason.contains("price grid of 0.001") && jpy.reason.contains("five decimals"),
        "{jpy}"
    );

    let unlisted = facts.facts_quoted("EURCHF", lister, &no_gbp).expect_err("unlisted");
    assert!(unlisted.reason.contains("no instrument EURCHF"), "{unlisted}");
}

/// The adapter writes five decimals and whole units, so an instrument with another price precision or a
/// fractional unit step is refused by name (the mounted symbol is not touched: this is the foreign path).
#[test]
fn oanda_refuses_what_the_adapter_cannot_write_on_the_wire() {
    let (lister, _) = oanda_lister("USD", oanda_rows());
    let facts = oanda_facts();
    for (symbol, word) in
        [("XAUUSD", "five decimals"), ("SPX500.CFD", "five decimals"), ("FRACTUSD", "WHOLE units")]
    {
        let why = facts.facts(symbol, Arc::clone(&lister)).expect_err(symbol);
        assert!(
            why.reason.contains(word) && why.reason.contains("not admitted"),
            "{symbol}: {why}"
        );
        assert_eq!(
            why.code,
            SymbolPropertiesRefusalCode::Verdict,
            "{symbol}: a verdict, not a retry: {why}"
        );
    }
    // A row with no tick at all is the generic refusal, before either fence.
    let none = facts.facts("NOTICKUSD", lister).expect_err("no tick");
    assert!(none.reason.contains("no tick size"), "{none}");
}

/// A listing that fails (the summary or the instruments) is a transient refusal in the venue's own words,
/// and it is remembered: a flood of asks against a failing account costs ONE request pair.
#[test]
fn oanda_failed_listing_is_transient_and_remembered() {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&calls);
    let failing: CurrencyLister = Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        Err("oanda /v3/summary: OANDA error 401: Insufficient authorization".to_string())
    });
    let facts = oanda_facts();
    for _ in 0..3 {
        let err = facts.facts("GBPUSD", Arc::clone(&failing)).expect_err("listing failed");
        assert!(err.reason.starts_with("oanda: ") && err.reason.contains("401"), "{err}");
        assert_eq!(err.code, SymbolPropertiesRefusalCode::ListUnavailable, "{err}");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1, "the failure is remembered, not retried per ask");
}

/// **A credential swap under one label is a different account** (an operator pastes another OANDA account's
/// id and key under the same label): the kept listing and currency are the OLD account's, and answering from
/// them for up to ten minutes would judge a pair against a currency the account no longer holds. The cache is
/// keyed by the account-id fingerprint, so the swap gets fresh oanda facts that list again, while the same
/// account (a rotated token, the same fingerprint) keeps its kept listing, and another label is its own entry.
#[test]
fn a_credential_swap_under_one_label_never_answers_from_the_old_accounts_listing() {
    vike_oanda::test_support::kept_list_for_tests();
    let by_account = PerAccount::<
        SymbolPropertiesCacheAccountListed<vike_oanda::SymbolPropertiesAccountSpecOanda>,
    >::default();
    let (usd, usd_calls) = oanda_lister("USD", oanda_rows());
    let (gbp, gbp_calls) = oanda_lister("GBP", oanda_rows());
    let (old_account, new_account) = (Some(1_u64), Some(2_u64));

    let facts = by_account.of("ALT", old_account);
    facts.facts("GBPUSD", Arc::clone(&usd)).expect("quoted in the USD account's currency");
    assert!(
        Arc::ptr_eq(&facts, &by_account.of("ALT", old_account)),
        "the same account keeps its facts"
    );
    by_account.of("ALT", old_account).facts("EURUSD", Arc::clone(&usd)).expect("kept listing");
    assert_eq!(usd_calls.load(Ordering::SeqCst), 1, "one listing for the account");

    // The swap: same label, another account (a GBP one). Fresh facts, and the fence is the NEW currency.
    let swapped = by_account.of("ALT", new_account);
    assert!(!Arc::ptr_eq(&facts, &swapped), "a changed fingerprint is a new account");
    let refused =
        swapped.facts("GBPUSD", Arc::clone(&gbp)).expect_err("USD-quoted on a GBP account").reason;
    assert!(
        refused.contains("GBP_USD is quoted in USD") && refused.contains("currency is GBP"),
        "{refused}"
    );
    swapped.facts("EURGBP", gbp).expect("quoted in the new account's currency");
    assert_eq!(gbp_calls.load(Ordering::SeqCst), 1, "the new account listed once");
    assert_eq!(usd_calls.load(Ordering::SeqCst), 1, "the old lister was not asked again");

    // The swap back is no cache hit either: one entry per label, never a growing history.
    assert!(!Arc::ptr_eq(&swapped, &by_account.of("ALT", old_account)));
    // Another label, and an account with no credentials, are their own entries.
    assert!(!Arc::ptr_eq(&by_account.of("OTHER", old_account), &by_account.of("ALT", old_account)));
    assert!(Arc::ptr_eq(&by_account.of("", None), &by_account.of("", None)));
}

/// **Every account keeps its OWN slot and lister.** An account with no credentials reads nothing and that
/// refusal is remembered for `FAILED_TTL` against ITS key only: a different account asking inside the window
/// is read with its own lister and answered, and the first account is not read again inside the window.
#[test]
fn one_accounts_failed_listing_is_not_served_to_another_account() {
    let down_calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&down_calls);
    let down: AccountLister = Arc::new(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
        Err("no complete credentials".to_string())
    });
    let (funded, funded_calls) = account_lister(alpaca_rows());
    let facts = SymbolPropertiesCacheAccount::new();
    let none = facts.facts(ACCOUNT_A, "alpaca", "AAPL", down).expect_err("no credentials");
    assert!(none.reason.contains("no complete credentials"), "{none}");
    // Inside FAILED_TTL: the same account is served its remembered refusal, another is not.
    let b =
        facts.facts(ACCOUNT_B, "alpaca", "AAPL", Arc::clone(&funded)).expect("B has credentials");
    assert_eq!(b.properties.tick_size, 0.01);
    assert_eq!(funded_calls.load(Ordering::SeqCst), 1, "B was read with B's lister");
    let a_again =
        facts.facts(ACCOUNT_A, "alpaca", "AAPL", funded).expect_err("A's refusal is kept");
    assert!(a_again.reason.contains("no complete credentials"), "{a_again}");
    assert_eq!(funded_calls.load(Ordering::SeqCst), 1, "A was not read with B's lister");
    assert_eq!(down_calls.load(Ordering::SeqCst), 1, "A was not read again inside FAILED_TTL");
}

/// A fetch runs with the credentials of the account it is for: asks of two accounts interleave and each
/// asset is fetched by its own lister, kept for the TTL per account, whatever asked last.
#[test]
fn each_account_reads_with_its_own_lister_and_keeps_its_own_assets() {
    let (lister_a, calls_a) = account_lister(vec![equity("ONLYA", grid(0.01, 1.0))]);
    let (lister_b, calls_b) = account_lister(vec![equity("ONLYB", grid(0.01, 1.0))]);
    let facts = SymbolPropertiesCacheAccount::new();
    facts.facts(ACCOUNT_A, "alpaca", "ONLYA", Arc::clone(&lister_a)).expect("A reads A's asset");
    facts.facts(ACCOUNT_B, "alpaca", "ONLYB", Arc::clone(&lister_b)).expect("B reads B's asset");
    // A asks again after B asked last: still A's kept asset, no second request.
    facts.facts(ACCOUNT_A, "alpaca", "ONLYA", Arc::clone(&lister_a)).expect("A's kept asset");
    let cross =
        facts.facts(ACCOUNT_A, "alpaca", "ONLYB", lister_a).expect_err("not in A's account");
    assert!(cross.reason.contains("unknown asset ONLYB"), "{cross}");
    assert_eq!((calls_a.load(Ordering::SeqCst), calls_b.load(Ordering::SeqCst)), (2, 1));
}
