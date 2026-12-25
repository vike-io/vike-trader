//! The `IbkrTransport` seam over the session: place, modify and cancel an order, read a held position, ask for the
//! open orders and the day's executions.

use super::*;

impl IbkrTransport for IbkrTransportSocket {
    fn place_order(&mut self, order_id: i32, spec: &IbkrOrderSpec, contract: &IbkrContract) {
        if let Some(why) = self.overnight_refusal(spec, contract) {
            tracing::warn!(order_id, %why, "ibkr: order refused before submit_order");
            // The synchronous refusal's carrier, as below: a terminal for the bound order client id.
            let _ = self.tx.send(IbkrInbound::Refused { order_id, why });
            return;
        }
        let ibkr_contract = build_contract(contract);
        if let Some(why) = self.lot_refusal(spec, &ibkr_contract) {
            tracing::warn!(order_id, %why, "ibkr: iceberg refused before submit_order");
            let _ = self.tx.send(IbkrInbound::Refused { order_id, why });
            return;
        }
        let mut ibkr_order = self.order_for(spec, contract);
        if let Some(level) = spec.activation {
            match self.activation_condition(level, spec.action, &ibkr_contract) {
                Ok(condition) => ibkr_order.conditions = vec![condition],
                Err(why) => {
                    tracing::warn!(order_id, %why, "ibkr: trailing order refused before submit_order");
                    // The synchronous refusal's carrier, as below: a terminal for the bound order client id.
                    let _ = self.tx.send(IbkrInbound::Refused { order_id, why });
                    return;
                }
            }
        }
        // Fire-and-forget: updates arrive on the global order_update_stream, not a per-order handle.
        if let Err(e) = self.session.submit_order(order_id, &ibkr_contract, &ibkr_order) {
            tracing::warn!(order_id, error = %e, "ibkr submit_order failed");
            // A refusal before the write, or a write that failed: NOT SENT either way (a failed write put no whole
            // frame on the wire: "What ibapi does"), so the bound order client id gets a terminal `order.not_sent`.
            let why = RefusalIbkrOrder::SubmitWriteFailed { words: e };
            let _ = self.tx.send(IbkrInbound::Refused { order_id, why });
        }
    }

    /// Modify by RE-PLACING the order under its own `order_id`: TWS has no modify verb, it reads a
    /// `placeOrder` with an id it already holds as a modification and answers with an `openOrder` row of the
    /// new terms (`execution::modify::PendingModifies` waits for that row). A write failure is the one thing known
    /// here, and it refuses the modify (non-terminal): unlike `place_order` it must NOT be synthesized as the
    /// order's rejection, because the order is still working at its old terms.
    fn modify_order(
        &mut self,
        order_id: i32,
        spec: &IbkrOrderSpec,
        contract: &IbkrContract,
    ) -> ModifyOutcome {
        if let Some(why) = self.overnight_refusal(spec, contract) {
            return ModifyOutcome::Refused(why, vike_model::RefusalOrderId::VenueCapability);
        }
        let ibkr_contract = build_contract(contract);
        let ibkr_order = self.order_for(spec, contract);
        match self.session.submit_order(order_id, &ibkr_contract, &ibkr_order) {
            Ok(()) => ModifyOutcome::Sent,
            Err(e) => {
                tracing::warn!(order_id, error = %e, "ibkr modify (re-place under the same id) failed");
                ModifyOutcome::Refused(
                    RefusalIbkrOrder::ModifyWriteFailed { words: e },
                    vike_model::RefusalOrderId::NotSent,
                )
            }
        }
    }

    /// The returned per-request subscription is not needed — the resulting `Cancelled` OrderStatus flows through the
    /// global stream. A cancel that could not be written did not take (owner ruling F-5): it is refused in words, as
    /// `modify_order` refuses a modify, and the exec loop answers it with a non-terminal `OrderCancelRejected`. It used
    /// to be `Ok`, so the cancel was reported sent and nothing ever said it was not. NOT SENT: TWS acts on a whole
    /// length-prefixed frame only, and a failed write did not put one on the wire (the module doc's "What ibapi
    /// does").
    fn cancel_order(&mut self, order_id: i32) -> Result<(), RefusalIbkrOrder> {
        // Returned, not logged: the exec loop's `send_cancel` logs it once, with the order client id.
        self.session
            .cancel_order(order_id)
            .map_err(|words| RefusalIbkrOrder::CancelWriteFailed { words })
    }

    /// One bound over the whole read: it holds the exec thread, and `contract_details` waits with no timeout of its own.
    /// One read at a time: while an abandoned one is out this answers at once and writes nothing, so asking again costs a
    /// gateway that does not answer nothing, and a second `positions()` cannot end on the first one's rows (ibapi hands
    /// every live subscription every frame, end marker included).
    fn held_position(&mut self, contract: &IbkrContract) -> Result<f64, String> {
        if self.held_read_out.load(Ordering::SeqCst) > 0 {
            return Err("the last position read has not come back".to_string());
        }
        let out = Settling::hold(&self.held_read_out);
        let (session, asked, account) =
            (Arc::clone(&self.session), build_contract(contract), self.account.clone());
        bounded("the position read of a close that waited", self.held_read_wait, None, move || {
            // Let go before the answer is handed back, so the read behind this one finds it free.
            let _out = out;
            session.held_position(&asked, &account).map_err(IbkrError::DataUnavailable)
        })
        .map_err(|e| e.to_string())
    }

    /// `reqAllOpenOrders`. The rows come back on the global stream (`translate` → `VenueOrder`); the
    /// request's END comes back only on its own subscription, read by a short-lived thread and
    /// released by the pump behind the rows as `SnapshotEnd`. A request that cannot even be written
    /// is reported as an incomplete snapshot, the same way.
    fn request_open_orders(&mut self) {
        match self.session.all_open_orders() {
            Ok(handle) => self.await_end(SnapshotRequest::OpenOrders, handle),
            Err(e) => {
                tracing::warn!(error = %e, "ibkr all_open_orders failed");
                self.markers.push(SnapshotRequest::OpenOrders, false);
            }
        }
    }

    /// `reqExecutions`, scoped to THIS client id: the commission-recovery request of the stranded-fill
    /// sweep (`event_mapper` module doc trap 5) and the second half of the connect-time learning. The
    /// rows (`ExecutionData` + `CommissionAndFeesReport`) arrive on the request's OWN subscription (ibapi 6; 5.x copied
    /// them onto the global stream) and are put on the inbound channel by its waiter, through the same `translate` as the
    /// stream's, before the END is queued; replaying pairs whose fill already emitted is harmless — `EventMapper`'s
    /// `emitted` index drops both halves, and `vike_execution::Engine`'s `seen_trade_ids` is a second net. Its END is
    /// reported like the open orders' (the exec loop ignores the ones it did not wait for).
    fn request_executions(&mut self) {
        let (tx, own) = (
            self.tx.clone(),
            OwnOrders { client_id: self.client_id, account: self.account.clone() },
        );
        let rows = Box::new(move |row| {
            if let Some(inbound) = pump::translate(row, &own) {
                // Receiver gone = the transport is gone; the rest of the reply goes nowhere either.
                let _ = tx.send(inbound);
            }
        });
        match self.session.executions(self.client_id, rows) {
            Ok(handle) => self.await_end(SnapshotRequest::Executions, handle),
            Err(e) => {
                tracing::warn!(client_id = self.client_id, error = %e, "ibkr executions replay failed");
                self.markers.push(SnapshotRequest::Executions, false);
            }
        }
    }

    fn ownership(&self) -> Option<OwnOrders> {
        Some(OwnOrders { client_id: self.client_id, account: self.account.clone() })
    }

    fn next_recv(&mut self, timeout: Duration) -> Option<IbkrInbound> {
        crate::transport::recv_inbound(&self.inbound, timeout)
    }

    fn server_link_broken(&self) -> bool {
        self.server_down.as_ref().is_some_and(|down| down.load(Ordering::Relaxed))
    }
}
