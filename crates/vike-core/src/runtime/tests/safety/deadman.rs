//! Runtime wiring tests for the dead-man's switch (auto cancel-on-disconnect) — the on-`CoreThread`
//! half of the feature (the pure trip logic is unit-tested in [`super::deadman`]). Drives a
//! synchronous `CoreThread` (no OS thread) with a `RecordingClient` so we can observe exactly which
//! cancels the trip issued, feeding the freshness clock and the boundary sweep by hand (injected
//! timestamps — zero wall-clock sleeps). Covers: (a) OFF-by-default never trips, (b/c) a trip after
//! the timeout cancels every open order, (d) recovery re-arms for a second outage, and (e)
//! `CancelAllAndHalt` engages the HALT sentinel + the in-process halt.

use super::*;
use vike_execution::testing::RecordingClient;
use vike_model::DeadManAction;
use vike_model::OrderRequest;
use vike_model::TradingState;
use vike_model::test_support::key;

// `core_with` is the runtime's shared white-box builder (a synchronous `CoreThread<RecordingClient>`
// over a caller-supplied `CoreConfig`), which is what lets these tests pre-set `config.deadman`.
use crate::runtime::test_support::core_with;

fn deadman_config(
    ms: u64,
    action: DeadManAction,
    halt_file: Option<std::path::PathBuf>,
) -> CoreConfig {
    CoreConfig {
        deadman: Some(DeadManSilenceConfig {
            timeout: std::time::Duration::from_millis(ms),
            action,
            halt_file,
        }),
        ..Default::default()
    }
}

/// Submit a resting market order under `order_client_id` through the ONE order-write path; it registers live
/// (RecordingClient never acks, so it stays in a non-terminal, cancelable state).
fn submit(c: &mut CoreThread<RecordingClient>, order_client_id: &str) {
    c.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key(order_client_id),
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        })),
        0,
    );
}

// (a) OFF by default: no config ⇒ no state machine, and a sweep at any time is a complete no-op.
#[test]
fn disabled_by_default_never_trips() {
    let mut c = core_with(CoreConfig::default());
    assert!(c.cold.deadman.is_none(), "default config builds no dead-man state machine");
    submit(&mut c, "c1");
    // even called directly, the sweep does nothing when the feature is off
    c.sweep_deadman(1_000_000_000);
    assert!(c.hot.engine.client.cancels.is_empty(), "disabled switch must never cancel anything");
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "disabled switch must never halt");
}

// (b)+(c) trips after the timeout of no data and cancels ALL open orders. CancelAll leaves trading
// state untouched.
#[test]
fn trips_after_timeout_and_cancels_all_open_orders() {
    let mut c = core_with(deadman_config(1000, DeadManAction::CancelAll, None));
    submit(&mut c, "c1");
    submit(&mut c, "c2");
    c.cold.deadman.get_mut().unwrap().observe(0); // one live data frame at t=0

    // still fresh — no trip, no cancels
    c.sweep_deadman(500);
    assert!(c.hot.engine.client.cancels.is_empty(), "fresh feed must not trip");

    // silent past the timeout — TRIP: every resting order is cancelled
    c.sweep_deadman(2000);
    let mut cancelled = c.hot.engine.client.cancels.clone();
    cancelled.sort();
    assert_eq!(cancelled, vec!["c1".to_string(), "c2".to_string()], "trip cancels all open orders");
    assert_eq!(c.hot.engine.trading_state, TradingState::Active, "CancelAll does not engage HALT");

    // trips exactly once per outage — a later still-silent tick issues no further cancels
    c.sweep_deadman(3000);
    assert_eq!(c.hot.engine.client.cancels.len(), 2, "no re-fire within the same outage");
}

// (d) recovery re-arms: a fresh frame clears the latch, and a SECOND outage trips again.
#[test]
fn recovery_re_arms_for_a_second_outage() {
    let mut c = core_with(deadman_config(1000, DeadManAction::CancelAll, None));
    submit(&mut c, "c1");
    c.cold.deadman.get_mut().unwrap().observe(0);

    c.sweep_deadman(2000); // first outage trips
    assert_eq!(c.hot.engine.client.cancels.len(), 1, "first outage cancels the resting order");

    // fresh data resumes → recovery re-arms (no trip on the fresh tick)
    c.cold.deadman.get_mut().unwrap().observe(3000);
    c.sweep_deadman(3000);
    assert_eq!(c.hot.engine.client.cancels.len(), 1, "recovery tick issues no cancel");

    // a NEW outage after recovery trips again (the order is still live — RecordingClient never
    // terminalized it — so it is cancelled a second time)
    c.sweep_deadman(4001);
    assert_eq!(c.hot.engine.client.cancels.len(), 2, "second outage trips again after re-arm");
}

// (e) CancelAllAndHalt cancels AND engages HALT: the in-process trading_state flips to Halted on the
// engine AND the cross-process HALT sentinel file is written.
#[test]
fn cancel_all_and_halt_engages_the_sentinel() {
    // `Scratch`, not `env::temp_dir()`, for the reason `link_deadman_tests`' halt test gives: this
    // used to remove its sentinel on the happy path only and leak it on every failing run. The guard
    // owns the root on every path, and `reserved` leaves the sentinel for the trip to create.
    let scratch = crate::scratch::Scratch::reserved("deadman-halt");
    let path = scratch.path().to_path_buf();
    assert!(!path.exists());

    let mut c =
        core_with(deadman_config(1000, DeadManAction::CancelAllAndHalt, Some(path.clone())));
    submit(&mut c, "c1");
    c.cold.deadman.get_mut().unwrap().observe(0);

    c.sweep_deadman(2000); // TRIP
    assert_eq!(
        c.hot.engine.client.cancels,
        vec!["c1".to_string()],
        "halt trip still cancels first"
    );
    assert_eq!(
        c.hot.engine.trading_state,
        TradingState::Halted,
        "in-process RiskGate halt engaged"
    );
    assert!(path.exists(), "the cross-process HALT sentinel file was written");
}

// (f) A trade-link transition is NOT liveness. `Ingest::TradeLink` is a transport fact about this
// process's own connection; if it advanced the freshness the silence switch watches, a dead feed
// behind a flapping link would read as a live one. Observed over the REAL dispatch arm: with no
// data ever observed the switch cannot trip, so a trip after an `ExecLink` alone means the arm
// counted it as data.
#[test]
fn an_execution_link_transition_is_not_a_liveness_observation() {
    let mut config = deadman_config(1000, DeadManAction::CancelAll, None);
    config.clock = Box::new(|| 100i64);
    let mut c = core_with(config);
    submit(&mut c, "c1");
    for up in [false, true] {
        c.dispatch(Ingest::TradeLink(Box::new(vike_execution::TradeLinkUpdate {
            route_key: vike_execution::testing::account_key("sim"),
            venue: vike_model::Venue::Sim,
            up,
            at_timestamp_ms: 100,
        })));
    }
    c.sweep_deadman(50_000);
    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "an ExecLink must not stand in for a data frame: the silence switch tripped on it"
    );
    // ...while a real venue event through the same dispatch DOES arm the freshness (the control).
    c.dispatch(Ingest::Event(vike_model::events::Event::OrderSubmitted(
        vike_model::events::OrderSubmitted { order_client_id: key("c1"), timestamp: 100 },
    )));
    c.sweep_deadman(50_000);
    assert_eq!(c.hot.engine.client.cancels, vec!["c1".to_string()], "a venue event is liveness");
}
