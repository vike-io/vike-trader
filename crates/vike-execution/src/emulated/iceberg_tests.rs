use super::*;
use crate::emulated::emulated_tests::{
    child_limits, ended_words, event_of, fill_of, id,
    saved_stops_are_numbers_and_their_names_still_read,
};
use vike_model::strategy::OrderBrokerMock;
use vike_model::{ContractValue, OrderStrategyId};

const PX: f64 = 100.0;

fn bar(ts: i64, low: f64) -> Bar {
    Bar {
        timestamp: ts,
        open: PX,
        high: PX,
        low,
        close: PX,
        volume: 1.0,
        symbol: Some("BTCUSDT".into()),
    }
}

fn config(total: f64, visible: f64) -> OrderEmulationIcebergConfig {
    OrderEmulationIcebergConfig { side: 1, total, visible, price: 99.0 }
}

fn ice(total: f64, visible: f64) -> OrderEmulationIceberg {
    OrderEmulationIceberg::new(config(total, visible))
}

/// The grid the engine's gate would hold the mounted symbol to (`OrderBroker::instrument_grid`).
fn grid(tick: Option<f64>, min_qty: Option<f64>, min_notional: Option<f64>) -> OrderBrokerMock {
    let grid = vike_model::Grid { tick_size: tick, lot_size: None, min_notional, min_qty };
    OrderBrokerMock { grid: Some(grid), ..OrderBrokerMock::default() }
}

/// The slice the broker placed last (the mock's last id).
fn last(b: &OrderBrokerMock) -> OrderStrategyId {
    b.ids.last().expect("a slice placed")
}

/// An event of the slice `child`, as the engine stamps it.
fn hear(
    x: &mut OrderEmulationIceberg,
    b: &mut OrderBrokerMock,
    child: OrderStrategyId,
    kind: OrderEventKind,
) {
    x.on_order_event(b, &event_of(child, kind));
}

/// A fill of the slice the broker placed last, as the broker reports it: the position moves first, then `on_fill`.
fn fill(x: &mut OrderEmulationIceberg, b: &mut OrderBrokerMock, size: f64) {
    let child = last(b);
    fill_child(x, b, child, size);
}

/// A fill of the slice `child`: the position moves first, then `on_fill`.
fn fill_child(
    x: &mut OrderEmulationIceberg,
    b: &mut OrderBrokerMock,
    child: OrderStrategyId,
    size: f64,
) {
    b.pos += size;
    x.on_fill(b, &fill_of(Some(child), size));
}

fn sizes(b: &OrderBrokerMock) -> Vec<f64> {
    child_limits(b).iter().map(|(_, _, q, _)| *q).collect()
}

#[test]
fn slices_rest_one_at_a_time_and_refill_on_the_next_market_hook_never_inside_the_fill() {
    let (mut x, mut b) = (ice(3.0, 1.0), OrderBrokerMock::default());
    x.on_bar(&mut b, &bar(0, PX));
    x.on_bar(&mut b, &bar(1, PX));
    assert_eq!(child_limits(&b), vec![(LABEL.to_string(), 1, 1.0, 99.0)], "one child at a time");
    fill(&mut x, &mut b, 1.0);
    assert_eq!(
        child_limits(&b).len(),
        1,
        "no refill inside on_fill: a slice goes out on a market hook"
    );
    hear(&mut x, &mut b, id(1), OrderEventKind::Filled);
    x.on_bar(&mut b, &bar(2, PX));
    assert_eq!(sizes(&b), vec![1.0, 1.0]);
    fill(&mut x, &mut b, 1.0);
    x.on_bar(&mut b, &bar(3, PX));
    fill(&mut x, &mut b, 1.0);
    x.on_bar(&mut b, &bar(4, PX));
    x.on_bar(&mut b, &bar(5, PX));
    assert_eq!(sizes(&b), vec![1.0, 1.0, 1.0], "done at the total, nothing more");
    assert!(b.cancelled.is_empty());
    assert!(
        ended_words(x.ended()).is_some_and(|w| w.starts_with("done")),
        "{:?}",
        ended_words(x.ended())
    );
}

#[test]
fn a_partial_slice_fill_refills_nothing_until_the_slice_has_filled() {
    let (mut x, mut b) = (ice(2.0, 1.0), OrderBrokerMock::default());
    x.on_bar(&mut b, &bar(0, PX));
    fill(&mut x, &mut b, 0.4);
    x.on_bar(&mut b, &bar(1, PX));
    assert_eq!(child_limits(&b).len(), 1, "a slice 0.4 filled still rests its other 0.6");
    fill(&mut x, &mut b, 0.6);
    x.on_bar(&mut b, &bar(2, PX));
    assert_eq!(sizes(&b), vec![1.0, 1.0]);
}

#[test]
fn the_last_slice_is_what_remains() {
    let (mut x, mut b) = (ice(2.5, 1.0), OrderBrokerMock::default());
    for ts in 0..3 {
        x.on_bar(&mut b, &bar(ts, PX));
        let q = child_limits(&b).last().unwrap().2;
        fill(&mut x, &mut b, q);
    }
    x.on_bar(&mut b, &bar(9, PX));
    assert_eq!(sizes(&b), vec![1.0, 1.0, 0.5]);
}

#[test]
fn cancel_mid_way_pulls_the_child_and_stops_and_so_does_a_foreign_cancel() {
    let (mut x, mut b) = (ice(3.0, 1.0), OrderBrokerMock::default());
    x.on_bar(&mut b, &bar(0, PX));
    fill(&mut x, &mut b, 1.0);
    x.on_bar(&mut b, &bar(1, PX));
    x.cancel(&mut b);
    assert_eq!(b.cancelled, vec![id(2)], "slice 2, by its id");
    // The venue's echo of our own cancel keeps our reason.
    hear(
        &mut x,
        &mut b,
        id(2),
        OrderEventKind::Canceled { cause: vike_model::events::CancelCause::User, error: None },
    );
    x.on_bar(&mut b, &bar(2, PX));
    assert_eq!(child_limits(&b).len(), 2, "what is left of the parent stays unfilled");
    assert_eq!(ended_words(x.ended()).as_deref(), Some("cancelled by its owner"));

    // A child pulled by someone else (the venue UI, an operator) stops it too, never a re-send.
    let (mut x, mut b) = (ice(3.0, 1.0), OrderBrokerMock::default());
    x.on_bar(&mut b, &bar(0, PX));
    hear(
        &mut x,
        &mut b,
        id(1),
        OrderEventKind::Canceled { cause: vike_model::events::CancelCause::Venue, error: None },
    );
    x.on_bar(&mut b, &bar(1, PX));
    assert_eq!(child_limits(&b).len(), 1);
    assert!(b.cancelled.is_empty());
    assert!(ended_words(x.ended()).is_some_and(|w| w.contains("outside")));
}

/// Each slice has its own id, so an event or a fill counts only for the slice it names: a late `Filled` or cancel
/// of slice 1 after slice 2 went out sends no third slice and stops nothing, and the slices never add up past the
/// parent.
#[test]
fn a_late_event_of_an_older_slice_neither_frees_nor_stops_the_current_one() {
    let (mut x, mut b) = (ice(3.0, 1.0), OrderBrokerMock::default());
    x.on_bar(&mut b, &bar(0, PX));
    hear(&mut x, &mut b, id(1), OrderEventKind::Accepted);
    fill(&mut x, &mut b, 1.0);
    hear(&mut x, &mut b, id(1), OrderEventKind::Filled);
    x.on_bar(&mut b, &bar(1, PX));
    hear(&mut x, &mut b, id(2), OrderEventKind::Accepted);
    // Slice 1's stragglers, after slice 2 went out.
    hear(&mut x, &mut b, id(1), OrderEventKind::Filled);
    hear(
        &mut x,
        &mut b,
        id(1),
        OrderEventKind::Canceled { cause: vike_model::events::CancelCause::Venue, error: None },
    );
    x.on_bar(&mut b, &bar(2, PX));
    assert_eq!(sizes(&b), vec![1.0, 1.0], "no third slice beside slice 2");
    assert_eq!(ended_words(x.ended()), None, "a late cancel of slice 1 stops nothing");
    assert!(b.cancelled.is_empty());
    // A fill names its slice: half of slice 2 frees nothing early; the last slice is what is left.
    fill(&mut x, &mut b, 0.5);
    x.on_bar(&mut b, &bar(3, PX));
    assert_eq!(child_limits(&b).len(), 2, "a half-filled slice still rests");
    fill(&mut x, &mut b, 0.5);
    hear(&mut x, &mut b, id(2), OrderEventKind::Filled);
    x.on_bar(&mut b, &bar(4, PX));
    hear(&mut x, &mut b, id(3), OrderEventKind::Accepted);
    fill(&mut x, &mut b, 1.0);
    hear(&mut x, &mut b, id(3), OrderEventKind::Filled);
    x.on_bar(&mut b, &bar(5, PX));
    assert_eq!(sizes(&b), vec![1.0, 1.0, 1.0]);
    assert!(b.pos <= 3.0 + 1e-9, "the parent never overfills: {}", b.pos);
    assert!(
        ended_words(x.ended()).is_some_and(|w| w.starts_with("done")),
        "{:?}",
        ended_words(x.ended())
    );
}

#[test]
fn a_restored_slot_places_nothing_until_the_core_names_a_child_or_the_deadline_passes() {
    // Saved between two slices; the crash may have come after the next one was sent.
    let (mut x, mut b) = (ice(3.0, 1.0), OrderBrokerMock::default());
    x.on_bar(&mut b, &bar(0, PX));
    fill(&mut x, &mut b, 1.0);
    let saved = Strategy::<OrderBrokerMock>::save_state(&x).expect("state");

    let restored = || {
        let mut y = ice(3.0, 1.0);
        Strategy::<OrderBrokerMock>::load_state(&mut y, &saved).expect("its own state reads");
        let mut b2 = OrderBrokerMock { pos: b.pos, now: 1_000, ..OrderBrokerMock::default() };
        b2.ids.resume_above(id(1));
        (y, b2)
    };
    // Nothing names a child: the deadline frees the slot (it holds none to pull), then the slice goes out.
    let (mut y, mut b2) = restored();
    y.on_bar(&mut b2, &bar(1, PX));
    b2.now += ADOPTION_DEADLINE_MS - 1;
    y.on_bar(&mut b2, &bar(2, PX));
    assert_eq!(b2.submits() + b2.cancelled.len(), 0, "nothing before the deadline");
    b2.now += 1;
    y.on_bar(&mut b2, &bar(3, PX));
    assert!(b2.cancelled.is_empty(), "it holds no child: nothing to pull");
    assert!(sizes(&b2).is_empty(), "not in the hook that gives up");
    y.on_bar(&mut b2, &bar(4, PX));
    assert_eq!(sizes(&b2), vec![1.0]);
    // A late end of an order the slot never held stops nothing.
    hear(
        &mut y,
        &mut b2,
        id(9),
        OrderEventKind::Canceled { cause: vike_model::events::CancelCause::Venue, error: None },
    );
    assert_eq!(ended_words(y.ended()), None, "it stops nothing");
    assert!(b2.cancelled.is_empty());

    // The core names a child first (one the save missed, filled while down): no deadline wait.
    let (mut y, mut b2) = restored();
    y.on_bar(&mut b2, &bar(1, PX));
    b2.pos += 1.0;
    hear(&mut y, &mut b2, id(2), OrderEventKind::Filled);
    y.on_bar(&mut b2, &bar(2, PX));
    assert!(b2.cancelled.is_empty());
    assert_eq!(sizes(&b2), vec![1.0], "the last slice, sized off the position");
}

#[test]
fn the_start_refusal_is_judged_again_after_a_restart_and_no_saved_state_clears_it() {
    let (mut x, mut b) = (ice(3.0, 1.0), OrderBrokerMock::default());
    x.on_bar(&mut b, &bar(0, PX));
    let saved = Strategy::<OrderBrokerMock>::save_state(&x).expect("state");
    let document = saved.to_json_value().expect("msgpack").to_string();
    assert!(!document.contains("refuse"), "the start refusal is never saved: {document}");
    // The same saved run, restarted on an instrument whose minimum the visible slice no longer clears.
    let mut y = ice(3.0, 1.0);
    Strategy::<OrderBrokerMock>::load_state(&mut y, &saved).expect("its own state reads");
    let mut b2 = OrderBrokerMock { now: ADOPTION_DEADLINE_MS * 2, ..grid(None, None, Some(500.0)) };
    y.on_bar(&mut b2, &bar(1, PX));
    assert!(
        ended_words(y.ended()).is_some_and(|w| w.contains("minimum 500")),
        "{:?}",
        ended_words(y.ended())
    );
    assert_eq!(b2.submits(), 0);
}

/// **The instrument's refusals at the first market hook are TYPED** (TYP-1 part 2): a price that snaps to nothing and a
/// visible slice under the minimum end the parent as [`OrderEmulationEnded::Stopped`] with the refusal and its figures,
/// in the words they said before, each rendering back from its error alone.
#[test]
fn the_instruments_refusals_at_the_first_hook_are_typed_in_the_words_they_said_before() {
    use RefusalOrderEmulation as R;
    let off_grid = R::PriceOffGrid { price: 99.0, snapped: 0.0, tick: 1000.0 };
    let under = OrderEmulationUnderMinimum::Notional {
        qty: 1.0,
        price: 99.0,
        notional: 99.0,
        min_notional: 500.0,
    };
    for (b, why, words) in [
        (grid(Some(1000.0), None, None), off_grid, "price 99 snaps to 0 on the price grid 1000"),
        (
            grid(None, None, Some(500.0)),
            R::VisibleUnderMinimum { under },
            "the visible slice cannot go out: a child of 1 at 99 is a notional of 99, under the instrument's minimum 500",
        ),
    ] {
        let (mut x, mut b) = (ice(3.0, 1.0), b);
        x.on_bar(&mut b, &bar(0, PX));
        assert_eq!(b.submits(), 0, "{words}");
        assert_eq!(x.ended(), Some(OrderEmulationEnded::Stopped { why: Box::new(why) }), "{words}");
        assert_eq!(why.to_string(), words);
        assert_eq!(
            why.checked_error(),
            Some(why.error_code()),
            "{why:?} renders back from its error alone"
        );
    }
}

#[test]
fn a_restart_keeps_its_live_child_and_resubmits_nothing() {
    let (mut x, mut b) = (ice(3.0, 1.0), OrderBrokerMock::default());
    x.on_bar(&mut b, &bar(0, PX));
    fill(&mut x, &mut b, 0.5);
    let saved = Strategy::<OrderBrokerMock>::save_state(&x).expect("state");

    let mut y = ice(3.0, 1.0);
    let mut b2 = OrderBrokerMock { pos: b.pos, ..OrderBrokerMock::default() };
    b2.ids.resume_above(id(1));
    Strategy::<OrderBrokerMock>::load_state(&mut y, &saved).expect("its own state reads");
    y.on_bar(&mut b2, &bar(1, PX));
    assert!(
        child_limits(&b2).is_empty(),
        "the restored child is live: a second submit would stand beside it"
    );
    fill_child(&mut y, &mut b2, id(1), 0.5);
    y.on_bar(&mut b2, &bar(2, PX));
    assert_eq!(sizes(&b2), vec![1.0], "the restored slice filled, so the next one rests");
    assert_eq!(last(&b2), id(2));
}

#[test]
fn a_child_the_saved_state_predates_is_adopted_and_progress_reads_the_position() {
    // Saved after the first slice filled, before the second was placed.
    let (mut x, mut b) = (ice(3.0, 1.0), OrderBrokerMock::default());
    x.on_bar(&mut b, &bar(0, PX));
    fill(&mut x, &mut b, 1.0);
    let saved = Strategy::<OrderBrokerMock>::save_state(&x).expect("state");
    x.on_bar(&mut b, &bar(1, PX));
    assert_eq!(child_limits(&b).len(), 2, "...and the crash came after the second slice was sent");

    let mut y = ice(3.0, 1.0);
    let mut b2 = OrderBrokerMock { pos: b.pos, ..OrderBrokerMock::default() };
    b2.ids.resume_above(id(2));
    Strategy::<OrderBrokerMock>::load_state(&mut y, &saved).expect("its own state reads");
    hear(&mut y, &mut b2, id(2), OrderEventKind::Accepted);
    y.on_bar(&mut b2, &bar(2, PX));
    assert!(child_limits(&b2).is_empty(), "the adopted child rests: nothing is sent");
    // It filled while the daemon was down: the position shows it, `on_fill` never does (0116).
    b2.pos += 1.0;
    hear(&mut y, &mut b2, id(2), OrderEventKind::Filled);
    y.on_bar(&mut b2, &bar(3, PX));
    assert_eq!(sizes(&b2), vec![1.0], "the last slice, sized off the position delta");
    b2.pos += 1.0;
    hear(&mut y, &mut b2, id(3), OrderEventKind::Filled);
    y.on_bar(&mut b2, &bar(4, PX));
    assert_eq!(child_limits(&b2).len(), 1, "the total has filled by the position; nothing more");
    assert!(b2.cancelled.is_empty(), "the last slice ended on its own event, nothing to pull");
}

#[test]
fn the_position_finishing_the_parent_pulls_a_child_whose_fills_were_never_heard() {
    let (mut x, mut b) = (ice(2.0, 1.0), OrderBrokerMock::default());
    x.on_bar(&mut b, &bar(0, PX));
    b.pos = 2.0;
    x.on_bar(&mut b, &bar(1, PX));
    assert_eq!(b.cancelled, vec![id(1)]);
    assert_eq!(child_limits(&b).len(), 1);
}

/// The minimum notional is judged on the CONTRACT's notional, the gate's: one ES contract (unit 50) at
/// 99 is 4,950, over a 1,000 floor, where `qty · price` (99) refused the start; ten Deribit dollars at
/// 99 are 10, under a 50 floor, where `qty · price` (990) let them out.
#[test]
fn the_minimum_notional_is_the_contracts_notional() {
    let start = |visible, value, floor| {
        let b = OrderBrokerMock { value: Some(value), ..grid(None, None, Some(floor)) };
        let (mut x, mut b) = (ice(3.0 * visible, visible), b);
        x.on_bar(&mut b, &bar(0, PX));
        (ended_words(x.ended()), sizes(&b))
    };
    let es = start(1.0, ContractValue::linear(50.0), 1_000.0);
    assert_eq!(es, (None, vec![1.0]), "4,950 clears a 1,000 floor");
    let (why, sent) = start(10.0, ContractValue::inverse(1.0), 50.0);
    assert!(sent.is_empty(), "{sent:?}");
    assert!(why.is_some_and(|w| w.contains("notional of 10") && w.contains("minimum 50")));
    // the default unit is the plain `qty · price` it always was
    assert_eq!(start(1.0, ContractValue::default(), 99.0), (None, vec![1.0]));
}

#[test]
fn a_slice_under_the_instruments_minimum_is_never_sent() {
    // The start: a visible slice under the instrument's minimum is refused in words on the first hook.
    let start = |total, visible, mut b: OrderBrokerMock| {
        let mut x = ice(total, visible);
        x.on_bar(&mut b, &bar(0, PX));
        (ended_words(x.ended()), sizes(&b))
    };
    // Binance's demo pass: a visible slice of 0.05 at 99 is a notional of 4.95, under a 5 floor.
    let (why, sent) = start(1.0, 0.05, grid(None, None, Some(5.0)));
    let why = why.expect("refused");
    assert!(sent.is_empty() && why.contains("notional") && why.contains("minimum 5"), "{why}");
    let (why, sent) = start(1.0, 0.05, grid(None, Some(0.1), None));
    assert!(sent.is_empty() && why.is_some_and(|w| w.contains("minimum size 0.1")));
    let at_both = start(3.0, 1.0, grid(None, Some(1.0), Some(99.0)));
    assert_eq!(at_both, (None, vec![1.0]), "a slice exactly at both minimums goes out");
    assert_eq!(start(3.0, 1.0, OrderBrokerMock::default()).1, vec![1.0], "no grid: no floor");

    // A last slice under the minimum (10 in 3s leaves 1, against a minimum of 2) rides on the one
    // before, so 3, 3 and 4 go out and never a 1.
    let (mut x, mut b) = (ice(10.0, 3.0), grid(None, Some(2.0), None));
    for ts in 0..3 {
        x.on_bar(&mut b, &bar(ts, PX));
        let q = child_limits(&b).last().expect("a slice").2;
        fill(&mut x, &mut b, q);
    }
    x.on_bar(&mut b, &bar(9, PX));
    assert_eq!(sizes(&b), vec![3.0, 3.0, 4.0]);
    assert!(
        ended_words(x.ended()).is_some_and(|w| w.starts_with("done")),
        "{:?}",
        ended_words(x.ended())
    );

    // Fills from elsewhere leave less than any slice can carry: it stops in words, sending nothing.
    let (mut x, mut b) = (ice(3.0, 1.0), grid(None, Some(1.0), None));
    x.on_bar(&mut b, &bar(0, PX));
    fill(&mut x, &mut b, 1.0);
    b.pos += 1.5;
    x.on_bar(&mut b, &bar(1, PX));
    assert_eq!(sizes(&b), vec![1.0]);
    assert!(ended_words(x.ended()).is_some_and(|w| w.contains("what is left cannot go out")));

    // A venue that refuses a slice anyway stops the executor rather than see it re-sent.
    let (mut x, mut b) = (ice(3.0, 1.0), OrderBrokerMock::default());
    x.on_bar(&mut b, &bar(0, PX));
    hear(
        &mut x,
        &mut b,
        id(1),
        OrderEventKind::Rejected {
            error: vike_errors::NestedError::new(vike_errors::ErrorCode::UNSTATED),
            cause: None,
        },
    );
    x.on_bar(&mut b, &bar(1, PX));
    assert_eq!(child_limits(&b).len(), 1);
    assert!(ended_words(x.ended()).is_some_and(|w| w.contains("the venue refused a slice")));
}

/// **A minimum admits the float dust of its judgement and no real lot** (decision 0346, `vike_model::cap_on_step`): a
/// visible slice one 1e-7 lot under a minimum size of 1,000, or worth one lot under a minimum notional of 99,000, is
/// refused at the start (the billionth of the minimum it was judged by let both out). A remainder carries its parent's
/// float dust, so it is judged on the parent's scale: on a 1e-8 lot (which the gate puts it on, 0.001) 500,000.001 in
/// slices of 500,000 leaves `0.0009999999892897904`, the 0.001 minimum to within the ulps of its total, and it goes out
/// as the last slice (it rode on the first). The rest of 1.001 after a slice of 1.0 is off a 1e-8 lot, and on none, and
/// still goes out, as it did.
#[test]
fn a_minimum_admits_the_dust_of_its_judgement_and_no_real_lot() {
    let on = |lot, min_qty, min_notional| OrderBrokerMock {
        grid: Some(vike_model::Grid { tick_size: None, lot_size: lot, min_notional, min_qty }),
        ..OrderBrokerMock::default()
    };
    for b in [on(Some(1e-7), Some(1_000.0), None), on(Some(1e-7), None, Some(99_000.0))] {
        let (mut x, mut b) = (ice(2_000.0, 999.999_999_9), b);
        x.on_bar(&mut b, &bar(0, PX));
        let why = ended_words(x.ended());
        assert!(sizes(&b).is_empty(), "{:?}", sizes(&b));
        assert!(
            why.as_deref().is_some_and(|w| w.contains("the visible slice cannot go out")),
            "{why:?}"
        );
    }
    for (total, visible, lot, rest) in [
        (500_000.001, 500_000.0, Some(1e-8), 0.000_999_999_989_289_790_4),
        (1.001, 1.0, Some(1e-8), 0.000_999_999_999_999_889_9),
        (1.001, 1.0, None, 0.000_999_999_999_999_889_9),
    ] {
        let (mut x, mut b) = (ice(total, visible), on(lot, Some(0.001), None));
        x.on_bar(&mut b, &bar(0, PX));
        fill(&mut x, &mut b, visible);
        x.on_bar(&mut b, &bar(1, PX));
        assert_eq!(sizes(&b), vec![visible, rest], "{total}: {:?}", ended_words(x.ended()));
    }
}

#[test]
fn the_price_snaps_passively_to_the_instruments_grid() {
    // The first slice's price, or the start refusal, on an instrument of grid `tick`.
    let first = |side, price, tick| {
        let c = OrderEmulationIcebergConfig { side, total: 1.0, visible: 1.0, price };
        let (mut x, mut b) = (OrderEmulationIceberg::new(c), grid(tick, None, None));
        x.on_bar(&mut b, &bar(0, PX));
        child_limits(&b)
            .first()
            .map(|t| t.3)
            .ok_or_else(|| ended_words(x.ended()).unwrap_or_default())
    };
    let near = |got: Result<f64, String>, want: f64| got.is_ok_and(|px| (px - want).abs() < 1e-9);
    assert!(near(first(1, 100.07, Some(0.05)), 100.05), "a buy rounds down");
    assert!(near(first(-1, 100.07, Some(0.05)), 100.1), "a sell rounds up");
    assert!(near(first(1, 100.1, Some(0.1)), 100.1), "on the grid stays put despite float dust");
    // No grid: sent as typed; a grid coarser than the price snaps a buy to nothing, refused.
    assert!(near(first(1, 100.07, None), 100.07));
    let why = first(1, 99.0, Some(1000.0)).unwrap_err();
    assert!(why.contains("snaps to 0"), "{why}");
}

/// The slice's price is the ONE model rule for a passive price (`vike_model::snap_limit`, decision 0269 row 27,
/// the owner's D11): a sell a hundred-thousandth of a tick above a grid point stays on it, and the price is the
/// double nearest its decimal (0.3, not `3 · 0.1`).
#[test]
fn the_slice_rests_where_the_model_rule_puts_a_passive_price() {
    let first = |side, price, tick| {
        let c = OrderEmulationIcebergConfig { side, total: 1.0, visible: 1.0, price };
        let (mut x, mut b) = (OrderEmulationIceberg::new(c), grid(Some(tick), None, None));
        x.on_bar(&mut b, &bar(0, PX));
        child_limits(&b)[0].3
    };
    assert_eq!(first(-1, 100.000_000_1, 0.01), 100.0, "the model rule, not a tick up");
    assert_eq!(first(1, 0.3, 0.1), 0.3);
    for (side, price, tick) in [(-1, 100.000_000_1, 0.01), (1, 0.3, 0.1), (-1, 100.07, 0.05)] {
        assert_eq!(first(side, price, tick), vike_model::snap_limit(side, price, Some(tick)));
    }
}

/// **A saved state that does not read STOPS the executor** instead of slicing the parent again from a
/// state it does not have: under the live core's deadline too, no slice goes out. It holds no child's id, so it
/// pulls nothing until the engine names one, and then pulls that child, once. A MISSING state (none was saved,
/// the journal's `null`) is a fresh parent and starts as before: with no child to await (the core's deadline
/// `0`), the first hook gives the slot up and the next one rests the first slice.
#[test]
fn a_saved_state_that_does_not_read_stops_the_executor_and_a_missing_one_starts_fresh() {
    let mut x = ice(3.0, 1.0).adoption_deadline(i64::MAX);
    let refused = Strategy::<OrderBrokerMock>::load_state(
        &mut x,
        &vike_model::StrategyState::from_json_value(&serde_json::json!("not a saved state")),
    )
    .expect_err("a state that does not read is refused");
    assert_eq!(
        ended_words(x.ended()).as_deref(),
        Some(refused.reason()),
        "stopped at the restore, in the refusal's words"
    );
    let mut b = OrderBrokerMock::default();
    x.on_bar(&mut b, &bar(0, PX));
    assert!(b.cancelled.is_empty(), "no id to pull by");
    hear(&mut x, &mut b, id(5), OrderEventKind::Accepted);
    x.on_bar(&mut b, &bar(1, PX));
    x.on_bar(&mut b, &bar(2, PX));
    assert_eq!(b.cancelled, vec![id(5)], "the child the engine named is pulled, once");
    assert_eq!(b.submits(), 0, "no slice goes out");

    let mut y = ice(3.0, 1.0).adoption_deadline(0);
    Strategy::<OrderBrokerMock>::load_state(
        &mut y,
        &vike_model::StrategyState::from_json_value(&serde_json::Value::Null),
    )
    .expect("a missing state is accepted");
    assert_eq!(ended_words(y.ended()), None, "a missing state is a fresh parent");
    let mut b = OrderBrokerMock::default();
    y.on_bar(&mut b, &bar(0, PX));
    y.on_bar(&mut b, &bar(1, PX));
    assert_eq!(sizes(&b), vec![1.0], "the first slice, as before");
}

/// The live core's deadline (`i64::MAX`): a restored slot never gives its slice up, so nothing is
/// cancelled and no slice is placed beside it, however long the engine names nothing.
#[test]
fn with_no_adoption_deadline_a_restored_slot_never_cancels_and_never_places() {
    let mut x = ice(3.0, 1.0).adoption_deadline(i64::MAX);
    Strategy::<OrderBrokerMock>::load_state(
        &mut x,
        &vike_model::StrategyState::from_json_value(&serde_json::json!({})),
    )
    .expect("an empty state reads");
    let mut b = OrderBrokerMock::default();
    for now in [1_000, 1_000 + ADOPTION_DEADLINE_MS, i64::MAX / 2] {
        b.now = now;
        x.on_bar(&mut b, &bar(now, PX));
    }
    assert_eq!(b.submits() + b.cancelled.len(), 0, "{:?}", ended_words(x.ended()));
}

/// **A stop is typed and renders the words it was saved in before, byte for byte** (journal format 41): each stop's
/// words, and the node's end around it, render back from its error alone (`checked_error`), so a screen shows them
/// from the id and its figures. A refused slice's words hold its event's error, which only a screen's table renders
/// (`a_refused_slice_renders_its_events_error_at_a_screen`): this crate writes its id.
#[test]
fn a_typed_stop_renders_the_words_it_was_saved_in_before() {
    use OrderEmulationIcebergStop as S;
    let size = OrderEmulationUnderMinimum::Size { qty: 0.5, min_qty: 1.0 };
    let notional = OrderEmulationUnderMinimum::Notional {
        qty: 10.0,
        price: 99.5,
        notional: 10.0,
        min_notional: 50.0,
    };
    let words = [
        (S::Cancelled, "cancelled by its owner"),
        (S::Done { total: 2.5 }, "done: the whole total of 2.5 has filled"),
        (
            S::LeftUnderMinimum { under: size },
            "what is left cannot go out: a child of 0.5 is under the instrument's minimum size 1",
        ),
        (
            S::LeftUnderMinimum { under: notional },
            "what is left cannot go out: a child of 10 at 99.5 is a notional of 10, under the instrument's minimum 50",
        ),
        (S::ChildPulled, "its child was pulled outside the executor"),
        (
            S::StateUnread { why: "eof".into() },
            "its saved state did not read after a restart (eof), so it places nothing more and ends",
        ),
    ];
    for (stop, words) in words {
        assert_eq!(stop.to_string(), words);
        assert!(stop.checked_error().is_some(), "{stop:?} renders back from its error alone");
        let ended = OrderEmulationEnded::IcebergStopped { stop: Box::new(stop.clone()) };
        // What `Stopped` rendered around the words before the end was typed (TYP-1 part 2).
        let before = format!("emulated order stopped: {words}");
        assert_eq!(ended.to_string(), before, "the end's words did not move");
        assert!(ended.checked_error().is_some(), "{ended:?}");
    }
    assert!(S::SavedInWords.checked_error().is_some());
    let unstated = OrderEmulationSliceError(vike_errors::ErrorCode::UNSTATED.into());
    let rejected = S::SliceRejected { error: unstated };
    assert_eq!(rejected.to_string(), "the venue refused a slice: error 0x0000000000000000");
    assert!(rejected.checked_error().is_none(), "its words render only at a screen");
}

/// **A refused slice renders at a screen as the stop's words around its event's error's own** (`vike-errors-table`),
/// the node's end around it alike. An error its producer did not state (id 0) renders no words: the stop invents none.
#[test]
fn a_refused_slice_renders_its_events_error_at_a_screen() {
    use OrderEmulationIcebergStop as S;
    let slice = |error: vike_errors::ErrorCode| OrderEmulationSliceError(error.into());
    let rejected = vike_model::RefusalOrder::VenueRefused.error_code();
    let denied =
        vike_risk::RefusalExecutionRisk::CashOverbuy { free: 100.0, cost: 150.0 }.error_code();
    for (stop, head, error) in [
        (S::SliceRejected { error: slice(rejected) }, "the venue refused a slice", rejected),
        (S::SliceDenied { error: slice(denied) }, "the risk gate refused a slice", denied),
    ] {
        let words =
            format!("{head}: {}", vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &error));
        assert_eq!(
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &stop.error_code())),
            Some(words.clone()),
            "{stop:?}"
        );
        let ended = OrderEmulationEnded::IcebergStopped { stop: Box::new(stop) };
        let ended_words = format!("emulated order stopped: {words}");
        assert_eq!(
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &ended.error_code())),
            Some(ended_words),
            "{ended:?}"
        );
    }
    let unstated = S::SliceRejected { error: slice(vike_errors::ErrorCode::UNSTATED) };
    let raw = vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &unstated.error_code());
    assert!(
        raw.ends_with(": error [#0000000000000000]"),
        "id 0 has no words, so the stop shows it raw in its hole: {raw}"
    );
}

/// Each stop's number in a saved state: the saved format, for good. A number here NEVER changes; a new stop takes the
/// next one (the match does not compile until it has one).
fn place(stop: &OrderEmulationIcebergStop) -> u64 {
    use OrderEmulationIcebergStop as S;
    match stop {
        S::Cancelled => 0,
        S::Done { .. } => 1,
        S::LeftUnderMinimum { .. } => 2,
        S::SliceRejected { .. } => 3,
        S::SliceDenied { .. } => 4,
        S::ChildPulled => 5,
        S::StateUnread { .. } => 6,
        S::SavedInWords => 7,
    }
}

/// **Every stop is saved as its NUMBER, and a state a build before saved by the stop's NAME reads as the same stop**
/// (the owner's «do» of 2026-12-20: a strategy's state carries numbers; nothing is migrated). The shared pin is
/// `saved_stops_are_numbers_and_their_names_still_read`; each row's document is what that build wrote, by hand.
#[test]
fn every_stop_is_saved_as_its_number_and_one_saved_by_its_name_reads_as_the_same_stop() {
    use OrderEmulationIcebergStop as S;
    use serde_json::json;
    let error =
        || OrderEmulationSliceError(vike_model::RefusalOrder::VenueRefused.error_code().into());
    let numbers = StrategyState::of(&error()).expect("encodes").to_json_value().expect("msgpack");
    let under = OrderEmulationUnderMinimum::Notional {
        qty: 10.0,
        price: 99.5,
        notional: 10.0,
        min_notional: 50.0,
    };
    let left_named = json!({ "left_under_minimum": { "under": { "notional": {
        "qty": 10.0, "price": 99.5, "notional": 10.0, "min_notional": 50.0,
    } } } });
    // Its `under` saves its own number now (TYP-1 part 2); the row above is what a build before wrote.
    let left_now = json!({ "under": [1, {
        "qty": 10.0, "price": 99.5, "notional": 10.0, "min_notional": 50.0,
    }] });
    let every = vec![
        (S::Cancelled, json!("cancelled")),
        (S::Done { total: 3.0 }, json!({ "done": { "total": 3.0 } })),
        (S::LeftUnderMinimum { under }, left_named),
        (S::SliceRejected { error: error() }, json!({ "slice_rejected": { "error": numbers } })),
        (S::SliceDenied { error: error() }, json!({ "slice_denied": { "error": numbers } })),
        (S::ChildPulled, json!("child_pulled")),
        (S::StateUnread { why: "eof".into() }, json!({ "state_unread": { "why": "eof" } })),
        (S::SavedInWords, json!("saved_in_words")),
    ];
    let every: Vec<_> = every
        .into_iter()
        .map(|(stop, named)| {
            let now = matches!(stop, S::LeftUnderMinimum { .. }).then(|| left_now.clone());
            (place(&stop), stop, named, now)
        })
        .collect();
    assert!(every.iter().map(|row| row.0).eq(0..8), "every stop, each at its own number");
    saved_stops_are_numbers_and_their_names_still_read(
        "stopped",
        |stop| OrderEmulationIcebergState {
            stopped: Some(stop),
            ..OrderEmulationIcebergState::default()
        },
        every,
    );
}

/// **A stop this build does not know does not read, and the executor STOPS as with any state that does not read** (no
/// panic, and never an executor at work again): a number past the last stop's, a named stop this build does not
/// declare, a stop's number without its figures. Words that name no stop are, as ever, a stop saved before it was
/// typed: `OrderEmulationIcebergStop::SavedInWords`, which stays stopped.
#[test]
fn a_stop_this_build_does_not_know_does_not_read_and_stops_the_executor() {
    use serde_json::json;
    let working = StrategyState::of(&OrderEmulationIcebergState::default()).expect("encodes");
    let working = working.to_json_value().expect("msgpack");
    let restore = |stopped: &serde_json::Value| {
        let mut document = working.clone();
        document["stopped"] = stopped.clone();
        let mut y = ice(3.0, 1.0);
        let state = StrategyState::from_json_value(&document);
        let read = Strategy::<OrderBrokerMock>::load_state(&mut y, &state);
        (y, read.is_ok())
    };
    let figures = json!({ "total": 3.0 });
    for unknown in [
        json!(8),
        json!([8, figures]),
        json!({ "a_stop_of_a_newer_build": figures }),
        json!(1),
        json!([1]),
    ] {
        let (mut y, read) = restore(&unknown);
        assert!(!read, "{unknown} does not read");
        let stopped = &y.st.stopped;
        assert!(
            matches!(stopped, Some(OrderEmulationIcebergStop::StateUnread { .. })),
            "{stopped:?}"
        );
        let mut b = OrderBrokerMock { now: ADOPTION_DEADLINE_MS * 2, ..OrderBrokerMock::default() };
        y.on_bar(&mut b, &bar(1, PX));
        assert_eq!(b.submits(), 0, "{unknown}: it places nothing");
    }
    let (y, read) = restore(&json!("a_stop_of_a_newer_build"));
    assert!(read, "words read");
    assert_eq!(
        y.st.stopped,
        Some(OrderEmulationIcebergStop::SavedInWords),
        "as a stop saved in words"
    );
}

/// **A stop saved in words before journal format 41 still stops the executor**: it reads as
/// `OrderEmulationIcebergStop::SavedInWords` (its words dropped, the owner's Q1), so nothing more is placed. A refused
/// slice's typed stop (the venue's reject, an unstated one kept as id 0, and the gate's deny) goes through the
/// journal's JSON document and back as itself, its event's error typed: the stop as its NUMBER and the error as its
/// own (a param's kind its code, decision 0296's amendment of 2026-12-20), and one saved by its name, its error in
/// words, before reads as the same stop.
#[test]
fn a_stop_saved_in_words_before_format_41_reads_and_still_stops_the_executor() {
    // an executor whose slice was refused by `kind`, the broker it ran on, and its saved document
    let refused = |kind: OrderEventKind| {
        let (mut x, mut b) = (ice(3.0, 1.0), OrderBrokerMock::default());
        x.on_bar(&mut b, &bar(0, PX));
        hear(&mut x, &mut b, id(1), kind);
        let saved = Strategy::<OrderBrokerMock>::save_state(&x).expect("state");
        let document = saved.to_json_value().expect("msgpack");
        (x, b, document)
    };
    let restore = |document: &serde_json::Value| {
        let mut y = ice(3.0, 1.0);
        let state = vike_model::StrategyState::from_json_value(document);
        Strategy::<OrderBrokerMock>::load_state(&mut y, &state).expect("its state reads");
        y
    };
    let unstated = vike_errors::NestedError::new(vike_errors::ErrorCode::UNSTATED);
    let overbuy = vike_risk::RefusalExecutionRisk::CashOverbuy { free: 100.0, cost: 150.0 };
    let overbuy = vike_errors::NestedError::new(overbuy.error_code());
    let rejected = OrderEventKind::Rejected { error: unstated, cause: None };
    let denial = vike_model::RefusalOrderDenial::CashOverbuy;
    let denied = OrderEventKind::Denied { error: overbuy, denial };
    for (kind, number, word, error) in
        [(rejected, 3, "slice_rejected", unstated), (denied, 4, "slice_denied", overbuy)]
    {
        let (x, _, document) = refused(kind);
        let numbers =
            vike_model::StrategyState::of(&vike_errors::code_serde::Bare(&error.written()))
                .expect("encodes")
                .to_json_value();
        let typed = serde_json::json!([number, { "error": numbers.expect("its numbers") }]);
        assert_eq!(document["stopped"], typed, "the kind and the event's error, never the law's");
        assert!(x.ended().is_some());
        assert_eq!(restore(&document).ended(), x.ended(), "a typed stop reads back as itself");
        let mut in_words = document.clone();
        let words = serde_json::to_value(vike_errors::code_serde::Bare(&error.written()))
            .expect("an error writes");
        in_words["stopped"] = serde_json::json!({ word: { "error": words } });
        assert_eq!(restore(&in_words).ended(), x.ended(), "and so does one saved in its words");
    }

    let (_, b, document) = refused(rejected);
    let mut words = document.clone();
    words["stopped"] = serde_json::json!("the venue refused a slice: MIN_NOTIONAL");
    let mut z = restore(&words);
    let dropped = OrderEmulationIcebergStop::SavedInWords;
    assert_eq!(z.ended(), Some(OrderEmulationEnded::IcebergStopped { stop: Box::new(dropped) }));
    let mut b2 =
        OrderBrokerMock { pos: b.pos, now: ADOPTION_DEADLINE_MS * 2, ..OrderBrokerMock::default() };
    for ts in 1..4 {
        z.on_bar(&mut b2, &bar(ts, PX));
    }
    assert_eq!(b2.submits(), 0, "an old stop still stops it");

    let mut working = document;
    working["stopped"] = serde_json::Value::Null;
    assert_eq!(restore(&working).ended(), None);
}

/// **A refused slice saved in words in the shape format 41 had before its error was typed does not read**: format 41
/// was never deployed, so such a document is the decoder's no (`StateUnread`), as any that does not read, and the
/// executor places nothing more.
#[test]
fn a_slice_stop_saved_with_a_reason_does_not_read_and_stops_the_executor() {
    let mut document = {
        let (mut x, mut b) = (ice(3.0, 1.0), OrderBrokerMock::default());
        x.on_bar(&mut b, &bar(0, PX));
        x.on_bar(&mut b, &bar(1, PX));
        Strategy::<OrderBrokerMock>::save_state(&x)
            .expect("state")
            .to_json_value()
            .expect("msgpack")
    };
    document["stopped"] = serde_json::json!({"slice_rejected": {"reason": "MIN_NOTIONAL"}});
    let mut y = ice(3.0, 1.0);
    let state = vike_model::StrategyState::from_json_value(&document);
    assert!(
        Strategy::<OrderBrokerMock>::load_state(&mut y, &state).is_err(),
        "a reason does not read"
    );
    assert!(
        matches!(
            y.ended(),
            Some(OrderEmulationEnded::IcebergStopped { stop })
                if matches!(*stop, OrderEmulationIcebergStop::StateUnread { .. })
        ),
        "{:?}",
        y.ended()
    );
    let mut b = OrderBrokerMock { now: ADOPTION_DEADLINE_MS * 2, ..OrderBrokerMock::default() };
    for ts in 2..5 {
        y.on_bar(&mut b, &bar(ts, PX));
    }
    assert_eq!(b.submits(), 0, "a state that does not read stops it");
}
