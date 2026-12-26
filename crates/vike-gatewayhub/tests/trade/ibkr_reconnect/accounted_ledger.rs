//! Review 18, R1: the hold lifts only over an ACCOUNTED ledger (on demo, or with the rest named).

use super::*;

// ---- review 18, R1: the hold lifts only over an ACCOUNTED ledger (demo: or with the rest named) ---------

/// Everything `up()` + two orders + a rebuild needs, at `tier`: the first lease with `c-rest` and `c-gone`
/// sent (neither finished), the gateway lost and back, the second lease open with its leading frames read,
/// and the rebuilt adapter. The tier of the account, the rows and the lease are all `tier`.
struct Rebuilt {
    // Kept ALIVE for the test: dropping the hub shuts the session down, dropping the gateway closes its port.
    _gateway: Arc<FakeGateway>,
    _scripted: TradeLaneScript,
    _hub: SocketlessHub,
    second: TradeLeaseOpenAcceptance,
    a2: vike_gatewayhub::testkit::trade::ScriptedAdapter,
    connection2: Conn,
}

fn rebuilt_at(tier: AccountTier) -> Rebuilt {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(tier));
    let scripted = TradeLaneScript::new(&["ibkr"])
        .with_tier("ibkr", None, Ok(tier))
        .with_link_watch("ibkr", watch(&gw, &rows));
    let lane = Arc::new(Flaky {
        inner: scripted.clone(),
        starts: Mutex::new(Vec::new()),
        refuse: 0..=0,
        slow: Duration::ZERO,
        push: None,
        announce_learned: false,
    });
    let hub = SocketlessHub(AccountSessions::new(
        Arc::clone(&lane) as Arc<dyn TradeLane>,
        hub_config(),
        Arc::new(Budget::new()),
    ));
    let first =
        hub.open(request_at("tradehub-1", tier, None)).map_err(|e| format!("{e:?}")).unwrap();
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let a1 = scripted.adapter("ibkr", None).expect("the first adapter");
    for (cseq, order_client_id) in [(1, "c-rest"), (2, "c-gone")] {
        assert_eq!(
            first
                .lease
                .handle(TradeUp::Submit { command_sequence: cseq, order: order(order_client_id) }),
            TradeLeaseHoldFlow::Continue
        );
    }
    assert!(wait_until(WAIT, || a1.submitted().len() == 2));
    let conn = connection(Arc::clone(&first.lease));
    gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&hub)), "the loss is seen");
    assert!(wait_until(WAIT, || conn.ended()), "the lease ends at the loss");
    gw.reopen();
    assert!(
        wait_until(REBUILD_WAIT, || {
            lane.starts.lock().unwrap_or_else(PoisonError::into_inner).len() == 2
                && adapter_up(&hub)
        }),
        "the adapter is rebuilt"
    );
    let second = hub
        .open(request_at(
            "tradehub-1",
            tier,
            Some(EventRingCursor {
                gateway_epoch: first.reply.gateway_epoch,
                sequence: 1,
                timestamp_ms: 0,
            }),
        ))
        .map_err(|e| format!("{e:?}"))
        .unwrap();
    for _ in 0..2 {
        assert!(matches!(
            expect_frame(&second.lease),
            TradeDown::ReplayUnavailable { .. } | TradeDown::ReconcileNow { .. }
        ));
    }
    assert!(matches!(start(&second.lease, 8), AdapterReply::Running { .. }));
    let a2 = scripted.adapter("ibkr", None).expect("the rebuilt adapter");
    let connection2 = connection(Arc::clone(&second.lease));
    Rebuilt { _gateway: gw, _scripted: scripted, _hub: hub, second, a2, connection2 }
}

/// `true` once the rebuilt adapter RECEIVES an order (the session stopped holding).
fn takes_orders(r: &Rebuilt) -> bool {
    released(&r.second.lease, &r.a2)
}

/// **R1, demo.** The bridge announced it learned the venue, but it accepted only `c-rest`: `c-gone` is in the
/// daemon's ledger and the bridge never mentioned it. On the DEMO tier the hold lifts (the order finished
/// during the outage, or the bridge could not see it) and the unaccounted order client id is named and forgotten.
#[test]
fn on_demo_the_hold_lifts_over_an_order_the_bridge_did_not_find_and_forgets_it() {
    let r = rebuilt_at(AccountTier::Demo);
    assert!(r.a2.emit(trade_rig::accepted("c-rest")), "the bridge rebound c-rest");
    assert!(r.a2.emit_execution_link(true), "and says it learned the venue");
    assert!(takes_orders(&r), "demo: lifted, with c-gone named at error");
}

/// **R1, live.** The same, on the LIVE tier: an unaccounted order keeps the session held, and the words
/// name it. A live session rebuilds unattended; the hold is its only barrier.
#[test]
fn on_live_the_hold_stays_over_an_order_the_bridge_did_not_find() {
    let r = rebuilt_at(AccountTier::Live);
    assert!(r.a2.emit(trade_rig::accepted("c-rest")));
    assert!(r.a2.emit_execution_link(true));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        r.second.lease.handle(TradeUp::Submit { command_sequence: 50, order: order("c-new") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(r.connection2.wait_reason("not manageable"), "still held");
    let frames = r.connection2.frames.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let words = reasons(&frames);
    assert!(
        words.iter().any(|w| w.contains("c-gone") && !w.contains("c-rest")),
        "the words name the unaccounted order, not the accounted one: {words:?}"
    );
    assert!(r.a2.submitted().is_empty(), "nothing reached the adapter");
}

/// Every ledger order accounted (the bridge rebound both): lifted on live too, nothing named.
#[test]
fn on_live_the_hold_lifts_when_the_bridge_accounted_for_every_order() {
    let r = rebuilt_at(AccountTier::Live);
    assert!(r.a2.emit(trade_rig::accepted("c-rest")));
    assert!(r.a2.emit(trade_rig::accepted("c-gone")));
    assert!(r.a2.emit_execution_link(true));
    assert!(takes_orders(&r));
}

/// An order that reached a terminal state after the rebuild is accounted too (the bridge knew it).
#[test]
fn a_terminal_event_after_the_rebuild_accounts_for_its_order() {
    let r = rebuilt_at(AccountTier::Live);
    assert!(r.a2.emit(trade_rig::accepted("c-rest")));
    assert!(r.a2.emit(cancelled("c-gone")));
    assert!(r.a2.emit_execution_link(true));
    assert!(takes_orders(&r));
}

/// **A renamed account is rebuilt on its ROW's keys after a socket loss** (the reconnect watcher re-reads by row).
/// The operator renamed the running account, so the label it started under names no row any more (what the real
/// `VenueLinkWatch`'s read of that label answers), while the row its adapter signs with is still active at demo. The
/// gateway's logoff and return rebuild the adapter on that row (the lane is asked for the account under the label
/// the row carries now), and the client's redial of the label it started under reopens the same session. One
/// session, one lease, nothing cancelled.
#[test]
fn a_renamed_account_is_rebuilt_on_its_rows_keys_after_a_socket_loss() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let lane = TradeLaneScript::new(&["ibkr"])
        .with_row(2, "ibkr", Some("OLD"))
        .with_link_watch("ibkr", watch(&gw, &rows));
    let hub = hub_over(lane.clone());
    let old = || TradeLeaseOpenRequest {
        account: vike_execution::testing::account_key("ibkr#OLD"),
        ..request("tradehub-1", None)
    };
    let up = |hub: &AccountSessions| {
        hub.session_status(vike_execution::testing::account_key("ibkr#OLD"))
            .is_some_and(|s| s.adapter_up)
    };
    let first = hub.open(old()).expect("the open is accepted");
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let conn = connection(Arc::clone(&first.lease));

    lane.rename_row(2, Some("NEW"));
    rows.set(Err(ArmingBlock::NoAccountRow));
    gw.close();
    assert!(wait_until(WAIT, || conn.ended()), "the lease is ended at the loss");
    gw.reopen();
    assert!(
        wait_until(REBUILD_WAIT, || lane.starts() == 2),
        "the renamed account's adapter is rebuilt after the socket loss"
    );
    let started: Vec<Option<&str>> = lane
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            TradeCall::Start { account, .. } => Some(account.label.text()),
            _ => None,
        })
        .collect();
    assert_eq!(
        started,
        [Some("OLD"), Some("NEW")],
        "rebuilt on row 2's keys, under the label the row carries now"
    );
    assert!(wait_until(WAIT, || up(&hub)), "the session is back up");

    let second = hub.open(old()).expect("the redial of the label it started under is accepted");
    // A rebuild owes the client a reconcile, which leads the new lease (as for any rebuilt session).
    assert!(
        matches!(expect_frame(&second.lease), TradeDown::ReconcileNow { .. }),
        "a reconcile is owed after the rebuild"
    );
    assert!(matches!(start(&second.lease, 8), AdapterReply::Running { .. }));
    assert_eq!(lane.starts(), 2, "no third adapter");
    assert_eq!((hub.sessions(), hub.leases()), (1, 1), "one session, one lease");
    for adapter in [lane.adapter("ibkr", Some("OLD")), lane.adapter("ibkr", Some("NEW"))] {
        let adapter = adapter.expect("both adapters were started");
        assert!(
            adapter.calls().iter().all(|c| !matches!(
                c,
                ExecutionCall::Cancel { .. } | ExecutionCall::CancelBatch { .. }
            )),
            "a rebuild cancelled an order"
        );
    }
}
