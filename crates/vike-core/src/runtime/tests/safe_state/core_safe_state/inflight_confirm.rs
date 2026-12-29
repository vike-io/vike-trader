//! The fast in-flight confirm rung, the `ConfirmOrder` command, and safe-state entry.

use super::*;

// -- FAST IN-FLIGHT CONFIRM (recon path-to-superset, F1-A) --------------------------------------

/// OFF by default (`inflight_confirm = None`): the fast rung is a strict no-op — a stuck pre-ack
/// order driven across many ticks never triggers a `confirm`, and no dedup state is ever written.
/// This is the inert-default / p99<10µs guarantee at the unit level.
#[test]
fn inflight_confirm_off_never_confirms() {
    let mut core = test_core(); // inflight_confirm defaults to None
    core.hot.config.submit_ack_timeout = Some(std::time::Duration::from_millis(30_000));
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    for now in [2_000, 4_000, 6_000, 10_000] {
        core.hot.engine.now_ms = now;
        core.sweep_inflight_confirms(now);
    }
    assert!(
        core.hot.engine.client.confirms.is_empty(),
        "disabled fast in-flight confirm must never issue a confirm"
    );
    assert!(
        core.cold.inflight_confirm_last_ms.is_empty(),
        "no dedup state is written when disabled"
    );
}

/// In-band + REJECT-FREE (the feature's core behavior): an order stuck SUBMITTED-but-unacked whose
/// age is inside `[inflight_confirm, submit_ack_timeout)` gets exactly one reject-free `confirm`; a
/// second sweep before the re-confirm gap does NOT re-confirm; after the gap it re-confirms — and no
/// terminal (no `OrderRejected`) is EVER synthesized by this path. inflight=2s, ack=30s.
#[test]
fn inflight_confirm_fires_in_band_reject_free() {
    let mut core = test_core();
    core.hot.config.inflight_confirm = Some(std::time::Duration::from_millis(2_000));
    core.hot.config.submit_ack_timeout = Some(std::time::Duration::from_millis(30_000));
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    // fold the synchronous submit so the order is genuinely SUBMITTED-but-unacked
    core.hot.bus.publish(
        Event::OrderSubmitted(OrderSubmitted { order_client_id: key("c1"), timestamp: 0 }),
        &mut core.hot.engine,
    );
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Submitted);

    // age 3s: inside [2s, 30s) — exactly one reject-free confirm, order status UNCHANGED
    core.hot.engine.now_ms = 3_000;
    core.sweep_inflight_confirms(3_000);
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string()],
        "one confirm the first time the order is seen in-band"
    );
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Submitted,
        "the fast rung must NEVER move the order toward a terminal"
    );
    assert!(
        core.number_named("c1").is_some_and(|n| core.cold.inflight_confirm_last_ms.contains_key(n)),
        "own dedup map records the confirm"
    );

    // age 4s: only 1s since the last confirm (< the 2s re-confirm gap) — no re-confirm
    core.hot.engine.now_ms = 4_000;
    core.sweep_inflight_confirms(4_000);
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string()],
        "must not re-confirm before the inflight_confirm re-confirm gap elapses"
    );

    // age 5s: 2s since the last confirm (>= the gap) — re-confirm once more, still reject-free
    core.hot.engine.now_ms = 5_000;
    core.sweep_inflight_confirms(5_000);
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string(), "c1".to_string()],
        "re-confirms once the re-confirm gap has elapsed"
    );
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Submitted,
        "no OrderRejected is ever synthesized by the in-flight-confirm path"
    );
}

/// Below the lower band bound the order is not yet "stuck" and must be left completely alone (no
/// confirm, no dedup entry). inflight=2s, order aged only 1s.
#[test]
fn inflight_confirm_leaves_a_too_young_order_untouched() {
    let mut core = test_core();
    core.hot.config.inflight_confirm = Some(std::time::Duration::from_millis(2_000));
    core.hot.config.submit_ack_timeout = Some(std::time::Duration::from_millis(30_000));
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    core.hot.engine.now_ms = 1_000; // age 1s < inflight_confirm 2s
    core.sweep_inflight_confirms(1_000);
    assert!(
        core.hot.engine.client.confirms.is_empty(),
        "an order younger than the band is not confirmed"
    );
    assert!(core.cold.inflight_confirm_last_ms.is_empty(), "and no dedup entry is written for it");
}

/// HAND-OFF at `submit_ack_timeout`: once an order crosses the timeout the early rung STOPS touching
/// it (band guard) and the existing reject ladder (`sweep_stuck_orders` STAGE 1) owns it — proving
/// no double-handling and that the early rung never fights the ladder. inflight=2s, ack=30s,
/// grace=15s (plain reject deadline 45s, so age 31s is a clean STAGE-1 window).
#[test]
fn inflight_confirm_hands_off_at_submit_ack_timeout() {
    let mut core = test_core();
    core.hot.config.inflight_confirm = Some(std::time::Duration::from_millis(2_000));
    core.hot.config.submit_ack_timeout = Some(std::time::Duration::from_millis(30_000));
    core.hot.config.submit_ack_confirm_grace = std::time::Duration::from_millis(15_000);
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());

    // in-band (age 3s): the early rung confirms it
    core.hot.engine.now_ms = 3_000;
    core.sweep_inflight_confirms(3_000);
    assert_eq!(core.hot.engine.client.confirms, vec!["c1".to_string()]);

    // AT submit_ack_timeout (age 30s): the early rung hands off — it issues no further confirm
    core.hot.engine.now_ms = 30_000;
    core.sweep_inflight_confirms(30_000);
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string()],
        "the early rung stops confirming at submit_ack_timeout"
    );

    // PAST it (age 31s): the early rung STILL won't touch it (band guard) — and the LATE reject
    // ladder now owns it. Prove NO double-handling: at this age the early rung issues 0 confirms and
    // only sweep_stuck_orders STAGE 1 acts, tracked in its OWN separate `confirm_issued_ms`.
    core.hot.engine.now_ms = 31_000;
    core.sweep_inflight_confirms(31_000);
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string()],
        "the early rung never confirms past the band, even after the ladder has taken over"
    );
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string(), "c1".to_string()],
        "the late reject ladder (STAGE 1) now owns the order and issues its own confirm"
    );
    assert!(
        core.confirm_named(oid("c1")).is_some(),
        "the late ladder tracks it in confirm_issued_ms, SEPARATE from the early rung's dedup map"
    );
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Initialized,
        "still merely un-acked — neither rung has terminalized it inside the grace"
    );
}

/// An order that ACKs leaves the pre-ack set, so the fast rung prunes it from its dedup map and
/// never confirms it again (self-cleaning bound, mirroring the reject ladder's `confirm_issued_ms`).
#[test]
fn inflight_confirm_prunes_once_the_order_acks() {
    let mut core = test_core();
    core.hot.config.inflight_confirm = Some(std::time::Duration::from_millis(2_000));
    core.hot.config.submit_ack_timeout = Some(std::time::Duration::from_millis(30_000));
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    core.hot.bus.publish(
        Event::OrderSubmitted(OrderSubmitted { order_client_id: key("c1"), timestamp: 0 }),
        &mut core.hot.engine,
    );

    // in-band confirm → dedup entry recorded
    core.hot.engine.now_ms = 3_000;
    core.sweep_inflight_confirms(3_000);
    assert!(
        core.number_named("c1").is_some_and(|n| core.cold.inflight_confirm_last_ms.contains_key(n))
    );

    // the venue acks — the order leaves {Initialized, Submitted}
    core.hot.bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key("c1"),
            venue_order_id: Some("v1".into()),
            timestamp: 0,
        }),
        &mut core.hot.engine,
    );
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Accepted);

    // next sweep prunes the acked order and never re-confirms it
    core.hot.engine.now_ms = 6_000;
    core.sweep_inflight_confirms(6_000);
    assert!(
        !core
            .number_named("c1")
            .is_some_and(|n| core.cold.inflight_confirm_last_ms.contains_key(n)),
        "an acked order is pruned from the dedup map"
    );
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string()],
        "an acked order is never re-confirmed by the fast rung"
    );
}

/// With the reject ladder OFF (`submit_ack_timeout = None`) the band is `[inflight_confirm, +inf)`:
/// the fast rung becomes the ONLY stuck-order signal and stays reject-free forever — without a
/// configured reject timeout we must never invent a terminal.
#[test]
fn inflight_confirm_with_no_ack_timeout_is_the_only_signal_still_reject_free() {
    let mut core = test_core();
    core.hot.config.inflight_confirm = Some(std::time::Duration::from_millis(2_000));
    // submit_ack_timeout stays None (reject ladder disabled)
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());

    // far past any conceivable timeout — still confirmed, NEVER rejected
    core.hot.engine.now_ms = 500_000;
    core.sweep_inflight_confirms(500_000);
    assert_eq!(core.hot.engine.client.confirms, vec!["c1".to_string()]);
    assert_eq!(
        core.hot.engine.registry[&key("c1")].status,
        vike_model::OrderStatus::Initialized,
        "no reject timeout configured ⇒ the fast rung must never invent a terminal"
    );
    // the reject ladder, being disabled, does nothing either
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);
}

/// The additive `Command::ConfirmOrder` verb routes to the owning engine's `client.confirm`
/// (exactly like `Command::Cancel`) — the on-demand GUI/session path to the same active confirm
/// the watchdog issues.
#[test]
fn confirm_order_command_routes_to_the_owning_client() {
    let mut core = test_core();
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    core.dispatch(Ingest::Command(Command::Order(OrderIntent::Confirm(
        vike_order_sessions::test_support::key("c1"),
    ))));
    assert_eq!(core.hot.engine.client.confirms, vec!["c1".to_string()]);
}

/// A terminal order is never confirmed — `confirm_order_of_key`'s is-live gate (a filled/rejected order
/// needs no status re-query and must not spend a venue round-trip).
#[test]
fn confirm_order_command_skips_a_terminal_order() {
    let mut core = test_core();
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    core.hot.bus.publish(
        Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: key("c1"),
            timestamp: 0,
            error: None,
        }),
        &mut core.hot.engine,
    );
    assert!(core.hot.engine.registry[&key("c1")].status.is_terminal());
    core.dispatch(Ingest::Command(Command::Order(OrderIntent::Confirm(
        vike_order_sessions::test_support::key("c1"),
    ))));
    assert!(core.hot.engine.client.confirms.is_empty(), "a terminal order must not be confirmed");
}

#[traced_test]
#[test]
fn enter_safe_state_emits_error_event() {
    // build a runtime core in its normal test way, then trip the safe state.
    let mut core = test_core();
    core.enter_safe_state("boom".to_string());
    assert!(logs_contain("boom")); // from tracing_test: the error! fired with the reason
}
