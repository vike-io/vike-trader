//! ibkr: user names, the engine's own currency, and no lookup without a price handle.

use super::*;

/// **ibkr takes a stock, a forex pair or a dated future by its user name (decisions 0234 and 0290), and nothing
/// else**: `AAPL`, `EURUSD`, `ES_261218`, each the operator's kept row. An option is refused by its shape, anything
/// with a character a symbol does not have by the door's reading, and an exchange-qualified or pinned name (the old
/// spellings) and anything else no kept row carries by the list, all BEFORE any lookup (the symbol reaches the
/// gateway's symbol search downstream).
#[test]
fn ibkr_refuses_what_is_not_a_user_name_before_any_lookup() {
    let facts = Table::eth();
    for (bad, word) in [
        ("", "is not a symbol"),
        ("  ", "is not a symbol"),
        ("AAPL&x=1", "is not a symbol"),
        ("SPY.SMART.USD.OPT.20251219.500.C", "is an option"),
        ("AAPL.SMART.USD", "carries no row"),
        ("AAPL.NASDAQ.USD", "carries no row"),
        // The overnight session is reached with SMART plus the account's `extended_hours` switch
        // (`crates/bridges/vike-ibkr/CLAUDE.md`), never by naming the exchange: it would be a second
        // spelling of the stock an engine already trades.
        ("AAPL.OVERNIGHT.USD", "carries no row"),
        ("AAPL.SMART.USD.STK", "carries no row"),
        ("AAPL.SMART.USD.STK.0", "carries no row"),
        ("AAPL.SMART.USD.STK.99999999999", "carries no row"),
        ("AAPL.SMART.USD.STK.265598.X", "carries no row"),
        ("A.B.C.SMART.USD", "carries no row"),
        ("A.B.C", "carries no row"),
        ("BRK.", "carries no row"),
        (".B", "carries no row"),
        ("BRK__B", "carries no row"),
        ("AAPL.SMART.US", "carries no row"),
        ("ABCDEFGHIJKLM", "carries no row"),
    ] {
        let why = refused(plan_submit_symbol(
            &submit("ibkr", bad, None),
            &[engine("ibkr", "AAPL")],
            Some(&facts),
            true,
        ));
        assert!(why.contains(word), "{bad:?}: {why}");
        assert!(why.contains("REFUSED"), "{bad:?}: {why}");
    }
    assert!(facts.asked().is_empty(), "a refused spelling never looks anything up");
}

/// **An ibkr instrument is its user name, found by the operator's kept row** (decision 0290's O-10): a stock its
/// ticker (`AAPL`), a pair `EURUSD`, a dated future `ES_261218`, in any case; the old names (`AAPL.SMART.USD`,
/// `EUR.USD.IDEALPRO`, `ES.CME.USD.FUT.20261218`, a pinned `AAPL.SMART.USD.STK.265598`) name no row, and an option is
/// refused by its shape.
#[test]
fn ibkr_reads_a_stock_a_pair_and_a_future_by_their_user_names_and_refuses_an_option() {
    let rows = crate::testutil::door_rows();
    let door = |typed: &str| door_user_symbol("ibkr", typed, &rows);
    for (typed, user) in
        [("aapl", "AAPL"), (" MSFT ", "MSFT"), ("eurusd", "EURUSD"), ("es_261218", "ES_261218")]
    {
        assert_eq!(door(typed).as_deref(), Ok(user), "{typed}");
    }
    for old in [
        "AAPL.SMART.USD",
        "EUR.USD.IDEALPRO",
        "ES.CME.USD.FUT.20261218",
        "AAPL.SMART.USD.STK.265598",
    ] {
        let why = door(old).expect_err(old);
        assert!(why.contains("carries no row"), "{old}: {why}");
    }
    let option = door("SPY.SMART.USD.OPT.20261218.500.C").expect_err("an option");
    assert!(option.contains("is an option"), "{option}");
}

/// **One stock is one symbol in an engine**: the engine's own stock, or a leg, typed in another case is that symbol,
/// placed on the engine's spelling with no lookup (decision 0290: one user name in any case).
#[test]
fn ibkr_places_another_case_of_a_stock_the_engine_trades_on_the_engines_spelling() {
    let facts = Table::eth();
    let leg = vike_execution::VenueBlock {
        extra_symbols: vec!["MSFT".into()].into(),
        ..engine("ibkr", "AAPL")
    };
    for (block, typed, own) in [(engine("ibkr", "MSFT"), "msft", "MSFT"), (leg, " msft ", "MSFT")] {
        let (symbol, _) =
            placed(plan_submit_symbol(&submit("ibkr", typed, None), &[block], Some(&facts), true));
        assert_eq!(symbol, own, "{typed}");
    }
    assert!(facts.asked().is_empty(), "no lookup, no slot spent");
}

/// **The ledger is one currency**: a stock is admitted only into an engine whose own contract counts money in
/// the stock's currency, its kept row's (a GBP engine is not admitted a USD stock; a USD one is not admitted a GBP
/// stock; a EUR one not a USD stock), and an engine whose symbol no kept row names, so states no currency, is not
/// admitted anything. Here the account has NO account-wide
/// exposure ceiling (`uncapped`), so it does not convert (decision 0183: an account that converts, a `demo`
/// one with a ceiling, is `ibkr_money_door`'s: the same rows are then looked up, and admitted only with the
/// conversion in the facts).
#[test]
fn ibkr_admits_a_stock_only_in_the_engines_own_currency() {
    let facts = Table::eth().uncapped();
    for (mounted, typed) in
        [("VOD", "AAPL"), ("AAPL", "VOD"), ("SAP", "AAPL"), ("UNLISTED", "MSFT")]
    {
        let why = refused(plan_submit_symbol(
            &submit("ibkr", typed, None),
            &[engine("ibkr", mounted)],
            Some(&facts),
            true,
        ));
        assert!(why.contains("nothing converts"), "{mounted} <- {typed}: {why}");
    }
    assert!(facts.asked().is_empty());
    // A forex engine counts money in its quote currency, its kept row's.
    let (symbol, _) = placed(plan_submit_symbol(
        &submit("ibkr", "msft", None),
        &[engine("ibkr", "EURUSD")],
        Some(&facts),
        true,
    ));
    assert_eq!(symbol, "MSFT");
}

/// The engine's own symbol in another case is the engine's own spelling on every tier (this venue answered
/// it before it admitted): placed on the engine's spelling, no lookup.
#[test]
fn ibkr_own_symbols_in_another_case_are_placed_on_the_engines_spelling() {
    let facts = Table::eth();
    for tier in [AccountTier::Paper, AccountTier::Demo, AccountTier::Live] {
        let block = vike_execution::VenueBlock {
            tier: Some(tier),
            ..engine("ibkr", "ES.GLOBEX.USD.FUT.20251219")
        };
        assert_eq!(
            plan_submit_symbol(
                &submit("ibkr", "es.globex.usd.fut.20251219", None),
                &[block],
                Some(&facts),
                true
            ),
            SymbolPlan::Place {
                symbol: "ES.GLOBEX.USD.FUT.20251219".into(),
                admit: None,
                wait: None
            },
            "{tier:?}"
        );
    }
    assert!(facts.asked().is_empty());
}

/// **Without a price lane nothing opens**: a node whose datahub serves no ibkr lane (or whose stream is
/// delayed) has no ibkr price, so an opening order on a new stock is refused naming the feed (the slot is not
/// spent) and a reduce-only order is refused for holding nothing. A paper engine is one book.
#[test]
fn ibkr_without_a_price_feed_opens_nothing_and_a_paper_account_admits_nothing() {
    let mut facts = Table::eth();
    facts.price = Price::Failing;
    let why = refused(plan_submit_symbol(
        &submit("ibkr", "msft", None),
        &[engine("ibkr", "AAPL")],
        Some(&facts),
        true,
    ));
    assert!(why.contains("no price feed for `MSFT`"), "{why}");
    let why = refused(plan_submit_symbol(
        &market("ibkr", "msft", true),
        &[engine("ibkr", "AAPL")],
        Some(&facts),
        true,
    ));
    assert!(why.contains("reduce-only"), "{why}");
    let paper =
        vike_execution::VenueBlock { tier: Some(AccountTier::Paper), ..engine("ibkr", "AAPL") };
    let why =
        refused(plan_submit_symbol(&submit("ibkr", "msft", None), &[paper], Some(&facts), true));
    assert!(why.contains("paper account trades only the symbol it was started on"), "{why}");
}

/// **A venue with no price handle costs no lookup**: ibkr's lookup is a real data connect (budgeted per hour,
/// shared with the data feed), so an opening order on a new stock is refused for the missing price source
/// BEFORE the facts source is asked, in the same words, on the commit and on the Preview alike.
#[test]
fn a_venue_with_no_price_handle_refuses_before_any_facts_lookup() {
    let mut facts = Table::eth();
    facts.unpriced = vec!["ibkr"];
    for commit in [true, false] {
        for typed in ["msft", "tsla", "nvda"] {
            let why = refused(plan_submit_symbol(
                &submit("ibkr", typed, None),
                &[engine("ibkr", "AAPL")],
                Some(&facts),
                commit,
            ));
            assert!(
                why.contains(&format!(
                    "no price feed for `{}`: this node runs no price feed for ibkr",
                    typed.to_uppercase()
                )),
                "{why}"
            );
        }
    }
    assert!(facts.asked().is_empty(), "no lookup may be spent: {:?}", facts.asked());
    // A venue WITH a handle still looks up (the guard is the missing handle, not the venue).
    facts.unpriced = vec!["bybit"];
    placed(plan_submit_symbol(
        &submit("ibkr", "msft", None),
        &[engine("ibkr", "AAPL")],
        Some(&facts),
        true,
    ));
    assert_eq!(facts.asked(), ["ibkr/MSFT"]);
}
