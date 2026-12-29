//! **Bybit on the one market-data engine** (`docs/decisions/0333-every-venues-market-data-runs-through-one-engine-and-every-book-seed-through-one-budget-per-ip.md`):
//! [`BybitBus`] is bybit's `vike_bridge_core::data_client::bus::engine::DataClientBusVenue` (and its session clients'
//! `DataClientBusClientVenue`). The gatewayhub runs ONE engine for bybit, and every session client and every tick pump
//! holds its streams on it: one socket, one book and one seed per stream however many hold it.
//!
//! What stays HERE is bybit's own, and only that:
//!
//! - **The route**: a stream dials the public socket of the book its user name's KEPT row names
//!   (`crate::feed`'s `feed_route` and `websocket_host`: spot, linear or inverse, decision 0290), and its topic names
//!   the venue's own name of it. The socket is STRICT (a topic on the wrong book is `handler not found`).
//! - **The topics**, one per class: the book `orderbook.200` (the DOM) and `orderbook.50` (the tick pump's shallow
//!   book), the top of book `orderbook.1`, the trades `publicTrade`, the bars `kline.<code>` and the mark `tickers`
//!   (`crate::feed::depth`'s depths).
//! - **The messages**: the dial is the socket alone, every topic is an `{"op":"subscribe","args":[…]}` message once it
//!   opens (and `unsubscribe` likewise), at most the row's `args_per_op` (10, spot's cap) topics each.
//! - **The reader**: a frame names its own `topic`; an acknowledgement or a pong (`op`) is the connection's; a refused
//!   subscribe (`success:false`) names no stream and is dropped, counted and said.
//! - **The decoders**: the book fold and its whole-book frame (`crate::feed::depth`), the level-1 top folded per topic
//!   (its last `u` and its two levels: a repeat is no quote), the trade tape, the kline (its `confirm` closes a bar)
//!   and the `tickers` mark with the funding its fields state, folded across the topic's snapshot and field-sparse
//!   deltas.
//! - **The seed**: none by REST. A book seeds from the `snapshot` frame its subscribe brings (a `Resubscribe` row);
//!   bybit's books carry no checksum, so the engine's timed re-seed (its `depth` row's 300 s) re-subscribes in place.
//! - **The bars' warm-up** (the newest klines by REST, the same route as the stream) and its words.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;
use vike_bridge_core::data_client::bus::client::DataClientBusClientVenue;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusFrame, DataClientBusStream, DataClientBusVenue,
    DataClientBusWire,
};
use vike_bridge_core::data_client::bus::seed::DataClientBusSnapshot;
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_bridge_core::feed_frame::FeedFrame;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketOptions;
use vike_bridge_core::websocket_session::spec::{self, WebsocketSessionKnobs};
use vike_data::market_data_limits::MarketDataClass;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2Book, Symbol};
use vike_utility::errors::CarriedRefusal;
use vike_utility::mutex::lock;
use vike_venues::venue_timings::{BYBIT, VenueTimingsDepth, VenueTimingsReconnect};
use vike_venues::venue_urls::{UrlRefusal, VenueUrls};

use super::depth::{
    DEPTH_LEVELS, DOM_DEPTH, PUMP_DEPTH, TOP_DEPTH, TopHeld, book_frame, book_topic, fold_books,
    top_quote, whole_book,
};
use super::mark::{TickerFunding, route_mark_value};
use super::tick::KEEPALIVE;
use super::tick::trades::route_trades_frame;
use super::{BybitUrlsFeed, SEED_LIMIT, VENUE, feed_route, should_pair_mark, websocket_host};
use crate::history::{fetch_klines_latest, interval_code};

/// **Bybit's half of its market-data engine** (the module doc): the public bases every stream dials or seeds from,
/// resolved ONCE from the venue's `live` rows (every account reads MAINNET market data, a demo one included), and the
/// funding fields of each `tickers` topic.
#[derive(Debug)]
pub struct BybitBus {
    hosts: BybitUrlsFeed,
    /// Each `tickers` topic's funding fields, folded across its snapshot and field-sparse deltas (keyed by the topic, so
    /// one per mark stream whoever holds it; a reconnect's fresh snapshot replaces it).
    funding: Mutex<HashMap<String, TickerFunding>>,
    /// Each `orderbook.1` topic's held top (`crate::feed::depth`'s `top_quote`), keyed by the topic likewise; forgotten
    /// when the topic is (re)subscribed or a holder joins it (`wire`, `subscribe_frame`).
    tops: Mutex<HashMap<String, TopHeld>>,
}

impl BybitBus {
    /// The venue half over bybit's address rows `urls`: the public bases are looked up here, ONCE, at `live`.
    ///
    /// # Errors
    /// The refusal naming the missing row: nothing is built, no stream can be dialled.
    pub fn new(urls: &VenueUrls) -> Result<Self, UrlRefusal> {
        Ok(BybitBus {
            hosts: BybitUrlsFeed::from_urls(urls)?,
            funding: Mutex::default(),
            tops: Mutex::default(),
        })
    }
}

/// Bybit's row at `n` streams per connection in every class, its other numbers the production row's
/// (`crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `BYBIT`, which the gatewayhub hands its engine): for a
/// test or a smoke that builds an engine with no gatewayhub.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn row_for_tests(n: usize) -> vike_data::market_data_limits::MarketDataLimits {
    use vike_data::market_data_limits::{
        MarketDataLimits, MarketDataOwnership, MarketDataSeed, MarketDataSubscribe,
    };
    MarketDataLimits {
        venue: VENUE.word(),
        ownership: MarketDataOwnership::Owned,
        subscribe: MarketDataSubscribe::InPlace,
        streams_per_connection: [Some(n); 4],
        max_connections: None,
        max_subscriptions: None,
        ceiling: None,
        dial_spacing: std::time::Duration::ZERO,
        args_per_op: 10,
        subscribe_pacing: None,
        seed: MarketDataSeed::Resubscribe,
        seed_budget_percent: 0,
        reseed_window: std::time::Duration::ZERO,
        poll: None,
    }
}

/// One `{"op":<op>,"args":[<topics>]}` message.
fn op_frame(op: &str, topics: &[&str]) -> String {
    serde_json::json!({ "op": op, "args": topics }).to_string()
}

impl DataClientBusVenue for BybitBus {
    const VENUE: vike_model::Venue = VENUE;
    const DIAL_CARRIES_STREAMS: bool = false;

    /// Every stream reads its KEPT row's book and name (`crate::feed`'s `feed_route`); a bar interval with no bybit code
    /// is refused before the route is read.
    ///
    /// ⚠ The engine asks this once per `hold`, and a holder that JOINS a running top stream is sent no subscribe and
    /// handed no quote (its `join` hands a joiner a book, never a quote): so a top's wire forgets the topic's held top,
    /// and the next frame (the venue's 3 s re-push of an unchanged book at the latest) quotes once more, to every holder.
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let code = match stream {
            DataClientBusStream::Bars(_, interval) => {
                Some(interval_code(&interval.to_string()).map_err(|refusal| refusal.carried())?)
            }
            _ => None,
        };
        let (wire, book) = feed_route(&self.hosts, stream.symbol().as_str())?;
        let name = match stream {
            DataClientBusStream::Book(_) => book_topic(DOM_DEPTH, &wire),
            DataClientBusStream::ShallowBook(_) => book_topic(PUMP_DEPTH, &wire),
            DataClientBusStream::Top(_) => book_topic(TOP_DEPTH, &wire),
            DataClientBusStream::Trades(_) => format!("publicTrade.{wire}"),
            DataClientBusStream::Bars(..) => format!("kline.{}.{wire}", code.unwrap_or_default()),
            DataClientBusStream::Mark(_) => format!("tickers.{wire}"),
        };
        if let DataClientBusStream::Top(_) = stream {
            lock(&self.tops).remove(&name);
        }
        Ok(DataClientBusWire { route: websocket_host(&self.hosts.ws, book), name })
    }

    /// The socket alone: every topic is a message once it opens.
    fn dial_url(&self, route: &str, _names: &[&str]) -> String {
        route.to_string()
    }

    /// A (re)subscribed `orderbook.1` topic forgets its held top, so the snapshot its subscribe brings quotes even when
    /// it repeats the last `u`: a reconnect's replay (and the stream's `Live` after a drop) hears the top at once.
    fn subscribe_frame(&self, names: &[&str], _id: u64) -> String {
        {
            let mut tops = lock(&self.tops);
            for name in names {
                tops.remove(*name);
            }
        }
        op_frame("subscribe", names)
    }

    fn unsubscribe_frame(&self, names: &[&str], _id: u64) -> String {
        op_frame("unsubscribe", names)
    }

    /// A data frame names its `topic` (first, as the venue sends it); an acknowledgement or a pong carries `op` and is
    /// the connection's own; a refused subscribe (`success:false`) names no stream.
    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        const TOPIC: &str = r#""topic":""#;
        if let Some(at) = frame.find(TOPIC) {
            let rest = &frame[at + TOPIC.len()..];
            if let Some(end) = rest.find('"') {
                return DataClientBusFrame::Stream(rest[..end].into());
            }
        }
        if frame.contains(r#""success":false"#) {
            DataClientBusFrame::Unnamed
        } else if frame.contains(r#""op":""#) {
            DataClientBusFrame::Control
        } else {
            DataClientBusFrame::Unnamed
        }
    }

    fn decode(
        &self,
        stream: &DataClientBusStream,
        _state: &mut DataClientBusDecoder,
        frame: &str,
        out: &mut dyn FnMut(DataClientEvent, u64),
    ) {
        match stream {
            DataClientBusStream::Top(_) => {
                let (DataClientBusFrame::Stream(topic), Some(book)) =
                    (self.frame_stream(frame), book_frame(frame))
                else {
                    return;
                };
                let quote = {
                    let mut tops = lock(&self.tops);
                    if !tops.contains_key(&*topic) {
                        tops.insert(topic.to_string(), TopHeld::default());
                    }
                    tops.get_mut(&*topic).and_then(|top| top_quote(top, &book))
                };
                if let Some(quote) = quote {
                    out(DataClientEvent::Quote(quote), 0);
                }
            }
            DataClientBusStream::Trades(_) => {
                if let FeedFrame::Data(prints) = route_trades_frame(frame) {
                    out(DataClientEvent::Trades(prints), 0);
                }
            }
            DataClientBusStream::Bars(..) => {
                if let FeedFrame::Data(kline) = super::bar::route_frame(frame) {
                    out(DataClientEvent::Bar(kline), 0);
                }
            }
            DataClientBusStream::Mark(symbol) => {
                let Ok(v) = serde_json::from_str::<Value>(frame) else { return };
                // The same `tickers` frame states the public funding rate and its next settlement.
                let topic = v.get("topic").and_then(Value::as_str).unwrap_or_default();
                let funding = {
                    let mut folds = lock(&self.funding);
                    if !folds.contains_key(topic) {
                        folds.insert(topic.to_string(), TickerFunding::default());
                    }
                    folds.get_mut(topic).and_then(|fold| fold.fold(&v, symbol.as_str()))
                };
                if let Some(funding) = funding {
                    out(DataClientEvent::Funding(funding), 0);
                }
                if let FeedFrame::Data(mark) = route_mark_value(&v) {
                    out(DataClientEvent::Mark(mark), 0);
                }
            }
            DataClientBusStream::Book(_) | DataClientBusStream::ShallowBook(_) => {}
        }
    }

    fn fold(&self, frame: &str, books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        fold_books(frame, books)
    }

    fn book_snapshot(&self, frame: &str) -> Option<(DataClientBusSnapshot, i64)> {
        whole_book(frame)
    }

    /// The venue's pump row (its watchdogs, its read poll, its reconnect ladder, its dial bound) with [`KEEPALIVE`]
    /// (bybit cuts a socket that does not ping within ~20 s); the engine writes the subscribes, so no per-session
    /// frame. A BOOK connection runs the venue's depth row (the 30 s dead-socket watchdog and the fixed 3 s backoff the
    /// book lanes ran before). Bybit documents no announced close: its sockets "may get disconnected at any time".
    fn session(
        &self,
        class: MarketDataClass,
        _route: &str,
    ) -> WebsocketSessionMarketOptions<'static> {
        let row = WebsocketSessionKnobs { subscribe_frame: false, ..spec::row(VENUE.word()) };
        let mut opts = row.opts(None, Some(KEEPALIVE));
        if class == MarketDataClass::Book {
            let depth = BYBIT.depth();
            opts.idle_threshold = Some(depth.idle_threshold());
            let backoff = depth.backoff();
            opts.backoff =
                VenueTimingsReconnect { initial: backoff, max: backoff, why: depth.backoff.why };
        }
        opts
    }

    fn depth_timings(&self) -> VenueTimingsDepth {
        BYBIT.depth()
    }
}

impl DataClientBusClientVenue for BybitBus {
    const DISPLAY: &'static str = "Bybit";
    /// This venue's mark wire is documented, so its mark stream ships ON; `venue.bybit.mark_streams = 0` turns it off
    /// (decision 0095).
    const MARK_STREAMS_DEFAULT_ON: bool = true;
    const DEPTH_LEVELS: usize = DEPTH_LEVELS;
    /// A dropped connection's bars are filled from `bars_seed`, ONE klines request (decision 0344); its pool meters no
    /// weight, so the fill passes the seed worker with no gate.
    const FILLS_BARS: bool = true;

    /// A perpetual, or a coin-margined dated contract by its kept row (`crate::feed`'s `should_pair_mark`).
    fn pairs_mark(&self, symbol: &str) -> bool {
        should_pair_mark(symbol)
    }

    /// An interval bybit has no kline code for (`crate::history`'s `interval_code`, the REST fetcher's own map).
    fn refuse_bars(&self, interval: &str) -> Result<(), CarriedRefusal> {
        interval_code(interval).map(|_| ()).map_err(|refusal| refusal.carried())
    }

    /// The newest [`SEED_LIMIT`] klines of the stream's own book (the route the stream dials), the in-progress candle
    /// last: the engine seeds the closed prefix and the forming tail.
    fn bars_seed(&self, symbol: Symbol, interval: BarInterval) -> Result<Vec<Bar>, String> {
        let (wire, book) = feed_route(&self.hosts, symbol.as_str())?;
        fetch_klines_latest(&self.hosts.history, &wire, &interval.to_string(), SEED_LIMIT, book)
    }
}

#[cfg(test)]
#[path = "bus_tests.rs"]
mod bus_tests;
