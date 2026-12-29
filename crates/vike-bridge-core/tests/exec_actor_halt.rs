//! HALT file sentinel kill-switch at the `ExecutionClientActor` submit boundary. While the sentinel file
//! exists, a submit must be REFUSED with a synthesized terminal `OrderRejected` (no silent vanish —
//! the CLAUDE.md venue-adapter contract), and the order must NOT reach the venue thread. Cancels
//! must STILL pass through while halted (halt lets you reduce/exit — it must never trap a position).
//! Removing the file lets submits proceed again.
//!
//! The sentinel path is injected via `ExecutionClientActor::with_halt_path` so these tests never mutate the
//! process env; each test uses its own unique temp path so they run in parallel without
//! interfering.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use vike_bridge_core::exec_actor::ExecutionClientActor;
use vike_bridge_core::fake_venue::{fake_run, order};
use vike_execution::halt::HALT_REJECT_REASON;
use vike_execution::testing::recv_event;
use vike_execution::{ExecutionClient, Ingest, event_channel};
use vike_model::events::Event;
use vike_model::{OrderCancelIntent, OrderRequest};
use vike_order_sessions::test_support::{key, table};

/// The halt's error, which renders [`HALT_REJECT_REASON`] ("halted: HALT file present"), its one home.
fn halted() -> Option<vike_errors::ErrorCode> {
    assert_eq!(HALT_REJECT_REASON, "halted: HALT file present");
    let halt = vike_model::RefusalOrderDenial::HaltFile;
    assert_eq!(halt.to_string(), HALT_REJECT_REASON);
    halt.checked_error()
}

/// A unique, not-yet-existing sentinel path in the temp dir (pid + counter → no collision across
/// parallel tests or stale runs).
fn unique_halt_path() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("vike-halt-{}-{n}.sentinel", std::process::id()))
}

fn actor_with_halt(
    halt_file: PathBuf,
) -> (ExecutionClientActor, tokio::sync::mpsc::Receiver<Ingest>) {
    let (events, rx) = event_channel(16);
    let client =
        ExecutionClientActor::spawn("halt-test", events.clone(), move |rx| fake_run(events, rx))
            .with_halt_path(halt_file);
    (client, rx)
}

#[test]
fn submit_refused_and_terminal_rejection_synthesized_while_halted() {
    let halt_file = unique_halt_path();
    std::fs::write(&halt_file, b"").expect("touch HALT sentinel");
    let (mut client, mut rx) = actor_with_halt(halt_file.clone());

    client.submit(&order("during-halt"), &table()).unwrap();

    // The ONLY event must be the synthesized terminal rejection — the intent did not vanish, and
    // the venue thread never saw it (no OrderSubmitted marker).
    match recv_event(&mut rx) {
        Event::OrderRejected(r) => {
            // what the event says: the request's stamp, the halt's error (its words, HALT_REJECT_REASON), no cause
            assert_eq!(
                (
                    r.order_client_id,
                    r.timestamp,
                    r.error.map(vike_errors::NestedError::written),
                    r.cause
                ),
                (key("during-halt"), 5, halted(), None)
            );
        }
        other => panic!("expected synthesized OrderRejected under halt, got {other:?}"),
    }

    let _ = std::fs::remove_file(&halt_file);
}

#[test]
fn cancel_passes_through_while_halted() {
    let halt_file = unique_halt_path();
    std::fs::write(&halt_file, b"").expect("touch HALT sentinel");
    let (mut client, mut rx) = actor_with_halt(halt_file.clone());

    // Halt must never trap a position: a cancel still reaches the venue thread (OrderCanceled).
    client.cancel(key("resting-1"), &table(), OrderCancelIntent::Unspecified).unwrap();

    match recv_event(&mut rx) {
        Event::OrderCanceled(c) => assert_eq!(c.order_client_id, key("resting-1")),
        other => panic!("expected OrderCanceled to pass through halt, got {other:?}"),
    }

    let _ = std::fs::remove_file(&halt_file);
}

#[test]
fn submit_proceeds_after_halt_file_removed() {
    let halt_file = unique_halt_path();
    let (mut client, mut rx) = actor_with_halt(halt_file.clone());

    // Halted: refused.
    std::fs::write(&halt_file, b"").expect("touch HALT sentinel");
    client.submit(&order("during-halt"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderRejected(r) => assert_eq!(r.order_client_id, key("during-halt")),
        other => panic!("expected OrderRejected while halted, got {other:?}"),
    }

    // Operator clears the sentinel → the next submit proceeds to the venue thread (OrderSubmitted).
    std::fs::remove_file(&halt_file).expect("remove HALT sentinel");
    client.submit(&order("post-halt"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderSubmitted(s) => assert_eq!(s.order_client_id, key("post-halt")),
        other => panic!("expected OrderSubmitted after halt cleared, got {other:?}"),
    }
}

// ── a HALT must not trap you in a position ───────────────────────────────────────────────────
//
// A passing cancel is not enough: a cancel removes a resting ORDER; getting out of a POSITION
// means SENDING one (`OrderIntent::Flatten` mints a `reduce_only` MARKET for `|position|`).
// `vike_risk::trading_status_admits` at `vike_execution::halt::halt_file_status`, with no
// position, is the rule that admits it.

/// The exact shape `OrderIntent::Flatten` mints — `reduce_only`, MARKET, closing side — must reach
/// the venue thread with the sentinel engaged.
#[test]
fn a_reduce_only_submit_passes_through_halt_so_the_operator_can_still_get_out() {
    let halt_file = unique_halt_path();
    std::fs::write(&halt_file, b"").expect("touch HALT sentinel");
    let (mut client, mut rx) = actor_with_halt(halt_file.clone());

    let flatten = OrderRequest {
        order_client_id: key("flatten-me"),
        venue: vike_model::Venue::Sim,
        symbol: "EURUSD".into(),
        side: -1, // closing a long
        qty: 2.0,
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        timestamp: 5,
        ..Default::default()
    };
    client.submit(&flatten, &table()).unwrap();

    // The venue thread saw it (`fake_run` emits OrderSubmitted only when a command actually
    // arrives), so this is "reached the venue", not merely "was not rejected".
    match recv_event(&mut rx) {
        Event::OrderSubmitted(s) => assert_eq!(s.order_client_id, key("flatten-me")),
        other => panic!("a reduce_only exit must reach the venue under HALT, got {other:?}"),
    }

    let _ = std::fs::remove_file(&halt_file);
}

/// THE MUTATION SENTINEL for the test above, in ONE actor so the two verdicts cannot come from
/// different setups: with the same sentinel engaged, an OPENING order is still refused with a
/// synthesized terminal rejection while the reducing one goes through. A change that simply stopped
/// enforcing HALT would pass the test above and fail this.
#[test]
fn halt_still_refuses_an_opening_submit_while_admitting_the_reducing_one() {
    let halt_file = unique_halt_path();
    std::fs::write(&halt_file, b"").expect("touch HALT sentinel");
    let (mut client, mut rx) = actor_with_halt(halt_file.clone());

    // opening (side +1, no reduce_only) — refused, terminal rejection synthesized
    client.submit(&order("opening"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderRejected(r) => {
            assert_eq!(r.order_client_id, key("opening"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                halted(),
                "refused BY THE HALT, not by something else"
            );
        }
        other => panic!("an opening order must still be refused under HALT, got {other:?}"),
    }

    // reducing — admitted, same actor, same engaged sentinel
    let mut exit = order("reducing");
    exit.reduce_only = true;
    exit.side = -1;
    client.submit(&exit, &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderSubmitted(s) => assert_eq!(s.order_client_id, key("reducing")),
        other => panic!("the reducing order must reach the venue, got {other:?}"),
    }

    let _ = std::fs::remove_file(&halt_file);
}

/// ⚠ WHAT THIS BOUNDARY CANNOT DO, pinned so nobody later mistakes it for a verified check.
/// `ExecutionClientActor` holds no position book, so the HALT predicate can only read the caller-asserted
/// flag: a `reduce_only` order on a FLAT book — an OPENING order that a strategy bug mis-tagged —
/// is admitted here. `vike_risk::RiskGate` is the layer that refuses it (`is_covered_reduce`
/// verifies side and coverage against the real position), and every submit reaching this boundary
/// has already passed it. This test documents the asymmetry rather than asserting it is fine.
#[test]
fn this_boundary_trusts_the_flag_because_it_cannot_see_a_position() {
    let halt_file = unique_halt_path();
    std::fs::write(&halt_file, b"").expect("touch HALT sentinel");
    let (mut client, mut rx) = actor_with_halt(halt_file.clone());

    // Indistinguishable from a genuine exit AT THIS LAYER: same flag, same shape, no position.
    let mut mistagged = order("mistagged-open");
    mistagged.reduce_only = true;
    client.submit(&mistagged, &table()).unwrap();

    match recv_event(&mut rx) {
        Event::OrderSubmitted(s) => assert_eq!(s.order_client_id, key("mistagged-open")),
        other => panic!("the flag is all this layer has, so it is admitted here: {other:?}"),
    }

    let _ = std::fs::remove_file(&halt_file);
}

// ── a blocked modify must SAY it was blocked ─────────────────────────────────────────────────
//
// A modify can add size or chase price, `reduce_only` describes the ORIGINAL order, and the exit
// path under a halt is CANCEL — so halt refuses it. A SILENT refusal would be indistinguishable
// from a modify the venue thread dropped (no event, resting order unchanged).

/// A halted modify is REFUSED and SAYS SO, with the shared halt wording, exactly once.
///
/// The advisory is deliberately NON-terminal (`vike_model::OrderRecord`'s FSM maps `OrderModifyRejected`
/// back to MODIFIABLE): the resting order keeps its terms, so this adds an observation and changes
/// no verdict and no state.
///
/// ⚠ Mutation proof: delete the `blocking_send` from `ExecutionClientActor::modify`'s halt arm, or the whole
/// `halt_engaged()` arm, and this goes red on the timeout (`fake_run`'s `Modify` arm emits
/// nothing).
#[test]
fn a_halted_modify_is_refused_out_loud_rather_than_dropped_in_silence() {
    let halt_file = unique_halt_path();
    std::fs::write(&halt_file, b"").expect("touch HALT sentinel");
    let (mut client, mut rx) = actor_with_halt(halt_file.clone());

    client.modify(&order("resting-1"), &table(), Some(9.0), Some(101.0)).unwrap();

    match recv_event(&mut rx) {
        Event::OrderModifyRejected(m) => {
            assert_eq!(m.order_client_id, key("resting-1"));
            assert_eq!(
                m.error.map(vike_errors::NestedError::written),
                halted(),
                "the SAME error the submit refusal carries, so one recogniser matches both"
            );
            // what the advisory says; its stamp is the moment it was made (`modify_answer_time`)
            assert!(m.timestamp > 0, "stamped when made: {m:?}");
            assert_eq!(m.denial, None);
        }
        other => panic!(
            "a halted modify must be refused OUT LOUD — a silent one is indistinguishable from a \
             lost one, which is what an operator holding the kill switch must not have to guess \
             about. Got: {other:?}"
        ),
    }

    // …and the mutation sentinel in the SAME actor: with the sentinel gone the same modify reaches
    // the venue thread, so the assertion above is about the HALT and not about a broken modify.
    // `fake_run`'s `Modify` arm emits nothing, so the proof is the SUBMIT that follows it arriving
    // — the venue thread is alive and taking commands.
    std::fs::remove_file(&halt_file).expect("disengage");
    client.modify(&order("resting-1"), &table(), Some(9.0), Some(101.0)).unwrap();
    client.submit(&order("after"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderSubmitted(s) => assert_eq!(
            s.order_client_id,
            key("after"),
            "the un-halted modify emitted no advisory of its own — the next command is what proves \
             the channel is live"
        ),
        other => panic!(
            "with the sentinel gone nothing may be refused, and no advisory may be emitted for the \
             modify. Got: {other:?}"
        ),
    }
}
