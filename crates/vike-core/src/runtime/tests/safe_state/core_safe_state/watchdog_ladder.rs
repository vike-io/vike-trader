//! The stuck-order watchdog ladder (confirm in the grace, then reject), and its rung for an unanswered cancel or modify.

use super::*;
use crate::RefusalCoreOrder;
use vike_execution::UnansweredCommand;
use vike_order_sessions::OrderSessions;

/// Whether `error` is the advisory for an unanswered cancel.
fn is_unanswered_cancel(error: Option<&vike_errors::ErrorCode>) -> bool {
    error == Some(&RefusalCoreOrder::UnansweredCancel.error_code())
}

/// [`test_core`] with a 1 s ack timeout and a 1 s confirm grace — plain reject at 2000, extended
/// reject at 3000 — and `c1` submitted at 0, unanswered: the ladder's standard subject.
fn graced_core_with_c1() -> CoreThread<RecordingClient<OrderSessions>> {
    let mut core = test_core();
    core.hot.config.submit_ack_timeout = Some(std::time::Duration::from_millis(1000));
    core.hot.config.submit_ack_confirm_grace = std::time::Duration::from_millis(1000);
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    core
}

/// `c1`'s real terminal landing: the venue's ack (`v1`) and its fill — a slow WS ack, or the
/// adapter's REST confirm.
fn ack_and_fill_c1(core: &mut CoreThread<RecordingClient<OrderSessions>>) {
    core.hot.bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key("c1"),
            venue_order_id: Some("v1".into()),
            timestamp: 0,
        }),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::OrderFilled(OrderFilled {
            order_client_id: key("c1"),
            fill: fill_for("c1"),
            timestamp: 0,
        }),
        &mut core.hot.engine,
    );
}

/// Audit C3 ladder (genuinely-absent order, with the in-flight-confirm guard): a stuck pre-ack
/// order whose stage-1 confirm never resolves is NOT rejected at the plain reject deadline — the
/// guard DEFERS it one additional grace window (the confirm is presumed in flight), and it is
/// terminalized only after the EXTENDED deadline `submit_ack_timeout + 2·grace` passes still
/// pre-ack. ack=1000, grace=1000 ⇒ plain reject at 2000, extended reject at 3000.
#[test]
fn watchdog_soft_warns_in_grace_then_rejects_after_it() {
    let mut core = graced_core_with_c1();
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);

    // STAGE 1 — inside the confirm-grace (ack 1000 < age 1500 < reject 2000): warn + active
    // confirm, NO reject.
    core.hot.engine.now_ms = 1500;
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Initialized,
        "must NOT reject while still inside the confirm-grace"
    );
    assert!(core.confirm_named(oid("c1")).is_some(), "order flagged as awaiting confirm");

    // GUARD — past the PLAIN reject deadline (reject 2000 < age 2500 < extended 3000). The confirm
    // issued at stage 1 is still unresolved and the order is still pre-ack, so the guard DEFERS the
    // backstop reject rather than clobbering a possibly-in-flight confirm.
    core.hot.engine.now_ms = 2500;
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Initialized,
        "in-flight-confirm guard must DEFER the reject past the plain deadline"
    );
    assert!(core.confirm_named(oid("c1")).is_some(), "still awaiting the in-flight confirm");

    // STAGE 2 — past the EXTENDED deadline (age 3500 > extended 3000) still pre-ack: hard reject.
    core.hot.engine.now_ms = 3500;
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Rejected,
        "backstop terminalizes only after the EXTENDED confirm-grace elapses"
    );
    assert!(!core.confirm_named(oid("c1")).is_some(), "cleared once terminalized");
}

/// W19g: an OPTIMISTIC accept (`crates/bridges/ig/src/execution/mod.rs`'s `unresolved_confirm`: the re-query itself
/// failed, so `venue_order_id: None`) that the stage-1 confirm brings back for an order still `Initialized`
/// is no evidence the venue holds it. It must not take the order out of the ladder's scope (`Initialized |
/// Submitted`): the order that never reached the venue is still rejected at the extended deadline.
#[test]
fn watchdog_still_sweeps_an_initialized_order_after_an_optimistic_accept_with_no_venue_id() {
    let mut core = graced_core_with_c1();

    core.hot.engine.now_ms = 1500;
    core.sweep_stuck_orders(); // stage 1: the active confirm
    assert!(core.confirm_named(oid("c1")).is_some());
    // the confirm's answer: the re-query failed, so the adapter reports an optimistic accept
    core.hot.bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key("c1"),
            venue_order_id: None,
            timestamp: 1500,
        }),
        &mut core.hot.engine,
    );
    assert!(
        matches!(
            core.hot.engine.registry[&key("c1")].status,
            vike_model::OrderStatus::Initialized | vike_model::OrderStatus::Submitted
        ),
        "an accept that names no venue order leaves the order in the watchdog's scope, not Accepted"
    );

    core.hot.engine.now_ms = 3500;
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Rejected,
        "an order that may never have reached the venue is still terminalized by the backstop"
    );
}

/// W13c: an `Initialized` order that HOLDS a venue event (a fill that arrived before its ack, W19g) is
/// an order the venue knows. The backstop must not phantom-reject it at the extended deadline (the fill stays
/// booked on the account while the FSM order is `Rejected`): it asks again, once per grace window, and the
/// answer lands the held fill.
#[test]
fn watchdog_asks_again_instead_of_rejecting_an_initialized_order_that_holds_a_venue_fill() {
    let mut core = graced_core_with_c1();
    // the venue's fill arrives BEFORE any ack: refused from `Initialized`, held on the order
    core.hot.bus.publish(
        Event::OrderFilled(OrderFilled {
            order_client_id: key("c1"),
            fill: fill_for("c1"),
            timestamp: 0,
        }),
        &mut core.hot.engine,
    );
    assert_eq!(core.hot.engine.registry[&key("c1")].deferred_events.len(), 1, "the fill is held");

    core.hot.engine.now_ms = 1500;
    core.sweep_stuck_orders(); // stage 1: the active confirm
    assert_eq!(core.confirm_named("c1"), Some(1500));

    // past the EXTENDED deadline (3000), where an order with nothing held is rejected
    core.hot.engine.now_ms = 3500;
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Initialized,
        "the venue holds this order: not rejected"
    );
    assert_eq!(core.confirm_named("c1"), Some(3500), "asked again instead");

    // inside the next grace window it does not ask on every sweep
    core.hot.engine.now_ms = 4000;
    core.sweep_stuck_orders();
    assert_eq!(core.confirm_named("c1"), Some(3500));
    core.hot.engine.now_ms = 4600;
    core.sweep_stuck_orders();
    assert_eq!(core.confirm_named("c1"), Some(4600), "and again one grace window later");
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);

    // the answer lands the held fill
    core.hot.bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key("c1"),
            venue_order_id: Some("v1".into()),
            timestamp: 4700,
        }),
        &mut core.hot.engine,
    );
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Filled);
}

/// The in-flight-confirm guard's core purpose (finding #1): a confirm that lands JUST AFTER the
/// plain reject deadline — but within the extended window — must win. The order is NOT
/// phantom-rejected; the real terminal folds and the later sweep leaves it alone. This is the
/// tuning-dependent race (confirm RTT > grace, e.g. Bybit's ~2×5s vs a 5s grace) converted into a
/// guard: ack=1000, grace=1000 ⇒ plain reject 2000, extended 3000; the ack/fill lands at 2500.
#[test]
fn watchdog_guard_defers_so_a_confirm_after_the_plain_deadline_still_wins() {
    let mut core = graced_core_with_c1();
    core.hot.bus.publish(
        Event::OrderSubmitted(OrderSubmitted { order_client_id: key("c1"), timestamp: 0 }),
        &mut core.hot.engine,
    );

    // stage 1: enter the grace, active confirm issued
    core.hot.engine.now_ms = 1500;
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Submitted);

    // past the PLAIN reject deadline (2000) but within the extended window (3000): the guard defers
    // instead of rejecting — the confirm is treated as in flight.
    core.hot.engine.now_ms = 2500;
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Submitted,
        "must not reject: the confirm is still in flight past the plain deadline"
    );

    // the confirm's authoritative terminal now lands (slow WS ack / adapter REST re-query)
    ack_and_fill_c1(&mut core);
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Filled);

    // even WELL past the extended deadline, the now-filled order is left untouched (and its guard
    // bookkeeping is pruned) — no phantom reject, no stranded position.
    core.hot.engine.now_ms = 999_999;
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Filled,
        "a confirm that landed in the extended window must never be clobbered"
    );
    assert!(
        !core.confirm_named(oid("c1")).is_some(),
        "guard bookkeeping self-cleans on terminalize"
    );
}

/// Audit C3 ladder (the dangerous case): an un-acked order the venue ACTUALLY FILLED must NOT get
/// a synthesized reject. The real terminal (a slow WS ack / the adapter's REST confirm) lands
/// during the confirm-grace, moving the order out of the pre-ack states — so even a much-later
/// sweep leaves the fill untouched instead of clobbering a real position with a phantom reject.
#[test]
fn watchdog_does_not_clobber_a_fill_that_lands_in_the_grace() {
    let mut core = graced_core_with_c1();
    core.hot.bus.publish(
        Event::OrderSubmitted(OrderSubmitted { order_client_id: key("c1"), timestamp: 0 }),
        &mut core.hot.engine,
    );

    // un-acked past the timeout but within the grace: soft-warn only, still Submitted
    core.hot.engine.now_ms = 1500;
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Submitted);

    // the venue's real ack + fill arrive during the grace (adapter REST confirm / slow WS ack)
    ack_and_fill_c1(&mut core);
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Filled);

    // now WELL past the confirm-grace deadline — the sweep must leave the filled order alone
    core.hot.engine.now_ms = 999_999;
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Filled,
        "a real fill during the grace must never be clobbered by a synthesized reject"
    );
}

/// Default (timeout None) must be a strict no-op — zero behavior change on merge.
#[test]
fn watchdog_disabled_by_default_is_a_noop() {
    let mut core = test_core(); // submit_ack_timeout defaults to None
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    core.hot.engine.now_ms = 999_999;
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);
}

/// A fresh (within-deadline) pre-ack order must be left alone.
#[test]
fn watchdog_leaves_fresh_order_untouched() {
    let mut core = test_core();
    core.hot.config.submit_ack_timeout = Some(std::time::Duration::from_millis(1000));
    core.hot.engine.submit_order(&stuck_request("c1"), 4500, &mut EventBusOutbox::default());
    core.hot.engine.now_ms = 5000; // 5000 - 4500 = 500ms < 1000ms deadline
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);
}

/// Audit ex1 residual: when an un-acked order enters the confirm-grace (stage 1), the watchdog
/// ACTIVELY issues a confirm to the venue client ONCE — so a truly-wedged adapter is PRODDED into
/// re-querying, not only waited on. It must NOT re-issue on a later sweep while the order is still
/// in the grace window, and it must NOT reject during the grace (the active confirm's terminal is
/// what wins; stage 2 only backstops if even that yields nothing).
#[test]
fn watchdog_issues_confirm_once_during_the_grace() {
    let mut core = graced_core_with_c1();

    // enter the grace (ack 1000 < age 1500 < reject 2000): active confirm issued once, NO reject
    core.hot.engine.now_ms = 1500;
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string()],
        "watchdog must actively confirm as the order enters the grace"
    );
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Initialized,
        "must not reject during the grace — the active confirm's terminal is awaited"
    );

    // a second sweep STILL inside the window must NOT re-issue the confirm (once per episode)
    core.hot.engine.now_ms = 1800;
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string()],
        "confirm is issued at most once per stuck episode"
    );
}

/// The watchdog stays a strict no-op when disabled (timeout None): no confirm is ever issued, so
/// opting out of the watchdog opts out of the active confirm too (zero behavior change on merge).
#[test]
fn watchdog_disabled_issues_no_confirm() {
    let mut core = test_core(); // submit_ack_timeout defaults to None
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    core.hot.engine.now_ms = 999_999;
    core.sweep_stuck_orders();
    assert!(core.hot.engine.client.confirms.is_empty(), "disabled watchdog issues no confirm");
}

// ───────────────────── the rung for an unanswered cancel or modify (`sweep_unanswered_commands`) ─────────────

/// [`graced_core_with_c1`] with `c1` resting ACCEPTED at the venue (ack 1000, grace 1000).
fn graced_core_with_resting_c1() -> CoreThread<RecordingClient<OrderSessions>> {
    let mut core = graced_core_with_c1();
    core.hot.bus.publish(
        Event::OrderSubmitted(OrderSubmitted { order_client_id: key("c1"), timestamp: 0 }),
        &mut core.hot.engine,
    );
    core.hot.bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key("c1"),
            venue_order_id: Some("v1".into()),
            timestamp: 0,
        }),
        &mut core.hot.engine,
    );
    core
}

fn unanswered(
    core: &CoreThread<RecordingClient<OrderSessions>>,
) -> Vec<(String, UnansweredCommand)> {
    core.hot
        .engine
        .unanswered_commands()
        .map(|(c, command, _)| (vike_order_sessions::test_support::name(c).to_string(), command))
        .collect()
}

/// **A cancel nothing answers is confirmed once, then advised once, and never sent again** (D10): the
/// order rests as it was and the operator is told the outcome is unknown. ack 1000, grace 1000.
#[test]
fn a_cancel_nobody_answers_is_confirmed_then_advised_and_never_sent_again() {
    let mut core = graced_core_with_resting_c1();
    core.hot.engine.now_ms = 100;
    assert!(core.hot.engine.cancel_order(key("c1")));

    core.hot.engine.now_ms = 1_000; // 900 after the send: inside the bound
    core.sweep_unanswered_commands();
    assert!(core.hot.engine.client.confirms.is_empty(), "not yet");

    core.hot.engine.now_ms = 1_200; // past it: the confirm, no word yet
    core.sweep_unanswered_commands();
    assert_eq!(core.hot.engine.client.confirms, vec!["c1".to_string()]);
    assert_eq!(
        core.number_named("c1").and_then(|n| core.cold.command_confirm_issued_ms.get(n)),
        Some(1_200)
    );

    core.hot.engine.now_ms = 2_100; // under one grace after the confirm: it is in flight
    core.sweep_unanswered_commands();
    assert_eq!(core.hot.engine.client.confirms.len(), 1, "confirmed once");
    assert_eq!(unanswered(&core), [("c1".to_string(), UnansweredCommand::Cancel)]);
    core.hot.bus.delivered.clear();

    core.hot.engine.now_ms = 2_200; // one grace after it, still unanswered: the advisory
    core.sweep_unanswered_commands();
    assert!(
        core.hot.bus.delivered.iter().any(|e| matches!(
            e,
            Event::OrderCancelRejected(r)
                if r.order_client_id == key("c1") && is_unanswered_cancel(r.error.map(vike_errors::NestedError::written).as_ref())
        )),
        "{:?}",
        core.hot.bus.delivered
    );
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Accepted,
        "non-terminal"
    );
    assert!(unanswered(&core).is_empty(), "spoken for, forgotten");
    assert!(core.cold.command_confirm_issued_ms.is_empty());

    core.hot.engine.now_ms = 9_000;
    core.sweep_unanswered_commands();
    assert_eq!(core.hot.engine.client.cancels, vec!["c1".to_string()], "never sent again");
    assert_eq!(core.hot.engine.client.confirms.len(), 1, "and never confirmed again");
}

/// A modify nothing answers gets the same rung, and its advisory is the reason shown beside the order.
#[test]
fn a_modify_nobody_answers_gets_its_advisory_and_keeps_its_terms() {
    let mut core = graced_core_with_resting_c1();
    core.hot.engine.modify_order(key("c1"), None, Some(101.0), 100, &mut EventBusOutbox::default());
    assert_eq!(unanswered(&core), [("c1".to_string(), UnansweredCommand::Modify)]);
    for now in [1_200, 2_200] {
        core.hot.engine.now_ms = now;
        core.sweep_unanswered_commands();
    }
    assert_eq!(core.hot.engine.client.confirms, vec!["c1".to_string()]);
    assert_eq!(
        core.hot.engine.rejection(&key("c1")).map(vike_errors::KeptError::code),
        Some(RefusalCoreOrder::UnansweredModify.error_code())
    );
    // the advisory travels as its error alone, which a screen renders to the words it always carried
    let said: Vec<String> = core
        .hot
        .bus
        .delivered
        .iter()
        .filter_map(|e| match e {
            Event::OrderModifyRejected(r) if r.order_client_id == key("c1") => {
                Some(vike_execution::testing::said(
                    r.error.map(vike_errors::NestedError::written).as_ref(),
                    "",
                ))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        said,
        [
            "watchdog: no venue answer to the modify, not even after the order's confirm: outcome unknown; the \
          order may keep its old terms"
        ]
    );
    assert_eq!(
        core.hot.engine.registry[&key("c1")].request.price,
        Some(100.0),
        "the old terms stand"
    );
    assert!(unanswered(&core).is_empty());
}

/// An answered cancel, and a cancel whose order FILLED meanwhile, are never confirmed or advised: the venue spoke.
#[test]
fn a_cancel_the_venue_answered_or_overtook_with_a_fill_is_left_alone() {
    let mut core = graced_core_with_resting_c1();
    core.hot.engine.now_ms = 100;
    assert!(core.hot.engine.cancel_order(key("c1")));
    core.hot.bus.publish(
        Event::OrderCancelRejected(vike_model::events::OrderCancelRejected {
            order_client_id: key("c1"),
            timestamp: 150,
            error: None,
        }),
        &mut core.hot.engine,
    );
    assert!(unanswered(&core).is_empty(), "the venue's refusal answers it");

    assert!(core.hot.engine.cancel_order(key("c1")));
    ack_and_fill_c1(&mut core); // the fill ends the order; its accept is a redelivery
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Filled);
    for now in [1_200, 2_200, 3_200] {
        core.hot.engine.now_ms = now;
        core.sweep_unanswered_commands();
    }
    assert!(core.hot.engine.client.confirms.is_empty(), "nothing to confirm");
    assert!(unanswered(&core).is_empty(), "the ended order is forgotten");
    assert!(
        !core.hot.bus.delivered.iter().any(|e| matches!(e, Event::OrderCancelRejected(r)
            if is_unanswered_cancel(r.error.map(vike_errors::NestedError::written).as_ref()))),
        "no advisory"
    );
}
