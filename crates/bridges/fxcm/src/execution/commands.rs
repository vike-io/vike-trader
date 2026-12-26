//! The pieces the run loop's command arms share: a first order's subscription, a resting order's cancel and edit, a modify's stale answer and lost-reply settle, the venue's rate echo.

use super::budget::MODIFY_REREAD_PAUSE;
use super::*;
use crate::refusals::RefusalFxcmOrder;
use vike_errors::ErrorEnum;

/// **Whether and how an order makes its instrument tradable first**, with whether the shim was ASKED (so the caller
/// logs a failure once, not at every remembered refusal). A CLOSE (`reduce_only`) never subscribes and never pays a
/// round trip; a session that cannot subscribe at all (`cannot_subscribe`: an older shim, a connection that is not
/// `Demo`) answers a `transient` note without asking; otherwise `ask` runs once per instrument per session
/// ([`crate::instrument::subscription::ensure`]).
pub(super) fn ensure_for_order(
    reduce_only: bool,
    cannot_subscribe: Option<&str>,
    instrument: &str,
    subscribed: &mut crate::instrument::subscription::Attempts,
    ask: impl FnOnce() -> Result<(), crate::instrument::subscription::Failure>,
) -> (Option<crate::instrument::subscription::Failure>, bool) {
    if reduce_only {
        return (None, false);
    }
    if let Some(gap) = cannot_subscribe {
        let why = crate::refusals::RefusalFxcmSubscribe::CannotItself {
            instrument: instrument.to_string(),
            gap: gap.to_string(),
        };
        return (Some(crate::instrument::subscription::Failure { why, transient: true }), false);
    }
    let mut asked = false;
    let result =
        crate::instrument::subscription::ensure(subscribed, instrument, Instant::now(), || {
            asked = true;
            ask()
        });
    (result.err(), asked)
}

/// What one placement came to: the order, or `(what the failure was, the refusal, what a later lookup needs)`; a
/// failure sent with an UNKNOWN outcome is `RefusalOrderId::OutcomeUnknown`. The refusal is boxed, as in
/// `crate::execution::exit`'s `ExitBindFailure` (`clippy::result_large_err`).
pub(super) type Placement =
    Result<PlacedOrder, (RefusalOrderId, Box<RefusalFxcmOrder>, Option<PendingLookup>)>;

/// A close's or an exit's failure (`(sent with an UNKNOWN outcome, the refusal)`, the shape `crate::execution::close`
/// and `crate::execution::exit` answer in) as a placement's: OUTCOME UNKNOWN, else [`definite_failure`]'s.
pub(super) fn leg_failure(unknown: bool, why: &RefusalFxcmOrder) -> RefusalOrderId {
    if unknown {
        RefusalOrderId::OutcomeUnknown
    } else {
        definite_failure(why, RefusalOrderId::VenueRefused)
    }
}

/// **The catalog id of a DEFINITE failure `why` whose answer is otherwise `refused`** (the venue's refusal, a modify's):
/// NOT SENT when `why` declares it (a read before the send, no shim, the shim's refusal before the send, a leg the time
/// bound left untried), so the id never says the venue refused what was never sent.
pub(super) fn definite_failure(why: &RefusalFxcmOrder, refused: RefusalOrderId) -> RefusalOrderId {
    if why.id().failure_outcome() == vike_utility::errors::FailureOutcome::NotSent {
        RefusalOrderId::NotSent
    } else {
        refused
    }
}

/// **The reason an instrument could not be subscribed rides on the refusal of an order the venue then refuses.** An
/// unknown outcome of the subscription (`note.transient`: no answer, an unreadable table, a shim too old to ask, a
/// connection that is not `Demo`) lets the order go to the venue, whose own lookup judges the row; when it is refused
/// (a DEFINITE refusal) the words say why the bridge did not subscribe it either. An accepted order, an order
/// whose own outcome is unknown (nothing was refused) and a definite subscription failure (it ended the order
/// before any placement, in its own words) are left exactly as they are. An order the venue refused carries
/// `WithSubscriptionNote`, one never sent `WithSubscriptionNoteNotSent`: the same words, the outcome `refusal`'s.
pub(super) fn with_subscription_note(
    note: Option<&crate::instrument::subscription::Failure>,
    outcome: Placement,
) -> Placement {
    match (note, outcome) {
        (Some(note), Err((refusal, why, lookup)))
            if note.transient && refusal != RefusalOrderId::OutcomeUnknown =>
        {
            let note = note.why.clone();
            let why = Box::new(if refusal == RefusalOrderId::VenueRefused {
                RefusalFxcmOrder::WithSubscriptionNote { why, note }
            } else {
                RefusalFxcmOrder::WithSubscriptionNoteNotSent { why, note }
            });
            Err((refusal, why, lookup))
        }
        (_, outcome) => outcome,
    }
}

/// **Why a cancel or a modify of `order_client_id` finds nothing to act on.** The exec thread keeps a row only for an order it
/// placed that has not ended, so the answer covers three cases it cannot tell apart: never placed here (another
/// client, an earlier session), already ended (filled, cancelled), and REMOVED BY THE VENUE. The last is the one a
/// bracket meets: a trade's stop and take-profit are one OCO pair at FXCM, so the venue deletes the other exit when
/// one fires, and the core's own OCO cancel of that sibling arrives after the row is gone. The sentence says so
/// instead of reading as a fault (the reply is a NON-terminal `OrderCancelRejected`, which the FSM drops on an
/// order that has ended).
pub(super) fn no_resting_order(order_client_id: &OrderClientId) -> RefusalFxcmOrder {
    RefusalFxcmOrder::NoRestingOrder { order_client_id: order_client_id.to_string() }
}

/// Why a cancel or a modify of the order keyed `key` (its text in `sessions`, the words') finds nothing to act on: when a
/// gatewayhub restart's re-teaching named the order and what reaching it needs could not be rebuilt (`unbuilt`,
/// [`adopt_taught`]), THAT reason, since the order may still rest at the venue; otherwise [`no_resting_order`]'s three
/// cases.
pub(super) fn nothing_to_act_on(
    unbuilt: &OrderKeyIndex<String>,
    key: OrderIdKey,
    sessions: &OrderSessions,
) -> RefusalFxcmOrder {
    let order_client_id = &sessions.render(key);
    match unbuilt.get(key) {
        Some(why) => RefusalFxcmOrder::Unbuilt {
            order_client_id: order_client_id.to_string(),
            why: why.clone(),
        },
        None => no_resting_order(order_client_id),
    }
}

/// Cancel a resting order that is no exit (an entry): `delete` (the shim's `forex_connect_delete_order`) with the ids `placed` holds,
/// the outcome in the venue's words. A failed or unknown cancel must not vanish (audit A2): every outcome is one event,
/// and an order held nowhere is refused in [`nothing_to_act_on`]'s words. A confirmed cancel drops both bookkeeping rows:
/// a cancelled order has nothing left to cancel and can produce no further envelope. Any other answer keeps them
/// ([`cancel_not_done`], [`already_gone`]). The order is the one keyed `key` (its words' text in `routes`' table).
pub(super) fn cancel_resting(
    placed: &mut OrderKeyIndex<PlacedOrder>,
    routes: &mut RouteTable,
    unbuilt: &OrderKeyIndex<String>,
    key: OrderIdKey,
    delete: impl FnOnce(&PlacedOrder) -> Result<OrderCancelAck, FxcmError>,
) -> Event {
    let Some(p) = placed.get(key) else {
        return cancel_not_done(
            key,
            RefusalOrderId::NotSent,
            nothing_to_act_on(unbuilt, key, &routes.sessions),
        );
    };
    match delete(p) {
        Err(e) => return cancel_not_done(key, e.refusal(), e.refused()),
        Ok(OrderCancelAck::AlreadyGone) => return already_gone(key),
        Ok(_) => {}
    }
    if let Some(p) = placed.remove(key) {
        routes.remove(&p.order_id);
    }
    cancel_event(key, ExecutionClientActorCancelOutcome::Canceled)
}

/// **The answer to a cancel of an order FXCM no longer holds** (`ORA-20186` / `ORA-20169`,
/// `crate::transport::sys::FxcmSession::delete_order`'s [`OrderCancelAck::AlreadyGone`]): the shared loop's
/// (`vike_bridge_core::exec_actor::ALREADY_GONE_REASON`), a NON-terminal `OrderCancelRejected` that is no refusal. The order
/// filled or was cancelled, and the caller keeps its rows, so its own event on the lane ends it (a fill, or the Orders
/// Delete's `canceled` envelope); reconcile reads it otherwise. Nothing ends it here: a cancel read as final would make a
/// fill still on its way illegal (the order table has no `Canceled -> Filled` edge), and no read here tells the two apart.
pub(super) fn already_gone(order_client_id: OrderIdKey) -> Event {
    let why = Box::new(vike_bridge_core::refusals::RefusalBridgeCoreOrder::AlreadyGone);
    // The venue's own "no such order": it refused the CANCEL, as the shared loop's answer says.
    cancel_event(
        order_client_id,
        ExecutionClientActorCancelOutcome::Rejected(why, RefusalOrderId::VenueRefused),
    )
}

/// **The NON-terminal answer to a cancel that did not end the order.** One the venue may have applied (`unknown`: the shim's
/// `FC_SENT_NO_ANSWER`, an older shim's `-8`, FXCM's internal error; [`FxcmError::outcome_unknown`]) is OUTCOME UNKNOWN through
/// the shared answer (`vike_bridge_core::rest::cancel_rejected`, decision 0303), never a refusal, and nothing sends it again. The
/// caller keeps the order's rows, so the venue's own word ends it: its Orders Delete on the event lane (status `C`, the
/// `canceled` envelope) or its fill; reconcile reads it otherwise. No read here can: the Orders table lists only working
/// orders, and a row gone from it was cancelled OR executed. Every other answer is the refusal in `why`, under
/// `refusal`, what it was (the venue's, or one never sent), its words and `error` `why`'s.
pub(super) fn cancel_not_done(
    order_client_id: OrderIdKey,
    refusal: RefusalOrderId,
    why: impl ErrorEnum + 'static,
) -> Event {
    if refusal == RefusalOrderId::OutcomeUnknown {
        let err =
            VenueApiError { code: E_TIMEOUT_AMBIGUOUS, msg: why.to_string(), http_status: None };
        return vike_bridge_core::rest::cancel_rejected(order_client_id, &err);
    }
    vike_bridge_core::rest::cancel_refused(order_client_id, refusal, why)
}

/// Move the rate of ONE resting order to `rate`, settling a reply that was lost by reading the order back (twice, with a
/// pause): a modify of a resting entry, and of every leg of an exit. A failure carries what it was
/// ([`FxcmError::refusal`]); a lost reply the read-back could not settle is OUTCOME UNKNOWN.
pub(super) fn edit_resting(
    session: &FxcmSession,
    order_id: &str,
    account_id: &str,
    instrument: &str,
    rate: f64,
) -> Result<(), (RefusalFxcmOrder, RefusalOrderId)> {
    match session.edit_order_rate(order_id, account_id, instrument, rate) {
        Ok(()) => Ok(()),
        // SENT, reply lost: the modify may have applied. Read the order back.
        Err(e) if e.outcome_unknown() => settle_lost_modify(
            rate,
            &e.to_string(),
            || {
                session
                    .order_rate(order_id, account_id)
                    .map(|o| o.map(|v| (v.rate, v.tick)))
                    .map_err(|e| e.to_string())
            },
            || std::thread::sleep(MODIFY_REREAD_PAUSE),
        )
        .map_err(|why| (why, RefusalOrderId::OutcomeUnknown)),
        Err(e) => Err((e.refused(), e.refusal())),
    }
}

/// **A modify that waited past `vike_bridge_core::exec_actor::MAX_MODIFY_WAIT`** (by the stamp it joined the queue with) is
/// answered here, unsent, with the shared `run_loop`'s non-terminal `OrderModifyRejected` and words (this thread runs its
/// own loop), and the pass goes on as an idle one: the confirm lane and the drain still run. Every other command is handed
/// back. [`run`] asks it after the pass's session reads, the last point before a modify's own venue call.
pub(super) fn answer_stale_modify(
    events: &EventSender,
    command: Result<ExecutionClientActorCommand, RecvTimeoutError>,
) -> Result<ExecutionClientActorCommand, RecvTimeoutError> {
    if let Ok(ExecutionClientActorCommand::Modify { order, queued_at, .. }) = &command
        && let Some(why) = too_old_to_modify(*queued_at)
    {
        let _ = events.blocking_send(vike_bridge_core::rest::modify_not_sent(order, why));
        return Err(RecvTimeoutError::Timeout);
    }
    command
}

/// Settle a modify whose reply was lost by reading the order back, and READ ONCE MORE after a short
/// `pause` when the first read does not show the requested rate: one stale read proves nothing, the
/// broker may apply the edit later. `read` is the `(rate, tick)` read-back. Bounded: two reads and
/// one pause. The verdict is [`resolve_unknown_modify`]'s.
pub(super) fn settle_lost_modify(
    rate: f64,
    why: &str,
    mut read: impl FnMut() -> Result<Option<(f64, f64)>, String>,
    pause: impl FnOnce(),
) -> Result<(), RefusalFxcmOrder> {
    let mut current = read();
    if modify_needs_reread(rate, &current) {
        pause();
        current = read();
    }
    resolve_unknown_modify(rate, why, current).map(|_| ())
}

/// Read the rate the VENUE holds for `order_id` and log it next to what was asked for and what the
/// shim sent: info always, WARN past half a tick. A failed or unavailable read (a shim without
/// `forex_connect_order_rate`) is logged and never touches the order - the echo is evidence, not a gate. Bounded
/// in the shim (`ECHO_REFRESH_MS`), so a slow demo cannot stall a queued Cancel for long.
pub(super) fn echo_venue_rate(
    session: &FxcmSession,
    what: &str,
    order_client_id: &OrderIdKeyDisplay<'_>,
    order_id: &str,
    account_id: &str,
    requested: f64,
    sent: f64,
) {
    match session.order_rate(order_id, account_id) {
        Ok(Some(v)) => {
            tracing::info!(
                venue = "fxcm",
                what,
                %order_client_id,
                order_id,
                requested,
                sent,
                venue_rate = v.rate,
                "fxcm order rate echo"
            );
            if venue_rate_differs(requested, v.rate, v.tick) {
                tracing::warn!(
                    venue = "fxcm",
                    what,
                    %order_client_id,
                    order_id,
                    requested,
                    sent,
                    venue_rate = v.rate,
                    tick = v.tick,
                    "fxcm order does NOT rest at the requested rate"
                );
            }
        }
        Ok(None) => {
            tracing::debug!(
                venue = "fxcm",
                what,
                %order_client_id,
                order_id,
                "the installed shim has no forex_connect_order_rate: reinstall it to echo the venue rate"
            );
        }
        Err(e) => {
            tracing::warn!(
                venue = "fxcm", what, %order_client_id, order_id, requested, error = %e,
                "could not read the venue rate of the order"
            );
        }
    }
}
