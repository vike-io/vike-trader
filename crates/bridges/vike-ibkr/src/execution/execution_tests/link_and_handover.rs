//! The server link gating a submit, and the executions replay waiting for the host's handover.

use super::*;

// ---- W14f ----------------------------------------------------------------------------------------------

/// The waits before the retries of a failed learning, shortened.
const RETRY_50: &[Duration] = &[Duration::from_millis(50), Duration::from_millis(50)];
const RETRY_30: &[Duration] = &[Duration::from_millis(30), Duration::from_millis(30)];

/// The link transitions (`true` = up) and the symbols of the fills in what `rx` holds now.
fn link_and_fills(
    rx: &mut tokio::sync::mpsc::Receiver<vike_execution::Ingest>,
) -> (Vec<bool>, Vec<String>) {
    use vike_execution::Ingest;
    let (mut links, mut symbols) = (Vec::new(), Vec::new());
    while let Ok(i) = rx.try_recv() {
        match i {
            Ingest::TradeLink(u) => links.push(u.up),
            Ingest::Event(Event::Fill(f)) => symbols.push(f.symbol.to_string()),
            _ => {}
        }
    }
    (links, symbols)
}

/// [`link_and_fills`] of everything the loop sent, read once the link is announced up (or 5 s passed), then the loop
/// stopped: the announcement is what a learning test waits for, never a sleep a loaded box can outlast.
fn link_and_fills_once_up(
    rx: &mut tokio::sync::mpsc::Receiver<vike_execution::Ingest>,
    command_tx: &std::sync::mpsc::Sender<ExecutionClientActorCommand>,
    worker: std::thread::JoinHandle<()>,
) -> (Vec<bool>, Vec<String>) {
    let (mut links, mut symbols) = (Vec::new(), Vec::new());
    let mut gather = |rx: &mut tokio::sync::mpsc::Receiver<vike_execution::Ingest>| {
        let (l, s) = link_and_fills(rx);
        links.extend(l);
        symbols.extend(s);
        links.contains(&true)
    };
    wait_until(Duration::from_secs(5), || gather(&mut *rx));
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();
    gather(&mut *rx);
    (links, symbols)
}

/// **Inside the 1100 window an order went to a gateway with no link**: `submit_refusal` looked only at a dead stream, the
/// watchdog waits `LOST_AFTER`, and a gateway that sent the order at the 1102 left the venue holding what the ladder had
/// called dead. Refused while the gateway says so, and let through once it says otherwise.
#[test]
fn a_gateway_with_no_server_link_refuses_a_submit_until_the_link_is_back() {
    let (events, _lane) = vike_execution::event_channel(8);
    let mut ids = OrderVenueIdAllocator::default();
    ids.on_next_valid_id(101);
    ids.set_accounts_ready(true);
    let mut m = EventMapper::new(ids);
    let mut t = IbkrTransportFake::new();
    assert_eq!(submit_refusal(&mut m, &mut t, &events), None, "a healthy gateway takes it");

    t.set_server_link_broken(true);
    let refused = submit_refusal(&mut m, &mut t, &events).expect("refused").to_string();
    assert!(refused.contains("no link") && refused.contains("NOT sent"), "{refused}");
    assert!(!refused.contains('\n') && !refused.contains("  "), "one plain line: {refused:?}");

    t.set_server_link_broken(false);
    assert_eq!(submit_refusal(&mut m, &mut t, &events), None);
}

/// **Finding 4.** The refusal text of a submit placed while the venue's open orders are unknown is ONE plain line:
/// it once carried literal newlines and runs of spaces (a mangled line continuation) and told the user to retry
/// "once the connection reports itself up", which can never happen after a failed learning. It now says what
/// failed and the action, and these assertions are what keeps a continuation from sneaking back in.
#[test]
fn the_unlearned_refusal_is_one_plain_line() {
    assert!(!UNLEARNED_REASON.contains('\n'), "no newline: {UNLEARNED_REASON:?}");
    assert!(!UNLEARNED_REASON.contains('\r'));
    assert!(!UNLEARNED_REASON.contains('\\'), "no backslash at all: {UNLEARNED_REASON:?}");
    assert!(!UNLEARNED_REASON.contains("  "), "no run of spaces: {UNLEARNED_REASON:?}");
    assert!(UNLEARNED_REASON.trim() == UNLEARNED_REASON);
    assert!(UNLEARNED_REASON.contains("NOT sent"), "says nothing was sent");
    assert!(UNLEARNED_REASON.contains("FAILED"), "says what can have failed");
    assert!(
        UNLEARNED_REASON.contains("restart the gatewayhub"),
        "and the action that is left once it failed: {UNLEARNED_REASON:?}"
    );
}

/// **Finding 1, the bridge half.** The learning's executions replay is NOT asked for until the host has handed the
/// client over (its first `adopt_restored`, even an empty one): the fills the replay brings of orders the host
/// knew must carry the symbols it teaches, and a replay that ran ahead of them was dropped by the engine for good.
#[test]
fn the_executions_replay_waits_for_the_hosts_handover_and_then_carries_the_taught_symbol() {
    crate::testing::hold_operator_rows();
    use crate::transport::{FAKE_CLIENT_ID, ScriptedInbound};
    use std::sync::mpsc::channel;
    use vike_execution::event_channel;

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
                client_id: FAKE_CLIENT_ID,
            },
            ScriptedInbound::Commission { exec_id: "e1".into(), commission: 1.0 },
        ]
    });
    let exec_requests = fake.execution_requests();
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
    // The open orders are in and the loop is parked on the replay: it has said so, and asked for nothing.
    assert!(
        wait_until(Duration::from_secs(5), || taught.is_awaiting() && fake.undelivered() == 0),
        "the loop waits for the host"
    );
    assert_eq!(*exec_requests.lock().unwrap(), 0, "the replay is held back until the handover");
    assert!(link_and_fills(&mut rx).0.is_empty(), "and the link is not announced up");

    // The handover: the replay runs, and its fill carries the symbol the host taught.
    taught.teach(&[RestoredOrder::new(key("order-client-id-rested"), "EURUSD")], &table());
    assert!(wait_until(Duration::from_secs(5), || *exec_requests.lock().unwrap() == 1));
    let (links, symbols) = link_and_fills_once_up(&mut rx, &command_tx, worker);
    assert_eq!(symbols, ["EURUSD"]);
    assert_eq!(links, [true], "learned, announced once, after the replay");
}

/// A handover with nothing to teach (an empty `adopt_restored`, a first start) lets the replay through at once.
#[test]
fn an_empty_handover_lets_the_replay_through() {
    use std::sync::mpsc::channel;
    use vike_execution::event_channel;

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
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
    assert!(wait_until(Duration::from_secs(5), || taught.is_awaiting()));
    taught.teach(&[], &table());
    assert!(wait_until(Duration::from_secs(5), || !taught.is_awaiting()));
    std::thread::sleep(Duration::from_millis(200));
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();
    assert_eq!(link_and_fills(&mut rx).0, [true]);
}

/// The fail-safe: a host that never hands the client over does not hold the learning for ever. The replay goes
/// ahead after the (shortened) bound, untaught.
#[test]
fn a_host_that_never_comes_does_not_hold_the_replay_for_ever() {
    use std::sync::mpsc::channel;
    use vike_execution::event_channel;

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    let exec_requests = fake.execution_requests();
    let (command_tx, command_rx) = channel();
    let transport = Box::new(fake.clone());
    let times = LoopTimes {
        learn_deadline: Duration::from_secs(30),
        learn_wait: Duration::from_millis(100),
        teach_wait: Duration::from_millis(300),
        retry: &[],
        ..LoopTimes::PRODUCTION
    };
    let taught = Taught::gated();
    let worker = std::thread::spawn(move || {
        run_loop_with(&command_rx, events, transport, taught, times, unstepped());
    });
    assert!(
        wait_until(Duration::from_secs(5), || *exec_requests.lock().unwrap() == 1),
        "the bound let the replay through"
    );
    std::thread::sleep(Duration::from_millis(200));
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();
    assert_eq!(link_and_fills(&mut rx).0, [true]);
}

/// The fail-safe COSTS the fills of the orders the host would have taught: the replay that goes ahead after the
/// bound finds no symbol for them, and an order nobody taught is not recovered (it is dropped in the bridge, whatever
/// IB echoes), so a handover that comes too late loses the fill to the reconcile, not just its label.
#[test]
fn a_replay_that_goes_ahead_without_its_host_drops_the_executions_of_orders_nobody_taught() {
    use crate::transport::{FAKE_CLIENT_ID, ScriptedInbound};
    use std::sync::mpsc::channel;
    use vike_execution::event_channel;

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_request_executions(|| {
        vec![
            ScriptedInbound::ExecutionOf {
                order_id: 900,
                order_ref: "order-client-id-old".into(),
                exec_id: "e1".into(),
                symbol: "AAPL.SMART.USD".into(),
                shares: 4.0,
                price: 190.0,
                client_id: FAKE_CLIENT_ID,
            },
            ScriptedInbound::Commission { exec_id: "e1".into(), commission: 1.0 },
        ]
    });
    let exec_requests = fake.execution_requests();
    let (command_tx, command_rx) = channel();
    let transport = Box::new(fake.clone());
    let times = LoopTimes {
        learn_deadline: Duration::from_secs(30),
        learn_wait: Duration::from_millis(100),
        teach_wait: Duration::from_millis(300),
        retry: &[],
        ..LoopTimes::PRODUCTION
    };
    let taught = Taught::gated();
    let worker = std::thread::spawn(move || {
        run_loop_with(&command_rx, events, transport, taught, times, unstepped());
    });
    assert!(
        wait_until(Duration::from_secs(5), || *exec_requests.lock().unwrap() == 1),
        "the bound let the replay through"
    );
    let (links, fills) = link_and_fills_once_up(&mut rx, &command_tx, worker);
    assert_eq!(links, [true], "the learning still ends, the link is announced");
    assert!(fills.is_empty(), "and the untaught order's fill is not emitted: {fills:?}");
}

/// **Finding 2, recovery.** A learning that fails is tried again (the first request errors, the second completes):
/// the connection learns, announces the link up once, and asked for the open orders twice.
#[test]
fn a_failed_learning_is_tried_again_and_the_retry_can_succeed() {
    use crate::transport::SnapshotMode;
    use std::sync::mpsc::channel;
    use vike_execution::event_channel;

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_ends(&[SnapshotMode::Failed, SnapshotMode::Complete]);
    let open_requests = fake.open_order_requests();
    let (command_tx, command_rx) = channel();
    let transport = Box::new(fake.clone());
    let times = LoopTimes {
        learn_deadline: Duration::from_secs(30),
        learn_wait: Duration::from_millis(100),
        teach_wait: TEACH_WAIT,
        retry: RETRY_50,
        ..LoopTimes::PRODUCTION
    };
    let taught = Taught::default();
    let worker = std::thread::spawn(move || {
        run_loop_with(&command_rx, events, transport, taught, times, unstepped());
    });
    assert!(
        wait_until(Duration::from_secs(5), || *open_requests.lock().unwrap() == 2),
        "asked again after the failure"
    );
    let (links, _) = link_and_fills_once_up(&mut rx, &command_tx, worker);
    assert_eq!(*open_requests.lock().unwrap(), 2, "and no third time: the retry learned");
    assert_eq!(links, [true], "announced up once, by the retry");
}

/// **Finding 2, bounded.** A learning that keeps failing is tried three times in all and then given up: the link
/// is never announced up and nothing asks again.
#[test]
fn a_learning_that_keeps_failing_is_given_up_after_its_attempts() {
    use crate::transport::SnapshotMode;
    use std::sync::mpsc::channel;
    use vike_execution::event_channel;

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.open_orders_end(SnapshotMode::Failed);
    let open_requests = fake.open_order_requests();
    let (command_tx, command_rx) = channel();
    let transport = Box::new(fake.clone());
    let times = LoopTimes {
        learn_deadline: Duration::from_secs(30),
        learn_wait: Duration::from_millis(100),
        teach_wait: TEACH_WAIT,
        retry: RETRY_30,
        ..LoopTimes::PRODUCTION
    };
    let taught = Taught::default();
    let worker = std::thread::spawn(move || {
        run_loop_with(&command_rx, events, transport, taught, times, unstepped());
    });
    assert!(wait_until(Duration::from_secs(5), || *open_requests.lock().unwrap() == 3));
    std::thread::sleep(Duration::from_millis(400));
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();
    assert_eq!(*open_requests.lock().unwrap(), 3, "three attempts, then it stops asking");
    assert!(link_and_fills(&mut rx).0.is_empty(), "never announced up");
}
