//! **Polymarket's market data on the one market-data engine** (decision 0333): [`PolymarketBus`], the venue half
//! (`vike_bridge_core::data_client::bus::engine::DataClientBusVenue`, and its session clients'
//! `DataClientBusClientVenue`). The gatewayhub runs ONE engine for the venue and every session client holds its
//! streams there; RTDS ([`rtds`]) is its own socket, not the engine's. What is Polymarket's, and only this:
//!
//! - **The address and the messages.** Every connection dials the CLOB market channel (`super::config`'s
//!   `market_websocket_url`: the venue's `venue_url` row plus `/ws/market`) through the venue's proxy-aware WS
//!   (`crate::transport::websocket_proxy`, the rows `declare_from_rows` handed over). A stream is ONE outcome token, its
//!   wire name the token id's decimal word; a connection carries one class (the book, the top, the trades), each on a
//!   route of its own over the same URL, up to its row's number of tokens (`vike-gatewayhub-client`'s `POLYMARKET`). A
//!   token joining or leaving an open connection is one `{"assets_ids":[...],"operation":"subscribe"|"unsubscribe"}`
//!   message in place, never a re-dial; the connection's first is the `market` subscription ([`frames`]' module doc,
//!   docs.polymarket.com's market channel). The keepalive is the text `PING` every 10 s, answered `PONG`; the pump row
//!   (`crates/vike-venues/src/venue_timings.rs`'s `POLYMARKET`) holds its cadence, the 30 s idle watchdog and the
//!   growing redial.
//! - **The reader**: a frame names its token by its `asset_id` (a `price_change` by its entry's), read after
//!   [`frames`] made the channel's frames one token's each; `PONG` is the connection's own.
//! - **The book** (a `Book` stream; `subscribe_book`): each `book` frame is a whole book, the seed its subscribe
//!   brings and a restatement after a trade (`book_snapshot`); a `price_change` folds its levels and a
//!   `tick_size_change` moves the book onto the venue's new tick (`fold`). There is no timed re-seed. Its grid is the
//!   token's tick, read by REST when a book lane subscribes (`book_grid`: the `/tick-size` point read, then the
//!   `/markets` walk, on the bounded [`feed_warmup_agent`]); a token whose tick cannot be read is refused in words,
//!   never folded on a guessed grid (owner, 2026-11-13). What the book says beside itself is [`book`]'s: the recorded
//!   `Snapshot`/`Delta`/anchor stream (the L2 archive) and the derived quote, each frame's records before its quote.
//! - **The top** (`subscribe_quotes`): the same fold on a book of the stream's own and the same derived quote.
//! - **The trades**: each `last_trade_price` is one print, `is_buyer_maker = !taker_is_buy.unwrap_or(true)` (a taker
//!   BUY means the resting side sold; no side is read as a taker buy).
//! - **The health**: a book's is the engine's (`GapStart` on a drop, `Live` at its first book after, `Stale` past the
//!   depth row's 300 s behind a live socket); a top and a trades stream say their drops and are `Live` at their first
//!   frame back (`live_at_frame`); the trades are `Stale` past [`FRESHNESS_THRESHOLD_TRADES`] with no print.
//! - **Timestamps**: every market-channel frame carries a top-level `timestamp` (epoch-ms, a string; measured
//!   2026-07-08), which a print, a record and a derived quote carry; a frame with none is stamped at receipt.

pub(crate) mod book;
pub(crate) mod decode;
pub(crate) mod depth;
pub mod frames;
pub mod rtds;
pub mod tap;

use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use vike_bridge_core::data_client::bus::client::DataClientBusClientVenue;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusDial, DataClientBusEngine, DataClientBusFrame,
    DataClientBusStream, DataClientBusVenue, DataClientBusVoice, DataClientBusWire, decoder_state,
};
use vike_bridge_core::data_client::bus::seed::DataClientBusSnapshot;
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_bridge_core::transport::UreqTransport;
use vike_bridge_core::websocket::WebsocketSessionUserStreamTungstenite;
use vike_bridge_core::websocket_session::market::{
    WebsocketSessionMarketOptions, WebsocketSessionMarketStream,
    WebsocketSessionMarketStreamTungstenite, connect_market_socket,
};
use vike_bridge_core::websocket_session::spec::{self, WebsocketSessionKnobs};
use vike_data::market_data_limits::{MarketDataClass, MarketDataLimits};
use vike_marketdata::{L2Book, Symbol, TickTrade};
use vike_model::{PolymarketTokenId, now_ms};
use vike_utility::errors::CarriedRefusal;
use vike_venues::venue_fields::{VenueFieldName, WS_TOKENS_PER_SOCKET};
use vike_venues::venue_timings::{POLYMARKET, VenueTimingsDepth};
use vike_venues::venue_urls::{UrlRefusal, VenueUrls};

use crate::instrument::properties::fetch_token_tick_size_while;
use crate::refusals::RefusalPolymarketFeed;
use book::{BookRecord, TopBook, levels, regrid, update_of};
use decode::MarketUpdate;
use frames::WebsocketSessionMarketStreamSplit;
use tap::{
    RawCaptureConfig, RawTap, RawTapHandle, RawTapOwner, WebsocketSessionMarketStreamTapped,
};

pub(crate) const VENUE: vike_model::Venue = vike_model::Venue::Polymarket;

/// The CLOB app-level keepalive payload (its 10 s cadence is the market lane's row). The server answers a non-JSON
/// text `"PONG"`, the connection's own frame. Public for the link harness, which holds the market lanes' sent frames to
/// it (`crates/vike-bridge-core/tests/link_conformance/market.rs`).
pub const PING_PAYLOAD: &str = "PING";

/// The trades stream's data freshness: `Stale` once no print came for this long behind a live socket. **Measured
/// 2026-07-11 via the Dublin route (24 markets, 20 min): only 2 prints arrived in all**, so no cutoff tells a quiet
/// market from a dead feed; 30 min is a coarse "no print in half an hour" backstop, disclose-only. (The book's 300 s,
/// the same sample's moderately active markets' worst gap, is its depth row's `freshness_threshold`.)
pub const FRESHNESS_THRESHOLD_TRADES: Duration = Duration::from_secs(1800);

/// Levels per side a DOM is handed: the datahub's own per-subscriber ceiling
/// (`crates/vike-datahub-client/src/market.rs`'s `MARKET_DATA_DEPTH_LEVELS_CEILING`). The caps row serves no depth
/// lane today, so no DOM holds one.
const DEPTH_LEVELS: usize = 200;

/// The book's route, the top's and the trades': ONE class a connection, all over the same market channel.
const ROUTE_BOOK: &str = "polymarket-book";
const ROUTE_TOP: &str = "polymarket-top";
const ROUTE_TRADES: &str = "polymarket-trades";

/// **How many tokens one connection carries, from `venue.polymarket.ws_tokens_per_socket`** as the composition root
/// read it from the settings database (decision 0095: the feeds read no environment for it): `None` when unset,
/// unparseable or zero, and the engine row's number stands (`vike-gatewayhub-client`'s `POLYMARKET`). `get` answers a
/// field name.
#[must_use]
pub fn tokens_per_socket(get: impl Fn(&VenueFieldName) -> Option<String>) -> Option<usize> {
    get(&WS_TOKENS_PER_SOCKET)
        .and_then(|v| super::config::first_token(&v).parse::<usize>().ok())
        .filter(|k| *k >= 1)
}

/// Wall-clock ceiling on ONE REST request of the tick read a book lane's subscribe makes ([`PolymarketBus`]'s
/// `book_grid`), and on the whole read: no request starts once this long has passed since the read began, so the
/// subscribe waits two windows at most (the request in flight at the bound included).
///
/// **Why this venue needed its own number.** The read rode `crate::transport::agent()`, whose
/// [`crate::transport::REST_TIMEOUT`] is 30 s, the ORDER path's budget, and one token's read is up to
/// `1 + TICK_SIZE_LOOKUP_MAX_PAGES` (51) requests when the point read fails.
///
/// **Ten seconds, the same window as the dial** (`vike_bridge_core::websocket_session::spec`'s `CONNECT_10S`) and as
/// binance's two REST rungs (`crates/bridges/binance/src/family/feed/tick/trades.rs`'s `WARMUP_TIMEOUT`,
/// `crates/bridges/binance/src/family/feed/tick/mod.rs`'s `DEPTH_SEED_TIMEOUT`), generous for a proxied round trip
/// through the SOCKS tunnel to Dublin.
///
/// **What a timeout costs:** no tick, exactly what a REST failure gives, sooner: the subscribe is refused in words and
/// a later one reads again. Never a guessed tick (owner, 2026-11-13).
pub(crate) const FEED_WARMUP_TIMEOUT: Duration = Duration::from_secs(10);

/// The agent the tick read rides: a named rung so its bound is OBSERVABLE (`agent.config().timeouts().global`), built
/// through `crate::transport::agent_with_timeout` so it keeps the SOCKS proxy arm every Polymarket lane needs (a
/// hand-rolled `ureq::Agent` would dial direct from a geo-blocked box and read no tick at all). See
/// `the_feed_warmup_runs_on_a_bounded_agent_not_the_order_paths`.
pub(crate) fn feed_warmup_agent() -> ureq::Agent {
    crate::transport::agent_with_timeout(FEED_WARMUP_TIMEOUT)
}

/// **Test support: polymarket's engine row at `n` tokens a connection**: the gatewayhub's (the one table,
/// `crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `POLYMARKET`, whose own test pins its numbers; today
/// `50`) for a suite or a harness that builds an engine with no gatewayhub.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn engine_row_for_tests(n: usize) -> MarketDataLimits {
    use vike_data::market_data_limits::{MarketDataOwnership, MarketDataSeed, MarketDataSubscribe};
    MarketDataLimits {
        venue: "polymarket",
        ownership: MarketDataOwnership::Owned,
        subscribe: MarketDataSubscribe::InPlace,
        streams_per_connection: [Some(n), Some(n), Some(n), None],
        max_connections: None,
        max_subscriptions: None,
        ceiling: None,
        dial_spacing: Duration::ZERO,
        args_per_op: n,
        subscribe_pacing: None,
        seed: MarketDataSeed::Resubscribe,
        seed_budget_percent: 0,
        reseed_window: Duration::ZERO,
        poll: None,
    }
}

/// A token's tick, read for a book lane (`None`: none could be read).
type TickRead = Arc<dyn Fn(PolymarketTokenId) -> Option<f64> + Send + Sync>;

/// **Polymarket on the one market-data engine** (the module doc): the market channel's address, the tick read, and the
/// raw-frame tap when capture is on.
pub struct PolymarketBus {
    /// The market channel every connection dials.
    market_websocket: String,
    /// A token's tick for a book lane: the REST read ([`PolymarketBus::new`]), or a test's.
    tick_read: TickRead,
    /// Raw-frame capture: the hot handle each connection's tap holds, and the writer, let go with the bus (after every
    /// connection thread that fed it). `None` unless [`PolymarketBus::with_raw_capture`].
    raw_tap: Option<Arc<RawTapHandle>>,
    _raw_tap_owner: Mutex<Option<RawTapOwner>>,
}

impl PolymarketBus {
    /// The venue half over its address rows `urls` (`VenueSettings::urls`): the market channel and the CLOB (the tick
    /// read), at type `live`. Dials nothing.
    ///
    /// # Errors
    /// A row it dials is missing ([`UrlRefusal`]).
    pub fn new(urls: &VenueUrls) -> Result<Self, UrlRefusal> {
        let market_websocket = super::config::market_websocket_url(urls)?;
        let clob = super::config::clob_base(urls)?.to_string();
        // The tunnel the REST lane rides, resolved when the bus is built (after the root declared the egress).
        let transport = UreqTransport::with_agent(VENUE.word(), feed_warmup_agent());
        let tick_read: TickRead = Arc::new(move |token| {
            let until = Instant::now() + FEED_WARMUP_TIMEOUT;
            fetch_token_tick_size_while(&transport, &clob, token, &|| Instant::now() < until)
        });
        Ok(Self { market_websocket, tick_read, raw_tap: None, _raw_tap_owner: Mutex::new(None) })
    }

    /// The bus reading each token's tick through `read` (a test's: no REST).
    #[must_use]
    pub fn with_tick_read(
        mut self,
        read: impl Fn(PolymarketTokenId) -> Option<f64> + Send + Sync + 'static,
    ) -> Self {
        self.tick_read = Arc::new(read);
        self
    }

    /// Raw-frame capture ON: a [`RawTap`] writer each connection's tap tees its frames to, as the venue sent them,
    /// keyed by the connection (`conn-<n>`, every token it carries interleaved). No root turns it on.
    ///
    /// # Errors
    /// The writer could not start.
    pub fn with_raw_capture(mut self, config: RawCaptureConfig) -> std::io::Result<Self> {
        let (handle, owner) = RawTap::spawn(config)?;
        self.raw_tap = Some(handle);
        self._raw_tap_owner = Mutex::new(Some(owner));
        Ok(self)
    }

    /// The engine of this venue on its `row` (`vike-gatewayhub-client`'s `POLYMARKET`), dialling for real
    /// ([`Self::market_dial`]) on the wall clock.
    ///
    /// # Errors
    /// A row the engine does not serve, in words.
    pub fn engine(self, row: MarketDataLimits) -> Result<DataClientBusEngine<Self>, String> {
        let dial = self.market_dial();
        DataClientBusEngine::with_dial(self, row, dial, Arc::new(now_ms))
    }

    /// The production dial: the shared bounded dial through the venue's WS egress, the raw-frame tap, and the frames
    /// made the engine's ([`split_dial`]).
    #[must_use]
    pub fn market_dial(&self) -> DataClientBusDial {
        let (tap, dials) = (self.raw_tap.clone(), AtomicU64::new(0));
        split_dial(Arc::new(move |url, opts| {
            let proxy = crate::transport::websocket_proxy();
            let socket = connect_market_socket(
                url,
                opts.read_timeout,
                opts.connect_timeout,
                proxy.as_ref(),
            )?;
            let stream = WebsocketSessionMarketStreamTungstenite::new(
                WebsocketSessionUserStreamTungstenite(socket),
            );
            let label = format!("conn-{}", dials.fetch_add(1, Ordering::Relaxed));
            let tapped = WebsocketSessionMarketStreamTapped::new(stream, tap.clone(), label);
            Ok(Box::new(tapped) as Box<dyn WebsocketSessionMarketStream + Send>)
        }))
    }
}

/// `inner`'s connections, each read and written as the venue's one-token frames and subscribe forms
/// ([`frames::WebsocketSessionMarketStreamSplit`]): the production dial's last layer, and a test's over a fake wire.
#[must_use]
pub fn split_dial(inner: DataClientBusDial) -> DataClientBusDial {
    Arc::new(move |url, opts| {
        let stream = inner(url, opts)?;
        Ok(Box::new(WebsocketSessionMarketStreamSplit::new(stream))
            as Box<dyn WebsocketSessionMarketStream + Send>)
    })
}

/// The outcome token `symbol` names, or the venue's refusal of it.
fn token_of(symbol: Symbol) -> Result<PolymarketTokenId, CarriedRefusal> {
    PolymarketTokenId::from_word(symbol.as_str()).map_err(|why| {
        let (symbol, why) = (symbol.as_str().to_string(), why.to_string());
        RefusalPolymarketFeed::NotAToken { symbol, why }.carried()
    })
}

/// The `{"assets_ids":[...],"operation":...}` message of `names` (the module doc).
fn operation(names: &[&str], operation: &str) -> String {
    serde_json::json!({ "assets_ids": names, "operation": operation }).to_string()
}

impl DataClientBusVenue for PolymarketBus {
    const VENUE: vike_model::Venue = VENUE;
    const DIAL_CARRIES_STREAMS: bool = false;

    /// A token's book, top or trades, on the class's route; the venue serves no bars and no mark.
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let route = match stream {
            DataClientBusStream::Book(_) | DataClientBusStream::ShallowBook(_) => ROUTE_BOOK,
            DataClientBusStream::Top(_) => ROUTE_TOP,
            DataClientBusStream::Trades(_) => ROUTE_TRADES,
            DataClientBusStream::Bars(..) | DataClientBusStream::Mark(_) => {
                // not-a-refusal: the caps row refuses bars before the engine, and the venue pairs no mark
                return Err("polymarket serves ticks: no bars or mark stream".into());
            }
        };
        let name = token_of(stream.symbol())?.word();
        Ok(DataClientBusWire { route: route.to_string(), name })
    }

    /// The market channel: its tokens are subscribed by message.
    fn dial_url(&self, _route: &str, _names: &[&str]) -> String {
        self.market_websocket.clone()
    }

    fn subscribe_frame(&self, names: &[&str], _id: u64) -> String {
        operation(names, "subscribe")
    }

    fn unsubscribe_frame(&self, names: &[&str], _id: u64) -> String {
        operation(names, "unsubscribe")
    }

    /// The module doc's reader: the frame's `asset_id`, or its first `price_changes` entry's.
    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        let Ok(v) = serde_json::from_str::<Value>(frame) else {
            return DataClientBusFrame::Control;
        };
        let asset = v
            .get("asset_id")
            .or_else(|| v.get("price_changes")?.get(0)?.get("asset_id"))
            .and_then(Value::as_str);
        match asset {
            Some(asset) if !asset.is_empty() => {
                DataClientBusFrame::Stream(Cow::Owned(asset.into()))
            }
            _ => DataClientBusFrame::Unnamed,
        }
    }

    /// The top's derived quote (its own book, [`book::TopBook`]) and the trades' prints.
    fn decode(
        &self,
        stream: &DataClientBusStream,
        state: &mut DataClientBusDecoder,
        frame: &str,
        out: &mut dyn FnMut(DataClientEvent, u64),
    ) {
        let Ok(v) = serde_json::from_str::<Value>(frame) else { return };
        match stream {
            DataClientBusStream::Top(_) => {
                if let Some(top) = decoder_state::<TopBook>(state) {
                    top.frame(&v, out);
                }
            }
            DataClientBusStream::Trades(_) => {
                let Some(MarketUpdate::LastTrade { price, size, taker_is_buy, ts, .. }) =
                    update_of(&v)
                else {
                    return;
                };
                let trade = TickTrade {
                    timestamp: ts.unwrap_or_else(now_ms),
                    local_timestamp: now_ms(),
                    price,
                    size,
                    is_buyer_maker: !taker_is_buy.unwrap_or(true),
                    symbol: Symbol::default(),
                };
                out(DataClientEvent::Trade(trade), 0);
            }
            _ => {}
        }
    }

    /// A `price_change`'s levels, and a `tick_size_change` that moves the book onto the venue's new tick.
    fn fold(&self, frame: &str, books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        let Ok(v) = serde_json::from_str::<Value>(frame) else {
            return WebsocketSessionDepthOperation::Ignored;
        };
        match update_of(&v) {
            Some(MarketUpdate::PriceChange { changes, ts, .. }) => {
                let (bids, asks) = levels(&changes);
                for book in books.iter_mut() {
                    // The frames carry no sequence: each fold is the book's next.
                    let seq = book.last_sequence + 1;
                    book.apply_delta(seq, &bids, &asks);
                }
                WebsocketSessionDepthOperation::Updated(ts.unwrap_or(0))
            }
            Some(MarketUpdate::TickSize { tick_size, ts, .. }) => {
                let mut moved = false;
                for book in books.iter_mut().filter(|b| b.tick_size != tick_size) {
                    regrid(book, tick_size);
                    moved = true;
                }
                if moved {
                    WebsocketSessionDepthOperation::Updated(ts.unwrap_or(0))
                } else {
                    WebsocketSessionDepthOperation::Ignored
                }
            }
            _ => WebsocketSessionDepthOperation::Ignored,
        }
    }

    /// Every `book` frame is a whole book, at its venue time.
    fn book_snapshot(&self, frame: &str) -> Option<(DataClientBusSnapshot, i64)> {
        let v = serde_json::from_str::<Value>(frame).ok()?;
        let Some(MarketUpdate::Book { book, ts }) = update_of(&v) else { return None };
        Some(((0, book.bids, book.asks), ts.unwrap_or(0)))
    }

    /// A book is a whole book at each subscribe and after each trade: none re-seeds on a timer.
    fn timed_reseed(&self, _stream: &DataClientBusStream) -> bool {
        false
    }

    /// The record and the derived quote ([`book::BookRecord`]).
    fn book_events(
        &self,
        _stream: &DataClientBusStream,
        state: &mut DataClientBusDecoder,
        frame: &str,
        book: &L2Book,
        out: &mut dyn FnMut(DataClientEvent),
    ) {
        let Ok(v) = serde_json::from_str::<Value>(frame) else { return };
        if let Some(record) = decoder_state::<BookRecord>(state) {
            record.frame(&v, book, out);
        }
    }

    /// The venue's pump row and its `PING`, every class alike; the CLOB documents no announced close.
    fn session(
        &self,
        _class: MarketDataClass,
        _route: &str,
    ) -> WebsocketSessionMarketOptions<'static> {
        let row = WebsocketSessionKnobs { subscribe_frame: false, ..spec::row(VENUE.word()) };
        row.opts(None, Some(PING_PAYLOAD))
    }

    fn depth_timings(&self) -> VenueTimingsDepth {
        POLYMARKET.depth()
    }

    /// A top and a trades stream say their drops and are `Live` at their first frame back; the trades also age.
    fn voice(&self, stream: &DataClientBusStream) -> DataClientBusVoice {
        match stream {
            DataClientBusStream::Top(_) => {
                DataClientBusVoice { gaps: true, live_at_frame: true, ..Default::default() }
            }
            DataClientBusStream::Trades(_) => DataClientBusVoice {
                gaps: true,
                freshness: Some(FRESHNESS_THRESHOLD_TRADES),
                live_at_frame: true,
                ..Default::default()
            },
            _ => DataClientBusVoice::default(),
        }
    }
}

impl DataClientBusClientVenue for PolymarketBus {
    const DISPLAY: &'static str = "Polymarket";
    const MARK_STREAMS_DEFAULT_ON: bool = false;
    const SEEDS_BARS: bool = false;
    const DEPTH_LEVELS: usize = DEPTH_LEVELS;

    /// The token's tick, read by REST ([`FEED_WARMUP_TIMEOUT`] bounds it); none read is the refusal.
    fn book_grid(&self, symbol: Symbol) -> Result<Option<f64>, CarriedRefusal> {
        let token = token_of(symbol)?;
        match (self.tick_read)(token) {
            Some(tick) => Ok(Some(tick)),
            None => Err(RefusalPolymarketFeed::NoTick { token: token.word() }.carried()),
        }
    }
}

#[path = "feed_tests.rs"]
#[cfg(test)]
mod feed_tests;

#[path = "warmup_bound_tests.rs"]
#[cfg(test)]
mod warmup_bound_tests;
