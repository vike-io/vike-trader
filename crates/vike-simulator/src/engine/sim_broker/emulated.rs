//! The EMULATED orders, the simulator's half (decision 0275): a `pegged` order or a limit with a visible
//! size that the run's venue does not hold, worked through ONE plain limit at a time by the SAME
//! law the live core runs (`vike_execution::emulated`). The core's half is `crates/vike-core/src/runtime/cold/emulated.rs`.
//!
//! * **Accept** (the order seam's `place` of an `OrderPlacement::Pegged`, or of an `OrderPlacement::Iceberg` the
//!   venue does not show, on the mounted symbol: [`OrderBrokerSimulator::arm_pegged`],
//!   [`OrderBrokerSimulator::arm_display`], the twins of the live core's `LiveBroker` verbs). The route is
//!   `vike_venues::emulation_of` with the run's venue (`StrategyEngineConfig::default_venue`; none is an id off the
//!   roster): a visible size the venue shows itself is the seam's full-size law; a peg is always emulated, the
//!   simulator holding no pegged law; where no emulation exists the row's refusal stands. An emulated parent is
//!   judged by the order-terms and display rules and its law's own terms, then by the pre-trade gate WHOLE (the
//!   core's `judge_whole`), every refusal in [`OrderBrokerSimulator::dropped`] in its words.
//! * **The book** is `OrderBrokerSimulatorSymbolState::emulated`, by the id the strategy holds for the parent, in
//!   accepted order: each parent holds its request, its law, what its children filled and what they told it since
//!   its last drive.
//! * **Drive** ([`OrderBrokerSimulator::drive_emulated`], both run loops, after an event's fills and BEFORE the
//!   strategy's hook): each law hears its children's fills first, then the event's ONE market hook, over a
//!   view of the broker ([`OrderBrokerLaw`]) whose `position("")` is the parent's own signed filled size
//!   (never the account's: the strategy's other orders are no progress of it). A law that places nothing more
//!   ends its parent once no child of it rests, and one that ends it unfilled says why in `dropped`: a chase
//!   on a bar run so ends in `vike_execution::emulated::BAR_RUN_REFUSAL`'s words; an iceberg runs on bars.
//! * **Children** are plain limits placed through the seam's one lane (`OrderBrokerSimulator::place_keyed`), each
//!   under a fresh id the LAW's broker context returns from `place` ([`child_key`]: the parent's id and the
//!   child's count, so no strategy id is spent on one and the strategy's ids stay the live core's), resting in
//!   `pending` as quotes of the maker law (`OrderBrokerSimulatorSymbolState::quotes`) on every run, whatever
//!   `StrategyEngineConfig::quotes_maker` says, so that law fills them on every lane, the queue model's
//!   included. A child's fill reaches its parent's law under the CHILD's id (the law's slot counts a fill naming
//!   its child alone), and the strategy under the PARENT's ([`OrderBrokerSimulator::hear_child_fill`]). A child is
//!   never shown: it fires no order event (`OrderBrokerSimulator::file_event`), so the law frees a child's slot by
//!   its fills (`vike_execution::emulated::OrderEmulationChildSlot::on_fill`) and the strategy hears no `Accepted`
//!   nor end of a child.
//! * **Cancel, modify.** `OrderBroker::cancel` of a parent's id pulls its child and ends it; an
//!   `OrderBroker::modify` of it is refused in the core's words (`vike_execution::emulated::modify_refusal`).
//!   A settled market ends every parent.
//! * **Ends** are the live core's (`end_emulated`): a law's end `Filled` when done, else `Canceled` by the node with
//!   the law's end as its error (`vike_execution::execution_engine::law_ended`); an owner's cancel, the not-active policy's
//!   included, `Canceled` by its user. A settled market's end has no core twin: it ends as the venue's.
//!
//! One difference from the core is stated, not hidden: the core works a parent at its drain-loop boundary,
//! after the hook that sent it, and re-prices once per drained batch; here a parent sent in a hook first
//! works on the NEXT event, and every event is its own batch.

use vike_execution::emulated::{
    ADOPTION_DEADLINE_MS, DONE_EPS, OrderEmulationEnded, OrderEmulationLaw, modify_refusal,
};
use vike_marketdata::{Bar, L2Book, TickQuote, TickTrade};
use vike_model::{
    AccountTier, Fill, OrderBroker, OrderEventKind, OrderListLeg, OrderPeg, OrderPlacement,
    OrderRequest, OrderStrategyId, OrderType, RefusalBacktestOrder, SymbolId,
};
use vike_venues::OrderEmulationKind;

use super::state::OrderBrokerSimulator;
use crate::refusals::{Refused, drop_order};

/// The bit an emulated order's child's key carries: no key a strategy's order is filed by has it (an id of a plain
/// run is below 2^40; emulation is refused in a portfolio run, whose keys carry bit 63 instead).
const CHILD_KEY: u64 = 1 << 62;
/// The bit the parent's id starts at in a child's key: 2^24 children a parent.
const CHILD_PARENT_SHIFT: u32 = 24;

/// The key of the `n`-th child (from 1) of the parent `parent`: an integer the parent's id can be read back out
/// of ([`parent_of_child`]), so a late fill of a child still names its parent once that parent ended.
fn child_key(parent: OrderStrategyId, n: u64) -> OrderStrategyId {
    debug_assert!(n < 1 << CHILD_PARENT_SHIFT, "a parent places fewer than 2^24 children");
    let key = CHILD_KEY | (parent.get() << CHILD_PARENT_SHIFT) | n;
    // a child's key carries CHILD_KEY, so it is never zero; NEVER_MINTED (which names no order) is unreachable
    OrderStrategyId::new(key).unwrap_or(OrderStrategyId::NEVER_MINTED)
}

/// The parent of the child `key` ([`child_key`]), `None` for a key no child carries.
fn parent_of_child(key: OrderStrategyId) -> Option<OrderStrategyId> {
    if !is_child(key) {
        return None;
    }
    OrderStrategyId::new((key.get() & !CHILD_KEY) >> CHILD_PARENT_SHIFT)
}

/// Whether `key` is an emulated parent's child's ([`child_key`]): a quote of the maker law on every run, never
/// shown to the strategy.
pub(super) fn is_child(key: OrderStrategyId) -> bool {
    key.get() & CHILD_KEY != 0
}

/// One working emulated parent of `OrderBrokerSimulatorSymbolState::emulated`.
pub(crate) struct EmulatedOrder {
    /// The parent as accepted.
    request: OrderRequest,
    law: OrderEmulationLaw,
    /// How many children it has placed: the next one's count ([`child_key`]).
    children: u64,
    /// The key of the child it placed last, the one that may still rest: `None` before its first.
    child: Option<OrderStrategyId>,
    /// What its children filled, unsigned.
    filled: f64,
    /// Its children's fills since its last drive, each under its child's key.
    heard: Vec<Fill>,
}

/// The event a drive hands every law: the one the strategy's hook is about to see.
pub(crate) enum OrderEmulationMarketHook<'a> {
    Bar(&'a Bar),
    Quote(&'a TickQuote),
    Trade(&'a TickTrade),
    Book(&'a L2Book),
}

/// The broker one parent's law acts on: the `OrderBrokerSimulator`'s every read and verb, but its position is the
/// parent's own signed filled size, and the plain limit it places is the parent's next child, under a key this
/// context mints (never a strategy id), which it modifies and cancels by.
struct OrderBrokerLaw<'a> {
    sim: &'a mut OrderBrokerSimulator,
    /// The parent's id.
    parent: OrderStrategyId,
    /// The parent's children so far (`EmulatedOrder::children`).
    children: &'a mut u64,
    /// The parent's last child (`EmulatedOrder::child`).
    child: &'a mut Option<OrderStrategyId>,
    position: f64,
}

/// The law's child verbs (`vike_execution::emulated::OrderEmulationChildSlot`'s plain limit, its price modify, its
/// cancel): a place answers the new child's key, and a modify and a cancel take it back; any other verb reaches the
/// simulator's seam as itself.
impl OrderBroker for OrderBrokerLaw<'_> {
    fn place(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        qty: f64,
        order: OrderPlacement,
        reduce_only: bool,
    ) -> OrderStrategyId {
        match order {
            OrderPlacement::Limit { .. } if !reduce_only => {
                *self.children += 1;
                let key = child_key(self.parent, *self.children);
                *self.child = Some(key);
                self.sim.place_keyed(key, SymbolId::OWN, side, qty, order, false);
                key
            }
            _ => OrderBroker::place(self.sim, symbol, label, side, qty, order, reduce_only),
        }
    }
    fn place_group(
        &mut self,
        symbol: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<OrderStrategyId> {
        OrderBroker::place_group(self.sim, symbol, legs)
    }
    fn modify(
        &mut self,
        order: OrderStrategyId,
        new_qty: Option<f64>,
        new_price: Option<f64>,
        new_trigger: Option<f64>,
    ) {
        debug_assert!(new_trigger.is_none(), "a child is a plain limit: no trigger to modify");
        // a plain run's key is the id itself (emulation is refused in a portfolio run), so the seam finds the child
        OrderBroker::modify(self.sim, order, new_qty, new_price, None);
    }
    fn cancel(&mut self, order: OrderStrategyId) {
        OrderBroker::cancel(self.sim, order);
    }
    fn deny(
        &mut self,
        symbol: SymbolId,
        label: &str,
        qty: f64,
        error: vike_errors::ErrorCode,
    ) -> OrderStrategyId {
        OrderBroker::deny(self.sim, symbol, label, qty, error)
    }
    fn publish_forecast(&mut self, symbol: SymbolId, forecast: vike_model::Forecast) {
        OrderBroker::publish_forecast(self.sim, symbol, forecast);
    }
    fn average_price(&self, symbol: SymbolId) -> f64 {
        OrderBroker::average_price(&*self.sim, symbol)
    }
    fn symbols(&self) -> vike_model::SymbolIds {
        OrderBroker::symbols(&*self.sim)
    }
    fn symbol_name(&self, id: SymbolId) -> &str {
        OrderBroker::symbol_name(&*self.sim, id)
    }
    /// The law's own position ([`SymbolId::OWN`]) is its parent's filled size; another symbol's is the
    /// simulator's.
    fn position(&self, symbol: SymbolId) -> f64 {
        if symbol == SymbolId::OWN {
            self.position
        } else {
            OrderBroker::position(&*self.sim, symbol)
        }
    }
    fn price(&self, symbol: SymbolId) -> f64 {
        OrderBroker::price(&*self.sim, symbol)
    }
    fn equity(&self) -> f64 {
        OrderBroker::equity(&*self.sim)
    }
    fn bars(&self, symbol: SymbolId) -> &[Bar] {
        OrderBroker::bars(&*self.sim, symbol)
    }
    fn index(&self) -> usize {
        OrderBroker::index(&*self.sim)
    }
    /// The time the engine judges at (`OrderBrokerSimulator::judge_now`): the event's own time, as live's emulation
    /// context is stamped with its event's time; a law the strategy's bar-step decision sends judges at that step's
    /// close, as every order of it does.
    fn now(&self) -> i64 {
        self.sim.judge_now()
    }
    fn quote_vwap(&self, symbol: SymbolId, side: i32, qty: f64) -> Option<f64> {
        OrderBroker::quote_vwap(&*self.sim, symbol, side, qty)
    }
    fn depth_within_price(&self, symbol: SymbolId, side: i32, limit_px: f64) -> f64 {
        OrderBroker::depth_within_price(&*self.sim, symbol, side, limit_px)
    }
    /// The grid the engine's own gate applies (`vike_execution::emulated`'s rule), never a kept row's tick:
    /// that is a strategy's read alone.
    fn instrument_grid(&self, symbol: SymbolId) -> Option<vike_model::Grid> {
        self.sim.gate_grid(self.sim.id_si(symbol)?)
    }
    fn market_day(&self, symbol: SymbolId) -> vike_model::MarketDayKind {
        OrderBroker::market_day(&*self.sim, symbol)
    }
    fn contract_value(&self, symbol: SymbolId) -> Option<vike_model::ContractValue> {
        OrderBroker::contract_value(&*self.sim, symbol)
    }
    fn input_bars(&self, input: vike_model::InputId) -> &[Bar] {
        self.sim.input_bars(input)
    }
    fn input_whole(&self, input: vike_model::InputId) -> Option<&[Bar]> {
        self.sim.input_whole(input)
    }
    fn perp_metrics(&self, input: vike_model::InputId) -> &[vike_marketdata::PerpMetric] {
        self.sim.perp_metrics(input)
    }
    fn perp_metrics_of(&self, symbol: SymbolId) -> &[vike_marketdata::PerpMetric] {
        self.sim.perp_metrics_of(symbol)
    }
    fn closed_trades(&self) -> Option<&[vike_model::TradeClosedRow]> {
        self.sim.closed_trades()
    }
}

impl OrderBrokerSimulator {
    /// A **pegged** order on the mounted symbol, filed under `key` (the seam's `place` of an
    /// `OrderPlacement::Pegged`, as the live `LiveBroker`'s `place` buffers it): it rests at `peg`'s anchor moved by
    /// its offset. The simulator holds no pegged law, so it is EMULATED (the module doc): one plain limit at a time,
    /// re-priced on every move of its anchor, its fills under the parent's id. Refused in words in
    /// [`Self::dropped`] by the order-terms rule, the law's terms, a venue with no emulated peg (the row's words)
    /// and the pre-trade gate. A modify of it is refused in words.
    pub(super) fn arm_pegged(&mut self, key: OrderStrategyId, side: i32, qty: f64, peg: OrderPeg) {
        let req = OrderRequest {
            order_type: OrderType::Pegged,
            peg: Some(peg),
            ..self.parent_request(side, qty)
        };
        let why = vike_model::order_terms_refusal(
            &req.order_type,
            None,
            None,
            None,
            None,
            Some(&peg),
            None,
        )
        .map(Refused::from)
        .or(self.emulation_route(&req).err());
        self.arm_emulated(key, req, why, OrderEmulationKind::Chase);
    }

    /// A limit with a VISIBLE size the run's venue does not show itself, on the mounted symbol, filed under `key`
    /// (the seam's `place` of such an `OrderPlacement::Iceberg`, as the live `LiveBroker`'s `place` buffers it):
    /// `display` of `qty` at `price`. It is EMULATED (the module doc): one plain limit of `display` at a
    /// time at `price`, its fills under the parent's id. Refused in words in [`Self::dropped`] by the order-terms
    /// and display rules, the law's terms, a venue with no emulation (the row's words) and the pre-trade gate.
    pub(super) fn arm_display(
        &mut self,
        key: OrderStrategyId,
        side: i32,
        qty: f64,
        price: f64,
        display: f64,
    ) {
        let req = OrderRequest {
            order_type: OrderType::Limit,
            price: Some(price),
            display_quantity: Some(display),
            ..self.parent_request(side, qty)
        };
        let why = vike_model::order_terms_refusal(
            &req.order_type,
            Some(price),
            None,
            None,
            None,
            None,
            None,
        )
        .or_else(|| vike_model::display_refusal(&req.order_type, qty, Some(display)))
        .map(Refused::from)
        .or(self.emulation_route(&req).err());
        self.arm_emulated(key, req, why, OrderEmulationKind::Iceberg);
    }

    /// A parent's request before its kind: the run's venue, the mounted symbol, the side and the size.
    pub(super) fn parent_request(&self, side: i32, qty: f64) -> OrderRequest {
        OrderRequest {
            venue: self.run_venue(),
            symbol: vike_marketdata::Symbol::new(&self.symbols[Self::HFT_SI]),
            side,
            qty,
            ..OrderRequest::default()
        }
    }

    /// The run's venue, typed: a word that names no venue (or none) is a book with no venue behind it (`sim`'s rows
    /// are the tables' fallback rows), and what is said keeps the word.
    pub(super) fn run_venue(&self) -> vike_model::Venue {
        self.venue
            .as_deref()
            .and_then(vike_model::Venue::from_word)
            .unwrap_or(vike_model::Venue::Sim)
    }

    /// The route of `req` on the run's venue by `vike_venues::emulation_of`: `Ok(Some(route))` emulated,
    /// `Ok(None)` the venue's own (a visible size it shows), `Err` refused in the row's words. A peg is asked
    /// as a paper book's (`AccountTier::Paper`): no book vike runs holds one, so it is emulated even where the
    /// venue's row holds it natively.
    pub(super) fn emulation_route(
        &self,
        req: &OrderRequest,
    ) -> Result<Option<OrderEmulationKind>, Refused> {
        let venue = self.venue.as_deref().unwrap_or("");
        let rows = self.run_venue();
        let pegged = req.order_type == OrderType::Pegged;
        let tier = pegged.then_some(AccountTier::Paper);
        if let Some(route) = vike_venues::emulation_of(req, rows, tier) {
            return Ok(Some(route));
        }
        match vike_venues::preflight_order_word(req, venue, None) {
            Err(deny) => Err(deny.into()),
            Ok(()) if pegged => {
                let venue = vike_marketdata::Symbol::new(venue);
                Err(RefusalBacktestOrder::PeggedNotOnVenue { venue }.into())
            }
            Ok(()) => Ok(None),
        }
    }

    /// Arm the parent `req` under `key` once nothing refuses it (`why`, then its law's own terms, a release,
    /// then the pre-trade gate judging it WHOLE as a limit at its price, none for a peg); its law is
    /// `vike_execution::emulated::OrderEmulationLaw::of` the request on `route`, for the size the gate leaves. A settled
    /// market takes nothing, unrecorded, as the seam's lane.
    fn arm_emulated(
        &mut self,
        key: OrderStrategyId,
        req: OrderRequest,
        why: Option<Refused>,
        route: OrderEmulationKind,
    ) {
        let law = |qty| {
            OrderEmulationLaw::of(&OrderRequest { qty, ..req.clone() }, route, ADOPTION_DEADLINE_MS)
        };
        let si = Self::HFT_SI;
        if self.is_resolved_index(si) {
            return;
        }
        let why = why
            .or_else(|| {
                law(req.qty).refusal().map(|why| RefusalBacktestOrder::EmulationLaw { why }.into())
            })
            .or_else(|| {
                self.releasing.is_some().then(|| RefusalBacktestOrder::SeamTakesNoRelease.into())
            });
        if let Some(why) = why {
            drop_order!(self, &self.symbols[si], &why, req.qty, 0.0);
            return;
        }
        let qty = self.gate_order(si, req.side, req.qty, 0.0, OrderType::Limit, req.price, None);
        if qty <= 0.0 {
            return;
        }
        let parent = EmulatedOrder {
            law: law(qty),
            request: OrderRequest { qty, ..req },
            children: 0,
            child: None,
            filled: 0.0,
            heard: Vec::new(),
        };
        self.symbol[si].emulated.insert(key, parent);
    }

    /// Work every emulated parent of `symbols[si]` on `hook`, in accepted order (the module doc's drive).
    /// Nothing while none works, so a run that sends none is byte-identical.
    pub(crate) fn drive_emulated(&mut self, si: usize, hook: &OrderEmulationMarketHook<'_>) {
        if self.symbol[si].emulated.is_empty() {
            return;
        }
        // Taken out for the pass and put back: a law's verbs reach the broker, never the book. The mount leverage
        // cap judges none of them, as the live core lowers its law's children unjudged (`apply_emulated_step`): it
        // judged the parent whole, and counts its unsent remainder beside every other verb.
        // ...and the drive is the engine's own work, judged at the clock (`Self::engine_work`)
        let mut book = std::mem::take(&mut self.symbol[si].emulated);
        let judged = std::mem::replace(&mut self.leverage_judged, true);
        let engine_work = std::mem::replace(&mut self.engine_work, true);
        book.retain(|&parent, p| self.work_parent(parent, p, hook));
        self.leverage_judged = judged;
        self.engine_work = engine_work;
        self.symbol[si].emulated = book;
    }

    /// One parent's drive: its children's fills, then the hook. `false` once it ends.
    fn work_parent(
        &mut self,
        parent: OrderStrategyId,
        p: &mut EmulatedOrder,
        hook: &OrderEmulationMarketHook<'_>,
    ) -> bool {
        let heard = std::mem::take(&mut p.heard);
        let position = f64::from(p.request.side) * p.filled;
        let law = p.law.hooks();
        let mut view = OrderBrokerLaw {
            sim: &mut *self,
            parent,
            children: &mut p.children,
            child: &mut p.child,
            position,
        };
        for fill in &heard {
            law.on_fill(&mut view, fill);
        }
        match *hook {
            OrderEmulationMarketHook::Bar(b) => law.on_bar(&mut view, b),
            OrderEmulationMarketHook::Quote(q) => law.on_tick_quote(&mut view, q),
            OrderEmulationMarketHook::Trade(t) => law.on_tick_trade(&mut view, t),
            OrderEmulationMarketHook::Book(b) => law.on_l2_book(&mut view, b),
        }
        // `ended` is `Some` exactly where the law's `refusal` is, in the same words
        let Some(ended) = p.law.ended() else { return true };
        // It places nothing more: it ends once its last child rests nowhere, in flight included (a
        // cancel of it still in flight counts as landed).
        let child = p.child.and_then(|key| self.order_ids.get(&key).copied());
        if child.is_some_and(|(si, qid)| self.seam_order_out(si, qid).is_some()) {
            return true;
        }
        // the end the live core's `end_emulated` states for its law's end: done, else short by the law's end
        let end = if p.filled < p.request.qty * (1.0 - DONE_EPS) {
            let end = vike_execution::execution_engine::law_ended(&ended);
            let why: Refused = match ended {
                OrderEmulationEnded::IcebergStopped { stop } => stop.into(),
                OrderEmulationEnded::Stopped { why } => {
                    RefusalBacktestOrder::EmulationLaw { why }.into()
                }
            };
            let left = p.request.qty - p.filled;
            drop_order!(self, &self.symbols[Self::HFT_SI], &why, left, 0.0);
            end
        } else {
            OrderEventKind::Filled
        };
        self.end_parent(parent, end);
        false
    }

    /// The seam parent `key` left the book: its end is filed now, as the live core's `end_emulated` tells it, and it
    /// is no seam parent any more, so [`OrderBrokerSimulator::forget_ended_orders`] files none for it. Nothing for a
    /// parent an inherent verb sent (no id, no event).
    fn end_parent(&mut self, key: OrderStrategyId, end: OrderEventKind) {
        let Some(at) = self.seam_parents.iter().position(|&k| k == key) else { return };
        self.seam_parents.remove(at);
        if let Some(at) = self.seam_filled.iter().position(|&(k, _)| k == key) {
            self.seam_filled.swap_remove(at);
        }
        self.file_event(key, end);
    }

    /// A fill of `symbols[si]`'s order that names an id: when it is an emulated parent's child's, it counts toward
    /// the parent, whose law hears it at its next drive under the CHILD's id (the one its place returned), and it
    /// then names the PARENT's id, as the strategy hears it. Every other fill is untouched. A child whose parent
    /// ended (its cancel still in flight) still names the parent.
    pub(crate) fn hear_child_fill(&mut self, si: usize, fill: &mut Fill) {
        let Some(parent) = fill.order_strategy_id.and_then(parent_of_child) else { return };
        if let Some(p) = self.symbol[si].emulated.get_mut(&parent) {
            p.filled += fill.size;
            p.heard.push(fill.clone());
        }
        fill.order_strategy_id = Some(parent);
    }

    /// `OrderBroker::cancel`'s half: `key` names a parent, so its child is pulled and it ends,
    /// cancelled by its owner (nothing in `dropped`; `CancelCause::User`, as the live core's `cancel_emulated`
    /// ends it). `false` iff it names none.
    pub(super) fn cancel_emulated(&mut self, key: OrderStrategyId) -> bool {
        let book = &mut self.symbol[Self::HFT_SI].emulated;
        if book.is_empty() {
            return false;
        }
        let Some(parent) = book.shift_remove(&key) else { return false };
        if let Some(child) = parent.child {
            OrderBroker::cancel(self, child);
        }
        let by_its_owner = vike_model::events::CancelCause::User;
        self.end_parent(key, OrderEventKind::Canceled { cause: by_its_owner, error: None });
        true
    }

    /// The keys of the working parents `actions` cancel (`PolicyActions::cancels` of the parent's own
    /// `reduce_only`): the not-active policy's share of the emulated book
    /// (`OrderBrokerSimulator::cancel_opening_orders`).
    pub(super) fn opening_emulated(
        &self,
        actions: vike_risk::PolicyActions,
    ) -> Vec<OrderStrategyId> {
        let Some(st) = self.symbol.get(Self::HFT_SI) else { return Vec::new() };
        let opening = |(&key, p): (&OrderStrategyId, &EmulatedOrder)| {
            actions.cancels(p.request.reduce_only).then_some(key)
        };
        st.emulated.iter().filter_map(opening).collect()
    }

    /// Each working parent's UNSENT remainder, on its slot, as the mount leverage cap counts it
    /// (`OrderBrokerSimulator::leverage_resting`, the live core's `mount_resting_orders`): its size less what its
    /// children filled and what its live child still rests (that child is counted as the order it is), at the
    /// parent's own terms. A portfolio run holds no parent (`PortfolioNoEmulation`). A mass cancel spares the child (a
    /// quote of its law, `pull_book_orders`), so it stays in the set and off the remainder, the core's
    /// `mount_resting_orders` figure for a live child.
    ///
    /// shortcut: `cancel_all` never touches the emulated book, where the core's `lower_mass_cancel` clears the parent
    /// and cancels its child (`clear_emulated`), so after a mass cancel the parent still counts here (stricter, and it
    /// works on); upgrade when a capped run mass-cancels a symbol under an emulated parent.
    ///
    /// shortcut: a cancel of the child BY ID still in flight (its law's) ends it here at once, so the parent counts
    /// whole until it lands where the core still subtracts the child; upgrade when a capped run's law cancels its
    /// child under the latency model.
    pub(super) fn emulated_unsent(
        &self,
    ) -> impl Iterator<Item = (usize, vike_risk::MountLeverageLeg)> + '_ {
        let st = self.symbol.get(Self::HFT_SI);
        st.into_iter().flat_map(|st| st.emulated.values()).filter_map(move |p| {
            let child = p.child.and_then(|key| self.order_ids.get(&key).copied());
            let child =
                child.and_then(|(si, qid)| self.seam_order_out(si, qid)).map_or(0.0, |o| o.size);
            let r = &p.request;
            let left = r.qty - p.filled - child;
            let discretion = r.attributes.and_then(|a| a.discretionary_amount);
            let terms = (r.price, r.trigger_price);
            let leg = vike_risk::mount_leverage_resting_leg(r.side, left, terms, discretion);
            (left > 0.0).then_some((Self::HFT_SI, leg))
        })
    }

    /// `OrderBroker::modify`'s half: an emulated parent is never modified (decision 0275), refused in
    /// `dropped` in the live core's words (`modify_refusal`, naming it by its id). `false` iff `key` names no
    /// parent.
    pub(super) fn refuse_emulated_modify(&mut self, key: OrderStrategyId) -> bool {
        let book = &self.symbol[Self::HFT_SI].emulated;
        if book.is_empty() || !book.contains_key(&key) {
            return false;
        }
        let why = modify_refusal(&key.to_string());
        drop_order!(self, &self.symbols[Self::HFT_SI], &why, 0.0, 0.0);
        // heard as live hears it: the modify of an emulated parent is refused, non-terminal
        let error = vike_errors::NestedError::new(why.error_code());
        self.refused_modify(key, vike_model::OrderEventKind::ModifyRejected { error });
        true
    }
}
