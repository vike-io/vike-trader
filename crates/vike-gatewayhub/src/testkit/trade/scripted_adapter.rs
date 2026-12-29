//! The scripted adapter's doors: `ScriptedStart`, `ScriptedAdapter`, and its execution and reconcile clients.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use vike_execution::recon::ReconcileClient;
use vike_execution::{EventSender, ExecutionClient, TradeLinkUpdate};
use vike_model::events::Event;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{
    AccountTier, ArmingBlock, CommissionSchedule, FillReport, MarginMode, OrderCancelIntent,
    OrderRequest, OrderStatusReport, PositionStatusReport, SymbolProperties,
};
use vike_order_sessions::OrderSessions;
use vike_utility::mutex::lock;

use super::{
    AdapterState, ExecutionCall, LiveScript, ReconcileScript, ScriptedAdapter, ScriptedExecution,
    ScriptedReconcile, ScriptedStart,
};
use crate::trade::lane::AdapterRefusal;

impl ScriptedStart {
    /// A start that comes up at the lease's tier with a reconcile client.
    pub fn live() -> Self {
        Self {
            outcome: Ok(LiveScript {
                bound_tier: None,
                grid: None,
                contract_value: None,
                margin_mode: None,
                leg_grids: Vec::new(),
                reconcile: true,
            }),
            delay: Duration::ZERO,
        }
    }

    /// A start the bridge refuses: the account is NOT RUNNING with `block` as the word and `text` as the
    /// bridge's own words.
    pub fn refuse(block: ArmingBlock, text: &str) -> Self {
        Self {
            outcome: Err(AdapterRefusal { block, refusal_text: text.to_string() }),
            delay: Duration::ZERO,
        }
    }

    fn live_mut(&mut self) -> &mut LiveScript {
        match &mut self.outcome {
            Ok(live) => live,
            Err(_) => panic!("a refusal has no live facts to set"),
        }
    }

    /// Bind this tier whatever the lease asked (the tier interlock's test).
    #[must_use]
    pub fn bound_tier(mut self, tier: AccountTier) -> Self {
        self.live_mut().bound_tier = Some(tier);
        self
    }

    /// The engine symbol's grid.
    #[must_use]
    pub fn grid(mut self, grid: SymbolProperties) -> Self {
        self.live_mut().grid = Some(grid);
        self
    }

    /// The engine symbol's contract value (kind plus per-unit factor).
    #[must_use]
    pub fn contract_value(mut self, value: vike_model::ContractValue) -> Self {
        self.live_mut().contract_value = Some(value);
        self
    }

    /// The ruling margin mode.
    #[must_use]
    pub fn margin_mode(mut self, mode: MarginMode) -> Self {
        self.live_mut().margin_mode = Some(mode);
        self
    }

    /// The declared legs' grids.
    #[must_use]
    pub fn leg_grids(mut self, grids: Vec<(String, SymbolProperties)>) -> Self {
        self.live_mut().leg_grids = grids;
        self
    }

    /// Build no reconcile client (a venue without one).
    #[must_use]
    pub fn no_reconcile(mut self) -> Self {
        self.live_mut().reconcile = false;
        self
    }

    /// Take this long to answer (a venue login).
    #[must_use]
    pub fn after(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

impl ScriptedAdapter {
    pub(super) fn new(events: EventSender, trigger: Option<Sender<()>>) -> Self {
        Self {
            state: Arc::new(Mutex::new(AdapterState {
                calls: Vec::new(),
                detached: false,
                wire_ids: HashMap::new(),
                submit_hook: None,
                reconcile: ReconcileScript::default(),
                admitted: Vec::new(),
                admitted_at_fetch: Vec::new(),
                leases_ended: 0,
                leases_ended_at_fetch: Vec::new(),
                events: Some(events),
                trigger,
            })),
        }
    }

    /// The symbols the daemon told the reconcile client the engine admitted, in arrival order.
    pub fn admitted_symbols(&self) -> Vec<String> {
        lock(&self.state).admitted.clone()
    }

    /// The admitted symbols the reconcile client held at each order fetch, in fetch order: what a pass
    /// saw, which `admitted_symbols` (polled whenever) cannot say.
    pub fn admitted_at_order_fetches(&self) -> Vec<Vec<String>> {
        lock(&self.state).admitted_at_fetch.clone()
    }

    /// How many times the reconcile client had been told a lease ended at each order fetch, in fetch order: what
    /// says the call came BEFORE a read.
    pub fn leases_ended_at_order_fetches(&self) -> Vec<usize> {
        lock(&self.state).leases_ended_at_fetch.clone()
    }

    /// Every call the daemon made of the exec client, in arrival order.
    pub fn calls(&self) -> Vec<ExecutionCall> {
        lock(&self.state).calls.clone()
    }

    /// The orders submitted so far (singles and batches, in arrival order).
    pub fn submitted(&self) -> Vec<OrderRequest> {
        let mut out = Vec::new();
        for call in lock(&self.state).calls.iter() {
            match call {
                ExecutionCall::Submit(o) => out.push(o.clone()),
                ExecutionCall::SubmitBatch(os) => out.extend(os.iter().cloned()),
                _ => {}
            }
        }
        out
    }

    /// Whether `detach` has run.
    pub fn is_detached(&self) -> bool {
        lock(&self.state).detached
    }

    /// How many times the daemon told the lane it gave the adapter that it lost events unread
    /// (`vike_execution::EventSender::lost_unread`, what the shared exec loop's replay reads); 0 once that lane is gone.
    pub fn lost_unread(&self) -> u64 {
        lock(&self.state)
            .events
            .as_ref()
            .map_or(0, |e| e.lost_unread.load(std::sync::atomic::Ordering::Acquire))
    }

    /// Play a venue event through the lane the daemon gave the adapter (blocking, lossless, exactly as a
    /// bridge pump does). `false` = the daemon's side is gone.
    pub fn emit(&self, event: Event) -> bool {
        let events = lock(&self.state).events.clone();
        match events {
            Some(events) => events.blocking_send(event).is_ok(),
            None => false,
        }
    }

    /// Play a link transition through the lane the daemon gave the adapter, as a bridge that discloses
    /// its venue link does (`EventSender::execution_link`, stamped with the lane's own route key). `false` =
    /// the daemon's side is gone.
    pub fn emit_execution_link(&self, up: bool) -> bool {
        let Some(events) = lock(&self.state).events.clone() else { return false };
        let route_key = events.route_key.map_or_else(|| "ibkr".to_string(), |k| k.to_string());
        let update: TradeLinkUpdate = serde_json::from_value(serde_json::json!({
            "route_key": route_key,
            "venue": "ibkr",
            "up": up,
            "at_timestamp_ms": 0,
        }))
        .expect("an TradeLinkUpdate is these four fields");
        events.execution_link(update).is_ok()
    }

    /// Fire the reconcile trigger (a bridge asking for a reconcile pass). `false` = the venue takes none,
    /// or the daemon dropped it.
    pub fn fire_trigger(&self) -> bool {
        match &lock(&self.state).trigger {
            Some(tx) => tx.send(()).is_ok(),
            None => false,
        }
    }

    /// Run `hook` on every submit, inside the exec client's `submit` (the venue's ack or fill, played
    /// through the `EventSender` the lane was given).
    pub fn on_submit(&self, hook: impl Fn(&OrderRequest, &EventSender) + Send + Sync + 'static) {
        lock(&self.state).submit_hook = Some(Arc::new(hook));
    }

    /// Answer `wire_id_for(order client id)` with `wire` (hyperliquid's `cloid`).
    pub fn set_wire_id(&self, order_client_id: &str, wire: &str) {
        lock(&self.state).wire_ids.insert(order_client_id.into(), wire.to_string());
    }

    /// Script `fetch_order_status_reports`.
    pub fn set_orders(&self, answer: Result<Vec<OrderStatusReport>, String>) {
        lock(&self.state).reconcile.orders = answer;
    }

    /// Script `fetch_fill_reports`.
    pub fn set_fills(&self, answer: Result<Vec<FillReport>, String>) {
        lock(&self.state).reconcile.fills = answer;
    }

    /// Script `fetch_position_status_reports`.
    pub fn set_positions(&self, answer: Result<Vec<PositionStatusReport>, String>) {
        lock(&self.state).reconcile.positions = answer;
    }

    /// Script `fetch_balance`.
    pub fn set_balance(&self, answer: Result<Option<f64>, String>) {
        lock(&self.state).reconcile.balance = answer;
    }

    /// Script `fetch_commission_rates`.
    pub fn set_commission_rates(&self, answer: Result<Option<CommissionSchedule>, String>) {
        lock(&self.state).reconcile.commission_rates = answer;
    }

    /// Script `fetch_account_identity`.
    pub fn set_identity(&self, answer: Result<Option<String>, String>) {
        lock(&self.state).reconcile.identity = answer;
    }

    /// Make every reconcile fetch take this long (a slow venue).
    pub fn set_reconcile_delay(&self, delay: Duration) {
        lock(&self.state).reconcile.delay = delay;
    }

    /// Make the reconcile client keep a list it can NAME (`ReconcileClient::admitted_symbols` answers the symbols
    /// it was told), like the real clients that read what they are told; off, it answers `None`, a client
    /// with no list. The daemon names the list in page 0 of every list-kind reply.
    pub fn name_admitted_symbols(&self, yes: bool) {
        lock(&self.state).reconcile.names_admitted = yes;
    }

    /// Forget every symbol the reconcile client was told, as a client built anew inside the same daemon session
    /// does (an adapter restarted by a changed start): the node's mirror of what it told is NOT cleared.
    pub fn forget_admitted_symbols(&self) {
        lock(&self.state).admitted.clear();
    }

    fn record(&self, call: ExecutionCall) {
        lock(&self.state).calls.push(call);
    }
}

impl ExecutionClient for ScriptedExecution {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        vike_execution::render_order_key(sessions, request.order_client_id)?;
        self.adapter.record(ExecutionCall::Submit(request.clone()));
        let (hook, events) = {
            let s = lock(&self.adapter.state);
            (s.submit_hook.clone(), s.events.clone())
        };
        if let (Some(hook), Some(events)) = (hook, events) {
            hook(request, &events);
        }
        Ok(())
    }
    fn cancel(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        let order_client_id = vike_execution::render_order_key(sessions, key)?;
        self.adapter.record(ExecutionCall::Cancel { order_client_id, intent });
        Ok(())
    }
    fn modify(
        &mut self,
        order: &OrderRequest,
        sessions: &Arc<OrderSessions>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Result<(), &'static str> {
        vike_execution::render_order_key(sessions, order.order_client_id)?;
        self.adapter.record(ExecutionCall::Modify { order: order.clone(), new_qty, new_price });
        Ok(())
    }
    fn submit_batch(
        &mut self,
        requests: &[OrderRequest],
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        for request in requests {
            vike_execution::render_order_key(sessions, request.order_client_id)?;
        }
        self.adapter.record(ExecutionCall::SubmitBatch(requests.to_vec()));
        Ok(())
    }
    fn cancel_batch(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<OrderSessions>,
        intent: OrderCancelIntent,
    ) -> Result<(), &'static str> {
        let order_client_ids = keys
            .iter()
            .map(|&key| vike_execution::render_order_key(sessions, key))
            .collect::<Result<Vec<_>, _>>()?;
        self.adapter.record(ExecutionCall::CancelBatch { order_client_ids, intent });
        Ok(())
    }
    fn confirm(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        let order_client_id = vike_execution::render_order_key(sessions, key)?;
        self.adapter.record(ExecutionCall::Confirm(order_client_id));
        Ok(())
    }
    fn begin_detach(&mut self) {
        self.adapter.record(ExecutionCall::BeginDetach);
    }
    fn detach(&mut self) {
        let mut s = lock(&self.adapter.state);
        s.calls.push(ExecutionCall::Detach);
        s.detached = true;
        // A detached adapter drops its lane, as a real bridge's pumps do.
        s.events = None;
        s.trigger = None;
    }
    fn wire_id_for(&self, key: OrderIdKey, sessions: &Arc<OrderSessions>) -> Option<OrderIdKey> {
        let order_client_id = vike_execution::render_order_key(sessions, key).ok()?;
        let wire = lock(&self.adapter.state).wire_ids.get(&order_client_id).cloned()?;
        Some(sessions.parse(&wire))
    }
    fn adopt_restored(
        &mut self,
        orders: &[vike_execution::RestoredOrder],
        _sessions: &Arc<OrderSessions>,
    ) {
        self.adapter.record(ExecutionCall::AdoptRestored(orders.to_vec()));
    }
}

impl ScriptedReconcile {
    fn script(&self) -> ReconcileScript {
        let script = lock(&self.adapter.state).reconcile.clone();
        if !script.delay.is_zero() {
            std::thread::sleep(script.delay);
        }
        script
    }
}

impl ReconcileClient for ScriptedReconcile {
    fn fetch_order_status_reports(&self, _since: i64) -> Result<Vec<OrderStatusReport>, String> {
        {
            let mut state = lock(&self.adapter.state);
            let held = state.admitted.clone();
            state.admitted_at_fetch.push(held);
            let ended = state.leases_ended;
            state.leases_ended_at_fetch.push(ended);
        }
        self.script().orders
    }
    fn fetch_fill_reports(&self, _since: i64) -> Result<Vec<FillReport>, String> {
        self.script().fills
    }
    fn fetch_position_status_reports(&self) -> Result<Vec<PositionStatusReport>, String> {
        self.script().positions
    }
    fn fetch_balance(&self) -> Result<Option<f64>, vike_execution::recon::ReconcileFetchError> {
        self.script().balance.map_err(vike_execution::recon::ReconcileFetchError::unclassified)
    }
    fn fetch_commission_rates(&self) -> Result<Option<CommissionSchedule>, String> {
        self.script().commission_rates
    }
    fn fetch_account_identity(&self) -> Result<Option<String>, String> {
        self.script().identity
    }
    fn admit_symbol(&self, symbol: &str) {
        lock(&self.adapter.state).admitted.push(symbol.to_string());
    }
    fn forget_symbol(&self, symbol: &str) {
        lock(&self.adapter.state).admitted.retain(|held| held != symbol);
    }
    fn lease_ended(&self) {
        lock(&self.adapter.state).leases_ended += 1;
    }

    fn admitted_symbols(&self) -> Option<Vec<String>> {
        let state = lock(&self.adapter.state);
        state.reconcile.names_admitted.then(|| state.admitted.clone())
    }
}
