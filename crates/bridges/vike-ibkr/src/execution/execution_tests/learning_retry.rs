//! A failed learning with a retry left, and the submits and cancels that wait on it.

use super::*;

// -----------------------------------------------------------------------------------------
// A FAILED learning with a retry left (`LEARN_RETRY_BACKOFF`) is not over for what waits on it, and the connect window
// is closed for a submit too. Each loop below starts with its first command already in the channel, so the turn that
// reads it is fixed; the thread only lets the retry's wall-clock wait pass.
// -----------------------------------------------------------------------------------------

// One retry of a failed learning, at once or 200 ms after the failure (production: 2 s, then 5 s).
const RETRY_AT_ONCE: &[Duration] = &[Duration::ZERO];
const RETRY_LATER: &[Duration] = &[Duration::from_millis(200)];

/// The loop over `fake` on a thread, with `retry` and a command wait of `learn_wait` for the learning.
fn spawn_retrying_loop(
    command_rx: std::sync::mpsc::Receiver<ExecutionClientActorCommand>,
    events: vike_execution::EventSender,
    fake: &IbkrTransportFake,
    learn_wait: Duration,
    retry: &'static [Duration],
) -> std::thread::JoinHandle<()> {
    let times = LoopTimes {
        learn_deadline: Duration::from_secs(30),
        learn_wait,
        retry,
        ..LoopTimes::PRODUCTION
    };
    let transport = Box::new(fake.clone());
    let taught = Taught::default();
    std::thread::spawn(move || {
        run_loop_with(&command_rx, events, transport, taught, times, unstepped())
    })
}

/// The open-order requests from the `from`-th on (1-based) list `order_client_id` resting as IB's order 105.
fn rests_from_request(fake: &mut IbkrTransportFake, from: u32, order_client_id: &'static str) {
    use crate::transport::ScriptedInbound;
    let mut asked = 0;
    fake.on_request_open_orders(move || {
        asked += 1;
        if asked >= from {
            vec![ScriptedInbound::venue_order(105, order_client_id, 10.0)]
        } else {
            vec![]
        }
    });
}

/// A cancel DEFERRED while the learning ran survives that attempt failing and goes out when the retry learns the order.
/// It used to be thrown away in the very turn the retry was scheduled: `retry_deferred` saw "not learning, not learned".
#[test]
fn a_deferred_cancel_survives_a_failed_attempt_and_goes_out_after_the_retry() {
    use crate::transport::SnapshotMode;
    use vike_execution::event_channel;

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_ends(&[SnapshotMode::Failed, SnapshotMode::Complete]);
    rests_from_request(&mut fake, 2, "order-client-id-restored");
    let cancels = fake.cancel_calls();
    let (command_tx, command_rx) = std::sync::mpsc::channel();
    // Read on the first turn with no wait (`learn_wait` zero): deferred while the first attempt runs, whose failure
    // the next turn folds, 200 ms before its retry.
    command_tx.send(cancel_of("order-client-id-restored")).unwrap();
    let worker = spawn_retrying_loop(command_rx, events, &fake, Duration::ZERO, RETRY_LATER);
    let sent = wait_until(Duration::from_secs(5), || *cancels.lock().unwrap() == [105]);
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();

    assert!(sent, "the retry learned the order and the deferred cancel reached it: {cancels:?}");
    let seen: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(advisories(&seen, "order-client-id-restored"), 1, "told once, when it was deferred");
}

/// A cancel read once an attempt FAILED, before its retry, is held back too: `Failed` did not count as learning, so
/// it got the advisory and was never retried.
#[test]
fn a_cancel_between_a_failed_attempt_and_its_retry_is_held_and_goes_out() {
    use crate::transport::SnapshotMode;
    use vike_execution::event_channel;

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_ends(&[SnapshotMode::Failed, SnapshotMode::Complete]);
    rests_from_request(&mut fake, 2, "order-client-id-restored");
    let cancels = fake.cancel_calls();
    let (command_tx, command_rx) = std::sync::mpsc::channel();
    // Read on the first turn: its wait for the learning folds the connect and the first attempt's failure, and it is
    // judged with the attempt failed and the retry 200 ms away.
    command_tx.send(cancel_of("order-client-id-restored")).unwrap();
    let worker =
        spawn_retrying_loop(command_rx, events, &fake, Duration::from_secs(3), RETRY_LATER);
    let sent = wait_until(Duration::from_secs(5), || *cancels.lock().unwrap() == [105]);
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();

    assert!(sent, "held for the retry, then sent to the order it learned: {cancels:?}");
    let seen: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(advisories(&seen, "order-client-id-restored"), 1);
}

/// Once the LAST attempt failed, what waited is given up: its caller had the advisory, and nothing stays held. A later
/// learning that lists the order (a `Connected` folded after the give-up) sends nothing.
#[test]
fn after_the_last_attempt_fails_a_deferred_cancel_is_given_up_not_held() {
    use crate::transport::{ScriptedInbound, SnapshotMode};
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_ends(&[SnapshotMode::Failed, SnapshotMode::Failed]);
    rests_from_request(&mut fake, 3, "order-client-id-restored");
    let cancels = fake.cancel_calls();
    let requests = fake.open_order_requests();
    let (command_tx, command_rx) = std::sync::mpsc::channel();
    command_tx.send(cancel_of("order-client-id-restored")).unwrap();
    let worker =
        spawn_retrying_loop(command_rx, events, &fake, Duration::from_secs(3), RETRY_AT_ONCE);
    assert!(
        wait_until(Duration::from_secs(5), || *requests.lock().unwrap() == 2),
        "the one retry ran"
    );
    // Queued behind the retry's failed end, so folded after the give-up.
    fake.inject(ScriptedInbound::Connected);
    let mut seen = Vec::new();
    let learned = wait_until(Duration::from_secs(5), || {
        seen.extend(std::iter::from_fn(|| rx.try_recv().ok()));
        seen.iter().any(|i| matches!(i, Ingest::TradeLink(t) if t.up))
    });
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();
    seen.extend(std::iter::from_fn(|| rx.try_recv().ok()));

    assert!(learned, "the later learning ended");
    assert!(cancels.lock().unwrap().is_empty(), "nothing was held to send: {cancels:?}");
    assert_eq!(advisories(&seen, "order-client-id-restored"), 1, "its caller was told, once");
}

/// **The riskier half of the connect window**: a SUBMIT read before the queued `Connected` is folded waits for the
/// learning, so its order id is handed out past this client's resting orders. IB's next valid id can sit at a resting
/// order's id (101 here) after a sequence reset, and a `placeOrder` under that id MODIFIES the resting order.
#[test]
fn a_submit_read_before_the_queued_connect_is_folded_takes_an_id_past_the_resting_orders() {
    use crate::transport::ScriptedInbound;
    use vike_execution::event_channel;
    use vike_model::OrderRequest;

    crate::testing::hold_operator_rows();
    let (events, _rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_open_orders(|| {
        vec![ScriptedInbound::venue_order(101, "order-client-id-resting", 10.0)]
    });
    let places = fake.place_calls();
    let (command_tx, command_rx) = std::sync::mpsc::channel();
    let order = OrderRequest {
        order_client_id: key("order-client-id-new"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    command_tx
        .send(ExecutionClientActorCommand::Submit(Box::new(order), Instant::now(), table()))
        .unwrap();
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    run_loop(
        command_rx,
        events,
        Box::new(fake.clone()),
        Taught::default(),
        Duration::from_secs(30),
        Duration::from_secs(3),
    );

    let places = places.lock().unwrap();
    assert_eq!(places.len(), 1, "placed once the learning ended: {places:?}");
    assert!(places[0] > 101, "never under the resting order's id: {places:?}");
}

/// A market buy of AAPL read before anything queued on `fake` is folded, with the venue's death queued behind the
/// handshake, run through the real loop on this thread. What happened on the loop's thread, in order (the death's fold,
/// by its log line, and the order's write), and the events it sent.
fn a_submit_ahead_of_a_queued_death(
    mut fake: IbkrTransportFake,
    taught: Taught,
) -> (Vec<&'static str>, Vec<Event>) {
    use crate::transport::ScriptedInbound;
    use std::sync::{Arc, Mutex};
    use vike_execution::{Ingest, event_channel};

    crate::testing::hold_operator_rows();
    fake.script(ScriptedInbound::StreamDead { reason: "connection reset by peer".into() });
    let happened = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let written = Arc::clone(&happened);
    fake.on_place_order(move |_| {
        written.lock().unwrap().push("order written");
        Vec::new()
    });
    let (events, mut rx) = event_channel(64);
    let (command_tx, command_rx) = std::sync::mpsc::channel();
    let order = OrderRequest {
        order_client_id: key("order-client-id-behind-a-death"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 10.0,
        order_type: OrderType::Market,
        ..Default::default()
    };
    command_tx
        .send(ExecutionClientActorCommand::Submit(Box::new(order), Instant::now(), table()))
        .unwrap();
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    let died = Arc::clone(&happened);
    vike_log::capture::watched(
        move |e| {
            if e.message.contains("ORDER-UPDATE STREAM DEAD") {
                died.lock().unwrap().push("death folded");
            }
        },
        || {
            run_loop(
                command_rx,
                events,
                Box::new(fake),
                taught,
                Duration::from_secs(30),
                Duration::from_secs(3),
            )
        },
    );
    let sent = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|i| if let Ingest::Event(e) = i { Some(e) } else { None })
        .collect();
    let happened = happened.lock().unwrap().clone();
    (happened, sent)
}

/// The submit's terminal: a NOT SENT rejection naming the death, and nothing after it.
fn assert_refused_as_dead(sent: &[Event]) {
    let [Event::OrderSubmitted(_), Event::OrderRejected(r)] = sent else {
        panic!("Submitted, then the terminal: {sent:?}")
    };
    let dead = RefusalIbkrOrder::StreamDead { words: "connection reset by peer".into() };
    assert_eq!(
        r.error.map(vike_errors::NestedError::written),
        dead.checked_error(),
        "NOT sent: {r:?}"
    );
}

/// **The death a submit's own wait folds stops it** (2026-11-28, found by the flake sweep). The loop asks whether the stream
/// is dead, then waits for the learning, and that wait folds what the venue queued: a death among it was folded and
/// the order written anyway, into a stream the loop had just found dead. A connection that never learns (the cpapi
/// backend's) drains its whole queue in every submit's wait.
#[test]
fn a_submit_whose_wait_folds_a_queued_death_is_refused_not_written() {
    use crate::transport::ScriptedInbound;
    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    let (happened, sent) = a_submit_ahead_of_a_queued_death(fake, Taught::default());
    assert_eq!(happened, ["death folded"], "never written into the stream it found dead");
    assert_refused_as_dead(&sent);
}

/// The socket's half: a connection learning the venue holds a submit while it waits for the executions replay (here
/// held for the host's handover), and the death that wait folds stops the submit the same way.
#[test]
fn a_submit_whose_wait_for_the_executions_replay_folds_a_queued_death_is_refused_not_written() {
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    let (happened, sent) = a_submit_ahead_of_a_queued_death(fake, Taught::gated());
    assert_eq!(happened, ["death folded"], "never written into the stream it found dead");
    assert_refused_as_dead(&sent);
}
