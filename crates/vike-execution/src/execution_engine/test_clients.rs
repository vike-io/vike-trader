//! In-process `ExecutionClient` test doubles: `RecordingClient` (records what the engine sent) and
//! `TestExecutionClient` (fill-at-request-price stub for the headless end-to-end path), plus
//! `EngineBuilder`, the one `Engine<RecordingClient>` builder this crate's own test binaries
//! share (compiled once here instead of once per binary), and the market order and the denial
//! reader the unit and integration risk suites both use.

use std::marker::PhantomData;
use std::sync::Arc;

use vike_model::events::{CancelCause, Event};
use vike_model::orders::client_id::{OrderIdKey, OrderSessionsNew, OrderSessionsRender};
use vike_model::{OrderRequest, RiskLimits};

use super::{Engine, ExecutionClient, RestoredOrder};
use crate::{Account, BalanceMode, EventBusOutbox, EventHandler};
use vike_model::OrderCancelIntent;
use vike_risk::RiskGate;

/// A binance `BTCUSDT` MARKET order of `qty` on `side`, keyed `order_client_id` (a test's `key("t1")`), every other
/// field default: the request the risk-gate suites judge.
pub fn market_order(order_client_id: OrderIdKey, side: i32, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id,
        venue: vike_model::Venue::Binance,
        symbol: "BTCUSDT".into(),
        order_type: vike_model::OrderType::Market,
        side,
        qty,
        ..Default::default()
    }
}

/// The text `order`'s key names in the table a new holder of `S` starts under (the process's test table under
/// `vike-order-sessions/test-support`): what a recording client writes down.
fn text_of<S: OrderSessionsNew>(order: &OrderRequest) -> String {
    S::new_order_sessions().render(order.order_client_id).to_string()
}

/// What an order door answers (`ExecutionClient::submit`'s): these doubles send everything.
type Sent = Result<(), &'static str>;

/// Drain the client's queued venue events through the engine's fold (what the core runtime does).
pub fn pump<C: ExecutionClient>(engine: &mut Engine<C>, outbox: &mut EventBusOutbox) {
    while let Some(event) = engine.client.poll_events() {
        engine.on_event(&event, outbox);
    }
}

/// The words of the first `OrderDenied` in `outbox` (`testing::said`), `None` when nothing was denied.
pub fn denied_reason(outbox: &EventBusOutbox) -> Option<String> {
    outbox.0.iter().find_map(|e| match e {
        Event::OrderDenied(d) => Some(crate::test_events::said(
            d.error.map(vike_errors::NestedError::written).as_ref(),
            "",
        )),
        _ => None,
    })
}

/// Test/fixture client: records what the engine sent, emits nothing. `S` is the session table its engine keys under
/// (a test's `vike_order_sessions::OrderSessions`): a crate of vike-core's closure names no table.
#[derive(Debug, Default)]
pub struct RecordingClient<S> {
    /// The table type its engine's registry holds ([`ExecutionClient::Sessions`]).
    pub table: PhantomData<fn() -> S>,
    pub submissions: Vec<OrderRequest>,
    pub cancels: Vec<String>,
    /// `(order client id, intent)` per cancel — the same sequence as `cancels`, with the classification the
    /// engine passed down: the only way to see whether a caller classified its cancel, since an
    /// unclassified one is indistinguishable from a risk-off one at the venue.
    pub cancel_intents: Vec<(String, OrderCancelIntent)>,
    /// `(order client id, intent, cause)` per cancel an ENGINE sent, in the order of `cancels`: the engine sends every
    /// cancel by a numbered door ([`ExecutionClient::cancel_numbered`]), the only door handed the cause the cancel is
    /// sent for, so this is the only way to see which cause a caller sent.
    pub cancel_causes: Vec<(String, OrderCancelIntent, CancelCause)>,
    /// The core's number of each of those orders, as the engine handed it: the same sequence as `cancel_causes`.
    pub cancel_numbers: Vec<Option<crate::OrderCoreId>>,
    /// order client ids the engine issued a `confirm` (the confirm-order watchdog) for.
    pub confirms: Vec<String>,
    /// `(order client id, new_qty, new_price)` per modify that actually REACHED the venue: without it a test
    /// cannot tell "the gate refused it" from "the test never asked" (see
    /// `crates/vike-execution/tests/risk/risk_gate_on_modify.rs`).
    pub modifies: Vec<(String, Option<f64>, Option<f64>)>,
    /// `(order client id, new_qty, new_price, new_trigger_price)` per [`ExecutionClient::modify_trigger`] that
    /// reached the venue: this double moves triggers unless `refuses_triggers` says it is a client
    /// that never heard of one (the trait's default answer).
    pub trigger_modifies: Vec<(String, Option<f64>, Option<f64>, f64)>,
    /// Answer `modify_trigger` as the trait's default does (refuse in words, record nothing).
    pub refuses_triggers: bool,
    pub detached: bool,
    /// The [`ExecutionClient::modify_semantics`] override, as DATA, so a test can stand in for a
    /// client that is not the venue it is mounted under (the paper exchange). `None` (the
    /// default) = decline: `Engine::modify_order` falls through to
    /// `vike_venues::modify_semantics` on the engine's venue string, as every venue adapter does.
    pub declared_modify_semantics: Option<vike_venues::ModifySemantics>,
    /// Closed bars this client was handed through [`ExecutionClient::on_bar`] — the paper
    /// exchange's fill clock. Recorded because WHICH clients receive it has no other observable:
    /// the default `on_bar` is a no-op, so a client that never gets the bar looks like one that
    /// had nothing to fill (`vike_core`'s `mount_account_tests`).
    pub bars: Vec<vike_marketdata::Bar>,
    /// The [`ExecutionClient::wire_id_for`] override, as DATA: `(order key, wire id's key)` pairs, the stand-in for a
    /// venue whose reports name an order by a function of its order client id (Hyperliquid's `keccak` cloid), keyed by
    /// the test where it is set, so an answer parses nothing. An order it does not list (every order, by default)
    /// echoes its order client id, as every adapter but one does.
    pub wire_ids: Vec<(OrderIdKey, OrderIdKey)>,
    /// Every order the restore announced through [`ExecutionClient::adopt_restored`], in call
    /// order: WHETHER and WITH WHAT the core announced an adoption has no other observable, since
    /// the default is a no-op.
    pub adopted: Vec<RestoredOrder>,
    /// Every `(symbol, value)` the engine told through [`ExecutionClient::on_contract_value`], in call order
    /// (the default is a no-op, so this is its only observable).
    pub contract_values: Vec<(String, vike_model::ContractValue)>,
    /// Every `(symbol, size)` the engine told through [`ExecutionClient::on_position`], in call order (the default
    /// is a no-op, so this is its only observable).
    pub positions: Vec<(String, f64)>,
    /// Every `(symbol, lot)` the engine told through [`ExecutionClient::on_lot`], in call order (the default is a
    /// no-op, so this is its only observable).
    pub lots: Vec<(String, f64)>,
    /// Every `(symbol, rate)` the engine told through [`ExecutionClient::on_quote_rate`], in call order (the default
    /// is a no-op, so this is its only observable).
    pub quote_rates: Vec<(String, f64)>,
    /// What this double answers [`ExecutionClient::rest_restored`]: `false` (the default) is a venue's answer, `true` a
    /// paper book's.
    pub rests_restored: bool,
    /// Every `(order client id, mark, last fill n)` the boot restore asked this double to rest again, in call order.
    pub restored: Vec<(String, Option<f64>, u64)>,
    /// What this double answers [`ExecutionClient::wants_in_bar_facts`]: `false` (the default) is every venue's answer.
    pub wants_in_bar_facts: bool,
    /// How many times [`ExecutionClient::wants_in_bar_facts`] was asked (an atomic: the door takes `&self`), so a test
    /// sees the core ask where its engines are made, never per order.
    pub wants_in_bar_facts_asked: std::sync::atomic::AtomicUsize,
    /// Every [`ExecutionClient::in_bar_facts`] told, in call order, each with `submissions.len()` at that moment: a
    /// told fact belongs BEFORE the submit at that index, which is how a test sees the facts precede their submit.
    pub in_bar_facts:
        Vec<(usize, vike_marketdata::Symbol, OrderIdKey, vike_model::InBarOrderFacts)>,
    /// Panic in the next [`ExecutionClient::submit`], once, recording nothing: a client that panics in the middle of a
    /// core pass, after the core minted the order's id.
    pub panics_next_submit: bool,
    /// What this double answers [`ExecutionClient::has_events`], negated: `false` (the default) is the trait's own
    /// answer (it may hold one), `true` an in-process book's with nothing queued, the answer a history core needs to
    /// ask a book to answer a submit by return (`vike_core`'s `CoreThread::answers_by_return`).
    pub has_no_events: bool,
    /// Every order sent to be answered BY RETURN, in call order: `true` when it came by
    /// [`ExecutionClient::submit_born_plain`] or [`ExecutionClient::submit_born_plain_reduce_only`]
    /// (`Engine::submit_order_owned_plain`'s doors; which of the two, the sent request's flag says), `false` by
    /// [`ExecutionClient::submit_born`]. Each records the same submission, so this is the only observable of WHICH
    /// door an engine sent an order by.
    pub born_plain: Vec<bool>,
}

impl<S: OrderSessionsNew> ExecutionClient for RecordingClient<S> {
    type Sessions = S;

    fn submit(&mut self, request: &OrderRequest, _sessions: &Arc<S>) -> Sent {
        assert!(
            !std::mem::take(&mut self.panics_next_submit),
            "the test's client panics in its submit"
        );
        self.submissions.push(request.clone());
        Ok(())
    }
    fn has_events(&self) -> bool {
        !self.has_no_events
    }
    /// The trait's default (this double answers nothing by return), its door recorded
    /// ([`RecordingClient::born_plain`]).
    fn submit_born(
        &mut self,
        request: &OrderRequest,
        sessions: &Arc<S>,
        order: crate::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.born_plain.push(false);
        self.submit_numbered(request, sessions, Some(order), symbol).map(|()| None)
    }
    /// [`Self::submit_born`] of an order that came by the plain door.
    fn submit_born_plain(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        sessions: &Arc<S>,
        order: crate::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.born_plain.push(true);
        self.submit_numbered(request.into_inner(), sessions, Some(order), symbol).map(|()| None)
    }
    /// [`Self::submit_born`] of a reduce-only order that came by the plain door: recorded as the plain door.
    fn submit_born_plain_reduce_only(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        sessions: &Arc<S>,
        order: crate::OrderCoreId,
        symbol: vike_marketdata::Symbol,
    ) -> Result<Option<vike_model::LifecycleStep>, &'static str> {
        self.submit_born_plain(request, sessions, order, symbol)
    }
    /// Every cancel lands here, a batch's fanned out per key (this double has no native batch endpoint to
    /// preserve), so `cancels` is the complete cancel log and `cancel_intents` holds each one's intent.
    fn cancel(&mut self, key: OrderIdKey, sessions: &Arc<S>, intent: OrderCancelIntent) -> Sent {
        let text = sessions.render(key).to_string();
        self.cancels.push(text.clone());
        self.cancel_intents.push((text, intent));
        Ok(())
    }
    /// What only this door is handed (`cancel_causes`, `cancel_numbers`), then [`Self::cancel`]'s record.
    fn cancel_numbered(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<S>,
        order: Option<crate::OrderCoreId>,
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Sent {
        self.cancel_causes.push((sessions.render(key).to_string(), intent, cause));
        self.cancel_numbers.push(order);
        self.cancel(key, sessions, intent)
    }
    /// Fanned out per key through [`Self::cancel_numbered`], as `cancel`'s doc says of every batch.
    fn cancel_batch_numbered(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<S>,
        orders: &[Option<crate::OrderCoreId>],
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Sent {
        for (at, &key) in keys.iter().enumerate() {
            self.cancel_numbered(key, sessions, orders.get(at).copied().flatten(), intent, cause)?;
        }
        Ok(())
    }
    fn modify(
        &mut self,
        order: &OrderRequest,
        _sessions: &Arc<S>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
    ) -> Sent {
        self.modifies.push((text_of::<S>(order), new_qty, new_price));
        Ok(())
    }
    fn modify_trigger(
        &mut self,
        order: &OrderRequest,
        _sessions: &Arc<S>,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger_price: f64,
    ) -> Sent {
        if self.refuses_triggers {
            return Err(super::TRIGGER_MODIFY_UNSUPPORTED_REASON);
        }
        self.trigger_modifies.push((text_of::<S>(order), new_qty, new_price, new_trigger_price));
        Ok(())
    }
    fn confirm(&mut self, key: OrderIdKey, sessions: &Arc<S>) -> Sent {
        self.confirms.push(sessions.render(key).to_string());
        Ok(())
    }
    fn detach(&mut self) {
        self.detached = true;
    }
    fn modify_semantics(&self) -> Option<vike_venues::ModifySemantics> {
        self.declared_modify_semantics
    }
    /// Record only — this double fills nothing on a bar. See [`RecordingClient::bars`].
    fn on_bar(&mut self, bar: &vike_marketdata::Bar) {
        self.bars.push(bar.clone());
    }
    fn wire_id_for(&self, key: OrderIdKey, _sessions: &Arc<S>) -> Option<OrderIdKey> {
        self.wire_ids.iter().find(|(order, _)| *order == key).map(|&(_, wire)| wire)
    }
    fn adopt_restored(&mut self, orders: &[RestoredOrder], _sessions: &Arc<S>) {
        self.adopted.extend(orders.iter().cloned());
    }
    fn on_contract_value(
        &mut self,
        symbol: vike_marketdata::Symbol,
        value: vike_model::ContractValue,
    ) {
        self.contract_values.push((symbol.to_string(), value));
    }
    fn on_position(&mut self, symbol: vike_marketdata::Symbol, size: f64) {
        self.positions.push((symbol.as_str().to_string(), size));
    }
    fn on_lot(&mut self, symbol: vike_marketdata::Symbol, lot: f64) {
        self.lots.push((symbol.as_str().to_string(), lot));
    }
    fn on_quote_rate(&mut self, symbol: vike_marketdata::Symbol, rate: f64) {
        self.quote_rates.push((symbol.as_str().to_string(), rate));
    }
    fn rest_restored(
        &mut self,
        order: &vike_model::OrderRecord,
        mark: Option<f64>,
        last_fill_n: u64,
    ) -> bool {
        self.restored.push((text_of::<S>(&order.request), mark, last_fill_n));
        self.rests_restored
    }
    fn wants_in_bar_facts(&self) -> bool {
        self.wants_in_bar_facts_asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.wants_in_bar_facts
    }
    fn in_bar_facts(
        &mut self,
        symbol: vike_marketdata::Symbol,
        order: OrderIdKey,
        facts: vike_model::InBarOrderFacts,
    ) {
        self.in_bar_facts.push((self.submissions.len(), symbol, order, facts));
    }
}

/// Fill-at-request-price stub for the headless end-to-end path (no venue, no network):
/// `submit` queues Submitted → Accepted → bare fill + Filled wrap at the request's
/// price (`trigger_price`, then `mark` for market orders); `cancel` queues OrderCanceled, stating the cause the
/// cancel was sent for (`User` by the plain door), as a paper book does.
/// The runtime pumps `pending` through the bus exactly like WS events off the ingest channel.
/// `S`: [`RecordingClient`]'s.
#[derive(Debug)]
pub struct TestExecutionClient<S> {
    /// The table type its engine's registry holds ([`ExecutionClient::Sessions`]).
    pub table: PhantomData<fn() -> S>,
    pub venue: vike_model::Venue,
    /// price used when the request carries none (market orders)
    pub mark: f64,
    pub commission_per_fill: f64,
    pub pending: std::collections::VecDeque<Event>,
    /// recording half
    pub submissions: Vec<OrderRequest>,
    pub cancels: Vec<String>,
    pub detached: bool,
    sequence: u64,
}

impl<S> TestExecutionClient<S> {
    pub fn new(venue: vike_model::Venue, mark: f64) -> Self {
        TestExecutionClient {
            table: PhantomData,
            venue,
            mark,
            commission_per_fill: 0.0,
            pending: Default::default(),
            submissions: Vec::new(),
            cancels: Vec::new(),
            detached: false,
            sequence: 0,
        }
    }
}

impl<S: OrderSessionsNew> ExecutionClient for TestExecutionClient<S> {
    type Sessions = S;

    fn poll_events(&mut self) -> Option<Event> {
        self.pending.pop_front()
    }

    fn submit(&mut self, request: &OrderRequest, _sessions: &Arc<S>) -> Sent {
        self.submissions.push(request.clone());
        self.sequence += 1;
        let n = self.sequence;
        let px = request.price.or(request.trigger_price).unwrap_or(self.mark);
        let fill = vike_model::events::FillEvent {
            trade_id: vike_model::events::TradeId::prefixed("simt", n),
            order_client_id: request.order_client_id,
            venue: self.venue,
            symbol: request.symbol,
            side: request.side,
            last_qty: request.qty,
            last_price: px,
            commission: self.commission_per_fill,
            commission_asset: None,
            liquidity_side: "taker".to_string().into(),
            timestamp: request.timestamp,
            mark_price: Some(px),
            position_side: vike_model::events::PositionSide::Both,
        };
        self.pending.push_back(Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
        }));
        self.pending.push_back(Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: request.order_client_id,
            venue_order_id: Some(format!("sim{n}").into()),
            timestamp: request.timestamp,
        }));
        self.pending.push_back(Event::Fill(fill.clone()));
        self.pending.push_back(Event::OrderFilled(vike_model::events::OrderFilled {
            order_client_id: request.order_client_id,
            fill,
            timestamp: request.timestamp,
        }));
        Ok(())
    }

    fn cancel(&mut self, key: OrderIdKey, sessions: &Arc<S>, intent: OrderCancelIntent) -> Sent {
        self.cancel_numbered(key, sessions, None, intent, CancelCause::User)
    }

    fn cancel_numbered(
        &mut self,
        key: OrderIdKey,
        sessions: &Arc<S>,
        _order: Option<crate::OrderCoreId>,
        _intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Sent {
        self.cancels.push(sessions.render(key).to_string());
        self.pending.push_back(Event::OrderCanceled(vike_model::events::OrderCanceled {
            order_client_id: key,
            timestamp: 0,
            error: None,
            cause,
            filled_qty: None,
        }));
        Ok(())
    }

    fn cancel_batch_numbered(
        &mut self,
        keys: &[OrderIdKey],
        sessions: &Arc<S>,
        orders: &[Option<crate::OrderCoreId>],
        intent: OrderCancelIntent,
        cause: CancelCause,
    ) -> Sent {
        for (at, &key) in keys.iter().enumerate() {
            self.cancel_numbered(key, sessions, orders.get(at).copied().flatten(), intent, cause)?;
        }
        Ok(())
    }

    fn detach(&mut self) {
        self.detached = true;
    }
}

/// One `Engine<RecordingClient>` builder shared by the `engine`/`recon`/`parity`/`risk`
/// test binaries. The fields the members' engines differ on, DEFAULTED to the most common value:
/// multiplier `1.0`, venue `Venue::Sim`, symbol `"BTCUSDT"`, `RiskLimits::new()` (no limits), no extra
/// symbols. A member overrides with struct-update syntax (`EngineBuilder { venue: .., ..Default::default() }`),
/// so every departure stays visible at its own site. Plain fields, not setters: each binary sets a
/// different subset, and a setter one binary never calls is dead code there.
///
/// PINNED: no per-symbol multiplier map, `BalanceMode::Delta`, a fresh `RecordingClient`, the
/// account labelled with the engine's own venue, and the table a new holder of the client's table type starts under
/// (`OrderSessionsNew::new_order_sessions`: the process's test table), so a test's `key("c1")` names the engine's order.
pub struct EngineBuilder {
    /// `Account::new`'s first argument: the DEFAULT contract multiplier, not an equity seed.
    pub multiplier: f64,
    pub venue: vike_model::Venue,
    pub symbol: String,
    pub limits: RiskLimits,
    /// Assigned after construction (`Engine::new` leaves it empty).
    pub extra_symbols: Vec<String>,
}

impl Default for EngineBuilder {
    fn default() -> Self {
        EngineBuilder {
            multiplier: 1.0,
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            limits: RiskLimits::new(),
            extra_symbols: Vec::new(),
        }
    }
}

impl EngineBuilder {
    /// The engine over a fresh [`RecordingClient`] keyed in `S`'s table (`build::<OrderSessions>()`).
    pub fn build<S: OrderSessionsNew + Default>(self) -> Engine<RecordingClient<S>> {
        self.build_with(RecordingClient::default())
    }

    /// [`Self::build`] driving `client` instead of a fresh `RecordingClient`.
    pub fn build_with<C: ExecutionClient>(self, client: C) -> Engine<C> {
        let mut e = Engine::new(
            Account::new(self.multiplier, self.venue, None, BalanceMode::Delta),
            RiskGate::new(self.limits),
            client,
            self.venue,
            &self.symbol,
        );
        e.set_extra_symbols(
            self.extra_symbols.iter().map(|s| vike_marketdata::Symbol::new(s)).collect(),
        );
        e.share_sessions(C::Sessions::new_order_sessions());
        e
    }
}

/// An engine on `venue`/`symbol` driving `client` — the ONE spelling of the default engine shape
/// the core's white-box suites, its integration kit and the reconcile-manager suites build on.
///
/// DEFAULTS: those of [`EngineBuilder`]: contract multiplier `1.0` (`Account::new`'s first argument —
/// NOT a seed: `spawn_core` sets the equity seed from `CoreConfig::seed_cash`), `BalanceMode::Delta`,
/// `RiskLimits::new()` (no limits), and the account labelled with the engine's own `venue` (so
/// `route_key` is `venue` too). A test whose subject is one of those — an Authoritative wallet, a risk
/// ceiling, a multiplier, an overridden `route_key`, `extra_symbols` — builds its engine itself.
pub fn engine_on<C: ExecutionClient>(
    venue: vike_model::Venue,
    symbol: &str,
    client: C,
) -> Engine<C> {
    EngineBuilder { venue, symbol: symbol.into(), ..Default::default() }.build_with(client)
}

/// [`engine_on`] over a BOXED client, so engines whose clients differ in type share one
/// `Engine<Box<dyn ExecutionClient + Send>>` and can ride one multi-engine core. The
/// parameter's `dyn` type is what lets `Box::new(SomeClient)` coerce at the call site (a generic one
/// would infer `Box<SomeClient>`).
pub fn dyn_engine<S: OrderSessionsNew>(
    venue: vike_model::Venue,
    symbol: &str,
    client: Box<dyn ExecutionClient<Sessions = S> + Send>,
) -> Engine<Box<dyn ExecutionClient<Sessions = S> + Send>> {
    engine_on(venue, symbol, client)
}
