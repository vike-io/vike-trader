//! **OKX on the one market-data engine** (`docs/decisions/0333-every-venues-market-data-runs-through-one-engine-and-every-book-seed-through-one-budget-per-ip.md`):
//! [`OkxBus`] is okx's `vike_bridge_core::data_client::bus::engine::DataClientBusVenue` (and its session clients'
//! `DataClientBusClientVenue`). The gatewayhub runs ONE engine for okx, and every session client and every tick pump
//! holds its streams on it: one socket, one book and one seed per stream however many hold it.
//!
//! What stays HERE is okx's own, and only that:
//!
//! - **The route**: the candles ride the BUSINESS socket (the only one that serves `candle<bar>`), every other stream
//!   the PUBLIC one; a user name reads its KEPT row's instId (decision 0290: `BTCUSDT.P` is `BTC-USDT-SWAP`).
//! - **The names**: a stream's wire name is okx's own `arg` object, `{"channel":…,"instId":…}`: the book `books` (the
//!   DOM) and `books5` (the tick pump's shallow book), the top of book `bbo-tbt`, the trades `trades`, the candles
//!   `candle<bar>` and the mark `mark-price`, whose stream also holds its `funding-rate` twin (one subscribe names
//!   both; a funding frame names the mark stream it rides with).
//! - **The messages**: the dial is the socket alone, every stream is an `{"op":"subscribe","args":[…]}` message once it
//!   opens (and `unsubscribe` likewise), at most the row's `args_per_op` names each (okx caps a message at 64 KB, not at
//!   a count).
//! - **The reader**: a data frame names its stream in its `arg`; an `event` frame (an acknowledgement) and the raw
//!   `pong` are the connection's own; an `event:"error"` names no stream and is dropped, counted and said.
//! - **The decoders**: the `books` fold and the whole-book frames (`crate::feed::depth`), the `bbo-tbt` top read off
//!   its first levels, the trade tape, the candle (its `confirm` closes a bar), the mark and its funding.
//! - **The seed**: none by REST. A `books` book seeds from the snapshot its subscribe brings (a `Resubscribe` row) and,
//!   with no checksum, re-seeds on the engine's timer, batched per connection (the row's 20 s window, 100 names a
//!   message: 300 books on one connection spend at most 432 of okx's 480 subscribe operations an hour); a `books5`
//!   book is a whole book every push, never timed.
//! - **The candles' warm-up** (the newest closed candles by REST) and its words.

use std::borrow::Cow;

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
use vike_venues::venue_timings::{OKX, VenueTimingsDepth, VenueTimingsReconnect};
use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlRefusal, UrlType, VenueUrls};

use super::bar::SEED_LIMIT;
use super::depth::{DEPTH_LEVELS, DOM_CHANNEL, PUMP_CHANNEL, fold_books, whole_book};
use super::mark::{route_funding_value, route_mark_value};
use super::tick::trades::route_trades_frame;
use super::tick::{
    KEEPALIVE, PATH_WEBSOCKET_BUSINESS, PATH_WEBSOCKET_PUBLIC, PRODUCT_BUSINESS, feed_websocket,
    top_quote,
};
use super::{VENUE, market_service_upgrade_notice};
use crate::history::{bar_code, fetch_klines_latest};
use crate::instrument::{InstrumentType, inst_id_of};

/// The mark channel, and its funding twin on the same stream.
const MARK: &str = "mark-price";
const FUNDING: &str = "funding-rate";

/// **OKX's half of its market-data engine** (the module doc): the three addresses every stream dials or seeds from,
/// resolved ONCE from the venue's `live` public rows (a tier-less feed: a demo account's prices come from mainnet).
#[derive(Debug)]
pub struct OkxBus {
    /// The public socket (`crate::feed::tick`'s `feed_websocket` on the live `data` row plus `PATH_WEBSOCKET_PUBLIC`).
    public_websocket: String,
    /// The BUSINESS socket, the only one serving `candle<bar>` (`PATH_WEBSOCKET_BUSINESS` on the `business` row).
    business_websocket: String,
    /// The REST base the candles' warm-up reads `history-candles` on (the live `history` row).
    history_rest: String,
}

impl OkxBus {
    /// The venue half over okx's address rows `urls`.
    ///
    /// # Errors
    /// The lookup's refusal: nothing is built, and the caller says why.
    pub fn new(urls: &VenueUrls) -> Result<Self, UrlRefusal> {
        Ok(OkxBus {
            public_websocket: feed_websocket(urls, "", PATH_WEBSOCKET_PUBLIC)?,
            business_websocket: feed_websocket(urls, PRODUCT_BUSINESS, PATH_WEBSOCKET_BUSINESS)?,
            history_rest: urls
                .url(UrlType::Live, UrlChannel::History, UrlProtocol::Rest, "")?
                .to_string(),
        })
    }
}

/// OKX's row at `n` streams per connection in every class, its other numbers the production row's
/// (`crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `OKX`, which the gatewayhub hands its engine): for a test
/// or a smoke that builds an engine with no gatewayhub.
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
        args_per_op: 100,
        subscribe_pacing: None,
        seed: MarketDataSeed::Resubscribe,
        seed_budget_percent: 0,
        reseed_window: std::time::Duration::from_secs(20),
        poll: None,
    }
}

/// The wire name of `channel` on `inst`: okx's own `arg` object, as its frames spell it.
fn arg_name(channel: &str, inst: &str) -> String {
    format!(r#"{{"channel":"{channel}","instId":"{inst}"}}"#)
}

/// An `arg` object's channel and instId.
fn arg_parts(arg: &str) -> Option<(&str, &str)> {
    /// The string value after `key` in `arg`.
    fn value<'a>(arg: &'a str, key: &str) -> Option<&'a str> {
        let rest = &arg[arg.find(key)? + key.len()..];
        rest.find('"').map(|end| &rest[..end])
    }
    Some((value(arg, r#""channel":""#)?, value(arg, r#""instId":""#)?))
}

/// One `{"op":<op>,"args":[<names>]}` message; a mark stream names its funding twin too.
fn op_frame(op: &str, names: &[&str]) -> String {
    let mut args: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        args.push((*name).to_string());
        if let Some((MARK, inst)) = arg_parts(name) {
            args.push(arg_name(FUNDING, inst));
        }
    }
    format!(r#"{{"op":"{op}","args":[{}]}}"#, args.join(","))
}

impl DataClientBusVenue for OkxBus {
    const VENUE: vike_model::Venue = VENUE;
    const DIAL_CARRIES_STREAMS: bool = false;

    /// Every stream reads its KEPT row's instId (`crate::instrument`'s `inst_id_of`); a bar interval with no okx bar
    /// code is refused before the name is read.
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let channel = match stream {
            DataClientBusStream::Bars(_, interval) => Cow::Owned(format!(
                "candle{}",
                bar_code(&interval.to_string()).map_err(|refusal| refusal.carried())?
            )),
            DataClientBusStream::Book(_) => Cow::Borrowed(DOM_CHANNEL),
            DataClientBusStream::ShallowBook(_) => Cow::Borrowed(PUMP_CHANNEL),
            DataClientBusStream::Top(_) => Cow::Borrowed("bbo-tbt"),
            DataClientBusStream::Trades(_) => Cow::Borrowed("trades"),
            DataClientBusStream::Mark(_) => Cow::Borrowed(MARK),
        };
        let inst = inst_id_of(stream.symbol().as_str()).map_err(|refusal| refusal.carried())?;
        let route = match stream {
            DataClientBusStream::Bars(..) => &self.business_websocket,
            _ => &self.public_websocket,
        };
        Ok(DataClientBusWire { route: route.clone(), name: arg_name(&channel, &inst) })
    }

    /// The socket alone: every stream is a message once it opens.
    fn dial_url(&self, route: &str, _names: &[&str]) -> String {
        route.to_string()
    }

    fn subscribe_frame(&self, names: &[&str], _id: u64) -> String {
        op_frame("subscribe", names)
    }

    fn unsubscribe_frame(&self, names: &[&str], _id: u64) -> String {
        op_frame("unsubscribe", names)
    }

    /// An `event` frame (an acknowledgement) and the raw `pong` are the connection's own, an `event:"error"` names no
    /// stream; a data frame names its stream in its `arg`: the venue's own spelling borrowed, any other spelling of
    /// the same two fields named canonically, and a `funding-rate` frame its mark stream.
    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        if frame.starts_with(r#"{"event":"#) {
            return if frame.contains(r#""event":"error""#) {
                DataClientBusFrame::Unnamed
            } else {
                DataClientBusFrame::Control
            };
        }
        if frame == "pong" {
            return DataClientBusFrame::Control;
        }
        const ARG: &str = r#""arg":"#;
        let Some(at) = frame.find(ARG) else { return DataClientBusFrame::Unnamed };
        let rest = &frame[at + ARG.len()..];
        let Some(arg) = rest.find('}').map(|end| &rest[..=end]) else {
            return DataClientBusFrame::Unnamed;
        };
        let Some((channel, inst)) = arg_parts(arg) else { return DataClientBusFrame::Unnamed };
        if channel == FUNDING {
            return DataClientBusFrame::Stream(Cow::Owned(arg_name(MARK, inst)));
        }
        let canonical = arg.len() == arg_name("", "").len() + channel.len() + inst.len()
            && arg.starts_with(r#"{"channel":""#);
        DataClientBusFrame::Stream(if canonical {
            Cow::Borrowed(arg)
        } else {
            Cow::Owned(arg_name(channel, inst))
        })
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
                if let Some(quote) = top_quote(frame) {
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
                // The `funding-rate` twin states the public funding rate and its next settlement.
                if let Some(funding) = route_funding_value(&v, symbol.as_str()) {
                    out(DataClientEvent::Funding(funding), 0);
                } else if let FeedFrame::Data(mark) = route_mark_value(&v) {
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

    /// `books5` is a whole book every push: nothing for a timed re-seed to repair.
    fn timed_reseed(&self, stream: &DataClientBusStream) -> bool {
        !matches!(stream, DataClientBusStream::ShallowBook(_))
    }

    /// The venue's pump row (its watchdogs, its read poll, its reconnect ladder, its dial bound) with [`KEEPALIVE`] and
    /// the `64008` notice on every connection; the engine writes the subscribes, so no per-session frame. A BOOK
    /// connection runs the venue's depth row (the 30 s dead-socket watchdog and the fixed 3 s backoff the book lanes ran
    /// before).
    fn session(
        &self,
        class: MarketDataClass,
        _route: &str,
    ) -> WebsocketSessionMarketOptions<'static> {
        let row = WebsocketSessionKnobs { subscribe_frame: false, ..spec::row(VENUE.word()) };
        let mut opts = row.opts(None, Some(KEEPALIVE));
        opts.notice = Some(market_service_upgrade_notice);
        if class == MarketDataClass::Book {
            let depth = OKX.depth();
            opts.idle_threshold = Some(depth.idle_threshold());
            let backoff = depth.backoff();
            opts.backoff =
                VenueTimingsReconnect { initial: backoff, max: backoff, why: depth.backoff.why };
        }
        opts
    }

    fn depth_timings(&self) -> VenueTimingsDepth {
        OKX.depth()
    }
}

impl DataClientBusClientVenue for OkxBus {
    const DISPLAY: &'static str = "OKX";
    /// This venue's mark wire is documented, so its mark stream ships ON; `venue.okx.mark_streams = 0` turns it off
    /// (decision 0095).
    const MARK_STREAMS_DEFAULT_ON: bool = true;
    /// `history-candles` holds closed candles only: no forming tail to pop.
    const SEED_LAST_BAR_FORMING: bool = false;
    const DEPTH_LEVELS: usize = DEPTH_LEVELS;
    /// A dropped connection's bars are filled from `bars_seed`, ONE `history-candles` request (decision 0344): a hole
    /// longer than its [`SEED_LIMIT`] candles keeps its oldest part. Its pool meters no weight, so no gate.
    const FILLS_BARS: bool = true;

    /// A `*-SWAP` perpetual pairs the `mark-price` stream.
    ///
    /// SCOPE, deliberately narrow: OKX also publishes `mark-price` for DATED FUTURES (`BTC-USD-240329`) and for
    /// OPTIONS, and the decoder would handle those rows unchanged — the channel shape is identical. They are excluded
    /// because `*-SWAP` is the only contract class the rest of this bridge charts and values today; a dated-future or
    /// option position therefore keeps valuing through the resolver's bar-close rung. Widening this predicate needs no
    /// decoder change, only an instId classifier that does not mistake a SPOT pair (`BTC-USDT`, which has NO mark
    /// price) for a dated contract.
    ///
    /// `symbol` is a USER name (decision 0290): a perpetual is the one whose kept row's instId is a `*-SWAP`.
    fn pairs_mark(&self, symbol: &str) -> bool {
        inst_id_of(symbol)
            .is_ok_and(|inst| InstrumentType::of_inst_id(&inst) == Some(InstrumentType::Swap))
    }

    /// An interval okx has no bar code for (`crate::history`'s `bar_code`, the REST fetcher's own map).
    fn refuse_bars(&self, interval: &str) -> Result<(), CarriedRefusal> {
        bar_code(interval).map(|_| ()).map_err(|refusal| refusal.carried())
    }

    /// The newest [`SEED_LIMIT`] CLOSED candles of the stream's instId: `history-candles` is closed-only, so there is
    /// no forming tail; the WS `candle` channel delivers the in-progress bar.
    fn bars_seed(&self, symbol: Symbol, interval: BarInterval) -> Result<Vec<Bar>, String> {
        let inst = inst_id_of(symbol.as_str()).map_err(|refusal| refusal.to_string())?;
        fetch_klines_latest(&self.history_rest, &inst, &interval.to_string(), SEED_LIMIT)
    }
}

#[cfg(test)]
#[path = "bus_tests.rs"]
mod bus_tests;
