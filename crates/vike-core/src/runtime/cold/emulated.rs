//! The EMULATED orders (decision 0275): a `pegged` order or a limit with a visible size that the
//! venue does not hold, worked by the core through ONE plain limit at a time. The route is
//! `vike_venues::emulation_of` (native where the row wires it, emulated here, refused where no honest
//! emulation exists); the law is `vike_execution::emulated`'s, the one implementation the simulator runs too.
//!
//! * **Accept** (`lower_submit`, an operator's order and a strategy's alike). The parent is judged as
//!   any order (its account, the ambiguity gate, the mint and its `MintedSubmit`, a stopped account, a
//!   held release first) and preflighted as its CHILD would be (`vike_venues::emulated_child`), then the
//!   pre-trade gate judges it WHOLE (`Engine::judge_whole`: a per-order ceiling is never passed
//!   slice by slice). Then it is armed here instead of sent: it enters no engine registry and reaches no
//!   venue, its owner hears ONE `Accepted`, and one ring line says it is emulated.
//! * **Drive** (`run_loop`'s drain-loop boundary, never per message; one bool per pass while the core works
//!   no order, shared with the rebalances: `RARE_WORKS_ORDERS`; never on a replay core). The child events and fills heard since the last pass are
//!   fed to the law first, then one market hook: a chase reads the FRESH touch of its engine's price
//!   board (both sides under `PriceOnlyConfig::max_price_age`; a stale or missing touch holds the child
//!   where it is and the row says why), an iceberg any new market message. The law acts on a
//!   `LiveBroker` whose position is the PARENT's own filled size (never the account's), and its three
//!   buffers become [`vike_execution::EmulatedStep`]s sent through the core's own command door, so each
//!   is journaled write-ahead and a replay re-applies it with no law, no clock and no price.
//! * **Children** are plain limits with the parent's venue, symbol, account, lifetime and flags
//!   (`emulated_child`), minted as the parent's OWNER: a mount's through `lower_strategy_intent` (its
//!   labels, its ledger, its ownership line), an operator's on the parent's engine. A child takes its id from the
//!   LAW's own space (`OrderEmulation::ids`, decision 0313), never the mount's, and is filed under none of the
//!   mount's: its events and fills reach the law here under its id (the order-event and fill lanes ask
//!   [`CoreThread::emulated_hears_event`] / [`CoreThread::emulated_hears_fill`] first, one `is_empty`
//!   each; the law's verbs on it are matched by that id, `child_intents`), and its fills reach the owner under the
//!   PARENT's id.
//! * **The owner sees ONE order**: `Accepted` at arm, each child fill under the parent's id, and one terminal
//!   event at the end (`Filled`, or `Canceled` with its cause: `User` for a cancel, a mass-cancel or an unmount,
//!   `Node` when the law stopped it, its error the law's `OrderEmulationEnded`; no words, format 41),
//!   when the parent is registered on its engine as the order it ended as.
//! * **Cancel, modify, mass-cancel, unmount.** A cancel of the parent pulls its live child and ends it.
//!   A modify is refused in words (cancel it and send it again). A mass-cancel or market exit in scope
//!   ends it (its child is cancelled by that command). An unmount's cancel of its mount's orders names
//!   the parent too (`OrderFacts::mount`), so it ends the same way. A shutdown cancels nothing.
//! * **Restart: re-adopted, never cancelled.** The book rides every `Snapshot` (`Snapshot.emulated`, with each
//!   law's saved state). At assembly each law is rebuilt and awaits its child's confirmation with no
//!   deadline: the reconcile pass's synthetic `Accepted` adopts a resting child, its `RESTORE_GONE_REASON`
//!   cancel ends the parent by the node, and silence waits (decision 0192). A parent restored with
//!   no live child gives the slot up at its first hook, which places; ⚠ while its account owes its first reconcile
//!   pass it places nothing unless what it still fills closes the position (`parent_waits_first_pass`, decision 0246's
//!   amendment of 2026-12-20), its row saying so, and the first hook after the pass places. The one exception is a law whose
//!   saved state does not read (`vike_execution::emulated`'s contract): it places nothing more and pulls
//!   its child, so the parent ends once no child lives.
//!
//! **One entity.** `crate::emulator::OrderEmulationBook` holds these WORKING kinds beside the TRIGGER kinds of the
//! conditional books (`crate::emulator`).
//!
//! Nothing here is on the per-message fold.

use super::*;
use crate::emulator::{OrderEmulation, OrderEmulationChildReport};
use vike_execution::emulated::{DONE_EPS, OrderEmulationEnded, OrderEmulationLaw};
use vike_execution::{EmulatedEnd, EmulatedStep, EmulatedVerb};
use vike_model::events::CancelCause;
use vike_model::{Fill, OrderEvent, OrderEventKind, OrderType};
use vike_venues::OrderEmulationKind;

impl<C: ExecutionClient> CoreThread<C> {
    /// Arm `req` (minted, journaled, preflighted as its child on engine `engine_index`) on `route` instead of
    /// sending it; `lower_submit` asks `vike_venues::emulation_of` first. The pre-trade gate judges the
    /// WHOLE parent here, and a refusal refuses it whole. One `Accepted` reaches its owner.
    ///
    /// How often: once per accepted EMULATED order (a pegged order, or a visible size the venue does not hold,
    /// `lower_submit`'s emulated arm); never for any other order.
    pub(in crate::runtime) fn arm_emulated(
        &mut self,
        engine_index: usize,
        owner: EngineRoute,
        order: OrderCoreId,
        req: OrderRequest,
        route: OrderEmulationKind,
        now: i64,
    ) {
        let key = req.order_client_id;
        let order_client_id = self.name_of_key(key);
        let whole = OrderRequest {
            order_client_id: req.order_client_id,
            price: if route == OrderEmulationKind::Iceberg { req.price } else { None },
            ..vike_venues::emulated_child(&req)
        };
        if let Err(refusal) = self.engine_mut(engine_index).judge_whole(&whole, now) {
            // Denied, as the gate denies a plain order (decision 0305: one halt, one event kind), through the
            // engine's own veto path, so its owner hears a `Denied` and nothing is registered.
            let refusal =
                vike_risk::RefusalExecutionRisk::EmulatedParent { refusal: Box::new(refusal) };
            let verdict = vike_risk::RiskVerdict::denied(refusal);
            // Its ring line is the `OrderDenied` the outbox publishes (`note_event`), the refusal riding its twin.
            let mut outbox = EventBusOutbox::default();
            let slot = self.hot.orders.id_on_key(engine_index, key);
            self.engine_mut(engine_index).submit_judged_as(
                &req,
                verdict,
                true,
                slot,
                None,
                now,
                &mut outbox,
            );
            if self.rare & RARE_EXECUTION_REPORTS != 0 {
                self.report_submitted(engine_index, std::slice::from_ref(&req));
            }
            self.publish_and_drive_outbox(engine_index, outbox, now, std::slice::from_ref(&req));
            return;
        }
        let mount_id = match owner {
            EngineRoute::Mount(m) => self.hot.mount_ids.get(m),
            _ => None,
        };
        let (venue, symbol) = (self.engine(engine_index).venue, req.symbol);
        if self.keeps_recent() {
            self.say_emulated(match route {
                OrderEmulationKind::Chase => {
                    NoteCoreEmulated::ArmedChase { order: order_client_id, venue }
                }
                OrderEmulationKind::Iceberg => {
                    NoteCoreEmulated::ArmedIceberg { order: order_client_id, venue }
                }
            });
        }
        let route_key = self.account_key(engine_index);
        let law = OrderEmulationLaw::of(&req, route, i64::MAX);
        let parent = OrderEmulation {
            route_key,
            mount_id,
            request: req,
            law: Some(law),
            child: None,
            child_id: None,
            ids: vike_model::OrderStrategyIds::default(),
            children: Vec::new(),
            filled: 0.0,
            average_price: 0.0,
            child_qty: 0.0,
            child_filled: 0.0,
            heard: Vec::new(),
            seen_ms: i64::MIN,
            waiting: None,
            waiting_says: None,
            unconfirmed: false,
            state_refused: false,
        };
        self.cold.emulated.with(&mut self.rare, |e| e.working.insert(order, parent));
        // the boundary drives it from here (`RARE_WORKS_ORDERS`)
        self.rare |= RARE_WORKS_ORDERS;
        // A mount-less engine collects no order events until it is told to: the law hears its child's.
        let engine = self.engine_mut(engine_index);
        engine.collect_applied_fills = true;
        engine.order_events.push(vike_execution::execution_engine::OrderEventOut {
            order_core_id: None,
            key: vike_model::InstrumentKey::new(engine.venue, &symbol),
            // the parent's id is stamped at delivery, off its facts
            order_client_id: key,
            event: OrderEvent {
                order_strategy_id: None,
                rebalance_strategy_id: None,
                kind: OrderEventKind::Accepted,
            },
        });
        self.hot.dirty = true;
    }

    /// The number of THE working emulated parent named `order_client_id`, for a test that knows the name: the core asks
    /// by key ([`Self::emulated_parent_of_key`]).
    ///
    /// How often: white-box tests only; no build of the core calls it.
    #[cfg(test)]
    pub(crate) fn emulated_parent_named(
        &self,
        order_client_id: &OrderClientId,
    ) -> Option<OrderCoreId> {
        if self.rare & RARE_EMULATED_WORKING == 0 {
            return None;
        }
        self.number_of_name(None, order_client_id)
            .filter(|&n| self.cold.emulated.working.contains_key(n))
    }

    /// The number of THE working emulated parent keyed `key` (a cancel's, a modify's): asked only while one is worked.
    ///
    /// How often: once per order lookup by key on the cancel, modify, drain, policy and restore paths that ask it; one
    /// bit test (`RARE_EMULATED_WORKING`) while no emulated parent is worked.
    pub(crate) fn emulated_parent_of_key(&self, key: OrderIdKey) -> Option<OrderCoreId> {
        if self.rare & RARE_EMULATED_WORKING == 0 {
            return None;
        }
        self.number_of_key(None, key).filter(|&n| self.cold.emulated.working.contains_key(n))
    }

    /// Whether the order keyed `key` (a venue report's, a restored line's) is a working parent's child: asked only
    /// while a child is mapped.
    ///
    /// How often: once per restored order line or reconcile report the restore judges (a boot, a reconcile pass); one
    /// `is_empty` while no emulated child is mapped.
    pub(crate) fn emulated_child_of_key(&self, key: OrderIdKey) -> bool {
        !self.cold.emulated.child_of.is_empty()
            && self
                .number_of_key(None, key)
                .is_some_and(|n| self.cold.emulated.child_of.contains_key(n))
    }

    /// The boundary drive (`run_loop`, a live core only): every parent, in accepted order.
    ///
    /// How often: once per drain-loop boundary pass while an emulated parent is worked (`RARE_WORKS_ORDERS`,
    /// `RARE_EMULATED_WORKING`); never on a replay core.
    pub(crate) fn drive_emulated(&mut self, now: i64) {
        let parents: Vec<OrderCoreId> = self.cold.emulated.working.iter().map(|(n, _)| n).collect();
        for parent in parents {
            self.drive_parent(parent, now);
        }
    }

    /// How often: once per worked emulated parent per boundary pass that drives them (`drive_emulated`).
    fn drive_parent(&mut self, parent: OrderCoreId, now: i64) {
        // parked by a flatten's close still out (`cold/closes.rs`): worked again once it ends
        if !self.cold.takes.is_empty() && self.close_parked(parent) {
            return;
        }
        let Some(p) = self.cold.emulated.working.get(parent) else { return };
        let (route_key, mount_id) = (p.route_key, p.mount_id);
        let order_client_id = p.request.order_client_id;
        let Some(engine_index) = self.engine_index_for_route_key(route_key) else {
            let why = NoteCoreEmulatedWait::AccountDown { account: route_key };
            return self.say_waiting(parent, Some(why));
        };
        if let Some(mid) = mount_id
            && self.hot.mount_ids.live_slot(mid, &self.hot.mounts).is_none()
        {
            return self.say_waiting(parent, Some(NoteCoreEmulatedWait::NotMounted { mount: mid }));
        }
        // The restart window: a parent with no live child places none while its account owes its first pass.
        if self.rare & RARE_FIRST_PASS_OWED != 0
            && self.parent_waits_first_pass(parent, engine_index)
        {
            return self.say_waiting(parent, Some(NoteCoreEmulatedWait::HeldForFirstPass));
        }
        let Some(p) = self.cold.emulated.working.get(parent) else { return };
        let (venue, symbol, side) =
            (self.engine(engine_index).venue, p.request.symbol, p.request.side);
        let key = self.engine(engine_index).instrument(symbol);
        let route = p.law.as_ref().map_or(OrderEmulationKind::Iceberg, OrderEmulationLaw::route);
        let max_age =
            self.hot.config.price_only.as_ref().map_or(MAX_PRICE_AGE, |po| po.max_price_age);
        let max_age_ms = i64::try_from(max_age.as_millis()).unwrap_or(i64::MAX);
        let cell = self.engine(engine_index).price_board.cell(key).cloned();
        let fresh = |o: Option<(f64, i64)>| {
            o.filter(|(px, ts)| {
                px.is_finite() && *px > 0.0 && now.saturating_sub(*ts) <= max_age_ms
            })
        };
        // The market hook this pass hands the law, if any, and why the parent waits otherwise.
        let (hook, why) = match route {
            OrderEmulationKind::Chase => {
                let (bid, ask) =
                    cell.as_ref().map_or((None, None), |c| (fresh(c.bid), fresh(c.ask)));
                match (bid, ask) {
                    (Some((b, bt)), Some((a, at))) => {
                        let ts = bt.max(at);
                        ((ts > p.seen_ms).then(|| quote(ts, b, a, &symbol)), None)
                    }
                    _ => (None, Some(NoteCoreEmulatedWait::NoFreshTouch { symbol, venue })),
                }
            }
            OrderEmulationKind::Iceberg => {
                let ts = cell.as_ref().map_or(i64::MIN, |c| {
                    [c.mark, c.bid, c.ask, c.last_trade, c.bar_close]
                        .iter()
                        .filter_map(|o| o.map(|(_, t)| t))
                        .max()
                        .unwrap_or(i64::MIN)
                });
                ((ts > p.seen_ms).then(|| quote(ts, f64::NAN, f64::NAN, &symbol)), None)
            }
        };
        let why = if p.unconfirmed { p.waiting.clone() } else { why };
        if hook.is_none() && p.heard.is_empty() {
            return self.say_waiting(parent, why);
        }
        let p = self.cold.emulated.working_mut(parent).expect("looked up above");
        let heard = std::mem::take(&mut p.heard);
        let position = f64::from(side) * p.filled;
        if let Some(q) = &hook {
            p.seen_ms = q.timestamp;
        }
        let Some(mut law) = p.law.take() else { return };
        let ids = p.ids;
        let mut ctx = self.law_context(engine_index, symbol, position, now);
        // the law's own id space, never the mount's (decision 0313)
        ctx.ids = ids;
        for h in &heard {
            match h {
                OrderEmulationChildReport::Fill(f) => {
                    law.hooks().on_fill(&mut LiveBroker::new(&mut ctx), f)
                }
                OrderEmulationChildReport::Event(e) => {
                    law.hooks().on_order_event(&mut LiveBroker::new(&mut ctx), e)
                }
            }
        }
        if let Some(q) = &hook {
            law.hooks().on_tick_quote(&mut LiveBroker::new(&mut ctx), q);
        }
        let ended = law.ended();
        if let Some(p) = self.cold.emulated.working_mut(parent) {
            p.law = Some(law);
            p.ids = ctx.ids;
        }
        self.say_waiting(parent, why);
        let mut intents = self.child_intents(parent, ctx);
        // A law that places nothing more pulls its child; one restored from a state that did not read holds no id of
        // the live child, so the core pulls it for the law, on every pass until it is gone, as the law's cancel of a
        // restored child was sent before the ids.
        if let Some(p) = self.cold.emulated.working.get(parent)
            && p.state_refused
            && let Some(child) = p.child
            && !intents.iter().any(|(i, _)| matches!(i, OrderIntent::Cancel(_)))
        {
            intents.push((OrderIntent::Cancel(child), None));
        }
        for (intent, child_id) in intents {
            let step = EmulatedStep {
                parent: order_client_id,
                mount_id,
                verb: EmulatedVerb::Child(intent),
            };
            // the id the law's place returned, for the child the step places (`apply_emulated_step`)
            self.cold.emulated.with(&mut self.rare, |e| e.placing = child_id);
            let _ = self.handle(Ingest::Command(Command::Emulated(Box::new(step))));
            self.cold.emulated.with(&mut self.rare, |e| e.placing = None);
        }
        // The law placed nothing more and no child lives: the parent ends, once.
        if let Some(ended) = ended
            && let Some(p) = self.cold.emulated.working.get(parent)
            && p.child.is_none()
        {
            let end = if p.filled >= p.request.qty * (1.0 - DONE_EPS) {
                EmulatedEnd::Filled
            } else {
                end_by_law(&ended)
            };
            self.end_by_step(parent, mount_id, end);
        }
    }

    /// **Whether working parent `parent` on engine `engine_index` waits for its account's first reconcile pass**
    /// (decision 0246's amendment of 2026-12-20): it has no live child (a restored one with none would place at once,
    /// against a book no pass has adopted the venue's orders into), its account owes that pass, and what it still has
    /// to fill does not close the position ([`CoreThread::closes_in_wait`]). It places nothing and its row says why;
    /// after the pass its law runs, the child judged by the gate. Nothing is journaled, so a replay is the same.
    ///
    /// How often: once per pass of a worked parent while an account owes its first reconcile pass
    /// (`RARE_FIRST_PASS_OWED`): only after a restart.
    #[cold]
    #[inline(never)]
    fn parent_waits_first_pass(&self, parent: OrderCoreId, engine_index: usize) -> bool {
        let Some(p) = self.cold.emulated.working.get(parent) else { return false };
        let r = &p.request;
        let left = r.qty - p.filled;
        p.child.is_none()
            && self.first_pass_owed(engine_index)
            && !self.closes_in_wait(
                engine_index,
                r.symbol,
                (r.side, left, r.reduce_only),
                &r.order_client_id,
            )
    }

    /// End the parent numbered `parent` through a journaled step, pulling its live child first.
    ///
    /// How often: once per emulated parent its law ends.
    fn end_by_step(&mut self, parent: OrderCoreId, mount_id: Option<MountId>, end: EmulatedEnd) {
        let order_client_id = self.key_of_leg(parent);
        if let Some(child) = self.cold.emulated.working.get(parent).and_then(|p| p.child) {
            let step = EmulatedStep {
                parent: order_client_id,
                mount_id,
                verb: EmulatedVerb::Child(OrderIntent::Cancel(child)),
            };
            let _ = self.handle(Ingest::Command(Command::Emulated(Box::new(step))));
        }
        let step = EmulatedStep { parent: order_client_id, mount_id, verb: EmulatedVerb::End(end) };
        let _ = self.handle(Ingest::Command(Command::Emulated(Box::new(step))));
    }

    /// The law's buffered child verbs as intents on the parent's live child: submits first (each with the id the law's
    /// place returned), then the re-prices (the price alone: a modify's size is the order's total), then the cancels,
    /// as the strategy drain orders them. A modify or a cancel names its child by id, compared with the live child's
    /// (decision 0313: no text): one naming another (an older child the law let go) is dropped.
    ///
    /// How often: once per pass of a worked parent whose law heard a child report or a market hook.
    fn child_intents(
        &self,
        parent: OrderCoreId,
        ctx: LiveBrokerState,
    ) -> Vec<(OrderIntent, Option<vike_model::OrderStrategyId>)> {
        let Some(p) = self.cold.emulated.working.get(parent) else { return Vec::new() };
        let live = p.child.zip(p.child_id);
        let mut out = Vec::new();
        for s in ctx.submissions {
            let Some(price) = s.price else { continue };
            let mut child = vike_venues::emulated_child(&p.request);
            (child.side, child.qty, child.price) = (s.side, s.qty, Some(price));
            out.push((OrderIntent::Submit(Box::new(child)), s.id));
        }
        for m in ctx.modifications {
            if let (Some((child, id)), Some(price)) = (live, m.new_price)
                && m.order == id
            {
                let modify = OrderIntent::Modify {
                    order_client_id: child,
                    new_qty: None,
                    new_price: Some(price),
                    new_trigger_price: None,
                };
                out.push((modify, None));
            }
        }
        if let Some((child, id)) = live
            && ctx.cancels.contains(&id)
        {
            out.push((OrderIntent::Cancel(child), None));
        }
        out
    }

    /// The `LiveBroker` the law acts on: the PARENT's own filled size as its position, the engine's
    /// grid and minimums for the order's symbol, `now`. Its buffers are read back by
    /// [`Self::child_intents`]; nothing else of it is.
    ///
    /// How often: once per pass of a worked parent whose law heard a child report or a market hook.
    fn law_context(
        &self,
        engine_index: usize,
        symbol: vike_marketdata::Symbol,
        position: f64,
        now: i64,
    ) -> LiveBrokerState {
        let engine = self.engine(engine_index);
        // an emulated law reads no trading status (its parent's mount was told it), no history and no equity
        let mut ctx = LiveBrokerState::default();
        ctx.now = now;
        ctx.set_position(position, 0.0);
        // the venue's own unit, at no rate: the law judges a child against the venue's floor (`min_notional`), stated
        // in the symbol's quote currency, so the notional it reads its value for is in that currency too
        ctx.set_contract_value(engine.account.base_value_of_key(symbol));
        ctx.set_quote_rate(1.0);
        let [lot, tick, min_qty, min_notional] =
            crate::runtime::broker::slot::grid_limits(&engine.gate.limits, || symbol);
        ctx.set_grid(lot, tick, min_qty, min_notional);
        ctx
    }

    /// Set why the parent waits; a change is said once on the ring and republished.
    ///
    /// How often: once per pass of a worked parent (it sets why the parent waits; a change is said once).
    fn say_waiting(&mut self, parent: OrderCoreId, why: Option<NoteCoreEmulatedWait>) {
        let Some(p) = self.cold.emulated.working_mut(parent) else { return };
        if p.waiting == why {
            return;
        }
        p.waiting_says =
            why.as_ref().map(|w| Arc::new(vike_errors::KeptError::from(w.error_code())));
        p.waiting = why.clone();
        let order_client_id = p.request.order_client_id;
        self.hot.dirty = true;
        if let Some(wait) = why
            && self.keeps_recent()
        {
            let order = self.name_of_key(order_client_id);
            self.say_emulated(NoteCoreEmulated::Waits { order, wait });
        }
    }

    /// [`Command::Emulated`]'s arm, on a live core and a replay core alike: lower one child verb as the
    /// parent's owner's order (and link a placed child to its parent), or end the parent.
    ///
    /// How often: once per `Command::Emulated` step: each child verb or end a boundary pass sends through the command
    /// door, re-applied by a replay.
    pub(crate) fn apply_emulated_step(&mut self, step: EmulatedStep) {
        let now = self.core_clock();
        let EmulatedStep { parent: parent_key, mount_id, verb } = step;
        // the step names its parent by its key (the journal's record): its number found once here, its text only for a
        // note
        let Some(parent) = self.emulated_parent_of_key(parent_key) else {
            self.say_emulated(NoteCoreEmulated::StepUnknown {
                order: self.name_of_key(parent_key),
            });
            return;
        };
        let Some(p) = self.cold.emulated.working.get(parent) else { return };
        let route_key = p.route_key;
        match verb {
            EmulatedVerb::Child(mut intent) => {
                let placed = match &mut intent {
                    // a child is born at its placement, on the core's clock, not at its parent's birth (whose
                    // request it copies, `child_intents`): its `day` counts from here, as its registration does
                    OrderIntent::Submit(req) => {
                        req.timestamp = now;
                        Some(req.qty)
                    }
                    _ => None,
                };
                let mount = mount_id.and_then(|mid| self.hot.mount_ids.position(mid));
                let unspecified = vike_model::OrderCancelIntent::Unspecified;
                // the child's id and the number its lowering gave it, on its parent's engine
                let (order_client_ids, numbers) =
                    match (mount, self.engine_index_for_route_key(route_key)) {
                        (Some(m), _) => {
                            let ids = self.lower_strategy_intent(intent, now, m, unspecified, &[]);
                            (ids, self.hot.last_lowered.iter().flatten().copied().collect())
                        }
                        (None, Some(e)) => self.apply_intent_numbered(
                            intent,
                            now,
                            unspecified,
                            EngineRoute::Engine(e),
                        ),
                        (None, None) => {
                            self.say_emulated(NoteCoreEmulated::ChildNotSent {
                                order: self.name_of_key(parent_key),
                                account: route_key,
                            });
                            (Vec::new(), Vec::new())
                        }
                    };
                if let (Some(qty), Some(child), Some(&c)) =
                    (placed, order_client_ids.first(), numbers.first())
                {
                    if self.keeps_recent() {
                        self.say_emulated(NoteCoreEmulated::ChildPlaced {
                            order: self.name_of_key(parent_key),
                            child: child.clone(),
                        });
                    }
                    self.cold.emulated.with(&mut self.rare, |e| e.child_of.insert(c, parent));
                    let child = self.key_of_leg(c);
                    // the id the law's place returned for it (a live core's drive; a replay core holds no law)
                    let child_id = self.cold.emulated.placing;
                    if let Some(p) = self.cold.emulated.working_mut(parent) {
                        p.children.push(child);
                        p.child = Some(child);
                        p.child_id = child_id;
                        (p.child_qty, p.child_filled) = (qty, 0.0);
                    }
                }
            }
            EmulatedVerb::End(end) => self.end_emulated(parent, end, now),
        }
    }

    /// End `order_client_id`: it leaves the book, is registered on its engine as the order it ended as (so it is
    /// listed once more, finished), and its owner hears the one terminal event. Its children stay mapped,
    /// so their late events reach no owner as a stranger's.
    ///
    /// How often: once per emulated parent's end: filled, stopped by its law, cancelled, or ended by a mass-cancel,
    /// market exit or unmount in scope.
    fn end_emulated(&mut self, parent: OrderCoreId, end: EmulatedEnd, now: i64) {
        let Some(p) = self.cold.emulated.with(&mut self.rare, |e| e.working.shift_remove(parent))
        else {
            return;
        };
        let order = self.name_of_key(p.request.order_client_id);
        let Some(engine_index) = self.engine_index_for_route_key(p.route_key) else {
            self.say_emulated(NoteCoreEmulated::EndedNoEngine { order, account: p.route_key });
            return;
        };
        let (filled, qty) = (p.filled, p.request.qty);
        let (status, kind, said) = match &end {
            EmulatedEnd::Filled => (
                vike_model::OrderStatus::Filled,
                OrderEventKind::Filled,
                NoteCoreEmulated::Filled { order, filled, qty },
            ),
            // heard as it ended: its cause, and the law's error when the node ended it (SPEC_NO_TEXT §2, §3.4)
            EmulatedEnd::Canceled { cause, error } => (
                vike_model::OrderStatus::Canceled,
                OrderEventKind::Canceled { cause: *cause, error: *error },
                NoteCoreEmulated::Ended { order, cause: cause.word(), filled, qty },
            ),
        };
        let mut mo = vike_model::OrderRecord::new(p.request.clone());
        mo.status = status;
        mo.created_ms = Some(now);
        mo.filled_qty = p.filled;
        mo.average_fill_price = p.average_price;
        let engine = self.engine_mut(engine_index);
        engine.registry.insert(p.request.order_client_id, mo);
        engine.order_events.push(vike_execution::execution_engine::OrderEventOut {
            order_core_id: None,
            key: vike_model::InstrumentKey { venue: p.request.venue, symbol: p.request.symbol },
            // the parent's id is stamped at delivery, off its facts
            order_client_id: p.request.order_client_id,
            event: OrderEvent { order_strategy_id: None, rebalance_strategy_id: None, kind },
        });
        // An emulated parent enters a registry only at its end (decision 0275), so that is its one report.
        self.report_registered(engine_index, p.request.order_client_id);
        self.say_emulated(said);
        self.hot.dirty = true;
    }

    /// The Cancel arm's half: the working emulated parent numbered `parent` (the one `order_location` found) has its live
    /// child pulled and ends cancelled for `cause`, the cause its verb carries (decision 0339: the core states the end of
    /// an order it holds itself; the child's own end is heard by nobody, so its cancel is sent `User`). `false` iff no
    /// such parent works. Deterministic: a replay of the journaled cancel does the same (its cause `User`, which no
    /// hashed state keeps).
    ///
    /// How often: once per cancel that names a worked emulated parent.
    pub(crate) fn cancel_emulated(&mut self, parent: OrderCoreId, cause: CancelCause) -> bool {
        let Some(p) = self.cold.emulated.working.get(parent) else { return false };
        if let Some(child) = p.child {
            let engine_index = self.engine_of_order_key(child).unwrap_or(0);
            self.engine_mut(engine_index).cancel_order_with_intent(
                child,
                vike_model::OrderCancelIntent::Unspecified,
                CancelCause::User,
            );
        }
        let now = self.hot.engine.now_ms;
        self.end_emulated(parent, EmulatedEnd::Canceled { cause, error: None }, now);
        true
    }

    /// The Modify arm's half: an emulated parent is never modified (decision 0275), refused in the words
    /// the simulator refuses it in (`vike_execution::emulated::modify_refusal`). `false` iff the order keyed `key` is
    /// not one.
    ///
    /// How often: once per operator's modify at the modify arm; one bit test while no emulated parent is worked.
    pub(crate) fn refuse_emulated_modify(&mut self, key: OrderIdKey) -> bool {
        if self.emulated_parent_of_key(key).is_none() {
            return false;
        }
        // the refusal names the order: its text rendered for the note alone
        let why = vike_execution::emulated::modify_refusal(self.name_of_key(key).as_str());
        tracing::warn!(target: "vike_core::core", order_client_id = %self.key_shown(key), "{why}");
        self.say(why.id().word(), why.error_code());
        // the parent is in no registry, so no fold carries the refusal: told here (decision 0305)
        self.tell_modify_refused(
            key,
            OrderEventKind::ModifyRejected {
                error: vike_errors::NestedError::new(why.error_code()),
            },
        );
        true
    }

    /// A mass-cancel's or market exit's half: end every parent in its `(venue, symbol)` scope (`None` =
    /// any), narrowed to `engines` when the payload named an account, and to the parents `owner` minted for a mount's
    /// own mass-cancel. The command cancels the children.
    ///
    /// How often: once per mass-cancel or market exit; one bit test while no emulated parent is worked.
    pub(crate) fn clear_emulated(
        &mut self,
        venue: Option<vike_model::Venue>,
        symbol: Option<vike_marketdata::Symbol>,
        engines: Option<&[usize]>,
        owner: Option<usize>,
    ) {
        if self.rare & RARE_EMULATED_WORKING == 0 {
            return;
        }
        let doomed: Vec<OrderCoreId> = self
            .cold
            .emulated
            .working
            .iter()
            .filter(|(c, p)| {
                venue.is_none_or(|v| p.request.venue == v)
                    && symbol.is_none_or(|s| p.request.symbol == s)
                    && engines.is_none_or(|set| {
                        self.engine_index_for_route_key(p.route_key)
                            .is_some_and(|i| set.contains(&i))
                    })
                    && owner.is_none_or(|m| self.hot.orders.mount(*c) == Some(m))
            })
            .map(|(c, _)| c)
            .collect();
        let now = self.hot.engine.now_ms;
        for c in doomed {
            self.end_emulated(c, by_user(), now);
        }
    }

    /// The order-event lane's question: is `oe` a CHILD's? Then the book takes it (the live child is
    /// let go on a terminal one, and a live core hands it to the law at the next pass under the child's
    /// id in the law's space, an older child's under none) and no owner hears it. One map lookup, asked only while the
    /// book is not empty.
    ///
    /// How often: once per order event of a numbered order while an emulated parent is worked
    /// (`RARE_EMULATED_WORKING`).
    pub(crate) fn emulated_hears_event(
        &mut self,
        oe: &vike_execution::execution_engine::OrderEventOut,
        order: Option<OrderCoreId>,
    ) -> bool {
        // the child by its number, as its delivery found it
        let Some(child) = order else { return false };
        let Some(&parent) = self.cold.emulated.child_of.get(child) else {
            return false;
        };
        // its key, as the book holds a child's
        let key = oe.order_client_id;
        let terminal = oe.event.kind.is_terminal();
        if terminal {
            self.cold.emulated.with(&mut self.rare, |e| e.child_of.shift_remove(child));
        }
        let live = !self.hot.config.replay_core;
        if let Some(p) = self.cold.emulated.working_mut(parent) {
            // its id as the law knows it: the live child's, read before a terminal lets it go
            let child_id = p.child_id.filter(|_| p.child == Some(key));
            if terminal {
                p.children.retain(|&c| c != key);
                if p.child == Some(key) {
                    p.child = None;
                    p.child_id = None;
                }
            }
            if p.unconfirmed {
                p.unconfirmed = false;
                p.waiting = None;
                p.waiting_says = None;
            }
            if live {
                p.heard.push(OrderEmulationChildReport::Event(OrderEvent {
                    order_strategy_id: child_id,
                    rebalance_strategy_id: None,
                    ..oe.event
                }));
            }
            self.hot.dirty = true;
        }
        true
    }

    /// The fill lane's question: is `f` a CHILD's? Then it counts toward its parent (and, when it
    /// completed the child, lets the child go), a live core hands it to the law at the next pass under the child's id
    /// in the law's space, and the answer is the parent's number, whose id the owner hears the fill under. The
    /// child is complete
    /// when the registry says so (`completed`) OR when the fills the book counted reach the size it was
    /// placed with: a whole fill arrives as the account's fill and the lifecycle's `OrderFilled`, and this
    /// lane may run between the two, so the book's own count decides it, alike on a replay. One map lookup,
    /// asked only while the book is not empty. `mode` is how the book made it (`AppliedFill::mode`).
    ///
    /// How often: once per fill while an emulated parent is worked (`RARE_EMULATED_WORKING`).
    pub(crate) fn emulated_hears_fill(
        &mut self,
        f: &vike_model::events::FillEvent,
        order: Option<OrderCoreId>,
        mode: vike_model::FillMode,
        completed: bool,
    ) -> Option<OrderCoreId> {
        // the child by its number, as its delivery found it
        let parent = *self.cold.emulated.child_of.get(order?)?;
        let key = f.order_client_id;
        let live_child =
            self.cold.emulated.working.get(parent).is_some_and(|p| p.child == Some(key));
        let completed = completed
            || (live_child
                && self.cold.emulated.working.get(parent).is_some_and(|p| {
                    p.child_filled + f.last_qty >= p.child_qty * (1.0 - DONE_EPS)
                }));
        let live = !self.hot.config.replay_core;
        let value = self
            .cold
            .emulated
            .working
            .get(parent)
            .and_then(|p| self.engine_index_for_route_key(p.route_key))
            .map(|i| self.engine(i).account.contract_value_of_key(f.symbol))
            .unwrap_or_default();
        if let Some(p) = self.cold.emulated.working_mut(parent) {
            p.average_price =
                value.average_price(p.filled, p.average_price, f.last_qty, f.last_price);
            p.filled += f.last_qty;
            if live_child {
                p.child_filled += f.last_qty;
            }
            // its id as the law knows it: the live child's, read before its completion lets it go
            let child_id = p.child_id.filter(|_| live_child);
            // The child stays MAPPED until its terminal lifecycle event (`emulated_hears_event`), so that
            // event, which may follow this fill, reaches no owner as a stranger's.
            if completed && p.child == Some(key) {
                p.child = None;
                p.child_id = None;
            }
            if live {
                p.heard.push(OrderEmulationChildReport::Fill(Fill {
                    side: f.side,
                    size: f.last_qty,
                    price: f.last_price,
                    commission: f.commission,
                    timestamp: f.timestamp,
                    is_maker: f.liquidity_side.is_maker(),
                    symbol: f.symbol,
                    mode,
                    order_strategy_id: child_id,
                    rebalance_strategy_id: None,
                }));
                if completed {
                    p.heard.push(OrderEmulationChildReport::Event(OrderEvent {
                        order_strategy_id: child_id,
                        rebalance_strategy_id: None,
                        kind: OrderEventKind::Filled,
                    }));
                }
            }
            self.hot.dirty = true;
        }
        Some(parent)
    }

    /// EVERY emulated order as a row of the one published list (`CoreSnapshot::emulated_orders`): the
    /// trigger kinds' arms, then the working parents. Called from `publish` only while the entity holds
    /// one (an arm row in `cond_engine` or a working parent). Ids, venues and symbols are `Copy`s of the core's typed
    /// names: nothing rendered (the snapshot carries the table a reader renders a key through).
    ///
    /// How often: once per snapshot publish while the emulation book holds an arm or a worked parent.
    pub(crate) fn emulated_views(&self) -> Vec<vike_execution::OrderEmulationView> {
        let mut out = Vec::new();
        for (key, book) in &self.cold.emulated.order_emulation_arms {
            for (id, arm) in book.iter() {
                let o = &arm.order;
                let route = self.cold.emulated.cond_engine.get(id);
                let route_key = route.map(|a| self.account_key(a.engine));
                let held = self.restored_hold(id);
                let hold = held.then_some(NoteCoreEmulatedWait::HeldForFirstPass);
                out.push(vike_execution::OrderEmulationView {
                    id,
                    venue: vike_model::Named::Known(key.venue),
                    account: route_key
                        .and_then(|k| label_on_venue(k, key.venue))
                        .filter(|l| !l.is_default()),
                    symbol: key.symbol,
                    side: o.side,
                    qty: o.size,
                    // The book holds no other kind (`OrderEmulationArm::of`).
                    kind: vike_execution::OrderEmulationViewKind::of_trigger(o.kind),
                    reduce_only: route.is_some_and(|a| a.reduce_only),
                    trigger: Some(arm.trigger_level()),
                    price: o.limit,
                    trail: o.trail,
                    peg: None,
                    display_quantity: None,
                    filled: 0.0,
                    average_price: 0.0,
                    child: None,
                    waiting_says: hold
                        .as_ref()
                        .map(|w| Arc::new(vike_errors::KeptError::from(w.error_code()))),
                    rearms: route.map_or(0, |a| a.rearms),
                    held,
                    order_client_id: route.and_then(|a| a.named),
                    // The mount whose strategy armed it, while it is live; `None` for the operator's arm and where no
                    // owner is named (`Self::names_owners`).
                    mount: route
                        .and_then(|a| a.mount)
                        .filter(|_| self.names_owners())
                        .and_then(|slot| self.hot.mount_ids.live_id(slot, &self.hot.mounts)),
                });
            }
        }
        for (id, p) in self.cold.emulated.working.iter() {
            let r = &p.request;
            let iceberg = r.order_type != OrderType::Pegged;
            // Its mount, as a mount's resting orders count it (`broker_drain.rs`'s `mount_resting_orders`): the parent's
            // own mount id, else its facts' minting mount; either while it is live.
            let mount = p
                .mount_id
                .filter(|&m| {
                    self.names_owners()
                        && self.hot.mount_ids.live_slot(m, &self.hot.mounts).is_some()
                })
                .or_else(|| self.order_live_mount(id));
            out.push(vike_execution::OrderEmulationView {
                id: r.order_client_id,
                venue: vike_model::Named::Known(r.venue),
                account: label_on_venue(p.route_key, r.venue).filter(|l| !l.is_default()),
                symbol: r.symbol,
                side: r.side,
                qty: r.qty,
                kind: Some(vike_execution::OrderEmulationViewKind::of_working(if iceberg {
                    OrderEmulationKind::Iceberg
                } else {
                    OrderEmulationKind::Chase
                })),
                reduce_only: r.reduce_only,
                trigger: None,
                price: if iceberg { r.price } else { None },
                trail: None,
                peg: if iceberg { None } else { r.peg },
                display_quantity: if iceberg { r.display_quantity } else { None },
                filled: p.filled,
                average_price: p.average_price,
                child: p.child,
                waiting_says: p.waiting_says.clone(),
                rearms: 0,
                held: false,
                order_client_id: None,
                mount,
            });
        }
        out
    }

    /// The book as the `Snapshot` carries it (`Snapshot.emulated`); empty, so no key, while it is empty.
    ///
    /// How often: once per `Snapshot` written (`write_snap`).
    pub(crate) fn emulated_snap(&self) -> Vec<vike_journal::JournalSnapshotOrderEmulation> {
        self.cold
            .emulated
            .working
            .values()
            .map(|p| vike_journal::JournalSnapshotOrderEmulation {
                route_key: p.route_key,
                mount_id: p.mount_id,
                request: p.request.clone(),
                // the children's keys: the journal writes each as its text's bytes
                child: p.child,
                child_id: p.child_id,
                children: p.children.clone(),
                filled: p.filled,
                average_price: p.average_price,
                child_qty: p.child_qty,
                child_filled: p.child_filled,
                law: p.law.as_ref().map_or(serde_json::Value::Null, OrderEmulationLaw::saved),
            })
            .collect()
    }

    /// Assembly: each restored parent's engine collects order events again, and the ring says what is
    /// worked again.
    ///
    /// How often: once per boot, at assembly.
    pub(in crate::runtime) fn rework_restored_emulated(&mut self) {
        if self.cold.emulated.restored.is_empty() {
            return;
        }
        self.hot.dirty = true;
        // each restored parent and its children numbered on the engine its route key names
        for p in self.cold.emulated.with(&mut self.rare, |e| std::mem::take(&mut e.restored)) {
            let engine = self.engine_index_for_route_key(p.route_key);
            let parent =
                self.intern_order_key(engine, p.request.order_client_id, &OrderClientId::default());
            // boot: a restored child takes its number by the key its snapshot row names it by
            for &c in &p.children {
                let child = self.intern_order_key(engine, c, &OrderClientId::default());
                self.cold.emulated.with(&mut self.rare, |e| e.child_of.insert(child, parent));
            }
            self.cold.emulated.with(&mut self.rare, |e| e.working.insert(parent, p));
        }
        let keys: Vec<(OrderClientId, AccountRef)> = self
            .cold
            .emulated
            .working
            .iter()
            .map(|(_, p)| (self.name_of_key(p.request.order_client_id), p.route_key))
            .collect();
        for &(_, key) in &keys {
            if let Some(i) = self.engine_index_for_route_key(key) {
                self.engine_mut(i).collect_applied_fills = true;
            }
        }
        if self.keeps_recent() {
            let orders = vike_errors::List::texts(keys.iter().map(|(c, _)| c.as_str()));
            self.say_emulated(NoteCoreEmulated::Restored { count: keys.len(), orders });
        }
    }
}

/// An end its USER asked for (a cancel of the parent, a mass-cancel or market exit in scope, an unmount's cancel):
/// `Canceled` with `CancelCause::User` and no error.
///
/// How often: once per emulated parent a mass-cancel, market exit or unmount in scope ends (`clear_emulated`).
fn by_user() -> EmulatedEnd {
    EmulatedEnd::Canceled { cause: CancelCause::User, error: None }
}

/// An end its LAW made short of filled, `ended` that law's end (a refusal or a stop, typed): `Canceled` with
/// `CancelCause::Node` and the end's own code its error (journal format 41), built here, once (the refusal-frame spec's
/// R8), off the pass that drives the parent.
///
/// How often: once per emulated parent its law ends short of filled (`drive_parent`).
#[cold]
#[inline(never)]
fn end_by_law(ended: &OrderEmulationEnded) -> EmulatedEnd {
    let error = vike_errors::NestedError::new(ended.error_code());
    EmulatedEnd::Canceled { cause: CancelCause::Node, error: Some(error) }
}

/// A market hook for the law: the touch (`NaN` sides for an iceberg, which reads none) at `ts`.
///
/// How often: once per market hook a worked parent's law hears: at most once per boundary pass per parent.
fn quote(ts: i64, bid: f64, ask: f64, symbol: &str) -> vike_marketdata::TickQuote {
    vike_marketdata::TickQuote {
        timestamp: ts,
        local_timestamp: 0,
        bid,
        ask,
        bid_size: 0.0,
        ask_size: 0.0,
        symbol: symbol.into(),
    }
}
