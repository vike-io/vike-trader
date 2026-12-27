//! `DataClientStrategyLane` - the tradehub's PRICE path to the datahub's strategy lane: a `vike_data::DataClient` whose
//! frames come from `Request::StrategyOpen`'s socket instead of a venue socket
//! (`docs/decisions/0164-one-daemon-owns-every-venue-connection-vike-gatewayhub.md` verdict 2,
//! `docs/decisions/0167-one-live-data-tube-vike-market-stream-on-a-data-plane-tier.md`).
//!
//! # What it is, and what it is not
//!
//! The RECEIVING ENGINE is the tube's `vike_market_stream::market::DataClientStream`, unchanged: it owns
//! the reconnecting reader, the in-band `Sub`/`Unsubscribe`, the replay of the held set under its original
//! ids, the sequence checks and the gap disclosure. This module supplies the two things the engine asks
//! its host for - the dial ([`StreamOpenerStrategyLane`], a `StreamOpener`) and the sink it delivers into
//! ([`DataClientSinkStrategyLaneLink`]) - and one rule on top (the next section). There is no `StratUpdate` verb and no
//! `Response::Strategy` frame: the lane's grammar after the open reply IS the tube's.
//!
//! # Loss is disclosed under its OWN word, at the instant it happens
//!
//! The tradehub's link dead-man keeps one window per disclosing SOURCE
//! (`crates/vike-execution/src/link_deadman.rs`'s `DeadManLink`), derived from the status's `stream`
//! word (`vike_venues::link_deadman::DeadManLinkSource::of`). When the engine loses the session it discloses a
//! `GapStart` for every held lane under that lane's word, which is the VENUE's word: a `Live` from the
//! venue's own socket (forwarded by the datahub) would close it, and this link's `Live` would close an
//! outage the venue's socket disclosed. [`DataClientSinkStrategyLaneLink`] therefore recognises the engine's link-loss
//! `GapStart` (the session is marked down when it is called, and the peer forwards nothing on a down
//! session: [`DataClientSinkStrategyLaneLink`]'s doc), WITHHOLDS it and discloses ONE `GapStart` per held symbol under
//! `vike_model::StreamWord::StrategyLink`, stamped with when the gap OPENED (the engine's own stamp: the last frame
//! delivered, never the arrival clock). Everything else the engine says (a status the peer forwarded, a
//! hole disclosure, a dead lane) passes through untouched, and `Stale` is never synthesized.
//!
//! The gap CLOSES with a `Live` under the same word, for a symbol: at the re-acknowledgement of the LAST
//! of its lanes after the reconnect (each lane's engine `Live` is withheld in turn; a sibling that came
//! back cannot vouch for a lane the peer refused for good), when nothing is owed any more because the
//! last owed lane was unsubscribed during the outage ([`DataClientStrategyLane::unsubscribe`]; a lane the engine ended
//! on its own was never owed), and when the feed is shut down or dropped: **a `Disconnected` disclosed for a key is always
//! followed by a `Live` from the SAME source, or by process exit** (the dead-man's gap-closure
//! invariant). A lane the peer refuses for good on replay leaves its symbol's gap open until its owner
//! gives it up, loudly, exactly as the engine leaves its own. A link-loss `GapStart` for a symbol the feed
//! no longer holds (the engine's list was computed before an unsubscribe took the symbol away) is not
//! disclosed at all: nothing could ever close it.
//!
//! # A holed book lane waits for its anchor
//!
//! The pump sends the book as an anchor and DELTAS ([`L2BookUpdate`]), and a lost frame (the bounded queue
//! at either hop; the engine discloses it as a `GapStart`/`Live` pair under the book word, not the link's)
//! leaves a delta stream that no longer applies. The tube has no resync frame, so [`DataClientSinkStrategyLaneLink`] does the
//! one safe thing locally: from the hole until the next snapshot it WITHHOLDS the symbol's deltas and
//! counts them ([`DataClientStrategyLane::book_deltas_withheld`]), and [`DataClientStrategyLane::book_needs_anchor`] says the book
//! the consumer holds is stale. W12's consumer: poll it (or treat the book-word `GapStart` as the same
//! fact) and trust the book again only after an anchor.
//!
//! # A count series re-folded by a restarted datahub is not handed on twice
//!
//! The datahub folds a trade-count key (`"60t"`, decision 0315) in RAM, and a restarted one numbers it again from its
//! store (`crates/vike-datahub/src/strat/count_bars.rs`'s module doc). A store that lacks trades the old process counted
//! (a crash's unflushed buffer, a flush that failed twice) makes the new fold's seed END before the last bar the
//! consumer was handed, and its first closes REPEAT trades the consumer folded: the same bars again when the feed's
//! warm-up brings the lost trades back after the cut, or bars cut later when a trade is lost for good. Handed on, they
//! would make the consumer replace its history with the short seed and fold the repeats as new bars (the core judges
//! its arms and steps its strategies on them a second time: `vike-core`'s `CoreThread::count_bar_close` appends a bar
//! that does not open before its last one). The datahub cannot know what a session folded; [`DataClientSinkStrategyLaneLink`]
//! does, by the newest close it handed on per count series:
//!
//! - a count seed whose last close is before it is WITHHELD (the consumer keeps its own bars, which reach further),
//!   said once at `warn`;
//! - a count close whose bar OPENS before it is WITHHELD: its first trade is older than one the consumer folded;
//! - a TRADE of a pair a held count series counts (the fold hands those too, decision 0315 point 8) that is older than
//!   the newest of the pair's trades handed on is WITHHELD. A link that holds no count series takes no lock per trade.
//!
//! One fold takes its trades in time order (`crates/vike-store/src/live_rec/writer.rs`'s `TradeReplayFilter::take`), so
//! its bar never opens before the close before it, and a datahub that kept running seeds a reconnect from the bars it
//! kept, which reach the last close: only a re-numbered fold is withheld. An open or a trade IN the newest millisecond
//! passes, because a burst of one millisecond is legal.
//!
//! # Numbers
//!
//! The frame ceilings, the symbol guard and the heartbeat range are `crate::proto`'s `SL_*` (the datahub
//! states them for its own side); the waits of this link are [`StrategyLaneTimings`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use vike_data::delivery::DataClientSinkDelivery;
use vike_data::{DataClient, DataClientError, DataClientSink, DataClientSubscriptionId};
use vike_hub_protocol::auth::HubKeys;
use vike_hub_protocol::call::HubCallError;
use vike_market_stream::market::{DataClientStream, StreamLinkProbe};
use vike_market_stream::opener::{
    RECONNECT_BASE, RECONNECT_MAX, StreamConnection, StreamLimits, StreamOpener, StreamTimings,
};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{
    Bar, L2Book, L2BookLevel, L2BookUpdate, L2BookUpdateKind, Symbol, TickQuote, TickTrade,
};
use vike_model::{InstrumentKey, SeriesKey, StreamDelay, StreamLabel, StreamStatus, StreamWord};
use vike_utility::errors::FailureOutcome;
use vike_utility::mutex::lock;

use crate::client::DatahubClient;
use crate::proto::{
    STRATEGY_LANE_FRAME_CEILING_BYTES, STRATEGY_LANE_HEARTBEAT_MAX, STRATEGY_LANE_HEARTBEAT_MIN,
    STRATEGY_LANE_MAX_SYMBOL_BYTES, STRATEGY_LANE_READ_FLOOR, STRATEGY_LANE_UP_FRAME_CEILING_BYTES,
};

/// How long the open reply may stay silent. It is a pure lookup on the daemon (a table read and a slot
/// reserved; nothing waits on a venue), so a wedged daemon is called dead in seconds.
pub const STRATEGY_OPEN_REPLY: Duration = Duration::from_secs(15);

/// How long a `subscribe_*` waits for its `SubscribeOk`/`SubscribeError`. The datahub acks after the hop-one
/// subscribe it forwards returned, which is milliseconds; this bounds a half-open socket, and the
/// tradehub's per-venue feed mutex is held for at most this long.
///
/// **It must be the LONGEST wait of the chain** `tradehub > datahub > gatewayhub`: the datahub's own
/// subscribe at the gatewayhub waits for a dial in flight and then the gatewayhub's ack
/// (`GATEWAY_SUB_REPLY_TIMEOUT`, 10 s). The dial wait is `FIRST_CONNECT_WAIT` (2 s, once) for a keyless stream, so
/// 12 s, and the per-opener `GATEWAY_CREDENTIALED_FIRST_DIAL_WAIT` (13 s: the venue handshake inside the open) for a
/// credentialed one, so 23 s: 25 s outlasts both. At 10 s the tradehub gave up at about the moment the datahub
/// did and an operator read a bare timeout where the refusal's words were on their way.
/// `crates/vike-datahub/src/strat/limits.rs` holds the relations in `const _`s.
pub const STRATEGY_SUB_REPLY: Duration = Duration::from_secs(25);

/// The write timeout of the lane socket for its life: a client frame is tens of bytes, so a write
/// blocked this long is a peer that has stopped reading.
pub const STRATEGY_STREAM_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Every wait this link makes, in one value a test can narrow. The defaults are the constants above,
/// `crate::proto::STRATEGY_LANE_READ_FLOOR` and the tube's reconnect delays (`vike_market_stream::opener`'s
/// `RECONNECT_BASE`, `RECONNECT_MAX`); ⚠ they are floors in production's mouth (a window shorter than
/// the daemon's heartbeat tears a healthy lane down), which is why nothing but a test narrows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StrategyLaneTimings {
    /// The idle bound of the `StrategyOpen` reply.
    pub open_reply: Duration,
    /// The tube engine's waits: the ack of a `subscribe_*` ([`STRATEGY_SUB_REPLY`]), the floor of the
    /// read deadline against the next frame (`max(floor, 3 x heartbeat)`), the reconnect delays.
    pub stream: StreamTimings,
}

impl Default for StrategyLaneTimings {
    fn default() -> Self {
        Self {
            open_reply: STRATEGY_OPEN_REPLY,
            stream: StreamTimings {
                sub_reply: STRATEGY_SUB_REPLY,
                stream_read_floor: STRATEGY_LANE_READ_FLOOR,
                reconnect_base: RECONNECT_BASE,
                reconnect_max: RECONNECT_MAX,
            },
        }
    }
}

/// A stated heartbeat period as a `Duration`, clamped into
/// [`STRATEGY_LANE_HEARTBEAT_MIN`]`..=`[`STRATEGY_LANE_HEARTBEAT_MAX`]: a period outside the range is a daemon bug, and the
/// client runs the nearest legal deadline rather than believe it.
pub fn stated_heartbeat(heartbeat_ms: u64) -> Duration {
    Duration::from_millis(heartbeat_ms)
        .clamp(STRATEGY_LANE_HEARTBEAT_MIN, STRATEGY_LANE_HEARTBEAT_MAX)
}

/// An error as a `datahub <addr>: strategy lane: ...` sentence. Decided by nothing (decision 0301): no failure the
/// datahub's client makes opens with its address (`DatahubClient::connect_strategy_lane`'s refusals included), so
/// the address is written once, here.
fn datahub_text(addr: &str, e: &dyn std::fmt::Display) -> String {
    format!("datahub {addr}: strategy lane: {e}")
}

/// The datahub's strategy lane behind one address and one Trade key, as the tube's [`StreamOpener`]: it dials,
/// authenticates under `Scope::Trade`, sends `Request::StrategyOpen{venue, network}` and reads
/// `Response::StrategyOpened{session, heartbeat_ms}` - the last positional frame the socket carries.
///
/// `Debug` shows the address, the network and which scopes hold a key, never a key (`HubKeys` redacts).
#[derive(Clone)]
pub struct StreamOpenerStrategyLane {
    addr: String,
    keys: Arc<HubKeys>,
    network: Option<String>,
    timings: StrategyLaneTimings,
    grid_moved: Option<StrategyLaneGridMoved>,
}

/// **What hears the datahub's grid push** (decision 0337) on a strategy-lane feed ([`StreamOpenerStrategyLane::on_grid_moved`]):
/// the venue, the symbols whose kept rows moved (empty: every symbol of the venue) and the datahub's stamp. Called on
/// the feed's reader thread, so it only hands the word on.
pub type StrategyLaneGridMoved = Arc<dyn Fn(vike_model::Venue, &[String], i64) + Send + Sync>;

impl std::fmt::Debug for StreamOpenerStrategyLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamOpenerStrategyLane")
            .field("addr", &self.addr)
            .field("keys", &self.keys)
            .field("network", &self.network)
            .field("timings", &self.timings)
            .field("grid_moved", &self.grid_moved.is_some())
            .finish()
    }
}

impl StreamOpenerStrategyLane {
    /// An opener for the datahub at `addr` (`host:port`), signing with `keys` (which must hold the Trade
    /// key: without it every dial is refused locally, nothing dialled), on the venue's main network.
    pub fn new(addr: impl Into<String>, keys: HubKeys, timings: StrategyLaneTimings) -> Self {
        Self { addr: addr.into(), keys: Arc::new(keys), network: None, timings, grid_moved: None }
    }

    /// The same opener for a venue's other network (Hyperliquid's `VenueNetwork::Testnet` word, the one
    /// venue whose feed follows the account tier). `None` is the main network.
    #[must_use]
    pub fn on_network(mut self, network: Option<&str>) -> Self {
        self.network = network.map(str::to_string);
        self
    }

    /// The same opener handing the datahub's grid push to `hear` (decision 0337): each `GridMoved` frame, and every
    /// session it opens as the venue's whole list moved (a change the datahub recorded while this feed was away is
    /// read again).
    #[must_use]
    pub fn on_grid_moved(mut self, hear: StrategyLaneGridMoved) -> Self {
        self.grid_moved = Some(hear);
        self
    }
}

impl StreamOpener for StreamOpenerStrategyLane {
    fn addr(&self) -> &str {
        &self.addr
    }

    fn peer(&self) -> &'static str {
        "datahub"
    }

    fn limits(&self) -> StreamLimits {
        StreamLimits {
            up_frame_ceiling_bytes: STRATEGY_LANE_UP_FRAME_CEILING_BYTES,
            down_frame_ceiling_bytes: STRATEGY_LANE_FRAME_CEILING_BYTES,
            max_symbol_bytes: STRATEGY_LANE_MAX_SYMBOL_BYTES,
        }
    }

    fn timings(&self) -> StreamTimings {
        self.timings.stream
    }

    fn failure_text(&self, e: &io::Error) -> String {
        datahub_text(&self.addr, e)
    }

    fn open(&self, venue: &str, observe: &dyn Fn(&TcpStream)) -> io::Result<StreamConnection> {
        let client = DatahubClient::connect_strategy_lane(&self.addr, &self.keys, |s| observe(s))?;
        // The form the connection negotiated: the open goes in it, so the datahub writes the tube down in it.
        let codec = client.body_codec();
        let (info, stream) = client.strategy_open(
            venue,
            self.network.as_deref(),
            self.timings.open_reply,
            STRATEGY_STREAM_WRITE_TIMEOUT,
        )?;
        // A new session: whatever the datahub recorded while this feed had none is read again (decision 0337).
        if let Some(typed) = vike_model::Venue::from_word(venue) {
            self.grid_moved(typed, &[], 0);
        }
        Ok(StreamConnection {
            stream,
            session: info.session,
            // The datahub states no epoch on this lane: a restart is a dropped socket, and the engine
            // replays the held set on the next session.
            epoch: 0,
            heartbeat: stated_heartbeat(info.heartbeat_ms),
            delivery_class: info.delivery_class,
            funding: info.funding,
            bar_fill: info.bar_fill,
            codec,
        })
    }

    fn grid_moved(&self, venue: vike_model::Venue, symbols: &[String], stamp: i64) {
        if let Some(hear) = &self.grid_moved {
            hear(venue, symbols, stamp);
        }
    }
}

/// **One dial and one read of a perpetual's STORED funding settlements** strictly between `after` and `before`
/// (epoch-ms) on the datahub's strategy lane at `addr`, signed with `keys` (which must hold the Trade key):
/// `(settlement time, rate, price)` ascending, the price `None` where the store holds none. The shape a
/// restarted paper engine's catch-up reads (`vike_core::CoreConfig::funding_history`, which the tradehub fills
/// with this). Every failure, a daemon without `FEATURE_FUNDING_HISTORY` included, is the `Err` text.
pub fn funding_history(
    addr: &str,
    keys: &HubKeys,
    venue: &str,
    symbol: &str,
    after: i64,
    before: i64,
) -> Result<Vec<(i64, f64, Option<f64>)>, String> {
    if before.saturating_sub(after) < 2 {
        return Ok(Vec::new());
    }
    let mut client = DatahubClient::connect_strategy_lane(addr, keys, |_| {})
        .map_err(|e| datahub_text(addr, &e))?;
    let rows = client
        .strategy_funding_history(venue, symbol, after + 1, before - 1)
        .map_err(|e| datahub_text(addr, &e))?;
    Ok(rows.iter().filter_map(|r| r.funding_rate.map(|rate| (r.ts, rate, r.mark))).collect())
}

/// **One dial and one read of a STORED bar series** in `[start, end]` (epoch-ms, inclusive) on the datahub's
/// strategy lane at `addr`, signed with `keys` (which must hold the Trade key): the venue's own candles, or the
/// `source` lane of them (a user's `user-<label>` import), the read a live strategy mount's declared input makes
/// (decision 0271's live half). Every failure, a daemon without `FEATURE_INPUT_BARS` included, is the `Err` text.
pub fn input_bars(
    addr: &str,
    keys: &HubKeys,
    venue: &str,
    symbol: &str,
    interval: &str,
    source: Option<&str>,
    start: i64,
    end: i64,
) -> Result<Vec<Bar>, String> {
    let mut client = DatahubClient::connect_strategy_lane(addr, keys, |_| {})
        .map_err(|e| datahub_text(addr, &e))?;
    client
        .strategy_input_bars(venue, symbol, interval, source, start, end)
        .map_err(|e| datahub_text(addr, &e))
}

/// **One dial and one read of a perpetual's STORED PERP METRICS** in `[start, end]` (epoch-ms, inclusive) on the
/// datahub's strategy lane at `addr`, signed with `keys` (which must hold the Trade key): the `kind=perp_metrics`
/// rows, every producer's, ts-ascending, the read a live strategy mount's declared perp-metrics input makes (decision
/// 0328, verdict 4; the caller merges one `ts`'s rows, `vike_data::perp_metrics_log::merged_by_ts`). Every failure, a
/// daemon without `FEATURE_PERP_METRICS` included, is the `Err` text.
pub fn perp_metrics(
    addr: &str,
    keys: &HubKeys,
    venue: &str,
    symbol: &str,
    start: i64,
    end: i64,
) -> Result<Vec<vike_marketdata::PerpMetric>, String> {
    let mut client = DatahubClient::connect_strategy_lane(addr, keys, |_| {})
        .map_err(|e| datahub_text(addr, &e))?;
    client.strategy_perp_metrics(venue, symbol, start, end).map_err(|e| datahub_text(addr, &e))
}

/// **One dial and one read of a symbol's FACTS** on the datahub's strategy lane at `addr`, signed with `keys` (which
/// must hold the Trade key): the store's recorded row of `(venue, symbol)`, else the venue's public catalog row the
/// datahub reads once through the gatewayhub (decision 0285's amendment of 2026-11-16: a paper account that holds no
/// trade lease). Every failure is the `Err`: what it DID (`HubCallError::failure_outcome`: `Refused` is the datahub's
/// answer, a daemon without `FEATURE_SYMBOL_FACTS` and a refused key included; any other word is a link that carried
/// none and says nothing about the symbol) and its text.
pub fn symbol_facts(
    addr: &str,
    keys: &HubKeys,
    venue: &str,
    symbol: &str,
) -> Result<vike_model::SymbolProperties, (FailureOutcome, String)> {
    let failed = |e: HubCallError| (e.failure_outcome(), datahub_text(addr, &e));
    let mut client = DatahubClient::connect_strategy_lane(addr, keys, |_| {}).map_err(failed)?;
    client.strategy_symbol_facts(venue, symbol).map_err(failed)
}

/// **One dial and one read of the STORED FORECASTS** the live strategies published for `(venue, symbol)`, decided in
/// `[start, end]` (epoch-ms, inclusive), on the datahub's strategy lane at `addr`, signed with `keys` (which must hold
/// the Trade key): the `kind=exec_forecast` rows the tradehub's model drift rule compares with its reference. Every
/// failure, a daemon without `FEATURE_FORECASTS` included, is the `Err` text.
pub fn forecasts(
    addr: &str,
    keys: &HubKeys,
    venue: &str,
    symbol: &str,
    start: i64,
    end: i64,
) -> Result<Vec<vike_data::ExecForecastRow>, String> {
    let mut client = DatahubClient::connect_strategy_lane(addr, keys, |_| {})
        .map_err(|e| datahub_text(addr, &e))?;
    client.strategy_forecasts(venue, symbol, start, end).map_err(|e| datahub_text(addr, &e))
}

#[derive(Default)]
struct Ledger {
    /// Symbol -> when its strat-link gap OPENED (disclosed under `StreamWord::StrategyLink`, not yet closed).
    gaps: BTreeMap<String, i64>,
    /// `(symbol, lane word)` whose engine-side link-loss `GapStart` was withheld: the engine's `Live`
    /// for the pair is withheld in turn, and the LAST one of a symbol's pairs closes its strat-link gap
    /// (a lane the peer refuses for good never gets one, so a live sibling cannot mask it).
    withheld: HashSet<(String, StreamWord)>,
    /// Symbol -> how many subscriptions the feed holds on it (counted BEFORE the engine is asked, and
    /// given back when a subscribe fails or an unsubscribe returns). The engine's link-loss `GapStart` of
    /// a symbol the feed no longer holds is not disclosed: it is the pre-computed list of a loss racing
    /// the unsubscribe that took the symbol away, and a gap opened for it would never get its `Live`.
    holding: BTreeMap<String, usize>,
    /// Symbols whose book lane was HOLED (a `GapStart` under the book word that is not the link's) and
    /// has not been re-anchored since: book DELTAS are withheld until a snapshot arrives.
    book_stale: BTreeSet<String>,
    /// How many book deltas were withheld that way, ever.
    book_deltas_withheld: u64,
    /// A trade-count series -> the newest close handed on (a seed's last close, or a close): what the consumer holds
    /// it through (the module doc's "A count series re-folded by a restarted datahub"). Kept for the link's life, as the
    /// consumer keeps the series' bars.
    count_closes: HashMap<SeriesKey, i64>,
    /// A pair some held count series counts -> the newest of its trades handed on (`i64::MIN` before the first).
    counted_trades: HashMap<InstrumentKey, i64>,
}

/// The sink the tube's engine delivers into: every verb is forwarded to the host's sink unchanged,
/// except the link-loss `GapStart` and the `Live` that closes it, a holed book lane's deltas, and a count seed,
/// count close or counted pair's trade the consumer holds already (the module doc).
///
/// ⚠ **The discriminator is the engine's own state.** `down` answers "is the session marked down
/// right now"; the reader calls `stream_status` for a loss after marking the session down and before it
/// redials, holding no lock, while a status the PEER forwards is only ever read off an open session. So a
/// `GapStart` seen while `down()` is the link's, and one seen while it is not (a forwarded venue status,
/// a hole disclosure, a dead lane) is not, whatever its word. A sink that cannot tell treats nothing as
/// a link loss (`down` unset), which is the engine's plain behaviour.
///
/// ⚠ **It forwards FOURTEEN verbs by hand, and a verb added to `DataClientSink` with a default body would
/// compile here and be silently dropped.** `strategy_tests.rs`'s `every_sink_verb_is_forwarded` lists them.
pub struct DataClientSinkStrategyLaneLink {
    inner: Arc<dyn DataClientSink>,
    down: OnceLock<Box<dyn Fn() -> bool + Send + Sync>>,
    ledger: Mutex<Ledger>,
    /// Whether `Ledger::counted_trades` holds a pair, read before each trade: a link that counts nothing takes no lock
    /// per trade.
    counting: AtomicBool,
}

impl DataClientSinkStrategyLaneLink {
    /// A sink delivering into `inner`.
    pub fn new(inner: Arc<dyn DataClientSink>) -> Self {
        Self {
            inner,
            down: OnceLock::new(),
            ledger: Mutex::new(Ledger::default()),
            counting: AtomicBool::new(false),
        }
    }

    /// The newest close handed on for `key` when a count verb's `first` (a seed's last close, or a bar's open) falls
    /// before it: the verb repeats what the consumer holds (the module doc's "A count series re-folded by a restarted
    /// datahub"). Otherwise `None`, and the watermark moves up to `last` (the verb's close). Either way the pair's
    /// trades are watched from now on.
    fn count_repeats(&self, key: SeriesKey, first: i64, last: i64) -> Option<i64> {
        let mut st = lock(&self.ledger);
        st.counted_trades.entry(key.instrument).or_insert(i64::MIN);
        self.counting.store(true, Ordering::Relaxed);
        let newest = st.count_closes.entry(key).or_insert(i64::MIN);
        // shortcut: a repeat whose repeated trades all sit in the newest close's own millisecond passes (a burst of
        // one millisecond looks the same); key on the venue's trade id once the lane carries one.
        if first < *newest {
            return Some(*newest);
        }
        *newest = (*newest).max(last);
        None
    }

    /// The feed gave up the last count series of `symbol`: its trades are handed on as they come again.
    fn uncounted(&self, symbol: &str) {
        let mut st = lock(&self.ledger);
        st.counted_trades.retain(|pair, _| pair.symbol.as_str() != symbol);
        self.counting.store(!st.counted_trades.is_empty(), Ordering::Relaxed);
    }

    fn is_down(&self) -> bool {
        self.down.get().is_some_and(|down| down())
    }

    /// How many symbols have a strat-link gap disclosed and not yet closed (a diagnostic).
    pub fn open_gaps(&self) -> usize {
        lock(&self.ledger).gaps.len()
    }

    /// The feed is about to ask the engine for a subscription on `symbol`: count it, so a link-loss
    /// `GapStart` the engine delivers from inside (or right after) the call finds the symbol held.
    fn hold(&self, symbol: &str) {
        *lock(&self.ledger).holding.entry(symbol.to_string()).or_insert(0) += 1;
    }

    /// Give back one count of `symbol` (a subscribe that failed, or an unsubscribe that returned).
    fn unhold(st: &mut Ledger, symbol: &str) {
        if let Some(n) = st.holding.get_mut(symbol) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                st.holding.remove(symbol);
            }
        }
    }

    /// A subscribe the engine refused: give its count back.
    fn hold_failed(&self, symbol: &str) {
        Self::unhold(&mut lock(&self.ledger), symbol);
    }

    /// Close `symbol`'s strat-link gap, if one is open, with the stamp it opened at. The caller holds the
    /// ledger: a `Live` closing a gap must not overtake the `GapStart` it closes, and both are sent under
    /// the one lock.
    fn close_gap(&self, st: &mut Ledger, venue: &str, symbol: &str) {
        if let Some(at) = st.gaps.remove(symbol) {
            self.inner.stream_status(
                venue,
                symbol,
                StreamWord::StrategyLink,
                StreamStatus::Live { gap_started_timestamp_ms: Some(at) },
            );
        }
    }

    /// A held subscription of `(symbol, word)` was given up. `others_on_pair` says whether another held
    /// subscription remains on the pair, `others_on_symbol` whether one remains on the symbol that the
    /// engine still serves (a lane it ended is no reason to keep a symbol's gap open). The withheld
    /// `Live` of a pair nobody holds any more is forgotten (a later genuine `Live` for it must pass), and
    /// a symbol nobody serves any more has its open strat-link gap CLOSED here and now: the engine drops
    /// an unsubscribed lane from its replay and says nothing, so without this the dead-man's window for
    /// the key would stay open until it tripped. A gap whose remaining lanes have ALL been
    /// re-acknowledged is closed too (the given-up lane was the one still owed).
    fn released(
        &self,
        venue: &str,
        symbol: &str,
        word: StreamWord,
        others_on_pair: bool,
        others_on_symbol: bool,
    ) {
        let mut st = lock(&self.ledger);
        Self::unhold(&mut st, symbol);
        if !others_on_pair {
            st.withheld.remove(&(symbol.to_string(), word));
        }
        if !others_on_symbol {
            st.withheld.retain(|(s, _)| s != symbol);
            st.book_stale.remove(symbol);
            self.close_gap(&mut st, venue, symbol);
        } else if !st.withheld.iter().any(|(s, _)| s == symbol) {
            self.close_gap(&mut st, venue, symbol);
        }
    }

    /// The feed is going away: close every open strat-link gap. A removed feed has no lane left to be in
    /// doubt about, and a window left open for it would trip the dead-man on a feed nobody reads (the
    /// gap-closure invariant: a `GapStart` is followed by its `Live` or by process exit). Idempotent.
    fn close_all(&self, venue: &str) {
        let mut st = lock(&self.ledger);
        st.withheld.clear();
        st.book_stale.clear();
        st.holding.clear();
        let symbols: Vec<String> = st.gaps.keys().cloned().collect();
        for symbol in symbols {
            self.close_gap(&mut st, venue, &symbol);
        }
    }

    /// Whether `symbol`'s book lane was holed and no anchor has arrived since.
    fn book_stale(&self, symbol: &str) -> bool {
        lock(&self.ledger).book_stale.contains(symbol)
    }

    /// How many book deltas were withheld while a lane waited for its anchor, ever.
    fn book_deltas_withheld(&self) -> u64 {
        lock(&self.ledger).book_deltas_withheld
    }
}

impl DataClientSink for DataClientSinkStrategyLaneLink {
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.inner.seed_bars(key, bars);
    }

    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        self.inner.close_bar(key, bar);
    }

    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.inner.fill_bars(key, bars);
    }

    // A trade-count bar's close goes on beside it (decision 0315): the defaults would drop it into the time verbs. What
    // the consumer holds already is withheld (the module doc's "A count series re-folded by a restarted datahub").
    fn seed_count_bars(&self, key: SeriesKey, bars: Vec<Bar>, closes: Vec<i64>) {
        if let Some(&last) = closes.last()
            && let Some(newest) = self.count_repeats(key, last, last)
        {
            tracing::warn!(
                venue = key.instrument.venue.word(),
                symbol = key.instrument.symbol.as_str(),
                interval = %key.interval,
                seed_last_close = last,
                held_through = newest,
                "datahub strategy lane: a trade-count seed ends before the bars the consumer holds (a restarted \
                 datahub whose store lacks trades it counted); it is withheld, and so is every bar that repeats them"
            );
            return;
        }
        self.inner.seed_count_bars(key, bars, closes);
    }

    fn close_count_bar(&self, key: SeriesKey, bar: Bar, close_ms: i64) {
        if self.count_repeats(key, bar.timestamp, close_ms).is_some() {
            return;
        }
        self.inner.close_count_bar(key, bar, close_ms);
    }

    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        self.inner.forming_bar(key, bar);
    }

    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.inner.mark_tick(key, px, ts);
    }

    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.inner.bar_close_tick(key, px, ts);
    }

    fn funding(&self, key: InstrumentKey, funding: vike_marketdata::FundingRate) {
        self.inner.funding(key, funding);
    }

    fn l2_snapshot(
        &self,
        venue: &str,
        symbol: &str,
        tick_size: f64,
        bids: Vec<L2BookLevel>,
        asks: Vec<L2BookLevel>,
        ts: i64,
    ) {
        // A whole book is a re-anchor, whoever sent it.
        lock(&self.ledger).book_stale.remove(symbol);
        self.inner.l2_snapshot(venue, symbol, tick_size, bids, asks, ts);
    }

    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        self.inner.quote(key, quote);
    }

    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        // A counted pair's trade older than one handed on is a restarted datahub's repeat (the module doc). The same
        // millisecond passes: the `shortcut:` at `count_repeats`.
        if self.counting.load(Ordering::Relaxed) {
            let mut st = lock(&self.ledger);
            if let Some(newest) = st.counted_trades.get_mut(&key) {
                if trade.timestamp < *newest {
                    return;
                }
                *newest = trade.timestamp;
            }
        }
        self.inner.trade(key, trade);
    }

    fn book(&self, key: InstrumentKey, book: Arc<L2Book>) {
        // A whole folded book is a re-anchor, whoever sent it.
        lock(&self.ledger).book_stale.remove(key.symbol.as_str());
        self.inner.book(key, book);
    }

    /// An ANCHOR (`L2BookUpdateKind::Snapshot`) always passes and re-bases the lane; a DELTA passes unless
    /// the lane was holed since its last anchor, in which case it is withheld and counted: applied to a
    /// book that is missing a frame it would silently corrupt it, and the hole was disclosed already (the
    /// book lane's `GapStart`/`Live` pair, [`DataClientStrategyLane::book_needs_anchor`]).
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        let symbol = key.symbol.as_str();
        {
            let mut st = lock(&self.ledger);
            if update.kind == L2BookUpdateKind::Snapshot {
                st.book_stale.remove(symbol);
            } else if st.book_stale.contains(symbol) {
                st.book_deltas_withheld += 1;
                return;
            }
        }
        self.inner.book_update(key, update);
    }

    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        match status {
            StreamStatus::GapStart { .. }
                if !self.is_down() && stream == StreamWord::Lane(StreamLabel::Book) =>
            {
                // A hole in the book lane that is not the link's: a delta may be missing, and the tube
                // has no resync frame, so deltas wait for the next anchor.
                lock(&self.ledger).book_stale.insert(symbol.to_string());
                self.inner.stream_status(venue, symbol, stream, status);
            }
            StreamStatus::GapStart { at_timestamp_ms: at_ts_ms } if self.is_down() => {
                let mut st = lock(&self.ledger);
                if !st.holding.contains_key(symbol) {
                    return;
                }
                st.withheld.insert((symbol.to_string(), stream));
                if !st.gaps.contains_key(symbol) {
                    st.gaps.insert(symbol.to_string(), at_ts_ms);
                    // Under the lock: a `Live` closing this gap (an unsubscribe on a caller's thread)
                    // must not overtake the `GapStart` it closes.
                    self.inner.stream_status(
                        venue,
                        symbol,
                        StreamWord::StrategyLink,
                        StreamStatus::GapStart { at_timestamp_ms: at_ts_ms },
                    );
                }
            }
            StreamStatus::Live { .. } => {
                let mut st = lock(&self.ledger);
                if st.withheld.remove(&(symbol.to_string(), stream)) {
                    // The gap closes at the symbol's LAST owed lane: a sibling lane that came back
                    // cannot vouch for one the peer refused for good.
                    if !st.withheld.iter().any(|(s, _)| s == symbol) {
                        self.close_gap(&mut st, venue, symbol);
                    }
                } else {
                    drop(st);
                    self.inner.stream_status(venue, symbol, stream, status);
                }
            }
            _ => self.inner.stream_status(venue, symbol, stream, status),
        }
    }

    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        self.inner.data_delay(venue, symbol, stream, delay);
    }
}

/// A `vike_data::DataClient` over the datahub's strategy lane for ONE venue (and network): the tradehub
/// holds one per distinct venue. See the module doc.
///
/// Same contract as the gatewayhub's remote client, because it is the same engine: it never blocks the
/// caller's mutex (a down link answers a transient `Err` with no wait; the only waits are the peer's ack
/// and one in-flight first dial), construction never dials, the held set replays under its original ids
/// after a reconnect, `begin_shutdown` is a frame, and `Unsupported(&'static str)` crosses by interning.
pub struct DataClientStrategyLane {
    client: DataClientStream,
    sink: Arc<DataClientSinkStrategyLaneLink>,
    /// The subscriptions this feed holds: id -> `(symbol, lane word)`. The pair is what the sink's ledger
    /// is keyed on, so a release knows what the symbol still has.
    held: HashMap<u64, (String, StreamWord)>,
}

impl std::fmt::Debug for DataClientStrategyLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataClientStrategyLane")
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}

impl DataClientStrategyLane {
    /// A feed for `venue` delivering into `sink`. **Never blocks and never dials on the caller's thread**
    /// (the engine's reader dials), so a datahub that is down at construction is a link that is down, not
    /// a failed constructor. The only `Err` is the OS refusing a thread.
    pub fn new(
        opener: StreamOpenerStrategyLane,
        venue: &str,
        sink: Arc<dyn DataClientSink>,
    ) -> io::Result<Self> {
        let sink = Arc::new(DataClientSinkStrategyLaneLink::new(sink));
        let client =
            DataClientStream::new(opener, venue, Arc::clone(&sink) as Arc<dyn DataClientSink>)?;
        let probe = client.link_probe();
        // The engine's reader may already be running; a status it delivers before this line is set is
        // not a link loss (nothing was ever up), and `is_down` reads `false` until then.
        let _ = sink.down.set(Box::new(move || !probe.is_up()));
        Ok(Self { client, sink, held: HashMap::new() })
    }

    /// The venue this feed serves.
    pub fn venue(&self) -> &str {
        self.client.venue()
    }

    /// Whether a session is open and acknowledged right now.
    pub fn is_up(&self) -> bool {
        self.client.is_up()
    }

    /// A non-owning view of this feed's session, for a holder that reports the link and does not hold the feed.
    pub fn link_probe(&self) -> StreamLinkProbe {
        self.client.link_probe()
    }

    /// How many symbols have a strat-link gap disclosed and not yet closed.
    pub fn open_link_gaps(&self) -> usize {
        self.sink.open_gaps()
    }

    /// **Does `symbol`'s book lane wait for an anchor?** `true` from the moment a hole in the lane was
    /// disclosed (a `GapStart` under the book word that is not this link's: a delta may be missing, and the
    /// tube has no resync frame) until a snapshot of it arrives. While it is `true` every DELTA of the
    /// symbol is withheld ([`DataClientStrategyLane::book_deltas_withheld`]), so the consumer's book is never advanced
    /// past the hole: it is stale (its own last anchor plus the deltas before the hole), not corrupt. The
    /// sender anchors at once when it can see the loss (the gatewayhub's session queue) and otherwise on
    /// its next periodic anchor, at most `ANCHOR_EVERY` (2 s) after the book next changes.
    pub fn book_needs_anchor(&self, symbol: &str) -> bool {
        self.sink.book_stale(symbol)
    }

    /// How many book deltas this feed withheld while a lane waited for its anchor, ever.
    pub fn book_deltas_withheld(&self) -> u64 {
        self.sink.book_deltas_withheld()
    }

    /// **The CEX tick pump for `symbol`** (the tube's `SubscriptionOperation::Ticks`), its book on the symbol's one grid
    /// at the gatewayhub (G4-b): not a `DataClient` verb, so inherent here as it is on the engine.
    pub fn subscribe_ticks(
        &mut self,
        symbol: &str,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.sink.hold(symbol);
        let r = self.client.subscribe_ticks(symbol);
        self.track(r, symbol, StreamWord::TickLink)
    }

    fn track(
        &mut self,
        r: Result<DataClientSubscriptionId, DataClientError>,
        symbol: &str,
        word: StreamWord,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        match &r {
            Ok(id) => {
                self.held.insert(id.0, (symbol.to_string(), word));
            }
            Err(_) => self.sink.hold_failed(symbol),
        }
        r
    }
}

impl Drop for DataClientStrategyLane {
    /// A feed dropped without `shutdown` closes its open gaps too (idempotent after one that did).
    fn drop(&mut self) {
        self.sink.close_all(self.client.venue());
    }
}

impl DataClient for DataClientStrategyLane {
    fn subscribe_bars(
        &mut self,
        symbol: Symbol,
        interval: BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.sink.hold(symbol.as_str());
        let r = self.client.subscribe_bars(symbol, interval);
        self.track(r, symbol.as_str(), StreamWord::Bars(interval))
    }

    fn subscribe_quotes(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.sink.hold(symbol.as_str());
        let r = self.client.subscribe_quotes(symbol);
        self.track(r, symbol.as_str(), StreamWord::Lane(StreamLabel::Quotes))
    }

    fn subscribe_trades(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.sink.hold(symbol.as_str());
        let r = self.client.subscribe_trades(symbol);
        self.track(r, symbol.as_str(), StreamWord::Lane(StreamLabel::Trades))
    }

    fn subscribe_book(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        self.sink.hold(symbol.as_str());
        let r = self.client.subscribe_book(symbol);
        self.track(r, symbol.as_str(), StreamWord::Lane(StreamLabel::Book))
    }

    /// A depth lane is the conflating snapshot lane, and a strategy that asked for depth SNAPSHOTS on a
    /// trading link cannot take a superseded one: the lane's class is raised to `Lossless` BEFORE the
    /// subscribe, so the floor rides the `Sub` (and every replay of it). Only this verb raises anything.
    /// A daemon that does not advertise the delivery class cannot honour the floor: that is said at
    /// `warn` and the subscription runs conflated, as the feed broker does for any client.
    fn subscribe_depth(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        if let Err(e) = self.client.set_delivery(
            symbol.as_str(),
            StreamLabel::Depth,
            DataClientSinkDelivery::Lossless,
        ) {
            tracing::warn!(
                venue = %self.client.venue(),
                symbol = symbol.as_str(),
                error = %e,
                "datahub strategy lane: depth snapshots cannot be made lossless on this link; \
                 the lane runs conflated"
            );
        }
        self.sink.hold(symbol.as_str());
        let r = self.client.subscribe_depth(symbol);
        self.track(r, symbol.as_str(), StreamWord::Lane(StreamLabel::Depth))
    }

    fn unsubscribe(&mut self, id: DataClientSubscriptionId) {
        self.client.unsubscribe(id);
        if let Some((symbol, word)) = self.held.remove(&id.0) {
            let others_on_pair = self.held.values().any(|(s, w)| *s == symbol && *w == word);
            // ⚠ A lane the engine ended on its own (`lane_died`: a callback panicked) is still in `held`
            // and the engine cannot be asked about it (`is_dead` is false for an id it removed). That is
            // harmless to the gap: the sink closes a symbol's gap when NOTHING is owed (every pair it
            // withheld a `Live` for is re-acknowledged or given up), and the ended lane was never owed.
            let others_on_symbol = self.held.values().any(|(s, _)| *s == symbol);
            let counts = |w: &StreamWord| matches!(w, StreamWord::Bars(BarInterval::Trades(_)));
            if counts(&word) && !self.held.values().any(|(s, w)| *s == symbol && counts(w)) {
                self.sink.uncounted(&symbol);
            }
            self.sink.released(
                self.client.venue(),
                &symbol,
                word,
                others_on_pair,
                others_on_symbol,
            );
        }
    }

    fn set_delivery(
        &mut self,
        symbol: &str,
        lane: StreamLabel,
        class: DataClientSinkDelivery,
    ) -> Result<(), DataClientError> {
        self.client.set_delivery(symbol, lane, class)
    }

    fn is_dead(&self, id: DataClientSubscriptionId) -> bool {
        self.client.is_dead(id)
    }

    fn begin_shutdown(&mut self) {
        self.client.begin_shutdown();
    }

    /// Stops the engine, then closes every strat-link gap still open: a feed being torn down (a hot
    /// reload, a disarm) has no lane left to be in doubt about, and the dead-man's window for it would
    /// otherwise stay open until it tripped on a feed nobody reads.
    fn shutdown(&mut self) {
        self.client.shutdown();
        self.sink.close_all(self.client.venue());
    }
}

#[cfg(test)]
#[path = "strategy_tests.rs"]
mod strategy_tests;
