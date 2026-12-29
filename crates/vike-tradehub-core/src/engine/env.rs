//! What every start in one process shares ([`AdapterEnv`]) and what a start returns ([`EngineAndReconcile`]).

use std::collections::HashSet;

#[cfg(doc)]
use super::{make_engine, make_engine_for_account};
use crate::{AdapterPolicy, ArmingTable, VenueBackend};

/// [`make_engine`]'s return: the engine and, when a live bridge built one, its reconcile client.
/// Named for clippy's `type_complexity`.
pub type EngineAndReconcile = (
    vike_execution::Engine<
        Box<
            dyn vike_execution::ExecutionClient<Sessions = vike_order_sessions::OrderSessions>
                + Send,
        >,
    >,
    Option<Box<dyn vike_execution::recon::ReconcileClient>>,
);

/// What every start in one process shares. A start's own facts (venue, symbol, account, legs) are
/// the `make_engine*` arguments.
///
/// Built with [`AdapterEnv::new`]; set the public fields a caller needs. It holds a `&mut` to the live
/// set and has no `Drop` impl, so a caller reads that set again once it stops using the env.
pub struct AdapterEnv<'a> {
    /// The venue backend every start's venue half goes through ([`VenueBackend`]):
    /// the gatewayhub's `TradeLaneBridge` over the trade wire in production (a remote backend, W11).
    pub backend: &'a dyn VenueBackend,
    /// The arming snapshot of this assembly ([`VenueBackend::arming_table`]): what each account's
    /// row says and the static facts of each venue. Fetched ONCE and read by every start, so the
    /// projection `vike-backend venues` prints and the selection the start acts on are one value.
    pub table: &'a ArmingTable,
    /// The unscoped exec-event lane; [`make_engine_for_account`] scopes it per account.
    pub live_events: &'a vike_execution::EventSender,
    /// The route keys of every start that armed LIVE, written by the start.
    pub live_venues: &'a mut HashSet<vike_model::accounts::account_keys::AccountRef>,
    /// The reconcile gate's verdict. NOT inferred from `reconcile_trigger.is_some()`: only a venue that takes the
    /// recon trigger gets one, and every other venue still reconciles on the interval.
    pub reconcile_enabled: bool,
    /// The recon-trigger sender, CLONED into each start that takes it; a poke is the route key of the account to reconcile.
    pub reconcile_trigger: Option<std::sync::mpsc::Sender<String>>,
    /// The symbol-properties recorder, CLONED into each start.
    pub properties_rec: Option<std::sync::Arc<vike_data::PropertiesRecorder>>,
    /// The operator's `[risk]` budget, merged onto each venue's limits.
    pub risk_profile: Option<&'a vike_model::ProfileRisk>,
    /// The settings this start applies. `None` reads PAPER.
    pub policy: Option<&'a AdapterPolicy>,
    /// The block the account being started was LAST reported NOT RUNNING with, set by a caller that asks ONE
    /// account again (`crate::HotAccounts::start_account`, the watcher's backoff): the same block again is a
    /// retry's and is said at `debug`, so one unreachable venue is one `ARMING:` error and not one per retry.
    /// `None` (the boot's fan-out, a first start) says it at its level.
    pub already_said: Option<vike_model::ArmingBlock>,
}

impl<'a> AdapterEnv<'a> {
    /// The four fields no start can do without; the rest start OFF (`reconcile_enabled: false`, the
    /// others `None`).
    pub fn new(
        backend: &'a dyn VenueBackend,
        table: &'a ArmingTable,
        live_events: &'a vike_execution::EventSender,
        live_venues: &'a mut HashSet<vike_model::accounts::account_keys::AccountRef>,
    ) -> Self {
        AdapterEnv {
            backend,
            table,
            live_events,
            live_venues,
            reconcile_enabled: false,
            reconcile_trigger: None,
            properties_rec: None,
            risk_profile: None,
            policy: None,
            already_said: None,
        }
    }
}
