//! The two SHARED bridge-core replay lanes, folded through a REAL `Engine`, proving the
//! money-side dedup holds **at the `Account`**.
//!
//! `vike_execution::Account::apply_fill` moves money (`balance -= commission`, `commissions_paid +=`, the
//! position fold, `realized_pnl +=`) and is not safe to run twice for one venue execution, and the
//! two SHARED paths that re-deliver an already-folded fill both live in this crate:
//!
//!   1. [`vike_bridge_core::exec_actor::run_loop`]'s **gap sentinel**, which calls a venue `resync`
//!      closure replaying a window of venue history (`allOrders`+`userTrades` on binance/aster,
//!      `/v5/order/history`+`/v5/execution/list` on bybit, `orders-history`+`fills-history` on okx,
//!      the deribit pair) — every one of them bounded by a ROW COUNT and by no time at all.
//!   2. [`vike_bridge_core::websocket_session::user::run_user_resync`]'s **reconnect replay**, which re-fetches
//!      and re-emits history on every session-gen bump.
//!
//! Both are venue-agnostic, both re-emit fills the fold has already seen (the sentinel each fill once since
//! 2026-11-25, `ReplayedFills`, but that copy can follow the stream's), and neither can see the
//! guard it depends on. The tests below drive the REAL loop (no network, no venue) into a REAL
//! engine and assert two things per lane: the equity delta of the replay is **bitwise zero**, and the
//! refusal was made by `Account` itself (`Account::duplicate_fills_refused`). The second assertion
//! pins the guard's LOCATION: the equity assertion alone also passes with the check one type up, in
//! `Engine`, where every caller would have to remember it.
//!
//! ⚠ Scope: these lanes are guarded WITHIN a process lifetime. A fresh process starts with an empty
//! in-memory ledger; the history that predates it is cut by each lane's spawn-time floor (`run_loop`
//! samples its own; `run_user_resync` takes `spawn_ms`), not by anything this file proves.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use vike_model::Venue;
use vike_model::orders::client_id::with_order_table;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, table};

use vike_bridge_core::exec_actor::{ExecutionClientActorCommand, run_loop};
use vike_bridge_core::refusals::VenueFailure;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::websocket_session::user::run_user_resync;
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, BalanceMode, Engine, EventBusOutbox, EventHandler, event_channel};
use vike_model::OrderRequest;
use vike_model::RiskLimits;
use vike_model::events::{Event, FillEvent, OrderAccepted, OrderSubmitted};
use vike_risk::RiskGate;

const VENUE: Venue = Venue::Binance;
const SYMBOL: &str = "BTCUSDT";

/// How long a cross-thread handshake may take before a test declares failure. Every use sits in a
/// poll-until-success loop, so this bounds only how long a genuinely broken test takes to fail.
const DEADLINE: Duration = Duration::from_secs(5);

/// One venue execution. `ts` is a venue timestamp, which `run_loop`'s pre-spawn floor reads.
fn fill(trade_id: &str, qty: f64, px: f64, comm: f64, ts: i64) -> FillEvent {
    FillEvent {
        trade_id: vike_model::events::TradeId::new(trade_id).expect("test ids are non-empty"),
        order_client_id: key("c1"),
        venue: VENUE,
        symbol: SYMBOL.into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: comm,
        commission_asset: vike_model::Asset::from_word("USDT"),
        liquidity_side: "taker".into(),
        timestamp: ts,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }
}

/// A real engine over a real `Account`, with the fill's order pre-registered so the fold admits it.
fn engine() -> Engine<RecordingClient<OrderSessions>> {
    Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        SYMBOL,
    )
}

/// Fold a stream into the engine and report `(equity_delta_bits_moved, refusals_added)`.
fn fold(engine: &mut Engine<RecordingClient<OrderSessions>>, events: &[Event]) -> (bool, u64) {
    let mut outbox = EventBusOutbox::default();
    let equity_before = engine.account.equity_all(10_000.0);
    let refused_before = engine.account.duplicate_fills_refused;
    for event in events {
        engine.on_event(event, &mut outbox);
    }
    (
        engine.account.equity_all(10_000.0).to_bits() != equity_before.to_bits(),
        engine.account.duplicate_fills_refused - refused_before,
    )
}

// ---- LANE 1: `exec_actor::run_loop`'s gap sentinel ----------------------------------------------

/// A `VenueRest` double whose `submit_order` reports the order accepted and nothing else. The FILLS
/// arrive through the sentinel's `resync` closure, exactly as they do for the real crypto venues.
struct SubmitOnly;

impl VenueRest for SubmitOnly {
    fn submit_order(&self, request: &OrderRequest, _: &OrderSessions) -> Vec<Event> {
        vec![
            Event::OrderSubmitted(OrderSubmitted {
                order_client_id: request.order_client_id,
                timestamp: request.timestamp,
            }),
            Event::OrderAccepted(OrderAccepted {
                order_client_id: request.order_client_id,
                venue_order_id: Some("v1".into()),
                timestamp: request.timestamp,
            }),
        ]
    }

    fn cancel_order_typed(
        &self,
        _: vike_model::orders::client_id::OrderIdKey,
        _: &OrderSessions,
    ) -> Result<vike_bridge_core::rest::OrderCancelAck, VenueFailure> {
        Ok(vike_bridge_core::rest::OrderCancelAck::Canceled)
    }
}

/// Drive the REAL `run_loop` through ONE submit and let its gap sentinel fire twice, with the venue
/// `resync` closure returning the SAME row-count-bounded history window both times — which is exactly
/// what `userTrades`/`/v5/execution/list`/`fills-history` do, since no venue closure passes a start
/// time. Returns everything that reached the ingest lane.
fn run_loop_with_a_repeating_history_window(
    history: impl Fn() -> Vec<Event> + Send + 'static,
) -> Vec<Event> {
    let (events, mut rx) = event_channel(64);
    let (tx, command_rx) = mpsc::channel::<ExecutionClientActorCommand>();
    let passes = Arc::new(AtomicU64::new(0));

    let passes_t = passes.clone();
    let loop_thread = std::thread::spawn(move || {
        run_loop(
            &SubmitOnly,
            &events,
            &command_rx,
            move || {
                passes_t.fetch_add(1, Ordering::Relaxed);
                history()
            },
            Duration::from_millis(5),
        );
    });

    // The id is read in the process's test table, the one `fill` keys its order in.
    let req: OrderRequest = with_order_table(&table(), || {
        serde_json::from_value(serde_json::json!({
            "order_client_id": "c1", "venue": VENUE.word(), "symbol": SYMBOL,
            "side": 1, "qty": 1.0, "order_type": "limit", "price": 100.0
        }))
    })
    .unwrap();
    tx.send(ExecutionClientActorCommand::Submit(Box::new(req.clone()), Instant::now(), table()))
        .unwrap();

    // Wait for the sentinel to fire, then poke it again (a submit re-arms it) and wait once more.
    let deadline = Instant::now() + DEADLINE;
    while passes.load(Ordering::Relaxed) < 1 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    tx.send(ExecutionClientActorCommand::Submit(Box::new(req), Instant::now(), table())).unwrap();
    while passes.load(Ordering::Relaxed) < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(passes.load(Ordering::Relaxed) >= 2, "the gap sentinel must have fired twice");

    tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    loop_thread.join().unwrap();

    // A keyed send counts as its event (plan D's N5″-3).
    vike_bridge_core::execution_drive::drain_ready(|| rx.try_recv().ok())
}

/// LANE 1. The sentinel's history window lists the same execution on every pass and the loop sends it
/// ONCE (`ReplayedFills`: bybit#DEMO, 2026-11-25, one fill sent 65 times); a copy that still arrives
/// (the stream's own) is refused by the `Account`, and moves equity by bitwise zero.
#[test]
fn the_gap_sentinels_repeating_history_window_folds_once_at_the_account() {
    // The row's `ts` must be POST-spawn or the spawn-time floor removes it before the ledger ever
    // sees it, and this test would then measure that floor instead of the dedup (which is what the
    // sibling test below is for). So the ts is stamped LAZILY, on the sentinel's FIRST pass — also
    // the realistic shape: a venue history row for an order this process placed carries a venue
    // time after the exec thread came up, and every later pass replays that SAME fixed row.
    let stamped: Arc<std::sync::OnceLock<i64>> = Arc::new(std::sync::OnceLock::new());
    // Keyed here, on the test thread: the history closure runs on the loop's.
    let row = fill("hist-1", 2.0, 100.0, 0.5, 0);
    let stream = run_loop_with_a_repeating_history_window(move || {
        let ts = *stamped.get_or_init(vike_model::now_ms);
        vec![Event::Fill(FillEvent { timestamp: ts, ..row.clone() })]
    });

    let fills: Vec<&Event> = stream.iter().filter(|e| matches!(e, Event::Fill(_))).collect();
    assert_eq!(
        fills.len(),
        1,
        "two passes listed the row and the sentinel sent it once: {fills:?}"
    );

    let mut engine_under_test = engine();
    let (moved, refused) = fold(&mut engine_under_test, &stream);
    assert!(moved, "the FIRST copy of a real fill must move equity");
    assert_eq!(refused, 0, "nothing else reached the fold");
    let (moved, refused) = fold(&mut engine_under_test, &stream);
    assert!(!moved, "a second copy moves equity by bitwise zero");
    assert_eq!(refused, 1, "and it is refused BY THE ACCOUNT");
    assert_eq!(
        engine_under_test.account.positions[&(
            vike_model::InstrumentKey::new(VENUE, SYMBOL),
            vike_model::events::PositionSide::Both
        )]
            .size,
        2.0,
        "position is ONE fill's worth, whatever the sentinel replayed"
    );
    assert_eq!(
        engine_under_test.account.balance.to_bits(),
        (-0.5_f64).to_bits(),
        "ONE commission, not N"
    );
    assert_eq!(
        engine_under_test.account.colliding_fills_refused, 0,
        "identical re-deliveries, not collisions"
    );
}

/// LANE 1, second guarantee — `run_loop`'s spawn-time floor. A history row stamped
/// BEFORE this loop's spawn belongs to a previous session and never reaches the lane at all, so it
/// cannot even become a dedup question. The two guards are independent and this pins that: the floor
/// stops PRE-START history, the account ledger stops WITHIN-SESSION replays.
#[test]
fn a_pre_spawn_history_row_never_reaches_the_account_at_all() {
    // epoch+1ms: unambiguously before this process
    let ancient = Event::Fill(fill("ancient-1", 2.0, 100.0, 0.5, 1));
    let stream = run_loop_with_a_repeating_history_window(move || vec![ancient.clone()]);
    assert!(
        !stream.iter().any(|e| matches!(e, Event::Fill(_))),
        "a pre-spawn fill must be floored by run_loop, never emitted: {stream:?}"
    );

    let mut engine_under_test = engine();
    let (moved, refused) = fold(&mut engine_under_test, &stream);
    assert!(!moved, "no fill reached the fold, so equity cannot have moved");
    assert_eq!(refused, 0, "and nothing needed refusing — the floor is upstream of the ledger");
}

// ---- LANE 2: `user_data::run_user_resync`'s reconnect replay ------------------------------

/// Drive the REAL `run_user_resync` across `reconnects` session-gen bumps, with the venue
/// `fetch_and_map` closure returning the same history both times (no watermark exists on this lane —
/// that is the point). Returns everything it emitted, in order.
fn resync_across_reconnects(history: Vec<Event>, reconnects: u64) -> Vec<Event> {
    let generation = Arc::new(AtomicU64::new(0));
    let weak = Arc::downgrade(&generation);
    let stop = Arc::new(AtomicBool::new(false));
    let fetches = Arc::new(AtomicU64::new(0));
    let emitted = Arc::new(std::sync::Mutex::new(Vec::<Event>::new()));

    let (stop_t, fetches_t, emitted_t) = (stop.clone(), fetches.clone(), emitted.clone());
    let handle = std::thread::spawn(move || {
        run_user_resync(
            weak,
            0,
            // ⚠ `spawn_ms = 0` = NO pre-spawn floor, deliberately: this test proves the ACCOUNT
            // refuses the duplicate on its own. With a floor armed the replayed fills would never
            // reach the ledger and the test would pass for the wrong reason.
            0,
            &stop_t,
            Duration::from_millis(1),
            Duration::from_millis(2), // tiny settle so the test is fast
            None,                     // one replay per reconnect
            || true,                  // no request budget: the replay is admitted
            || {
                fetches_t.fetch_add(1, Ordering::Relaxed);
                history.clone()
            },
            |event| {
                emitted_t.lock().unwrap().push(event);
                true
            },
            None,
        );
    });

    let deadline = Instant::now() + DEADLINE;
    for n in 1..=reconnects {
        generation.fetch_add(1, Ordering::Relaxed); // a reconnect: the pump bumps the session gen
        while fetches.load(Ordering::Relaxed) < n && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    assert_eq!(
        fetches.load(Ordering::Relaxed),
        reconnects,
        "the supervisor must have replayed once per reconnect"
    );

    stop.store(true, Ordering::Relaxed);
    drop(generation);
    handle.join().unwrap();

    emitted.lock().unwrap().clone()
}

/// LANE 2. Three reconnects, one history window with no watermark: the same execution is re-emitted
/// three times and the `Account` folds it once. The helper disables this lane's spawn-time floor
/// (`spawn_ms = 0`), so the account ledger is the ONLY thing standing between it and a
/// triple-counted commission.
#[test]
fn the_resync_supervisors_reconnect_replay_folds_once_at_the_account() {
    let stream =
        resync_across_reconnects(vec![Event::Fill(fill("resync-1", 2.0, 100.0, 0.5, 1_000))], 3);

    let fills = stream.iter().filter(|e| matches!(e, Event::Fill(_))).count();
    assert_eq!(fills, 3, "one replay per reconnect, no watermark on this lane: {stream:?}");

    let mut engine_under_test = engine();
    let (moved, refused) = fold(&mut engine_under_test, &stream);
    assert!(moved, "the first copy is a real fill");
    assert_eq!(refused, 2, "the other two must be refused BY THE ACCOUNT");
    assert_eq!(
        engine_under_test.account.positions[&(
            vike_model::InstrumentKey::new(VENUE, SYMBOL),
            vike_model::events::PositionSide::Both
        )]
            .size,
        2.0,
        "three replays, ONE fill's worth of position"
    );
    assert_eq!(
        engine_under_test.account.balance.to_bits(),
        (-0.5_f64).to_bits(),
        "and ONE commission — a triple-count would read -1.5"
    );
    assert_eq!(engine_under_test.account.commissions_paid.to_bits(), 0.5_f64.to_bits());
}

/// LANE 2, the invariant stated as an equity delta over a MIXED window — the shape a real reconnect
/// produces: rows the fold has already seen alongside a genuinely new one that executed while the
/// socket was down. The new fill must land; the replayed ones must move equity by bitwise zero.
#[test]
fn a_mixed_replay_window_lands_only_the_genuinely_new_fill() {
    let already_folded = Event::Fill(fill("resync-1", 2.0, 100.0, 0.5, 1_000));
    let executed_while_down = Event::Fill(fill("resync-2", 3.0, 101.0, 0.7, 2_000));

    let mut engine_under_test = engine();
    // Session 1 folded the first fill.
    let (moved, _) = fold(&mut engine_under_test, std::slice::from_ref(&already_folded));
    assert!(moved);
    let equity_after_session_1 = engine_under_test.account.equity_all(10_000.0);

    // Reconnect: the supervisor replays BOTH rows (no watermark), twice over two reconnects.
    let stream = resync_across_reconnects(vec![already_folded, executed_while_down.clone()], 2);
    let (moved, refused) = fold(&mut engine_under_test, &stream);

    assert!(moved, "the gap fill is REAL and must land — a dedup must never swallow it");
    assert_eq!(refused, 3, "2 replays of resync-1 + 1 replay of resync-2");
    assert_eq!(
        engine_under_test.account.positions[&(
            vike_model::InstrumentKey::new(VENUE, SYMBOL),
            vike_model::events::PositionSide::Both
        )]
            .size,
        5.0,
        "2.0 + 3.0, each folded exactly once"
    );

    // And a THIRD reconnect, now that both are folded, moves equity by exactly nothing.
    let equity_before = engine_under_test.account.equity_all(10_000.0);
    assert_ne!(
        equity_before.to_bits(),
        equity_after_session_1.to_bits(),
        "sanity: the gap fill did change equity"
    );
    let stream = resync_across_reconnects(
        vec![Event::Fill(fill("resync-1", 2.0, 100.0, 0.5, 1_000)), executed_while_down],
        1,
    );
    let (moved, refused) = fold(&mut engine_under_test, &stream);
    assert!(!moved, "a fully-replayed window must move equity by BITWISE ZERO");
    assert_eq!(refused, 2, "both rows refused at the account");
}
