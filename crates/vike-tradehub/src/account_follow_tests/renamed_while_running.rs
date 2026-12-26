//! A renamed running account keeps its one engine under the label it started with.

use vike_model::{GridSource, VenueAdapterDeclarationView};
use vike_tradehub_core::test_support::arming_row::arming_row;
use vike_tradehub_core::test_support::doubles::NoopClient;
use vike_tradehub_core::test_support::risk::budget;
use vike_tradehub_core::{
    AdapterBind, ArmingTable, RuntimeAssembly, RuntimeConfig, VenueBackendScript,
    assemble_runtime_with_preflight,
};

use super::*;

/// Row 1, `venue`'s default demo account, and row 2, labelled `label` at `tier`, `active` as stated.
pub(super) fn rows(
    venue: &str,
    label: &str,
    tier: vike_model::AccountTier,
    active: bool,
) -> AccountDirectory {
    AdapterPolicy::default()
        .with_account(venue, &AccountLabel::Default, Demo)
        .with_account_row(vike_secrets::AccountRow {
            id: 2,
            venue: venue.to_string(),
            tier,
            label: Some(label.to_string()),
            venue_account_id: None,
            parent_id: None,
            active,
            last_verified_at: None,
            max_exposure: None,
            leverage: None,
            symbol: vike_secrets::fixture_account_symbol(venue).map(str::to_string),
            margin_mode: None,
            facts: Default::default(),
        })
        .accounts
}

/// A bybit backend arming `labels` at `demo`, whose one adapter start (`start`, a route key) binds.
pub(super) fn backend(labels: &[AccountLabel], start: &str) -> Arc<dyn VenueBackend> {
    let facts = BTreeMap::from([(
        "bybit".to_string(),
        VenueAdapterDeclarationView {
            adapter_present: true,
            addresses_accounts: true,
            takes_reconcile_trigger: false,
            grid_source: GridSource::NoGrid,
            process_exclusive: None,
            clock_declaration_word: vike_model::ClockDeclarationKind::NotWired,
        },
    )]);
    let armed = labels
        .iter()
        .map(|l| arming_row("bybit", *l, Demo, Some(Demo), ArmingBlock::None))
        .collect();
    let bind = AdapterBind {
        client: Box::new(NoopClient),
        reconcile: None,
        bound_tier: Demo,
        grid: None,
        contract_value: None,
        margin_mode: None,
        leg_grids: Vec::new(),
        leverage_cap: None,
        account_currency: None,
        native_time_release: false,
        broker_code_len: 0,
        mount_symbol: None,
    };
    Arc::new(VenueBackendScript::new(ArmingTable::new(facts, armed)).script_start(start, Ok(bind)))
}

/// The node and the gatewayhub as `AccountFollowWorldLive` meets them: starts and stops go to the REAL [`HotAccounts`] of an
/// assembled core, and every adapter start opens a gatewayhub session on the row's keys. The gatewayhub keys a
/// session by `(venue, label)` (`vike_gatewayhub`'s `AccountSessions::session_for`), so `sessions` holds route keys:
/// opened by a start that came up, closed by the stop's detach (`AccountFollowWorldLive::settle`).
struct Node {
    hot: HotAccounts,
    rows: AccountDirectory,
    committed: bool,
    sessions: BTreeSet<String>,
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
        route_key: vike_model::accounts::account_keys::AccountRef,
        tier: Option<vike_model::AccountTier>,
        stop: AccountStop<'_>,
    ) -> ArmingNotRunningView {
        let (reason, block) = stop.entry_words(&[]);
        let entry = ArmingNotRunningView {
            account: AccountNamed::of(venue, *label),
            tier,
            refusal_id: reason.error(),
            reason: reason.to_string(),
            block,
        };
        assert_eq!(entry.account_key(), Some(route_key));
        entry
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
        false
    }
}

/// Commit `rows` (another connection's write) and let the watcher follow them.
fn commit(watcher: &mut AccountFollowWatcher<Node>, rows: AccountDirectory) {
    watcher.world.rows = rows;
    watcher.world.committed = true;
    watcher.tick();
}

fn sessions(keys: &[&str]) -> BTreeSet<String> {
    keys.iter().map(|k| (*k).to_string()).collect()
}

/// Through the real node: row 2 runs as `OLD`, is renamed `NEW` while it runs, then deactivated and activated.
/// The rename starts nothing and opens no session (the account keeps its one engine and its one lease under
/// `OLD`); the deactivation stops THAT engine; the next start is under `NEW`.
#[test]
fn a_renamed_running_account_keeps_its_one_engine_and_its_one_lease() {
    let boot = AdapterPolicy::default().with_account("bybit", &AccountLabel::Default, Demo);
    let node = assemble_runtime_with_preflight(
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
    let RuntimeAssembly { handle: core, hot, forwarder_stop, .. } = node;
    let running = hot.running_route_keys();
    let world = Node { hot, rows: boot.accounts, committed: false, sessions: BTreeSet::new() };
    let mut watcher = AccountFollowWatcher::new(world, running, Vec::new());

    commit(&mut watcher, rows("bybit", "OLD", Demo, true));
    assert_eq!(
        watcher.world.hot.running_route_keys(),
        [
            vike_execution::testing::account_key("bybit"),
            vike_execution::testing::account_key("bybit#OLD")
        ]
    );
    assert_eq!(watcher.world.sessions, sessions(&["bybit#OLD"]));

    commit(&mut watcher, rows("bybit", "NEW", Demo, true));
    assert_eq!(
        watcher.world.hot.running_route_keys(),
        [
            vike_execution::testing::account_key("bybit"),
            vike_execution::testing::account_key("bybit#OLD")
        ],
        "the rename started a second engine on row 2"
    );
    assert_eq!(
        watcher.world.sessions,
        sessions(&["bybit#OLD"]),
        "the rename opened a second gatewayhub session on row 2's keys"
    );

    commit(&mut watcher, rows("bybit", "NEW", Demo, false));
    assert_eq!(
        watcher.world.hot.running_route_keys(),
        [vike_execution::testing::account_key("bybit")],
        "deactivating the renamed row stops the engine that runs it"
    );
    assert!(watcher.world.sessions.is_empty(), "and closes its session");

    commit(&mut watcher, rows("bybit", "NEW", Demo, true));
    assert_eq!(
        watcher.world.hot.running_route_keys(),
        [
            vike_execution::testing::account_key("bybit"),
            vike_execution::testing::account_key("bybit#NEW")
        ]
    );
    assert_eq!(watcher.world.sessions, sessions(&["bybit#NEW"]), "the new label takes effect");

    drop(watcher);
    forwarder_stop.store(true, Ordering::Relaxed);
    core.shutdown_and_join();
}

/// A rename that also changes the row's TIER: the engine under the old label is stopped (its tier differs), and
/// the start that follows is under the new label at the new tier. One stop, one start, never two engines.
#[test]
fn a_renamed_account_whose_tier_changed_restarts_under_its_new_label() {
    let world = Scripted::default();
    world.directory(rows("binance", "OLD", Demo, true));
    let running = vec![
        vike_execution::testing::account_key("binance"),
        vike_execution::testing::account_key("binance#OLD"),
    ];
    let mut watcher = AccountFollowWatcher::new(world.clone(), running, Vec::new());

    world.directory(rows("binance", "NEW", Live, true));
    world.change();
    world.next_start(started("binance#NEW", Live));
    watcher.tick();
    assert_eq!(world.stops(), ["binance#OLD"], "the old label's engine is stopped");
    assert_eq!(world.started(), ["binance#NEW"], "and the account starts under its new label");
    assert!(!watcher.running.contains_key(&vike_execution::testing::account_key("binance#OLD")));
    assert_eq!(
        watcher.running.get(&vike_execution::testing::account_key("binance#NEW")),
        Some(&Some(Live))
    );
}

/// A rename alone, on the scripted world: nothing is stopped, nothing started, and the engine that runs is
/// still the one under the old label.
#[test]
fn a_rename_alone_stops_nothing_and_starts_nothing() {
    let world = Scripted::default();
    world.directory(rows("binance", "OLD", Demo, true));
    let running = vec![
        vike_execution::testing::account_key("binance"),
        vike_execution::testing::account_key("binance#OLD"),
    ];
    let mut watcher = AccountFollowWatcher::new(world.clone(), running, Vec::new());

    world.directory(rows("binance", "NEW", Demo, true));
    world.change();
    watcher.tick();
    assert!(world.stops().is_empty(), "{:?}", world.stops());
    assert!(world.started().is_empty(), "{:?}", world.started());
    assert!(watcher.running.contains_key(&vike_execution::testing::account_key("binance#OLD")));
}
