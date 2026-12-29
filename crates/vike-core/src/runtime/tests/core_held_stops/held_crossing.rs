//! (2b) A crossing the hold held back fires the moment the hold ends, judged on the held prices.

use super::*;
use vike_order_sessions::OrderSessions;

/// The note of stop `r0`'s fire at `trigger`: its capped SELL 2 market went out as the order `c` sent first, and
/// rests.
fn r0_fired(c: &Core, trigger: f64) -> NoteCoreHeldStopArm {
    let order =
        vike_order_sessions::test_support::name(c.hot.engine.client.submissions[0].order_client_id);
    let (venue, symbol, sent) = (V, SYM.into(), vike_errors::List::texts([order]));
    let (arm, side, qty) = (oid("r0"), "SELL", 2.0);
    NoteCoreHeldStopArm::FiredSpent { arm, trigger, side, qty, venue, symbol, sent }
}

// ── (2b) a crossing the hold held back fires the moment the hold ends (decision 0199, ruling Б of 2026-12-09) ──────

/// A restored core-held SELL arm with `order`'s terms (as a `Snapshot` carries it), over a position of 2.
fn restored_order(order: &vike_model::OrderResting) -> Core {
    let terms = vike_journal::OrderEmulationRecord::of_arm(V, SYM.into(), order, None, true);
    let arm = vike_journal::JournalSnapshotOrderEmulationArm {
        arm_id: vike_order_sessions::test_support::key("r0"),
        terms,
        route_key: None,
        mount_id: None,
    };
    restored(vec![arm], 2.0)
}

/// The held `prices` (one tick each; none may fire), then the account's first pass, which must send the ONE close
/// the first held crossing decided: a capped, reduce-only market. The note names the crossing's price.
fn held_ticks_then_the_pass_fires(c: &mut Core, prices: &[f64], crossed_at: f64) {
    for (i, &px) in prices.iter().enumerate() {
        tick(c, px, i as i64 + 1);
    }
    assert_eq!(sent(c), 0, "held: nothing fired before the pass");
    assert_eq!(armed(c), 1, "…and the arm still rests");
    c.reconcile_reports(pass(None));
    let out = &c.hot.engine.client.submissions;
    assert_eq!(
        out.len(),
        1,
        "the crossing it held fires the moment the pass lands: {:?}",
        c.hot.recent
    );
    assert_eq!(
        (out[0].side, out[0].qty, out[0].reduce_only, &out[0].order_type),
        (-1, 2.0, true, &OrderType::Market),
        "capped to the book, reduce-only, a market at the price then"
    );
    assert_eq!(armed(c), 0, "spent at the fire");
    let fired = r0_fired(c, crossed_at);
    let said = said_notes(c, &[fired.id().word()]);
    assert_eq!(
        said,
        [fired.error_code()],
        "the FIRST held crossing is what fired: {:?}",
        c.hot.recent
    );
}

/// THE OWNER'S EXAMPLE. Sell stop 95, a held tick at 94.6, then the price comes back above 95 before the pass: the pass
/// fires it right then, at the price as it stands. It does not wait for the next crossing, which may never come.
#[test]
fn a_held_crossing_fires_the_moment_the_pass_lands_though_the_price_came_back() {
    let mut c = restored(vec![snap_arm("r0", None, 5.0, 95.0)], 2.0);
    held_ticks_then_the_pass_fires(&mut c, &[94.6, 95.3], 94.6);
    assert!(c.cold.stop_holds.is_empty());
    tick(&mut c, 93.9, 9);
    assert_eq!(sent(&c), 1, "the next crossing finds nothing armed: it fired once");
}

/// A held crossing whose position the pass shows GONE (it booked the close that landed while the node was down) sends
/// NOTHING: the fire is capped to the book as the pass left it, and the stop is cleared, journaled as a disarm.
#[test]
fn a_held_crossing_whose_position_the_pass_found_gone_sends_nothing_and_clears_the_stop() {
    let mut c = restored(vec![snap_arm("r0", None, 5.0, 95.0)], 2.0);
    tick(&mut c, 94.6, 1); // held
    set_position(&mut c, 0, 0.0); // what the pass folded
    c.reconcile_reports(pass(None));

    assert_eq!(sent(&c), 0, "nothing fires against a position that is gone");
    assert_eq!(armed(&c), 0, "…and the stop is cleared");
    assert!(
        c.cold.emulated.cond_engine.is_empty() && c.rare & RARE_TICK_CONDITIONALS == 0,
        "the side record and the lane went with it"
    );
    // the fire names the held crossing's price
    let (arm, venue, symbol, trigger) = (oid("r0"), V, SYM.into(), 94.6);
    let dropped = NoteCoreHeldStopArm::FireDroppedNoPosition { arm, venue, symbol, trigger };
    let either = [dropped.id().word(), NoteCoreHeldStopArmId::FireDroppedClosesCover.word()];
    assert_eq!(said_notes(&c, &either), [dropped.error_code()], "said by name: {:?}", c.hot.recent);
    set_position(&mut c, 0, 3.0);
    tick(&mut c, 94.0, 2);
    assert_eq!(sent(&c), 0, "a later position is not closed by it");
}

/// The LAPSE is a hold's end too: the sweep that finds the window run out fires the crossing it held, though the price
/// came back.
#[test]
fn a_held_crossing_fires_when_the_hold_lapses() {
    let mut c = restored(vec![snap_arm("r0", None, 5.0, 95.0)], 2.0);
    c.sweep_core_held_stops(1_000); // the lapse clock starts
    c.hot.engine.now_ms = 2_000;
    tick(&mut c, 94.6, 1); // held
    tick(&mut c, 95.3, 2); // back above
    c.sweep_core_held_stops(1_000 + RESTORED_STOP_HOLD_MS - 1);
    assert_eq!(sent(&c), 0, "inside the window");

    c.sweep_core_held_stops(1_000 + RESTORED_STOP_HOLD_MS);
    let swept = says(&c, NoteCoreHeldStopId::HoldsLapsed);
    assert_eq!((swept, lapsed(&c)), (1, 1), "{:?}", c.hot.recent);
    let out = &c.hot.engine.client.submissions;
    assert_eq!(out.len(), 1, "the window ran out: the crossing it held fires now");
    assert_eq!((out[0].qty, out[0].reduce_only), (2.0, true));
}

/// A held stop the RESTORE WALK found crossed while the node was down (R28's `CoreConfig::restored_crossed_arms`,
/// seated in its book; the owner's ruling of 2026-12-09) counts as crossed while held: its hold keeps the walk's
/// crossing from the restore, so the pass fires it though no live price came, and the book's crossing goes with it.
#[test]
fn a_held_stop_the_restore_walk_found_crossed_fires_at_the_pass_without_a_price() {
    let snap = snap_arm("r0", None, 5.0, 95.0);
    let fire = crate::emulator::OrderEmulationFire {
        arm: crate::emulator::arm_key("r0"), // the restore re-keys it under the core's sessions
        side: -1,
        qty: 5.0,
        trigger_price: 94.2,
        limit: None,
        armed: crate::emulator::OrderEmulationArm::from_record(&snap.terms).expect("a stop"),
    };
    let mut c = core_of(
        engine_on(V, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig {
            order_emulation_arms: vec![snap],
            restored_crossed_arms: vec![(vike_order_sessions::test_support::key("r0"), fire)],
            ..CoreConfig::default()
        },
    );
    set_position(&mut c, 0, 2.0);
    let arm = vike_order_sessions::test_support::key("r0");
    assert!(
        c.stop_hold("r0").and_then(|h| h.crossed).is_some_and(|f| f.arm == arm),
        "the hold keeps the walk's crossing from the restore"
    );
    // the first live price is a closed bar nowhere near the stop: its check fires the walk's crossing, the hold puts
    // it back, and the crossing it already keeps stands (a bar's own crossing would not be kept)
    c.fire_conditionals_bar(V.word(), SYM, &vike_model::one_price_bar(0, 100.0));
    assert_eq!((sent(&c), armed(&c)), (0, 1), "held: {:?}", c.hot.recent);
    c.reconcile_reports(pass(None));

    let out = &c.hot.engine.client.submissions;
    assert_eq!(
        out.len(),
        1,
        "the walk's crossing fires the moment the pass lands: {:?}",
        c.hot.recent
    );
    assert_eq!(
        (out[0].side, out[0].qty, out[0].reduce_only, &out[0].order_type),
        (-1, 2.0, true, &OrderType::Market),
        "capped to the book, reduce-only, a market at the price then"
    );
    let fired = r0_fired(&c, 94.2);
    assert_eq!(said_notes(&c, &[fired.id().word()]), [fired.error_code()], "{:?}", c.hot.recent);
    assert_eq!(armed(&c), 0, "spent");
    assert!(
        c.cold.emulated.order_emulation_arms.values().all(|b| b.crossing(arm).is_none()),
        "the book's crossing left with the arm, so no later price fires it again"
    );
    tick(&mut c, 94.0, 2_000);
    assert_eq!(sent(&c), 1, "nothing fires twice: {:?}", c.hot.recent);
}

/// A TRAILING arm is judged on the held prices with the terms it had while held: a held tick that does not cross ratchets
/// its extreme in place, exactly as an unheld one (judged against the extreme of the ticks before it, then the extreme
/// moves to it: no lookahead). Restored at extreme 100 (stop 95): 103 ratchets it (stop 98), so 97.5 crosses (it would
/// not cross the restored 95); the later 110 ratchets the arm put back, and the pass still fires the FIRST crossing.
#[test]
fn a_held_trailing_stop_ratchets_on_the_held_prices_and_its_first_crossing_fires_at_the_pass() {
    let mut o = vike_model::OrderResting::new(vike_model::OrderKind::Trailing, -1, 5.0);
    o.trail = Some(5.0);
    o.extreme = Some(100.0);
    let mut c = restored_order(&o);
    tick(&mut c, 103.0, 1);
    assert_eq!(c.core_held_stop_views()[0].trigger_price, 98.0, "a held price ratchets it");
    held_ticks_then_the_pass_fires(&mut c, &[97.5, 110.0], 97.5);
}

/// An ADJUSTABLE stop adjusts on a held price as on any: 95, becoming 100 once the price reaches 105. The held 106
/// adjusts it, 99.5 crosses the 100 (not the 95 it was restored as), and the pass fires that crossing.
#[test]
fn a_held_adjustable_stop_adjusts_on_the_held_prices_and_its_crossing_fires_at_the_pass() {
    let mut o = vike_model::OrderResting::new(vike_model::OrderKind::Stop, -1, 5.0);
    o.price = Some(95.0);
    o.adjust = Some(Box::new(vike_model::OrderStopAdjust {
        at: 105.0,
        to: vike_model::OrderStopAdjustTo::Stop { stop: 100.0 },
    }));
    let mut c = restored_order(&o);
    tick(&mut c, 106.0, 1);
    assert_eq!(c.core_held_stop_views()[0].trigger_price, 100.0, "a held price adjusts it");
    held_ticks_then_the_pass_fires(&mut c, &[99.5, 101.0], 99.5);
}

/// An ACTIVATION arm (trail 5 from 110) activates on a held price as on any: 108 does not reach the level, 112 does
/// (stop 107), 106.5 crosses it, and the pass fires that crossing though the price is back at 108.
#[test]
fn a_held_activation_arm_activates_on_the_held_prices_and_its_crossing_fires_at_the_pass() {
    let mut o = vike_model::OrderResting::new(vike_model::OrderKind::Trailing, -1, 5.0);
    o.trail = Some(5.0);
    o.activation = Some(110.0);
    let mut c = restored_order(&o);
    tick(&mut c, 108.0, 1);
    tick(&mut c, 112.0, 2);
    assert_eq!(c.core_held_stop_views()[0].trigger_price, 107.0, "a held price activated it");
    held_ticks_then_the_pass_fires(&mut c, &[106.5, 108.0], 106.5);
}

/// **The catch-up never judges a price from before the hold.** A CLOSED BAR's crossing is put back and not caught up:
/// the first bar to close after a restart opened before it, and its OHLC cannot say whether its low printed while
/// nothing watched. It is held as before, and the first crossing after the pass fires it.
#[test]
fn a_closed_bars_crossing_inside_the_hold_is_not_caught_up() {
    let mut c = restored(vec![snap_arm("r0", None, 5.0, 95.0)], 2.0);
    let mut bar = vike_model::one_price_bar(0, 96.0);
    (bar.high, bar.low) = (97.0, 94.0);
    c.fire_conditionals_bar(V.word(), SYM, &bar);
    assert_eq!((sent(&c), armed(&c)), (0, 1), "held");

    c.reconcile_reports(pass(None));
    assert_eq!(sent(&c), 0, "a bar's crossing is not fired at the pass");
    tick(&mut c, 94.0, 1);
    assert_eq!(sent(&c), 1, "the first crossing after the pass fires");
}
