//! The doors to a LIVE order: cancel (one, a batch, a mass cancel), modify (native, a trigger move,
//! the cancel-then-new plan) and the confirm prod. Each publishes nothing on success: the venue's
//! answer is what advances the FSM.

use vike_model::events::{CancelCause, Event};
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsRender};
use vike_model::{OrderCancelIntent, OrderRequest, RefusalOrderDenial};

use crate::bus::EventBusOutbox;

use super::{
    Engine, ExecutionClient, ModifyDenialSlot, ModifyPricesCase, RefusalExecutionOrder,
    UnansweredCommand, modify_prices_admitted, trigger_fired, warn_modify_denied,
};
use vike_risk::RefusalExecutionRisk;

#[cfg(doc)]
use vike_risk::RiskContext;
#[cfg(doc)]
use vike_risk::RiskGate;

#[cfg(debug_assertions)]
thread_local! {
    /// How many modifies this thread's engines made in place ([`modifies_in_place_on_this_thread`]).
    static MODIFIES_IN_PLACE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// **How many modifies this thread's engines made IN PLACE** (debug builds only): a history core's plain modify
/// (`Engine::modify_order_numbered_plain`). A test's proof of which modifies took it.
#[cfg(debug_assertions)]
pub fn modifies_in_place_on_this_thread() -> u64 {
    MODIFIES_IN_PLACE.with(std::cell::Cell::get)
}

impl<C: ExecutionClient> Engine<C> {
    /// The key of a registered order still worth acting on (cancel/confirm-send gate), what its client is sent — the
    /// ONE set definition is [`vike_model::OrderStatus::is_live`]; see its doc for why it is neither
    /// `!is_terminal()` (Liquidated) nor the FSM's `can_receive_cancel` allowed-from set.
    fn live_key(&self, key: OrderIdKey) -> Option<OrderIdKey> {
        self.live_at(key).map(|_| key)
    }

    /// [`Self::live_key`]'s registry position: where a cancel reads the core's number of the order.
    fn live_at(&self, key: OrderIdKey) -> Option<usize> {
        let at = self.registry.get_index_of(&key)?;
        self.registry.figures_at(at)?.status.is_live().then_some(at)
    }

    /// Cancel the live order keyed `order_client_id`. Idempotent: no-op if unknown or already
    /// terminal. Publishes NOTHING — the venue stream emits the authoritative OrderCanceled
    /// that advances the FSM (`on_event`).
    ///
    /// Returns whether the cancel was ISSUED to the client: `false` is the no-op above (the order is
    /// not in this registry, or is no longer live), which a caller that must not lose track of a
    /// resting order — the core's OCO drive — has to be able to tell from a cancel that went out.
    /// Every other caller ignores it.
    ///
    /// Says nothing about WHY, so the venue sees [`OrderCancelIntent::Unspecified`] — the flatten-safe
    /// value, never held back — and the cancel is sent for [`CancelCause::User`]. A caller that CAN classify uses
    /// [`Engine::cancel_order_with_intent`] instead.
    pub fn cancel_order(&mut self, order_client_id: OrderIdKey) -> bool {
        self.cancel_order_with_intent(
            order_client_id,
            OrderCancelIntent::Unspecified,
            CancelCause::User,
        )
    }

    /// [`Engine::cancel_order`] of the order keyed `order_client_id` (the core's verbs carry keys), saying WHY (see
    /// [`OrderCancelIntent`]). Same idempotence, same terminal guard, same fire-and-forget contract, same answer
    /// (`true` iff a cancel was issued) — the intent only travels; nothing in this engine reads it. Only the venue
    /// client may act on it, and only ever by holding back an [`OrderCancelIntent::Routine`] one.
    ///
    /// `cause` is WHY the cancel is sent, in the word its `OrderCanceled` should carry (decision 0339): it only
    /// travels too, beside the core's number of the order (read off its registry handle), to
    /// `ExecutionClient::cancel_numbered`. [`CancelCause::User`] is the plain cancel.
    #[tracing::instrument(level = "info", target = "vike_execution::oms", skip_all, fields(order_client_id = %self.registry.sessions().display(order_client_id), intent = ?intent))]
    pub fn cancel_order_with_intent(
        &mut self,
        order_client_id: OrderIdKey,
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> bool {
        let Some(at) = self.live_at(order_client_id) else { return false };
        let key = order_client_id;
        let order = self.registry.handle(at).and_then(|handle| handle.order_core_id);
        // A cancel leaves even when the journal could not record it (decision 0279's addendum of 2026-11-23).
        let _ = self.fence_send();
        if let Err(why) =
            self.client.cancel_numbered(key, self.registry.sessions(), order, intent, cause)
        {
            self.note_not_sent("cancel", &[key], why);
            return false;
        }
        self.note_unanswered(key, UnansweredCommand::Cancel, self.now_ms);
        true
    }

    /// [`Engine::cancel_order_with_intent`] of the order the core numbered `order`, found by the number (decision 0317,
    /// plan D's N2): its client is handed the number beside its name (`ExecutionClient::cancel_numbered`), so an
    /// in-process book takes it out and answers by the number. The same terminal guard, the same answer: `false` for a
    /// number this registry does not hold, or an order no longer live. `cause` travels as
    /// [`Engine::cancel_order_with_intent`]'s does.
    #[tracing::instrument(level = "info", target = "vike_execution::oms", skip_all, fields(order = ?order, intent = ?intent))]
    pub fn cancel_order_numbered(
        &mut self,
        order: crate::OrderCoreId,
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> bool {
        let Some(at) = self
            .registry
            .position_of(order)
            .filter(|_| self.registry.status_by_core_id(order).is_some_and(|s| s.is_live()))
        else {
            return false;
        };
        let Some(key) = self.registry.key_at(at) else {
            return false;
        };
        // A cancel leaves even when the journal could not record it (decision 0279's addendum of 2026-11-23).
        let _ = self.fence_send();
        if let Err(why) =
            self.client.cancel_numbered(key, self.registry.sessions(), Some(order), intent, cause)
        {
            self.note_not_sent("cancel", &[key], why);
            return false;
        }
        self.note_unanswered(key, UnansweredCommand::Cancel, self.now_ms);
        true
    }

    /// Cancel a batch of orders by their keys (RUST-NATIVE), saying WHY (see
    /// [`OrderCancelIntent`]; a caller that cannot classify passes [`OrderCancelIntent::Unspecified`], the
    /// flatten-safe value [`Engine::cancel_order`] sends). Live orders only (the terminal
    /// guard mirrors `cancel_order`); the venue side is ONE `client.cancel_batch_numbered` call, each order with the
    /// core's number of it and all of them for the one `cause` ([`Engine::cancel_order_with_intent`]'s).
    #[tracing::instrument(level = "info", target = "vike_execution::oms", skip_all, fields(n = order_client_ids.len(), intent = ?intent))]
    pub fn cancel_order_batch_with_intent(
        &mut self,
        order_client_ids: &[OrderIdKey],
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) {
        let mut numbers = Vec::new();
        let mut keys = Vec::new();
        for &key in order_client_ids {
            let Some(at) = self.live_at(key) else { continue };
            numbers.push(self.registry.handle(at).and_then(|handle| handle.order_core_id));
            keys.push(key);
        }
        if !keys.is_empty() {
            let _ = self.fence_send(); // a cancel leaves unrecorded too (`cancel_order_with_intent`)
            let sessions = self.registry.sessions();
            match self.client.cancel_batch_numbered(&keys, sessions, &numbers, intent, cause) {
                Ok(()) => self.note_unanswered_cancels(&keys),
                Err(why) => self.note_not_sent("cancel", &keys, why),
            }
        }
    }

    /// Cancel ALL live orders on this engine (pull-all-quotes) in one `client.cancel_batch`,
    /// saying WHY (see [`OrderCancelIntent`]). A strategy's own "pull my quotes" is NOT a declared
    /// risk-off action, so it passes the flatten-safe [`OrderCancelIntent::Unspecified`] rather than
    /// being labeled one; the emergency callers (market-exit, dead-man, safe state) pass
    /// [`OrderCancelIntent::RiskOff`].
    ///
    /// Each order goes with the core's number of it (`ExecutionClient::cancel_batch_numbered`), so an in-process book
    /// takes each out by its number; a venue is sent the names as one batch, as before. All of them for the one
    /// `cause` ([`Engine::cancel_order_with_intent`]'s).
    pub fn mass_cancel_with_intent(&mut self, intent: OrderCancelIntent, cause: CancelCause) {
        let mut numbers = Vec::new();
        let mut keys = Vec::new();
        for at in self.registry.live_positions() {
            let (Some(handle), Some(key)) = (self.registry.handle(at), self.registry.key_at(at))
            else {
                continue;
            };
            numbers.push(handle.order_core_id);
            keys.push(key);
        }
        if !keys.is_empty() {
            let _ = self.fence_send(); // a cancel leaves unrecorded too (`cancel_order_with_intent`)
            let sessions = self.registry.sessions();
            match self.client.cancel_batch_numbered(&keys, sessions, &numbers, intent, cause) {
                Ok(()) => self.note_unanswered_cancels(&keys),
                Err(why) => self.note_not_sent("cancel", &keys, why),
            }
        }
    }

    /// Modify a live order's qty/price by order-client-id (RUST-NATIVE). Legal only while the order
    /// rests at the venue (ACCEPTED/TRIGGERED/PARTIALLY_FILLED); a SUBMITTED or terminal order is a
    /// no-op. Publishes NOTHING on success — the venue stream emits the authoritative OrderModified
    /// that advances the FSM (`on_event`), mirroring cancel.
    ///
    /// ⚠ **A VENUE THAT CANNOT MODIFY REFUSES, NEVER SWALLOWS.** When the modify convention
    /// ([`ExecutionClient::modify_semantics`], else `vike_venues::modify_semantics`) is
    /// `ModifySemantics::Unsupported` this publishes a NON-TERMINAL [`Event::OrderModifyRejected`]
    /// ([`super::MODIFY_UNSUPPORTED_REASON`]) BEFORE the risk gate and sends nothing: the adapter's modify
    /// is `ExecutionClient::modify`'s default no-op, which used to leave the command accepted and
    /// the order untouched with no event at all.
    ///
    /// ⚠ **RISK-GATED.** A modify that RAISES qty (or price) is economically a bigger order, so the
    /// [`RiskGate`] judges the PROJECTED order (the resting request with `new_qty` / `new_price`
    /// folded in), never the delta — else a small in-cap order modified up walks past
    /// `max_notional_per_order`. A veto publishes a NON-TERMINAL [`Event::OrderModifyRejected`]
    /// (the order keeps its terms, as when a venue refuses a modify) and nothing reaches the venue.
    ///
    /// Two deliberate departures from the submit path:
    /// - **No throttle slot is consumed** ([`RiskGate::check_modify`]): the resting order paid one
    ///   at submit, and re-charging every modify would self-throttle a modify-heavy maker.
    /// - **The gate's ROUNDED request IS what goes on the wire.** The venue modify takes
    ///   `(original order, new_qty, new_price)`, and an ACCEPTED modify sends the values the gate
    ///   snapped to the tick/lot grid (`verdict.request`, as `submit_order` does), not the caller's
    ///   raw ones; a field the caller omitted stays omitted.
    ///
    /// ⚠ **WHETHER THE EXECUTED PART OF A PARTIALLY FILLED ORDER IS NETTED OUT IS A PER-VENUE
    /// FACT.** On an IN-PLACE modify venue the projected `qty` is the new TOTAL, executed lots
    /// included, while [`RiskContext::position_size`] already holds those lots, so not netting
    /// counts them twice and refuses economic no-ops (e.g. re-pricing a half-done exit under a
    /// halt). On a CANCEL-REPLACE venue a FRESH order of `new_qty` replaces the resting one, so the
    /// un-netted sum is CORRECT and netting would ADMIT what the gate should refuse.
    /// `ModifySemantics::already_in_position` is non-zero for exactly one variant, so a venue whose
    /// convention is not established keeps the conservative arithmetic.
    /// `crates/vike-risk/src/lib.rs`'s `still_executable` states which lanes consume it and the
    /// `filled_qty`-is-inside-`position_size` invariant it rests on.
    ///
    /// ⚠ **THE CLIENT IS ASKED FIRST; THE VENUE STRING ANSWERS ONLY WHEN IT DECLINES.**
    /// `vike_tradehub_core::make_engine` labels the engine with the REAL venue even when the mount fell
    /// back to `vike_paper::ExecutionClientPaper` (a `paper`-tier or inactive account, a bridge's
    /// `VenueAdapterExecutionOutcome::NotRunning`, a venue this build does not compile), and
    /// `vike_tradehub_core::build_paper_strategy_core_with` does the same, while the paper book implements a THIRD
    /// convention (its `modify` assigns the modify's quantity to the REMAINING size, so the whole
    /// `new_qty` is still coming).
    /// [`ExecutionClient::modify_semantics`] returns `None` for every venue adapter (defer to the
    /// table) and `Some(ModifySemantics::InPlaceRemaining)` for the paper exchange, which nets
    /// nothing. `crates/vike-paper/tests/paper_modify_is_not_the_venues_modify.rs` drives this mount
    /// end to end.
    pub fn modify_order(
        &mut self,
        order_client_id: OrderIdKey,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        self.modify_order_with_trigger(order_client_id, new_qty, new_price, None, now_ms, outbox);
    }

    /// [`Self::modify_order`] that may also move the order's TRIGGER: `new_trigger_price` beside
    /// `new_price`, landing where `vike_model::modified_prices` says. With `None` it is `modify_order`
    /// exactly. A stop's trigger rides the client's `new_price`, as it always has; a stop-limit's or a
    /// take-profit's goes to [`ExecutionClient::modify_trigger`], whose refusal is published as the
    /// non-terminal [`Event::OrderModifyRejected`]. A trigger price on an order with no trigger to move
    /// (a kind with none, or one whose trigger has fired) is refused in words
    /// ([`super::TRIGGER_MODIFY_NO_TRIGGER_REASON`]), never dropped.
    #[tracing::instrument(level = "info", target = "vike_execution::oms", skip_all, fields(order_client_id = %self.registry.sessions().display(order_client_id)))]
    pub fn modify_order_with_trigger(
        &mut self,
        order_client_id: OrderIdKey,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: Option<f64>,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        let terms = (new_qty, new_price, new_trigger_price);
        if let Some(at) = self.registry.get_index_of(&order_client_id) {
            self.modify_at(at, (order_client_id, None), terms, now_ms, outbox);
        }
    }

    /// [`Self::modify_order_with_trigger`] of the order the core numbered `order`, found by the number (decision 0317,
    /// plan D's N2): the same rules and refusals, its client handed the number beside its order
    /// (`ExecutionClient::modify_numbered`, `ExecutionClient::modify_trigger_numbered`), so an in-process book finds it
    /// and answers by the number. Nothing for a number this registry does not hold.
    #[tracing::instrument(level = "info", target = "vike_execution::oms", skip_all, fields(order = ?order))]
    pub fn modify_order_numbered(
        &mut self,
        order: crate::OrderCoreId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: Option<f64>,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        let Some(at) = self.registry.position_of(order) else { return };
        let Some(key) = self.registry.key_at(at) else { return };
        let terms = (new_qty, new_price, new_trigger_price);
        self.modify_at(at, (key, Some(order)), terms, now_ms, outbox);
    }

    /// **A history core's PLAIN modify** of the order it numbered `order` (`vike_core`'s `modify_by_number`, the plain
    /// order path's twin): [`Self::modify_order_numbered`]'s modify made IN PLACE, whether it went so. `false` changes
    /// nothing, and the caller then sends the modify by [`Self::modify_order_numbered`], which judges it as ever.
    ///
    /// Taken only for an order that modify would send through `ExecutionClient::modify_numbered` with no refusal of its
    /// own and no answer but the book's `OrderModified`, on an engine where every note that modify writes is one the
    /// fold of that answer takes back:
    /// - the client moves the order IN PLACE (`ModifySemantics::InPlaceRemaining`, the paper book: so no modify is
    ///   refused as `Unsupported`, none waits on a lifetime and the gate nets no executed lots) and does it here, owing
    ///   no event (`ExecutionClient::modify_numbered_in_place`);
    /// - the order is modifiable, a `Limit` or a `Stop` (one price, no adjustment, no combo leg) and the modify names no
    ///   trigger the client seam would carry ([`modify_prices_admitted`]'s answer for those two kinds, read off the kind:
    ///   it refuses neither, a stop's one price is its trigger, a limit takes none; a debug build asks the law itself);
    /// - no journal fence, no market-dependence record (a replay core's) and no modify price waiting
    ///   (`Self::modifies_pending`: that note's eviction of older ones is the full modify's);
    /// - neither spot cash rule can judge it (`Self::cash_oversell_denial`, `Self::cash_overbuy_reads_prices`): a modify
    ///   that raises a SELL, on any margin mode, or dears up an order the buy rule reads keeps the full modify;
    /// - the gate arms the grid alone and admits the order as modified (`vike_risk::RiskGate::modify_terms_on_grid`):
    ///   the terms sent are its grid terms, as [`Self::modify_order_numbered`]'s gate sends them.
    ///
    /// Then the order's record takes the terms the book's `OrderModified` would write (`OrderRegistry::modify_terms_at`,
    /// `vike_model::modified_prices`), and the notes that answer's fold settles are settled: its refusal and its
    /// unanswered modify forgotten. The modify's settle mark (`EngineCold::modify_marks`) is not written: only a live
    /// reconcile pass reads it (`Self::modify_settling`), and a history core runs none. The clock is `now_ms`, as
    /// the full modify's caller set it.
    ///
    /// How often: once per strategy modify a history core takes by its order's number; never live (a live core's
    /// registry frees nothing, and its caller asks only a history core's engine).
    pub fn modify_order_numbered_plain(
        &mut self,
        order: crate::OrderCoreId,
        (new_qty, new_price, new_trigger_price): (Option<f64>, Option<f64>, Option<f64>),
        now_ms: i64,
    ) -> bool {
        if self.record_market_dependent
            || self.send_fence.is_some()
            || !self.pending_modify_price.is_empty()
            || self.client.modify_semantics()
                != Some(vike_venues::ModifySemantics::InPlaceRemaining)
        {
            return false;
        }
        let Some(at) = self.registry.position_of(order) else { return false };
        let (Some(key), Some(mo)) = (self.registry.key_at(at), self.registry.figures_at(at)) else {
            return false;
        };
        let req = mo.request;
        if !mo.status.is_modifiable()
            || !matches!(req.order_type, vike_model::OrderType::Limit | vike_model::OrderType::Stop)
            || req.adjust.is_some()
            || !req.combo_legs.is_empty()
        {
            return false;
        }
        // `modify_prices_admitted` of a Limit or a Stop with no adjustment, moved in place, which refuses neither for
        // its kind: a stop's one price is its trigger (an explicit trigger wins), a limit takes no trigger
        let stop = matches!(req.order_type, vike_model::OrderType::Stop);
        let seam_price = if stop {
            new_trigger_price.or(new_price)
        } else if new_trigger_price.is_none() {
            new_price
        } else {
            return false;
        };
        #[cfg(debug_assertions)]
        {
            let case =
                ModifyPricesCase { fired: trigger_fired(mo.status, mo.filled_qty), in_place: true };
            let order = (&req.order_type, req.price, false);
            let law =
                modify_prices_admitted(order, case, (new_price, new_trigger_price), self.venue);
            let bits =
                |(p, t): (Option<f64>, Option<f64>)| (p.map(f64::to_bits), t.map(f64::to_bits));
            assert_eq!(
                law.ok().map(bits),
                Some(bits((seam_price, None))),
                "the plain modify's prices are the modify verb's law's"
            );
        }
        let new_price = seam_price;
        // `gate_modify`'s two spot cash rules, asked on the order as it rests (they read its side and its symbol). A
        // raised sell is left whatever its margin mode: a helper the submit gate's sell rule shared cost every sell
        // order one jump there (`early_denial`, measured 2026-12-29)
        let raised = new_qty.is_some_and(|q| q > req.qty);
        let dearer = new_price.is_some_and(|p| req.price.is_some_and(|old| p > old));
        if (raised || dearer) && ((raised && req.side < 0) || self.cash_overbuy_reads_prices(req)) {
            return false;
        }
        let projected = (new_qty.unwrap_or(req.qty), new_price.or(req.price), req.trigger_price);
        let stale = self.account.quote_leg(req.symbol, now_ms).1;
        let state = (self.trading_state, stale);
        let Some(terms) = self.gate.modify_terms_on_grid(req, projected, state) else {
            return false;
        };
        let (qty, price) = (new_qty.map(|_| terms.qty), new_price.and(terms.price));
        if !self.client.modify_numbered_in_place(req, order, qty, price) {
            return false;
        }
        let prices = vike_model::modified_prices(&req.order_type, price, None);
        self.now_ms = now_ms;
        self.registry.modify_terms_at(at, qty, prices);
        self.forget_rejection(key);
        self.forget_unanswered(&key, UnansweredCommand::Modify);
        #[cfg(debug_assertions)]
        MODIFIES_IN_PLACE.with(|made| made.set(made.get() + 1));
        true
    }

    /// [`Self::modify_order_with_trigger`]'s body for the order at registry position `at`, keyed `order_client_id`
    /// and numbered `number` (`None`: the client is asked by the key alone).
    fn modify_at(
        &mut self,
        at: usize,
        (order_client_id, number): (OrderIdKey, Option<crate::OrderCoreId>),
        (new_qty, new_price, new_trigger_price): (Option<f64>, Option<f64>, Option<f64>),
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        // Clone the resting request out (drops the borrow before &mut client); the venue modify
        // gets the full order context. `filled_qty` comes out in the same read (see this fn's doc).
        let (req, filled_qty, lifetime_unknown, fired) = match self.registry.figures_at(at) {
            Some(mo) if mo.status.is_modifiable() => (
                mo.request.clone(),
                mo.filled_qty,
                mo.lifetime_unknown,
                trigger_fired(mo.status, mo.filled_qty),
            ),
            _ => return, // unknown, not-yet-accepted, or terminal — nothing to modify
        };
        // The CLIENT is asked first; the venue string answers only when it declines (this fn's doc,
        // "THE CLIENT IS ASKED FIRST"). Hoisted ahead of the gate below because the same answer
        // decides two things: whether a modify can exist at all, and how the gate nets executed lots.
        let semantics = self
            .client
            .modify_semantics()
            .unwrap_or_else(|| vike_venues::modify_semantics(self.venue));
        // ⚠ A modify the venue CANNOT do must be REFUSED OUT LOUD. Every adapter without a native
        // modify takes `ExecutionClient::modify`'s default no-op, so before this check the command
        // was accepted at every door (control, GUI) and then nothing happened at the venue, with no
        // event: the resting order kept its terms and the operator could not tell a lost modify from
        // a done one. `Unsupported` is the table's word for "no modify leaves the process", pinned to
        // `venue_caps`'s `supports_modify` by `modify_semantics_agrees_with_venue_capabilities_supports_modify`;
        // `Unknown` (a venue whose modify convention is not established, an unrecognised venue string) is NOT refused,
        // because there the adapter may modify. A paper mount is never refused: the paper exchange
        // declares `InPlaceRemaining` through the client. NON-TERMINAL, like the risk veto below.
        if semantics == vike_venues::ModifySemantics::Unsupported {
            tracing::warn!(
                target: "vike_execution::oms",
                order_client_id = %self.registry.sessions().display(order_client_id),
                venue = %self.venue,
                "modify refused: the venue declares no order modify",
            );
            let refusal = RefusalExecutionOrder::ModifyUnsupported { venue: self.venue };
            outbox.publish(Event::OrderModifyRejected(vike_model::events::OrderModifyRejected {
                order_client_id: req.order_client_id,
                timestamp: now_ms,
                denial: None,
                error: Some(vike_errors::NestedError::new(refusal.error_code())),
            }));
            return;
        }
        // A paper book answers for itself (the client's row above) and sends no lifetime anywhere.
        if lifetime_unknown
            && self.client.modify_semantics().is_none()
            && vike_venues::venue_modify::modify_sends_lifetime(self.venue)
        {
            tracing::warn!(
                target: "vike_execution::oms",
                order_client_id = %self.registry.sessions().display(order_client_id),
                venue = %self.venue,
                "modify refused: nothing remembers this order's lifetime, and this modify would send one",
            );
            let refusal = RefusalExecutionOrder::ModifyLifetimeUnknown { venue: self.venue };
            outbox.publish(Event::OrderModifyRejected(vike_model::events::OrderModifyRejected {
                order_client_id: req.order_client_id,
                timestamp: now_ms,
                denial: None,
                error: Some(vike_errors::NestedError::new(refusal.error_code())),
            }));
            return;
        }
        let in_place = self.client.modify_semantics().is_some();
        let order = (&req.order_type, req.price, req.adjust.is_some());
        let prices = (new_price, new_trigger_price);
        let case = ModifyPricesCase { fired, in_place };
        let (new_price, new_trigger_price) =
            match modify_prices_admitted(order, case, prices, self.venue) {
                Ok(prices) => prices,
                Err(refusal) => {
                    outbox.publish(Event::OrderModifyRejected(
                        vike_model::events::OrderModifyRejected {
                            order_client_id: req.order_client_id,
                            timestamp: now_ms,
                            denial: None,
                            error: Some(vike_errors::NestedError::new(refusal.error_code())),
                        },
                    ));
                    return;
                }
            };
        let Some(snapped) = self.gate_modify(
            order_client_id,
            &req,
            filled_qty,
            semantics,
            new_qty,
            new_price,
            new_trigger_price,
            now_ms,
            outbox,
        ) else {
            return;
        };
        let (qty, price) = (new_qty.map(|_| snapped.qty), new_price.and(snapped.price));
        let trigger = new_trigger_price.and(snapped.trigger_price);
        // Both modify calls below leave the process: one wait covers either. A modify the journal could not record
        // is NOT SENT, whatever it changes: the order keeps its terms, and a cancel or a covered exit still gets out.
        if self.fence_send().is_err() {
            let refusal = RefusalExecutionOrder::ModifyJournalCannotWrite { venue: self.venue };
            outbox.publish(Event::OrderModifyRejected(vike_model::events::OrderModifyRejected {
                order_client_id: req.order_client_id,
                timestamp: now_ms,
                denial: None,
                error: Some(vike_errors::NestedError::new(refusal.error_code())),
            }));
            return;
        }
        if let Some(t) = trigger
            && let Err(why) = self.client.modify_trigger_numbered(
                &req,
                self.registry.sessions(),
                number,
                qty,
                price,
                t,
            )
        {
            let refusal = RefusalExecutionOrder::ModifyClientNotSent { venue: self.venue, why };
            outbox.publish(Event::OrderModifyRejected(vike_model::events::OrderModifyRejected {
                order_client_id: req.order_client_id,
                timestamp: now_ms,
                denial: None,
                error: Some(vike_errors::NestedError::new(refusal.error_code())),
            }));
            return;
        }
        // The price is on its way to the venue: remember it until the venue answers (the field's doc).
        if let Some(px) = price
            && !vike_model::modified_price_is_trigger(&req.order_type)
        {
            self.note_pending_modify(order_client_id, px, now_ms);
        }
        // A reconcile pass leaves this order's terms alone until the modify settles (the field's doc).
        self.note_modify(order_client_id, now_ms);
        self.note_unanswered(order_client_id, UnansweredCommand::Modify, now_ms);
        if trigger.is_none()
            && let Err(why) =
                self.client.modify_numbered(&req, self.registry.sessions(), number, qty, price)
        {
            // nothing left: the refusal's fold forgets the notes above, as a venue's would
            let refusal = RefusalExecutionOrder::ModifyClientNotSent { venue: self.venue, why };
            outbox.publish(Event::OrderModifyRejected(vike_model::events::OrderModifyRejected {
                order_client_id: req.order_client_id,
                timestamp: now_ms,
                denial: None,
                error: Some(vike_errors::NestedError::new(refusal.error_code())),
            }));
        }
    }

    /// The RiskGate's judgement of a modify, and the grid-snapped order it lets through: `None` after
    /// publishing the non-terminal [`Event::OrderModifyRejected`] veto. The ONE body shared by the
    /// native send ([`Self::modify_order`]) and the cancel-then-new replacement
    /// ([`Self::plan_replacement`]), so the two cannot judge one modify two ways. An omitted field
    /// keeps the resting value, as the venue does. `semantics` decides whether the executed lots of a
    /// partly filled order are netted out of the projection (the doc of `modify_order`).
    fn gate_modify(
        &mut self,
        order_client_id: OrderIdKey,
        req: &OrderRequest,
        filled_qty: f64,
        semantics: vike_venues::ModifySemantics,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: Option<f64>,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) -> Option<OrderRequest> {
        // The order AS MODIFIED — what the gate judges.
        let mut projected = req.clone();
        if let Some(q) = new_qty {
            projected.qty = q;
        }
        if let Some(p) = new_price {
            projected.price = Some(p);
        }
        if let Some(t) = new_trigger_price {
            projected.trigger_price = Some(t);
        }
        // The modify convention decides whether the executed lots are inside `projected.qty`
        // (in-place TOTAL: net them out) or not (cancel-replace / in-place REMAINING: net nothing).
        // The CLIENT is asked first — `self.venue` is only the label, and a paper mount carries the
        // real venue string (see `modify_order`'s doc); a client that declines falls to the venue table.
        let already_executed = semantics.already_in_position(filled_qty);
        // A spot (CASH) sell RAISED past what the account holds is refused as its submit would be
        // (`cash_oversell_denial`, which leaves this order's own quantity out of the sells already out, so only
        // the increase is judged): NON-TERMINAL, the order keeps its terms. A paper spot BUY that costs more
        // (its quantity or its limit raised) is judged as a new buy (`cash_overbuy_denial`, which leaves this
        // order's own cost out of the buys already out). A decrease and any other modify are not asked. Cold:
        // two compares unless the quantity or the price rises.
        let raised = new_qty.is_some_and(|q| q > req.qty);
        let dearer = new_price.is_some_and(|p| req.price.is_some_and(|old| p > old));
        if raised || dearer {
            let mut rest = projected.clone();
            rest.qty = projected.qty - already_executed;
            let why = (if raised { self.cash_oversell_denial(&rest) } else { None })
                .or_else(|| self.cash_overbuy_denial(&rest));
            if let Some(refusal) = why {
                if self.record_market_dependent {
                    self.note_market_dependent(&rest, true, false);
                }
                let denial = refusal.denial();
                // said or left for the caller exactly as the gate's denial below
                self.say_modify_denial(order_client_id, Some(denial), &refusal);
                self.publish_modify_risk(req, refusal, now_ms, outbox);
                return None;
            }
        }
        let rows = self.gate.limits.symbol_limits(projected.symbol);
        let ctx = self.risk_context(&projected, None, &rows, now_ms);
        let verdict = self.gate.check_modify(&projected, &ctx, already_executed);
        if self.record_market_dependent {
            self.note_market_dependent(&projected, raised || dearer, true);
        }
        if !verdict.ok {
            // Per-ORDER, fault-adjacent — off the measured hop, exactly like the submit veto; or left for the
            // caller to say ([`Self::modify_denial_for_caller`]).
            let denial = verdict.denial();
            // a refused verdict always carries its refusal (`RiskGate::check_modify`)
            let unstated = RefusalExecutionRisk::Plain { denial: RefusalOrderDenial::Unstated };
            let refusal = verdict.refusal.unwrap_or(unstated);
            self.say_modify_denial(order_client_id, denial, &refusal);
            self.publish_modify_risk(req, refusal, now_ms, outbox);
            return None;
        }
        // The venue is sent what the gate NORMALIZED (tick/lot grid), exactly as `submit_order` sends
        // `verdict.request`: forwarding the raw `new_*` put an off-grid price on the wire and into
        // the local order (binance/okx/deribit accepted 66714.545 on a 0.01 tick). An omitted field
        // stays omitted.
        Some(verdict.request.unwrap_or(projected))
    }

    /// A modify's pre-trade denial (`denial`, `refusal`) of `order_client_id`: said per order, or left in
    /// [`Self::modify_denial_for_caller`] when the caller armed it, typed (formatting nothing). Per refused modify,
    /// never per message.
    #[cold]
    #[inline(never)]
    fn say_modify_denial(
        &mut self,
        order_client_id: OrderIdKey,
        denial: Option<RefusalOrderDenial>,
        refusal: &RefusalExecutionRisk,
    ) {
        match &mut self.modify_denial_for_caller {
            ModifyDenialSlot::Unarmed => {
                warn_modify_denied(&self.registry.sessions().display(order_client_id), refusal)
            }
            slot => *slot = ModifyDenialSlot::Denied(denial, refusal.clone()),
        }
    }

    /// Publish the non-terminal [`Event::OrderModifyRejected`] of the modify of `req` the gate or a spot cash rule
    /// ahead of it refused (`refusal`): its lane typed (the strategy hears `ModifyDenied`, decision 0305) and its
    /// `error` built from its figures, formatting nothing, as a submit's denial is (`Engine`'s `publish_denial`).
    #[cold]
    #[inline(never)]
    fn publish_modify_risk(
        &self,
        req: &OrderRequest,
        refusal: RefusalExecutionRisk,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) {
        let denial = refusal.denial();
        let refusal = RefusalExecutionOrder::ModifyRisk { refusal };
        outbox.publish(Event::OrderModifyRejected(vike_model::events::OrderModifyRejected {
            order_client_id: req.order_client_id,
            timestamp: now_ms,
            denial: Some(denial),
            error: Some(vike_errors::NestedError::new(refusal.error_code())),
        }));
    }

    /// How a modify of the resting order `req` is carried out on this engine: in place at the venue,
    /// by cancel-then-new, or not at all — `None` for a kind that does not rest (a market order).
    ///
    /// ⚠ **THE CLIENT IS ASKED FIRST, as for [`ExecutionClient::modify_semantics`]**: a client that
    /// declares a modify convention is not the venue it is mounted under (the paper exchange), and its
    /// book re-prices and re-sizes EVERY resting kind in place, so it is `Native` for all of them; a
    /// client that declines falls to the venue table (`vike_venues::venue_modify_mode`). The caller
    /// that acts on the answer is `vike-core`'s `runtime/apply/modify.rs`; [`Self::modify_order`]
    /// itself is the NATIVE send and never consults it.
    pub fn modify_mode_of(
        &self,
        req: &OrderRequest,
    ) -> Option<vike_venues::venue_modify_mode::ModifyMode> {
        let kind = vike_venues::venue_modify_mode::ModifyKind::of(&req.order_type)?;
        if self.client.modify_semantics().is_some() {
            return Some(vike_venues::venue_modify_mode::ModifyMode::Native);
        }
        Some(vike_venues::venue_modify_mode::modify_mode(self.venue, kind))
    }

    /// [`Self::modify_mode_of`] for a modify that moves the order's TRIGGER (`new_trigger_price`): the
    /// venue table's `vike_venues::venue_modify_mode::trigger_modify_mode`, the client asked first in the
    /// same way (a client that declares a modify convention moves every trigger in place).
    pub fn trigger_modify_mode_of(
        &self,
        req: &OrderRequest,
    ) -> Option<vike_venues::venue_modify_mode::ModifyMode> {
        let kind = vike_venues::venue_modify_mode::ModifyKind::of(&req.order_type)?;
        if self.client.modify_semantics().is_some() {
            return Some(vike_venues::venue_modify_mode::ModifyMode::Native);
        }
        Some(vike_venues::venue_modify_mode::trigger_modify_mode(self.venue, kind))
    }

    /// The order a cancel-then-new modify of `order_client_id` would PLACE, judged by the same
    /// RiskGate step as a native modify (a cancel-replace: the executed lots of a partly filled order
    /// are not netted, the replacement is a fresh order) and snapped to the same grid. `None` after
    /// publishing a non-terminal [`Event::OrderModifyRejected`] in words: the order is unknown or does
    /// not rest, the gate vetoed it, or nothing of it is left to rest.
    ///
    /// The returned request carries the OLD order's order client id; the caller gives the new order
    /// its own. `new_qty` omitted means "the same order, as much as is still unfilled". A stop-limit
    /// or limit-if-touched that has fired is replaced by the plain `Limit` it released.
    /// `new_trigger_price` moves the trigger as [`Self::modify_order_with_trigger`] does, and is refused
    /// in the same words on an order with no trigger to move.
    /// Publishes nothing on success and sends nothing: placing and cancelling are the caller's.
    pub fn plan_replacement(
        &mut self,
        key: OrderIdKey,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: Option<f64>,
        now_ms: i64,
        outbox: &mut EventBusOutbox,
    ) -> Option<OrderRequest> {
        let refuse = |outbox: &mut EventBusOutbox, refusal: RefusalExecutionOrder| {
            outbox.publish(Event::OrderModifyRejected(vike_model::events::OrderModifyRejected {
                order_client_id: key,
                timestamp: now_ms,
                denial: None,
                error: Some(vike_errors::NestedError::new(refusal.error_code())),
            }));
        };
        let (mut req, filled_qty, status) = match self.registry.get(&key) {
            // A replacement is a NEW order with the old one's terms, on every venue.
            Some(mo) if mo.status.is_modifiable() && mo.lifetime_unknown => {
                refuse(outbox, RefusalExecutionOrder::ModifyLifetimeUnknown { venue: self.venue });
                return None;
            }
            Some(mo) if mo.status.is_modifiable() => (mo.request.clone(), mo.filled_qty, mo.status),
            _ => {
                refuse(outbox, RefusalExecutionOrder::ReplaceNotResting);
                return None;
            }
        };
        // A stop-limit or limit-if-touched the venue has fired (`OrderTriggered`, or any fill, which
        // only a fired one can have) rests as the plain limit it released: its replacement is that
        // limit, or it would re-arm a trigger already spent. Every other order keeps its kind.
        let released = trigger_fired(status, filled_qty);
        // A replacement is never in place: it would restart a trailing order's trail and restate an adjustable
        // stop's adjustment the venue may have made already, so both are refused whatever the modify names.
        let order = (&req.order_type, req.price, req.adjust.is_some());
        let prices = (new_price, new_trigger_price);
        let case = ModifyPricesCase { fired: released, in_place: false };
        let (new_price, new_trigger_price) =
            match modify_prices_admitted(order, case, prices, self.venue) {
                Ok(prices) => prices,
                Err(refusal) => {
                    refuse(outbox, refusal);
                    return None;
                }
            };
        if released
            && (req.order_type == vike_model::OrderType::StopLimit
                || (req.order_type == vike_model::OrderType::TakeProfit && req.price.is_some()))
        {
            req.order_type = vike_model::OrderType::Limit;
            req.trigger_price = None;
        }
        // Whatever is left to rest if the caller does not say: a replacement must not re-buy lots the
        // old order already executed.
        let unfilled = (req.qty - filled_qty).max(0.0);
        let qty = new_qty.unwrap_or(unfilled);
        if !(qty.is_finite() && qty > 0.0) {
            refuse(outbox, RefusalExecutionOrder::ReplaceNothingLeft);
            return None;
        }
        let mut snapped = self.gate_modify(
            key,
            &req,
            filled_qty,
            vike_venues::ModifySemantics::CancelReplace,
            Some(qty),
            new_price,
            new_trigger_price,
            now_ms,
            outbox,
        )?;
        // `gate_modify` writes the modify's price into `price`; a stop rests on its trigger, so the
        // price a modify names is the TRIGGER (`modified_price_is_trigger`), exactly as the venue's
        // own `OrderModified` would be folded.
        if let Some(p) = new_price
            && vike_model::modified_price_is_trigger(&req.order_type)
        {
            snapped.trigger_price = Some(snapped.price.unwrap_or(p));
            snapped.price = req.price;
        }
        Some(snapped)
    }

    /// ACTIVELY ask the venue to re-confirm the status of the order keyed `order_client_id` (RUST-NATIVE).
    /// The core's stuck-order watchdog issues this during the confirm-grace so a WEDGED adapter is
    /// PRODDED rather than only waited on, and an operator's confirm verb carries its key here. Idempotent +
    /// fire-and-forget like `cancel_order`: only a still-LIVE order is confirmed (terminal/unknown → no-op), and this
    /// publishes NOTHING — the venue's authoritative answer returns over the ingest lane. `client.confirm` re-queries
    /// on the adapter's OWN thread, so no network touches the core fold. A no-op for clients without a re-query (the
    /// `ExecutionClient::confirm` default); the watchdog's stage-2 backstop covers those.
    #[tracing::instrument(level = "info", target = "vike_execution::oms", skip_all, fields(order_client_id = %self.registry.sessions().display(order_client_id)))]
    pub fn confirm_order_of_key(&mut self, order_client_id: OrderIdKey) {
        if let Some(key) = self.live_key(order_client_id) {
            let _ = self.fence_send(); // a re-query changes nothing at the venue: it leaves unrecorded too
            if let Err(why) = self.client.confirm(key, self.registry.sessions()) {
                self.note_not_sent("confirm", &[key], why);
            }
        }
    }
}
