//! Fills, the end words of an order, and a cancel held for the commission of a fill in flight.

use super::*;

/// What a close the exec loop follows has executed counts when the execution ARRIVES, whichever half comes first, once per
/// execution through a re-delivery and a replay, and it outlives the order. An order nobody watches counts nothing.
#[test]
fn executions_of_a_watched_order_count_when_they_arrive_and_once_each() {
    let mut m = mapper_submitted("c1", 101, 10.0);
    assert_eq!(m.executed(101), 0.0);
    m.watch_executions(101);
    assert_eq!(m.unexecuted(101), Some(10.0));
    let _ = exec(&mut m, 101, "c1", "e1", 4.0);
    assert_eq!(m.executed(101), 4.0, "with its commission still to come");
    assert_eq!(m.unexecuted(101), Some(6.0));
    let _ = exec(&mut m, 101, "c1", "e1", 4.0);
    assert_eq!(m.executed(101), 4.0, "the same one again, still waiting");
    let _ = commission(&mut m, "e1");
    let _ = exec(&mut m, 101, "c1", "e1", 4.0);
    assert_eq!(m.executed(101), 4.0, "a replay of one whose fill went out");
    let _ = commission(&mut m, "e2");
    let _ = exec(&mut m, 101, "c1", "e2", 6.0);
    assert_eq!(m.executed(101), 10.0, "commission first");
    assert_eq!(m.unexecuted(101), None, "the order ended");
    m.unwatch_executions(101);
    assert_eq!(m.executed(101), 0.0);
}

#[test]
fn multi_fill_emits_partial_then_final_and_forgets() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    let _ = exec(&mut m, 101, "order-client-id-A", "e2", 6.0);
    assert_matches!(commission(&mut m, "e2").as_slice(), [Event::OrderFilled(_)]);
    // forgotten: a stray later exec for order 101 resolves to nothing
    assert!(exec(&mut m, 101, "", "e3", 1.0).is_empty());
}

#[test]
fn single_full_fill_is_terminal_and_forgets() {
    let mut m = mapper_submitted("order-client-id-A", 101, 5.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 5.0);
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderFilled(_)]);
    assert!(
        m.on_order_status(IbkrOrderStatus {
            order_id: 101,
            order_ref: "".into(),
            status: "Filled".into(),
            filled: 5.0,
            average_fill_price: 190.0,
            ..Default::default()
        })
        .is_empty()
    );
}

#[test]
fn unknown_total_fill_falls_back_to_terminal_filled() {
    // No on_submit(total) → external/unknown → keep current OrderFilled-terminal behaviour.
    // (order_id 101, not the plan text's illustrative 55: mapper_with asserts the allocated id
    // round-trips, and IdRegistry::next_order_id floors every allocation at 101.)
    let mut m = mapper_with("order-client-id-X", 101);
    let _ = lifecycle(m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "order-client-id-X".into(),
        status: "Submitted".into(),
        filled: 0.0,
        average_fill_price: 0.0,
        ..Default::default()
    }));
    let _ = exec(&mut m, 101, "order-client-id-X", "e1", 3.0);
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderFilled(_)]);
}

#[test]
fn partial_then_cancel_is_valid_and_forgets() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert_matches!(commission(&mut m, "e1").as_slice(), [Event::OrderPartiallyFilled(_)]);
    let c = lifecycle(m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        status: "Cancelled".into(),
        filled: 4.0,
        average_fill_price: 190.0,
        ..Default::default()
    }));
    assert_matches!(c.as_slice(), [Event::OrderCanceled(_)]);
    // forgotten
    assert!(
        m.on_order_status(IbkrOrderStatus {
            order_id: 101,
            order_ref: "".into(),
            status: "Cancelled".into(),
            filled: 4.0,
            average_fill_price: 0.0,
            ..Default::default()
        })
        .is_empty()
    );
}

/// **`Inactive` on an order the venue never acknowledged is its reject.** The exec path emitted nothing for it, so the
/// order waited for the stuck-order ladder; a late duplicate of the word finds nothing.
#[test]
fn inactive_on_an_unacked_order_is_its_reject() {
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 10.0);
    let evs = m.on_order_status(status_word(101, "order-client-id-A", "Inactive"));
    let over = RefusalIbkrOrder::IbOrderOver { word: "Inactive".into() }.checked_error();
    assert_matches!(
        evs.as_slice(),
        [Event::OrderRejected(r)] if r.order_client_id == key("order-client-id-A")
            && r.error.map(vike_errors::NestedError::written) == over
    );
    assert!(m.on_order_status(status_word(101, "", "Inactive")).is_empty());
}

/// **`PreSubmitted` then `Inactive`: it read `Accepted` for ever.** `PendingSubmit`/`PreSubmitted` give `Accepted`, which
/// empties `unacked`; the end must then be a cancel, because the FSM refuses a reject from `Accepted`. IB's word is its
/// refusal of the order it had taken (`CancelEnd::of_status`): cause `Refused`, its error the sentence for the word, which
/// is the end's words byte for byte.
#[test]
fn inactive_on_an_accepted_order_ends_it_as_a_cancel() {
    for (first, word) in ["PendingSubmit", "PreSubmitted", "Submitted"]
        .into_iter()
        .flat_map(|first| ["Inactive", "Rejected"].map(|word| (first, word)))
    {
        let mut m = mapper_with("order-client-id-A", 101);
        m.on_submit(101, 10.0);
        assert_matches!(
            m.on_order_status(status_word(101, "order-client-id-A", first)).as_slice(),
            [Event::OrderAccepted(_)]
        );
        let evs = m.on_order_status(status_word(101, "order-client-id-A", word));
        let why = RefusalIbkrOrder::IbOrderOver { word: word.into() };
        let over = why.checked_error();
        // the words the error renders
        assert_eq!(
            why.to_string(),
            format!(
                "IB says this order is {word}: it is no longer active, rejected or cancelled at the venue"
            )
        );
        assert_matches!(
            evs.as_slice(),
            [Event::OrderCanceled(c)] if c.order_client_id == key("order-client-id-A")
                && c.cause == CancelCause::Refused
                && over.is_some()
                && c.error.map(vike_errors::NestedError::written) == over,
            "after {first}, {word}"
        );
        assert_eq!(m.ids().resolve(101, ""), None, "the order is retired");
    }
}

/// A fill in flight when IB says `Inactive`: the end waits for the commission like any cancel, and carries its words.
#[test]
fn inactive_waits_for_the_commission_of_a_fill_in_flight() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert!(m.on_order_status(status_word(101, "order-client-id-A", "Inactive")).is_empty());
    let evs = real_commission(&mut m, "e1", 1.25);
    assert_matches!(
        evs.as_slice(),
        [Event::Fill(_), Event::OrderPartiallyFilled(_), Event::OrderCanceled(c)]
            if c.cause == CancelCause::Refused
                && c.error.map(vike_errors::NestedError::written)
                    == RefusalIbkrOrder::IbOrderOver { word: "Inactive".into() }.checked_error()
    );
}

/// The owner's ruling on this path too: an unknown word is never resting, and it is seen in the log. An EMPTY word says
/// nothing at all, as `reconcile::cpapi`'s `row_status` reads it.
#[test]
fn an_unknown_word_ends_the_order_and_an_empty_one_says_nothing() {
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 10.0);
    assert!(m.on_order_status(status_word(101, "order-client-id-A", "")).is_empty());
    let undocumented =
        RefusalIbkrOrder::IbOrderOverUndocumented { word: "SomeNewIbWord".into() }.checked_error();
    assert_matches!(
        m.on_order_status(status_word(101, "order-client-id-A", "SomeNewIbWord")).as_slice(),
        [Event::OrderRejected(r)] if r.error.map(vike_errors::NestedError::written) == undocumented
    );

    let mut m = mapper_submitted("order-client-id-B", 102, 10.0);
    assert!(m.on_order_status(status_word(102, "order-client-id-B", "")).is_empty());
    assert_matches!(
        m.on_order_status(status_word(102, "order-client-id-B", "SomeNewIbWord")).as_slice(),
        [Event::OrderCanceled(c)] if c.cause == CancelCause::Node
            && c.error.map(vike_errors::NestedError::written) == undocumented
    );
}

/// A working order with a warning, or a cancel the venue has not recognized, is not over: on the first status it is
/// accepted like any working order, and neither word ends it.
#[test]
fn a_live_word_on_this_path_ends_nothing() {
    let mut m = mapper_with("order-client-id-A", 101);
    m.on_submit(101, 10.0);
    assert_matches!(
        m.on_order_status(status_word(101, "order-client-id-A", "WarnState")).as_slice(),
        [Event::OrderAccepted(_)]
    );
    assert!(m.on_order_status(status_word(101, "order-client-id-A", "WarnState")).is_empty());
    assert!(m.on_order_status(status_word(101, "order-client-id-A", "PreCancelled")).is_empty());
    assert_eq!(m.ids().resolve(101, ""), Some(key("order-client-id-A")), "the order is still held");
}

/// F7 (re-review of Part B). A cancel that arrives while a fill still waits for its commission is HELD, and the
/// fill goes out with the REAL commission when it comes, the cancel right behind it (the order the engine's FSM
/// needs). It used to flush the fill at once with `commission 0.0 'USD'` and remember the execution as emitted,
/// which dropped the real commission for good.
#[test]
fn a_cancel_waits_for_the_commission_of_a_fill_in_flight_and_the_fill_carries_the_real_commission()
{
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0); // execDetails, NO commission yet
    assert!(
        m.on_order_status(cancelled(101, "order-client-id-A")).is_empty(),
        "the cancel waits: nothing is invented in its place"
    );
    let evs = real_commission(&mut m, "e1", 1.25);
    match evs.as_slice() {
        [Event::Fill(f), Event::OrderPartiallyFilled(p), Event::OrderCanceled(c)] => {
            assert_eq!(f.commission, 1.25, "the bare fill carries the REAL fee");
            assert_eq!(vike_model::asset_word(&f.commission_asset), "USD");
            assert_eq!(p.fill.commission, 1.25);
            assert_eq!(
                (f.trade_id.text().as_str(), p.order_client_id),
                ("e1", key("order-client-id-A"))
            );
            assert_eq!(c.order_client_id, key("order-client-id-A"));
        }
        other => panic!("expected [Fill, PartiallyFilled, Canceled], got {other:?}"),
    }
    assert!(m.pending.is_empty() && m.held_cancels.is_empty());
    assert_eq!(m.ids().resolve(101, ""), None, "the order is retired once the cancel went out");
    assert!(m.recently_finished(&"order-client-id-A".into()));
}

/// Several fills in flight: the cancel goes out behind the LAST commission, not the first.
#[test]
fn a_held_cancel_goes_out_behind_the_last_of_the_commissions_it_waits_for() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 2.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e2", 2.0);
    assert!(m.on_order_status(cancelled(101, "order-client-id-A")).is_empty());
    let first = real_commission(&mut m, "e1", 0.5);
    assert_matches!(first.as_slice(), [Event::Fill(_), Event::OrderPartiallyFilled(_)]);
    let second = real_commission(&mut m, "e2", 0.5);
    assert_matches!(
        second.as_slice(),
        [Event::Fill(_), Event::OrderPartiallyFilled(_), Event::OrderCanceled(_)]
    );
}

/// A commission that does not come is not waited for for ever: the cancel is RELEASED after the bound, the
/// fills book with an UNKNOWN commission (0.0, no commission currency: `commission` is a bare `f64`), and the late real
/// commission is a no-op that is not parked.
#[test]
fn a_cancel_whose_commission_never_comes_is_released_after_the_bound_with_an_unknown_commission() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0); // execDetails, NO commission yet
    assert!(m.on_order_status(cancelled(101, "order-client-id-A")).is_empty());
    // Not yet: the first pass only stamps the cancel, and a pass inside the bound releases nothing.
    assert!(m.release_held_cancels(0, CANCEL_COMMISSION_WAIT_MS).is_empty());
    assert!(
        m.release_held_cancels(CANCEL_COMMISSION_WAIT_MS - 1, CANCEL_COMMISSION_WAIT_MS).is_empty()
    );
    let out = m.release_held_cancels(CANCEL_COMMISSION_WAIT_MS, CANCEL_COMMISSION_WAIT_MS);
    match out.as_slice() {
        [Event::Fill(f), Event::OrderPartiallyFilled(p), Event::OrderCanceled(c)] => {
            assert_eq!(f.commission, 0.0, "fee UNKNOWN is booked as 0.0");
            assert_eq!(
                vike_model::asset_word(&f.commission_asset),
                "",
                "...with no fee currency, so nothing is attributed"
            );
            assert_eq!(p.order_client_id, key("order-client-id-A"));
            assert_eq!(c.order_client_id, key("order-client-id-A"));
        }
        other => panic!("expected [Fill, PartiallyFilled, Canceled], got {other:?}"),
    }
    assert!(
        m.commission_book
            .get("e1")
            .is_some_and(|b| b.fill_commission == 0.0 && b.fill_asset.is_empty()),
        "the execution is remembered as booked with an unknown fee"
    );
    // The late real commission: NOT parked, and no longer only logged: it goes out as a commission adjustment
    // carrying the whole real commission, which the engine books once (decision 0238).
    match real_commission(&mut m, "e1", 1.25).as_slice() {
        [Event::CommissionCorrection(a)] => {
            assert_eq!(
                a.extra_commission, 1.25,
                "the fill carried 0.0, so the adjustment is the whole fee"
            );
            assert_eq!(vike_model::asset_word(&a.commission_asset), "USD");
            assert_eq!(
                (a.trade_id.text().as_str(), a.order_client_id, a.symbol.as_str(), a.venue.word()),
                ("e1", key("order-client-id-A"), "AAPL.SMART.USD", "ibkr"),
                "it names the fill's own trade id, order and symbol"
            );
            assert_eq!((a.last_price, a.timestamp), (190.0, 1), "and the fill's price and time");
        }
        other => panic!("expected one FeeAdjustment, got {other:?}"),
    }
    assert!(m.commissions.is_empty());
    // ...once: the same report again (a replay) emits nothing.
    assert!(real_commission(&mut m, "e1", 1.25).is_empty());
    assert!(
        m.release_held_cancels(10 * CANCEL_COMMISSION_WAIT_MS, CANCEL_COMMISSION_WAIT_MS)
            .is_empty()
    );
}

/// **The venue is ASKED for the commission before the commission is booked unknown.** The stranded-fill ladder's first ask falls
/// at `PENDING_COMMISSION_GRACE_MS` (15 s), after the cancel's own bound (5 s), so the release used to preempt the one
/// mechanism that re-delivers a lost commission report (`reqExecutions`). Now the bound that runs out ASKS (once), the
/// release moves out by `COMMISSION_REREQUEST_WAIT_MS`, and the report the venue sends back joins the fill with its
/// REAL commission, the cancel right behind it: nothing is booked unknown.
#[test]
fn a_cancel_asks_the_venue_for_the_commission_before_it_books_the_commission_unknown() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0); // execDetails, NO commission yet
    assert!(m.on_order_status(cancelled(101, "order-client-id-A")).is_empty());
    let w = CANCEL_COMMISSION_WAIT_MS;

    assert!(!m.ask_for_held_commissions(0, w), "the first pass has not stamped the cancel yet");
    assert!(m.release_held_cancels(0, w).is_empty(), "...the release pass stamps it");
    assert!(!m.ask_for_held_commissions(w - 1, w), "inside the bound nothing is asked");
    assert!(
        m.ask_for_held_commissions(w, w),
        "the bound ran out with a fill unjoined: ask the venue"
    );
    assert!(!m.ask_for_held_commissions(w + 1, w), "once per cancel");

    // The release moved out: the old bound is no longer the one.
    assert!(m.release_held_cancels(w, w).is_empty());
    assert!(m.release_held_cancels(w + COMMISSION_REREQUEST_WAIT_MS - 1, w).is_empty());
    // The answer inside the new bound is the ordinary join, with the real commission.
    let evs = real_commission(&mut m, "e1", 1.25);
    match evs.as_slice() {
        [Event::Fill(f), Event::OrderPartiallyFilled(_), Event::OrderCanceled(c)] => {
            assert_eq!(f.commission, 1.25, "the REAL fee, not 0.0");
            assert_eq!(vike_model::asset_word(&f.commission_asset), "USD");
            assert_eq!(c.order_client_id, key("order-client-id-A"));
        }
        other => panic!("expected [Fill, PartiallyFilled, Canceled], got {other:?}"),
    }
    assert!(m.held_cancels.is_empty());
    assert!(
        m.commission_book.get("e1").is_some_and(|b| b.fill_commission == 1.25),
        "the fee went out REAL, so there is nothing unknown to correct"
    );
}

/// An ask the venue does not answer ends as before, one reply window later: the commission is booked unknown, loudly.
#[test]
fn an_unanswered_ask_releases_the_commission_unknown_after_the_reply_window() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert!(m.on_order_status(cancelled(101, "order-client-id-A")).is_empty());
    let w = CANCEL_COMMISSION_WAIT_MS;
    assert!(m.release_held_cancels(0, w).is_empty());
    assert!(m.ask_for_held_commissions(w, w));
    let out = m.release_held_cancels(w + COMMISSION_REREQUEST_WAIT_MS, w);
    match out.as_slice() {
        [Event::Fill(f), Event::OrderPartiallyFilled(_), Event::OrderCanceled(_)] => {
            assert_eq!(f.commission, 0.0, "nobody answered: the fee is unknown, booked 0.0");
        }
        other => panic!("expected [Fill, PartiallyFilled, Canceled], got {other:?}"),
    }
    assert!(
        m.commission_book
            .get("e1")
            .is_some_and(|b| b.fill_commission == 0.0 && b.fill_asset.is_empty())
    );
}

/// No ask while the connection LEARNS the venue (the request would end into the learning's `SnapshotEnd`): the cancel is
/// released at the old bound, and asked as soon as the learning is over.
#[test]
fn nothing_is_asked_while_the_connection_learns_the_venue() {
    use crate::transport::SnapshotRequest;
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert!(m.on_order_status(cancelled(101, "order-client-id-A")).is_empty());
    let w = CANCEL_COMMISSION_WAIT_MS;
    assert!(m.release_held_cancels(0, w).is_empty());

    m.begin_learning();
    assert!(!m.ask_for_held_commissions(w, w), "learning the open orders");
    let _ = m.snapshot_ended(SnapshotRequest::OpenOrders, true);
    assert!(!m.ask_for_held_commissions(w, w), "learning the executions");
    let _ = m.snapshot_ended(SnapshotRequest::Executions, true);
    assert!(m.ask_for_held_commissions(w, w), "once the learning is over the venue is asked");
}

/// No ask with the stream DEAD (nothing can answer a request into a socket nobody reads): the cancel is released at the
/// old bound with the commission unknown, not held `COMMISSION_REREQUEST_WAIT_MS` longer for an answer that cannot come.
#[test]
fn nothing_is_asked_with_the_stream_dead_and_the_cancel_goes_at_the_old_bound() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert!(m.on_order_status(cancelled(101, "order-client-id-A")).is_empty());
    let w = CANCEL_COMMISSION_WAIT_MS;
    assert!(m.release_held_cancels(0, w).is_empty());

    m.ids_mut().mark_stream_dead("connection reset by peer");
    assert!(!m.ask_for_held_commissions(w, w), "a dead stream is never asked");
    let out = m.release_held_cancels(w, w);
    assert!(
        matches!(
            out.as_slice(),
            [Event::Fill(_), Event::OrderPartiallyFilled(_), Event::OrderCanceled(_)]
        ),
        "released at the old bound: {out:?}"
    );
    assert!(
        m.commission_book
            .get("e1")
            .is_some_and(|b| b.fill_commission == 0.0 && b.fill_asset.is_empty())
    );
}

/// A cancel with nothing in flight goes out at once, as before.
#[test]
fn a_cancel_with_no_fill_in_flight_goes_out_at_once() {
    let mut m = mapper_submitted("order-client-id-A", 101, 10.0);
    assert_matches!(
        m.on_order_status(cancelled(101, "order-client-id-A")).as_slice(),
        [Event::OrderCanceled(_)]
    );
}

/// The held cancel is moot when the commission completes the order: it ends `Filled`, no cancel follows.
#[test]
fn a_held_cancel_is_dropped_when_the_fill_it_waited_for_completes_the_order() {
    let mut m = mapper_submitted("order-client-id-A", 101, 4.0);
    let _ = exec(&mut m, 101, "order-client-id-A", "e1", 4.0);
    assert!(m.on_order_status(cancelled(101, "order-client-id-A")).is_empty());
    let evs = real_commission(&mut m, "e1", 1.0);
    assert_matches!(evs.as_slice(), [Event::Fill(_), Event::OrderFilled(_)]);
    assert!(m.held_cancels.is_empty());
}
