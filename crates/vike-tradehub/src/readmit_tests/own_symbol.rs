//! the engine's OWN symbol, held (decision 0197)

use super::*;

/// [`restored`] at `tier`: the journal's engine holds a live order in its own `BTCUSDT` and one in `ETHUSDT`.
fn restored_at(tier: Option<AccountTier>) -> vike_execution::EngineSnapshot {
    let mut snap = restored();
    snap.tier = tier;
    snap
}

/// **A restored default engine that holds an order in its OWN symbol is a boot target for the lane keeper**, at
/// the `demo` and the `live` tier, and [`targets`] still does not list the symbol (the re-admission pass has
/// nothing to say about the engine's own symbol).
#[test]
fn a_restored_hold_in_the_engines_own_symbol_is_an_own_hold_target() {
    for tier in [AccountTier::Demo, AccountTier::Live] {
        let snap = restored_at(Some(tier));
        assert_eq!(own_hold_targets(std::slice::from_ref(&snap)), vec![own("bybit", "BTCUSDT")]);
        assert_eq!(
            targets(&[snap]),
            vec![target("bybit", "ETHUSDT")],
            "the pass skips the own symbol"
        );
    }
}

/// **A restored LABELLED engine that holds something in its own symbol is a boot target too** (decision 0198), with
/// its own route key: `hyperliquid#LIVE`'s hold is not the default engine's. The tier rule is the same.
#[test]
fn a_restored_hold_of_a_labelled_engine_is_an_own_hold_target_under_its_route_key() {
    for tier in [AccountTier::Demo, AccountTier::Live] {
        let mut labelled = restored_at(Some(tier));
        labelled.route_key = Some(vike_execution::testing::account_key("bybit#ALT"));
        assert_eq!(
            own_hold_targets(std::slice::from_ref(&labelled)),
            vec![own("bybit#ALT", "BTCUSDT")]
        );
        labelled.tier = Some(AccountTier::Paper);
        assert!(own_hold_targets(&[labelled]).is_empty(), "paper");
    }
    // The default engine and the labelled one of one venue are two targets, one lane (the registry dedupes it).
    let default = restored_at(Some(AccountTier::Live));
    let mut labelled = restored_at(Some(AccountTier::Live));
    labelled.route_key = Some(vike_execution::testing::account_key("bybit#ALT"));
    assert_eq!(
        own_hold_targets(&[default, labelled]),
        vec![own("bybit", "BTCUSDT"), own("bybit#ALT", "BTCUSDT")]
    );
}

/// Nothing held in the own symbol, or an engine that cannot be priced, wants no boot lane: a flat engine,
/// an order in a FOREIGN symbol only, a `paper` engine, a snapshot that states no tier and a stopped engine's
/// tombstone.
#[test]
fn nothing_held_in_the_own_symbol_wants_no_boot_lane() {
    let mut flat = restored_at(Some(AccountTier::Demo));
    flat.registry.clear();
    flat.account.positions.clear();
    assert!(own_hold_targets(&[flat]).is_empty(), "flat");

    let mut foreign_only = restored_at(Some(AccountTier::Demo));
    foreign_only.registry.retain(|(_, order)| order.request.symbol != "BTCUSDT");
    assert!(!foreign_only.registry.is_empty(), "the fixture still holds the foreign order");
    assert!(
        own_hold_targets(&[foreign_only]).is_empty(),
        "a foreign symbol is the pass's, not this"
    );

    let mut ended = restored_at(Some(AccountTier::Demo));
    for (_, order) in &mut ended.registry {
        order.status = vike_model::OrderStatus::Canceled;
    }
    assert!(own_hold_targets(&[ended]).is_empty(), "a terminal order holds nothing");

    assert!(own_hold_targets(&[restored_at(Some(AccountTier::Paper))]).is_empty(), "paper");
    assert!(own_hold_targets(&[restored_at(None)]).is_empty(), "no tier stated");
    let mut tombstone = restored_at(Some(AccountTier::Demo));
    (tombstone.route_key, tombstone.stand_in) =
        (Some(vike_execution::testing::account_key("bybit")), true);
    assert!(own_hold_targets(&[tombstone]).is_empty(), "a stopped engine's tombstone");
}

/// **The published snapshot's view**: a `demo`/`live` engine, default or labelled (decision 0198), and a `paper` one
/// (its own symbol's quote lane prices it on every venue: the owner, 2026-11-16), is wanted while it holds a non-flat
/// position or a LIVE order in its own symbol, and not otherwise - flat, a position only in another symbol, an ended
/// order, another account's order, an engine with no symbol.
#[test]
fn the_published_engines_that_hold_something_in_their_own_symbol_are_wanted() {
    use vike_model::OrderStatus::{Accepted, Canceled};
    let demo = Some(AccountTier::Demo);
    let blocks = vec![
        block("bybit", "BTCUSDT", demo, vec![position("BTCUSDT", 0.5)]),
        block("okx", "BTC-USDT-SWAP", Some(AccountTier::Live), vec![]),
        block("binance", "BTCUSDT", demo, vec![position("ETHUSDT", 2.0), position("BTCUSDT", 0.0)]),
        block("oanda", "EURUSD", Some(AccountTier::Paper), vec![position("EURUSD", 1.0)]),
        block("bybit#ALT", "BTCUSDT", demo, vec![position("BTCUSDT", 1.0)]),
        block("ig", "", demo, vec![position("X", 1.0)]),
        block("hyperliquid#LIVE", "BTC", Some(AccountTier::Live), vec![]),
        block("bybit#FLAT", "BTCUSDT", demo, vec![position("ETHUSDT", 1.0)]),
        block(
            "okx#PAPER",
            "BTC-USDT-SWAP",
            Some(AccountTier::Paper),
            vec![position("BTC-USDT-SWAP", 1.0)],
        ),
    ];
    let mut orders = vec![order(None, "BTC-USDT-SWAP", Accepted)];
    orders[0].venue = Venue::Okx.into();
    let mut resting = order(Some("LIVE"), "BTC", Accepted);
    resting.venue = Venue::Hyperliquid.into();
    orders.push(resting);
    assert_eq!(
        own_symbol_holds(
            &blocks,
            &orders.into_iter().map(std::sync::Arc::new).collect::<Vec<_>>(),
            WEDNESDAY_NOON
        ),
        vec![
            own("bybit", "BTCUSDT"),
            own("okx", "BTC-USDT-SWAP"),
            own("oanda", "EURUSD"),
            own("bybit#ALT", "BTCUSDT"),
            own("hyperliquid#LIVE", "BTC"),
            own("okx#PAPER", "BTC-USDT-SWAP"),
        ],
        "a position in the own symbol, and a live order in it (a labelled engine's order is read by its own \
         account); every other row holds nothing wanted"
    );

    // An ended order and another account's order do not count.
    let mut ended = order(None, "BTCUSDT", Canceled);
    ended.venue = Venue::Binance.into();
    let mut other_account = order(Some("ALT"), "BTCUSDT", Accepted);
    other_account.venue = Venue::Binance.into();
    assert!(
        own_symbol_holds(
            &blocks[2..3],
            &[ended, other_account].map(std::sync::Arc::new),
            WEDNESDAY_NOON
        )
        .is_empty()
    );

    // Only the NEWEST block of a route key speaks: a restarted account's old block is history.
    let restarted = vec![
        block("bybit", "BTCUSDT", demo, vec![position("BTCUSDT", 9.0)]),
        block("bybit", "BTCUSDT", demo, vec![]),
    ];
    assert!(own_symbol_holds(&restarted, &[], WEDNESDAY_NOON).is_empty());
}

/// **A PAPER engine holds its own symbol's lane like a demo engine** (the owner's rulings of 2026-11-16: dukascopy, fxcm
/// and ibkr through the demo login, every other venue through its own feed), and one of a venue priced through its
/// demo login is listed for the paper fold flat or not ([`paper_quote_engines`]); only the newest block speaks.
#[test]
fn a_paper_engine_priced_through_its_demo_login_holds_its_lane_and_is_listed_for_the_fold() {
    let paper = Some(AccountTier::Paper);
    let blocks = vec![
        block("dukascopy#P", "EURUSD", paper, vec![position("EURUSD", 1_000.0)]),
        block("fxcm#P", "EURUSD", paper, vec![]),
        block("ibkr", "AAPL.SMART.USD", paper, vec![position("AAPL.SMART.USD", 5.0)]),
        block("oanda", "EURUSD", paper, vec![position("EURUSD", 1.0)]),
        block("fxcm", "EURUSD", Some(AccountTier::Demo), vec![]),
        block("dukascopy#OLD", "EURUSD", paper, vec![]),
        block("dukascopy#OLD", "GBPUSD", Some(AccountTier::Demo), vec![]),
    ];
    assert_eq!(
        own_symbol_holds(&blocks, &[], WEDNESDAY_NOON),
        vec![own("dukascopy#P", "EURUSD"), own("ibkr", "AAPL.SMART.USD"), own("oanda", "EURUSD")],
        "every paper engine that holds something, oanda's through its own feed"
    );
    assert_eq!(
        paper_quote_engines(&blocks),
        vec![own("dukascopy#P", "EURUSD"), own("fxcm#P", "EURUSD"), own("ibkr", "AAPL.SMART.USD")],
        "every paper engine of dukascopy, fxcm and ibkr, flat or not, by its newest block"
    );
}

/// **While its market is closed a paper engine holds no lane** (the lane keeper's view): a paper account of an FX-week
/// venue drops out on a Saturday and is back on the Wednesday, with no restart; a paper engine of a venue with no
/// weekly close and every `demo`/`live` engine are untouched by the clock.
#[test]
fn a_paper_engine_holds_no_lane_while_its_market_is_closed() {
    let paper = Some(AccountTier::Paper);
    let blocks = vec![
        block("ig#PAPER", "EURUSD", paper, vec![position("EURUSD", 1.0)]),
        block("dukascopy#P", "EURUSD", paper, vec![position("EURUSD", 1_000.0)]),
        block("oanda", "EURUSD", Some(AccountTier::Demo), vec![position("EURUSD", 1.0)]),
        block("bybit#P", "BTCUSDT", paper, vec![position("BTCUSDT", 1.0)]),
    ];
    assert_eq!(
        own_symbol_holds(&blocks, &[], SATURDAY_NOON),
        vec![own("oanda", "EURUSD"), own("bybit#P", "BTCUSDT")]
    );
    assert_eq!(own_symbol_holds(&blocks, &[], WEDNESDAY_NOON).len(), 4, "the open holds them all");
}

/// `block` whose own `symbol` is listed INVERSE, as the publish carries a coin ledger's grid (decision 0258).
fn coin_ledger(
    route_key: &str,
    symbol: &str,
    tier: Option<AccountTier>,
) -> vike_execution::VenueBlock {
    let grid =
        indexmap::IndexMap::from([(symbol.to_string(), vike_model::ContractValue::inverse(1.0))]);
    vike_execution::VenueBlock {
        contract_values: std::sync::Arc::new(grid),
        ..block(route_key, symbol, tier, vec![])
    }
}

/// **A COIN LEDGER wants its own symbol's lane flat or not** (0198's amendment of 2026-11-09: its money is valued at
/// that price, measured on the CI box's `bybit#INV`, whose balance read 0): a flat `demo`/`live` engine MOUNTED on an
/// inverse contract is wanted, labelled or default. A flat LINEAR engine, labelled or default, is not (0197 as it
/// was), nor a linear engine whose grid lists an inverse symbol it does not trade. A `paper` coin ledger is wanted too
/// (its own symbol's quote lane prices it on every venue: the owner, 2026-11-16).
#[test]
fn a_flat_coin_ledger_wants_its_own_symbols_lane_and_a_flat_linear_engine_does_not() {
    let demo = Some(AccountTier::Demo);
    let mut lists_an_inverse = block("okx#ALT", "BTC-USDT-SWAP", demo, vec![]);
    lists_an_inverse.contract_values = coin_ledger("okx", "BTC-USD-SWAP", demo).contract_values;
    let blocks = vec![
        coin_ledger("bybit#INV", "BTCUSD", demo),
        coin_ledger("deribit", "BTC-PERPETUAL", Some(AccountTier::Live)),
        block("bybit#DEMO", "BTCUSDT", demo, vec![position("BTCUSDT", 0.0)]),
        block("bybit", "BTCUSDT", demo, vec![]),
        coin_ledger("okx#PAPER", "BTC-USD-SWAP", Some(AccountTier::Paper)),
        lists_an_inverse,
    ];
    assert_eq!(
        own_symbol_holds(&blocks, &[], WEDNESDAY_NOON),
        vec![
            own("bybit#INV", "BTCUSD"),
            own("deribit", "BTC-PERPETUAL"),
            own("okx#PAPER", "BTC-USD-SWAP")
        ],
        "the three flat coin ledgers, and no flat linear engine"
    );
}
