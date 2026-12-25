//! The broker doubles the shipped taker files' OWN tests name as `crate::test_support` — copies of
//! the `OrderBrokerRecording` vike-strategy's own unit tests shared (deleted with the library's
//! strategies) and of the two `OrderBrokerMock` readers in
//! `crates/vike-strategy/src/position_executor/machine_tests.rs`, so
//! the tests copied into each file read exactly as they did beside the library's twin.
//!
//! [`OrderBrokerRecording`] RECORDS every order verb and answers every read from a settable field.
//! Not a fill model: an unlabelled market order folds into [`OrderBrokerRecording::positions`] as an
//! instant full fill, and nothing else moves a position, so a test sets [`OrderBrokerRecording::pos`]
//! to stand for "already holding". It implements only the order seam (`OrderBroker`) and the read
//! side it extends, and mints each order's id as every broker does.

use std::collections::HashMap;

use vike_marketdata::{Bar, PerpMetric};
use vike_model::strategy::OrderBrokerMock;
use vike_model::{
    OrderBroker, OrderListLeg, OrderPlacement, OrderStrategyId, OrderStrategyIds, SymbolId,
    SymbolIds,
};

/// Records every order verb; every read answers from a field (zero / empty by default).
#[derive(Default)]
pub(crate) struct OrderBrokerRecording {
    /// Every unlabelled market or limit order that may open ([`OrderBroker::place`] with the label
    /// `""`, as the taker files send theirs), as `(symbol, side, qty)`, the symbol by its universe name
    /// (`""` for an id past [`Self::symbols`]).
    pub(crate) orders: Vec<(String, i32, f64)>,
    /// Every other [`OrderBroker::place`], as `(symbol, label, side, qty, order, reduce_only)`.
    pub(crate) placed: Vec<(String, String, i32, f64, OrderPlacement, bool)>,
    /// Every [`OrderBroker::modify`], as `(id, new_qty, new_price)`.
    pub(crate) modified: Vec<(OrderStrategyId, Option<f64>, Option<f64>)>,
    /// Every [`OrderBroker::cancel`], by id.
    pub(crate) cancelled: Vec<OrderStrategyId>,
    /// The mount's counter: every placing verb mints its id here, as a real broker does.
    pub(crate) ids: OrderStrategyIds,
    /// Net position per symbol, folded from the `orders` markets alone (a resting limit is not a
    /// fill).
    pub(crate) positions: HashMap<String, f64>,
    /// The position of a symbol `positions` does not hold.
    pub(crate) pos: f64,
    /// [`OrderBroker::price`] of every symbol.
    pub(crate) price: f64,
    /// [`OrderBroker::bars`] of every symbol.
    pub(crate) bars: Vec<Bar>,
    /// [`OrderBroker::perp_metrics`] of every input place, `[k]` the place `k`'s rows (none past them).
    pub(crate) perp_metrics: Vec<Vec<PerpMetric>>,
    /// [`OrderBroker::instrument_grid`] of every symbol.
    pub(crate) grid: Option<vike_model::Grid>,
    /// [`OrderBroker::now`], engine milliseconds.
    pub(crate) now: i64,
    /// [`OrderBroker::contract_value`] of every symbol.
    pub(crate) value: Option<vike_model::ContractValue>,
    /// [`OrderBroker::symbols`]: the universe the id doors answer from (empty by default).
    pub(crate) symbols: Vec<String>,
}

impl OrderBrokerRecording {
    /// The universe's name of `id`, `""` past it: what a recorded row and the position table key by.
    fn name(&self, id: SymbolId) -> String {
        self.symbols.get(id.index()).cloned().unwrap_or_default()
    }
}

/// The seam: an unlabelled market or limit that may open is recorded in `orders` (a market folded
/// into `positions`), the rows the taker files' tests read; everything else is `placed`. Every
/// placing verb mints an id.
impl OrderBroker for OrderBrokerRecording {
    fn place(
        &mut self,
        symbol: SymbolId,
        label: &str,
        side: i32,
        quantity: f64,
        order: OrderPlacement,
        reduce_only: bool,
    ) -> OrderStrategyId {
        let symbol = self.name(symbol);
        match order {
            OrderPlacement::Market if label.is_empty() && !reduce_only => {
                *self.positions.entry(symbol.clone()).or_insert(0.0) += f64::from(side) * quantity;
                self.orders.push((symbol, side, quantity));
            }
            OrderPlacement::Limit { .. } if label.is_empty() && !reduce_only => {
                self.orders.push((symbol, side, quantity));
            }
            _ => self.placed.push((symbol, label.to_string(), side, quantity, order, reduce_only)),
        }
        self.ids.mint()
    }
    fn place_group(
        &mut self,
        _symbol: SymbolId,
        legs: Vec<(String, OrderListLeg)>,
    ) -> Vec<OrderStrategyId> {
        legs.iter().map(|_| self.ids.mint()).collect()
    }
    fn modify(
        &mut self,
        order: OrderStrategyId,
        quantity: Option<f64>,
        price: Option<f64>,
        _trigger: Option<f64>,
    ) {
        self.modified.push((order, quantity, price));
    }
    fn cancel(&mut self, order: OrderStrategyId) {
        self.cancelled.push(order);
    }
    fn deny(
        &mut self,
        _symbol: SymbolId,
        _label: &str,
        _quantity: f64,
        _error: vike_errors::ErrorCode,
    ) -> OrderStrategyId {
        self.ids.mint()
    }
    fn average_price(&self, _symbol: SymbolId) -> f64 {
        0.0
    }
    fn position(&self, symbol: SymbolId) -> f64 {
        self.positions.get(self.symbol_name(symbol)).copied().unwrap_or(self.pos)
    }
    fn price(&self, _symbol: SymbolId) -> f64 {
        self.price
    }
    fn equity(&self) -> f64 {
        0.0
    }
    fn bars(&self, _symbol: SymbolId) -> &[Bar] {
        &self.bars
    }
    fn perp_metrics(&self, input: vike_model::InputId) -> &[PerpMetric] {
        self.perp_metrics.get(input.index()).map_or(&[], Vec::as_slice)
    }
    fn index(&self) -> usize {
        0
    }
    fn now(&self) -> i64 {
        self.now
    }
    fn instrument_grid(&self, _symbol: SymbolId) -> Option<vike_model::Grid> {
        self.grid
    }
    fn contract_value(&self, _symbol: SymbolId) -> Option<vike_model::ContractValue> {
        self.value
    }
    fn symbols(&self) -> SymbolIds {
        SymbolIds::new(self.symbols.len())
    }
    fn symbol_name(&self, id: SymbolId) -> &str {
        self.symbols.get(id.index()).map_or("", String::as_str)
    }
}

/// The unlabelled market orders `OrderBrokerMock` heard through the seam, as `(symbol, side, qty)`, the symbol
/// by its universe name.
pub(crate) fn untagged_markets(b: &OrderBrokerMock) -> Vec<(String, i32, f64)> {
    let rows = b.placed.iter().filter(|(_, label, _, _, order, reduce_only)| {
        label.is_empty() && *order == OrderPlacement::Market && !reduce_only
    });
    rows.map(|(symbol, _, side, quantity, ..)| {
        (b.symbol_name(*symbol).to_string(), *side, *quantity)
    })
    .collect()
}

/// The unlabelled limits `OrderBrokerMock` heard through the seam, as `(symbol, side, qty, price)`, the symbol
/// by its universe name.
pub(crate) fn untagged_limits(b: &OrderBrokerMock) -> Vec<(String, i32, f64, f64)> {
    let rows = b.placed.iter().filter(|(_, label, ..)| label.is_empty());
    rows.filter_map(|(symbol, _, side, quantity, order, reduce_only)| match order {
        OrderPlacement::Limit { price } if !reduce_only => {
            Some((b.symbol_name(*symbol).to_string(), *side, *quantity, *price))
        }
        _ => None,
    })
    .collect()
}
