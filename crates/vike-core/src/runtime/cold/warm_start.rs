//! COLD: a live mount's WARM START (decision 0195's items 8 to 11, the owner's MOM-5 «yes» of 2026-12-29). When a live
//! mount first starts, the core steps the closed bars its own series already holds through the strategy's bar hook, each
//! lent its history up to that bar, its time and its index, its inputs as of its close (`lend_step_extras`: no input
//! bar that closed after it) and, for a strategy that hears bar steps, its step after it (`on_bar_step`), from the bar
//! `warmup()` admits: a backtest whose window starts at the series' first bar, every order refused until the mount.
//! Each order a warm bar or its step places is refused before it
//! reaches an engine and heard `Denied` with the denial `warming-up` (`vike_model::RefusalOrderDenial::WarmingUp`);
//! every other verb is dropped. Nothing is journaled, snapped, noted or published: one `WARM START` line a mount says
//! what was stepped.
//!
//! **Once a mount** ([`CoreCold::mount_warm_due`], set only by the live doors: `spawn.rs`'s boot slots and
//! `mount_runtime.rs`'s `install_mount`; a history core sets none, so a backtest never warms and pays one bit): at the
//! mount's first start when its series holds closed bars (`mount_policy.rs`'s `start_mount`), else at the first seed of
//! its series after that start (`dispatch`'s `Ingest::BarSeed` arm, `count_bar_seed`), else at the intake of its
//! series' first live bar (`moment_intake_work`), which steps what the series holds then, possibly nothing. A seed after
//! that steps nothing: the strategy lived those bars live.
//!
//! **Not warmed, and said so** (`WARM START skipped`): a mount holding a resting order of its own (decision 0195's item
//! 11: a warm bar's cancel or move of a REAL order could not be refused in a way the strategy hears); a declared mount
//! (its legs' histories are lent whole and their prices answered from the engines now, `StepLegQuotes`: no as-of cut of
//! either exists, so a warm bar would read its legs' future); and a sandboxed strategy that hears bar steps (its child's
//! `Hook::BarStep` has no warm twin on the pipe, so its step's orders would come back as real ones).
//!
//! **A sandboxed mount** is warmed through its proxy, which reads `LiveBroker::warming_up` and queues each warm bar as
//! `Hook::BarWarm` (`vike_tradehub_core`'s `remote_strategy`): its child hears each order the bar places `Denied` the
//! same way, over [`WARM_DENIAL_ROUNDS`], and its host applies none of them. The fold buffers nothing for it here.

use super::*;
use crate::runtime::strategy_drive::StepEquity;

/// The most closed bars a warm start steps, the newest: the largest venue seed, and under a sandboxed child's queue.
pub(crate) const WARM_START_BARS: usize = 1000;
/// The rounds of `Denied` a warm bar's orders are heard through: an `on_order_event` that places again is refused
/// again, and what the last round's hooks place is dropped with one WARN. Public: a sandboxed child runs the same rounds
/// (`vike_tradehub_core`'s `serve`), so the two halves count them alike.
pub const WARM_DENIAL_ROUNDS: usize = 3;

impl<C: ExecutionClient> CoreThread<C> {
    /// The boot's live mounts wait for their warm start: every slot the assembly filled (`spawn.rs`'s
    /// `spawn_core_recording`; the refold's replay core runs no strategy and waits for none), the moment intake told
    /// there is work.
    ///
    /// How often: once per live core started.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn warm_due_at_boot(&mut self) {
        let slots: Vec<usize> =
            (0..self.hot.mounts.len()).filter(|&s| self.hot.mounts[s].is_some()).collect();
        self.cold.mount_warm_due.with(&mut self.rare, |due| *due = slots);
        if self.rare & RARE_MOUNT_WARM_DUE != 0 {
            self.rare |= RARE_INTAKE_WORK;
        }
    }

    /// [`Self::warm_mount`] at mount `slot`'s first start (`start_mount`, after its `on_start`), when it waits for its
    /// warm start and its series holds closed bars: its status told first (decision 0305: start, status, hook), then the
    /// warm bars, then the tell asked again, so the lane that started the mount reads a start as it did (the tick lane's
    /// test of a mount deaf to ticks).
    ///
    /// How often: once per start of a live mount whose warm start is due (its first; a resume's finds none due);
    /// never on a history core.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn warm_mount_at_start(&mut self, slot: usize, now: i64) {
        let seeded =
            self.mount_series_id(slot).is_some_and(|id| self.hot.bars[id].closed.last().is_some());
        if !seeded || !self.cold.mount_warm_due.contains(&slot) {
            return;
        }
        self.tell_status_now(now);
        self.warm_mount(slot);
        self.rare |= RARE_STATUS_TELL;
    }

    /// The warm start of each started live mount on series `id` still waiting for one ([`Self::warm_mount`]): at a
    /// seed of the series (`dispatch`'s `Ingest::BarSeed` arm, `count_bar_seed`) and at the intake of its live bar
    /// (`moment_intake_work`). A mount not started yet warms at its start (`start_mount`), a stopped one at its resume.
    ///
    /// How often: once per seed reaching a live core with a warm start due (a subscribe, a reconnect), and once per
    /// moment's intake there until each waiting mount met its first bar; never on a history core.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn warm_series_hearers(&mut self, id: usize) {
        let slots: Vec<usize> = (self.cold.mount_warm_due.iter().copied())
            .filter(|&slot| {
                self.mount_series_id(slot) == Some(id)
                    && self.hot.mount_policy.get(slot).is_some_and(|p| p.started && !p.stopped)
            })
            .collect();
        for slot in slots {
            self.warm_mount(slot);
        }
    }

    /// **Mount `slot`'s WARM START** (decision 0195's item 8): its wait left first, so nothing it runs asks again;
    /// then, unless it is skipped (the module doc; one `WARM START skipped` line), the newest [`WARM_START_BARS`] closed
    /// bars of its own series stepped through its bar hook ([`Self::step_mount_warm`]) from the one its warmup admits,
    /// each bar's orders refused ([`Self::deny_warm_orders`]), its id counter taken back (decision 0313: the ids are
    /// spent), and one `WARM START` line. A stopped mount keeps its wait: its resume starts it, warm.
    ///
    /// How often: once per live mount (its first start, its series' first seed after it, or its first live bar's
    /// intake); never on a history core.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn warm_mount(&mut self, slot: usize) {
        if self.mount_is_stopped(slot) {
            return;
        }
        self.cold.mount_warm_due.with(&mut self.rare, |due| due.retain(|&s| s != slot));
        let Some(sandboxed) = (self.hot.mounts.get(slot).and_then(Option::as_ref))
            .map(|mount| mount.strategy.mint_gate().is_some())
        else {
            return;
        };
        // a sandboxed mount is warmed too: its proxy queues each warm bar as one its child refuses the orders of
        // (`vike_tradehub_core`'s `Hook::BarWarm`, read off `LiveBroker::warming_up`)
        let (reads, steps) = (self.slot_reads_inputs(slot), self.step_plan(slot).bar_step);
        let skipped = if !self.hot.mount_symbols[slot].is_empty() {
            Some("declared")
        } else if sandboxed && steps {
            Some("bar-steps")
        } else if self.mount_holds_resting(slot) {
            Some("resting-order")
        } else {
            None
        };
        let mount = self.hot.mount_ids.slot_name(slot);
        if let Some(reason) = skipped {
            tracing::info!(target: "vike_core::core", mount = %mount, reason = %reason, "WARM START skipped");
            return;
        }
        self.ready_mount_broker(slot);
        if self.hot.mount_brokers[slot].as_ref().is_some_and(|mb| mb.warmup.is_none()) {
            self.ask_warmup(slot);
        }
        let Some(series) = self.mount_series_id(slot).map(|id| &self.hot.bars[id]) else {
            tracing::info!(target: "vike_core::core", mount = %mount, bars = 0, "WARM START");
            return;
        };
        let (source, symbol) = (series.closed.published(), series.key.symbol);
        let warmup = self.hot.mount_brokers[slot].as_ref().and_then(|mb| mb.warmup).unwrap_or(0);
        let first = source.len().saturating_sub(WARM_START_BARS).max(warmup);
        let error =
            vike_errors::NestedError::new(vike_model::RefusalOrderDenial::WarmingUp.error_code());
        let mut history = BarHistory::over(Arc::clone(&source));
        let (mut stepped, mut refused, mut dropped) = (0usize, 0usize, 0usize);
        for (k, bar) in source.iter().enumerate() {
            history.advance();
            if k < first {
                continue;
            }
            // stamped with its series' symbol, as a live bar is at its intake (`moment_intake`)
            let mut bar = bar.clone();
            if bar.symbol.is_none() {
                bar.symbol = Some(symbol);
            }
            if reads {
                self.lend_step_extras(slot, false, bar.timestamp, true);
            }
            let Some(lent) = self.hot.mount_brokers[slot].as_ref().map(|mb| mb.broker.ids) else {
                break;
            };
            let Some(quiet) = self.step_mount_warm(slot, &bar, symbol, &history) else { break };
            stepped += 1;
            if !quiet {
                let (r, d) = self.deny_warm_orders(slot, lent, (symbol, &history), error);
                (refused, dropped) = (refused + r, dropped + d);
            }
            // its step, after the bar's orders were heard, as `deliver_bar_step` follows a live bar's drain
            if steps
                && let Some(lent) = self.hot.mount_brokers[slot].as_ref().map(|mb| mb.broker.ids)
            {
                let bars = [Some(&bar)];
                let step = vike_model::BarStep {
                    timestamp: bar.timestamp,
                    bars: &bars,
                    joined: &[],
                    left: &[],
                };
                self.hook_mount_warm(slot, (symbol, &history), |mount, b| {
                    mount.strategy.on_bar_step(b, &step);
                });
                let (r, d) = self.deny_warm_orders(slot, lent, (symbol, &history), error);
                (refused, dropped) = (refused + r, dropped + d);
            }
        }
        if let Some(mb) = self.hot.mount_brokers[slot].as_deref_mut() {
            // a step's inputs are its own: a live hook lends its own, as a drain's park leaves none
            mb.broker.inputs = None;
        }
        if let Some(ids) = self.hot.mount_brokers[slot].as_ref().map(|mb| mb.broker.ids) {
            self.take_back_order_ids(slot, ids, true);
        }
        // the opens of the first and the last bar stepped (`0` when none was)
        let (from_ms, to_ms) = match (source.get(first), source.last()) {
            (Some(from), Some(to)) => (from.timestamp, to.timestamp),
            _ => (0, 0),
        };
        tracing::info!(
            target: "vike_core::core",
            mount = %mount,
            bars = stepped,
            from_ms,
            to_ms,
            refused,
            dropped,
            "WARM START"
        );
    }

    /// One WARM bar of mount `slot`: the bar step's one text (`bar_step_call!`) on the lane `StepLane::BarWarm` over
    /// `bar`, its series' `symbol` and `history` (the series' closed bars through `bar`), the equity valued when the
    /// strategy asks at the mount's own engine (`StepEquity`); never drained. `None` when the slot holds no mount or no
    /// broker, else whether the step was quiet.
    ///
    /// How often: once per warm bar of a live mount (at most [`WARM_START_BARS`] a mount, once); never on a history
    /// core.
    #[cold]
    #[inline(never)]
    fn step_mount_warm(
        &mut self,
        slot: usize,
        bar: &Bar,
        symbol: vike_marketdata::Symbol,
        history: &BarHistory,
    ) -> Option<bool> {
        let meidx = self.mount_engine(slot);
        let CoreThread {
            hot:
                CoreHot {
                    mounts, mount_brokers, mount_attribution, engine, extra_engines, config, ..
                },
            cold,
            ..
        } = &mut *self;
        let primary = &*engine;
        let (engine, seed) = if meidx == 0 {
            (primary, config.seed_cash)
        } else {
            let (seed, engine) = &extra_engines[meidx - 1];
            (engine, *seed)
        };
        let equity = StepEquity::of(engine, seed, &config.price_config);
        crate::runtime::hot::strategy_drive::bar_step_call!(
            &mut mounts[slot],
            &mut mount_brokers[slot],
            engine,
            cold,
            slot,
            None::<f64>,
            bar,
            symbol,
            history,
            crate::runtime::broker::slot::StepLane::BarWarm(&equity),
            None::<usize>,
            &*mount_attribution
        )
    }

    /// What a WARM bar of mount `slot` buffered, refused before any engine (decision 0195's item 9): each id a placing
    /// verb minted for an order (`place`, `deny`, a list's legs) heard `Denied` with the denial `warming-up` and
    /// `error`, on the same broker and lane, by a strategy that hears its orders' ends ([`Self::hear_warm_denials`]); the
    /// rounds again while those hooks place, at most [`WARM_DENIAL_ROUNDS`], what the last leaves dropped with one WARN.
    /// Every buffer is emptied after each round (`LiveBrokerState::clear_buffers`: a rebalance, a cancel, a modify, a
    /// forecast go with it), so nothing reaches an engine, a paper book, the journal or the ring. `lent` is the id
    /// counter the bar's step was lent: a debug build asserts each id minted since was read. `(refused, dropped)`.
    ///
    /// How often: once per warm bar whose hook buffered something (at most [`WARM_START_BARS`] a mount, once); never on
    /// a history core.
    #[cold]
    #[inline(never)]
    fn deny_warm_orders(
        &mut self,
        slot: usize,
        mut lent: vike_model::OrderStrategyIds,
        step: (vike_marketdata::Symbol, &BarHistory),
        error: vike_errors::NestedError,
    ) -> (usize, usize) {
        let hears = self.step_plan(slot).order_ends;
        let (mut refused, mut dropped) = (0, 0);
        for round in 0..=WARM_DENIAL_ROUNDS {
            let Some(mb) = self.hot.mount_brokers.get_mut(slot).and_then(Option::as_deref_mut)
            else {
                break;
            };
            let b = &mut *mb.broker;
            let (mut ids, mut rebalances) = (Vec::new(), 0u64);
            for submit in &b.submissions {
                match (submit.id, &submit.rebalance) {
                    (Some(_), Some(_)) => rebalances += 1,
                    (Some(id), None) => ids.push(id),
                    (None, _) => {}
                }
            }
            for list in &b.order_lists {
                ids.extend(list.ids.iter().copied());
            }
            let minted = |c: vike_model::OrderStrategyIds| c.last().map_or(0, |id| id.get());
            debug_assert_eq!(
                minted(b.ids) - minted(lent),
                ids.len() as u64 + rebalances,
                "a warm bar's placing verb was neither heard refused nor dropped"
            );
            lent = b.ids;
            b.clear_buffers();
            if ids.is_empty() {
                break;
            }
            if round == WARM_DENIAL_ROUNDS {
                dropped = ids.len();
                tracing::warn!(
                    target: "vike_core::core",
                    mount = self.hot.mount_ids.slot_name(slot),
                    dropped,
                    "WARM START: orders placed past the last round of denials are dropped unheard"
                );
                break;
            }
            refused += ids.len();
            if !hears {
                break;
            }
            self.hear_warm_denials(slot, &ids, step, error);
        }
        (refused, dropped)
    }

    /// Mount `slot` hears each of `ids` `Denied` with the denial `warming-up` and `error` (`on_order_event`), each on
    /// its own hook of the warm bar `step` ([`Self::hook_mount_warm`]); what those hooks buffer stays for
    /// [`Self::deny_warm_orders`]' next round.
    ///
    /// How often: once per round of a warm bar whose hook placed an order, for a strategy that hears its orders' ends;
    /// never on a history core.
    #[cold]
    #[inline(never)]
    fn hear_warm_denials(
        &mut self,
        slot: usize,
        ids: &[vike_model::OrderStrategyId],
        step: (vike_marketdata::Symbol, &BarHistory),
        error: vike_errors::NestedError,
    ) {
        for &id in ids {
            let event = vike_model::OrderEvent {
                order_strategy_id: Some(id),
                rebalance_strategy_id: None,
                kind: vike_model::OrderEventKind::Denied {
                    error,
                    denial: vike_model::RefusalOrderDenial::WarmingUp,
                },
            };
            self.hook_mount_warm(slot, step, |mount, b| mount.strategy.on_order_event(b, &event));
        }
    }

    /// One hook of mount `slot` on its slot's broker as its warm bar left it (`step`: its series' symbol and its
    /// history through the bar), on the lane `StepLane::BarWarm`, the equity valued when the strategy asks, under the
    /// slot's hold (an unwind out of `hook` empties the slot, as a bar step's does); never drained.
    ///
    /// How often: once per `Denied` a warm bar's order is heard ([`Self::hear_warm_denials`]) and once per warm bar
    /// of a strategy that hears bar steps; never on a history core.
    #[cold]
    #[inline(never)]
    fn hook_mount_warm(
        &mut self,
        slot: usize,
        (symbol, history): (vike_marketdata::Symbol, &BarHistory),
        hook: impl FnOnce(&mut Mount, &mut LiveBroker),
    ) {
        let meidx = self.mount_engine(slot);
        let CoreThread {
            hot:
                CoreHot {
                    mounts, mount_brokers, mount_attribution, engine, extra_engines, config, ..
                },
            ..
        } = &mut *self;
        let primary = &*engine;
        let (engine, seed) = if meidx == 0 {
            (primary, config.seed_cash)
        } else {
            let (seed, engine) = &extra_engines[meidx - 1];
            (engine, *seed)
        };
        let equity = StepEquity::of(engine, seed, &config.price_config);
        let hold = crate::runtime::broker::slot::SlotHold {
            mount: &mut mounts[slot],
            broker: &mut mount_brokers[slot],
        };
        if let (Some(mount), Some(mb)) = (hold.mount.as_deref_mut(), hold.broker.as_deref_mut()) {
            let reads = crate::runtime::broker::slot::StepReads {
                account: &engine.account,
                limits: &engine.gate.limits,
                symbol,
                ledgers: &*mount_attribution,
                lane: crate::runtime::broker::slot::StepLane::BarWarm(&equity),
                history: Some(history),
            };
            hook(mount, &mut LiveBroker::stepping(&mut mb.broker, reads));
        }
        // the strategy returned: the slot keeps its mount and its broker
        std::mem::forget(hold);
    }
}
