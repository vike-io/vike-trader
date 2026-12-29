//! `OrderBrokerSimulator` as the strategy's one broker, `OrderBroker`: the portable order seam (decision 0269),
//! every order addressed by the id its placing verb returned (decision 0313), and the reads.

use std::borrow::Cow;

use vike_execution::execution_engine::{ModifyPricesCase, modify_prices_admitted};
use vike_marketdata::Bar;
use vike_model::{
    Fill, OrderBroker, OrderEvent, OrderEventKind, OrderKind, OrderList, OrderListLeg,
    OrderPlacement, OrderResting, OrderStrategyId, OrderType, RefusalBacktestOrder,
    RefusalOrderDenial, SymbolId, SymbolIds, TradingState,
};

use super::groups::{GROUP_QUEUE_ID, leg_handle, leg_queue_id};
use super::mount_leverage::HookVerbKind;
use super::state::{OrderBrokerSimulator, SizingGateTerms};
use crate::refusals::{DropReason, drop_order, push_refused};

impl OrderBrokerSimulator {
    /// The symbol index `""` names on the seam (`OrderBrokerSimulator::seam_si`): the FIRST (index 0), which IS
    /// the mounted (venue, symbol) series — a maker backtest mounts the maker on a one-symbol
    /// `OrderBrokerSimulator`.
    pub(super) const HFT_SI: usize = 0;

    /// [`OrderBroker::place_group`] of `legs` on `symbol` NOW, under the ids minted for its legs at the call (`ids`):
    /// at the call, or at its hook's end (`mount_leverage.rs`'s "The core's order").
    pub(super) fn place_group_ids(
        &mut self,
        symbol: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
        ids: &[OrderStrategyId],
    ) {
        let keys: Vec<OrderStrategyId> = ids.iter().map(|&id| self.key_of(id)).collect();
        // a refused list reports its own legs' denial, never an earlier order's left untaken
        self.gate_denial = None;
        let qty = legs.first().map_or(0.0, |(_, leg)| leg.qty);
        if self.latched_drop(symbol, keys.iter().copied(), qty) {
            return; // a portfolio mount its loss budget latched (`mounts.rs`)
        }
        let Some(si) = self.order_si_of(symbol) else {
            for (&key, (_, leg)) in keys.iter().zip(&legs) {
                self.refuse_unheld(symbol, key, leg.qty);
            }
            return;
        };
        // the legs link by index (`OrderListLeg::parent`, `linked`); their labels are words for people
        let legs: Vec<OrderListLeg> = legs.into_iter().map(|(_, leg)| leg).collect();
        let symbol = self.symbols[si].as_str().into();
        let spec = OrderList { venue: self.run_venue(), symbol, legs, account: None };
        let handles = self.submit_group_keyed(&spec, &keys);
        self.forget_ended_orders();
        if handles.is_empty() {
            let (denial, error) = self.taken_gate_denial(RefusalOrderDenial::BrokenList);
            for &key in &keys {
                self.refused_as(key, denial, error);
            }
        }
        for (key, qid) in keys.into_iter().zip(handles.iter().filter_map(leg_queue_id)) {
            self.file_order(key, si, qid);
        }
    }

    /// A modify of an id live's core holds no order under: `ModifyDenied { NoSuchOrder }`, as its drain answers it
    /// (`deny_modify_of_no_order`). No order is dropped, so `dropped` keeps no row.
    pub(super) fn deny_no_such_order(&mut self, key: OrderStrategyId) {
        let denial = RefusalOrderDenial::NoSuchOrder;
        let kind = OrderEventKind::ModifyDenied {
            error: vike_errors::NestedError::new(denial.error_code()),
            denial,
        };
        self.refused_modify(key, kind);
    }

    /// [`OrderBroker::modify`] NOW: at the call, or at its hook's end (`mount_leverage.rs`'s "The core's order").
    ///
    /// **The refusals meet a modify in the live core's ORDER, so a modify refused for two reasons at once is heard
    /// with the same one on both engines** (`tests/parity/modify_refusal_order_parity.rs`): the core's drain
    /// (`vike_core`'s `drain_buffered_general`, its modifications' loop), then `apply_intent_routed`'s `Modify` arm,
    /// then the engine (`Engine::modify_at`, `gate_modify`, `RiskGate::check_modify`):
    /// a rebalance's own order or child, no such order, the mount's budget latch, an emulated parent, the mount leverage
    /// cap, the engine's price rule (`modify_prices_admitted`), the spot cash (a sell raised, a buy made dearer), the
    /// trading status, the pre-trade gate.
    ///
    /// The core asks `NoSuchOrder` of its own table, which holds more than the simulator's books file: an emulated
    /// parent (filed under no id) and, until the core delivers the order's `Canceled`, an order the mount's latch
    /// cancelled at once. The simulator says `NoSuchOrder` for an id found in none of a book (`filed_order`), the emulated
    /// book and the latch's keys (`OrderBrokerSimulator::latch_cancelled` says when a key is still live). The two kinds
    /// never meet: a portfolio run, the only run that latches, refuses an emulated order
    /// (`RefusalBacktestOrder::PortfolioNoEmulation`). An order that rests nowhere on a latched mount (it filled in the
    /// latching bar) is `NoSuchOrder`'s too (`OrderBrokerSimulator::latched_modify`).
    ///
    /// Pinned against the core (`tests/parity/modify_refusal_order_parity.rs`): the price rule with a halt; an unknown
    /// id with a halt or a latch; a latch-cancelled order's modify from the latch's tell, from `on_bar` of the latching
    /// bar, from the hook of its own `Canceled` and from the next bar; an order filled in the latching bar; the id an
    /// order held for its release would carry (it mints none, so no id names it, whatever the latch did to it); the
    /// `on_stop` a not-active policy calls at the latching step (the latch's, the core not having delivered the end)
    /// and the `on_stop` that ends the run (`NoSuchOrder`'s), each from a mount that hears order events and one that
    /// does not. On the simulator alone (`tests/laws/portfolio_mounts.rs`, `tests/laws/emulated_orders.rs`): an unknown
    /// or ended id under a latch and an emulated parent's refusal (its words name the order as each engine does, so they
    /// cannot be compared across engines).
    ///
    /// ⚠ Not twinned: the simulator hands the latch's ends out BEFORE the step's `on_bar`, where the core delivers them
    /// after it, so a hook that is no decision hears a key `NoSuchOrder`'s once its end was handed out: that end's own
    /// hook and the ends after it in the batch (the core's order of several ends is its own). Under the opt-in latency
    /// model an end held back by a held fill is not heard in the latching step, and its key still expires with the
    /// step. The core's account rules, its venue-table refusals (a modify the venue cannot do, a trigger it cannot
    /// move) and its restart window have no twin in a backtest.
    pub(super) fn modify_now(
        &mut self,
        order: OrderStrategyId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger: Option<f64>,
    ) {
        let key = self.key_of(order);
        // a rebalance's own order or child belongs to its law (`rebalance.rs`): refused, its terms kept
        if !self.rebalances.is_empty() && self.refuse_rebalance_child_modify(order) {
            return;
        }
        let Some((si, qid)) = self.filed_order(key) else {
            // No book files the id. A portfolio run holds an order its latch cancelled, which live still holds until it
            // delivers the end: the latch refuses the modify.
            if self.latch_cancelled(key) {
                self.latched_modify(key, new_qty);
            // a plain run holds an emulated parent (`emulated.rs`): refused in words, as live refuses it
            } else if !self.refuse_emulated_modify(key) {
                self.deny_no_such_order(key);
            }
            return;
        };
        if self.latched_modify(key, new_qty) {
            return; // a portfolio mount its loss budget latched (`mounts.rs`)
        }
        // The mount leverage cap judges the modify as live's drain judges it (`Self::modify_leverage_legs`): its
        // whole unit at its new terms, beside the mount's other resting orders, before the engine's refusals below;
        // refused, the order keeps its terms. An uncapped run builds no unit.
        if self.mount_leverage_figure().is_some()
            && let Some((legs, at, own)) =
                self.modify_leverage_legs((si, qid), (new_qty, new_price, new_trigger))
            && let Some(why) = self.leverage_refusal(&[(si, legs.as_slice())], &own)
        {
            let size = legs[at].quantity;
            // the cap's own error, figures and all, as live's drain tells a modify the cap refuses
            let (denial, error) = (why.denial(), vike_errors::NestedError::new(why.code()));
            let kind = OrderEventKind::ModifyDenied { error, denial };
            drop_order!(self, &self.symbols[si], &why, size, 0.0);
            self.refused_modify(key, kind);
            return;
        }
        // ONE look at the order as the account sees it (`Self::seam_order`: borrowed, a copy only under the latency
        // gate, where one still in flight, or modified in flight, counts) serves every check below. A held OTO child
        // is out of none of them: it is judged when it arms.
        let seen = self.seam_order(si, qid);
        if let Some(o) = seen.as_deref() {
            // The engine's own modify refusals, live's law (`vike_execution::execution_engine::modify_prices_admitted`)
            // for a client that moves the order in place, judged before the cash and the trading status as live's
            // `modify_at` judges them before its `gate_modify`: refused, the order keeps its terms. A fired
            // stop-limit or limit-if-touched rests here as the limit it released, so its kind says it fired.
            // shortcut: a fired trailing-limit (it rests as that plain limit too) and an adjusted adjustable stop
            // (`apply_stop_adjust` drops its `adjust`) are admitted a price modify live refuses, and the seam places no
            // adjustable stop at all; upgrade when the simulator carries those kinds' fired or adjusted state.
            let order = (&order_type_of(o), limit_and_trigger(o).0, o.adjust.is_some());
            let case = ModifyPricesCase { fired: false, in_place: true };
            let prices = (new_price, new_trigger);
            if let Err(refusal) = modify_prices_admitted(order, case, prices, self.run_venue()) {
                let error = vike_errors::NestedError::new(refusal.error_code());
                self.refused_modify(key, OrderEventKind::ModifyRejected { error });
                return;
            }
        }
        // A spot (cash) sell RAISED past what the account holds is refused as live's `gate_modify`
        // refuses it first (the order's own size left out of the sells already out); then the trading
        // status and the pre-trade gate judge the order as modified, as live's `check_modify` does. A
        // refused modify keeps its terms.
        let raised = match (self.cash_by_si[si], new_qty, seen.as_deref()) {
            (true, Some(q), Some(o)) if q > o.size => Some((o.side, q)),
            _ => None,
        };
        if let Some((side, q)) = raised
            && let Some(why) = self.cash_refusal(si, side, q, Some(qid))
        {
            drop_order!(self, &self.symbols[si], &why, q, 0.0);
            self.refused_modify(key, modify_risk_denied(why));
            return;
        }
        // A spot BUY made dearer (its size or its limit raised) is judged as a new buy, as live's `gate_modify` judges
        // it (`cash_overbuy_denial`): the order as modified, its own cost left out of the buys already out.
        let dearer = |o: &OrderResting| {
            o.side > 0
                && (new_qty.is_some_and(|q| q > o.size)
                    || new_price
                        .is_some_and(|p| seam_gate_terms(o).price.is_some_and(|old| p > old)))
        };
        if self.cash_by_si[si]
            && let Some(o) = seen.as_deref().filter(|&o| dearer(o))
        {
            let mut o = o.clone();
            modify_order(&mut o, None, new_qty, new_price, new_trigger);
            let terms = seam_gate_terms(&o);
            if let Some(why) =
                self.cash_buy_refusal(si, o.side, o.size, terms.price.or(terms.trigger), Some(qid))
            {
                drop_order!(self, &self.symbols[si], &why, o.size, 0.0);
                self.refused_modify(key, modify_risk_denied(why));
                return;
            }
        }
        // The run's trading status (`trading_status.rs`); `Active` admits every modify unread.
        if let Some(o) = seen.as_deref()
            && self.trading_status.state() != TradingState::Active
        {
            let size = new_qty.unwrap_or(o.size);
            if let Some(denial) = self.trading_status_refusal(si, o.side, size, o.reduce_only) {
                drop_order!(self, &self.symbols[si], &denial, size, 0.0);
                let kind = OrderEventKind::ModifyDenied {
                    error: vike_errors::NestedError::new(denial.error_code()),
                    denial,
                };
                self.refused_modify(key, kind);
                return;
            }
        }
        if self.risk_gate.is_some()
            && let Some(o) = seen
        {
            let mut o = o.into_owned();
            modify_order(&mut o, None, new_qty, new_price, new_trigger);
            let terms = seam_gate_terms(&o);
            if let Some(why) = self.gate_modify_refusal(si, o.side, o.size, terms, Some(qid)) {
                drop_order!(self, &self.symbols[si], &why, o.size, 0.0);
                self.refused_modify(key, modify_risk_denied(why));
                return;
            }
        }
        if self.latency.is_some() {
            let desc = vike_fills::latency::LatencyOrder::new(0, new_qty.unwrap_or(0.0), new_price);
            let now = self.now;
            let g = self.latency.as_mut().expect("checked Some");
            let action = vike_fills::latency::LatencyModelInFlightAction::ModifyQueueId {
                si,
                qid,
                new_qty,
                new_price,
                new_trigger,
            };
            if !g.submit(now, &desc, action) {
                self.record_latency_reject(si, new_qty.unwrap_or(0.0), 0.0);
            }
            return;
        }
        self.modify_queue_id(si, qid, new_qty, new_price, new_trigger);
    }
}

/// The sim engine core is the strategy's broker in backtest: DIRECT mutation, monomorphized dispatch
/// (never `dyn` — the hot loop must not pay a vtable per verb). Backtest-rich verbs (weighted/bracket
/// submits, cancel_all, target-percent, schedule) stay inherent on `OrderBrokerSimulator` for
/// `impl Strategy<OrderBrokerSimulator>` strategies: they mint no id, their fills name no order
/// (`vike_model::Fill::order_strategy_id` `None`) and no order event reports them. Every verb and read takes `""`
/// as the mounted symbol, [`OrderBrokerSimulator::HFT_SI`] (`OrderBrokerSimulator::seam_si`), as the live broker
/// does (decision 0277).
///
/// The backtest ORDER seam ([`OrderBroker`], decision 0269): every kind and group placed on the symbol it names
/// (`OrderBrokerSimulator::seam_si`: `""` is the mounted [`OrderBrokerSimulator::HFT_SI`], one the run does not
/// hold is refused by name, decision 0277), and modified and cancelled by the ID its placing verb returned
/// (decision 0313): minted at the call by the mount's own counter ([`OrderBrokerSimulator::mint_id`]), so the n-th
/// order a strategy places is id n here as live, a refused one included. The LABEL beside it is text for people:
/// nothing here reads it, and an order placed with `""` takes the same ONE lane as any other (decision 0313's В3).
/// A pegged order and an iceberg the venue does not show trade the mounted symbol alone, the one the emulated
/// book works. Each verb keeps its inherent twin's rules: a seam order rests in the symbol's ordinary book
/// (`OrderBrokerSimulatorSymbolState::pending`), judged at its submit by the order-terms rule, the reduce-only
/// rule and the pre-trade gate as [`OrderBrokerSimulator::submit_stop_reduce`] and the trigger-kind verbs judge
/// theirs, and it fills on every fill lane by exactly the law an inherent order of its kind fills by (an iceberg
/// its venue shows itself by [`OrderBrokerSimulator::submit_limit_iceberg`]'s; a pegged order and any other
/// iceberg by the one emulation law, `emulated.rs`, their ends sent as every seam order's); an order list is
/// [`OrderBrokerSimulator::submit_group`]'s, its legs found by their handles. The broker files each order by its
/// key (`OrderBrokerSimulator::key_of`: the id, keyed with its mount in a portfolio run) and its engine-local
/// identity (`OrderResting::qid`, `OrderBrokerSimulator::order_ids`), and the order carries its key
/// (`OrderResting::strategy_id`), which is how its fill names the id ([`OrderBrokerSimulator::stamp_fill`]). A run that places none is byte-identical: the map stays empty and the
/// inherent lanes never read it.
///
/// A plain LIMIT (`OrderPlacement::Limit`, neither reduce-only nor triggered) placed while
/// `StrategyEngineConfig::quotes_maker` is set is a QUOTE of the maker law (`OrderBrokerSimulatorSymbolState::quotes`),
/// whatever its label, as is an emulated order's child on every run: it rests in the same book, is judged,
/// committed, modified and cancelled as any seam order, and fills by `StrategyEngine::fill_tagged`'s law. Its end
/// reaches the strategy as every seam order's does ([`OrderBrokerSimulator::ended_seam_orders`]: `Filled`,
/// `Canceled`, `Denied` at its intake), as live sends a filled quote's end and a maker frees its side on it (the
/// owner's ruling of 2026-11-12); an emulated order's child alone is never shown, its parent's law hearing its
/// fills. Without the option it is an ordinary limit like any other.
///
/// A modify and a cancel by id take the paths the other order actions take: under the opt-in
/// latency gate each waits in flight like any order action and lands in the order it was sent, so it
/// reaches an order still in flight ([`OrderBrokerSimulator::modify_queue_id`], [`OrderBrokerSimulator::cancel_queue_id`]); under the
/// opt-in queue model a modify UP is a new order at the back of the queue, its id following it; a spot sell raised past
/// what the account holds, and then any modify the pre-trade gate refuses (`RiskGate::check_modify`,
/// `OrderBrokerSimulator::gate_modify_refusal`), is refused as live's `gate_modify` refuses it, keeping its terms.
/// Both are judged when the modify is sent, as live judges them (a capped bar hook's list and modify at the hook's
/// end, in live's drain order: `mount_leverage.rs`'s "The core's order"). An emulated parent is never modified:
/// a modify of one is refused in `dropped` in the live core's words (`emulated.rs`). An id naming no working
/// order (never placed, refused, ended) is heard `ModifyDenied` (`RefusalOrderDenial::NoSuchOrder`) by a modify and is
/// nothing to a cancel.
impl OrderBroker for OrderBrokerSimulator {
    fn place(
        &mut self,
        symbol: SymbolId,
        _label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
    ) -> OrderStrategyId {
        let id = self.mint_id();
        self.place_keyed(self.key_of(id), symbol, side, qty, order, reduce_only);
        id
    }

    fn place_group(
        &mut self,
        symbol: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<OrderStrategyId> {
        // one id per leg, in a row and in leg order, whatever becomes of the list
        let ids: Vec<OrderStrategyId> = legs.iter().map(|_| self.mint_id()).collect();
        // a capped bar hook's list waits for the hook's end, judged after its plain orders as live's drain judges it
        // (`mount_leverage.rs`'s "The core's order")
        if self.mount_leverage_figure().is_some()
            && let Some(hook) = self.hook_holding()
        {
            let verb = HookVerbKind::List { symbol, legs, ids: ids.clone() };
            self.hold_hook_verb(hook, verb);
            return ids;
        }
        self.place_group_ids(symbol, legs, &ids);
        ids
    }

    fn modify(
        &mut self,
        order: OrderStrategyId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger: Option<f64>,
    ) {
        // a capped bar hook's modify waits for the hook's end, judged after its plain orders and lists as live's
        // drain judges it (`mount_leverage.rs`'s "The core's order"); a size-only decrease lands now
        let terms = (new_qty, new_price, new_trigger);
        if self.mount_leverage_figure().is_some()
            && let Some(hook) = self.hook_holding()
            && let Some(filed) = self.holds_modify(order, terms)
        {
            self.hold_hook_verb(hook, HookVerbKind::Modify { order, terms, filed });
            return;
        }
        self.modify_now(order, new_qty, new_price, new_trigger);
    }

    fn cancel(&mut self, order: OrderStrategyId) {
        // a rebalance's own id or a child's ends the rebalance, an asked one's at its boundary (`rebalance.rs`)
        let rebalancing = !self.rebalances.is_empty() || !self.rebalance_asks.is_empty();
        if rebalancing && self.cancel_rebalance(order) {
            return;
        }
        let key = self.key_of(order);
        // an emulated parent (`emulated.rs`): its child is pulled and it ends, `Canceled`
        if self.cancel_emulated(key) {
            return;
        }
        let Some((si, qid)) = self.filed_order(key) else { return };
        // An order that rests nowhere is past cancelling, and stays filed: one triggered beside the fill under
        // way still names its id when its own fill comes; its end is filed then.
        if !self.leg_lives(si, qid) {
            return;
        }
        // Under the opt-in latency gate the cancel is HELD in flight, as `cancel_all`'s is.
        if self.latency.is_some() {
            let now = self.now;
            let g = self.latency.as_mut().expect("checked Some");
            let action = vike_fills::latency::LatencyModelInFlightAction::CancelQueueId { si, qid };
            if !g.submit(now, &vike_fills::latency::LatencyOrder::NONE, action) {
                // a rejected CANCEL is the dangerous one: the order stays resting
                self.record_latency_reject(si, 0.0, 0.0);
            }
            return;
        }
        self.cancel_queue_id(si, qid);
    }

    /// The exchange's own book of the symbol (never the latency gate's shadow, which carries no
    /// price); `0.0` for one the run does not hold, as for a flat one.
    fn average_price(&self, symbol: SymbolId) -> f64 {
        self.id_si(symbol).map_or(0.0, |si| self.average_price_of_slot(si))
    }

    /// The run's symbols, in the order the run lists them (`OrderBrokerSimulator::symbols`), never the
    /// cross-section order a `DecideMode` walks them in; a portfolio run's mount's own, its own first.
    fn symbols(&self) -> SymbolIds {
        SymbolIds::new(self.universe_names().len())
    }

    fn symbol_name(&self, id: SymbolId) -> &str {
        self.universe_names().get(id.index()).map_or("", String::as_str)
    }

    /// By the row's handle, as the live core's: a slot's key (`OrderBrokerSimulator::symbol_key`, interned at its
    /// first fill, so a fill's row finds its own slot by a pointer), its text for a slot not keyed yet.
    fn symbol_id(&self, symbol: vike_marketdata::Symbol) -> Option<SymbolId> {
        let names = self.universe_names();
        (0..names.len())
            .find(|&k| match self.symbol_keys.get(self.slot_of(k)) {
                Some(Some(key)) => *key == symbol,
                _ => names[k] == symbol.as_str(),
            })
            .map(SymbolId::from_index)
    }

    /// The trait's door over [`Self::symbols`]; a name the run (a portfolio run's mount) does not hold gets its own
    /// id outside the universe from the run's table, said at `warn!` at its first ask.
    fn symbol(&self, name: &str) -> Option<SymbolId> {
        if name.is_empty() {
            return Some(SymbolId::OWN);
        }
        Some(match self.universe_names().iter().position(|s| s == name) {
            Some(at) => SymbolId::from_index(at),
            None => self.outside_id(name),
        })
    }

    fn place_exit_leg(
        &mut self,
        symbol: SymbolId,
        joins: Option<OrderStrategyId>,
        _label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
    ) -> OrderStrategyId {
        self.file_exit_leg(symbol, joins, side, qty, order)
    }

    /// The backtest's rebalance (`crate::engine::sim_broker::rebalance`'s module doc): the strategy's verb through
    /// the order seam, a strategy file's `BrokerVTableAbi::rebalance` included. Each leg is recorded under its
    /// symbol's name (an id past the universe under its words, an outside name's text, which the law refuses as
    /// undeclared).
    fn rebalance(
        &mut self,
        label: &str,
        legs: &[(SymbolId, f64)],
        options: vike_model::RebalanceOptions,
    ) -> OrderStrategyId {
        let legs = legs.iter().map(|&(id, weight)| {
            let leg = vike_marketdata::Symbol::new(&self.id_text(id));
            vike_model::RebalanceLeg { leg, weight }
        });
        let legs = legs.collect();
        let request =
            vike_model::RebalanceRequest { label: label.to_string(), legs, options, id: None };
        OrderBrokerSimulator::rebalance(self, request)
    }

    /// Refused as an order refused at its intake is: in [`Self::dropped`] under the strategy's own `error` (its id and
    /// figures, so a report counts each refusal by what it was, a size under one lot included), and `Denied`
    /// (`RefusalOrderDenial::StrategyRefused`) with that `error` under the id it answers before the next bar.
    fn deny(
        &mut self,
        symbol: SymbolId,
        _label: &str,
        qty: f64,
        error: vike_errors::ErrorCode,
    ) -> OrderStrategyId {
        let id = self.mint_id();
        let key = self.key_of(id);
        let Some(si) = self.order_si_of(symbol) else {
            self.refuse_unheld(symbol, key, qty);
            return id;
        };
        push_refused(
            self.drop_clock(),
            &mut self.dropped_at,
            &mut self.dropped,
            &self.symbols[si],
            error,
            qty,
        );
        self.refused_as(key, RefusalOrderDenial::StrategyRefused, Some(error));
        id
    }
    /// Recorded at `OrderBroker::now` (a bar step's at its close, where it decided), under the symbol's name.
    /// An id past the universe is refused (decision 0318: a strategy forecasts only a symbol of its universe):
    /// nothing recorded, said at `warn!` once per name in words naming its text. Nothing else moves.
    fn publish_forecast(&mut self, symbol: SymbolId, forecast: vike_model::Forecast) {
        let Some(si) = self.id_si(symbol) else { return self.refuse_forecast(symbol) };
        let symbol = self.symbols[si].clone();
        let timestamp = OrderBroker::now(self);
        self.forecasts.push(vike_model::ForecastRow { timestamp, symbol, forecast });
    }

    fn place_at_close(
        &mut self,
        symbol: SymbolId,
        _label: &str,
        side: i32,
        qty: f64,
        reduce_only: bool,
    ) -> OrderStrategyId {
        self.file_at_close(symbol, side, qty, reduce_only)
    }

    /// The fill the strategy lab measured for this close (set A's fills-a-day rows, 1958 and 1192, on
    /// their list-a since `level` is the fill's exact decimal price: P5.1, 2026-11-13): a
    /// trailing order activated at `level`, which `InBarRules::trail_from_fill` judges from the walk,
    /// with a vanishing trail. The order-terms rule refuses a trail of zero (no venue takes one);
    /// `f64::MIN_POSITIVE` is absorbed exactly by every price's subtraction, so the walk fires it as
    /// a zero trail would.
    fn place_close_from_fill(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        level: f64,
    ) -> OrderStrategyId {
        let order = OrderPlacement::Trailing { trail: f64::MIN_POSITIVE, activation: Some(level) };
        self.place(symbol, label, side, qty, order, true)
    }

    /// `InBarRules::reduce_only_at_fill`, the reference's backtest-only rule.
    fn rests_reduce_only_while_flat(&self) -> bool {
        self.in_bar.rules.reduce_only_at_fill
    }
    fn position(&self, symbol: SymbolId) -> f64 {
        self.id_si(symbol).map_or(0.0, |si| self.position_of_slot(si))
    }

    fn price(&self, symbol: SymbolId) -> f64 {
        self.id_si(symbol).map_or(0.0, |si| self.symbol[si].price)
    }

    fn equity(&self) -> f64 {
        self.equity_now()
    }

    /// The slot's closed bars: up to & including the current step, none before a bar run's first close; on a tick
    /// run the series is already its closed part (`StrategyEngine::run_ticks`), which no index cuts. One bounds
    /// check: `bars` is indexed like `symbols`, so a slot past it is an id past the universe.
    fn bars(&self, symbol: SymbolId) -> &[Bar] {
        let Some(series) = self.bars.get(self.slot_of(symbol.index())) else { return &[] };
        let series: &[Bar] = series;
        &series[..self.closed_bars().min(series.len())]
    }

    /// Live's answer (`vike_core`'s `step_mount_hook_any`: the mount's own closed bars less one, saturating), so `0`
    /// before the first close too: on a bar run the step's index, on a tick run the own series' closed bars
    /// (`StrategyEngine::run_ticks`).
    fn index(&self) -> usize {
        let own = self.bars.get(self.own_slot());
        own.map_or(0, |series| self.closed_bars().min(series.len())).saturating_sub(1)
    }

    /// The engine's clock, except in a bar step's `on_bar` and `on_bar_step` (`Self::deciding`): there the bar's
    /// CLOSE, where the step decides (decision 0271) and its orders are judged (`OrderBrokerSimulator::judge_now`, the
    /// clock staying the open), or its open in a run that states no bar length (`Inputs::bar_ms`). Read off the step's
    /// bar, not the clock, so a hook that is no decision and forgets to clear the flag answers the close at the open
    /// (`tests/laws/now_per_hook.rs`). A fill's hook (a fill under delivery, `InBar::delivering`) is no decision, so the
    /// delivery pays nothing to clear the flag.
    fn now(&self) -> i64 {
        if self.deciding && self.in_bar.delivering().is_none() {
            let open = self.bars.first().and_then(|s| s.get(self.step));
            self.inputs.close_of(open.map_or(self.now, |b| b.timestamp))
        } else {
            self.now
        }
    }

    /// The run's trading status (decision 0305): the schedule's point the clock last passed
    /// (`StrategyEngine::advance_trading_status`), `Active` with none; one account, so every symbol answers
    /// it. A portfolio mount reads its own, the run's folded with its budget latch
    /// (`OrderBrokerSimulator::mount_trading_status`). The value `on_trading_status` last told.
    fn trading_status(&self, _symbol: Option<SymbolId>) -> vike_model::TradingStatus {
        self.mount_trading_status(self.mount)
    }

    /// The cap `leverage_refusal` holds the current mount to (a portfolio mount's budget's, else the run's
    /// `StrategyEngineConfig::max_mount_leverage`), as the judge reads it, and the leverage the run's gate margins
    /// at (one over its engine-wide initial margin rate, `leverage` mapped to `1/L` when only that is given; the
    /// clamp's own `leverage` when `clamp_to_leverage` mounts no gate; none when the run margins nothing). Read
    /// only, and answered on demand: nothing per bar.
    fn leverage_ceiling(&self) -> vike_model::LeverageCeiling {
        let cap = self.mount_leverage_figure();
        let account = match &self.risk_gate {
            Some(gate) => {
                vike_model::LeverageCeiling::margined_at(gate.limits.initial_margin_requirement)
            }
            None if self.clamp_to_leverage => self.leverage,
            None => None,
        };
        vike_model::LeverageCeiling { mount: vike_risk::mount_leverage_cap(cap), account }
    }

    /// Answered from the replayed L2 book with EXACTLY the law the fill path uses
    /// ([`vike_model::ContractValue::taker_price`] at the symbol's value: the walk's VWAP on a linear
    /// contract, its harmonic average on an inverse one) — so a strategy that gates on this read and
    /// then submits that size gets the fill it was quoted, and the two can never drift apart into a
    /// live-vs-backtest divergence.
    ///
    /// `None` on every book-less path (bar engine, vector kernel, tick replay with no `Tick::Book`
    /// series, unknown symbol) and whenever displayed depth cannot cover `qty`.
    fn quote_vwap(&self, symbol: SymbolId, side: i32, qty: f64) -> Option<f64> {
        let si = self.id_si(symbol)?;
        self.value_of_index(si).taker_price(self.book_at(si)?, side, qty, None)
    }

    /// Displayed size at `limit_px` or better, straight off the replayed book. `0.0` on every
    /// book-less path and for an unknown symbol — which correctly sizes a depth-sizing strategy
    /// down to no trade rather than to an imaginary one.
    fn depth_within_price(&self, symbol: SymbolId, side: i32, limit_px: f64) -> f64 {
        let Some(si) = self.id_si(symbol) else { return 0.0 };
        self.book_at(si).map_or(0.0, |b| b.quantity_for_price(side, limit_px))
    }

    /// The grid this broker's pre-trade gate holds `symbol` to (`OrderBrokerSimulator::gate_grid`), with the tick a strategy reads by the owner's precedence of
    /// 2026-11-19 (`OrderBrokerSimulator::strategy_tick`): the stated `risk_limits` tick, the dated
    /// properties record's, then the symbol's CURRENT kept row's (`StrategyEngineConfig::kept_ticks`).
    /// `None` when nothing is known, or for an unknown symbol.
    fn instrument_grid(&self, symbol: SymbolId) -> Option<vike_model::Grid> {
        self.instrument_grid_of_slot(self.slot_of(symbol.index()))
    }

    /// The value every ledger site of this run books `symbol` at (`OrderBrokerSimulator::value_of_index`).
    /// `None` for an unknown symbol.
    fn contract_value(&self, symbol: SymbolId) -> Option<vike_model::ContractValue> {
        self.value_by_si.get(self.slot_of(symbol.index())).copied()
    }

    /// The trading day `symbol`'s market keeps (`StrategyEngineConfig::market_days`, from the harness's kept rows);
    /// the UTC day for a symbol none was given for, or an unknown one.
    fn market_day(&self, symbol: SymbolId) -> vike_model::MarketDayKind {
        self.market_day_by_si.get(self.slot_of(symbol.index())).copied().unwrap_or_default()
    }

    /// The input's bars closed by now, from the run's as-of view (`StrategyEngineConfig::inputs`), by its place
    /// among the current mount's declared inputs.
    fn input_bars(&self, input: vike_model::InputId) -> &[Bar] {
        self.inputs.closed_bars(self.mount, input)
    }

    /// The input's whole series, to the run's last event (`StrategyEngineConfig::input_whole`; `None`
    /// when the run serves none).
    fn input_whole(&self, input: vike_model::InputId) -> Option<&[Bar]> {
        self.inputs.whole_bars(self.mount, input)
    }

    /// The perp-metrics input's rows seen by now (`now >= ts`), from the run's as-of view, by its place among the
    /// current mount's declared inputs.
    fn perp_metrics(&self, input: vike_model::InputId) -> &[vike_marketdata::PerpMetric] {
        self.inputs.seen_perp_metrics(self.mount, input)
    }

    /// The rows of `symbol`'s own perp seen by now (`now >= ts`), from the run's as-of view, when the current mount's
    /// strategy declared the short form `perp_metrics`: by the symbol's run slot, filed once when the run was built.
    fn perp_metrics_of(&self, symbol: SymbolId) -> &[vike_marketdata::PerpMetric] {
        self.inputs.seen_perp_metrics_of(self.mount, self.slot_of(symbol.index()))
    }

    /// Every history read is a prefix of a series fixed at construction: `bars` of the run's `Rc` series
    /// (cut at the step), the inputs of the series the view sorted (`InputView`'s module doc: only how many
    /// bars have closed moves), and the closed rows of a ledger that only appends
    /// (`vike_trade_ledger::TradeClosedLedger::apply`).
    fn history_only_grows(&self) -> bool {
        true
    }

    /// The engine's own closed-trade ledger, which it keeps on every run (`StrategyEngineConfig::closed_trades`
    /// arms only its report); a portfolio run's mount's own (`mounts.rs`), as a live mount's.
    fn closed_trades(&self) -> Option<&[vike_model::TradeClosedRow]> {
        match self.mounts.get(self.mount) {
            Some(m) => Some(m.closed.rows()),
            None => Some(self.closed_trades.rows()),
        }
    }
}

/// The request type the resting order `o` states, the type a modify's prices land on
/// (`vike_model::modified_prices`, the core's law for every kind): a trigger kind as itself, an auction order
/// with a price as a limit and one without as a market, a market-on-close as a market, a limit-on-close as a limit.
pub(super) fn order_type_of(o: &OrderResting) -> OrderType {
    match o.kind {
        OrderKind::Market | OrderKind::MarketClose => OrderType::Market,
        OrderKind::Limit | OrderKind::LimitClose => OrderType::Limit,
        OrderKind::AuctionOpen | OrderKind::AuctionClose if o.price.is_some() => OrderType::Limit,
        OrderKind::AuctionOpen | OrderKind::AuctionClose => OrderType::Market,
        OrderKind::MarketToLimit | OrderKind::AuctionOpenToLimit => OrderType::MarketToLimit,
        OrderKind::Stop => OrderType::Stop,
        OrderKind::StopLimit => OrderType::StopLimit,
        OrderKind::TakeProfit => OrderType::TakeProfit,
        OrderKind::Trailing => OrderType::Trailing,
        OrderKind::TrailingLimit => OrderType::TrailingLimit,
        OrderKind::TrailingTakeProfit => OrderType::TrailingTakeProfit,
    }
}

/// The limit and the trigger of the resting order `o`, as an order request states them: a trigger kind's
/// `price` is its trigger and `limit` its limit, every other kind's one price its limit.
pub(super) fn limit_and_trigger(o: &OrderResting) -> (Option<f64>, Option<f64>) {
    if order_type_of(o).is_trigger() { (o.limit, o.price) } else { (o.price, None) }
}

/// A modify by id of the resting (or held) order `o`, in place: its size, then its prices where
/// `vike_model::modified_prices` puts them on its request type ([`order_type_of`]): a trigger kind's trigger
/// in `price` and its limit in `limit`, every other kind's limit in `price`; a trailing kind takes neither.
/// A held OTO child's gate `terms` follow, so it is judged as modified when it arms.
fn modify_order(
    o: &mut OrderResting,
    terms: Option<&mut SizingGateTerms>,
    new_qty: Option<f64>,
    new_price: Option<f64>,
    new_trigger: Option<f64>,
) {
    if let Some(q) = new_qty {
        o.size = q;
    }
    let order_type = order_type_of(o);
    let (limit, trigger) = vike_model::modified_prices(&order_type, new_price, new_trigger);
    if order_type.is_trigger() {
        o.price = trigger.or(o.price);
        o.limit = limit.or(o.limit);
    } else {
        o.price = limit.or(o.price);
    }
    if let Some(t) = terms {
        t.price = limit.or(t.price);
        t.trigger = trigger.or(t.trigger);
    }
}

/// **The one per-order as-sent walk** (`cash_refusal` sums the sells in flight in a pass of its own): the order `qid`
/// of slot `si` (`out`, as its book holds it, or `None`) as the venue will hold it once `actions` (the latency model's
/// in flight, in the order sent) land: an order pushed taken, every modify applied, `None` once its cancel lands; with
/// `mass` (the mount leverage cap's view, never a maker law's quote) a mass cancel of its slot too. An order no id
/// names (`qid` 0) is reached by a mass cancel alone.
pub(super) fn as_sent<'a>(
    actions: impl IntoIterator<Item = &'a vike_fills::latency::LatencyModelInFlightAction>,
    si: usize,
    qid: u64,
    mut out: Option<OrderResting>,
    mass: bool,
) -> Option<OrderResting> {
    use vike_fills::latency::LatencyModelInFlightAction as A;
    let named = |s: usize, q: u64| s == si && qid != 0 && q == qid;
    for a in actions {
        match a {
            A::Push { si: s, order } if named(*s, order.qid) => out = Some(order.clone()),
            A::ModifyQueueId { si: s, qid: q, new_qty, new_price, new_trigger }
                if named(*s, *q) =>
            {
                if let Some(o) = out.as_mut() {
                    modify_order(o, None, *new_qty, *new_price, *new_trigger);
                }
            }
            A::CancelQueueId { si: s, qid: q } if named(*s, *q) => out = None,
            A::CancelAll { si: s } if mass && *s == si => out = None,
            _ => {}
        }
    }
    out
}

/// The terms the pre-trade gate judges the order `o` by, as [`OrderBroker::place`] and an order
/// list's leg (`groups.rs`'s `gate_terms`) are judged at their placing: a stop's one price is its
/// trigger, a stop-limit's and a take-profit's limit their `limit`, a trailing order a `Stop` with no
/// price; a market order has none. The seam places no other kind.
pub(super) fn seam_gate_terms(o: &OrderResting) -> SizingGateTerms {
    let (order_type, price, trigger) = match o.kind {
        OrderKind::Limit => (OrderType::Limit, o.price, None),
        OrderKind::Stop => (OrderType::Stop, None, o.price),
        OrderKind::StopLimit => (OrderType::StopLimit, o.limit, o.price),
        OrderKind::TakeProfit => (OrderType::TakeProfit, o.limit, o.price),
        OrderKind::Trailing => (OrderType::Stop, None, None),
        _ => (OrderType::Market, None, None),
    };
    SizingGateTerms { order_type, price, trigger }
}

/// The `ModifyDenied` of a modify the pre-trade gate or a spot cash rule refused by `refusal`: its denial, and the
/// error live's `Engine` sends on the `OrderModifyRejected` (`publish_modify_risk`: the engine's `ModifyRisk` around
/// the refusal, figures and all). Cold: a refusal.
#[cold]
#[inline(never)]
fn modify_risk_denied(refusal: vike_risk::RefusalExecutionRisk) -> OrderEventKind {
    let denial = refusal.denial();
    let refusal = vike_execution::execution_engine::RefusalExecutionOrder::ModifyRisk { refusal };
    OrderEventKind::ModifyDenied {
        error: vike_errors::NestedError::new(refusal.error_code()),
        denial,
    }
}

impl OrderBrokerSimulator {
    /// The STRATEGY's view of slot `si`'s position: the response-latency shadow while the opt-in latency
    /// gate is armed (see `OrderBrokerSimulator::shadow_pos`), exchange truth otherwise — and `shadow_pos`
    /// is EMPTY on every path but an armed `run_ticks`, so this is the frozen line verbatim there.
    /// `position_of` is the un-shadowed read for anything that needs the exchange's own state.
    fn position_of_slot(&self, si: usize) -> f64 {
        if !self.shadow_pos.is_empty() {
            return self.shadow_pos[si];
        }
        self.symbol[si].pos.size
    }

    fn average_price_of_slot(&self, si: usize) -> f64 {
        let pos = self.symbol[si].pos;
        if pos.size == 0.0 { 0.0 } else { pos.average_price }
    }

    /// How many bars of each series have closed: the step index and one, `0` while the `index` field holds a bar
    /// run's `usize::MAX` (before its first step's fills, `StrategyEngine::run`), which wraps to it; `usize::MAX` on a
    /// tick run (`index` is `usize::MAX - 1` there), whose series are their closed parts already.
    pub(super) fn closed_bars(&self) -> usize {
        self.index.wrapping_add(1)
    }

    /// The gate's grid of slot `si` (`OrderBrokerSimulator::gate_grid`) with the tick a strategy reads
    /// (`OrderBrokerSimulator::strategy_tick`, the owner's precedence of 2026-11-19, the current kept
    /// row's tick last). `None` when nothing is known, or for an unknown slot.
    fn instrument_grid_of_slot(&self, si: usize) -> Option<vike_model::Grid> {
        self.symbols.get(si)?;
        let gate = self.gate_grid(si);
        let tick_size = self.strategy_tick(si, gate);
        let none =
            vike_model::Grid { tick_size: None, lot_size: None, min_notional: None, min_qty: None };
        super::lookups::grid_stating_any(vike_model::Grid { tick_size, ..gate.unwrap_or(none) })
    }

    /// [`OrderBroker::modify`]'s body, at once or when its in-flight action lands: `modify_order` on the
    /// order `qid`, resting or held. Under the opt-in queue model a modify UP of a resting order is a
    /// new order at the back of the queue, as on every real venue: it takes a new identity, which its
    /// id (`OrderResting::strategy_id` rides it; `Self::order_ids` is moved), its fees so far, its place among the
    /// maker law's quotes and the
    /// in-bar rules' facts on it (the exit it is a leg of, whether it meets this bar's close: `InBar::follow`)
    /// follow. A group leg keeps its handle-keyed identity, and with it its place. An order not on the book by
    /// then is not reached. Judged before it is sent ([`OrderBroker::modify`]), never here.
    pub(crate) fn modify_queue_id(
        &mut self,
        si: usize,
        qid: u64,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger: Option<f64>,
    ) {
        if let Some(k) = self.symbol[si].pending.iter().position(|o| o.qid == qid) {
            // a new trigger goes on the grid as a placed one does (`Self::triggers_on_grid`)
            let tick = new_price.or(new_trigger).and_then(|_| self.tick_of(si));
            let o = &mut self.symbol[si].pending[k];
            let up = new_qty.is_some_and(|q| q > o.size);
            modify_order(o, None, new_qty, new_price, new_trigger);
            vike_risk::working_trigger_on_grid(o, tick);
            if up && self.queue_model && qid < GROUP_QUEUE_ID {
                let fresh = self.next_queue_id();
                self.symbol[si].pending[k].qid = fresh;
                // the same order at the venue: its id names it under its new identity
                if let Some(key) = self.symbol[si].pending[k].strategy_id
                    && let Some(at) = self.order_ids.get_mut(&key)
                {
                    at.1 = fresh;
                }
                if let Some(fees) = self.order_commissions.swap_remove(&qid) {
                    self.order_commissions.insert(fresh, fees);
                }
                if let Some(quote) = self.symbol[si].quotes.iter_mut().find(|(q, _)| *q == qid) {
                    quote.0 = fresh;
                }
                self.in_bar.follow(qid, fresh);
            }
        } else if let Some((terms, o)) = self.parked_leg_mut(qid) {
            modify_order(o, Some(terms), new_qty, new_price, new_trigger);
        }
    }

    /// [`OrderBroker::cancel`]'s body, at once or when its in-flight action lands: the order `qid` off
    /// the book (a group leg with the held children only it could arm), its fees forgotten, and its
    /// end filed under its id when one names it (an emulated order's child files none). An order not on
    /// the book by then (it filled while the cancel was in flight, or a latency model delivered the cancel
    /// ahead of it) is not reached.
    /// Its end is `Canceled` by the user (`CancelCause::User`), as a paper venue answers every cancel the node sends:
    /// the strategy's, a portfolio mount's latch (`mounts.rs`), the not-active policy's (`trading_status.rs`).
    pub(crate) fn cancel_queue_id(&mut self, si: usize, qid: u64) {
        if !self.leg_rests(si, qid) {
            return;
        }
        if let Some(key) = self.resting_order(si, qid).and_then(|o| o.strategy_id) {
            self.seam_filled.retain(|&(k, _)| k != key);
            let kind = OrderEventKind::Canceled {
                cause: vike_model::events::CancelCause::User,
                error: None,
            };
            self.file_event(key, kind);
            self.unfile_order(key);
        }
        if qid >= GROUP_QUEUE_ID {
            self.cancel_group_leg(si, &leg_handle(qid), false);
        } else {
            self.symbol[si].pending.retain(|o| o.qid != qid);
        }
        self.order_commissions.swap_remove(&qid);
    }

    /// The order `qid` on `symbols[si]` as the account sees it: on the book, or still in flight under
    /// the opt-in latency model, every modify and cancel of it still in flight applied in the order it
    /// was sent ([`as_sent`]). `None` for an order no venue holds (a held OTO child, judged when it arms) or one
    /// resting nowhere.
    pub(super) fn seam_order_out(&self, si: usize, qid: u64) -> Option<OrderResting> {
        self.order_out(si, qid, false)
    }

    /// [`Self::seam_order_out`] as the mount leverage cap counts it (`mount_leverage.rs`'s "As sent"): a mass cancel
    /// of its slot still in flight ends it too, but a maker law's quote, which a mass cancel spares.
    pub(super) fn leverage_order_out(&self, si: usize, qid: u64) -> Option<OrderResting> {
        self.order_out(si, qid, !self.is_quote(si, qid))
    }

    /// The order `qid` on `symbols[si]`'s book through [`as_sent`], a mass cancel ending it with `mass`.
    fn order_out(&self, si: usize, qid: u64, mass: bool) -> Option<OrderResting> {
        let out = self.symbol[si].pending.iter().find(|o| o.qid == qid).cloned();
        as_sent(self.latency.iter().flat_map(|g| &g.queue).map(|f| &f.action), si, qid, out, mass)
    }

    /// [`Self::seam_order_out`] with no copy where nothing in flight can move the order: with no latency gate it is the
    /// one in `pending`, borrowed.
    fn seam_order(&self, si: usize, qid: u64) -> Option<Cow<'_, OrderResting>> {
        if self.latency.is_none() {
            return self.symbol[si].pending.iter().find(|o| o.qid == qid).map(Cow::Borrowed);
        }
        self.seam_order_out(si, qid).map(Cow::Owned)
    }

    /// Stamp `fill`, made by the order `o`, with the ids it names: its order's, the key it was placed under through
    /// [`OrderBroker`] (`OrderResting::strategy_id`, one field read), `None` for every other order; and, for a
    /// rebalance's child, its rebalance's. In a portfolio run an order no id names (an inherent verb's, the latch's
    /// flatten) names its mount's key with no id (`Self::mount_key`), so its fill reaches the mount that placed it.
    /// The ONE stamp every fill lane calls, or a strategy on the seam hears a fill that names no order.
    pub(crate) fn stamp_fill(&self, o: &OrderResting, fill: &mut Fill) {
        let key = match o.strategy_id {
            Some(key) => Some(key),
            // a qid is minted once per run, so it names one order and its mount whatever its symbol
            None if self.is_mounted() => Some(Self::mount_key(Self::mount_of(o.qid), None)),
            None => None,
        };
        fill.order_strategy_id = key;
        fill.rebalance_strategy_id = key.and_then(|key| self.rebalance_of(key));
    }

    /// The rebalance the order `key` is a child of (`Self::rebalance_children`); `None` for every other order,
    /// one `is_empty` while no rebalance sent a child.
    fn rebalance_of(&self, key: OrderStrategyId) -> Option<OrderStrategyId> {
        self.rebalance_children
            .iter()
            .find(|(child, _)| *child == key)
            .map(|&(_, rebalance)| rebalance)
    }

    /// File the order `key` placed through the seam: it rests on `symbols[si]` as `qid`, the order carrying `key`
    /// (`OrderResting::strategy_id`, stamped where it is built).
    pub(super) fn file_order(&mut self, key: OrderStrategyId, si: usize, qid: u64) {
        self.order_ids.insert(key, (si, qid));
    }

    /// Forget the order `key` (its end is filed by the caller first): out of `Self::order_ids` and, a rebalance's
    /// child, out of `Self::rebalance_children`.
    pub(super) fn unfile_order(&mut self, key: OrderStrategyId) {
        self.order_ids.shift_remove(&key);
        if !self.rebalance_children.is_empty() {
            self.rebalance_children.retain(|&(child, _)| child != key);
        }
    }

    /// Forget every order whose order rests nowhere any more (filled, cancelled, dropped), before a new
    /// one is filed, so the map holds the live orders and what was placed since, and file each
    /// order's end ([`Self::ended_seam_orders`]), a quote's of the maker law included (its entry in
    /// `OrderBrokerSimulatorSymbolState::quotes` goes with it), but an emulated order's child's. Not while a fill is
    /// delivered: an order that triggered beside that fill rests nowhere either, and its own fill,
    /// still to come in the same pass, must name its id.
    pub(super) fn forget_ended_orders(&mut self) {
        // nothing filed, nothing parented: nothing to forget (a quote is a filed order's, so none rests either)
        if self.in_bar.delivering().is_some()
            || (self.order_ids.is_empty() && self.seam_parents.is_empty())
        {
            return;
        }
        let mut gone: Vec<OrderStrategyId> = self
            .order_ids
            .iter()
            .filter(|(_, (si, qid))| !self.leg_lives(*si, *qid))
            .map(|(&key, _)| key)
            .collect();
        // the emulated book works the mounted symbol alone (`OrderBroker::place`)
        let emulated = &self.symbol[Self::HFT_SI].emulated;
        gone.extend(self.seam_parents.iter().filter(|key| !emulated.contains_key(*key)));
        for key in gone {
            self.seam_parents.retain(|&k| k != key);
            // `Some(capped)` for an order a fill named or the volume cap ended (`seam_filled`'s flag)
            let noted = self.seam_filled.iter().position(|&(k, _)| k == key);
            let noted = noted.map(|at| self.seam_filled.swap_remove(at).1);
            let kind = match noted {
                Some(true) => OrderEventKind::Canceled {
                    cause: vike_model::events::CancelCause::VolumeCap,
                    error: None,
                },
                Some(false) => OrderEventKind::Filled,
                // the simulator, the run's venue, ended it and says nothing more
                None => OrderEventKind::Canceled {
                    cause: vike_model::events::CancelCause::Venue,
                    error: None,
                },
            };
            // a child's fills reach its parent's law and the strategy under the parent's id: it files none
            self.file_event(key, kind);
            self.unfile_order(key);
        }
        // a scan to the next symbol holding a quote: an indexed loop over every symbol spilled its index with an edit
        // in other crates, +1 instr a symbol a call (F0 2026-12-22, `folio-sim 10000 100` +466 instr a bar)
        let mut from = 0;
        while let Some(at) = self.symbol[from..].iter().position(|st| !st.quotes.is_empty()) {
            let si = from + at;
            let quotes = std::mem::take(&mut self.symbol[si].quotes);
            let lives = |(q, _): &(u64, OrderStrategyId)| self.leg_lives(si, *q);
            self.symbol[si].quotes = quotes.into_iter().filter(lives).collect();
            from = si + 1;
        }
    }

    /// Whether the order `qid` of `symbols[si]` is a quote of the maker law (`OrderBrokerSimulatorSymbolState::quotes`).
    /// One `is_empty` for every run that places none.
    pub(crate) fn is_quote(&self, si: usize, qid: u64) -> bool {
        let quotes = &self.symbol[si].quotes;
        !quotes.is_empty() && quotes.iter().any(|(q, _)| *q == qid)
    }

    /// Whether a quote of the maker law rests on `symbols[si]`'s book.
    pub(crate) fn rests_a_quote(&self, si: usize) -> bool {
        let st = &self.symbol[si];
        !st.quotes.is_empty() && st.pending.iter().any(|o| self.is_quote(si, o.qid))
    }

    /// Whether any order but a quote of the maker law rests on `symbols[si]`'s book.
    pub(crate) fn rests_beside_quotes(&self, si: usize) -> bool {
        self.symbol[si].pending.iter().any(|o| !self.is_quote(si, o.qid))
    }

    /// The quotes resting on `symbols[si]`'s book, `(key, qid)` in book order: what the maker law's
    /// pass visits (`StrategyEngine::fill_tagged`).
    pub(crate) fn resting_quotes(&self, si: usize) -> Vec<(OrderStrategyId, u64)> {
        let st = &self.symbol[si];
        st.pending
            .iter()
            .filter_map(|o| st.quotes.iter().find(|(q, _)| *q == o.qid))
            .map(|&(qid, key)| (key, qid))
            .collect()
    }

    /// Where on `symbols[si]`'s book the quote the maker law's pass visits as `(key, qid)` rests NOW:
    /// `qid` while it rests, else where its order rests under the new identity a modify gave it since the pass
    /// began (one not in `seen`, the pass's snapshot), as an `on_fill` earlier in the pass may have raised it under
    /// the queue model. `None` once the key names no resting quote.
    pub(crate) fn quote_now(
        &self,
        si: usize,
        key: OrderStrategyId,
        qid: u64,
        seen: &[(OrderStrategyId, u64)],
    ) -> Option<usize> {
        let book = &self.symbol[si].pending;
        if let Some(k) = book.iter().position(|o| o.qid == qid) {
            return Some(k);
        }
        let (at, now) = *self.order_ids.get(&key)?;
        if at != si || seen.iter().any(|(_, q)| *q == now) || !self.is_quote(si, now) {
            return None;
        }
        book.iter().position(|o| o.qid == now)
    }

    /// `cancel_all`'s pull on `symbols[si]`: every resting order but the maker law's quotes, which
    /// only a cancel by id pulls.
    pub(crate) fn pull_book_orders(&mut self, si: usize) {
        if self.symbol[si].quotes.is_empty() {
            self.symbol[si].pending.clear();
            return;
        }
        let st = &mut self.symbol[si];
        let quotes = &st.quotes;
        st.pending.retain(|o| quotes.iter().any(|(q, _)| *q == o.qid));
    }

    /// Whether the run's venue shows a limit's visible size itself, so the full-size law fills it
    /// (`emulated.rs`'s route), rather than the emulation law.
    fn shows_itself(&self, side: i32, qty: f64, price: f64, display: f64) -> bool {
        let req = vike_model::OrderRequest {
            order_type: OrderType::Limit,
            price: Some(price),
            display_quantity: Some(display),
            ..self.parent_request(side, qty)
        };
        matches!(self.emulation_route(&req), Ok(None))
    }

    /// [`OrderBroker::place`]'s body, the order already keyed (`key`: the id the strategy holds, keyed with its
    /// mount, or an emulated order's child's, `emulated.rs`): the ONE lane every seam order takes, whatever its
    /// label (decision 0313's В3). Answers where it was filed, `(si, qid)`, or `None` for an order refused at its
    /// intake (heard `Denied` under `key`) or handed to the emulated book.
    pub(super) fn place_keyed(
        &mut self,
        key: OrderStrategyId,
        symbol: SymbolId,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
    ) -> Option<(usize, u64)> {
        if self.latched_drop(symbol, [key], qty) {
            return None; // a portfolio mount its loss budget latched (`mounts.rs`)
        }
        let Some(si) = self.order_si_of(symbol) else {
            self.refuse_unheld(symbol, key, qty);
            return None;
        };
        // An emulated order's child: its refusals below are reported by no end event (`file_event`).
        let child = super::emulated::is_child(key);
        let quote = child
            || (self.quotes_maker && !reduce_only && matches!(order, OrderPlacement::Limit { .. }));
        self.gate_denial = None;
        if self.is_resolved_index(si) {
            // a settled market takes nothing, unrecorded (`push_pending`)
            self.refused(key, RefusalOrderDenial::SymbolNotAdmitted);
            return None;
        }
        if self.releasing.is_some() {
            let why = RefusalBacktestOrder::SeamTakesNoRelease;
            drop_order!(self, &self.symbols[si], &why, qty, 0.0);
            self.refused(key, RefusalOrderDenial::BrokenTerms);
            return None;
        }
        // a peg, and a visible size the run's venue does not show itself, are the one emulation
        // law's (`emulated.rs`, decision 0275), on the mounted symbol; a shown one is the full-size
        // law, judged below
        // shortcut: a portfolio run refuses both, as an emulated child would mint under the mount of
        // whichever hook drives it; upgrade when the emulated book keys its parents by mount.
        let emulated = self.is_mounted()
            && match order {
                OrderPlacement::Pegged { .. } => true,
                OrderPlacement::Iceberg { price, display } => {
                    !self.shows_itself(side, qty, price, display)
                }
                _ => false,
            };
        if emulated {
            let why = RefusalBacktestOrder::PortfolioNoEmulation;
            drop_order!(self, &self.symbols[si], &why, qty, 0.0);
            self.refused(key, RefusalOrderDenial::BrokenTerms);
            return None;
        }
        match order {
            OrderPlacement::Pegged { .. } | OrderPlacement::Iceberg { .. }
                if si != Self::HFT_SI =>
            {
                let why = RefusalBacktestOrder::EmulationMountedSymbolOnly;
                drop_order!(self, &self.symbols[si], &why, qty, 0.0);
                self.refused(key, RefusalOrderDenial::BrokenTerms);
                return None;
            }
            OrderPlacement::Pegged { peg } => {
                self.place_emulated(key, qty, reduce_only, |b| b.arm_pegged(key, side, qty, peg));
                return None;
            }
            OrderPlacement::Iceberg { price, display }
                if !self.shows_itself(side, qty, price, display) =>
            {
                self.place_emulated(key, qty, reduce_only, |b| {
                    b.arm_display(key, side, qty, price, display)
                });
                return None;
            }
            _ => {}
        }
        // The request as live sends it (`OrderPlacement::request_terms`): its kind, its limit
        // (`price`), its trigger, its trail.
        let (order_type, price, trigger, trail) = order.request_terms();
        let kind = match order_type {
            OrderType::Limit => OrderKind::Limit,
            OrderType::Stop => OrderKind::Stop,
            OrderType::StopLimit => OrderKind::StopLimit,
            OrderType::TakeProfit => OrderKind::TakeProfit,
            OrderType::Trailing => OrderKind::Trailing,
            OrderType::Market => OrderKind::Market,
            other => unreachable!("`OrderPlacement::request_terms` states no {other:?} but a peg"),
        };
        // a refusal's words and error are made in `refuse_terms`, off this path: the common order carries no
        // `Option` of them through it (F0 of 2026-12-12)
        if let Some(why) =
            vike_model::order_terms_refusal(&order_type, price, trigger, trail, None, None, None)
        {
            self.refuse_terms(key, si, qty, &why, why.checked_error());
            return None;
        }
        if let OrderPlacement::Iceberg { display, .. } = order
            && let Some(why) = self.iceberg_refusal(qty, display)
        {
            self.refuse_terms(key, si, qty, &why, None);
            return None;
        }
        // The gate judges each kind as its inherent twin does; a trailing stop as a `Stop` with no
        // price (`rest_trailing`'s rule).
        let gate = match order {
            OrderPlacement::Trailing { .. } => (OrderType::Stop, None, None),
            _ => (order_type, price, trigger),
        };
        let mut size = qty;
        // judged at its fill alone under `InBarRules::reduce_only_at_fill`
        if reduce_only && !self.in_bar.rules.reduce_only_at_fill {
            // the mount leverage cap on the STATED size, before the clamp (`Self::leverage_drop`)
            if self.leverage_drop(si, (side, size, 0.0), gate.1.or(gate.2)) {
                let (denial, error) = self.taken_gate_denial(RefusalOrderDenial::Unstated);
                self.refused_as(key, denial, error);
                return None;
            }
            size = self.reduce_only_size(si, side, size);
            if size <= 0.0 {
                self.refused(key, RefusalOrderDenial::ReduceOnlyOvershoot);
                return None;
            }
        }
        let size = self.gate_order(si, side, size, 0.0, gate.0, gate.1, gate.2);
        if size <= 0.0 {
            let (denial, error) = self.taken_gate_denial(RefusalOrderDenial::Unstated);
            self.refused_as(key, denial, error);
            return None;
        }
        // A limit kind's one price is its limit; a stop's, a stop-limit's and an if-touched order's
        // `price` is their trigger and `limit` their limit; a trailing order's trigger its activation.
        let mut o = OrderResting::new(kind, side, size);
        o.reduce_only = reduce_only;
        match kind {
            OrderKind::Market | OrderKind::Limit => o.price = price,
            OrderKind::Trailing => {
                o.trail = trail;
                self.seed_trailing(si, &mut o, trigger);
            }
            _ => {
                o.price = trigger;
                o.limit = price;
            }
        }
        o.qid = self.next_queue_id();
        // the order names its id wherever it goes (in flight, renewed, a remainder): a fill reads it there
        o.strategy_id = Some(key);
        let qid = o.qid;
        // not for a child: its parent's book is out for the drive placing it, so every parent placed
        // through the seam would read as ended (`drive_emulated`)
        if !child {
            self.forget_ended_orders();
        }
        self.file_order(key, si, qid);
        if quote {
            self.symbol[si].quotes.push((qid, key));
        }
        self.push_pending(si, o);
        Some((si, qid))
    }

    /// A seam order `submit` hands to the emulated book (`emulated.rs`): filed under `key`, so its end
    /// reaches the strategy as any seam order's does (`Filled` once a fill named it, else `Canceled`);
    /// one the book refused is `Denied` in the denial it was dropped with. The book holds no reduce-only
    /// parent, so one is refused in words.
    fn place_emulated(
        &mut self,
        key: OrderStrategyId,
        qty: f64,
        reduce_only: bool,
        submit: impl FnOnce(&mut Self),
    ) {
        if reduce_only {
            let why = RefusalBacktestOrder::ReduceOnlyEmulationNone;
            drop_order!(self, &self.symbols[Self::HFT_SI], &why, qty, 0.0);
            return self.refused(key, RefusalOrderDenial::BrokenTerms);
        }
        let before = self.dropped.len();
        self.gate_denial = None;
        submit(self);
        if self.symbol[Self::HFT_SI].emulated.contains_key(&key) {
            if !self.seam_parents.contains(&key) {
                self.seam_parents.push(key);
            }
            return;
        }
        let settled = self.dropped.len() == before && self.is_resolved_index(Self::HFT_SI);
        let unrecorded = if settled {
            RefusalOrderDenial::SymbolNotAdmitted
        } else {
            RefusalOrderDenial::BrokenTerms
        };
        let (denial, error) = self.taken_gate_denial(unrecorded);
        self.refused_as(key, denial, error);
    }

    /// The order `key` on `symbols[si]` was refused for its terms (`place_keyed`): `Denied` with `error` (else
    /// `RefusalOrderDenial::BrokenTerms`' own), and its row in [`Self::dropped`] in `why`.
    #[cold]
    #[inline(never)]
    fn refuse_terms(
        &mut self,
        key: OrderStrategyId,
        si: usize,
        qty: f64,
        why: &dyn DropReason,
        error: Option<vike_errors::ErrorCode>,
    ) {
        self.refused_as(key, RefusalOrderDenial::BrokenTerms, error);
        drop_order!(self, &self.symbols[si], why, qty, 0.0);
    }

    /// File the event `kind` of the order `key`, heard before the strategy's next market hook under the id it
    /// holds (`key`, which a portfolio run's composite takes the mount back out of), and, for a rebalance's child,
    /// its rebalance's. An emulated order's child is never shown: it files none. Inline: the order's end
    /// (`forget_ended_orders`) files one per order, and out of line it cost the portfolio run +3.6 instr a step (F0
    /// of 2026-12-12).
    #[inline]
    pub(super) fn file_event(&mut self, key: OrderStrategyId, kind: OrderEventKind) {
        if super::emulated::is_child(key) {
            return;
        }
        self.seam_ended.push(OrderEvent {
            order_strategy_id: Some(key),
            rebalance_strategy_id: self.rebalance_of(key),
            kind,
        });
    }

    /// The order `key` was refused at its intake: its end is `Denied` in `denial`, its error the denial's own.
    #[cold]
    #[inline(never)]
    pub(super) fn refused(&mut self, key: OrderStrategyId, denial: RefusalOrderDenial) {
        self.refused_as(key, denial, None);
    }

    /// [`Self::refused`] with the refusal's own `error` when it has one, else the denial's, as live's drain hears a
    /// `DrainRefusal`.
    #[cold]
    #[inline(never)]
    pub(super) fn refused_as(
        &mut self,
        key: OrderStrategyId,
        denial: RefusalOrderDenial,
        error: Option<vike_errors::ErrorCode>,
    ) {
        let error = vike_errors::NestedError::new(error.unwrap_or_else(|| denial.error_code()));
        self.file_event(key, OrderEventKind::Denied { error, denial });
    }

    /// The denial and the error, figures and all, of the refusal the gate recorded for the order it just dropped
    /// ([`Self::gate_denial`]), taken, its code built here, where it is heard; `unrecorded` when it recorded none.
    fn taken_gate_denial(
        &mut self,
        unrecorded: RefusalOrderDenial,
    ) -> (RefusalOrderDenial, Option<vike_errors::ErrorCode>) {
        self.gate_denial.take().map_or((unrecorded, None), |why| (why.denial(), Some(why.code())))
    }

    /// A modify of the order `key` was refused (decision 0305): the order keeps its terms, and the strategy hears
    /// `kind` (`ModifyDenied` for the gate's typed refusal, `ModifyRejected` for any other) before its next
    /// market hook, as live sends it. NON-terminal: the id still names the order.
    pub(super) fn refused_modify(&mut self, key: OrderStrategyId, kind: OrderEventKind) {
        self.file_event(key, kind);
    }

    /// The order `key` named `symbol`, which the run (a portfolio run's mount) does not hold: refused at
    /// its intake, in words, never traded on another symbol.
    fn refuse_unheld(&mut self, symbol: SymbolId, key: OrderStrategyId, qty: f64) {
        let name = self.id_text(symbol);
        let symbol = vike_marketdata::Symbol::new(&name);
        let why = if self.is_mounted() {
            RefusalBacktestOrder::NotInMount { symbol }
        } else {
            RefusalBacktestOrder::NotInRun { symbol }
        };
        self.refused(key, RefusalOrderDenial::UndeclaredSymbol);
        drop_order!(self, &name, &why, qty, 0.0);
    }

    /// The ends of the orders placed through [`OrderBroker`] since the last call, as live sends them
    /// (`vike_model::Strategy::on_order_event`, decision 0269's wave 3), each under its order's id: `Filled` for one
    /// a fill named, `Canceled` for one the strategy cancelled or the engine ended without a fill (a reduce-only
    /// order with nothing left to reduce, an entry the cash gate or the margin model refused at its
    /// fill, a list's sibling, a quote of the maker law the grid gated at its touch), `Denied` for one
    /// refused at its intake. Both run loops deliver them (`StrategyEngine::deliver_order_ends`) after
    /// the event's fills and before the strategy's next market hook, never while a fill is delivered.
    /// Empty, and nothing allocated, for every run that places none; empty with the buffer left in place when
    /// nothing ended, so the next end fills the buffer [`Self::keep_ends_buffer`] handed back.
    pub(crate) fn ended_seam_orders(&mut self) -> Vec<OrderEvent> {
        if self.seam_quiet() {
            return Vec::new();
        }
        self.forget_ended_orders();
        if self.seam_ended.is_empty() {
            return Vec::new();
        }
        std::mem::take(&mut self.seam_ended)
    }

    /// A heard batch's buffer back, cleared, so the next end files into it instead of a new allocation; a batch
    /// whose hooks ended an order meanwhile leaves that end's buffer where it is.
    pub(crate) fn keep_ends_buffer(&mut self, mut ends: Vec<OrderEvent>) {
        if self.seam_ended.is_empty() {
            ends.clear();
            self.seam_ended = ends;
        }
    }

    /// Whether no order placed through [`OrderBroker`] is filed, ended unheard or worked as an emulated parent: the
    /// one test a market hook pays while none is (`StrategyEngine::deliver_order_ends`).
    #[inline(always)]
    pub(crate) fn seam_quiet(&self) -> bool {
        self.order_ids.is_empty() && self.seam_ended.is_empty() && self.seam_parents.is_empty()
    }

    /// The volume cap ended what was left of the order `key` (`StrategyEngine::volume_clamp`): its end says so,
    /// `Canceled` in `vike_fills::fill_resolution::VOLUME_CAP_REASON`'s words, never `Filled` for an order a part of
    /// which never filled (the paper book ends it alike).
    pub(crate) fn note_volume_capped(&mut self, key: OrderStrategyId) {
        match self.seam_filled.iter_mut().find(|(k, _)| *k == key) {
            Some((_, capped)) => *capped = true,
            None => self.seam_filled.push((key, true)),
        }
    }

    /// A fill naming the order `key` was made (delivered at once, or held by the latency model's response leg):
    /// the order's end says `Filled`. `inline(never)`: inlined into `StrategyEngine::deliver_fill`, its order-id lookup
    /// went out of line instead (+2 instructions a fill, F0 2026-12-07).
    #[inline(never)]
    pub(crate) fn note_seam_fill(&mut self, key: OrderStrategyId) {
        let filed = self.order_ids.contains_key(&key) || self.seam_parents.contains(&key);
        if filed && !self.seam_filled.iter().any(|&(k, _)| k == key) {
            self.seam_filled.push((key, false));
        }
    }
}

#[cfg(test)]
#[path = "traits_tests.rs"]
mod traits_tests;
