//! Modifies in flight and the fill tracking that follows a modified quantity.

use super::*;

// ---- modifies in flight (`execution::modify`) ----------------------------------------------------------------------------

/// A mapper holding the accepted working order `order-client-id-A` (venue id 101) with a modify to 191 in flight.
fn mapper_with_a_modify_in_flight() -> EventMapper {
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 10.0);
    let _ = m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        status: "Submitted".into(),
        ..Default::default()
    });
    assert!(
        m.note_modify(
            &"order-client-id-A".into(),
            crate::execution::modify::PendingModify::new(
                101,
                (10.0, Some(190.0)),
                (10.0, Some(191.0)),
                false
            )
        )
        .is_none()
    );
    m
}

/// The venue's `openOrder` echo of a working order of ours is the answer to the modify: `OrderModified`, once.
#[test]
fn the_open_order_echo_of_a_modified_order_becomes_order_modified() {
    let mut m = mapper_with_a_modify_in_flight();
    let mut row = venue_row(101, "order-client-id-A", 10.0, "Submitted");
    row.limit_price = Some(190.0);
    assert!(m.on_venue_order(&row).is_empty(), "the old terms confirm nothing");
    row.limit_price = Some(191.0);
    let evs = m.on_venue_order(&row);
    assert_matches!(
        evs.as_slice(),
        [Event::OrderModified(e)] if e.order_client_id == key("order-client-id-A") && e.new_price == Some(191.0),
        "got {evs:?}"
    );
    assert!(m.on_venue_order(&row).is_empty(), "answered once");
}

/// An order-rejection-class error that names an order with a modify in flight refuses the modify, NOT the
/// order: the order keeps resting at its old terms, so a terminal `OrderRejected` would be a lie.
#[test]
fn a_rejection_naming_an_order_with_a_modify_in_flight_refuses_only_the_modify() {
    let mut m = mapper_with_a_modify_in_flight();
    let evs = m.on_error(201, 101, "Order rejected - Reason: price outside the limits");
    let refused = RefusalIbkrOrder::ModifyRefusedByTws {
        words: "Order rejected - Reason: price outside the limits".into(),
    }
    .checked_error();
    assert_matches!(
        evs.as_slice(),
        [Event::OrderModifyRejected(r)] if r.order_client_id == key("order-client-id-A")
            && r.error.map(vike_errors::NestedError::written) == refused,
        "got {evs:?}"
    );
    // ...and once the modify is closed the same error ends NOTHING by itself: the order may still rest at IB (it may
    // be a late refusal of the modify). Its words wait for IB's status, and that end carries them.
    assert!(m.on_error(201, 101, "Order rejected").is_empty(), "the order is left live");
    assert_eq!(m.live_order_client_ids(), ["order-client-id-A"]);
    let ibs = RefusalBridgeCoreOrder::Said { words: "Order rejected".into() }.checked_error();
    assert_matches!(
        m.on_order_status(status_word(101, "", "Cancelled")).as_slice(),
        [Event::OrderCanceled(c)] if c.cause == CancelCause::Refused && c.error.map(vike_errors::NestedError::written) == ibs
    );
}

/// **IB-1: a modify refusal IB states in its own code** (`104` "Can't modify a filled order", one of
/// `crate::transport::error_codes`'s `MODIFY_REFUSAL`) refuses the modify in flight in IB's words, as `201` does; with no
/// modify in flight it ends nothing, and the order stays live.
#[test]
fn a_modify_refusal_code_refuses_the_modify_in_flight_and_nothing_else() {
    const WORDS: &str = "[104] Can't modify a filled order.";
    let mut m = mapper_with_a_modify_in_flight();
    let refused = RefusalIbkrOrder::ModifyRefusedByTws { words: WORDS.into() }.checked_error();
    assert_matches!(
        m.on_error(104, 101, WORDS).as_slice(),
        [Event::OrderModifyRejected(r)] if r.order_client_id == key("order-client-id-A")
            && r.error.map(vike_errors::NestedError::written) == refused
    );
    assert!(m.on_error(104, 101, WORDS).is_empty(), "no modify left to refuse");
    assert!(m.on_error(2102, 101, "[2102] still being processed").is_empty());
    assert_eq!(m.live_order_client_ids(), ["order-client-id-A"], "the order is not ended");
}

/// **IB-1: a cancel refusal IB states in its own code** (`10148` "can not be cancelled, state: Filled", one of
/// `CANCEL_REFUSAL`) answers the cancel with a non-terminal `OrderCancelRejected` in IB's words and ends nothing: the
/// order's end is IB's status or its fill. An id-less one, or one naming an order this connection does not hold, names
/// nobody to answer.
#[test]
fn a_cancel_refusal_code_answers_the_cancel_and_ends_nothing() {
    const WORDS: &str =
        "[10148] OrderId 101 that needs to be cancelled can not be cancelled, state: Filled.";
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    // IB's words: a venue refusal
    let ibs = RefusalBridgeCoreOrder::Said { words: WORDS.into() }.checked_error();
    assert_matches!(
        m.on_error(10148, 101, WORDS).as_slice(),
        [Event::OrderCancelRejected(r)] if r.order_client_id == key("order-client-id-A")
            && r.error.map(vike_errors::NestedError::written) == ibs
    );
    assert_eq!(m.live_order_client_ids(), ["order-client-id-A"], "the order is not ended");
    assert!(m.on_error(10147, 0, "[10147] Order to be canceled was not found.").is_empty());
    assert!(m.on_error(161, 999, "[161] not in a cancellable state").is_empty());
    // Not a submit's refusal either: an unacked order named by one is not rejected.
    let mut unacked = mapper_with("order-client-id-B", 102);
    unacked.on_submit(102, 1.0);
    assert_matches!(unacked.on_error(10147, 102, "x").as_slice(), [Event::OrderCancelRejected(_)]);
    assert_eq!(unacked.live_order_client_ids(), ["order-client-id-B"]);
}

/// **IB-1: `110` (the price is off the contract's tick, refused live on paper: the crate's `CLAUDE.md`) ends an order
/// IB never acknowledged in IB's words** at once; it used to be logged only and the order waited for the core's
/// watchdog. Behind an ACCEPTED order the same code ends nothing by itself (IB's own status does, carrying the words).
#[test]
fn a_documented_submit_refusal_ends_the_unacked_order_in_ibs_words() {
    const WORDS: &str =
        "[110] The price does not conform to the minimum price variation for this contract.";
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 10.0);
    let ibs = RefusalBridgeCoreOrder::Said { words: WORDS.into() }.checked_error();
    assert_matches!(
        m.on_error(110, 101, WORDS).as_slice(),
        [Event::OrderRejected(r)] if r.order_client_id == key("order-client-id-A")
            && r.error.map(vike_errors::NestedError::written) == ibs
    );
    assert!(m.live_order_client_ids().is_empty());
    let mut acked = mapper_submitted("order-client-id-A", 101, 10.0);
    assert!(acked.on_error(110, 101, WORDS).is_empty(), "an accepted order is not ended by a code");
    assert_eq!(acked.live_order_client_ids(), ["order-client-id-A"]);
}

/// An order that ends while its modify is in flight takes the request with it (nothing is owed for a finished order).
#[test]
fn a_finished_order_drops_its_pending_modify() {
    let mut m = mapper_with_a_modify_in_flight();
    let _ = m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        status: "Cancelled".into(),
        ..Default::default()
    });
    assert!(m.sweep_modifies(0, 1).is_empty());
    assert!(m.sweep_modifies(1_000_000, 1).is_empty(), "no request left to time out");
}

// ---- the fill tracking follows a modified quantity ---------------------------------------------------------------

/// An accepted order of `qty` (venue id 101) with a quantity modify to `new_qty` confirmed by the venue's echo.
fn modified_to(qty: f64, new_qty: f64) -> EventMapper {
    let mut m = mapper_submitted("order-client-id-A", 101, qty);
    assert!(
        m.note_modify(
            &"order-client-id-A".into(),
            crate::execution::modify::PendingModify::new(
                101,
                (qty, Some(190.0)),
                (new_qty, Some(190.0)),
                false
            )
        )
        .is_none()
    );
    let mut row = venue_row(101, "order-client-id-A", new_qty, "Submitted");
    row.limit_price = Some(190.0);
    assert_matches!(m.on_venue_order(&row).as_slice(), [Event::OrderModified(_)]);
    m
}

/// 10 -> 12: the fill of 10 is a PARTIAL (the order is not complete), the next 2 complete it.
#[test]
fn a_quantity_modify_up_makes_the_fill_of_the_old_total_a_partial() {
    let mut m = modified_to(10.0, 12.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 10.0);
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    assert_eq!(m.ids().resolve(101, ""), Some(key("order-client-id-A")), "still routable");
    let _ = exec(&mut m, 101, "order-client-id-A", "e2", 2.0);
    assert_matches!(commission(&mut m, "e2").as_slice(), [Event::OrderFilled(_)]);
}

/// 10 -> 6: the fill that reaches the NEW total is final (it used to hang PartiallyFilled for ever).
#[test]
fn a_quantity_modify_down_lets_the_fill_that_reaches_the_new_total_complete_the_order() {
    let mut m = modified_to(10.0, 6.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    let _ = exec(&mut m, 101, "order-client-id-A", "e2", 2.0);
    assert_matches!(commission(&mut m, "e2").as_slice(), [Event::OrderFilled(_)]);
}

/// A quantity below what is already filled never lowers the total under the fills (the venue does not do it; if
/// it ever does the order is complete there): no panic, no negative remainder, and the total stays at `filled`.
#[test]
fn a_modify_below_the_filled_quantity_keeps_the_total_at_the_filled_quantity() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 8.0);
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    m.modify_acknowledged(&"order-client-id-A".into(), 101, 6.0, Some(190.0));
    assert_eq!(m.fill_state[&101].filled, 8.0);
    assert_eq!(m.fill_state[&101].total, 8.0);
    assert_eq!(m.fill_state[&101].qty, 6.0);
}

/// A backend that vouches for a modify synchronously moves the tracking the same way.
#[test]
fn an_acknowledged_modify_moves_the_total_too() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    m.modify_acknowledged(&"order-client-id-A".into(), 101, 12.0, Some(190.0));
    assert_eq!(m.fill_state[&101].total, 12.0);
    // Idempotent for the same quantity.
    m.modify_acknowledged(&"order-client-id-A".into(), 101, 12.0, Some(190.0));
    assert_eq!(m.fill_state[&101].total, 12.0);
}

/// What a learned reduction took off the total (`settle_order`) stays off after a modify: the total moves by the
/// CHANGE in quantity, not to the new quantity.
#[test]
fn a_modify_keeps_the_learned_reduction_of_the_total() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    m.fill_state.get_mut(&101).unwrap().total = 7.0; // 3 were filled before today (settled at the learning)
    m.modify_acknowledged(&"order-client-id-A".into(), 101, 12.0, Some(190.0));
    assert_eq!(m.fill_state[&101].total, 9.0);
}

// ---- an id-less rejection while a modify is open -----------------------------------------------------------------

/// With a modify open AND a fresh order unacked, an id-less rejection could be either's: the fresh order is NOT
/// terminally rejected (the old "sole unacked" heuristic would have), and the modify stays for its own bound.
#[test]
fn an_idless_rejection_with_a_modify_open_does_not_reject_the_fresh_unacked_order() {
    let mut ids = OrderVenueIdAllocator::default();
    ids.on_next_valid_id(101);
    let a = ids.next_order_id().unwrap();
    ids.bind(a, key("order-client-id-A"));
    let b = ids.next_order_id().unwrap();
    ids.bind(b, key("order-client-id-B"));
    let mut m = EventMapper::new(ids);
    m.on_submit(a, 10.0);
    let _ = m.on_order_status(IbkrOrderStatus {
        order_id: a,
        order_ref: "order-client-id-A".into(),
        status: "Submitted".into(),
        ..Default::default()
    });
    assert!(
        m.note_modify(
            &"order-client-id-A".into(),
            crate::execution::modify::PendingModify::new(
                a,
                (10.0, Some(1.0)),
                (10.0, Some(2.0)),
                false
            )
        )
        .is_none()
    );
    m.on_submit(b, 1.0); // the fresh order, unacked
    assert!(m.on_error(201, 0, "Order rejected - price").is_empty(), "no terminal for either");
    assert_eq!(m.sweep_modifies(0, 10_000).len(), 0);
    // The fresh order is still the unacked one: with the modify gone its rejection routes to it again.
    let _ = m.take_modify(&"order-client-id-A".into());
    assert_matches!(m.on_error(201, 0, "x").as_slice(), [Event::OrderRejected(r)] if r.order_client_id == key("order-client-id-B"));
}

/// With a modify open and nothing else it could belong to, the id-less rejection is the modify's refusal.
#[test]
fn an_idless_rejection_with_only_a_modify_open_refuses_the_modify() {
    let mut m = mapper_with_a_modify_in_flight();
    let evs = m.on_error(201, 0, "Order rejected - price");
    let guessed =
        RefusalIbkrOrder::ModifyRefusalUnattributed { words: "Order rejected - price".into() }
            .checked_error();
    assert_matches!(
        evs.as_slice(),
        [Event::OrderModifyRejected(r)] if r.order_client_id == key("order-client-id-A")
            && r.error.map(vike_errors::NestedError::written) == guessed,
        "got {evs:?}"
    );
    assert!(m.sweep_modifies(1_000_000, 1).is_empty(), "the modify is closed");
}
