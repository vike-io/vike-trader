//! The `IbkrTransport` seam over the Client Portal Gateway's REST calls: place, modify and cancel an order, read a
//! held position, the open-orders and executions snapshots, and the pump's inbound.

use super::*;

impl IbkrTransport for IbkrTransportCpapi {
    /// Every portfolio page, as a reconcile pass reads them. A contract this backend cannot pin reads nothing.
    fn held_position(&mut self, contract: &IbkrContract) -> Result<f64, String> {
        let Some(conid) = self.resolve_conid(contract).con_id else {
            return Err(format!("no contract id is known for {}", contract.symbol));
        };
        let rows = crate::reconcile::cpapi::collect_position_pages(
            |page| self.rest.positions(page).map(|v| v.to_string()).map_err(|e| e.msg),
            conid,
            &contract.symbol,
        )?;
        Ok(rows.iter().map(|row| row.qty).sum())
    }

    fn place_order(&mut self, order_id: i32, spec: &IbkrOrderSpec, contract: &IbkrContract) {
        let held_until = Instant::now() + PLACE_HOLD;
        // Record order client id→numeric so inbound (carrying cOID) recovers the numeric order_id.
        self.numbering.lock().unwrap().map.insert(spec.order_ref.clone(), order_id);
        let resolved = self.resolve_conid(contract);
        let body = match order_json(spec, &resolved) {
            Ok(body) => body,
            Err(why) => {
                self.reject(order_id, why);
                return;
            }
        };
        // The contract-id search above may have spent the hold: nothing has been sent yet.
        if !next_call_fits(Instant::now(), held_until) {
            self.reject(
                order_id,
                RefusalIbkrOrder::CpapiPostOutOfHold { hold_s: PLACE_HOLD.as_secs() },
            );
            return;
        }
        let mut response = match self.rest.place(&body) {
            Ok(v) => v,
            Err(e) => {
                self.place_failed(order_id, &spec.order_ref, &e);
                return;
            }
        };
        // Bounded reply-confirmation loop (see module doc's MAX_REPLY_HOPS). The live gateway
        // returns a CHAIN of confirm questions (price-constraint → no-market-data → …), each
        // answered reply yielding the next, until a terminal row with `order_id`/`order_status`.
        // Every answer is parsed, the last reply's included.
        let mut replies = 0;
        loop {
            match parse_place_response(&response) {
                PlaceOutcome::Accepted { order_id: gw_id, order_status } => {
                    // Capture the gateway's own order id: cancel/modify must address the order by IT,
                    // not our allocated numeric (the gateway rejects the numeric as "doesn't exist").
                    self.numbering.lock().unwrap().gw.insert(order_id, gw_id.clone());
                    // The row's own word decides (IB-7): a WORKING word (PreSubmitted/Submitted in the capture) is the
                    // accept, emitted directly as that status. Any other (a fill, an end, a word nobody documents, or
                    // none) is no accept this bridge may claim: the order is of unknown state, and the one resync reads it
                    // (its open-order row accepts it, its execution books the fill). The WS 'sor' stream may also deliver
                    // a status; a duplicate accept is a no-op transition in the exec FSM. order_id 0 + order client id →
                    // numbered to our numeric by `next_recv`, exactly like the WS path. The accept names the order by
                    // the gateway's id, "The order ID assigned to your order ticket by IB" (IBKR's Web API schema).
                    match order_status.filter(|w| OrderStatusKind::from_ibkr(w).is_active()) {
                        Some(status) => {
                            let _ = self.tx.send(IbkrInbound::OrderStatus(IbkrOrderStatus {
                                order_id: 0,
                                order_ref: spec.order_ref.clone(),
                                status,
                                filled: 0.0,
                                average_fill_price: 0.0,
                                venue_order_id: Some(gw_id),
                                ..Default::default()
                            }));
                        }
                        None => self.place_unknown(
                            order_id,
                            &spec.order_ref,
                            &format!(
                                "the gateway numbered the order but its row states no working status: {}",
                                response
                            ),
                        ),
                    }
                    return;
                }
                PlaceOutcome::Rejected { reason } => {
                    self.reject(order_id, RefusalIbkrOrder::CpapiPlaceRefused { words: reason });
                    return;
                }
                PlaceOutcome::Unrecognized { answer } => {
                    self.place_unknown(
                        order_id,
                        &spec.order_ref,
                        &format!("a 2xx answer this bridge cannot read: {answer}"),
                    );
                    return;
                }
                // The gateway places nothing while a question is unanswered, so this order was not placed.
                PlaceOutcome::NeedsReply { .. } if replies == MAX_REPLY_HOPS => {
                    self.reject(order_id, RefusalIbkrOrder::CpapiReplyHopsExceeded);
                    return;
                }
                PlaceOutcome::NeedsReply { reply_id } => {
                    // An unanswered question places nothing, so a reply that could not end in time is not sent.
                    if !next_call_fits(Instant::now(), held_until) {
                        self.reject(
                            order_id,
                            RefusalIbkrOrder::CpapiReplyOutOfHold { hold_s: PLACE_HOLD.as_secs() },
                        );
                        return;
                    }
                    replies += 1;
                    response = match self.rest.reply(&reply_id, true) {
                        Ok(v) => v,
                        Err(e) => {
                            self.place_failed(order_id, &spec.order_ref, &e);
                            return;
                        }
                    };
                }
            }
        }
    }

    fn cancel_order(&mut self, order_id: i32) -> Result<(), RefusalIbkrOrder> {
        // cpapi addresses the order by the GATEWAY's own id (captured at accept in `place_order`, or
        // read off the order list), never by our numeric: live-verified, cancelling by the numeric
        // fails with "OrderID N doesn't exist"; by the gateway id it succeeds. No such id = NOT sent.
        let Some(key) = self.gateway_key(order_id) else {
            return Err(RefusalIbkrOrder::CpapiCancelNoGatewayId);
        };
        // The gateway's `{"msg":"Request was submitted",..}` (the live ack) TOOK the cancel and is not the order's end
        // (IB: it "does not report whether the cancellation can or will ultimately be enacted"), and an outcome it did not
        // state (a timeout, a 5xx, a lost or unreadable reply) may have cancelled it: both are read back by the order list
        // (`read_cancels_back`), never sent again. A refusal it states (a 4xx, or an `error` in a 2xx
        // body: a 2xx with one used to be taken for an ack) and a send that provably never left keep the order live.
        let answer = match self.rest.cancel(key.as_str()) {
            // A 2xx's own refusal: the venue's.
            Ok(v) => match stated_error(&v) {
                Some(why) => Err(RefusalIbkrOrder::CpapiCancelRefused { words: why.to_string() }),
                None => Ok(()),
            },
            Err(e) if e.code == E_TIMEOUT_AMBIGUOUS => {
                Err(RefusalIbkrOrder::CpapiCancelUnknown { key: key.to_string(), words: e.msg })
            }
            Err(e) if e.code == 0 => Err(RefusalIbkrOrder::CpapiCancelNotSent { words: e.msg }),
            // The message is already the gateway's `{"error": …}` sentence (`body_summary`), never its body.
            Err(e) => Err(RefusalIbkrOrder::CpapiCancelRefusedCoded { code: e.code, words: e.msg }),
        };
        let taken_or_unknown =
            matches!(answer, Ok(()) | Err(RefusalIbkrOrder::CpapiCancelUnknown { .. }));
        if taken_or_unknown {
            self.cancels_out.insert(order_id, CANCEL_READS);
            self.resync_after(CANCEL_READ_AFTER);
        }
        answer
    }

    /// Modify through the gateway's modify endpoint, addressed by the GATEWAY's order id. Every answer is
    /// explicit: the reply is read with the place-order reply grammar (the endpoint answers in the same
    /// shapes): its success naming this order in a working status is `Acknowledged` only when the order list then shows
    /// the asked terms ([`IbkrTransportCpapi::lists_terms`]: a LIMIT's price and size, the one kind a row states), else
    /// `Refused` OUTCOME UNKNOWN; any other answer is `Refused` WITH words ([`modify_outcome_of`]). A failed call is
    /// `Refused` too, by its outcome: one whose outcome the gateway did not state is read back the same way and is
    /// `Acknowledged` only when the order list shows the asked terms. ⚠ The modify reply's shape is IBKR's documentation, not a capture (the live cpapi smoke
    /// places and cancels only), and a confirmation question is not answered here: it refuses, naming the question,
    /// instead of guessing yes.
    fn modify_order(
        &mut self,
        order_id: i32,
        spec: &IbkrOrderSpec,
        contract: &IbkrContract,
    ) -> ModifyOutcome {
        use vike_model::RefusalOrderId::{NotSent, OutcomeUnknown, VenueCapability, VenueRefused};
        let Some(key) = self.gateway_key(order_id) else {
            return ModifyOutcome::Refused(RefusalIbkrOrder::CpapiModifyNoGatewayId, NotSent);
        };
        let resolved = self.resolve_conid(contract);
        let body = match order_json(spec, &resolved) {
            Ok(body) => body,
            Err(why) => return ModifyOutcome::Refused(why, VenueCapability),
        };
        let response = match self.rest.modify(key.as_str(), &body) {
            Ok(v) => v,
            // OUTCOME UNKNOWN (a timeout, a 5xx, a lost or unreadable reply): the modify may have been applied, so the
            // order is read back by our order client id, and only a listing of the asked terms makes it a modify
            // (decision 0303). Never sent again.
            Err(e) if e.code == E_TIMEOUT_AMBIGUOUS => {
                tracing::warn!(order_id, key = %key, error = %e.msg, "cpapi modify outcome UNKNOWN: reading the order back");
                if self.lists_terms(spec, &resolved) {
                    return ModifyOutcome::Acknowledged { venue_order_id: key };
                }
                return ModifyOutcome::Refused(
                    RefusalIbkrOrder::CpapiModifyUnknown { key: key.to_string(), words: e.msg },
                    OutcomeUnknown,
                );
            }
            Err(e) => {
                tracing::warn!(order_id, key = %key, error = %e.msg, "cpapi modify failed");
                return if e.code == 0 {
                    ModifyOutcome::Refused(
                        RefusalIbkrOrder::CpapiModifyNotSent { words: e.msg },
                        NotSent,
                    )
                } else {
                    ModifyOutcome::Refused(
                        RefusalIbkrOrder::CpapiModifyRefusedCoded { code: e.code, words: e.msg },
                        VenueRefused,
                    )
                };
            }
        };
        match modify_outcome_of(&response, &key) {
            // The reply's working word is the ORDER's, which it held before the modify too: the asked terms are the
            // order's only once the order list shows them. Otherwise the outcome stays unknown, never sent again.
            ModifyOutcome::Acknowledged { .. } if !self.lists_terms(spec, &resolved) => {
                ModifyOutcome::Refused(RefusalIbkrOrder::CpapiModifyUnconfirmed, OutcomeUnknown)
            }
            outcome => outcome,
        }
    }

    fn request_open_orders(&mut self) {
        let list = self.read_open_orders();
        // Each listed row's status word, by our numeric id: what a cancel in doubt is read back by.
        let words = list.as_ref().map(|v| {
            for inbound in decode_open_orders(v) {
                let _ = self.tx.send(self.number_inbound(inbound));
            }
            // The rows just numbered carry the gateway's own id: a cancel of a resynced order addresses it.
            let mut n = self.numbering.lock().unwrap();
            let Numbering { map, gw, .. } = &mut *n;
            for (order_client_id, id) in gateway_order_ids(v) {
                if let Some(&numeric) = map.get(&order_client_id) {
                    gw.entry(numeric).or_insert(id);
                }
            }
            order_status_words(v)
                .into_iter()
                .filter_map(|(order_client_id, word)| Some((*map.get(&order_client_id)?, word)))
                .collect::<HashMap<i32, String>>()
        });
        self.read_cancels_back(words.as_ref());
        if let Ok(v) = self.rest.executions() {
            for inbound in decode_executions(&v) {
                let _ = self.tx.send(self.number_inbound(inbound));
            }
        }
    }

    /// The restored orders the order list still names, each numbered (a synthetic id, as a resync numbers an order client id
    /// it never placed) with the gateway's own id kept for its cancel and modify. A row with no `orderId` is left
    /// unbound, and so is every order when the list cannot be read: a cancel of one is refused, nothing sent.
    fn locate_restored(&mut self, order_client_ids: &[String]) -> Vec<(i32, String)> {
        let Some(v) = self.read_open_orders() else {
            tracing::warn!(
                orders = order_client_ids.len(),
                "cpapi: the order list could not be read, so the restored orders are not bound here: a \
                 cancel or modify of one is refused and nothing is sent"
            );
            return Vec::new();
        };
        let mut n = self.numbering.lock().unwrap();
        let Numbering { map, gw, synth_next } = &mut *n;
        gateway_order_ids(&v)
            .into_iter()
            .filter(|(order_client_id, _)| order_client_ids.contains(order_client_id))
            .map(|(order_client_id, id)| {
                let numeric = numeric_for(map, synth_next, &order_client_id);
                gw.entry(numeric).or_insert(id);
                (numeric, order_client_id)
            })
            .collect()
    }

    fn next_recv(&mut self, timeout: Duration) -> Option<IbkrInbound> {
        crate::transport::recv_inbound(&self.inbound, timeout)
            .map(|inbound| self.number_inbound(inbound))
    }
}
