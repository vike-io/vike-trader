//! HOT: runs on every message and step of a backtest, and of a live core (`fold_guarded`, `boundary_with`).
//! The core's per-message guard (`handle`) and the work it does between batches (`boundary_with`), which the history
//! stepper (`crate::history`) runs as the live loop does. `boundary` is the live loop's door to it, kept beside it:
//! it is `inline(always)`, a mark `runtime/cold.rs` denies. The live drain loop itself (`CoreThread::run`), its start
//! and end, the guard of the boundary's work, a guard's panic arm, the block for the orders the core works and the
//! idle waits: `crates/vike-core/src/runtime/cold/run_loop.rs`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// **THE BOUNDARY**: the work after a drained batch ([`Self::run`]) or after one instant of history
    /// (`crate::history::CoreStepper::boundary`). Each block of [`Self::boundary_with`] runs under the panic policy on
    /// its own (`run_guarded`), behind the read that gates it, so a block with nothing to do costs only that read.
    /// `inline(always)`: `run` keeps the boundary's code in line.
    ///
    /// How often: once per drained batch of a live core ([`Self::run`]); a history core calls [`Self::boundary_with`].
    #[inline(always)]
    pub(crate) fn boundary(&mut self) {
        self.boundary_with(true);
    }

    /// [`Self::boundary`], with `live` `false` for a history core (`crate::history::CoreStepper::boundary`): its
    /// `CoreStepper::new` refuses the equity sampler, the state save and the readiness gate, and it writes no journal,
    /// so those five blocks are not read. One body for both: a block added here reaches a backtest too, and a live core
    /// (`live` `true`, folded away at the inline) reads every gate, including a config a test turns on after
    /// construction. A debug build checks that a history core really armed none of the five.
    ///
    /// `inline(always)`: asked after every instant, its `live` folded away; F0 2026-12-08, unmarked with
    /// `next_deadline`: core-msg +28/bar, tick-core-msg +24/quote.
    ///
    /// How often: once per drained batch of a live core; on a history run after each step that did not stay plain and
    /// at each deadline between two steps (`crate::history::CoreStepper::boundary`), never after a plain step.
    #[inline(always)]
    pub(crate) fn boundary_with(&mut self, live: bool) {
        debug_assert!(
            live || (self.hot.config.equity_sample.is_none()
                && self.hot.config.state_save.is_none()
                && !self.hot.config.readiness_gate
                && self.rare & (RARE_JOURNAL | RARE_JOURNAL_FENCE_HALT) == 0
                && !self.hot.journal_refused.load(Ordering::Relaxed)),
            "a history boundary skips only the blocks its core cannot arm"
        );
        // EQUITY SAMPLER: arm or disarm its timer here, before the wheel advances below, so an interval armed this pass
        // (a position the batch just opened) is seen by `drive_due_timers` at once. Off (the default): one
        // `Option::is_some()` read, nothing armed, the wheel never touched.
        if live && self.hot.config.equity_sample.is_some() {
            let now = self.hot.config.clock.now_ms();
            self.run_guarded(|core| core.maintain_equity_timer(now));
        }
        // PERIODIC STATE SAVE: arm or disarm its timer here, as the equity sampler above, so a mount added this pass is
        // seen by `drive_due_timers` at once. Off (the default): one `Option::is_some()` read. `state_dir` is checked
        // inside `maintain_state_save_timer`, not here, so each gate reads at its own call site.
        if live && self.hot.config.state_save.is_some() {
            let now = self.hot.config.clock.now_ms();
            self.run_guarded(|core| core.maintain_state_save_timer(now));
        }
        // READINESS GATE: probe the mounts still Pending. No timer: unlike the two blocks above it has no cadence, it
        // re-checks the board at every boundary pass while a mount is Pending, and `maintain_mount_readiness` returns
        // at its first check once none is. Off (the default): one `bool` read, no clock read, no scan.
        if live && self.hot.config.readiness_gate {
            let now = self.hot.config.clock.now_ms();
            self.run_guarded(|core| core.maintain_mount_readiness(now));
        }
        // Every block below runs behind a bit of the word (`RARE_BOUNDARY`) or the journal fence's refusal, and a block
        // that does not run sets none: ONE test of the word on a pass that owes none of them.
        if self.rare & RARE_BOUNDARY == 0
            && !(live && self.hot.journal_refused.load(Ordering::Relaxed))
        {
            #[cfg(debug_assertions)]
            self.debug_assert_status_fresh();
            return;
        }
        // DEADLINE TIMER WHEEL: advanced ONCE here, after the whole batch folded, NEVER per message (the p99<10µs fold
        // is untouched). One test of the word (`RARE_TIMERS`) while no timer is armed (the default: an empty wheel).
        // When armed, this is where the timers fire (the stuck-order sweep, the equity sampler and the periodic
        // strategy-state save among them), on the injected clock, not on the `Ingest::Watchdog` message (only a waker;
        // see its dispatch arm). The OS waker thread wakes the core at least once per tick, so an idle core still
        // reaches this boundary on cadence.
        if self.rare & RARE_TIMERS != 0 {
            let now = self.hot.config.clock.now_ms();
            self.run_guarded(|core| core.drive_due_timers(now));
        }
        // CANCEL-THEN-NEW MODIFIES (`apply/modify.rs`): the second half of a modify that a venue can only do by
        // cancelling and placing again waits for the venue, so it is advanced HERE, once per drained batch, off the
        // registry's view of the two orders. Never per message; with none in flight (the default) one test of the word
        // (`RARE_MODIFIES`). A REPLAY core reads no clock here: its `JournalReplayQueueClock` would hand over the next
        // record's stamp, and its boundaries are not the live core's (the journal places its replacements,
        // `apply/modify.rs`).
        if self.rare & RARE_MODIFIES != 0 {
            let now = if self.hot.config.replay_core {
                self.hot.engine.now_ms
            } else {
                self.hot.config.clock.now_ms()
            };
            self.run_guarded(|core| core.drive_modifies(now));
        }
        // LIVE MOMENTS (decision 0307, `moment.rs`): a moment still waiting for a bar goes here once its timeout has
        // passed, said and journaled. Once per drained batch, never per message; one test of the word
        // (`RARE_OPEN_MOMENTS`) while none is open (every core whose venues hold one series each and whose mounts read
        // no input, and every replay core, which opens none and so reads no clock here).
        if self.rare & RARE_OPEN_MOMENTS != 0 {
            let now = if self.hot.config.replay_core {
                self.hot.engine.now_ms
            } else {
                self.hot.config.clock.now_ms()
            };
            self.release_due_moments(now);
        }
        // A cancelled contingency leg that fills anyway is a DOUBLE FILL (`cold/contingency.rs`): judged here, off the
        // registry, once per drained batch; one test of the word (`RARE_CONTINGENCY_RACES`) while none waits.
        if self.rare & RARE_CONTINGENCY_RACES != 0 {
            self.run_guarded(Self::note_contingency_races);
        }
        // The orders the CORE WORKS, the working emulated orders (`emulated.rs`), the rebalances (`rebalance.rs`) and
        // what a flatten's closes took (`cold/closes.rs`): their laws act here, once per drained batch, never per
        // message; ONE test of the word per pass while the core works none (`RARE_WORKS_ORDERS`, set where one of the
        // books gains one). A replay core runs no law: the journal's steps are its children and its book.
        if self.rare & RARE_WORKS_ORDERS != 0 {
            self.drive_worked_orders();
        }
        // The journal fence's HALT (`CoreThread::run`'s idle branch has the same check), once per drained batch.
        // Guarded like every boundary block: its `Snapshot` (`write_snap`) expects a journal that is, here, failing.
        if live && self.hot.journal_refused.load(Ordering::Relaxed) {
            self.run_guarded(Self::halt_for_unwritable_journal);
        }
        // ...and a STALL's halt lifts itself once the writer has kept up (`journal_stall.rs`), before the mounts hear
        // what moved below: one test of the word per drained batch while no fence halt holds, and the injected clock
        // read only while one does (a replay core holds no fence, so never).
        if live && self.rare & RARE_JOURNAL_FENCE_HALT != 0 {
            let now = self.hot.config.clock.now_ms();
            self.run_guarded(|core| core.tick_journal_stall(now));
        }
        // A MOUNT'S NOT-ACTIVE POLICY (`mount_policy.rs`): the status changes this batch noted, answered once per
        // drained batch, never per message; one test of the word (`RARE_MOUNT_POLICY_DUE`) while no status moved. A
        // replay core runs none: the `Snapshot` below holds what the live policy cancelled.
        if self.rare & RARE_MOUNT_POLICY_DUE != 0 {
            if self.hot.config.replay_core {
                self.drop_mount_policy_due();
            } else {
                self.run_guarded(Self::run_mount_policies);
            }
        }
        // ...and what it or a mount's budget latch cancelled is durable at once (`RARE_MOUNT_SNAP_DUE`):
        // one bool read per drained batch.
        if self.rare & RARE_MOUNT_SNAP_DUE != 0 {
            self.rare &= !RARE_MOUNT_SNAP_DUE;
            if !self.hot.config.replay_core {
                let now = self.hot.engine.now_ms;
                self.run_guarded(|core| core.write_snap_after_delivery(now));
            }
        }
        // ...then the mounts hear what moved (a dead-man, a latch, a policy's stop), after the policy acted, as the
        // simulator tells it.
        if self.rare & RARE_STATUS_TELL != 0 {
            self.run_guarded(Self::drive_strategy_trading_status);
        }
        // The batch and the boundary's sweeps wrote what they wrote: a debug build checks the trading-status cache
        // against a fresh fold (`trading_status.rs`'s module doc); release has none.
        #[cfg(debug_assertions)]
        self.debug_assert_status_fresh();
    }

    /// Dispatch one message under the panic policy. Hooks run inside the guard too — no
    /// user-supplied code on this thread can unwind past run() unsurfaced. Also the door a held
    /// order's release takes (`held_release.rs`), so it is journaled and folded like any command.
    ///
    /// **An operator's order is judged by the per-owner closing law HERE, before `dispatch`** (door spec §2a, decision
    /// 0246's amendments of 2026-12-22; `cold/closing_only.rs`'s [`Self::operator_order_judged`]): a refused one is said
    /// and never reaches `dispatch`, so it is neither journaled nor applied, and a close the law flags goes on flagged,
    /// so its record is and a replay re-applies it and never re-decides. Here and not in `dispatch`: the arm there
    /// moved the registers of `dispatch`'s quote path (F0 2026-12-28, `tick-core-msg-streams`: +1 instruction a quote).
    /// It rides the one test of the message's kind the teardown already made, so no other message pays for it.
    ///
    /// How often: once per message: every `Ingest` a live core drains, a history core's one-message door, and each
    /// command the core hands itself (a held order's release, an emulated or rebalance step, a close's cancel or
    /// modify).
    pub(crate) fn handle(&mut self, mut msg: Ingest) -> std::ops::ControlFlow<()> {
        if let Ingest::Command(ref mut command) = msg {
            match command {
                Command::Shutdown => return std::ops::ControlFlow::Break(()), // teardown runs in run()
                Command::Order(intent) => {
                    if self.operator_order_judged(intent) {
                        return std::ops::ControlFlow::Continue(());
                    }
                }
                _ => {}
            }
        }
        self.fold_guarded(|core| {
            if let Some(hook) = core.hot.config.on_dequeued.as_mut() {
                hook(&msg);
            }
            core.dispatch(msg);
        });
        std::ops::ControlFlow::Continue(())
    }

    /// One message's `fold` under [`Self::handle`]'s panic policy, then the deliveries it owes: the fills its fold
    /// accepted, and what was delivered. [`Self::handle`]'s body, and the history stepper's bar door's
    /// (`crate::history::CoreStepper::moment`, which folds a bar with no message). The history run's `fold` is a
    /// STRETCH of plain steps (`crate::history::CoreStepper::run`, decision 0302 amended 2026-12-08): one guard for all
    /// of them, the live core one per message, and this tail once at the stretch's end, which a plain step leaves
    /// nothing (a debug build asserts it after every step of a stretch).
    ///
    /// `inline(always)`: generic over `fold`, so each call site is its own copy; F0 2026-12-08 unmarked: tick-core
    /// +18/quote, and core idle +24/bar once `fold_run_plain` is in line.
    ///
    /// How often: once per message of a live core; on a history run once per bar or quote folded alone and once per
    /// stretch of plain steps.
    #[inline(always)]
    pub(crate) fn fold_guarded(&mut self, fold: impl FnOnce(&mut Self)) {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            fold(self);
            // deliver any fills this message's fold accepted (venue lane, client pumps)
            self.dispatch_applied_fills();
        }));
        match outcome {
            Ok(()) => {}
            Err(payload) => {
                self.fold_panicked(payload); // keeps an event the panic interrupted mid-fold
            }
        }
        // a fold that delivered nothing (most bars) leaves the log empty, which `drain_delivered` would only find
        if !self.hot.bus.delivered.is_empty() {
            self.drain_delivered();
        }
        // a bar step's equity is reused by its own fold's deliveries only: the next fold may write a price first, which
        // its key does not count (`CoreThread::kept_step_equity`)
        self.hot.step_equity = None;
    }
}
