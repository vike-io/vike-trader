use super::*;
use crate::execution::user_data::DealRefs;
use crate::transport::IG_HTTP;
use serde_json::json;
use std::assert_matches;
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};
use vike_bridge_core::execution_drive::error_of;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_errors::ErrorCode;
use vike_model::RefusalOrderId;
use vike_order_sessions::test_support::{key, table};

fn order(order_type: OrderType, qty: f64) -> OrderRequest {
    OrderRequest {
        data_delay: None,
        display_quantity: None,
        release: None,
        limit_offset: None,
        peg: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        account: None,
        combo_legs: Vec::new(),
        order_client_id: key("order-client-id-1"),
        venue: VENUE,
        symbol: "CS.D.EURUSD.MINI.IP".into(),
        side: 1,
        qty,
        order_type,
        price: Some(1.09),
        trigger_price: Some(1.08),
        reduce_only: false,
        time_in_force: vike_model::TimeInForce::Gtc,
        gtd_expiry: None,
        timestamp: 222,
        parent_order_id: None,
        linked_order_ids: vec![],
        order_list_id: None,
        contingency_type: None,
        weight: 0.0,
        stop: None,
        trail: None,
        extreme: None,
        on_close: false,
        margin_mode: None,
        trigger_by: None,
    }
}

fn err(status: u16, message: &str) -> VenueApiHttpError {
    IG_HTTP.error(status, message)
}

fn refs() -> OrderVenueIdRegistryDealReference {
    Arc::new(Mutex::new(DealRefs::default()))
}

/// The typed error a non-terminal advisory carries.
fn refusal_of(event: &Event) -> Option<ErrorCode> {
    match event {
        Event::OrderCancelRejected(_) | Event::OrderModifyRejected(_) => error_of(event),
        other => panic!("expected a non-terminal advisory, got {other:?}"),
    }
}

// --- an order the ladder left unsettled --------------------------------------------------------

fn nothing_read(_: i64) -> Result<String, String> {
    panic!("an open reads no activity history")
}

fn nothing_listed() -> Result<String, String> {
    panic!("an open reads no working-order list")
}

/// Ask about the rows due at `at` until nothing more is due then, the way the exec thread's loop does.
fn ask_all(
    book: &mut Unsettled,
    at: Instant,
    refs: &OrderVenueIdRegistryDealReference,
    ids: &Arc<Mutex<OrderVenueIdRegistry<OrderVenueId>>>,
    confirm: impl Fn(&str) -> Result<Value, VenueApiHttpError>,
) -> Vec<Event> {
    let mut out = Vec::new();
    while book.next_due().is_some_and(|due| due <= at) {
        let due = book.ask_due(at, 7, refs, ids, &table(), &confirm, nothing_read, nothing_listed);
        out.extend(due);
    }
    out
}

/// **A dead stop must not read as protection.** The POST was taken, all 7 `/confirms` failed, and the order went out
/// `Accepted` with no id. Asked again, IG says it refused the deal, and only `/confirms` carries that: the order ends as a
/// CANCEL in IG's words, because the FSM refuses `OrderRejected` from `Accepted` and the row would read live for ever.
#[test]
fn a_rejection_found_after_the_id_less_accept_ends_the_order_in_igs_words() {
    let (refs, ids, mut book) = (
        refs(),
        Arc::new(Mutex::new(OrderVenueIdRegistry::<OrderVenueId>::default())),
        Unsettled::default(),
    );
    refs.lock().unwrap().record(&"stop-1".into(), "REF1", false);
    let t0 = Instant::now();
    book.note_confirm(&"stop-1".into(), "REF1", false, true, true, t0);

    assert!(
        book.ask_due(
            t0,
            7,
            &refs,
            &ids,
            &table(),
            |_| panic!("not due yet"),
            nothing_read,
            nothing_listed
        )
        .is_empty()
    );
    let t1 = t0 + ASK_AGAIN_AFTER[0];
    let not_yet = |_: &str| Err(err(404, "error.service.execution.find"));
    assert!(ask_all(&mut book, t1, &refs, &ids, not_yet).is_empty(), "a miss settles nothing");
    assert_eq!(book.next_due(), Some(t1 + ASK_AGAIN_AFTER[1]), "the next pause of the backoff");

    let t2 = t1 + ASK_AGAIN_AFTER[1];
    let events = ask_all(&mut book, t2, &refs, &ids, |deal_ref| {
        assert_eq!(deal_ref, "REF1");
        Ok(json!({ "dealStatus": "REJECTED", "reason": "MARKET_CLOSED", "dealId": "DIAAA9" }))
    });
    // venue refused, in IG's code and the market details field that answers it
    let closed = RefusalIgOrder::MarketClosed { code: "MARKET_CLOSED".into() };
    assert_matches!(
        events.as_slice(),
        [Event::OrderCanceled(c)] if c.order_client_id == key("stop-1")
            && c.cause == vike_model::events::CancelCause::Refused
            && c.error.map(vike_errors::NestedError::written) == closed.checked_error()
    );
    assert_eq!(book.next_due(), None, "settled, not asked again");
    assert_eq!(
        refs.lock().unwrap().pending_for(&"stop-1".into()),
        None,
        "a refused deal is forgotten"
    );
    assert_eq!(
        ids.lock().unwrap().venue_order_id_of(key("stop-1")),
        None,
        "and no cancel can address it"
    );
}

/// The late answer that accepts teaches the `dealId`: the order the ladder left uncancellable can now be cancelled.
#[test]
fn an_answer_that_accepts_teaches_the_deal_id() {
    let (refs, ids, mut book) = (
        refs(),
        Arc::new(Mutex::new(OrderVenueIdRegistry::<OrderVenueId>::default())),
        Unsettled::default(),
    );
    let t0 = Instant::now();
    book.note_confirm(&"stop-2".into(), "REF2", false, true, true, t0);
    let events = ask_all(&mut book, t0 + ASK_AGAIN_AFTER[0], &refs, &ids, |_| {
        Ok(json!({ "dealStatus": "ACCEPTED", "dealId": "DIAAA2", "status": "OPEN" }))
    });
    assert_matches!(
        events.as_slice(),
        [Event::OrderAccepted(a)] if a.venue_order_id.as_ref().map(|v| v.as_str()) == Some("DIAAA2")
    );
    assert_eq!(
        ids.lock().unwrap().venue_order_id_of(key("stop-2")).map(OrderVenueId::as_str),
        Some("DIAAA2")
    );
}

/// An unknown create was not answered, so only a reply naming its reference may speak for it; a rejection then IS
/// the order's `OrderRejected`, because it was never accepted.
#[test]
fn an_unknown_create_needs_an_echo_and_is_rejected_not_cancelled() {
    let (refs, ids, mut book) = (
        refs(),
        Arc::new(Mutex::new(OrderVenueIdRegistry::<OrderVenueId>::default())),
        Unsettled::default(),
    );
    let t0 = Instant::now();
    book.note_confirm(&"c-3".into(), "REF3", true, false, false, t0);
    let t1 = t0 + ASK_AGAIN_AFTER[0];
    let other = |_: &str| Ok(json!({ "dealStatus": "REJECTED", "dealReference": "SOMEONE-ELSE" }));
    assert!(ask_all(&mut book, t1, &refs, &ids, other).is_empty(), "not ours: it says nothing");
    let t2 = t1 + ASK_AGAIN_AFTER[1];
    let events = ask_all(&mut book, t2, &refs, &ids, |_| {
        Ok(json!({ "dealStatus": "REJECTED", "dealReference": "REF3", "reason": "MARKET_CLOSED" }))
    });
    assert_matches!(events.as_slice(), [Event::OrderRejected(r)] if r.order_client_id == key("c-3"));
}

/// The two `reason` words of a `REJECTED` confirm that say IG does not know the deal's result (`UNKNOWN`,
/// `GENERAL_ERROR`: the confirms page's "Check transaction history"). Written by hand from that page: never captured.
const UNKNOWN_RESULTS: [&str; 2] = ["UNKNOWN", "GENERAL_ERROR"];

/// **IG-3: a `REJECTED` confirm whose reason says IG does not know the result refuses nothing**, on the re-ask too: the
/// deal may have been done, so the order is neither rejected nor (behind the id-less accept) cancelled, its reference
/// is kept for the stream's `OPU`, and the row keeps asking. Any other reason still ends it as before.
#[test]
fn a_rejection_whose_reason_says_ig_does_not_know_the_result_keeps_the_order_asked_about() {
    for reason in UNKNOWN_RESULTS {
        for (acked, accept_sent) in [(true, true), (true, false), (false, false)] {
            let (refs, ids, mut book) = (
                refs(),
                Arc::new(Mutex::new(OrderVenueIdRegistry::<OrderVenueId>::default())),
                Unsettled::default(),
            );
            refs.lock().unwrap().record(&"c-9".into(), "REF9", true);
            let t0 = Instant::now();
            book.note_confirm(&"c-9".into(), "REF9", true, acked, accept_sent, t0);
            let unknown = |_: &str| {
                Ok(json!({ "dealStatus": "REJECTED", "dealReference": "REF9", "reason": reason }))
            };
            let events = ask_all(&mut book, t0 + ASK_AGAIN_AFTER[0], &refs, &ids, unknown);
            assert!(events.is_empty(), "{reason} {acked} {accept_sent}: {events:?}");
            assert!(book.next_due().is_some(), "{reason}: still asked about");
            assert!(
                refs.lock().unwrap().pending_for(&"c-9".into()).is_some(),
                "{reason}: its reference is kept"
            );
        }
        assert!(
            map_confirm(
                key("c-9"),
                &table(),
                1,
                true,
                &json!({ "dealStatus": "REJECTED", "reason": reason })
            )
            .is_empty()
        );
    }
}

/// IG-3 on a cancel: IG does not know whether the DELETE took, so the cancel is OUTCOME UNKNOWN (the shared advisory,
/// never "IG rejected the cancel"), the stream keeps listening for the deletion and the order is read back.
#[test]
fn a_cancel_confirm_that_does_not_know_the_result_is_unconfirmed_and_the_stream_keeps_listening() {
    for reason in UNKNOWN_RESULTS {
        let (refs, mut book) = (refs(), Unsettled::default());
        let answer = cancel_working_order(
            &refs,
            &mut book,
            &"order-client-id-1".into(),
            &"DIAAA1".into(),
            |_| Ok(json!({"dealReference": "CANCELREF"})),
            |_| Ok(json!({"dealStatus": "REJECTED", "reason": reason})),
        )
        .unwrap_or_else(|| panic!("{reason}: an unknown cancel is said"));
        // outcome unknown
        let unknown = RefusalIgOrder::CancelUnconfirmedResultUnknown { reason: reason.into() };
        assert_eq!(refusal_of(&answer), unknown.checked_error(), "{reason}: {answer:?}");
        assert!(refs.lock().unwrap().awaits_stream("CANCELREF"), "{reason}");
        assert!(book.next_due().is_some(), "{reason}: read back");
    }
}

/// IG-3 on a modify: IG does not know whether the level moved, so the modify is unsettled and IG's working-order list
/// is read for the level, as for a modify whose answer was lost.
#[test]
fn a_modify_confirm_that_does_not_know_the_result_is_settled_by_the_working_order_list() {
    for reason in UNKNOWN_RESULTS {
        let (event, level_unknown) = modify_working_order(
            &order(OrderType::Limit, 1.0),
            &table(),
            None,
            Some(1.1),
            Some(&"D".into()),
            |_, _| Ok(json!({"dealReference": "R"})),
            |_| Ok(json!({"dealStatus": "REJECTED", "reason": reason})),
        );
        assert!(level_unknown, "{reason}: read back");
        // outcome unknown
        let unknown = RefusalIgOrder::ModifyUnconfirmedResultUnknown { reason: reason.into() };
        assert_eq!(refusal_of(&event), unknown.checked_error(), "{reason}: {event:?}");
    }
}

/// A reply that neither accepts nor rejects leaves the row asking.
#[test]
fn a_reply_that_says_nothing_keeps_the_order_asked_about() {
    let (refs, ids, mut book) = (
        refs(),
        Arc::new(Mutex::new(OrderVenueIdRegistry::<OrderVenueId>::default())),
        Unsettled::default(),
    );
    let t0 = Instant::now();
    book.note_confirm(&"c-4".into(), "REF4", true, true, true, t0);
    let t1 = t0 + ASK_AGAIN_AFTER[0];
    let silent = |_: &str| Ok(json!({ "dealId": "DIAAA4" }));
    assert!(ask_all(&mut book, t1, &refs, &ids, silent).is_empty());
    assert!(book.next_due().is_some());
    assert_eq!(ids.lock().unwrap().venue_order_id_of(key("c-4")), None);
}

/// The asking is bounded, and the pauses grow to a ceiling: IG meters these reads.
#[test]
fn the_asking_backs_off_and_stops() {
    let (refs, ids, mut book) = (
        refs(),
        Arc::new(Mutex::new(OrderVenueIdRegistry::<OrderVenueId>::default())),
        Unsettled::default(),
    );
    let t0 = Instant::now();
    book.note_confirm(&"c-5".into(), "REF5", true, true, true, t0);
    let not_yet = |_: &str| Err(err(404, "error.service.execution.find"));
    let mut at = t0;
    let mut pauses = Vec::new();
    let mut reads = 0;
    while let Some(due) = book.next_due() {
        pauses.push(due - at);
        at = due;
        assert!(ask_all(&mut book, at, &refs, &ids, not_yet).is_empty());
        reads += 1;
        assert!(reads < 100, "bounded");
    }
    assert_eq!(pauses[..3], ASK_AGAIN_AFTER[..3], "the first pauses are the backoff");
    assert_eq!(pauses.last(), Some(&ASK_AGAIN_AFTER[4]), "and it stays at its ceiling");
    assert!(at >= t0 + ASK_AGAIN_FOR, "it is left to the reconcile only past the bound");
    assert!(at < t0 + ASK_AGAIN_FOR + ASK_AGAIN_AFTER[4] + ASK_AGAIN_AFTER[4]);
}

// --- create: the symbol ------------------------------------------------------------------------

/// `EURUSD` was sent as the epic and answered HTTP 500 `error.service.create.working.order.generic`
/// — a code that names nothing. The refusal names the form to send.
#[test]
fn a_bare_pair_name_is_refused_naming_the_epic_form() {
    let why = non_epic_refusal("EURUSD").expect("a dotless symbol cannot be an epic");
    assert!(why.contains("CS.D.EURUSD.MINI.IP"), "{why}");
    assert!(why.contains("EURUSD"), "the refused symbol is named: {why}");
    assert!(non_epic_refusal("").is_some(), "an empty symbol is not an epic either");
    assert_eq!(non_epic_refusal("CS.D.EURUSD.MINI.IP"), None);
    assert_eq!(non_epic_refusal("IX.D.DAX.DAILY.IP"), None, "a non-FX epic is dotted too");
}

/// IG-2: ONE epic-shape rule. A name of three or four dotted segments, or in lower case, passed the old "has a dot"
/// test and was refused by the history lane's `is_ig_epic`; the order now refuses exactly what that rule refuses.
#[test]
fn the_order_refuses_exactly_what_is_ig_epic_refuses() {
    for name in [
        "CS.D.EURUSD",
        "CS.D.EURUSD.MINI",
        "CS.D.EURUSD.MINI.IP.X",
        "cs.d.eurusd.mini.ip",
        "CS.D..MINI.IP",
        "CS.D.EUR USD.MINI.IP",
        "EUR.USD",
    ] {
        assert!(!vike_catalog::is_ig_epic(name), "{name}");
        let why = non_epic_refusal(name).unwrap_or_else(|| panic!("{name} is refused"));
        assert!(why.contains(name) && why.contains("five upper-case dotted segments"), "{why}");
    }
    for epic in ["CS.D.EURUSD.MINI.IP", "IX.D.DAX.FBMU1.IP", "CS.D.EUR_USD.1.IP"] {
        assert_eq!(non_epic_refusal(epic), None, "{epic}");
    }
}

// --- cancel -------------------------------------------------------------------------------------

#[test]
fn only_an_accepted_deleted_confirm_is_a_cancel() {
    assert!(matches!(
        map_cancel_confirm(&json!({"dealStatus": "ACCEPTED", "status": "DELETED"})),
        ExecutionClientActorCancelOutcome::Canceled
    ));
    // The DELETE endpoint can only delete: an ACCEPTED confirm with no `status` is still the verdict.
    assert!(matches!(
        map_cancel_confirm(&json!({"dealStatus": "ACCEPTED"})),
        ExecutionClientActorCancelOutcome::Canceled
    ));
    match map_cancel_confirm(&json!({"dealStatus": "REJECTED", "reason": "ORDER_NOT_FOUND"})) {
        ExecutionClientActorCancelOutcome::Rejected(r, refusal) => {
            assert!(r.to_string().contains("ORDER_NOT_FOUND"), "{r}");
            assert_eq!(refusal, RefusalOrderId::VenueRefused, "IG's own refusal");
        }
        ExecutionClientActorCancelOutcome::Canceled => panic!("a REJECTED confirm is not a cancel"),
    }
    for odd in [
        json!({"dealStatus": "ACCEPTED", "status": "OPEN"}),
        json!({"dealStatus": "ACCEPTED", "status": "AMENDED"}),
        json!({"status": "DELETED"}),
        json!({}),
    ] {
        assert!(
            matches!(
                map_cancel_confirm(&odd),
                ExecutionClientActorCancelOutcome::Rejected(_, RefusalOrderId::OutcomeUnknown)
            ),
            "{odd}: neither a deletion nor a refusal"
        );
    }
}

#[test]
fn a_cancel_is_reported_from_the_confirm_not_from_the_delete() {
    let paths = RefCell::new(Vec::new());
    let mut book = Unsettled::default();
    let answer = cancel_working_order(
        &refs(),
        &mut book,
        &"order-client-id-1".into(),
        &"DIAAA1".into(),
        |path| {
            paths.borrow_mut().push(path.to_string());
            Ok(json!({"dealReference": "CANCELREF"}))
        },
        |r| {
            assert_eq!(r, "CANCELREF", "the DELETE's own reference is what gets confirmed");
            Ok(json!({"dealStatus": "ACCEPTED", "status": "DELETED", "dealId": "DIAAA1"}))
        },
    );
    assert_matches!(answer, Some(Event::OrderCanceled(c)) if c.order_client_id == key("order-client-id-1"));
    assert_eq!(*paths.borrow(), vec!["/workingorders/otc/DIAAA1".to_string()]);
    assert_eq!(book.next_due(), None, "a confirmed cancel reads nothing back");
}

/// The 200 of the DELETE alone used to be `Canceled`. A REJECTED confirm must now be a
/// NON-terminal rejection carrying IG's reason — the order may still rest.
#[test]
fn a_rejected_cancel_confirm_is_a_cancel_rejection_with_the_reason() {
    let mut book = Unsettled::default();
    let answer = cancel_working_order(
        &refs(),
        &mut book,
        &"order-client-id-1".into(),
        &"DIAAA1".into(),
        |_| Ok(json!({"dealReference": "R"})),
        |_| Ok(json!({"dealStatus": "REJECTED", "reason": "ORDER_NOT_FOUND"})),
    );
    let answer = answer.expect("a refused cancel is said");
    let refused = RefusalIgOrder::CancelRejected { reason: "ORDER_NOT_FOUND".into() };
    assert_eq!(refusal_of(&answer), refused.checked_error(), "{answer:?}");
    assert_eq!(book.next_due(), None, "IG's refusal is no unknown outcome");
}

/// IG refused the DELETE (or it provably never left): the shared advisory over the error's own outcome, no confirm,
/// no read back.
#[test]
fn a_refused_delete_carries_ig_error_code_and_never_asks_for_a_confirm() {
    let (refused, unsent) =
        (err(404, "error.service.order.not-found"), err(0, "network error: connection refused"));
    for (failed, want) in [
        // venue refused, in the transport's words of IG's error code
        (refused.clone(), RefusalBridgeCoreOrder::Said { words: refused.to_string() }),
        // not sent
        (unsent.clone(), RefusalBridgeCoreOrder::Unreached { words: unsent.to_string() }),
    ] {
        let (asked, mut book) = (Cell::new(false), Unsettled::default());
        let answer = cancel_working_order(
            &refs(),
            &mut book,
            &"order-client-id-1".into(),
            &"DIAAA1".into(),
            |_| Err(failed.clone()),
            |_| {
                asked.set(true);
                Ok(json!({}))
            },
        )
        .expect("a failed DELETE is said");
        assert_eq!(refusal_of(&answer), want.checked_error(), "{failed}");
        assert!(!asked.get());
        assert_eq!(book.next_due(), None, "{failed}: read nothing back");
    }
}

/// **S4b IG-1: a DELETE whose reply was lost after the write is OUTCOME UNKNOWN, not a refusal** (it read "never sent",
/// status 0, and was answered refused while IG may have deleted the order). The shared advisory says so with
/// `order.outcome_unknown`, the DELETE is not sent again (there is no reference to confirm), and the order is read back.
#[test]
fn a_delete_whose_reply_was_lost_is_an_unknown_cancel_read_back_and_never_resent() {
    for lost in [
        err(VenueApiHttpError::STATUS_OUTCOME_UNKNOWN, "network error: connection reset"),
        err(504, "gateway timeout"),
        err(VenueApiHttpError::STATUS_OUTCOME_UNKNOWN, "http 500, outcome unknown: system.error"),
    ] {
        let (deletes, mut book) = (Cell::new(0), Unsettled::default());
        let answer = cancel_working_order(
            &refs(),
            &mut book,
            &"order-client-id-1".into(),
            &"DIAAA1".into(),
            |_| {
                deletes.set(deletes.get() + 1);
                Err(lost.clone())
            },
            |_| panic!("a lost DELETE has no reference to confirm"),
        )
        .expect("an unknown cancel is said");
        // outcome unknown
        let unknown = RefusalBridgeCoreOrder::CancelOutcomeUnknown { words: lost.to_string() };
        assert_eq!(refusal_of(&answer), unknown.checked_error(), "{lost}");
        assert_eq!(deletes.get(), 1, "{lost}: sent once");
        assert!(book.next_due().is_some(), "{lost}: read back");
    }
}

#[test]
fn a_delete_without_a_reference_cannot_be_confirmed_so_it_is_not_a_cancel() {
    let mut book = Unsettled::default();
    let answer = cancel_working_order(
        &refs(),
        &mut book,
        &"order-client-id-1".into(),
        &"DIAAA1".into(),
        |_| Ok(json!({})),
        |_| panic!("there is no reference to confirm"),
    )
    .expect("said");
    // outcome unknown
    assert_eq!(
        refusal_of(&answer),
        RefusalIgOrder::CancelUnconfirmedNoReference.checked_error(),
        "{answer:?}"
    );
    assert!(book.next_due().is_some(), "read back");
}

/// The confirm never answering is NOT a cancel (non-terminal), and the cancel's reference is taught
/// to the STREAM so IG's streamed DELETED confirm — if the cancel landed — still terminalizes the
/// order. The submit-time `order_client_id -> dealReference` half (what the watchdog asks IG with) is left alone.
#[test]
fn an_unanswered_cancel_confirm_is_unconfirmed_and_teaches_the_stream_the_reference() {
    let (deal_refs, mut book) = (refs(), Unsettled::default());
    deal_refs.lock().unwrap().record(&"order-client-id-1".into(), "SUBMITREF", false);
    let answer = cancel_working_order(
        &deal_refs,
        &mut book,
        &"order-client-id-1".into(),
        &"DIAAA1".into(),
        |_| Ok(json!({"dealReference": "CANCELREF"})),
        |_| Err(err(404, "error.service.execution.find")),
    )
    .expect("an unconfirmed cancel is said");
    // outcome unknown, naming the cancel's reference
    let unconfirmed = RefusalIgOrder::CancelUnconfirmedNoConfirm {
        deal_ref: "CANCELREF".into(),
        status: 404,
        words: "error.service.execution.find".into(),
    };
    assert_eq!(refusal_of(&answer), unconfirmed.checked_error(), "{answer:?}");
    assert!(book.next_due().is_some(), "read back");
    let g = deal_refs.lock().unwrap();
    assert_eq!(g.order_client_id_for("CANCELREF"), Some("order-client-id-1".into()));
    assert_eq!(
        g.pending_for(&"order-client-id-1".into()).map(|p| p.deal_ref).as_deref(),
        Some("SUBMITREF"),
        "the watchdog's order client id -> dealReference half is untouched"
    );
}

/// ...and the streamed DELETED confirm for that reference decodes to the terminal.
#[test]
fn the_streamed_deleted_confirm_of_a_recorded_cancel_reference_terminalizes() {
    use crate::execution::event_mapper::decode_trade_confirm;
    let deal_refs = refs();
    let _ = cancel_working_order(
        &deal_refs,
        &mut Unsettled::default(),
        &"order-client-id-1".into(),
        &"DIAAA1".into(),
        |_| Ok(json!({"dealReference": "CANCELREF"})),
        |_| Err(err(0, "network error")),
    );
    let order_client_id =
        deal_refs.lock().unwrap().order_client_id_for("CANCELREF").expect("recorded").key;
    let events = decode_trade_confirm(
        &json!({"dealStatus": "ACCEPTED", "status": "DELETED", "dealReference": "CANCELREF"}),
        order_client_id,
        1,
    );
    assert_matches!(&events[..], [Event::OrderCanceled(c)] if c.order_client_id == key("order-client-id-1"));
}

/// A `GET /history/activity` v3 body (`detailed=true`) of one row whose action is `action` on `affected`, in the documented
/// shape (hand-written: no deletion row was captured; the measured fact is that the row of a deleted working order names
/// the order in `affectedDealId` and carries a new `dealId` of its own).
fn activity_row(action: &str, affected: &str, status: &str) -> String {
    json!({ "activities": [{
        "date": "2026-11-23T10:00:05", "epic": "CS.D.EURUSD.MINI.IP", "period": "-", "dealId": "DIAAANEW1",
        "channel": "PUBLIC_WEB_API", "type": "WORKING_ORDER", "status": status, "description": "Working order deleted",
        "details": { "dealReference": "IGREF1", "actions": [{ "actionType": action, "affectedDealId": affected }] }
    }], "metadata": { "paging": { "size": 1, "next": null } } })
    .to_string()
}

/// One ask of a cancel row due at `at`: `list` is the working-order list, `None` when it must not be read.
fn ask_cancel(
    book: &mut Unsettled,
    at: Instant,
    refs: &OrderVenueIdRegistryDealReference,
    ids: &Arc<Mutex<OrderVenueIdRegistry<OrderVenueId>>>,
    activity: Result<String, String>,
    list: Option<Result<String, String>>,
) -> Vec<Event> {
    book.ask_due(
        at,
        7,
        refs,
        ids,
        &table(),
        |_| panic!("a cancel reads no confirm"),
        |_| activity,
        || list.expect("the list is read only when the activity names no deletion"),
    )
}

/// **S4b IG-1: a cancel of unknown outcome settles on IG's own word, and only on it.** The activity row of the order
/// DELETED ends it, once (`OrderCanceled`; the stream's copy of a known reference finds nothing; no `dealId` is left to
/// address it). IG still listing it says the DELETE did not land: nothing to send, the row ends. Neither (the activity is
/// late, or the order FILLED: a `..._FILLED` row is no deletion) is asked again, and so is a read that fails.
#[test]
fn a_cancel_of_unknown_outcome_settles_on_igs_activity_or_its_working_order_list() {
    let ids = || {
        let ids = Arc::new(Mutex::new(OrderVenueIdRegistry::<OrderVenueId>::default()));
        ids.lock().unwrap().bind(key("order-client-id-1"), "DIAAA1".into());
        ids
    };
    let listed = json!({ "workingOrders": [{ "workingOrderData": {
        "dealId": "DIAAA1", "epic": "CS.D.EURUSD.MINI.IP", "direction": "BUY",
        "orderType": "LIMIT", "orderSize": 1.0, "orderLevel": 1.09 } }] })
    .to_string();
    let gone = json!({ "workingOrders": [] }).to_string();
    let t0 = Instant::now();
    let due = t0 + ASK_AGAIN_AFTER[0];

    for action in ["WORKING_ORDER_DELETED", "LIMIT_ORDER_DELETED", "STOP_ORDER_DELETED"] {
        let (refs, ids, mut book) = (refs(), ids(), Unsettled::default());
        refs.lock().unwrap().record_stream_only(&"order-client-id-1".into(), "CANCELREF");
        book.note_cancel(&"order-client-id-1".into(), &"DIAAA1".into(), Some("CANCELREF"), 0, t0);
        let deleted = Ok(activity_row(action, "DIAAA1", "ACCEPTED"));
        assert_matches!(
            ask_cancel(&mut book, due, &refs, &ids, deleted, None).as_slice(),
            [Event::OrderCanceled(c)] if c.order_client_id == key("order-client-id-1"),
            "{action}"
        );
        assert_eq!(book.next_due(), None, "{action}: settled");
        assert!(!refs.lock().unwrap().awaits_stream("CANCELREF"), "{action}: ended once");
        assert_eq!(
            ids.lock().unwrap().venue_order_id_of(key("order-client-id-1")),
            None,
            "{action}"
        );
    }

    let (refs, ids, mut book) = (refs(), ids(), Unsettled::default());
    book.note_cancel(&"order-client-id-1".into(), &"DIAAA1".into(), None, 0, t0);
    let quiet = Ok(json!({ "activities": [] }).to_string());
    assert!(ask_cancel(&mut book, due, &refs, &ids, quiet.clone(), Some(Ok(listed))).is_empty());
    assert_eq!(book.next_due(), None, "still listed: the DELETE did not land");
    assert!(ids.lock().unwrap().venue_order_id_of(key("order-client-id-1")).is_some(), "it rests");

    for (activity, list) in [
        (quiet.clone(), Some(Ok(gone.clone()))),
        (Ok(activity_row("LIMIT_ORDER_FILLED", "DIAAA1", "ACCEPTED")), Some(Ok(gone.clone()))),
        (Ok(activity_row("WORKING_ORDER_DELETED", "DIAAA9", "ACCEPTED")), Some(Ok(gone.clone()))),
        (Ok(activity_row("WORKING_ORDER_DELETED", "DIAAA1", "REJECTED")), Some(Ok(gone.clone()))),
        (quiet.clone(), Some(Err("IG error 1: timed out".to_string()))),
        (Err("IG error 1: timed out".to_string()), None),
    ] {
        let mut book = Unsettled::default();
        book.note_cancel(&"order-client-id-1".into(), &"DIAAA1".into(), None, 0, t0);
        let shown = format!("{activity:?} {list:?}");
        assert!(ask_cancel(&mut book, due, &refs, &ids, activity, list).is_empty(), "{shown}");
        assert_eq!(book.next_due(), Some(due + ASK_AGAIN_AFTER[1]), "asked again: {shown}");
    }
}

/// A cancel the stream ended meanwhile (it read the DELETE's own `DELETED`) is not asked about: nothing is read.
#[test]
fn a_cancel_the_stream_ended_is_not_asked_about() {
    let (refs, ids, mut book) = (
        refs(),
        Arc::new(Mutex::new(OrderVenueIdRegistry::<OrderVenueId>::default())),
        Unsettled::default(),
    );
    refs.lock().unwrap().record_stream_only(&"order-client-id-1".into(), "CANCELREF");
    let t0 = Instant::now();
    book.note_cancel(&"order-client-id-1".into(), &"DIAAA1".into(), Some("CANCELREF"), 0, t0);
    assert!(refs.lock().unwrap().take_stream_only("CANCELREF").is_some(), "the stream ends it");
    let events = book.ask_due(
        t0 + ASK_AGAIN_AFTER[0],
        7,
        &refs,
        &ids,
        &table(),
        |_| panic!("nothing is read"),
        |_| panic!("nothing is read"),
        || panic!("nothing is read"),
    );
    assert!(events.is_empty());
    assert_eq!(book.next_due(), None);
}

// --- modify --------------------------------------------------------------------------------------

fn modify(
    o: &OrderRequest,
    new_qty: Option<f64>,
    new_price: Option<f64>,
    deal_id: Option<&str>,
    put: Result<serde_json::Value, VenueApiHttpError>,
    confirm: Result<serde_json::Value, VenueApiHttpError>,
) -> Event {
    let deal_id = deal_id.map(OrderVenueId::new);
    modify_working_order(o, &table(), new_qty, new_price, deal_id.as_ref(), |_, _| put, |_| confirm)
        .0
}

#[test]
fn the_modify_body_is_level_type_time_in_force_and_goodtilldate_with_no_size() {
    let limit = build_modify_body(&order(OrderType::Limit, 1.0), 1.0923);
    assert_eq!(
        limit,
        json!({
            "level": "1.09230",
            "type": "LIMIT",
            "timeInForce": "GOOD_TILL_CANCELLED",
            "goodTillDate": null,
        })
    );
    assert_eq!(build_modify_body(&order(OrderType::Stop, 1.0), 1.07)["type"], "STOP");
    assert!(limit.get("size").is_none(), "IG's PUT has no size field");
}

#[test]
fn a_price_modify_puts_to_the_deal_and_is_modified_on_a_status_amended_confirm() {
    let o = order(OrderType::Limit, 2.0);
    let seen = RefCell::new(None);
    let before = vike_model::now_ms();
    let (event, _) = modify_working_order(
        &o,
        &table(),
        None,
        Some(1.1),
        Some(&"DIAAA1".into()),
        |path, body| {
            *seen.borrow_mut() = Some((path.to_string(), body.clone()));
            Ok(json!({"dealReference": "AMENDREF"}))
        },
        |r| {
            assert_eq!(r, "AMENDREF");
            Ok(json!({"dealStatus": "ACCEPTED", "status": "AMENDED", "dealId": "DIAAA1"}))
        },
    );
    let (path, body) = seen.into_inner().expect("the PUT was sent");
    assert_eq!(path, "/workingorders/otc/DIAAA1");
    assert_eq!(body["level"], "1.10000");
    match event {
        Event::OrderModified(m) => {
            assert_eq!(m.order_client_id, key("order-client-id-1"));
            assert_eq!(m.venue_order_id.as_ref().map(|v| v.as_str()), Some("DIAAA1"));
            assert_eq!(m.new_price, Some(1.1));
            assert_eq!(m.new_qty, None, "the size did not move, so none is claimed");
            assert!(m.timestamp >= before, "stamped when IG answered, not at the order's creation");
        }
        other => panic!("expected OrderModified, got {other:?}"),
    }
}

/// The trait-level modify may carry the order's OWN qty alongside the price; that is not a resize.
#[test]
fn restating_the_orders_own_size_is_not_a_size_change() {
    let o = order(OrderType::Limit, 2.0);
    let event = modify(
        &o,
        Some(2.0),
        Some(1.1),
        Some("DIAAA1"),
        Ok(json!({"dealReference": "R"})),
        Ok(json!({"dealStatus": "ACCEPTED", "status": "AMENDED"})),
    );
    assert_matches!(event, Event::OrderModified(_));
}

#[test]
fn a_size_change_is_an_explicit_modify_rejection_and_sends_nothing() {
    let o = order(OrderType::Limit, 2.0);
    let (event, _) = modify_working_order(
        &o,
        &table(),
        Some(3.0),
        Some(1.1),
        Some(&"DIAAA1".into()),
        |_, _| panic!("IG's PUT cannot change a size, so nothing is sent"),
        |_| panic!("nothing to confirm"),
    );
    // venue capability: IG's PUT moves the level only
    assert_eq!(
        refusal_of(&event),
        RefusalIgOrder::SizeNotModifiable { asked: 3.0, size: 2.0 }.checked_error(),
        "{event:?}"
    );
}

#[test]
fn the_unmodifiable_cases_each_say_why() {
    let limit = order(OrderType::Limit, 1.0);
    // Each refused before the PUT: what IG cannot hold, or what the node holds nothing for.
    let market = modify(
        &order(OrderType::Market, 1.0),
        None,
        Some(1.1),
        Some("D"),
        Ok(json!({})),
        Ok(json!({})),
    );
    // modify refused: nothing rests
    assert_eq!(refusal_of(&market), RefusalIgOrder::ModifyNotResting.checked_error());
    // not sent: no dealId known to this process
    let no_deal_id = RefusalIgOrder::ModifyNoDealId { order: "order-client-id-1".into() };
    let no_deal = modify(&limit, None, Some(1.1), None, Ok(json!({})), Ok(json!({})));
    assert_eq!(refusal_of(&no_deal), no_deal_id.checked_error());
    // not sent: no price
    let priceless = modify(&limit, None, None, Some("D"), Ok(json!({})), Ok(json!({})));
    let no_level = |new_price: Option<f64>| {
        RefusalIgOrder::ModifyNoLevel { new_price: format!("{new_price:?}") }.checked_error()
    };
    assert_eq!(refusal_of(&priceless), no_level(None));
    // a non-finite / non-positive price
    for p in [f64::NAN, 0.0, -1.0] {
        let event = modify(&limit, None, Some(p), Some("D"), Ok(json!({})), Ok(json!({})));
        assert_eq!(refusal_of(&event), no_level(Some(p)), "{p}");
    }
    // a market order has nothing resting, nor has a kind this bridge builds no order for (never modified as a STOP)
    for kind in [
        OrderType::Market,
        OrderType::StopLimit,
        OrderType::TakeProfit,
        OrderType::Unrecognized("market_if_touched".into()),
    ] {
        let event = modify(
            &order(kind.clone(), 1.0),
            None,
            Some(1.1),
            Some("D"),
            Ok(json!({})),
            Ok(json!({})),
        );
        assert_eq!(refusal_of(&event), RefusalIgOrder::ModifyNotResting.checked_error(), "{kind}");
    }
}

#[test]
fn a_refused_put_carries_ig_reason() {
    let failed = err(400, "error.service.update.working.order.level");
    let event = modify(
        &order(OrderType::Limit, 1.0),
        None,
        Some(1.1),
        Some("D"),
        Err(failed.clone()),
        Ok(json!({})),
    );
    // venue refused, in the transport's words of IG's error code
    let said = RefusalBridgeCoreOrder::Said { words: failed.to_string() };
    assert_eq!(refusal_of(&event), said.checked_error());
}

#[test]
fn a_rejected_modify_confirm_is_a_modify_rejection_with_the_reason() {
    let event = modify(
        &order(OrderType::Limit, 1.0),
        None,
        Some(1.1),
        Some("D"),
        Ok(json!({"dealReference": "R"})),
        Ok(json!({"dealStatus": "REJECTED", "reason": "ORDER_LEVEL_TOO_CLOSE"})),
    );
    let refused = RefusalIgOrder::ModifyRejected { reason: "ORDER_LEVEL_TOO_CLOSE".into() };
    assert_eq!(refusal_of(&event), refused.checked_error());
}

#[test]
fn an_accepted_confirm_that_is_not_an_amendment_is_not_a_modification() {
    for odd in [
        json!({"dealStatus": "ACCEPTED", "status": "OPEN"}),
        json!({"dealStatus": "ACCEPTED"}),
        json!({}),
    ] {
        let event = modify(
            &order(OrderType::Limit, 1.0),
            None,
            Some(1.1),
            Some("D"),
            Ok(json!({"dealReference": "R"})),
            Ok(odd.clone()),
        );
        assert_matches!(event, Event::OrderModifyRejected(_), "{odd}");
    }
}

/// **S4b IG-4: the PUT's reply was lost after the write, so IG may have moved the level**: the shared modify answer of
/// OUTCOME UNKNOWN (`order.outcome_unknown`), never a refusal. A refusal IG answered, or a failure provably before the
/// write, is the same builder over its own outcome.
#[test]
fn a_modify_whose_reply_was_lost_says_the_outcome_is_unknown() {
    let unknown = |failed: &VenueApiHttpError| RefusalBridgeCoreOrder::ModifyOutcomeUnknown {
        words: failed.to_string(),
    };
    let (timed_out, gateway, invalid, unsent) = (
        err(VenueApiHttpError::STATUS_OUTCOME_UNKNOWN, "network error: timed out"),
        err(504, "gateway"),
        err(400, "invalid.level"),
        err(0, "network error: connection refused"),
    );
    for (failed, want) in [
        // outcome unknown
        (timed_out.clone(), unknown(&timed_out)),
        (gateway.clone(), unknown(&gateway)),
        // venue refused
        (invalid.clone(), RefusalBridgeCoreOrder::Said { words: invalid.to_string() }),
        // not sent
        (unsent.clone(), RefusalBridgeCoreOrder::Unreached { words: unsent.to_string() }),
    ] {
        let event = modify(
            &order(OrderType::Limit, 1.0),
            None,
            Some(1.1),
            Some("D"),
            Err(failed.clone()),
            Ok(json!({})),
        );
        assert_eq!(refusal_of(&event), want.checked_error(), "{failed}");
    }
}

/// The PUT landed but IG's answer was lost: the honest event says the level is UNCONFIRMED (and
/// non-terminal) rather than claiming a modification or staying silent.
#[test]
fn a_modify_whose_confirm_never_answers_says_it_is_unconfirmed() {
    let missing_ref = modify(
        &order(OrderType::Limit, 1.0),
        None,
        Some(1.1),
        Some("D"),
        Ok(json!({})),
        Ok(json!({})),
    );
    // outcome unknown
    assert_eq!(
        refusal_of(&missing_ref),
        RefusalIgOrder::ModifyUnconfirmedNoReference.checked_error()
    );
    let lost = modify(
        &order(OrderType::Limit, 1.0),
        None,
        Some(1.1),
        Some("D"),
        Ok(json!({"dealReference": "AMENDREF"})),
        Err(err(404, "error.service.execution.find")),
    );
    // outcome unknown, naming the modify's reference
    let unconfirmed = RefusalIgOrder::ModifyUnconfirmedNoConfirm {
        deal_ref: "AMENDREF".into(),
        status: 404,
        words: "error.service.execution.find".into(),
    };
    assert_eq!(refusal_of(&lost), unconfirmed.checked_error());
}

/// **What IG may have moved is read back, and nothing else.** A modify whose PUT answer, reference or confirm was lost
/// says so (`true`: the exec thread reads IG's working orders for it); one IG answered either way does not.
#[test]
fn only_a_modify_whose_answer_was_lost_is_read_back() {
    let asks = |put: Result<Value, VenueApiHttpError>,
                confirm: Result<Value, VenueApiHttpError>| {
        let o = order(OrderType::Limit, 1.0);
        let deal_id = OrderVenueId::new("D");
        modify_working_order(&o, &table(), None, Some(1.1), Some(&deal_id), |_, _| put, |_| confirm)
            .1
    };
    let unknown = VenueApiHttpError::STATUS_OUTCOME_UNKNOWN;
    assert!(asks(Err(err(unknown, "network error: timed out")), Ok(json!({}))));
    assert!(asks(Err(err(504, "gateway")), Ok(json!({}))));
    assert!(asks(Ok(json!({})), Ok(json!({}))), "a reply with no reference to confirm");
    let lost = Err(err(404, "error.service.execution.find"));
    assert!(asks(Ok(json!({"dealReference": "R"})), lost));
    let modified = Ok(json!({"dealStatus": "ACCEPTED", "status": "AMENDED"}));
    assert!(!asks(Ok(json!({"dealReference": "R"})), modified));
    let refused = Ok(json!({"dealStatus": "REJECTED", "reason": "ORDER_LEVEL_TOO_CLOSE"}));
    assert!(!asks(Ok(json!({"dealReference": "R"})), refused));
    assert!(!asks(Err(err(400, "invalid.level")), Ok(json!({}))));
}

/// **A modify nothing confirmed settles to the level IG lists** (IG5: a modify to 0.9196 lost its answer and the
/// platform kept 0.948 with nothing left to read it). Moved: `OrderModified` to IG's level, and the row ends. Kept (the
/// modify did not land) or gone (the order no longer rests): nothing to send, and the row ends too. A list that cannot
/// be read is asked again; a later modify's row replaces the first, and a confirmed modify drops it.
#[test]
fn a_modify_nothing_confirmed_settles_to_the_level_ig_lists() {
    let (refs, ids) =
        (refs(), Arc::new(Mutex::new(OrderVenueIdRegistry::<OrderVenueId>::default())));
    let stop = OrderRequest { trigger_price: Some(0.948), ..order(OrderType::Stop, 1.0) };
    let listed = |level: f64| {
        json!({ "workingOrders": [{ "workingOrderData": {
            "dealId": "DIAAA1", "epic": "CS.D.EURUSD.MINI.IP", "direction": "SELL",
            "orderType": "STOP", "orderSize": 1.0, "orderLevel": level } }] })
        .to_string()
    };
    let ask = |book: &mut Unsettled, at: Instant, list: Result<String, String>| {
        book.ask_due(
            at,
            7,
            &refs,
            &ids,
            &table(),
            |_| panic!("a modify reads no confirm"),
            nothing_read,
            || list,
        )
    };
    let t0 = Instant::now();
    let due = t0 + ASK_AGAIN_AFTER[0];

    let mut book = Unsettled::default();
    book.note_modify(&"order-client-id-1".into(), &stop, &"DIAAA1".into(), t0);
    assert_matches!(
        ask(&mut book, due, Ok(listed(0.9196))).as_slice(),
        [Event::OrderModified(m)] if m.order_client_id == key("order-client-id-1")
            && m.new_price == Some(0.9196) && m.venue_order_id.as_ref().map(|v| v.as_str()) == Some("DIAAA1")
    );
    assert_eq!(book.next_due(), None, "settled, not asked again");

    for list in [listed(0.948), json!({ "workingOrders": [] }).to_string()] {
        let mut book = Unsettled::default();
        book.note_modify(&"order-client-id-1".into(), &stop, &"DIAAA1".into(), t0);
        assert!(ask(&mut book, due, Ok(list.clone())).is_empty(), "{list}");
        assert_eq!(book.next_due(), None, "settled with nothing to send: {list}");
    }

    let mut book = Unsettled::default();
    book.note_modify(&"order-client-id-1".into(), &stop, &"DIAAA1".into(), t0);
    assert!(ask(&mut book, due, Err("IG error 1: timed out".into())).is_empty());
    assert_eq!(book.next_due(), Some(due + ASK_AGAIN_AFTER[1]), "asked again");
    book.note_modify(&"order-client-id-1".into(), &stop, &"DIAAA1".into(), t0);
    assert_eq!(book.next_due(), Some(due), "one row per order: the later modify's");
    book.forget_modify(&"order-client-id-1".into());
    assert_eq!(book.next_due(), None);
}

/// **A modify IG never lists is given up in words that name what can read its level, not the reconcile**, which reports
/// a working order's level and corrects none.
#[test]
fn a_modify_given_up_points_at_the_venues_read_not_the_reconcile() {
    let (refs, ids, mut book) = (
        refs(),
        Arc::new(Mutex::new(OrderVenueIdRegistry::<OrderVenueId>::default())),
        Unsettled::default(),
    );
    let stop = OrderRequest { trigger_price: Some(0.948), ..order(OrderType::Stop, 1.0) };
    let t0 = Instant::now();
    book.note_modify(&"order-client-id-1".into(), &stop, &"DIAAA1".into(), t0);
    let ((), logged) = vike_log::capture::captured(|| {
        let mut at = t0;
        while let Some(due) = book.next_due() {
            at = due;
            let settled = book.ask_due(
                at,
                7,
                &refs,
                &ids,
                &table(),
                |_| panic!("a modify reads no confirm"),
                nothing_read,
                || Err("IG error 1: timed out".to_string()),
            );
            assert!(settled.is_empty());
        }
        assert!(at >= t0 + ASK_AGAIN_FOR, "given up only past the bound");
    });
    let gave_up: Vec<&str> = logged
        .iter()
        .filter(|e| e.level == tracing::Level::ERROR)
        .map(|e| e.message.as_str())
        .collect();
    assert_eq!(gave_up.len(), 1, "{gave_up:?}");
    assert!(
        gave_up[0].contains("within 10 minutes")
            && gave_up[0].contains("trade venue open-orders ig"),
        "{gave_up:?}"
    );
    assert!(!gave_up[0].contains("reconcile"), "{gave_up:?}");
}
