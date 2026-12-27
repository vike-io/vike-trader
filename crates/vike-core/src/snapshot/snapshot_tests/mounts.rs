//! The mount rows and held exits `build` is given: their readiness, moved in and never cloned.

use super::*;

/// `build` (portfolio-observer PR-4 T5) must thread the given `Vec<MountView>`
/// straight into `snap.mounts`, preserving each mount's `ready` flag — the runtime's own
/// readiness state (Pending vs. Ready) surfaced for the GUI/control-boundary read side.
#[test]
fn snapshot_exposes_mount_readiness() {
    let e = engine_with_position();
    let mounts = vec![
        MountView {
            kind: MountViewKind::Mount,
            mount_id: "sim__BTC__1m".into(),
            venue: Some(Venue::Sim),
            symbol: "BTC".into(),
            interval: vike_marketdata::interval::BarInterval::from_word("1m"),
            ready: false,
            position: 0.0,
            realized_pnl: 0.0,
            unrealized_pnl: 0.0,
            notional: 0.0,
            budget: None,
            latched: false,
            stopped: false,
            params: None,
            currency: Default::default(),
            legs: None,
        },
        MountView {
            kind: MountViewKind::Mount,
            mount_id: "sim__ETH__5m".into(),
            venue: Some(Venue::Sim),
            symbol: "ETH".into(),
            interval: vike_marketdata::interval::BarInterval::from_word("5m"),
            ready: true,
            position: 0.0,
            realized_pnl: 0.0,
            unrealized_pnl: 0.0,
            notional: 0.0,
            budget: None,
            latched: false,
            stopped: false,
            params: None,
            currency: Default::default(),
            legs: None,
        },
    ];
    let snap = build(
        1,
        &e,
        &[],
        1_000.0,
        PriceBoardConfig::default(),
        vike_model::MarginCallConfig::default().maintenance_margin_requirement,
        &std::collections::VecDeque::new(),
        &indexmap::IndexMap::new(),
        mounts.clone().into(),
        &None,
        ReconcileBlock::default(),
        Vec::new(),
        &mut OrderWindows::default(),
    );
    assert_eq!(*snap.mounts, mounts[..], "build() must thread the mount views through verbatim");
    assert!(!snap.mounts[0].ready, "a Pending mount must surface ready: false");
    assert!(snap.mounts[1].ready, "a Ready mount must surface ready: true");
}

/// One mount row on `symbol`. Its names are `Copy` handles (an interned id, a venue, a symbol, an interval), so a
/// row owns no heap buffer: the list's `Arc` is what a moved list keeps.
fn mount_row(symbol: &str) -> MountView {
    MountView {
        kind: MountViewKind::Mount,
        mount_id: format!("sim__{symbol}__1m").into(),
        venue: Some(Venue::Sim),
        symbol: symbol.into(),
        interval: vike_marketdata::interval::BarInterval::from_word("1m"),
        ready: true,
        position: 0.0,
        realized_pnl: 0.0,
        unrealized_pnl: 0.0,
        notional: 0.0,
        budget: None,
        latched: false,
        stopped: false,
        params: None,
        currency: Default::default(),
        legs: None,
    }
}

/// `build` takes the mount list (an `Arc`) and the held exits BY VALUE and stores them:
/// `build` runs on every publish, per event on a sporadic feed, and a second copy of every row is the
/// cost this pins away. The `Arc` handed in IS the one published, its rows are the ones handed in, and
/// the held-exit buffer keeps its address; a clone would hand the snapshot a fresh one.
#[test]
fn build_moves_the_mount_rows_and_held_exits_it_is_given() {
    let e = engine_with_position();
    let rows = vec![mount_row("BTC"), mount_row("ETH")];
    let mounts: std::sync::Arc<[MountView]> = rows.clone().into();
    let list = std::sync::Arc::clone(&mounts);
    let held = vec![OrderHeldView {
        order_client_id: key("held-1"),
        venue: Venue::Sim.into(),
        symbol: "BTC".into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(90.0),
        trigger_price: None,
        parent_order_id: Some(key("entry-1")),
        account: None,
        release: None,
        waiting_says: None,
        attributes: None,
        trail_percent: None,
        adjust: None,
        display_quantity: None,
        reduce_only: false,
        mount: None,
    }];
    let held_at = held.as_ptr();

    let snap = build(
        1,
        &e,
        &[],
        1_000.0,
        PriceBoardConfig::default(),
        vike_model::MarginCallConfig::default().maintenance_margin_requirement,
        &std::collections::VecDeque::new(),
        &indexmap::IndexMap::new(),
        mounts,
        &None,
        ReconcileBlock::default(),
        held,
        &mut OrderWindows::default(),
    );

    assert!(std::sync::Arc::ptr_eq(&snap.mounts, &list), "the list must be the one handed in");
    assert_eq!(*snap.mounts, rows[..], "its rows are the ones handed in");
    assert_eq!(snap.held_exits.as_ptr(), held_at, "the held-exit buffer must be the one handed in");
    assert_eq!(snap.held_exits[0].order_client_id, key("held-1"));
    assert_eq!(snap.mounts.len(), 2);
    assert_eq!(snap.held_exits.len(), 1);
}
