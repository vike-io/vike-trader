//! The listing, the clock and the engine's grid of the core-held stops.

use super::*;
use vike_order_sessions::OrderSessions;

// ── the listing ────────────────────────────────────────────────────────────────────────────────

/// The snapshot carries the core-held stops with their account, terms, hold and count, and never a strategy's arm;
/// a node with none publishes an empty list.
#[test]
fn the_published_snapshot_lists_the_core_held_stops_and_only_those() {
    let mut c = core(2.0);
    assert!(c.core_held_stop_views().is_empty());
    c.publish_guarded();
    assert!(c.cold.snapshot.load().core_held_stops.is_empty());

    let id = arm(&mut c, 5.0, 95.0, 0);
    c.apply_intent(
        OrderIntent::ArmConditional(ConditionalIntent {
            venue: V,
            symbol: SYM.into(),
            side: -1,
            qty: 1.0,
            price: Some(90.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        1,
    );
    c.publish_guarded();

    let listed = c.cold.snapshot.load().core_held_stops.clone();
    assert_eq!(
        listed,
        vec![vike_execution::OrderEmulationStopView {
            arm_id: vike_order_sessions::test_support::key(&id),
            venue: V,
            symbol: SYM.into(),
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(V),
            side: -1,
            qty: 5.0,
            trigger_price: 95.0,
            held: false,
            rearms: 0,
            order_client_id: None,
        }]
    );
}

// ── the clock ──────────────────────────────────────────────────────────────────────────────────

/// The sweep is a timer arm of the stuck-order clock: nothing before its first tick, the clear at it.
#[test]
fn the_stuck_order_clock_runs_the_sweep() {
    let mut c = core_of(
        engine_on(V, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig { submit_ack_timeout: Some(Duration::from_secs(30)), ..CoreConfig::default() },
    );
    set_position(&mut c, 0, 2.0);
    arm(&mut c, 2.0, 95.0, 0);
    c.arm_boundary_timers(0);
    set_position(&mut c, 0, 0.0);

    c.drive_due_timers(1_000);
    assert_eq!(armed(&c), 1, "the tick (15 s) has not come");

    c.drive_due_timers(20_000);
    assert_eq!(armed(&c), 0, "the clock cleared it");
}

// ── (G1) the trigger rests on its engine's grid ────────────────────────────────────────────────────

/// THE CASE (the owner's G1). The core fires a stop it holds itself, so the trigger goes on the engine's grid at
/// the arm, as the gate would send it to a venue: an operator's SELL stop at 99.995 on a 0.01 tick rests at
/// 99.99 (a stop goes away from the market), a price at the stated level fires nothing, the grid level fires
/// the close, and the arm note names the level it holds. A strategy's plain stop in the core's own book goes
/// through the same arm: a BUY stop at 100.005 rests at 100.01.
#[test]
fn a_stop_the_core_holds_rests_on_its_engines_grid() {
    let mut c = core(2.0);
    c.engine_mut(0).gate.limits.tick_size = Some(0.01);
    arm(&mut c, 2.0, 99.995, 0);
    assert_eq!(c.core_held_stop_views()[0].trigger_price, 99.99, "a sell stop goes down");
    let level = NoteCoreHeldStopTerm::Crosses { trigger: 99.99 };
    let level = vike_errors::ParamValue::error(level.error_code());
    let armed_notes = said_notes(&c, &[NoteCoreHeldStopArmId::Armed.word()]);
    let named = armed_notes.iter().filter(|n| n.params().contains(&level)).count();
    assert_eq!(named, 1, "the note names the level: {:?}", c.hot.recent);
    tick(&mut c, 99.995, 1);
    assert_eq!(sent(&c), 0, "the stated level fires nothing");
    tick(&mut c, 99.99, 2);
    assert_eq!(sent(&c), 1, "the grid level fires the close");

    c.apply_intent(
        OrderIntent::ArmConditional(ConditionalIntent {
            venue: V,
            symbol: SYM.into(),
            side: 1,
            qty: 1.0,
            price: Some(100.005),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        3,
    );
    let rested: Vec<_> =
        c.cold.emulated.order_emulation_arms.values().flat_map(|b| b.iter()).collect();
    assert_eq!(rested.len(), 1);
    assert_eq!(rested[0].1.order.price, Some(100.01), "a buy stop goes up");
}
