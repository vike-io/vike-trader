//! The bulk-cancel seam: what a venue command loop actually RECEIVES when the core cancels many
//! orders at once.
//!
//! BOTH sides of the opt-in lane: a venue that DECLARED it (`with_bulk_cancel`) sees exactly one
//! `ExecutionClientActorCommand::CancelBatch`, and a venue that did not sees `n` per-id `Cancel`s, in order, each
//! carrying the intent.
//!
//! No network and no venue: the loop under test records commands and returns on Shutdown, which is
//! the only thing being asserted about — what crosses the channel.

use std::assert_matches;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use vike_bridge_core::exec_actor::{
    ExecutionClientActor, ExecutionClientActorCommand, cancel_batch_undeclared,
};
use vike_execution::{EventSender, ExecutionClient, Ingest, event_channel};
use vike_model::OrderCancelIntent;
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::test_support::{keys, table};

/// The cancel-shaped commands a venue loop saw, in arrival order.
#[derive(Debug, PartialEq)]
enum Seen {
    Cancel(OrderIdKey, OrderCancelIntent),
    Batch(Vec<OrderIdKey>, OrderCancelIntent),
}

type Log = Arc<Mutex<Vec<Seen>>>;

/// `actor`'s batch cancel of `names` (the test table's keys) with `intent`.
fn cancel_batch(actor: &mut ExecutionClientActor, names: &[&str], intent: OrderCancelIntent) {
    actor.cancel_batch(&keys(names), &table(), intent).expect("every key is the table's");
}

/// An actor whose venue loop records the cancel commands it receives. `bulk` is the venue's own
/// declaration — the exact knob a real bridge turns in its `spawn` (Polymarket's `spawn_live` and
/// hyperliquid's `with_venue_hooks` turn it on).
fn recording_actor(events: EventSender, bulk: bool) -> (ExecutionClientActor, Log) {
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let sink = log.clone();
    let actor = ExecutionClientActor::spawn(
        "recording-venue",
        events,
        move |rx: &Receiver<ExecutionClientActorCommand>| {
            while let Ok(cmd) = rx.recv() {
                match cmd {
                    ExecutionClientActorCommand::Cancel { intent, key } => {
                        sink.lock().unwrap().push(Seen::Cancel(key.key, intent));
                    }
                    ExecutionClientActorCommand::CancelBatch { intent, keys } => {
                        sink.lock().unwrap().push(Seen::Batch(keys.keys, intent));
                    }
                    ExecutionClientActorCommand::Shutdown => break,
                    _ => {}
                }
            }
        },
    );
    (if bulk { actor.with_bulk_cancel() } else { actor }, log)
}

/// Everything currently on the ingest lane (the receiver is a tokio mpsc; `try_recv` is
/// non-blocking, and every send these tests provoke happens on the CALLING thread).
fn drain(rx: &mut tokio::sync::mpsc::Receiver<Ingest>) -> Vec<Event> {
    // A keyed send counts as its event (plan D's N5″-3).
    vike_bridge_core::execution_drive::drain_ready(|| rx.try_recv().ok())
}

/// THE POINT OF THE LANE: one batch in, ONE command out — ids and intent intact. `detach` sends
/// Shutdown and JOINS the loop, so everything queued ahead of it is recorded by the time it
/// returns.
#[test]
fn a_declared_venue_receives_the_batch_as_one_command() {
    let (events, _ingest) = event_channel(16);
    let (mut actor, log) = recording_actor(events, true);

    cancel_batch(&mut actor, &["c1", "c2", "c3"], OrderCancelIntent::RiskOff);
    actor.detach();

    assert_eq!(
        *log.lock().unwrap(),
        vec![Seen::Batch(keys(&["c1", "c2", "c3"]), OrderCancelIntent::RiskOff)],
        "a declared venue must see ONE CancelBatch carrying every id and the batch's intent"
    );
}

/// Every other venue: no declaration, so the fan-out runs — `n` singles, in the caller's order,
/// each naming why it was issued — which is what keeps the shared `CancelBatch` arm those loops
/// must compile unreachable.
#[test]
fn an_undeclared_venue_still_receives_n_individual_cancels() {
    let (events, _ingest) = event_channel(16);
    let (mut actor, log) = recording_actor(events, false);

    cancel_batch(&mut actor, &["c1", "c2", "c3"], OrderCancelIntent::Routine);
    actor.detach();

    let [c1, c2, c3] = keys(&["c1", "c2", "c3"])[..] else { unreachable!("three keys") };
    assert_eq!(
        *log.lock().unwrap(),
        vec![
            Seen::Cancel(c1, OrderCancelIntent::Routine),
            Seen::Cancel(c2, OrderCancelIntent::Routine),
            Seen::Cancel(c3, OrderCancelIntent::Routine),
        ],
        "an undeclared venue must see the pre-existing per-id fan-out, in order, with the intent"
    );
}

/// A dead venue thread must not swallow a BATCH either (the no-silent-vanish contract): one
/// undeliverable batch has to look exactly like `n` undeliverable singles downstream, which means
/// one NON-terminal advisory per id — the orders, if live, are still resting.
#[test]
fn a_batch_to_a_dead_declared_thread_is_refused_per_id() {
    let (events, mut ingest) = event_channel(16);
    // The venue loop returns at once (a refused login); `detach` joins the thread, so its receiver is provably gone.
    let mut actor =
        ExecutionClientActor::spawn("dead-venue", events, |_commands| {}).with_bulk_cancel();
    actor.detach();

    cancel_batch(&mut actor, &["c1", "c2"], OrderCancelIntent::RiskOff);

    let refused: Vec<OrderIdKey> = drain(&mut ingest)
        .into_iter()
        .map(|event| match event {
            Event::OrderCancelRejected(r) => r.order_client_id,
            other => panic!("a dead-thread batch must be NON-terminal per id, got {other:?}"),
        })
        .collect();
    assert_eq!(refused, keys(&["c1", "c2"]));
}

/// The shared fallback every undeclared loop's `CancelBatch` arm calls. It is unreachable today —
/// the declaration is the interlock — but a mis-wiring must cost a loud refusal, never `n` orders
/// vanishing with no event at all.
#[test]
fn the_undeclared_fallback_refuses_every_id_non_terminally() {
    let (events, mut ingest) = event_channel(16);

    cancel_batch_undeclared(&events, &keys(&["a", "b"]));

    let seen = drain(&mut ingest);
    assert_eq!(seen.len(), 2, "one advisory per id: {seen:?}");
    for event in &seen {
        assert_matches!(
            event,
            Event::OrderCancelRejected(_),
            "the orders are still resting, so nothing here may be terminal: {event:?}"
        );
    }
}
