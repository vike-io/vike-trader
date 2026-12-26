//! `price_only_lane_for`: the lane a venue's PRICE-ONLY feed rides (the control door's on-demand quote subscription of
//! an admitted symbol, on a node that mounts none of the venue's markets), read for whether a socket of the venue's
//! OWN on that lane can disclose a dead link to the link dead-man.
//!
//! **Its one reader** is the tradehub's dead-man fold,
//! `crates/vike-tradehub/src/venue_arming/deadman.rs`'s `price_only_link_disclosure`, which turns each lane into its
//! reading and the words its arming report prints, and argues each venue's reading in its doc. It chose the lane by
//! comparing nine venue names until this table.
//!
//! **Step 1 of the playbook** (`crates/vike-venues/CLAUDE.md`'s "Per-venue capability maps (the playbook)"): every
//! roster venue is a NAMED row, byte for byte the hub's old answer. alpaca has no price-only arm (the tradehub's
//! `crates/vike-tradehub/src/feeds.rs`'s `PRICE_ONLY_ARMS` names none) and keeps the old fallback's answer, the tick
//! pump, as `User` and `Sim` do: pinned, not fixed.

use vike_model::Venue;

/// The lane a venue's price-only feed rides, as the link dead-man reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceOnlyLane {
    /// The quote/trade/book tick pump the mounts subscribe, whose book socket discloses its link state.
    TickPump,
    /// IG's Lightstreamer quote lane, which discloses onto the core's lane sink.
    LightstreamerQuotes,
    /// OANDA's pricing stream, which discloses onto the core's lane sink.
    PricingStream,
    /// The quote (top-of-book) stream of the venue's one market-data engine (decision 0333), whose health voice says a
    /// connection's drop as a `GapStart` on the `quotes` lane and its return as a `Live`, onto the core's lane sink.
    EngineQuotes,
    /// A quote subscription whose own socket discloses nothing the node hears: only the two hub links (the datahub's
    /// strategy lane and the account's trade link to the gatewayhub) speak for the venue.
    HubLinksOnly,
}

/// The price-only lane of `venue`.
#[must_use]
pub fn price_only_lane_for(venue: Venue) -> PriceOnlyLane {
    match venue {
        // The tick pump the gatewayhub hosts, and its bybit/okx twins (aster holds binance's family streams):
        // `crates/vike-bridge-core/src/data_client/bus/client.rs`'s `hold_ticks`.
        Venue::Binance | Venue::Bybit | Venue::Okx | Venue::Aster => PriceOnlyLane::TickPump,
        // The engine's quote stream on the one link: its session lane hands the sink the stream's GapStart on a transport
        // end (a refusal is `Stale`: `crates/bridges/ig/src/feed/mod.rs`'s `refused_says`).
        Venue::Ig => PriceOnlyLane::LightstreamerQuotes,
        // The pricing stream's quote streams hand the sink a GapStart, through the engine's session lane (its health
        // voice): `crates/bridges/oanda/src/feed/mod.rs`'s `OandaBus`.
        Venue::Oanda => PriceOnlyLane::PricingStream,
        // The engine's quote stream: its session lane hands the sink the stream's GapStart and Live
        // (`crates/vike-bridge-core/src/data_client/bus/client.rs`'s `DataClientBusLane`).
        Venue::Hyperliquid | Venue::Deribit => PriceOnlyLane::EngineQuotes,
        // Their price lanes hand the sink no GapStart (each venue's `link_deadman_default` row says where that was
        // read; ibkr's price stream discloses a dead data connection of its own, which the tradehub's doc argues).
        Venue::Ctrader | Venue::Ibkr | Venue::Dukascopy | Venue::Fxcm => {
            PriceOnlyLane::HubLinksOnly
        }
        // Its row is `Armed` (a MOUNTED token's book socket discloses), but the price-only feed is a quote subscription
        // per token that nothing hears as a link, and admitting a token must not arm a cancel-and-HALT nothing armed
        // before (decision 0217).
        Venue::Polymarket => PriceOnlyLane::HubLinksOnly,
        // No price-only arm: the old fallback's answer, never read.
        Venue::Alpaca => PriceOnlyLane::TickPump,
        // vike:new-venue:row // TODO(new-venue: {venue}): which lane does its price-only feed ride, and does the venue's own
        // vike:new-venue:row // socket on it hand the sink a `StreamStatus::GapStart`? None (a fresh bridge's) ⇒ HubLinksOnly.
        // vike:new-venue:row Venue::{Venue} => PriceOnlyLane::HubLinksOnly,
        Venue::User | Venue::Sim => PriceOnlyLane::TickPump,
    }
}

#[path = "venue_price_only_lane_tests.rs"]
#[cfg(test)]
mod venue_price_only_lane_tests;
