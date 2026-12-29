//! (3) A core-held stop whose close failed is re-armed, at most `MAX_STOP_REARMS` times.

use super::*;

/// How many notes `c` said that a fired stop GAVE UP, for either reason.
fn gave_up(c: &Core) -> usize {
    says(c, NoteCoreHeldStopId::GaveUpSameRefusal) + says(c, NoteCoreHeldStopId::GaveUpMaxRearms)
}

/// End the close the last fire sent the way the venue would have (`status`), with `filled` of it done.
fn end_last_close(c: &mut Core, status: OrderStatus, filled: f64) {
    let order_client_id =
        c.hot.engine.client.submissions.last().expect("a close was sent").order_client_id;
    let mo = c.engine_mut(0).registry.get_mut(&order_client_id).expect("registered");
    mo.status = status;
    mo.filled_qty = filled;
}

// ── (3) a stop whose close FAILED is RE-ARMED ─────────────────────────────────────────────────────

/// The close is still working: the sweep waits. It is REFUSED: the stop is armed again at its own trigger for what
/// is left (capped to the position), carrying a count, said once, and the next crossing fires again.
#[test]
fn a_refused_close_re_arms_the_stop_and_the_next_crossing_fires_it_again() {
    let mut c = core(2.0);
    let first = arm(&mut c, 5.0, 95.0, 0);
    tick(&mut c, 94.0, 1);
    assert_eq!((sent(&c), armed(&c)), (1, 0), "fired, and spent");

    c.sweep_core_held_stops(15_000);
    assert_eq!(armed(&c), 0, "the close is still live: no verdict yet");
    assert_eq!(c.cold.fired_stops.len(), 1);

    end_last_close(&mut c, OrderStatus::Rejected, 0.0);
    c.sweep_core_held_stops(30_000);

    assert!(c.cold.fired_stops.is_empty());
    assert_eq!(armed(&c), 1, "armed again");
    let view = &c.core_held_stop_views()[0];
    let arm_id = vike_order_sessions::test_support::name(view.arm_id);
    assert_ne!(arm_id.as_str(), first, "a new arm id");
    assert_eq!((view.qty, view.trigger_price, view.rearms, view.held), (2.0, 95.0, 1, false));
    assert!(
        c.arm_route(arm_id.as_str()).expect("armed").covered
            && c.rare & RARE_TICK_CONDITIONALS != 0
    );
    assert_eq!(says(&c, NoteCoreHeldStopId::Rearmed), 1, "{:?}", c.hot.recent);
    let rearmed = crate::runtime::test_support::said_note(&c, NoteCoreHeldStopId::Rearmed.word());
    use crate::runtime::test_support::{text_at, uint_at};
    // `Rearmed`'s fields: arm 0, new_arm 1, close 2, open 3, qty 4, trigger 5, n 6, max 7
    assert!(
        rearmed
            .iter()
            .any(|n| text_at(n, 0).as_deref() == Some(first.as_str()) && uint_at(n, 6) == Some(1)),
        "{:?}",
        c.hot.recent
    );

    tick(&mut c, 94.0, 31);
    assert_eq!(sent(&c), 2, "the re-armed stop fires again");
}

/// A close that FILLED IN PART (the rest cancelled): the stop comes back for what is left, not for what it was
/// armed with.
#[test]
fn a_part_filled_close_re_arms_for_what_is_left() {
    let mut c = core(4.0);
    arm(&mut c, 10.0, 95.0, 0);
    tick(&mut c, 94.0, 1);
    assert_eq!(c.hot.engine.client.submissions[0].qty, 4.0);

    set_position(&mut c, 0, 1.0); // 3 of 4 filled
    end_last_close(&mut c, OrderStatus::Canceled, 3.0);
    c.sweep_core_held_stops(15_000);

    let view = &c.core_held_stop_views()[0];
    assert_eq!((view.qty, view.trigger_price, view.rearms), (1.0, 95.0, 1), "{view:?}");
}

/// A close that took the whole position re-arms nothing; neither does one whose position something else closed.
#[test]
fn a_filled_close_re_arms_nothing() {
    let mut c = core(2.0);
    arm(&mut c, 2.0, 95.0, 0);
    tick(&mut c, 94.0, 1);
    set_position(&mut c, 0, 0.0);
    end_last_close(&mut c, OrderStatus::Filled, 2.0);

    c.sweep_core_held_stops(15_000);

    assert_eq!(armed(&c), 0);
    assert!(c.cold.fired_stops.is_empty(), "judged and forgotten");
    assert_eq!(says(&c, NoteCoreHeldStopId::Rearmed) + gave_up(&c), 0, "{:?}", c.hot.recent);
}

/// A venue that keeps refusing the close is asked `MAX_STOP_REARMS` more times and then the node says the
/// position is unprotected and stops: no endless loop of refused orders.
#[test]
fn re_arming_gives_up_after_the_cap_and_says_the_position_is_unprotected() {
    let mut c = core(2.0);
    arm(&mut c, 2.0, 95.0, 0);
    let mut at = 0;
    for _ in 0..=MAX_STOP_REARMS {
        tick(&mut c, 94.0, at);
        end_last_close(&mut c, OrderStatus::Rejected, 0.0);
        at += 15_000;
        c.sweep_core_held_stops(at);
    }

    assert_eq!(sent(&c), usize::from(MAX_STOP_REARMS) + 1, "the original fire and each re-arm's");
    assert_eq!(armed(&c), 0, "and no more");
    assert!(c.cold.fired_stops.is_empty());
    let rearmed = says(&c, NoteCoreHeldStopId::Rearmed);
    assert_eq!(rearmed, usize::from(MAX_STOP_REARMS), "{:?}", c.hot.recent);
    assert_eq!(gave_up(&c), 1, "{:?}", c.hot.recent);
    // the cap's verdict: its position UNPROTECTED (`GaveUpMaxRearms`, `max` its param number 2)
    let capped =
        crate::runtime::test_support::said_note(&c, NoteCoreHeldStopId::GaveUpMaxRearms.word());
    assert_eq!(capped.len(), 1, "{:?}", c.hot.recent);
    let max = u64::from(MAX_STOP_REARMS);
    assert_eq!(crate::runtime::test_support::uint_at(&capped[0], 2), Some(max));
}

/// The venue refuses the close the last fire sent, untyped (no error, and an event carries no words), through the real
/// fold (`dispatch`), as a venue frame does.
fn venue_refuses_last_close(c: &mut Core, ts: i64) {
    refuse_last_close(c, None, ts);
}

/// [`venue_refuses_last_close`] typed: `error`, as a typed producer and the lease's relay send it.
fn venue_refuses_last_close_with(c: &mut Core, error: vike_errors::ErrorCode, ts: i64) {
    refuse_last_close(c, Some(error), ts);
}

/// A venue's coded refusal: catalog id `id`, the venue's code (a number, left out of the shape) and its `words`.
fn venue_coded(id: u64, words: &str) -> vike_errors::ErrorCode {
    use vike_errors::{ErrorCode, ErrorId, ParamValue};
    ErrorCode::new(ErrorId(id), &[ParamValue::Int(-6), ParamValue::text(words)])
        .expect("two params")
}

fn refuse_last_close(c: &mut Core, error: Option<vike_errors::ErrorCode>, ts: i64) {
    use vike_model::events::{Event, OrderRejected, OrderSubmitted};
    let order_client_id =
        c.hot.engine.client.submissions.last().expect("a close was sent").order_client_id;
    // Initialized -> Submitted first, as the venue lane does: a terminal finding the order Initialized is deferred.
    c.dispatch(Ingest::Event(Event::OrderSubmitted(OrderSubmitted {
        order_client_id,
        timestamp: ts,
    })));
    c.dispatch(Ingest::Event(Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id,
        timestamp: ts,
        error: error.map(vike_errors::NestedError::new),
    })));
    let status = c.hot.engine.registry.values().last().map(|o| o.status);
    assert_eq!(status, Some(OrderStatus::Rejected), "the refusal folded");
}

/// FXCM's answer on the live demo of 2026-11-16, its quoted prices differing at each try as the market moved.
fn ora_20115(market: &str) -> String {
    format!(
        "FXCM native error -6: Description=19915;DAS 19915: ZDas Exception ORA-20115: Stop/Limit price did not pass \
         validation {market} vs 1.10004"
    )
}

/// **A DETERMINISTIC refusal is re-armed ONCE, not `MAX_STOP_REARMS` times** (the live FXCM demo of 2026-11-16: a stop-limit's
/// close was refused ORA-20115 four times in a row, the stop re-armed three times against the same answer, then gave up).
/// The first refusal re-arms (it may be passing); the re-armed stop's close refused the SAME way (two untyped refusals:
/// no error, and an event carries no words) gives up at once, its note naming no words. The refusals reach the sweep
/// through the real fold.
#[test]
fn a_close_refused_the_same_way_twice_gives_up_after_one_re_arm() {
    let mut c = core(2.0);
    arm(&mut c, 2.0, 95.0, 0);
    tick(&mut c, 94.0, 1);
    venue_refuses_last_close(&mut c, 2);
    c.sweep_core_held_stops(15_000);
    assert_eq!(
        (armed(&c), says(&c, NoteCoreHeldStopId::Rearmed)),
        (1, 1),
        "the first refusal re-arms: {:?}",
        c.hot.recent
    );

    tick(&mut c, 94.0, 15_001);
    venue_refuses_last_close(&mut c, 15_002);
    c.sweep_core_held_stops(30_000);
    assert_eq!(sent(&c), 2, "the original fire and ONE re-arm's");
    assert_eq!(armed(&c), 0, "and no more");
    assert_eq!(says(&c, NoteCoreHeldStopId::Rearmed), 1, "{:?}", c.hot.recent);
    // refused the same way as the close before it, so a re-arm would be refused again: UNPROTECTED
    let same = says(&c, NoteCoreHeldStopId::GaveUpSameRefusal);
    assert_eq!((same, gave_up(&c)), (1, 1), "{:?}", c.hot.recent);
    assert!(c.cold.stop_refusals.is_empty() && c.cold.fired_stops.is_empty());
}

/// **A typed refusal is compared by its error, its numbers aside** (SPEC_NO_TEXT §5.2): the same id with the same words
/// but for the quoted prices gives up after one re-arm; another id re-arms again. Compared by their words alone, every
/// typed refusal (no words) read as the same answer. The note names no words of a typed one: its row's `error` is
/// rendered on a screen (the core links no catalog).
#[test]
fn a_typed_refusal_is_compared_by_its_error() {
    let mut c = core(2.0);
    arm(&mut c, 2.0, 95.0, 0);
    tick(&mut c, 94.0, 1);
    venue_refuses_last_close_with(&mut c, venue_coded(7, &ora_20115("1.10066(1.1004)")), 2);
    c.sweep_core_held_stops(15_000);
    tick(&mut c, 94.0, 15_001);
    venue_refuses_last_close_with(&mut c, venue_coded(7, &ora_20115("1.10071(1.10046)")), 15_002);
    c.sweep_core_held_stops(30_000);
    let rearmed = says(&c, NoteCoreHeldStopId::Rearmed);
    assert_eq!((armed(&c), rearmed, gave_up(&c)), (0, 1, 1), "{:?}", c.hot.recent);
    assert_eq!(says(&c, NoteCoreHeldStopId::GaveUpSameRefusal), 1, "{:?}", c.hot.recent);

    let mut c = core(2.0);
    arm(&mut c, 2.0, 95.0, 0);
    tick(&mut c, 94.0, 1);
    venue_refuses_last_close_with(&mut c, venue_coded(7, "no price"), 2);
    c.sweep_core_held_stops(15_000);
    tick(&mut c, 94.0, 15_001);
    venue_refuses_last_close_with(&mut c, venue_coded(8, "no price"), 15_002);
    c.sweep_core_held_stops(30_000);
    let rearmed = says(&c, NoteCoreHeldStopId::Rearmed);
    assert_eq!((armed(&c), rearmed, gave_up(&c)), (1, 2, 0), "{:?}", c.hot.recent);
}

/// The control: a re-armed stop whose close is refused DIFFERENTLY (the same id, other words in its error) is re-armed
/// again (the cap still bounds it).
#[test]
fn a_close_refused_differently_after_a_re_arm_is_re_armed_again() {
    let mut c = core(2.0);
    arm(&mut c, 2.0, 95.0, 0);
    tick(&mut c, 94.0, 1);
    venue_refuses_last_close_with(&mut c, venue_coded(7, "the venue is busy, try again"), 2);
    c.sweep_core_held_stops(15_000);
    tick(&mut c, 94.0, 15_001);
    venue_refuses_last_close_with(&mut c, venue_coded(7, &ora_20115("1.10066(1.1004)")), 15_002);
    c.sweep_core_held_stops(30_000);
    let rearmed = says(&c, NoteCoreHeldStopId::Rearmed);
    assert_eq!((armed(&c), rearmed, gave_up(&c)), (1, 2, 0), "{:?}", c.hot.recent);
}

/// The venue ends the close the last fire sent `OrderCanceled` for a cause it names but this build does not map, after
/// `filled` of it closed (through the real fold, as a venue frame does), leaving the position at `left`.
fn venue_cancels_last_close_after(c: &mut Core, filled: f64, left: f64, ts: i64) {
    use vike_model::events::{CancelCause, Event, OrderAccepted, OrderCanceled, OrderSubmitted};
    let order_client_id =
        c.hot.engine.client.submissions.last().expect("a close was sent").order_client_id;
    c.dispatch(Ingest::Event(Event::OrderSubmitted(OrderSubmitted {
        order_client_id,
        timestamp: ts,
    })));
    // A cancel ends an order the venue accepted (`Submitted -> Canceled` is not a lifecycle edge).
    c.dispatch(Ingest::Event(Event::OrderAccepted(OrderAccepted {
        order_client_id,
        venue_order_id: Some(
            format!("v-{}", vike_order_sessions::test_support::name(order_client_id)).into(),
        ),
        timestamp: ts,
    })));
    c.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id,
        timestamp: ts,
        error: None,
        cause: CancelCause::VenueUnknown,
        filled_qty: None,
    })));
    let order = c.engine_mut(0).registry.get_mut(&order_client_id).expect("registered");
    assert_eq!(order.status, OrderStatus::Canceled, "the cancel folded");
    order.filled_qty = filled;
    set_position(c, 0, left);
}

/// **A close that REDUCED the position re-arms whatever its words** (the review of batch 1d, finding 3). An FXCM close over
/// six trades of 1 closes two per command before its time bound and ends cancelled "the time bound ... before trade # and
/// # more": the same end each time (here the same cause, with no words: an event carries none), but progress. Comparing
/// the ends alone gave up after the second and left 2 unprotected; only closes that filled NOTHING are compared, so it
/// re-arms until the position is gone.
#[test]
fn a_close_that_reduced_the_position_re_arms_whatever_its_words() {
    let mut c = core(6.0);
    arm(&mut c, 6.0, 95.0, 0);
    tick(&mut c, 94.0, 1);
    venue_cancels_last_close_after(&mut c, 2.0, 4.0, 2);
    c.sweep_core_held_stops(15_000);
    tick(&mut c, 94.0, 15_001);
    venue_cancels_last_close_after(&mut c, 2.0, 2.0, 15_002);
    c.sweep_core_held_stops(30_000);
    assert_eq!(
        (armed(&c), says(&c, NoteCoreHeldStopId::Rearmed), gave_up(&c)),
        (1, 2, 0),
        "progress re-arms: {:?}",
        c.hot.recent
    );
    assert!(c.cold.stop_refusals.is_empty(), "a close that filled is not remembered as a refusal");
}

/// The shape two refusals are compared by: every number is `#`, the words stay.
#[test]
fn a_refusal_is_compared_with_its_numbers_taken_out() {
    use crate::runtime::cold::core_held::refusal_shape;
    assert_eq!(
        refusal_shape(&ora_20115("1.10066(1.1004)")),
        "FXCM native error -#: Description=#;DAS #: ZDas Exception ORA-#: Stop/Limit price did not pass validation \
         #(#) vs #"
    );
    assert_eq!(refusal_shape(&ora_20115("1.10066(1.1004)")), refusal_shape(&ora_20115("1.2(3)")));
    assert_ne!(refusal_shape("no position"), refusal_shape("no price"));
}

/// A list's text items are part of a refusal's shape, their numbers taken out, as a text param's are: two refusals
/// that differ only in a list do not coalesce.
#[test]
fn a_lists_text_items_are_part_of_a_refusals_shape() {
    use crate::runtime::cold::core_held::RefusalShape;
    use vike_errors::{ErrorCode, ErrorId, ParamValue};
    let shape = |items: &[&str]| {
        let items: Vec<ParamValue> = items.iter().map(|item| ParamValue::text(item)).collect();
        let list = ParamValue::list(&items, false).expect("a list");
        RefusalShape::of_end(Some(ErrorCode::of(ErrorId(1), [list])), None)
    };
    assert_eq!(shape(&["no price 1.5"]), shape(&["no price 2.25"]), "its numbers taken out");
    assert_ne!(shape(&["no price"]), shape(&["no position"]), "its words kept");
}

/// The operator emptied the book (mass-cancel): a stop that fired just before is not re-armed behind it.
#[test]
fn a_mass_cancel_takes_a_fired_stop_out_of_the_re_arm_watch() {
    let mut c = core(2.0);
    arm(&mut c, 2.0, 95.0, 0);
    tick(&mut c, 94.0, 1);
    assert_eq!(c.cold.fired_stops.len(), 1);

    c.apply_intent(OrderIntent::MassCancel { venue: None, symbol: None, account: None }, 2);
    assert!(c.cold.fired_stops.is_empty(), "forgotten with the book");

    end_last_close(&mut c, OrderStatus::Canceled, 0.0);
    c.sweep_core_held_stops(15_000);
    assert_eq!(armed(&c), 0, "nothing came back");
}

// ── the watch of fired stops is a RING (`CoreCold::fired_stops`) ──────────────────────────────────

/// `core_held.rs`'s `FIRED_STOPS_MAX` (private to it): the most fired stops the watch holds.
const WATCH_MAX: usize = 64;

/// The arm ids of the watched fired stops, in the watch's own order.
fn watched(c: &Core) -> Vec<String> {
    c.cold.fired_stops.iter().map(|fs| c.name_of_key(fs.arm).as_str().to_string()).collect()
}

/// The price comes back over the trigger, the operator arms a stop of 1 and the price falls through it: its arm id.
fn fire_one(c: &mut Core, at: i64) -> String {
    tick(c, 96.0, at);
    let id = arm(c, 1.0, 95.0, at + 1);
    tick(c, 94.0, at + 2);
    assert_eq!(armed(c), 0, "premise: the stop fired");
    id
}

/// The watch as the plain `Vec` it used to be, under the law it kept: at the bound the oldest is shifted out.
fn model_takes(model: &mut Vec<String>, id: String) {
    if model.len() >= WATCH_MAX {
        model.remove(0);
    }
    model.push(id);
}

/// A core whose watch took `fires` fired stops, each closing 1 of a position that covers them all, and the `Vec`
/// model of the watch; the two are compared after every fire.
fn watching(fires: usize) -> (Core, Vec<String>) {
    let mut c = core(1_000.0);
    let mut model = Vec::new();
    for i in 0..fires {
        let id = fire_one(&mut c, i as i64 * 10);
        model_takes(&mut model, id);
        assert_eq!(watched(&c), model, "after fire {i}");
    }
    let all_sent = c.cold.fired_stops.iter().all(|fs| !fs.closes.is_empty());
    assert!(all_sent, "premise: every watched stop sent its close");
    (c, model)
}

/// End, unfilled, the close of every watched stop whose place in the watch `ended` picks, as the venue would.
fn end_closes(c: &mut Core, ended: impl Fn(usize) -> bool) {
    let closes: Vec<vike_execution::OrderCoreId> = c
        .cold
        .fired_stops
        .iter()
        .enumerate()
        .filter(|(place, _)| ended(*place))
        .flat_map(|(_, fs)| fs.closes.clone())
        .collect();
    for close in closes {
        let key = c.key_of_leg(close);
        c.engine_mut(0).registry.get_mut(&key).expect("registered").status = OrderStatus::Canceled;
    }
}

/// **Past its bound the watch holds the newest `FIRED_STOPS_MAX` fired stops in the order they fired**: each fire
/// past the bound drops the oldest and no other, exactly as the `Vec` it used to be did (`watching` compares the two
/// after every fire).
#[test]
fn the_watch_keeps_the_newest_fired_stops_in_the_order_they_fired() {
    let (c, model) = watching(WATCH_MAX + 9);
    assert_eq!(c.cold.fired_stops.len(), WATCH_MAX, "bounded");
    assert_eq!(watched(&c), model);
    assert!(c.rare & crate::runtime::core_thread::RARE_FIRED_STOPS != 0, "the watch keeps its bit");
}

/// **A cancel naming a watched stop in the MIDDLE takes that one out and leaves the others in their order**, on a
/// watch that has already dropped its oldest (so the ring is wrapped); the fires after it fill the freed place before
/// an oldest leaves again.
#[test]
fn a_cancel_of_a_watched_stop_in_the_middle_leaves_the_others_in_order() {
    let (mut c, mut model) = watching(WATCH_MAX + 9);
    let place = WATCH_MAX / 2;
    let key = c.cold.fired_stops.get(place).expect("watched").arm;

    c.apply_intent(OrderIntent::Cancel(key), 1_000);

    model.remove(place);
    assert_eq!(watched(&c), model, "the others keep their order");
    assert_eq!(says(&c, NoteCoreHeldStopId::Withdrawn), 1, "{:?}", c.hot.recent);
    for i in 0..3 {
        let id = fire_one(&mut c, 2_000 + i * 10);
        model_takes(&mut model, id);
        assert_eq!(watched(&c), model, "fire {i} after the cancel");
    }
}

/// **The sweep judges the watch in its order and empties it**: on a flat book it forgets every stop whose close
/// ended and keeps the ones whose close is still live, in the order they fired; once those end too the watch is
/// empty and its bit is clear.
#[test]
fn the_sweep_keeps_the_live_closes_in_order_and_then_empties_the_watch() {
    let (mut c, model) = watching(WATCH_MAX + 9);
    set_position(&mut c, 0, 0.0);
    end_closes(&mut c, |place| place % 2 == 1);

    c.sweep_core_held_stops(15_000);

    let live: Vec<String> = model.iter().step_by(2).cloned().collect();
    assert_eq!(watched(&c), live, "the stops whose close is live, in their order");
    assert_eq!(armed(&c), 0, "a flat book re-arms nothing");

    end_closes(&mut c, |_| true);
    c.sweep_core_held_stops(30_000);

    assert!(c.cold.fired_stops.is_empty(), "every close judged: the watch is empty");
    assert_eq!(c.rare & crate::runtime::core_thread::RARE_FIRED_STOPS, 0, "and its bit clear");
}
