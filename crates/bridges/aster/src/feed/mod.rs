//! Live Aster market data (spot + USDⓈ-M perp) on the one market-data engine (decision 0333): [`AsterBus`], aster's
//! delta of the binance family's `vike_binance::family::feed::bus::FamilyBus`. The gatewayhub runs ONE engine for
//! aster, and every session client (bars with their REST seed, the perp mark, the trade tape with its warm-up, the
//! DOM) and every tick pump holds its streams there.
//!
//! Aster's kline/depth wire grammar is Binance-verbatim (same `@kline_<interval>`/`@depth@100ms` stream names,
//! 12-element klines; ⚠ but the depth SEQUENCE grammar is NOT identical: aster sends `pu` on spot AND futures where
//! binance sends it on futures only, measured 2026-09-10, and `vike_binance::family::feed::tick`'s `apply_depth_event`
//! reads that off the frame rather than off a venue flag), so the decoders, the stream names and the messages live
//! once in the family. What stays HERE is the ONE real delta: host resolution. Every URL reads the venue's
//! `venue_url` rows resolved ONCE at construction at the tier [`AsterBus::new`] names
//! ([`crate::transport::urls::AsterUrls::data`]), mapped into the family's `UrlTable` by
//! [`crate::feed::tick::trades::spec`]. Aster serves every stream on its one `/ws` path, so every class routes to its
//! book's host; its perp host cuts a client silent for 240 s, so every connection sends [`KEEPALIVE`]; its two books'
//! trade lanes are `@aggTrade`.
//!
//! **Depth follows the SYMBOL's instrument class**: a `.P` book seeds from `GET /fapi/v3/depth` and streams the
//! USDⓈ-M futures book, a bare one the spot book (`crate::feed::tick::fetch_depth_snapshot`).

pub mod tick;

use vike_binance::family::FamilySpec;
use vike_binance::family::feed::SEED_LIMIT;
use vike_binance::family::feed::bus::FamilyBusVenue;
use vike_binance::family::history::klines::VolumeColumn;
use vike_bridge_core::data_client::bus::seed::{DataClientBusSeedCost, DataClientBusSnapshot};
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketNotice;
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::AccountTier;
use vike_venues::venue_rate_limits::VenueRateLimitsMarket;
use vike_venues::venue_urls::{UrlRefusal, VenueUrls};

use crate::history::fetch_klines_latest;
use crate::transport::urls::{AsterUrls, VENUE};

/// Aster's mark stream ships default-OFF: its `@markPrice@1s` grammar is assumed from the
/// binance-family charter but has never been observed on Aster's own venue, so pairing is opt-in
/// via a `venue.aster.mark_streams = 1` row. Until then a perp values off the resolver's bar-close
/// rung. Flip to `true` only after a market-data smoke on the prod rigs confirms the wire shape.
///
/// FAIL-SOFT when opted in, two distinct shapes: (1) a frame whose shape does not match decodes to
/// nothing → `WebsocketSessionFrameOutcome::Ignore`, i.e. SILENTLY nothing, and valuation keeps falling back to the
/// bar-close rung — harmless but invisible; (2) a REJECTED WS upgrade (a `@markPrice@1s` path this
/// venue does not serve) re-enters the shared reconnect/backoff loop INDEFINITELY, surfacing only as a
/// status string — there is no operator health signal and no give-up. Neither shape can corrupt a
/// price; both can hide a dead mark stream, so an Aster market-data smoke is the gate before relying
/// on this feed.
const MARK_STREAM_DEFAULT_ON: bool = false;

/// **The text every kline, mark and trade lane sends at its pump row's `keepalive_every`** (60 s,
/// `vike_bridge_core::websocket_session::spec`'s `row`, the `"aster"` arm): the venue's documented subscription-list
/// request, which it answers on a URL-subscribed `/ws/<stream>` socket with `{"id":1,"result":[<stream>]}`, a frame
/// every decoder here ignores. Aster's perp host cuts a socket its client has sent nothing for 240 s, and its own
/// 300 s ping comes too late, so a quiet symbol's lane was dropped every few minutes; the answer is also what the
/// row's idle watchdog hears (measured 2026-11-22: the row's comment).
pub const KEEPALIVE: &str = r#"{"method":"LIST_SUBSCRIPTIONS","id":1}"#;

/// **The tier aster's public feeds are built on: `Live`, the MAINNET market-data hosts** ([`AsterUrls::data`]),
/// for the engine's venue half ([`AsterBus::new`]), which every session client and tick pump holds, alike
/// (owner ruling 7(a), decision 0164): a demo or paper order must rest against the real book. It names a NETWORK,
/// not an account: no credential is read for it.
pub const FEED_TIER: AccountTier = AccountTier::Live;

/// **Aster's delta on the one market-data engine** (the module doc): `FamilyBus(AsterBus::new(&urls, FEED_TIER)?)` is
/// the venue half of aster's engine.
pub struct AsterBus {
    /// The public market-data bases, resolved once at construction from the venue's rows at the tier
    /// [`AsterBus::new`] names. Every host a stream dials reads this.
    urls: AsterUrls,
}

impl AsterBus {
    /// The venue half over the venue's public market-data rows ([`AsterUrls::data`]) at `tier`, resolved once, here.
    /// The gatewayhub builds it at [`FEED_TIER`]. ⚠ At `Demo` a `data` ask with no `demo` data row reads the `live`
    /// rows (the lookup rule), and the seed holds no aster `demo` data row, so a `Demo` half reads the MAINNET public
    /// hosts on a fresh box.
    ///
    /// # Errors
    /// The row the table cannot answer: no engine is built.
    pub fn new(urls: &VenueUrls, tier: AccountTier) -> Result<Self, UrlRefusal> {
        Ok(AsterBus { urls: AsterUrls::data(urls, tier)? })
    }

    /// The family row every stream reads: aster's hosts, lanes and keepalive.
    #[must_use]
    pub fn family(&self) -> FamilySpec {
        crate::feed::tick::trades::spec(self.urls)
    }
}

impl FamilyBusVenue for AsterBus {
    const VENUE: vike_model::Venue = VENUE;
    const DISPLAY: &'static str = "Aster";
    const MARK_STREAMS_DEFAULT_ON: bool = MARK_STREAM_DEFAULT_ON;
    const KEEPALIVE: Option<&'static str> = Some(KEEPALIVE);

    /// Aster's names are its lane names: a trailing `.P` marks a USDⓈ-M perp (the catalog's distinct-symbol tag).
    fn lane_name(&self, symbol: &str) -> Result<String, String> {
        Ok(symbol.to_string())
    }

    fn family(&self, _lane: &str) -> FamilySpec {
        AsterBus::family(self)
    }

    /// Aster's streams document no announced close.
    fn notice(&self, _route: &str) -> Option<WebsocketSessionMarketNotice> {
        None
    }

    fn depth_snapshot(&self, lane: &str) -> Result<DataClientBusSnapshot, String> {
        let (api, perp) = vike_catalog::split_perp_at(VENUE.word(), lane);
        crate::feed::tick::fetch_depth_snapshot(self.urls, api, perp).map_err(|e| e.to_string())
    }

    /// One gate per REST host (`sapi`, `fapi`; 6,000 and 2,400 weight a minute), a depth snapshot 20.
    fn seed_cost(&self, lane: &str) -> DataClientBusSeedCost {
        let perp = vike_catalog::split_perp_at(VENUE.word(), lane).1;
        let (pool, market) = if perp {
            ("aster-fapi", VenueRateLimitsMarket::Perp)
        } else {
            ("aster-sapi", VenueRateLimitsMarket::Spot)
        };
        DataClientBusSeedCost { pool, market, weight: crate::feed::tick::DEPTH_SEED_WEIGHT }
    }

    fn bars_seed(&self, lane: &str, interval: BarInterval) -> Result<Vec<Bar>, String> {
        let (api, perp) = vike_catalog::split_perp_at(VENUE.word(), lane);
        fetch_klines_latest(self.urls, api, &interval.to_string(), SEED_LIMIT, perp)
    }

    /// Every aster book states its base-asset amount in the kline frame's `v` (it has no COIN-M book).
    fn kline_volume(&self, _lane: &str) -> VolumeColumn {
        VolumeColumn::Index5
    }
}

#[path = "feed_tests.rs"]
#[cfg(test)]
mod feed_tests;
