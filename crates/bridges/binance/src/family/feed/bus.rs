//! **The binance family on the one market-data engine** (`docs/decisions/0333-every-venues-market-data-runs-through-one-engine-and-every-book-seed-through-one-budget-per-ip.md`):
//! [`FamilyBus`] is the family's `vike_bridge_core::data_client::bus::engine::DataClientBusVenue` (and its session
//! clients' `DataClientBusClientVenue`) over a venue's [`FamilyBusVenue`] delta, shared by vike-binance
//! (`crate::feed::BinanceBus`) and vike-aster (`vike_aster::feed::AsterBus`).
//!
//! What is the family's, once: the stream names (`<sym>@depth@100ms`, `@depth20@100ms`, `@bookTicker`,
//! `@trade`/`@aggTrade`, `@kline_<interval>`, `@markPrice@1s`), their routes (the book, top and raw-trade streams on
//! the PUBLIC class path, klines, marks and aggregate trades on the MARKET one: decision 0251), the combined-stream dial
//! (`<route>/stream?streams=a/b/…`) and the in-place `SUBSCRIBE`/`UNSUBSCRIBE` messages, the frame reader (a combined
//! frame's own `stream` name routes it), the decoders and the two depth grammars (`crate::family::feed::tick`'s
//! `apply_depth_event`). What is each venue's: its hosts, its user names, its REST seeds and their weight, its
//! keepalive and its notice.
//!
//! **`bookTicker` is its own class** (the top of book): its socket's reset costs the book nothing, and the book's
//! socket carries the diff stream alone (the pump-book fault of 2026-12, PR 1 of decision 0333's plan).
//!
//! **Two books, two streams.** The DOM and the recorder hold the full book (`Book`): the `@depth@100ms` diff stream,
//! seeded by REST and re-seeded on the engine's timer. The tick pump holds the shallow book (`ShallowBook`): the
//! `@depth20@100ms` snapshot stream, every frame the whole top 20 a side, so it needs no REST seed, no sequence
//! stitching and no timer (the owner's yes of 2026-12-18 to the socket-per-venue spec's question 3, on this engine).

use vike_bridge_core::data_client::bus::client::DataClientBusClientVenue;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusFrame, DataClientBusStream, DataClientBusVenue,
    DataClientBusWire,
};
use vike_bridge_core::data_client::bus::seed::{DataClientBusSeedCost, DataClientBusSnapshot};
use vike_bridge_core::data_client::event::{DataClientEvent, DataClientMark};
use vike_bridge_core::depth::{WebsocketSessionDepthOperation, parse_levels};
use vike_bridge_core::websocket_session::market::{
    WebsocketSessionMarketNotice, WebsocketSessionMarketOptions,
};
use vike_bridge_core::websocket_session::spec;
use vike_data::market_data_limits::MarketDataClass;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2Book, TickTrade};
use vike_utility::errors::CarriedRefusal;
use vike_venues::venue_timings::{VenueTimingsDepth, VenueTimingsReconnect};

use super::decode::{FeedScan, scan_frame};
use super::tick::trades::{
    TRADES_SEED_LIMIT, fetch_agg_trades_latest, trades_route, trades_stream, websocket_agg_trade,
    websocket_raw_trade,
};
use super::tick::{DepthOutcome, apply_depth_event, depth_verdict, route_frame};
use super::{DEPTH_LEVELS, DEPTH_TIMINGS, decode_kline_frame, decode_mark_frame};
use crate::family::FamilySpec;
use crate::family::history::klines::VolumeColumn;
use crate::refusals::RefusalBinanceFeed;

/// The tick pump's shallow book: the venue's partial-depth stream, the whole top 20 a side every 100 ms.
const SHALLOW_BOOK_STREAM: &str = "@depth20@100ms";

/// What a family venue adds on the engine: its hosts, its names, its seeds (the module doc).
pub trait FamilyBusVenue: Send + Sync + 'static {
    /// The venue.
    const VENUE: vike_model::Venue;
    /// The status line's name.
    const DISPLAY: &'static str;
    /// Whether a perp's mark stream runs when the venue's `mark_streams` row says nothing (decision 0095).
    const MARK_STREAMS_DEFAULT_ON: bool;
    /// The text every connection sends at its pump row's `keepalive_every`; `None` where the server's ping suffices.
    const KEEPALIVE: Option<&'static str>;

    /// The lane name `symbol` streams under (`.P` a futures book); `Err` a name the venue cannot route, in words.
    ///
    /// # Errors
    /// No such name.
    fn lane_name(&self, symbol: &str) -> Result<String, String>;

    /// The family row of the lane name `lane`: its book's hosts and trade lane.
    fn family(&self, lane: &str) -> FamilySpec;

    /// The notice hook of a connection on `route`; `None` where its market documents none.
    fn notice(&self, route: &str) -> Option<WebsocketSessionMarketNotice>;

    /// `lane`'s REST depth snapshot, through the bounded seed agent.
    ///
    /// # Errors
    /// The fetch failed, in its words.
    fn depth_snapshot(&self, lane: &str) -> Result<DataClientBusSnapshot, String>;

    /// Where `lane`'s snapshot spends.
    fn seed_cost(&self, lane: &str) -> DataClientBusSeedCost;

    /// `lane`'s REST bars at `interval`, the newest last.
    ///
    /// # Errors
    /// The fetch failed, in its words.
    fn bars_seed(&self, lane: &str, interval: BarInterval) -> Result<Vec<Bar>, String>;

    /// The kline frame field `lane` states its base-asset volume in.
    fn kline_volume(&self, lane: &str) -> VolumeColumn;
}

/// The family on the engine (the module doc).
pub struct FamilyBus<F: FamilyBusVenue>(pub F);

/// A combined frame's `data` object, as text: the decoders read the raw event.
fn combined_data(frame: &str) -> Option<&str> {
    let at = frame.find(",\"data\":")?;
    let data = frame.get(at + ",\"data\":".len()..frame.len().checked_sub(1)?)?;
    (data.starts_with('{') && frame.ends_with('}')).then_some(data)
}

impl<F: FamilyBusVenue> FamilyBus<F> {
    /// `stream`'s lane name, its exchange symbol (lowercased, as the stream names spell it), whether it is a futures
    /// book, and its family row.
    fn lane(
        &self,
        stream: &DataClientBusStream,
    ) -> Result<(String, String, bool, FamilySpec), String> {
        let lane = self.0.lane_name(stream.symbol().as_str())?;
        let (api, perp) = vike_catalog::split_perp_at(F::VENUE.word(), &lane);
        let api = api.to_lowercase();
        let family = self.0.family(&lane);
        Ok((lane, api, perp, family))
    }
}

impl<F: FamilyBusVenue> DataClientBusVenue for FamilyBus<F> {
    const VENUE: vike_model::Venue = F::VENUE;

    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let (_, api, perp, family) = self.lane(stream)?;
        let urls = family.urls;
        let (route, name) = match stream {
            DataClientBusStream::Book(_) => {
                (urls.public_websocket(perp), format!("{api}@depth@100ms"))
            }
            DataClientBusStream::ShallowBook(_) => {
                (urls.public_websocket(perp), format!("{api}{SHALLOW_BOOK_STREAM}"))
            }
            DataClientBusStream::Top(_) => {
                (urls.public_websocket(perp), format!("{api}@bookTicker"))
            }
            DataClientBusStream::Trades(_) => {
                (trades_route(&urls, perp), format!("{api}{}", trades_stream(&urls, perp)))
            }
            DataClientBusStream::Bars(_, interval) => {
                (urls.market_websocket(perp), format!("{api}@kline_{interval}"))
            }
            DataClientBusStream::Mark(symbol) if !perp => {
                let (venue, symbol) = (F::VENUE, *symbol);
                return Err(RefusalBinanceFeed::SpotHasNoMark { venue, symbol }.carried());
            }
            DataClientBusStream::Mark(_) => {
                (urls.market_websocket(true), format!("{api}@markPrice@1s"))
            }
        };
        Ok(DataClientBusWire { route, name })
    }

    fn dial_url(&self, route: &str, names: &[&str]) -> String {
        format!("{route}/stream?streams={}", names.join("/"))
    }

    fn subscribe_frame(&self, names: &[&str], id: u64) -> String {
        serde_json::json!({ "method": "SUBSCRIBE", "params": names, "id": id }).to_string()
    }

    fn unsubscribe_frame(&self, names: &[&str], id: u64) -> String {
        serde_json::json!({ "method": "UNSUBSCRIBE", "params": names, "id": id }).to_string()
    }

    /// A combined frame names its stream first (`{"stream":"…","data":…}`); a request's answer (`{"result":…,"id":…}`,
    /// aster's keepalive answer among them) is the connection's own.
    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        if let Some(rest) = frame.strip_prefix("{\"stream\":\"")
            && let Some(end) = rest.find('"')
        {
            return DataClientBusFrame::Stream(rest[..end].into());
        }
        if frame.starts_with("{\"result\"") || frame.starts_with("{\"id\"") {
            DataClientBusFrame::Control
        } else {
            DataClientBusFrame::Unnamed
        }
    }

    /// The family's decoders keep no state of a stream's (every kline frame states its own close).
    fn decode(
        &self,
        stream: &DataClientBusStream,
        _state: &mut DataClientBusDecoder,
        frame: &str,
        out: &mut dyn FnMut(DataClientEvent, u64),
    ) {
        match stream {
            DataClientBusStream::Top(_) => {
                // The pump's own decode (the typed scan, then the `Value` path); a top frame never touches a book.
                if let DataClientEvent::Quote(quote) = route_frame(frame, "", &mut L2Book::new(1.0))
                {
                    out(DataClientEvent::Quote(quote), 0);
                }
            }
            DataClientBusStream::Trades(_) => {
                // The raw and the aggregate decoders accept only their own frames, so the stream's lane decides.
                let Some(data) = combined_data(frame) else { return };
                if let Some(t) =
                    websocket_raw_trade("", data).or_else(|| websocket_agg_trade("", data))
                {
                    out(DataClientEvent::Trade(t.tick), t.id);
                }
            }
            DataClientBusStream::Bars(symbol, _) => {
                let Some(data) = combined_data(frame) else { return };
                let volume = self
                    .0
                    .lane_name(symbol.as_str())
                    .map_or(VolumeColumn::Index5, |lane| self.0.kline_volume(&lane));
                match decode_kline_frame(data, volume) {
                    Ok(Some(kline)) => out(DataClientEvent::Bar(kline), 0),
                    Ok(None) => {}
                    Err(e) => tracing::debug!(
                        venue = F::VENUE.word(), error = %e,
                        "market-data engine: a kline frame with a malformed number was dropped"
                    ),
                }
            }
            DataClientBusStream::Mark(symbol) => {
                let Some(data) = combined_data(frame) else { return };
                if let Ok(Some(mark)) = decode_mark_frame(data) {
                    out(DataClientEvent::Mark(DataClientMark { px: mark.px, ts: mark.ts }), 0);
                    if let Some(funding) = mark.funding_rate(symbol.as_str()) {
                        out(DataClientEvent::Funding(funding), 0);
                    }
                }
            }
            DataClientBusStream::Book(_) | DataClientBusStream::ShallowBook(_) => {}
        }
    }

    /// The diff is read once (the typed scan, else the `Value` decoder) and judged on the first book: every grid
    /// holds the same sequence.
    fn fold(&self, frame: &str, books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        if books.is_empty() {
            return WebsocketSessionDepthOperation::Ignored;
        }
        match scan_frame(frame, "") {
            Ok(FeedScan::Depth(d)) => {
                match depth_verdict(&*books[0], d.first_u, d.final_u, d.previous_final_u) {
                    Some(DepthOutcome::Gap) => WebsocketSessionDepthOperation::Gap,
                    Some(_) => WebsocketSessionDepthOperation::Ignored,
                    None => {
                        for book in books.iter_mut() {
                            book.apply_delta(d.final_u, &d.bids, &d.asks);
                        }
                        WebsocketSessionDepthOperation::Updated(0)
                    }
                }
            }
            Ok(_) => WebsocketSessionDepthOperation::Ignored,
            Err(_) => {
                let Ok(value) = serde_json::from_str::<serde_json::Value>(frame) else {
                    return WebsocketSessionDepthOperation::Ignored;
                };
                let Some(data) = value.get("data") else {
                    return WebsocketSessionDepthOperation::Ignored;
                };
                match apply_depth_event(books[0], data) {
                    DepthOutcome::Applied => {
                        for book in books[1..].iter_mut() {
                            apply_depth_event(book, data);
                        }
                        WebsocketSessionDepthOperation::Updated(
                            data.get("E").and_then(serde_json::Value::as_i64).unwrap_or(0),
                        )
                    }
                    DepthOutcome::Gap => WebsocketSessionDepthOperation::Gap,
                    DepthOutcome::Stale | DepthOutcome::Ignored => {
                        WebsocketSessionDepthOperation::Ignored
                    }
                }
            }
        }
    }

    /// A [`SHALLOW_BOOK_STREAM`] frame is the venue's whole top-20 book: spot states the REST snapshot's shape
    /// (`lastUpdateId`, `bids`, `asks`), USDⓈ-M, COIN-M and aster the diff's (`u`, `b`, `a`, the event time `E`). Every
    /// other frame, a `@depth@100ms` diff among them, is none, and so is a malformed one: a sequence missing, a side
    /// missing or no list, a level that is no pair of decimals.
    fn book_snapshot(&self, frame: &str) -> Option<(DataClientBusSnapshot, i64)> {
        let DataClientBusFrame::Stream(name) = self.frame_stream(frame) else { return None };
        if !name.ends_with(SHALLOW_BOOK_STREAM) {
            return None;
        }
        let data: serde_json::Value = serde_json::from_str(combined_data(frame)?).ok()?;
        let (seq, bids, asks) = match data.get("lastUpdateId") {
            Some(seq) => (seq, data.get("bids")?, data.get("asks")?),
            None => (data.get("u")?, data.get("b")?, data.get("a")?),
        };
        let side = |levels: &serde_json::Value| {
            let parsed = parse_levels(Some(levels));
            (levels.as_array()?.len() == parsed.len()).then_some(parsed)
        };
        let ts = data.get("E").and_then(serde_json::Value::as_i64).unwrap_or(0);
        Some(((seq.as_u64()?, side(bids)?, side(asks)?), ts))
    }

    /// The pump's shallow book is the [`SHALLOW_BOOK_STREAM`] snapshot: no REST seed, no timer.
    fn book_snapshot_stream(&self, stream: &DataClientBusStream) -> bool {
        matches!(stream, DataClientBusStream::ShallowBook(_))
    }

    fn seed(&self, stream: &DataClientBusStream) -> Result<DataClientBusSnapshot, String> {
        let lane = self.0.lane_name(stream.symbol().as_str())?;
        self.0.depth_snapshot(&lane)
    }

    fn seed_cost(&self, stream: &DataClientBusStream) -> DataClientBusSeedCost {
        let lane = self.0.lane_name(stream.symbol().as_str()).unwrap_or_default();
        self.0.seed_cost(&lane)
    }

    /// The venue's pump row (its watchdog, its read poll, its reconnect ladder, its dial bound) with its keepalive and
    /// the route's notice; a BOOK connection runs the family's depth row (`DEPTH_TIMINGS`: the 30 s dead-socket
    /// watchdog and the fixed 3 s backoff the depth lanes ran before).
    fn session(
        &self,
        class: MarketDataClass,
        route: &str,
    ) -> WebsocketSessionMarketOptions<'static> {
        let mut opts = spec::row(F::VENUE.word()).opts(None, F::KEEPALIVE);
        opts.notice = self.0.notice(route);
        if class == MarketDataClass::Book {
            opts.idle_threshold = Some(DEPTH_TIMINGS.idle_threshold());
            let backoff = DEPTH_TIMINGS.backoff();
            opts.backoff = VenueTimingsReconnect {
                initial: backoff,
                max: backoff,
                why: DEPTH_TIMINGS.backoff.why,
            };
        }
        opts
    }

    fn depth_timings(&self) -> VenueTimingsDepth {
        DEPTH_TIMINGS
    }
}

impl<F: FamilyBusVenue> DataClientBusClientVenue for FamilyBus<F> {
    const DISPLAY: &'static str = F::DISPLAY;
    const MARK_STREAMS_DEFAULT_ON: bool = F::MARK_STREAMS_DEFAULT_ON;
    const DEPTH_LEVELS: usize = DEPTH_LEVELS;
    /// A dropped connection's bars are filled from `bars_seed`, ONE klines request (decision 0344), charged into its
    /// pool's gate at `seed_cost`'s weight (a depth snapshot's, more than a klines page costs).
    const FILLS_BARS: bool = true;

    /// A futures-lane name pairs its `@markPrice@1s` stream; spot has no mark price at all.
    fn pairs_mark(&self, symbol: &str) -> bool {
        self.0
            .lane_name(symbol)
            .is_ok_and(|lane| vike_catalog::split_perp_at(F::VENUE.word(), &lane).1)
    }

    fn bars_seed(
        &self,
        symbol: vike_marketdata::Symbol,
        interval: BarInterval,
    ) -> Result<Vec<Bar>, String> {
        let lane = self.0.lane_name(symbol.as_str())?;
        self.0.bars_seed(&lane, interval)
    }

    /// The newest prints of the stream's own lane (`@trade`'s single fills, or `@aggTrade`'s aggregates), in its id
    /// space, through the bounded warm-up agent.
    fn trades_warmup(
        &self,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Vec<(TickTrade, u64)>, String> {
        let lane = self.0.lane_name(symbol.as_str())?;
        let (api, perp) = vike_catalog::split_perp_at(F::VENUE.word(), &lane);
        let family = self.0.family(&lane);
        let warm = fetch_agg_trades_latest(&family, api, "", perp, TRADES_SEED_LIMIT)?;
        Ok(warm.into_iter().map(|t| (t.tick, t.id)).collect())
    }
}

#[cfg(test)]
#[path = "bus_tests.rs"]
mod bus_tests;
