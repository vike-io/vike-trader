//! The plan's rows over a published block: a foreign symbol on its own grid, the per-order venues, oanda, and every refusal naming its cause.

use super::*;

/// **The headline, on every finished venue**: a symbol the engine was not started on is spelled the
/// venue's way, its facts are looked up, and the plan is the admission followed by the order.
#[test]
fn a_foreign_symbol_is_admitted_in_the_venues_spelling_with_its_own_grid() {
    // (venue, the engine's symbol, what the operator typed, its user name, tick, lot)
    let rows = [
        ("bybit", "BTCUSDT", "ethusdt", "ETHUSDT", 0.01, 0.01),
        ("bybit", "BTCUSDT.P", "ethusdt.p", "ETHUSDT.P", 0.01, 0.01),
        ("binance", "BTCUSDT", "ethusdt", "ETHUSDT", 0.01, 0.0001),
        ("binance", "BTCUSDT.P", "ethusdt.p", "ETHUSDT.P", 0.01, 0.001),
        ("aster", "BTCUSDT.P", "ETHUSDT.P", "ETHUSDT.P", 0.01, 0.001),
        ("okx", "BTCUSDT.P", "ethusdt.p", "ETHUSDT.P", 0.01, 0.001),
        ("hyperliquid", "BTCUSDC.P", "kPEPEUSDC.P", "KPEPEUSDC.P", 0.001, 0.01),
        ("alpaca", "AAPL", "msft", "MSFT", 0.01, 1.0),
        ("alpaca", "AAPL", " brk.b ", "BRK.B", 0.01, 1.0),
        ("alpaca", "AAPL", "btcusd", "BTCUSD", 1.0, 0.000000001),
        ("alpaca", "BTCUSD", "MSFT", "MSFT", 0.01, 1.0),
        ("ctrader", "EURUSD", "GBPUSD", "GBPUSD", 0.00001, 0.01),
        ("ctrader", "EURUSD", " us500.cfd ", "US500.CFD", 0.01, 1.0),
        ("oanda", "EURUSD", "gbpusd", "GBPUSD", 0.00001, 1.0),
        ("oanda", "EURUSD", " GbpUsd ", "GBPUSD", 0.00001, 1.0),
        ("oanda", "EURUSD", "us500.cfd", "US500.CFD", 0.1, 0.1),
        ("oanda", "US500.CFD", "audusd", "AUDUSD", 0.00001, 1.0),
        ("ig", "EURUSD", "gbpusd", "GBPUSD", 0.0001, 0.1),
        ("ig", "EURUSD", " AUDUSD ", "AUDUSD", 0.0001, 0.1),
        ("ibkr", "AAPL", "msft", "MSFT", 0.01, 1.0),
        ("ibkr", "AAPL", " tsla ", "TSLA", 0.01, 1.0),
        ("ibkr", "EURUSD", "MSFT", "MSFT", 0.01, 1.0),
    ];
    for (venue, mounted, typed, canonical, tick, lot) in rows {
        let facts = Table::eth();
        let (symbol, admit) = placed(plan_submit_symbol(
            &submit(venue, typed, None),
            &[engine(venue, mounted)],
            Some(&facts),
            true,
        ));
        assert_eq!(symbol, canonical, "{venue}: {typed}");
        let admit = admit.unwrap_or_else(|| panic!("{venue}: {typed} must be admitted first"));
        assert_eq!((admit.route_key.word().as_str(), admit.symbol.as_str()), (venue, canonical));
        assert_eq!(admit.grid.tick_size, Some(tick), "{venue}: its OWN tick");
        assert_eq!(admit.grid.lot_size, Some(lot), "{venue}: its OWN lot");
        assert_eq!(facts.asked(), vec![format!("{venue}/{canonical}")], "{venue}: asked once");
    }
}

/// An order with no account is the venue's default account's: it is judged on THAT engine (not a
/// labelled one's) and admitted under the bare venue key. (A labelled account is admitted under its own: see
/// `a_labelled_account_is_admitted_a_symbol_under_its_own_route_key`.)
#[test]
fn the_admission_names_the_account_the_order_reaches() {
    let facts = Table::eth();
    let roster = [engine("bybit", "BTCUSDT"), engine("bybit#ALT", "SOLUSDT")];
    let (_, admit) =
        placed(plan_submit_symbol(&submit("bybit", "ETHUSDT", None), &roster, Some(&facts), true));
    assert_eq!(
        admit.expect("admitted").route_key,
        vike_execution::testing::account_key("bybit"),
        "an absent account is the default one"
    );
    let (_, admit) = placed(plan_submit_symbol(
        &submit("bybit", "ETHUSDT", Some("DEFAULT")),
        &roster,
        Some(&facts),
        true,
    ));
    assert_eq!(
        admit.expect("admitted").route_key,
        vike_execution::testing::account_key("bybit"),
        "DEFAULT is the same account"
    );
}

/// **The mounted symbol, another case of it, a declared leg, no symbol and no mounted symbol behave
/// exactly as before on EVERY per-order venue**, paper included: nothing here is a foreign symbol.
#[test]
fn a_per_order_venues_own_symbol_passes_untouched_on_every_tier() {
    for venue in PER_ORDER.iter().chain(PER_ORDER_UNSAFE.iter()) {
        for tier in [AccountTier::Paper, AccountTier::Demo, AccountTier::Live] {
            let leg = vike_execution::VenueBlock {
                tier: Some(tier),
                extra_symbols: vec!["LEG".into()].into(),
                ..engine(venue, "Mounted")
            };
            for (cmd, what) in [
                (submit(venue, "Mounted", None), "the mounted symbol"),
                (submit(venue, "MOUNTED", None), "the mounted symbol, another case"),
                (market(venue, "Mounted", false), "a priceless market order on it"),
                (submit(venue, "LEG", None), "a declared leg"),
                (submit(venue, "", None), "no symbol"),
            ] {
                assert_eq!(
                    plan_submit_symbol(&cmd, std::slice::from_ref(&leg), None, true),
                    SymbolPlan::Pass,
                    "{venue} {tier:?}: {what}"
                );
            }
            let unmounted = vike_execution::VenueBlock { tier: Some(tier), ..engine(venue, "") };
            assert_eq!(
                plan_submit_symbol(&market(venue, "ANY", false), &[unmounted], None, true),
                SymbolPlan::Pass,
                "{venue} {tier:?}: an engine mounted on no symbol (polymarket) judges every token"
            );
        }
    }
}

/// **A paper account is ONE book on every unsafe per-order venue** (and on oanda, an `Admits` venue
/// since the any-symbol step): `ExecutionClientPaper` stamps its own symbol on every fill, so a foreign
/// symbol would fill on the mounted symbol's bars and be booked on it. The door refuses it with the
/// words the `Admits` venues use.
#[test]
fn a_paper_account_refuses_a_foreign_symbol_on_every_per_order_venue() {
    let paper = |venue: &str| vike_execution::VenueBlock {
        tier: Some(AccountTier::Paper),
        ..engine(venue, "MOUNTED")
    };
    for venue in PER_ORDER_UNSAFE.iter().chain(["oanda"].iter()) {
        let why = refused(plan_submit_symbol(
            &submit(venue, "FOREIGN", None),
            &[paper(venue)],
            None,
            true,
        ));
        assert!(why.contains("trades only the symbol it was started on"), "{venue}: {why}");
        assert!(why.contains("`FOREIGN`") && why.contains("REFUSED"), "{venue}: {why}");
        assert_eq!(
            submit_symbol_refusal(&submit(venue, "FOREIGN", None), &[paper(venue)], None)
                .map(|r| r.text),
            Some(why),
            "{venue}: the Preview prints the same"
        );
    }
    // Polymarket was exempt while its row was `PerOrder` (its engine judged every token). It is `Admits` now
    // (the outcome-token door), and a paper engine is one book there like anywhere: a mounted token's engine
    // and an engine mounted on no symbol both refuse another token, in the words the `Admits` venues use, on a
    // surface with no facts source (with one, the engine mounted on no symbol admits it: `outcome_token_door.rs`).
    for mounted in ["MOUNTED_TOKEN", ""] {
        let polymarket = vike_execution::VenueBlock {
            tier: Some(AccountTier::Paper),
            ..engine("polymarket", mounted)
        };
        for cmd in
            [submit("polymarket", "OTHER_TOKEN", None), market("polymarket", "OTHER_TOKEN", false)]
        {
            let why =
                refused(plan_submit_symbol(&cmd, std::slice::from_ref(&polymarket), None, true));
            assert!(why.contains("trades only the symbol it was started on"), "{mounted:?}: {why}");
            assert!(why.contains("`OTHER_TOKEN`") && why.contains("REFUSED"), "{mounted:?}: {why}");
        }
    }
}

/// **oanda used to be a per-order venue whose priceless opening order on a foreign symbol was refused for
/// want of any price source; it has one now, so it takes the `Admits` path.** A market order on a foreign
/// pair is HELD for the first quote of the pair (the watcher subscribes it), refused naming the cause when
/// the node has no feed, and a reduce-only order on a pair the engine holds nothing in is refused (it can
/// only fail). The old limit-price fence is gone with the row.
#[test]
fn oanda_prices_a_foreign_pair_through_the_door_not_through_a_limit_price_fence() {
    let block = engine("oanda", "EURUSD");
    let roster = std::slice::from_ref(&block);

    let pending = Table::eth().with_price(Price::Pending);
    match plan_submit_symbol(&market("oanda", "gbpusd", false), roster, Some(&pending), true) {
        SymbolPlan::Place { symbol, admit, wait } => {
            assert_eq!(symbol, "GBPUSD");
            assert!(admit.is_some(), "the pair is admitted first");
            assert_eq!(
                wait,
                Some(PriceWait { route_key: vike_execution::testing::account_key("oanda") }),
                "held for the first quote"
            );
        }
        other => panic!("expected a held placement, got {other:?}"),
    }
    assert!(pending.events().contains(&"price:GBPUSD:subscribe".to_string()));

    let failing = Table::eth().with_price(Price::Failing);
    let why = refused(plan_submit_symbol(
        &market("oanda", "gbpusd", false),
        roster,
        Some(&failing),
        true,
    ));
    assert!(why.contains("no price feed for `GBPUSD`") && why.contains("REFUSED"), "{why}");

    let facts = Table::eth();
    let why =
        refused(plan_submit_symbol(&market("oanda", "gbpusd", true), roster, Some(&facts), true));
    assert!(why.contains("reduce-only") && why.contains("REFUSED"), "{why}");
    assert_eq!(
        facts.asked(),
        ["oanda/GBPUSD"],
        "looked up once, then refused before a slot is spent"
    );
}

/// **oanda reads a user name** (decision 0290): what is not a symbol is refused by its shape, and what no kept row
/// names (the venue's own `GBP_USD` among them) by the list, both before any lookup, because the symbol reaches a URL
/// path and a JSON body downstream. And one instrument is one symbol in an engine: the engine's own pair or a leg
/// typed in another case is that symbol, and the venue's `EUR_USD` is no second name of it.
#[test]
fn oanda_refuses_what_is_not_an_instrument_and_the_other_spelling_of_one_the_engine_trades() {
    let facts = Table::eth();
    for (bad, word) in [
        ("", "is not a symbol"),
        ("  ", "is not a symbol"),
        ("GBP USD", "is not a symbol"),
        ("A\"}", "is not a symbol"),
        ("GBP", "carries no row"),
        ("GBP-USD", "carries no row"),
        ("GBP_USD", "carries no row"),
        ("GBP_USD_X", "carries no row"),
        ("_USD", "carries no row"),
        ("GBP_", "carries no row"),
        ("GBPUS1", "carries no row"),
        ("GBP/USD", "carries no row"),
    ] {
        let why = refused(plan_submit_symbol(
            &submit("oanda", bad, None),
            &[engine("oanda", "EURUSD")],
            Some(&facts),
            true,
        ));
        assert!(why.contains(word), "{bad:?}: {why}");
        assert!(why.contains("REFUSED"), "{bad:?}: {why}");
    }
    assert!(facts.asked().is_empty(), "a refused spelling never looks anything up");

    let leg = vike_execution::VenueBlock {
        extra_symbols: vec!["AUDUSD".into()].into(),
        ..engine("oanda", "EURUSD")
    };
    assert_eq!(
        plan_submit_symbol(
            &submit("oanda", "eurusd", None),
            &[engine("oanda", "EURUSD")],
            Some(&facts),
            true
        ),
        SymbolPlan::Place { symbol: "EURUSD".into(), admit: None, wait: None },
        "the engine's own instrument, in its own spelling"
    );
    let plan = plan_submit_symbol(&submit("oanda", "audusd", None), &[leg], Some(&facts), true);
    assert!(
        matches!(&plan, SymbolPlan::Place { symbol, admit: None, .. } if symbol == "AUDUSD"),
        "a declared leg is traded already: {plan:?}"
    );
    let why = refused(plan_submit_symbol(
        &submit("oanda", "EUR_USD", None),
        &[engine("oanda", "EURUSD")],
        Some(&facts),
        true,
    ));
    assert!(why.contains("carries no row") && why.contains("REFUSED"), "{why}");
    assert!(facts.asked().is_empty(), "no lookup, no slot spent");
}

// The `PerOrderUnsafe` rule (a foreign symbol refused with the row's reason, on any tier and for any order)
// has no roster venue since fxcm's price lane (`PER_ORDER_UNSAFE` is empty), so its test went with the last
// row; the rule's code stays for `just new-venue`'s classification hint, like `MountedOnly`'s.

/// The mounted symbol typed in another case is the same symbol: placed on the canonical spelling,
/// with nothing to admit.
#[test]
fn the_mounted_symbol_in_another_case_is_placed_without_an_admission() {
    let (symbol, admit) = placed(plan_submit_symbol(
        &submit("bybit", "btcusdt", None),
        &[engine("bybit", "BTCUSDT")],
        None,
        true,
    ));
    assert_eq!((symbol.as_str(), admit), ("BTCUSDT", None));
}

/// Only what is certain is refused, and only a Submit: an engine that did not say what it trades, no
/// engine at all, another venue's roster and another verb are not this gate's.
#[test]
fn it_judges_only_a_submit_against_a_published_engine() {
    let ok = submit("bybit", "ETHUSDT", None);
    let facts = Table::eth();
    for roster in [
        vec![engine("bybit", "")],
        vec![],
        vec![engine("okx", "BTC-USDT-SWAP")],
        vec![engine("bybit#ALT", "BTCUSDT")],
    ] {
        assert_eq!(
            plan_submit_symbol(&ok, &roster, Some(&facts), true),
            SymbolPlan::Pass,
            "{roster:?}"
        );
    }
    let roster = [engine("bybit", "BTCUSDT")];
    for cmd in [
        CommandWire::Cancel("c-1".into()),
        CommandWire::Flatten { venue: "bybit".into(), symbol: "ETHUSDT".into(), account: None },
        CommandWire::MassCancel {
            venue: Some("bybit".into()),
            symbol: Some("ETHUSDT".into()),
            account: None,
        },
    ] {
        assert_eq!(
            plan_submit_symbol(&cmd, &roster, Some(&facts), true),
            SymbolPlan::Pass,
            "{cmd:?}"
        );
    }
    assert!(facts.asked().is_empty());
}

/// Each way an `Admits` venue still says no, and the cause it names.
#[test]
fn every_refusal_names_its_cause() {
    let facts = Table::eth();
    let on = |venue: &str, mounted: &str, symbol: &str| {
        refused(plan_submit_symbol(
            &submit(venue, symbol, None),
            &[engine(venue, mounted)],
            Some(&facts),
            true,
        ))
    };
    // A name no kept row carries: the list's own words.
    let why = on("bybit", "BTCUSDT", "NOSUCHUSDT");
    assert!(
        why.contains("`NOSUCHUSDT` is no user name") && why.contains("carries no row"),
        "{why}"
    );
    // A listed symbol the venue's lookup does not answer: the lookup's own words.
    let why = on("bybit", "BTCUSDT", "SOLUSDT");
    assert!(why.contains("cannot admit `SOLUSDT`") && why.contains("no instrument"), "{why}");
    // A grid without a tick, or without a lot: named, never dressed as resolved.
    let why = on("bybit", "BTCUSDT", "XRPUSDT.P");
    assert!(why.contains("publishes no tick size for"), "{why}");
    let why = on("bybit", "BTCUSDT", "DOGEUSDT.P");
    assert!(why.contains("publishes no lot size for"), "{why}");
    // The other lane of a one-lane engine, both ways, naming the lane.
    let why = on("binance", "BTCUSDT", "ETHUSDT.P");
    assert!(why.contains("perp symbol") && why.contains("spot lane"), "{why}");
    let why = on("aster", "BTCUSDT.P", "ETHUSDT");
    assert!(why.contains("spot symbol") && why.contains("perp lane"), "{why}");
    // Not a symbol at all (it would reach a signed query string), or a name no kept row carries.
    for (bad, word) in [
        ("ETH USDT", "is not a symbol"),
        ("ETH&x=1", "is not a symbol"),
        ("", "is not a symbol"),
        ("  ", "is not a symbol"),
        ("ETH/USDT", "carries no row"),
        (".P", "carries no row"),
        ("ETH-USDT", "carries no row"),
    ] {
        let why = on("bybit", "BTCUSDT", bad);
        assert!(why.contains(word), "{bad:?}: {why}");
    }
    // A paper engine is one book; a block that names no tier is never wider than the old gate.
    for (tier, word) in [(Some(AccountTier::Paper), "paper account"), (None, "does not say")] {
        let block = vike_execution::VenueBlock { tier, ..engine("bybit", "BTCUSDT") };
        let why = refused(plan_submit_symbol(
            &submit("bybit", "ETHUSDT", None),
            &[block],
            Some(&facts),
            true,
        ));
        assert!(why.contains(word) && why.contains("REFUSED"), "{tier:?}: {why}");
    }
    // A surface with no source cannot admit.
    let why = refused(plan_submit_symbol(
        &submit("bybit", "ETHUSDT", None),
        &[engine("bybit", "BTCUSDT")],
        None,
        true,
    ));
    assert!(why.contains("cannot look up a symbol's facts"), "{why}");
    // The 17th extra symbol.
    let full = vike_execution::VenueBlock {
        extra_symbols: (0..vike_execution::MAX_EXTRA_SYMBOLS)
            .map(|i| format!("S{i}USDT"))
            .collect(),
        ..engine("bybit", "BTCUSDT")
    };
    let why =
        refused(plan_submit_symbol(&submit("bybit", "ETHUSDT", None), &[full], Some(&facts), true));
    assert!(why.contains("at most 16 symbols"), "{why}");
}
