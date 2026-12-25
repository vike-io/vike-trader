//! HOT: runs on every bar and quote of a usual run (the `CoreStepper` doors F0 drives); no split without an F0.
//! **The history stepper** ([`CoreStepper`]): the live core's fold, driven through history one instant at a
//! time on the CALLING thread, so a backtest can run the same fold paper and live run.
//!
//! # The contract
//!
//! - **The same fold.** A stepper holds the `CoreThread` [`crate::spawn_core`] builds (`prepare_engines`, then
//!   `assemble_core`), with no OS thread, no channel and no waker (`self_wake` stays `None`). [`CoreStepper::send`] is the live core's
//!   per-message door (`handle`: the panic guard, the dispatch, the fill deliveries), [`CoreStepper::boundary`] the
//!   work its drain loop does after a batch, [`CoreStepper::finish`] its end (`teardown`). Nothing here re-spells a
//!   step of the fold; the live loop keeps only its channel and its publish cadence.
//! - **The history clock.** The core reads time only through `CoreConfig::clock`: [`CoreStepper::new`] makes it a
//!   closure over an `AtomicI64` that only [`CoreStepper::at`] moves, and only forward. No wall clock is read per
//!   message, at a boundary or anywhere here.
//! - **Nothing only a live node needs runs**, refused at [`CoreStepper::new`] or set there: no journal (so no
//!   fence, no stall check, no `Snapshot`); no stuck-order, dead-man, link dead-man or in-flight-confirm sweep; no
//!   core GTD sweep (the paper book expires a GTD order on its own bar clock, `OrderExpiry`); no state file (state
//!   dir, state save, ownership log); no readiness gate, equity sampler or portfolio snapshot timer; the
//!   recent-events ring off (`recent_events_cap = 0`, which no live core sets: it renders no line); one publish,
//!   in `finish`. And the engines FREE their finished orders (`vike_execution::execution_engine::OrderRegistry::free_finished`,
//!   which no live engine sets), and the published list at `finish` holds the orders not freed yet. The bus drops each event where it
//!   folded (`vike_execution::EventBus::drop_folded_events`: the ring reads no log), and the fills of an engine's OWN
//!   book, when it mints each trade id once (the paper book), skip the trade-id ledgers
//!   (`vike_execution::Engine::trust_own_book_trade_ids`): a fill any other way in (a message [`CoreStepper::send`]
//!   folds, a reconcile) meets them as on a live core, and a question by trade id about an own-book fill (a commission
//!   correction, a reconcile report) does not find it. The risk clock (`CoreConfig::price_only`) and the funding lane stay as a caller sets them.
//! - **Live-only bookkeeping is skipped** (the «yes» of 2026-12-15, F0 against main: -23.78 instr/bar on
//!   `core 1000000`, -458 an order; -808 an order on `core-count`, -669 on `xv-core`; every line the same): a finished
//!   order does not linger its 5 minutes but is freed at the tail of the dispatch that saw it end (`assemble_core` sets
//!   a history core's linger to 0: a paper book answers nothing after an order's end; a refusal id waits for its
//!   event's delivery, `TerminalQueue::push_back_undelivered`), so `finish`'s list no longer holds the orders that
//!   ended in the last 5 minutes of history; a freed id is not kept spent (decision 0207's
//!   amendment of that day: an explicit id brought again is refused only when it is of the core's minted space); a
//!   plain order's id carries no intent label read off the book (decision 0270's amendment of that day); and an
//!   own-book fill computes no ledger day (`vike_execution::account::Account::apply_unique_fill_at`). Each is the
//!   same code as a live core's, chosen by the freeing registry: no flag, no second copy of a rule.
//! - **The driver's order**, per instant `T` of history: [`CoreStepper::at`]`(T)`, every message of `T` through
//!   [`CoreStepper::send`] (a quote through [`CoreStepper::quote`], read in place) and the series with a bar closing at
//!   `T` through [`CoreStepper::moment`], one
//!   [`CoreStepper::boundary`]; then, while [`CoreStepper::next_deadline`] is before the next instant, `at` it and
//!   `boundary` again (a due timer or an open moment's timeout, which a live core reaches through its waker).
//! - **The history run** ([`CoreStepper::run`]) is that order for series alone, to their end, in ONE call: the same
//!   phases, each step under the panic guard of [`CoreStepper::moment`] but a STRETCH of plain steps (below), with what
//!   a step would ask again of facts that did not move taken once per run (each source held and lent in place, the
//!   members' rank order, each series' plan rows under the plan generation). A step whose rare-work word is zero
//!   (`CoreThread::run_owes`: nothing armed, held, due or to tell, every hearer plain) folds on the PLAIN path, the
//!   step's every-step work in one line with no boundary or deadline after it, until a book fills or a strategy buffers
//!   something, where today's fold takes the rest; the tick run ([`CoreStepper::run_quotes`]) has the same plain path
//!   per quote (`CoreThread::run_quote_owes`). **The history run guards a stretch of plain steps, the live core each
//!   message** (decision 0302, amended 2026-12-08): the steps that follow one another on the plain path fold under ONE
//!   guard, each with its own clock and its own word, and a panic in any of them enters the safe state at that step as
//!   a guard of its own would, the steps before it folded and kept: a plain step leaves the guard's tail nothing to
//!   deliver (a debug build asserts it after every step of a stretch).
//! - **A trade-count series** (`"60t"`, decision 0315) is filed with its bars' closes beside them
//!   ([`CoreStepper::count_series`], whose handle carries the closes) and folds through its own doors: to its end in
//!   ONE call by [`CoreStepper::count_run`] (the history run's body, plain path and word, each step at its bar's close),
//!   or bar by bar through [`CoreStepper::count_moment`]: each bar a moment alone, the clock at its close, every law of
//!   the form "open + width" reading the bar's own width.
//! - **Bars are read in place.** A series filed by [`CoreStepper::series`] is the caller's immutable bars, and
//!   [`CoreStepper::moment`] folds the next of them with no message, no name lookup and no copy: the core keeps
//!   none of its own. One difference from a live bar: the source's bars are stamped with the series' symbol when
//!   filed, so an input that is also a stepped series reads them stamped (a live input is fed a bar before its stamp).
//!   A view of one loaded series (`vike_marketdata::BarSeriesShared`: a walk-forward window, a searched point), as
//!   the simulator runs one, files through [`CoreStepper::series_view`] ([`CoreStepper::count_series_view`] for a
//!   trade-count one): all of the series in place, a window copied once at filing.
//! - **A moment folds in the simulator's order.** The series closing at `T` on one venue are ONE moment
//!   (`CoreThread::fold_moment`): every member's fills at its open, then every bar, every closing price, the account
//!   checks once, the conditionals, the strategies series by series in the cross-section's order (decision 0300's
//!   slot rule) and mount by mount, and the `fill = "close"` fills after the last step. A live core folds the same
//!   phases over the one bar each `Ingest::BarClose` brings.
//! - **A strategy's panic is the live core's safe state**: the engine halts, [`CoreStepper::fault`] says why, and
//!   the run goes on halted, as a live core would.
//! - **Orders by number** (decision 0317, plan D's N2): the freeing registry is what makes a core a history one, and
//!   a history core reaches its plain orders, and folds every answer of its books, by the order's number
//!   (`crate::runtime`'s `apply/numbered.rs`): no order is asked by its name in a run that places no group, bracket,
//!   emulated order, arm, held release or rebalance (their verbs still lower by text).
//!   The order's text is still minted, and published at [`CoreStepper::finish`]; no strategy hears it (plan D's
//!   B3: `vike_model::OrderEvent` carries none, sdk-9). A book that answers typed answers a drain's submit BY RETURN
//!   (plan D's C2, decision 0310's item 5: `vike_execution::ExecutionClient::submit_born`,
//!   `CoreThread::answers_by_return`): its `Submitted` and `Accepted` fold where the pump after it would have folded
//!   them first (`CoreThread::fold_born`). Its registry keeps each numbered order as a FLAT row, no record (plan D's
//!   N7: `vike_execution::execution_engine::OrderRegistry`'s module doc, "A flat row").
//! - **Two read doors, off the fold.** [`CoreStepper::closed_ledger`] reads a mount's closed trades as the core
//!   booked them (`CoreHot::mount_closed`, decision 0271 item 8), and [`CoreStepper::run_sampled`] is
//!   [`CoreStepper::run`] telling a [`StepSink`] after EVERY step (a plain step inside its stretch, any other after
//!   its boundary) what a [`CoreRead`] reads: the engines and those ledgers, a backtest's equity curve and trades.
//!   [`CoreStepper::run`] is the same loop with the sink `()`, which does nothing; neither door adds a field. A
//!   backtest's record reads two more at the run's end: [`CoreStepper::failures`], and [`CoreStepper::rejections`],
//!   the one list only a history core keeps (`CoreCold::history_rejections`, armed by [`CoreStepper::new`], pushed out
//!   of line at a rejection's delivery: a live core's is `None` and keeps nothing). It keeps the newest, as many as the
//!   denials the core keeps, and counts them all ([`CoreStepper::rejections_total`]).
//! - **The run's end**: [`CoreStepper::stop_mounts`] tells every started mount `on_stop`, as the simulator ends a run,
//!   before the record is read and [`CoreStepper::finish`] publishes, and answers the orders no bar is left to fill
//!   that an engine still holds live (a market order, an order an `on_stop` placed), which a backtest's record lists
//!   as dropped.
//!
//! It switches nothing: the simulator stays the backtest engine. `crates/vike-core/benches/core_stepper.rs` holds
//! the two against each other, fill for fill.
//!
//! `src/history.rs` is the HISTORY STEPPER (`CoreStepper`): the same `CoreThread`, assembled with no thread and driven on
//! the calling thread on a history clock, nothing live-only armed. Its module doc is the contract: the bar and quote
//! doors, the RUN door (`CoreStepper::run`, `run_quotes`), its PLAIN path, the trade-count doors (decision 0315),
//! orders by number and the two read doors (`CoreStepper::closed_ledger`; `CoreStepper::run_sampled`, the run telling a
//! `StepSink` after every step: `run` is it with the sink `()`, so the run's loops are generic over the sink and F0
//! measures the `()` copy). It borrows the live loop's pieces rather than copying them (`crates/vike-core/src/runtime/run_loop.rs`'s
//! `arm_start_timers`, `boundary` and `teardown`, `crates/vike-core/src/runtime/spawn.rs`'s `prepare_engines`), so a
//! block added to `run`'s boundary or end reaches a backtest too; the publish cadence stays in `run`. Its door refusals
//! (a leg, an input) are `mount_legs_resolution`'s and `open_mount_inputs`'.
//! ⚠ A phase added to `fold_moment_one` or `fold_moment` is added to the run's fold (`fold_run_bar`, `fold_run_moment`),
//! and there to its PLAIN path (`fold_run_plain`, `fold_run_moment_plain`) or gated in its word (`run_owes`); a boundary block's gate joins the
//! word; a step added to `fold_quote` joins `fold_quote_plain` or `run_quote_owes` (`crates/vike-core/src/runtime/dispatch.rs`'s
//! `fold_moment_one` and `run_quote_owes`). `crates/vike-core/tests/wiring/history_stepper/plain_path_source.rs`'s
//! `the_plain_path_folds_every_phase_of_the_run` pins each fold's phases. ⚠ The order events a step's own orders raise
//! in the same fold are lent that step's equity (`crates/vike-core/src/runtime/strategy_drive.rs`'s `kept_step_equity`):
//! its key counts no price write, so it never outlives its fold (`fold_guarded`) nor reaches another moment's fold
//! (`fold_held`). ⚠ The count copies (`run_one::<true>`, `fold_run_bar::<true>`, `fold_run_plain::<true>`) are a second
//! instantiation of the run's body, so only `crates/vike-core/benches/core_count_stepper.rs` drives them, never
//! `core_stepper`'s binary nor `count_stepper`'s. A live count bar takes ONE `dispatch` arm into the cold `count_ingest`,
//! and ⚠ keeps no close of its own on `CoreThread` (`crates/vike-core/src/runtime/dispatch.rs`'s `count_bar_close`).
//! ⚠ **A history core asks no order by its name** (plan D's N2, decision 0317: `crates/vike-core/src/runtime/apply/numbered.rs`'s
//! module doc says what still lowers by text). Its book answers a drain's submit BY RETURN (`CoreThread::answers_by_return`,
//! `CoreThread::fold_born`): ⚠ a fold moved between those steps and the pump after them breaks the born twin tests
//! (`crates/vike-core/src/runtime/tests/own_book_in_place/born_orders.rs`). `vike-backtest` names it and drives it under
//! `[run] events` (`crates/vike-backtest/src/run/profile/events.rs`'s `EventsEngine`): `core` and `both` run a bar
//! backtest on it (`crates/vike-backtest/src/run/core_route.rs`'s `run_on_core`; `both` runs the simulator beside it and
//! answers the core's record), every other door REFUSES them in words (`RunEventsNotBuilt`), and an absent key is still
//! the simulator. `crates/vike-core/benches/core_stepper.rs` compares the two (it names the simulator through a
//! DEV edge with no features, so the simulator's `test-support` equity rebuild stays off).

use std::borrow::Cow;
use std::hash::BuildHasherDefault;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use vike_execution::ExecutionClient;
use vike_marketdata::interval::bar_close;
use vike_marketdata::{Bar, Symbol, TickQuote, WordHash};
use vike_model::{SeriesKey, Venue};

use crate::BarHistory;
use crate::runtime::{
    CoreSeries, CoreThread, MomentBar, RARE_OPEN_MOMENTS, RARE_TIMERS, RunMember, RunPlan,
};

mod reads;
mod setup;
mod types;

pub(crate) use types::HistoryRejections;
pub use types::{CoreRead, CoreRejection, CountSeriesId, SeriesId, StepSink};

/// The live core's fold stepped through history on the calling thread (the module doc).
pub struct CoreStepper<C: ExecutionClient> {
    core: CoreThread<C>,
    /// The history clock `CoreConfig::clock` reads.
    now: Arc<AtomicI64>,
    /// The members' buffer of [`CoreStepper::moment`]: empty between moments, its allocation kept, so a moment of
    /// several members allocates and frees no list once it has held as many. Each member holds a COPY of its source's
    /// next bar (`MomentBar::stepped`; the fold advances the source over its own), so the buffer borrows nothing and
    /// keeps no lifetime to change: the lifetime-changing `collect` this replaced cost +104 instr/step whenever thin
    /// LTO left it out of line, which a change elsewhere in the binary decided (F0, 2026-12-02).
    members: Vec<MomentBar<'static>>,
}

/// The next bar of each of `members` for one moment, into `bars` (empty), each a copy of its series' next bar in
/// `series` (`member_of`); the members close at one instant on one venue. A free function, not inside
/// [`CoreStepper::moment`]: a method of the generic stepper is compiled into each crate that names it, and this body
/// there moved that crate's codegen elsewhere (F0 of batch #3812: `core` +9 instr/bar, +8 of it in the mounted
/// strategy's `on_bar`, which nothing here touches).
fn gather(
    members: &[SeriesId],
    series: &indexmap::IndexMap<SeriesKey, CoreSeries, BuildHasherDefault<WordHash>>,
    bars: &mut Vec<MomentBar<'static>>,
) {
    let mut close = None;
    for &SeriesId(id) in members {
        let series = &series[id];
        let at = series
            .closed
            .upcoming()
            .map(|b| (series.key.venue, bar_close(b.timestamp, series.bar_ms)));
        assert!(
            close.is_none() || at == close,
            "a moment's members close at one instant on one venue"
        );
        close = at;
    }
    bars.extend(members.iter().map(|&SeriesId(id)| member_of(id, &series[id].closed)));
}

/// Each of a history run's `members` on to its source's next bar, at the run's OWN position (the bar after the one
/// the last step folded, which joined the series: no series is read), that bar taken into the member for the step,
/// and the instant they all close at; `None` once every member's source is spent. A free function, as [`gather`], so
/// it is compiled once, here.
///
/// # Panics
/// When a member's source is spent while another's is not, or two members' next bars close at different instants (a
/// run's moment holds every venue's series of its instant, decision 0307 as amended 2026-12-13).
fn run_step(members: &mut [RunMember]) -> Option<i64> {
    let mut close = None;
    let mut spent = 0;
    for m in members.iter_mut() {
        match m.history.upcoming() {
            Some(next) => {
                let at = Some(bar_close(next.timestamp, m.bar_ms));
                assert!(close.is_none() || at == close, "a moment's members close at one instant");
                close = at;
                m.bar = next.clone();
                m.history.step_on();
            }
            None => spent += 1,
        }
    }
    assert!(spent == 0 || spent == members.len(), "a run's members' sources are spent together");
    close
}

/// [`run_step`] with each member's next bar read off its series (`BarHistory::through_next`, the series in `series`),
/// not the run's own position: while the core is halted (a panic may have cut the last step short before a bar joined
/// its series, which then folds again, as the next `CoreStepper::moment` would) or a moment a message opened is open
/// (its timeout may file a bar of its own). The same answer and the same panics.
fn run_step_read(
    members: &mut [RunMember],
    series: &indexmap::IndexMap<SeriesKey, CoreSeries, BuildHasherDefault<WordHash>>,
) -> Option<i64> {
    let mut close = None;
    let mut spent = 0;
    for m in members.iter_mut() {
        let s = &series[m.id];
        match m.history.through_next(&s.closed) {
            Some(open) => {
                let at = Some(bar_close(open, s.bar_ms));
                assert!(close.is_none() || at == close, "a moment's members close at one instant");
                close = at;
                if let Some(bar) = m.history.last() {
                    m.bar = bar.clone();
                }
            }
            None => spent += 1,
        }
    }
    assert!(spent == 0 || spent == members.len(), "a run's members' sources are spent together");
    close
}

/// [`CoreStepper::count_series`]' times found out of order by its one pass: the panic of the first of its two rules
/// some bar breaks, in the rules' order (each bar closes at or after its open, then each opens at or after the close
/// before it). One of them fails: the pass checks exactly the two together. Cold: a filing that panics.
#[cold]
#[inline(never)]
fn count_times_out_of_order(bars: &[Bar], closes: &[i64]) {
    assert!(
        bars.iter().zip(closes).all(|(b, &close)| b.timestamp <= close),
        "a trade-count bar closes at or after its open"
    );
    let later: &[Bar] = bars.get(1..).unwrap_or_default();
    assert!(
        later.iter().zip(closes).all(|(next, &close)| close <= next.timestamp),
        "a trade-count bar opens at or after the close before it"
    );
}

/// The instant a history run's next step closes at (its first member's next bar's close), `None` once that source is
/// spent.
fn run_next(members: &[RunMember]) -> Option<i64> {
    let m = members.first()?;
    Some(bar_close(m.history.upcoming()?.timestamp, m.bar_ms))
}

impl<C: ExecutionClient> CoreStepper<C> {
    /// Move the history clock to `now_ms`: every message and boundary until the next `at` is stamped with it.
    ///
    /// # Panics
    /// When `now_ms` is before the clock: history moves forward only.
    pub fn at(&mut self, now_ms: i64) {
        let was = self.now.load(Ordering::Relaxed);
        if now_ms < was {
            clock_moved_back(now_ms, was);
        }
        self.now.store(now_ms, Ordering::Relaxed);
    }

    /// **The TICK RUN**: fold every quote of `(venue, symbol)` that `quotes` yields, in ONE call, as the module doc's
    /// driver folds them: at each quote [`Self::at`] its time, [`Self::quote`]'s fold under its panic guard, then
    /// [`Self::boundary`], then every deadline before the next quote's time (at it, `boundary` again). A deadline after
    /// the last quote is the caller's ([`Self::next_deadline`]), as is anything between the quotes (a run folds no
    /// other message). Each quote is read where `quotes` hands it (it may make them as it goes), the pair's names typed
    /// once by the caller as [`Self::quote`]'s are. A quote whose rare-work word is zero (`CoreThread::run_quote_owes`,
    /// asked whole after a quote that was not plain and only for its clock's fact after one that was) folds on the
    /// PLAIN path (`CoreThread::fold_quote_plain`), and one that stayed plain is followed by no boundary and no
    /// deadline, as [`Self::run`]'s plain step.
    ///
    /// # Panics
    /// When a quote's time is before the history clock: history moves forward only.
    pub fn run_quotes(
        &mut self,
        venue: Venue,
        symbol: Symbol,
        quotes: impl IntoIterator<Item = TickQuote>,
    ) {
        let mut quotes = quotes.into_iter().peekable();
        // the pair's tick row while the last quote stayed PLAIN: the run's word (`CoreThread::run_quote_owes`) is asked
        // whole after a quote that did not (its row found again, its plan resolved) and only its clock's fact after
        // one that did (a plain quote moves none of the rest)
        let mut plain: Option<usize> = None;
        while let Some(quote) = quotes.next() {
            let at = quote.timestamp;
            self.at(at);
            let row = match plain {
                Some(row) if !self.core.run_owes_at(at) => Some(row),
                _ => {
                    let row = self.core.tick_row(self.core.hot.tick_row_last, venue, symbol);
                    (!self.core.run_quote_owes(row, at)).then_some(row)
                }
            };
            // a panic leaves the quote not plain
            let mut stayed = false;
            if let Some(row) = row {
                self.core.fold_guarded(|core| {
                    core.stamp_clock_at(at);
                    stayed = core.fold_quote_plain(row, &quote);
                });
            } else {
                self.core.fold_guarded(|core| {
                    core.stamp_clock_at(at);
                    core.fold_quote_rare(venue, symbol, &quote);
                });
            }
            plain = row.filter(|_| stayed);
            if let Some(row) = plain {
                // a plain quote left the word zero: the boundary and the deadlines have nothing (a debug build checks)
                debug_assert!(
                    !self.core.run_quote_owes(row, at),
                    "a plain quote leaves the word zero"
                );
                #[cfg(debug_assertions)]
                self.core.debug_assert_status_fresh();
            } else {
                self.after_rare_quote(quotes.peek().map(|q| q.timestamp));
            }
        }
    }

    /// [`Self::run_quotes`] after a quote that was not plain: [`Self::boundary`], then every deadline before `next`,
    /// the next quote's time (none after the last quote). Out of the run's line: `boundary_with`'s body inlined twice
    /// into it held registers the plain quote's loop then lost, as other crates' edits moved how they fell: +3 instr a
    /// quote, and out of line 5 fewer than main's (F0 2026-12-10).
    #[inline(never)]
    fn after_rare_quote(&mut self, next: Option<i64>) {
        self.core.boundary_with(false);
        let Some(next) = next else { return };
        while let Some(due) = self.next_deadline().filter(|&due| due < next) {
            self.at(due);
            self.core.boundary_with(false);
        }
    }

    /// Fold the MOMENT of `members`, the series whose next bars close at this instant on one venue: the next bar of
    /// each, as ONE moment (`CoreThread::fold_moment`, in the module doc's order; the members fold in their rank
    /// whatever order they are named in), with no quote sides, under [`Self::send`]'s panic guard, at the clock
    /// [`Self::at`] set: with no message built and no name looked up. One member's bar is read in place (unless another
    /// interval of its symbol is filed beside it, `CoreSeries::siblings`: which bar its paper book takes is asked by
    /// the fold, `CoreThread::book_bar`); a moment of
    /// several folds a copy of each member's next bar, held in the stepper's buffer, while each source advances over
    /// its own (copying costs no more than lending each bar by refcount, F0 2026-12-02, and keeps the buffer free of a
    /// borrow).
    ///
    /// # Panics
    /// When a member has no bar left (its source is spent, or a bar message was folded onto it since), or two members'
    /// next bars close at different instants or on different venues.
    pub fn moment(&mut self, members: &[SeriesId]) {
        // the history clock, read here as `config.clock` (`new`) would read it: no call through the boxed clock
        let now = self.now.load(Ordering::Relaxed);
        // a bar of a series another interval of its symbol is filed beside may be data only (`CoreThread::book_bar`),
        // and a strategy whose set is more than one series asks its set (`CoreThread::fold_moment_held`): either folds
        // as a moment of several does, below
        if let [SeriesId(id)] = *members
            && !self.core.hot.bars[id].siblings
            && self.core.cold.set_slots.is_empty()
        {
            // a refcount of the source lends the fold its next bar in place (copying a bar out costs more here)
            // one member, the common case: its own fold, as a live bar's (`CoreThread::fold_moment_one`)
            let source = self.core.hot.bars[id].closed.clone();
            let next = source.upcoming();
            assert!(next.is_some(), "the stepped series has no bar left");
            if let Some(bar) = next {
                self.core.fold_guarded(|core| {
                    core.stamp_clock_at(now);
                    core.fold_moment_one(id, Cow::Borrowed(bar), None);
                });
            }
            return;
        }
        gather(members, &self.core.hot.bars, &mut self.members);
        // the instant they close at, which a strategy's set is asked at (the live moment's twin: a driver handing one
        // venue's moment at a time gets live's held steps)
        let close = members.first().and_then(|&SeriesId(id)| {
            let series = &self.core.hot.bars[id];
            series.closed.upcoming().map(|b| bar_close(b.timestamp, series.bar_ms))
        });
        let bars = &mut self.members;
        self.core.fold_guarded(|core| {
            core.stamp_clock_at(now);
            core.fold_moment_held(bars, true, close.map(|close| (close, now)));
        });
        // its allocation kept, the members' histories let go: a later bar message on one of these series must not
        // find its history shared
        self.members.clear();
    }

    /// **The HISTORY RUN**: fold every bar left in the series `members` name, to their end, in ONE call, as the module
    /// doc's driver folds them with no message: at each step the next bar of every member, all closing at one instant
    /// on any venue (the simulator's step: a strategy's leg on another venue folds in its moment, decision 0307 as
    /// amended 2026-12-13), as ONE moment at that close ([`Self::at`], then [`Self::moment`]'s fold), then [`Self::boundary`],
    /// then every deadline before the next step's close (at it, `boundary` again). A deadline after the last step's
    /// close is the caller's ([`Self::next_deadline`]), as is anything between the steps (a run folds no message).
    ///
    /// The same phases as [`Self::moment`] in the same order, under its panic guard (below); what the run takes
    /// once is its own: each member's source is held for the whole run and lent to every step in place (no refcount
    /// per bar), the members' rank order is resolved once (again only when the plan generation moved or a series was
    /// filed), each series' plan rows (its account, its book's place in the account's client, the mounts that hear it) are
    /// read by number from the run (asked again when the plan generation moved), and a step asks no re-close or stale
    /// rule (a source's bars strictly increase, `Self::series`). One
    /// member folds as a one-series moment (`CoreThread::fold_moment_one`'s phases). A run with a member another
    /// interval of its symbol is filed beside (`CoreSeries::siblings`) steps moment by moment instead
    /// ([`Self::run_book_moments`]): which bar its symbol's paper book takes is asked at each step
    /// (`CoreThread::book_bar`), as a series can fall silent mid-run. A step a panic cut short before
    /// its bar joined the series folds that bar again at the next step, at its own close, as the next [`Self::moment`]
    /// would; a run takes at most as many steps as its first member had bars left. A run steps at its OWN position in
    /// each source (the close it folds next carried from step to step, the clock moved with no check after its first
    /// step's: a source's closes strictly increase and a deadline stops before the next one), reading the series' only
    /// while the core is halted or a moment a message opened is open (`run_step_read`); a debug build checks the
    /// position against the series at every step. A step whose rare-work word is zero (`CoreThread::run_owes`, asked
    /// whole after a step that was not plain and only for its clock's fact after one that was) folds on the PLAIN path
    /// (`CoreThread::fold_run_plain`, `CoreThread::fold_run_moment_plain`), and one that stayed plain is followed by no
    /// boundary and no deadline: the word read every gate of both as nothing, and a plain step moves none (a debug build
    /// asserts the word zero after it, and the trading-status check the boundary would have made). Such a step and the
    /// plain steps after it are ONE stretch under one panic guard: the next step joins while its own clock's fact
    /// (`CoreThread::run_owes_at`) is nothing and the run steps at its own position, and the guard's tail (the
    /// deliveries, the delivered log, the step's equity) runs once at the stretch's end, a plain step leaving it
    /// nothing.
    ///
    /// # Panics
    /// When the members' next bars do not close at one instant, a member's source is spent while another's is not, a
    /// series is named twice, or a mount that hears a member decides on a series (a declared leg, its own) the run does
    /// not step (`CoreThread::refuse_run_sets`: the core's refusal at load, as a backtest refuses ragged series). A run
    /// whose member has another interval filed beside it steps by moments, one venue each ([`Self::moment`]).
    pub fn run(&mut self, members: &[SeriesId]) {
        self.run_sampled(members, &mut ());
    }

    /// [`Self::run`], `sink` told after EVERY step, at the step's close, what the core then reads ([`CoreRead`]): a
    /// plain step inside its stretch, right after its fold (it has no boundary), any other step after its boundary and
    /// before the deadlines that follow it. The same loop as [`Self::run`] (which is this with the sink `()`), so the
    /// plain path and every fold are the run's; the sink reads, and a step folds as it would unsampled.
    ///
    /// # Panics
    /// As [`Self::run`].
    pub fn run_sampled<S: StepSink<C>>(&mut self, members: &[SeriesId], sink: &mut S) {
        // a run's members all have a bar at every step, so a strategy whose set is made of members is complete at every
        // step and the run holds no step; a set naming a series the run does not step is refused here, once
        if !self.core.cold.set_slots.is_empty() {
            let ids: Vec<usize> = members.iter().map(|&SeriesId(id)| id).collect();
            self.core.refuse_run_sets(&ids);
        }
        match *members {
            [] => {}
            _ if members.iter().any(|&SeriesId(id)| self.core.hot.bars[id].siblings) => {
                self.run_book_moments(members, sink);
            }
            [SeriesId(id)] => self.run_one::<false, S>(id, &[], sink),
            // a core of several engines folds its plain moments on each member's own account (`fold_run_moment_plain`'s
            // `MULTI` copy); the engines are the run's for its whole length (a run folds no message, so none joins)
            _ if self.core.hot.extra_engines.is_empty() => {
                self.run_moments::<false, S>(members, sink)
            }
            _ => self.run_moments::<true, S>(members, sink),
        }
    }

    /// [`Self::run`] of series one of which has another interval of its symbol filed beside it: [`Self::moment`] step
    /// by step in the run's order (at each step's close, the moment, [`Self::boundary`], `sink`, every deadline before
    /// the next close), at most as many steps as the first member had bars left, so each step's fold asks which bar its
    /// symbol's paper book takes (`CoreThread::book_bar`). Cold: no backtest files two intervals of a symbol.
    #[cold]
    #[inline(never)]
    fn run_book_moments<S: StepSink<C>>(&mut self, members: &[SeriesId], sink: &mut S) {
        let SeriesId(first) = members[0];
        let next_close = |core: &CoreThread<C>| {
            let series = &core.hot.bars[first];
            series.closed.upcoming().map(|bar| bar_close(bar.timestamp, series.bar_ms))
        };
        for _ in 0..self.core.hot.bars[first].closed.left() {
            let Some(close) = next_close(&self.core) else { break };
            self.at(close);
            self.moment(members);
            self.boundary();
            sink.step(close, CoreRead { core: &self.core });
            let Some(next) = next_close(&self.core) else { break };
            while let Some(due) = self.next_deadline().filter(|&due| due < next) {
                self.at(due);
                self.boundary();
            }
        }
    }

    /// [`Self::run`] of one series, `id`, `sink` told after each step ([`Self::run_sampled`]). `inline(never)`, as
    /// [`Self::run_moments`]: each run's loop is a function of its own, so the one's code does not move the other's
    /// registers (F0 2026-12-07). Its `COUNT` copy is [`Self::count_run`]'s: each step closes at its bar's own close in
    /// `closes` (the handle's, index for index with the source's bars) and folds through the bodies' `COUNT` copies; the
    /// time copy reads no `closes` (`run` hands none).
    #[inline(never)]
    fn run_one<const COUNT: bool, S: StepSink<C>>(
        &mut self,
        id: usize,
        closes: &[i64],
        sink: &mut S,
    ) {
        // the series' source, held for the run and lent to every step, its instrument and its plan rows, kept by the run
        let mut history = self.core.hot.bars[id].closed.clone();
        let (key, bar_ms) = (self.core.hot.bars[id].key, self.core.hot.bars[id].bar_ms);
        let mut plan = RunPlan::stale();
        let Some(first) = history.upcoming() else { return };
        // a bar's close is `bar_close(open, bar_ms)`, spelled `open.min(last_open) + bar_ms`: the same value for
        // every open (`bar_ms` is never negative, `CoreSeries::bar_ms`) in three instructions where the saturating
        // sequence takes six
        debug_assert!(bar_ms >= 0, "a series' bar length is never negative");
        let last_open = i64::MAX - bar_ms;
        // the close of the bar the run folds next, carried from step to step
        let mut close = first.timestamp.min(last_open) + bar_ms;
        if COUNT {
            close = closes[history.len()];
        }
        // the clock's one check: every later close is after the one before (a source's opens strictly increase,
        // `Self::series`; a count series' closes do not decrease, `Self::count_series`), and a deadline moves the clock
        // only to before the next close
        self.at(close);
        // the run steps at its own position while nothing but its steps moves the series ([`run_step_read`]'s two cases)
        let own = self.core.rare & RARE_OPEN_MOMENTS == 0;
        // whether the last step stayed PLAIN: the run's word (`CoreThread::run_owes`) is asked whole after a step that
        // did not, and only its clock's fact after one that did (a plain step moves none of the rest)
        let mut plain = false;
        // the steps left, counted down, as `run_moments`' (one number held across the loop)
        let mut left = history.left();
        while left != 0 {
            left -= 1;
            if own && !self.core.faulted() {
                // the last step's bar joined the series: this step's is the source's next
                history.step_on();
                self.now.store(close, Ordering::Relaxed);
            } else {
                let Some(open) = history.through_next(&self.core.hot.bars[id].closed) else {
                    break;
                };
                close = open.min(last_open) + bar_ms;
                if COUNT {
                    close = closes[history.len() - 1];
                }
                self.at(close);
            }
            debug_assert!(
                history.is_next_of(&self.core.hot.bars[id].closed),
                "the run's position is its series' next bar"
            );
            let owes =
                if plain { self.core.run_owes_at(close) } else { self.core.run_owes(&plan, close) };
            // a panic leaves the step not plain
            let mut stayed = false;
            if owes {
                self.core.fold_guarded(|core| {
                    core.stamp_clock_at(close);
                    core.fold_run_bar::<COUNT>(id, key, &history, &mut plan);
                });
            } else {
                // a STRETCH of plain steps under this one guard: each step its clock, its fold and the word asked for
                // the next, as the loop below would; the guard's tail, which a plain step leaves nothing, at its end
                let now = &*self.now;
                self.core.fold_guarded(|core| {
                    loop {
                        core.stamp_clock_at(close);
                        if !core.fold_run_plain::<COUNT>(id, key, &history, &mut plan) {
                            break;
                        }
                        sink.step(close, CoreRead { core });
                        let next =
                            history.upcoming().map(|next| next.timestamp.min(last_open) + bar_ms);
                        let next = if COUNT { next.map(|_| closes[history.len()]) } else { next };
                        let Some(at) = next.filter(|&at| left != 0 && own && !core.run_owes_at(at))
                        else {
                            // the stretch ends: a count step's last width point, which the next plain step's own
                            // width would have replaced unread
                            if COUNT {
                                core.run_plain_count_closed(id);
                            }
                            stayed = true;
                            break;
                        };
                        // the step stayed plain and the next joins the stretch: what the loop's tail and head would do
                        // between them (the guard's tail delivers nothing after a plain step, a debug build checks)
                        debug_assert!(
                            !core.run_owes(&plan, close),
                            "a plain step leaves the word zero"
                        );
                        debug_assert!(
                            core.hot.step_equity.is_none(),
                            "a plain step keeps no step equity"
                        );
                        #[cfg(debug_assertions)]
                        core.debug_assert_status_fresh();
                        left -= 1;
                        close = at;
                        history.step_on();
                        now.store(close, Ordering::Relaxed);
                        debug_assert!(
                            history.is_next_of(&core.hot.bars[id].closed),
                            "the run's position is its series' next bar"
                        );
                    }
                });
            }
            plain = stayed;
            if plain {
                // a plain step left the word zero: the boundary and the deadlines have nothing (a debug build checks)
                debug_assert!(
                    !self.core.run_owes(&plan, close),
                    "a plain step leaves the word zero"
                );
                #[cfg(debug_assertions)]
                self.core.debug_assert_status_fresh();
            } else {
                self.boundary_after_step();
                sink.step(close, CoreRead { core: &self.core });
            }
            let Some(next) = history.upcoming() else { break };
            close = next.timestamp.min(last_open) + bar_ms;
            if COUNT {
                close = closes[history.len()];
            }
            if plain {
                continue;
            }
            while let Some(due) = self.next_deadline().filter(|&due| due < close) {
                self.at(due);
                self.boundary_after_step();
            }
        }
    }

    /// [`Self::run`] of several series, one moment of all of them a step, `sink` told after each step
    /// ([`Self::run_sampled`]). `inline(never)`: [`Self::run_one`] says why. Its `MULTI` copy is a core of several
    /// engines' (`CoreThread::fold_run_moment_plain`'s).
    #[inline(never)]
    fn run_moments<const MULTI: bool, S: StepSink<C>>(
        &mut self,
        members: &[SeriesId],
        sink: &mut S,
    ) {
        let mut ids: Vec<usize> = members.iter().map(|&SeriesId(id)| id).collect();
        ids.sort_unstable();
        assert!(ids.windows(2).all(|w| w[0] != w[1]), "a run names each series once");
        // freed here, not at the run's end: held to then, its buffer kept a register through the run's loop (F0
        // 2026-12-23, `folio-core 100000 10 --idle`: +1 instruction a step)
        drop(ids);
        let mut run = self.core.run_members(members.iter().map(|&SeriesId(id)| id));
        // what the rank order was resolved under: the plan generation and how many series are filed
        let mut ranked = (self.core.hot.plan_gen, self.core.hot.bars.len());
        let steps = run.first().map_or(0, |m| m.history.left());
        // the clock's one check, as `run_one`'s
        if let Some(first) = run_next(&run) {
            self.at(first);
        }
        // the run steps at its own position while nothing but its steps moves the series ([`run_step_read`]'s two cases)
        let own = self.core.rare & RARE_OPEN_MOMENTS == 0;
        // whether the last moment stayed PLAIN, as `run_one`'s
        let mut plain = false;
        // the members' plans' half of the word (`CoreThread::run_members_plain`) with the plan generation it was asked
        // at: asked again only once the generation moved
        let mut plans: Option<(u64, bool)> = None;
        // the steps left, counted down: one number held across the loop where a count up held two (the count and its
        // end), which put a plain moment's loop out of a register (F0 2026-12-07: +3 instructions an idle step)
        let mut left = steps;
        // a declared slot's broker keeps its bar rows past every hook while the run steps (`CoreCold::keep_bar_views`)
        if MULTI {
            self.core.cold.keep_bar_views = true;
        }
        while left != 0 {
            left -= 1;
            let mut close = if own && !self.core.faulted() {
                let Some(close) = run_step(&mut run) else { break };
                self.now.store(close, Ordering::Relaxed);
                close
            } else {
                let Some(close) = run_step_read(&mut run, &self.core.hot.bars) else { break };
                self.at(close);
                close
            };
            debug_assert!(
                run.iter().all(|m| m.history.is_next_of(&self.core.hot.bars[m.id].closed)),
                "the run's position is each series' next bar"
            );
            if ranked != (self.core.hot.plan_gen, self.core.hot.bars.len()) {
                self.core.rank_run(&mut run);
                ranked = (self.core.hot.plan_gen, self.core.hot.bars.len());
            }
            let owes = if plain {
                self.core.run_owes_at(close)
            } else {
                let at = self.core.hot.plan_gen;
                let members_plain = match plans {
                    Some((asked, members_plain)) if asked == at => members_plain,
                    _ => {
                        let found = self.core.run_members_plain::<MULTI>(&run);
                        plans = found.map(|members_plain| (at, members_plain));
                        found == Some(true)
                    }
                };
                // a plain moment asserts the whole word zero, its members' plans read one by one (a debug build)
                !members_plain || self.core.run_core_owes::<MULTI>(close)
            };
            // a panic leaves the moment not plain
            let mut stayed = false;
            if owes {
                self.core.fold_guarded(|core| {
                    core.stamp_clock_at(close);
                    core.fold_run_moment::<MULTI>(&mut run);
                });
            } else {
                // a STRETCH of plain moments under this one guard, as `run_one`'s stretch of plain steps
                let now = &*self.now;
                self.core.fold_guarded(|core| {
                    loop {
                        core.stamp_clock_at(close);
                        if !core.fold_run_moment_plain::<MULTI>(&mut run) {
                            break;
                        }
                        sink.step(close, CoreRead { core });
                        let next =
                            run_next(&run).filter(|&at| left != 0 && own && !core.run_owes_at(at));
                        if next.is_none() {
                            stayed = true;
                            break;
                        }
                        // the moment stayed plain and the next joins the stretch: what the loop's tail and head would
                        // do between them (the guard's tail delivers nothing after a plain moment, the rank order and
                        // the plans stand: a debug build checks)
                        debug_assert!(
                            !core.run_moment_owes(&run, close),
                            "a plain moment leaves the word zero"
                        );
                        debug_assert!(
                            core.hot.step_equity.is_none(),
                            "a plain moment keeps no step equity"
                        );
                        #[cfg(debug_assertions)]
                        core.debug_assert_status_fresh();
                        debug_assert_eq!(
                            ranked,
                            (core.hot.plan_gen, core.hot.bars.len()),
                            "a plain moment moves no rank order"
                        );
                        left -= 1;
                        // `run_next` found the first member's bar, so this finds it too (as the loop's head would)
                        let Some(at) = run_step(&mut run) else {
                            stayed = true;
                            break;
                        };
                        debug_assert_eq!(
                            Some(at),
                            next,
                            "the run's next close is its first member's"
                        );
                        close = at;
                        now.store(close, Ordering::Relaxed);
                        debug_assert!(
                            run.iter().all(|m| m.history.is_next_of(&core.hot.bars[m.id].closed)),
                            "the run's position is each series' next bar"
                        );
                    }
                });
            }
            plain = stayed;
            if plain {
                // a plain moment left the word zero: the boundary and the deadlines have nothing (a debug build checks)
                debug_assert!(
                    !self.core.run_moment_owes(&run, close),
                    "a plain moment leaves the word zero"
                );
                #[cfg(debug_assertions)]
                self.core.debug_assert_status_fresh();
                continue;
            }
            self.core.boundary_with(false);
            sink.step(close, CoreRead { core: &self.core });
            let Some(next) = run_next(&run) else { break };
            while let Some(due) = self.next_deadline().filter(|&due| due < next) {
                self.at(due);
                self.core.boundary_with(false);
            }
        }
        // the bar rows kept in declared slots' brokers hold their series' buffers no longer than the run
        if MULTI {
            self.core.release_kept_views();
        }
    }

    /// Fold the next bar of the trade-count series `series` ([`Self::count_series`]) as a moment of its own
    /// (`CoreThread::fold_count_bar`: the one-member moment's phases, each law of the form "open + width" reading the
    /// bar's own width), under [`Self::send`]'s panic guard, at the clock [`Self::at`] set (a driver sets it to the
    /// bar's close): with no message built, no name looked up and no bar copied.
    ///
    /// # Panics
    /// When the series' source has no bar left.
    pub fn count_moment(&mut self, series: &CountSeriesId) {
        let now = self.now.load(Ordering::Relaxed);
        let id = series.id;
        let source = self.core.hot.bars[id].closed.clone();
        let Some(bar) = source.upcoming() else { no_count_bar_left() };
        let Some(&close) = series.closes.get(source.len()) else { no_count_bar_left() };
        self.core.fold_guarded(|core| {
            core.stamp_clock_at(now);
            core.fold_count_bar(id, Cow::Borrowed(bar), close);
        });
    }

    /// **The TRADE-COUNT HISTORY RUN**: fold every bar left in the count series `series` ([`Self::count_series`]), to
    /// its end, in ONE call, as [`Self::count_moment`] bar by bar with the driver's order around it would (at each bar's
    /// close, the bar, [`Self::boundary`], every deadline before the next close): [`Self::run`] of one series, each step
    /// at its bar's own close (the handle's closes) and each law of the form "open + width" reading the bar's own width,
    /// decision 0315's law written at the three points `CoreThread::fold_count_bar` writes it. The same body as a time
    /// series' run, its plain path and its word ([`Self::run_one`]'s `COUNT` copy, which only this door builds: a time
    /// run's code holds none of it). A deadline after the last step's close is the caller's ([`Self::next_deadline`]).
    /// A count series another interval of its symbol is filed beside (`CoreSeries::siblings`; beside a TIME series it is
    /// input-only, `CoreThread::book_bar`) folds bar by bar ([`Self::count_run_moments`]), whose fold asks the rule.
    ///
    /// # Panics
    /// As [`Self::run`] of one series.
    pub fn count_run(&mut self, series: &CountSeriesId) {
        if !self.core.hot.bars[series.id].siblings {
            self.run_one::<true, ()>(series.id, &series.closes, &mut ());
        } else {
            self.count_run_moments(series);
        }
    }

    /// [`Self::count_run`] of a count series another interval of its symbol is filed beside: [`Self::count_moment`] bar
    /// by bar in the run's order (at each bar's close, the bar, [`Self::boundary`], every deadline before the next
    /// close), at most as many steps as it had bars left. Cold: once a run beside another filed interval.
    #[cold]
    #[inline(never)]
    fn count_run_moments(&mut self, series: &CountSeriesId) {
        for _ in 0..self.core.hot.bars[series.id].closed.left() {
            let Some(&close) = series.closes.get(self.core.hot.bars[series.id].closed.len()) else {
                break;
            };
            self.at(close);
            self.count_moment(series);
            self.boundary();
            let Some(&next) = series.closes.get(self.core.hot.bars[series.id].closed.len()) else {
                break;
            };
            while let Some(due) = self.next_deadline().filter(|&due| due < next) {
                self.at(due);
                self.boundary();
            }
        }
    }

    /// The live drain loop's boundary: due timers, cancel-then-new modifies, open moments' timeouts,
    /// contingency races, emulated orders, mount policies and status tells, each behind its own gate.
    pub fn boundary(&mut self) {
        // [`Self::new`] refused every live-only block (the module doc's list): the live body, those five not read
        self.core.boundary_with(false);
    }

    /// [`Self::boundary`] after a step of a one-series run that did not stay plain ([`Self::run_one`]), out of line:
    /// inline, the boundary's body shared the run's loop with its plain steps and took the register they keep the
    /// series in (F0 2026-12-07: +1 instruction an idle bar).
    #[inline(never)]
    fn boundary_after_step(&mut self) {
        self.core.boundary_with(false);
    }

    /// The earliest instant a boundary has work at without a message (an armed timer, an open moment's
    /// timeout), `None` when nothing waits. `inline(always)`: a run asks it after every instant and most find nothing
    /// armed; left to the compiler, the call went out of line once a crate below it grew (+12 instructions an idle bar).
    #[inline(always)]
    pub fn next_deadline(&self) -> Option<i64> {
        // nothing armed and no moment open: asked first, so most instants build no list
        if self.core.rare & (RARE_TIMERS | RARE_OPEN_MOMENTS) == 0 {
            return None;
        }
        self.next_deadline_armed()
    }

    /// [`Self::next_deadline`] while a timer is armed or a moment open.
    #[inline(never)]
    fn next_deadline_armed(&self) -> Option<i64> {
        [self.core.cold.timers.next_deadline(), self.core.next_moment_deadline()]
            .into_iter()
            .flatten()
            .min()
    }
}

/// Series `id`'s member of a moment: a copy of the next bar of `source`, its stepped history (`MomentBar::stepped`).
///
/// # Panics
/// When `source` has no bar left.
fn member_of(id: usize, source: &BarHistory) -> MomentBar<'static> {
    let Some(next) = source.upcoming() else { panic!("the stepped series has no bar left") };
    MomentBar::stepped(id, next.clone())
}

/// [`CoreStepper::count_moment`]'s refusal, out of line: the two `let`s' one tuple match kept the bar's `None` in a flag
/// and read the source's fields again after its clone, and `run_core`'s bar counter left its register (F0 2026-12-07:
/// `core-count --idle` +0.10 a trade).
#[cold]
#[inline(never)]
fn no_count_bar_left() -> ! {
    panic!("the stepped series has no bar left");
}

/// [`CoreStepper::at`]'s refusal, out of line: inline, its message's format held `now_ms` and `was` in stack slots on
/// every step of a loop that moves the clock (F0 2026-12-07: one or two instructions a step, a bar or a quote). The
/// same `assert!` `at` held inline, so the site stays what it was.
#[cold]
#[inline(never)]
fn clock_moved_back(now_ms: i64, was: i64) {
    assert!(now_ms >= was, "the history clock moves forward only: {now_ms} after {was}");
}
