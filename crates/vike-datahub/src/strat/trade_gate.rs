//! `DataClientSinkTradeGate` - one strategy-lane session's wire sink with the ONE source of each pair's trades
//! (decision 0315, point 7's live delivery).
//!
//! A session hears a pair's trades from its FEED (the session's tick pump, or the broker's trades lane) until it
//! counts the pair: from the moment it holds a trade-count key (`"60t"`) of the pair AND a trade-hearing subscription
//! of it, the pair's trades come from the fold that counts them (`count_bars.rs`'s `CountBars::hear`), each handed on
//! right after the closes it makes, on the venue's thread, and the feed's trades of that pair are dropped here. So a
//! strategy hears exactly the trades its count bars are made of, every close immediately before its closing trade,
//! and nothing twice. A pair the session does not count is handed on exactly as before.
//!
//! # A switch hands nothing twice, and may lose a few trades at its own moment
//!
//! The gate keeps, per pair, the newest trade time it handed on. When the source of a pair changes, the new source's
//! trades are dropped until one is newer than that: two feeds of the same venue carry no common trade id, so a trade
//! no newer than the last one handed may be one the old source already handed. What a switch may lose is the rest of
//! its own millisecond, and the trades the new source had already passed before the switch that the old one had not
//! yet handed (the two feeds' lag). A session that subscribes its count key before its trades (the tradehub's order:
//! the kline lane, then the pump) never switches at all.
//!
//! # Cheap, on every thread that hands a session a trade
//!
//! One lock and one map step per trade, the session's wire queued under it, so a switch is ordered before or after a
//! whole delivery: the pump's reader, a venue's thread (the broker's trades lane) and a fold's tap each hand a trade
//! on whole or not at all. Every other verb passes straight to the wire.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::{Arc, Mutex, PoisonError};

use vike_data::DataClientSink;
use vike_marketdata::{
    Bar, FundingRate, L2Book, L2BookLevel, L2BookUpdate, Symbol, TickQuote, TickTrade, WordHash,
};
use vike_model::{InstrumentKey, SeriesKey, StreamDelay, StreamStatus, StreamWord};

/// Where one pair's trades come from for the session, and the newest one handed on.
#[derive(Clone, Copy)]
struct Heard {
    /// The pair's count fold, not the feed.
    fold: bool,
    /// The newest trade time handed on for the pair, from either source.
    newest: i64,
    /// The source changed and has handed nothing on since: its first trade must be newer than `newest`.
    switched: bool,
}

const FEED: Heard = Heard { fold: false, newest: i64::MIN, switched: false };

/// See the module doc.
pub(crate) struct DataClientSinkTradeGate {
    /// The session's `vike_market_stream::sink::DataClientSinkStream`.
    wire: Arc<dyn DataClientSink>,
    pairs: Mutex<HashMap<Symbol, Heard, BuildHasherDefault<WordHash>>>,
}

impl DataClientSinkTradeGate {
    pub(crate) fn new(wire: Arc<dyn DataClientSink>) -> Self {
        Self { wire, pairs: Mutex::default() }
    }

    /// Hand `trade` on if `from_fold` is where the pair's trades come from (and, after a switch, if it is newer than
    /// the last one handed on).
    fn pass(&self, key: InstrumentKey, trade: TickTrade, from_fold: bool) {
        let mut pairs = self.pairs.lock().unwrap_or_else(PoisonError::into_inner);
        let heard = pairs.entry(key.symbol).or_insert(FEED);
        if heard.fold != from_fold || (heard.switched && trade.timestamp <= heard.newest) {
            return;
        }
        heard.switched = false;
        heard.newest = heard.newest.max(trade.timestamp);
        // Queued under the gate's lock: a switch falls before or after a whole delivery.
        self.wire.trade(key, trade);
    }

    /// A trade the pair's count fold took, handed on after the closes it made (`count_bars.rs`'s tap). A build with
    /// no recorder has no count fold.
    #[cfg(feature = "record")]
    pub(crate) fn fold_trade(&self, key: InstrumentKey, trade: &TickTrade) {
        self.pass(key, trade.clone(), true);
    }

    /// From now on `symbol`'s trades come from its count fold (`from_fold`) or from the feed.
    #[cfg(feature = "record")]
    pub(crate) fn hear_from_fold(&self, symbol: Symbol, from_fold: bool) {
        let mut pairs = self.pairs.lock().unwrap_or_else(PoisonError::into_inner);
        let heard = pairs.entry(symbol).or_insert(FEED);
        if heard.fold != from_fold {
            heard.fold = from_fold;
            heard.switched = true;
        }
    }
}

impl DataClientSink for DataClientSinkTradeGate {
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        self.pass(key, trade, false);
    }

    // Every other verb is the wire's.
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.wire.seed_bars(key, bars);
    }
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        self.wire.close_bar(key, bar);
    }
    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.wire.fill_bars(key, bars);
    }
    fn close_count_bar(&self, key: SeriesKey, bar: Bar, close_ms: i64) {
        self.wire.close_count_bar(key, bar, close_ms);
    }
    fn seed_count_bars(&self, key: SeriesKey, bars: Vec<Bar>, closes: Vec<i64>) {
        self.wire.seed_count_bars(key, bars, closes);
    }
    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        self.wire.forming_bar(key, bar);
    }
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.wire.mark_tick(key, px, ts);
    }
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.wire.bar_close_tick(key, px, ts);
    }
    fn top_of_book_tick(&self, key: InstrumentKey, bid: f64, ask: f64, ts: i64) {
        self.wire.top_of_book_tick(key, bid, ask, ts);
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
        self.wire.l2_snapshot(venue, symbol, tick_size, bids, asks, ts);
    }
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        self.wire.quote(key, quote);
    }
    fn book(&self, key: InstrumentKey, book: Arc<L2Book>) {
        self.wire.book(key, book);
    }
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        self.wire.book_update(key, update);
    }
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        self.wire.stream_status(venue, symbol, stream, status);
    }
    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        self.wire.data_delay(venue, symbol, stream, delay);
    }
    fn funding(&self, key: InstrumentKey, funding: FundingRate) {
        self.wire.funding(key, funding);
    }
}

#[path = "trade_gate_tests.rs"]
#[cfg(all(test, feature = "record"))]
mod trade_gate_tests;
