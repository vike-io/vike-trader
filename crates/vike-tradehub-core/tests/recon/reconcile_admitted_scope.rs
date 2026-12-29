//! **The reconcile manager stamps each pass with the admitted symbols its client was told about, and the
//! core's restore step judges only what that client reads** (decisions 0173 and 0174).
//!
//! The pieces are proven where they live (`ReconcileClient::admitted_symbols` in `vike-execution`, the lease's
//! list in `vike-gatewayhub-client`, the restore scope in `vike-core`); this is the seam between them,
//! through a real spawned core and the real manager: an ownership file that remembers an order on an
//! ADMITTED symbol (`ETHUSDT`, not the engine's mounted `BTCUSDT`), a client that reads nothing at the
//! venue (so every restored order is absent from its reports), and the one thing that differs between
//! the two tests, what that client says it was told.
//!
//! * told: the venue's silence is judged; silence alone proves nothing, so the first verdict is
//!   UNPROVEN (the quiet passes that make it gone are counted in the core's own tests);
//! * not told: the silence says nothing about a symbol nobody fetched, the order is HELD.
//!
//! The order belongs to a mount that is not mounted (a `pending_owners` entry), which is judged by the
//! same scope and needs no strategy: an unproven verdict is a note, a held one is another.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use vike_core::{CoreConfig, CoreHandle, spawn_core};
use vike_execution::recon::{ReconcileClient, ReconcilePolicy};
use vike_execution::testing::{RecordingClient, dyn_engine};
use vike_execution::{Command, SymbolAdmission};
use vike_model::{FillReport, OrderStatusReport, PositionStatusReport, SymbolGrid};
use vike_tradehub_core::order_owners::{ORDER_OWNERS_FILE, OrderOwnerLog};
use vike_tradehub_core::{ReconcileConfig, ReconcileLeg, spawn_reconcile};

use vike_core::NoteCoreRestoreId;
use vike_errors::{ErrorCode, ErrorId};
use vike_execution::testing::{nested, param_items, param_text};

/// The number a twin's code carries for `id` (the FNV-1a 64 of its word).
fn id_of(id: NoteCoreRestoreId) -> ErrorId {
    ErrorId(vike_utility::fnv::fnv1a64(id.word().as_bytes()))
}

/// The `binance` pass notes the snapshot carries (the restore ids whose line began `RESTORE {venue}`), oldest first,
/// as their codes: what this file read off the `RESTORE binance` lines' words before.
fn binance_pass_notes(s: &vike_execution::CoreSnapshot) -> Vec<ErrorCode> {
    let pass: Vec<ErrorId> = NoteCoreRestoreId::ALL
        .into_iter()
        .filter(|id| id.template().starts_with("RESTORE {venue}"))
        .map(id_of)
        .collect();
    let Some(twins) = s.recent_notes.as_ref() else { return Vec::new() };
    twins
        .notes
        .iter()
        .filter_map(|n| match &n.line {
            vike_execution::RecentLine::Runtime { says } => Some(says.code()),
            _ => None,
        })
        .filter(|code| {
            pass.contains(&code.id) && param_text(code, "venue").as_deref() == Some("binance")
        })
        .collect()
}

/// Whether `code` is `id` and lists [`ORDER_CLIENT_ID`] among its orders (its nested sample's names).
fn names_the_order(code: &ErrorCode, id: NoteCoreRestoreId) -> bool {
    let names = nested(code, "orders").and_then(|sample| param_items(&sample, "names"));
    code.id == id_of(id) && names.is_some_and(|n| n.iter().any(|o| o == ORDER_CLIENT_ID))
}

/// One `UNPROVEN 1` note naming the order.
fn unproven_one(notes: &[ErrorCode]) -> bool {
    let one = |code: &ErrorCode| param_text(code, "count").as_deref() == Some("1");
    notes.iter().any(|code| names_the_order(code, NoteCoreRestoreId::Unproven) && one(code))
}

const NOW: i64 = 1_700_000_000_000;
const ORDER_CLIENT_ID: &str = "co-eth-1";

/// A client whose venue holds nothing, and that says it was told `admitted`.
struct Listed {
    admitted: Option<Vec<String>>,
}

impl ReconcileClient for Listed {
    fn fetch_order_status_reports(&self, _since: i64) -> Result<Vec<OrderStatusReport>, String> {
        Ok(Vec::new())
    }
    fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<FillReport>, String> {
        Ok(Vec::new())
    }
    fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
        Ok(Vec::new())
    }
    fn admitted_symbols(&self) -> Option<Vec<String>> {
        self.admitted.clone()
    }
}

/// A core over a state directory whose ownership file remembers one `q` order on `ETHUSDT`, with the
/// symbol admitted into the engine; the reconcile driver is running over [`Listed`].
fn run_one_pass(admitted: Option<Vec<String>>) -> (CoreHandle, tempfile::TempDir, Vec<ErrorCode>) {
    let dir = tempfile::Builder::new().prefix("vike-recon-admitted-scope-").tempdir().unwrap();
    let line = format!(
        "{{\"kind\":\"own\",\"order_client_id\":\"{ORDER_CLIENT_ID}\",\"mount_id\":\"ghost_mount\",\"ts\":{NOW},\
         \"venue\":\"binance\",\"symbol\":\"ETHUSDT\",\"tag\":\"q\"}}\n"
    );
    std::fs::write(dir.path().join(ORDER_OWNERS_FILE), line).unwrap();

    let t = Arc::new(AtomicI64::new(NOW));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: Box::new(move || t.load(Ordering::Relaxed)),
        order_owners: Some(Box::new(OrderOwnerLog::in_state_dir(dir.path()))),
        restore_venue_gate: |_| true,
        ..CoreConfig::default()
    };
    let handle = spawn_core(
        dyn_engine(
            Venue::Binance,
            "BTCUSDT",
            Box::new(RecordingClient::<OrderSessions>::default()),
        ),
        config,
    );
    handle.send_command(Command::AdmitSymbol(Box::new(SymbolAdmission {
        route_key: vike_execution::testing::account_key("binance"),
        symbol: "ETHUSDT".into(),
        grid: SymbolGrid { tick_size: Some(0.01), lot_size: Some(0.001), ..Default::default() },
        contract_value: None,
        initial_mark: None,
        initial_mark_ms: None,
        quote_currency: None,
        quote_rate: None,
        rate_as_of_ms: None,
        initial_margin_requirement: None,
        release: false,
        margin_mode: None,
    })));
    let driver = spawn_reconcile(
        &handle,
        vec![ReconcileLeg::sole_account_of(
            vike_model::Venue::Binance,
            Box::new(Listed { admitted }),
        )],
        ReconcileConfig {
            policy: ReconcilePolicy::default(),
            lookback_ms: 60_000,
            startup_delay: Duration::from_millis(0),
            ..ReconcileConfig::default()
        },
        None,
    );
    let cell = handle.snapshot_cell();
    let deadline = Instant::now() + Duration::from_secs(5);
    let notes = loop {
        let notes = binance_pass_notes(&cell.load_full());
        if !notes.is_empty() || Instant::now() > deadline {
            break notes;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    driver.shutdown();
    (handle, dir, notes)
}

/// A client that WAS told the symbol is judged: its silence about the order is a verdict, and since
/// silence alone proves nothing the first verdict is UNPROVEN (held, noted, the file keeps the entry)
/// until the quiet passes make it gone (`vike_execution::recon::RESTORE_QUIET_PASSES`, counted in the
/// core's own tests; this one watches the first pass).
#[test]
fn a_client_that_was_told_the_symbol_has_its_silence_judged_not_held_as_unread() {
    let (handle, dir, notes) = run_one_pass(Some(vec!["ETHUSDT".to_string()]));
    handle.shutdown_and_join();
    assert!(unproven_one(&notes), "{notes:?}");
    let held = id_of(NoteCoreRestoreId::HeldUnread);
    assert!(!notes.iter().any(|code| code.id == held), "judged, not unread: {notes:?}");
    let file = std::fs::read_to_string(dir.path().join(ORDER_OWNERS_FILE)).unwrap();
    assert!(!file.contains("forget"), "silence alone forgets nothing: {file}");
}

#[test]
fn a_client_that_was_not_told_the_symbol_has_its_orders_held_not_retired() {
    let (handle, dir, notes) = run_one_pass(Some(Vec::new()));
    handle.shutdown_and_join();
    let held = |code: &ErrorCode| names_the_order(code, NoteCoreRestoreId::HeldUnread);
    assert!(notes.iter().any(held), "{notes:?}");
    let applied = id_of(NoteCoreRestoreId::PassApplied);
    let gone_one =
        |code: &ErrorCode| code.id == applied && param_text(code, "gone").as_deref() == Some("1");
    assert!(!notes.iter().any(gone_one), "never retired: {notes:?}");
    let file = std::fs::read_to_string(dir.path().join(ORDER_OWNERS_FILE)).unwrap();
    assert!(!file.contains("forget"), "the entry survives: {file}");
}

/// A client that keeps no list (every venue but the three that admit symbols) is judged by the
/// engine's own symbols, exactly as before the claim existed.
#[test]
fn a_client_with_no_list_is_judged_by_the_engines_symbols_as_before() {
    let (handle, _dir, notes) = run_one_pass(None);
    handle.shutdown_and_join();
    assert!(unproven_one(&notes), "{notes:?}");
}
