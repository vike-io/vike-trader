//! A writer thread, one per queue (`super::Queue`): per-series buffers, the flush policy and its retry,
//! the `RecKind` recipes.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, L2BookUpdate, Symbol, TickQuote, TickTrade};
use vike_model::time::UtcDay;
use vike_model::{EquitySample, InstrumentKey, SeriesKey, SeriesOrigin, Venue};

use super::drops::LossMeter;
use super::{
    HistoryStore, KeyHash, LIVENESS_FORGET_AFTER_MS, LiveMap, Msg, Queue, RecorderConfig, SeriesId,
    TradeCut,
};
use crate::datafusion_hist::{GroupResolver, HistoryStoreDataFusion};
use vike_data::store::hist::{HistoryStoreError, TimestampRange};
use vike_data::store::store_kind::{QUOTE_HOLES_LANE, RECORDER_LANE};
use vike_model::StoreKindId;

/// Delay between a FAST failed `append_*` and its ONE retry (see the module doc's "Flush retry").
const FLUSH_RETRY_DELAY: Duration = Duration::from_millis(100);

/// An `append_*` try that failed after at least this long is the shape of a HELD series lock: it has
/// spent the store's own spin (`SeriesLock::acquire`, ~4s on a contended lock), and it is tried again
/// under [`LOCK_RETRY_WINDOW`] rather than once.
const SLOW_ATTEMPT: Duration = Duration::from_secs(1);

/// How long a batch that keeps meeting a held series lock is KEPT and tried again, from its first try
/// (the module doc's "Flush retry"). Each try is the store's ~4 s spin, which takes the lock within 2 ms of
/// its release, so about seven tries; past it the batch is discarded, counted and warned. A compaction holds
/// the lock for its plan and its publish only, seconds even on the CI box's 2.5 GB book series under load, and
/// the 30 s sit inside the ~41 s of the CI box's book input the book queue holds, so the wait is absorbed in
/// front of the writer instead of dropped. Never at a stop: the stop's flag ends it.
const LOCK_RETRY_WINDOW: Duration = Duration::from_secs(30);

/// What [`flush_buffer`] writes through: the store it appends to, plus the counter a permanently
/// failed flush bumps.
///
/// Bundled into one value rather than passed as two arguments so every flush call site keeps its
/// argument count (`ingest` was already at clippy's 7-argument limit).
struct FlushContext<'a> {
    store: &'a HistoryStoreDataFusion,
    discarded: &'a AtomicU64,
    /// `Some` ⇒ merge same-group buffers into one commit (see `RecorderConfig::grouping`).
    grouping: Option<GroupResolver>,
    /// Per-series row-arrival tracking — see [`super::Liveness`]. Shared with [`RecorderHandle::liveness`].
    live: LiveMap,
    /// See `RecorderConfig::source_of`.
    source_of: Option<fn(&str) -> Option<&'static str>>,
    /// See `RecorderConfig::write_floor`.
    write_floor: Option<crate::live_rec::RecorderWriteFloor>,
    /// Whether the last flush found the store's disk below `write_floor`: the state is said on each change only.
    below_floor: std::cell::Cell<bool>,
    /// The handle's stop flag: once up, a flush that meets a held series lock is not tried again.
    stopping: &'a AtomicBool,
}

impl FlushContext<'_> {
    /// The `source=` lane `venue`'s rows of `kind` go to, and the verb that writes it, when they have one.
    fn lane<T>(
        &self,
        venue: &str,
        kind: &RecKind<T>,
    ) -> Option<(&'static str, SourcedAppendFn<T>)> {
        self.source_of.and_then(|of| of(venue)).zip(kind.append_sourced)
    }
}

/// One series' buffer of unflushed rows, all of the same UTC day (a day mismatch on an incoming row
/// triggers a rollover flush before the row is buffered). The day is a NUMBER (`UtcDay`): the
/// `date=` text is spelled by the store, once per part it seals.
struct Buffered<T> {
    rows: Vec<T>,
    day: UtcDay,
    opened_at: Instant,
}

impl<T> Buffered<T> {
    fn new(day: UtcDay) -> Self {
        Self { rows: Vec::new(), day, opened_at: Instant::now() }
    }
}

/// What a writer buffer is keyed by, and the two words its series is filed under, read without a copy.
pub(crate) trait BufferKey: Clone + Eq + Hash {
    fn venue(&self) -> &str;
    fn symbol(&self) -> &str;
    /// The instrument its rows' arrivals are counted under ([`super::Liveness`]): every kind a feed fills.
    fn instrument(&self) -> Option<InstrumentKey>;
    /// The interval of a bar series' buffer ([`SeriesKey`]): it flushes through [`RecKind::append_series`].
    /// `None` for every tick kind.
    fn interval(&self) -> Option<BarInterval> {
        None
    }
}

/// Every tick kind but equity: the venue and the interned symbol, `Copy` and hashed with no text read.
impl BufferKey for InstrumentKey {
    fn venue(&self) -> &str {
        self.venue.word()
    }
    fn symbol(&self) -> &str {
        self.symbol.as_str()
    }
    fn instrument(&self) -> Option<InstrumentKey> {
        Some(*self)
    }
}

/// A closed live bar's series: the instrument and the interval, `Copy` and hashed with no text read.
impl BufferKey for SeriesKey {
    fn venue(&self) -> &str {
        self.instrument.venue.word()
    }
    fn symbol(&self) -> &str {
        self.instrument.symbol.as_str()
    }
    fn instrument(&self) -> Option<InstrumentKey> {
        Some(self.instrument)
    }
    fn interval(&self) -> Option<BarInterval> {
        Some(self.interval)
    }
}

/// Equity's words: its `"portfolio"` namespace is no `Venue`, and no feed fills it, so it has no arrival
/// record (the watchdog judges feeds). About a sample a second.
impl BufferKey for (String, String) {
    fn venue(&self) -> &str {
        &self.0
    }
    fn symbol(&self) -> &str {
        &self.1
    }
    fn instrument(&self) -> Option<InstrumentKey> {
        None
    }
}

/// One kind's buffers.
type Buffers<K, T> = HashMap<K, Buffered<T>, KeyHash>;

/// Per-writer-thread state: one buffer map per tick kind, keyed by instrument, plus the
/// monotonic flush counter appended to every commit key (see the module doc for why).
#[derive(Default)]
struct WriterState {
    quotes: Buffers<InstrumentKey, TickQuote>,
    trades: Buffers<InstrumentKey, TickTrade>,
    books: Buffers<InstrumentKey, L2BookUpdate>,
    /// The CONFLATING depth lane — separate buffer, separate series. See `HistoryStore::append_depth`.
    depth: Buffers<InstrumentKey, L2BookUpdate>,
    equity: Buffers<(String, String), EquitySample>,
    /// Closed live bars, keyed by their series.
    bars: Buffers<SeriesKey, Bar>,
    /// The last close [`take_bar`] took for each bar series: a replay of it is dropped, a gap after it is a hole.
    last_bar: HashMap<SeriesKey, Bar, KeyHash>,
    /// Each trade buffer key's replay filter ([`TradeReplayFilter::take`]): a replay of the tape is dropped.
    trade_filters: HashMap<InstrumentKey, TradeReplayFilter, KeyHash>,
    flush_sequence: u64,
}

/// Draw the next flush-sequence value from `counter`, monotonic for the lifetime of the writer
/// thread. Every flush (max-rows, age, rollover, or shutdown) draws one, even across different
/// `(venue, symbol)` series and different tick kinds (every `ingest`/`flush_aged`/`flush_all_of`
/// call below threads the SAME `&mut state.flush_sequence`) — this is what makes the commit key unique
/// when two flushes share `(first_timestamp, last_timestamp)`.
///
/// ⚠ **A queue's writer numbers its flushes from its queue's index, [`SEQUENCE_STRIDE`] apart**
/// (`book` 0, 5, 10, …; `depth` 1, 6, 11, …), so no two writers of one recorder share a number, as when
/// one writer numbered every flush, and each writer's numbers follow its own input whatever the threads'
/// interleaving: one shared counter would number the kinds in a race, and a recording would no longer
/// write the same keys twice (`crates/vike-store/tests/store/recording_golden.rs` pins them).
fn next_sequence(counter: &mut u64) -> u64 {
    let seq = *counter;
    *counter += SEQUENCE_STRIDE;
    seq
}

/// How far apart one writer's flush numbers are: one per queue ([`next_sequence`]).
const SEQUENCE_STRIDE: u64 = Queue::ALL.len() as u64;

/// A writer thread's body: drain its queue, buffer rows, flush on policy, exit on shutdown. Every queue's
/// writer runs this same loop over its own state; only its queue's kinds ever reach it (`Msg::queue`).
///
/// **Age-check cadence is decoupled from `recv`'s outcome (final-review fix).** `recv_timeout`
/// returns `Ok` immediately whenever ANY message is queued, so with N series multiplexed on this
/// one channel, a steadily-active series (always has a message ready) would starve the age check
/// forever if it only ran in the `Err(Timeout)` arm — a quiet series' buffered rows would then sit
/// unflushed (and unprotected by WAL) indefinitely. Instead `last_age_check` is tracked
/// independently: after handling EITHER arm, if it has been at least `wait` since the last scan,
/// run the aged-flush pass and reset the clock. This bounds the age scan to once per `wait`
/// regardless of how busy the channel is.
pub(crate) fn writer_loop(
    store: &HistoryStoreDataFusion,
    rx: Receiver<Msg>,
    config: &RecorderConfig,
    mut meter: LossMeter,
    live: LiveMap,
    stopping: &AtomicBool,
    queue: Queue,
) {
    let mut state = WriterState { flush_sequence: queue as u64, ..WriterState::default() };
    // An independent `Arc` clone (not a borrow of `meter`) so `ctx` and the `&mut meter` reporting
    // calls below can coexist without fighting over one borrow. `&discarded` (NOT `&*discarded` —
    // that trips `clippy::explicit_auto_deref`) reaches the `&AtomicU64` field type by deref
    // coercion, which a struct-literal field is a coercion site for.
    let discarded = meter.discarded.clone();
    let ctx = FlushContext {
        store,
        discarded: &discarded,
        grouping: config.grouping.clone(),
        live,
        source_of: config.source_of,
        write_floor: config.write_floor.clone(),
        below_floor: std::cell::Cell::new(false),
        stopping,
    };
    // Wake at least once a second (so age flushes fire on a quiet feed even with a long
    // `max_age`), but no less often than `max_age` itself so a short test/tuned `max_age` is
    // still honored promptly.
    let wait = config.max_age.min(Duration::from_secs(1)).max(Duration::from_millis(1));
    let mut last_age_check = Instant::now();

    loop {
        match rx.recv_timeout(wait) {
            Ok(Msg::Quote { key, quote }) => {
                ingest(
                    &ctx,
                    &mut state.quotes,
                    &mut state.flush_sequence,
                    config,
                    key,
                    quote,
                    &QUOTE,
                );
            }
            Ok(Msg::Trade { key, trade }) => {
                let filter = state.trade_filters.entry(key).or_insert_with(|| {
                    TradeReplayFilter::from_store(store, key.venue, key.symbol.as_str())
                });
                if filter.take(&trade) {
                    ingest(
                        &ctx,
                        &mut state.trades,
                        &mut state.flush_sequence,
                        config,
                        key,
                        trade,
                        &TRADE,
                    );
                }
            }
            Ok(Msg::Book { key, update }) => {
                ingest(
                    &ctx,
                    &mut state.books,
                    &mut state.flush_sequence,
                    config,
                    key,
                    update,
                    &BOOK,
                );
            }
            Ok(Msg::Depth { key, update }) => {
                ingest(
                    &ctx,
                    &mut state.depth,
                    &mut state.flush_sequence,
                    config,
                    key,
                    update,
                    &DEPTH,
                );
            }
            Ok(Msg::Equity { venue, symbol, sample }) => {
                ingest(
                    &ctx,
                    &mut state.equity,
                    &mut state.flush_sequence,
                    config,
                    (venue, symbol),
                    sample,
                    &EQUITY,
                );
            }
            // The cut: the series' mark as the next trade would find it, its buffer flushed, so the store holds
            // every trade taken before this point and the tap is handed every one taken after it.
            Ok(Msg::FollowTrades { key, cut }) => {
                let filter = state.trade_filters.entry(key).or_insert_with(|| {
                    TradeReplayFilter::from_store(store, key.venue, key.symbol.as_str())
                });
                let at = TradeCut {
                    newest: filter.newest,
                    at_newest: filter.at_newest.len(),
                    filter: filter.clone(),
                };
                if let Some(buffer) = state.trades.remove(&key) {
                    flush_batch(&ctx, vec![(key, buffer)], &mut state.flush_sequence, &TRADE);
                }
                // A follower that stopped waiting is no fault of the writer's.
                let _ = cut.send(at);
            }
            Ok(Msg::QuoteHole { key, from_ms, to_ms }) => {
                write_quote_hole(&ctx, key.venue.word(), key.symbol.as_str(), from_ms, to_ms);
            }
            Ok(Msg::Bar { key, bar }) => {
                if take_bar(&mut state.last_bar, key, &bar) {
                    ingest(
                        &ctx,
                        &mut state.bars,
                        &mut state.flush_sequence,
                        config,
                        key,
                        bar,
                        &BAR,
                    );
                }
            }
            Ok(Msg::Shutdown) => {
                flush_all(&ctx, &mut state);
                // AFTER the final flush: it is the last thing that can bump `discarded`.
                meter.report_final();
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                // Every RecorderSink (and its Arc clones) is gone — nothing left to flush for.
                flush_all(&ctx, &mut state);
                meter.report_final();
                return;
            }
        }

        if age_scan_due(last_age_check.elapsed(), wait) {
            flush_aged(&ctx, &mut state.quotes, &mut state.flush_sequence, config.max_age, &QUOTE);
            flush_aged(&ctx, &mut state.trades, &mut state.flush_sequence, config.max_age, &TRADE);
            flush_aged(&ctx, &mut state.books, &mut state.flush_sequence, config.max_age, &BOOK);
            flush_aged(&ctx, &mut state.depth, &mut state.flush_sequence, config.max_age, &DEPTH);
            flush_aged(&ctx, &mut state.equity, &mut state.flush_sequence, config.max_age, &EQUITY);
            flush_aged(&ctx, &mut state.bars, &mut state.flush_sequence, config.max_age, &BAR);
            ctx.live.forget_before(vike_model::now_ms() - LIVENESS_FORGET_AFTER_MS);
            last_age_check = Instant::now();
        }
        // Rides the same wake-up as the age scan: cheap (two relaxed loads) when nothing was lost,
        // and silent unless a delta is non-zero.
        meter.report_if_due();
    }
}

/// Whether the periodic age scan is due — the whole rule behind "a steadily-active series must not
/// starve a quiet one's age flush", named so it can be gated on its own.
///
/// **What it does NOT take is the rule.** There is deliberately no `recv` outcome here:
/// `recv_timeout` returns `Ok` the instant ANY series has a message queued, so with N series
/// multiplexed on one channel, a cadence gated on `Err(Timeout)` never fires at all while one
/// series is steadily active — a quiet series' buffered rows would then sit unflushed (and
/// unprotected by the WAL) for as long as the busy one keeps talking. Driving the cadence off
/// elapsed wall time alone is what bounds the scan to once per `wait` no matter how busy the
/// channel is. `age_scan_rule_tests::the_age_scan_rule_rejects_a_timeout_only_cadence` pins that
/// by requiring this rule and the historical broken one to disagree.
pub(crate) fn age_scan_due(since_last_scan: Duration, wait: Duration) -> bool {
    since_last_scan >= wait
}

/// One tick kind's writer-thread recipe: the commit-key tag, the row ts-accessor (rollover check +
/// flush-key `first_timestamp`/`last_timestamp`), and the `HistoryStore::append_*` method it flushes through.
/// `quote`/`trade`/`book`/`equity` (the [`QUOTE`]/[`TRADE`]/[`BOOK`]/[`EQUITY`] consts below) differ
/// ONLY in these three — bundling them into one value is what lets `ingest`/`flush_aged`/
/// `flush_all_of`/`flush_buffer` be written once, generic over `T`, instead of once per kind (and
/// keeps each of those four under clippy's argument-count limit).
pub(crate) struct RecKind<T> {
    pub(crate) tag: StoreKindId,
    timestamp: fn(&T) -> i64,
    append: AppendFn<T>,
    /// The GROUPED twin of `append` — same shape, but its second argument is a group rather than a
    /// symbol. `None` for kinds that have no grouped form (equity, whose series is the portfolio).
    append_grouped: Option<AppendFn<T>>,
    /// Stamp the buffer's symbol onto a row that carries none. REQUIRED before a grouped append:
    /// a per-symbol caller may legally leave a row's symbol empty (the store tags it from the path),
    /// but a grouped series has no path to tag from and REJECTS unattributable rows. Handed the
    /// symbol interned once per buffer, never per row.
    stamp_symbol: Option<fn(&mut T, Symbol)>,
    /// The `source=` twin of `append`: `(store, venue, source, symbol, rows, key)`. Quotes alone have one
    /// (`RecorderConfig::source_of`).
    append_sourced: Option<SourcedAppendFn<T>>,
    /// The series twin of `append`, for a buffer keyed by its series ([`BufferKey::interval`]): `(store, venue,
    /// symbol, interval, rows, key)`. Closed bars alone have one.
    append_series: Option<SeriesAppendFn<T>>,
}

/// The `HistoryStore::append_*` method shape every [`RecKind::append`] points at.
type AppendFn<T> =
    fn(&HistoryStoreDataFusion, &str, &str, &[T], Option<&str>) -> Result<usize, HistoryStoreError>;

/// [`AppendFn`] with the lane after the venue.
type SourcedAppendFn<T> = fn(
    &HistoryStoreDataFusion,
    &str,
    &str,
    &str,
    &[T],
    Option<&str>,
) -> Result<usize, HistoryStoreError>;

/// The typed market `append_*` behind the recorder's text plumbing (grouping, lanes and commit keys run
/// on a buffer's venue WORD, an `InstrumentKey`'s `Venue` word): the word is typed back once per flush.
/// shortcut: a word -> origin per flush; key the flush path by `SeriesOrigin` once grouping and lanes are typed.
macro_rules! append_by_word {
    ($name:ident, $verb:ident, $row:ty, $kind:expr) => {
        fn $name(
            store: &HistoryStoreDataFusion,
            venue: &str,
            symbol: &str,
            rows: &[$row],
            commit_key: Option<&str>,
        ) -> Result<usize, HistoryStoreError> {
            let origin = HistoryStoreDataFusion::typed_origin($kind, venue)?;
            store.$verb(origin, symbol, rows, commit_key)
        }
    };
}
append_by_word!(append_quotes_by_word, append_quotes, TickQuote, StoreKindId::Quote);
append_by_word!(append_trades_by_word, append_trades, TickTrade, StoreKindId::Trade);
append_by_word!(append_book_updates_by_word, append_book_updates, L2BookUpdate, StoreKindId::Book);
append_by_word!(append_depth_by_word, append_depth, L2BookUpdate, StoreKindId::Depth);

/// [`AppendFn`] with the interval after the symbol.
type SeriesAppendFn<T> = fn(
    &HistoryStoreDataFusion,
    &str,
    &str,
    BarInterval,
    &[T],
    Option<&str>,
) -> Result<usize, HistoryStoreError>;

pub(crate) const QUOTE: RecKind<TickQuote> = RecKind {
    tag: StoreKindId::Quote,
    timestamp: |q| q.timestamp,
    append: append_quotes_by_word,
    append_grouped: Some(HistoryStoreDataFusion::append_quotes_grouped),
    stamp_symbol: Some(|q, s| q.symbol = s),
    append_sourced: Some(HistoryStoreDataFusion::append_quotes_sourced),
    append_series: None,
};
pub(crate) const TRADE: RecKind<TickTrade> = RecKind {
    tag: StoreKindId::Trade,
    timestamp: |t| t.timestamp,
    append: append_trades_by_word,
    append_grouped: Some(HistoryStoreDataFusion::append_trades_grouped),
    stamp_symbol: Some(|t, s| t.symbol = s),
    append_sourced: None,
    append_series: None,
};
pub(crate) const BOOK: RecKind<L2BookUpdate> = RecKind {
    tag: StoreKindId::Book,
    timestamp: |u| u.timestamp,
    append: append_book_updates_by_word,
    append_grouped: Some(HistoryStoreDataFusion::append_book_updates_grouped),
    stamp_symbol: Some(|u, s| u.symbol = s),
    append_sourced: None,
    append_series: None,
};
/// Equity has no grouped form: its series IS the portfolio (`venue = "portfolio"`), so there is
/// nothing to group and no symbol to tell rows apart by.
pub(crate) const DEPTH: RecKind<L2BookUpdate> = RecKind {
    tag: StoreKindId::Depth,
    timestamp: |u| u.timestamp,
    append: append_depth_by_word,
    // No grouped twin yet: `append_depth_grouped` does not exist, so a depth family records
    // per-symbol. That is a deliberate first step, not an oversight — the grouped write path is
    // additive and the lane has no live producer wired to it until a venue depth feed is subscribed.
    append_grouped: None,
    stamp_symbol: Some(|u, s| u.symbol = s),
    append_sourced: None,
    append_series: None,
};
/// Closed live bars (`RecorderConfig::record_bars`), into the recorder's lane, batched by the same flush
/// rules as every tick kind. A bar buffer is keyed by its series ([`SeriesKey`]), so it flushes through
/// `append_series` ([`append_recorded_bars`]) with its interval. No grouped form: a `group=` leaf would be
/// unioned into every read of the symbol.
pub(crate) const BAR: RecKind<Bar> = RecKind {
    tag: StoreKindId::Bar,
    timestamp: |b| b.timestamp,
    append: refuse_a_bar_with_no_interval,
    append_grouped: None,
    stamp_symbol: None,
    append_sourced: None,
    append_series: Some(append_recorded_bars),
};

/// [`BAR`]'s per-symbol `append`, which no bar buffer reaches (its key names its interval, `append_series`):
/// it refuses rather than file a bar under no interval.
fn refuse_a_bar_with_no_interval(
    _: &HistoryStoreDataFusion,
    venue: &str,
    symbol: &str,
    _: &[Bar],
    _: Option<&str>,
) -> Result<usize, HistoryStoreError> {
    Err(HistoryStoreError::Query(format!(
        "{venue} {symbol}: a recorded bar is filed under its series' interval, and none was named"
    )))
}

/// [`BAR`]'s append: the buffer's bars into `kind=bar/venue=…/source=recorder/symbol=…/interval=…`, never the
/// sourceless series, which holds the venue's candles from the REST backfill and the archive import (a read
/// of it answers one bar per time, the newest write's, so a live close filed there would silently replace a
/// candle or be hidden by one: decision 0255's amendment of 2026-11-17).
fn append_recorded_bars(
    store: &HistoryStoreDataFusion,
    venue: &str,
    symbol: &str,
    interval: BarInterval,
    bars: &[Bar],
    commit_key: Option<&str>,
) -> Result<usize, HistoryStoreError> {
    let word = interval.word();
    store.append_bars_sourced(venue, RECORDER_LANE, symbol, word.as_str(), bars, commit_key)
}

/// Whether the close `bar` of the bar buffer `key` is taken, by the live core's own rule for a close
/// (`vike-core`'s `Ingest::BarClose`: a newer close appends, one of the same time replaces, an older one is
/// dropped): a close OLDER than the last one taken, or the very same close again, is a REPLAY and adds no
/// row, whether its twin still sits in the open buffer or has flushed; a flush's own retry is idempotent by
/// its key, as for every kind. A close of the same time with other values is taken, and a read keeps the
/// newest. Across a restart nothing is held here, and a read and a compaction keep one bar per time anyway.
/// A close more than one step after the last one is a HOLE (a socket that was down, or a closed market): it is
/// logged and stays a hole, because nothing here fetches the bars that never arrived.
fn take_bar(last_bar: &mut HashMap<SeriesKey, Bar, KeyHash>, key: SeriesKey, bar: &Bar) -> bool {
    let previous = last_bar.get(&key);
    if previous.is_some_and(|p| bar.timestamp < p.timestamp || p == bar) {
        return false;
    }
    if let (Some(previous), Some(step)) = (previous, key.interval.step_ms())
        && bar.timestamp - previous.timestamp > step
    {
        tracing::warn!(
            venue = key.instrument.venue.word(),
            symbol = key.instrument.symbol.as_str(),
            interval = %key.interval,
            from = previous.timestamp,
            to = bar.timestamp,
            missing = (bar.timestamp - previous.timestamp) / step - 1,
            "RecorderSink: the recorded live bars have a hole (a socket that was down, or a closed \
             market); it stays a hole, nothing fetches the bars that never arrived"
        );
    }
    last_bar.insert(key, bar.clone());
    true
}

/// **The ONE replay rule of a recorded trade series** ([`TradeReplayFilter::take`]): the newest trade the series has
/// taken, which a feed's replay is told by. The writer keeps one per trade series; a follower of the series
/// (`RecorderSink::follow_trades`) is handed a copy at its cut and runs the same rule over the same trades, so it
/// takes exactly the trades the writer takes.
#[derive(Debug, Clone)]
pub struct TradeReplayFilter {
    /// The newest trade time taken; `i64::MIN` before any.
    newest: i64,
    /// The trades taken at `newest`.
    at_newest: Vec<TickTrade>,
    /// While a replay runs: the trades of `at_newest` it has not sent again yet.
    unsent: Option<Vec<TickTrade>>,
}

impl TradeReplayFilter {
    /// The filter a process starts a series with: the trades of the series' newest STORED millisecond, read
    /// once, with a replay assumed running, because the first trades a (re)started feed sends are its
    /// warm-up. A series the store holds none of (or cannot read, which its next flush will say) starts
    /// unmarked and takes every trade, as before.
    pub(crate) fn from_store(store: &HistoryStoreDataFusion, venue: Venue, symbol: &str) -> Self {
        let id = SeriesId::per_symbol(StoreKindId::Trade, SeriesOrigin::venue(venue), symbol, None);
        let at_newest = store
            .series_coverage(&id)
            .ok()
            .filter(|c| c.rows > 0)
            .and_then(|c| {
                let newest = TimestampRange::of(c.last_timestamp, c.last_timestamp);
                store.scan_trades(id.venue, symbol, newest).ok()
            })
            .unwrap_or_default();
        match at_newest.first().map(|t| t.timestamp) {
            Some(newest) => Self { newest, unsent: Some(at_newest.clone()), at_newest },
            None => Self { newest: i64::MIN, at_newest, unsent: None },
        }
    }

    /// Whether `trade` is taken into its series. A venue's trade tape arrives in time order, and a feed that
    /// (re)starts sends its recent trades again: Binance's REST warm-up, up to
    /// `crates/bridges/binance/src/family/feed/tick/trades.rs`'s `TRADES_SEED_LIMIT` of them, after every datahub
    /// or gatewayhub restart and every relink (the CI box's deploy of 2026-12-01 12:12 UTC stored 122 BTCUSDT.P trades
    /// twice). A trade OLDER than the newest taken is that REPLAY and adds no row. At the newest millisecond
    /// itself a replay's trades are matched one for one against the trades taken there, because one
    /// millisecond holds several equal fills (one order sweeping equal resting orders) and each is a row.
    /// `TickTrade` carries no venue trade id and the store keeps none, so this is the one place a replay can
    /// be told from a trade.
    ///
    /// shortcut: a feed that delivers one series' trades out of time order loses its late ones here
    /// (Binance's come in trade-id order; Polymarket's 1 600 stored rows of two tokens on the CI box, 2026-11-30 to
    /// 12-01, arrived in time order); key the replay on the venue trade id once the store keeps one.
    pub fn take(&mut self, trade: &TickTrade) -> bool {
        if trade.timestamp > self.newest {
            self.newest = trade.timestamp;
            self.at_newest.clear();
            self.unsent = None;
        } else if trade.timestamp < self.newest {
            if self.unsent.is_none() {
                self.unsent = Some(self.at_newest.clone());
            }
            return false;
        } else if let Some(unsent) = &mut self.unsent
            && let Some(i) = unsent.iter().position(|u| same_trade(u, trade))
        {
            unsent.swap_remove(i);
            return false;
        }
        self.at_newest.push(trade.clone());
        true
    }
}

/// The same print: time, price, size and side. The receive stamp and the symbol label are not the print.
fn same_trade(a: &TickTrade, b: &TickTrade) -> bool {
    a.timestamp == b.timestamp
        && a.price.to_bits() == b.price.to_bits()
        && a.size.to_bits() == b.size.to_bits()
        && a.is_buyer_maker == b.is_buyer_maker
}

pub(crate) const EQUITY: RecKind<EquitySample> = RecKind {
    tag: StoreKindId::Equity,
    timestamp: |s| s.timestamp,
    append: HistoryStoreDataFusion::append_equity_words,
    append_grouped: None,
    stamp_symbol: None,
    append_sourced: None,
    append_series: None,
};

/// Ingest one row into its `(venue, symbol)` buffer — the shared shape behind the `Msg::*` match
/// arms in [`writer_loop`] above (every kind does the SAME rollover-check / push / max-rows-check
/// dance, differing only in `kind`): a UTC-date rollover flushes the old buffer first, then the row
/// is pushed, then a max-rows-full buffer flushes too.
///
/// ⚠ Both of those flushes go through [`flush_batch`], NOT `flush_buffer`, so that **`flush_batch` is
/// the ONE place deciding grouped-vs-per-symbol**. They used to call `flush_buffer` directly — the
/// per-symbol append, which never consults `ctx.grouping` — so a buffer that filled to `max_rows`
/// before `max_age` elapsed silently wrote itself PER-SYMBOL while its quieter siblings in the same
/// family wrote grouped. That is exactly backwards: a high-volume symbol is the one grouping exists
/// for, and it was the only one opting out. Found by the first live recorder run (2026-08-02): two
/// busy Polymarket tokens produced `symbol=<token>/` book series of 620 KB each ALONGSIDE the
/// family's `group=btc-updown-5m/` series of 136 KB, in one process, for the whole session — a
/// customer would then have to read two layouts to see one family, and the maintenance/retention
/// paths would treat them as unrelated series.
///
/// A one-element batch merges nothing, so this costs one `Vec` allocation per immediate flush and
/// buys the invariant that the routing decision cannot be made in two places again.
fn ingest<K: BufferKey, T>(
    ctx: &FlushContext<'_>,
    map: &mut Buffers<K, T>,
    flush_sequence: &mut u64,
    config: &RecorderConfig,
    key: K,
    item: T,
    kind: &RecKind<T>,
) {
    let day = UtcDay::from_ms((kind.timestamp)(&item));

    if map.get(&key).is_some_and(|b| b.day != day)
        && let Some(buffer) = map.remove(&key)
    {
        flush_batch(ctx, vec![(key.clone(), buffer)], flush_sequence, kind);
    }

    // Liveness BEFORE the buffer push: this counts rows that ARRIVED, which is the question
    // ("is this series receiving anything?"). Whether they have flushed yet is a different one.
    if let Some(instrument) = key.instrument() {
        ctx.live.arrived(kind.tag, instrument, vike_model::now_ms());
    }

    let buffer = map.entry(key.clone()).or_insert_with(|| Buffered::new(day));
    buffer.rows.push(item);

    if buffer.rows.len() >= config.max_rows
        && let Some(buffer) = map.remove(&key)
    {
        flush_batch(ctx, vec![(key, buffer)], flush_sequence, kind);
    }
}

/// Flush every buffer in `map` whose oldest row has aged past `max_age` — the shared shape behind
/// the four age-check call sites in [`writer_loop`] above.
fn flush_aged<K: BufferKey, T>(
    ctx: &FlushContext<'_>,
    map: &mut Buffers<K, T>,
    flush_sequence: &mut u64,
    max_age: Duration,
    kind: &RecKind<T>,
) {
    let stale: Vec<K> = map
        .iter()
        .filter(|(_, b)| b.opened_at.elapsed() >= max_age)
        .map(|(k, _)| k.clone())
        .collect();
    let entries: Vec<_> =
        stale.into_iter().filter_map(|k| map.remove(&k).map(|b| (k, b))).collect();
    flush_batch(ctx, entries, flush_sequence, kind);
}

fn flush_all(ctx: &FlushContext<'_>, state: &mut WriterState) {
    flush_all_of(ctx, &mut state.quotes, &mut state.flush_sequence, &QUOTE);
    flush_all_of(ctx, &mut state.trades, &mut state.flush_sequence, &TRADE);
    flush_all_of(ctx, &mut state.books, &mut state.flush_sequence, &BOOK);
    flush_all_of(ctx, &mut state.depth, &mut state.flush_sequence, &DEPTH);
    flush_all_of(ctx, &mut state.equity, &mut state.flush_sequence, &EQUITY);
    flush_all_of(ctx, &mut state.bars, &mut state.flush_sequence, &BAR);
}

/// Drain and flush every buffer in `map` — the shared shape behind [`flush_all`]'s four calls
/// (shutdown / sender-disconnected teardown: flush every remaining buffer of one kind, in
/// whatever order the map yields them).
fn flush_all_of<K: BufferKey, T>(
    ctx: &FlushContext<'_>,
    map: &mut Buffers<K, T>,
    flush_sequence: &mut u64,
    kind: &RecKind<T>,
) {
    flush_batch(ctx, map.drain().collect(), flush_sequence, kind);
}

/// Run `attempt` until it succeeds or the policy gives up. Returns the last result and how many
/// attempts were made.
///
/// Pure with respect to the store (it only calls the closure), which is what makes the retry policy
/// testable without an I/O-failing `HistoryStoreDataFusion`.
///
/// **A failed try is judged by how long it took**, which needs no fragile matching on
/// `HistoryStoreError`'s opaque strings:
/// - under `slow_attempt` it is a transient I/O error: tried EXACTLY once more, after `retry_delay`;
/// - at or over it, it is a held series lock, whose `SeriesLock::acquire` returns only after its ~4s
///   spin: tried again at once (the next try is the next spin) while `lock_window` has not passed since
///   the first try and `stopping` is down. The wait holds up only this queue's writer, never another
///   kind's (the module doc's "Queues by kind").
pub(crate) fn append_with_retry<F>(
    mut attempt: F,
    retry_delay: Duration,
    slow_attempt: Duration,
    lock_window: Duration,
    stopping: &AtomicBool,
) -> (Result<usize, HistoryStoreError>, u32)
where
    F: FnMut() -> Result<usize, HistoryStoreError>,
{
    let started = Instant::now();
    let (mut attempts, mut fast_failures) = (0, 0);
    loop {
        let began = Instant::now();
        let result = attempt();
        attempts += 1;
        if result.is_ok() {
            return (result, attempts);
        }
        if began.elapsed() < slow_attempt {
            fast_failures += 1;
            if fast_failures > 1 {
                return (result, attempts);
            }
            thread::sleep(retry_delay);
        } else if stopping.load(Ordering::Relaxed) || started.elapsed() >= lock_window {
            return (result, attempts);
        }
    }
}

/// Flush one buffered series, `key`'s, through `kind.append` (a bar series through `kind.append_series`, with its
/// interval) — the shared shape behind every flush call site above (`quote`/`trade`/`book`/`equity` differ only
/// in `kind`, see [`RecKind`]).
fn flush_buffer<K: BufferKey, T>(
    ctx: &FlushContext<'_>,
    key: &K,
    buffer: Buffered<T>,
    seq: u64,
    kind: &RecKind<T>,
) {
    let (venue, symbol) = (key.venue(), key.symbol());
    if let (Some(interval), Some(append)) = (key.interval(), kind.append_series) {
        // The commit key and the log lines name a bar series `symbol/interval`, as they always have.
        let named = format!("{symbol}/{interval}");
        flush_buffer_with(
            ctx,
            venue,
            &named,
            buffer.rows,
            seq,
            kind,
            |store, v, _, rows, commit| append(store, v, symbol, interval, rows, commit),
        );
        return;
    }
    match ctx.lane(venue, kind) {
        Some((source, append)) => {
            flush_buffer_with(
                ctx,
                venue,
                symbol,
                buffer.rows,
                seq,
                kind,
                |store, v, s, rows, key| append(store, v, source, s, rows, key),
            );
        }
        None => flush_buffer_with(ctx, venue, symbol, buffer.rows, seq, kind, kind.append),
    }
}

/// [`flush_buffer`] over an explicit row vec and append fn, so the per-symbol and GROUPED paths share
/// one implementation of the retry, the commit-key scheme and the loss accounting. `target` is the
/// symbol on the per-symbol path and the group on the grouped one — it is the second argument of
/// the store append either way, and what makes the commit key unique per series per flush.
fn flush_buffer_with<T>(
    ctx: &FlushContext<'_>,
    venue: &str,
    symbol: &str,
    batch: Vec<T>,
    seq: u64,
    kind: &RecKind<T>,
    append: impl Fn(
        &HistoryStoreDataFusion,
        &str,
        &str,
        &[T],
        Option<&str>,
    ) -> Result<usize, HistoryStoreError>,
) {
    if batch.is_empty() {
        return;
    }
    // The free-space floor (`RecorderConfig::write_floor`), asked before every write: below it the rows are
    // discarded and counted, and the change of state is said once each way.
    if let Some(floor) = &ctx.write_floor {
        match floor() {
            Some(why) => {
                ctx.discarded.fetch_add(batch.len() as u64, Ordering::Relaxed);
                if !ctx.below_floor.replace(true) {
                    tracing::warn!(
                        venue,
                        symbol,
                        "RecorderSink: {} rows are DISCARDED, not written, until the disk has room: {why}",
                        kind.tag
                    );
                }
                return;
            }
            None if ctx.below_floor.replace(false) => {
                tracing::info!(
                    "RecorderSink: the disk has room again; {} rows are written",
                    kind.tag
                );
            }
            None => {}
        }
    }
    let first_timestamp = (kind.timestamp)(batch.first().expect("checked non-empty"));
    let last_timestamp = (kind.timestamp)(batch.last().expect("checked non-empty"));
    // `seq` (this writer thread's monotonic flush counter) guarantees uniqueness even when two
    // flushes of the same series share (first_timestamp, last_timestamp) — see the module doc for why that
    // matters (a repeated commit key is a silent no-op in the store, not an error). The RETRY below
    // reuses this same key on purpose: that no-op is exactly what makes retrying safe, since an
    // attempt that failed after committing cannot be double-written.
    let key =
        format!("live-{venue}-{symbol}-{}-{first_timestamp}-{last_timestamp}-{seq}", kind.tag);
    let rows = batch.len();
    let started = Instant::now();
    let (result, attempts) = append_with_retry(
        || append(ctx.store, venue, symbol, &batch, Some(&key)),
        FLUSH_RETRY_DELAY,
        SLOW_ATTEMPT,
        LOCK_RETRY_WINDOW,
        ctx.stopping,
    );
    match result {
        Ok(_) if attempts > 1 => {
            tracing::info!(
                venue,
                symbol,
                rows,
                attempts = u64::from(attempts),
                waited_ms = started.elapsed().as_millis() as u64,
                "RecorderSink: {} flush succeeded on retry — no rows lost",
                kind.tag
            );
        }
        Ok(_) => {}
        Err(err) => {
            // Nowhere left to put them: the rows are gone. Count them so the loss shows up in the
            // periodic `DropReport` instead of only as this one log line.
            ctx.discarded.fetch_add(rows as u64, Ordering::Relaxed);
            tracing::warn!(
                venue,
                symbol,
                %err,
                rows,
                attempts = u64::from(attempts),
                waited_ms = started.elapsed().as_millis() as u64,
                "RecorderSink: {} flush failed after {attempts} attempt(s) — DISCARDING {rows} rows \
                 (this series' tape now has a hole). A held series lock is tried again for {}s (once \
                 at a stop); past that, another writer is holding it too long — check for a second \
                 process writing the same store root, or a compaction stuck on a huge `date=`.",
                kind.tag,
                LOCK_RETRY_WINDOW.as_secs()
            );
        }
    }
}

/// Commit one mark of a quote tape's hole (`vike_data::store::store_kind::QUOTE_HOLES_LANE`, whose doc says
/// what the row means) as it arrives, so it outlives any restart that comes after it.
///
/// It takes no buffer because it needs none (a hole is rare) and no [`ingest`], whose [`super::Liveness`] entry would
/// read a mark as a row of the very tape it says has stopped. The key is the row's identity, so a mark said
/// twice is stored once.
fn write_quote_hole(ctx: &FlushContext<'_>, venue: &str, symbol: &str, from_ms: i64, to_ms: i64) {
    let row = TickQuote {
        timestamp: from_ms,
        local_timestamp: to_ms,
        bid: 0.0,
        ask: 0.0,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: Default::default(),
    };
    let key = format!("quote-hole-{venue}-{symbol}-{from_ms}-{to_ms}");
    let (result, attempts) = append_with_retry(
        || {
            ctx.store.append_quotes_sourced(
                venue,
                QUOTE_HOLES_LANE,
                symbol,
                std::slice::from_ref(&row),
                Some(&key),
            )
        },
        FLUSH_RETRY_DELAY,
        SLOW_ATTEMPT,
        LOCK_RETRY_WINDOW,
        ctx.stopping,
    );
    if let Err(err) = result {
        ctx.discarded.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(
            venue,
            symbol,
            from_ms,
            to_ms,
            %err,
            attempts = u64::from(attempts),
            "RecorderSink: a quote tape's hole was not marked, its stamps are in this line"
        );
    }
}

/// Flush a batch of drained buffers, MERGING any that resolve to the same group into one commit.
///
/// This is the live half of `BulkIngestSession`'s `merge_and_commit`, and it exists for the same
/// reason: routing per-symbol buffers at a shared group directory without merging them would be
/// strictly WORSE than not grouping — each buffer would still be its own commit, now all contending
/// on ONE `SeriesLock` instead of N independent ones. The merge is the feature.
///
/// Ungrouped (`ctx.grouping` is `None`, or the resolver returns `None`, or the kind has no grouped
/// form) each buffer flushes exactly as before — byte-identical to the pre-grouping path.
fn flush_batch<K: BufferKey, T>(
    ctx: &FlushContext<'_>,
    entries: Vec<(K, Buffered<T>)>,
    flush_sequence: &mut u64,
    kind: &RecKind<T>,
) {
    let grouped_append = kind.append_grouped;
    // (venue, group) -> merged rows. BTreeMap so commit order is deterministic run to run.
    let mut groups: BTreeMap<(String, String), Vec<T>> = BTreeMap::new();

    for (key, mut buffer) in entries {
        let (venue, symbol) = (key.venue(), key.symbol());
        let group = grouped_append
            .and(ctx.grouping.as_ref())
            .and_then(|f| f(venue, symbol))
            .filter(|_| kind.stamp_symbol.is_some() && ctx.lane(venue, kind).is_none());
        match group {
            Some(g) => {
                // A grouped series tells rows apart by their symbol column, so every row must carry
                // one. A per-symbol caller may legally have left it empty.
                if let Some(stamp) = kind.stamp_symbol {
                    let symbol = Symbol::new(symbol);
                    for row in &mut buffer.rows {
                        stamp(row, symbol);
                    }
                }
                groups.entry((venue.to_string(), g)).or_default().extend(buffer.rows);
            }
            None => {
                let seq = next_sequence(flush_sequence);
                flush_buffer(ctx, &key, buffer, seq, kind);
            }
        }
    }

    for ((venue, group), rows) in groups {
        if rows.is_empty() {
            continue;
        }
        let seq = next_sequence(flush_sequence);
        // `flush_buffer` over the GROUP: same retry, same key shape, same loss accounting — the group
        // simply takes the symbol's place, which is also what makes the commit key unique per flush.
        flush_buffer_with(
            ctx,
            &venue,
            &group,
            rows,
            seq,
            kind,
            grouped_append.expect("group only set when the kind has a grouped append"),
        );
    }
}
