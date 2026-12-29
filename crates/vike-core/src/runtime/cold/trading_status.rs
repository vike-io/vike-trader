//! **The trading-status cache** (decision 0305, step 2): ONE folded `vike_model::TradingStatus` per engine and
//! per mount, held in [`CoreHot::status`] and recomputed ONLY at a transition, by [`CoreThread::refresh_status`].
//! The reads ([`CoreThread::engine_status`], [`CoreThread::mount_status`], [`CoreThread::leg_status`]) are one
//! indexed load: the pre-mint gate (step 3) reads a mount's per intent, the strategy hook and read (step 5) the
//! same values, and the publish copies each engine's onto `vike_execution::VenueBlock::trading_status`.
//!
//! **The fold, per engine**, is the stricter of these by `vike_model::TradingStatus::fold` (order-free: at equal
//! step and lift the cause declared later wins): a stopped account (`AccountStopped`, or `AccountNotRunning` with
//! its reason for the placeholder of an account that did not start: [`CoreThread::retired_cause`]); the engine's
//! OWN ladder state, named by the explain chain below; the trade link to the gatewayhub (`GatewayLinkDown`, from
//! `Ingest::TradeLink`); the
//! gatewayhub's path to the venue (`VenueLinkDown`); orders held (`OrdersHeld`); the HALT file (`HaltFile`); a
//! first balance owed (`AwaitingFirstBalance`, `Reducing`), which only a delivered pass whose balance read did not fail
//! ends (`vike_execution::ReconcileReports::balance_failed`, 0246's door's own rule); a pass owed after a recovery that
//! may have LOST events (`AwaitingReconcile`, `Reducing`: the venue path back up, or the trade link's `EventsMissed`,
//! never a resume the gatewayhub's ring served), which only a delivered pass whose fetch BEGAN at or after the recovery
//! ends (`vike_execution::ReconcileReports::fetch_started_ms` against the recovery's instant, both on the wall clock: a
//! pass fetched before a reconnect and delivered after it ends nothing, and one that began after it and landed before
//! the fact did owes nothing). A mount's status is the fold of its own engine's and of every engine its declared legs
//! trade on (decision 0293: a leg on another account, [`StatusBook::mount_legs`]) with its budget latch
//! (`MountBudgetLatch`, `Reducing`, by the one law `vike_risk::trading_status_mount`): a maker whose hedge account
//! halts hears it.
//!
//! **The explain chain** turns the engine's merged `Engine::trading_state` back into a cause without a cause stored
//! beside every remembered prior: under `Halted`, the panic safe state (`Fault`), the journal fence
//! (`JournalFence`), a publish panic (`Fault`); the link dead-man's hold (`LinkDeadman`); the node's floor at the
//! same strictness ([`StatusBook::node_cause`]); an account hold under `Reducing` (`AccountHold`); else what the
//! last ACCOUNT-scoped writer said ([`EngineStatus::account_cause`]: `OperatorAccount`, or `Restored` for a state an
//! engine was assembled or joined in). Every status is built through `TradingStatus`'s constructors, which hold a
//! cause to its step: a chain cause that cannot stand at the engine's step (`Restored` at `Reducing`) reads
//! `OperatorAccount`.
//!
//! ⚠ **No input here ever writes `Engine::trading_state`.** The `RiskGate` keeps judging the engine's own journaled
//! state, so a replay (which runs no drain and no hook) reaches the same answers; the facts only the host knows
//! (`vike_execution::TradingStatusFact`) are therefore not journaled, and a restarted core starts without them
//! until each producer says its initial state. A gate that read this cache instead would refuse live what a replay
//! admits.
//!
//! ⚠ **Every writer of an input calls [`CoreThread::refresh_status`] after its write**: the trading-state writers
//! of `cold/liveness.rs`, the latches of `cold/risk.rs` and `cold/mount_unlatch.rs`, the safe state,
//! the journal fence, the publish and teardown panics, an account's start and stop (`account_change.rs`), the
//! trade link (`execution_link.rs`), a delivered reconcile pass (`reconcile.rs`), the mount list
//! (`mount_runtime.rs`'s `recompute_mount_gates`), the engines a mount's legs resolve to (`rebuild_leg_values`, which
//! rebuilds [`StatusBook::mount_legs`]), the facts below and the assembly. A NEW writer must too: a debug build checks
//! the cache against a fresh fold at the drain-loop boundary ([`CoreThread::debug_assert_status_fresh`]) wherever the
//! run loop runs (every integration test, every downstream crate's test); vike-core's own unit tests drive `dispatch`
//! directly and ask [`CoreThread::status_is_fresh`] themselves. A release build has no trace of the check.
//!
//! Cold: the refresh is `O(engines + mounts × legs)`, allocation-free once its vectors are sized and panic-free (only
//! `get` lookups, because the safe state calls it). `since_ms` moves to the core's dispatch clock (the reading
//! `dispatch` takes of each message, `crate::snapshot::OrderWindows::now_ms`, never an engine's `now_ms`, which a
//! strategy's order rewrites) only when a status's `(state, cause)` changes. A status that has stood since the
//! assembly (which reads no clock: a replay core's clock reads are counted) is stamped with the dispatch reading of
//! the first publish ([`CoreThread::stamp_assembled_status`]), so the wire never says 0.

use super::*;
use vike_execution::TradingStatusFact;
use vike_model::{TradingStatus, TradingStatusCause};

/// The cache and the facts it is folded from that the core does not keep elsewhere. Not journaled, not
/// snapshotted, not state-hashed, like [`CoreCold::node_floor`] and [`CoreCold::account_holds`].
#[derive(Debug)]
pub(crate) struct StatusBook {
    /// Why [`CoreCold::node_floor`] is what it is; read only while the floor is not `Active`.
    pub(crate) node_cause: TradingStatusCause,
    /// The HALT sentinel as the host's mirror last said (`TradingStatusFact::HaltFile`); `false` until told.
    pub(crate) halt_file: bool,
    /// Per engine, by routing index (0 = the primary); sized by [`CoreThread::refresh_status`].
    pub(crate) engines: Vec<EngineStatus>,
    /// Per mount slot, parallel to [`CoreHot::mounts`]: its engines' statuses folded with its budget latch.
    pub(crate) mounts: Vec<TradingStatus>,
    /// Per mount slot: the engines its declared legs trade on other than its own (decision 0293), each once. Written
    /// only by [`CoreThread::rebuild_status_legs`], from `rebuild_leg_values` (the one writer of what a leg resolves
    /// to); empty for a mount that declared nothing.
    pub(crate) mount_legs: Vec<Vec<usize>>,
    /// A status still stands since the assembly (`since_ms` 0): the next publish stamps it
    /// ([`CoreThread::stamp_assembled_status`]).
    pub(crate) assembled: bool,
}

impl StatusBook {
    /// The book of a core assembled at `node_floor`: a `Halted` floor was restored (`Restored` stands at
    /// `Halted` only); a restored `Reducing` floor reads as the operator's word, the one cause free to stand at
    /// it, and true of what lifts it (only a node-wide `resume`).
    /// How often: once per core assembled.
    pub(crate) fn new(node_floor: TradingState) -> Self {
        let node_cause = if node_floor == TradingState::Halted {
            TradingStatusCause::Restored
        } else {
            TradingStatusCause::Operator
        };
        StatusBook {
            node_cause,
            halt_file: false,
            engines: Vec::new(),
            mounts: Vec::new(),
            mount_legs: Vec::new(),
            assembled: true,
        }
    }
}

/// One engine's facts and its cached status.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EngineStatus {
    /// Why an ACCOUNT-scoped writer left the engine where it is: `OperatorAccount`, or `Restored` (the engine
    /// came up in the state, at the assembly or a hot join).
    pub(crate) account_cause: TradingStatusCause,
    /// The gatewayhub reported the path to the venue down (`TradingStatusFact::VenueLink`).
    pub(crate) venue_down: bool,
    /// The account runs with its orders held (`TradingStatusFact::OrdersHeld`).
    pub(crate) orders_held: bool,
    /// The first balance is owed (`TradingStatusFact::FirstBalancePending`) and no pass has landed one.
    pub(crate) first_pass_owed: bool,
    /// A delivered reconcile pass has landed for this engine: it has a reconcile leg.
    pub(crate) has_passed: bool,
    /// A delivered pass whose balance read did not fail has landed: a later `FirstBalancePending` is stale.
    pub(crate) balance_landed: bool,
    /// When the latest delivered pass that says so BEGAN (`vike_execution::ReconcileReports::fetch_started_ms`): a
    /// recovery at or before it owes nothing, whichever of the two the core heard first.
    pub(crate) last_pass_started_ms: Option<i64>,
    /// Events may have gone unseen ([`CoreThread::status_events_missed`]) and no delivered pass that BEGAN after that
    /// has landed yet.
    pub(crate) reconciling: bool,
    /// When the latest recovery happened (epoch ms on the wall clock the reconcile manager's passes are stamped with,
    /// `vike_execution::ReconcileReports::fetch_started_ms`): only a pass that began at or after it ends the wait.
    pub(crate) recovered_ms: i64,
    /// THE CACHE.
    pub(crate) status: TradingStatus,
    /// The strongest cause active on the engine under which NO order leaves, whatever the fold above kept
    /// ([`CoreThread::engine_blocked`]): the fold keeps one cause, and an operator's `Halted` would otherwise hide
    /// a down link, so a covered exit would pass the drain into a client that cannot send it. Refreshed with it.
    pub(crate) blocked: Option<TradingStatus>,
}

impl EngineStatus {
    /// How often: once per engine's first status refresh (the assembly, a hot join).
    fn new(route: Option<AccountRef>, now: i64) -> Self {
        EngineStatus {
            account_cause: TradingStatusCause::Restored,
            venue_down: false,
            orders_held: false,
            first_pass_owed: false,
            has_passed: false,
            balance_landed: false,
            last_pass_started_ms: None,
            reconciling: false,
            recovered_ms: 0,
            status: TradingStatus::active(route, now),
            blocked: None,
        }
    }
}

/// `next` with `prior`'s `since_ms` when the two say the same `(state, cause)`, else stamped `now`.
/// How often: once per engine and per mount of a status refresh.
fn carried(prior: TradingStatus, next: TradingStatus, now: i64) -> TradingStatus {
    since(next, if same(prior, next) { prior.since_ms() } else { now })
}

/// `status` standing since `since_ms`. Rebuilt through the constructor from a status that already stands at its
/// step, so it cannot fail; `status` unchanged is the unreachable answer.
/// How often: once per status a refresh carries or the first publish stamps.
fn since(status: TradingStatus, since_ms: i64) -> TradingStatus {
    match status.cause() {
        None => TradingStatus::active(status.route(), since_ms),
        Some(cause) => {
            TradingStatus::new(status.route(), status.state(), cause, since_ms).unwrap_or(status)
        }
    }
}

/// Whether two statuses say the same thing (`since_ms` aside): what a refresh and the freshness check compare.
/// How often: a few times per engine and per mount of a status refresh; per engine and mount of every drain boundary in
/// a debug build (`status_is_fresh`).
fn same(a: TradingStatus, b: TradingStatus) -> bool {
    (a.state(), a.cause()) == (b.state(), b.cause())
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **The folded status of engine `index`** (routing index, 0 = the primary). `None` for an index the core does
    /// not hold.
    /// How often: once per [`Self::leg_status`] read, and per mount and leg of a status refresh (`fold_mount`). Never
    /// per bar, and never per order on a usual backtest (see [`Self::mount_status`]).
    pub(crate) fn engine_status(&self, index: usize) -> Option<TradingStatus> {
        self.hot.status.engines.get(index).map(|e| e.status)
    }

    /// **The folded status of mount slot `mount`**: its own engine's and its legs' engines' with its budget latch.
    /// THE value step 3's pre-mint gate reads per intent of the mount's own symbol, and the operator's resume says
    /// (`mount_policy.rs`). `None` for a slot the core does not hold.
    /// How often: never per order on a core whose status gate has nothing to refuse (a usual backtest:
    /// `status_gate.rs`'s `status_denial` answers before this read). On any other core once per order the gate judges
    /// on the mount's own account, past its kept all-clear. Also per route of a status tell and per operator resume.
    /// Never per bar.
    pub(crate) fn mount_status(&self, mount: usize) -> Option<TradingStatus> {
        self.hot.status.mounts.get(mount).copied()
    }

    /// **The strongest cause under which no order leaves engine `index`**, active whatever the folded status says
    /// ([`EngineStatus::blocked`]): the drain judges by it first (decision 0305's "not running or stopped" and "link
    /// down" columns hold when causes combine). `None` when none is active, or for an index the core does not hold.
    /// How often: never on a core whose status gate has nothing to refuse (a usual backtest); on any other core once
    /// per whole verb the gate judges (`judge_status`), past its kept all-clear. Never per bar.
    pub(crate) fn engine_blocked(&self, index: usize) -> Option<TradingStatus> {
        self.hot.status.engines.get(index).and_then(|e| e.blocked)
    }

    /// **The status of mount `mount`'s declared leg on engine `index`** (decision 0293: a leg trades another
    /// account): that engine's status with the mount's budget latch, the one route's (verdict 6: an event per route).
    /// `since_ms` is the engine's, or the mount's while the latch is what the status says.
    /// How often: never per order on a usual backtest (the status gate answers before this read); once per order the
    /// gate judges on a leg's other account, past its kept all-clear, and per route of a status tell
    /// (`mount_trading_of`). Never per bar.
    pub(crate) fn leg_status(&self, mount: usize, index: usize) -> Option<TradingStatus> {
        // the latch first: read before it, the engine's status was copied twice on the unlatched path
        if !self.hot.mount_latched.get(mount).copied().unwrap_or(false) {
            return self.engine_status(index);
        }
        let engine = self.engine_status(index)?;
        let since = self.mount_status(mount).map_or(engine.since_ms(), |m| m.since_ms());
        Some(vike_risk::trading_status_mount(engine, engine.route(), Some(since)))
    }

    /// **Recompute the cache.** Sets `dirty` when a status changed, so a publish follows. The drain's status gate
    /// judges every route again after it (`CoreCold::status_clear`).
    /// How often: once per write of one of the cache's inputs (the module doc lists the writers) and once at the
    /// assembly; never per message, bar, order or fill.
    #[cold]
    #[inline(never)]
    pub(crate) fn refresh_status(&mut self) {
        self.cold.status_clear.clear();
        // The dispatch's own reading, never an engine's `now_ms` (a strategy's order resets it to its event's time).
        let now = self.hot.order_windows.now_ms().unwrap_or(0);
        let count = self.hot.extra_engines.len() + 1;
        // A slot made here is the engine's first status, not a transition: it changes nothing a publish owes.
        let known = self.hot.status.engines.len();
        for index in known..count {
            // the published status's route: the account the engine trades (`vike_model::TradingStatus`, typed)
            let route = Some(self.account_key(index));
            self.hot.status.engines.push(EngineStatus::new(route, now));
        }
        let mut changed = false;
        for index in 0..count {
            let Some(prior) = self.hot.status.engines.get(index).copied() else { continue };
            let next = carried(prior.status, self.fold_engine(index, &prior), now);
            changed |= index < known && !same(prior.status, next);
            let blocked = self.fold_blocked(index, &prior);
            if let Some(slot) = self.hot.status.engines.get_mut(index) {
                slot.status = next;
                slot.blocked = blocked;
            }
        }
        // the restart window's one bit, the only writer after every write of the flag (`RARE_FIRST_PASS_OWED`)
        if self.hot.status.engines.iter().any(|e| e.first_pass_owed) {
            self.rare |= RARE_FIRST_PASS_OWED;
        } else {
            self.rare &= !RARE_FIRST_PASS_OWED;
        }
        self.hot.status.mounts.truncate(self.hot.mounts.len());
        for mount in 0..self.hot.mounts.len() {
            let next = self.fold_mount(mount);
            match self.hot.status.mounts.get_mut(mount) {
                Some(prior) => {
                    let next = carried(*prior, next, now);
                    if !same(*prior, next) {
                        changed = true;
                        // the mount's not-active policy answers the change at the boundary (`mount_policy.rs`)
                        self.cold
                            .mount_policy_due
                            .with(&mut self.rare, |due| due.push((mount, *prior, next)));
                    }
                    *prior = next;
                }
                None => self.hot.status.mounts.push(since(next, now)),
            }
        }
        // the drain's status gate's one bit, written with the cache it stands for (`RARE_STATUS_NOT_ACTIVE`)
        let active = |s: TradingStatus| s.state() == TradingState::Active;
        let not_active =
            self.hot.status.engines.iter().any(|e| !active(e.status) || e.blocked.is_some())
                || !self.hot.status.mounts.iter().copied().all(active);
        set_rare_flag(&mut self.rare, RARE_STATUS_NOT_ACTIVE, not_active);
        if changed {
            self.hot.dirty = true;
            // each change a mount will hear, in order, whatever comes before its next tell (the owner's В4)
            self.queue_status_changes();
        }
        // The mounts hear what moved, and a new mount its start (decision 0305), before their next hook or order event
        // and at the drain-loop boundary, after the not-active policy (`drive_strategy_trading_status`). Set on every refresh: the tell compares by value, so an unmoved
        // status is told nothing, and a mount added with no status change is still told.
        self.rare |= RARE_STATUS_TELL;
    }

    /// The fold of engine `index` from `facts` (module doc), its `since_ms` unset. `TradingStatus::fold` is
    /// order-free (a tie keeps the cause declared later), so the list's order says nothing.
    /// How often: once per engine of a status refresh; per engine of every drain boundary in a debug build
    /// (`status_is_fresh`).
    fn fold_engine(&self, index: usize, facts: &EngineStatus) -> TradingStatus {
        use TradingStatusCause as Cause;
        let e = self.engine(index);
        let route = facts.status.route();
        let own = e.trading_state;
        let caused = |on: bool, cause| on.then(|| TradingStatus::caused(route, cause, 0));
        // A cause the chain names that cannot stand at the engine's own step (a `Restored` engine that came back
        // `Reducing`: `Restored` stands at `Halted` only) reads as the operator's word, the one cause free to stand
        // at any step, and true of what lifts it.
        let ladder = (own != TradingState::Active).then(|| {
            let cause = self.ladder_cause(index, own, facts.account_cause);
            TradingStatus::new(route, own, cause, 0)
                .or_else(|| TradingStatus::new(route, own, Cause::OperatorAccount, 0))
        });
        let candidates = [
            self.is_retired(index)
                .then(|| TradingStatus::caused(route, self.retired_cause(index), 0)),
            ladder.flatten(),
            caused(self.execution_link_is_down(self.account_key(index)), Cause::GatewayLinkDown),
            caused(facts.venue_down, Cause::VenueLinkDown),
            caused(facts.orders_held, Cause::OrdersHeld),
            caused(self.hot.status.halt_file, Cause::HaltFile),
            caused(facts.first_pass_owed, Cause::AwaitingFirstBalance),
            caused(facts.reconciling, Cause::AwaitingReconcile),
        ];
        candidates.into_iter().flatten().fold(TradingStatus::active(route, 0), TradingStatus::fold)
    }

    /// The strongest of engine `index`'s active causes under which no order leaves (`vike_risk`'s
    /// `trading_status_admits` refuses everything but a cancel under each), folded by the one rule; `None` when
    /// none is. The journal fence is not one of them: a covered exit still leaves unrecorded
    /// (`vike_execution::Engine::leaves_unrecorded`), so a journal outage never traps a position.
    /// How often: once per engine of a status refresh.
    fn fold_blocked(&self, index: usize, facts: &EngineStatus) -> Option<TradingStatus> {
        use TradingStatusCause as Cause;
        let route = facts.status.route();
        let caused = |on: bool, cause| on.then(|| TradingStatus::caused(route, cause, 0));
        let faulted = self.cold.safe_state_entered || self.cold.fault.is_some();
        [
            // a placeholder's account did not start: its own cause, never `AccountStopped`
            self.is_retired(index)
                .then(|| TradingStatus::caused(route, self.retired_cause(index), 0)),
            caused(self.execution_link_is_down(self.account_key(index)), Cause::GatewayLinkDown),
            caused(facts.venue_down, Cause::VenueLinkDown),
            caused(facts.orders_held, Cause::OrdersHeld),
            caused(faulted, Cause::Fault),
        ]
        .into_iter()
        .flatten()
        .reduce(TradingStatus::fold)
    }

    /// Mount `mount`'s status from the cached ones of its own engine and of its legs' engines
    /// ([`StatusBook::mount_legs`]), and its latch, its `since_ms` unset: the route that says the worst is the one
    /// the mount hears. A slot whose engine the core does not hold (none is bound so) reads `Active` with no route:
    /// the slot keeps its place.
    /// How often: once per mount of a status refresh; per mount of every drain boundary in a debug build
    /// (`status_is_fresh`).
    fn fold_mount(&self, mount: usize) -> TradingStatus {
        let engine = self.hot.mount_engine.get(mount).and_then(|&index| self.engine_status(index));
        let engine = engine.unwrap_or(TradingStatus::active(None, 0));
        let legs = self.hot.status.mount_legs.get(mount).map_or(&[][..], Vec::as_slice);
        let folded = legs
            .iter()
            .filter_map(|&index| self.engine_status(index))
            .fold(engine, TradingStatus::fold);
        let latched = self.hot.mount_latched.get(mount).copied().unwrap_or(false);
        vike_risk::trading_status_mount(folded, engine.route(), latched.then_some(0))
    }

    /// **Rebuild [`StatusBook::mount_legs`]**: per mount slot, the engines its declared legs trade on other than its
    /// own, as `leg_engine` resolves each (the engine its orders book on), before the refresh that follows every such
    /// change.
    /// How often: once per `rebuild_leg_values` (`strategy_drive/views.rs`), the one writer of what a leg resolves to:
    /// the assembly, a mount or unmount, an account change; never per bar.
    #[cold]
    pub(crate) fn rebuild_status_legs(&mut self) {
        let legs = (0..self.hot.mounts.len()).map(|mount| self.leg_engines_of(mount)).collect();
        self.hot.status.mount_legs = legs;
    }

    /// Mount `mount`'s row of [`Self::rebuild_status_legs`]; empty for a mount that declared nothing (or a slot that
    /// holds no mount).
    /// How often: once per mount of [`Self::rebuild_status_legs`].
    fn leg_engines_of(&self, mount: usize) -> Vec<usize> {
        let (Some(legs), Some(Some(m))) =
            (self.hot.mount_symbols.get(mount), self.hot.mounts.get(mount))
        else {
            return Vec::new();
        };
        let own = self.hot.mount_engine.get(mount).copied();
        let mut out = Vec::new();
        for leg in legs {
            let venue = self.leg_venue(mount, leg.name_key, m.venue);
            let index = self.leg_engine(mount, leg.name_key, venue);
            if Some(index) != own && !out.contains(&index) {
                out.push(index);
            }
        }
        out
    }

    /// **Why the STOPPED engine `index` does not trade**: a placeholder of an account that did not start
    /// (`spawn.rs`'s `not_running_placeholder`, decision 0305's ruling 3) reads that account's NOT RUNNING row
    /// (`AccountNotRunning` with its reason), every other tombstone `AccountStopped`.
    /// How often: twice per stopped engine or placeholder of a status refresh, and once per order the drain's status
    /// gate judges on one; never on a core with none.
    pub(crate) fn retired_cause(&self, index: usize) -> TradingStatusCause {
        let account = self.account_key(index);
        let listed = self.hot.config.not_running.iter().any(|nr| nr.account_key() == Some(account));
        if self.is_placeholder(index) && listed {
            self.not_running_cause(account)
        } else {
            TradingStatusCause::AccountStopped
        }
    }

    /// **The explain chain** (module doc): the cause of engine `index`'s own `state` (not `Active`).
    /// How often: once per engine not `Active` of a status refresh.
    fn ladder_cause(
        &self,
        index: usize,
        state: TradingState,
        account_cause: TradingStatusCause,
    ) -> TradingStatusCause {
        use TradingStatusCause as Cause;
        if state == TradingState::Halted {
            if self.cold.safe_state_entered {
                return Cause::Fault;
            }
            if self.cold.journal_fence_halt.is_some() {
                return Cause::JournalFence;
            }
            if self.cold.fault.is_some() {
                return Cause::Fault;
            }
        }
        if self.link_held(index) {
            return Cause::LinkDeadman;
        }
        if self.cold.node_floor != TradingState::Active
            && self.cold.node_floor.strictness() == state.strictness()
        {
            return self.hot.status.node_cause;
        }
        if state == TradingState::Reducing && self.cold.account_holds.contains_key(&index) {
            return Cause::AccountHold;
        }
        account_cause
    }

    /// Engine `index`'s facts, its slot made first if the engine is newer than the last refresh.
    /// How often: once per fact, delivered pass or account-scoped write folded into the cache.
    fn status_facts(&mut self, index: usize) -> Option<&mut EngineStatus> {
        if self.hot.status.engines.len() <= index {
            self.refresh_status();
        }
        self.hot.status.engines.get_mut(index)
    }

    /// **What an account-scoped writer says** of engine `index` (`OperatorAccount`, or `Restored` for an engine that
    /// joined in its state). The caller refreshes.
    /// How often: once per account-scoped trading-state write (`cold/liveness.rs`).
    pub(crate) fn status_account_cause(&mut self, index: usize, cause: TradingStatusCause) {
        if let Some(facts) = self.status_facts(index) {
            facts.account_cause = cause;
        }
    }

    /// **Engine `index` may have missed events up to `at_ms`** (the venue path came back up; the trade link said
    /// `EventsMissed`): fills may have landed unseen, so an engine with a reconcile leg (it owes or has had a pass) waits
    /// for a delivered pass that BEGAN at or after `at_ms` (the owner's ruling 2 of 2026-11-25). A recovery that provably
    /// lost nothing (a trade-link resume the ring served, the link dead-man's release) does not come here. `at_ms` is on the wall clock the
    /// manager stamps its passes with (`ReconcileReports::fetch_started_ms`); a second recovery before the pass moves
    /// the mark on. A pass that BEGAN at or after `at_ms` and landed first (the fact rides the account's lane through
    /// the forwarder, the pass the driver's straight onto the core's) already answered it. An engine with no leg
    /// (reconcile off, paper) never waits. The caller refreshes.
    /// How often: once per recovery that may have lost events (the venue path back up, the trade link's
    /// `EventsMissed`); never in a usual backtest (no host fact).
    pub(crate) fn status_events_missed(&mut self, index: usize, at_ms: i64) {
        if let Some(facts) = self.status_facts(index)
            && (facts.has_passed || facts.first_pass_owed)
            && !facts.last_pass_started_ms.is_some_and(|started| started >= at_ms)
        {
            facts.reconciling = true;
            facts.recovered_ms = facts.recovered_ms.max(at_ms);
        }
    }

    /// **A delivered reconcile pass landed for engine `index`** (`reconcile_reports`, beside the restored stops' own
    /// release), its fetch begun at `fetch_started_ms`: the first balance owed is over unless its balance read failed
    /// (`balance_failed`: 0246's door keeps refusing then, `ReconcileFirstBalance::fail`), and a recovery's wait is over
    /// when the pass began at or after the recovery. A pass fetched before a reconnect and delivered after it (or one
    /// that cannot say when it began) leaves the wait standing. A parked share whose bound waited for the pass (a hand
    /// fill inside the window) is bounded then ([`Self::share_clamp_waited`]), and the account's FIRST pass says a
    /// share it finds over the account ([`Self::share_say_over_account`]).
    /// How often: once per delivered reconcile pass; never in a backtest (no pass).
    pub(crate) fn status_pass_landed(
        &mut self,
        index: usize,
        fetch_started_ms: Option<i64>,
        balance_failed: bool,
    ) {
        let mut first = false;
        if let Some(facts) = self.status_facts(index) {
            first = !facts.has_passed;
            facts.has_passed = true;
            if !balance_failed {
                facts.balance_landed = true;
                facts.first_pass_owed = false;
            }
            if let Some(started) = fetch_started_ms {
                facts.last_pass_started_ms =
                    Some(facts.last_pass_started_ms.map_or(started, |last| last.max(started)));
                if started >= facts.recovered_ms {
                    facts.reconciling = false;
                }
            }
        }
        self.refresh_status();
        // a hand fill inside the window this pass may have closed bounds a parked share now (`share_clamp` waited)
        if !self.cold.share_clamp_waiting.is_empty() {
            self.share_clamp_waited(index);
        }
        // shortcut: a later pass that rewrites a position (`hybrid`/`synthesize`, off by default) is not said; say it
        // there when one is armed
        if first {
            self.share_say_over_account(index, None);
        }
    }

    /// **Fold one host fact** (`Ingest::TradingStatusFact`). A route key no RUNNING engine carries is said and
    /// ignored, as `note_execution_link` does. `#[inline(never)]`: cold code stays out of `dispatch`'s frame.
    /// How often: once per host fact (`Ingest::TradingStatusFact`), per fact an account's start carries and per first
    /// pass owed at the assembly; never in a usual backtest.
    #[inline(never)]
    pub(crate) fn note_trading_status_fact(&mut self, fact: TradingStatusFact) {
        let route_key = match fact {
            TradingStatusFact::HaltFile { engaged } => {
                self.hot.status.halt_file = engaged;
                self.refresh_status();
                return;
            }
            TradingStatusFact::OrdersHeld { route_key }
            | TradingStatusFact::VenueLink { route_key, .. }
            | TradingStatusFact::EventsMissed { route_key, .. }
            | TradingStatusFact::FirstBalancePending { route_key } => route_key,
        };
        let Some(index) = self.running_engine_of(route_key) else {
            tracing::warn!(
                target: "vike_core::core",
                route_key = %route_key,
                ?fact,
                "trading-status fact for an account this core runs no engine for — ignored"
            );
            return;
        };
        let mut back = None;
        if let Some(facts) = self.status_facts(index) {
            match fact {
                TradingStatusFact::OrdersHeld { .. } => facts.orders_held = true,
                TradingStatusFact::VenueLink { up, at_ms, .. } => {
                    back = (up && facts.venue_down).then_some(at_ms);
                    facts.venue_down = !up;
                }
                TradingStatusFact::EventsMissed { at_ms, .. } => back = Some(at_ms),
                // A pass that already landed a balance answered it: a fact that arrives behind its pass wedges nothing.
                TradingStatusFact::FirstBalancePending { .. } => {
                    facts.first_pass_owed = !facts.balance_landed;
                }
                TradingStatusFact::HaltFile { .. } => {}
            }
        }
        if let Some(at_ms) = back {
            self.status_events_missed(index, at_ms);
        }
        self.refresh_status();
        // the engine's restored OPENING core arms wait for that pass too (`core_held.rs`'s entry holds)
        if matches!(fact, TradingStatusFact::FirstBalancePending { .. })
            && self.first_pass_owed(index)
        {
            self.hold_entry_arms(index);
        }
    }

    /// **Whether engine `index` owes its first reconcile pass** ([`EngineStatus::first_pass_owed`]): the restart window
    /// of decision 0246 as amended 2026-12-20, in which only a close leaves. Read directly, never through the fold,
    /// which may keep another cause at the same step.
    /// How often: once per order, release or sweep judged inside a restart window (those callers read
    /// `RARE_FIRST_PASS_OWED` first, the margin call's sweep per engine too), per `FirstBalancePending` fact and per
    /// delivered pass that finds stop holds; never in a usual backtest.
    pub(crate) fn first_pass_owed(&self, index: usize) -> bool {
        self.hot.status.engines.get(index).is_some_and(|e| e.first_pass_owed)
    }

    /// **Whether an order CLOSES on engine `index`** in the restart window: the control door's one rule
    /// (`vike_model::order_closes_position`) on the gate's own coverage figure and the order's size, both read on the
    /// lot as the gate reads a reduce (`Engine::cover_on_lot_of_key`, `judging` the order's own key, so its own quantity
    /// is never counted against it), and the venue's reduce-only capability.
    /// How often: once per order judged inside a restart window; never in a usual backtest (no restart).
    #[cold]
    #[inline(never)]
    pub(crate) fn closes_in_wait(
        &self,
        index: usize,
        symbol: vike_marketdata::Symbol,
        (side, qty, reduce_only): (i32, f64, bool),
        judging: &OrderIdKey,
    ) -> bool {
        let engine = self.engine(index);
        let (position, qty) = engine.cover_on_lot_of_key(symbol, (side, qty, reduce_only), judging);
        let enforced = engine.venue.clips_reduce_only();
        vike_model::order_closes_position(side, position, qty, reduce_only, enforced)
    }

    /// **The start's first passes owed** (`CoreConfig::first_pass_owed`), folded at the assembly as the facts they are,
    /// so no boundary of this core runs before the wait stands.
    /// How often: once per core assembled.
    #[cold]
    pub(crate) fn note_first_passes_owed(&mut self) {
        for route_key in std::mem::take(&mut self.hot.config.first_pass_owed) {
            self.note_trading_status_fact(TradingStatusFact::FirstBalancePending { route_key });
        }
    }

    /// **Stamp every status that has stood since the assembly** (`since_ms` 0: the assembly reads no clock) with the
    /// dispatch reading this publish is of, once: the wire never says 0. Nothing before the first dispatch stamps it.
    /// How often: once per publish until the first that follows a dispatch (it clears `StatusBook::assembled`): once
    /// per core as a rule.
    #[cold]
    #[inline(never)]
    pub(crate) fn stamp_assembled_status(&mut self) {
        let Some(now) = self.hot.order_windows.now_ms() else { return };
        for facts in &mut self.hot.status.engines {
            if facts.status.since_ms() == 0 {
                facts.status = since(facts.status, now);
            }
        }
        for status in &mut self.hot.status.mounts {
            if status.since_ms() == 0 {
                *status = since(*status, now);
            }
        }
        self.hot.status.assembled = false;
    }

    /// Whether the cache says what a fresh fold says (`(state, cause)` only), for every engine and mount.
    /// How often: once per drain boundary of a debug build, and where a test asks; never in a release build.
    #[cfg(any(test, debug_assertions))]
    pub(crate) fn status_is_fresh(&self) -> bool {
        let engines = self.hot.extra_engines.len() + 1;
        self.hot.status.engines.len() == engines
            && self.hot.status.mounts.len() == self.hot.mounts.len()
            && (0..engines).all(|i| {
                let facts = &self.hot.status.engines[i];
                same(facts.status, self.fold_engine(i, facts))
            })
            && (0..self.hot.mounts.len())
                .all(|m| same(self.hot.status.mounts[m], self.fold_mount(m)))
    }

    /// The SAFETY NET of the module doc: panics in a debug build when a writer forgot to refresh, at the drain-loop
    /// boundary. vike-core's unit tests never reach it (they drive `dispatch` directly, and their fixtures write engine
    /// state behind it): `tests/safety/trading_status.rs` asks [`Self::status_is_fresh`] itself.
    /// How often: once per drain boundary of a debug build (`hot/run_loop.rs`, `hot/history.rs`); never in a release
    /// build.
    #[cfg(debug_assertions)]
    pub(crate) fn debug_assert_status_fresh(&self) {
        assert!(
            self.status_is_fresh(),
            "the trading-status cache is stale: a writer of its inputs did not call `refresh_status` \
             (`runtime/cold/trading_status.rs`'s module doc)"
        );
    }
}
