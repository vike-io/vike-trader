//! The order-update pump: the stream drained into `IbkrInbound`s, another client's rows dropped, and each snapshot's
//! end marker released behind its rows.

use super::*;

/// How long the pump waits for an update when nothing else is pending, and while an end marker is
/// waiting for the stream to drain (short: the marker is released at the first empty poll).
const IDLE_POLL: Duration = Duration::from_millis(250);
const DRAIN_POLL: Duration = Duration::from_millis(20);

/// The words of a pump that panicked (decision 0302: a dead thread is noticed): the stream is as dead as a reset.
const PUMP_PANICKED: &str = "the order-update pump panicked (a bug; the log has its message)";

impl InboundReader {
    pub(super) fn run(mut self) {
        // A panic in the pump (a bug in a translation) ends the stream exactly as a terminal error does: the link reads
        // lost and the exec loop latches the venue closed. `AssertUnwindSafe`: only the watch and the lane are touched.
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.pump())).is_err() {
            tracing::error!("ibkr: {PUMP_PANICKED} — the venue is DEAD");
            if let Some(watch) = &self.watch {
                watch.ended(PUMP_PANICKED);
            }
            let _ = self.tx.send(IbkrInbound::StreamDead { reason: PUMP_PANICKED.to_string() });
        }
        let _closing = self.settle.as_ref().map(Settling::hold);
        // The stream first: it holds an `Arc` of ibapi's bus; then the client itself (joins its dispatcher).
        drop(self.updates);
        self.session.close();
        *self.closing.lock().unwrap_or_else(PoisonError::into_inner) = ClosingState::Done;
    }

    pub(super) fn pump(&mut self) {
        while !self.stop.load(Ordering::Acquire) {
            let within = if self.markers.pending() { DRAIN_POLL } else { IDLE_POLL };
            match self.updates.poll(within) {
                Polled::Update(update) => {
                    if let Some(inbound) = translate(*update, &self.own)
                        && self.tx.send(inbound).is_err()
                    {
                        break; // receiver dropped
                    }
                }
                Polled::Notice { code, order_id, message } => {
                    // TWS notice bound to the stream — surface as Error; the mapper drops advisories.
                    if self.tx.send(IbkrInbound::Error { code, order_id, msg: message }).is_err() {
                        break;
                    }
                }
                Polled::Idle => {
                    for (snapshot, complete) in self.markers.take() {
                        if let Some(watch) = self.watch.as_mut() {
                            watch.snapshot(complete, Instant::now());
                        }
                        if self.tx.send(IbkrInbound::SnapshotEnd { snapshot, complete }).is_err() {
                            return;
                        }
                    }
                }
                Polled::Failed(e) => {
                    // TERMINAL transport error (connection reset / shutdown). This backend has no
                    // reconnect, so say exactly that: `StreamDead` latches the venue closed in
                    // `execution::run_execution` and every later submit is refused with a synthetic reject.
                    tracing::error!(error = %e, "ibkr order-update stream terminated — venue is DEAD");
                    if let Some(watch) = &self.watch {
                        watch.ended(&e);
                    }
                    let _ = self.tx.send(IbkrInbound::StreamDead { reason: e });
                    break;
                }
                Polled::Closed => {
                    // Clean end of stream. Also terminal for this transport (nothing re-opens the
                    // subscription), so it degrades the venue exactly like the error arm rather than
                    // leaving the exec loop accepting orders against a pump that has stopped.
                    tracing::error!("ibkr order-update stream closed — venue is DEAD");
                    if let Some(watch) = &self.watch {
                        watch.ended("order-update stream closed");
                    }
                    let _ = self.tx.send(IbkrInbound::StreamDead {
                        reason: "order-update stream closed".to_string(),
                    });
                    break;
                }
            }
            // The link watchdog: the gateway can keep the socket open and the stream quiet while it has no
            // link to IBKR at all. That is as dead as a reset, and it says so the same way.
            if let Some(watch) = self.watch.as_mut()
                && let Some(reason) = watch.step(self.session.connected(), Instant::now())
            {
                tracing::error!(%reason, "ibkr: link watchdog — the venue is DEAD");
                let _ = self.tx.send(IbkrInbound::StreamDead { reason });
                break;
            }
        }
    }
}

/// Translate one ibapi `OrderUpdate` into a normalized `IbkrInbound`. An `OpenOrder` becomes a
/// `VenueOrder` row carrying the identity of its owner and its quantity: whether it is OURS is the exec
/// loop's question ([`IbkrTransport::ownership`]), because `reqAllOpenOrders` answers for every client
/// of the login.
pub(super) fn translate(update: OrderUpdate, own: &OwnOrders) -> Option<IbkrInbound> {
    match update {
        // `reqAllOpenOrders` makes TWS send an `orderStatus` for EVERY client's open order on every
        // connect, and ids are per API client: another client's order whose id equals one of ours must not
        // resolve to our order client id. A message that names ANOTHER client (non-zero, not ours) is dropped here; 0
        // is also what an undecoded field reads, so it is never taken as proof of a stranger (a manual TWS
        // order cannot collide with our ids anyway: they are 0 or negative).
        OrderUpdate::OrderStatus(s) if s.client_id != 0 && s.client_id != own.client_id => None,
        OrderUpdate::ExecutionData(ed)
            if ed.execution.client_id != 0 && ed.execution.client_id != own.client_id =>
        {
            None
        }
        OrderUpdate::OrderStatus(s) => Some(IbkrInbound::OrderStatus(IbkrOrderStatus {
            order_id: s.order_id,
            // ibapi's OrderStatus carries no orderRef; resolve by numeric order_id (bound at submit).
            order_ref: String::new(),
            status: s.status.as_str().to_string(),
            filled: s.filled,
            average_fill_price: s.average_fill_price.unwrap_or(0.0),
            client_id: s.client_id,
            venue_order_id: None,
        })),
        OrderUpdate::ExecutionData(ed) => {
            // Reconstruct the canonical `SYMBOL.EXCHANGE.CURRENCY` from the exec contract.
            let symbol = format!(
                "{}.{}.{}",
                ed.contract.symbol.0, ed.contract.exchange.0, ed.contract.currency.0
            );
            Some(IbkrInbound::ExecutionDetails(IbkrExecutionDetails {
                order_id: ed.execution.order_id,
                order_ref: ed.execution.order_ref,
                exec_id: ed.execution.execution_id,
                symbol,
                side_buy: matches!(ed.execution.side, ExecutionSide::Bought),
                shares: ed.execution.shares,
                price: ed.execution.price,
                // Receive-time epoch-millis (see module docs — exchange fill-time parse deferred).
                ts: vike_model::now_ms(),
                client_id: ed.execution.client_id,
                recoverable: false,
            }))
        }
        OrderUpdate::CommissionAndFeesReport(c) => {
            Some(IbkrInbound::Commission(IbkrCommissionReport {
                exec_id: c.execution_id,
                commission: c.commission_and_fees,
                currency: c.currency,
            }))
        }
        // ibapi 6 keeps the id in one place, `order.order_id`: the order's own id, else the frame's top-level one (5.x's
        // `OrderData::order_id`), as IB's reference decoder reads it.
        OrderUpdate::OpenOrder(od) => Some(IbkrInbound::VenueOrder(IbkrOpenOrder {
            order_id: od.order.order_id,
            order_ref: od.order.order_ref,
            client_id: od.order.client_id,
            account: od.order.account,
            total_qty: od.order.total_quantity,
            status: od.order_state.status.as_str().to_string(),
            filled_qty: od.order.filled_quantity,
            // IB echoes the unset `lmtPrice` of a kind with no limit as 0 (an `MIT` modify reported `Some(0.0)`).
            limit_price: od
                .order
                .limit_price
                .filter(|_| !has_no_limit(order_type_code(od.order.order_type.as_ref()))),
            aux_price: od.order.aux_price,
        })),
        // ibapi 4: TWS binds an order's permanent id to this client's order id. Everything here is
        // keyed on the order client id bound at submit (`order_id` / the order client id in `order_ref`), so the
        // permId changes nothing — dropped, like an advisory the mapper would ignore.
        OrderUpdate::OrderBound(_) => None,
    }
}

/// The IB order types this bridge sends with no `lmtPrice` (`crate::execution::order::map_order_request`; a `TRAIL LIMIT`'s and a
/// `TRAIL LIT`'s limit is the venue's, off its offset, and an `MTL`'s is its first fill's, so they keep what IB echoes).
fn has_no_limit(order_type: &str) -> bool {
    matches!(
        order_type,
        "MKT"
            | "MOC"
            | "STP"
            | "MIT"
            | "TRAIL"
            | "TRAIL MIT"
            | "PEG BEST"
            | "PEG MID"
            | "PEG MKT"
            | "REL"
    )
}
