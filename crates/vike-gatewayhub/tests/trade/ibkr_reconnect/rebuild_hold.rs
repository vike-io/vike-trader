//! W14c: the hold a rebuild over orders the rebuilt bridge cannot see puts on the session, and what releases it.

use super::*;

// ---- W14c: the rebuilt bridge is blind to the orders of the one before it; the first events of a rebuild ----

/// A hub over a `Flaky` lane (never refusing) whose restores take `slow` and whose rebuilt adapter pushes
/// `push` the moment it connects.
fn flaky_hub(
    gw: &Arc<FakeGateway>,
    rows: &Arc<Rows>,
    slow: Duration,
    push: Option<Event>,
    announce_learned: bool,
) -> (Arc<Flaky>, TradeLaneScript, SocketlessHub) {
    let scripted = TradeLaneScript::new(&["ibkr"]).with_link_watch("ibkr", watch(gw, rows));
    let lane = Arc::new(Flaky {
        inner: scripted.clone(),
        starts: Mutex::new(Vec::new()),
        refuse: 0..=0,
        slow,
        push,
        announce_learned,
    });
    let hub = SocketlessHub(AccountSessions::new(
        Arc::clone(&lane) as Arc<dyn TradeLane>,
        hub_config(),
        Arc::new(Budget::new()),
    ));
    (lane, scripted, hub)
}

/// Wait until the ring holds at least `n` events (the forwarder has stamped them).
fn ring_holds(hub: &AccountSessions, n: u64) -> bool {
    wait_until(WAIT, || {
        hub.session_status(vike_execution::testing::account_key("ibkr"))
            .is_some_and(|s| s.last_sequence >= n)
    })
}

/// Take the gateway away and bring it back with the daemon rebuilding the adapter; return the second
/// lease, opened on the old cursor, with its two leading frames (`ReplayUnavailable`, `ReconcileNow`)
/// already read.
fn lose_and_rebuild(
    gw: &FakeGateway,
    hub: &AccountSessions,
    lane: &Flaky,
    first: &TradeLeaseOpenAcceptance,
    conn: Conn,
) -> TradeLeaseOpenAcceptance {
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(hub)), "the loss is seen");
    assert!(wait_until(WAIT, || conn.ended()), "the lease ends at the loss");
    gw.reopen();
    assert!(
        wait_until(REBUILD_WAIT, || {
            lane.starts.lock().unwrap_or_else(PoisonError::into_inner).len() == 2 && adapter_up(hub)
        }),
        "the adapter is rebuilt"
    );
    let second = open(
        hub,
        "tradehub-1",
        Some(EventRingCursor {
            gateway_epoch: first.reply.gateway_epoch,
            sequence: 1,
            timestamp_ms: 0,
        }),
    );
    for _ in 0..2 {
        assert!(matches!(
            expect_frame(&second.lease),
            TradeDown::ReplayUnavailable { .. } | TradeDown::ReconcileNow { .. }
        ));
    }
    second
}

/// **The rebuilt adapter cannot cancel, modify or follow an order the lost one placed** (the IBKR bridge
/// does not learn open orders), and an engine must never believe it can. A session rebuilt over an order it
/// sent and never saw finish is HELD: a submit is a terminal reject, a cancel and a modify are advisories,
/// all with the words that say why, and none reaches the adapter. A query still goes through.
#[test]
fn a_rebuild_over_orders_that_may_rest_holds_the_session_and_refuses_every_order_verb() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let (lane, scripted, hub) = flaky_hub(&gw, &rows, Duration::ZERO, None, false);
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let a1 = scripted.adapter("ibkr", None).expect("the first adapter");
    for (cseq, order_client_id) in [(1, "c-rest"), (2, "c-done")] {
        assert_eq!(
            first
                .lease
                .handle(TradeUp::Submit { command_sequence: cseq, order: order(order_client_id) }),
            TradeLeaseHoldFlow::Continue
        );
    }
    assert!(wait_until(WAIT, || a1.submitted().len() == 2));
    // One of the two finishes (the venue cancelled it); the other rests, or is in flight: the daemon never
    // saw it finish.
    assert!(a1.emit(cancelled("c-done")));
    assert!(ring_holds(&hub, 1));
    let conn = connection(Arc::clone(&first.lease));

    let second = lose_and_rebuild(&gw, &hub, &lane, &first, conn);
    assert!(matches!(start(&second.lease, 8), AdapterReply::Running { .. }));
    let a2 = scripted.adapter("ibkr", None).expect("the rebuilt adapter");
    let connection2 = connection(Arc::clone(&second.lease));

    let handle = |up: TradeUp| assert_eq!(second.lease.handle(up), TradeLeaseHoldFlow::Continue);
    let before = vike_model::now_ms();
    handle(TradeUp::Submit { command_sequence: 1, order: order("c-new") });
    handle(TradeUp::Cancel {
        command_sequence: 2,
        order_client_id: key("c-rest"),
        intent: vike_model::OrderCancelIntent::RiskOff,
    });
    handle(TradeUp::Modify {
        command_sequence: 3,
        order: order("c-rest"),
        new_qty: Some(2.0),
        new_price: None,
        new_trigger_price: None,
    });
    handle(TradeUp::SubmitBatch {
        command_sequence: 4,
        orders: vec![order("c-b1"), order("c-b2")],
    });
    handle(TradeUp::Confirm { command_sequence: 5, order_client_id: key("c-rest") });
    assert!(connection2.wait_reason("resting orders from before the outage are not manageable"));
    assert!(wait_until(WAIT, || {
        let frames = connection2.frames.lock().unwrap_or_else(PoisonError::into_inner).clone();
        reasons(&frames).len() == 5
    }));
    let frames = connection2.frames.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let said = rejected(&frames);
    for order_client_id in ["c-new", "c-b1", "c-b2"] {
        assert!(
            said.contains(&order_client_id.to_string()),
            "{order_client_id} is rejected: {said:?}"
        );
    }
    let words = reasons(&frames);
    assert_eq!(words.len(), 5, "three rejects, a cancel advisory, a modify advisory: {words:?}");
    // The owner's 2026-11-12 ruling: the gateway's own modify refusal is stamped when it is made, never at
    // the order's creation (`trade_rig::order`'s 1_700_000_000_000) and never 0.
    let modify_stamps: Vec<i64> = frames
        .iter()
        .filter_map(|f| match f {
            TradeDown::Event { event: Event::OrderModifyRejected(r), .. } => Some(r.timestamp),
            _ => None,
        })
        .collect();
    assert!(
        matches!(modify_stamps.as_slice(), [ts] if *ts >= before),
        "{modify_stamps:?} vs {before}"
    );
    assert!(
        words
            .iter()
            .all(|w| w.contains("1 order(s)") && w.contains("c-rest") && w.contains("NOT sent")),
        "the words name the one order that may rest, and that nothing was sent: {words:?}"
    );
    assert!(
        !words.iter().any(|w| w.contains("c-done")),
        "a finished order is not named: {words:?}"
    );
    // Two calls, in this order (the handover, then the query): waiting for the first would read a half-written list.
    assert!(
        wait_until(WAIT, || a2.calls().len() >= 2),
        "the handover and the query reached the adapter: {:?}",
        a2.calls()
    );
    assert_eq!(
        a2.calls(),
        vec![
            // The handover (finding 1 of the third IBKR review): the rebuilt client is taught the symbol of every
            // order the ledger holds, before anything else reaches it.
            ExecutionCall::AdoptRestored(vec![vike_execution::RestoredOrder::new(
                key("c-rest"),
                "BTCUSDT"
            )]),
            ExecutionCall::Confirm("c-rest".into())
        ],
        "the handover, then only the query reached the rebuilt adapter, no order verb, each by its order's key"
    );
}

/// A rebuild over orders that all finished is an ordinary rebuild: the rebuilt adapter takes orders.
#[test]
fn a_rebuild_over_orders_that_all_finished_is_not_held() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let (lane, scripted, hub) = flaky_hub(&gw, &rows, Duration::ZERO, None, false);
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let a1 = scripted.adapter("ibkr", None).expect("the first adapter");
    assert_eq!(
        first.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-gone") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(wait_until(WAIT, || a1.submitted().len() == 1));
    assert!(a1.emit(cancelled("c-gone")));
    assert!(ring_holds(&hub, 1));
    let conn = connection(Arc::clone(&first.lease));

    let second = lose_and_rebuild(&gw, &hub, &lane, &first, conn);
    assert!(matches!(start(&second.lease, 8), AdapterReply::Running { .. }));
    let a2 = scripted.adapter("ibkr", None).expect("the rebuilt adapter");
    assert_eq!(
        second.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-next") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(
        wait_until(WAIT, || a2.submitted().iter().any(|o| o.order_client_id == key("c-next"))),
        "nothing may rest, so the rebuilt adapter takes the order"
    );
}

/// F4 (re-review of Part B): the fills the rebuilt bridge recovers for an order that finished while it was down
/// arrive as PARTIAL fills (it does not know the total). They add up to the quantity the order asked for, so the
/// ledger retires it, and a later rebuild is an ordinary one instead of held for ever.
#[test]
fn a_rebuild_over_an_order_whose_recovered_fills_add_up_to_its_quantity_is_not_held() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let (lane, scripted, hub) = flaky_hub(&gw, &rows, Duration::ZERO, None, false);
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let a1 = scripted.adapter("ibkr", None).expect("the first adapter");
    assert_eq!(
        first.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-pieces") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(wait_until(WAIT, || a1.submitted().len() == 1));
    // The adapter accepted the order (naming the venue's order), so the door (`OnceMemory`) judges its fills.
    // `order()` asks for 1.0: two pieces, one of them replayed. The replay of t1 is dropped before the ring, the
    // other piece t2 is not, so the ring holds three entries (the accept and the two pieces) and the door counted
    // one repeat. 0.4 + 0.6 is the whole order: the ledger (`Resting::filled`) counts each exec id once.
    assert!(a1.emit(named_accepted("c-pieces")));
    assert!(a1.emit(partial_fill("BTCUSDT", 100.0, "c-pieces", "t1", 0.4)));
    assert!(a1.emit(partial_fill("BTCUSDT", 100.0, "c-pieces", "t1", 0.4)));
    assert!(a1.emit(partial_fill("BTCUSDT", 100.0, "c-pieces", "t2", 0.6)));
    assert!(ring_holds(&hub, 3));
    assert_eq!(
        hub.session_status(vike_execution::testing::account_key("ibkr")).map(|s| s.last_sequence),
        Some(3),
        "the replayed piece took no seq, and t2 was not taken for it"
    );
    assert_eq!(
        hub.session_repeats(vike_execution::testing::account_key("ibkr")).map(|r| r.fill),
        Some(1)
    );
    let conn = connection(Arc::clone(&first.lease));

    let second = lose_and_rebuild(&gw, &hub, &lane, &first, conn);
    assert!(matches!(start(&second.lease, 8), AdapterReply::Running { .. }));
    let a2 = scripted.adapter("ibkr", None).expect("the rebuilt adapter");
    assert_eq!(
        second.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-next") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(
        wait_until(WAIT, || a2.submitted().iter().any(|o| o.order_client_id == key("c-next"))),
        "the order's fills add up to its quantity: nothing may rest, so the rebuilt adapter takes the order"
    );
}

/// Review of W14b, finding 3: the swap to the new epoch came AFTER the rebuilt bridge had pushed what it
/// found at the venue, so those events went to the old ring and were never delivered. The ring is swapped
/// before the adapter exists, and the first lease starts at its first event.
#[test]
fn what_the_rebuilt_adapter_pushes_the_moment_it_connects_reaches_the_first_lease() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let (lane, _scripted, hub) =
        flaky_hub(&gw, &rows, Duration::ZERO, Some(trade_rig::accepted("c-replayed")), false);
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let conn = connection(Arc::clone(&first.lease));

    let second = lose_and_rebuild(&gw, &hub, &lane, &first, conn);
    let got = expect_frame(&second.lease);
    assert!(
        matches!(
            &got,
            TradeDown::Event { event: Event::OrderAccepted(a), .. } if a.order_client_id == key("c-replayed")
        ),
        "the replay the rebuilt adapter pushed at connect is the first lease's first event: {got:?}"
    );
}

/// **The first-wins memory dies with the ring it guards** (`OnceMemory`, cleared where `link_restore` swaps the
/// ring, BEFORE the adapter exists). The first adapter accepted `c-rest` in the old epoch; the rebuilt bridge
/// REBINDS the same order client id the moment it connects, before any lease is attached (an open without a replayable
/// cursor clears the memory too, but only after this event has been judged), and the client's resolution of
/// an order it holds UNKNOWN waits for exactly that accept. Taken for a repeat of the lost adapter's, it would
/// be dropped and the first lease of the new epoch would never hear it.
#[test]
fn what_the_rebuilt_adapter_rebinds_at_connect_is_not_taken_for_a_repeat_of_the_lost_adapters() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let (lane, scripted, hub) =
        flaky_hub(&gw, &rows, Duration::ZERO, Some(named_accepted("c-rest")), false);
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let a1 = scripted.adapter("ibkr", None).expect("the first adapter");
    assert!(a1.emit(named_accepted("c-rest")), "the first adapter accepted c-rest");
    let conn = connection(Arc::clone(&first.lease));

    let second = lose_and_rebuild(&gw, &hub, &lane, &first, conn);
    let got = expect_frame(&second.lease);
    assert!(
        matches!(
            &got,
            TradeDown::Event { event: Event::OrderAccepted(a), .. } if a.order_client_id == key("c-rest")
        ),
        "the rebind the rebuilt adapter pushed at connect is the first lease's first event: {got:?}"
    );
}

/// Review of W14b, finding 10: the restore held the adapter lock through the venue's login, so the daemon's
/// stop (which takes it to tear the adapter down) waited for a login that can take as long as the gateway
/// takes to answer. The login holds no lock; the restore installs the adapter under the lock afterwards
/// and, finding the session retired, tears the adapter down itself.
#[test]
fn a_stop_during_a_slow_login_does_not_wait_for_it_and_leaves_no_adapter_behind() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let (lane, scripted, hub) = flaky_hub(&gw, &rows, Duration::from_millis(2_500), None, false);
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let conn = connection(Arc::clone(&first.lease));
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    gw.reopen();
    // The restore's start is asked and is now inside the login.
    assert!(wait_until(WAIT, || {
        lane.starts.lock().unwrap_or_else(PoisonError::into_inner).len() == 2
    }));
    let stopped = Instant::now();
    hub.shutdown();
    assert!(
        stopped.elapsed() < Duration::from_millis(1_000),
        "the stop waited {:?} for the login",
        stopped.elapsed()
    );
    conn.join().expect("the connection thread");
    // The login finishes later: the adapter it built is torn down by the restore, not left running.
    assert!(wait_until(WAIT, || scripted.starts() == 2), "the slow login completes");
    let a2 = scripted.adapter("ibkr", None).expect("the adapter the login built");
    assert!(wait_until(WAIT, || a2.is_detached()), "and it is torn down, not left behind");
}

/// The same blindness without an outage: a client's DIFFERENT `AdapterStart` replaces the running bridge by a
/// new one, which knows none of the orders the old one placed. A supervised session holds in that case too.
#[test]
fn a_different_start_that_replaces_the_bridge_over_resting_orders_holds_the_session_too() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let (_lane, scripted, hub) = flaky_hub(&gw, &rows, Duration::ZERO, None, false);
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let a1 = scripted.adapter("ibkr", None).expect("the first adapter");
    assert_eq!(
        first.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-rest") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(wait_until(WAIT, || a1.submitted().len() == 1));

    let mut different = start_args();
    different.rid = 8;
    different.route_key = vike_execution::testing::account_key("ibkr");
    different.symbol = "EUR.IDEALPRO.USD".into();
    assert_eq!(first.lease.handle(TradeUp::AdapterStart(different)), TradeLeaseHoldFlow::Continue);
    // The submit above was acknowledged first (a CommandAck); the start's answer follows.
    loop {
        match expect_frame(&first.lease) {
            TradeDown::CommandAck { .. } => {}
            TradeDown::AdapterReply { reply, .. } => {
                assert!(matches!(*reply, AdapterReply::Running { .. }), "{reply:?}");
                break;
            }
            other => panic!("{other:?}"),
        }
    }
    let a2 = scripted.adapter("ibkr", None).expect("the new adapter");
    let conn = connection(Arc::clone(&first.lease));
    assert_eq!(
        first.lease.handle(TradeUp::Submit { command_sequence: 2, order: order("c-new") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(conn.wait_reason("not manageable"), "the new bridge is blind to c-rest: held");
    assert!(a2.submitted().is_empty(), "and nothing reached it");
}

// ---- W14c B: the bridge reports its own death, and its learning of the venue releases the hold ------------

/// The hold exists because a rebuilt bridge could not manage the orders of the one before it. A bridge
/// that has learned the venue says so (`ExecLink{up:true}`), and the session takes order verbs again.
#[test]
fn a_held_session_is_released_when_the_rebuilt_bridge_reports_it_has_learned_the_venue() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let (lane, scripted, hub) = flaky_hub(&gw, &rows, Duration::ZERO, None, false);
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let a1 = scripted.adapter("ibkr", None).expect("the first adapter");
    assert_eq!(
        first.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-rest") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(wait_until(WAIT, || a1.submitted().len() == 1));
    let conn = connection(Arc::clone(&first.lease));

    let second = lose_and_rebuild(&gw, &hub, &lane, &first, conn);
    assert!(matches!(start(&second.lease, 8), AdapterReply::Running { .. }));
    let a2 = scripted.adapter("ibkr", None).expect("the rebuilt adapter");
    let connection2 = connection(Arc::clone(&second.lease));

    // Held: a submit is refused with the words and the adapter receives nothing.
    assert_eq!(
        second.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-held") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(connection2.wait_reason("not manageable"));
    assert!(a2.submitted().is_empty());

    // The rebuilt bridge reports it has learned the venue.
    assert!(a2.emit_execution_link(true));
    assert!(released(&second.lease, &a2), "the session takes order verbs again");
}

/// A bridge that learned the venue BEFORE the daemon finished installing it (its announcement beats the
/// install) is never held in the first place.
#[test]
fn a_bridge_that_reported_learned_before_it_was_installed_is_not_held() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let (lane, scripted, hub) = flaky_hub(&gw, &rows, Duration::ZERO, None, true);
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let a1 = scripted.adapter("ibkr", None).expect("the first adapter");
    assert_eq!(
        first.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-rest") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(wait_until(WAIT, || a1.submitted().len() == 1));
    let conn = connection(Arc::clone(&first.lease));

    let second = lose_and_rebuild(&gw, &hub, &lane, &first, conn);
    assert!(matches!(start(&second.lease, 8), AdapterReply::Running { .. }));
    let a2 = scripted.adapter("ibkr", None).expect("the rebuilt adapter");
    assert_eq!(
        second.lease.handle(TradeUp::Submit { command_sequence: 1, order: order("c-new") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(
        wait_until(WAIT, || a2.submitted().iter().any(|o| o.order_client_id == key("c-new"))),
        "no hold: the bridge had already said it learned the venue"
    );
}

/// The bridge's report that its link is down is acted on at once (a probe 30 s away does not matter), and
/// is consumed by the daemon: it reaches no client as an event.
#[test]
fn the_bridge_reporting_its_death_is_consumed_by_the_daemon_and_forwarded_nowhere() {
    vike_log::test_init();
    let Up { lane, hub, first, gw: _gateway, .. } = up_on(SLOW);
    let a1 = lane.adapter("ibkr", None).expect("the first adapter");
    let conn = connection(Arc::clone(&first.lease));
    assert!(a1.emit_execution_link(true), "a link-up of the first adapter changes nothing");
    assert!(a1.emit_execution_link(false));
    assert!(wait_until(WAIT, || a1.is_detached()), "torn down at the report");
    assert!(wait_until(WAIT, || lane.starts() == 2 && adapter_up(&hub)), "and rebuilt");
    let (frames, _) = conn.join().expect("the connection thread");
    assert!(
        frames.iter().all(|f| !matches!(f, TradeDown::Event { .. })),
        "no ExecLink reached the client as an event: {frames:?}"
    );
}
