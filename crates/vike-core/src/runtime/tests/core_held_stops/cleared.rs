//! (4) A core-held stop whose position went away is cleared.

use super::*;

// ── (4) a stop whose position went away is CLEARED ────────────────────────────────────────────────

/// A take-profit, a strategy's exit, a liquidation or a flatten closed the position: the sweep clears the stop,
/// says so once, and the tick lane it kept on goes off. A later position on the far side is not stopped by it.
#[test]
fn a_covered_stop_is_cleared_when_another_order_closes_its_position() {
    let mut c = core(2.0);
    let id = arm(&mut c, 2.0, 95.0, 0);
    assert!(c.arm_route(&id).expect("armed").covered, "armed over a position: covered");

    c.sweep_core_held_stops(1_000);
    assert_eq!(armed(&c), 1, "the position is there: nothing to clear");

    set_position(&mut c, 0, 0.0); // closed by another order
    c.sweep_core_held_stops(2_000);

    assert_eq!(armed(&c), 0);
    assert!(
        c.cold.emulated.cond_engine.is_empty() && c.rare & RARE_TICK_CONDITIONALS == 0,
        "the side record and the lane went"
    );
    let cleared = |c: &Core| {
        says(c, NoteCoreHeldStopId::ClearedFlat) + says(c, NoteCoreHeldStopId::ClearedOtherSide)
    };
    assert_eq!(cleared(&c), 1, "said once: {:?}", c.hot.recent);
    let (venue, symbol) = (V, vike_marketdata::Symbol::new(SYM));
    let flat = NoteCoreHeldStop::ClearedFlat { id: id.as_str().into(), venue, symbol };
    assert_eq!(
        crate::runtime::test_support::said_times(&c, flat.error_code()),
        1,
        "{:?}",
        c.hot.recent
    );

    set_position(&mut c, 0, 3.0);
    tick(&mut c, 94.0, 3);
    assert_eq!(sent(&c), 0, "a later position is not closed by the cleared stop");
    c.sweep_core_held_stops(3_000);
    assert_eq!(cleared(&c), 1, "and nothing is said again");
}

/// A position that FLIPPED (the SELL stop now sits on a short) is as gone as a flat one.
#[test]
fn a_flipped_position_clears_the_stop_too() {
    let mut c = core(2.0);
    arm(&mut c, 2.0, 95.0, 0);
    set_position(&mut c, 0, -1.0);
    c.sweep_core_held_stops(1_000);
    assert_eq!(armed(&c), 0);
    assert!(says(&c, NoteCoreHeldStopId::ClearedOtherSide) > 0, "{:?}", c.hot.recent);
}

/// A stop armed on a FLAT book waits for its position (an operator may arm it before the entry fills): the sweep
/// leaves it, marks it covered when the position shows, and only then clears it when the position goes.
#[test]
fn a_stop_armed_on_a_flat_book_waits_for_its_position() {
    let mut c = core(0.0);
    let id = arm(&mut c, 2.0, 95.0, 0);
    assert!(!c.arm_route(&id).expect("armed").covered);

    c.sweep_core_held_stops(1_000);
    assert_eq!(armed(&c), 1, "flat and never covered: left alone");

    set_position(&mut c, 0, 2.0); // the entry filled
    c.sweep_core_held_stops(2_000);
    assert!(c.arm_route(&id).expect("armed").covered, "the sweep saw the position");
    assert_eq!(armed(&c), 1);

    set_position(&mut c, 0, 0.0);
    c.sweep_core_held_stops(3_000);
    assert_eq!(armed(&c), 0, "…and now that it went, the stop goes");
}

/// A position only PART closed keeps its stop (the fire caps to what is left), and a STOPPED account's stop is
/// the operator's to look at, not the sweep's to clear.
#[test]
fn a_part_closed_position_and_a_stopped_account_keep_their_stop() {
    let mut c = core(4.0);
    arm(&mut c, 4.0, 95.0, 0);
    set_position(&mut c, 0, 1.0);
    c.sweep_core_held_stops(1_000);
    assert_eq!(armed(&c), 1, "1 of 4 is still open");

    set_position(&mut c, 0, 0.0);
    c.cold.retired_engines.with(&mut c.rare, |v| v.push(0));
    c.sweep_core_held_stops(2_000);
    assert_eq!(armed(&c), 1, "a stopped account's stop is left");
}

/// A plain strategy stop (not reduce-only) is never cleared by this sweep.
#[test]
fn a_strategys_stop_is_left_to_its_strategy() {
    let mut c = core(2.0);
    c.apply_intent(
        OrderIntent::ArmConditional(ConditionalIntent {
            venue: V,
            symbol: SYM.into(),
            side: -1,
            qty: 2.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        0,
    );
    set_position(&mut c, 0, 0.0);
    c.sweep_core_held_stops(1_000);
    assert_eq!(armed(&c), 1);
    assert!(c.core_held_stop_views().is_empty(), "…and it is not listed as a core-held stop");
}
