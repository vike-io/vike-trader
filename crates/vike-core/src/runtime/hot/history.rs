//! HOT: the history stepper's backtest path: the run's loops (`run_one`, `run_moments`, the detail run
//! `run_book_moments`, the tick run `run_quotes`), the one-moment, one-count-bar, one-message and one-quote doors, what
//! they ask every step (the clock, the boundary, the deadline's one word), and the two filings whose one pass reads
//! every bar of the filed history (`series`, `count_series`: once a series, measured per bar). The role's contract and
//! its types: `crates/vike-core/src/history.rs` (`CoreStepper` is public as `vike_core::history::CoreStepper`); its
//! rare code: `crates/vike-core/src/runtime/cold/history.rs`.
//!
//! ⚠ Five bodies here carry `#[inline(never)]` as a REGISTER PIN, not as a rarity mark (each one's doc has its F0 or
//! its reason): `run_one`, `run_moments` and `run_book_moments` ARE the per-bar loops of every backtest, and
//! `after_rare_quote` and `boundary_after_step` run once per step that did not stay plain (order cadence).

use std::borrow::Cow;
use std::hash::BuildHasherDefault;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use vike_execution::{ExecutionClient, Ingest};
use vike_marketdata::interval::bar_close;
use vike_marketdata::{Bar, Symbol, TickQuote, WordHash};
use vike_model::{SeriesKey, Venue};

use crate::BarHistory;
use crate::history::{CoreRead, CoreStepper, CountSeriesId, SeriesId, StepSink};
use crate::runtime::cold::history::{
    clock_moved_back, count_times_out_of_order, no_count_bar_left, run_step_close_check,
    run_step_read, run_step_spent,
};
use crate::runtime::{
    CoreSeries, MomentBar, RARE_OPEN_MOMENTS, RARE_OWED, RARE_TIMERS, RunBook, RunMember, RunPlan,
};

/// The next bar of each of `members` for one moment, into `bars` (empty), each a copy of its series' next bar in
/// `series` (`member_of`); the members close at one instant on one venue. A free function, not inside
/// [`CoreStepper::moment`]: a method of the generic stepper is compiled into each crate that names it, and this body
/// there moved that crate's codegen elsewhere (F0 of batch #3812: `core` +9 instr/bar, +8 of it in the mounted
/// strategy's `on_bar`, which nothing here touches).
///
/// How often: once per moment of several members through the moment door ([`CoreStepper::moment`]), for a caller
/// stepping by moments; never in a usual run ([`CoreStepper::run`]).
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
/// it is compiled once, here. `first` is the first member's next close when the caller found it already (the stretch of
/// plain moments' look-ahead, [`run_next`]), so it is not found twice (the xv census' A4); `None` finds it here.
///
/// A member whose next bar opens at the first member's open and is as wide closes at its close, so the close is
/// found once, from the first member, and a member's own close only when its open or width differs
/// (`crates/vike-core/src/runtime/cold/history.rs`'s `run_step_close_check`); a spent source sends the rest of the
/// step to its `run_step_spent`: the same answer and the same panics, in the same order, as finding every member's
/// close.
///
/// How often: every step of a run of several series (`CoreStepper::run_moments`: its loop's head and its stretch of
/// plain moments); its loop once per member of each step.
///
/// # Panics
/// When a member's source is spent while another's is not, or two members' next bars close at different instants (a
/// run's moment holds every venue's series of its instant, decision 0307 as amended 2026-12-13).
#[expect(
    clippy::question_mark,
    reason = "spelled `?`, this file's codegen unit moved the tick run (`run_quotes`): about +2000 instr on F0's `tick-core 1000000 0`"
)]
fn run_step(members: &mut [RunMember], first: Option<i64>) -> Option<i64> {
    let len = members.len();
    let Some((head, rest)) = members.split_first_mut() else { return None };
    let Some(next) = head.history.upcoming_in(head.source) else {
        return run_step_spent(None, rest, len);
    };
    let (open, width) = (next.timestamp, head.bar_ms);
    let close = first.unwrap_or_else(|| bar_close(open, width));
    debug_assert_eq!(close, bar_close(open, width), "the run's next close is its first member's");
    head.bar = next;
    head.history.step_on();
    let mut k = 0;
    while let Some(m) = rest.get_mut(k) {
        k += 1;
        let Some(next) = m.history.upcoming_in(m.source) else {
            return run_step_spent(Some(close), &mut rest[k..], len);
        };
        if next.timestamp != open || m.bar_ms != width {
            run_step_close_check(close, next.timestamp, m.bar_ms);
        }
        m.bar = next;
        m.history.step_on();
    }
    Some(close)
}

/// The instant a history run's next step closes at (its first member's next bar's close), `None` once that source is
/// spent.
///
/// How often: every step of a run of several series (`CoreStepper::run_moments`: its stretch of plain moments and its
/// tail).
fn run_next(members: &[RunMember]) -> Option<i64> {
    let m = members.first()?;
    Some(bar_close(m.history.upcoming_in(m.source)?.timestamp, m.bar_ms))
}

/// Each of a detail run's `members` read off its series in `series`, as the moment door reads it: its history made the
/// series' with the next bar LAST (`BarHistory::through_next`), that bar borrowed from the run's hold of its source
/// ([`RunMember::bar`]) and its close written into `closes` (index for index; `None` once its source is spent or left);
/// and the earliest close, the instant the run's next step closes at, `None` once every member is spent. A member that
/// does not close then folds nothing of what it holds, which the next step reads again. A free function, as
/// [`gather`].
///
/// How often: once per step of a detail run (`CoreStepper::run_book_moments`), and once more after a step that was not
/// plain while a deadline waits.
fn run_book_step(
    members: &mut [RunMember],
    series: &indexmap::IndexMap<SeriesKey, CoreSeries, BuildHasherDefault<WordHash>>,
    closes: &mut [Option<i64>],
) -> Option<i64> {
    let mut first: Option<i64> = None;
    for (m, close) in members.iter_mut().zip(closes.iter_mut()) {
        let s = &series[m.id].closed;
        *close = m.history.through_next(s).map(|open| bar_close(open, m.bar_ms));
        if let Some(at) = *close {
            if let Some(bar) = s.upcoming_in(m.source) {
                m.bar = bar;
            }
            first = Some(first.map_or(at, |first| first.min(at)));
        }
    }
    first
}

/// A detail run's step at `close`: its members (those of `members` whose next close in `closes`, index for index, is
/// `close`) into `here` (emptied first), each by its place, in rank order, with its symbol's book ([`book_of_held`],
/// over `books`, the run's rows) when `ask` (every plan plain and no symbol's book moved), else unasked; and whether
/// every one was answered with nothing to keep, so the step may fold on the plain path. A free function, as [`gather`].
///
/// How often: once per step of a detail run (`CoreStepper::run_book_moments`: its loop's head and its stretch of plain
/// steps); its loop once per member.
fn run_book_here(
    members: &[RunMember],
    series: &indexmap::IndexMap<SeriesKey, CoreSeries, BuildHasherDefault<WordHash>>,
    books: &[RunBook],
    closes: &[Option<i64>],
    close: i64,
    ask: bool,
    here: &mut Vec<(usize, Result<(), usize>)>,
) -> bool {
    here.clear();
    let mut plain = ask;
    for (p, m) in members.iter().enumerate() {
        if closes[p] != Some(close) {
            continue;
        }
        let book = if plain {
            book_of_held(series, m.id, &books[p], m.bar.timestamp, close, closes)
        } else {
            Some(Ok(()))
        };
        plain &= book.is_some();
        here.push((p, book.unwrap_or(Ok(()))));
    }
    plain
}

/// `CoreThread::book_bar`'s answer for series `id`'s bar opened at `open`, a member of a detail run's step at `close`,
/// asked of the ONE law (`vike_fills::main_series::book_of`, as `book_of_siblings` asks it) over the inputs the run
/// holds for the member (`book`), each other series' last open read off `series` and whether its bar is in the step (a
/// member whose next close in `closes`, index for index with the run's members, is `close`), none of them having judged
/// in a shorter one's place (the run asks only while no symbol's book moved, `CoreThread::run_books_clear`): `Ok` when
/// the bar judges, `Err` with the series whose bars the book takes, `None` when the answer moves the book (a longer
/// series judges in a silent one's place, the main takes it back, a silence is said), whose step is the moment door's:
/// its fold asks the law again and keeps what it says. A free function, as [`gather`].
///
/// How often: once per member of each step of a detail run while its plans are plain and no symbol's book moved.
fn book_of_held(
    series: &indexmap::IndexMap<SeriesKey, CoreSeries, BuildHasherDefault<WordHash>>,
    id: usize,
    book: &RunBook,
    open: i64,
    close: i64,
    closes: &[Option<i64>],
) -> Option<Result<(), usize>> {
    use vike_fills::main_series::{Book, BookSeries, book_of};
    let Some(rank) = book.rank else { return Some(Ok(())) };
    let others = book.others.iter().map(|&(s, member)| BookSeries {
        last_open: series[s.place].closed.last().map(|b| b.timestamp),
        here: member.is_some_and(|q| closes[q] == Some(close)),
        ..s
    });
    match book_of(id, rank, open, close, others) {
        Book::Data(j) => Some(Err(j)),
        Book::Judges { back: None, took: None } => Some(Ok(())),
        Book::Judges { .. } | Book::Silent(_) => None,
    }
}

/// Series `id`'s member of a moment: a copy of the next bar of `source`, its stepped history (`MomentBar::stepped`).
///
/// How often: once per member of each moment of several members ([`gather`]).
///
/// # Panics
/// When `source` has no bar left.
fn member_of(id: usize, source: &BarHistory) -> MomentBar<'static> {
    let Some(next) = source.upcoming() else { panic!("the stepped series has no bar left") };
    MomentBar::stepped(id, next.clone())
}

impl<C: ExecutionClient> CoreStepper<C> {
    /// Move the history clock to `now_ms`: every message and boundary until the next `at` is stamped with it.
    ///
    /// How often: every step through the moment, count and quote doors and every deadline; in a run, at its first step
    /// and at each step that is not at the run's own position.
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

    /// **The TICK RUN**: fold every quote of `(venue, symbol)` that `quotes` yields, in ONE call, in the driver's order
    /// (`crates/vike-core/src/history.rs`'s module doc): at each quote [`Self::at`] its time, [`Self::quote`]'s fold
    /// under its panic guard, then [`Self::boundary`], then every deadline before the next quote's time (at it,
    /// `boundary` again). A deadline after the last quote is the caller's ([`Self::next_deadline`]), as is anything
    /// between the quotes (a run folds no other message). Each quote is read where `quotes` hands it (it may make them
    /// as it goes), the pair's names typed once by the caller as [`Self::quote`]'s are. A quote whose rare-work word is
    /// zero (`CoreThread::run_quote_owes`) folds on the PLAIN path (`CoreThread::fold_quote_plain`), and one that
    /// stayed plain is followed by no boundary and no deadline, as [`Self::run`]'s plain step.
    ///
    /// How often: once per tick run; its loop every quote.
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
    ///
    /// How often: once per quote of a tick run that did not stay plain (order cadence); never after a plain quote.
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
    /// each, as ONE moment (`CoreThread::fold_moment`, in the order `crates/vike-core/src/history.rs`'s module doc
    /// gives; the members fold in their rank whatever order they are named in), with no quote sides, under
    /// [`Self::send`]'s panic guard, at the clock [`Self::at`] set: with no message built and no name looked up. One
    /// member's bar is read in place (unless another interval of its symbol is filed beside it, `CoreSeries::siblings`:
    /// which bar its paper book takes is asked by the fold, `CoreThread::book_bar`); a moment of several folds a copy
    /// of each member's next bar, held in the stepper's buffer, while each source advances over its own (copying costs
    /// no more than lending each bar by refcount, F0 2026-12-02, and keeps the buffer free of a borrow).
    ///
    /// How often: once per moment of a caller stepping by hand (a bench row that sends no message, a test); a run folds
    /// its moments in its own loops and comes here only for a step of a detail run that is not plain
    /// ([`Self::run_book_moments`]).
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

    /// [`Self::run`] of one series, `id`, `sink` told after each step ([`Self::run_sampled`]). `inline(never)`, as
    /// [`Self::run_moments`]: each run's loop is a function of its own, so the one's code does not move the other's
    /// registers (F0 2026-12-07). Its `COUNT` copy is [`Self::count_run`]'s: each step closes at its bar's own close in
    /// `closes` (the handle's, index for index with the source's bars) and folds through the bodies' `COUNT` copies; the
    /// time copy reads no `closes` (`run` hands none). Its `CLOSE` copy is a run whose plan is plain but for a
    /// `fill = "close"` hearer's tail (`RunPlan::plain_one`, chosen once by [`Self::run_sampled`]): its word reads the
    /// plan as `plain_one` (`CoreThread::run_owes`' `CLOSE` copy) and its stretch folds `fold_run_plain`'s `CLOSE` copy,
    /// which opens the hold before a drain; the other copy's code holds none of it.
    ///
    /// How often: once per run of one series; its loop every bar (a one-series backtest's per-bar loop). The `CLOSE`
    /// copy only for a run whose plan holds a `fill = "close"` hearer and nothing else the plain path does not fold.
    #[inline(never)]
    #[expect(
        clippy::too_many_lines,
        reason = "the one-series run's loop, its stretch of plain steps in line, not cut yet"
    )]
    pub(in crate::runtime) fn run_one<const COUNT: bool, const CLOSE: bool, S: StepSink<C>>(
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
        // the steps left in the run's segment, counted down, as `run_moments`' (one number held across the loop): all of
        // them but on a converting run (`CoreThread::run_intake_steps`, whose closure holds the slice by value: its doc
        // says why). The steps left are counted here too, as the planner counts them: without this count the `CLOSE`
        // copy's loop compiled dearer (callgrind 2026-12-27, `sampled-core 100000 close`: +0.7 instructions a bar)
        let mut left = self
            .core
            .run_intake_steps({
                let ahead = history.ahead();
                move || std::iter::once(ahead)
            })
            .min(history.left());
        loop {
            if left == 0 {
                // the segment is spent: the run's next, the word asked whole, or its end
                left = self
                    .core
                    .run_intake_steps({
                        let ahead = history.ahead();
                        move || std::iter::once(ahead)
                    })
                    .min(history.left());
                if left == 0 {
                    break;
                }
                plain = false;
            }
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
            let owes = if plain {
                self.core.run_owes_at(close)
            } else {
                self.core.run_owes::<CLOSE>(&plan, close)
            };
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
                        if !core.fold_run_plain::<COUNT, CLOSE>(id, key, &history, &mut plan) {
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
                            !core.run_owes::<CLOSE>(&plan, close),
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
                    !self.core.run_owes::<CLOSE>(&plan, close),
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
        // a run that ended inside a segment leaves the intake word set, as every door after it reads it
        self.core.run_intake_steps(std::iter::empty);
    }

    /// [`Self::run`] of several series, one moment of all of them a step, `sink` told after each step
    /// ([`Self::run_sampled`]). `inline(never)`: [`Self::run_one`] says why. Its `MULTI` copy is a core of several
    /// engines' (`CoreThread::fold_run_moment_plain`'s, its clock stamped by `CoreThread::stamp_clock_multi`). `sources`
    /// is each member's source, in `members`' order, which the caller holds for the run (a step borrows its bars from it
    /// in place, `RunMember::bar`): held here, its buffer would be one more local to free at the run's end, kept through
    /// the loop.
    ///
    /// How often: once per run of several series; its loop every step (a several-series backtest's per-step loop).
    #[inline(never)]
    #[expect(
        clippy::too_many_lines,
        reason = "the several-series run's loop, its stretch of plain moments in line, not cut yet"
    )]
    pub(in crate::runtime) fn run_moments<const MULTI: bool, S: StepSink<C>>(
        &mut self,
        members: &[SeriesId],
        sources: &[BarHistory],
        sink: &mut S,
    ) {
        let mut ids: Vec<usize> = members.iter().map(|&SeriesId(id)| id).collect();
        ids.sort_unstable();
        assert!(ids.windows(2).all(|w| w[0] != w[1]), "a run names each series once");
        // freed here, not at the run's end: held to then, its buffer kept a register through the run's loop (F0
        // 2026-12-23, `folio-core 100000 10 --idle`: +1 instruction a step)
        drop(ids);
        let mut run = self.core.run_members(members.iter().map(|&SeriesId(id)| id), sources);
        // what the rank order was resolved under: the plan generation and how many series are filed
        let mut ranked = (self.core.hot.plan_gen, self.core.hot.bars.len());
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
        // end), which put a plain moment's loop out of a register (F0 2026-12-07: +3 instructions an idle step); those of
        // the run's segment: all of them but on a converting run (`CoreThread::run_intake_steps`, whose closure holds the
        // slice by value, never `&run`: its doc says why)
        let mut left = self.core.run_intake_steps({
            let run = run.as_slice();
            move || run.iter().map(|m| m.history.ahead())
        });
        // a declared slot's broker keeps its bar rows past every hook while the run steps (`CoreCold::keep_bar_views`)
        if MULTI {
            self.core.cold.keep_bar_views = true;
        }
        loop {
            if left == 0 {
                // the segment is spent: the run's next, the word asked whole, or its end
                left = self.core.run_intake_steps({
                    let run = run.as_slice();
                    move || run.iter().map(|m| m.history.ahead())
                });
                if left == 0 {
                    break;
                }
                plain = false;
            }
            left -= 1;
            let mut close = if own && !self.core.faulted() {
                let Some(close) = run_step(&mut run, None) else { break };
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
                !members_plain || self.core.run_core_owes::<MULTI, RARE_OWED>(close)
            };
            // a panic leaves the moment not plain
            let mut stayed = false;
            if owes {
                self.core.fold_guarded(|core| {
                    if MULTI {
                        core.stamp_clock_multi(close);
                    } else {
                        core.stamp_clock_at(close);
                    }
                    core.fold_run_moment::<MULTI>(&mut run);
                });
            } else {
                // a STRETCH of plain moments under this one guard, as `run_one`'s stretch of plain steps
                let now = &*self.now;
                self.core.fold_guarded(|core| {
                    loop {
                        if MULTI {
                            core.stamp_clock_multi(close);
                        } else {
                            core.stamp_clock_at(close);
                        }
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
                        // `run_next` found the first member's bar and its close, so this steps on to that bar and
                        // takes that close (as the loop's head would find it: `run_step` asserts the two equal)
                        let Some(at) = run_step(&mut run, next) else {
                            stayed = true;
                            break;
                        };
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
        // a run that ended inside a segment leaves the intake word set, as every door after it reads it
        self.core.run_intake_steps(std::iter::empty);
        // the bar rows kept in declared slots' brokers hold their series' buffers no longer than the run
        if MULTI {
            self.core.release_kept_views();
        }
    }

    /// [`Self::run`] of series one of which has another interval of its symbol filed beside it (a backtest's detail
    /// tape, `data.detail_interval`): step by step at each INSTANT a member's next bar closes at, the earliest first,
    /// the members whose next bar closes there folded as ONE moment (a shorter interval steps alone between the longer's
    /// closes, and with it at them), whose fold asks which bar its symbol's paper book takes (`CoreThread::book_bar`:
    /// the shortest interval's, the owner's ruling of 2026-12-09). At most as many steps as the members had bars left
    /// together; a member whose source is spent steps no more while the others go on. The run holds its members
    /// ([`RunMember`], in rank order, each reading its bars in the source the run holds) and beside each the inputs its
    /// book's one law reads that stand while the plan generation and the series filed do (`RunBook`,
    /// `CoreThread::run_books`); each step reads every member's next bar off its series, as the moment door does
    /// ([`run_book_step`]). A step whose word is zero (every plan plain and no set held, no symbol's book moved, each
    /// member's book answered with nothing to keep, [`run_book_here`], and the core's own word,
    /// `CoreThread::run_core_owes`, after a plain step only its clock's fact, `CoreThread::run_owes_at`) folds on the
    /// PLAIN path (`CoreThread::fold_book_moment_plain`), the plain steps that follow one another as ONE stretch under one
    /// guard, as [`Self::run_moments`]' plain moments; one that stayed plain is followed by no boundary and no deadline.
    /// Any other step is the moment door's ([`Self::moment`]), then the boundary and every deadline before the next
    /// instant. `inline(never)`: [`Self::run_one`] says why.
    ///
    /// How often: once per run that has another interval of a member's symbol filed beside it; its loop every step of
    /// that run (a detail backtest's per-step loop).
    #[inline(never)]
    #[expect(
        clippy::too_many_lines,
        reason = "the detail run's loop, its stretch of plain steps in line, not cut yet"
    )]
    pub(in crate::runtime) fn run_book_moments<S: StepSink<C>>(
        &mut self,
        members: &[SeriesId],
        sink: &mut S,
    ) {
        // each member's source, held apart for the run: a step borrows its bars from it in place (`RunMember::bar`)
        let sources: Vec<BarHistory> =
            members.iter().map(|&SeriesId(id)| self.core.hot.bars[id].closed.clone()).collect();
        let mut run = self.core.run_members(members.iter().map(|&SeriesId(id)| id), &sources);
        let mut books: Vec<RunBook> = Vec::new();
        // what the rank order, the plans and the book rows were resolved under (the plan generation and how many series
        // are filed), whether every plan is plain, and whether no symbol's book moved
        let mut held: Option<(u64, usize)> = None;
        let (mut plans, mut clear) = (false, false);
        let mut closes: Vec<Option<i64>> = vec![None; run.len()];
        // the step's members (their places in `run`, in rank order) with their books, and as the moment door names them
        let mut here: Vec<(usize, Result<(), usize>)> = Vec::with_capacity(run.len());
        let mut closing: Vec<SeriesId> = Vec::with_capacity(run.len());
        // the steps left, counted down: at most as many as the members had bars left together
        let mut left: usize = run.iter().map(|m| self.core.hot.bars[m.id].closed.left()).sum();
        // whether the last step stayed PLAIN: the next asks only its clock's fact of the core's word, as `run_moments`'
        let mut plain = false;
        while left != 0 {
            left -= 1;
            let at = (self.core.hot.plan_gen, self.core.hot.bars.len());
            if held != Some(at) {
                plans = self.core.run_books(&mut run, &mut books);
                clear = self.core.run_books_clear(&run, &books);
                (held, plain) = (Some(at), false);
            }
            let Some(mut close) = run_book_step(&mut run, &self.core.hot.bars, &mut closes) else {
                break;
            };
            self.at(close);
            let books_plain = run_book_here(
                &run,
                &self.core.hot.bars,
                &books,
                &closes,
                close,
                plans && clear,
                &mut here,
            );
            let owes = !books_plain
                || if plain {
                    self.core.run_owes_at(close)
                } else {
                    self.core.run_core_owes::<false, RARE_OWED>(close)
                };
            if owes {
                closing.clear();
                closing.extend(here.iter().map(|&(p, _)| SeriesId(run[p].id)));
                self.moment(&closing);
                plain = false;
            } else {
                // a STRETCH of plain steps under this one guard, as `run_moments`' stretch of plain moments; a panic
                // leaves the step not plain
                let now = &*self.now;
                let mut stayed = false;
                self.core.fold_guarded(|core| {
                    loop {
                        core.stamp_clock_at(close);
                        if !core.fold_book_moment_plain(&mut run, &here) {
                            break;
                        }
                        sink.step(close, CoreRead { core });
                        // the step stayed plain; the next joins the stretch while its books answer with nothing to keep
                        // and its clock owes nothing (the guard's tail delivers nothing after a plain step, the rows
                        // stand: a debug build checks)
                        debug_assert!(
                            !core.run_core_owes::<false, RARE_OWED>(close),
                            "a plain step leaves the word zero"
                        );
                        debug_assert!(
                            core.hot.step_equity.is_none(),
                            "a plain step keeps no step equity"
                        );
                        #[cfg(debug_assertions)]
                        core.debug_assert_status_fresh();
                        debug_assert_eq!(
                            held,
                            Some((core.hot.plan_gen, core.hot.bars.len())),
                            "a plain step moves no row"
                        );
                        stayed = true;
                        if left == 0 {
                            break;
                        }
                        let Some(next) = run_book_step(&mut run, &core.hot.bars, &mut closes)
                        else {
                            break;
                        };
                        if !run_book_here(
                            &run,
                            &core.hot.bars,
                            &books,
                            &closes,
                            next,
                            true,
                            &mut here,
                        ) || core.run_owes_at(next)
                        {
                            // the loop's head reads the step again (what this read moved, it moves again alike)
                            break;
                        }
                        stayed = false;
                        left -= 1;
                        close = next;
                        now.store(close, Ordering::Relaxed);
                    }
                });
                plain = stayed;
                if plain {
                    continue;
                }
            }
            // a step that was not plain may have moved a symbol's book
            clear = self.core.run_books_clear(&run, &books);
            self.boundary();
            sink.step(close, CoreRead { core: &self.core });
            if self.next_deadline().is_none() {
                continue;
            }
            let Some(next) = run_book_step(&mut run, &self.core.hot.bars, &mut closes) else {
                break;
            };
            while let Some(due) = self.next_deadline().filter(|&due| due < next) {
                self.at(due);
                self.boundary();
            }
        }
    }

    /// Fold the next bar of the trade-count series `series` ([`Self::count_series`]) as a moment of its own
    /// (`CoreThread::fold_count_bar`: the one-member moment's phases, each law of the form "open + width" reading the
    /// bar's own width), under [`Self::send`]'s panic guard, at the clock [`Self::at`] set (a driver sets it to the
    /// bar's close): with no message built, no name looked up and no bar copied.
    ///
    /// How often: once per trade-count bar of a caller stepping bar by bar; a count run folds its bars in `run_one`'s
    /// `COUNT` copy and comes here only beside another filed interval (`CoreStepper::count_run_moments`).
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

    /// The live drain loop's boundary: due timers, cancel-then-new modifies, open moments' timeouts,
    /// contingency races, emulated orders, mount policies and status tells, each behind its own gate.
    ///
    /// How often: once per step and per deadline of a caller stepping by hand, and of the runs beside another filed
    /// interval; a usual run never calls it.
    pub fn boundary(&mut self) {
        // [`Self::new`] refused every live-only block (the list in `crates/vike-core/src/history.rs`'s module doc): the
        // live body, those five not read
        self.core.boundary_with(false);
    }

    /// [`Self::boundary`] after a step of a one-series run that did not stay plain ([`Self::run_one`]), out of line:
    /// inline, the boundary's body shared the run's loop with its plain steps and took the register they keep the
    /// series in (F0 2026-12-07: +1 instruction an idle bar).
    ///
    /// How often: once per step of a one-series run that did not stay plain (order cadence) and per deadline after it;
    /// never after a plain step.
    #[inline(never)]
    fn boundary_after_step(&mut self) {
        self.core.boundary_with(false);
    }

    /// The earliest instant a boundary has work at without a message (an armed timer, an open moment's
    /// timeout), `None` when nothing waits. `inline(always)`: a run asks it after every instant and most find nothing
    /// armed; left to the compiler, the call went out of line once a crate below it grew (+12 instructions an idle bar).
    ///
    /// How often: once per step that did not stay plain and per boundary of a caller stepping by hand (one word test);
    /// never after a plain step.
    #[inline(always)]
    pub fn next_deadline(&self) -> Option<i64> {
        // nothing armed and no moment open: asked first, so most instants build no list
        if self.core.rare & (RARE_TIMERS | RARE_OPEN_MOMENTS) == 0 {
            return None;
        }
        self.next_deadline_armed()
    }
}

impl<C: ExecutionClient> CoreStepper<C> {
    /// Fold one message as the live core folds one it dequeued. A `Command::Shutdown` folds nothing:
    /// [`Self::finish`] ends the run.
    ///
    /// How often: once per message a caller folds one at a time (a message-driven history run: every bar, quote or
    /// order it sends).
    pub fn send(&mut self, msg: Ingest) {
        let _ = self.core.handle(msg);
    }

    /// Fold one QUOTE of `(venue, symbol)` as the live core folds an `Ingest::Quote` (`CoreThread::fold_quote`, under
    /// [`Self::send`]'s panic guard, the clock [`Self::at`] set), with no message built: the caller's quote is read
    /// where it lies and no name is copied or freed, the names typed once by the caller as a series' key is. What
    /// [`Self::send`] would add for it is a history core's no-op: no journal, no dead-man (both refused at
    /// [`Self::new`]); an `on_dequeued` hook hears messages, and this door builds none.
    ///
    /// How often: once per quote of a caller folding quotes one at a time.
    pub fn quote(&mut self, venue: Venue, symbol: Symbol, quote: &TickQuote) {
        // the history clock, read here as `config.clock` (`new`) would read it, as `moment` reads it
        let now = self.now.load(Ordering::Relaxed);
        self.core.fold_guarded(|core| {
            core.stamp_clock_at(now);
            // no number: the last row hit is asked first, as a one-pair run's every quote finds it
            core.fold_quote(core.hot.tick_row_last, venue, symbol, quote);
        });
    }

    /// File the bar series `key` over `bars`, its whole history, read in place: the series' handle for
    /// [`Self::moment`]. The caller types the key where its names entered (`vike_model::SeriesKey::from_words` for text).
    /// No bar is copied, and the core holds no copy of its own (the snapshot [`Self::finish`] publishes shares
    /// `bars` too, once every bar is folded). A bar naming no symbol is stamped with the key's symbol first, as the
    /// live fold stamps a message's bar: in place when `bars` is the caller's alone, on a copy when it is shared.
    ///
    /// How often: once per series, before the run; its one pass every bar of the filed history.
    ///
    /// # Panics
    /// When the core already holds a series under that key, or the bars' open times do not strictly increase
    /// (a bar of the source folds as an append, never as a re-close or a stale replay).
    pub fn series(&mut self, key: SeriesKey, mut bars: Arc<Vec<Bar>>) -> SeriesId {
        const ORDER: &str = "a stepped series' bars open at strictly increasing times";
        // the series' symbol, which `series_id` files the series under (`CoreSeries::key`)
        let stamp = key.instrument.symbol;
        if let Some(own) = Arc::get_mut(&mut bars) {
            // the caller's alone: the order checked and the symbol stamped in ONE pass over the bars (a pass each cost
            // 7 and 5 instr a bar)
            if let Some((first, rest)) = own.split_first_mut() {
                first.symbol.get_or_insert(stamp);
                let mut open = first.timestamp;
                for b in rest {
                    assert!(open < b.timestamp, "{ORDER}");
                    open = b.timestamp;
                    b.symbol.get_or_insert(stamp);
                }
            }
        } else {
            assert!(bars.windows(2).all(|w| w[0].timestamp < w[1].timestamp), "{ORDER}");
            if bars.iter().any(|b| b.symbol.is_none()) {
                Arc::make_mut(&mut bars).iter_mut().for_each(|b| {
                    b.symbol.get_or_insert(stamp);
                });
            }
        }
        assert!(!self.core.hot.bars.contains_key(&key), "the series {key:?} is already filed");
        let id = self.core.series_id(key);
        debug_assert_eq!(
            self.core.hot.bars[id].key.symbol, stamp,
            "a series is filed under its key's symbol"
        );
        self.core.hot.bars[id].closed = BarHistory::over(bars);
        SeriesId(id)
    }

    /// File the TRADE-COUNT series `key` (`"60t"`, decision 0315) over `bars` and, index for index, their `closes`
    /// (each bar's last trade's time, as `vike_marketdata::TradeCountFold` makes them), read in place as
    /// [`Self::series`] reads its bars: the series' handle for [`Self::count_run`] and [`Self::count_moment`]. Its
    /// interval names no width, so the core files it with none (each bar a moment alone), and each bar's own width (its
    /// close less its open) is what its fold reads. The filing is [`Self::series`]'s, spelled again rather than shared: a helper both call is one more
    /// function in the time door's binary, which moved its codegen (F0, 2026-12-01).
    ///
    /// How often: once per trade-count series, before the run; its one pass every bar of the filed history.
    ///
    /// # Panics
    /// When the core already holds a series under that key, the two lengths differ, a bar closes before it opens, or a
    /// bar opens before the bar before it closed (a count bar's trades all come after the last one's). Several bars may
    /// open in one millisecond (a burst): each folds as a bar of its own.
    pub fn count_series(
        &mut self,
        key: SeriesKey,
        mut bars: Arc<Vec<Bar>>,
        closes: Arc<Vec<i64>>,
    ) -> CountSeriesId {
        assert_eq!(bars.len(), closes.len(), "one close per trade-count bar");
        // ONE pass over the times in their order, open₀ ≤ close₀ ≤ open₁ ≤ close₁ …, a bar that names no symbol stamped
        // with the series' (`key`'s, the one the filing keeps) on the way; out of order, the two rules' own panics
        // (`count_times_out_of_order`). Three passes cost 19 instructions a filed bar (callgrind, `core-count`).
        let stamp = key.instrument.symbol;
        let mut prev = i64::MIN;
        let mut in_order = true;
        if bars.iter().any(|b| b.symbol.is_none()) {
            for (b, &close) in Arc::make_mut(&mut bars).iter_mut().zip(closes.iter()) {
                in_order &= prev <= b.timestamp && b.timestamp <= close;
                prev = close;
                if b.symbol.is_none() {
                    b.symbol = Some(stamp);
                }
            }
        } else {
            for (b, &close) in bars.iter().zip(closes.iter()) {
                in_order &= prev <= b.timestamp && b.timestamp <= close;
                prev = close;
            }
        }
        if !in_order {
            count_times_out_of_order(&bars, &closes);
        }
        assert!(!self.core.hot.bars.contains_key(&key), "the series {key:?} is already filed");
        let id = self.core.series_id(key);
        debug_assert_eq!(self.core.hot.bars[id].key.symbol, stamp, "the filed series' symbol");
        self.core.hot.bars[id].closed = BarHistory::over(bars);
        CountSeriesId { id, closes }
    }
}
