use super::*;
use crate::execution::registry::OrderVenueIdAllocator;
use std::assert_matches;
use vike_bridge_core::execution_drive::bare_fills;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_model::Venue;
use vike_model::events::{Event, FillEvent};
use vike_order_sessions::test_support::key;

fn mapper_with(order_client_id: &str, order_id: i32) -> EventMapper {
    let mut ids = OrderVenueIdAllocator::default();
    ids.on_next_valid_id(order_id);
    let alloc = ids.next_order_id().unwrap();
    assert_eq!(alloc, order_id);
    ids.bind(order_id, key(order_client_id));
    EventMapper::new(ids)
}

/// An execDetails with an EMPTY `execId` is refused at ingress: no events, and nothing buffered,
/// so its commissionReport cannot later join and mint a fill either.
///
/// This gates the `TradeId::new` guard in `on_execution_details`, not the type. Reverting it to a
/// permissive id turns both asserted emptinesses into fills — and the hazard is worse than one
/// un-dedupable fill: `emitted`/`pending`/`commissions` are ALL keyed on the exec id, so several
/// id-less executions would share one `""` slot, overwriting each other's halves and making a
/// `reqExecutions` replay (which returns the whole day) re-emit or swallow at random.
#[test]
fn exec_details_without_an_exec_id_is_refused_at_ingress() {
    let mut m = mapper_with("order-client-id-A", 101);
    let evs = lifecycle(m.on_execution_details(IbkrExecutionDetails {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        exec_id: String::new(),
        symbol: "AAPL.SMART.USD".into(),
        side_buy: true,
        shares: 10.0,
        price: 190.0,
        ts: 5,
        ..Default::default()
    }));
    assert!(evs.is_empty(), "an id-less execution emits nothing, not even the synth accept");

    // ...and nothing was buffered, so the matching commission cannot mint a fill afterwards.
    let joined = lifecycle(m.on_commission_report(IbkrCommissionReport {
        exec_id: String::new(),
        commission: 1.0,
        currency: "USD".into(),
    }));
    assert!(joined.is_empty(), "no pending half exists to join: {joined:?}");
}

#[test]
fn fill_before_accept_synthesizes_accepted_then_filled() {
    // A fresh mapper whose id is bound but never saw an ACCEPTED status: an execDetails must
    // synthesize OrderAccepted, then (after the commission joins) OrderFilled.
    let mut m = mapper_with("order-client-id-A", 101);
    let evs = lifecycle(m.on_execution_details(IbkrExecutionDetails {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        exec_id: "e1".into(),
        symbol: "AAPL.SMART.USD".into(),
        side_buy: true,
        shares: 10.0,
        price: 190.0,
        ts: 5,
        ..Default::default()
    }));
    // Accepted is emitted immediately; the fill waits for the commission join.
    assert_matches!(evs.as_slice(), [Event::OrderAccepted(_)]);
    let events2 = lifecycle(m.on_commission_report(IbkrCommissionReport {
        exec_id: "e1".into(),
        commission: 1.0,
        currency: "USD".into(),
    }));
    match events2.as_slice() {
        [Event::OrderFilled(f)] => {
            assert_eq!(f.order_client_id, key("order-client-id-A"));
            assert_eq!(f.fill.last_qty, 10.0);
            assert_eq!(f.fill.commission, 1.0);
            assert_eq!(f.fill.trade_id, "e1");
        }
        other => panic!("expected OrderFilled, got {other:?}"),
    }
}

#[test]
fn exec_details_buffered_until_commission_joins_by_exec_id() {
    let mut m = mapper_with("order-client-id-A", 101);
    // Pre-accept via a Submitted status so no synth is needed.
    let _ = lifecycle(m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        status: "Submitted".into(),
        filled: 0.0,
        average_fill_price: 0.0,
        ..Default::default()
    }));
    let e = lifecycle(m.on_execution_details(IbkrExecutionDetails {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        exec_id: "e9".into(),
        symbol: "AAPL.SMART.USD".into(),
        side_buy: false,
        shares: 4.0,
        price: 191.0,
        ts: 7,
        ..Default::default()
    }));
    assert!(e.is_empty(), "fill must NOT emit before its commission joins");
    let joined = lifecycle(m.on_commission_report(IbkrCommissionReport {
        exec_id: "e9".into(),
        commission: 0.5,
        currency: "USD".into(),
    }));
    assert_matches!(joined.as_slice(), [Event::OrderFilled(_)]);
}

#[test]
fn advisory_code_emits_nothing() {
    let mut m = mapper_with("order-client-id-A", 101);
    assert!(m.on_error(2104, 101, "Market data farm connection is OK").is_empty());
    assert!(m.on_error(2137, 101, "advisory").is_empty());
}

#[test]
fn order_rejection_code_emits_reject_and_forgets() {
    let mut m = mapper_with("order-client-id-A", 101);
    let evs = m.on_error(201, 101, "Order rejected - reason: insufficient buying power");
    assert_matches!(evs.as_slice(), [Event::OrderRejected(_)]);
}

/// **A backend's own refusal of a place is `order.not_sent`, in its words, with its error**: never the venue's
/// refusal it read as while it rode IB's 201; the gateway's answer to a POST stays the venue's.
#[test]
fn a_backends_own_refusal_is_not_sent_and_the_gateways_answer_the_venues() {
    use crate::refusals::RefusalIbkrOrder as R;
    for (why, refusal_id) in [
        (R::OvernightRefused { what: "an iceberg".into() }, "order.not_sent"),
        (R::SubmitWriteFailed { words: "not connected".into() }, "order.not_sent"),
        (R::CpapiPlaceRefused { words: "no trading permissions".into() }, "order.venue_refused"),
    ] {
        let mut m = mapper_with("order-client-id-A", 101);
        match m.on_refused(101, &why).as_slice() {
            [Event::OrderRejected(r)] => {
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written).as_ref(),
                    why.checked_error().as_ref()
                );
                // the class the event's error declares (its id's outcome)
                assert_eq!(why.refusal().word(), refusal_id, "{why:?}");
            }
            other => panic!("{why:?}: expected one OrderRejected, got {other:?}"),
        }
    }
}

#[test]
fn idless_async_rejection_routes_to_sole_unacked_order() {
    // ibapi's global order_update_stream drops the order id from order-rejection Notices, so an
    // async hard rejection (delivered AFTER submit_order returned Ok) arrives as
    // on_error(code, 0, msg). With exactly one order still unacked, it must resolve to that
    // order and emit OrderRejected — the no-order-vanishes contract.
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 1.0);
    let evs = m.on_error(201, 0, "Order rejected - insufficient buying power");
    match evs.as_slice() {
        [Event::OrderRejected(r)] => assert_eq!(r.order_client_id, key("order-client-id-A")),
        other => panic!("expected OrderRejected, got {other:?}"),
    }
    // Idempotent: after the reject the order is forgotten (zero unacked) → a duplicate id-less
    // notice synthesizes no second terminal.
    assert!(m.on_error(201, 0, "duplicate").is_empty());
}

/// The defect of 2026-10-25 (v0.1.88, paper gateway): IB answered a flagged GTC limit order with 10052, id-less on
/// the stream and with no order status behind it, and nothing ended the order. Now the sole unacked order is
/// rejected AT ONCE and IB's own words are the reason.
#[test]
fn invalid_time_in_force_rejects_the_sole_unacked_order_with_ibs_words() {
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 1.0);
    let evs = m.on_error(10052, 0, "Invalid time in force:GTC");
    match evs.as_slice() {
        [Event::OrderRejected(r)] => {
            assert_eq!(r.order_client_id, key("order-client-id-A"));
            let ibs = RefusalBridgeCoreOrder::Said { words: "Invalid time in force:GTC".into() };
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                ibs.checked_error(),
                "IB's words: {r:?}"
            );
        }
        other => panic!("expected OrderRejected, got {other:?}"),
    }
    // ...and the order is forgotten: a second 10052 has nobody to reject.
    assert!(m.on_error(10052, 0, "Invalid time in force:GTC").is_empty());
}

/// A notice that an order was ROUTED to the overnight session (10329) rejects nothing, however alone the order is.
#[test]
fn an_overnight_routing_notice_does_not_reject_the_sole_unacked_order() {
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 1.0);
    assert!(m.on_error(10329, 0, "This order will be directly routed to OVERNIGHT").is_empty());
    assert!(m.on_error(10329, 101, "This order will be directly routed to OVERNIGHT").is_empty());
}

#[test]
fn idless_async_rejection_ambiguous_when_multiple_unacked() {
    // Two orders in flight: an id-less rejection cannot be safely attributed, so NO terminal is
    // synthesized here (the core submit-ack watchdog is the backstop). Never corrupt a sibling.
    let mut ids = OrderVenueIdAllocator::default();
    ids.on_next_valid_id(101);
    let a = ids.next_order_id().unwrap();
    ids.bind(a, key("order-client-id-A"));
    let b = ids.next_order_id().unwrap();
    ids.bind(b, key("order-client-id-B"));
    let mut m = EventMapper::new(ids);
    m.on_submit(a, 1.0);
    m.on_submit(b, 1.0);
    assert!(m.on_error(201, 0, "ambiguous").is_empty());
}

#[test]
fn idless_async_rejection_ignored_after_order_acked() {
    // Once the sole in-flight order goes active it leaves the unacked set, so a stray id-less
    // rejection no longer misattributes to it (an accepted order rejects via a resolvable
    // OrderStatus, not this path).
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 1.0);
    let _ = lifecycle(m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        status: "Submitted".into(),
        filled: 0.0,
        average_fill_price: 0.0,
        ..Default::default()
    }));
    assert!(m.on_error(201, 0, "late").is_empty());
}

const IBKR_WORDS: &str = "[201] Order rejected - reason: scripted";
/// The bound the loop's upkeep hands `expire_refusals` in these tests.
const SETTLE_MS: i64 = 5_000;

/// The one `OrderCanceled` of `order-client-id-A`, ended by IB's refusal in `words` (the cause `Refused`, its error
/// IB's words, a venue refusal); a bare end (`""`) is the venue's, with no error.
fn canceled_with(evs: &[Event], words: &str) {
    let (cause, error) = if words.is_empty() {
        (CancelCause::Venue, None)
    } else {
        (CancelCause::Refused, RefusalBridgeCoreOrder::Said { words: words.into() }.checked_error())
    };
    assert_matches!(
        evs,
        [Event::OrderCanceled(c)] if c.order_client_id == key("order-client-id-A") && c.cause == cause
            && c.error.map(vike_errors::NestedError::written) == error,
        "got {evs:?}"
    );
}

/// **The defect of paper #12 (2026-11-09):** IB refused an ACCEPTED iceberg with 201 about 0.3 s after placing it, the notice
/// reached the mapper id-less, was logged "unroutable" without IB's text, and the order ended as a bare cancel. A notice
/// that NAMES the resting order is logged once and ends NOTHING by itself (the order may still rest at IB): IB's own
/// `Cancelled` behind it ends the order, carrying IB's words. As `OrderCanceled`, not `OrderRejected`: the engine's FSM
/// takes a reject only before `Accepted` and would drop it.
#[test]
fn ibs_refusal_then_its_cancelled_status_ends_the_resting_order_in_ibs_words() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let (evs, logs) = vike_log::capture::captured(|| m.on_error(201, 101, IBKR_WORDS));
    assert!(evs.is_empty(), "a code alone ends no accepted order: {evs:?}");
    let said: Vec<_> = logs.iter().filter(|e| e.message.contains("IB refused the order")).collect();
    assert_eq!(said.len(), 1, "logged once: {logs:?}");
    assert_eq!(said[0].field("msg"), Some(IBKR_WORDS));
    assert_eq!(m.live_order_client_ids(), ["order-client-id-A"], "still live");
    canceled_with(&m.on_order_status(status_word(101, "", "Cancelled")), IBKR_WORDS);
    assert!(m.on_order_status(status_word(101, "", "Cancelled")).is_empty(), "ended once");
    assert!(m.recently_finished(&"order-client-id-A".into()));
    assert!(m.refusals.is_empty());
}

/// IB's refusal of an order that traded in part: its end waits for the fill's commission and, released, still carries
/// IB's words and the venue-refused id.
#[test]
fn ibs_refusal_keeps_its_id_through_the_commission_hold() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0); // execDetails, NO commission yet
    assert!(m.on_error(201, 101, IBKR_WORDS).is_empty());
    assert!(m.on_order_status(status_word(101, "", "Cancelled")).is_empty(), "held");
    let out = m.release_held_cancels(0, 0);
    let ibs = RefusalBridgeCoreOrder::Said { words: IBKR_WORDS.into() }.checked_error();
    assert_matches!(
        out.as_slice(),
        [Event::Fill(_), Event::OrderPartiallyFilled(_), Event::OrderCanceled(c)]
            if c.cause == CancelCause::Refused && c.error.map(vike_errors::NestedError::written) == ibs,
        "IB's words, a venue refusal: {out:?}"
    );
}

/// **IB's status first, its words behind it, on a mapper no loop drives** (no clock: no end is FRESH, the next tests'). The
/// end goes out AT ONCE, bare, exactly as before the fix; IB's words arriving after it are logged once naming the order
/// and its end, and never attached.
#[test]
fn a_cancelled_status_then_ibs_refusal_ends_at_once_and_the_late_words_are_only_logged() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    canceled_with(&m.on_order_status(status_word(101, "", "Cancelled")), "");
    let (evs, logs) = vike_log::capture::captured(|| m.on_error(201, 101, IBKR_WORDS));
    assert!(evs.is_empty(), "nothing is attached to an end already sent: {evs:?}");
    let said: Vec<_> =
        logs.iter().filter(|e| e.message.contains("AFTER it said the order ended")).collect();
    assert_eq!(said.len(), 1, "logged once: {logs:?}");
    assert_eq!(
        (said[0].field("order_client_id"), said[0].field("msg")),
        (Some("order-client-id-A"), Some(IBKR_WORDS))
    );
    assert!(m.refusals.is_empty(), "nothing kept for an ended order");
}

/// A mapper the loop's clock drives (`tick(now)`) holding `order-client-id-A` (order 101), placed here and accepted at `now`.
fn accepted_at(now: i64) -> EventMapper {
    let mut m = mapper_with("order-client-id-A", 101);
    assert!(m.tick(now).is_empty());
    m.on_submit(101, 10.0);
    let accepted = m.on_order_status(status_word(101, "order-client-id-A", "PreSubmitted"));
    assert_matches!(accepted.as_slice(), [Event::OrderAccepted(_)]);
    m
}

/// **The defect of paper #12 (2026-11-09):** IB ACCEPTED an all-or-none (sweep-to-fill, discretionary, good-after, iceberg)
/// limit, ended it 0.2 ms later and sent `[201] ... not supported for this combination of exchange and security type` 2 to
/// 41 ms after that: the end went out bare and the words were only logged. An end IB makes right after the accept is HELD
/// for its refusal, and the refusal (any listed rejection code) ends the order in IB's words, as the `OrderCanceled` an
/// accepted order ends with (the engine's FSM drops a reject after `Accepted`). It ends once: the hold running out, IB
/// repeating its status and a second refusal emit nothing more, and the second refusal is logged as after the end.
#[test]
fn ibs_refusal_right_behind_its_own_end_of_a_fresh_order_ends_it_in_ibs_words() {
    for (code, words) in [
        (201, IBKR_WORDS),
        (203, "[203] The security is not available or allowed for this account."),
        (321, "[321] Error validating request.-'v' : cause - Please enter a stop price"),
    ] {
        let mut m = accepted_at(1_000);
        assert!(m.on_order_status(status_word(101, "", "Cancelled")).is_empty(), "{code}: held");
        assert!(m.tick(1_002).is_empty(), "{code}: still held");
        assert_eq!(
            m.live_order_client_ids(),
            ["order-client-id-A"],
            "{code}: the order is not ended yet"
        );
        canceled_with(&m.on_error(code, 101, words), words);
        assert!(m.tick(1_000 + 10 * REFUSAL_HOLD_MS).is_empty(), "{code}: ended once");
        assert!(m.on_order_status(status_word(101, "", "Cancelled")).is_empty(), "{code}");
        let (evs, logs) = vike_log::capture::captured(|| m.on_error(code, 101, words));
        assert!(evs.is_empty(), "{code}: {evs:?}");
        assert!(logs.iter().any(|e| e.message.contains("AFTER it said the order ended")), "{code}");
        assert!(
            m.recently_finished(&"order-client-id-A".into())
                && m.live_order_client_ids().is_empty(),
            "{code}"
        );
    }
    // IB's `Inactive` right after the accept is held the same way, and its refusal's words replace the sentence for the word.
    let mut m = accepted_at(0);
    assert!(m.on_order_status(status_word(101, "", "Inactive")).is_empty(), "held");
    canceled_with(&m.on_error(201, 101, IBKR_WORDS), IBKR_WORDS);
}

/// **IB's late row of an order that ended here is not the unknown-order alarm** (paper 2026-11-09: the iceberg IB refused
/// re-sent its `openOrder` row a millisecond after its end went out, and the mapper warned "does not hold ... not bound").
/// It binds nothing and says so at DEBUG; a row of an order this connection never held still warns.
#[test]
fn a_late_row_of_an_order_that_ended_here_binds_nothing_and_warns_nothing() {
    let mut m = accepted_at(0);
    assert!(m.on_order_status(status_word(101, "", "Cancelled")).is_empty());
    canceled_with(&m.on_error(201, 101, IBKR_WORDS), IBKR_WORDS);
    let late = venue_row(101, "order-client-id-A", 10.0, "PreSubmitted");
    let (evs, logs) = vike_log::capture::captured(|| m.on_venue_order(&late));
    assert!(evs.is_empty(), "{evs:?}");
    let said: Vec<_> = logs.iter().map(|e| (e.level, e.message.as_str())).collect();
    assert_eq!(
        said,
        [(
            tracing::Level::DEBUG,
            "ibkr: open-order row of an order that ended on this connection - not rebound"
        )],
        "one DEBUG line, no unknown-order warning: {logs:?}"
    );
    assert_eq!(m.ids().order_id_of(key("order-client-id-A")), None, "not rebound");
    let stranger = venue_row(102, "order-client-id-B", 10.0, "PreSubmitted");
    let (evs, logs) = vike_log::capture::captured(|| m.on_venue_order(&stranger));
    assert!(evs.is_empty(), "{evs:?}");
    assert!(logs.iter().any(|e| e.message.contains("does not hold")), "{logs:?}");
}

/// **No refusal behind it: the held end goes out bare when the hold runs out**, as the end it always was (`Inactive`: IB's
/// refusal in the sentence for its word), once; IB repeating its status while it is held changes nothing, and a refusal
/// later than the hold is only logged.
#[test]
fn a_fresh_end_with_no_refusal_behind_it_goes_out_bare_when_the_hold_runs_out() {
    let mut m = accepted_at(5_000);
    assert!(m.on_order_status(status_word(101, "", "Cancelled")).is_empty());
    assert!(m.tick(5_000 + REFUSAL_HOLD_MS - 1).is_empty(), "inside the hold");
    assert!(m.on_order_status(status_word(101, "", "Cancelled")).is_empty(), "said again: held");
    canceled_with(&m.tick(5_000 + REFUSAL_HOLD_MS), "");
    assert!(m.tick(5_000 + 2 * REFUSAL_HOLD_MS).is_empty(), "once");
    let (evs, logs) = vike_log::capture::captured(|| m.on_error(201, 101, IBKR_WORDS));
    assert!(evs.is_empty());
    assert!(logs.iter().any(|e| e.message.contains("AFTER it said the order ended")));

    let mut m = accepted_at(0);
    assert!(m.on_order_status(status_word(101, "", "Inactive")).is_empty());
    let evs = m.tick(REFUSAL_HOLD_MS);
    assert_matches!(
        evs.as_slice(),
        [Event::OrderCanceled(c)] if c.cause == CancelCause::Refused
            && c.error.map(vike_errors::NestedError::written)
                == RefusalIbkrOrder::IbOrderOver { word: "Inactive".into() }.checked_error(),
        "{evs:?}"
    );
    // The loop's last turn releases what is still held.
    let mut m = accepted_at(0);
    assert!(m.on_order_status(status_word(101, "", "Cancelled")).is_empty());
    canceled_with(&m.tick(i64::MAX), "");
}

/// **Every other end goes out AT ONCE, exactly as before the hold**: IB's end of an order accepted longer than
/// [`FRESH_END_WINDOW_MS`] ago (a DAY expiry, a later venue cancel), the end that answers a cancel this loop sent, the end of
/// an order that traded, and the end of an order a previous connection placed (rebound from the venue).
#[test]
fn a_late_end_an_asked_cancel_a_traded_order_and_a_rebound_order_end_at_once() {
    let mut m = accepted_at(0);
    assert!(m.tick(FRESH_END_WINDOW_MS + 1).is_empty());
    canceled_with(&m.on_order_status(status_word(101, "", "Cancelled")), "");

    let mut m = accepted_at(0);
    m.note_cancel_sent(101);
    canceled_with(&m.on_order_status(status_word(101, "", "Cancelled")), "");

    let mut m = accepted_at(0);
    assert!(exec(&mut m, 101, "order-client-id-A", "e1", 4.0).is_empty());
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    canceled_with(&m.on_order_status(cancelled(101, "order-client-id-A")), "");

    let mut m = learning_mapper();
    assert!(m.tick(0).is_empty());
    let rebound = m.on_venue_order(&venue_row(101, "order-client-id-A", 10.0, "Submitted"));
    assert_matches!(rebound.as_slice(), [Event::OrderAccepted(_)]);
    canceled_with(&m.on_order_status(status_word(101, "", "Cancelled")), "");
}

/// **A refusal with no status behind it leaves the order LIVE.** A local end of a venue order that may still rest at IB is
/// an orphan, worse than a lost text: past the bound the notice is logged once and the reconcile pass judges the order.
#[test]
fn ibs_refusal_with_no_status_behind_it_leaves_the_order_live() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    assert!(m.on_error(201, 101, IBKR_WORDS).is_empty());
    let ((), logs) = vike_log::capture::captured(|| {
        m.expire_refusals(0, SETTLE_MS);
        m.expire_refusals(SETTLE_MS - 1, SETTLE_MS);
    });
    assert!(logs.is_empty(), "inside the bound nothing is said: {logs:?}");
    let ((), logs) = vike_log::capture::captured(|| {
        m.expire_refusals(SETTLE_MS, SETTLE_MS);
        m.expire_refusals(2 * SETTLE_MS, SETTLE_MS);
    });
    let said: Vec<_> = logs.iter().filter(|e| e.message.contains("LEFT LIVE")).collect();
    assert_eq!(said.len(), 1, "logged once: {logs:?}");
    assert_eq!(
        (said[0].field("order_client_id"), said[0].field("msg")),
        (Some("order-client-id-A"), Some(IBKR_WORDS))
    );
    assert_eq!(m.live_order_client_ids(), ["order-client-id-A"], "left live");
    // Its status, should it come after all, ends it at once as any venue end does.
    canceled_with(&m.on_order_status(status_word(101, "", "Cancelled")), "");
}

/// A notice that names an UNACKED order is its `OrderRejected`, in IB's words, even with another order in flight (the id-less
/// path could not attribute it then).
#[test]
fn ibs_refusal_naming_an_unacked_order_rejects_that_order_beside_another_in_flight() {
    let mut ids = OrderVenueIdAllocator::default();
    ids.on_next_valid_id(101);
    let a = ids.next_order_id().unwrap();
    ids.bind(a, key("order-client-id-A"));
    let b = ids.next_order_id().unwrap();
    ids.bind(b, key("order-client-id-B"));
    let mut m = EventMapper::new(ids);
    m.on_submit(a, 1.0);
    m.on_submit(b, 1.0);
    let evs = m.on_error(201, b, IBKR_WORDS);
    let ibs = RefusalBridgeCoreOrder::Said { words: IBKR_WORDS.into() }.checked_error();
    assert_matches!(
        evs.as_slice(),
        [Event::OrderRejected(r)] if r.order_client_id == key("order-client-id-B")
            && r.error.map(vike_errors::NestedError::written) == ibs,
        "got {evs:?}"
    );
    assert_eq!(m.live_order_client_ids(), ["order-client-id-A"], "the sibling is untouched");
}

/// A refusal naming an order this connection does not hold emits nothing, and its words are in the one line it logs.
#[test]
fn ibs_refusal_naming_an_unknown_order_is_logged_with_its_words() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let (evs, logs) = vike_log::capture::captured(|| {
        m.on_error(201, 999, "[201] Order rejected - reason: scripted")
    });
    assert!(evs.is_empty(), "{evs:?}");
    let said: Vec<_> = logs.iter().filter(|e| e.message.contains("unroutable")).collect();
    assert_eq!(said.len(), 1, "{logs:?}");
    assert_eq!(said[0].field("order_id"), Some("999"));
    assert_eq!(said[0].field("msg"), Some("[201] Order rejected - reason: scripted"));
    assert_eq!(m.live_order_client_ids(), ["order-client-id-A"]);
}

#[test]
fn rebind_of_unacked_order_emits_accepted_once() {
    // Mid-flight order: core submitted it (unacked), IB accepted server-side, but the confirming
    // OrderStatus was lost in a socket blip. On reconnect IB replays it as an OpenOrder →
    // rebind_open_order MUST emit exactly one OrderAccepted to unstick the FSM, and a later
    // Submitted status must NOT re-emit a second (idempotent).
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 1.0);
    let evs = m.rebind_open_order(101, "order-client-id-A");
    match evs.as_slice() {
        [Event::OrderAccepted(a)] => {
            assert_eq!(a.order_client_id, key("order-client-id-A"));
            assert_eq!(a.venue_order_id.as_ref().map(|v| v.as_str()), Some("101"));
        }
        other => panic!("expected exactly one OrderAccepted, got {other:?}"),
    }
    // A subsequent active status for the same order does NOT emit a duplicate accept.
    let dup = lifecycle(m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        status: "Submitted".into(),
        filled: 0.0,
        average_fill_price: 0.0,
        ..Default::default()
    }));
    assert!(dup.is_empty(), "second accept must not be emitted (idempotent)");
}

#[test]
fn rebind_of_external_order_emits_nothing_and_stays_resolvable() {
    // An EXTERNAL order (never submitted this process → not in unacked, e.g. opened in a prior
    // session): rebind emits NOTHING, but the id map is seeded so a later Cancelled still
    // resolves to its order client id and emits exactly one OrderCanceled.
    let mut ids = OrderVenueIdAllocator::default();
    ids.on_next_valid_id(55);
    let mut m = EventMapper::new(ids);
    let evs = m.rebind_open_order(55, "order-client-id-ext");
    assert!(evs.is_empty(), "external rebind must emit nothing");
    let cancel = lifecycle(m.on_order_status(IbkrOrderStatus {
        order_id: 55,
        order_ref: "order-client-id-ext".into(),
        status: "Cancelled".into(),
        filled: 0.0,
        average_fill_price: 0.0,
        ..Default::default()
    }));
    match cancel.as_slice() {
        [Event::OrderCanceled(c)] => assert_eq!(c.order_client_id, key("order-client-id-ext")),
        other => panic!("expected exactly one OrderCanceled, got {other:?}"),
    }
}

#[test]
fn terminal_status_cleans_the_map() {
    let mut m = mapper_with("order-client-id-A", 101);
    let evs = lifecycle(m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        status: "Cancelled".into(),
        filled: 0.0,
        average_fill_price: 0.0,
        ..Default::default()
    }));
    assert_matches!(evs.as_slice(), [Event::OrderCanceled(_)]);
    // After a terminal, the id is forgotten → a late duplicate resolves to nothing.
    let dup = lifecycle(m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "".into(),
        status: "Cancelled".into(),
        filled: 0.0,
        average_fill_price: 0.0,
        ..Default::default()
    }));
    assert!(dup.is_empty());
}

fn mapper_submitted(order_client_id: &str, order_id: i32, qty: f64) -> EventMapper {
    let mut m = mapper_with(order_client_id, order_id);
    m.on_submit(order_id, qty);
    // ack it so fills don't need exec-before-open synthesis noise in these tests
    let _ = lifecycle(m.on_order_status(IbkrOrderStatus {
        order_id,
        order_ref: order_client_id.into(),
        status: "Submitted".into(),
        filled: 0.0,
        average_fill_price: 0.0,
        ..Default::default()
    }));
    m
}

/// The events a mapper call produced WITHOUT the bare `Fill`s: the lifecycle (wrapper) view the older tests
/// were written against. The bare fill has its own tests (R9, the last section of this file).
fn lifecycle(evs: Vec<Event>) -> Vec<Event> {
    evs.into_iter().filter(|e| !matches!(e, Event::Fill(_))).collect()
}

fn commission_raw(m: &mut EventMapper, exec_id: &str) -> Vec<Event> {
    m.on_commission_report(IbkrCommissionReport {
        exec_id: exec_id.into(),
        commission: 0.0,
        currency: "USD".into(),
    })
}
fn commission(m: &mut EventMapper, exec_id: &str) -> Vec<Event> {
    lifecycle(commission_raw(m, exec_id))
}
fn exec(
    m: &mut EventMapper,
    order_id: i32,
    order_client_id: &str,
    exec_id: &str,
    shares: f64,
) -> Vec<Event> {
    lifecycle(m.on_execution_details(IbkrExecutionDetails {
        order_id,
        order_ref: order_client_id.into(),
        exec_id: exec_id.into(),
        symbol: "AAPL.SMART.USD".into(),
        side_buy: true,
        shares,
        price: 190.0,
        ts: 1,
        ..Default::default()
    }))
}

fn cancelled(order_id: i32, order_client_id: &str) -> IbkrOrderStatus {
    IbkrOrderStatus {
        order_id,
        order_ref: order_client_id.into(),
        status: "Cancelled".into(),
        filled: 4.0,
        average_fill_price: 190.0,
        ..Default::default()
    }
}
fn status_word(order_id: i32, order_client_id: &str, word: &str) -> IbkrOrderStatus {
    IbkrOrderStatus {
        order_id,
        order_ref: order_client_id.into(),
        status: word.into(),
        ..Default::default()
    }
}
fn real_commission(m: &mut EventMapper, exec_id: &str, amount: f64) -> Vec<Event> {
    m.on_commission_report(IbkrCommissionReport {
        exec_id: exec_id.into(),
        commission: amount,
        currency: "USD".into(),
    })
}
// -----------------------------------------------------------------------------------------
// Replay SAFETY: `reqExecutions` returns the whole day indiscriminately, so every re-delivery
// path has to be inert for a fill that already emitted. These are the tests that keep the
// recovery from being worse than the disease.
// -----------------------------------------------------------------------------------------

#[test]
fn replaying_an_emitted_partial_does_not_advance_fill_state_and_lose_later_executions() {
    // THE regression guard. Order of 10: e1=4 emits a partial, e2=3 strands. The replay
    // re-delivers e1 as well. If the replayed e1 re-entered `pending` and re-joined,
    // `fill_state.filled` would reach 4+4+3 = 11 ≥ 10, so e2 would be classified FINAL — the
    // order forgotten while 3 shares are still working, and every later execution silently
    // dropped. With the `emitted` index, e2 is correctly still a PARTIAL.
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    let _ = exec(&mut m, 101, "order-client-id-A", "e2", 3.0); // commission lost → stranded

    // The replay: both halves of the already-emitted e1 come back. Both are no-ops.
    assert!(
        exec(&mut m, 101, "order-client-id-A", "e1", 4.0).is_empty(),
        "replayed exec must not buffer"
    );
    assert!(commission(&mut m, "e1").is_empty(), "replayed commission must not emit");
    assert!(m.commissions.is_empty(), "…and must not park either");
    assert_eq!(m.pending.len(), 1, "only the genuinely stranded e2 is buffered");

    // e2's replayed commission now joins — and is still a PARTIAL (4+3 = 7 < 10).
    assert_matches!(commission(&mut m, "e2").as_slice(), [Event::OrderPartiallyFilled(_)]);
    // Proof the order was NOT forgotten: a third execution still resolves and completes it.
    let _ = exec(&mut m, 101, "order-client-id-A", "e3", 3.0);
    assert_matches!(commission(&mut m, "e3").as_slice(), [Event::OrderFilled(_)]);
}

#[test]
fn replaying_a_fully_emitted_pair_emits_nothing_in_either_arrival_order() {
    for commission_first in [false, true] {
        let mut m = mapper_submitted("order-client-id-A", 101, 5.0);
        let _ = exec(&mut m, 101, "order-client-id-A", "e1", 5.0);
        assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderFilled(_)]);
        if commission_first {
            assert!(commission(&mut m, "e1").is_empty());
            assert!(exec(&mut m, 101, "order-client-id-A", "e1", 5.0).is_empty());
        } else {
            assert!(exec(&mut m, 101, "order-client-id-A", "e1", 5.0).is_empty());
            assert!(commission(&mut m, "e1").is_empty());
        }
        assert!(m.pending.is_empty(), "commission_first={commission_first}");
        assert!(m.commissions.is_empty(), "commission_first={commission_first}");
    }
}

#[test]
fn emitted_index_is_capped_and_evicts_the_oldest_first() {
    // Bounded like `commissions`, for the same venue-supplied-key reason — but eviction here
    // is safe: the worst case is a duplicate fill event, which `vike_execution::Engine`
    // dedups by `trade_id`. Cap the map by driving that many complete fills.
    let mut m = mapper_with("order-client-id-A", 101);
    for i in 0..MAX_EMITTED_EXECUTION_IDS {
        // No `on_submit` ⇒ unknown total ⇒ each fill is terminal and forgets the order, so
        // rebind before the next one.
        m.ids_mut().bind(101, key("order-client-id-A"));
        let id = format!("x{i}");
        let _ = exec(&mut m, 101, "order-client-id-A", &id, 1.0);
        assert_matches!(commission(&mut m, &id).as_slice(), [Event::OrderFilled(_)]);
    }
    assert_eq!(m.emitted.len(), MAX_EMITTED_EXECUTION_IDS);
    m.ids_mut().bind(101, key("order-client-id-A"));
    let _ = exec(&mut m, 101, "order-client-id-A", "newest", 1.0);
    assert_matches!(commission(&mut m, "newest").as_slice(), [Event::OrderFilled(_)]);
    assert_eq!(m.emitted.len(), MAX_EMITTED_EXECUTION_IDS, "the cap holds");
    assert!(!m.emitted.contains_key("x0"), "the oldest record is the one evicted");
    assert!(m.emitted.contains_key("x1"));
    assert!(m.emitted.contains_key("newest"));
}

#[test]
fn a_cancel_flushed_partial_is_recorded_as_emitted_and_survives_a_replay() {
    // The `flushed` set #949 introduced folded into `emitted`. It kept its original job (the
    // late REAL commission for a cancel-flushed partial is a no-op) and gained non-consumption,
    // so a `reqExecutions` replay of that same pair cannot resurrect it either.
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0); // execDetails, NO commission yet
    let out = lifecycle(m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        status: "Cancelled".into(),
        filled: 4.0,
        average_fill_price: 190.0,
        ..Default::default()
    }));
    assert!(out.is_empty(), "held for the commission");
    let out = lifecycle(m.release_held_cancels(0, 0));
    assert_matches!(out.as_slice(), [Event::OrderPartiallyFilled(_), Event::OrderCanceled(_)]);
    // Late real commission: still a no-op, still not parked (the #949 assertions).
    assert!(commission(&mut m, "e1").is_empty());
    assert!(m.commissions.is_empty());
    // NEW: the whole pair replayed — also inert, where a consuming set would have re-armed.
    assert!(exec(&mut m, 101, "order-client-id-A", "e1", 4.0).is_empty());
    assert!(commission(&mut m, "e1").is_empty());
    assert!(m.pending.is_empty());
    assert!(m.commissions.is_empty());
}

fn venue_row(order_id: i32, order_ref: &str, total_qty: f64, status: &str) -> IbkrOpenOrder {
    IbkrOpenOrder {
        order_id,
        order_ref: order_ref.into(),
        client_id: 7,
        account: "DU1234567".into(),
        total_qty,
        filled_qty: 0.0,
        status: status.into(),
        ..Default::default()
    }
}
fn learning_mapper() -> EventMapper {
    let mut ids = OrderVenueIdAllocator::default();
    ids.on_next_valid_id(101);
    let mut m = EventMapper::new(ids);
    m.begin_learning();
    m
}
fn execution_of(
    m: &mut EventMapper,
    order_id: i32,
    order_client_id: &str,
    exec_id: &str,
    shares: f64,
    recoverable: bool,
) -> Vec<Event> {
    m.on_execution_details(IbkrExecutionDetails {
        order_id,
        order_ref: order_client_id.into(),
        exec_id: exec_id.into(),
        symbol: "AAPL.SMART.USD".into(),
        side_buy: true,
        shares,
        price: 190.0,
        ts: 1,
        client_id: 7,
        recoverable,
    })
}
/// An execution of a REBOUND order as IB replays it overnight: the instrument is the overnight venue's.
fn overnight_execution_of(
    m: &mut EventMapper,
    order_id: i32,
    order_client_id: &str,
    exec_id: &str,
    shares: f64,
) -> Vec<Event> {
    m.on_execution_details(IbkrExecutionDetails {
        order_id,
        order_ref: order_client_id.into(),
        exec_id: exec_id.into(),
        symbol: "AAPL.IBEOS.USD".into(),
        side_buy: true,
        shares,
        price: 190.0,
        ts: 1,
        client_id: 7,
        recoverable: true,
    })
}
/// A learning mapper that rebound one OPEN order of ours (id 55, quantity 10) of which the venue says 4 are filled,
/// with its open orders ended and the executions replay asked for.
fn mapper_with_a_partly_filled_open_order(order_client_id: &str) -> EventMapper {
    use crate::transport::SnapshotRequest;
    let mut m = learning_mapper();
    let mut row = venue_row(55, order_client_id, 10.0, "Submitted");
    row.filled_qty = 4.0;
    assert_matches!(m.on_venue_order(&row).as_slice(), [Event::OrderAccepted(_)]);
    assert_eq!(m.snapshot_ended(SnapshotRequest::OpenOrders, true), LearnStep::RequestExecutions);
    m
}

#[path = "event_mapper_tests/fills_and_cancels.rs"]
#[cfg(test)]
mod fills_and_cancels;

#[path = "event_mapper_tests/commission_join.rs"]
#[cfg(test)]
mod commission_join;

#[path = "event_mapper_tests/learning.rs"]
#[cfg(test)]
mod learning;

#[path = "event_mapper_tests/fill_symbols.rs"]
#[cfg(test)]
mod fill_symbols;

#[path = "event_mapper_tests/modifies.rs"]
#[cfg(test)]
mod modifies;

#[path = "event_mapper_tests/commission_correction.rs"]
#[cfg(test)]
mod commission_correction;
