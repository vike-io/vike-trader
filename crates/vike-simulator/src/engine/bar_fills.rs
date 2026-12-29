//! Bar-path fill passes: coarse, granular sub-bar and shared-cash gated.

use std::rc::Rc;

use vike_marketdata::Bar;
use vike_model::{FillMode, OrderKind, OrderResting, RefusalBacktestOrder, Strategy};

use crate::refusals::push_drop;

use super::{OrderBrokerSimulator, OrderGate, RebalancePoint, StrategyEngine, unfilled_limit};

impl<S: Strategy<OrderBrokerSimulator>> StrategyEngine<S> {
    /// Coarse per-symbol fill phase (`_fill_pending`).
    pub(super) fn fill_pending(&mut self, si: usize, current_index: usize) {
        // Most bars have no pending orders. Python `_fill_pending` is a no-op on empty pending
        // (empty loop, reassign empty list), so returning early is behavior-identical — and it
        // skips the per-symbol Bar clone that otherwise runs every single bar. The maker law's
        // quotes rest in `pending` too and take their own pass first; a book of quotes alone ends
        // there, as an empty book does.
        let st = &self.core.symbol[si];
        if st.pending.is_empty() && st.held.is_empty() {
            return;
        }
        self.fill_resting(si, current_index);
    }

    /// [`Self::fill_pending`] of a symbol with an order resting or held. Kept out of the bar loop, which
    /// calls it for every symbol of every step: inlined there, the fill path's bodies cost the loop's every
    /// bar (2026-11-28, the simulator's rise of +70 instr/bar after #3638, which changed none of its code).
    #[inline(never)]
    fn fill_resting(&mut self, si: usize, current_index: usize) {
        let series = Rc::clone(&self.core.bars[si]); // refcount bump, not a Bar/String clone
        let bar = &series[current_index];
        // held orders whose release has come join `pending` first, so this bar is their first event
        self.core.release_held(si, bar.timestamp);
        self.fill_tagged(si, bar);
        if !self.core.rests_beside_quotes(si) {
            return;
        }
        let mut triggered: Vec<(OrderResting, f64)> = Vec::new();
        let mut still: Vec<OrderResting> = Vec::new();
        let pending = std::mem::take(&mut self.core.symbol[si].pending);
        for mut o in pending {
            // a quote (`OrderBrokerSimulatorSymbolState::quotes`) took its own pass above
            if self.core.is_quote(si, o.qid) {
                still.push(o);
                continue;
            }
            // THE gate sequence, shared with every other lane (see `gate_pending`). A deferred /
            // stop-released / untriggered order keeps resting at this bar's own ts.
            match self.gate_pending(si, &mut o, bar) {
                OrderGate::Rest => still.push(o),
                OrderGate::Trigger(fp) => triggered.push((o, fp)),
                OrderGate::End => {}
            }
        }
        self.core.symbol[si].pending = still;
        self.core.open_group_pass(si, &triggered);
        let resolved = self.resolve_triggered(si, triggered, bar);
        for (o, fp) in resolved {
            if o.size <= 1e-12 {
                continue;
            }
            // the book was taken above: what this fill's hook places here first meets the next bar
            // (`OrderBrokerSimulator::seed_trailing`)
            self.dispatch_fill(si, &o, fp, bar.volume, bar.timestamp);
        }
        self.core.close_group_pass();
    }

    /// Granular sub-bar fill phase (`_fill_pending_granular`) — and, since
    /// `crates/vike-backtest/src/run/dispatch.rs`'s `load_profile_detail_bars` gave it a profile
    /// door (`data.detail_interval`), the engine's answer to the ONE thing a coarse bar cannot
    /// say.
    ///
    /// # What this lane resolves that [`Self::fill_pending`] can only guess
    ///
    /// A bar carries open/high/low/close and no PATH, so when a stop and a target both sit inside
    /// it, OHLC cannot say which was touched first. [`Self::fill_pending`] hands the triggered
    /// pair to `vike_fills::resolve_intrabar_fills`, which orders them ADVERSE-FIRST and caps the
    /// total reduction to the position — the pessimistic bound, not the truth — and counts the bar
    /// in `OrderBrokerSimulator::intrabar_both_hit`. This lane instead walks the step's sub-bars IN TIME
    /// ORDER and fills whichever level the finer series actually reaches first, so the sequence is
    /// OBSERVED. It never calls `resolve_intrabar_fills` at all.
    ///
    /// ⚠ **So `intrabar_both_hit` does not increment for a symbol that has a detail series, no
    /// matter how ambiguous its bars were.** Read that counter as "bars whose order the engine had
    /// to guess", never "ambiguous bars": with a detail tape on, a `0` says the guessing stopped,
    /// not that the ambiguity was absent. Comparing the two configurations is a PnL comparison.
    ///
    /// ⚠ **It is a finer PRINT tier, not only a finer FILL tier**, so turning the tape on can move
    /// a run that never had an ambiguous bracket at all: `note_print` is called per sub-bar (the
    /// opt-in staleness discipline therefore measures age against the sub-bar, and a fully-printing
    /// step never defers where a quiet stretch WITHIN a step does), [`Self::check_stop`] is
    /// evaluated once per sub-bar, and the coarse lane's `size <= 1e-12` dust guard is deliberately
    /// absent here — preserved from the frozen engine rather than chosen.
    ///
    /// ⚠ **KNOWN HOLE, stated because a profile key can now reach this lane: the MAKER LAW's pass
    /// is not run here.** [`Self::fill_pending`] calls [`Self::fill_tagged`] before its pending
    /// loop and this function has no equivalent call, so a resting quote (`OrderBrokerSimulatorSymbolState::quotes`:
    /// a plain seam limit under `StrategyEngineConfig::quotes_maker`, an emulated order's child) on a
    /// symbol that HAS a detail tape never fills at all — it is not filled late, it is not filled on
    /// the coarse bar either, because the coarse lane is skipped for that symbol on that step. That
    /// predates the tape (the lane was unreachable from any profile), but the tape is what makes it
    /// reachable. So: `data.detail_interval` is for STOP/TARGET realism on a directional strategy,
    /// and a maker backtest belongs on the tick lane's `exchange.queue_model` (whose
    /// `fill_tagged_queued` is the queue-gated twin of the maker pass). Closing it means giving this
    /// lane a `fill_tagged` call per sub-bar, which is a fill-behaviour change to a frozen path and
    /// needs its own proof.
    ///
    /// **Orders and cancels from `on_fill` take effect here**, because `pending` is written back
    /// before a sub-bar's first fill, as [`Self::fill_pending`] does: an order submitted from
    /// `on_fill` rests from the NEXT sub-bar, and a cancel removes what still rests. An order that
    /// already triggered on the same sub-bar is past a cancel's reach, on this lane as on that one.
    // out of the bar loop, as `fill_resting`: only a symbol with sub-bars at this step comes here
    #[inline(never)]
    pub(super) fn fill_pending_granular(&mut self, si: usize, i: usize) {
        let mut sub_bars: Vec<Bar> = self.core.symbol[si].sub[i].clone();
        // A data-only step's walk holds its own bar, never walked (`OrderBrokerSimulator`'s `data_only`): only a close
        // point `stage_close` put at its head is, and with none the step judges nothing.
        if super::is_data_only(&self.core.data_only, si, i) {
            sub_bars.truncate(usize::from(self.core.is_close_point(si, 0)));
            if sub_bars.is_empty() {
                return;
            }
        }
        for (k, sub) in sub_bars.iter().enumerate() {
            let last_sub = k + 1 == sub_bars.len();
            // the walk's head where `stage_close` put the bar before's close: every fill of it is at that close
            let at_close = self.core.is_close_point(si, k);
            if at_close {
                self.core.fill_mode = FillMode::Close;
            }
            // 0) Wait discipline (opt-in): a sub-bar is a FIRST-CLASS print, not merely intrabar
            // detail of the step's coarse verdict. Granular data is the finest tier available on
            // this lane, so its own volume/quote evidence is the best print evidence there is —
            // and the age below is measured against `sub.ts`, so recording only the coarse ts
            // would make every later sub-bar of a fully-fresh step spuriously stale. No-op unless
            // configured (see `vike_fills::staleness`).
            self.core.note_print(si, sub);
            // 1) protective stop first within this sub-bar (breach cancels the OCO sibling exit)
            self.check_stop(si, sub.open, sub.low, sub.high, sub.timestamp);
            // held orders whose release has come join `pending` at the first sub-bar at or after it
            self.core.release_held(si, sub.timestamp);
            // 2) resting/market orders that trigger on THIS sub-bar, in pending order.
            // NOTE: no dust guard here (unlike the coarse/tick lanes) — preserved from the original.
            let pending = std::mem::take(&mut self.core.symbol[si].pending);
            let mut still: Vec<OrderResting> = Vec::new();
            let mut triggered: Vec<(OrderResting, f64)> = Vec::new();
            for mut o in pending {
                // A closing auction is the coarse bar's close: its LAST sub-bar's, never an
                // earlier one's (`vike_model::order_fill_price_granular`'s rule). An order that does
                // not meet the bar before's close (`InBarRules::fill_at_close`) rests through it. A
                // quote (`OrderBrokerSimulatorSymbolState::quotes`) never fills on this lane: the KNOWN HOLE above.
                if self.core.is_quote(si, o.qid)
                    || (o.kind == OrderKind::AuctionClose && !last_sub)
                    || !self.core.meets_close_point(si, k, &o)
                {
                    still.push(o);
                    continue;
                }
                // THE gate sequence (see `gate_pending`), run at `sub.ts`: the staleness age is
                // measured against the last fresh print, which the `note_print` above may have
                // just set to THIS sub-bar (age 0). A fully-printing granular step therefore
                // never defers; a quiet stretch WITHIN a step does, which is the whole point of
                // having the finer tier. The stop-release arm likewise fills the NEXT sub-bar.
                match self.gate_pending(si, &mut o, sub) {
                    OrderGate::Rest => still.push(o),
                    OrderGate::Trigger(fp) => triggered.push((o, fp)),
                    OrderGate::End => {}
                }
            }
            // Before the first fill: a write-back after it would overwrite what `on_fill` did. The
            // gate reads no position, cash or `pending`, so the fills are the same ones in the same
            // order as when each one was dispatched inside the loop above.
            self.core.symbol[si].pending = still;
            self.core.open_group_pass(si, &triggered);
            self.order_group_entries(&mut triggered, sub);
            // A close point's fills are at the bar before's END, and their hooks hear that time (a fill's hook reads
            // its own, `OrderBroker::now`), as live's close fills: this step's open only on a time series with no gap
            // (a trade-count bar closes at its last trade, decision 0315).
            let open = self.core.now;
            if at_close {
                self.core.now =
                    vike_marketdata::interval::bar_close(sub.timestamp, self.core.inputs.bar_ms());
            }
            for (o, fp) in triggered {
                self.dispatch_fill(si, &o, fp, sub.volume, sub.timestamp);
            }
            self.core.now = open;
            self.core.close_group_pass();
            // opt-in `StrategyEngineConfig::shortfall_cover`: the sub-bar that just filled ended at its close, a margin checkpoint
            if self.core.shortfall_cover.is_some() {
                self.cover_at_node(si, sub.close, sub.timestamp);
            }
            if at_close {
                self.core.fill_mode = FillMode::NextOpen;
            }
        }
        // the walk is over: under `InBarRules::fill_at_close` its close point filled the bar before's orders, and a
        // rebalance whose last working child ended there releases at that close (`release_after_pass`)
        if !self.core.rebalances.is_empty() {
            self.release_after_pass(si);
        }
    }

    /// Shared-cash gated fill phase (`_fill_step_gated`): reductions first, opens by
    /// weight desc, unfundable dropped. That admission is `vike_risk::cash_gate`'s law; this pass
    /// gathers its orders, sizes and prices their fills, and books them.
    ///
    /// **This is the engine's one cross-sectional allocator** — it collects the whole step's
    /// triggered orders across every symbol before admitting any of them, which is what makes a
    /// joint decision possible here and nowhere else. The TIE-BREAK is therefore the decision,
    /// and [`StrategyEngineConfig::decide`] chooses it: trigger order (the frozen answer, which is the
    /// order the symbols were listed) or the cross-section rank (the symbol's own name). See
    /// [`vike_model::run_request::decide::DecideMode`] for why the tie-break is not a detail — no strategy in this tree sets
    /// `weight`, so every order ties and the tie-break decides everything.
    ///
    /// `only` names the orders the pass may fill, every other one resting as it is: a rebalance's release
    /// fills the increases it placed at this point alone ([`Self::release_rebalances`]); empty, every order.
    pub(super) fn fill_step_gated(&mut self, current_index: usize, only: &[u64]) {
        self.fill_step_gated_on(current_index, only, false);
    }

    /// The shared-cash admission phase AT the close of step `i` (`InBarRules::fill_at_close` on this lane): the
    /// orders the strategy left on `i`, every resting one with them, meet each symbol's close as one point
    /// carrying that bar and its volume (its fills `FillMode::Close`, stamped at the bar's end), the point the bar
    /// lane walks at the head of the next step (`OrderBrokerSimulator::stage_close`). Run at the head of step
    /// `i + 1`'s fill phase, as there; the whole pass is followed by the rebalances' release at that same close (P7b,
    /// [`Self::release_rebalances`]).
    pub(super) fn fill_step_gated_at_close(&mut self, i: usize, only: &[u64]) {
        self.fill_step_gated_on(i, only, true);
    }

    /// [`Self::fill_step_gated`] of step `i`: over its own bars, one per symbol, or, `close`, its close points
    /// ([`Self::fill_step_gated_at_close`]); `only` as there. At the close, the release follows at its tail (P7b),
    /// inside this out-of-line pass, and so does the close's clock below.
    ///
    /// The step's bars are made HERE, and the two wrappers above only forward: every caller (the bar loop's
    /// `step_rare`, a release) makes the same one call of this pass whatever the inliner decides elsewhere. With
    /// the bars made in the wrapper, `step_rare` copied the open wrapper in or called it as edits in other crates
    /// moved its weights (plan D's N3′, 2026-12-03: +1 instruction per order on `sim` with no line of this crate
    /// touched).
    fn fill_step_gated_on(&mut self, i: usize, only: &[u64], close: bool) {
        let bars: Vec<Bar> = (0..self.core.symbols.len())
            .map(|si| {
                let bar = &self.core.bars[si][i];
                if close {
                    Bar { open: bar.close, high: bar.close, low: bar.close, ..bar.clone() }
                } else {
                    bar.clone()
                }
            })
            .collect();
        // a close pass's fills are at the close, stamped at the bar's end (`OrderBrokerSimulator::apply_order_fill`)
        if close {
            self.core.fill_mode = FillMode::Close;
        }
        // A close pass's fills, and the release after them, hear the bar's END (a fill's hook reads its own time,
        // `OrderBroker::now`), as live's close fills: the next step's open only on a time series with no gap (a
        // trade-count bar closes at its last trade, decision 0315).
        let open = self.core.now;
        if close && let Some(bar) = bars.first() {
            let bar_ms = self.core.inputs.bar_ms();
            self.core.now = vike_marketdata::interval::bar_close(bar.timestamp, bar_ms);
        }
        let mut opens: Vec<(usize, OrderResting, f64, usize)> = Vec::new();
        let mut frees: Vec<(usize, OrderResting, f64, usize)> = Vec::new();
        let mut seq = 0usize;
        for si in 0..self.core.symbols.len() {
            let bar = bars[si].clone();
            self.core.release_held(si, bar.timestamp);
            let pending = std::mem::take(&mut self.core.symbol[si].pending);
            let mut still: Vec<OrderResting> = Vec::new();
            let mut triggered: Vec<(OrderResting, f64)> = Vec::new();
            for mut o in pending {
                // a quote (`OrderBrokerSimulatorSymbolState::quotes`) never fills on this lane, as the granular lane's;
                // a release's pass leaves every order but its own children where it rests
                if self.core.is_quote(si, o.qid) || (!only.is_empty() && !only.contains(&o.qid)) {
                    still.push(o);
                    continue;
                }
                // THE gate sequence (see `gate_pending`), run BEFORE the cash gate — an order the
                // disciplines deferred, or the emulator released as a stop child, was never
                // triggered, so it must not consume an open slot or cash budget this step.
                match self.gate_pending(si, &mut o, &bar) {
                    OrderGate::Trigger(fp) => triggered.push((o, fp)),
                    OrderGate::Rest => still.push(o),
                    OrderGate::End => {}
                }
            }
            self.core.open_group_pass(si, &triggered);
            self.order_group_entries(&mut triggered, &bar);
            for (o, fp) in triggered {
                let pos = self.core.symbol[si].pos;
                let increasing = vike_risk::cash_gate::is_open(o.reduce_only, o.side, pos.size);
                if increasing && !self.core.is_active_index(si) {
                    continue; // inactive member: dropped before the cash gate
                }
                if increasing {
                    opens.push((si, o, fp, seq));
                } else {
                    frees.push((si, o, fp, seq));
                }
                seq += 1;
            }
            self.core.symbol[si].pending = still;
        }
        // The admission is `vike_risk::cash_gate`'s law (its module doc): the step's rank, the order of both
        // phases and the cash pre-check. The rank is empty under `DecideMode::Sequential`, so neither phase
        // allocates and both keep their frozen collection order.
        let rank: Vec<usize> = if self.core.decide.is_simultaneous() {
            vike_risk::cash_gate::cross_section_rank(self.core.cross_section())
        } else {
            Vec::new()
        };
        // Reductions/closes first: they free cash and are never gated, in the law's order.
        vike_risk::cash_gate::order_releases(&mut frees, &rank, |f| (f.0, f.3));
        for (si, o, fp, _) in frees {
            // an order-list leg its siblings' fills this step cancelled or reduced
            let Some(size) = self.core.group_leg_size(si, &o) else {
                continue;
            };
            let (bar_timestamp, bar_vol) = (bars[si].timestamp, bars[si].volume);
            let size = if o.reduce_only {
                let room = self.core.reduce_only_size(si, o.side, size);
                if room <= 0.0 {
                    continue;
                }
                room
            } else {
                size
            };
            let fill_size = self.volume_clamp(si, &o, size, bar_vol, fp);
            if fill_size > 0.0 {
                let is_maker = o.books_as_maker();
                let bounded = (o.is_limit_bounded(), Some(&o));
                let mut fees = self.core.order_fees_of(o.qid);
                if let Some(mut fill) = self.core.apply_order_fill(
                    si,
                    o.side,
                    fill_size,
                    fp,
                    o.weight,
                    bar_timestamp,
                    is_maker,
                    bounded,
                    &mut fees,
                ) {
                    let qid = self.rest_remainder(si, &o, size - fill_size, Some(fill.price));
                    self.core.note_order_fees(si, qid, fees);
                    // in its mount's book before an OTO child it arms is judged (`dispatch_fill`'s order)
                    self.core.stamp_fill(&o, &mut fill);
                    self.core.attribute_fill(&fill);
                    self.core.resolve_group_fill(si, &o, fill.size, fill.price);
                    self.deliver_fill(fill);
                }
            } else {
                self.rest_remainder(si, &o, size, unfilled_limit(&o, fp));
            }
        }
        // Opens/adds: highest weight first, the tie broken by the rank, which decides who gets the last of the
        // shared cash and the last open slot (the law's "The tie-break IS the decision").
        vike_risk::cash_gate::order_opens(&mut opens, &rank, |o| (o.1.weight, o.0, o.3));
        for (si, o, fp, _) in opens {
            // an order-list leg its siblings' fills this step cancelled or reduced
            let Some(size) = self.core.group_leg_size(si, &o) else {
                continue;
            };
            let o = OrderResting { size, ..o };
            let flat = self.core.symbol[si].pos.size == 0.0;
            // the cap that fired names the drop: the open cap first, then the long one, then the short one
            let cap = if !flat {
                None
            } else if self.core.at_open_cap() {
                Some(RefusalBacktestOrder::GateOpenCap { kind: o.kind })
            } else if o.side > 0 && self.core.at_long_cap() {
                Some(RefusalBacktestOrder::GateLongCap { kind: o.kind })
            } else if o.side < 0 && self.core.at_short_cap() {
                Some(RefusalBacktestOrder::GateShortCap { kind: o.kind })
            } else {
                None
            };
            if let Some(why) = cap {
                push_drop(&mut self.core.dropped, &self.core.symbols[si], &why, o.size, o.weight);
                continue;
            }
            let (bar_timestamp, bar_vol) = (bars[si].timestamp, bars[si].volume);
            let fill_size = self.volume_clamp(si, &o, o.size, bar_vol, fp);
            if fill_size <= 0.0 {
                self.rest_remainder(si, &o, o.size, unfilled_limit(&o, fp));
                continue;
            }
            // Maker/taker classification is hoisted ABOVE the cash pre-check because
            // `slippage_for` needs it: the impact addend is taker-only, so the gate must ask the
            // same question `apply_fill` will. Same rule as `dispatch_fill` — by ORDER KIND, not
            // by crossing aggressiveness.
            let is_maker = o.books_as_maker();
            let (bounded, bound_by) = (o.is_limit_bounded(), Some(&o));
            // Pre-check only: the cash gate reads `OrderBrokerSimulator::fill_terms`, what `apply_fill` is
            // about to book, so it charges the SAME price, size and fee. Otherwise an impact-priced
            // fill, a fill the grid rounds up or a fee schedule could pass and overdraw. Same
            // expressions in the same order with no impact model, no grid and no schedule.
            // `.0` — the skip flag is deliberately DROPPED here. This is the cash pre-check, which
            // prices the same fill `apply_fill` will price again; counting in both would double
            // every entry, exactly as `OrderBrokerSimulator::slippage_saturations`' doc records for its twin.
            let core = &self.core;
            let slip =
                core.slippage_for(si, o.side, fill_size, fp, bar_timestamp, is_maker, bound_by).0;
            let mut fees = self.core.order_fees_of(o.qid);
            let t = self.core.fill_terms(
                si,
                o.side,
                fill_size,
                fp,
                slip,
                bar_timestamp,
                is_maker,
                bounded,
                fees,
            );
            // The ledger's own cash leg (`fold_fill`'s): the signed notional, a coin leg on inverse.
            let leg = self.core.value_of_index(si).cash_leg(o.side as f64 * t.size, t.price);
            // A fill the grid refuses moves no cash: `apply_fill` below drops it in its own words.
            // what one lot of the fill costs, the step of the cash's float dust (`vike_model::cap_on_step`)
            let lot_cost = self.core.gate_grid(si).and_then(|g| g.lot_size).map_or(0.0, |lot| {
                self.core.value_of_index(si).cash_leg(lot, t.price).abs() + t.fee * (lot / t.size)
            });
            let seed = self.core.seed;
            if vike_risk::cash_gate::cash_refuses(
                self.core.cash,
                t.size,
                leg,
                t.fee,
                seed,
                lot_cost,
            ) {
                let why = RefusalBacktestOrder::GateCash { kind: o.kind };
                push_drop(
                    &mut self.core.dropped,
                    &self.core.symbols[si],
                    &why,
                    fill_size,
                    o.weight,
                );
                continue;
            }
            if let Some(mut fill) = self.core.apply_order_fill(
                si,
                o.side,
                fill_size,
                fp,
                o.weight,
                bar_timestamp,
                is_maker,
                (bounded, bound_by),
                &mut fees,
            ) {
                if o.stop.is_some() && self.core.symbol[si].pos.size != 0.0 {
                    self.core.symbol[si].stop = o.stop;
                }
                let qid = self.rest_remainder(si, &o, o.size - fill_size, Some(fill.price));
                self.core.note_order_fees(si, qid, fees);
                // in its mount's book before an OTO child it arms is judged (`dispatch_fill`'s order)
                self.core.stamp_fill(&o, &mut fill);
                self.core.attribute_fill(&fill);
                self.core.resolve_group_fill(si, &o, fill.size, fill.price);
                self.deliver_fill(fill);
            }
        }
        self.core.close_group_pass();
        // P7b: the close pass's fills done, the rebalances' release at that same close (no-op while none works)
        if close && only.is_empty() && !self.core.rebalances.is_empty() {
            self.release_rebalances(RebalancePoint::CloseOf(i), true);
        }
        if close {
            self.core.now = open;
            self.core.fill_mode = FillMode::NextOpen;
        }
    }

    /// What the bar loop does after step `i`'s hooks and before its equity point, once its one test of
    /// `OrderBrokerSimulator::after_step` found work: the rebalances' release ([`Self::release_step`]), then the
    /// closed-trade ledger's marks of this step (which fold that release's fills). A capped hook's lists and modifies
    /// still waiting are sent first ([`Self::after_step_rare`]).
    #[inline]
    pub(super) fn after_step_work(&mut self, i: usize, ts: i64) {
        let rare = OrderBrokerSimulator::AFTER_STEP_REBALANCE
            | OrderBrokerSimulator::AFTER_STEP_HOOK_VERBS
            | OrderBrokerSimulator::AFTER_STEP_LATCH;
        if self.core.after_step & rare != 0 {
            self.after_step_rare();
        }
        self.core.mark_closed_trades(i, ts);
    }

    /// [`Self::after_step_work`]'s rare half, out of line so the bar loop's step tests as before: a capped hook's
    /// lists and modifies at its end, in the live core's order (`OrderBrokerSimulator::hook_verbs`; an in-bar run sent
    /// them before its rules, `OrderBrokerSimulator::after_decide`), then the rebalances' release, then the keys of the
    /// orders a mount's latch cancelled this step ([`OrderBrokerSimulator::retire_latch_keys`]).
    #[cold]
    #[inline(never)]
    fn after_step_rare(&mut self) {
        if self.core.after_step & OrderBrokerSimulator::AFTER_STEP_HOOK_VERBS != 0 {
            self.core.drain_hook_verbs();
        }
        // the release is the engine's own work, judged at the clock (`OrderBrokerSimulator::engine_work`)
        if self.core.after_step & OrderBrokerSimulator::AFTER_STEP_REBALANCE != 0 {
            self.core.engine_work = true;
            self.release_step();
            self.core.engine_work = false;
        }
        if self.core.after_step & OrderBrokerSimulator::AFTER_STEP_LATCH != 0 {
            self.core.retire_latch_keys();
        }
    }

    /// THE RELEASE POINT of the rebalances in flight on the bar lane: after the step's strategy hooks (its `on_bar`
    /// fan-out and `after_decide`) and before its equity point, where the live core's boundary
    /// releases after the moment's strategy step (`crates/vike-simulator/src/engine/sim_broker/rebalance.rs`'s
    /// module doc). Every law is driven at THIS bar's fill point, its open (`fill_at_open` live), or its close under
    /// `InBarRules::fill_at_close`, so its increases fill after every fill of that point and a hook of this step
    /// read the book before them, as a live hook does.
    #[cold]
    #[inline(never)]
    pub(super) fn release_step(&mut self) {
        let (i, gated) =
            (self.core.step, self.core.cash_gate || self.core.decide.is_simultaneous());
        let point = if self.core.in_bar.rules.fill_at_close {
            RebalancePoint::CloseOf(i)
        } else {
            RebalancePoint::Open { step: i, walk: !gated }
        };
        self.release_rebalances(point, gated);
    }

    /// P7b on the per-symbol lane under `InBarRules::fill_at_close`, at the end of `symbols[si]`'s walk, whose close
    /// point filled the bar before's orders: the release runs at that close once no working child of any
    /// rebalance rests on a later symbol, so on the HIGHEST-index leg's walk, every leg's close fill done, before
    /// the step's hooks, as the core releases right after its moment's close fills.
    #[cold]
    #[inline(never)]
    fn release_after_pass(&mut self, si: usize) {
        let i = self.core.step;
        if self.core.in_bar.rules.fill_at_close
            && i > 0
            && !self.core.rebalance_child_rests_after(si)
        {
            self.release_rebalances(RebalancePoint::CloseOf(i - 1), false);
        }
    }

    /// THE RELEASE: each law driven at `point` (`OrderBrokerSimulator::drive_rebalances`), the increases a release
    /// placed filled at that same point through this lane's own pass ([`Self::fill_released`]), and a law whose
    /// children all ended files its end. Reached from [`Self::release_step`] and the close passes' tails alone,
    /// never from the bar loop, and cold: a run that rebalances reaches it a few times.
    #[cold]
    #[inline(never)]
    fn release_rebalances(&mut self, point: RebalancePoint, gated: bool) {
        let mut placed = self.core.drive_rebalances(point);
        // shortcut: two rounds; a third release in one pass (a rebalance a fill of this pass sent from its
        // `on_fill`, released by its own fills) rests to the next event
        for _ in 0..2 {
            if placed.is_empty() {
                return;
            }
            self.fill_released(&placed, point, gated);
            placed = self.core.drive_rebalances(point);
        }
    }

    /// The fills of the children a release `placed` at `point`, through the lane's own law: the shared-cash
    /// allocator over them alone (its admission order, caps and cash pre-check), else each child in the order
    /// it was sent through the gate sequence and `Self::dispatch_fill` at the point's event, as the per-symbol
    /// lanes fill a market order. Every other order rests as it is, so a hook a fill calls finds the book whole.
    /// A release at a bar's close fills at that close: made at a close and stamped at the bar's end, as the close
    /// pass's own fills are (the shared-cash lane's pass states it itself).
    fn fill_released(&mut self, placed: &[(usize, u64)], point: RebalancePoint, gated: bool) {
        if gated {
            let only: Vec<u64> = placed.iter().map(|&(_, qid)| qid).collect();
            match point {
                RebalancePoint::CloseOf(j) => self.fill_step_gated_at_close(j, &only),
                RebalancePoint::Open { step, .. } => self.fill_step_gated(step, &only),
                RebalancePoint::Close => {}
            }
            return;
        }
        let at_close = matches!(point, RebalancePoint::CloseOf(_));
        if at_close {
            self.core.fill_mode = FillMode::Close;
        }
        for &(si, qid) in placed {
            let Some(k) = self.core.symbol[si].pending.iter().position(|o| o.qid == qid) else {
                continue;
            };
            let Some(event) = self.core.rebalance_event(si, point) else { continue };
            let mut o = self.core.symbol[si].pending.remove(k);
            match self.gate_pending(si, &mut o, &event) {
                OrderGate::Rest => self.core.symbol[si].pending.insert(k, o),
                OrderGate::Trigger(fp) => {
                    self.dispatch_fill(si, &o, fp, event.volume, event.timestamp);
                }
                OrderGate::End => {}
            }
        }
        if at_close {
            self.core.fill_mode = FillMode::NextOpen;
        }
    }
}
