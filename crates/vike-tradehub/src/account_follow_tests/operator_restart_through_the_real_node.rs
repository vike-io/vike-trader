//! The operator's restart of one account through the REAL node (decision 0314).

use vike_tradehub_core::test_support::risk::budget;
use vike_tradehub_core::{RuntimeAssembly, RuntimeConfig, assemble_runtime_with_preflight};

use super::renamed_while_running::{backend, rows};
use super::*;

/// The node as the production world meets it: starts and stops on the REAL [`HotAccounts`], a gatewayhub session per
/// account that came up (route keys), and the operator's restarts handed over as the door hands them.
struct Node {
    hot: HotAccounts,
    rows: AccountDirectory,
    committed: bool,
    sessions: BTreeSet<String>,
    /// The next start of a labelled account is refused by the venue (`adapter failed`), as an expired demo is.
    refuse_next: bool,
    restart_asks: Vec<AccountRestartAsk>,
    session_restarts: Vec<String>,
    exposure: bool,
}

impl AccountFollowWorld for Node {
    fn rows_changed(&mut self) -> Result<bool, String> {
        Ok(std::mem::take(&mut self.committed))
    }
    fn accounts(&mut self) -> AccountDirectory {
        self.rows.clone()
    }
    fn start(
        &mut self,
        accounts: &AccountDirectory,
        venue: &str,
        label: &AccountLabel,
    ) -> HotAccountStart {
        if !label.is_default() && std::mem::take(&mut self.refuse_next) {
            return HotAccountStart::NotRunning(ArmingNotRunning {
                venue: venue.to_string(),
                account: *label,
                tier: Some(Demo),
                block: ArmingBlock::AdapterFailed,
            });
        }
        let key = crate::server::symbol_admission::account_of(venue, *label)
            .expect("a roster venue")
            .word();
        let backend = backend(&[AccountLabel::Default, *label], &key);
        let outcome = self.hot.start_account(&backend, accounts.clone(), venue, label, None);
        if matches!(outcome, HotAccountStart::Started { .. }) {
            self.sessions.insert(key);
        }
        outcome
    }
    fn publish_not_running(&mut self, _: &[ArmingNotRunningView]) {}
    fn stopping(
        &mut self,
        venue: &str,
        label: &AccountLabel,
        _: vike_model::accounts::account_keys::AccountRef,
        tier: Option<vike_model::AccountTier>,
        stop: AccountStop<'_>,
    ) -> ArmingNotRunningView {
        let (reason, block) = stop.entry_words(&[]);
        ArmingNotRunningView {
            account: AccountNamed::of(venue, *label),
            tier,
            refusal_id: reason.error(),
            reason: reason.to_string(),
            block,
        }
    }
    fn stop(&mut self, entry: &ArmingNotRunningView) -> HotAccountStop {
        self.hot.stop_account(entry.clone(), None)
    }
    fn settle(&mut self, stopped: &[ArmingNotRunningView]) {
        for nr in stopped {
            let key = nr.account_key().expect("a stopped account's key");
            let _ = self.hot.detach_account(key);
            self.sessions.remove(&key.word());
        }
    }
    fn now(&mut self) -> Instant {
        Instant::now()
    }
    fn has_exposure(&mut self, _: vike_model::accounts::account_keys::AccountRef) -> bool {
        self.exposure
    }
    fn take_restarts(&mut self) -> Vec<AccountRestartAsk> {
        std::mem::take(&mut self.restart_asks)
    }
    fn restart_session(
        &mut self,
        route_key: vike_model::accounts::account_keys::AccountRef,
    ) -> Result<(), RefusalTradehubAccountRestart> {
        self.session_restarts.push(route_key.word());
        Ok(())
    }
}

/// A node running bybit's default demo account, and the watcher over it.
fn node() -> (AccountFollowWatcher<Node>, vike_core::CoreHandle, Arc<AtomicBool>) {
    let boot = AdapterPolicy::default().with_account("bybit", &AccountLabel::Default, Demo);
    let RuntimeAssembly { handle, hot, forwarder_stop, .. } = assemble_runtime_with_preflight(
        RuntimeConfig {
            backend: backend(&[AccountLabel::Default], "bybit"),
            properties_rec: None,
            seed_cash: 10_000.0,
            reconcile_enabled: false,
            core_config: vike_core::CoreConfig::default(),
            risk_profile: Some(budget()),
            policy: boot.clone(),
        },
        &vike_tradehub_core::preflight::PreflightReport::default(),
    )
    .expect("a scripted node assembles");
    let running = hot.running_route_keys();
    let world = Node {
        hot,
        rows: boot.accounts,
        committed: false,
        sessions: BTreeSet::from(["bybit".to_string()]),
        refuse_next: false,
        restart_asks: Vec::new(),
        session_restarts: Vec::new(),
        exposure: false,
    };
    (AccountFollowWatcher::new(world, running, Vec::new()), handle, forwarder_stop)
}

/// The operator asks for `route_key` (its engine too with `engine`), and the watcher's next poll answers.
fn restart(
    watcher: &mut AccountFollowWatcher<Node>,
    route_key: &str,
    engine: bool,
) -> AccountRestartOutcome {
    let (answer, receiver) = std::sync::mpsc::channel();
    let key = vike_execution::testing::account_key(route_key);
    watcher.world.restart_asks.push(AccountRestartAsk { key, engine, answer });
    watcher.tick();
    receiver.try_recv().expect("answered in the poll that took it")
}

fn keys(words: &[&str]) -> Vec<vike_model::accounts::account_keys::AccountRef> {
    words.iter().map(|w| vike_execution::testing::account_key(w)).collect()
}

fn stop(core: vike_core::CoreHandle, forwarder_stop: &AtomicBool) {
    forwarder_stop.store(true, Ordering::Relaxed);
    core.shutdown_and_join();
}

/// **A NOT RUNNING account asked again joins the running core, and the other account keeps running untouched.**
/// The venue refused `ALT`'s first start (an expired demo); nothing in the rows moves when it is renewed at the
/// venue, so it stays parked; the operator's restart starts it on the real core, and the default account's engine
/// and gatewayhub session were never stopped, detached or restarted.
#[test]
fn a_not_running_account_asked_again_joins_the_core_and_the_other_keeps_running() {
    let (mut watcher, core, forwarder_stop) = node();
    watcher.world.refuse_next = true;
    watcher.world.rows = rows("bybit", "ALT", Demo, true);
    watcher.world.committed = true;
    watcher.tick();
    assert_eq!(watcher.world.hot.running_route_keys(), keys(&["bybit"]), "refused, parked");

    assert_eq!(restart(&mut watcher, "bybit#ALT", false), AccountRestartOutcome::Started);
    assert_eq!(watcher.world.hot.running_route_keys(), keys(&["bybit", "bybit#ALT"]));
    assert_eq!(
        watcher.world.sessions,
        BTreeSet::from(["bybit".to_string(), "bybit#ALT".to_string()]),
        "the default account's session was never closed"
    );
    assert!(watcher.world.session_restarts.is_empty(), "no session was restarted");
    stop(core, &forwarder_stop);
}

/// **A RUNNING account's session restart touches no engine**: both engines run as before, no account is stopped,
/// and exactly that account's session is asked to restart.
#[test]
fn a_running_accounts_session_restart_keeps_every_engine() {
    let (mut watcher, core, forwarder_stop) = node();
    watcher.world.rows = rows("bybit", "ALT", Demo, true);
    watcher.world.committed = true;
    watcher.tick();
    assert_eq!(watcher.world.hot.running_route_keys(), keys(&["bybit", "bybit#ALT"]));

    assert_eq!(restart(&mut watcher, "bybit#ALT", false), AccountRestartOutcome::SessionRestarting);
    assert_eq!(watcher.world.session_restarts, ["bybit#ALT"]);
    assert_eq!(watcher.world.hot.running_route_keys(), keys(&["bybit", "bybit#ALT"]));
    assert_eq!(
        watcher.world.sessions,
        BTreeSet::from(["bybit".to_string(), "bybit#ALT".to_string()]),
        "no lease was closed"
    );
    stop(core, &forwarder_stop);
}

/// **An ENGINE restart is refused while the account holds something, and replaces the engine when it is flat**:
/// refused, both engines run on; flat, `ALT`'s engine is stopped, its session closed and a new engine started
/// under the same route key, and the default account is untouched throughout.
#[test]
fn an_engine_restart_is_refused_while_it_holds_and_replaces_the_engine_when_flat() {
    let (mut watcher, core, forwarder_stop) = node();
    watcher.world.rows = rows("bybit", "ALT", Demo, true);
    watcher.world.committed = true;
    watcher.tick();

    watcher.world.exposure = true;
    let refused = restart(&mut watcher, "bybit#ALT", true);
    assert!(
        matches!(
            refused,
            AccountRestartOutcome::Refused(RefusalTradehubAccountRestart::HoldsSomething { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(watcher.world.hot.running_route_keys(), keys(&["bybit", "bybit#ALT"]));

    watcher.world.exposure = false;
    assert_eq!(restart(&mut watcher, "bybit#ALT", true), AccountRestartOutcome::EngineRestarted);
    assert_eq!(watcher.world.hot.running_route_keys(), keys(&["bybit", "bybit#ALT"]));
    assert!(watcher.world.sessions.contains("bybit"), "the default account's session stayed");
    assert!(watcher.world.session_restarts.is_empty());
    stop(core, &forwarder_stop);
}
