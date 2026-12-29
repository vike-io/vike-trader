//! A fill the venue pushes BEFORE it answers the order must still reach the core AFTER
//! `OrderSubmitted` and `OrderAccepted` -- the CI box 2026-10-24, `trade position flatten deribit
//! ETH-PERPETUAL`: a market sell filled at the venue and the position went flat, but the engine's row
//! stayed `ACCEPTED filled 0` with `terminal event dropped on a live order (out-of-order) ...
//! status="INITIALIZED"`, and a held `OrphanLocalOrder` alert followed. The order socket had re-dialed
//! just before the order was sent (`order-WS failed its re-auth/liveness probe`).
//!
//! The scenario is built so that nothing depends on timing. The order socket is the local stand-in of
//! `crate::fake_deribit_websocket` (its first connection dies after the auth handshake, so the idle probe
//! fails and the transport re-dials before the order frame exists), and its `hook` runs the fill
//! pump's part -- the venue's `user.trades` frame through the real mapper -- strictly BEFORE the fake
//! answers `private/sell`. The exec thread is the real `run_loop` over the real `VenueRestDeribit`. The
//! events the core's lane received are then folded through a REAL `Engine`.
//!
//! Two wirings run the same scenario. `fenced` is the exec start's (`vike_deribit::execution`'s `run`):
//! `VenueRestOrderSubmitFence` on the exec thread, `SubmitFence::deliver` as the pump's sink. The control is what
//! v0.1.84 did: the bare `VenueRestDeribit`, the pump sending straight to the lane.
//!
//! The third test is the other producer: the audit-A3 reconnect replay, through the REAL pump and
//! supervisor, while the order's submit is still open (both sockets dropped by one blip).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use serde_json::json;
use vike_bridge_core::exec_actor::submit_fence::{SubmitFence, VenueRestOrderSubmitFence};
use vike_bridge_core::exec_actor::{ExecutionClientActorCommand, run_loop};
use vike_bridge_core::execution_drive::lifecycle_kinds;
use vike_deribit::execution::event_mapper::map_deribit_private;
use vike_deribit::execution::rest::VenueRestDeribit;
use vike_deribit::execution::resync::map_deribit_history;
use vike_deribit::execution::user_data::spawn_deribit_user_data_with_resync;
use vike_execution::testing::RecordingClient;
use vike_execution::{
    Account, BalanceMode, Engine, EventBusOutbox, EventHandler, Ingest, event_channel,
};
use vike_model::events::{Event, PositionSide};
use vike_model::{OrderRecord, OrderRequest, OrderStatus, OrderType, RiskLimits, now_ms};
use vike_risk::RiskGate;

use crate::fake_deribit_websocket::{FakeDeribit, SYMBOL, Session, transport_against};

/// The incident's order client id.
const ORDER_CLIENT_ID: &str = "25115f7a2";

/// The flatten of the incident: a reduce-only market SELL of the whole 10.
fn flatten() -> OrderRequest {
    OrderRequest {
        order_client_id: key(ORDER_CLIENT_ID),
        venue: vike_model::Venue::Deribit,
        symbol: crate::user(SYMBOL).into(),
        side: -1,
        qty: 10.0,
        order_type: OrderType::Market,
        reduce_only: true,
        timestamp: 1_700_000_000_000,
        ..Default::default()
    }
}

/// One filled-trade row of `order_client_id`: the shape of a `user.trades` push and of the history fetch alike.
fn fill_row(order_client_id: &str, trade_id: &str, timestamp: i64) -> serde_json::Value {
    json!({
        "label": order_client_id, "timestamp": timestamp, "state": "filled", "price": 50_000.0,
        "trade_id": trade_id, "direction": "sell", "instrument_name": SYMBOL,
        "amount": 10.0, "order_id": "146062", "fee": 0.001, "fee_currency": "BTC",
        "liquidity": "T",
    })
}

/// The venue's `user.trades` push for the filled flatten: the frame shape the real pump reads.
fn fill_frame() -> serde_json::Value {
    json!({"jsonrpc": "2.0", "method": "subscription", "params": {
        "channel": "user.trades.any.any.raw",
        "data": [fill_row(ORDER_CLIENT_ID, "t-flatten-1", 1_700_000_000_005i64)],
    }})
}

/// Run the scenario and return what the core's lane received, in order.
fn scenario(fenced: bool) -> Vec<Event> {
    // the process's test table, moved into the venue's thread, where the pushed fill is read
    let sessions = vike_order_sessions::test_support::table();
    let (events, mut rx) = event_channel(64);
    let fence = Arc::new(SubmitFence::new(events.clone()));

    // The pump's sink, as `spawn_deribit_user_data_with_resync` wires it (fenced) or as it was (not).
    let sink: Box<dyn Fn(Event) + Send + Sync> = if fenced {
        let fence = Arc::clone(&fence);
        Box::new(move |event| {
            fence.deliver(event);
        })
    } else {
        let events = events.clone();
        Box::new(move |event| {
            let _ = events.blocking_send(event);
        })
    };
    let pushed = Arc::clone(&sessions);
    let fake = FakeDeribit::spawn_with_hook(
        // the first connection dies right after its auth handshake: the order socket sits "dead
        // while idle", so the probe before the order fails and the transport re-dials
        vec![Session::CloseAfterAuth, Session::OkForever],
        Arc::new(move |method: &str, _params: &serde_json::Value| {
            if method == "private/sell" {
                for event in
                    map_deribit_private(&fill_frame(), vike_model::Venue::Deribit, SYMBOL, &pushed)
                {
                    sink(event);
                }
            }
        }),
    );
    let transport = transport_against(&fake).with_idle_probe_after(Duration::ZERO);
    let rest =
        VenueRestDeribit::new(transport, SYMBOL, vike_model::SymbolProperties::default(), "BTC")
            .with_order_sessions(Arc::clone(&sessions));

    let (commands, rx_commands) = std::sync::mpsc::channel();
    commands
        .send(ExecutionClientActorCommand::Submit(
            Box::new(flatten()),
            std::time::Instant::now(),
            Arc::clone(&sessions),
        ))
        .unwrap();
    commands.send(ExecutionClientActorCommand::Shutdown).unwrap();
    let never = Duration::from_secs(3600);
    if fenced {
        run_loop(
            &VenueRestOrderSubmitFence::new(&rest, &fence),
            &events,
            &rx_commands,
            Vec::<Event>::new,
            never,
        );
    } else {
        run_loop(&rest, &events, &rx_commands, Vec::<Event>::new, never);
    }

    assert_eq!(fake.connections(), 2, "the order socket re-dialed before the order was sent");
    assert_eq!(fake.methods(), vec!["private/sell".to_string()], "one order, never re-sent");
    let mut received = Vec::new();
    while let Ok(ingest) = rx.try_recv() {
        if let Ingest::Event(event) = ingest {
            received.push(event);
        }
    }
    received
}

/// An engine mounted on the instrument, holding the flatten as the core registers it (`Initialized`),
/// with `events` folded through it in arrival order.
fn fold(events: &[Event]) -> Engine<RecordingClient<OrderSessions>> {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Deribit, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Deribit,
        SYMBOL,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.registry.insert(key(ORDER_CLIENT_ID), OrderRecord::new(flatten()));
    let mut outbox = EventBusOutbox::default();
    for event in events {
        engine.on_event(event, &mut outbox);
    }
    engine
}

/// THE FIX. The fill reaches the pump before the order is answered, and the core still sees the
/// legal order -- so the order ends `Filled`, the engine refuses nothing, and the position is flat of
/// the sold 10.
#[test]
fn a_fill_pushed_before_the_order_is_answered_still_follows_the_answer() {
    let received = scenario(true);
    assert_eq!(
        lifecycle_kinds(&received),
        ["OrderSubmitted", "OrderAccepted", "Fill", "OrderFilled"]
    );

    let engine = fold(&received);
    let order = &engine.registry[&key(ORDER_CLIENT_ID)];
    assert_eq!(order.status, OrderStatus::Filled, "the venue-filled order is filled in the engine");
    assert_eq!(order.filled_qty, 10.0);
    assert_eq!(
        engine.closing_events_dropped_order_still_live, 0,
        "no terminal event refused on a live order"
    );
    assert_eq!(engine.position_size(PositionSide::Both), -10.0);
}

/// THE CONTROL: v0.1.84's wiring on the same scenario. It documents what the fence cures, and it is
/// what proves this harness CAN produce the inversion (a scenario that could not would let the test
/// above pass for the wrong reason). The event-order half is the point: the lane still carries the
/// inverted order. The engine half is the engine's second line of defence: it keeps the refused fill
/// and replays it when the ordinary `OrderSubmitted -> OrderAccepted` walk finds it kept, so the order
/// ends `Filled` (before that replay it rested `Accepted` with nothing filled, the incident of
/// 2026-10-24). The refusal itself is still counted, as it always was.
#[test]
fn without_the_fence_the_fill_overtakes_the_answer_and_the_engine_replays_it() {
    let received = scenario(false);
    assert_eq!(
        lifecycle_kinds(&received),
        ["Fill", "OrderFilled", "OrderSubmitted", "OrderAccepted"]
    );

    let engine = fold(&received);
    let order = &engine.registry[&key(ORDER_CLIENT_ID)];
    assert_eq!(order.status, OrderStatus::Filled, "the engine lands the kept fill at the accept");
    assert_eq!(order.filled_qty, 10.0);
    assert!(order.deferred_events.is_empty(), "nothing is left kept");
    assert_eq!(
        engine.closing_events_dropped_order_still_live, 1,
        "the refusal before the accept is still counted"
    );
    assert_eq!(
        engine.position_size(PositionSide::Both),
        -10.0,
        "and the account was right throughout"
    );
}

/// THE REPLAY'S DOOR. One network blip kills BOTH sockets: the order socket re-dials inside the
/// submit, and the fill socket re-opens, which bumps the generation the audit-A3 resync supervisor
/// watches; it replays the account's recent history one settle later, and that history already holds
/// the fill of the order whose submit is STILL OPEN. Nothing here is a stand-in for the replay's
/// path: the fill socket is the real `spawn_deribit_user_data_with_resync` against a local venue that
/// closes its first connection right after the subscribe ack, so the real supervisor calls the fetch
/// closure and emits what comes back.
///
/// No timing decides the order. The order venue holds its answer to `private/sell` until the test
/// opens a gate, and the test opens it only after a PROBE event -- the last row of the very batch
/// the replay returned, for another order, which no fence holds -- has reached the lane: so every
/// other row of that batch has been sent or held by then, and the exec thread has not yet seen its
/// answer. Without the fence's `hold` on the replay the in-flight order's fill is already on the
/// lane at that point and the order of events is the incident's.
#[test]
fn a_reconnect_replay_that_returns_the_in_flight_orders_fill_still_follows_the_answer() {
    // the process's test table, moved into the pump's and the replay's threads
    let sessions = vike_order_sessions::test_support::table();
    const PROBE: &str = "replay-probe";
    let (events, mut rx) = event_channel(64);
    let fence = Arc::new(SubmitFence::new(events.clone()));

    // The order venue: the first connection dies after auth (the transport re-dials before the order
    // is sent), and the answer to the order waits for `gate`.
    let (in_flight_tx, in_flight_rx) = std::sync::mpsc::channel::<()>();
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let (in_flight_tx, gate_rx) = (Mutex::new(in_flight_tx), Mutex::new(gate_rx));
    let gate_opened_in_time = Arc::new(AtomicBool::new(false));
    let order_venue = FakeDeribit::spawn_with_hook(
        vec![Session::CloseAfterAuth, Session::OkForever],
        Arc::new({
            let gate_opened_in_time = Arc::clone(&gate_opened_in_time);
            move |method: &str, _params: &serde_json::Value| {
                if method == "private/sell" {
                    let _ = in_flight_tx.lock().unwrap().send(());
                    // under the transport's own 10 s reply wait, so the submit stays one plain round trip
                    let opened = gate_rx.lock().unwrap().recv_timeout(Duration::from_secs(9));
                    gate_opened_in_time.store(opened.is_ok(), Ordering::SeqCst);
                }
            }
        }),
    );
    // The fill-stream venue: closes its first connection right after the subscribe acks (two calls:
    // the fills' and the stops' `user.orders`), so the pump re-opens (bumping the generation) and the
    // supervisor replays once.
    let fill_venue = FakeDeribit::spawn(vec![Session::OkThenClose(2), Session::OkForever]);

    let mut replayed = false;
    let replayed_in = Arc::clone(&sessions);
    let feed = spawn_deribit_user_data_with_resync(
        fill_venue.url.clone(),
        "client-id".to_string(),
        "client-secret".to_string(),
        SYMBOL.to_string(),
        events.clone(),
        Arc::clone(&fence),
        Arc::clone(&sessions),
        move || {
            if std::mem::replace(&mut replayed, true) {
                return Vec::new();
            }
            // the replay runs while the submit is open: wait until the venue has the order
            in_flight_rx
                .recv_timeout(Duration::from_secs(10))
                .expect("the order never reached the venue");
            let trades = json!([
                fill_row(ORDER_CLIENT_ID, "t-flatten-1", now_ms()),
                fill_row(PROBE, "t-probe-1", now_ms())
            ]);
            map_deribit_history(
                &json!([]),
                &trades,
                vike_model::Venue::Deribit,
                SYMBOL,
                &replayed_in,
            )
        },
    );

    // The exec thread: the real `run_loop` over the real `VenueRestDeribit`, the order socket stale.
    let transport = transport_against(&order_venue).with_idle_probe_after(Duration::ZERO);
    let rest =
        VenueRestDeribit::new(transport, SYMBOL, vike_model::SymbolProperties::default(), "BTC")
            .with_order_sessions(Arc::clone(&sessions));
    let (commands, rx_commands) = std::sync::mpsc::channel();
    commands
        .send(ExecutionClientActorCommand::Submit(
            Box::new(flatten()),
            std::time::Instant::now(),
            Arc::clone(&sessions),
        ))
        .unwrap();
    let exec = {
        let (events, fence) = (events.clone(), Arc::clone(&fence));
        std::thread::spawn(move || {
            let never = Duration::from_secs(3600);
            run_loop(
                &VenueRestOrderSubmitFence::new(&rest, &fence),
                &events,
                &rx_commands,
                Vec::<Event>::new,
                never,
            );
        })
    };

    // Wait (on a positive condition only) for the PROBE to reach the lane, then let the venue answer.
    let mut received: Vec<Event> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !received.iter().any(|e| matches!(e, Event::Fill(f) if f.order_client_id == key(PROBE))) {
        assert!(Instant::now() < deadline, "the reconnect replay never reached the lane");
        match rx.try_recv() {
            Ok(Ingest::Event(event)) => received.push(event),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    gate_tx.send(()).unwrap();
    commands.send(ExecutionClientActorCommand::Shutdown).unwrap();
    exec.join().unwrap();
    while let Ok(ingest) = rx.try_recv() {
        if let Ingest::Event(event) = ingest {
            received.push(event);
        }
    }
    feed.shutdown().unwrap();

    assert!(gate_opened_in_time.load(Ordering::SeqCst), "the venue answered before the replay ran");
    assert_eq!(
        order_venue.connections(),
        2,
        "the order socket re-dialed before the order was sent"
    );
    assert_eq!(
        fill_venue.connections(),
        2,
        "the fill socket re-opened, which is what fires the replay"
    );
    assert_eq!(order_venue.methods(), vec!["private/sell".to_string()], "one order, never re-sent");

    let mine: Vec<Event> = received
        .into_iter()
        .filter(|e| e.order_client_id().is_some_and(|id| *id == key(ORDER_CLIENT_ID)))
        .collect();
    assert_eq!(lifecycle_kinds(&mine), ["OrderSubmitted", "OrderAccepted", "Fill", "OrderFilled"]);
    let engine = fold(&mine);
    assert_eq!(engine.registry[&key(ORDER_CLIENT_ID)].status, OrderStatus::Filled);
    assert_eq!(
        engine.closing_events_dropped_order_still_live, 0,
        "no terminal event refused on a live order"
    );
}
