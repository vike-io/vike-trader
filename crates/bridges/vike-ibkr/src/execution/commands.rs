//! The commands a learning defers and the loop's own command paths: modify, cancel, and their retries once the
//! learning ends.

use super::*;

/// A cancel or modify of an order client id the connection did not know while it was still learning the venue (or between a
/// failed attempt and its retry), kept for ONE retry when the learning ends (the caller has already been told the request
/// was not sent).
pub(super) enum Deferred {
    /// The order's id, and its key in the loop's table.
    Cancel(OrderClientId, OrderIdKey),
    /// `asked` is `(new_qty, new_price, new_trigger_price)`, and `queued_at` the stamp, as `ExecutionClientActorCommand::Modify`
    /// carries them: the retry is refused unsent once the modify waited too long ([`modify`]).
    Modify {
        order: Box<OrderRequest>,
        key: OrderIdKey,
        asked: (Option<f64>, Option<f64>, Option<f64>),
        queued_at: Instant,
    },
}

/// Whether the connection is in the middle of learning the venue.
pub(super) fn still_learning(mapper: &EventMapper) -> bool {
    matches!(mapper.learning(), Learning::OpenOrders | Learning::Executions)
}

/// Whether a [`Deferred`] cancel or modify still has a learning to wait for: one running now, or a FAILED attempt
/// the loop will try again (`retry_left`: `LEARN_RETRY_BACKOFF` is not used up, and the stream lives). Only once the
/// last attempt failed is it given up, so a retry that succeeds 2 s later still finds what waited for it.
pub(super) fn learning_pending(mapper: &EventMapper, retry_left: bool) -> bool {
    still_learning(mapper)
        || (retry_left && mapper.learning() == Learning::Failed && !mapper.ids().stream_dead())
}

/// What [`modify`] did.
pub(super) enum Modified {
    /// No venue order is known for the order client id: nothing was sent, and the caller owes the advisory.
    Unknown,
    /// Sent (its answer is tracked by `PendingModifies`) or refused with an event: nothing more is owed.
    Handled,
}

/// Modify the resting order of `order` in place, and say what became of the request: every outcome but
/// "sent, now waiting for TWS's echo" ends in an event here, and the one that waits is closed by
/// [`crate::execution::modify::PendingModifies`] (confirmed, refused or unconfirmed). Nothing is accepted in silence.
///
/// `asked` is `(new_qty, new_price, new_trigger_price)`. A TRIGGER modify (`ExecutionClient::modify_trigger`, a
/// stop-limit's or a take-profit's trigger) re-places the order with the new `auxPrice` beside the price it moves (or
/// keeps), and its echo is matched on the trigger too; a stop's trigger is its price and rides `new_price`, so a
/// trigger on any other kind is refused with nothing sent.
///
/// `queued_at` is when the modify joined the actor's queue: one older than `vike_bridge_core::exec_actor::MAX_MODIFY_WAIT` is
/// refused unsent in the shared `run_loop`'s words. Asked HERE, the last point before the venue call, because a modify
/// can also wait in this loop's learning wait and in [`Deferred`].
pub(super) fn modify(
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    events: &EventSender,
    order: &OrderRequest,
    key: OrderIdKey,
    asked: (Option<f64>, Option<f64>, Option<f64>),
    queued_at: Instant,
) -> Modified {
    use vike_model::RefusalOrderId::{ModifyRefused, NotSent, VenueCapability};
    let (new_qty, new_price, new_trigger) = asked;
    // The order's text, for the log lines alone.
    let sessions = Arc::clone(mapper.ids().sessions());
    let order_client_id = sessions.display(key);
    let refuse = |why: &dyn ErrorEnum, refusal: RefusalOrderId| {
        let _ = events.blocking_send(modify_refused(key, refusal, why, modify_answer_time(None)));
    };
    if let Some(why) = too_old_to_modify(queued_at) {
        refuse(&why, NotSent);
        return Modified::Handled;
    }
    if mapper.ids().stream_dead() {
        tracing::error!(
            order_client_id = %order_client_id,
            "ibkr: CANNOT MODIFY — the order-update stream is dead; modify it in TWS."
        );
        // Non-terminal and true: the request was NOT sent (a cancel in this state says the same).
        refuse(&RefusalIbkrOrder::ModifyStreamDead, NotSent);
        return Modified::Handled;
    }
    let Some(order_id) = mapper.ids().order_id_of(key) else {
        return Modified::Unknown;
    };
    match typed_contract_of_user_name(&order.symbol) {
        Ok(contract) => {
            // A stop's price is its trigger (`aux_price` at TWS); every other kind, a stop-limit included, moves its
            // limit price (`vike_model::modified_price_is_trigger`, the field the order's FSM moves too).
            let is_stop = vike_model::modified_price_is_trigger(&order.order_type);
            if matches!(order.order_type, OrderType::Market) {
                refuse(&RefusalIbkrOrder::ModifyMarket, ModifyRefused);
                return Modified::Handled;
            }
            // The re-place would restate the adjustment as it was asked, and IB may already have made it.
            if order.adjust.is_some() {
                refuse(&RefusalIbkrOrder::ModifyAdjustableStop, VenueCapability);
                return Modified::Handled;
            }
            // A modify RE-PLACES the whole order, so every term must be known and expressible. Only a limit, a
            // stop, a stop-limit and a take-profit are (`map_order_request` builds a market-to-limit too, but its
            // limit is the venue's, set by its first fill), and an order the engine rebuilt from a venue status
            // report (`OrderRecord::from_status_report`: restored or adopted) holds only the terms the venue's row
            // stated (`crate::reconcile`'s order-report parsers; a Client Portal row states a limit's price alone), so
            // a term the row did not state would go out missing (a stop-limit's or a take-profit's trigger is
            // re-sent as it was). A take-profit with no limit (IB's `MIT`) has its trigger alone. Refused, in words,
            // with nothing sent.
            // Its real time in force is the engine's to guard before it gets here
            // (`vike_execution::Engine`'s `modify_order`).
            let before_price = if is_stop { order.trigger_price } else { order.price };
            let known = |p: Option<f64>| p.is_some_and(f64::is_finite);
            let market_if_touched =
                order.order_type == OrderType::TakeProfit && order.price.is_none();
            let terms_known = match order.order_type {
                OrderType::Limit | OrderType::Stop => known(before_price),
                OrderType::StopLimit => known(before_price) && known(order.trigger_price),
                OrderType::TakeProfit => {
                    (market_if_touched || known(before_price)) && known(order.trigger_price)
                }
                _ => false,
            };
            if !terms_known {
                tracing::error!(
                    order_client_id = %order_client_id,
                    order_type = ?order.order_type,
                    "ibkr: CANNOT MODIFY — this order's terms are not fully known to the platform"
                );
                // A kind modified here but missing its terms is the order's own reason; any other kind is a capability.
                let refusal = match order.order_type {
                    OrderType::Limit | OrderType::Stop | OrderType::StopLimit => ModifyRefused,
                    OrderType::TakeProfit => ModifyRefused,
                    _ => VenueCapability,
                };
                // The words of every kind but a stop-limit and a take-profit are the ones operators have read since
                // before the stop-limit was modifiable, byte for byte (`tests/ibkr_modify.rs` pins them).
                // The same words for a capability carry the variant that says nothing was sent.
                let kind = format!("{:?}", order.order_type);
                let capability = refusal == VenueCapability;
                let why = if order.order_type == OrderType::StopLimit {
                    RefusalIbkrOrder::ModifyStopLimitTermsUnknown
                } else if order.order_type == OrderType::MarketToLimit {
                    RefusalIbkrOrder::ModifyMarketToLimit
                } else if order.order_type == OrderType::TakeProfit {
                    RefusalIbkrOrder::ModifyTakeProfitTermsUnknown
                } else if before_price.is_none() && capability {
                    RefusalIbkrOrder::ModifyTermsUnknownRestoredNotSent { kind }
                } else if before_price.is_none() {
                    RefusalIbkrOrder::ModifyTermsUnknownRestored { kind }
                } else if capability {
                    RefusalIbkrOrder::ModifyTermsUnknownNotSent { kind }
                } else {
                    RefusalIbkrOrder::ModifyTermsUnknown { kind }
                };
                refuse(&why, refusal);
                return Modified::Handled;
            }
            if new_trigger.is_some()
                && !matches!(order.order_type, OrderType::StopLimit | OrderType::TakeProfit)
            {
                let why = RefusalIbkrOrder::ModifyNoTrigger { kind: order.order_type.to_string() };
                refuse(&why, VenueCapability);
                return Modified::Handled;
            }
            // A market-if-touched has no limit for `new_price` to move (`vike_model::modified_price_is_trigger` says a
            // take-profit's price is its limit): setting one would send it as a limit-if-touched. Its trigger moves
            // with a trigger modify.
            if market_if_touched && new_price.is_some() {
                refuse(&RefusalIbkrOrder::ModifyMarketIfTouchedLimit, VenueCapability);
                return Modified::Handled;
            }
            // Rebuild the spec from the (possibly resized/repriced) order: `new_price` lands where `is_stop` says,
            // an explicit trigger on the trigger (`vike_model::modified_order`).
            let mut modified = vike_model::modified_order(order, new_qty, new_price, new_trigger);
            // A release IB holds whose time has passed is live already: the re-place goes WITHOUT its `goodAfterTime`.
            if modified.release.is_some_and(|r| r.at <= vike_model::now_ms()) {
                modified.release = None;
            }
            let requested_price = if is_stop { modified.trigger_price } else { modified.price };
            let spec =
                match map_order_request(&modified, key, mapper.ids().sessions(), &contract, 1) {
                    Ok(spec) => spec,
                    // shortcut: a missing term (a GTD's expiry) reads as a capability, until a reader needs the split.
                    Err(why) => {
                        refuse(&why, VenueCapability);
                        return Modified::Handled;
                    }
                };
            // Kept BEFORE the write: TWS's echo can beat the line after it.
            let mut pending = PendingModify::new(
                order_id,
                (order.qty, before_price),
                (modified.qty, requested_price),
                is_stop,
            );
            if let Some(t) = new_trigger {
                pending = pending.with_trigger(order.trigger_price, t);
            }
            // An earlier modify of this order still waiting for TWS: this one is refused, NOT written.
            if let Some(refused) = mapper.note_modify_key(key, pending) {
                let _ = events.blocking_send(refused);
                return Modified::Handled;
            }
            // Marked while it is sent (`sending`): a panic inside leaves it of unknown outcome, which the dead exec
            // thread answers.
            let outcome = sending(Sending::Modify(key), || {
                transport.modify_order(order_id, &spec, &contract)
            });
            match outcome {
                // The venue answers by re-sending the order; `PendingModifies` closes the request.
                ModifyOutcome::Sent => {}
                ModifyOutcome::Acknowledged { venue_order_id } => {
                    mapper.take_modify_key(key);
                    mapper.modify_acknowledged_key(key, order_id, modified.qty, requested_price);
                    let answer = Event::OrderModified(OrderModified {
                        order_client_id: key,
                        venue_order_id: Some(venue_order_id.into()),
                        new_qty: Some(modified.qty),
                        new_price: requested_price,
                        new_trigger_price: new_trigger,
                        timestamp: vike_bridge_core::rest::modify_answer_time(None),
                    });
                    let _ = events.blocking_send(answer);
                }
                // NOT SENT, the venue's refusal, or OUTCOME UNKNOWN (decision 0303): the backend's id.
                ModifyOutcome::Refused(reason, refusal) => {
                    mapper.take_modify_key(key);
                    tracing::error!(order_client_id = %order_client_id, %reason, "ibkr: CANNOT MODIFY — the modify was refused");
                    refuse(&reason, refusal);
                }
            }
        }
        // A modify whose symbol does not name one contract keeps the RESTING order exactly as it is, and
        // says so: the caller believes the order was repriced. Non-terminal: the order is still live at IB.
        Err(why) => {
            tracing::error!(
                order_client_id = %order_client_id,
                symbol = %order.symbol,
                reason = %why,
                "ibkr: CANNOT MODIFY — the symbol does not name one contract; the \
                 resting order is UNCHANGED"
            );
            refuse(&RefusalIbkrOrder::ModifyContractNotOne { why: Box::new(why) }, NotSent);
        }
    }
    Modified::Handled
}

/// What the host taught ([`Taught`]) reaches the mapper: each order's symbol, and a restored order this connection does
/// not hold is bound when the venue still lists it ([`IbkrTransport::locate_restored`]: the cpapi backend; the socket
/// learns its orders at the connect). The loop's head calls it, and so does a cancel or modify of an order client id not known yet,
/// which may have been sent right behind a teaching this turn's head did not see.
pub(super) fn absorb_taught(
    taught: &Taught,
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    events: &EventSender,
) {
    let mut unbound = Vec::new();
    for (key, symbol) in taught.take() {
        mapper.register_symbol_key(key, &symbol);
        if mapper.ids().order_id_of(key).is_none() {
            // The transport finds it in the venue's list by the text the venue holds.
            unbound.push(String::from(mapper.ids().sessions().render(key)));
        }
    }
    if unbound.is_empty() {
        return;
    }
    for (order_id, order_client_id) in transport.locate_restored(&unbound) {
        // A restored order is no submit of this connection's: no accept is made for it, so it names no id.
        for event in mapper.rebind_open_order_ref(order_id, &order_client_id, None) {
            let _ = events.blocking_send(event);
        }
    }
}

/// Send the cancel of `order_client_id` (`order_id` on this connection), or say how it did not end in a cancel: the
/// transport's typed refusal ([`IbkrTransport::cancel_order`]) is a non-terminal `OrderCancelRejected` that says NOT
/// SENT, the venue's refusal or OUTCOME UNKNOWN by its outcome ([`RefusalIbkrOrder::refusal`], decision 0303; the
/// backend reads an unknown one back, nothing sends it again). The end that answers it is not held for IB's words
/// (`EventMapper::note_cancel_sent`), and a written cancel is one a stream that dies before IB answers leaves unknown
/// (`EventMapper::note_cancel_written`).
pub(super) fn send_cancel(
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    events: &EventSender,
    order_client_id: &OrderClientId,
    key: OrderIdKey,
    order_id: i32,
) {
    mapper.note_cancel_sent(order_id);
    // Marked while it is sent (`sending`): a panic inside leaves it of unknown outcome, which the dead exec thread
    // answers.
    let sent = sending(Sending::Cancels(vec![key]), || transport.cancel_order(order_id));
    match sent {
        Ok(()) => mapper.note_cancel_written(order_id),
        Err(err) => {
            tracing::error!(
                order_client_id = order_client_id.as_str(),
                order_id,
                %err,
                "ibkr: the cancel did not end in a cancel"
            );
            let _ = events.blocking_send(cancel_refused(key, err.refusal(), err));
        }
    }
}

/// The ONE retry of the cancels and modifies [`Deferred`] while the connection learned the venue, once that is
/// over: an order the venue still held is known now. Nothing is sent twice for an order that became known and
/// was cancelled in between (the second cancel of a gone order is the usual unknown-order advisory). A failed
/// attempt with a retry left is not over ([`learning_pending`]): what waited is kept for the retry, and given up
/// (with an `error!`; its caller had the advisory when it was deferred) only once the last attempt failed.
pub(super) fn retry_deferred(
    mapper: &mut EventMapper,
    transport: &mut dyn IbkrTransport,
    events: &EventSender,
    deferred: &mut Vec<Deferred>,
    retry_left: bool,
) {
    if deferred.is_empty() || learning_pending(mapper, retry_left) {
        return;
    }
    let learned = mapper.learning() == Learning::Done;
    for d in std::mem::take(deferred) {
        match d {
            Deferred::Cancel(order_client_id, key) => {
                if !learned {
                    tracing::error!(
                        order_client_id = %order_client_id,
                        "ibkr: the cancel of this order was not retried: the connection never learned the \
                         venue's open orders; cancel it in TWS"
                    );
                } else if mapper.ids().stream_dead() {
                    tracing::error!(order_client_id = %order_client_id, "ibkr: the deferred cancel was not sent: the stream is dead");
                } else if let Some(order_id) = mapper.ids().order_id_of(key) {
                    tracing::info!(order_client_id = %order_client_id, order_id, "ibkr: retrying a cancel deferred during the learning");
                    send_cancel(mapper, transport, events, &order_client_id, key, order_id);
                } else {
                    tracing::info!(
                        order_client_id = %order_client_id,
                        "ibkr: a cancel deferred during the learning: the venue does not hold the order \
                         (it finished); nothing to cancel"
                    );
                }
            }
            Deferred::Modify { order, key, asked, queued_at } => {
                if !learned {
                    tracing::error!(
                        order_client_id = %mapper.ids().sessions().display(key),
                        "ibkr: the modify of this order was not retried: the connection never learned the \
                         venue's open orders; modify it in TWS"
                    );
                } else if let Modified::Unknown =
                    modify(mapper, transport, events, &order, key, asked, queued_at)
                {
                    tracing::info!(
                        order_client_id = %mapper.ids().sessions().display(key),
                        "ibkr: a modify deferred during the learning: the venue does not hold the order"
                    );
                }
            }
        }
    }
}
