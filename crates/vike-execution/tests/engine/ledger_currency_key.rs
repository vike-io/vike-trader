//! `Engine::ledger_currency_key`: the currency GROUP a cross-engine total sums an engine in
//! (decision 0183, item 13). EMPTY for the dollar group, else the upper-cased code.
//!
//! The dollar group is what every node of today is in, so a wrong answer here splits a one-currency
//! node into two groups and the published totals drop an engine: the cases that must stay EMPTY are
//! pinned as hard as the ones that must not.

use vike_execution::testing::EngineBuilder;
use vike_order_sessions::OrderSessions;

fn key_after_telling(code: &str) -> String {
    let mut e = EngineBuilder::default().build::<OrderSessions>();
    e.set_account_currency(code).expect("a currency code");
    e.ledger_currency_key().to_string()
}

#[test]
fn an_engine_nobody_told_is_in_the_dollar_group() {
    let e = EngineBuilder::default().build::<OrderSessions>();
    assert!(!e.account_currency_known(), "PREMISE: the constructor's guess is not a statement");
    assert_eq!(e.ledger_currency_key(), "");
}

/// The guess a reader outside this crate compares a label against is the constructor's own.
#[test]
fn the_published_guess_is_the_constructors_label() {
    let e = EngineBuilder::default().build::<OrderSessions>();
    assert_eq!(e.quote_asset, vike_execution::execution_engine::DEFAULT_QUOTE_ASSET);
}

#[test]
fn every_dollar_spelling_is_one_group_with_the_unsaid() {
    for code in ["USD", "usd", " Usd ", "USDT", "usdt"] {
        assert_eq!(key_after_telling(code), "", "{code:?} is a dollar ledger");
    }
}

#[test]
fn another_currency_is_its_own_upper_cased_group() {
    assert_eq!(key_after_telling("EUR"), "EUR");
    assert_eq!(key_after_telling(" eur "), "EUR", "trimmed and upper-cased");
    assert_eq!(key_after_telling("JPY"), "JPY");
    // Two engines told one currency in different spellings are one group: the key is the value.
    assert_eq!(key_after_telling("gbp"), key_after_telling("GBP"));
}

/// A RESTORED engine takes the group of the currency its snapshot states (`from_snapshot` derives the
/// key where it writes `quote_asset`); one told "USDT" or never told reads the dollar group. The snapshot
/// holds the code as `Engine::set_account_currency` read it (trimmed, upper case), and a restore takes it as it
/// stands.
#[test]
fn a_restored_engine_takes_the_group_of_its_snapshots_currency() {
    use vike_execution::Engine;
    use vike_execution::testing::RecordingClient;

    let restored = |quote_asset: &str, told: bool| {
        let mut snap = EngineBuilder::default().build::<OrderSessions>().snapshot_state();
        snap.quote_asset = vike_model::Asset::from_word(quote_asset).expect("an asset");
        snap.account_currency_set = told;
        Engine::from_snapshot(
            &snap,
            RecordingClient::<OrderSessions>::default(),
            &vike_order_sessions::test_support::table(),
        )
        .expect("the snapshot restores")
    };
    assert_eq!(
        restored("EUR", false).ledger_currency_key(),
        "EUR",
        "a code that is not the guess is told"
    );
    assert_eq!(restored("USDT", true).ledger_currency_key(), "", "told USDT: the dollar group");
    assert_eq!(restored("USDT", false).ledger_currency_key(), "", "never told: the dollar group");
    assert!(restored("EUR", false).account_currency_known());
}

/// The key is a copy of what the engine cached where its currency is SAID, so a publish interns nothing:
/// it follows `set_account_currency`, a refused word changes nothing, and a direct write to `quote_asset` is
/// not a statement (it does not move the group).
#[test]
fn the_key_follows_set_account_currency_and_a_refused_change_keeps_it() {
    let mut e = EngineBuilder::default().build::<OrderSessions>();
    e.set_account_currency("EUR").expect("told");
    assert_eq!(e.ledger_currency_key(), "EUR");
    // The key is the statement the engine cached when it was told, NOT a re-reading of `quote_asset`: a
    // direct write to the pub field is not a statement and does not move the group (the documented
    // footgun of `ledger_currency_key`). Written back so the rest of the test reads the told currency.
    e.quote_asset = vike_model::Asset::from_word("JPY").expect("an asset");
    assert_eq!(e.ledger_currency_key(), "EUR", "a direct write does not refresh the cached key");
    e.quote_asset = vike_model::Asset::from_word("EUR").expect("an asset");
    e.set_account_currency("gbp").expect("no foreign symbol is held, so the label may change");
    assert_eq!(e.ledger_currency_key(), "GBP");
    assert_eq!(e.set_account_currency("  "), Err("account-currency-empty"));
    assert_eq!(e.ledger_currency_key(), "GBP", "a refused word changes nothing");
}
