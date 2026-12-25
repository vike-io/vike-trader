//! The engine's own symbols: passed untouched, and asking for their price lane.

use super::*;

/// **What must keep working, byte for byte**: the engine's own symbol (and a declared leg) passes
/// untouched with no lookup and no extra command; a per-order venue is not this gate's.
#[test]
fn the_engines_own_symbols_pass_untouched_and_ask_for_nothing() {
    let facts = Table::eth();
    for venue in ADMITS {
        let (mounted, other) = match venue {
            "aster" => ("BTCUSDT.P", "ETHUSDT"),
            "okx" => ("BTC-USDT-SWAP", "ETH-USDT-SWAP"),
            "deribit" => ("BTC-PERPETUAL", "ETH-PERPETUAL"),
            "alpaca" => ("AAPL", "MSFT"),
            "ctrader" | "oanda" | "dukascopy" | "fxcm" => ("EURUSD", "GBPUSD"),
            "ig" => ("CS.D.EURUSD.MINI.IP", "CS.D.GBPUSD.MINI.IP"),
            "ibkr" => ("AAPL.SMART.USD", "MSFT.SMART.USD"),
            _ => ("BTCUSDT", "ETHUSDT"),
        };
        let leg = vike_execution::VenueBlock {
            extra_symbols: vec![other.into()].into(),
            ..engine(venue, mounted)
        };
        assert_eq!(
            plan_submit_symbol(
                &submit(venue, mounted, None),
                std::slice::from_ref(&leg),
                Some(&facts),
                true
            ),
            SymbolPlan::Pass,
            "{venue}: the mounted symbol"
        );
        // A declared leg is traded already: no admission, no lookup, no price wait.
        assert_eq!(
            plan_submit_symbol(
                &submit(venue, other, None),
                std::slice::from_ref(&leg),
                Some(&facts),
                true
            ),
            SymbolPlan::Place { symbol: other.into(), admit: None, wait: None },
            "{venue}: a declared leg"
        );
    }
    assert!(facts.asked().is_empty(), "no lookup for a symbol the engine already trades");
    for venue in PER_ORDER {
        assert_eq!(
            plan_submit_symbol(
                &submit(venue, "ANYTHING", None),
                &[engine(venue, "OTHER")],
                Some(&facts),
                true
            ),
            SymbolPlan::Pass,
            "{venue}: its adapter reads the order's symbol (a priced order on a real account)"
        );
    }
}

/// **An order on the engine's OWN symbol asks the source to hold its price lane** (decision 0197): on every `Admits`
/// venue, for a `demo` and a `live` engine, the source is asked once per order and the plan asks no quote. A limit
/// order's plan is still `Pass`, whatever the quote; nothing is refused when the lane cannot be had. An OPENING
/// market order owes a wait for its first price (`no_trading_without_a_price` below has the rest).
#[test]
fn an_order_on_the_engines_own_symbol_asks_for_its_lane_and_nothing_else_changes() {
    for venue in ADMITS {
        let mounted = match venue {
            "aster" => "BTCUSDT.P",
            "okx" => "BTC-USDT-SWAP",
            "deribit" => "BTC-PERPETUAL",
            "alpaca" => "AAPL",
            "ctrader" | "oanda" | "dukascopy" | "fxcm" => "EURUSD",
            "ig" => "CS.D.EURUSD.MINI.IP",
            "ibkr" => "AAPL.SMART.USD",
            _ => "BTCUSDT",
        };
        for tier in [AccountTier::Demo, AccountTier::Live] {
            for price in [Price::Ready, Price::Pending, Price::Failing] {
                let facts = Table::eth().with_price(price);
                let block =
                    vike_execution::VenueBlock { tier: Some(tier), ..engine(venue, mounted) };
                assert_eq!(
                    plan_submit_symbol(
                        &submit(venue, mounted, None),
                        std::slice::from_ref(&block),
                        Some(&facts),
                        true
                    ),
                    SymbolPlan::Pass,
                    "{venue} {tier:?}: a limit order's plan is as it was whatever the quote"
                );
                assert_eq!(
                    plan_submit_symbol(
                        &market(venue, mounted, false),
                        std::slice::from_ref(&block),
                        Some(&facts),
                        true
                    ),
                    SymbolPlan::Place {
                        symbol: mounted.into(),
                        admit: None,
                        wait: Some(PriceWait {
                            route_key: vike_execution::testing::account_key(venue)
                        }),
                    },
                    "{venue} {tier:?}: an opening market order waits for its first price"
                );
                assert_eq!(
                    facts.holds(),
                    [format!("{venue}/{mounted}"), format!("{venue}/{mounted}")],
                    "{venue} {tier:?}: the source is asked to hold the lane, once per order"
                );
                assert!(facts.events().is_empty(), "{venue}: no quote is asked and none awaited");
                assert!(facts.asked().is_empty(), "{venue}: no lookup either");
            }
        }
    }
}

/// **A LABELLED account's order on its own symbol asks for the lane under ITS route key** (decision 0198), `demo`
/// or `live`, and the plan is still `Pass` with no quote asked: the account the order names, not the venue's
/// default engine, is the one that holds the lane.
#[test]
fn a_labelled_engines_order_on_its_own_symbol_asks_for_the_lane_under_its_own_route_key() {
    for tier in [AccountTier::Demo, AccountTier::Live] {
        let facts = Table::eth().with_price(Price::Failing);
        let roster = [
            vike_execution::VenueBlock { tier: Some(tier), ..engine("hyperliquid#LIVE", "BTC") },
            engine("hyperliquid", "BTC"),
        ];
        assert_eq!(
            plan_submit_symbol(
                &submit("hyperliquid", "BTC", Some("LIVE")),
                &roster,
                Some(&facts),
                true
            ),
            SymbolPlan::Pass,
            "{tier:?}: the plan is as it was"
        );
        assert_eq!(
            facts.holds(),
            ["hyperliquid#LIVE/BTC".to_string()],
            "{tier:?}: its own route key"
        );
        assert!(
            facts.events().is_empty() && facts.asked().is_empty(),
            "{tier:?}: nothing else asked"
        );
    }
}

/// **Only a committing surface asks**: a Preview reads and subscribes nothing, an engine that states no tier or names no
/// symbol has nothing to hold, a surface with no source asks nobody, and a DECLARED leg or a foreign symbol is the old
/// price rule's, not this one. A `paper` engine holds its own lane like a demo one (the owner, 2026-11-16).
#[test]
fn only_a_committing_surface_for_a_real_engine_asks_for_the_own_lane() {
    let facts = Table::eth();
    let demo = engine("bybit", "BTCUSDT");
    let own = submit("bybit", "BTCUSDT", None);
    assert_eq!(
        plan_submit_symbol(&own, std::slice::from_ref(&demo), Some(&facts), false),
        SymbolPlan::Pass
    );
    assert!(facts.holds().is_empty(), "a Preview subscribes nothing");

    let paper =
        vike_execution::VenueBlock { tier: Some(AccountTier::Paper), ..engine("bybit", "BTCUSDT") };
    assert_eq!(plan_submit_symbol(&own, &[paper], Some(&facts), true), SymbolPlan::Pass);
    assert_eq!(facts.holds().len(), 1, "a paper engine holds its own lane");
    let unknown = vike_execution::VenueBlock { tier: None, ..engine("bybit", "BTCUSDT") };
    assert_eq!(plan_submit_symbol(&own, &[unknown], Some(&facts), true), SymbolPlan::Pass);
    let unmounted = engine("bybit", "");
    assert_eq!(plan_submit_symbol(&own, &[unmounted], Some(&facts), true), SymbolPlan::Pass);
    assert_eq!(
        plan_submit_symbol(&own, &[demo], None, true),
        SymbolPlan::Pass,
        "no source, no ask"
    );
    assert_eq!(facts.holds().len(), 1, "no tier, no symbol: nobody else is asked");

    // A foreign symbol is admitted and priced by the old rule; it holds no OWN lane.
    let foreign = submit("bybit", "ETHUSDT", None);
    let block = engine("bybit", "BTCUSDT");
    let _ = plan_submit_symbol(&foreign, &[block], Some(&facts), true);
    assert_eq!(facts.holds().len(), 1, "the engine's own symbol only");
}

/// **A limit order on the engine's own symbol is accepted with no quote at all, end to end** (a market the
/// venue keeps closed still takes a resting limit order), through the ONE acceptance path into a real core: it
/// reaches the venue client, the source is asked to hold the lane, and no price was asked or awaited.
#[test]
fn a_limit_order_on_the_own_symbol_is_accepted_with_no_quote_and_asks_for_the_lane() {
    let facts = Table::eth().with_price(Price::Failing);
    let mut node = Node::start("bybit", "BTCUSDT", AccountTier::Demo);
    let order_client_id = node
        .send(limit("own-limit", "bybit", "BTCUSDT", 0.01, 60_000.0), Some(&facts))
        .expect("a limit order on the engine's own symbol is accepted without a quote");
    assert_eq!(order_client_id, "own-limit");
    node.venue_saw(&order_client_id);
    assert_eq!(facts.holds(), ["bybit/BTCUSDT".to_string()]);
    assert!(facts.events().is_empty(), "no price was asked, nothing awaited");
    node.core.shutdown_and_join();
}
