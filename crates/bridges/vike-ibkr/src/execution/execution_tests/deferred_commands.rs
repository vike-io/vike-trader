//! The loop's upkeep and the commands a learning defers: a held cancel released, a cancel retried when the learning ends.

use super::*;

// -----------------------------------------------------------------------------------------
// W14e (re-review of Part B): F6 (what a submit and a cancel need to know), F7 (the loop's upkeep releases a
// held cancel), F9 (the sweep does not close the learning), and the host's teaching reaching the mapper.
// -----------------------------------------------------------------------------------------

/// **F9.** The stranded-fill sweep must not ask for the day's executions while the connection is LEARNING: its
/// request would end into the learning's `SnapshotEnd` (the mapper cannot tell the two requests apart) and
/// close the learning before its own replay finished.
#[test]
fn the_sweep_asks_for_nothing_while_the_connection_learns_the_venue() {
    use crate::transport::{SnapshotMode, SnapshotRequest};
    let mut m = mapper_with_buffered_execution();
    let mut t = IbkrTransportFake::new().with_socket_identity();
    let calls = t.execution_requests();
    t.open_orders_end(SnapshotMode::Silent);

    m.begin_learning();
    sweep_stranded_fills(&mut m, &mut t, 0, GRACE);
    sweep_stranded_fills(&mut m, &mut t, GRACE, GRACE);
    assert_eq!(*calls.lock().unwrap(), 0, "learning the open orders");
    let _ = m.snapshot_ended(SnapshotRequest::OpenOrders, true);
    sweep_stranded_fills(&mut m, &mut t, 2 * GRACE, GRACE);
    assert_eq!(*calls.lock().unwrap(), 0, "learning the executions");
    assert_eq!(
        m.learning(),
        Learning::Executions,
        "and the learning is still waiting for ITS replay"
    );

    // Once the learning is over the buffered execution is swept as ever.
    let _ = m.snapshot_ended(SnapshotRequest::Executions, true);
    sweep_stranded_fills(&mut m, &mut t, 3 * GRACE, GRACE); // stamps the entry
    sweep_stranded_fills(&mut m, &mut t, 4 * GRACE, GRACE);
    assert_eq!(*calls.lock().unwrap(), 1);
}

/// **F7, the loop's upkeep.** `sweep_tick` asks the venue for the commission a cancel is held for once the bound runs out,
/// releases the cancel one reply window later if nothing came, and sends what comes out on the lane, with the stream
/// dead or not.
#[test]
fn the_upkeep_pass_releases_a_cancel_held_for_a_commission_that_did_not_come() {
    use crate::execution::event_mapper::COMMISSION_REREQUEST_WAIT_MS;
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(16);
    let mut m = mapper_with_buffered_execution();
    let mut t = IbkrTransportFake::new();
    let requests = t.execution_requests();
    let held = m.on_order_status(IbkrOrderStatus {
        order_id: 101,
        order_ref: "order-client-id-A".into(),
        status: "Cancelled".into(),
        filled: 10.0,
        average_fill_price: 190.0,
        ..Default::default()
    });
    assert!(held.is_empty(), "held for the commission of e1");

    sweep_tick(&mut m, &mut t, &events, 0, GRACE, 500);
    assert!(rx.try_recv().is_err(), "inside the bound nothing goes out");
    assert_eq!(*requests.lock().unwrap(), 0, "and nothing is asked");
    sweep_tick(&mut m, &mut t, &events, 500, GRACE, 500);
    assert!(
        rx.try_recv().is_err(),
        "the bound ran out: the venue is asked FIRST, the fee is not booked yet"
    );
    assert_eq!(
        *requests.lock().unwrap(),
        1,
        "the ask is `reqExecutions`, which re-delivers the commission reports"
    );
    sweep_tick(&mut m, &mut t, &events, 500 + COMMISSION_REREQUEST_WAIT_MS, GRACE, 500);
    let mut got = Vec::new();
    while let Ok(Ingest::Event(event)) = rx.try_recv() {
        got.push(event);
    }
    assert!(
        matches!(
            got.as_slice(),
            [
                Event::Fill(_),
                Event::OrderFilled(_) | Event::OrderPartiallyFilled(_),
                Event::OrderCanceled(_)
            ]
        ),
        "the fills (unknown fee) and then the cancel: {got:?}"
    );
}

/// **F6.** A cancel of an order client id the connection does not know YET (the learning is still running when the wait
/// runs out) is answered with the advisory and RETRIED once, when the learning ends and has bound the order.
#[test]
fn a_cancel_of_an_unknown_order_client_id_during_the_learning_is_retried_when_the_learning_ends() {
    use crate::transport::{ScriptedInbound, SnapshotMode, SnapshotRequest};
    use std::sync::mpsc::channel;
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Silent);
    let cancels = fake.cancel_calls();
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
            Duration::from_millis(100),
        );
    });
    std::thread::sleep(Duration::from_millis(100));
    command_tx.send(cancel_of("order-client-id-rested")).unwrap();
    // The advisory says the cancel's wait ran out and it is deferred: only then may the learning end.
    let mut seen: Vec<Ingest> = Vec::new();
    assert!(
        wait_until(Duration::from_secs(5), || {
            seen.extend(std::iter::from_fn(|| rx.try_recv().ok()));
            advisories(&seen, "order-client-id-rested") == 1
        }),
        "past the wait: the advisory went out"
    );
    assert!(cancels.lock().unwrap().is_empty(), "nothing is sent for an order nobody knows");

    // The learning ends and has bound the order: the deferred cancel goes out, once.
    fake.inject(ScriptedInbound::venue_order(105, "order-client-id-rested", 10.0));
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::OpenOrders,
        complete: true,
    });
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::Executions,
        complete: true,
    });
    wait_until(Duration::from_secs(5), || !cancels.lock().unwrap().is_empty());
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();
    seen.extend(std::iter::from_fn(|| rx.try_recv().ok()));

    assert_eq!(
        *cancels.lock().unwrap(),
        [105],
        "the retry reaches the venue under IB's own id, once"
    );
    assert_eq!(
        advisories(&seen, "order-client-id-rested"),
        1,
        "the caller was told once that the request was not sent at first"
    );
}

/// A cancel the loop reads while the connection's `Connected` is still QUEUED waits for the learning like one read
/// during it. The socket queues its connect before the loop runs and the loop folds one inbound a turn, so a cancel
/// sent right after the start (an engine cancelling a restored order after a restart) used to find the connection
/// idle, get the unknown-order advisory, and be dropped for good. Deterministic: the cancel is in the channel before
/// the loop starts, so its first turn reads it with only the next valid id folded.
#[test]
fn a_cancel_read_before_the_queued_connect_is_folded_waits_for_the_learning() {
    use crate::transport::ScriptedInbound;
    use std::sync::mpsc::channel;
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_open_orders(|| {
        vec![ScriptedInbound::venue_order(105, "order-client-id-restored", 10.0)]
    });
    let cancels = fake.cancel_calls();
    let (command_tx, command_rx) = channel();
    command_tx.send(cancel_of("order-client-id-restored")).unwrap();
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    run_loop(
        command_rx,
        events,
        Box::new(fake.clone()),
        Taught::default(),
        Duration::from_secs(30),
        Duration::from_secs(3),
    );

    assert_eq!(*cancels.lock().unwrap(), [105], "the cancel reaches the order the learning bound");
    while let Ok(i) = rx.try_recv() {
        assert!(
            !matches!(i, Ingest::Event(Event::OrderCancelRejected(_))),
            "no unknown-order advisory: {i:?}"
        );
    }
}

/// A deferred cancel is NOT retried when the learning failed: the connection still does not know the order.
#[test]
fn a_deferred_cancel_is_not_retried_when_the_learning_fails() {
    use crate::transport::{ScriptedInbound, SnapshotMode, SnapshotRequest};
    use std::sync::mpsc::channel;
    use vike_execution::event_channel;

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Silent);
    let cancels = fake.cancel_calls();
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
            Duration::from_millis(100),
        );
    });
    std::thread::sleep(Duration::from_millis(100));
    command_tx.send(cancel_of("order-client-id-x")).unwrap();
    // Deferred first (its advisory is out): a cancel read after the row below binds the order would just be sent.
    let mut seen = Vec::new();
    assert!(wait_until(Duration::from_secs(5), || {
        seen.extend(std::iter::from_fn(|| rx.try_recv().ok()));
        advisories(&seen, "order-client-id-x") == 1
    }));
    fake.inject(ScriptedInbound::venue_order(105, "order-client-id-x", 10.0));
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::OpenOrders,
        complete: false,
    });
    std::thread::sleep(Duration::from_millis(400));
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();
    assert!(cancels.lock().unwrap().is_empty(), "a failed learning bound nothing and sent nothing");
}
