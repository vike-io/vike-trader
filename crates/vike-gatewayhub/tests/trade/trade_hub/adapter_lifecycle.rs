//! What a session's adapter outlives and what ends it: a lease, a different start, a final detach, the orphan reaper.

use super::*;

#[test]
fn the_adapter_outlives_a_lease_and_the_same_start_is_answered_from_the_running_one() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let first = open(&hub, "tradehub-1");
    assert!(matches!(start(&first.lease), AdapterReply::Running { .. }));
    first.lease.close();
    first.lease.finish();
    assert!(
        !adapter(&lane).is_detached(),
        "a lease ending is not an adapter ending (owner ruling D6)"
    );
    assert_eq!(hub.sessions(), 1);
    assert_eq!(hub.leases(), 0);

    let second = open(&hub, "tradehub-1");
    assert!(matches!(start(&second.lease), AdapterReply::Running { .. }));
    assert_eq!(lane.starts(), 1, "the same start did not start a second adapter");
}

/// **The venue's word on an account's stated leverage rides the start reply** (decision 0181): the
/// lane's answer is in `AdapterReply::Running::leverage_cap`, a lane with none answers `None` (the
/// default every other venue has), and the same start answered from the RUNNING adapter asks the lane
/// afresh instead of replaying the first answer.
#[test]
fn the_start_reply_carries_the_lanes_leverage_confirmation() {
    let cap = |reply: AdapterReply| match reply {
        AdapterReply::Running { leverage_cap, .. } => leverage_cap,
        other => panic!("{other:?}"),
    };
    let plain = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&plain, hub_config());
    assert_eq!(cap(start(&open(&hub, "tradehub-1").lease)), None, "nothing to confirm: none");

    let lane = TradeLaneScript::new(&["binance"]).with_leverage_cap("binance", Ok(20.0));
    let hub = hub_with(&lane, hub_config());
    let first = open(&hub, "tradehub-1");
    assert_eq!(cap(start(&first.lease)), Some(Ok(20.0)));
    first.lease.close();
    first.lease.finish();
    let lane2 = lane.clone().with_leverage_cap("binance", Err("down".to_string()));
    assert_eq!(lane2.starts(), 1);
    let second = open(&hub, "tradehub-1");
    assert_eq!(
        cap(start(&second.lease)),
        Some(Err("down".to_string())),
        "the running adapter's reply is refreshed with the lane's current answer"
    );
    assert_eq!(lane.starts(), 1, "and it did not start a second adapter");
}

#[test]
fn a_different_start_tears_the_running_adapter_down_first() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let opened = open(&hub, "tradehub-1");
    start(&opened.lease);
    let old = adapter(&lane);
    let mut other = start_args();
    other.rid = 8;
    other.symbol = "ETHUSDT".into();
    other.route_key = vike_execution::testing::account_key("binance");
    opened.lease.handle(TradeUp::AdapterStart(other));
    assert!(matches!(expect_frame(&opened.lease), TradeDown::AdapterReply { rid: 8, .. }));
    assert!(old.is_detached(), "the old adapter was detached before the new one started");
    assert_eq!(lane.starts(), 2);
}

/// **The account's asked leverage is part of "the same start"** (decision 0182): a start that now asks
/// a venue that posts a leverage to hold N is a different start from the one the running adapter was
/// built for, so the old adapter is torn down and a fresh one is started (its bridge posts N), and
/// the SAME ask answered again is answered from the running adapter.
#[test]
fn a_changed_asked_leverage_is_a_different_start() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let opened = open(&hub, "tradehub-1");
    start(&opened.lease);
    let old = adapter(&lane);
    let mut asks = start_args();
    asks.rid = 8;
    asks.route_key = vike_execution::testing::account_key("binance");
    asks.account_leverage = Some(10.0);
    opened.lease.handle(TradeUp::AdapterStart(asks.clone()));
    assert!(matches!(expect_frame(&opened.lease), TradeDown::AdapterReply { rid: 8, .. }));
    assert!(old.is_detached(), "the adapter built for no ask is gone");
    assert_eq!(lane.starts(), 2);
    // The same ask again (a reconnecting tradehub): the running adapter answers.
    asks.rid = 9;
    opened.lease.handle(TradeUp::AdapterStart(asks));
    assert!(matches!(expect_frame(&opened.lease), TradeDown::AdapterReply { rid: 9, .. }));
    assert_eq!(lane.starts(), 2, "the same ask did not start a third adapter");
}

/// The daemon's half of the race `no_order_vanishes` caught once under load: with no adapter a submit is
/// acknowledged and rejected into the ring, and a takeover's goodbye raised before the writer reached the ring is
/// written ahead of the reject. The client that wrote the order therefore names it (`Shared::with_unanswered`).
#[test]
fn a_takeovers_goodbye_overtakes_a_reject_still_in_the_ring() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let opened = open(&hub, "tradehub-1");
    assert_eq!(
        opened.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("s0") }),
        TradeLeaseHoldFlow::Continue
    );
    opened.lease.bye(TradeBye::Takeover { by_key_id: "nk-other".to_string() });
    assert!(matches!(expect_frame(&opened.lease), TradeDown::CommandAck { command_sequence: 1 }));
    assert!(matches!(next(&opened.lease), TradeLeaseHoldNext::Bye(TradeBye::Takeover { .. })));
    opened.lease.close();
    opened.lease.finish();
}

#[test]
fn a_final_detach_tears_the_adapter_down_and_retires_the_session() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let opened = open(&hub, "tradehub-1");
    start(&opened.lease);
    let adapter = adapter(&lane);
    assert_eq!(
        opened.lease.handle(TradeUp::Detach { phase: DetachPhase::Begin }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(!adapter.is_detached(), "phase one raises nothing on the daemon's adapter");
    assert_eq!(
        opened.lease.handle(TradeUp::Detach { phase: DetachPhase::Final }),
        TradeLeaseHoldFlow::End
    );
    assert!(matches!(next(&opened.lease), TradeLeaseHoldNext::Bye(TradeBye::ClientClosed)));
    opened.lease.close();
    opened.lease.finish();
    assert!(adapter.is_detached());
    let calls = adapter.calls();
    let begin = calls.iter().position(|c| *c == ExecutionCall::BeginDetach).expect("begin_detach");
    let end = calls.iter().position(|c| *c == ExecutionCall::Detach).expect("detach");
    assert!(begin < end, "phase one before phase two: {calls:?}");
    assert_eq!(hub.sessions(), 0);
    // The next open starts from nothing: a new adapter, a new ring.
    let again = open(&hub, "tradehub-1");
    start(&again.lease);
    assert_eq!(lane.starts(), 2);
    assert_eq!(again.reply.event_ring_floor, Some(0));
}

#[test]
fn an_orphaned_session_is_reaped_after_the_ttl() {
    let lane = TradeLaneScript::new(&["binance"]);
    let mut config = hub_config();
    config.orphan_ttl = Duration::from_millis(200);
    let hub = hub_with(&lane, config);
    let opened = open(&hub, "tradehub-1");
    start(&opened.lease);
    let adapter = adapter(&lane);
    opened.lease.close();
    opened.lease.finish();
    assert!(wait_until(WAIT, || adapter.is_detached()), "nobody came back and the adapter stayed");
    assert!(wait_until(WAIT, || hub.sessions() == 0));
}

#[test]
fn a_session_with_a_lease_is_never_reaped() {
    let lane = TradeLaneScript::new(&["binance"]);
    let mut config = hub_config();
    config.orphan_ttl = Duration::from_millis(50);
    let hub = hub_with(&lane, config);
    let opened = open(&hub, "tradehub-1");
    start(&opened.lease);
    std::thread::sleep(Duration::from_millis(1_300));
    assert!(!adapter(&lane).is_detached());
    assert_eq!(hub.sessions(), 1);
    drop(opened);
}
