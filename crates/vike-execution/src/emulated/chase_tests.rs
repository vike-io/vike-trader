use super::*;
use crate::emulated::emulated_tests::{
    child_limits, ended_words, event_of, fill_of, id,
    saved_stops_are_numbers_and_their_names_still_read,
};
use vike_marketdata::L2BookLevel;
use vike_marketdata::test_support::{book, flat_bar_unit_volume, quote};
use vike_model::strategy::OrderBrokerMock;
use vike_model::{OrderPegAnchor, OrderStrategyId};

/// A buy of 2 at the best bid, re-priced on every move (on [`broker`]'s 0.5 grid).
fn config() -> OrderEmulationChaseConfig {
    OrderEmulationChaseConfig {
        side: 1,
        qty: 2.0,
        anchor: OrderPegAnchor::Best,
        offset: 0.0,
        refresh_threshold: 0.0,
        max_chase: None,
        timeout_ms: None,
    }
}

fn chaser(c: OrderEmulationChaseConfig) -> OrderEmulationChase {
    let s = OrderEmulationChase::new(c);
    assert_eq!(ended_words(s.ended()), None, "{c:?} runs");
    s
}

/// One quote at `now`, as `bid` / `bid + 1`.
fn touch(s: &mut OrderEmulationChase, b: &mut OrderBrokerMock, now: i64, bid: f64) {
    b.now = now;
    s.on_tick_quote(b, &quote(now, bid, bid + 1.0));
}

/// A fill of `size` of the child `child`, heard on `on_fill`.
fn fill(s: &mut OrderEmulationChase, b: &mut OrderBrokerMock, child: OrderStrategyId, size: f64) {
    s.on_fill(b, &fill_of(Some(child), size));
}

/// An event of the child `child`, as the engine stamps it.
fn hear(
    s: &mut OrderEmulationChase,
    b: &mut OrderBrokerMock,
    child: OrderStrategyId,
    kind: OrderEventKind,
) {
    s.on_order_event(b, &event_of(child, kind));
}

/// A restart with no saved state (the journal's `null`): the slot awaits the child the engine names.
fn restarted(s: &mut OrderEmulationChase) {
    Strategy::<OrderBrokerMock>::load_state(
        s,
        &vike_model::StrategyState::from_json_value(&serde_json::Value::Null),
    )
    .expect("a missing payload is accepted");
}

fn modified(b: &OrderBrokerMock) -> Vec<f64> {
    b.modified
        .iter()
        .map(|(_, q, p)| {
            assert_eq!(*q, None, "a child is never re-sized");
            p.expect("a re-price names a price")
        })
        .collect()
}

/// The grid the engine's gate would hold the mounted symbol to (`OrderBroker::instrument_grid`).
fn on_grid(tick: Option<f64>, min_qty: Option<f64>, min_notional: Option<f64>) -> OrderBrokerMock {
    let grid = vike_model::Grid { tick_size: tick, lot_size: None, min_notional, min_qty };
    OrderBrokerMock { grid: Some(grid), ..OrderBrokerMock::default() }
}

/// An instrument on a 0.5 price grid and no minimum.
fn broker() -> OrderBrokerMock {
    on_grid(Some(0.5), None, None)
}

#[test]
fn the_chaser_works_to_the_instruments_grid() {
    // The instrument's 0.5, so a bid of 100.3 rests the buy at 100.0.
    let (mut s, mut b) = (chaser(config()), broker());
    touch(&mut s, &mut b, 0, 100.3);
    assert_eq!(child_limits(&b), vec![(LABEL.to_string(), 1, 2.0, 100.0)]);
}

#[test]
fn a_child_under_the_instruments_minimum_is_never_sent() {
    // At the start: a parent of 2 at 100 is a notional of 200, under a 500 floor.
    let (mut s, mut b) = (chaser(config()), on_grid(None, None, Some(500.0)));
    touch(&mut s, &mut b, 0, 100.0);
    assert!(child_limits(&b).is_empty());
    let why = ended_words(s.ended()).expect("refused at the start");
    assert!(why.contains("the child cannot go out") && why.contains("minimum 500"), "{why}");
    // Later: after a restart, child 5 the engine names is adopted (size unknown, so freed by its own event); it
    // ends with 0.5 of the parent left, under the 0.75 minimum size, so the chaser stops in words rather than send it.
    let (mut s, mut b) = (chaser(config()), on_grid(None, Some(0.75), None));
    restarted(&mut s);
    hear(&mut s, &mut b, id(5), OrderEventKind::Accepted);
    touch(&mut s, &mut b, 0, 100.0);
    b.pos = 1.5;
    fill(&mut s, &mut b, id(5), 1.5);
    hear(&mut s, &mut b, id(5), OrderEventKind::Filled);
    touch(&mut s, &mut b, 1, 100.0);
    assert!(child_limits(&b).is_empty(), "no child of 0.5 goes out");
    let why = ended_words(s.ended()).expect("stopped");
    assert!(why.contains("what is left cannot go out: a child of 0.5"), "{why}");
}

/// **A chaser's minimum admits the float dust of its judgement and no real lot** (decision 0346): a parent one 1e-7 lot
/// under a minimum size of 1,000 never sends its first child (the billionth of the minimum it was judged by let it out).
#[test]
fn a_child_one_real_lot_under_the_minimum_is_never_sent() {
    let grid = vike_model::Grid {
        tick_size: None,
        lot_size: Some(1e-7),
        min_notional: None,
        min_qty: Some(1_000.0),
    };
    let mut b = OrderBrokerMock { grid: Some(grid), ..OrderBrokerMock::default() };
    let mut s = chaser(OrderEmulationChaseConfig { qty: 999.999_999_9, ..config() });
    touch(&mut s, &mut b, 0, 100.0);
    assert!(child_limits(&b).is_empty(), "{:?}", child_limits(&b));
    let why = ended_words(s.ended()).expect("refused at the start");
    assert!(why.contains("the child cannot go out") && why.contains("minimum size 1000"), "{why}");
}

/// **A chaser's end is TYPED from each source** (TYP-1 part 2): its terms and its first child refused as
/// [`OrderEmulationEnded::Stopped`] with the refusal, its stop as [`OrderEmulationEnded::ChaseStopped`] with the stop its
/// state saves, never words; each renders back from its error alone, and at a screen in the words it said before.
#[test]
fn a_chasers_end_is_typed_from_each_source_and_renders_its_words_at_a_screen() {
    use RefusalOrderEmulation as R;
    let refused = OrderEmulationChase::new(OrderEmulationChaseConfig { qty: 0.0, ..config() });
    let (mut first, mut b) = (chaser(config()), on_grid(None, None, Some(500.0)));
    touch(&mut first, &mut b, 0, 100.0);
    let under = OrderEmulationUnderMinimum::Notional {
        qty: 2.0,
        price: 100.0,
        notional: 200.0,
        min_notional: 500.0,
    };
    let (mut timed, mut b) =
        (chaser(OrderEmulationChaseConfig { timeout_ms: Some(5_000), ..config() }), broker());
    touch(&mut timed, &mut b, 1_000, 100.0);
    touch(&mut timed, &mut b, 6_000, 100.0);
    let stop = OrderEmulationChaseStop::TimedOut { limit_ms: 5_000, filled: 0.0, qty: 2.0 };
    for (s, ended) in [
        (&refused, OrderEmulationEnded::Stopped { why: Box::new(R::Size { qty: 0.0 }) }),
        (&first, OrderEmulationEnded::Stopped { why: Box::new(R::ChildUnderMinimum { under }) }),
        (&timed, OrderEmulationEnded::ChaseStopped { stop: Box::new(stop) }),
    ] {
        assert_eq!(s.ended().as_ref(), Some(&ended));
        let words = ended_words(Some(ended.clone())).expect("words");
        assert_eq!(
            ended.to_string(),
            format!("emulated order stopped: {words}"),
            "the end's words did not move"
        );
        assert_eq!(
            ended.checked_error(),
            Some(ended.error_code()),
            "{ended:?} renders back from its error alone"
        );
        assert_eq!(
            Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &ended.error_code())),
            Some(ended.to_string()),
            "{ended:?}: at a screen"
        );
    }
}

#[test]
fn the_child_chases_a_touch_moving_away_follows_one_moving_towards_and_holds_on_a_crossed_book() {
    let (mut s, mut b) = (chaser(config()), broker());
    touch(&mut s, &mut b, 0, 100.0);
    assert_eq!(child_limits(&b), vec![(LABEL.to_string(), 1, 2.0, 100.0)]);
    touch(&mut s, &mut b, 1, 100.5); // away: the bid runs up, the buy chases it
    touch(&mut s, &mut b, 2, 99.5); // towards: the bid falls, the buy follows it down
    s.on_tick_quote(&mut b, &quote(3, 101.0, 100.0)); // crossed: nothing to price off
    touch(&mut s, &mut b, 4, 99.5); // the same price as the child: nothing to send
    assert_eq!(modified(&b), vec![100.5, 99.5]);
    assert!(b.modified.iter().all(|(child, ..)| *child == id(1)), "child 1, by its id");
    assert_eq!(child_limits(&b).len(), 1, "a live child is re-priced, never submitted again");
    assert!(b.cancelled.is_empty() && ended_words(s.ended()).is_none());

    // The book lane prices the same way.
    s.on_l2_book(&mut b, &book(&[L2BookLevel::new(98.0, 1.0)], &[L2BookLevel::new(99.0, 1.0)]));
    assert_eq!(modified(&b).last(), Some(&98.0));
}

#[test]
fn every_price_is_snapped_to_the_grid_away_from_the_far_touch() {
    // Mid of 100 / 101 is 100.5; +0.3 of offset is 100.8 for a buy and 100.2 for a sell.
    let mid = OrderEmulationChaseConfig { anchor: OrderPegAnchor::Mid, offset: 0.3, ..config() };
    for (side, want) in [(1, 100.5), (-1, 100.5)] {
        let (mut s, mut b) = (chaser(OrderEmulationChaseConfig { side, ..mid }), broker());
        touch(&mut s, &mut b, 0, 100.0);
        assert_eq!(child_limits(&b)[0].3, want, "side {side}");
    }
    let (mut s, mut b) = (chaser(mid), on_grid(None, None, None));
    touch(&mut s, &mut b, 0, 100.0);
    assert_eq!(child_limits(&b)[0].3, 100.8, "no grid known: as computed");
}

/// The child's price is the ONE model rule for a passive price (`vike_model::snap_limit`, decision 0269 row 27,
/// the owner's D11): a bid a hundred-millionth of a tick under a grid point is OFF it, so a buy rests a tick
/// lower, and the price is the double nearest its decimal (0.3, not `3 · 0.1`).
#[test]
fn the_child_rests_where_the_model_rule_puts_a_passive_price() {
    let (mut s, mut b) = (chaser(config()), on_grid(Some(0.01), None, None));
    touch(&mut s, &mut b, 0, 100.009_999_999_9);
    assert_eq!(child_limits(&b)[0].3, 100.0, "the model rule, not the grid point above");
    let (mut s, mut b) = (chaser(config()), on_grid(Some(0.1), None, None));
    touch(&mut s, &mut b, 0, 0.3);
    assert_eq!(child_limits(&b)[0].3, 0.3);
    for (bid, tick) in [(100.009_999_999_9, 0.01), (0.3, 0.1), (100.3, 0.5)] {
        let (mut s, mut b) = (chaser(config()), on_grid(Some(tick), None, None));
        touch(&mut s, &mut b, 0, bid);
        assert_eq!(
            child_limits(&b)[0].3,
            vike_model::snap_limit(1, bid, Some(tick)),
            "{bid} on {tick}"
        );
    }
}

#[test]
fn the_refresh_threshold_holds_small_moves_and_passes_large_ones() {
    let mut s = chaser(OrderEmulationChaseConfig { refresh_threshold: 1.0, ..config() });
    let mut b = broker();
    touch(&mut s, &mut b, 0, 100.0);
    touch(&mut s, &mut b, 1, 100.5);
    assert!(b.modified.is_empty(), "0.5 is under the threshold");
    touch(&mut s, &mut b, 2, 101.0);
    touch(&mut s, &mut b, 3, 100.5);
    assert_eq!(modified(&b), vec![101.0], "1.0 away re-prices; 0.5 back does not");
}

#[test]
fn max_chase_bounds_the_move_against_the_parent_then_pulls_the_child_and_stops_in_words() {
    let mut s = chaser(OrderEmulationChaseConfig { max_chase: Some(1.0), ..config() });
    let mut b = broker();
    touch(&mut s, &mut b, 0, 100.0);
    touch(&mut s, &mut b, 1, 90.0); // in the parent's favour: unbounded
    touch(&mut s, &mut b, 2, 101.0); // exactly max_chase above the first price: allowed
    assert_eq!(modified(&b), vec![90.0, 101.0]);
    touch(&mut s, &mut b, 3, 101.5);
    assert_eq!(b.cancelled, vec![id(1)]);
    let why = ended_words(s.ended()).expect("stopped");
    assert!(why.contains("max_chase") && why.contains(": 0 of 2 filled"), "{why}");
    touch(&mut s, &mut b, 4, 100.0);
    assert_eq!(
        (child_limits(&b).len(), b.modified.len()),
        (1, 2),
        "a stopped chaser sends nothing"
    );
    assert_eq!(b.placed.len(), 1, "it ends by a cancel, never a market order");
}

#[test]
fn the_cap_and_the_threshold_forgive_float_dust_and_never_a_real_tick() {
    // Dust: on a 0.1 grid 32.2 − 31.9 is 0.30000000000000426, within a max_chase of 0.3 ...
    let mut s = chaser(OrderEmulationChaseConfig { max_chase: Some(0.3), ..config() });
    let mut b = on_grid(Some(0.1), None, None);
    touch(&mut s, &mut b, 0, 31.9);
    touch(&mut s, &mut b, 1, 32.2);
    assert_eq!((modified(&b), ended_words(s.ended())), (vec![32.2], None));
    // ... and 100.3 − 100 is 0.29999999999999716, a refresh threshold of 0.3 reached.
    let mut s = chaser(OrderEmulationChaseConfig { refresh_threshold: 0.3, ..config() });
    let mut b = on_grid(Some(0.1), None, None);
    touch(&mut s, &mut b, 0, 100.0);
    touch(&mut s, &mut b, 1, 100.3);
    assert_eq!(modified(&b), vec![100.3]);
    // A real tick is never forgiven, however large the cap is against it (a slack of 1e-9 of the cap forgave 2e-9
    // here): on a 1e-9 grid one tick past a max_chase of 2 stops the chaser ...
    let mut s = chaser(OrderEmulationChaseConfig { max_chase: Some(2.0), ..config() });
    let mut b = on_grid(Some(1e-9), None, None);
    touch(&mut s, &mut b, 0, 100.0);
    touch(&mut s, &mut b, 1, 102.000_000_001);
    assert!(b.modified.is_empty(), "one tick past max_chase never goes out");
    assert!(
        ended_words(s.ended()).is_some_and(|why| why.contains("max_chase")),
        "{:?}",
        ended_words(s.ended())
    );
    // ... and one tick short of a threshold of 2 holds the child.
    let mut s = chaser(OrderEmulationChaseConfig { refresh_threshold: 2.0, ..config() });
    let mut b = on_grid(Some(1e-9), None, None);
    touch(&mut s, &mut b, 0, 100.0);
    touch(&mut s, &mut b, 1, 101.999_999_999);
    assert!(b.modified.is_empty(), "one tick short of the threshold holds");
}

#[test]
fn the_timeout_pulls_the_child_and_stops_in_words() {
    let mut s = chaser(OrderEmulationChaseConfig { timeout_ms: Some(5_000), ..config() });
    let mut b = broker();
    touch(&mut s, &mut b, 1_000, 100.0);
    touch(&mut s, &mut b, 5_999, 100.5);
    assert!(b.cancelled.is_empty());
    b.now = 6_000;
    s.on_bar(&mut b, &flat_bar_unit_volume(6_000, 100.0));
    assert_eq!(b.cancelled, vec![id(1)], "measured from the first child");
    assert!(ended_words(s.ended()).expect("stopped").contains("timed out 5000 ms"));
    touch(&mut s, &mut b, 6_001, 99.0);
    assert_eq!(child_limits(&b).len(), 1);
}

#[test]
fn a_fill_mid_chase_shrinks_the_parent_and_the_position_counts_fills_on_fill_never_heard() {
    let (mut s, mut b) = (chaser(config()), broker());
    touch(&mut s, &mut b, 0, 100.0);
    b.pos = 0.5;
    fill(&mut s, &mut b, id(1), 0.5);
    touch(&mut s, &mut b, 1, 100.5);
    assert_eq!(modified(&b), vec![100.5], "a partly filled child moves its price alone");
    // 1.5 more filled while nobody heard it (the daemon was down): the position says so.
    b.pos = 2.0;
    touch(&mut s, &mut b, 2, 101.0);
    assert_eq!(b.cancelled, vec![id(1)], "a child left resting is pulled");
    assert_eq!(ended_words(s.ended()).as_deref(), Some("the parent is done: 2 of 2 filled"));

    // A whole fill heard on `on_fill` ends it too, with nothing left to cancel.
    let (mut s, mut b) = (chaser(config()), broker());
    touch(&mut s, &mut b, 0, 100.0);
    fill(&mut s, &mut b, id(1), 2.0);
    assert!(ended_words(s.ended()).is_some() && b.cancelled.is_empty());
}

#[test]
fn a_child_filled_short_of_the_parent_is_followed_by_one_child_for_the_rest() {
    let (mut s, mut b) = (chaser(config()), broker());
    b.ids.resume_above(id(5));
    // After a restart, a child the saved state did not hold: adopted, size unknown, so only its terminal event frees it.
    restarted(&mut s);
    hear(&mut s, &mut b, id(5), OrderEventKind::Accepted);
    touch(&mut s, &mut b, 0, 100.0);
    assert!(child_limits(&b).is_empty(), "an adopted child is re-priced, not submitted beside");
    assert_eq!(modified(&b), vec![100.0]);
    b.pos = 0.5;
    fill(&mut s, &mut b, id(5), 0.5);
    hear(&mut s, &mut b, id(5), OrderEventKind::Filled);
    assert!(ended_words(s.ended()).is_none(), "1.5 of the parent is left");
    touch(&mut s, &mut b, 1, 100.0);
    assert_eq!(child_limits(&b), vec![(LABEL.to_string(), 1, 1.5, 100.0)]);
    assert_eq!(b.ids.last(), Some(id(6)), "the mount's next id");
}

/// Each child has its own id, so an event or a fill counts only for the child it names: a late `Filled` or cancel
/// of child 5 after child 6 went out sends no third child, stops nothing, and the parent never overfills.
#[test]
fn a_late_event_of_an_older_child_neither_frees_nor_stops_the_current_one() {
    let (mut s, mut b) = (chaser(config()), broker());
    b.ids.resume_above(id(5));
    restarted(&mut s);
    hear(&mut s, &mut b, id(5), OrderEventKind::Accepted);
    touch(&mut s, &mut b, 0, 100.0);
    b.pos = 0.5;
    fill(&mut s, &mut b, id(5), 0.5);
    hear(&mut s, &mut b, id(5), OrderEventKind::Filled);
    touch(&mut s, &mut b, 1, 100.0);
    assert_eq!(child_limits(&b), vec![(LABEL.to_string(), 1, 1.5, 100.0)], "child 6, for the rest");
    hear(&mut s, &mut b, id(6), OrderEventKind::Accepted);
    // Child 5's stragglers, after child 6 went out.
    hear(&mut s, &mut b, id(5), OrderEventKind::Filled);
    hear(
        &mut s,
        &mut b,
        id(5),
        OrderEventKind::Canceled { cause: vike_model::events::CancelCause::Venue, error: None },
    );
    touch(&mut s, &mut b, 2, 100.5);
    assert_eq!(child_limits(&b).len(), 1, "no third child beside child 6");
    assert_eq!(
        b.modified.last(),
        Some(&(id(6), None, Some(100.5))),
        "child 6 is still the one chased"
    );
    assert_eq!(ended_words(s.ended()), None, "a late cancel of child 5 stops nothing");
    // Child 6 fills the rest: the parent is done at its size, never past it.
    b.pos = 2.0;
    fill(&mut s, &mut b, id(6), 1.5);
    assert_eq!(ended_words(s.ended()).as_deref(), Some("the parent is done: 2 of 2 filled"));
    assert_eq!(child_limits(&b).len(), 1);
}

#[test]
fn a_restart_restores_the_child_and_re_prices_it_instead_of_submitting_a_second() {
    let mut s = chaser(OrderEmulationChaseConfig { max_chase: Some(1.0), ..config() });
    let mut b = broker();
    touch(&mut s, &mut b, 0, 100.0);
    b.pos = 0.5;
    fill(&mut s, &mut b, id(1), 0.5);
    let saved = Strategy::<OrderBrokerMock>::save_state(&s).expect("a chaser saves its state");

    let mut after = chaser(OrderEmulationChaseConfig { max_chase: Some(1.0), ..config() });
    let mut b = OrderBrokerMock { pos: 0.5, ..broker() };
    b.ids.resume_above(id(1));
    Strategy::<OrderBrokerMock>::load_state(&mut after, &saved).expect("its own state reads");
    touch(&mut after, &mut b, 1, 100.5);
    assert!(child_limits(&b).is_empty(), "the restored child is the one live child");
    assert_eq!(b.modified, vec![(id(1), None, Some(100.5))], "re-priced under its own id");
    touch(&mut after, &mut b, 2, 101.5);
    let why = ended_words(after.ended()).expect("max chase");
    assert!(why.contains("max_chase"), "measured from the SAVED first price: {why}");
    assert!(why.contains("0.5 of 2 filled"), "{why}");
    assert_eq!(b.cancelled, vec![id(1)], "pulled by its own id");
}

/// The crash window: the state was saved BEFORE the child went out. A quote ahead of the engine's event places
/// nothing beside the child the saved state does not hold; the event adopts it.
#[test]
fn after_a_restart_a_quote_before_the_event_places_nothing_and_the_event_adopts() {
    let fresh = chaser(config());
    let saved = Strategy::<OrderBrokerMock>::save_state(&fresh).expect("saved before any child");
    let mut s = chaser(config());
    let mut b = broker();
    Strategy::<OrderBrokerMock>::load_state(&mut s, &saved).expect("its own state reads");
    touch(&mut s, &mut b, 1_000, 100.0);
    touch(&mut s, &mut b, 2_000, 100.5);
    assert_eq!(b.submits() + b.modified.len() + b.cancelled.len(), 0, "nothing goes out");
    hear(&mut s, &mut b, id(5), OrderEventKind::Accepted);
    touch(&mut s, &mut b, 3_000, 100.5);
    assert!(child_limits(&b).is_empty(), "the adopted child is the one child");
    assert_eq!(b.modified, vec![(id(5), None, Some(100.5))]);
}

/// No event within `ADOPTION_DEADLINE_MS` of the first hook: the restored child is taken as gone, pulled by its id
/// first, and the next touch rests the one child.
#[test]
fn after_a_restart_the_adoption_deadline_releases_the_slot_after_pulling_its_child() {
    let (mut s, mut b) = (chaser(config()), broker());
    touch(&mut s, &mut b, 0, 100.0);
    let saved = Strategy::<OrderBrokerMock>::save_state(&s).expect("saved with child 1 resting");
    let mut s = chaser(config());
    let mut b = broker();
    b.ids.resume_above(id(1));
    Strategy::<OrderBrokerMock>::load_state(&mut s, &saved).expect("its own state reads");
    touch(&mut s, &mut b, 1_000, 100.0);
    touch(&mut s, &mut b, 1_000 + ADOPTION_DEADLINE_MS - 1, 100.0);
    assert_eq!(b.submits() + b.cancelled.len() + b.modified.len(), 0);
    touch(&mut s, &mut b, 1_000 + ADOPTION_DEADLINE_MS, 100.0);
    assert_eq!(b.cancelled, vec![id(1)], "the child it holds is pulled, by its id");
    assert!(child_limits(&b).is_empty(), "not in the hook that pulls");
    touch(&mut s, &mut b, 1_000 + ADOPTION_DEADLINE_MS + 1, 100.0);
    assert_eq!(child_limits(&b), vec![(LABEL.to_string(), 1, 2.0, 100.0)]);
    assert_eq!(b.ids.last(), Some(id(2)));
}

#[test]
fn a_bar_run_is_refused_in_words_and_places_nothing() {
    let (mut s, mut b) = (chaser(config()), broker());
    assert_eq!(ended_words(s.ended()), None, "nothing seen yet");
    for ts in 0..3 {
        s.on_bar(&mut b, &flat_bar_unit_volume(ts, 100.0));
    }
    let bar_run = Box::new(RefusalOrderEmulation::BarRun);
    assert_eq!(s.ended(), Some(OrderEmulationEnded::Stopped { why: bar_run }));
    assert_eq!(
        ended_words(s.ended()).as_deref(),
        Some(
            "this execution algorithm follows the book, and a bar has no book: run it on a tick or L2 lane"
        ),
        "the words it refused a bar run in before it was typed"
    );
    assert_eq!(b.submits() + b.modified.len() + b.cancelled.len(), 0);
    touch(&mut s, &mut b, 3, 100.0);
    assert_eq!(ended_words(s.ended()), None, "a quote is a book to follow");
    assert_eq!(child_limits(&b).len(), 1);
}

#[test]
fn terms_that_cannot_run_are_refused_in_words_and_place_nothing() {
    let mut s = OrderEmulationChase::new(OrderEmulationChaseConfig { qty: 0.0, ..config() });
    assert!(
        ended_words(s.ended()).is_some_and(|w| w.contains("size 0")),
        "{:?}",
        ended_words(s.ended())
    );
    let mut b = broker();
    touch(&mut s, &mut b, 0, 100.0);
    assert_eq!(b.submits(), 0);
}

/// The live core's deadline (`i64::MAX`): a restored slot never gives its child up, so nothing is
/// cancelled and nothing is placed beside it, however long the engine names nothing.
#[test]
fn with_no_adoption_deadline_a_restored_slot_never_cancels_and_never_places() {
    let mut s = chaser(config()).adoption_deadline(i64::MAX);
    let mut b = broker();
    restarted(&mut s);
    for now in [1_000, 1_000 + ADOPTION_DEADLINE_MS, i64::MAX / 2] {
        touch(&mut s, &mut b, now, 100.0);
    }
    assert_eq!(b.submits() + b.modified.len() + b.cancelled.len(), 0);
    hear(&mut s, &mut b, id(5), OrderEventKind::Accepted);
    touch(&mut s, &mut b, i64::MAX / 2 + 1, 100.5);
    assert_eq!(
        (child_limits(&b).len(), modified(&b)),
        (0, vec![100.5]),
        "the named child is re-priced"
    );
}

/// **A saved state that does not read ENDS the chaser** instead of chasing again from a state it does
/// not have: under the live core's deadline too, nothing is placed or re-priced. It holds no child's id, so it
/// pulls nothing until the engine names one, and then pulls that child, once.
#[test]
fn a_saved_state_that_does_not_read_ends_the_chaser_and_pulls_the_child_the_engine_names() {
    let mut s = chaser(config()).adoption_deadline(i64::MAX);
    let mut b = broker();
    let refused = Strategy::<OrderBrokerMock>::load_state(
        &mut s,
        &vike_model::StrategyState::from_json_value(&serde_json::json!("not a saved progress")),
    )
    .expect_err("a state that does not read is refused");
    assert_eq!(
        ended_words(s.ended()).as_deref(),
        Some(refused.reason()),
        "ended at the restore, in the refusal's words"
    );
    touch(&mut s, &mut b, 1_000, 100.0);
    assert!(b.cancelled.is_empty(), "no id to pull by");
    hear(&mut s, &mut b, id(5), OrderEventKind::Accepted);
    touch(&mut s, &mut b, 2_000, 100.5);
    touch(&mut s, &mut b, 3_000, 101.0);
    assert_eq!(b.cancelled, vec![id(5)], "the child the engine named is pulled, once");
    assert_eq!(b.submits() + b.modified.len(), 0, "no child is placed or re-priced");
}

/// Each stop's number in a saved state: the saved format, for good. A number here NEVER changes; a new stop takes the
/// next one (the match does not compile until it has one).
fn place(stop: &OrderEmulationChaseStop) -> u64 {
    use OrderEmulationChaseStop as S;
    match stop {
        S::Done { .. } => 0,
        S::TimedOut { .. } => 1,
        S::PastMaxChase { .. } => 2,
        S::LeftUnderMinimum { .. } => 3,
        S::ChildRejected { .. } => 4,
        S::ChildDenied { .. } => 5,
        S::ChildPulled { .. } => 6,
        S::StateUnread { .. } => 7,
        S::SavedInWords => 8,
    }
}

/// **Every stop is saved as its NUMBER, and a state a build before saved by the stop's NAME reads as the same stop**
/// (the owner's «do» of 2026-12-20: a strategy's state carries numbers; nothing is migrated). The shared pin is
/// `saved_stops_are_numbers_and_their_names_still_read`; each row's document is what that build wrote, by hand.
#[test]
fn every_stop_is_saved_as_its_number_and_one_saved_by_its_name_reads_as_the_same_stop() {
    use OrderEmulationChaseStop as S;
    use serde_json::json;
    let error =
        || OrderEmulationSliceError(vike_model::RefusalOrder::VenueRefused.error_code().into());
    let numbers = StrategyState::of(&error()).expect("encodes").to_json_value().expect("msgpack");
    let under = OrderEmulationUnderMinimum::Size { qty: 0.5, min_qty: 0.75 };
    let past = S::PastMaxChase {
        max: 1.0,
        price: 101.5,
        against: 1.5,
        first: 100.0,
        filled: 0.0,
        qty: 2.0,
    };
    let past_named = json!({ "past_max_chase": {
        "max": 1.0, "price": 101.5, "against": 1.5, "first": 100.0, "filled": 0.0, "qty": 2.0,
    } });
    let left_named = json!({ "left_under_minimum": {
        "under": { "size": { "qty": 0.5, "min_qty": 0.75 } }, "filled": 1.5, "qty": 2.0,
    } });
    // Its `under` saves its own number now (TYP-1 part 2); the row above is what a build before wrote.
    let left_now =
        json!({ "under": [0, { "qty": 0.5, "min_qty": 0.75 }], "filled": 1.5, "qty": 2.0 });
    let refused = |name: &str| json!({ name: { "error": numbers, "filled": 0.0, "qty": 2.0 } });
    let every = vec![
        (S::Done { filled: 2.0, qty: 2.0 }, json!({ "done": { "filled": 2.0, "qty": 2.0 } })),
        (
            S::TimedOut { limit_ms: 5_000, filled: 0.5, qty: 2.0 },
            json!({ "timed_out": { "limit_ms": 5_000, "filled": 0.5, "qty": 2.0 } }),
        ),
        (past, past_named),
        (S::LeftUnderMinimum { under, filled: 1.5, qty: 2.0 }, left_named),
        (S::ChildRejected { error: error(), filled: 0.0, qty: 2.0 }, refused("child_rejected")),
        (S::ChildDenied { error: error(), filled: 0.0, qty: 2.0 }, refused("child_denied")),
        (
            S::ChildPulled { filled: 0.5, qty: 2.0 },
            json!({ "child_pulled": { "filled": 0.5, "qty": 2.0 } }),
        ),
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
    assert!(every.iter().map(|row| row.0).eq(0..9), "every stop, each at its own number");
    saved_stops_are_numbers_and_their_names_still_read(
        "ended",
        |stop| OrderEmulationChaseState {
            ended: Some(stop),
            ..OrderEmulationChaseState::default()
        },
        every,
    );
}

/// **A stop this build does not know does not read, and the chaser ENDS as with any state that does not read** (no
/// panic, and never a chaser at work again): a number past the last stop's, a named stop this build does not
/// declare, a stop's number without its figures. Words that name no stop are, as ever, a stop saved before it was
/// typed: `OrderEmulationChaseStop::SavedInWords`, which stays stopped.
#[test]
fn a_stop_this_build_does_not_know_does_not_read_and_ends_the_chaser() {
    use serde_json::json;
    let working = StrategyState::of(&OrderEmulationChaseState::default()).expect("encodes");
    let working = working.to_json_value().expect("msgpack");
    let restore = |ended: &serde_json::Value| {
        let mut document = working.clone();
        document["ended"] = ended.clone();
        let mut y = chaser(config());
        let state = StrategyState::from_json_value(&document);
        let read = Strategy::<OrderBrokerMock>::load_state(&mut y, &state);
        (y, read.is_ok())
    };
    let figures = json!({ "filled": 0.0, "qty": 2.0 });
    for unknown in [
        json!(9),
        json!([9, figures]),
        json!({ "a_stop_of_a_newer_build": figures }),
        json!(0),
        json!([0]),
    ] {
        let (mut y, read) = restore(&unknown);
        assert!(!read, "{unknown} does not read");
        let ended = &y.p.ended;
        assert!(matches!(ended, Some(OrderEmulationChaseStop::StateUnread { .. })), "{ended:?}");
        let mut b = OrderBrokerMock { now: ADOPTION_DEADLINE_MS * 2, ..broker() };
        touch(&mut y, &mut b, ADOPTION_DEADLINE_MS * 2 + 1, 100.0);
        assert_eq!(b.submits() + b.modified.len(), 0, "{unknown}: it places nothing");
    }
    let (y, read) = restore(&json!("a_stop_of_a_newer_build"));
    assert!(read, "words read");
    assert_eq!(y.p.ended, Some(OrderEmulationChaseStop::SavedInWords), "as a stop saved in words");
}

/// **A chaser's stop is saved TYPED, and one saved in words before still stops it**: the timeout's stop goes through the
/// journal's document as its number and figures and reads back as itself; a stop saved in words (the free text before
/// it was typed) reads as `OrderEmulationChaseStop::SavedInWords` (its words dropped, the owner's Q1), so the restored
/// chaser places nothing.
#[test]
fn a_stop_saved_in_words_before_it_was_typed_reads_and_still_stops_the_chaser() {
    let mut s = chaser(OrderEmulationChaseConfig { timeout_ms: Some(5_000), ..config() });
    let mut b = broker();
    touch(&mut s, &mut b, 1_000, 100.0);
    touch(&mut s, &mut b, 6_000, 100.0);
    let stop = OrderEmulationChaseStop::TimedOut { limit_ms: 5_000, filled: 0.0, qty: 2.0 };
    assert_eq!(s.p.ended, Some(stop.clone()));
    assert_eq!(s.ended(), Some(OrderEmulationEnded::ChaseStopped { stop: Box::new(stop.clone()) }));
    let saved = Strategy::<OrderBrokerMock>::save_state(&s).expect("state");
    let document = saved.to_json_value().expect("msgpack");
    let figures = serde_json::json!({ "limit_ms": 5_000, "filled": 0.0, "qty": 2.0 });
    assert_eq!(document["ended"], serde_json::json!([1, figures]), "its number and figures");
    let restore = |document: &serde_json::Value| {
        let mut y = chaser(config());
        let state = vike_model::StrategyState::from_json_value(document);
        Strategy::<OrderBrokerMock>::load_state(&mut y, &state).expect("its state reads");
        y
    };
    assert_eq!(restore(&document).p.ended, s.p.ended, "a typed stop reads back as itself");
    let mut words = document.clone();
    words["ended"] = serde_json::json!("timed out 5000 ms after the first child: 0 of 2 filled");
    let mut z = restore(&words);
    assert_eq!(z.p.ended, Some(OrderEmulationChaseStop::SavedInWords));
    let mut b2 = OrderBrokerMock { now: ADOPTION_DEADLINE_MS * 2, ..broker() };
    for now in 1..4 {
        touch(&mut z, &mut b2, ADOPTION_DEADLINE_MS * 2 + now, 100.0);
    }
    assert_eq!(b2.submits() + b2.modified.len(), 0, "an old stop still stops it");
}

#[test]
fn a_child_the_venue_ends_stops_the_chaser_in_words_rather_than_resubmitting() {
    let (mut s, mut b) = (chaser(config()), broker());
    touch(&mut s, &mut b, 0, 100.0);
    let min_notional = vike_errors::ErrorCode::new(
        vike_errors::ErrorId(1),
        &[vike_errors::ParamValue::text("min notional")],
    )
    .expect("one param");
    let rejected = OrderEventKind::Rejected {
        error: vike_errors::NestedError::new(min_notional),
        cause: None,
    };
    hear(&mut s, &mut b, id(1), rejected);
    let why = ended_words(s.ended()).expect("stopped");
    assert!(why.contains("the venue refused its child") && why.contains("0 of 2 filled"), "{why}");
    assert!(
        matches!(
            s.p.ended,
            Some(OrderEmulationChaseStop::ChildRejected { filled: 0.0, qty: 2.0, .. })
        ),
        "the stop keeps the event's error, typed: {:?}",
        s.p.ended
    );
    touch(&mut s, &mut b, 1, 100.5);
    assert_eq!(
        (child_limits(&b).len(), b.cancelled.len()),
        (1, 0),
        "no second child, nothing to pull"
    );
}
