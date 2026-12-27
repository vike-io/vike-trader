//! The recording exchange: the `OrderBroker` double `trace` drives every strategy against.

use std::collections::BTreeMap;

use vike_marketdata::Bar;
use vike_model::{
    Fill, OrderBroker, OrderListLeg, OrderPlacement, OrderStrategyId, OrderStrategyIds, SymbolId,
    SymbolIds,
};

/// One resting limit order, in submission order (a `Vec`, never a map, so a replay cannot reorder
/// fills).
#[derive(Debug, Clone)]
struct Resting {
    /// The id its place returned: what a modify and a cancel name, and its fill carries.
    id: OrderStrategyId,
    symbol: String,
    side: i32,
    quantity: f64,
    price: f64,
}

/// An `OrderBroker` double that RECORDS every call and matches resting limits against the
/// price the driver just published: a real rest → fill → react lifecycle without the simulator.
///
/// A PROBE, not a fill model (a marketable limit fills whole, at its own price): both traces come
/// from the SAME rules, so any deterministic matcher is sound. ⚠ It must never be lossy: a key
/// that changes only a cancel or a modify is exactly what a submissions-only log would call inert.
#[derive(Default)]
pub(super) struct TraceBroker {
    pub(super) price: f64,
    pub(super) now: i64,
    /// Signed position per symbol (the portable `OrderBroker::position`).
    positions: BTreeMap<String, f64>,
    /// Bars delivered so far, per symbol.
    pub(super) bars: BTreeMap<String, Vec<Bar>>,
    /// The perp-metrics rows each declared input has seen, by its place (decision 0328): `funding_carry` and
    /// `funding_capture` read their funding off them, so none would make every funding knob inert.
    pub(super) perp_metrics: Vec<Vec<vike_marketdata::PerpMetric>>,
    /// Every call, in order. THIS is the observable the whole file compares.
    pub(super) log: Vec<String>,
    resting: Vec<Resting>,
    /// Fills produced but not yet folded into the strategy (market orders fill on submission).
    pending: Vec<Fill>,
    /// The mount's counter every placing verb mints from.
    ids: OrderStrategyIds,
    /// The universe ([`OrderBroker::symbols`]): the symbols the feed carries, so the id doors answer.
    pub(super) symbols: Vec<String>,
}

impl TraceBroker {
    /// A fill of the order `order` names, of `side` on `symbol`.
    fn fill_now(
        &mut self,
        order: OrderStrategyId,
        symbol: &str,
        side: i32,
        quantity: f64,
        price: f64,
        is_maker: bool,
    ) {
        self.pending.push(Fill {
            side,
            size: quantity,
            price,
            commission: 0.0,
            timestamp: self.now,
            is_maker,
            symbol: symbol.into(),
            mode: vike_model::FillMode::NextOpen,
            order_strategy_id: Some(order),
            rebalance_strategy_id: None,
        });
    }

    /// Every resting order the current price has crossed, removed and turned into a fill: a BUY
    /// fills once the market trades at or below its limit, a SELL at or above.
    pub(super) fn match_resting(&mut self) {
        let price = self.price;
        let mut i = 0;
        while i < self.resting.len() {
            let r = self.resting[i].clone();
            let crossed = (r.side > 0 && price <= r.price) || (r.side < 0 && price >= r.price);
            if crossed {
                self.resting.remove(i);
                self.fill_now(r.id, &r.symbol, r.side, r.quantity, r.price, true);
            } else {
                i += 1;
            }
        }
    }

    /// Drain the fills produced so far, applying each to the position books FIRST:
    /// `TrailingScalper` reads `position()` inside its own `on_fill` and must see this fill.
    pub(super) fn take_fills(&mut self) -> Vec<Fill> {
        let fills = std::mem::take(&mut self.pending);
        for f in &fills {
            *self.positions.entry(f.symbol.to_string()).or_insert(0.0) += f.side as f64 * f.size;
        }
        fills
    }
}

/// The seam: a market that may open fills at once, a plain limit that may open rests until the price
/// crosses it, each logged with the id it was handed and its label; a modify with no trigger and a
/// cancel reach a resting limit by its id. No strategy `trace` drives places anything else through
/// the seam yet, so any other order fails the trace loudly rather than being logged as something it
/// is not.
impl OrderBroker for TraceBroker {
    fn place(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        quantity: f64,
        order: OrderPlacement,
        reduce_only: bool,
    ) -> OrderStrategyId {
        let id = self.ids.mint();
        let symbol = self.symbol_name(symbol).to_string();
        match order {
            OrderPlacement::Market if !reduce_only => {
                self.log.push(format!("market {id} {label:?} {symbol} {side} {quantity}"));
                let price = self.price;
                self.fill_now(id, &symbol, side, quantity, price, false);
            }
            OrderPlacement::Limit { price } if !reduce_only => {
                self.log.push(format!("limit {id} {label:?} {symbol} {side} {quantity} {price}"));
                self.resting.push(Resting { id, symbol, side, quantity, price });
            }
            other => panic!("TraceBroker has no lane for {other:?} ({label:?})"),
        }
        id
    }
    fn place_group(
        &mut self,
        _symbol: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<OrderStrategyId> {
        panic!("TraceBroker has no order-list lane ({} legs)", legs.len());
    }
    fn modify(
        &mut self,
        order: OrderStrategyId,
        quantity: Option<f64>,
        price: Option<f64>,
        trigger: Option<f64>,
    ) {
        assert!(trigger.is_none(), "TraceBroker has no trigger modify ({order})");
        self.log.push(format!("modify {order} {quantity:?} {price:?}"));
        for r in self.resting.iter_mut().filter(|r| r.id == order) {
            if let Some(q) = quantity {
                r.quantity = q;
            }
            if let Some(p) = price {
                r.price = p;
            }
        }
    }
    fn cancel(&mut self, order: OrderStrategyId) {
        self.log.push(format!("cancel {order}"));
        self.resting.retain(|r| r.id != order);
    }
    fn deny(
        &mut self,
        _symbol: SymbolId,
        label: &str,
        _quantity: f64,
        error: vike_errors::ErrorCode,
    ) -> OrderStrategyId {
        panic!("TraceBroker has no seam denial ({label:?}: {error:?})");
    }
    fn average_price(&self, _symbol: SymbolId) -> f64 {
        0.0
    }
    fn position(&self, symbol: SymbolId) -> f64 {
        self.positions.get(self.symbol_name(symbol)).copied().unwrap_or(0.0)
    }
    fn price(&self, _symbol: SymbolId) -> f64 {
        self.price
    }
    fn equity(&self) -> f64 {
        1_000_000.0
    }
    fn bars(&self, symbol: SymbolId) -> &[Bar] {
        self.bars.get(self.symbol_name(symbol)).map(Vec::as_slice).unwrap_or(&[])
    }
    fn perp_metrics(&self, input: vike_model::InputId) -> &[vike_marketdata::PerpMetric] {
        self.perp_metrics.get(input.index()).map_or(&[], Vec::as_slice)
    }
    fn index(&self) -> usize {
        0
    }
    fn now(&self) -> i64 {
        self.now
    }
    fn symbols(&self) -> SymbolIds {
        SymbolIds::new(self.symbols.len())
    }
    fn symbol_name(&self, id: SymbolId) -> &str {
        self.symbols.get(id.index()).map_or("", String::as_str)
    }
}
