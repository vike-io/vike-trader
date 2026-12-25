//! HOT: runs on every bar and quote of a usual run (`dispatch`); kept whole: no split without an F0.
//! `CoreThread::dispatch` — the single-writer fold over one `Ingest` message.
//!
//! **An `AdmitSymbol` with a non-finite quote rate is refused and NOT journaled** (decision 0183): `dispatch`'s
//! `journaled` match keeps a command whose `vike_execution::SymbolAdmission::states_non_finite_rate` is true out of the journal,
//! because a replay could read back no rate and admit the symbol at par while the live engine refuses it (`no-quote-rate`, or
//! `quote-currency-missing`; the method's doc has the why, and why a margin rate that is not a number needs no twin: it is ignored). Which format a segment carries and what a rollback needs:
//! `crates/vike-journal/CLAUDE.md`.

use std::borrow::Cow;

use super::plans::StepHearer;
use super::*;

/// The bar length a trade-count series' slots hold BETWEEN its bars (decision 0315): its last bar's own `width`, so a
/// fill at or after that bar's close is in the bar that opened since (`closed_trades.rs`'s `bar_of`, by the time law
/// `Bar::closed_at`). A bar whose trades all share one millisecond has no width, and `0` is `bar_of`'s "no bar length":
/// it is `-1`, `CoreThread::fold_count_bar`'s "the next bar has opened", which says the same of a fill at or after it.
pub(crate) fn count_rest_width(width: i64) -> i64 {
    if width > 0 { width } else { -1 }
}

/// Where the fold of a TRADE-COUNT bar stands, for decision 0315's width law ([`count_law_width`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CountPoint {
    /// From its intake through its fills at the open (P0, P1).
    Open,
    /// From its append through its strategies' steps (P2 to P6), and the stamp of its close fills (P7's member,
    /// `MomentBar::book_ms`): the bar that opens at `open` and closes at `close`.
    Bar { open: i64, close: i64 },
    /// Its close fills (P7) and after.
    Closed,
}

/// **Decision 0315's width law**: the bar length every "open + width" law reads at `point` of the fold of a trade-count
/// bar, written into the slots that trade its series phase by phase, as the simulator writes its step's width
/// (`crates/vike-simulator/src/engine/run_bars.rs`'s `StrategyEngine::run_bars`). Through the fills at the open `-1`, so
/// a fill there books in this bar, which has opened (`closed_trades.rs`'s `bar_of`); from the append through the steps
/// `close - open`, so `now()` and `on_bar_step`'s close read the bar's close, and a close fill (P7) is
/// stamped by it; at its close fills and after `0`, so a fill there books in the bar it closed (no later bar has
/// opened). The law's ONE text: the per-bar fold (`CoreThread::fold_count_bar`) and the history run's two bodies (the
/// `COUNT` copies of `CoreThread::fold_run_bar` and `CoreThread::fold_run_plain`) ask it at each point.
pub(crate) const fn count_law_width(point: CountPoint) -> i64 {
    match point {
        CountPoint::Open => -1,
        CountPoint::Bar { open, close } => close - open,
        CountPoint::Closed => 0,
    }
}

/// The recent-events rings a symbol's paper book is said on, outside the core's generic impl: its line ring, its twins'
/// ring and their cap (`CoreThread::say`'s).
pub(super) struct BookRings<'a> {
    pub(super) ring: &'a mut std::collections::VecDeque<std::sync::Arc<str>>,
    pub(super) twins: &'a mut std::collections::VecDeque<vike_execution::RecentNoteView>,
    pub(super) cap: usize,
}

/// Say one move of a symbol's paper book: a WARN in its words and a runtime note ([`super::journaling::say_into`]),
/// once per move (the guard's cells hold what was said), never per bar.
fn say_book(rings: &mut BookRings<'_>, note: &NoteCoreData) {
    tracing::warn!(target: "vike_core::core", "{note}");
    super::journaling::say_into(
        rings.ring,
        rings.twins,
        rings.cap,
        note.id().word(),
        note.error_code(),
    );
}

/// **Which bar a symbol with several intervals filed hands its paper book and its arms** (`CoreThread::book_bar`'s
/// rule, decision 0307 item 9 as amended 2026-12-09; the owner's ruling that day: "main is always smaller tf; bigger
/// tf is only as data", and his fallback): series `id`'s bar opened at `open`, closing at `close` (`None`: its open
/// plus its length), in a moment of `members`. The rule is `vike_fills::main_series::book_of`'s, which the backtest
/// asks too (`crates/vike-fills/src/main_series.rs`'s module doc): `Ok` when this bar judges, else `Err` with the
/// series whose bars the book takes. This function keeps what the rule does not: the close a longer series judged to
/// in a shorter one's place (`cells[id].2`), and the book's lines, each once a move: `BOOK MOVED` on the first bar that
/// judges in a silent one's place, `BOOK BACK` on the main's first bar that judges again (which clears those cells),
/// and [`say_book_silent`] for a trade-count bar beside time series all asleep.
///
/// ONE function, not generic and out of line: the generic fold reads one bool for a series no other interval of its
/// symbol is filed beside (`CoreSeries::siblings`), and calls this for the others. The only writer of the cells.
#[cold]
#[inline(never)]
fn book_of_siblings(
    bars: &indexmap::map::Slice<SeriesKey, CoreSeries>,
    cells: &mut Vec<(i64, u8, i64)>,
    rings: &mut BookRings<'_>,
    id: usize,
    open: i64,
    close: Option<i64>,
    members: &[MomentBar<'_>],
) -> Result<(), usize> {
    use vike_fills::main_series::{Book, BookSeries, book_of, book_rank};
    let Some((own_key, own)) = bars.get_index(id) else { return Ok(()) };
    let Some(rank) = book_rank(own_key.interval, own.bar_ms) else { return Ok(()) };
    let close = close.unwrap_or(vike_marketdata::interval::bar_close(open, own.bar_ms));
    let cell = |cells: &[(i64, u8, i64)], j: usize| cells.get(j).map_or(0, |c| c.2);
    let others = bars.iter().enumerate().filter_map(|(j, (key, s))| {
        if j == id || s.key != own.key {
            return None;
        }
        Some(BookSeries {
            place: j,
            rank: book_rank(key.interval, s.bar_ms)?,
            bar_ms: s.bar_ms,
            last_open: s.closed.last().map(|b| b.timestamp),
            here: members.iter().any(|m| m.appends && m.id == j),
            took: cell(cells, j),
        })
    });
    let (back, took) = match book_of(id, rank, open, close, others) {
        Book::Data(j) => return Err(j),
        Book::Silent(j) => {
            say_book_silent(bars, cells, rings, own.key, close);
            return Err(j);
        }
        Book::Judges { back, took } => (back, took),
    };
    if let Some(j) = back {
        say_book_back(bars, cells, rings, id, j);
    }
    let Some((from, last)) = took else { return Ok(()) };
    if cell(cells, id) == 0
        && let Some((from_key, from_series)) = bars.get_index(from)
    {
        let (venue, symbol) = (own_key.instrument.venue, own_key.instrument.symbol);
        let (from, to) = (from_key.interval, own_key.interval);
        let note = match last {
            Some(last) if from_series.bar_ms > 0 => {
                let closes = close.saturating_sub(last) / from_series.bar_ms;
                NoteCoreData::BookMoved { venue, symbol, from, to, last, closes }
            }
            _ => NoteCoreData::BookMovedNoBar { venue, symbol, from, to },
        };
        say_book(rings, &note);
    }
    if cells.len() <= id {
        cells.resize(id + 1, (0, 0, 0));
    }
    cells[id].2 = close;
    Ok(())
}

/// [`book_of_siblings`]' return of the book to series `id`, whose bar judges again after a longer series judged in its
/// place (`from`, the one that judged furthest): every longer series' cell of the symbol cleared, `BOOK BACK` said.
fn say_book_back(
    bars: &indexmap::map::Slice<SeriesKey, CoreSeries>,
    cells: &mut [(i64, u8, i64)],
    rings: &mut BookRings<'_>,
    id: usize,
    from: usize,
) {
    use vike_fills::main_series::book_rank;
    let Some((own_key, own)) = bars.get_index(id) else { return };
    let rank = book_rank(own_key.interval, own.bar_ms);
    for (j, (key, s)) in bars.iter().enumerate() {
        if s.key == own.key
            && (book_rank(key.interval, s.bar_ms), j) > (rank, id)
            && let Some(c) = cells.get_mut(j)
        {
            c.2 = 0;
        }
    }
    // `from` is a series of `bars` (`book_of_siblings`' loop found it there)
    let Some((from_key, _)) = bars.get_index(from) else { return };
    let (venue, symbol) = (own_key.instrument.venue, own_key.instrument.symbol);
    say_book(
        rings,
        &NoteCoreData::BookBack { venue, symbol, from: from_key.interval, to: own_key.interval },
    );
}

/// **A main series gone silent with nothing to take over, said ONCE a silence** (the owner's ruling of 2026-12-09):
/// every TIME series of `instrument` filed is asleep at `close` (`vike_fills::main_series::awake_at`) while a bar that
/// takes no place of theirs came (a trade-count bar, `book_of_siblings`; a bigger input's, data only:
/// `CoreThread::input_only`), so no bar judges the symbol's stops and paper orders. The main series (the shortest) keeps the last close of the silence
/// said in its cell, so the next bar says nothing more, and a new silence after its bars came back is said again.
#[cold]
#[inline(never)]
pub(super) fn say_book_silent(
    bars: &indexmap::map::Slice<SeriesKey, CoreSeries>,
    cells: &mut Vec<(i64, u8, i64)>,
    rings: &mut BookRings<'_>,
    instrument: vike_model::InstrumentKey,
    close: i64,
) {
    // the main series and its last close
    let mut main: Option<(i64, usize, i64)> = None;
    for (j, (_, s)) in bars.iter().enumerate() {
        if s.key != instrument || s.bar_ms <= 0 {
            continue;
        }
        match vike_fills::main_series::awake_at(
            s.closed.last().map(|b| b.timestamp),
            s.bar_ms,
            close,
            false,
        ) {
            Ok(()) => return,
            Err(last) => {
                if main.is_none_or(|(width, _, _)| s.bar_ms < width) {
                    main = Some((s.bar_ms, j, last.unwrap_or(0)));
                }
            }
        }
    }
    let Some((width, main, last)) = main.filter(|m| m.2 != 0) else { return };
    if cells.get(main).is_some_and(|c| c.2 == last) {
        return;
    }
    if cells.len() <= main {
        cells.resize(main + 1, (0, 0, 0));
    }
    cells[main].2 = last;
    let Some((key, _)) = bars.get_index(main) else { return };
    let (venue, symbol, main) = (key.instrument.venue, key.instrument.symbol, key.interval);
    let closes = close.saturating_sub(last) / width;
    say_book(rings, &NoteCoreData::BookSilent { venue, symbol, main, last, closes });
}

/// How many UNATTRIBUTED events of each KIND are logged in full before the rest are only counted.
const UNATTRIBUTED_FULL_LINES: u8 = 5;
/// Core-clock milliseconds between two summaries of the events that were only counted.
const UNATTRIBUTED_WINDOW_MS: i64 = 10_000;
/// The kinds [`CoreThread::refuse_unattributed`] tells apart, in the order of [`UnattributedLog`]'s
/// arrays: a fill, a funding payment, a liquidation, an account state, anything else.
const UNATTRIBUTED_KINDS: [&str; 5] = ["fill", "funding", "liquidation", "account state", "event"];

// The `Ingest::Quote` arm of `CoreThread::dispatch` reads its quote in place and forgets the spent message: a quote
// that owned something to drop would leak there, so it may not.
const _: () =
    assert!(!std::mem::needs_drop::<QuoteUpdate>(), "the quote arm forgets a spent quote");

/// The number of a FIRED core-held stop's close (one of [`CoreCold::fired_stops`]') that the venue ENDED UNFILLED
/// (`OrderRejected`, `OrderCanceled`) and how, as its `RefusalShape` (`core_held.rs`: the shape of the event's error and
/// cause), `None` for any other event and for any other order's end: what
/// `CoreThread::note_fired_stop_end` hears. The event's id becomes its number once here (`orders`, the core's facts),
/// and the membership is asked BEFORE anything is read off it (the review of batch 1d, finding 5: every cancel and
/// reject of the watch's ten minutes was copied). Out of line and cold: `fold_venue_event` calls it only while a fired
/// core-held stop is watched.
#[cold]
#[inline(never)]
fn fired_stop_end<C: ExecutionClient>(
    cold: &CoreCold<C>,
    orders: &super::order_facts::CoreOrders,
    event: &Event,
    order: Option<OrderCoreId>,
) -> Option<(OrderCoreId, super::core_held::RefusalShape)> {
    let order_client_id = match event {
        Event::OrderRejected(r) => r.order_client_id,
        Event::OrderCanceled(c) => c.order_client_id,
        _ => return None,
    };
    // the order's number when its key found it, else the facts asked by its key (no text rendered and looked up)
    let close = order.or_else(|| orders.id_of_key(order_client_id))?;
    if !cold.fired_stops.iter().any(|fs| fs.closes.contains(&close)) {
        return None;
    }
    let (error, cause) = match event {
        Event::OrderRejected(r) => (r.error, None),
        Event::OrderCanceled(c) => (c.error, Some(&c.cause)),
        _ => return None,
    };
    Some((
        close,
        super::core_held::RefusalShape::of_end(error.map(vike_errors::NestedError::written), cause),
    ))
}

/// What [`CoreThread::refuse_unattributed`] remembers to keep the UNATTRIBUTED log bounded. Core-local
/// and boxed on first use (`CoreCold::unattributed` is `None` until an event is refused), so the
/// fold's struct pays one pointer; not serialized, not state-hashed, not published.
#[derive(Debug, Default)]
pub(crate) struct UnattributedLog {
    /// Full lines logged so far, per kind.
    full: [u8; UNATTRIBUTED_KINDS.len()],
    /// Events counted since the last summary, per kind.
    suppressed: [u32; UNATTRIBUTED_KINDS.len()],
    /// When the open summary window closes (core clock); `None` until an event is first counted.
    window_end_ms: Option<i64>,
}

impl<C: ExecutionClient> CoreThread<C> {
    /// One wall-clock stamp per message: submit_order's now_ms AND every persistence updated_ts in this
    /// dispatch (Python called its now_ms lambda at each use site; one read per message is the same clock,
    /// minus mid-dispatch drift). [`Self::dispatch`]'s first step.
    pub(crate) fn stamp_clock(&mut self) -> i64 {
        let now = self.hot.config.clock.now_ms();
        self.stamp_clock_at(now)
    }

    /// [`Self::stamp_clock`] at `now_all`, the clock's reading taken by a caller that holds it: the history stepper's
    /// bar door, whose clock is its own counter, and the timer wheel's advance (`drive_due_timers`).
    pub(crate) fn stamp_clock_at(&mut self, now_all: i64) -> i64 {
        self.hot.engine.now_ms = now_all;
        for (_, e) in self.hot.extra_engines.iter_mut() {
            e.now_ms = now_all;
        }
        // One store: the published list counts an ended order's hour on THIS reading, never on an engine's
        // `now_ms`, which a strategy's order resets to its event's time (`crate::snapshot::OrderWindows::clock`).
        self.hot.order_windows.clock(now_all);
        now_all
    }

    /// Consumes the message — the dominant Event path moves straight into the bus with no
    /// hot-path clone (the same rationale that keeps `Ingest::Event` unboxed).
    pub(crate) fn dispatch(&mut self, msg: Ingest) {
        // The two hot MARKET messages fold here, off the shared arms below: nothing journals either (the `journaled`
        // match says `false` to both), so each is the clock, the dead-man's freshness observe (both are liveness, the
        // comment below) and its fold. The shared arms' unwind cleanup keeps a drop flag per variant they move out of,
        // re-set before every call that can unwind (F0 2026-12-10, once `Event` carried a boxed error: 4 instructions
        // a quote and 1 a bar); a message folded here leaves the cleanup nothing to owe.
        match msg {
            // The quote and its number are read where the message holds them: a quote moved out was a copy of its 56
            // bytes per message, and a number read at the pattern held a register across the calls below (F0
            // 2026-12-14, tick-core-msg: +1 instr a quote). A quote owns nothing to drop, so the spent message is
            // forgotten, not dropped.
            Ingest::Quote(QuoteUpdate { venue, symbol, ref quote, ref lane }) => {
                let now_all = self.stamp_clock();
                if self.rare & RARE_DEADMAN != 0 {
                    self.observe_deadman(now_all);
                }
                self.fold_quote(lane.index(), venue, symbol, quote);
                // nothing leaks: the `needs_drop` guard above this impl
                std::mem::forget(msg);
                return;
            }
            Ingest::BarClose(update) => {
                let now_all = self.stamp_clock();
                if self.rare & RARE_DEADMAN != 0 {
                    self.observe_deadman(now_all);
                }
                // A bar of an INPUT series no mount hears (decision 0271's live half, `runtime/mount/inputs.rs`) is the inputs'
                // alone, as the `BarSeed` arm below says: one bit (`RARE_INPUTS`) on a core whose mounts read no input.
                // Its fold is out of line (`input_bar_closed`) and takes the update WHOLE: the bar is not moved out
                // before a branch (the note below). The update it takes is put together again HERE, in the rare
                // branch, from its fields: handed `update` itself, the call cost every bar two stack stores and a
                // reload ahead of this test (perf 2026-12-25, `core-msg`: 3 instr/bar).
                if self.rare & RARE_INPUTS != 0 && self.input_only(&update.key()) {
                    let BarUpdate { venue, symbol, interval, bar, sides, lane } = update;
                    self.input_bar_closed(BarUpdate { venue, symbol, interval, bar, sides, lane });
                    return;
                }
                let id = self.bar_series_id(update.lane, update.key());
                // A LIVE MOMENT (decision 0307, `moment.rs`): on a core whose venues hold one series each and whose
                // mounts read no input, nothing can close with a bar (and no moment ever opens), so it is its moment
                // alone, folded now; any other is assembled. The bar moves out of the box inside each arm: moved
                // before the branch, it was copied twice per bar (F0 2026-12-05, `core-msg`: 13 instr/bar).
                if self.rare & RARE_ASSEMBLE_MOMENTS == 0 {
                    self.fold_moment_one(id, Cow::Owned(update.bar), update.sides.as_deref());
                } else {
                    let BarUpdate { bar, sides, .. } = update;
                    self.assemble_bar(id, bar, sides);
                }
                return;
            }
            _ => {}
        }
        let now_all = self.stamp_clock();
        // DEAD-MAN'S SWITCH freshness observe (trading-hardening): the ONE cheap per-message store —
        // record `now_all` as the freshest data/event ingest ts, so the boundary sweep can tell how
        // long the feed has been silent. Gated on the switch being armed (one test of `RARE_DEADMAN`),
        // so when disabled (default) this is a single bit test, no store, no
        // log, no allocation — the `p99 < 10µs` fold stays byte-identical. Only genuine liveness
        // messages advance it: venue events + market data (quote/trade/book/mark/closed-bar), NEVER
        // control (Command), the periodic waker (Watchdog), a health-status change (StreamStatus), a
        // trade-link transition (ExecLink), or
        // a historical bar SEED (BarSeed).
        if self.rare & RARE_DEADMAN != 0
            && matches!(
                msg,
                Ingest::Event(_)
                    | Ingest::GatewayEvent(_)
                    | Ingest::Market
                    | Ingest::BarClose(_)
                    | Ingest::CountBarClose { .. }
                    | Ingest::Quote(_)
                    | Ingest::Trade(_)
                    | Ingest::Book(_)
            )
        {
            self.observe_deadman(now_all);
        }
        // WRITE-AHEAD JOURNAL (spec §A): journal the exec-lane message HERE — after the wall-clock
        // stamp, BEFORE the `match msg` fold below — so a crash mid-fold still finds the message on
        // disk and replays it. `append_command` serializes `&msg` by BORROW (no clone on the p99<10µs
        // hot path; the `match msg` below still owns and consumes it); the returned seq is unused.
        // Only exec-lane verbs are journaled — market/bar/tick lanes are not command state.
        // `Command::Shutdown` never reaches here (intercepted in `handle`); it gets a Snapshot, not a
        // Command. The whole hook is skipped (one test of `RARE_JOURNAL`) when journaling is off.
        // The cadence SNAPSHOT decision is deferred to AFTER the fold (tail of this fn) so a snap
        // reflects THIS message's effect; only the append + counter bump (the durability write-
        // ahead) run here, before the `match msg` fold. `journaled` is captured now (it gates the
        // after-fold snap to the same exec-lane messages) because `match msg` below consumes `msg`.
        let journaled = self.rare & RARE_JOURNAL != 0
            && match msg {
                // The hot Event arm stays FIRST (one discriminant test, exactly as before).
                Ingest::Event(_) => true,
                // A gateway event is a venue event like the one above: journaled, as ONE record with its
                // cursor (journal v18), unless the ring redelivered it (see `gateway_redelivered`: a
                // record the fold below skips must not be journaled either, or a replay would fold
                // it). Placed AFTER the hot arm on purpose.
                Ingest::GatewayEvent(ref g) => !self.gateway_redelivered(g),
                // Runtime mount/unmount (split-plane B5) is deliberately NOT journaled: it is
                // session TOPOLOGY, not order state. The mount-less replay core has no
                // `strategy_factory` and could never re-resolve a strategy, so a journaled mount
                // would replay as a refusal note — a divergence, not a restore. Restart survival
                // is instead DAEMON-LEVEL STATE (documented on `Command::MountStrategy` too): the
                // mount arm records the spec in the `crate::mount_topology` sidecar (gated on
                // `state_dir`, atomic rewrite, unmount removes it) and the composition root
                // replays that file at startup through this same command path — so the journal's
                // replay determinism fence stays over exactly what re-folds, while the journal's
                // own `StrategySubmit` records still carry the mount id for attribution. The
                // unmount's cancels are replay-neutral exactly like `latch_mount`'s: the venue's
                // authoritative `OrderCanceled` is journaled as its own `Ingest::Event` and
                // replays independently.
                //
                // `ResumeVenue` is the same kind of fact: it releases the link dead-man's overlay,
                // which the journal never held and a replay core could not re-apply (decision 0180).
                //
                // `CancelReconcileOrder` (decision 0196, rule (b)) is the same kind of fact: it reads the
                // held-row store (which a replay never rebuilds), sends one venue cancel and folds
                // nothing, so there is nothing for a replay to re-apply.
                //
                // `UnlatchMount` (decision 0239) is a mount-topology fact too: the replay core has no mount to
                // un-latch, and a new journaled variant is one a build from before it cannot parse. It is
                // durable through the `Snapshot` its arm writes (`JournalSnapshotMountAttribution::latched` and `loss_base`).
                // `ResumeMount` (decision 0305) likewise: the stop it lifts is durable through the `Snapshot` its arm
                // asks for (`JournalSnapshotMountAttribution::stopped`), and a replay core runs no policy.
                Ingest::Command(
                    Command::MountStrategy(_)
                    | Command::UnmountStrategy { .. }
                    | Command::ResumeVenue { .. }
                    | Command::CancelReconcileOrder(_)
                    | Command::UnlatchMount { .. }
                    | Command::ResumeMount { .. },
                ) => false,
                // An admission stating a conversion rate that is not a finite number is refused by the
                // engine below and is NOT journaled: `serde_json` writes the NaN as `null`, which a
                // replay reads back as no rate at all, and a symbol with no rate and no currency is
                // admitted at par. The live run and the replay must refuse the same commands, so the
                // command that would differ never reaches the journal (`states_non_finite_rate`).
                Ingest::Command(Command::AdmitSymbol(ref a)) if a.states_non_finite_rate() => false,
                // An account-scoped state or hold that would change NOTHING (an unknown or stopped
                // account, a release with no hold, a state the engine already holds) is not journaled:
                // it would stamp the segment format 21 and close the rollback door for nothing, and a
                // replay core, which has no retirement, could fold what this core refused
                // (`account_command_lands`). Per COMMAND, never reached by the hot Event arm above.
                Ingest::Command(
                    ref c @ (Command::SetAccountTradingState { .. } | Command::HoldAccount { .. }),
                ) => self.account_command_lands(c),
                // A node-wide word a faulted core refuses (`set_trading_state`) is not journaled either: a replay
                // core has no fault and would apply it, so a restart would come back reopened.
                Ingest::Command(Command::SetTradingState(st)) => !self.reopens_a_faulted_core(st),
                Ingest::Command(_) => true,
                // Pure waker: journaled only when a state-mutating wall-clock sweep can ride it
                // (see `journal_waker_records`). One bool read; nothing else on this path moved.
                Ingest::Watchdog => self.cold.journal_waker_records,
                Ingest::Market
                | Ingest::BarSeed(_)
                | Ingest::BarClose(_)
                | Ingest::CountBarClose { .. }
                | Ingest::CountBarSeed { .. }
                | Ingest::Quote(_)
                | Ingest::Trade(_)
                | Ingest::Book(_)
                | Ingest::StreamStatus(_)
                | Ingest::Flow(_)
                | Ingest::DataDelay(_) => false,
                // A venue's funding RATE is market data: what a paper engine books from it is journaled
                // as its own `Event::Funding` record (`runtime/funding.rs`), so a replay needs no rate.
                Ingest::FundingRate(_) => false,
                // A trade-link transition is a transport fact about THIS process's connection, not
                // order state: not journaled (the twin of `StreamStatus` above), so a restart begins
                // with every link presumed up until its client discloses otherwise.
                Ingest::TradeLink(_) => false,
                // A trading-status fact moves the status cache, never an engine's state: its twin, not journaled
                // (`runtime/safety/trading_status.rs`), so a restart starts without it until its producer says it again.
                Ingest::TradingStatusFact(_) => false,
                // An account change carries a live engine, not data: session TOPOLOGY like a runtime mount, never
                // journaled (it could not be serialized). The `Snapshot` it writes at its end is what carries
                // the new engine into the journal (`account_change.rs`).
                Ingest::Accounts(_) => false,
                // A sandboxed strategy's reply carries a closure, not data; the orders it applies are
                // journaled at the drain as `StrategySubmit`, which is what a replay re-applies.
                Ingest::MountReply(_) => false,
                // A perp-metrics seed is an input's: nothing of an input is journaled (`runtime/mount/inputs.rs`).
                Ingest::PerpMetricSeed(_) => false,
            };
        if journaled {
            self.journal_command(now_all, &msg);
        }
        match msg {
            Ingest::Event(event_value) => self.fold_venue_event(event_value, now_all, None),
            // A venue event that came over a gateway's trade link (journal v18). Journaled above as
            // ONE record with its cursor; folded here by the SAME helper as the arm above, so the two
            // doors cannot disagree about a venue event. The cursor is bookkeeping for the next `Snapshot`
            // and the next resume, never fold input: it touches no engine state.
            //
            // ⚠ A REDELIVERY (same epoch, `seq` at or below the held cursor) is dropped whole, before
            // the journal and the fold: the engines dedup fills by trade id, but a funding payment is
            // a bare `+=`, an `AccountState` overwrites, and the journal and `exec_fill` would
            // each hold the event twice. The gate sits on this arm only; the hot `Event` arm pays
            // nothing for it.
            Ingest::GatewayEvent(g) => {
                if self.gateway_redelivered(&g) {
                    tracing::debug!(
                        target: "vike_core::core",
                        route_key = %g.route_key,
                        gateway_epoch = g.cursor.gateway_epoch,
                        seq = g.cursor.sequence,
                        "gateway event redelivered at or below the held cursor: dropped"
                    );
                } else {
                    let GatewayEvent { event, route_key, cursor } = *g;
                    self.note_gateway_cursor(route_key, cursor);
                    // The ring's account rides into the fold: it routes a FOREIGN fill
                    // (`route_event_via`), and nothing else reads it past the cursor above.
                    self.fold_venue_event(event, now_all, Some(route_key));
                }
            }
            Ingest::Command(cmd) => {
                match cmd {
                    Command::Order(mut intent) => {
                        // An operator's order is stamped at the core's clock, and its cancel or modify the
                        // registry cannot act on is said out loud, never accepted in silence. Only HERE (the
                        // external command path): a strategy's order keeps its drain's stamp, and its cancel
                        // of a registry-less order, lowered by `apply_intent_routed`, stays quiet. A cold
                        // command, off the fold.
                        let now = self.enter_operator_order(&mut intent);
                        self.apply_intent(intent, now);
                    }
                    // A journal replay's order, or a held order's release (`held_release.rs`, the one
                    // live sender), lowered onto the engine its route key names. Out of line and cold,
                    // like the other rare verbs below.
                    Command::OrderOn(o) => self.apply_routed_order(*o),
                    // One step of an EMULATED order (`emulated.rs`): sent by the live core's own boundary
                    // drive, re-applied by a replay core. Cold, per child verb.
                    Command::Emulated(step) => self.apply_emulated_step(*step),
                    // One step of a strategy's REBALANCE (`rebalance.rs`): sent by the live core's own boundary drive,
                    // re-applied by a replay core; the book's one writer. Cold, per transition.
                    Command::Rebalance(step) => self.apply_rebalance_step(*step),
                    // Live-parameter plane (audit co8): route a typed params update to ONE mount (the
                    // one `mount_id` names, else the sole mount on (venue, symbol, interval); an
                    // ambiguous update is refused with a note) and run its `on_strategy_params`
                    // hook — a running strategy is re-tuned WITHOUT unmounting (which would lose
                    // queue position). A RARE control command (a GUI/operator re-tune), NOT a market
                    // message, so it is off the p99<10µs event fold; it touches NO OMS state (only
                    // the mounted strategy's tunables + any orders that hook buffers, drained the one
                    // live path).
                    Command::UpdateParams(u) => self.drive_strategy_params(&u),
                    // The operator's node-wide state (the venue-scoped link halts keep their say
                    // over a venue whose link is still down). A cold control verb, off the fold.
                    Command::SetTradingState(st) => self.set_trading_state(st),
                    // ONE account's state (the stricter of it and the node's floor wins; a link-held
                    // engine is skipped). Journaled like the node-wide word, per COMMAND (rare), off the
                    // fold: this arm runs for an operator verb or an account-watcher edge only.
                    Command::SetAccountTradingState { route_key, state } => {
                        self.set_account_trading_state(route_key, state)
                    }
                    // The account watcher's closing-only hold of a kept-up lane twin: a floor a node-wide
                    // word cannot loosen. Same posture: per command, journaled, off the fold.
                    Command::HoldAccount { route_key, hold } => self.hold_account(route_key, hold),
                    // The operator's `resume-venue` (decision 0180): ONE venue's link-dead-man halt,
                    // and nothing else. A cold control verb, off the fold; not journaled (above).
                    Command::ResumeVenue { venue, force } => self.resume_venue(venue, force),
                    // LIVE per-symbol leverage change — write the target venue's engine's
                    // `initial_margin_by_symbol` (rare operator/GUI verb; off the hot fold).
                    //
                    // ⚠ Deliberately `venue`, not `route_key`, and deliberately a FAN-OUT rather
                    // than `engine_index_for_route_key`: this is the one command in this file that
                    // already addresses ENGINES BY VENUE and applies to every match. Identical
                    // today (one engine per venue), and left alone because the operator's verb is
                    // genuinely venue-shaped — `MarginUpdate` has no field that could name one
                    // account of two. Wiring a second account has to decide what "set binance
                    // leverage" means before this site can move; guessing now would silently pick
                    // one of the two accounts, which is worse than the fan-out.
                    Command::SetMargin(u) => self.set_margin(*u),
                    // ADMIT one symbol into ONE account's engine (decision 0173): rare, off the hot fold,
                    // journaled like every command so a replay re-applies it with the facts it carries.
                    // Addressed by ROUTE KEY, not `SetMargin`'s venue fan-out: admitting a symbol into
                    // every account of an exchange would grant a permission nobody named.
                    //
                    // The same record GIVES a symbol back when it states `release` (decision 0205): one
                    // record shape for both, because a build from before the key must still read the
                    // journal (`SymbolAdmission::release`'s note); the engine decides what it may release.
                    Command::AdmitSymbol(a) if a.release => self.release_symbol(&a),
                    Command::AdmitSymbol(a) => {
                        match self.engine_index_for_route_key(a.route_key) {
                            None => {
                                self.say_routing(NoteCoreRouting::AdmitNoEngine {
                                    account: a.route_key,
                                });
                            }
                            Some(engine_index) => {
                                let outcome = self.engine_mut(engine_index).admit_symbol(&a);
                                // a series' moment plan reads whether its engine takes its symbol (`runtime/plans.rs`)
                                self.move_plans();
                                match outcome {
                                    vike_execution::AdmitOutcome::Refused(why) => {
                                        tracing::warn!(
                                            target: "vike_core::core",
                                            route_key = %a.route_key,
                                            symbol = %a.symbol,
                                            why,
                                            "AdmitSymbol REFUSED"
                                        );
                                        self.say_routing(NoteCoreRouting::AdmitRefused {
                                            symbol: a.symbol.clone(),
                                            account: a.route_key,
                                            why,
                                        });
                                    }
                                    vike_execution::AdmitOutcome::Admitted => {
                                        tracing::info!(
                                            target: "vike_core::core",
                                            route_key = %a.route_key,
                                            symbol = %a.symbol,
                                            "symbol admitted"
                                        );
                                        self.say_routing(NoteCoreRouting::Admitted {
                                            symbol: vike_marketdata::Symbol::new(&a.symbol),
                                            account: a.route_key,
                                        });
                                        // the new row may be a mount's own symbol's grid (`grid_moved`)
                                        self.grid_moved();
                                        // A labelled account now trades a symbol its venue's quotes must
                                        // also reach (`rebuild_admitted_fanout`).
                                        self.rebuild_admitted_fanout();
                                        // …and the value it books the symbol by may be new.
                                        self.rebuild_leg_values();
                                    }
                                    // A refresh may restate the value, and the mount's own symbol may
                                    // have been declared quoted in another currency, or its grid moved
                                    // (decision 0337, `grid_moved`).
                                    vike_execution::AdmitOutcome::Refreshed
                                    | vike_execution::AdmitOutcome::Mounted => {
                                        self.grid_moved();
                                        self.rebuild_leg_values()
                                    }
                                }
                            }
                        }
                    }
                    Command::ReconcileReports(reports) => {
                        self.reconcile_reports(*reports);
                    }
                    Command::ConfirmReconcile(id) => {
                        self.confirm_reconcile(id);
                    }
                    // The operator's `recon cancel <id>` (decision 0196, rule (b)): ONE cancel for
                    // the order one held `UnknownOrder` row names. A cold control verb, off the
                    // fold; not journaled (above).
                    Command::CancelReconcileOrder(id) => self.cancel_reconcile_order(id),
                    // RUNTIME strategy mount/unmount (split-plane B5) — occasional operator verbs,
                    // off the p99 event fold (the `UpdateParams` argument verbatim). Every failure
                    // is a REFUSAL note in recent-events, never a panic: unlike spawn-time
                    // assembly, a running core must keep trading through a bad mount request.
                    Command::MountStrategy(spec) => {
                        self.mount_strategy_runtime(*spec);
                    }
                    Command::UnmountStrategy { controller_id } => {
                        self.unmount_strategy_runtime(&controller_id);
                    }
                    // The operator's `trade strategy reset-budget` (decision 0239): clear ONE mount's budget latch when
                    // it is flat and quiet, re-arming its loss budget from where it stands. A cold control
                    // verb, off the fold; not journaled (above), durable through the `Snapshot` it writes.
                    Command::UnlatchMount { mount_id } => self.unlatch_mount(mount_id.name()),
                    // The operator's `trade strategy resume` (decision 0305): run again ONE mount its not-active
                    // policy stopped. Cold, off the fold, not journaled (above).
                    Command::ResumeMount { mount_id } => self.resume_mount(mount_id.name()),
                    Command::Shutdown => unreachable!("handled in handle()"),
                }
                self.hot.dirty = true;
            }
            Ingest::Market => self.drain_market(),
            // A bar of an INPUT series no mount hears (decision 0271's live half, `runtime/mount/inputs.rs`) is
            // the inputs' alone: it fills no paper order, moves no mark, fires no conditional and steps no
            // strategy, because a higher timeframe's range spans prices from before the orders resting
            // now; a SHORTER one is its symbol's main series and takes the arms below (`input_only`). One
            // bit (`RARE_INPUTS`) on a core whose mounts read no input.
            Ingest::BarSeed(seed)
                if self.rare & RARE_INPUTS != 0 && self.input_only(&seed.key()) =>
            {
                let key = seed.key();
                let BarSeed { bars, .. } = *seed;
                self.feed_inputs(&key, &bars);
                self.release_complete_moments();
                self.hot.dirty = true;
            }
            Ingest::BarSeed(seed) => {
                let key = seed.key();
                let BarSeed { bars, .. } = *seed;
                // …and one a mount trades is an input of another mount too.
                if self.rare & RARE_INPUTS != 0 {
                    self.feed_inputs(&key, &bars);
                }
                let id = self.series_id(key);
                let series = &mut self.hot.bars[id];
                series.seed(bars);
                series.forming = None; // the live stream refreshes it
                self.release_complete_moments();
                self.hot.dirty = true;
            }
            // Folded at the top of this fn, which returns: never here.
            Ingest::BarClose(_) | Ingest::Quote(_) => {}
            // A TRADE-COUNT bar or seed (decision 0315): one arm, out of line (`count_ingest`); a bar is a moment alone.
            msg @ (Ingest::CountBarClose { .. } | Ingest::CountBarSeed { .. }) => {
                self.count_ingest(msg)
            }
            // A trade print rides inline in the message (no box allocated on the feed's thread and freed here) and is
            // moved out of it as the boxed one was. Here, on the shared arms, not beside the quote at the top: a third
            // arm there made the trade the switch's fall-through and cost every quote a taken jump; and the arm keeps
            // the boxed arm's shape (its body in line, its update moved out), because each other shape tried (read in
            // place, out of line) moved `dispatch`'s registers and cost every quote or book an instruction (callgrind,
            // 2026-12-17).
            Ingest::Trade(tu) => {
                let TradeUpdate { venue, symbol, trade, lane } = tu;
                // the pair's tick row (`runtime/tick_rows.rs`), at the number the trade carries: its account and kept
                // slots, read by number
                let row = self.tick_row(lane.index(), venue, symbol);
                let px = trade.price;
                let ts = trade.timestamp;
                // the print into its account's both stores through one door, before anything reads it
                self.write_tick_price(row, vike_execution::price_board::TickPrice::Trade(px), ts);
                if self.rare & RARE_ADMITTED_FANOUT != 0 {
                    self.fan_out_trade(venue, symbol, px, ts);
                }
                // the paper books' impact context (`trade_paper_books`): it judges no order. One bool on a node with
                // no paper engine (every live node)
                if self.hot.any_paper_engine {
                    self.trade_paper_books(row, px, trade.size, ts);
                }
                self.drive_strategy_tick(row, px, px, ts, crate::emulator::TradeTick, |s, ctx| {
                    s.on_tick_trade(ctx, &trade)
                });
            }
            Ingest::Book(bu) => {
                // `book` is an `Arc<L2Book>` (perf audit finding #1): every read below and the
                // `&L2Book` handed to `on_l2_book` reach through `Deref`, and the drop at the
                // end of this arm is a refcount DECREMENT — not the full two-`BTreeMap` teardown
                // a by-value book cost this thread, the one the `p99 < 10µs` gate measures.
                // The producing pump keeps folding into the same allocation via `Arc::make_mut`.
                let BookUpdate { venue, symbol, book, lane } = *bu;
                // the paper books that fold L2 books take it first, as the simulator's replay applies a book before
                // its hook: one masked byte on a node with none (`CoreCold::paper_book_engines`' bit)
                if self.rare & RARE_PAPER_BOOKS != 0 {
                    self.l2_book_paper_books(lane.index(), venue, symbol, &book);
                }
                // A two-sided top is needed to mark/price the step; a one-sided/empty book has
                // no top, so the strategy sees the next (fuller) update (v1 simplification).
                // The derived TOP, read once. Sizes are bound too (they used to be discarded)
                // because the cross-venue reference lane below delivers a full `TickQuote`: a
                // maker sizing against the reference venue's displayed depth needs them, and a
                // book's derived L1 must be indistinguishable from that venue's native L1.
                let top = (book.best_bid(), book.best_ask());
                if let (
                    Some(L2BookLevel { price: bid, .. }),
                    Some(L2BookLevel { price: ask, .. }),
                ) = top
                {
                    // the core clock, which no order the paper books' fold above lowered moves (an engine's it does)
                    let now = self.core_clock();
                    // the pair's tick row (`runtime/tick_rows.rs`), as the quote arm's
                    let row = self.tick_row(lane.index(), venue, symbol);
                    // the top into its account's both stores through one door, before anything reads it
                    let price = vike_execution::price_board::TickPrice::Quote { bid, ask };
                    self.write_tick_price(row, price, now);
                    if self.rare & RARE_ADMITTED_FANOUT != 0 {
                        self.fan_out_quote(row, bid, ask, now);
                    }
                    // a book's top ranks last in an armed book's lane order (`crate::emulator::LaneOrder`): batched, and
                    // stamped `now`, the core's clock, never the venue's. The book is lent by its `Arc`
                    // (`LiveBroker::shared_l2_book`), so a hearer that keeps it (a sandboxed mount) copies no level here:
                    // once per book, out of line (`drive_book_tick` says why there).
                    self.drive_book_tick(row, bid, ask, now, &book);
                    // The cross-venue REFERENCE lane (xEMM) — the book twin of the quote arm's
                    // call above. A foreign venue's L2 is delivered as its DERIVED L1, not as an
                    // `L2Book`: `L2Book` carries neither a venue nor a symbol
                    // (`vike_marketdata::orderbook`), so a strategy handed two venues' books could not
                    // attribute them, and stamping either onto that journaled serde payload would
                    // be a wire change. The touch is what a reference-priced maker consumes anyway.
                    if self.rare & RARE_MOUNT_REF != 0
                        && let (
                            Some(vike_marketdata::L2BookLevel { price: bb, qty: bq }),
                            Some(vike_marketdata::L2BookLevel { price: ba, qty: aq }),
                        ) = top
                    {
                        self.drive_strategy_reference_quote(row, bb, ba, bq, aq, now);
                    }
                }
            }
            // audit C3 + co6: the watchdog SWEEP now runs at the drain-loop boundary, driven by the
            // `TimerWheel` (see `run` + `drive_due_timers`), NOT here. This message is kept
            // purely as the periodic WAKER (the OS thread injects it so an idle core reaches the
            // boundary on cadence) — and it is still JOURNALED (the `matches!` above), which is what
            // keeps a watchdog session's journal refused for replay (`replay.rs`), preserving the
            // existing "watchdog sweep is not a deterministic function of the journal" exclusion.
            Ingest::Watchdog => {}
            // Feed-health status CHANGE (net-hardening §B) — an OCCASIONAL control event (the
            // producer fires it only on a StreamStatus transition), so this is NOT the per-tick
            // hot path. Touches NO OMS fold: it only runs the mounted strategy's on_feed_status
            // hook + drains any orders that hook buffered (e.g. a "pull my quotes" mass_cancel)
            // through the one live path.
            // Cold and out of line (`note_stream_status`), as the dispatch's other control arms.
            Ingest::StreamStatus(su) => self.note_stream_status(*su),
            // An account's TRADE LINK went down or came back (`vike_execution::TradeLinkUpdate`) — an
            // OCCASIONAL control event, fired only on a transition. Touches NO OMS fold and runs no
            // strategy hook: it files the link's state for the stuck-order watchdog, which defers an
            // account's pre-ack orders while the link is down (`runtime/safety/execution_link.rs`). Not
            // journaled, and it never advances the silence dead-man's freshness (see the `matches!`
            // at the top of this fn).
            Ingest::TradeLink(u) => self.note_execution_link(*u, now_all),
            // A fact only the host knows (the HALT file, a venue path, orders held, a first pass owed), sent on a
            // transition: it moves the trading-status cache and nothing else (`runtime/safety/trading_status.rs`). Cold,
            // out of line.
            Ingest::TradingStatusFact(fact) => self.note_trading_status_fact(fact),
            // Decision 0169: an account became active while the process runs. A COLD control message
            // (once per account start), applied between two messages so the events queued behind it
            // fold into an engine that exists; touches no existing engine (`account_change.rs`).
            Ingest::Accounts(change) => self.apply_account_change(*change, now_all),
            // Per-side FLOW-TOXICITY update (RTDS wallet-toxicity guard) — an OCCASIONAL control
            // event (the producer fires it at toxicity cadence, not per market message), so this is
            // NOT the per-tick hot path. Touches NO OMS fold: it only runs the mounted strategy's
            // on_flow_toxicity hook + drains any orders that hook buffered through the one live path. The
            // exact twin of the StreamStatus arm above.
            Ingest::Flow(fu) => self.note_flow(*fu),
            // A stream's delay label CHANGED (decision 0140) — an OCCASIONAL control event (the
            // producer fires it when the label is first known and on each change, never per market
            // message). Touches NO OMS fold and runs no strategy hook: it files the label for the
            // submit stamp and on the pair's mounts (`runtime/data_delay.rs`). Nothing logged here.
            Ingest::DataDelay(du) => self.note_data_delay(*du),
            // A venue's public funding rate (about a second per perpetual, never per trade): a PAPER
            // engine's funding clock, and the settlement it passed booked as a journaled funding event.
            // Out of line and cold (`runtime/funding.rs`); a live engine is never charged from it.
            Ingest::FundingRate(fu) => self.note_funding_rate(*fu),
            // A sandboxed strategy's answer to one hook (decision 0273 item 3): a COLD control message, one
            // per answered hook, applied as that mount's own orders through the drain (`hooks.rs`).
            Ingest::MountReply(reply) => self.apply_mount_reply(*reply),
            // A perpetual's perp-metrics rows the host read again (decision 0328, verdict 4): a COLD timer message, filed
            // into the mount inputs that read them and nothing else (`runtime/mount/inputs.rs`).
            Ingest::PerpMetricSeed(seed) => self.feed_perp_metrics(*seed),
        }
        // CADENCE SNAPSHOT (spec §A): taken AFTER the fold above so the snap reflects THIS message's
        // effect. Taken before (as the write-ahead append is), a cadence snap would omit the just-
        // journaled message while that message sits at a LOWER seq than the snap — and replay
        // (latest-Snapshot-wins, apply seq > snap) would silently drop it: a <=1-message loss on a
        // cadence-snap restore. `journaled` gates this to the same exec-lane messages the counter
        // tracks (never a market/bar/tick) and is false when journaling is off, so the disabled
        // path stays zero-overhead and byte-identical. The fills this message folded reach their mounts
        // first (`write_snap_after_delivery`), or the snap holds them in the account and not in the mount.
        // The test stays in line: behind a call of its own here, every call of the two early arms above re-set the
        // shared arms' drop flags first (F0 2026-12-23, tick-core-msg: +89 instructions a quote).
        if journaled
            && self.cold.journaled_since_snap
                >= self
                    .hot
                    .config
                    .journal
                    .as_ref()
                    .expect("journal is Some only when config.journal is (assemble_core)")
                    .snapshot_every
        {
            self.write_snap_after_delivery(now_all);
        }
    }

    /// **A closed bar of an INPUT series no mount hears** ([`Self::input_only`]; decision 0271's live half,
    /// `runtime/mount/inputs.rs`), the body of [`Self::dispatch`]'s `Ingest::BarClose` arm behind its test: the bar is
    /// the inputs' alone, so it is filed into them, steps a strategy whose step waited for it, may complete an open
    /// moment, and folds nothing else.
    ///
    /// How often: live, once per closed bar of an input series no mount hears (only a core whose mounts read inputs:
    /// a bigger timeframe kept as data). In a backtest never: its run does not enter `dispatch`, and a history core's
    /// one-message door reaches this only on a core that opened such an input.
    ///
    /// It takes the update whole and takes it apart here: the arm must not move the bar out before its branch (F0
    /// 2026-12-05, `core-msg`: 13 instr/bar).
    #[cold]
    #[inline(never)]
    fn input_bar_closed(&mut self, update: BarUpdate) {
        let key = update.key();
        let BarUpdate { bar, .. } = update;
        self.feed_inputs(&key, std::slice::from_ref(&bar));
        self.data_bar_closed(&key, &bar);
        // …which may be the input bar an open moment waits for (`moment.rs`)
        self.release_complete_moments();
        self.hot.dirty = true;
    }

    /// The dead-man's freshness observe ([`DeadManSilence::observe`]) of a liveness message at `now_all`:
    /// [`Self::dispatch`] tests [`RARE_DEADMAN`] first, so a core with the switch off calls nothing.
    #[cold]
    #[inline(never)]
    fn observe_deadman(&mut self, now_all: i64) {
        if let Some(dm) = self.cold.deadman.get_mut() {
            dm.observe(now_all);
        }
    }

    /// The `Command::SetMargin` arm, the operator's leverage pill: `symbol`'s initial-margin rate written into every
    /// engine of `venue` (`RiskLimits.initial_margin_by_symbol`, through the text's door
    /// `SymbolRows::set_initial_margin_named`). A symbol an engine books `Cash` (every symbol of a cash account,
    /// decision 0338; a spot pair on any) is margined at no less than 1x there
    /// (`vike_model::MarginMode::margin_rate_floor`, the floor the account's mount and its runtime admissions meet), so
    /// a rate below 1 lends a cash account nothing. Cold and out of line, as the dispatch's other control arms.
    #[cold]
    #[inline(never)]
    fn set_margin(&mut self, update: MarginUpdate) {
        let MarginUpdate { venue, symbol, initial_margin_requirement: rate } = update;
        for e in std::iter::once(&mut self.hot.engine)
            .chain(self.hot.extra_engines.iter_mut().map(|(_, e)| e))
            .filter(|e| e.venue == venue)
        {
            // shortcut: keyed on the symbol's BOOKED mode, so a pill on a symbol a cash account has not booked yet is
            // written raw (the engine holds no account-wide cash flag); floor by the account once one exists. No
            // sender reaches it today: `Command::SetMargin` has no wire form.
            let rate = e.account.default_margin_mode_of(&symbol).margin_rate_floor(rate);
            e.gate.limits.symbol_rows.set_initial_margin_named(&symbol, rate);
        }
    }

    /// The `Ingest::StreamStatus` arm: a feed-health status CHANGE (net-hardening §B), the link dead-man's one observe
    /// hook and the mounted pair's `on_feed_status`. Every name arrives typed ([`StreamStatusUpdate`]). Cold and out of
    /// line, as the dispatch's other control arms: a status is an occasional control event, and its body inlined into
    /// `dispatch` cost every market message there a register spill (measured, the F0 bench's `tick-core-msg` rows).
    #[cold]
    #[inline(never)]
    fn note_stream_status(&mut self, update: StreamStatusUpdate) {
        let StreamStatusUpdate { venue, symbol, stream, status } = update;
        // THE CONNECTION-STATE DEAD-MAN's ONE observe hook (M13). This arm — not the
        // tick/quote/trade/bar/book fold — is where the switch learns anything, which is
        // what keeps the p99<10µs core hop byte-identical: a status change is an
        // OCCASIONAL control event the producer fires only on a transition. Gated on
        // `is_some`, so a default core pays one `Option` branch on a message it already
        // pays a strategy dispatch for. A RECOVERY is the one thing worth a line: the
        // trip's own `warn!` lives in the sweep, and this is its `info!` twin.
        // A `Disconnected` of a price-only venue that holds nothing opens no window
        // (`link_window_may_open`: one `Option` test elsewhere, and only for a `Disconnected`);
        // it is REMEMBERED instead, and the sweep that finds the venue holding something opens
        // the window from it (`DeadManLink::remember_down`).
        // Every name arrived typed (`vike_execution::StreamStatusUpdate`): the source is read off the
        // word's arm, and the latch keys its windows by the typed names (`crates/vike-execution/src/link_deadman.rs`).
        let may_open = status != FeedStatus::Disconnected || self.link_window_may_open(venue);
        if let Some(ldm) = self.cold.link_deadman.as_mut() {
            let source = vike_venues::link_deadman::DeadManLinkSource::of(stream);
            let observed = if may_open {
                ldm.observe(venue, symbol, source, status, self.hot.engine.now_ms)
            } else {
                ldm.remember_down(venue, symbol, source);
                DeadManLinkObservation::Quiet
            };
            match observed {
                DeadManLinkObservation::Quiet => {}
                DeadManLinkObservation::Recovered => tracing::info!(
                    target: "vike_core::link_deadman",
                    %venue,
                    %symbol,
                    %stream,
                    ?source,
                    "LINK RECOVERED after a dead-man trip: the switch re-arms for the next \
                     outage, and a venue it halted is released at the next link sweep once \
                     none of that venue's links is down"
                ),
                // The key is NOT clear: another source still holds its own trip, so the
                // line above would be false. Say which source came back and that the key
                // is still tripped.
                DeadManLinkObservation::RecoveredWhileAnotherSourceStaysTripped => {
                    tracing::info!(
                        target: "vike_core::link_deadman",
                        %venue,
                        %symbol,
                        %stream,
                        ?source,
                        "LINK SOURCE RECOVERED after a dead-man trip, but another source of \
                         this venue/symbol is STILL tripped: only this source re-armed, and \
                         the venue stays halted until none of its links is down"
                    )
                }
            }
        }
        self.drive_strategy_feed_status(venue, symbol, status);
    }

    /// The `Ingest::Flow` arm: the mounted pair's `on_flow_toxicity`, the StreamStatus arm's twin. Cold and out of line, as
    /// [`Self::note_stream_status`] is and for its reason.
    #[cold]
    #[inline(never)]
    fn note_flow(&mut self, update: FlowUpdate) {
        let FlowUpdate { venue, symbol, flow } = update;
        self.drive_strategy_flow(venue, symbol, flow);
    }

    /// **One quote of `(venue, symbol)`** (the `Ingest::Quote` arm's whole fold, and the history stepper's tick door,
    /// `crate::history::CoreStepper::quote`): the account's price board, the venue's labelled accounts, the paper books
    /// it is the clock of, the mounts that hear it, then the cross-venue reference lane. `at` is the tick row asked
    /// first ([`Self::tick_row`]): the quote's stamped number, or the last row hit on the stepper's door.
    ///
    /// `inline(always)`: live path, runtime_latency only; the fold sat inline in `dispatch` until it moved here, and
    /// `dispatch` keeps the code it had. F0 2026-12-08 would take it out of line (with `tick_row`'s: tick-core -4,
    /// tick-core-msg -5 a quote), which waits for a runtime_latency A/B on the latency box.
    #[inline(always)]
    pub(crate) fn fold_quote(
        &mut self,
        at: usize,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        quote: &vike_marketdata::TickQuote,
    ) {
        // The pair's tick ROW (`runtime/tick_rows.rs`): the venue's sole-account engine when it takes the symbol, and
        // where that engine's board cell and account mark sit, read by number (no venue or symbol text compared).
        let row = self.tick_row(at, venue, symbol);
        let ts = quote.timestamp;
        // The quote into its account's both stores through ONE door (`write_tick_price`), FIRST: the paper books' fills on
        // it, a stop it fires and the strategies below all read the one price it says.
        let price =
            vike_execution::price_board::TickPrice::Quote { bid: quote.bid, ask: quote.ask };
        self.write_tick_price(row, price, ts);
        // The venue's LABELLED accounts that were admitted this symbol (decision 0174): the
        // venue's default engine is the only one the route above reaches. One bit
        // (`RARE_ADMITTED_FANOUT`) on every core that admitted nothing into a labelled account.
        if self.rare & RARE_ADMITTED_FANOUT != 0 {
            self.fan_out_quote(row, quote.bid, quote.ask, ts);
        }
        // The paper books' clock (decision 0285's amendment of 2026-11-16): a quote fills what it
        // reaches on a paper engine, before any strategy or stop hears it. One bool on a node with
        // no paper engine (every live node).
        if self.hot.any_paper_engine {
            self.quote_paper_books(row, quote.bid, quote.ask, ts);
        }
        self.drive_strategy_tick(
            row,
            quote.bid,
            quote.ask,
            ts,
            crate::emulator::QuoteTick,
            |s, ctx| s.on_tick_quote(ctx, quote),
        );
        // The cross-venue REFERENCE lane (xEMM): the same touch, delivered to any mount on
        // a DIFFERENT venue that declared this `(venue, symbol)` as a leg. Disjoint from
        // the tick lane above by construction (`Audience::Tick` and `Audience::Reference`
        // test the venue `==` and `!=`), so no mount is dispatched twice. `any_mount_ref`
        // is false for every runtime without a cross-venue mount, making this one bool
        // load on the fold.
        if self.rare & RARE_MOUNT_REF != 0 {
            self.drive_strategy_reference_quote(
                row,
                quote.bid,
                quote.ask,
                quote.bid_size,
                quote.ask_size,
                ts,
            );
        }
    }

    /// [`Self::fold_quote`] out of line, for a tick run's quote that is not plain
    /// (`crate::history::CoreStepper::run_quotes`): the run's plain loop keeps its registers to itself.
    #[inline(never)]
    pub(crate) fn fold_quote_rare(
        &mut self,
        venue: vike_model::Venue,
        symbol: vike_marketdata::Symbol,
        quote: &vike_marketdata::TickQuote,
    ) {
        self.fold_quote(self.hot.tick_row_last, venue, symbol, quote);
    }

    /// **A PLAIN quote of a tick run** (`crate::history::CoreStepper::run_quotes`), taken while the run's word
    /// ([`Self::run_quote_owes`]) is zero, of the run's tick row `row`: [`Self::fold_quote`]'s steps with every gate the
    /// word has read left out and each step written here, with no frame of its own. The quote's price into its account
    /// (`write_tick_price`); the primary's paper book takes it (`quote_paper_books`: no other engine); each hearer steps
    /// (`tick_step_plain`, the account valued afresh, as a tick step values it). The moment the quote stops being plain
    /// (the book made an event on it, a strategy buffered an order), its rest is [`Self::quote_plain_rest`]'s, today's
    /// fold from that point, and the answer is `false`: the run then folds the boundary and the deadlines as after any
    /// quote. `true`: the quote stayed plain and left the word zero.
    pub(crate) fn fold_quote_plain(
        &mut self,
        row: usize,
        quote: &vike_marketdata::TickQuote,
    ) -> bool {
        let ts = quote.timestamp;
        debug_assert!(
            !self.run_quote_owes(row, self.hot.engine.now_ms),
            "a plain quote owes no rare work"
        );
        #[cfg(debug_assertions)]
        self.debug_check_tick_row(row);
        let price =
            vike_execution::price_board::TickPrice::Quote { bid: quote.bid, ask: quote.ask };
        self.write_tick_price(row, price, ts);
        // the paper books (`quote_paper_books`): with no other engine, the primary's alone; an event there (a fill on
        // the quote) makes the rest of the quote the rare one
        if !self.hot.tick_rows[row].paper.is_empty() {
            debug_assert_eq!(
                *self.hot.tick_rows[row].paper,
                [0],
                "a plain quote's book is the primary's"
            );
            let symbol = self.hot.tick_rows[row].symbol;
            self.hot.engine.client.on_tick_quote_key(symbol, quote.bid, quote.ask, ts);
            if self.hot.engine.client.has_events() {
                self.quote_plain_rest(row, quote, None);
                return false;
            }
        }
        // the hearers (`drive_strategy_tick`), at the mid their price reads
        let price = (quote.bid + quote.ask) / 2.0;
        let mut k = 0;
        while let Some(&slot) = self.hot.tick_rows[row].audience.get(k) {
            k += 1;
            if self.hot.mounts[slot].is_none() || self.mount_is_stopped(slot) {
                continue;
            }
            // (its equity valued when its strategy asks, `StepEquity`: most tick steps ask none)
            if !self.tick_step_plain(slot, row, price, quote) {
                self.quote_plain_rest(row, quote, Some(k - 1));
                return false;
            }
        }
        true
    }
}

/// One member of a moment, as a door hands it to [`CoreThread::fold_moment`] and as the fold carries it from phase to
/// phase, on the door's stack or in its buffer (the fold keeps no list of its own). A door fills the first three
/// ([`Self::new`]): the series' id in [`CoreHot::bars`], the bar (`Cow::Owned` a message's, stamped by the fold, or
/// a COPY of a stepped source's next bar, [`Self::stepped`], which never joins the history: the source advances over its
/// own), which the fold takes as it appends or replaces it, and the bar's QUOTE SIDES where quotes came
/// (`BarUpdate::sides`). The fold writes the rest, read by number.
pub(crate) struct MomentBar<'a> {
    pub(crate) id: usize,
    bar: Option<Cow<'a, Bar>>,
    sides: Option<&'a vike_marketdata::BarSides>,
    /// Whether P0 found the bar a new one to append: only such a member goes on past P0.
    appends: bool,
    /// Whether the bar is a COPY of a stepped source's next bar ([`Self::stepped`]): P2 advances the source over its
    /// own, read in place, so the copy never joins the history.
    copied: bool,
    /// The series' symbol handle, typed when it was filed (`CoreSeries::key`), set with [`Self::appends`]: every later
    /// phase names the series by it, the moment's one venue and its id, never by its series key. One word, so a member
    /// copies one word where the whole key would copy two fields.
    symbol: vike_marketdata::Symbol,
    /// The series' closed history with the bar LAST, lent to every step by refcount: `Some` once P3 found the venue's
    /// sole-account engine taking the bar, and only then does the member reach P5 and P6.
    history: Option<BarHistory>,
    /// The bar length of the bar the paper book of the member's `(venue, symbol)` took in P1, its own or a shorter
    /// interval's, or the span that ends the book's last bar at this moment's close when it took none
    /// ([`CoreThread::book_width`]): what P7 stamps a `fill = "close"` order of a mount on this series by.
    pub(crate) book_ms: i64,
}

impl<'a> MomentBar<'a> {
    /// Series `id`'s closed `bar` and its quote `sides`, as a door hands them (no bar: a member that folds nothing).
    pub(crate) fn new(
        id: usize,
        bar: Option<Cow<'a, Bar>>,
        sides: Option<&'a vike_marketdata::BarSides>,
    ) -> Self {
        let symbol = vike_marketdata::Symbol::default();
        MomentBar {
            id,
            bar,
            sides,
            appends: false,
            copied: false,
            symbol,
            history: None,
            book_ms: 0,
        }
    }

    /// Series `id`'s member from a STEPPED source, a copy of its next `bar` (`crate::history::CoreStepper::moment`):
    /// it borrows nothing, so the stepper keeps its members' buffer from moment to moment with no lifetime to change.
    pub(crate) fn stepped(id: usize, bar: Bar) -> MomentBar<'static> {
        let symbol = vike_marketdata::Symbol::default();
        let bar = Some(Cow::Owned(bar));
        MomentBar {
            id,
            bar,
            sides: None,
            appends: false,
            copied: true,
            symbol,
            history: None,
            book_ms: 0,
        }
    }

    /// Whether the member went on past P0 (its bar is a new one of a filed series).
    pub(crate) fn appends(&self) -> bool {
        self.appends
    }
}

/// What a HISTORY RUN's step reads of its series that only a cold writer moves (`runtime/plans.rs`, decision 0308): the
/// series' moment plan (its account and the position of its book in the account's client, `CoreThread::series_account` and
/// `CoreThread::series_book`) and its row of the bar lane's table (the mounts that hear it, `CoreThread::bar_hearer`),
/// each hearer with what its step reads of its slot (`StepHearer`: its stop, its step plan, whether it lends extras),
/// as they stood at plan generation `at`, and asked of them again at a step's first read after the generation moved
/// ([`CoreThread::run_plan`]). So a step reads them by number from the run, where a moment asks each table per bar.
/// Beside them, the cell index the step's closing price was last written at for the account (`mark`, what a moment
/// keeps on the series, `CoreSeries::mark_slots`): a step's P3 reads no series for it (`CoreThread::run_mark`).
pub(crate) struct RunPlan {
    at: u64,
    account: Option<usize>,
    book: usize,
    hearers: Box<[StepHearer]>,
    mark: vike_execution::price_board::BarCloseSlots,
    /// Whether the rows above let a step take the PLAIN path ([`CoreThread::fold_run_plain`]): the primary engine
    /// takes the series, and every hearer trades on it with no tail (no `fill = "close"`, no step hook),
    /// no declared tables and no inputs. Read off the rows, so it moves with them.
    plain: bool,
}

impl RunPlan {
    /// A plan of no generation (the core's starts at 1): the run's first step asks the tables.
    pub(crate) fn stale() -> Self {
        RunPlan {
            at: 0,
            account: None,
            book: usize::MAX,
            hearers: Box::default(),
            mark: Default::default(),
            plain: false,
        }
    }
}

/// One member of a HISTORY RUN's moments (`crate::history::CoreStepper::run`), held by the run for all of it, where a
/// moment's door hands a [`MomentBar`] per moment: the series' id, its history lent to every phase with the step's bar
/// LAST, and what the run resolved once while the members' ranks stand ([`CoreThread::rank_run`]). It borrows nothing:
/// its history is a refcount of the series' source, taken once per run, so the run's list is built once and changes no
/// lifetime, and a step copies its bar out of it once ([`Self::bar`]; a moment's door copies each bar for the same
/// reason, [`MomentBar::stepped`], as it builds its list per moment). No member has another interval of its symbol filed
/// beside it (`CoreSeries::siblings`: such a run steps moment by moment, `crate::history::CoreStepper::run`), so each
/// member's bar is its symbol's paper book's and the one P5 judges its arms on.
pub(crate) struct RunMember {
    pub(crate) id: usize,
    /// The series' history over the source the run holds, made the series' own history with its next bar last at each
    /// step (the run's own position, `BarHistory::step_on`), so no refcount moves per step.
    pub(crate) history: BarHistory,
    /// The step's bar, the last of [`Self::history`], taken once a step where each phase would read it again: what
    /// every phase reads, and lends.
    pub(crate) bar: Bar,
    /// The series' bar length (`CoreSeries::bar_ms`): when its next bar closes.
    pub(crate) bar_ms: i64,
    /// The series' plan rows, as the run keeps them.
    plan: RunPlan,
    /// The series' instrument, typed when it was filed.
    pub(crate) key: vike_model::InstrumentKey,
    /// Whether P3 took this step's bar (its account took it): only then does it reach P5 and P6.
    marked: bool,
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **A moment of ONE member** (decision 0307: a one-member moment is the per-bar sequence): series `id`'s closed
    /// `bar` (`Cow::Owned` a live message's, stamped here; `Cow::Borrowed` a stepped source's) with its quote `sides`,
    /// through [`Self::fold_moment`]'s phases in their order with no walk over members: P0 the intake (a mount not
    /// started yet started at the open) and the re-close and stale rules, P1 the fills at the open (the paper book takes
    /// the one bar there is), P2 the append,
    /// P3 the closing price, P4 the account checks, P5 the conditionals, P6 the strategies, P7 the close fills. Its
    /// steps value the account afresh, as one step has no equity to share (`broker_equity` with no moment cache). The
    /// `Ingest::BarClose` arm of [`Self::dispatch`] folds every live bar here, and the history stepper a one-series
    /// moment (`crate::history::CoreStepper::moment`). A history run folds its one-series moments through
    /// [`Self::fold_run_bar`], these phases in this order: ⚠ a phase added here is added there, and there to the run's
    /// plain path ([`Self::fold_run_plain`]) or its word ([`Self::run_owes`]).
    pub(crate) fn fold_moment_one(
        &mut self,
        id: usize,
        mut bar: Cow<'_, Bar>,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        if !self.moment_intake(id, &mut bar, true) {
            return;
        }
        let timestamp = bar.timestamp;
        if let Some(last) = self.hot.bars.as_slice()[id].closed.last().map(|b| b.timestamp)
            && timestamp <= last
        {
            return self.fold_moment_again(id, bar, last);
        }
        self.moment_fill_at_open(id, &bar, sides);
        self.moment_append(id, bar);
        self.close_forming(id, timestamp);
        // the history with this bar last, lent to every step by refcount; the series read once
        let series = &self.hot.bars.as_slice()[id];
        let (history, key) = (series.closed.clone(), series.key);
        let account = self.series_account(id);
        let Some(bar) = self.moment_mark(id, key, account, &history) else { return };
        self.moment_account_checks(bar.timestamp);
        // Phase C: conditional-order check BEFORE the strategy step (oracle firing order —
        // `check_conditionals(symbol, bar)` runs before `strategy.on_bar` in LivePump)
        self.fire_conditionals_on_bar(key, bar, sides);
        self.moment_steps(id, key.symbol, bar, &history);
        self.moment_tail(&[]);
    }

    /// [`Self::fold_moment_one`]'s bar of a window it already closed (`last`, the series' last close): the same window
    /// closing again on a reconnect overlap replaces it idempotently, an older one is a stale replay and is dropped.
    /// Cold and out of line: a live feed sends it only around a reconnect.
    #[cold]
    #[inline(never)]
    fn fold_moment_again(&mut self, id: usize, bar: Cow<'_, Bar>, last: i64) {
        let timestamp = bar.timestamp;
        if timestamp == last {
            self.hot.bars[id].replace_last(bar.into_owned());
        }
        self.close_forming(id, timestamp);
    }

    /// **A one-series moment of a HISTORY RUN** (`crate::history::CoreStepper::run`): the last bar of `history`, the
    /// next bar of series `id` (instrument `key`) with the series' history before it, through
    /// [`Self::fold_moment_one`]'s phases in their order, P0 to P7. What differs is the run's: `history` is lent by the
    /// run, which holds the source for the whole run (no refcount per bar); the plan rows P1, P3 and P6 read are the
    /// run's `plan`, asked again when the plan generation moved, at P1 and at P3 (a hook P1's fills reached may move
    /// it); and P0 asks no re-close or stale rule: a run folds its series' next source bar, whose open is after the
    /// last's (`CoreStepper::series` refuses a source whose opens do not strictly increase, and a series that left its
    /// source has none), so the bar always appends (a debug build asserts it).
    ///
    /// Its `COUNT` copy folds a step of a TRADE-COUNT series' run (`crate::history::CoreStepper::count_run`, decision
    /// 0315): the same phases, with the width law ([`count_law_width`]) written at its three points as
    /// [`Self::fold_count_bar`] writes it and P7 stamped by the bar's own width ([`Self::run_count_tail`]); a count
    /// series' bars may open in one millisecond (a burst), each appending all the same. The time copy holds none of it.
    pub(crate) fn fold_run_bar<const COUNT: bool>(
        &mut self,
        id: usize,
        key: vike_model::InstrumentKey,
        history: &BarHistory,
        plan: &mut RunPlan,
    ) {
        let Some(bar) = history.last() else { return };
        if !self.moment_intake(id, &mut Cow::Borrowed(bar), true) {
            return;
        }
        debug_assert!(
            self.hot.bars[id]
                .closed
                .last()
                .is_none_or(|last| bar.timestamp > last.timestamp
                    || (COUNT && bar.timestamp == last.timestamp)),
            "a run's bar appends"
        );
        if COUNT {
            self.run_count_width(id, count_law_width(CountPoint::Open));
        }
        self.run_fill_at_open(id, bar, plan);
        self.fold_run_bar_after_open::<COUNT>(id, key, history, plan);
    }

    /// [`Self::fold_run_bar`] past its fills at the open, P2 to P7: its own end, and the end of a plain step whose open
    /// made a fill ([`Self::run_plain_rest`]).
    fn fold_run_bar_after_open<const COUNT: bool>(
        &mut self,
        id: usize,
        key: vike_model::InstrumentKey,
        history: &BarHistory,
        plan: &mut RunPlan,
    ) {
        let Some(bar) = history.last() else { return };
        // P2: the source's bar joins the series where it lies ([`Self::moment_append`]) and ends its window's forming
        // bar ([`Self::close_forming`]), the series borrowed once, through the entries' bound alone (`as_mut_slice`:
        // the map's own index also checks its table's length)
        let series = &mut self.hot.bars.as_mut_slice()[id];
        series.closed.advance();
        if series.forming.as_ref().is_some_and(|f| f.timestamp <= bar.timestamp) {
            series.forming = None;
        }
        self.hot.dirty = true;
        debug_assert!(
            BarHistory::ptr_eq(&self.hot.bars[id].closed, history),
            "the run lends its series' history"
        );
        if COUNT {
            // the history clock is the step's close (the run moved it there; nothing in a fold moves it)
            let close = self.hot.config.clock.now_ms();
            self.run_count_width(
                id,
                count_law_width(CountPoint::Bar { open: bar.timestamp, close }),
            );
        }
        if plan.at != self.hot.plan_gen {
            *plan = self.run_plan(id);
        }
        #[cfg(debug_assertions)]
        self.debug_check_run_plan(id, plan);
        let Some(bar) = self.run_mark(key, plan.account, &mut plan.mark, history) else {
            if COUNT {
                self.run_count_width(id, count_law_width(CountPoint::Closed));
            }
            return;
        };
        self.moment_account_checks(bar.timestamp);
        self.fire_conditionals_on_bar(key, bar, None);
        self.run_steps(id, key.symbol, bar, history, plan, 0);
        if COUNT {
            return self.run_count_tail(id, key.symbol, bar.timestamp);
        }
        self.moment_tail(&[]);
    }

    /// **The RARE-WORK WORD of a history run's step**: whether the step closing at `close`, under the run's `plan`, owes
    /// any work beyond the PLAIN path's ([`Self::fold_run_plain`]), read off the flags the core keeps anyway, each the
    /// gate of the phase it names: `false` when every phase but the fills at the open, the append, the closing price and
    /// the strategies' quiet steps finds nothing to do, and the boundary and the deadlines after the step none. ⚠ A
    /// phase added to [`Self::fold_moment_one`] and [`Self::fold_run_bar`] puts its gate here, or its work in the plain
    /// path (`crates/vike-core/tests/wiring/history_stepper/plain_path_source.rs`'s `the_plain_path_folds_every_phase_of_the_run`).
    /// Between two plain steps only the run's own steps fold, which move none of these but the clock, so the run asks
    /// this whole after a step that was not plain and only its clock's fact ([`Self::run_owes_at`]) after one that was.
    pub(crate) fn run_owes(&self, plan: &RunPlan, close: i64) -> bool {
        self.run_plan_owes(plan) || self.run_core_owes::<false>(close)
    }

    /// [`Self::run_owes`] of a run of several series, its `members` (the plain moment, [`Self::fold_run_moment_plain`],
    /// whose `MULTI` copy a core of several engines folds). The run itself asks it in two halves: the members' plans once
    /// per plan generation ([`Self::run_members_plain`]), the core ([`Self::run_core_owes`]) at every step that follows
    /// one that was not plain.
    pub(crate) fn run_moment_owes(&self, members: &[RunMember], close: i64) -> bool {
        if self.hot.extra_engines.is_empty() {
            members.iter().any(|m| self.run_plan_owes(&m.plan))
                || self.run_core_owes::<false>(close)
        } else {
            members.iter().any(|m| m.plan.at != self.hot.plan_gen || !self.multi_plain(&m.plan))
                || self.run_core_owes::<true>(close)
        }
    }

    /// [`Self::run_moment_owes`]'s read of the members' plans, for a run to keep: `None` while one is to be asked again
    /// (the plan generation moved since it was resolved), else whether every one lets a moment take the plain path (its
    /// `MULTI` copy: [`Self::multi_plain`]'s). Its answer stands while the generation does (a plan is resolved again only
    /// once the generation moved), so a run asks it once per generation rather than once per member per step (F0
    /// 2026-12-05: +549 instr a step at 100 members).
    pub(crate) fn run_members_plain<const MULTI: bool>(
        &self,
        members: &[RunMember],
    ) -> Option<bool> {
        let mut plain = true;
        for m in members {
            if m.plan.at != self.hot.plan_gen {
                return None;
            }
            plain &= if MULTI { self.multi_plain(&m.plan) } else { m.plan.plain };
        }
        Some(plain)
    }

    /// Whether a series' `plan` lets a moment of a core of SEVERAL engines take the plain path
    /// (`fold_run_moment_plain::<true>`): its bar has an account, on any engine, and each hearer trades on the primary with
    /// no tail, lending nothing but a declared mount's tables (no inputs), which that path lends around its step
    /// (`CoreThread::step_heard_plain_declared`). The plan's own `plain` is the one engine's rule (the primary's account,
    /// no tables), which the one-series step and the quote keep. Cold: once per plan generation, and a debug build's
    /// check.
    fn multi_plain(&self, plan: &RunPlan) -> bool {
        plan.account.is_some()
            && plan.hearers.iter().all(|h| {
                h.plan.engine == 0
                    && !h.plan.tail
                    && (!h.extras || (h.plan.declared && self.cold.inputs.slot(h.slot).is_none()))
            })
    }

    /// [`Self::run_owes`]'s read of a series' `plan`: to be asked again (P1, P3), or rows the plain path does not fold
    /// (another account, a tail, tables, inputs, another engine's mount).
    fn run_plan_owes(&self, plan: &RunPlan) -> bool {
        plan.at != self.hot.plan_gen || !plan.plain
    }

    /// [`Self::run_owes`]'s read of the core at the step's `close`: the bar's phases, then what a quote of a tick run
    /// owes too ([`Self::run_shared_owes`]).
    ///
    /// Its `MULTI` copy is a core of several engines' plain moment's (`fold_run_moment_plain::<true>`): the other
    /// engines owe only the work of their own that moment does not fold ([`Self::extras_owe`]), where every other word
    /// (the one-series step's and the quote's, whose plain paths fold the primary alone) reads any other engine as owed.
    pub(crate) fn run_core_owes<const MULTI: bool>(&self, close: i64) -> bool {
        // P0: an input to feed, a mount to start (`moment_intake`); P4: a mount's active budget. Bits a whole run can
        // keep set, so not `RARE_OWED`'s
        self.rare & (RARE_INTAKE_WORK | RARE_MOUNT_BUDGET) != 0
            // P4: the account checks (`moment_account_checks`)
            || self.hot.config.margin_call.is_some()
            || self.hot.engine.account.coin_key().is_some()
            || self.hot.config.max_drawdown.is_some()
            // P6: a moment's shared equity (`step_mount_heard`; a step's end held is `RARE_OWED`'s, as P7's close held)
            || self.hot.moment_equity_on
            || self.run_shared_owes::<MULTI>(close)
    }

    /// What a history run's step owes past its own lane, a bar's ([`Self::run_owes`]) and a quote's
    /// ([`Self::run_quote_owes`]) alike, at the step's instant `at` (`MULTI`: [`Self::run_core_owes`]' copy).
    fn run_shared_owes<const MULTI: bool>(&self, at: i64) -> bool {
        // the rare states, ONE test (`RARE_OWED`): a fault (the run reads its series), a moment a message opened (its
        // timeout; the run's position), an armed conditional (P5 `fire_conditionals_on_bar`; a quote's
        // `quote_paper_books`), a status to tell before a step (`tell_status_if_due`), a step's end or a close held (P6
        // `step_mount_heard`, P7 `moment_tail`), and the boundary's (`boundary_with`): a timer, a modify, a race, a
        // worked order, a policy, a snapshot owed
        self.rare & RARE_OWED != 0
            // another account of the venue (each takes the bar; the price mirrored; the core's shape, not
            // `RARE_OWED`'s), another engine (its book, its pump; `MULTI`: only the work of its own a plain moment does
            // not fold)
            || self.rare & RARE_MULTI_ACCOUNT != 0
            || if MULTI { self.extras_owe() } else { !self.hot.extra_engines.is_empty() }
            // the deliveries (`dispatch_applied_fills`, `fold_guarded`): an order event or a fill, a terminal entry
            // aged out at `at`, a delivery logged
            || !self.hot.engine.order_events.is_empty()
            || !self.hot.engine.applied_fills.is_empty()
            || !self.hot.bus.delivered.is_empty()
            || self.run_owes_at(at)
    }

    /// [`Self::run_owes`]'s one fact that moves with the clock alone: a terminal order's attribution entry aged out at
    /// `close` (`dispatch_applied_fills`' prune), what a run asks between two plain steps (and two plain quotes).
    pub(crate) fn run_owes_at(&self, close: i64) -> bool {
        self.hot.order_client_id_terminal.due_at(close)
    }

    /// [`Self::run_shared_owes`]' read of the engines past the primary: whether one has work a plain moment of a run
    /// does not fold (`fold_run_moment_plain::<true>`, which hands each member's bar to its own account's book and checks
    /// that book's events): an order event or a fill to deliver, a client that may hold an event (the pump of a
    /// moment's fills at the open, which asks every engine's client), a coin ledger (P4's seeds,
    /// `moment_account_checks`' `hold_coin_seeds`). One length read on a core of one engine.
    #[inline]
    fn extras_owe(&self) -> bool {
        !self.hot.extra_engines.is_empty() && self.extra_engines_owe()
    }

    /// [`Self::extras_owe`]'s walk over the engines past the primary. Out of line: a core of one engine never calls it.
    #[inline(never)]
    fn extra_engines_owe(&self) -> bool {
        self.hot.extra_engines.iter().any(|(_, e)| {
            !e.order_events.is_empty()
                || !e.applied_fills.is_empty()
                || e.client.has_events()
                || e.account.coin_key().is_some()
        })
    }

    /// **The RARE-WORK WORD of a tick run's quote** (`crate::history::CoreStepper::run_quotes`), [`Self::run_owes`]'s
    /// twin: whether a quote of tick row `row` (its plan just resolved, `tick_row`) at `at` owes any work beyond the
    /// PLAIN path's ([`Self::fold_quote_plain`]), read off the flags the core keeps anyway, each the gate of the step of
    /// [`Self::fold_quote`] it names: `false` when every step but the price's write, the primary's paper book and the
    /// hearers' quiet steps finds nothing to do, and the boundary and the deadlines after the quote none. ⚠ A step added
    /// to [`Self::fold_quote`] puts its gate here, or its work in the plain path
    /// (`crates/vike-core/tests/wiring/history_stepper/plain_path_source.rs`'s `the_plain_path_folds_every_phase_of_the_run`).
    pub(crate) fn run_quote_owes(&self, row: usize, at: i64) -> bool {
        let r = &self.hot.tick_rows[row];
        // the row's plan to resolve again (`tick_row`)
        r.plan != self.hot.plan_gen
            // the venue's labelled accounts (`fan_out_quote`), a stop judged on ticks (`drive_strategy_tick`), the
            // cross-venue reference lane
            || self.rare & RARE_ADMITTED_FANOUT != 0
            || self.rare & RARE_TICK_CONDITIONALS != 0
            || self.rare & RARE_MOUNT_REF != 0
            // a hearer's step (`step_mount_on_tick`): a series' history to find, a declared mount's tables, a mount to
            // start, inputs to lend
            || !self.hot.bars.is_empty()
            || self.rare & RARE_MOUNT_MULTI != 0
            || r.audience.iter().any(|&slot| {
                self.hot.mount_policy.get(slot).is_some_and(|p| !p.started)
                    || self.step_has_extras(slot, false)
            })
            || self.run_shared_owes::<false>(at)
    }

    /// **A PLAIN step of a one-series history run** (`crate::history::CoreStepper::run`), taken while the run's word
    /// ([`Self::run_owes`]) is zero: [`Self::fold_run_bar`]'s phases with every gate the word has read left out and
    /// each phase written here, with no frame of its own. P0 has nothing to feed or start; P1 hands the bar to the
    /// primary's book; P2 appends it; P3 writes its close at the run's cell; P4 and P5 have nothing armed; P6 steps each
    /// hearer (`step_heard_plain`, on ONE strategy equity the engine values at the first ask and keeps for the step's
    /// hearers, `Engine::moment_equity`, as a plain moment's); P7 holds nothing. The
    /// moment the step stops being plain (the book filled at the open, a strategy buffered an order), its rest is
    /// [`Self::run_plain_rest`]'s, today's fold from that point, and the answer is `false`: the run then folds the
    /// boundary and the deadlines as after any step. `true`: the step stayed plain and left the word zero.
    ///
    /// Its `COUNT` copy is a plain step of a TRADE-COUNT series' run, [`Self::fold_run_bar`]'s `COUNT` copy's phases
    /// with the width law's points written where a phase reads them (the step's close read off the engine's clock, as
    /// P3 reads it: nothing on the plain path moves it before P6): the bar's own width before P6, the step's one write;
    /// the first point (`CountPoint::Open`) only when P1 filled, by the rest that folds the fill
    /// ([`Self::run_plain_rest`]), as a quiet book reads no slot's width; the last (`CountPoint::Closed`) where a STRETCH
    /// of plain steps ends ([`Self::run_plain_count_closed`]), as the next plain step's own width replaces it unread.
    ///
    /// `inline(always)`: each copy has one caller (`crate::history::CoreStepper`'s `run_one` stretch loop); left to the
    /// compiler it kept a frame of its own, entered once a plain bar (−34 instructions an idle bar, −28.7 a full one).
    #[inline(always)]
    pub(crate) fn fold_run_plain<const COUNT: bool>(
        &mut self,
        id: usize,
        key: vike_model::InstrumentKey,
        history: &BarHistory,
        plan: &mut RunPlan,
    ) -> bool {
        let Some(bar) = history.last() else { return false };
        debug_assert!(
            !self.run_owes(plan, self.hot.engine.now_ms),
            "a plain step owes no rare work"
        );
        debug_assert!(
            self.hot.bars[id]
                .closed
                .last()
                .is_none_or(|last| bar.timestamp > last.timestamp
                    || (COUNT && bar.timestamp == last.timestamp)),
            "a run's bar appends"
        );
        // P1: the primary's book takes the bar; a fill there makes the rest of the step the rare one
        self.hot.engine.client.on_bar_sides_at(plan.book, bar, None);
        if self.hot.engine.client.has_events() {
            self.run_plain_rest::<COUNT>(id, key, history, plan, None);
            return false;
        }
        // P2, the series through the entries' bound alone, as `fold_run_bar_after_open`'s
        let series = &mut self.hot.bars.as_mut_slice()[id];
        series.closed.advance();
        if series.forming.as_ref().is_some_and(|f| f.timestamp <= bar.timestamp) {
            series.forming = None;
        }
        self.hot.dirty = true;
        debug_assert!(
            BarHistory::ptr_eq(&self.hot.bars[id].closed, history),
            "the run lends its series' history"
        );
        if COUNT {
            // the step's close: the engine's clock, stamped with it, which nothing on the plain path moved since
            let close = self.hot.engine.now_ms;
            debug_assert_eq!(
                close,
                self.hot.config.clock.now_ms(),
                "a plain count step's clock is its close"
            );
            self.run_count_width(
                id,
                count_law_width(CountPoint::Bar { open: bar.timestamp, close }),
            );
        }
        #[cfg(debug_assertions)]
        self.debug_check_run_plan(id, plan);
        // P3 (`run_mark`)
        let now = self.hot.engine.now_ms;
        debug_assert_eq!(
            key.venue, self.hot.engine.venue,
            "a run's series reached another venue's engine"
        );
        self.hot.engine.write_bar_close(key, &mut plan.mark, bar.close, bar.timestamp, now);
        // P6 (`run_steps`), ONE strategy equity for the step's hearers, as a plain moment's: valued at the first
        // strategy's ask and kept by the engine (`Engine::moment_equity`), none valued while no strategy asks, so a step
        // builds no valuation of its own. It is valued at the engine's `equity_seed`, the same as `config.seed_cash` only
        // because `run_core_owes` keeps a drawdown latch and a coin ledger (`adopt_wallet_bases`, `revalue_coin_seeds`
        // move the latter alone) off this path
        self.hot.engine.forget_moment_equity();
        let step = super::strategy_drive::SeriesBar { id, symbol: key.symbol, bar, history };
        let mut k = 0;
        // each hearer read in place, its row not copied out of the plan
        while let Some(hearer) = plan.hearers.get(k) {
            k += 1;
            // (a slot a hook's panic emptied: the step skips it, on the reads its hold makes)
            if hearer.stopped {
                continue;
            }
            if !self.step_heard_plain::<{ super::strategy_drive::PLAIN_MOMENT }>(hearer, &step, 0.0)
            {
                self.run_plain_rest::<COUNT>(id, key, history, plan, Some(k - 1));
                return false;
            }
        }
        true
    }

    /// The width law's last point ([`count_law_width`]'s `CountPoint::Closed`, decision 0315) for series `id`'s slots,
    /// written where a STRETCH of plain count steps ends (`crate::history::CoreStepper`'s `run_one`): each plain step
    /// leaves its bar's width in the slots ([`Self::fold_run_plain`]), and only what follows the stretch (the boundary,
    /// the deadlines, the next rare step, the run's end) reads the point.
    pub(crate) fn run_plain_count_closed(&mut self, id: usize) {
        self.run_count_width(id, count_law_width(CountPoint::Closed));
    }

    /// The rest of a [`Self::fold_run_plain`] step that stopped being plain, today's fold from where it stopped: after
    /// its open made a fill (`from` `None`: the fills folded and delivered, then P2 to P7,
    /// [`Self::fold_run_bar_after_open`]), or after hearer `from`'s strategy buffered something (that step's end, the
    /// hearers after it, [`Self::run_steps`], and P7). ONE function both call, so the plain line copies neither.
    fn run_plain_rest<const COUNT: bool>(
        &mut self,
        id: usize,
        key: vike_model::InstrumentKey,
        history: &BarHistory,
        plan: &mut RunPlan,
        from: Option<usize>,
    ) {
        let Some(k) = from else {
            // the width law's first point, which a plain step writes only here: its fills at the open read it
            if COUNT {
                self.run_count_width(id, count_law_width(CountPoint::Open));
            }
            self.pump_client_as(vike_model::FillMode::NextOpen);
            self.dispatch_applied_fills();
            self.fold_run_bar_after_open::<COUNT>(id, key, history, plan);
            return;
        };
        let Some(bar) = history.last() else { return };
        let step = super::strategy_drive::SeriesBar { id, symbol: key.symbol, bar, history };
        self.end_plain_step_rare::<false>(plan.hearers[k].slot, &step);
        self.run_steps(id, key.symbol, bar, history, plan, k + 1);
        if COUNT {
            return self.run_count_tail(id, key.symbol, bar.timestamp);
        }
        self.moment_tail(&[]);
    }

    /// Series `id`'s [`RunPlan`] as the plan rows answer now (each with its debug check). Cold: a run's first step, and
    /// the first after a writer moved the plan generation.
    #[cold]
    #[inline(never)]
    pub(crate) fn run_plan(&mut self, id: usize) -> RunPlan {
        let account = self.series_account(id);
        let book = self.series_book(id);
        let mut hearers: Vec<StepHearer> = Vec::new();
        while let Some(slot) = self.bar_hearer(id, hearers.len()) {
            hearers.push(self.step_hearer_now(slot));
        }
        // the one engine's rule; a core of several engines' plain moment reads its own (`multi_plain`)
        let plain = account == Some(0)
            && hearers
                .iter()
                .all(|h| h.plan.engine == 0 && !h.plan.tail && !h.plan.declared && !h.extras);
        // no kept cell: the plan's first close finds it
        RunPlan {
            at: self.hot.plan_gen,
            account,
            book,
            hearers: hearers.into_boxed_slice(),
            mark: Default::default(),
            plain,
        }
    }

    /// A debug build's check of a run's read of `plan`, series `id`'s: the rows the tables answer now are the kept ones
    /// (a writer that moved one without moving the plan generation fails here, as `runtime/plans.rs` asks of every
    /// plan read). A hearer's step row is compared while its slot holds a mount: one a hook's panic emptied is listed
    /// and never stepped (`run_steps`), and its strategy's answers went with it.
    #[cfg(debug_assertions)]
    fn debug_check_run_plan(&mut self, id: usize, plan: &RunPlan) {
        let now = self.run_plan(id);
        let rows = |hearers: &[StepHearer]| -> Vec<(usize, Option<StepHearer>)> {
            hearers
                .iter()
                .map(|h| (h.slot, self.hot.mounts[h.slot].is_some().then_some(*h)))
                .collect()
        };
        assert_eq!(
            (plan.account, plan.book, rows(&plan.hearers[..])),
            (now.account, now.book, rows(&now.hearers[..])),
            "series {id}'s run plan moved with no writer moving the plan generation"
        );
    }

    /// P1 of a run's step ([`Self::moment_fill_at_open`]), the account and its book read off the run's `plan`, which is
    /// asked again first when the plan generation moved.
    ///
    /// `inline(always)`: a run step's phase, taken once a step; F0 2026-12-08, the 13 bar-fold phase marks unmarked
    /// together: core-msg +91/bar, folio 100 full +4279/step.
    #[inline(always)]
    fn run_fill_at_open(&mut self, id: usize, bar: &Bar, plan: &mut RunPlan) {
        if plan.at != self.hot.plan_gen {
            *plan = self.run_plan(id);
        }
        #[cfg(debug_assertions)]
        self.debug_check_run_plan(id, plan);
        if self.rare & RARE_MULTI_ACCOUNT == 0 {
            if let Some(engine_index) = plan.account {
                self.fill_at_open_of(engine_index, plan.book, bar, None);
            }
            return;
        }
        self.moment_fill_at_open_multi(id, bar, None);
    }

    /// [`Self::run_fill_at_open`] inside the primary's fill scope, on a core of one engine (`fold_run_moment`,
    /// `run_moment_plain_rest`): the account's book takes the bar and its fills fold scoped ([`Self::pump_client_scoped`]),
    /// then deliver. Its own copy, so the unscoped P1 keeps main's code. Cold: a moment whose open filled.
    #[cold]
    #[inline(never)]
    fn run_fill_at_open_scoped(&mut self, id: usize, bar: &Bar, plan: &mut RunPlan) {
        if plan.at != self.hot.plan_gen {
            *plan = self.run_plan(id);
        }
        #[cfg(debug_assertions)]
        self.debug_check_run_plan(id, plan);
        debug_assert!(
            self.rare & RARE_MULTI_ACCOUNT == 0 && self.hot.extra_engines.is_empty(),
            "a fill scope is opened on a core of one engine"
        );
        if let Some(engine_index) = plan.account {
            self.engine_mut(engine_index).client.on_bar_sides_at(plan.book, bar, None);
            // the book's bar clock: what it fills is on the walk of the bar after the decision
            self.pump_client_scoped(vike_model::FillMode::NextOpen);
            self.dispatch_applied_fills();
        }
    }

    /// P6 of a run's step ([`Self::moment_steps`]), over the hearers the run's `plan` keeps (the series' row of the bar
    /// lane's table, which only a mount change, never a fold, moves): every one that hears series `id`'s closed `bar`
    /// steps on it, in mount order, a slot a hook's panic emptied skipped. A hearer's row (its stop, its step plan) is
    /// read while the plan generation is the run's; a step before it that moved the generation (a stop its status tell
    /// asked for) sends the rest to the tables ([`Self::step_mount_on_bar_over`]). The hearers from the `from`-th on: a
    /// plain step that stopped being plain at a hearer steps the ones after it here ([`Self::run_plain_rest`]).
    ///
    /// `inline(always)`: a run step's phase, taken once a step; F0 2026-12-08, the 13 bar-fold phase marks unmarked
    /// together: core-msg +91/bar, folio 100 full +4279/step.
    #[inline(always)]
    fn run_steps(
        &mut self,
        id: usize,
        symbol: vike_marketdata::Symbol,
        bar: &Bar,
        history: &BarHistory,
        plan: &RunPlan,
        from: usize,
    ) {
        let step = super::strategy_drive::SeriesBar { id, symbol, bar, history };
        for hearer in plan.hearers[from..].iter() {
            if self.hot.mounts[hearer.slot].is_none() {
                continue;
            }
            if plan.at == self.hot.plan_gen {
                if !hearer.stopped {
                    self.step_mount_heard(hearer, &step);
                }
            } else {
                self.step_mount_on_bar_over(hearer.slot, &step);
            }
        }
    }

    /// **A bar of a TRADE-COUNT series** (`"60t"`, decision 0315): series `id`'s closed `bar`, which closes at `close`
    /// (its last trade's time), through [`Self::fold_moment_one`]'s phases: the live count arm's fold
    /// ([`Self::count_bar_close`]) and the history stepper's per-bar count door's
    /// (`crate::history::CoreStepper::count_moment`); a count series' history RUN (`CoreStepper::count_run`) folds the
    /// same phases through the run's bodies' `COUNT` copies ([`Self::fold_run_bar`], [`Self::fold_run_plain`]). Never a
    /// runtime branch of the time fold: a time bar keeps its code. A count series files with no width, so its bar is a
    /// moment alone, and two of its bars may open in one millisecond (a burst), so P0 replaces nothing: every bar
    /// appends (the door's source closes in order).
    ///
    /// A count bar has no fixed width, so every "open + width" law reads ITS width where a time bar reads its series',
    /// written into the slots that trade the series ([`Self::count_width`]) phase by phase: decision 0315's law,
    /// [`count_law_width`], asked at each of its three points, and P7 stamped by the bar's own width
    /// ([`Self::count_tail`]).
    ///
    /// A count series beside a filed TIME series of its symbol is input-only ([`Self::book_bar`], the owner's rulings of
    /// 2026-12-09), the time series silent or not: its bar fills nothing at the open (P1) and fires no arm (P5), its
    /// mounts still step on it, and a close fill of theirs meets the last bar the book has, stamped at this bar's close
    /// ([`Self::book_span`]).
    pub(crate) fn fold_count_bar(&mut self, id: usize, mut bar: Cow<'_, Bar>, close: i64) {
        if !self.moment_intake(id, &mut bar, true) {
            return;
        }
        let open = bar.timestamp;
        let book = self.book_bar(id, open, Some(close), &[]);
        // the slot the first width found, which the fold's later two go to straight
        let slot = self.count_width(id, count_law_width(CountPoint::Open));
        if book.is_ok() {
            self.moment_fill_at_open(id, &bar, None);
        }
        self.moment_append(id, bar);
        self.close_forming(id, open);
        self.count_width_again(slot, id, count_law_width(CountPoint::Bar { open, close }));
        let history = self.hot.bars[id].closed.clone();
        let key = self.hot.bars[id].key;
        let account = self.series_account(id);
        let Some(bar) = self.moment_mark(id, key, account, &history) else {
            self.count_width_again(slot, id, count_law_width(CountPoint::Closed));
            return;
        };
        self.moment_account_checks(bar.timestamp);
        if book.is_ok() {
            self.fire_conditionals_on_bar(key, bar, None);
        }
        self.moment_steps(id, key.symbol, bar, &history);
        self.count_width_again(slot, id, count_law_width(CountPoint::Closed));
        let book_ms = match book {
            Ok(()) => count_law_width(CountPoint::Bar { open, close }),
            Err(book) => self.book_span(book, Some(close)),
        };
        self.count_tail(id, key.symbol, book_ms);
    }

    /// P7 of a TRADE-COUNT bar: the moment's end ([`Self::moment_tail`]) with the bar as its one member, so a close fill
    /// of a mount on series `id` is stamped by `book_ms` (`MomentBar::book_ms`): the bar's own width (decision 0315's
    /// law, [`count_law_width`]), or the span from its book's last bar where the series is input-only
    /// ([`Self::book_span`]), the slots that trade the series holding `0`.
    fn count_tail(&mut self, id: usize, symbol: vike_marketdata::Symbol, book_ms: i64) {
        let member = MomentBar {
            id,
            bar: None,
            sides: None,
            appends: true,
            copied: false,
            symbol,
            history: None,
            book_ms,
        };
        self.moment_tail(std::slice::from_ref(&member));
    }

    /// The end of a count step of a HISTORY RUN that left the plain path ([`Self::fold_run_bar_after_open`],
    /// [`Self::run_plain_rest`], each's `COUNT` copy): the width law's last point written, then P7
    /// ([`Self::count_tail`]) by the width of the bar that opened at `open` and closes at the step's close, the history
    /// clock's reading (the run moved it to the close before the step; nothing in a fold moves it).
    fn run_count_tail(&mut self, id: usize, symbol: vike_marketdata::Symbol, open: i64) {
        self.run_count_width(id, count_law_width(CountPoint::Closed));
        let close = self.hot.config.clock.now_ms();
        self.count_tail(id, symbol, count_law_width(CountPoint::Bar { open, close }));
    }

    /// **The live TRADE-COUNT arm** (decision 0315): `msg`, an `Ingest::CountBarClose` or an `Ingest::CountBarSeed`, whole,
    /// to [`Self::count_bar_close`] or [`Self::count_bar_seed`]. ONE arm of `dispatch` for both, the message handed on
    /// unopened: an arm each moved the quote lane's code (F0, 2026-12-02: `tick-core-msg` +21 instr/quote), this one
    /// moved it down. `dispatch` hands no other variant here. Cold: once a count bar or seed, never per tick.
    #[cold]
    #[inline(never)]
    fn count_ingest(&mut self, msg: Ingest) {
        match msg {
            Ingest::CountBarClose { update, close_ms } => self.count_bar_close(*update, close_ms),
            Ingest::CountBarSeed { seed, closes } => self.count_bar_seed(*seed, closes),
            _ => {}
        }
    }

    /// **A live TRADE-COUNT bar** (the `Ingest::CountBarClose` arm, decision 0315): the series' `bar`, closed at
    /// `close`, through [`Self::fold_count_bar`], the history stepper's count door's fold, so a live count bar folds as
    /// a backtest's does. What only a live feed needs sits around it: a bar that OPENS before the series' last bar is a
    /// stale replay and folds nothing (a burst's bars share an open, so an equal open is a new bar); a close before the
    /// bar's open (a trade the feed delivered out of time order closed it) is read as the open; and once folded, the
    /// bar's width stays in the slots that trade the series ([`count_rest_width`]), so a fill between two count bars
    /// books in the bar that opened after the last close (`closed_trades.rs`'s `bar_of`), as a time series' fill after
    /// its close does. The core keeps no close of its own: a field on `CoreThread` moved the simulator's codegen in the
    /// bench binary they share (F0, 2026-12-02: `sim` +10.48 instr/bar).
    fn count_bar_close(&mut self, update: BarUpdate, close: i64) {
        let id = self.bar_series_id(update.lane, update.key());
        let BarUpdate { bar, .. } = update;
        let open = bar.timestamp;
        if self.hot.bars[id].closed.last().is_some_and(|last| open < last.timestamp) {
            return;
        }
        let close = close.max(open);
        self.fold_count_bar(id, Cow::Owned(bar), close);
        self.count_width(id, count_rest_width(count_law_width(CountPoint::Bar { open, close })));
    }

    /// A trade-count series' SEED (the `Ingest::CountBarSeed` arm): the series' history replaced, as a time seed
    /// replaces its own, and, when `closes` is index for index with the bars, the last bar's width written in the slots
    /// that trade the series, as after a live count bar. A count series is no input (the grammar refuses it) and no
    /// moment waits for it. Cold.
    fn count_bar_seed(&mut self, seed: BarSeed, closes: Vec<i64>) {
        let key = seed.key();
        let BarSeed { bars, .. } = seed;
        let width = match (bars.last(), closes.last()) {
            (Some(last), Some(&close)) if closes.len() == bars.len() => {
                Some(count_law_width(CountPoint::Bar { open: last.timestamp, close }))
            }
            _ => None,
        };
        let id = self.series_id(key);
        let series = &mut self.hot.bars[id];
        series.seed(bars);
        series.forming = None;
        self.hot.dirty = true;
        if let Some(width) = width {
            self.count_width(id, count_rest_width(width));
        }
    }

    /// **The ONE fold of a MOMENT** (decision 0307): the closed bars of one
    /// venue that close at one instant, which a door hands as `bars`, each phase over EVERY member before the next
    /// phase, as the simulator steps (`crates/vike-simulator/src/engine/run_bars.rs`'s `StrategyEngine::run`). A history
    /// run folds its moments through [`Self::fold_run_moment`], these phases in this order (⚠ a phase added here is
    /// added there, and there to the run's plain path, [`Self::fold_run_moment_plain`], or its word,
    /// [`Self::run_owes`]):
    ///
    /// - P0 the intake ([`Self::moment_intake`], where a mount not started yet starts at its member's open,
    ///   [`Self::start_moment_hearers`]); a re-close replaces the series' last bar and a stale bar is dropped, and
    ///   either leaves the moment there;
    /// - P1 the fills at the open and their `on_fill` ([`Self::moment_fill_at_open`]), the paper book of a
    ///   `(venue, symbol)` taking ONE bar, its main series' (the shortest interval filed), and none when that one's is
    ///   not in the moment, unless the main is silent and a longer one took its place ([`Self::book_bar`]);
    /// - P2 the append ([`Self::moment_append`]);
    /// - P3 every closing price ([`Self::moment_mark`]);
    /// - P4 the account checks ONCE ([`Self::moment_account_checks`]), at the moment's latest open;
    /// - P5 the conditionals ([`Self::fire_conditionals_on_bar`]), each symbol's on the bar P1 handed its paper book;
    /// - P6 the strategies, member by member in RANK ([`Self::rank_moment`]: the simulator's cross-section), each
    ///   member's mounts in mount order ([`Self::moment_steps`]), one strategy equity per account while nothing writes
    ///   it ([`Self::broker_equity`]);
    /// - P7 the fills at the close of every `fill = "close"` step, after the last step
    ///   ([`Self::moment_tail`], [`Self::fill_held_closes`]).
    ///
    /// The members fold in rank whatever order they come in. With `steps` false (a LATE bar, `runtime/moment.rs`: its
    /// moment went ahead without it) the fold ends after P5: the decision at its close was taken. A moment of ONE
    /// member that steps (a live bar alone at its close, a one-series stepper) folds through
    /// [`Self::fold_moment_one`], the same phases with no walk over members.
    #[inline(never)]
    pub(crate) fn fold_moment(&mut self, bars: &mut [MomentBar<'_>], steps: bool) {
        if bars.len() > 1 {
            self.rank_moment(bars);
        }
        // P0. A moment's members are ONE venue's (its doors fold one venue's closes): its venue is read with each
        // appending member's symbol, where the series is read anyway, and each member is keyed by its symbol after.
        let mut venue = vike_model::Venue::Sim;
        for b in bars.iter_mut() {
            let Some(bar) = b.bar.as_mut() else { continue };
            if !self.moment_intake(b.id, bar, steps) {
                continue;
            }
            let timestamp = bar.timestamp;
            match self.hot.bars[b.id].closed.last().map(|last| last.timestamp) {
                // reconnect overlap: the same window re-closes — replace idempotently
                Some(t) if timestamp == t => {
                    if let Some(bar) = b.bar.take() {
                        self.hot.bars[b.id].replace_last(bar.into_owned());
                    }
                    self.close_forming(b.id, timestamp);
                }
                Some(t) if timestamp < t => self.close_forming(b.id, timestamp), // stale replay — drop
                _ => {
                    let key = self.hot.bars[b.id].key;
                    (venue, b.symbol, b.appends) = (key.venue, key.symbol, true);
                }
            }
        }
        // P1
        for k in 0..bars.len() {
            let b = &bars[k];
            let (true, Some(bar)) = (b.appends, b.bar.as_deref()) else { continue };
            let (id, open) = (b.id, bar.timestamp);
            let book = self.book_bar(id, open, None, bars);
            let book_ms = match book {
                Ok(()) => self.hot.bars[id].bar_ms,
                Err(book) => self.book_width(bars, k, book),
            };
            let b = &mut bars[k];
            b.book_ms = book_ms;
            if book.is_ok()
                && let Some(bar) = b.bar.as_deref()
            {
                self.moment_fill_at_open(id, bar, b.sides);
            }
        }
        // P2
        for b in bars.iter_mut().filter(|b| b.appends()) {
            if let Some(bar) = b.bar.take() {
                let timestamp = bar.timestamp;
                if b.copied {
                    // the source's own bar joins the history where it lies
                    self.moment_append(b.id, Cow::Borrowed(&*bar));
                } else {
                    self.moment_append(b.id, bar);
                }
                self.close_forming(b.id, timestamp);
            }
        }
        // P3: each with its history, this bar last, lent to every step by refcount
        let mut open: Option<i64> = None;
        for b in bars.iter_mut() {
            if !b.appends {
                continue;
            }
            let history = self.hot.bars[b.id].closed.clone();
            let account = self.series_account(b.id);
            let key = vike_model::InstrumentKey { venue, symbol: b.symbol };
            if let Some(bar) = self.moment_mark(b.id, key, account, &history) {
                open = Some(open.map_or(bar.timestamp, |o| o.max(bar.timestamp)));
                b.history = Some(history);
            }
        }
        // P4
        if let Some(open) = open {
            self.moment_account_checks(open);
        }
        // P5: conditional-order check BEFORE the strategy step (oracle firing order —
        // `check_conditionals(symbol, bar)` runs before `strategy.on_bar` in LivePump), on the bar P1 handed the paper
        // book of its `(venue, symbol)` ([`Self::book_bar`]): a longer interval's spans prices from before an arm placed
        // inside it (decision 0307 item 9). Asked again with P1's members, it answers as P1 did (what P1 wrote of the
        // book is that answer). One read of a bit a moment while nothing is armed.
        if self.rare & RARE_EMULATED_ARMS != 0 && self.arms_filed() {
            for b in bars.iter() {
                // a member has a history only once it appended and its account took the bar (P3)
                if let Some(bar) = b.history.as_ref().and_then(|h| h.last())
                    && self.book_bar(b.id, bar.timestamp, None, bars).is_ok()
                {
                    let key = vike_model::InstrumentKey { venue, symbol: b.symbol };
                    self.fire_conditionals_on_bar(key, bar, b.sides);
                }
            }
        }
        if !steps {
            return;
        }
        // P6: P3 moved the marks, which no write count holds, so no equity of an earlier moment is kept
        self.hot.moment_equity.clear();
        self.hot.moment_equity_on = true;
        for b in bars.iter() {
            if let Some(history) = &b.history
                && let Some(bar) = history.last()
            {
                self.moment_steps(b.id, b.symbol, bar, history);
            }
        }
        // P7
        self.moment_tail(bars);
        self.hot.moment_equity_on = false;
    }

    /// Put a moment's members in RANK order: decision 0300's slot rule, the simulator's cross-section order. A
    /// series ranks by the slot of the first mount that hears it and its place in that mount's list (its own symbol,
    /// then its declared legs in order); a series no mount hears ranks after every other, by id. The ranks are kept
    /// with the bar lane's table ([`Self::series_rank`]), so a moment compares numbers only.
    fn rank_moment(&mut self, bars: &mut [MomentBar<'_>]) {
        for b in bars.iter() {
            self.series_rank(b.id);
        }
        let ranks = &self.cold.bar_rank;
        let rank =
            |b: &MomentBar<'_>| (ranks.get(b.id).copied().unwrap_or((u32::MAX, u32::MAX)), b.id);
        // members handed in rank order already (a stepper whose series were filed in slot order) sort nothing
        if !bars.is_sorted_by_key(rank) {
            bars.sort_by_key(rank);
        }
    }

    /// Whether series `id`'s bar opened at `open` (closing at `close`; `None`: its open plus its length), in a moment of
    /// `members`, is the one the paper book of its `(venue, symbol)` takes and its arms are judged on (`Ok`), or the id
    /// of the series whose bars the book takes instead (`Err`). The book is the symbol's MAIN series, its SHORTEST
    /// interval filed, a time series before any trade-count one, while it is awake; a longer bar's range spans prices
    /// from before an order placed inside it (decision 0271's input-only principle), so a 4h bar beside a filed 1h one
    /// fills nothing in P1 and fires no arm in P5 (audit row R20), in a moment with the 1h bar and alone (a moment's
    /// timeout, a late bar: decision 0307 item 9 as amended 2026-12-09), and of two series of one width only one bar is
    /// judged. Once the main missed more than four closes in a row, a longer time series takes its place, and the main
    /// takes it back when it returns (the owner's fallback of 2026-12-09): [`book_of_siblings`], ONE out-of-line function
    /// asked only for a series another interval of its symbol is filed beside (`CoreSeries::siblings`); one read for any
    /// other.
    pub(crate) fn book_bar(
        &mut self,
        id: usize,
        open: i64,
        close: Option<i64>,
        members: &[MomentBar<'_>],
    ) -> Result<(), usize> {
        let Some((_, own)) = self.hot.bars.get_index(id) else { return Ok(()) };
        if !own.siblings {
            return Ok(());
        }
        let cold = &mut *self.cold;
        let mut rings = BookRings {
            ring: &mut self.hot.recent,
            twins: &mut cold.recent_notes,
            cap: self.hot.config.recent_events_cap,
        };
        book_of_siblings(
            self.hot.bars.as_slice(),
            &mut cold.moment_series,
            &mut rings,
            id,
            open,
            close,
            members,
        )
    }

    /// The bar length P7 stamps a close fill of a mount on member `k`'s series by when its symbol's paper book takes
    /// series `book`'s bars instead ([`Self::book_bar`]): `book`'s own length when its bar is in the moment, else the
    /// span from the book's last bar's open to member `k`'s close, so the stamp is the moment's close either way
    /// (decision 0307 item 9) and the fill meets the last bar the book has (a bar missing from its moment does not exist
    /// there, item 6). Cold: a symbol with two intervals filed.
    #[cold]
    #[inline(never)]
    fn book_width(&self, members: &[MomentBar<'_>], k: usize, book: usize) -> i64 {
        let present = members.iter().any(|m| m.appends() && m.id == book);
        let close = members[k]
            .bar
            .as_ref()
            .map(|bar| bar.timestamp.saturating_add(self.hot.bars[members[k].id].bar_ms));
        self.book_span(book, close.filter(|_| !present))
    }

    /// The bar length that stamps a close fill at `close` on series `book`'s last bar (the span from its open), or
    /// `book`'s own length where `close` is `None` (its bar is in the moment) or it has no bar: [`Self::book_width`]'s,
    /// and an input-only trade-count bar's ([`Self::fold_count_bar`]), whose book's bar is never in its moment.
    fn book_span(&self, book: usize, close: Option<i64>) -> i64 {
        let series = &self.hot.bars[book];
        match (series.closed.last(), close) {
            (Some(last), Some(close)) => close.saturating_sub(last.timestamp),
            _ => series.bar_ms,
        }
    }

    /// The members of a HISTORY RUN over series `ids` (`crate::history::CoreStepper::run`): each with a refcount of its
    /// series' history, the run's for all of it, put in rank order ([`Self::rank_run`]). Cold: once a run.
    pub(crate) fn run_members(&mut self, ids: impl Iterator<Item = usize>) -> Vec<RunMember> {
        let mut members: Vec<RunMember> = ids
            .map(|id| {
                let series = &self.hot.bars[id];
                RunMember {
                    id,
                    history: series.closed.clone(),
                    // written by every step before a phase reads it
                    bar: Bar::ohlcv(0, 0.0, 0.0, 0.0, 0.0, 0.0),
                    bar_ms: series.bar_ms,
                    plan: RunPlan::stale(),
                    key: series.key,
                    marked: false,
                }
            })
            .collect();
        self.rank_run(&mut members);
        members
    }

    /// A run's `members` in RANK order ([`Self::rank_moment`]'s rule): what a moment asks per moment, which a run asks
    /// again only when the plan generation moved or a series was filed (the ranks move with nothing else). Cold.
    #[cold]
    #[inline(never)]
    pub(crate) fn rank_run(&mut self, members: &mut [RunMember]) {
        for m in members.iter() {
            self.series_rank(m.id);
        }
        let ranks = &self.cold.bar_rank;
        members.sort_by_key(|m| (ranks.get(m.id).copied().unwrap_or((u32::MAX, u32::MAX)), m.id));
    }

    /// **A moment of a HISTORY RUN** (`crate::history::CoreStepper::run`): the step's bar of each of `members` (the last
    /// of its history, the run has made it so, and taken into [`RunMember::bar`] once for every phase), in rank order,
    /// through [`Self::fold_moment`]'s phases in their order,
    /// each over every member before the next, P0 to P7. What differs is the run's: the members' histories are lent by
    /// the run (no refcount per member per step), their order is the run's ([`Self::rank_run`]), each
    /// member's plan rows are the run's ([`RunPlan`], asked again at P1 and P3 when the generation moved), and P0 asks no
    /// re-close or stale rule ([`Self::fold_run_bar`]'s reason: every member's bar appends; a debug build asserts it).
    /// The members close at one instant, as the run checks at each step, on any venue: each phase names a member by its
    /// own key ([`RunMember::key`]) and its own plan's account, so a leg on another venue folds on its venue's engine
    /// (decision 0307 as amended 2026-12-13).
    ///
    /// Its `MULTI` copy is a core of several engines' (the run's own word, `CoreStepper::run_moments`): a core of one
    /// engine folds P1 in the primary's fill scope, and the word decides that at compile time, so no moment tests for it.
    #[inline(never)]
    pub(crate) fn fold_run_moment<const MULTI: bool>(&mut self, members: &mut [RunMember]) {
        // P0
        for m in members.iter() {
            let filed = self.moment_intake(m.id, &mut Cow::Borrowed(&m.bar), true);
            debug_assert!(
                filed
                    && self.hot.bars[m.id]
                        .closed
                        .last()
                        .is_none_or(|l| m.bar.timestamp > l.timestamp),
                "a run's bar appends"
            );
        }
        // P1, under the marks of the last close (P2 writes the closes): on a core of one engine one fill scope, each fill's
        // equity moved by that fill alone (`Engine::open_fill_scope`; a core of several engines spreads a moment's fills
        // over them, and a scope's first fill pays for a base the next one may not use: as `run_moment_plain_rest`)
        if !MULTI {
            debug_assert!(self.hot.extra_engines.is_empty(), "a run's one-engine copy");
            self.hot.engine.open_fill_scope();
            for m in members.iter_mut() {
                self.run_fill_at_open_scoped(m.id, &m.bar, &mut m.plan);
            }
            self.hot.engine.close_fill_scope();
        } else {
            for m in members.iter_mut() {
                self.run_fill_at_open(m.id, &m.bar, &mut m.plan);
            }
        }
        self.fold_run_moment_after_open(members);
    }

    /// [`Self::fold_run_moment`] past its fills at the open, P2 to P7: its own end, and the end of a plain moment whose
    /// open made a fill ([`Self::run_moment_plain_rest`]).
    fn fold_run_moment_after_open(&mut self, members: &mut [RunMember]) {
        // P2: each source's bar joins its series where it lies ([`Self::moment_append`]) and ends its window's forming
        // bar ([`Self::close_forming`]), each series borrowed once, through the entries' bound alone, as
        // `fold_run_bar_after_open`'s
        for m in members.iter() {
            let series = &mut self.hot.bars.as_mut_slice()[m.id];
            series.closed.advance();
            if series.forming.as_ref().is_some_and(|f| f.timestamp <= m.bar.timestamp) {
                series.forming = None;
            }
            self.hot.dirty = true;
        }
        // P3: each with its history, this bar last, as the run lends it. The latest marked bar's time is one number,
        // `i64::MIN` while none is marked (an `Option` held two registers through this loop and spilled a third: F0
        // 2026-12-23, `folio-core 10000 100` +3 instructions a member); a bar marked AT that time is told by the marks.
        let mut open = i64::MIN;
        for m in members.iter_mut() {
            debug_assert!(
                BarHistory::ptr_eq(&self.hot.bars[m.id].closed, &m.history),
                "the run lends its series' history"
            );
            if m.plan.at != self.hot.plan_gen {
                m.plan = self.run_plan(m.id);
            }
            #[cfg(debug_assertions)]
            self.debug_check_run_plan(m.id, &m.plan);
            let marked = self
                .run_mark(m.key, m.plan.account, &mut m.plan.mark, &m.history)
                .map(|bar| bar.timestamp);
            if let Some(t) = marked {
                open = open.max(t);
            }
            m.marked = marked.is_some();
        }
        // P4
        if open != i64::MIN || members.iter().any(|m| m.marked) {
            self.moment_account_checks(open);
        }
        // P5: conditional-order check BEFORE the strategy step, on the bar P1 handed the paper book (`RunMember`'s doc);
        // one read of a bit a moment while nothing is armed
        if self.rare & RARE_EMULATED_ARMS != 0 && self.arms_filed() {
            for m in members.iter().filter(|m| m.marked) {
                self.fire_conditionals_on_bar(m.key, &m.bar, None);
            }
        }
        // P6: P3 moved the marks, which no write count holds, so no equity of an earlier moment is kept
        self.hot.moment_equity.clear();
        self.hot.moment_equity_on = true;
        for m in members.iter().filter(|m| m.marked) {
            self.run_steps(m.id, m.key.symbol, &m.bar, &m.history, &m.plan, 0);
        }
        // P7
        if self.rare & RARE_MOMENT_TAIL != 0 {
            self.run_moment_tail(members);
        }
        self.hot.moment_equity_on = false;
    }

    /// **A PLAIN moment of a history run** (`crate::history::CoreStepper::run`), taken while the run's word
    /// ([`Self::run_moment_owes`]) is zero: [`Self::fold_run_moment`]'s phases, each over every member before the next,
    /// with every gate the word has read left out and each phase written here. P0 has nothing to feed or start; P1 hands
    /// each member's bar to the primary's book (`RunMember`'s doc: each is its symbol's book bar); P2 and P3 go
    /// member by member together (the append moves the series, the closing price the engine's board: neither reads the
    /// other); P4 and P5 have nothing armed; P6 steps each member's hearers in rank and mount order (`step_heard_plain`)
    /// on ONE strategy equity, the account valued at the moment's first ask and kept for its steps
    /// (`Engine::moment_equity`, none valued while no strategy asks), which is what the moment's cache answers each
    /// quiet step while no step writes the account ([`Self::broker_equity`]); P7 holds nothing. The moment it stops
    /// being plain (a book filled at the open, a strategy buffered an order), its rest is
    /// [`Self::run_moment_plain_rest`]'s, today's fold from that point, and the answer is `false`. `true`: the moment
    /// stayed plain and left the word zero.
    ///
    /// Its `MULTI` copy is a core of several engines' (decision 0307 as amended 2026-12-13: a leg on another venue folds
    /// in its moment): each member's bar goes to its own account's book and closing price (`RunPlan::account`, what
    /// `run_fill_at_open` and `run_mark` read), a fill there checked on that book, and a DECLARED hearer is lent its
    /// tables around its step ([`Self::step_heard_plain_declared`]), as its rare step lends them; the run's word reads
    /// the other engines' work ([`Self::extras_owe`]). A fill at its open folds and delivers there
    /// ([`Self::fold_fills_at_open`]), and the moment's P2 to P6 then stay plain while the word is still zero (the
    /// answer is `false`: the boundary and the next step's whole word follow, as after the rare fold). The copy of one
    /// engine keeps the primary's line.
    pub(crate) fn fold_run_moment_plain<const MULTI: bool>(
        &mut self,
        members: &mut [RunMember],
    ) -> bool {
        debug_assert!(
            !self.run_moment_owes(members, self.hot.engine.now_ms),
            "a plain moment owes no rare work"
        );
        debug_assert!(
            members.iter().all(|m| {
                self.hot.bars[m.id].closed.last().is_none_or(|l| m.bar.timestamp > l.timestamp)
            }),
            "a run's bar appends"
        );
        debug_assert!(
            MULTI || self.hot.extra_engines.is_empty(),
            "a core of several engines folds the MULTI copy"
        );
        // P1: the primary's book takes each bar (each member's account's, `MULTI`); a fill there makes the rest of the
        // moment the rare one (`MULTI`: its fills folded and delivered, the rest plain while the word stays zero)
        let mut filled = false;
        let mut j = 0;
        while let Some(m) = members.get(j) {
            j += 1;
            let events = if MULTI {
                debug_assert!(m.plan.account.is_some(), "a plain member has an account");
                let engine = self.engine_mut(m.plan.account.unwrap_or(0));
                engine.client.on_bar_sides_at(m.plan.book, &m.bar, None);
                engine.client.has_events()
            } else {
                self.hot.engine.client.on_bar_sides_at(m.plan.book, &m.bar, None);
                self.hot.engine.client.has_events()
            };
            if events {
                if MULTI {
                    if self.fold_fills_at_open(members, j - 1) {
                        filled = true;
                        break;
                    }
                    self.fold_run_moment_after_open(members);
                    return false;
                }
                self.run_moment_plain_rest::<MULTI>(members, j - 1, None);
                return false;
            }
        }
        // P2 and P3 (`run_mark`'s write), each series through the entries' bound alone, as `fold_run_bar_after_open`'s
        let now = self.hot.engine.now_ms;
        for m in members.iter_mut() {
            let series = &mut self.hot.bars.as_mut_slice()[m.id];
            series.closed.advance();
            if series.forming.as_ref().is_some_and(|f| f.timestamp <= m.bar.timestamp) {
                series.forming = None;
            }
            debug_assert!(
                BarHistory::ptr_eq(&self.hot.bars[m.id].closed, &m.history),
                "the run lends its series' history"
            );
            #[cfg(debug_assertions)]
            self.debug_check_run_plan(m.id, &m.plan);
            if MULTI {
                // the account's own clock, as `run_mark` reads it (every engine's is the moment's: `stamp_clock_at`)
                let engine = self.engine_mut(m.plan.account.unwrap_or(0));
                debug_assert_eq!(
                    m.key.venue, engine.venue,
                    "a run's series reached another venue's engine"
                );
                let now = engine.now_ms;
                engine.write_bar_close(m.key, &mut m.plan.mark, m.bar.close, m.bar.timestamp, now);
            } else {
                debug_assert_eq!(
                    m.key.venue, self.hot.engine.venue,
                    "a run's series reached another venue's engine"
                );
                self.hot.engine.write_bar_close(
                    m.key,
                    &mut m.plan.mark,
                    m.bar.close,
                    m.bar.timestamp,
                    now,
                );
            }
            m.marked = true;
        }
        self.hot.dirty = true;
        // P6 (`run_steps`), ONE strategy equity for the moment: on an account that holds positions valued at the first
        // strategy's ask and kept for the rest (`Engine::moment_equity`), none valued while no strategy asks; on one that
        // holds none (its valuation walks nothing) valued before the steps and written into each (`MULTI`: each step's
        // valued when its strategy asks, `StepEquity`, a cross-venue moment's one or two hearers sharing little)
        use super::strategy_drive::{PLAIN_ASKED, PLAIN_MOMENT, PLAIN_WRITTEN};
        let quiet = if MULTI {
            self.run_moment_plain_steps::<MULTI, PLAIN_ASKED>(members, 0.0)
        } else if self.hot.engine.account.positions.is_empty() {
            let equity = self.hot.engine.empty_book_equity();
            debug_assert_eq!(
                equity.to_bits(),
                self.hot
                    .engine
                    .sizing_equity(self.hot.config.seed_cash, &self.hot.config.price_config)
                    .to_bits(),
                "an account that holds no position is valued off its strategy equity"
            );
            self.run_moment_plain_steps::<MULTI, PLAIN_WRITTEN>(members, equity)
        } else {
            self.hot.engine.forget_moment_equity();
            self.run_moment_plain_steps::<MULTI, PLAIN_MOMENT>(members, 0.0)
        };
        // a moment whose open filled folded its deliveries: the boundary and the next step's whole word follow it
        quiet && !filled
    }

    /// [`Self::fold_run_moment_plain`]'s P6: each member's hearers stepped in rank and mount order
    /// (`step_heard_plain`), their strategy equity lent on `LANE` (`equity` on `PLAIN_WRITTEN`); `false` once a step
    /// was not quiet, whose moment's rest [`Self::run_moment_plain_rest`] then folded.
    ///
    /// `inline(always)`: the plain moment's step loop, in its fold once a moment as it was before it took a lane
    /// (`fold_run_moment_plain`); F0 2026-12-16 on the folio-core rows, the branch perf/equity-increment.
    #[inline(always)]
    fn run_moment_plain_steps<const MULTI: bool, const LANE: u8>(
        &mut self,
        members: &mut [RunMember],
        equity: f64,
    ) -> bool {
        let mut j = 0;
        while let Some(m) = members.get(j) {
            j += 1;
            let step = super::strategy_drive::SeriesBar {
                id: m.id,
                symbol: m.key.symbol,
                bar: &m.bar,
                history: &m.history,
            };
            let mut k = 0;
            // each hearer read in place, its row not copied out of the plan (as `fold_run_plain` reads its own)
            while let Some(hearer) = m.plan.hearers.get(k) {
                k += 1;
                // (a slot a hook's panic emptied: the step skips it, on the reads its hold makes)
                if hearer.stopped {
                    continue;
                }
                let quiet = if MULTI && hearer.plan.declared {
                    self.step_heard_plain_declared(hearer, &step)
                } else {
                    self.step_heard_plain::<LANE>(hearer, &step, equity)
                };
                if !quiet {
                    self.run_moment_plain_rest::<MULTI>(members, j - 1, Some(k - 1));
                    return false;
                }
            }
        }
        true
    }

    /// A `MULTI` plain moment's fills at the open of member `j`, whose book filled (`fold_run_moment_plain::<true>`):
    /// the fills folded and delivered and the members after it at the open, as [`Self::run_moment_plain_rest`] folds
    /// them, then whether the run's word is still zero ([`Self::run_moment_owes`]): `true`, the moment's P2 to P6 stay on
    /// the plain path (no account check, conditional or close is due, and every phase answers as the rare one would);
    /// `false`, they are [`Self::fold_run_moment_after_open`]'s. Cold: a moment whose open filled.
    #[cold]
    #[inline(never)]
    fn fold_fills_at_open(&mut self, members: &mut [RunMember], j: usize) -> bool {
        self.pump_client_as(vike_model::FillMode::NextOpen);
        self.dispatch_applied_fills();
        for m in members[j + 1..].iter_mut() {
            self.run_fill_at_open(m.id, &m.bar, &mut m.plan);
        }
        !self.run_moment_owes(members, self.hot.engine.now_ms)
    }

    /// The rest of a [`Self::fold_run_moment_plain`] moment that stopped being plain, today's fold from where it
    /// stopped: after member `j`'s open made a fill (`hearer` `None`: the fills folded and delivered, the members after
    /// it at the open, then P2 to P7, [`Self::fold_run_moment_after_open`]), or after the strategy of member `j`'s
    /// `hearer`-th hearer buffered something (that step's end, then P6 on from there under the moment's equity cache, as
    /// [`Self::fold_run_moment`] steps, and P7). ONE function both call, so the plain line copies neither.
    fn run_moment_plain_rest<const MULTI: bool>(
        &mut self,
        members: &mut [RunMember],
        j: usize,
        hearer: Option<usize>,
    ) {
        let Some(k) = hearer else {
            // the fills at the open of every member after it fold under the marks of the last close (P2 writes the
            // closes): on a core of one engine one fill scope, each fill's equity moved by that fill alone
            // (`Engine::open_fill_scope`), folded through the scoped twins of the pump
            if MULTI {
                self.pump_client_as(vike_model::FillMode::NextOpen);
                self.dispatch_applied_fills();
                for m in members[j + 1..].iter_mut() {
                    self.run_fill_at_open(m.id, &m.bar, &mut m.plan);
                }
            } else {
                self.hot.engine.open_fill_scope();
                self.pump_client_scoped(vike_model::FillMode::NextOpen);
                self.dispatch_applied_fills();
                for m in members[j + 1..].iter_mut() {
                    self.run_fill_at_open_scoped(m.id, &m.bar, &mut m.plan);
                }
                self.hot.engine.close_fill_scope();
            }
            self.fold_run_moment_after_open(members);
            return;
        };
        // P6's equity cache from here, as the moment's: each step values the account as the plain steps' one equity did
        self.hot.moment_equity.clear();
        self.hot.moment_equity_on = true;
        let m = &members[j];
        let step = super::strategy_drive::SeriesBar {
            id: m.id,
            symbol: m.key.symbol,
            bar: &m.bar,
            history: &m.history,
        };
        // a declared hearer steps plain on a core of several engines alone (`step_heard_plain_declared`)
        let hearer = &m.plan.hearers[k];
        if MULTI && hearer.plan.declared {
            self.end_plain_step_rare::<true>(hearer.slot, &step);
        } else {
            self.end_plain_step_rare::<false>(hearer.slot, &step);
        }
        for (i, m) in members[j..].iter().enumerate() {
            let from = if i == 0 { k + 1 } else { 0 };
            self.run_steps(m.id, m.key.symbol, &m.bar, &m.history, &m.plan, from);
        }
        // P7
        if self.rare & RARE_MOMENT_TAIL != 0 {
            self.run_moment_tail(members);
        }
        self.hot.moment_equity_on = false;
    }

    /// [`Self::fold_run_moment`]'s tail when one is due ([`Self::moment_tail`]): its members as a moment's door hands
    /// them, each appending with its own bar length (each is its symbol's book bar, `RunMember`'s doc), for P7's
    /// widths. Cold: a moment with a close held.
    #[cold]
    #[inline(never)]
    fn run_moment_tail(&mut self, members: &[RunMember]) {
        let bars: Vec<MomentBar<'_>> = members
            .iter()
            .map(|m| MomentBar {
                id: m.id,
                bar: Some(Cow::Borrowed(&m.bar)),
                sides: None,
                appends: true,
                copied: false,
                symbol: m.key.symbol,
                history: None,
                book_ms: m.bar_ms,
            })
            .collect();
        self.moment_tail(&bars);
    }

    /// A close supersedes any forming state of that (or an older) window of series `id`: the forming bar goes, and
    /// the core has something to publish.
    ///
    /// `inline(always)`: as each phase of a moment, both folds call it, and a phase out of line costs a one-series bar
    /// more than its body; F0 2026-12-08, the 13 bar-fold phase marks unmarked together: core-msg +91/bar, folio 100
    /// full +4279/step.
    #[inline(always)]
    fn close_forming(&mut self, id: usize, timestamp: i64) {
        let series = &mut self.hot.bars.as_mut_slice()[id];
        if series.forming.as_ref().is_some_and(|f| f.timestamp <= timestamp) {
            series.forming = None;
        }
        self.hot.dirty = true;
    }

    /// P0 of [`Self::fold_moment`], the INTAKE of series `id`'s closed `bar` (`false` for an id no series has): the
    /// bar filed into every mount input that reads the series (before its stamp; a live moment's bar was filed as it
    /// came too, `runtime/moment.rs`, and filing one again replaces it with itself), every mount that hears the series
    /// and has not started started at the bar's open when the moment `steps` ([`Self::moment_intake_work`]), and the
    /// bar stamped with the series' symbol. The fold names the series by its id from here on, and by its interned
    /// names. The first two are behind ONE `bool` a moment (`RARE_INTAKE_WORK`).
    ///
    /// `inline(always)`: a moment's phase, which both folds call; F0 2026-12-08, the 13 bar-fold phase marks unmarked
    /// together: core-msg +91/bar, folio 100 full +4279/step.
    #[inline(always)]
    fn moment_intake(&mut self, id: usize, bar: &mut Cow<'_, Bar>, steps: bool) -> bool {
        if id >= self.hot.bars.len() {
            return false;
        }
        if self.rare & RARE_INTAKE_WORK != 0 {
            self.moment_intake_work(id, bar, steps);
        }
        // STAMP THE SERIES SYMBOL ONCE, here, so every downstream consumer sees the same
        // bar: the paper client (which already got a stamped COPY below), the closed-bar
        // cache that `OrderBroker::bars` hands back, and the strategy's `on_bar`.
        //
        // Live bars arrive with `symbol: None` — `vike_bridge_core::klines::kline_to_bar`
        // builds them from a venue kline that carries no vike symbol — and the runtime is
        // the first place that KNOWS it (the series' symbol). Withholding it made a mount's `on_bar`
        // structurally unable to tell one series from another, which is why a two-leg
        // strategy could not work live even after its ORDERS were routed correctly.
        //
        // Safe for every existing mount BECAUSE of the opt-in routing lane: a mount that
        // declares no extra symbols routes an order naming `""` or its own symbol to its own
        // and refuses any other (`resolve_intent_key`), so a strategy that now passes this
        // REAL (own) symbol where it used to pass `""` routes exactly where it did before. Before that lane
        // existed this stamp would have sent a real symbol to venues, which is why it was
        // withheld.
        //
        // A bar that ALREADY carries a symbol is left alone (a backtest/seeded bar names
        // its own instrument, and the replayed value is the source of truth). The handle is the
        // series' own, interned when it was filed: a bar interns nothing.
        if let Cow::Owned(b) = bar
            && b.symbol.is_none()
        {
            b.symbol = Some(self.hot.bars.as_slice()[id].key.symbol);
        }
        true
    }

    /// [`Self::moment_intake`]'s work beyond the stamp, while `RARE_INTAKE_WORK` says there is some: the bar
    /// filed into the inputs that read series `id`, then, when the moment `steps` and the bar joins the series (no
    /// re-close, no stale replay), each of the series' hearers that has not started started at the bar's OPEN
    /// ([`Self::start_moment_hearers`], before the moment's fills at it); the flag recomputed after. Out of line: a
    /// core with no input and every mount started never comes here.
    #[inline(never)]
    fn moment_intake_work(&mut self, id: usize, bar: &Bar, steps: bool) {
        if !self.cold.inputs.keys.is_empty()
            && let Some((&key, _)) = self.hot.bars.get_index(id)
        {
            self.feed_inputs(&key, std::slice::from_ref(bar));
        }
        let joins =
            self.hot.bars[id].closed.last().is_none_or(|last| bar.timestamp > last.timestamp);
        if self.cold.mounts_unstarted && steps && joins {
            self.start_moment_hearers(id, bar.timestamp);
        }
        let work = !self.cold.inputs.keys.is_empty() || self.cold.mounts_unstarted;
        set_rare_flag(&mut self.rare, RARE_INTAKE_WORK, work);
    }

    /// P1 of [`Self::fold_moment`], the fills at the OPEN of series `id`'s closed `bar`, which has not joined the
    /// series yet.
    ///
    /// `inline(always)`: a moment's phase, which both folds call; F0 2026-12-08, the 13 bar-fold phase marks unmarked
    /// together: core-msg +91/bar, folio 100 full +4279/step.
    #[inline(always)]
    fn moment_fill_at_open(
        &mut self,
        id: usize,
        bar: &Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        // Paper fills for the engine's own (venue, symbol) fold BEFORE the bar
        // joins the cache: their `on_fill` deliveries see history through bar
        // i-1 at the standing mark — the backtest fill-phase view (fills happen
        // at bar i's OPEN; bar i's close is not knowable at that moment).
        // ⚠ EVERY engine of this exchange, not just its default account. The bar is
        // the paper exchange's fill clock (`ExecutionClient::on_bar`; a real venue
        // adapter's default impl ignores it), and it was delivered only to the engine
        // the venue string resolves — so a SECOND account whose credentials were absent
        // at mount and fell back to `vike_paper::ExecutionClientPaper` held a book
        // nothing ever filled: its strategy's orders rested forever, never filling and
        // never terminalizing, with no error anywhere.
        //
        // `engines_of_venue` is the venue's one account on every single-account core, so the
        // sequence below — including `pump_client`, which already drains every
        // engine — is unchanged there; such a core asks the default alone and builds no list.
        // Resolved once per series and engine set (`series_route`), so no venue text is compared per bar.
        // Whether an engine takes the series is one probe of its symbol set (`accepts_symbol_key`), planned for the
        // sole-account engine (`series_account`).
        // A single-account core's route is its primary alone (`resolve_route` keeps no engine list for it), read
        // with no list copied, when it takes the series' symbol; the position of the series' book in its client
        // is planned with it (`series_book`), so a multi-book paper client finds the book with no hash.
        if self.rare & RARE_MULTI_ACCOUNT == 0 {
            if let Some(engine_index) = self.series_account(id) {
                let book = self.series_book(id);
                self.fill_at_open_of(engine_index, book, bar, sides);
            }
            return;
        }
        self.moment_fill_at_open_multi(id, bar, sides);
    }

    /// [`Self::moment_fill_at_open`] on a single-account core, its account `engine_index` and the position `book` of the
    /// series' book in its client found: the bar handed to that book, which fills on it, and the fills folded. A history
    /// run, which keeps the two found, asks it directly.
    ///
    /// `inline(always)`: P1's body on a single-account core and a run's, once a step; F0 2026-12-08, the 13 bar-fold
    /// phase marks unmarked together: core-msg +91/bar, folio 100 full +4279/step.
    #[inline(always)]
    fn fill_at_open_of(
        &mut self,
        engine_index: usize,
        book: usize,
        bar: &Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        self.engine_mut(engine_index).client.on_bar_sides_at(book, bar, sides);
        // the book's bar clock: what it fills is on the walk of the bar after the decision
        self.pump_client_as(vike_model::FillMode::NextOpen);
        self.dispatch_applied_fills();
    }

    /// [`Self::moment_fill_at_open`] on a multi-account core: every engine of the venue (`engines_of_venue`), its
    /// primary among them. Out of line on purpose: inlined into both folds it held registers across the
    /// single-account path every other core takes, and which callee code size tipped them decided `fold_moment_one`'s
    /// spills (+7 instr/bar from edits that touch no bar line).
    #[inline(never)]
    fn moment_fill_at_open_multi(
        &mut self,
        id: usize,
        bar: &Bar,
        sides: Option<&vike_marketdata::BarSides>,
    ) {
        let symbol = self.hot.bars[id].key.symbol;
        let mut k = 0;
        while let Some(engine_index) = self.series_route_engine(id, k) {
            k += 1;
            if self.engine(engine_index).accepts_symbol_key(symbol) {
                // The series symbol is stamped once in the intake, so a multi-book paper client
                // can route and every consumer agrees on the same bar; single-book clients
                // ignore `bar.symbol` (r7 law intact). A bar folded from quotes carries its
                // sides: the paper book fills a buy on the ask's path and a sell on the
                // bid's (owner, 2026-11-16).
                self.engine_mut(engine_index).client.on_bar_sides(bar, sides);
                self.pump_client_as(vike_model::FillMode::NextOpen);
                self.dispatch_applied_fills();
            }
        }
    }

    /// P2 of [`Self::fold_moment`], series `id`'s closed `bar` appended: moved in when the fold owns it, else the
    /// series' source advances over it (a stepped series is read in place).
    ///
    /// `inline(always)`: a moment's phase, which both folds call; F0 2026-12-08, the 13 bar-fold phase marks unmarked
    /// together: core-msg +91/bar, folio 100 full +4279/step.
    #[inline(always)]
    fn moment_append(&mut self, id: usize, bar: Cow<'_, Bar>) {
        match bar {
            Cow::Owned(b) => self.hot.bars.as_mut_slice()[id].push(b),
            Cow::Borrowed(_) => self.hot.bars.as_mut_slice()[id].closed.advance(),
        }
    }

    /// The ONE fold of a venue event, shared by the `Ingest::Event` and `Ingest::GatewayEvent` arms of
    /// [`Self::dispatch`] (the second is the first plus a cursor, so it must not grow a second copy of
    /// this body). `now_all` is the dispatch's single clock read; `ring` is the gateway ring's
    /// account (`GatewayEvent::route_key`) for the second arm and `None` for the first. The event's order is named by
    /// its KEY (decision 0317), by which it is routed, numbered and folded with no name read.
    ///
    /// `inline(always)`: live path, runtime_latency's; it keeps the hot `Event` arm what it was before the body moved
    /// out of it: the one place the p99<10µs gate runs through is still a single function with the fold inline, and
    /// the `GatewayEvent` arm gets its own copy of the code, not a call the hot arm pays for. F0 2026-12-08 unmarked:
    /// core-msg +1/bar, tick-core-msg +4/quote.
    #[inline(always)]
    fn fold_venue_event(&mut self, event: Event, now_all: i64, ring: Option<AccountRef>) {
        if let (Some(tid), Event::Fill(f)) = (self.hot.config.panic_on_trade_id.as_deref(), &event)
            && f.trade_id == tid
        {
            panic!("injected fault: trade_id {tid}");
        }
        // An adopted operator's stop (no mount owns it) may be the order this event ENDS: its ownership
        // line is forgotten after the fold. One read of its bit while none is adopted; the work is
        // out of line (`forget_ended_operator_stops`, `#[inline(never)]`).
        let may_end_a_stop = self.rare & RARE_OPERATOR_STOPS != 0
            && matches!(
                event,
                Event::OrderCanceled(_)
                    | Event::OrderFilled(_)
                    | Event::OrderExpired(_)
                    | Event::OrderRejected(_)
            );
        // ⚠ THE FOLD'S VERDICT GATES THE DRIVE (hostile-venue hardening). `contingency_event`
        // is classified from the EVENT ALONE, so before this the bracket/OCO/OTO machinery
        // reacted to events the engine had REFUSED — "invalid transitions are dropped" did
        // not extend to it. A venue frame naming an unknown order client id is dropped and counted into
        // `events_dropped_order_unknown`, yet a fabricated `OrderFilled` on one OCO leg still
        // cancelled its SIBLING (name the take-profit ⇒ the stop-loss goes and the position
        // is left NAKED), and a fabricated fill on a bracket entry still armed its held OTO
        // children into real venue orders. Legitimate events are untouched: they fold
        // `Applied`, so an accepted terminal drives exactly what it drove before.
        //
        // ONLY THIS LANE IS GATED. `pump_client` and `publish_and_drive_outbox` carry
        // events synthesized IN-PROCESS, not venue frames — and gating the latter would be
        // an outright REGRESSION: `gate_and_register` publishes `OrderDenied` for an order
        // it deliberately never registered, so that event folds `Dropped` BY DESIGN, and
        // suppressing its drive would orphan a denied bracket entry's held children forever
        // (`contingency_terminal`'s own doc: "a denied bracket entry must cascade-drop its
        // held children, never orphan them"). A venue cannot reach that path: `Event` is
        // never deserialized from a venue payload — every venue frame goes through a
        // per-venue `event_mapper`, and no bridge constructs `OrderDenied`.
        // `ring` is `None` on the hot `Event` arm (a constant after inlining), so that arm still
        // makes the call it always made.
        // An event naming an order is routed by its key and its order numbered once, on the engine it routes to: every
        // read below names the order by that number.
        let key = event.order_client_id().copied();
        let (routed, order) = match key {
            Some(key) => self.route_keyed(&event, key, ring),
            None => (self.route_event_via(&event, ring), None),
        };
        // A fired core-held stop's close the venue ends unfilled: how, for the re-arm sweep (`core_held.rs`). One
        // bit read while no fired stop is watched (`RARE_FIRED_STOPS`); the capture is out of line (`fired_stop_end`,
        // `#[cold]`) and numbers only that close's end.
        let stop_end = if self.rare & RARE_FIRED_STOPS == 0 {
            None
        } else {
            fired_stop_end(&self.cold, &self.hot.orders, &event, order)
        };
        // Live-runtime OTO/OCO: capture this REAL-venue event's effect on the contingency
        // book BEFORE `event` is consumed by the bus (the shared `contingency_terminal`
        // classifier `pump_client` also uses), then drive it AFTER the engine has folded the
        // event. A terminal `OrderFilled` ARMS this leg's held OTO children + cancels its OCO
        // siblings (matching the paper oracle's `apply_contingency`); a terminal
        // (`Canceled`/`Rejected`/`Expired`) arms them for what the order filled before it, or
        // cascade-drops them when it filled nothing (the oracle's `expire_children_of`). A partial
        // fill leaves the group resting. The leg is
        // found by its number on the engine the event routes to; an event that routes nowhere folds
        // `Dropped` and drives nothing.
        let contingency_event = match routed {
            Some(engine_index) => self.contingency_terminal(engine_index, order, &event),
            None => None,
        };
        // A venue LIQUIDATION of a position a mount holds is booked into its closed trades after the fold
        // (`closed_trades.rs`'s "What is booked"): it reaches no strategy as a fill. One length read on a
        // mount-less core, one discriminant test beside it; the facts are read out of line.
        let liquidated = if !self.hot.mounts.is_empty()
            && let (Event::PositionLiquidated(p), Some(engine_index)) = (&event, routed)
        {
            self.liquidation_of(engine_index, p).map(|l| (engine_index, l))
        } else {
            None
        };
        // The OMS states this fold (`execution_report.rs`): the event is kept for its report before the bus consumes
        // it. One bool and one length on an event that names no order (the gated empty-id fill); the copy and the
        // report are out of line.
        let report = self.kept_for_report(&event);
        let fold = match routed {
            Some(0) => self.hot.bus.publish_numbered(event, order, &mut self.hot.engine),
            Some(i) => {
                self.hot.bus.publish_numbered(event, order, &mut self.hot.extra_engines[i - 1].1)
            }
            // §5.4 — UNATTRIBUTED. A foreign fill on a venue this process runs several
            // accounts of: no stamped key, no order of ours, and two engines claim its
            // symbol. It is REPORTED rather than folded into the venue's default account's
            // ledger, which is the sentence `engine_index_for_venue_symbol`'s own doc has
            // carried since the ambiguity was made to answer `None` — *"that is reconcile's
            // territory, not this lane's"*. Reconcile sees the venue's own position report
            // per account and re-converges whatever this leaves; folding it here would put
            // a stranger's size and price into a book that never traded them, and no later
            // pass can tell that apart from a real position.
            //
            // `EventBusFold::Dropped` is the honest answer for the contingency drive below: nothing
            // moved, so nothing this fill might have named may arm or cancel.
            //
            // The same arm takes a venue-tagged event of a venue with NO default account here when
            // no stamped key, order id or ring names one of its labelled accounts and the venue does
            // not have exactly ONE live account (`route_venue_without_default`): that event used to
            // go to engine 0, i.e. to ANOTHER exchange's engine, where a fill panicked the venue
            // assert, an unstamped funding payment or liquidation was booked into the wrong book,
            // and a stamped one was dropped by the engine's own key check. It is refused here, never
            // folded elsewhere.
            //
            // The body is OUT OF LINE (`refuse_unattributed`, `#[cold]`): this function is
            // `#[inline(always)]` into both `dispatch` arms, so anything written here is copied twice
            // into the fold the latency gate measures.
            None => {
                self.refuse_unattributed(&event, now_all);
                EventBusFold::Dropped
            }
        };
        if let Some(event) = report {
            let cause = super::execution_report::ExecutionReportCause::Event {
                event: &event,
                fold,
                request: None,
            };
            self.journal_execution_report(routed, cause, ring, now_all);
        }
        self.pump_client();
        if may_end_a_stop {
            self.forget_ended_operator_stops();
        }
        if let Some((close, ended)) = stop_end
            && fold == EventBusFold::Applied
        {
            self.note_fired_stop_end(close, ended);
        }
        if let Some((engine_index, liquidation)) = liquidated
            && fold == EventBusFold::Applied
        {
            self.book_liquidation(engine_index, liquidation);
        }
        match contingency_event {
            // The `fold` guards sit on the ARMS rather than wrapping the whole `match`, so
            // the overwhelmingly common no-bracket path — `contingency_terminal`
            // early-returns `None` on an empty book — never evaluates the comparison.
            // A terminal too (`Ended`): it can release a parent's children at their share of what it filled.
            Some((leg, drive)) if fold == EventBusFold::Applied => {
                self.drive_contingency(leg, drive, now_all);
                // fold the release submits / sibling cancels / resizes the drive just queued
                self.pump_client();
            }
            // A terminal-shaped event the engine REFUSED. Per-order and fault-adjacent
            // (never per-tick), and it is the one signature a fabricated venue frame leaves.
            // A terminal-shaped event the engine REFUSED. Per-order and fault-adjacent
            // (never per-tick), and it is the one signature a fabricated venue frame leaves.
            Some((leg, _)) => tracing::warn!(
                target: "vike_execution::oms",
                order_client_id = %self.name_of_number(leg),
                "contingency drive SUPPRESSED: the engine dropped this terminal event \
                 (unknown order client id / illegal transition / replay), so it arms and cancels \
                 nothing"
            ),
            None => {}
        }
        self.hot.dirty = true;
        self.hot.dirty = true;
    }

    /// **Say that a venue event was refused as UNATTRIBUTED — at a bounded rate.** Reached only from
    /// the `None` arm of [`Self::fold_venue_event`], so it is `#[cold]` and `#[inline(never)]`: the
    /// hot function it is inlined into carries one call and none of this.
    ///
    /// The first [`UNATTRIBUTED_FULL_LINES`] events of each KIND get the full treatment: a WARN and a
    /// recent-events note (both allocate). After that the event is only COUNTED (`u32` adds, no
    /// allocation, no log), and one summary WARN per [`UNATTRIBUTED_WINDOW_MS`] of core clock carries
    /// the counts. The window opens at the first counted event, so an event after a quiet spell never
    /// reports a stale count; a flood that stops inside a window leaves its last count unreported.
    /// The state is a lazily boxed, core-local log: not serialized, not state-hashed, not published.
    ///
    /// `now_ms` is the dispatch's own clock read; this takes none of its own (a replay core's clock
    /// hands out one recorded stamp per read).
    #[cold]
    #[inline(never)]
    fn refuse_unattributed(&mut self, event: &Event, now_ms: i64) {
        let (slot, venue, symbol, note) = match event {
            Event::Fill(f) => (
                0,
                f.venue.word(),
                f.symbol.as_str(),
                NoteCoreRouting::UnattributedFill { venue: f.venue, symbol: f.symbol },
            ),
            Event::Funding(f) => (
                1,
                f.venue.word(),
                f.symbol.as_str(),
                NoteCoreRouting::UnattributedFunding { venue: f.venue, symbol: f.symbol },
            ),
            Event::PositionLiquidated(p) => {
                let note =
                    NoteCoreRouting::UnattributedLiquidation { venue: p.venue, symbol: p.symbol };
                (2, p.venue.word(), p.symbol.as_str(), note)
            }
            Event::AccountState(a) => (
                3,
                a.venue.word(),
                "",
                NoteCoreRouting::UnattributedAccountState { venue: a.venue },
            ),
            // a commission adjustment of a fill that names no order of ours: counted with the others, but named
            Event::CommissionCorrection(f) => {
                let note = NoteCoreRouting::UnattributedCommissionCorrection {
                    venue: f.venue,
                    symbol: f.symbol,
                };
                (4, f.venue.word(), f.symbol.as_str(), note)
            }
            // every other event: not this tap's business (audited 2026-10, I-21)
            _ => (4, "", "", NoteCoreRouting::UnattributedOther),
        };
        let kind = UNATTRIBUTED_KINDS[slot];
        let log = self.cold.unattributed.get_or_insert_with(Default::default);
        if log.full[slot] < UNATTRIBUTED_FULL_LINES {
            log.full[slot] += 1;
            tracing::warn!(
                target: "vike_core::core",
                venue,
                symbol,
                "UNATTRIBUTED venue {kind}: it names no order this process placed and no single \
                 account of its venue can own it (several accounts could, or none runs here, and \
                 nothing names one), so NOTHING was folded. Each account's own reconcile pass \
                 re-converges its book against the venue's per-account position report."
            );
            self.say_routing(note);
            return;
        }
        log.suppressed[slot] = log.suppressed[slot].saturating_add(1);
        match log.window_end_ms {
            None => log.window_end_ms = Some(now_ms.saturating_add(UNATTRIBUTED_WINDOW_MS)),
            Some(end) if now_ms >= end => {
                let [fills, fundings, liquidations, account_states, others] = log.suppressed;
                log.suppressed = [0; UNATTRIBUTED_KINDS.len()];
                log.window_end_ms = Some(now_ms.saturating_add(UNATTRIBUTED_WINDOW_MS));
                tracing::warn!(
                    target: "vike_core::core",
                    fills,
                    fundings,
                    liquidations,
                    account_states,
                    others,
                    window_ms = UNATTRIBUTED_WINDOW_MS,
                    "UNATTRIBUTED venue events SUPPRESSED since the last report (each kind logs \
                     its first few in full, then only this count): nothing was folded. Each \
                     account's own reconcile pass re-converges its book."
                );
            }
            Some(_) => {}
        }
    }

    /// Is `g` an event this core already holds: the ring's cursor for its account is in the SAME
    /// epoch and at or past `g`'s `seq`? Inside one epoch the gateway delivers strictly after the
    /// cursor, so such an event is a redelivery (a reader that reconnected with events still in
    /// flight, a resume point older than the core's own). A different epoch is never a redelivery
    /// (a restarted gateway's ring begins again), and an account with no cursor yet has none to
    /// be at or below. The decision reads only the held cursor, so the journal and the live fold
    /// agree and a replay of the journal never needs it. [`EventRingCursor::after`] stays the ONE
    /// advance rule: this only asks whether there is anything to advance. Out of line: the cursors are
    /// `CoreCold`'s, which no inlined fold code names.
    #[inline(never)]
    fn gateway_redelivered(&self, g: &GatewayEvent) -> bool {
        self.cold.gateway_cursors.iter().any(|(key, held)| {
            *key == g.route_key
                && held.gateway_epoch == g.cursor.gateway_epoch
                && g.cursor.sequence <= held.sequence
        })
    }

    /// Hold the cursor of the gateway ring `route_key` names (journal v18): the resume point the next
    /// `Snapshot` stamps and a restart presents. A linear scan over one entry per gateway account; the
    /// first event of an account pushes it, later ones advance it by [`EventRingCursor::after`], the
    /// one rule the boot restore's tail fold uses too. Out of line, as `gateway_redelivered` is.
    #[inline(never)]
    fn note_gateway_cursor(&mut self, route_key: AccountRef, cursor: EventRingCursor) {
        match self.cold.gateway_cursors.iter_mut().find(|(key, _)| *key == route_key) {
            Some((_, held)) => *held = held.after(cursor),
            None => self.cold.gateway_cursors.push((route_key, cursor)),
        }
    }
}

#[cfg(test)]
#[path = "tests/live_boundary.rs"]
mod live_boundary_tests;
