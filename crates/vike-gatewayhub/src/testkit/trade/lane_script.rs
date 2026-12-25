//! `TradeLaneScript`'s scripting verbs and its `TradeLane` answers.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use vike_execution::EventSender;
use vike_execution::recon::ReconcileClient;
use vike_gatewayhub_client::proto::{
    AdapterStart, ArmingTableWire, PreflightAnswer, PreflightLegWire, PreflightStep,
    SymbolPropertiesRefusal, SymbolPropertiesWire,
};
use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
use vike_model::orders::client_id::OrderSessions;
use vike_model::{AccountTier, ArmingBlock, Venue};
use vike_utility::mutex::lock;

use super::{
    Inner, ScriptedAdapter, ScriptedExecution, ScriptedReconcile, ScriptedStart, State, TradeCall,
    TradeLaneScript, account_of, unscripted,
};
use crate::trade::lane::{
    AdapterRefusal, StartedAdapter, TradeLane, VenueLinkReport, VenueLinkWatchSource,
};

impl TradeLaneScript {
    /// A lane serving `venues`, each named by its word.
    pub fn new(venues: &[&str]) -> Self {
        Self {
            inner: Arc::new(Inner {
                venues: venues
                    .iter()
                    .map(|v| Venue::from_word(v).expect("a test lane serves venues by their words"))
                    .collect(),
                order_sessions: vike_model::test_support::table(),
                state: Mutex::new(State {
                    tiers: HashMap::new(),
                    rows: HashMap::new(),
                    heirs: Vec::new(),
                    arming: ArmingTableWire::default(),
                    legs: Vec::new(),
                    preflight: None,
                    starts: HashMap::new(),
                    resolvers: HashSet::new(),
                    degraded: HashMap::new(),
                    leverage_capabilities: HashMap::new(),
                    symbol_leverages: HashMap::new(),
                    identity: Ok(()),
                    facts: HashMap::new(),
                    quoted_facts: HashMap::new(),
                    account_currencies: HashMap::new(),
                    budgeted_currency_reads: HashSet::new(),
                    native_time_releases: HashSet::new(),
                    account_currency_asks: 0,
                    calls: Vec::new(),
                    adapters: Vec::new(),
                    watches: HashMap::new(),
                    venue_links: HashMap::new(),
                    venue_reads: HashMap::new(),
                    venue_read_delay: Duration::ZERO,
                    grid_cells: None,
                }),
            }),
        }
    }

    /// This lane's grid detector table (`TradeLane::grid_cells`, decision 0337): the sessions feed it and the
    /// dispatch asks it.
    #[must_use]
    pub fn with_grid_cells(
        self,
        cells: Arc<crate::trade::adapters::grid_cells::GridCells>,
    ) -> Self {
        lock(&self.inner.state).grid_cells = Some(cells);
        self
    }

    /// What `account_tier` answers for this account (default: `Ok(demo)`).
    #[must_use]
    pub fn with_tier(
        self,
        venue: &str,
        account: Option<&str>,
        tier: Result<AccountTier, ArmingBlock>,
    ) -> Self {
        lock(&self.inner.state).tiers.insert(account_of(venue, account), tier);
        self
    }

    /// Change what `account_tier` answers for this account from now on (the store broke, or was fixed,
    /// while the daemon ran).
    pub fn set_tier(
        &self,
        venue: &str,
        account: Option<&str>,
        tier: Result<AccountTier, ArmingBlock>,
    ) {
        lock(&self.inner.state).tiers.insert(account_of(venue, account), tier);
    }

    /// Account row `id` names this account (`row_of`, `row_tier`; a lane with no row scripted knows none).
    #[must_use]
    pub fn with_row(self, id: i64, venue: &str, account: Option<&str>) -> Self {
        lock(&self.inner.state).rows.insert(id, account_of(venue, account));
        self
    }

    /// `account` of `venue` signs with row `id`'s keys without being the row (`signs_with_row`): a derived lane twin.
    #[must_use]
    pub fn with_heir(self, id: i64, venue: &str, account: Option<&str>) -> Self {
        lock(&self.inner.state).heirs.push((id, account_of(venue, account)));
        self
    }

    /// The operator RENAMES row `id` to `account`: the row (and its tier) answers under the new label from now
    /// on, and the label it gave up names no row (`account_tier` answers `NoAccountRow` for it).
    pub fn rename_row(&self, id: i64, account: Option<&str>) {
        let mut s = lock(&self.inner.state);
        let Some(old) = s.rows.get(&id).copied() else { return };
        let new = account_of(old.venue.word(), account);
        let tier = s.tiers.remove(&old).unwrap_or(Ok(AccountTier::Demo));
        s.tiers.insert(new, tier);
        s.tiers.insert(old, Err(ArmingBlock::NoAccountRow));
        s.rows.insert(id, new);
    }

    /// What `arming_table` answers.
    #[must_use]
    pub fn with_arming(self, table: ArmingTableWire) -> Self {
        lock(&self.inner.state).arming = table;
        self
    }

    /// What `preflight` answers (whatever venues are asked).
    #[must_use]
    pub fn with_legs(self, legs: Vec<PreflightLegWire>) -> Self {
        lock(&self.inner.state).legs = legs;
        self
    }

    /// What `preflight` answers, per question: `answer(venues, step)` runs on the server's connection
    /// thread for every `PreflightQuery`. The scripted lane's way to play a clock that moves between reads,
    /// as the real one's does. Beats [`TradeLaneScript::with_legs`].
    #[must_use]
    pub fn with_preflight(
        self,
        answer: impl Fn(&[Venue], PreflightStep) -> PreflightAnswer + Send + Sync + 'static,
    ) -> Self {
        lock(&self.inner.state).preflight = Some(Arc::new(answer));
        self
    }

    /// What `start_adapter` answers for this account (default: a `Live` start).
    #[must_use]
    pub fn with_start(self, venue: &str, account: Option<&str>, start: ScriptedStart) -> Self {
        lock(&self.inner.state).starts.insert(account_of(venue, account), start);
        self
    }

    /// Say `venue`'s price feed is mid-gap (or, with `None`, healthy again): `Recon` requests for it are
    /// answered `ReconcileNotReady{reason}` while it is.
    pub fn set_degraded(&self, venue: &str, reason: Option<&str>) {
        let mut s = lock(&self.inner.state);
        match reason {
            Some(r) => s.degraded.insert(venue.to_string(), r.to_string()),
            None => s.degraded.remove(venue),
        };
    }

    /// What the venue confirms of an account's stated leverage on `venue` (decision 0181): the answer
    /// `TradeLane::leverage_cap` gives at every start. A venue with none scripted answers `None`.
    #[must_use]
    pub fn with_leverage_cap(self, venue: &str, answer: Result<f64, String>) -> Self {
        lock(&self.inner.state).leverage_capabilities.insert(venue.to_string(), answer);
        self
    }

    /// What the venue confirms of an account's figure for `symbol` admitted on demand on `venue`: the
    /// answer `TradeLane::symbol_leverage` gives. A symbol with none scripted answers `None` (nothing asked).
    #[must_use]
    pub fn with_symbol_leverage(
        self,
        venue: &str,
        symbol: &str,
        answer: Result<f64, String>,
    ) -> Self {
        lock(&self.inner.state)
            .symbol_leverages
            .insert((venue.to_string(), symbol.to_string()), answer);
        self
    }

    /// Say `venue` can look an order up by order client id.
    #[must_use]
    pub fn with_resolver(self, venue: &str) -> Self {
        lock(&self.inner.state).resolvers.insert(venue.to_string());
        self
    }

    /// Make `record_identity` fail with this warning.
    #[must_use]
    pub fn with_identity_failure(self, why: &str) -> Self {
        lock(&self.inner.state).identity = Err(why.to_string());
        self
    }

    /// What `symbol_facts` answers for `symbol` (default for an unscripted symbol: an `Err` naming it, a verdict). A
    /// scripted refusal is sent with the code it carries.
    #[must_use]
    pub fn with_symbol_facts(
        self,
        symbol: &str,
        facts: Result<SymbolPropertiesWire, SymbolPropertiesRefusal>,
    ) -> Self {
        lock(&self.inner.state).facts.insert(symbol.to_string(), facts);
        self
    }

    /// What `venue_read` answers for `venue`'s `kind` (an unscripted pair answers what the trait default does:
    /// `not offered by <venue>`): a refusal with its id, or free text (`.into()`).
    #[must_use]
    pub fn with_venue_read(
        self,
        venue: &str,
        kind: vike_model::VenueReadKind,
        answer: Result<vike_model::VenueRead, vike_utility::errors::CarriedRefusal>,
    ) -> Self {
        lock(&self.inner.state).venue_reads.insert((venue.to_string(), kind), answer);
        self
    }

    /// Every `venue_read` blocks this long before it answers (a venue that is slow to say).
    #[must_use]
    pub fn with_venue_read_delay(self, delay: Duration) -> Self {
        lock(&self.inner.state).venue_read_delay = delay;
        self
    }

    /// What `symbol_facts_quoted` answers for `symbol` (a node that converts a quote currency asked): a
    /// symbol with none scripted is answered as `symbol_facts` answers it.
    #[must_use]
    pub fn with_quoted_symbol_facts(
        self,
        symbol: &str,
        facts: Result<SymbolPropertiesWire, SymbolPropertiesRefusal>,
    ) -> Self {
        lock(&self.inner.state).quoted_facts.insert(symbol.to_string(), facts);
        self
    }

    /// The currency `venue`'s account states (`account_currency`; default: none stated).
    #[must_use]
    pub fn with_account_currency(self, venue: &str, currency: &str) -> Self {
        lock(&self.inner.state).account_currencies.insert(venue.to_string(), currency.to_string());
        self
    }

    /// `venue`'s currency read is paid out of a budget, like ibkr's and ig's (the scripted lane still states
    /// its currency to whatever start asks, but the session re-asks it only for a start that asks to read).
    #[must_use]
    pub fn with_budgeted_currency_read(self, venue: &str) -> Self {
        lock(&self.inner.state).budgeted_currency_reads.insert(venue.to_string());
        self
    }

    /// `venue` holds a time-only release itself, like ibkr's `goodAfterTime` (`native_time_release`; default: no
    /// venue does).
    #[must_use]
    pub fn with_native_time_release(self, venue: &str) -> Self {
        lock(&self.inner.state).native_time_releases.insert(venue.to_string());
        self
    }

    /// How many times the session asked `account_currency` (a start and a retry each count).
    #[must_use]
    pub fn account_currency_asks(&self) -> usize {
        lock(&self.inner.state).account_currency_asks
    }

    /// Supervise this venue's link through `watch` (every start of `venue` returns it from `link_watch`).
    #[must_use]
    pub fn with_link_watch(self, venue: &str, watch: Arc<dyn VenueLinkWatchSource>) -> Self {
        lock(&self.inner.state).watches.insert(venue.to_string(), watch);
        self
    }

    /// Report this venue's path through `report` (every start of `venue` returns it from `venue_link`): the status
    /// verb then states what it reads, and nothing else changes.
    #[must_use]
    pub fn with_venue_link(self, venue: &str, report: VenueLinkReport) -> Self {
        lock(&self.inner.state).venue_links.insert(venue.to_string(), report);
        self
    }

    /// Every lane call so far, in arrival order.
    pub fn calls(&self) -> Vec<TradeCall> {
        lock(&self.inner.state).calls.clone()
    }

    /// How many adapters were started.
    pub fn starts(&self) -> usize {
        lock(&self.inner.state).adapters.len()
    }

    /// The most recently started adapter of this account, if any.
    pub fn adapter(&self, venue: &str, account: Option<&str>) -> Option<ScriptedAdapter> {
        let key = account_of(venue, account);
        lock(&self.inner.state)
            .adapters
            .iter()
            .rev()
            .find(|(k, _)| *k == key)
            .map(|(_, a)| a.clone())
    }
}

impl TradeLane for TradeLaneScript {
    fn venues(&self) -> Vec<Venue> {
        self.inner.venues.clone()
    }
    fn order_sessions(&self) -> Arc<OrderSessions> {
        Arc::clone(&self.inner.order_sessions)
    }
    fn grid_cells(&self) -> Option<Arc<crate::trade::adapters::grid_cells::GridCells>> {
        lock(&self.inner.state).grid_cells.clone()
    }

    fn account_tier(&self, account: AccountRef) -> Result<AccountTier, ArmingBlock> {
        let mut s = lock(&self.inner.state);
        s.calls.push(TradeCall::AccountTier { account });
        s.tiers.get(&account).cloned().unwrap_or(Ok(AccountTier::Demo))
    }

    fn row_of(&self, account: AccountRef, _tier: AccountTier) -> Option<i64> {
        let s = lock(&self.inner.state);
        s.rows.iter().find(|(_, named)| **named == account).map(|(id, _)| *id)
    }

    fn row_label(&self, venue: Venue, row: i64) -> Option<AccountLabel> {
        let s = lock(&self.inner.state);
        s.rows.get(&row).filter(|named| named.venue == venue).map(|named| named.label)
    }

    fn signs_with_row(&self, account: AccountRef, row: i64) -> bool {
        let s = lock(&self.inner.state);
        s.rows.get(&row) == Some(&account)
            || s.heirs.iter().any(|(id, heir)| *id == row && *heir == account)
    }

    fn arming_table(&self) -> ArmingTableWire {
        let mut s = lock(&self.inner.state);
        s.calls.push(TradeCall::ArmingTable);
        s.arming.clone()
    }

    fn preflight(&self, venues: &[Venue], step: PreflightStep) -> PreflightAnswer {
        let responder = {
            let mut s = lock(&self.inner.state);
            s.calls.push(TradeCall::Preflight { venues: venues.to_vec(), step });
            if s.preflight.is_none() {
                return PreflightAnswer { legs: s.legs.clone(), plan: None };
            }
            s.preflight.clone()
        };
        // The responder runs OUTSIDE the state lock: it may take time and may call back into the lane.
        responder.map_or_else(PreflightAnswer::default, |answer| answer(venues, step))
    }

    fn start_adapter(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
        events: EventSender,
        trigger: Option<Sender<()>>,
    ) -> Result<StartedAdapter, AdapterRefusal> {
        let script = {
            let mut s = lock(&self.inner.state);
            s.calls.push(TradeCall::Start {
                account,
                tier,
                start: start.clone(),
                trigger: trigger.is_some(),
            });
            s.starts.get(&account).cloned().unwrap_or_else(ScriptedStart::live)
        };
        if !script.delay.is_zero() {
            std::thread::sleep(script.delay);
        }
        let live = script.outcome?;
        let adapter = ScriptedAdapter::new(events, trigger);
        lock(&self.inner.state).adapters.push((account, adapter.clone()));
        let recon: Option<Box<dyn ReconcileClient>> =
            live.reconcile.then(|| Box::new(ScriptedReconcile { adapter: adapter.clone() }) as _);
        Ok(StartedAdapter {
            bound_tier: live.bound_tier.unwrap_or(tier),
            grid: live.grid,
            contract_value: live.contract_value,
            margin_mode: live.margin_mode,
            leg_grids: live.leg_grids,
            client: Box::new(ScriptedExecution { adapter }),
            reconcile: recon,
        })
    }

    fn record_identity(
        &self,
        account: AccountRef,
        tier: AccountTier,
        bound_tier: AccountTier,
        recon: Option<&dyn ReconcileClient>,
    ) -> Result<(), String> {
        let mut s = lock(&self.inner.state);
        s.calls.push(TradeCall::RecordIdentity {
            account,
            tier,
            bound_tier,
            had_reconcile: recon.is_some(),
        });
        s.identity.clone()
    }

    fn resolves_by_order_client_id(&self, venue: Venue) -> bool {
        lock(&self.inner.state).resolvers.contains(venue.word())
    }

    fn symbol_facts(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let mut s = lock(&self.inner.state);
        s.calls.push(TradeCall::SymbolFacts { account, tier, symbol: symbol.to_string() });
        s.facts.get(symbol).cloned().unwrap_or_else(|| Err(unscripted(symbol)))
    }

    fn symbol_facts_quoted(
        &self,
        account: AccountRef,
        tier: AccountTier,
        symbol: &str,
    ) -> Result<SymbolPropertiesWire, SymbolPropertiesRefusal> {
        let mut s = lock(&self.inner.state);
        s.calls.push(TradeCall::SymbolFactsQuoted { account, tier, symbol: symbol.to_string() });
        s.quoted_facts
            .get(symbol)
            .or_else(|| s.facts.get(symbol))
            .cloned()
            .unwrap_or_else(|| Err(unscripted(symbol)))
    }

    fn account_currency(
        &self,
        account: AccountRef,
        _tier: AccountTier,
        _start: &AdapterStart,
    ) -> Option<String> {
        let mut s = lock(&self.inner.state);
        s.account_currency_asks += 1;
        s.account_currencies.get(account.venue.word()).cloned()
    }

    fn currency_read_is_budgeted(&self, account: AccountRef, _tier: AccountTier) -> bool {
        lock(&self.inner.state).budgeted_currency_reads.contains(account.venue.word())
    }

    fn native_time_release(
        &self,
        account: AccountRef,
        _tier: AccountTier,
        _start: &AdapterStart,
    ) -> bool {
        lock(&self.inner.state).native_time_releases.contains(account.venue.word())
    }

    fn link_watch(
        &self,
        account: AccountRef,
        _tier: AccountTier,
        _start: &AdapterStart,
    ) -> Option<Arc<dyn VenueLinkWatchSource>> {
        lock(&self.inner.state).watches.get(account.venue.word()).cloned()
    }

    fn venue_link(
        &self,
        account: AccountRef,
        _tier: AccountTier,
        _start: &AdapterStart,
    ) -> Option<VenueLinkReport> {
        lock(&self.inner.state).venue_links.get(account.venue.word()).cloned()
    }

    fn reconcile_degraded(&self, venue: Venue) -> Option<String> {
        lock(&self.inner.state).degraded.get(venue.word()).cloned()
    }

    fn leverage_cap(
        &self,
        account: AccountRef,
        _tier: AccountTier,
        _start: &AdapterStart,
    ) -> Option<Result<f64, String>> {
        lock(&self.inner.state).leverage_capabilities.get(account.venue.word()).cloned()
    }

    fn symbol_leverage(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
        symbol: &str,
    ) -> Option<Result<f64, String>> {
        let mut s = lock(&self.inner.state);
        s.calls.push(TradeCall::SymbolLeverage {
            account,
            tier,
            start: start.clone(),
            symbol: symbol.to_string(),
        });
        s.symbol_leverages.get(&(account.venue.word().to_string(), symbol.to_string())).cloned()
    }

    fn venue_read(
        &self,
        account: AccountRef,
        tier: AccountTier,
        kind: vike_model::VenueReadKind,
    ) -> Result<vike_model::VenueRead, vike_utility::errors::CarriedRefusal> {
        let (answer, delay) = {
            let mut s = lock(&self.inner.state);
            s.calls.push(TradeCall::VenueRead { account, tier, kind });
            (
                s.venue_reads.get(&(account.venue.word().to_string(), kind)).cloned(),
                s.venue_read_delay,
            )
        };
        // Slept with the script's lock RELEASED, so a slow read blocks no other call of the lane.
        std::thread::sleep(delay);
        answer.unwrap_or_else(|| {
            Err(vike_model::not_offered_words(account.venue.word(), kind).into())
        })
    }
}
