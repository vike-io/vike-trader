#![cfg(feature = "trade")]
//! **NEVER-SENT: no order may silently vanish when the lease is down.**
//!
//! B.7's table, driven against the fake gatewayhub with the link actually cut:
//!
//! * a submit made while the link is DOWN is rejected AT ONCE with a terminal `OrderRejected` (not after
//!   the redial), and the peer never sees it;
//! * a modify and a ROUTINE cancel get a NON-terminal advisory (the order, if live, is still resting);
//! * a RISK-OFF or unclassified cancel is NEVER shed: it is held, deduplicated, and flushed at the
//!   reconnect, ahead of anything newer, with no advisory;
//! * a frame the client WROTE that the gatewayhub's watermark proves it never READ is rejected after the
//!   reconnect with the "never received" words, and a frame it did read is left to the venue;
//! * the accounting identity under a flapping link: every submitted order client id is either seen by the peer or
//!   rejected on the core's lane, never neither and never both (a double terminal is structurally
//!   impossible).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use vike_execution::ExecutionClient;
use vike_gatewayhub_client::proto::{Response, TradeUp};
use vike_gatewayhub_client::trade::{
    NEVER_RECEIVED_SUBMIT_REASON, NEVER_SENT_CANCEL_REASON, NEVER_SENT_MODIFY_REASON,
    NEVER_SENT_SUBMIT_REASON, TradeLinkState,
};
use vike_model::OrderCancelIntent;
use vike_order_sessions::test_support::{key, keys, table};

use vike_gatewayhub_client::test_support::fake_trade_peer;

use fake_trade_peer::{
    Seen, TradePeer, TradePeerConfig, cancel_advisories, modify_advisories, open, order, rejects,
    wait_ups,
};
use vike_log::poll::wait_until;

const WAIT: Duration = Duration::from_secs(5);

/// Keep the link DOWN: the peer refuses every redial, then the lease is cut. Returns once the client
/// has noticed.
fn take_the_link_down(peer: &TradePeer, session: &vike_gatewayhub_client::trade::TradeLease) {
    peer.refuse_open(Some(Response::Error("down for the test".into())));
    peer.kill_lease();
    assert!(
        wait_until(WAIT, || session.link_state() == TradeLinkState::Down),
        "the client must notice the cut"
    );
}

fn bring_the_link_back(
    peer: &TradePeer,
    session: &vike_gatewayhub_client::trade::TradeLease,
    leases: usize,
) {
    peer.refuse_open(None);
    assert!(peer.wait_leases(leases, WAIT), "the client redials and the peer opens again");
    assert!(wait_until(WAIT, || session.link_state() == TradeLinkState::Up));
}

fn submits(peer: &TradePeer) -> BTreeSet<String> {
    peer.ups()
        .into_iter()
        .flat_map(|f| match f {
            TradeUp::Submit { order, .. } => vec![crate::support::text(order.order_client_id)],
            TradeUp::SubmitBatch { orders, .. } => {
                orders.into_iter().map(|o| crate::support::text(o.order_client_id)).collect()
            }
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn a_submit_while_the_link_is_down_is_a_terminal_reject_at_once_and_never_reaches_the_peer() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let (session, mut lane) = open(&peer, "tradehub-1");
    take_the_link_down(&peer, &session);

    let mut exec = session.execution_client();
    exec.submit(&order("down-1"), &table()).expect("the door answers by event");
    let got = lane
        .collect_until(WAIT, 1, |i| !fake_trade_peer::rejects(std::slice::from_ref(i)).is_empty());
    let rejected = rejects(&got);
    assert_eq!(rejected.len(), 1, "exactly one terminal for the one order: {got:?}");
    assert_eq!(rejected[0].0, "down-1");
    assert_eq!(rejected[0].1, NEVER_SENT_SUBMIT_REASON);

    bring_the_link_back(&peer, &session, 2);
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !submits(&peer).contains("down-1"),
        "the rejected order was never sent, not even later"
    );
    assert!(
        lane.drain().iter().all(|i| rejects(std::slice::from_ref(i)).is_empty()),
        "and no second terminal follows the first"
    );
}

#[test]
fn a_modify_and_a_routine_cancel_get_non_terminal_advisories_while_down() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let (session, mut lane) = open(&peer, "tradehub-1");
    take_the_link_down(&peer, &session);

    let mut exec = session.execution_client();
    exec.modify(&order("m1"), &table(), Some(2.0), None).expect("the door answers by event");
    exec.cancel(key("k1"), &table(), OrderCancelIntent::Routine)
        .expect("the door answers by event");
    let got = lane.collect_until(WAIT, 2, |_| true);
    assert_eq!(modify_advisories(&got), [("m1".to_string(), NEVER_SENT_MODIFY_REASON.to_string())]);
    assert_eq!(cancel_advisories(&got), [("k1".to_string(), NEVER_SENT_CANCEL_REASON.to_string())]);
    assert!(rejects(&got).is_empty(), "neither is a terminal event");
}

#[test]
fn a_risk_off_or_unclassified_cancel_is_held_deduplicated_and_flushed_at_the_reconnect() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let (session, mut lane) = open(&peer, "tradehub-1");
    take_the_link_down(&peer, &session);

    let mut exec = session.execution_client();
    exec.cancel(key("r1"), &table(), OrderCancelIntent::RiskOff)
        .expect("the door answers by event");
    exec.cancel(key("r1"), &table(), OrderCancelIntent::RiskOff)
        .expect("the door answers by event"); // the dead-man's sweep repeats
    exec.cancel(key("u1"), &table(), OrderCancelIntent::Unspecified)
        .expect("the door answers by event"); // unclassified: flatten-safe, never shed
    exec.cancel_batch(&keys(&["r1", "r2"]), &table(), OrderCancelIntent::RiskOff)
        .expect("the door answers by event");
    std::thread::sleep(Duration::from_millis(150));
    assert!(cancel_advisories(&lane.drain()).is_empty(), "a held cancel is not an advisory");

    bring_the_link_back(&peer, &session, 2);
    let flushed = wait_ups(&peer, WAIT, 3, |f| {
        matches!(f, TradeUp::Cancel { .. } | TradeUp::CancelBatch { .. })
    });
    let order_client_ids: Vec<String> = flushed
        .iter()
        .flat_map(|f| match f {
            TradeUp::Cancel { order_client_id, .. } => vec![*order_client_id],
            TradeUp::CancelBatch { order_client_ids, .. } => order_client_ids.clone(),
            _ => Vec::new(),
        })
        .map(crate::support::text)
        .collect();
    assert_eq!(
        order_client_ids,
        ["r1", "u1", "r2"],
        "each order client id once, in the order held: r1 (twice asked), u1, then the batch's new one"
    );
    assert!(matches!(&flushed[1], TradeUp::Cancel { intent: OrderCancelIntent::Unspecified, .. }));
    assert!(cancel_advisories(&lane.drain()).is_empty(), "flushing is not shedding");
}

#[test]
fn a_written_frame_the_watermark_proves_unread_is_rejected_after_the_reconnect_and_a_read_one_is_not()
 {
    let peer = TradePeer::start(TradePeerConfig::new().never_ack());
    let (session, mut lane) = open(&peer, "tradehub-1");
    let mut exec = session.execution_client();

    // One order the peer READS (no ack: Written, unacknowledged), then it stops reading.
    exec.submit(&order("read-1"), &table()).expect("the door answers by event");
    assert!(wait_until(WAIT, || peer.received_through("tradehub-1") >= 1));
    peer.pause_reading();
    exec.submit(&order("lost-2"), &table()).expect("the door answers by event");
    exec.submit(&order("lost-3"), &table()).expect("the door answers by event");
    exec.cancel(key("routine-4"), &table(), OrderCancelIntent::Routine)
        .expect("the door answers by event");
    // The client WROTE them (write_all returned into the kernel); the peer never reads them.
    std::thread::sleep(Duration::from_millis(250));
    peer.kill_lease();
    peer.resume_reading();

    assert!(peer.wait_leases(2, WAIT), "the client redials");
    let got = lane.collect_until(WAIT, 3, |_| true);
    let rejected = rejects(&got);
    let order_client_ids: Vec<&str> = rejected.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(
        order_client_ids,
        ["lost-2", "lost-3"],
        "only the unread submits, in order: {got:?}"
    );
    assert!(rejected.iter().all(|(_, reason)| reason == NEVER_RECEIVED_SUBMIT_REASON));
    assert_eq!(cancel_advisories(&got).len(), 1, "the unread routine cancel is an advisory");
    assert_eq!(
        submits(&peer),
        BTreeSet::from(["read-1".to_string()]),
        "the peer saw the one it read and none of the rejected ones"
    );
}

#[test]
fn every_order_is_either_seen_by_the_peer_or_rejected_never_neither_and_never_both() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let (session, mut lane) = open(&peer, "tradehub-1");
    let mut exec = session.execution_client();
    let mut all = Vec::new();
    // order client id -> the reject reason, kept for the failure message.
    let mut rejected: BTreeMap<String, String> = BTreeMap::new();

    for i in 0..60 {
        let order_client_id = format!("o{i}");
        // Cut the link every seventh order; every thirteenth also hides the next frames from the peer.
        if i % 13 == 6 {
            peer.pause_reading();
        }
        exec.submit(&order(&order_client_id), &table()).expect("the door answers by event");
        all.push(order_client_id);
        if i % 7 == 3 {
            peer.kill_lease();
            peer.resume_reading();
        }
        if i % 5 == 0 {
            std::thread::sleep(Duration::from_millis(15));
        }
        for (order_client_id, reason) in rejects(&lane.drain()) {
            assert!(
                rejected.insert(order_client_id.clone(), reason).is_none(),
                "{order_client_id} was rejected TWICE"
            );
        }
    }
    peer.resume_reading();
    // Let the last redial settle and every verdict arrive.
    assert!(wait_until(WAIT, || session.link_state() == TradeLinkState::Up));
    std::thread::sleep(Duration::from_millis(400));
    for (order_client_id, reason) in rejects(&lane.drain()) {
        assert!(
            rejected.insert(order_client_id.clone(), reason).is_none(),
            "{order_client_id} was rejected TWICE"
        );
    }

    let seen = submits(&peer);
    for order_client_id in &all {
        let sent = seen.contains(order_client_id);
        let reason = rejected.get(order_client_id);
        assert!(
            sent || reason.is_some(),
            "{order_client_id} VANISHED: neither the peer saw it nor was it rejected"
        );
        assert!(
            !(sent && reason.is_some()),
            "{order_client_id} was both sent and rejected (a double verdict): rejected with {reason:?}, \
             read by the peer at (conn, cseq) {:?}; opens (conn, client, resume, takeover): {:?}",
            read_at(&peer, order_client_id),
            peer.opens()
        );
    }
}

/// Where the peer read `order_client_id`'s submit, as `(conn, cseq)` pairs, for a failure message.
fn read_at(peer: &TradePeer, order_client_id: &str) -> Vec<(usize, u64)> {
    peer.seen()
        .into_iter()
        .filter_map(|s| match s {
            Seen::Up { conn, frame: TradeUp::Submit { command_sequence: cseq, order, .. } }
                if order.order_client_id
                    == vike_order_sessions::test_support::key(order_client_id) =>
            {
                Some((conn, cseq))
            }
            Seen::Up {
                conn,
                frame: TradeUp::SubmitBatch { command_sequence: cseq, orders, .. },
            } if orders.iter().any(|o| {
                o.order_client_id == vike_order_sessions::test_support::key(order_client_id)
            }) =>
            {
                Some((conn, cseq))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_number_that_cannot_cross_is_a_terminal_reject_and_the_lease_lives_on() {
    let peer = TradePeer::start(TradePeerConfig::new());
    let (session, mut lane) = open(&peer, "tradehub-1");
    let mut exec = session.execution_client();
    let mut bad = order("nan-1");
    bad.price = Some(f64::NAN);
    exec.submit(&bad, &table()).expect("the door answers by event");
    exec.submit(&order("fine-2"), &table()).expect("the door answers by event");
    let got = lane.collect_until(WAIT, 1, |i| !rejects(std::slice::from_ref(i)).is_empty());
    let rejected = rejects(&got);
    assert_eq!(rejected.len(), 1, "{got:?}");
    assert_eq!(rejected[0].0, "nan-1");
    assert_eq!(rejected[0].1, vike_gatewayhub_client::trade::NON_FINITE_SUBMIT_REASON);
    let sent = wait_ups(&peer, WAIT, 1, |f| matches!(f, TradeUp::Submit { .. }));
    assert_eq!(sent.len(), 1, "only the finite order crossed");
    assert_eq!(
        session.link_state(),
        TradeLinkState::Up,
        "a null on the wire would have ended the lease"
    );
}

fn cancel_order_client_ids(peer: &TradePeer) -> Vec<vike_model::orders::client_id::OrderIdKey> {
    peer.ups()
        .into_iter()
        .flat_map(|f| match f {
            TradeUp::Cancel { order_client_id, .. } => vec![order_client_id],
            TradeUp::CancelBatch { order_client_ids, .. } => order_client_ids,
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn held_risk_off_cancels_wait_for_the_adapter_after_a_gatewayhub_restart() {
    // W8b finding 4. A restarted gatewayhub has an empty table: a cancel flushed at the reconnect, before
    // the tradehub has started the adapter again, would land on a session with no adapter, be answered
    // with an advisory and be counted delivered. The orders rest at the venue (D6); the dead-man's cancel
    // must not be spent on nothing.
    let peer = TradePeer::start(TradePeerConfig::new());
    let (session, mut lane) = open(&peer, "tradehub-1");
    take_the_link_down(&peer, &session);
    let mut exec = session.execution_client();
    exec.cancel(key("r1"), &table(), OrderCancelIntent::RiskOff)
        .expect("the door answers by event");
    exec.cancel(key("r2"), &table(), OrderCancelIntent::RiskOff)
        .expect("the door answers by event");

    peer.restart(); // a new epoch while the link is down
    bring_the_link_back(&peer, &session, 2);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        cancel_order_client_ids(&peer).is_empty(),
        "no adapter yet on the new epoch: the held cancels are not spent on it: {:?}",
        cancel_order_client_ids(&peer)
    );
    assert!(cancel_advisories(&lane.drain()).is_empty(), "held is not shed");

    let reply =
        crate::support::adapter_answer(&session, |s| s.start_adapter(crate::support::start_args()));
    assert!(matches!(reply, vike_gatewayhub_client::proto::AdapterReply::Running { .. }));
    let flushed = wait_ups(&peer, WAIT, 2, |f| matches!(f, TradeUp::Cancel { .. }));
    let order_client_ids: Vec<String> = flushed
        .iter()
        .filter_map(|f| match f {
            TradeUp::Cancel { order_client_id, .. } => Some(crate::support::text(*order_client_id)),
            _ => None,
        })
        .collect();
    assert_eq!(order_client_ids, ["r1", "r2"], "once the adapter answered, in the order held");
}

#[test]
fn held_cancels_still_flush_at_once_when_the_gatewayhub_did_not_restart() {
    // Same epoch: the adapter is alive, so waiting for one would only delay a risk-off cancel.
    let peer = TradePeer::start(TradePeerConfig::new());
    let (session, _lane) = open(&peer, "tradehub-1");
    take_the_link_down(&peer, &session);
    let mut exec = session.execution_client();
    exec.cancel(key("r1"), &table(), OrderCancelIntent::RiskOff)
        .expect("the door answers by event");
    bring_the_link_back(&peer, &session, 2);
    let flushed = wait_ups(&peer, WAIT, 1, |f| matches!(f, TradeUp::Cancel { .. }));
    assert_eq!(flushed.len(), 1);
}
