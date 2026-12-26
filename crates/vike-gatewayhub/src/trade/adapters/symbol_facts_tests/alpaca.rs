//! alpaca: a list behind the account's own credentials, one asset at a time, kept per account.

use super::*;

// --- alpaca: a list behind the account's own credentials ----------------------------------------

/// alpaca answers an equity and a slashed crypto pair from its OWN rows, linear (`contract_value` None)
/// and on each instrument's own grid; each symbol is ONE asset request, kept for the next ask of it, and
/// an unknown asset is a named refusal (not a failure, not "the list came back empty").
#[test]
fn alpaca_answers_equities_and_crypto_pairs_one_asset_at_a_time() {
    let (lister, calls) = account_lister(alpaca_rows());
    let facts = SymbolPropertiesCacheAccount::new();
    let aapl = facts.facts("acct", "alpaca", "aapl", Arc::clone(&lister)).expect("equity");
    assert_eq!((aapl.properties.tick_size, aapl.properties.step_size), (0.01, 1.0));
    assert_eq!(aapl.contract_value, None, "a share is one unit: linear, multiplier 1");
    let btc = facts.facts("acct", "alpaca", "BTC/USD", Arc::clone(&lister)).expect("crypto pair");
    assert_eq!((btc.properties.tick_size, btc.properties.step_size), (1.0, 0.000000001));
    assert_eq!(btc.properties.min_qty, 0.000016, "the row's own minimum travels");
    let unlisted =
        facts.facts("acct", "alpaca", "NOPE", Arc::clone(&lister)).expect_err("unlisted");
    assert!(unlisted.reason.starts_with("alpaca: unknown asset NOPE"), "{unlisted}");
    assert_eq!(
        unlisted.code,
        SymbolPropertiesRefusalCode::Verdict,
        "an unknown asset is a verdict: {unlisted}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3, "one asset request per symbol");
    for _ in 0..3 {
        facts.facts("acct", "alpaca", "AAPL", Arc::clone(&lister)).expect("kept");
        facts.facts("acct", "alpaca", "BTC/USD", Arc::clone(&lister)).expect("kept");
        facts.facts("acct", "alpaca", "NOPE", Arc::clone(&lister)).expect_err("kept");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 3, "nothing was asked again inside the keep time");
}

/// Accounts keep their own state: one account's failure (or credentials) is never another's answer, and
/// each asset is read once PER ACCOUNT.
#[test]
fn alpaca_keeps_each_accounts_assets_and_failures_apart() {
    let (good, good_calls) = account_lister(alpaca_rows());
    let bad: AccountLister = Arc::new(|_| Err("no complete credentials".to_string()));
    let facts = SymbolPropertiesCacheAccount::new();
    let err = facts.facts("a/demo", "alpaca", "AAPL", bad).expect_err("a has no credentials");
    assert!(err.reason.contains("no complete credentials"), "{err}");
    facts
        .facts("b/demo", "alpaca", "AAPL", Arc::clone(&good))
        .expect("b is not handed a's failure");
    facts.facts("b/demo", "alpaca", "AAPL", Arc::clone(&good)).expect("kept for b");
    assert_eq!(good_calls.load(Ordering::SeqCst), 1);
    facts.facts("c/demo", "alpaca", "AAPL", good).expect("c reads for itself");
    assert_eq!(good_calls.load(Ordering::SeqCst), 2);
}

/// A row with no tick is refused naming it, and an ask with no account to list through (or a venue that
/// cannot be listed) is the lister's own words, never a guess.
#[test]
fn alpaca_refuses_a_missing_tick_and_a_failed_listing_in_words() {
    let (lister, _) = account_lister(alpaca_rows());
    let tick = SymbolPropertiesCacheAccount::new()
        .facts("acct", "alpaca", "NOTICK", lister)
        .expect_err("no tick");
    assert!(tick.reason.contains("no tick size"), "{tick}");
    let failing: AccountLister = Arc::new(|_| Err("HTTP 401".to_string()));
    let err = SymbolPropertiesCacheAccount::new()
        .facts("acct", "alpaca", "AAPL", failing)
        .expect_err("listing failed");
    assert!(err.reason.starts_with("alpaca: ") && err.reason.contains("HTTP 401"), "{err}");
    assert_eq!(
        err.code,
        SymbolPropertiesRefusalCode::ListUnavailable,
        "a failed fetch is transient, never a verdict: {err}"
    );
}

/// **A coin whose asset states no increments is refused, never traded on the equity defaults**: the bridge's own
/// reading of a `GET /v1/assets/{symbol}` body (`vike_alpaca::parse_assets`) gives a crypto
/// entry no grid, so the facts refuse it naming the missing tick, and no 0.6 ETH order is ever snapped to a whole coin.
/// An equity with the same omission keeps the cent tick and the whole share.
#[test]
fn alpaca_refuses_a_coin_whose_asset_states_no_increments() {
    let assets = vike_alpaca::parse_assets(&serde_json::json!([
        { "symbol": "ETH/USD", "class": "crypto", "exchange": "CRYPTO", "tradable": true },
        { "symbol": "AAPL", "class": "us_equity", "exchange": "NASDAQ", "tradable": true }
    ]));
    let (lister, _) = account_lister(assets);
    let facts = SymbolPropertiesCacheAccount::new();
    let eth = facts.facts("acct", "alpaca", "ETH/USD", Arc::clone(&lister)).expect_err("no grid");
    assert!(eth.reason.contains("no tick size"), "{eth}");
    let aapl = facts.facts("acct", "alpaca", "AAPL", lister).expect("the equity defaults");
    assert_eq!((aapl.properties.tick_size, aapl.properties.step_size), (0.01, 1.0));
}

/// The adapter writes a price to the CENT, so a price grid that is not whole cents is refused by name
/// (a coin quoted at a millionth would otherwise rest at a different price than the engine judged), while
/// a grid of whole cents (a dime, a dollar) is admitted.
#[test]
fn alpaca_admits_only_a_price_grid_of_whole_cents() {
    let (lister, _) = account_lister(alpaca_rows());
    let facts = SymbolPropertiesCacheAccount::new();
    let shib =
        facts.facts("acct", "alpaca", "SHIB/USD", Arc::clone(&lister)).expect_err("sub-cent grid");
    assert!(shib.reason.contains("SHIB/USD") && shib.reason.contains("to the cent only"), "{shib}");
    assert_eq!(shib.code, SymbolPropertiesRefusalCode::Verdict, "a verdict, not a retry: {shib}");
    for ok in ["ETH/USD", "BTC/USD", "AAPL"] {
        facts
            .facts("acct", "alpaca", ok, Arc::clone(&lister))
            .unwrap_or_else(|e| panic!("{ok}: {e}"));
    }
}

/// `SymbolPropertiesCacheAccount` serves the venues `SymbolPropertiesCache` names and no others: a credentialed venue it was not
/// taught (ig) is the default answer, and its lister is never called.
#[test]
fn another_credentialed_venue_is_still_not_answered() {
    let (lister, calls) = account_lister(alpaca_rows());
    let err = SymbolPropertiesCacheAccount::new()
        .facts("acct", "ig", "EURUSD", lister)
        .expect_err("not served");
    assert_eq!(err, verdict(NOT_ANSWERED));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
