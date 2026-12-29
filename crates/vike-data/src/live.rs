//! `DataClient` — the live market-data seam, the live mirror of [`crate::store::hist::HistoryStore`].
//!
//! This carries over the proven contract from the retired vike-execution market-data prototype
//! (production-dead — the GUI never used it): **fire-and-forget**. `subscribe_*` starts a stream
//! and returns immediately; it never carries data itself. ALL data returns via the
//! [`DataClientSink`] handed to the client at CONSTRUCTION — the trait methods below never carry a
//! sink parameter, and there is no "subscribe with a callback" shape. An `Err` from a `subscribe_*`
//! call means the subscription could not be *started* (e.g. the OS refused a feed thread, or a bad
//! symbol was rejected up front); ongoing per-stream runtime faults (disconnects, reconnects,
//! resubscribe-after-drop) surface on the feed's own status/reconnect path, never through this
//! trait. Reconnect is the feed's concern, not the seam's.
//!
//! Capabilities-not-obligations (spec D7): a client that cannot serve a verb at all (e.g. a
//! bars-only feed asked for live trade prints) returns [`DataClientError::Unsupported`] rather than
//! pretending to subscribe. Quote/trade subscribe verbs exist on [`DataClient`] today per spec,
//! but every current implementation returns `Unsupported` for them — there is no live tick
//! producer yet (the R8 core lanes exist for this; [`DataClientSink`] grows `quote`/`trade` methods
//! the day a venue first implements one of these verbs).
//!
//! Sink methods must be cheap and effectively non-blocking: implementations are called from feed
//! worker threads on every closed bar / intrabar update / tick, so a slow sink stalls the feed.
//! Downstream is a lossless bar lane (`seed_bars`/`close_bar` — a missed close is a series hole)
//! plus a latest-wins conflating lane (`forming_bar`/`bar_close_tick`/`mark_tick`), the same
//! shape the Binance kline feed already assumes. `bar_close_tick` carries a kline feed's
//! candle-close snapshots; `mark_tick` is reserved for a venue's REAL mark/index price stream
//! (mark-slot semantics — the two land in different `PriceBoard` slots downstream).
//!
//! # Which price verb a feed must use (the producer side of the valuation law)
//!
//! Downstream, each price verb fills a DIFFERENT rung of `vike_execution::price_board`'s resolver
//! chain, and that chain is strictly ordered — `mark` > side-aware `bid`/`ask` > `last_trade` >
//! `bar_close`. A feed choosing the wrong verb therefore does not merely mislabel a number, it
//! re-ranks it against every other price for the same symbol. The mapping is fixed:
//!
//! - [`DataClientSink::mark_tick`] — ONLY a venue-published mark/index stream (the price that venue's
//!   own liquidation and funding engines key off). Today: binance-family `@markPrice@1s`,
//!   bybit `tickers.markPrice`, okx `mark-price`, hyperliquid `activeAssetCtx.markPx` — default ON
//!   for perps; aster `@markPrice@1s` is default OFF (unverified grammar — opt in with a
//!   `venue.aster.mark_streams = 1` row). Each venue's own `venue.<venue>.mark_streams = 0` row
//!   turns its stream off (decision 0095 retired the one-switch master).
//! - [`DataClientSink::quote`] — a BBO/quote or two-sided book top. Fills `bid`/`ask`.
//! - [`DataClientSink::top_of_book_tick`] — the node's price tap's THROTTLED copy of a top, for a symbol
//!   whose engine hears no tick of it (decision 0208). Fills `bid`/`ask` too, on the conflating lane,
//!   never the mark rung: a position is valued at its side, never the mid (owner, 2026-11-15).
//! - [`DataClientSink::trade`] — a real print. Fills `last_trade`.
//! - [`DataClientSink::bar_close_tick`] — a kline feed's candle close, from EVERY venue that serves
//!   klines (binance/aster/bybit/okx/hyperliquid/alpaca/ibkr). It is the LOWEST rung: an aggregate
//!   of a window that has already ended, up to one full interval stale.
//!
//! Note the classes overlap freely. A venue with no mark stream still fills the quote and trade
//! rungs whenever those subscriptions are open — alpaca's `dispatch` emits `quote`/`trade`
//! alongside `bar_close_tick`, and vike-desktop's `ensure_trade_feed_on` subscribes trades for ANY
//! venue as soon as an orderflow or tick chart is opened. Such a symbol is valued at its live
//! quote or last trade, not at its candle close; that is the intended law, not an accident.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use vike_marketdata::interval::BarInterval;
use vike_marketdata::{
    Bar, FundingRate, L2Book, L2BookLevel, L2BookUpdate, Symbol, TickQuote, TickTrade,
};
use vike_model::{
    DataLane, InstrumentKey, SeriesKey, StreamDelay, StreamLabel, StreamStatus, StreamWord, Venue,
};
use vike_utility::errors::{CarriedRefusal, Declared};

use crate::delivery::DataClientSinkDelivery;

/// Opaque handle to one `subscribe_*` call. Returned by [`DataClient::subscribe_bars`] /
/// `subscribe_quotes` / `subscribe_trades`; pass it back to [`DataClient::unsubscribe`] to stop
/// just that one stream (other subscriptions on the same client keep running).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DataClientSubscriptionId(pub u64);

/// Why a subscription could not be *started*. Deliberately small, mirroring the retired
/// vike-execution market-data prototype's start-failure error: ongoing per-stream faults (reconnect,
/// seed errors) ride the feed's own status/reconnect path, not here. `#[non_exhaustive]` —
/// clients may need new start-failure shapes without a breaking change.
///
/// `Subscribe`, `NotNow` and `Cap` hold the refusal with its id kept ([`CarriedRefusal`]: a feed's refusal enum hands
/// `refusal.carried()`, free text `.into()`), so the id survives the stream wire
/// (`vike_market_stream::wire::StreamDown::SubscribeError`'s `refusal_id`) and a person reads it once.
#[non_exhaustive]
pub enum DataClientError {
    /// A feed subscription could not be started (e.g. the OS refused a feed thread, or a bad
    /// symbol was rejected up front).
    Subscribe(CarriedRefusal),
    /// The client does not serve this verb at all (capabilities-not-obligations, spec D7) — e.g.
    /// a bars-only feed asked for `subscribe_trades`. The `&'static str` names the verb/reason.
    Unsupported(&'static str),
    /// NOT NOW: nothing was started and the same subscription may start on the caller's next pass (a link
    /// that is down, an ack that never came, a full budget, a draining session, a join still in progress).
    /// A caller that restarts itself on a transient refusal (the tradehub's late arm) decides on this variant.
    NotNow(CarriedRefusal),
    /// A CAP is full (a daemon already holds the most pumps, sessions or streams it is built to): a retry meets it
    /// again and only an operator mends it (raise the cap, drop a subscription). The tradehub keeps such a venue
    /// up and priceless where it can and otherwise ends its start with the status no supervisor restarts on.
    Cap(CarriedRefusal),
}

impl DataClientError {
    /// The refusal a `Subscribe`, `NotNow` or `Cap` carries, `None` for `Unsupported`.
    #[must_use]
    pub fn refusal(&self) -> Option<&CarriedRefusal> {
        match self {
            DataClientError::Subscribe(carried)
            | DataClientError::NotNow(carried)
            | DataClientError::Cap(carried) => Some(carried),
            DataClientError::Unsupported(_) => None,
        }
    }
}

/// The carried refusal's id (`None` for free text and `Unsupported`).
impl Declared for DataClientError {
    fn declared_id(&self) -> Option<&str> {
        self.refusal().and_then(Declared::declared_id)
    }
}

/// The variant and its words as a log and a banner read them: a carried refusal's `rendered()` (its id once, when it
/// has one), so a free-text refusal reads `Subscribe("…")` as it always did.
impl std::fmt::Debug for DataClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (variant, words) = match self {
            DataClientError::Subscribe(carried) => ("Subscribe", carried.rendered()),
            DataClientError::NotNow(carried) => ("NotNow", carried.rendered()),
            DataClientError::Cap(carried) => ("Cap", carried.rendered()),
            DataClientError::Unsupported(what) => ("Unsupported", (*what).to_owned()),
        };
        f.debug_tuple(variant).field(&words).finish()
    }
}

impl std::fmt::Display for DataClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DataClientError::Subscribe(msg) => write!(f, "live-data subscribe failed: {msg}"),
            DataClientError::Unsupported(what) => write!(f, "live-data verb unsupported: {what}"),
            DataClientError::NotNow(msg) => {
                write!(f, "live-data subscribe not started now (asked again later): {msg}")
            }
            DataClientError::Cap(msg) => {
                write!(f, "live-data subscribe refused by a full cap (an operator must act): {msg}")
            }
        }
    }
}

impl std::error::Error for DataClientError {}

/// The declared-capability refusal, DRIVEN off the venue's `vike_venues::VenueCapabilities.live_data` row
/// (w2-task-5) instead of each feed hand-writing its own `Unsupported` decision: `Ok(())` when
/// the venue's row declares `lane` served, the canonical [`DataClientError::Unsupported`] otherwise.
/// A feed's `subscribe_*` verb calls this FIRST (`require_live_verb(VENUE, DataLane::Tick(StreamLabel::Quotes))?;`)
/// so its refusal set can never drift from the declared matrix — the same
/// one-declaration-many-consumers discipline the order-path preflight applies to `VenueCapabilities`.
/// (Bridge feeds still hand-roll their refusals today; routing them through here is the noted
/// follow-up — their files are owned by sibling tasks.)
///
/// A venue with no bridge (`user`, `sim`) refuses every verb (the registry's fail-closed `UNSUPPORTED`
/// row): a feed that is not on the roster has no declared row to serve from.
pub fn require_live_verb(venue: Venue, lane: DataLane) -> Result<(), DataClientError> {
    if vike_venues::capabilities_for(venue).live_data.supports(lane) {
        return Ok(());
    }
    Err(DataClientError::Unsupported(match lane {
        DataLane::Bars(_) => "venue's declared VenueCapabilities.live_data serves no live bars",
        DataLane::Tick(StreamLabel::Quotes) => {
            "venue's declared VenueCapabilities.live_data serves no live quotes"
        }
        DataLane::Tick(StreamLabel::Trades) => {
            "venue's declared VenueCapabilities.live_data serves no live trade prints"
        }
        DataLane::Tick(StreamLabel::Book) => {
            "venue's declared VenueCapabilities.live_data serves no lossless L2 book lane"
        }
        DataLane::Tick(StreamLabel::Depth) => {
            "venue's declared VenueCapabilities.live_data serves no L2 depth-snapshot lane"
        }
    }))
}

/// Said once per process: a sink call named a venue word no [`Venue`] is ([`instrument_key_of`]).
static UNKNOWN_VENUE_SAID: std::sync::Once = std::sync::Once::new();

// shortcut: a depth snapshot, a status and a delay still name their instrument as text (`l2_snapshot`,
// `stream_status`, `data_delay`), so a sink that keys its maps by `InstrumentKey` types them here, per call; the door
// goes when those verbs take a key.
/// The TEXT door of a sink that keys its maps by [`InstrumentKey`]: a verb's two words as the key, the venue read
/// exactly ([`Venue::from_word`]) and the symbol interned (`vike_marketdata::Symbol::new`, a hit of this thread's
/// latest names on every call after a series' first). `None` for a word no venue is: said once per process, and the
/// caller drops the call.
///
/// ⚠ It interns the symbol, and an interned text is kept for the process's life, so it is for a frame of a key some
/// holder ADMITTED (a venue client's own frames), never for a word a peer names before it is admitted.
pub fn instrument_key_of(venue: &str, symbol: &str) -> Option<InstrumentKey> {
    let Some(typed) = Venue::from_word(venue) else {
        UNKNOWN_VENUE_SAID.call_once(|| {
            tracing::warn!(
                %venue,
                "a sink call named a venue this build does not know; its frames are dropped ({})",
                Venue::WORDS.join(", ")
            );
        });
        return None;
    };
    Some(InstrumentKey::new(typed, symbol))
}

/// The interval a TEXT bar subscription names, read once at its door ([`BarInterval::from_word`]): a wire op's
/// interval word on its way to [`DataClient::subscribe_bars`], which takes the typed value. A word no interval
/// names is refused as [`DataClientError::Subscribe`] carrying [`crate::refusals::RefusalData::IntervalUnknown`],
/// before any venue is asked.
pub fn bar_interval(word: &str) -> Result<BarInterval, DataClientError> {
    BarInterval::from_word(word).ok_or_else(|| {
        DataClientError::Subscribe(
            crate::refusals::RefusalData::IntervalUnknown { word: word.to_string() }.carried(),
        )
    })
}

/// Where a [`DataClient`]'s streamed data lands. Given to the client at CONSTRUCTION (never
/// threaded through `subscribe_*`/`unsubscribe`/`shutdown` — those stay fire-and-forget). A
/// single sink instance is typically shared (e.g. via `Arc<dyn DataClientSink>`) across every
/// subscription a client owns. `Send + Sync` — feeds call it from their own worker threads.
pub trait DataClientSink: Send + Sync {
    /// Seed a freshly (re)subscribed series with its recent history, ts-ascending, before live
    /// closes start arriving.
    ///
    /// Every bar verb names its series TYPED ([`SeriesKey`]: the venue, the interned symbol and the
    /// [`BarInterval`]), made once where the series enters (a feed's subscription, a stream receiver's key, a
    /// wire door), so no bar is parsed, interned or compared by its words on its way down. A sink that writes
    /// text (a wire frame, a store path, a log line) spells the key's words there.
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>);
    /// One bar has CLOSED — the lossless lane (a missed close is a series hole downstream).
    fn close_bar(&self, key: SeriesKey, bar: Bar);
    /// One TRADE-COUNT bar has closed (the key's interval is `BarInterval::Trades`, decision 0315):
    /// [`Self::close_bar`] with the bar's own CLOSE beside it, `close_ms`, the time of its `n`th trade. A count bar
    /// has no fixed width to add to its open, and [`Bar`] carries no close (an SDK row), so the close travels here.
    /// DEFAULT: `close_bar` without the close, so a sink that predates count bars takes one as an ordinary close;
    /// only a sink on the way to a core that reads the close (the tube, the datahub's strategy lane) overrides it.
    fn close_count_bar(&self, key: SeriesKey, bar: Bar, close_ms: i64) {
        let _ = close_ms;
        self.close_bar(key, bar);
    }
    /// A TRADE-COUNT series' seed: [`Self::seed_bars`] with each bar's close, index for index, in `closes`
    /// ([`Self::close_count_bar`]'s reason). DEFAULT: `seed_bars` without the closes.
    fn seed_count_bars(&self, key: SeriesKey, bars: Vec<Bar>, closes: Vec<i64>) {
        let _ = closes;
        self.seed_bars(key, bars);
    }
    /// The CLOSED bars of one series a reconnect missed, oldest first, each opened after the last close the series
    /// was handed: the lossless lane, as ONE message so a consumer can take them as one fill. DEFAULT: each bar as
    /// a [`Self::close_bar`], in order, so a sink that predates fills takes them as the closes they are; a sink
    /// that wraps another and overrides `close_bar` forwards this verb too, or a fill reaches its inner sink as
    /// closes.
    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        for bar in bars {
            self.close_bar(key, bar);
        }
    }
    /// An intrabar snapshot of the bar still forming — the conflating lane (latest-wins; drops
    /// are fine, only the newest snapshot matters).
    fn forming_bar(&self, key: SeriesKey, bar: Bar);
    /// The venue's REAL mark/index valuation price of the instrument `key` names — same conflating lane as
    /// `forming_bar`. This verb is reserved for a venue-published mark stream (binance-family
    /// `@markPrice@1s`, bybit `tickers` markPrice, okx `mark-price`, HL `activeAssetCtx` markPx):
    /// downstream it fills the `PriceBoard` MARK slot, the head of the valuation resolver chain,
    /// so it must never carry a candle close (mark-slot semantics, law-map A1). Kline-driven
    /// feeds emit their last-price snapshots through [`DataClientSink::bar_close_tick`] instead.
    ///
    /// Every tick verb names its instrument TYPED ([`InstrumentKey`]: the venue and the interned symbol), made once
    /// where the instrument enters (a feed's subscription, a pump's row, the stream receiver's bound key), so no tick
    /// is parsed, interned or compared by its words on its way down. A sink that writes text (a wire frame, a store
    /// path, a log line) spells the key's words there (`Venue::word`, `Symbol::as_str`: no allocation).
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64);
    /// The latest CANDLE-CLOSE last-price snapshot from a kline-driven feed (closed OR forming
    /// bar) — the conflating lane, same cheap/latest-wins contract as `mark_tick`. Split from
    /// `mark_tick` so the core can file it in the `PriceBoard` BAR-CLOSE slot (the resolver's
    /// fallback) rather than the MARK slot (the venue's real valuation price). DEFAULT no-op —
    /// existing sinks compile and behave unchanged until they opt in (the same additive-growth
    /// rule as `l2_snapshot`/`book_update`/`stream_status`).
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        let _ = (key, px, ts);
    }
    /// The latest TOP of book (`bid`, `ask`) of a symbol whose engine hears no tick of it, on the
    /// conflating lane (latest-wins, same contract as `mark_tick`): the node's price tap throttles it for
    /// a lane twin's or a labelled account's own symbol (decision 0208). Downstream it fills the
    /// `PriceBoard` QUOTE slots, side-aware (a long valued at the bid, a short at the ask), never the
    /// MARK slot: it is not the venue's mark. DEFAULT no-op, the additive-growth rule; a sink on the
    /// tap's way to the core forwards it.
    fn top_of_book_tick(&self, key: InstrumentKey, bid: f64, ask: f64, ts: i64) {
        let _ = (key, bid, ask, ts);
    }
    /// A full L2 depth snapshot for `symbol` — `bids`/`asks` as `(price, qty)` levels (a top-N
    /// partial book, or a folded full book). The conflating lane: latest-wins, drops are fine.
    /// `tick_size` is the instrument's authoritative price tick, carried so a book-consuming sink
    /// quantizes on the SAME grid the feed used (rather than re-inferring it from a truncated level
    /// set — which can diverge or jitter frame-to-frame); pass `0.0` if unknown. `ts` is the
    /// venue/receipt epoch-ms stamp. Default no-op — only sinks that consume a book (e.g. a DOM
    /// window's book store) override it, and only depth-capable feeds call it (spec D7).
    fn l2_snapshot(
        &self,
        venue: &str,
        symbol: &str,
        tick_size: f64,
        bids: Vec<L2BookLevel>,
        asks: Vec<L2BookLevel>,
        ts: i64,
    ) {
        let _ = (venue, symbol, tick_size, bids, asks, ts);
    }
    /// One L1 quote update (R8 tick lane) — same fire-and-forget/cheap contract as the bar
    /// verbs above; every distinct quote is a separate call (lossless downstream, unlike
    /// `forming_bar`/`mark_tick`'s conflation).
    fn quote(&self, key: InstrumentKey, quote: TickQuote);
    /// One executed-trade print (R8 tick lane) — same fire-and-forget/cheap contract.
    fn trade(&self, key: InstrumentKey, trade: TickTrade);
    /// One L2 book update (R8 tick lane) — same fire-and-forget/cheap contract. This is the
    /// FOLDED-STATE verb (whole book, no delta information): a sink that persists ticks must
    /// derive rows from it (e.g. top-of-book) or ignore it entirely and take the delta-preserving
    /// [`DataClientSink::book_update`] instead.
    ///
    /// The book arrives behind an [`Arc`] (perf audit finding #1): a pump keeping ONE standing
    /// book hands out `Arc::clone`s and mutates its own copy through `Arc::make_mut`, so an
    /// applied depth delta no longer deep-clones two whole `BTreeMap`s per emission — and the
    /// consumer that ends up dropping the last handle is whichever thread finishes last, not
    /// unconditionally the single-writer core. A sink needing an OWNED, mutable book clones
    /// explicitly (`(*book).clone()`); a sink that only reads gets it for free through `Deref`.
    /// Fan-out (see [`DataClientSinkTee`]) is a refcount bump per inner sink instead of a full copy.
    fn book(&self, key: InstrumentKey, book: Arc<L2Book>);
    /// One RAW L2 book update (delta / snapshot-anchor / §B status marker) — the RECORDABLE
    /// twin of [`DataClientSink::book`] (which carries folded state and cannot reconstruct
    /// deltas). Lossless lane, same fire-and-forget/cheap contract as `quote`/`trade`.
    /// DEFAULT no-op: only recording sinks opt in, and only feeds that maintain a
    /// seq-tracked book emit it (today: the polymarket pump in Book mode).
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        let _ = (key, update);
    }
    /// Stream-health disclosure (net-hardening §B). DEFAULT no-op: existing sinks compile and
    /// behave unchanged until they opt in. The feed's idle watchdog + reconnect path fire this —
    /// `GapStart` when a stream goes silent/errors, `Live` once it's re-seeded/recovered. `stream`
    /// is a [`StreamWord`]: the interval for bar lanes, the [`StreamLabel`] for tick lanes, or one of
    /// the reserved words that name no lane of a feed (the recorder's tape hole, a tick pump's link,
    /// the strategy lane's link).
    ///
    /// ⚠ **A sink decides the word with an exhaustive `match`**, never by its text: a word a consumer
    /// compared by spelling and spelled differently dropped that lane's gap and stale disclosures
    /// SILENTLY (the forty-day `depth` blind spot recorded in `crates/vike-store/src/live_rec.rs`'s
    /// `stream_status`).
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        let _ = (venue, symbol, stream, status);
    }
    /// The DELAY LABEL of one stream: real-time, delayed (with the venue's stated lag when known)
    /// or frozen, as the venue says for the data it actually SENT (decision 0140) — read off the
    /// data, never off what was requested. Sent when the label is first known (the stream's first
    /// labelled message, the moment of subscribe as far as a consumer can tell) and again whenever it
    /// CHANGES; never per message, so it adds no per-tick traffic. `stream` names the lane as
    /// [`DataClientSink::stream_status`] does.
    ///
    /// The label is INFORMATION, never a gate: no consumer refuses or holds an order, or blocks
    /// arming a strategy, on it (`vike_model::StreamDelay`'s module doc). DEFAULT no-op — the same
    /// additive-growth rule as `l2_snapshot`/`book_update`/`stream_status`, so only a venue that
    /// labels its streams sends it and only a sink that shows or records it overrides it.
    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        let _ = (venue, symbol, stream, delay);
    }
    /// The venue's PUBLIC funding rate of a perpetual and its next settlement time, as the venue's
    /// market feed states them ([`FundingRate`]: `rate` per `interval_ms`, `next_timestamp` the settlement it
    /// applies to). Latest-wins like `mark_tick`: a newer observation supersedes an unsent older one.
    /// Producers: the binance family's `@markPrice@1s` (`r`, `T`), bybit `tickers`
    /// (`fundingRate`, `nextFundingTime`), okx `funding-rate`, hyperliquid `activeAssetCtx.funding`
    /// (hourly) and deribit's perpetual `ticker` (continuous accrual, discretized hourly by its bridge).
    /// It is MARKET data, never an account's settlement: a paper engine charges funding from it, a live
    /// engine books its venue's own settlement events and ignores it. DEFAULT no-op — the
    /// additive-growth rule of `stream_status`/`data_delay`, so only a sink that carries it overrides it.
    fn funding(&self, key: InstrumentKey, funding: FundingRate) {
        let _ = (key, funding);
    }
}

/// Inside an `impl DataClientSink`, the [`DataClientSink::l2_snapshot`] that hands every argument,
/// unchanged, to the sink in the field `$inner` — the one spelling of a decorator's pure forward
/// (its seven-line signature is the trait's; the default would DROP every depth snapshot). A
/// decorator that does anything else with a snapshot writes the method by hand.
///
/// `L2BookLevel` is spelled `::vike_marketdata::L2BookLevel`, so the invoking crate names
/// `vike-marketdata` as a dependency of its own (every sink that writes this verb does).
#[macro_export]
macro_rules! forward_l2_snapshot {
    ($inner:ident) => {
        fn l2_snapshot(
            &self,
            venue: &str,
            symbol: &str,
            tick_size: f64,
            bids: Vec<::vike_marketdata::L2BookLevel>,
            asks: Vec<::vike_marketdata::L2BookLevel>,
            ts: i64,
        ) {
            self.$inner.l2_snapshot(venue, symbol, tick_size, bids, asks, ts);
        }
    };
}

/// How a hub obtains one venue's [`DataClient`]: the venue slug and the sink its events go to, to a
/// started client or the reason there is none. The one shape the datahub's broker and market-data hub
/// and the gatewayhub's data lane take, so a test hands any of them a scripted client the same way.
pub type DataClientBuilder = Box<
    dyn Fn(&str, Arc<dyn DataClientSink>) -> Result<Box<dyn DataClient + Send>, String>
        + Send
        + Sync,
>;

/// The live market-data seam — the live mirror of [`crate::store::hist::HistoryStore`]. A venue adapter
/// implements this directly on its feed type to start/stop live streams; all data flows out
/// through the [`DataClientSink`] given to the client at construction, never through this trait's
/// return values. Fire-and-forget: `subscribe_*` starts a stream and returns immediately; see the
/// module doc for the `Err` / runtime-fault split and the capabilities-not-obligations rule.
pub trait DataClient {
    /// Start streaming closed + forming bars for `(symbol, interval)`. Returns a
    /// [`DataClientSubscriptionId`] to later pass to [`DataClient::unsubscribe`]. Both arrive typed: a text door
    /// (a wire op) reads its interval word with [`bar_interval`] and interns its symbol before it asks.
    fn subscribe_bars(
        &mut self,
        symbol: Symbol,
        interval: BarInterval,
    ) -> Result<DataClientSubscriptionId, DataClientError>;
    /// Start streaming L1 quotes for `symbol`. `Err(Unsupported)` if the client serves no quote
    /// feed (capabilities-not-obligations, spec D7). The symbol arrives interned, as
    /// [`DataClient::subscribe_bars`]' does: a text door (a wire op) interns it once, after it admitted the
    /// subscription, and every tick of it is handed on under that one handle.
    fn subscribe_quotes(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError>;
    /// Start streaming executed trades for `symbol`. `Err(Unsupported)` if the client serves no
    /// trade feed.
    fn subscribe_trades(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError>;
    /// Start streaming L2 book updates for `symbol`. `Err(Unsupported)` if the client serves no
    /// book feed (capabilities-not-obligations, spec D7). A book subscription MAY also imply
    /// derived `DataClientSink::quote` emissions (top-of-book changes) — a concrete client
    /// documents its exact behavior (see the polymarket feed's pump, tick-producer Task 3).
    fn subscribe_book(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError>;
    /// Start streaming L2 depth SNAPSHOTS for `symbol` (delivered via [`DataClientSink::l2_snapshot`];
    /// the DOM's conflating book lane, distinct from the lossless tick-lane `subscribe_book`/`book`).
    /// Default `Unsupported` — only venues with a live depth feed override it; every other client
    /// inherits this and stays a no-op (capabilities-not-obligations).
    fn subscribe_depth(
        &mut self,
        symbol: Symbol,
    ) -> Result<DataClientSubscriptionId, DataClientError> {
        let _ = symbol;
        Err(DataClientError::Unsupported("no live depth feed"))
    }
    /// Stop exactly the stream `id` names. Unknown ids (already stopped, or never issued by this
    /// client) are a no-op — never panics.
    fn unsubscribe(&mut self, id: DataClientSubscriptionId);
    /// Raise this client's stop flags and RETURN AT ONCE — join nothing, block on nothing. Phase one
    /// of a teardown across SEVERAL clients: run it on every client first, and each one's threads are
    /// already winding down by the time the first [`DataClient::shutdown`]/[`DataClient::unsubscribe`]
    /// join is entered.
    ///
    /// Why it exists: a feed thread learns it should stop on its next socket read timeout — 2 s on
    /// every on-driver venue (`crates/vike-bridge-core/src/websocket_session/spec.rs`'s `row`) — so a
    /// caller that stops one stream at a time pays that timeout PER SOCKET. `vike-recorder`'s
    /// teardown did exactly that, outside its own bounded region, which put its total stop time on a
    /// collision course with the unit's `TimeoutStopSec=` as a profile grew (a binance subscription
    /// is two threads per symbol). With this, the whole profile costs about ONE timeout.
    ///
    /// DEFAULT no-op — the additive-growth rule this trait already uses for `l2_snapshot` /
    /// `book_update` / `stream_status`. A client that does not override it is still torn down
    /// correctly by `shutdown`; it simply does not get the head start, so its cost stays serial. The
    /// registry-backed feeds implement it as [`DataClientRegistry::raise_stops`].
    fn begin_shutdown(&mut self) {}
    /// Change the DELIVERY CLASS ([`crate::delivery::DataClientSinkDelivery`]) of the subscription on
    /// `(symbol, lane)` — what the client's tube may do with that lane's frames when its reader
    /// lags. Keyed by `(symbol, lane)` and not by [`DataClientSubscriptionId`]: a venue session shares ONE
    /// real subscription between the datahub's hub and its recorder, and the recorder can join (or
    /// leave) a depth key the hub already holds WITHOUT a new `subscribe_*` call, so the class has
    /// to be changeable on a stream that is already open. It may also be called BEFORE
    /// `subscribe_depth` (and the like), so a fresh subscription starts at the class; a client that
    /// serves a class change remembers it for the key.
    ///
    /// The caller asks for the strongest class its holders need; a client may serve a stronger one,
    /// never a weaker one. DEFAULT `Ok(())`, no effect — the additive-growth rule this trait already
    /// uses: an in-process client has no queue to lag (the feed thread publishes inline), so it
    /// delivers every frame whatever the class. Only a remote client, whose frames cross a bounded
    /// queue, implements it.
    fn set_delivery(
        &mut self,
        symbol: &str,
        lane: StreamLabel,
        class: DataClientSinkDelivery,
    ) -> Result<(), DataClientError> {
        let _ = (symbol, lane, class);
        Ok(())
    }
    /// Is the subscription `id` permanently dead — still held by the caller, never going to stream
    /// again? The liveness hook for a broker that refcounts one real subscription behind several
    /// holders: it believes the key live while `id` is held, so without this question it would never
    /// ask for the key again. A broker that sees `true` unsubscribes `id` and subscribes afresh.
    ///
    /// DEFAULT `false`: an in-process client reports a failed feed on its own status path and
    /// reconnects it itself. A remote client reports a held subscription its daemon refused for good
    /// on replay.
    fn is_dead(&self, id: DataClientSubscriptionId) -> bool {
        let _ = id;
        false
    }
    /// Stop every stream this client owns and release any resources (join feed threads, etc.) —
    /// deterministic teardown, mirroring the retired vike-execution market-data prototype's handle
    /// shutdown.
    fn shutdown(&mut self);
}

/// The per-subscription feed-thread registry every registry-backed venue feed shares (dedup A6, wave 3):
/// [`DataClientSubscriptionId`] allocation, one stop flag + one `JoinHandle` per subscription, stop+join of
/// exactly one stream ([`DataClientRegistry::stop_join`] — the `unsubscribe` body) or of them all
/// ([`DataClientRegistry::shutdown`]). Nothing is ever detached — the deterministic-teardown rule.
///
/// This was pasted per venue (binance/bybit/okx/hyperliquid/polymarket, `next_id` + `subs` +
/// identical unsubscribe/shutdown drains); the venue keeps only its own context (sink/status/wake)
/// and hands this registry a thread body taking the fresh stop flag. The optional `spawn_hook`
/// runs ON each spawned thread before the body — the seam a venue threads
/// `vike_utility::affinity::pin_current_thread` through WITHOUT this crate turning on `vike-utility`'s
/// `affinity` feature: `vike-trader` links this crate, and the `light-consumers` lane
/// (`scripts/ci_feature_suite.sh`) refuses `core_affinity` in its tree.
///
/// Converted: bybit, binance, okx, hyperliquid, polymarket (the whole text-WS market-feed set).
pub struct DataClientRegistry {
    next_id: u64,
    subs: HashMap<DataClientSubscriptionId, (Arc<AtomicBool>, std::thread::JoinHandle<()>)>,
    spawn_hook: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl DataClientRegistry {
    /// An empty registry with no spawn hook.
    pub fn new() -> Self {
        DataClientRegistry { next_id: 0, subs: HashMap::new(), spawn_hook: None }
    }

    /// An empty registry whose `hook` runs ON every spawned feed thread, before its body — e.g.
    /// the venue's affinity pin (`vike_utility::affinity::pin_current_thread(MarketData, venue)`).
    pub fn with_spawn_hook(hook: impl Fn() + Send + Sync + 'static) -> Self {
        DataClientRegistry { next_id: 0, subs: HashMap::new(), spawn_hook: Some(Arc::new(hook)) }
    }

    /// Spawn `body` on its own named thread with a fresh [`DataClientSubscriptionId`] + dedicated stop flag
    /// (handed to `body` — the venue builds its own feed context around it). An OS thread-spawn
    /// failure is returned (not panicked) so `DataClient::subscribe_*` can map it to a
    /// [`DataClientError`].
    pub fn spawn(
        &mut self,
        thread_name: String,
        body: impl FnOnce(Arc<AtomicBool>) + Send + 'static,
    ) -> std::io::Result<DataClientSubscriptionId> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let hook = self.spawn_hook.clone();
        let h = std::thread::Builder::new().name(thread_name).spawn(move || {
            if let Some(hook) = hook {
                hook();
            }
            body(stop_thread)
        })?;
        let id = DataClientSubscriptionId(self.next_id);
        self.next_id += 1;
        self.subs.insert(id, (stop, h));
        Ok(id)
    }

    /// Stop + JOIN exactly the stream `id` names; every other subscription keeps running. Unknown
    /// ids (already stopped, or never issued) are a no-op — never panics.
    pub fn stop_join(&mut self, id: DataClientSubscriptionId) {
        if let Some((stop, h)) = self.subs.remove(&id) {
            stop.store(true, Ordering::Relaxed);
            let _ = h.join();
        }
    }

    /// Raise every stop flag and JOIN NOTHING — phase one of the raise-all-then-join idiom, exposed
    /// so a caller holding SEVERAL clients can run that phase across all of them before any join.
    ///
    /// This is the difference between a teardown that costs one socket read-timeout and one that
    /// costs the SUM of them. A feed thread notices its flag on its next read timeout (2 s on every
    /// on-driver venue — `crates/vike-bridge-core/src/websocket_session/spec.rs`'s `row`), so
    /// raising N flags and then joining N threads costs about one timeout, while
    /// raise-join-raise-join costs N of them. [`Self::shutdown`] has always had that property WITHIN
    /// one registry; the recorder's teardown holds one registry PER SUBSCRIBED VENUE and reaches it
    /// across them (`crates/vike-recorder/src/runtime.rs`'s `stop_all`), which is what this is for.
    ///
    /// Idempotent, and safe on a registry that is about to be shut down anyway: raising an
    /// already-raised flag is a store of `true` over `true`.
    pub fn raise_stops(&mut self) {
        for (stop, _) in self.subs.values() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    /// Deterministic teardown: raise EVERY stop flag first (so all threads wind down in parallel),
    /// then JOIN every feed thread.
    pub fn shutdown(&mut self) {
        self.raise_stops();
        for (_, (_, h)) in self.subs.drain() {
            let _ = h.join();
        }
    }

    /// Number of live (registered) subscriptions.
    pub fn len(&self) -> usize {
        self.subs.len()
    }

    /// Whether no subscription is registered.
    pub fn is_empty(&self) -> bool {
        self.subs.is_empty()
    }

    /// Whether `id` is still registered (not yet unsubscribed/shut down).
    pub fn contains(&self, id: DataClientSubscriptionId) -> bool {
        self.subs.contains_key(&id)
    }
}

impl Default for DataClientRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Fan a single feed's sink calls out to every inner sink, in order — lets a venue feed's ONE
/// sink slot (given at `DataClient` construction) drive multiple destinations at once, e.g. the
/// core ingest adapter plus a tick-recording sink (tick-producer composition, spec D7). Each
/// verb forwards to every entry of the `Vec` in order before returning, so downstream ordering
/// across sinks matches the caller's.
pub struct DataClientSinkTee(pub Vec<Arc<dyn DataClientSink>>);

impl DataClientSink for DataClientSinkTee {
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        for sink in &self.0 {
            sink.seed_bars(key, bars.clone());
        }
    }
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        for sink in &self.0 {
            sink.close_bar(key, bar.clone());
        }
    }
    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        for sink in &self.0 {
            sink.fill_bars(key, bars.clone());
        }
    }
    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        for sink in &self.0 {
            sink.forming_bar(key, bar.clone());
        }
    }
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        for sink in &self.0 {
            sink.mark_tick(key, px, ts);
        }
    }
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        // Must forward, NOT inherit the trait default (a no-op) — else composing a feed's sink
        // into a DataClientSinkTee silently drops every candle-close tick and the core's bar-close price
        // slot goes stale (same failure mode as the l2_snapshot comment below).
        for sink in &self.0 {
            sink.bar_close_tick(key, px, ts);
        }
    }
    fn top_of_book_tick(&self, key: InstrumentKey, bid: f64, ask: f64, ts: i64) {
        // Must forward, NOT inherit the trait default (a no-op), as `bar_close_tick` above.
        for sink in &self.0 {
            sink.top_of_book_tick(key, bid, ask, ts);
        }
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
        // Must forward, NOT inherit the trait default (a no-op) — else composing a feed's sink into
        // a DataClientSinkTee (the recorder path) silently drops every depth snapshot and the DOM book store
        // never updates (the book reads permanently STALE). All but the last entry get a clone.
        for sink in &self.0 {
            sink.l2_snapshot(venue, symbol, tick_size, bids.clone(), asks.clone(), ts);
        }
    }
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        // Must forward, NOT inherit the trait default (a no-op) — else composing the recorder
        // into a DataClientSinkTee silently drops every recordable book event (same failure mode as the
        // l2_snapshot comment above).
        for sink in &self.0 {
            sink.book_update(key, update.clone());
        }
    }
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        for sink in &self.0 {
            sink.quote(key, quote.clone());
        }
    }
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        for sink in &self.0 {
            sink.trade(key, trade.clone());
        }
    }
    fn book(&self, key: InstrumentKey, book: Arc<L2Book>) {
        // Refcount bump per inner sink — the pre-`Arc` shape deep-cloned the whole book here,
        // once per extra destination (perf audit finding #1).
        for sink in &self.0 {
            sink.book(key, Arc::clone(&book));
        }
    }
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        for sink in &self.0 {
            sink.stream_status(venue, symbol, stream, status);
        }
    }
    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        // Must forward, NOT inherit the trait default (a no-op) — else composing a labelling feed
        // into a DataClientSinkTee silently drops every delay label (same failure mode as `l2_snapshot`).
        for sink in &self.0 {
            sink.data_delay(venue, symbol, stream, delay);
        }
    }
    fn funding(&self, key: InstrumentKey, funding: FundingRate) {
        // Must forward, NOT inherit the trait default (a no-op) — else a paper engine behind a
        // DataClientSinkTee never hears a funding rate (same failure mode as `l2_snapshot`).
        for sink in &self.0 {
            sink.funding(key, funding.clone());
        }
    }
}

/// What a live subscription should be streaming RIGHT NOW, and under which group — the half of a
/// recording subscription that is NOT a client. The recorder's runtime asks it once per tick; the
/// client is a separate object.
///
/// `Err` means UNKNOWN, never empty: the caller leaves that subscription's streams exactly as they
/// are (`crates/vike-recorder/src/runtime.rs`'s module doc argues why — reconciling against an
/// empty set during a directory outage unsubscribes every live book). A legitimately empty set is
/// `Ok(empty)`, and that DOES unsubscribe.
///
/// `Send` because the broker that owns clients is shared across threads and a resolver travels
/// with its feed; every implementation in the tree holds only owned data.
pub trait SymbolResolver: Send {
    /// The group (family) name every symbol of this resolver is recorded under, or `None` for an
    /// explicit list, which records per-symbol. It becomes a `group=` DIRECTORY, so it must be
    /// path-safe (`vike_paths::store_path::refuse_a_path_hostile_symbol`).
    fn group(&self) -> Option<&str>;
    /// The symbols that should be streaming at `now_ms`.
    fn desired(&mut self, now_ms: i64) -> Result<BTreeSet<String>, String>;
}

/// An explicit symbol list: the same set at every instant, and no group.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SymbolResolverFixed(BTreeSet<String>);

impl SymbolResolverFixed {
    pub fn new<I, S>(symbols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self(symbols.into_iter().map(Into::into).collect())
    }
}

impl SymbolResolver for SymbolResolverFixed {
    fn group(&self) -> Option<&str> {
        None
    }
    fn desired(&mut self, _now_ms: i64) -> Result<BTreeSet<String>, String> {
        Ok(self.0.clone())
    }
}

#[path = "feed_registry_tests.rs"]
#[cfg(test)]
mod feed_registry_tests;

#[path = "live_tests.rs"]
#[cfg(test)]
mod live_tests;
