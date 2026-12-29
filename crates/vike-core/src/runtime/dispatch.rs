//! The root page of the core's fold of ONE `Ingest` message: its contract, below, the types both sides read
//! (`CountPoint`, `BookRings`, `MomentBar`, `RunPlan`, `RunMember`, `RunBook`), and
//! the one fold neither side may hold: a venue event's (`CoreThread::fold_venue_event`), live only and
//! `#[inline(always)]`, which `runtime/cold/` refuses. The code is two files:
//! `crates/vike-core/src/runtime/hot/dispatch.rs` (`CoreThread::dispatch`, a quote's fold, a moment's and a history
//! run's steps: the backtest path) and `crates/vike-core/src/runtime/cold/dispatch.rs` (a symbol's paper book said as
//! it moves, an unattributed event refused, the live notes and counts, a run's plan asked again, a moment's rare arms).
//!
//! `CoreThread::dispatch` — the single-writer fold over one `Ingest` message.
//!
//! **An `AdmitSymbol` with a non-finite quote rate is refused and NOT journaled** (decision 0183): `dispatch`'s
//! `journaled` match keeps a command whose `vike_execution::SymbolAdmission::states_non_finite_rate` is true out of the journal,
//! because a replay could read back no rate and admit the symbol at par while the live engine refuses it (`no-quote-rate`, or
//! `quote-currency-missing`; the method's doc has the why, and why a margin rate that is not a number needs no twin: it is ignored). Which format a segment carries and what a rollback needs:
//! `crates/vike-journal/CLAUDE.md`.

use std::borrow::Cow;

use crate::runtime::cold::dispatch::fired_stop_end;

use super::plans::StepHearer;
use super::*;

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

/// The recent-events rings a symbol's paper book is said on, outside the core's generic impl: its line ring, its twins'
/// ring and their cap (`CoreThread::say`'s).
pub(super) struct BookRings<'a> {
    pub(super) ring: &'a mut std::collections::VecDeque<std::sync::Arc<str>>,
    pub(super) twins: &'a mut std::collections::VecDeque<vike_execution::RecentNoteView>,
    pub(super) cap: usize,
}

/// One member of a moment, as a door hands it to [`CoreThread::fold_moment`] and as the fold carries it from phase to
/// phase, on the door's stack or in its buffer (the fold keeps no list of its own). A door fills the first three
/// ([`Self::new`]): the series' id in [`CoreHot::bars`], the bar (`Cow::Owned` a message's, stamped by the fold, or
/// a COPY of a stepped source's next bar, [`Self::stepped`], which never joins the history: the source advances over its
/// own), which the fold takes as it appends or replaces it, and the bar's QUOTE SIDES where quotes came
/// (`BarUpdate::sides`). The fold writes the rest, read by number.
pub(crate) struct MomentBar<'a> {
    pub(crate) id: usize,
    pub(in crate::runtime) bar: Option<Cow<'a, Bar>>,
    pub(in crate::runtime) sides: Option<&'a vike_marketdata::BarSides>,
    /// Whether P0 found the bar a new one to append: only such a member goes on past P0.
    pub(in crate::runtime) appends: bool,
    /// Whether the bar is a COPY of a stepped source's next bar ([`Self::stepped`]): P2 advances the source over its
    /// own, read in place, so the copy never joins the history.
    pub(in crate::runtime) copied: bool,
    /// The series' symbol handle, typed when it was filed (`CoreSeries::key`), set with [`Self::appends`]: every later
    /// phase names the series by it, the moment's one venue and its id, never by its series key. One word, so a member
    /// copies one word where the whole key would copy two fields.
    pub(in crate::runtime) symbol: vike_marketdata::Symbol,
    /// The series' closed history with the bar LAST, lent to every step by refcount: `Some` once P3 found the venue's
    /// sole-account engine taking the bar, and only then does the member reach P5 and P6.
    pub(in crate::runtime) history: Option<BarHistory>,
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
    pub(in crate::runtime) at: u64,
    pub(in crate::runtime) account: Option<usize>,
    /// `account`'s engine index resolved once with the plan, `0` while it has none: what a cross-venue plain moment
    /// routes each member's book and close to (`fold_run_moment_plain::<true>`), with no `Option` read per phase. A
    /// `u32`, so it sits in the padding beside `plain` and the plan keeps its size.
    pub(in crate::runtime) engine: u32,
    pub(in crate::runtime) book: usize,
    pub(in crate::runtime) hearers: Box<[StepHearer]>,
    pub(in crate::runtime) mark: vike_execution::price_board::BarCloseSlots,
    /// Whether the rows above let a step take the PLAIN path ([`CoreThread::fold_run_plain`]): the primary engine
    /// takes the series, and every hearer trades on it with no tail (no `fill = "close"`, no step hook),
    /// no declared tables and no inputs. Read off the rows, so it moves with them.
    pub(in crate::runtime) plain: bool,
    /// [`Self::plain`] but for a hearer whose tail is its `fill = "close"` alone (no step hook): a one-series run whose
    /// first plan reads so steps on `run_one`'s `CLOSE` copy, whose stretch folds the plain path's `CLOSE` copy, which
    /// opens the hold before a drain (`CoreThread::run_owes`' `CLOSE` copy); in the other copy a step owed for that tail
    /// alone folds it out of line (`CoreThread::run_bar_owes`, `CoreThread::fold_run_bar_rare`).
    pub(in crate::runtime) plain_one: bool,
}

impl RunPlan {
    /// A plan of no generation (the core's starts at 1): the run's first step asks the tables.
    pub(crate) fn stale() -> Self {
        RunPlan {
            at: 0,
            account: None,
            engine: 0,
            book: usize::MAX,
            hearers: Box::default(),
            mark: Default::default(),
            plain: false,
            plain_one: false,
        }
    }
}

/// One member of a HISTORY RUN's moments (`crate::history::CoreStepper::run`), held by the run for all of it, where a
/// moment's door hands a [`MomentBar`] per moment: the series' id, its history lent to every phase with the step's bar
/// LAST, and what the run resolved once while the members' ranks stand ([`CoreThread::rank_run`]). It borrows only the
/// series' source, which the run holds apart for all of it (`'s`): its history is a refcount of that source, taken once
/// per run, so the run's list is built once, and a step borrows its bar from the source in place ([`Self::bar`]: no
/// copy per member per step, where a moment's door copies each bar, [`MomentBar::stepped`], as it builds its list per
/// moment). On a usual run no member has another interval of its symbol filed beside it (`CoreSeries::siblings`), so
/// each member's bar is its symbol's paper book's and the one P5 judges its arms on; a DETAIL run (one with such a member,
/// `crate::history::CoreStepper::run_book_moments`) holds beside each its [`RunBook`] and asks each step's book.
pub(crate) struct RunMember<'s> {
    pub(crate) id: usize,
    /// The series' history over the source the run holds, made the series' own history with its next bar last at each
    /// step (the run's own position, `BarHistory::step_on`), so no refcount moves per step.
    pub(crate) history: BarHistory,
    /// The whole source [`Self::history`] is a history of (`BarHistory::source`), as the run holds it apart: where a
    /// step finds its next bar (`BarHistory::upcoming_in`) with no read through the history's refcount.
    pub(crate) source: &'s [Bar],
    /// The step's bar, the last of [`Self::history`], borrowed from [`Self::source`] once a step where each phase
    /// would read it again: what every phase reads, and lends.
    pub(crate) bar: &'s Bar,
    /// The series' bar length (`CoreSeries::bar_ms`): when its next bar closes.
    pub(crate) bar_ms: i64,
    /// The series' plan rows, as the run keeps them.
    pub(in crate::runtime) plan: RunPlan,
    /// The series' instrument, typed when it was filed.
    pub(crate) key: vike_model::InstrumentKey,
    /// Whether P3 took this step's bar (its account took it): only then does it reach P5 and P6.
    pub(in crate::runtime) marked: bool,
}

/// What a DETAIL RUN (`crate::history::CoreStepper::run_book_moments`) holds beside each of its members for its
/// symbol's paper book: the inputs `vike_fills::main_series::book_of` reads that stand while the plan generation and the
/// series filed do (`CoreThread::run_books`), so a step asks the one law with no interval ranked and no filed series
/// scanned (`book_of_siblings` does both each bar); what moves each step (each other series' last open, whether its bar
/// is in the step) is written there.
pub(crate) struct RunBook {
    /// The member's rank as its symbol's book (`vike_fills::main_series::book_rank`); `None` where no other interval of
    /// its symbol is filed (`CoreSeries::siblings`) or it has none: its bars are its own book.
    pub(in crate::runtime) rank: Option<(bool, i64)>,
    /// Every OTHER series of its symbol with a rank, in filing order, as the law reads it (no last open, not in the
    /// step, judged in no one's place), with its place among the run's members when it is one.
    pub(in crate::runtime) others: Box<[(vike_fills::main_series::BookSeries, Option<usize>)]>,
}

impl<C: ExecutionClient> CoreThread<C> {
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
    pub(in crate::runtime) fn fold_venue_event(
        &mut self,
        event: Event,
        now_all: i64,
        ring: Option<AccountRef>,
    ) {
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
        // (`closed_trades.rs`'s "What is booked"): it reaches no strategy as a fill; a stopped strategy's parked
        // share is bounded by it (`RARE_SHARES_PARKED`, a restart's park held by no slot), and a waiting mount's
        // share books it (`RARE_PENDING_OWNERS`). One length read and one mask test on a mount-less core, one
        // discriminant test beside them; what the account booked for it is read out of line, after the fold (the
        // engine that folds it keeps that).
        let liquidated = if (!self.hot.mounts.is_empty()
            || self.rare & (RARE_SHARES_PARKED | RARE_PENDING_OWNERS) != 0)
            && matches!(event, Event::PositionLiquidated(_))
        {
            routed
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
        if let Some(engine_index) = liquidated
            && fold == EventBusFold::Applied
        {
            self.book_liquidation(engine_index);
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
}

#[cfg(test)]
#[path = "tests/live_boundary.rs"]
mod live_boundary_tests;
