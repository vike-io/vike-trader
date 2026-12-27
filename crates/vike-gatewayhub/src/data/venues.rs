//! The data lane's VENUE TABLE — the ONE function in this daemon that constructs a venue market-data
//! client ([`build_client`]) — and the [`DataLane`] built over it ([`DataLaneBridge`]).
//!
//! The arms are the datahub's `build_client` arms, MOVED: the same constructors, the same
//! `venue_setting` reads (decision 0095), the same refusal for a venue outside the table. The datahub
//! builds no venue client of its own: its `build_client` (`crates/vike-datahub/src/feeds/venues.rs`)
//! makes a `vike_market_stream::market::DataClientStream` over its `GatewayLink`, one stream socket
//! to this lane per client. The sharing column (`EXPLICIT_SHARING`, `Shared`/`PerHolder`) is a
//! consumer-side rule and stays there, so the lane builds exactly ONE client per stream socket
//! whatever the venue (`crate::server::stream`).
//!
//! # The shape: one plain arm per venue
//!
//! The `data` feature links every bridge (`crates/vike-gatewayhub/Cargo.toml`), so unlike the
//! datahub's table there is no `#[cfg(feature)]` arm and no `#[cfg(not)]` twin: a venue is either in
//! the table or it is not. A venue the table does not know is refused naming the table
//! ([`crate::registry::RosterLane::Stream`]), never a feature to rebuild with, because there is none to name.
//! The arms and the roster are held equal both ways by this file's tests, so a venue cannot be built
//! here and left unadvertised (or advertised and unbuilt) by forgetting one of two lists.
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use vike_data::DataClientBuilder;

use vike_aster::feed::AsterBus;
use vike_binance::family::feed::bus::FamilyBus;
use vike_binance::feed::BinanceBus;
use vike_bridge_core::data_client::bus::client::DataClientBusClient;
use vike_bridge_core::data_client::bus::engine::DataClientBusEngine;
use vike_bybit::feed::bus::BybitBus;
use vike_data::{DataClient, DataClientError, DataClientSink};
use vike_deribit::feed::DeribitBus;
use vike_hyperliquid::feed::HyperliquidBus;
use vike_okx::feed::bus::OkxBus;
use vike_polymarket::feed::PolymarketBus;
// The one `mark_streams` reader, shared with the trading daemon's feed wiring.
use vike_secrets::venue_setting::{VenueSettings, mark_streams_setting};
use vike_venues::venue_urls::VenueUrls;

use vike_gatewayhub_client::history::network_venues;
use vike_model::{Venue, VenueNetwork};

use super::credentialed::CredentialedStreamLane;
use super::{DataLane, DataLaneHolder, FeedTickSink, FeedTickSubscription};
use crate::data::feed_tick::{FeedTickHub, feed_tick_table};
use crate::registry::{RosterLane, owned, roster};

/// **`venue`'s address rows out of the boot's one read** (`venue_settings`, every venue's rows), for a
/// bridge built here or in the REST lane (decision 0265). A venue with no entry gets no row, so every
/// lookup of it is refused naming the row (`vike_venues::venue_urls::UrlRefusal`), never a default.
pub fn venue_urls(venue_settings: &BTreeMap<String, VenueSettings>, venue: &str) -> VenueUrls {
    venue_settings
        .get(venue)
        .map(|s| s.urls().clone())
        .unwrap_or_else(|| VenueUrls::from_rows(venue, std::iter::empty()))
}

/// A venue's address rows refused its feed: the refusal's words, as `build_client`'s `Err`.
fn refused(venue: &str, why: impl std::fmt::Display) -> String {
    format!("feed broker: venue `{venue}` is NOT RUNNING: {why}")
}

/// **The daemon's ONE market-data engine per venue on it** (decision 0333): every session's client of the venue
/// (`build_client`) and every tick pump of it (`crate::data::feed_tick::feed_tick_table`) holds its streams on that
/// venue's engine, so one stream, one socket, one book and one seed serve every holder. Each engine is built at its
/// first use from the boot's one read of the venue's rows and the venue's row of the one limits table
/// (`vike_gatewayhub_client::market_data_limits`), then kept for the process; an engine whose rows refused it stays
/// refused in the same words until a restart reads the rows again. Hyperliquid has one engine per NETWORK (a
/// session names one, `build_client_on`), each over its network's per-IP budget, which the network's exec user-data
/// sockets count in (`vike_hyperliquid::feed::ip_budget`).
pub struct MarketDataEngines {
    venue_settings: BTreeMap<String, VenueSettings>,
    binance: OnceLock<Result<Arc<DataClientBusEngine<FamilyBus<BinanceBus>>>, String>>,
    aster: OnceLock<Result<Arc<DataClientBusEngine<FamilyBus<AsterBus>>>, String>>,
    bybit: OnceLock<Result<Arc<DataClientBusEngine<BybitBus>>, String>>,
    okx: OnceLock<Result<Arc<DataClientBusEngine<OkxBus>>, String>>,
    deribit: OnceLock<Result<Arc<DataClientBusEngine<DeribitBus>>, String>>,
    hyperliquid_mainnet: OnceLock<Result<Arc<DataClientBusEngine<HyperliquidBus>>, String>>,
    hyperliquid_testnet: OnceLock<Result<Arc<DataClientBusEngine<HyperliquidBus>>, String>>,
    polymarket: OnceLock<Result<Arc<DataClientBusEngine<PolymarketBus>>, String>>,
}

impl MarketDataEngines {
    /// The engines over `venue_settings`, none built yet.
    #[must_use]
    pub fn new(venue_settings: BTreeMap<String, VenueSettings>) -> Self {
        Self {
            venue_settings,
            binance: OnceLock::new(),
            aster: OnceLock::new(),
            bybit: OnceLock::new(),
            okx: OnceLock::new(),
            deribit: OnceLock::new(),
            hyperliquid_mainnet: OnceLock::new(),
            hyperliquid_testnet: OnceLock::new(),
            polymarket: OnceLock::new(),
        }
    }

    /// Polymarket's engine, on its market channel and CLOB rows; its tokens a connection are the row's number unless
    /// the venue's `ws_tokens_per_socket` row says another (decision 0095). `Err` its rows' refusal, in `build_client`'s
    /// words.
    ///
    /// # Errors
    /// A missing row.
    pub fn polymarket(&self) -> Result<Arc<DataClientBusEngine<PolymarketBus>>, String> {
        self.polymarket
            .get_or_init(|| {
                let bus = PolymarketBus::new(&venue_urls(&self.venue_settings, "polymarket"))
                    .map_err(|why| refused("polymarket", why))?;
                let mut row = vike_gatewayhub_client::market_data_limits::POLYMARKET;
                let rows = self.venue_settings.get("polymarket");
                if let Some(k) = rows.and_then(|settings| {
                    vike_polymarket::feed::tokens_per_socket(|field| {
                        settings
                            .get(vike_secrets::venue_setting::SettingTier::Any, field)
                            .map(str::to_string)
                    })
                }) {
                    row.streams_per_connection = [Some(k), Some(k), Some(k), None];
                    row.args_per_op = k;
                }
                bus.engine(row).map(Arc::new)
            })
            .clone()
    }

    /// Bybit's engine; `Err` its rows' refusal, in `build_client`'s words.
    ///
    /// # Errors
    /// A missing row.
    pub fn bybit(&self) -> Result<Arc<DataClientBusEngine<BybitBus>>, String> {
        self.bybit
            .get_or_init(|| {
                let bus = BybitBus::new(&venue_urls(&self.venue_settings, "bybit"))
                    .map_err(|why| refused("bybit", why))?;
                DataClientBusEngine::new(bus, vike_gatewayhub_client::market_data_limits::BYBIT)
                    .map(Arc::new)
            })
            .clone()
    }

    /// OKX's engine; `Err` its rows' refusal, in `build_client`'s words.
    ///
    /// # Errors
    /// A missing row.
    pub fn okx(&self) -> Result<Arc<DataClientBusEngine<OkxBus>>, String> {
        self.okx
            .get_or_init(|| {
                let bus = OkxBus::new(&venue_urls(&self.venue_settings, "okx"))
                    .map_err(|why| refused("okx", why))?;
                DataClientBusEngine::new(bus, vike_gatewayhub_client::market_data_limits::OKX)
                    .map(Arc::new)
            })
            .clone()
    }

    /// Deribit's engine, on its MAINNET public rows whatever any account's tier; `Err` its rows' refusal, in
    /// `build_client`'s words.
    ///
    /// # Errors
    /// A missing row.
    pub fn deribit(&self) -> Result<Arc<DataClientBusEngine<DeribitBus>>, String> {
        self.deribit
            .get_or_init(|| {
                let bus = DeribitBus::new(&venue_urls(&self.venue_settings, "deribit"))
                    .map_err(|why| refused("deribit", why))?;
                DataClientBusEngine::new(bus, vike_gatewayhub_client::market_data_limits::DERIBIT)
                    .map(Arc::new)
            })
            .clone()
    }

    /// Hyperliquid's engine on `network`, its symbology filling in the background (decision 0218: without it no
    /// spot pair had a price); `Err` its rows' refusal, in `build_client`'s words.
    ///
    /// # Errors
    /// A missing row.
    pub fn hyperliquid(
        &self,
        network: VenueNetwork,
    ) -> Result<Arc<DataClientBusEngine<HyperliquidBus>>, String> {
        let cell = match network {
            VenueNetwork::Mainnet => &self.hyperliquid_mainnet,
            VenueNetwork::Testnet => &self.hyperliquid_testnet,
        };
        cell.get_or_init(|| {
            let bus =
                HyperliquidBus::new(network, &venue_urls(&self.venue_settings, "hyperliquid"))
                    .map_err(|why| refused("hyperliquid", why))?
                    .with_background_symbology();
            DataClientBusEngine::new(bus, vike_gatewayhub_client::market_data_limits::HYPERLIQUID)
                .map(Arc::new)
        })
        .clone()
    }

    /// Binance's engine; `Err` its rows' refusal, in `build_client`'s words.
    ///
    /// # Errors
    /// A missing row.
    pub fn binance(&self) -> Result<Arc<DataClientBusEngine<FamilyBus<BinanceBus>>>, String> {
        self.binance
            .get_or_init(|| {
                let bus = BinanceBus::new(&venue_urls(&self.venue_settings, "binance"))
                    .map_err(|why| refused("binance", why))?;
                DataClientBusEngine::new(
                    FamilyBus(bus),
                    vike_gatewayhub_client::market_data_limits::BINANCE,
                )
                .map(Arc::new)
            })
            .clone()
    }

    /// Aster's engine, on MAINNET (owner ruling 7(a) of decision 0164: `vike_aster::feed::FEED_TIER`); `Err` its rows'
    /// refusal, in `build_client`'s words.
    ///
    /// # Errors
    /// A missing row.
    pub fn aster(&self) -> Result<Arc<DataClientBusEngine<FamilyBus<AsterBus>>>, String> {
        self.aster
            .get_or_init(|| {
                let bus = AsterBus::new(
                    &venue_urls(&self.venue_settings, "aster"),
                    vike_aster::feed::FEED_TIER,
                )
                .map_err(|why| refused("aster", why))?;
                DataClientBusEngine::new(
                    FamilyBus(bus),
                    vike_gatewayhub_client::market_data_limits::ASTER,
                )
                .map(Arc::new)
            })
            .clone()
    }
}

/// Build one venue's market-data client, or say WHY not.
///
/// ⚠ Every constructor is the one the datahub's market-data plane called before the broker existed,
/// verbatim — plus, since decision 0095, the venue's own `venue_setting` rows out of `venue_settings`
/// (Polymarket's socket batching, each CEX feed's mark-stream row), and since decision 0265 its
/// `venue_url` rows ([`venue_urls`]): a CEX feed whose rows name no address is refused here, naming the
/// row. The `|| {}` is the GUI repaint nudge — a headless caller passes an empty closure, exactly as the
/// recorder does.
pub fn build_client(
    venue: &str,
    sink: Arc<dyn DataClientSink>,
    venue_settings: &BTreeMap<String, VenueSettings>,
    engines: &MarketDataEngines,
) -> Result<Box<dyn DataClient + Send>, String> {
    match venue {
        // A thin holder on the daemon's one binance engine (decision 0333): its streams are every session's.
        "binance" => Ok(Box::new(
            DataClientBusClient::new(engines.binance()?, sink, || {})
                .with_mark_streams(mark_streams_setting(venue_settings, "binance")),
        )),

        // A symbol here is a USER name (decision 0290), routed by its kept row: `BTCUSDT.P` is the linear book. A thin
        // holder on the daemon's one bybit engine (decision 0333).
        "bybit" => Ok(Box::new(
            DataClientBusClient::new(engines.bybit()?, sink, || {})
                .with_mark_streams(mark_streams_setting(venue_settings, "bybit")),
        )),

        // A thin holder on the daemon's one okx engine (decision 0333).
        "okx" => Ok(Box::new(
            DataClientBusClient::new(engines.okx()?, sink, || {})
                .with_mark_streams(mark_streams_setting(venue_settings, "okx")),
        )),

        // ⚠ OWNER RULING 7(a) of decision 0164, the one behaviour change of wave 1: this feed is built
        // on MAINNET. The feed once defaulted the tier to `AccountTier::Demo`, which is what the datahub's
        // aster feed was, while the datahub's aster backfill and catalog and the tradehub's aster feed are
        // mainnet and keyless market data is mainnet at every tier for the other CEXs. The tier picks
        // HOSTS only (`vike_aster::transport::urls::AsterUrls::data`): this arm reads no credential and the feed
        // touches no authenticated endpoint, so a box whose aster account is `live` is not asked for, and
        // does not spend, a key by serving this feed.
        "aster" => Ok(Box::new(
            DataClientBusClient::new(engines.aster()?, sink, || {})
                .with_mark_streams(mark_streams_setting(venue_settings, "aster")),
        )),

        // ⚠ MAINNET, on purpose and by the feed's default: this table takes no network, so a session that
        // names none (`DataOpen { network: None }`) is fed the main network, as the datahub's market-data
        // arm always was. The bridge maps a `demo` AND a `paper` account to the testnet, so a caller that
        // wants the test network MUST say so: `build_client_on` is the only door that builds it.
        // The symbology fills in the background so a SPOT pair (`HYPE/USDC`) resolves to its wire coin (`@107`):
        // without it no spot pair had a price (decision 0218).
        "hyperliquid" => Ok(Box::new(
            DataClientBusClient::new(engines.hyperliquid(VenueNetwork::Mainnet)?, sink, || {})
                .with_mark_streams(mark_streams_setting(venue_settings, "hyperliquid")),
        )),

        // Keyless and mainnet's (the venue has no testnet). Its engine reads the venue's address rows and its
        // `ws_tokens_per_socket` row (`MarketDataEngines::polymarket`); a book lane reads its token's tick at the subscribe.
        "polymarket" => Ok(Box::new(DataClientBusClient::new(engines.polymarket()?, sink, || {}))),

        // Deribit reads NO `venue_setting` row (its marks stream chain-wide through the options
        // feed; a perpetual's bars pair its ticker for the funding alone, with no row to turn it off),
        // so unlike every arm above it hands its engine's client nothing but the sink (its engine reads
        // the address rows: mainnet's, whatever any account's tier). Its bar lane refuses an interval
        // the venue has no resolution code for on the caller's thread (`vike_deribit::feed::refuse_bars_interval`).
        "deribit" => Ok(Box::new(DataClientBusClient::new(engines.deribit()?, sink, || {}))),

        other => Err(format!(
            "feed broker: venue `{other}` has no client in this process's venue table. Table: [{}]",
            roster(RosterLane::Stream).join(", ")
        )),
    }
}

/// Build the market-data client of a venue that takes a NETWORK, for the network a strategy-lane session
/// named, or say WHY not (wave 2, W10).
///
/// The venues that take one are those whose price feed follows the account tier, by their network rows
/// (`vike_gatewayhub_client::history::network_venues`: Hyperliquid alone; the CEX feeds take no network and aster is
/// pinned `Live`), and each has its arm here: `testnet` and `mainnet` are `VenueNetwork::Testnet` / `VenueNetwork::Mainnet`
/// through that network's engine (`MarketDataEngines::hyperliquid`, the network the tradehub's `wire_hyperliquid_feed` set,
/// MOVED), on that network's address rows, with the venue's `mark_streams` row. [`build_client`] is not touched: it is the datahub's market-data
/// arm and stays the main network. A network word outside the two is refused, never read as the main one, and a venue
/// whose row follows the tier but has no arm is refused in words, never built as another venue.
pub fn build_client_on(
    venue: &str,
    network: &str,
    sink: Arc<dyn DataClientSink>,
    venue_settings: &BTreeMap<String, VenueSettings>,
    engines: &MarketDataEngines,
) -> Result<Box<dyn DataClient + Send>, String> {
    if !network_venues().contains(&venue) {
        return Err(format!(
            "gatewayhub: venue `{venue}` takes no network (asked for `{network}`)"
        ));
    }
    let Some(network) = VenueNetwork::from_word(network) else {
        return Err(format!(
            "gatewayhub: unknown network `{network}` for {venue} (the words are `{}`)",
            VenueNetwork::WORDS.join("` and `")
        ));
    };
    match venue {
        // On the account's own network (a `demo` account's spot pairs are the testnet's), on that network's engine.
        "hyperliquid" => Ok(Box::new(
            DataClientBusClient::new(engines.hyperliquid(network)?, sink, || {})
                .with_mark_streams(mark_streams_setting(venue_settings, "hyperliquid")),
        )),
        other => Err(format!(
            "gatewayhub: venue `{other}` follows the account tier but has no network-taking client in this \
             process's venue table"
        )),
    }
}

/// The table [`DataLaneBridge::new`] takes in production — carrying every venue's `venue_setting` rows,
/// which the clients read (decision 0095).
pub fn real_client_table(
    venue_settings: BTreeMap<String, VenueSettings>,
    engines: Arc<MarketDataEngines>,
) -> DataClientBuilder {
    Box::new(move |venue, sink| build_client(venue, sink, &venue_settings, &engines))
}

/// The [`DataLane`] over the venue bridges: [`DataLane::venues`] is the stream roster and
/// [`DataLane::open`] is [`build_client`] for the session the server opened.
///
/// The `venue_settings` map is the lane's constructor PARAMETER, not something it reads: a library
/// takes configuration as parameters and only the binary reads the store
/// (`vike_secrets::venue_setting::load_venue_settings`, the daemon's `run`).
pub struct DataLaneBridge {
    clients: DataClientBuilder,
    /// The network-taking venues' builder; `None` advertises no `stream_network`.
    networked: Option<NetworkBuilder>,
    /// The shared tick pumps; `None` advertises no `gateway_feed_tick`.
    pumps: Option<Arc<FeedTickHub>>,
    /// The credentialed streams; `None` advertises no `cs_venue=`.
    credentialed: Option<CredentialedStreamLane>,
}

/// How the lane builds a client for a venue on a named network.
pub type NetworkBuilder = Box<
    dyn Fn(&str, &str, Arc<dyn DataClientSink>) -> Result<Box<dyn DataClient + Send>, String>
        + Send
        + Sync,
>;

/// The network table [`DataLaneBridge::new`] takes in production: [`build_client_on`] carrying the venues'
/// `venue_setting` rows and the daemon's one set of market-data `engines`.
pub fn real_network_table(
    venue_settings: BTreeMap<String, VenueSettings>,
    engines: Arc<MarketDataEngines>,
) -> NetworkBuilder {
    Box::new(move |venue, network, sink| {
        build_client_on(venue, network, sink, &venue_settings, &engines)
    })
}

impl DataLaneBridge {
    /// The production lane: every arm of [`build_client`], with `venue_settings` threaded into the
    /// feeds that read a row.
    ///
    /// It hosts the tick pumps and serves the network of Hyperliquid's feed; the credentialed streams are
    /// added by [`DataLaneBridge::with_credentialed`] (they need the credential store, which a lane takes as
    /// a parameter).
    pub fn new(venue_settings: BTreeMap<String, VenueSettings>) -> Self {
        let engines = Arc::new(MarketDataEngines::new(venue_settings.clone()));
        Self::with_engines(venue_settings, engines)
    }

    /// [`DataLaneBridge::new`] over the daemon's one set of market-data `engines`, which its pump hub must share: a
    /// root that builds the pump hub itself builds it over the SAME engines, or a pump and a session client of one
    /// venue would hold two engines (two sockets, two books) for one stream.
    pub fn with_engines(
        venue_settings: BTreeMap<String, VenueSettings>,
        engines: Arc<MarketDataEngines>,
    ) -> Self {
        Self::over(real_client_table(venue_settings.clone(), Arc::clone(&engines)))
            .with_networks(real_network_table(venue_settings.clone(), Arc::clone(&engines)))
            .with_feed_ticks(FeedTickHub::new(feed_tick_table(engines)))
    }

    /// A lane over any client table. A loopback test passes a scripted one; the advertisement stays
    /// the stream roster, so the double stands in for a bridge and for nothing else.
    pub fn over(clients: DataClientBuilder) -> Self {
        Self { clients, networked: None, pumps: None, credentialed: None }
    }

    /// This lane serving the network-taking venues through `networked`.
    pub fn with_networks(mut self, networked: NetworkBuilder) -> Self {
        self.networked = Some(networked);
        self
    }

    /// This lane hosting tick pumps through `pumps`.
    pub fn with_feed_ticks(mut self, pumps: Arc<FeedTickHub>) -> Self {
        self.pumps = Some(pumps);
        self
    }

    /// This lane serving the credentialed streams through `credentialed`.
    pub fn with_credentialed(mut self, credentialed: CredentialedStreamLane) -> Self {
        self.credentialed = Some(credentialed);
        self
    }
}

impl DataLane for DataLaneBridge {
    fn venues(&self) -> Vec<String> {
        owned(RosterLane::Stream)
    }

    fn open(
        &self,
        venue: Venue,
        holder: &DataLaneHolder,
        sink: Arc<dyn DataClientSink>,
    ) -> Result<Box<dyn DataClient + Send>, String> {
        let venue = venue.word();
        tracing::debug!(
            session = holder.session,
            venue,
            "vike-gatewayhub data: building the venue client"
        );
        // The client table is `vike_data::DataClientBuilder`, keyed by the word.
        (self.clients)(venue, sink)
    }

    fn network_venues(&self) -> Vec<String> {
        if self.networked.is_some() { owned(RosterLane::StreamNetwork) } else { Vec::new() }
    }

    fn open_on(
        &self,
        venue: Venue,
        network: &str,
        holder: &DataLaneHolder,
        sink: Arc<dyn DataClientSink>,
    ) -> Result<Box<dyn DataClient + Send>, String> {
        let venue = venue.word();
        let Some(networked) = &self.networked else {
            return Err(format!(
                "gatewayhub: venue `{venue}` takes no network (asked for `{network}`)"
            ));
        };
        tracing::debug!(
            session = holder.session,
            venue,
            network,
            "vike-gatewayhub data: building the venue client for a named network"
        );
        networked(venue, network, sink)
    }

    fn feed_tick_venues(&self) -> Vec<String> {
        if self.pumps.is_some() { owned(RosterLane::Pump) } else { Vec::new() }
    }

    fn open_feed_tick(
        &self,
        venue: &str,
        holder: &DataLaneHolder,
        symbol: &str,
        sink: FeedTickSink,
    ) -> Result<FeedTickSubscription, DataClientError> {
        let Some(pumps) = &self.pumps else {
            return Err(DataClientError::Subscribe(
                format!("gatewayhub: no tick pump is hosted for `{venue}` by this build").into(),
            ));
        };
        tracing::debug!(
            session = holder.session,
            venue,
            symbol,
            "vike-gatewayhub data: subscribing a session to a tick pump"
        );
        pumps.join_with(venue, symbol, sink)
    }

    fn credentialed_venues(&self) -> Vec<String> {
        self.credentialed.as_ref().map_or_else(Vec::new, CredentialedStreamLane::venues)
    }

    fn open_credentialed(
        &self,
        venue: &str,
        holder: &DataLaneHolder,
        sink: Arc<dyn DataClientSink>,
    ) -> Result<Box<dyn DataClient + Send>, String> {
        let Some(lane) = &self.credentialed else {
            return Err(format!(
                "gatewayhub: no credentialed stream is hosted for `{venue}` by this build"
            ));
        };
        tracing::debug!(
            session = holder.session,
            venue,
            "vike-gatewayhub data: building a credentialed venue client"
        );
        lane.open_in_session(venue, holder.session, sink)
    }

    fn credentialed_feed_account(&self, venue: &str) -> Option<i64> {
        self.credentialed.as_ref()?.feed_account(venue)
    }
}

#[cfg(test)]
#[path = "venues_tests.rs"]
mod venues_tests;
