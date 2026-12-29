#![cfg(feature = "trade")]
//! **The HALT sentinel is checked at the tradehub's submit boundary, exactly as `ExecutionClientActor` checks it.**
//!
//! While the sentinel file exists an order that OPENS risk is refused with a terminal `OrderRejected`
//! (and never reaches the gatewayhub), a REDUCING submit is admitted so a halt can never trap an operator
//! in a position (`vike_risk::trading_status_admits` at `vike_execution::halt::halt_file_status`
//! owns that rule), a modify is refused with the
//! non-terminal advisory, and a cancel or a confirm is never gated. The check is one `exists()` per call,
//! so a sentinel that appears or disappears mid-run is seen at the very next call.

use std::time::Duration;

use vike_execution::ExecutionClient;
use vike_gatewayhub_client::proto::TradeUp;
use vike_model::OrderCancelIntent;
use vike_model::events::{Event, OrderModifyRejected, OrderRejected};
use vike_order_sessions::test_support::{key, table};

use vike_gatewayhub_client::test_support::fake_trade_peer;

use fake_trade_peer::{
    TradePeer, TradePeerConfig, cancel_advisories, modify_advisories, open_with, order, rejects,
    wait_ups,
};

const WAIT: Duration = Duration::from_secs(5);

fn reducing(order_client_id: &str) -> vike_model::OrderRequest {
    vike_model::OrderRequest { reduce_only: true, ..order(order_client_id) }
}

struct Halted {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
}

impl Halted {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a scratch dir");
        let path = dir.path().join("HALT");
        Self { _dir: dir, path }
    }

    fn engage(&self) {
        std::fs::write(&self.path, b"").expect("touch the sentinel");
    }

    fn release(&self) {
        std::fs::remove_file(&self.path).expect("rm the sentinel");
    }
}

fn session_watching(
    peer: &TradePeer,
    halt: &Halted,
) -> (vike_gatewayhub_client::trade::TradeLease, fake_trade_peer::Lane) {
    let path = halt.path.clone();
    open_with(peer, "tradehub-1", move |link| link.with_halt_path(path))
}

/// Every byte of the HALT event of `order_client_id` in `got`: a refusal carries the order's stamp (`order`'s), an
/// advisory the moment it was made.
fn assert_every_halt_byte(got: &[vike_execution::Ingest], order_client_id: &str) {
    let event = got.iter().filter_map(|i| i.venue_event()).find(|e| match e {
        Event::OrderRejected(r) => r.order_client_id == key(order_client_id),
        Event::OrderModifyRejected(m) => m.order_client_id == key(order_client_id),
        _ => false,
    });
    match event {
        Some(Event::OrderRejected(r)) => assert_eq!(
            *r,
            OrderRejected {
                cause: None,
                order_client_id: key(order_client_id),
                timestamp: 1_700_000_000_000,
                error: Some(vike_errors::NestedError::new(
                    vike_model::RefusalOrderDenial::HaltFile.error_code()
                )),
            }
        ),
        Some(Event::OrderModifyRejected(m)) => {
            assert!(m.timestamp > 0, "stamped when made: {m:?}");
            assert_eq!(
                *m,
                OrderModifyRejected {
                    order_client_id: key(order_client_id),
                    timestamp: m.timestamp,
                    denial: None,
                    error: Some(vike_errors::NestedError::new(
                        vike_model::RefusalOrderDenial::HaltFile.error_code()
                    )),
                }
            );
        }
        other => panic!("no HALT event for {order_client_id}: {other:?} in {got:?}"),
    }
}

fn commands_seen(peer: &TradePeer) -> Vec<TradeUp> {
    peer.ups().into_iter().filter(|f| fake_trade_peer::command_sequence_of(f).is_some()).collect()
}

#[test]
fn an_opening_submit_under_halt_is_a_terminal_reject_and_never_reaches_the_gatewayhub() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let halt = Halted::new();
    let (session, mut lane) = session_watching(&peer, &halt);
    let mut exec = session.execution_client();
    halt.engage();
    exec.submit(&order("open-1"), &table()).expect("the door answers by event");
    let got = lane.collect_until(WAIT, 1, |_| true);
    let rejected = rejects(&got);
    assert_eq!(rejected.len(), 1, "{got:?}");
    assert_eq!(rejected[0].0, "open-1");
    assert_every_halt_byte(&got, "open-1");
    std::thread::sleep(Duration::from_millis(250));
    assert!(commands_seen(&peer).is_empty(), "the refused order was not sent");
}

#[test]
fn a_reducing_submit_is_admitted_so_a_halt_cannot_trap_an_operator_in_a_position() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let halt = Halted::new();
    let (session, mut lane) = session_watching(&peer, &halt);
    let mut exec = session.execution_client();
    halt.engage();
    exec.submit(&reducing("exit-1"), &table()).expect("the door answers by event");
    let sent = wait_ups(&peer, WAIT, 1, |f| matches!(f, TradeUp::Submit { .. }));
    assert_eq!(sent.len(), 1);
    assert!(rejects(&lane.drain()).is_empty());
}

#[test]
fn a_modify_is_refused_with_an_advisory_and_cancels_and_confirms_are_never_gated() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let halt = Halted::new();
    let (session, mut lane) = session_watching(&peer, &halt);
    let mut exec = session.execution_client();
    halt.engage();
    exec.modify(&order("m1"), &table(), Some(3.0), None).expect("the door answers by event");
    exec.cancel(key("k1"), &table(), OrderCancelIntent::RiskOff)
        .expect("the door answers by event");
    exec.cancel(key("k2"), &table(), OrderCancelIntent::Unspecified)
        .expect("the door answers by event");
    exec.confirm(key("q1"), &table()).expect("the door answers by event");
    let got = lane.collect_until(WAIT, 1, |_| true);
    let advisories: Vec<String> = modify_advisories(&got).into_iter().map(|(c, _)| c).collect();
    assert_eq!(advisories, ["m1"]);
    assert_every_halt_byte(&got, "m1");
    assert!(cancel_advisories(&got).is_empty(), "a cancel is never refused by a halt");
    let sent =
        wait_ups(&peer, WAIT, 3, |f| matches!(f, TradeUp::Cancel { .. } | TradeUp::Confirm { .. }));
    assert_eq!(sent.len(), 3);
    assert!(!commands_seen(&peer).iter().any(|f| matches!(f, TradeUp::Modify { .. })));
}

/// A trigger modify is gated as a modify is: the same advisory, and nothing is sent.
#[test]
fn a_trigger_modify_is_refused_with_the_same_advisory() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let halt = Halted::new();
    let (session, mut lane) = session_watching(&peer, &halt);
    let mut exec = session.execution_client();
    halt.engage();
    assert_eq!(exec.modify_trigger(&order("t1"), &table(), None, Some(99.0), 91.0), Ok(()));
    let got = lane.collect_until(WAIT, 1, |_| true);
    let advisories: Vec<String> = modify_advisories(&got).into_iter().map(|(c, _)| c).collect();
    assert_eq!(advisories, ["t1"]);
    assert_every_halt_byte(&got, "t1");
    std::thread::sleep(Duration::from_millis(250));
    assert!(commands_seen(&peer).is_empty(), "the refused modify was not sent");
}

#[test]
fn a_batch_is_gated_order_by_order_and_the_survivors_travel_as_one_frame() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let halt = Halted::new();
    let (session, mut lane) = session_watching(&peer, &halt);
    let mut exec = session.execution_client();
    halt.engage();
    exec.submit_batch(&[order("open-a"), reducing("exit-b"), order("open-c")], &table())
        .expect("the door answers by event");
    let sent = wait_ups(&peer, WAIT, 1, |f| matches!(f, TradeUp::SubmitBatch { .. }));
    let TradeUp::SubmitBatch { orders, .. } = &sent[0] else { panic!("{sent:?}") };
    let ids: Vec<String> = orders.iter().map(|o| crate::support::text(o.order_client_id)).collect();
    assert_eq!(ids, ["exit-b"]);
    let got = lane.collect_until(WAIT, 2, |_| true);
    let mut rejected: Vec<String> = rejects(&got).into_iter().map(|(c, _)| c).collect();
    rejected.sort();
    assert_eq!(rejected, ["open-a", "open-c"], "one terminal for each refused order");
}

#[test]
fn the_sentinel_is_read_at_every_call_so_a_release_and_a_late_engage_are_seen_at_once() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let halt = Halted::new();
    let (session, mut lane) = session_watching(&peer, &halt);
    let mut exec = session.execution_client();

    exec.submit(&order("free-1"), &table()).expect("the door answers by event"); // no sentinel yet
    halt.engage();
    exec.submit(&order("held-2"), &table()).expect("the door answers by event"); // refused
    halt.release();
    exec.submit(&order("free-3"), &table()).expect("the door answers by event"); // admitted again
    let sent: Vec<_> = wait_ups(&peer, WAIT, 2, |f| matches!(f, TradeUp::Submit { .. }))
        .into_iter()
        .filter_map(|f| match f {
            TradeUp::Submit { order, .. } => Some(crate::support::text(order.order_client_id)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(sent, ["free-1", "free-3"]);
    let rejected = rejects(&lane.collect_until(WAIT, 1, |_| true));
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].0, "held-2");
}

#[test]
fn a_session_with_no_sentinel_path_refuses_nothing() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let (session, mut lane) = fake_trade_peer::open(&peer, "tradehub-1");
    let mut exec = session.execution_client();
    exec.submit(&order("plain-1"), &table()).expect("the door answers by event");
    let sent = wait_ups(&peer, WAIT, 1, |f| matches!(f, TradeUp::Submit { .. }));
    assert_eq!(sent.len(), 1);
    assert!(rejects(&lane.drain()).is_empty());
}
