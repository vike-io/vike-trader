//! The event ring a lease resumes from, the control queue, the live lock, the tier a client is bound at and the stop.

use super::*;

#[test]
fn a_lease_whose_writer_falls_behind_the_ring_gets_replay_unavailable_with_the_floor() {
    let lane = TradeLaneScript::new(&["binance"]);
    let mut config = hub_config();
    config.ring_events = 3;
    let hub = hub_with(&lane, config);
    let opened = open(&hub, "tradehub-1");
    start(&opened.lease);
    let adapter = adapter(&lane);
    for n in 1..=10 {
        assert!(adapter.emit(accepted(&format!("c{n}"))));
    }
    // The forwarder is a thread: wait until the ring has all ten.
    assert!(wait_until(WAIT, || hub
        .session_status(vike_execution::testing::account_key("binance"))
        .is_some_and(|s| s.last_sequence == 10)));
    // The writer now asks for its next frame: seq 1 is gone (the floor is 8).
    match expect_frame(&opened.lease) {
        TradeDown::ReplayUnavailable { floor } => assert_eq!(floor, 8),
        other => panic!("{other:?}"),
    }
    let mut sequences = Vec::new();
    while let TradeLeaseHoldNext::Frame(f) = opened.lease.next(Duration::from_millis(50)) {
        if let TradeDown::Event { sequence: seq, replayed, .. } = f {
            assert!(!replayed, "a live event is not a replay");
            sequences.push(seq);
        }
    }
    assert_eq!(sequences, [8, 9, 10]);
}

#[test]
fn a_resume_inside_the_ring_replays_in_order_and_marks_the_replay() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let first = open(&hub, "tradehub-1");
    start(&first.lease);
    let adapter = adapter(&lane);
    let epoch = first.reply.gateway_epoch;
    for n in 1..=3 {
        adapter.emit(accepted(&format!("c{n}")));
    }
    first.lease.close();
    first.lease.finish();
    for n in 4..=6 {
        adapter.emit(accepted(&format!("c{n}")));
    }
    let mut req = open_request("tradehub-1", AccountTier::Demo);
    req.resume = Some(EventRingCursor { gateway_epoch: epoch, sequence: 3, timestamp_ms: 0 });
    // The forwarder is a thread: let it stamp all six before the client comes back.
    assert!(wait_until(WAIT, || hub
        .session_status(vike_execution::testing::account_key("binance"))
        .is_some_and(|s| s.last_sequence == 6)));
    let second = hub.open(req).expect("accepted");
    let mut got = Vec::new();
    while let TradeLeaseHoldNext::Frame(f) = second.lease.next(Duration::from_millis(100)) {
        if let TradeDown::Event { sequence: seq, replayed, .. } = f {
            got.push((seq, replayed));
        }
    }
    assert_eq!(got, [(4, true), (5, true), (6, true)]);
    adapter.emit(accepted("c7"));
    match expect_frame(&second.lease) {
        TradeDown::Event { sequence: 7, replayed: false, .. } => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_full_control_queue_ends_the_lease_too_slow_after_what_it_holds() {
    let lane = TradeLaneScript::new(&["binance"]);
    let mut config = hub_config();
    config.control_queue = 2;
    let hub = hub_with(&lane, config);
    let opened = open(&hub, "tradehub-1");
    for _ in 0..5 {
        opened.lease.handle(TradeUp::Ping);
    }
    assert!(matches!(expect_frame(&opened.lease), TradeDown::Pong));
    assert!(matches!(expect_frame(&opened.lease), TradeDown::Pong));
    assert!(matches!(next(&opened.lease), TradeLeaseHoldNext::Bye(TradeBye::TooSlow)));
}

#[test]
fn the_live_lock_is_claimed_at_open_held_for_the_session_and_freed_at_the_final_detach() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let lane = TradeLaneScript::new(&["binance"])
        .with_tier("binance", None, Ok(AccountTier::Live))
        .with_arming(live_table());
    let mut config = hub_config();
    config.state_dir = Some(dir.path().to_path_buf());
    let hub = hub_with(&lane, config);
    let opened = hub.open(open_request("tradehub-1", AccountTier::Live)).expect("live opens");
    assert_eq!(
        opened.reply.project_token.len(),
        32,
        "the project token was made in the state directory"
    );
    // Another process on the account (stood in for by a second claim in this one) is refused.
    let refused = vike_boot::live_lock::LiveLock::acquire(
        dir.path(),
        vike_execution::testing::account_key("binance"),
    )
    .expect_err("the daemon holds the account");
    assert_eq!(refused.kind(), std::io::ErrorKind::AddrInUse);
    // A lease flap keeps the claim: the account is the session's, not the connection's. ⚠ Only a session
    // that RUNS an adapter outlives its lease: the reaper (every `REAPER_TICK`) retires a leaseless session
    // with no adapter and no supervisor at once, so without this start a tick between the flap and the
    // check drops the claim (the flake under load; `trade_roster/trade_live_lock.rs` waits the same way).
    assert!(matches!(start(&opened.lease), AdapterReply::Running { .. }));
    opened.lease.close();
    opened.lease.finish();
    assert!(
        vike_boot::live_lock::LiveLock::acquire(
            dir.path(),
            vike_execution::testing::account_key("binance")
        )
        .is_err()
    );
    // A final detach frees it.
    let again = hub.open(open_request("tradehub-1", AccountTier::Live)).expect("reopens");
    again.lease.handle(TradeUp::Detach { phase: DetachPhase::Final });
    again.lease.close();
    again.lease.finish();
    assert!(
        vike_boot::live_lock::LiveLock::acquire(
            dir.path(),
            vike_execution::testing::account_key("binance")
        )
        .is_ok(),
        "the claim was not released at the final detach"
    );
}

#[test]
fn a_live_account_another_process_holds_is_a_lease_refusal_with_the_locks_own_words() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let held = vike_boot::live_lock::LiveLock::acquire(
        dir.path(),
        vike_execution::testing::account_key("binance"),
    )
    .expect("held elsewhere");
    let lane = TradeLaneScript::new(&["binance"])
        .with_tier("binance", None, Ok(AccountTier::Live))
        .with_arming(live_table());
    let mut config = hub_config();
    config.state_dir = Some(dir.path().to_path_buf());
    let hub = hub_with(&lane, config);
    match hub.open(open_request("tradehub-1", AccountTier::Live)) {
        // A LEASE refusal (the whole live mount is refused), not an account's `TradeRefused`.
        Err(TradeLeaseOpenRefusal::LeaseHeld { holder_key_id, .. }) => {
            assert!(
                holder_key_id.contains("another live process already trades the binance account"),
                "{holder_key_id}"
            );
        }
        other => panic!("{:?}", other.map(|o| o.reply)),
    }
    assert_eq!(hub.sessions(), 0, "a refused open leaves no session behind");
    drop(held);
    assert!(hub.open(open_request("tradehub-1", AccountTier::Live)).is_ok());
}

#[test]
fn a_demo_account_claims_no_live_lock() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let lane = TradeLaneScript::new(&["binance"]).with_arming(live_table());
    let mut config = hub_config();
    config.state_dir = Some(dir.path().to_path_buf());
    let hub = hub_with(&lane, config);
    let _opened = open(&hub, "tradehub-1");
    assert!(
        vike_boot::live_lock::LiveLock::acquire(
            dir.path(),
            vike_execution::testing::account_key("binance")
        )
        .is_ok()
    );
}

fn live_table() -> ArmingTableWire {
    ArmingTableWire {
        properties: Default::default(),
        rows: vec![ArmingRowWire {
            venue: vike_model::Venue::Binance,
            label: vike_model::accounts::account_keys::AccountLabel::Default,
            tier: Some(AccountTier::Live),
            effective: Some(AccountTier::Live),
            block_word: ArmingBlock::None.into(),
            account_ids: vec![1],
            book: None,
        }],
        key_changed: Vec::new(),
        start_inputs: Default::default(),
    }
}

#[test]
fn a_client_bound_at_another_tier_never_serves_an_order() {
    let lane = TradeLaneScript::new(&["binance"]).with_start(
        "binance",
        None,
        ScriptedStart::live().bound_tier(AccountTier::Live),
    );
    let hub = hub_with(&lane, hub_config());
    let opened = open(&hub, "tradehub-1");
    match start(&opened.lease) {
        AdapterReply::NotRunning { block_word, refusal_text } => {
            assert_eq!(
                block_word,
                vike_model::ArmingBlockWire::Known(vike_model::ArmingBlock::AdapterFailed)
            );
            assert!(refusal_text.contains("tier interlock"), "{refusal_text}");
        }
        other => panic!("{other:?}"),
    }
    let adapter = adapter(&lane);
    assert!(adapter.is_detached(), "the wrongly bound client was detached at once");
    // An order now has no adapter to reach: rejected, not sent.
    opened.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c1") });
    assert!(adapter.submitted().is_empty());
}

#[test]
fn a_refused_start_is_not_running_with_the_bridges_own_words() {
    let lane = TradeLaneScript::new(&["binance"]).with_start(
        "binance",
        None,
        ScriptedStart::refuse(ArmingBlock::NoCredentials, "binance: no demo key set is stored"),
    );
    let hub = hub_with(&lane, hub_config());
    let opened = open(&hub, "tradehub-1");
    match start(&opened.lease) {
        AdapterReply::NotRunning { block_word, refusal_text } => {
            assert_eq!(
                block_word,
                vike_model::ArmingBlockWire::Known(vike_model::ArmingBlock::NoCredentials)
            );
            assert_eq!(refusal_text, "binance: no demo key set is stored");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_lease_table_has_a_bound() {
    let lane = TradeLaneScript::new(&["binance", "okx"]);
    let mut config = hub_config();
    config.max_leases = 1;
    let hub = hub_with(&lane, config);
    let _first = open(&hub, "tradehub-1");
    let mut second = open_request("tradehub-1", AccountTier::Demo);
    second.account.venue = vike_model::Venue::Okx;
    match hub.open(second) {
        Err(TradeLeaseOpenRefusal::Error(text)) => assert!(text.contains("trade leases"), "{text}"),
        other => panic!("{:?}", other.map(|o| o.reply)),
    }
}

#[test]
fn the_daemons_stop_ends_every_lease_and_detaches_every_adapter() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let opened = open(&hub, "tradehub-1");
    start(&opened.lease);
    let adapter = adapter(&lane);
    let lease = Arc::clone(&opened.lease);
    let finisher = std::thread::Builder::new()
        .name("test-finisher".into())
        .spawn(move || {
            // The connection's thread: sees the Bye, ends, finishes.
            while !matches!(
                lease.next(Duration::from_millis(50)),
                TradeLeaseHoldNext::Bye(TradeBye::ServerStopping)
            ) {}
            lease.close();
            lease.finish();
        })
        .expect("spawn");
    hub.shutdown();
    finisher.join().expect("joined");
    assert!(adapter.is_detached());
    assert_eq!(hub.sessions(), 0);
    assert!(matches!(
        hub.open(open_request("late", AccountTier::Demo)),
        Err(TradeLeaseOpenRefusal::Error(text)) if text.contains("stopping")
    ));
}
