//! **A KIND (a) adapter's face** (decision 0296's step 6; `crates/vike-rust-strategy/tests/sdk_adapter.rs`): the
//! face of a synthetic older SDK whose `vike_model::OrderBroker` still spells `history_only_grows` as
//! `inputs_only_grow` (the 12 -> 13 rename, undone). The host's own face with ONE line changed, the method
//! listed as `history_only_grows as inputs_only_grow`: the same body under the SDK's name, so it costs what
//! the host's does.

use crate::guest::HostBroker;

/// The host's own: the synthetic SDK's `vike_model::Strategy` is this checkout's, `hears` and all.
pub fn hears_bits(strategy: &(dyn vike_model::Strategy<HostBroker> + Send)) -> u32 {
    strategy.hears().bits()
}

/// The host's own: the synthetic SDK's `vike_model::Strategy` has `on_order_resized`.
pub fn order_resized(
    strategy: &mut (dyn vike_model::Strategy<HostBroker> + Send),
    broker: &mut HostBroker,
    order: vike_model::OrderStrategyId,
    asked: f64,
    sent: f64,
) {
    strategy.on_order_resized(broker, order, asked, sent);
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
        instrument_grid,
        trading_status,
        leverage_ceiling,
        input_bars,
        input_whole,
        history_only_grows as inputs_only_grow,
        closed_trades,
    );
}
