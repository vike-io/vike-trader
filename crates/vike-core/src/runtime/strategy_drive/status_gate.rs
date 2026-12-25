//! HOT: runs on every strategy order of a usual run (`status_denial`); no split without an F0.
//! The drain's TRADING-STATUS gate (decision 0305, step 3 of its plan): a strategy's order is judged by the ONE
//! predicate, `vike_risk::trading_status_admits_whole`, on the status of the route it trades, inside
//! `drain_broker` BEFORE its order client id is minted and before any journal record. A refusal takes the drain's
//! own lane (`CoreThread::deny_legs_as`): one `Denied` per order id under ONE refusal id, and one `OrderDenied` on the bus
//! carrying the typed denial's catalog id (`vike_model::RefusalOrderDenial`), in the denial's word, as the gate says it.
//!
//! **The status** ([`CoreThread::order_status`]) is ONE read of the core's status cache (`trading_status.rs`, step 2
//! of the plan: `CoreThread::mount_status` for an order on the mount's own engine, `CoreThread::leg_status` for a leg
//! on another account), the account's every cause folded with the MOUNT's own budget latch (`MountBudgetLatch`,
//! `Reducing`, decision 0249). An order naming an account no engine runs has no cache row: it reads `Halted` with
//! `AccountNotRunning` and the account's `ArmingBlock` from `CoreConfig::not_running`.
//!
//! **Which verbs** (0305's verb table, its D cells; the table is `vike_model::OrderIntentKind::status_judged`, which
//! each arm of the drain, `drain_submission`'s and `drain_buffered_general`'s, reads as a constant):
//! - an order that LEAVES now (a `place`, a bracket, an order list, a combo) on the whole status, every leg against
//!   the position it trades (`Engine::cover_position_size`, the gate's own coverage figure, so the drain never
//!   refuses what the gate would admit), the verb WHOLE: one refused leg refuses every leg;
//! - an order the gate judges LATER (one the core holds for its release, judged at the release; an arm, judged at
//!   its fire) only on what that later judge cannot see: an account with no running engine, the mount's latch, and
//!   the restart window below;
//! - a modify only under the mount's latch, which no gate behind it sees ([`CoreThread::latch_refuses_modify`]), and
//!   in the restart window;
//! - a cancel and a mass cancel never.
//!
//! ⚠ **Every cause active on the route judges, not only the one the fold kept** ([`CoreThread::status_denial`]'s
//! order): a cause under which nothing leaves first, then the HALT file by the flag alone (the client's law), then
//! the restart window, then the folded status, then the latch.
//!
//! ⚠ **The restart window** (decision 0246's amendment of 2026-12-20): while the route's account owes its first
//! reconcile pass (`EngineStatus::first_pass_owed`, read directly, never through the fold) only a CLOSE leaves, by the
//! control door's one rule (`vike_model::order_closes_position`: covered by the position, or flagged on a venue that
//! puts the flag on the wire), every verb WHOLE: a reversal past flat and a combo are refused, never split, and so are
//! an opening arm and an opening order held for its release, whose later judge would see the same unadopted book. The
//! refusal is `awaiting-first-balance`. A modify is judged in the drain's modify arm
//! (`CoreThread::wait_refuses_modify`).
//!
//! ⚠ **The mount's budget latch is STRICTER at the drain than the `Reducing` its status shows**: every strategy
//! order but a cancel is refused under it, a reduce and a modify too, as the latch dropped the mount's whole output
//! before this gate (decision 0249's amendment of 2026-11-25): under the `flatten` mode
//! only the latch's own flatten closes the mount's position, and under `cancel_only` nothing the mount sends does, an
//! operator closes it (`crates/vike-core/src/runtime/watchdog/risk.rs`'s `latch_mount`). A strategy close beside the
//! flatten would be two plain sells against one long on a venue that puts no `reduce_only` on the wire.
//!
//! **The journal.** A refusal here writes NOTHING (no `StrategySubmit`, `MintedSubmit` or `Denied` report), and its
//! id comes from `CoreThread::mint_refusal_id`'s space, so the order-id sequence has no hole; a replay core runs no
//! drain and never meets it. `RiskGate::judge` keeps judging the engine's own journaled state behind it, which is
//! what judges an operator's order.
//!
//! Order cadence only: one status per buffered verb, one compare when it is `Active`; never the per-message fold. A
//! route a whole verb found clear is kept per mount slot until the next status refresh or plan move, so the slot's next
//! verb on it reads one compare ([`CoreThread::status_denial`], `CoreCold::status_clear`).

use super::*;
use crate::runtime::refusals::DrainRefusal;
use vike_marketdata::Symbol;
use vike_model::{ArmingBlock, RefusalOrderDenial, TradingStatus, TradingStatusCause};
use vike_risk::{OrderShape, trading_status_admits_whole};

/// Where an order of a mount lowers: its engine, or the ROUTE KEY of the account it names that no engine runs.
pub(super) type OrderRoute = Result<usize, AccountRef>;

/// `cause` at its fixed step, on no named route (the drain reads only the state and the cause).
fn caused(cause: TradingStatusCause) -> TradingStatus {
    TradingStatus::caused(None, cause, 0)
}

/// `Active`, on no named route.
fn active() -> TradingStatus {
    TradingStatus::active(None, 0)
}

/// What the mount's budget latch stands at: closing only.
fn latch_status() -> TradingStatus {
    caused(TradingStatusCause::MountBudgetLatch)
}

impl<C: ExecutionClient> CoreThread<C> {
    /// **Where mount `mount_index`'s order on its leg `name` (on `venue`) lowers**: a leg named by its account
    /// (decision 0293), that account's engine; any other name, `EngineRoute::Mount`'s. `Err` names the route key of
    /// an account no engine runs: such a leg's, or the venue's default account when the root named it NOT RUNNING
    /// (decision 0156, `lower_submit`'s same refusal). An unknown venue keeps engine 0, as `lower_submit` does.
    pub(super) fn order_route(
        &self,
        mount_index: usize,
        name: Symbol,
        venue: vike_model::Venue,
    ) -> OrderRoute {
        if let Some(label) =
            self.leg_named_by_account(mount_index, name).and_then(|leg| leg.account.as_ref())
        {
            let key = mount_account(venue, Some(*label));
            return self.engine_index_for_route_key(key).ok_or(key);
        }
        match self.route_of_venue(EngineRoute::Mount(mount_index), venue) {
            Some(i) => Ok(i),
            // the venue's default account, built only when no engine answered
            None => {
                let key = AccountRef::sole_account_of(venue);
                if self.hot.config.not_running.iter().any(|nr| nr.account_key() == Some(key)) {
                    Err(key)
                } else {
                    Ok(0)
                }
            }
        }
    }

    /// **The status mount `mount_index`'s order on `route` is judged by** (the module doc): the account's, folded
    /// with the mount's latch. `whole` is false for a verb a gate judges later, which is judged only on what that
    /// gate cannot see (no running engine, the latch). With it whether it is the CACHE's (`trading_status.rs`), which
    /// only a status refresh moves: what [`Self::status_denial`] may keep an all-clear of.
    pub(super) fn order_status(
        &self,
        mount_index: usize,
        route: &OrderRoute,
        whole: bool,
    ) -> (TradingStatus, bool) {
        let latched = |account: TradingStatus| {
            if self.hot.mount_latched[mount_index] { account.fold(latch_status()) } else { account }
        };
        match route {
            Err(key) => (latched(self.not_running_status(*key)), false),
            // a stopped account, or the placeholder of one that did not start (`CoreThread::retired_cause`)
            Ok(i) if self.is_retired(*i) => (latched(caused(self.retired_cause(*i))), false),
            // ONE read of the cache, the latch already in it.
            Ok(i) if whole => {
                let cached = if *i == self.mount_engine(mount_index) {
                    self.mount_status(mount_index)
                } else {
                    self.leg_status(mount_index, *i)
                };
                match cached {
                    Some(status) => (status, true),
                    // a slot the cache does not hold yet (no refresh has sized it): the engine's own ladder
                    None => {
                        let own = self.engine(*i).trading_state;
                        let said = TradingStatus::new(None, own, TradingStatusCause::Operator, 0);
                        (latched(said.unwrap_or_else(active)), false)
                    }
                }
            }
            Ok(_) => (latched(active()), false),
        }
    }

    /// The status of the account `route_key` no engine runs, `Halted`: the cause its `ArmingBlock` stands for
    /// when the root listed one (`TradingStatusCause::of_arming`), `AccountStopped` when the node stopped it for a
    /// cause no block names (or a block under which an account runs, which no engine-less row should carry), and
    /// `NoAccountRow`'s when the root names no such account at all.
    fn not_running_status(&self, route_key: AccountRef) -> TradingStatus {
        caused(self.not_running_cause(route_key))
    }

    /// The cause [`Self::not_running_status`] states for the account `route_key`.
    pub(crate) fn not_running_cause(&self, route_key: AccountRef) -> TradingStatusCause {
        let row = self.hot.config.not_running.iter().find(|nr| nr.account_key() == Some(route_key));
        let cause = match row.map(|nr| nr.block) {
            Some(Some(block)) => TradingStatusCause::of_arming(block),
            Some(None) => None,
            None => TradingStatusCause::of_arming(ArmingBlock::NoAccountRow),
        };
        cause.unwrap_or(TradingStatusCause::AccountStopped)
    }

    /// **Why the trading status refuses mount `mount_index`'s verb on its leg `name` (on `venue`)**, or `None`:
    /// its typed denial in its words ([`Self::account_refusal`]). `legs` are the verb's legs, each its shape and the
    /// symbol it trades as the strategy names it, judged WHOLE (`trading_status_admits_whole`); every name is its
    /// key (interned where its text entered), so a leg is found and read by handle. `whole` as for
    /// [`Self::order_status`]. Judged by EVERY cause active on the route, in this order, the first refusal standing:
    /// 1. a cause under which no order leaves ([`Self::engine_blocked`]), whatever the fold kept, so a down link
    ///    under an operator's `Halted` still refuses a covered exit;
    /// 2. the HALT file, by the `reduce_only` flag alone, as the execution client judges it (one law: no exit the
    ///    core passes that the client then refuses after the mint);
    /// 3. the folded status, each leg against the position its engine's gate covers it by;
    /// 4. the mount's budget latch, STRICTER than its `Reducing`: every order is refused, a reduce too (a strategy
    ///    close beside the latch's own flatten could overshoot on a venue that puts no `reduce_only` on the wire);
    ///    under `flatten` only the latch's own flatten closes the mount's position, under `cancel_only` an operator
    ///    does (decision 0249's amendment of 2026-11-25).
    ///
    /// **A route judged clear is kept** (`CoreCold::status_clear`): a WHOLE verb on a route where nothing refused and
    /// the cache alone decided (no cause blocking the engine, no HALT file, the cached status `Active`, no latch) is
    /// answered `None` without the judgement while the slot's kept route is the verb's, until a status refresh or a
    /// plan move drops it; the HALT file and the latch, read live, still send the verb to the judgement. A debug build
    /// judges afresh at every such answer and asserts it is the same.
    ///
    /// **Nothing to refuse, nothing asked**: while the cache holds every status `Active` and no blocking cause
    /// ([`RARE_STATUS_NOT_ACTIVE`]), no account owes its first pass, none is stopped or a placeholder, no mount declared
    /// a leg ([`RARE_MOUNT_MULTI`]: a leg may name an account no engine runs), no NOT RUNNING row stands, no HALT file
    /// stands and the mount is not latched, no cause above can refuse, and the verb is answered `None` there (a debug
    /// build judges it all the same and asserts nothing refuses). `#[inline]`: such a core asks one word test and three
    /// reads here.
    #[inline]
    pub(super) fn status_denial(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        name: Symbol,
        legs: &[(OrderShape, Symbol)],
        whole: bool,
    ) -> Option<DrainRefusal> {
        let gates = RARE_STATUS_NOT_ACTIVE
            | RARE_FIRST_PASS_OWED
            | RARE_RETIRED_ENGINES
            | RARE_PLACEHOLDERS
            | RARE_MOUNT_MULTI;
        if self.rare & gates == 0
            && !self.hot.status.halt_file
            && !self.hot.mount_latched[mount_index]
            && self.hot.config.not_running.is_empty()
        {
            debug_assert!(
                self.judge_status(mount_index, venue, name, legs, whole).0.is_none(),
                "mount {mount_index}'s verb refused on a core whose status gate has nothing to refuse"
            );
            return None;
        }
        self.status_denial_judged(mount_index, venue, name, legs, whole)
    }

    /// [`Self::status_denial`] on a core where some cause may refuse: the kept all-clear, else the judgement.
    #[inline(never)]
    fn status_denial_judged(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        name: Symbol,
        legs: &[(OrderShape, Symbol)],
        whole: bool,
    ) -> Option<DrainRefusal> {
        if whole
            && !self.hot.status.halt_file
            && !self.hot.mount_latched[mount_index]
            && self.cold.status_clear.get(mount_index).copied().flatten() == Some((venue, name))
        {
            debug_assert!(
                matches!(self.judge_status(mount_index, venue, name, legs, whole), (None, true)),
                "mount {mount_index}'s kept all-clear outlived a write of what the status gate reads"
            );
            return None;
        }
        let (refusal, clear) = self.judge_status(mount_index, venue, name, legs, whole);
        if clear {
            self.keep_status_clear(mount_index, venue, name);
        }
        refusal
    }

    /// Keep `(venue, name)` as mount `mount_index`'s route judged clear (`CoreCold::status_clear`). Cold: once per slot
    /// and route between two status refreshes or plan moves.
    #[cold]
    #[inline(never)]
    fn keep_status_clear(&mut self, mount_index: usize, venue: vike_model::Venue, name: Symbol) {
        let kept = &mut self.cold.status_clear;
        if kept.len() <= mount_index {
            kept.resize(mount_index + 1, None);
        }
        kept[mount_index] = Some((venue, name));
    }

    /// [`Self::status_denial`]'s judgement, every cause in its order: the refusal, if one refuses, and whether nothing
    /// refused on the cache's word alone (the all-clear [`Self::status_denial`] may keep).
    ///
    /// How often: never on a core whose status gate has nothing to refuse (a usual backtest: [`Self::status_denial`]
    /// answers before it). On any other core (a declared multi-leg mount, a stopped or not-running account, a status
    /// that is not `Active`) once per slot and route between two status refreshes or plan moves while the route is
    /// clear, and once per verb where no all-clear can be kept: a cause refuses, the HALT file stands, the mount is
    /// latched, or the verb is judged later (not `whole`). A debug build also asks it in the two answers' asserts.
    ///
    /// Out of line and NOT `#[cold]`: for a cold call, [`Self::status_denial_judged`] copied three arguments into saved
    /// registers at its entry, on the kept all-clear that a core with a declared leg asks once per order (perf
    /// 2026-12-25, `xv-core`: +0.50 instr a step with the mark, -0.24 without it, against the judgement in line).
    #[inline(never)]
    fn judge_status(
        &self,
        mount_index: usize,
        venue: vike_model::Venue,
        name: Symbol,
        legs: &[(OrderShape, Symbol)],
        whole: bool,
    ) -> (Option<DrainRefusal>, bool) {
        let route = self.order_route(mount_index, name, venue);
        // the gate's own coverage figure on the order's engine and the order's size, both read on the lot as the gate
        // reads a reduce; no figure where no engine runs the account
        let read = |&(shape, leg): &(OrderShape, Symbol)| match (&route, shape) {
            (Ok(i), OrderShape::Order { side, qty, reduce_only }) => {
                let (symbol, _) = self.leg_order_target(mount_index, leg);
                let order = (side, qty, reduce_only);
                let (position, qty) =
                    self.engine(*i).cover_on_lot_of_key(symbol, order, &OrderIdKey::EMPTY);
                (OrderShape::Order { side, qty, reduce_only }, Some(position))
            }
            _ => (shape, None),
        };
        let judged = |status: TradingStatus, known: bool| {
            let legs = legs.iter().map(|leg| if known { read(leg) } else { (leg.0, None) });
            trading_status_admits_whole(&status, legs).err()
        };
        let blocked = match &route {
            Ok(i) if whole => self.engine_blocked(*i),
            _ => None,
        };
        let refuse = |denial: RefusalOrderDenial| {
            (Some(DrainRefusal::status(denial, self.account_refusal(denial, &route))), false)
        };
        if let Some(denial) = blocked.and_then(|status| judged(status, true)) {
            return refuse(denial);
        }
        let halt_file = whole && self.hot.status.halt_file;
        if halt_file && let Some(denial) = judged(caused(TradingStatusCause::HaltFile), false) {
            return refuse(denial);
        }
        // The restart window, judged apart from the fold (which may keep another cause at the same step, under which
        // a reversal would pass): while the account owes its first pass only a close leaves, the verb whole, an arm
        // and an order held for its release included (their later judge sees the same unadopted book).
        if self.rare & RARE_FIRST_PASS_OWED != 0
            && let Ok(i) = route
            && self.first_pass_owed(i)
            && !legs.iter().all(|&(shape, leg)| self.leg_closes_in_wait(mount_index, i, shape, leg))
        {
            return refuse(RefusalOrderDenial::AwaitingFirstBalance);
        }
        let (status, cached) = self.order_status(mount_index, &route, whole);
        let active = status.state() == TradingState::Active;
        if !active && let Some(denial) = judged(status, true) {
            return refuse(denial);
        }
        if self.hot.mount_latched[mount_index] {
            return refuse(RefusalOrderDenial::MountBudgetLatch);
        }
        // nothing refused: the cache alone decided it when no cause blocked, no HALT file stood and its status was clear
        (None, cached && active && blocked.is_none() && !halt_file)
    }

    /// Whether leg `leg` (its `shape`) of mount `mount_index`'s verb on engine `engine` is a CLOSE the restart window lets
    /// out ([`Self::closes_in_wait`]): a cancel is; a combo never is, whatever its legs do
    /// (`vike_model::OrderIntentKind::opens_whatever_its_legs`, the door's rule too), nor a modify judged unprojected.
    fn leg_closes_in_wait(
        &self,
        mount_index: usize,
        engine: usize,
        shape: OrderShape,
        leg: Symbol,
    ) -> bool {
        match shape {
            OrderShape::Order { side, qty, reduce_only } => {
                let (symbol, _) = self.leg_order_target(mount_index, leg);
                self.closes_in_wait(engine, symbol, (side, qty, reduce_only), &OrderIdKey::EMPTY)
            }
            OrderShape::Cancel => true,
            OrderShape::Combo => !vike_model::OrderIntentKind::Combo.opens_whatever_its_legs(),
            OrderShape::Modify => false,
        }
    }

    /// The refusal a status refusal is said by when it names its account: for an account that does not run or is
    /// stopped, the account (`: account=<route key>`, the bytes the stopped account's refusal always carried) and the
    /// reason its NOT RUNNING row gives; `None` for every other denial, said in its own word.
    pub(crate) fn account_refusal(
        &self,
        denial: RefusalOrderDenial,
        route: &OrderRoute,
    ) -> Option<RefusalCoreOrder> {
        let account = match route {
            Ok(i) => self.account_key(*i),
            Err(key) => *key,
        };
        match denial {
            RefusalOrderDenial::AccountNotRunning => Some(self.not_running_refusal(account)),
            RefusalOrderDenial::AccountStopped => {
                Some(RefusalCoreOrder::AccountStopped { account })
            }
            RefusalOrderDenial::OrdersHeld => Some(RefusalCoreOrder::OrdersHeld { account }),
            _ => None,
        }
    }

    /// The account `account` does not run, with the reason its NOT RUNNING row gives when it has one.
    pub(crate) fn not_running_refusal(&self, account: AccountRef) -> RefusalCoreOrder {
        match self.hot.config.not_running.iter().find(|nr| nr.account_key() == Some(account)) {
            Some(nr) => RefusalCoreOrder::AccountNotRunningWhy { account, why: nr.reason.clone() },
            None => RefusalCoreOrder::AccountNotRunning { account },
        }
    }

    /// **Whether the mount's budget latch refuses its modify**: under the latch every strategy order but a cancel
    /// is refused at the drain (no gate behind it sees the latch), a modify too; under `flatten` only the latch's own
    /// flatten closes, under `cancel_only` an operator does.
    pub(super) fn latch_refuses_modify(&self, mount_index: usize) -> Option<RefusalOrderDenial> {
        self.hot.mount_latched[mount_index].then_some(RefusalOrderDenial::MountBudgetLatch)
    }

    /// Refuse a verb the status refused ([`Self::status_denial`]'s refusal): [`Self::deny_legs_as`] under the
    /// denial's catalog id, one `Denied` per id in `ids` (decision 0313), said through the mount's denial log.
    #[cold]
    pub(super) fn deny_status(
        &mut self,
        mount_index: usize,
        venue: vike_model::Venue,
        symbol: Symbol,
        ids: Vec<vike_model::OrderStrategyId>,
        refusal: DrainRefusal,
        now: i64,
    ) {
        self.deny_legs_as(mount_index, venue, symbol, ids, refusal, now);
    }
}
