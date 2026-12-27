//! HOT: the dispatcher every intent lowered by text crosses (`apply_intent_routed`): a strategy's bracket, order
//! list, combo or exit verb, and its cancel or modify its number does not take, in a backtest as live. This file
//! holds the dispatcher and the small arms (`Cancel`, `CancelBatch`, `Modify`, `Confirm`, `Combo`,
//! `Exercise`, `Rebalance`); each large arm is a method of its own file — `hot/submit.rs` (`lower_submit`),
//! `cold/submit.rs` (`lower_submit_batch`, `lower_bracket`), `cold/order_list.rs` (`lower_order_list`),
//! `cold/combo.rs` (`lower_combo`), `cold/exit.rs` (`lower_mass_cancel`, `lower_flatten`, `lower_market_exit`) and
//! `cold/conditional.rs` (`arm_conditional`, `disarm_conditional`); the `Rebalance` arm's refusal:
//! `crates/vike-core/src/runtime/cold/routed.rs`. Every recursion — SubmitBatch to
//! Submit, Flatten to Submit, MarketExit to MassCancel and Flatten — re-enters through this
//! dispatcher.

use super::*;
use crate::runtime::apply::modify::OrderLocation;
use vike_model::events::CancelCause;

impl<C: ExecutionClient> CoreThread<C> {
    /// [`Self::apply_intent`], classifying every cancel it lowers (see [`OrderCancelIntent`]) and naming
    /// WHICH ENGINE the intent is lowered onto ([`EngineRoute`]).
    ///
    /// The classification rides ALONGSIDE the [`OrderIntent`] rather than inside it, deliberately:
    /// `OrderIntent` is JOURNALED (`Ingest::Command`) and crosses the tradehub wire, so widening
    /// `Cancel`/`CancelBatch`/`MassCancel` would change a persisted shape for a fact replay does
    /// not need — the venue's authoritative `OrderCanceled` is journaled as its own event and the
    /// cancel itself publishes nothing local, so a replay that re-derived the intent would change
    /// no `state_hash`. It is a LIVE routing hint, and it is stored nowhere.
    ///
    /// ⚠ **`route` rides alongside for the same reason and one more — and the trap it avoids is the
    /// COMPOSITE STRING, not the payload.** A STRATEGY's account is not a property of the ORDER:
    /// putting it there would mean an `OrderRequest::venue` carrying `"binance#ALT"`, which is the
    /// trap `vike_execution::route_key`'s module doc names — it would route correctly and then be read
    /// as an EXCHANGE by `vike_venues::capabilities_for`, `preflight_order_at` and every adapter that
    /// forwards the request, whereupon `preflight_order_at`'s unknown-venue affordance answers
    /// `Ok(())` and every capability check is skipped in silence. That is
    /// why `venue` is the canonical exchange id at this seam and nowhere decorated.
    ///
    /// **What it does not argue against is a TYPED SIBLING field**, which sidesteps the trap
    /// rather than walking into it. `vike_model::OrderRequest`'s `account` is an
    /// `Option<AccountLabel>` BESIDE `venue`, never inside it — the same split
    /// `vike_execution::Engine` already makes between `venue` and `route_key` — so no
    /// downstream reader can mistake it for an exchange: every capability lookup reads
    /// `venue` and resolves its row, and a misroute cannot be written here BECAUSE the field is typed.
    ///
    /// **So what routes an operator's order is the payload, and what routes a strategy's is still
    /// the caller.** The `Submit` arm resolves `req.account` to one engine before
    /// `CoreThread::ambiguous_accounts` is asked anything (see that resolution's own comment, and
    /// `CoreThread::route_for_payload_account`). **The strategy lane is untouched by
    /// construction**, twice over: it lowers through [`EngineRoute::Mount`], whose engine was
    /// resolved at assemble through `CoreHot::mount_engine`, and a route that already names a
    /// book on the payload's own exchange keeps it — and a strategy-minted request carries no
    /// account to consult in the first place.
    ///
    /// **A `Cancel` / `CancelBatch` it lowers is sent for a cause** (decision 0339): the place that answers the cancel
    /// names the order's end by it, and an order the core holds itself (a held leg, an emulated parent) is ended by
    /// the core with it. The two arms read it themselves, as the cancel by number does ([`Self::cancel_by_number`]):
    /// the rebalance law's own while it carries a `Cancel` act ([`Self::rebalance_cancel_cause`]), else `User`; no
    /// caller passes one. The arms that cancel for a reason of their own (`MassCancel`, `Flatten`, `MarketExit`) send
    /// `User`.
    ///
    /// How often: once per intent lowered by text, in a backtest and live: a strategy's that is no plain submission (a
    /// bracket, an order list, a combo, an exit verb, a cancel or a modify its number does not take), an operator's
    /// command, a replay's record, a safety sweep's verb, and each leg a verb re-enters it for; never for a submission
    /// the drain lowers itself.
    #[expect(
        clippy::too_many_lines,
        reason = "every intent's arm in one match, the cancel's and the modify's in line, not cut yet"
    )]
    pub(crate) fn apply_intent_routed(
        &mut self,
        intent: OrderIntent,
        now: i64,
        cancel_intent: OrderCancelIntent,
        route: EngineRoute,
    ) -> Vec<OrderClientId> {
        // A verb naming orders by their text alone, when two engines hold one of its ids (decision 0207's amendment
        // of 2026-11-28), is refused whole, nothing sent: each arm the table may answer for keeps its intent WHOLE to
        // ask it (`refuse_order_on_several_engines`, reading `OrderIntent::order_client_ids_named_by_text`), then
        // takes its payload (the arm's own pattern, so its `else` never runs; it returns rather than panics). Asked in
        // the arm, never ahead of the match, so no other verb's dispatch changes (F0); the walk of every verb
        // (`the_several_accounts_refusal_fires_for_exactly_the_verbs_its_table_names`) holds the arms to the table. A
        // verb bringing an id of the core's own id space that no order holds (the same amendment) is asked the same
        // way (`refuse_minted_space_ids`, reading `OrderIntent::order_client_ids_brought`;
        // `the_space_refusal_fires_for_exactly_the_verbs_its_table_names`): a submit inside `lower_submit`, where an
        // id the core mints is already told apart, so a minted order's hop asks nothing. A verb that opens on one book
        // naming no account, for a venue whose default account does not run (decision 0156), is asked the same way too
        // (`refuse_default_not_running`, reading `OrderIntent::account_address`;
        // `the_default_not_running_refusal_fires_for_exactly_the_verbs_its_table_names`), a submit inside `lower_submit`.
        match intent {
            OrderIntent::Submit(req) => self.lower_submit::<false, false>(req, now, route),
            intent @ OrderIntent::SubmitBatch(_) => {
                if self.refuse_minted_space_ids(&intent) {
                    self.pump_client();
                    return Vec::new();
                }
                let OrderIntent::SubmitBatch(reqs) = intent else { return Vec::new() };
                self.lower_submit_batch(reqs, now, cancel_intent, route)
            }
            intent @ OrderIntent::Cancel(_) => {
                if self.refuse_order_on_several_engines(&intent) {
                    self.pump_client();
                    return Vec::new();
                }
                let OrderIntent::Cancel(key) = intent else { return Vec::new() };
                // The cause it is sent for (the fn doc), under the one read of the rare word the arm already makes.
                // A REBALANCE's child cancelled by anyone but its law ends it (`rebalance.rs`): one read while none works.
                let mut cause = CancelCause::User;
                if self.rare & RARE_WORKS_ORDERS != 0 {
                    cause = self.rebalance_cancel_cause();
                    if !self.cold.rebalances.is_empty() {
                        self.note_rebalance_child_cancel(key);
                    }
                }
                // Where the order lies, found ONCE by its key (`CoreThread::order_location`: nothing is rendered or
                // parsed; an operator's cancel it reaches no live order for is said before it is applied,
                // `refusals/unheld.rs`'s `report_unheld_cancel`). A store of the core's own is cancelled there, with no
                // venue call: a HELD bracket exit, which a plain `cancel_order` would skip in silence, off `held_orders`
                // and the book (`cancel_held`), an order held for its release (`cancel_held_release`), an operator's
                // CORE-HELD stop by its arm (`cancel_armed`), an emulated parent with its child (`cancel_emulated`).
                // A venue place keeps the engine and the order the cancel acts on: the live one (after a cancel-then-new
                // modify the operator's id names the LOGICAL order, and reaches the live replacement), else the id
                // itself, which the engine answers by sending nothing.
                let at_venue = match self.order_location(key) {
                    OrderLocation::HeldOrder(leg) => {
                        self.cancel_held(leg, cause);
                        None
                    }
                    OrderLocation::HeldRelease(order) => {
                        self.cancel_held_release(order);
                        None
                    }
                    OrderLocation::EmulatedArm(arm) => {
                        self.cancel_armed(arm, now);
                        None
                    }
                    OrderLocation::EmulatedWorking(parent) => {
                        self.cancel_emulated(parent, cause);
                        None
                    }
                    OrderLocation::Live { engine, order } => Some((engine, order)),
                    OrderLocation::NotAdoptedYet { engine, .. }
                    | OrderLocation::HeldAsRow { engine, .. }
                    | OrderLocation::Ended { engine, .. }
                    | OrderLocation::Unknown { engine } => Some((engine, key)),
                };
                if let Some((engine_index, head)) = at_venue {
                    // A core-held stop that FIRED and waits for its close's verdict is named by its operator's id or
                    // its spent arm id: the cancel withdraws its re-arm (`withdraw_fired_stop`). The path below runs
                    // unchanged, so a replay core, which holds no fired stop, folds exactly what this one folds.
                    self.withdraw_fired_stop(key);
                    // A modify still in flight on the id, on the order it reaches or on its chain must not place anything
                    // after this (`withdraw_modifies`): one test of the rare word.
                    if self.modifies_open() {
                        self.withdraw_modifies(engine_index, key, head);
                    }
                    self.engine_mut(engine_index).cancel_order_with_intent(
                        head,
                        cancel_intent,
                        cause,
                    );
                }
                self.pump_client();
                Vec::new()
            }
            intent @ OrderIntent::CancelBatch(_) => {
                if self.refuse_order_on_several_engines(&intent) {
                    self.pump_client();
                    return Vec::new();
                }
                let OrderIntent::CancelBatch(keys) = intent else { return Vec::new() };
                // the cause every order of it is sent for, read as the single cancel reads it
                let mut cause = CancelCause::User;
                if self.rare & RARE_WORKS_ORDERS != 0 {
                    cause = self.rebalance_cancel_cause();
                    if !self.cold.rebalances.is_empty() {
                        for &c in &keys {
                            self.note_rebalance_child_cancel(c);
                        }
                    }
                }
                // Each id where it lies, in the batch's order, found ONCE by its key as the single cancel finds it
                // (`CoreThread::order_location`): a store of the core's own cancels it there, so a batch that mixes both
                // cancels every one instead of dropping the held ones on the floor; a venue place keeps the id, its engine
                // and the order it acts on (a member of a modify chain, its chain's live order).
                let at_venue: Vec<(OrderIdKey, usize, OrderIdKey)> = keys
                    .into_iter()
                    .filter_map(|c| match self.order_location(c) {
                        OrderLocation::HeldOrder(leg) => {
                            self.cancel_held(leg, cause);
                            None
                        }
                        OrderLocation::HeldRelease(order) => {
                            self.cancel_held_release(order);
                            None
                        }
                        OrderLocation::EmulatedArm(arm) => {
                            self.cancel_armed(arm, now);
                            None
                        }
                        OrderLocation::EmulatedWorking(parent) => {
                            self.cancel_emulated(parent, cause);
                            None
                        }
                        OrderLocation::Live { engine, order } => Some((c, engine, order)),
                        OrderLocation::NotAdoptedYet { engine, .. }
                        | OrderLocation::HeldAsRow { engine, .. }
                        | OrderLocation::Ended { engine, .. }
                        | OrderLocation::Unknown { engine } => Some((c, engine, c)),
                    })
                    .collect();
                // a fired core-held stop's re-arm is withdrawn as the single cancel withdraws it, and so is a modify in
                // flight on the id, on the order it reaches or on its chain
                for &(c, engine_index, head) in &at_venue {
                    self.withdraw_fired_stop(c);
                    if self.modifies_open() {
                        self.withdraw_modifies(engine_index, c, head);
                    }
                }
                // a head two of its members name is cancelled once
                let mut heads = at_venue;
                if heads.iter().any(|&(c, _, head)| head != c) {
                    let mut seen = std::collections::BTreeSet::new();
                    heads.retain(|&(_, _, head)| seen.insert(head));
                }
                if self.hot.extra_engines.is_empty() {
                    let keys: Vec<OrderIdKey> =
                        heads.into_iter().map(|(_, _, head)| head).collect();
                    self.hot.engine.cancel_order_batch_with_intent(&keys, cancel_intent, cause);
                } else {
                    let mut by_index: Vec<Vec<OrderIdKey>> =
                        vec![Vec::new(); self.hot.extra_engines.len() + 1];
                    for (_, engine_index, head) in heads {
                        by_index[engine_index].push(head);
                    }
                    for (i, group) in by_index.into_iter().enumerate() {
                        if group.is_empty() {
                            continue;
                        }
                        if i == 0 {
                            self.hot.engine.cancel_order_batch_with_intent(
                                &group,
                                cancel_intent,
                                cause,
                            );
                        } else {
                            self.hot.extra_engines[i - 1].1.cancel_order_batch_with_intent(
                                &group,
                                cancel_intent,
                                cause,
                            );
                        }
                    }
                }
                self.pump_client();
                Vec::new()
            }
            intent @ OrderIntent::Modify { .. } => {
                if self.refuse_order_on_several_engines(&intent) {
                    self.pump_client();
                    return Vec::new();
                }
                let OrderIntent::Modify {
                    order_client_id: key,
                    new_qty,
                    new_price,
                    new_trigger_price,
                } = intent
                else {
                    return Vec::new();
                };
                // every store below is asked by the order's key: nothing is rendered or parsed
                // An EMULATED parent is never modified (decision 0275): cancel it and send it again.
                if self.refuse_emulated_modify(key) {
                    self.pump_client();
                    return Vec::new();
                }
                // A rebalance's CHILD belongs to its law (the owner's ruling of 2026-11-30): an operator's modify of
                // one is refused, its terms kept (`rebalance.rs`; one read while none is worked).
                if self.rare & RARE_WORKS_ORDERS != 0
                    && !self.cold.rebalances.is_empty()
                    && self.refuse_rebalance_child_modify(key, now)
                {
                    self.pump_client();
                    return Vec::new();
                }
                // A HELD exit is modified IN PLACE on its stored request (it is not at the venue yet),
                // so the release later submits the updated terms. A live order takes the venue path.
                //
                // The in-place edit is judged by the trading status alone (door spec §9 item 2,
                // `held_exit_modify_refused`): refused, the exit keeps its terms. The rest of the RiskGate
                // judges the terms at RELEASE time — `drive_contingency_on_fill` releases through
                // `submit_resolved`, which calls `submit_order`, which gates: a held exit carries NO exposure
                // (it has never reached a venue), and judging its size against a context that will have
                // moved by the time it leaves would judge an order that does not exist yet. The LIVE branch
                // below is gated by the engine (`Engine::modify_order`).
                // by its number, asked only while a leg is held (a core that holds none asks no key)
                let held_leg = if self.rare & RARE_HELD_ORDERS == 0 {
                    None
                } else {
                    self.number_of_key(None, key).filter(|&l| self.cold.held_orders.contains_key(l))
                };
                if let Some(leg) = held_leg {
                    if !self.held_exit_modify_refused(leg, key, new_qty)
                        && let Some(held) = self.cold.held_orders.get_mut(leg)
                    {
                        if let Some(q) = new_qty {
                            held.qty = q;
                        }
                        // The price a modify names is the TRIGGER of a stop and the limit price of every
                        // other kind, and a stated trigger price moves a trigger kind's trigger
                        // (`vike_model::modified_prices`), exactly as the venue's `OrderModified` is
                        // folded.
                        let (price, trigger) = vike_model::modified_prices(
                            &held.order_type,
                            new_price,
                            new_trigger_price,
                        );
                        if let Some(p) = price {
                            held.price = Some(p);
                        }
                        if let Some(t) = trigger {
                            held.trigger_price = Some(t);
                        }
                        let exit = self.name_of_key(key);
                        self.say_contingency(NoteCoreContingency::HeldExitModified { exit });
                    }
                } else if !self.modify_held_release(key, new_qty, new_price, new_trigger_price) {
                    // The venue path: native, or cancel-then-new where the venue cannot change this
                    // kind of resting order in place (`apply/modify.rs`). The RiskGate judges either.
                    self.modify_resting(key, new_qty, new_price, new_trigger_price, now);
                }
                self.pump_client();
                Vec::new()
            }
            intent @ OrderIntent::Confirm(_) => {
                if self.refuse_order_on_several_engines(&intent) {
                    self.pump_client();
                    return Vec::new();
                }
                let OrderIntent::Confirm(key) = intent else { return Vec::new() };
                let engine_index = self.engine_of_order_key(key).unwrap_or(0);
                self.engine_mut(engine_index).confirm_order_of_key(key);
                self.pump_client();
                Vec::new()
            }
            OrderIntent::MassCancel { venue, symbol, account } => {
                self.lower_mass_cancel(venue, symbol, account, cancel_intent, route)
            }
            OrderIntent::Flatten { venue, symbol, account } => {
                self.lower_flatten(venue, symbol, account, now, cancel_intent, route)
            }
            OrderIntent::MarketExit { venue, account } => {
                self.lower_market_exit(venue, account, now, cancel_intent, route)
            }
            intent @ OrderIntent::Bracket(_) => {
                if self.refuse_default_not_running(&intent, route)
                    || self.refuse_minted_space_ids(&intent)
                {
                    self.pump_client();
                    return Vec::new();
                }
                let OrderIntent::Bracket(spec) = intent else { return Vec::new() };
                self.lower_bracket(*spec, now, route)
            }
            intent @ OrderIntent::ArmConditional(_) => {
                if self.refuse_default_not_running(&intent, route) {
                    self.pump_client();
                    return Vec::new();
                }
                let OrderIntent::ArmConditional(c) = intent else { return Vec::new() };
                self.arm_conditional(c, now, route)
            }
            OrderIntent::DisarmConditional { arm_id } => self.disarm_conditional(arm_id, now),
            // The combo lowering. The venue-capability decision is resolved HERE, at the
            // edge, off the static registry; `lower_combo` is then a pure function of it. That
            // split is deliberate — see the doc on `lower_combo`.
            intent @ OrderIntent::Combo(_) => {
                if self.refuse_default_not_running(&intent, route)
                    || self.refuse_minted_space_ids(&intent)
                {
                    self.pump_client();
                    return Vec::new();
                }
                let OrderIntent::Combo(spec) = intent else { return Vec::new() };
                // Caps row from the ROUTED engine, the twin of the Submit/Bracket arms and for the
                // same reason (`Self::capabilities_venue`): `spec.venue` is what `lower_combo` will route
                // the lowered legs by, and a routing key is not what `supports_combo` is a fact
                // about. An UNROUTED spec keeps its own venue's row, so the
                // fail-closed `UNSUPPORTED` fallback still applies to it.
                let supported = {
                    let routed = self.route_of_venue(route, spec.venue);
                    self.capabilities_venue(routed, spec.venue).row().supports_combo
                };
                self.lower_combo(*spec, now, supported, route)
            }
            intent @ OrderIntent::OrderList(_) => {
                if self.refuse_default_not_running(&intent, route)
                    || self.refuse_minted_space_ids(&intent)
                {
                    self.pump_client();
                    return Vec::new();
                }
                let OrderIntent::OrderList(spec) = intent else { return Vec::new() };
                self.lower_order_list(*spec, now, route)
            }
            // An option exercise is an instruction, not an order: nothing is minted or sent. Its one
            // account resolves first (`lower_bracket`'s account step: an unheld one is refused by
            // name), a venue of several accounts naming none is refused as ambiguous, and then every
            // venue refuses it in its own words (`vike_venues::venue_caps::exercise_refusal`, keyed by
            // the routed engine's exchange id), the spec's own words first.
            intent @ OrderIntent::Exercise(_) => {
                if self.refuse_default_not_running(&intent, route) {
                    self.pump_client();
                    return Vec::new();
                }
                let OrderIntent::Exercise(spec) = intent else { return Vec::new() };
                let route = match spec.account.as_ref() {
                    None => route,
                    Some(account) => {
                        match self.route_for_payload_account(route, spec.venue.word(), account) {
                            Some(resolved) => resolved,
                            None => {
                                self.refuse_unheld_account("exercise", spec.venue, account);
                                self.pump_client();
                                return Vec::new();
                            }
                        }
                    }
                };
                if let Some(candidates) = self.ambiguous_accounts(route, spec.venue) {
                    self.refuse_ambiguous("exercise", spec.venue, &candidates);
                } else {
                    let routed = self.route_of_venue(route, spec.venue);
                    let caps = self.capabilities_venue(routed, spec.venue);
                    // the spec's own refusal, then a STOPPED account's (`OrderIntent::on_stopped_account`, the owner's
                    // A10 of 2026-11-29), then the venue's
                    let (qty, symbol, venue) = (spec.qty, spec.symbol, caps.venue());
                    let stopped = routed.filter(|&i| self.is_retired(i));
                    let note = match (spec.validate(), stopped) {
                        (Err(refusal), _) => {
                            NoteCoreOrder::ExerciseRefused { qty, symbol, venue, refusal }
                        }
                        (Ok(()), Some(i)) => {
                            let refusal = self.stopped_account_refusal(i).1;
                            NoteCoreOrder::ExerciseAccountStopped { qty, symbol, venue, refusal }
                        }
                        (Ok(()), None) => match caps.exercise_refusal() {
                            Some(refusal) => {
                                NoteCoreOrder::ExerciseVenueRefused { qty, symbol, venue, refusal }
                            }
                            None => {
                                let refusal =
                                    vike_model::RefusalOrderExercise::NoRosterVenue { venue };
                                NoteCoreOrder::ExerciseRefused { qty, symbol, venue, refusal }
                            }
                        },
                    };
                    self.say_note(&note);
                }
                self.pump_client();
                Vec::new()
            }
            // A rebalance is a strategy's verb, worked by its mount's drain and the boundary (`rebalance.rs`; v1 builds
            // no door verb for one), so one reaching this dispatcher is refused in words, nothing sent: an operator's
            // command naming one. A replay core's re-applied `StrategySubmit` sends nothing either, and says nothing:
            // its `Command::Rebalance` steps are its book, and each child is a record of its own.
            OrderIntent::Rebalance(spec) => {
                self.refuse_commanded_rebalance(&spec);
                self.pump_client();
                Vec::new()
            }
        }
    }
}
