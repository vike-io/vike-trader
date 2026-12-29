//! The fill tracker over a close's legs, and the proof that the closing fill's id survives the core's dedup.

use super::*;
use crate::execution::event_mapper::map_fxcm_event;
use vike_execution::{Account, BalanceMode, FillFold};
use vike_model::Venue;
use vike_model::events::{FillEvent, OrderFilled};
use vike_order_sessions::test_support::key;

// ---- the tracker -----------------------------------------------------------------------------------------------------

fn fill_event(order_id: &str, trade_id: &str, side: &str, amount: i64) -> Vec<Event> {
    let v = serde_json::json!({
        "kind": "fill", "order_id": order_id, "trade_id": trade_id, "instrument": EURUSD,
        "side": side, "amount": amount, "rate": 1.1, "commission": 0.0, "timestamp": 0
    });
    map_fxcm_event(&v, key("c-1"))
}

fn names(evs: &[Event]) -> Vec<&'static str> {
    evs.iter()
        .map(|e| match e {
            Event::Fill(_) => "Fill",
            Event::OrderFilled(_) => "OrderFilled",
            Event::OrderPartiallyFilled(_) => "OrderPartiallyFilled",
            Event::OrderCanceled(_) => "OrderCanceled",
            _ => "other",
        })
        .collect()
}

#[test]
fn a_one_leg_close_ends_with_the_plain_order_filled() {
    let mut track = CloseTracker::new(1000, None);
    let (evs, done) = track.relabel(&"o1".into(), fill_event("o1", "101-close-o1", "S", 1000));
    assert_eq!(names(&evs), ["Fill", "OrderFilled"]);
    assert!(done);
}

#[test]
fn several_legs_are_partial_fills_until_the_last() {
    let mut track = CloseTracker::new(2000, None);
    let (first, done) = track.relabel(&"o1".into(), fill_event("o1", "101-close-o1", "S", 1000));
    assert_eq!(names(&first), ["Fill", "OrderPartiallyFilled"]);
    assert!(!done);
    let (last, done) = track.relabel(&"o2".into(), fill_event("o2", "102-close-o2", "S", 1000));
    assert_eq!(names(&last), ["Fill", "OrderFilled"]);
    assert!(done, "the close is complete: the caller forgets it");
}

#[test]
fn legs_that_were_not_sent_end_the_order_cancelled_after_its_last_fill() {
    let gone = RefusalFxcmOrder::CloseLegNotClosed {
        trade_id: "102".into(),
        why: Box::new(RefusalFxcmOrder::Native { code: -3, message: "gone".into() }),
    };
    let mut track = CloseTracker::new(1000, Some(gone.clone()));
    let (evs, done) = track.relabel(&"o1".into(), fill_event("o1", "101-close-o1", "S", 1000));
    // PartiallyFilled -> Canceled is a legal path; Filled would claim the whole order, and Rejected is illegal there.
    assert_eq!(names(&evs), ["Fill", "OrderPartiallyFilled", "OrderCanceled"]);
    assert!(done);
    let Some(Event::OrderCanceled(c)) = evs.last() else { panic!("a cancel last") };
    assert_eq!(c.order_client_id, key("c-1"));
    // The node's own end: its `error` says which (SPEC_NO_TEXT §1.1).
    assert_eq!(
        (c.cause, c.error),
        (CancelCause::Node, gone.checked_error().map(vike_errors::NestedError::new))
    );
}

#[test]
fn what_is_not_a_fill_passes_through_untouched() {
    let mut track = CloseTracker::new(
        1000,
        Some(RefusalFxcmOrder::CloseTimeRanOut { trade_id: "102".into(), more: 0 }),
    );
    let canceled = vec![Event::OrderCanceled(OrderCanceled {
        order_client_id: key("c-1"),
        timestamp: 0,
        error: None,
        cause: CancelCause::VenueUnknown,
        filled_qty: None,
    })];
    let before = format!("{canceled:?}");
    let (evs, done) = track.relabel(&"o1".into(), canceled);
    assert_eq!(format!("{evs:?}"), before, "a removal of a venue order the close did not send");
    assert!(!done);
}

/// The venue removing a sent leg: an Orders Delete with status `R` (`rejected`) or `C` (`canceled`), as the shim writes it.
fn removal(order_id: &str, kind: &str) -> Vec<Event> {
    let v = serde_json::json!({"kind": kind, "order_id": order_id, "timestamp": 7});
    map_fxcm_event(&v, key("c-1"))
}

fn rest_at(rate: f64) -> LimitRest {
    LimitRest { instrument: EURUSD.into(), buy: false, rate }
}

/// **Finding 1(a) of the 2026-11-16 review: a sent leg the venue removes unfilled is a MISS, never an `OrderRejected`.** The
/// core holds the order `Accepted`, and the FSM refuses a rejection from there: the order stayed `Accepted` for ever. A
/// MARKET close whose one leg is removed ends `OrderCanceled` (legal from `Accepted`), in words, whether the venue said `R`
/// or `C`.
#[test]
fn a_market_close_the_venue_removes_unfilled_ends_cancelled_in_words_never_rejected() {
    for kind in ["rejected", "canceled"] {
        let mut track = CloseTracker::new(10_000, None).with_legs(vec![("o1".into(), 10_000)]);
        let (evs, done) = track.relabel(&"o1".into(), removal("o1", kind));
        assert_eq!(names(&evs), ["OrderCanceled"], "{kind}");
        assert!(done, "{kind}");
        let Some(Event::OrderCanceled(c)) = evs.last() else { panic!("a cancel") };
        let why = removed_leg(kind, 10_000, "o1");
        assert_eq!(
            (c.cause, c.error, c.timestamp),
            (CancelCause::Node, why.checked_error().map(vike_errors::NestedError::new), 7),
            "{kind}: the node's end says which"
        );
        assert!(
            why.to_string().contains("without filling it") && why.to_string().contains("order o1")
        );
    }
}

/// What the close's miss reads off the venue's removal of the leg `oid` owing `owed` (`removal`'s `kind`): an `R` its
/// rejection, a `C` that said no words the bare removal.
fn removed_leg(kind: &str, owed: i64, oid: &str) -> RefusalFxcmOrder {
    match kind {
        "rejected" => RefusalFxcmOrder::CloseLegRejected {
            owed,
            oid: oid.into(),
            why: Box::new(RefusalFxcmOrder::RejectedAfterAccepting { words: "rejected".into() }),
        },
        _ => RefusalFxcmOrder::CloseLegRemoved { owed, oid: oid.into() },
    }
}

/// The miss now reads the removal's `error` instead of its `reason`; its words are the ones the reason read gave, byte for
/// byte (the venue's rejection inside the removal's words).
#[test]
fn a_rejected_legs_miss_keeps_the_words_the_reason_read_gave() {
    let rejected = RefusalFxcmOrder::RejectedAfterAccepting { words: "rejected".into() };
    let said = format!(
        "fxcm: the venue removed the close of 10000 units (order o1) without filling it ({rejected}): nothing of it \
         closed"
    );
    assert_eq!(removed_leg("rejected", 10_000, "o1").to_string(), said);
    assert!(removed_leg("rejected", 10_000, "o1").checked_error().is_some());
}

/// A CLOSE LIMIT whose every leg is removed unfilled emits nothing: it waits, out of `closes`, for the exec thread to rest
/// its limit as the trade's `L` (`take_missed`), with the words, the units the legs owed and the removal's time.
#[test]
fn a_close_limit_that_missed_whole_is_left_to_rest_as_the_trades_take_profit() {
    let mut closes = OrderKeyIndex::default();
    let track = CloseTracker::new(10_000, None)
        .with_legs(vec![("o1".into(), 10_000)])
        .resting_at(rest_at(1.0945));
    let c1 = key("c-1");
    closes.insert(c1, track);
    let (evs, done) = closes.get_mut(c1).unwrap().relabel(&"o1".into(), removal("o1", "rejected"));
    assert!(evs.is_empty() && !done, "{evs:?}");
    let missed = take_missed(&mut closes);
    assert!(closes.is_empty(), "taken out of the table");
    let [(key, missed)] = &missed[..] else { panic!("one miss: {missed:?}") };
    assert_eq!(*key, c1);
    assert_eq!((missed.rest.clone(), missed.units, missed.at), (rest_at(1.0945), 10_000, 7));
    assert_eq!(missed.why, removed_leg("rejected", 10_000, "o1"));
    assert!(take_missed(&mut closes).is_empty(), "taken once");
}

/// Two legs, one missed: the order goes on while the other owes, and ends `OrderCanceled` in words after its fill (a
/// partly filled close cannot rest a part of a trade as an `L`). In the other order the same: the fill first is partial,
/// the miss ends it.
#[test]
fn a_leg_that_misses_beside_one_that_fills_ends_the_order_cancelled_after_the_fill() {
    let fresh = || {
        CloseTracker::new(2000, None)
            .with_legs(vec![("o1".into(), 1000), ("o2".into(), 1000)])
            .resting_at(rest_at(1.0945))
    };
    let mut track = fresh();
    let (evs, done) = track.relabel(&"o1".into(), removal("o1", "canceled"));
    assert!(evs.is_empty() && !done, "the other leg still owes: {evs:?}");
    let (evs, done) = track.relabel(&"o2".into(), fill_event("o2", "102-close-o2", "S", 1000));
    assert_eq!(names(&evs), ["Fill", "OrderPartiallyFilled", "OrderCanceled"]);
    assert!(done);
    let mut track = fresh();
    let (evs, _) = track.relabel(&"o1".into(), fill_event("o1", "101-close-o1", "S", 1000));
    assert_eq!(names(&evs), ["Fill", "OrderPartiallyFilled"]);
    let (evs, done) = track.relabel(&"o2".into(), removal("o2", "rejected"));
    assert_eq!(names(&evs), ["OrderCanceled"]);
    assert!(done);
    let mut closes = OrderKeyIndex::default();
    closes.insert(key("c-1"), track);
    assert!(take_missed(&mut closes).is_empty(), "something filled: nothing to rest");
}

/// An IOC Close Limit that filled in PART and was then removed: only what it still owed is a miss, and the order ends
/// `OrderCanceled` after the part (never rested: a part of a trade is no `L`).
#[test]
fn a_close_limit_that_filled_in_part_then_was_removed_ends_cancelled() {
    let mut track = CloseTracker::new(10_000, None)
        .with_legs(vec![("o1".into(), 10_000)])
        .resting_at(rest_at(1.0945));
    let (evs, done) = track.relabel(&"o1".into(), fill_event("o1", "101-close-o1", "S", 4000));
    assert_eq!(names(&evs), ["Fill", "OrderPartiallyFilled"]);
    assert!(!done);
    let (evs, done) = track.relabel(&"o1".into(), removal("o1", "canceled"));
    assert_eq!(names(&evs), ["OrderCanceled"]);
    assert!(done);
    let Some(Event::OrderCanceled(c)) = evs.last() else { panic!("a cancel") };
    assert_eq!(
        c.error,
        removed_leg("canceled", 6000, "o1").checked_error().map(vike_errors::NestedError::new)
    );
}

// ---- the closing fill's id -------------------------------------------------------------------------------------------

/// `Account::apply_fill` over the events a mapped envelope carries.
fn fold(account: &mut Account, evs: &[Event]) -> Vec<FillFold> {
    evs.iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some(account.apply_fill(f)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_close_under_the_opening_fills_trade_id_is_refused_by_the_core_and_the_close_id_is_not() {
    let mut account = Account::new(1.0, Venue::Fxcm, None, BalanceMode::Delta);
    assert_eq!(fold(&mut account, &fill_event("o0", "101", "B", 2000)), [FillFold::Applied]);
    assert_eq!(account.net_qty("EURUSD"), 2000.0);

    // The collision the closing id exists to avoid: the venue's trade id is the same on the way out as on the way in,
    // the core has folded it, and a REAL close is dropped. (The same class bit Dukascopy on 2026-10-26.)
    let same_id = fill_event("o1", "101", "S", 2000);
    assert_eq!(fold(&mut account, &same_id), [FillFold::Collision]);
    assert_eq!(account.net_qty("EURUSD"), 2000.0, "the position never closed");

    // The id `fcshim.cpp` mints, `<trade id>-close-<closing order id>`, is its own fill, and it closes the position.
    let closing = fill_event("o1", "101-close-o1", "S", 2000);
    assert_eq!(fold(&mut account, &closing), [FillFold::Applied]);
    assert_eq!(account.net_qty("EURUSD"), 0.0);
    // ...and the SAME close delivered twice (a reconnect replay re-derives the same id) is folded once.
    assert_eq!(fold(&mut account, &closing), [FillFold::Duplicate]);
}

#[test]
fn two_partial_closes_of_one_trade_are_two_fills() {
    // Both rows may carry the same trade id; the closing order tells them apart.
    let mut account = Account::new(1.0, Venue::Fxcm, None, BalanceMode::Delta);
    fold(&mut account, &fill_event("o0", "101", "B", 2000));
    assert_eq!(
        fold(&mut account, &fill_event("o1", "101-close-o1", "S", 1000)),
        [FillFold::Applied]
    );
    assert_eq!(
        fold(&mut account, &fill_event("o2", "101-close-o2", "S", 1000)),
        [FillFold::Applied]
    );
    assert_eq!(account.net_qty("EURUSD"), 0.0);
}

/// A closing fill decodes to the SELL of a BUY trade it closed, in base units, at the close rate.
#[test]
fn the_closing_envelope_decodes_to_the_opposite_side_at_the_close_rate() {
    let evs = fill_event("o1", "101-close-o1", "S", 1000);
    let Some(Event::OrderFilled(OrderFilled { fill, .. })) = evs.get(1) else {
        panic!("a fill dual-publishes: {evs:?}")
    };
    let FillEvent { side, last_qty, trade_id, .. } = fill;
    assert_eq!((*side, *last_qty, trade_id.text().as_str()), (-1, 1000.0, "101-close-o1"));
}
