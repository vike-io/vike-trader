//! The bar-path run loop (`StrategyEngine::run`).

use std::rc::Rc;

use vike_marketdata::{Bar, BarSeriesShared};
use vike_model::Strategy;

use super::{
    LedgerEventKind, MirrorFunding, OrderBrokerSimulator, OrderEmulationMarketHook, StrategyEngine,
    equity_of, settle_unrealized_pnl,
};
use vike_analytics::{TradingRecord, TradingRecordSimulator, TradingRecordSource};

/// One symbol of a bar run as its loop walks it: the symbol's bars, lent from the run's series for the whole loop, and
/// its PnL curve, one point a step. One list of the two, so the loop keeps one address for both across a step.
struct SymbolLane<'a> {
    bars: &'a [Bar],
    curve: Vec<f64>,
}

/// The phases of a bar step that a plain run has no work in, one bit each, grouped by the point of the step they run
/// at (`StrategyEngine::step_rare`). A point's bits are what the loop found due there, each phase's field test.
mod rare {
    /// The margin rule's step start (`OrderBrokerSimulator::note_bar_start`).
    pub(super) const MARGIN_START: u32 = 1 << 0;
    /// Drops pushed since the clock last moved, stamped with it (`OrderBrokerSimulator::set_now`'s first step).
    pub(super) const DROPS: u32 = 1 << 1;
    /// The step's start, before its clock moves to the bar's open.
    pub(super) const START: u32 = MARGIN_START | DROPS;
    /// The account's trading status as of the open (`StrategyEngine::advance_trading_status`).
    pub(super) const STATUS: u32 = 1 << 2;
    /// The inputs as of the open (decision 0271).
    pub(super) const INPUTS_AT_OPEN: u32 = 1 << 3;
    /// The conversion rates as of the open (decision 0243).
    pub(super) const RATES: u32 = 1 << 4;
    /// The scheduled funding due by the bar (`StrategyEngineConfig::funding_schedule`).
    pub(super) const FUNDING_SCHEDULE: u32 = 1 << 5;
    /// Binary resolutions (`StrategyEngineConfig::resolution`).
    pub(super) const RESOLUTIONS: u32 = 1 << 6;
    /// Option expiries (`StrategyEngineConfig::option_specs`).
    pub(super) const EXPIRIES: u32 = 1 << 7;
    /// Stale-price bookkeeping (`StrategyEngineConfig::max_price_staleness_ms`).
    pub(super) const STALENESS: u32 = 1 << 8;
    /// A stop armed on a position held.
    pub(super) const STOPS: u32 = 1 << 9;
    /// The fills: the shared-cash lane's every step, else a symbol with sub-bars this step or an order resting or held.
    pub(super) const FILLS: u32 = 1 << 10;
    /// The step's open, before and through its fills.
    pub(super) const OPEN: u32 = STATUS
        | INPUTS_AT_OPEN
        | RATES
        | FUNDING_SCHEDULE
        | RESOLUTIONS
        | EXPIRIES
        | STALENESS
        | STOPS
        | FILLS;
    /// The step's close points passed (`OrderBrokerSimulator::decides_in_bar`).
    pub(super) const CLOSE_POINTS: u32 = 1 << 11;
    /// A resting combo (`OrderBrokerSimulator::combo_rests`).
    pub(super) const COMBOS: u32 = 1 << 12;
    /// After the step's fills and a trade-count step's width.
    pub(super) const FILLED: u32 = CLOSE_POINTS | COMBOS;
    /// The step's funding on its bars (`StrategyEngine::charge_bar_funding`).
    pub(super) const FUNDING: u32 = 1 << 13;
    /// Variation-margin settlement (`OrderBrokerSimulator::settle_variation_margin`).
    pub(super) const MARGIN: u32 = 1 << 14;
    /// The removal-day exits (a membership mask).
    pub(super) const INACTIVE: u32 = 1 << 15;
    /// The margin call (a margin rule or a maintenance rate).
    pub(super) const LIQUIDATION: u32 = 1 << 16;
    /// After the closes are written.
    pub(super) const SETTLE: u32 = FUNDING | MARGIN | INACTIVE | LIQUIDATION;
    /// A mount that latched at this close hears its status move.
    pub(super) const LATCH_TELL: u32 = 1 << 17;
    /// The inputs as of the close, for the decision.
    pub(super) const INPUTS_AT_CLOSE: u32 = 1 << 18;
    /// The emulated orders' laws on the bar.
    pub(super) const EMULATED: u32 = 1 << 19;
    /// The ends of the orders placed through the order seam (`OrderBrokerSimulator::seam_quiet`), past warmup.
    pub(super) const ORDER_ENDS: u32 = 1 << 20;
    /// After the mount budgets, before the strategy's hook.
    pub(super) const DECIDE: u32 = LATCH_TELL | INPUTS_AT_CLOSE | EMULATED | ORDER_ENDS;
    /// The in-bar rules on the book the strategy left (`OrderBrokerSimulator::after_decide`), past warmup.
    pub(super) const AFTER_DECIDE: u32 = 1 << 21;
    /// The rebalances' release and the closed-trade marks (`OrderBrokerSimulator::after_step`).
    pub(super) const AFTER_STEP: u32 = 1 << 24;
    /// After the strategy's hook, before the step's equity point.
    pub(super) const AFTER: u32 = AFTER_DECIDE | AFTER_STEP;
}

impl<S: Strategy<OrderBrokerSimulator>> StrategyEngine<S> {
    /// The run over TIME bars: a bar closes at its open plus the run's bar length (`Inputs::bar_ms`). A trade-count
    /// series runs through [`Self::run_counted`].
    pub fn run(&mut self) -> TradingRecord {
        debug_assert!(!self.core.is_counted(), "a trade-count series runs through run_counted");
        // asked once a run, as the steps are: a strategy that hears no order event hears none of any order
        self.hears_order_events = self.strategy.hears_order_events();
        // ⚠ A LAST line of defence, not the refusal an operator sees: `run::dispatch::refuse_ragged_series` catches a
        // ragged universe at load and names both symbols and both lengths. A bar run steps every series one bar a
        // step; a tick run's series close on its clock and may differ (`StrategyEngine::new_shared`).
        assert!(
            self.core.bars.iter().all(|series| series.len() == self.core.n),
            "all symbol series must have the same length (aligned)"
        );
        // asked once, before the loop is chosen: a strategy that hears no step runs a loop with no step in it
        if self.strategy.hears_bar_steps() {
            self.run_bars::<true, false>()
        } else {
            self.run_bars::<false, false>()
        }
    }

    /// The run over a TRADE-COUNT series (`"60t"`, decision 0315, `BarSeriesShared::counted`): each bar closes at its
    /// own close. A door of its own, never a branch of [`Self::run`]: a second loop reachable from `run` is a second
    /// caller of every step helper, and LLVM then stopped inlining eight of them into the time loop, +124 instr/bar on
    /// the default backtest (F0, 2026-12-01). A program that runs no count series builds no count loop.
    ///
    /// # Panics
    ///
    /// When the run's series carries no closes.
    pub fn run_counted(&mut self) -> TradingRecord {
        assert!(
            self.core.is_counted(),
            "run_counted runs a trade-count series (BarSeriesShared::counted)"
        );
        // asked once a run, as `Self::run` asks it
        self.hears_order_events = self.strategy.hears_order_events();
        if self.strategy.hears_bar_steps() {
            self.run_bars::<true, true>()
        } else {
            self.run_bars::<false, true>()
        }
    }

    /// Whether the run's series is a trade-count one, which [`Self::run_counted`] runs.
    #[must_use]
    pub fn is_counted(&self) -> bool {
        self.core.is_counted()
    }

    /// The bar loop of [`Self::run`] and [`Self::run_counted`]; `STEPS`: the strategy hears steps
    /// (`Strategy::on_bar_step`); `COUNTED`: the run's bars are a trade-count series (decision 0315), each with its own
    /// close (`BarSeriesShared::closes`), which the loop writes as the step's width (`InputView::set_bar_ms`) once the
    /// step's fills are done, so the bar before's close fills read that bar's width and the step's decision and its
    /// close fills read its own. Out of line, so a change elsewhere cannot fold the loop into `run`
    /// and move its code (seen in callgrind while the order-id change was measured: the loop inlined there, the idle
    /// portfolio rows moved by tens of instructions a step).
    #[inline(never)]
    fn run_bars<const STEPS: bool, const COUNTED: bool>(&mut self) -> TradingRecord {
        let mut equity_curve: Vec<f64> = Vec::with_capacity(self.core.n);
        let mut equity_ts: Vec<i64> = Vec::with_capacity(self.core.n);
        // The run's series as slices, taken once, each beside its symbol's curve (`SymbolLane`): a step reads its bars
        // through them, never through a view it derefs or an `Rc` it clones per bar, and a hook handed one of them
        // borrows nothing of `self`.
        let held: Vec<Rc<BarSeriesShared>> = self.core.bars.clone();
        let mut lanes: Vec<SymbolLane<'_>> = held
            .iter()
            .map(|s| SymbolLane { bars: s, curve: Vec::with_capacity(self.core.n) })
            .collect();
        // one per symbol: the run's series are indexed like its symbols
        let n_symbol = lanes.len();
        debug_assert_eq!(n_symbol, self.core.symbols.len(), "a series per symbol");
        // THE SHARED-CASH ADMISSION PHASE is reached by either door, and this is the ONE place
        // the disjunction is spelled: `StrategyEngineConfig::decide = Simultaneous` IMPLIES it, because
        // `fill_step_gated` is the only lane in this engine where a cross-section exists to be
        // ordered at all — the per-symbol `fill_pending` loop consumes the open-position caps in
        // list order inside `dispatch_fill` and offers no site where a ranking could apply. So a
        // "simultaneous" mode on the non-gated lane would be a name with nothing behind it; see
        // `DecideMode::Simultaneous`.
        let gated = self.core.cash_gate || self.core.decide.is_simultaneous();
        // The run's last decision, the last bar's close: where each input's whole series ends
        // (`OrderBroker::input_whole`; a no-op unless the run serves it).
        if n_symbol > 0 && self.core.n > 0 {
            let last = self.core.n - 1;
            // a trade-count run's last bar closes at its own close (`OrderBrokerSimulator::count_close`)
            let end = if COUNTED {
                self.core.count_close(last)
            } else {
                self.core.inputs.close_of(self.core.bars[0][last].timestamp)
            };
            self.core.inputs.end_at(end);
        }
        // The test build logs EVERY bar run's cash and position events and rebuilds its curve from them at the
        // end, bit for bit (`ledger_events.rs`): a new mutator that does not log reddens this crate's suites.
        #[cfg(any(test, feature = "test-support"))]
        let ledger_start = self.core.start_ledger_log();
        // The trading status the run starts at, its first bar's (no change the policy answers), so what
        // `on_start` sends is judged at it too.
        let first =
            if n_symbol > 0 && self.core.n > 0 { self.core.bars[0][0].timestamp } else { 0 };
        // No bar has closed until the first step's fills are done: `on_start`, the start's status and that step's
        // fills (an order `on_start` placed fills at its open) read no bar, and `index()` answers `0`, as live answers
        // before its first close (`OrderBrokerSimulator::closed_bars`). The step sets the index after its fills.
        self.core.index = usize::MAX;
        self.advance_trading_status(first);
        self.strategy.on_start(&mut self.core);
        // the status at the start, before the first bar (decision 0305): what the broker answers, `Active` with no
        // timeline; not warmup-gated
        let status = vike_model::OrderBroker::trading_status(&self.core, None);
        self.strategy.on_trading_status(&mut self.core, &status);
        // From here a bar run DECIDES at each step's close: `OrderBroker::now` answers it and the step's orders are
        // judged there (`OrderBrokerSimulator::deciding`, set once for the run, so a step writes nothing for it;
        // `OrderBrokerSimulator::judge_now`). Every hook that is no decision (an order's end, a status change, the
        // stop) clears it around its call, and a fill's hook is told by the fill under delivery (`InBar::delivering`):
        // each reads its own time (the `now` field) and is judged by it.
        self.core.deciding = true;
        // ⚠ The loop's own code is a bar step's plain path alone (`crates/vike-simulator/CLAUDE.md`'s "Local traps"):
        // each point of the step asks what it has due beyond that path (`StrategyEngine::due_at_open` and its
        // siblings: field tests, and walks with no call in them) and hands it to `StrategyEngine::step_rare`.
        for i in 0..self.core.n {
            self.core.step = i;
            let open = if n_symbol > 0 { lanes[0].bars[i].timestamp } else { 0 };
            // The step's start, before the clock moves to the bar's open (`rare::START`).
            let due = self.due_at_start();
            if due != 0 {
                self.step_rare(due, i, open, gated, &lanes);
            }
            // `OrderBrokerSimulator::set_now`'s second step written in place, as the tick loop's clock move
            self.core.now = open;
            // Its open, before and through its fills (`rare::OPEN`).
            let due = self.due_at_open(i, gated);
            if due != 0 {
                self.step_rare(due, i, open, gated, &lanes);
            }
            // A trade-count step's own width, now that the bar before's close fills read that bar's (a constant branch:
            // the time loop holds none of it).
            if COUNTED {
                let width = self.core.count_close(i) - lanes[0].bars[i].timestamp;
                self.core.inputs.set_bar_ms(width);
            }
            // The step's close points passed and its resting combos (`rare::FILLED`).
            let due = self.due_after_fills();
            if due != 0 {
                self.step_rare(due, i, open, gated, &lanes);
            }
            self.core.index = i;
            // Each symbol's close; then the step's funding, which reads no other symbol's price, when a symbol is held
            // and the run asks a source (`StrategyEngine::charge_bar_funding`). A trade's excursions are measured after
            // the run (`OrderBrokerSimulator::measure_excursions`), never here.
            for (st, lane) in self.core.symbol.iter_mut().zip(&lanes) {
                st.price = lane.bars[i].close;
            }
            let funding_due = self.core.funding_source.is_some()
                && self.core.symbol.iter().any(|st| st.pos.size != 0.0);
            // The step's funding, then the margin's settlement and calls at its close (`rare::SETTLE`).
            let due = self.due_at_settle(funding_due);
            if due != 0 {
                self.step_rare(due, i, open, gated, &lanes);
            }
            // a portfolio run's mount budgets at this close, after the margin call and before any
            // strategy steps, as the live core sweeps them (none on a plain run)
            if !self.core.mounts.is_empty() {
                self.core.sweep_mount_budgets();
            }
            // What comes before the strategy's hook (`rare::DECIDE`).
            let due = self.due_before_decide(i);
            if due != 0 {
                self.step_rare(due, i, open, gated, &lanes);
            }
            let ts = open;
            if i >= self.warmup {
                // Strategy._on_step: fan the bundle out per symbol, in CROSS-SECTION order —
                // `symbols` order under the default `DecideMode::Sequential`, so this loop is the
                // frozen one index for index.
                //
                // ⚠ The ENGINE's own reads do not move during this fan-out (no fill lands here,
                // so `cash`, `equity_now` and `open_risk` are the same for every symbol in the
                // step), which is why re-ordering it is not what closes the list-order defect —
                // the folds and the allocator are. It is re-ordered anyway because a STRATEGY may
                // carry cross-sectional state of its own (a rank, a budget it hands out, a "first
                // signal this bar wins" latch), and leaving the fan-out in list order would keep
                // a hidden argv dependency alive on the one side the engine cannot see. Under
                // `Simultaneous` the sequence a strategy observes is a property of the universe.
                // The bar is lent from `lanes`, the run's slices (held by `held`, not by the core), so
                // &lanes[si].bars[i] doesn't borrow core -> &mut core coexists, and bars_for still reads the live
                // self.core.bars.
                // The step DECIDES at its close (decision 0271) and its orders are JUDGED there, as the live core
                // judges a bar step's (`bar_step_close`): `OrderBroker::now` answers it and every gate that reads the
                // clock, and every drop, take it from `OrderBrokerSimulator::judge_now`, asked only where an order
                // is judged, so the clock stays the open and a step pays nothing for it. A run that states no bar
                // length judges at the open.
                for k in 0..n_symbol {
                    let si = self.core.cross_section()[k];
                    // a portfolio run hands the bar to the mounts that trade this slot (`crate::mounted`)
                    self.core.dispatching_slot = si;
                    // a strategy the not-active policy stopped hears nothing more (`advance_trading_status`)
                    if !self.core.strategy_stopped {
                        self.strategy.on_bar(&mut self.core, &lanes[si].bars[i]);
                    }
                }
                // ...then the step, once every symbol's bar was heard (`Strategy::on_bar_step`): the same decision, at
                // the same close
                if STEPS && !self.core.strategy_stopped {
                    self.step_bars(i, ts);
                }
            }
            // What comes after the strategy's hook, before the step's equity point (`rare::AFTER`).
            let due = self.due_after_decide(i);
            if due != 0 {
                self.step_rare(due, i, open, gated, &lanes);
            }
            // `OrderBrokerSimulator::equity_now`'s fold and `symbol_pnl`'s sum written here, not called, as the tick
            // loop writes its peak's
            let core = &self.core;
            let eq = equity_of(core.seed, core.balance, core.realized_pnl, &core.book, |si| {
                (core.value_of_index(si), core.symbol[si].pos, core.symbol[si].price)
            });
            self.core.equity_peak = self.core.equity_peak.max(eq);
            equity_curve.push(eq);
            equity_ts.push(ts);
            for (si, lane) in lanes.iter_mut().enumerate() {
                let st = &self.core.symbol[si];
                let pnl = settle_unrealized_pnl(self.core.value_of_index(si), &st.pos, st.price);
                lane.curve.push(st.realized + pnl);
            }
            // a portfolio run's mounts' PnL beside it (none on a plain run)
            if !self.core.mounts.is_empty() {
                self.core.sample_mount_curves(false);
            }
        }
        // the run's decisions are over: the end-of-run sweeps' fills and `on_stop` read their own time
        self.core.deciding = false;
        // END-OF-RUN binary-resolution sweep (no-op when unconfigured): the tape may stop before
        // the market resolves, which is the normal prediction-market shape. Settle at each
        // symbol's LAST bar ts; when anything settled, re-point the curves' final sample at the
        // post-settlement equity so `equity_curve.last()` still agrees with `final_equity` (the
        // sample COUNT never changes — no extra point, no ts shift).
        if self.core.resolution.is_some() {
            let last_timestamp: Vec<i64> = (0..n_symbol)
                .map(|si| {
                    if self.core.n > 0 { self.core.bars[si][self.core.n - 1].timestamp } else { 0 }
                })
                .collect();
            if self.final_resolution_sweep(&last_timestamp) {
                if let Some(last) = equity_curve.last_mut() {
                    *last = self.core.equity_now();
                }
                for (si, lane) in lanes.iter_mut().enumerate() {
                    if let Some(last) = lane.curve.last_mut() {
                        *last = self.core.symbol_pnl(si);
                    }
                }
                self.core.sample_mount_curves(true);
            }
        }
        // END-OF-RUN option-expiry sweep (no-op when unconfigured): the tape may stop before an
        // option's expiry_ms (see `final_option_expiry_sweep`). Same curve re-point as the binary
        // sweep above so `equity_curve.last()` stays equal to `final_equity` (sample COUNT
        // unchanged) whenever something settled.
        if self.core.option_specs.is_some() {
            let last_timestamp: Vec<i64> = (0..n_symbol)
                .map(|si| {
                    if self.core.n > 0 { self.core.bars[si][self.core.n - 1].timestamp } else { 0 }
                })
                .collect();
            if self.final_option_expiry_sweep(&last_timestamp) {
                if let Some(last) = equity_curve.last_mut() {
                    *last = self.core.equity_now();
                }
                for (si, lane) in lanes.iter_mut().enumerate() {
                    if let Some(last) = lane.curve.last_mut() {
                        *last = self.core.symbol_pnl(si);
                    }
                }
                self.core.sample_mount_curves(true);
            }
        }
        // ...once: a strategy the not-active policy stopped heard it then
        if !self.core.strategy_stopped {
            self.strategy.on_stop(&mut self.core);
        }
        self.core.note_kept_ticks();
        self.core.stamp_drops();
        self.core.measure_excursions();
        #[cfg(any(test, feature = "test-support"))]
        self.core.assert_ledger_rebuilds(&ledger_start, &equity_curve);
        let per_symbol_pnl: Vec<(String, f64)> = (0..n_symbol)
            .map(|si| (self.core.symbols[si].clone(), self.core.symbol_pnl(si)))
            .collect();
        TradingRecord {
            n_trades: self.core.trades.len(),
            trades: self.core.trades.clone(),
            equity_curve,
            final_equity: self.core.equity_now(),
            per_symbol_pnl,
            per_symbol_curves: self
                .core
                .symbols
                .iter()
                .cloned()
                .zip(lanes.into_iter().map(|lane| lane.curve))
                .collect(),
            benchmark_curve: None,
            equity_timestamp: equity_ts,
            funding_paid: self.core.funding_paid,
            // The commission total, mirrored off the engine with the counters below — a stamp on a
            // ranked answer cannot be read off the equity curve, and this is the run that charged it.
            commissions_paid: self.core.commissions_paid,
            settle_price: self.core.settle_price(),
            // The engine's own findings (an option it could not settle); the harness appends the store's.
            data_warnings: self.core.data_warnings.clone(),
            closed_trades: self.core.closed_trade_metrics(),
            forecasts: self.core.forecasts.clone(),
            // One point a bar: the curve is the path.
            sampling: None,
            // A portfolio's mount rows are the harness's to fill (they name the profile's files).
            mounts: None,
            // What the strategy's hooks failed with, read once, after `on_stop` (a portfolio's mounts
            // together).
            strategy_failures: self.strategy.failures(),
            source: TradingRecordSource::Backtest(TradingRecordSimulator {
                intrabar_both_hit: self.core.intrabar_both_hit,
                stale_deferrals: self.core.stale_deferrals,
                impact_unpriced: self.core.impact_unpriced,
                session_deferrals: self.core.session_deferrals,
                // Already-accumulated diagnostics mirrored out for the zero-trade analyzer (a clone
                // after the fold loop, not new hot-path counting — see TradingRecordSimulator's docs).
                dropped: self.core.dropped.clone(),
                dropped_at: self.core.dropped_at.clone(),
                below_min_reversals: self.core.below_min_reversals,
                warmup: self.warmup,
                // The realised maker/taker mix, mirrored the same way.
                maker_fills: self.core.maker_fills,
                taker_fills: self.core.taker_fills,
            }),
        }
    }

    /// Step `i` (its bars open at `ts`) to a strategy that hears steps: every run slot's bar at it, by
    /// `OrderBroker::symbols`' order (every slot has one: the run's series are aligned), no slot joined or left.
    /// Out of line: only such a strategy comes here.
    #[cold]
    #[inline(never)]
    fn step_bars(&mut self, i: usize, ts: i64) {
        let series: Vec<_> = self.core.bars.iter().map(Rc::clone).collect();
        let bars: Vec<Option<&vike_marketdata::Bar>> = series.iter().map(|s| s.get(i)).collect();
        let step = vike_model::BarStep { timestamp: ts, bars: &bars, joined: &[], left: &[] };
        self.strategy.on_bar_step(&mut self.core, &step);
    }

    // The `due_*` tests below are each asked from ONE place, their point in `run_bars`, so the loop holds them whole
    // (a function with one caller is always copied into it); `step_rare` asks each phase's test again itself.

    /// What a bar step has due beyond its plain path at its start (`rare::START`'s bits).
    fn due_at_start(&self) -> u32 {
        let c = &self.core;
        let mut due = 0;
        if c.shortfall_cover.is_some() {
            due |= rare::MARGIN_START;
        }
        if c.dropped_at.len() != c.dropped.len() {
            due |= rare::DROPS;
        }
        due
    }

    /// What step `i` has due at its open, before and through its fills (`rare::OPEN`'s bits); `gated`: the run fills
    /// on the shared-cash lane, every step.
    fn due_at_open(&self, i: usize, gated: bool) -> u32 {
        let c = &self.core;
        let mut due = 0;
        if !c.trading_status_due.is_empty() {
            due |= rare::STATUS;
        }
        if !c.inputs.names().is_empty() {
            due |= rare::INPUTS_AT_OPEN;
        }
        if !c.quote_conversion_by_si.is_empty() {
            due |= rare::RATES;
        }
        if !c.funding_schedule.is_empty() {
            due |= rare::FUNDING_SCHEDULE;
        }
        if c.resolution.is_some() {
            due |= rare::RESOLUTIONS;
        }
        if c.option_specs.is_some() {
            due |= rare::EXPIRIES;
        }
        if c.max_price_staleness_ms.is_some() {
            due |= rare::STALENESS;
        }
        // walks with no call in them: a stop armed on a position held (`StrategyEngine::check_stop`'s guard), and a
        // symbol with sub-bars this step or an order resting or held (`StrategyEngine::fill_pending`'s)
        if c.symbol.iter().any(|st| st.stop.is_some() && st.pos.size != 0.0) {
            due |= rare::STOPS;
        }
        if gated
            || c.symbol
                .iter()
                .any(|st| !st.sub[i].is_empty() || !(st.pending.is_empty() && st.held.is_empty()))
        {
            due |= rare::FILLS;
        }
        due
    }

    /// What a bar step has due after its fills and a trade-count step's width (`rare::FILLED`'s bits).
    fn due_after_fills(&self) -> u32 {
        let c = &self.core;
        let mut due = 0;
        if c.decides_in_bar() {
            due |= rare::CLOSE_POINTS;
        }
        if c.combo_rests() {
            due |= rare::COMBOS;
        }
        due
    }

    /// What a bar step has due once its closes are written (`rare::SETTLE`'s bits); `funding`: a held symbol's bar
    /// records a funding rate, or the run asks a source for one.
    fn due_at_settle(&self, funding: bool) -> u32 {
        let c = &self.core;
        let mut due = 0;
        if funding {
            due |= rare::FUNDING;
        }
        if c.settlement_period_ms.is_some_and(|p| p > 0) {
            due |= rare::MARGIN;
        }
        if c.active_mask.is_some() {
            due |= rare::INACTIVE;
        }
        // a margin rule or a maintenance rate (`StrategyEngine::check_liquidation` asks the rest)
        if c.shortfall_cover.is_some() || c.maint_margin != 0.0 {
            due |= rare::LIQUIDATION;
        }
        due
    }

    /// What step `i` has due after the mount budgets, before the strategy's hook (`rare::DECIDE`'s bits).
    fn due_before_decide(&self, i: usize) -> u32 {
        let c = &self.core;
        let mut due = 0;
        if c.latch_tell_pending {
            due |= rare::LATCH_TELL;
        }
        if !c.inputs.names().is_empty() {
            due |= rare::INPUTS_AT_CLOSE;
        }
        if c.symbol.iter().any(|st| !st.emulated.is_empty()) {
            due |= rare::EMULATED;
        }
        if i >= self.warmup && !c.seam_quiet() {
            due |= rare::ORDER_ENDS;
        }
        due
    }

    /// What step `i` has due after the strategy's hook, before its equity point (`rare::AFTER`'s bits).
    fn due_after_decide(&self, i: usize) -> u32 {
        let c = &self.core;
        let warm = i >= self.warmup;
        let mut due = 0;
        if warm && c.decides_in_bar() {
            due |= rare::AFTER_DECIDE;
        }
        if c.after_step != 0 {
            due |= rare::AFTER_STEP;
        }
        due
    }

    /// Step `i`'s work that a plain run never has, at the point of the step `due`'s bits belong to (`rare`): its bars
    /// open at `open`, `gated` is the run's lane. Each phase of the point asks its own test again at its turn, as the
    /// loop did before this function held it (an earlier phase's hook may give a later one work); a phase over the
    /// symbols asks each symbol's.
    ///
    /// ONE function for every such phase, called from every point of the step with the bits the loop found due there:
    /// a value the inliner cannot know, so it weighs the whole function at each call and copies it into none, whatever
    /// the rest of the binary is. Copied into `run_bars`, this work moved how the registers fell on the plain path,
    /// and edits in other crates decided that: +6 to +17 instr/bar on `sim --idle`, +15 a step on the portfolio's,
    /// with no line of this crate touched (plan D's N4′, 2026-12-02); out of it, every build of N4′'s steps read one
    /// count. A constant point instead would let the inliner weigh that point alone, and copy a small one in.
    fn step_rare(&mut self, due: u32, i: usize, open: i64, gated: bool, lanes: &[SymbolLane<'_>]) {
        let warm = i >= self.warmup;
        if due & rare::START != 0 {
            // the margin rule's step start, then the drops pushed since the clock last moved stamped with it
            if self.core.shortfall_cover.is_some() {
                self.core.note_bar_start();
            }
            if self.core.dropped_at.len() != self.core.dropped.len() {
                self.core.stamp_drops();
            }
        }
        if due & rare::OPEN != 0 {
            // The account's trading status as of this bar's OPEN, before its fills: a point the clock
            // passes cancels what the not-active policy cancels before this bar fills it.
            if !self.core.trading_status_due.is_empty() {
                self.advance_trading_status(open);
            }
            // The inputs as of this bar's OPEN for its fills (decision 0271).
            if !self.core.inputs.names().is_empty() {
                self.core.inputs.advance_to(open);
            }
            // ...and the rate of each converted symbol as of this bar's OPEN, for everything the step
            // books, marks and sizes (decision 0243).
            if !self.core.quote_conversion_by_si.is_empty() {
                self.core.advance_quote_rates(open);
            }
            // The scheduled funding due by this bar, FIRST: on the position held at the funding
            // instant, which is the one from before this step's stops and fills, at the venue's mark
            // or else this bar's open (`StrategyEngineConfig::funding_schedule`).
            if !self.core.funding_schedule.is_empty() {
                for (si, lane) in lanes.iter().enumerate() {
                    let b = &lane.bars[i];
                    self.core.charge_funding_schedule(si, b.timestamp, b.open);
                }
            }
            // opt-in binary-resolution settlement, BEFORE stops/fills
            if self.core.resolution.is_some() {
                self.check_resolutions(i);
            }
            // opt-in option-expiry settlement, likewise BEFORE stops/fills
            if self.core.option_specs.is_some() {
                self.check_option_expiries(i);
            }
            // opt-in stale-price freshness bookkeeping, BEFORE the fill phase so a bar that IS a
            // fresh print has age 0 and fills on the spot (see `vike_fills::staleness`)
            if self.core.max_price_staleness_ms.is_some() {
                for (si, lane) in lanes.iter().enumerate() {
                    let b = &lane.bars[i];
                    self.core.note_print_at(
                        si,
                        b.timestamp,
                        vike_fills::staleness::is_fresh_print(b, false),
                    );
                }
            }
            // Protective-stop breach BEFORE this step's fills
            self.check_stops(i, gated, lanes);
            if gated {
                // `InBarRules::fill_at_close`: what the strategy left on the bar before meets that bar's
                // close first, as the bar lane walks it at the head of this step (no-op with the rule off)
                if self.core.in_bar.rules.fill_at_close && i > 0 {
                    // ...and the rebalances' release at that same close, P7b (`release_rebalances`)
                    self.fill_step_gated_at_close(i - 1, &[]);
                }
                self.fill_step_gated(i, &[]);
            } else {
                self.fill_symbols(i);
            }
        }
        if due & rare::FILLED != 0 {
            // the step's close points have passed: only a run under an in-bar rule, or one with an order placed at a
            // bar's close, stages one
            if self.core.decides_in_bar() {
                self.core.close_points_passed();
            }
            // the resting combos, on this step's bars
            if self.core.combo_rests() {
                self.core.note_combo_step(i);
                self.sweep_combos();
            }
        }
        if due & rare::SETTLE != 0 {
            // the engine's own work at the close, judged at the clock (`OrderBrokerSimulator::engine_work`)
            self.core.engine_work = true;
            // the step's funding, found due by the loop as it wrote the closes
            if due & rare::FUNDING != 0 {
                self.charge_bar_funding(i, lanes);
            }
            // Opt-in variation-margin settlement. Placed AFTER the price/funding loop — the mark must be this step's
            // close and the funding charge for the step must already have been taken — and BEFORE
            // close_inactive/liquidation, so a forced close in this same step exits against the freshly settled cost
            // basis.
            if self.core.settlement_period_ms.is_some_and(|p| p > 0) {
                self.core.settle_variation_margin(self.core.now);
            }
            // the removal-day exits, then the margin call (a margin rule or a maintenance rate; each asks the rest)
            if self.core.active_mask.is_some() {
                self.close_inactive(i);
            }
            if self.core.shortfall_cover.is_some() || self.core.maint_margin != 0.0 {
                self.check_liquidation(i);
            }
            self.core.engine_work = false;
        }
        if due & rare::DECIDE != 0 {
            // a mount that latched at this close hears its own status move before it steps, as live tells it
            if std::mem::take(&mut self.core.latch_tell_pending) && !self.core.strategy_stopped {
                let status = self.core.trading_status;
                self.core.deciding = false;
                self.strategy.on_trading_status(&mut self.core, &status);
                self.core.deciding = true;
            }
            // ...and as of its CLOSE for the decision: an input bar closing with this bar is seen.
            if !self.core.inputs.names().is_empty() {
                let close = self.core.inputs.close_of(open);
                self.core.inputs.advance_to(close);
            }
            // The emulated orders' laws on this bar, after its fills and before the strategy's hook.
            self.drive_emulated_bars(i, lanes);
            // Past warmup, the ends of the orders the strategy placed through the order seam, as live sends them.
            if warm && !self.core.seam_quiet() {
                self.deliver_order_ends::<true>();
            }
        }
        if due & rare::AFTER != 0 {
            // each sends a capped decision hook's waiting verbs first, judged at the close they were decided at
            // (`OrderBrokerSimulator::judge_now`), then does the engine's own work (`OrderBrokerSimulator::engine_work`)
            // the in-bar rules on the book the strategy left and the next walk, past warmup
            if warm && self.core.decides_in_bar() {
                self.core.after_decide(i);
            }
            // After the step's hooks, before its equity point, ONE test while neither is armed
            // (`OrderBrokerSimulator::after_step`): the rebalances' release where live's boundary releases
            // (`release_step`), then the closed-trade ledger's marks of this step.
            if self.core.after_step != 0 {
                self.after_step_work(i, open);
            }
        }
    }

    /// Step `i`'s protective stops, BEFORE its fills, in symbol order: each judged by [`Self::check_stop`], which asks
    /// whether a stop is armed on a position held, but a symbol the non-gated lane walks in sub-bars this step, whose
    /// walk judges it. A portfolio's loop is out of line ([`Self::check_portfolio_stops`]); one symbol's stays in.
    ///
    /// `inline(always)`: the `check_stops` frame in `step_rare`, once a bar; out of line F0 detail +18-21 instr/bar.
    #[inline(always)]
    fn check_stops(&mut self, i: usize, gated: bool, lanes: &[SymbolLane<'_>]) {
        if lanes.len() > 1 {
            self.check_portfolio_stops(i, gated, lanes);
        } else {
            self.check_stops_of(i, gated, lanes);
        }
    }

    /// [`Self::check_stops`] over several symbols, out of line: inlined, its loop and `step_rare`'s other per-symbol
    /// loops spilled the engine pointer once an `OrderEvent` lost its drop glue (F0 2026-12-20, counted exactly: +300
    /// instr per step on the 100-symbol portfolio row). One symbol's call stays inlined: out of line it cost the detail
    /// rows 18-21 instr/bar.
    #[inline(never)]
    fn check_portfolio_stops(&mut self, i: usize, gated: bool, lanes: &[SymbolLane<'_>]) {
        self.check_stops_of(i, gated, lanes);
    }

    /// The loop of [`Self::check_stops`].
    ///
    /// `inline(always)`: the loop's frame in one symbol's `check_stops`; out of line F0 detail +18-21 instr/bar.
    #[inline(always)]
    fn check_stops_of(&mut self, i: usize, gated: bool, lanes: &[SymbolLane<'_>]) {
        for (si, lane) in lanes.iter().enumerate() {
            if !gated && !self.core.symbol[si].sub[i].is_empty() {
                continue;
            }
            let b = &lane.bars[i];
            self.check_stop(si, b.open, b.low, b.high, b.timestamp);
        }
    }

    /// Step `i`'s fills on the non-gated lane, in symbol order: a symbol with sub-bars this step walks them, any other
    /// fills what rests or is held ([`Self::fill_pending`], which asks whether anything does).
    fn fill_symbols(&mut self, i: usize) {
        for si in 0..self.core.symbol.len() {
            if self.core.symbol[si].sub[i].is_empty() {
                self.fill_pending(si, i);
            } else {
                self.fill_pending_granular(si, i);
            }
        }
    }

    /// Step `i`'s funding, in symbol order, once every symbol's close is written (a charge reads its own symbol's
    /// close and position alone). Funding rate for this step: the opt-in `funding_source` seam (venue funding
    /// history) — `None` (no source / no venue / no funding event at this ts) charges nothing. See
    /// `StrategyEngineConfig::funding_source`. A symbol on a funding schedule was charged at the top of the step,
    /// and the source is not asked for it. (A bar carried a `funding` rate charged here too until decision 0328.)
    fn charge_bar_funding(&mut self, i: usize, lanes: &[SymbolLane<'_>]) {
        for (si, lane) in lanes.iter().enumerate() {
            let b = &lane.bars[i];
            let (bclose, bts) = (b.close, b.timestamp);
            let funding_rate = if self.core.has_funding_schedule(si) {
                None
            } else {
                self.core.funding_rate_for(si, bts)
            };
            if let Some(funding) = funding_rate
                && self.core.symbol[si].pos.size != 0.0
            {
                let value = self.core.value_of_index(si);
                let fc = value.funding(self.core.symbol[si].pos.size, bclose, funding);
                self.core.cash -= fc;
                self.core.balance -= fc;
                self.core.log_ledger(si, LedgerEventKind::Funding { amount: fc });
                // Observability twin of `Account.funding_paid`: net funding cashflow =
                // Σ(-fc) = Σ MirrorFunding.amount (R4-gated). Does NOT touch cash/equity.
                self.core.funding_paid -= fc;
                if fc != 0.0
                    && let Some(sink) = &mut self.core.mirror_funding
                {
                    sink.push(MirrorFunding {
                        symbol: self.core.symbols[si].clone(),
                        amount: -fc,
                        timestamp: bts,
                    });
                }
            }
        }
    }

    /// Step `i`'s emulated orders' laws on its bars, in symbol order, on each symbol that works one.
    fn drive_emulated_bars(&mut self, i: usize, lanes: &[SymbolLane<'_>]) {
        for (si, lane) in lanes.iter().enumerate() {
            if !self.core.symbol[si].emulated.is_empty() {
                self.core.drive_emulated(si, &OrderEmulationMarketHook::Bar(&lane.bars[i]));
            }
        }
    }
}
