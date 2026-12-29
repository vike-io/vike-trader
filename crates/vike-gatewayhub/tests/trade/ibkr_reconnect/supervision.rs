//! What the supervisor supervises and for how long: no watch, a retired session, a stop, a client start, a slow rebuild.

use super::*;

#[test]
fn a_venue_without_a_watch_is_not_supervised() {
    let gw = FakeGateway::start();
    let lane = TradeLaneScript::new(&["ibkr"]);
    let hub = hub_over(lane.clone());
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    gw.close();
    std::thread::sleep(Duration::from_millis(200));
    assert!(adapter_up(&hub));
    assert_eq!(lane.starts(), 1);
}

#[test]
fn a_retired_session_is_never_revived() {
    let Up { gw, lane, hub, first, .. } = up();
    assert_eq!(
        first.lease.handle(TradeUp::Detach { phase: DetachPhase::Final }),
        TradeLeaseHoldFlow::End
    );
    first.lease.close();
    first.lease.finish();
    assert_eq!(hub.sessions(), 0, "the final detach retired the session");
    gw.close();
    std::thread::sleep(Duration::from_millis(150));
    gw.reopen();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(lane.starts(), 1, "a detached account's gateway coming back starts nothing");
}

#[test]
fn a_stop_while_the_session_is_down_does_not_hang() {
    let Up { gw, hub, first, .. } = up();
    let conn = connection(Arc::clone(&first.lease));
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    let started = Instant::now();
    hub.shutdown();
    assert!(started.elapsed() < Duration::from_secs(6), "the stop was not held by the supervisor");
    conn.join().expect("the connection thread");
}

#[test]
fn a_client_start_after_the_reconnect_gave_up_starts_afresh() {
    let Up { gw, rows, lane, hub, first } = up();
    let conn = connection(Arc::clone(&first.lease));
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    rows.answer_with_the_gateway_back(&gw, Err(ArmingBlock::AccountInactive));
    assert!(wait_until(WAIT, || conn.ended()), "the lease was ended at the loss");
    first.lease.close();
    conn.join().expect("the connection thread");
    // The operator re-activates the account and the tradehub starts the adapter again. (The redial is
    // accepted only once the session has given up: see `gave_up_then_reopened`.)
    let second = redial_until_accepted(&hub, "tradehub-1");
    assert_eq!(lane.starts(), 1, "the rows said no with the gateway back: nothing was restored");
    assert!(matches!(start(&second.lease, 11), AdapterReply::Running { .. }));
    assert_eq!(lane.starts(), 2, "the client's own start is not refused by the old giving up");
    assert!(adapter_up(&hub));
}

/// **End to end with the REAL client**: the platform is told at the LOSS, not at the restore. The
/// client's `ExecLink` goes down (and `Disconnected` per mounted key) while the gateway is still away, and
/// stays down for as long as the daemon refuses its redial; it comes up (and `Live`) only when the venue
/// session is back. The new epoch makes the client reconcile, and the adapter it finds is the rebuilt one.
#[test]
fn the_real_client_is_told_at_the_loss_and_again_at_the_restore() {
    use vike_execution::Ingest;
    use vike_gatewayhub::testkit::gateway::TradeKit;
    use vike_gatewayhub_client::trade::{
        TradeAccount, TradeLeaseBuilder, TradeLinkMountedKeys, TradeLinkSignalCore,
    };
    use vike_model::FeedStatus;

    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let lane = TradeLaneScript::new(&["ibkr"]).with_link_watch("ibkr", watch(&gw, &rows));
    let rig = trade_rig::rig_with(lane.clone(), trade_rig::quick_config(), TradeKit::default());

    let (tx, mut rx) = vike_execution::event_channel(4096);
    let mut events = tx.routed(vike_execution::testing::account_key("ibkr"));
    // the lane stands in for a core's: a lease keys its orders in the lane's table
    events.sessions = Some(vike_order_sessions::test_support::table());
    let account = TradeAccount {
        client_id: "tradehub-1".to_string(),
        tier: AccountTier::Demo,
        route_key: vike_execution::testing::account_key("ibkr"),
    };
    let keys = TradeLinkMountedKeys::new();
    keys.add(vike_model::Venue::Ibkr, "EUR.IDEALPRO.USD");
    let signal = TradeLinkSignalCore::new(&events, &account, keys);
    let session = TradeLeaseBuilder::new(rig.gw.trade_link(), account, events)
        .with_timings(trade_rig::fast_trade_timings())
        .with_signal(Arc::new(signal))
        .open()
        .expect("the lease opens");
    assert!(matches!(
        session.start_adapter(start_args()).expect("answered"),
        AdapterReply::Running { .. }
    ));
    assert!(session.status().expect("status").adapter_up);

    fn note(seen: &mut Vec<(&'static str, bool)>, ingest: Ingest) {
        match ingest {
            Ingest::TradeLink(u) => seen.push(("execution_link", u.up)),
            Ingest::StreamStatus(s) if s.status == FeedStatus::Disconnected => {
                seen.push(("stream", false));
            }
            Ingest::StreamStatus(s) if s.status == FeedStatus::Live => {
                seen.push(("stream", true));
            }
            _ => {}
        }
    }
    let mut seen: Vec<(&'static str, bool)> = Vec::new();
    let mut drain = |seen: &mut Vec<(&'static str, bool)>| {
        while let Ok(i) = rx.try_recv() {
            note(seen, i);
        }
    };
    drain(&mut seen);
    assert!(seen.is_empty(), "the first connection announces nothing: {seen:?}");

    // The gateway goes away: the platform hears of it NOW, with the gateway still gone.
    gw.close();
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !(seen.contains(&("execution_link", false)) && seen.contains(&("stream", false)))
    {
        drain(&mut seen);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        seen.contains(&("execution_link", false)) && seen.contains(&("stream", false)),
        "ExecLink down and Disconnected arrive while the gateway is still away: {seen:?}"
    );
    assert_eq!(lane.starts(), 1, "the gateway has not come back yet");

    // The client redials and is refused for as long as the venue is away: it must not say `Live`.
    std::thread::sleep(Duration::from_millis(1_200));
    drain(&mut seen);
    assert!(
        !seen.contains(&("execution_link", true)) && !seen.contains(&("stream", true)),
        "no link-up is announced while the venue session is down: {seen:?}"
    );

    // The venue is back: ExecLink up, Live, a reconcile on the new epoch.
    gw.reopen();
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline
        && !(seen.contains(&("execution_link", true)) && seen.contains(&("stream", true)))
    {
        drain(&mut seen);
        std::thread::sleep(Duration::from_millis(10));
    }
    let pos = |what: (&'static str, bool)| seen.iter().position(|s| *s == what);
    assert!(
        pos(("execution_link", false)) < pos(("execution_link", true))
            && pos(("execution_link", false)).is_some(),
        "ExecLink down, then up: {seen:?}"
    );
    assert!(
        pos(("stream", false)) < pos(("stream", true)) && pos(("stream", false)).is_some(),
        "Disconnected, then Live, per mounted key: {seen:?}"
    );
    assert_eq!(
        seen.iter().filter(|s| **s == ("execution_link", false)).count(),
        1,
        "one loss, one ExecLink down: {seen:?}"
    );
    assert!(wait_until(WAIT, || session.status().is_ok_and(|s| s.adapter_up)));
    assert_eq!(
        lane.starts(),
        2,
        "the client's redial found the rebuilt adapter and started no third"
    );
}

/// An open that arrives while the restore's start is inside the venue's (slow) login is refused AT ONCE:
/// it used to wait on the session's open lock for the whole login, and so did the reaper and the daemon's
/// stop. The command arriving in the same window is the lease's, which no longer exists: the client is
/// refused with words and retries on its own schedule.
#[test]
fn an_open_during_a_slow_rebuild_is_refused_at_once_and_does_not_wait_for_the_login() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let scripted = TradeLaneScript::new(&["ibkr"]).with_link_watch("ibkr", watch(&gw, &rows));
    let lane = Arc::new(Flaky {
        inner: scripted.clone(),
        starts: Mutex::new(Vec::new()),
        refuse: 0..=0,
        slow: Duration::from_millis(1_500),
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
    let conn = connection(Arc::clone(&first.lease));
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    gw.reopen();
    // The restore's start is asked and takes 1.5 s.
    assert!(wait_until(WAIT, || {
        lane.starts.lock().unwrap_or_else(PoisonError::into_inner).len() == 2
    }));
    let asked = Instant::now();
    let text = refusal_text(hub.open(request("tradehub-1", None)));
    assert!(
        asked.elapsed() < Duration::from_millis(700),
        "the open waited {:?} on the login",
        asked.elapsed()
    );
    assert!(text.contains("re-establishing"), "{text}");
    assert!(wait_until(WAIT, || adapter_up(&hub)), "the rebuild completes");
    conn.join().expect("the connection thread");
    // The client's redial now succeeds: it finds the rebuilt session.
    let _second = open(&hub, "tradehub-1", None);
}

#[test]
fn a_session_with_no_client_attached_is_still_brought_back_and_not_reaped_meanwhile() {
    let Up { gw, lane, hub, first, .. } = up();
    first.lease.close();
    first.lease.finish();
    assert_eq!(hub.sessions(), 1, "the orphan keeps its adapter for the orphan timeout");
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)));
    // Longer than the reaper's tick: a session waiting to be rebuilt is not an orphan with no adapter.
    std::thread::sleep(Duration::from_millis(1_300));
    assert_eq!(hub.sessions(), 1, "the supervised session was not reaped while it is down");
    gw.reopen();
    assert!(
        wait_until(WAIT, || lane.starts() == 2 && adapter_up(&hub)),
        "and it is rebuilt (starts {}, status {:?}, sessions {})",
        lane.starts(),
        hub.session_status(vike_execution::testing::account_key("ibkr")),
        hub.sessions()
    );
    // The next client finds a new epoch and the reconcile it is owed.
    let second = open(
        &hub,
        "tradehub-1",
        Some(EventRingCursor {
            gateway_epoch: first.reply.gateway_epoch,
            sequence: 1,
            timestamp_ms: 0,
        }),
    );
    assert_ne!(second.reply.gateway_epoch, first.reply.gateway_epoch);
    let mut owed = false;
    for _ in 0..2 {
        if matches!(expect_frame(&second.lease), TradeDown::ReconcileNow { .. }) {
            owed = true;
        }
    }
    assert!(owed, "the reconcile owed while nobody was attached is the new lease's first frame");
}
