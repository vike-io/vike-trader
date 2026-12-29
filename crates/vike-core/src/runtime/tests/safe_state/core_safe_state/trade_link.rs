//! The trade link (`Ingest::TradeLink`) defers the stuck-order ladder while it is down, and the count resumes from link-up.

use super::*;
use vike_order_sessions::OrderSessions;

// ───────────────────── the trade link (`Ingest::TradeLink`) and the stuck-order ladder ─────────────

/// A core whose dispatch clock the test steps: `ExecLink` is filed on the CORE's clock (the one
/// every order's `created_ms` was stamped with), so the resume instant must be steerable.
fn stepped_core()
-> (CoreThread<RecordingClient<OrderSessions>>, std::sync::Arc<std::sync::atomic::AtomicI64>) {
    let t = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0));
    let read = std::sync::Arc::clone(&t);
    let mut core = test_core();
    core.hot.config.clock = Box::new(move || read.load(std::sync::atomic::Ordering::Relaxed));
    core.hot.config.submit_ack_timeout = Some(std::time::Duration::from_millis(1000));
    core.hot.config.submit_ack_confirm_grace = std::time::Duration::from_millis(1000);
    (core, t)
}

/// The CONTROL: with the link never disclosed down, an order that has been un-acked for 5 s is
/// confirmed at the first sweep and rejected at the next (ack 1000, grace 1000 ⇒ extended
/// deadline 3000). Every deferral test below is only meaningful against this.
#[test]
fn without_a_link_loss_a_long_stuck_order_is_confirmed_then_rejected() {
    let (mut core, _clock) = stepped_core();
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    core.hot.engine.now_ms = 5_000;
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.client.confirms, vec!["c1".to_string()], "prodded first");
    core.hot.engine.now_ms = 5_100;
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Rejected);
}

/// A STOPPED PRIMARY (decision 0169: a stop can name engine 0, and S4 handles its seed) leaves the
/// ladder exactly as a stopped extra engine does: its client is detaching, so a confirm to it, or a
/// synthesized `OrderRejected` into its dead engine, would be wrongly terminal for an order that is
/// live at the venue. The control above is the same order on a RUNNING primary, which is confirmed
/// and then rejected; only the tombstone differs.
#[test]
fn a_retired_primary_is_not_swept_by_the_stuck_ladder() {
    let (mut core, _clock) = stepped_core();
    assert!(core.stuck_ladder_covers(0), "PREMISE: a running primary is covered");
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    core.cold.retired_engines.with(&mut core.rare, |v| v.push(0)); // the primary's account was stopped

    assert!(!core.stuck_ladder_covers(0));
    for now in [1_500, 2_500, 3_500, 5_000] {
        core.hot.engine.now_ms = now;
        core.sweep_stuck_orders();
    }
    assert!(core.hot.engine.client.confirms.is_empty(), "nothing sent to the detaching client");
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);
    assert!(core.cold.confirm_issued_ms.is_empty());
}

/// **The deferral, over the real dispatch arm, and the resume.** While the account's link is down a
/// pre-ack order ages without limit and the ladder neither confirms nor rejects it; when the link
/// comes back the count restarts at the link-up instant with the SAME values (ack 1000, grace 1000):
/// nothing before `+1000`, a confirm inside the window, a deferral to `+2000`, the reject only past
/// the extended deadline `+3000`.
#[test]
fn a_down_trade_link_defers_the_ladder_and_the_count_resumes_from_link_up() {
    let (mut core, clock) = stepped_core();
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());

    clock.store(500, std::sync::atomic::Ordering::Relaxed);
    core.dispatch(link("sim", false, 500));

    // far past every deadline of the ladder, link still down: untouched, unprodded
    core.hot.engine.now_ms = 5_000;
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);
    assert!(core.hot.engine.client.confirms.is_empty(), "no confirm over a link that is down");
    assert!(core.cold.confirm_issued_ms.is_empty());

    clock.store(6_000, std::sync::atomic::Ordering::Relaxed);
    core.dispatch(link("sim", true, 6_000));

    core.hot.engine.now_ms = 6_900; // 900 after link-up: inside the ack timeout
    core.sweep_stuck_orders();
    assert!(core.hot.engine.client.confirms.is_empty(), "the count restarted at link-up");
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);

    core.hot.engine.now_ms = 7_500; // 1500 after link-up: stage 1
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.client.confirms, vec!["c1".to_string()]);

    core.hot.engine.now_ms = 8_500; // 2500 after link-up: past the plain deadline, guarded
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);

    core.hot.engine.now_ms = 9_500; // 3500 after link-up: past the extended deadline
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Rejected);
}

/// A confirm issued BEFORE the loss does not stand in for one after it: the loss forgets it, so the
/// restarted ladder prods the venue again before it can reject.
#[test]
fn a_confirm_issued_before_the_loss_is_forgotten_at_the_loss() {
    let (mut core, clock) = stepped_core();
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    core.hot.engine.now_ms = 1_500;
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.client.confirms.len(), 1);
    assert!(core.confirm_named(oid("c1")).is_some());

    clock.store(1_600, std::sync::atomic::Ordering::Relaxed);
    core.dispatch(link("sim", false, 1_600));
    assert!(core.cold.confirm_issued_ms.is_empty(), "the pre-loss confirm is forgotten");
    clock.store(1_700, std::sync::atomic::Ordering::Relaxed);
    core.dispatch(link("sim", true, 1_700));

    core.hot.engine.now_ms = 3_200; // 1500 after link-up
    core.sweep_stuck_orders();
    assert_eq!(core.hot.engine.client.confirms.len(), 2, "prodded again after the recovery");
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);
}

/// ⚠ **PINS A KNOWN LIMIT (review F2), not a wanted behaviour: the deferral has no cap.** Every `up`
/// restarts the count of every pre-ack order of the account, so a link that flaps with a period
/// shorter than `submit_ack_timeout` keeps a genuinely wedged order below the confirm threshold
/// forever: 20 s of flapping against a ladder that rejects at 3 s (ack 1000 + 2 x grace 1000)
/// neither prods nor rejects it. When a bounded deferral lands (reported to the coordinator, not
/// decided here) this test is the one that must change, and its control half is the proof the order
/// IS stuck.
#[test]
fn a_flapping_trade_link_defers_a_wedged_order_without_bound() {
    let (mut core, clock) = stepped_core();
    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    for k in 0..20_i64 {
        let t = k * 1_000;
        clock.store(t + 100, std::sync::atomic::Ordering::Relaxed);
        core.dispatch(link("sim", false, t + 100));
        clock.store(t + 200, std::sync::atomic::Ordering::Relaxed);
        core.dispatch(link("sim", true, t + 200));
        core.hot.engine.now_ms = t + 900; // 700 after this cycle's link-up: inside the ack timeout
        core.sweep_stuck_orders();
    }
    assert!(core.hot.engine.client.confirms.is_empty(), "20 s of flapping: never prodded");
    assert_eq!(core.hot.engine.registry[&key("c1")].status, vike_model::OrderStatus::Initialized);

    // CONTROL: the same order, the link now steady, is prodded at the first sweep past the timeout.
    core.hot.engine.now_ms = 19_200 + 1_500;
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string()],
        "the order really was stuck"
    );
}

/// Only transitions move anything: a repeated `up` does not move the resume instant, an `up` for a link never
/// filed down resumes nothing, and an account this core runs no engine for files nothing (a typo in
/// a producer must not grow the map).
#[test]
fn execution_link_files_only_real_transitions_for_carried_accounts() {
    let (mut core, clock) = stepped_core();
    core.dispatch(link("sim", true, 0)); // up with no down before it
    assert!(core.cold.trade_link.is_empty(), "nothing to resume");
    core.dispatch(link("sim#NOBODY", false, 0));
    assert!(core.cold.trade_link.is_empty(), "no engine carries this route key");

    core.hot.engine.submit_order(&stuck_request("c1"), 0, &mut EventBusOutbox::default());
    clock.store(100, std::sync::atomic::Ordering::Relaxed);
    core.dispatch(link("sim", false, 100));
    clock.store(900, std::sync::atomic::Ordering::Relaxed);
    core.dispatch(link("sim", false, 900)); // a repeat
    clock.store(2_000, std::sync::atomic::Ordering::Relaxed);
    core.dispatch(link("sim", true, 2_000));
    clock.store(2_500, std::sync::atomic::Ordering::Relaxed);
    core.dispatch(link("sim", true, 2_500)); // a repeat: the resume instant stays 2000
    core.hot.engine.now_ms = 3_100; // 1100 after the FIRST link-up
    core.sweep_stuck_orders();
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["c1".to_string()],
        "counted from 2000, not from the repeat at 2500 (that would still be inside the timeout)"
    );
}

/// The fast in-flight rung defers on the SAME rule and keeps the SAME age, per ENGINE: account
/// `other`'s link is down, `sim`'s is up. Both accounts hold an order stuck for 5 s; only `sim`'s is
/// re-queried. The down account's count restarts at its link-up, so the hand-off to the reject ladder
/// (which reads the same age) stays exact.
#[test]
fn the_inflight_rung_defers_per_account_and_resumes_with_the_same_age() {
    let other_request =
        vike_model::OrderRequest { venue: vike_model::Venue::User, ..stuck_request("o1") };
    let mut core = core_of(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        vec![(1.0, engine_on(Venue::User, "BTCUSDT", RecordingClient::<OrderSessions>::default()))],
        CoreConfig {
            inflight_confirm: Some(std::time::Duration::from_millis(2_000)),
            submit_ack_timeout: Some(std::time::Duration::from_millis(30_000)),
            ..CoreConfig::default()
        },
    );
    core.hot.engine.submit_order(&stuck_request("s1"), 0, &mut EventBusOutbox::default());
    core.hot.extra_engines[0].1.submit_order(&other_request, 0, &mut EventBusOutbox::default());

    core.note_execution_link(
        vike_execution::TradeLinkUpdate {
            route_key: vike_execution::testing::account_key("user"),
            venue: vike_model::Venue::User,
            up: false,
            at_timestamp_ms: 1_000,
        },
        1_000,
    );
    core.sweep_inflight_confirms(5_000);
    assert_eq!(
        core.hot.engine.client.confirms,
        vec!["s1".to_string()],
        "the up account is prodded"
    );
    assert!(core.hot.extra_engines[0].1.client.confirms.is_empty(), "the down account is deferred");
    assert!(
        !core
            .number_named("o1")
            .is_some_and(|n| core.cold.inflight_confirm_last_ms.contains_key(n))
    );

    core.note_execution_link(
        vike_execution::TradeLinkUpdate {
            route_key: vike_execution::testing::account_key("user"),
            venue: vike_model::Venue::User,
            up: true,
            at_timestamp_ms: 6_000,
        },
        6_000,
    );
    core.sweep_inflight_confirms(7_000); // 1000 after link-up: below the 2000 band floor
    assert!(
        core.hot.extra_engines[0].1.client.confirms.is_empty(),
        "the count restarted at link-up"
    );
    core.sweep_inflight_confirms(8_500); // 2500 after link-up: in band
    assert_eq!(core.hot.extra_engines[0].1.client.confirms, vec!["o1".to_string()]);
}
