//! COLD: a mount's not-active policy carried out at the boundary (`run_mount_policies`, `cancel_mount_opening`,
//! `stop_mount`), its twin for a dead-man trip, one engine's opening orders cancelled whoever placed them
//! (`cancel_engine_opening`, decision 0343), a mount's start (`start_mount`, `start_moment_hearers`), the operator's resume
//! (`resume_mount`), a history run's end (`stop_mounts_at_end`), the flags a mount that is not live keeps
//! (`ParkedMount`, `take_carried_flags`, `carried_mount_rows`), a slot's policy (`MountPolicySlot`,
//! `mount_policy_of`, `mount_steps_held`) and why a mount is stopped (`mount_stop_cause`). The role's contract:
//! `crates/vike-core/src/runtime/mount/mount_policy.rs`; the tests every hook lane pays:
//! `crates/vike-core/src/runtime/hot/mount_policy.rs`.

use super::*;
use vike_execution::order_owners::ShareRowKey;
use vike_model::{NotActivePolicy, TradingStatus};
use vike_risk::{PolicyActions, not_active_policy_actions};

/// The flags a mount that is NOT live keeps until it returns (the role's contract): parked at the boot for a
/// journaled mount the core does not run (its latch only while the profile names it), beside `pending_owners`, and
/// carried by every `Snapshot`. The operator's stop is the one flag a LIVE mount keeps here too: a profile mount the
/// boot mounted stopped for it holds it until his resume.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct ParkedMount {
    /// Its not-active policy `stop` had stopped it.
    pub(crate) stopped: bool,
    /// Its budget latch was spent.
    pub(crate) latched: bool,
    /// Its budget's loss base (`CoreCold::mount_loss_base`), kept with the latch while its budget is active.
    pub(crate) loss_base: f64,
    /// The OPERATOR stopped it (`Command::UnmountStrategy`, either form) and has not resumed it: the boot mounts a
    /// profile mount of the id again stopped, whatever its policy (decision 0113's verdict 5 as amended 2026-12-28).
    pub(crate) unmounted: bool,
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
    /// a slot of the id a hook's panic left empty (the role's contract), each kept by its rule: a stop while the
    /// mount's policy is still `stop`, a latch while its budget is active.
    ///
    /// How often: once per mount installed at run time (`install_mount`); never per bar.
    pub(crate) fn take_carried_flags(&mut self, number: MountId) -> ParkedMount {
        let mut flags = self.cold.parked_mounts.remove(number).unwrap_or_default();
        for i in (0..self.hot.mounts.len()).filter(|&i| self.hot.mounts[i].is_none()) {
            if self.hot.mount_ids.slot(i) == number {
                flags.stopped |= std::mem::take(&mut self.hot.mount_policy[i].stopped);
                flags.latched |= std::mem::take(&mut self.hot.mount_latched[i]);
                let base = std::mem::take(&mut self.cold.mount_loss_base[i]);
                if base != 0.0 {
                    flags.loss_base = base;
                }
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
        let active = budget.is_some_and(|b| vike_risk::budget::is_active(&b));
        ParkedMount {
            stopped: flags.stopped && stop,
            latched: flags.latched && active,
            // the base of the latch's budget, kept by the boot's rule (`assemble.rs`): while that budget is active
            loss_base: if active { flags.loss_base } else { 0.0 },
            // the operator's own mount of the id is his word: it runs
            unmounted: false,
        }
    }

    /// **The rows a `Snapshot` carries for mounts that are not live** (the role's contract): each parked mount's and
    /// each slot a hook's panic left empty with a stop or a latch, and each PARKED share (decision 0113's verdict 5: a
    /// non-zero row of a slot no strategy runs, the newest of its id, or a pending ledger the file marks parked), none
    /// for an id a live slot holds. A share's rows are written as `write_snap` writes a live slot's, its legs keyed and
    /// then its own row, which carries the flags and the loss base, save that the own row names the instrument and
    /// account the share holds and is marked `parked` (`vike_journal::JournalSnapshotMountAttribution::parked`), so a
    /// restart from the journal alone holds it parked as the file's park is held; an id with no share writes one minimal
    /// row (its id, its flags and its base). Empty on every core where no such mount is.
    ///
    /// How often: once per `Snapshot` the core writes (`write_snap`); never per bar.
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
            let base = self.cold.mount_loss_base[i];
            let id = self.hot.mount_ids.slot(i);
            if (stopped || latched) && !live(id) {
                let at = carried.iter().position(|&(c, _)| c == id).unwrap_or_else(|| {
                    carried.push((id, ParkedMount::default()));
                    carried.len() - 1
                });
                carried[at].1.stopped |= stopped;
                carried[at].1.latched |= latched;
                if base != 0.0 {
                    carried[at].1.loss_base = base;
                }
            }
        }
        let shares = self.parked_shares();
        for &(id, ..) in &shares {
            if !carried.iter().any(|&(c, _)| c == id) {
                carried.push((id, ParkedMount::default()));
            }
        }
        carried.sort_by(|a, b| a.0.name().cmp(b.0.name()));
        let row = |mount_id: MountId, a: &MountAttribution| {
            vike_journal::JournalSnapshotMountAttribution {
                mount_id,
                size: a.size,
                average_price: a.average_price,
                realized_pnl: a.realized_pnl,
                commissions_paid: a.commissions_paid,
                ..Default::default()
            }
        };
        let mut rows = Vec::new();
        for (mount_id, p) in carried {
            let found = shares.iter().find(|&&(s, ..)| s == mount_id);
            let (share, own_key) = (found.map(|&(_, a, _)| a), found.and_then(|&(.., own)| own));
            if !(p.stopped || p.latched || p.loss_base != 0.0 || p.unmounted || share.is_some()) {
                continue;
            }
            // a leg's row before the own row, which a build from before the key reads as the whole ledger
            for leg in share.map_or(&[][..], |a| a.legs.as_slice()) {
                rows.push(vike_journal::JournalSnapshotMountAttribution {
                    venue: Some(leg.key.venue),
                    symbol: Some(leg.key.symbol),
                    account: leg.account,
                    ..row(mount_id, &leg.attr)
                });
            }
            let own = share
                .map_or_else(|| row(mount_id, &MountAttribution::default()), |a| row(mount_id, a));
            // a share's own row names what it holds, marked parked (a build before the key reads it as a leg there)
            let (venue, symbol, account) = match own_key {
                Some((key, account)) => (Some(key.venue), Some(key.symbol), account),
                None => (None, None, None),
            };
            rows.push(vike_journal::JournalSnapshotMountAttribution {
                stopped: p.stopped,
                latched: p.latched,
                loss_base: p.loss_base,
                unmounted: p.unmounted,
                venue,
                symbol,
                account,
                parked: share.is_some(),
                ..own
            });
        }
        rows
    }

    /// Each PARKED share the core holds, by id, an id a live slot holds left out, with the instrument and account its
    /// own row holds: the newest slot of the id no strategy runs whose rows hold a position (its own instrument and the
    /// account its route books it on, as [`Self::share_line`] names them), else the id's pending ledger marked parked
    /// when it holds one (the instrument its line or its `Snapshot` row named, `None` for neither).
    ///
    /// How often: once per `Snapshot` (`carried_mount_rows`); never per bar.
    fn parked_shares(&self) -> Vec<(MountId, &MountAttribution, Option<ShareRowKey>)> {
        let live = |id: MountId| self.hot.mount_ids.live_slot(id, &self.hot.mounts).is_some();
        let mut shares: Vec<(MountId, &MountAttribution, Option<ShareRowKey>)> = Vec::new();
        for i in (0..self.hot.mounts.len()).rev().filter(|&i| self.hot.mounts[i].is_none()) {
            let (id, a) = (self.hot.mount_ids.slot(i), &self.hot.mount_attribution[i]);
            if holds_position(a) && !live(id) && !shares.iter().any(|&(s, ..)| s == id) {
                let own = self.cold.mount_vs[i];
                let label = self.account_key(self.mount_row_engine(i, own.venue, None)).label;
                shares.push((id, a, Some((own, Some(label)))));
            }
        }
        if self.rare & RARE_PENDING_OWNERS != 0 {
            for (id, p) in self.cold.pending_owners.iter() {
                let ledger = p.ledger.as_ref().filter(|l| p.parked && holds_position(l));
                if let Some(l) = ledger
                    && !live(id)
                    && !shares.iter().any(|&(s, ..)| s == id)
                {
                    shares.push((id, l, p.own));
                }
            }
        }
        shares
    }

    /// The slot a mount of id `id` takes: its key in `CoreConfig::mount_not_active_policies`, else `pause`.
    ///
    /// How often: once per mount installed at run time (`install_mount`); never per bar.
    pub(crate) fn mount_policy_of(&self, id: MountId) -> MountPolicySlot {
        let policy =
            self.hot.config.mount_not_active_policies.get(&id).copied().unwrap_or_default();
        MountPolicySlot { policy, ..Default::default() }
    }

    /// **Every live mount that hears series `id` and has not started starts at this moment's OPEN** (`open`, the
    /// series' bar's own time; the role contract's lifecycle), asked by the moment's intake (`moment_intake_work`,
    /// before its fills at the open) while [`CoreCold::mounts_unstarted`] says one may be waiting: `on_start` at
    /// `open` over the series without the bar, its orders drained at `open` (so the moment's fills at the open take
    /// them), then its status told, start and status as every hook lane. A stopped mount and an emptied slot are
    /// passed over, and so is one started before. The flag is cleared once no live mount is left unstarted (one on a
    /// quiet tick pair keeps it set: each moment then walks its hearers here).
    ///
    /// How often: once per moment's intake while a live mount is still unstarted (`CoreCold::mounts_unstarted`):
    /// the first moments after a mount, in a backtest and live; never once every mount has started.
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
    /// reach does not start it twice.
    ///
    /// How often: once per mount per start: before its first hook, and at each resume.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn start_mount(&mut self, slot: usize, now: i64) {
        if let Some(p) = self.hot.mount_policy.get_mut(slot) {
            p.started = true;
        }
        // its `on_start` reads the status as it stands, the one it is told right after
        self.take_trading_copy(slot);
        self.drive_strategy_lifecycle(slot, true, now);
        // ...and then it is told its status, before the hook that started it (the tell skipped it until now)
        self.rare |= RARE_STATUS_TELL;
        // a live mount's first start over closed bars: start, status, its WARM bars, then that hook (`warm_start.rs`)
        if self.rare & RARE_MOUNT_WARM_DUE != 0 {
            self.warm_mount_at_start(slot, now);
        }
        // a mount deaf to ticks is in the tick table only until it starts (`rebuild_tick_audience`): it leaves it now
        if self.cold.tick_starters {
            self.rebuild_tick_audience();
        }
    }

    /// Whether mount `slot` takes no bar step: its policy stopped it, or its step is held for a bar of its set
    /// (`moment.rs`'s `HeldStep`). What a step row's `stopped` holds (`plans.rs`'s `StepHearer`).
    ///
    /// How often: once per step row resolved (`cold/plans.rs`'s `step_hearer_now`) and once per member of a held
    /// step released (`cold/moment.rs`'s `step_released`); never per bar of a resolved plan.
    pub(crate) fn mount_steps_held(&self, slot: usize) -> bool {
        self.hot.mount_policy.get(slot).is_some_and(|p| p.stopped || p.awaiting)
    }

    /// **Why mount `slot` is stopped** (`MountView::stopped`), `None` while it is not: the operator's stop-and-close
    /// closing it (`unmount_closing`), else the operator's stop (`ParkedMount::unmounted`, a profile mount he stopped
    /// comes back with it), else its not-active policy's. The later cause wins: his resume lifts both stops.
    ///
    /// How often: once per live mount per snapshot publish (the reuse check, `mount_rows.rs`) and per row a rebuild
    /// builds (`mount_views`); a history core publishes once a run. A running mount reads one flag.
    pub(crate) fn mount_stop_cause(&self, slot: usize) -> Option<vike_execution::MountStopCause> {
        use vike_execution::MountStopCause;
        if !self.mount_is_stopped(slot) {
            return None;
        }
        if self.unmount_closing(slot) {
            return Some(MountStopCause::Closing);
        }
        let parked = self.cold.parked_mounts.get(self.hot.mount_ids.slot(slot));
        Some(if parked.is_some_and(|p| p.unmounted) {
            MountStopCause::Operator
        } else {
            MountStopCause::Policy
        })
    }

    /// A replay core's answer to the status changes noted: none (the `Snapshot` holds what the live policy cancelled),
    /// so they are dropped.
    ///
    /// How often: once per boundary or status tell of a REPLAY core that noted a status change
    /// (`RARE_MOUNT_POLICY_DUE`); never in a usual run.
    #[cold]
    #[inline(never)]
    pub(crate) fn drop_mount_policy_due(&mut self) {
        self.cold.mount_policy_due.with(&mut self.rare, Vec::clear);
    }

    /// **The policy's answer to every status change noted since the last boundary**, in the order they came. A
    /// tombstoned or stopped slot is skipped. `#[cold]`: a status changes rarely.
    ///
    /// How often: once per drained batch, or status tell, that noted a mount's status change
    /// (`RARE_MOUNT_POLICY_DUE`); never while no status moves.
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
    ///
    /// How often: once per status change whose policy cancels the mount's opening orders (`pause`, `stop`).
    fn cancel_mount_opening(&mut self, slot: usize, actions: PolicyActions, after: &TradingStatus) {
        // in their texts' order (`keys_where`): one order for the batch, a live core's and its replay's alike
        let ids: Vec<OrderIdKey> = self
            .hot
            .orders
            .keys_where(|f| f.mount == Some(slot))
            .into_iter()
            .filter(|&key| self.working_reduce_only(key).is_some_and(|r| actions.cancels(r)))
            .collect();
        let arms = self.arms_of_mount(slot, true);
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
        self.disarm_mount_arms(arms, now);
        self.hot.dirty = true;
    }

    /// The conditional arms mount `slot` armed, in arm order, book by book: those that OPEN (`opening_only`, the
    /// not-active policy's: no core-held reduce-only stop, and no covered reduce of the mount's position where the arm
    /// rests, the drain's own test of an arm, `opens_on_mount`), or every one of them (the operator's stop, either form:
    /// `mount_runtime.rs`'s `unmount_cancel`).
    ///
    /// How often: once per [`Self::cancel_mount_opening`] and once per unmount, of either form.
    pub(in crate::runtime) fn arms_of_mount(
        &self,
        slot: usize,
        opening_only: bool,
    ) -> Vec<OrderIdKey> {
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
                    .is_some_and(|a| a.mount == Some(slot) && !(opening_only && a.reduce_only));
                if mine
                    && (!opening_only
                        || self.opens_on_mount(
                            slot,
                            key.venue,
                            key.symbol,
                            arm.order.side,
                            arm.order.size,
                        ))
                {
                    arms.push(id);
                }
            }
        }
        arms
    }

    /// Disarm each of a mount's `arms` ([`Self::arms_of_mount`]) at `now`, risk-off, each journaled write-ahead by the
    /// disarm itself (`cold/conditional.rs`'s `disarm_conditional`).
    ///
    /// How often: once per [`Self::cancel_mount_opening`] and once per unmount, of either form; nothing is disarmed on a
    /// core with no arm.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn disarm_mount_arms(&mut self, arms: Vec<OrderIdKey>, now: i64) {
        for arm_id in arms {
            self.apply_intent_with_cancel_intent(
                OrderIntent::DisarmConditional { arm_id },
                now,
                OrderCancelIntent::RiskOff,
            );
        }
    }

    /// The `reduce_only` flag of the WORKING order keyed `key`, wherever the core holds it (a held leg, an order held
    /// for its release, an emulated parent, a live order of an engine), or `None` for an order that no longer works.
    ///
    /// How often: once per order attributed to the mount, per [`Self::cancel_mount_opening`] and per unmount
    /// (`mount_runtime.rs`'s `unmount_cancel`, its count); once per order of a stopped mount's slot, per
    /// [`Self::share_take_back`] and [`Self::share_forget_when_done`].
    pub(in crate::runtime) fn working_reduce_only(&self, key: OrderIdKey) -> Option<bool> {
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

    /// **A dead-man trip's cancel on engine `index`**, the link one's and the silence one's (decision 0343): the
    /// engine's working orders that OPEN, whoever placed them, each judged by its own `reduce_only`
    /// ([`PolicyActions::DEAD_MAN_LINK_TRIP`], the one test per order, the not-active policy's): its registry's live orders and the orders the core holds whose release
    /// reaches it (a held OTO child, an order held for its release, an emulated parent), cancelled in ONE `CancelBatch`
    /// in their texts' order, risk-off; then each opening arm that fires onto it disarmed
    /// ([`Self::opening_arms_of_engine`]). What only reduces stays where it is: a stop or a take-profit the venue holds,
    /// a released bracket exit, a held bracket exit (its entry's end drives it, decision 0264's law), a core-held stop
    /// and a fired one's watch. A rebalance with a leg on the engine ends, every child in scope counted as reached, so
    /// its law cancels none of them: the opening ones are in the batch, the reducing ones rest. A cancel of anything
    /// asks the boundary for a `Snapshot`, as [`Self::cancel_mount_opening`] does; each disarm journals itself. An
    /// opening id several accounts hold is left out and said in the several-accounts refusal's words
    /// ([`Self::say_order_on_several_engines`]): a batch naming it is refused whole, and would cancel nothing else.
    ///
    /// How often: once per engine of a venue the link dead-man trips (`sweep_link_deadman`) and once per engine when the
    /// silence dead-man trips (`sweep_deadman`), at a boundary; never per bar, quote, order or fill.
    #[cold]
    #[inline(never)]
    pub(crate) fn cancel_engine_opening(&mut self, index: usize, now: i64) {
        let law = PolicyActions::DEAD_MAN_LINK_TRIP;
        let venue = self.engine(index).venue;
        let mut keys: Vec<OrderIdKey> = self
            .engine(index)
            .registry
            .live_numbered()
            .filter(|(_, _, order)| law.cancels(order.request.reduce_only))
            .map(|(_, key, _)| key)
            .collect();
        for (_, r) in self.cold.held_orders.iter() {
            let reaches =
                r.venue == venue && self.held_release_engine(r.order_client_id, venue) == index;
            if reaches && law.cancels(r.reduce_only) {
                keys.push(r.order_client_id);
            }
        }
        for (_, h) in self.cold.held_releases.iter() {
            if self.engine_index_for_route_key(h.route_key) == Some(index)
                && law.cancels(h.request.reduce_only)
            {
                keys.push(h.request.order_client_id);
            }
        }
        for (_, p) in self.cold.emulated.working.iter() {
            if self.engine_index_for_route_key(p.route_key) == Some(index)
                && law.cancels(p.request.reduce_only)
            {
                keys.push(p.request.order_client_id);
            }
        }
        // in their texts' order (`keys_where`'s): one order for the batch, a live core's and its replay's alike
        keys.sort_by_cached_key(|&key| self.name_of_key(key));
        keys.dedup();
        // an id two accounts hold gets the WHOLE batch refused (decision 0207's point 5): leave it out, and say so
        let (shared, keys): (Vec<_>, Vec<_>) =
            keys.into_iter().partition(|&key| self.engines_holding_key(key).nth(1).is_some());
        for key in shared {
            self.say_order_on_several_engines("dead-man cancel", key);
        }
        let arms = self.opening_arms_of_engine(index);
        if self.rare & RARE_WORKS_ORDERS != 0 && !self.cold.rebalances.is_empty() {
            self.end_rebalances_in(Some(std::slice::from_ref(&index)), None, None, true);
        }
        if !keys.is_empty() {
            // RISK-OFF, as the mass cancel it replaced: a cancel sent because a link died is never shed by a budget
            self.apply_intent_with_cancel_intent(
                OrderIntent::CancelBatch(keys),
                now,
                OrderCancelIntent::RiskOff,
            );
            self.rare |= RARE_MOUNT_SNAP_DUE;
        }
        for arm_id in arms {
            // journaled write-ahead by the disarm itself (`cold/conditional.rs`'s `disarm_conditional`)
            self.apply_intent_with_cancel_intent(
                OrderIntent::DisarmConditional { arm_id },
                now,
                OrderCancelIntent::RiskOff,
            );
        }
        self.hot.dirty = true;
    }

    /// The arms of the dead venue's books that fire onto engine `index` ([`Self::armed_engine`]) and OPEN, judged by
    /// their own `reduce_only` as [`Self::cancel_engine_opening`] judges an order (an arm with no row states none: a
    /// core-held stop always has its row). In arm order, book by book. An arm whose fire reaches no engine (a restored
    /// arm of a venue with several accounts, refused at its fire) is no engine's, so it stays.
    ///
    /// How often: once per [`Self::cancel_engine_opening`].
    fn opening_arms_of_engine(&self, index: usize) -> Vec<OrderIdKey> {
        let venue = self.engine(index).venue;
        let mut arms = Vec::new();
        for (key, book) in &self.cold.emulated.order_emulation_arms {
            if key.venue != venue {
                continue;
            }
            for (id, _) in book.iter() {
                let reduce_only =
                    self.cold.emulated.cond_engine.get(id).is_some_and(|a| a.reduce_only);
                if PolicyActions::DEAD_MAN_LINK_TRIP.cancels(reduce_only)
                    && self.armed_engine(id, venue) == Some(index)
                {
                    arms.push(id);
                }
            }
        }
        arms
    }

    /// **A history run's end** (`crate::history::CoreStepper::stop_mounts`): every mount that heard `on_start` and was
    /// not stopped hears `on_stop` at `now`, its orders drained as any hook's (`Self::drive_strategy_lifecycle`), as the
    /// simulator ends a run: start ... stop. A live core never calls this.
    ///
    /// How often: once per history run, at its end; a live core never calls it.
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
    ///
    /// How often: once per status change whose policy is `stop`, per mount.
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

    /// **The operator's RESUME of mount `mount_id`** (`Command::ResumeMount`): a mount its not-active policy stopped,
    /// or a profile mount the boot mounted stopped for his stop (`ParkedMount::unmounted`), hears `on_start` again
    /// (the lifecycle is start ... stop, start ... stop), then its hooks from the next message. Its trading status is
    /// untouched: an order it sends is judged by the status and the gate as ever, so resuming a mount while its status
    /// is not `Active` reopens nothing. A mount the core does not run, or one that is not stopped, is a refused note
    /// (`NoteCoreMount::ResumeRefusedNoMount`, `ResumeRefusedNotStopped`) and nothing else; so is one the core is
    /// closing for its unmount (`ResumeRefusedClosing`).
    ///
    /// How often: once per `Command::ResumeMount` (an operator's verb).
    pub(crate) fn resume_mount(&mut self, mount_id: &str) {
        let want = vike_model::mount_id_with(Some(mount_id), "", "", "");
        let slot = self.hot.mount_ids.live_slot_of(&want, &self.hot.mounts);
        let Some(slot) = slot else {
            self.say_mount(NoteCoreMount::ResumeRefusedNoMount { mount: want });
            return;
        };
        // stopped by its close, not by its policy: the operator's stop-and-close ends at flat, or by a plain unmount
        if self.unmount_closing(slot) {
            self.say_mount(NoteCoreMount::ResumeRefusedClosing {
                mount: self.hot.mount_ids.slot(slot),
            });
            return;
        }
        if !self.mount_is_stopped(slot) {
            self.say_mount(NoteCoreMount::ResumeRefusedNotStopped {
                mount: self.hot.mount_ids.slot(slot),
            });
            return;
        }
        if let Some(p) = self.hot.mount_policy.get_mut(slot) {
            p.stopped = false;
        }
        // …and the operator's stop a profile mount came back with (`ParkedMount::unmounted`): his resume lifts it
        if let Some(p) = self.cold.parked_mounts.get_mut(self.hot.mount_ids.slot(slot)) {
            p.unmounted = false;
        }
        // a plan writer (`runtime/plans.rs`'s writer 9), before the `on_start` below
        self.move_plans();
        self.start_mount(slot, self.core_clock());
        // the resume is the `Snapshot`'s alone, as the stop: a crash before the next `Snapshot` would put the stop back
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

/// Whether a ledger holds a position: its own row or a leg's (`CoreThread::mount_open_rows`' threshold).
fn holds_position(a: &MountAttribution) -> bool {
    a.size.abs() > 1e-12 || a.legs.iter().any(|l| l.attr.size.abs() > 1e-12)
}

/// The venues the pending rows a hand trade may bound trade (the file marks them PARKED or names their own instrument):
/// each one's own instrument's and its legs', so an engine of one captures applied fills (`assemble_core`,
/// `add_engine_hot`). A waiting mount's are among them, which its own wait arms anyway.
///
/// How often: once at assembly and once per account that joins late; never per bar.
pub(in crate::runtime) fn share_parked_venues(
    pending: &MountTable<OrderOwnerPending>,
) -> Vec<vike_model::Venue> {
    let parked = pending.iter().filter(|(_, p)| p.parked || p.own.is_some());
    parked
        .flat_map(|(_, p)| {
            let own = p.own.map(|(key, _)| key.venue);
            let legs = p.ledger.iter().flat_map(|l| l.legs.iter().map(|leg| leg.key.venue));
            own.into_iter().chain(legs)
        })
        .collect()
}

/// One non-zero row of a PARKED share ([`CoreThread::parked_rows`]): whose (`slot` a tombstone's index, else the
/// pending row of `id`), which row (`leg` `None` for the own row), on which engine, its instrument and signed size.
#[derive(Debug, Clone, Copy)]
struct ShareParkRow {
    id: MountId,
    slot: Option<usize>,
    leg: Option<ShareRowKey>,
    engine: usize,
    key: vike_model::InstrumentKey,
    size: f64,
}

/// **A stopped strategy's share** (decision 0113's verdict 5, the stop-keep law): the operator's stop cancels the
/// mount's orders and KEEPS its position, parked under its id: the rows stay on the slot it left (a tombstone), its
/// closed trades, latch and loss base wait under the id, and the ownership file marks its own row parked. While parked
/// the share is the operator's to close by hand, and it never exceeds what his share of the account holds (the clamp,
/// a bound that books nothing: decision 0116 untouched). A mount of the id takes it back; a closed share whose orders
/// all ended is forgotten (`unmount`).
impl<C: ExecutionClient> CoreThread<C> {
    /// **Set [`RARE_SHARES_PARKED`] from the parks the core holds**: a non-zero row of a slot no strategy runs (a
    /// tombstone, a hook panic's emptied slot) whose id no live slot runs again, or a non-zero ledger of a pending row
    /// a hand trade bounds ([`Self::share_bounded`]). The flag's one writer.
    ///
    /// How often: once per stop, remount, bound park, forgotten id, stopped mount's straggler fill, hook panic and
    /// assembly; never per bar.
    #[cold]
    #[inline(never)]
    pub(crate) fn shares_parked_recompute(&mut self) {
        let slots = (0..self.hot.mounts.len())
            .any(|i| self.slot_parks(i) && holds_position(&self.hot.mount_attribution[i]));
        let pending = self.rare & RARE_PENDING_OWNERS != 0
            && self.cold.pending_owners.iter().any(|(id, p)| {
                self.share_bounded(id, p) && p.ledger.as_ref().is_some_and(holds_position)
            });
        set_rare_flag(&mut self.rare, RARE_SHARES_PARKED, slots || pending);
    }

    /// Whether pending row `p` of id `id` is a share no strategy runs, which a hand trade bounds ([`Self::share_clamp`]):
    /// the file marks it parked (a stopped strategy's), or names its instrument while no mount of the id waits for
    /// its slot (a profile mount taken off the profile). A waiting mount's share is its running strategy's, taken off
    /// the operator's ([`Self::share_waiting_on`]).
    ///
    /// How often: once per pending row per park flag recompute and per park rows listed; never per bar.
    fn share_bounded(&self, id: MountId, p: &OrderOwnerPending) -> bool {
        p.parked || (p.own.is_some() && self.waiting_mount(id).is_none())
    }

    /// Whether slot `i` holds a park: no strategy runs it, and no live slot runs its id again (a late fill of the
    /// stopped incarnation's order after its id was mounted again is no park: the residual's).
    ///
    /// How often: once per slot per park flag recompute and per park rows listed, and once per row of a slot no
    /// strategy runs a fill moved (`row_after_fold`); never per bar.
    pub(in crate::runtime) fn slot_parks(&self, i: usize) -> bool {
        self.hot.mounts[i].is_none()
            && self.hot.mount_ids.live_slot(self.hot.mount_ids.slot(i), &self.hot.mounts).is_none()
    }

    /// **Park mount `i`'s share at its stop** (before the slot's per-mount state is cleared): its closed-trade ledger
    /// waits under its id ([`Self::park_closed_trades`]), its latch and loss base with its parked flags
    /// (`CoreCold::parked_mounts`), and its own row's line goes to the ownership file marked parked. Its rows stay on
    /// the slot. Returns how many of them hold a position.
    ///
    /// How often: once per stop (`unmount_strategy_runtime`); never per bar.
    pub(crate) fn share_park(&mut self, i: usize) -> usize {
        let id = self.hot.mount_ids.slot(i);
        self.park_closed_trades(i);
        let (latched, loss_base) = (self.hot.mount_latched[i], self.cold.mount_loss_base[i]);
        if latched || loss_base != 0.0 {
            let p = self.cold.parked_mounts.get_or_default(id);
            p.latched |= latched;
            if loss_base != 0.0 {
                p.loss_base = loss_base;
            }
        }
        if self.rare & RARE_ORDER_OWNERS != 0 {
            let rec = self.share_line(i, None);
            self.record_owner(rec);
        }
        self.mount_open_rows(i).len()
    }

    /// Slot `i`'s closed-trade ledger moved to wait under its id (`CoreCold::pending_closed`) with its bar clock and
    /// what the archive holds of it on disk, so the `Snapshot` carries it, a straggler books into it and a mount of the
    /// id takes it back (`restore_closed_trades`). Nothing for a slot that holds none.
    ///
    /// How often: once per stop, and per remount that finds a hook panic's slot still holding its ledger.
    fn park_closed_trades(&mut self, i: usize) {
        let durable =
            self.cold.closed_archive.as_ref().map_or(0, vike_journal::TradeClosedArchive::durable);
        let archived = self.cold.mount_archive[i].archived(durable);
        let clock = self.cold.mount_closed_clock[i].take();
        self.cold.mount_archive[i] = Default::default();
        if let Some(ledger) = self.hot.mount_closed[i].take() {
            let ledger = Arc::try_unwrap(ledger).unwrap_or_else(|shared| (*shared).clone());
            let parked =
                super::closed_trades::TradeClosedPendingLedger::parked(ledger, clock, archived);
            *self.cold.pending_closed.get_or_default(self.hot.mount_ids.slot(i)) = parked;
        }
    }

    /// The ownership file's line of slot `i`'s row (`leg`, `None` for its own): its own row's names the instrument and
    /// account the slot trades it on, marked parked while no strategy runs the slot (a stopped mount's) and while the
    /// core closes it for its unmount (`mount_runtime.rs`'s `unmount_close_begin`).
    ///
    /// How often: once per fill of a mount's order on a core that writes the ownership file, once per stop and per
    /// remount that takes a share back, and per row of a stopped mount a straggler or a bound moved; never per bar.
    pub(crate) fn share_line(
        &self,
        i: usize,
        leg: Option<ShareRowKey>,
    ) -> vike_execution::order_owners::OrderOwnerRecord {
        let name = self.hot.mount_ids.slot(i);
        let now = self.hot.config.clock.now_ms();
        let attr = &self.hot.mount_attribution[i];
        if let Some((key, account)) = leg {
            let row = attr.legs.iter().find(|l| l.key == key && l.account == account);
            let row = row.map(|l| l.attr.clone()).unwrap_or_default();
            return vike_execution::order_owners::OrderOwnerRecord::ledger_row(
                name, &row, leg, None, false, now,
            );
        }
        let own = self.cold.mount_vs[i];
        let label = self.account_key(self.mount_row_engine(i, own.venue, None)).label;
        // …and while the core closes it for its unmount: a restart mid-close finds a parked share (R36)
        let parked = self.hot.mounts[i].is_none() || self.unmount_closing(i);
        vike_execution::order_owners::OrderOwnerRecord::ledger_row(
            name,
            attr,
            None,
            Some((own, Some(label))),
            parked,
            now,
        )
    }

    /// **A mount of id `number` takes back its parked share** at its slot `index` (its install, before the pending row's
    /// bind): the newest slot of the id no strategy runs gives its rows, its closed trades (a hook panic's slot still
    /// holds them) and its orders that still work, so their fills and ends reach the new slot. Whether it gave rows.
    ///
    /// How often: once per mount installed at run time (`install_mount`); never per bar.
    pub(crate) fn share_take_back(&mut self, number: MountId, index: usize) -> bool {
        let found = (0..index)
            .rev()
            .find(|&j| self.hot.mounts[j].is_none() && self.hot.mount_ids.slot(j) == number);
        let Some(j) = found else { return false };
        if self.hot.mount_closed[j].is_some() {
            self.park_closed_trades(j);
        }
        let share = std::mem::take(&mut self.hot.mount_attribution[j]);
        let took = share != MountAttribution::default();
        if took {
            debug_assert!(
                !self.cold.pending_owners.contains_key(number),
                "one holder: a stopped slot's share and a pending row of one id"
            );
            self.hot.mount_attribution[index] = share;
        }
        let keys: Vec<OrderIdKey> = self.hot.orders.keys_where(|f| f.mount == Some(j));
        for key in keys {
            if self.working_reduce_only(key).is_some() {
                self.set_mount_of_key(key, index);
            }
        }
        took
    }

    /// **Forget stopped id `id` once nothing of it is left** (decision 0113's verdict 5): no live slot runs it, every row
    /// of every slot it left and of its pending ledger is flat, none of those slots' orders still works, and no restored
    /// order of it waits. The file then forgets it (`unmount`), and its parked closed trades and its pending row's park
    /// go. An id that is no park (a waiting mount's) is left alone.
    ///
    /// How often: once per stop, per end of a stopped mount's order (its event or its fill), per bound park, per adopted
    /// order of a parked id that ended, and per reconcile pass's restore that judged one.
    pub(crate) fn share_forget_when_done(&mut self, id: MountId) {
        if self.hot.mount_ids.live_slot(id, &self.hot.mounts).is_some() {
            return;
        }
        let slots: Vec<usize> = (0..self.hot.mounts.len())
            .filter(|&j| self.hot.mounts[j].is_none() && self.hot.mount_ids.slot(j) == id)
            .collect();
        let pending = self.cold.pending_owners.get(id).filter(|p| p.parked);
        if slots.is_empty() && pending.is_none() {
            return;
        }
        let rows_left = slots.iter().any(|&j| holds_position(&self.hot.mount_attribution[j]))
            || pending.and_then(|p| p.ledger.as_ref()).is_some_and(holds_position);
        let orders_left = slots.iter().any(|&j| {
            let keys = self.hot.orders.keys_where(|f| f.mount == Some(j));
            keys.into_iter().any(|k| self.working_reduce_only(k).is_some())
        });
        let restored_left = self.cold.restored_orders.values().any(|(o, _)| o.mount_id == id);
        if rows_left || orders_left || restored_left {
            return;
        }
        self.record_owner(vike_execution::order_owners::OrderOwnerRecord::Unmount { mount_id: id });
        self.cold.pending_closed.remove(id);
        self.cold.pending_owners.with(&mut self.rare, |t| {
            let floor = t.get(id).and_then(|p| p.ids_floor);
            match floor {
                // its id floor stays for a mount of the id (decision 0313)
                Some(_) => {
                    if let Some(p) = t.get_mut(id) {
                        (p.ledger, p.own, p.parked) = (None, None, false);
                    }
                }
                None => {
                    t.remove(id);
                }
            }
        });
        self.shares_parked_recompute();
    }

    /// Every non-zero row of a PARKED share, oldest first: the slots that park ([`Self::slot_parks`]) by index, then the
    /// pending rows a hand trade bounds ([`Self::share_bounded`]) by id text, each with the engine that books it (a
    /// slot's by its route, a pending row's as [`Self::pending_share_rows`] finds it).
    ///
    /// How often: once per park bound ([`Self::share_clamp`]) and per mount refused on a parked share.
    fn parked_rows(&self) -> Vec<ShareParkRow> {
        let mut rows = Vec::new();
        for j in (0..self.hot.mounts.len()).filter(|&j| self.slot_parks(j)) {
            let id = self.hot.mount_ids.slot(j);
            let own = self.cold.mount_vs[j];
            for (key, account, size) in self.mount_open_rows(j) {
                let leg = (account.is_some() || key != own || !self.own_row_holds(j, key))
                    .then_some((key, account));
                let engine = self.mount_row_engine(j, key.venue, account.as_ref());
                rows.push(ShareParkRow { id, slot: Some(j), leg, engine, key, size });
            }
        }
        rows.extend(self.pending_share_rows(true));
        rows
    }

    /// Every non-zero row of the pending rows whose [`Self::share_bounded`] is `bounded`, by id text, each with the
    /// engine that books it: the own row's by the account its line names, a leg's by its own account, else the own
    /// row's engine on its own venue and that venue's sole account on another. A row whose line names no instrument
    /// this build reads is in neither list.
    ///
    /// How often: once per park bound, per mount refused on a parked share, and per operator's share measured.
    fn pending_share_rows(&self, bounded: bool) -> Vec<ShareParkRow> {
        let mut rows = Vec::new();
        if self.rare & RARE_PENDING_OWNERS == 0 {
            return rows;
        }
        let mut pending: Vec<(MountId, &OrderOwnerPending)> = (self.cold.pending_owners.iter())
            .filter(|&(id, p)| self.share_bounded(id, p) == bounded)
            .collect();
        pending.sort_unstable_by(|a, b| a.0.name().cmp(b.0.name()));
        for (id, p) in pending {
            let (Some(ledger), Some((own, own_account))) = (p.ledger.as_ref(), p.own) else {
                continue;
            };
            let own_engine = self.engine_index_for_route_key(AccountRef {
                venue: own.venue,
                label: own_account.unwrap_or_default(),
            });
            if let Some(engine) = own_engine.filter(|_| ledger.size.abs() > 1e-12) {
                let size = ledger.size;
                rows.push(ShareParkRow { id, slot: None, leg: None, engine, key: own, size });
            }
            for l in ledger.legs.iter().filter(|l| l.attr.size.abs() > 1e-12) {
                let engine = match l.account {
                    Some(label) => {
                        self.engine_index_for_route_key(AccountRef { venue: l.key.venue, label })
                    }
                    None if l.key.venue == own.venue => own_engine,
                    None => self.engine_index_for_sole_account_of(l.key.venue),
                };
                if let Some(engine) = engine {
                    let (key, leg, size) = (l.key, Some((l.key, l.account)), l.attr.size);
                    rows.push(ShareParkRow { id, slot: None, leg, engine, key, size });
                }
            }
        }
        rows
    }

    /// **What the waiting mounts' shares hold of `key` on engine `engine_index`**: the rows of every pending row whose
    /// mount waits for its slot ([`Self::share_bounded`] false), each `(its id, its signed size)`, by id text: a
    /// running strategy's share, which the operator's is measured without (`cold/closing_only.rs`'s
    /// [`Self::closing_shares`]).
    ///
    /// How often: once per park bound (`share_clamp`) and per operator's order judged.
    pub(crate) fn share_waiting_on(
        &self,
        engine_index: usize,
        key: vike_model::InstrumentKey,
    ) -> Vec<(MountId, f64)> {
        let rows = self.pending_share_rows(false).into_iter();
        rows.filter(|r| r.engine == engine_index && r.key == key).map(|r| (r.id, r.size)).collect()
    }

    /// **A forced close's part booked into a WAITING mount's share**, as a running one's books it
    /// (`cold/closed_trades.rs`'s `book_liquidation_with`): the row of waiting id `id` that holds `key` on engine
    /// `engine_index` (the one [`Self::share_waiting_on`] listed) folds the closing `(side, qty, price)` by `value` and
    /// `commission` as the account booked them, goes on that engine's lot, and its line goes to the ownership file.
    ///
    /// How often: never on a bench row; live, once per part of a forced close a waiting mount's share holds (the first
    /// seconds after a restart).
    #[cold]
    #[inline(never)]
    pub(crate) fn share_waiting_fold(
        &mut self,
        id: MountId,
        (engine_index, key): (usize, vike_model::InstrumentKey),
        (side, qty, price): (i32, f64, f64),
        (value, commission): (vike_model::ContractValue, f64),
    ) {
        let mut rows = self.pending_share_rows(false).into_iter();
        let Some(r) = rows.find(|r| r.id == id && r.engine == engine_index && r.key == key) else {
            return;
        };
        let lot = self.engine(engine_index).gate.limits.lot_for(key.symbol);
        self.cold.pending_owners.with(&mut self.rare, |t| {
            let Some(ledger) = t.get_mut(id).and_then(|p| p.ledger.as_mut()) else { return };
            let row = match r.leg {
                None => ledger,
                Some((key, account)) => ledger.leg_mut(key, account.as_ref()),
            };
            row.fold_fill(side, qty, price, value, commission);
            if let Some(lot) = lot {
                row.put_on_lot(lot);
            }
        });
        if self.rare & RARE_ORDER_OWNERS != 0 {
            let rec = self.pending_share_line(id, r.leg);
            self.record_owner(rec);
        }
    }

    /// **A fill or a forced close's part of the journal's TAIL folded into the share the `Snapshot` gave mount id `id`**
    /// (`cold/closed_trades.rs`'s `book_closed_tail`, at assembly, for an id the ownership file holds no ledger of): the
    /// `Snapshot`'s rows were written before the tail, which the restored account holds and they did not. Its live slot's
    /// row of `key` folds it as the fill lane does (its own row or the key's leg, then on the engine's lot and into the
    /// ownership file: `row_after_fold`), else its pending row's (its own row when its own instrument is `key` or it
    /// names none and holds no leg of `key`, else that leg; on the lot and into the file as a waiting fold's), the
    /// closing or opening `(side, qty, price)` at `value` and `commission` as the account booked them.
    ///
    /// How often: never on a bench row; once per fill and per forced close's part of the journal's tail at assembly, on
    /// a core whose ownership file holds no ledger of the id.
    #[cold]
    #[inline(never)]
    pub(crate) fn share_tail_fold(
        &mut self,
        id: MountId,
        (engine_index, key): (usize, vike_model::InstrumentKey),
        (side, qty, price): (i32, f64, f64),
        (value, commission): (vike_model::ContractValue, f64),
    ) {
        // shortcut: a tail fill on a second account of a venue folds into the row the mount's route books there, not one
        // keyed by that account; key it as the fill lane does (`mount_row_account_key`) if a several-account crash shows it
        if let Some(i) = self.hot.mount_ids.live_slot(id, &self.hot.mounts) {
            let own = self.fill_row_is_own(i, key.venue, key.symbol);
            let attr = if own {
                &mut self.hot.mount_attribution[i]
            } else {
                self.hot.mount_attribution[i].leg_mut(key, None)
            };
            attr.fold_fill(side, qty, price, value, commission);
            if self.rare & RARE_ROW_AFTER_FOLD != 0 {
                self.row_after_fold(i, (own, None), key, engine_index, false);
            }
            return;
        }
        let lot = self.engine(engine_index).gate.limits.lot_for(key.symbol);
        let mut folded: Option<Option<ShareRowKey>> = None;
        self.cold.pending_owners.with(&mut self.rare, |t| {
            // only a share the `Snapshot` gave folds: an id it held no row of has no share to move
            let Some(p) = t.get_mut(id) else { return };
            let own = p.own;
            let Some(ledger) = p.ledger.as_mut() else { return };
            let held_leg = ledger.legs.iter().find(|l| l.key == key).map(|l| (key, l.account));
            let leg = match own {
                Some((own, _)) if own == key => None,
                Some(_) => Some(held_leg.unwrap_or((key, None))),
                None => held_leg,
            };
            let row = match leg {
                None => ledger,
                Some((key, account)) => ledger.leg_mut(key, account.as_ref()),
            };
            row.fold_fill(side, qty, price, value, commission);
            if let Some(lot) = lot {
                row.put_on_lot(lot);
            }
            folded = Some(leg);
        });
        if let Some(leg) = folded
            && self.rare & RARE_ORDER_OWNERS != 0
        {
            let rec = self.pending_share_line(id, leg);
            self.record_owner(rec);
        }
    }

    /// **Say that the strategies' shares hold more of a position than the account**, once where it appears, never per
    /// message: on engine `engine_index`, the live and the waiting mounts' shares of a key ([`Self::closing_shares`]),
    /// netted as the account nets them, past what the account holds on their side. A trade made outside (a hand trade
    /// at the venue, an operator's fill no law judges) lands in the operator's share (decision 0116), so a share can
    /// stand on lots the account no longer holds; the shares are left as they are. `fill` (`Some((key, its signed
    /// quantity))`, a fill no mount owns that is no forced close) says it for its key when it made the excess grow;
    /// `None` (an account's first reconcile pass) says it for every key a share holds there.
    ///
    /// How often: never on a bench row; live, once per fill no mount owns that is no forced close, and once per
    /// account's first reconcile pass.
    #[cold]
    #[inline(never)]
    pub(crate) fn share_say_over_account(
        &self,
        engine_index: usize,
        fill: Option<(vike_model::InstrumentKey, f64)>,
    ) {
        let mut keys: Vec<vike_model::InstrumentKey> = fill.map(|f| f.0).into_iter().collect();
        if fill.is_none() {
            for i in (0..self.hot.mounts.len()).filter(|&i| self.hot.mounts[i].is_some()) {
                for (key, account, _) in self.mount_open_rows(i) {
                    let engine = self.mount_row_engine(i, key.venue, account.as_ref());
                    if engine == engine_index && !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            }
            for r in self.pending_share_rows(false) {
                if r.engine == engine_index && !keys.contains(&r.key) {
                    keys.push(r.key);
                }
            }
        }
        for key in keys {
            let shares = self.closing_shares(engine_index, key);
            let net: f64 = shares.mounts.iter().map(|m| m.1).sum();
            let held = shares.operator + net;
            // what the shares hold past the account on their side, opposite shares netted (door P8)
            let over = |held: f64| (net.abs() - (held * net.signum()).max(0.0)).max(0.0);
            let grew = fill.is_none_or(|(_, moved)| over(held) > over(held - moved) + 1e-12);
            if over(held) > 1e-12 && grew {
                tracing::warn!(
                    target: "vike_core::core",
                    venue = %key.venue,
                    symbol = %key.symbol,
                    account = held,
                    shares = net,
                    over = over(held),
                    mounts = shares.mounts.len(),
                    "the strategies' shares hold more of the position than the account: a trade made \
                     outside them (a hand trade at the venue, an operator's fill) took it out of the account, \
                     and it lands in the operator's share, so a share stands on lots the account no longer holds"
                );
            }
        }
    }

    /// Whether the mount of id `id` WAITS for its slot as a share's holder: its pending row names its instrument and no
    /// hand trade bounds it ([`Self::share_bounded`] false). Such a mount owns its restored orders as a live one owns
    /// its own (`cold/closing_only.rs`'s `closing_owner`).
    ///
    /// How often: once per resting row no live mount minted, of a book the closing law judges; never per bar.
    pub(crate) fn share_waits(&self, id: MountId) -> bool {
        let row = self.cold.pending_owners.get(id);
        row.is_some_and(|p| p.own.is_some() && !self.share_bounded(id, p))
    }

    /// Whether slot `j`'s own row is the one `mount_open_rows` names `key` by: its own instrument's, non-zero.
    ///
    /// How often: once per row of a parked share listed (`parked_rows`).
    fn own_row_holds(&self, j: usize, key: vike_model::InstrumentKey) -> bool {
        key == self.cold.mount_vs[j] && self.hot.mount_attribution[j].size.abs() > 1e-12
    }

    /// **The park bound** (the stop-keep law's clamp): after a fill or a liquidation moved the account's position of `key`
    /// on engine `engine_index`, each parked row there keeps at most what the operator's share holds
    /// ([`Self::operator_share`]), oldest first: a row on the side of what is left keeps the smaller of the two, a row
    /// on the other side (or with nothing left) goes flat. Only the size shrinks (its average stays, and goes at flat);
    /// it books nothing. Each moved row's line goes to the ownership file, then its id may be done.
    ///
    /// Inside the account's restart window (its first pass owed, or a recovery's pass awaited) its position is not proven
    /// yet, so nothing is bounded there: the key waits (`CoreCold::share_clamp_waiting`) and the pass that closes the
    /// window bounds it ([`Self::share_clamp_waited`]).
    ///
    /// How often: once per fill no live mount owns while a share is parked, per venue liquidation then, and per key that
    /// waited at a landed pass; never on a bench row.
    #[cold]
    #[inline(never)]
    pub(crate) fn share_clamp(&mut self, engine_index: usize, key: vike_model::InstrumentKey) {
        if self.first_pass_owed(engine_index)
            || self.hot.status.engines.get(engine_index).is_some_and(|e| e.reconciling)
        {
            if !self.cold.share_clamp_waiting.contains(&(engine_index, key)) {
                self.cold.share_clamp_waiting.push((engine_index, key));
            }
            return;
        }
        let mut left = self.operator_share(engine_index, key);
        let rows = self.parked_rows();
        let mut moved: Vec<ShareParkRow> = Vec::new();
        for r in rows.into_iter().filter(|r| r.engine == engine_index && r.key == key) {
            let kept = if r.size * left > 0.0 {
                r.size.signum() * r.size.abs().min(left.abs())
            } else {
                0.0
            };
            left -= kept;
            if (kept - r.size).abs() > 1e-12 {
                self.share_row_bound(r, kept);
                moved.push(r);
            }
        }
        if moved.is_empty() {
            return;
        }
        for r in &moved {
            if self.rare & RARE_ORDER_OWNERS != 0 {
                let rec = match r.slot {
                    Some(j) => self.share_line(j, r.leg),
                    None => self.pending_share_line(r.id, r.leg),
                };
                self.record_owner(rec);
            }
        }
        for r in &moved {
            self.share_forget_when_done(r.id);
        }
        self.shares_parked_recompute();
    }

    /// **The park bound of every key that waited on engine `engine_index`** ([`Self::share_clamp`] per key), once a pass of
    /// its account landed: a hand fill inside the restart window moved the account's position while the bound waited
    /// for the pass (`CoreCold::share_clamp_waiting`), so the share is bounded here, with no later fill. A key no fill
    /// moved inside the window is not bounded here: a restart alone moves no park.
    ///
    /// How often: never on a bench row; live, once per delivered reconcile pass after a fill inside its window moved a
    /// key a parked share holds.
    #[cold]
    #[inline(never)]
    pub(crate) fn share_clamp_waited(&mut self, engine_index: usize) {
        let mut keys: Vec<vike_model::InstrumentKey> = Vec::new();
        self.cold.share_clamp_waiting.retain(|&(e, key)| {
            if e == engine_index {
                keys.push(key);
            }
            e != engine_index
        });
        for key in keys {
            self.share_clamp(engine_index, key);
        }
    }

    /// Row `r` of a parked share bounded to `size` (same side, smaller): flat, its average goes too.
    ///
    /// How often: once per row a park bound moves.
    fn share_row_bound(&mut self, r: ShareParkRow, size: f64) {
        let bound = |a: &mut MountAttribution| {
            a.size = size;
            if size.abs() <= 1e-12 {
                (a.size, a.average_price) = (0.0, 0.0);
            }
        };
        match r.slot {
            Some(j) => {
                let attr = &mut self.hot.mount_attribution[j];
                match r.leg {
                    None => bound(attr),
                    Some((key, account)) => bound(attr.leg_mut(key, account.as_ref())),
                }
            }
            None => self.cold.pending_owners.with(&mut self.rare, |t| {
                if let Some(ledger) = t.get_mut(r.id).and_then(|p| p.ledger.as_mut()) {
                    match r.leg {
                        None => bound(ledger),
                        Some((key, account)) => bound(ledger.leg_mut(key, account.as_ref())),
                    }
                }
            }),
        }
    }

    /// The ownership file's line of pending id `id`'s row (`leg`, `None` for its own) of a parked share: its own row's
    /// with the instrument and account its line named, and its park mark.
    ///
    /// How often: once per row of a pending park a bound moved.
    fn pending_share_line(
        &self,
        id: MountId,
        leg: Option<ShareRowKey>,
    ) -> vike_execution::order_owners::OrderOwnerRecord {
        let now = self.hot.config.clock.now_ms();
        let p = self.cold.pending_owners.get(id);
        let ledger = p.and_then(|p| p.ledger.clone()).unwrap_or_default();
        if let Some((key, account)) = leg {
            let row = ledger.legs.iter().find(|l| l.key == key && l.account == account);
            let row = row.map(|l| l.attr.clone()).unwrap_or_default();
            return vike_execution::order_owners::OrderOwnerRecord::ledger_row(
                id, &row, leg, None, false, now,
            );
        }
        let own = p.and_then(|p| p.own);
        let parked = p.is_some_and(|p| p.parked);
        vike_execution::order_owners::OrderOwnerRecord::ledger_row(
            id, &ledger, None, own, parked, now,
        )
    }

    /// **Another id's parked share on what mount `number` would trade** (the stop-keep law's refusal): the first parked
    /// row on engine `engine` of its own instrument, or of a leg's on that leg's book (`legs`), whose id is not
    /// `number`. `(the parked id, the symbol)`. Only a STOPPED strategy's share refuses: a pending row the file does
    /// not mark parked may be a runtime mount's its resurrection has not reached yet.
    ///
    /// How often: once per mount installed at run time (`install_mount`).
    pub(crate) fn share_parked_on(
        &self,
        number: MountId,
        own: (vike_model::InstrumentKey, usize),
        legs: &[(vike_model::InstrumentKey, usize)],
    ) -> Option<(MountId, vike_marketdata::Symbol)> {
        if self.rare & RARE_SHARES_PARKED == 0 {
            return None;
        }
        let rows = self.parked_rows();
        let stopped = |r: &ShareParkRow| {
            r.slot.is_some() || self.cold.pending_owners.get(r.id).is_some_and(|p| p.parked)
        };
        let hit = rows.iter().find(|r| {
            r.id != number
                && stopped(r)
                && std::iter::once(&own).chain(legs).any(|&(k, e)| r.key == k && r.engine == e)
        })?;
        Some((hit.id, hit.key.symbol))
    }
}
