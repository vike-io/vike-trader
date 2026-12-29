//! The venue-neutral REST-exec abstraction: the `VenueRest` trait, the generic `ExecutionClientRest<R>`
//! `ExecutionClient` wrapper, and the shared ambiguous-submit resolution, used by every REST venue
//! bridge (binance/bybit/okx/deribit/aster). REST-exec MACHINERY only: `SymbolProperties` is a
//! vike-model noun (`vike_model::SymbolProperties`).

use std::sync::Arc;

use vike_errors::{CarriedReason, ErrorEnum};
use vike_execution::execution_engine::RefusalExecutionOrder;
use vike_execution::{ORDER_KEY_NOT_IN_TABLE, render_order_key};
use vike_model::events::{
    Event, OrderAccepted, OrderCancelRejected, OrderModifyRejected, OrderRejected,
};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderClientId, OrderRequest, OrderVenueId, RefusalOrderId};
use vike_order_sessions::OrderSessions;

use crate::refusals::{RefusalBridgeCoreOrder, VenueFailure};
use crate::transport::{E_TIMEOUT_AMBIGUOUS, VenueApiError};

/// Map an ambiguous (timed-out) submit's order-status re-query to a NON-phantom event — the SHARED
/// post-submit ack-confirm every REST venue reaches for after an `E_TIMEOUT_AMBIGUOUS` submit. The
/// venue-specific part is only the re-query endpoint that produces `query`; the mapping is
/// venue-neutral:
///
/// * `Ok(Some(id))` — the venue HAS the order (it is live, or already filled) → a managed
///   [`Event::OrderAccepted`] carrying the venue order id; the fill, if any, follows on the normal
///   user-data lane (`OrderAccepted → OrderFilled` is a legal transition).
/// * `Ok(None)` — the venue does not list the order NOW → NOTHING. The read comes milliseconds after a
///   503 or a `-1007`, `10000`, `50004`, with no dwell and no dispatch ledger, and a POST that lands
///   after it would have its `NEW` frame dropped as stranded behind a terminal we made up. The core's
///   ladder decides: its confirm asks again with a dispatched order client id ([`crate::confirm`], which alone may
///   say [`venue_confirms_absent`] on a read), or its backstop ends the order by 75 s. The cost: a true
///   absent is rejected up to 75 s later instead of at once.
/// * `Err(_)` — the re-query itself was inconclusive (transport error / double-timeout) → NOTHING.
///   The order stays `Submitted`, where the core's stuck-order ladder
///   (`crates/vike-core/src/runtime/cold/watchdog_orders.rs`'s `sweep_stuck_orders`), the user-data stream
///   and reconcile decide. An id-less `OrderAccepted` used to answer here: when the POST and the re-query
///   fail in one outage the order often never landed, and an order past pre-ack is one the ladder never
///   sweeps, so it rested ACCEPTED for good (reconcile folds nothing on a live mount).
///
/// This is the SUBMIT-TIMEOUT path's answer (a POST was sent and may be live), and the core's
/// last-resort stuck-order watchdog waits a confirm-grace for its event to fold before it would ever
/// synthesize a backstop reject. The ACTIVE confirm (no POST behind it) is NOT this mapping: a failed
/// query says nothing there and "absent" rejects only a provably dispatched order client id
/// ([`crate::confirm`]). Pure — the mapping is unit-tested with no transport.
pub fn resolve_ambiguous_submit(
    order_client_id: OrderIdKey,
    ts: i64,
    query: Result<Option<OrderVenueId>, VenueApiError>,
) -> Option<Event> {
    match query {
        Ok(Some(id)) => Some(Event::OrderAccepted(OrderAccepted {
            order_client_id,
            venue_order_id: Some(id),
            timestamp: ts,
        })),
        Ok(None) => {
            tracing::warn!(
                target: "vike_bridge_core::rest",
                order_client_id = ?order_client_id,
                "ambiguous submit: the venue does not list the order yet; saying nothing (the watchdog's confirm and backstop decide)"
            );
            None
        }
        Err(e) => {
            tracing::warn!(
                target: "vike_bridge_core::rest",
                order_client_id = ?order_client_id,
                code = e.code,
                msg = %e.msg,
                "ambiguous submit: status query failed; saying nothing (the watchdog's confirm, the stream and reconcile decide)"
            );
            None
        }
    }
}

/// The terminal reject of an order the venue is PROVEN not to hold: an absent answer with evidence behind
/// it (a dispatched order client id inside the venue's lookup window, [`crate::confirm`]; oanda's transaction scan).
/// A bare "absent" on the submit-timeout path is not that ([`resolve_ambiguous_submit`]).
pub fn venue_confirms_absent(order_client_id: OrderIdKey, ts: i64) -> Event {
    tracing::warn!(
        target: "vike_bridge_core::rest",
        order_client_id = ?order_client_id,
        "the venue confirms the order absent: rejected"
    );
    Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id,
        timestamp: ts,
        error: RefusalBridgeCoreOrder::SubmitAbsent
            .checked_error()
            .map(vike_errors::NestedError::new),
    })
}

/// `[OrderSubmitted, OrderRejected(why)]`: the emitter split of an order refused before the wire
/// (`OrderSubmitted` synchronously, then a TERMINAL `OrderRejected` carrying the reason). *"No order
/// may silently vanish"* is the venue-adapter contract, and a refusal is the easiest place to break it.
/// Nothing was sent (decision 0303). `why` is typed (decision 0319): its `checked_error()` is the `error`, written
/// alone; a refusal with none leaves no `error` and no words.
pub fn refused(request: &OrderRequest, why: impl ErrorEnum) -> Vec<Event> {
    vec![
        Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
        }),
        Event::OrderRejected(vike_model::events::OrderRejected {
            cause: None,
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
            error: why.checked_error().map(vike_errors::NestedError::new),
        }),
    ]
}

/// **The exec thread of an account whose mounted instrument the bridge refuses to trade** (bybit's
/// `non_linear_perpetual_refusal`, okx's `inverse_swap_refusal`) — a [`VenueRest`] that never touches
/// the wire and never lets an order vanish: every submit is [`refused`] with `why`.
///
/// It is the whole refusal mechanism, and it is a `VenueRest` rather than a bespoke loop on purpose:
/// [`crate::exec_actor::run_loop`] already owns the command protocol (the emitter split, the
/// terminal-event contract, the shutdown), so the refusing path and the trading path cannot drift
/// about what a submitted order is owed. The caller builds no REST client, posts no leverage and opens
/// no private WS for it.
///
/// **A cancel is answered by who placed the order** (the owner's B-15, its safe variant). An order this
/// exec thread refused itself never reached the venue, so its cancel is `Ok` (`OrderCanceled`, never a
/// second failure). Any other order was placed by an earlier process (the core restored it) and the
/// venue may still hold it: its cancel is an `Err` ([`RefusalBridgeCoreOrder::CancelNotSentEarlierOrder`], the refusal's
/// own error inside), the NON-terminal `OrderCancelRejected`, because a
/// terminal `OrderCanceled` would drop the fill that order may still get, and nothing was sent. It knows its
/// orders by KEY.
///
/// **Every modify is refused in words** (owner, 2026-11-11): a price/qty modify and a trigger modify both get
/// the non-terminal `OrderModifyRejected(why)`, so no command is left unanswered and no order changes status.
pub struct VenueRestRefusing {
    /// The refusal, repeated verbatim on every rejected order so an operator reading one event
    /// sees the same sentence the startup log carried; typed (decision 0319), its `checked_error()` each event's
    /// `error`.
    pub why: Box<dyn ErrorEnum + Send + Sync>,
}

/// How many of the orders it refused one exec thread remembers ([`VenueRestRefusing`]): past it the oldest
/// goes, and its cancel answers as an earlier process's would, non-terminally, which is safe for an order
/// that already ended rejected.
const MAX_REFUSED_REMEMBERED: usize = 4096;

thread_local! {
    /// The orders this exec thread's [`VenueRestRefusing`] refused, oldest first.
    /// shortcut: per THREAD, not per client: right because a refusing client's every call runs on its one
    /// exec thread (as `crate::exec_actor`'s `SERVING_SINCE` is), and it keeps `VenueRestRefusing { why }`
    /// buildable as a literal; a field is the upgrade if a client is ever driven from two threads.
    static REFUSED_HERE: std::cell::RefCell<std::collections::VecDeque<OrderIdKey>> =
        const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

impl VenueRest for VenueRestRefusing {
    fn submit_order(&self, request: &OrderRequest, _: &OrderSessions) -> Vec<Event> {
        REFUSED_HERE.with_borrow_mut(|seen| {
            if seen.len() >= MAX_REFUSED_REMEMBERED {
                seen.pop_front();
            }
            seen.push_back(request.order_client_id);
        });
        refused(request, &*self.why)
    }

    /// `Ok` for an order this thread refused ("unknown ≠ rejection": nothing of it ever rested); an `Err`
    /// for any other, which an earlier process placed and the venue may still hold. See the type's doc.
    fn cancel_order_typed(
        &self,
        key: OrderIdKey,
        _: &OrderSessions,
    ) -> Result<OrderCancelAck, VenueFailure> {
        if REFUSED_HERE.with_borrow(|seen| seen.contains(&key)) {
            return Ok(OrderCancelAck::Canceled);
        }
        Err(self.not_sent())
    }

    /// The non-terminal `OrderModifyRejected` carrying the refusal (owner, 2026-11-11, variant A). Nothing is
    /// sent and the order keeps its terms; the strategy is told so instead of being left waiting for an answer.
    /// The `VenueRest` default answers a price/qty modify with nothing, a working venue's "no native modify".
    fn modify_order(
        &self,
        order: &OrderRequest,
        _: &OrderSessions,
        _new_quantity: Option<f64>,
        _new_price: Option<f64>,
    ) -> Vec<Event> {
        vec![self.modify_refused(order)]
    }

    /// The same answer for a trigger modify: the refusal's words, not "this venue cannot modify a trigger".
    fn modify_trigger(
        &self,
        order: &OrderRequest,
        _: &OrderSessions,
        _new_quantity: Option<f64>,
        _new_price: Option<f64>,
        _new_trigger_price: f64,
    ) -> Vec<Event> {
        vec![self.modify_refused(order)]
    }
}

impl VenueRestRefusing {
    /// The cancel of an order an earlier process placed: nothing sent, and the venue may still hold it, in OUR words
    /// with the refusal's own error inside ([`RefusalBridgeCoreOrder::CancelNotSentEarlierOrder`]), coded `0` (NOT SENT).
    fn not_sent(&self) -> VenueFailure {
        let why = CarriedReason::of(&*self.why);
        VenueFailure::own(0, RefusalBridgeCoreOrder::CancelNotSentEarlierOrder { why })
    }

    fn modify_refused(&self, order: &OrderRequest) -> Event {
        modify_refused(
            order.order_client_id,
            RefusalOrderId::VenueCapability,
            &*self.why,
            modify_answer_time(None),
        )
    }
}

/// What a venue answered to a cancel that reached it, for [`VenueRest::cancel_order`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OrderCancelAck {
    /// The venue cancelled the order.
    Canceled,
    /// [`OrderCancelAck::Canceled`], the answer stating how much of the order filled in all, `filled_qty` (binance's
    /// `executedQty`): the one count that holds a fill the venue's stream reports after this answer, which the order
    /// table no longer takes. [`crate::exec_actor::run_loop`] carries it on the cancel's `OrderCanceled`.
    CanceledFilled { filled_qty: f64 },
    /// The venue no longer holds it (`-2011`, `110001`, `51402`, ...): it may have just FILLED, with the
    /// fill still on its way, or been cancelled before. Idempotent, so an `Ok`, but no statement about
    /// how the order ended: a terminal `OrderCanceled` here reads a filled order CANCELED for good, since
    /// the order table has no `Canceled -> Filled` edge.
    /// [`crate::exec_actor::run_loop`] answers it non-terminally and its gap-sentinel settles it.
    AlreadyGone,
    /// The venue TOOK the cancel request and has not said the order is cancelled (alpaca's `204`, "accepted"):
    /// the order still rests, and can still fill, until the venue says how it ended. [`crate::exec_actor::run_loop`]
    /// says nothing for it, so the venue's own word ends the order: its stream's cancel `Canceled`, a fill that
    /// beat the cancel `Filled`. Unlike [`OrderCancelAck::AlreadyGone`], no timeout ends it cancelled. It is the one
    /// "taken, not yet done" answer, a loop of a venue's own included (it says nothing either); a caller with no stream
    /// to end the order reads it back by its order client id ([`cancel_read_back`]).
    Requested,
}

impl OrderCancelAck {
    /// A cancel request's venue `answer` as the ack: any `Ok` is [`OrderCancelAck::Canceled`]; an error
    /// `says_gone` names (the venue's own codes or words, a venue fact) is [`OrderCancelAck::AlreadyGone`],
    /// logged at debug; any other error stays the error (a non-terminal `OrderCancelRejected`).
    pub fn from_venue_answer<T>(
        venue: &str,
        order_client_id: &OrderClientId,
        answer: Result<T, VenueApiError>,
        says_gone: impl FnOnce(&VenueApiError) -> bool,
    ) -> Result<OrderCancelAck, VenueApiError> {
        match answer {
            Ok(_) => Ok(OrderCancelAck::Canceled),
            Err(exc) if says_gone(&exc) => {
                tracing::debug!(
                    venue,
                    order_client_id = order_client_id.as_str(),
                    "cancel: order already gone"
                );
                Ok(OrderCancelAck::AlreadyGone)
            }
            Err(exc) => Err(exc),
        }
    }

    /// This answer, a [`OrderCancelAck::Canceled`] one stating the order's final `filled_qty` when the venue's answer
    /// held one ([`OrderCancelAck::CanceledFilled`]); every other answer as it is.
    #[must_use]
    pub fn stating_filled(self, filled_qty: Option<f64>) -> OrderCancelAck {
        match (self, filled_qty) {
            (OrderCancelAck::Canceled, Some(filled_qty)) => {
                OrderCancelAck::CanceledFilled { filled_qty }
            }
            (ack, _) => ack,
        }
    }
}

/// **The time a modify's answer is stamped with** (`OrderModified`, `OrderModifyRejected`, a modify
/// timeout included; the owner's ruling of 2026-11-12): the VENUE's time from the reply when the reply
/// states one (`stated`, read from the venue's own field by its bridge: which field is a venue fact),
/// else the moment the reply was received, read here. Never `0`, and never the order's own creation
/// time (`OrderRequest::ts`). A refusal made before anything was sent has no reply: it is stamped when
/// it is made. No consumer decides on this time
/// (`crates/vike-execution/tests/engine/pending_modify_price.rs`'s `the_fold_reads_no_modify_answers_time`).
pub fn modify_answer_time(stated: Option<i64>) -> i64 {
    stated.filter(|ts| *ts > 0).unwrap_or_else(vike_model::now_ms)
}

/// The NON-terminal advisory for a modify the venue refused or the transport could not deliver
/// (`OrderModifyRejected` maps the order back to modifiable). A refusal says why; an AMBIGUOUS
/// failure ([`E_TIMEOUT_AMBIGUOUS`](crate::transport::E_TIMEOUT_AMBIGUOUS): the PUT may have been
/// applied) says "outcome unknown" instead, because the order may NOT have kept its terms. `ts` is
/// [`modify_answer_time`]'s: a [`VenueApiError`] carries no venue time, so it is the receipt time.
/// Its error is the venue-words carrier ([`RefusalBridgeCoreOrder::modify_failed`]), but for a key the caller's table did
/// not give (a bridge's `VenueApiError` holding `ORDER_KEY_NOT_IN_TABLE`'s words), which is
/// `RefusalExecutionOrder::OrderKeyNotInTable`; a bridge that knows `err`'s code answers [`modify_refused`] with its own
/// variant instead.
pub fn modify_rejected(order_client_id: OrderIdKey, err: &VenueApiError, ts: i64) -> Event {
    if err.msg == ORDER_KEY_NOT_IN_TABLE {
        return modify_refused(
            order_client_id,
            err.refusal(),
            RefusalExecutionOrder::OrderKeyNotInTable,
            ts,
        );
    }
    modify_refused(order_client_id, err.refusal(), RefusalBridgeCoreOrder::modify_failed(err), ts)
}

/// **The typed door of every NON-terminal `OrderModifyRejected` a bridge answers** (decision 0319): `why`'s
/// `checked_error()` is the `error`, written alone; words no variant carries yet leave no `error` and no words.
/// `_refusal` is the record's catalog id (decision 0303: the venue's refusal `VenueRefused`, a modify never sent
/// `NotSent`, one that may have landed `OutcomeUnknown`), no longer written (the 4c step).
/// shortcut: `_refusal` is kept so the bridges' call sites need no edit in the 4c step; drop it with them.
/// `ts` is [`modify_answer_time`]'s.
pub fn modify_refused(
    order_client_id: OrderIdKey,
    _refusal: RefusalOrderId,
    why: impl ErrorEnum,
    ts: i64,
) -> Event {
    Event::OrderModifyRejected(OrderModifyRejected {
        order_client_id,
        timestamp: ts,
        denial: None,
        error: why.checked_error().map(vike_errors::NestedError::new),
    })
}

/// [`modify_rejected`] for a venue whose own code table also files venue codes as status-unknown:
/// a code `outcome_unknown` answers `true` for (the venue's `crate::error_kind::VenueTaxonomy::submit_outcome_unknown`)
/// is worded as the timeout sentinel is (`modify outcome unknown`: the modify may have been applied)
/// instead of as a refusal; a definite one keeps the venue's words. The one body behind binance's
/// (and aster's perp), bybit's and okx's `error_codes::modify_failed`, stamped `ts` as there.
pub fn modify_failed_with(
    order_client_id: OrderIdKey,
    err: &VenueApiError,
    outcome_unknown: fn(i64) -> bool,
    ts: i64,
) -> Event {
    modify_rejected(order_client_id, &err.clone().outcome_unknown_when(outcome_unknown), ts)
}

/// The NON-terminal advisory for a cancel the venue refused or the transport could not deliver, [`modify_rejected`]'s
/// twin: the order, if live, stays live. A refusal's error carries the venue's words
/// ([`RefusalBridgeCoreOrder::cancel_failed`]). An AMBIGUOUS failure ([`E_TIMEOUT_AMBIGUOUS`](crate::transport::E_TIMEOUT_AMBIGUOUS):
/// a reply lost after the send, or a venue code its table leaves open, [`VenueApiError::outcome_unknown_when`]) is
/// OUTCOME UNKNOWN (decision 0303), `order.outcome_unknown` and worded so, never as a refusal: the venue may have
/// cancelled the order. The venue's own word (its stream, a replay) or a read by the order client id
/// ([`cancel_read_back`]) resolves it; nothing sends it again. Stamped `0`, as every cancel answer is
/// (`crate::exec_actor::cancel_event`).
/// Its error is the venue-words carrier ([`RefusalBridgeCoreOrder::cancel_failed`]), but for a key the caller's table did
/// not give, as [`modify_rejected`]'s; a bridge that knows `err`'s code answers [`cancel_refused`] with its own variant
/// instead.
pub fn cancel_rejected(order_client_id: OrderIdKey, err: &VenueApiError) -> Event {
    if err.msg == ORDER_KEY_NOT_IN_TABLE {
        return cancel_refused(
            order_client_id,
            err.refusal(),
            RefusalExecutionOrder::OrderKeyNotInTable,
        );
    }
    cancel_refused(order_client_id, err.refusal(), RefusalBridgeCoreOrder::cancel_failed(err))
}

/// [`cancel_rejected`] of a failure whose words may be the bridge's own ([`VenueFailure`],
/// [`VenueRest::cancel_order_typed`]): the bridge's typed refusal and the catalog id its code names, so its own
/// sentence never reads as the venue's. A lost reply ([`E_TIMEOUT_AMBIGUOUS`]) is OUTCOME UNKNOWN in the shared words
/// whoever wrote its own, and words that are not the bridge's are [`cancel_rejected`]'s.
pub fn cancel_rejected_by(order_client_id: OrderIdKey, failure: &VenueFailure) -> Event {
    match failure.own {
        Some(_) if failure.err.code != E_TIMEOUT_AMBIGUOUS => {
            cancel_refused(order_client_id, failure.err.refusal(), failure)
        }
        _ => cancel_rejected(order_client_id, &failure.err),
    }
}

/// **The typed door of every NON-terminal `OrderCancelRejected` a bridge answers** ([`modify_refused`]'s twin): `why`'s
/// `checked_error()` is the `error`, written alone; words no variant carries yet leave no `error` and no words.
/// `_refusal` is the record's catalog id, no longer written ([`modify_refused`]'s shortcut). Stamped `0`, as every
/// cancel answer is. `crate::exec_actor::cancel_event` is the same answer for a loop's
/// `crate::exec_actor::ExecutionClientActorCancelOutcome`.
pub fn cancel_refused(
    order_client_id: OrderIdKey,
    _refusal: RefusalOrderId,
    why: impl ErrorEnum,
) -> Event {
    Event::OrderCancelRejected(OrderCancelRejected {
        order_client_id,
        timestamp: 0,
        error: why.checked_error().map(vike_errors::NestedError::new),
    })
}

/// **What a read by order client id answers a cancel** (decision 0303's read; decision 0171's lookup, the venue's
/// [`VenueRest::confirm_order`] or a loop's own): of `read`, what the lookup made of the order, only the order's
/// `OrderCanceled`, the one end a cancel is resolved by. Nothing else it says is: an accept (the order is past it),
/// an "absent" reject ([`venue_confirms_absent`]: no statement about a cancel), a fill (the order's stream carries it).
/// Empty = the read shows no cancel (the order rests, filled, or the read failed): the order stays live until the
/// venue's stream, its replay or reconcile ends it. Asked after a cancel of OUTCOME UNKNOWN ([`cancel_rejected`]) and
/// after one the venue only took with no stream to end it ([`OrderCancelAck::Requested`]).
pub fn cancel_read_back(order_client_id: OrderIdKey, read: Vec<Event>) -> Vec<Event> {
    read.into_iter()
        .filter(|e| matches!(e, Event::OrderCanceled(c) if c.order_client_id == order_client_id))
        .collect()
}

/// A venue's blocking REST order interface — one `ExecutionClientRest` wrapper turns any impl into a
/// `vike_execution::ExecutionClient`, and [`crate::exec_actor::run_loop`] drives it on an exec thread.
///
/// **Every door names its order by KEY** (decision 0317's N5″ amendment): the request's own `order_client_id`, or
/// the `key` handed beside `sessions`, the host's table the key came from (`AdapterInputs::order_sessions`). A
/// bridge renders a key to the venue's text there (`OrderSessions::render`), at the venue edge only. A key the
/// table did not give is refused before any door here is called (the shared actor's and `ExecutionClientRest`'s
/// bodies, through `vike_execution::render_order_key`), so an impl may assume its key renders. ⚠ A wrapper forwards
/// every door by hand, or the inner override is shadowed by the default.
pub trait VenueRest: Send {
    /// Shared submit flow for the core ingest: `[Submitted, Accepted|Rejected]`, or `[Submitted]` alone when the POST got no
    /// answer and its re-query found nothing ([`resolve_ambiguous_submit`]): the stream, the active confirm and the
    /// core's backstop speak from there.
    fn submit_order(&self, request: &OrderRequest, sessions: &OrderSessions) -> Vec<Event>;
    /// Idempotent cancel of the order keyed `key` ("unknown ≠ rejection" — an already-gone order is `Ok`, and says
    /// so: [`OrderCancelAck::AlreadyGone`]); a venue whose answer only takes the request says
    /// [`OrderCancelAck::Requested`]. Its failure is typed: one in this bridge's OWN words carries its refusal
    /// ([`VenueFailure::own`]), so [`crate::exec_actor::run_loop`]'s answer ([`cancel_rejected_by`]) names the
    /// bridge's id where the shared answer could only call the words the venue's; the venue's or the transport's
    /// words are `VenueFailure::from` a [`VenueApiError`].
    ///
    /// The ONE cancel door an impl writes: required, so a wrapper cannot forward [`Self::cancel_order`] alone and let
    /// this fall to a default that types nothing (the bridge's own refusal then read as the venue's words).
    fn cancel_order_typed(
        &self,
        key: OrderIdKey,
        sessions: &OrderSessions,
    ) -> Result<OrderCancelAck, VenueFailure>;

    /// [`Self::cancel_order_typed`] with its failure untyped, for a caller that reads the error's code and words
    /// alone. DEFAULT that projection; an override (a bridge whose typed door wraps this one) answers the same.
    fn cancel_order(
        &self,
        key: OrderIdKey,
        sessions: &OrderSessions,
    ) -> Result<OrderCancelAck, VenueApiError> {
        self.cancel_order_typed(key, sessions).map_err(|failure| failure.err)
    }

    /// What an order [`crate::exec_actor::run_loop`] refused BEFORE calling [`Self::submit_order`] says (it waited
    /// past `crate::exec_actor::too_old_to_send`): nothing was read, signed or sent. DEFAULT [`refused`]. A client
    /// that keeps something per order from the moment it was queued (alpaca's submitted symbol) drops it here, since
    /// no answer of the venue will ever end it. ⚠ A wrapper forwards it by hand, or an inner override is shadowed.
    fn submit_refused(&self, request: &OrderRequest, why: RefusalBridgeCoreOrder) -> Vec<Event> {
        refused(request, why)
    }

    /// ACTIVELY re-confirm the status of the order keyed `key`: the venue-side answer to the
    /// core's `Command::ConfirmOrder`, run on the adapter's OWN thread (via
    /// [`crate::exec_actor::ExecutionClientActor::with_confirm`]) so a truly-wedged adapter is prodded to
    /// re-query instead of only being waited on. Returns the authoritative event(s) to emit, in the
    /// ONE form of [`crate::confirm`] (a venue that looks an order up by order client id implements
    /// [`crate::confirm::ConfirmByOrderClientId`] and wires [`crate::confirm::confirm_closure`]): found → the
    /// order's state as events, absent → the terminal `OrderRejected` only for an order client id provably
    /// dispatched inside the venue's lookup window, a failed query → nothing. DEFAULT `vec![]` — a
    /// venue with no status re-query reports nothing (the watchdog's stage-2 reject still backstops
    /// it). NEVER runs on the core fold.
    fn confirm_order(&self, _key: OrderIdKey, _sessions: &OrderSessions, _ts: i64) -> Vec<Event> {
        Vec::new()
    }

    /// Modify a resting order in place. Takes the whole resting `order` so a venue can read
    /// `side`/current qty/price (Binance-futures modify needs them). DEFAULT: no-op — the venue can't modify natively, so the order keeps its terms (nothing
    /// vanishes). Override to hit a native modify endpoint; return `[OrderModified]` on success and
    /// `[OrderModifyRejected]` (non-terminal: the order keeps its terms) when the venue or transport
    /// refused or could not deliver it. Wired to `ExecutionClient::modify` by `ExecutionClientRest`.
    fn modify_order(
        &self,
        _order: &OrderRequest,
        _sessions: &OrderSessions,
        _new_quantity: Option<f64>,
        _new_price: Option<f64>,
    ) -> Vec<Event> {
        Vec::new()
    }

    /// Move a resting stop-limit's or take-profit's TRIGGER in place, with its qty and limit as
    /// [`Self::modify_order`] takes them (`vike_execution::ExecutionClient::modify_trigger` is the contract):
    /// return `[OrderModified]` carrying `new_trigger_price` on success, a non-terminal
    /// `[OrderModifyRejected]` otherwise. `run_loop` calls it for an actor that DECLARED it
    /// (`ExecutionClientActor::with_trigger_modify`). DEFAULT: refuse in words and send nothing, never the limit alone.
    /// ⚠ A wrapper forwards it by hand, or the inner override is shadowed by the refusal.
    fn modify_trigger(
        &self,
        order: &OrderRequest,
        _sessions: &OrderSessions,
        _new_quantity: Option<f64>,
        _new_price: Option<f64>,
        _new_trigger_price: f64,
    ) -> Vec<Event> {
        let why =
            vike_execution::execution_engine::RefusalExecutionOrder::TriggerModifyUnsupported {
                venue: order.venue,
            };
        vec![modify_refused(
            order.order_client_id,
            RefusalOrderId::VenueCapability,
            why,
            modify_answer_time(None),
        )]
    }

    /// The accept a replayed fill wrap `event` implies, when this client knows its order got no answer and
    /// [`crate::exec_actor::run_loop`] cannot: a client that sends its order's events itself returns it none to read.
    /// DEFAULT `None`, and `run_loop` reads every other client's own answer.
    /// [`crate::exec_actor::submit_fence::VenueRestOrderSubmitFence`] is the one override.
    fn accept_implied_by_replay(&self, _event: &Event) -> Option<Event> {
        None
    }

    /// Batch-submit. DEFAULT: fan out to `submit_order` (works on every venue immediately); each
    /// order still yields its own [Submitted, Accepted|Rejected] stream. Override for a native
    /// batch endpoint.
    fn submit_batch(&self, requests: &[OrderRequest], sessions: &OrderSessions) -> Vec<Event> {
        requests.iter().flat_map(|r| self.submit_order(r, sessions)).collect()
    }

    /// Batch-cancel of the orders keyed `keys`. DEFAULT: fan out to `cancel_order`; every key is attempted and the
    /// FIRST error is returned. Override for a native batch/mass-cancel endpoint.
    fn cancel_batch(
        &self,
        keys: &[OrderIdKey],
        sessions: &OrderSessions,
    ) -> Result<(), VenueApiError> {
        let mut first_err: Option<VenueApiError> = None;
        for &key in keys {
            if let Err(e) = self.cancel_order(key, sessions) {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }
}

/// A modify refused before anything was sent (a key the table did not give, one too old to send): the non-terminal
/// advisory, the order keeping its terms, stamped now ([`modify_refused`] with `order.not_sent`). The one form for every
/// bridge's own refusal of one.
pub fn modify_not_sent(order: &OrderRequest, why: impl ErrorEnum) -> Event {
    modify_refused(order.order_client_id, RefusalOrderId::NotSent, why, modify_answer_time(None))
}

/// A `vike_execution::ExecutionClient` over a venue REST client: `submit` runs the REST flow and
/// queues its [Submitted, Accepted|Rejected] into `pending` (the core pumps them through the bus
/// via `poll_events`); the authoritative OrderCanceled/fills arrive on the user-data WS through
/// the ingest channel. A key the table did not give is refused here, before `R` (`render_order_key`).
///
/// ⚠ The REST call runs ON the caller's thread: started on the core, it blocks the fold for a
/// round trip.
pub struct ExecutionClientRest<R: VenueRest> {
    pub rest: R,
    pending: std::collections::VecDeque<Event>,
    /// Last NON-idempotent cancel-path venue error. Each venue's own `cancel_order` swallows its
    /// idempotent "already gone" codes (e.g. Binance's −2011) before returning here, so only
    /// genuine cancel failures land in this field.
    pub last_cancel_error: Option<VenueApiError>,
}

impl<R: VenueRest> ExecutionClientRest<R> {
    pub fn new(rest: R) -> Self {
        ExecutionClientRest {
            rest,
            pending: std::collections::VecDeque::new(),
            last_cancel_error: None,
        }
    }
}

impl<R: VenueRest> vike_execution::ExecutionClient for ExecutionClientRest<R> {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        render_order_key(sessions, request.order_client_id)?;
        self.pending.extend(self.rest.submit_order(request, sessions));
        Ok(())
    }

    fn submit_batch(
        &mut self,
        requests: &[OrderRequest],
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        for request in requests {
            render_order_key(sessions, request.order_client_id)?;
        }
        self.pending.extend(self.rest.submit_batch(requests, sessions));
        Ok(())
    }

    fn cancel(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        render_order_key(sessions, key)?;
        if let Err(exc) = self.rest.cancel_order_typed(key, sessions) {
            self.cancel_failed(key, sessions, exc);
        }
        Ok(())
    }

    fn cancel_batch(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        for &key in keys {
            render_order_key(sessions, key)?;
        }
        if let Err(exc) = self.rest.cancel_batch(keys, sessions) {
            self.cancel_batch_failed(keys, exc);
        }
        Ok(())
    }

    fn modify(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        render_order_key(sessions, order.order_client_id)?;
        self.pending.extend(self.rest.modify_order(order, sessions, new_qty, new_price));
        Ok(())
    }

    fn modify_trigger(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Result<(), &'static str> {
        render_order_key(sessions, order.order_client_id)?;
        self.pending.extend(self.rest.modify_trigger(
            order,
            sessions,
            new_qty,
            new_price,
            new_trigger_price,
        ));
        Ok(())
    }

    fn poll_events(&mut self) -> Option<Event> {
        self.pending.pop_front()
    }
}

impl<R: VenueRest> ExecutionClientRest<R> {
    /// A cancel `R` refused: surfaced as a NON-terminal advisory (the order stays live) instead of buried in
    /// `last_cancel_error` where nothing reads it. The authoritative OrderCanceled still arrives over the user-data WS
    /// if the cancel later takes effect.
    fn cancel_failed(
        &mut self,
        order_client_id: OrderIdKey,
        sessions: &OrderSessions,
        exc: VenueFailure,
    ) {
        tracing::warn!(
            target: "vike_bridge_core::rest",
            order_client_id = %sessions.display(order_client_id),
            reason = %exc.err.msg,
            "cancel rejected"
        );
        self.pending.push_back(cancel_rejected_by(order_client_id, &exc));
        self.last_cancel_error = Some(exc.err);
    }

    /// A batch cancel `R` refused: the batch API returns one error for the whole batch, so it cannot be attributed to
    /// a single id. A NON-terminal advisory per id: over-reporting is safe because a spurious reject never changes
    /// status, so a genuine OrderCanceled still applies.
    fn cancel_batch_failed(&mut self, order_client_ids: &[OrderIdKey], exc: VenueApiError) {
        tracing::warn!(
            target: "vike_bridge_core::rest",
            count = order_client_ids.len(),
            reason = %exc.msg,
            "cancel batch rejected"
        );
        for &order_client_id in order_client_ids {
            self.pending.push_back(cancel_rejected(order_client_id, &exc));
        }
        self.last_cancel_error = Some(exc);
    }
}

#[cfg(test)]
mod ambiguous_submit_tests {
    use super::*;
    use std::assert_matches;
    use vike_order_sessions::test_support::{key, table};

    /// The mapping every REST venue depends on: live → managed Accepted (with the venue id); absent or
    /// inconclusive → NOTHING, so the order stays `Submitted` where the stuck-order ladder still sweeps
    /// it: never an id-less Accepted it does not, never a terminal on one read just after the POST.
    #[test]
    fn maps_live_absent_and_inconclusive() {
        // live at venue (order id came back) → managed OrderAccepted carrying that id
        match resolve_ambiguous_submit(key("c1"), 5, Ok(Some("od-1".into()))) {
            Some(Event::OrderAccepted(a)) => {
                assert_eq!(a.order_client_id, key("c1"));
                assert_eq!(a.venue_order_id.as_ref().map(|v| v.as_str()), Some("od-1"));
                assert_eq!(a.timestamp, 5);
            }
            other => panic!("expected OrderAccepted, got {other:?}"),
        }
        // not listed yet → nothing: the POST may still land, the ladder's confirm asks again
        assert_eq!(resolve_ambiguous_submit(key("c1"), 5, Ok(None)), None);
        // the evidence-backed verdict the confirm reaches for is its own function
        match venue_confirms_absent(key("c1"), 5) {
            Event::OrderRejected(r) => {
                assert_eq!(r.order_client_id, key("c1"));
                // "submit timed out; venue confirms order absent", rendered from the error
                let absent = RefusalBridgeCoreOrder::SubmitAbsent.checked_error();
                assert_eq!(r.error.map(vike_errors::NestedError::written), absent);
                assert!(absent.is_some());
            }
            other => panic!("expected OrderRejected, got {other:?}"),
        }
        // inconclusive re-query (transport error) → nothing, the ladder decides
        let failed = Err(VenueApiError { code: 0, msg: "x".into(), http_status: None });
        assert_eq!(resolve_ambiguous_submit(key("c1"), 5, failed), None);
    }

    /// The refusing exec thread bybit (`non_linear_perpetual_refusal`) and okx (`inverse_swap_refusal`)
    /// each carried a copy of: every submit is `[OrderSubmitted, OrderRejected(why)]` with the order's
    /// own order client id and ts and the reason verbatim, no cause; a cancel of what never rested is `Ok`.
    #[test]
    fn the_refusing_client_submits_then_rejects_every_order_with_the_reason() {
        let words = "okx exec REFUSES \"BTC-USD-SWAP\"".to_string();
        let said = RefusalBridgeCoreOrder::Said { words };
        let rest = VenueRestRefusing { why: Box::new(said.clone()) };
        let order =
            OrderRequest { order_client_id: key("c9"), timestamp: 77, ..Default::default() };
        match rest.submit_order(&order, &table()).as_slice() {
            [Event::OrderSubmitted(s), Event::OrderRejected(r)] => {
                assert_eq!((s.order_client_id, s.timestamp), (key("c9"), 77));
                assert_eq!((r.order_client_id, r.timestamp), (key("c9"), 77));
                // the reason verbatim, rendered from the error the refusal carries alone
                assert_eq!(said.to_string(), "okx exec REFUSES \"BTC-USD-SWAP\"");
                assert_eq!(r.error.map(vike_errors::NestedError::written), said.checked_error());
                assert!(r.cause.is_none());
                assert!(r.error.is_some(), "a typed refusal carries its error");
            }
            other => panic!("expected [Submitted, Rejected], got {other:?}"),
        }
        assert!(rest.cancel_order(key("c9"), &table()).is_ok());
        assert_eq!(
            rest.submit_batch(&[order.clone(), order], &table()).len(),
            4,
            "the batch fans out"
        );
    }

    /// B-15's safe variant through the real `run_loop`: the cancel of an order this thread refused ends
    /// `OrderCanceled`; the cancel of an order an earlier process placed (restored: the venue may still hold
    /// it) is the NON-terminal `OrderCancelRejected` carrying the refusal, so a later fill of it still lands.
    #[test]
    fn a_refusing_client_cancels_only_what_it_refused_itself() {
        let refusal = RefusalBridgeCoreOrder::PropertiesNotLoaded {
            venue: "okx".into(),
            symbol: "BTC-USD-SWAP".into(),
            why: "no row".into(),
        };
        let rest = VenueRestRefusing { why: Box::new(refusal.clone()) };
        rest.submit_order(
            &crate::execution_drive::limit(vike_model::Venue::Okx, "own", "BTC-USD-SWAP", 1.0, 1.0),
            &table(),
        );
        match crate::execution_drive::drive_cancel(&rest, "own").as_slice() {
            [Event::OrderCanceled(c)] => assert_eq!(c.order_client_id, key("own")),
            other => panic!("its own refused order ends cancelled, got {other:?}"),
        }
        match crate::execution_drive::drive_cancel(&rest, "restored").as_slice() {
            [Event::OrderCancelRejected(r)] => {
                assert_eq!(r.order_client_id, key("restored"));
                // never sent, in OUR words with the refusal's own error inside: never the transport's
                // `bridge.order.venue_unreached`
                let error =
                    &r.error.map(vike_errors::NestedError::written).expect("the refusal's error");
                let why = CarriedReason::of(&refusal);
                let ours = RefusalBridgeCoreOrder::CancelNotSentEarlierOrder { why };
                assert_eq!(Some(*error), ours.checked_error());
                assert_eq!(error.params(), [vike_errors::ParamValue::error(refusal.error_code())]);
                assert_eq!(
                    Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, error)),
                    Some(format!(
                        "{refusal}; this cancel was NOT sent, and an earlier process placed this order, so \
                         the venue may still hold it"
                    ))
                );
            }
            other => panic!("an earlier process's order is refused non-terminally, got {other:?}"),
        }
        // A second client on the same exec thread (a loop of its own builds one per command) knows it too.
        assert!(
            VenueRestRefusing { why: Box::new(RefusalBridgeCoreOrder::ExecThreadUnavailable) }
                .cancel_order(key("own"), &table())
                .is_ok()
        );
    }

    /// A cancel the venue took is `Canceled`; one it calls gone (by its own predicate) is `AlreadyGone`;
    /// any other answer stays the error, so it reaches the core as a non-terminal rejection.
    #[test]
    fn a_cancel_answer_is_canceled_gone_or_the_error() {
        let gone = |e: &VenueApiError| e.code == -2011;
        let err = |code| Err::<(), _>(VenueApiError { code, msg: "m".into(), http_status: None });
        let c1 = OrderClientId::new("c1");
        assert_eq!(
            OrderCancelAck::from_venue_answer("v", &c1, Ok(()), gone),
            Ok(OrderCancelAck::Canceled)
        );
        assert_eq!(
            OrderCancelAck::from_venue_answer("v", &c1, err(-2011), gone),
            Ok(OrderCancelAck::AlreadyGone)
        );
        assert_eq!(
            OrderCancelAck::from_venue_answer("v", &c1, err(-1003), gone).map_err(|e| e.code),
            Err(-1003)
        );
    }

    /// A refused modify keeps its venue reason; an ambiguous one says the outcome is unknown.
    #[test]
    fn modify_rejected_names_the_doubt_only_for_the_ambiguous_failure() {
        let error = |code| match modify_rejected(
            key("c1"),
            &VenueApiError { code, msg: "m".into(), http_status: None },
            7,
        ) {
            Event::OrderModifyRejected(r) => r.error.map(vike_errors::NestedError::written),
            other => panic!("expected OrderModifyRejected, got {other:?}"),
        };
        let words = || "m".to_string();
        assert_eq!(error(-4028), RefusalBridgeCoreOrder::Said { words: words() }.checked_error());
        // "modify outcome unknown (...): m"
        let unknown = RefusalBridgeCoreOrder::ModifyOutcomeUnknown { words: words() };
        assert_eq!(error(crate::transport::E_TIMEOUT_AMBIGUOUS), unknown.checked_error());
        assert!(error(-4028).is_some() && unknown.checked_error().is_some());
    }

    /// The owner's 2026-11-12 ruling: a modify's answer carries the venue's time when the reply states one,
    /// else the moment it was received; never `0`, never the order's own creation time.
    #[test]
    fn a_modify_answer_carries_the_venue_time_else_the_receipt_time() {
        assert_eq!(modify_answer_time(Some(1_794_000_000_123)), 1_794_000_000_123);
        let before = vike_model::now_ms();
        for unstated in [None, Some(0), Some(-1)] {
            let ts = modify_answer_time(unstated);
            assert!(ts >= before && ts <= vike_model::now_ms(), "{unstated:?} -> {ts}");
        }
        let refused = |e: Event| match e {
            Event::OrderModifyRejected(r) => r.timestamp,
            other => panic!("expected OrderModifyRejected, got {other:?}"),
        };
        let err = VenueApiError { code: -4028, msg: "m".into(), http_status: None };
        assert_eq!(refused(modify_rejected(key("c1"), &err, 42)), 42);
        // An order created long ago: its refusals are stamped now, not at its creation and not at 0.
        let order = OrderRequest { order_client_id: key("c1"), timestamp: 5, ..Default::default() };
        /// A venue that declares no trigger modify: the trait's default answers it.
        struct Plain;
        impl VenueRest for Plain {
            fn submit_order(&self, _: &OrderRequest, _: &OrderSessions) -> Vec<Event> {
                Vec::new()
            }
            fn cancel_order_typed(
                &self,
                _: OrderIdKey,
                _: &OrderSessions,
            ) -> Result<OrderCancelAck, VenueFailure> {
                Ok(OrderCancelAck::Canceled)
            }
        }
        let rest =
            VenueRestRefusing { why: Box::new(RefusalBridgeCoreOrder::ExecThreadUnavailable) };
        let sessions = table();
        for answer in [
            rest.modify_order(&order, &sessions, None, Some(1.0)),
            rest.modify_trigger(&order, &sessions, None, None, 1.0),
            Plain.modify_trigger(&order, &sessions, None, None, 1.0),
        ] {
            let [answer] = <[Event; 1]>::try_from(answer).expect("one answer");
            assert!(refused(answer) >= before, "stamped when made");
        }
    }

    /// The venue's status-unknown code is worded as the sentinel is, keeping the venue's message;
    /// a definite code keeps the venue's words; the sentinel itself stays "outcome unknown" even when
    /// the venue's predicate does not name it.
    #[test]
    fn modify_failed_with_words_the_venues_unknown_codes_as_the_sentinel() {
        let words = |code, unknown: fn(i64) -> bool| match modify_failed_with(
            key("c1"),
            &VenueApiError { code, msg: "m".into(), http_status: None },
            unknown,
            9,
        ) {
            Event::OrderModifyRejected(r) => {
                assert_eq!(r.order_client_id, key("c1"));
                assert_eq!(r.timestamp, 9, "the time it is given");
                r.error.map(vike_errors::NestedError::written)
            }
            other => panic!("expected OrderModifyRejected, got {other:?}"),
        };
        let unknown = RefusalBridgeCoreOrder::ModifyOutcomeUnknown { words: "m".into() };
        assert_eq!(
            unknown.to_string(),
            "modify outcome unknown (timed out after send; the venue may have applied it): m"
        );
        let unknown = unknown.checked_error();
        assert!(unknown.is_some());
        assert_eq!(words(-1007, |c| c == -1007), unknown);
        let said = RefusalBridgeCoreOrder::Said { words: "m".into() };
        assert_eq!(words(-4028, |c| c == -1007), said.checked_error());
        assert_eq!(words(crate::transport::E_TIMEOUT_AMBIGUOUS, |_| false), unknown);
    }

    /// A cancel's advisory says what the error says: a refusal its words and `order.venue_refused`, a never-sent one
    /// `order.not_sent`, and the sentinel, or a venue code the venue's rule leaves open, OUTCOME UNKNOWN: its own id and
    /// words, never a refusal's. An HTTP venue's error answers through the same builder, its outcome kept.
    #[test]
    fn a_cancel_of_unknown_outcome_is_never_worded_or_typed_a_refusal() {
        use crate::transport::E_TIMEOUT_AMBIGUOUS;
        use vike_utility::errors::FailureOutcome::{NotSent, OutcomeUnknown, Refused};
        // The error alone; its id's outcome is what the catalog id said.
        let answer = |err: &VenueApiError| match cancel_rejected(key("c1"), err) {
            Event::OrderCancelRejected(r) => {
                assert_eq!((r.order_client_id, r.timestamp), (key("c1"), 0));
                r.error.map(vike_errors::NestedError::written).expect("the error")
            }
            other => panic!("expected OrderCancelRejected, got {other:?}"),
        };
        let err = |code| VenueApiError { code, msg: "m".into(), http_status: None };
        let m = || "m".to_string();
        let said = RefusalBridgeCoreOrder::Said { words: m() };
        assert_eq!(
            (Some(answer(&err(-2010))), said.id().failure_outcome()),
            (said.checked_error(), Refused)
        );
        let unreached = RefusalBridgeCoreOrder::Unreached { words: m() };
        assert_eq!(
            (Some(answer(&err(0))), unreached.id().failure_outcome()),
            (unreached.checked_error(), NotSent)
        );
        // "cancel outcome unknown (...): m"
        let unknown = RefusalBridgeCoreOrder::CancelOutcomeUnknown { words: m() };
        assert_eq!(
            (Some(answer(&err(E_TIMEOUT_AMBIGUOUS))), unknown.id().failure_outcome()),
            (unknown.checked_error(), OutcomeUnknown)
        );

        let open = |code| code == 11094;
        assert_eq!(err(11094).outcome_unknown_when(open), err(E_TIMEOUT_AMBIGUOUS));
        assert_eq!(err(10009).outcome_unknown_when(open), err(10009));

        use crate::transport::http_error::{VenueApiHttpError, VenueApiHttpSpec};
        static SPEC: VenueApiHttpSpec = VenueApiHttpSpec {
            prefix: "X error",
            network_words: "network error: ",
            also_unknown: &[],
            empty_2xx_is_null: false,
            unreadable_2xx_on_write_unknown: true,
            server_error_on_write_unknown: true,
            redirect_on_write_unknown: true,
        };
        let http = |status: u16| SPEC.error(status, "m").to_venue_error();
        assert_eq!(
            http(0),
            VenueApiError { code: 0, msg: "X error 0: m".into(), http_status: None }
        );
        assert_eq!(http(VenueApiHttpError::STATUS_OUTCOME_UNKNOWN).code, E_TIMEOUT_AMBIGUOUS);
        assert_eq!(
            http(504).code,
            E_TIMEOUT_AMBIGUOUS,
            "a gateway status says nothing of the venue"
        );
        assert_eq!(http(404).code, 404);
    }

    /// The read after a cancel of unknown outcome answers it only with the order's own cancel: never its accept, an
    /// "absent" reject or another order's event.
    #[test]
    fn a_cancel_read_back_keeps_only_the_orders_cancel() {
        let canceled = |id: &str| {
            crate::exec_actor::cancel_event(
                key(id),
                crate::exec_actor::ExecutionClientActorCancelOutcome::Canceled,
            )
        };
        let accepted = Event::OrderAccepted(OrderAccepted {
            order_client_id: key("c1"),
            venue_order_id: Some("v1".into()),
            timestamp: 1,
        });
        let read =
            vec![accepted, canceled("c1"), canceled("c2"), venue_confirms_absent(key("c1"), 1)];
        assert_eq!(cancel_read_back(key("c1"), read), [canceled("c1")]);
        assert!(cancel_read_back(key("c1"), Vec::new()).is_empty());
    }

    /// A filled order re-query returns the venue id (the venue HAS the order), so the resolver emits
    /// OrderAccepted — the order is managed, and its fill follows on the user-data lane. The one
    /// thing it must never do for a venue-held order is synthesize a reject.
    #[test]
    fn venue_held_order_is_never_rejected() {
        assert_matches!(
            resolve_ambiguous_submit(key("c9"), 1, Ok(Some("v-9".into()))),
            Some(Event::OrderAccepted(_))
        );
    }
}
