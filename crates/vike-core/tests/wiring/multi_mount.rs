//! Phase D gate: N strategy mounts over ONE engine/Account (multi-symbol slice).
//! Two mounts (BTCUSDT primary + ETHUSDT via `extra_symbols`/`extra_mounts`) each size
//! from the shared equity, fills route to THEIR mount only, and marks/positions for both
//! symbols surface in the one snapshot.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use vike_core::{CoreConfig, Mount, spawn_core};
use vike_execution::testing::RecordingClient;
use vike_execution::{Account, BalanceMode, Engine};
use vike_marketdata::test_support::flat_bar_unit_volume;
use vike_model::RiskLimits;
use vike_model::Venue;
use vike_model::events::{Event, FillEvent};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;
use vike_risk::RiskGate;

use crate::kit::doubles::TargetHalfCountingFills;
use crate::kit::handle::{close_binance_bar, wait_for_snapshot};
use vike_core::testkit::mount_of;

fn mount(symbol: &str, fills: &Arc<AtomicUsize>) -> Mount {
    mount_of(
        vike_model::Venue::Binance,
        symbol,
        "1m",
        Box::new(TargetHalfCountingFills::new(fills)),
    )
}

fn eth_fill(order_client_id: &str, qty: f64, px: f64) -> FillEvent {
    FillEvent {
        trade_id: "t-eth-1".into(),
        order_client_id: key(order_client_id),
        venue: Venue::Binance,
        symbol: "ETHUSDT".into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 10,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    }
}

#[test]
fn two_mounts_one_engine_route_independently() {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_extra_symbols(vec!["ETHUSDT".into()]);

    let btc_fills = Arc::<AtomicUsize>::default();
    let eth_fills = Arc::<AtomicUsize>::default();
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        strategy: Some(mount("BTCUSDT", &btc_fills)),
        extra_mounts: vec![mount("ETHUSDT", &eth_fills)],
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);
    let cell = handle.snapshot_cell();

    // each mount sizes from the SHARED equity at its own price
    close_binance_bar(&handle, "BTCUSDT", flat_bar_unit_volume(60_000, 100.0)); // 0.5·10k/100 = 50
    close_binance_bar(&handle, "ETHUSDT", flat_bar_unit_volume(60_000, 50.0)); // 0.5·10k/50 = 100
    // a venue fill for the order the ETH mount MINTED folds through extra_symbols and reaches ONLY
    // the ETH mount (an unminted order client id would reach no mount at all: decision 0116)
    wait_for_snapshot(&cell, 10, "both rebalance orders to rest", |s| s.orders.len() == 2);
    let eth_order_client_id = {
        let snap = cell.load_full();
        let eth = snap.orders.iter().find(|o| o.symbol == "ETHUSDT").unwrap().order_client_id;
        snap.order_sessions.render(eth).as_str().to_owned()
    };
    handle
        .event_sender()
        .blocking_send(Event::Fill(eth_fill(&eth_order_client_id, 1.0, 50.0)))
        .unwrap();
    handle.shutdown_and_join();

    let snap = cell.load_full();
    // both rebalance orders registered, each under its own symbol
    assert_eq!(snap.orders.len(), 2, "orders: {:?}", snap.orders);
    let btc = snap.orders.iter().find(|o| o.symbol == "BTCUSDT").unwrap();
    let eth = snap.orders.iter().find(|o| o.symbol == "ETHUSDT").unwrap();
    assert!((btc.qty - 50.0).abs() < 1e-12, "btc qty {}", btc.qty);
    assert!((eth.qty - 100.0).abs() < 1e-12, "eth qty {}", eth.qty);
    // marks recorded per symbol in the one account
    assert!(snap.marks.iter().any(|(_, s, px)| s == "BTCUSDT" && *px == 100.0));
    assert!(snap.marks.iter().any(|(_, s, px)| s == "ETHUSDT" && *px == 50.0));
    // the ETH fill folded into the shared account...
    assert!(snap.positions.iter().any(|p| p.symbol == "ETHUSDT" && (p.size - 1.0).abs() < 1e-12));
    // ...and its on_fill reached only the ETH mount
    assert_eq!(eth_fills.load(Ordering::Relaxed), 1, "eth on_fill");
    assert_eq!(btc_fills.load(Ordering::Relaxed), 0, "btc on_fill");
}

/// With no extra_symbols, an off-symbol fill is still filtered — the single-symbol
/// default is byte-identical to the pre-Phase-D engine.
#[test]
fn default_engine_still_filters_foreign_symbols() {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Binance,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);
    let cell = handle.snapshot_cell();
    handle.event_sender().blocking_send(Event::Fill(eth_fill("", 1.0, 50.0))).unwrap();
    handle.shutdown_and_join();
    assert!(cell.load_full().positions.is_empty(), "foreign fill dropped");
}
