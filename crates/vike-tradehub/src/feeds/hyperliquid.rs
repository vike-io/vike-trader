//! Hyperliquid's feed arm: one keyless feed (bars + quotes + trades) through the `CoreLaneSink`, behind a price tap.

use std::sync::Arc;

use vike_core::CoreHandle;
use vike_data::{DataClient, DataClientSink};
use vike_tradehub_core::MountPlacement;

use super::live::{DataClientTracking, StrategyLaneQuote, TickLane, subscribe_tick_lanes};
use super::price_tap::PriceTap;
use super::{FeedRefusal, StrategyLaneFactories};
use vike_marketdata::Symbol;
use vike_model::{Venue, VenueNetwork};

/// Hyperliquid's feed: ONE keyless feed through the venue-agnostic `CoreLaneSink`, with a bar
/// subscription per distinct `(symbol, interval)` and a quote+trade pair per distinct symbol
/// across this venue's mounts. Any subscription failure refuses the mount.
pub(super) fn wire_hyperliquid_feed(
    network: &VenueNetwork,
    config: &MountPlacement,
    configs: &[&MountPlacement],
    handle: &CoreHandle,
    live_venues: &std::collections::HashSet<vike_model::accounts::account_keys::AccountRef>,
    wrap: &dyn Fn(Arc<dyn DataClientSink>) -> Arc<dyn DataClientSink>,
    make: &dyn StrategyLaneFactories,
) -> Result<StrategyLaneQuote, FeedRefusal> {
    let (mut feeds, tap) = dial_hyperliquid(network, handle, wrap, make)?;
    // One BAR subscription per distinct (symbol, interval) across this venue's mounts, one
    // QUOTE+TRADE pair per distinct symbol — two mounts on one series subscribe once
    // (split-plane I10). The trade lane is the venue's `trades` channel, one row per fill: the tape a
    // tick backtest of the same coin replays, so a live mount hears `on_tick_trade` as that run does.
    let mut bar_keys: Vec<(&str, vike_marketdata::interval::BarInterval)> = Vec::new();
    let mut tick_keys: Vec<&str> = Vec::new();
    for c in configs {
        if !bar_keys.contains(&(c.symbol.as_str(), c.interval)) {
            bar_keys.push((&c.symbol, c.interval));
            feeds.subscribe_bars(vike_marketdata::Symbol::new(&c.symbol), c.interval).map_err(
                |e| {
                    FeedRefusal::subscribe(
                        format!("subscribe_bars {}@{}", c.symbol, c.interval),
                        &e,
                    )
                },
            )?;
        }
        if !tick_keys.contains(&c.symbol.as_str()) {
            tick_keys.push(&c.symbol);
            // The quote lane, then the trade lane (the one path a runtime mount's lanes open by too); the first
            // refusal refuses the mount, named by its verb.
            subscribe_tick_lanes(
                &mut feeds,
                TickLane::of(Venue::Hyperliquid),
                Symbol::new(&c.symbol),
            )
            .map_err(|(verb, e)| FeedRefusal::subscribe(format!("{verb} {}", c.symbol), &e))?;
        }
    }
    tracing::info!(
        venue = %config.venue, symbol = %config.symbol, interval = %config.interval,
        mounts = configs.len(),
        network = ?network, live_venues = ?live_venues,
        "LIVE assemble_runtime core up; Hyperliquid feed subscribed (bars + quotes + trades)"
    );
    Ok(StrategyLaneQuote::new(feeds, tap).with_tick_lanes(TickLane::of(Venue::Hyperliquid)))
}

/// Hyperliquid's PRICE-ONLY feed, for a box that mounts no Hyperliquid market: the dial on `network` and the
/// price tap, nothing subscribed. The control door subscribes a coin's quote lane through its
/// [`StrategyLaneQuote::watcher`] when an order names a coin the account was not started on (decision 0174).
pub(super) fn wire_hyperliquid_price_feed(
    network: &VenueNetwork,
    handle: &CoreHandle,
    wrap: &dyn Fn(Arc<dyn DataClientSink>) -> Arc<dyn DataClientSink>,
    make: &dyn StrategyLaneFactories,
) -> Result<StrategyLaneQuote, String> {
    let (feeds, tap) = dial_hyperliquid(network, handle, wrap, make)?;
    Ok(StrategyLaneQuote::new(feeds, tap).with_tick_lanes(TickLane::of(Venue::Hyperliquid)))
}

/// The dial both Hyperliquid arms start from, and the price tap in front of its sink.
fn dial_hyperliquid(
    network: &VenueNetwork,
    handle: &CoreHandle,
    wrap: &dyn Fn(Arc<dyn DataClientSink>) -> Arc<dyn DataClientSink>,
    make: &dyn StrategyLaneFactories,
) -> Result<(DataClientTracking, Arc<PriceTap>), String> {
    // The shared `feeds.rs` `dial`, plain tap. `subscribe_bars` drives the account-wide margin/drawdown
    // sweeps (per CLOSED bar) + the mark lane; `subscribe_quotes` drives the maker's `on_tick_quote` (the
    // A-S maker prices on quotes/book, NOT on_bar); `subscribe_trades` drives `on_tick_trade` and the
    // `PriceBoard`'s last-trade rung. KEYLESS-public feed — the exec creds gate is separate
    // (inside assemble_runtime).
    //
    // The venue's network is the one thing a Hyperliquid dial NAMES (`StrategyOpen{network}`): the datahub
    // keys its client by it and the gatewayhub builds the venue client for it, so a test-network
    // account is never priced off mainnet and a main-network one never off the test book. Its
    // `mark_streams` row (decision 0095) is the gatewayhub's to read.
    super::dial("hyperliquid", strategy_network(*network), PriceTap::default, handle, wrap, make)
}

/// The word the datahub's `StrategyOpen` carries for Hyperliquid's feed network (decision 0095: the one
/// venue whose feed follows the account tier; the strategy lane keys its client by it,
/// `StreamOpenerStrategyLane::on_network`): `None` for the main network (the request names no network, and the
/// datahub's one main-network client serves it), `testnet` for the other.
pub(super) fn strategy_network(network: VenueNetwork) -> Option<&'static str> {
    match network {
        VenueNetwork::Mainnet => None,
        VenueNetwork::Testnet => Some(network.word()),
    }
}
