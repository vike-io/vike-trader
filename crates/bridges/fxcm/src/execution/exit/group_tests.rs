//! One exit over several trades, as the exec thread keeps it: how the legs' fills and the venue's removals read as the ONE
//! order the core knows, and what a cancel and a modify (the rate and the size) do to the legs. The venue is scripted
//! ([`crate::exit_script::Script`]); the envelopes are the shim's own, decoded by the real mapper.

use serde_json::json;
use vike_model::events::Event;

use super::*;
use crate::execution::event_mapper::map_fxcm_event;
use crate::execution::execution_tests::modified_to;
use crate::exit_script::Script;
use crate::transport::sys::FxcmError;
use vike_order_sessions::test_support::key;

const RATE: f64 = 1.1175;
const ORDER_CLIENT_ID: &str = "c-stop";

fn leg(order: &str, trade: &str, units: i64) -> ExitLeg {
    ExitLeg {
        order_id: order.into(),
        trade_id: trade.into(),
        units,
        rate: RATE,
        account_id: "7".into(),
        offer_id: "1".into(),
        taken_over: false,
    }
}

/// The texts of `ids`, to compare with a written list.
fn texts(ids: &[OrderVenueId]) -> Vec<&str> {
    ids.iter().map(OrderVenueId::as_str).collect()
}

/// A SELL stop over three 1000-unit trades.
fn three() -> ExitGroup {
    ExitGroup::new(
        ExitKind::Stop,
        false,
        "EUR/USD",
        vec![leg("A1", "101", 1000), leg("A2", "102", 1000), leg("A3", "103", 1000)],
    )
}

fn names(evs: &[Event]) -> Vec<&'static str> {
    evs.iter()
        .map(|e| match e {
            Event::Fill(_) => "Fill",
            Event::OrderFilled(_) => "OrderFilled",
            Event::OrderPartiallyFilled(_) => "OrderPartiallyFilled",
            Event::OrderCanceled(_) => "OrderCanceled",
            Event::OrderRejected(_) => "OrderRejected",
            Event::OrderModified(_) => "OrderModified",
            Event::OrderModifyRejected(_) => "OrderModifyRejected",
            _ => "other",
        })
        .collect()
}

/// The decoded events of a closing fill of `order` for `units` (the real mapper, routed to `ORDER_CLIENT_ID`).
fn fired(order: &str, trade: &str, units: i64) -> Vec<Event> {
    map_fxcm_event(
        &json!({"kind":"fill","order_id":order,"trade_id":format!("{trade}-close-{order}"),
                "instrument":"EUR/USD","side":"S","amount":units,"rate":1.1170,"commission":0.0,
                "remain_trade_id":"","timestamp":0}),
        key(ORDER_CLIENT_ID),
    )
}

fn removed(order: &str) -> Vec<Event> {
    map_fxcm_event(&json!({"kind":"canceled","order_id":order,"timestamp":0}), key(ORDER_CLIENT_ID))
}

// ---- the core's numbers --------------------------------------------------------------------------------------------

#[test]
fn a_modify_is_read_as_a_rate_a_size_or_both() {
    assert_eq!(Want::of(3000.0, None, Some(1.12)), Ok(Want { qty: None, rate: Some(1.12) }));
    assert_eq!(Want::of(3000.0, Some(2000.0), None), Ok(Want { qty: Some(2000), rate: None }));
    assert_eq!(
        Want::of(3000.0, Some(2000.0), Some(1.12)),
        Ok(Want { qty: Some(2000), rate: Some(1.12) })
    );
    // the order's own size is no change
    assert_eq!(
        Want::of(3000.0, Some(3000.0), Some(1.12)),
        Ok(Want { qty: None, rate: Some(1.12) })
    );
}

#[test]
fn a_modify_that_names_nothing_or_nonsense_is_refused_in_words() {
    assert_eq!(Want::of(3000.0, None, None), Err(RefusalFxcmOrder::ExitModifyNamesNeither));
    assert!(Want::of(3000.0, Some(3000.0), None).is_err(), "the same size and no rate is nothing");
    for bad in [0.0, -1000.0, 1500.5, f64::NAN, f64::INFINITY, 1e30] {
        let why = Want::of(3000.0, Some(bad), None).expect_err("not a size").to_string();
        assert!(why.contains("whole number of base units"), "{bad}: {why}");
    }
    for bad in [0.0, -1.0, f64::NAN] {
        assert!(
            Want::of(3000.0, None, Some(bad))
                .expect_err("not a rate")
                .to_string()
                .contains("not a positive")
        );
    }
}

// ---- the fills ------------------------------------------------------------------------------------------------------

/// Each leg that fires is a fill of the ONE order: partial until the leg that leaves none resting, which is the fill.
#[test]
fn the_fills_of_the_legs_read_as_one_order() {
    let mut group = three();
    let (first, ended) = group.fold(&"A1".into(), fired("A1", "101", 1000));
    assert_eq!(names(&first), ["Fill", "OrderPartiallyFilled"]);
    assert!(!ended);
    let (second, ended) = group.fold(&"A3".into(), fired("A3", "103", 1000));
    assert_eq!(names(&second), ["Fill", "OrderPartiallyFilled"], "a leg need not fire in order");
    assert!(!ended);
    let (last, ended) = group.fold(&"A2".into(), fired("A2", "102", 1000));
    assert_eq!(names(&last), ["Fill", "OrderFilled"]);
    assert!(ended, "the last leg ends the order");
    assert_eq!(group.total(), 3000);
}

/// An exit of one trade ends exactly as it always did.
#[test]
fn an_exit_of_one_leg_is_filled_or_cancelled_as_before() {
    let one = || ExitGroup::new(ExitKind::Limit, false, "EUR/USD", vec![leg("A1", "101", 1000)]);
    let (evs, ended) = one().fold(&"A1".into(), fired("A1", "101", 1000));
    assert_eq!((names(&evs), ended), (vec!["Fill", "OrderFilled"], true));
    let (evs, ended) = one().fold(&"A1".into(), removed("A1"));
    assert_eq!((names(&evs), ended), (vec!["OrderCanceled"], true));
}

/// A ForexConnect reconnect re-surfaces trades: a leg's fill delivered twice counts once, and the order does not end early.
#[test]
fn a_leg_whose_fill_is_delivered_twice_counts_once() {
    let mut group = three();
    group.fold(&"A1".into(), fired("A1", "101", 1000));
    let (again, ended) = group.fold(&"A1".into(), fired("A1", "101", 1000));
    assert_eq!(names(&again), ["Fill", "OrderPartiallyFilled"]);
    assert!(!ended);
    assert_eq!(group.covered(), 2000, "A2 and A3 still rest");
    assert_eq!(group.total(), 3000);
}

// ---- the venue's removal of a leg ---------------------------------------------------------------------------------

/// A trade closed another way takes its exits with it: while other legs rest the core is told the cover the venue still
/// backs, and the order ends cancelled with its last leg.
#[test]
fn a_leg_the_venue_removes_narrows_the_order_and_the_last_one_ends_it() {
    let mut group = three();
    let (evs, ended) = group.fold(&"A2".into(), removed("A2"));
    assert_eq!(names(&evs), ["OrderModified"]);
    assert_eq!(modified_to(&evs), Some(2000.0));
    assert!(!ended);
    let (evs, ended) = group.fold(&"A1".into(), removed("A1"));
    assert_eq!(modified_to(&evs), Some(1000.0));
    assert!(!ended);
    let (evs, ended) = group.fold(&"A3".into(), removed("A3"));
    assert_eq!(names(&evs), ["OrderCanceled"]);
    assert!(ended);
}

/// A leg's expiry or rejection while others rest narrows the order like a removal, never ends it (fxcm's mapper makes
/// neither today: a latent hole). Only the last leg ends the order, and a rejection then ends it `OrderCanceled` under the
/// leg's error, `CancelCause::Refused` read off that error: the order was accepted at placement, and the FSM takes no
/// `OrderRejected` from there.
#[test]
fn a_leg_that_expires_or_is_rejected_narrows_the_order_and_only_the_last_ends_it() {
    use vike_model::events::{OrderExpired, OrderRejected};
    let why = RefusalFxcmOrder::Native { code: -6, message: "refused".into() };
    let rejected = || {
        vec![Event::OrderRejected(OrderRejected {
            order_client_id: key(ORDER_CLIENT_ID),
            timestamp: 0,
            cause: None,
            error: why.checked_error().map(vike_errors::NestedError::new),
        })]
    };
    let mut group = three();
    let expired =
        Event::OrderExpired(OrderExpired { order_client_id: key(ORDER_CLIENT_ID), timestamp: 0 });
    let (evs, ended) = group.fold(&"A1".into(), vec![expired]);
    assert_eq!((names(&evs), modified_to(&evs)), (vec!["OrderModified"], Some(2000.0)));
    assert!(!ended, "two legs still rest");
    let (evs, ended) = group.fold(&"A2".into(), rejected());
    assert_eq!((names(&evs), modified_to(&evs)), (vec!["OrderModified"], Some(1000.0)));
    assert!(!ended, "one leg still rests");
    let (evs, ended) = group.fold(&"A3".into(), rejected());
    let [Event::OrderCanceled(c)] = evs.as_slice() else {
        panic!("one OrderCanceled, got {evs:?}")
    };
    assert_eq!(
        (c.cause, c.error),
        (CancelCause::Refused, why.checked_error().map(vike_errors::NestedError::new)),
        "the leg's error is carried on"
    );
    assert!(ended, "the last leg ends the order");
}

/// A rejection that carries no error says nothing more: the order ends with the venue as its cause.
#[test]
fn a_last_leg_rejected_without_an_error_ends_by_the_venue() {
    use vike_model::events::OrderRejected;
    let mut group = ExitGroup::new(ExitKind::Stop, false, "EUR/USD", vec![leg("A1", "101", 1000)]);
    let rejected = vec![Event::OrderRejected(OrderRejected {
        order_client_id: key(ORDER_CLIENT_ID),
        timestamp: 0,
        cause: None,
        error: None,
    })];
    let (evs, ended) = group.fold(&"A1".into(), rejected);
    let [Event::OrderCanceled(c)] = evs.as_slice() else { panic!("one OrderCanceled: {evs:?}") };
    assert_eq!((c.cause, c.error), (CancelCause::Venue, None));
    assert!(ended);
}

/// What fired counts in the size the venue backs: one leg fired, one removed, one resting -> 2000 of the 3000.
#[test]
fn the_narrowed_size_counts_what_already_fired() {
    let mut group = three();
    group.fold(&"A1".into(), fired("A1", "101", 1000));
    let (evs, _) = group.fold(&"A2".into(), removed("A2"));
    assert_eq!(modified_to(&evs), Some(2000.0));
    let (evs, ended) = group.fold(&"A3".into(), removed("A3"));
    assert_eq!(
        names(&evs),
        ["OrderCanceled"],
        "cancelled after a partial fill: the legal terminal"
    );
    assert!(ended);
}

/// The echo of a leg that already fired, and the news of a venue order that is none of this group's, say nothing.
#[test]
fn the_echo_of_a_fired_leg_and_a_stranger_say_nothing() {
    let mut group = three();
    group.fold(&"A1".into(), fired("A1", "101", 1000));
    assert!(group.fold(&"A1".into(), removed("A1")).0.is_empty());
    assert!(group.fold(&"ZZ".into(), removed("ZZ")).0.is_empty());
    assert_eq!(group.covered(), 2000);
}

// ---- a partial close ----------------------------------------------------------------------------------------------

/// The venue keeps the exit on the remainder (same order id, the amount cut, the NEW trade id): the leg follows, and the size
/// the venue backs is the remainder's.
#[test]
fn a_partial_close_moves_the_leg_to_the_remainder_and_cuts_it() {
    let mut group = three();
    group.follow_split("102", "202", 400);
    let moved: Vec<(&str, &str, i64)> =
        group.legs().iter().map(|l| (l.order_id.as_str(), l.trade_id.as_str(), l.units)).collect();
    assert_eq!(moved, [("A1", "101", 1000), ("A2", "202", 600), ("A3", "103", 1000)]);
    assert_eq!(group.covered(), 2600);
    // a trade no leg covers is none of this group's
    group.follow_split("999", "998", 100);
    assert_eq!(group.covered(), 2600);
    // the exit that then fires closes the remainder: the order still ends with its last leg, whatever the cut
    group.fold(&"A1".into(), fired("A1", "101", 1000));
    group.fold(&"A3".into(), fired("A3", "103", 1000));
    let (last, ended) = group.fold(&"A2".into(), fired("A2", "202", 600));
    assert_eq!(names(&last), ["Fill", "OrderFilled"]);
    assert!(ended);
}

// ---- a cancel -----------------------------------------------------------------------------------------------------

#[test]
fn a_cancel_removes_every_leg() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    let done = group.cancel(&mut venue);
    assert_eq!(texts(&done.removed), ["A1", "A2", "A3"]);
    assert_eq!(done.refused, None);
    assert!(group.legs().is_empty());
    assert_eq!(venue.log, ["delete A1", "delete A2", "delete A3"]);
}

/// A leg that will not go does not keep the others resting: all are tried, and the words name what remains.
#[test]
fn a_leg_that_will_not_go_leaves_the_rest_removed_and_is_named() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    venue.delete_refused.insert("A2".into());
    let done = group.cancel(&mut venue);
    assert_eq!(texts(&done.removed), ["A1", "A3"]);
    let why = done.refused.expect("one is still resting");
    assert!(why.checked_error().is_some(), "{why:?}");
    let why = why.to_string();
    assert!(why.contains("1 of the 3 exits") && why.contains("order A2 on trade 102"), "{why}");
    assert_eq!(group.legs().len(), 1);
    assert_eq!(group.total(), 1000);
    assert!(!done.outcome_unknown, "a refused leg surely rests");
}

/// FX-2: a leg whose cancel was SENT and got no answer may be gone: the cancel is of unknown outcome only while no leg
/// that remains surely rests (refused, or never tried for lack of time). The leg stays in the group either way.
#[test]
fn a_leg_whose_cancel_got_no_answer_is_unknown_unless_another_surely_rests() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    venue.delete_unknown.insert("A2".into());
    let done = group.cancel(&mut venue);
    assert_eq!(texts(&done.removed), ["A1", "A3"]);
    assert!(done.outcome_unknown);
    assert!(
        done.refused
            .expect("one may rest")
            .to_string()
            .contains("1 of the 3 exits of this order may still rest")
    );
    assert_eq!(group.legs().len(), 1, "kept: the venue's own delete of it ends it");

    // A3 refused; then A3 never tried (`may_start` is asked before the second and third legs, false from its second answer)
    for (refused, out_of_time) in [(Some("A3"), None), (None, Some(2))] {
        let mut group = three();
        let mut venue = Script::new("[]", "[]");
        venue.delete_unknown.insert("A2".into());
        venue.delete_refused.extend(refused.map(String::from));
        venue.out_of_time_from = out_of_time;
        let done = group.cancel(&mut venue);
        assert!(!done.outcome_unknown, "{refused:?} {out_of_time:?}: {done:?}");
        assert!(done.refused.expect("two remain").to_string().contains("are still resting"));
    }
}

/// A leg the venue no longer holds (`ORA-20186`: it fired, or the venue removed it) is no refusal: the cancel says the
/// venue no longer holds it and the leg STAYS, so its own event (its fill, its `canceled` envelope) ends it. Beside a leg
/// of unknown outcome the cancel is unknown; beside one that surely rests it stays a refusal.
#[test]
fn a_leg_the_venue_no_longer_holds_stays_for_its_own_event() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    venue.delete_gone.insert("A2".into());
    let done = group.cancel(&mut venue);
    assert_eq!(texts(&done.removed), ["A1", "A3"]);
    assert!(done.gone && !done.outcome_unknown, "{done:?}");
    assert_eq!(group.legs().len(), 1, "kept: its own event ends it");

    for (other, gone, unknown) in [("unknown", false, true), ("refused", false, false)] {
        let mut group = three();
        let mut venue = Script::new("[]", "[]");
        venue.delete_gone.insert("A2".into());
        if other == "unknown" {
            venue.delete_unknown.insert("A3".into());
        } else {
            venue.delete_refused.insert("A3".into());
        }
        let done = group.cancel(&mut venue);
        assert_eq!((done.gone, done.outcome_unknown), (gone, unknown), "{other}: {done:?}");
        assert_eq!(group.legs().len(), 2, "{other}");
    }
}

#[test]
fn a_cancel_past_the_time_bound_leaves_the_rest_and_says_so() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    // `may_start` is asked before the second leg: no time is left from the first answer on
    venue.out_of_time_from = Some(1);
    let done = group.cancel(&mut venue);
    assert_eq!(texts(&done.removed), ["A1"]);
    assert!(done.refused.expect("two remain").to_string().contains("time bound"));
    assert_eq!(venue.log, ["delete A1"]);
}

// ---- a modify of the rate ---------------------------------------------------------------------------------------------

fn no_one_owns(_: &OrderVenueId) -> bool {
    false
}

#[test]
fn the_rate_moves_every_leg() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    let done = group.modify(Want { qty: None, rate: Some(1.12) }, &no_one_owns, &mut venue);
    assert_eq!(done, Modified { rate: Some(1.12), ..Modified::default() });
    assert_eq!(venue.log, ["edit A1 1.12", "edit A2 1.12", "edit A3 1.12"]);
    assert!(group.legs().iter().all(|l| l.rate == 1.12));
    assert_eq!(group.rate(), 1.12);
}

/// A leg that refuses puts back the ones that moved: the core's single price must stay true of every leg.
#[test]
fn a_refused_rate_puts_the_moved_legs_back() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    venue.edit_refused.insert("A3".into());
    let done = group.modify(Want { qty: None, rate: Some(1.12) }, &no_one_owns, &mut venue);
    assert_eq!((done.qty, done.rate), (None, None), "nothing holds as asked");
    let why = done.refused.expect("refused").to_string();
    assert!(
        why.contains("trade 103 was not moved")
            && why.contains("were put back, so no rate changed"),
        "{why}"
    );
    assert_eq!(
        venue.log,
        ["edit A1 1.12", "edit A2 1.12", "edit A3 1.12", "edit A1 1.1175", "edit A2 1.1175"]
    );
    assert!(group.legs().iter().all(|l| l.rate == RATE));
}

/// A leg that cannot be put back is named, and its own rate is remembered so the next modify moves only what is not there.
#[test]
fn a_leg_that_cannot_be_put_back_is_named_and_keeps_the_rate_it_really_has() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    venue.edit_refused.insert("A3".into());
    venue.edit_refused_again.insert("A1".into());
    let done = group.modify(Want { qty: None, rate: Some(1.12) }, &no_one_owns, &mut venue);
    let why = done.refused.expect("refused").to_string();
    assert!(
        why.contains("trade 103 was not moved")
            && why.contains("could NOT be put back")
            && why.contains("order A1 on trade 101 stays at 1.12"),
        "{why}"
    );
    assert_eq!(group.legs().iter().map(|l| l.rate).collect::<Vec<_>>(), [1.12, RATE, RATE]);
    // the next modify to that rate moves what is not at it and leaves A1 alone
    let mut again = Script::new("[]", "[]");
    let done = group.modify(Want { qty: None, rate: Some(1.12) }, &no_one_owns, &mut again);
    assert_eq!(done.rate, Some(1.12));
    assert_eq!(again.log, ["edit A2 1.12", "edit A3 1.12"]);
}

#[test]
fn a_rate_every_leg_is_at_writes_nothing_and_is_told_as_standing() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    let done = group.modify(Want { qty: None, rate: Some(RATE) }, &no_one_owns, &mut venue);
    assert_eq!(done.rate, Some(RATE));
    assert!(venue.log.is_empty());
}

// ---- a modify of the size ---------------------------------------------------------------------------------------------

#[test]
fn a_smaller_size_removes_whole_legs_from_the_end() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    let done = group.modify(Want { qty: Some(1000), rate: None }, &no_one_owns, &mut venue);
    assert_eq!(done.qty, Some(1000));
    assert_eq!(texts(&done.removed), ["A3", "A2"]);
    assert_eq!(done.refused, None);
    assert_eq!(venue.log, ["delete A3", "delete A2"]);
    assert_eq!(group.legs().len(), 1);
    assert_eq!(group.total(), 1000);
}

/// A size inside a trade is refused with the totals that can be asked for, and nothing is sent.
#[test]
fn a_size_that_is_not_a_sum_of_whole_trades_is_refused_with_the_totals_to_ask_for() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    let done = group.modify(Want { qty: Some(1500), rate: None }, &no_one_owns, &mut venue);
    let why = done.refused.expect("refused").to_string();
    assert!(
        why.contains("covers whole trades")
            && why.contains("101 (1000), 102 (1000), 103 (1000)")
            && why.contains("1000, 2000, 3000")
            && why.contains("ORA-20134"),
        "{why}"
    );
    assert!(venue.log.is_empty());
    assert_eq!((done.qty, done.rate), (None, None));
    assert_eq!(group.legs().len(), 3);
}

/// The totals count what already fired: after one leg fired, 3000 is still the order's size and 2000 leaves one resting.
#[test]
fn the_size_asked_for_is_the_orders_total_and_counts_what_fired() {
    let mut group = three();
    group.fold(&"A1".into(), fired("A1", "101", 1000));
    let mut venue = Script::new("[]", "[]");
    let done = group.modify(Want { qty: Some(2000), rate: None }, &no_one_owns, &mut venue);
    assert_eq!(done.qty, Some(2000));
    assert_eq!(texts(&done.removed), ["A3"]);
    assert_eq!(group.covered(), 1000);
    // a size that leaves nothing for the exit to cover is a cancel, not a modify
    let why = group
        .modify(Want { qty: Some(1000), rate: None }, &no_one_owns, &mut venue)
        .refused
        .expect("refused")
        .to_string();
    assert!(why.contains("leaves nothing") && why.contains("cancel the order instead"), "{why}");
}

/// A removal that stops halfway is told as what holds: the size the venue still backs, then the refusal.
#[test]
fn a_removal_that_stops_halfway_tells_what_holds() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    venue.delete_refused.insert("A2".into());
    let done = group.modify(Want { qty: Some(1000), rate: None }, &no_one_owns, &mut venue);
    assert_eq!(texts(&done.removed), ["A3"]);
    assert_eq!(done.qty, Some(2000), "A3 went, A2 will not");
    let why = done.refused.clone().expect("refused").to_string();
    assert!(
        why.contains("lowered only as far as 2000") && why.contains("order A2 on trade 102"),
        "{why}"
    );
    assert_eq!(
        names(&done.events(key(ORDER_CLIENT_ID), 7)),
        ["OrderModified", "OrderModifyRejected"]
    );
    assert!(!done.outcome_unknown, "a refused removal: that exit surely rests");
}

/// A removal SENT with no answer stops the size-lowering modify as OUTCOME UNKNOWN (decision 0303), never a refusal: the
/// shared answer with `order.outcome_unknown`, after what holds. The leg stays, so the venue's own delete of it is heard. A
/// leg the venue no longer holds stays too, for its own event, and the modify is refused in words that say so.
#[test]
fn a_removal_with_no_answer_makes_the_size_modify_unknown() {
    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    venue.delete_unknown.insert("A2".into());
    let done = group.modify(Want { qty: Some(1000), rate: None }, &no_one_owns, &mut venue);
    assert_eq!(texts(&done.removed), ["A3"]);
    assert!(done.outcome_unknown, "{done:?}");
    assert_eq!(group.legs().len(), 2, "A2 stays: it may still rest");
    let evs = done.events(key(ORDER_CLIENT_ID), 7);
    assert_eq!(names(&evs), ["OrderModified", "OrderModifyRejected"]);
    let unknown = vike_bridge_core::refusals::RefusalBridgeCoreOrder::ModifyOutcomeUnknown {
        words: String::new(),
    };
    assert!(
        matches!(&evs[1], Event::OrderModifyRejected(r)
            if r.error.map(|e| e.written().id) == Some(unknown.error_code().id)),
        "the shared OUTCOME UNKNOWN answer: {evs:?}"
    );

    let mut group = three();
    let mut venue = Script::new("[]", "[]");
    venue.delete_gone.insert("A3".into());
    let done = group.modify(Want { qty: Some(2000), rate: None }, &no_one_owns, &mut venue);
    assert!(!done.outcome_unknown && done.removed.is_empty(), "{done:?}");
    assert!(done.refused.expect("refused").to_string().contains("no longer held by the venue"));
    assert_eq!(group.legs().len(), 3, "A3 stays for its own event");
}

const BOOK: &str = r#"[
  {"trade_id":"101","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":46321.1},
  {"trade_id":"102","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":46321.2},
  {"trade_id":"103","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":46321.3},
  {"trade_id":"104","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":46321.4},
  {"trade_id":"105","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":46321.5}
]"#;

/// The group's own exits are on the venue: the book the modify reads shows them, and they are not free.
fn exits_of(group: &ExitGroup) -> String {
    let rows: Vec<String> = group
        .legs()
        .iter()
        .map(|l| {
            format!(
                r#"{{"order_id":"{}","trade_id":"{}","type":"S","buysell":"S","amount":{},"rate":{},"account_id":"7","offer_id":"1"}}"#,
                l.order_id, l.trade_id, l.units, l.rate
            )
        })
        .collect();
    format!("[{}]", rows.join(","))
}

#[test]
fn a_larger_size_adds_exits_on_the_next_free_trades() {
    let mut group = ExitGroup::new(
        ExitKind::Stop,
        false,
        "EUR/USD",
        vec![leg("A1", "101", 1000), leg("A2", "102", 1000)],
    );
    let mut venue = Script::new(BOOK, &exits_of(&group));
    // the group's own order ids are routed: they are not for taking over
    let ours = |oid: &OrderVenueId| matches!(oid.as_str(), "A1" | "A2");
    let done = group.modify(Want { qty: Some(4000), rate: None }, &ours, &mut venue);
    assert_eq!(done.qty, Some(4000));
    assert_eq!(texts(&done.added), ["P1", "P2"]);
    assert_eq!(done.refused, None);
    assert_eq!(venue.log, ["place 103 1000 1.1175", "place 104 1000 1.1175"]);
    assert_eq!(group.legs().len(), 4);
    assert_eq!(group.total(), 4000);
}

/// A new exit rests at the rate the group rests at now: price and size together move the legs first, then add at the new one.
#[test]
fn a_size_and_a_rate_together_add_the_new_exits_at_the_new_rate() {
    let mut group = ExitGroup::new(ExitKind::Stop, false, "EUR/USD", vec![leg("A1", "101", 1000)]);
    let mut venue = Script::new(BOOK, &exits_of(&group));
    let ours = |oid: &OrderVenueId| oid.as_str() == "A1";
    let done = group.modify(Want { qty: Some(2000), rate: Some(1.12) }, &ours, &mut venue);
    assert_eq!((done.qty, done.rate), (Some(2000), Some(1.12)));
    assert_eq!(venue.log, ["edit A1 1.12", "place 102 1000 1.12"]);
}

/// More than the open trades hold is refused, and nothing is sent: a stop never covers more than the position.
#[test]
fn a_size_past_the_position_is_refused_and_sends_nothing() {
    let mut group = ExitGroup::new(
        ExitKind::Stop,
        false,
        "EUR/USD",
        vec![leg("A1", "101", 1000), leg("A2", "102", 1000), leg("A3", "103", 1000)],
    );
    let mut venue = Script::new(BOOK, &exits_of(&group));
    let ours = |oid: &OrderVenueId| matches!(oid.as_str(), "A1" | "A2" | "A3");
    // the book holds five trades, two free: 3000 + 3000 asks for three more
    let done = group.modify(Want { qty: Some(6000), rate: None }, &ours, &mut venue);
    let why = done.refused.expect("refused").to_string();
    assert!(why.contains("WHOLE trades") || why.contains("only 2000 more units"), "{why}");
    assert!(venue.log.is_empty(), "{:?}", venue.log);
    assert_eq!(group.legs().len(), 3);
}

/// A new exit that fails removes the ones this modify added: the size stays what it was.
#[test]
fn a_larger_size_that_fails_part_way_removes_what_it_added() {
    let mut group = ExitGroup::new(ExitKind::Stop, false, "EUR/USD", vec![leg("A1", "101", 1000)]);
    let mut venue = Script::new(BOOK, &exits_of(&group));
    venue.placements.push_back(Ok(crate::exit_script::accepted("N1", RATE)));
    venue.placements.push_back(Err(FxcmError::Native { code: -6, message: "ORA-20114".into() }));
    let ours = |oid: &OrderVenueId| oid.as_str() == "A1";
    let done = group.modify(Want { qty: Some(3000), rate: None }, &ours, &mut venue);
    let why = done.refused.expect("refused").to_string();
    assert!(why.contains("ORA-20114") && why.contains("removed again"), "{why}");
    assert_eq!((done.qty, done.added.len()), (None, 0));
    assert_eq!(group.legs().len(), 1);
    assert_eq!(venue.log.last().map(String::as_str), Some("delete N1"));
}

/// An exit the venue holds at the group's rate that this process did not place is taken over by a larger size too.
#[test]
fn a_larger_size_takes_over_an_exit_that_rests_on_the_next_trade() {
    let mut group = ExitGroup::new(ExitKind::Stop, false, "EUR/USD", vec![leg("A1", "101", 1000)]);
    let rows = format!(
        "{},{}",
        exits_of(&group).trim_matches(|c| c == '[' || c == ']'),
        r#"{"order_id":"Z9","trade_id":"102","type":"S","buysell":"S","amount":1000,"rate":1.1175,"account_id":"7","offer_id":"1"}"#
    );
    let mut venue = Script::new(BOOK, &format!("[{rows}]"));
    let ours = |oid: &OrderVenueId| oid.as_str() == "A1";
    let done = group.modify(Want { qty: Some(2000), rate: None }, &ours, &mut venue);
    assert_eq!(done.qty, Some(2000));
    assert_eq!(texts(&done.added), ["Z9"]);
    assert!(venue.log.is_empty(), "taken over, nothing written: {:?}", venue.log);
}

// ---- what the core is told ------------------------------------------------------------------------------------------

#[test]
fn a_modify_is_told_as_modified_and_or_rejected() {
    let no = RefusalFxcmOrder::ExitModifyNamesNeither;
    let both =
        Modified { qty: Some(2000), rate: None, refused: Some(no.clone()), ..Modified::default() };
    assert_eq!(
        names(&both.events(key(ORDER_CLIENT_ID), 1)),
        ["OrderModified", "OrderModifyRejected"]
    );
    let only_refused = Modified { refused: Some(no.clone()), ..Modified::default() };
    let evs = only_refused.events(key(ORDER_CLIENT_ID), 1);
    assert_eq!(names(&evs), ["OrderModifyRejected"]);
    assert!(matches!(&evs[0], Event::OrderModifyRejected(r)
        if r.error == no.checked_error().map(vike_errors::NestedError::new)));
    let applied = Modified { qty: Some(2000), rate: Some(1.12), ..Modified::default() };
    let evs = applied.events(key(ORDER_CLIENT_ID), 1);
    assert_eq!(names(&evs), ["OrderModified"]);
    match &evs[0] {
        Event::OrderModified(m) => {
            assert_eq!(
                (m.new_qty, m.new_price, m.order_client_id),
                (Some(2000.0), Some(1.12), key(ORDER_CLIENT_ID))
            );
        }
        other => panic!("{other:?}"),
    }
}

// ---- an exit a previous process placed, rebuilt from the venue's listing (a gatewayhub restart) -------------------------

fn open_trade(id: &str, instrument: &str, buy: bool) -> crate::execution::close::OpenTrade {
    crate::execution::close::OpenTrade {
        trade_id: id.into(),
        instrument: instrument.into(),
        buy,
        units: 1000,
        open_time: 46_321.5,
    }
}

fn open_exit(order: &str, trade: &str, kind: ExitKind, rate: f64) -> OpenExit {
    OpenExit {
        order_id: order.into(),
        trade_id: trade.into(),
        kind,
        units: 1000,
        rate: Some(rate),
        account_id: "7".into(),
        offer_id: "1".into(),
    }
}

/// The exit's row gives the leg (its trade, size, rate and the ids a cancel needs), its trade the instrument and the side
/// (a SELL stop covers a long trade); a row that is not listed, whose trade is not listed, or that carries no rate or no
/// ids (a shim older than the takeover) rebuilds nothing.
#[test]
fn a_restored_exit_is_read_from_its_row_and_its_trade() {
    let trades = [open_trade("101", "EUR/USD", true)];
    let open = [open_exit("A1", "101", ExitKind::Stop, RATE)];
    let none = |_: &OrderVenueId| false;
    let group = ExitGroup::restored(&"A1".into(), &trades, &open, &none).expect("rebuilt");
    assert_eq!((group.kind(), group.buy(), group.instrument()), (ExitKind::Stop, false, "EUR/USD"));
    assert_eq!(group.legs(), [ExitLeg { taken_over: true, ..leg("A1", "101", 1000) }]);
    assert!(!group.unknown_legs());

    assert!(ExitGroup::restored(&"A9".into(), &trades, &open, &none).is_none(), "not listed");
    assert!(
        ExitGroup::restored(&"A1".into(), &[], &open, &none).is_none(),
        "its trade is not listed"
    );
    for older in [
        OpenExit { rate: None, ..open[0].clone() },
        OpenExit { account_id: String::new(), ..open[0].clone() },
        OpenExit { offer_id: String::new(), ..open[0].clone() },
    ] {
        assert!(ExitGroup::restored(&"A1".into(), &trades, &[older], &none).is_none());
    }
}

/// **Its other legs cannot be told from anyone's exit**, so the group has UNKNOWN legs exactly while an exit of its kind,
/// side and rate rests on its instrument that no order of this process names; another rate, kind, side or instrument, or
/// an exit some order names, is not one of them.
#[test]
fn a_restored_exit_has_unknown_legs_only_beside_an_unnamed_exit_like_it() {
    let trades = [
        open_trade("101", "EUR/USD", true),
        open_trade("102", "EUR/USD", true),
        open_trade("103", "EUR/USD", false),
        open_trade("104", "GBP/USD", true),
    ];
    let mine = open_exit("A1", "101", ExitKind::Stop, RATE);
    let unknown = |beside: OpenExit, claimed: &dyn Fn(&OrderVenueId) -> bool| {
        ExitGroup::restored(&"A1".into(), &trades, &[mine.clone(), beside], &claimed)
            .expect("rebuilt")
            .unknown_legs()
    };
    let none = |_: &OrderVenueId| false;
    assert!(unknown(open_exit("A2", "102", ExitKind::Stop, RATE), &none), "a leg like it");
    assert!(
        !unknown(open_exit("A2", "102", ExitKind::Stop, RATE), &|o: &OrderVenueId| o.as_str()
            == "A2"),
        "named"
    );
    assert!(!unknown(open_exit("A2", "102", ExitKind::Stop, 1.1180), &none), "another rate");
    assert!(!unknown(open_exit("A2", "102", ExitKind::Limit, RATE), &none), "another kind");
    assert!(!unknown(open_exit("A2", "103", ExitKind::Stop, RATE), &none), "a short trade's");
    assert!(!unknown(open_exit("A2", "104", ExitKind::Stop, RATE), &none), "another pair's");
}

/// A group with unknown legs never tells a fill as the order's last (the core would end the order for one leg of
/// several), refuses a modify (it would move this leg alone) and follows a split without telling a size it does not know.
#[test]
fn a_restored_exit_with_unknown_legs_tells_its_fill_as_partial_and_no_size() {
    let trades = [open_trade("101", "EUR/USD", true), open_trade("102", "EUR/USD", true)];
    let open = [
        open_exit("A1", "101", ExitKind::Stop, RATE),
        open_exit("A2", "102", ExitKind::Stop, RATE),
    ];
    let none = |_: &OrderVenueId| false;
    let mut group = ExitGroup::restored(&"A1".into(), &trades, &open, &none).expect("rebuilt");
    assert!(group.unknown_legs());

    let mut venue = Script::new(BOOK, "[]");
    let done = group.modify(Want { qty: None, rate: Some(1.1180) }, &none, &mut venue);
    assert!(
        matches!(&done.refused, Some(RefusalFxcmOrder::ExitTakenOverModify { instrument, .. }) if instrument == "EUR/USD"),
        "{done:?}"
    );
    assert!(done.refused.as_ref().is_some_and(|w| w.to_string().contains("one leg of several")));
    assert_eq!((done.qty, done.rate), (None, None));
    assert!(venue.log.is_empty(), "nothing sent: {:?}", venue.log);

    assert!(!group.follow_split("101", "201", 400), "a cut of an unknown total is not told");
    assert_eq!((group.legs()[0].trade_id.as_str(), group.legs()[0].units), ("201", 600));

    let (evs, ended) = group.fold(&"A1".into(), fired("A1", "201", 600));
    assert_eq!(names(&evs), ["Fill", "OrderPartiallyFilled"]);
    assert!(!ended, "the order lives on until the core cancels it");

    // the control: the same exit alone is the whole order
    let mut alone = ExitGroup::restored(&"A1".into(), &trades, &open[..1], &none).expect("rebuilt");
    let (evs, ended) = alone.fold(&"A1".into(), fired("A1", "101", 1000));
    assert_eq!(names(&evs), ["Fill", "OrderFilled"]);
    assert!(ended);
}
