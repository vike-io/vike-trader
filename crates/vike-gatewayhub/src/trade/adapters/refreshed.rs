//! **`RefreshedTrade` — the production lane: a [`TradeLaneBridge`] whose settings are re-read at each
//! tradehub-driven step** (wave 2, W9c).
//!
//! In the tradehub the venue half read the `account` directory, the `venue_setting` rows, the deployment
//! map and the flags ONCE, at the tradehub's boot, and an operator applied a credential rotation, a tier
//! edit or a `venue_setting` change by restarting the tradehub. The venue half is the gatewayhub's now, and
//! the gatewayhub outlives every tradehub: read once at the daemon's start, those edits would take
//! effect only on a GATEWAYHUB restart, and a rotated key would be ignored in silence (the daemon would go
//! on signing with the old set). So this lane takes a [`TradeLaneSource`], a closure that reads all of it
//! afresh, and builds the next [`TradeLaneBridge`] generation from it at the four verbs a tradehub restart
//! drives: the arming table it opens with, the preflight's plan, the tier check of a `TradeOpen` and the
//! `AdapterStart`. A tradehub restart therefore picks up every edit, exactly as before; a running adapter
//! is untouched (its client already holds the credentials it started with).
//!
//! * One VERB is one generation: a call reads a single consistent snapshot, never a mix. A PREFLIGHT is
//!   not one verb: it is a `Plan` question and then one `Clock`/`Credential`/`Network` question per read,
//!   each its own connection, and the later ones run on the CURRENT generation, which any other verb
//!   (an `ArmingQuery`, another `TradeOpen`'s tier check, an `AdapterStart`) may have replaced since the
//!   plan (review 15, finding 2). A serial tradehub never meets that. When it happens, the credential
//!   probes are rebuilt from the newer snapshot (`TradeLaneBridge::credential_leg_of`), so a question never
//!   fails with "no probe was planned" for a venue that has one, and a venue that LEFT the newer snapshot
//!   (its key withdrawn, its account deactivated since the plan) answers `Rejected`, which the tradehub
//!   reads as a refusal of that venue. The mix is between two reads of the same store, never between a
//!   probe and a stranger's credentials.
//! * What must outlive a generation (the books venues confirmed at a start and not yet recorded, the
//!   once-per-process not-running report) is shared by [`TradeLaneBridge::successor`].
//! * `record_identity`, `venues` and `resolves_by_order_client_id` read the CURRENT generation (the one the start
//!   that precedes them refreshed): they are bookkeeping on a start already made.
//! * A source that cannot read something FAILS CLOSED where the BEFORE tree refused to boot: the flags
//!   fall to the guarded defaults, an unreadable `venue_setting` table refuses the start, an unreadable
//!   `account` table runs no account, and the credential store logs and reads empty (the live gate): see
//!   the source in `crate::gatewayhub_cli`.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};

use vike_execution::EventSender;
use vike_execution::recon::ReconcileClient;
use vike_gatewayhub_client::proto::{
    AdapterStart, ArmingTableWire, PreflightAnswer, PreflightStep, SymbolPropertiesRefusal,
    SymbolPropertiesWire,
};
use vike_model::AccountTier;
use vike_model::ArmingBlock;
use vike_model::Venue;
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};

use super::bridge_trade::TradeLaneBridge;
use super::registry::VenueAdapterRow;
use super::snapshot::TradeLaneSnapshot;
use crate::trade::lane::{AdapterRefusal, StartedAdapter, TradeLane};

/// What a refresh reads: the deployment map and the `account` / `venue_setting` / flags snapshot, as one value.
pub type TradeLaneSource =
    Box<dyn Fn() -> (HashMap<String, String>, TradeLaneSnapshot) + Send + Sync>;

/// See the module doc.
pub struct RefreshedTrade {
    source: TradeLaneSource,
    current: Mutex<Arc<TradeLaneBridge>>,
}

impl RefreshedTrade {
    /// A lane over `registry` whose first generation is `source`'s first read.
    #[must_use]
    pub fn new(registry: &'static [VenueAdapterRow], source: TradeLaneSource) -> Self {
        let (vars, snapshot) = source();
        let first = Arc::new(TradeLaneBridge::with_snapshot(registry, vars, snapshot));
        RefreshedTrade { source, current: Mutex::new(first) }
    }

    /// This lane answering the reconcile health gate from `health` (carried by every generation).
    #[must_use]
    pub fn with_health(self, health: Arc<dyn crate::health::VenueHealth>) -> Self {
        let first = self.current.into_inner().unwrap_or_else(PoisonError::into_inner);
        let first = Arc::try_unwrap(first)
            .unwrap_or_else(|_| unreachable!("the lane was just built: nobody else holds it"))
            .with_health(health);
        RefreshedTrade { source: self.source, current: Mutex::new(Arc::new(first)) }
    }

    /// This lane holding the FX venues to the FX week on `clock` ([`TradeLaneBridge::with_fx_clock`]; carried by every
    /// generation).
    #[must_use]
    pub fn with_fx_clock(self, clock: Arc<dyn vike_model::Clock + Send + Sync>) -> Self {
        let first = self.current.into_inner().unwrap_or_else(PoisonError::into_inner);
        let first = Arc::try_unwrap(first)
            .unwrap_or_else(|_| unreachable!("the lane was just built: nobody else holds it"))
            .with_fx_clock(clock);
        RefreshedTrade { source: self.source, current: Mutex::new(Arc::new(first)) }
    }

    /// This lane with a FRESH read of the account rows behind the supervised link's predicate
    /// ([`TradeLaneBridge::with_account_rows`]; carried by every generation).
    #[must_use]
    pub fn with_account_rows(self, rows: super::bridge_trade::AccountDirectorySource) -> Self {
        let first = self.current.into_inner().unwrap_or_else(PoisonError::into_inner);
        let first = Arc::try_unwrap(first)
            .unwrap_or_else(|_| unreachable!("the lane was just built: nobody else holds it"))
            .with_account_rows(rows);
        RefreshedTrade { source: self.source, current: Mutex::new(Arc::new(first)) }
    }

    /// This lane answering `TradeLane::symbol_facts` from `facts` and lending its grids from `cells`, the daemon's one
    /// table the tick pumps borrow too ([`TradeLaneBridge::with_grid_cells`]; both carried by every generation).
    #[must_use]
    pub fn with_symbol_facts(
        self,
        facts: Arc<super::symbol_facts::SymbolPropertiesCache>,
        cells: Arc<super::grid_cells::GridCells>,
    ) -> Self {
        let first = self.current.into_inner().unwrap_or_else(PoisonError::into_inner);
        let first = Arc::try_unwrap(first)
            .unwrap_or_else(|_| unreachable!("the lane was just built: nobody else holds it"))
            .with_grid_cells(cells)
            .with_symbol_facts(facts);
        RefreshedTrade { source: self.source, current: Mutex::new(Arc::new(first)) }
    }

    /// This lane watching hyperliquid accounts' API-wallet approval ([`TradeLaneBridge::with_agent_watch`]; carried
    /// by every generation).
    #[must_use]
    pub fn with_agent_watch(self, watch: Arc<super::agent_watch::AgentWatch>) -> Self {
        let first = self.current.into_inner().unwrap_or_else(PoisonError::into_inner);
        let first = Arc::try_unwrap(first)
            .unwrap_or_else(|_| unreachable!("the lane was just built: nobody else holds it"))
            .with_agent_watch(watch);
        RefreshedTrade { source: self.source, current: Mutex::new(Arc::new(first)) }
    }

    /// The generation the last refresh built.
    fn current(&self) -> Arc<TradeLaneBridge> {
        Arc::clone(&self.current.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Read the source again and make its answer the current generation.
    fn refreshed(&self) -> Arc<TradeLaneBridge> {
        let (vars, snapshot) = (self.source)();
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        let next = Arc::new(current.successor(vars, snapshot));
        *current = Arc::clone(&next);
        next
    }
}

impl TradeLane for RefreshedTrade {
    fn venues(&self) -> Vec<Venue> {
        self.current().venues()
    }

    fn account_tier(&self, account: AccountRef) -> Result<AccountTier, ArmingBlock> {
        self.refreshed().account_tier(account)
    }

    /// Asked at a SUCCESSFUL start, so the current generation is the one that start refreshed.
    fn row_of(&self, account: AccountRef, tier: AccountTier) -> Option<i64> {
        self.current().row_of(account, tier)
    }

    /// The tier check of a `TradeOpen` (or a supervised link's verdict) whose label names no row any more: a fresh
    /// read, as `account_tier`'s.
    fn row_label(&self, venue: Venue, row: i64) -> Option<AccountLabel> {
        self.refreshed().row_label(venue, row)
    }

    /// A credential change's question: a fresh read, as `row_label`'s.
    fn signs_with_row(&self, account: AccountRef, row: i64) -> bool {
        self.refreshed().signs_with_row(account, row)
    }

    fn arming_table(&self) -> ArmingTableWire {
        self.refreshed().arming_table()
    }

    fn preflight(&self, venues: &[Venue], step: PreflightStep) -> PreflightAnswer {
        // Only the steps that BEGIN a preflight read the source: the plan (and a batch) builds the credential
        // probes the later per-venue steps answer from. A clock, credential or network step runs on the
        // CURRENT generation, which is the plan's only while no other verb refreshed in between (a
        // serial tradehub: always); see the module doc for what a concurrent refresh does to it.
        match step {
            PreflightStep::Plan | PreflightStep::Batch => self.refreshed().preflight(venues, step),
            PreflightStep::Clock | PreflightStep::Credential | PreflightStep::Network => {
                self.current().preflight(venues, step)
            }
        }
    }

    fn start_adapter(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
        events: EventSender,
        trigger: Option<Sender<()>>,
    ) -> Result<StartedAdapter, AdapterRefusal> {
        self.refreshed().start_adapter(account, tier, start, events, trigger)
    }

    fn record_identity(
        &self,
        account: AccountRef,
        tier: AccountTier,
        bound_tier: AccountTier,
        recon: Option<&dyn ReconcileClient>,
    ) -> Result<(), String> {
        self.current().record_identity(account, tier, bound_tier, recon)
    }

    fn resolves_by_order_client_id(&self, venue: Venue) -> bool {
        self.current().resolves_by_order_client_id(venue)
    }

    fn reconcile_degraded(&self, venue: Venue) -> Option<String> {
        self.current().reconcile_degraded(venue)
    }

    /// Bookkeeping on the adapter just torn down: the current generation (its record is shared by all).
    fn credentials_changed(&self, account: AccountRef, tier: AccountTier) {
        self.current().credentials_changed(account, tier);
    }

    /// The table every generation shares (`TradeLaneBridge::successor` carries it).
    fn order_sessions(&self) -> Arc<vike_model::orders::client_id::OrderSessions> {
        self.current().order_sessions()
    }

    /// The table every generation shares (`TradeLaneBridge::successor` carries it).
    fn grid_cells(&self) -> Option<Arc<super::grid_cells::GridCells>> {
        self.current().grid_cells()
    }

    /// Public data, no credential: the current generation answers (its listing cache is shared by all).
    fn symbol_facts(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        self.current().symbol_facts(account, tier, symbol)
    }

    /// The same, for a node that converts a quote currency: the current generation answers, and so reads the
    /// credentials its snapshot holds for the rate.
    fn symbol_facts_quoted(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        self.current().symbol_facts_quoted(account, tier, symbol)
    }

    /// Asked at a SUCCESSFUL start (and again at a later start of a running adapter whose first ask came back
    /// empty), so the current generation is the one that start refreshed.
    fn account_currency(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<String> {
        self.current().account_currency(account, tier, start)
    }

    fn currency_read_is_budgeted(&self, account: AccountRef, tier: AccountTier) -> bool {
        self.current().currency_read_is_budgeted(account, tier)
    }

    /// The same, with how the lane knows it (`TradeLane::account_currency_stated`): FXCM's is the venue's
    /// word or the ruling's assumed USD, flagged.
    fn account_currency_stated(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<vike_model::AccountCurrency> {
        self.current().account_currency_stated(account, tier, start)
    }

    /// Asked at every non-restored start, so the current generation is the one that start refreshed.
    fn native_time_release(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> bool {
        self.current().native_time_release(account, tier, start)
    }

    /// Asked at the adapter's start, so the current generation holds the deployment rows that start read.
    fn broker_code_len(&self, account: AccountRef, tier: AccountTier, start: &AdapterStart) -> u8 {
        self.current().broker_code_len(account, tier, start)
    }

    /// Asked on every balance fetch: the "said once" memory it reads is process-wide, so any generation answers.
    fn balance_withheld(&self, account: AccountRef, tier: AccountTier) -> Option<String> {
        self.current().balance_withheld(account, tier)
    }

    /// Asked once per SUCCESSFUL start, so the current generation is the one that start refreshed.
    fn leverage_cap(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<Result<f64, String>> {
        self.current().leverage_cap(account, tier, start)
    }

    /// Asked with a committed admission, long after the start: the current generation answers (it reads
    /// the account rows and the credentials its snapshot holds, which the last refresh made current).
    fn symbol_leverage(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
        symbol: &str,
    ) -> Option<Result<f64, String>> {
        self.current().symbol_leverage(account, tier, start, symbol)
    }

    /// An operator's read, long after any start: the current generation answers (it holds the credentials
    /// its last refresh made current, so a key rotated since is the one that reads).
    fn venue_read(
        &self,
        account: AccountRef,
        tier: AccountTier,
        kind: vike_model::VenueReadKind,
    ) -> Result<vike_model::VenueRead, vike_utility::errors::CarriedRefusal> {
        self.current().venue_read(account, tier, kind)
    }

    /// Called once per SUCCESSFUL start, so the current generation is the one that start refreshed.
    fn link_watch(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<Arc<dyn crate::trade::lane::VenueLinkWatchSource>> {
        self.current().link_watch(account, tier, start)
    }

    /// Called once per SUCCESSFUL start, like [`Self::link_watch`].
    fn venue_link(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<crate::trade::lane::VenueLinkReport> {
        self.current().venue_link(account, tier, start)
    }
}

#[cfg(test)]
impl RefreshedTrade {
    /// The deployment map of the current generation (the tests' window onto what a start would read).
    #[cfg(feature = "data")]
    pub(crate) fn current_vars(&self) -> HashMap<String, String> {
        self.current().vars_for_test()
    }

    /// How many venue-confirmed books wait for `record_identity`.
    pub(crate) fn current_confirmed_books(&self) -> usize {
        self.current().confirmed_books_for_test()
    }

    /// How many accounts have a recorded start key set.
    pub(crate) fn current_started_keys(&self) -> usize {
        self.current().started_keys_for_test()
    }

    /// The venue settings of the current generation.
    #[cfg(feature = "data")]
    pub(crate) fn current_venue_settings(
        &self,
    ) -> std::collections::BTreeMap<String, vike_secrets::venue_setting::VenueSettings> {
        self.current().venue_settings_for_test()
    }

    /// The flags of the current generation.
    #[cfg(feature = "data")]
    pub(crate) fn current_flags(&self) -> vike_config::Flags {
        self.current().flags_for_test()
    }
}

#[cfg(test)]
mod delegation_tests {
    /// The method names declared in the body of `block` (a trait or impl) that starts at `header`: the
    /// lines `    fn name(` at one indent, which is how both files spell them.
    fn methods(source: &str, header: &str) -> Vec<String> {
        let body = source.split(header).nth(1).expect("the block exists");
        let body = body.split("\n}\n").next().expect("the block ends");
        body.lines()
            .filter_map(|line| line.strip_prefix("    fn "))
            .filter_map(|rest| rest.split(['(', '<']).next())
            .map(str::to_string)
            .collect()
    }

    /// **`RefreshedTrade` delegates EVERY `TradeLane` verb.** A verb with a DEFAULT body (`link_watch`,
    /// `reconcile_degraded`) compiles without being delegated and then silently answers the default for the
    /// production lane: the review of W9b's wrapper trap. Adding a verb to the trait without delegating it
    /// here fails this test.
    #[test]
    fn the_wrapper_delegates_every_verb_of_the_trait() {
        let trait_methods =
            methods(include_str!("../lane.rs"), "pub trait TradeLane: Send + Sync {");
        let wrapper_methods =
            methods(include_str!("refreshed.rs"), "impl TradeLane for RefreshedTrade {");
        assert!(trait_methods.len() >= 9, "the scan found the trait's verbs: {trait_methods:?}");
        for verb in &trait_methods {
            assert!(
                wrapper_methods.contains(verb),
                "`RefreshedTrade` does not delegate `TradeLane::{verb}`: the production lane would \
                 answer the trait's default (if it has one) instead of `TradeLaneBridge`'s"
            );
        }
    }
}

#[path = "refreshed_tests.rs"]
#[cfg(test)]
mod refreshed_tests;
