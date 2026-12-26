//! hyperliquid: a coin's user name, its quote wait, its ceiling and two accounts.

use super::*;

// ---------------------------------------------------------------------------------------------
// hyperliquid: the coin name is the key, case and all
// ---------------------------------------------------------------------------------------------

/// **A Hyperliquid coin is its user name in any case, and what no kept row names is refused before any
/// lookup** (decision 0290). `kPEPEUSDC.P` and `kpepeusdc.p` are the kept row's `KPEPEUSDC.P`, asked as such; the
/// venue's own coin names (`kPEPE`, `BTC`) and a lane suffix on a bare coin name no row, and the wire name of a
/// spot pair (`@107`) is refused by its shape, each asking nothing; the mounted coin passes untouched.
#[test]
fn hyperliquid_reads_a_coin_by_its_user_name_in_any_case_and_refuses_the_rest_before_any_lookup() {
    let facts = Table::eth();
    let roster = [engine("hyperliquid", "BTCUSDC.P")];
    let on = |typed: &str| {
        plan_submit_symbol(&submit("hyperliquid", typed, None), &roster, Some(&facts), true)
    };

    for typed in ["kPEPEUSDC.P", "kpepeusdc.p"] {
        let (symbol, admit) = placed(on(typed));
        assert_eq!(symbol, "KPEPEUSDC.P", "{typed}");
        let admit = admit.expect("admitted first");
        assert_eq!(
            (admit.route_key.word().as_str(), admit.symbol.as_str()),
            ("hyperliquid", "KPEPEUSDC.P"),
            "{typed}"
        );
    }
    assert_eq!(facts.asked(), ["hyperliquid/KPEPEUSDC.P", "hyperliquid/KPEPEUSDC.P"]);

    // Not a name a kept row answers (the venue's own coin names, a lane suffix on a bare coin), and the wire
    // name of a spot pair: refused at the door, nothing asked.
    let before = facts.asked().len();
    for (bad, word) in [
        ("kPEPE", "carries no row"),
        ("BTC", "carries no row"),
        ("BTC.P", "carries no row"),
        ("@107", "wire name of a spot pair"),
    ] {
        let why = refused(on(bad));
        assert!(why.contains(word) && why.contains("REFUSED"), "{bad}: {why}");
    }
    assert_eq!(facts.asked().len(), before);

    // The mounted coin is not this gate's, and a paper account is one book.
    assert_eq!(on("BTCUSDC.P"), SymbolPlan::Pass);
    let paper = vike_execution::VenueBlock {
        tier: Some(AccountTier::Paper),
        ..engine("hyperliquid", "BTCUSDC.P")
    };
    let why = refused(plan_submit_symbol(
        &submit("hyperliquid", "KPEPEUSDC.P", None),
        &[paper],
        Some(&facts),
        true,
    ));
    assert!(why.contains("paper account"), "{why}");
}

/// An OPENING order on an admitted coin needs its price; a reduce-only first order on a coin the
/// engine was never told about holds nothing to close and burns no slot (the shared rule, decision
/// 0174 item 10), and an already admitted coin's close never waits.
#[test]
fn an_opening_hyperliquid_order_waits_for_its_quote_and_a_close_does_not() {
    let roster = [engine("hyperliquid", "BTCUSDC.P")];
    let pending = Table::eth().with_price(Price::Pending);
    assert!(matches!(
        plan_submit_symbol(
            &submit("hyperliquid", "KPEPEUSDC.P", None),
            &roster,
            Some(&pending),
            true
        ),
        SymbolPlan::Place { wait: Some(_), admit: Some(_), .. }
    ));
    let why = refused(plan_submit_symbol(
        &market("hyperliquid", "KPEPEUSDC.P", true),
        &roster,
        Some(&pending),
        true,
    ));
    assert!(why.contains("reduce-only"), "{why}");
    let held = vike_execution::VenueBlock {
        extra_symbols: vec!["KPEPEUSDC.P".into()].into(),
        ..engine("hyperliquid", "BTCUSDC.P")
    };
    assert!(matches!(
        plan_submit_symbol(
            &market("hyperliquid", "KPEPEUSDC.P", true),
            &[held],
            Some(&pending),
            true
        ),
        SymbolPlan::Place { admit: None, wait: None, .. }
    ));
}

/// **A LIVE hyperliquid account takes a new coin only with the account-wide exposure ceiling armed**
/// (the rule every `Admits` venue shares: `max_total_exposure` bounds ONE symbol), and an order on a coin
/// the facts source cannot answer is refused with nothing admitted.
#[test]
fn a_live_hyperliquid_account_needs_the_ceiling_and_an_unlisted_coin_is_refused() {
    let live = vike_execution::VenueBlock {
        tier: Some(AccountTier::Live),
        ..engine("hyperliquid", "BTCUSDC.P")
    };
    let uncapped = Table::eth().uncapped();
    let why = refused(plan_submit_symbol(
        &submit("hyperliquid", "KPEPEUSDC.P", None),
        std::slice::from_ref(&live),
        Some(&uncapped),
        true,
    ));
    assert!(why.contains("account_positions_value_max") && why.contains("LIVE"), "{why}");
    assert!(uncapped.asked().is_empty(), "refused before any lookup");
    // Armed: the same order is placed; a kept coin the facts source does not list is refused, nothing admitted.
    let armed = Table::eth();
    placed(plan_submit_symbol(
        &submit("hyperliquid", "KPEPEUSDC.P", None),
        std::slice::from_ref(&live),
        Some(&armed),
        true,
    ));
    let why = refused(plan_submit_symbol(
        &submit("hyperliquid", "ETHUSDC.P", None),
        std::slice::from_ref(&live),
        Some(&armed),
        true,
    ));
    assert!(why.contains("cannot admit `ETHUSDC.P`"), "{why}");
}

/// **Two hyperliquid accounts of one exchange admit a coin independently.** An account's admission is
/// under its own route key: planned for the default account and for `ALT` they are two admissions,
/// each asked of its own lease. Through a REAL two-account core, a market order on `ALT` admits the
/// coin into ALT's engine only and reaches the venue client once, on the coin's own spelling; the
/// default engine still does not trade it (and keeps failing closed for it). (A book shared by two
/// accounts of ONE network is the shared-book rule's warning, not this table's.)
#[test]
fn two_hyperliquid_accounts_admit_a_coin_independently() {
    let facts = Table::eth();
    let roster = [engine("hyperliquid", "BTCUSDC.P"), engine("hyperliquid#ALT", "BTCUSDC.P")];
    let (_, admit) = placed(plan_submit_symbol(
        &submit("hyperliquid", "KPEPEUSDC.P", Some("ALT")),
        &roster,
        Some(&facts),
        true,
    ));
    assert_eq!(
        admit.expect("ALT is admitted").route_key,
        vike_execution::testing::account_key("hyperliquid#ALT")
    );
    let (_, admit) = placed(plan_submit_symbol(
        &submit("hyperliquid", "KPEPEUSDC.P", None),
        &roster,
        Some(&facts),
        true,
    ));
    assert_eq!(
        admit.expect("the default is admitted").route_key,
        vike_execution::testing::account_key("hyperliquid")
    );
    assert_eq!(
        facts.asked(),
        vec!["hyperliquid#ALT/KPEPEUSDC.P".to_string(), "hyperliquid/KPEPEUSDC.P".to_string()]
    );

    let mut node = Node::start_with(Venue::Hyperliquid, "BTCUSDC.P", AccountTier::Demo, &["ALT"]);
    let facts = Table::eth();
    let mut cmd = market("hyperliquid", "KPEPEUSDC.P", false);
    if let CommandWire::Submit(req) = &mut cmd {
        req.order_client_id = "hl-alt".into();
        req.account = Some("ALT".into());
    }
    node.send(cmd, Some(&facts)).expect("ALT is admitted the coin");
    let seen = node.venue_saw("hl-alt");
    assert_eq!(seen.symbol, "KPEPEUSDC.P", "signed on the coin's user name");
    let blocks = node.blocks_once_trading("hyperliquid#ALT", "KPEPEUSDC.P");
    let block = |key: &str| {
        blocks.iter().find(|b| b.route_key == vike_execution::testing::account_key(key)).expect(key)
    };
    assert!(block("hyperliquid#ALT").trades("KPEPEUSDC.P"));
    assert!(!block("hyperliquid").trades("KPEPEUSDC.P"), "the other account was not told");
    assert!(block("hyperliquid").trades("BTCUSDC.P"), "and keeps its own coin");
    node.core.shutdown_and_join();
}

/// **A hyperliquid engine of ANY mounted product takes a perpetual, a spot pair or a builder-dex coin as an
/// admitted symbol** (decision 0218; before it an engine mounted on a spot pair or a dex coin was refused a core
/// perp for its "one product"). The adapter signs each order by the ORDER's symbol on its own asset id, grid and
/// product, so the door asks the facts and places; the mounted symbol itself still passes untouched.
#[test]
fn a_hyperliquid_engine_of_any_mounted_product_takes_another_product_as_an_admitted_symbol() {
    for mounted in ["HYPEUSDC", "XYZ:TSLAUSDC.P", "BTCUSDC.P"] {
        let facts = Table::eth();
        let roster = [engine("hyperliquid", mounted)];
        for typed in
            ["KPEPEUSDC.P", "HYPEUSDC", "XYZ:TSLAUSDC.P"].into_iter().filter(|t| *t != mounted)
        {
            let (symbol, admit) = placed(plan_submit_symbol(
                &submit("hyperliquid", typed, None),
                &roster,
                Some(&facts),
                true,
            ));
            assert_eq!(symbol, typed, "{mounted}: {typed}");
            assert_eq!(admit.expect("admitted first").symbol, typed, "{mounted}: {typed}");
        }
        assert_eq!(
            plan_submit_symbol(&submit("hyperliquid", mounted, None), &roster, Some(&facts), true),
            SymbolPlan::Pass,
            "{mounted}: the mounted symbol is not this gate's"
        );
    }
}
