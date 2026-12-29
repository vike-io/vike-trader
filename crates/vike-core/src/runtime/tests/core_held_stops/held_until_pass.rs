//! (2) A restored stop is held until its account's first reconcile pass, and the hold lapses when no pass comes.

use super::*;
use vike_order_sessions::OrderSessions;

// ── (2) a RESTORED stop is HELD until its account's first reconcile pass ─────────────────────────

/// THE CASE. Restored over a position of 2, the stop is crossed by a tick BEFORE its account's first pass: it
/// fires nothing, stays armed (the `Snapshot` still writes it, `cancel <id>` still disarms it), is listed `held`
/// and says so once however many ticks cross it. The pass for its account releases it, and the next crossing
/// fires the capped, reduce-only close.
#[test]
fn a_restored_stop_is_held_until_its_accounts_first_pass_and_then_fires() {
    let mut c = restored(vec![snap_arm("r0", None, 5.0, 95.0)], 2.0);
    assert!(c.stop_hold("r0").is_some(), "restore holds it");
    assert!(c.core_held_stop_views()[0].held, "…and the listing says so");

    c.hot.engine.now_ms = 1_000;
    tick(&mut c, 94.0, 1);
    tick(&mut c, 93.0, 2);
    tick(&mut c, 92.0, 3);

    assert_eq!(sent(&c), 0, "nothing fired before the pass");
    assert_eq!(armed(&c), 1, "…and the stop is still armed: a held stop is not a dropped one");
    assert!(
        c.arm_route("r0").is_some() && c.rare & RARE_TICK_CONDITIONALS != 0,
        "…with its side record and its lane"
    );
    let crossed = says(&c, NoteCoreHeldStopId::CrossedWhileHeld);
    assert_eq!(crossed, 1, "said ONCE, not per tick: {:?}", c.hot.recent);

    c.reconcile_reports(pass(None));

    assert!(c.cold.stop_holds.is_empty(), "the pass released it");
    assert_eq!(says(&c, NoteCoreHeldStopId::Released), 1, "{:?}", c.hot.recent);
    let out = &c.hot.engine.client.submissions;
    assert_eq!(out.len(), 1, "crossed while held, it fires the moment the pass lands (ruling Б)");
    assert_eq!(
        (out[0].side, out[0].qty, out[0].reduce_only),
        (-1, 2.0, true),
        "capped to the book"
    );
    tick(&mut c, 94.0, 4);
    assert_eq!(sent(&c), 1, "…once: the next crossing finds nothing armed");
}

/// The hold keeps the stop's OWN terms: it is put back with its original trigger, not the price that crossed it, a
/// held price on the safe side is no crossing, and the crossing it held is what the pass fires.
#[test]
fn a_held_back_stop_keeps_its_trigger() {
    let mut c = restored(vec![snap_arm("r0", None, 2.0, 95.0)], 2.0);
    tick(&mut c, 80.0, 1); // a gap far through the trigger, held
    let view = &c.core_held_stop_views()[0];
    assert_eq!(
        (view.trigger_price, view.qty, view.held),
        (95.0, 2.0, true),
        "the armed terms, not the gap's price"
    );

    tick(&mut c, 96.0, 2); // above the trigger: nothing
    assert_eq!(sent(&c), 0);
    c.reconcile_reports(pass(None));
    assert_eq!(sent(&c), 1, "the crossing it held fires at the pass");
}

/// Another account's pass releases nothing: each stop waits for the first pass of ITS account.
#[test]
fn only_the_pass_of_the_stops_own_account_releases_it() {
    let mut alt = engine_on(V, SYM, RecordingClient::<OrderSessions>::default());
    alt.route_key = vike_execution::testing::account_key(&format!("{V}#ALT"));
    let mut c = core_of(
        engine_on(V, SYM, RecordingClient::<OrderSessions>::default()),
        vec![(1_000.0, alt)],
        CoreConfig {
            seed_cash: 1_000.0,
            order_emulation_arms: vec![snap_arm("r0", Some(&format!("{V}#ALT")), 5.0, 95.0)],
            ..CoreConfig::default()
        },
    );
    set_position(&mut c, 1, 3.0);
    assert_eq!(c.stop_hold("r0").map(|h| h.engine), Some(1), "held on ALT's engine");

    c.reconcile_reports(pass(Some(V.word())));
    assert!(c.stop_hold("r0").is_some(), "the default account's pass is not ALT's");
    tick(&mut c, 94.0, 1);
    assert!(c.hot.extra_engines[0].1.client.submissions.is_empty(), "still held");

    c.reconcile_reports(pass(Some(&format!("{V}#ALT"))));
    assert!(c.cold.stop_holds.is_empty());
    tick(&mut c, 94.0, 2);
    let sent = &c.hot.extra_engines[0].1.client.submissions;
    assert_eq!((sent.len(), sent[0].qty), (1, 3.0), "ALT's 3 on ALT's client");
}

/// A pass that never comes must not leave the position bare for good: the hold LAPSES a window after the
/// first crossing it held back, and the stop fires against the book as it stands.
#[test]
fn a_hold_lapses_when_no_pass_comes() {
    let mut c = restored(vec![snap_arm("r0", None, 5.0, 95.0)], 2.0);
    c.hot.engine.now_ms = 10_000;
    tick(&mut c, 94.0, 1);
    assert_eq!(sent(&c), 0, "held at the first crossing");

    c.hot.engine.now_ms = 10_000 + RESTORED_STOP_HOLD_MS - 1;
    tick(&mut c, 94.0, 2);
    assert_eq!(sent(&c), 0, "still inside the window");

    c.hot.engine.now_ms = 10_000 + RESTORED_STOP_HOLD_MS;
    tick(&mut c, 94.0, 3);
    assert_eq!(sent(&c), 1, "the window is over: it fires");
    assert!(c.cold.stop_holds.is_empty());
    let one = says(&c, NoteCoreHeldStopId::HoldLapsed);
    assert_eq!((one, lapsed(&c)), (1, 1), "{:?}", c.hot.recent);
}

/// …and the window is counted from the first SWEEP after the restart, so a stop that is crossed hours later (no
/// pass ever came) is not held for a window more at the crossing.
#[test]
fn the_sweep_starts_the_lapse_clock_and_releases_the_hold_when_it_runs_out() {
    let mut c = restored(vec![snap_arm("r0", None, 5.0, 95.0)], 2.0);
    c.sweep_core_held_stops(1_000);
    assert_eq!(c.stop_hold("r0").expect("held").until, Some(1_000 + RESTORED_STOP_HOLD_MS));

    c.sweep_core_held_stops(1_000 + RESTORED_STOP_HOLD_MS - 1);
    assert!(c.stop_hold("r0").is_some(), "inside the window");

    c.sweep_core_held_stops(1_000 + RESTORED_STOP_HOLD_MS);
    assert!(c.cold.stop_holds.is_empty(), "lapsed");
    let swept = says(&c, NoteCoreHeldStopId::HoldsLapsed);
    assert_eq!((swept, lapsed(&c)), (1, 1), "{:?}", c.hot.recent);
    c.hot.engine.now_ms = 5_000_000;
    tick(&mut c, 94.0, 1);
    assert_eq!(sent(&c), 1, "a crossing after the lapse fires at once");
}

/// A stop the operator arms AFTER the restart is not held: they armed it with the book in view.
#[test]
fn a_stop_armed_after_the_restart_is_not_held() {
    let mut c = restored(vec![snap_arm("r0", None, 5.0, 90.0)], 2.0);
    let fresh = arm(&mut c, 2.0, 95.0, 1);
    assert!(c.stop_hold(&fresh).is_none() && c.stop_hold("r0").is_some());

    tick(&mut c, 94.0, 2); // crosses the new one only
    assert_eq!(sent(&c), 1, "the new stop fired");
    assert!(c.arm_route("r0").is_some(), "the restored one (90) still waits");
}
