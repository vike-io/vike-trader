//! The scripted TRADE lane: a `TradeLane` whose venue adapters are doubles a test drives.
//!
//! [`TradeLaneScript`] serves the venues it was built with. Every `start_adapter` hands back a
//! [`ScriptedAdapter`]'s exec client, which DOES nothing on its own: it records each call the session
//! makes of it ([`ExecutionCall`], in arrival order), runs an optional submit hook (the venue's acks and
//! fills a test plays through the `EventSender` the lane was given) and answers its reconcile fetches
//! from a script. The test keeps the [`ScriptedAdapter`] handle and plays any event from any thread
//! ([`ScriptedAdapter::emit`]), fires the reconcile trigger ([`ScriptedAdapter::fire_trigger`]) and reads
//! back what the daemon asked of the venue.
//!
//! # What it keeps true to the real thing
//!
//! * `venues()` is fixed at construction: a venue that is down is a refused start, never a missing
//!   advertisement (the lane contract in `crate::trade::lane`).
//! * The default tier of an account is `demo` and a default start is `Live` at the lease's tier with a
//!   reconcile client; every other answer is scripted per `(venue, account)`.
//! * Every lane call is recorded ([`TradeCall`]) before it is answered, a start included, so "the lane
//!   was never asked" is an empty slice.
//! * `begin_detach` and `detach` are recorded and idempotent, as the `ExecutionClient` contract says.
//! * Every door takes the daemon's keys, as a bridge's does: a key its table did not give is refused
//!   (`vike_execution::render_order_key`'s `ORDER_KEY_NOT_IN_TABLE`) and nothing is recorded; a key it did give is
//!   recorded rendered, so a test reads the order's text in each [`ExecutionCall`].
//!
//! The kit reads no store, environment or credential and links no bridge.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use vike_execution::EventSender;
use vike_gatewayhub_client::proto::{
    AdapterStart, ArmingTableWire, PreflightAnswer, PreflightLegWire, PreflightStep,
    SymbolPropertiesRefusal, SymbolPropertiesRefusalCode, SymbolPropertiesWire,
};
use vike_model::ArmingBlock;
use vike_model::OrderCancelIntent;
use vike_model::Venue;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::orders::client_id::OrderSessions;
use vike_model::{
    AccountTier, CommissionSchedule, FillReport, MarginMode, OrderClientId, OrderRequest,
    OrderStatusReport, PositionStatusReport, SymbolProperties,
};

use crate::trade::lane::{AdapterRefusal, VenueLinkReport, VenueLinkWatchSource};

mod lane_script;
mod scripted_adapter;

/// One call the lane saw, in the order it arrived.
#[derive(Debug, Clone, PartialEq)]
pub enum TradeCall {
    /// `account_tier(account)`.
    AccountTier {
        /// The account.
        account: AccountRef,
    },
    /// `arming_table()`.
    ArmingTable,
    /// `preflight(venues, step)`.
    Preflight {
        /// The venues asked.
        venues: Vec<Venue>,
        /// The question.
        step: PreflightStep,
    },
    /// `start_adapter` (recorded before it is answered).
    Start {
        /// The account.
        account: AccountRef,
        /// The tier asked.
        tier: AccountTier,
        /// The start request.
        start: AdapterStart,
        /// Whether the lane was handed a reconcile trigger.
        trigger: bool,
    },
    /// `record_identity`.
    RecordIdentity {
        /// The account.
        account: AccountRef,
        /// The tier asked.
        tier: AccountTier,
        /// The tier the start bound.
        bound_tier: AccountTier,
        /// Whether a reconcile client was passed.
        had_reconcile: bool,
    },
    /// `symbol_facts`.
    SymbolFacts {
        /// The account.
        account: AccountRef,
        /// The tier asked.
        tier: AccountTier,
        /// The symbol asked.
        symbol: String,
    },
    /// `symbol_facts_quoted` (asked by a node that converts a quote currency).
    SymbolFactsQuoted {
        /// The account.
        account: AccountRef,
        /// The tier asked.
        tier: AccountTier,
        /// The symbol asked.
        symbol: String,
    },
    /// `symbol_leverage` (asked with a committed admission).
    SymbolLeverage {
        /// The account.
        account: AccountRef,
        /// The tier asked.
        tier: AccountTier,
        /// The running adapter's own start.
        start: AdapterStart,
        /// The symbol asked.
        symbol: String,
    },
    /// `venue_read` (an operator's read of the account).
    VenueRead {
        /// The account.
        account: AccountRef,
        /// The tier asked.
        tier: AccountTier,
        /// Which read.
        kind: vike_model::VenueReadKind,
    },
}

/// One call the session made of a scripted exec client, in the order it arrived.
#[derive(Debug, Clone, PartialEq)]
pub enum ExecutionCall {
    /// `submit`.
    Submit(OrderRequest),
    /// `submit_batch`.
    SubmitBatch(Vec<OrderRequest>),
    /// `cancel`.
    Cancel {
        /// The order client id.
        order_client_id: OrderClientId,
        /// Why.
        intent: OrderCancelIntent,
    },
    /// `cancel_batch`.
    CancelBatch {
        /// The order client ids.
        order_client_ids: Vec<OrderClientId>,
        /// Why.
        intent: OrderCancelIntent,
    },
    /// `modify`.
    Modify {
        /// The whole resting order.
        order: OrderRequest,
        /// The requested quantity.
        new_qty: Option<f64>,
        /// The requested price.
        new_price: Option<f64>,
    },
    /// `confirm`.
    Confirm(OrderClientId),
    /// `adopt_restored`.
    AdoptRestored(Vec<vike_execution::RestoredOrder>),
    /// `begin_detach`.
    BeginDetach,
    /// `detach`.
    Detach,
}

/// What a scripted start answers.
#[derive(Debug, Clone)]
pub struct ScriptedStart {
    outcome: Result<LiveScript, AdapterRefusal>,
    delay: Duration,
}

#[derive(Debug, Clone)]
struct LiveScript {
    bound_tier: Option<AccountTier>,
    grid: Option<SymbolProperties>,
    contract_value: Option<vike_model::ContractValue>,
    margin_mode: Option<MarginMode>,
    leg_grids: Vec<(String, SymbolProperties)>,
    reconcile: bool,
}

type SubmitHook = Arc<dyn Fn(&OrderRequest, &EventSender) + Send + Sync>;

/// The reconcile answers a scripted adapter gives. Each is what the venue returns; `Err` is a failed
/// fetch.
#[derive(Clone)]
struct ReconcileScript {
    orders: Result<Vec<OrderStatusReport>, String>,
    fills: Result<Vec<FillReport>, String>,
    positions: Result<Vec<PositionStatusReport>, String>,
    balance: Result<Option<f64>, String>,
    commission_rates: Result<Option<CommissionSchedule>, String>,
    identity: Result<Option<String>, String>,
    delay: Duration,
    /// Whether the client keeps a list it can name (`ReconcileClient::admitted_symbols`): the real clients of
    /// bybit, binance, aster and every venue that reads what it is told do; `false` is a client with none.
    names_admitted: bool,
}

impl Default for ReconcileScript {
    fn default() -> Self {
        Self {
            orders: Ok(Vec::new()),
            fills: Ok(Vec::new()),
            positions: Ok(Vec::new()),
            balance: Ok(None),
            commission_rates: Ok(None),
            identity: Ok(None),
            delay: Duration::ZERO,
            names_admitted: false,
        }
    }
}

struct AdapterState {
    calls: Vec<ExecutionCall>,
    detached: bool,
    wire_ids: HashMap<OrderClientId, String>,
    submit_hook: Option<SubmitHook>,
    reconcile: ReconcileScript,
    /// The symbols the daemon told the reconcile client the engine admitted (`ReconcileClient::admit_symbol`).
    admitted: Vec<String>,
    /// The admitted symbols the client held at each `fetch_order_status_reports`, in order.
    admitted_at_fetch: Vec<Vec<String>>,
    /// How many times the reconcile client was told a lease ended (`ReconcileClient::lease_ended`).
    leases_ended: usize,
    /// That count at each `fetch_order_status_reports`, in order.
    leases_ended_at_fetch: Vec<usize>,
    events: Option<EventSender>,
    trigger: Option<Sender<()>>,
}

/// A handle on one started adapter: what the daemon asked of it, and the doors a test plays the venue
/// through. Cloning shares the adapter.
#[derive(Clone)]
pub struct ScriptedAdapter {
    state: Arc<Mutex<AdapterState>>,
}

impl std::fmt::Debug for ScriptedAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedAdapter").finish_non_exhaustive()
    }
}

/// The exec client the lane hands back: records, never touches a venue.
struct ScriptedExecution {
    adapter: ScriptedAdapter,
}

/// The reconcile client the lane hands back: answers from the script.
struct ScriptedReconcile {
    adapter: ScriptedAdapter,
}

/// The account a script names: `venue`'s, under `label` (`None` = the default account).
fn account_of(venue: &str, label: Option<&str>) -> AccountRef {
    AccountRef {
        venue: Venue::from_word(venue).expect("a script names a venue"),
        label: label.map_or(AccountLabel::Default, |l| {
            AccountLabel::parse(l).expect("a script names a legal label")
        }),
    }
}

/// The scripted lane's answer for a symbol no test scripted: a verdict naming it.
fn unscripted(symbol: &str) -> SymbolPropertiesRefusal {
    SymbolPropertiesRefusal {
        code: SymbolPropertiesRefusalCode::Verdict,
        reason: format!("scripted: no facts for {symbol}"),
        refusal_id: None,
    }
}

/// What answers a preflight question: the venues asked and the step, as the real lane gets them.
type PreflightResponder = Arc<dyn Fn(&[Venue], PreflightStep) -> PreflightAnswer + Send + Sync>;

struct State {
    tiers: HashMap<AccountRef, Result<AccountTier, ArmingBlock>>,
    /// `account` row id -> the account it names now (`with_row`, `rename_row`).
    rows: HashMap<i64, AccountRef>,
    /// The accounts that sign with a row's keys without being it (`with_heir`: a derived lane twin).
    heirs: Vec<(i64, AccountRef)>,
    arming: ArmingTableWire,
    legs: Vec<PreflightLegWire>,
    preflight: Option<PreflightResponder>,
    starts: HashMap<AccountRef, ScriptedStart>,
    resolvers: HashSet<String>,
    degraded: HashMap<String, String>,
    leverage_capabilities: HashMap<String, Result<f64, String>>,
    /// `(venue, symbol)` -> what the venue confirms of the account's figure for a symbol admitted on demand.
    symbol_leverages: HashMap<(String, String), Result<f64, String>>,
    identity: Result<(), String>,
    facts: HashMap<String, Result<SymbolPropertiesWire, SymbolPropertiesRefusal>>,
    /// What `symbol_facts_quoted` answers (a symbol with none scripted answers what `facts` does).
    quoted_facts: HashMap<String, Result<SymbolPropertiesWire, SymbolPropertiesRefusal>>,
    /// Venue -> the currency its account states (`account_currency`).
    account_currencies: HashMap<String, String>,
    /// Venues whose currency read is paid out of a budget (`currency_read_is_budgeted`).
    budgeted_currency_reads: HashSet<String>,
    /// Venues that hold a time-only release themselves (`native_time_release`).
    native_time_releases: HashSet<String>,
    /// How many times `account_currency` was asked (a counter, not a `TradeCall`: it is not an ordered call).
    account_currency_asks: usize,
    calls: Vec<TradeCall>,
    adapters: Vec<(AccountRef, ScriptedAdapter)>,
    watches: HashMap<String, Arc<dyn VenueLinkWatchSource>>,
    /// Venue -> the report `venue_link` hands every start of it.
    venue_links: HashMap<String, VenueLinkReport>,
    /// `(venue, kind)` -> what `venue_read` answers (an unscripted pair answers the trait default's `not offered`).
    venue_reads: HashMap<
        (String, vike_model::VenueReadKind),
        Result<vike_model::VenueRead, vike_utility::errors::CarriedRefusal>,
    >,
    /// How long `venue_read` blocks before it answers (a slow venue; default none).
    venue_read_delay: Duration,
    /// What `grid_cells` answers (`with_grid_cells`; default none: no grid detector).
    grid_cells: Option<Arc<crate::trade::adapters::grid_cells::GridCells>>,
}

struct Inner {
    venues: Vec<Venue>,
    /// The daemon's order table (`TradeLane::order_sessions`): the test table
    /// (`vike_model::test_support::table`), so a test's `key("x")` names what the daemon names.
    order_sessions: Arc<OrderSessions>,
    state: Mutex<State>,
}

/// A scripted `TradeLane`. See the module doc. Cloning shares the script and the record.
#[derive(Clone)]
pub struct TradeLaneScript {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for TradeLaneScript {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TradeLaneScript")
            .field("venues", &self.inner.venues)
            .finish_non_exhaustive()
    }
}

/// A hub for a suite with no socket, which plays every lease's connection itself (`Lease::handle`,
/// `Lease::next`): dropped, it ends the leases still attached (`AccountSessions::end_attached_leases`, what
/// `server::trade`'s guard does when a reader leaves) before the hub stops, so the stop waits for no goodbye.
/// A lease such a suite left attached cost each test the stop's whole 3 s bound.
pub struct SocketlessHub(pub Arc<crate::trade::session::AccountSessions>);

impl std::ops::Deref for SocketlessHub {
    type Target = Arc<crate::trade::session::AccountSessions>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for SocketlessHub {
    fn drop(&mut self) {
        self.0.end_attached_leases();
    }
}

/// The bridge's bare reconcile poke, named with the account it is for: what the tradehub's lease does across the
/// wire (`ReconcileNow` names no account; the lease that reads it adds its own), for a rig that runs the node's fold
/// over the in-process bridge lane. The forwarder ends when the bridge drops its sender or the manager is gone.
pub fn named_pokes(named: Sender<String>, route_key: String) -> Sender<()> {
    let (bare, pokes) = std::sync::mpsc::channel::<()>();
    std::thread::Builder::new()
        .name("gw-kit-pokes".into())
        .spawn(move || while pokes.recv().is_ok() && named.send(route_key.clone()).is_ok() {})
        .expect("spawn the poke forwarder");
    bare
}
