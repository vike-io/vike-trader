//! HOT: runs on every step and fill of a usual run (`step_plan`); no split without an F0.
//! **The core's PLANS** (decision 0308): facts a bar's fold reads on every bar that only a COLD writer moves, resolved
//! once and kept under ONE number, [`CoreHot::plan_gen`], the plan generation.
//!
//! A plan row is a pure function of the core's state; it is resolved at its first read after the generation moved
//! (cold) and read by number from then on. Every writer of a fact a row reads ends in [`CoreThread::move_plans`], which
//! moves the generation, so every row is resolved again at its next read. A debug build resolves the row afresh at
//! EVERY read and asserts it equals the one kept: a writer missing from the list below fails the first debug test that
//! moves its fact and then reads the plan. Nothing journals or publishes a plan; a restore or a replay resolves its own.
//!
//! # The rows
//!
//! - **The step plan** of a mount slot ([`StepPlan`], [`CoreThread::step_plan`]), read by every bar step
//!   (`CoreThread::step_mount_on_bar_over`): the slot's engine, whether it is a declared mount, whether its bar orders
//!   fill at the bar's close on a paper engine, whether its strategy hears steps (a declaration the strategy
//!   answers, `vike_model::Strategy::hears_bar_steps`: the slot's strategy changes only under writer 1), with `tail`
//!   the one read of the last two; and which of its orders' events it hears, their updates and their ends
//!   (`vike_model::Strategy::hears_order_events`, decision 0313, and `vike_model::Strategy::hears`), read by every
//!   order-event delivery to the slot, and whether it hears its fills (`vike_model::StrategyHears::FILLS`). A fill
//!   delivery reads the row ONCE a fill (`CoreThread::dispatch_applied_fills`): its engine and that engine's venue
//!   (the route of a fill on that venue, no engine read: an engine's venue never moves and the engines are only
//!   appended, so the row's inputs are the engine's, writers 1 and 3), whether it is declared (a slot that declared no
//!   leg names no leg's fill and books into its own row while its ledger holds no leg row), and what it hears.
//! - **The leverage row** of a mount slot ([`CoreThread::leverage_row_now`]): its budget's `max_leverage` as stated
//!   and its engine's initial margin requirement, what `vike_model::OrderBroker::leverage_ceiling` judges. Kept in the
//!   slot's hook broker (`CoreCold::hook_brokers`), written when the broker is made at the slot's first hook after
//!   the generation moved, read only when a strategy asks, so a hook carries nothing for it; [`CoreThread::move_plans`]
//!   drops the brokers, and a debug build compares the row at every lend (`CoreThread::lend_broker`).
//! - **The moment plan** of a series: its route (`series.rs`'s `SeriesRoute`, read by `CoreThread::series_route` and
//!   `CoreThread::series_account`): its account (`CoreThread::account_of`: the venue's sole-account engine, else the
//!   venue's first running account that takes the symbol) and, on a multi-account core, every engine of the
//!   venue, which a moment's fills at the open (P1) and its closing price (P3) take, whether the sole-account
//!   engine takes the series' symbol, and the position of the series' book in that engine's client
//!   (`ExecutionClient::book_index`, read by `CoreThread::series_book`), which P1 hands to
//!   `ExecutionClient::on_bar_sides_at`.
//! - **The mirror row** of a series on a multi-account core (`CoreCold::bar_mirrors`, by series id, a
//!   `BarMirrorRow`): the venue's engines other than `CoreThread::account_of`'s, onto which a live closed bar's price is
//!   mirrored, each with the board cell its last close was written at (a cache the board's own generation checks, not
//!   a fact of the row). Taken at the series' first live bar after the generation moved and read by number on every
//!   live bar (`CoreThread::mirror_bar_close`, cold: only a multi-account core calls it); a debug build compares its
//!   engines with the set as it stands (`CoreThread::bar_mirror_engines_now`) at every read. A history run mirrors
//!   through `CoreThread::mirror_venue_price` and keeps no row. A TICK ROW has its twin (`CoreCold::tick_mirrors`, by
//!   tick row, the same shape and rule), onto which every quote, trade and book's price is mirrored
//!   (`CoreThread::mirror_tick_price`, live and history alike).
//! - **A history run's copy** of a series' moment plan and of its row of the bar lane's table (`runtime/dispatch.rs`'s
//!   `RunPlan`, kept by `crate::history::CoreStepper::run` for each series it folds), each hearer of it a
//!   [`StepHearer`]: its slot, whether its not-active policy stopped it or its step is held, its step plan and whether
//!   its step lends more
//!   than its own figures (`CoreThread::step_has_extras`: a declared mount's tables, a mount's inputs, which only
//!   writer 1 moves). Taken at the generation it stood at and taken again at a step's first read after the generation
//!   moved, and a hearer's row read only while the generation is the row's (a step before it may move it: a stop its
//!   status tell asked for), so a run reads no table per bar; a debug build compares it with the tables at every read
//!   (`CoreThread::debug_check_run_plan`, `CoreThread::step_mount_heard`).
//! - **A live bar's hearer rows** of a series ([`BarRow`]'s `steps`, in the bar lane's table `CoreHot::bar_audience`):
//!   each hearer's [`StepHearer`], as a history run keeps it, taken at the row's first LIVE step and at the first after
//!   the generation moved (`CoreThread::bar_hearer_row`, cold) and read by number on every live bar
//!   (`CoreThread::moment_steps`), each one only while the generation is the row's, for the same reason; a debug build
//!   compares it with the tables at every step (`CoreThread::step_mount_heard`). A history run never takes them.
//! - **The view rows** of a DECLARED mount slot (`CoreCold::mount_view_rows`, `crate::runtime::strategy_drive::ViewRow`,
//!   resolved by `CoreThread::ready_view_rows`): each row of its per-symbol tables (its own symbol, then each declared
//!   leg) with its venue, the engine its position and price are read from and whether it is the first of its name, read
//!   by every lend of the tables (`CoreThread::declared_views`, `CoreThread::lend_bar_views_in_slot`) and by a
//!   hook's legs' quotes (`crate::runtime::strategy_drive::StepLegQuotes`: a step's and an order event's), so a lend
//!   resolves no venue, engine or route per row. Its inputs (the
//!   slot's mount, legs and engine, the engine set) move under writers 1 to 4.
//! - **The tick row** of a `(venue, symbol)` a tick named (`runtime/tick_rows.rs`'s `TickRow`, read by
//!   `CoreThread::tick_row` on every quote, trade and book): the venue's sole-account engine when it takes the
//!   symbol (a series route's inputs) and the mounts that hear the pair (the tick table's row: its one builder,
//!   `CoreThread::rebuild_tick_audience`, drops the tick rows' plans instead of moving the generation, as nothing
//!   else reads that table).
//!
//! # The writers: every call of [`CoreThread::move_plans`]
//!
//! 1. `CoreThread::rebuild_mount_numbers`, run last by `assemble_core`, by `recompute_mount_gates` (every runtime
//!    mount, `add_mounts_hot` included, and every unmount) and by `mount_strategy_runtime` after it moved the mount's
//!    `fill` word: the slots' `mount_engine` (a runtime mount's), `mount_symbols`, `any_mount_multi`,
//!    `mount_closes_at_close`, `CoreConfig::mount_fills_at_close`, `mount_budget` and the slots'
//!    strategies.
//! 2. `CoreThread::refresh_paper_engines` (`any_paper_engine`), run by `assemble_core` and by an account's start and
//!    stop (`add_engine_hot`, `stop_engine_hot`).
//! 3. `add_engine_hot`, after the account's engine joined the set (`extra_engines`), its mounts were REBOUND onto it
//!    (`mount_engine`, decision 0305's ruling 3) and `multi_account` was derived again.
//! 4. `stop_engine_hot`, after the account's engine was retired (`retired_engines`): the venue's sole-account engine
//!    moves to a newer one of the key, or to none.
//! 5. The `Command::AdmitSymbol` arm of `CoreThread::dispatch`, after `Engine::admit_symbol`: an engine's symbol set.
//! 6. `CoreThread::release_symbol`, after `Engine::unadmit_symbol`: the same set.
//! 7. `CoreThread::lower_combo`, after a combo's leg joined its engine's set (`Engine::push_extra_symbol`).
//! 8. `mount_policy.rs`'s `CoreThread::stop_mount`, after the not-active policy marked the slot stopped
//!    (`MountPolicySlot::stopped`, a history run's hearer row reads it), before its `on_stop`.
//! 9. `CoreThread::resume_mount`, after the operator's resume cleared that mark.
//! 10. `moment.rs`'s `CoreThread::hold_steps`, after it HELD a slot's step for a bar of its set
//!     (`MountPolicySlot::awaiting`, which a step row's `stopped` reads beside the policy's stop), before the fold.
//! 11. `moment.rs`'s `CoreThread::release_held_steps`, after it cleared that mark, before the slot's step, and
//!     `CoreThread::rebuild_set_slots`, after it dropped the hold of a slot no set holds any more.
//! 12. `crate::history::CoreStepper::new`, after it armed `CoreCold::history_rejections` (the history core's mark,
//!     which `CoreThread::closes_on_paper` reads), once, before the first step.
//!
//! Every other writer of the stopped mark is a slot's mount or unmount (`take_carried_flags` and `install_mount`, which
//! end in writer 1, `unmount_strategy_runtime`, which does too) or the assembly (`assemble_core`, writer 1 last).
//!
//! Not writers, and why: an engine's TIER is told before the engine joins a core (assembly, the paper fallback,
//! `Engine::from_snapshot`) and never while it runs; an engine's risk LIMITS (its initial margin requirement among
//! them) are no row's input: a step reads them on demand (`StepReads`), and the runtime writers of a symbol's grid,
//! an admission (decision 0337, the `Command::AdmitSymbol` arm) and a release (`release_symbol`), move the copy each
//! slot's broker keeps (`CoreThread::grid_moved`); `detach_engine_hot` moves no fact a row reads; a snapshot's
//! restore of an engine's symbol set (`Engine::restore_runtime_state`) runs at the boot, before any bar, or onto an
//! engine that has not joined the core yet (a late join, before `add_engine_hot`'s writer 3); and a client's own BOOK
//! SET (`vike_paper::ExecutionClientPaperMulti`): its books are added at its assembly or by its book maker (at an
//! order, a quote or a stated contract value of a symbol with none) and never removed, a re-added one keeping its
//! place, so a position once answered never moves, and a book opened after the row was resolved (kept as none) is
//! found by the bar's symbol, as the client checks every position it is handed. The debug compare allows exactly
//! that one difference.
//!
//! # A new row
//!
//! A field of an existing plan, or a new plan beside them read through the same generation (never a second
//! generation): its fact computed in the row's `*_now` (the debug compare reads it), and every writer of that fact's
//! inputs ending in [`CoreThread::move_plans`] and listed above, in this module doc and decision 0308.

use super::*;

/// A mount slot's STEP PLAN: what its bar step reads that only a cold writer moves (the module doc's writer list).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StepPlan {
    /// The slot's own engine ([`CoreThread::mount_engine`]): every read the step's broker makes and its drain.
    pub(crate) engine: usize,
    /// The venue of that engine (`Engine::venue`), which no writer moves while the engine lives (the engines are only
    /// appended): a fill on it books on the slot's route with no engine read (`CoreThread::route_of_key`'s first
    /// answer).
    pub(crate) engine_venue: vike_model::Venue,
    /// A declared mount on a core with one (`any_mount_multi` and the slot's legs): its broker reads the per-symbol
    /// tables (`declared_views`).
    pub(crate) declared: bool,
    /// [`CoreThread::closes_on_paper`]: the step's orders wait for its bar's close.
    pub(crate) closes_on_paper: bool,
    /// The slot's strategy hears steps (`vike_model::Strategy::hears_bar_steps`, asked when the plan resolves, never
    /// per bar): its step follows its last series of the moment ([`CoreThread::deliver_bar_step`]).
    pub(crate) bar_step: bool,
    /// `closes_on_paper || bar_step`: the ONE read a step whose slot does neither pays for both.
    pub(crate) tail: bool,
    /// The slot's strategy hears its orders' non-terminal events, an `Accepted` or a refused modify
    /// (`vike_model::Strategy::hears_order_events` and `vike_model::StrategyHears::ORDER_UPDATES`, asked when the plan
    /// resolves, never per event): what decides an `Accepted`'s delivery to the slot
    /// (`CoreThread::deliver_order_event`), never the order; a refused modify is heard under [`Self::order_ends`] too.
    pub(crate) order_updates: bool,
    /// The same for its orders' ENDS (`vike_model::StrategyHears::ORDER_ENDS`): a terminal event's delivery, a fill's
    /// `Filled` end, and a modify our gate refused (`vike_model::OrderEventKind::is_heard_with_ends`).
    pub(crate) order_ends: bool,
    /// The slot's strategy hears its fills (`vike_model::StrategyHears::FILLS`): a fill's `on_fill`. Its ledger and its
    /// closed trades book the fill either way.
    pub(crate) fills: bool,
}

/// What a strategy's declarations say of its orders' events and its fills, asked when a plan resolves: whether it hears
/// their updates, their ends and its fills (`hears_order_events` decides order events whole, `hears` each kind).
pub(crate) fn order_and_fill_hearing(
    strategy: &(dyn for<'a> Strategy<LiveBroker<'a>> + Send),
) -> (bool, bool, bool) {
    use vike_model::StrategyHears as H;
    let (events, hears) = (strategy.hears_order_events(), strategy.hears());
    (events && hears.any(H::ORDER_UPDATES), events && hears.any(H::ORDER_ENDS), hears.any(H::FILLS))
}

/// **A mount slot that hears a series' bar**, with what its bar step reads of it that only a cold writer moves: whether
/// its not-active policy stopped it (writers 8 and 9) or its step is held for a bar of its set (writers 10 and 11,
/// `CoreThread::mount_steps_held`), its [`StepPlan`] and whether its step lends more than its own
/// figures (`CoreThread::step_has_extras`). A history run keeps one per hearer of each series it folds
/// (`runtime/dispatch.rs`'s `RunPlan`), a live bar one per hearer in its series' row of the bar lane's table
/// ([`BarRow`]), and a step after a writer moved a run's generation reads the tables (`step_mount_on_bar_over`). All hand
/// it to the one step body by reference (`CoreThread::step_mount_heard`), which reads it after the mount's status tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StepHearer {
    pub(crate) slot: usize,
    pub(crate) stopped: bool,
    pub(crate) plan: StepPlan,
    pub(crate) extras: bool,
}

/// **The bar lane's row of a series** (`CoreHot::bar_audience`, by series id): the slots that hear its closed bars,
/// in mount order (`CoreThread::mount_hears`, asked at the series' first bar after a mount change), and each one's
/// [`StepHearer`] as a LIVE step reads it, at the plan generation `at` names (`u64::MAX` before the row's first live
/// step, `CoreThread::bar_hearer_row`). A history run never takes `steps` (its `RunPlan` keeps its own), so a row it
/// folds holds its slots alone.
pub(crate) struct BarRow {
    pub(crate) slots: Box<[usize]>,
    pub(crate) at: u64,
    pub(crate) steps: Box<[StepHearer]>,
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Mount slot `slot`'s [`StepHearer`] from the facts as they stand: what a history run keeps per hearer
    /// (`CoreThread::run_plan`) and what a debug build compares a kept one with.
    pub(crate) fn step_hearer_now(&self, slot: usize) -> StepHearer {
        let plan = self.step_plan_now(slot);
        StepHearer {
            slot,
            stopped: self.mount_steps_held(slot),
            plan,
            extras: self.step_has_extras(slot, plan.declared),
        }
    }

    /// Mount slot `slot`'s [`StepPlan`]: the row kept at this generation, else resolved now (cold). A debug build
    /// resolves it afresh and asserts the kept one equals it (the module doc).
    ///
    /// `inline(always)`: every bar step reads it; F0 2026-12-08, unmarked with the 12 other bar-fold phase marks:
    /// core-msg +91/bar, folio 100 full +4279/step.
    #[inline(always)]
    pub(crate) fn step_plan(&mut self, slot: usize) -> StepPlan {
        match self.hot.step_plans.get(slot) {
            Some(&(at, plan)) if at == self.hot.plan_gen => {
                // a hook's panic empties its slot with no plan writer (decision 0302): an emptied slot's row is kept
                debug_assert!(
                    self.hot.mounts[slot].is_none() || plan == self.step_plan_now(slot),
                    "slot {slot}'s step plan moved with no writer moving the plan generation: kept {plan:?}"
                );
                plan
            }
            _ => self.resolve_step_plan(slot),
        }
    }

    /// Mount slot `slot`'s [`StepPlan`] from the facts as they stand.
    fn step_plan_now(&self, slot: usize) -> StepPlan {
        let closes_on_paper = self.closes_on_paper(slot);
        let bar_step = self.hot.mounts[slot].as_ref().is_some_and(|m| m.strategy.hears_bar_steps());
        let (order_updates, order_ends, fills) = match self.hot.mounts[slot].as_ref() {
            Some(m) => order_and_fill_hearing(&*m.strategy),
            None => (false, false, false),
        };
        let engine = self.mount_engine(slot);
        StepPlan {
            engine,
            engine_venue: self.engine(engine).venue,
            declared: self.rare & RARE_MOUNT_MULTI != 0 && !self.hot.mount_symbols[slot].is_empty(),
            closes_on_paper,
            bar_step,
            tail: closes_on_paper || bar_step,
            order_updates,
            order_ends,
            fills,
        }
    }

    /// [`Self::step_plan`] at a slot whose row is missing or older than the generation: resolved and kept. Cold: a
    /// slot's first step after a writer.
    #[cold]
    #[inline(never)]
    fn resolve_step_plan(&mut self, slot: usize) -> StepPlan {
        let plan = self.step_plan_now(slot);
        if self.hot.step_plans.len() <= slot {
            // generation 0 is no generation (the core starts at 1), so a row filled in here is resolved at its read
            self.hot.step_plans.resize(slot + 1, (0, plan));
        }
        self.hot.step_plans[slot] = (self.hot.plan_gen, plan);
        plan
    }

    /// Mount slot `slot`'s LEVERAGE ROW from the facts as they stand: its budget's `max_leverage` as stated and its
    /// engine's initial margin requirement, what `LiveBroker`'s `leverage_ceiling` judges when the strategy asks.
    pub(crate) fn leverage_row_now(&self, slot: usize) -> (Option<f64>, Option<f64>) {
        let margin = self.engine(self.mount_engine(slot)).gate.limits.initial_margin_requirement;
        (self.mount_max_leverage(slot), margin)
    }

    /// **Move the plan generation**: every plan row is resolved again at its next read. The ONE call each writer of a
    /// planned fact ends in (the module doc lists them). Cold. The leverage rows are kept in the slots' hook brokers,
    /// so they go with them, and the drain's status gate drops the routes it judged clear (`CoreCold::status_clear`,
    /// which `CoreThread::refresh_status` drops too).
    #[cold]
    pub(crate) fn move_plans(&mut self) {
        self.hot.plan_gen = self.hot.plan_gen.wrapping_add(1);
        // a hook broker is parked with its buffers cleared (`CoreThread::park_broker`): dropping one loses nothing
        debug_assert!(
            self.cold.hook_brokers.iter().flatten().all(|b| !b.buffers_anything()),
            "a parked hook broker holds a buffered verb"
        );
        self.cold.hook_brokers.clear();
        // the route an order of a mount takes is planned facts: the drain's status gate judges it again
        // (`CoreCold::status_clear`)
        self.cold.status_clear.clear();
        // the tick rows' book readers are planned facts too (`CoreThread::books_heard`)
        self.hear_every_book();
    }
}
