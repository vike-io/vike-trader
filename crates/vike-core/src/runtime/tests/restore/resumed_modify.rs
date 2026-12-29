//! A cancel-first modify a restart cut (`crates/vike-core/src/runtime/cold/modify.rs`'s `restore_modifies`), resumed
//! over the restore of its old order: its replacement is placed only on proof that the old order ended, never beside
//! one that may still rest, and it waits for the mount or the account that places it.

use super::*;
use crate::runtime::test_support::said_note;
use vike_execution::execution_engine::RefusalExecutionOrderId;
use vike_execution::modify::CANCEL_GIVE_UP_MS;
use vike_order_sessions::OrderSessions;

/// The `Snapshot`'s row of a cancel-first modify of `old` on `core`'s primary engine by mount `mount`: the
/// replacement a buy limit at 99 on `venue`/`BTCUSDT`, its cancel out since `since_ms`.
fn modify_row(
    core: &Core,
    venue: Venue,
    old: &OrderClientId,
    mount: &str,
    since_ms: i64,
) -> vike_journal::JournalSnapshotOrderModify {
    vike_journal::JournalSnapshotOrderModify {
        route_key: core.hot.engine.route_key,
        mount_id: Some(vike_model::MountId::new(mount)),
        root: key(old.as_str()),
        old: key(old.as_str()),
        request: vike_model::OrderRequest {
            venue,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Limit,
            price: Some(99.0),
            ..Default::default()
        },
        since_ms,
        filled_at_plan: 0.0,
    }
}

/// Boot 1 on `binance`: mount `maker-b` rests a `q` quote on the default account and the process dies. Boot 2 over the
/// same file, a DEMO book, its clock stepped by hand from [`NOW`]: the core, the `q` order and the clock.
fn binance_restart(
    dir: &Scratch,
) -> (Core, OrderClientId, Events, std::sync::Arc<std::sync::atomic::AtomicI64>) {
    restart_on(dir, Venue::Binance, None)
}

/// [`binance_restart`] on `venue`, the venue acknowledging the quote with its own id `acked` when one is given (so the
/// ownership line learns it: a venue whose rows name an order by that id alone, fxcm's, IG's).
fn restart_on(
    dir: &Scratch,
    venue: Venue,
    acked: Option<&str>,
) -> (Core, OrderClientId, Events, std::sync::Arc<std::sync::atomic::AtomicI64>) {
    let (next, events) = (cell(), Events::default());
    let build = |open_gate: bool| {
        let mut m = spy_mount(&next, &events);
        m.venue = venue;
        let mut config = config_on(dir, vec![m]);
        config.seed_cash = 1_000.0;
        if open_gate {
            config = open(config);
        }
        let account =
            vike_execution::Account::new(1_000.0, venue, None, vike_execution::BalanceMode::Delta);
        let gate = RiskGate::new(RiskLimits::new());
        let mut engine = vike_execution::Engine::new(
            account,
            gate,
            RecordingClient::<OrderSessions>::default(),
            venue,
            "BTCUSDT",
        );
        engine.share_sessions(vike_order_sessions::test_support::table());
        engine.route_key = vike_execution::testing::account_key(venue.word());
        engine.collect_applied_fills = true;
        core_of(engine, Vec::new(), config)
    };
    let mut first = build(false);
    *next.lock().unwrap() = Some(1);
    first.drive_strategy_feed_status(venue, "BTCUSDT".into(), FeedStatus::Live);
    let placed =
        first.hot.engine.client.submissions.last().expect("the mount quoted").order_client_id;
    if let Some(acked) = acked {
        let accepted = OrderAccepted {
            order_client_id: placed,
            venue_order_id: Some(acked.into()),
            timestamp: 2,
        };
        first.hot.bus.publish(Event::OrderAccepted(accepted), &mut first.hot.engine);
        first.dispatch_applied_fills();
    }
    let q = vike_order_sessions::test_support::name(placed);
    drop(first);
    events.lock().unwrap().clear();
    let mut core = build(true);
    core.hot.engine.set_tier(vike_model::AccountTier::Demo);
    let now = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(NOW));
    let stepping = now.clone();
    core.hot.config.clock = Box::new(move || stepping.load(std::sync::atomic::Ordering::Relaxed));
    assert!(core.restored_has(&q), "precondition: the restore owes a verdict on q");
    (core, q, events, now)
}

/// One `binance` pass at `at` (ms after [`NOW`]) listing no order (an open-orders read: q is absent), its fill window
/// reaching `lookback` ms back, as binance's client claims (it lists trigger orders).
fn silent_at(core: &mut Core, now: &std::sync::atomic::AtomicI64, at: i64, lookback: i64) {
    now.store(NOW + at, std::sync::atomic::Ordering::Relaxed);
    core.reconcile_reports(ReconcileReports {
        since: NOW + at - lookback,
        lists_trigger_orders: true,
        ..pass_for("binance", None, Vec::new(), Vec::new())
    });
    core.dispatch_applied_fills();
}

/// C2 — **With no answer from the venue, the resumed modify waits for the restore's own verdict, however long its
/// proof takes** (a real lookback, `since` > 0: the quiet passes count only from the first silence on, over at least
/// `RESTORE_MIN_QUIET_SPAN_MS`): no give-up at `CANCEL_GIVE_UP_MS`, its cancel sent again at the first boundary, and
/// the replacement placed once the passes prove q gone, through the mount's door.
#[test]
fn a_resumed_modify_waits_out_the_restores_proof_window_and_places_once_its_old_order_is_proved_gone()
 {
    let dir = Scratch::reserved("vco-restore-modify-window");
    let (mut core, q, _events, now) = binance_restart(&dir);
    core.restore_modifies(vec![modify_row(&core, Venue::Binance, &q, "maker_b", NOW - 5_000)]);

    core.drive_modifies(NOW);
    assert_eq!(core.hot.engine.client.cancels.len(), 1, "its cancel goes out again");
    assert!(core.hot.engine.client.submissions.is_empty(), "nothing placed before the proof");
    silent_at(&mut core, &now, 0, 3_600_000);
    core.drive_modifies(NOW + CANCEL_GIVE_UP_MS + 1);
    assert_eq!(core.cold.modifies.len(), 1, "no give-up inside the restore's proof window");
    assert!(core.hot.engine.client.submissions.is_empty());

    let span = RESTORE_MIN_QUIET_SPAN_MS;
    for counted in 1..=RESTORE_QUIET_PASSES as i64 {
        silent_at(&mut core, &now, span + 100 * counted, 1);
    }
    assert!(!core.restored_has(&q), "premise: the passes proved q gone");
    core.drive_modifies(NOW + span + 1_000);
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "placed once: {:?}", core.hot.recent);
    assert_eq!(core.hot.engine.client.submissions[0].price, Some(99.0));
}

/// C1/C2 — **The venue's answer to the cancel sent again is the fast proof** when it states the order's final count
/// (binance's `executedQty`): the replacement of a limit is placed at once, before any pass; and it goes out through
/// the mount's door, filed under the id its strategy holds for the order (M2), so its events and fills are that
/// strategy's. One that states no count waits for a pass (the I2 test below).
#[test]
fn a_resumed_modify_places_on_the_venues_answer_to_its_cancel_under_its_strategys_id() {
    let dir = Scratch::reserved("vco-restore-modify-answer");
    let (mut core, q, _events, _now) = binance_restart(&dir);
    core.restore_modifies(vec![modify_row(&core, Venue::Binance, &q, "maker_b", NOW - 5_000)]);

    core.drive_modifies(NOW);
    assert_eq!(
        (core.hot.engine.client.cancels.len(), core.hot.engine.client.submissions.len()),
        (1, 0)
    );
    core.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id: key(q.as_str()),
        timestamp: NOW,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: Some(0.0),
    })));
    core.drive_modifies(NOW + 1);
    let placed = core.hot.engine.client.submissions.last().expect("placed on the answer").clone();
    assert_eq!(placed.price, Some(99.0));
    let filed = core.hot.orders.id_of_key(placed.order_client_id);
    assert_eq!(core.hot.orders.strategy_ids(filed).0, Some(q_id()), "the strategy's own id");
    assert_eq!(filed.and_then(|id| core.hot.orders.mount(id)), Some(0), "its mount's order");
}

/// C3 — **A runtime mount's modify waits for that mount, in every `Snapshot`, and resumes at its bind**: the boot
/// cannot place through a door that is not there yet, so it neither drops the modify nor runs it through the engine.
#[test]
fn a_runtime_mounts_modify_waits_for_its_mount_and_resumes_at_its_bind() {
    let dir = Scratch::reserved("vco-restore-modify-rt-mount");
    let (next, events) = (cell(), Events::default());
    let order_client_id = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut core = restart_without_the_mount(&dir, &next, &events);
    let row = modify_row(&core, Venue::Sim, &order_client_id, "rt_b", NOW);
    core.restore_modifies(vec![row.clone()]);
    assert!(core.cold.modifies.is_empty(), "no door to place through yet");
    assert_eq!(core.modify_snap(), vec![row], "it rides every Snapshot meanwhile");
    assert!(said_note(&core, NoteCoreRestoreId::ModifyDropped.word()).is_empty());

    core.dispatch(mount_command(spec("rt-b")));
    assert_eq!(core.cold.modifies.len(), 1, "resumed at the bind");
    assert!(core.cold.pending_modifies.is_empty());
    assert_eq!(core.modify_snap().len(), 1, "in every Snapshot until it is resolved");
}

/// What withdraws a modify still waiting for its mount, in [`withdrawn_while_waiting`]'s cases.
#[derive(Debug)]
enum WaitingScope {
    /// The operator's cancel of its old order.
    Cancel,
    /// The operator's one-id cancel batch of its old order: the batch arm withdraws as the single one does.
    CancelBatch,
    /// A mass cancel of its venue.
    MassCancel,
    /// A market exit of its venue (its mass-cancel leg).
    MarketExit,
    /// A mass cancel of another symbol of its venue: out of its scope.
    OtherSymbol,
}

/// **A cancel of its old order (single or batch), a mass cancel and a market exit withdraw a modify still WAITING for
/// its mount** (the one withdrawal law reads `CoreCold::pending_modifies` too, `cold/modify.rs`'s `withdraw_taken`): no
/// `Snapshot` keeps it, its mount's bind places nothing, and the strategy hears the modify's end. It used to resume at
/// the bind and place the replacement after the cancel. A mass cancel of another symbol leaves it to resume and place.
fn withdrawn_while_waiting(scope: WaitingScope) {
    let withdraws = !matches!(scope, WaitingScope::OtherSymbol);
    let dir = Scratch::reserved(&format!("vco-restore-modify-withdrawn-{scope:?}"));
    let (next, events) = (cell(), Events::default());
    let q = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut core = restart_without_the_mount(&dir, &next, &events);
    run(&mut core, vec![report(&q, OrderStatus::Accepted)], Vec::new());
    core.restore_modifies(vec![modify_row(&core, Venue::Sim, &q, "rt_b", NOW)]);
    assert!(core.cold.modifies.is_empty(), "PREMISE: it waits for its mount");
    let mass = |symbol: Option<&str>| OrderIntent::MassCancel {
        venue: Some(Venue::Sim),
        symbol: symbol.map(Into::into),
        account: None,
    };
    let intent = match scope {
        WaitingScope::Cancel => OrderIntent::Cancel(key(q.as_str())),
        WaitingScope::CancelBatch => OrderIntent::CancelBatch(vec![key(q.as_str())]),
        WaitingScope::MassCancel => mass(None),
        WaitingScope::MarketExit => {
            OrderIntent::MarketExit { venue: Some(Venue::Sim), account: None }
        }
        WaitingScope::OtherSymbol => mass(Some("ETHUSDT")),
    };
    core.dispatch(Ingest::Command(Command::Order(intent)));
    assert_eq!(core.modify_snap().is_empty(), withdraws, "{scope:?}: a Snapshot keeps it");
    core.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id: key(q.as_str()),
        timestamp: NOW,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    let placed = core.hot.engine.client.submissions.len();
    core.dispatch(mount_command(spec("rt-b")));
    core.drive_modifies(NOW + 1);
    core.dispatch_applied_fills();
    let now_placed = core.hot.engine.client.submissions.len();
    let more = usize::from(!withdraws);
    assert_eq!(now_placed, placed + more, "{scope:?}: placed at the bind: {:?}", core.hot.recent);
    assert!(!withdraws || core.cold.modifies.is_empty(), "{scope:?}: the modify ended");
    // its end in words: the ring's `OrderModifyRejected` on q (the strategy hears q's own end, its `Canceled`, as in
    // a withdrawal in flight, and q's id retires there)
    core.drain_delivered();
    let said = core.cold.recent_notes.iter().any(|n| {
        matches!(&n.line, vike_execution::RecentLine::Order {
            kind: vike_model::events::EventKind::OrderModifyRejected,
            order_client_id,
            ..
        } if *order_client_id == key(q.as_str()))
    });
    assert_eq!(said, withdraws, "{scope:?}: its end said in words: {:?}", core.hot.recent);
    let heard_end =
        heard(&events).iter().any(|(kind, id)| kind.starts_with("Canceled") && *id == Some(q_id()));
    assert!(!withdraws || heard_end, "{scope:?}: the strategy hears q's end: {:?}", heard(&events));
}

#[test]
fn a_cancel_of_its_old_order_withdraws_a_modify_waiting_for_its_mount() {
    for batch in [false, true] {
        withdrawn_while_waiting(if batch {
            WaitingScope::CancelBatch
        } else {
            WaitingScope::Cancel
        });
    }
}

#[test]
fn a_mass_cancel_withdraws_a_modify_waiting_for_its_mount() {
    withdrawn_while_waiting(WaitingScope::MassCancel);
}

#[test]
fn a_market_exit_withdraws_a_modify_waiting_for_its_mount() {
    withdrawn_while_waiting(WaitingScope::MarketExit);
}

#[test]
fn a_mass_cancel_of_another_symbol_leaves_a_modify_waiting_for_its_mount() {
    withdrawn_while_waiting(WaitingScope::OtherSymbol);
}

/// I1 — **Partly filled, then cancelled while the node was down: the resumed modify places what is LEFT**. The pass
/// reads q's cancelled row (0.4 of 1 filled) and its fill, so it spends q as filled while down; the row's count is the
/// old order's final one, and the replacement goes at 0.6. It used to end `OldFilled` ("nothing is left to move"),
/// leaving the 0.6 the strategy still wanted unplaced.
#[test]
fn a_resumed_modify_of_an_order_part_filled_then_cancelled_while_down_places_what_is_left() {
    let dir = Scratch::reserved("vco-restore-modify-part-filled");
    let (mut core, q, _events, now) = binance_restart(&dir);
    core.restore_modifies(vec![modify_row(&core, Venue::Binance, &q, "maker_b", NOW - 5_000)]);
    core.drive_modifies(NOW);
    assert!(core.hot.engine.client.submissions.is_empty(), "PREMISE: nothing before a proof");

    now.store(NOW + 1_000, std::sync::atomic::Ordering::Relaxed);
    let row =
        OrderStatusReport { filled_qty: 0.4, ..report_on("binance", &q, OrderStatus::Canceled) };
    let fill = FillReport { venue: Venue::Binance, last_qty: 0.4, ..fill_of(&q) };
    core.reconcile_reports(ReconcileReports {
        lists_trigger_orders: true,
        ..pass_for("binance", None, vec![row], vec![fill])
    });
    core.dispatch_applied_fills();
    assert_eq!(core.cold.restore_counters.restored_orders_filled_while_down, 1, "PREMISE");
    core.drive_modifies(NOW + 1_000);
    let placed = core.hot.engine.client.submissions.last().map(|r| r.qty);
    assert!(
        placed.is_some_and(|qty| (qty - 0.6).abs() < 1e-9),
        "{placed:?}: {:?}",
        core.hot.recent
    );
}

/// I1 — **Adopted PARTLY FILLED, the resumed modify places what is LEFT**, off the `filled_at_plan` its `Snapshot` row
/// kept: the modify was planned when q had filled 0.3 (the replacement: the 0.7 left), q filled 0.2 more while the node
/// was down, and the first pass adopts it 0.5 filled. Its cancel goes out again, the venue's `Canceled` lands, and the
/// replacement goes at 0.5, never at the 0.7 planned. A row that kept no count (read as 0) would place 0.2.
#[test]
fn a_resumed_modify_of_an_order_adopted_partly_filled_places_what_is_left() {
    let dir = Scratch::reserved("vco-restore-modify-adopted-part");
    let (mut core, q, _events, now) = binance_restart(&dir);
    let row = modify_row(&core, Venue::Binance, &q, "maker_b", NOW - 5_000);
    let request = vike_model::OrderRequest { qty: 0.7, ..row.request.clone() };
    core.restore_modifies(vec![vike_journal::JournalSnapshotOrderModify {
        request,
        filled_at_plan: 0.3,
        ..row
    }]);

    now.store(NOW + 1_000, std::sync::atomic::Ordering::Relaxed);
    let resting = OrderStatusReport {
        filled_qty: 0.5,
        ..report_on("binance", &q, OrderStatus::PartiallyFilled)
    };
    core.reconcile_reports(ReconcileReports {
        lists_trigger_orders: true,
        ..pass_for("binance", None, vec![resting], Vec::new())
    });
    core.dispatch_applied_fills();
    core.drive_modifies(NOW + 1_000);
    assert_eq!(core.hot.engine.client.cancels.len(), 1, "its cancel goes out again");
    assert!(core.hot.engine.client.submissions.is_empty(), "nothing beside an order that rests");
    core.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id: key(q.as_str()),
        timestamp: NOW,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    core.drive_modifies(NOW + 1_001);
    let placed = core.hot.engine.client.submissions.last().map(|r| r.qty);
    assert!(
        placed.is_some_and(|qty| (qty - 0.5).abs() < 1e-9),
        "{placed:?}: {:?}",
        core.hot.recent
    );
}

/// The resumed modify of `q` on `core` (venue `venue`), its cancel sent again at [`NOW`], then ONE pass at `NOW + 1000`
/// whose only row is q's terminal `row` (no fill row: a venue whose fill history the pass did not read), and the
/// boundary after it: what was placed.
fn placed_after_a_terminal_row(
    core: &mut Core,
    now: &std::sync::atomic::AtomicI64,
    venue: Venue,
    q: &OrderClientId,
    row: OrderStatusReport,
) -> Option<f64> {
    core.restore_modifies(vec![modify_row(core, venue, q, "maker_b", NOW - 5_000)]);
    core.drive_modifies(NOW);
    assert!(core.hot.engine.client.submissions.is_empty(), "PREMISE: nothing before a proof");
    now.store(NOW + 1_000, std::sync::atomic::Ordering::Relaxed);
    core.reconcile_reports(ReconcileReports {
        lists_trigger_orders: true,
        ..pass_for(venue.word(), None, vec![row], Vec::new())
    });
    core.dispatch_applied_fills();
    core.drive_modifies(NOW + 1_000);
    core.hot.engine.client.submissions.last().map(|r| r.qty)
}

/// I1 on a WIRE-ID venue — **hyperliquid names q by its cloid, and the pass's cancelled row of it still sizes the
/// replacement**: the count is read off the row the restore translated back to q (`restore.rs`'s translation step), so
/// the replacement goes at the 0.6 left. Read off the raw row, it matched nothing and the whole 1 was placed.
#[test]
fn a_resumed_modify_on_a_wire_id_venue_places_what_the_passs_terminal_row_leaves() {
    let dir = Scratch::reserved("vco-restore-modify-wire-row");
    let (mut core, q, _events, now) = restart_on(&dir, Venue::Hyperliquid, None);
    core.hot.engine.client.wire_ids = vec![(key(q.as_str()), key(&format!("0xw-{q}")))];
    let row = OrderStatusReport {
        order_client_id: Some(key(&format!("0xw-{q}"))),
        filled_qty: 0.4,
        ..report_on("hyperliquid", &q, OrderStatus::Canceled)
    };
    let placed = placed_after_a_terminal_row(&mut core, &now, Venue::Hyperliquid, &q, row);
    assert!(
        placed.is_some_and(|qty| (qty - 0.6).abs() < 1e-9),
        "{placed:?}: {:?}",
        core.hot.recent
    );
}

/// I1 on a venue whose rows carry NO id of ours — **fxcm names q by its venue id alone, and the pass's cancelled row of
/// it still sizes the replacement**: the count is read off the row the venue-order-id join named q, so the replacement
/// goes at the 0.6 left, never the whole 1.
#[test]
fn a_resumed_modify_on_a_venue_id_venue_places_what_the_passs_terminal_row_leaves() {
    let dir = Scratch::reserved("vco-restore-modify-venue-id-row");
    let (mut core, q, _events, now) = restart_on(&dir, Venue::Fxcm, Some("7001"));
    let row = OrderStatusReport {
        order_client_id: None,
        venue_order_id: "7001".into(),
        filled_qty: 0.4,
        ..report_on("fxcm", &q, OrderStatus::Canceled)
    };
    let placed = placed_after_a_terminal_row(&mut core, &now, Venue::Fxcm, &q, row);
    assert!(
        placed.is_some_and(|qty| (qty - 0.6).abs() < 1e-9),
        "{placed:?}: {:?}",
        core.hot.recent
    );
}

/// Whether a modify on `core` ended in the catalog value whose id is the word `word`: an `OrderModifyRejected` the ring
/// holds once the delivered events are drained.
fn ended_in(core: &mut Core, word: &str) -> bool {
    core.drain_delivered();
    let id = crate::runtime::test_support::word_id(word);
    crate::runtime::test_support::twin_errors(
        core,
        vike_model::events::EventKind::OrderModifyRejected,
    )
    .into_iter()
    .flatten()
    .any(|code| code.id == id)
}

/// **A pass's FILLED row of a resumed modify's old order ends the modify `OldFilled`, whatever count the row states**:
/// a whole fill leaves nothing to move. A venue whose rows state no count (fxcm's and okx's algo rows carry 0) would
/// otherwise have placed the whole replacement off a count of 0, and a part count (0.4 of 1) the 0.6 it seems to leave.
/// Only a cancelled or expired row sizes it.
#[test]
fn a_resumed_modify_whose_old_order_a_pass_reads_filled_places_nothing_whatever_the_rows_count() {
    for count in [0.0, 0.4] {
        let dir = Scratch::reserved(&format!("vco-restore-modify-filled-row-{count}"));
        let (mut core, q, _events, now) = binance_restart(&dir);
        let row = OrderStatusReport {
            filled_qty: count,
            ..report_on("binance", &q, OrderStatus::Filled)
        };
        let placed = placed_after_a_terminal_row(&mut core, &now, Venue::Binance, &q, row);
        assert_eq!(placed, None, "{count}: nothing placed: {:?}", core.hot.recent);
        assert!(core.cold.modifies.is_empty(), "{count}: the modify ended");
        let old_filled = RefusalExecutionOrderId::ModifyOldFilled.word();
        assert!(
            ended_in(&mut core, old_filled),
            "{count}: it ended OldFilled: {:?}",
            core.hot.recent
        );
    }
}

/// **An operator's cancel of an old order no pass has adopted yet, whose modify WAITS for its mount, is said NOT
/// sent**: the core sent nothing (no registry holds the order) and the order may still rest at the venue, so the
/// cancel's own line names it (cancel again once a pass adopts it). The modify is withdrawn (its bind places nothing),
/// but never in `NoteCoreOrder::CancelWithdrewModify`'s words, "nothing of this order rests": no one saw it end. Its
/// end says so too: withdrawn, its old order's end unproven, never "cancelled by someone else" (`ModifyEnd::OldGone`).
#[test]
fn a_cancel_of_an_unadopted_order_whose_modify_waits_is_said_not_sent_and_places_nothing() {
    let dir = Scratch::reserved("vco-restore-modify-unadopted-cancel");
    let (next, events) = (cell(), Events::default());
    let q = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut core = restart_without_the_mount(&dir, &next, &events);
    core.restore_modifies(vec![modify_row(&core, Venue::Sim, &q, "rt_b", NOW)]);
    assert!(core.cold.modifies.is_empty(), "PREMISE: it waits for its mount");
    assert!(!core.hot.engine.registry.contains_key(&key(q.as_str())), "PREMISE: no pass adopted q");
    core.dispatch(Ingest::Command(Command::Order(OrderIntent::Cancel(key(q.as_str())))));
    assert!(core.modify_snap().is_empty(), "withdrawn: no Snapshot keeps it");
    core.drain_delivered();
    let not_sent = core.cold.recent_notes.iter().any(|n| {
        matches!(&n.line, vike_execution::RecentLine::Order {
            kind: vike_model::events::EventKind::OrderCancelRejected,
            order_client_id,
            ..
        } if *order_client_id == key(q.as_str()))
    });
    assert!(not_sent, "the cancel is said NOT sent: {:?}", core.hot.recent);
    let withdrew = said_note(&core, crate::runtime::NoteCoreOrderId::CancelWithdrewModify.word());
    assert!(withdrew.is_empty(), "never 'nothing of this order rests': {withdrew:?}");
    let placed = core.hot.engine.client.submissions.len();
    core.dispatch(mount_command(spec("rt-b")));
    core.drive_modifies(NOW + 1);
    assert_eq!(core.hot.engine.client.submissions.len(), placed, "its bind places nothing");
    assert!(core.cold.modifies.is_empty(), "the modify ended");
    let gone = RefusalExecutionOrderId::ModifyOldGone.word();
    assert!(!ended_in(&mut core, gone), "never 'cancelled by someone else': {:?}", core.hot.recent);
    let unproven = RefusalExecutionOrderId::ModifyWithdrawnUnproven.word();
    assert!(ended_in(&mut core, unproven), "withdrawn, its end unproven: {:?}", core.hot.recent);
}

/// I2 — **An answer to the cancel sent again that states no count is no proof on its own**: "no such order" reads as a
/// cancel even when q filled while the node was down, so nothing is placed while the restore still owes its verdict on
/// q; once a pass has judged it (absent, of a kind its client lists), the answer places the replacement.
#[test]
fn a_resumed_modify_waits_for_a_pass_before_it_places_on_an_answer_stating_no_count() {
    let dir = Scratch::reserved("vco-restore-modify-countless");
    let (mut core, q, _events, now) = binance_restart(&dir);
    core.restore_modifies(vec![modify_row(&core, Venue::Binance, &q, "maker_b", NOW - 5_000)]);
    core.drive_modifies(NOW);
    core.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id: key(q.as_str()),
        timestamp: NOW,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    core.drive_modifies(NOW + 1);
    assert!(
        core.hot.engine.client.submissions.is_empty(),
        "no pass judged q yet: {:?}",
        core.hot.recent
    );
    assert_eq!(core.cold.modifies.len(), 1, "it waits for the restore's verdict");
    silent_at(&mut core, &now, 1_000, 3_600_000);
    core.drive_modifies(NOW + 1_001);
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "placed once a pass judged q");
}

/// I1 of a modify still WAITING for its mount — **a pass before the bind still reads its old order's final count**: the
/// pass's cancelled row (0.4 of 1 filled) is noted for a waiting modify too, and kept through the bind, so the
/// replacement goes at the 0.6 left. It used to be noted only for a modify in flight, and the bind placed the whole 1.
#[test]
fn a_pass_before_its_mounts_bind_sizes_a_waiting_modify() {
    let dir = Scratch::reserved("vco-restore-modify-pending-count");
    let (next, events) = (cell(), Events::default());
    let q = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut core = restart_without_the_mount(&dir, &next, &events);
    core.restore_modifies(vec![modify_row(&core, Venue::Sim, &q, "rt_b", NOW)]);
    assert!(core.cold.modifies.is_empty(), "PREMISE: it waits for its mount");
    let row = OrderStatusReport { filled_qty: 0.4, ..report(&q, OrderStatus::Canceled) };
    run(&mut core, vec![row], Vec::new());
    core.dispatch(mount_command(spec("rt-b")));
    core.drive_modifies(NOW + 1);
    let placed = core.hot.engine.client.submissions.last().map(|r| r.qty);
    assert!(
        placed.is_some_and(|qty| (qty - 0.6).abs() < 1e-9),
        "{placed:?}: {:?}",
        core.hot.recent
    );
}
