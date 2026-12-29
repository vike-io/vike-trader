//! What the host taught reaching the fills, and the modifies a learning defers or a wait makes stale.

use super::*;

/// The host's teaching (`adopt_restored`) reaches the exec loop's mapper: the fill of a rebound order carries the
/// symbol the engine registered it under, not the instrument IB echoed.
#[test]
fn what_the_host_taught_about_a_restored_order_stamps_its_fills() {
    crate::testing::hold_operator_rows();
    use crate::transport::ScriptedInbound;
    use std::sync::mpsc::channel;
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_open_orders(|| {
        vec![ScriptedInbound::venue_order(105, "order-client-id-rested", 10.0)]
    });
    fake.on_request_executions(|| {
        vec![
            ScriptedInbound::ExecutionOf {
                order_id: 105,
                order_ref: "order-client-id-rested".into(),
                exec_id: "e1".into(),
                symbol: "EUR.IDEALPRO.USD".into(),
                shares: 4.0,
                price: 1.1,
                client_id: crate::transport::FAKE_CLIENT_ID,
            },
            ScriptedInbound::Commission { exec_id: "e1".into(), commission: 1.0 },
        ]
    });
    let taught = Taught::default();
    taught.teach(&[RestoredOrder::new(key("order-client-id-rested"), "EURUSD")], &table());
    let (command_tx, command_rx) = channel();
    let transport = Box::new(fake.clone());
    let run_taught = taught.clone();
    let worker = std::thread::spawn(move || {
        run_loop(
            command_rx,
            events,
            transport,
            run_taught,
            Duration::from_secs(30),
            Duration::from_millis(100),
        );
    });
    // The fill is what this waits for, not a sleep the learning may not have finished in.
    let mut symbols = Vec::new();
    wait_until(Duration::from_secs(5), || {
        while let Ok(i) = rx.try_recv() {
            if let Ingest::Event(Event::Fill(f)) = i {
                symbols.push(f.symbol.to_string());
            }
        }
        !symbols.is_empty()
    });
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();

    assert_eq!(symbols, ["EURUSD"], "the user name the host taught, never IB's echo");
}

/// The modify of an order client id not known yet during the learning is deferred like the cancel: the advisory now, ONE retry
/// when the learning has bound the order.
#[test]
fn a_modify_of_an_unknown_order_client_id_during_the_learning_is_retried_when_the_learning_ends() {
    crate::testing::hold_operator_rows();
    use crate::transport::{ScriptedInbound, SnapshotMode, SnapshotRequest};
    use std::sync::mpsc::channel;
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Silent);
    let modifies = fake.modify_calls();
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
    let resting = vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("order-client-id-rested"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 10.0,
        price: Some(100.0),
        order_type: vike_model::OrderType::Limit,
        ..Default::default()
    };
    command_tx
        .send(ExecutionClientActorCommand::Modify {
            order: Box::new(resting),
            new_qty: None,
            new_price: Some(101.0),
            new_trigger_price: None,
            queued_at: std::time::Instant::now(),
            sessions: table(),
        })
        .unwrap();
    // The advisory says the modify's wait ran out and it is deferred: only then may the learning end.
    let mut seen: Vec<Ingest> = Vec::new();
    let modify_advisories = |seen: &[Ingest]| {
        seen.iter()
            .filter(|i| {
                matches!(i, Ingest::Event(Event::OrderModifyRejected(r))
                    if r.order_client_id == vike_order_sessions::test_support::key("order-client-id-rested"))
            })
            .count()
    };
    assert!(wait_until(Duration::from_secs(5), || {
        seen.extend(std::iter::from_fn(|| rx.try_recv().ok()));
        modify_advisories(&seen) == 1
    }));
    assert!(modifies.lock().unwrap().is_empty(), "nothing is sent for an order nobody knows yet");

    fake.inject(ScriptedInbound::venue_order(105, "order-client-id-rested", 10.0));
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::OpenOrders,
        complete: true,
    });
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::Executions,
        complete: true,
    });
    wait_until(Duration::from_secs(5), || !modifies.lock().unwrap().is_empty());
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();
    seen.extend(std::iter::from_fn(|| rx.try_recv().ok()));

    assert_eq!(
        *modifies.lock().unwrap(),
        [105],
        "the retry reaches the transport under IB's own id"
    );
    assert_eq!(modify_advisories(&seen), 1, "the caller was told once");
}

/// **Arrival order.** What was deferred during the learning goes out BEFORE a later command whose own wait for the
/// learning saw it end. Here a modify is deferred, then a cancel of the same order waits, and the learning ends inside
/// that wait: the cancel used to go out first and the deferred modify re-placed an order whose cancel was on its way.
#[test]
fn a_deferred_modify_goes_before_the_cancel_whose_wait_saw_the_learning_end() {
    crate::testing::hold_operator_rows();
    use crate::transport::{ScriptedInbound, SnapshotMode, SnapshotRequest};
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Silent);
    let cancels = fake.cancel_calls();
    let learning_asked = fake.open_order_requests();
    // How many cancels had gone out when each modify did.
    let cancels_at_modify = Arc::new(Mutex::new(Vec::new()));
    let (seen_cancels, seen) = (Arc::clone(&cancels), Arc::clone(&cancels_at_modify));
    fake.on_modify_order(move |_| {
        seen.lock().unwrap().push(seen_cancels.lock().unwrap().len());
        Vec::new()
    });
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
            Duration::from_millis(1_000),
        );
    });
    assert!(
        wait_until(Duration::from_secs(5), || *learning_asked.lock().unwrap() == 1),
        "the learning runs"
    );
    let resting = vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("order-client-id-rested"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 10.0,
        price: Some(100.0),
        order_type: vike_model::OrderType::Limit,
        ..Default::default()
    };
    command_tx
        .send(ExecutionClientActorCommand::Modify {
            order: Box::new(resting),
            new_qty: None,
            new_price: Some(101.0),
            new_trigger_price: None,
            queued_at: std::time::Instant::now(),
            sessions: table(),
        })
        .unwrap();
    command_tx.send(cancel_of("order-client-id-rested")).unwrap();
    // The modify's wait ran out (its advisory is out, it is deferred); the cancel is now waiting for the learning.
    assert!(wait_until(Duration::from_secs(5), || {
        matches!(rx.try_recv(), Ok(Ingest::Event(Event::OrderModifyRejected(_))))
    }));
    std::thread::sleep(Duration::from_millis(200));
    fake.inject(ScriptedInbound::venue_order(105, "order-client-id-rested", 10.0));
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::OpenOrders,
        complete: true,
    });
    assert!(wait_until(Duration::from_secs(5), || !cancels.lock().unwrap().is_empty()));
    std::thread::sleep(Duration::from_millis(200));
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();

    assert_eq!(*cancels.lock().unwrap(), [105]);
    assert_eq!(*cancels_at_modify.lock().unwrap(), [0], "the deferred modify went out first, once");
}

/// A resting limit of AAPL under `order_client_id`, as the engine holds it.
fn resting_limit(order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 10.0,
        price: Some(100.0),
        order_type: OrderType::Limit,
        ..Default::default()
    }
}

/// A price modify of `order` that joined the queue at `queued_at`.
fn modify_queued_at(order: OrderRequest, queued_at: Instant) -> ExecutionClientActorCommand {
    ExecutionClientActorCommand::Modify {
        order: Box::new(order),
        new_qty: None,
        new_price: Some(101.0),
        new_trigger_price: None,
        queued_at,
        sessions: table(),
    }
}

/// **A modify that waited past `MAX_MODIFY_WAIT` is refused unsent, a fresh one is sent, and a cancel queued behind
/// stale modifies goes out** (the CI box, 2026-11-19: a maker's modifies queued for minutes and each went out minutes old). This
/// loop is not the shared `run_loop`, so `modify` asks its question itself, in its words
/// (`vike_bridge_core::exec_actor::too_old_to_modify`).
#[test]
fn a_stale_modify_is_refused_unsent_and_a_cancel_behind_stale_modifies_goes_out() {
    crate::testing::hold_operator_rows();
    use crate::transport::{ScriptedInbound, SnapshotMode, SnapshotRequest};
    use std::sync::mpsc::channel;
    use vike_bridge_core::exec_actor::MAX_MODIFY_WAIT;
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Silent);
    let (modifies, cancels, learning_asked) =
        (fake.modify_calls(), fake.cancel_calls(), fake.open_order_requests());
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
            Duration::from_secs(2),
        );
    });
    assert!(
        wait_until(Duration::from_secs(5), || *learning_asked.lock().unwrap() == 1),
        "the learning runs"
    );
    // The learning binds two resting orders: 105 to modify, 106 to cancel.
    fake.inject(ScriptedInbound::venue_order(105, "modified", 10.0));
    fake.inject(ScriptedInbound::venue_order(106, "resting", 10.0));
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::OpenOrders,
        complete: true,
    });
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::Executions,
        complete: true,
    });
    let stale = Instant::now() - MAX_MODIFY_WAIT - Duration::from_secs(1);
    command_tx.send(modify_queued_at(resting_limit("modified"), stale)).unwrap();
    command_tx.send(modify_queued_at(resting_limit("modified"), stale)).unwrap();
    command_tx.send(cancel_of("resting")).unwrap();
    command_tx.send(modify_queued_at(resting_limit("modified"), Instant::now())).unwrap();
    assert!(
        wait_until(Duration::from_secs(5), || !modifies.lock().unwrap().is_empty()),
        "the fresh modify goes out"
    );
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();

    assert_eq!(*modifies.lock().unwrap(), [105], "no stale modify reached the venue");
    assert_eq!(*cancels.lock().unwrap(), [106], "the cancel behind them went out");
    let mut refused = Vec::new();
    while let Ok(i) = rx.try_recv() {
        if let Ingest::Event(Event::OrderModifyRejected(r)) = i {
            refused.push((r.order_client_id, r.error.map(vike_errors::NestedError::written)));
        }
    }
    assert_eq!(refused.len(), 2, "each stale modify is answered: {refused:?}");
    for (order_client_id, error) in &refused {
        assert_eq!(*order_client_id, key("modified"));
        assert!(is_too_old_to_modify(*error), "{error:?}");
    }
}

/// Whether `error` is the shared refusal of a modify that waited past its 5 s (`MAX_MODIFY_WAIT`): NOT sent. The wait
/// itself is measured, so its id and its bound.
fn is_too_old_to_modify(error: Option<vike_errors::ErrorCode>) -> bool {
    let id = vike_bridge_core::refusals::RefusalBridgeCoreOrder::TooOldToModify {
        waited_s: 0.0,
        max_s: 0,
    }
    .error_code()
    .id;
    error.is_some_and(|e| e.id == id && matches!(e.params(), [_, vike_errors::ParamValue::Uint(5)]))
}

/// **A modify kept in [`Deferred`] keeps the stamp it was queued with.** Fresh when the loop took it, it waited out the
/// learning for an order the connection did not know yet; the learning ends past its `MAX_MODIFY_WAIT`, so the one
/// retry is refused in the same words and nothing is sent.
#[test]
fn a_modify_deferred_past_its_wait_is_refused_at_the_retry_and_not_sent() {
    crate::testing::hold_operator_rows();
    use crate::transport::{ScriptedInbound, SnapshotMode, SnapshotRequest};
    use std::sync::mpsc::channel;
    use vike_bridge_core::exec_actor::MAX_MODIFY_WAIT;
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Silent);
    let (modifies, learning_asked) = (fake.modify_calls(), fake.open_order_requests());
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
    assert!(
        wait_until(Duration::from_secs(5), || *learning_asked.lock().unwrap() == 1),
        "the learning runs"
    );
    // 2 s of its wait left when sent: fresh at the loop, too old once the learning ends below.
    let queued_at = Instant::now() - MAX_MODIFY_WAIT + Duration::from_secs(2);
    command_tx.send(modify_queued_at(resting_limit("order-client-id-rested"), queued_at)).unwrap();
    let mut errors = Vec::new();
    let mut refusals_reach = |n: usize| {
        wait_until(Duration::from_secs(5), || {
            while let Ok(i) = rx.try_recv() {
                if let Ingest::Event(Event::OrderModifyRejected(r)) = i {
                    errors.push(r.error.map(vike_errors::NestedError::written));
                }
            }
            errors.len() >= n
        })
    };
    assert!(refusals_reach(1), "the advisory: deferred");
    let left = MAX_MODIFY_WAIT.saturating_sub(queued_at.elapsed());
    std::thread::sleep(left + Duration::from_millis(200));
    fake.inject(ScriptedInbound::venue_order(105, "order-client-id-rested", 10.0));
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::OpenOrders,
        complete: true,
    });
    fake.inject(ScriptedInbound::SnapshotEnd {
        snapshot: SnapshotRequest::Executions,
        complete: true,
    });
    assert!(refusals_reach(2), "the retry is answered");
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();

    assert!(modifies.lock().unwrap().is_empty(), "the stale retry reached no venue");
    // both NOT sent: the order is unknown yet, then the retry is too old
    assert_eq!(errors[0], RefusalIbkrOrder::UnknownOrder.checked_error(), "{errors:?}");
    assert!(is_too_old_to_modify(errors[1]), "{errors:?}");
}

/// **A submit is never held for a later command.** With the learning parked on the host's handover (no
/// `adopt_restored` yet: the open orders are known, the executions replay is held), a lone submit reaches the
/// transport after its bounded wait, with nothing sent behind it and the learning still running.
#[test]
fn a_submit_during_the_learning_reaches_the_transport_with_no_further_command() {
    crate::testing::hold_operator_rows();
    use std::sync::mpsc::channel;
    use vike_execution::event_channel;

    let (events, _rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    let places = fake.place_calls();
    let taught = Taught::gated();
    let (command_tx, command_rx) = channel();
    let transport = Box::new(fake.clone());
    let run_taught = taught.clone();
    let worker = std::thread::spawn(move || {
        run_loop(
            command_rx,
            events,
            transport,
            run_taught,
            Duration::from_secs(30),
            Duration::from_millis(100),
        );
    });
    assert!(
        wait_until(Duration::from_secs(5), || taught.is_awaiting()),
        "learning, held for the host"
    );
    let order = vike_model::OrderRequest {
        order_client_id: key("order-client-id-new"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 1.0,
        price: Some(100.0),
        order_type: vike_model::OrderType::Limit,
        ..Default::default()
    };
    command_tx
        .send(ExecutionClientActorCommand::Submit(
            Box::new(order),
            std::time::Instant::now(),
            table(),
        ))
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(5), || places.lock().unwrap().len() == 1),
        "the submit reached the transport on its own"
    );
    assert!(taught.is_awaiting(), "while the learning still runs");
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();
}
