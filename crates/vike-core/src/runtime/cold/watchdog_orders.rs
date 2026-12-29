//! Order sweeps: stuck-order ladder, in-flight confirms, unanswered cancels and modifies, GTD expiry, safe
//! state, shutdown cancel.

use super::*;
use vike_execution::UnansweredCommand;
use vike_model::events::CancelCause;

/// "This order will not respond to a cancel" — the predicate BOTH core sweeps (the safe-state
/// working-order sweep and the GTD expiry sweep) filter their registry walk on, named once.
///
/// It is deliberately WIDER than [`vike_model::OrderStatus::is_terminal`], by exactly `Liquidated`.
/// `is_terminal` answers a lifecycle question — can this order still receive events? — and
/// `Liquidated` is a live perp force-close state there, so it is excluded. These sweeps ask an
/// OPERATIONAL question instead: is there anything left worth cancelling? A force-closed order has
/// no resting quantity, so cancelling it is a pointless round trip. Built ON TOP of `is_terminal`
/// so the two predicates cannot silently drift apart if a new terminal status is added.
///
/// How often: once per order a sweep walks (GTD expiry, delivery window, the safe state, the shutdown cancel), each on
/// its timer or once per core life; never per bar, quote, order or fill of the fold.
pub(super) fn is_terminal_status(status: vike_model::OrderStatus) -> bool {
    status.is_terminal() || matches!(status, vike_model::OrderStatus::Liquidated)
}

/// Whether `status` is before the venue's accept (`Initialized`, `Submitted`): the stuck-order ladder's and the fast
/// confirm's orders.
///
/// How often: once per live order of an in-flight confirm sweep (`TimerKind::InflightConfirm`, opt-in) and once per
/// remembered confirm at the prune ending it and the stuck-order sweep; never per bar, quote, order or fill.
fn is_pre_ack(status: vike_model::OrderStatus) -> bool {
    matches!(status, vike_model::OrderStatus::Initialized | vike_model::OrderStatus::Submitted)
}

impl<C: ExecutionClient> CoreThread<C> {
    /// Stuck-order watchdog, hardened into a confirm-grace LADDER with an in-flight-confirm
    /// guard: the LAST-RESORT backstop for an order stuck pre-ack (`Initialized`/`Submitted`) — an
    /// adapter that accepted `submit` but whose thread wedged before emitting any terminal.
    /// It must NEVER race a slow-but-real venue ack into a phantom reject: if the venue actually
    /// accepted/filled the order, a synthesized `OrderRejected` would strand a real position (a later
    /// real `OrderAccepted`/`OrderFilled` is then an illegal transition from `Rejected`, dropped —
    /// counted as `events_dropped_order_already_closed` in the exec fold, but the position is still stranded). The
    /// ladder:
    ///
    ///   * STAGE 1 — soft-warn AND actively `confirm` once at `created + submit_ack_timeout`: the
    ///     order is flagged un-acked and the venue is PRODDED into a status re-query (its authoritative
    ///     terminal folds back on the normal event lane — a slow WS ack OR the adapter's own REST
    ///     re-query, `vike_bridge_core::resolve_ambiguous_submit`). We do NOT terminalize here, and we
    ///     record WHEN the confirm was issued (`confirm_issued_ms`).
    ///   * STAGE 2 — hard-reject, gated by the IN-FLIGHT-CONFIRM GUARD. The plain reject deadline is
    ///     `created + submit_ack_timeout + grace`; but a reject candidate that had a stage-1 confirm
    ///     issued and is STILL pre-ack (nothing authoritative folded — a real ack/fill would have moved
    ///     it out of `{Initialized, Submitted}`) has its confirm presumed IN FLIGHT, so the reject is
    ///     DEFERRED one additional grace window, to `created + submit_ack_timeout + 2·grace`. Only once
    ///     THAT extended deadline passes, still pre-ack, is the last-resort `OrderRejected` synthesized.
    ///     This is what stops a slow confirm (Bybit's realtime→history re-query ≈ 2×5s, which can
    ///     exceed a single 5s grace) from being clobbered — see
    ///     [`CoreConfig::submit_ack_confirm_grace`] for the hard lower bound. An order that somehow
    ///     reaches the reject deadline WITHOUT a prior confirm (a busy core skipped ticks, or a clock
    ///     jump) is not rejected on the spot either: it is confirmed now and deferred, so the invariant
    ///     "no backstop reject without at least one active confirm + its grace window" holds.
    ///
    /// **Which engines it covers** ([`Self::stuck_ladder_covers`]): the primary, and every RUNNING
    /// extra engine when the risk clock is configured ([`CoreConfig::price_only`]; a stopped account's
    /// is skipped, the primary's too when its account was stopped): the engine of a price-only venue,
    /// an account no mount drives whose orders nothing else would ever terminalize, and a further
    /// account of a MOUNTED venue. The rungs, thresholds and bookkeeping are the same for
    /// each; a stuck order's `confirm_order_of_key` and its rejecting `OrderRejected` go to the engine the
    /// order lives in. Without `price_only` the sweep walks the primary alone.
    ///
    /// The core fold thread issues NO network call (the hard constraint): `confirm_order_of_key` is
    /// fire-and-forget onto the adapter's own thread, and the sweep only WAITS for the terminal to
    /// arrive on the event lane. A no-op when the timeout is `None` (default) or nothing is stuck.
    ///
    /// **While an account's trade link is down the ladder DEFERS for that account** (`Ingest::TradeLink`,
    /// `runtime/cold/execution_link.rs`): its pre-ack orders are skipped, and once the link is back they count
    /// from the link-up instant with the same `submit_ack_timeout` and grace. A confirm issued before
    /// the loss is forgotten at the loss, so the restarted ladder confirms again before it can reject.
    /// `now_ms` was stamped at the top of `dispatch`, so the sweep is deterministic; reconcile-seeded
    /// orders (`created_ms == None`) are never swept. `confirm_issued_ms` is self-cleaning (pruned to
    /// only still-pre-ack order client ids at the end of every sweep), so it stays bounded.
    ///
    /// How often: once per stuck-order sweep timer (`TimerKind::StuckSweep`); never per bar, quote, order or fill.
    pub(crate) fn sweep_stuck_orders(&mut self) {
        let Some(timeout) = self.hot.config.submit_ack_timeout else {
            // watchdog disabled — drop any stale ladder state (a config can be flipped off at runtime)
            if !self.cold.confirm_issued_ms.is_empty() {
                self.cold.confirm_issued_ms.clear();
            }
            return;
        };
        let ack_ms = timeout.as_millis() as i64;
        let grace_ms = self.hot.config.submit_ack_confirm_grace.as_millis() as i64;
        let reject_ms = ack_ms.saturating_add(grace_ms);
        // The in-flight-confirm guard's EXTENDED deadline: one additional grace window past the plain
        // reject deadline, so an issued-but-unresolved confirm gets up to 2·grace total to land.
        let extended_reject_ms = reject_ms.saturating_add(grace_ms);
        let now = self.hot.engine.now_ms;
        // one pass over the covered registries (the primary's first), classifying each still-pre-ack
        // order by how long it has waited; every order carries the index of the engine it lives in
        // each with the number its registry holds it under: the confirm memory is kept by number
        let mut in_window: Vec<(usize, OrderIdKey, OrderClientId, Option<OrderCoreId>)> =
            Vec::new(); // stage 1: un-acked, still within the grace
        let mut reject_candidates: Vec<(
            usize,
            OrderIdKey,
            OrderClientId,
            Option<OrderCoreId>,
            i64,
        )> = Vec::new(); // stage 2: (engine, key, order client id, number, age), grace elapsed
        for index in 0..=self.hot.extra_engines.len() {
            if !self.stuck_ladder_covers(index) {
                continue;
            }
            for (number, order_client_id, mo) in self.engine(index).registry.live_numbered() {
                if !matches!(
                    mo.status,
                    vike_model::OrderStatus::Initialized | vike_model::OrderStatus::Submitted
                ) {
                    continue;
                }
                let Some(created) = mo.created_ms else {
                    continue; // reconcile-seeded — never swept
                };
                // The account's trade link: DOWN ⇒ the order is not counted this sweep (its ack has
                // nowhere to arrive; a reject now would strand a possibly-live order), and a link that
                // came back counts the order from the link-up instant — the values above are unchanged
                // (`runtime/cold/execution_link.rs`). One `is_empty` branch for an account that never lost a link.
                let Some(created) =
                    self.execution_link_resumes(self.engine(index).route_key, created)
                else {
                    continue;
                };
                let age = now.saturating_sub(created);
                // a stuck order's text, rendered for the ladder's lines (cold: past the ack)
                let sessions = self.engine(index).registry.sessions();
                // with its key, which numbers it and names it to the engine: the text is not parsed back
                if age > reject_ms {
                    let name = sessions.render(order_client_id);
                    reject_candidates.push((index, order_client_id, name, number, age));
                } else if age > ack_ms {
                    let name = sessions.render(order_client_id);
                    in_window.push((index, order_client_id, name, number));
                }
            }
        }
        // STAGE 1 — soft-warn AND actively confirm each order exactly once as it enters the grace
        // window. `confirm_order_of_key` is fire-and-forget + a no-op for clients with
        // no re-query (the `ExecutionClient::confirm` default). Record the issue time so stage 2's
        // guard knows a confirm is in flight.
        let mut issued_confirm = false;
        for (index, key, order_client_id, number) in &in_window {
            let order = self.number_of_walked(*index, *key, *number);
            if !self.cold.confirm_issued_ms.contains_key(order) {
                tracing::warn!(
                    target: "vike_core::watchdog",
                    order_client_id = %order_client_id,
                    grace_ms = grace_ms as u64,
                    "order un-acked past submit_ack_timeout; issuing active confirm, awaiting venue terminal before backstop reject"
                );
                self.engine_mut(*index).confirm_order_of_key(*key);
                self.cold.confirm_issued_ms.insert(order, now);
                issued_confirm = true;
            }
        }
        // STAGE 2 — last-resort terminal, gated by the in-flight-confirm guard.
        let mut to_reject: Vec<(usize, OrderIdKey, OrderClientId)> = Vec::new();
        for (index, key, order_client_id, number, age) in &reject_candidates {
            let order = self.number_of_walked(*index, *key, *number);
            if self.cold.confirm_issued_ms.contains_key(order) {
                // A confirm was issued and the order is STILL pre-ack (loop filter above) ⇒ nothing
                // authoritative folded ⇒ the confirm is presumed in flight. Defer until the EXTENDED
                // deadline gives it a full 2·grace to land; only then terminalize.
                if *age > extended_reject_ms {
                    if self
                        .engine(*index)
                        .registry
                        .get(key)
                        .is_some_and(|mo| !mo.deferred_events.is_empty())
                    {
                        // A fill, cancel or expiry the venue sent for this order is HELD on it:
                        // the venue knows the order, so a reject would strand what it holds (the fills
                        // stay booked on the account while the FSM order is `Rejected`). Ask again, once
                        // per grace window, instead; the answer lands the held events.
                        let issued_at = self.cold.confirm_issued_ms.get(order).unwrap_or(0);
                        if now.saturating_sub(issued_at) >= grace_ms {
                            tracing::warn!(
                                target: "vike_core::watchdog",
                                order_client_id = %order_client_id,
                                "stuck order holds venue events that arrived before its ack (the venue knows it); asking again instead of rejecting"
                            );
                            self.engine_mut(*index).confirm_order_of_key(*key);
                            self.cold.confirm_issued_ms.insert(order, now);
                            issued_confirm = true;
                        }
                    } else {
                        to_reject.push((*index, *key, order_client_id.clone()));
                    }
                }
                // else: defer this sweep — keep the entry, wait for the confirm's terminal or the deadline
            } else {
                // Reached the reject deadline WITHOUT ever passing through stage 1 (the sweep never
                // caught this order in-window — a busy core skipped ticks, or `now` jumped). Never
                // reject without first prodding the venue: issue the active confirm NOW, record it, and
                // defer. The next sweep applies the extended-deadline guard above.
                tracing::warn!(
                    target: "vike_core::watchdog",
                    order_client_id = %order_client_id,
                    grace_ms = grace_ms as u64,
                    "stuck order reached the reject deadline unconfirmed; issuing active confirm and deferring the backstop reject"
                );
                self.engine_mut(*index).confirm_order_of_key(*key);
                self.cold.confirm_issued_ms.insert(order, now);
                issued_confirm = true;
            }
        }
        // Drain any events an in-process client synthesized from the confirm(s) (real venue clients
        // emit over the ingest lane instead; this is a no-op for them).
        if issued_confirm {
            self.pump_client();
        }
        // STAGE 2 execution — synthesize the last-resort terminal for orders past the extended deadline.
        for (index, key, order_client_id) in to_reject {
            tracing::warn!(target: "vike_core::watchdog", order_client_id = %order_client_id, "terminalizing stuck order (no venue ack or REST confirm within the extended confirm-grace)");
            // Into the engine the order LIVES in (`publish_to`; index 0 is the primary).
            let refusal = super::refusals::RefusalCoreOrder::StuckOrderBackstop;
            self.publish_synthesized(
                index,
                Event::OrderRejected(OrderRejected {
                    cause: None,
                    order_client_id: key,
                    timestamp: now,
                    error: Some(vike_errors::NestedError::new(refusal.error_code())),
                }),
                None,
            );
            self.hot.dirty = true;
        }
        // Self-cleaning prune: keep only entries whose order is STILL pre-ack. Orders that progressed
        // (acked/filled), terminalized (incl. the rejects just published), or vanished from the
        // registry drop out — bounding the map. Each entry's
        // order is read in its own engine's registry, by its number.
        if !self.cold.confirm_issued_ms.is_empty() {
            let mut kept = std::mem::take(&mut self.cold.confirm_issued_ms);
            kept.retain(&mut |order| self.status_of_number(order).is_some_and(is_pre_ack));
            self.cold.confirm_issued_ms = kept;
        }
    }

    /// Does the stuck-order ladder ([`Self::sweep_stuck_orders`]) cover the engine at `index`? The
    /// PRIMARY; and, when the risk clock is
    /// configured ([`CoreConfig::price_only`], which every live root sets), EVERY extra engine: the
    /// engine of a PRICE-ONLY venue (no mount drives it, so no strategy-side watchdog and no closed
    /// bar ever sees its orders) and a further account of a MOUNTED venue alike. Left out, a close
    /// that never got an answer on a second bybit account (or on a lane twin) would stay `Submitted`
    /// for ever, counted as cover by `closes_in_flight` and blocking that engine's next margin call.
    /// And ONLY while the engine is RUNNING, the primary included (a stop can name index 0): a STOPPED engine
    /// ([`Self::is_retired`], decision 0169) is skipped, as
    /// [`Self::engines_of_venue`] skips it for the venue-wide verbs, since its client is detaching
    /// and a `confirm_order_of_key` to it, or a synthesized `OrderRejected` into a dead engine, would be
    /// wrongly terminal for an order that is live at the venue. With `price_only`
    /// `None` (the default, and every test core that does not ask) this is `index == 0`.
    ///
    /// How often: once per engine of a stuck-order sweep and of its unanswered-command sibling; never per bar, quote,
    /// order or fill.
    pub(crate) fn stuck_ladder_covers(&self, index: usize) -> bool {
        !self.is_retired(index) && (index == 0 || self.hot.config.price_only.is_some())
    }

    /// **The watchdog rung for a CANCEL or a MODIFY the venue has not answered**, the stuck-order ladder's
    /// sibling for an order past its accept. A command `vike_execution::Engine::unanswered_commands` still
    /// holds on an order resting at the venue (`OrderStatus::is_modifiable`) is, once older than
    /// `submit_ack_timeout`, answered by a CONFIRM of the order (the ladder's fire-and-forget re-query: a
    /// cancel that landed comes back as the order's terminal, which answers it). One confirm grace after
    /// that confirm, still unanswered, it gets its NON-terminal advisory (`RefusalCoreOrder::UnansweredCancel`,
    /// `RefusalCoreOrder::UnansweredModify`, as its error) and an operator line, and the engine forgets it. It never sends a
    /// second cancel or modify: asking again is the caller's, now that it has been told.
    ///
    /// The ladder's engines ([`Self::stuck_ladder_covers`]), its trade-link deferral
    /// ([`Self::execution_link_resumes`], of the command's age; a confirm issued before a loss is forgotten
    /// at it) and its switch (`submit_ack_timeout` `None` does nothing). An order that ended (its terminal
    /// answers a cancel and makes a modify moot) or left the registry is forgotten here, which keeps the
    /// fold's fill arms untouched; an order before its accept is the ladder's, and one at `PENDING_CANCEL`
    /// is the venue's own word that the cancel is in hand, so both wait.
    ///
    /// How often: once per stuck-order sweep timer (`TimerKind::StuckSweep`, after [`Self::sweep_stuck_orders`]);
    /// never per bar, quote, order or fill.
    pub(crate) fn sweep_unanswered_commands(&mut self) {
        let Some(timeout) = self.hot.config.submit_ack_timeout else {
            self.cold.command_confirm_issued_ms.clear();
            return;
        };
        let ack_ms = timeout.as_millis() as i64;
        let grace_ms = self.hot.config.submit_ack_confirm_grace.as_millis() as i64;
        let now = self.hot.engine.now_ms;
        let mut ended: Vec<(usize, OrderIdKey, UnansweredCommand)> = Vec::new();
        // each order with the number its registry holds it under: the confirm memory is kept by number
        let mut to_confirm: Vec<(usize, OrderIdKey, OrderClientId, Option<OrderCoreId>)> =
            Vec::new();
        let mut to_advise: Vec<(usize, OrderIdKey, Option<OrderCoreId>, UnansweredCommand)> =
            Vec::new();
        let mut unanswered: Vec<(usize, OrderIdKey, Option<OrderCoreId>)> = Vec::new();
        for index in 0..=self.hot.extra_engines.len() {
            if !self.stuck_ladder_covers(index) {
                continue;
            }
            let engine = self.engine(index);
            for (key, command, sent_ms) in engine.unanswered_commands() {
                let at = engine.registry.get_index_of(&key);
                let status =
                    at.and_then(|at| engine.registry.get_index(at)).map(|(_, mo)| mo.status);
                if status.is_none_or(is_terminal_status) {
                    ended.push((index, key, command));
                    continue;
                }
                let number =
                    at.and_then(|at| engine.registry.handle(at)).and_then(|h| h.order_core_id);
                // the sweep's lines and its confirm name the order by its text (cold: a command unanswered)
                let order_client_id = engine.registry.sessions().render(key);
                unanswered.push((index, key, number));
                if !status.is_some_and(|s| s.is_modifiable()) {
                    continue;
                }
                let Some(sent) = self.execution_link_resumes(engine.route_key, sent_ms) else {
                    continue;
                };
                if now.saturating_sub(sent) <= ack_ms {
                    continue;
                }
                // an order with no number yet was never confirmed (a confirm numbers it)
                match number.and_then(|n| self.cold.command_confirm_issued_ms.get(n)) {
                    None => to_confirm.push((index, key, order_client_id, number)),
                    Some(at) if now.saturating_sub(at) >= grace_ms => {
                        to_advise.push((index, key, number, command));
                    }
                    Some(_) => {} // the confirm is in flight
                }
            }
        }
        for (index, key, command) in ended {
            self.engine_mut(index).forget_unanswered(&key, command);
        }
        for (index, key, number, command) in to_advise {
            let order_client_id = self.engine(index).registry.sessions().render(key);
            let (what, event) = match command {
                UnansweredCommand::Cancel => (
                    "cancel",
                    Event::OrderCancelRejected(vike_model::events::OrderCancelRejected {
                        order_client_id: key,
                        timestamp: now,
                        error: Some(vike_errors::NestedError::new(
                            super::refusals::RefusalCoreOrder::UnansweredCancel.error_code(),
                        )),
                    }),
                ),
                UnansweredCommand::Modify => (
                    "modify",
                    Event::OrderModifyRejected(vike_model::events::OrderModifyRejected {
                        order_client_id: key,
                        timestamp: now,
                        denial: None,
                        error: Some(vike_errors::NestedError::new(
                            super::refusals::RefusalCoreOrder::UnansweredModify.error_code(),
                        )),
                    }),
                ),
            };
            tracing::warn!(
                target: "vike_core::watchdog",
                order_client_id = %order_client_id,
                command = what,
                "no venue answer to the command, not even after the order's confirm: outcome unknown, advisory stated"
            );
            // Its ring line is the event's own (`note_event`), the refusal riding its twin.
            self.publish_synthesized(index, event, None);
            self.engine_mut(index).forget_unanswered(&key, command);
            if let Some(n) = number {
                self.cold.command_confirm_issued_ms.remove(n);
            }
            self.hot.dirty = true;
        }
        let mut issued_confirm = false;
        for (index, key, order_client_id, number) in to_confirm {
            // A cancel and a modify of one order share its confirm.
            let order = self.number_of_walked(index, key, number);
            if self.cold.command_confirm_issued_ms.insert(order, now).is_none() {
                tracing::warn!(
                    target: "vike_core::watchdog",
                    order_client_id = %order_client_id,
                    grace_ms = grace_ms as u64,
                    "a cancel or modify unanswered past submit_ack_timeout; confirming the order before the advisory"
                );
                self.engine_mut(index).confirm_order_of_key(key);
                issued_confirm = true;
            }
        }
        // Drain what an in-process client synthesized from the confirm(s), as the ladder does.
        if issued_confirm {
            self.pump_client();
        }
        // the memory keeps the orders a command is still unanswered on: a set of their numbers
        let mut still = vike_execution::OrderSlotSet::default();
        for (index, key, number) in unanswered {
            if let Some(n) = number.filter(|&n| self.hot.orders.get(n).is_some()) {
                still.insert(n);
            } else if let Some(n) = self.hot.orders.id_on_key(index, key) {
                still.insert(n);
            }
        }
        self.cold.command_confirm_issued_ms.retain(&mut |order| still.contains(order));
    }

    /// FAST IN-FLIGHT CONFIRM — the REJECT-FREE early rung of the
    /// stuck-order ladder, modelled on the reference engines' ~2s in-flight order check. Re-queries an order
    /// stuck SUBMITTED-but-unacked (`Initialized`/`Submitted`, `created_ms == Some`) on a fast
    /// cadence (~2s), catching a wedged adapter in seconds instead of waiting the conservative
    /// `submit_ack_timeout` (at LEAST 30s) for [`Self::sweep_stuck_orders`]'s first confirm. Opt-in
    /// via [`CoreConfig::inflight_confirm`]; `None` (default) never arms the timer, so this method is
    /// never called and the runtime is byte-identical.
    ///
    /// SAFETY — this rung NEVER synthesizes a terminal and NEVER fights the reject ladder. Three
    /// guarantees, all load-bearing (the single biggest correctness risk for this feature is a fast
    /// confirm becoming a fast reject, or confirming an order the ladder is mid-deferral on):
    ///   * it calls ONLY [`vike_execution::Engine::confirm_order_of_key`] — `is_live`-guarded,
    ///     fire-and-forget onto the adapter's OWN thread, publishes NOTHING (the venue's
    ///     authoritative terminal folds back on the normal ingest lane). It can strand nothing.
    ///   * it is BAND-LIMITED to `age in [inflight_confirm, submit_ack_timeout)` — the window the
    ///     reject-capable late rung ([`Self::sweep_stuck_orders`], gated on `submit_ack_timeout`)
    ///     ignores. The instant an order crosses `submit_ack_timeout` this rung STOPS touching it and
    ///     the late rung owns it, so the two never act on the same order at the same age and this rung
    ///     never touches the ladder's `confirm_issued_ms` bookkeeping. When `submit_ack_timeout` is
    ///     `None` (watchdog off) the band is `[inflight_confirm, +inf)` — this becomes the ONLY
    ///     stuck-order signal, still reject-free (without a configured reject timeout we must never
    ///     invent a terminal).
    ///   * its OWN dedup map (`inflight_confirm_last_ms`, SEPARATE from the ladder's
    ///     `confirm_issued_ms`) re-confirms a still-stuck order at most once per `inflight_confirm`
    ///     window, so a persistently-stuck order is not re-confirmed every tick.
    ///
    /// Covers every engine (primary + extras), mirroring [`Self::sweep_gtd_expiry`] — the confirm is
    /// reject-free, so extending it to secondary venues is purely additive (they gain the fast
    /// confirm; past the band the hand-off is to `sweep_stuck_orders`, which covers the primary and
    /// every running extra engine under the risk clock — [`Self::stuck_ladder_covers`]). The core fold thread issues NO network call
    /// (`confirm_order_of_key` is fire-and-forget); `pump_client()` once if any confirm was issued drains an
    /// in-process client's synthesized events (a no-op for real venue clients, which emit over the
    /// ingest lane). The dedup map is self-cleaning — pruned each sweep to still-pre-ack order client ids — so it
    /// stays bounded. `now` was stamped at the drain-loop boundary by [`Self::drive_due_timers`];
    /// reconcile-seeded orders (`created_ms == None`) are never swept.
    ///
    /// How often: once per in-flight confirm timer (`TimerKind::InflightConfirm`, opt-in); never per bar, quote, order
    /// or fill.
    pub(crate) fn sweep_inflight_confirms(&mut self, now: i64) {
        let Some(inflight) = self.hot.config.inflight_confirm else {
            // feature disabled — drop any stale dedup state (a config could be flipped off at runtime)
            if !self.cold.inflight_confirm_last_ms.is_empty() {
                self.cold.inflight_confirm_last_ms.clear();
            }
            return;
        };
        let inflight_ms = inflight.as_millis() as i64;
        // Upper band bound: hand off to the reject ladder AT `submit_ack_timeout`. `None` (watchdog
        // off) ⇒ no upper bound, so this rung is the only stuck-order signal (still reject-free).
        let ack_ms = self.hot.config.submit_ack_timeout.map(|t| t.as_millis() as i64);
        // READ pass: classify each still-pre-ack, in-band order across every engine as (idx, order client id).
        // Only immutable borrows of `self` here (the dedup map read included), so the borrow checker
        // is satisfied; the mutable `confirm_order_of_key` calls happen in the act pass below.
        let mut to_confirm: Vec<(usize, OrderIdKey, Option<OrderCoreId>)> = Vec::new();
        for index in 0..=self.hot.extra_engines.len() {
            for (number, order_client_id, mo) in self.engine(index).registry.live_numbered() {
                if !is_pre_ack(mo.status) {
                    continue;
                }
                let Some(created) = mo.created_ms else {
                    continue; // reconcile-seeded — never swept
                };
                // The account's trade link (see `sweep_stuck_orders`): the SAME age as the reject
                // ladder reads, so the hand-off at `submit_ack_timeout` stays exact. A confirm over
                // a down link would only be refused, and the order is not stuck yet.
                let Some(created) =
                    self.execution_link_resumes(self.engine(index).route_key, created)
                else {
                    continue;
                };
                let age = now.saturating_sub(created);
                // BAND: [inflight_confirm, submit_ack_timeout). Below the lower bound the order is
                // not yet "stuck"; at/above the upper bound the reject ladder owns it (hand-off).
                if age < inflight_ms {
                    continue;
                }
                if let Some(ack) = ack_ms
                    && age >= ack
                {
                    continue; // handed off to sweep_stuck_orders — never double-handled
                }
                // Re-confirm-gap dedup: first sight (absent: an order with no number yet was never confirmed), or the
                // `inflight_confirm` gap elapsed.
                let due = match number.and_then(|n| self.cold.inflight_confirm_last_ms.get(n)) {
                    Some(last) => now.saturating_sub(last) >= inflight_ms,
                    None => true,
                };
                if due {
                    // its key, which confirms it and numbers it: no text rendered
                    to_confirm.push((index, order_client_id, number));
                }
            }
        }
        // ACT pass: issue the reject-free re-query, record the issue time. NEVER pushes a terminal.
        let mut issued = false;
        for (index, key, number) in &to_confirm {
            self.engine_mut(*index).confirm_order_of_key(*key);
            let order = self.number_of_walked(*index, *key, *number);
            self.cold.inflight_confirm_last_ms.insert(order, now);
            issued = true;
        }
        // Drain any events an in-process client synthesized from the confirm(s); real venue clients
        // emit over the ingest lane instead, so this is a no-op for them.
        if issued {
            self.pump_client();
        }
        // Self-cleaning prune (mirrors `confirm_issued_ms`/`gtd_canceled`): keep only order client ids STILL
        // pre-ack in some registry — an order that acked/filled/terminalized or vanished drops out,
        // bounding the map. Re-read after `pump_client` so an order a confirm just resolved is pruned.
        if !self.cold.inflight_confirm_last_ms.is_empty() {
            let mut kept = std::mem::take(&mut self.cold.inflight_confirm_last_ms);
            kept.retain(&mut |order| self.status_of_number(order).is_some_and(is_pre_ack));
            self.cold.inflight_confirm_last_ms = kept;
        }
    }

    /// MANAGED GTD/DAY EXPIRY: cancel every resting order whose time-in-force
    /// deadline has passed, on the existing [`TimerWheel`] boundary cadence — NO new
    /// thread, NO per-message work. Opt-in via [`CoreConfig::gtd_sweep`]; `None` (default) never
    /// arms the timer, so this method is never called and the runtime is byte-identical.
    ///
    /// The expiry itself is no state of its own: [`vike_model::OrderRequest`] carries
    /// `time_in_force` + `gtd_expiry` (epoch ms), and venues that support GTD/DAY natively expire
    /// the order themselves. This sweep is the MANAGED twin for everything else — a venue with no
    /// GTD support, or an emulated/paper client — so the same order terms mean the same thing
    /// everywhere. An order is swept when ALL of:
    ///   * its deadline has come ([`vike_model::time_in_force_deadline`], [`vike_model::time_in_force_expired`]'s rule as
    ///     one instant) — the ONE expiry law shared with the
    ///     backtest paper book: `Gtd` past its inclusive `gtd_expiry` deadline (`t <= now`), OR
    ///     `Day` once `now` crosses the UTC-day boundary from the order's session anchor (here the
    ///     order's creation wall-clock, `created_ms`; a reconcile-seeded order with no creation ts
    ///     is never Day-expired), so a live `Day` order expires as its backtest twin does: the two
    ///     agree on the expiry DECISION.
    ///   * its status is still live (not `Filled`/`Canceled`/`Rejected`/`Denied`/`Expired`/
    ///     `Liquidated`),
    ///   * it was not already swept this episode (`gtd_canceled`).
    ///
    /// **TERMINAL VOCABULARY — this sweep terminalizes via CANCEL (`OrderCanceled`), NOT
    /// `OrderExpired`, and that split from the paper book is deliberate, not an oversight.** The
    /// paper book OWNS its resting order, so it mints `OrderExpired` directly (it IS the expiry
    /// authority). This live sweep does not: the order rests at a REAL venue that lacks native GTD,
    /// so the only correct way to retire it is to ASK the venue to cancel it and let the venue's
    /// authoritative terminal fold back — which for a cancel is `OrderCanceled` (the emitter-split
    /// contract: the core never mints a terminal the venue owns). Publishing `OrderExpired` locally
    /// here would desync local state from the venue (local terminal, venue order still live) and
    /// risk a later real fill arriving as an illegal transition from `Expired` → dropped → stranded
    /// position — the exact hazard the stuck-order backstop is built around. `OrderExpired` IS a
    /// legal FSM edge (from `Accepted`/`Triggered`/`PartiallyFilled`), but it is reserved for a
    /// venue's OWN native expiry, so it stays off this managed-cancel path.
    ///
    /// The cancel is issued engine-directly (`cancel_order` + `pump_client`), exactly like the
    /// safe-state working-order sweep above it — no order is SUBMITTED here, so the single
    /// order-write site (`apply_intent`) is not bypassed. It is FIRE-ONCE
    /// per order: the order client id is recorded in `gtd_canceled`, so a venue that takes several sweeps to
    /// report the terminal is not spammed with duplicate cancels. That set is self-cleaning
    /// (pruned each sweep to order client ids still present-and-live in a registry), so it stays bounded.
    ///
    /// ROUTING: the sweep already knows which engine each order client id was found in, so the cancel is
    /// dispatched to THAT engine index directly rather than re-derived from `OrderFacts::row` (`Some`
    /// only where `CoreThread::order_client_id_row_needed` said so): a cancel sent to the wrong engine
    /// would cancel nothing and never be retried, the order being already marked fire-once.
    ///
    /// **REPLAY: journaled and SUPPORTED.** Every expiry this pass decides is
    /// appended write-ahead as [`vike_journal::JournalRecord::GtdExpire`] before the cancel it
    /// causes, as conditional-order FIRE (`submit_fired`) and margin-call auto-liquidation
    /// (`sweep_margin_call_engine`) are.
    ///
    /// It is journaled DIFFERENTLY from those two, on purpose. They RELEASE an order, so their
    /// record must be re-applied through `apply_intent` on replay. This sweep releases nothing: it
    /// calls `Engine::cancel_order`, which "publishes NOTHING — the venue stream emits the
    /// authoritative `OrderCanceled` that advances the FSM". That `OrderCanceled` is journaled as
    /// its own `Ingest::Event` and replays independently, so the sweep's contribution to
    /// `state_hash` is exactly NIL and `replay.rs` deliberately does NOT re-apply this record
    /// (re-issuing the cancel would be a no-op at best and a double-cancel against a non-inert
    /// client at worst). The record's job is to make the local decision AUDITABLE and to remove
    /// the need to re-decide it on replay — which is what lets `gtd_sweep` drop out of the
    /// `journal_waker_records` refusal gate. The `now` it reads is still wall clock; nothing about
    /// replay re-reads it.
    ///
    /// **ONE compare a tick while nothing moved** (the owner's «are you checking it on every bar?», 2026-12-22): a
    /// walk keeps the nearest deadline of the live orders it has not cancelled (`CoreCold::gtd_next`) and every
    /// registry's write count (`CoreCold::gtd_writes`); a tick before that deadline, with no registry written since (a
    /// new order, a modify, a fill and a cancel all write), returns. Each order's deadline is
    /// `vike_model::time_in_force_deadline` of its birth, so the walk decides exactly the tick the walk at every tick
    /// decided. No production caller arms the sweep (`CoreConfig::gtd_sweep`), and a stored deadline per order would cost
    /// every order's registration, which F0's order rows guard; the walk reads its birth when something moved.
    ///
    /// How often: once per GTD sweep timer (`TimerKind::GtdSweep`, opt-in); never per bar, quote, order or fill.
    pub(crate) fn sweep_gtd_expiry(&mut self, now: i64) {
        if now < self.cold.gtd_next && !self.gtd_registries_moved() {
            return;
        }
        // (engine index, order client id) — the index is carried through so the cancel routes to the engine
        // the order actually lives in (see the ROUTING note above).
        let mut expired: Vec<(usize, OrderIdKey, OrderClientId, Option<OrderCoreId>)> = Vec::new();
        let mut next = i64::MAX;
        for index in 0..=self.hot.extra_engines.len() {
            for (number, order_client_id, mo) in self.engine(index).registry.live_numbered() {
                if is_terminal_status(mo.status) {
                    continue;
                }
                // The ONE expiry law: `vike_model::time_in_force_deadline` decides Gtd (inclusive
                // deadline) AND Day (UTC-day boundary) identically for the backtest paper book and
                // this live sweep. The `Day` session anchor is the order's creation wall-clock
                // (`created_ms`); a reconcile-seeded order with no creation ts falls back to `now`,
                // which the law reads as same-day ⇒ never Day-expired — deliberately: we do not
                // synthesize an expiry for an order whose session start we cannot place. `Gtd` is
                // independent of the anchor. A modify's replacement keeps its chain's day (a modify
                // does not move an order's day, T2): the root's creation while the registry holds it
                // (a live registry frees no ended order).
                // shortcut: after a restart whose snapshot left the ended root out, a replacement counts
                // from its own creation; carry the chain's birth on the order if a day must survive that.
                let root = mo.replaces.and_then(|root| self.engine(index).registry.get(&root));
                let day_anchor = root.and_then(|r| r.created_ms).or(mo.created_ms).unwrap_or(now);
                let Some(deadline) = vike_model::time_in_force_deadline(
                    mo.request.time_in_force,
                    mo.request.gtd_expiry,
                    day_anchor,
                ) else {
                    continue;
                };
                // fire-once by number: an order with no number yet was never swept (a sweep numbers it); one
                // already cancelled waits for its venue's terminal, which writes its registry
                if number.is_some_and(|n| self.cold.gtd_canceled.contains(n)) {
                    continue;
                }
                if now >= deadline {
                    // its key for the journal's marker and the cancel, its text for the log line (cold: an expiry)
                    let name = self.engine(index).registry.sessions().render(order_client_id);
                    expired.push((index, order_client_id, name, number));
                } else {
                    next = next.min(deadline);
                }
            }
        }
        self.cold.gtd_next = next;
        // What this walk saw, BEFORE its cancels: their pumps may fold an order the walk never read (an OTO parent's
        // fill releasing a dated child, a cancel-first modify's replacement), so what they write makes the next tick
        // walk again; a tick that cancelled something walks once more.
        self.cold.gtd_writes = (0..=self.hot.extra_engines.len())
            .map(|index| self.engine(index).registry.writes())
            .collect();
        for (index, key, order_client_id, number) in expired {
            tracing::info!(
                target: "vike_core::watchdog",
                order_client_id = %order_client_id,
                now_ms = now,
                "GTD expiry reached — cancelling the resting order"
            );
            // WRITE-AHEAD: journal the expiry DECISION before the cancel it
            // causes. Unlike the conditional-FIRE / margin-call siblings this is a MARKER, not a
            // replayable command — `cancel_order` publishes nothing locally, so the sweep's
            // contribution to `state_hash` is nil and replay must NOT re-issue it (see
            // `JournalRecord::GtdExpire`). Only an ACTUAL expiry writes (fire-once per order client id), so a
            // sweep tick that finds nothing appends nothing; off-fold and gated on journaling
            // being on, so the no-journal path stays byte-identical.
            if let Some(j) = self.cold.journal.get_mut() {
                j.append_gtd_expire(now, key, index).expect("journal append");
                self.cold.journaled_since_snap += 1;
            }
            let order = self.number_of_walked(index, key, number);
            self.cold.gtd_canceled.insert(order);
            // Route by the engine the order was FOUND in (the doc's ROUTING note).
            //
            // ⚠ DELIBERATELY UNCLASSIFIED (`OrderCancelIntent::Unspecified`, never `Routine`), and this
            // is the tempting misclassification: an expiry sweep LOOKS like housekeeping. It is
            // FIRE-ONCE — `gtd_canceled` is inserted just above, so a cancel a venue held back to
            // protect its own budget would never be re-offered and the expired order would rest at
            // the venue forever. "Routine" means "safe to shed and re-offer"; this is neither.
            self.engine_mut(index).cancel_order_with_intent(
                key,
                OrderCancelIntent::Unspecified,
                CancelCause::User,
            );
            self.pump_client();
            self.hot.dirty = true;
        }
        // Self-cleaning prune (mirrors `confirm_issued_ms`): keep only order client ids that are still live in
        // some registry — an order that terminalized (the cancel landed) or vanished drops out.
        if !self.cold.gtd_canceled.is_empty() {
            let mut kept = std::mem::take(&mut self.cold.gtd_canceled);
            kept.retain(&mut |order| {
                self.status_of_number(order).is_some_and(|s| s.is_live() && !is_terminal_status(s))
            });
            self.cold.gtd_canceled = kept;
        }
    }

    /// Whether an engine joined, or some registry was written, since [`Self::sweep_gtd_expiry`]'s last walk
    /// (`CoreCold::gtd_writes`): a registration, a modify, a fill or a cancel may have moved the nearest deadline.
    ///
    /// How often: once per GTD sweep timer that comes before the nearest deadline; never per bar, quote, order or fill.
    fn gtd_registries_moved(&self) -> bool {
        let seen = &self.cold.gtd_writes;
        seen.len() != self.hot.extra_engines.len() + 1
            || seen.iter().enumerate().any(|(index, &w)| self.engine(index).registry.writes() != w)
    }

    /// **The safe state, ONCE per core life** (the risk clock's rule, [`Self::clock_stage`]): the first panic halts
    /// every engine and the node floor, keeps its reason as the `fault`, pulls every non-terminal order
    /// (`OrderCancelIntent::RiskOff`) and journals the halt. A REPEAT (a journal that keeps refusing appends, a
    /// boundary task that fails at every pass) only re-asserts `Halted`: a second sweep would re-send, per message,
    /// the cancel of every order whose cancel is still out, and pull the covered closes a halted core sent since
    /// (the margin call's). Nothing reopens a faulted core before a restart (decision
    /// 0302), so the re-assert is a belt, and it journals nothing.
    ///
    /// How often: once per panic of a guarded fold, boundary block or risk-clock stage; the sweep once per core life.
    pub(crate) fn enter_safe_state(&mut self, why: String) {
        if self.cold.safe_state_entered {
            self.hot.engine.trading_state = TradingState::Halted;
            self.cold.node_floor = TradingState::Halted;
            for (_, e) in self.hot.extra_engines.iter_mut() {
                e.trading_state = TradingState::Halted;
            }
            self.refresh_status();
            return;
        }
        self.cold.safe_state_entered = true;
        // Fault-transition visibility. The `fault`
        // field below stays the source of truth for the GUI; this only surfaces it to the log sink.
        tracing::error!(target: "vike_core::core", reason = %why, "entering safe state (trading halted)");
        self.hot.engine.trading_state = TradingState::Halted;
        self.cold.node_floor = TradingState::Halted; // an account-scoped state cannot reopen a faulted core
        if self.cold.fault.is_none() {
            self.cold.fault.with(&mut self.rare, |f| {
                *f = Some(Fault::of(FaultCore::HandlerPanic { panic: why }))
            });
        }
        // best-effort working-order sweep; itself guarded (a poisoned client must not
        // take the loop down with it)
        let keys: Vec<OrderIdKey> = self
            .hot
            .engine
            .registry
            .iter()
            .filter(|(_, mo)| !is_terminal_status(mo.status))
            .map(|(key, _)| key)
            .collect();
        for (_, e) in self.hot.extra_engines.iter_mut() {
            e.trading_state = TradingState::Halted;
        }
        // RISK-OFF, declared: the core has faulted and is pulling its whole book. A venue metering
        // its cancels must not hold ANY of these back — there is no later sweep to retry them.
        let sweep = catch_unwind(AssertUnwindSafe(|| {
            for &key in &keys {
                self.hot.engine.cancel_order_with_intent(
                    key,
                    OrderCancelIntent::RiskOff,
                    CancelCause::User,
                );
            }
            for ei in 0..self.hot.extra_engines.len() {
                let keys: Vec<OrderIdKey> = self.hot.extra_engines[ei]
                    .1
                    .registry
                    .iter()
                    .filter(|(_, mo)| !is_terminal_status(mo.status))
                    .map(|(key, _)| key)
                    .collect();
                for key in keys {
                    self.hot.extra_engines[ei].1.cancel_order_with_intent(
                        key,
                        OrderCancelIntent::RiskOff,
                        CancelCause::User,
                    );
                }
            }
            self.pump_client();
        }));
        if sweep.is_err()
            && let Some(fault) = self.cold.fault.get_mut()
        {
            fault.sweep_panicked = true;
        }
        self.journal_panic_halt();
        self.hot.dirty = true;
        // Every engine reads `Fault` (`trading_status.rs`: the refresh is panic-free by construction).
        self.refresh_status();
    }

    /// **A panic halt is journaled as every trading-state change a replay cannot reproduce is**: one `Snapshot` of
    /// the engines as they now are (`write_snap`, on the engine's clock), so a refold after a crash starts from the
    /// halted engines and denies what the live core denied, instead of folding an order the halt refused. A replay
    /// core does not panic where the live one did, so without it a boot would regenerate such an order as accepted.
    /// Guarded like the sweep: the engines may be inconsistent, and a failed write must not end the core.
    /// NO-OP without a journal. A panic while the journal fence's halt holds is journaled
    /// `Halted` too: the restart restores it, as a panic's halt always is (`JournalFenceHalt::raise`), and a stall's
    /// halt no longer lifts by itself (`journal_stall.rs`).
    ///
    /// How often: once per fault (the safe state's first entry, a publish that panicked).
    pub(crate) fn journal_panic_halt(&mut self) {
        if let Some(fence) = self.cold.journal_fence_halt.get_mut() {
            fence.raise(TradingState::Halted);
        }
        self.hold_journal_halt(JournalHold::HandlerPanicked);
        let now = self.hot.engine.now_ms;
        if catch_unwind(AssertUnwindSafe(|| self.write_snap(now))).is_err()
            && let Some(fault) = self.cold.fault.get_mut()
        {
            fault.snapshot_lost = true;
        }
    }

    /// THE OPT-IN SHUTDOWN SWEEP ([`crate::CoreConfig::cancel_orders_on_shutdown`]): cancel every
    /// resting order on the way out, so a stopped daemon leaves nothing live at the venue.
    ///
    /// Called from the teardown block in `CoreThread::run` and **only** from there, at the one
    /// instant that works: after the final drain (so an order that filled a moment ago is already
    /// terminal and is not pointlessly cancelled) and BEFORE `engine.shutdown()` detaches the
    /// client. It routes through the single order-write path
    /// ([`vike_model::OrderIntent::MassCancel`] via `apply_intent`) rather than walking the registry
    /// itself, for the reason the dead-man sweeps send theirs through it too: mint/route/gate, the
    /// armed conditional books and the held bracket exits are all that path's job, and a second
    /// hand-rolled walk would drift from it. `MassCancel` is ungated by `TradingState`, so this
    /// works from a `Halted` core too — which is the state a crashed strategy leaves behind.
    ///
    /// BEST-EFFORT, and deliberately so. `cancel_batch` is fire-and-forget over each venue's
    /// `ExecutionClientActor` channel; the ACKs would arrive long after we are gone. What IS guaranteed is
    /// DELIVERY: the cancels are queued to the actor before the detach, and the actor's own
    /// teardown drains its channel in order before it returns. Everything here sits inside the
    /// caller's `vike_boot::shutdown::run_with_deadline` budget, which abandons whatever is still in
    /// flight and lets the process exit — a wedged venue delays the stop, it cannot prevent it.
    ///
    /// It cancels; it does NOT flatten. See the config field for why.
    ///
    /// How often: once per core life, at its shutdown, opt-in (`CoreConfig::cancel_orders_on_shutdown`).
    pub(crate) fn cancel_resting_on_shutdown(&mut self) {
        // Count first, over the SAME predicate `enter_safe_state`'s sweep filters on ("this order
        // will not respond to a cancel"). An empty book returns without touching a client, so the
        // flag costs one registry walk and nothing else when there is nothing to do.
        let resting: usize = (0..=self.hot.extra_engines.len())
            .map(|index| {
                self.engine(index)
                    .registry
                    .values()
                    .filter(|mo| !is_terminal_status(mo.status))
                    .count()
            })
            .sum();
        if resting == 0 {
            tracing::info!(
                target: "vike_core::core",
                "shutdown: cancel_orders_on_shutdown is ON and nothing was resting to cancel"
            );
            return;
        }
        // LOUD on purpose: this is a policy the operator opted into, it destroys live venue state,
        // and it is the last thing this process does. A stop that silently cancelled a book would
        // be indistinguishable from the venue pulling it.
        tracing::warn!(
            target: "vike_core::core",
            resting,
            "shutdown: cancelling every resting order (cancel_orders_on_shutdown). \
             POSITIONS ARE NOT CLOSED — this leaves no ORDERS, not a flat book."
        );
        let now = self.hot.config.clock.now_ms();
        // RISK-OFF, declared: this is the LAST thing the process does, so a cancel a venue held
        // back would never be re-offered — the order would simply survive the stop.
        self.apply_intent_with_cancel_intent(
            vike_model::OrderIntent::MassCancel { venue: None, symbol: None, account: None },
            now,
            OrderCancelIntent::RiskOff,
        );
        self.say_watchdog(NoteCoreWatchdog::ShutdownCancelled { resting });
        self.hot.dirty = true;
    }
}
