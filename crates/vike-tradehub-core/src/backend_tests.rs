//! The venue port, judged apart from any venue: `VenueBackendPaper`'s rows, and the fold's side of the
//! seam driven through a `VenueBackendScript` — WHEN the fold asks the backend (the budget refusal
//! before the start, the identity record after the commission schedule, a stop word that reaches the
//! start) and what it does with each answer.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};
use vike_model::Venue;

use vike_config::ArmingAccount;
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::{AccountTier, ArmingBlock, GridSource, VenueAdapterDeclarationView, Withhold};
use vike_strategy_lab::makers::spread_maker::SpreadMaker;

use super::*;
use crate::empty_report_fetches;
use crate::test_support::doubles::NoopClient;
use crate::test_support::risk::budget;
use crate::{
    AdapterEnv, AdapterPolicy, EngineError, make_engine_for_account, stopped_by_the_live_switch,
};

// ---- VenueBackendPaper ----------------------------------------------------------------------------

fn paper_rows(policy: &AdapterPolicy) -> Vec<ArmingAccount> {
    let table = VenueBackendPaper::new(&policy.accounts).arming_table().expect("it always answers");
    crate::venue_arming(&table, policy)
}

/// A paper box: a `paper` account runs the simulator, a `demo` or `live` one is NOT RUNNING with the
/// switch's own word — never a paper stand-in — and an account the table refuses keeps its cause.
#[test]
fn the_paper_backend_runs_paper_and_stops_everything_else() {
    let policy = AdapterPolicy::default()
        .with_account("binance", &AccountLabel::Default, AccountTier::Paper)
        .with_account("bybit", &AccountLabel::Default, AccountTier::Demo)
        .with_account("okx", &AccountLabel::Default, AccountTier::Live);
    let rows = paper_rows(&policy);
    let of = |venue: &str| {
        let r =
            rows.iter().find(|r| r.venue.word() == venue && r.is_default_account()).expect("a row");
        (r.tier, r.effective, r.block)
    };
    assert_eq!(
        of("binance"),
        (Some(AccountTier::Paper), Some(AccountTier::Paper), ArmingBlock::PaperTier)
    );
    assert_eq!(of("bybit"), (Some(AccountTier::Demo), None, ArmingBlock::LiveSwitchOff));
    assert_eq!(of("okx"), (Some(AccountTier::Live), None, ArmingBlock::LiveSwitchOff));
    assert_eq!(of("deribit"), (None, None, ArmingBlock::NoAccountRow), "no row at all");
}

/// The paper backend's stops ARE `stopped_by_the_live_switch`'s: one answer for the switch, two
/// readers (the paper arm publishes it, the backend's table shows it).
#[test]
fn the_paper_backend_agrees_with_the_live_switch_stop() {
    let policy = AdapterPolicy::default()
        .with_account("bybit", &AccountLabel::Default, AccountTier::Demo)
        .with_account("bybit", &AccountLabel::parse("ALT").unwrap(), AccountTier::Live)
        .with_account("okx", &AccountLabel::Default, AccountTier::Paper);
    let from_table: Vec<(String, AccountLabel)> = paper_rows(&policy)
        .iter()
        .filter(|r| r.block == ArmingBlock::LiveSwitchOff)
        .map(|r| (r.venue.to_string(), r.label))
        .collect();
    let stopped: Vec<(String, AccountLabel)> =
        stopped_by_the_live_switch(vike_model::VENUES, &policy)
            .into_iter()
            .filter(|n| n.block == ArmingBlock::LiveSwitchOff)
            .map(|n| (n.venue, n.account))
            .collect();
    assert!(!stopped.is_empty(), "premise: the policy stops something");
    let mut a = from_table;
    let mut b = stopped;
    a.sort();
    b.sort();
    assert_eq!(a, b);
}

/// The paper backend dials nothing: every venue's adapter is "present" (the wiring table's engine
/// rows are the wired markets), it starts no client, and a start is the switch's stop.
#[test]
fn the_paper_backend_dials_nothing() {
    let backend = VenueBackendPaper::new(&AdapterPolicy::default().accounts);
    let table = backend.arming_table().expect("it always answers");
    assert_eq!(table.wired_markets(), crate::wired_markets(), "every engine row is wired");
    let (tx, _rx) = vike_execution::event_channel(4);
    let account = AccountLabel::Default;
    let query = AdapterStartQuery {
        venue: "bybit",
        account: &account,
        tier: AccountTier::Demo,
        symbol: "BTCUSDT",
        declared_legs: &[],
        reconcile_enabled: false,
        risk_profile: None,
        market_slippage: None,
        halt_admit: vike_model::HaltAdmit::Admit,
        withhold: None,
        account_leverage: None,
        route_key: vike_execution::testing::account_key("bybit"),
        properties_rec: None,
    };
    assert_eq!(
        backend.start_adapter(query, &tx, None).unwrap_err(),
        VenueBackendError::NotRunning(ArmingBlock::LiveSwitchOff)
    );
    assert!(
        backend
            .preflight_plan(&PreflightQuery { clock_venues: &[] })
            .unwrap()
            .credential_venues
            .is_empty()
    );
    assert_eq!(backend.net_reading(), NetReading::Unknown);
}

// ---- the fold's side of the seam, over a VenueBackendScript -------------------------------------

/// One default-account row of `bybit` in a table that says the venue's adapter is present.
fn bybit_table(
    tier: Option<AccountTier>,
    effective: Option<AccountTier>,
    block: ArmingBlock,
) -> ArmingTable {
    venue_table("bybit", tier, effective, block)
}

/// [`bybit_table`] for any `venue`.
fn venue_table(
    venue: &'static str,
    tier: Option<AccountTier>,
    effective: Option<AccountTier>,
    block: ArmingBlock,
) -> ArmingTable {
    let facts = BTreeMap::from([(
        venue.to_string(),
        VenueAdapterDeclarationView {
            adapter_present: true,
            addresses_accounts: true,
            takes_reconcile_trigger: false,
            grid_source: GridSource::NoGrid,
            process_exclusive: None,
            clock_declaration_word: vike_model::ClockDeclarationKind::NotWired,
        },
    )]);
    ArmingTable::new(
        facts,
        vec![ArmingRow {
            arming: ArmingAccount {
                venue: vike_model::Venue::from_word(venue).expect("a roster venue"),
                label: AccountLabel::Default,
                tier,
                effective,
                block,
                account_ids: vec![1],
            },
            book: None,
        }],
    )
}

/// A reconcile client that logs the order its two optional reads are made in.
struct OrderedReconcile(Arc<Mutex<Vec<&'static str>>>);

impl vike_execution::recon::ReconcileClient for OrderedReconcile {
    empty_report_fetches!();
    fn fetch_commission_rates(&self) -> Result<Option<vike_model::CommissionSchedule>, String> {
        self.0.lock().expect("log").push("commission_rates");
        Ok(None)
    }
    fn fetch_account_identity(&self) -> Result<Option<String>, String> {
        self.0.lock().expect("log").push("account_identity");
        Ok(None)
    }
}

fn bind(
    bound_tier: AccountTier,
    recon: Option<Box<dyn vike_execution::recon::ReconcileClient>>,
) -> AdapterBind {
    AdapterBind {
        client: Box::new(NoopClient),
        reconcile: recon,
        bound_tier,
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

/// One start of bybit's default account through the fold over `backend` and `table`.
fn start(
    backend: &VenueBackendScript,
    table: &ArmingTable,
    policy: &AdapterPolicy,
    risk: Option<&vike_model::ProfileRisk>,
) -> Result<crate::EngineAndReconcile, EngineError> {
    start_on("bybit", backend, table, policy, risk)
}

/// [`start`] for any `venue` the table and the backend script know.
fn start_on(
    venue: &str,
    backend: &VenueBackendScript,
    table: &ArmingTable,
    policy: &AdapterPolicy,
    risk: Option<&vike_model::ProfileRisk>,
) -> Result<crate::EngineAndReconcile, EngineError> {
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let mut env = AdapterEnv::new(backend, table, &tx, &mut live);
    env.risk_profile = risk;
    env.policy = Some(policy);
    make_engine_for_account(&mut env, venue, "BTCUSDT", &AccountLabel::Default, &[])
}

/// The NOT RUNNING answer of a start, or a panic naming what came back instead.
fn stopped_of(result: Result<crate::EngineAndReconcile, EngineError>) -> crate::ArmingNotRunning {
    match result {
        Err(EngineError::NotRunning(stopped)) => stopped,
        Err(other) => panic!("expected NOT RUNNING, got the refusal: {other}"),
        Ok((engine, _)) => panic!("expected NOT RUNNING, got an engine at {}", engine.tier),
    }
}

fn demo_policy() -> AdapterPolicy {
    AdapterPolicy::default().with_account("bybit", &AccountLabel::Default, AccountTier::Demo)
}

/// **R38: the identity record comes AFTER the commission schedule, never before.** On binance spot the
/// account id and the commission rates ride ONE body and the client keeps the id from whichever
/// call fetches first: asking first costs two signed reads instead of zero extra. The scripted
/// reconcile client logs its two reads in the order they were made.
#[test]
fn the_identity_is_recorded_after_the_commission_schedule() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let table = bybit_table(Some(AccountTier::Demo), Some(AccountTier::Demo), ArmingBlock::None);
    let backend = VenueBackendScript::new(table.clone()).script_start(
        "bybit",
        Ok(bind(AccountTier::Demo, Some(Box::new(OrderedReconcile(Arc::clone(&log)))))),
    );
    let (engine, recon) =
        start(&backend, &table, &demo_policy(), Some(&budget())).expect("a scripted bind starts");
    assert_eq!(engine.tier, AccountTier::Demo, "the engine runs at the tier the client bound");
    assert!(recon.is_some(), "the reconcile client is handed to the caller");
    assert_eq!(
        *log.lock().expect("log"),
        vec!["commission_rates", "account_identity"],
        "the fee-rate read comes first, the identity read after it"
    );
    let calls = backend.calls();
    assert!(matches!(
        calls[0],
        VenueBackendScriptCall::Start { tier: AccountTier::Demo, withhold: None, .. }
    ));
    assert_eq!(
        calls[1],
        VenueBackendScriptCall::RecordIdentity {
            venue: "bybit".to_string(),
            account: AccountLabel::Default,
            bound_tier: AccountTier::Demo,
            reconcile_present: true,
        }
    );
    assert_eq!(calls.len(), 2);
}

/// A reconcile client that stamps every read with the wall clock at the read, as IBKR's socket client stamps its fill
/// rows, and holds the read a few milliseconds so a clock taken after it reads later.
struct ReadStamps(Arc<Mutex<Vec<i64>>>);

impl ReadStamps {
    fn read(&self) {
        self.0.lock().expect("log").push(vike_model::now_ms());
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
}

impl vike_execution::recon::ReconcileClient for ReadStamps {
    fn fetch_order_status_reports(
        &self,
        _since: i64,
    ) -> Result<Vec<vike_model::OrderStatusReport>, String> {
        Ok(vec![])
    }
    fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<vike_model::FillReport>, String> {
        self.read();
        Ok(vec![])
    }
    fn fetch_position_status_reports(
        &self,
    ) -> Result<Vec<vike_model::PositionStatusReport>, String> {
        Ok(vec![])
    }
    fn fetch_commission_rates(&self) -> Result<Option<vike_model::CommissionSchedule>, String> {
        self.read();
        Ok(None)
    }
}

/// A backend that stamps the wall clock when the fold ASKS it for an adapter, runs `at_ask` (what a real start does
/// to the process besides answering: a first start on a never-listed symbol fetches its kept row), holds the ask a
/// few milliseconds (so a clock taken after the ask reads later) and answers from the script.
struct StartStamped<'a> {
    script: &'a VenueBackendScript,
    asked: Mutex<Vec<i64>>,
    at_ask: fn(),
}

impl VenueBackend for StartStamped<'_> {
    fn arming_table(&self) -> Result<ArmingTable, VenueBackendError> {
        self.script.arming_table()
    }
    fn preflight_plan(&self, q: &PreflightQuery<'_>) -> Result<PreflightPlan, VenueBackendError> {
        self.script.preflight_plan(q)
    }
    fn server_time_ms(&self, venue: &str, tier: AccountTier) -> Result<i64, ServerTimeGap> {
        self.script.server_time_ms(venue, tier)
    }
    fn authed_read(&self, venue: &str) -> Result<(), CredentialGap> {
        self.script.authed_read(venue)
    }
    fn net_reading(&self) -> NetReading {
        self.script.net_reading()
    }
    fn report_not_running(&self, venue: &str, rows: &[ArmingAccount]) {
        self.script.report_not_running(venue, rows);
    }
    fn start_adapter(
        &self,
        q: AdapterStartQuery<'_>,
        events: &EventSender,
        trigger: Option<Sender<String>>,
    ) -> Result<AdapterBind, VenueBackendError> {
        self.asked.lock().expect("log").push(vike_model::now_ms());
        (self.at_ask)();
        std::thread::sleep(std::time::Duration::from_millis(3));
        self.script.start_adapter(q, events, trigger)
    }
    fn record_identity(
        &self,
        q: &VenueAdapterIdentityRecord<'_>,
        recon: Option<&dyn ReconcileClient>,
    ) -> Result<(), VenueBackendError> {
        self.script.record_identity(q, recon)
    }
}

/// **The account's venue link start is taken BEFORE the adapter start is asked** (`Engine::venue_link_started_ms`, the
/// end of the window in which the reconcile pass books our own fills that landed while the node was down), so the
/// link comes up at or after it, and so does every read of the account's reconcile client: the start's own fee-rate
/// read and a later pass's fill read. A fill row stamped when it was READ (IBKR's socket client) therefore never falls
/// inside that window on one clock (`crates/vike-core/src/runtime/tests/restore/fills_while_down.rs`'s
/// `a_fill_stamped_when_read_after_the_link_start_is_held`). The backend holds the ask 3 ms, so a stamp moved after it
/// reads later than the ask. The engine also carries the book the table resolved (`Engine::venue_book`), the
/// shared-book warning's identity.
#[test]
fn the_venue_link_start_is_taken_before_the_adapter_start_is_asked() {
    let reads = Arc::new(Mutex::new(Vec::new()));
    let base = bybit_table(Some(AccountTier::Demo), Some(AccountTier::Demo), ArmingBlock::None);
    let book = vike_model::BookId::new("bybit", "UID-77").expect("a book");
    let mut row = base.rows()[0].clone();
    row.book = Some(book.clone());
    let facts = base.facts_of("bybit").expect("the venue's facts").clone();
    let table = ArmingTable::new(BTreeMap::from([("bybit".to_string(), facts)]), vec![row]);
    let script = VenueBackendScript::new(table.clone()).script_start(
        "bybit",
        Ok(bind(AccountTier::Demo, Some(Box::new(ReadStamps(Arc::clone(&reads)))))),
    );
    let backend = StartStamped { script: &script, asked: Mutex::new(Vec::new()), at_ask: || {} };
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let mut env = AdapterEnv::new(&backend, &table, &tx, &mut live);
    let risk = budget();
    let policy = demo_policy();
    env.risk_profile = Some(&risk);
    env.policy = Some(&policy);

    let (engine, recon) =
        make_engine_for_account(&mut env, "bybit", "BTCUSDT", &AccountLabel::Default, &[])
            .expect("a scripted bind starts");
    recon.expect("the reconcile client").fetch_fill_reports(0).expect("a pass's read");

    let started = engine.venue_link_started_ms.expect("a venue start states when it began");
    let asked = backend.asked.lock().expect("log").clone();
    assert_eq!(asked.len(), 1, "one adapter start: {asked:?}");
    assert!(started <= asked[0], "taken before the ask: started {started}, asked {asked:?}");
    let reads = reads.lock().expect("log").clone();
    assert_eq!(reads.len(), 2, "the start's fee-rate read and the pass's fill read: {reads:?}");
    assert!(reads.iter().all(|read| *read >= started), "started {started}, reads {reads:?}");
    assert_eq!(engine.venue_book, Some(book), "the book the table resolved");
}

/// **An engine's static commission is read AFTER the backend start, by the mount's KEPT row as the datahub's FILE
/// holds it then** (the owner's law of 2026-12-25; `assemble_engine`). A first start on a never-listed symbol fetches
/// its row, and this process read the venue's list BEFORE that (the account's cold start, `node/accounts.rs`'s
/// `stated_engine_symbol`), so the rows it keeps (`vike_catalog::KEPT_LIST_REREAD`: a minute) predate the row. Here
/// the installed folder holds no aster list at that first read, and the backend's ASK writes one holding a
/// PERPETUAL's row of `ROWUSDT`: the engine is tagged with the perpetual row's schedule, which the list as last
/// looked at (no list: none), a read before the start and a read of the name (no `.P`: the pair's) all miss.
/// Through the FILE on purpose: held rows (`vike_catalog::hold_kept_list`) answer before any kept read, so a test
/// that holds the row passes without the look. (The folder this process installs is this test's, and aster's list is
/// no other test's.)
#[test]
fn a_row_the_start_fetched_is_the_engines_static_commission() {
    const SYMBOL: &str = "ROWUSDT";
    static FOLDER: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    fn write_the_list() {
        let mut row = vike_model::Instrument::new(
            Venue::Aster,
            SYMBOL,
            "ROW",
            "USDT",
            vike_model::test_support::instruments::perp(vike_model::Margining::Linear, "USDT"),
        );
        row.naming = Some(vike_model::InstrumentNaming::User(SYMBOL.to_string()));
        let list = vike_catalog::VenueInstrumentList {
            venue: "aster".to_string(),
            refreshed_ms: Some(1),
            truncated: false,
            last_error: None,
            last_try_ms: None,
            instruments: vec![row],
            added_by_operator: Vec::new(),
        };
        let (msgpack, _json) = vike_catalog::kept_list_bytes(&list).expect("a list that writes");
        let folder = FOLDER.get().expect("the installed folder");
        std::fs::write(vike_catalog::kept_msgpack_file(folder, "aster"), msgpack)
            .expect("the list's file");
    }
    let folder = tempfile::tempdir().expect("a folder");
    FOLDER.set(folder.path().to_path_buf()).expect("installed once");
    vike_catalog::use_kept_lists(folder.path().to_path_buf());
    let tier = AccountTier::Demo;
    let table = venue_table("aster", Some(tier), Some(tier), ArmingBlock::None);
    let script = VenueBackendScript::new(table.clone()).script_start("aster", Ok(bind(tier, None)));
    let backend =
        StartStamped { script: &script, asked: Mutex::new(Vec::new()), at_ask: write_the_list };
    let policy = AdapterPolicy::default().with_account("aster", &AccountLabel::Default, tier);
    let risk = budget();
    let (tx, _rx) = vike_execution::event_channel(8);
    let mut live = HashSet::new();
    let mut env = AdapterEnv::new(&backend, &table, &tx, &mut live);
    env.risk_profile = Some(&risk);
    env.policy = Some(&policy);

    // The cold start's read, before the venue start: this process now keeps "no list" for aster.
    assert!(vike_catalog::kept_list_now("aster").is_none(), "premise: no list before the start");
    assert_eq!(
        vike_catalog::kept_row_of("aster", SYMBOL),
        None,
        "premise: no row before the start"
    );
    let (engine, _) =
        make_engine_for_account(&mut env, "aster", SYMBOL, &AccountLabel::Default, &[])
            .expect("a scripted bind starts");
    assert_eq!(
        engine.commission_schedule,
        Some(vike_venues::commission_schedule_for("aster-perp")),
        "the row the start brought prices the engine"
    );
}

/// **A DEMO or LIVE engine on a symbol with no kept row says its ESTIMATE is none, never that its fills are free**:
/// the venue charges its account whatever this process estimates, so the paper book's words ("its fills are charged
/// no commission") would be false there. Said once at the engine's build, and only when a commission was dropped:
/// a venue that reports the account's own rate is estimated at that rate, with or without the row, and nothing is
/// said. (aster keeps no row of `NOROWUSDT.P` in any test's world.)
#[tracing_test::traced_test]
#[test]
fn a_demo_engine_with_no_kept_row_says_its_estimate_is_none_never_that_its_fills_are_free() {
    let missing = "`aster` `NOROWUSDT.P` has no row in the datahub's kept instrument list";
    let tier = AccountTier::Demo;
    let reported =
        vike_model::CommissionSchedule::PercentMakerTaker { maker_bps: 1.0, taker_bps: 3.0 };
    let table = venue_table("aster", Some(tier), Some(tier), ArmingBlock::None);
    let backend = VenueBackendScript::new(table.clone())
        .script_start("aster", Ok(bind(tier, None)))
        .script_start("aster", Ok(bind(tier, Some(Box::new(ReportedRate(Some(reported)))))));
    let policy = AdapterPolicy::default().with_account("aster", &AccountLabel::Default, tier);
    let risk = budget();
    let start_with_no_row = || {
        let (tx, _rx) = vike_execution::event_channel(8);
        let mut live = HashSet::new();
        let mut env = AdapterEnv::new(&backend, &table, &tx, &mut live);
        env.risk_profile = Some(&risk);
        env.policy = Some(&policy);
        make_engine_for_account(&mut env, "aster", "NOROWUSDT.P", &AccountLabel::Default, &[])
            .expect("a scripted bind starts")
            .0
    };

    let engine = start_with_no_row();
    assert_eq!(
        engine.commission_schedule,
        Some(vike_model::CommissionSchedule::Free),
        "no row: none"
    );
    assert!(logs_contain(missing));
    assert!(logs_contain(
        "the venue charges its own commission, and vike's estimate of it is none until the venue reports a rate"
    ));
    assert!(
        !logs_contain("its fills are charged no commission"),
        "a venue account's fills are charged by its venue"
    );

    let engine = start_with_no_row();
    assert_eq!(engine.commission_schedule, Some(reported), "the venue's own rate is the estimate");
    logs_assert(|lines: &[&str]| match lines.iter().filter(|l| l.contains(missing)).count() {
        1 => Ok(()),
        n => Err(format!("a reported rate drops nothing: one line for the first start, got {n}")),
    });
}

/// **The pre-connect budget refusal comes BEFORE the backend is asked to start**: an armed row
/// with no live risk budget is refused as a missing budget and the venue is never touched — the
/// position the refusal had in the old body, between the arming probe and the bridge's start.
#[test]
fn the_budget_refusal_is_before_the_start() {
    let table = bybit_table(Some(AccountTier::Demo), Some(AccountTier::Demo), ArmingBlock::None);
    let backend = VenueBackendScript::new(table.clone());
    let refused = start(&backend, &table, &demo_policy(), None);
    assert!(
        matches!(refused, Err(EngineError::MissingRiskBudget { ref venue, .. }) if venue == "bybit"),
        "expected the missing-budget refusal",
    );
    assert!(backend.calls().is_empty(), "the backend was never asked: {:?}", backend.calls());
}

/// A row the table does NOT arm is still sent to the backend — it is the backend that speaks for
/// the refusal in the venue's own words — but the budget is not demanded of it (an account that
/// does not run needs no budget), and the word it answers is the account's NOT RUNNING reason.
#[test]
fn a_row_that_is_not_armed_reaches_the_backend_without_a_budget() {
    let table = bybit_table(Some(AccountTier::Demo), None, ArmingBlock::NoCredentials);
    let backend = VenueBackendScript::new(table.clone())
        .script_start("bybit", Err(VenueBackendError::NotRunning(ArmingBlock::NoCredentials)));
    let stopped = stopped_of(start(&backend, &table, &demo_policy(), None));
    assert_eq!(
        (stopped.venue.as_str(), stopped.tier, stopped.block),
        ("bybit", Some(AccountTier::Demo), ArmingBlock::NoCredentials)
    );
    assert_eq!(backend.calls().len(), 1, "one start, and nothing else");
}

/// The tradehub's own tier must equal the table row's: a mismatch is the account NOT RUNNING with
/// the table's word, never silently armed, and the backend is not asked.
#[test]
fn a_table_that_disagrees_with_the_account_rows_does_not_run() {
    // The policy says `demo`; the (stale) table says the account is `live` and armed.
    let table = bybit_table(Some(AccountTier::Live), Some(AccountTier::Live), ArmingBlock::None);
    let backend = VenueBackendScript::new(table.clone());
    let stopped = stopped_of(start(&backend, &table, &demo_policy(), Some(&budget())));
    assert_eq!(stopped.block, ArmingBlock::None, "the table's own word is reported");
    assert!(backend.calls().is_empty(), "{:?}", backend.calls());
}

/// A venue the table carries no adapter for runs no `demo`/`live` account, and the backend is not
/// asked: `FeatureAbsent` for a venue it names without an adapter, `NoLiveArm` for an id it never
/// heard of.
#[test]
fn a_venue_without_an_adapter_never_reaches_the_backend() {
    let mut absent = bybit_table(Some(AccountTier::Demo), None, ArmingBlock::FeatureAbsent);
    absent = ArmingTable::new(
        BTreeMap::from([("bybit".to_string(), VenueAdapterDeclarationView::absent())]),
        absent.rows().to_vec(),
    );
    let backend = VenueBackendScript::new(absent.clone());
    let stopped = stopped_of(start(&backend, &absent, &demo_policy(), Some(&budget())));
    assert_eq!(stopped.block, ArmingBlock::FeatureAbsent);
    let unknown = ArmingTable::default();
    let stopped = stopped_of(start(&backend, &unknown, &demo_policy(), Some(&budget())));
    assert_eq!(stopped.block, ArmingBlock::NoLiveArm);
    assert!(backend.calls().is_empty(), "{:?}", backend.calls());
}

/// The preflight's stop reaches the START as the withhold: the fold overlays the stop on the row
/// (so the account is not armed and needs no budget) and tells the backend to take the venue's
/// credentials away, so the bridge reads none.
#[test]
fn the_preflight_stop_reaches_the_start_as_a_withhold() {
    let table = bybit_table(Some(AccountTier::Demo), Some(AccountTier::Demo), ArmingBlock::None);
    let backend = VenueBackendScript::new(table.clone())
        .script_start("bybit", Err(VenueBackendError::NotRunning(ArmingBlock::PreflightFailed)));
    let mut policy = demo_policy();
    policy.preflight_failed.insert("bybit".to_string());
    let stopped = stopped_of(start(&backend, &table, &policy, None));
    assert_eq!(stopped.block, ArmingBlock::PreflightFailed);
    assert!(
        matches!(
            backend.calls()[0],
            VenueBackendScriptCall::Start { withhold: Some(Withhold::PreflightFailed), .. }
        ),
        "{:?}",
        backend.calls()
    );
}

/// A backend that cannot answer stops the account — with its own word (`GatewayUnavailable`, the
/// gatewayhub did not answer), and never on a paper stand-in.
#[test]
fn an_unavailable_backend_stops_the_account() {
    let table = bybit_table(Some(AccountTier::Demo), Some(AccountTier::Demo), ArmingBlock::None);
    let backend = VenueBackendScript::new(table.clone());
    let stopped = stopped_of(start(&backend, &table, &demo_policy(), Some(&budget())));
    assert_eq!(stopped.block, ArmingBlock::GatewayUnavailable)
}

/// The scripted backend's table is what the assembly reads, whole: a `RuntimeConfig` over it
/// refuses a strategy mount on an account its table does not run — with no venue anywhere.
#[test]
fn the_assembly_reads_the_backends_table() {
    let table = bybit_table(Some(AccountTier::Demo), None, ArmingBlock::NoCredentials);
    let backend: Arc<dyn VenueBackend> = Arc::new(VenueBackendScript::new(table));
    let config = crate::RuntimeConfig {
        backend,
        properties_rec: None,
        seed_cash: 10_000.0,
        reconcile_enabled: false,
        core_config: vike_core::CoreConfig::default(),
        risk_profile: None,
        policy: demo_policy(),
    };
    match crate::assemble_runtime_with_preflight(
        config,
        &crate::preflight::PreflightReport::default(),
    ) {
        Err(crate::RuntimeError::NoAccountRuns { not_running }) => {
            assert!(
                not_running
                    .iter()
                    .any(|n| n.venue == "bybit" && n.block == ArmingBlock::NoCredentials),
                "{not_running:?}"
            );
        }
        Err(other) => panic!("expected the no-account refusal, got {other}"),
        Ok(node) => {
            node.forwarder_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            node.handle.shutdown_and_join();
            panic!("a table that runs nothing built a node");
        }
    }
}

/// A reconcile client whose venue reports the account's own commission rate, `Ok(rate)`.
struct ReportedRate(Option<vike_model::CommissionSchedule>);

impl vike_execution::recon::ReconcileClient for ReportedRate {
    empty_report_fetches!();
    fn fetch_commission_rates(&self) -> Result<Option<vike_model::CommissionSchedule>, String> {
        Ok(self.0)
    }
}

/// Assemble a node whose one bybit `demo` account binds with a venue reporting `reported`, carrying
/// an A-S maker mount on it through the armed assembly, and answer the params bag the maker was
/// built from and the one it was REBUILT from (`None`: it kept the strategy it was built with). The
/// node is shut down before it answers.
fn maker_rebuilt_under(
    reported: Option<vike_model::CommissionSchedule>,
) -> (vike_model::params::Params, Option<vike_model::params::Params>) {
    // The daemon's crypto maker on bybit's linear perpetual (decision 0290's user name; the bare `BTCUSDT` is the spot
    // pair, on its own lane), its floor armed from the static lane at mount, on an account whose row states it.
    const PERPETUAL: &str = "BTCUSDT.P";
    crate::test_kept_rows::hold();
    let table = bybit_table(Some(AccountTier::Demo), Some(AccountTier::Demo), ArmingBlock::None);
    let backend: Arc<dyn VenueBackend> = Arc::new(VenueBackendScript::new(table).script_start(
        "bybit",
        Ok(bind(AccountTier::Demo, Some(Box::new(ReportedRate(reported))))),
    ));
    let mut row = vike_secrets::account_row(1, "bybit", AccountTier::Demo, None, true);
    row.symbol = Some(PERPETUAL.to_string());
    let mut maker = vike_model::params::Params::new();
    maker.insert("preset", vike_market_making::SpreadMakerPreset::Crypto.word());
    maker.insert("tick_size", 0.1);
    maker.insert("qty", 0.001);
    let lane = crate::commission_round_trip_maker_for("bybit", PERPETUAL, None)
        .expect("bybit's lane is flat");
    maker.insert("commission_round_trip_rate", lane);
    let build = |p: &vike_model::params::Params| {
        SpreadMaker::from_params(p).expect("the crypto preset reads")
    };
    let core_config = vike_core::CoreConfig {
        strategy: Some(vike_core::Mount {
            order_client_id_code: None,
            account: None,
            venue: vike_model::Venue::Bybit,
            symbol: PERPETUAL.to_string(),
            interval: "1m".to_string(),
            strategy: Box::new(build(&maker)).into(),
            symbols: Vec::new(),
            underlying_symbol: None,
            controller_id: None,
        }),
        ..vike_core::CoreConfig::default()
    };
    let config = crate::RuntimeConfig {
        backend,
        properties_rec: None,
        seed_cash: 10_000.0,
        reconcile_enabled: false,
        core_config,
        risk_profile: Some(budget()),
        policy: AdapterPolicy::default().with_account_row(row),
    };
    let rebuilt = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&rebuilt);
    let held = maker.clone();
    let rearm: crate::CommissionRearm = Box::new(
        move |schedule: Option<vike_model::CommissionSchedule>| -> Option<
            Box<dyn for<'a> vike_model::Strategy<vike_core::LiveBroker<'a>> + Send>,
        > {
            let armed =
                vike_market_making::commission_floor_rearm(&held, schedule, "bybit", PERPETUAL)?;
            *seen.lock().expect("the record") = Some(armed.clone());
            Some(Box::new(build(&armed)))
        },
    );
    let node = crate::assemble_runtime_armed_with_preflight(
        config,
        &crate::preflight::PreflightReport::default(),
        crate::commission_rearm_mounts(vec![Some(rearm)]),
    )
    .unwrap_or_else(|e| panic!("the scripted demo account runs: {e}"));
    node.forwarder_stop.store(true, std::sync::atomic::Ordering::Relaxed);
    node.handle.shutdown_and_join();
    let rebuilt = rebuilt.lock().expect("the record").clone();
    (maker, rebuilt)
}

/// The round-trip commission rate a maker params bag holds.
fn floor_of(p: &vike_model::params::Params) -> Option<u64> {
    p.get("commission_round_trip_rate")
        .and_then(vike_model::params::ParamValue::as_f64)
        .map(f64::to_bits)
}

/// **The maker's break-even floor is its ACCOUNT's own resolved commission rate** (one commission rate per account).
/// bybit's static row is 2 / 5.5 bps, so the mount arms a 4 bps round trip (2 + 2); the account's
/// venue reports 3.6 / 10 at the start, and the mount the core is spawned with is rebuilt at 7.2
/// (3.6 + 3.6), after the engine read the rate and before the core is up.
#[test]
fn a_reported_commission_rate_arms_the_maker_floor_at_the_accounts_own_rate() {
    let reported =
        vike_model::CommissionSchedule::PercentMakerTaker { maker_bps: 3.6, taker_bps: 10.0 };
    let (maker, rebuilt) = maker_rebuilt_under(Some(reported));
    assert_eq!(
        floor_of(&maker),
        Some((2.0_f64 / 1e4 + 2.0_f64 / 1e4).to_bits()),
        "the static lane's floor the mount was built at"
    );
    let rebuilt = rebuilt.expect("the maker is rebuilt at the account's reported rate");
    assert_eq!(
        floor_of(&rebuilt),
        Some((3.6_f64 / 10_000.0 + 3.6_f64 / 10_000.0).to_bits()),
        "the reported 3.6 bps maker leg, twice, not the static 2"
    );
}

/// A venue that reports no rate leaves the account on the static lane: the maker is NOT rebuilt, so
/// the core runs the very strategy it was given (and a paper account, which reports nothing, too).
#[test]
fn a_venue_that_reports_no_rate_keeps_the_mount_it_was_built_with() {
    let (_, rebuilt) = maker_rebuilt_under(None);
    assert!(rebuilt.is_none(), "rebuilt at {rebuilt:?}");
}

/// **The mount turns the engine's symbol fail-closed from the POLICY's venue list** (decision 0174
/// item 7), through the real `assemble_engine`: listed, the engine denies a symbol it was never told
/// about; not listed (and by default), it is exactly the engine it always was. The list is the
/// root's to fill (`AdapterPolicy::fail_closed_symbol_venues`); this crate names no venue.
#[test]
fn the_engine_fails_closed_on_symbols_for_exactly_the_policys_listed_venues() {
    let table = bybit_table(Some(AccountTier::Demo), Some(AccountTier::Demo), ArmingBlock::None);
    let engine_under = |policy: AdapterPolicy| {
        let backend = VenueBackendScript::new(table.clone())
            .script_start("bybit", Ok(bind(AccountTier::Demo, None)));
        start(&backend, &table, &policy, Some(&budget())).expect("a scripted bind starts").0
    };
    let listed =
        AdapterPolicy { fail_closed_symbol_venues: vec!["bybit".to_string()], ..demo_policy() };
    assert!(engine_under(listed).gate.limits.deny_unadmitted_symbols, "listed: fails closed");
    assert!(
        !engine_under(demo_policy()).gate.limits.deny_unadmitted_symbols,
        "the default policy lists nobody: every engine stays as it was"
    );
    let other =
        AdapterPolicy { fail_closed_symbol_venues: vec!["binance".to_string()], ..demo_policy() };
    assert!(!engine_under(other).gate.limits.deny_unadmitted_symbols, "another venue's entry");
}

/// **The mark floor is not armed on a venue's DEFAULT engine, whatever the venue and the tier**, through the
/// real `assemble_engine`. The floor exists for the lane twin, whose mounted symbol the venue's quote route
/// never prices; binance's spot engine IS priced by that route, and a floor on it would hold an opening limit
/// order on a mainnet account through every price-lane outage. The armed engine is the derived twin
/// (`leverage_tests.rs`'s `the_mark_floor_is_armed_for_the_derived_lane_twin_and_no_other_engine`).
#[test]
fn the_mark_floor_is_not_armed_on_a_default_engine_of_any_venue_or_tier() {
    let engine_of = |venue: &'static str, tier: AccountTier| {
        let table = venue_table(venue, Some(tier), Some(tier), ArmingBlock::None);
        let backend =
            VenueBackendScript::new(table.clone()).script_start(venue, Ok(bind(tier, None)));
        let policy = AdapterPolicy::default().with_account(venue, &AccountLabel::Default, tier);
        start_on(venue, &backend, &table, &policy, Some(&budget()))
            .expect("a scripted bind starts")
            .0
    };
    for (venue, tier) in [
        ("binance", AccountTier::Demo),
        ("binance", AccountTier::Live),
        ("bybit", AccountTier::Demo),
    ] {
        assert!(!engine_of(venue, tier).gate.require_mark, "{venue} {tier:?}");
    }
}

/// What [`HearsTheLeg`] read on each closed bar: the bar's symbol and the leg's price.
type HeardBar = (Option<String>, f64);

/// Trades `ETHUSDT.P` beside its own `BTCUSDT.P` and records every closed bar it hears with the price its
/// broker reads for the leg.
struct HearsTheLeg(Arc<Mutex<Vec<HeardBar>>>);

impl vike_model::Strategy<vike_core::LiveBroker<'_>> for HearsTheLeg {
    fn symbols(&self) -> Vec<String> {
        vec!["ETHUSDT.P".to_string()]
    }

    fn on_bar(&mut self, broker: &mut vike_core::LiveBroker, bar: &vike_marketdata::Bar) {
        let eth = vike_model::OrderBroker::symbol(broker, "ETHUSDT.P").expect("the declared leg");
        let leg = vike_model::OrderBroker::price(broker, eth);
        self.0.lock().expect("the record").push((bar.symbol.map(String::from), leg));
    }
}

/// **A LIVE mount's declared leg is admitted into its account's engine** (one broker plan, step 12):
/// through the real assembly over a scripted `demo` bybit account, the leg's closed bar reaches the
/// strategy and prices the leg, so the mount's own bar of the same moment reads the leg's close and not
/// its own. Before, the engine traded its wired symbol alone (the leg got its grid and nothing else),
/// so `drive_strategy` dropped every bar of the leg and the leg's read fell back to the own price.
#[test]
fn a_live_mounts_declared_leg_is_admitted_heard_and_priced() {
    let table = bybit_table(Some(AccountTier::Demo), Some(AccountTier::Demo), ArmingBlock::None);
    let backend: Arc<dyn VenueBackend> = Arc::new(
        VenueBackendScript::new(table).script_start("bybit", Ok(bind(AccountTier::Demo, None))),
    );
    let heard = Arc::new(Mutex::new(Vec::new()));
    let core_config = vike_core::CoreConfig {
        strategy: Some(vike_core::Mount {
            order_client_id_code: None,
            account: None,
            venue: vike_model::Venue::Bybit,
            symbol: "BTCUSDT.P".to_string(),
            interval: "1m".to_string(),
            strategy: Box::new(HearsTheLeg(Arc::clone(&heard))).into(),
            symbols: vec![vike_core::MountLeg::same_venue("ETHUSDT.P")],
            underlying_symbol: None,
            controller_id: None,
        }),
        ..vike_core::CoreConfig::default()
    };
    let config = crate::RuntimeConfig {
        backend,
        properties_rec: None,
        seed_cash: 10_000.0,
        reconcile_enabled: false,
        core_config,
        risk_profile: Some(budget()),
        policy: demo_policy(),
    };
    let node = crate::assemble_runtime_with_preflight(
        config,
        &crate::preflight::PreflightReport::default(),
    )
    .unwrap_or_else(|e| panic!("the scripted demo account runs: {e}"));
    let bars = node.handle.bar_sender();
    let close = |symbol: &str, close: f64| {
        bars.close(vike_execution::BarUpdate {
            venue: vike_model::Venue::Bybit,
            symbol: symbol.into(),
            interval: vike_marketdata::test_support::bar_interval("1m"),
            bar: vike_marketdata::Bar::ohlcv(60_000, close, close, close, close, 1.0),
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        })
        .expect("the core is up");
    };
    close("ETHUSDT.P", 50.0);
    close("BTCUSDT.P", 100.0);
    let both = vike_log::poll::wait_until(std::time::Duration::from_secs(10), || {
        heard.lock().expect("the record").len() >= 2
    });
    node.forwarder_stop.store(true, std::sync::atomic::Ordering::Relaxed);
    node.handle.shutdown_and_join();
    let heard = heard.lock().expect("the record").clone();
    assert!(both, "the strategy heard {heard:?}, not both bars");
    // one moment (decision 0307): the mount's own bar steps first, then the leg's, whatever order they came in
    assert_eq!(
        heard,
        [(Some("BTCUSDT.P".to_string()), 50.0), (Some("ETHUSDT.P".to_string()), 50.0)],
        "the leg's bar reaches the strategy, and the leg reads its own close on the mount's bar"
    );
}

/// A `paper` account's engine admits a declared leg the same way, with a paper book of its own (one
/// single-symbol book would fill the leg on the engine symbol's bars), and an engine with no leg is the
/// engine it always was.
#[test]
fn a_paper_accounts_engine_admits_a_declared_leg() {
    let legs = ["ETHUSDT".to_string(), "BTCUSDT".to_string(), " ".to_string()];
    let (engine, _) = crate::paper_fallback::paper_engine(
        Venue::Bybit,
        "BTCUSDT",
        &AccountLabel::Default,
        &legs,
        None,
        None,
    );
    assert_eq!(
        engine.extra_symbols(),
        ["ETHUSDT"],
        "the leg, once; never the own symbol or a blank"
    );
    let (alone, _) = crate::paper_fallback::paper_engine(
        Venue::Bybit,
        "BTCUSDT",
        &AccountLabel::Default,
        &[],
        None,
        None,
    );
    assert!(alone.extra_symbols().is_empty(), "no leg: nothing admitted");
}
