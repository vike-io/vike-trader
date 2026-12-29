//! The actor's two declared lanes for a batch-first venue (X1b): `with_bulk_submit` queues ONE `SubmitBatch`
//! (all-or-nothing under a HALT), `with_adopt_queued` queues one `Adopt` per restored order on the cancel lane after
//! the caller-thread hook; an undeclared actor keeps the trait's fan-out and queues no adopt. Also `serving_since`,
//! and `run_loop` handing a too-old order to `VenueRest::submit_refused`, through every shared wrapper.

use super::*;
use crate::execution_drive::drain_ready;
use crate::transport::VenueApiError;
use std::sync::Mutex;
use std::sync::mpsc;
use vike_execution::event_channel;
use vike_order_sessions::test_support::{key, table};

type Lane = tokio::sync::mpsc::Receiver<vike_execution::Ingest>;

/// What the command loop saw, in arrival order.
#[derive(Debug, PartialEq)]
enum Seen {
    Submit(OrderIdKey, i64),
    Batch(Vec<(OrderIdKey, i64)>),
    Cancel(OrderIdKey),
    Adopt(OrderIdKey, Option<vike_model::OrderVenueId>),
}

/// An actor whose command loop records every command it receives.
fn recording(name: &str) -> (ExecutionClientActor, mpsc::Receiver<Seen>, Lane) {
    let (events, lane) = event_channel(32);
    let (seen_tx, seen) = mpsc::channel();
    let actor = ExecutionClientActor::spawn(name, events, move |rx| {
        while let Ok(cmd) = rx.recv() {
            let seen = match cmd {
                ExecutionClientActorCommand::Submit(r, ..) => {
                    Seen::Submit(r.order_client_id, r.timestamp)
                }
                ExecutionClientActorCommand::SubmitBatch(rs, ..) => {
                    Seen::Batch(rs.into_iter().map(|r| (r.order_client_id, r.timestamp)).collect())
                }
                ExecutionClientActorCommand::Cancel { key, .. } => Seen::Cancel(key.key),
                ExecutionClientActorCommand::Adopt(o, _) => {
                    Seen::Adopt(o.order_client_id, o.venue_order_id)
                }
                ExecutionClientActorCommand::Shutdown => break,
                ExecutionClientActorCommand::CancelBatch { .. }
                | ExecutionClientActorCommand::Modify { .. } => continue,
            };
            seen_tx.send(seen).unwrap();
        }
    });
    (actor, seen, lane)
}

fn order(order_client_id: &str, ts: i64) -> OrderRequest {
    OrderRequest {
        timestamp: ts,
        ..crate::execution_drive::limit(
            vike_model::Venue::Sim,
            order_client_id,
            "BTC",
            0.01,
            50_000.0,
        )
    }
}

fn reducing(order_client_id: &str, ts: i64) -> OrderRequest {
    OrderRequest { reduce_only: true, ..order(order_client_id, ts) }
}

/// Everything the loop saw once `detach` joined it.
fn seen_after_detach(mut actor: ExecutionClientActor, seen: &mpsc::Receiver<Seen>) -> Vec<Seen> {
    actor.detach();
    seen.try_iter().collect()
}

#[test]
fn a_declared_batch_is_one_command_and_each_order_passes_the_hook() {
    let (actor, seen, mut lane) = recording("bulk-declared");
    let mut actor = actor
        .with_bulk_submit()
        .with_before_submit(Arc::new(|r: &mut OrderRequest| r.timestamp += 100));
    actor.submit_batch(&[order("a", 1), order("b", 2)], &table()).unwrap();
    actor.submit_batch(&[], &table()).unwrap();
    assert_eq!(
        seen_after_detach(actor, &seen),
        [Seen::Batch(vec![(key("a"), 101), (key("b"), 102)])],
        "one command, the empty batch none"
    );
    assert!(drain_ready(|| lane.try_recv().ok()).is_empty(), "nothing is said for it here");
}

#[test]
fn an_undeclared_batch_fans_out_into_single_submits() {
    let (actor, seen, _lane) = recording("bulk-undeclared");
    let mut actor = actor;
    actor.submit_batch(&[order("a", 1), order("b", 2)], &table()).unwrap();
    assert_eq!(
        seen_after_detach(actor, &seen),
        [Seen::Submit(key("a"), 1), Seen::Submit(key("b"), 2)]
    );
}

/// The HALT boundary judges a declared batch as a unit: one opening leg refuses every order (terminally, the batch's
/// first `ts`) and nothing is queued; a batch of closes goes, each said in the shared admit line.
#[test]
fn under_a_halt_a_declared_batch_goes_whole_or_not_at_all() {
    let halt = tempfile::NamedTempFile::new().expect("a HALT sentinel that exists");
    let (actor, seen, mut lane) = recording("bulk-halt");
    let mut actor = actor.with_bulk_submit().with_halt_path(halt.path().to_path_buf());

    actor.submit_batch(&[reducing("exit", 7), order("open", 8)], &table()).unwrap();
    let refused = drain_ready(|| lane.try_recv().ok());
    // every field of each refusal but its words, which its `error` renders (the HALT's own words, `HALT_REJECT_REASON`)
    let said: Vec<_> = refused
        .iter()
        .map(|event| match event {
            Event::OrderRejected(r) => (
                r.order_client_id,
                r.error.map(vike_errors::NestedError::written),
                r.timestamp,
                r.cause,
            ),
            other => panic!("only terminal rejects, got {other:?}"),
        })
        .collect();
    let halted = Some(vike_model::RefusalOrderDenial::HaltFile.error_code());
    assert_eq!(said, [(key("exit"), halted, 7, None), (key("open"), halted, 7, None)]);

    let (sent, log) = vike_log::capture::captured(|| {
        actor.submit_batch(&[reducing("x1", 9), reducing("x2", 9)], &table())
    });
    assert_eq!(sent, Ok(()));
    let admits = log.iter().filter(|e| e.target == "vike_bridge_core::halt").count();
    assert_eq!(admits, 2, "one admit line per order: {log:?}");
    assert_eq!(
        seen_after_detach(actor, &seen),
        [Seen::Batch(vec![(key("x1"), 9), (key("x2"), 9)])],
        "only the batch of closes reached the loop"
    );
}

#[test]
fn a_declared_batch_on_a_dead_thread_rejects_every_order() {
    let (events, mut lane) = event_channel(16);
    // The loop returns at once (a refused login); `detach` joins the thread, so its receiver is provably gone.
    let mut actor = ExecutionClientActor::spawn("bulk-dead", events, |_commands| {});
    actor.detach();
    let mut actor = actor.with_bulk_submit();
    actor.submit_batch(&[order("a", 3), order("b", 4)], &table()).unwrap();
    let rejected: Vec<_> = drain_ready(|| lane.try_recv().ok())
        .into_iter()
        .map(|event| match event {
            Event::OrderRejected(r) => {
                (r.order_client_id, r.error.map(vike_errors::NestedError::written), r.timestamp)
            }
            other => panic!("only terminal rejects, got {other:?}"),
        })
        .collect();
    let dead = RefusalBridgeCoreOrder::ExecThreadUnavailable.checked_error();
    assert!(dead.is_some(), "the refusal renders back to its words");
    assert_eq!(rejected, [(key("a"), dead, 3), (key("b"), dead, 3)]);
}

/// The hook runs first (on the caller's thread), then one `Adopt` per order rides the lane a later cancel rides.
#[test]
fn a_declared_adopt_is_queued_after_the_hook_and_ahead_of_a_later_cancel() {
    let taught = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&taught);
    let (actor, seen, _lane) = recording("adopt-declared");
    let mut actor = actor.with_adopt_queued().with_adopt_restored(Arc::new(
        move |orders: &[RestoredOrder], _: &OrderSessions| {
            sink.lock().unwrap().extend(orders.iter().map(|o| o.order_client_id));
        },
    ));
    let held =
        RestoredOrder { venue_order_id: Some("42".into()), ..RestoredOrder::new(key("c1"), "BTC") };
    actor.adopt_restored(&[held, RestoredOrder::new(key("c2"), "ETH")], &table());
    assert_eq!(
        *taught.lock().unwrap(),
        [key("c1"), key("c2")],
        "the hook ran before this returned"
    );
    actor.cancel(key("c1"), &table(), OrderCancelIntent::Unspecified).unwrap();
    assert_eq!(
        seen_after_detach(actor, &seen),
        [
            Seen::Adopt(key("c1"), Some("42".into())),
            Seen::Adopt(key("c2"), None),
            Seen::Cancel(key("c1"))
        ]
    );
}

#[test]
fn an_undeclared_actor_queues_no_adopt() {
    let (actor, seen, _lane) = recording("adopt-undeclared");
    let mut actor = actor;
    actor.adopt_restored(&[RestoredOrder::new(key("c1"), "BTC")], &table());
    assert!(seen_after_detach(actor, &seen).is_empty());
}

/// The shared refusal a loop with no bulk lane answers a batch with: every order `[Submitted, Rejected]`, none sent.
#[test]
fn the_undeclared_batch_arm_refuses_every_order_terminally() {
    let (events, mut lane) = event_channel(16);
    submit_batch_undeclared(&events, &[order("a", 1), order("b", 2)]);
    let said: Vec<_> = drain_ready(|| lane.try_recv().ok())
        .into_iter()
        .map(|event| match event {
            Event::OrderSubmitted(s) => format!("submitted {}", table().display(s.order_client_id)),
            Event::OrderRejected(r) => {
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    RefusalBridgeCoreOrder::SubmitBatchUndeclared.checked_error()
                );
                assert!(
                    r.error.is_some(),
                    "SUBMIT_BATCH_UNDECLARED_REASON, rendered from its error"
                );
                format!("rejected {}", table().display(r.order_client_id))
            }
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(said, ["submitted a", "rejected a", "submitted b", "rejected b"]);
}

#[test]
fn serving_since_is_the_queued_instant_inside_serving_submit_only() {
    let queued_at = Instant::now() - Duration::from_secs(3);
    assert_eq!(serving_since(), None);
    assert_eq!(serving_submit(queued_at, serving_since), Some(queued_at));
    assert_eq!(serving_since(), None);
}

/// A `VenueRest` that answers a too-old order its own way, and records each order it refused or sent.
#[derive(Default)]
struct OwnRefusal {
    refused: Mutex<Vec<OrderIdKey>>,
    submitted: Mutex<Vec<OrderIdKey>>,
}

impl VenueRest for OwnRefusal {
    fn submit_order(&self, request: &OrderRequest, _: &OrderSessions) -> Vec<Event> {
        self.submitted.lock().unwrap().push(request.order_client_id);
        Vec::new()
    }
    fn cancel_order_typed(
        &self,
        _: OrderIdKey,
        _: &OrderSessions,
    ) -> Result<OrderCancelAck, crate::refusals::VenueFailure> {
        Ok(OrderCancelAck::Canceled)
    }
    fn submit_refused(
        &self,
        request: &OrderRequest,
        why: crate::refusals::RefusalBridgeCoreOrder,
    ) -> Vec<Event> {
        self.refused.lock().unwrap().push(request.order_client_id);
        crate::rest::refused(request, why)
    }
}

/// **Every shared `VenueRest` wrapper forwards the refusal door to its inner client** (N5″-5.0a): the dispatch
/// ledger, the submit fence and the per-symbol router, so an inner override (alpaca's) is never shadowed by the
/// trait's default.
#[test]
fn the_shared_wrappers_forward_the_refusal_door() {
    fn ask(rest: &impl VenueRest) {
        let too_old =
            crate::refusals::RefusalBridgeCoreOrder::TooOldToSend { waited_s: 21.0, max_s: 20 };
        rest.submit_refused(&order("t", 1), too_old);
    }
    let said = vec![key("t")];

    let dispatch = crate::confirm::VenueRestDispatch {
        rest: OwnRefusal::default(),
        ledger: Arc::new(crate::confirm::DispatchLedger::default()),
    };
    ask(&dispatch);
    assert_eq!(*dispatch.rest.refused.lock().unwrap(), said, "dispatch");

    let (events, _lane) = event_channel(4);
    let (inner, fence) = (OwnRefusal::default(), submit_fence::SubmitFence::new(events));
    ask(&submit_fence::VenueRestOrderSubmitFence::new(&inner, &fence));
    assert_eq!(*inner.refused.lock().unwrap(), said, "fence");

    let router = crate::per_symbol::VenueRestPerSymbol::new(
        "BTC",
        OwnRefusal::default(),
        Box::new(|_: &str| {
            Err(crate::refusals::VenueFailure::from(VenueApiError {
                code: 0,
                msg: "no other symbol".to_string(),
                http_status: None,
            }))
        }),
        Arc::default(),
        |_: &OrderRequest, _: &str| {},
    );
    ask(&router);
    assert_eq!(router.with_mounted(|m| m.refused.lock().unwrap().clone()), said, "router");
}

/// **A too-old order is refused through `submit_refused`, never `submit_order`, and its refusal names its key**
/// (N5″-5.0a): the emitter split of a refusal, each half naming the order's key; a young order behind it is sent.
#[test]
fn run_loop_hands_a_too_old_order_to_submit_refused_and_never_to_submit_order() {
    let (events, mut lane) = event_channel(16);
    let rest = OwnRefusal::default();
    let (tx, rx) = channel();
    let old = Instant::now() - MAX_SUBMIT_WAIT - Duration::from_secs(1);
    tx.send(ExecutionClientActorCommand::Submit(Box::new(order("old", 1)), old, table())).unwrap();
    tx.send(ExecutionClientActorCommand::Submit(
        Box::new(order("young", 2)),
        Instant::now(),
        table(),
    ))
    .unwrap();
    tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    run_loop(&rest, &events, &rx, Vec::<Event>::new, Duration::from_secs(3600));
    assert_eq!(*rest.refused.lock().unwrap(), [key("old")]);
    assert_eq!(*rest.submitted.lock().unwrap(), [key("young")]);
    let said: Vec<_> = drain_ready(|| lane.try_recv().ok())
        .into_iter()
        .map(|event| match event {
            Event::OrderSubmitted(s) => ("submitted", s.order_client_id),
            Event::OrderRejected(r) => ("rejected", r.order_client_id),
            other => panic!("only the refusal's split, got {other:?}"),
        })
        .collect();
    assert_eq!(
        said,
        [("submitted", key("old")), ("rejected", key("old"))],
        "the emitter split of a refusal, each naming the key"
    );
}
