//! (2c) A restored opening arm waits for its account's first pass (decision 0246's amendment of 2026-12-20).

use super::*;
use vike_order_sessions::OrderSessions;

// ── (2c) a RESTORED OPENING arm waits for its account's first pass (decision 0246's amendment of 2026-12-20) ────────

/// [`restored`] with a plain arm judged on ticks (`CoreConfig::conditionals_on_ticks`: a plain arm keeps its bar-close
/// law otherwise).
fn restored_on_ticks(
    arms: Vec<vike_journal::JournalSnapshotOrderEmulationArm>,
    position: f64,
) -> Core {
    let config = CoreConfig {
        order_emulation_arms: arms,
        conditionals_on_ticks: true,
        ..CoreConfig::default()
    };
    let mut c =
        core_of(engine_on(V, SYM, RecordingClient::<OrderSessions>::default()), Vec::new(), config);
    set_position(&mut c, 0, position);
    c
}

/// The account's first pass is owed, as the root says it at the start.
fn owe(c: &mut Core) {
    let route_key = vike_execution::testing::account_key(V.word());
    c.note_trading_status_fact(vike_execution::TradingStatusFact::FirstBalancePending {
        route_key,
    });
}

/// **THE ENTRY CASE (D3).** A restored BUY stop on a flat book whose account owes its first reconcile pass is held where
/// the wait begins, with no lapse: crossings fire nothing, the arm rests, the first is kept and said ONCE. A pass whose
/// balance read failed ends no wait and fires nothing; the pass that ends the wait fires the crossing it kept, an opening
/// market judged on the book that pass adopted the venue's orders into, once.
#[test]
fn a_restored_entry_stop_crossed_while_down_waits_for_the_first_pass_and_fires_then() {
    let mut c = restored_on_ticks(vec![plain_arm("e0", 1, 2.0, 105.0)], 0.0);
    owe(&mut c);
    let end = c.stop_hold("e0").map(|h| h.end);
    assert_eq!(end, Some(OrderEmulationStopWaitEnd::Pass), "the wait holds it, with no lapse");
    c.hot.engine.now_ms = 1_000;
    for (px, ts) in [(106.0, 1), (107.0, 2), (108.0, 3)] {
        tick(&mut c, px, ts);
    }
    assert_eq!((sent(&c), armed(&c)), (0, 1), "held, and still armed: {:?}", c.hot.recent);
    assert_eq!(
        says(&c, NoteCoreHeldStopId::EntryWaitsFirstPass),
        1,
        "said once: {:?}",
        c.hot.recent
    );

    c.reconcile_reports(ReconcileReports { balance_failed: true, ..pass(None) });
    assert_eq!(sent(&c), 0, "a pass whose balance read failed ends no wait");
    assert!(c.stop_hold("e0").is_some());

    c.reconcile_reports(pass(None));
    let out = &c.hot.engine.client.submissions;
    assert_eq!(
        out.len(),
        1,
        "the pass that ends the wait fires the kept crossing: {:?}",
        c.hot.recent
    );
    assert_eq!(
        (out[0].side, out[0].qty, out[0].reduce_only),
        (1, 2.0, false),
        "the opening it armed"
    );
    assert!(c.cold.stop_holds.is_empty());
    tick(&mut c, 109.0, 4);
    assert_eq!(sent(&c), 1, "spent: nothing fires twice");
}

/// **No lapse for an entry, the lapse for a stop (the owner's В4).** Both restored over a long of 2 while the pass is
/// owed: the reduce-only stop's hold lapses at `RESTORED_STOP_HOLD_MS` as ever, the entry's never does (a sweep a
/// hundred windows later still holds it, and a crossing then still fires nothing), so nothing leaves unjudged.
#[test]
fn a_restored_entry_stop_never_lapses_while_the_pass_is_owed() {
    let arms = vec![plain_arm("e0", 1, 2.0, 105.0), snap_arm("r0", None, 5.0, 95.0)];
    let mut c = restored_on_ticks(arms, 2.0);
    owe(&mut c);
    let end = c.stop_hold("r0").map(|h| h.end);
    assert_eq!(end, Some(OrderEmulationStopWaitEnd::PassOrLapse), "the stop's hold lapses");
    c.sweep_core_held_stops(1_000);
    c.hot.engine.now_ms = 2_000;
    tick(&mut c, 106.0, 1); // crosses the entry only
    c.sweep_core_held_stops(1_000 + RESTORED_STOP_HOLD_MS);
    assert!(c.stop_hold("r0").is_none(), "the reduce-only stop's hold lapsed: {:?}", c.hot.recent);
    assert_eq!(says(&c, NoteCoreHeldStopId::HoldsLapsed), 1);
    c.sweep_core_held_stops(1_000 + 100 * RESTORED_STOP_HOLD_MS);
    assert!(c.stop_hold("e0").is_some(), "the entry's hold never lapses");
    c.hot.engine.now_ms = 1_000 + 100 * RESTORED_STOP_HOLD_MS;
    tick(&mut c, 107.0, 2);
    assert_eq!(sent(&c), 0, "still held: {:?}", c.hot.recent);
}

/// **What the window does not hold.** With no pass owed (paper, reconcile off) a restored entry is not held and fires
/// at its crossing; while it is owed, a restored plain SELL the long covers is held but its fire is a close, which
/// goes at once.
#[test]
fn a_restored_arm_fires_at_once_where_no_pass_is_owed_or_when_its_fire_closes() {
    let mut c = restored_on_ticks(vec![plain_arm("e0", 1, 2.0, 105.0)], 0.0);
    assert!(c.stop_hold("e0").is_none(), "no wait, no hold");
    tick(&mut c, 106.0, 1);
    assert_eq!(sent(&c), 1, "it fires as ever: {:?}", c.hot.recent);

    let mut c = restored_on_ticks(vec![plain_arm("x0", -1, 2.0, 95.0)], 2.0);
    owe(&mut c);
    assert!(c.stop_hold("x0").is_some(), "held: what its fire does is judged at the fire");
    tick(&mut c, 94.0, 1);
    let out = &c.hot.engine.client.submissions;
    assert_eq!(out.len(), 1, "the long covers it: a close goes: {:?}", c.hot.recent);
    assert_eq!((out[0].side, out[0].qty), (-1, 2.0));
    assert!(c.cold.stop_holds.is_empty());
}

/// **A DUST REMAINDER IS NO CLOSE** (the one dust boundary of the reduce-only laws,
/// `vike_model::POSITION_TOLERANCE`): while the pass is owed, a restored plain SELL of 1e-13 over a long
/// of 5e-13 does not go at once as a close, because what is left to close is dust (`reduce_only_room` is none). Its
/// crossing is held, said once, and nothing is sent. On IG.
#[test]
fn a_restored_arm_over_a_dust_remainder_is_held_not_sent_as_a_close() {
    const IG: Venue = Venue::Ig;
    let mut arm = plain_arm("d0", -1, 1e-13, 95.0);
    arm.terms.venue = IG;
    let config = CoreConfig {
        order_emulation_arms: vec![arm],
        conditionals_on_ticks: true,
        ..CoreConfig::default()
    };
    let mut c = core_of(
        engine_on(IG, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    );
    let book = (vike_model::InstrumentKey::new(IG, SYM), PositionSide::Both);
    let long = PositionEntry { size: 5e-13, average_price: 100.0, ..Default::default() };
    c.hot.engine.account.positions.insert(book, long);
    let route_key = vike_execution::testing::account_key(IG.word());
    c.note_trading_status_fact(vike_execution::TradingStatusFact::FirstBalancePending {
        route_key,
    });
    let end = c.stop_hold("d0").map(|h| h.end);
    assert_eq!(end, Some(OrderEmulationStopWaitEnd::Pass), "the wait holds it");
    c.hot.engine.now_ms = 1_000;

    c.fire_conditionals_at_price(IG.word(), SYM, 94.0, 1);

    assert_eq!((sent(&c), armed(&c)), (0, 1), "held, and still armed: {:?}", c.hot.recent);
    assert!(c.stop_hold("d0").is_some(), "the hold stands: {:?}", c.hot.recent);
    assert_eq!(
        says(&c, NoteCoreHeldStopId::EntryWaitsFirstPass),
        1,
        "said once: {:?}",
        c.hot.recent
    );
}
