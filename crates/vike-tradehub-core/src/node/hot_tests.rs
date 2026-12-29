//! `HotAccounts`: one more account in a RUNNING node (decision 0169, slices S1 to S3), over a
//! `VenueBackendScript`: the engine joins the core, a refusal is that one account's, the guards reach no
//! venue, the reconcile leg arrives in the order the core needs, a `live` account crosses the gates the
//! boot crosses, and a venue the node mounted nothing for gets its first engine appended.

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vike_model::Venue;

use vike_config::ArmingAccount;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{AccountTier, ArmingBlock, GridSource, VenueAdapterDeclarationView};

use super::{HotAccountStart, HotAccountStop};
use crate::empty_report_fetches;
use crate::test_support::arming_row::arming_row;
use crate::test_support::doubles::{EmptyReconcile, NoopClient};
use crate::test_support::risk::budget;
use crate::{
    AdapterBind, AdapterPolicy, ArmingRow, ArmingTable, PreflightPlan, PreflightQuery,
    ReconcileLegChange, VenueBackend, VenueBackendError, VenueBackendScript,
    VenueBackendScriptCall,
};
use vike_log::poll::wait_until;
use vike_model::NetReading;
use vike_model::{CredentialGap, ServerTimeGap};

fn alt() -> AccountLabel {
    AccountLabel::parse("ALT").expect("a legal label")
}

fn row(
    label: AccountLabel,
    tier: AccountTier,
    effective: Option<AccountTier>,
    block: ArmingBlock,
) -> ArmingRow {
    arming_row("bybit", label, tier, effective, block)
}

fn facts(adapter_present: bool) -> VenueAdapterDeclarationView {
    VenueAdapterDeclarationView {
        adapter_present,
        addresses_accounts: true,
        takes_reconcile_trigger: false,
        grid_source: GridSource::NoGrid,
        clock_declaration_word: vike_model::ClockDeclarationKind::NotWired,
    }
}

/// A table of `venues` (adapter present or not, as stated) holding `rows`.
fn table_of(venues: &[&str], adapter_present: bool, rows: Vec<ArmingRow>) -> ArmingTable {
    let facts: BTreeMap<String, VenueAdapterDeclarationView> =
        venues.iter().map(|v| ((*v).to_string(), facts(adapter_present))).collect();
    ArmingTable::new(facts, rows)
}

/// A table of ONE venue (`bybit`, adapter present) holding `rows`.
fn table(rows: Vec<ArmingRow>) -> ArmingTable {
    table_of(&["bybit"], true, rows)
}

fn armed_at(label: AccountLabel, tier: AccountTier) -> ArmingRow {
    row(label, tier, Some(tier), ArmingBlock::None)
}

fn armed(label: AccountLabel) -> ArmingRow {
    armed_at(label, AccountTier::Demo)
}

fn armed_on(venue: &'static str, label: AccountLabel) -> ArmingRow {
    arming_row(venue, label, AccountTier::Demo, Some(AccountTier::Demo), ArmingBlock::None)
}

fn bind_at(recon: bool, tier: AccountTier) -> AdapterBind {
    AdapterBind {
        client: Box::new(NoopClient),
        reconcile: recon
            .then(|| Box::new(EmptyReconcile) as Box<dyn vike_execution::recon::ReconcileClient>),
        bound_tier: tier,
        grid: None,
        contract_value: None,
        margin_mode: None,
        leg_grids: Vec::new(),
        leverage_cap: None,
        account_currency: None,
        native_time_release: false,
        broker_code_len: 0,
        mount_symbol: None,
    }
}

fn bind(recon: bool) -> AdapterBind {
    bind_at(recon, AccountTier::Demo)
}

fn demo_policy() -> AdapterPolicy {
    AdapterPolicy::default().with_account("bybit", &AccountLabel::Default, AccountTier::Demo)
}

/// `Arc<dyn VenueBackend>` of a scripted backend that the test keeps a handle to (its `calls()`).
fn dynb<B: VenueBackend + 'static>(backend: &Arc<B>) -> Arc<dyn VenueBackend> {
    Arc::clone(backend) as Arc<dyn VenueBackend>
}

/// A node running `venue`'s default demo account, over a backend that arms exactly that.
fn node_on(venue: &'static str, recon_enabled: bool) -> crate::RuntimeAssembly {
    node_with(venue, recon_enabled, 10_000.0, budget())
}

/// [`node_on`] with the equity seed every extra engine gets and the operator's `[risk]` budget stated.
fn node_with(
    venue: &'static str,
    recon_enabled: bool,
    seed_cash: f64,
    risk: vike_model::ProfileRisk,
) -> crate::RuntimeAssembly {
    node_after(venue, recon_enabled, seed_cash, risk, &crate::preflight::PreflightReport::default())
}

/// [`node_with`] assembled after the boot preflight `report`.
fn node_after(
    venue: &'static str,
    recon_enabled: bool,
    seed_cash: f64,
    risk: vike_model::ProfileRisk,
    report: &crate::preflight::PreflightReport,
) -> crate::RuntimeAssembly {
    let policy =
        AdapterPolicy::default().with_account(venue, &AccountLabel::Default, AccountTier::Demo);
    let backend: Arc<dyn VenueBackend> = Arc::new(
        VenueBackendScript::new(table_of(
            &[venue],
            true,
            vec![armed_on(venue, AccountLabel::Default)],
        ))
        .script_start(venue, Ok(bind(recon_enabled))),
    );
    let config = crate::RuntimeConfig {
        backend,
        properties_rec: None,
        seed_cash,
        reconcile_enabled: recon_enabled,
        core_config: vike_core::CoreConfig::default(),
        risk_profile: Some(risk),
        policy,
    };
    crate::assemble_runtime_with_preflight(config, report).expect("a scripted node assembles")
}

/// A node running `bybit`'s default demo account, over a backend that arms exactly that.
fn running_node(recon_enabled: bool) -> crate::RuntimeAssembly {
    node_on("bybit", recon_enabled)
}

/// The number of engine blocks the core PUBLISHES right now. A fresh core publishes nothing until
/// something marks it dirty, so this pokes it (a state it already has) and waits for the publish.
fn venues_now(node: &crate::RuntimeAssembly) -> usize {
    let before = node.handle.snapshot().sequence;
    node.handle
        .send_command(vike_execution::Command::SetTradingState(vike_model::TradingState::Active));
    let deadline = Instant::now() + Duration::from_secs(10);
    while node.handle.snapshot().sequence == before && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    node.handle.snapshot().portfolio.venues.len()
}

fn wait_for_venues(node: &crate::RuntimeAssembly, want: usize) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if node.handle.snapshot().portfolio.venues.len() == want {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// The route keys of the engine blocks the core publishes, in the core's order, as [`published_word`] spells them.
fn published_keys(node: &crate::RuntimeAssembly) -> Vec<String> {
    node.handle.snapshot().portfolio.venues.iter().map(published_word).collect()
}

/// A published block's key as a test names it: the account's word, ending in `vike_execution::RETIRED_ROUTE_KEY_SUFFIX`
/// for a stand-in (a placeholder), the spelling the journal writes it under.
fn published_word(block: &vike_execution::VenueBlock) -> String {
    let suffix = if block.stand_in { vike_execution::RETIRED_ROUTE_KEY_SUFFIX } else { "" };
    format!("{}{suffix}", block.route_key)
}

/// The teardown a test must not forget: the forwarders drain-and-drop first, then the core stops.
fn stop(node: crate::RuntimeAssembly) {
    node.forwarder_stop.store(true, std::sync::atomic::Ordering::Relaxed);
    node.handle.shutdown_and_join();
}

/// The headline: a `demo` account on a venue the node already runs joins the RUNNING core. Nothing
/// restarts, the account that was running is still there, and the core publishes a second block.
#[test]
fn a_demo_account_on_a_mounted_venue_joins_the_running_core() {
    let mut node = running_node(false);
    assert_eq!(venues_now(&node), 1);
    assert!(
        node.hot.runs(vike_execution::testing::account_key("bybit"))
            && !node.hot.runs(vike_execution::testing::account_key("bybit#ALT"))
    );

    let hot_backend = Arc::new(
        VenueBackendScript::new(table(vec![armed(AccountLabel::Default), armed(alt())]))
            .script_start("bybit#ALT", Ok(bind(false))),
    );
    let rows = demo_policy().with_account("bybit", &alt(), AccountTier::Demo).accounts;
    let outcome = node.hot.start_account(&dynb(&hot_backend), rows, "bybit", &alt(), None);

    match outcome {
        HotAccountStart::Started { route_key, tier } => {
            assert_eq!(route_key, vike_execution::testing::account_key("bybit#ALT"));
            assert_eq!(tier, AccountTier::Demo);
        }
        other => panic!("expected the account to start, got {other:?}"),
    }
    assert!(
        node.hot.runs(vike_execution::testing::account_key("bybit#ALT")),
        "the node knows the account runs now"
    );
    assert!(wait_for_venues(&node, 2), "the core published the appended engine");
    // The account that was running was never asked for anything.
    assert!(
        hot_backend.calls().iter().all(
            |c| !matches!(c, VenueBackendScriptCall::Start { account, .. } if account.is_default())
        ),
        "only the new account was started: {:?}",
        hot_backend.calls()
    );
    stop(node);
}

/// **The account watcher's start (decision 0169) mounts a labelled account no mount names on the symbol its
/// ROW STATES**: a bybit demo row labelled `INV`, stating `BTCUSD`, joins the running core as an INVERSE
/// engine on `BTCUSD` (one contract one dollar, books in the settle coin BTC, decision 0258), never as a
/// second linear engine on the wired `BTCUSDT` beside the default account's (which would double-count the
/// one USDT wallet).
#[test]
fn a_labelled_row_stating_a_symbol_starts_its_engine_on_that_symbol() {
    let mut node = running_node(false);
    let inverse_value = AccountLabel::parse("INV").expect("a legal label");
    let inverse = vike_model::ContractValue::inverse(1.0);
    let hot_backend = Arc::new(
        VenueBackendScript::new(table(vec![armed(AccountLabel::Default), armed(inverse_value)]))
            .script_start(
                "bybit#INV",
                Ok(AdapterBind { contract_value: Some(inverse), ..bind(false) }),
            ),
    );
    let rows = demo_policy()
        .with_account_row(vike_secrets::AccountRow {
            id: 19,
            venue: "bybit".to_string(),
            tier: AccountTier::Demo,
            label: Some("INV".to_string()),
            venue_account_id: None,
            parent_id: None,
            active: true,
            last_verified_at: None,
            max_exposure: None,
            leverage: None,
            // bybit's inverse perpetual by its user name (decision 0290; the bare `BTCUSD` is a spot pair)
            symbol: Some("BTCUSD.P".to_string()),
            margin_mode: None,
            facts: Default::default(),
        })
        .accounts;
    match node.hot.start_account(&dynb(&hot_backend), rows, "bybit", &inverse_value, None) {
        HotAccountStart::Started { route_key, tier } => {
            assert_eq!(
                (route_key, tier),
                (vike_execution::testing::account_key("bybit#INV"), AccountTier::Demo)
            );
        }
        other => panic!("expected the account to start, got {other:?}"),
    }
    assert!(wait_for_venues(&node, 2), "the core published the appended engine");
    let snapshot = node.handle.snapshot();
    let block = snapshot
        .portfolio
        .venues
        .iter()
        .find(|v| v.route_key == vike_execution::testing::account_key("bybit#INV"))
        .expect("the INV engine is published");
    assert_eq!(block.symbol, "BTCUSD.P", "mounted on the row's symbol, not the wired BTCUSDT.P");
    assert_eq!(block.contract_value_of("BTCUSD.P"), inverse, "an INVERSE engine, Inverse(1)");
    assert_eq!(
        vike_catalog::inverse_settle_coin("bybit", &block.symbol).as_deref(),
        Some("BTC"),
        "its books are kept in BTC"
    );
    let default = snapshot
        .portfolio
        .venues
        .iter()
        .find(|v| v.route_key == vike_execution::testing::account_key("bybit"))
        .expect("default");
    assert_eq!(default.symbol, "BTCUSDT.P", "the default account stays on the wired symbol");
    stop(node);
}

/// Asking again for an account that runs is a no-op that reaches nothing.
#[test]
fn an_account_that_runs_is_not_started_twice() {
    let mut node = running_node(false);
    let backend = Arc::new(VenueBackendScript::new(table(vec![armed(AccountLabel::Default)])));
    let outcome = node.hot.start_account(
        &dynb(&backend),
        demo_policy().accounts,
        "bybit",
        &AccountLabel::Default,
        None,
    );
    assert!(matches!(outcome, HotAccountStart::AlreadyRunning), "{outcome:?}");
    assert!(backend.calls().is_empty(), "nothing was asked of the venue");
    stop(node);
}

/// A refusal is THAT account NOT RUNNING, with the backend's word, and the core is untouched.
#[test]
fn a_refused_start_is_that_one_account_not_running() {
    let mut node = running_node(false);
    let hot_backend = Arc::new(
        VenueBackendScript::new(table(vec![armed(AccountLabel::Default), armed(alt())]))
            .script_start(
                "bybit#ALT",
                Err(VenueBackendError::NotRunning(ArmingBlock::AdapterFailed)),
            ),
    );
    let rows = demo_policy().with_account("bybit", &alt(), AccountTier::Demo).accounts;
    match node.hot.start_account(&dynb(&hot_backend), rows, "bybit", &alt(), None) {
        HotAccountStart::NotRunning(nr) => {
            assert_eq!(nr.route_key(), "bybit#ALT");
            assert_eq!(nr.block, ArmingBlock::AdapterFailed);
        }
        other => panic!("expected NOT RUNNING, got {other:?}"),
    }
    assert!(!node.hot.runs(vike_execution::testing::account_key("bybit#ALT")));
    assert_eq!(venues_now(&node), 1, "no engine joined the core");
    stop(node);
}

/// **One reason, one `ARMING:` error.** The watcher asks an unreachable venue again on its backoff, and each
/// ask used to say the same error (the CI box, 2026-12-23: 482 lines in four hours, burying every other one). The
/// same block again is silent above `debug`; a block that CHANGED is said, and so is the first one coming back.
#[tracing_test::traced_test]
#[test]
fn a_start_asked_again_says_its_arming_error_once_per_reason() {
    let mut node = running_node(false);
    let mut ask = |block: ArmingBlock| {
        let backend = Arc::new(
            VenueBackendScript::new(table(vec![armed(AccountLabel::Default), armed(alt())]))
                .script_start("bybit#ALT", Err(VenueBackendError::NotRunning(block))),
        );
        let rows = demo_policy().with_account("bybit", &alt(), AccountTier::Demo).accounts;
        match node.hot.start_account(&dynb(&backend), rows, "bybit", &alt(), None) {
            HotAccountStart::NotRunning(nr) => assert_eq!(nr.block, block),
            other => panic!("expected NOT RUNNING, got {other:?}"),
        }
    };
    let said = |want: usize| {
        logs_assert(move |lines: &[&str]| {
            let errors = lines
                .iter()
                .filter(|l| l.contains(" ERROR ") && l.contains("ARMING: bybit#ALT does NOT RUN"))
                .count();
            if errors == want {
                Ok(())
            } else {
                Err(format!("{errors} ARMING error(s), expected {want}: {lines:?}"))
            }
        });
    };
    ask(ArmingBlock::VenueUnreachable);
    said(1);
    ask(ArmingBlock::VenueUnreachable);
    ask(ArmingBlock::VenueUnreachable);
    said(1);
    ask(ArmingBlock::AdapterFailed);
    said(2);
    ask(ArmingBlock::VenueUnreachable);
    said(3);
    stop(node);
}

/// An account the FRESH table does not run is NOT RUNNING with the table's word, and the venue is
/// never asked to start it (no lease would be opened for an account the gatewayhub does not arm).
#[test]
fn a_row_the_fresh_table_does_not_run_is_never_dialled() {
    let mut node = running_node(false);
    let unarmed = row(alt(), AccountTier::Demo, None, ArmingBlock::NoCredentials);
    let hot_backend =
        Arc::new(VenueBackendScript::new(table(vec![armed(AccountLabel::Default), unarmed])));
    let rows = demo_policy().with_account("bybit", &alt(), AccountTier::Demo).accounts;
    match node.hot.start_account(&dynb(&hot_backend), rows, "bybit", &alt(), None) {
        HotAccountStart::NotRunning(nr) => assert_eq!(nr.block, ArmingBlock::NoCredentials),
        other => panic!("expected NOT RUNNING, got {other:?}"),
    }
    assert!(hot_backend.calls().is_empty(), "no adapter start was asked for");
    stop(node);
}

/// Slice S4: a `paper` account joins the running core as the simulator engine the boot would have built, and
/// it reaches no venue: the backend is not asked for a table, a start or a lease, so it starts with the
/// gatewayhub away too.
#[test]
fn a_paper_account_joins_the_running_core_and_reaches_no_venue() {
    let mut node = running_node(false);
    let backend = Arc::new(VenueBackendScript::new(table(vec![armed(AccountLabel::Default)])));
    let paper_rows = demo_policy().with_account("bybit", &alt(), AccountTier::Paper).accounts;
    let outcome = node.hot.start_account(&dynb(&backend), paper_rows, "bybit", &alt(), None);
    match outcome {
        HotAccountStart::Started { route_key, tier } => {
            assert_eq!(route_key, vike_execution::testing::account_key("bybit#ALT"));
            assert_eq!(tier, AccountTier::Paper);
        }
        other => panic!("expected the paper account to start, got {other:?}"),
    }
    assert!(backend.calls().is_empty(), "it touched no venue: {:?}", backend.calls());
    assert!(node.hot.runs(vike_execution::testing::account_key("bybit#ALT")));
    assert!(wait_for_venues(&node, 2), "the core published the appended engine");
    stop(node);
}

/// A backend whose gatewayhub is away: it can answer nothing.
struct GatewayDown;

impl VenueBackend for GatewayDown {
    fn arming_table(&self) -> Result<ArmingTable, VenueBackendError> {
        Err(VenueBackendError::Unavailable("the gatewayhub is away".to_string()))
    }
    fn preflight_plan(&self, _q: &PreflightQuery<'_>) -> Result<PreflightPlan, VenueBackendError> {
        unreachable!("a paper start asks no preflight")
    }
    fn server_time_ms(&self, _venue: &str, _tier: AccountTier) -> Result<i64, ServerTimeGap> {
        unreachable!("a paper start reads no clock")
    }
    fn authed_read(&self, _venue: &str) -> Result<(), CredentialGap> {
        unreachable!("a paper start reads no credential")
    }
    fn net_reading(&self) -> NetReading {
        NetReading::Unknown
    }
    fn report_not_running(&self, _venue: &str, _rows: &[ArmingAccount]) {}
    fn start_adapter(
        &self,
        _q: crate::AdapterStartQuery<'_>,
        _events: &vike_execution::EventSender,
        _trigger: Option<std::sync::mpsc::Sender<String>>,
    ) -> Result<AdapterBind, VenueBackendError> {
        unreachable!("a paper start opens no lease")
    }
    fn record_identity(
        &self,
        _q: &crate::VenueAdapterIdentityRecord<'_>,
        _reconcile: Option<&dyn vike_execution::recon::ReconcileClient>,
    ) -> Result<(), VenueBackendError> {
        unreachable!("a paper start records no identity")
    }
}

/// The paper start needs nothing from the gatewayhub, while a `demo` start of the same node says the
/// gatewayhub is unavailable (and is retried by the watcher).
#[test]
fn a_paper_account_starts_while_the_gatewayhub_is_away_and_a_demo_one_does_not() {
    let mut node = running_node(false);
    let down: Arc<dyn VenueBackend> = Arc::new(GatewayDown);
    let rows = demo_policy()
        .with_account("bybit", &alt(), AccountTier::Paper)
        .with_account("bybit", &AccountLabel::parse("BOB").unwrap(), AccountTier::Demo)
        .accounts;
    let started = node.hot.start_account(&down, rows.clone(), "bybit", &alt(), None);
    assert!(
        matches!(started, HotAccountStart::Started { tier: AccountTier::Paper, .. }),
        "{started:?}"
    );
    let bob = AccountLabel::parse("BOB").unwrap();
    match node.hot.start_account(&down, rows, "bybit", &bob, None) {
        HotAccountStart::NotRunning(nr) => assert_eq!(nr.block, ArmingBlock::GatewayUnavailable),
        other => panic!("a demo account needs the gatewayhub, got {other:?}"),
    }
    stop(node);
}

/// A paper account that is stopped and started again is a NEW engine, like any other tier.
#[test]
fn a_paper_account_stops_and_starts_again() {
    let mut node = running_node(false);
    let backend = Arc::new(VenueBackendScript::new(table(vec![armed(AccountLabel::Default)])));
    let rows = demo_policy().with_account("bybit", &alt(), AccountTier::Paper).accounts;
    assert!(matches!(
        node.hot.start_account(&dynb(&backend), rows.clone(), "bybit", &alt(), None),
        HotAccountStart::Started { .. }
    ));
    assert_eq!(node.hot.stop_account(stop_of(&alt()), None), HotAccountStop::Stopped);
    assert!(!node.hot.runs(vike_execution::testing::account_key("bybit#ALT")));
    assert!(matches!(
        node.hot.start_account(&dynb(&backend), rows, "bybit", &alt(), None),
        HotAccountStart::Started { .. }
    ));
    assert!(node.hot.runs(vike_execution::testing::account_key("bybit#ALT")));
    assert!(wait_for_venues(&node, 3), "the old engine stays, the new one is appended");
    stop(node);
}

/// The reconcile leg reaches the driver in the order the core needs: the venue's FIRST account is
/// named before the second engine joins (a leg with no route key is refused on a two-engine venue),
/// then the new account's own leg, marked as sharing its venue.
#[test]
fn the_reconcile_legs_arrive_named_first_and_added_second() {
    let mut node = running_node(true);
    let hot_backend = Arc::new(
        VenueBackendScript::new(table(vec![armed(AccountLabel::Default), armed(alt())]))
            .script_start("bybit#ALT", Ok(bind(true))),
    );
    let rows = demo_policy().with_account("bybit", &alt(), AccountTier::Demo).accounts;
    let (legs_tx, legs_rx) = std::sync::mpsc::channel::<ReconcileLegChange>();
    let outcome =
        node.hot.start_account(&dynb(&hot_backend), rows, "bybit", &alt(), Some(&legs_tx));
    assert!(matches!(outcome, HotAccountStart::Started { .. }), "{outcome:?}");

    match legs_rx.try_recv().expect("the first message") {
        ReconcileLegChange::NameAccountsOf(venue) => assert_eq!(venue, "bybit"),
        other => panic!("the venue's existing leg is named first, got {other:?}"),
    }
    match legs_rx.try_recv().expect("the second message") {
        ReconcileLegChange::Add { leg, venue_is_shared } => {
            assert!(venue_is_shared, "the venue has two engines now");
            assert_eq!(leg.venue.word(), "bybit", "the canonical venue stays beside the route key");
            assert_eq!(leg.route_key, Some(vike_execution::testing::account_key("bybit#ALT")));
        }
        other => panic!("then the new account's leg, got {other:?}"),
    }
    assert!(legs_rx.try_recv().is_err(), "and nothing else");
    stop(node);
}

fn stop_of(label: &AccountLabel) -> vike_execution::ArmingNotRunningView {
    vike_execution::ArmingNotRunningView {
        account: vike_model::accounts::account_keys::AccountNamed::of("bybit", *label),
        tier: None,
        reason: "account inactive".to_string(),
        block: Some(vike_model::ArmingBlock::AccountInactive),
        refusal_id: None,
    }
}

/// Start `alt` on a running node over a scripted backend (the helper the stop tests share).
fn start_alt(
    node: &mut crate::RuntimeAssembly,
    legs: Option<&std::sync::mpsc::Sender<ReconcileLegChange>>,
) {
    let hot_backend = Arc::new(
        VenueBackendScript::new(table(vec![armed(AccountLabel::Default), armed(alt())]))
            .script_start("bybit#ALT", Ok(bind(legs.is_some()))),
    );
    let rows = demo_policy().with_account("bybit", &alt(), AccountTier::Demo).accounts;
    let outcome = node.hot.start_account(&dynb(&hot_backend), rows, "bybit", &alt(), legs);
    assert!(matches!(outcome, HotAccountStart::Started { .. }), "{outcome:?}");
}

/// The stop (slice S2): the account stops RUNNING for the node, its engine stays in the core, nothing
/// else is touched; stopping it again reaches nothing; and the same account can START again, which
/// appends a NEW engine (the core's list only grows).
#[test]
fn a_stopped_account_stops_running_keeps_its_engine_and_can_start_again() {
    let mut node = running_node(false);
    start_alt(&mut node, None);
    assert!(wait_for_venues(&node, 2));
    assert!(node.hot.runs(vike_execution::testing::account_key("bybit#ALT")));

    assert_eq!(
        node.hot.detach_account(vike_execution::testing::account_key("bybit#ALT")),
        HotAccountStop::NotRunning,
        "not stopped yet"
    );
    assert_eq!(node.hot.stop_account(stop_of(&alt()), None), HotAccountStop::Stopped);
    assert_eq!(
        node.hot.detach_account(vike_execution::testing::account_key("bybit#ALT")),
        HotAccountStop::Stopped,
        "phase two follows phase one"
    );
    assert_eq!(
        node.hot.detach_account(vike_execution::testing::account_key("bybit")),
        HotAccountStop::NotRunning,
        "a running account is not detached"
    );
    assert!(
        !node.hot.runs(vike_execution::testing::account_key("bybit#ALT")),
        "the node no longer counts it as running"
    );
    assert!(
        node.hot.runs(vike_execution::testing::account_key("bybit")),
        "the other account is untouched"
    );
    assert_eq!(node.hot.running_route_keys(), vec![vike_execution::testing::account_key("bybit")]);
    assert_eq!(
        venues_now(&node),
        2,
        "the stopped engine stays published: an index is an attribution key"
    );

    assert_eq!(
        node.hot.stop_account(stop_of(&alt()), None),
        HotAccountStop::NotRunning,
        "stopping what is stopped sends nothing"
    );

    start_alt(&mut node, None);
    assert!(node.hot.runs(vike_execution::testing::account_key("bybit#ALT")));
    assert!(wait_for_venues(&node, 3), "the restart is a NEW engine");
    stop(node);
}

/// An account that never ran here is not stopped by naming it, and no leg message is sent for it.
#[test]
fn stopping_an_account_that_does_not_run_sends_nothing() {
    let mut node = running_node(true);
    let (legs_tx, legs_rx) = std::sync::mpsc::channel::<ReconcileLegChange>();
    assert_eq!(node.hot.stop_account(stop_of(&alt()), Some(&legs_tx)), HotAccountStop::NotRunning);
    assert!(legs_rx.try_recv().is_err());
    assert_eq!(venues_now(&node), 1);
    stop(node);
}

/// The reconcile leg is retired BEFORE the core is told to stop, and a restart counts the stopped
/// engine in its venue (the core still holds it, so the venue has two engines and the legs must name
/// themselves).
#[test]
fn the_stop_retires_the_leg_and_a_restart_names_the_legs_again() {
    let mut node = running_node(true);
    let (legs_tx, legs_rx) = std::sync::mpsc::channel::<ReconcileLegChange>();
    start_alt(&mut node, Some(&legs_tx));
    while legs_rx.try_recv().is_ok() {}

    assert_eq!(node.hot.stop_account(stop_of(&alt()), Some(&legs_tx)), HotAccountStop::Stopped);
    match legs_rx.try_recv().expect("the retire message") {
        ReconcileLegChange::Retire(key) => {
            assert_eq!(key, vike_execution::testing::account_key("bybit#ALT"))
        }
        other => panic!("expected the leg to be retired, got {other:?}"),
    }
    assert!(legs_rx.try_recv().is_err());

    start_alt(&mut node, Some(&legs_tx));
    assert!(matches!(legs_rx.try_recv(), Ok(ReconcileLegChange::NameAccountsOf(_))));
    match legs_rx.try_recv().expect("the new leg") {
        ReconcileLegChange::Add { leg, venue_is_shared } => {
            assert!(venue_is_shared);
            assert_eq!(leg.route_key, Some(vike_execution::testing::account_key("bybit#ALT")));
        }
        other => panic!("expected the new leg, got {other:?}"),
    }
    stop(node);
}

// ---- slice S3: the `live` tier --------------------------------------------------------------------

/// The rows of a node whose `bybit` default account is `demo` and whose `ALT` account is `live`.
fn live_alt_rows() -> vike_secrets::account_directory::AccountDirectory {
    demo_policy().with_account("bybit", &alt(), AccountTier::Live).accounts
}

/// **A `live` account joins the RUNNING core through the same construction as boot.** It is started at
/// the tier its row states, the venue is asked for that tier (the interlock refuses a client bound at
/// another), and only that account is asked for anything.
#[test]
fn a_live_account_joins_the_running_core_at_its_own_tier() {
    let mut node = running_node(true);
    let hot_backend = Arc::new(
        VenueBackendScript::new(table(vec![
            armed(AccountLabel::Default),
            armed_at(alt(), AccountTier::Live),
        ]))
        .script_start("bybit#ALT", Ok(bind_at(false, AccountTier::Live))),
    );
    let outcome =
        node.hot.start_account(&dynb(&hot_backend), live_alt_rows(), "bybit", &alt(), None);
    match outcome {
        HotAccountStart::Started { route_key, tier } => {
            assert_eq!(route_key, vike_execution::testing::account_key("bybit#ALT"));
            assert_eq!(tier, AccountTier::Live);
        }
        other => panic!("expected the live account to start, got {other:?}"),
    }
    assert!(wait_for_venues(&node, 2));
    let starts: Vec<_> = hot_backend
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            VenueBackendScriptCall::Start { account, tier, .. } => Some((account, tier)),
            _ => None,
        })
        .collect();
    assert_eq!(starts, vec![(alt(), AccountTier::Live)], "one start, at the row's tier");
    stop(node);
}

/// A venue-client account needs the operator's `[risk]` budget. At boot a missing one refuses the NODE
/// (`RuntimeError::RiskBudget`); in a running node it is THAT account NOT RUNNING, the venue is never
/// asked to start it, and the account that runs is untouched.
#[test]
fn a_live_start_with_no_risk_budget_is_that_one_account_not_running() {
    let mut node = running_node(true);
    node.hot.risk_profile = None;
    let hot_backend = Arc::new(
        VenueBackendScript::new(table(vec![
            armed(AccountLabel::Default),
            armed_at(alt(), AccountTier::Live),
        ]))
        .script_start("bybit#ALT", Ok(bind_at(false, AccountTier::Live))),
    );
    match node.hot.start_account(&dynb(&hot_backend), live_alt_rows(), "bybit", &alt(), None) {
        HotAccountStart::NotRunning(nr) => {
            assert_eq!(nr.route_key(), "bybit#ALT");
            assert_eq!(nr.tier, Some(AccountTier::Live));
            assert_eq!(nr.block, ArmingBlock::AdapterFailed);
        }
        other => panic!("expected NOT RUNNING, got {other:?}"),
    }
    assert!(
        hot_backend.calls().iter().all(|c| !matches!(c, VenueBackendScriptCall::Start { .. })),
        "the budget refusal sits before the start: {:?}",
        hot_backend.calls()
    );
    assert!(
        node.hot.runs(vike_execution::testing::account_key("bybit"))
            && !node.hot.runs(vike_execution::testing::account_key("bybit#ALT"))
    );
    assert_eq!(venues_now(&node), 1);
    stop(node);
}

/// **The armed set is recomputed from the fresh table and must name the account.** A table that says an
/// account runs on a venue whose adapter it also says is absent is inconsistent: the set the boot's lock
/// claim reads (`armed_live_venues`) does not name the account, so nothing is built and the venue is not
/// asked to start it.
#[test]
fn an_account_the_recomputed_armed_set_does_not_name_is_never_built() {
    let mut node = running_node(true);
    let inconsistent = table_of(
        &["bybit"],
        false,
        vec![armed(AccountLabel::Default), armed_at(alt(), AccountTier::Live)],
    );
    let hot_backend = Arc::new(
        VenueBackendScript::new(inconsistent)
            .script_start("bybit#ALT", Ok(bind_at(false, AccountTier::Live))),
    );
    match node.hot.start_account(&dynb(&hot_backend), live_alt_rows(), "bybit", &alt(), None) {
        HotAccountStart::NotRunning(nr) => assert_eq!(nr.block, ArmingBlock::AdapterFailed),
        other => panic!("expected NOT RUNNING, got {other:?}"),
    }
    assert!(hot_backend.calls().iter().all(|c| !matches!(c, VenueBackendScriptCall::Start { .. })));
    assert!(!node.hot.runs(vike_execution::testing::account_key("bybit#ALT")));
    stop(node);
}

/// **The armed set follows the rows.** Recomputed from the fresh table after the operator activated a
/// `live` account, it names that account beside the one that ran: the set a lock claim is compared with.
#[test]
fn the_armed_set_recomputed_from_the_fresh_rows_names_both_accounts() {
    let t = table(vec![armed(AccountLabel::Default), armed_at(alt(), AccountTier::Live)]);
    let policy = demo_policy().with_account("bybit", &alt(), AccountTier::Live);
    let mut armed_now = crate::armed_live_venues(&t, &policy);
    armed_now.sort();
    assert_eq!(
        armed_now,
        vec![
            vike_execution::testing::account_key("bybit"),
            vike_execution::testing::account_key("bybit#ALT")
        ]
    );
}

/// **A `live` account is not started in a node that booted with reconciliation off because no account was
/// armed**: reconciliation is decided once, at the boot, and a `live` account trading with no leg would run
/// unreconciled until the next restart (the boot turns reconcile ON for exactly this case). It keeps the
/// restart path, and answering that reaches no venue. A `demo` account is unchanged
/// (`a_demo_account_on_a_mounted_venue_joins_the_running_core`).
#[test]
fn a_live_account_in_a_node_booted_without_reconcile_keeps_the_restart_path() {
    let mut node = running_node(false);
    let hot_backend = Arc::new(
        VenueBackendScript::new(table(vec![
            armed(AccountLabel::Default),
            armed_at(alt(), AccountTier::Live),
        ]))
        .script_start("bybit#ALT", Ok(bind_at(false, AccountTier::Live))),
    );
    let outcome =
        node.hot.start_account(&dynb(&hot_backend), live_alt_rows(), "bybit", &alt(), None);
    assert!(matches!(outcome, HotAccountStart::RestartRequired(_)), "{outcome:?}");
    assert!(hot_backend.calls().is_empty(), "it touched no venue: {:?}", hot_backend.calls());
    assert!(!node.hot.runs(vike_execution::testing::account_key("bybit#ALT")));
    assert_eq!(venues_now(&node), 1);
    stop(node);
}

/// A driver config that never runs a pass inside a test: the startup delay is an hour.
fn idle_reconcile() -> crate::HotAccountReconcile {
    crate::HotAccountReconcile::new(|| crate::ReconcileConfig {
        startup_delay: Duration::from_secs(3600),
        interval: None,
        audit_interval: None,
        ..crate::ReconcileConfig::default()
    })
}

/// Slice S4: a node that booted with reconciliation off (nothing was armed) starts the DRIVER itself with the
/// first account that has a reconcile client. A `live` account is no longer a restart there.
#[test]
fn a_live_account_in_a_node_booted_without_reconcile_starts_the_driver() {
    let mut node = running_node(false);
    node.hot.reconcile_hot = Some(idle_reconcile());
    let hot_backend = Arc::new(
        VenueBackendScript::new(table(vec![
            armed(AccountLabel::Default),
            armed_at(alt(), AccountTier::Live),
        ]))
        .script_start("bybit#ALT", Ok(bind_at(true, AccountTier::Live))),
    );
    assert!(!node.hot.reconcile_started_hot());
    let outcome =
        node.hot.start_account(&dynb(&hot_backend), live_alt_rows(), "bybit", &alt(), None);
    assert!(
        matches!(outcome, HotAccountStart::Started { tier: AccountTier::Live, .. }),
        "{outcome:?}"
    );
    assert!(node.hot.reconcile_started_hot(), "the driver runs now");
    assert!(node.hot.reconcile_enabled, "and the node reconciles from here on");
    assert!(node.hot.reconcile_hot.is_none(), "the hook is used up");
    // The start was made WITH reconciliation on (a client is only built then) and a trigger to adopt.
    assert!(
        hot_backend
            .calls()
            .iter()
            .any(|c| matches!(c, VenueBackendScriptCall::Start { reconcile_enabled: true, .. })),
        "{:?}",
        hot_backend.calls()
    );
    node.hot.begin_shutdown_hot_reconcile();
    stop(node);
}

/// The driver starts only when an account brings a reconcile client: a start that has none leaves the hook for
/// the next one, and says nothing false. Once the driver runs, later accounts join it as legs.
#[test]
fn the_driver_waits_for_an_account_with_a_reconcile_client_and_later_accounts_join_it() {
    let mut node = running_node(false);
    node.hot.reconcile_hot = Some(idle_reconcile());
    let bob = AccountLabel::parse("BOB").expect("a legal label");
    let hot_backend = Arc::new(
        VenueBackendScript::new(table(vec![
            armed(AccountLabel::Default),
            armed(alt()),
            armed(bob),
        ]))
        .script_start("bybit#ALT", Ok(bind(false)))
        .script_start("bybit#BOB", Ok(bind(true))),
    );
    let rows = demo_policy()
        .with_account("bybit", &alt(), AccountTier::Demo)
        .with_account("bybit", &bob, AccountTier::Demo)
        .accounts;
    assert!(matches!(
        node.hot.start_account(&dynb(&hot_backend), rows.clone(), "bybit", &alt(), None),
        HotAccountStart::Started { .. }
    ));
    assert!(!node.hot.reconcile_started_hot(), "no client, no driver");
    assert!(node.hot.reconcile_hot.is_some(), "the hook stays for the next start");

    assert!(matches!(
        node.hot.start_account(&dynb(&hot_backend), rows, "bybit", &bob, None),
        HotAccountStart::Started { .. }
    ));
    assert!(node.hot.reconcile_started_hot());
    node.hot.begin_shutdown_hot_reconcile();
    stop(node);
}

// ---- slice S3: a venue the node mounted nothing for ------------------------------------------------

fn rank_of(venue: &str) -> u8 {
    crate::wired_markets()
        .iter()
        .find(|m| m.venue.word() == venue)
        .map(|m| m.engine_rank)
        .expect("a roster venue with an engine row")
}

fn okx_and_bybit_rows() -> (vike_secrets::account_directory::AccountDirectory, Vec<ArmingRow>) {
    let policy = AdapterPolicy::default()
        .with_account("okx", &AccountLabel::Default, AccountTier::Demo)
        .with_account("bybit", &AccountLabel::Default, AccountTier::Demo)
        .with_account("bybit", &alt(), AccountTier::Demo);
    (
        policy.accounts,
        vec![
            armed_on("okx", AccountLabel::Default),
            armed_on("bybit", AccountLabel::Default),
            armed_on("bybit", alt()),
        ],
    )
}

/// **The decision (plan H9), as a test: the default engine of a venue the node mounted nothing for is
/// APPENDED, outside `engine_rank` order.** The node runs `okx` (rank 2); `bybit` (rank 1, the lower
/// one) is activated later and its engine goes LAST: the core's list only grows, an index is an
/// attribution key and never moves, and nothing the core does after `spawn_core_multi` reads a rank. The
/// published order shows it, both accounts run, and the primary is still `okx`'s.
#[test]
fn the_default_engine_of_an_unmounted_venue_is_appended_outside_rank_order() {
    assert!(rank_of("bybit") < rank_of("okx"), "the premise: the later arrival has the lower rank");
    let mut node = node_on("okx", false);
    assert_eq!(venues_now(&node), 1);
    assert!(!node.hot.mounts_venue("bybit"), "the node mounted nothing for bybit");

    let (rows, table_rows) = okx_and_bybit_rows();
    let hot_backend = Arc::new(
        VenueBackendScript::new(table_of(&["okx", "bybit"], true, table_rows))
            .script_start("bybit", Ok(bind(false))),
    );
    let outcome =
        node.hot.start_account(&dynb(&hot_backend), rows, "bybit", &AccountLabel::Default, None);
    assert!(matches!(outcome, HotAccountStart::Started { .. }), "{outcome:?}");

    assert!(wait_for_venues(&node, 2));
    assert_eq!(
        published_keys(&node),
        vec!["okx".to_string(), "bybit".to_string()],
        "appended after okx although bybit ranks first"
    );
    assert_eq!(
        node.hot.running_route_keys(),
        vec![
            vike_execution::testing::account_key("okx"),
            vike_execution::testing::account_key("bybit")
        ]
    );
    assert!(node.hot.mounts_venue("bybit"));
    stop(node);
}

/// The first account of an unmounted venue has no sibling to name and nothing to share: its leg is added
/// at once, as the venue's only one, and no existing leg is renamed.
#[test]
fn the_first_reconcile_leg_of_an_unmounted_venue_is_added_unshared() {
    let mut node = node_on("okx", true);
    let (rows, table_rows) = okx_and_bybit_rows();
    let hot_backend = Arc::new(
        VenueBackendScript::new(table_of(&["okx", "bybit"], true, table_rows))
            .script_start("bybit", Ok(bind(true))),
    );
    let (legs_tx, legs_rx) = std::sync::mpsc::channel::<ReconcileLegChange>();
    let outcome = node.hot.start_account(
        &dynb(&hot_backend),
        rows,
        "bybit",
        &AccountLabel::Default,
        Some(&legs_tx),
    );
    assert!(matches!(outcome, HotAccountStart::Started { .. }), "{outcome:?}");
    match legs_rx.try_recv().expect("the new leg is the first message") {
        ReconcileLegChange::Add { leg, venue_is_shared } => {
            assert!(!venue_is_shared, "bybit has one engine");
            assert_eq!(leg.venue.word(), "bybit");
            // The default account is the venue's sole one: routed by the venue id, as at boot (the
            // second account's start names it, `a_second_account_on_a_venue_started_hot_takes_the_shared_path`).
            assert_eq!(leg.route_key, None);
        }
        other => panic!("expected the venue's first leg, got {other:?}"),
    }
    assert!(legs_rx.try_recv().is_err(), "no other leg was touched");
    stop(node);
}

/// The unmounted venue's SECOND account then takes the ordinary shared path: the first one's leg is named
/// before the second engine joins.
#[test]
fn a_second_account_on_a_venue_started_hot_takes_the_shared_path() {
    let mut node = node_on("okx", true);
    let (rows, table_rows) = okx_and_bybit_rows();
    let hot_backend = Arc::new(
        VenueBackendScript::new(table_of(&["okx", "bybit"], true, table_rows))
            .script_start("bybit", Ok(bind(true)))
            .script_start("bybit#ALT", Ok(bind(true))),
    );
    let (legs_tx, legs_rx) = std::sync::mpsc::channel::<ReconcileLegChange>();
    for label in [AccountLabel::Default, alt()] {
        let outcome = node.hot.start_account(
            &dynb(&hot_backend),
            rows.clone(),
            "bybit",
            &label,
            Some(&legs_tx),
        );
        assert!(matches!(outcome, HotAccountStart::Started { .. }), "{outcome:?}");
    }
    assert!(matches!(
        legs_rx.try_recv(),
        Ok(ReconcileLegChange::Add { venue_is_shared: false, .. })
    ));
    assert!(
        matches!(legs_rx.try_recv(), Ok(ReconcileLegChange::NameAccountsOf(v)) if v == "bybit")
    );
    assert!(matches!(
        legs_rx.try_recv(),
        Ok(ReconcileLegChange::Add { venue_is_shared: true, .. })
    ));
    stop(node);
}

/// A venue the wiring table gives no engine row is one no build can run an account on: NOT RUNNING with
/// `no live arm` (the roster has none today; the row is removed for the test), the venue never asked.
#[test]
fn a_venue_with_no_engine_row_is_not_running_with_no_live_arm() {
    let mut node = node_on("okx", false);
    node.hot.wired.retain(|(v, _)| v != "bybit");
    let (rows, table_rows) = okx_and_bybit_rows();
    let hot_backend =
        Arc::new(VenueBackendScript::new(table_of(&["okx", "bybit"], true, table_rows)));
    match node.hot.start_account(&dynb(&hot_backend), rows, "bybit", &AccountLabel::Default, None) {
        HotAccountStart::NotRunning(nr) => assert_eq!(nr.block, ArmingBlock::NoLiveArm),
        other => panic!("expected NOT RUNNING, got {other:?}"),
    }
    assert!(hot_backend.calls().is_empty());
    stop(node);
}

// ---- slice S3: the preflight of a venue the boot never preflighted ---------------------------------

/// A scripted backend with preflight legs: the plan lists a credential read for `okx` AND `bybit`
/// (whatever is asked), `authed_read` records every venue it is asked about and refuses the ones in
/// `rejected`.
struct Probed {
    inner: VenueBackendScript,
    rejected: Mutex<HashSet<String>>,
    asked: Mutex<Vec<String>>,
}

impl Probed {
    fn new(inner: VenueBackendScript, rejected: &[&str]) -> Arc<Self> {
        Arc::new(Probed {
            inner,
            rejected: Mutex::new(rejected.iter().map(|v| (*v).to_string()).collect()),
            asked: Mutex::new(Vec::new()),
        })
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().expect("the log").clone()
    }
}

impl VenueBackend for Probed {
    fn arming_table(&self) -> Result<ArmingTable, VenueBackendError> {
        self.inner.arming_table()
    }

    fn preflight_plan(&self, _q: &PreflightQuery<'_>) -> Result<PreflightPlan, VenueBackendError> {
        Ok(PreflightPlan {
            credential_venues: vec!["bybit".to_string(), "okx".to_string()],
            ..PreflightPlan::default()
        })
    }

    fn server_time_ms(&self, _venue: &str, _tier: AccountTier) -> Result<i64, ServerTimeGap> {
        Err(ServerTimeGap::Unreachable("this double reads no clock".to_string()))
    }

    fn authed_read(&self, venue: &str) -> Result<(), CredentialGap> {
        self.asked.lock().expect("the log").push(venue.to_string());
        if self.rejected.lock().expect("the set").contains(venue) {
            return Err(CredentialGap::Rejected("the venue refused the key".to_string()));
        }
        Ok(())
    }

    fn net_reading(&self) -> NetReading {
        NetReading::Unknown
    }

    fn report_not_running(&self, venue: &str, rows: &[ArmingAccount]) {
        self.inner.report_not_running(venue, rows);
    }

    fn start_adapter(
        &self,
        q: crate::AdapterStartQuery<'_>,
        events: &vike_execution::EventSender,
        trigger: Option<std::sync::mpsc::Sender<String>>,
    ) -> Result<AdapterBind, VenueBackendError> {
        self.inner.start_adapter(q, events, trigger)
    }

    fn record_identity(
        &self,
        q: &crate::VenueAdapterIdentityRecord<'_>,
        recon: Option<&dyn vike_execution::recon::ReconcileClient>,
    ) -> Result<(), VenueBackendError> {
        self.inner.record_identity(q, recon)
    }

    fn release_refused_start(
        &self,
        venue: &str,
        account: &vike_model::accounts::account_keys::AccountLabel,
        route_key: vike_model::accounts::account_keys::AccountRef,
    ) {
        self.inner.release_refused_start(venue, account, route_key);
    }
}

fn probed_bybit(rejected: &[&str]) -> Arc<Probed> {
    let (_, table_rows) = okx_and_bybit_rows();
    Probed::new(
        VenueBackendScript::new(table_of(&["okx", "bybit"], true, table_rows))
            .script_start("bybit", Ok(bind(false)))
            .script_start("bybit#ALT", Ok(bind(false))),
        rejected,
    )
}

fn starts_asked(backend: &Probed) -> usize {
    backend
        .inner
        .calls()
        .iter()
        .filter(|c| matches!(c, VenueBackendScriptCall::Start { .. }))
        .count()
}

/// **A venue the boot never preflighted is preflighted for the hot start, for that venue alone.** The
/// node runs `okx` only; `bybit`'s first account is refused `preflight failed` when its credential read is
/// refused (the venue is never asked to start it, and `okx`'s credentials are not read at all); the
/// refusal is not remembered, so the next attempt asks again and, the cause fixed, starts the account with
/// no restart; and once a venue has passed, its next account is not asked about it again.
#[test]
fn a_venue_the_boot_never_preflighted_is_preflighted_alone_and_asked_again_after_a_fail() {
    let mut node = node_on("okx", false);
    let (rows, _) = okx_and_bybit_rows();
    let backend = probed_bybit(&["bybit"]);

    match node.hot.start_account(
        &dynb(&backend),
        rows.clone(),
        "bybit",
        &AccountLabel::Default,
        None,
    ) {
        HotAccountStart::NotRunning(nr) => assert_eq!(nr.block, ArmingBlock::PreflightFailed),
        other => panic!("expected NOT RUNNING, got {other:?}"),
    }
    assert_eq!(backend.asked(), vec!["bybit".to_string()], "only the starting venue was read");
    assert_eq!(starts_asked(&backend), 0, "a failed preflight reaches no adapter start");
    assert!(!node.hot.runs(vike_execution::testing::account_key("bybit")));

    backend.rejected.lock().expect("the set").clear();
    let outcome = node.hot.start_account(
        &dynb(&backend),
        rows.clone(),
        "bybit",
        &AccountLabel::Default,
        None,
    );
    assert!(
        matches!(outcome, HotAccountStart::Started { .. }),
        "the cause fixed, no restart: {outcome:?}"
    );
    assert_eq!(backend.asked(), vec!["bybit".to_string(), "bybit".to_string()]);

    let outcome = node.hot.start_account(&dynb(&backend), rows, "bybit", &alt(), None);
    assert!(matches!(outcome, HotAccountStart::Started { .. }), "{outcome:?}");
    assert_eq!(backend.asked().len(), 2, "a venue that passed is not preflighted again");
    stop(node);
}

/// A venue the boot preflighted (an account of it was armed then) is not asked again: its verdict stands,
/// and no credential of a running account is read for a new one.
#[test]
fn a_venue_the_boot_preflighted_is_not_asked_again() {
    let mut node = node_on("bybit", false);
    let (rows, _) = okx_and_bybit_rows();
    let backend = probed_bybit(&["bybit"]);
    let outcome = node.hot.start_account(&dynb(&backend), rows, "bybit", &alt(), None);
    assert!(matches!(outcome, HotAccountStart::Started { .. }), "{outcome:?}");
    assert!(backend.asked().is_empty(), "nothing was read: {:?}", backend.asked());
    stop(node);
}

/// **A venue the BOOT preflight stopped recovers with no restart** (deploy 2, 2026-11-17: binance stayed down until
/// one). The stop is the boot assembly's: the account does not run at the boot, and its next start in the running
/// node preflights the venue again, so a key still refused is `preflight failed` for that attempt and a corrected one
/// starts it.
#[test]
fn a_venue_the_boot_preflight_stopped_is_preflighted_again_and_starts_once_fixed() {
    use crate::preflight::{CHECK_CREDENTIALS, PreflightCheckReport, PreflightCheckStatus};
    let boot = crate::preflight::PreflightReport {
        checks: vec![PreflightCheckReport {
            name: CHECK_CREDENTIALS.to_string(),
            venue: Some("bybit".to_string()),
            status: PreflightCheckStatus::Fail,
            message: "authenticated read rejected: venue error 10003: API key is invalid."
                .to_string(),
            remediation: String::new(),
        }],
        skipped: false,
    };
    let mut node = node_after("bybit", false, 10_000.0, budget(), &boot);
    assert!(
        !node.hot.runs(vike_execution::testing::account_key("bybit")),
        "the boot's stop holds at the boot"
    );
    assert!(
        node.not_running
            .iter()
            .any(|nr| nr.venue == "bybit" && nr.block == ArmingBlock::PreflightFailed),
        "{:?}",
        node.not_running
    );

    let (rows, _) = okx_and_bybit_rows();
    let backend = probed_bybit(&["bybit"]);
    match node.hot.start_account(
        &dynb(&backend),
        rows.clone(),
        "bybit",
        &AccountLabel::Default,
        None,
    ) {
        HotAccountStart::NotRunning(nr) => assert_eq!(nr.block, ArmingBlock::PreflightFailed),
        other => panic!("expected NOT RUNNING, got {other:?}"),
    }
    assert_eq!(backend.asked(), vec!["bybit".to_string()], "the venue was asked again");
    assert_eq!(starts_asked(&backend), 0);

    backend.rejected.lock().expect("the set").clear();
    let outcome =
        node.hot.start_account(&dynb(&backend), rows, "bybit", &AccountLabel::Default, None);
    assert!(
        matches!(outcome, HotAccountStart::Started { .. }),
        "the key corrected, no restart: {outcome:?}"
    );
    stop(node);
}

/// The boot's verdict stands for the (venue, TIER) it judged: a venue that booted with a `demo` account and
/// gets a `live` one later has had its live credentials and clock looked at by nobody, so the live start is
/// preflighted (the same venue, a different tier).
#[test]
fn a_live_account_on_a_venue_the_boot_preflighted_at_demo_is_preflighted_at_live() {
    let mut node = node_on("bybit", true);
    let backend = Probed::new(
        VenueBackendScript::new(table(vec![
            armed(AccountLabel::Default),
            armed_at(alt(), AccountTier::Live),
        ]))
        .script_start("bybit#ALT", Ok(bind_at(false, AccountTier::Live))),
        &["bybit"],
    );
    match node.hot.start_account(&dynb(&backend), live_alt_rows(), "bybit", &alt(), None) {
        HotAccountStart::NotRunning(nr) => assert_eq!(nr.block, ArmingBlock::PreflightFailed),
        other => panic!("expected the live preflight to run and fail, got {other:?}"),
    }
    assert_eq!(backend.asked(), vec!["bybit".to_string()], "the live tier was looked at");
    assert_eq!(starts_asked(&backend), 0);
    stop(node);
}

/// `flags.preflight_skip` removes the hot start's preflight as it removes the boot's.
#[test]
fn the_preflight_skip_flag_skips_the_hot_start_preflight_too() {
    let mut node = node_on("okx", false);
    node.hot.policy.preflight_skip = true;
    let (rows, _) = okx_and_bybit_rows();
    let backend = probed_bybit(&["bybit"]);
    let outcome =
        node.hot.start_account(&dynb(&backend), rows, "bybit", &AccountLabel::Default, None);
    assert!(matches!(outcome, HotAccountStart::Started { .. }), "{outcome:?}");
    assert!(backend.asked().is_empty());
    stop(node);
}

/// The BOOT path of the same row: `run_startup_preflight` asks the backend nothing and reports `skipped`
/// under a policy whose `preflight_skip` is set, and runs (its credential leg asks) with no policy and with
/// the row off.
#[test]
fn the_preflight_skip_flag_skips_the_boot_preflight() {
    let run = |policy: Option<&AdapterPolicy>| {
        let backend = probed_bybit(&[]);
        let table = backend.arming_table().expect("the script answers");
        let report = crate::startup::run_startup_preflight(&dynb(&backend), &table, &[], policy);
        (report.skipped, backend.asked())
    };
    let skip = AdapterPolicy { preflight_skip: true, ..AdapterPolicy::default() };
    assert_eq!(run(Some(&skip)), (true, Vec::new()), "skipped: no probe asked");
    let off = AdapterPolicy::default();
    for (name, policy) in [("no policy", None), ("the row off", Some(&off))] {
        let (skipped, asked) = run(policy);
        assert!(!skipped && !asked.is_empty(), "{name}: the preflight runs ({asked:?})");
    }
}

// ---- the balance window of a started account (the okx drill of 2026-10-18) -----------------------------

/// Make `node`'s starts report the flag they announce on the returned channel, as `(route key, flag)`.
fn listen_for_announcements(
    node: &mut crate::RuntimeAssembly,
) -> std::sync::mpsc::Receiver<(String, Arc<crate::ReconcileFirstBalance>)> {
    let (told, heard) = std::sync::mpsc::channel::<(String, Arc<crate::ReconcileFirstBalance>)>();
    node.hot.first_balance_notice = Some(Box::new(
        move |route_key: vike_model::accounts::account_keys::AccountRef,
              flag: &Arc<crate::ReconcileFirstBalance>| {
            told.send((route_key.word(), Arc::clone(flag))).expect("the test listens");
        },
    ));
    heard
}

/// **A start that gives the driver a leg announces the flag that leg raises**, before the engine joins the
/// core: the control door holds the account's opening orders on it until the venue's balance has landed.
#[test]
fn a_start_with_a_reconcile_leg_announces_the_flag_its_leg_raises() {
    let mut node = running_node(true);
    let heard = listen_for_announcements(&mut node);
    let (legs_tx, legs_rx) = std::sync::mpsc::channel::<ReconcileLegChange>();
    start_alt(&mut node, Some(&legs_tx));

    let (route_key, flag) = heard.try_recv().expect("the start announced its wait");
    assert_eq!(route_key, "bybit#ALT");
    assert!(!flag.landed(), "no balance has landed");
    assert!(heard.try_recv().is_err(), "once, for the one account started");
    assert!(matches!(legs_rx.try_recv(), Ok(ReconcileLegChange::NameAccountsOf(_))));
    match legs_rx.try_recv().expect("then the new leg") {
        ReconcileLegChange::Add { leg, .. } => assert!(
            leg.balance_synced.as_ref().is_some_and(|raised| Arc::ptr_eq(raised, &flag)),
            "the leg raises the very flag that was announced"
        ),
        other => panic!("the new account's leg, got {other:?}"),
    }
    stop(node);
}

/// **A start that gives the driver a leg says the first pass it owes to the core's trading status** (decision 0305):
/// the fact rides IN the engine's own message (`AccountChange::AddEngine`'s `facts`), so the key resolves and no
/// dispatch reads the account `Active` before it, and the published block reads
/// `Reducing` with `AwaitingFirstBalance` (the engine's own state stays `Active`); a start with no leg says nothing.
#[test]
fn a_start_with_a_reconcile_leg_reads_awaiting_first_balance() {
    use vike_model::{TradingState, TradingStatusCause};
    let mut node = running_node(true);
    let (legs_tx, _legs_rx) = std::sync::mpsc::channel::<ReconcileLegChange>();
    start_alt(&mut node, Some(&legs_tx));
    assert!(wait_for_venues(&node, 2), "the core published the appended engine");
    let alt_block = || {
        let snap = node.handle.snapshot();
        snap.portfolio
            .venues
            .iter()
            .find(|v| v.route_key == vike_execution::testing::account_key("bybit#ALT"))
            .cloned()
    };
    assert!(
        wait_until(Duration::from_secs(10), || {
            alt_block()
                .and_then(|v| v.trading_status)
                .is_some_and(|s| s.cause() == Some(TradingStatusCause::AwaitingFirstBalance))
        }),
        "the new account waits for its first pass: {:?}",
        alt_block()
    );
    let block = alt_block().expect("published");
    assert_eq!(block.trading_state, TradingState::Active, "the engine's own state is untouched");
    assert_eq!(block.trading_status.map(|s| s.state()), Some(TradingState::Reducing));
    let primary = node.handle.snapshot().portfolio.venues[0].trading_status;
    assert_eq!(
        primary.and_then(|s| s.cause()),
        Some(TradingStatusCause::AwaitingFirstBalance),
        "the boot account's leg owes its first pass too, said by the assembly: {primary:?}"
    );
    stop(node);
}

/// **The live ASSEMBLY tells the core's trading status what its root knows** (`crate::core_status`, the one place every
/// live root reaches through `assemble_runtime`): each leg it hands the driver owes its first pass
/// (`AwaitingFirstBalance`), and the sentinel its backend arms the clients with is mirrored (`HaltFile` while the file
/// exists). With reconciliation off no leg owes anything.
#[test]
fn the_live_assembly_says_the_first_passes_owed_and_mirrors_the_backends_sentinel() {
    use vike_model::TradingStatusCause;
    let assembled = |reconcile_enabled: bool, halt: &std::path::Path| {
        let backend: Arc<dyn VenueBackend> = Arc::new(
            VenueBackendScript::new(table_of(
                &["bybit"],
                true,
                vec![armed_on("bybit", AccountLabel::Default)],
            ))
            .script_start("bybit", Ok(bind(reconcile_enabled)))
            .with_halt_path(halt.to_path_buf()),
        );
        let config = crate::RuntimeConfig {
            backend,
            properties_rec: None,
            seed_cash: 10_000.0,
            reconcile_enabled,
            core_config: vike_core::CoreConfig::default(),
            risk_profile: Some(budget()),
            policy: demo_policy(),
        };
        let report = crate::preflight::PreflightReport::default();
        crate::assemble_runtime_with_preflight(config, &report).expect("a scripted node assembles")
    };
    let cause_of = |node: &crate::RuntimeAssembly| {
        let snap = node.handle.snapshot();
        snap.portfolio.venues.first().and_then(|v| v.trading_status).and_then(|s| s.cause())
    };
    let dir = tempfile::tempdir().expect("a temp dir");
    let halt = dir.path().join("HALT");

    let node = assembled(true, &halt);
    let owed = || cause_of(&node) == Some(TradingStatusCause::AwaitingFirstBalance);
    assert!(wait_until(Duration::from_secs(10), owed), "the boot leg owes: {:?}", cause_of(&node));
    std::fs::File::create(&halt).expect("the operator's touch");
    let halted = || cause_of(&node) == Some(TradingStatusCause::HaltFile);
    assert!(wait_until(Duration::from_secs(10), halted), "mirrored: {:?}", cause_of(&node));
    std::fs::remove_file(&halt).expect("the operator's rm");
    assert!(wait_until(Duration::from_secs(10), owed), "lifted: {:?}", cause_of(&node));
    stop(node);

    // Reconciliation off: no driver will take a leg, so none owes; the mirror still runs.
    let node = assembled(false, &halt);
    std::fs::File::create(&halt).expect("the operator's touch");
    let halted = || cause_of(&node) == Some(TradingStatusCause::HaltFile);
    assert!(wait_until(Duration::from_secs(10), halted), "mirrored: {:?}", cause_of(&node));
    std::fs::remove_file(&halt).expect("the operator's rm");
    let active = || {
        let snap = node.handle.snapshot();
        let status = snap.portfolio.venues.first().and_then(|v| v.trading_status);
        status.is_some_and(|s| s.state() == vike_model::TradingState::Active)
    };
    assert!(wait_until(Duration::from_secs(10), active), "nothing owed: {:?}", cause_of(&node));
    stop(node);
}

/// A start no balance will ever land for announces NOTHING, so nothing waits on it: a `paper` account (no
/// reconcile client at all), a `demo` account whose adapter gave no reconcile client, and one whose client
/// has no driver to take its leg.
#[test]
fn a_start_nothing_will_seed_announces_nothing() {
    let mut node = running_node(true);
    let heard = listen_for_announcements(&mut node);
    let (legs_tx, _legs_rx) = std::sync::mpsc::channel::<ReconcileLegChange>();
    let bob = AccountLabel::parse("BOB").expect("a legal label");
    let cat = AccountLabel::parse("CAT").expect("a legal label");
    let backend = Arc::new(
        VenueBackendScript::new(table(vec![
            armed(AccountLabel::Default),
            armed(alt()),
            armed(bob),
            armed(cat),
        ]))
        .script_start("bybit#BOB", Ok(bind(false)))
        .script_start("bybit#CAT", Ok(bind(true))),
    );
    let rows = demo_policy()
        .with_account("bybit", &alt(), AccountTier::Paper)
        .with_account("bybit", &bob, AccountTier::Demo)
        .with_account("bybit", &cat, AccountTier::Demo)
        .accounts;

    // A paper account, with a driver mailbox open: it is the simulator, there is no leg to give.
    let paper =
        node.hot.start_account(&dynb(&backend), rows.clone(), "bybit", &alt(), Some(&legs_tx));
    assert!(
        matches!(paper, HotAccountStart::Started { tier: AccountTier::Paper, .. }),
        "{paper:?}"
    );
    // A demo account whose adapter built no reconcile client.
    let no_client =
        node.hot.start_account(&dynb(&backend), rows.clone(), "bybit", &bob, Some(&legs_tx));
    assert!(matches!(no_client, HotAccountStart::Started { .. }), "{no_client:?}");
    // A demo account with a client and no driver: this node booted with reconciliation on, so it starts
    // none of its own and the leg has nowhere to go.
    let no_driver = node.hot.start_account(&dynb(&backend), rows, "bybit", &cat, None);
    assert!(matches!(no_driver, HotAccountStart::Started { .. }), "{no_driver:?}");

    assert!(heard.try_recv().is_err(), "none of the three left anything waiting");
    stop(node);
}

/// The ASSEMBLY builds its legs with no cell: the composition root gives the boot's legs theirs, through
/// `crate::await_first_balances` (decision 0246), so a node assembled without a root holds nothing at the door.
#[test]
fn the_assemblys_legs_carry_no_cell() {
    let node = running_node(true);
    assert!(!node.reconcile_clients.is_empty(), "premise: the boot built a reconcile leg");
    assert!(node.reconcile_clients.iter().all(|leg| leg.balance_synced.is_none()));
    stop(node);
}

/// A reconcile client holding `balance` at the venue and nothing else to report.
struct Reporting(f64);
impl vike_execution::recon::ReconcileClient for Reporting {
    empty_report_fetches!();
    fn fetch_balance(&self) -> Result<Option<f64>, vike_execution::recon::ReconcileFetchError> {
        Ok(Some(self.0))
    }
}

/// A limit BUY from `bybit`'s `ALT` account.
fn buy_from_alt(
    node: &crate::RuntimeAssembly,
    order_client_id: &str,
    symbol: &str,
    qty: f64,
    price: f64,
) {
    let request = vike_model::OrderRequest {
        order_client_id: vike_order_sessions::OrderSessions::of_face(node.handle.order_sessions())
            .parse(order_client_id),
        venue: vike_model::Venue::Bybit,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(price),
        account: Some(alt()),
        ..Default::default()
    };
    node.handle.send_command(vike_execution::Command::Order(vike_model::OrderIntent::Submit(
        Box::new(request),
    )));
}

/// **The okx drill, end to end, over the real driver and the real core.** A hot-started account at 4x on a
/// seed of 1000, whose venue holds 4999.625: 0.1 BTC at 72872.9 needs 1821.82 of margin.
///
/// * Inside the window (the driver's first pass is 1.5 s away) the core's closing law refuses the opening order
///   `awaiting-first-balance` (`vike_core`'s `operator_order_refused`): the seed, which could not fund it, is
///   never what judges it.
/// * The announced flag rises when the pass is on the core's lane, and an order sent the instant it is seen
///   is ADMITTED: it queues behind the pass on the core's one FIFO, so it is never judged on the seed. (An
///   order sent from the flag, without waiting for the book to show the balance, is the test of that order.)
#[test]
fn an_order_sent_when_the_first_balance_flag_rises_is_judged_on_the_venues_balance() {
    let risk = vike_model::ProfileRisk { leverage_max: Some(4.0), ..budget() };
    let mut node = node_with("bybit", true, 1_000.0, risk);
    let heard = listen_for_announcements(&mut node);
    let config = crate::ReconcileConfig {
        startup_delay: Duration::from_millis(1_500),
        ..Default::default()
    };
    let driver = crate::spawn_reconcile(&node.handle, Vec::new(), config, None);

    let backend = Arc::new(
        VenueBackendScript::new(table(vec![armed(AccountLabel::Default), armed(alt())]))
            .script_start(
                "bybit#ALT",
                Ok(AdapterBind { reconcile: Some(Box::new(Reporting(4_999.625))), ..bind(false) }),
            ),
    );
    let rows = demo_policy().with_account("bybit", &alt(), AccountTier::Demo).accounts;
    let outcome =
        node.hot.start_account(&dynb(&backend), rows, "bybit", &alt(), Some(&driver.leg_sender()));
    assert!(matches!(outcome, HotAccountStart::Started { .. }), "{outcome:?}");
    let (_, synced) = heard.try_recv().expect("the start announced its wait");
    assert!(wait_for_venues(&node, 2), "the core published the appended engine");

    let alt_block = |node: &crate::RuntimeAssembly| {
        node.handle
            .snapshot()
            .portfolio
            .venues
            .iter()
            .find(|v| v.route_key == vike_execution::testing::account_key("bybit#ALT"))
            .cloned()
            .expect("the appended engine is published")
    };
    let before = alt_block(&node);
    assert_eq!(before.balance_mode, vike_execution::BalanceMode::Delta);
    assert!((before.equity - 1_000.0).abs() < 1e-9, "the seed: {}", before.equity);

    // Inside the window: refused by the closing law. The line names the order; its typed twin carries the denial.
    buy_from_alt(&node, "early", &before.symbol, 0.1, 72_872.9);
    let window = Some(vike_model::RefusalOrderDenial::AwaitingFirstBalance.error_code());
    assert!(
        wait_until(Duration::from_secs(5), || {
            let snap = node.handle.snapshot();
            let lined = snap.recent_events.iter().any(|line| &**line == "OrderDenied early");
            lined
                && snap.recent_notes.as_ref().is_some_and(|twins| {
                    twins.notes.iter().any(|n| {
                        matches!(&n.line, vike_execution::RecentLine::Order {
                            kind: vike_model::events::EventKind::OrderDenied,
                            order_client_id,
                            error,
                        } if twins.sessions.render(*order_client_id) == "early"
                            && error.as_deref().map(|kept| kept.code()) == window)
                    })
                })
        }),
        "an opening order inside the window is refused awaiting-first-balance: {:?}",
        node.handle.snapshot().recent_events
    );
    assert!(!synced.landed(), "still inside the window");

    // The flag rises; the order goes the instant it is seen.
    assert!(
        wait_until(Duration::from_secs(15), || synced.landed()),
        "the driver's first pass never came"
    );
    buy_from_alt(&node, "late", &before.symbol, 0.1, 72_872.9);
    assert!(
        wait_until(Duration::from_secs(5), || node.handle.snapshot().order("late").is_some()),
        "admitted on the venue's balance: {:?}",
        node.handle.snapshot().recent_events
    );
    let denials = node
        .handle
        .snapshot()
        .recent_events
        .iter()
        .filter(|line| line.contains("OrderDenied"))
        .count();
    assert_eq!(denials, 1, "only the early order was ever denied");

    let after = alt_block(&node);
    assert_eq!(after.balance_mode, vike_execution::BalanceMode::Authoritative);
    assert!((after.equity - 4_999.625).abs() < 1e-6, "the venue's figure: {}", after.equity);

    assert!(driver.shutdown_within(Duration::from_secs(5)), "the driver ended");
    stop(node);
}

// ── a strategy on an account that did not start STARTS HALTED, never a refused node (decision 0305, ruling 3) ──

/// A mount of the stock maker on `venue`/`symbol`, every 1m.
/// How many mounts each ACCOUNT STARTED line said follow the account (`vike_core::NoteCoreAccount::Started`).
fn mounts_following(node: &crate::RuntimeAssembly) -> Vec<String> {
    let snap = node.handle.snapshot();
    vike_execution::testing::said_note_in(&snap, vike_core::NoteCoreAccountId::Started.word())
        .iter()
        .filter_map(|n| vike_execution::testing::param_text(n, "mounts"))
        .collect()
}

fn maker_mount(venue: Venue, symbol: &str) -> vike_core::Mount {
    vike_core::Mount {
        order_client_id_code: None,
        account: None,
        venue,
        symbol: symbol.to_string(),
        interval: "1m".to_string(),
        strategy: Box::new(vike_strategy_lab::makers::spread_maker::SpreadMaker::new(1.0, 0.5))
            .into(),
        symbols: Vec::new(),
        underlying_symbol: None,
        controller_id: None,
    }
}

/// fxcm's and bybit's default `demo` accounts, both armed in the table.
fn fxcm_and_bybit() -> (AdapterPolicy, ArmingTable) {
    let policy = AdapterPolicy::default()
        .with_account("fxcm", &AccountLabel::Default, AccountTier::Demo)
        .with_account("bybit", &AccountLabel::Default, AccountTier::Demo);
    let rows =
        vec![armed_on("bybit", AccountLabel::Default), armed_on("fxcm", AccountLabel::Default)];
    (policy, table_of(&["bybit", "fxcm"], true, rows))
}

/// A node over an fxcm mount (the core's FIRST mount) and a bybit mount, whose fxcm start answers `fxcm_start`.
fn node_with_an_fx_mount(
    fxcm_start: Result<AdapterBind, VenueBackendError>,
) -> Result<crate::RuntimeAssembly, crate::RuntimeError> {
    let (policy, table) = fxcm_and_bybit();
    let backend: Arc<dyn VenueBackend> = Arc::new(
        VenueBackendScript::new(table)
            .script_start("bybit", Ok(bind(false)))
            .script_start("fxcm", fxcm_start),
    );
    let core_config = vike_core::CoreConfig {
        strategy: Some(maker_mount(Venue::Fxcm, "EURUSD")),
        extra_mounts: vec![maker_mount(Venue::Bybit, "BTCUSDT")],
        ..vike_core::CoreConfig::default()
    };
    let cfg = crate::RuntimeConfig {
        backend,
        properties_rec: None,
        seed_cash: 10_000.0,
        reconcile_enabled: false,
        core_config,
        risk_profile: Some(budget()),
        policy,
    };
    crate::assemble_runtime_with_preflight(cfg, &crate::preflight::PreflightReport::default())
}

/// The ids of the mounts the core publishes now (poked so it publishes), sorted.
fn mount_ids_now(node: &crate::RuntimeAssembly) -> Vec<String> {
    venues_now(node);
    let mut ids: Vec<String> = node
        .handle
        .snapshot()
        .mounts
        .iter()
        .filter(|m| m.kind == vike_execution::MountViewKind::Mount)
        .map(|m| m.mount_id.name().to_owned())
        .collect();
    ids.sort();
    ids
}

fn mount_id(venue: &str, symbol: &str) -> String {
    vike_model::mount_id_with(None, venue, symbol, "1m")
}

/// The `(state, cause)` the core publishes now for the engine block under `route_key` (poked so it publishes).
fn block_said(
    node: &crate::RuntimeAssembly,
    route_key: &str,
) -> Option<(vike_model::TradingState, Option<vike_model::TradingStatusCause>)> {
    venues_now(node);
    let snap = node.handle.snapshot();
    let block = snap.portfolio.venues.iter().rfind(|b| published_word(b) == route_key)?;
    block.trading_status.map(|s| (s.state(), s.cause()))
}

/// What the placeholder of an account not running under `block` publishes: `Halted` with `AccountNotRunning` and
/// the block's reason.
fn not_running_said(
    block: ArmingBlock,
) -> Option<(vike_model::TradingState, Option<vike_model::TradingStatusCause>)> {
    let cause = vike_model::TradingStatusCause::of_arming(block);
    assert!(cause.is_some(), "the control: {block:?} is a not-running reason");
    Some((vike_model::TradingState::Halted, cause))
}

/// **A weekend boot with an fxcm mount and a bybit mount STARTS** (owner 2026-11-14; decision 0305's ruling 3): the
/// gatewayhub refuses fxcm's start for the closed FX market, so the fxcm account is NOT RUNNING with the block and its
/// mount STARTS HALTED on the account's placeholder (`fxcm#stopped`, which says `AccountNotRunning(FxMarketClosed)`);
/// the node does not exit, bybit and its mount run `Active`; at the open the account watcher's start of fxcm appends
/// its engine and the mount trades it.
#[test]
fn a_weekend_boot_starts_the_fx_mount_halted_runs_the_rest_and_the_open_trades_it() {
    let mut node =
        node_with_an_fx_mount(Err(VenueBackendError::NotRunning(ArmingBlock::FxMarketClosed)))
            .expect("the node STARTS: a mount on an account that did not start never refuses it");
    assert!(
        node.hot.runs(vike_execution::testing::account_key("bybit"))
            && !node.hot.runs(vike_execution::testing::account_key("fxcm"))
    );
    assert!(
        node.not_running
            .iter()
            .any(|nr| nr.venue == "fxcm" && nr.block == ArmingBlock::FxMarketClosed),
        "{:?}",
        node.not_running
    );
    let mut both = vec![mount_id("bybit", "BTCUSDT"), mount_id("fxcm", "EURUSD")];
    both.sort();
    assert_eq!(mount_ids_now(&node), both, "both mounts run from the boot");
    assert_eq!(block_said(&node, "fxcm#stopped"), not_running_said(ArmingBlock::FxMarketClosed));
    assert_eq!(block_said(&node, "bybit"), Some((vike_model::TradingState::Active, None)));

    // The open: fxcm's account starts in the running node, and its mount follows it.
    let (policy, table) = fxcm_and_bybit();
    let hot_backend =
        Arc::new(VenueBackendScript::new(table).script_start("fxcm", Ok(bind(false))));
    match node.hot.start_account(
        &dynb(&hot_backend),
        policy.accounts,
        "fxcm",
        &AccountLabel::Default,
        None,
    ) {
        HotAccountStart::Started { route_key, .. } => {
            assert_eq!(route_key, vike_execution::testing::account_key("fxcm"))
        }
        other => panic!("expected fxcm to start at the open, got {other:?}"),
    }
    assert!(
        wait_until(Duration::from_secs(10), || block_said(&node, "fxcm")
            == Some((vike_model::TradingState::Active, None))),
        "the account's own engine runs: {:?} ({:?})",
        block_said(&node, "fxcm"),
        node.handle.snapshot().recent_events
    );
    assert!(
        mounts_following(&node).iter().any(|m| m == "1"),
        "the mount follows its account: {:?}",
        node.handle.snapshot().recent_events
    );
    assert_eq!(mount_ids_now(&node), both, "no mount was added or lost");
    stop(node);
}

/// **A box whose EVERY account failed at its adapter start STARTS with no engine** (owner 2026-11-15, "1.a": an ibkr
/// box with IB Gateway down): the node does not exit, the mount starts halted on the account's placeholder, the
/// account is NOT RUNNING with its block and the core holds no account's engine; when the venue connects, the account
/// joins the running core BY ITSELF and the mount follows it (an order on a joined engine is placed:
/// `crates/vike-core/tests/wiring/hot_engine_add.rs`).
#[test]
fn a_node_whose_every_account_failed_at_its_adapter_start_starts_with_no_engine_and_the_account_joins_later()
 {
    let policy = demo_policy();
    let table = table(vec![armed(AccountLabel::Default)]);
    let backend: Arc<dyn VenueBackend> =
        Arc::new(VenueBackendScript::new(table.clone()).script_start(
            "bybit",
            Err(VenueBackendError::NotRunning(ArmingBlock::VenueUnreachable)),
        ));
    let cfg = crate::RuntimeConfig {
        backend,
        properties_rec: None,
        seed_cash: 10_000.0,
        reconcile_enabled: false,
        core_config: vike_core::CoreConfig {
            strategy: Some(maker_mount(Venue::Bybit, "BTCUSDT")),
            ..vike_core::CoreConfig::default()
        },
        risk_profile: Some(budget()),
        policy: policy.clone(),
    };
    let mut node =
        crate::assemble_runtime_with_preflight(cfg, &crate::preflight::PreflightReport::default())
            .expect("the node STARTS with no engine: a venue that is not connected never ends it");
    assert!(!node.hot.runs(vike_execution::testing::account_key("bybit")));
    assert!(
        node.not_running
            .iter()
            .any(|nr| nr.venue == "bybit" && nr.block == ArmingBlock::VenueUnreachable),
        "{:?}",
        node.not_running
    );
    assert_eq!(mount_ids_now(&node), [mount_id("bybit", "BTCUSDT")], "the mount runs, halted");
    let blocks = node.handle.snapshot().portfolio.venues.clone();
    let keys: Vec<String> = blocks.iter().map(published_word).collect();
    let no_account =
        format!("{}{}", vike_core::NO_ACCOUNT_ROUTE_KEY, vike_execution::RETIRED_ROUTE_KEY_SUFFIX);
    assert_eq!(
        keys,
        [no_account.as_str(), "bybit#stopped"],
        "no account runs, only the placeholders are held"
    );
    assert_eq!(block_said(&node, "bybit#stopped"), not_running_said(ArmingBlock::VenueUnreachable));

    // The venue connects: the account starts in the running node, and its mount follows it.
    let hot_backend =
        Arc::new(VenueBackendScript::new(table).script_start("bybit", Ok(bind(false))));
    match node.hot.start_account(
        &dynb(&hot_backend),
        policy.accounts,
        "bybit",
        &AccountLabel::Default,
        None,
    ) {
        HotAccountStart::Started { route_key, .. } => {
            assert_eq!(route_key, vike_execution::testing::account_key("bybit"))
        }
        other => panic!("expected bybit to join, got {other:?}"),
    }
    assert!(
        wait_until(Duration::from_secs(10), || block_said(&node, "bybit")
            == Some((vike_model::TradingState::Active, None))),
        "its engine is published and runs: {:?} ({:?})",
        node.handle.snapshot().portfolio.venues,
        node.handle.snapshot().recent_events
    );
    assert!(
        node.hot.runs(vike_execution::testing::account_key("bybit")),
        "the node knows the account runs now"
    );
    assert_eq!(mount_ids_now(&node), [mount_id("bybit", "BTCUSDT")]);
    stop(node);
}

/// A strategy that trades `ETHUSDT` beside its own symbol, and does nothing else.
struct TradesEth;

impl vike_model::Strategy<vike_core::LiveBroker<'_>> for TradesEth {
    fn symbols(&self) -> Vec<String> {
        vec!["ETHUSDT".to_string()]
    }
}

/// The legs the core publishes now for mount `id` (poked so it publishes): `None` when it declares none or is absent.
fn legs_now(node: &crate::RuntimeAssembly, id: &str) -> Option<Vec<(String, String)>> {
    venues_now(node);
    let snap = node.handle.snapshot();
    let mount = snap.mounts.iter().find(|m| m.mount_id.name() == id)?;
    mount.legs.as_ref().map(|legs| legs.to_vec())
}

/// **A strategy that mounts on a placeholder keeps every leg its account's engine will trade** (the step-2b review's
/// S2): bybit does not start, a `.rs` file's late mount (`AccountChange::AddMounts`) declares `ETHUSDT`, which bybit's
/// engine trades (a boot mount's declared leg), and the placeholder trades it too, so the leg is declared at the
/// mount and still declared once bybit starts and the mount follows it. A placeholder that traded the first route's
/// one symbol dropped the leg, and its orders stayed refused after the start.
#[test]
fn a_late_mount_on_a_placeholder_keeps_the_legs_its_accounts_engine_will_trade() {
    let policy = demo_policy();
    let table = table(vec![armed(AccountLabel::Default)]);
    let backend: Arc<dyn VenueBackend> =
        Arc::new(VenueBackendScript::new(table.clone()).script_start(
            "bybit",
            Err(VenueBackendError::NotRunning(ArmingBlock::VenueUnreachable)),
        ));
    let boot = vike_core::Mount {
        symbols: vec![vike_core::MountLeg::same_venue("ETHUSDT")],
        ..maker_mount(Venue::Bybit, "BTCUSDT")
    };
    let cfg = crate::RuntimeConfig {
        backend,
        properties_rec: None,
        seed_cash: 10_000.0,
        reconcile_enabled: false,
        core_config: vike_core::CoreConfig {
            strategy: Some(boot),
            ..vike_core::CoreConfig::default()
        },
        risk_profile: Some(budget()),
        policy: policy.clone(),
    };
    let mut node =
        crate::assemble_runtime_with_preflight(cfg, &crate::preflight::PreflightReport::default())
            .expect("the node STARTS with no engine");
    let late = vike_core::Mount {
        controller_id: Some("late".to_string()),
        strategy: Box::new(TradesEth).into(),
        ..maker_mount(Venue::Bybit, "BTCUSDT")
    };
    node.handle.event_sender().add_account_mounts(Box::new(vec![late])).expect("the core runs");
    let leg = vec![("bybit".to_string(), "ETHUSDT".to_string())];
    assert!(
        wait_until(Duration::from_secs(10), || legs_now(&node, "late").as_ref() == Some(&leg)),
        "the late mount declares the leg on the placeholder: {:?} ({:?})",
        legs_now(&node, "late"),
        node.handle.snapshot().recent_events
    );

    let hot_backend =
        Arc::new(VenueBackendScript::new(table).script_start("bybit", Ok(bind(false))));
    match node.hot.start_account(
        &dynb(&hot_backend),
        policy.accounts,
        "bybit",
        &AccountLabel::Default,
        None,
    ) {
        HotAccountStart::Started { route_key, .. } => {
            assert_eq!(route_key, vike_execution::testing::account_key("bybit"))
        }
        other => panic!("expected bybit to join, got {other:?}"),
    }
    assert!(
        wait_until(Duration::from_secs(10), || block_said(&node, "bybit")
            == Some((vike_model::TradingState::Active, None))),
        "bybit runs: {:?}",
        node.handle.snapshot().recent_events
    );
    assert!(
        mounts_following(&node).iter().any(|m| m == "2"),
        "both mounts follow the account: {:?}",
        node.handle.snapshot().recent_events
    );
    assert_eq!(legs_now(&node, "late"), Some(leg), "the leg is still declared on bybit's engine");
    stop(node);
}

/// **An account refused for a cause of its OWN starts its mount halted too** (decision 0305's ruling 3; a refused
/// node before it): fxcm without credentials is NOT RUNNING, its mount STARTS and says
/// `AccountNotRunning(NoCredentials)`, and bybit and its mount run untouched.
#[test]
fn a_mount_on_an_account_refused_for_its_own_cause_starts_halted_and_the_rest_runs() {
    let node =
        node_with_an_fx_mount(Err(VenueBackendError::NotRunning(ArmingBlock::NoCredentials)))
            .expect("the node STARTS: only that account's mount waits");
    assert!(
        node.hot.runs(vike_execution::testing::account_key("bybit"))
            && !node.hot.runs(vike_execution::testing::account_key("fxcm"))
    );
    let mut both = vec![mount_id("bybit", "BTCUSDT"), mount_id("fxcm", "EURUSD")];
    both.sort();
    assert_eq!(mount_ids_now(&node), both);
    assert_eq!(block_said(&node, "fxcm#stopped"), not_running_said(ArmingBlock::NoCredentials));
    assert_eq!(block_said(&node, "bybit"), Some((vike_model::TradingState::Active, None)));
    stop(node);
}

/// **A node where NO account runs, each for a cause of its OWN, STARTS when a strategy is mounted** (decision 0305's
/// ruling 3): its bybit account has no credentials and its mount names `bybit#ALT`, which NO row names. The node does
/// not end in `NoAccountRuns`: it holds no account's engine, both mounts start halted on their accounts'
/// placeholders, `ALT` is listed NOT RUNNING as `NoAccountRow`, and the node serves its reads meanwhile.
#[test]
fn a_node_where_no_account_runs_starts_its_mounts_halted_and_an_account_with_no_row_is_listed() {
    let policy = demo_policy();
    let table = table(vec![armed(AccountLabel::Default)]);
    let backend: Arc<dyn VenueBackend> = Arc::new(
        VenueBackendScript::new(table)
            .script_start("bybit", Err(VenueBackendError::NotRunning(ArmingBlock::NoCredentials))),
    );
    let on_alt = vike_core::Mount { account: Some(alt()), ..maker_mount(Venue::Bybit, "ETHUSDT") };
    let cfg = crate::RuntimeConfig {
        backend,
        properties_rec: None,
        seed_cash: 10_000.0,
        reconcile_enabled: false,
        core_config: vike_core::CoreConfig {
            strategy: Some(maker_mount(Venue::Bybit, "BTCUSDT")),
            extra_mounts: vec![on_alt],
            ..vike_core::CoreConfig::default()
        },
        risk_profile: Some(budget()),
        policy,
    };
    let node =
        crate::assemble_runtime_with_preflight(cfg, &crate::preflight::PreflightReport::default())
            .expect("the node STARTS: a mount on an account that does not run never refuses it");
    let listed: Vec<(String, ArmingBlock)> =
        node.not_running.iter().map(|nr| (nr.route_key(), nr.block)).collect();
    assert!(listed.contains(&("bybit".to_string(), ArmingBlock::NoCredentials)), "{listed:?}");
    assert!(listed.contains(&("bybit#ALT".to_string(), ArmingBlock::NoAccountRow)), "{listed:?}");
    assert_eq!(mount_ids_now(&node).len(), 2, "both mounts run, halted");
    let keys: Vec<String> =
        node.handle.snapshot().portfolio.venues.iter().map(published_word).collect();
    let no_account =
        format!("{}{}", vike_core::NO_ACCOUNT_ROUTE_KEY, vike_execution::RETIRED_ROUTE_KEY_SUFFIX);
    assert_eq!(
        keys,
        [no_account.as_str(), "bybit#stopped", "bybit#ALT#stopped"],
        "no account's engine, only the placeholders"
    );
    assert_eq!(block_said(&node, "bybit#stopped"), not_running_said(ArmingBlock::NoCredentials));
    assert_eq!(block_said(&node, "bybit#ALT#stopped"), not_running_said(ArmingBlock::NoAccountRow));
    stop(node);
}

// ---- a paper mount booked through a rate (decision 0243 item 5) ------------------------------------------

/// Oanda's `paper` account `label` whose row states `USDJPY` and that its money is `USD`.
fn usd_paper_on_usdjpy(label: &AccountLabel) -> vike_secrets::AccountRow {
    vike_secrets::AccountRow {
        id: 31,
        venue: "oanda".to_string(),
        tier: AccountTier::Paper,
        label: label.text().map(str::to_string),
        venue_account_id: None,
        parent_id: None,
        active: true,
        last_verified_at: None,
        max_exposure: None,
        leverage: None,
        symbol: Some("USDJPY".to_string()),
        margin_mode: None,
        facts: BTreeMap::from([("account_currency".to_string(), "USD".to_string())]),
    }
}

/// What a foreign-mount notice said: the account's word, the symbol, the ledger's currency and the mount's.
type MountSaid = (String, String, vike_model::Asset, vike_model::Asset);

fn usdjpy_said(route_key: &str) -> MountSaid {
    let jpy = vike_model::Asset::from_word("JPY").expect("an asset code");
    (route_key.to_string(), "USDJPY".to_string(), vike_model::Asset::USD, jpy)
}

/// **A `paper` start whose engine declared its mount quoted in another currency says so before the engine joins the
/// core** (the root notes it for its mount timer, `HotAccounts::with_foreign_mount_notice`), once; a paper account
/// whose row states no currency declares nothing and nothing is said of it.
#[test]
fn a_paper_start_on_an_own_mark_mount_is_said_and_a_plain_paper_start_is_not() {
    let mut node = running_node(false);
    let (told, heard) = std::sync::mpsc::channel::<MountSaid>();
    node.hot.foreign_mount_notice = Some(Box::new(
        move |route_key: vike_model::accounts::account_keys::AccountRef,
              symbol: &str,
              ledger: vike_model::Asset,
              quote: vike_model::Asset| {
            told.send((route_key.word(), symbol.to_string(), ledger, quote))
                .expect("the test listens");
        },
    ));
    let backend = Arc::new(VenueBackendScript::new(table(vec![armed(AccountLabel::Default)])));

    let plain = demo_policy().with_account("bybit", &alt(), AccountTier::Paper).accounts;
    let started = node.hot.start_account(&dynb(&backend), plain, "bybit", &alt(), None);
    assert!(matches!(started, HotAccountStart::Started { .. }), "{started:?}");
    assert!(heard.try_recv().is_err(), "a paper account that states no currency declares no mount");

    let rows = demo_policy().with_account_row(usd_paper_on_usdjpy(&alt())).accounts;
    let started = node.hot.start_account(&dynb(&backend), rows, "oanda", &alt(), None);
    assert!(
        matches!(started, HotAccountStart::Started { tier: AccountTier::Paper, .. }),
        "{started:?}"
    );
    assert_eq!(heard.try_recv(), Ok(usdjpy_said("oanda#ALT")));
    assert!(heard.try_recv().is_err(), "once, for the one account started");
    assert!(backend.calls().is_empty(), "a paper start reaches no venue: {:?}", backend.calls());
    stop(node);
}

/// **The boot's `paper` engine on such a mount is said when the root binds the hook**: the boot builds its engines
/// before the root has a hook to hear them, so they are kept and replayed once, in the order they were built.
#[test]
fn the_boots_own_mark_paper_mount_is_said_when_the_root_binds_the_hook() {
    let policy =
        AdapterPolicy::default().with_account_row(usd_paper_on_usdjpy(&AccountLabel::Default));
    let backend: Arc<dyn VenueBackend> =
        Arc::new(VenueBackendScript::new(table_of(&["oanda"], true, Vec::new())));
    let config = crate::RuntimeConfig {
        backend,
        properties_rec: None,
        seed_cash: 10_000.0,
        reconcile_enabled: false,
        core_config: vike_core::CoreConfig::default(),
        risk_profile: Some(budget()),
        policy,
    };
    let mut node = crate::assemble_runtime_with_preflight(
        config,
        &crate::preflight::PreflightReport::default(),
    )
    .expect("a node of one paper account assembles");
    let (told, heard) = std::sync::mpsc::channel::<MountSaid>();
    node.hot = node.hot.with_foreign_mount_notice(move |route_key, symbol, ledger, quote| {
        told.send((route_key.word(), symbol.to_string(), ledger, quote)).expect("the test listens");
    });
    assert_eq!(heard.try_recv(), Ok(usdjpy_said("oanda")));
    assert!(heard.try_recv().is_err(), "once");
    stop(node);
}
