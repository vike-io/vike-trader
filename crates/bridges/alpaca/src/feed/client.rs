//! [`DataClientSpecAlpaca`]: alpaca's market data as a venue of the ONE market-data engine
//! (`vike_bridge_core::data_client::bus::engine`'s `DataClientBusEngine`, decision 0333). A session's client is the
//! engine's `DataClientBusClient` over it, which the gatewayhub builds on the account's one engine
//! (`crates/vike-gatewayhub/src/data/credentialed.rs`'s `build_credentialed`).
//!
//! What stays alpaca's, and only this:
//! - **its route and its names**: a stream's route is the WS address of its kept row's class
//!   ([`StreamRoute::for_class`]: one socket per stream, a second gets `406`), its wire name `{channel}:{wire}` in the
//!   venue's spelling (`quotes:BTC/USD`), so a frame is routed by its own `T` and `S`;
//! - **its one socket per route**: the row's `ONE_CONNECTION` puts bars, quotes and trades of a route on ONE
//!   connection, each class on its own number (the gatewayhub's `ALPACA_ROW`);
//! - **its dial** (`crate::feed::connection`'s `route_dial`): the OAuth Bearer this seam mints for itself, the bounded
//!   dial and the auth frame, and a stream that splits a batch frame into one message a frame;
//! - **its messages and its reader**: one incremental `subscribe`/`unsubscribe` frame a key, and the `T`/`S` reader;
//!   a venue `error` frame is said once in the journal, and a `402`, `406` or `409` ends the connection in the venue's
//!   word (`DataClientBusEnd::Answered`: its quotes say `Stale`, never a gap, decision 0336), any other is the
//!   engine's `Refused` (the connection stays);
//! - **its decoders and the one price check** (owner ruling B-11): a one-sided, crossed or non-finite quote is
//!   dropped here, a print with no positive, finite price and size by the engine's trade guard; a bar's close is this
//!   venue's last-price snapshot (`bar_close_tick`, ahead of the bar: alpaca streams no mark).
//!
//! The engine owns the rest: holders per stream, the placement on the route's one connection, the replay of a
//! connection's streams after a reconnect (each its own `subscribe`), the pump row's watchdogs and its fixed 3 s
//! redial, the status line (`LIVE · Alpaca`, `{key} ws error (reconnecting): …`) and a quote stream's gaps
//! (`GapStart` on `quotes` and as the quote tape's hole on a transport end, `Live` before its first quote after).

use std::sync::Arc;

use vike_bridge_core::data_client::bus::client::DataClientBusClientVenue;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusDial, DataClientBusEnd, DataClientBusEngine,
    DataClientBusFrame, DataClientBusStream, DataClientBusVenue, DataClientBusWire,
};
use vike_bridge_core::data_client::bus::quote_prices_hold;
use vike_bridge_core::data_client::event::{BarKline, DataClientEvent};
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketOptions;
use vike_bridge_core::websocket_session::spec;
use vike_data::market_data_limits::{MarketDataClass, MarketDataLimits};
use vike_marketdata::L2Book;
use vike_marketdata::interval::BarInterval;
use vike_utility::errors::CarriedRefusal;
use vike_venues::venue_timings::{VenueTimingsDepth, VenueTimingsValue};

use super::connection::route_dial;
use super::decode::{FeedMessage, decode_control_errors, decode_websocket_message};
use super::{StreamRoute, VENUE, Verb, class_of, websocket_url};
use crate::config::AlpacaConfig;
use crate::refusals::RefusalAlpacaFeed;
use crate::transport::sign::TokenSource;

/// The name the status line speaks: `connecting to Alpaca…`, `LIVE · Alpaca`.
const DISPLAY: &str = "Alpaca";

/// The venue codes of an `error` frame after which alpaca closes the socket, each the venue's ANSWER (this crate's
/// notes, verified live 2026-07-14): `402 auth failed`, `406 connection limit exceeded`, `409 insufficient
/// subscription`. The connection ends on the frame in the venue's word, so its quotes say `Stale` (decision 0336).
const ANSWERED_ENDS: [u64; 3] = [402, 406, 409];

/// Alpaca serves no book, so the engine reads this depth row only for a refusal's backoff, which no alpaca answer asks
/// for (the venue's error frames name no stream); its numbers are the pump row's.
const NO_BOOK: VenueTimingsDepth = VenueTimingsDepth {
    idle_threshold: VenueTimingsValue::secs(
        180,
        "alpaca serves no book: the pump row's idle bound",
    ),
    freshness_threshold: VenueTimingsValue::secs(
        180,
        "alpaca serves no book: the pump row's idle bound",
    ),
    reseed_interval: None,
    backoff: VenueTimingsValue::secs(3, "alpaca serves no book: the pump row's fixed redial"),
};

/// Alpaca's market-data source: the OAuth token this seam mints for itself (its own lifecycle, the crate's `CLAUDE.md`)
/// and the data WS host. The client is the engine's `DataClientBusClient` over [`Self::engine`].
pub struct DataClientSpecAlpaca {
    token: Arc<TokenSource>,
    data_websocket: String,
}

impl DataClientSpecAlpaca {
    pub fn new(config: AlpacaConfig) -> Self {
        let token = Arc::new(TokenSource::new(
            config.client_id.expose().clone(),
            config.client_secret.expose().clone(),
            config.hosts.authx.to_string(),
        ));
        Self { token, data_websocket: config.hosts.data_websocket.to_string() }
    }

    /// The account's ONE engine on `limits` (the gatewayhub's `ALPACA_ROW`), dialling through this seam's own dial
    /// (`crate::feed::connection`'s `route_dial`) on the wall clock.
    ///
    /// # Errors
    /// A row the engine does not serve, in its words.
    pub fn engine(self, limits: MarketDataLimits) -> Result<DataClientBusEngine<Self>, String> {
        let dial = route_dial(Arc::clone(&self.token));
        DataClientBusEngine::with_dial(self, limits, dial, Arc::new(vike_model::now_ms))
    }

    /// This seam's dial: the Bearer, the bounded dial, the auth frame (a test builds an engine over another).
    #[must_use]
    pub fn dial(&self) -> DataClientBusDial {
        route_dial(Arc::clone(&self.token))
    }
}

/// The verb and the venue's spelling a wire name `{channel}:{wire}` carries.
fn parse_name(name: &str) -> Option<(Verb, &str)> {
    let (channel, wire) = name.split_once(':')?;
    Some((Verb::of_channel(channel)?, wire))
}

/// The wire name of `verb` on the venue's spelling `wire`.
fn name_of(verb: Verb, wire: &str) -> String {
    format!("{}:{wire}", verb.channel())
}

/// The first message of a frame (the dial's stream hands the engine one message a frame).
fn first_message(frame: &str) -> Option<serde_json::Value> {
    let parsed: serde_json::Value = serde_json::from_str(frame).ok()?;
    match parsed {
        serde_json::Value::Array(mut messages) if !messages.is_empty() => {
            Some(messages.swap_remove(0))
        }
        serde_json::Value::Object(_) => Some(parsed),
        _ => None,
    }
}

impl DataClientBusVenue for DataClientSpecAlpaca {
    const VENUE: vike_model::Venue = VENUE;
    /// The socket's address is the route alone: every key is one `subscribe` message once it is open.
    const DIAL_CARRIES_STREAMS: bool = false;
    /// Alpaca allows ONE connection per key per stream (a second gets `406`): bars, quotes and trades of a route share
    /// it.
    const ONE_CONNECTION: bool = true;

    /// The USER name's kept row decides the class, the route and the venue's spelling (decision 0290). A name with no
    /// row, a class alpaca streams nothing for, and a lane it does not serve are refused in words, nothing dialled.
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let verb = match stream {
            DataClientBusStream::Top(_) => Verb::Quotes,
            DataClientBusStream::Trades(_) => Verb::Trades,
            DataClientBusStream::Bars(_, interval) if *interval == one_minute() => Verb::Bars,
            DataClientBusStream::Bars(..) => {
                return Err(RefusalAlpacaFeed::BarsOnlyOneMinute.carried());
            }
            DataClientBusStream::Book(_) | DataClientBusStream::ShallowBook(_) => {
                let lane = "book".to_string();
                return Err(RefusalAlpacaFeed::NoLane { lane }.carried());
            }
            DataClientBusStream::Mark(_) => {
                let lane = "mark".to_string();
                return Err(RefusalAlpacaFeed::NoLane { lane }.carried());
            }
        };
        let (class, wire) =
            class_of(stream.symbol().as_str()).map_err(|refusal| refusal.carried())?;
        let route = StreamRoute::for_class(class)
            .ok_or_else(|| RefusalAlpacaFeed::ClassNotStreamed.carried())?;
        Ok(DataClientBusWire {
            route: websocket_url(&self.data_websocket, route),
            name: name_of(verb, &wire),
        })
    }

    /// The route IS the stream's address.
    fn dial_url(&self, route: &str, _names: &[&str]) -> String {
        route.to_string()
    }

    /// One key a message (the row's `args_per_op` is 1).
    fn subscribe_frame(&self, names: &[&str], _id: u64) -> String {
        action_frame("subscribe", names)
    }

    fn unsubscribe_frame(&self, names: &[&str], _id: u64) -> String {
        action_frame("unsubscribe", names)
    }

    /// A message's `T` and `S`: a quote, a print or a bar of its key; an ack is the connection's; an `error` is said in
    /// the journal, and ends the connection in the venue's word where alpaca closes the socket after it.
    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        let Some(message) = first_message(frame) else { return DataClientBusFrame::Unnamed };
        let kind = message.get("T").and_then(serde_json::Value::as_str).unwrap_or_default();
        let symbol = message.get("S").and_then(serde_json::Value::as_str);
        let verb = match kind {
            "q" => Verb::Quotes,
            "t" => Verb::Trades,
            "b" => Verb::Bars,
            "success" | "subscription" => return DataClientBusFrame::Control,
            "error" => return error_frame(frame),
            _ => return DataClientBusFrame::Unnamed,
        };
        match symbol {
            Some(wire) => DataClientBusFrame::Stream(name_of(verb, wire).into()),
            None => DataClientBusFrame::Unnamed,
        }
    }

    /// The message of `stream`'s key, through the one price check; the engine stamps a quote's receipt and a print's,
    /// and its trade guard drops a print with no positive, finite price and size.
    fn decode(
        &self,
        stream: &DataClientBusStream,
        _state: &mut DataClientBusDecoder,
        frame: &str,
        out: &mut dyn FnMut(DataClientEvent, u64),
    ) {
        // The prefix names the feed and changes nothing of the mapping (`decode_websocket_message`'s doc).
        for message in decode_websocket_message('c', frame) {
            match (stream, message) {
                (DataClientBusStream::Top(_), FeedMessage::Quote { q, .. })
                    if quote_prices_hold(&q) =>
                {
                    out(DataClientEvent::Quote(q), 0);
                }
                (DataClientBusStream::Trades(_), FeedMessage::Trade { t, .. }) => {
                    out(DataClientEvent::Trade(t), 0);
                }
                (DataClientBusStream::Bars(..), FeedMessage::Bar { bar, closed, .. }) => {
                    out(DataClientEvent::Bar(BarKline { bar, closed }), 0);
                }
                _ => {}
            }
        }
    }

    /// Alpaca serves no book.
    fn fold(&self, _frame: &str, _books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        WebsocketSessionDepthOperation::Ignored
    }

    /// The pump row (the 10 s bounded dial, the 180 s idle bound judged on the socket's liveness, its pings answered,
    /// the fixed 3 s redial), every class alike.
    fn session(
        &self,
        _class: MarketDataClass,
        _route: &str,
    ) -> WebsocketSessionMarketOptions<'static> {
        spec::row(VENUE.word()).opts(None, None)
    }

    fn depth_timings(&self) -> VenueTimingsDepth {
        NO_BOOK
    }
}

impl DataClientBusClientVenue for DataClientSpecAlpaca {
    const DISPLAY: &'static str = DISPLAY;
    /// alpaca streams no mark: a bar's close is its last-price snapshot.
    const MARK_STREAMS_DEFAULT_ON: bool = false;
    /// No REST warm-up: a lane starts at its first live bar, as it always did.
    const SEEDS_BARS: bool = false;
    /// Alpaca serves no book (its caps row refuses depth first).
    const DEPTH_LEVELS: usize = 0;

    /// The WS serves fixed 1-minute bars only.
    fn refuse_bars(&self, interval: &str) -> Result<(), CarriedRefusal> {
        if interval == "1m" { Ok(()) } else { Err(RefusalAlpacaFeed::BarsOnlyOneMinute.carried()) }
    }
}

/// The one bar interval alpaca streams.
fn one_minute() -> BarInterval {
    BarInterval::Time { count: 1, unit: vike_marketdata::interval::TimeUnit::Minute }
}

/// The `{"action":<action>,"<channel>":["<wire>",..]}` frame of `names` (`{channel}:{wire}` each), every channel's
/// list in one frame; the channel key is dynamic, so it is built on a `Map` rather than via `json!`.
pub(super) fn action_frame(action: &str, names: &[&str]) -> String {
    let mut frame = serde_json::Map::new();
    frame.insert("action".to_string(), serde_json::Value::String(action.to_string()));
    for (verb, wire) in names.iter().filter_map(|name| parse_name(name)) {
        let list =
            frame.entry(verb.channel()).or_insert_with(|| serde_json::Value::Array(Vec::new()));
        if let serde_json::Value::Array(list) = list {
            list.push(serde_json::Value::String(wire.to_string()));
        }
    }
    serde_json::Value::Object(frame).to_string()
}

/// A venue `error` frame: said once in the journal, in the venue's own words (no credential travels in them), then
/// the end of the connection in the venue's word where alpaca closes the socket after it, else a refusal the
/// connection outlives.
fn error_frame(frame: &str) -> DataClientBusFrame<'static> {
    let errors = decode_control_errors(frame);
    for e in &errors {
        tracing::warn!(
            venue = VENUE.word(),
            code = ?e.code,
            msg = %e.msg,
            "market-data WS: the venue sent an error frame"
        );
    }
    let first = errors.first();
    let why = first.map_or_else(
        || "an error frame".to_string(),
        |e| {
            format!(
                "error {}: {}",
                e.code.map_or_else(|| "?".to_string(), |c| c.to_string()),
                e.msg
            )
        },
    );
    match first.and_then(|e| e.code) {
        Some(code) if ANSWERED_ENDS.contains(&code) => {
            DataClientBusFrame::Ends { why, end: DataClientBusEnd::Answered }
        }
        _ => DataClientBusFrame::Refused(why),
    }
}
