//! **The face of THIS crate's SDK** (`crate::guest`'s `face`, decision 0296's step 6): the
//! `vike_model::OrderBroker` impl a strategy file built against the SDK this host was cut with sees, every
//! method the boundary's own body (`crate::guest::broker_methods!`).
//!
//! ⚠ **The template of every adapter.** An older SDK whose boundary moved builds against this host's
//! glue through its adapter's `face.rs` (`crate::sdk::SdkAdapter`), which stands where this file stands:
//! the same list, with that SDK's differences only. An SDK whose API this host's glue still compiles
//! against is adapted by a COPY of this file; a renamed or re-signed method is its line in the list as
//! `history_only_grows as inputs_only_grow`, the same body under the old name (it costs nothing), or a
//! method written out by hand. ⚠ A lent row laid out otherwise is NOT a difference a face carries: decision
//! 0296's verdict 7 RETIRES such an SDK (the owner's "Б" of 2026-11-20), `crate::sdk::usable` refuses it
//! whatever adapter exists, and its pinned files move with `vike-trader strategy migrate`.
//!
//! The face also answers what a strategy's hooks hear ([`hears_bits`], the template's `vike_strategy_hears`), as its
//! SDK's `vike_model::Strategy` can: an SDK cut before `Strategy::hears` (`ABI_VERSION` 23) answers every kind. And it
//! makes the calls an older SDK's `Strategy` lacks ([`order_resized`], sdk-17): an SDK cut before the hook hears none.
//!
//! [`hears_bits`]: crate::guest::face::hears_bits
//! [`order_resized`]: crate::guest::face::order_resized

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
