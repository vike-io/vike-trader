//! PAPER and LIVE must admit and refuse the SAME things under an engaged HALT sentinel.
//!
//! Here because vike-tradehub-core is the first crate that SEES both clients: `vike_paper` (the backtest's
//! fill primitive) may not grow vike-bridge-core's transport stack, which is why the shared
//! predicate lives in `crates/vike-execution/src/halt.rs`; neither crate's suite can compare the two.
//!
//! The defect: `ExecutionClientActor` gated `submit` and `modify`, the paper client only `submit`, so a halted
//! paper mount admitted a modify that ADDS risk. A shared predicate cannot make a client CALL it;
//! this table checks that each does.
//!
//! One [`CASES`] table of (request shape × verb) through BOTH clients with the same engaged
//! sentinel, asserting the SAME verdict AND the EXPECTED one: agreement alone is satisfied by both
//! being broken the same way. Each client's sentinel lives in a bound `tempfile::TempDir`
//! ([`unique_sentinel`]), so nothing touches `vike_boot::halt::halt_path_from_env`, races a
//! sibling test, or survives the run.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use vike_model::Venue;
use vike_order_sessions::test_support::{key, table};

use vike_bridge_core::exec_actor::{
    ExecutionClientActor, ExecutionClientActorCommand, cancel_batch_undeclared,
};
use vike_execution::{EventSender, ExecutionClient, Ingest, event_channel};
use vike_model::events::{CancelCause, Event, OrderCanceled, OrderModified, OrderSubmitted};
use vike_model::{CommissionSchedule, OrderRequest};
use vike_paper::ExecutionClientPaper;

const VENUE: Venue = Venue::Binance;
const SYMBOL: &str = "BTCUSDT";

/// What a client did with one command, reduced to the only distinction a kill switch is about.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Verdict {
    /// The command was let through — it reached the venue thread (live) or the resting book (paper).
    Admitted,
    /// The command was stopped at the halt boundary.
    Refused,
}

/// The verb under test. `Cancel` pins "a halt never traps you": nothing else here would catch a
/// regression that started gating cancels.
#[derive(Debug, Clone, Copy)]
enum Verb {
    Submit,
    Modify,
    Cancel,
}

struct Case {
    what: &'static str,
    verb: Verb,
    /// `reduce_only` on the request. Irrelevant to `Cancel`.
    reduce_only: bool,
    expect: Verdict,
    /// Why that verdict is the RIGHT one — the row's argument, not a restatement of `expect`.
    why: &'static str,
}

const CASES: &[Case] = &[
    Case {
        what: "opening submit",
        verb: Verb::Submit,
        reduce_only: false,
        expect: Verdict::Refused,
        why: "the whole point of the switch: a halt stops orders that OPEN or ADD risk",
    },
    Case {
        what: "reducing submit",
        verb: Verb::Submit,
        reduce_only: true,
        expect: Verdict::Admitted,
        why: "a halt must NEVER trap an operator in a position. `OrderIntent::Flatten` mints exactly \
              this shape, so `market-exit` has to work with the file engaged — on the paper mount \
              too, or the rehearsal teaches a lie about the real one",
    },
    Case {
        what: "modify of a resting order",
        verb: Verb::Modify,
        reduce_only: false,
        expect: Verdict::Refused,
        why: "THE REGRESSION THIS FILE EXISTS FOR. A modify can add size or chase price, and \
              \"does this reduce?\" cannot be inferred from the request — `reduce_only` describes \
              the ORIGINAL order and `new_qty` is neither reliably a delta nor reliably a \
              remainder. The exit path under a halt is CANCEL, never modify",
    },
    Case {
        what: "modify of an order that WAS reduce_only",
        verb: Verb::Modify,
        reduce_only: true,
        expect: Verdict::Refused,
        why: "no reducing exemption on modify, on EITHER client: the flag describes the order as \
              submitted, and a modify can raise the qty of a reduce_only order past the position it \
              was covering. Both clients must ignore the flag here, and both do — this row pins \
              that they ignore it the SAME way",
    },
    Case {
        what: "cancel of a resting order",
        verb: Verb::Cancel,
        reduce_only: false,
        expect: Verdict::Admitted,
        why: "cancel is never gated anywhere: pulling resting orders is how an operator reduces \
              exposure under a halt",
    },
];

// ---- the two clients, each driven to a Verdict ----

/// A sentinel path inside a temp directory this case OWNS, plus the guard that removes it.
///
/// ⚠ Returns the `TempDir` ALONGSIDE the path, and the caller must BIND it — dropping the guard
/// deletes the directory the sentinel lives in, out from under the client still consulting it.
///
/// Why `TempDir` (a `temp_dir()` + PID name + `create_dir_all`, an idiom
/// `crates/vike-ops/tests/hygiene/temp_path_gate.rs` accepts, was wrong twice). MEASURED on the CI box,
/// 2026-08-25: **17,696 leaked `vike-halt-agree-*` dirs in `/tmp`**, growing ~84 a day (only the
/// FILE was removed); and a REUSED PID colliding with the other user's dir (`the CI user` for CI,
/// `the operator` for lanes) made `create_dir_all` succeed and the write fail PermissionDenied, an
/// intermittent flake. `TempDir` is unique and self-deleting, unwind included; the tag stays in the
/// PREFIX (`crates/vike-core/src/scratch.rs`'s `Scratch::root` spelling) for attribution.
fn unique_sentinel(tag: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::Builder::new()
        .prefix(&format!("vike-halt-agree-{tag}-"))
        .tempdir()
        .expect("temp sentinel dir");
    let path = dir.path().join("HALT");
    (dir, path)
}

/// A cancel of `req` by its key, in the test table its key came from.
fn cancel(
    client: &mut dyn ExecutionClient<Sessions = vike_order_sessions::OrderSessions>,
    req: &OrderRequest,
) {
    let intent = vike_model::OrderCancelIntent::Unspecified;
    client.cancel(req.order_client_id, &table(), intent).expect("the test table gave the key");
}

fn order(order_client_id: &str, reduce_only: bool) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: SYMBOL.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        reduce_only,
        timestamp: 5,
        ..Default::default()
    }
}

/// A fake venue loop that emits a marker ONLY when a command reaches the venue thread, so "refused
/// at the boundary" differs from "delivered" (the same double as
/// `crates/vike-bridge-core/tests/exec_actor_halt.rs`).
fn fake_run(events: EventSender, rx: &Receiver<ExecutionClientActorCommand>) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            ExecutionClientActorCommand::Submit(req, ..) => {
                let _ = events.blocking_send(Event::OrderSubmitted(OrderSubmitted {
                    order_client_id: req.order_client_id,
                    timestamp: req.timestamp,
                }));
            }
            ExecutionClientActorCommand::Cancel { key, .. } => {
                let _ = events.blocking_send(Event::OrderCanceled(OrderCanceled {
                    order_client_id: key.key,
                    timestamp: 0,
                    error: None,
                    cause: CancelCause::Acked,
                    filled_qty: None,
                }));
            }
            // Unreachable: this fake declares no bulk lane, so `ExecutionClientActor` fans a batch out into
            // the per-id `Cancel`s above. Shaped like the real venue loops' arm.
            ExecutionClientActorCommand::CancelBatch { keys, .. } => {
                cancel_batch_undeclared(&events, &keys.keys)
            }
            ExecutionClientActorCommand::SubmitBatch(requests, ..) => {
                vike_bridge_core::exec_actor::submit_batch_undeclared(&events, &requests)
            }
            ExecutionClientActorCommand::Adopt(order, _) => {
                vike_bridge_core::exec_actor::adopt_undeclared(&order)
            }
            ExecutionClientActorCommand::Modify { order, .. } => {
                let _ = events.blocking_send(Event::OrderModified(OrderModified {
                    order_client_id: order.order_client_id,
                    venue_order_id: None,
                    new_qty: None,
                    new_price: None,
                    new_trigger_price: None,
                    timestamp: 0,
                }));
            }
            ExecutionClientActorCommand::Shutdown => break,
        }
    }
}

/// How long a REFUSED live case waits before concluding nothing is coming.
///
/// ⚠ Paid in full by a refusal that emits nothing, so long enough that "the CI box was busy" cannot
/// masquerade as "refused" (`fake_run` emits synchronously; only a thread wake-up is waited on).
///
/// ⚠ **No row in `CASES` reaches this bound today**: a refused submit sends a synthesized
/// `OrderRejected` and a halted modify a non-terminal `OrderModifyRejected` (kill-switch gap 5),
/// neither in the admitted set. Kept, not shortened: a client that went back to silence must still
/// be measured as refused, not as slow.
const REFUSAL_WAIT: Duration = Duration::from_secs(3);

/// Drain whatever the actor produced within a bounded wait. A Verdict is decided by what ARRIVED.
fn drain_ingest(rx: &mut tokio::sync::mpsc::Receiver<Ingest>) -> Vec<Event> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let mut out = Vec::new();
    rt.block_on(async {
        // One bounded wait for the FIRST event, then a non-blocking sweep for any others.
        if let Ok(Some(Ingest::Event(e))) = tokio::time::timeout(REFUSAL_WAIT, rx.recv()).await {
            out.push(e);
        }
        while let Ok(Ingest::Event(e)) = rx.try_recv() {
            out.push(e);
        }
    });
    out
}

/// LIVE: drive one case through a real `ExecutionClientActor` with the sentinel engaged.
fn live_verdict(case: &Case) -> Verdict {
    // `_dir` is bound FIRST so it drops LAST, after `client`, which consults the sentinel on every
    // verb; its `Drop` removes the whole directory.
    let (_dir, sentinel) = unique_sentinel("live");
    std::fs::write(&sentinel, b"").expect("engage the sentinel");

    let (events, mut rx) = event_channel(16);
    let mut client =
        ExecutionClientActor::spawn("agree-test", events.clone(), move |rx| fake_run(events, rx))
            .with_halt_path(sentinel.clone());

    let req = order("agree-1", case.reduce_only);
    match case.verb {
        Verb::Submit => client.submit(&req, &table()).unwrap(),
        Verb::Modify => client.modify(&req, &table(), Some(2.0), Some(101.0)).unwrap(),
        Verb::Cancel => cancel(&mut client, &req),
    }

    // ADMITTED iff the command reached the venue thread (the fake emits a marker only then);
    // anything else (a synthesized reject, or nothing) is REFUSED.
    let events = drain_ingest(&mut rx);
    let admitted = events.iter().any(|e| {
        matches!(e, Event::OrderSubmitted(_) | Event::OrderCanceled(_) | Event::OrderModified(_))
    });
    if admitted { Verdict::Admitted } else { Verdict::Refused }
}

/// PAPER: drive the same case through an armed `ExecutionClientPaper` with the sentinel engaged.
///
/// The paper book emits `OrderSubmitted` unconditionally (the emitter split), so admission is read
/// off `OrderAccepted`, the event that means the book TOOK the order.
fn paper_verdict(case: &Case) -> Verdict {
    // Bound FIRST so it drops LAST — see the twin note in [`live_verdict`].
    let (_dir, sentinel) = unique_sentinel("paper");

    let mut client = ExecutionClientPaper::with_commission_schedule(
        VENUE,
        SYMBOL,
        0.0,
        CommissionSchedule::Free,
    )
    .with_halt_path(sentinel.clone());
    // the book names its orders by the test's keys
    client.share_order_sessions(&table());

    // Rest an order BEFORE engaging: a verdict read off a no-op looks the same as a refusal.
    client.submit(&order("agree-1", false), &table()).unwrap();
    while client.poll_events().is_some() {}

    std::fs::write(&sentinel, b"").expect("engage the sentinel");
    let req = order("agree-1", case.reduce_only);
    match case.verb {
        Verb::Submit => {
            let fresh = order("agree-2", case.reduce_only);
            client.submit(&fresh, &table()).unwrap();
        }
        Verb::Modify => client.modify(&req, &table(), Some(2.0), Some(101.0)).unwrap(),
        Verb::Cancel => cancel(&mut client, &req),
    }

    let mut events = Vec::new();
    while let Some(e) = client.poll_events() {
        events.push(e);
    }
    let admitted = events.iter().any(|e| {
        matches!(e, Event::OrderAccepted(_) | Event::OrderCanceled(_) | Event::OrderModified(_))
    });
    if admitted { Verdict::Admitted } else { Verdict::Refused }
}

// ---- the gate ----

/// THE test. Every row: paper and live reach the same verdict, and it is the expected one.
///
/// ⚠ Mutation proof — delete the `halt_engaged()` arm from `crates/vike-paper/src/client/modify.rs`'s
/// `modify_resting` and the two `modify` rows go red on both asserts (paper admits, live refuses).
#[test]
fn paper_and_live_admit_and_refuse_the_same_things_under_halt() {
    let mut disagreements = Vec::new();
    let mut wrong = Vec::new();
    for case in CASES {
        let live = live_verdict(case);
        let paper = paper_verdict(case);
        if live != paper {
            disagreements
                .push(format!("{}: live={live:?} paper={paper:?} — {}", case.what, case.why));
        }
        if live != case.expect {
            wrong.push(format!(
                "{} on LIVE: got {live:?}, want {:?} — {}",
                case.what, case.expect, case.why
            ));
        }
        if paper != case.expect {
            wrong.push(format!(
                "{} on PAPER: got {paper:?}, want {:?} — {}",
                case.what, case.expect, case.why
            ));
        }
    }
    assert!(
        disagreements.is_empty(),
        "PAPER and LIVE disagree about what an engaged HALT admits. An operator rehearses the kill \
         switch on the paper mount; a switch that behaves differently there teaches the wrong \
         lesson about the one control that survives a wedged runtime:\n  {}",
        disagreements.join("\n  ")
    );
    assert!(
        wrong.is_empty(),
        "the two clients AGREE but on the wrong answer — which is what agreement alone cannot \
         catch, and why this test asserts the expected verdict as well:\n  {}",
        wrong.join("\n  ")
    );
}

/// The harness's own self-test: both verdict functions must be able to report BOTH values, or the
/// test above is green for the wrong reason (an apparatus with one answer has shipped three times:
/// `declaration-pinning tests don't gate`).
#[test]
fn the_harness_can_report_both_verdicts() {
    assert!(CASES.len() >= 5, "the table shrank below the shapes a halt has to distinguish");
    let refused = CASES.iter().find(|c| c.expect == Verdict::Refused).expect("a Refused row");
    let admitted = CASES.iter().find(|c| c.expect == Verdict::Admitted).expect("an Admitted row");
    assert_eq!(live_verdict(refused), Verdict::Refused);
    assert_eq!(live_verdict(admitted), Verdict::Admitted);
    assert_eq!(paper_verdict(refused), Verdict::Refused);
    assert_eq!(paper_verdict(admitted), Verdict::Admitted);
}

/// **Kill-switch gap 5, closed and pinned across the seam it was open on.**
///
/// A silent blocked `modify` is indistinguishable from a lost one, so an operator could not tell a
/// working kill switch from a wedged one. Both clients emit exactly one NON-terminal
/// `OrderModifyRejected` with the SHARED `HALT_REJECT_REASON`, so one recogniser (GUI row, journal
/// grep, test) matches every enforcing client; asserted here because each crate sees only itself.
///
/// ⚠ It asserts the ADVISORY only. The VERDICT (refused, no reducing exemption) is `CASES`' two
/// `modify` rows: a client ADMITTING halted modifies while emitting this passes here, fails there.
///
/// ⚠ Mutation proof: delete either `push_back`/`blocking_send` of the advisory and the matching half
/// goes red naming which client went quiet.
#[test]
fn a_halted_modify_is_refused_out_loud_on_both_clients() {
    // LIVE — the shared `ExecutionClientActor` boundary eleven venues inherit.
    let (_live_dir, live_sentinel) = unique_sentinel("advisory-live");
    std::fs::write(&live_sentinel, b"").expect("engage the sentinel");
    let (events, mut rx) = event_channel(16);
    let mut live = ExecutionClientActor::spawn("advisory-test", events.clone(), move |rx| {
        fake_run(events, rx)
    })
    .with_halt_path(live_sentinel.clone());
    live.submit(&order("advisory-1", false), &table()).unwrap();
    let _ = drain_ingest(&mut rx);
    live.modify(&order("advisory-1", false), &table(), Some(2.0), Some(101.0)).unwrap();
    let live_events = drain_ingest(&mut rx);
    match live_events.as_slice() {
        [Event::OrderModifyRejected(m)] => {
            assert_eq!(m.order_client_id, key("advisory-1"));
            assert_eq!(
                vike_execution::testing::said(
                    m.error.map(vike_errors::NestedError::written).as_ref(),
                    ""
                ),
                vike_execution::halt::HALT_REJECT_REASON
            );
        }
        other => panic!(
            "the shared ExecutionClientActor boundary must SAY it refused the modify — silence here is a \
             blocked modify wearing the costume of a lost one. Got: {other:?}"
        ),
    }

    // PAPER — the book an operator rehearses the switch against.
    let (_paper_dir, paper_sentinel) = unique_sentinel("advisory-paper");
    let mut paper = ExecutionClientPaper::with_commission_schedule(
        VENUE,
        SYMBOL,
        0.0,
        CommissionSchedule::Free,
    )
    .with_halt_path(paper_sentinel.clone());
    paper.submit(&order("advisory-1", false), &table()).unwrap();
    while paper.poll_events().is_some() {}
    std::fs::write(&paper_sentinel, b"").expect("engage the sentinel");
    paper.modify(&order("advisory-1", false), &table(), Some(2.0), Some(101.0)).unwrap();
    let mut paper_events = Vec::new();
    while let Some(e) = paper.poll_events() {
        paper_events.push(e);
    }
    match paper_events.as_slice() {
        [Event::OrderModifyRejected(m)] => {
            assert_eq!(m.order_client_id, key("advisory-1"));
            assert_eq!(
                vike_execution::testing::said(
                    m.error.map(vike_errors::NestedError::written).as_ref(),
                    ""
                ),
                vike_execution::halt::HALT_REJECT_REASON,
                "the same bytes as the live client above — that is the point of asserting them here"
            );
        }
        other => panic!(
            "the paper mount must say it too, or the rehearsal teaches that a halted modify goes \
             quiet when the live one does not. Got: {other:?}"
        ),
    }
}
