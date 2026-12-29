//! Cross-venue runtime gate: ONE core thread, TWO engines (binance primary + bybit extra,
//! heterogeneous clients via `Box<dyn ExecutionClient<Sessions = OrderSessions> + Send>`). Venue-tagged events and
//! `Command::Submit` route by venue; order-lifecycle replies route back via the order client id map;
//! the snapshot carries per-venue blocks and the compensated_sum aggregate equity
//! (CrossVenueDriver semantics, now structural in the runtime).

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicI64, Ordering};
use vike_core::{CoreConfig, spawn_core_multi};
use vike_execution::BarUpdate;
use vike_execution::testing::{RecordingClient, TestExecutionClient, dyn_engine};
use vike_execution::{BalanceMode, Command};
use vike_marketdata::Bar;
use vike_model::OrderIntent;
use vike_model::OrderRequest;
use vike_model::OrderStatus;
use vike_model::Venue;
use vike_model::events::{AccountState, Event};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use crate::kit::doubles::TargetHalfCountingFills;
use vike_core::testkit::mount_of;

#[test]
fn two_venues_route_and_aggregate() {
    let primary = dyn_engine(
        Venue::Binance,
        "BTCUSDT",
        Box::new(RecordingClient::<OrderSessions>::default()),
    );
    // bybit's client synthesizes Submitted/Accepted/Fill/Filled at the request price
    let bybit = dyn_engine(
        Venue::Bybit,
        "ETHUSDT",
        Box::new(TestExecutionClient::<OrderSessions>::new(Venue::Bybit, 50.0)),
    );

    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let handle = spawn_core_multi(primary, vec![(500.0, bybit)], config);
    let cell = handle.snapshot_cell();

    // 1. a GUI submit for the bybit venue routes to the bybit engine + client
    let req = OrderRequest {
        order_client_id: key("xv1"),
        venue: vike_model::Venue::Bybit,
        symbol: "ETHUSDT".into(),
        order_type: vike_model::OrderType::Market,
        side: 1,
        qty: 2.0,
        timestamp: 1,
        ..Default::default()
    };
    handle.try_command(Command::Order(OrderIntent::Submit(Box::new(req)))).unwrap();
    // 2. a venue-tagged AccountState for bybit routes to the bybit account
    handle
        .event_sender()
        .blocking_send(Event::AccountState(AccountState {
            venue: Venue::Bybit,
            balances: vec![(vike_model::Asset::USDT, 700.0)],
            timestamp: 2,
            route_key: None,
        }))
        .unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    // per-venue blocks: primary first, untouched; bybit folded the fill + account state
    assert_eq!(snap.portfolio.venues.len(), 2);
    assert_eq!(snap.portfolio.venues[0].venue, Venue::Binance);
    assert_eq!(snap.portfolio.venues[0].balance, 0.0);
    assert!(snap.portfolio.venues[0].positions.is_empty());
    let vb = &snap.portfolio.venues[1];
    assert_eq!(vb.venue, Venue::Bybit);
    assert_eq!(vb.balance, 700.0); // authoritative AccountState routed by venue
    assert_eq!(vb.balance_mode, BalanceMode::Authoritative);
    assert!(vb.positions.iter().any(|p| p.symbol == "ETHUSDT" && (p.size - 2.0).abs() < 1e-12));
    // the ETH position marked at the fill price: equity = 700 + (50-50)*2 = 700
    assert_eq!(vb.equity, 700.0);
    // aggregate equity: compensated_sum(primary 10_000, bybit 700)
    assert_eq!(snap.portfolio.equity_total, 10_700.0);
    // scalar fields still mirror the primary (GUI back-compat)
    assert_eq!(snap.balance, 0.0);
    assert_eq!(snap.portfolio.equity, 10_000.0);
    // 3. lifecycle replies (no venue on the wire) routed via the order client id map: the bybit
    // order reached Filled in the BYBIT registry, surfaced with its venue tag
    let o = snap
        .orders
        .iter()
        .find(|o| o.order_client_id == key("xv1"))
        .expect("bybit order visible in the unified view");
    assert_eq!(o.venue, vike_model::Named::Known(Venue::Bybit));
    assert_eq!(o.status, OrderStatus::Filled);
    assert!((o.filled_qty - 2.0).abs() < 1e-12);
}

/// spawn_core (no extras) still produces a single venue block mirroring the scalars —
/// the single-venue path is unchanged in shape and value.
#[test]
fn single_venue_block_mirrors_scalars() {
    let primary = dyn_engine(
        Venue::Binance,
        "BTCUSDT",
        Box::new(RecordingClient::<OrderSessions>::default()),
    );
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 1_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let handle = vike_core::spawn_core(primary, config);
    let cell = handle.snapshot_cell();
    handle.shutdown_and_join();
    let snap = cell.load_full();
    assert_eq!(snap.portfolio.venues.len(), 1);
    assert_eq!(snap.portfolio.venues[0].venue, Venue::Binance);
    assert_eq!(snap.portfolio.equity_total, snap.portfolio.equity);
}

// ---- strategy mounts on EXTRA venues (the final increment) ------------------------------

#[test]
fn mount_on_extra_venue_trades_its_own_engine() {
    let primary = dyn_engine(
        Venue::Binance,
        "BTCUSDT",
        Box::new(RecordingClient::<OrderSessions>::default()),
    );
    let bybit = dyn_engine(
        Venue::Bybit,
        "ETHUSDT",
        Box::new(TestExecutionClient::<OrderSessions>::new(Venue::Bybit, 50.0)),
    );
    let fills = Arc::<AtomicUsize>::default();
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        extra_mounts: vec![mount_of(
            vike_model::Venue::Bybit,
            "ETHUSDT",
            "1m",
            // order_target_percent(0.5) on the first bar of the EXTRA venue; counts on_fill.
            Box::new(TargetHalfCountingFills::new(&fills)),
        )],
        ..CoreConfig::default()
    };
    let handle = spawn_core_multi(primary, vec![(500.0, bybit)], config);
    let cell = handle.snapshot_cell();

    // a closed bar on the EXTRA venue drives ITS mount: sizing from the bybit seed
    // (0.5 * 500 / 50 = 5), the TestExecutionClient fills at 50, on_fill delivered
    handle
        .bar_sender()
        .close(BarUpdate {
            venue: vike_model::Venue::Bybit,
            symbol: "ETHUSDT".into(),
            interval: vike_marketdata::test_support::bar_interval("1m"),
            bar: Bar {
                timestamp: 60_000,
                open: 50.0,
                high: 50.5,
                low: 49.5,
                close: 50.0,
                volume: 1.0,
                symbol: None,
            },
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        })
        .unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    let o = snap
        .orders
        .iter()
        .find(|o| o.venue == vike_model::Named::Known(Venue::Bybit))
        .expect("strategy order routed to the bybit engine");
    assert!((o.qty - 5.0).abs() < 1e-12, "qty {}", o.qty);
    assert_eq!(o.status, OrderStatus::Filled); // lifecycle replies routed via order client id map
    let vb = snap.portfolio.venues.iter().find(|v| v.venue == Venue::Bybit).unwrap();
    assert!(vb.positions.iter().any(|p| p.symbol == "ETHUSDT" && (p.size - 5.0).abs() < 1e-12));
    assert_eq!(fills.load(Ordering::Relaxed), 1, "on_fill reached the extra-venue mount");
    // the primary engine saw none of it
    assert!(snap.portfolio.venues[0].positions.is_empty());
    assert!(snap.orders.iter().all(|o| o.venue != vike_model::Named::Known(Venue::Binance)));
}
