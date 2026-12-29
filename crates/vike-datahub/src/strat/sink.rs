//! `DataClientSinkStrategyLane` - the strategy lane's ONE sink, the one the broker attaches for [`crate::feeds::DataClientBrokerHolder::Strategy`].
//! It fans a venue client's frame to the lane SESSIONS that hold the frame's key: one key
//! can be held by more than one session (a reconnect overlap), and each session has its own wire sink
//! (`vike_market_stream::sink::DataClientSinkStream`, the tube's sending half) and its own view of what it holds.
//!
//! # Two filters, one set of rules
//!
//! `crate::feeds::routing::DataClientSinkRouting` already admits a frame to this sink only when the lane as a whole
//! holds the key (`strategy_keys`). This sink then admits it to each SESSION by that session's own
//! [`DataClientBrokerStrategyKeys`] - the same rules, one level down - so a session that asked for the book of a symbol is
//! not handed the quotes another session asked for. A venue that is `PerHolder` (polymarket, deribit)
//! hands its client this sink directly, with no `DataClientSinkRouting` in front, and the session filter is then
//! the only one: every frame is still admitted by exactly the lanes a session holds.
//!
//! # A frame call must stay cheap
//!
//! Every verb here runs on a venue client's pump thread, serially with the market data hub's and the recorder's
//! calls (the strat call is first in `DataClientSinkRouting`'s order). It takes a READ lock, finds the sessions
//! and calls their `DataClientSinkStream`, which takes its own lock for a few hash operations and queues. Nothing
//! here serializes, writes a socket, allocates beyond a payload clone for a second session (a whole book is
//! handed to the last session uncopied, `each_owned`), or waits for a consumer. A session registering or leaving takes the write lock for one map operation. The funding
//! recorder, when attached, adds one lock and one map lookup to `funding` and `mark_tick` (a key's first
//! funding observation allocates its clock; a settlement is a `try_send` to the recorder's own writer),
//! and the live-bar recorder (`flags.record_bars`) one bar clone and one `try_send` to `close_bar`.
//!
//! # Keyed by the feed, network and all
//!
//! The sessions' routes and the last statuses are keyed by [`FeedKey`]: the instrument and the venue network its
//! session is on, so a session on Hyperliquid's test network is never handed the main network's frames, nor the
//! main one the test network's, though both name the same symbol. A frame that comes TYPED to this sink
//! (every tick verb and every bar verb) is the main network's. A client on another network is handed
//! [`DataClientSinkStrategyLaneOn`], this lane's view of that network: an `InstrumentKey` or a `SeriesKey` carries
//! no network, so the view's network is the frame's feed. A depth snapshot, a status or a delay is still named by
//! text: such a client's are labelled by a word no venue is (`hyperliquid@testnet`,
//! `crate::feeds::venues::client_label`), and a frame named by text is typed once at this sink's door
//! (`crate::feeds::venues::feed_key_of`, the name's route cached per
//! thread). A frame of a text verb is handed on as it came (the sessions are told the words they always were); the
//! start history keeps its words, spelled where it is told; it, the live-bar recorder and the funding recorder
//! are told the main network's keys alone, because a test network's bars and funding are not the venue's.
use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use vike_data::DataClientSink;
use vike_datahub_client::proto::STRATEGY_LANE_BOOK_LEVELS_CEILING;
use vike_marketdata::{
    Bar, FundingRate, L2Book, L2BookLevel, L2BookUpdate, TickQuote, TickTrade, WordHash,
};
use vike_model::{
    FeedKey, InstrumentKey, SeriesKey, StreamDelay, StreamStatus, StreamWord, VenueNetwork,
};

use super::funding_record::FundingRateRecorder;
use super::history::{StartHistory, covers};
use crate::feeds::routing::DataClientBrokerStrategyKeys;
use crate::feeds::venues::feed_key_of;

/// `book` as the strategy lane may carry it: at most [`STRATEGY_LANE_BOOK_LEVELS_CEILING`] levels a side, best first.
///
/// The lane's frame ceiling (`STRATEGY_LANE_FRAME_CEILING_BYTES`, 128 KiB) is sized for one folded book of that many
/// levels (`vike_datahub_client::proto`'s `const _` assert), and `DataClientSinkStream::book` truncates nothing: a
/// whole book past it is refused by the writer before its first byte and owed as a hole, so a venue that
/// folds an uncapped standing book (deribit's `book.{inst}.100ms` is the whole ladder, polymarket's a whole
/// token book) would have EVERY book frame dropped as unsendable while the status stream flapped
/// `GapStart`/`Live`. The pump caps its own anchors (`PUMP_BOOK_LEVELS`); this is the same cap for the
/// whole-book verb. A book already within the ceiling is passed on as it is (the same `Arc`).
fn capped(book: Arc<L2Book>) -> Arc<L2Book> {
    if book.bid_levels() <= STRATEGY_LANE_BOOK_LEVELS_CEILING
        && book.ask_levels() <= STRATEGY_LANE_BOOK_LEVELS_CEILING
    {
        return book;
    }
    let (bids, asks) = book.top_n(STRATEGY_LANE_BOOK_LEVELS_CEILING);
    let mut out = L2Book::new(book.tick_size);
    out.apply_snapshot(book.last_sequence, &bids, &asks);
    Arc::new(out)
}

/// The main network's feed of `instrument`: the feed of every frame handed to this sink TYPED (the module doc).
fn main_feed(instrument: InstrumentKey) -> FeedKey {
    FeedKey { instrument, network: VenueNetwork::Mainnet }
}

/// One session's claim on one key: where its frames go and what it holds.
struct Route {
    session: u64,
    sink: Arc<dyn DataClientSink>,
    keys: DataClientBrokerStrategyKeys,
}

/// See the module doc.
#[derive(Default)]
pub(crate) struct DataClientSinkStrategyLane {
    /// The sessions holding each feed, hashed by its venue's byte, its symbol's stored hash and its network's byte
    /// (`vike_marketdata::WordHash`): a frame is looked up with no text read (the module doc).
    routes: RwLock<HashMap<FeedKey, Vec<Route>, BuildHasherDefault<WordHash>>>,
    /// The last status each held lane word was told, keyed `(feed, word)`: what a session that JOINS the key later
    /// is told first ([`Self::restate`]). Only keys some session holds are kept; a key nobody holds any more is
    /// forgotten with its last holder.
    ///
    /// ⚠ **This lock is also the status ORDER.** A status is fanned out to the sessions AND recorded under it,
    /// and a joiner is restated under it, so a joiner's wire sees `GapStart` then `Live` exactly as the venue
    /// client said them: never the old `Live` after a new `GapStart` (an outage missed until the next
    /// transition), never a stale `GapStart` after a real `Live` (a window that trips the dead-man on a healthy
    /// lane). **Lock order: `last` BEFORE `routes`**, everywhere (`set`, `forget`, `stream_status`,
    /// `restate`); no frame verb other than a status takes `last`.
    last: Mutex<HashMap<(FeedKey, StreamWord), StreamStatus, BuildHasherDefault<WordHash>>>,
    /// The start-history holder, set once at startup (`StrategyLane::attach_start_history`). Only the two bar
    /// bodies `seed_bars_at` and `close_bar_at` read it - once per subscription and once per bar close - and no
    /// other verb of this sink names it.
    history: OnceLock<Arc<StartHistory>>,
    /// The funding recorder, set once at startup (`StrategyLane::attach_funding_recorder`). Only the funding and
    /// mark verbs read it (`funding_record.rs`'s module doc: a lock and a map lookup, a roll a `try_send`), for a
    /// main network's key alone (the module doc).
    recorder: OnceLock<Arc<FundingRateRecorder>>,
    /// The live-bar recorder (`flags.record_bars`), set once at startup (`StrategyLane::attach_bar_recorder`):
    /// a `vike_store::RecorderSink` in production, handed each close a session holds, AFTER the sessions, as a
    /// side copy into the recorder's lane. Only `close_bar` reads it: one clone and one `try_send` a close.
    bars: OnceLock<Arc<dyn DataClientSink>>,
}

impl DataClientSinkStrategyLane {
    /// Attach the start-history holder. Once; a second call is ignored, like the broker's sinks.
    pub(crate) fn attach_history(&self, history: Arc<StartHistory>) {
        let _ = self.history.set(history);
    }

    /// Attach the funding recorder. Once; a second call is ignored.
    pub(crate) fn attach_funding_recorder(&self, recorder: Arc<FundingRateRecorder>) {
        let _ = self.recorder.set(recorder);
    }

    /// Attach the live-bar recorder. Once; a second call is ignored.
    pub(crate) fn attach_bar_recorder(&self, recorder: Arc<dyn DataClientSink>) {
        let _ = self.bars.set(recorder);
    }

    /// Set `session`'s claim on `key` to `keys`, delivering into `sink`; an EMPTY `keys` withdraws it (and forgets
    /// the key once no session holds it).
    pub(crate) fn set(
        &self,
        key: FeedKey,
        session: u64,
        sink: &Arc<dyn DataClientSink>,
        keys: DataClientBrokerStrategyKeys,
    ) {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let mut routes = self.routes.write().unwrap_or_else(PoisonError::into_inner);
        if keys.is_empty() {
            if let Some(held) = routes.get_mut(&key) {
                held.retain(|r| r.session != session);
                if held.is_empty() {
                    routes.remove(&key);
                    last.retain(|(k, _), _| *k != key);
                }
            }
            return;
        }
        let held = routes.entry(key).or_default();
        match held.iter_mut().find(|r| r.session == session) {
            Some(route) => route.keys = keys,
            None => held.push(Route { session, sink: Arc::clone(sink), keys }),
        }
    }

    /// Withdraw every claim of `session`, on every key (the session ended).
    pub(crate) fn forget(&self, session: u64) {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let mut routes = self.routes.write().unwrap_or_else(PoisonError::into_inner);
        routes.retain(|_, held| {
            held.retain(|r| r.session != session);
            !held.is_empty()
        });
        // A key nobody holds any more is forgotten with its last holder.
        last.retain(|(key, _), _| routes.contains_key(key));
        drop(routes);
        drop(last);
        // ...and a session's pending start history goes with it.
        if let Some(h) = self.history.get() {
            h.forget_session(session);
        }
    }

    /// Tell `to` — a session that has just joined `key`'s lane `word` — where the lane stands: the last status the
    /// venue's client disclosed for the word, or `Live` when it has disclosed none.
    ///
    /// ⚠ **Why a joiner is told at all.** A venue client discloses TRANSITIONS: a `GapStart` when it loses
    /// a socket and a `Live` when it is back, and nothing while it is simply up. A session that joins a
    /// lane later (a tradehub that reconnected after a datahub restart, a second session on a held key)
    /// would otherwise hear nothing about a lane whose last word before its old session died was a
    /// `GapStart`, and the tradehub's dead-man window for it, opened by that `GapStart` and never closed by
    /// the `Live` that fell into the dead socket, would stay open until it tripped on a healthy lane. The
    /// pump hub's joiners are told already (`vike-gatewayhub`'s `FeedTickHub`); this is the broker lanes' twin.
    pub(crate) fn restate(&self, key: FeedKey, word: StreamWord, to: &dyn DataClientSink) {
        // Read AND sent under the lock `stream_status` fans out and records under: a status the venue client
        // says concurrently is ordered before or after this restatement as a whole (see `last`).
        let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let status = last
            .get(&(key, word))
            .copied()
            .unwrap_or(StreamStatus::Live { gap_started_timestamp_ms: None });
        let (venue, symbol) = (key.instrument.venue.word(), key.instrument.symbol.as_str());
        to.stream_status(venue, symbol, word, status);
        drop(last);
    }

    /// How many keys any session holds right now (the tests' witness).
    #[cfg(test)]
    pub(crate) fn key_count(&self) -> usize {
        self.routes.read().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// [`Self::each`], handing `deliver` the session's id as well: for the one verb (a bar seed, once per
    /// subscription) that is shaped per session.
    fn each_with_session(
        &self,
        key: FeedKey,
        admits: impl Fn(&DataClientBrokerStrategyKeys) -> bool,
        mut deliver: impl FnMut(u64, &dyn DataClientSink),
    ) {
        let routes = self.routes.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = routes.get(&key) {
            for route in held.iter().filter(|r| admits(&r.keys)) {
                deliver(route.session, route.sink.as_ref());
            }
        }
    }

    /// [`Self::each`] for an OWNED frame (a whole book): every admitted session but the last is handed a copy and
    /// the last the frame itself, so a key one session holds costs no copy.
    fn each_owned<T: Clone>(
        &self,
        key: FeedKey,
        admits: impl Fn(&DataClientBrokerStrategyKeys) -> bool,
        frame: T,
        mut deliver: impl FnMut(&dyn DataClientSink, T),
    ) {
        let routes = self.routes.read().unwrap_or_else(PoisonError::into_inner);
        let Some(held) = routes.get(&key) else { return };
        let mut admitted = held.iter().filter(|r| admits(&r.keys)).peekable();
        while let Some(route) = admitted.next() {
            if admitted.peek().is_none() {
                deliver(route.sink.as_ref(), frame);
                return;
            }
            deliver(route.sink.as_ref(), frame.clone());
        }
    }

    /// Call `deliver` on the sink of every session whose view of `key` `admits` the frame.
    fn each(
        &self,
        key: FeedKey,
        admits: impl Fn(&DataClientBrokerStrategyKeys) -> bool,
        mut deliver: impl FnMut(&dyn DataClientSink),
    ) {
        let routes = self.routes.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(held) = routes.get(&key) {
            for route in held.iter().filter(|r| admits(&r.keys)) {
                deliver(route.sink.as_ref());
            }
        }
    }

    // ---- the tick verbs' one body each: a tick comes here with its feed (the lane's main network, or the network
    // of the view it came through). Each session is handed the tick verb (its words, where its sink does not take a
    // key) ----

    fn mark_at(&self, key: FeedKey, px: f64, ts: i64) {
        self.each(key, DataClientBrokerStrategyKeys::admits_bar_tick, |s| {
            s.mark_tick(key.instrument, px, ts);
        });
        // The price a recorded settlement is valued at (a key with no funding clock is not remembered).
        if key.network == VenueNetwork::Mainnet
            && let Some(r) = self.recorder.get()
        {
            r.mark(key.instrument, px);
        }
    }

    fn bar_close_tick_at(&self, key: FeedKey, px: f64, ts: i64) {
        self.each(key, DataClientBrokerStrategyKeys::admits_bar_tick, |s| {
            s.bar_close_tick(key.instrument, px, ts);
        });
    }

    fn funding_at(&self, key: FeedKey, funding: FundingRate) {
        // The funding rate rides the venue's mark lane, so it goes where the mark goes; a session that never
        // asked for funding frames drops it at its own wire sink.
        let mut told = 0_usize;
        self.each(key, DataClientBrokerStrategyKeys::admits_bar_tick, |s| {
            told += 1;
            s.funding(key.instrument, funding.clone());
        });
        // A key a session holds has its settlements recorded into the store's funding series, AFTER every
        // session was told.
        if told > 0
            && key.network == VenueNetwork::Mainnet
            && let Some(r) = self.recorder.get()
        {
            r.observe(key.instrument, &funding);
        }
    }

    fn quote_at(&self, key: FeedKey, quote: TickQuote) {
        self.each(key, DataClientBrokerStrategyKeys::admits_quote, |s| {
            s.quote(key.instrument, quote.clone());
        });
    }

    fn trade_at(&self, key: FeedKey, trade: TickTrade) {
        self.each(key, DataClientBrokerStrategyKeys::admits_trade, |s| {
            s.trade(key.instrument, trade.clone());
        });
    }

    fn book_at(&self, key: FeedKey, book: Arc<L2Book>) {
        let book = capped(book);
        self.each(key, DataClientBrokerStrategyKeys::admits_book, |s| {
            s.book(key.instrument, Arc::clone(&book));
        });
    }

    fn book_update_at(&self, key: FeedKey, update: L2BookUpdate) {
        self.each_owned(key, DataClientBrokerStrategyKeys::admits_book, update, |s, u| {
            s.book_update(key.instrument, u);
        });
    }

    // ---- the bar verbs' one body each, with the feed the bar is on: the main network's, or the network of the
    // view a client on another network was handed ([`DataClientSinkStrategyLaneOn`]) ----

    fn seed_bars_at(&self, feed: FeedKey, key: SeriesKey, bars: Vec<Bar>) {
        // Once per subscription. The start history, when this venue is saved, is told what the venue seeded
        // (to compare it with the store, and to save the bars the store lacks) and, behind the flag, each
        // session's own preloaded history is spliced under it; with no holder attached, or a venue that is not
        // saved, `bars` goes on exactly as the venue sent it. The history keeps its words, spelled here.
        let word = key.interval.word();
        let (venue, symbol, interval) =
            (key.instrument.venue.word(), key.instrument.symbol.as_str(), word.as_str());
        let history = self
            .history
            .get()
            .filter(|_| feed.network == VenueNetwork::Mainnet && covers(venue, interval));
        let mut told = 0_usize;
        self.each_with_session(
            feed,
            |k| k.admits_bars(key.interval),
            |session, s| {
                told += 1;
                let for_session = match history {
                    Some(h) => h.under_venue_seed(session, venue, symbol, interval, &bars),
                    None => bars.clone(),
                };
                s.seed_bars(key, for_session);
            },
        );
        if told > 0
            && let Some(h) = history
        {
            h.seeded(venue, symbol, interval, bars);
        }
    }

    fn close_bar_at(&self, feed: FeedKey, key: SeriesKey, bar: Bar) {
        let mut told = 0_usize;
        self.each(
            feed,
            |k| k.admits_bars(key.interval),
            |s| {
                told += 1;
                s.close_bar(key, bar.clone());
            },
        );
        if told > 0 {
            self.keep_close(feed, key, bar);
        }
    }

    /// The side copies of one close a session was handed. Once per bar close, AFTER every session was told: a
    /// session holding the key is the reason the bar is saved (the start history holds what strategies were handed),
    /// and the save never delays them. The live-bar recorder takes its side copy of the same close on the same terms.
    /// Both keep the main network's series alone: a test network's bar is not the venue's.
    fn keep_close(&self, feed: FeedKey, key: SeriesKey, bar: Bar) {
        if feed.network != VenueNetwork::Mainnet {
            return;
        }
        if let Some(r) = self.bars.get() {
            r.close_bar(key, bar.clone());
        }
        if let Some(h) = self.history.get() {
            let word = key.interval.word();
            let (venue, symbol) = (key.instrument.venue.word(), key.instrument.symbol.as_str());
            h.closed(venue, symbol, word.as_str(), bar);
        }
    }

    /// A reconnect's missed closes of one series (MOM-6): each session holding it is handed the fill as ONE
    /// message, which its core folds as one fill; the live-bar recorder and the start history are handed each bar as
    /// the close it is ([`Self::keep_close`]), so the store's hole closes on `close_bar_at`'s own terms.
    fn fill_bars_at(&self, feed: FeedKey, key: SeriesKey, bars: Vec<Bar>) {
        let mut told = 0_usize;
        self.each(
            feed,
            |k| k.admits_bars(key.interval),
            |s| {
                told += 1;
                s.fill_bars(key, bars.clone());
            },
        );
        if told > 0 {
            for bar in bars {
                self.keep_close(feed, key, bar);
            }
        }
    }

    /// A trade-count bar the lane's own fold closed (`count_bars.rs`): to the sessions alone, with its close. No
    /// venue has count candles, and a count series is never stored, so neither the start history nor the live-bar
    /// recorder is handed it (decision 0315).
    fn close_count_bar_at(&self, feed: FeedKey, key: SeriesKey, bar: Bar, close_ms: i64) {
        self.each(
            feed,
            |k| k.admits_bars(key.interval),
            |s| s.close_count_bar(key, bar.clone(), close_ms),
        );
    }

    fn forming_bar_at(&self, feed: FeedKey, key: SeriesKey, bar: Bar) {
        self.each(feed, |k| k.admits_bars(key.interval), |s| s.forming_bar(key, bar.clone()));
    }
}

/// The lane as a client on a NON-main network is handed it (`crate::feeds::routing::DataClientSinkRouting::sink_of`,
/// registered by `StrategyLane::new`). A tick or a bar is named by an `InstrumentKey` or a `SeriesKey`, which carries
/// no network, so the network is this view's: every frame the client hands on TYPED goes to `network`'s sessions
/// alone, never the main network's. A frame named by text (the client's label, `hyperliquid@testnet`) is the lane's
/// own, typed at its door.
pub(crate) struct DataClientSinkStrategyLaneOn {
    pub(crate) lane: Arc<DataClientSinkStrategyLane>,
    pub(crate) network: VenueNetwork,
}

impl DataClientSinkStrategyLaneOn {
    fn feed(&self, instrument: InstrumentKey) -> FeedKey {
        FeedKey { instrument, network: self.network }
    }
}

impl DataClientSink for DataClientSinkStrategyLaneOn {
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.lane.seed_bars_at(self.feed(key.instrument), key, bars);
    }
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        self.lane.close_bar_at(self.feed(key.instrument), key, bar);
    }
    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.lane.fill_bars_at(self.feed(key.instrument), key, bars);
    }
    fn close_count_bar(&self, key: SeriesKey, bar: Bar, close_ms: i64) {
        self.lane.close_count_bar_at(self.feed(key.instrument), key, bar, close_ms);
    }
    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        self.lane.forming_bar_at(self.feed(key.instrument), key, bar);
    }
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.lane.mark_at(self.feed(key), px, ts);
    }
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.lane.bar_close_tick_at(self.feed(key), px, ts);
    }
    fn funding(&self, key: InstrumentKey, funding: FundingRate) {
        self.lane.funding_at(self.feed(key), funding);
    }
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        self.lane.quote_at(self.feed(key), quote);
    }
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        self.lane.trade_at(self.feed(key), trade);
    }
    fn book(&self, key: InstrumentKey, book: Arc<L2Book>) {
        self.lane.book_at(self.feed(key), book);
    }
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        self.lane.book_update_at(self.feed(key), update);
    }
    // The verbs still named by text: the lane's own door types the label.
    fn l2_snapshot(
        &self,
        venue: &str,
        symbol: &str,
        tick_size: f64,
        bids: Vec<L2BookLevel>,
        asks: Vec<L2BookLevel>,
        ts: i64,
    ) {
        self.lane.l2_snapshot(venue, symbol, tick_size, bids, asks, ts);
    }
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        self.lane.stream_status(venue, symbol, stream, status);
    }
    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        self.lane.data_delay(venue, symbol, stream, delay);
    }
}

impl DataClientSink for DataClientSinkStrategyLane {
    // A bar the lane itself is handed is the main network's: a client on another network is handed the lane's view
    // of its own ([`DataClientSinkStrategyLaneOn`]).
    fn seed_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.seed_bars_at(main_feed(key.instrument), key, bars);
    }
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        self.close_bar_at(main_feed(key.instrument), key, bar);
    }
    fn fill_bars(&self, key: SeriesKey, bars: Vec<Bar>) {
        self.fill_bars_at(main_feed(key.instrument), key, bars);
    }
    fn close_count_bar(&self, key: SeriesKey, bar: Bar, close_ms: i64) {
        self.close_count_bar_at(main_feed(key.instrument), key, bar, close_ms);
    }
    fn forming_bar(&self, key: SeriesKey, bar: Bar) {
        self.forming_bar_at(main_feed(key.instrument), key, bar);
    }
    fn mark_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.mark_at(main_feed(key), px, ts);
    }
    fn bar_close_tick(&self, key: InstrumentKey, px: f64, ts: i64) {
        self.bar_close_tick_at(main_feed(key), px, ts);
    }
    fn funding(&self, key: InstrumentKey, funding: FundingRate) {
        self.funding_at(main_feed(key), funding);
    }
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        self.quote_at(main_feed(key), quote);
    }
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        self.trade_at(main_feed(key), trade);
    }
    fn book(&self, key: InstrumentKey, book: Arc<L2Book>) {
        self.book_at(main_feed(key), book);
    }
    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        self.book_update_at(main_feed(key), update);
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
        let Some(key) = feed_key_of(venue, symbol) else { return };
        let levels = (bids, asks);
        self.each_owned(key, DataClientBrokerStrategyKeys::admits_depth, levels, |s, l| {
            s.l2_snapshot(venue, symbol, tick_size, l.0, l.1, ts);
        });
    }
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        let Some(key) = feed_key_of(venue, symbol) else { return };
        // The fan-out and the record are ONE step under `last`: a joiner restated in between would be told the
        // old status after the new one, or the new one and then the old (see `last`).
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let mut told = 0_usize;
        self.each(
            key,
            |k| k.admits_stream_word(stream),
            |s| {
                told += 1;
                s.stream_status(venue, symbol, stream, status);
            },
        );
        // Only a word some session holds is remembered, for the next one to join it.
        if told > 0 {
            last.insert((key, stream), status);
        }
    }
    fn data_delay(&self, venue: &str, symbol: &str, stream: StreamWord, delay: StreamDelay) {
        let Some(key) = feed_key_of(venue, symbol) else { return };
        self.each(
            key,
            |k| k.admits_stream_word(stream),
            |s| s.data_delay(venue, symbol, stream, delay),
        );
    }
}

#[cfg(test)]
mod tests {
    use vike_data::RecordingSink;
    use vike_marketdata::L2BookUpdateKind;
    use vike_model::{StreamLabel, Venue};

    use super::*;

    fn feed(venue: &str, symbol: &str) -> FeedKey {
        feed_key_of(venue, symbol).expect("a venue word")
    }

    fn holding(labels: &[StreamLabel]) -> DataClientBrokerStrategyKeys {
        let mut keys = DataClientBrokerStrategyKeys::default();
        for label in labels {
            keys.set(&vike_model::DataLane::Tick(*label), true);
        }
        keys
    }

    /// **A whole book reaches each session that holds its lane, unchanged, one session or several**
    /// (`each_owned`: the last is handed the value itself, the others a copy). A session that does not hold the
    /// lane is handed nothing.
    #[test]
    fn a_whole_book_reaches_each_session_holding_its_lane_unchanged() {
        let lane = DataClientSinkStrategyLane::default();
        let sessions: Vec<Arc<RecordingSink>> = (0..3).map(|_| Arc::default()).collect();
        let held = [
            holding(&[StreamLabel::Depth, StreamLabel::Book]),
            holding(&[StreamLabel::Depth]),
            holding(&[StreamLabel::Quotes]),
        ];
        let (bids, asks) = (vec![L2BookLevel::new(1.0, 2.0)], vec![L2BookLevel::new(1.1, 3.0)]);
        let update = L2BookUpdate {
            timestamp: 7,
            local_timestamp: 8,
            sequence: 9,
            kind: L2BookUpdateKind::Delta,
            tick_size: 0.1,
            bids: bids.clone(),
            asks: asks.clone(),
            symbol: vike_marketdata::Symbol::default(),
        };
        let depth_of = |s: &RecordingSink| {
            s.l2_snapshots()
                .into_iter()
                .map(|(_, _, t, b, a, ts)| (t, b, a, ts))
                .collect::<Vec<_>>()
        };
        let deltas_of = |s: &RecordingSink| {
            s.book_updates()
                .into_iter()
                .map(|(_, _, u)| (u.sequence, u.bids, u.asks))
                .collect::<Vec<_>>()
        };

        // One session: handed the frames themselves.
        let sink = Arc::clone(&sessions[0]) as Arc<dyn DataClientSink>;
        lane.set(feed("polymarket", "T"), 0, &sink, held[0].clone());
        lane.l2_snapshot("polymarket", "T", 0.1, bids.clone(), asks.clone(), 7);
        lane.book_update(InstrumentKey::new(Venue::Polymarket, "T"), update.clone());
        assert_eq!(depth_of(&sessions[0]), [(0.1, bids.clone(), asks.clone(), 7)]);
        assert_eq!(deltas_of(&sessions[0]), [(9, bids.clone(), asks.clone())]);

        // Three: each holder of the lane gets the same frame, the third (quotes only) nothing.
        for (n, keys) in held.iter().enumerate().skip(1) {
            let sink = Arc::clone(&sessions[n]) as Arc<dyn DataClientSink>;
            lane.set(feed("polymarket", "T"), n as u64, &sink, keys.clone());
        }
        lane.l2_snapshot("polymarket", "T", 0.1, bids.clone(), asks.clone(), 8);
        lane.book_update(InstrumentKey::new(Venue::Polymarket, "T"), update);
        assert_eq!(depth_of(&sessions[0]).last(), Some(&(0.1, bids.clone(), asks.clone(), 8)));
        assert_eq!(depth_of(&sessions[1]), [(0.1, bids.clone(), asks.clone(), 8)]);
        assert_eq!(deltas_of(&sessions[0]).len(), 2);
        assert!(deltas_of(&sessions[1]).is_empty(), "a depth-only session holds no book lane");
        assert_eq!((depth_of(&sessions[2]).len(), deltas_of(&sessions[2]).len()), (0, 0));
    }
}
