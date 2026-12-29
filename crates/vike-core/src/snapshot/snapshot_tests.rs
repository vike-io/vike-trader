use super::*;
use vike_execution::MarkSource;
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, PositionEntry};
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::events::PositionSide;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_risk::RiskGate;

#[path = "snapshot_tests/admitted_symbols.rs"]
#[cfg(test)]
mod admitted_symbols;

#[path = "snapshot_tests/armed_margin_gate.rs"]
#[cfg(test)]
mod armed_margin_gate;

#[path = "snapshot_tests/margin.rs"]
#[cfg(test)]
mod margin;

#[path = "snapshot_tests/mounts.rs"]
#[cfg(test)]
mod mounts;

#[path = "snapshot_tests/orders.rs"]
#[cfg(test)]
mod orders;

#[path = "snapshot_tests/venue_block.rs"]
#[cfg(test)]
mod venue_block;

/// One-position engine: venue "binance", symbol "BTC", long 1 @ 100, Delta mode, no
/// board prices/marks (mirrors vike-execution's `resolve_equity.rs` integration-test convention).
fn engine_with_position() -> Engine<RecordingClient<OrderSessions>> {
    let mut e = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTC",
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"), PositionSide::Long),
        PositionEntry { size: 1.0, average_price: 100.0, ..Default::default() },
    );
    e
}

/// `build` over `primary` plus `extras` at seed `seed` and maintenance rate `mm_rate`, every other input
/// empty (no mounts, no recon, no portfolio history) — the one spelling of the fourteen-argument call
/// these suites share, `account_fields_tests`' `build_of` included.
pub(super) fn build_with(
    primary: &Engine<RecordingClient<OrderSessions>>,
    extras: &[(f64, Engine<RecordingClient<OrderSessions>>)],
    seed: f64,
    mm_rate: f64,
) -> CoreSnapshot {
    build(
        1,
        primary,
        extras,
        seed,
        PriceBoardConfig::default(),
        mm_rate,
        &std::collections::VecDeque::new(),
        &indexmap::IndexMap::new(),
        std::sync::Arc::new([]),
        &None,
        ReconcileBlock::default(),
        Vec::new(),
        &mut OrderWindows::default(),
    )
}

/// [`build_with`] one engine at the default maintenance rate.
fn build_snap(e: &Engine<RecordingClient<OrderSessions>>, seed: f64) -> CoreSnapshot {
    build_with(e, &[], seed, vike_model::MarginCallConfig::default().maintenance_margin_requirement)
}

fn build_snapshot_with_quote_only_position() -> CoreSnapshot {
    let mut e = engine_with_position();
    // bid/ask on the board, NO mark -> resolver falls through to the side-appropriate quote
    e.price_board.set_quote(
        vike_model::InstrumentKey::new(vike_model::Venue::Binance, "BTC"),
        104.0,
        106.0,
        1,
    );
    build_snap(&e, 1_000.0)
}

fn build_snapshot_no_feed_and_legacy() -> (CoreSnapshot, f64) {
    let e = engine_with_position();
    let legacy_equity_total = e.account.equity_all(1_000.0);
    (build_snap(&e, 1_000.0), legacy_equity_total)
}

/// An engine on binance/BTC under `limits`. The snapshot's margin gate is armed when
/// `initial_margin_requirement` is set or `initial_margin_by_symbol` holds any row (`margin_figures`' `margin_on`).
fn engine_with_limits(limits: RiskLimits) -> Engine<RecordingClient<OrderSessions>> {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(limits),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTC",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine
}

/// A global initial-margin rate `initial_margin`: the gate armed for every symbol.
fn armed(initial_margin: f64) -> RiskLimits {
    RiskLimits { initial_margin_requirement: Some(initial_margin), ..RiskLimits::new() }
}

/// Hold `entry` on binance `symbol` (keyed LONG).
fn hold(e: &mut Engine<RecordingClient<OrderSessions>>, symbol: &str, entry: PositionEntry) {
    e.account.positions.insert(
        (vike_model::InstrumentKey::new(vike_model::Venue::Binance, symbol), PositionSide::Long),
        entry,
    );
}

/// `build` at an explicit maintenance rate. The liq-badge tests pass `0.5` so that every expected
/// badge is exact binary arithmetic (`1 − mm = 0.5`): a rate chosen for the arithmetic, not a
/// realistic one.
fn build_at_mm(
    e: &Engine<RecordingClient<OrderSessions>>,
    seed: f64,
    mm_rate: f64,
) -> CoreSnapshot {
    build_with(e, &[], seed, mm_rate)
}
