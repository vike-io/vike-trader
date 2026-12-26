//! Live Deribit public market data on the one market-data engine (decision 0333): [`DeribitBus`], deribit's
//! `vike_bridge_core::data_client::bus::engine::DataClientBusVenue` (and its session clients'
//! `DataClientBusClientVenue`). The gatewayhub runs ONE engine for deribit, and every session client holds its streams
//! there; [`crate::feed::decode`] holds the pure decoders. The three public feeds in
//! [`crate::feed::dvol`]/[`crate::feed::options`] stream mark/IV/ticker overlays, not `DataClient` verbs.
//!
//! All streams are keyless public MAINNET ([`crate::feed::options::mainnet_websocket`], the `live` `data`
//! `venue_url` row: the crate's two-networks split puts every public read on the real book; the authed exec half is
//! testnet). What is deribit's, and only this:
//!
//! - **The address and the messages**: a bare dial of the public socket (`DIAL_CARRIES_STREAMS` is `false`), then
//!   `public/subscribe` and `public/unsubscribe` with a channel list, which the engine batches (the row's
//!   `args_per_op`) and paces at the subscribe's 3,000 credits (the row's `subscribe_pacing`, 9 per 3 s; the order
//!   socket keeps its own rate).
//! - **The channels**, by class: the book `book.{inst}.100ms`, the top of book `quote.{inst}` (venue-throttled), the
//!   prints `trades.{inst}.100ms` (`amount` verbatim in venue contract units, [`crate::feed::decode`]'s rule), the bars
//!   `chart.trades.{inst}.{resolution}`, and a perpetual's `ticker.{inst}.agg2` as its bars' paired stream, read for
//!   its funding rate ALONE ([`vike_data::DataClientSink::funding`]; deribit's marks stream chain-wide through
//!   [`crate::feed::options`]'s markprice feed, so the ticker states no mark here).
//! - **The reader**: a notification names its own `params.channel`, which routes it; a JSON-RPC reply is the
//!   connection's (the keepalive's answer) or the answer to a subscribe the engine numbered (`ANSWERS_BY_ID`: its `id`
//!   echoed, measured 2026-12-20). A subscribe's `result` lists the channels it MATCHED, so one it asked and is not
//!   there was refused for good (an unknown or expired instrument: `Stale`, no gap); an `error` envelope refuses the
//!   whole request, asked again after the backoff when it is a rate limit ([`RETRYABLE`]). Neither ends the
//!   connection (decision 0336: a refusal is no link outage).
//! - **The decoders**, with a stream's own state: the bars infer their close ([`BarFolder`]: Deribit pushes NO
//!   closed-bar flag, so a bucket's `close_bar` lands with the first push of its successor; empty buckets are never
//!   fabricated, and a bucket that spanned a reconnect closes from the pre-outage state), the ticker integrates the
//!   hour's funding (`crate::feed::decode::FundingIntegral`).
//! - **The book's seed is its own stream**: each subscribe answers with a `snapshot` frame anchoring the
//!   `prev_change_id` chain, on the tick grid inferred from its own levels, so a re-seed never keeps a stale grid. A
//!   chain break is a gap of THAT book: after the depth row's backoff the engine re-subscribes its channel alone on the
//!   open connection, and the fresh snapshot seeds it. No timer re-seeds a book (the owner's «да» to the plan's
//!   question 4): the chain already catches every dropped frame. One book serves the lossless `book` verb and the
//!   DOM's top [`DEPTH_LEVELS`] alike. ⚠ Why this channel and not Deribit's grouped
//!   `book.{inst}.{group}.{depth}.{interval}`: that one is a full snapshot per frame (no chain to track) but its
//!   `depth` tops out at 20 levels (measured 2026-10-04: `20` is served; `50` and `100` answer an empty `result`), and
//!   a ladder wants the 200 bybit publishes. Sizes are the venue's CONTRACT unit, verbatim.
//! - **The bars' seed**: the newest [`SEED_LIMIT`] bars through [`crate::history`]'s pager (the SAME endpoint and
//!   column rules as backfill, so live and historical bars agree), once per lane, the newest still forming.
//! - **Its names** (decision 0290): every stream is asked for a USER name (`BTCUSD.P`) and subscribes its KEPT row's
//!   venue name (`BTC-PERPETUAL`, `crate::names::venue_name_of`); a name with no row is refused in words.
//!
//! Keepalive: every connection sends the app-level `public/test` ping the row's cadence declares; its reply is the idle
//! watchdog's only dependable inbound on a QUIET channel (a dead option's book can be silent for minutes).
//!
//! Honestly not wired: the recording-lane `DataClientSink::book_update` raw deltas (the folded `book` verb is what
//! this feed serves).

pub mod decode;
pub mod dvol;
pub mod options;

use serde_json::Value;

use vike_bridge_core::data_client::bus::client::DataClientBusClientVenue;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusFrame, DataClientBusRefused, DataClientBusStream,
    DataClientBusVenue, DataClientBusWire, decoder_state,
};
use vike_bridge_core::data_client::bus::seed::DataClientBusSnapshot;
use vike_bridge_core::data_client::event::{BarKline, DataClientEvent};
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketOptions;
use vike_bridge_core::websocket_session::spec::{self, WebsocketSessionKnobs};
use vike_data::market_data_limits::MarketDataClass;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2Book, Symbol};
use vike_model::now_ms;
use vike_utility::errors::CarriedRefusal;
use vike_venues::venue_timings::{DERIBIT, VenueTimingsDepth};
use vike_venues::venue_urls::{UrlChannel, UrlProtocol, UrlRefusal, UrlType, VenueUrls};

use crate::feed::decode::{
    FeedRpcReply, FundingIntegral, book_channel, chart_channel, classify_rpc_reply,
    parse_book_snapshot, parse_chart_bar, parse_quote, parse_ticker_funding, parse_trades,
    public_subscribe_frame_numbered, public_unsubscribe_frame, quote_channel, route_value,
    ticker_channel, trades_channel,
};
use crate::refusals::{RefusalDeribitFeed, RefusalDeribitHistory};

/// The two PUBLIC mainnet addresses every stream reads, looked up once by [`DeribitBus::new`]: the market socket
/// ([`crate::feed::options::mainnet_websocket`]) and the REST base the bars' seed reads (the `live` `data` rest row).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mainnet {
    ws: String,
    rest: String,
}

const VENUE: vike_model::Venue = vike_model::Venue::Deribit;

/// REST warmup depth: newest N bars (the last one still forming) — the binance/bybit seed size,
/// and comfortably inside one page of the deribit chart endpoint's ~5001-row cap.
const SEED_LIMIT: i64 = 1000;

/// Levels per side published to the DOM — bybit's number (`crates/bridges/bybit/src/feed/depth.rs`'s
/// `DEPTH_LEVELS`) and the datahub's own per-subscriber ceiling
/// (`crates/vike-datahub-client/src/market.rs`'s `MARKET_DATA_DEPTH_LEVELS_CEILING`), so this feed never
/// withholds a row any consumer can ask for.
const DEPTH_LEVELS: usize = 200;

/// The app-level `public/test` keepalive payload (the row declares the CADENCE; only the payload
/// text lives in the venue — [`vike_bridge_core::websocket_session::spec::WebsocketSessionKnobs::opts`]'s contract). Its
/// reply is a JSON-RPC result OBJECT, classified [`FeedRpcReply::Other`]: the connection's own frame, which resets the
/// idle watchdog. Public for the link harness, which holds the market connections' sent frames to it
/// (`crates/vike-bridge-core/tests/link_conformance/market.rs`).
pub const KEEPALIVE_PING: &str =
    r#"{"jsonrpc":"2.0","id":9929,"method":"public/test","params":{}}"#;

/// REST warmup seed: the newest [`SEED_LIMIT`] bars via [`crate::history::fetch_klines_range`] — the
/// same endpoint, resolution map and column rules as the backfill pager, end-anchored at now.
fn fetch_seed(rest: &str, symbol: &str, interval: &str) -> Result<Vec<Bar>, String> {
    let step = vike_marketdata::interval::interval_ms(interval).ok_or_else(|| {
        RefusalDeribitHistory::UnsupportedInterval { interval: interval.to_string() }.to_string()
    })?;
    let end = now_ms();
    crate::history::fetch_klines_range(rest, symbol, interval, end - SEED_LIMIT * step, end)
}

// ── bars: the closed-bar inference ───────────────────────────────────────────────────────────────

/// What [`BarFolder::fold`] made of one live chart push that MOVED the picture. A struct behind an
/// `Option` rather than a `{Stale, Roll{..}}` enum: the two arms differ by a whole [`Bar`] each, so
/// the enum shape is a `clippy::large_enum_variant` (CI runs `-D warnings`) and `None`-for-stale
/// reads at least as well.
#[derive(Debug, Clone, PartialEq)]
pub struct BarRoll {
    /// The PREVIOUS bucket, present exactly when this push opened a newer one — Deribit sends no
    /// closed flag, so the successor's first push IS the close signal.
    pub closed: Option<Bar>,
    /// The current bucket's latest state.
    pub forming: Bar,
}

/// The stateful closed-bar inference over the flag-less `chart.trades` stream (module doc). One
/// per bars stream; the state lives with the stream (the engine's decoder state), so it survives
/// reconnects and goes with the stream.
#[derive(Default)]
pub struct BarFolder {
    forming: Option<Bar>,
}

impl BarFolder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fold one pushed bar: same bucket → an updated forming picture; a NEWER bucket → the held
    /// bucket closes and the new one forms; an OLDER bucket (a replayed/out-of-order push) →
    /// `None`, emitting nothing.
    pub fn fold(&mut self, bar: Bar) -> Option<BarRoll> {
        let closed = match &self.forming {
            Some(current) if bar.timestamp < current.timestamp => return None,
            Some(current) if bar.timestamp > current.timestamp => Some(current.clone()),
            _ => None,
        };
        self.forming = Some(bar.clone());
        Some(BarRoll { closed, forming: bar })
    }
}

/// **The bar lane's refusal of an interval the `chart.trades` resolution table has no code for** (nothing above
/// 2h: no 4h, and the venue's 3h-and-longer resolutions are cut from 08:00 UTC, `crate::history::resolution_code`'s
/// doc), asked by `subscribe_bars` on the CALLER's thread, so the subscription is refused rather than started into a
/// stream that closes no bar (closed bars are what fire a strategy's per-bar watchdogs). Moved here from the
/// gatewayhub's `BarIntervalGate` (owner ruling B-22).
pub fn refuse_bars_interval(interval: &str) -> Result<(), CarriedRefusal> {
    crate::history::resolution_code(interval).map(|_| ()).map_err(|why| {
        RefusalDeribitFeed::BarsIntervalUnserved { interval: interval.to_string(), why }.carried()
    })
}

/// **deribit on the one market-data engine** (the module doc): the two public mainnet addresses, looked up once.
#[derive(Debug)]
pub struct DeribitBus {
    net: Mainnet,
}

impl DeribitBus {
    /// The venue half over deribit's address rows `urls`: every stream dials the `live` `data` ones, mainnet whatever
    /// any account's tier.
    ///
    /// # Errors
    /// A row's refusal: nothing is dialled.
    pub fn new(urls: &VenueUrls) -> Result<Self, UrlRefusal> {
        Ok(DeribitBus {
            net: Mainnet {
                ws: crate::feed::options::mainnet_websocket(urls)?,
                rest: urls.url(UrlType::Live, UrlChannel::Data, UrlProtocol::Rest, "")?.to_string(),
            },
        })
    }
}

/// **Test support: deribit's engine row at `n` streams per connection**: the gatewayhub's (the one table,
/// `crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `DERIBIT`, whose own test pins its numbers; today `1`)
/// for a suite or a smoke that builds an engine with no gatewayhub.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn engine_row_for_tests(n: usize) -> vike_data::market_data_limits::MarketDataLimits {
    use vike_data::market_data_limits::{
        MarketDataLimits, MarketDataOwnership, MarketDataPacing, MarketDataSeed,
        MarketDataSubscribe,
    };
    MarketDataLimits {
        venue: "deribit",
        ownership: MarketDataOwnership::Owned,
        subscribe: MarketDataSubscribe::InPlace,
        streams_per_connection: [Some(n); 4],
        max_connections: Some(32),
        max_subscriptions: None,
        ceiling: None,
        dial_spacing: std::time::Duration::ZERO,
        args_per_op: 20,
        subscribe_pacing: Some(MarketDataPacing {
            messages: 9,
            window: std::time::Duration::from_secs(3),
        }),
        seed: MarketDataSeed::Resubscribe,
        reseed_window: std::time::Duration::ZERO,
        seed_budget_percent: 0,
        poll: None,
    }
}

/// `names` as the channel list the venue's messages carry.
fn channels(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

/// The `error` codes of Deribit's JSON-RPC that a later ask cures (its API's error table): `too_many_requests`
/// (10028), `retry` (10040), `temporarily_unavailable` (13028). Any other refuses the request for good.
pub const RETRYABLE: [i64; 3] = [10028, 10040, 13028];

impl DataClientBusVenue for DeribitBus {
    const VENUE: vike_model::Venue = VENUE;
    const DIAL_CARRIES_STREAMS: bool = false;
    const ANSWERS_BY_ID: bool = true;

    /// `stream`'s symbol is a USER name: its channel names the KEPT row's venue name; a name with no row, a bars
    /// interval with no resolution code and a non-perpetual's paired stream are refused in words.
    /// The pump's shallow book is the `Book` stream's one channel (deribit's change chain is the one book).
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let name = crate::names::venue_name_of(stream.symbol().as_str())
            .map_err(|refusal| refusal.carried())?;
        let channel = match stream {
            DataClientBusStream::Book(_) | DataClientBusStream::ShallowBook(_) => {
                book_channel(&name)
            }
            DataClientBusStream::Top(_) => quote_channel(&name),
            DataClientBusStream::Trades(_) => trades_channel(&name),
            DataClientBusStream::Bars(_, interval) => {
                let resolution = crate::history::resolution_code(&interval.to_string())
                    .map_err(|refusal| refusal.carried())?;
                chart_channel(&name, resolution)
            }
            DataClientBusStream::Mark(_) if name.ends_with("-PERPETUAL") => ticker_channel(&name),
            DataClientBusStream::Mark(_) => {
                return Err(RefusalDeribitFeed::NoMarkStream.carried());
            }
        };
        Ok(DataClientBusWire { route: self.net.ws.clone(), name: channel })
    }

    /// The bare public socket: its streams are subscribed by message.
    fn dial_url(&self, route: &str, _names: &[&str]) -> String {
        route.to_string()
    }

    fn subscribe_frame(&self, names: &[&str], id: u64) -> String {
        public_subscribe_frame_numbered(&channels(names), id)
    }

    fn unsubscribe_frame(&self, names: &[&str], _id: u64) -> String {
        public_unsubscribe_frame(&channels(names))
    }

    /// A notification names its channel (`params.channel`, read off the text, no parse); a JSON-RPC reply is the
    /// connection's, or its refusal ([`classify_rpc_reply`]).
    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        const CHANNEL: &str = "\"channel\":\"";
        if let Some(at) = frame.find(CHANNEL) {
            let rest = &frame[at + CHANNEL.len()..];
            if let Some(end) = rest.find('"') {
                return DataClientBusFrame::Stream(rest[..end].into());
            }
        }
        let Ok(v) = serde_json::from_str::<Value>(frame) else {
            return DataClientBusFrame::Unnamed;
        };
        if let Some(id) = v.get("id").and_then(Value::as_u64) {
            if let Some(err) = v.get("error") {
                let code = err.get("code").and_then(Value::as_i64).unwrap_or(0);
                let message = err.get("message").and_then(Value::as_str).unwrap_or("(no message)");
                return DataClientBusFrame::RefusedOf {
                    of: DataClientBusRefused::Request(id),
                    retry: RETRYABLE.contains(&code),
                    why: format!("Deribit error {code}: {message}"),
                };
            }
            if let Some(Value::Array(matched)) = v.get("result") {
                let served = matched.iter().filter_map(Value::as_str).map(str::to_string).collect();
                return DataClientBusFrame::RefusedOf {
                    of: DataClientBusRefused::RequestExcept(id, served),
                    retry: false,
                    why: "Deribit subscribe matched no channel for it (an unknown or expired instrument)"
                        .to_string(),
                };
            }
        }
        match classify_rpc_reply(&v) {
            FeedRpcReply::Ack | FeedRpcReply::Other => DataClientBusFrame::Control,
            FeedRpcReply::Error(why) => DataClientBusFrame::Refused(why),
            FeedRpcReply::NotReply => DataClientBusFrame::Unnamed,
        }
    }

    /// A quote, a push of prints, a bar (its close inferred, [`BarFolder`]), or a perpetual ticker's funding (the
    /// hour's integral, labelled with the stream's user name).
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
                if let Some(quote) = parse_quote(&v) {
                    out(DataClientEvent::Quote(quote), 0);
                }
            }
            DataClientBusStream::Trades(_) => {
                let prints = parse_trades(&v);
                if !prints.is_empty() {
                    out(DataClientEvent::Trades(prints), 0);
                }
            }
            DataClientBusStream::Bars(..) => {
                let Some(bar) = parse_chart_bar(&v) else { return };
                let Some(roll) = decoder_state::<BarFolder>(state).and_then(|f| f.fold(bar)) else {
                    return; // an older bucket: a replayed or out-of-order push
                };
                if let Some(closed) = roll.closed {
                    // The successor's first push IS the close signal: the lossless lane.
                    out(DataClientEvent::InferredClose(closed), 0);
                }
                out(DataClientEvent::Bar(BarKline { bar: roll.forming, closed: false }), 0);
            }
            DataClientBusStream::Mark(symbol) => {
                let Some(integral) = decoder_state::<FundingIntegral>(state) else { return };
                if let Some(funding) = parse_ticker_funding(&v, symbol.as_str(), integral) {
                    out(DataClientEvent::Funding(funding), 0);
                }
            }
            DataClientBusStream::Book(_) | DataClientBusStream::ShallowBook(_) => {}
        }
    }

    /// One `change` frame on the `prev_change_id` chain ([`route_value`], judged on the first book; every grid holds
    /// one sequence): folded at the frame's venue time, a broken chain is a `Gap`, a replayed frame is `Ignored`.
    fn fold(&self, frame: &str, books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        let Some((first, rest)) = books.split_first_mut() else {
            return WebsocketSessionDepthOperation::Ignored;
        };
        let Ok(v) = serde_json::from_str::<Value>(frame) else {
            return WebsocketSessionDepthOperation::Ignored;
        };
        match route_value(&v, first) {
            DataClientEvent::BookUpdated { timestamp_ms } => {
                for book in rest {
                    let _ = route_value(&v, book);
                }
                WebsocketSessionDepthOperation::Updated(timestamp_ms)
            }
            DataClientEvent::Resync => WebsocketSessionDepthOperation::Gap,
            _ => WebsocketSessionDepthOperation::Ignored,
        }
    }

    /// A `book.*` `snapshot` frame, the answer to the book's subscribe, at its venue time (a change frame is not
    /// parsed here: a deep spot snapshot is 1.1 MB, a change is read once, by [`Self::fold`]).
    fn book_snapshot(&self, frame: &str) -> Option<(DataClientBusSnapshot, i64)> {
        if !frame.contains("\"type\":\"snapshot\"") {
            return None;
        }
        let v = serde_json::from_str::<Value>(frame).ok()?;
        let ts = v.pointer("/params/data/timestamp").and_then(Value::as_i64).unwrap_or(0);
        Some((parse_book_snapshot(&v)?, ts))
    }

    /// The venue's pump row and its `public/test` ping, every class alike (its book's depth row declares the same
    /// watchdog and the same 3 s redial). No unasked close notice on a public socket: `platform_state`'s maintenance
    /// flag arrives only on a socket that subscribes the channel, and the market sockets do not.
    fn session(
        &self,
        _class: MarketDataClass,
        _route: &str,
    ) -> WebsocketSessionMarketOptions<'static> {
        let row = WebsocketSessionKnobs { subscribe_frame: false, ..spec::row(VENUE.word()) };
        row.opts(None, Some(KEEPALIVE_PING))
    }

    fn depth_timings(&self) -> VenueTimingsDepth {
        DERIBIT.depth()
    }
}

impl DataClientBusClientVenue for DeribitBus {
    const DISPLAY: &'static str = "Deribit";
    /// A perpetual's bars pair its ticker, for the funding rate; the venue has no `mark_streams` row to turn it off.
    const MARK_STREAMS_DEFAULT_ON: bool = true;
    const DEPTH_LEVELS: usize = DEPTH_LEVELS;

    /// A perpetual (its KEPT row's venue name ends `-PERPETUAL`) pairs its ticker; a dated future, an option and spot
    /// state no funding.
    fn pairs_mark(&self, symbol: &str) -> bool {
        crate::names::venue_name_of(symbol).is_ok_and(|name| name.ends_with("-PERPETUAL"))
    }

    /// An interval the `chart.trades` resolution table has no code for, refused on the caller's thread (owner ruling
    /// B-22).
    fn refuse_bars(&self, interval: &str) -> Result<(), CarriedRefusal> {
        refuse_bars_interval(interval)
    }

    fn bars_seed(&self, symbol: Symbol, interval: BarInterval) -> Result<Vec<Bar>, String> {
        let name = crate::names::venue_name_of(symbol.as_str()).map_err(|why| why.to_string())?;
        fetch_seed(&self.net.rest, &name, &interval.to_string())
    }
}

#[path = "feed_tests.rs"]
#[cfg(test)]
mod feed_tests;
