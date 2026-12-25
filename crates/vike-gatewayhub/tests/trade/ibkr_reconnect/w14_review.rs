//! Review of W14: the window of the loss, a refused start and a live rebuild.

use super::*;

/// Review finding 4: commands queued behind the one in the bridge's hands when the loss is seen used to
/// run against the dying bridge. They are answered instead: a submit with the terminal reject that says
/// NOT sent (which is true: it never left the daemon), written to the client before the lease ends.
#[test]
fn commands_queued_at_the_loss_are_answered_not_sent() {
    let Up { gw, lane, hub, first, .. } = up();
    let a1 = lane.adapter("ibkr", None).expect("the first adapter");
    // The first submit blocks inside the exec client (the bridge is busy) until the gate opens.
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let hold = Arc::clone(&gate);
    a1.on_submit(move |_, _| {
        let (open, cv) = &*hold;
        let mut open = open.lock().unwrap_or_else(PoisonError::into_inner);
        let deadline = Instant::now() + WAIT;
        while !*open && Instant::now() < deadline {
            open = cv
                .wait_timeout(open, Duration::from_millis(50))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    });
    let conn = connection_paced(Arc::clone(&first.lease), Duration::from_millis(120));
    for (cseq, order_client_id) in [(1, "c-1"), (2, "c-2"), (3, "c-3")] {
        assert_eq!(
            first
                .lease
                .handle(TradeUp::Submit { command_sequence: cseq, order: order(order_client_id) }),
            TradeLeaseHoldFlow::Continue
        );
    }
    assert!(wait_until(WAIT, || a1.submitted().len() == 1), "c-1 is in the bridge's hands");

    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)), "the loss is seen");
    // The bridge's call returns; the queue behind it must not be handed to it.
    {
        let (open, cv) = &*gate;
        *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
        cv.notify_all();
    }
    assert!(wait_until(WAIT, || conn.ended()), "the lease ends at the loss");
    let (frames, _) = conn.join().expect("the connection thread");
    let said = rejected(&frames);
    assert!(said.contains(&"c-2".to_string()) && said.contains(&"c-3".to_string()), "{said:?}");
    assert!(
        reasons(&frames).iter().filter(|r| r.contains("NOT sent")).count() >= 2,
        "the queued orders are rejected with the words that they were not sent"
    );
    assert!(
        !said.contains(&"c-1".to_string()),
        "the order in the bridge's hands is not judged here"
    );
    let sent: Vec<String> =
        a1.submitted().iter().map(|o| table().render(o.order_client_id).to_string()).collect();
    assert_eq!(sent, ["c-1"], "nothing queued behind it reached the dying adapter");
}

/// Review finding 4, second half: the teardown used to pre-empt the bridge's own naming of the orders in
/// flight. A loss the PROBE found waits a bounded moment for a bridge that REPORTS (scripted here; today's
/// IBKR bridge reports nothing, so in production this wait always runs out) before the adapter is torn down.
#[test]
fn a_loss_found_by_the_probe_waits_for_the_bridge_to_name_its_orders_before_the_teardown() {
    vike_log::test_init();
    // A probe every 100 ms: the second failed probe is the loss; the grace is five probe periods.
    const PROBE_100: VenueLinkReconnectSchedule = VenueLinkReconnectSchedule {
        probe_every: Duration::from_millis(100),
        first_wait: Duration::from_millis(40),
        max_wait: Duration::from_millis(160),
        probation: Duration::ZERO,
    };
    let Up { gw, lane, first, hub: _hub, .. } = up_on(PROBE_100);
    let a1 = lane.adapter("ibkr", None).expect("the first adapter");
    let conn = connection(Arc::clone(&first.lease));
    let reported = Arc::new(AtomicBool::new(false));
    {
        let (reported, a1) = (Arc::clone(&reported), a1.clone());
        gw.close();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(350));
            reported.store(true, Ordering::SeqCst);
            a1.emit_execution_link(false);
        });
    }
    assert!(wait_until(WAIT, || a1.is_detached()), "the adapter is torn down");
    assert!(
        reported.load(Ordering::SeqCst),
        "the bridge was given the moment to report before it was torn down"
    );
    assert!(wait_until(WAIT, || conn.ended()));
}

/// Review finding 9: a client's DIFFERENT `AdapterStart` tears the old adapter down, the venue refuses
/// the new one, and the old supervisor used to stay: a session with no adapter and a live supervisor
/// that nothing reaps and nothing can restore.
#[test]
fn a_refused_client_start_leaves_no_supervisor_behind() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let scripted = TradeLaneScript::new(&["ibkr"]).with_link_watch("ibkr", watch(&gw, &rows));
    // Start 1 is the client's first; start 2 (a different start) is refused.
    let lane = Arc::new(Flaky {
        inner: scripted,
        starts: Mutex::new(Vec::new()),
        refuse: 2..=2,
        slow: Duration::ZERO,
        push: None,
        announce_learned: false,
    });
    let hub = SocketlessHub(AccountSessions::new(
        Arc::clone(&lane) as Arc<dyn TradeLane>,
        hub_config(),
        Arc::new(Budget::new()),
    ));
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));

    let mut different = start_args();
    different.rid = 8;
    different.route_key = vike_execution::testing::account_key("ibkr");
    different.symbol = "EUR.IDEALPRO.USD".into();
    assert_eq!(first.lease.handle(TradeUp::AdapterStart(different)), TradeLeaseHoldFlow::Continue);
    match expect_frame(&first.lease) {
        TradeDown::AdapterReply { reply, .. } => {
            assert!(matches!(*reply, AdapterReply::NotRunning { .. }), "{reply:?}")
        }
        other => panic!("{other:?}"),
    }
    // The client goes away. A session with no adapter, no lease and no supervisor is an orphan.
    first.lease.close();
    first.lease.finish();
    assert!(
        wait_until(WAIT, || hub.sessions() == 0),
        "the orphan with no adapter is reaped: no supervisor is left holding it"
    );
}

/// Review finding 6: a LIVE rebuild is unattended, so the rows are asked once more right before the
/// start, not only at the top of the pass. The first read after the port returns says live, the one
/// right before the start says the account was deactivated: no live adapter is started.
#[test]
fn a_live_rebuild_asks_the_rows_again_right_before_the_start() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Live));
    let lane = TradeLaneScript::new(&["ibkr"])
        .with_tier("ibkr", None, Ok(AccountTier::Live))
        .with_link_watch("ibkr", watch(&gw, &rows));
    let hub = hub_over(lane.clone());
    let first = hub
        .open(request_at("tradehub-1", AccountTier::Live, None))
        .map_err(|e| format!("{e:?}"))
        .expect("the live open is accepted");
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let _connection = connection(Arc::clone(&first.lease));
    assert!(adapter_up(&hub));

    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    // Once the port is back: the first read (the pass's verdict) says live, every later one says the
    // account is no longer active.
    let after = Arc::new(AtomicUsize::new(0));
    {
        let (gw, after) = (Arc::clone(&gw), Arc::clone(&after));
        rows.scripted(move |_| {
            if gw.is_open() && after.fetch_add(1, Ordering::SeqCst) >= 1 {
                Err(ArmingBlock::AccountInactive)
            } else {
                Ok(AccountTier::Live)
            }
        });
    }
    gw.reopen();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        lane.starts(),
        1,
        "no live adapter is started after the rows said the account stopped"
    );
    assert!(!adapter_up(&hub));
}

#[test]
fn a_live_session_is_rebuilt_unattended_while_the_account_is_still_active() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Live));
    let lane = TradeLaneScript::new(&["ibkr"])
        .with_tier("ibkr", None, Ok(AccountTier::Live))
        .with_link_watch("ibkr", watch(&gw, &rows));
    let hub = hub_over(lane.clone());
    let first = hub
        .open(request_at("tradehub-1", AccountTier::Live, None))
        .map_err(|e| format!("{e:?}"))
        .expect("the live open is accepted");
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let _connection = connection(Arc::clone(&first.lease));
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    gw.reopen();
    assert!(wait_until(WAIT, || lane.starts() == 2 && adapter_up(&hub)));
}

/// Review finding 9: the reconcile a restore owes went to `inner.lease` if one was still set, even when
/// that lease's connection was already going away (it never finished inside the fence), and was lost
/// there. It now waits for the next lease like any request made while nobody is attached.
#[test]
fn the_reconcile_a_restore_owes_is_not_sent_into_a_lease_that_is_going_away() {
    let Up { gw, lane, hub, first, .. } = up();
    // The connection is closed but never finished: no thread plays its writer, so the session still holds
    // it when the loss and the restore come.
    first.lease.close();
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)), "the loss is seen");
    gw.reopen();
    assert!(
        wait_until(WAIT, || lane.starts() == 2 && adapter_up(&hub)),
        "and the session is rebuilt"
    );
    first.lease.finish();

    let second = open(
        &hub,
        "tradehub-1",
        Some(EventRingCursor {
            gateway_epoch: first.reply.gateway_epoch,
            sequence: 1,
            timestamp_ms: 0,
        }),
    );
    let mut owed = false;
    for _ in 0..2 {
        if matches!(expect_frame(&second.lease), TradeDown::ReconcileNow { .. }) {
            owed = true;
        }
    }
    assert!(owed, "the reconcile owed at the restore is the new lease's first frame, not lost");
}
