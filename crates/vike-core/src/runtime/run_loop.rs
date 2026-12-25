//! HOT: runs on every message and step of a live run (`fold_guarded`, `boundary_with`); no split without an F0.
//! The core thread's drain loop (`CoreThread::run`), its per-message guard (`handle`), the work it does between
//! batches (`boundary`) and the guard of that work (`run_guarded`). `run`'s start (`arm_start_timers`), its
//! boundary and its end (`teardown`) are methods of their own so the history stepper (`crate::history`) runs the
//! same three; the publish cadence (`last_pub`, a wall-clock read) stays in `run`.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    pub(crate) fn run(mut self, mut rx: mpsc::Receiver<Ingest>) {
        self.arm_start_timers();
        // No tell before the first message (decision 0305): a mount's first one runs inside the first dispatch, before
        // its first hook or order event (`tell_status_if_due`), or at the first boundary, each after the core has read
        // its clock, so an order sent from it is stamped now and never at 0, and no extra clock read is taken (a
        // replay core's reads are records' stamps).
        let mut last_pub = Instant::now()
            .checked_sub(self.hot.config.snapshot_interval)
            .unwrap_or_else(Instant::now); // publish ASAP
        // The idle wait's waker while a publish is due later (`wait_for_due`): made on its first use.
        let mut due_waker: Option<std::task::Waker> = None;
        // How long after `last_pub` a published figure flips on the clock alone (`clock_flags_due_in`).
        let mut flags_in: Option<Duration> = None;
        'outer: loop {
            // Never block with dirty state unpublished — this also covers the batch-max
            // boundary case (a burst of exactly batch_max messages then silence would
            // otherwise strand the final state until the next message).
            let first =
                match rx.try_recv() {
                    Ok(msg) => msg,
                    Err(mpsc::error::TryRecvError::Empty) => {
                        // leftover on_fill / on_order_event deliveries beyond the per-message round cap
                        // must not strand on a quiet feed — drain (guarded, like handle()) before parking
                        if !self.hot.engine.applied_fills.is_empty()
                            || !self.hot.engine.order_events.is_empty()
                            || self.hot.extra_engines.iter().any(|(_, e)| {
                                !e.applied_fills.is_empty() || !e.order_events.is_empty()
                            })
                        {
                            if let Err(payload) =
                                catch_unwind(AssertUnwindSafe(|| self.dispatch_applied_fills()))
                            {
                                self.fold_panicked(payload); // audit C4 (safeguard)
                            }
                            self.drain_delivered();
                        }
                        // A fence the journal could not answer within its bound (`journal_send_fence`): HALT before
                        // the publish, so the state it shows is the halt. One relaxed load, never per message.
                        if self.hot.journal_refused.load(Ordering::Relaxed) {
                            self.run_guarded(Self::halt_for_unwritable_journal);
                        }
                        // Anything but a price publishes at once; prices alone on the cadence (owner «do», 2026-12-16); a
                        // figure that flips on the clock alone once the clock, read anew, has reached it.
                        let flags_due = flags_in.is_some_and(|after| last_pub.elapsed() >= after)
                            && self.clock_flag_flipped(&mut flags_in, last_pub);
                        if self.hot.dirty
                            || flags_due
                            || (self.hot.prices_moved
                                && last_pub.elapsed() >= self.hot.config.snapshot_interval)
                        {
                            self.publish_guarded();
                            last_pub = Instant::now();
                            flags_in = self.clock_flags_due_in();
                        }
                        // A cadence `Snapshot` the journal's write thread encodes
                        // (`vike_journal::Journal::append_snap_deferred`) is framed before the core parks, so a quiet core
                        // leaves none unwritten. The core waits for the encode here only while NO message waits: the
                        // first one to arrive is handled at once and the `Snapshot` left for its append to settle. One
                        // bool read when none is pending, never per message.
                        let arrived = self.settle_snapshot_while_idle(&mut rx);
                        // A publish due later (prices on their cadence, a clock flag) waits for the next message or for
                        // it, whichever comes first; with none due the core parks until a message.
                        let price_in =
                            self.hot.prices_moved.then_some(self.hot.config.snapshot_interval);
                        let due_in = match (price_in, flags_in) {
                            (Some(a), Some(b)) => Some(a.min(b)),
                            (a, b) => a.or(b),
                        };
                        match (arrived, due_in) {
                            (Some(msg), _) => msg,
                            (None, Some(after)) => {
                                match wait_for_due(&mut due_waker, &mut rx, last_pub, after) {
                                    DueWait::Message(msg) => msg,
                                    DueWait::Closed => break,
                                    // it has run since the last publish: the idle check above publishes
                                    DueWait::Due => continue,
                                }
                            }
                            (None, None) => match rx.blocking_recv() {
                                Some(msg) => msg,
                                None => break, // every sender dropped -> clean exit
                            },
                        }
                    }
                    Err(mpsc::error::TryRecvError::Disconnected) => break,
                };
            if self.handle(first).is_break() {
                break 'outer;
            }
            // opportunistic bounded drain (keeps per-wakeup latency bounded)
            for _ in 1..self.hot.config.batch_max {
                match rx.try_recv() {
                    Ok(msg) => {
                        if self.handle(msg).is_break() {
                            break 'outer;
                        }
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => break 'outer,
                }
            }
            self.boundary();
            // interval-coalesced publish while busy (idle publish happens above)
            if (self.hot.dirty || self.hot.prices_moved)
                && last_pub.elapsed() >= self.hot.config.snapshot_interval
            {
                self.publish_guarded();
                last_pub = Instant::now();
                flags_in = self.clock_flags_due_in();
            }
        }
        self.teardown();
    }

    /// Arm the boundary timer wheel (audit co6) BEFORE the first message, off the hot path: [`Self::run`]'s start
    /// and the history stepper's (`crate::history::CoreStepper::new`).
    pub(crate) fn arm_start_timers(&mut self) {
        // Gated on the watchdog being enabled so that when it is OFF (default) NO clock read happens here — the
        // wheel stays empty, the boundary advance is skipped by a single `is_empty` check, and the
        // fold path (and, critically, the per-message clock-read COUNT that replay/harness clocks
        // depend on for deterministic `now_ms`) is byte-identical to a wheel-free runtime.
        if self.hot.config.submit_ack_timeout.is_some()
            || self.hot.config.deadman.is_some()
            || self.hot.config.link_deadman.is_some()
            || self.hot.config.price_only.is_some()
            || self.hot.config.gtd_sweep.is_some()
            || self.hot.config.portfolio_snapshot_interval.is_some()
            || self.hot.config.inflight_confirm.is_some()
            || self.any_exposure_partner()
        {
            self.arm_boundary_timers(self.hot.config.clock.now_ms());
        }
    }

    /// **THE BOUNDARY**: the work after a drained batch ([`Self::run`]) or after one instant of history
    /// (`crate::history::CoreStepper::boundary`). Each block below runs under the panic policy on its own
    /// (`run_guarded`), behind the read that gates it, so a block with nothing to do costs what it cost before.
    /// `inline(always)`: the block sat inline in `run` until it moved here, and `run` keeps the code it had.
    #[inline(always)]
    pub(crate) fn boundary(&mut self) {
        self.boundary_with(true);
    }

    /// [`Self::boundary`], with `live` `false` for a history core (`crate::history::CoreStepper::boundary`): its
    /// `CoreStepper::new` refuses the equity sampler, the state save and the readiness gate, and it writes no journal,
    /// so those five blocks are not read. One body for both: a block added here reaches a backtest too, and a live core
    /// (`live` `true`, folded away at the inline) reads every gate as before, including a config a test turns on after
    /// construction. A debug build checks that a history core really armed none of the five.
    ///
    /// `inline(always)`: asked after every instant, its `live` folded away; F0 2026-12-08, unmarked with
    /// `next_deadline`: core-msg +28/bar, tick-core-msg +24/quote.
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
        // EQUITY SAMPLER (portfolio-observer PR-3): arm/disarm the cold equity-sample timer at
        // this SAME drain-loop boundary, before the wheel advances below — so an interval armed
        // this pass (a position that just opened in the batch just folded) is visible to
        // `drive_due_timers` immediately. `equity_sample` gates the whole block to a single
        // `Option::is_some()` read when disabled (the default): nothing is armed, `self.timers`
        // is never touched, and this boundary stays byte-identical to a sampler-free runtime.
        if live && self.hot.config.equity_sample.is_some() {
            let now = self.hot.config.clock.now_ms();
            self.run_guarded(|core| core.maintain_equity_timer(now));
        }
        // PERIODIC STATE-SAVE (portfolio-observer PR-4 T3): arm/disarm the cold state-save
        // timer at this SAME drain-loop boundary, mirroring the equity sampler immediately
        // above — a mount that just got added this pass is visible to `drive_due_timers`
        // immediately. `state_save` gates the whole block to a single `Option::is_some()`
        // read when disabled (the default): nothing is armed, `self.timers` is never touched
        // by this feature, and this boundary stays byte-identical to a save-timer-free
        // runtime. (`state_dir` is checked inside `maintain_state_save_timer` itself, not
        // here, so both gates stay independently readable at their own call sites.)
        if live && self.hot.config.state_save.is_some() {
            let now = self.hot.config.clock.now_ms();
            self.run_guarded(|core| core.maintain_state_save_timer(now));
        }
        // READINESS GATE (portfolio-observer PR-4 T5): probe still-Pending mounts at this SAME
        // drain-loop boundary — no timer-wheel entry needed (unlike the two blocks above, this
        // has no cadence of its own: it just re-checks the board every boundary pass while
        // anything is still Pending, and `maintain_mount_readiness` itself no-ops in O(1) the
        // moment nothing is). `readiness_gate` gates the whole block to a single `bool` read
        // when off (the default): no clock read, no scan, byte-identical to a gate-free runtime.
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
        // DEADLINE TIMER WHEEL (audit co6): advance ONCE here, at the drain-loop boundary —
        // after the whole batch folded, NEVER per message (the p99<10µs fold above is
        // untouched). The `is_empty` gate makes this a single field read when no timer is armed
        // (the default: watchdog off ⇒ empty wheel), so the wheel-free path stays byte-identical.
        // When armed, this is where the stuck-order sweep (and, since PR-3, the equity
        // sampler, and since PR-4, the periodic strategy-state save) fires — driven by the
        // injected clock at the coalesced boundary, not by the `Ingest::Watchdog` message
        // (which is now only a waker; see its dispatch arm). The OS waker thread guarantees
        // the core wakes at least once per tick, so an idle core still reaches this boundary
        // on cadence.
        if self.rare & RARE_TIMERS != 0 {
            let now = self.hot.config.clock.now_ms();
            self.run_guarded(|core| core.drive_due_timers(now));
        }
        // CANCEL-THEN-NEW MODIFIES (`apply/modify.rs`): the second half of a modify that a venue can
        // only do by cancelling and placing again waits for the venue, so it is advanced HERE, once
        // per drained batch, off the registry's view of the two orders. Never per message: the
        // fold above is untouched, and with no cancel-then-new in flight (the default) this is one
        // `is_empty` read per pass, like the wheel's just above. A REPLAY core reads no clock here: its
        // `JournalReplayQueueClock` would hand over the next record's stamp, and its boundaries are not the live
        // core's (the journal places its replacements, `apply/modify.rs`).
        if self.rare & RARE_MODIFIES != 0 {
            let now = if self.hot.config.replay_core {
                self.hot.engine.now_ms
            } else {
                self.hot.config.clock.now_ms()
            };
            self.run_guarded(|core| core.drive_modifies(now));
        }
        // LIVE MOMENTS (decision 0307, `moment.rs`): a moment still waiting for a bar goes here once its timeout has
        // passed, said and journaled. Once per drained batch, never per message; one `is_empty` read while none is
        // open (every core whose venues hold one series each and whose mounts read no input, and every replay core,
        // which opens none and so reads no clock here).
        if self.rare & RARE_OPEN_MOMENTS != 0 {
            let now = if self.hot.config.replay_core {
                self.hot.engine.now_ms
            } else {
                self.hot.config.clock.now_ms()
            };
            self.release_due_moments(now);
        }
        // A cancelled contingency leg that fills anyway is a DOUBLE FILL (`apply/contingency.rs`):
        // judged here, off the registry, once per drained batch; one `is_empty` read while none waits.
        if self.rare & RARE_CONTINGENCY_RACES != 0 {
            self.run_guarded(Self::note_contingency_races);
        }
        // The orders the CORE WORKS, the working emulated orders (`emulated.rs`) and the rebalances (`rebalance.rs`):
        // their laws act here, once per drained batch, never per message; ONE bool read per pass while the core works
        // none (`RARE_WORKS_ORDERS`, set where either book gains one). A replay core runs no law: the journal's
        // steps are its children and its book.
        if self.rare & RARE_WORKS_ORDERS != 0 {
            self.drive_worked_orders();
        }
        // The journal fence's HALT (the idle branch above has the same check), once per drained batch. Guarded like
        // every boundary block: its `Snapshot` (`write_snap`) expects a journal that is, here, failing.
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
        // drained batch, never per message; one `is_empty` read while no status moved. A replay core runs none: the
        // `Snapshot` below holds what the live policy cancelled.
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

    /// The end of a core's life: the last fold, the client detach, the exit `Snapshot` and the final publish.
    /// [`Self::run`]'s end and the history stepper's (`crate::history::CoreStepper::finish`). Cold: once.
    pub(crate) fn teardown(&mut self) {
        // Symmetric teardown + final snapshot so the GUI sees terminal state. Guarded:
        // a panicking client detach must still leave a published fault, not a dead cell.
        if catch_unwind(AssertUnwindSafe(|| {
            self.drain_market(); // fold any tick stranded behind Shutdown in the queue
            // a moment still waiting goes now, said as a timeout: its bars came, nothing is gained by dropping them
            if self.rare & RARE_OPEN_MOMENTS != 0 {
                self.release_open_moments_at_shutdown();
            }
            self.dispatch_applied_fills(); // pending on_fill deliveries while the client is attached
            // OPT-IN SHUTDOWN POLICY, and it must run HERE — this is the last instant at which the
            // core still owns live engines AND the client is still attached, so it is the only
            // point a cancel can still reach the venue. Everything after this guard is teardown:
            // phase one below raises every client's stop flag and phase two `shutdown()`s them,
            // and the same sweep fired into a client whose flag is already up would go nowhere.
            // OFF by default ⇒ one bool read, and the teardown stays byte-identical to the
            // version that had no such field.
            if self.hot.config.cancel_orders_on_shutdown {
                self.cancel_resting_on_shutdown();
            }
            // TWO PHASES, and the split is the whole cost model — the exec-plane twin of
            // `crates/vike-recorder/src/runtime.rs`'s `stop_all`, whose doc argues the same finding
            // one plane over.
            //
            // `Engine::shutdown` detaches the venue client, and a venue's detach JOINS its
            // user-data pump — a thread that learns it should stop on its next stop-flag poll
            // (`crates/vike-bridge-core/src/websocket_session/user.rs`'s `USER_DATA_POLL` is 1s, and the recv loop
            // in `vike_bridge_core::websocket_session::user::run_user` re-checks the flag only on that
            // cadence). The one-loop version of this teardown — detach-and-join, one engine at a
            // time — therefore cost ONE wind-down PER ENGINE, serially, on the shutdown path of
            // every shipped binary: a twelve-venue mount paid about twelve of them while a
            // service-managed stop was already counting against its unit's `TimeoutStopSec=`.
            //
            // PHASE 1 — raise every flag, join nothing. This must complete for EVERY engine before
            // the first `shutdown()` below, or the parallelism it exists for is given back one
            // venue at a time. `begin_shutdown` is a default no-op on any client that has not
            // wired it, so this loop is free where it buys nothing.
            self.hot.engine.begin_shutdown();
            for (_, e) in self.hot.extra_engines.iter_mut() {
                e.begin_shutdown();
            }
            // PHASE 2 — the exact detaches that shipped before, now joining threads that have all
            // been winding down since phase one. Nothing else about this teardown moves: no engine
            // state is touched by phase one, the order below is unchanged, and a single-engine
            // mount behaves as it always did.
            //
            // ⚠ It does NOT race the venue events phase one stops sooner. The fold loop has already
            // broken by the time we get here, and nothing in this teardown drains the venue ingest
            // lane — `drain_market` above drains MARKET data and `pump_client` below polls
            // IN-PROCESS clients only. A venue event arriving during the old code's serial join
            // window was folded by nobody either.
            self.hot.engine.shutdown();
            for (_, e) in self.hot.extra_engines.iter_mut() {
                e.shutdown();
            }
            self.pump_client();
            self.dispatch_applied_fills(); // fills the final pump surfaced
            self.drain_delivered();
        }))
        .is_err()
        {
            self.teardown_panicked();
        }
        // The strategies' repeated gate denials counted and not said yet, whatever their window (`denial_streaks.rs`).
        self.say_denial_logs();
        // Final Snapshot on exit — Shutdown, senders-dropped, and disconnect all funnel here. This
        // always-present tail Snapshot is what a clean restart restores from (replay is latest-Snapshot-
        // wins). `engine.shutdown()` above only detaches the client (OMS state is unchanged), so
        // this captures the fully-folded terminal state. No-op when journaling is off, so the
        // is_some guard keeps the teardown byte-identical to today when disabled.
        if self.cold.journal.is_some() {
            // The closed-trade archive's thread finishes first (joined, as the core's drop would), so the exit
            // Snapshot carries only the rows a failed write lost (`closed_trades.rs`'s "A restart").
            if let Some(archive) = self.cold.closed_archive.get_mut() {
                archive.close();
            }
            let now = self.hot.config.clock.now_ms();
            // The one `Snapshot` nothing replays after: it states a journal fence halt's priors (`write_exit_snap`).
            self.write_exit_snap(now);
        }
        // Portfolio-observer PR-4 T2/T3: best-effort save of each live mount's durable-state
        // sidecar on a clean shutdown — the SAME per-mount loop the periodic
        // [`TimerKind::StateSave`] fire uses (T3), factored into `save_all_strategy_state` so the
        // two call sites can't drift apart (DRY; see that method's doc for the full guard
        // rationale — catch_unwind per mount, indexed so a panicked mount can't shift
        // `mount_ids` alignment, write failures logged and swallowed). `None` `state_dir`
        // (default) skips this entirely — byte-identical teardown to today.
        if self.hot.config.state_dir.is_some() {
            self.save_all_strategy_state();
        }
        self.publish_final();
    }

    /// **The teardown panicked** (a client's detach, a last pump): the primary is `Halted` and the fault published, and
    /// a journal fence halt's exit `Snapshot` states that halt too (`JournalFenceHalt`), so a clean restart keeps it.
    /// Cold: once, at the stop.
    #[cold]
    pub(crate) fn teardown_panicked(&mut self) {
        self.hot.engine.trading_state = TradingState::Halted;
        if let Some(fence) = self.cold.journal_fence_halt.get_mut() {
            fence.raise_engine(0, TradingState::Halted);
        }
        if self.cold.fault.is_none() {
            self.cold.fault.with(&mut self.rare, |f| {
                *f = Some(super::core_thread::Fault::of(FaultCore::TeardownPanic))
            });
        }
        self.drain_poisoned(); // audit C4 (safeguard)
        self.refresh_status();
    }

    /// Dispatch one message under the panic policy. Hooks run inside the guard too — no
    /// user-supplied code on this thread can unwind past run() unsurfaced. Also the door a held
    /// order's release takes (`held_release.rs`), so it is journaled and folded like any command.
    pub(crate) fn handle(&mut self, msg: Ingest) -> std::ops::ControlFlow<()> {
        if let Ingest::Command(Command::Shutdown) = msg {
            return std::ops::ControlFlow::Break(()); // teardown runs in run()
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
                self.fold_panicked(payload); // audit C4: don't lose an event the panic interrupted mid-fold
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

    /// [`Self::boundary_with`]'s block for the orders the core works while `RARE_WORKS_ORDERS` says it works
    /// one: what the flatten closes that ended took (`watchdog/closes.rs`'s `settle_takes`, first, so what it
    /// puts back is worked this pass), the emulated orders' laws, then the rebalances', each under the panic policy on
    /// its own, the clock read once and only while a book holds one (never on a replay core); then whether any still
    /// does. Cold: a pass while one is worked, and the one pass after the last ended.
    #[cold]
    #[inline(never)]
    fn drive_worked_orders(&mut self) {
        let closes = !self.cold.takes.is_empty();
        let rebalances = !self.cold.rebalances.is_empty();
        if (closes || self.rare & RARE_EMULATED_WORKING != 0 || rebalances)
            && !self.hot.config.replay_core
        {
            let now = self.hot.config.clock.now_ms();
            if closes {
                self.run_guarded(|core| core.settle_takes(now));
            }
            if self.rare & RARE_EMULATED_WORKING != 0 {
                self.run_guarded(|core| core.drive_emulated(now));
            }
            if rebalances {
                self.run_guarded(|core| core.drive_rebalances(None, now));
            }
        }
        let works = !(self.rare & RARE_EMULATED_WORKING == 0
            && self.cold.rebalances.is_empty()
            && self.cold.takes.is_empty());
        set_rare_flag(&mut self.rare, RARE_WORKS_ORDERS, works);
    }

    /// Run `work` under [`Self::handle`]'s panic policy: a panic enters the safe state (`enter_safe_state`, which
    /// pulls the book once per core life) and the bus keeps nothing it was folding. Every block of [`Self::run`]'s
    /// drain-loop boundary runs under it, each on its own so one that panics at every pass does not starve the
    /// others, and so does each timer arm of `drive_due_timers`: unguarded, an unwind there ended the `th-core`
    /// thread with nothing halted or cancelled and a snapshot still reading healthy. Cold: once per block that has
    /// work, never per message.
    pub(crate) fn run_guarded(&mut self, work: impl FnOnce(&mut Self)) {
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| work(self))) {
            self.fold_panicked(payload);
        }
    }

    /// A guard's panic arm ([`Self::fold_guarded`], [`Self::run_guarded`], [`Self::run`]'s idle drain): the safe
    /// state entered with the panic's words (`enter_safe_state`), then what the bus was folding salvaged
    /// (`drain_poisoned`, audit C4). Out of the line of every guard: the arm is a landing pad copied into each
    /// `inline(always)` copy of `fold_guarded`. How often: only when a fold or a boundary block panics.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn fold_panicked(&mut self, payload: Box<dyn std::any::Any + Send>) {
        self.enter_safe_state(panic_words(payload));
        self.drain_poisoned();
    }

    /// The idle point's half of a cadence `Snapshot` the journal's write thread encodes (decision 0279's amendment
    /// of 2026-11-19): frame it once it is encoded, waiting for the encode only while no message waits. Returns the
    /// message that arrived first, if one did (the `Snapshot` is then left pending: that message's append settles
    /// it). Past [`IDLE_SNAPSHOT_WAIT`] with the job still untaken it encodes it here and returns. A failure loses
    /// that one `Snapshot` (the restore reads the one before it), said once, a fault transition.
    fn settle_snapshot_while_idle(&mut self, rx: &mut mpsc::Receiver<Ingest>) -> Option<Ingest> {
        let journal = self.cold.journal.get_mut()?;
        let mut spins: u32 = 0;
        let mut waiting_since: Option<Instant> = None;
        let mut waited_out = false;
        while journal.snapshot_pending() {
            let settled = if waited_out {
                journal.settle_snapshot_unless_encoding()
            } else {
                journal.settle_pending_snapshot()
            };
            if let Err(e) = settled {
                tracing::error!(target: "vike_core::core", error = %e, "journal: a cadence Snapshot was not written");
                return None;
            }
            if !journal.snapshot_pending() {
                break;
            }
            match rx.try_recv() {
                Ok(msg) => return Some(msg),
                Err(mpsc::error::TryRecvError::Disconnected) => return None,
                Err(mpsc::error::TryRecvError::Empty) => {}
            }
            std::hint::spin_loop();
            spins = spins.wrapping_add(1);
            // The write thread may share this CPU: it must get it.
            if spins.is_multiple_of(4096) {
                std::thread::yield_now();
                // Past the wait the core encodes it itself rather than park: a write thread retrying a failed
                // hand-off (a full disk) never takes it up, and parking would leave it unframed on a quiet core and
                // hand its encode to the next message; here it is the old cost, paid while idle, at its sequence.
                waited_out =
                    waiting_since.get_or_insert_with(Instant::now).elapsed() >= IDLE_SNAPSHOT_WAIT;
            }
        }
        None
    }
}

/// What the idle core's wait for a publish due later answered ([`wait_for_due`]).
enum DueWait {
    /// A message came first: the core folds it, the publish still due.
    Message(Ingest),
    /// It is due: the idle check publishes.
    Due,
    /// Every sender dropped: the clean exit.
    Closed,
}

/// **The idle core's wait while a publish is due later** (prices on their cadence, `CoreHot::prices_moved`; a
/// figure that flips on the clock alone, `CoreThread::clock_flags_due_in`): the next message or `after` since
/// `last_pub`, the last publish, whichever comes first, so the last price of a burst and a clock flag are published at
/// most one cadence after they come due. No runtime and no thread: the channel is polled with a waker that unparks this
/// thread (`waker`, made on the first wait), and the thread parks until the deadline in between, so a message wakes it
/// as `blocking_recv` would. `Due` only once `last_pub.elapsed() >= after`.
fn wait_for_due(
    waker: &mut Option<std::task::Waker>,
    rx: &mut mpsc::Receiver<Ingest>,
    last_pub: Instant,
    after: Duration,
) -> DueWait {
    let waker = waker
        .get_or_insert_with(|| std::task::Waker::from(Arc::new(Unpark(std::thread::current()))));
    let mut cx = std::task::Context::from_waker(waker);
    loop {
        match rx.poll_recv(&mut cx) {
            std::task::Poll::Ready(Some(msg)) => return DueWait::Message(msg),
            std::task::Poll::Ready(None) => return DueWait::Closed,
            std::task::Poll::Pending => {}
        }
        // a send between the poll and the park unparks first: the park returns at once
        match after.checked_sub(last_pub.elapsed()) {
            Some(left) if !left.is_zero() => std::thread::park_timeout(left),
            _ => return DueWait::Due,
        }
    }
}

/// [`wait_for_due`]'s waker: a message on the channel unparks the core's thread.
struct Unpark(std::thread::Thread);

impl std::task::Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// How long the idle core waits for the journal's write thread to take a cadence `Snapshot`'s encode up before it
/// encodes it itself ([`CoreThread::settle_snapshot_while_idle`]): one write tick, the write thread's retry period.
const IDLE_SNAPSHOT_WAIT: Duration = Duration::from_millis(1);

/// A caught panic's words, owned, for `CoreThread::enter_safe_state`, the payload dropped here: out of the line of
/// every guard that catches one (`CoreThread::fold_guarded` folds each message and quote), whose copy of the words,
/// inlined there, moved how the fold's registers fell with how other crates' edits partitioned the code: +2 instr
/// a quote and +1 a bar on the message runs, 2 fewer than main's out of line (F0 2026-12-10).
#[cold]
#[inline(never)]
fn panic_words(payload: Box<dyn std::any::Any + Send>) -> String {
    payload_text(&*payload).to_owned()
}
