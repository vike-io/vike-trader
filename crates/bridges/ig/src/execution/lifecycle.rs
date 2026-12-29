//! IG order-lifecycle decisions that need no network: what a create, a cancel and a modify MEAN once
//! IG has answered.
//!
//! `execution/mod.rs`'s command thread owns the I/O (the session, the retry ladder, the shared maps); this
//! module owns the DECISIONS, each taking the I/O as a closure so the offline suite
//! (`crates/bridges/ig/src/execution/lifecycle_tests.rs`) drives the real decision with fabricated IG
//! replies. The contract every function here serves is the venue-adapter contract's: **no order
//! may silently vanish, and a rejection carries the venue's own reason.**
//!
//! - **Create.** [`non_epic_refusal`] turns a symbol that cannot be an IG epic into an explicit
//!   rejection BEFORE the network (IG answers a bare `EURUSD` with HTTP 500
//!   `error.service.create.working.order.generic`, a code that names nothing).
//! - **Cancel.** [`cancel_working_order`]: `DELETE /workingorders/otc/{dealId}` answers a
//!   `dealReference`, not an outcome. The outcome is that reference's `/confirms` reply, and
//!   `OrderCanceled` (terminal) is emitted only for an ACCEPTED one ([`map_cancel_confirm`]). A cancel
//!   whose outcome is unknown (the DELETE's reply, its reference or its confirm lost, or IG saying it does
//!   not know) is OUTCOME UNKNOWN (decision 0303): the shared cancel answer, never sent again, and settled by
//!   IG's activity history and working-order list ([`Unsettled::note_cancel`]) or the stream's `DELETED`.
//! - **Modify.** [`modify_working_order`]: `PUT /workingorders/otc/{dealId}` v2 moves the LEVEL of a
//!   resting order and nothing else — IG's body has no size field — so a size change is an explicit
//!   `OrderModifyRejected`, never a silent no-op, and the answer is again the `/confirms` reply
//!   (`status: AMENDED`). A modify whose answer was lost is OUTCOME UNKNOWN through the shared modify answer
//!   ([`Unsettled::note_modify`]) and is settled by IG's working-order list: the order moves to the level IG
//!   lists when IG moved it.
//!
//! ⚠ **A modify's `dealReference` is deliberately NOT recorded in `DealRefs`.** Any streamed line
//! for it that reached `decode_trade_confirm` would be read as a deal confirm, and an `AMENDED`
//! confirm carries a `size` and a `level`, exactly what the decoder reads as an execution. (The
//! decoder is also taught `AMENDED` now, and the stream decodes only a position OPENED; this is
//! the third belt.)

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vike_bridge_core::exec_actor::{ExecutionClientActorCancelOutcome, cancel_event};
use vike_bridge_core::execution_client::order_client_id::OrderVenueIdRegistry;
use vike_bridge_core::rest::{
    cancel_refused, cancel_rejected, modify_answer_time, modify_refused, modify_rejected,
};
use vike_execution::execution_engine::LOCAL_VIEW_QUANTITY_TOLERANCE;
use vike_model::events::{Event, OrderCanceled, OrderModified};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderRequest, OrderType, OrderVenueId, RefusalOrderId};
use vike_order_sessions::OrderSessions;

use super::event_mapper::rejected_with_unknown_result;
use super::{VENUE, confirm_echoes, fmt_level, forget_deal_id, map_confirm, note_deal_id};
use crate::execution::user_data::{OrderNamed, OrderVenueIdRegistryDealReference};
use crate::refusals::RefusalIgOrder;
use vike_bridge_core::transport::http_error::VenueApiHttpError;

/// A level IG lists within this of the order's own is that level: the wire writes five decimals (`fmt_level`).
const LEVEL_TOLERANCE: f64 = 1e-9;

/// The pauses between asking again about an unsettled order; the last one repeats. The submit's own ladder has just spent
/// about 2.4 s. A `/confirms` read is a non-trading request and IG meters those, so this is a backoff and not a poll.
const ASK_AGAIN_AFTER: [Duration; 5] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
    Duration::from_secs(30),
];

/// How long an unsettled order is asked about before it is given up, loudly: an open or a close is then the reconcile's,
/// a modify's level is the operator's to read (the reconcile corrects no level). How long IG keeps a `/confirms` answer
/// is unmeasured, so this is a bound on the asking and says nothing about IG.
const ASK_AGAIN_FOR: Duration = Duration::from_secs(600);

/// What a close written with no reference is matched against in the activity history: a row this long before the POST
/// still counts, for the difference between IG's clock and this box's. A close of the same epic, side and size inside it
/// can be matched in its place; its deal is then one the engine already booked, and it drops the fill as a duplicate.
const CLOSE_CLOCK_MARGIN_MS: i64 = 30_000;

/// **The orders a `/confirms` ladder left unsettled, asked about again on the exec thread** (`execution/mod.rs`'s `next_command`,
/// one read between two commands). Ending the ladder with nothing more to ask was the lie: an order whose POST IG took and
/// whose confirm never came read `Accepted` with no venue id for ever, and since only `/confirms` carries a `REJECTED` such as
/// `MARKET_CLOSED`, **a stop IG refused read as protection**. An unknown create or close was left to the stuck-order ladder
/// instead, whose `OrderRejected` could stand over a live deal.
///
/// Each row ends at its first conclusive answer, or at [`ASK_AGAIN_FOR`] with an `error`.
#[derive(Default)]
pub(crate) struct Unsettled {
    rows: Vec<UnsettledRow>,
}

struct UnsettledRow {
    order: OrderNamed,
    asking: Asking,
    asked: usize,
    next_at: Instant,
    give_up_at: Instant,
}

enum Asking {
    /// An open: its `/confirms` read. `acked`: IG answered the POST, so the reply needs no echo. `accept_sent`: the
    /// id-less `OrderAccepted` went out, so a rejection cannot be `OrderRejected` any more: the FSM refuses that from
    /// `Accepted`, and the order would read live for ever.
    Confirm { deal_ref: String, market: bool, acked: bool, accept_sent: bool },
    /// A close carries no reference (IG's close body has no such field), so the one read is the activity history.
    Close { epic: String, side: i32, qty: f64, posted_ms: i64 },
    /// A modify IG may have applied with nothing to say whether it did (its PUT's answer or its confirm was lost): the
    /// read is IG's working-order list, for the level `deal_id` rests at. `before`: the order's level when it went out.
    Modify { deal_id: OrderVenueId, before: Option<f64> },
    /// A cancel IG may have carried out with nothing to say whether it did (S4b IG-1: the DELETE's reply was lost, and with it
    /// the reference its streamed `DELETED` is known by). The reads are IG's activity history, for the order deleted in IG's
    /// words, and its working-order list, for the order still resting. `deal_ref`: the DELETE's reference when IG answered
    /// with one (the stream still listens for it). `posted_ms`: when the DELETE was sent.
    Cancel { deal_id: OrderVenueId, deal_ref: Option<String>, posted_ms: i64 },
}

impl Unsettled {
    /// An open whose ladder settled nothing.
    pub(crate) fn note_confirm(
        &mut self,
        order: &OrderNamed,
        deal_ref: &str,
        market: bool,
        acked: bool,
        accept_sent: bool,
        now: Instant,
    ) {
        let asking = Asking::Confirm { deal_ref: deal_ref.to_string(), market, acked, accept_sent };
        self.push(order, asking, now);
    }

    /// A close (`order`, its request `req`) whose outcome is unknown, posted at `posted_ms`.
    pub(crate) fn note_close(
        &mut self,
        order: &OrderNamed,
        req: &OrderRequest,
        posted_ms: i64,
        now: Instant,
    ) {
        let asking =
            Asking::Close { epic: req.symbol.to_string(), side: req.side, qty: req.qty, posted_ms };
        self.push(order, asking, now);
    }

    /// A modify of `named` (its request `order`, `deal_id` at IG) that [`modify_working_order`] left unsettled. It
    /// replaces what an earlier modify of the order left: the level IG lists is the one answer to both.
    pub(crate) fn note_modify(
        &mut self,
        named: &OrderNamed,
        order: &OrderRequest,
        deal_id: &OrderVenueId,
        now: Instant,
    ) {
        self.forget_modify(named);
        let before =
            if order.order_type == OrderType::Limit { order.price } else { order.trigger_price };
        self.push(named, Asking::Modify { deal_id: deal_id.clone(), before }, now);
    }

    /// A cancel of `order` (`deal_id` at IG) that [`cancel_working_order`] left of unknown outcome. It replaces what
    /// an earlier cancel of the order left.
    pub(crate) fn note_cancel(
        &mut self,
        order: &OrderNamed,
        deal_id: &OrderVenueId,
        deal_ref: Option<&str>,
        posted_ms: i64,
        now: Instant,
    ) {
        self.rows.retain(|r| !r.order.is(order) || !matches!(r.asking, Asking::Cancel { .. }));
        let deal_ref = deal_ref.map(str::to_string);
        self.push(order, Asking::Cancel { deal_id: deal_id.clone(), deal_ref, posted_ms }, now);
    }

    /// IG confirmed a modify of `order`: what an earlier one left is not asked about any more.
    pub(crate) fn forget_modify(&mut self, order: &OrderNamed) {
        self.rows.retain(|r| !r.order.is(order) || !matches!(r.asking, Asking::Modify { .. }));
    }

    fn push(&mut self, order: &OrderNamed, asking: Asking, now: Instant) {
        self.rows.push(UnsettledRow {
            order: order.clone(),
            asking,
            asked: 0,
            next_at: now + ASK_AGAIN_AFTER[0],
            give_up_at: now + ASK_AGAIN_FOR,
        });
    }

    /// When the next row is due, `None` when nothing is unsettled.
    pub(crate) fn next_due(&self) -> Option<Instant> {
        self.rows.iter().map(|r| r.next_at).min()
    }

    /// Ask about the ONE row that has been due longest, and return what its answer settles. One a call, because a read can
    /// take the agent's whole 30 s in an outage and commands wait behind it. `confirm`, `activity` and `working_orders`
    /// are the reads (the history from a time in epoch ms, as its body; the `GET /workingorders` v2 body). `sessions`:
    /// the table the orders' keys render in (a synthesized fill id's text).
    pub(crate) fn ask_due(
        &mut self,
        now: Instant,
        ts: i64,
        deal_refs: &OrderVenueIdRegistryDealReference,
        deal_ids: &Arc<Mutex<OrderVenueIdRegistry<OrderVenueId>>>,
        sessions: &OrderSessions,
        confirm: impl FnOnce(&str) -> Result<Value, VenueApiHttpError>,
        activity: impl FnOnce(i64) -> Result<String, String>,
        working_orders: impl FnOnce() -> Result<String, String>,
    ) -> Vec<Event> {
        let due = self.rows.iter().enumerate().filter(|(_, r)| r.next_at <= now);
        let Some(i) = due.min_by_key(|(_, r)| r.next_at).map(|(i, _)| i) else { return Vec::new() };
        let row = &mut self.rows[i];
        // A modify IG's list settles with nothing to send (IG kept the level, or no longer lists the order) still ends.
        let mut settled_quietly = false;
        let events = match &row.asking {
            Asking::Confirm { deal_ref, market, acked, accept_sent } => match confirm(deal_ref) {
                Ok(c) => confirm_events(
                    row.order.key,
                    sessions,
                    ts,
                    deal_ref,
                    *market,
                    *acked,
                    *accept_sent,
                    &c,
                )
                .inspect(|events| {
                    if !events.is_empty() {
                        note_deal_id(deal_ids, &row.order, &c);
                    }
                }),
                Err(e) => {
                    tracing::debug!(
                        target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %row.order.id, %deal_ref,
                        status = e.status, error = %e.message, "IG's /confirms still does not answer"
                    );
                    None
                }
            },
            Asking::Close { epic, side, qty, posted_ms } => {
                let since = posted_ms - CLOSE_CLOCK_MARGIN_MS;
                match activity(since).and_then(|body| {
                    crate::reconcile::close_in_activity(&body, epic, *side, *qty, since)
                }) {
                    Ok(close) => close.map(|c| map_confirm(row.order.key, sessions, ts, true, &c)),
                    Err(error) => {
                        tracing::debug!(
                            target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %row.order.id, %error,
                            "IG's activity history could not be read for an unknown close"
                        );
                        None
                    }
                }
            }
            Asking::Modify { deal_id, before } => {
                match working_orders().and_then(|body| listed_level(&body, deal_id)) {
                    Ok(listed) => {
                        let events = modify_settles(
                            &row.order,
                            deal_id,
                            *before,
                            listed,
                            modify_answer_time(None),
                        );
                        settled_quietly = events.is_empty();
                        Some(events)
                    }
                    Err(error) => {
                        tracing::debug!(
                            target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %row.order.id, %error,
                            "IG's working orders could not be read for a modify nothing confirmed"
                        );
                        None
                    }
                }
            }
            // The stream heard the DELETE's own `DELETED` meanwhile and ended the order: nothing is left to ask.
            Asking::Cancel { deal_ref: Some(deal_ref), .. }
                if !deal_refs
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .awaits_stream(deal_ref) =>
            {
                settled_quietly = true;
                None
            }
            Asking::Cancel { deal_id, posted_ms, .. } => {
                let since = posted_ms - CLOSE_CLOCK_MARGIN_MS;
                match activity(since)
                    .and_then(|body| crate::reconcile::deleted_in_activity(&body, deal_id.as_str()))
                {
                    Ok(true) => Some(vec![cancel_event(
                        row.order.key,
                        ExecutionClientActorCancelOutcome::Canceled,
                    )]),
                    // Not deleted in IG's words (yet): still listed, the DELETE did not land and the order rests, which
                    // is what the platform holds; gone, its activity is late or it filled (the stream's and the
                    // reconcile's to say), and it is asked again.
                    Ok(false) => {
                        match working_orders().and_then(|body| still_listed(&body, deal_id)) {
                            Ok(listed) => {
                                if listed {
                                    tracing::info!(
                                        target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %row.order.id,
                                        %deal_id, "IG still lists the working order: the cancel of unknown outcome did not land"
                                    );
                                }
                                settled_quietly = listed;
                                None
                            }
                            Err(error) => {
                                tracing::debug!(
                                    target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %row.order.id, %error,
                                    "IG's working orders could not be read for a cancel of unknown outcome"
                                );
                                None
                            }
                        }
                    }
                    Err(error) => {
                        tracing::debug!(
                            target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %row.order.id, %error,
                            "IG's activity history could not be read for a cancel of unknown outcome"
                        );
                        None
                    }
                }
            }
        };
        if settled_quietly {
            self.rows.remove(i);
            return Vec::new();
        }
        if let Some(events) = events.filter(|events| !events.is_empty()) {
            tracing::warn!(
                target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %row.order.id, asked = row.asked + 1,
                "IG answered about an order its first answer left unsettled"
            );
            let refused = events
                .iter()
                .any(|e| matches!(e, Event::OrderRejected(_) | Event::OrderCanceled(_)));
            // An ended order is never asked about, cancelled or modified again.
            if refused {
                deal_refs.lock().unwrap().forget(&row.order);
                forget_deal_id(deal_ids, &row.order);
            }
            self.rows.remove(i);
            return events;
        }
        if now >= row.give_up_at {
            // The reconcile reports a working order's level but corrects none, so a modify's words name what does.
            if matches!(row.asking, Asking::Modify { .. }) {
                tracing::error!(
                    target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %row.order.id, asked = row.asked + 1,
                    "IG did not list this order's level within {} minutes and it is not asked about any more: the platform keeps the level it holds; read IG's in IG's platform or with `trade venue open-orders ig`",
                    ASK_AGAIN_FOR.as_secs() / 60
                );
            } else {
                tracing::error!(
                    target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %row.order.id, asked = row.asked + 1,
                    "IG has not answered about this order and it is not asked about any more: its fate is UNKNOWN, and only the reconcile can show it"
                );
            }
            self.rows.remove(i);
            return Vec::new();
        }
        row.asked += 1;
        row.next_at = now + ASK_AGAIN_AFTER[row.asked.min(ASK_AGAIN_AFTER.len() - 1)];
        Vec::new()
    }
}

/// What one `/confirms` reply settles of an order asked about again: `None` for a reply of a POST IG did not answer that
/// does not name its reference (a 200 about something else proves nothing), else the events, empty when it says nothing yet.
fn confirm_events(
    order_client_id: OrderIdKey,
    sessions: &OrderSessions,
    ts: i64,
    deal_ref: &str,
    market: bool,
    acked: bool,
    accept_sent: bool,
    confirm: &Value,
) -> Option<Vec<Event>> {
    if !acked && !confirm_echoes(confirm, deal_ref) {
        return None;
    }
    let text = |k: &str| confirm.get(k).and_then(Value::as_str);
    // A rejection whose reason says IG does not know the result ends nothing: `map_confirm` says nothing yet for it.
    if accept_sent
        && text("dealStatus") == Some("REJECTED")
        && !rejected_with_unknown_result(confirm)
    {
        let reason = text("reason").unwrap_or("REJECTED");
        tracing::warn!(
            target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %sessions.display(order_client_id), %reason,
            "IG REJECTED a deal this process had reported accepted because its /confirms had not answered"
        );
        let why = super::event_mapper::rejection_words(reason);
        return Some(vec![Event::OrderCanceled(OrderCanceled {
            order_client_id,
            timestamp: ts,
            error: why.checked_error().map(vike_errors::NestedError::new),
            cause: vike_model::events::CancelCause::Refused,
            filled_qty: None,
        })]);
    }
    Some(map_confirm(order_client_id, sessions, ts, market, confirm))
}

/// The refusal for a name that is not an IG epic, or `None` when it is one: the ONE epic-shape rule,
/// `vike_catalog::is_ig_epic` (five upper-case dotted segments), which the history lane holds a series to as well.
///
/// ⚠ **A SHAPE test, not a lookup.** The epic of a USER name is its kept row's (`crate::epic`, decision 0290: one
/// pair has several epics, MINI, CFD, TODAY, and choosing one is the operator's row, never a guess); this is asked of
/// that row's name, so a row IG could not address is refused before the network, naming the form, where IG answers
/// a name that is no epic with HTTP 500 `error.service.create.working.order.generic`.
pub(crate) fn non_epic_refusal(symbol: &str) -> Option<String> {
    if vike_catalog::is_ig_epic(symbol) {
        return None;
    }
    Some(format!(
        "ig: {symbol:?} is not an epic: IG addresses a market by its epic, five upper-case dotted segments \
         (e.g. CS.D.EURUSD.MINI.IP); nothing was asked of IG"
    ))
}

/// A `/confirms` reply to a working-order DELETE, as a [`ExecutionClientActorCancelOutcome`].
///
/// `OrderCanceled` is TERMINAL, so it is earned: `dealStatus: ACCEPTED` and a `status` of
/// `DELETED` (an absent `status` is taken as DELETED — the deal's `dealStatus` is the verdict and
/// the DELETE endpoint can only delete). A `REJECTED` confirm carries IG's reason, unless that reason says IG does
/// not know the result ([`rejected_with_unknown_result`]): then the cancel is unconfirmed, not refused. Anything else
/// is named, never guessed into a terminal.
pub(crate) fn map_cancel_confirm(confirm: &Value) -> ExecutionClientActorCancelOutcome {
    let text = |k: &str| confirm.get(k).and_then(Value::as_str);
    if rejected_with_unknown_result(confirm) {
        return ExecutionClientActorCancelOutcome::Rejected(
            Box::new(RefusalIgOrder::CancelResultUnknown { reason: unknown_reason(confirm) }),
            RefusalOrderId::OutcomeUnknown,
        );
    }
    match (text("dealStatus"), text("status")) {
        (Some("REJECTED"), _) => ExecutionClientActorCancelOutcome::Rejected(
            Box::new(RefusalIgOrder::CancelRejected {
                reason: text("reason").unwrap_or("REJECTED").to_string(),
            }),
            RefusalOrderId::VenueRefused,
        ),
        (Some("ACCEPTED"), None | Some("DELETED")) => ExecutionClientActorCancelOutcome::Canceled,
        // Neither a deletion nor a refusal: whether the cancel took is not said.
        (deal_status, status) => ExecutionClientActorCancelOutcome::Rejected(
            Box::new(RefusalIgOrder::CancelNotDeletion {
                deal_status: deal_status.unwrap_or("absent").to_string(),
                status: status.unwrap_or("absent").to_string(),
            }),
            RefusalOrderId::OutcomeUnknown,
        ),
    }
}

/// The `reason` word of a confirm saying IG does not know the result ([`rejected_with_unknown_result`]), as the
/// words of an unknown outcome name it.
fn unknown_reason(confirm: &Value) -> String {
    confirm.get("reason").and_then(Value::as_str).unwrap_or_default().to_string()
}

/// Cancel the working order `order` (`deal_id` at IG) and say what IG CONFIRMED, as the event to send: `None` when the
/// trade stream already ended the order with its own `OrderCanceled` (nothing more to send).
///
/// `delete(path)` is the DELETE call and `confirm(deal_reference)` the retried `/confirms` read.
/// ⚠ This used to be `Ok(_) => Canceled` on the DELETE's 200 alone — an acknowledgement that a
/// request was taken, reported as an outcome.
///
/// ⚠ **The cancel's reference is taught to the stream ([`OrderVenueIdRegistryDealReference`]`::record_stream_only`) BEFORE
/// the ladder runs.** IG answers the DELETE in a few hundred milliseconds and streams its `DELETED`
/// confirm right behind it, while the ladder takes seconds (each attempt bounded by the agent's
/// 30 s): taught only after the ladder failed, the reference came after the confirm it was taught
/// for, and the order stayed ACCEPTED locally over a working order IG had deleted. Whichever of the
/// two answers first ends the order, once (`take_stream_only`).
///
/// ⚠ **A cancel IG may have carried out with nothing to say so is OUTCOME UNKNOWN** (decision 0303, S4b IG-1): the
/// DELETE's reply lost after the write, a reply naming no reference, a confirm that never answered or one saying IG
/// does not know. Its answer is `vike_bridge_core::rest::cancel_refused` with `order.outcome_unknown` and this bridge's
/// own words (a `RefusalIgOrder` worded as the shared sentinel's), never a refusal and never a second DELETE, and the
/// order is read back ([`Unsettled::note_cancel`]). A DELETE IG refused, or one that provably never left, is the shared
/// `vike_bridge_core::rest::cancel_rejected` over the error's own outcome (`order.venue_refused`, `order.not_sent`) and
/// reads nothing; one lost after the write is that builder over the sentinel.
pub(crate) fn cancel_working_order(
    deal_refs: &OrderVenueIdRegistryDealReference,
    unsettled: &mut Unsettled,
    order: &OrderNamed,
    deal_id: &OrderVenueId,
    delete: impl FnOnce(&str) -> Result<Value, VenueApiHttpError>,
    confirm: impl FnOnce(&str) -> Result<Value, VenueApiHttpError>,
) -> Option<Event> {
    let order_client_id = &order.id;
    let path = format!("/workingorders/otc/{deal_id}");
    let posted_ms = vike_model::now_ms();
    let response = match delete(&path) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(
                target: "vike_ig::execution", venue = VENUE.word(), %order_client_id, %deal_id,
                status = e.status, error = %e.message, outcome_unknown = e.outcome_unknown(),
                "IG's working-order DELETE failed"
            );
            if e.outcome_unknown() {
                unsettled.note_cancel(order, deal_id, None, posted_ms, Instant::now());
            }
            return Some(cancel_rejected(order.key, &e.to_venue_error()));
        }
    };
    // The shared cancel answer's OUTCOME UNKNOWN (`order.outcome_unknown`), in this bridge's own words: never `Said`.
    let mut unknown = |why: RefusalIgOrder, deal_ref: Option<&str>| {
        unsettled.note_cancel(order, deal_id, deal_ref, posted_ms, Instant::now());
        cancel_refused(order.key, RefusalOrderId::OutcomeUnknown, why)
    };
    let Some(deal_ref) = response.get("dealReference").and_then(Value::as_str) else {
        tracing::warn!(
            target: "vike_ig::execution", venue = VENUE.word(), %order_client_id, %deal_id,
            "IG answered the DELETE without a dealReference — nothing to confirm the cancel with"
        );
        return Some(unknown(RefusalIgOrder::CancelUnconfirmedNoReference, None));
    };
    deal_refs.lock().unwrap().record_stream_only(order, deal_ref);
    let confirmed = confirm(deal_ref);
    // An answered ladder takes the reference back, so a late streamed copy ends nothing twice. A confirm that says IG does
    // not know the result answers nothing: the stream keeps listening for the deletion.
    let stream_waits = {
        let mut refs = deal_refs.lock().unwrap();
        if confirmed.as_ref().is_ok_and(|c| !rejected_with_unknown_result(c)) {
            refs.take_stream_only(deal_ref).is_some()
        } else {
            refs.awaits_stream(deal_ref)
        }
    };
    if !stream_waits {
        tracing::info!(
            target: "vike_ig::execution", venue = VENUE.word(), %order_client_id, %deal_id, %deal_ref,
            "the trade stream confirmed the cancel before IG's /confirms did; the order is ended once"
        );
        return None;
    }
    Some(match confirmed {
        // IG does not know the result (`map_cancel_confirm`'s first answer): the cancel's outcome is unknown.
        Ok(c) if rejected_with_unknown_result(&c) => unknown(
            RefusalIgOrder::CancelUnconfirmedResultUnknown { reason: unknown_reason(&c) },
            Some(deal_ref),
        ),
        Ok(c) => {
            let outcome = map_cancel_confirm(&c);
            if let ExecutionClientActorCancelOutcome::Rejected(reason, _) = &outcome {
                tracing::warn!(
                    target: "vike_ig::execution", venue = VENUE.word(), %order_client_id, %deal_id, %deal_ref,
                    %reason, "IG's confirm for the cancel is not a deletion"
                );
            }
            cancel_event(order.key, outcome)
        }
        Err(e) => {
            tracing::warn!(
                target: "vike_ig::execution", venue = VENUE.word(), %order_client_id, %deal_id, %deal_ref,
                status = e.status, error = %e.message,
                "IG took the working-order DELETE but its /confirms never answered — the cancel is \
                 UNCONFIRMED; the order stays live until the trade stream or IG's activity settles it"
            );
            unknown(
                RefusalIgOrder::CancelUnconfirmedNoConfirm {
                    deal_ref: deal_ref.to_string(),
                    status: e.status,
                    words: e.message.clone(),
                },
                Some(deal_ref),
            )
        }
    })
}

/// The `PUT /workingorders/otc/{dealId}` v2 body: the level, the order's kind and its TIF.
///
/// `type` and `timeInForce` are REQUIRED by the endpoint even for a level-only move, so they
/// restate what `build_request` created the order with (LIMIT/STOP from the order's kind, GTC —
/// every working order here rests `GOOD_TILL_CANCELLED`, so `goodTillDate` is null). There is no
/// size field to send: that is the endpoint's fact, and why [`modify_working_order`] refuses one.
pub(crate) fn build_modify_body(order: &OrderRequest, level: f64) -> Value {
    json!({
        "level": fmt_level(level),
        "type": if order.order_type == OrderType::Limit { "LIMIT" } else { "STOP" },
        "timeInForce": "GOOD_TILL_CANCELLED",
        "goodTillDate": Value::Null,
    })
}

/// A `/confirms` reply to a working-order PUT: `Ok(())` for `ACCEPTED` + `AMENDED`, else the
/// reason it is not a modify and its catalog id: IG's `REJECTED` is its refusal; any other shape says neither that the
/// modify took nor that IG refused it.
pub(crate) fn map_modify_confirm(confirm: &Value) -> Result<(), (RefusalIgOrder, RefusalOrderId)> {
    let text = |k: &str| confirm.get(k).and_then(Value::as_str);
    match (text("dealStatus"), text("status")) {
        (Some("ACCEPTED"), Some("AMENDED")) => Ok(()),
        (Some("REJECTED"), _) => Err((
            RefusalIgOrder::ModifyRejected {
                reason: text("reason").unwrap_or("REJECTED").to_string(),
            },
            RefusalOrderId::VenueRefused,
        )),
        (deal_status, status) => Err((
            RefusalIgOrder::ModifyNotAmendment {
                deal_status: deal_status.unwrap_or("absent").to_string(),
                status: status.unwrap_or("absent").to_string(),
            },
            RefusalOrderId::OutcomeUnknown,
        )),
    }
}

/// Modify a resting order's PRICE and say what happened: exactly ONE event, `OrderModified` or a
/// NON-terminal `OrderModifyRejected` (the order keeps its terms, or — when IG's answer was lost —
/// OUTCOME UNKNOWN), and whether IG may have moved the level with nothing to say whether it did (`true`: the exec
/// thread reads IG's working orders for it, [`Unsettled::note_modify`]). A sent modify of unknown outcome (S4b IG-4,
/// decision 0303) is `vike_bridge_core::rest::modify_refused` with `order.outcome_unknown` and this bridge's own words (a
/// `RefusalIgOrder` worded as the shared sentinel's), never a refusal and never sent again; a failed PUT is the shared
/// `vike_bridge_core::rest::modify_rejected` over the error's own outcome (`order.venue_refused`, `order.not_sent`, or
/// the sentinel for one lost after the write).
///
/// `put(path, body)` is the PUT and `confirm(deal_reference)` the retried `/confirms` read.
/// `deal_id` is the order's `dealId` as this process knows it (`None` = unknown, e.g. a confirm
/// that never answered, or an order from before a restart). The event is stamped when the answer
/// is had, after the reads (`vike_bridge_core::rest::modify_answer_time`). ⚠ The confirm's `date` is not
/// read as the venue's time: it is zone-less, and the one measurement that calls it UTC (2026-10-30,
/// `crate::execution::user_data`'s `events_for_line`) fell on a day London's clock WAS UTC, so London time (an
/// hour off in summer) is not ruled out. Read it once a summer confirm is measured against the box clock.
pub(crate) fn modify_working_order(
    order: &OrderRequest,
    sessions: &OrderSessions,
    new_qty: Option<f64>,
    new_price: Option<f64>,
    deal_id: Option<&OrderVenueId>,
    put: impl FnOnce(&str, &Value) -> Result<Value, VenueApiHttpError>,
    confirm: impl FnOnce(&str) -> Result<Value, VenueApiHttpError>,
) -> (Event, bool) {
    let order_client_id = order.order_client_id;
    // The order's text in `sessions`, for the logs and the words.
    let shown = sessions.display(order_client_id);
    // Every refusal here is this bridge's own sentence (`RefusalIgOrder`): its `checked_error()` is the `error`.
    let reject = |why: RefusalIgOrder, refusal: RefusalOrderId| {
        tracing::warn!(target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %shown, reason = %why, "IG modify not applied");
        (modify_refused(order_client_id, refusal, why, modify_answer_time(None)), false)
    };
    // The shared modify answer's OUTCOME UNKNOWN (`order.outcome_unknown`), in this bridge's own words: never `Said`.
    let unsettled = |why: RefusalIgOrder| {
        tracing::warn!(target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %shown, reason = %why, "IG modify outcome unknown");
        (
            modify_refused(
                order_client_id,
                RefusalOrderId::OutcomeUnknown,
                why,
                modify_answer_time(None),
            ),
            true,
        )
    };
    // A modify naming a size within the one quantity tolerance of the order's own is not a size change.
    if let Some(q) = new_qty
        && (!q.is_finite() || (q - order.qty).abs() > LOCAL_VIEW_QUANTITY_TOLERANCE)
    {
        return reject(
            RefusalIgOrder::SizeNotModifiable { asked: q, size: order.qty },
            RefusalOrderId::VenueCapability,
        );
    }
    // Named, not `!is_market`: every other kind (a market order, and one this bridge builds no order for)
    // rests nothing to modify, and `build_modify_body` writes LIMIT or STOP only.
    if !matches!(order.order_type, OrderType::Limit | OrderType::Stop) {
        return reject(RefusalIgOrder::ModifyNotResting, RefusalOrderId::ModifyRefused);
    }
    let Some(level) = new_price.filter(|p| p.is_finite() && *p > 0.0) else {
        return reject(
            RefusalIgOrder::ModifyNoLevel { new_price: format!("{new_price:?}") },
            RefusalOrderId::NotSent,
        );
    };
    let Some(deal_id) = deal_id else {
        return reject(
            RefusalIgOrder::ModifyNoDealId { order: shown.to_string() },
            RefusalOrderId::NotSent,
        );
    };
    let body = build_modify_body(order, level);
    let response = match put(&format!("/workingorders/otc/{deal_id}"), &body) {
        Ok(v) => v,
        // ⚠ An unknown outcome is not "the order keeps its terms": the request may have reached IG, and IG's streamed `WOU`
        // of the move is not read.
        Err(e) => {
            let unknown = e.outcome_unknown();
            tracing::warn!(
                target: "vike_ig::execution", venue = VENUE.word(), order_client_id = %shown, error = %e, outcome_unknown = unknown,
                "IG modify PUT failed"
            );
            return (
                modify_rejected(order_client_id, &e.to_venue_error(), modify_answer_time(None)),
                unknown,
            );
        }
    };
    let Some(deal_ref) = response.get("dealReference").and_then(Value::as_str) else {
        return unsettled(RefusalIgOrder::ModifyUnconfirmedNoReference);
    };
    match confirm(deal_ref) {
        // IG does not know whether the modify took: its working-order list is read for the level (`Unsettled::note_modify`).
        Ok(c) if rejected_with_unknown_result(&c) => {
            unsettled(RefusalIgOrder::ModifyUnconfirmedResultUnknown { reason: unknown_reason(&c) })
        }
        Ok(c) => match map_modify_confirm(&c) {
            Ok(()) => (
                Event::OrderModified(OrderModified {
                    order_client_id,
                    venue_order_id: Some(deal_id.clone()),
                    new_qty: None,
                    new_price: Some(level),
                    new_trigger_price: None,
                    timestamp: modify_answer_time(None),
                }),
                false,
            ),
            Err((why, refusal)) => reject(why, refusal),
        },
        Err(e) => unsettled(RefusalIgOrder::ModifyUnconfirmedNoConfirm {
            deal_ref: deal_ref.to_string(),
            status: e.status,
            words: e.message.clone(),
        }),
    }
}

/// The level IG's working-order list (`GET /workingorders` v2, read by the reconcile's own parser) rests
/// `deal_id` at; `Ok(None)` when IG no longer lists it.
fn listed_level(body: &str, deal_id: &OrderVenueId) -> Result<Option<f64>, String> {
    let orders = crate::reconcile::parse_all_working_orders(body, &|_| None)?;
    let Some(order) = orders.iter().find(|o| o.venue_order_id == *deal_id) else {
        return Ok(None);
    };
    order
        .price
        .or(order.trigger_price)
        .map(Some)
        .ok_or_else(|| format!("IG lists the working order {deal_id} with no usable level"))
}

/// Does IG's working-order list (`GET /workingorders` v2, the reconcile's own parser) still hold `deal_id`?
fn still_listed(body: &str, deal_id: &OrderVenueId) -> Result<bool, String> {
    let orders = crate::reconcile::parse_all_working_orders(body, &|_| None)?;
    Ok(orders.iter().any(|o| o.venue_order_id == *deal_id))
}

/// What IG's working-order list settles of a modify nothing confirmed (`listed`: the level IG rests
/// `deal_id` at, `None` when it no longer lists the order): `OrderModified` to IG's level when it is
/// not the order's level before the modify (the modify landed, or IG holds another one), nothing when
/// IG kept that level (the modify did not land) or the order no longer rests (its fill or its cancel
/// is the stream's and the reconcile's to say).
fn modify_settles(
    order: &OrderNamed,
    deal_id: &OrderVenueId,
    before: Option<f64>,
    listed: Option<f64>,
    ts: i64,
) -> Vec<Event> {
    let order_client_id = &order.id;
    match listed {
        Some(level) if before.is_none_or(|b| (level - b).abs() > LEVEL_TOLERANCE) => {
            tracing::warn!(
                target: "vike_ig::execution", venue = VENUE.word(), %order_client_id, %deal_id, level,
                "IG holds the working order at another level than the platform after a modify nothing confirmed; the order moves to IG's"
            );
            vec![Event::OrderModified(OrderModified {
                order_client_id: order.key,
                venue_order_id: Some(deal_id.clone()),
                new_qty: None,
                new_price: Some(level),
                new_trigger_price: None,
                timestamp: ts,
            })]
        }
        Some(level) => {
            tracing::info!(
                target: "vike_ig::execution", venue = VENUE.word(), %order_client_id, %deal_id, level,
                "IG kept the working order's level: the modify nothing confirmed did not land"
            );
            Vec::new()
        }
        None => {
            tracing::info!(
                target: "vike_ig::execution", venue = VENUE.word(), %order_client_id, %deal_id,
                "IG no longer lists the working order a modify left unsettled: how it ended is the stream's and the reconcile's to say"
            );
            Vec::new()
        }
    }
}

#[path = "lifecycle_tests.rs"]
#[cfg(test)]
mod lifecycle_tests;
