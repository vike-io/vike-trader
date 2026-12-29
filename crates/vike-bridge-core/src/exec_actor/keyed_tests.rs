//! The actor's doors name orders by KEY (plan D's N5″-5): a key the table did not give is refused at the door and
//! nothing is queued; a key it gave rides in its command with the table, and the venue's hooks are handed both.
//! Every answer the loop and the dead thread make names its order by key.

use super::*;
use crate::execution_drive::drain_ready;
use crate::refusals::VenueFailure;
use std::sync::Mutex;
use std::sync::mpsc;
use vike_execution::{ORDER_KEY_NOT_IN_TABLE, event_channel};
use vike_model::events::{CancelCause, OrderAccepted, OrderCanceled, OrderSubmitted};
use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdSuffix};
use vike_order_sessions::test_support::{key, table};

type Lane = tokio::sync::mpsc::Receiver<vike_execution::Ingest>;

/// A key no table here gave: a foreign id's number far past any one numbered, so it renders empty.
fn stranger() -> OrderIdKey {
    OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key carries no suffix")
}

fn order(order_client_id: &str) -> OrderRequest {
    crate::execution_drive::limit(
        vike_model::Venue::Sim,
        order_client_id,
        "BTCUSDT",
        0.01,
        50_000.0,
    )
}

fn canceled(order_client_id: &str) -> Event {
    Event::OrderCanceled(OrderCanceled {
        order_client_id: key(order_client_id),
        timestamp: 0,
        error: None,
        cause: CancelCause::Venue,
        filled_qty: None,
    })
}

/// Each sent event as `Kind:order_client_id`, the key rendered in the process's test table.
fn tag(event: Event) -> String {
    let kind = match &event {
        Event::OrderSubmitted(_) => "Submitted",
        Event::OrderAccepted(_) => "Accepted",
        Event::OrderRejected(_) => "Rejected",
        Event::OrderCanceled(_) => "Canceled",
        Event::OrderCancelRejected(_) => "CancelRejected",
        Event::OrderModifyRejected(_) => "ModifyRejected",
        _ => "other",
    };
    let id = event.order_client_id().map(|&id| table().render(id).to_string()).unwrap_or_default();
    format!("{kind}:{id}")
}

/// An actor whose command loop hands every command to the returned receiver.
fn actor() -> (ExecutionClientActor, mpsc::Receiver<ExecutionClientActorCommand>, Lane) {
    let (events, lane) = event_channel(16);
    let (tx, queued) = mpsc::channel();
    let actor = ExecutionClientActor::spawn("keyed-test", events, move |rx| {
        while let Ok(cmd) = rx.recv() {
            if matches!(cmd, ExecutionClientActorCommand::Shutdown) {
                break;
            }
            // the test may have dropped its receiver already
            let _ = tx.send(cmd);
        }
    });
    (actor, queued, lane)
}

fn next(queued: &mpsc::Receiver<ExecutionClientActorCommand>) -> ExecutionClientActorCommand {
    queued.recv_timeout(Duration::from_secs(5)).expect("the command reached the loop")
}

#[test]
fn a_key_the_table_did_not_give_is_refused_at_every_door_and_nothing_is_queued() {
    let table = table();
    let good = key("c1");
    let x = stranger();
    let (mut actor, queued, mut lane) = actor();
    let refused = Err(ORDER_KEY_NOT_IN_TABLE);
    let unspecified = OrderCancelIntent::Unspecified;
    let elsewhere = OrderRequest { order_client_id: x, ..order("x") };
    assert_eq!(actor.submit(&elsewhere, &table), refused);
    assert_eq!(
        actor.submit_batch(&[order("c1"), elsewhere.clone()], &table),
        refused,
        "a batch is all or nothing"
    );
    assert_eq!(actor.cancel(x, &table, unspecified), refused);
    assert_eq!(actor.cancel_batch(&[good, x], &table, unspecified), refused);
    assert_eq!(actor.modify(&elsewhere, &table, Some(2.0), None), refused);
    assert_eq!(actor.modify_trigger(&elsewhere, &table, None, None, 1.0), refused);
    assert_eq!(actor.confirm(x, &table), refused);
    assert_eq!(actor.wire_id_for(x, &table), None);
    actor.detach();
    assert!(queued.try_recv().is_err(), "nothing reached the loop");
    assert!(
        drain_ready(|| lane.try_recv().ok()).is_empty(),
        "the caller publishes the refusal; the actor says nothing"
    );
}

#[test]
fn a_good_key_rides_in_its_command_and_the_hooks_are_handed_it() {
    let table = table();
    let (k1, k2) = (key("c1"), key("c2"));
    let seen: Arc<Mutex<Vec<OrderIdKey>>> = Arc::default();
    let adopted: Arc<Mutex<Vec<Vec<OrderIdKey>>>> = Arc::default();
    let (seen_sink, adopted_sink) = (Arc::clone(&seen), Arc::clone(&adopted));
    let (actor, queued, _lane) = actor();
    let mut actor = actor
        .with_before_submit(Arc::new(move |r: &mut OrderRequest| {
            seen_sink.lock().unwrap().push(r.order_client_id);
            r.timestamp = 42;
        }))
        .with_wire_id_for(Arc::new(|key: OrderIdKey, sessions: &OrderSessions| {
            Some(sessions.parse(&format!("wire-{}", sessions.render(key))))
        }))
        .with_adopt_restored(Arc::new(move |orders: &[RestoredOrder], _: &OrderSessions| {
            adopted_sink.lock().unwrap().push(orders.iter().map(|o| o.order_client_id).collect());
        }));

    actor.submit(&order("c1"), &table).unwrap();
    actor.cancel(k1, &table, OrderCancelIntent::Unspecified).unwrap();
    actor.modify(&order("c1"), &table, Some(2.0), None).unwrap();
    actor.adopt_restored(&[RestoredOrder::new(k2, "BTCUSDT")], &table);

    assert!(matches!(
        next(&queued),
        ExecutionClientActorCommand::Submit(r, _, sessions)
            if r.order_client_id == k1 && r.timestamp == 42 && Arc::ptr_eq(&sessions, &table)
    ));
    assert!(matches!(
        next(&queued),
        ExecutionClientActorCommand::Cancel { key: k, .. } if k.key == k1 && Arc::ptr_eq(&k.sessions, &table)
    ));
    assert!(matches!(
        next(&queued),
        ExecutionClientActorCommand::Modify { order, sessions, .. }
            if order.order_client_id == k1 && Arc::ptr_eq(&sessions, &table)
    ));
    assert_eq!(*seen.lock().unwrap(), [k1], "the venue's step ran before the queue");
    assert_eq!(actor.wire_id_for(k1, &table), Some(key("wire-c1")));
    assert_eq!(*adopted.lock().unwrap(), [vec![k2]]);
    actor.detach();
}

#[test]
fn a_dead_thread_answers_every_command_by_its_order_key() {
    let table = table();
    let (events, mut lane) = event_channel(16);
    // The loop returns at once (a refused login); `detach` joins it, so its receiver is provably gone.
    let mut actor = ExecutionClientActor::spawn("keyed-dead", events, |_commands| {});
    actor.detach();
    actor.submit(&order("c1"), &table).unwrap();
    actor.cancel(key("c2"), &table, OrderCancelIntent::Unspecified).unwrap();
    actor.modify(&order("c1"), &table, Some(2.0), None).unwrap();
    actor.submit_batch(&[order("t1")], &table).unwrap();
    let said: Vec<_> = drain_ready(|| lane.try_recv().ok()).into_iter().map(tag).collect();
    assert_eq!(said, ["Rejected:c1", "CancelRejected:c2", "ModifyRejected:c1", "Rejected:t1"]);
}

#[test]
fn a_thread_that_died_sending_answers_what_it_was_sending() {
    let (events, _lane) = event_channel(8);
    let said = Mutex::new(Vec::new());
    let died = std::panic::catch_unwind(|| {
        sending::<()>(Sending::Cancels(vec![key("c1")]), || panic!("boom"))
    });
    assert!(died.is_err());
    exec_thread_died(&events, true, "keyed-test", &|event| said.lock().unwrap().push(tag(event)));
    let died =
        std::panic::catch_unwind(|| sending::<()>(Sending::Modify(key("c2")), || panic!("boom")));
    assert!(died.is_err());
    exec_thread_died(&events, true, "keyed-test", &|event| said.lock().unwrap().push(tag(event)));
    assert_eq!(*said.lock().unwrap(), ["CancelRejected:c1", "ModifyRejected:c2"]);
}

/// A venue that accepts every order and cancels every cancel.
struct Echo;

impl VenueRest for Echo {
    fn submit_order(&self, request: &OrderRequest, _: &OrderSessions) -> Vec<Event> {
        let order_client_id = request.order_client_id;
        vec![
            Event::OrderSubmitted(OrderSubmitted { order_client_id, timestamp: 0 }),
            Event::OrderAccepted(OrderAccepted {
                order_client_id,
                venue_order_id: Some("v-1".to_string().into()),
                timestamp: 0,
            }),
        ]
    }
    fn cancel_order_typed(
        &self,
        _: OrderIdKey,
        _: &OrderSessions,
    ) -> Result<OrderCancelAck, VenueFailure> {
        Ok(OrderCancelAck::Canceled)
    }
}

#[test]
fn the_loop_answers_every_command_by_its_key_and_sends_its_replay() {
    let table = table();
    let k1 = key("k1");
    let (sender, mut ingest) = event_channel(64);
    let (tx, rx) = channel();
    tx.send(ExecutionClientActorCommand::Submit(
        Box::new(order("k1")),
        Instant::now(),
        Arc::clone(&table),
    ))
    .unwrap();
    tx.send(ExecutionClientActorCommand::Submit(
        Box::new(order("t1")),
        Instant::now(),
        Arc::clone(&table),
    ))
    .unwrap();
    tx.send(ExecutionClientActorCommand::Cancel {
        intent: OrderCancelIntent::Unspecified,
        key: OrderKeyed { key: k1, sessions: Arc::clone(&table) },
    })
    .unwrap();
    // The sentinel's replay, its keys read here: the loop runs on a thread whose own test table is another.
    let rows = vec![canceled("k2"), canceled("t2")];
    let looped = thread::spawn(move || {
        run_loop(&Echo, &sender, &rx, move || rows.clone(), Duration::from_millis(60))
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut said: Vec<String> = Vec::new();
    while !said.iter().any(|t| t == "Canceled:t2") {
        assert!(Instant::now() < deadline, "the replay never came: {said:?}");
        said.extend(drain_ready(|| ingest.try_recv().ok()).into_iter().map(tag));
        thread::sleep(Duration::from_millis(2));
    }
    tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    looped.join().unwrap();
    assert_eq!(
        said[..5],
        ["Submitted:k1", "Accepted:k1", "Submitted:t1", "Accepted:t1", "Canceled:k1"],
        "each command answered by its order's key"
    );
    assert!(said.iter().any(|t| t == "Canceled:k2"), "{said:?}");
}

#[test]
fn the_undeclared_batch_refusals_name_each_order() {
    let (events, mut lane) = event_channel(16);
    submit_batch_undeclared(&events, &[order("c1"), order("c2")]);
    cancel_batch_undeclared(&events, &[key("c1"), key("c2")]);
    let said: Vec<_> = drain_ready(|| lane.try_recv().ok()).into_iter().map(tag).collect();
    for want in ["Rejected:c1", "Rejected:c2", "CancelRejected:c1", "CancelRejected:c2"] {
        assert!(said.iter().any(|t| t == want), "{want}: {said:?}");
    }
}
