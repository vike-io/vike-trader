//! The feed guards' states and when the late feeds have nothing left to do (decision 0314). The wiring itself runs
//! over a real core in `tradehub_cli/tests/feed_splice/late_feeds.rs`.

use std::collections::HashSet;
use std::sync::Arc;

use vike_model::VenueNetwork::{Mainnet, Testnet};

use super::*;

/// A constructor that dials nothing (the idle answer never asks it).
struct NoDial;

impl StrategyLaneFactories for NoDial {
    crate::testutil::scripted_strategy!();
}

fn venues(v: &[&str]) -> HashSet<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

/// **A waiting venue leaves the wait when its feed joins, and moves to the restart when it is refused for good.**
#[test]
fn a_waiting_feed_leaves_the_wait_joined_or_refused() {
    let guards = FeedGuards::new(venues(&["binance", "bybit"]), venues(&["okx"]), None, false);
    assert!(guards.is_waiting("binance") && guards.is_waiting("bybit") && guards.is_capped("okx"));
    guards.joined("binance");
    assert!(!guards.is_waiting("binance") && !guards.is_capped("binance"), "joined: it starts");
    guards.refused("bybit");
    assert!(!guards.is_waiting("bybit") && guards.is_capped("bybit"), "refused: the restart");
    assert!(!guards.is_waiting("okx"), "a capped venue never waits");
}

/// **The ask for the main network is taken once, and the network the guards hold is the one the feed dials.**
#[test]
fn the_hyperliquid_ask_is_taken_once_and_the_network_follows_the_feed() {
    let guards = FeedGuards::new(HashSet::new(), HashSet::new(), Some(Testnet), true);
    assert!(!guards.take_hl_mainnet_ask(), "nothing asked yet");
    guards.ask_hl_mainnet();
    guards.ask_hl_mainnet();
    assert!(guards.take_hl_mainnet_ask());
    assert!(!guards.take_hl_mainnet_ask(), "two asks are one move");
    guards.set_hl_network(Mainnet);
    assert_eq!(guards.hl_network(), Some(Mainnet));
}

/// **The late feeds are idle only when no feed waits and no Hyperliquid move is possible**: the main loop then stops
/// looking at them. A price-only feed on the test network that may move keeps them awake, one on the main network (or
/// a mount's, which never moves) does not.
#[test]
fn the_late_feeds_are_idle_only_when_nothing_can_join_or_move() {
    let late = |hl, movable, price_only: bool| {
        LateFeeds::new(
            Vec::new(),
            price_only.then(|| PriceOnlyWait {
                admitting: vec!["binance".to_string()],
                mounted: Vec::new(),
                hl_network: None,
            }),
            Arc::new(NoDial),
            Arc::new(FeedGuards::new(HashSet::new(), HashSet::new(), hl, movable)),
            None,
        )
    };
    assert!(late(None, false, false).is_idle());
    assert!(
        !late(Some(Testnet), true, false).is_idle(),
        "a `live` start may still ask for the move"
    );
    assert!(late(Some(Mainnet), true, false).is_idle(), "already on the main network");
    assert!(late(Some(Testnet), false, false).is_idle(), "a mount's feed is never moved");
    assert!(!late(None, false, true).is_idle(), "the price-only feeds wait for the datahub");
}
