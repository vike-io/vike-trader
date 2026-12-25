//! `RecorderSink` — the buffered live-tick writer actor onto [`crate::HistoryStoreDataFusion`]
//! (tick-producer T3, `docs/superpowers/plans/2026-07-08-polymarket-tick-producer.md`).
//!
//! A [`vike_data::live::DataClientSink`] implementation that persists live quotes+trades into the
//! DataFusion+Parquet hist store. The sink end (`RecorderSink::quote`/`trade`, called from a
//! venue feed's own worker thread) is **never allowed to block**: it only ever `try_send`s a row
//! onto an `mpsc::sync_channel`; a full or disconnected channel bumps a dropped-row counter
//! instead of blocking or panicking. ALL store I/O — every `append_quotes`/`append_trades` call —
//! happens on the writer threads, one per data kind, never on a feed's thread, so a slow flush
//! never stalls a feed.
//!
//! **Queues by kind (2026-12-18).** The sink feeds FIVE bounded queues (`Queue`), each drained by its
//! OWN writer thread, so the kinds are written side by side: `book` (the lossless L2, `book_update` and the
//! book lane's stream markers), `depth` (the conflated L2, `l2_snapshot` and its markers), `quote` (L1, and a
//! quote tape's hole marks), `trade` (and the in-band cut of a followed series) and `other` (equity samples and
//! closed live bars, a row a second at most, which share no queue with a venue tape). Every venue's rows of a
//! kind go to that kind's queue in arrival order, no venue preferred. A series is ONE kind, so it lives in one
//! queue and one thread writes it in the order it arrived, exactly as when there was one queue. A writer held
//! on a series lock, or starved of CPU while it encodes a book part, holds up its own kind and nothing else:
//! until this split ONE queue of 65,536 messages carried every kind, and on the CI box (2026-12-18, load 55-135 on
//! 32 CPUs) a stalled writer let it fill — ~80 % of it polymarket book, about a minute of input — and dropped
//! up to 36k rows a minute, binance trades among them.
//!
//! The queues SHARE [`RecorderConfig::channel_cap`], so the slots, and the memory they pin, stay what the one
//! queue had: book 1/2, quote 1/4, trade 1/8, depth and other 1/16 each, at least one slot apiece
//! (`Queue::slots`). At the default 65,536 that is 32,768 / 16,384 / 8,192 / 4,096 / 4,096: about 41 s of
//! the CI box's book input (~800/s), 97 s of its quotes (~170/s) and 150 s of its trades (~55/s). Each queue's
//! losses are reported by its own writer, the queue named ([`DropReport::queue`]).
//!
//! `RecorderSink::book` (the FOLDED-state verb) is a **documented no-op** (spec decision T3):
//! `L2Book` is not `Serialize` and carries no delta/replay information, so folded snapshots are
//! never recorded here. Same for the bar verbs `seed_bars`/`forming_bar`/`mark_tick`: a venue's REST
//! seed and a forming bar are not what a strategy was handed at a close.
//!
//! **Closed live bars (`close_bar`).** The one bar verb recorded: each CLOSED bar is buffered and flushed
//! by the SAME rules as quotes and trades (`max_rows`, `max_age`, a UTC rollover, shutdown; one commit key
//! per flush) into the recorder's lane, `kind=bar/venue=…/source=recorder/symbol=…/interval=…`
//! (`writer::BAR`), never the sourceless series, which holds the venue's candles from the REST backfill and
//! the archive import. ⚠ Each is written under its own `Bar::timestamp`, its OPEN, the convention of every bar
//! lane (so the lane compares with the candles bar for bar), not its close: a range read `ts <= t` holds a
//! recorded bar that closed after `t`, and a reader keeps `Bar::closed_at` (a backtest replaying the lane as its
//! bars decides at each close; an input reads it as of the decision through `closed_at`; the export only prints
//! it). A replay of the last close taken is dropped before the buffer (`writer::take_bar`),
//! so it adds no row in the open buffer or after a flush; a crash loses at most the open buffer, as for
//! trades. Only a sink spawned with `RecorderConfig::record_bars` records a
//! close: the datahub's live-bar recorder, which its strategy lane hands each close behind the
//! `flags.record_bars` row (`crates/vike-datahub/src/datahub_cli/lanes.rs`'s `arm_bar_recorder`). Every
//! other recorder's `close_bar` is the no-op it was, whatever verbs its venue client emits.
//!
//! **Following a trade series (`RecorderSink::follow_trades`).** A follower puts a marker on the same channel as
//! the trades, so it is cut at one exact point among them, and its [`TradeTap`] is handed each trade of the series
//! the channel ACCEPTS after that point, on the sending (venue) thread, with no wait for the writer. At the marker
//! the writer flushes the series' buffer and answers where the series stood ([`TradeCut`]), its replay filter
//! included: the ONE replay rule ([`TradeReplayFilter::take`]) the writer applies, which the follower runs over its
//! rows to take exactly what the writer takes. Every taken trade is then either in the store before the cut or
//! handed to the tap after it, and a row the channel drops reaches neither: what the datahub's trade-count bars
//! count (decision 0315, `crates/vike-datahub/src/strat/count_bars.rs`). A followed series is cut again, for a new
//! count of the same pair inside the follower it has, by `RecorderSink::cut_trades`: the same marker, and the
//! follower's own setup in place of a new tap.
//!
//! **Book recording (book-recording plan, task 6).** The recordable book lane is
//! `RecorderSink::book_update` — one RAW `L2BookUpdate` (delta / snapshot-anchor) per call, buffered
//! and flushed exactly like quotes/trades into the `kind=book` store series
//! (`store.append_book_updates`). `RecorderSink::stream_status` additionally records §B
//! stream-health transitions (`GapStart`/`Stale`/`Live`) for the two L2 lanes — `"book"` into
//! `kind=book` and `"depth"` into `kind=depth` (trade gap provenance is still a noted follow-up, and a
//! quote tape's is opt-in by a word of its own, [`StreamWord::TapeHole`]) — as single-row, zero-level
//! `L2BookUpdate`s whose `kind` is one of the three status
//! kinds (`GapStart`/`Stale`/`LiveResume`) rather than `Delta`/`Snapshot` — replay treats them as
//! markers, not book content. ⚠ `"depth"` was excluded until 2026-09-10 and its exclusion is why a
//! forty-day binance perp reconnect loop left no trace in the store; see that method's own doc.
//!
//! **Equity lane (portfolio-observer PR-3, task 3).** `RecorderSink::record_equity` is the
//! producer for [`vike_model::EquitySample`] rows — built on the exact same
//! `try_send`/dropped-counter/buffered-flush machinery as `quote`/`trade`/`book_update`, but NOT
//! part of the [`DataClientSink`] trait: equity samples come from the vike-core equity sampler, not
//! a venue feed. Keyed by `(venue, symbol)` where `venue` is the fixed `"portfolio"` partition
//! namespace and `symbol` carries the per-exchange venue name or the cross-venue `"TOTAL"`
//! rollup, mirroring `HistoryStore::append_equity`/`scan_equity`. Equity sampling is low-rate
//! (~1/sec), so the existing [`RecorderConfig`] defaults apply unchanged — no new config.
//!
//! **Buffering.** The writer keeps one `Vec` buffer per `(venue, symbol)` for quotes and another
//! for trades. A buffer flushes (one `append_quotes`/`append_trades` call, keyed for idempotency)
//! when any of: `rows.len() >= max_rows`, the buffer's age `>= max_age`, an incoming row's UTC
//! date differs from the buffer's (rollover — a buffer never straddles a UTC day, matching the
//! store's `date=` partitioning), or on shutdown (flush every remaining buffer). The writer polls
//! with `recv_timeout` so age-based flushes fire even on a quiet feed with no new messages; the
//! wait is capped at `min(max_age, 1s)` so a short `max_age` (e.g. in tests) is still honored
//! promptly while a long one (the 30s default) still gets checked at least once a second.
//!
//! Commit key: `"live-{venue}-{symbol}-{kind}-{first_ts}-{last_ts}-{flush_seq}"` (`kind` =
//! `"quote"`/`"trade"`, `first_timestamp`/`last_timestamp` the buffer's first/last row timestamps, `flush_sequence` a
//! per-writer-thread monotonic counter bumped on every flush). The `flush_sequence` suffix is
//! load-bearing, not decoration: two flushes of the same series CAN share `(first_timestamp, last_timestamp)`
//! (e.g. more than `max_rows` rows land in the same millisecond, forcing back-to-back max-rows
//! flushes with an identical first/last timestamp), and the store treats a repeated `commit_key`
//! as already-committed — a silent no-op (see `commit_rows` in `datafusion_hist/ingest.rs`). Without the
//! counter, the second batch would vanish silently. `flush_sequence` is drawn ONCE per `flush_buffer` call
//! and reused by that call's retry (below), so a retry is idempotent by construction: if the failed
//! attempt had in fact committed, the retry sees its own key in the manifest and returns `Ok(0)`
//! rather than double-writing the batch.
//!
//! **Loss reporting — every lost row is announced (`DropReport`).** Two DIFFERENT losses can happen
//! here, and both used to be effectively silent:
//!
//! 1. **`dropped`** — a row the sink never enqueued, because the channel was full (the writer is
//!    behind) or the writer thread had already exited. `RecorderSink::send` counts these, and
//!    counts them **per series** — a [`SeriesId`], the same identity `list_series` hands back — so a
//!    report NAMES the gapped tape instead of handing an operator one scalar covering every series
//!    sharing the queue.
//! 2. **`discarded`** — rows already buffered on the writer thread that a failed
//!    `append_*` threw away (see `flush_buffer`).
//!
//! **Why `dropped` is keyed and `discarded` is not.** A bounded queue carries every series of its kind,
//! so a full queue fails EVERY producer of that kind's `try_send`. That is not starvation and nobody is
//! being preferred: a low-rate producer simply gets far fewer attempts at a freed slot, so it loses a
//! much larger SHARE of its own rows. Until the queues split by kind a Polymarket L2 stream and a Binance
//! tape shared one queue on the CI box, and under a writer stall the quiet one was the tape that thinned out;
//! within a kind (a family's hundreds of book tokens, every venue's trades) it still holds. Two existing
//! mechanisms almost see it and each misses by the same inch: `flush_buffer_with` logs `venue`/`symbol`
//! but only on a PERMANENT FLUSH FAILURE, and [`RecorderHandle::liveness`] (with
//! `vike_recorder::liveness::SilenceWatch` above it) names a series that stops ENTIRELY — a series
//! still receiving SOME rows looks alive to both. PARTIAL loss is the residual between them, and the
//! key is what closes it. `discarded` needs no key: it is charged inside `flush_buffer_with`, which
//! already knows and logs the series it was flushing.
//!
//! ⚠ **The key costs the SUCCESS path nothing.** `try_send` hands the message BACK on failure (both
//! `TrySendError` variants carry it), so `RecorderSink::send` recovers the venue and symbol from the
//! REJECTED message on the failure branch rather than cloning them on the way in. An accepted row
//! still costs exactly one `try_send` and not one instruction more.
//!
//! Counting is not observing. `RecorderHandle::dropped()` had exactly TWO call sites in the whole
//! workspace, both `#[cfg(test)]` in this file — no binary read it — so a live recorder could gap
//! its tape indefinitely with nothing to see. That is the failure mode `vike-alerting` was split out
//! of `vike-ops` for (the latency box crashed and ~6h of recorded Polymarket L2 tape was lost UNNOTICED), with
//! the metric that would have caught it left unread.
//!
//! So each writer thread now REPORTS its own queue's losses. On a wall-clock cadence (`RecorderConfig::drop_report_every`,
//! default 60s, plus one closing report at teardown) it compares each counter against what it last
//! reported and, **only when a delta is non-zero**, emits one `tracing::warn!` naming its queue and calls the optional
//! [`DropObserver`]. Reporting the DELTA rather than the cumulative total is the point: a cumulative
//! total is non-zero forever after the first drop, so warning on it would either spam one line per
//! cadence for the rest of the process's life or be tuned out entirely. A healthy recorder emits
//! nothing at all, which is what makes the first warn meaningful.
//!
//! **Why the observer takes a plain struct instead of an `AlertSink`.** Paging on this belongs in
//! `vike-alerting` — but `vike-data` may not name it. `vike-core` and the user-study host
//! `vike-user-research` both depend on `vike-data`, and two rows of
//! `crates/vike-ops/tests/architecture/named_run_closure_gate/fences.rs`'s `FENCES` refuse `vike-alerting` anywhere in
//! their normal closures: `LIVE_CORE_FENCE` (its blocking `ureq` POST stays off the latency-gated
//! fold) and `USER_CODE_FENCE`. The edge would also drag `ureq`+rustls into a crate
//! `vike-datahub-client` stays light by depending on. ⚠ This argued a PACKAGE CYCLE until
//! 2026-09-28 — `vike-alerting`'s `core` feature depended on `vike-core` — and the cycle went with
//! that feature on 2026-09-23: the crate names no vike crate now and ranks below `vike-data` (15
//! against 20), so cargo and the layer gate would both accept the edge, and those two fences are
//! what refuse it. [`DropObserver`] therefore names no alerting type: it hands out a plain
//! [`DropReport`], and a BINARY bridges it — `vike_alerting`'s `FiredAlert` can be built and
//! delivered without linking the trading core, which is what that crate was split out for. That
//! keeps the workspace rule ("libraries take configuration as parameters; only binaries wire")
//! intact. Wiring the observer where a recorder is mounted is the follow-up — no production caller
//! passes one to `RecorderSink::spawn_with_observer` yet (⚠ this named `vike-app`'s and
//! `vike-tradehub`'s `main.rs`, and neither mounts a recorder any more;
//! `crates/vike-datahub/src/recorder.rs`'s `record` does). `spawn` (no observer) is byte-identical
//! to today, so no existing call site changes.
//!
//! **Flush retry.** `flush_buffer` used to discard its whole buffer (up to `max_rows` = 5,000 rows) on
//! the FIRST `append_*` error. A failed try now takes one of two paths, told apart by how long it took
//! (`append_with_retry`; no error text is matched):
//!
//! - a FAST failure (under `SLOW_ATTEMPT`: a transient I/O error) is tried exactly once more after a short delay;
//! - a SLOW one is the shape of a HELD series lock: `SeriesLock::acquire` spins ~4s (2000 × 2ms) before it gives
//!   up, and the holder is usually a compaction's plan or publish. The batch is KEPT and tried again, each try
//!   the store's own spin, which takes the lock within 2 ms of its release, until `LOCK_RETRY_WINDOW` (30 s) has
//!   passed since the first try. Only this kind's writer waits, its queue absorbing the rows behind it (the
//!   book's ~41 s of the CI box input holds the 30 s), and memory stays bounded: the one batch in hand, the queue in
//!   front. Until the queues split by kind a slow failure was not retried at all, because the one writer's wait
//!   stalled every kind and dropped their rows at the channel; the CI box discarded book batches of 5,000 rows that
//!   way (2026-12-16, 2026-12-18), on a lock its compaction of a 2.5 GB series held;
//! - at a STOP ([`RecorderHandle::shutdown`]) a slow failure is not tried again: the final flush stays one try per
//!   series inside the daemon's stop budget (`crates/vike-datahub/src/recorder.rs`'s `SHUTDOWN_DEADLINE_SECS`),
//!   and a writer already waiting stops at the stop's flag after the try in hand.
//!
//! After the last try the rows ARE discarded (there is nowhere to put them) — but they are counted into
//! `discarded` and surface through the same `DropReport`, so a permanently-wedged store reads as a
//! rising loss count instead of a scroll of individual warns. (A killed writer once left a lock file no
//! retry could survive, because the lock WAS that file's existence; it is now the OS advisory lock on it,
//! which the kernel releases when the holder dies — see `SeriesLock`.)

use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use vike_marketdata::{
    Bar, L2Book, L2BookLevel, L2BookUpdate, L2BookUpdateKind, Symbol, TickQuote, TickTrade,
    WordHash,
};
use vike_model::{
    EquitySample, InstrumentKey, SeriesKey, StreamLabel, StreamStatus, StreamWord, Venue,
};

use crate::datafusion_hist::GroupResolver;
use crate::datafusion_hist::HistoryStoreDataFusion;
use vike_data::live::DataClientSink;
use vike_data::store::hist::HistoryStore;
use vike_data::store::series::{SeriesId, series_key};
use vike_data::store::store_kind::{QUOTE_HOLES_LANE, RECORDER_LANE};
use vike_model::{SeriesOrigin, StoreKindId};

mod drops;
mod writer;

pub use drops::{DropObserver, DropReport};
use drops::{DropTally, LossMeter, render_drop_tally};
pub use writer::TradeReplayFilter;
use writer::{BOOK, DEPTH, EQUITY, QUOTE, TRADE, writer_loop};

/// Flush-policy knobs for [`RecorderSink::spawn`].
/// NOT `Copy` since gaining `grouping` — a `GroupResolver` is an `Arc<dyn Fn>`.
#[derive(Clone)]
pub struct RecorderConfig {
    /// Flush a `(venue, symbol)` buffer once it holds this many rows.
    pub max_rows: usize,
    /// Flush a buffer once its oldest row has sat unflushed this long.
    pub max_age: Duration,
    /// Bound on the sink-to-writer queues TOGETHER, split among them by kind (`Queue::slots`: the module
    /// doc's "Queues by kind"); a `try_send` onto a full queue fails (row dropped, counted).
    pub channel_cap: usize,
    /// How often the writer thread checks its loss counters and reports a non-zero DELTA (one
    /// `warn!` + one [`DropObserver`] call). See the module doc's "Loss reporting" section.
    ///
    /// There is deliberately no "off" value: silence about lost rows is the bug this exists to fix,
    /// and a healthy recorder already reports nothing (an all-zero delta emits nothing), so the
    /// worst case for a broken one is one line per this interval.
    ///
    /// ⚠ **`max(drop_report_every, min(max_age, 1s))` is a LOWER bound on the cadence, not the
    /// cadence.** The check rides the writer's existing wake-up (`writer_loop`), so it cannot
    /// fire more often than the loop wakes — but it also cannot fire while the loop is blocked
    /// inside an `append_*`, and a store commit costs ~30-39 ms even on an idle box. The real
    /// cadence is therefore `max(drop_report_every, min(max_age, 1s)) + however long the writer is
    /// stalled in the store`, and the stall term is unbounded exactly when it matters: a writer
    /// slow enough to make the sink drop rows is a writer slow to announce it. MEASURED on the
    /// the CI box CI box (`chatty(1)`: 50 ms cadence, 20 ms `max_age`, one burst of ~19,000 dropped
    /// rows) — first report after the burst at ~80 ms idle, p90 176 ms and max 350 ms under a
    /// 4-way parallel test load, max 1,305 ms under an 8-way one. The delta is never LOST by this
    /// (it accumulates and the next report carries it; teardown always emits a closing one), only
    /// delayed — which is why a fixed sleep is the wrong way for a test to wait for one, see
    /// `a_drop_burst_is_reported_once_per_delta_then_falls_silent`.
    pub drop_report_every: Duration,
    /// `Some` ⇒ flush into GROUPED series: buffers whose `(venue, symbol)` resolves to the same
    /// group merge into ONE commit instead of one per symbol.
    ///
    /// This is the live half of what `BulkIngestSession::bulk_session_grouped` does for backfills,
    /// and it exists for the same reason: a customer recording a wide subscription (a Polymarket
    /// family, or every USDT perp) otherwise pays the store's ~30-39 ms per-commit fixed floor once
    /// PER SYMBOL, on ONE writer thread. Grouping is what turns that into once per family.
    ///
    /// ⚠ Routing to a group WITHOUT merging would be strictly worse than not grouping: every
    /// per-symbol buffer would still be its own commit, now all contending on ONE `SeriesLock`
    /// instead of N independent ones. The merge is the feature; the path is just where it lands.
    ///
    /// Returning `None` for a series keeps it per-symbol, so a customer can migrate one family at a
    /// time. `None` overall is exactly today's behaviour, byte for byte.
    pub grouping: Option<GroupResolver>,
    /// `Some` ⇒ the quote series of a venue this names go to that `source=` lane
    /// (`HistoryStoreDataFusion::append_quotes_sourced`), for a venue whose sourceless leaf holds an archive.
    /// One sink serves every venue, so the column is a lookup. A venue it answers `None` for, and every
    /// kind but quotes, is written as ever. A lane is per-symbol: it takes such a venue out of
    /// [`Self::grouping`], because a `group=` leaf is unioned into every read of the symbol.
    pub source_of: Option<fn(&str) -> Option<&'static str>>,
    /// `true` ⇒ `close_bar` records each closed bar into the recorder's lane (the module doc's "Closed
    /// live bars"): the datahub's live-bar recorder, behind `flags.record_bars`. `false` (the default) ⇒
    /// `close_bar` is the no-op it always was, so a tick recorder whose venue client emits every verb
    /// stores nothing new.
    pub record_bars: bool,
    /// `Some` ⇒ asked before EVERY flush: an answer (`Some(words)`) says the store's disk is below a free-space
    /// floor, and the buffer is DISCARDED instead of written (counted in `discarded`, said once on entering the
    /// state and once on leaving it). The datahub's live-bar recorder sets it (REVIEW-LIVE-MONEY H1: the
    /// optional writers' floor, `vike_boot::disk_floor`), so a side copy never fills the disk a trading node's
    /// journal shares. `None` (the default, every tick recorder) writes as ever.
    pub write_floor: Option<RecorderWriteFloor>,
}

/// [`RecorderConfig::write_floor`]'s check: `Some(why)` while nothing may be written.
pub type RecorderWriteFloor = std::sync::Arc<dyn Fn() -> Option<String> + Send + Sync>;

impl Default for RecorderConfig {
    fn default() -> Self {
        Self {
            max_rows: 5_000,
            max_age: Duration::from_secs(30),
            channel_cap: 65_536,
            drop_report_every: Duration::from_secs(60),
            grouping: None,
            source_of: None,
            record_bars: false,
            write_floor: None,
        }
    }
}

/// Hand-written because `GroupResolver` is an `Arc<dyn Fn>`, which has no `Debug`.
impl std::fmt::Debug for RecorderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecorderConfig")
            .field("max_rows", &self.max_rows)
            .field("max_age", &self.max_age)
            .field("channel_cap", &self.channel_cap)
            .field("drop_report_every", &self.drop_report_every)
            .field("grouping", &self.grouping.as_ref().map(|_| "<resolver>"))
            .field("source_of", &self.source_of.map(|_| "<lookup>"))
            .field("record_bars", &self.record_bars)
            .field("write_floor", &self.write_floor.as_ref().map(|_| "<check>"))
            .finish()
    }
}

/// One series' share of a [`DropReport`]'s `dropped` axis — same delta/total pairing, and for the
/// same reason (see [`DropReport`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesDrops {
    /// The series that lost the rows.
    ///
    /// Always a `per_symbol` id with `group: None` and, but for a closed bar's (its interval and the
    /// recorder's lane), `interval: None`, and that is a statement
    /// about WHERE the loss happened rather than a shortcut. A row is dropped at the CHANNEL, one
    /// layer before the writer thread decides whether its buffer flushes grouped (`flush_batch` is
    /// what consults [`RecorderConfig::grouping`], and it never sees a row that was never
    /// enqueued); and the tick kinds sub-partition by no interval. It is
    /// the same identity `HistoryStoreDataFusion::list_series` returns for a per-symbol tick series, so a
    /// report joins against an inventory listing with no translation step.
    pub series: SeriesId,
    /// Rows of THIS series never enqueued since the last report. Always non-zero: a series with a
    /// zero delta is left out of the report entirely rather than listed as fine.
    pub delta: u64,
    /// Cumulative rows of this series never enqueued, for the recorder's whole life.
    pub total: u64,
}

/// One buffered row, tagged with the instrument it belongs to (a writer thread's queue is a single
/// ordered stream across every series of its kinds, [`Msg::queue`] — this is what lets a rollover flush
/// and a max-rows flush interleave deterministically with plain FIFO delivery).
///
/// The instrument is TYPED ([`InstrumentKey`]: the venue and the interned symbol, 16 bytes and `Copy`),
/// made once at the sink from the verb's text ([`RecorderSink::key`]), so neither thread allocates or
/// hashes a word per row. Equity alone keeps its words: its "venue" is the `"portfolio"` namespace, no
/// [`Venue`].
enum Msg {
    Quote {
        key: InstrumentKey,
        quote: TickQuote,
    },
    Trade {
        key: InstrumentKey,
        trade: TickTrade,
    },
    Book {
        key: InstrumentKey,
        update: L2BookUpdate,
    },
    /// A CONFLATING L2 depth snapshot — `DataClientSink::l2_snapshot`. Its own message and its own
    /// buffer, never folded into `Book`, because the two lanes make different promises: see
    /// `HistoryStore::append_depth`.
    Depth {
        key: InstrumentKey,
        update: L2BookUpdate,
    },
    Equity {
        venue: String,
        symbol: String,
        sample: EquitySample,
    },
    /// One mark of a quote tape's hole: `to_ms` is `0` while it is open. Commits on arrival
    /// (`writer::write_quote_hole`).
    QuoteHole {
        key: InstrumentKey,
        from_ms: i64,
        to_ms: i64,
    },
    /// One CLOSED live bar, buffered by its series and flushed into the recorder's lane like a tick (`writer::BAR`).
    Bar {
        key: SeriesKey,
        bar: Bar,
    },
    /// The in-band CUT of one trade series ([`RecorderSink::follow_trades`]): flush its buffer and answer where the
    /// series stands, its replay filter included, on `cut`.
    FollowTrades {
        key: InstrumentKey,
        cut: SyncSender<TradeCut>,
    },
    /// One-shot teardown signal: flush every buffer, then the writer thread returns.
    Shutdown,
}

/// A follower of one trade series ([`RecorderSink::follow_trades`]): called on the SENDING thread (the venue's) with
/// each trade of the series the channel ACCEPTED after the follower's cut, in the order the writer receives them.
/// A row the channel dropped never reaches it. It is handed the rows BEFORE the replay filter: the cut's
/// [`TradeCut::filter`], run over them, takes exactly what the writer takes. It must be cheap: it runs inside a
/// venue's sink call.
pub type TradeTap = Arc<dyn Fn(&TickTrade) + Send + Sync>;

/// Where a trade series stood at a [`RecorderSink::follow_trades`] cut, once the writer reached the marker and
/// flushed the series' buffer: every trade taken before the cut is in the store (bar a failed flush, counted in
/// `discarded`), and every trade taken after it is at or after `newest`.
#[derive(Debug, Clone)]
pub struct TradeCut {
    /// The newest trade time the series had taken (or the store held) before the cut; `i64::MIN` for none.
    pub newest: i64,
    /// How many trades of `newest` the series had taken (or the store held) before the cut: a later trade of the
    /// same millisecond is stored after them, so a reader of the store keeps the first `at_newest` of that
    /// millisecond and leaves the rest to the follower.
    pub at_newest: usize,
    /// The writer's replay filter of the series as it stood at the cut: run over the follower's rows
    /// ([`TradeReplayFilter::take`]), it takes exactly the rows the writer takes from then on.
    pub filter: TradeReplayFilter,
}

/// One followed trade series: its followers, and the lock that keeps one series' sends and taps in one order.
#[derive(Default)]
struct Followed {
    order: Mutex<()>,
    taps: Vec<(u64, TradeTap)>,
}

impl Msg {
    /// The series this message was headed for, CONSUMING it.
    ///
    /// Called from exactly one place — [`RecorderSink::send`]'s failure branch, on the message
    /// `try_send` handed BACK — which is what keeps attribution off the success path entirely: the
    /// series' words are spelled from a row that is already lost, so an accepted row never builds one.
    ///
    /// `None` only for [`Msg::Shutdown`], which names no series and is sent with a blocking `send`,
    /// so it never reaches that branch in the first place.
    ///
    /// The `kind` comes from the matching [`RecKind`]'s own `tag`, never a second spelling of the
    /// tag set — the same string the store partitions by and [`series_label`] renders.
    fn into_series_id(self) -> Option<SeriesId> {
        let (kind, key) = match self {
            Msg::Quote { key, .. } => (QUOTE.tag, key),
            Msg::Trade { key, .. } => (TRADE.tag, key),
            Msg::Book { key, .. } => (BOOK.tag, key),
            Msg::Depth { key, .. } => (DEPTH.tag, key),
            Msg::Equity { venue, symbol, .. } => {
                // `portfolio` is no origin a series is listed under, so its loss is counted unnamed.
                let origin = SeriesOrigin::of_kind(EQUITY.tag, &venue)?;
                return Some(SeriesId::per_symbol(EQUITY.tag, origin, symbol, None));
            }
            Msg::QuoteHole { key, .. } => {
                return quote_holes_series(key.venue.word(), key.symbol.as_str());
            }
            Msg::Bar { key, .. } => return recorded_bars_series(key),
            // A cut is no row: `follow_trades` sends it itself and says when it could not.
            Msg::FollowTrades { .. } | Msg::Shutdown => return None,
        };
        Some(SeriesId::per_symbol(kind, SeriesOrigin::venue(key.venue), key.symbol.as_str(), None))
    }

    /// The queue this message goes down: its kind's (the module doc's "Queues by kind"). A series is one
    /// kind, so all of its rows go down ONE queue, and so do the marks that must stay in line with them: a
    /// trade cut among its trades, a tape's hole among the quotes.
    fn queue(&self) -> Queue {
        match self {
            Msg::Book { .. } => Queue::Book,
            Msg::Depth { .. } => Queue::Depth,
            Msg::Quote { .. } | Msg::QuoteHole { .. } => Queue::Quote,
            Msg::Trade { .. } | Msg::FollowTrades { .. } => Queue::Trade,
            // `Shutdown` is never routed: the handle hands one to every queue.
            Msg::Equity { .. } | Msg::Bar { .. } | Msg::Shutdown => Queue::Other,
        }
    }
}

/// One of the sink's writer queues, each drained by its own writer thread (the module doc's "Queues by kind").
/// The discriminant indexes the sink's and the handle's per-queue arrays, in [`Queue::ALL`]'s order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Queue {
    Book,
    Depth,
    Quote,
    Trade,
    Other,
}

impl Queue {
    const ALL: [Queue; 5] = [Queue::Book, Queue::Depth, Queue::Quote, Queue::Trade, Queue::Other];

    /// The word a loss report and the writer's thread name carry.
    fn word(self) -> &'static str {
        match self {
            Queue::Book => "book",
            Queue::Depth => "depth",
            Queue::Quote => "quote",
            Queue::Trade => "trade",
            Queue::Other => "other",
        }
    }

    /// This queue's share of `channel_cap`, which the queues SHARE so the slots one queue had are not
    /// multiplied: book 1/2 (~80 % of the CI box's input), quote 1/4, trade 1/8, depth and other 1/16 each,
    /// summing to the whole for a multiple of 16; never under one slot.
    fn slots(self, channel_cap: usize) -> usize {
        let shift = match self {
            Queue::Book => 1,
            Queue::Quote => 2,
            Queue::Trade => 3,
            Queue::Depth | Queue::Other => 4,
        };
        (channel_cap >> shift).max(1)
    }
}

/// The sending end of one writer queue and the ledger of the rows it refused.
#[derive(Clone)]
struct QueueTx {
    tx: SyncSender<Msg>,
    dropped: Arc<DropTally>,
}

/// The series a quote tape's hole marks go to: its `source=` lane of holes. `None` for a venue word no
/// origin is, which names no series.
fn quote_holes_series(venue: &str, symbol: &str) -> Option<SeriesId> {
    let origin = SeriesOrigin::of_kind(QUOTE.tag, venue)?;
    Some(SeriesId::per_symbol(QUOTE.tag, origin, symbol, None).with_source(QUOTE_HOLES_LANE))
}

/// The series a recorded closed bar goes to: the recorder's `source=` bar lane. `None` for a venue no origin
/// is, which names no series.
fn recorded_bars_series(key: SeriesKey) -> Option<SeriesId> {
    let (venue, symbol) = (key.instrument.venue.word(), key.instrument.symbol.as_str());
    let origin = SeriesOrigin::of_kind(StoreKindId::Bar, venue)?;
    Some(
        SeriesId::per_symbol(StoreKindId::Bar, origin, symbol, Some(key.interval))
            .with_source(RECORDER_LANE),
    )
}

/// The `DataClientSink` end: cheap, non-blocking, `Send + Sync` (shared across feed threads via
/// `Arc`). Holds only the queues' senders + their dropped-row counters — no store access here.
pub struct RecorderSink {
    /// One per [`Queue`], indexed by its discriminant.
    queues: Vec<QueueTx>,
    /// Monotonic-distinct `seq` for the CONFLATING depth lane — see [`RecorderSink::l2_snapshot`].
    ///
    /// A conflated feed carries no usable sequence of its own, but `BookCodec`'s regroup uses
    /// `(seq, kind)` as FRAME IDENTITY, not merely as a contiguity check: consecutive `Snapshot`
    /// rows sharing a seq are folded into ONE event. A constant `0` therefore merges every depth
    /// frame into the first — which the codec's own `debug_assert` catches, and which is how this
    /// counter came to exist.
    depth_sequence: Arc<AtomicU64>,
    /// [`RecorderConfig::record_bars`]: whether `close_bar` records.
    record_bars: bool,
    /// The followed trade series, by the key each `trade` call builds anyway, read by every `trade` call and
    /// written when a follower comes or goes: a cut and its follower land under the write lock, so no trade of the
    /// series is sent between them ([`RecorderSink::follow_trades`]).
    followers: RwLock<HashMap<InstrumentKey, Followed, KeyHash>>,
    next_follower: AtomicU64,
}

/// The hasher of every map keyed by an [`InstrumentKey`] here: the venue's byte and the symbol's stored hash,
/// no text read (`vike_marketdata::WordHash`; its keys are this process's own instruments).
pub(crate) type KeyHash = BuildHasherDefault<WordHash>;

impl RecorderSink {
    /// Spawn the writer threads, one per `Queue`, and return the `(sink, handle)` pair: the sink is the
    /// `Arc<dyn DataClientSink>`-able end feeds call into; the handle is the owner-side teardown +
    /// diagnostics end (`dropped()` / `shutdown()`).
    ///
    /// Returns `Err` if the OS refuses to spawn a writer thread (final-review fix — this used to
    /// `.expect()`, panicking the whole app on a transient OS resource failure; the app's
    /// "ticks must still flow" best-effort discipline requires callers to be able to degrade to
    /// the bare non-recording sink instead of crashing).
    pub fn spawn(
        store: Arc<HistoryStoreDataFusion>,
        config: RecorderConfig,
    ) -> std::io::Result<(Arc<RecorderSink>, RecorderHandle)> {
        Self::spawn_with_observer(store, config, None)
    }

    /// [`spawn`](Self::spawn) plus an optional [`DropObserver`] notified on every non-empty
    /// [`DropReport`] — the seam a binary uses to page on a gapping tape (see the module doc for
    /// why this takes a callback rather than a `vike_alerting::AlertSink`).
    ///
    /// `None` is exactly [`spawn`](Self::spawn): the periodic `warn!` still fires (loss is never
    /// silent), only the programmatic notification is absent.
    ///
    /// ⚠ **No non-test caller exists yet** — the one production recorder,
    /// `crates/vike-datahub/src/recorder.rs`'s `record`, calls [`spawn`](Self::spawn) (as
    /// `vike-backfill`'s `poly_reparse` bin did until docs/decisions/0094 deleted it on 2026-09-28),
    /// so a [`DropReport`] currently reaches only the `warn!` line and nothing that pages. This is
    /// the PUSH seam waiting for that wiring;
    /// [`RecorderHandle::dropped_by_series`] is the PULL twin for a binary that would rather read
    /// the tally at teardown than hold a callback, and the datahub's recorder stop path does exactly
    /// that, through [`RecorderHandle::dropped_summary`]. (⚠ This named `vike-app`, `vike-tradehub`
    /// and `vike-recorder` as the callers, and `vike_recorder`'s stop path as the reader, until
    /// 2026-09-28: the recorder daemon merged into the datahub, and the other two roots mount no
    /// recorder any more.)
    pub fn spawn_with_observer(
        store: Arc<HistoryStoreDataFusion>,
        config: RecorderConfig,
        observer: Option<DropObserver>,
    ) -> std::io::Result<(Arc<RecorderSink>, RecorderHandle)> {
        let live: LiveMap = Arc::default();
        let stopping = Arc::new(AtomicBool::new(false));
        let record_bars = config.record_bars;
        let (mut queues, mut discarded, mut joins) = (Vec::new(), Vec::new(), Vec::new());
        // In `Queue::ALL`'s order, so a queue's discriminant indexes its slot. A spawn that fails returns
        // here, and the writers already spawned see their queues disconnect and exit on their own.
        for queue in Queue::ALL {
            let (tx, rx) = mpsc::sync_channel(queue.slots(config.channel_cap));
            let dropped = Arc::new(DropTally::new());
            let lost = Arc::new(AtomicU64::new(0));
            let meter = LossMeter::new(
                queue.word(),
                dropped.clone(),
                lost.clone(),
                observer.clone(),
                config.drop_report_every,
            );
            let (store, config, live, stopping) =
                (store.clone(), config.clone(), live.clone(), stopping.clone());
            joins.push(
                thread::Builder::new().name(format!("vike-data-recorder-{}", queue.word())).spawn(
                    move || writer_loop(&store, rx, &config, meter, live, &stopping, queue),
                )?,
            );
            queues.push(QueueTx { tx, dropped });
            discarded.push(lost);
        }

        let sink = Arc::new(RecorderSink {
            queues: queues.clone(),
            depth_sequence: Arc::new(AtomicU64::new(1)),
            record_bars,
            followers: RwLock::default(),
            next_follower: AtomicU64::new(1),
        });
        let handle = RecorderHandle { queues, discarded, live, stopping, joins };
        Ok((sink, handle))
    }

    /// `queue`'s sending end.
    fn queue(&self, queue: Queue) -> &QueueTx {
        &self.queues[queue as usize]
    }

    /// `try_send` a message onto its kind's queue ([`Msg::queue`]); a full or disconnected queue counts
    /// as a dropped row rather than blocking the calling feed thread or panicking.
    ///
    /// ⚠ **The drop is ATTRIBUTED, and the attribution is free on the success path.** Both
    /// `TrySendError` variants hand the message BACK, so the `(kind, venue, symbol)` is read out
    /// of the rejected message on the failure branch — never computed for a row that was accepted.
    /// This used to read `if self.tx.try_send(msg).is_err()`, which
    /// threw that message (and with it the only copy of the venue and symbol) away: one
    /// `AtomicU64` then covered every series sharing the queue, so a gapped tape could be counted
    /// but never NAMED. See the module doc's "Why `dropped` is keyed" for why the quiet series is
    /// the one that suffers.
    fn send(&self, msg: Msg) -> bool {
        let queue = self.queue(msg.queue());
        match queue.tx.try_send(msg) {
            Ok(()) => true,
            Err(TrySendError::Full(msg) | TrySendError::Disconnected(msg)) => {
                queue.dropped.record(msg.into_series_id());
                false
            }
        }
    }

    /// The typed key of a verb's `(venue, symbol)` words, the ONE conversion a row's identity takes on its way
    /// to the writer: the symbol interned (`Symbol::new`, a hit on every row after a series' first).
    ///
    /// `None` for a venue word no [`Venue`] is, which no feed of this workspace sends (a recorded venue is a
    /// bridge's); its row is then counted lost on `queue`, the one it was headed for, named by `series`
    /// (unnamed when the word is no origin a series is kept under either), as a row the channel refused is.
    fn key(
        &self,
        queue: Queue,
        venue: &str,
        symbol: &str,
        series: impl FnOnce() -> Option<SeriesId>,
    ) -> Option<InstrumentKey> {
        match Venue::from_word(venue) {
            Some(venue) => Some(InstrumentKey { venue, symbol: Symbol::new(symbol) }),
            None => {
                self.queue(queue).dropped.record(series());
                None
            }
        }
    }

    /// [`Self::key`] of a row of the per-symbol series of `kind`, headed for `queue`.
    fn row_key(
        &self,
        queue: Queue,
        kind: StoreKindId,
        venue: &str,
        symbol: &str,
    ) -> Option<InstrumentKey> {
        self.key(queue, venue, symbol, || {
            SeriesOrigin::of_kind(kind, venue).map(|o| SeriesId::per_symbol(kind, o, symbol, None))
        })
    }

    /// One equity-curve sample (portfolio-observer PR-3) — same non-blocking `try_send` +
    /// dropped-counter contract as `DataClientSink::quote`, but NOT part of the `DataClientSink`
    /// trait: equity samples come from the vike-core equity sampler, not a venue feed. `venue` is
    /// the fixed `"portfolio"` partition namespace at the call site; `symbol` carries the
    /// series' word, `vike_model::EquitySeries` (mirrors `HistoryStore::append_equity`).
    pub fn record_equity(&self, venue: &str, symbol: &str, sample: EquitySample) {
        // Words, not a key: `"portfolio"` is no `Venue` (`Msg`'s doc); equity is ~1 sample a second.
        self.send(Msg::Equity { venue: venue.to_string(), symbol: symbol.to_string(), sample });
    }

    /// **Follow one trade series from an in-band CUT** (decision 0315: the datahub's trade-count bars count
    /// exactly the rows its recorder takes). A marker goes down the SAME channel as the series' trades, so it
    /// sits at one exact point among them, and `tap` is registered under the same write lock every `trade` call
    /// reads, so no trade of the series is sent between the two. From then on each trade of the series the channel
    /// ACCEPTS is handed to `tap` on the sending thread, at once ([`TradeTap`]); when the writer reaches the
    /// marker it flushes the series' buffer and sends the [`TradeCut`] on the returned receiver. A trade before
    /// the marker is in the store and never reaches `tap`; one after it reaches `tap` and is stored after it, if the
    /// cut's filter takes it. A row the channel drops reaches neither.
    ///
    /// Answers the follower's id, which [`Self::unfollow_trades`] takes. `None`: the channel is full or the writer
    /// is gone, and nothing was sent or registered (ask again).
    pub fn follow_trades(
        &self,
        venue: &str,
        symbol: &str,
        tap: TradeTap,
    ) -> Option<(u64, mpsc::Receiver<TradeCut>)> {
        // A venue no `Venue` is has no trade a follower could be handed: nothing is sent or registered.
        let key = Venue::from_word(venue)
            .map(|venue| InstrumentKey { venue, symbol: Symbol::new(symbol) })?;
        let mut followers = self.followers.write().unwrap_or_else(PoisonError::into_inner);
        let (cut, answer) = mpsc::sync_channel(1);
        self.queue(Queue::Trade).tx.try_send(Msg::FollowTrades { key, cut }).ok()?;
        let id = self.next_follower.fetch_add(1, Ordering::Relaxed);
        followers.entry(key).or_default().taps.push((id, tap));
        Some((id, answer))
    }

    /// Stop the follower `id` of `(venue, symbol)` ([`Self::follow_trades`]): its tap is never called again and the
    /// series' trades go out as if it never was. An unknown id is a no-op.
    pub fn unfollow_trades(&self, venue: &str, symbol: &str, id: u64) {
        let Some(venue) = Venue::from_word(venue) else { return };
        let key = InstrumentKey { venue, symbol: Symbol::new(symbol) };
        let mut followers = self.followers.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(followed) = followers.get_mut(&key) {
            followed.taps.retain(|(tap_id, _)| *tap_id != id);
            if followed.taps.is_empty() {
                followers.remove(&key);
            }
        }
    }

    /// **Cut a followed trade series AGAIN** (a second count of a counted pair, decision 0315): a marker goes down
    /// the channel as [`Self::follow_trades`]'s does, and `at_cut` runs under the same write lock, right after the
    /// marker is accepted, so no trade of the series is sent between the two. Whatever `at_cut` sets up inside an
    /// existing follower is handed every trade after the marker and none before it; the [`TradeCut`] comes on the
    /// returned receiver when the writer reaches the marker.
    ///
    /// `None`: the channel is full or the writer is gone; no marker was sent and `at_cut` did not run (ask again).
    pub fn cut_trades(
        &self,
        venue: &str,
        symbol: &str,
        at_cut: impl FnOnce(),
    ) -> Option<mpsc::Receiver<TradeCut>> {
        let key = Venue::from_word(venue)
            .map(|venue| InstrumentKey { venue, symbol: Symbol::new(symbol) })?;
        let _followers = self.followers.write().unwrap_or_else(PoisonError::into_inner);
        let (cut, answer) = mpsc::sync_channel(1);
        self.queue(Queue::Trade).tx.try_send(Msg::FollowTrades { key, cut }).ok()?;
        at_cut();
        Some(answer)
    }

    /// How many followers are registered, over every series.
    pub fn follows(&self) -> usize {
        let followers = self.followers.read().unwrap_or_else(PoisonError::into_inner);
        followers.values().map(|f| f.taps.len()).sum()
    }
}

impl DataClientSink for RecorderSink {
    fn seed_bars(&self, _key: SeriesKey, _bars: Vec<Bar>) {
        // Out of scope: this sink records ticks (quotes+trades) only.
    }
    /// A CLOSED live bar, into the recorder's lane (the module doc's "Closed live bars"), when this sink
    /// records bars ([`RecorderConfig::record_bars`]); a no-op otherwise. The bar comes typed: no word is read.
    fn close_bar(&self, key: SeriesKey, bar: Bar) {
        if self.record_bars {
            self.send(Msg::Bar { key, bar });
        }
    }
    fn forming_bar(&self, _key: SeriesKey, _bar: Bar) {}
    fn mark_tick(&self, _: InstrumentKey, _price: f64, _ts: i64) {}
    /// Explicitly no-op, not merely the inherited trait default: persisting the venue mark and
    /// candle-close series (a store `kind=mark`) is deliberately deferred, so the choice is
    /// stated here rather than read as an oversight.
    fn bar_close_tick(&self, _: InstrumentKey, _price: f64, _ts: i64) {}

    // A tick comes typed (the datahub's routing sink keyed the series when the recorder took it) and no name is read;
    // a depth snapshot or a status, still named by text, is typed at `row_key`.
    fn quote(&self, key: InstrumentKey, quote: TickQuote) {
        self.send(Msg::Quote { key, quote });
    }

    /// A followed series' accepted trade is handed to its followers here, on this (the venue's) thread, under the
    /// series' order lock and the followers' read lock, which [`Self::follow_trades`] writes ([`TradeTap`]).
    fn trade(&self, key: InstrumentKey, trade: TickTrade) {
        let followers = self.followers.read().unwrap_or_else(PoisonError::into_inner);
        let Some(followed) = followers.get(&key) else {
            self.send(Msg::Trade { key, trade });
            return;
        };
        let _order = followed.order.lock().unwrap_or_else(PoisonError::into_inner);
        let copy = trade.clone();
        if self.send(Msg::Trade { key, trade }) {
            for (_, tap) in &followed.taps {
                tap(&copy);
            }
        }
    }

    fn book(&self, _: InstrumentKey, _book: Arc<L2Book>) {
        // Documented no-op (spec T3): this is the FOLDED-state verb — it carries only the folded
        // book, with no delta/replay information to reconstruct a chain from. The recordable book
        // lane is `book_update` (below), which persists the RAW `L2BookUpdate` wire events into the
        // `kind=book` series. (Dropping the `Arc` here is a refcount decrement, nothing more.)
    }

    fn book_update(&self, key: InstrumentKey, update: L2BookUpdate) {
        self.send(Msg::Book { key, update });
    }

    /// Persist a CONFLATING L2 depth snapshot into the `kind=depth` series.
    ///
    /// This verb used to be the trait's default NO-OP, and that silently discarded the only L2 a
    /// depth-serving venue offers. Binance/bybit/okx declare `book: false, depth: true`
    /// (`vike_venues::venue_caps`) and refuse `subscribe_book` outright — so for those venues this
    /// call is not a supplement to the book lane, it IS the L2. Dropped here, binance L2 was not
    /// obtainable in this workspace by ANY means: no venue backfill serves `book` either, and the
    /// crypto L2 archive is rights-blocked.
    ///
    /// Recorded as [`L2BookUpdateKind::Snapshot`], which is honest — that is exactly what a
    /// `@depth20@100ms` frame is: a full-state anchor. `seq` is `0`: this lane makes no contiguity
    /// promise, and synthesising one from the venue's update id would make gap detection fire on
    /// every frame (100 ms conflation means the id always jumps). A pure-snapshot series needs none
    /// anyway — every row resyncs by construction.
    ///
    /// ⚠ Goes to `kind=depth`, NOT `kind=book` — see [`HistoryStore::append_depth`]. Briefly: the book
    /// lane promises a losslessness conflated depth cannot honour, and a market-making backtest run
    /// over teleporting depth would report fills it could never have got.
    fn l2_snapshot(
        &self,
        venue: &str,
        symbol: &str,
        tick_size: f64,
        bids: Vec<L2BookLevel>,
        asks: Vec<L2BookLevel>,
        ts: i64,
    ) {
        let Some(key) = self.row_key(Queue::Depth, DEPTH.tag, venue, symbol) else { return };
        self.send(Msg::Depth {
            key,
            update: L2BookUpdate {
                timestamp: ts,
                // The venue stamp is all this verb carries — its signature has no receive stamp.
                local_timestamp: 0,
                // Monotonic-distinct, NOT the venue's update id: see `depth_sequence`. Relaxed is enough —
                // this only has to be distinct, and every depth frame for a series goes through this
                // one sink.
                sequence: self.depth_sequence.fetch_add(1, Ordering::Relaxed),
                kind: L2BookUpdateKind::Snapshot,
                tick_size,
                bids,
                asks,
                symbol: symbol.into(),
            },
        });
    }

    /// §B disclosure → recorded stream-health markers, for the two L2 lanes that HAVE a series to
    /// mark: `book` and `depth`. Status events are single-row, zero-level `L2BookUpdate`s
    /// (kind ≠ Delta/Snapshot) with `seq: 0`, landing in the SAME series the lane's data rows land
    /// in — `kind=book` for `book`, `kind=depth` for `depth` (the two share `BookCodec`, so a
    /// marker roundtrips through `scan_depth` exactly as it does through `scan_book_updates`).
    ///
    /// ⚠ **`depth` was an early return here until 2026-09-10, and that was half of a forty-day
    /// blind spot.** The argument for book-only was that the book stream is "the one whose replay
    /// integrity depends on knowing where live data was missing" — which is true of `depth` MORE,
    /// not less: `book` is a lossless delta chain a reader can audit for itself, while `depth` is
    /// conflating snapshots with `seq: 0` and no contiguity promise at all, so a hole in it is
    /// invisible by construction. During those forty days the binance family's depth driver (`depth_main`,
    /// since decision 0333 the market-data engine's book path) emitted a `GapStart` on every one of ~20,000 reconnect cycles a day and every
    /// one of them was dropped on this line, leaving a backtest reading
    /// `kind=depth/venue=binance/symbol=BTCUSDT.P` a book that teleports every 4.3 s and nothing in
    /// the store to say why.
    ///
    /// Every OTHER stream label still returns early, deliberately and for an unchanged reason: they
    /// name lanes whose rows are quotes/trades/bars, and a `L2BookUpdate` marker has no series there
    /// to be written into. Trade gap provenance remains the noted follow-up it always was.
    ///
    /// **A quote tape's hole is [`StreamWord::TapeHole`], never `quotes`,** and goes to
    /// [`QUOTE_HOLES_LANE`]. A `quotes` disclosure is still dropped here: it is a venue's word to the
    /// strategies, and storing it would change what every venue that says it leaves in the store.
    ///
    /// The word is decided through `crates/vike-model/src/stream/word.rs`'s `StreamWord` and an
    /// EXHAUSTIVE `match`: this method used to compare two string literals, which is how a
    /// mismatched producer word could drop a lane's disclosures with nothing red. A fifth label now
    /// fails to compile HERE until it is decided whether it has a series to mark.
    /// `crates/vike-store/tests/store/live_rec_marker.rs` text-pins the depth arm.
    fn stream_status(&self, venue: &str, symbol: &str, stream: StreamWord, status: StreamStatus) {
        let now = vike_model::now_ms();
        if stream == StreamWord::TapeHole {
            let stamps = match status {
                StreamStatus::GapStart { at_timestamp_ms: at_ts_ms } => Some((at_ts_ms, 0)),
                StreamStatus::Live { gap_started_timestamp_ms: Some(from_ms) } => {
                    Some((from_ms, now))
                }
                StreamStatus::Live { gap_started_timestamp_ms: None }
                | StreamStatus::Stale { .. } => None,
            };
            if let Some((from_ms, to_ms)) = stamps
                && let Some(key) =
                    self.key(Queue::Quote, venue, symbol, || quote_holes_series(venue, symbol))
            {
                self.send(Msg::QuoteHole { key, from_ms, to_ms });
            }
            return;
        }
        let (ts, kind) = match status {
            StreamStatus::GapStart { at_timestamp_ms: at_ts_ms } => {
                (at_ts_ms, L2BookUpdateKind::GapStart)
            }
            StreamStatus::Stale { now_ms, .. } => (now_ms, L2BookUpdateKind::Stale),
            StreamStatus::Live { .. } => (now, L2BookUpdateKind::LiveResume),
        };
        let update = L2BookUpdate {
            timestamp: ts,
            local_timestamp: now,
            sequence: 0,
            kind,
            tick_size: 0.0,
            bids: Vec::new(),
            asks: Vec::new(),
            symbol: vike_marketdata::Symbol::default(),
        };
        // EXHAUSTIVE over the shared vocabulary: a new `StreamLabel` or `StreamWord` arm does not compile
        // here until somebody decides whether it has a series to mark. A bar interval and the link words have
        // none, and the tape hole was stored above.
        match stream {
            StreamWord::Lane(StreamLabel::Book) => {
                if let Some(key) = self.row_key(Queue::Book, BOOK.tag, venue, symbol) {
                    self.send(Msg::Book { key, update });
                }
            }
            StreamWord::Lane(StreamLabel::Depth) => {
                if let Some(key) = self.row_key(Queue::Depth, DEPTH.tag, venue, symbol) {
                    self.send(Msg::Depth { key, update });
                }
            }
            StreamWord::Lane(StreamLabel::Quotes | StreamLabel::Trades)
            | StreamWord::Bars(_)
            | StreamWord::TapeHole
            | StreamWord::TickLink
            | StreamWord::StrategyLink
            | StreamWord::TradeLink => {}
        }
    }
}

/// The owner-side handle: diagnostics (`dropped()`) + deterministic teardown (`shutdown()` =
/// flush every remaining buffer, then join the writer threads). A `Drop` best-effort mirrors
/// `shutdown()` so a caller that merely drops the handle doesn't leak an orphaned thread — the
/// crate's established "never leak a background thread" discipline (see
/// [`crate::hist_sched::MaintenanceScheduler`]).
pub struct RecorderHandle {
    /// One per [`Queue`], indexed by its discriminant, as `discarded` is.
    queues: Vec<QueueTx>,
    discarded: Vec<Arc<AtomicU64>>,
    live: LiveMap,
    /// Raised at the stop, before any queue is told: a writer waiting on a held series lock stops
    /// trying again (the module doc's "Flush retry").
    stopping: Arc<AtomicBool>,
    /// Empty once the writers are joined.
    joins: Vec<JoinHandle<()>>,
}

impl RecorderHandle {
    /// Total rows dropped so far because a sink-to-writer queue was full (or its writer
    /// thread had already exited). Monotonic.
    ///
    /// Polling this is no longer the only way to notice: each writer thread reports every non-zero
    /// DELTA of its queue's on its own (see the module doc's "Loss reporting"). This stays as the exact
    /// point-in-time read.
    ///
    /// ⚠ It is a SCALAR over every series of every queue, which is the question an operator
    /// almost never has — [`dropped_by_series`](Self::dropped_by_series) is the one that says which
    /// tape has the hole.
    pub fn dropped(&self) -> u64 {
        self.queues.iter().map(|q| q.dropped.total()).sum()
    }

    /// [`dropped`](Self::dropped) broken down by the series each row belonged to — cumulative, the
    /// same monotonic counting, keyed by [`SeriesId`] — the same identity `list_series` returns.
    ///
    /// This is the PULL half of the attribution (the push half is a [`DropReport`]'s
    /// `dropped_series`, which carries per-window deltas instead). A binary that already reads
    /// `dropped()` at teardown gets the names for one extra call.
    ///
    /// Series absent from the map have dropped nothing; a series that has dropped rows AND is still
    /// receiving them is exactly the state [`liveness`](Self::liveness) reads as healthy, which is
    /// why both exist.
    pub fn dropped_by_series(&self) -> BTreeMap<SeriesId, u64> {
        // A series is one kind, so no two queues name it; the sum is only belt and braces.
        let mut by_series = BTreeMap::new();
        for queue in &self.queues {
            for (series, n) in queue.dropped.snapshot().1 {
                *by_series.entry(series).or_insert(0) += n;
            }
        }
        by_series
    }

    /// [`dropped_by_series`](Self::dropped_by_series) rendered the same way the periodic `warn!`
    /// renders it — `"kind/venue/symbol=N"`, worst first, capped with a `"(+N more)"` tail, and
    /// `"none"` when nothing was dropped. One spelling, wherever the question is asked.
    pub fn dropped_summary(&self) -> String {
        let tally = self.dropped_by_series();
        render_drop_tally(tally.iter().map(|(series, n)| (series, *n)))
    }

    /// Total buffered rows thrown away so far by a flush that failed its `append_*` AND its retries.
    /// Monotonic. Disjoint from [`dropped`](Self::dropped): these rows DID reach a writer thread,
    /// and were lost writing them to the store rather than on the way in.
    pub fn discarded(&self) -> u64 {
        self.discarded.iter().map(|d| d.load(Ordering::Relaxed)).sum()
    }

    /// Every row this recorder lost, for whatever reason — [`dropped`](Self::dropped) +
    /// [`discarded`](Self::discarded). The one number that answers "does my tape have holes?".
    pub fn lost(&self) -> u64 {
        self.dropped() + self.discarded()
    }

    /// Per-series arrival records, keyed `"{kind}/{venue}/{symbol}"` — see [`Liveness`].
    ///
    /// The counters above answer "am I LOSING rows?". This answers the question that had no
    /// answer at all: **"am I RECEIVING any?"** A series whose feed is subscribed and connected but
    /// silent never appears in `dropped`/`discarded` — there is nothing to lose — and never raises
    /// an error. Its entry here simply stops advancing, which is what a watchdog can see.
    ///
    /// A series that has NEVER received a row has no entry, deliberately: absent and stale are
    /// different states, and a caller that knows what it subscribed can tell "never started" from
    /// "started then stopped". ⚠ Nor has one silent for a day ([`LIVENESS_FORGET_AFTER_MS`]): a rotated
    /// token's record is forgotten then, so a series still subscribed and silent that long reads as never
    /// started.
    ///
    /// The records are TYPED (the kind and the instrument); the text keys are spelled here, for the
    /// watchdog's judgement and its alerts, after the records' lock is released.
    pub fn liveness(&self) -> HashMap<String, Liveness> {
        self.live
            .snapshot()
            .into_iter()
            .map(|((kind, key), l)| (series_key(kind, key.venue.word(), key.symbol.as_str()), l))
            .collect()
    }

    /// Flush every buffered row and join the writer threads — deterministic teardown. Consumes
    /// `self`: there is nothing left to signal afterwards.
    ///
    /// The stop flag goes up first, so a writer waiting on a held series lock stops trying again after
    /// the try in hand (the module doc's "Flush retry"); then EVERY queue is handed its `Shutdown` before
    /// any writer is joined, so the final flushes run side by side and the stop costs the slowest queue's,
    /// not their sum. A full queue takes its marker as soon as its writer frees a slot: each drains without
    /// pause (via `recv_timeout`), so the hand-over cannot wedge.
    ///
    /// Ticks enqueued after the `Shutdown` message are neither flushed nor counted dropped;
    /// callers must stop feeds before shutting the recorder down (the app's documented shutdown
    /// order).
    ///
    /// Each writer emits its closing [`DropReport`] before this returns. One residual, stated rather
    /// than papered over: a row dropped AFTER that report (a queue is disconnected once its
    /// writer is gone, so a still-running feed's `try_send` fails and counts) has no reporter left
    /// to announce it. It is still in [`dropped`](Self::dropped) — read it after joining if the
    /// shutdown order was not honored.
    pub fn shutdown(mut self) {
        self.stop();
    }

    /// [`Self::shutdown`]'s body, which `Drop` runs too; a no-op once the writers are joined.
    fn stop(&mut self) {
        if self.joins.is_empty() {
            return;
        }
        self.stopping.store(true, Ordering::Relaxed);
        let mut untold: Vec<&SyncSender<Msg>> = self.queues.iter().map(|q| &q.tx).collect();
        while !untold.is_empty() {
            // A disconnected queue's writer is gone already: nothing to tell.
            untold.retain(|tx| matches!(tx.try_send(Msg::Shutdown), Err(TrySendError::Full(_))));
            if !untold.is_empty() {
                thread::sleep(Duration::from_millis(1));
            }
        }
        for join in self.joins.drain(..) {
            let _ = join.join();
        }
    }
}

impl Drop for RecorderHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Per-series row-arrival tracking, shared between the writer thread and [`RecorderHandle`].
///
/// **Why this exists.** A feed that is subscribed and CONNECTED but receiving nothing is invisible
/// from every other vantage point: the venue adapter's `subscribe_*` returned `Ok`, the socket is
/// ESTABLISHED in `ss`, no error is ever raised, and the store simply stops growing. A binance perp
/// subscription ran 95 minutes on the CI box in exactly that state — logging `started=2 failed=0` and
/// zero warnings — because the venue's stream had silently gone dead.
///
/// Rows ARRIVING is the one signal that means "this series is really recording", so it is tracked
/// here and the daemon compares it against a threshold each tick.
///
/// Updated in the WRITER thread (per ingested row — already off the caller's thread), never in the
/// hot [`DataClientSink`] path.
pub(crate) type LiveMap = Arc<LiveCells>;

/// How long a series' arrival record outlives its last row: a day. A Polymarket family rotates ~576 tokens
/// a day, so the records were a map that only grew; past this the writer forgets one
/// ([`LiveCells::forget_before`]). Every watchdog judgement reads far shorter spans (minutes).
pub const LIVENESS_FORGET_AFTER_MS: i64 = vike_model::MS_PER_DAY;

/// The arrival records ([`Liveness`]), keyed by the store kind and the instrument: no text per row.
///
/// The writer counts a row under the map's SHARED lock (atomics in the cell), and so does a reader that
/// copies the records ([`RecorderHandle::liveness`]): neither waits for the other. The exclusive lock is
/// taken for a series' first row and for the forgetting.
#[derive(Default)]
pub(crate) struct LiveCells(RwLock<HashMap<(StoreKindId, InstrumentKey), LiveCell, KeyHash>>);

/// One series' [`Liveness`], as atomics.
struct LiveCell {
    rows: AtomicU64,
    last_ms: AtomicI64,
}

impl LiveCells {
    /// One row of `kind` for `key` reached the writer at `now_ms`.
    pub(crate) fn arrived(&self, kind: StoreKindId, key: InstrumentKey, now_ms: i64) {
        let count = |cell: &LiveCell| {
            cell.rows.fetch_add(1, Ordering::Relaxed);
            cell.last_ms.store(now_ms, Ordering::Relaxed);
        };
        if let Some(cell) = self.0.read().unwrap_or_else(PoisonError::into_inner).get(&(kind, key))
        {
            count(cell);
            return;
        }
        let mut cells = self.0.write().unwrap_or_else(PoisonError::into_inner);
        let cell = cells
            .entry((kind, key))
            .or_insert_with(|| LiveCell { rows: AtomicU64::new(0), last_ms: AtomicI64::new(0) });
        count(cell);
    }

    /// Forget every series whose last row reached the writer before `cutoff_ms`.
    pub(crate) fn forget_before(&self, cutoff_ms: i64) {
        let mut cells = self.0.write().unwrap_or_else(PoisonError::into_inner);
        cells.retain(|_, cell| cell.last_ms.load(Ordering::Relaxed) >= cutoff_ms);
    }

    /// Every record as it stands, copied under the shared lock.
    fn snapshot(&self) -> Vec<((StoreKindId, InstrumentKey), Liveness)> {
        let cells = self.0.read().unwrap_or_else(PoisonError::into_inner);
        cells
            .iter()
            .map(|(&series, cell)| {
                let rows = cell.rows.load(Ordering::Relaxed);
                (series, Liveness { rows, last_ms: cell.last_ms.load(Ordering::Relaxed) })
            })
            .collect()
    }
}

/// One series' arrival record: how many rows have reached the writer, and when the last one did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Liveness {
    /// Rows ingested since this recorder started. Monotonic.
    pub rows: u64,
    /// Machine time of the most recent ingested row, epoch-ms — deliberately NOT the row's own
    /// timestamp, so replaying a historical batch cannot make a dead feed look alive.
    pub last_ms: i64,
}

#[cfg(test)]
use writer::{age_scan_due, append_with_retry};

#[path = "live_rec_tests.rs"]
#[cfg(test)]
mod live_rec_tests;
