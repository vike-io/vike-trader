//! Live OANDA market data on the one market-data engine (decision 0333): [`OandaBus`], oanda's
//! `vike_bridge_core::data_client::bus::engine::DataClientBusVenue` (and its session clients'
//! `DataClientBusClientVenue`). The venue's market data is CREDENTIALED (a Bearer token and an account id on every
//! read), so the gatewayhub runs ONE engine per account ([`engine`]) and every session of the account holds its streams
//! there. The venue has no market-data socket at all, and its shape is split in two:
//!
//! - **Quotes STREAM** (`tick`): ONE chunked-HTTP pricing stream per account, its `instruments=` list every quote
//!   stream the engine holds, the line body read on the shared market driver. The list is fixed at open, so the row is
//!   a `Reopen` one: a pair that joins or leaves re-opens the stream make before break, and no other pair hears a
//!   word. A quote stream says its connection's gaps and its freshness (`FRESHNESS_THRESHOLD_QUOTES`).
//! - **Bars POLL** (`bar`): candles come only as REST fetches, so a bars stream is a POLLED route of the engine, one
//!   series a connection, the candles GET on the series' own cadence; the lane's warm-up is a 300-bar REST seed, and
//!   the closes a failed poll missed come as ONE fill ahead of the live close (decision 0344, `bar`'s module doc).
//!   Where a venue lacks a lane the feed derives it from what the venue DOES serve and says so (polymarket's bars from
//!   ticks are the precedent).
//! - **A pair's FIRST quote can come from REST** (`bar::seed`): the pricing stream host answers an open at random (a
//!   hung open waits out the market lane's whole `response_timeout`), so each quotes lane also asks one tick from the
//!   pricing ENDPOINT, beside the stream open (`DataClientBusClientVenue::quote_seed`); the stream takes over.
//!
//! **A gap OANDA ANSWERED is no gap** (decision 0336, `answered_says`): a 4xx on a stream open or a candle poll (an
//! unknown instrument, a refused token, a throttle) means the link is up and the lane has no data, so it is said as
//! `Stale`, which the node's connection dead-man never counts. A transport failure, a 5xx or an ended stream stays the
//! `GapStart`. The same `Live` closes either. ⚠ One pricing stream carries every pair of the account, so an open OANDA
//! refuses (one pair it will not price refuses the whole list) leaves every pair of that list without quotes; a reopen
//! that is refused leaves the old list streaming and only the joining pair `Stale`.
//!
//! A stream names the USER name (`EURUSD`, decision 0290): its series is keyed by that name and the wire instrument it
//! asks (`EUR_USD`) is the name's kept row's (`crate::names`). A name with no kept row is refused in words before
//! anything is asked.
//!
//! The FX market CLOSES (Friday 22:00 UTC through Sunday 21:00 UTC): a weekend `Stale` on the quotes is an accurate
//! disclosure of "no fresh price exists", not a false trip.
//!
//! No trades lane (OANDA publishes no trade tape), no L2 book/depth lane (the pricing ladder is an unsequenced
//! top-of-book snapshot, not a delta-synced book — why the market-data conformance row stays deferred; see
//! `crates/vike-bridge-core/tests/market_data_conformance.rs`): the caps row refuses them before the engine is asked.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use vike_bridge_core::data_client::bus::client::DataClientBusClientVenue;
use vike_bridge_core::data_client::bus::engine::{
    DataClientBusDecoder, DataClientBusDialError, DataClientBusEngine, DataClientBusFrame,
    DataClientBusPollNext, DataClientBusPolled, DataClientBusStream, DataClientBusVenue,
    DataClientBusVoice, DataClientBusWire, decoder_state,
};
use vike_bridge_core::data_client::event::DataClientEvent;
use vike_bridge_core::depth::WebsocketSessionDepthOperation;
use vike_bridge_core::websocket_session::market::WebsocketSessionMarketOptions;
use vike_bridge_core::websocket_session::spec;
use vike_data::market_data_limits::{MarketDataClass, MarketDataLimits};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2Book, Symbol, TickQuote};
use vike_utility::errors::CarriedRefusal;
use vike_utility::mutex::lock;
use vike_venues::venue_timings::VenueTimingsDepth;

use crate::config::OandaConfig;
use crate::history::candles::granularity;
use crate::refusals::RefusalOandaFeed;
use crate::transport::OandaTransport;

mod bar;
pub mod decode;
mod tick;

use bar::seed::{ASK_WAIT, Want, seed_main};
use bar::{
    BarCursor, BarsKeys, BarsSeed, MAX_POLL, SEED_BARS, bar_poll_cadence, bars_frame,
    fetch_candles_body, pace_ms, tail_count,
};

const VENUE: vike_model::Venue = vike_model::Venue::Oanda;

/// §B data-freshness threshold for a quote stream, structured after the polymarket feed's
/// measured book floor (see `crates/vike-venues/src/venue_timings.rs`'s `POLYMARKET` depth row for the tuning
/// argument): majors tick sub-second in session, so
/// only a genuinely quiet stream trips — and off-session (nights near the daily rollover,
/// weekends) the disclosure is accurate rather than false. Disclose-only, never an auto-action.
const FRESHNESS_THRESHOLD_QUOTES: Duration = Duration::from_secs(300);

/// The route every quote stream rides: the account's one pricing stream (no account id: a route is said in the
/// journal).
const QUOTES_ROUTE: &str = "pricing";

/// The route every bars stream rides: the candles endpoint, polled.
const BARS_ROUTE: &str = "candles";

/// **What a failed stream open or candle poll says** (decision 0336, the module doc): `why` in its words, `http` the
/// status OANDA answered with (`0` for none: a dial, a timeout, an ended stream). A 4xx is OANDA's answer, said as
/// `Stale`; anything else is a transport failure, a `GapStart`.
pub(crate) fn answered_says(why: String, http: u16) -> DataClientBusDialError {
    if (400..500).contains(&http) { DataClientBusDialError::answered(why) } else { why.into() }
}

/// **oanda on the one market-data engine** (the module doc): one account's session parameters, its REST transport, the
/// bars streams' seeds and starts, and the REST first-price lane.
pub struct OandaBus {
    config: OandaConfig,
    rest: OandaTransport,
    /// Each bars stream's cursor, seeds and start, by its wire name (`bar`'s module doc): what a poll starts from and a
    /// seed ends at.
    bars: BarsKeys,
    /// The REST first-price lane's ask line, its thread started by the first quote seed (`None` until then, and
    /// after the OS refused the thread: seeding is best effort).
    seeds: Mutex<Option<Sender<Want>>>,
}

impl OandaBus {
    /// The venue half of `config`'s account (the same loader, and so the same account, as the exec side's:
    /// `crate::config::load_oanda_config_from`).
    #[must_use]
    pub fn new(config: OandaConfig) -> Self {
        let rest = OandaTransport::new(config.api_token.expose().clone());
        Self { config, rest, bars: BarsKeys::default(), seeds: Mutex::default() }
    }

    /// The account's session parameters this half reads with.
    #[must_use]
    pub fn config(&self) -> &OandaConfig {
        &self.config
    }

    /// Hand `want` to the REST first-price lane, starting its thread on first use; `false` when no lane runs.
    fn ask_seed(&self, want: Want) -> bool {
        let mut line = lock(&self.seeds);
        if line.is_none() {
            let (sender, asks) = channel();
            let config = self.config.clone();
            let spawned =
                std::thread::Builder::new().name("gw-oanda-seed".into()).spawn(move || {
                    vike_utility::affinity::pin_current_thread(
                        vike_utility::affinity::Role::MarketData,
                        VENUE.word(),
                    );
                    seed_main(asks, &config);
                });
            match spawned {
                Ok(_) => *line = Some(sender),
                Err(e) => {
                    tracing::warn!(
                        venue = VENUE.word(),
                        error = %e,
                        "could not start the REST first-price lane; quotes come from the stream only"
                    );
                    return false;
                }
            }
        }
        line.as_ref().is_some_and(|sender| sender.send(want).is_ok())
    }
}

/// A bars stream's wire name: the instrument and the interval's word (`EUR_USD@1m`).
fn bars_name(instrument: &str, interval: &str) -> String {
    format!("{instrument}@{interval}")
}

/// **The engine of one oanda account** (the module doc): `row` is the gatewayhub's (`OANDA_ROW` of
/// `crates/vike-gatewayhub-client/src/market_data_limits.rs`), the dial the account's Bearer-authed pricing GET
/// (`tick`'s `pricing_dial`), on the wall clock.
///
/// # Errors
/// A row the engine does not serve, in words.
pub fn engine(
    config: OandaConfig,
    row: MarketDataLimits,
) -> Result<DataClientBusEngine<OandaBus>, String> {
    let dial = tick::pricing_dial(&config);
    DataClientBusEngine::with_dial(OandaBus::new(config), row, dial, Arc::new(vike_model::now_ms))
}

/// **Test support: oanda's engine row with no dial spacing**: the gatewayhub's (the one table,
/// `crates/vike-gatewayhub-client/src/market_data_limits.rs`'s `OANDA_ROW`, whose own test pins its numbers) for a suite
/// that builds an engine with no gatewayhub, its 600 ms between dials dropped so a virtual clock decides every wait.
#[cfg(any(test, feature = "test-support"))]
#[must_use]
pub fn engine_row_for_tests() -> MarketDataLimits {
    use vike_data::market_data_limits::{
        MarketDataOwnership, MarketDataPoll, MarketDataSeed, MarketDataSubscribe,
    };
    MarketDataLimits {
        venue: "oanda",
        ownership: MarketDataOwnership::Owned,
        subscribe: MarketDataSubscribe::Reopen,
        streams_per_connection: [None, Some(16), None, Some(1)],
        max_connections: None,
        max_subscriptions: None,
        ceiling: None,
        dial_spacing: Duration::ZERO,
        args_per_op: 1,
        subscribe_pacing: None,
        seed: MarketDataSeed::Snapshot,
        seed_budget_percent: 0,
        reseed_window: Duration::ZERO,
        poll: Some(MarketDataPoll {
            every: Duration::from_secs(5),
            closed_every: Duration::from_secs(60),
        }),
    }
}

impl DataClientBusVenue for OandaBus {
    const VENUE: vike_model::Venue = VENUE;

    /// `stream`'s symbol is a USER name: its quotes ride the pricing stream under the KEPT row's instrument, its bars
    /// the candles poll as `{instrument}@{interval}`. A class the venue does not serve, an interval with no candle
    /// granularity and a name with no kept row are refused in words.
    fn wire(&self, stream: &DataClientBusStream) -> Result<DataClientBusWire, CarriedRefusal> {
        let symbol = stream.symbol().as_str().to_string();
        let (route, subject, interval) = match stream {
            DataClientBusStream::Top(_) => (QUOTES_ROUTE, format!("{symbol} quotes"), None),
            DataClientBusStream::Bars(_, interval) => {
                let interval = interval.to_string();
                if granularity(&interval).is_none() {
                    return Err(RefusalOandaFeed::NoGranularity { symbol, interval }.carried());
                }
                (BARS_ROUTE, format!("{symbol}@{interval}"), Some(interval))
            }
            // The row serves no book or trades class (the engine refuses those first) and the venue states no mark.
            other => {
                return Err(RefusalOandaFeed::NoStream { class: other.class().word() }.carried());
            }
        };
        let instrument = crate::names::wire_name(&symbol)
            .map_err(|why| RefusalOandaFeed::NotKept { subject, why }.carried())?;
        let name = match interval {
            Some(interval) => bars_name(&instrument, &interval),
            None => instrument,
        };
        Ok(DataClientBusWire { route: route.to_string(), name })
    }

    /// The account's pricing stream, its list the connection's instruments (a bars route dials nothing).
    fn dial_url(&self, _route: &str, names: &[&str]) -> String {
        format!(
            "{}/v3/accounts/{}/pricing/stream?instruments={}",
            self.config.stream_base,
            self.config.account_id,
            names.join(",")
        )
    }

    /// Never sent: the pricing stream's list is fixed at open (a `Reopen` row) and a poll sends nothing.
    fn subscribe_frame(&self, _names: &[&str], _id: u64) -> String {
        String::new()
    }

    /// Never sent (see [`Self::subscribe_frame`]).
    fn unsubscribe_frame(&self, _names: &[&str], _id: u64) -> String {
        String::new()
    }

    /// A bars poll's frame names its stream on its first line ([`Self::poll`]: the name, the close the poll started
    /// from, the answer); a pricing line is one JSON object, a `PRICE` its instrument's and a `HEARTBEAT` the
    /// connection's.
    fn frame_stream<'f>(&self, frame: &'f str) -> DataClientBusFrame<'f> {
        match frame.split_once('\n') {
            Some((name, _)) => DataClientBusFrame::Stream(name.into()),
            None => tick::pricing_frame_stream(frame),
        }
    }

    /// A pricing line's quote, or a poll's new closes and its forming bar (`bar`'s cursor, the stream's own state):
    /// after a failed poll every new close but the newest is ONE fill ahead of it (`bar`'s module doc).
    fn decode(
        &self,
        stream: &DataClientBusStream,
        state: &mut DataClientBusDecoder,
        frame: &str,
        out: &mut dyn FnMut(DataClientEvent, u64),
    ) {
        match stream {
            DataClientBusStream::Top(_) => tick::pricing_decode(frame, out),
            DataClientBusStream::Bars(..) => {
                let Some((name, rest)) = frame.split_once('\n') else { return };
                let Some((from, body)) = rest.split_once('\n') else { return };
                let Ok(body) = serde_json::from_str::<Value>(body) else { return };
                let Some(cursor) = decoder_state::<BarCursor>(state) else { return };
                bars_frame(cursor, from.parse().ok(), self.bars.poll_answered(name), &body, out);
                if !cursor.shared {
                    // Its first frame: the stream's start is its cursor from now on.
                    self.bars.started(name, &cursor.last);
                    cursor.shared = true;
                }
            }
            _ => {}
        }
    }

    /// No book is folded: the pricing ladder is an unsequenced top of book.
    fn fold(&self, _frame: &str, _books: &mut [&mut L2Book]) -> WebsocketSessionDepthOperation {
        WebsocketSessionDepthOperation::Ignored
    }

    /// The venue's pump row (its market lane: the dial, head wait and idle bounds, the fixed 3 s redial), every class;
    /// a poll's read tick is the stop check between polls instead (`vike_utility::poller::STOP_POLL_SLICE`, the slice
    /// the bar thread napped in), so a stopped bars stream ends at once.
    fn session(
        &self,
        class: MarketDataClass,
        _route: &str,
    ) -> WebsocketSessionMarketOptions<'static> {
        let opts = spec::row(VENUE.word()).opts(None, None);
        match class {
            MarketDataClass::BarsMark => WebsocketSessionMarketOptions {
                read_timeout: vike_utility::poller::STOP_POLL_SLICE,
                ..opts
            },
            _ => opts,
        }
    }

    /// Never asked: the engine reads a depth row only for a book or a refusal a frame attributes, and this venue has
    /// neither, so the table's own refusal (it declares no depth driver) stands.
    fn depth_timings(&self) -> VenueTimingsDepth {
        vike_venues::venue_timings::OANDA.depth()
    }

    fn polls(&self, route: &str) -> bool {
        route == BARS_ROUTE
    }

    /// One candles GET per bars stream (`names`: one today, the row's bars class holds one a connection), its tail sized
    /// at `asked` from where the stream starts (`bar`'s `BarsKeys::poll_from`: its last close, or on its first poll its
    /// seeds' newest close, waited for at most a seed's own request bound; two candles from none: the newest close and
    /// the forming one), each answer one frame naming its stream and its start; the next poll after the series'
    /// cadence. A failed GET is OANDA's answer (a 4xx: `Stale`) or a transport failure (`GapStart`), and the engine
    /// polls again after the session's backoff; either is noted for every stream of the poll (`BarsKeys::poll_failed`),
    /// whose next answer then hands the closes it missed as one fill (`bar`'s module doc).
    fn poll(
        &self,
        _route: &str,
        names: &[&str],
        asked: i64,
    ) -> Result<DataClientBusPolled, DataClientBusDialError> {
        let mut frames = Vec::with_capacity(names.len());
        let mut quiet = MAX_POLL;
        for name in names {
            let Some((instrument, word)) = name.split_once('@') else { continue };
            let Some(gran) = granularity(word) else { continue };
            let pace = pace_ms(word);
            let from = self.bars.poll_from(name, vike_transport::http::DEFAULT_TIMEOUT);
            let count = from.map_or(2, |last| tail_count(asked - last, pace));
            let body =
                fetch_candles_body(&self.rest, &self.config.rest_base, instrument, gran, count)
                    .map_err(|e| {
                        // The poll's frames are dropped with it: every stream of it missed this poll.
                        names.iter().for_each(|missed| self.bars.poll_failed(missed));
                        answered_says(format!("candle poll failed: {e}"), e.status)
                    })?;
            let from = from.map_or_else(|| "-".to_string(), |from| from.to_string());
            frames.push(format!("{name}\n{from}\n{body}"));
            quiet = quiet.min(bar_poll_cadence(pace));
        }
        Ok(DataClientBusPolled { frames, next: DataClientBusPollNext::After(quiet) })
    }

    /// A quote stream says its connection's gaps and its freshness; a bars stream its poll's gaps, `Live` after a
    /// frame's bars (the engine orders it).
    fn voice(&self, stream: &DataClientBusStream) -> DataClientBusVoice {
        match stream {
            DataClientBusStream::Top(_) => DataClientBusVoice {
                gaps: true,
                freshness: Some(FRESHNESS_THRESHOLD_QUOTES),
                ..Default::default()
            },
            DataClientBusStream::Bars(..) => {
                DataClientBusVoice { gaps: true, ..Default::default() }
            }
            _ => DataClientBusVoice::default(),
        }
    }
}

impl DataClientBusClientVenue for OandaBus {
    const DISPLAY: &'static str = "OANDA";
    const MARK_STREAMS_DEFAULT_ON: bool = false;
    /// The seed is the complete candles; the forming one comes with the first poll.
    const SEED_LAST_BAR_FORMING: bool = false;
    /// No DOM: the caps row refuses depth.
    const DEPTH_LEVELS: usize = 0;
    const SEEDS_QUOTES: bool = true;

    /// The newest `SEED_BARS` complete mid candles of `symbol` at `interval`, by the candles GET the poll makes, met to the
    /// stream (`bar`'s module doc): a first holder's newest close is recorded for the stream's first poll, and a later
    /// holder's seed ends where the stream stood when the read began.
    fn bars_seed(&self, symbol: Symbol, interval: BarInterval) -> Result<Vec<Bar>, String> {
        let (symbol, interval) = (symbol.as_str().to_string(), interval.to_string());
        let Some(gran) = granularity(&interval) else {
            return Err(RefusalOandaFeed::NoGranularity { symbol, interval }.to_string());
        };
        let instrument = crate::names::wire_name(&symbol)?;
        let name = bars_name(&instrument, &interval);
        let reads = self.bars.seed_begins(&name);
        let read =
            fetch_candles_body(&self.rest, &self.config.rest_base, &instrument, gran, SEED_BARS)
                .map(|body| crate::history::candles::parse_candles(&body))
                .map_err(|e| e.to_string());
        match reads {
            BarsSeed::First => {
                let newest =
                    read.as_ref().ok().and_then(|bars| bars.last()).map(|bar| bar.timestamp);
                self.bars.seeded(&name, newest);
                read
            }
            BarsSeed::EndsAt(last) => read.map(|mut bars| {
                bars.retain(|bar| bar.timestamp <= last);
                bars
            }),
            BarsSeed::AsRead => read,
        }
    }

    /// `symbol`'s first quote from the REST pricing endpoint (`bar::seed`: one combined request for a burst, paced,
    /// nothing made up), waited for at most `ASK_WAIT`; `None` when it seeds nothing.
    fn quote_seed(&self, symbol: Symbol) -> Result<Option<TickQuote>, String> {
        let instrument = crate::names::wire_name(symbol.as_str())?;
        let (reply, answer) = channel();
        if !self.ask_seed(Want { instrument, series: symbol.as_str().to_string(), reply }) {
            return Ok(None);
        }
        Ok(answer.recv_timeout(ASK_WAIT).ok())
    }
}

#[path = "feed_tests.rs"]
#[cfg(test)]
mod feed_tests;

#[path = "feed_property_tests.rs"]
#[cfg(test)]
mod feed_property_tests;

#[path = "recovery_disclosure_pin.rs"]
#[cfg(test)]
mod recovery_disclosure_pin;
