//! `Command::ConfirmOrder` → `ExecutionClientActor::confirm`: the core's stuck-order watchdog can ACTIVELY
//! prod a wedged adapter to re-confirm an un-acked order instead of only waiting for the grace to
//! lapse. This proves the SHARED `ExecutionClientActor` seam:
//!
//!   * a venue WITHOUT a re-query wired → `confirm` is a clean no-op (nothing on the lane);
//!   * a venue WITH a re-query → the actor runs it on its OWN worker thread (off the core fold) and
//!     forwards the authoritative event onto the same ingest lane every venue event rides;
//!   * a venue-HELD (live/filled) order re-queries to `OrderAccepted`, NEVER a phantom reject (the
//!     dangerous case: a synthesized reject on a real position); only a venue-confirmed-absent order
//!     becomes the true terminal `OrderRejected` — the exact `resolve_ambiguous_submit` mapping the
//!     real bybit/okx confirm closures reuse.
//!
//! A real `ExecutionClientActor` with a trivial command loop, driven with canned re-query closures — no
//! network, no real orders.

use std::sync::Arc;
use std::time::Duration;

use vike_bridge_core::exec_actor::{ConfirmFn, ExecutionClientActor, ExecutionClientActorCommand};
use vike_bridge_core::resolve_ambiguous_submit;
use vike_bridge_core::rest::venue_confirms_absent;
use vike_execution::testing::recv_event;
use vike_execution::{EventSender, ExecutionClient, Ingest, event_channel};
use vike_model::events::{Event, FillEvent, OrderFilled, TradeId};
use vike_model::orders::client_id::OrderIdKey;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, table};

/// A command loop shaped like a real venue's: drain until `Shutdown` so teardown joins cleanly.
/// `confirm` never routes through here (the actor runs the re-query on its own worker thread), so
/// this loop only exists to keep the actor's command thread alive + tear down deterministically.
fn drain_until_shutdown(rx: &std::sync::mpsc::Receiver<ExecutionClientActorCommand>) {
    while let Ok(cmd) = rx.recv() {
        if matches!(cmd, ExecutionClientActorCommand::Shutdown) {
            break;
        }
    }
}

/// Spawn a fake ExecutionClientActor with an optional confirm re-query closure.
fn actor(events: EventSender, confirm: Option<ConfirmFn>) -> ExecutionClientActor {
    let a = ExecutionClientActor::spawn("confirm-fake", events, drain_until_shutdown);
    match confirm {
        Some(c) => a.with_confirm(c),
        None => a,
    }
}

/// Assert NOTHING lands on the lane within a short window (used for the no-op case).
fn assert_silent(rx: &mut tokio::sync::mpsc::Receiver<Ingest>) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let got =
        rt.block_on(async { tokio::time::timeout(Duration::from_millis(300), rx.recv()).await });
    assert!(got.is_err(), "expected NO event, but the lane produced one: {got:?}");
}

#[test]
fn confirm_with_no_requery_wired_is_a_clean_noop() {
    let (events, mut rx) = event_channel(16);
    let mut client = actor(events, None); // no `with_confirm` → default no-op
    client.confirm(key("c1"), &table()).unwrap();
    assert_silent(&mut rx); // the watchdog's stage-2 reject is what backstops such a venue
}

#[test]
fn confirm_of_a_venue_held_or_filled_order_emits_accepted_never_a_phantom_reject() {
    // The venue HAS the order (live, or already filled) → the re-query returns its venue id. This is
    // the DANGEROUS case: a phantom reject here would strand a real position. `resolve_ambiguous_submit`
    // maps it to a managed OrderAccepted (the fill, if any, follows on user-data) — the exact mapping
    // the real bybit/okx confirm closures use.
    let (events, mut rx) = event_channel(16);
    let confirm: ConfirmFn = Arc::new(|order_client_id: OrderIdKey, _: &OrderSessions| {
        resolve_ambiguous_submit(order_client_id, 7, Ok(Some("venue-42".into())))
            .into_iter()
            .collect()
    });
    let mut client = actor(events, Some(confirm));
    client.confirm(key("c1"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderAccepted(a) => {
            assert_eq!(a.order_client_id, key("c1"));
            assert_eq!(a.venue_order_id.as_ref().map(|v| v.as_str()), Some("venue-42"));
        }
        other => panic!("a venue-held order must confirm to OrderAccepted, got {other:?}"),
    }
}

#[test]
fn confirm_of_an_absent_order_emits_the_true_terminal_reject() {
    // The venue confirms the order never landed → the ONE case that legitimately becomes a terminal
    // OrderRejected (the wedged-adapter order really is gone).
    let (events, mut rx) = event_channel(16);
    let confirm: ConfirmFn = Arc::new(|order_client_id: OrderIdKey, _: &OrderSessions| {
        vec![venue_confirms_absent(order_client_id, 9)]
    });
    let mut client = actor(events, Some(confirm));
    client.confirm(key("gone-1"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderRejected(r) => {
            assert_eq!(r.order_client_id, key("gone-1"));
            // "submit timed out; venue confirms order absent", rendered from the error
            let absent = vike_bridge_core::refusals::RefusalBridgeCoreOrder::SubmitAbsent;
            assert!(absent.to_string().contains("venue confirms order absent"));
            assert_eq!(r.error.map(vike_errors::NestedError::written), absent.checked_error());
            assert!(r.error.is_some());
        }
        other => panic!("an absent order must confirm to OrderRejected, got {other:?}"),
    }
}

#[test]
fn confirm_forwards_a_filled_terminal_from_the_requery() {
    // A venue whose status re-query surfaces the terminal fill directly: the actor forwards WHATEVER
    // the re-query concludes onto the ingest lane verbatim — so an order the venue actually filled
    // yields the real OrderFilled terminal, never a synthesized reject.
    let (events, mut rx) = event_channel(16);
    let confirm: ConfirmFn = Arc::new(|order_client_id: OrderIdKey, sessions: &OrderSessions| {
        let text = sessions.render(order_client_id);
        let fill = FillEvent {
            trade_id: TradeId::prefixed("fill-", text.as_str()),
            order_client_id,
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            last_qty: 1.0,
            last_price: 100.0,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "taker".to_string().into(),
            timestamp: 3,
            mark_price: Some(100.0),
            position_side: vike_model::events::PositionSide::Both,
        };
        vec![Event::OrderFilled(OrderFilled { order_client_id, fill, timestamp: 3 })]
    });
    let mut client = actor(events, Some(confirm));
    client.confirm(key("filled-1"), &table()).unwrap();
    match recv_event(&mut rx) {
        Event::OrderFilled(w) => {
            assert_eq!(w.order_client_id, key("filled-1"));
            assert_eq!(w.fill.trade_id, "fill-filled-1");
        }
        other => panic!("a filled order's re-query must forward OrderFilled, got {other:?}"),
    }
}

#[test]
fn dropping_a_confirm_actor_tears_down_deterministically() {
    // The confirm worker + command thread must both join on Drop — a hang here means teardown is
    // broken (a `cargo test` timeout would fail this).
    let (events, _rx) = event_channel(16);
    let confirm: ConfirmFn = Arc::new(|order_client_id: OrderIdKey, _: &OrderSessions| {
        vec![venue_confirms_absent(order_client_id, 1)]
    });
    let mut client = actor(events, Some(confirm));
    client.confirm(key("c1"), &table()).unwrap();
    drop(client); // must return promptly
}
