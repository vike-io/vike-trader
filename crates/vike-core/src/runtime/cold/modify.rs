//! COLD: the modify role's rare code: the stores of the core's own a cancel finds (`order_location_core`) and why
//! an order is not live, the cancel-then-new modify (`begin_replace`, `place_replacement`, the drive at the
//! drain-loop boundary, `finish_modify`), the withdrawals, the `Snapshot`'s modifies and their restore, the
//! refusals, and the walks of a modify's stage. The role's contract and its types:
//! `crates/vike-core/src/runtime/apply/modify.rs`; the steps a backtest takes:
//! `crates/vike-core/src/runtime/hot/modify.rs`.

use super::*;
use crate::runtime::apply::modify::{
    ModifyMatch, ModifyRoute, OrderLocation, OrderModify, OrderStageModify,
};
use crate::runtime::cold::apply::strip_contingency_links;
use crate::runtime::refusals::RefusalCoreOrder;
use vike_execution::modify::{
    ModifyAct, ModifyEnd, ModifyOrderStatus, ModifyPlacement, ModifyReplace,
};
use vike_model::events::{CancelCause, OrderModifyRejected};
use vike_venues::venue_modify_mode::{ModifyKind, ModifyMode, modify_note};

/// How long a resumed modify whose old order the restore never owed waits for a proof before it ends
/// `ModifyEnd::ResumeUnconfirmed`: never shorter than the restore's own proof by silence
/// ([`vike_execution::recon::RESTORE_QUIET_PASSES`] over at least [`vike_execution::recon::RESTORE_MIN_QUIET_SPAN_MS`]).
/// One the restore owes waits for the restore's own verdict, whatever its time.
pub(crate) const RESUME_GIVE_UP_MS: i64 = vike_execution::recon::RESTORE_QUIET_PASSES as i64
    * vike_execution::recon::RESTORE_MIN_QUIET_SPAN_MS;

/// What [`CoreThread::resume_told`] answers.
enum ResumeTold {
    /// The machine reads the old order from here.
    Told,
    /// Nothing is told yet.
    Waits,
    /// The modify ends so.
    Ended(ModifyEnd),
}

impl OrderStageModify {
    /// **The ONE `match` on a modify's stage** (no `_` arm: a stage added later answers here or does not compile), for
    /// one in flight and one waiting alike: what every walk of the modifies reads ([`CoreThread::open_modifies`],
    /// [`CoreThread::order_at_venue_modify`], [`CoreThread::modify_snap`], the drive), with the modify's own data
    /// (`engine_index`, `root`, `old`, `body`) beside it. It answers the three questions: what of it RESTS at the venue
    /// (`new`, its replacement once placed), what is still to SEND (`waits`: while it waits, nothing is placed before
    /// proof its old order ended, and whether this process has sent that order's cancel again; `withdrawn`: the drive
    /// ends it, cancelling a replacement it placed), and what the strategy or operator HEARS (`unproven`: a withdrawal
    /// says no "nothing of this order rests" and ends `WithdrawnUnproven`).
    ///
    /// How often: once per modify a walk reads (a withdrawal's, a flatten's take, a `Snapshot`, a drive's); never on a
    /// core with no modify in flight or waiting.
    pub(in crate::runtime) fn matched<'a>(
        &self,
        engine_index: usize,
        (root, old): (OrderIdKey, OrderIdKey),
        body: &'a OrderRequest,
    ) -> ModifyMatch<'a> {
        use OrderStageModify as S;
        let (new, waits, unproven, withdrawn) = match *self {
            S::Restored { .. } => (None, Some(false), true, false),
            S::RestoredWithdrawn => (None, Some(false), true, true),
            S::Resumed { since, .. } => (None, Some(since.is_some()), true, false),
            S::Started => (None, None, false, false),
            S::Placed { new } | S::Rekeyed { new, .. } => (Some(new), None, false, false),
            S::Withdrawn { new, unproven, .. } => (new, None, unproven, true),
        };
        ModifyMatch { engine_index, root, old, new, body, waits, unproven, withdrawn }
    }
}

impl OrderModify {
    /// What every walk reads of it ([`OrderStageModify::matched`]).
    ///
    /// How often: once per modify in flight a walk reads ([`OrderStageModify::matched`]'s).
    pub(in crate::runtime) fn matched(&self) -> ModifyMatch<'_> {
        self.stage.matched(self.engine_index, (self.root, self.old), &self.body)
    }

    /// Its replacement's key, once placed (a withdrawn one's too).
    ///
    /// How often: once per modify in flight a drive, an end or a question of its keys reads.
    fn replacement(&self) -> Option<OrderIdKey> {
        self.matched().new
    }

    /// Its stage, for a test to read.
    ///
    /// How often: never outside a test.
    #[cfg(test)]
    pub(crate) fn stage(&self) -> OrderStageModify {
        self.stage
    }
}

impl ModifyMatch<'_> {
    /// Whether a cancel naming any of `keys` (the id and the order it reaches), whose chain's root on engine
    /// `engine_index` is `root`, withdraws this modify ([`CoreThread::withdraw_modifies`]).
    ///
    /// How often: once per open modify a cancel's withdrawal walks.
    fn withdrawn_by(&self, engine_index: usize, keys: [OrderIdKey; 2], root: OrderIdKey) -> bool {
        keys.into_iter().any(|k| k == self.root || k == self.old || self.new == Some(k))
            || (self.engine_index == engine_index && self.root == root)
    }
}

impl<C: ExecutionClient> CoreThread<C> {
    /// [`Self::order_location`]'s core half, out of line: the store of the core's own that holds `key`, each asked
    /// behind its own bit by the key and its number, `None` when none does. No two stores hold one key (the
    /// `debug_assert!`; `crates/vike-core/src/runtime/tests/apply/order_location.rs` drives each store in and out), so
    /// the order they are told in (held exit, held release, arm, emulated parent: the cancel's) is never behaviour.
    ///
    /// How often: once per cancel by text while the core holds a held exit, a held release, an arm or an emulated
    /// parent; never on a core that holds none.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn order_location_core(&self, key: OrderIdKey) -> Option<OrderLocation> {
        let number = self.number_of_key(None, key);
        let held = number.filter(|&n| {
            self.rare & RARE_HELD_ORDERS != 0 && self.cold.held_orders.contains_key(n)
        });
        let release = number.filter(|&n| {
            self.rare & RARE_HELD_RELEASES != 0 && self.cold.held_releases.contains_key(n)
        });
        let arm =
            if self.rare & RARE_EMULATED_ARMS != 0 { self.core_held_arm_named(key) } else { None };
        let parent = number.filter(|&n| {
            self.rare & RARE_EMULATED_WORKING != 0 && self.cold.emulated.working.contains_key(n)
        });
        debug_assert!(
            [held.is_some(), release.is_some(), arm.is_some(), parent.is_some()]
                .iter()
                .filter(|&&b| b)
                .count()
                <= 1,
            "two core stores hold one key"
        );
        (held.map(OrderLocation::HeldOrder))
            .or(release.map(OrderLocation::HeldRelease))
            .or(arm.map(OrderLocation::EmulatedArm))
            .or(parent.map(OrderLocation::EmulatedWorking))
    }

    /// [`Self::order_location`] of an order that is not live itself and leads to no live order, on engine `engine_index`,
    /// most specific first: an ended order of no chain; the order named itself, held as an `UnknownOrder` row or
    /// remembered from before a restart (what an order of no chain is told too); its chain's newest other member held
    /// as a row or remembered (the row where both name it, as for the order itself); the chain known and ended, named
    /// by its newest member; nothing. "Newest" is the highest key: a generation's, else the later mint's. The ownership
    /// file's entries are asked by the keys of the chain's members (every generation of the root and of each fresh mint
    /// a row names), each entry by the key its line was given where the file loaded: no text rendered or parsed. Out of
    /// line: an operator's command, or a strategy's of an ended order.
    ///
    /// How often: once per cancel by text whose order is not live (ended, not adopted yet, held as a row, unknown).
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn order_not_live(
        &self,
        engine_index: usize,
        key: OrderIdKey,
    ) -> OrderLocation {
        let engine = self.engine(engine_index);
        let (registry, chains) = (&engine.registry, engine.chains());
        // an ended order of no chain (a chain's root names itself): what it always was, nothing to name
        if registry.holds(&key) && !chains.is_member(registry, key) {
            return OrderLocation::Ended { engine: engine_index, last: key, chain: false };
        }
        if let Some((row, _)) = self.unknown_order_row(|k| k == key) {
            return OrderLocation::HeldAsRow { engine: engine_index, head: key, row };
        }
        let remembered =
            |k: OrderIdKey| self.rare & RARE_RESTORED_ORDERS != 0 && self.restored_holds_key(k);
        if remembered(key) {
            return OrderLocation::NotAdoptedYet { engine: engine_index, head: key };
        }
        let root = chains.root_of(registry, key);
        let of_chain = |k: OrderIdKey| chains.root_of(registry, k) == root;
        let kept = chains
            .keys_of(root, self.chain_keys_cap())
            .filter(|&k| k != key && remembered(k))
            .max();
        if let Some((row, head)) = self.unknown_order_row(of_chain)
            && kept.is_none_or(|k| k <= head)
        {
            return OrderLocation::HeldAsRow { engine: engine_index, head, row };
        }
        if let Some(head) = kept {
            return OrderLocation::NotAdoptedYet { engine: engine_index, head };
        }
        // a member held of the chain (never a live root no modify replaced, which an unminted `…R<n>` would name)
        let held = (registry.iter().map(|(k, _)| k))
            .filter(|&k| of_chain(k) && chains.is_member(registry, k));
        match held.chain(chains.members_of(root)).max() {
            Some(last) => OrderLocation::Ended { engine: engine_index, last, chain: true },
            None => OrderLocation::Unknown { engine: engine_index },
        }
    }

    /// The longest generation cap of the core's engines' id shapes, which a chain's keys are walked to
    /// (`vike_execution::OrderChainMembers::keys_of`): a key no registry holds is asked on engine 0, whose cap may be
    /// below the one of the engine that minted the chain.
    ///
    /// How often: once per order [`Self::order_not_live`] walks and per chain a pass forgets.
    pub(crate) fn chain_keys_cap(&self) -> u8 {
        self.hot.order_client_id_plans.iter().map(|p| p.shape().max_gen).max().unwrap_or(0)
    }

    /// The newest held `UnknownOrder` row whose order's key `named` takes, and that key.
    ///
    /// How often: once per order [`Self::order_not_live`] judges.
    fn unknown_order_row(&self, named: impl Fn(OrderIdKey) -> bool) -> Option<(u64, OrderIdKey)> {
        (self.cold.reconcile_alerts.iter())
            .filter(|(_, h)| h.kind == vike_model::ReconcileDivergenceKind::UnknownOrder)
            .filter_map(|(&row, h)| Some((row, h.reported_order.as_ref()?.order_client_id)))
            .filter(|&(_, k)| named(k))
            .max_by_key(|&(_, k)| k)
    }

    /// [`Self::engine_of_chain_member`] on a core of several engines, when no registry holds `key` itself (or two do,
    /// which names engine 0): the engine holding a live member of its chain (an adopted `…R<n>` of a root
    /// `key` too), else one whose rows name it (`vike_execution::OrderChainMembers`), else the engine of its first
    /// generation, else engine 0. Out of line: the core of one engine never reaches it.
    ///
    /// How often: once per chain member no registry holds, on a core of several engines.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn engine_of_chain_root(&self, key: OrderIdKey) -> usize {
        let engines = 0..=self.hot.extra_engines.len();
        if self.engines_holding_key(key).next().is_some() {
            return 0;
        }
        let in_chain = |i: &usize| {
            let e = self.engine(*i);
            let chains = e.chains();
            chains.live_member(&e.registry, chains.root_of(&e.registry, key)).is_some()
        };
        if let Some(i) = engines.clone().find(in_chain) {
            return i;
        }
        let first = key.first_generation();
        // no generation and no row: no chain can name it
        if first == key && engines.clone().all(|i| self.engine(i).chains().is_empty()) {
            return 0;
        }
        let named = |i: &usize| {
            let e = self.engine(*i);
            e.chains().is_member(&e.registry, key) && !e.chains().is_empty()
        };
        engines
            .clone()
            .find(named)
            .or_else(|| (first != key).then(|| self.engine_of_order_key(first)).flatten())
            .unwrap_or(0)
    }

    /// Is a cancel-then-new modify of the order keyed `key` (its old or its new order) in flight?
    ///
    /// How often: once per OUO leg's resize, and per order a reconcile pass or a flatten's take weighs while a modify
    /// is in flight.
    pub(crate) fn modify_in_flight(&self, key: OrderIdKey) -> bool {
        self.cold.modifies.iter().any(|a| a.old == key || a.replacement() == Some(key))
    }

    /// The first order of the chain the order keyed `key` belongs to (itself when it was never replaced), by the chain
    /// book's one reading (`vike_execution::OrderChainMembers::root_of`): an order a reconcile pass adopted after a
    /// restart carries no `replaces`, and its root is its first generation or its row, so moving it extends its chain.
    ///
    /// How often: once per cancel-then-new modify begun and per withdrawal by a cancel.
    fn modify_root(&self, engine_index: usize, key: OrderIdKey) -> OrderIdKey {
        let engine = self.engine(engine_index);
        engine.chains().root_of(&engine.registry, key)
    }

    /// **A strategy's `Modify` the core acts on in no way** (decision 0127, amended 2026-11-19, the owner's "do
    /// all"): its order is none the core holds itself (a held bracket exit, an order held for its release, an
    /// emulated parent, a core-held arm), the venue's table takes it down the engine's native path (no
    /// cancel-then-new, no refusal), and the engine registry holds the head of its chain in no status a modify
    /// can reach (unknown, not yet accepted, ended). [`Self::modify_resting`] then hands it to
    /// `Engine::modify_order_with_trigger`, which returns before it sends, publishes, notes or marks anything, so
    /// the `Modify` changes no state a replay rebuilds (the engine's clock it sets is the next fold's, and outside
    /// `state_hash`). Such a modify is NOT journaled (`apply_strategy_intent_with_cancel_intent`): replaying it would
    /// change nothing (decision 0127's amendment of 2026-11-19 holds its measure). Every other `Modify` is
    /// journaled. Pure.
    ///
    /// Which inert case is which: a STRATEGY's modify of an order that is in no registry at all never reaches
    /// here, the drain answers it `ModifyDenied` first ([`Self::modify_names_no_order`]), so the `None` arm below
    /// is an operator's modify of an unknown id. An order not accepted yet (its modify is dropped, and a maker
    /// re-sends at the `Accepted`) and an ended one (its own terminal is what the mount hears) stay silent.
    ///
    /// How often: once per strategy `Modify` lowered on a core that journals (a live node, `journal_skips`); never on a
    /// history core.
    pub(crate) fn modify_is_inert(&self, intent: &OrderIntent) -> bool {
        let OrderIntent::Modify { order_client_id: key, new_trigger_price, .. } = intent else {
            return false;
        };
        if self.core_holds_key(*key) {
            return false;
        }
        let (engine_index, head) = self.order_to_act_on(*key);
        let engine = self.engine(engine_index);
        match engine.registry.get(&head) {
            None => true,
            Some(mo) if mo.status.is_modifiable() => false,
            Some(mo) => {
                let mode = if new_trigger_price.is_some() {
                    engine.trigger_modify_mode_of(&mo.request)
                } else {
                    engine.modify_mode_of(&mo.request)
                };
                !matches!(mode, Some(ModifyMode::CancelThenNew | ModifyMode::Refused))
            }
        }
    }

    /// [`Self::core_holds_key`]'s lookups, out of line: reached only on a node that holds something.
    ///
    /// How often: once per [`Self::core_holds_key`] on a core that holds something.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn core_holds_keyed(&self, key: OrderIdKey) -> bool {
        self.keys_a_leg(key)
            || self.held_release_of_key(key).is_some()
            || self.emulated_parent_of_key(key).is_some()
            || self.arm_holds_key(key)
    }

    /// Whether an arm rests under `key` (its arm id) or the key is a spent operator's id: two binary searches of the
    /// arm stores, kept by key.
    ///
    /// How often: once per [`Self::core_holds_keyed`].
    fn arm_holds_key(&self, key: OrderIdKey) -> bool {
        self.cold.emulated.cond_engine.contains_key(key)
            || self.cold.emulated.spent_order_client_ids.contains_key(key)
    }

    /// The session row of this core's arm ids, `{session}a` in canonical decimal (`mint_arm_id`'s form, which
    /// `vike_order_sessions::OrderSessions::parse` splits there): asked of the core's one session table by
    /// the session's NUMBERS (`OrderSessions::arm_row`, no text) on the first ask, its number kept (the session is
    /// fixed at assembly). `None` on a generator whose session is not of the generator's shape (a test's `sess1234`),
    /// which assembly never leaves a core. A v1 or v2 session's arm key is built from it
    /// (`crates/vike-core/src/runtime/cold/journal_records.rs`'s `mint_arm_id`).
    ///
    /// How often: once per key of the core's own space a door weighs and per arm minted; the row is built at the first
    /// ask only.
    #[cold]
    #[inline(never)]
    pub(crate) fn arm_row(&self) -> Option<u32> {
        let space = self.hot.order_client_id_gen.space()?;
        let sessions = self.hot.engine.registry.sessions();
        Some(*self.cold.arm_row.get_or_init(|| sessions.arm_row(space)))
    }

    /// The session row of this core's refusal ids, `{session}r` in canonical decimal: [`Self::arm_row`]'s twin
    /// (`OrderSessions::refusal_row`, by the session's numbers on the first ask, its number kept), `None` on the same
    /// generators. A v1 or v2 session's refusal key is built from it
    /// (`crates/vike-core/src/runtime/cold/journal_records.rs`'s `mint_refusal_id`).
    /// How often: once per intent the drain refuses (every hook of a strategy a trading status keeps refusing), so
    /// it is not `#[cold]` as the arm's is; one read of a set cell after the first.
    #[inline]
    pub(crate) fn refusal_row(&self) -> Option<u32> {
        let space = self.hot.order_client_id_gen.space()?;
        let sessions = self.hot.engine.registry.sessions();
        Some(*self.cold.refusal_row.get_or_init(|| sessions.refusal_row(space)))
    }

    /// **Whether the apply answers an operator's modify of `key`, an ENDED order a registry holds**, in its own words:
    /// before it reaches the order (two engines hold the id, `refuse_order_on_several_engines`; a rebalance's child,
    /// `refuse_rebalance_child_modify`), on a stopped account (`refuse_modify_on_stopped_account`), down the
    /// cancel-then-new path (`Engine::plan_replacement`'s `ReplaceNotResting`), or as a trigger move the venue table
    /// refuses. Its native path returns in silence (`Engine::modify_order_with_trigger`), which `refusals/unheld.rs`'s
    /// `report_unheld_modify` says instead. `false` for an order no registry holds.
    ///
    /// How often: once per operator's modify of an ended order a registry holds (`report_unheld_modify`).
    pub(crate) fn apply_answers_ended_modify(&self, key: OrderIdKey, moves_trigger: bool) -> bool {
        if self.engines_holding_key(key).nth(1).is_some()
            || (self.rare & RARE_WORKS_ORDERS != 0
                && !self.cold.rebalances.is_empty()
                && self.is_rebalance_child(key))
        {
            return true;
        }
        let engine_index = self.order_to_act_on(key).0;
        if !self.engine(engine_index).registry.holds(&key) {
            return false;
        }
        self.is_retired(engine_index)
            || matches!(
                self.modify_mode_at(engine_index, key, moves_trigger),
                (Some(ModifyMode::CancelThenNew), _) | (Some(ModifyMode::Refused), true)
            )
    }

    /// Say a modify cannot start: a non-terminal `OrderModifyRejected` on the order keyed `key`, its `error` the
    /// core's `refusal` (a screen renders it; its words are the log's and the ring line's), and a note. `denial` is
    /// our gate's typed refusal when it is one (a replacement the risk gate refused), so the strategy hears
    /// `ModifyDenied`; `None` is heard `ModifyRejected` (decision 0305, verdict 7).
    ///
    /// How often: once per modify refused before it starts (a stopped account, a cancel-first bracket leg, a
    /// replacement the gate refused, a mode the venue refuses).
    pub(crate) fn refuse_modify(
        &mut self,
        engine_index: usize,
        key: OrderIdKey,
        refusal: RefusalCoreOrder,
        now: i64,
        denial: Option<vike_model::RefusalOrderDenial>,
    ) {
        let refused = (refusal.to_string(), refusal.checked_error());
        self.refuse_modify_as(engine_index, key, refused, now, denial);
    }

    /// [`Self::refuse_modify`], the refusal carried as its `error` (SPEC_NO_TEXT §5, a screen renders it), which every
    /// caller has: the ring says it by the `OrderModifyRejected` line's twin alone. `words` are the log's.
    ///
    /// How often: once per modify refused in words ([`Self::refuse_modify`]'s, a modify's refused end, a rebalance
    /// child's).
    pub(crate) fn refuse_modify_as(
        &mut self,
        engine_index: usize,
        key: OrderIdKey,
        (words, error): (String, Option<vike_errors::ErrorCode>),
        now: i64,
        denial: Option<vike_model::RefusalOrderDenial>,
    ) {
        tracing::warn!(target: "vike_core::core", order_client_id = %self.key_shown(key), "{words}");
        debug_assert!(error.is_some(), "a refused modify's twin says it by its error: {words}");
        let mut outbox = EventBusOutbox::default();
        outbox.publish(Event::OrderModifyRejected(OrderModifyRejected {
            order_client_id: key,
            timestamp: now,
            denial,
            error: error.map(vike_errors::NestedError::new),
        }));
        self.publish_and_drive_outbox(engine_index, outbox, now, &[]);
    }

    /// Refuse the modify of `head`, an order of the STOPPED account engine `engine_index` holds ([`Self::modify_resting`]):
    /// its typed denial (`AccountStopped`, `AccountNotRunning` for a placeholder), so a mount hears `ModifyDenied`, in
    /// the stopped-account refusal's own words (`refuse_for_stopped_account`). Nothing reaches the client.
    ///
    /// How often: once per modify of an order of a stopped account.
    #[cold]
    #[inline(never)]
    pub(in crate::runtime) fn refuse_modify_on_stopped_account(
        &mut self,
        engine_index: usize,
        head: OrderIdKey,
        now: i64,
    ) {
        let (denial, said) = self.stopped_account_refusal(engine_index);
        let refusal = RefusalCoreOrder::ModifyAccountStopped { said: said.to_string() };
        self.refuse_modify(engine_index, head, refusal, now, Some(denial));
    }

    /// Refuse a cancel-first modify of a bracket's leg `head` (`old_request` is its request).
    ///
    /// How often: once per cancel-first modify of a bracket's leg (always refused).
    fn refuse_cancel_first_leg(
        &mut self,
        engine_index: usize,
        head: OrderIdKey,
        old_request: &OrderRequest,
        now: i64,
    ) {
        let refusal = RefusalCoreOrder::ModifyBracketLeg {
            venue: old_request.venue,
            kind: old_request.order_type.as_str().to_string(),
        };
        self.refuse_modify(engine_index, head, refusal, now, None);
    }

    /// Start the cancel-then-new modify of the live order `head`.
    ///
    /// How often: once per cancel-then-new modify begun (a venue that cannot modify the kind in place); never for a
    /// native modify.
    pub(in crate::runtime) fn begin_replace(
        &mut self,
        engine_index: usize,
        head: OrderIdKey,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: Option<f64>,
        now: i64,
    ) {
        let root = self.modify_root(engine_index, head);
        if self.cold.modifies.iter().any(|a| a.root == root) {
            let order = self.name_of_key(root);
            self.refuse_modify(
                engine_index,
                head,
                RefusalCoreOrder::ModifyInFlight { order },
                now,
                None,
            );
            return;
        }
        if new_qty.is_none() && new_price.is_none() && new_trigger_price.is_none() {
            self.refuse_modify(engine_index, head, RefusalCoreOrder::ModifyNamesNothing, now, None);
            return;
        }
        let Some((old_request, filled_at_plan)) = self
            .engine(engine_index)
            .registry
            .get(&head)
            .map(|mo| (mo.request.clone(), mo.filled_qty))
        else {
            return;
        };
        // A cancel-first modify of a bracket's leg would break the group's link (the leg is cancelled,
        // and its replacement is not the leg the siblings name). A reduce-only stop goes new-first and
        // the book is re-keyed to the replacement, which keeps the link.
        // the head's number, asked only while the book holds a leg (a core with no group asks none)
        let head_leg = if self.rare & RARE_CONTINGENCY == 0 {
            None
        } else {
            self.number_of_key(Some(engine_index), head)
        };
        let is_leg = head_leg.is_some_and(|l| self.cold.contingency.contains(l));
        if ModifyPlacement::of(&old_request) == ModifyPlacement::CancelFirst && is_leg {
            self.refuse_cancel_first_leg(engine_index, head, &old_request, now);
            return;
        }
        let mut outbox = EventBusOutbox::default();
        let planned = self.judged_modify(engine_index, head, now, |engine| {
            engine.plan_replacement(head, new_qty, new_price, new_trigger_price, now, &mut outbox)
        });
        let Some(mut body) = planned else {
            self.publish_and_drive_outbox(engine_index, outbox, now, &[]);
            return;
        };
        body = strip_contingency_links(body);
        body.order_client_id = OrderIdKey::EMPTY;
        // The REPLACEMENT decides the ordering and the words, not the order it replaces:
        // `plan_replacement` replaces a FIRED stop-limit or limit-if-touched by the plain limit it
        // released, and placing that new-first would rest two reduce-only limits at once (an exit
        // doubled). Every other replacement keeps the old order's kind and flag, so this is the
        // ordering judged above; only a released kind can arrive here cancel-first on a bracket's leg.
        let placement = ModifyPlacement::of(&body);
        if placement == ModifyPlacement::CancelFirst
            && head_leg.is_some_and(|l| self.cold.contingency.contains(l))
        {
            self.refuse_cancel_first_leg(engine_index, head, &old_request, now);
            return;
        }
        let route = self.modify_route_of(head);
        let kind = ModifyKind::of(&body.order_type).unwrap_or(ModifyKind::Limit);
        if self.keeps_recent() {
            let mode = modify_note(ModifyMode::CancelThenNew, kind, body.reduce_only);
            let note = replacement_note(self.name_of_key(root), &body, mode);
            self.say_note(&note);
        }
        let mut a = OrderModify {
            root,
            old: head,
            engine_index,
            route,
            body,
            filled_at_plan,
            fsm: ModifyReplace::begin(placement, now),
            stage: OrderStageModify::Started,
            resumed: false,
            kept_mount: None,
        };
        match placement {
            ModifyPlacement::NewFirst => {
                if let Err(denied) = self.place_replacement(&mut a, now) {
                    let end = ModifyEnd::NewRefused { old_stands: true };
                    self.finish_modify(&a, end, denied, now);
                    return;
                }
            }
            ModifyPlacement::CancelFirst => {
                let engine = self.engine_mut(engine_index);
                // the count this cancel states sizes the replacement, never one an earlier order under the id left
                engine.forget_filled_at_cancel(a.old);
                engine.cancel_order_with_intent(
                    a.old,
                    OrderCancelIntent::Unspecified,
                    CancelCause::User,
                );
            }
        }
        self.cold.modifies.with(&mut self.rare, |modifies| modifies.push(a));
        self.pump_client();
    }

    /// How the order keyed `key` was placed: by a mount (with the id its strategy holds for it) or not.
    ///
    /// How often: once per cancel-then-new modify begun and per one a restore puts back.
    pub(crate) fn modify_route_of(&self, key: OrderIdKey) -> ModifyRoute {
        let facts = self.hot.orders.of_key(key);
        match facts.and_then(|f| f.mount) {
            Some(index) => ModifyRoute::Mount {
                index,
                id: facts.and_then(|f| f.strategy_id),
                rebalance: facts.and_then(|f| f.rebalance()),
            },
            None => ModifyRoute::Engine,
        }
    }

    /// Place the replacement through the standard submit path and record its lineage: the modify's stage is
    /// [`OrderStageModify::Placed`] from here. `Err(None)` when the submit refused before an order client id existed (no
    /// account, ambiguous route): the refusal is in the notes; `Err(Some(denial))` when our risk gate DENIED the minted
    /// replacement during this submit ([`Self::denied_since`]): it never rests, so the modify ends at once, never waiting
    /// out `vike_execution::modify::PLACE_WAIT_MS` as a silent venue, and the caller hands that typed refusal to [`Self::finish_modify`] (no stage
    /// keeps it). The strategy's id names the denied replacement until its `Denied` is heard, so that refusal reaches
    /// the strategy under its id.
    ///
    /// How often: once per cancel-then-new replacement placed (a new-first one at its start, a cancel-first one at the
    /// boundary that finds its old order gone).
    fn place_replacement(
        &mut self,
        a: &mut OrderModify,
        now: i64,
    ) -> Result<OrderIdKey, Option<vike_model::RefusalOrderDenial>> {
        let mut body = a.body.clone();
        // stamped at its placement, so the events its venue dates by the stamp carry their own time; its `day` still
        // counts from its chain's birth, which the core's day sweep reads off the root (`sweep_gtd_expiry`)
        body.timestamp = now;
        // the denials logged from here on are this submit's (a stale one under a reused successor id is not)
        let mark =
            self.cold.denied_orders.as_deref().and_then(<[_]>::last).map_or(0, |d| d.sequence);
        // The replacement's id is the old one's NEXT GENERATION (`…R<n+1>`, decision 0270) through the mint
        // path: `lower_submit`'s mint takes this pending successor, so it is journaled as every minted id is.
        // Cleared below whatever the submit did (a refusal before the mint leaves it untaken).
        let successor = self.modify_successor(a.engine_index, a.old);
        self.cold.order_client_id_successor.with(&mut self.rare, |s| *s = successor);
        // The engine's spot rule must not count the order this one replaces as a second sell: placed new-first,
        // both are live until the old one's cancel is answered (`Engine::replacing`).
        self.engine_mut(a.engine_index).replacing = Some(a.old);
        // ...nor the other legs of the group the old one is a leg of at their sum
        // (`vike_execution::ContingencyBook::linked_exits`).
        let linked = if self.rare & RARE_CONTINGENCY == 0 {
            None
        } else {
            self.number_of_key(Some(a.engine_index), a.old)
                .and_then(|old| self.linked_exits_named(old))
        };
        self.engine_mut(a.engine_index).linked_exits = linked;
        // Sent later than its author asked, as a held order's release is: past the `gtd` lifetime it keeps from the old
        // order it EXPIRES instead of resting (`lower_submit`'s one expiry law), and the modify ends on that refusal.
        self.rare |= RARE_RELEASING;
        // the replacement's number, as its lowering numbered it (`None`: refused before an id existed)
        let placed = match &a.route {
            ModifyRoute::Engine => {
                let (_, numbers) = self.apply_intent_numbered(
                    OrderIntent::Submit(Box::new(body)),
                    now,
                    OrderCancelIntent::Unspecified,
                    EngineRoute::Engine(a.engine_index),
                );
                numbers.first().copied()
            }
            // No `StrategySubmit`: a replay places the replacement off the Modify it re-applies (new-first)
            // or off its `MintedSubmit` (cancel-first), and a re-applied record of its own would place it twice.
            // the replacement keeps the strategy's id (and its rebalance's): its ownership line carries it, and the id
            // moves to it from the old order (`own_order`), so an event or a fill of either is the strategy's one order
            ModifyRoute::Mount { index, id, rebalance } => {
                let owned = id.map(|id| (id, ""));
                let outer = self
                    .cold
                    .placing_rebalance
                    .with(&mut self.rare, |p| std::mem::replace(p, *rebalance));
                let placed = self.lower_strategy_intent(
                    OrderIntent::Submit(Box::new(body)),
                    now,
                    *index,
                    OrderCancelIntent::Unspecified,
                    owned.as_slice(),
                );
                self.cold.placing_rebalance.with(&mut self.rare, |p| *p = outer);
                // its number, one per id the lowering returned (`last_lowered`)
                if placed.is_empty() {
                    None
                } else {
                    self.hot.last_lowered.first().copied().flatten()
                }
            }
        };
        self.cold.order_client_id_successor.with(&mut self.rare, |s| *s = None);
        self.rare &= !RARE_RELEASING;
        self.engine_mut(a.engine_index).replacing = None;
        self.engine_mut(a.engine_index).linked_exits = None;
        let Some(placed) = placed else { return Err(None) };
        let new = self.key_of_leg(placed);
        // Every member of the chain names its root, the first order included (it names itself), so a
        // finished order that was NEVER replaced is told apart from one that was without a scan.
        for member in [a.old, new] {
            if let Some(mo) = self.engine_mut(a.engine_index).registry.get_mut(&member) {
                mo.replaces = Some(a.root);
            }
        }
        // The strategy's id now names the replacement (`own_order` moved it at the lowering; the old order's terminal
        // retires nothing it no longer holds). A failed modify puts it back (`finish_modify`).
        a.stage = OrderStageModify::Placed { new };
        match self.denied_since(mark, new) {
            Some(denial) => Err(Some(denial)),
            None => Ok(new),
        }
    }

    /// The typed refusal our risk gate gave the order keyed `key` after denial sequence `mark`, when it denied it:
    /// an entry of the denied orders the core keeps (`journaling/ring.rs`'s `note_denied`), which a submit's denial joins
    /// before the submit returns.
    ///
    /// How often: once per replacement placed ([`Self::place_replacement`]).
    fn denied_since(&self, mark: u64, key: OrderIdKey) -> Option<vike_model::RefusalOrderDenial> {
        let listed = self.cold.denied_orders.as_deref()?;
        let denied = listed
            .iter()
            .rev()
            .take_while(|d| d.sequence > mark)
            .find(|d| d.event.order_client_id == key)?;
        Some(denied.event.denial.unwrap_or(vike_model::RefusalOrderDenial::Unstated))
    }

    /// The key the replacement of `old` on engine `engine_index` takes: `old`'s next generation under the engine's
    /// replacement cap (`vike_model::orders::client_id::OrderIdKey::next_generation`), skipping one an earlier attempt
    /// left in use (`order_key_in_use`). `None` (a fresh mint) for a v1 id, a shape without `R`, or past the cap;
    /// `OrderRecord::replaces` links the chain either way. A pure read of the registry, so a replay core derives the
    /// same id.
    ///
    /// How often: once per replacement placed ([`Self::place_replacement`]).
    pub(crate) fn modify_successor(
        &self,
        engine_index: usize,
        old: OrderIdKey,
    ) -> Option<OrderIdKey> {
        let max_gen = self.hot.order_client_id_plans[engine_index].shape().max_gen;
        let mut key = old;
        loop {
            key = key.next_generation(max_gen)?;
            if !self.order_key_in_use(engine_index, key) {
                return Some(key);
            }
        }
    }

    /// Someone cancelled the logical order a cancel naming `key` reaches, `head` on engine `engine_index` (an operator's
    /// cancel, a batch cancel): a modify in flight on it must not place a new order after the old one is gone. Matched
    /// by the id, by the order it reaches, and on that engine by its chain's root ([`Self::modify_root`]): between the
    /// fold of a cancel-first move's `Canceled` and the boundary that places its replacement the chain has no live
    /// order, so `key` reaches only itself and the root alone names the move. There the cancel sends nothing, and what
    /// it did is said instead (`NoteCoreOrder::CancelWithdrewModify`, "nothing of this order rests"; `refusals/unheld.rs`'s
    /// `report_unheld_cancel` says no "not sent" of it).
    ///
    /// A modify whose old order's end is UNPROVEN here ([`ModifyMatch::unproven`]: one waiting for its mount or
    /// account, whose old order no pass adopted yet; a resumed one still waiting for proof) is withdrawn too (its bind,
    /// join or drive places nothing), but its withdrawal is said by no such line, and the cancel's own "NOT sent" stands:
    /// no registry holds that order, so nothing was sent to it and the order may still rest at the venue. "Nothing of
    /// this order rests" would claim an end no one saw; the "NOT sent" line names the order to cancel again once a pass
    /// adopts it, and the drive ends the modify `ModifyEnd::WithdrawnUnproven`, never `OldGone`'s "cancelled by someone
    /// else". Cold, behind the caller's [`Self::modifies_open`] read.
    ///
    /// How often: once per cancel by text while a modify is open.
    #[cold]
    #[inline(never)]
    pub(crate) fn withdraw_modifies(
        &mut self,
        engine_index: usize,
        key: OrderIdKey,
        head: OrderIdKey,
    ) {
        let root = self.modify_root(engine_index, key);
        let reaches_nothing =
            !self.engine(engine_index).registry.status_of(&head).is_some_and(|s| s.is_live());
        let taken = self.withdraw_taken(|_, a| a.withdrawn_by(engine_index, [key, head], root));
        if reaches_nothing {
            for (old, _) in taken.into_iter().filter(|&(_, unproven)| !unproven) {
                let (order, old) = (self.name_of_key(key), self.name_of_key(old));
                self.say_note(&NoteCoreOrder::CancelWithdrewModify { order, old });
            }
        }
    }

    /// Whether a cancel naming `key` withdraws a modify whose old order's end is proven ([`Self::withdraw_modifies`]'s
    /// match, in [`Self::open_modifies`]'s one walk), so the apply answers it: `false` for an id two engines hold,
    /// which the apply refuses first (`refuse_order_on_several_engines`), and for an unproven one, whose cancel is said
    /// NOT sent ([`Self::withdraw_modifies`] says why). Cold: an operator's cancel that reaches no live order, behind
    /// the caller's [`Self::modifies_open`] read.
    ///
    /// How often: once per operator's cancel of an order that is not live, while a modify is open.
    #[cold]
    #[inline(never)]
    pub(crate) fn cancel_withdraws_a_modify(&self, key: OrderIdKey) -> bool {
        if self.engines_holding_key(key).nth(1).is_some() {
            return false;
        }
        let (engine_index, head) = self.order_to_act_on(key);
        let root = self.modify_root(engine_index, key);
        self.open_modifies()
            .flatten()
            .any(|m| !m.unproven && m.withdrawn_by(engine_index, [key, head], root))
    }

    /// A cancel of a whole SCOPE withdraws every modify in flight in it: on `engines` (`None`: every engine), and on
    /// `symbol` when it names one (an order naming no symbol is on its engine's own). A mass cancel's
    /// (`cold/exit.rs`'s `lower_mass_cancel`, a market exit's cancel leg among its callers): in a cancel-first move's
    /// window the chain has no live order for it to reach, so without this the replacement is placed after it and
    /// rests. Cold, behind the caller's [`Self::modifies_open`] read.
    ///
    /// How often: once per mass cancel while a modify is open.
    #[cold]
    #[inline(never)]
    pub(crate) fn withdraw_modifies_in(
        &mut self,
        engines: Option<&[usize]>,
        symbol: Option<vike_marketdata::Symbol>,
    ) {
        self.withdraw_modifies_where(|core, engine_index, _, body| {
            engines.is_none_or(|e| e.contains(&engine_index))
                && symbol.is_none_or(|s| {
                    body.symbol == s
                        || (body.symbol.is_empty() && core.engine(engine_index).symbol == s)
                })
        });
    }

    /// The ONE withdrawal of the modifies a scope takes, in flight or waiting ([`Self::withdraw_taken`]): every one not
    /// withdrawn yet whose `(core, engine index, the order it moves, the replacement's request)` passes `takes` places
    /// nothing more, and a replacement it placed is cancelled ([`Self::drive_modifies`]). How many it withdrew. A mass
    /// cancel's scope is [`Self::withdraw_modifies_in`]'s; a caller that takes orders by its own test passes that test.
    /// Cold, behind the caller's [`Self::modifies_open`] read.
    ///
    /// How often: once per mass cancel and per flatten's take while a modify is open.
    #[cold]
    #[inline(never)]
    pub(crate) fn withdraw_modifies_where(
        &mut self,
        mut takes: impl FnMut(&Self, usize, OrderIdKey, &OrderRequest) -> bool,
    ) -> usize {
        self.withdraw_taken(|core, a| takes(core, a.engine_index, a.old, a.body)).len()
    }

    /// The one loop every withdrawal runs ([`Self::withdraw_modifies`]'s by the order a cancel names,
    /// [`Self::withdraw_modifies_where`]'s by a scope): each modify not withdrawn yet that `takes` passes is withdrawn,
    /// in flight ([`OrderStageModify::Withdrawn`]) or WAITING for its mount or account
    /// ([`OrderStageModify::RestoredWithdrawn`]; one whose account runs no engine here is in no scope). A waiting
    /// one rides no `Snapshot` from then on, and the bind or join that puts it in flight ends it in words, placing
    /// nothing ([`Self::drive_modifies`]). The orders they moved, each with whether its end is unproven
    /// ([`ModifyMatch::unproven`]).
    ///
    /// How often: once per withdrawal ([`Self::withdraw_modifies`], [`Self::withdraw_modifies_where`]).
    fn withdraw_taken(
        &mut self,
        mut takes: impl FnMut(&Self, ModifyMatch<'_>) -> bool,
    ) -> Vec<(OrderIdKey, bool)> {
        let in_flight = self.cold.modifies.len();
        let taken: Vec<(usize, OrderIdKey, Option<OrderIdKey>, bool)> = self
            .open_modifies()
            .enumerate()
            .filter_map(|(i, m)| {
                m.filter(|&m| takes(self, m)).map(|m| (i, m.old, m.new, m.unproven))
            })
            .collect();
        for &(i, _, new, unproven) in &taken {
            match i.checked_sub(in_flight) {
                None => {
                    let a = &mut self.cold.modifies.as_mut_slice()[i];
                    // a re-keyed one's old order still fills for the replacement's leg (`rekeyed_leg_of`)
                    let rekeyed = match a.stage {
                        OrderStageModify::Rekeyed { old_leg, new_leg, .. } => {
                            Some((old_leg, new_leg))
                        }
                        _ => None,
                    };
                    a.stage = OrderStageModify::Withdrawn { new, unproven, rekeyed };
                }
                Some(w) => {
                    let withdrawn = OrderStageModify::RestoredWithdrawn;
                    self.cold.pending_modifies.as_mut_slice()[w].1 = withdrawn;
                }
            }
        }
        taken.into_iter().map(|(_, old, _, unproven)| (old, unproven)).collect()
    }

    /// **The ONE walk of the modifies a withdrawal may take**: every one in flight, then every one WAITING for its mount
    /// or account (`CoreCold::pending_modifies`), in that order, each as its stage answers ([`OrderStageModify::matched`]);
    /// `None` for one withdrawn already and for a waiting one whose account runs no engine here (in no scope).
    /// [`Self::withdraw_taken`] and [`Self::cancel_withdraws_a_modify`] read it. Cold, behind the caller's
    /// [`Self::modifies_open`] read.
    ///
    /// How often: once per withdrawal and per refused cancel's question while a modify is open.
    fn open_modifies(&self) -> impl Iterator<Item = Option<ModifyMatch<'_>>> {
        let waiting = self.cold.pending_modifies.iter().map(|(m, stage)| {
            let engine_index = self.engine_index_for_route_key(m.route_key)?;
            Some(stage.matched(engine_index, (m.root, m.old), &m.request))
        });
        let in_flight = self.cold.modifies.iter().map(|a| Some(a.matched()));
        in_flight.chain(waiting).map(|m| m.filter(|m| !m.withdrawn))
    }

    /// **Each open cancel-first modify's body not placed yet, as a held row** (door spec §9 item 1: what a modify will
    /// place, for the preview's book and the operator): every one [`Self::open_modifies`] walks whose replacement is not
    /// placed, its body under the logical order's key (`root`, the name the operator modifies it by), on its engine's
    /// account, flagged as planned, its mount the old order's live minting mount. A placed replacement is a registry row.
    ///
    /// How often: once per publish while a cancel-first modify is open ([`Self::modifies_open`]); never otherwise.
    #[cold]
    #[inline(never)]
    pub(crate) fn modify_body_views(&self) -> Vec<vike_execution::OrderHeldView> {
        self.open_modifies()
            .flatten()
            .filter(|m| m.new.is_none())
            .map(|m| {
                let r = m.body;
                vike_execution::OrderHeldView {
                    order_client_id: m.root,
                    venue: vike_model::Named::Known(r.venue),
                    symbol: r.symbol,
                    side: r.side,
                    qty: r.qty,
                    order_type: r.order_type.clone(),
                    price: r.price,
                    trigger_price: r.trigger_price,
                    parent_order_id: None,
                    account: label_on_venue(self.account_key(m.engine_index), r.venue)
                        .filter(|l| !l.is_default()),
                    release: None,
                    waiting_says: None,
                    attributes: r.attributes,
                    trail_percent: r.trail_percent,
                    adjust: r.adjust,
                    display_quantity: r.display_quantity,
                    reduce_only: r.reduce_only,
                    mount: self
                        .hot
                        .orders
                        .id_on_key(m.engine_index, m.old)
                        .and_then(|id| self.order_live_mount(id)),
                }
            })
            .collect()
    }

    /// The cancel-first modifies a `Snapshot` keeps: each whose cancel is out and whose replacement is not placed yet
    /// (`vike_execution::modify::ModifyReplace::cancelling_since`), and every one waiting for its account or its mount
    /// (`CoreCold::pending_modifies`); withdrawn ones left out (nothing is placed for them), as their stage answers
    /// ([`OrderStageModify::matched`]). An empty list while none waits.
    ///
    /// How often: once per `Snapshot` the core writes (live).
    pub(crate) fn modify_snap(&self) -> Vec<vike_journal::JournalSnapshotOrderModify> {
        // a waiting one rides every `Snapshot` whether its account runs an engine here or not: no engine is asked of it
        let waiting = self
            .cold
            .pending_modifies
            .iter()
            .filter(|(m, stage)| !stage.matched(0, (m.root, m.old), &m.request).withdrawn);
        self.cold
            .modifies
            .iter()
            .filter(|a| {
                let m = a.matched();
                !m.withdrawn && m.new.is_none()
            })
            .filter_map(|a| {
                let since_ms = a.fsm.cancelling_since()?;
                let mount_id = match a.route {
                    ModifyRoute::Mount { index, .. } => self.hot.mount_ids.get(index),
                    ModifyRoute::Engine => a.kept_mount,
                };
                Some(vike_journal::JournalSnapshotOrderModify {
                    route_key: self.engine(a.engine_index).route_key,
                    mount_id,
                    root: a.root,
                    old: a.old,
                    request: a.body.clone(),
                    since_ms,
                    filled_at_plan: a.filled_at_plan,
                })
            })
            .chain(waiting.map(|(m, _)| m.clone()))
            .collect()
    }

    /// **Put back the cancel-first modifies a `Snapshot` kept** (`CoreConfig::restored_modifies`), each on the engine
    /// its route key names and through the door that placed its old order: the mount the restore filed it under (with
    /// the id it filed), else the mount the record names, else the engine. A replay core holds each as the live core
    /// did, on its engine when it mounts none of its mount (it lowers that mount's records there), naming the mount
    /// again in its own `Snapshot`; a LIVE boot's waits for proof its old order ended ([`Self::resume_told`]). One
    /// whose account runs no engine here yet, or (on a live core) whose mount has not mounted yet, WAITS
    /// (`CoreCold::pending_modifies`, in every `Snapshot`): that mount's bind or that account's join resumes it
    /// ([`Self::resume_pending_modifies`]).
    ///
    /// One whose old order a restored flatten's take names (`CoreConfig::takes`, `OrderTakeClose::venue_orders`) was
    /// WITHDRAWN by that take, whose `OrderTakeClose` may be the journal's last word on it (a crash before the next
    /// `Snapshot`): it goes back withdrawn, so nothing is placed after the flatten and its end is said in words. Of the
    /// modifies a `Snapshot` keeps (cancel-first, its cancel out and nothing placed, or waiting: [`Self::modify_snap`]),
    /// a take names the old order only of one it withdrew: one it keeps leaves that order to the modify, watching it in
    /// its row apart from its venue orders (`OrderTakeClose::watched`, a position this law does not read).
    ///
    /// How often: once per spawned core, at assembly.
    pub(crate) fn restore_modifies(&mut self, kept: Vec<vike_journal::JournalSnapshotOrderModify>) {
        let taken = |m: &vike_journal::JournalSnapshotOrderModify| {
            (self.hot.config.takes.iter())
                .any(|t| t.route_key == m.route_key && t.venue_orders.contains(&m.old))
        };
        let kept: Vec<_> = kept
            .into_iter()
            .map(|m| {
                let stage = if taken(&m) {
                    OrderStageModify::RestoredWithdrawn
                } else {
                    OrderStageModify::Restored { gone: false }
                };
                (m, stage)
            })
            .collect();
        self.put_back_modifies(kept);
    }

    /// [`Self::restore_modifies`]'s loop, each row with its waiting stage: one a cancel withdrew while it waited
    /// ([`Self::withdraw_taken`]) goes in flight withdrawn, for the drive to end it in words; on a live core every other
    /// one waits for proof its old order ended, a pass's proof of that end kept.
    ///
    /// How often: once at assembly, and per mount's bind and account's join while a modify waits.
    fn put_back_modifies(
        &mut self,
        kept: Vec<(vike_journal::JournalSnapshotOrderModify, OrderStageModify)>,
    ) {
        for (m, stage) in kept {
            let engine_index = self.engine_index_for_route_key(m.route_key);
            let route = match (self.modify_route_of(m.old), m.mount_id) {
                (route @ ModifyRoute::Mount { .. }, _) => Some(route),
                (ModifyRoute::Engine, None) => Some(ModifyRoute::Engine),
                (ModifyRoute::Engine, Some(id)) => self
                    .hot
                    .mount_ids
                    .position(id)
                    .map(|index| ModifyRoute::Mount { index, id: None, rebalance: None })
                    .or(self.hot.config.replay_core.then_some(ModifyRoute::Engine)),
            };
            // the count its cancel, or a pass's read of its end, states sizes the replacement (`left_to_place`): awaited
            // from here, while it waits for its mount too (a pass before the bind notes it), and kept for an order no
            // registry holds
            if let Some(engine_index) = engine_index {
                self.engine_mut(engine_index).await_filled_at_cancel(m.old);
            }
            let (Some(engine_index), Some(route)) = (engine_index, route) else {
                self.cold.pending_modifies.with(&mut self.rare, |p| p.push((m, stage)));
                continue;
            };
            let kept_mount = m.mount_id.filter(|_| matches!(route, ModifyRoute::Engine));
            let engine = self.engine_mut(engine_index);
            if !engine.registry.contains_key(&m.old) {
                engine.await_unheld_cancel(m.old);
            }
            // a LIVE boot's resumed modify: its every end journaled at once (`OrderModify::resumed`)
            let live = !self.hot.config.replay_core;
            let stage = if stage == OrderStageModify::RestoredWithdrawn {
                OrderStageModify::Withdrawn { new: None, unproven: live, rekeyed: None }
            } else if live {
                let gone = stage == (OrderStageModify::Restored { gone: true });
                let owed = self.restore_owes(m.old);
                OrderStageModify::Resumed { owed, since: None, gone }
            } else {
                OrderStageModify::Started
            };
            let resumed = OrderModify {
                root: m.root,
                old: m.old,
                engine_index,
                route,
                body: m.request,
                filled_at_plan: m.filled_at_plan,
                fsm: ModifyReplace::begin(ModifyPlacement::CancelFirst, m.since_ms),
                stage,
                resumed: live,
                kept_mount,
            };
            self.cold.modifies.with(&mut self.rare, |modifies| modifies.push(resumed));
        }
    }

    /// **A reconcile pass on engine `engine_index` reads the old order of a modify ENDED**, in flight or waiting for its
    /// mount. A CANCELLED or EXPIRED row (a part fill, then a cancel while the node was down) states that order's FINAL
    /// filled quantity, noted as its cancel's count would be (`vike_execution::Engine::note_filled_at_cancel`), so the
    /// replacement is placed at what is left ([`Self::left_to_place`]). A FILLED row is a whole fill whatever count it
    /// states (fxcm's and okx's algo rows carry 0: sized off it, the whole replacement was placed), so the modify ends
    /// `OldFilled`, nothing placed (`vike_execution::Engine::note_filled_whole`). Any other terminal row states no
    /// fill. The rows are read as the restore named them (`restore.rs`'s translation step: a wire id, a venue's own
    /// id), so every venue's row is seen. A replay core judges no restore and so sees the raw rows: it places the size
    /// live's record states ([`Self::place_journaled_replacement`]), never one of its own. Cold: a pass while a modify
    /// is open ([`Self::modifies_open`]).
    ///
    /// How often: once per reconcile pass while a modify is open (live).
    pub(crate) fn note_modify_final_counts(
        &mut self,
        engine_index: usize,
        orders: &[vike_model::OrderStatusReport],
    ) {
        use vike_model::OrderStatus;
        for row in orders.iter() {
            let whole = match row.status {
                OrderStatus::Filled => true,
                OrderStatus::Canceled | OrderStatus::Expired => false,
                _ => continue,
            };
            let Some(key) = row.order_client_id else { continue };
            let in_flight =
                self.cold.modifies.iter().any(|a| a.engine_index == engine_index && a.old == key);
            let waiting = || {
                self.cold.pending_modifies.iter().any(|(m, _)| {
                    m.old == key
                        && self.engine_index_for_route_key(m.route_key) == Some(engine_index)
                })
            };
            if !(in_flight || waiting()) {
                continue;
            }
            let engine = self.engine_mut(engine_index);
            if whole {
                engine.note_filled_whole(key);
            } else {
                engine.note_filled_at_cancel(key, row.filled_qty);
            }
        }
    }

    /// Whether the boot restore still owes a verdict on the order keyed `key`: an entry of the ownership file's
    /// restored orders NOT JUDGED yet (a mounted slot's, or of a mount not mounted yet) that no pass has found gone or
    /// filled (`restore.rs`), by the key its line was given where the file loaded.
    ///
    /// How often: once per resumed modify at each boundary until it is told, and per modify put back.
    fn restore_owes(&self, key: OrderIdKey) -> bool {
        self.cold.restored_orders.get(key).is_some_and(|(_, s)| s.matched() == RARE_RESTORED_ORDERS)
    }

    /// **Has a RESUMED modify's old order PROVABLY ended?** ([`OrderStageModify::Resumed`]), asked at each boundary until it
    /// has. The replacement goes out only on proof, never beside an order that may still rest:
    /// - the registry holds the order (its account's pass adopted it, or a paper book rested it again): the machine
    ///   reads it from here, and while it still rests its cancel is sent again (the process the restart cut may not
    ///   have sent it);
    /// - at the first boundary otherwise, its cancel is sent again to the account's client
    ///   ([`Self::cancel_unheld`]), and the venue's answer is kept (`vike_execution::Engine::unheld_cancel`);
    /// - the venue answered with a whole fill, or a pass read it FILLED, whatever count its row states: the modify ends
    ///   `OldFilled`;
    /// - its final filled quantity is stated (the cancel's answer, or a pass's cancelled or expired row of it, read as
    ///   the restore named it: [`Self::note_modify_final_counts`]), which is its end too: the replacement is placed at
    ///   what is LEFT ([`Self::left_to_place`], from the `filled_at_plan` the `Snapshot` kept);
    /// - it traded by a size no count states (a pass found it filled while down, part or whole; a partial fill): it
    ///   waits for its cancel's answer, which may state the count; an answer that states none, or none past
    ///   [`RESUME_GIVE_UP_MS`], ends the modify `ResumeUnconfirmed`, nothing placed, never in a whole fill's words;
    /// - a pass proved it GONE (a terminal report, or quiet passes of a kind its client lists: the stage's
    ///   `gone`, set by [`Self::prove_old_gone`]): the replacement is placed;
    /// - the venue answered the cancel with its end, stating no count (done, or "no such order" settled by the bridge,
    ///   which reads so even for an order that filled while down): placed only once a pass found it absent and its
    ///   client lists its kind (`OrderStageRestore::Unproven`'s `kind_listed`); while the restore owes its verdict it waits, and
    ///   one the restore owes no verdict on ends `ResumeUnconfirmed`;
    /// - a pass found it absent but its client cannot list its kind (a stop on aster, a take-profit on oanda), or it
    ///   left the restore's tables with no verdict (a released operator's stop, an unmount): nothing can prove its end,
    ///   so the modify ends `ResumeUnconfirmed` and nothing is placed;
    /// - while the restore still owes its verdict, the modify waits, for as long as the restore takes; one the restore
    ///   never owed ends `ResumeUnconfirmed` past [`RESUME_GIVE_UP_MS`] from the first boundary.
    ///
    /// Every end is journaled at once (`OrderModify::resumed`).
    ///
    /// The restore's verdicts are asked by its old order's key.
    ///
    /// How often: once per resumed modify at each drain-loop boundary until its old order is told.
    fn resume_told(&mut self, a: &mut OrderModify, now: i64) -> ResumeTold {
        let OrderStageModify::Resumed { owed, since, gone } = &mut a.stage else {
            return ResumeTold::Told;
        };
        let first = since.is_none();
        let since = *since.get_or_insert(now);
        let (owed, gone) = (*owed, *gone);
        let engine_index = a.engine_index;
        let status = ModifyOrderStatus::of(self.engine(engine_index).registry.status_of(&a.old));
        if status != ModifyOrderStatus::Unknown {
            if matches!(
                status,
                ModifyOrderStatus::Pending | ModifyOrderStatus::Resting | ModifyOrderStatus::Partly
            ) {
                self.engine_mut(engine_index).cancel_order_with_intent(
                    a.old,
                    OrderCancelIntent::Unspecified,
                    CancelCause::User,
                );
                self.pump_client();
            }
            return self.resume_settled(a, now, ResumeTold::Told);
        }
        if first {
            self.cancel_unheld(engine_index, a.old, a.body.symbol);
        }
        let told = self.engine(engine_index).unheld_cancel(&a.old);
        let unconfirmed = ResumeTold::Ended(ModifyEnd::ResumeUnconfirmed);
        let timed_out = now.saturating_sub(since) > RESUME_GIVE_UP_MS;
        if told.end == Some(vike_model::OrderStatus::Filled)
            || self.engine(engine_index).filled_whole(&a.old)
        {
            return self.resume_settled(a, now, ResumeTold::Ended(ModifyEnd::OldFilled));
        }
        // its final filled quantity, as its cancel's answer or a pass's cancelled or expired row of it states it:
        // either is its end, and what is left of it is placed (`left_to_place`)
        if self.engine(engine_index).filled_at_cancel(&a.old).is_some() {
            return self.resume_settled(a, now, ResumeTold::Told);
        }
        // it traded, part or whole, by a size no count states: its cancel's answer may still state one; past it,
        // nothing can size what is left
        let spent = self.spent_filled_of_key(a.old);
        if spent || told.traded {
            if told.end.is_some() || timed_out {
                return self.resume_settled(a, now, unconfirmed);
            }
            return ResumeTold::Waits;
        }
        if gone {
            return self.resume_settled(a, now, ResumeTold::Told);
        }
        // An answer that states no count proves its end only once a pass has judged the order absent, of a kind its
        // client lists: "no such order" reads as a cancel even of an order that filled while down.
        let kind_listed = match self.unproven_of_key(a.old) {
            Some(&OrderStageRestore::Unproven { kind_listed, .. }) => Some(kind_listed),
            _ => None,
        };
        match kind_listed {
            Some(false) => return self.resume_settled(a, now, unconfirmed),
            Some(true) if told.end.is_some() => {
                return self.resume_settled(a, now, ResumeTold::Told);
            }
            _ => {}
        }
        if self.restore_owes(a.old) {
            return ResumeTold::Waits;
        }
        if owed || told.end.is_some() || timed_out {
            return self.resume_settled(a, now, unconfirmed);
        }
        ResumeTold::Waits
    }

    /// A resumed modify leaves its wait with `told`: its proof is forgotten with its stage (now
    /// [`OrderStageModify::Started`]), and its machine reads the registry from `now` (its cancel's wait counted
    /// from the boundary that settled it, not from the process the restart cut).
    ///
    /// How often: once per resumed modify.
    fn resume_settled(&mut self, a: &mut OrderModify, now: i64, told: ResumeTold) -> ResumeTold {
        a.stage = OrderStageModify::Started;
        a.fsm = ModifyReplace::begin(ModifyPlacement::CancelFirst, now);
        told
    }

    /// **A pass proved the order keyed `key` GONE** (`restore.rs`'s `restore_gone`): the proof is kept in the stage of
    /// the modify whose OLD order it is, waiting for proof in flight ([`OrderStageModify::Resumed`]) or for its
    /// mount or account ([`OrderStageModify::Restored`], which its resume carries on), and of no other modify. A
    /// withdrawn one places nothing and keeps no proof.
    ///
    /// How often: once per order a pass proves gone while a modify is open.
    pub(crate) fn prove_old_gone(&mut self, key: OrderIdKey) {
        for a in self.cold.modifies.as_mut_slice() {
            if a.old == key
                && let OrderStageModify::Resumed { gone, .. } = &mut a.stage
            {
                *gone = true;
            }
        }
        for (m, stage) in self.cold.pending_modifies.as_mut_slice() {
            if m.old == key
                && let OrderStageModify::Restored { gone } = stage
            {
                *gone = true;
            }
        }
    }

    /// **The book's leg a modify's OLD order now fills**: the replacement's, `new_leg`, once a new-first modify re-keyed
    /// the leg `old_leg` to it ([`OrderStageModify::Rekeyed`], and a withdrawn one that was, `Withdrawn`'s `rekeyed`).
    /// The old order still rests until its cancel is answered and may fill meanwhile: that fill drives the
    /// replacement's leg at once (`cold/contingency.rs`'s `drive_contingency`), what of it the leg has not been driven
    /// by yet. `None` for an order no modify re-keyed. Cold: asked by the contingency classifier and drive only while a
    /// modify is in flight (`RARE_MODIFIES`).
    ///
    /// How often: once per fill of a contingency leg while a modify is in flight (`RARE_MODIFIES`).
    pub(crate) fn rekeyed_leg_of(&self, leg: OrderCoreId) -> Option<OrderCoreId> {
        self.cold.modifies.iter().find_map(|a| {
            let (old_leg, new_leg) = match a.stage {
                OrderStageModify::Rekeyed { old_leg, new_leg, .. }
                | OrderStageModify::Withdrawn { rekeyed: Some((old_leg, new_leg)), .. } => {
                    (old_leg, new_leg)
                }
                _ => return None,
            };
            (old_leg == leg).then_some(new_leg)
        })
    }

    /// **Send the cancel of an order no registry holds** (a resumed modify's old order: the process the restart cut may
    /// not have sent it) through its account's client, as `recon cancel` does (`refusals/unheld.rs`'s
    /// `cancel_reconcile_order`): the client told the order's symbol first where that pair is true
    /// (`row_symbol_is_taught`; a per-symbol router sends an unknown id's cancel to the mounted symbol, whose "unknown
    /// order" would be no answer), and the venue's answer kept (`vike_execution::Engine::unheld_cancel`). A paper book
    /// holds no venue order, so nothing is sent to one. A flatten's take sends it for a waiting modify it withdrew,
    /// which will never send it (`cold/closes.rs`'s `take_resting_closes`).
    ///
    /// How often: once per resumed modify's old order no registry holds, and per such order a flatten's take cancels.
    pub(crate) fn cancel_unheld(
        &mut self,
        engine_index: usize,
        key: OrderIdKey,
        symbol: vike_marketdata::Symbol,
    ) {
        if self.engine(engine_index).tier == vike_model::AccountTier::Paper {
            return;
        }
        if crate::runtime::refusals::row_symbol_is_taught(self.engine(engine_index).venue) {
            let engine = self.engine_mut(engine_index);
            let taught = vike_execution::RestoredOrder::new(key, symbol.to_string());
            engine.client.adopt_restored(&[taught], engine.registry.sessions());
        }
        let engine = self.engine_mut(engine_index);
        // A cancel leaves even when the journal could not record it (decision 0279's addendum of 2026-11-23).
        let _ = engine.fence_send();
        engine.await_unheld_cancel(key);
        let sent =
            engine.client.cancel(key, engine.registry.sessions(), OrderCancelIntent::Unspecified);
        if let Err(why) = sent {
            tracing::warn!(target: "vike_core::core", old = %self.key_shown(key), why = %why,
                "a resumed modify's cancel was not sent: nothing is placed until its old order's end is proved");
        }
        self.pump_client();
    }

    /// **Resume the modifies that waited for an account or a mount** (`CoreCold::pending_modifies`): at a mount's bind
    /// and an account's join, each is offered again to [`Self::put_back_modifies`], which holds back whatever still
    /// cannot run.
    ///
    /// How often: once per mount's bind and account's join: one test of `rare` (`RARE_PENDING_MODIFIES`).
    pub(crate) fn resume_pending_modifies(&mut self) {
        if self.rare & RARE_PENDING_MODIFIES == 0 {
            return;
        }
        let pending = self.cold.pending_modifies.with(&mut self.rare, std::mem::take);
        self.put_back_modifies(pending);
    }

    /// **The modifies mount `mount` left waiting are dropped at its unmount**, each said in words
    /// (`NoteCoreRestore::ModifyDropped`): nothing will place their replacements, and a later mount of the same id must
    /// not place one for a strategy that was taken down. The drop is journaled at once, as every end of a kept modify
    /// is ([`Self::drive_modifies`]): a `Snapshot` without them (the unmount's last step, so it holds the unmount
    /// whole). A refold from the `Snapshot` before it would bring them back: its replay core holds each in flight on
    /// its engine (it mounts none of that mount) and names the mount again in its own `Snapshot`.
    ///
    /// How often: once per unmount.
    pub(crate) fn drop_pending_modifies_of(&mut self, mount: vike_model::MountId) {
        if self.rare & RARE_PENDING_MODIFIES == 0 {
            return;
        }
        let (dropped, kept): (Vec<_>, Vec<_>) = self
            .cold
            .pending_modifies
            .with(&mut self.rare, std::mem::take)
            .into_iter()
            .partition(|(m, _)| m.mount_id == Some(mount));
        self.cold.pending_modifies.with(&mut self.rare, |p| *p = kept);
        if dropped.is_empty() {
            return;
        }
        for (m, _) in dropped {
            if let Some(engine_index) = self.engine_index_for_route_key(m.route_key) {
                let engine = self.engine_mut(engine_index);
                engine.release_filled_at_cancel(m.old);
                // a take that withdrew it may have sent its unheld cancel (`cancel_unheld`)
                engine.forget_unheld_cancel(m.old);
            }
            let note = NoteCoreRestore::ModifyDropped { mount, old: self.name_of_key(m.old) };
            tracing::warn!(target: "vike_core::core", "{note}");
            self.say_restore(note);
        }
        // a no-op on a core with no journal (a replay core's)
        self.write_snap_after_delivery(self.hot.engine.now_ms);
    }

    /// The drain-loop boundary's driver: advance every modify in flight one pass. The caller has
    /// gated on `!self.modifies.is_empty()`. A replay core places no replacement here (module doc).
    ///
    /// A modify this pass GAVE UP on (its cancel unanswered past `CANCEL_GIVE_UP_MS`, or a resumed one's end unproven)
    /// ended on this core's clock, at a boundary no journaled record may have driven, and a refold would decide again on
    /// ITS clock, the last record's stamp: the venue's late `Canceled` reads the old order gone, and the next boot places
    /// the replacement live abandoned. A RESUMED modify's every end is as unsafe to refold (`OrderModify::resumed`):
    /// a replay core holds no order a pass adopted, nor the counts the restore's translation read. So each is
    /// journaled: a `Snapshot` without the modify, before any later record (`write_snap`: framed at the next append; a
    /// no-op on a core with no journal, a replay core's).
    ///
    /// `#[cold]`, out of line: a pass only while a cancel-then-new modify is in flight. Inlined into every history
    /// run's loop, its body set that loop's registers (F0 2026-12-22, out of line: `tick-core-msg-streams` -3 instr a
    /// quote, `tick-core-msg` -3).
    ///
    /// How often: once per drain-loop boundary while a modify is in flight (`RARE_MODIFIES`).
    #[cold]
    #[inline(never)]
    pub(crate) fn drive_modifies(&mut self, now: i64) {
        let may_place = !self.hot.config.replay_core;
        let mut modifies = self.cold.modifies.with(&mut self.rare, std::mem::take);
        modifies.retain_mut(|a| !self.drive_one(a, now, may_place, None));
        // a modify started while these ran (none can: begin_replace is a command) would be kept
        self.cold.modifies.with(&mut self.rare, |started| {
            modifies.append(started);
            *started = modifies;
        });
        if std::mem::take(&mut self.cold.modify_gave_up) {
            self.write_snap(now);
        }
    }

    /// REPLAY core: the journal's record of the replacement of `old` (its `MintedSubmit` naming the order
    /// it `replaces`, re-applied by `crates/vike-core/src/replay/refold.rs`'s `replay_tail`) places it HERE,
    /// at that record's stamp `now` and its size `qty`, as the live boundary did: the same pass over that one modify,
    /// allowed to place. The size is the record's, never sized again ([`Self::left_to_place`]): live sized it off
    /// counts a replay core may not see (a row the restore translated, an order a pass adopted). A replacement
    /// already placed (new-first, inside the Modify) is left alone. `false` when no modify of `old` is in flight.
    ///
    /// How often: once per journaled replacement a replay core re-applies; never on a live core.
    pub(crate) fn place_journaled_replacement(
        &mut self,
        old: OrderIdKey,
        now: i64,
        qty: f64,
    ) -> bool {
        let Some(i) = self.cold.modifies.iter().position(|a| a.old == old) else { return false };
        let mut a = self.cold.modifies.with(&mut self.rare, |modifies| modifies.remove(i));
        if a.replacement().is_some() || !self.drive_one(&mut a, now, true, Some(qty)) {
            self.cold.modifies.with(&mut self.rare, |modifies| modifies.insert(i, a));
        }
        true
    }

    /// One pass over one modify; `true` when it has ended. `may_place: false` (a replay core's own
    /// boundary) leaves a modify that would place its replacement now exactly as it was. A replacement placed goes at
    /// `journaled`, the size the journal's record states, else at what is left ([`Self::left_to_place`]).
    ///
    /// How often: once per modify in flight at each drain-loop boundary, and per journaled replacement a replay places.
    fn drive_one(
        &mut self,
        a: &mut OrderModify,
        now: i64,
        may_place: bool,
        journaled: Option<f64>,
    ) -> bool {
        let engine_index = a.engine_index;
        let status = |this: &Self, key: OrderIdKey| {
            ModifyOrderStatus::of(this.engine(engine_index).registry.status_of(&key))
        };
        let ModifyMatch { new, waits, unproven, withdrawn, .. } = a.matched();
        if withdrawn {
            self.hot.dirty = true;
            // a replacement whose cancel is already out (a flatten's take sent it) is not cancelled twice
            if let Some(n) = new
                && !self.cancel_out(engine_index, n)
            {
                self.engine_mut(engine_index).cancel_order_with_intent(
                    n,
                    OrderCancelIntent::Unspecified,
                    CancelCause::User,
                );
            }
            self.pump_client();
            // its old order's end unproven (`ModifyMatch::unproven`): no one saw it cancelled, a pass will tell; a
            // waiting modify's proof dies with its stage
            let end = if unproven { ModifyEnd::WithdrawnUnproven } else { ModifyEnd::OldGone };
            self.finish_modify(a, end, None, now);
            return true;
        }
        if waits.is_some() {
            match self.resume_told(a, now) {
                ResumeTold::Told => {}
                // nothing moved: nothing to publish
                ResumeTold::Waits => return false,
                ResumeTold::Ended(end) => {
                    self.hot.dirty = true;
                    self.finish_modify(a, end, None, now);
                    return true;
                }
            }
        }
        self.hot.dirty = true; // the registry and the notes may move: publish them
        let old = status(self, a.old);
        let new = a.replacement().map_or(ModifyOrderStatus::Unknown, |n| status(self, n));
        if a.fsm.take_cancel_advisory(now) && self.keeps_recent() {
            let (root, old) = (self.name_of_key(a.root), self.name_of_key(a.old));
            self.say_note(&NoteCoreOrder::ModifyCancelUnconfirmedYet { root, old });
        }
        let before = a.fsm.clone();
        let step = a.fsm.step(old, new, now);
        // The cancel-first replacement is sized NOW, never at the plan (`left_to_place`), unless the journal's record
        // states the size live placed. Nothing to place ends the modify, placing nothing: on a replay core too, at its
        // own boundary (it sees no count live did not: never more filled than live read).
        let sizes = step.send == ModifyAct::SubmitNew && journaled.is_none();
        let left = match sizes.then(|| self.left_to_place(a)) {
            Some(Err(end)) => {
                self.finish_modify(a, end, None, now);
                return true;
            }
            left => left.and_then(Result::ok),
        };
        if step.send == ModifyAct::SubmitNew && !may_place {
            a.fsm = before; // the journal's record places it (`place_journaled_replacement`)
            return false;
        }
        let mut end = step.end;
        // our gate's denial of the replacement, carried to the ending's words (`place_replacement`)
        let mut denied = None;
        match step.send {
            ModifyAct::Nothing => {}
            ModifyAct::SubmitNew => {
                a.body.qty = journaled.or(left).unwrap_or(a.body.qty);
                if let Err(denial) = self.place_replacement(a, now) {
                    end = Some(ModifyEnd::NewRefused { old_stands: false });
                    denied = denial;
                }
            }
            ModifyAct::CancelOld => {
                // The replacement is ANSWERED and the old stop is about to go: from here the bracket's
                // book keys the leg by the replacement, so a take-profit fill cancels the stop that is
                // in force. Not before: until it is answered the new order may be refused, and a
                // refusal of a book member reads as "the protective exit died unfilled".
                if step.end.is_none()
                    && self.rare & RARE_CONTINGENCY != 0
                    && let Some(n) = a.replacement()
                    && let Some(old) = self.number_of_key(Some(engine_index), a.old)
                    && let Some(new) = self.number_of_key(Some(engine_index), n)
                {
                    self.cold.contingency.with(&mut self.rare, |c| c.rename(old, new));
                    self.cold.ouo.rekey(old, new);
                    // the book's leg is the replacement from here: the old order's later fills drive it
                    if self.cold.contingency.contains(new) {
                        a.stage = OrderStageModify::Rekeyed { new: n, old_leg: old, new_leg: new };
                    }
                }
                // new-first, the replacement ended while the old order's cancel is still unanswered (`NewGone` from
                // `Cancelling`): no second cancel; one the venue refused is no longer out, so it is sent again
                if !self.cancel_out(engine_index, a.old) {
                    self.engine_mut(engine_index).cancel_order_with_intent(
                        a.old,
                        OrderCancelIntent::Unspecified,
                        CancelCause::User,
                    );
                }
            }
            ModifyAct::CancelNew => {
                if let Some(n) = a.replacement() {
                    self.engine_mut(engine_index).cancel_order_with_intent(
                        n,
                        OrderCancelIntent::Unspecified,
                        CancelCause::User,
                    );
                }
            }
        }
        if step.send != ModifyAct::Nothing {
            // fold the events an in-process client (the paper exchange) queued for what was just sent
            self.pump_client();
        }
        match end {
            Some(end) => {
                self.finish_modify(a, end, denied, now);
                true
            }
            None => false,
        }
    }

    /// **The size a cancel-first replacement is placed at**: what the modify asked for (`body`, sized when it was
    /// planned) less every fill the old order took since the plan (`filled_at_plan`), floored to the symbol's lot. The
    /// old order's fills are `Engine::final_filled`: the LARGER of the registry's folded `filled_qty` and the final filled
    /// quantity its venue's cancel answer stated (binance's and aster's `executedQty`/`z`, the read-back of a lost cancel
    /// answer included; a reconcile pass's cancelled or expired row of it too, [`Self::note_modify_final_counts`], whose
    /// FILLED row ends the modify `OldFilled` whatever its count), stated by this
    /// modify's own cancel alone (`Engine::forget_filled_at_cancel` at its start): a
    /// fill that beat the cancel is so never placed again, folded before the `Canceled`, after it in the same batch, or
    /// after it in a later batch, where the registry drops it (on binance an unflagged take-profit of a long 8, 3 filled,
    /// moved, 2 more filled in the cancel: placed at 5 it left the book SHORT 2). A replay core never places the size
    /// this reads: it places the size the replacement's `MintedSubmit` states ([`Self::place_journaled_replacement`]),
    /// since a count live read may come from what no record carries (an adopted order's report, a row the restore
    /// translated). `body` unchanged while nothing filled since the plan. `Err(ModifyEnd::NothingLeft)` when what is
    /// left is nothing or floors to no whole lot: nothing is placed, and no zero size reaches the submit path. Any other
    /// size goes to the submit path's gate like every send, so a remainder under the venue's minimum size is judged by
    /// the gate's own law (a pure reduce passes it), and a refusal ends the modify on the refused-replacement path.
    ///
    /// shortcut: a venue whose cancel answer states no final filled quantity (oanda's, polymarket's) is sized from the
    /// folded fills alone, so a fill it reports after its `Canceled` is placed again; give its bridge the count
    /// (`OrderCancelAck::stating_filled`) if one is seen to.
    ///
    /// How often: once per cancel-first replacement placed.
    fn left_to_place(&self, a: &OrderModify) -> Result<f64, ModifyEnd> {
        let engine = self.engine(a.engine_index);
        // a pass read it FILLED: a whole fill, whatever count its row states (`note_modify_final_counts`)
        if engine.filled_whole(&a.old) {
            return Err(ModifyEnd::OldFilled);
        }
        // the registry's count while it holds the order, the plan's once it has dropped it
        let folded = engine.registry.get(&a.old).map_or(a.filled_at_plan, |mo| mo.filled_qty);
        let filled = engine.final_filled(&a.old, folded);
        if filled <= a.filled_at_plan {
            return Ok(a.body.qty);
        }
        // a quantity as the ending's words name it, the subtractions' f64 noise rounded off
        let shown = |q: f64| (q * 1e12).round() / 1e12;
        let left = a.body.qty - (filled - a.filled_at_plan);
        if left <= a.body.qty * 1e-9 {
            return Err(ModifyEnd::NothingLeft { filled: shown(filled) });
        }
        let lot = engine.gate.limits.grid_for(a.body.symbol).lot_size.unwrap_or(0.0);
        // the floor's own guard keeps a size f64 left a few ulps under a whole lot (decision 0346)
        let placed = vike_model::floor_to_step(left, lot);
        if placed <= 0.0 {
            return Err(ModifyEnd::NothingLeft { filled: shown(filled) });
        }
        // the venue's minimum size is the gate's law: the submit path judges what is placed
        Ok(placed)
    }

    /// A modify has ended: tell the operator in words, put the bracket's book right, and leave the old
    /// order standing wherever it can. `denied`: our gate's typed denial of the replacement, handed on by the
    /// placement that met it ([`Self::place_replacement`]).
    ///
    /// How often: once per cancel-then-new modify's end.
    fn finish_modify(
        &mut self,
        a: &OrderModify,
        end: ModifyEnd,
        denied: Option<vike_model::RefusalOrderDenial>,
        now: i64,
    ) {
        let engine = self.engine_mut(a.engine_index);
        engine.release_filled_at_cancel(a.old);
        engine.forget_unheld_cancel(a.old);
        // the clock's decision, and any end of a resumed modify (`OrderModify::resumed`), journaled by the drive
        // (`drive_modifies`)
        self.cold.modify_gave_up |=
            matches!(end, ModifyEnd::CancelUnconfirmed | ModifyEnd::ResumeUnconfirmed) || a.resumed;
        let replacement = a.replacement();
        // the two ids as the operator's words name them (rendered for the words alone)
        let (old_id, new_id) =
            (self.name_of_key(a.old), self.name_of_key(replacement.unwrap_or(OrderIdKey::EMPTY)));
        // a replacement refused with a TYPED error ends in the catalog value that carries it (a screen says it in this
        // ending's words), every other failed ending in its own (`ModifyEnd::ending`); the words below
        // only for the log
        let typed = replacement
            .and_then(|n| {
                let inner = self.engine(a.engine_index).rejection(&n)?.code();
                end.refusal((old_id.as_str(), new_id.as_str()), inner, None, denied)
            })
            .or_else(|| end.ending((old_id.as_str(), new_id.as_str()), denied));
        let words = match &typed {
            Some(refusal) => refusal.to_string(),
            None => end.words(old_id.as_str(), new_id.as_str(), None, denied),
        };
        // A bracket leg is re-keyed to the replacement once it is answered (`ModifyAct::CancelOld`, above). The
        // book follows the LOGICAL leg: driven as the terminal the leg really had when the modify ends
        // with it gone. Before the re-key the old order is still the book's leg and its own events
        // drove the book, so there is nothing to put right.
        // the two orders' numbers, asked only while the book or the OUO counts hold something
        let keeps = self.rare & RARE_CONTINGENCY != 0 || !self.cold.ouo.is_empty();
        let old_leg = keeps.then(|| self.number_of_key(Some(a.engine_index), a.old)).flatten();
        let new_leg = replacement
            .filter(|_| keeps)
            .and_then(|n| self.number_of_key(Some(a.engine_index), n))
            .filter(|&l| self.cold.contingency.contains(l));
        if let Some(new) = new_leg {
            // The old order's fills after the re-key drove this leg as they landed (`rekeyed_leg_of`, read by
            // `drive_contingency`), each counted driven: only what of them was not driven yet is driven now, so no
            // fill is spent twice.
            let (filled, px) = self
                .engine(a.engine_index)
                .registry
                .get(&a.old)
                .map_or((0.0, 0.0), |mo| (mo.filled_qty, mo.average_fill_price));
            let undriven = match old_leg {
                Some(old) => self.cold.ouo.undriven(old, filled),
                None => filled.max(0.0),
            };
            match end {
                ModifyEnd::OldFilled | ModifyEnd::NothingLeft { .. } => {
                    self.drive_contingency_on_fill(new, undriven, px, true, now)
                }
                ModifyEnd::OldGone | ModifyEnd::NewGone | ModifyEnd::BothGone => {
                    if undriven > 1e-12 {
                        self.drive_contingency_on_fill(new, undriven, px, false, now);
                    }
                    self.drive_contingency_on_terminal(new);
                }
                ModifyEnd::Replaced
                | ModifyEnd::OldNotCancelled
                | ModifyEnd::CancelUnconfirmed
                | ModifyEnd::ResumeUnconfirmed
                | ModifyEnd::WithdrawnUnproven
                | ModifyEnd::NewRefused { .. }
                | ModifyEnd::NewSilent { .. } => {
                    if undriven > 1e-12 {
                        self.drive_contingency_on_fill(new, undriven, px, false, now);
                    }
                }
            }
        }
        if !end.old_stands()
            && let Some(old) = old_leg
        {
            self.cold.ouo.forget_order(old);
        }
        // An OUO leg's size moved again while this modify was in flight: one more resize, to it.
        self.resize_after_modify(a.engine_index, a.old, replacement, now);
        // The old order stands: the strategy's id names it again (it moved to the replacement when that was
        // placed, and the replacement's refusal retires the id from IT).
        if end.old_stands()
            && let ModifyRoute::Mount { index, id: Some(id), rebalance } = &a.route
            && end != ModifyEnd::OldNotCancelled
        {
            // its number (a mount's order was numbered at its lowering); one the core never numbered is interned
            let old = match self.number_of_key(Some(a.engine_index), a.old) {
                Some(old) => old,
                None => self.intern_order_key(Some(a.engine_index), a.old, &old_id),
            };
            if let Some(replaced) = self.hot.orders.file_id(old, *index, *id) {
                self.release_order(replaced);
            }
            if let Some(rebalance) = *rebalance {
                self.hot.orders.file_rebalance(&mut self.rare, old, rebalance);
            }
        }
        if end.succeeded() {
            tracing::info!(target: "vike_core::core", root = %self.key_shown(a.root), old = %old_id, new = %new_id, "modify: {words}");
            let root = self.name_of_key(a.root);
            self.say_note(&NoteCoreOrder::ModifyReplaced { root, old: old_id, new: new_id });
            return;
        }
        // A failed cancel-then-new is a NON-terminal rejection of the modify, on the order that still stands
        // (or, when none does, on the name the operator used), never a silent loss.
        let on = if end.old_stands() { a.old } else { a.root };
        // A replacement our gate denied is heard `ModifyDenied` with that typed denial (decision 0305, verdict 7), but
        // only where the old order STANDS: `ModifyDenied` says the order keeps its terms. Gone (cancel-first), the
        // words say GONE and the mount hears the replacement's own `Denied` under its id.
        let denial = denied.filter(|_| end.old_stands());
        let error = typed.map(|refusal| refusal.error_code());
        self.refuse_modify_as(a.engine_index, on, (words, error), now, denial);
    }
}

/// The cancel-then-new's note of `root`, naming the price a modify of the replacement's kind moves
/// (`vike_model::modified_price_is_trigger`): a limit's price; a stop-limit's or a take-profit's LIMIT, with
/// the trigger it keeps beside it; every other kind's trigger. `order ls` shows the limit price column and
/// never a trigger, so the line carries the trigger wherever there is one; `mode` is what the venue does.
///
/// How often: once per cancel-then-new modify begun.
fn replacement_note(
    root: OrderClientId,
    body: &OrderRequest,
    mode: vike_venues::venue_modify_mode::NoteVenuesModifyMode,
) -> NoteCoreOrder {
    let qty = body.qty;
    match body.order_type {
        vike_model::OrderType::Limit => NoteCoreOrder::ModifyBegunLimit {
            root,
            price: NoteCoreFigure::of(body.price),
            qty,
            mode,
        },
        vike_model::OrderType::StopLimit | vike_model::OrderType::TakeProfit => {
            NoteCoreOrder::ModifyBegunStopLimit {
                root,
                limit: NoteCoreFigure::of(body.price),
                trigger: NoteCoreFigure::of(body.trigger_price),
                qty,
                mode,
            }
        }
        _ => NoteCoreOrder::ModifyBegunTrigger {
            root,
            trigger: NoteCoreFigure::of(body.trigger_price),
            qty,
            mode,
        },
    }
}

#[cfg(test)]
#[path = "modify_tests.rs"]
mod replacement_tests;
