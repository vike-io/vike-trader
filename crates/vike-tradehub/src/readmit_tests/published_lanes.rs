//! The lanes the published mounts and engines hold: tick and bar lanes, held orders, the reaper's and the rate timer's reads.

use super::*;
use vike_marketdata::interval::BarInterval;

fn a_mount(venue: &str, symbol: &str) -> vike_execution::MountView {
    vike_execution::MountView {
        kind: vike_execution::MountViewKind::Mount,
        mount_id: vike_model::MountId::new(&format!("{venue}__{symbol}__1m")),
        venue: vike_model::Venue::from_word(venue),
        symbol: symbol.into(),
        interval: BarInterval::from_word("1m"),
        ready: true,
        position: 0.0,
        realized_pnl: 0.0,
        unrealized_pnl: 0.0,
        notional: 0.0,
        budget: None,
        latched: false,
        stopped: None,
        params: None,
        currency: Default::default(),
        legs: None,
    }
}

/// **A mount's engine is wanted for its price lane for as long as the mount is published** (decision 0245): a
/// runtime mount starts no feed of its own, so the lane keeper holds the tick lane of the engine it trades on,
/// flat or not. The engine is found by the mount's venue and the engine's OWN symbol, at the `demo` or `live`
/// tier, newest block of a route key only, every account of the venue on that symbol; the residual row is no
/// mount, a symbol no engine was started on is the door's, and a mount that is gone wants nothing.
#[test]
fn a_published_mounts_engine_is_wanted_for_its_tick_lane() {
    let demo = Some(AccountTier::Demo);
    let blocks = vec![
        block("bybit", "BTCUSDT", demo, vec![]),
        block("bybit#ALT", "BTCUSDT", Some(AccountTier::Live), vec![]),
        block("bybit#OLD", "BTCUSDT", demo, vec![]),
        block("bybit#OLD", "BTCUSDT", Some(AccountTier::Paper), vec![]),
        block("okx", "BTC-USDT-SWAP", demo, vec![]),
        block("oanda", "EURUSD", Some(AccountTier::Paper), vec![]),
        block("ig", "", demo, vec![]),
    ];
    let mut residual = a_mount("", "");
    residual.kind = vike_execution::MountViewKind::Residual;
    let mounts = vec![
        a_mount("bybit", "BTCUSDT"),
        a_mount("bybit", "BTCUSDT"),
        a_mount("okx", "ETH-USDT-SWAP"),
        a_mount("oanda", "EURUSD"),
        a_mount("ig", "CS.D.EURUSD.MINI.IP"),
        residual,
    ];
    assert_eq!(
        mount_lane_holds(&mounts, &blocks),
        vec![own("bybit", "BTCUSDT"), own("bybit#ALT", "BTCUSDT")],
        "both accounts of bybit on BTCUSDT, once each; the stale block of an engine that restarted as paper, a \
         symbol no engine was started on, a paper engine and the residual row want nothing"
    );
    assert!(mount_lane_holds(&[], &blocks).is_empty(), "no mount: nothing wanted");
}

/// An order HELD until its release, whose price condition reads `symbol` on `venue` (`None`: the order's own venue).
fn held_on(
    order_client_id: &str,
    symbol: &str,
    venue: Option<&str>,
) -> vike_execution::OrderHeldView {
    vike_execution::OrderHeldView {
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        venue: vike_model::Venue::Ibkr.into(),
        symbol: "AAPL.SMART.USD".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(190.0),
        trigger_price: None,
        parent_order_id: None,
        account: None,
        release: Some(vike_model::OrderRelease {
            at: 4_097_217_600_000,
            price: Some(vike_model::OrderReleasePrice {
                symbol: symbol.into(),
                level: 100_000.0,
                side: vike_model::OrderReleasePriceSide::Above,
                venue: venue.map(|w| vike_model::Venue::from_word(w).expect("a roster venue")),
            }),
        }),
        waiting_says: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        display_quantity: None,
        reduce_only: false,
        mount: None,
    }
}

/// **A held order whose release reads ANOTHER venue's price holds that venue's lane** (decision 0267's 2.13): on the
/// newest block of that venue at the `demo` or `live` tier that trades the symbol, the default account first, once
/// per engine and symbol. A condition on the order's own venue, a symbol only a `paper` engine trades, a symbol no
/// engine of the venue trades and a venue no engine runs want nothing; with the order gone the keeper's `HOLD_GRACE`
/// gives the lane back (nothing here wants it).
#[test]
fn a_held_order_read_on_another_venue_holds_that_venues_price_lane() {
    let demo = Some(AccountTier::Demo);
    let blocks = vec![
        block("ibkr", "AAPL.SMART.USD", demo, vec![]),
        block("binance#ALT", "BTCUSDT", demo, vec![]),
        block("binance", "BTCUSDT", Some(AccountTier::Live), vec![]),
        block("bybit", "ETHUSDT", Some(AccountTier::Paper), vec![]),
        block("okx", "BTC-USDT-SWAP", demo, vec![]),
    ];
    let held = vec![
        held_on("h-1", "BTCUSDT", Some("binance")),
        held_on("h-2", "BTCUSDT", Some("binance")),
        held_on("h-3", "AAPL.SMART.USD", None),
        held_on("h-4", "ETHUSDT", Some("bybit")),
        held_on("h-5", "ETH-USDT-SWAP", Some("okx")),
        held_on("h-6", "SOL", Some("hyperliquid")),
    ];
    assert_eq!(
        release_price_holds(&held, &blocks),
        vec![own("binance", "BTCUSDT")],
        "binance's default engine (the labelled one trades it too), once for both orders; the own-venue condition, \
         the paper engine, the symbol okx does not trade and the venue no engine runs want nothing"
    );
    let labelled = [block("binance#ALT", "BTCUSDT", demo, vec![])];
    assert_eq!(release_price_holds(&held[..1], &labelled), vec![own("binance#ALT", "BTCUSDT")]);
    // Only the NEWEST block of a route key speaks: an account that restarted as paper holds no lane.
    let restarted = [
        block("binance", "BTCUSDT", demo, vec![]),
        block("binance", "BTCUSDT", Some(AccountTier::Paper), vec![]),
    ];
    assert!(release_price_holds(&held, &restarted).is_empty());
    assert!(release_price_holds(&[], &blocks).is_empty(), "no held order: nothing wanted");
}

/// **Only a mount on a LABELLED account wants the tap's mount mark** (decision 0245): a mount on a venue's default
/// engine is priced by the quote the core routes to it, one on `bybit#ALT` is not, boot or runtime alike. The pair
/// is the venue and the symbol, once; a `paper` labelled engine and a symbol no engine was started on want none.
#[test]
fn only_a_mount_on_a_labelled_account_wants_the_mount_mark() {
    let demo = Some(AccountTier::Demo);
    let blocks = vec![
        block("bybit", "BTCUSDT", demo, vec![]),
        block("bybit#ALT", "BTCUSDT", demo, vec![]),
        block("oanda#B", "EURUSD", demo, vec![]),
        block("oanda#C", "EURUSD", demo, vec![]),
        block("ig#P", "CS.D.EURUSD.MINI.IP", Some(AccountTier::Paper), vec![]),
        block("okx", "BTC-USDT-SWAP", demo, vec![]),
    ];
    let mounts = vec![
        a_mount("bybit", "BTCUSDT"),
        a_mount("oanda", "EURUSD"),
        a_mount("ig", "CS.D.EURUSD.MINI.IP"),
        a_mount("okx", "BTC-USDT-SWAP"),
        a_mount("okx", "ETH-USDT-SWAP"),
    ];
    assert_eq!(
        mount_mark_pairs(&mounts, &blocks),
        HashSet::from([
            (vike_model::Venue::Bybit, vike_marketdata::Symbol::new("BTCUSDT")),
            (vike_model::Venue::Oanda, vike_marketdata::Symbol::new("EURUSD")),
        ]),
        "the labelled engines of bybit and oanda (two accounts of oanda: one pair); the default engines, the \
         paper engine and the unstarted symbol want none"
    );
    assert!(mount_mark_pairs(&[], &blocks).is_empty());
}

/// **A mount's declared legs are wanted for their tick lanes and bar series as its own symbol is** (one broker
/// plan, step 12): each leg on the newest `demo`/`live` engine of its venue that TRADES it (the node admits a
/// declared leg), after the mount's own; a leg no engine trades is the door's, and a mount that declares none
/// wants exactly what it always did. Its bar series ride the mount's interval, so a runtime mount's legs are heard.
#[test]
fn a_published_mounts_declared_legs_are_wanted_for_their_lanes() {
    let demo = Some(AccountTier::Demo);
    let mut trades_the_leg = block("bybit", "BTCUSDT", demo, vec![]);
    trades_the_leg.extra_symbols = vec!["ETHUSDT".to_string()].into();
    let blocks = vec![trades_the_leg, block("okx", "BTC-USDT-SWAP", demo, vec![])];
    let mut pair = a_mount("bybit", "BTCUSDT");
    let legs = [("bybit", "ETHUSDT"), ("bybit", "SOLUSDT"), ("okx", "BTC-USDT-SWAP")];
    pair.legs = Some(legs.map(|(v, s)| (v.to_string(), s.to_string())).to_vec().into());
    assert_eq!(
        mount_lane_holds(std::slice::from_ref(&pair), &blocks),
        vec![own("bybit", "BTCUSDT"), own("bybit", "ETHUSDT"), own("okx", "BTC-USDT-SWAP")],
        "the own symbol, then each leg its engine trades (a cross-venue leg on its venue); SOLUSDT is traded \
         by no engine"
    );
    assert_eq!(
        mount_lane_holds(&[a_mount("bybit", "BTCUSDT")], &blocks),
        vec![own("bybit", "BTCUSDT")],
        "a mount with no leg wants its own symbol alone, admitted symbols or not"
    );
    let series = |v: &str, s: &str| vike_model::SeriesKey::from_words(v, s, "1m").unwrap();
    assert_eq!(
        mount_bar_series(&[pair]),
        vec![
            series("bybit", "BTCUSDT"),
            series("bybit", "ETHUSDT"),
            series("bybit", "SOLUSDT"),
            series("okx", "BTC-USDT-SWAP")
        ]
    );
}

/// **Every live mount names one bar series, once** (decision 0245): two mounts on one series are one entry, an
/// interval is part of the series, and the residual row (no symbol, no interval) is no series.
#[test]
fn every_published_mount_names_one_bar_series_once() {
    let mut other_interval = a_mount("bybit", "BTCUSDT");
    other_interval.interval = BarInterval::from_word("5m");
    let mut residual = a_mount("", "");
    residual.kind = vike_execution::MountViewKind::Residual;
    residual.interval = None;
    let mounts = vec![
        a_mount("bybit", "BTCUSDT"),
        a_mount("bybit", "BTCUSDT"),
        other_interval,
        a_mount("oanda", "EURUSD"),
        residual,
    ];
    assert_eq!(
        mount_bar_series(&mounts),
        vec![
            vike_model::SeriesKey::from_words("bybit", "BTCUSDT", "1m").unwrap(),
            vike_model::SeriesKey::from_words("bybit", "BTCUSDT", "5m").unwrap(),
            vike_model::SeriesKey::from_words("oanda", "EURUSD", "1m").unwrap(),
        ]
    );
    assert!(mount_bar_series(&[]).is_empty());
}

/// **What the admitted-pair reaper reads (A39): every symbol an engine holds anything in, not only its own.** A
/// non-flat position or a LIVE order (the labelled engine's by its own account), in any symbol, of any tier; an
/// ended order, a flat row and another account's order are nothing; every route key with a block is KNOWN (an
/// engine that holds nothing is idle, one with no block has said nothing); and only the newest block of a route
/// key speaks.
#[test]
fn the_published_engines_are_read_for_every_symbol_they_hold_anything_in() {
    use vike_model::OrderStatus::{Accepted, Canceled};
    let demo = Some(AccountTier::Demo);
    let blocks = vec![
        block("fxcm", "EURUSD", demo, vec![position("EURGBP", 1.0), position("EURUSD", 0.0)]),
        block("fxcm#ALT", "EURUSD", Some(AccountTier::Paper), vec![]),
        block("ig", "", demo, vec![]),
    ];
    use vike_order_sessions::test_support::{key, table};
    let mut resting = order(None, "GBPUSD", Accepted);
    resting.venue = vike_model::Venue::Fxcm.into();
    let mut ended = order(None, "USDJPY", Canceled);
    ended.venue = vike_model::Venue::Fxcm.into();
    let mut other_account = order(Some("ALT"), "AUDUSD", Accepted);
    other_account.venue = vike_model::Venue::Fxcm.into();
    resting.order_client_id = key("resting");
    ended.order_client_id = key("ended");
    other_account.order_client_id = key("other");
    let orders = [resting, ended, other_account].map(std::sync::Arc::new);
    let held = symbol_holdings(&blocks, &orders, &table());
    assert_eq!(
        held.live_orders,
        ["resting".to_string(), "other".to_string()].into(),
        "every live order's id, a combo's too (it states no symbol); not the ended one"
    );
    assert_eq!(
        held.held,
        vec![own("fxcm", "EURGBP"), own("fxcm", "GBPUSD"), own("fxcm#ALT", "AUDUSD")],
        "a position, a live order, and the labelled account's own order; not the flat row or the ended order"
    );
    assert_eq!(
        held.known,
        ["fxcm", "fxcm#ALT", "ig"]
            .into_iter()
            .map(vike_execution::testing::account_key)
            .collect::<HashSet<_>>(),
        "every route key the snapshot has a block for is known, holding or not"
    );

    // The newest block of a route key speaks.
    let restarted = vec![
        block("fxcm", "EURUSD", demo, vec![position("EURGBP", 9.0)]),
        block("fxcm", "EURUSD", demo, vec![]),
    ];
    let held = symbol_holdings(&restarted, &[], &table());
    assert!(
        held.held.is_empty() && held.known.contains(&vike_execution::testing::account_key("fxcm"))
    );
    assert_eq!(
        symbol_holdings(&[], &[], &table()),
        ReadmitHoldings::default(),
        "no snapshot, nothing known"
    );
}

/// A published rate row of `currency`, last observed at `as_of_ms`.
fn rate_row(currency_value: &str, as_of_ms: i64) -> vike_execution::QuoteRateView {
    vike_execution::QuoteRateView {
        currency: currency_value.into(),
        rate: 1.19,
        as_of_ms,
        stale: false,
        held: false,
    }
}

/// **The rate timer reads the engine that RUNS, not the one that was stopped** (the CI box, fxcm, 2026-10-28: the node
/// said every minute "GBP rate 54600 s old" for a rate the running engine refreshed every minute). The core keeps a
/// stopped account's engine and appends the new one under the same route key, so the raw snapshot lists the dead
/// one FIRST; a first-match read gave its rate row (frozen at its last admission, hours back) and its position.
/// The two closures `live_runtime.rs` hands the registry are these two functions.
#[test]
fn a_stopped_engines_block_neither_ages_the_running_engines_rate_nor_holds_its_position() {
    use crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry;
    const NOW: i64 = 1_700_000_000_000;
    let demo = Some(AccountTier::Demo);
    // Stopped at 11:53 holding a lot of EURGBP, its GBP rate last observed 19 hours ago; started again, flat in
    // EURGBP at first and later holding 1000, its GBP rate observed 20 s ago.
    let mut stopped = block("fxcm", "EURUSD", demo, vec![position("EURGBP", 3.0)]);
    stopped.quote_rates = vec![rate_row("GBP", NOW - 19 * 3_600_000), rate_row("JPY", 5)];
    let mut running = block("fxcm", "EURUSD", demo, vec![position("EURGBP", 0.0)]);
    running.quote_rates = vec![rate_row("GBP", NOW - 20_000)];
    let blocks = vec![stopped, block("ig", "", demo, vec![]), running];

    assert_eq!(
        engine_rate_stamp(&blocks, vike_execution::testing::account_key("fxcm"), "GBP"),
        Some(NOW - 20_000),
        "the running engine's row"
    );
    assert_eq!(
        engine_rate_stamp(&blocks, vike_execution::testing::account_key("fxcm"), "JPY"),
        None,
        "a row only the dead engine holds is no row"
    );
    let key = vike_execution::testing::account_key;
    assert_eq!(engine_rate_stamp(&blocks, key("ig"), "GBP"), None, "an engine with no such row");
    assert_eq!(
        engine_rate_stamp(&blocks, key("oanda"), "GBP"),
        None,
        "no block for the key at all"
    );
    assert!(
        !engine_holds_position(&blocks, key("fxcm"), "EURGBP"),
        "the running engine is flat in it"
    );
    assert!(!engine_holds_position(&blocks, key("oanda"), "EURGBP"), "no block, nothing held");

    // End to end, through the registry's own line: a running engine whose rate is 20 s old is named by nothing;
    // the same rows read first-match name it 19 hours old.
    let facts = TradeLeaseRegistry::default();
    facts.note_journaled_foreign(
        vike_execution::testing::account_key("fxcm"),
        &[("EURGBP".to_string(), "GBP".to_string())],
    );
    let published = blocks.clone();
    facts.bind_rate_rows(move |route_key, currency| {
        engine_rate_stamp(&published, route_key, currency)
    });
    let everything_held = |_: vike_model::accounts::account_keys::AccountRef, _: &str| true;
    assert!(
        facts.unrefreshed_held(&everything_held, NOW).is_empty(),
        "a rate refreshed 20 s ago is not 'not being refreshed'"
    );

    // And the other way: when the RUNNING engine's rate is the old one, the age named is its own (last
    // observation), whatever the stopped engine's row says.
    let mut idle = block("fxcm", "EURUSD", demo, vec![position("EURGBP", 1000.0)]);
    idle.quote_rates = vec![rate_row("GBP", NOW - 342_000)];
    let mut dead = block("fxcm", "EURUSD", demo, vec![]);
    dead.quote_rates = vec![rate_row("GBP", NOW - 19 * 3_600_000)];
    let blocks = vec![dead, idle];
    let facts = TradeLeaseRegistry::default();
    facts.note_journaled_foreign(
        vike_execution::testing::account_key("fxcm"),
        &[("EURGBP".to_string(), "GBP".to_string())],
    );
    let published = blocks.clone();
    facts.bind_rate_rows(move |route_key, currency| {
        engine_rate_stamp(&published, route_key, currency)
    });
    let held = |route_key: vike_model::accounts::account_keys::AccountRef, symbol: &str| {
        engine_holds_position(&blocks, route_key, symbol)
    };
    let named = facts.unrefreshed_held(&held, NOW);
    assert_eq!(named.len(), 1);
    assert_eq!(
        named[0].age_s,
        Some(342),
        "the age of the running engine's rate, not the tombstone's"
    );
}
