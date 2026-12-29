//! Journal cross-check (#3 P2): the live wiring at `reconcile_reports`. When a
//! `CoreConfig::journal_view_provider` is supplied, a reconcile pass builds the venue's
//! `ReconcileJournalView` from it and runs the three-way (local vs venue vs journal) `diff`, so a venue
//! fill the JOURNAL has recorded but the live `Account` lost surfaces as a `JournalDivergence`
//! alert in `CoreSnapshot.recon` — regardless of policy (the P1 always-surface rule). With no
//! provider (the default) the pass is the two-way check, byte-identical.
//!
//! Drives a `Command::ReconcileReports` directly (like `reconcile_quarantine.rs`) with a FAKE provider,
//! so the SEAM is tested without the vike-data store. No production root supplies a provider today —
//! `CoreConfig::journal_view_provider` is `None` at every live mount — and the store walk a real one
//! would make is `vike_tradehub_core::journal_view_from_store`, which `crates/vike-tradehub-core/tests/recon/reconcile_journal_view.rs` tests.
//! ⚠ This said "the real store-backed provider lives in the binary (vike-app)" until 2026-09-28;
//! that hook was deleted with the desktop's local core (#1727, 2026-09-09).

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};
use vike_model::Venue;
use vike_order_sessions::test_support::key;

use vike_core::{CoreConfig, spawn_core};
use vike_execution::recon::{ReconcileJournalView, ReconcileMode, ReconcilePolicy};
use vike_execution::testing::{RecordingClient, dyn_engine};
use vike_execution::{Command, ReconcileReports};
use vike_model::OrderStatusReport;
use vike_model::ReconcileDivergenceKind;
use vike_order_sessions::OrderSessions;

use vike_model::test_support::reports::external_fill_report;

fn reports(policy: ReconcilePolicy) -> ReconcileReports {
    ReconcileReports {
        venue: vike_model::Venue::Binance,
        since: 0,
        orders: Vec::new(),
        fills: vec![external_fill_report()], // trade_id t1
        positions: Vec::new(),
        policy,
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance::default(),
        route_key: None,
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    }
}

/// A provider that says the journal HAS recorded trade_id t1 (the fill the venue reports), which the
/// fresh live Account has not seen → the reconcile must classify it as a JournalDivergence.
fn journal_has_t1() -> vike_core::ReconcileJournalViewHook {
    Box::new(|_venue: &str, _: &Arc<dyn vike_model::orders::client_id::OrderSessionsRender>| {
        ReconcileJournalView {
            seen_trade_ids: HashSet::from(["t1".to_string()]),
            orders: Default::default(),
        }
    })
}

#[test]
fn journal_divergence_surfaces_as_a_snapshot_alert() {
    let primary = dyn_engine(
        Venue::Binance,
        "BTCUSDT",
        Box::new(RecordingClient::<OrderSessions>::default()),
    );
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        journal_view_provider: Some(journal_has_t1()),
        ..CoreConfig::default()
    };
    let handle = spawn_core(primary, config);
    let cell = handle.snapshot_cell();

    // Even under the fold-everything Synthesize default, a JournalDivergence always surfaces (on its
    // second pass in a row: decision 0043 as amended 2026-11-21).
    handle.send_command(Command::ReconcileReports(Box::new(reports(ReconcilePolicy::default()))));
    handle.send_command(Command::ReconcileReports(Box::new(reports(ReconcilePolicy::default()))));

    let deadline = Instant::now() + Duration::from_secs(3);
    let alert = loop {
        let snap = cell.load_full();
        if let Some(a) = snap.reconcile.alerts.first().cloned() {
            break a;
        }
        assert!(Instant::now() < deadline, "journal divergence never surfaced an alert");
        std::thread::sleep(Duration::from_millis(5));
    };

    assert_eq!(alert.kind, ReconcileDivergenceKind::JournalDivergence);
    assert_eq!(alert.proposed_event_count, 0, "investigative alert carries no proposed events");
    assert!(alert.detail.contains("t1"));
    // and the fill did NOT fold as a MissingFill (no synthesized BTCUSDT position)
    let snap = cell.load_full();
    assert!(
        snap.portfolio
            .venues
            .first()
            .is_none_or(|vb| !vb.positions.iter().any(|p| p.symbol == "BTCUSDT")),
        "a journal divergence is not auto-applied"
    );
}

#[test]
fn no_provider_is_the_two_way_check_no_journal_alert() {
    // Without a provider the pass is local-vs-venue only: the unseen fill is a plain MissingFill,
    // which the Synthesize default FOLDS — no JournalDivergence alert, byte-identical to pre-#3.
    let primary = dyn_engine(
        Venue::Binance,
        "BTCUSDT",
        Box::new(RecordingClient::<OrderSessions>::default()),
    );
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        // journal_view_provider defaulted to None
        ..CoreConfig::default()
    };
    let handle = spawn_core(primary, config);
    let cell = handle.snapshot_cell();

    handle.send_command(Command::ReconcileReports(Box::new(reports(ReconcilePolicy {
        default: ReconcileMode::Synthesize,
        ..Default::default()
    }))));

    // give the pass time to run, then assert NO JournalDivergence alert is present
    std::thread::sleep(Duration::from_millis(80));
    let snap = cell.load_full();
    assert!(
        !snap.reconcile.alerts.iter().any(|a| a.kind == ReconcileDivergenceKind::JournalDivergence),
        "no provider ⇒ no journal divergence"
    );
}

/// The venue reports a live order local does not have; the journal (provider) records that order client id as
/// LIVE → an order-loss `JournalDivergence` held alert. `Command::ConfirmReconcile` on it RE-REGISTERS
/// the lost order into local state (it appears in `snapshot.orders` only after the confirm).
#[test]
fn order_loss_divergence_reregisters_on_confirm() {
    let primary = dyn_engine(
        Venue::Binance,
        "BTCUSDT",
        Box::new(RecordingClient::<OrderSessions>::default()),
    );
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        journal_view_provider: Some(Box::new(
            |_venue: &str, _: &Arc<dyn vike_model::orders::client_id::OrderSessionsRender>| {
                // journal says c-lost is still LIVE (Accepted) — local has never heard of it.
                let mut orders = vike_execution::OrderKeyMap::default();
                orders.insert(key("c-lost"), vike_model::OrderStatus::Accepted);
                ReconcileJournalView { seen_trade_ids: HashSet::new(), orders }
            },
        )),
        ..CoreConfig::default()
    };
    let handle = spawn_core(primary, config);
    let cell = handle.snapshot_cell();

    let venue_order = OrderStatusReport {
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        venue_order_id: "v-lost".into(),
        order_client_id: Some(key("c-lost")),
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 2.0,
        filled_qty: 0.5,
        average_price: 100.0,
        status: vike_model::OrderStatus::PartiallyFilled,
        timestamp: 9,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    };
    let pass = ReconcileReports {
        venue: vike_model::Venue::Binance,
        since: 0,
        orders: vec![venue_order],
        fills: Vec::new(),
        positions: Vec::new(),
        policy: ReconcilePolicy::default(),
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: vike_execution::recon::ReconcileBalanceTolerance::default(),
        route_key: None,
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    };
    // Twice: a divergence is held only on its second pass in a row (decision 0043 as amended 2026-11-21).
    handle.send_command(Command::ReconcileReports(Box::new(pass.clone())));
    handle.send_command(Command::ReconcileReports(Box::new(pass)));

    // the order-loss divergence surfaces as a held alert; local does NOT yet know the order.
    let deadline = Instant::now() + Duration::from_secs(3);
    let alert_id = loop {
        let snap = cell.load_full();
        if let Some(a) = snap
            .reconcile
            .alerts
            .iter()
            .find(|a| a.kind == ReconcileDivergenceKind::JournalDivergence)
        {
            assert!(
                !snap.orders.iter().any(|o| o.order_client_id == key("c-lost")),
                "the lost order is NOT re-registered before the operator confirms"
            );
            break a.id;
        }
        assert!(Instant::now() < deadline, "order-loss divergence never surfaced");
        std::thread::sleep(Duration::from_millis(5));
    };

    // operator confirms → the lost order is re-registered into local state.
    handle.send_command(Command::ConfirmReconcile(alert_id));
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let snap = cell.load_full();
        if let Some(o) = snap.orders.iter().find(|o| o.order_client_id == key("c-lost")) {
            assert_eq!(o.venue_order_id, Some("v-lost".into()));
            assert_eq!(o.filled_qty, 0.5, "reconstructed filled qty from the venue report");
            break;
        }
        assert!(Instant::now() < deadline, "confirm did not re-register the lost order");
        std::thread::sleep(Duration::from_millis(5));
    }
}
