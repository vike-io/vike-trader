//! A journaled statement of the MOUNTED symbol's grid alone replays deterministically (decision 0337).
//!
//! The mount's grid follows the venue's by the existing `Command::AdmitSymbol` record, written again with the new grid
//! and nothing else (`SymbolAdmission::mount_grid`). The record carries the grid, so `replay_offline` re-pumps the tail
//! through a real core, rounds the order after it on the new tick and lot as the live run did, and fences the
//! reproduced `state_hash` against the source's last `Snapshot`, on either side of the replay base. A journal written
//! before decision 0337 holds only the older shapes of a mounted admission (a grid beside a mark, a unit, a rate or a
//! margin rate), which take no grid: it replays with the mount's grid as it was.

use crate::scratch::Scratch;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use vike_core::{CoreConfig, JournalConfig, spawn_core};
use vike_execution::SymbolAdmission;
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, BalanceMode, Command, Engine};
use vike_journal::JournalFileConfig;
use vike_model::OrderIntent;
use vike_model::{Clock, OrderRequest, RiskLimits, SymbolGrid};
use vike_risk::RiskGate;

use crate::kit::events::sim_bare_fill;

const MOUNTED: &str = "BTCUSDT";

/// The venue's new, coarser grid of the mount.
fn coarser() -> SymbolGrid {
    SymbolGrid { tick_size: Some(0.5), lot_size: Some(0.01), ..SymbolGrid::default() }
}

/// The grid-alone statement, or (`older`) the same grid beside a mark: the shape an older producer wrote, which takes
/// no grid.
fn statement(older: bool) -> Command {
    let mut a = SymbolAdmission::mount_grid(
        vike_execution::testing::account_key("sim"),
        MOUNTED,
        coarser(),
    );
    if older {
        a.initial_mark = Some(60_000.0);
    }
    Command::AdmitSymbol(Box::new(a))
}

fn order() -> Command {
    Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
        order_client_id: key("ord1"),
        venue: Venue::Sim,
        symbol: MOUNTED.into(),
        side: 1,
        qty: 0.12346,
        order_type: vike_model::OrderType::Limit,
        price: Some(60_000.2),
        ..Default::default()
    })))
}

/// `snapshot_every: 4`: the 4th journaled record trips the cadence `Snapshot` that becomes the replay base.
/// `before_base` puts the statement among the records that come BEFORE it.
fn build(dir: &Path, before_base: bool, older: bool) {
    let limits = RiskLimits { tick_size: Some(0.1), lot_size: Some(0.001), ..RiskLimits::new() };
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
        RiskGate::new(limits),
        RecordingClient::<OrderSessions>::default(),
        Venue::Sim,
        MOUNTED,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    let t = Arc::new(AtomicI64::new(0));
    let clock: Box<dyn Clock + Send> = Box::new(move || t.fetch_add(1, Ordering::Relaxed));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock,
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 8 },
            snapshot_every: 4,
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);
    let sender = handle.event_sender();
    if before_base {
        handle.send_command(statement(older)); // record 1
        for tid in ["t0", "t1", "t2"] {
            sender.blocking_send(sim_bare_fill(tid, 1.0, 100.0)).unwrap(); // record 4: the base Snapshot
        }
    } else {
        for tid in ["t0", "t1", "t2", "t3"] {
            sender.blocking_send(sim_bare_fill(tid, 1.0, 100.0)).unwrap(); // record 4: the base Snapshot
        }
        handle.send_command(statement(older));
    }
    handle.send_command(order());
    handle.shutdown_and_join();
}

/// The replayed engine's mounted grid (tick, lot) and the price and size its order was registered at.
fn replayed(tag: &str, before_base: bool, older: bool) -> ((Option<f64>, Option<f64>), (f64, f64)) {
    let dir = Scratch::reserved(tag);
    build(&dir, before_base, older);
    let out = vike_core::replay::replay_offline::<OrderSessions>(&dir).expect("the fence holds");
    assert!(out.records > 0 && out.snaps_compared >= 1);
    let engine = &out.engines[0];
    let grid = engine.limits.grid_for(MOUNTED.into());
    let order = engine
        .registry
        .iter()
        .map(|(_, record)| &record.request)
        .find(|request| request.symbol == MOUNTED)
        .expect("the order is registered");
    ((grid.tick_size, grid.lot_size), (order.price.unwrap_or_default(), order.qty))
}

#[test]
fn a_mount_grid_statement_after_the_replay_base_is_re_applied_and_fenced() {
    let (grid, (price, qty)) = replayed("mount-grid-replay-tail", false, false);
    assert_eq!(grid, (Some(0.5), Some(0.01)), "the replayed mount holds the new grid");
    assert!(
        (price - 60_000.0).abs() < 1e-9 && (qty - 0.12).abs() < 1e-9,
        "on the new grid: {price} {qty}"
    );
}

#[test]
fn a_mount_grid_statement_before_the_replay_base_rides_the_snapshot() {
    let (grid, (price, qty)) = replayed("mount-grid-replay-base", true, false);
    assert_eq!(grid, (Some(0.5), Some(0.01)), "the base Snapshot carries the new scalars");
    assert!(
        (price - 60_000.0).abs() < 1e-9 && (qty - 0.12).abs() < 1e-9,
        "on the new grid: {price} {qty}"
    );
}

#[test]
fn an_older_mounted_admission_with_a_grid_beside_a_mark_replays_with_the_grid_unchanged() {
    let (grid, (price, qty)) = replayed("mount-grid-replay-older", false, true);
    assert_eq!(grid, (Some(0.1), Some(0.001)), "an older shape takes no grid");
    assert!(
        (price - 60_000.2).abs() < 1e-9 && (qty - 0.123).abs() < 1e-9,
        "on the old grid: {price} {qty}"
    );
}
