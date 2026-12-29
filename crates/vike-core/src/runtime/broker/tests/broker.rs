use super::*;
use vike_model::{SymbolId, Venue};
// Every bar below is flat at ts 1 with volume 1.0 — this file's former `bar(close)`, field for
// field. The tests read only `close` (the builder's argument) and how many bars a table holds,
// never a field the builder pins.
use vike_marketdata::test_support::flat_bar_unit_volume;

#[path = "broker/contract_sizing.rs"]
#[cfg(test)]
mod contract_sizing;

#[path = "broker/hook_lanes.rs"]
#[cfg(test)]
mod hook_lanes;

#[path = "broker/order_verbs.rs"]
#[cfg(test)]
mod order_verbs;

#[path = "broker/symbol_reads.rs"]
#[cfg(test)]
mod symbol_reads;

/// An empty-buffer `LiveBroker`, the shape `runtime::strategy_drive` hands a strategy (its universe the mount's own
/// symbol alone). `bars`/`index` are unread by every verb driven below (none of them looks at history).
fn ctx() -> LiveBrokerState {
    let mut b = LiveBrokerState {
        data_delay: None,
        inputs: None,
        closed_trades: None,
        position: 5.0,
        average_price: 0.0,
        price: 100.0,
        equity: 10_000.0,
        bars: BarHistory::default(),
        index: 0,
        now: 0,
        bar_ms: 0,
        slot: 0,
        contract_value: vike_model::ContractValue::default(),
        quote_rate: 1.0,
        lot_size: 0.0,
        tick_size: 0.0,
        min_qty: 0.0,
        min_notional: 0.0,
        submissions: Default::default(),
        modifications: Default::default(),
        cancels: Default::default(),
        positions: Vec::new(),
        prices: Vec::new(),
        bar_views: Vec::new(),
        leg_values: None,
        brackets: Default::default(),
        order_lists: Default::default(),
        combos: Default::default(),
        order_emulation_arms: Default::default(),
        mass_cancel: Default::default(),
        forecasts: Default::default(),
        buffered: false,
        buffered_past_submissions: false,
        in_bar_facts: false,
        rests_reduce_only_while_flat: false,
        trading_status: Default::default(),
        max_leverage: None,
        initial_margin_requirement: None,
        ids: vike_model::OrderStrategyIds::default(),
        universe: None,
    };
    b.set_universe_names(&["BTCUSDT"]);
    b
}

/// The shape `declared_views` hands a DECLARED-multi mount: a row per declared instrument in
/// every table, its universe the two, and — the point of this fixture — nothing at all for a third symbol.
fn declared_context() -> LiveBrokerState {
    let mut b = LiveBrokerState {
        data_delay: None,
        inputs: None,
        closed_trades: None,
        positions: vec![("ETHUSDT".into(), -7.0)],
        prices: vec![("ETHUSDT".into(), 50.0)],
        bar_views: vec![
            ("BTCUSDT".into(), BarHistory::from(vec![flat_bar_unit_volume(1, 100.0)])),
            ("ETHUSDT".into(), BarHistory::from(vec![flat_bar_unit_volume(1, 50.0)])),
        ],
        ..ctx()
    };
    b.set_universe_names(&["BTCUSDT", "ETHUSDT"]);
    b
}
