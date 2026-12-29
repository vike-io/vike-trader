//! `ReconcileManager` startup-cadence integration gate: a real single-writer core + one engine,
//! reconciled at startup through the `ReconcileClientFake` report seam. An external fill the local
//! engine never saw is fetched off-fold by the manager, enqueued as `Command::ReconcileReports`,
//! and folded on the core thread via `recon::diff`/`recon::resolve` — the synthesized fill lands
//! through the same `on_event` path real venue fills use, so the reconciled position appears in
//! the published `CoreSnapshot`.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use vike_core::{CoreConfig, spawn_core};
use vike_execution::recon::{ReconcileClientFake, ReconcilePolicy};
use vike_execution::testing::{RecordingClient, dyn_engine};
use vike_tradehub_core::{ReconcileConfig, spawn_reconcile};

use crate::kit::doubles::CountingReconcileClient;
use vike_model::test_support::reports::external_fill_report;

#[test]
fn startup_reconcile_folds_external_fill_into_position() {
    // A live core with one binance engine; the local engine has folded NOTHING.
    let primary = dyn_engine(
        Venue::Binance,
        "BTCUSDT",
        Box::new(RecordingClient::<OrderSessions>::default()),
    );
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let handle = spawn_core(primary, config);
    let cell = handle.snapshot_cell();

    // The venue reports an external fill (+1 BTCUSDT @ 100) the core never saw.
    let client = ReconcileClientFake { fills: vec![external_fill_report()], ..Default::default() };
    let reconcile_config = ReconcileConfig {
        policy: ReconcilePolicy::default(), // Synthesize everything
        lookback_ms: 60_000,
        startup_delay: Duration::from_millis(0),
        ..ReconcileConfig::default()
    };
    let driver = spawn_reconcile(
        &handle,
        vec![vike_tradehub_core::ReconcileLeg::sole_account_of(
            vike_model::Venue::Binance,
            Box::new(client),
        )],
        reconcile_config,
        None,
    );
    // One more pass after the startup one: the fill folds on its second pass in a row (decision 0043
    // as amended 2026-11-21).
    driver
        .reconcile_trigger()
        .send("binance".to_string())
        .expect("the driver listens for a trigger");

    // Poll the published snapshot until the reconciled position appears (avoids racing the
    // driver's own stop flag). The manager fetches off-fold, enqueues the reports, and the core
    // folds the synthesized fill.
    let deadline = Instant::now() + Duration::from_secs(3);
    let pos = loop {
        let snap = cell.load_full();
        if let Some(p) = snap
            .portfolio
            .venues
            .first()
            .and_then(|vb| vb.positions.iter().find(|p| p.symbol == "BTCUSDT"))
        {
            break p.size;
        }
        if Instant::now() > deadline {
            break f64::NAN;
        }
        std::thread::sleep(Duration::from_millis(5));
    };

    assert!((pos - 1.0).abs() < 1e-12, "expected reconciled BTCUSDT position 1.0, got {pos}");

    driver.shutdown();
    handle.shutdown_and_join();

    // Final published snapshot still carries the reconciled position under the binance block.
    let snap = cell.load_full();
    let vb = &snap.portfolio.venues[0];
    assert_eq!(vb.venue, Venue::Binance);
    assert!(
        vb.positions.iter().any(|p| p.symbol == "BTCUSDT" && (p.size - 1.0).abs() < 1e-12),
        "positions: {:?}",
        vb.positions
    );
}

/// Task 13: a bridge-side poke on [`ReconcileDriver::reconcile_trigger`]'s sender must cause a SECOND
/// fetch→enqueue pass, on demand, reusing the exact same code path the startup pass ran. Counts
/// fetch calls (rather than asserting on folded state) so the test is agnostic to what the pass
/// actually finds — it only needs to prove the on-demand pass ran, once, per poke.
#[test]
fn reconcile_trigger_runs_an_on_demand_pass_after_startup() {
    let primary = dyn_engine(
        Venue::Binance,
        "BTCUSDT",
        Box::new(RecordingClient::<OrderSessions>::default()),
    );
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let handle = spawn_core(primary, config);

    let calls = Arc::new(AtomicU64::new(0));
    let client = CountingReconcileClient { calls: calls.clone() };
    let reconcile_config = ReconcileConfig {
        policy: ReconcilePolicy::default(),
        lookback_ms: 60_000,
        startup_delay: Duration::from_millis(0),
        ..ReconcileConfig::default()
    };
    let driver = spawn_reconcile(
        &handle,
        vec![vike_tradehub_core::ReconcileLeg::sole_account_of(
            vike_model::Venue::Binance,
            Box::new(client),
        )],
        reconcile_config,
        None,
    );

    // Wait for the startup pass (call #1) so it can't be mistaken for the trigger's pass.
    let deadline = Instant::now() + Duration::from_secs(3);
    while calls.load(Ordering::Relaxed) < 1 {
        assert!(Instant::now() < deadline, "startup pass never ran");
        std::thread::sleep(Duration::from_millis(5));
    }

    // No further pass without a poke.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(calls.load(Ordering::Relaxed), 1, "no pass should run without a trigger poke");

    // Fire the trigger — must cause exactly one more pass, reusing the same fetch path.
    driver.reconcile_trigger().send("binance".to_string()).expect("driver still listening");
    let deadline = Instant::now() + Duration::from_secs(3);
    while calls.load(Ordering::Relaxed) < 2 {
        assert!(Instant::now() < deadline, "reconcile trigger never caused an on-demand pass");
        std::thread::sleep(Duration::from_millis(5));
    }

    // Exactly one pass per poke — no extra passes sneak in.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(calls.load(Ordering::Relaxed), 2, "exactly one on-demand pass per trigger poke");

    driver.shutdown();
    handle.shutdown_and_join();
}

/// **A poke reconciles the leg it names, and only that one; the interval pass still visits every leg** (the
/// connection-sync plan's per-leg poke, 2026-11-21): a poke arrives on one account's lease and carries its route key, so a reconnect of account A makes
/// A refetch and leaves B alone (before, every poke ran the whole node). A burst for one account is one pass of it.
#[test]
fn a_poke_reconciles_only_the_leg_it_names_and_the_interval_visits_every_leg() {
    let primary = dyn_engine(
        Venue::Binance,
        "BTCUSDT",
        Box::new(RecordingClient::<OrderSessions>::default()),
    );
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let handle = spawn_core(primary, config);
    let (a, b) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let leg = |route_key: &str, calls: &Arc<AtomicU64>| {
        let client = CountingReconcileClient { calls: Arc::clone(calls) };
        vike_tradehub_core::ReconcileLeg::account(
            vike_model::Venue::Binance,
            vike_execution::testing::account_key(route_key),
            Box::new(client),
        )
    };
    let interval = Duration::from_millis(1_500);
    let reconcile_config = ReconcileConfig {
        policy: ReconcilePolicy::default(),
        lookback_ms: 60_000,
        startup_delay: Duration::from_millis(0),
        interval: Some(interval),
        ..ReconcileConfig::default()
    };
    // A burst for account A, queued before the driver reads its channel: the startup pass runs first, then the
    // whole burst is ONE pass.
    let (poke, pokes) = std::sync::mpsc::channel::<String>();
    for _ in 0..3 {
        poke.send("binance#A".to_string()).expect("the channel is open");
    }
    let driver = spawn_reconcile(
        &handle,
        vec![leg("binance#A", &a), leg("binance#B", &b)],
        reconcile_config,
        Some((poke, pokes)),
    );
    let counts = || (a.load(Ordering::Relaxed), b.load(Ordering::Relaxed));
    let wait_for = |want: (u64, u64), what: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while counts() != want {
            assert!(Instant::now() < deadline, "{what}: {:?}", counts());
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait_for((2, 1), "the startup pass visits both legs, then the poke reconciles account A alone");
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        counts(),
        (2, 1),
        "a burst for one account is one pass of it, and B was not fetched"
    );

    // The interval tick: every leg, as before.
    wait_for((3, 2), "the interval pass visits every leg");

    driver.shutdown();
    handle.shutdown_and_join();
}

/// Reconciliation-activation Task 7: `spawn_reconcile` can ADOPT an externally pre-created trigger
/// channel instead of minting its own. This matters because the app root builds every live venue's
/// exec client (and threads a `Sender` clone into its `run_user_resync` call) well BEFORE
/// `spawn_core_multi`/`spawn_reconcile` run — see `crates/vike-tradehub-core/src/reconcile_manager/driver.rs`'s
/// `spawn_reconcile` doc — so the `Sender` a venue bridge holds is obtained from the caller's own
/// pre-built channel, never from `ReconcileDriver::reconcile_trigger()`. This test proves a poke on
/// that pre-built `Sender` (cloned out BEFORE `spawn_reconcile` is even called) still reaches the
/// driver, and that `reconcile_trigger()` keeps handing out clones of the exact same adopted
/// channel afterward.
#[test]
fn spawn_reconcile_adopts_a_pre_created_trigger_channel() {
    let primary = dyn_engine(
        Venue::Binance,
        "BTCUSDT",
        Box::new(RecordingClient::<OrderSessions>::default()),
    );
    let t = Arc::new(AtomicI64::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.fetch_add(1, Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let handle = spawn_core(primary, config);

    let calls = Arc::new(AtomicU64::new(0));
    let client = CountingReconcileClient { calls: calls.clone() };
    let reconcile_config = ReconcileConfig {
        policy: ReconcilePolicy::default(),
        lookback_ms: 60_000,
        startup_delay: Duration::from_millis(0),
        ..ReconcileConfig::default()
    };

    // Pre-create the channel BEFORE `spawn_reconcile` runs (mirrors main.rs's Task 7 wiring: the
    // Sender half is cloned into a venue's resync supervisor at `make_engine` time, long before a
    // `ReconcileDriver` exists) and clone the sender out — standing in for a venue bridge's
    // `on_reconcile` handle.
    let (pre_tx, pre_rx) = std::sync::mpsc::channel::<String>();
    let venue_trigger = pre_tx.clone();
    let driver = spawn_reconcile(
        &handle,
        vec![vike_tradehub_core::ReconcileLeg::sole_account_of(
            vike_model::Venue::Binance,
            Box::new(client),
        )],
        reconcile_config,
        Some((pre_tx, pre_rx)),
    );

    // Wait for the startup pass (call #1) so it can't be mistaken for the trigger's pass.
    let deadline = Instant::now() + Duration::from_secs(3);
    while calls.load(Ordering::Relaxed) < 1 {
        assert!(Instant::now() < deadline, "startup pass never ran");
        std::thread::sleep(Duration::from_millis(5));
    }

    // Poke via the PRE-CREATED clone — never touched `driver.reconcile_trigger()` — must still
    // cause exactly one more pass, proving the driver reads from the adopted channel.
    venue_trigger
        .send("binance".to_string())
        .expect("driver still listening on the adopted channel");
    let deadline = Instant::now() + Duration::from_secs(3);
    while calls.load(Ordering::Relaxed) < 2 {
        assert!(Instant::now() < deadline, "pre-created sender never reached the adopted driver");
        std::thread::sleep(Duration::from_millis(5));
    }

    // `reconcile_trigger()` must ALSO still work post-adoption — it clones off the SAME channel.
    driver.reconcile_trigger().send("binance".to_string()).expect("driver still listening");
    let deadline = Instant::now() + Duration::from_secs(3);
    while calls.load(Ordering::Relaxed) < 3 {
        assert!(Instant::now() < deadline, "reconcile_trigger() didn't reach the adopted channel");
        std::thread::sleep(Duration::from_millis(5));
    }

    driver.shutdown();
    handle.shutdown_and_join();
}

/// **W13b finding 5: the driver's stop can be bounded.** A driver parked in a venue call cannot honour its
/// stop flag until the call returns, so `shutdown_within` gives up at its bound (`false`) instead of
/// joining for as long as the call takes, and an idle driver is joined at once (`true`).
#[test]
fn a_driver_inside_a_stalled_venue_call_is_abandoned_at_the_bound_and_an_idle_one_is_joined() {
    use std::sync::atomic::AtomicBool;
    use vike_execution::recon::ReconcileClientStalling;

    let handle = spawn_core(
        dyn_engine(
            Venue::Binance,
            "BTCUSDT",
            Box::new(RecordingClient::<OrderSessions>::default()),
        ),
        CoreConfig::default(),
    );
    let (entered, release) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let stalled =
        ReconcileClientStalling { entered: Arc::clone(&entered), release: Arc::clone(&release) };
    let config = ReconcileConfig { startup_delay: Duration::ZERO, ..ReconcileConfig::default() };
    let driver = spawn_reconcile(
        &handle,
        vec![vike_tradehub_core::ReconcileLeg::sole_account_of(
            vike_model::Venue::Binance,
            Box::new(stalled),
        )],
        config,
        None,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !entered.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "the startup pass never reached the venue");
        std::thread::sleep(Duration::from_millis(5));
    }
    let started = Instant::now();
    driver.begin_shutdown();
    assert!(!driver.shutdown_within(Duration::from_millis(200)), "stalled: abandoned, not joined");
    assert!(started.elapsed() < Duration::from_secs(3), "and it gave up at the bound");
    release.store(true, Ordering::SeqCst);

    // An idle driver (nothing in flight) is joined well inside the bound.
    let idle = spawn_reconcile(
        &handle,
        vec![vike_tradehub_core::ReconcileLeg::sole_account_of(
            vike_model::Venue::Binance,
            Box::new(ReconcileClientFake::default()),
        )],
        ReconcileConfig { startup_delay: Duration::from_secs(60), ..ReconcileConfig::default() },
        None,
    );
    assert!(idle.shutdown_within(Duration::from_secs(5)), "an idle driver ends at its stop flag");
    handle.shutdown_and_join();
}

/// The trait's composition (orders, fills, positions) with every failure typed as the gatewayhub's client types a
/// NOT READY (`FailureOutcome::NotSent`): the manager decides on that, never on the words.
fn composed_not_ready(
    client: &dyn vike_execution::recon::ReconcileClient,
    since: i64,
) -> Result<vike_execution::recon::ReconcileMassStatus, vike_execution::recon::ReconcileFetchError>
{
    let not_ready = |text| {
        vike_execution::recon::ReconcileFetchError::new(
            vike_utility::errors::FailureOutcome::NotSent,
            text,
        )
    };
    Ok(vike_execution::recon::ReconcileMassStatus {
        orders: client.fetch_order_status_reports(since).map_err(not_ready)?,
        fills: client.fetch_fill_reports(since).map_err(not_ready)?,
        positions: client.fetch_position_status_reports().map_err(not_ready)?,
    })
}

/// **W13b finding 6: a pass that skipped a leg as NOT READY is tried again soon, not at the next
/// interval tick.** The first pass of a start has to land inside the 120 s window in which a restored
/// order mutes its strategy's tagged resubmit, and the default interval is 60 s: two skipped passes lost
/// the window. The venue below is NOT READY on its first orders fetch and healthy afterwards; with no
/// interval at all the driver must still come back (at `not_ready_retry`), and a zero period is the old
/// behaviour (nothing retries).
#[test]
fn a_pass_that_skipped_a_leg_as_not_ready_is_retried_at_the_retry_period() {
    use std::sync::atomic::AtomicU32;
    use vike_execution::recon::ReconcileClient;
    use vike_model::{FillReport, OrderStatusReport, PositionStatusReport};

    struct NotReadyOnce {
        orders: Arc<AtomicU32>,
        balance: Arc<AtomicU32>,
    }
    impl ReconcileClient for NotReadyOnce {
        fn fetch_order_status_reports(
            &self,
            _since: i64,
        ) -> Result<Vec<OrderStatusReport>, String> {
            if self.orders.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err("NOT READY: the link is down".to_string());
            }
            Ok(Vec::new())
        }
        fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<FillReport>, String> {
            Ok(Vec::new())
        }
        fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
            Ok(Vec::new())
        }
        fn fetch_mass_status(
            &self,
            since: i64,
        ) -> Result<
            vike_execution::recon::ReconcileMassStatus,
            vike_execution::recon::ReconcileFetchError,
        > {
            composed_not_ready(self, since)
        }
        fn fetch_balance(&self) -> Result<Option<f64>, vike_execution::recon::ReconcileFetchError> {
            self.balance.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        }
    }

    for (retry, expect_retry) in [(Duration::from_millis(40), true), (Duration::ZERO, false)] {
        let handle = spawn_core(
            dyn_engine(
                Venue::Binance,
                "BTCUSDT",
                Box::new(RecordingClient::<OrderSessions>::default()),
            ),
            CoreConfig::default(),
        );
        let (orders, balance) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let client = NotReadyOnce { orders: Arc::clone(&orders), balance: Arc::clone(&balance) };
        let config = ReconcileConfig {
            startup_delay: Duration::ZERO,
            interval: None,
            not_ready_retry: retry,
            ..ReconcileConfig::default()
        };
        let driver = spawn_reconcile(
            &handle,
            vec![vike_tradehub_core::ReconcileLeg::sole_account_of(
                vike_model::Venue::Binance,
                Box::new(client),
            )],
            config,
            None,
        );
        let deadline = Instant::now() + Duration::from_secs(if expect_retry { 5 } else { 1 });
        while balance.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let got_second_pass = balance.load(Ordering::SeqCst) > 0;
        assert_eq!(
            got_second_pass,
            expect_retry,
            "retry period {retry:?}: the second pass {} come",
            if expect_retry { "must" } else { "must not" }
        );
        assert_eq!(orders.load(Ordering::SeqCst) >= 2, expect_retry);
        driver.shutdown();
        handle.shutdown_and_join();
    }
}

/// **W13c finding 3: the NOT READY retry runs the legs that were NOT READY, not every leg of the pass.**
/// One stuck leg (the link down, a prefetch owed) used to make the healthy ones refetch orders, fills,
/// positions and balance every retry period for a minute at boot (a rate-limit exposure on ctrader and
/// fxcm). Two legs: `bybit` is NOT READY on every call, `binance` is healthy. The stuck one is asked
/// again and again; the healthy one is asked once, by the pass that found the stuck one.
#[test]
fn a_not_ready_retry_asks_only_the_legs_that_were_not_ready() {
    use std::sync::atomic::AtomicU32;
    use vike_execution::recon::ReconcileClient;
    use vike_model::{FillReport, OrderStatusReport, PositionStatusReport};

    /// Counts every fetch of every kind; `ready` false = the leg is NOT READY.
    struct Leg {
        ready: bool,
        orders: Arc<AtomicU32>,
        fills: Arc<AtomicU32>,
        positions: Arc<AtomicU32>,
        balance: Arc<AtomicU32>,
    }
    impl ReconcileClient for Leg {
        fn fetch_order_status_reports(
            &self,
            _since: i64,
        ) -> Result<Vec<OrderStatusReport>, String> {
            self.orders.fetch_add(1, Ordering::SeqCst);
            if self.ready { Ok(Vec::new()) } else { Err("NOT READY: the link is down".to_string()) }
        }
        fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<FillReport>, String> {
            self.fills.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        }
        fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
            self.positions.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        }
        fn fetch_mass_status(
            &self,
            since: i64,
        ) -> Result<
            vike_execution::recon::ReconcileMassStatus,
            vike_execution::recon::ReconcileFetchError,
        > {
            composed_not_ready(self, since)
        }
        fn fetch_balance(&self) -> Result<Option<f64>, vike_execution::recon::ReconcileFetchError> {
            self.balance.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        }
    }
    let counters = || {
        (
            Arc::new(AtomicU32::new(0)),
            Arc::new(AtomicU32::new(0)),
            Arc::new(AtomicU32::new(0)),
            Arc::new(AtomicU32::new(0)),
        )
    };
    let (h_orders, h_fills, h_positions, h_balance) = counters();
    let (s_orders, s_fills, s_positions, s_balance) = counters();
    let healthy = Leg {
        ready: true,
        orders: Arc::clone(&h_orders),
        fills: Arc::clone(&h_fills),
        positions: Arc::clone(&h_positions),
        balance: Arc::clone(&h_balance),
    };
    let stuck = Leg {
        ready: false,
        orders: Arc::clone(&s_orders),
        fills: Arc::clone(&s_fills),
        positions: Arc::clone(&s_positions),
        balance: Arc::clone(&s_balance),
    };
    let handle = spawn_core(
        dyn_engine(
            Venue::Binance,
            "BTCUSDT",
            Box::new(RecordingClient::<OrderSessions>::default()),
        ),
        CoreConfig::default(),
    );
    let config = ReconcileConfig {
        startup_delay: Duration::ZERO,
        interval: None,
        not_ready_retry: Duration::from_millis(30),
        ..ReconcileConfig::default()
    };
    let driver = spawn_reconcile(
        &handle,
        vec![
            vike_tradehub_core::ReconcileLeg::sole_account_of(
                vike_model::Venue::Binance,
                Box::new(healthy),
            ),
            vike_tradehub_core::ReconcileLeg::sole_account_of(
                vike_model::Venue::Bybit,
                Box::new(stuck),
            ),
        ],
        config,
        None,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while s_orders.load(Ordering::SeqCst) < 6 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(s_orders.load(Ordering::SeqCst) >= 6, "the stuck leg is asked again and again");
    // The stuck leg never got past its orders fetch; the healthy one ran ONE whole leg, at the first pass.
    assert_eq!(
        (
            h_orders.load(Ordering::SeqCst),
            h_fills.load(Ordering::SeqCst),
            h_positions.load(Ordering::SeqCst),
            h_balance.load(Ordering::SeqCst)
        ),
        (1, 1, 1, 1),
        "a healthy leg is fetched once, not once per retry of its neighbour"
    );
    assert_eq!(s_balance.load(Ordering::SeqCst), 0, "a NOT READY leg skips its balance fetch");
    driver.shutdown();
    handle.shutdown_and_join();
}
