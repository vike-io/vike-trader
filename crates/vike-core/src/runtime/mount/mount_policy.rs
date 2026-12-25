//! HOT: runs on every hook and fill of a usual run (`mount_is_stopped`); no split without an F0.
//! **A mount's NOT-ACTIVE POLICY, executed by the live core** (decision 0305, verdict 8; the simulator runs the same
//! decision in `vike-simulator`): when a mount's folded trading status changes (`CoreThread::refresh_status` notes
//! the change in [`CoreCold::mount_policy_due`], `trading_status.rs`), the ONE pure decision,
//! `vike_risk::not_active_policy_actions`, says what the mount's policy asks, and the drain-loop boundary
//! carries it out ([`CoreThread::run_mount_policies`], once per drained batch, never per message):
//!
//! - **`pause`** (the default, `CoreConfig::mount_not_active_policies` naming no key): the mount's own OPENING orders
//!   are cancelled once, through the path the budget latch cancels by (`CancelBatch` of the mount's attributed order
//!   client ids, so a sibling mount is untouched; a held, released or emulated one is dropped off the core's books by
//!   the same batch and told `Canceled`). An order is opening when it states no `reduce_only`
//!   (`vike_risk::PolicyActions::cancels`): the mount's reduce-only stops and a bracket's held exits stay.
//!   Its opening conditional arms are disarmed (an arm states no `reduce_only`: one is opening when it is no covered
//!   reduce of the mount's position, the drain's rule for an arm, `CoreThread::opens_on_mount`), its protective ones stay.
//! - **`stop`**: as `pause`, then the mount is STOPPED and its strategy hears `on_stop`: no hook reaches it any more
//!   (`hooks.rs`'s `step_mount_hook` and the bar, order-event and fill lanes ask [`CoreThread::mount_is_stopped`]), and
//!   whatever it sends (its `on_stop`'s orders, a sandboxed mount's late answer) meets the drain, which refuses its
//!   OPENING orders by name and lets a covered reduce through (`broker_drain.rs`'s `OpeningHold`). Only the hook is
//!   cut: its series still moves marks, fills paper, fires conditionals and feeds every input, so its book, its ledger
//!   and its slot stay true. Only the operator's `Command::ResumeMount` ([`CoreThread::resume_mount`]) runs it again,
//!   with `on_start` first (start ... stop, start ... stop); the status coming back to `Active` does not.
//! - **`keep_running`**, a link cause, a wait that lifts by itself, a return to `Active`: nothing
//!   (`vike_risk::not_active_policy_actions`).
//!
//! **The cancels are durable**: a core-held order (an emulated parent, an order held for its release, a held OTO leg)
//! ends with no venue event, so the boundary writes a `Snapshot` after the policy (or a mount's budget latch,
//! `watchdog/risk.rs`'s `latch_mount`) cancelled one (`RARE_MOUNT_SNAP_DUE`): a crash after it cannot
//! restore what the strategy was told was cancelled. A disarm journals itself.
//!
//! **The stop is durable too**: it rides every `Snapshot` (`vike_journal::JournalSnapshotMountAttribution::stopped`,
//! as the budget latch does), a stop and a resume each ask for one at the boundary, and `assemble_core` puts it back,
//! so a restart (a deploy) never runs a stopped mount again; only the operator's resume does. A mount that is NOT
//! live keeps its stop and its latch too ([`ParkedMount`]): one whose file a boot refused, a profile mount coming back
//! as a runtime one, a slot a hook's panic left empty. Each `Snapshot` carries its flags forward in a row of their own
//! ([`CoreThread::carried_mount_rows`]), until the mount returns, which takes them back
//! ([`CoreThread::take_carried_flags`]), or the operator removes it from the profile: a stop is kept while the mount's
//! policy is still `stop`, a latch while its budget is active, the latch's own rule, at a boot and at a return alike.
//! A boot also keeps a latch only for a mount the profile still names (`CoreConfig::profile_mount_ids`) or the
//! runtime-mount record brings back, and writes a `Snapshot` when it drops one, so a mount removed and later added
//! again under its id starts unlatched, a restore included. An unmount drops them.
//!
//! **The lifecycle** is the backtest's, start ... stop, start ... stop: a mount hears `on_start` before its first
//! hook (`CoreThread::ensure_mount_started`, at each hook lane), at the boot or at a runtime mount alike, as a
//! backtest's strategy hears it before its first bar; a resume hands it `on_start` again. A stopped mount hears none.
//! A mount whose first hook would be a BAR starts at that moment's OPEN, before its fills at the open and before the
//! bar joins its series ([`CoreThread::start_moment_hearers`], ruling В6 «а» of 2026-12-01): its `on_start`
//! reads no bar of the moment and its orders fill at that bar's open, as the backtest's start before its first step.
//! One started by an earlier hook (a quote, a fill) keeps that start.
//!
//! The policy only NARROWS: nothing here sets a `TradingState` or admits an order, and nothing closes a position. A
//! replay core runs no policy and no hook (its tables come from the `Snapshot` above).

use super::*;
use vike_model::{NotActivePolicy, TradingStatus};
use vike_risk::{PolicyActions, not_active_policy_actions};

/// The flags a mount that is NOT live keeps until it returns (the module doc): parked at the boot for a journaled
/// mount the core does not run (its latch only while the profile names it), beside `pending_owners`, and carried by
/// every `Snapshot`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ParkedMount {
    /// Its not-active policy `stop` had stopped it.
    pub(crate) stopped: bool,
    /// Its budget latch was spent.
    pub(crate) latched: bool,
}

/// One mount slot's policy, whether it stopped the mount and whether the mount heard `on_start`, parallel to
/// [`CoreHot::mounts`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct MountPolicySlot {
    /// What the core does for the mount while its status is not `Active`, read once when the slot is built.
    pub(crate) policy: NotActivePolicy,
    /// The policy stopped the mount (`NotActivePolicy::Stop`): no hook reaches it until the operator resumes it.
    pub(crate) stopped: bool,
    /// The mount heard `on_start` ([`CoreThread::ensure_mount_started`]); core-local, so a restart starts it again.
    pub(crate) started: bool,
    /// Its step is HELD for a bar of its set (`moment.rs`'s `HeldStep`, decision 0307 as amended 2026-12-13): no bar
    /// step, and its opening orders refused at the drain from any lane (`broker_drain.rs`'s `OpeningHold::Awaiting`).
    /// Core-local, so a restart forgets it.
    pub(crate) awaiting: bool,
}

impl<C: ExecutionClient> CoreThread<C> {
    /// The flags mount `id` keeps for its return, taken (cleared) so nothing carries them twice: a parked entry's or
    /// a slot of the id a hook's panic left empty (the module doc), each kept by its rule: a stop while the mount's
    /// policy is still `stop`, a latch while its budget is active. Cold: once per runtime mount.
    pub(crate) fn take_carried_flags(&mut self, number: MountId) -> ParkedMount {
        let mut flags = self.cold.parked_mounts.remove(number).unwrap_or_default();
        for i in (0..self.hot.mounts.len()).filter(|&i| self.hot.mounts[i].is_none()) {
            if self.hot.mount_ids.slot(i) == number {
                flags.stopped |= std::mem::take(&mut self.hot.mount_policy[i].stopped);
                flags.latched |= std::mem::take(&mut self.hot.mount_latched[i]);
            }
        }
        let stop =
            self.hot.config.mount_not_active_policies.get(&number) == Some(&NotActivePolicy::Stop);
        let budget = self
            .hot
            .config
            .mount_budgets
            .get(&number)
            .copied()
            .or(self.hot.config.mount_budget_default);
        ParkedMount {
            stopped: flags.stopped && stop,
            latched: flags.latched && budget.is_some_and(|b| vike_risk::budget::is_active(&b)),
        }
    }

    /// **The rows a `Snapshot` carries for mounts that are not live** (the module doc): each parked mount's and each
    /// slot a hook's panic left empty with a stop or a latch, one minimal row a mount (its id and its two flags), none
    /// for an id a live slot holds. Snapshot cadence; empty on every core where no such mount is.
    pub(crate) fn carried_mount_rows(&self) -> Vec<vike_journal::JournalSnapshotMountAttribution> {
        let live = |id: MountId| self.hot.mount_ids.live_slot(id, &self.hot.mounts).is_some();
        // gathered by number (an id a live slot holds is left out), then written in the ids' TEXT order, the
        // `Snapshot`'s bytes: the one place the names are read
        let mut carried: Vec<(MountId, ParkedMount)> = Vec::new();
        for (id, p) in self.cold.parked_mounts.iter() {
            if !live(id) {
                carried.push((id, *p));
            }
        }
        for i in (0..self.hot.mounts.len()).filter(|&i| self.hot.mounts[i].is_none()) {
            let (stopped, latched) = (self.mount_is_stopped(i), self.hot.mount_latched[i]);
            let id = self.hot.mount_ids.slot(i);
            if (stopped || latched) && !live(id) {
                let at = carried.iter().position(|&(c, _)| c == id).unwrap_or_else(|| {
                    carried.push((id, ParkedMount::default()));
                    carried.len() - 1
                });
                carried[at].1.stopped |= stopped;
                carried[at].1.latched |= latched;
            }
        }
        carried.sort_by(|a, b| a.0.name().cmp(b.0.name()));
        carried
            .into_iter()
            .filter(|(_, p)| p.stopped || p.latched)
            .map(|(mount_id, p)| vike_journal::JournalSnapshotMountAttribution {
                mount_id,
                stopped: p.stopped,
                latched: p.latched,
                ..Default::default()
            })
            .collect()
    }

    /// The slot a mount of id `id` takes: its key in `CoreConfig::mount_not_active_policies`, else `pause`.
    pub(crate) fn mount_policy_of(&self, id: MountId) -> MountPolicySlot {
        let policy =
            self.hot.config.mount_not_active_policies.get(&id).copied().unwrap_or_default();
        MountPolicySlot { policy, ..Default::default() }
    }

    /// Mount `slot` hears `on_start` before its first hook (the module doc's lifecycle): asked by every hook lane
    /// right before it calls the mount, after its stop check, at that hook's own instant `now` (so `on_start` reads
    /// nothing later than the hook it precedes: a stale input is judged at the latest instant a mount decided at).
    /// One `Vec` read once the mount has started.
    #[inline]
    pub(crate) fn ensure_mount_started(&mut self, slot: usize, now: i64) {
        if self.hot.mount_policy.get(slot).is_some_and(|p| !p.started) {
            self.start_mount(slot, now);
        }
    }

    /// **Every live mount that hears series `id` and has not started starts at this moment's OPEN** (`open`, the
    /// series' bar's own time; the module doc's lifecycle), asked by the moment's intake (`moment_intake_work`, before
    /// its fills at the open) while [`CoreCold::mounts_unstarted`] says one may be waiting: `on_start` at `open` over
    /// the series without the bar,
    /// its orders drained at `open` (so the moment's fills at the open take them), then its status told, start and
    /// status as every hook lane. A stopped mount and an emptied slot are passed over, and so is one started before.
    /// The flag is cleared once no live mount is left unstarted (one on a quiet tick pair keeps it set: each moment
    /// then walks its hearers here). Cold.
    #[cold]
    #[inline(never)]
    pub(crate) fn start_moment_hearers(&mut self, id: usize, open: i64) {
        let mut k = 0;
        while let Some(slot) = self.bar_hearer(id, k) {
            k += 1;
            if self.hot.mounts[slot].is_none() || self.mount_is_stopped(slot) {
                continue;
            }
            self.ensure_mount_started(slot, open);
            self.tell_status_if_due(open);
        }
        self.cold.mounts_unstarted = (0..self.hot.mounts.len()).any(|i| {
            self.hot.mounts[i].is_some()
                && self.hot.mount_policy.get(i).is_some_and(|p| !p.started && !p.stopped)
        });
    }

    /// Mount `slot`'s `on_start`, its orders drained as any hook's; marked started FIRST, so a hook lane its orders
    /// reach does not start it twice. Cold: once per mount per start.
    #[cold]
    #[inline(never)]
    fn start_mount(&mut self, slot: usize, now: i64) {
        if let Some(p) = self.hot.mount_policy.get_mut(slot) {
            p.started = true;
        }
        // its `on_start` reads the status as it stands, the one it is told right after
        self.take_trading_copy(slot);
        self.drive_strategy_lifecycle(slot, true, now);
        // ...and then it is told its status, before the hook that started it (the tell skipped it until now)
        self.rare |= RARE_STATUS_TELL;
        // a mount deaf to ticks is in the tick table only until it starts (`rebuild_tick_audience`): it leaves it now
        if self.cold.tick_starters {
            self.rebuild_tick_audience();
        }
    }

    /// Whether a delivery to mount `slot` starts it or tells a status before its hook ([`Self::ensure_mount_started`],
    /// `CoreThread::tell_status_if_due`): only then can the mount be stopped or its slot emptied between the delivery's
    /// check and its hook, so only then is the check asked again.
    #[inline]
    pub(crate) fn mount_unstarted_or_told(&self, slot: usize) -> bool {
        self.rare & RARE_STATUS_TELL != 0
            || self.hot.mount_policy.get(slot).is_some_and(|p| !p.started)
    }

    /// Whether the not-active policy stopped mount `slot`: every strategy call site skips it.
    #[inline]
    pub(crate) fn mount_is_stopped(&self, slot: usize) -> bool {
        self.hot.mount_policy.get(slot).is_some_and(|p| p.stopped)
    }

    /// Whether mount `slot` takes no bar step: its policy stopped it, or its step is held for a bar of its set
    /// (`moment.rs`'s `HeldStep`). What a step row's `stopped` holds (`plans.rs`'s `StepHearer`).
    pub(crate) fn mount_steps_held(&self, slot: usize) -> bool {
        self.hot.mount_policy.get(slot).is_some_and(|p| p.stopped || p.awaiting)
    }

    /// A replay core's answer to the status changes noted: none (the `Snapshot` holds what the live policy cancelled),
    /// so they are dropped. Cold, behind `RARE_MOUNT_POLICY_DUE`.
    #[cold]
    #[inline(never)]
    pub(crate) fn drop_mount_policy_due(&mut self) {
        self.cold.mount_policy_due.with(&mut self.rare, Vec::clear);
    }

    /// **The policy's answer to every status change noted since the last boundary**, in the order they came. A
    /// tombstoned or stopped slot is skipped. `#[cold]`: a status changes rarely, and the boundary reaches here only
    /// behind an `is_empty` read.
    #[cold]
    #[inline(never)]
    pub(crate) fn run_mount_policies(&mut self) {
        let due = self.cold.mount_policy_due.with(&mut self.rare, std::mem::take);
        for (slot, before, after) in due {
            let Some(MountPolicySlot { policy, stopped, .. }) =
                self.hot.mount_policy.get(slot).copied()
            else {
                continue;
            };
            if stopped || self.hot.mounts.get(slot).is_none_or(Option::is_none) {
                continue;
            }
            let actions = not_active_policy_actions(&before, &after, policy);
            if actions.cancel_own_opening {
                self.cancel_mount_opening(slot, actions, &after);
            }
            if actions.stop_mount {
                self.stop_mount(slot, &after);
            }
        }
    }

    /// Cancel mount `slot`'s own OPENING orders once (`actions.cancels`), on the budget latch's path: every order
    /// client id attributed to the mount whose order still works and states no `reduce_only`; then disarm its
    /// opening conditional arms. A cancel of anything asks the boundary for a `Snapshot` (`RARE_MOUNT_SNAP_DUE`).
    fn cancel_mount_opening(&mut self, slot: usize, actions: PolicyActions, after: &TradingStatus) {
        // in their texts' order (`keys_where`): one order for the batch, a live core's and its replay's alike
        let ids: Vec<OrderIdKey> = self
            .hot
            .orders
            .keys_where(|f| f.mount == Some(slot))
            .into_iter()
            .filter(|&key| self.working_reduce_only(key).is_some_and(|r| actions.cancels(r)))
            .collect();
        let arms = self.opening_arms_of(slot);
        let vike_model::InstrumentKey { venue, symbol } = self.cold.mount_vs[slot];
        self.say_mount(NoteCoreMount::PolicyCancelledOpening {
            slot,
            venue,
            symbol,
            state: after.state().word(),
            cause: AsDebug(after.cause()),
            orders: ids.len(),
            arms: arms.len(),
        });
        let now = self.hot.engine.now_ms;
        if !ids.is_empty() {
            // RISK-OFF, as the latch's: the status left `Active`, and a cancel a venue held back is not re-offered.
            self.apply_intent_with_cancel_intent(
                OrderIntent::CancelBatch(ids),
                now,
                OrderCancelIntent::RiskOff,
            );
            self.rare |= RARE_MOUNT_SNAP_DUE;
        }
        for arm_id in arms {
            // journaled write-ahead by the disarm itself (`apply/conditional.rs`'s `disarm_conditional`)
            self.apply_intent_with_cancel_intent(
                OrderIntent::DisarmConditional { arm_id },
                now,
                OrderCancelIntent::RiskOff,
            );
        }
        self.hot.dirty = true;
    }

    /// The conditional arms mount `slot` armed that OPEN: no operator's core-held reduce-only stop, and no covered
    /// reduce of the mount's position where the arm rests (the drain's own test of an arm, `opens_on_mount`). In arm
    /// order, book by book.
    fn opening_arms_of(&self, slot: usize) -> Vec<OrderIdKey> {
        if self.cold.emulated.cond_engine.is_empty() {
            return Vec::new();
        }
        let mut arms = Vec::new();
        for (key, book) in &self.cold.emulated.order_emulation_arms {
            for (id, arm) in book.iter() {
                let mine = self
                    .cold
                    .emulated
                    .cond_engine
                    .get(id)
                    .is_some_and(|a| a.mount == Some(slot) && !a.reduce_only);
                if mine
                    && self.opens_on_mount(
                        slot,
                        key.venue,
                        key.symbol,
                        arm.order.side,
                        arm.order.size,
                    )
                {
                    arms.push(id);
                }
            }
        }
        arms
    }

    /// The `reduce_only` flag of the WORKING order keyed `key`, wherever the core holds it (a held leg, an order held
    /// for its release, an emulated parent, a live order of an engine), or `None` for an order that no longer works.
    fn working_reduce_only(&self, key: OrderIdKey) -> Option<bool> {
        if let Some(request) = self.held_leg_of_key(key) {
            return Some(request.reduce_only);
        }
        if let Some(held) =
            self.held_release_of_key(key).and_then(|n| self.cold.held_releases.get(n))
        {
            return Some(held.request.reduce_only);
        }
        if let Some(parent) =
            self.emulated_parent_of_key(key).and_then(|n| self.cold.emulated.working.get(n))
        {
            return Some(parent.request.reduce_only);
        }
        // a core of one default account keeps no row: the primary, as every caller reads it
        let engine_index = self.engine_of_order_key(key).unwrap_or(0);
        let order = self.engine(engine_index).registry.get(&key)?;
        order.status.is_live().then_some(order.request.reduce_only)
    }

    /// **A history run's end** (`crate::history::CoreStepper::stop_mounts`): every mount that heard `on_start` and was
    /// not stopped hears `on_stop` at `now`, its orders drained as any hook's (`Self::drive_strategy_lifecycle`), as the
    /// simulator ends a run: start ... stop. A live core never calls this. Cold: once a run.
    #[cold]
    #[inline(never)]
    pub(crate) fn stop_mounts_at_end(&mut self, now: i64) {
        for slot in 0..self.hot.mounts.len() {
            if self.hot.mount_policy.get(slot).is_some_and(|p| p.started && !p.stopped) {
                self.drive_strategy_lifecycle(slot, false, now);
            }
        }
    }

    /// STOP mount `slot`: marked stopped FIRST, so its `on_stop`'s orders meet the drain as a stopped mount's (an opening
    /// one refused by name, a covered reduce passing, as in every executor of the policy), then its strategy hears
    /// `on_stop`, and no hook reaches it after.
    fn stop_mount(&mut self, slot: usize, after: &TradingStatus) {
        let started = self.hot.mount_policy.get(slot).is_some_and(|p| p.started);
        if let Some(p) = self.hot.mount_policy.get_mut(slot) {
            p.stopped = true;
        }
        // a plan writer (`runtime/plans.rs`'s writer 8): a history run's hearer row carries the mark
        self.move_plans();
        // the stop is the `Snapshot`'s alone: one asked for BEFORE the hook, so an `on_stop` that panics keeps it
        self.rare |= RARE_MOUNT_SNAP_DUE;
        // a mount that never heard `on_start` (its pair has been quiet) hears no `on_stop` either: start ... stop
        if started {
            self.drive_strategy_lifecycle(slot, false, self.core_clock());
        }
        let id = self.hot.mount_ids.text(slot).to_string();
        tracing::warn!(
            target: "vike_core::core",
            mount = %id,
            state = after.state().word(),
            cause = ?after.cause(),
            "a mount's not-active policy STOPPED it: no hook reaches it until the operator resumes it"
        );
        self.say_mount(NoteCoreMount::PolicyStopped {
            slot,
            mount: self.hot.mount_ids.slot(slot),
            state: after.state().word(),
            cause: AsDebug(after.cause()),
        });
        self.hot.dirty = true;
    }

    /// **The operator's RESUME of mount `mount_id`** (`Command::ResumeMount`): a mount its not-active policy stopped
    /// hears `on_start` again (the lifecycle is start ... stop, start ... stop), then its hooks from the next message.
    /// Its trading status is untouched: an order it sends is judged by the status and the gate as ever, so resuming a
    /// mount while its status is not `Active` reopens nothing. A mount the core does not run, or one that is not
    /// stopped, is a refused note (`NoteCoreMount::ResumeRefusedNoMount`, `ResumeRefusedNotStopped`) and nothing else.
    pub(crate) fn resume_mount(&mut self, mount_id: &str) {
        let want = vike_model::mount_id_with(Some(mount_id), "", "", "");
        let slot = self.hot.mount_ids.live_slot_of(&want, &self.hot.mounts);
        let Some(slot) = slot else {
            self.say_mount(NoteCoreMount::ResumeRefusedNoMount { mount: want });
            return;
        };
        if !self.mount_is_stopped(slot) {
            self.say_mount(NoteCoreMount::ResumeRefusedNotStopped {
                mount: self.hot.mount_ids.slot(slot),
            });
            return;
        }
        if let Some(p) = self.hot.mount_policy.get_mut(slot) {
            p.stopped = false;
        }
        // a plan writer (`runtime/plans.rs`'s writer 9), before the `on_start` below
        self.move_plans();
        self.start_mount(slot, self.core_clock());
        // …and so is the resume: a crash before the next `Snapshot` would put the stop back
        self.rare |= RARE_MOUNT_SNAP_DUE;
        // a fresh start hears every route's CURRENT status (decision 0305, verdict 6), before its next hook
        if let Some(told) = self.cold.mount_told.get_mut(slot) {
            told.clear();
        }
        self.rare |= RARE_STATUS_TELL;
        tracing::info!(target: "vike_core::core", mount = %want, "the operator resumed a stopped mount");
        self.say_mount(match self.mount_status(slot) {
            Some(s) => NoteCoreMount::ResumedAt {
                slot,
                mount: self.hot.mount_ids.slot(slot),
                state: s.state().word(),
                cause: AsDebug(s.cause()),
            },
            None => NoteCoreMount::Resumed { slot, mount: self.hot.mount_ids.slot(slot) },
        });
        self.hot.dirty = true;
    }
}
