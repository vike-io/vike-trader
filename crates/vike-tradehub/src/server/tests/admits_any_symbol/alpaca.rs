//! alpaca: user names, an instrument's other spelling, and equities beside crypto pairs on one account.

use super::*;

/// **alpaca takes a user name and nothing else**: an equity ticker (a share-class dot allowed) or a crypto pair
/// without a slash (decision 0290). What is not a symbol is refused by its shape, and what no kept row names (the
/// venue's own slashed `BTC/USD` among them) by the list, both BEFORE any lookup, because the symbol reaches a query
/// string and a JSON body downstream.
#[test]
fn alpaca_refuses_what_is_not_a_user_name_before_any_lookup() {
    let facts = Table::eth();
    for (bad, word) in [
        ("", "is not a symbol"),
        ("  ", "is not a symbol"),
        ("BTC USD", "is not a symbol"),
        ("AAPL&x=1", "is not a symbol"),
        ("A\"}", "is not a symbol"),
        ("BTC/USD", "carries no row"),
        ("BTC-USD", "carries no row"),
        ("BTC/USD/X", "carries no row"),
        ("A.B.C", "carries no row"),
        ("/USD", "carries no row"),
        ("BTC/", "carries no row"),
    ] {
        let why = refused(plan_submit_symbol(
            &submit("alpaca", bad, None),
            &[engine("alpaca", "AAPL")],
            Some(&facts),
            true,
        ));
        assert!(why.contains(word), "{bad:?}: {why}");
        assert!(why.contains("REFUSED"), "{bad:?}: {why}");
    }
    assert!(facts.asked().is_empty(), "a refused spelling never looks anything up");
}

/// **One instrument is one symbol in an engine**: a crypto pair has one user name, `BTCUSD` (decision 0290), so the
/// pair an engine trades, whichever of its symbols (mounted, a declared leg or an earlier admission) it is, typed in
/// another case is that symbol, with no lookup; the venue's slashed `BTC/USD` is no second name of it.
#[test]
fn alpaca_refuses_the_other_spelling_of_an_instrument_the_engine_trades() {
    let facts = Table::eth();
    let leg = || vike_execution::VenueBlock {
        extra_symbols: vec!["BTCUSD".into()].into(),
        ..engine("alpaca", "AAPL")
    };
    for (block, typed) in [(engine("alpaca", "BTCUSD"), "btc/usd"), (leg(), "BTC/USD")] {
        let why = refused(plan_submit_symbol(
            &submit("alpaca", typed, None),
            &[block],
            Some(&facts),
            true,
        ));
        assert!(why.contains("carries no row"), "{typed}: {why}");
        assert!(why.contains("REFUSED"), "{typed}: {why}");
    }
    for (block, typed) in [(engine("alpaca", "BTCUSD"), "btcusd"), (leg(), " BtcUsd ")] {
        assert_eq!(
            plan_submit_symbol(&submit("alpaca", typed, None), &[block], Some(&facts), true),
            SymbolPlan::Place { symbol: "BTCUSD".into(), admit: None, wait: None },
            "{typed}"
        );
    }
    assert!(facts.asked().is_empty(), "no lookup, no slot spent");
}

/// **A restarted account is judged on its NEW engine.** The core's list only grows, so the published engine
/// blocks hold the stopped engine's block (which had traded ETHUSDT) before the new one's (which has not): the
/// door must plan the admission the new engine needs, or the RiskGate denies `symbol-not-admitted`. The first
/// assertion pins the raw list's wrong answer (the first match), so the second is the fix and not a tautology.
#[test]
fn a_symbol_only_the_stale_block_traded_is_admitted_on_the_new_engine() {
    let facts = Table::eth();
    let stale = vike_execution::VenueBlock {
        extra_symbols: vec!["ETHUSDT".to_string()].into(),
        ..engine("bybit#ALT", "BTCUSDT")
    };
    let raw = vec![stale, engine("bybit#ALT", "BTCUSDT")];
    let cmd = submit("bybit", "ETHUSDT", Some("ALT"));
    let (_, admit) = placed(plan_submit_symbol(&cmd, &raw, Some(&facts), true));
    assert!(admit.is_none(), "the raw list's first match is the stale engine: no admission");

    let mut snap = vike_execution::CoreSnapshot::empty(
        "bybit",
        "BTCUSDT",
        vike_order_sessions::test_support::table(),
    );
    snap.portfolio.venues = raw;
    let publisher = crate::publish::spawn(Arc::new(arc_swap::ArcSwap::from_pointee(snap)), None);
    let (_, admit) =
        placed(plan_submit_symbol(&cmd, &publisher.engine_blocks(), Some(&facts), true));
    assert_eq!(
        admit.expect("admitted first").route_key,
        vike_execution::testing::account_key("bybit#ALT")
    );
    publisher.shutdown();
}

/// An alpaca engine is one real USD account whatever it is mounted on: an equity engine is admitted a
/// crypto pair and a crypto engine an equity (both are USD-quoted with a multiplier of 1, so the
/// engine's `qty x price` is the real exposure), and the admission carries the DEFAULT contract value.
#[test]
fn alpaca_mixes_equities_and_crypto_pairs_on_one_account() {
    let facts = Table::eth();
    for (mounted, typed, canonical) in [("AAPL", "btcusd", "BTCUSD"), ("BTCUSD", "msft", "MSFT")] {
        let (symbol, admit) = placed(plan_submit_symbol(
            &submit("alpaca", typed, None),
            &[engine("alpaca", mounted)],
            Some(&facts),
            true,
        ));
        assert_eq!(symbol, canonical);
        assert_eq!(admit.expect("admitted first").contract_value, None, "linear, multiplier 1");
    }
}
