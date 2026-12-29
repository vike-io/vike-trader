//! **SDK 23's face** (`crates/vike-rust-strategy/adapters/sdk-23/ADAPTER`): a copy of
//! `crates/vike-rust-strategy/src/guest/face.rs`, the template of every adapter. SDK 23's `vike_model::OrderBroker`
//! and `vike_model::Strategy` are this host's: the boundary moved after sdk-23 by a file's optional `vector` export
//! alone, which no face carries (a file of SDK 23 answers "no `vector`").

use crate::guest::HostBroker;

/// `vike_model::Strategy::hears` (`ABI_VERSION` 23) as the template's `vike_strategy_hears` answers it: the bits of the
/// strategy's own `vike_model::StrategyHears`.
pub fn hears_bits(strategy: &(dyn vike_model::Strategy<HostBroker> + Send)) -> u32 {
    strategy.hears().bits()
}

/// `vike_model::Strategy::on_order_resized` (sdk-17) as the template's `vike_strategy_on_order_resized` calls it: an
/// account rule's cut of an order, its id and both sizes.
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
        market_day,
        instrument_grid,
        trading_status,
        leverage_ceiling,
        input_bars,
        input_whole,
        perp_metrics,
        perp_metrics_of,
        history_only_grows,
        closed_trades,
    );
}
