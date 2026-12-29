use super::inbound::fold_inbound;
use super::upkeep::sweep_stranded_fills;
use super::*;
use crate::execution::event_mapper::{IbkrCommissionReport, IbkrExecutionDetails, IbkrOrderStatus};
use crate::execution::modify::PendingModify;
use crate::transport::{IbkrTransportFake, ModifyOutcome};
use vike_bridge_core::exec_actor::OrderKeyed;
use vike_log::poll::wait_until;
use vike_model::events::Event;
use vike_order_sessions::test_support::{key, table};

/// The cancel of `order_client_id` as the actor's cancel door queues it: keyed in the process's test table, the
/// one [`Taught::default`] hands the loop.
fn cancel_of(order_client_id: &str) -> ExecutionClientActorCommand {
    ExecutionClientActorCommand::Cancel {
        intent: Default::default(),
        key: OrderKeyed { key: key(order_client_id), sessions: table() },
    }
}

/// The grace window these tests age against — a literal, not the production constant, because
/// what is under test is the WIRING (does a stale entry reach `request_executions`), not the
/// value of the window. `now_ms` is opaque and monotonic, so any scale works.
const GRACE: i64 = 1_000;

/// A mapper holding ONE execution buffered awaiting its commission — the stranded shape.
fn mapper_with_buffered_execution() -> EventMapper {
    let mut ids = OrderVenueIdAllocator::default();
    ids.on_next_valid_id(101);
    let order_id = ids.next_order_id().unwrap();
    ids.bind(order_id, key("order-client-id-A"));
    let mut m = EventMapper::new(ids);
    m.on_submit(order_id, 10.0);
    let _ = m.on_order_status(IbkrOrderStatus {
        order_id,
        order_ref: "order-client-id-A".into(),
        status: "Submitted".into(),
        filled: 0.0,
        average_fill_price: 0.0,
        ..Default::default()
    });
    let evs = m.on_execution_details(IbkrExecutionDetails {
        order_id,
        order_ref: "order-client-id-A".into(),
        exec_id: "e1".into(),
        symbol: "AAPL.SMART.USD".into(),
        side_buy: true,
        shares: 10.0,
        price: 190.0,
        ts: 7,
        ..Default::default()
    });
    assert!(evs.is_empty(), "the fill must not emit before its commission joins");
    m
}

#[test]
fn sweep_asks_the_venue_to_replay_executions_only_once_the_grace_window_passes() {
    let mut m = mapper_with_buffered_execution();
    let mut t = IbkrTransportFake::new();
    let calls = t.execution_requests();

    // Inside the window: no request. (The very first sweep can only STAMP the entry — the
    // mapper is clockless, so nothing knows how old it is until a sweep observes it.)
    sweep_stranded_fills(&mut m, &mut t, 0, GRACE);
    sweep_stranded_fills(&mut m, &mut t, GRACE - 1, GRACE);
    assert_eq!(*calls.lock().unwrap(), 0, "a fresh buffered exec must not provoke a replay");

    // Past it: exactly one account-wide re-request.
    sweep_stranded_fills(&mut m, &mut t, GRACE, GRACE);
    assert_eq!(*calls.lock().unwrap(), 1);
}

#[test]
fn sweep_is_silent_and_free_when_nothing_is_buffered() {
    // The steady state — the overwhelming majority of passes. No `pending` entry means no
    // request at any age, so the loop's 1s cadence costs the venue nothing.
    let mut ids = OrderVenueIdAllocator::default();
    ids.on_next_valid_id(101);
    let mut m = EventMapper::new(ids);
    let mut t = IbkrTransportFake::new();
    let calls = t.execution_requests();
    for tick in 0..10 {
        sweep_stranded_fills(&mut m, &mut t, tick * GRACE * 10, GRACE);
    }
    assert_eq!(*calls.lock().unwrap(), 0);
}

#[test]
fn sweep_stops_re_requesting_once_the_retry_budget_is_spent() {
    let mut m = mapper_with_buffered_execution();
    let mut t = IbkrTransportFake::new();
    let calls = t.execution_requests();
    let mut now = 0;
    // Well past the budget: the ladder must plateau, never hammer the venue forever.
    for _ in 0..(MAX_PENDING_RECOVERY_ATTEMPTS + 5) {
        sweep_stranded_fills(&mut m, &mut t, now, GRACE);
        now += GRACE;
    }
    assert_eq!(*calls.lock().unwrap(), MAX_PENDING_RECOVERY_ATTEMPTS);
}

#[test]
fn a_resync_re_requests_open_orders_and_executions() {
    // A filled order is not an OPEN order, so the open-order snapshot structurally cannot
    // recover a fill lost across the blip — the executions replay is what does.
    let mut m = mapper_with_buffered_execution();
    let mut t = IbkrTransportFake::new();
    let calls = t.execution_requests();
    let evs = fold_inbound(&mut m, &mut t, IbkrInbound::StreamResync);
    assert!(evs.is_empty(), "the resync itself emits nothing");
    assert_eq!(*calls.lock().unwrap(), 1);
}

#[test]
fn the_replay_a_reconnect_triggers_emits_the_stranded_fill_with_the_real_commission() {
    // End to end through `fold_inbound`: the commission was lost, the socket blipped, the
    // resync replays BOTH halves, and the ordinary join emits the fill — carrying IBKR's own
    // commission figure, never a fabricated 0.0.
    let mut m = mapper_with_buffered_execution();
    let mut t = IbkrTransportFake::new();
    assert!(fold_inbound(&mut m, &mut t, IbkrInbound::StreamResync).is_empty());

    // What `reqExecutions` delivers: the execution, then its commission report.
    let replayed_execution = IbkrInbound::ExecutionDetails(IbkrExecutionDetails {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        exec_id: "e1".into(),
        symbol: "AAPL.SMART.USD".into(),
        side_buy: true,
        shares: 10.0,
        price: 190.0,
        ts: 7,
        ..Default::default()
    });
    assert!(fold_inbound(&mut m, &mut t, replayed_execution).is_empty());
    let replayed_commission = IbkrInbound::Commission(IbkrCommissionReport {
        exec_id: "e1".into(),
        commission: 1.25,
        currency: "USD".into(),
    });
    match fold_inbound(&mut m, &mut t, replayed_commission).as_slice() {
        [Event::Fill(bare), Event::OrderFilled(f)] => {
            assert_eq!(bare.commission, f.fill.commission);
            assert_eq!(f.order_client_id, key("order-client-id-A"));
            assert_eq!(f.fill.trade_id, "e1");
            assert_eq!(f.fill.last_qty, 10.0);
            assert_eq!(f.fill.commission, 1.25);
        }
        other => panic!("expected exactly one OrderFilled, got {other:?}"),
    }

    // A SECOND reconnect replays the same pair again — now inert, so the recovery cannot
    // become a double-fill generator.
    assert!(fold_inbound(&mut m, &mut t, IbkrInbound::StreamResync).is_empty());
    let again = IbkrInbound::ExecutionDetails(IbkrExecutionDetails {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        exec_id: "e1".into(),
        symbol: "AAPL.SMART.USD".into(),
        side_buy: true,
        shares: 10.0,
        price: 190.0,
        ts: 7,
        ..Default::default()
    });
    assert!(fold_inbound(&mut m, &mut t, again).is_empty());
    let again_c = IbkrInbound::Commission(IbkrCommissionReport {
        exec_id: "e1".into(),
        commission: 1.25,
        currency: "USD".into(),
    });
    assert!(fold_inbound(&mut m, &mut t, again_c).is_empty());
}

/// End to end through `fold_inbound` (decision 0238): the fill joins its commission, IB then REVISES the figure (and
/// re-sends it), and the revision leaves as a `CommissionCorrection` carrying the total over the fill's commission, once. The
/// engine's own ledger books it by the difference (`vike-execution`'s `commission_correction_fold` suite).
#[test]
fn a_revised_commission_leaves_as_a_commission_correction_once() {
    let mut m = mapper_with_buffered_execution();
    let mut t = IbkrTransportFake::new();
    let report = |commission: f64| {
        IbkrInbound::Commission(IbkrCommissionReport {
            exec_id: "e1".into(),
            commission,
            currency: "USD".into(),
        })
    };
    assert!(matches!(
        fold_inbound(&mut m, &mut t, report(1.25)).as_slice(),
        [Event::Fill(f), Event::OrderFilled(_)] if f.commission == 1.25
    ));
    assert!(fold_inbound(&mut m, &mut t, report(1.25)).is_empty(), "IB re-sending the figure");
    match fold_inbound(&mut m, &mut t, report(1.40)).as_slice() {
        [Event::CommissionCorrection(a)] => {
            assert!((a.extra_commission - 0.15).abs() < 1e-12, "{}", a.extra_commission);
            assert_eq!(
                (a.trade_id.text().as_str(), a.order_client_id),
                ("e1", key("order-client-id-A"))
            );
            assert_eq!(
                (a.symbol.as_str(), a.last_price, a.timestamp),
                ("AAPL.SMART.USD", 190.0, 7)
            );
        }
        other => panic!("expected one FeeAdjustment, got {other:?}"),
    }
    assert!(fold_inbound(&mut m, &mut t, report(1.40)).is_empty(), "the revision again");
}

/// The death notice latches the registry closed and — unlike the resync it used to be spelled
/// as — issues NO venue requests. `request_open_orders`/`request_executions` are answered
/// THROUGH the pump that has just exited, so on a dead stream they are writes into a socket
/// nobody reads: at best a logged error, at worst a kernel-buffered `Ok` that looks like it
/// worked.
#[test]
fn a_stream_death_latches_the_venue_and_requests_nothing() {
    let mut m = mapper_with_buffered_execution();
    let mut t = IbkrTransportFake::new();
    let calls = t.execution_requests();

    let evs = fold_inbound(
        &mut m,
        &mut t,
        IbkrInbound::StreamDead { reason: "connection reset by peer".into() },
    );
    assert!(
        evs.is_empty(),
        "the death itself emits nothing — in-flight state is UNKNOWN, not terminal"
    );
    assert_eq!(
        *calls.lock().unwrap(),
        0,
        "a dead stream must provoke NO replay request — the resync arm is the other variant"
    );
    assert!(m.ids().stream_dead());
    assert_eq!(m.ids().stream_death_reason(), Some("connection reset by peer"));
    assert!(!m.ids().is_connected());
}

/// The stranded-fill sweep must stop once the stream is dead. Its whole mechanism is "ask IBKR
/// to re-deliver, and read the answer off the pump" — with the pump gone the answer can never
/// arrive, so an ungated sweep spends the entire finite retry budget on writes that cannot be
/// answered, and the ladder is exhausted for a rebuilt connection that could still have used it.
#[test]
fn the_stranded_fill_sweep_stops_once_the_stream_is_dead() {
    let mut m = mapper_with_buffered_execution();
    let mut t = IbkrTransportFake::new();
    let calls = t.execution_requests();

    // Alive: the ladder runs (this is `sweep_asks_the_venue_…`'s established behaviour).
    sweep_stranded_fills(&mut m, &mut t, 0, GRACE);
    sweep_stranded_fills(&mut m, &mut t, GRACE, GRACE);
    assert_eq!(*calls.lock().unwrap(), 1, "control: the ladder runs on a live stream");

    // Dead: every further pass must be a no-op, however far the clock is advanced and however
    // much retry budget is left. Without the gate this loop spends the rest of the budget.
    let _ = fold_inbound(&mut m, &mut t, IbkrInbound::StreamDead { reason: "reset".into() });
    let mut now = GRACE;
    for _ in 0..(MAX_PENDING_RECOVERY_ATTEMPTS + 5) {
        now += GRACE;
        sweep_stranded_fills(&mut m, &mut t, now, GRACE);
    }
    assert_eq!(
        *calls.lock().unwrap(),
        1,
        "a dead stream must end the ladder — no further replay requests may be issued"
    );
}

/// The whole point of splitting the variant: the two conditions must NOT fold the same way.
/// `StreamResync` re-requests state; `StreamDead` latches the venue closed and requests nothing.
#[test]
fn resync_and_death_fold_differently() {
    let mut resync_m = mapper_with_buffered_execution();
    let mut resync_t = IbkrTransportFake::new();
    let resync_calls = resync_t.execution_requests();
    let _ = fold_inbound(&mut resync_m, &mut resync_t, IbkrInbound::StreamResync);

    let mut dead_m = mapper_with_buffered_execution();
    let mut dead_t = IbkrTransportFake::new();
    let dead_calls = dead_t.execution_requests();
    let _ = fold_inbound(&mut dead_m, &mut dead_t, IbkrInbound::StreamDead { reason: "x".into() });

    assert_eq!(*resync_calls.lock().unwrap(), 1, "resync re-requests the day's executions");
    assert_eq!(*dead_calls.lock().unwrap(), 0, "death requests nothing");
    assert!(!resync_m.ids().stream_dead(), "a resync must NOT latch the venue closed");
    assert!(dead_m.ids().stream_dead());
}

/// The orders named in the death log are the ones whose venue state became unknowable — the
/// list an operator takes to TWS. Nothing is synthesized for them, so NAMING them is the only
/// thing the bridge can truthfully do.
#[test]
fn the_death_notice_can_name_the_orders_left_in_limbo() {
    let m = mapper_with_buffered_execution();
    assert_eq!(m.live_order_client_ids(), vec!["order-client-id-A"]);
}

/// The learning backstop: a snapshot request nothing ever ends is FAILED at the deadline, not pending
/// for ever. Observable through its effect: an end marker that turns up AFTER the deadline moves nothing
/// (no executions replay is asked for, the link is not announced up).
#[test]
fn a_snapshot_nothing_ends_is_abandoned_at_the_learning_deadline() {
    use crate::transport::{ScriptedInbound, SnapshotMode, SnapshotRequest};
    use std::sync::mpsc::channel;
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Silent);
    let exec_requests = fake.execution_requests();
    let (command_tx, command_rx) = channel();
    let transport = Box::new(fake.clone());
    // The late end goes in the moment the loop says it gave the learning up, not after a sleep it may not have run in.
    let (late_tx, late) = channel();
    let venue = fake.clone();
    let taught = Taught::default();
    let worker = std::thread::spawn(move || {
        vike_log::capture::watched(
            move |event| {
                if event.message.contains("were NOT learned") {
                    venue.inject(ScriptedInbound::SnapshotEnd {
                        snapshot: SnapshotRequest::OpenOrders,
                        complete: true,
                    });
                    let _ = late_tx.send(());
                }
            },
            || {
                run_loop(
                    command_rx,
                    events,
                    transport,
                    taught,
                    Duration::from_millis(200),
                    Duration::from_millis(100),
                )
            },
        );
    });

    late.recv_timeout(Duration::from_secs(10)).expect("the learning was given up");
    assert!(wait_until(Duration::from_secs(5), || fake.undelivered() == 0), "the late end folded");
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();

    assert_eq!(*exec_requests.lock().unwrap(), 0, "a late end moves nothing once abandoned");
    while let Ok(i) = rx.try_recv() {
        assert!(!matches!(i, Ingest::TradeLink(_)), "no link transition: {i:?}");
    }
}

/// **R5, the bound.** The wait for the learning is bounded: a transport that never ends it does not hold a
/// submit for ever; past the bound the order is REFUSED terminally (F6: the connection does not know which
/// orders of this client rest, so an id handed out now could be a resting order's), and a cancel of an unknown
/// order client id is refused loudly.
#[test]
fn the_wait_for_the_learning_is_bounded() {
    crate::testing::hold_operator_rows();
    use crate::transport::SnapshotMode;
    use std::sync::mpsc::channel;
    use vike_execution::{Ingest, event_channel};
    use vike_model::OrderRequest;

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Silent);
    let places = fake.place_calls();
    let (command_tx, command_rx) = channel();
    let transport = Box::new(fake.clone());
    let taught = Taught::default();
    let worker = std::thread::spawn(move || {
        run_loop(
            command_rx,
            events,
            transport,
            taught,
            Duration::from_secs(30),
            Duration::from_millis(250),
        );
    });
    std::thread::sleep(Duration::from_millis(100));

    let order = OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("order-client-id-late"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    command_tx
        .send(ExecutionClientActorCommand::Submit(
            Box::new(order),
            std::time::Instant::now(),
            table(),
        ))
        .unwrap();
    command_tx.send(cancel_of("order-client-id-unknown")).unwrap();
    std::thread::sleep(Duration::from_millis(1_200));
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();

    assert!(places.lock().unwrap().is_empty(), "nothing was placed once the bound passed");
    let (mut refused, mut rejected) = (false, false);
    while let Ok(i) = rx.try_recv() {
        match i {
            Ingest::Event(Event::OrderCancelRejected(r)) => {
                // NOT sent: no venue order is known for it
                refused |= r.order_client_id
                    == vike_order_sessions::test_support::key("order-client-id-unknown")
                    && r.error.map(vike_errors::NestedError::written)
                        == RefusalIbkrOrder::UnknownOrder.checked_error();
            }
            Ingest::Event(Event::OrderRejected(r)) => {
                rejected |= r.order_client_id
                    == vike_order_sessions::test_support::key("order-client-id-late")
            }
            _ => {}
        }
    }
    assert!(rejected, "the submit is rejected terminally, with words");
    assert!(
        refused,
        "and the cancel of an unknown order client id is refused loudly after its own bound"
    );
}

/// The unknown-order advisories `order_client_id` drew among `seen`.
fn advisories(seen: &[vike_execution::Ingest], order_client_id: &str) -> usize {
    let order = key(order_client_id);
    seen.iter()
        .filter(|i| {
            matches!(i, vike_execution::Ingest::Event(Event::OrderCancelRejected(r))
                if r.order_client_id == order)
        })
        .count()
}

#[path = "execution_tests/deferred_commands.rs"]
#[cfg(test)]
mod deferred_commands;

#[path = "execution_tests/learning_retry.rs"]
#[cfg(test)]
mod learning_retry;

#[path = "execution_tests/teaching_and_modifies.rs"]
#[cfg(test)]
mod teaching_and_modifies;

#[path = "execution_tests/link_and_handover.rs"]
#[cfg(test)]
mod link_and_handover;

#[path = "execution_tests/modify_and_cancel.rs"]
#[cfg(test)]
mod modify_and_cancel;

#[path = "execution_tests/order_kinds.rs"]
#[cfg(test)]
mod order_kinds;
