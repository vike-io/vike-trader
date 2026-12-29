//! **One record per fact, through the REAL choke point** (`AccountSession::emit_event`, the one door every
//! producer of an order's events passes before the ring, the wire, the tradehub's journal and `recent`).
//!
//! The producers cannot see each other: the command loop answers a submit with `OrderAccepted` and a cancel with
//! an `Acked` `OrderCanceled` (ts 0, no reason), the venue's private stream reports its own row, and the history
//! replay (the gap-sentinel, five seconds after a command, at most once per five seconds while commands come,
//! and at every reconnect) lists the closed order
//! again. Measured on the v0.1.88 node (DEMO, 2026-10-25): one far order placed and cancelled left
//! `OrderAccepted` x2 and `OrderCanceled` x3 on Binance, OKX and Hyperliquid. Each test plays a duplicate
//! stream through a real `AccountSessions` over a scripted adapter and reads the frames the lease writer would
//! write, so what it counts is what the tradehub would journal. The last section is the same for FILLS: one
//! record per EXECUTION (the exec id, the order and the numbers), dropped only when certainly the same.
#![cfg(feature = "trade")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_gatewayhub::budget::ledger::Budget;
use vike_gatewayhub::testkit::trade::{ScriptedAdapter, SocketlessHub, TradeLaneScript};
use vike_gatewayhub::trade::TradeConfig;
use vike_gatewayhub::trade::lease::{TradeLeaseHold, TradeLeaseHoldFlow, TradeLeaseHoldNext};
use vike_gatewayhub::trade::once::OnceMemoryRepeats;
use vike_gatewayhub::trade::session::{
    AccountSessions, TradeLeaseOpenAcceptance, TradeLeaseOpenRequest,
};
use vike_gatewayhub_client::proto::{AdapterReply, TradeDown, TradeUp};
use vike_model::AccountTier;
use vike_model::EventRingCursor;
use vike_model::events::{
    CancelCause, Event, FillEvent, OrderAccepted, OrderCancelRejected, OrderCanceled, OrderExpired,
    OrderFilled, OrderPartiallyFilled, OrderRejected, TradeId,
};
use vike_order_sessions::test_support::{in_table, key, table};

use vike_gatewayhub::testkit::trade_rig;

use trade_rig::{accepted, hub_config, order, start_args};
use vike_log::poll::wait_until;

const WAIT: Duration = Duration::from_secs(5);

fn hub(lane: &TradeLaneScript) -> SocketlessHub {
    hub_with(lane, hub_config())
}

fn hub_with(lane: &TradeLaneScript, config: TradeConfig) -> SocketlessHub {
    SocketlessHub(AccountSessions::new(Arc::new(lane.clone()), config, Arc::new(Budget::new())))
}

/// Read frames until the reply to the adapter start `rid` (a start answers after the events queued ahead of it).
fn await_reply(lease: &TradeLeaseHold, rid: u64) {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        match lease.next(Duration::from_millis(100)) {
            TradeLeaseHoldNext::Frame(TradeDown::AdapterReply { rid: got, reply })
                if got == rid =>
            {
                assert!(matches!(*reply, AdapterReply::Running { .. }), "{reply:?}");
                return;
            }
            _ => {}
        }
    }
    panic!("no reply to adapter start {rid}");
}

fn request(account: Option<&str>, resume: Option<EventRingCursor>) -> TradeLeaseOpenRequest {
    TradeLeaseOpenRequest {
        client_id: "tradehub-1".to_string(),
        account: account.map_or_else(
            || vike_execution::testing::account_key("binance"),
            |label| vike_execution::testing::account_key(&format!("binance#{label}")),
        ),
        tier: AccountTier::Demo,
        resume,
        takeover: false,
        key_id: Some("nk-test".to_string()),
        closer: Arc::new(|| {}),
    }
}

/// Open a lease on `account` and start its adapter; the scripted adapter comes back with it.
fn up(
    hub: &Arc<AccountSessions>,
    lane: &TradeLaneScript,
    account: Option<&str>,
) -> (TradeLeaseOpenAcceptance, ScriptedAdapter) {
    let opened = hub.open(request(account, None)).expect("the open is accepted");
    let mut start = start_args();
    start.rid = 7;
    start.route_key = vike_execution::testing::account_key("binance");
    opened.lease.handle(TradeUp::AdapterStart(start));
    await_reply(&opened.lease, 7);
    let adapter = lane.adapter("binance", account).expect("the adapter was started");
    (opened, adapter)
}

/// What the loop states for a venue that took the order: the venue's order id and the request's own time.
fn loop_accepted(order_client_id: &str) -> Event {
    Event::OrderAccepted(OrderAccepted {
        order_client_id: key(order_client_id),
        venue_order_id: Some("v-1".into()),
        timestamp: 1_700_000_000_000,
    })
}

/// The stream's (and a replay's) second report of the same open order.
fn stream_accepted(order_client_id: &str) -> Event {
    Event::OrderAccepted(OrderAccepted {
        order_client_id: key(order_client_id),
        venue_order_id: Some("v-1".into()),
        timestamp: 1_700_000_000_040,
    })
}

/// `cancel_event`'s answer: the REST cancel returned, no venue time.
fn loop_canceled(order_client_id: &str) -> Event {
    Event::OrderCanceled(OrderCanceled {
        order_client_id: key(order_client_id),
        timestamp: 0,
        error: None,
        cause: CancelCause::Acked,
        filled_qty: None,
    })
}

/// The venue's own cancel row, stream or replay: its time and its word.
fn venue_canceled(order_client_id: &str) -> Event {
    Event::OrderCanceled(OrderCanceled {
        order_client_id: key(order_client_id),
        timestamp: 1_700_000_000_050,
        error: None,
        cause: CancelCause::User,
        filled_qty: None,
    })
}

fn venue_expired(order_client_id: &str) -> Event {
    Event::OrderExpired(OrderExpired {
        order_client_id: key(order_client_id),
        timestamp: 1_700_000_000_060,
    })
}

/// One line per event: its class, its order client id and (for a terminal) its time, so an assertion reads as the journal.
fn word(event: &Event) -> String {
    // the daemon's table is the test table (`TradeLaneScript`)
    let id = |key| table().render(key);
    match event {
        Event::OrderAccepted(a) => format!("accepted {}", id(a.order_client_id)),
        Event::OrderCanceled(c) => format!("canceled {} ts={}", id(c.order_client_id), c.timestamp),
        Event::OrderExpired(e) => format!("expired {} ts={}", id(e.order_client_id), e.timestamp),
        Event::OrderRejected(r) => format!("rejected {}", id(r.order_client_id)),
        Event::OrderCancelRejected(r) => format!("cancel-rejected {}", id(r.order_client_id)),
        Event::Fill(f) => format!("fill {}", execution_line(f)),
        Event::OrderPartiallyFilled(p) => format!("partial {}", execution_line(&p.fill)),
        Event::OrderFilled(w) => format!("filled {}", execution_line(&w.fill)),
        other => format!("{other:?}"),
    }
}

/// Every event frame the lease would write, in order, until the `marker` order's accept: `(seq, line)`.
/// The marker is the last thing a test emits, so by the time it arrives the forwarder thread has stamped (or
/// dropped) everything before it.
fn until_marker(lease: &TradeLeaseHold) -> Vec<(u64, String)> {
    let deadline = Instant::now() + WAIT;
    let mut out = Vec::new();
    while Instant::now() < deadline {
        if let TradeLeaseHoldNext::Frame(TradeDown::Event { sequence: seq, event, .. }) =
            lease.next(Duration::from_millis(100))
        {
            let line = word(&event);
            let last = line == "accepted marker";
            out.push((seq, line));
            if last {
                return out;
            }
        }
    }
    panic!("the marker never arrived; got {out:?}");
}

fn lines(frames: &[(u64, String)]) -> Vec<&str> {
    frames.iter().map(|(_, l)| l.as_str()).collect()
}

/// Read exactly `n` event frames (skipping acks and heartbeats): `(seq, line)`.
fn events(lease: &TradeLeaseHold, n: usize) -> Vec<(u64, String)> {
    let deadline = Instant::now() + WAIT;
    let mut out = Vec::new();
    while out.len() < n && Instant::now() < deadline {
        if let TradeLeaseHoldNext::Frame(TradeDown::Event { sequence: seq, event, .. }) =
            lease.next(Duration::from_millis(100))
        {
            out.push((seq, word(&event)));
        }
    }
    assert_eq!(out.len(), n, "wanted {n} events, got {out:?}");
    out
}

fn execution_line(f: &FillEvent) -> String {
    let id = table().render(f.order_client_id);
    format!("{id} {} {}@{}", f.trade_id, f.last_qty, f.last_price)
}

#[path = "trade_once/fills.rs"]
mod fills;
#[path = "trade_once/orders.rs"]
mod orders;
