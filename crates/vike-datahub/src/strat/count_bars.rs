//! `count_bars` - the strategy lane's TRADE-COUNT bars (`"60t"`: a bar of every `n` trades, decision 0315), the
//! one bar lane no venue serves: folded HERE from exactly the trades this datahub's recorder takes, so a live
//! strategy's bars are the bars a backtest folds over the same stored rows (`vike_marketdata::TradeCountFold`, the
//! one law, numbered by the one continuous count from the first live-recorded trade).
//!
//! # Where the fold sits: the recorder's accept point, on the venue's thread
//!
//! A count must number the rows the store holds and no other. The recorder drops a row at its channel when its
//! writer is behind (counted, `vike_store::RecorderHandle::dropped`), and its writer drops a feed's replay of trades
//! it took already (`vike_store::TradeReplayFilter::take`, the ONE replay rule). So each counted pair has ONE
//! FOLLOWER of the recorder's trade series (`vike_store::RecorderSink::follow_trades`), folding every count key of the
//! pair: it is handed each trade the recorder's channel ACCEPTS, on the venue's own thread, in the order the writer
//! receives them, and runs its own copy of the writer's replay filter, handed over at the cut, over them. It takes
//! exactly the trades the writer takes, and a bar closes on its `n`th trade's own sink call, never after a writer
//! flush. Per trade of a counted pair: one lock, the filter's compare, one O(1) fold step a key; per closed bar, one
//! fan-out to the sessions (`DataClientSinkStrategyLane::close_count_bar`).
//!
//! # A session that counts a pair hears the pair's trades from here, each after the closes it makes
//!
//! A session that holds a count key of a pair AND hears the pair's trades (its pump, or the broker's trades lane)
//! hears them from the pair's follower alone ([`CountBars::hear`]; `trade_gate.rs` drops its pump's and broker's
//! trades of the pair): each trade the filter takes is handed on AFTER every close it made, on the same venue's call,
//! into the session's one ordered queue. So a strategy hears a count bar close immediately before its closing trade,
//! as the tick backtest replays it (decision 0315, point 7), and hears exactly the trades its bars are made of, the
//! store's, once. A session that does not count the pair is handed its trades as before.
//!
//! # The first ask of a key: an in-band cut, the store, then the rows after the cut
//!
//! The first session to ask `(venue, symbol, "<n>t")` puts a MARKER on the recorder's channel and registers the
//! key under one lock, so no trade of the pair is sent between them: as the pair's new follower
//! (`RecorderSink::follow_trades`), or inside the pair's follower when another key already counts it
//! (`RecorderSink::cut_trades`). The key buffers what the follower is handed while it is cut. When the writer reaches
//! the marker, it flushes the series' buffer (the store then holds every trade taken before the marker) and answers
//! where the series stood, its replay filter included (`vike_store::TradeCut`). The session's thread numbers the cut
//! by the store (`HistoryStore::trade_ordinal`, the backtest's own count), reads back the stored trades of the last
//! [`START_BARS`] bars, folds them, folds the buffered rows the filter takes, and goes live. Every row is folded
//! exactly once: before the cut from the store, after it from the follower. A first ask that fails after its cut
//! takes its key back, and a follower it registered.
//!
//! # The recorder follows a counted pair; a pair it cannot record is said, never silent
//!
//! The first ask also takes the recorder's own hold of the pair's trades on the broker, kept with the fold, the way
//! the recorder follows a strategy's quote keys (`crate::recording`'s `HeldByStrategies`): a recording profile that
//! drops the pair cannot stop the series a fold counts. A pair the recorder still does not record (a stream labelled
//! delayed or frozen is withheld from it, `crate::feeds::routing`) is refused at the ask, and a live key whose pair
//! stops being recorded is told so on its own stream word ([`CountBars::watch`]: a `GapStart`, then a `Live` when it
//! records again), named in the journal.
//!
//! # A key lives to the end of the process
//!
//! Once folded, a key's fold and its newest [`START_BARS`] closed bars stay in RAM, so a tradehub that reconnects
//! (or a second session) is seeded from them at once. A datahub restart loses them, and the next ask seeds from the
//! store again. Nothing is ever written: no count series, no counter, no `interval=<n>t` partition (the owner's
//! rule: market data is stored by the datahub's recorder alone, and a fold is a RAM cache).
//!
//! So a store that lacks trades the old process counted (a crash's unflushed buffer, a flush that failed twice)
//! re-numbers the key: the next ask's seed can end before the last bar a session was handed, and its first closes and
//! trades repeat ones the session folded. This process cannot know what a session folded; the session's receiving link
//! withholds them (`crates/vike-datahub-client/src/strat.rs`'s `DataClientSinkStrategyLaneLink`).
//!
//! # Refused by name
//!
//! A process whose maintenance prunes trades (`RefusalDatahub::TradeCountPruned`); a process with no recorder, a pair
//! its recorder cannot record now, or a test network's (`RefusalDatahub::CountBarsNotRecorded`); a pair whose store
//! holds no live-recorded trade yet (`RefusalDatahub::CountBarsNoLiveTape`); and a count the store refuses itself
//! (trades of the cut that were recorded aggregated, `vike_data::refusals::RefusalData::TradeCountAggregated`).
//
// Engineering notes (not rendered): the fold counts AFTER the replay filter (#3773) and never before it, so a
// feed's warm-up replay is counted by neither engine. A row the recorder accepted and then failed to write (a flush
// that failed twice, `RecorderHandle::discarded`) is counted live and absent from the store: a residual the plan
// (§3.9) accepts, said by the recorder's own loss report. A crash's unflushed buffer (up to
// `RecorderConfig::default`'s `max_age` of trades) is the same residual, and the common one.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use vike_data::{DataClient, DataClientSink, HistoryStore, HistoryStoreError, TimestampRange};
use vike_datahub_client::refusals::RefusalDatahub;
use vike_market_stream::wire::StreamSubscriptionErrorKind;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, TickTrade, TradeCountFold};
use vike_model::{InstrumentKey, SeriesKey, SeriesOrigin, StreamStatus, StreamWord, Venue};
use vike_paths::store_path::store_name_of_user_name;
use vike_store::{HistoryStoreDataFusion, TradeCut, TradeReplayFilter, TradeTap};

use super::history::START_BARS;
use super::sink::DataClientSinkStrategyLane;
use super::trade_gate::DataClientSinkTradeGate;
use crate::feeds::{DataClientBrokerHandle, DataClientBrokerHolder, FeedBroker};

/// How long a first ask waits for the recorder's writer to reach its cut. The writer stores every series on one
/// thread, and a flush that meets a held series lock spins about four seconds before it gives up.
pub(crate) const COUNT_CUT_BUDGET: Duration = Duration::from_secs(10);

// The cut and the store read after it are spent inside the tradehub's wait for the subscription's ack.
const _: () = assert!(
    vike_datahub_client::strat::STRATEGY_SUB_REPLY.as_millis() > 2 * COUNT_CUT_BUDGET.as_millis(),
    "a count key's cut must leave its store read room inside the tradehub's wait for the ack"
);

/// How many times a first ask offers its marker to a full recorder channel, and the pause between offers.
const MARKER_TRIES: u32 = 20;
const MARKER_RETRY: Duration = Duration::from_millis(50);

/// The most stored trades a seed folds: a key of a large `n` is seeded with fewer than [`START_BARS`] bars.
const SEED_TRADES: usize = 200_000;

/// The first span a seed reads back from its cut; a next span is sized by the rows the spans before it held.
const FIRST_SPAN_MS: i64 = 60_000;

/// One counted pair (on its venue's main network, the one the recorder records): the recorder's ONE follower of its
/// trades, every count key of it, and the sessions that hear its trades from here. Shared by the follower (on the
/// venue's thread) and the sessions' threads.
#[derive(Default)]
struct Pair {
    /// The writer's replay filter, run once per trade for every key of the pair: `None` until its first key is live.
    filter: Option<TradeReplayFilter>,
    keys: Vec<Key>,
    /// The sessions that hear the pair's trades from here ([`CountBars::hear`]), each through its gate.
    hearers: Vec<(u64, Arc<DataClientSinkTradeGate>)>,
}

/// One count key of a pair: its series (`BarInterval::Trades(n)`, typed, so a key is found with no text read) and its
/// fold.
struct Key {
    series: SeriesKey,
    fold: Fold,
}

enum Fold {
    /// Between the key's cut and its seed: every trade the recorder accepted after the cut, in order, not yet filtered.
    Cutting(Vec<TickTrade>),
    /// Folding: the law's state and the newest closed bars (at most [`START_BARS`]), each with its close.
    Live { law: TradeCountFold, kept: VecDeque<(Bar, i64)> },
}

impl Pair {
    fn key(&mut self, series: SeriesKey) -> Option<&mut Key> {
        self.keys.iter_mut().find(|k| k.series == series)
    }

    /// `session` hears the pair's trades from here (`on`, through `gate`), or from its feed again.
    fn hear(
        &mut self,
        pair: InstrumentKey,
        session: u64,
        gate: &Arc<DataClientSinkTradeGate>,
        on: bool,
    ) {
        self.hearers.retain(|(s, _)| *s != session);
        if on {
            self.hearers.push((session, Arc::clone(gate)));
        }
        gate.hear_from_fold(pair.symbol, on);
    }
}

/// A count key: the pair and its bar. Typed, so a key is found with no text read.
type FoldKey = (InstrumentKey, BarInterval);

/// The recorder's own holds of the counted pairs' trades ([`CountBars::follow`]): one broker handle per venue, and
/// the pairs it holds.
#[derive(Default)]
struct Holds {
    handles: HashMap<Venue, DataClientBrokerHandle>,
    held: HashSet<InstrumentKey>,
}

/// The strategy lane's trade-count bars: the module doc.
pub(crate) struct CountBars {
    broker: Arc<FeedBroker>,
    store: Arc<HistoryStoreDataFusion>,
    /// Where a closed bar goes: the sessions holding its key.
    sink: Arc<DataClientSinkStrategyLane>,
    /// This process's `kind=trade` retention: `Some` refuses every count key (decision 0315).
    retention_days: Option<u32>,
    /// Each counted pair, kept to the end of the process once a key of it is live.
    pairs: Mutex<HashMap<InstrumentKey, Arc<Mutex<Pair>>>>,
    /// Held across a subscription, so a second asker of a key being cut waits and joins its live fold.
    asking: Mutex<()>,
    holds: Mutex<Holds>,
    /// The live keys whose pair the recorder stopped recording, and since when ([`CountBars::watch`]).
    silent: Mutex<HashMap<FoldKey, i64>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl CountBars {
    pub(crate) fn new(
        broker: Arc<FeedBroker>,
        store: Arc<HistoryStoreDataFusion>,
        sink: Arc<DataClientSinkStrategyLane>,
        retention_days: Option<u32>,
    ) -> Self {
        Self {
            broker,
            store,
            sink,
            retention_days,
            pairs: Mutex::new(HashMap::new()),
            asking: Mutex::new(()),
            holds: Mutex::new(Holds::default()),
            silent: Mutex::new(HashMap::new()),
        }
    }

    /// Serve one session's subscription of the pair `pair`'s `interval` bars (`n` trades a bar; the session's route,
    /// on the venue's main network): seed the session's `wire` with the key's newest closed bars and their closes,
    /// then `publish` its route, both under the pair's lock, so no close falls between the seed and the route. The
    /// first ask of a key cuts and seeds it (the module doc); a later one joins its live fold. `hearer`: the session
    /// already hears the pair's trades (its id and gate), so from the same instant it hears them from here
    /// ([`Self::hear`]).
    pub(crate) fn subscribe(
        &self,
        pair: InstrumentKey,
        n: u32,
        wire: &dyn DataClientSink,
        publish: &dyn Fn(),
        hearer: Option<(u64, &Arc<DataClientSinkTradeGate>)>,
    ) -> Result<(), StreamSubscriptionErrorKind> {
        let (venue, symbol) = (pair.venue.word(), pair.symbol.as_str());
        let refused = |r: RefusalDatahub| StreamSubscriptionErrorKind::Unsupported(r.rendered());
        let not_recorded = || {
            let (venue, symbol) = (venue.to_string(), symbol.to_string());
            refused(RefusalDatahub::CountBarsNotRecorded { venue, symbol })
        };
        if let Some(days) = self.retention_days {
            return Err(refused(RefusalDatahub::TradeCountPruned { days }));
        }
        let Some(recorder) = self.broker.trade_recorder() else {
            return Err(not_recorded());
        };
        let _asking = lock(&self.asking);
        self.follow(pair)?;
        if !self.broker.records_trades(pair) {
            return Err(not_recorded());
        }
        let series = SeriesKey { instrument: pair, interval: BarInterval::Trades(n) };
        let counted = lock(&self.pairs).get(&pair).cloned();
        if let Some(counted) = &counted {
            let mut held = lock(counted);
            if let Some(Key { fold: Fold::Live { kept, .. }, .. }) = held.key(series) {
                seed_session(wire, series, kept);
                publish();
                if let Some((session, gate)) = hearer {
                    held.hear(pair, session, gate, true);
                }
                return Ok(());
            }
        }
        // The recorder files the pair under its store name (decision 0290).
        let stored = store_name_of_user_name(symbol);
        let origin = match self.store.trade_origin(venue, &stored) {
            Ok(Some(origin)) => origin,
            Ok(None) => return Err(no_live_tape(venue, symbol)),
            Err(e) => return Err(read_failed(&e)),
        };
        // The cut. A pair counted already is cut again inside its follower, the new key buffering from its own
        // marker; a pair nobody counts yet is followed from one, by a follower of its own.
        let cutting = || Key { series, fold: Fold::Cutting(Vec::new()) };
        let mut follower = None;
        let (counted, at) = match counted {
            Some(counted) => {
                let at = cut(venue, &stored, || {
                    recorder.cut_trades(venue, &stored, || lock(&counted).keys.push(cutting()))
                });
                (counted, at)
            }
            None => {
                let counted =
                    Arc::new(Mutex::new(Pair { keys: vec![cutting()], ..Pair::default() }));
                let tap = self.tap(&counted, pair);
                let at = cut(venue, &stored, || {
                    let (id, answer) = recorder.follow_trades(venue, &stored, Arc::clone(&tap))?;
                    follower = Some(id);
                    Some(answer)
                });
                (counted, at)
            }
        };
        let seeded = at.and_then(|at| {
            let (newest, at_newest) = (at.newest, at.at_newest);
            let origin_of = SeriesOrigin::venue(pair.venue);
            seed(&self.store, origin_of, &stored, n, origin, (newest, at_newest)).map(|s| (at, s))
        });
        let (at, (mut law, mut kept)) = match seeded {
            Ok(seeded) => seeded,
            Err(refusal) => {
                // Taken back BEFORE the pair's lock: the venue's thread takes the follower's lock, then the pair's.
                if let Some(id) = follower {
                    recorder.unfollow_trades(venue, &stored, id);
                }
                lock(&counted).keys.retain(|k| k.series != series);
                return Err(refusal);
            }
        };
        let mut filter = at.filter;
        let mut held = lock(&counted);
        if let Some(key) = held.key(series) {
            // The rows the recorder accepted after the cut, while the store was read, follow the stored ones, through
            // the writer's own filter.
            if let Fold::Cutting(after) = &key.fold {
                for trade in after.iter().filter(|t| filter.take(t)) {
                    if let Some((bar, close)) = law.push(trade) {
                        keep(&mut kept, bar, close);
                    }
                }
            }
            seed_session(wire, series, &kept);
            publish();
            key.fold = Fold::Live { law, kept };
        }
        // A pair's filter is its first key's: a later key's copy, run over the rows since its own cut, stands where
        // the pair's does (both are the writer's, run over every row the writer took).
        if held.filter.is_none() {
            held.filter = Some(filter);
        }
        if let Some((session, gate)) = hearer {
            held.hear(pair, session, gate, true);
        }
        drop(held);
        lock(&self.pairs).entry(pair).or_insert(counted);
        Ok(())
    }

    /// `session` hears `pair`'s trades from the pair's fold (`on`, through `gate`: each handed on right after the
    /// closes it makes, `trade_gate.rs`), or from its feed again. Switched under the pair's lock, so the fold hands
    /// the session no trade of the pair before the switch and every one after it. A pair no fold counts is the
    /// feed's.
    pub(crate) fn hear(
        &self,
        pair: InstrumentKey,
        session: u64,
        gate: &Arc<DataClientSinkTradeGate>,
        on: bool,
    ) {
        let counted = lock(&self.pairs).get(&pair).cloned();
        match counted {
            Some(counted) => lock(&counted).hear(pair, session, gate, on),
            None => gate.hear_from_fold(pair.symbol, false),
        }
    }

    /// The session `session` ended: no fold hands it a trade again.
    pub(crate) fn forget(&self, session: u64) {
        let pairs: Vec<Arc<Mutex<Pair>>> = lock(&self.pairs).values().cloned().collect();
        for counted in pairs {
            lock(&counted).hearers.retain(|(s, _)| *s != session);
        }
    }

    /// The recorder FOLLOWS a counted pair, as it follows a strategy's quote keys: a hold of the pair's trades as
    /// the recorder's own holder (`DataClientBrokerHolder::Rec`), taken at the pair's first ask and kept to the end
    /// of the process with its folds, so a recording profile that drops the pair cannot stop the series they count.
    /// The broker subscribes a key once for every holder, so a pair the profile records costs nothing more. A hold
    /// the venue refuses is the subscription's refusal, in its class and words.
    fn follow(&self, pair: InstrumentKey) -> Result<(), StreamSubscriptionErrorKind> {
        let mut holds = lock(&self.holds);
        if holds.held.contains(&pair) {
            return Ok(());
        }
        let handle = holds
            .handles
            .entry(pair.venue)
            .or_insert_with(|| self.broker.handle(DataClientBrokerHolder::Rec, pair.venue.word()));
        handle
            .subscribe_trades(pair.symbol)
            .map_err(|e| StreamSubscriptionErrorKind::from_live_error(&e))?;
        holds.held.insert(pair);
        Ok(())
    }

    /// Tell the sessions of each live key when the recorder stops recording its pair's trades, and when it records
    /// them again: a `GapStart` on the key's own stream word, named in the journal, then a `Live`. A count series that
    /// stops is never silent. Called from a session's idle tick, so it runs only while a session holds a count key.
    pub(crate) fn watch(&self) {
        let pairs: Vec<(InstrumentKey, Arc<Mutex<Pair>>)> =
            lock(&self.pairs).iter().map(|(pair, counted)| (*pair, Arc::clone(counted))).collect();
        let keys: Vec<FoldKey> = pairs
            .iter()
            .flat_map(|(pair, counted)| {
                let held = lock(counted);
                let live = held.keys.iter().filter(|k| matches!(k.fold, Fold::Live { .. }));
                live.map(|k| (*pair, k.series.interval)).collect::<Vec<_>>()
            })
            .collect();
        let mut silent = lock(&self.silent);
        for key in keys {
            let (pair, interval) = key;
            let (venue, symbol) = (pair.venue.word(), pair.symbol.as_str());
            let word = StreamWord::Bars(interval);
            match (self.broker.records_trades(pair), silent.get(&key).copied()) {
                (false, None) => {
                    let at = vike_model::now_ms();
                    let refusal = RefusalDatahub::CountBarsNotRecorded {
                        venue: venue.to_string(),
                        symbol: symbol.to_string(),
                    };
                    tracing::warn!(
                        %interval,
                        "vike-datahub strat: a live trade-count key stopped: {}",
                        refusal.rendered()
                    );
                    let gap = StreamStatus::GapStart { at_timestamp_ms: at };
                    self.sink.stream_status(venue, symbol, word, gap);
                    silent.insert(key, at);
                }
                (true, Some(at)) => {
                    let live = StreamStatus::Live { gap_started_timestamp_ms: Some(at) };
                    self.sink.stream_status(venue, symbol, word, live);
                    silent.remove(&key);
                }
                (true, None) | (false, Some(_)) => {}
            }
        }
    }

    /// The pair's recorder follower: on the venue's thread, each trade the recorder accepted is buffered by every key
    /// being cut; if the writer's filter takes it, it is folded by every live key (a closed bar kept and handed to the
    /// sessions with its close at once) and then, after every close it made, handed to the sessions that hear the
    /// pair's trades from here. A close therefore reaches a session immediately before its closing trade, on the one
    /// ordered queue of the session's wire.
    fn tap(&self, counted: &Arc<Mutex<Pair>>, pair: InstrumentKey) -> TradeTap {
        let (counted, sink) = (Arc::clone(counted), Arc::clone(&self.sink));
        Arc::new(move |trade: &TickTrade| {
            let mut held = lock(&counted);
            let Pair { filter, keys, hearers } = &mut *held;
            for key in keys.iter_mut() {
                if let Fold::Cutting(after) = &mut key.fold {
                    after.push(trade.clone());
                }
            }
            if !filter.as_mut().is_some_and(|f| f.take(trade)) {
                return;
            }
            for key in keys.iter_mut() {
                if let Fold::Live { law, kept } = &mut key.fold
                    && let Some((bar, close)) = law.push(trade)
                {
                    keep(kept, bar.clone(), close);
                    sink.close_count_bar(key.series, bar, close);
                }
            }
            for (_, gate) in hearers.iter() {
                gate.fold_trade(pair, trade);
            }
        })
    }
}

/// Keep `(bar, close)` as a key's newest closed bar, its oldest let go past [`START_BARS`].
fn keep(kept: &mut VecDeque<(Bar, i64)>, bar: Bar, close: i64) {
    if kept.len() >= START_BARS {
        kept.pop_front();
    }
    kept.push_back((bar, close));
}

/// Seed one session with a key's kept bars and their closes. A key that has closed no bar yet sends none.
fn seed_session(wire: &dyn DataClientSink, series: SeriesKey, kept: &VecDeque<(Bar, i64)>) {
    if kept.is_empty() {
        return;
    }
    let (bars, closes) = kept.iter().cloned().unzip();
    wire.seed_count_bars(series, bars, closes);
}

fn read_failed(e: &HistoryStoreError) -> StreamSubscriptionErrorKind {
    StreamSubscriptionErrorKind::Subscribe(
        format!("trade-count bars: the store was not read: {e}").into(),
    )
}

fn no_live_tape(venue: &str, symbol: &str) -> StreamSubscriptionErrorKind {
    let (venue, symbol) = (venue.to_string(), symbol.to_string());
    StreamSubscriptionErrorKind::NotNow(
        RefusalDatahub::CountBarsNoLiveTape { venue, symbol }.carried(),
    )
}

/// Put a cut's marker on the recorder's channel (`offer`: a full channel is offered it again a few times) and wait
/// for the writer to reach it. A cut that never comes is the caller's to take back.
fn cut(
    venue: &str,
    stored: &str,
    mut offer: impl FnMut() -> Option<Receiver<TradeCut>>,
) -> Result<TradeCut, StreamSubscriptionErrorKind> {
    let busy = |why: &str| {
        StreamSubscriptionErrorKind::NotNow(
            format!("trade-count bars of ({venue:?}, {stored:?}): {why}; ask again").into(),
        )
    };
    for attempt in 1..=MARKER_TRIES {
        if let Some(answer) = offer() {
            return answer
                .recv_timeout(COUNT_CUT_BUDGET)
                .map_err(|_| busy("the recorder's writer did not reach the cut in time"));
        }
        if attempt < MARKER_TRIES {
            std::thread::sleep(MARKER_RETRY);
        }
    }
    Err(busy("the recorder's queue stayed full, or its writer has stopped"))
}

/// The law over `(venue, symbol)`'s stored trades up to a cut (`(newest, at_newest)`, a `TradeCut`'s): the fold as it
/// stands after the last of them, and the newest closed bars (at most [`START_BARS`], fewer for a large `n`:
/// [`SEED_TRADES`]) with their closes. The cut is numbered by the store (`HistoryStore::trade_ordinal`, the count a
/// backtest numbers its first trade by, and the one that refuses a count of aggregated trades by name), and trades
/// are read back from it span by span, never before `origin`. The writer stores a trade it took after the cut AFTER
/// the cut's own trades of the same millisecond, so of the cut's newest millisecond only the first `at_newest` rows
/// are before it.
fn seed(
    store: &HistoryStoreDataFusion,
    venue: SeriesOrigin,
    symbol: &str,
    n: u32,
    origin: i64,
    (newest, at_newest): (i64, usize),
) -> Result<(TradeCountFold, VecDeque<(Bar, i64)>), StreamSubscriptionErrorKind> {
    let below = match store.trade_ordinal(venue, symbol, newest) {
        Ok(Some(ordinal)) if newest >= origin => ordinal,
        Ok(_) => return Err(no_live_tape(venue.word(), symbol)),
        // The store's own refusal of the count (trades recorded aggregated), in its words and by its id.
        Err(e) => return Err(StreamSubscriptionErrorKind::Unsupported(e.to_string())),
    };
    let scan = |lo: i64, hi: i64| {
        store.scan_trades(venue, symbol, TimestampRange::of(lo, hi)).map_err(|e| read_failed(&e))
    };
    // The first span ends at the cut's millisecond, and numbers the cut.
    let mut lo = newest.saturating_sub(FIRST_SPAN_MS - 1).max(origin);
    let mut rows = scan(lo, newest)?;
    let first_at_newest = rows.partition_point(|t| t.timestamp < newest);
    rows.truncate(first_at_newest + at_newest.min(rows.len() - first_at_newest));
    // The ordinal the first trade after the cut takes.
    let at_cut = below + (rows.len() - first_at_newest) as i64;
    // The rows the seed's bars need: from the edge `bars` bars before the cut's own bar, never before the origin.
    let width = i64::from(n);
    let bars = START_BARS.min(SEED_TRADES / n as usize).max(1) as i64;
    let need = (at_cut - ((at_cut.div_euclid(width) - bars) * width).max(0)).max(0) as usize;
    let mut got = rows.len();
    let mut spans = vec![rows];
    while got < need && lo > origin {
        // The next span: the rows still needed at the rate the spans so far held, a quarter more.
        let spanned = i128::from(newest - lo + 1);
        let next = if got == 0 {
            spanned * 8
        } else {
            let more = (need - got) as i128 * spanned / got as i128;
            more + more / 4
        };
        let next = i64::try_from(next).unwrap_or(i64::MAX).max(FIRST_SPAN_MS);
        let hi = lo - 1;
        lo = hi.saturating_sub(next - 1).max(origin);
        let rows = scan(lo, hi)?;
        got += rows.len();
        spans.push(rows);
    }
    let trades: Vec<TickTrade> = spans.into_iter().rev().flatten().collect();
    let trades = &trades[trades.len().saturating_sub(need)..];
    let mut law = TradeCountFold::new(n, at_cut - trades.len() as i64);
    let mut kept = VecDeque::new();
    for trade in trades {
        if let Some((bar, close)) = law.push(trade) {
            keep(&mut kept, bar, close);
        }
    }
    Ok((law, kept))
}

#[path = "count_bars_tests.rs"]
#[cfg(test)]
mod count_bars_tests;
