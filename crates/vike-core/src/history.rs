//! The `history` role's root page: the [`CoreStepper`] type, its contract (below) and its types (`history/types.rs`).
//! Its code is two files of `impl` blocks: `crates/vike-core/src/runtime/hot/history.rs` (the backtest path: the run's
//! loops, the one-moment, one-message and one-quote doors, the two filings that pass over every bar) and
//! `crates/vike-core/src/runtime/cold/history.rs` (the rare code: the assembly, a filing's number and view, the run's
//! doors, the reads and the run's end).
//!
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
//!   correction, a reconcile report) does not find it. The risk clock (`CoreConfig::price_only`) and the funding lane stay as a caller sets them; a
//!   backtest's stored funding is filed as a schedule ([`CoreStepper::funding`]).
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
//!   slot rule; under a backtest's `run.decide = "simultaneous"`, the instruments by name,
//!   [`CoreStepper::cross_section`]) and mount by mount, and the `fill = "close"` fills after the last step. A live
//!   core folds the same phases over the one bar each `Ingest::BarClose` brings.
//! - **A strategy's panic is the live core's safe state**: the engine halts, [`CoreStepper::fault`] says why, and
//!   the run goes on halted, as a live core would.
//! - **Orders by number** (decision 0317, plan D's N2): the freeing registry is what makes a core a history one, and
//!   a history core reaches its plain orders, and folds every answer of its books, by the order's number
//!   (`crate::runtime`'s `hot/numbered.rs`): no order is asked by its name in a run that places no group, bracket,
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
//! It switches nothing: the simulator stays the backtest engine. `crates/vike-bench/benches/core_stepper.rs` holds
//! the two against each other, fill for fill.
//!
//! `src/history.rs` is the HISTORY STEPPER (`CoreStepper`): the same `CoreThread`, assembled with no thread and driven on
//! the calling thread on a history clock, nothing live-only armed. Its module doc is the contract: the bar and quote
//! doors, the RUN door (`CoreStepper::run`, `run_quotes`), its PLAIN path, the trade-count doors (decision 0315),
//! orders by number and the two read doors (`CoreStepper::closed_ledger`; `CoreStepper::run_sampled`, the run telling a
//! `StepSink` after every step: `run` is it with the sink `()`, so the run's loops are generic over the sink and F0
//! measures the `()` copy). It borrows the live loop's pieces rather than copying them
//! (`crates/vike-core/src/runtime/cold/run_loop.rs`'s `arm_start_timers` and `teardown`,
//! `crates/vike-core/src/runtime/hot/run_loop.rs`'s `boundary`,
//! `crates/vike-core/src/runtime/cold/spawn.rs`'s `prepare_engines`), so a
//! block added to `run`'s boundary or end reaches a backtest too; the publish cadence stays in `run`. Its door refusals
//! (a leg, an input) are `mount_legs_resolution`'s and `open_mount_inputs`'.
//! ⚠ A phase added to `fold_moment_one` or `fold_moment` is added to the run's fold (`fold_run_bar`, `fold_run_moment`),
//! and there to its PLAIN path (`fold_run_plain`, `fold_run_moment_plain`) or gated in its word (`run_owes`); a boundary block's gate joins the
//! word; a step added to `fold_quote` joins `fold_quote_plain` or `run_quote_owes` (`crates/vike-core/src/runtime/hot/dispatch.rs`'s
//! `fold_moment_one` and `run_quote_owes`). `crates/vike-core/tests/wiring/history_stepper/plain_path_source.rs`'s
//! `the_plain_path_folds_every_phase_of_the_run` pins each fold's phases. ⚠ The order events a step's own orders raise
//! in the same fold are lent that step's equity (`crates/vike-core/src/runtime/hot/strategy_drive.rs`'s `kept_step_equity`):
//! its key counts no price write, so it never outlives its fold (`fold_guarded`) nor reaches another moment's fold
//! (`fold_held`). ⚠ The count copies (`run_one::<true>`, `fold_run_bar::<true>`, `fold_run_plain::<true>`) are a second
//! instantiation of the run's body, so only `crates/vike-bench/benches/core_count_stepper.rs` drives them, never
//! `core_stepper`'s binary nor `count_stepper`'s. A live count bar takes ONE `dispatch` arm into the cold `count_ingest`,
//! and ⚠ keeps no close of its own on `CoreThread` (`crates/vike-core/src/runtime/cold/dispatch.rs`'s `count_bar_close`).
//! ⚠ **A history core asks no order by its name** (plan D's N2, decision 0317: `crates/vike-core/src/runtime/hot/numbered.rs`'s
//! module doc says what still lowers by text). Its book answers a drain's submit BY RETURN (`CoreThread::answers_by_return`,
//! `CoreThread::fold_born`): ⚠ a fold moved between those steps and the pump after them breaks the born twin tests
//! (`crates/vike-core/src/runtime/tests/own_book_in_place/born_orders.rs`). `vike-backtest` names it and drives it under
//! `[run] events` (`crates/vike-backtest/src/run/profile/events.rs`'s `EventsEngine`): `core` and `both` run a bar
//! backtest on it (`crates/vike-backtest/src/run/core_route.rs`'s `run_on_core`; `both` runs the simulator beside it and
//! answers the core's record), `core` each point of a sweep, window of a walk-forward and history of a permutation
//! test too (one stepper a run, on its worker's thread), the tick door REFUSES them in words (`RunEventsNotBuilt`), and
//! an absent key is still the simulator. `crates/vike-bench/benches/core_stepper.rs` compares the two (it names the simulator through a
//! DEV edge with no features, so the simulator's `test-support` equity rebuild stays off).

use std::sync::Arc;
use std::sync::atomic::AtomicI64;

use vike_execution::ExecutionClient;
use vike_marketdata::Symbol;

use crate::runtime::{CoreThread, MomentBar};

mod types;

pub(crate) use types::HistoryRejections;
pub use types::{CoreRead, CoreRejection, CountSeriesId, SeriesId, StepSink};

/// The live core's fold stepped through history on the calling thread (the module doc).
pub struct CoreStepper<C: ExecutionClient> {
    pub(crate) core: CoreThread<C>,
    /// The history clock `CoreConfig::clock` reads.
    pub(crate) now: Arc<AtomicI64>,
    /// The members' buffer of [`CoreStepper::moment`]: empty between moments, its allocation kept, so a moment of
    /// several members allocates and frees no list once it has held as many. Each member holds a COPY of its source's
    /// next bar (`MomentBar::stepped`; the fold advances the source over its own), so the buffer borrows nothing and
    /// keeps no lifetime to change: the lifetime-changing `collect` this replaced cost +104 instr/step whenever thin
    /// LTO left it out of line, which a change elsewhere in the binary decided (F0, 2026-12-02).
    pub(crate) members: Vec<MomentBar<'static>>,
}
