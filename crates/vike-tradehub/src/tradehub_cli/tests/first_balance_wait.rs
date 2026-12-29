//! **The engine takes the venue's balance before the door opens** (decision 0246): the boot's reconcile driver is
//! mounted by `first_balance::mount_reconcile_driver`, which holds the start until every leg's first balance has
//! reached its engine (bounded), tells the door which accounts it is still waiting for, and leaves a failed read
//! refused BY NAME with the reason while every other account trades. A real core thread and a real driver; the venue
//! is a scripted reconcile client.

use super::first_balance::{BootWait, mount_reconcile_driver};
use super::*;
use crate::server::symbol_admission::AccountReadiness;
use crate::venue_backend::gateway::trade_lease_registry::TradeLeaseRegistry;
use std::time::Duration;
use vike_execution::recon::ReconcileClient;
use vike_log::poll::wait_until;
use vike_model::{FillReport, OrderStatusReport, PositionStatusReport};
use vike_order_sessions::OrderSessions;
use vike_tradehub_core::{ReconcileConfig, ReconcileLeg};

/// A venue whose balance read answers as told, but only once `release` is raised.
struct Venue {
    balance: Result<Option<f64>, String>,
    release: Arc<AtomicBool>,
}

impl Venue {
    /// A venue that answers at once.
    fn answering(balance: Result<Option<f64>, String>) -> Box<dyn ReconcileClient> {
        Box::new(Venue { balance, release: Arc::new(AtomicBool::new(true)) })
    }

    /// A venue that answers `balance` only when the returned flag is raised.
    fn held_back(balance: f64) -> (Box<dyn ReconcileClient>, Arc<AtomicBool>) {
        let release = Arc::new(AtomicBool::new(false));
        (Box::new(Venue { balance: Ok(Some(balance)), release: Arc::clone(&release) }), release)
    }
}

impl ReconcileClient for Venue {
    fn fetch_order_status_reports(&self, _since: i64) -> Result<Vec<OrderStatusReport>, String> {
        Ok(Vec::new())
    }
    fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<FillReport>, String> {
        Ok(Vec::new())
    }
    fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
        Ok(Vec::new())
    }
    fn fetch_balance(&self) -> Result<Option<f64>, vike_execution::recon::ReconcileFetchError> {
        while !self.release.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.balance.clone().map_err(vike_execution::recon::ReconcileFetchError::unclassified)
    }
}

/// A live core with ONE `binance` engine on a seed of 1000, the shape `stop_and_deadlines` builds.
fn core() -> CoreHandle {
    use vike_execution::testing::RecordingClient;
    use vike_execution::{Account, BalanceMode, Engine};
    use vike_risk::RiskGate;
    let engine = Engine::new(
        Account::new(1_000.0, vike_model::Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(vike_model::RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        vike_model::Venue::Binance,
        "BTCUSDT",
    );
    vike_core::spawn_core(engine, vike_core::CoreConfig::default())
}

fn quick_pass() -> ReconcileConfig {
    ReconcileConfig { startup_delay: Duration::from_millis(50), ..ReconcileConfig::default() }
}

fn wait_of(bound: Duration, stop: Option<&AtomicBool>) -> BootWait<'_> {
    BootWait { progress: None, stop, bound }
}

/// Whether the published `binance` engine block is on the venue's figure (`Authoritative`), and its equity.
fn engine_state(handle: &CoreHandle) -> Option<(vike_execution::BalanceMode, f64)> {
    handle
        .snapshot()
        .portfolio
        .venues
        .iter()
        .find(|b| b.route_key == vike_execution::testing::account_key("binance"))
        .map(|b| (b.balance_mode, b.equity))
}

/// **The start does not return, and so the door does not open, until the venue's balance is on the engine.**
/// The venue answers slowly: while it has not, the mount is still waiting, the door holds the account (and says
/// why) and the engine is on its seed; the moment the venue answers the mount returns, the door lets the account
/// trade, and the engine is on the venue's figure.
///
/// ⚠ KILL PROOF: make `mount_reconcile_driver` spawn the driver and return (the pre-0246 boot): the observer
/// finds the mount already returned and the door not holding the account.
#[test]
fn the_mount_returns_only_when_the_venues_balance_has_reached_the_engine() {
    let handle = core();
    let facts = TradeLeaseRegistry::default();
    let (client, release) = Venue::held_back(4_999.625);
    let leg = ReconcileLeg::sole_account_of(vike_model::Venue::Binance, client);
    let returned = AtomicBool::new(false);
    // (the mount was still waiting, the door held the account) as seen once the door holds it, before the venue
    // answers. Waited for, not slept for: a start thread stalled past a fixed half second had not announced it yet.
    let seen = std::sync::Mutex::new(None::<(bool, bool)>);

    let driver = std::thread::scope(|scope| {
        scope.spawn(|| {
            let held = wait_until(Duration::from_secs(10), || {
                facts.awaiting_balance(vike_execution::testing::account_key("binance")).is_some()
            });
            *seen.lock().expect("the observation") = Some((!returned.load(Ordering::SeqCst), held));
            release.store(true, Ordering::SeqCst);
        });
        let driver = mount_reconcile_driver(
            &handle,
            vec![leg],
            quick_pass(),
            None,
            Some(&facts),
            &wait_of(Duration::from_secs(30), None),
        );
        returned.store(true, Ordering::SeqCst);
        driver
    });

    assert_eq!(
        *seen.lock().expect("the observation"),
        Some((true, true)),
        "before the venue answered, the start must still be waiting and the door holding the account"
    );
    assert_eq!(
        facts.awaiting_balance(vike_execution::testing::account_key("binance")),
        None,
        "the balance landed: the door is open"
    );
    assert!(
        wait_until(Duration::from_secs(10), || {
            engine_state(&handle)
                .is_some_and(|(mode, _)| mode == vike_execution::BalanceMode::Authoritative)
        }),
        "the engine never took the venue's balance: {:?}",
        engine_state(&handle)
    );
    let (_, equity) = engine_state(&handle).expect("published");
    assert!((equity - 4_999.625).abs() < 1e-6, "the venue's figure, not the seed: {equity}");
    driver.shutdown();
    handle.shutdown_and_join();
}

/// **A failed balance read keeps THAT account refused, by name and with the venue's words, and costs the other
/// account nothing.** Two accounts of one node: the default one's venue answers, the ALT one's balance read fails
/// (a 401). The start returns as soon as the pass has been over both legs (an error is an answer, the bound is for a
/// venue that says nothing), and the door holds ALT with the reason while `binance` is open.
#[test]
fn a_failed_balance_read_refuses_that_account_with_the_reason_and_the_other_account_trades() {
    let handle = core();
    let facts = TradeLeaseRegistry::default();
    let legs = vec![
        ReconcileLeg::sole_account_of(
            vike_model::Venue::Binance,
            Venue::answering(Ok(Some(4_999.625))),
        ),
        ReconcileLeg::account(
            vike_model::Venue::Binance,
            vike_execution::testing::account_key("binance#ALT"),
            Venue::answering(Err("balance 401 invalid API-key".to_string())),
        ),
    ];

    let started = std::time::Instant::now();
    let driver = mount_reconcile_driver(
        &handle,
        legs,
        quick_pass(),
        None,
        Some(&facts),
        &wait_of(Duration::from_secs(120), None),
    );
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "a read the venue answered with an error does not sit out the bound: the start ends once the pass has been \
         over both legs"
    );

    assert_eq!(
        facts.awaiting_balance(vike_execution::testing::account_key("binance")),
        None,
        "the account whose balance landed trades"
    );
    let held = facts
        .awaiting_balance(vike_execution::testing::account_key("binance#ALT"))
        .expect("the failed read keeps ALT refused");
    assert!(
        held.why.contains("balance fetch failed: balance 401 invalid API-key"),
        "the venue's words reach the door: {held:?}"
    );
    driver.shutdown();
    handle.shutdown_and_join();
}

/// **A stop request ends the start's wait at once** (a SIGTERM during the boot must not sit out the bound), and
/// leaves the door holding the account the venue never answered.
#[test]
fn a_stop_request_ends_the_wait_and_the_door_keeps_holding_the_account() {
    let handle = core();
    let facts = TradeLeaseRegistry::default();
    let (client, release) = Venue::held_back(4_999.625);
    let leg = ReconcileLeg::sole_account_of(vike_model::Venue::Binance, client);
    let stop = AtomicBool::new(false);
    let returned = AtomicBool::new(false);
    let waiting_when_stopped = AtomicBool::new(false);

    let started = std::time::Instant::now();
    let driver = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            waiting_when_stopped.store(!returned.load(Ordering::SeqCst), Ordering::SeqCst);
            stop.store(true, Ordering::SeqCst);
        });
        let driver = mount_reconcile_driver(
            &handle,
            vec![leg],
            quick_pass(),
            None,
            Some(&facts),
            &wait_of(Duration::from_secs(300), Some(&stop)),
        );
        returned.store(true, Ordering::SeqCst);
        driver
    });

    assert!(waiting_when_stopped.load(Ordering::SeqCst), "premise: the start was waiting");
    assert!(started.elapsed() < Duration::from_secs(60), "the stop request did not end the wait");
    assert!(
        facts.awaiting_balance(vike_execution::testing::account_key("binance")).is_some(),
        "the account is still held"
    );
    release.store(true, Ordering::SeqCst);
    driver.shutdown();
    handle.shutdown_and_join();
}

/// A mount with no reconcile leg (nothing armed, every venue paper) waits for nothing and announces nothing.
#[test]
fn a_mount_with_no_leg_waits_for_nothing_and_holds_nothing() {
    let handle = core();
    let facts = TradeLeaseRegistry::default();
    let started = std::time::Instant::now();
    let driver = mount_reconcile_driver(
        &handle,
        Vec::new(),
        quick_pass(),
        None,
        Some(&facts),
        &wait_of(Duration::from_secs(300), None),
    );
    assert!(started.elapsed() < Duration::from_secs(60), "nothing to wait for");
    assert_eq!(facts.awaiting_balance(vike_execution::testing::account_key("binance")), None);
    driver.shutdown();
    handle.shutdown_and_join();
}
