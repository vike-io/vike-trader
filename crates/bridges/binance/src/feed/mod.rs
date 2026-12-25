//! Live Binance market data on the one market-data engine (decision 0333): [`BinanceBus`], binance's delta of the
//! family's `crate::family::feed::bus::FamilyBus`. The gatewayhub runs ONE engine for binance
//! (`vike_bridge_core::data_client::bus::engine::DataClientBusEngine` over `FamilyBus<BinanceBus>`), and every session
//! client (`vike_bridge_core::data_client::bus::client::DataClientBusClient`: bars with their REST seed, the perp mark
//! with its funding, the trade tape with its warm-up, the DOM) and every tick pump
//! (`vike_bridge_core::data_client::bus::client::hold_ticks`) holds its streams: one socket, one book and one seed per
//! stream however many hold it.
//!
//! What stays HERE is binance's delta: [`BinanceTables`], the family's [`UrlTable`] filled from binance's `venue_url`
//! rows at `live` `data` (a demo account's prices come from mainnet by design), never from the environment; the user
//! names (decision 0290: a lane reads its KEPT row's lane name); the kline seed's hosts (the backfill's own); the depth
//! snapshot and its weight; the COIN-M volume column; and the spot streams' announced close
//! ([`market_server_shutdown_notice`]).
//!
//! **COIN-M (`BTCUSD_PERP.P`, `BTCUSD_261225.P`) is the third table.** Every stream of a COIN-M name reads
//! [`BinanceTables::coin_m`] (`dstream`, `dapi`) through [`BinanceTables::urls_for`]. The kline stream is read through
//! the book's volume column ([`kline_volume`]): a COIN-M kline frame states the base-asset amount in `q`, where every
//! other book's states it in `v`. Quote, trade and depth sizes stay the venue's quantity, CONTRACTS, the unit a COIN-M
//! order is in; only a bar's volume is the base asset, as the history path books it.

pub mod tick;

use vike_bridge_core::data_client::bus::seed::{DataClientBusSeedCost, DataClientBusSnapshot};
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketNotice;
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_venues::venue_rate_limits::VenueRateLimitsMarket;
use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlRefusal, UrlType, VenueUrls};

use crate::VENUE;
use crate::family::feed::SEED_LIMIT;
use crate::family::feed::bus::FamilyBusVenue;
use crate::family::history::klines::VolumeColumn;
use crate::family::{FamilySpec, TradesLane, UrlTable, static_url};
use crate::history::{KlineSourceBinance, fetch_klines_latest};

/// Binance's public market-data PATHS and lanes — every [`UrlTable`] field that is not a host. The hosts
/// are rows ([`BinanceTables::from_urls`] fills them); the URLs the family builds from the release's rows
/// are byte-identical to the inline `format!`s the table once replaced.
const PATHS: UrlTable = UrlTable {
    spot_websocket: "",
    perp_websocket: "",
    // Binance routes the futures socket by stream class (its March 2026 upgrade, changelog entries
    // 2026-03-05 and 2026-04-02; decision 0251): the legacy path carries the PUBLIC class only, so
    // kline, markPrice and aggTrade need `/market`.
    perp_market_path: "/market",
    perp_public_path: "/public",
    spot_rest: "",
    perp_rest: "",
    spot_agg_trades_path: "/api/v3/aggTrades",
    // Binance serves perp aggTrades at v1 (Aster at v3) — a real venue divergence, carried as data.
    perp_agg_trades_path: "/fapi/v1/aggTrades",
    // Every Binance book records single fills, the stream the strategy lane's tick pump hears (the
    // owner's ruling of 2026-12-02). See `TradesLane`.
    spot_trades_lane: TradesLane::Raw,
    spot_raw_trades_path: "/api/v3/trades",
    // Binance's futures `@aggTrade` WS stream was also DEAD on the legacy path — it accepted the socket
    // and pushed nothing (measured 0 frames/60s on BTCUSDT AND ETHUSDT, while `@trade` pushed 770).
    perp_trades_lane: TradesLane::Raw,
    perp_raw_trades_path: "/fapi/v1/trades",
};

/// **Binance's public market-data hosts**: binance's `venue_url` rows at `live` `data` (a feed has no
/// account, so no tier; a demo account's prices come from mainnet by design), joined to [`PATHS`]. The
/// whole per-venue delta the shared market-data stack takes as a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinanceTables {
    /// The spot and USDⓈ-M book: `stream.binance.com:9443`, `fstream`, `api`, `fapi` on the release's rows.
    pub linear: UrlTable,
    /// Binance's COIN-M (coin-margined, `dapi`) public endpoints: [`Self::linear`] with its futures half on
    /// the COIN-M hosts (rows of product `coinm`); the spot half is the same, so a spot symbol reads the same
    /// hosts from either table.
    ///
    /// MEASURED 2026-11-08 from the dev box, 30 s windows on `btcusd_perp`: `dstream` serves kline (4 frames),
    /// aggTrade (4), trade (6), bookTicker (~1060) and depth@100ms (~260) on `/ws`, `/market` AND `/public`
    /// alike (kline and aggTrade push per trade on this book), so it is not split by stream class today. The
    /// table takes fapi's class paths anyway (decision 0251), so a split like fapi's does not silence it.
    /// The trade lane is the raw one, as on every Binance book: `@trade` on the public path, its warmup
    /// dapi's `trades`, in the same id space.
    pub coin_m: UrlTable,
}

impl BinanceTables {
    /// The tables over `urls`, binance's `venue_url` rows.
    ///
    /// # Errors
    /// A row is missing: binance's market data is NOT RUNNING, the refusal names the row.
    pub fn from_urls(urls: &VenueUrls) -> Result<BinanceTables, UrlRefusal> {
        let at = |protocol, product| {
            urls.url(UrlType::Live, UrlChannel::Data, protocol, product).map(static_url)
        };
        use UrlProtocol::{Rest, Websocket};
        let linear = UrlTable {
            spot_websocket: at(Websocket, "spot")?,
            perp_websocket: at(Websocket, "usdm")?,
            spot_rest: at(Rest, "spot")?,
            perp_rest: at(Rest, "usdm")?,
            ..PATHS
        };
        let coin_m = UrlTable {
            perp_websocket: at(Websocket, "coinm")?,
            perp_rest: at(Rest, "coinm")?,
            perp_agg_trades_path: "/dapi/v1/aggTrades",
            perp_raw_trades_path: "/dapi/v1/trades",
            ..linear
        };
        Ok(BinanceTables { linear, coin_m })
    }

    /// The table every lane of the LANE name `symbol` reads: [`Self::coin_m`] for a COIN-M name (the bridge's one
    /// COIN-M reading, `crate::instrument::names::is_coin_m`, the one the exec plane mounts it by), else
    /// [`Self::linear`]. No spot or USDⓈ-M symbol is a COIN-M name, so theirs is unchanged.
    #[must_use]
    pub fn urls_for(&self, symbol: &str) -> UrlTable {
        if crate::instrument::names::is_coin_m(symbol) { self.coin_m } else { self.linear }
    }
}

/// The release's tables: the hosts a fresh box's rows name (this crate's unit tests).
#[cfg(test)]
pub(crate) fn seeded_tables() -> BinanceTables {
    BinanceTables::from_urls(&VenueUrls::seed(VENUE.word()))
        .expect("the seed holds every binance row")
}

/// The kline frame field `symbol`'s bars take their volume from: [`VolumeColumn::Index7`] (`q`) for a
/// COIN-M perp, where `v` is a CONTRACT count (MEASURED 2026-11-08 on `btcusd_perp@kline_1m`: `v` "865",
/// `q` "1.14357557"; 865 contracts of 100 USD at 75,640 is 1.1436 BTC), else [`VolumeColumn::Index5`]
/// (`v`). The seed reads the same column ([`fetch_klines_latest`]), so a live bar and the history path's
/// bar of the same minute agree; read from `v`, a COIN-M bar would be ~760 times the history's.
pub fn kline_volume(symbol: &str) -> VolumeColumn {
    let perp = vike_catalog::split_perp_at(VENUE.word(), symbol).1;
    if perp && crate::instrument::names::is_coin_m(symbol) {
        VolumeColumn::Index7
    } else {
        VolumeColumn::Index5
    }
}

/// This venue's mark wire is documented, so its mark stream ships ON; `venue.binance.mark_streams
/// = 0` turns it off (decision 0095).
const MARK_STREAM_DEFAULT_ON: bool = true;

/// The spot WebSocket Streams' announced close, the market pump's notice hook: `{"e":"serverShutdown","E":…,"T":…}` on
/// a raw stream, `{"stream":"!serverShutdown","data":{…}}` on a combined one, "sent when the server is about to shut
/// down", `T` the session's shutdown time; clients should "establish a new connection as soon as possible" (the Binance
/// spot WebSocket Streams documentation's Server Shutdown section; changelog 2026-05-11, `T` since 2026-11-11). The
/// futures streams document none, so only a spot connection hands it ([`BinanceBus`]'s `notice`). The private stream reads the
/// WS-API's own form (`crates/bridges/binance/src/execution/user_data/spot.rs`'s `server_shutdown_notice`).
pub fn market_server_shutdown_notice(text: &str) -> Option<String> {
    if !text.contains("serverShutdown") {
        return None; // a data frame is never parsed twice
    }
    let frame: serde_json::Value = serde_json::from_str(text).ok()?;
    let event = frame.get("data").unwrap_or(&frame);
    (event.get("e").and_then(serde_json::Value::as_str) == Some("serverShutdown"))
        .then(|| "the venue sent serverShutdown: the server is about to shut down".to_string())
}

/// **Binance's delta on the one market-data engine** (the module doc): `FamilyBus(BinanceBus::new(&urls)?)` is the
/// venue half of binance's engine. It holds what every stream reads: the hosts and the kline seed's hosts.
pub struct BinanceBus {
    /// The streams' and REST seeds' hosts ([`BinanceTables::from_urls`]).
    tables: BinanceTables,
    /// The kline seed's hosts, the backfill's own ([`KlineSourceBinance::from_urls`]).
    klines: KlineSourceBinance,
}

impl BinanceBus {
    /// The venue half over `urls`, binance's `venue_url` rows: every host a stream dials is looked up here, once.
    ///
    /// # Errors
    /// A row is missing: binance's feed is NOT RUNNING, the refusal names the row.
    pub fn new(urls: &VenueUrls) -> Result<Self, UrlRefusal> {
        Ok(BinanceBus {
            tables: BinanceTables::from_urls(urls)?,
            klines: KlineSourceBinance::from_urls(urls)?,
        })
    }
}

impl FamilyBusVenue for BinanceBus {
    const VENUE: vike_model::Venue = VENUE;
    const DISPLAY: &'static str = "Binance";
    const MARK_STREAMS_DEFAULT_ON: bool = MARK_STREAM_DEFAULT_ON;
    /// No market keepalive: the server pings every book, and binance cuts no socket that answers them.
    const KEEPALIVE: Option<&'static str> = None;

    /// `symbol` is a USER name (decision 0290): every stream reads its KEPT row's lane name, whose trailing `.P` marks
    /// a USDⓈ-M (or COIN-M) futures contract. A name with no kept row is refused in words.
    fn lane_name(&self, symbol: &str) -> Result<String, String> {
        crate::instrument::names::lane_name_of(symbol).map_err(|r| r.to_string())
    }

    fn family(&self, lane: &str) -> FamilySpec {
        crate::feed::tick::trades::spec(self.tables.urls_for(lane))
    }

    /// The spot streams' announced close; the futures streams document none.
    fn notice(&self, route: &str) -> Option<WebsocketSessionMarketNotice> {
        route
            .starts_with(self.tables.linear.spot_websocket)
            .then_some(market_server_shutdown_notice)
    }

    fn depth_snapshot(&self, lane: &str) -> Result<DataClientBusSnapshot, String> {
        let (api, perp) = vike_catalog::split_perp_at(VENUE.word(), lane);
        crate::feed::tick::fetch_depth_snapshot_for(&self.tables, perp, api)
            .map_err(|e| e.to_string())
    }

    /// One gate per REST host: spot's `api` (its 6,000 weight a minute, a depth snapshot 50), USDⓈ-M's `fapi` and
    /// COIN-M's `dapi` (2,400 each, a snapshot 20).
    fn seed_cost(&self, lane: &str) -> DataClientBusSeedCost {
        let (api, perp) = vike_catalog::split_perp_at(VENUE.word(), lane);
        let (pool, market) = if !perp {
            ("binance-api", VenueRateLimitsMarket::Spot)
        } else if crate::instrument::names::is_coin_m(api) {
            ("binance-dapi", VenueRateLimitsMarket::Perp)
        } else {
            ("binance-fapi", VenueRateLimitsMarket::Perp)
        };
        DataClientBusSeedCost { pool, market, weight: crate::feed::tick::depth_seed_weight(perp) }
    }

    fn bars_seed(&self, lane: &str, interval: BarInterval) -> Result<Vec<Bar>, String> {
        let (api, perp) = vike_catalog::split_perp_at(VENUE.word(), lane);
        fetch_klines_latest(&self.klines, api, &interval.to_string(), SEED_LIMIT, perp)
    }

    fn kline_volume(&self, lane: &str) -> VolumeColumn {
        kline_volume(lane)
    }
}

#[path = "feed_tests.rs"]
#[cfg(test)]
mod feed_tests;
