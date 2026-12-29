//! The stuck-order ladder over a PRICE-ONLY account's engine climbs the same rungs as the primary's.

use super::*;
use vike_order_sessions::OrderSessions;

// ───────────────── the stuck-order ladder over a PRICE-ONLY account's engine ─────────────────
//
// An account on a venue no mount drives (`CoreConfig::price_only`) is an EXTRA engine, and the ladder
// used to walk the primary's registry alone. Every test drives the ladder through the boundary timer
// (`drive_due_timers(now)`, the fake clock), ack 1000 / grace 1000 ⇒ confirm at 1000, plain reject
// 2000, extended reject 3000, exactly the numbers of the primary-engine tests above.

/// `(primary sim, extra bybit)`; the venues in `price_only` (none ⇒ the field stays `None`) are the
/// price-only set. The watchdog timers are armed.
fn ladder_core(price_only: &[&str]) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut core = core_of(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        vec![(
            1.0,
            engine_on(Venue::Bybit, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        )],
        CoreConfig {
            submit_ack_timeout: Some(std::time::Duration::from_millis(1000)),
            submit_ack_confirm_grace: std::time::Duration::from_millis(1000),
            price_only: (!price_only.is_empty()).then(|| PriceOnlyConfig {
                venues: price_only
                    .iter()
                    .map(|v| Venue::from_word(v).expect("a venue's word"))
                    .collect(),
                sweep_interval: std::time::Duration::from_secs(30),
                max_price_age: std::time::Duration::from_secs(60),
                price_source: Default::default(),
            }),
            ..CoreConfig::default()
        },
    );
    core.arm_boundary_timers(0);
    core
}

/// A stuck order of the price-only account (`bybit`), created at 0.
fn submit_bybit(core: &mut CoreThread<RecordingClient<OrderSessions>>, order_client_id: &str) {
    let req = vike_model::OrderRequest {
        venue: vike_model::Venue::Bybit,
        ..stuck_request(order_client_id)
    };
    core.hot.extra_engines[0].1.submit_order(&req, 0, &mut EventBusOutbox::default());
}

fn status_in_extra(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    order_client_id: &str,
) -> vike_model::OrderStatus {
    core.hot.extra_engines[0].1.registry[&key(order_client_id)].status
}

/// ⚠ THE POINT: a price-only account's order that never gets a venue answer climbs the SAME ladder as
/// the primary's, rung for rung and at the same instants, and is rejected LOCALLY in its own engine.
/// The primary's order beside it is the control: both move together.
#[test]
fn a_price_only_accounts_stuck_order_climbs_the_same_ladder_as_the_primarys() {
    let mut core = ladder_core(&["bybit"]);
    core.hot.engine.submit_order(&stuck_request("s1"), 0, &mut EventBusOutbox::default());
    submit_bybit(&mut core, "p1");

    core.drive_due_timers(900); // inside the ack timeout: nobody is prodded
    assert!(core.hot.engine.client.confirms.is_empty());
    assert!(core.hot.extra_engines[0].1.client.confirms.is_empty());

    core.drive_due_timers(1500); // STAGE 1: the active confirm, once, to each order's OWN client
    assert_eq!(core.hot.engine.client.confirms, vec!["s1".to_string()]);
    assert_eq!(core.hot.extra_engines[0].1.client.confirms, vec!["p1".to_string()]);
    assert!(core.confirm_named(oid("s1")).is_some() && core.confirm_named(oid("p1")).is_some());
    assert_eq!(status_in_extra(&core, "p1"), vike_model::OrderStatus::Initialized);

    core.drive_due_timers(2500); // past the plain deadline: the in-flight-confirm guard DEFERS both
    assert_eq!(core.hot.engine.registry[&key("s1")].status, vike_model::OrderStatus::Initialized);
    assert_eq!(status_in_extra(&core, "p1"), vike_model::OrderStatus::Initialized);
    assert_eq!(core.hot.extra_engines[0].1.client.confirms.len(), 1, "asked once, not again");

    core.drive_due_timers(3500); // past the extended deadline, still pre-ack: the backstop reject
    assert_eq!(core.hot.engine.registry[&key("s1")].status, vike_model::OrderStatus::Rejected);
    assert_eq!(status_in_extra(&core, "p1"), vike_model::OrderStatus::Rejected);
    assert!(core.cold.confirm_issued_ms.is_empty(), "the bookkeeping self-cleans for both");
}

/// A price-only order that the venue DOES answer leaves the ladder: nothing is rejected, and the
/// confirm bookkeeping is pruned from the extra engine's registry too.
#[test]
fn a_price_only_order_the_venue_acks_is_never_rejected_and_its_entry_is_pruned() {
    let mut core = ladder_core(&["bybit"]);
    submit_bybit(&mut core, "p1");
    core.drive_due_timers(1500);
    assert!(core.confirm_named(oid("p1")).is_some());

    core.hot.bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: key("p1"),
            venue_order_id: Some("v1".into()),
            timestamp: 1500,
        }),
        &mut core.hot.extra_engines[0].1,
    );
    core.drive_due_timers(3500);
    assert_eq!(status_in_extra(&core, "p1"), vike_model::OrderStatus::Accepted);
    assert!(core.cold.confirm_issued_ms.is_empty(), "pruned: the order is no longer pre-ack");
}

/// Without a `price_only` config at all (no risk clock: a backtest-shaped core, a test core that does not
/// ask) the ladder walks the primary alone, as it always did: an extra engine's stuck order is neither
/// prodded nor rejected, while the primary's is.
#[test]
fn without_the_risk_clock_an_extra_engine_is_not_swept() {
    let mut core = ladder_core(&[]);
    core.hot.engine.submit_order(&stuck_request("s1"), 0, &mut EventBusOutbox::default());
    submit_bybit(&mut core, "p1");
    core.drive_due_timers(1500);
    core.drive_due_timers(2500);
    core.drive_due_timers(3500);
    assert_eq!(core.hot.engine.registry[&key("s1")].status, vike_model::OrderStatus::Rejected);
    assert_eq!(status_in_extra(&core, "p1"), vike_model::OrderStatus::Initialized);
    assert!(core.hot.extra_engines[0].1.client.confirms.is_empty());
    assert!(!core.confirm_named(oid("p1")).is_some());
}

/// ⚠ **A further account of a MOUNTED venue climbs the ladder too.** The price-only set names another venue
/// (`binance`), so `bybit` stands for a second account of a venue a mount drives (or a lane twin): its order
/// that never gets an answer used to stay `Submitted` for ever, counted as cover by `closes_in_flight` and
/// blocking that engine's next margin call. Now it is prodded at the ack timeout and rejected locally at the
/// extended deadline, in its own engine, rung for rung with the primary's beside it.
#[test]
fn a_further_account_of_a_mounted_venue_climbs_the_ladder_too() {
    let mut core = ladder_core(&["binance"]);
    core.hot.engine.submit_order(&stuck_request("s1"), 0, &mut EventBusOutbox::default());
    submit_bybit(&mut core, "p1");
    core.drive_due_timers(1500);
    assert_eq!(core.hot.extra_engines[0].1.client.confirms, vec!["p1".to_string()], "prodded");
    core.drive_due_timers(2500);
    assert_eq!(status_in_extra(&core, "p1"), vike_model::OrderStatus::Initialized, "guarded");
    core.drive_due_timers(3500);
    assert_eq!(core.hot.engine.registry[&key("s1")].status, vike_model::OrderStatus::Rejected);
    assert_eq!(status_in_extra(&core, "p1"), vike_model::OrderStatus::Rejected, "the backstop");
    assert!(core.cold.confirm_issued_ms.is_empty(), "the bookkeeping self-cleans");
}

/// The trade-link deferral applies per ACCOUNT to the price-only engine: while its link is down the
/// ladder neither prods nor rejects, a confirm issued before the loss is forgotten at the loss, and the
/// count restarts at the link-up instant with the same values.
#[test]
fn a_down_trade_link_defers_a_price_only_accounts_ladder_and_the_count_resumes() {
    let mut core = ladder_core(&["bybit"]);
    submit_bybit(&mut core, "p1");
    core.drive_due_timers(1500);
    assert_eq!(core.hot.extra_engines[0].1.client.confirms.len(), 1);

    let update = |up: bool, at: i64| vike_execution::TradeLinkUpdate {
        route_key: vike_execution::testing::account_key("bybit"),
        venue: vike_model::Venue::Bybit,
        up,
        at_timestamp_ms: at,
    };
    core.note_execution_link(update(false, 1_600), 1_600);
    assert!(core.cold.confirm_issued_ms.is_empty(), "the pre-loss confirm is forgotten");

    core.drive_due_timers(5_000); // far past every deadline, link still down
    assert_eq!(status_in_extra(&core, "p1"), vike_model::OrderStatus::Initialized);
    assert_eq!(core.hot.extra_engines[0].1.client.confirms.len(), 1, "no confirm over a dead link");

    core.note_execution_link(update(true, 6_000), 6_000);
    core.drive_due_timers(7_500); // 1500 after link-up: stage 1 again
    assert_eq!(
        core.hot.extra_engines[0].1.client.confirms.len(),
        2,
        "prodded again after the recovery"
    );
    core.drive_due_timers(8_500); // 2500: guarded
    assert_eq!(status_in_extra(&core, "p1"), vike_model::OrderStatus::Initialized);
    core.drive_due_timers(9_500); // 3500: past the extended deadline
    assert_eq!(status_in_extra(&core, "p1"), vike_model::OrderStatus::Rejected);
}

/// W13c on a price-only engine: an order that HOLDS a venue fill (the venue knows it) is asked about
/// again, once per grace window, and never rejected, exactly like the primary's.
#[test]
fn the_ladder_asks_again_instead_of_rejecting_a_price_only_order_that_holds_a_venue_fill() {
    let mut core = ladder_core(&["bybit"]);
    submit_bybit(&mut core, "p1");
    core.hot.bus.publish(
        Event::OrderFilled(OrderFilled {
            order_client_id: key("p1"),
            fill: FillEvent { venue: Venue::Bybit, ..fill_for("p1") },
            timestamp: 0,
        }),
        &mut core.hot.extra_engines[0].1,
    );
    assert_eq!(
        core.hot.extra_engines[0].1.registry[&key("p1")].deferred_events.len(),
        1,
        "the fill is held"
    );

    core.drive_due_timers(1500);
    assert_eq!(core.confirm_named("p1"), Some(1500));
    core.drive_due_timers(3500); // past the extended deadline, where an order holding nothing is rejected
    assert_eq!(status_in_extra(&core, "p1"), vike_model::OrderStatus::Initialized);
    assert_eq!(core.confirm_named("p1"), Some(3500), "asked again instead");
    assert_eq!(core.hot.extra_engines[0].1.client.confirms.len(), 2);
}

/// A STOPPED price-only account (decision 0169) leaves the ladder: its client is detaching, so a
/// confirm to it or a synthesized `OrderRejected` into its dead engine would be wrongly terminal for
/// an order that is live at the venue. A RUNNING price-only account beside it climbs as ever.
#[test]
fn a_retired_price_only_engine_is_not_swept_while_a_live_one_is() {
    let mut core = core_of(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        vec![
            (1.0, engine_on(Venue::Bybit, "BTCUSDT", RecordingClient::<OrderSessions>::default())),
            (1.0, engine_on(Venue::Okx, "BTCUSDT", RecordingClient::<OrderSessions>::default())),
        ],
        CoreConfig {
            submit_ack_timeout: Some(std::time::Duration::from_millis(1000)),
            submit_ack_confirm_grace: std::time::Duration::from_millis(1000),
            price_only: Some(PriceOnlyConfig {
                venues: [Venue::Bybit, Venue::Okx].into_iter().collect(),
                sweep_interval: std::time::Duration::from_secs(30),
                max_price_age: std::time::Duration::from_secs(60),
                price_source: Default::default(),
            }),
            ..CoreConfig::default()
        },
    );
    core.arm_boundary_timers(0);
    for (i, venue, order_client_id) in [(0, "bybit", "dead"), (1, "okx", "live")] {
        let req = vike_model::OrderRequest {
            venue: vike_model::Venue::from_word(venue).expect("a venue word"),
            ..stuck_request(order_client_id)
        };
        core.hot.extra_engines[i].1.submit_order(&req, 0, &mut EventBusOutbox::default());
    }
    core.cold.retired_engines.with(&mut core.rare, |v| v.push(1)); // the bybit account was stopped

    assert!(!core.stuck_ladder_covers(1) && core.stuck_ladder_covers(2));
    for now in [1500, 2500, 3500] {
        core.drive_due_timers(now);
    }
    assert!(
        core.hot.extra_engines[0].1.client.confirms.is_empty(),
        "nothing sent to the detaching client"
    );
    assert_eq!(
        core.hot.extra_engines[0].1.registry[&key("dead")].status,
        vike_model::OrderStatus::Initialized
    );
    assert!(!core.confirm_named(oid("dead")).is_some());
    assert_eq!(core.hot.extra_engines[1].1.client.confirms, vec!["live".to_string()]);
    assert_eq!(
        core.hot.extra_engines[1].1.registry[&key("live")].status,
        vike_model::OrderStatus::Rejected
    );
}
