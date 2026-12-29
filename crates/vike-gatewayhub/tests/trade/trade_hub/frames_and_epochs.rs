//! Extreme frames, the session's epoch across a recreation, the reconcile fetch and the protocol byes.

use super::*;

/// No frame, however extreme, panics the daemon: every one is answered, ignored or a protocol `Bye`.
#[test]
fn extreme_frames_never_panic_the_daemon_and_an_over_bound_one_is_a_protocol_bye() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let huge = "x".repeat(10_000);
    // (frame, whether the daemon ends the lease with a protocol violation)
    let frames: Vec<(TradeUp, bool)> = vec![
        (TradeUp::Submit { command_sequence: u64::MAX, order: order("c1") }, false),
        (TradeUp::Submit { command_sequence: 0, order: order("") }, true),
        // A key has no length: its text is bounded where a lease declares it (the client's writer), not here.
        (
            TradeUp::Cancel {
                command_sequence: 1,
                order_client_id: key(&huge),
                intent: OrderCancelIntent::RiskOff,
            },
            false,
        ),
        (
            TradeUp::CancelBatch {
                command_sequence: 2,
                order_client_ids: vec![OrderIdKey::EMPTY],
                intent: OrderCancelIntent::Routine,
            },
            true,
        ),
        (
            TradeUp::Modify {
                command_sequence: 3,
                order: order("c1"),
                new_qty: Some(f64::MAX),
                new_price: Some(f64::MIN_POSITIVE),
                new_trigger_price: None,
            },
            false,
        ),
        (
            TradeUp::AdoptRestored {
                command_sequence: 4,
                pairs: vec![(key("c1"), huge.clone())],
                venue_ids: Vec::new(),
            },
            true,
        ),
        // A restored order's venue order id is bounded, and an empty one is never sent.
        (
            TradeUp::AdoptRestored {
                command_sequence: 4,
                pairs: vec![(key("c1"), "BTCUSDT".into())],
                venue_ids: vec![(key("c1"), huge.clone().into())],
            },
            true,
        ),
        (
            TradeUp::AdoptRestored {
                command_sequence: 4,
                pairs: vec![(key("c1"), "BTCUSDT".into())],
                venue_ids: vec![(key("c1"), "".into())],
            },
            true,
        ),
        (
            TradeUp::AdoptRestored {
                command_sequence: 4,
                pairs: vec![(key("c1"), "BTCUSDT".into())],
                venue_ids: vec![(key("c1"), "v1".into())],
            },
            false,
        ),
        (TradeUp::WireIds { rid: u64::MAX, order_client_ids: vec![key("c1"); 9000] }, true),
        (TradeUp::ResolveOrders { rid: 0, order_client_ids: vec![OrderIdKey::EMPTY] }, true),
        (TradeUp::SubmitBatch { command_sequence: 5, orders: vec![order("a"); 9000] }, true),
        (TradeUp::Confirm { command_sequence: 6, order_client_id: OrderIdKey::EMPTY }, true),
        (TradeUp::IdentityRecord { rid: u64::MAX }, false),
        (TradeUp::TradeStatus { rid: 0 }, false),
        (
            TradeUp::SymbolProperties {
                rid: 0,
                symbol: huge.clone(),
                probe: true,
                quoted: false,
                forget: false,
                modes: false,
            },
            true,
        ),
        (
            TradeUp::SymbolProperties {
                rid: 1,
                symbol: "BTCUSDT.P".into(),
                probe: true,
                quoted: false,
                forget: false,
                modes: false,
            },
            false,
        ),
    ];
    for (frame, violation) in frames {
        let label = format!("{frame:?}");
        let label = label.chars().take(60).collect::<String>();
        let lease = open(&hub, "tradehub-1").lease;
        let flow = lease.handle(frame);
        if violation {
            assert_eq!(flow, TradeLeaseHoldFlow::End, "{label}");
            let mut protocol = false;
            while let TradeLeaseHoldNext::Frame(_) | TradeLeaseHoldNext::Bye(_) =
                lease.next(Duration::from_millis(20))
            {
                protocol = true;
            }
            assert!(protocol, "{label}: a violation is answered with a Bye");
        } else {
            assert_eq!(flow, TradeLeaseHoldFlow::Continue, "{label}");
        }
        lease.close();
        lease.finish();
    }
    // The hub is alive and serving after all of it.
    assert!(hub.open(open_request("probe", AccountTier::Demo)).is_ok());
}

#[test]
fn a_reconcile_trigger_with_no_client_attached_waits_for_the_next_lease() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let first = open(&hub, "tradehub-1");
    let mut s = start_args();
    s.rid = 7;
    s.route_key = vike_execution::testing::account_key("binance");
    s.takes_trigger = true;
    first.lease.handle(TradeUp::AdapterStart(s));
    assert!(matches!(expect_frame(&first.lease), TradeDown::AdapterReply { .. }));
    let adapter = adapter(&lane);
    // While attached the trigger is forwarded at once.
    assert!(adapter.fire_trigger());
    assert!(matches!(expect_frame(&first.lease), TradeDown::ReconcileNow { .. }));
    first.lease.close();
    first.lease.finish();
    // While detached it is remembered.
    assert!(adapter.fire_trigger());
    std::thread::sleep(Duration::from_millis(100));
    let second = open(&hub, "tradehub-1");
    assert!(
        matches!(expect_frame(&second.lease), TradeDown::ReconcileNow { .. }),
        "the owed reconcile is the first thing the next client hears"
    );
}

#[test]
fn the_words_under_which_an_account_runs_are_exactly_the_blocks_that_run() {
    let runs = |word: &str| vike_model::ArmingBlockWire::from_word(word).block().runs();
    for block in ArmingBlock::ALL {
        assert_eq!(runs(block.word()), block.runs(), "{block:?}");
    }
    assert!(runs("none"), "`none` is `ArmingBlock::None`: nothing refuses the account");
    assert!(
        !runs(ArmingBlock::None.as_str()),
        "the badge spelling is not a wire word: the empty string names no block"
    );
    assert!(!runs("a word from a newer daemon"), "an unknown word never runs");
}

#[test]
fn a_labelled_live_account_claims_its_own_route_keys_lock_and_leaves_the_default_one_free() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let lane = TradeLaneScript::new(&["binance"])
        .with_tier("binance", Some("ALT"), Ok(AccountTier::Live))
        .with_arming(ArmingTableWire {
            properties: Default::default(),
            rows: vec![ArmingRowWire {
                venue: vike_model::Venue::Binance,
                label: vike_model::accounts::account_keys::AccountLabel::parse("ALT")
                    .expect("a label"),
                tier: Some(AccountTier::Live),
                effective: Some(AccountTier::Live),
                block_word: vike_model::ArmingBlockWire::from_word("none"),
                account_ids: vec![2],
                book: None,
            }],
            key_changed: Vec::new(),
            start_inputs: Default::default(),
        });
    let mut config = hub_config();
    config.state_dir = Some(dir.path().to_path_buf());
    let hub = hub_with(&lane, config);
    let mut req = open_request("tradehub-1", AccountTier::Live);
    req.account = vike_execution::testing::account_key("binance#ALT");
    let _opened = hub.open(req).expect("the labelled live account opens");
    assert!(
        vike_boot::live_lock::LiveLock::acquire(
            dir.path(),
            vike_execution::testing::account_key("binance#ALT")
        )
        .is_err(),
        "LIVE-binance#ALT.lock is held: the route key names the account"
    );
    assert!(
        vike_boot::live_lock::LiveLock::acquire(
            dir.path(),
            vike_execution::testing::account_key("binance")
        )
        .is_ok(),
        "the default account of the venue is another account"
    );
}

#[test]
fn a_session_recreated_after_a_final_detach_names_a_new_epoch_and_the_old_cursor_is_unavailable() {
    // W8b finding 1: the epoch names a RING, so a session built again must not reuse the old one. A
    // cursor `(E, N)` from the retired session would otherwise be read as "I am up to date" by a client
    // whose guard drops every `seq <= N` of the new ring as a duplicate.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let first = open(&hub, "tradehub-1");
    start(&first.lease);
    for n in 1..=3 {
        adapter(&lane).emit(accepted(&format!("c{n}")));
    }
    assert!(wait_until(WAIT, || hub
        .session_status(vike_execution::testing::account_key("binance"))
        .is_some_and(|s| s.last_sequence == 3)));
    let old_epoch = first.reply.gateway_epoch;
    assert_eq!(
        first.lease.handle(TradeUp::Detach { phase: DetachPhase::Final }),
        TradeLeaseHoldFlow::End
    );
    first.lease.close();
    first.lease.finish();
    assert_eq!(hub.sessions(), 0, "the final detach retired the session");

    let mut req = open_request("tradehub-1", AccountTier::Demo);
    req.resume = Some(EventRingCursor { gateway_epoch: old_epoch, sequence: 3, timestamp_ms: 0 });
    let second = hub.open(req).expect("accepted");
    assert_ne!(
        second.reply.gateway_epoch, old_epoch,
        "a new session is a new ring: it must not wear the retired ring's epoch"
    );
    match expect_frame(&second.lease) {
        TradeDown::ReplayUnavailable { floor } => assert_eq!(floor, 0, "an empty ring"),
        other => panic!("a retired session's cursor must be unavailable, got {other:?}"),
    }
}

#[test]
fn a_session_recreated_after_the_orphan_ttl_names_a_new_epoch() {
    let lane = TradeLaneScript::new(&["binance"]);
    let mut config = hub_config();
    config.orphan_ttl = Duration::from_millis(200);
    let hub = hub_with(&lane, config);
    let first = open(&hub, "tradehub-1");
    start(&first.lease);
    adapter(&lane).emit(accepted("c1"));
    first.lease.close();
    first.lease.finish();
    assert!(wait_until(WAIT, || hub.sessions() == 0), "the orphan was reaped");

    let second = open(&hub, "tradehub-1");
    assert_ne!(second.reply.gateway_epoch, first.reply.gateway_epoch);
    assert_eq!(
        second.reply.received_through_command_sequence, 0,
        "a new session has no watermark, and the epoch change is what tells the client so"
    );
}

#[test]
fn a_link_flap_inside_one_session_keeps_its_epoch() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let first = open(&hub, "tradehub-1");
    start(&first.lease);
    first.lease.close();
    first.lease.finish();
    let second = open(&hub, "tradehub-1");
    assert_eq!(
        second.reply.gateway_epoch, first.reply.gateway_epoch,
        "the same ring, the same epoch"
    );
}

/// One order read over `lease`, to its answer.
fn read_orders(lease: &Arc<TradeLeaseHold>, rid: u64) {
    lease.handle(TradeUp::Reconcile { rid, kind: ReconcileKind::Orders { since: 0 } });
    loop {
        match lease.next(WAIT) {
            TradeLeaseHoldNext::Frame(TradeDown::ReconcileReply { rid: got, .. }) if got == rid => {
                return;
            }
            TradeLeaseHoldNext::Frame(TradeDown::ReconcileProgress { .. }) => {}
            other => panic!("expected the answer to {rid}, got {other:?}"),
        }
    }
}

/// **A reconcile fetch the request budget refuses is NOT READY in the budget's words** (decision 0164's amendment of 2026-11-21): the fetch is
/// a `Bulk` read of the venue's REST meter, and under an ENFORCING ledger whose shared pool reads have spent it is
/// skipped, never handed to the worker; the node's existing not-ready retry asks that leg again. The same state under
/// the shadow ledger every daemon runs is counted and answered.
#[test]
fn a_reconcile_fetch_the_budget_refuses_is_not_ready_in_the_budgets_words() {
    use vike_gatewayhub::budget::ceiling::{BudgetCeilingAxis, ceilings_for};
    use vike_gatewayhub::budget::mode::BudgetAdmission;
    use vike_gatewayhub::budget::reads::{READ_REFUSED_REASON, spend_read};
    use vike_gatewayhub::budget::reserve::{ORDER_RESERVE_PERCENT, split};
    use vike_venues::{BudgetClass, VenueRateLimitsMarket};

    let spent = |budget: &Budget| {
        let ceiling = ceilings_for("binance", VenueRateLimitsMarket::Spot)
            .into_iter()
            .find(|c| c.axis == BudgetCeilingAxis::History)
            .expect("binance spot meters its history");
        let pool = split(ceiling.admitted, ORDER_RESERVE_PERCENT).shared_pool;
        let now = std::time::Instant::now();
        assert_eq!(
            spend_read(budget, "binance", "BTCUSDT", BudgetClass::Live, pool, now),
            BudgetAdmission::Admit
        );
    };
    let lane = TradeLaneScript::new(&["binance"]);
    let budget = Arc::new(Budget::enforcing());
    let hub = SocketlessHub(AccountSessions::new(
        Arc::new(lane.clone()),
        hub_config(),
        Arc::clone(&budget),
    ));
    let session = open(&hub, "tradehub-1");
    start(&session.lease);
    spent(&budget);
    session.lease.handle(TradeUp::Reconcile { rid: 9, kind: ReconcileKind::Orders { since: 0 } });
    match expect_frame(&session.lease) {
        TradeDown::ReconcileNotReady { rid: 9, reason } => assert_eq!(reason, READ_REFUSED_REASON),
        other => panic!("expected NOT READY for the refused fetch, got {other:?}"),
    }

    let lane = TradeLaneScript::new(&["binance"]);
    let budget = Arc::new(Budget::new());
    let hub = SocketlessHub(AccountSessions::new(
        Arc::new(lane.clone()),
        hub_config(),
        Arc::clone(&budget),
    ));
    let session = open(&hub, "tradehub-1");
    start(&session.lease);
    spent(&budget);
    read_orders(&session.lease, 9);
}

/// **The reconcile client cannot see its connection change, and the worker can.** A session outlives its lease, so one
/// client answers them all. A lease whose first read follows another lease's reads tells the client BEFORE that read,
/// once; a lease that read nothing costs nothing, and neither a lease's own next read nor the first lease of a client
/// says anything. OANDA's fill floor is what hangs on it (`crates/bridges/oanda/src/reconcile/mod.rs`'s `FillRead`).
#[test]
fn another_leases_first_read_tells_the_reconcile_client_before_it_reads() {
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let flap = |lease: &Arc<TradeLeaseHold>| {
        lease.close();
        lease.finish();
        open(&hub, "tradehub-1").lease
    };

    let first = open(&hub, "tradehub-1").lease;
    start(&first);
    read_orders(&first, 1);
    read_orders(&first, 2);
    let second = flap(&first);
    read_orders(&second, 3);
    read_orders(&second, 4);
    let silent = flap(&second);
    let third = flap(&silent);
    read_orders(&third, 5);
    assert_eq!(adapter(&lane).leases_ended_at_order_fetches(), [0, 0, 1, 1, 2]);
}

#[test]
fn an_order_with_unbounded_contingency_or_combo_fields_is_a_protocol_bye() {
    // W8b finding 6: only the order client id, symbol and venue were bounded; the other client-named strings and
    // lists were limited by the 256 KiB frame alone. A linked, parent or list id is a key now, which has no length.
    let lane = TradeLaneScript::new(&["binance"]);
    let hub = hub_with(&lane, hub_config());
    let mut crowded = vec![];
    let mut o = order("c1");
    o.linked_order_ids = vec![key("l"); 5_000];
    crowded.push(("linked ids", o));
    let mut o = order("c1");
    o.combo_legs = vec![combo_leg(); 5_000];
    crowded.push(("combo legs", o));
    for (what, o) in crowded {
        let lease = open(&hub, "tradehub-1").lease;
        assert_eq!(
            lease.handle(TradeUp::Submit { command_sequence: 1, order: o }),
            TradeLeaseHoldFlow::End,
            "{what}"
        );
        assert!(matches!(next(&lease), TradeLeaseHoldNext::Bye(TradeBye::Protocol(_))), "{what}");
        lease.close();
        lease.finish();
    }
    // The ordinary shapes still pass.
    let lease = open(&hub, "tradehub-1").lease;
    let mut ok = order("c2");
    ok.linked_order_ids = keys(&["a", "b"]);
    ok.parent_order_id = Some(key("parent"));
    ok.contingency_type = Some(vike_model::ContingencyType::Oco);
    assert_eq!(
        lease.handle(TradeUp::Submit { command_sequence: 1, order: ok }),
        TradeLeaseHoldFlow::Continue
    );
}

fn combo_leg() -> vike_model::OrderComboLeg {
    vike_model::OrderComboLeg { symbol: "BTC-C".into(), ratio: 1, limit: None }
}
