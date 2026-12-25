//! HOT: runs on every snapshot publish of a live run (`residual_group`); the wheel is cold; no split without an F0.
//! Drain-loop boundary timers — the [`TimerWheel`] arm/advance, the equity sampler, the
//! periodic strategy-state save, and the per-mount readiness gate/view — split out of the runtime
//! fold module (behavior byte-identical; the block moved verbatim). `use super::*` re-exports the
//! parent runtime module's full import set + items, so nothing about resolution changes.
//!
//! **A LANE TWIN SHARES ITS PARENT'S ACCOUNT-EXPOSURE CEILING through ONE cold timer, not the fold.** An engine that names an
//! `Engine::exposure_partner` (a lane twin names its parent, set in `crates/vike-tradehub-core/src/engine/assemble.rs`) is paired
//! with that engine by `timers.rs`'s `refresh_exposure_pairs` (`TimerKind::ExposurePair`, `EXPOSURE_PAIR_TICK_MS`, armed at startup and by
//! `add_engine_hot` ONLY when an engine names a partner): each of the two is handed the other's whole book as
//! `Engine::sibling_exposure` (`resolved_account_exposure_excluding("", &OrderIdKey::EMPTY, ..)` under the partner's own price config), and
//! `risk_context` (and `apply/combo.rs`'s per-leg context) adds it inside the branch that runs only when the ceiling is armed. So an order
//! is judged against its own book exactly and the partner's as of the last tick. A non-finite figure is NOT written (the last finite one
//! stands: unpriceable is no worse than the 2x it replaced); a partner key no engine of this core carries, or the engine's own stop, resets it to zero (a STOPPED partner is still
//! found, `engine_index_for_route_key` answering a stopped engine when no running one has the key, so its book still counts).
//! Never in a `Snapshot`, never journaled, so a replay core judges without it.
//!
//! **A fixed-cadence boundary timer re-arms from the instant it was SCHEDULED for, never from the instant it ran** (`timers.rs`'s `rearm_periodic`,
//! whose doc has the why, with `arm_periodic` writing `CoreCold::periodic_due_ms`; the stuck sweep, both dead-mans, the risk clock, the GTD sweep, the
//! portfolio snap and the in-flight confirm; the equity sampler and the state save keep their own conditional re-arm, and the exposure-pair refresh re-arms one
//! `EXPOSURE_PAIR_TICK_MS` after it ran). Pinned by
//! `runtime/tests/safe_state/risk_clock_polish.rs`'s `the_risk_clock_keeps_its_cadence_on_a_busy_and_on_an_idle_core`. A timer a whole cadence or
//! more behind restarts from the boundary, so missed firings are skipped,
//! never run back to back. ⚠ Two sweeps are therefore an interval apart PLUS the difference of their lateness, which can be negative: the margin call's
//! quiet window (`margin_call_quiet_until`) is nine tenths of an interval for that reason, and a new reader of "one interval apart" must not assume it.
//! Cold boundary timers only; nothing on the fold.
//!
//! - **The Residual mount rows** (`crates/vike-core/src/runtime/timers.rs`'s `account_net_realized_in` and `mount_residual_view`) are one row per currency
//!   group: the primary's (`residual_group`) adds only that group's engines and the mounts that trade there (`mount_in_residual_group`), then
//!   `other_residual_groups` yields every other group once, in the order an engine of it first appears, and `mount_views` pushes one more row for each
//!   (`MountView::currency` names it; EMPTY on a Mount row, on the dollar group's row and on the one row of a node of one currency). The reuse check
//!   (`mount/mount_rows.rs`'s `mount_rows_unchanged`) compares every trailing row, attributing each group's mounts from the cached rows (bit-equal to a fresh
//!   valuation by the loop above it, so no mount is valued twice). The mount rows stay one per mount, each in its own account's money, so a EUR mount's
//!   row is a EUR number beside the dollar rows. ⚠ The three gated latency harnesses mount nothing and are never mixed, so none reaches this.
//! - **`sample_equity`**: `TOTAL` is the primary group's whole-account curve (continuous when an account in another currency joins) and
//!   every other group is a series of its own, `TOTAL_<CCY>` (`TOTAL_EUR`), written only on a node with several groups; a reader of the
//!   stored series that wants a group other than the primary's asks for its `TOTAL_<CCY>` row by name.

use super::*;

impl<C: ExecutionClient> CoreThread<C> {
    /// Arm the drain-loop boundary timers (audit co6). Called ONCE at [`Self::run`] startup, off the
    /// hot path. Only the stuck-order watchdog is wired this increment: when `submit_ack_timeout` is
    /// set, a self-rescheduling [`TimerKind::StuckSweep`] is armed at `now + tick` (where `tick =
    /// submit_ack_timeout / 2`, clamped `>= 50ms`, mirroring the OS waker's cadence). When the
    /// watchdog is disabled (default) NOTHING is armed — the wheel stays empty and the boundary
    /// advance is skipped by a single `is_empty` check, so the fold path is byte-identical to today.
    ///
    /// The DEAD-MAN'S SWITCH (trading-hardening) arms its own self-rescheduling
    /// [`TimerKind::DeadManSweep`] here on the SAME pattern — cadence `deadman.timeout / 2` clamped
    /// `>= 50ms` — but ONLY when [`CoreConfig::deadman`] is `Some` (`self.deadman` built). Both
    /// features are independent: either, both, or neither may be armed; when neither is set the wheel
    /// stays empty and byte-identical to today.
    pub(crate) fn arm_boundary_timers(&mut self, now_ms: i64) {
        if let Some(timeout) = self.hot.config.submit_ack_timeout {
            let tick = (timeout / 2).max(Duration::from_millis(50)).as_millis() as i64;
            self.cold.watchdog_tick_ms = tick.max(1);
            self.arm_periodic(
                TimerKind::StuckSweep,
                now_ms.saturating_add(self.cold.watchdog_tick_ms),
            );
        }
        if let Some(dm) = self.cold.deadman.as_ref() {
            // cadence = half the staleness threshold, clamped `>= 50ms` (mirrors the watchdog + the
            // OS waker), so the switch evaluates freshness at least twice per timeout window.
            let tick = (dm.threshold_ms() / 2).clamp(50, i64::MAX);
            self.cold.deadman_tick_ms = tick.max(1);
            self.arm_periodic(
                TimerKind::DeadManSweep,
                now_ms.saturating_add(self.cold.deadman_tick_ms),
            );
        }
        // THE CONNECTION-STATE DEAD-MAN (M13) — the same self-rescheduling pattern on its OWN
        // cadence (`grace / 2`, so a link's grace is evaluated at least twice before it expires),
        // armed ONLY when `CoreConfig::link_deadman` is `Some`. Independent of the switch above:
        // either, both or neither may be armed.
        if let Some(ldm) = self.cold.link_deadman.as_ref() {
            let tick = (ldm.grace_ms() / 2).clamp(50, i64::MAX);
            self.cold.link_deadman_tick_ms = tick.max(1);
            self.arm_periodic(
                TimerKind::LinkDeadManSweep,
                now_ms.saturating_add(self.cold.link_deadman_tick_ms),
            );
        }
        // THE RISK CLOCK — the same pattern on `CoreConfig::price_only`'s own interval, armed ONLY when
        // that is `Some`. It sweeps EVERY live engine, not just the price-only ones.
        if let Some(po) = self.hot.config.price_only.as_ref() {
            self.cold.price_only_tick_ms = (po.sweep_interval.as_millis() as i64).max(1);
            self.arm_periodic(
                TimerKind::RiskClockSweep,
                now_ms.saturating_add(self.cold.price_only_tick_ms),
            );
        }
        // MANAGED GTD EXPIRY (core-ergonomics) — same self-rescheduling pattern, armed ONLY when
        // `gtd_sweep` is opted in. The cadence IS the configured interval (unlike the watchdog's
        // half-timeout: this one is not backstopping another timeout, it IS the check rate).
        if let Some(interval) = self.hot.config.gtd_sweep {
            self.cold.gtd_tick_ms = (interval.as_millis() as i64).max(1);
            self.arm_periodic(TimerKind::GtdSweep, now_ms.saturating_add(self.cold.gtd_tick_ms));
        }
        // PERIODIC PORTFOLIO SNAPSHOT (core-ergonomics) — armed only when BOTH the interval and a
        // journal to write into are configured (see `CoreConfig::portfolio_snapshot_interval`).
        if let Some(interval) = self.hot.config.portfolio_snapshot_interval
            && self.cold.journal.is_some()
        {
            self.cold.portfolio_snap_tick_ms = (interval.as_millis() as i64).max(1);
            self.arm_periodic(
                TimerKind::PortfolioSnapshot,
                now_ms.saturating_add(self.cold.portfolio_snap_tick_ms),
            );
        }
        // FAST IN-FLIGHT CONFIRM (recon path-to-superset, F1-A) — same self-rescheduling pattern,
        // armed ONLY when `inflight_confirm` is opted in. Like `gtd_sweep`, the cadence IS the
        // configured interval (it is not backstopping another timeout, it IS the check rate).
        if let Some(interval) = self.hot.config.inflight_confirm {
            self.cold.inflight_confirm_tick_ms = (interval.as_millis() as i64).max(1);
            self.arm_periodic(
                TimerKind::InflightConfirm,
                now_ms.saturating_add(self.cold.inflight_confirm_tick_ms),
            );
        }
        // THE LANE TWIN'S SHARED CEILING — armed ONLY when some engine names a partner.
        self.arm_exposure_pair_timer(now_ms);
    }

    /// Whether some engine names an `Engine::exposure_partner` (the lane twin): the one condition
    /// under which [`TimerKind::ExposurePair`] exists, also read by `run` to decide whether the boundary
    /// timers are armed at all. Cold: startup and a hot add.
    pub(crate) fn any_exposure_partner(&self) -> bool {
        (0..=self.hot.extra_engines.len()).any(|i| self.engine(i).exposure_partner.is_some())
    }

    /// Arm the [`TimerKind::ExposurePair`] timer when some engine names an
    /// `Engine::exposure_partner` and it is not armed yet. Called at startup and by
    /// `add_engine_hot` (a twin can start after the core did). Cold: once per such event.
    pub(crate) fn arm_exposure_pair_timer(&mut self, now_ms: i64) {
        if self.cold.exposure_pair_armed || !self.any_exposure_partner() {
            return;
        }
        self.cold.exposure_pair_armed = true;
        let at = now_ms.saturating_add(EXPOSURE_PAIR_TICK_MS);
        self.cold.timers.with(&mut self.rare, |t| t.insert(at, TimerKind::ExposurePair));
    }

    /// **Hand every engine that names a partner the partner's exposure, and the partner its own**
    /// (`Engine::sibling_exposure`): the whole of the lane twin's shared account-exposure
    /// ceiling. Each engine's `risk_context` adds the figure to the exposure its armed ceiling counts, so
    /// the account's two engines are bounded by ONE number (exact for the judged engine's book, at
    /// most [`EXPOSURE_PAIR_TICK_MS`] old for the other's).
    ///
    /// The figure is [`vike_execution::Engine::resolved_account_exposure_excluding`] over the
    /// partner's whole book (positions and live un-filled orders, nothing excluded), read under the
    /// partner's own price config, the one its own orders are judged with. ⚠ A non-finite answer (the
    /// partner holds something no price can value) is NOT written: the last finite figure stands, so a
    /// pair that cannot be valued is no worse than the 2x it replaces and the fail-closed denial of an
    /// engine's OWN unpriced book is untouched. A partner this core does not run (the parent stopped,
    /// or the twin's own engine is a stopped tombstone) resets the figure to `0.0`: no engine's
    /// ceiling counts a book that is gone. Cold: a timer, never the fold.
    pub(crate) fn refresh_exposure_pairs(&mut self) {
        for i in 0..=self.hot.extra_engines.len() {
            if self.is_retired(i) {
                self.engine_mut(i).sibling_exposure = 0.0;
                continue;
            }
            let Some(key) = self.engine(i).exposure_partner else { continue };
            let partner = self
                .engine_index_for_route_key(key)
                .filter(|&j| j != i && self.engine(j).venue == self.engine(i).venue);
            let Some(j) = partner else {
                self.engine_mut(i).sibling_exposure = 0.0;
                continue;
            };
            let exposure = |e: &Engine<C>| {
                e.resolved_account_exposure_excluding("", &OrderIdKey::EMPTY, &e.price_config)
            };
            let (mine, theirs) = (exposure(self.engine(i)), exposure(self.engine(j)));
            if theirs.is_finite() {
                self.engine_mut(i).sibling_exposure = theirs;
            }
            if mine.is_finite() {
                self.engine_mut(j).sibling_exposure = mine;
            }
        }
    }

    /// Arm the fixed-cadence boundary timer `kind` for the instant `at_ms` and remember that instant as the
    /// one it is SCHEDULED for ([`Self::rearm_periodic`] counts the next one from it).
    fn arm_periodic(&mut self, kind: TimerKind, at_ms: i64) {
        self.cold.periodic_due_ms[kind as usize] = at_ms;
        self.cold.timers.with(&mut self.rare, |t| t.insert(at_ms, kind));
    }

    /// Re-arm the fixed-cadence boundary timer `kind` after it fired at the boundary `now_ms`: one cadence
    /// (`tick_ms`) after the instant it was SCHEDULED for, not after the instant the boundary reached it.
    ///
    /// Counted from `now_ms` the sweep drifted by its lateness every cycle, and the lateness is not small: the
    /// wheel rounds a deadline UP to its 50 ms tick, so a boundary that arrives on the exact millisecond
    /// (an idle core woken by the waker thread, `spawn.rs`'s `waker_tick`, exactly one cadence later) finds the
    /// timer a fraction of a tick short and waits for the NEXT wake, half a cadence later again: measured on the
    /// real wheel by `risk_clock_polish.rs`'s `the_risk_clock_keeps_its_cadence_on_a_busy_and_on_an_idle_core`,
    /// an idle core ran the 30 s risk clock every 45 s. From the scheduled instant the cadence is the schedule's.
    ///
    /// A timer a whole cadence or more behind (a long stall, the first firing after a long idle) restarts from
    /// `now_ms` instead, as it always did: missed firings are skipped, never run back to back.
    fn rearm_periodic(&mut self, kind: TimerKind, tick_ms: i64, now_ms: i64) {
        let scheduled = self.cold.periodic_due_ms[kind as usize];
        let mut next = scheduled.saturating_add(tick_ms);
        if next <= now_ms {
            next = now_ms.saturating_add(tick_ms);
        }
        self.arm_periodic(kind, next);
    }

    /// Drive any timers due at `now_ms` — the ONE place the [`TimerWheel`] is advanced, at
    /// the drain-loop boundary (once per drain batch), NEVER per message. The caller has already
    /// gated on [`RARE_TIMERS`], so this runs only when a timer is armed (the watchdog).
    ///
    /// `now_ms` (the injected clock, read once at the boundary) is stamped onto every engine and the core clock
    /// (`stamp_clock_at`) so a fired sweep sees exactly the timestamp semantics the old per-message `Ingest::Watchdog`
    /// dispatch gave it (which stamped them at dispatch top). The next dispatched message
    /// re-stamps `now_ms` regardless, so nothing stale leaks forward. A fired [`TimerKind::StuckSweep`]
    /// runs the unchanged [`Self::sweep_stuck_orders`] and re-arms the next sweep one tick after the instant it
    /// was SCHEDULED for ([`Self::rearm_periodic`], as every fixed-cadence timer here), or at `now + tick` when
    /// it is a whole tick behind (skipping missed ticks rather than bursting catch-up sweeps after a long idle).
    ///
    /// **Every arm's WORK runs under the panic policy on its own** (`CoreThread::run_guarded`), and its re-arm
    /// outside it: a panic in one sweep enters the safe state, that sweep keeps its cadence, and the arms still due
    /// in this advance still run. One guard around the loop would have dropped them all, the self-re-arming
    /// protections (the dead-man sweeps, the stuck-order sweep, the risk clock) for the core's life.
    pub(crate) fn drive_due_timers(&mut self, now_ms: i64) {
        self.cold.due_timers.clear();
        let cold = &mut *self.cold;
        cold.timers.with(&mut self.rare, |t| t.advance(now_ms, &mut cold.due_timers));
        if self.cold.due_timers.is_empty() {
            return;
        }
        // the core clock too (`CoreThread::core_clock`), which every order a fired arm places is born on
        self.stamp_clock_at(now_ms);
        // Several held orders' timers can fall due in one advance: their releases run ONCE, after the
        // loop, so they go out in release-time order and at most one price poll is re-armed.
        let mut release_due = false;
        // pop (Copy) so we never borrow the buffer while acting on `self` in the loop body
        while let Some(kind) = self.cold.due_timers.pop() {
            match kind {
                TimerKind::Release => release_due = true,
                TimerKind::Funding => self.run_guarded(|core| core.settle_due_funding(now_ms)),
                TimerKind::StepAwaiting => self.run_guarded(|core| core.say_waiting_steps(now_ms)),
                TimerKind::StuckSweep => {
                    self.run_guarded(|core| {
                        core.sweep_stuck_orders();
                        // ...and its sibling for a cancel or modify past the order's accept.
                        core.sweep_unanswered_commands();
                        // The venues' parked "nothing to reduce" claims become held divergences here, on
                        // this cold clock (`hold_nothing_to_reduce` says why not on the fold).
                        core.hold_nothing_to_reduce();
                        // ...and so do the fills the accounts refused as unproven (`hold_unproven_fills`).
                        core.hold_unproven_fills();
                        // The operator's core-held stops: clear one whose position went away, re-arm one
                        // whose close failed, age the holds of the restored ones (`core_held.rs`).
                        core.sweep_core_held_stops(now_ms);
                    });
                    // re-arm the self-rescheduling cadence timer for the next boundary
                    self.rearm_periodic(TimerKind::StuckSweep, self.cold.watchdog_tick_ms, now_ms);
                }
                TimerKind::EquitySample => {
                    self.run_guarded(|core| core.sample_equity(now_ms));
                    // Re-arm only while still open — a fire that closed the LAST position on this
                    // exact tick (sample_equity ran with it still counted, one final honest sample)
                    // must not keep sampling a flat book afterward. `maintain_equity_timer`'s own
                    // disarm branch (checked at every boundary) is the OTHER route to
                    // `equity_timer = None`; this is the self-rescheduling twin for the still-open
                    // case, mirroring `TimerKind::StuckSweep`'s re-arm just above. A day this fires
                    // with `equity_sample` unset would mean a config mutated after spawn (not
                    // possible today — no setter exists) — the `if let` simply skips the re-arm
                    // rather than assuming `Some`, the same defensive style `sweep_stuck_orders`
                    // uses for `submit_ack_timeout`.
                    if let Some(interval) = self.hot.config.equity_sample {
                        if self.any_position_open() {
                            let at = now_ms.saturating_add(interval.as_millis() as i64);
                            let id = self
                                .cold
                                .timers
                                .with(&mut self.rare, |t| t.insert(at, TimerKind::EquitySample));
                            self.cold.equity_timer = Some(id);
                        } else {
                            self.cold.equity_timer = None;
                        }
                    }
                }
                TimerKind::StateSave => {
                    self.run_guarded(Self::save_all_strategy_state);
                    // Re-arm only while a mount still exists — mirrors `TimerKind::EquitySample`'s
                    // re-arm just above, substituting `has_any_mount()` for `any_position_open()`
                    // (this timer's one deliberate difference: durable strategy state matters flat
                    // or not, so it never gates on open positions). `maintain_state_save_timer`'s
                    // own disarm branch (checked at every boundary) is the OTHER route to
                    // `state_save_timer = None`. The `if let` mirrors the same defensive
                    // not-necessarily-`Some` style as the `EquitySample` arm above.
                    if let Some(interval) = self.hot.config.state_save {
                        if self.hot.config.state_dir.is_some() && self.has_any_mount() {
                            let at = now_ms.saturating_add(interval.as_millis() as i64);
                            let id = self
                                .cold
                                .timers
                                .with(&mut self.rare, |t| t.insert(at, TimerKind::StateSave));
                            self.cold.state_save_timer = Some(id);
                        } else {
                            self.cold.state_save_timer = None;
                        }
                    }
                }
                TimerKind::DeadManSweep => {
                    // Evaluate the dead-man's switch (trip / re-arm) at this boundary, then
                    // unconditionally re-arm the next sweep — like `StuckSweep`, the switch has no
                    // disarm condition (once armed it watches for the core's whole life). The trip
                    // itself (cancel-all / HALT) lives in `sweep_deadman`.
                    self.run_guarded(|core| core.sweep_deadman(now_ms));
                    self.rearm_periodic(TimerKind::DeadManSweep, self.cold.deadman_tick_ms, now_ms);
                }
                TimerKind::LinkDeadManSweep => {
                    // Evaluate the CONNECTION-state dead-man (M13) at this boundary, then
                    // unconditionally re-arm — like `DeadManSweep`, this switch has no disarm
                    // condition. The trip itself (the venue-scoped cancel / HALT) lives in
                    // `sweep_link_deadman`.
                    self.run_guarded(|core| core.sweep_link_deadman(now_ms));
                    self.rearm_periodic(
                        TimerKind::LinkDeadManSweep,
                        self.cold.link_deadman_tick_ms,
                        now_ms,
                    );
                }
                TimerKind::RiskClockSweep => {
                    // Margin call + drawdown latch + mount budgets for every live engine, then re-arm
                    // unconditionally (no disarm condition, like the sweeps above). The sweep reaches
                    // `append_margin_call_liquidate(..).expect("journal append")` and a venue client;
                    // each of its stages has a guard of its own (`clock_stage`), and this one is the rest.
                    self.run_guarded(|core| core.sweep_risk_clock(now_ms));
                    self.rearm_periodic(
                        TimerKind::RiskClockSweep,
                        self.cold.price_only_tick_ms,
                        now_ms,
                    );
                }
                TimerKind::GtdSweep => {
                    // Managed good-till-date expiry (core-ergonomics): cancel every resting order
                    // whose deadline has passed, then unconditionally re-arm — like `StuckSweep`
                    // this sweep has no disarm condition (once armed it runs for the core's life).
                    self.run_guarded(|core| core.sweep_gtd_expiry(now_ms));
                    self.rearm_periodic(TimerKind::GtdSweep, self.cold.gtd_tick_ms, now_ms);
                }
                TimerKind::PortfolioSnapshot => {
                    // Periodic compact equity/positions journal record (core-ergonomics). Re-arms
                    // unconditionally, like the sweeps above; `write_portfolio_snap` itself no-ops
                    // when no journal is open (defensive — the arm condition already requires one).
                    self.run_guarded(|core| core.write_portfolio_snap(now_ms));
                    self.rearm_periodic(
                        TimerKind::PortfolioSnapshot,
                        self.cold.portfolio_snap_tick_ms,
                        now_ms,
                    );
                }
                TimerKind::InflightConfirm => {
                    // FAST in-flight confirm (recon path-to-superset, F1-A): reject-free re-query of
                    // orders stuck pre-ack in the `[inflight_confirm, submit_ack_timeout)` band, then
                    // unconditionally re-arm — like `StuckSweep` this sweep has no disarm condition
                    // (once armed it runs for the core's life).
                    self.run_guarded(|core| core.sweep_inflight_confirms(now_ms));
                    self.rearm_periodic(
                        TimerKind::InflightConfirm,
                        self.cold.inflight_confirm_tick_ms,
                        now_ms,
                    );
                }
                TimerKind::ExposurePair => {
                    // The lane twin's shared account-exposure ceiling: refresh each partner's figure,
                    // then re-arm unconditionally (no disarm condition, like the sweeps above).
                    self.run_guarded(Self::refresh_exposure_pairs);
                    let at = now_ms.saturating_add(EXPOSURE_PAIR_TICK_MS);
                    self.cold
                        .timers
                        .with(&mut self.rare, |t| t.insert(at, TimerKind::ExposurePair));
                }
            }
        }
        if release_due {
            self.run_guarded(|core| core.release_due(now_ms));
        }
    }

    /// Append ONE compact portfolio observation to the write-ahead journal (core-ergonomics) —
    /// COLD path only, called from the [`TimerKind::PortfolioSnapshot`] arm of
    /// [`Self::drive_due_timers`], never the per-message fold. See
    /// [`CoreConfig::portfolio_snapshot_interval`] for WHY the journal is the sink.
    ///
    /// Reads the same equity source the sampler and `CoreSnapshot` use (resolver-priced
    /// [`vike_execution::Engine::resolved_equity`] under [`CoreConfig::price_config`], at each
    /// engine's own seed — the one-price law) and every OPEN position, in `Account` insertion
    /// order. A no-op when no journal is open (defensive: the arm condition already requires one).
    ///
    /// BEST-EFFORT: a write error is logged and swallowed rather than `expect`ed. Unlike the
    /// write-ahead command appends — where a lost record would break replay — this record is a
    /// replay-neutral observation, so losing one must not take a live trading core down. It also
    /// deliberately does NOT bump `journaled_since_snap`: that counter paces the REPLAY-BASE `Snapshot`
    /// cadence, which should stay a function of folded commands, not of an observation timer.
    pub(crate) fn write_portfolio_snap(&mut self, now_ms: i64) {
        if self.cold.journal.is_none() {
            return;
        }
        let config = self.hot.config.price_config;
        let mut venues = Vec::with_capacity(self.hot.extra_engines.len() + 1);
        let mut positions = Vec::new();
        for index in 0..=self.hot.extra_engines.len() {
            let seed = self.seed_of(index);
            let engine = self.engine(index);
            // A coin ledger's money in the account's currency, as published (decision 0258).
            let usd = engine.account_money(&config);
            venues.push(vike_journal::PortfolioSampleVenue {
                venue: engine.venue,
                // ⚠ `resolved_equity`, deliberately UNCAPPED by
                // `vike_config::Policy::sizing_equity_max`: this is a RECORD of what the account
                // held, not a decision made against it. A journal that wrote the operator's ceiling
                // instead of the account's equity would read an incident review the number it was
                // configured with rather than the number that existed.
                equity: engine.resolved_equity(seed, &config),
                balance: usd(engine.account.balance),
                realized_pnl: usd(engine.account.realized_pnl),
            });
            for ((key, side), p) in engine.account.positions.iter() {
                if p.size == 0.0 {
                    continue;
                }
                positions.push(vike_model::AccountVenuePosition {
                    venue: key.venue,
                    symbol: key.symbol,
                    position_side: *side,
                    size: p.size,
                    average_price: p.average_price,
                });
            }
        }
        let sample = vike_journal::PortfolioSample { timestamp: now_ms, venues, positions };
        if let Some(journal) = self.cold.journal.get_mut()
            && let Err(e) = journal.append_portfolio_snap(now_ms, &sample)
        {
            tracing::warn!(
                target: "vike_journal",
                error = %e,
                "failed to append periodic portfolio snapshot (best-effort)"
            );
        }
    }

    /// True while ANY engine (primary + extras) holds an open position — the equity sampler's
    /// arm/disarm gate (portfolio-observer PR-3). A CLOSED position leaves a ZERO-SIZE entry in
    /// `account.positions` that is never removed (the map is keyed by `(venue, symbol,
    /// position_side)` for the engine's whole life), so this tests `.size != 0.0`, NEVER
    /// emptiness of the map itself — `positions.is_empty()` would never go true again after the
    /// first fill and the sampler would sample forever.
    pub(crate) fn any_position_open(&self) -> bool {
        self.hot.engine.account.positions.values().any(|p| p.size != 0.0)
            || self
                .hot
                .extra_engines
                .iter()
                .any(|(_, e)| e.account.positions.values().any(|p| p.size != 0.0))
    }

    /// Arm/disarm the equity-sample timer (portfolio-observer PR-3) at the drain-loop boundary —
    /// the SAME boundary [`Self::drive_due_timers`] advances at, never the per-message fold.
    /// Called only when `config.equity_sample` is `Some` (see the call site in [`Self::run`]).
    /// While ANY position is open ([`Self::any_position_open`]) a self-rescheduling
    /// [`TimerKind::EquitySample`] stays armed at `interval`; the instant the book goes flat the
    /// still-armed timer is cancelled, so a flat account samples nothing until it opens again.
    pub(crate) fn maintain_equity_timer(&mut self, now_ms: i64) {
        let Some(interval) = self.hot.config.equity_sample else { return };
        let open = self.any_position_open();
        match (self.cold.equity_timer, open) {
            (None, true) => {
                let at = now_ms.saturating_add(interval.as_millis() as i64);
                let id = self
                    .cold
                    .timers
                    .with(&mut self.rare, |t| t.insert(at, TimerKind::EquitySample));
                self.cold.equity_timer = Some(id);
            }
            (Some(id), false) => {
                self.cold.timers.with(&mut self.rare, |t| t.cancel(id));
                self.cold.equity_timer = None;
            }
            _ => {} // (None, false): stays disarmed; (Some, true): stays armed, nothing to do
        }
    }

    /// True while at least one strategy mount is live — the state-save timer's arm gate
    /// (portfolio-observer PR-4 T3), mirroring [`Self::any_position_open`]'s role for the equity
    /// sampler. A mount slot is `None` only transiently, mid-panic, during the take/replace dance
    /// around a strategy call (see e.g. [`Self::step_mount_hook_any`]) — by the time this runs (the
    /// drain-loop boundary, after every dispatch in the batch has returned its mount), every slot
    /// is back to `Some` in the normal case, so this simply mirrors the same permissive
    /// `slot.is_some()` read the save-on-stop loop already uses.
    fn has_any_mount(&self) -> bool {
        self.hot.mounts.iter().any(|m| m.is_some())
    }

    /// Arm/disarm the state-save timer (portfolio-observer PR-4 T3) at the drain-loop boundary —
    /// the SAME boundary [`Self::drive_due_timers`] advances at, never the per-message fold.
    /// Called only when `config.state_save` is `Some` (see the call site in [`Self::run`]).
    /// Mirrors [`Self::maintain_equity_timer`] almost exactly; the one deliberate difference is
    /// the arm condition: while [`Self::has_any_mount`] is true AND [`CoreConfig::state_dir`] is
    /// also configured (there is nothing to persist to otherwise), a self-rescheduling
    /// [`TimerKind::StateSave`] stays armed at `interval` — NOT additionally gated on any
    /// position being open, unlike the equity sampler: a strategy's durable state (a breaker's
    /// trip count, an A-S accumulator, ...) matters whether the book is flat or not. The instant
    /// every mount is gone (or `state_dir` was never set) the still-armed timer is cancelled.
    pub(crate) fn maintain_state_save_timer(&mut self, now_ms: i64) {
        let Some(interval) = self.hot.config.state_save else { return };
        let armable = self.hot.config.state_dir.is_some() && self.has_any_mount();
        match (self.cold.state_save_timer, armable) {
            (None, true) => {
                let at = now_ms.saturating_add(interval.as_millis() as i64);
                let id =
                    self.cold.timers.with(&mut self.rare, |t| t.insert(at, TimerKind::StateSave));
                self.cold.state_save_timer = Some(id);
            }
            (Some(id), false) => {
                self.cold.timers.with(&mut self.rare, |t| t.cancel(id));
                self.cold.state_save_timer = None;
            }
            _ => {} // (None, false): stays disarmed; (Some, true): stays armed, nothing to do
        }
    }

    /// Save every live mount's durable-state sidecar RIGHT NOW (portfolio-observer PR-4 T3):
    /// the SAME per-mount save loop `run()`'s clean-shutdown teardown uses (T2), factored out
    /// here so BOTH the shutdown save and the periodic [`TimerKind::StateSave`] fire share this
    /// one code path (DRY) instead of two copies drifting apart. For each live mount (indexed, so
    /// a slot left `None` by an earlier panicked strategy call can't shift the `mount_ids`
    /// alignment for the mounts after it — see [`CoreHot::mount_ids`]): `Strategy::save_state` runs
    /// under the same `catch_unwind` guard as every other strategy-hook call site in this file
    /// (arbitrary user code, must not be able to unwind past this call, still less kill the
    /// "th-core" thread mid-fire and skip every mount sequenced after the panicking one); `Some`
    /// writes the sidecar via `write_state_atomic`, `None` skips that mount, and a write/panic
    /// error is logged and swallowed — best-effort, must never panic or block the caller (the
    /// shutdown teardown relies on that same guarantee). Gated on `config.state_dir` being
    /// `Some` — the caller in `run()`'s teardown re-checks this itself first so it can also skip
    /// calling this at all when disabled, and [`Self::maintain_state_save_timer`]'s own arm
    /// condition already guarantees `state_dir` is `Some` by the time the timer ever fires — but
    /// this method re-checks anyway so it is safe to call unconditionally, matching the
    /// defensive style [`Self::sweep_stuck_orders`] uses for `submit_ack_timeout`. Takes no
    /// timestamp (review cleanup, T6): the sidecar format carries no save timestamp, so there was
    /// nothing for one to feed — an earlier `_now_ms` parameter was dropped as functionally
    /// inert, and with it the teardown call site's clock read that existed solely to supply it.
    pub(crate) fn save_all_strategy_state(&mut self) {
        let Some(dir) = self.hot.config.state_dir.as_ref() else { return };
        for (i, slot) in self.hot.mounts.iter().enumerate() {
            let Some(mount) = slot else { continue };
            let mount_id = self.hot.mount_ids.slot_name(i);
            let v = match catch_unwind(AssertUnwindSafe(|| mount.strategy.save_state())) {
                Ok(Some(v)) => v,
                Ok(None) => continue,
                Err(payload) => {
                    tracing::warn!(
                        target: "vike_core::strategy_state",
                        mount_id = %mount_id,
                        reason = %payload_text(&*payload),
                        "strategy save_state panicked (best-effort, continuing)"
                    );
                    continue;
                }
            };
            let sidecar = vike_journal::strategy_state::state_path(dir, mount_id);
            if let Err(e) = vike_journal::strategy_state::write_state_atomic(&sidecar, &v) {
                tracing::warn!(
                    target: "vike_core::strategy_state",
                    mount_id = %mount_id,
                    error = %e,
                    "failed to save strategy state sidecar (best-effort)"
                );
            }
        }
    }

    /// Readiness-gate boundary probe (portfolio-observer PR-4 T5): while [`CoreConfig::readiness_gate`]
    /// is on (see the call site in [`Self::run`]), check every still-[`MountState::Pending`] mount's
    /// (venue, symbol) against its ENGINE'S OWN `PriceBoard` and flip it to [`MountState::Ready`] the
    /// moment EITHER side resolves (long OR short — either quote/mark/trade/bar-close side pricing is
    /// enough to trust the symbol, mirroring the sampler's own "priced" definition). Unlike the
    /// equity-sample/state-save timers this has no cadence of its own and is not timer-wheel-driven:
    /// it just re-walks the still-Pending subset on every boundary pass, using [`CoreConfig::price_config`]
    /// — the SAME resolver knobs [`Self::sample_equity`] and `snapshot::build` already price
    /// through, so "priced" means one consistent thing everywhere. Nothing ever flips a mount back to
    /// `Pending`, so the leading `contains(&Pending)` check short-circuits to O(1) the moment every
    /// mount has traded at least once — a long-running gated core does not keep re-resolving prices
    /// for mounts that are already trading. A mount slot that is transiently `None` (mid strategy-hook dispatch) is
    /// skipped rather than panicking — this boundary never runs from inside that window in practice
    /// (see [`Self::has_any_mount`]'s doc for why), so this is defensive, not a normal-path filter.
    pub(crate) fn maintain_mount_readiness(&mut self, now_ms: i64) {
        if !self.hot.mount_states.contains(&MountState::Pending) {
            return;
        }
        let config = self.hot.config.price_config;
        for i in 0..self.hot.mounts.len() {
            if self.hot.mount_states[i] != MountState::Pending {
                continue;
            }
            let Some(m) = self.hot.mounts[i].as_ref() else { continue };
            // The MOUNT's own engine, like every other per-mount read — a readiness verdict about
            // account `ALT`'s mount is a question about `ALT`'s price board. The two answers agree
            // today (`CoreThread::mirror_venue_price` puts every venue price on every engine of the
            // exchange), and this is spelled the structural way so that stays a property of the
            // mirror rather than something this lane depends on silently.
            let engine_index = self.mount_engine(i);
            let pb = &self.engine(engine_index).price_board;
            let key = vike_model::InstrumentKey::new(m.venue, &m.symbol);
            let ready =
                !matches!(pb.resolve(key, true, now_ms, &config), PriceBoardResolution::Missing)
                    || !matches!(
                        pb.resolve(key, false, now_ms, &config),
                        PriceBoardResolution::Missing
                    );
            if ready {
                self.hot.mount_states[i] = MountState::Ready;
                // the mount's published row says it (`MountView::ready`): the price that made it ready may have marked
                // only the prices moved, or nothing at all (`tick_rows.rs`' `PricedPairs`)
                self.hot.dirty = true;
            }
        }
    }

    /// Build one [`MountView`] per live mount slot (portfolio-observer PR-4 T5) — the snapshot's
    /// per-mount readiness view, read by [`Self::publish`] — PLUS the trailing
    /// [`vike_execution::MountViewKind::Residual`] row (gap E) whenever at least one mount exists.
    /// NOT a cold path: publish runs per event on a sporadic feed, so this runs inside the gated
    /// core hop (the ⚠ note on `params` below says why the gated harnesses never reach its
    /// per-mount work) — but only when [`Self::published_mount_rows`] could not vouch for the list
    /// the previous publish carried (`mount_rows.rs`), so a publish that changed no row skips the
    /// build, its allocations and the copy into the snapshot. This stays the REFERENCE build: what
    /// a rebuild produces and what the tests hold every published list equal to.
    /// A transiently-taken slot (mid strategy-hook dispatch) is skipped rather than
    /// panicking, for the same reason [`Self::maintain_mount_readiness`]'s doc gives (publish never
    /// runs from inside that window in practice).
    pub(crate) fn mount_views(&self) -> Vec<MountView> {
        // A mount-free core builds NOTHING and allocates nothing: the three gated latency harnesses
        // run exactly so, and a `with_capacity` below would malloc and free one 680-byte row per
        // publish on the gated hop. (The residual row is appended only when a mount row exists, so
        // the empty answer is the same one the unsized build always gave.)
        if self.hot.mounts.is_empty() {
            return Vec::new();
        }
        // Sized up front otherwise: one row per slot at most, plus the residual row below. Without
        // the hint `collect` over a `filter_map` starts empty and regrows as it fills. This `Vec` is
        // then copied once into the `Arc<[MountView]>` that `published_mount_rows` caches and
        // publishes (`mount_rows.rs`), so the capacity set here is NOT the published one: the hint
        // only saves regrowth while building.
        let mut views: Vec<MountView> = Vec::with_capacity(self.hot.mounts.len() + 1);
        views.extend((0..self.hot.mounts.len()).filter_map(|i| {
            let m = self.hot.mounts[i].as_ref()?;
            // steal/core-per-mount-budget: surface the resolver-priced per-mount attribution +
            // budget on the read-only view (at every publish — per event on a sporadic feed). A
            // mount that never filled reports all-zero valuation and its `budget`/`latched`
            // straight from the runtime state.
            let (position, realized_pnl, unrealized_pnl, notional) = self.mount_valuation(i);
            Some(MountView {
                kind: vike_execution::MountViewKind::Mount,
                // `Copy`s of the slot's typed names, nothing allocated: its interned id, its venue, its symbol and
                // interval as typed where the mounts changed.
                mount_id: self.hot.mount_ids.slot(i),
                venue: Some(m.venue),
                symbol: self.mount_symbol(i).unwrap_or_default(),
                interval: self.mount_interval(i),
                ready: self.hot.mount_states[i] == MountState::Ready,
                position,
                realized_pnl,
                unrealized_pnl,
                notional,
                budget: self.cold.mount_budget[i],
                latched: self.hot.mount_latched[i],
                stopped: self.mount_is_stopped(i),
                // The live-params READ (on this function's publish path, above): ask the
                // strategy what it is CURRENTLY tuned to, so a re-tune is visible instead of the
                // boot config being replayed forever. `Strategy::params` takes `&self` like
                // `save_state`, so no take/replace dance is needed and a transiently-taken slot
                // was already skipped by the `as_ref()?` above. `None` for a strategy that
                // publishes none — the trait default, and the same set of mounts
                // `Command::UpdateParams` can address.
                //
                // ⚠ WHY THIS IS FREE TO THE LATENCY GATE, stated structurally so the next
                // reader need not re-run an A/B to find out. This is a per-mount struct copy at
                // the publish cadence — and publish fires PER EVENT when the core goes idle
                // (`crates/vike-core/CLAUDE.md`), so "per publish" is not automatically cheap
                // and the question is a fair one. The answer is that the three GATED harnesses
                // never reach this line at all: `crates/vike-core/tests/runtime_latency.rs`'s
                // `run_core_hop` builds its `CoreConfig` with `..CoreConfig::default()` and
                // never sets `strategy`, so `baseline`/`journal`/`journal-snap` all run with
                // `strategy: None` — `self.hot.mounts` is EMPTY, this closure is invoked zero times,
                // and no ceiling in that file can see this work. The mounted variants that DO
                // pay it (`book-hop-*-mounted`) carry no ceilings, deliberately.
                //
                // That argument holds regardless of box load, which is why it is written here
                // rather than replaced by a measurement: an A/B on a busy the CI box lane could not
                // settle it (measured 2026-09-07 at load 11→59 on 32 cores, where `origin/main`
                // itself failed the `journal-snap` max gate and sibling variants ranked in
                // opposite directions). If a future implementor's `params()` stops being a plain
                // struct copy, this fill needs a change gate — see `Strategy::params`' doc.
                //
                // Since the mount-row reuse (`mount_rows.rs`) the SAME argument covers the
                // per-publish `params()` call the reuse check makes on every mount: that call and
                // its compare are what a publish with an unchanged list pays instead of this fill.
                params: m.strategy.params(),
                // A mount's figures are in its own account's money; only a Residual row names a group.
                currency: vike_execution::Interned::default(),
                // Its declared legs, built cold (`rebuild_leg_values`): a refcount bump, `None` for
                // a mount that declares none.
                legs: self.cold.mount_leg_rows.get(i).cloned().flatten(),
            })
        }));
        // Multi-mount durability (gap E): close the ledger with the RESIDUAL row, so
        // `Σ (mount rows) + residual == account realized (net of fees)` is a checkable invariant
        // instead of a silent discrepancy. Only when a mount exists — a mount-free core publishes an
        // empty `mounts` vec exactly as before.
        if !views.is_empty() {
            let mounts = views.len();
            let residual = self.mount_residual_view(&views, self.residual_group());
            views.push(residual);
            // A node with several currency groups closes each group's ledger on a row of its own
            // (decision 0183, item 13): the primary's is the row above, every other group follows in the
            // order its first engine appears. A node of one currency pushes nothing more.
            if self.cold.ledger_mixed {
                for group in self.other_residual_groups() {
                    let row = self.mount_residual_view(&views[..mounts], Some(group));
                    views.push(row);
                }
            }
        }
        views
    }

    /// The currency groups of the engines other than the Residual row's own ([`Self::residual_group`]), each
    /// once, in the order an engine of it first appears. Allocation-free (a tombstone's group counts, as it
    /// does in [`Self::account_net_realized_in`]). Meaningful only while [`CoreCold::ledger_mixed`]: a node of one
    /// currency yields nothing.
    pub(crate) fn other_residual_groups(
        &self,
    ) -> impl Iterator<Item = vike_execution::Interned> + '_ {
        let primary = self.live_primary_currency();
        (0..=self.hot.extra_engines.len()).filter_map(move |i| {
            let key = self.engine(i).ledger_currency_key();
            (key != primary && (0..i).all(|j| self.engine(j).ledger_currency_key() != key))
                .then_some(key)
        })
    }

    /// `Account` realized PnL NET of commissions, summed over the engines of the currency group `group` (`None` =
    /// every engine) in registration order — the account side of that group's residual row. One function for
    /// the rebuild ([`Self::mount_residual_view`]) and the reuse check (`mount_rows.rs`'s
    /// `mount_rows_unchanged`), so the two cannot add the engines in different orders.
    ///
    /// ONE currency (decision 0183, item 13): the Residual row of a node whose engines are in several groups is
    /// asked once per group ([`Self::residual_group`] for the primary's, [`Self::other_residual_groups`] for the
    /// others), and [`Self::mount_residual_view`] / `mount_rows_unchanged` attribute only the mounts that trade
    /// in that group, so a row never adds a EUR figure to a dollar one. A node of one currency (`None`) sums
    /// every engine, as it did.
    pub(crate) fn account_net_realized_in(&self, group: Option<vike_execution::Interned>) -> f64 {
        let mut account_net = 0.0;
        for index in 0..=self.hot.extra_engines.len() {
            if group.is_some_and(|g| self.engine(index).ledger_currency_key() != g) {
                continue;
            }
            let a = &self.engine(index).account;
            // A coin ledger's figures as published, in the account's currency (decision 0258).
            let usd = self.engine(index).account_money(&self.hot.config.price_config);
            account_net += usd(a.realized_pnl) - usd(a.commissions_paid);
        }
        account_net
    }

    /// The currency group the Residual row is in: `None` (every engine) on a node of one currency, else the
    /// primary group's key ([`Self::live_primary_currency`]).
    pub(crate) fn residual_group(&self) -> Option<vike_execution::Interned> {
        self.cold.ledger_mixed.then(|| self.live_primary_currency())
    }

    /// Whether mount `i` trades on an engine of the Residual row's `group` (`None` = every mount).
    pub(crate) fn mount_in_residual_group(
        &self,
        i: usize,
        group: Option<vike_execution::Interned>,
    ) -> bool {
        group.is_none_or(|g| self.engine(self.mount_engine(i)).ledger_currency_key() == g)
    }

    /// The account-vs-mounts RESIDUAL row (gap E) — see [`vike_execution::MountViewKind::Residual`]
    /// for what it means and why it exists.
    ///
    /// `account realized NET of fees`, summed over the primary engine + every extra engine (a
    /// cross-venue core folds one `Account` per venue), MINUS the sum of the mount rows already
    /// built — which are themselves net (`mount_valuation` returns `realized_pnl - commissions_paid`). Both
    /// sides therefore use ONE definition of "realized", so the invariant is exact rather than
    /// approximately right. Funding is deliberately NOT in either side: it is booked separately from
    /// fill PnL and belongs to no mount by construction.
    ///
    /// Runs at every publish, alongside the rest of `mount_views` — per event on a sporadic feed,
    /// so inside the gated core hop: O(engines + mounts) of pure arithmetic, and only when at
    /// least one mount exists.
    ///
    /// `group` is the currency group the row closes (`None` = every engine, a node of one currency): the
    /// primary's from [`Self::residual_group`], then one more row per other group
    /// ([`Self::other_residual_groups`]), each adding only the accounts and the mounts that trade there.
    fn mount_residual_view(
        &self,
        mounts: &[MountView],
        group: Option<vike_execution::Interned>,
    ) -> MountView {
        let account_net = self.account_net_realized_in(group);
        let attributed: f64 = match group {
            None => mounts.iter().map(|m| m.realized_pnl).sum(),
            // Several currencies: the rows are the live mount slots in order, so pair them with their slot
            // to keep the mounts that trade in the primary group only (an arithmetic mirror of the reuse
            // check in `mount_rows.rs`).
            group => (0..self.hot.mounts.len())
                .filter(|&i| self.hot.mounts[i].is_some())
                .zip(mounts)
                .filter(|(i, _)| self.mount_in_residual_group(*i, group))
                .map(|(_, m)| m.realized_pnl)
                .sum(),
        };
        MountView {
            kind: vike_execution::MountViewKind::Residual,
            mount_id: vike_model::MountId::default(),
            venue: None,
            symbol: vike_marketdata::Symbol::default(),
            interval: None,
            ready: true,
            position: 0.0,
            realized_pnl: account_net - attributed,
            unrealized_pnl: 0.0,
            notional: 0.0,
            budget: None,
            latched: false,
            stopped: false,
            // No strategy behind this row to ask — it is account-wide, not a mount.
            params: None,
            currency: group.unwrap_or_default(),
            legs: None,
        }
    }

    /// Fire one equity-sample batch (portfolio-observer PR-3): COLD path only, called from the
    /// [`TimerKind::EquitySample`] arm in [`Self::drive_due_timers`], never the per-message fold.
    /// Resolves each engine's equity through the SAME `resolve_equity` PR-2's `CoreSnapshot`
    /// build uses (`config.price_cfg`), notes EVERY open position's priced/missing state on that
    /// engine's OWN `PriceBoard` (the warn-once wiring `resolve_equity`'s doc comment deferred to
    /// this sampler — `Missing` arms the per-venue warn-once set, `Priced` clears it so a symbol
    /// that recovers doesn't sit stuck in the missing set forever), and pushes one row per engine, its
    /// account's series (primary then extras, registration order; `vike_model::EquitySeries`), plus a
    /// `"TOTAL"` cross-venue row (the SAME
    /// `compensated_sum` laws as `CoreSnapshot::equity_total`) into the reusable `equity_rows` buffer —
    /// cleared and refilled every fire so steady-state sampling allocates nothing beyond the
    /// per-position `note()` key scratch below. Calls `config.on_equity_sample` with the finished
    /// slice when a sink is set.
    pub(crate) fn sample_equity(&mut self, now_ms: i64) {
        let config = self.hot.config.price_config;
        self.cold.equity_rows.clear();
        for index in 0..=self.hot.extra_engines.len() {
            let seed = self.seed_of(index);
            // ⚠ `resolve_equity`, so this row is UNCAPPED by
            // `vike_config::Policy::sizing_equity_max` — an OBSERVATION of the account, like the
            // portfolio snap above it and the `CoreSnapshot` display below. The GUI's equity curve
            // and the `on_equity_sample` callback must show what the wallet holds; the ceiling is a
            // bound on what may be spent against it, not a restatement of it.
            let re = self.engine(index).resolve_equity(seed, &config);
            // Missing/recovery bookkeeping (deferred from PR-2's `resolve_equity` doc comment,
            // completed here): `note()` needs (venue, symbol), which `PriceBoardPosition` does not
            // carry — re-derive it from `account.positions`' keys, in the SAME insertion order
            // `resolve_equity` walked them. Collected into an owned Vec BEFORE the `&mut`
            // `note()` calls below so the immutable `engine(index)` read and the mutable
            // `engine_mut(index)` write never overlap. EVERY open position is `note()`d exactly once
            // per sample, Missing or Priced — the dummy `px: 0.0`/`ts: now_ms` on the Priced arm
            // are harmless since `note()`'s `PriceBoardResolution::Priced { .. }` match arm ignores every
            // field but the variant itself; the real `source` is threaded through for
            // cleanliness even though `note()` doesn't read it.
            let keys: Vec<vike_model::InstrumentKey> =
                self.engine(index).account.positions.keys().map(|(key, _side)| *key).collect();
            for (rp, key) in re.per_position.iter().zip(keys.iter()) {
                let res = match rp.mark_source {
                    Some(source) => {
                        PriceBoardResolution::Priced { price: 0.0, source, timestamp: now_ms }
                    }
                    None => PriceBoardResolution::Missing,
                };
                self.engine_mut(index).price_board.note(*key, &res);
            }
            // A coin ledger's realized PnL in the account's currency, like its equity (decision 0258).
            let engine = self.engine(index);
            let realized = engine.account_money(&config)(engine.account.realized_pnl);
            self.cold.equity_rows.push(EquitySample {
                timestamp: now_ms,
                // One series per ACCOUNT (the owner, 2026-12-11): a default account writes the bare venue word it
                // always wrote, a labelled one its routing key's word, so two accounts of one venue share none.
                venue: vike_model::EquitySeries::Account(engine.route_key),
                equity: re.equity,
                realized,
                unrealized: re.unrealized_total,
                missing_prices: re.missing,
            });
        }
        // The TOTAL row adds one currency's figures only: the PRIMARY group, the first LIVE
        // engine's (decision 0183, item 13; each engine's own row above is in its own currency). With every engine in one group
        // (every node today) the filter passes every row and these are the folds they were, and no other
        // row is pushed. A node with other groups keeps `TOTAL` as the primary's whole-account curve (so
        // it stays continuous when an account in another currency joins) and writes one `TOTAL_<CCY>` row
        // per other group, a series of its own: no stored row is a sum across currencies.
        // A group row names its currency as an `Asset` read off an engine of the group, never parsed from the key's
        // text: the dollar group (the empty key, which `ledger_label` reads USD) is `Asset::USD`, and any other key is
        // the word of its engines' `quote_asset` (`Engine::refresh_ledger_currency` derives it from that `Asset`). So
        // every group has an `Asset`, and no group's row is lost to a code none holds. `others` stays unallocated on a
        // node of one group.
        let primary_currency = self.live_primary_currency();
        let mut others: Vec<(vike_execution::Interned, vike_model::Asset)> = Vec::new();
        for i in 0..self.cold.equity_rows.len() {
            let engine = self.engine(i);
            let key = engine.ledger_currency_key();
            if key != primary_currency && !others.iter().any(|(held, _)| *held == key) {
                let code = if key.is_empty() { vike_model::Asset::USD } else { engine.quote_asset };
                others.push((key, code));
            }
        }
        let total = self.group_equity_sample(
            primary_currency,
            now_ms,
            vike_model::EquitySeries::Total,
            true,
        );
        let group_rows: Vec<EquitySample> = others
            .iter()
            .map(|&(currency, code)| {
                let series = vike_model::EquitySeries::Group(code);
                self.group_equity_sample(currency, now_ms, series, false)
            })
            .collect();
        self.cold.equity_rows.push(total);
        self.cold.equity_rows.extend(group_rows);
        if let Some(cb) = self.hot.config.on_equity_sample.as_mut() {
            cb(&self.cold.equity_rows);
        }
    }

    /// One sample row summing the per-engine rows of the currency group `currency` (`compensated_sum`, registration
    /// order). `equity_rows` holds one row per engine, in engine order, at this point of
    /// [`Self::sample_equity`]: row `i` is engine `i`'s. `missing_prices` is a COUNT, not money: the whole
    /// node's for the `TOTAL` row (`all_missing`), the group's for a group row.
    fn group_equity_sample(
        &self,
        currency: vike_execution::Interned,
        now_ms: i64,
        venue: vike_model::EquitySeries,
        all_missing: bool,
    ) -> EquitySample {
        let fold = |term: fn(&EquitySample) -> f64| {
            vike_math::summation::compensated_sum(
                self.cold
                    .equity_rows
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.engine(*i).ledger_currency_key() == currency)
                    .map(|(_, r)| term(r)),
            )
        };
        let missing_prices = self
            .cold
            .equity_rows
            .iter()
            .enumerate()
            .filter(|(i, _)| all_missing || self.engine(*i).ledger_currency_key() == currency)
            .map(|(_, r)| r.missing_prices)
            .sum();
        EquitySample {
            timestamp: now_ms,
            venue,
            equity: fold(|r| r.equity),
            realized: fold(|r| r.realized),
            unrealized: fold(|r| r.unrealized),
            missing_prices,
        }
    }
}
