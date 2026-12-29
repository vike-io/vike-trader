//! COLD: **the core's judge of an OPERATOR's order by the per-owner closing law** (door spec §2a and §2b, «owner yes
//! 2026-12-22»; decision 0246's amendments of 2026-12-22). No backtest path reaches it: an operator's order enters by
//! `CoreThread::handle`'s `Command::Order` alone.
//!
//! [`CoreThread::operator_order_refused`] judges an order-bearing command at `CoreThread::handle`
//! ([`CoreThread::operator_order_judged`]), before `dispatch` stamps, journals or applies it, on a journaling core and a
//! journal-off one alike, by the ONE law in `crates/vike-risk/src/closing_only.rs`:
//! - at every status, `mount_holds_share`: an order on a mount's share that the operator's own share does not cover
//!   is refused (`RefusalOrderDenial::MountHoldsShare`, the mount named): the strategy is stopped first (one the
//!   core is closing for its unmount is refused `MountUnmounting` instead: its share is being sold already). A mount
//!   holds its share while it runs (LIVE) and while it WAITS for its slot after a restart (its strategy file still
//!   building, its account not running yet): a strategy's share is its own while it waits;
//! - while its account owes its first reconcile pass (`AwaitingFirstBalance`) or is held (`CoreCold::account_holds`,
//!   `ReduceOnly`), `closing_only_admits` on the owner's book ([`CoreThread::closing_book`]): only a covered close leaves,
//!   and the law sets or clears its `reduce_only` before the record, so a replay re-applies the flagged command.
//!
//! A refused command writes no command record, is not applied, and is said on the bus: an `OrderDenied` under each id
//! the operator holds (a minted refusal id where he holds none), a modify's `OrderModifyRejected` (the order still
//! rests). A replay core never judges (`CoreConfig::replay_core`): it re-applies what was journaled.
//!
//! The book is a LIVE read of the core's own stores: the registries, `held_orders`, `held_releases` and the emulated
//! parents working, each owned by its live minting mount, else the waiting mount whose restored order it is, else the
//! operator (a key of ours), else nobody (a foreign key).

use super::*;
use crate::runtime::refusals::RefusalCoreOrder;
use vike_model::accounts::account_keys::AccountLabel;
use vike_risk::closing_only::{
    ClosingAsk, ClosingBook, ClosingLeg, ClosingModify, ClosingOwner, ClosingRow, ClosingShares,
    ClosingVerdict, ClosingWas, closing_only_admits, fold_closing_book, mount_holds_share,
};

/// What the judge refuses a verb with: the denial and the error it is said by.
type ClosingRefusal = (vike_model::RefusalOrderDenial, vike_errors::ErrorCode);

impl<C: ExecutionClient> CoreThread<C> {
    /// **`handle`'s judge of a `Command::Order`** ([`Self::operator_order_refused`]), as one fold of `handle`'s
    /// ([`Self::fold_guarded`]): under its panic policy (a judge that panics refuses nothing, and the safe state it
    /// entered denies the order at its lowering), and with its deliveries, so a refusal is heard now and not with the
    /// next message's fold. `true` refused and said, the command ends at `handle`. The clock is NOT stamped for it: a
    /// refusal is said at the core's last stamp ([`Self::core_clock`]), since a reading taken here is one the journal's
    /// replay does not take (the determinism fence), and the judge reads no time.
    ///
    /// How often: once per `Command::Order` a core's `handle` takes (an operator's order, and a cancel or a modify the
    /// core hands itself for a close); never per bar or quote, never on the backtest path.
    #[cold]
    #[inline(never)]
    pub(crate) fn operator_order_judged(&mut self, intent: &mut OrderIntent) -> bool {
        let mut refused = false;
        self.fold_guarded(|core| refused = core.operator_order_refused(intent));
        refused
    }

    /// **Whether an operator's order-bearing command is refused** (this module's doc): `true` refused and said, nothing
    /// to apply; `false` admitted, `intent`'s legs leaving with the flag the law gave them. Its first test is the cheap
    /// one: a replay core, or a core with no closing-only account, no live mount and no restored ownership waiting for
    /// its mount (`RARE_PENDING_OWNERS`: a waiting mount's share rides such a row), judges nothing.
    ///
    /// Judged: `Submit`, `Modify`, `OrderList`, `Bracket`, `Combo`. Untouched: the cancels, `Confirm`, `Flatten` and
    /// `MarketExit` (the panic button), `Exercise`, `DisarmConditional`.
    /// shortcut: `SubmitBatch`, `ArmConditional` and `Rebalance` pass unjudged (no operator door sends one today); judge
    /// them leg by leg, by the position alone and as T9's intake when a door sends one.
    ///
    /// How often: once per operator's order, at `handle` ([`Self::operator_order_judged`]); never on the backtest path.
    #[cold]
    #[inline(never)]
    pub(crate) fn operator_order_refused(&mut self, intent: &mut OrderIntent) -> bool {
        if self.hot.config.replay_core
            || (self.rare & (RARE_FIRST_PASS_OWED | RARE_PENDING_OWNERS) == 0
                && self.cold.account_holds.is_empty()
                && self.hot.mounts.iter().all(Option::is_none))
        {
            return false;
        }
        match intent {
            OrderIntent::Submit(req) => self.operator_submit_refused(req),
            OrderIntent::Modify { order_client_id, new_qty, new_trigger_price, .. } => self
                .operator_modify_refused(*order_client_id, *new_qty, new_trigger_price.is_some()),
            OrderIntent::OrderList(list) => self.operator_list_refused(list),
            OrderIntent::Bracket(spec) => self.operator_bracket_refused(spec),
            OrderIntent::Combo(combo) => self.operator_combo_refused(combo),
            _ => false,
        }
    }

    /// The engine an operator's order on `venue` naming `account` lowers to, as `lower_submit` routes it by its
    /// payload (`submit_account_route`, then `route_of_venue`, engine 0 where none resolves); `None` when that engine
    /// is not of `venue` (the lowering refuses such an order itself).
    ///
    /// How often: once per operator's order judged ([`Self::operator_order_refused`]).
    fn operator_engine(
        &self,
        venue: vike_model::Venue,
        account: Option<&AccountLabel>,
    ) -> Option<usize> {
        let route = match account {
            None => EngineRoute::Payload,
            Some(label) => self.route_for_venue_account(EngineRoute::Payload, venue, label)?,
        };
        let engine_index = self.route_of_venue(route, venue).unwrap_or(0);
        (self.engine(engine_index).venue == venue).then_some(engine_index)
    }

    /// The closing-only law's denial on engine `engine_index`, `None` when its account is neither in its restart window
    /// (`AwaitingFirstBalance`, first) nor held (`ReduceOnly`).
    ///
    /// How often: once per operator's order judged.
    fn closing_only_denial(&self, engine_index: usize) -> Option<vike_model::RefusalOrderDenial> {
        if self.rare & RARE_FIRST_PASS_OWED != 0 && self.first_pass_owed(engine_index) {
            return Some(vike_model::RefusalOrderDenial::AwaitingFirstBalance);
        }
        self.cold
            .account_holds
            .contains_key(&engine_index)
            .then_some(vike_model::RefusalOrderDenial::ReduceOnly)
    }

    /// **The shares on `key`'s position on engine `engine_index`**: each LIVE mount's row there
    /// ([`Self::mount_open_rows`], the row whose key and account that engine holds), in mount order, then each WAITING
    /// mount's ([`Self::share_waiting_on`], by id text: a strategy's share is its own while it waits for its slot), and
    /// the operator's, the account's signed position less them all. The stop-keep law's measure: a parked share is
    /// never more ([`Self::share_clamp`]); a stopped strategy's row is not taken off, so it is the operator's.
    ///
    /// How often: once per operator's order judged and per park bound (`operator_share`).
    pub(crate) fn closing_shares(
        &self,
        engine_index: usize,
        key: vike_model::InstrumentKey,
    ) -> ClosingShares {
        let held = self.engine(engine_index).gate_position_size_of_key(key.symbol);
        let mut mounts = Vec::new();
        for i in 0..self.hot.mounts.len() {
            let Some(mount) = self.hot.mount_ids.live_id(i, &self.hot.mounts) else { continue };
            let share: f64 = self
                .mount_open_rows(i)
                .into_iter()
                .filter(|(k, account, _)| {
                    *k == key
                        && self.mount_row_engine(i, key.venue, account.as_ref()) == engine_index
                })
                .map(|(_, _, size)| size)
                .sum();
            if share != 0.0 {
                mounts.push((mount, share));
            }
        }
        mounts.extend(self.share_waiting_on(engine_index, key));
        let operator = held - mounts.iter().map(|(_, share)| share).sum::<f64>();
        ClosingShares { operator, mounts }
    }

    /// Who owns the order numbered `id` (keyed `key`): its live minting mount (an emulated child: its parent's), else
    /// the mount WAITING for its slot whose restored order it is ([`Self::share_waits`]: a strategy's order is its own
    /// while it waits, as its share is), else the operator for a key of ours (an unmounted strategy's order too), else
    /// nobody (door spec §2).
    ///
    /// How often: once per resting row of a book judged ([`Self::closing_book`]) and per operator's modify judged.
    fn closing_owner(&self, id: Option<OrderCoreId>, key: OrderIdKey) -> ClosingOwner {
        let slot = id.and_then(|id| {
            let parent =
                || self.cold.emulated.child_of.get(id).and_then(|&p| self.hot.orders.mount(p));
            self.hot.orders.mount(id).or_else(parent)
        });
        let live = slot.and_then(|slot| self.hot.mount_ids.live_id(slot, &self.hot.mounts));
        let waiting = || {
            let (entry, _) = self.cold.restored_orders.get(key)?;
            self.share_waits(entry.mount_id).then_some(entry.mount_id)
        };
        match live.or_else(waiting) {
            Some(mount) => ClosingOwner::Mount(mount),
            None if key.is_ours() => ClosingOwner::Operator,
            None => ClosingOwner::Unaccounted,
        }
    }

    /// **`ask.owner`'s book on `symbol` on engine `engine_index`** (door spec §2): every resting order there but
    /// `judging` as a row, folded by the ONE fold (`vike_risk::closing_only::fold_closing_book`).
    /// shortcut: no row names its OCO group, an in-flight cancel-first body or §5a's early cancel, so an OCO pair counts
    /// twice on the clip branch and a body at its original's size: the book refuses more, never admits more; fill them
    /// from the contingency book and `ModifyInFlight` when a close is refused that should not be.
    ///
    /// How often: once per operator's order judged on a closing-only account or a mounted share.
    pub(crate) fn closing_book(
        &self,
        engine_index: usize,
        symbol: vike_marketdata::Symbol,
        ask: ClosingAsk,
        judging: OrderIdKey,
    ) -> ClosingBook {
        let mut rows = Vec::new();
        let mut row = |request: &OrderRequest, qty: f64, child_left: f64, owner: ClosingOwner| {
            if request.symbol == symbol && request.order_client_id != judging {
                rows.push(ClosingRow {
                    side: request.side,
                    qty,
                    body: None,
                    child_left,
                    kind: request.order_type.clone(),
                    flagged: request.reduce_only,
                    owner,
                    oco: None,
                    early_cancel: false,
                });
            }
        };
        for (number, key, mo) in self.engine(engine_index).registry.live_numbered() {
            let id = number.or_else(|| self.hot.orders.id_on_key(engine_index, key));
            row(&mo.request, mo.request.qty - mo.filled_qty, 0.0, self.closing_owner(id, key));
        }
        for (id, request) in self.cold.held_orders.iter() {
            if self.hot.orders.get(id).and_then(|f| f.engine).unwrap_or(0) == engine_index {
                row(
                    request,
                    request.qty,
                    0.0,
                    self.closing_owner(Some(id), request.order_client_id),
                );
            }
        }
        for (id, held) in self.cold.held_releases.iter() {
            if self.engine_index_for_route_key(held.route_key) == Some(engine_index) {
                let key = held.request.order_client_id;
                row(&held.request, held.request.qty, 0.0, self.closing_owner(Some(id), key));
            }
        }
        for (id, parent) in self.cold.emulated.working.iter() {
            if self.engine_index_for_route_key(parent.route_key) != Some(engine_index) {
                continue;
            }
            let child_left = if parent.child.is_some() {
                (parent.child_qty - parent.child_filled).max(0.0)
            } else {
                0.0
            };
            let live_mount = parent
                .mount_id
                .filter(|&m| self.hot.mount_ids.live_slot(m, &self.hot.mounts).is_some());
            let owner = match live_mount {
                Some(mount) => ClosingOwner::Mount(mount),
                None => self.closing_owner(Some(id), parent.request.order_client_id),
            };
            row(&parent.request, parent.request.qty - parent.filled, child_left, owner);
        }
        fold_closing_book(&rows, ask)
    }

    /// **The law on one verb of `owner`'s on `symbol` on engine `engine_index`**: `mount_holds_share` for the
    /// operator's `now_legs` (the legs that act on the position as it stands: a list's roots, a bracket's entry), then,
    /// while the account is closing-only, `closing_only_admits` on the owner's book for every leg of `legs`. `None`
    /// admitted, the legs' flags as the law left them; `Some` the refusal. `judging` is the order a modify moves.
    ///
    /// How often: once per operator's order judged.
    fn judge_closing(
        &self,
        engine_index: usize,
        symbol: vike_marketdata::Symbol,
        (owner, judging): (ClosingOwner, OrderIdKey),
        legs: &mut [ClosingLeg],
        now_legs: usize,
    ) -> Option<ClosingRefusal> {
        let first = legs.first()?;
        let venue = self.engine(engine_index).venue;
        let key = vike_model::InstrumentKey { venue, symbol };
        let shares = self.closing_shares(engine_index, key);
        let denial = self.closing_only_denial(engine_index);
        if denial.is_none() && (owner != ClosingOwner::Operator || shares.mounts.is_empty()) {
            return None;
        }
        let engine = self.engine(engine_index);
        let share = match owner {
            ClosingOwner::Mount(m) => {
                shares.mounts.iter().find(|(id, _)| *id == m).map_or(0.0, |s| s.1)
            }
            ClosingOwner::Operator => shares.operator,
            ClosingOwner::Unaccounted => return None,
        };
        let ask = ClosingAsk {
            side: first.side,
            owner,
            share,
            net: engine.gate_position_size_of_key(symbol),
            venue,
            cash: engine.account.default_margin_mode_of_key(symbol) == vike_model::MarginMode::Cash,
        };
        let book = self.closing_book(engine_index, symbol, ask, judging);
        if owner == ClosingOwner::Operator
            && let Some(mount) = mount_holds_share(&legs[..now_legs], &shares, &book)
        {
            return Some(self.share_holder_refusal(mount, symbol));
        }
        denial
            .filter(|_| closing_only_admits(legs, &book) == ClosingVerdict::Refuse)
            .map(|denial| (denial, denial.error_code()))
    }

    /// The refusal of an operator's order on the share mount `mount` holds of `symbol` (the ONE law's answer,
    /// `mount_holds_share`): a mount the core is closing for its unmount is said so (`MountUnmounting`: the core is
    /// selling that share already, the operator's stop-and-close), any other is stopped first (`MountHoldsShare`).
    ///
    /// How often: once per operator's order refused on a mount's share.
    #[cold]
    #[inline(never)]
    fn share_holder_refusal(
        &self,
        mount: vike_model::MountId,
        symbol: vike_marketdata::Symbol,
    ) -> ClosingRefusal {
        let slot = self.hot.mount_ids.live_slot(mount, &self.hot.mounts);
        if slot.is_some_and(|i| self.unmount_closing(i)) {
            let refusal = RefusalCoreOrder::MountUnmounting { mount };
            return (vike_model::RefusalOrderDenial::MountUnmounting, refusal.error_code());
        }
        let refusal = RefusalCoreOrder::MountHoldsShare { mount, symbol };
        (vike_model::RefusalOrderDenial::MountHoldsShare, refusal.error_code())
    }

    /// The leg the law judges of an order as sent.
    ///
    /// How often: once per leg of an operator's order judged.
    fn closing_leg(
        side: i32,
        qty: f64,
        reduce_only: bool,
        kind: &vike_model::OrderType,
    ) -> ClosingLeg {
        ClosingLeg {
            side,
            qty,
            reduce_only,
            kind: kind.clone(),
            ahead: 0.0,
            was: None,
            arm: false,
            oco: None,
        }
    }

    /// An operator's submit ([`Self::operator_order_refused`]): judged as one leg, its flag the law's on admission (a
    /// flag the law clears is said, `NoteCoreOrder::ReduceOnlyNotSet`); refused, one `OrderDenied` under its id.
    /// shortcut: a submit the core will hold as an arm or work as an emulated order is judged as a plain one (counted,
    /// flaggable): it refuses more, never admits more; judge it as an arm by the share alone when one is refused.
    ///
    /// How often: once per operator's submit judged.
    fn operator_submit_refused(&mut self, req: &mut OrderRequest) -> bool {
        let Some(engine_index) = self.operator_engine(req.venue, req.account.as_ref()) else {
            return false;
        };
        let mut legs = [Self::closing_leg(req.side, req.qty, req.reduce_only, &req.order_type)];
        let owner = (ClosingOwner::Operator, OrderIdKey::EMPTY);
        if let Some(refusal) = self.judge_closing(engine_index, req.symbol, owner, &mut legs, 1) {
            self.deny_operator_order(engine_index, &[req.order_client_id], Some(&*req), refusal);
            return true;
        }
        self.leave_flagged(req, legs[0].reduce_only);
        false
    }

    /// `req` leaves with the flag `flagged` the law gave it; a flag it cleared is said (door spec §1 step 8).
    ///
    /// How often: once per leg of an operator's order the law admitted.
    fn leave_flagged(&mut self, req: &mut OrderRequest, flagged: bool) {
        if req.reduce_only && !flagged {
            let order = self.name_of_key(req.order_client_id);
            self.say_note(&NoteCoreOrder::ReduceOnlyNotSet {
                order,
                venue: req.venue,
                symbol: req.symbol,
            });
        }
        req.reduce_only = flagged;
    }

    /// An operator's modify of the order keyed `key` ([`Self::operator_order_refused`]): the registry's live order it
    /// reaches, judged at the size it would execute (`vike_risk::modify_executes`) against the book of the order's
    /// owner (a mount's order by the closing law alone: stop-first is the operator's share's); refused, its
    /// `OrderModifyRejected` with the denial (heard `ModifyDenied`), the order resting on.
    /// shortcut: an order the core holds itself (a held exit, a held release, an emulated parent) is left to the
    /// apply's own judges (`held_modify_refused`), and a flag the law would set on a cancel-first body is not carried
    /// (a modify names none): the body leaves as its original was; the drain's body judge at `SubmitNew` is when it is.
    ///
    /// How often: once per operator's modify judged.
    fn operator_modify_refused(
        &mut self,
        key: OrderIdKey,
        new_qty: Option<f64>,
        moves_trigger: bool,
    ) -> bool {
        let (engine_index, head) = self.order_to_act_on(key);
        let engine = self.engine(engine_index);
        let Some(mo) = engine.registry.get(&head).filter(|mo| mo.status.is_live()) else {
            return false;
        };
        let (Some(mode), _) = self.modify_mode_at(engine_index, head, moves_trigger) else {
            return false;
        };
        // sized as the apply sends it (`modify_resting`): every mode but cancel-then-new goes the engine's native
        // path, the table's `Refused` included (its client answers it; a refused trigger move is refused there)
        use vike_venues::venue_modify_mode::ModifyMode;
        let mode = if mode == ModifyMode::CancelThenNew { mode } else { ModifyMode::Native };
        let semantics = engine
            .client
            .modify_semantics()
            .unwrap_or_else(|| vike_venues::modify_semantics(engine.venue));
        let request = &mo.request;
        let Some((_, executes)) =
            vike_risk::modify_executes(mode, semantics, request.qty, mo.filled_qty, new_qty)
        else {
            return false;
        };
        let how = match mode {
            ModifyMode::CancelThenNew => {
                match vike_execution::modify::ModifyPlacement::of(request) {
                    vike_execution::modify::ModifyPlacement::NewFirst => ClosingModify::NewFirst,
                    vike_execution::modify::ModifyPlacement::CancelFirst => ClosingModify::Body,
                }
            }
            _ => ClosingModify::Native,
        };
        let was =
            ClosingWas { left: request.qty - mo.filled_qty, reduce_only: request.reduce_only, how };
        let mut legs = [ClosingLeg {
            was: Some(was),
            ..Self::closing_leg(request.side, executes, request.reduce_only, &request.order_type)
        }];
        let symbol = request.symbol;
        let id = self.hot.orders.id_on_key(engine_index, head);
        let owner = (self.closing_owner(id, head), head);
        let Some((denial, error)) = self.judge_closing(engine_index, symbol, owner, &mut legs, 1)
        else {
            return false;
        };
        let words = format!("operator modify REFUSED by the closing law: {denial}");
        self.refuse_modify_as(
            engine_index,
            head,
            (words, Some(error)),
            self.core_clock(),
            Some(denial),
        );
        self.hot.dirty = true;
        true
    }

    /// An operator's order list ([`Self::operator_order_refused`]): every leg judged together, an OTO child behind its
    /// parents on its side (`ahead`), an OCO leg in its group; stop-first on its roots alone (a child acts on the
    /// position its parent makes). Refused, one `OrderDenied` per leg id it names.
    ///
    /// How often: once per operator's order list judged.
    fn operator_list_refused(&mut self, list: &mut vike_model::OrderList) -> bool {
        let Some(engine_index) = self.operator_engine(list.venue, list.account.as_ref()) else {
            return false;
        };
        // the roots first, so stop-first reads them as one prefix; `order` maps a judged leg back to its list leg
        let mut order: Vec<usize> =
            (0..list.legs.len()).filter(|&i| list.legs[i].parent.is_none()).collect();
        let roots = order.len();
        order.extend((0..list.legs.len()).filter(|&i| list.legs[i].parent.is_some()));
        let mut legs: Vec<ClosingLeg> = order
            .iter()
            .map(|&i| {
                let leg = &list.legs[i];
                let mut ahead = 0.0;
                let mut at = leg.parent;
                // bounded by the list's length: a malformed chain is the lowering's to refuse
                for _ in 0..list.legs.len() {
                    let Some(parent) = at.and_then(|p| list.legs.get(p)) else { break };
                    if parent.side == leg.side {
                        ahead += parent.qty;
                    }
                    at = parent.parent;
                }
                let oco = (leg.contingency == Some(vike_model::ContingencyType::Oco))
                    .then(|| leg.linked.iter().copied().fold(i, usize::min) as u32);
                ClosingLeg {
                    ahead,
                    oco,
                    ..Self::closing_leg(leg.side, leg.qty, leg.reduce_only, &leg.order_type)
                }
            })
            .collect();
        let owner = (ClosingOwner::Operator, OrderIdKey::EMPTY);
        if let Some(refusal) =
            self.judge_closing(engine_index, list.symbol, owner, &mut legs, roots)
        {
            let ids: Vec<OrderIdKey> = list.legs.iter().filter_map(|l| l.order_client_id).collect();
            self.deny_operator_order(engine_index, &ids, None, refusal);
            return true;
        }
        for (judged, &i) in legs.iter().zip(&order) {
            let leg = &mut list.legs[i];
            if leg.reduce_only && !judged.reduce_only {
                let order = self.name_of_key(leg.order_client_id.unwrap_or(OrderIdKey::EMPTY));
                let (venue, symbol) = (list.venue, list.symbol);
                self.say_note(&NoteCoreOrder::ReduceOnlyNotSet { order, venue, symbol });
            }
            leg.reduce_only = judged.reduce_only;
        }
        false
    }

    /// An operator's bracket ([`Self::operator_order_refused`]): its three legs as `vike_model::build_bracket` builds
    /// them (the exits an OCO group behind the entry); stop-first on the entry alone. A bracket's exits never close
    /// the position its entry stands on, so the closing-only law refuses every bracket, as the door did.
    /// shortcut: refused, it is denied under ONE minted refusal id, not the leg ids its stem would derive (the door
    /// acks a bracket with an empty id); derive them when an operator must match the denial to a stem he sent.
    ///
    /// How often: once per operator's bracket judged.
    fn operator_bracket_refused(&mut self, spec: &vike_model::OrderBracket) -> bool {
        let Some(engine_index) = self.operator_engine(spec.venue, spec.account.as_ref()) else {
            return false;
        };
        let empty = OrderIdKey::EMPTY;
        let mut legs: Vec<ClosingLeg> = vike_model::build_bracket(spec, empty, empty, empty)
            .iter()
            .enumerate()
            .map(|(at, r)| ClosingLeg {
                oco: (at > 0).then_some(0),
                ..Self::closing_leg(r.side, r.qty, r.reduce_only, &r.order_type)
            })
            .collect();
        let owner = (ClosingOwner::Operator, empty);
        let Some(refusal) = self.judge_closing(engine_index, spec.symbol, owner, &mut legs, 1)
        else {
            return false;
        };
        self.deny_operator_order(engine_index, &[], None, refusal);
        true
    }

    /// An operator's combo ([`Self::operator_order_refused`]): refused whole while its account is closing-only (a combo
    /// opens whatever its legs, `vike_model::OrderIntentKind::Combo`), under its id.
    /// shortcut: stop-first does not ask a combo (its legs are other instruments than a mount's own); ask it per leg
    /// when a mount trades a combo's leg.
    ///
    /// How often: once per operator's combo judged.
    fn operator_combo_refused(&mut self, combo: &vike_model::OrderCombo) -> bool {
        // a combo counts as OPENING whatever its legs do (the owner's A9 of 2026-11-29), the drain's rule too
        if !const { vike_model::OrderIntentKind::Combo.opens_whatever_its_legs() } {
            return false;
        }
        let Some(engine_index) = self.operator_engine(combo.venue, combo.account.as_ref()) else {
            return false;
        };
        let Some(denial) = self.closing_only_denial(engine_index) else { return false };
        let ids: Vec<OrderIdKey> = combo.order_client_id.into_iter().collect();
        self.deny_operator_order(engine_index, &ids, None, (denial, denial.error_code()));
        true
    }

    /// Say an operator's order refused on engine `engine_index`: one `OrderDenied` under each id of `ids` the sender
    /// named (an empty one left out), else ONE under a minted refusal id, with the denial and its error, each with the
    /// report every denial journals (an observation no replay applies); nothing applied, nothing sent.
    ///
    /// How often: once per operator's order the closing law refuses.
    fn deny_operator_order(
        &mut self,
        engine_index: usize,
        ids: &[OrderIdKey],
        request: Option<&OrderRequest>,
        (denial, error): ClosingRefusal,
    ) {
        let mut ids: Vec<OrderIdKey> = ids.iter().copied().filter(|k| !k.is_empty()).collect();
        if ids.is_empty() {
            ids.push(self.mint_refusal_id().1);
        }
        let now = self.core_clock();
        for key in ids {
            tracing::warn!(
                target: "vike_core::core",
                order_client_id = %self.key_shown(key),
                %denial,
                "operator order REFUSED by the closing law, nothing sent"
            );
            let denied = vike_model::events::OrderDenied {
                order_client_id: key,
                timestamp: now,
                denial: Some(denial),
                error: Some(vike_errors::NestedError::new(error)),
            };
            self.publish_synthesized(engine_index, Event::OrderDenied(denied), request);
        }
        self.hot.dirty = true;
    }
}
