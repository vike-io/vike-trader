//! A crossing edit of a resting post-only order: `private/edit` under `reject_post_only` may END the order
//! (`cancel_reason` `edit_post_only_reject`), and how the venue answers is unmeasured
//! (`tests/deribit_post_only_smoke.rs` records it), so each answer here is scripted and the event must
//! state what the order IS. An `OrderModifyRejected` tells the engine it keeps its terms; said of a
//! cancelled limit it rests in the registry until a reconcile pass, while the venue holds nothing.

use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_bridge_core::rest::VenueRest;
use vike_deribit::execution::rest::VenueRestDeribit;
use vike_deribit::refusals::RefusalDeribitOrder;
use vike_errors::ErrorCode;
use vike_model::events::{CancelCause, Event};
use vike_model::{
    OrderRecord, OrderRequest, OrderStatus, OrderType, SymbolProperties, TimeInForce,
};
use vike_order_sessions::test_support::{key, table};

use crate::fake_deribit_websocket::{FakeDeribit, SYMBOL, Session, transport_against};

fn resting(time_in_force: TimeInForce) -> OrderRequest {
    OrderRequest {
        order_client_id: key("vike-1"),
        venue: vike_model::Venue::Deribit,
        symbol: crate::user(SYMBOL).into(),
        side: 1,
        qty: 10.0,
        order_type: OrderType::Limit,
        price: Some(50_000.0),
        time_in_force,
        ..Default::default()
    }
}

/// The events of one modify of a resting post-only order to a crossing price, and the venue that heard it.
fn crossing_modify(script: Vec<Session>, order: &OrderRequest) -> (Vec<Event>, FakeDeribit) {
    let fake = FakeDeribit::spawn(script);
    let grid = SymbolProperties { tick_size: 0.5, step_size: 10.0, ..Default::default() };
    let rest = VenueRestDeribit::new(transport_against(&fake), SYMBOL, grid, "BTC")
        .with_order_sessions(vike_order_sessions::test_support::table());
    let events = rest.modify_order(order, &table(), None, Some(51_000.0));
    (events, fake)
}

/// `events` folded on the order as the engine holds it: resting, at its old price.
fn folded(events: &[Event]) -> OrderRecord {
    let mut order = OrderRecord::new(resting(TimeInForce::PostOnly));
    order.status = OrderStatus::Accepted;
    for event in events {
        order.apply(event).expect("the FSM takes it from a resting order");
    }
    order
}

/// The typed error of the one non-terminal refusal `events` must be.
fn single_modify_refusal(events: &[Event]) -> Option<ErrorCode> {
    match events {
        [Event::OrderModifyRejected(r)] => r.error.map(vike_errors::NestedError::written),
        other => panic!("one non-terminal refusal, got {other:?}"),
    }
}

/// The venue's own words for a refused edit (`RefusalBridgeCoreOrder::Said`).
fn venue_said(words: &str) -> Option<ErrorCode> {
    RefusalBridgeCoreOrder::Said { words: words.into() }.checked_error()
}

/// **The venue refuses the edit and the order is gone: the engine hears it was cancelled**, with the venue's reason,
/// and the order ends in the FSM. Without the read-back this was "the order keeps its terms".
#[test]
fn a_refused_post_only_edit_that_ended_the_order_is_told_as_a_cancel() {
    let script = Session::CrossingEdit { refused: true, order_state: Some("cancelled") };
    let (events, fake) = crossing_modify(vec![script], &resting(TimeInForce::PostOnly));
    match events.as_slice() {
        [Event::OrderCanceled(c)] => {
            // `edit_post_only_reject`: the typed post-only cross is the whole story, no error beside it
            assert_eq!(c.cause, CancelCause::PostOnly, "{c:?}");
            assert!(c.error.is_none(), "{c:?}");
        }
        other => panic!("one cancel, got {other:?}"),
    }
    assert_eq!(fake.count("private/get_order_state"), 1);
    assert_eq!(folded(&events).status, OrderStatus::Canceled);
}

/// **The venue refuses the edit and the order still rests: it keeps its terms**, in the venue's own word.
#[test]
fn a_refused_post_only_edit_that_left_the_order_resting_keeps_its_terms() {
    let script = Session::CrossingEdit { refused: true, order_state: Some("open") };
    let (events, _fake) = crossing_modify(vec![script], &resting(TimeInForce::PostOnly));
    assert_eq!(single_modify_refusal(&events), venue_said("post_only_reject"));
    let order = folded(&events);
    assert_eq!(order.status, OrderStatus::Accepted);
    assert_eq!(order.request.price, Some(50_000.0));
}

/// **The venue answers with a success that says the order is cancelled** (the changelog's "`private/edit` will return
/// the cancel reason"): that is no modify. This was `OrderModified`: a registry resting at a price the venue never held.
#[test]
fn an_edit_answered_with_a_cancelled_order_is_a_cancel_and_no_modify() {
    let script = Session::CrossingEdit { refused: false, order_state: Some("cancelled") };
    let (events, fake) = crossing_modify(vec![script], &resting(TimeInForce::PostOnly));
    assert!(matches!(events.as_slice(), [Event::OrderCanceled(_)]), "{events:?}");
    assert_eq!(fake.count("private/get_order_state"), 0, "the reply said it");
    assert_eq!(folded(&events).status, OrderStatus::Canceled);
}

/// **The read-back fails: the doubt is named**, and nothing terminal is invented about an order that may still rest.
#[test]
fn a_refused_edit_whose_read_back_fails_names_the_doubt() {
    let script = Session::CrossingEdit { refused: true, order_state: None };
    let (events, _fake) = crossing_modify(vec![script], &resting(TimeInForce::PostOnly));
    let unread = RefusalDeribitOrder::EditRefusedUnread {
        words: "post_only_reject".into(),
        why: "too_many_requests".into(),
    };
    assert_eq!(single_modify_refusal(&events), unread.checked_error(), "the venue refused it");
}

/// **PRESERVE: a refused edit of any other order reads nothing back.** Only `reject_post_only` is documented to end an
/// order on an edit, and it is sent for a post-only order alone.
#[test]
fn a_refused_edit_of_an_order_that_is_not_post_only_sends_no_read_back() {
    let script = Session::CrossingEdit { refused: true, order_state: Some("open") };
    let (events, fake) = crossing_modify(vec![script], &resting(TimeInForce::Gtc));
    assert_eq!(
        single_modify_refusal(&events),
        venue_said("post_only_reject"),
        "the venue refused it"
    );
    assert_eq!(fake.count("private/get_order_state"), 0);
}

/// **A reply naming no order is no success**: it used to read as `OrderModified` with nothing behind it. The order is
/// read back, as for a lost reply, and the edit is told only if the order rests at the new terms.
#[test]
fn an_edit_reply_naming_no_order_is_settled_by_reading_the_order_back() {
    let script = Session::NoAnswerOn { method: "private/edit", absent: false };
    let (events, fake) = crossing_modify(vec![script], &resting(TimeInForce::Gtc));
    // stamped by the order read back, else when it was read: never 0 (the owner's 2026-11-12 ruling)
    assert!(
        matches!(events.as_slice(), [Event::OrderModified(m)] if m.timestamp > 0),
        "at 51000: {events:?}"
    );
    assert_eq!(fake.count("private/get_order_state"), 1, "the reply did not say, the venue did");
    assert_eq!(fake.count("private/edit"), 1, "an edit is never re-sent");

    let fake = FakeDeribit::spawn(vec![script]);
    let grid = SymbolProperties { tick_size: 0.5, step_size: 10.0, ..Default::default() };
    let rest = VenueRestDeribit::new(transport_against(&fake), SYMBOL, grid, "BTC")
        .with_order_sessions(vike_order_sessions::test_support::table());
    let events = rest.modify_order(&resting(TimeInForce::Gtc), &table(), None, Some(52_000.0));
    assert_eq!(
        single_modify_refusal(&events),
        RefusalDeribitOrder::EditLostNotApplied.checked_error(),
        "the modify was refused"
    );
}

/// **A modify refusal names what refused it** (decision 0303): no order under the label leaves the modify nothing to
/// edit, a label read that failed sent no edit, and a lost reply whose order cannot be read back leaves it unknown.
#[test]
fn a_modify_refusal_carries_the_id_of_what_refused_it() {
    use vike_model::RefusalOrderId::{ModifyRefused, NotSent, OutcomeUnknown};
    let lookup_failed =
        RefusalDeribitOrder::ModifyLookupFailed { words: "not_enough_funds".into() };
    for (script, want, family) in [
        (vec![Session::OpenOrdersAnswer("[]")], RefusalDeribitOrder::ModifyNoOrder, ModifyRefused),
        (vec![Session::VenueErrorForever], lookup_failed, NotSent),
        (
            vec![Session::CloseOnEdit, Session::VenueErrorForever],
            RefusalDeribitOrder::EditLostUnread,
            OutcomeUnknown,
        ),
    ] {
        let (events, fake) = crossing_modify(script, &resting(TimeInForce::Gtc));
        assert_eq!(single_modify_refusal(&events), want.checked_error(), "{family:?}: {events:?}");
        assert!(fake.count("private/edit") <= 1, "an edit is never re-sent");
    }
}

/// **A venue error that leaves the edit's fate open is settled by reading the order back, never told as a refusal**:
/// `13888` and the server's trouble (`crates/bridges/deribit/src/transport/error_codes.rs`'s `TAXONOMY`) say nothing
/// about the edit, and used to answer "the order keeps its terms" while the venue may have moved it. A definite refusal
/// keeps the venue's words and reads nothing back.
#[test]
fn an_edit_answered_with_a_code_that_leaves_it_open_is_settled_by_reading_the_order_back() {
    for (code, message) in
        [(13888, "timed_out"), (11094, "internal_server_error"), (10001, "error")]
    {
        let script = Session::VenueErrorOn { method: "private/edit", code, message, absent: false };
        let (events, fake) = crossing_modify(vec![script], &resting(TimeInForce::Gtc));
        assert!(
            matches!(events.as_slice(), [Event::OrderModified(_)]),
            "{code} at 51000: {events:?}"
        );
        assert_eq!(
            fake.count("private/get_order_state"),
            1,
            "{code}: the venue says, not the code"
        );
        assert_eq!(fake.count("private/edit"), 1, "{code}: an edit is never re-sent");
    }
    let refused = Session::VenueErrorOn {
        method: "private/edit",
        code: 10009,
        message: "not_enough_funds",
        absent: false,
    };
    let (events, fake) = crossing_modify(vec![refused], &resting(TimeInForce::Gtc));
    assert_eq!(single_modify_refusal(&events), venue_said("not_enough_funds"));
    assert_eq!(fake.count("private/get_order_state"), 0);
}

/// **A lost reply settles the same way**: the order read back is cancelled, so the engine hears that, whoever ended it.
#[test]
fn a_lost_edit_reply_that_finds_the_order_cancelled_is_told_as_a_cancel() {
    let after_redial = Session::CrossingEdit { refused: false, order_state: Some("cancelled") };
    let script = vec![Session::CloseOnEdit, after_redial];
    let (events, fake) = crossing_modify(script, &resting(TimeInForce::PostOnly));
    assert!(matches!(events.as_slice(), [Event::OrderCanceled(_)]), "{events:?}");
    assert_eq!(fake.count("private/edit"), 1, "an edit is never re-sent");
}
