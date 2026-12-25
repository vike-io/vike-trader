//! **SDK 15's face** (`crates/vike-rust-strategy/adapters/sdk-15/ADAPTER`): a copy of
//! `crates/vike-rust-strategy/src/guest/face.rs`, the template of every adapter, without `perp_metrics_of`, the one
//! broker read the boundary gained after sdk-15 (`ABI_VERSION` 23), which SDK 15's `vike_model::OrderBroker` lacks,
//! and with `hears_bits` answering every kind: SDK 15's `vike_model::Strategy` has no `hears` (also `ABI_VERSION` 23),
//! and `order_resized` hearing nothing: it has no `on_order_resized` (sdk-17).

use crate::guest::HostBroker;

/// What a strategy's hooks hear (the template's `vike_strategy_hears`): SDK 15's `vike_model::Strategy` states nothing,
/// so a file of it hears every kind, as every file did before.
pub fn hears_bits(_strategy: &(dyn vike_model::Strategy<HostBroker> + Send)) -> u32 {
    u32::MAX
}

/// An account rule's cut (the template's `vike_strategy_on_order_resized`): SDK 15's `vike_model::Strategy` has no
/// `on_order_resized` (sdk-17), so a file of it hears no cut, as the trait's default would.
pub fn order_resized(
    _strategy: &mut (dyn vike_model::Strategy<HostBroker> + Send),
    _broker: &mut HostBroker,
    _order: vike_model::OrderStrategyId,
    _asked: f64,
    _sent: f64,
) {
}

impl vike_model::OrderBroker for HostBroker {
    crate::guest::broker_methods!(
        place,
        place_exit_leg,
        place_at_close,
        place_close_from_fill,
        rests_reduce_only_while_flat,
        place_group,
        modify,
        cancel,
        deny,
        rebalance,
        publish_forecast,
        average_price,
        symbols,
        symbol,
        symbol_name,
        symbol_id,
        position,
        price,
        equity,
        index,
        now,
        bars,
        quote_vwap,
        depth_within_price,
        contract_value,
        market_day,
        instrument_grid,
        trading_status,
        leverage_ceiling,
        input_bars,
        input_whole,
        perp_metrics,
        history_only_grows,
        closed_trades,
    );
}
