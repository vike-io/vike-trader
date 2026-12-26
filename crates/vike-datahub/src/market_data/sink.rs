//! [`DataClientSinkMarketDataHub`] — the ONE [`DataClientSink`] every venue client this hub builds is constructed with.
//!
//! One instance, shared, and that is legal because every `DataClientSink` verb carries `venue` and
//! `symbol`: the sink routes on those rather than on which client called it.
//!
//! # Every verb is WAIT-FREE (§6.1)
//!
//! Replace a latest-wins slot, or `push_back` on a bounded deque, and set a dirty bit. **No
//! serialization, no socket, no blocking send, no unbounded queue.** This is
//! `crates/vike-store/src/live_rec.rs`'s `RecorderSink` and `crates/bridges/polymarket/src/feed/tap.rs`'s
//! `RawTap` idiom verbatim — *"losing a frame is acceptable; affecting the live feed is not"* —
//! except that here a loss is COUNTED and DISCLOSED.
//!
//! # ⚠ EVERY DEFAULTED VERB IS SPELLED OUT, INCLUDING THE ONES THAT DO NOTHING
//!
//! `crates/vike-data/src/live.rs`'s `DataClientSink` splits into REQUIRED methods (which cannot be
//! forgotten) and DEFAULTED ones (which can). The defaults are more than the three §6.1 names:
//! `bar_close_tick`, `top_of_book_tick` (decision 0208's amendment), `l2_snapshot`, `book_update`,
//! `stream_status` and `data_delay` (decision 0140).
//! Forgetting one is a one-line omission that compiles, passes every type check, and produces *"a
//! subscription that connects, seeds, validates checksums and reports healthy while delivering
//! nothing"* — §6.1's own documented
//! failure, and the exact thing `crates/vike-data/src/live.rs`'s `DataClientSinkTee` carries in-source comments
//! about after a missing override silently dropped every depth snapshot.
//!
//! So every one is written out here WITH ITS REASON, never inherited.
//!
//! # ⚠ A data verb returns BEFORE any lookup unless a key of its lane exists, and that is not micro-optimisation
//!
//! polymarket's `subscribe_book` **derives** L1 quotes (the reason `crates/vike-recorder/src/runtime.rs`'s
//! `VenueFeed::narrow` hook exists), and the store holds 329M polymarket quote rows over 40 days. So
//! `quote` is HOT on the busiest venue in the store, and `trade`, `book` and `l2_snapshot` are as hot on every
//! `Shared` client the recorder or a strategy holds: a `Weak::upgrade`, the map lock and a lookup per call would be
//! pure cost on a feed thread for a box where no window holds a key of that lane. One atomic per lane
//! ([`MarketDataLaneKeys`]) answers that box, and a verb named by text is typed only past it.
//!
//! # A key is typed, once
//!
//! The hub's entries are keyed by `vike_model::InstrumentKey`. A tick verb (`quote`, `trade`, `book`: the stream
//! receiver and the routing sink hand the key) looks it up with no text read; a verb still named by text (a depth
//! snapshot, a status, a delay) types its names once, at `vike_data::live::instrument_key_of`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Weak};

use vike_data::DataClientSink;
use vike_data::live::instrument_key_of;
use vike_marketdata::{Bar, L2Book, L2BookLevel, L2BookUpdate, TickQuote, TickTrade};
use vike_model::{InstrumentKey, SeriesKey, StreamDelay, StreamLabel, StreamStatus, StreamWord};

use super::hub::{
    MarketDataBookState, MarketDataHub, MarketDataQuoteState, lane_index, push_trade, store_book,
    store_delay, store_quote, store_status,
};

/// How many entries the hub holds on each lane, written under the hub's `keys` write lock wherever an entry is
/// made or reaped: a data verb's first question (the module doc), and the routing sink's, which hands market
/// data a depth snapshot only while some depth key could take it (`crate::feeds::routing`).
#[derive(Debug, Default)]
pub(crate) struct MarketDataLaneKeys([AtomicU32; 4]);

impl MarketDataLaneKeys {
    pub(crate) fn added(&self, lane: StreamLabel) {
        self.0[lane_index(lane)].fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn removed(&self, lane: StreamLabel) {
        self.0[lane_index(lane)].fetch_sub(1, Ordering::AcqRel);
    }

    pub(crate) fn count(&self, lane: StreamLabel) -> u32 {
        self.0[lane_index(lane)].load(Ordering::Acquire)
    }
}

/// The hub's sink. Holds a [`Weak`] rather than an [`Arc`] deliberately: the hub owns the venue
/// clients, the clients hold this sink, and an `Arc` back to the hub would be a cycle that never
/// frees. It is constructed inside `Arc::new_cyclic`, so the weak handle is valid from the first
/// callback onward.
pub struct DataClientSinkMarketDataHub {
    hub: Weak<MarketDataHub>,
    /// How many entries the hub holds per lane: a data verb's first question (the module doc).
    lanes: Arc<MarketDataLaneKeys>,
}

impl std::fmt::Debug for DataClientSinkMarketDataHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DataClientSinkMarketDataHub")
    }
}

impl DataClientSinkMarketDataHub {
    pub(crate) fn new(hub: Weak<MarketDataHub>) -> Self {
        DataClientSinkMarketDataHub { hub, lanes: Arc::default() }
    }

    pub(crate) fn lanes(&self) -> &Arc<MarketDataLaneKeys> {
        &self.lanes
    }

    /// The hub, when it holds a key of `lane`; `None` at one atomic otherwise (the module doc).
    fn hub_on(&self, lane: StreamLabel) -> Option<Arc<MarketDataHub>> {
        if self.lanes.count(lane) == 0 {
            return None;
        }
        self.hub()
    }

    fn hub(&self) -> Option<Arc<MarketDataHub>> {
        self.hub.upgrade()
    }
}

impl DataClientSink for DataClientSinkMarketDataHub {
    // ---- SERVED ------------------------------------------------------------------------------

    /// **SERVED — the [`StreamLabel::Depth`] lane.** The CONFLATING L2 snapshot verb.
    ///
    /// The `Arc<BookState>` is built OUTSIDE the slot lock and moved in, so the feed thread holds
    /// the entry's lock for a pointer swap rather than for a copy of two vectors.
    fn l2_snapshot(
        &self,
        venue: &str,
        symbol: &str,
        tick_size: f64,
        bids: Vec<L2BookLevel>,
        asks: Vec<L2BookLevel>,
        ts: i64,
    ) {
        let Some(hub) = self.hub_on(StreamLabel::Depth) else { return };
        let Some(key) = instrument_key_of(venue, symbol) else { return };
        let Some(entry) = hub.lookup(key, StreamLabel::Depth) else { return };
        store_book(
            &entry,
            MarketDataBookState { tick_size, bids, asks, venue_timestamp: ts, venue_sequence: 0 },
        );
    }

    /// **SERVED — the [`StreamLabel::Book`] lane.** The FOLDED-STATE verb.
    ///
    /// ⚠ **`venue_timestamp` is the HUB's own receipt clock here, and it cannot be anything else.**
    /// `DataClientSink::l2_snapshot` carries a `ts`; this verb carries `Arc<L2Book>` and nothing else,
    /// and `crates/vike-marketdata/src/orderbook.rs`'s `L2Book` has `tick_size` and `last_sequence` and **no
    /// timestamp field at all**. §4.4 declares one field for both lanes and calls it "the venue/feed
    /// stamp"; on this lane that would be false, so `BookSnapshot::venue_timestamp`'s own doc states the
    /// per-lane truth rather than letting the field lie. It costs nothing: §7.4 already makes the
    /// CLIENT's receipt authoritative for staleness and this field diagnostic.
    ///
    /// `top_n` is called OUTSIDE the slot lock, and it is also what fixes the level ORDER the wire
    /// promises — bids descending, asks ascending, best first.
    fn book(&self, key: InstrumentKey, book: Arc<L2Book>) {
        let Some(hub) = self.hub_on(StreamLabel::Book) else { return };
        let Some(entry) = hub.lookup(key, StreamLabel::Book) else { return };
        let (bids, asks) =
            book.top_n(vike_datahub_client::market::MARKET_DATA_DEPTH_LEVELS_CEILING as usize);
        store_book(
            &entry,
            MarketDataBookState {
                tick_size: book.tick_size,
                bids,
                asks,
                venue_timestamp: vike_model::now_ms(),
                venue_sequence: book.last_sequence,
            },
        );
    }

    /// **SERVED — the [`StreamLabel::Trades`] lane.** Bounded push, evict-oldest, and every eviction is
    /// COUNTED so it can be DISCLOSED as a `TapeGap` rather than silently corrupting a client's CVD.
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        let Some(hub) = self.hub_on(StreamLabel::Trades) else { return };
        let Some(entry) = hub.lookup(key, StreamLabel::Trades) else { return };
        push_trade(&entry, trade);
    }

    /// **SERVED — the disclosure lane**, forwarded verbatim to whichever lane the feed named.
    ///
    /// ⚠ The `stream` label was a bare string once, and the producers that fed it by hand-typed literal
    /// (`crates/bridges/binance/src/family/feed/mod.rs` passed `"depth"`;
    /// `crates/bridges/polymarket/src/feed/mod.rs` passed `FeedTiming`'s `stream_label`) are why
    /// §12.5 measured what a missed lane label costs: a binance depth series that was a reconnect
    /// artefact for FORTY DAYS with no marker in the store, because the disclosure never reached it.
    /// It is a `vike_model::StreamWord` now, and this sink takes its `Lane` arm, so a word this wire
    /// serves no lane for (a bar interval, a reserved word) returns BEFORE any lock.
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        let StreamWord::Lane(lane) = stream else { return };
        let Some(hub) = self.hub() else { return };
        let Some(key) = instrument_key_of(venue, symbol) else { return };
        let Some(entry) = hub.lookup(key, lane) else { return };
        store_status(&entry, status);
    }

    /// **SERVED — the [`StreamLabel::Quotes`] lane**, latest-wins. It returns first on a box whose hub holds
    /// no quote key (the module doc), stamped with the hub's clock otherwise.
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        let Some(hub) = self.hub_on(StreamLabel::Quotes) else { return };
        let Some(entry) = hub.lookup(key, StreamLabel::Quotes) else { return };
        store_quote(&entry, MarketDataQuoteState::of(&quote, vike_model::now_ms()));
    }

    /// **SERVED, a DEFAULT — the delay label (decision 0140)**, which rides the key's next quote
    /// frame. A feed labels its `quotes` lane today (IBKR's socket feed); on a lane of this wire that
    /// has no quote frame the label lands in a field nothing reads.
    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        let StreamWord::Lane(lane) = stream else { return };
        let Some(hub) = self.hub() else { return };
        let Some(key) = instrument_key_of(venue, symbol) else { return };
        let Some(entry) = hub.lookup(key, lane) else { return };
        store_delay(&entry, delay);
    }

    // ---- SPELLED NO-OPS ----------------------------------------------------------------------

    /// **SPELLED no-op.** §10 serves no bar lane, so a seed has nowhere to land.
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        let _ = (key, bars);
    }

    /// **SPELLED no-op** — no bar lane.
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        let _ = (key, bar);
    }

    /// **SPELLED no-op** — no bar lane.
    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        let _ = (key, bar);
    }

    /// **SPELLED no-op** — `mark_tick` fills a `PriceBoard`, and there is no core in this process to
    /// hold one.
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        let _ = (key, px, ts);
    }

    /// **SPELLED no-op**, and one of the DEFAULTS — written out because a default here is
    /// exactly the omission that produces a healthy-looking feed delivering nothing. Same reason as
    /// `mark_tick`: no `PriceBoard`, no bar lane.
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        let _ = (key, px, ts);
    }

    /// **SPELLED no-op**, a DEFAULT. Never sent here: only the tradehub's price tap sends it, in process, to its
    /// own core's `PriceBoard` (decision 0208's amendment of 2026-11-15), and this process holds none.
    fn top_of_book_tick(&self, key: InstrumentKey, bid: f64, ask: f64, ts: i64) {
        let _ = (key, bid, ask, ts);
    }

    /// **SPELLED no-op**, a DEFAULT. §10 serves no DELTA lane — this verb is `vike-recorder`'s, the
    /// lossless twin `RecorderSink` persists. This wire transfers STATE (§7.1), so a delta has
    /// nowhere to go and forwarding it would be a second gap vocabulary competing with `Status`.
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        let _ = (key, update);
    }
}
