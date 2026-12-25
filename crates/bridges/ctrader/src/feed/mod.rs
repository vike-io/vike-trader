//! cTrader's market data on the one market-data engine, as a BORROWED connection
//! (`vike_bridge_core::data_client::bus::engine::DataClientBusEngine` over [`DataClientBusVenueCtrader`]; the borrowed
//! half's contract is `vike_bridge_core::data_client::bus::engine::borrowed`'s module doc). The venue keeps its hand on
//! the exec actor's ONE socket: `ConnectionCommand`s over the actor's channel (`transport::connection::ActorHandle`)
//! subscribe and unsubscribe spot and trend-bar streams, and the actor decodes the inbound `SPOT_EVENT` and
//! `GET_TRENDBARS_RES` frames on its own thread into the fixed sink it took at its handshake
//! (`vike_bridge_core::data_client::bus::DataClientBusSink`), which the hand attaches to the engine's push. The engine
//! keeps the holders of every stream, the count of what stands on what, the cap, the price check and the teardown.
//! Ports nothing — cTrader Open API (https://help.ctrader.com/open-api/).
//!
//! ## Ownership: single-client vs shared (F4)
//! Two construction paths, distinguished by who owns the actor thread:
//! - [`connect`] runs the handshake over a fixed sink of its own and OWNS the actor thread: the engine's end (its last
//!   client dropped) sends `Shutdown` and joins it. This is the data-only path.
//! - [`DataClientBusVenueCtrader::view`] takes a cloned [`ConnectionShared`] (command channel + handshake state) and
//!   the fixed sink the actor was built with, and does NOT own the actor thread. It is a VIEW over an actor owned
//!   elsewhere — by a [`crate::transport::CtraderClient`] sharing the socket with a `ExecutionClientCtrader`, which
//!   keeps ONE engine for its socket: every data view of it is a client of that engine, so every holder of the socket
//!   counts on the one count. Closing a view lets its streams go and leaves the socket up for the exec client.
//!
//! ## One wire stream, however many keys hold it (decision 0193)
//! A quote key and every trend-bar key of a symbol all stand on that symbol's ONE spot subscription
//! (`ProtoOASubscribeLiveTrendbarReq` "requires subscription on the spot events"), and a second subscribe of a live
//! stream is the venue's `ALREADY_SUBSCRIBED` (`OpenApiModelMessages.proto`). So a trend-bar stream REQUIRES its
//! symbol's spots ([`DataClientBusVenueCtrader`]'s `requires`): the engine holds the spots first and lets them go
//! last, and its count of a stream's holders decides every message: the first holder of a stream writes its
//! subscribe, the last its unsubscribe (trend bars before the spots they need), a holder in between writes nothing —
//! except a trend-bar holder's seed, a bounded `GetTrendbars` on EVERY subscribe (F2). This is the reading
//! `crates/vike-datahub/src/feeds/venues.rs`'s `EXPLICIT_SHARING` row stands on.
//!
//! ## What the engine never says for this venue
//! A spot stream says no gap of the socket's (its voice has none): the actor marks a dead socket's outage on each
//! spot's tape itself, under `vike_model::StreamWord::TapeHole`, which reaches the recorder alone, and never `quotes`
//! (`crates/bridges/ctrader/CLAUDE.md`'s "A data-socket outage is marked for the recorder alone": a `quotes` gap would
//! arm this venue's own socket in the link dead-man). A bar of the stream is no last-price snapshot (its spots price
//! the symbol), and no bars lane starts from REST: the seed comes on the socket.

pub mod bar;
pub mod decode;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use vike_bridge_core::data_client::bus::DataClientBusSink;
use vike_bridge_core::data_client::bus::client::{DataClientBusClient, DataClientBusClientVenue};
use vike_bridge_core::data_client::bus::engine::borrowed::DataClientBusPush;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusDialError, DataClientBusEngine, DataClientBusFrame,
    DataClientBusStream, DataClientBusVenue, DataClientBusVoice, DataClientBusWire,
};
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketOptions;
use vike_data::market_data_limits::{MarketDataClass, MarketDataLimits};
use vike_data::{DataClientError, DataClientSink};
use vike_marketdata::L2Book;
use vike_model::now_ms;
use vike_utility::errors::CarriedRefusal;

use crate::transport::connection::{
    ActorHandle, ConnectionCommand, ConnectionConfig, ConnectionError, ConnectionShared, VENUE,
    connect_and_auth,
};
use crate::transport::proto::ProtoOaTrendbarPeriod;

/// How many historical bars a bars subscribe seeds via `GetTrendbars` before starting the live
/// trendbar stream (F2). Bounded, not paged — 300 bars is enough context for a chart/consumer to
/// render immediately without a full backfill; `ConnectionCommand::GetTrendbars`'s own `count` field caps
/// the venue response at this number too, so the `from_timestamp` window computed below can be generous
/// without risking an oversized reply. A reconnect's trendbar fill asks this window too
/// (`crate::feed::bar`'s module doc says why).
pub(crate) const SEED_BAR_COUNT: u32 = 300;

/// The route every stream of the borrowed socket names: there is one connection, the actor's.
const ROUTE: &str = "ctrader://actor";

/// The data-only start: connect, run the handshake over a fixed sink, and return a client of the engine that OWNS the
/// actor (module doc), on `row` (the gatewayhub's `crates/vike-gatewayhub-client/src/market_data_limits.rs`'s
/// `CTRADER_ROW`). `sink` receives every price the engine passes.
///
/// # Errors
/// The handshake's ([`connect_and_auth`]), or a row the engine does not serve (a table bug, said as `Decode`).
pub fn connect(
    config: ConnectionConfig,
    sink: Arc<dyn DataClientSink>,
    row: MarketDataLimits,
) -> Result<DataClientBusClient<DataClientBusVenueCtrader>, ConnectionError> {
    let relay = Arc::new(DataClientBusSink::default());
    let handle = connect_and_auth(config, Arc::clone(&relay) as Arc<dyn DataClientSink>)?;
    let venue = DataClientBusVenueCtrader {
        shared: handle.shared(),
        relay,
        owner: Mutex::new(Some(handle)),
    };
    let engine = DataClientBusEngine::new(venue, row).map_err(ConnectionError::Decode)?;
    Ok(DataClientBusClient::new(Arc::new(engine), sink, || {}))
}

/// The engine of a [`DataClientBusVenueCtrader`] on `row`.
///
/// # Errors
/// A row the engine does not serve (a table bug), in words.
pub fn engine(
    venue: DataClientBusVenueCtrader,
    row: MarketDataLimits,
) -> Result<DataClientBusEngine<DataClientBusVenueCtrader>, String> {
    DataClientBusEngine::new(venue, row)
}

/// The engine numbers of the production row (`crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `CTRADER_ROW`,
/// which the gatewayhub hands [`connect`]), for a test or a smoke that builds the client with no gatewayhub.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn row_for_tests() -> MarketDataLimits {
    use vike_data::market_data_limits::{MarketDataOwnership, MarketDataSeed, MarketDataSubscribe};
    MarketDataLimits {
        venue: "ctrader",
        ownership: MarketDataOwnership::Borrowed,
        subscribe: MarketDataSubscribe::InPlace,
        streams_per_connection: [None, Some(32), None, Some(usize::MAX)],
        max_connections: Some(1),
        max_subscriptions: None,
        ceiling: None,
        dial_spacing: Duration::ZERO,
        args_per_op: 1,
        subscribe_pacing: None,
        seed: MarketDataSeed::Snapshot,
        seed_budget_percent: 0,
        reseed_window: Duration::ZERO,
        poll: None,
    }
}

/// cTrader's hand on the borrowed socket: the actor's command channel and handshake state, the fixed sink the actor
/// delivers into, and, on the data-only path, the actor itself (module doc).
pub struct DataClientBusVenueCtrader {
    shared: ConnectionShared,
    relay: Arc<DataClientBusSink>,
    /// `Some` iff this hand owns the actor thread ([`connect`]); the engine's end sends `Shutdown` and joins it.
    /// `None` for a [`DataClientBusVenueCtrader::view`]: its end must not close the co-mounted socket.
    owner: Mutex<Option<ActorHandle>>,
}

impl DataClientBusVenueCtrader {
    /// A VIEW over an actor owned elsewhere ([`crate::transport::CtraderClient`]), built with `relay` as its sink: the
    /// view never closes the socket.
    #[must_use]
    pub fn view(shared: ConnectionShared, relay: Arc<DataClientBusSink>) -> Self {
        Self { shared, relay, owner: Mutex::new(None) }
    }

    fn send(&self, cmd: ConnectionCommand) -> Result<(), DataClientError> {
        self.shared.tx.send(cmd).map_err(|_| DataClientError::Subscribe("actor thread gone".into()))
    }

    /// The handshake's `SymbolsList` id of the USER name `symbol` (decision 0290): its kept row's broker name
    /// (`crate::instrument::names::wire_name`), then that name's id. No kept list, no row or two rows is refused in
    /// the translator's words, nothing subscribed; a row whose broker name this account does not list is
    /// `Unsupported`, as before.
    fn resolve_symbol(&self, symbol: &str) -> Result<i64, DataClientError> {
        let wire = crate::instrument::names::wire_name(symbol)
            .map_err(|why| DataClientError::Subscribe(why.carried()))?;
        self.shared
            .symbols
            .id_of(&wire)
            .ok_or(DataClientError::Unsupported("unknown cTrader symbol (not in SymbolsList)"))
    }
}

/// The trend-bar period of a bars stream, `None` for any other stream or an interval cTrader has none for.
fn period_of(stream: &DataClientBusStream) -> Option<ProtoOaTrendbarPeriod> {
    match stream {
        DataClientBusStream::Bars(_, interval) => {
            decode::trendbar_period_for_interval(interval.word().as_str())
        }
        _ => None,
    }
}

impl DataClientBusVenue for DataClientBusVenueCtrader {
    const VENUE: vike_model::Venue = VENUE;

    /// A stream's name is its user name and lane: two keys of one instrument are one name (decision 0290). Trades and
    /// the book are refused by the caps row before the engine (`live_data.trades`/`book = false`).
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let symbol = stream.symbol();
        let name = match stream {
            DataClientBusStream::Top(_) => format!("{}/spots", symbol.as_str()),
            DataClientBusStream::Bars(_, interval) => {
                format!("{}/bars/{interval}", symbol.as_str())
            }
            // not-a-refusal: the caps row refuses every other lane before the engine asks
            _ => return Err("ctrader serves spots and trend bars only".into()),
        };
        Ok(DataClientBusWire { route: ROUTE.to_string(), name })
    }

    // The engine's own connection's five methods: a borrowed row never calls them (the socket is the actor's to dial
    // and read, its subscribes the hand's commands, its events decoded by the actor, and no book is served), so each
    // answers inertly.
    fn dial_url(&self, _: &str, _: &[&str]) -> String {
        String::new()
    }

    fn subscribe_frame(&self, _: &[&str], _: u64) -> String {
        String::new()
    }

    fn unsubscribe_frame(&self, _: &[&str], _: u64) -> String {
        String::new()
    }

    fn frame_stream<'f>(&self, _: &'f str) -> DataClientBusFrame<'f> {
        DataClientBusFrame::Unnamed
    }

    fn decode(
        &self,
        _: &DataClientBusStream,
        _: &mut DataClientBusDecoder,
        _: &str,
        _: &mut dyn FnMut(DataClientEvent, u64),
    ) {
    }

    fn fold(&self, _: &str, _: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        WebsocketSessionDepthOperation::Ignored
    }

    /// Only the backoff is read on a borrowed connection, and this hand's open never fails: the actor is up.
    fn session(&self, _: MarketDataClass, _: &str) -> WebsocketSessionMarketOptions<'static> {
        WebsocketSessionMarketOptions {
            subscribe: None,
            keepalive: None,
            ack_timeout: None,
            idle_threshold: None,
            read_timeout: Duration::from_secs(1),
            backoff: vike_venues::venue_timings::CTRADER.exec().reconnect(),
            connect_timeout: None,
            notice: None,
        }
    }

    fn borrow_open(&self, push: DataClientBusPush) -> Result<(), DataClientBusDialError> {
        self.relay.attach(push.deliver_fn());
        Ok(())
    }

    /// A spot stream: its spots, unless it streams already (a joiner gets no first price: the venue's last price is
    /// the first spot event after a SUBSCRIBE alone). A trend-bar stream: a bounded one-shot `GetTrendbars` seed on
    /// EVERY subscribe (F2: `SEED_BAR_COUNT` bars ending now, fire-and-forget; the actor pushes the seeded bars, the
    /// still-forming period held back, as `seed_bars`, best-effort), then its live trend bars unless they stream
    /// already. Each snapshot of the forming period goes out as `forming_bar`, and a period closes when the next one's
    /// first snapshot arrives (`crate::feed::bar::TrendbarCloses`). A symbol not in the handshake's `SymbolsList` and
    /// an interval with no trend-bar period are `Unsupported`.
    fn borrow_subscribe(
        &self,
        stream: &DataClientBusStream,
        _: &str,
        joining: bool,
    ) -> Result<(), DataClientError> {
        let symbol_id = self.resolve_symbol(stream.symbol().as_str())?;
        match stream {
            DataClientBusStream::Top(_) if !joining => {
                self.send(ConnectionCommand::SubscribeSpots { symbol_id })
            }
            DataClientBusStream::Top(_) => Ok(()),
            DataClientBusStream::Bars(..) => {
                let period = period_of(stream).ok_or(DataClientError::Unsupported(
                    "interval has no cTrader trendbar period",
                ))?;
                let to_timestamp = now_ms();
                let from_timestamp =
                    to_timestamp - decode::trendbar_period_ms(period) * i64::from(SEED_BAR_COUNT);
                self.send(ConnectionCommand::GetTrendbars {
                    symbol_id,
                    period,
                    from_timestamp,
                    to_timestamp,
                    count: SEED_BAR_COUNT,
                })?;
                if joining {
                    return Ok(());
                }
                self.send(ConnectionCommand::SubscribeTrendbar { symbol_id, period })
            }
            // not-a-refusal: `wire` names no other stream
            _ => Err(DataClientError::Unsupported("ctrader serves spots and trend bars only")),
        }
    }

    /// The stream's last holder left: its unsubscribe (a dead actor thread is swallowed: a release never fails).
    fn borrow_unsubscribe(&self, stream: &DataClientBusStream, _: &str) {
        let Ok(symbol_id) = self.resolve_symbol(stream.symbol().as_str()) else { return };
        let cmd = match (stream, period_of(stream)) {
            (DataClientBusStream::Top(_), _) => ConnectionCommand::UnsubscribeSpots { symbol_id },
            (DataClientBusStream::Bars(..), Some(period)) => {
                ConnectionCommand::UnsubscribeTrendbar { symbol_id, period }
            }
            _ => return,
        };
        let _ = self.send(cmd);
    }

    /// The engine is going: nothing more reaches its holders, and on the data-only path the actor's handle sends
    /// `Shutdown` and joins it (a view leaves the socket to its owner).
    fn borrow_close(&self) {
        self.relay.detach();
        drop(self.owner.lock().unwrap_or_else(PoisonError::into_inner).take());
    }

    /// A trend-bar stream stands on its symbol's spots; one of an interval with no period stands on nothing (its
    /// subscribe is refused before any spot is written).
    fn requires(&self, stream: &DataClientBusStream) -> Option<DataClientBusStream> {
        period_of(stream).map(|_| DataClientBusStream::Top(stream.symbol()))
    }

    /// No stream says the socket's gaps: the actor marks them on each spot's tape (module doc).
    fn voice(&self, _: &DataClientBusStream) -> DataClientBusVoice {
        DataClientBusVoice::default()
    }
}

impl DataClientBusClientVenue for DataClientBusVenueCtrader {
    const DISPLAY: &'static str = "cTrader";
    const MARK_STREAMS_DEFAULT_ON: bool = false;
    /// The seed comes on the socket, answering the subscribe (`GetTrendbars`), never from REST.
    const SEEDS_BARS: bool = false;
    /// cTrader serves no book.
    const DEPTH_LEVELS: usize = 0;
    /// The spots price the symbol: a trend bar is no last-price snapshot.
    const BAR_CLOSE_TICK: bool = false;
}
