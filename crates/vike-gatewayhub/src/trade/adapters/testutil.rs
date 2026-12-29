//! **The test rig of the venue half's fold tests**: a [`BridgeBackend`] over a planted registry and the
//! fold's arming table, built from the SAME inputs, so a test drives the real fold (`make_engine*`, which
//! lives in `vike-tradehub-core`, a DEV dependency of this crate) through a planted venue exactly as the
//! roster tests (`tests/trade_roster/`) drive it through the real registry. The env it hands out has no
//! policy: a test that states one sets `env.policy`, as it always did, and passes the same policy here.
//!
//! [`BridgeBackend`] is the in-crate half of the pair `tests/trade_roster/support/bridge_backend.rs`
//! completes: the same adapter from `TradeLaneBridge`'s verbs to the fold's port, here with the four verbs
//! the fold-driving unit tests reach (table, start, identity, not-running report). The preflight verbs
//! are the roster tests' (`mount_roster/startup.rs`, `startup_preflight_smoke.rs`), which use the full
//! file. They are two copies because the lib's own tests name the crate as `crate::` and the
//! integration binaries as `vike_gatewayhub::`: two crate instances, two sets of types.

use std::collections::HashMap;
use std::sync::mpsc::Sender;

use vike_config::ArmingAccount;
use vike_execution::EventSender;
use vike_execution::recon::ReconcileClient;
use vike_gatewayhub_client::proto as wire;
use vike_model::Venue;
use vike_model::accounts::account_keys::AccountRef;
use vike_tradehub_core::test_support::rig::Rig;
use vike_tradehub_core::{
    AdapterBind, AdapterPolicy, AdapterStartQuery, ArmingRow, ArmingTable, PreflightPlan,
    PreflightQuery, VenueAdapterIdentityRecord, VenueBackend, VenueBackendError,
};

use super::bridge_trade::TradeLaneBridge;
use super::registry::VenueAdapterRow;
use super::snapshot::TradeLaneSnapshot;
use crate::testkit::trade::named_pokes;
use crate::trade::lane::TradeLane;

/// The start the adapter unit suites send an `ig` lane: EURUSD, no recon, request id `rid` (the rest is
/// the trade rig's [`crate::testkit::trade_rig::start_args`]).
pub(crate) fn ig_start(rid: u64) -> wire::AdapterStart {
    wire::AdapterStart {
        rid,
        symbol: "EURUSD".into(),
        reconcile_enabled: false,
        route_key: vike_execution::testing::account_key("ig"),
        ..crate::testkit::trade_rig::start_args()
    }
}

/// The venue half's view of the fold's policy: the three fields it reads.
pub(crate) fn snapshot_of(policy: &AdapterPolicy) -> TradeLaneSnapshot {
    TradeLaneSnapshot {
        accounts: policy.accounts.clone(),
        venue_settings: policy.venue_settings.clone(),
        venue_settings_unread: None,
        preflight_failed: policy.preflight_failed.clone(),
        ..TradeLaneSnapshot::default()
    }
}

/// The account a fold query names, on the lane's key.
fn account_of(venue: &str, label: &vike_model::accounts::account_keys::AccountLabel) -> AccountRef {
    AccountRef { venue: Venue::from_word(venue).expect("a roster venue"), label: *label }
}

/// The fold's table from the wire's (the facts are `vike_model::VenueAdapterDeclarationView` on both
/// sides and cross as they are; the fold keys them by the venue's word).
fn table_of(table: &wire::ArmingTableWire) -> ArmingTable {
    let facts = table
        .properties
        .iter()
        .map(|(venue, facts)| (venue.word().to_string(), facts.clone()))
        .collect();
    let rows = table
        .rows
        .iter()
        .map(|r| ArmingRow {
            arming: ArmingAccount {
                venue: Some(r.venue)
                    .filter(|v| v.has_bridge())
                    .expect("a table row names a roster venue"),
                label: r.label,
                tier: r.tier,
                effective: r.effective,
                // An UNKNOWN word is "adapter failed", never armed.
                block: r.block_word.block(),
                account_ids: r.account_ids.clone(),
            },
            book: r.book.as_deref().and_then(|b| vike_model::BookId::new(r.venue.word(), b)),
        })
        .collect();
    ArmingTable::new(facts, rows)
}

/// A [`TradeLaneBridge`] answering the fold's port (see the module doc for what it leaves out).
pub(crate) struct BridgeBackend {
    lane: TradeLaneBridge,
}

impl BridgeBackend {
    pub(crate) fn new(
        registry: &'static [VenueAdapterRow],
        vars: HashMap<String, String>,
        policy: &AdapterPolicy,
    ) -> Self {
        BridgeBackend { lane: TradeLaneBridge::with_snapshot(registry, vars, snapshot_of(policy)) }
    }

    /// The port over a lane a test built itself (its facts and grid cells with it).
    pub(crate) fn over(lane: TradeLaneBridge) -> Self {
        BridgeBackend { lane }
    }
}

impl VenueBackend for BridgeBackend {
    fn arming_table(&self) -> Result<ArmingTable, VenueBackendError> {
        Ok(table_of(&self.lane.arming_table_quiet()))
    }

    fn preflight_plan(&self, _q: &PreflightQuery<'_>) -> Result<PreflightPlan, VenueBackendError> {
        unreachable!("the fold-driving unit tests never run the preflight")
    }

    fn server_time_ms(
        &self,
        _venue: &str,
        _tier: vike_model::AccountTier,
    ) -> Result<i64, vike_model::ServerTimeGap> {
        unreachable!("the fold-driving unit tests never run the preflight")
    }

    fn authed_read(&self, _venue: &str) -> Result<(), vike_model::CredentialGap> {
        unreachable!("the fold-driving unit tests never run the preflight")
    }

    fn net_reading(&self) -> vike_model::NetReading {
        unreachable!("the fold-driving unit tests never run the preflight")
    }

    fn report_not_running(&self, venue: &str, rows: &[ArmingAccount]) {
        self.lane.report_not_running(venue, rows);
    }

    fn start_adapter(
        &self,
        q: AdapterStartQuery<'_>,
        events: &EventSender,
        trigger: Option<Sender<String>>,
    ) -> Result<AdapterBind, VenueBackendError> {
        let account = account_of(q.venue, q.account);
        let start = wire::AdapterStart {
            rid: 0,
            symbol: q.symbol.to_string(),
            declared_legs: q.declared_legs.to_vec(),
            reconcile_enabled: q.reconcile_enabled,
            takes_trigger: trigger.is_some(),
            risk: q.risk_profile.map(|r| wire::AdapterRisk { max_leverage: r.leverage_max }),
            market_slippage: q.market_slippage,
            halt_admit: q.halt_admit,
            withhold: q.withhold,
            account_leverage: q.account_leverage,
            read_account_currency: false,
            route_key: q.route_key,
        };
        // The node's poke names the account; the bridge's is bare, so the rig names it as the lease would.
        let trigger = trigger.map(|named| named_pokes(named, q.route_key.word()));
        match self.lane.start_adapter(account, q.tier, &start, events.clone(), trigger) {
            Ok(started) => Ok(AdapterBind {
                client: started.client,
                reconcile: started.reconcile,
                bound_tier: started.bound_tier,
                grid: started.grid,
                contract_value: started.contract_value,
                margin_mode: started.margin_mode,
                leg_grids: started.leg_grids,
                leverage_cap: None,
                account_currency: None,
                native_time_release: false,
                broker_code_len: 0,
                mount_symbol: None,
            }),
            Err(refusal) => Err(VenueBackendError::NotRunning(refusal.block)),
        }
    }

    fn record_identity(
        &self,
        q: &VenueAdapterIdentityRecord<'_>,
        recon: Option<&dyn ReconcileClient>,
    ) -> Result<(), VenueBackendError> {
        self.lane
            .record_identity(account_of(q.venue, q.account), q.bound_tier, q.bound_tier, recon)
            .map_err(VenueBackendError::Unavailable)
    }
}

/// A rig (`vike_tradehub_core::test_support::rig`, see the module doc) over `registry`, the deployment
/// map and the policy a test states (`None` reads the default policy: no account table, so no account runs).
pub(crate) fn rig(
    registry: &'static [VenueAdapterRow],
    vars: &HashMap<String, String>,
    policy: Option<&AdapterPolicy>,
) -> Rig<BridgeBackend> {
    Rig::over(BridgeBackend::new(registry, vars.clone(), &policy.cloned().unwrap_or_default()))
}

/// The per-ACCOUNT rows of `venue` as the fold reads them: a table built from `registry`, the
/// deployment map and the policy, with the startup preflight's stop laid over it. The argument list
/// of the registry-taking `venue_account_arming` this replaced, so a test reads as it always did.
pub(crate) fn rows_of(
    registry: &'static [VenueAdapterRow],
    venue: &str,
    vars: &HashMap<String, String>,
    policy: Option<&AdapterPolicy>,
) -> Vec<ArmingAccount> {
    rig(registry, vars, policy).rows(venue, policy)
}

/// A planted declaration that addresses accounts and claims `resource` process-exclusively (the
/// exclusive-claim folds' planted bridges).
pub(crate) fn exclusive_declaration(
    resource: &'static str,
) -> vike_bridge_core::venue_adapter::VenueAdapterDeclaration {
    vike_bridge_core::venue_adapter::VenueAdapterDeclaration {
        addresses_accounts: true,
        process_exclusive: Some(vike_bridge_core::venue_adapter_fixture::planted_exclusive(
            resource,
        )),
        ..vike_bridge_core::venue_adapter_fixture::PLANTED_DECLARATION
    }
}

/// A plain IBKR stock's facts (cent ticks, whole shares, no magnifier) under `name`: the per-name lookup
/// suites' answer (`keyed_facts_ibkr_tests`, `keyed_facts_ibkr_rate_tests`; neither reads the conid).
#[cfg(feature = "ibkr")]
pub(crate) fn ibkr_stock(name: &str) -> vike_ibkr::instrument::any_symbol::IbkrPropertiesStock {
    vike_ibkr::instrument::any_symbol::IbkrPropertiesStock {
        symbol: name.into(),
        conid: 265_598,
        properties: vike_model::SymbolProperties {
            tick_size: 0.01,
            step_size: 1.0,
            min_qty: 1.0,
            ..vike_model::SymbolProperties::default()
        },
        price_magnifier: 1,
        tick_grid: vike_ibkr::instrument::any_symbol::TickGrid::default(),
    }
}

/// An `ExecutionClient` whose `submit` panics: a bridge bug, for the paths that end an adapter by one.
/// (The do-nothing client and the empty reconcile client are `vike_tradehub_core::test_support::doubles`.)
pub(crate) struct PanickingClient;
impl vike_execution::ExecutionClient for PanickingClient {
    type Sessions = vike_order_sessions::OrderSessions;

    fn submit(
        &mut self,
        _request: &vike_model::OrderRequest,
        _sessions: &std::sync::Arc<vike_order_sessions::OrderSessions>,
    ) -> Result<(), &'static str> {
        panic!("a bridge bug while submitting");
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &std::sync::Arc<vike_order_sessions::OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
}

/// The datahub's rows, as a test's datahub writes them ([`datahub`]).
pub(crate) type Kept = std::sync::Arc<std::sync::Mutex<Vec<vike_model::Instrument>>>;

/// A datahub that writes each grid handed to `cells` over the row it keeps (a grid-only difference, as its
/// `record_grid_change` does), then answers, until it has recorded `n` or a few seconds passed: how many it recorded.
pub(crate) fn datahub(
    cells: &std::sync::Arc<super::grid_cells::GridCells>,
    kept: &Kept,
    n: usize,
) -> std::thread::JoinHandle<usize> {
    use std::time::{Duration, Instant};
    let (cells, kept) = (std::sync::Arc::clone(cells), std::sync::Arc::clone(kept));
    let datahub = std::thread::Builder::new().name("test-datahub".into());
    let datahub = datahub.spawn(move || {
        let (mut recorded, until) = (0, Instant::now() + Duration::from_secs(10));
        while recorded < n && Instant::now() < until {
            for (_, change) in cells.unrecorded(0) {
                let mut rows = kept.lock().expect("rows");
                let held = rows
                    .iter_mut()
                    .find(|row| row.venue == change.venue && row.raw_symbol == change.symbol);
                if let Some(row) = held {
                    row.properties = change.properties;
                }
                drop(rows);
                let stamp = 1;
                cells.recorded(&wire::GridRecorded {
                    venue: change.venue,
                    symbol: change.symbol,
                    stamp,
                });
                recorded += 1;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        recorded
    });
    datahub.expect("spawn the test's datahub thread")
}
