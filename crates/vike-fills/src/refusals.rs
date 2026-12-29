//! The cost params' refusals (`crate::costs::costs_of`'s grammar), one variant each, in a strategy file's words
//! (`strategy.params.…`): the backtest profile's schema publishes them through [`RefusalFillsCostId::ALL`].

vike_errors::error_enum! {
    /// A refused cost param (`crate::costs::costs_of`'s grammar), one variant per refusal.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalFillsCost with ids RefusalFillsCostId {
        NotANonNegativeNumber { key: String, got: String } =>
            "profile.strategy.params.not_a_non_negative_number":
            "strategy.params.{key} must be a number >= 0, got {got}",
        NotATable { key: String, got: String } => "profile.strategy.params.cost_not_a_table":
            "strategy.params.{key} is a table of one kind, as {key} = {{ percent = 0.05 }}, got {got}",
        CommissionNotOneKind { keys: String } =>
            "profile.strategy.params.commission_not_one_kind":
            "strategy.params.commission = {{ {keys} }} names no one kind: write exactly one of percent \
             (of the fill's value, 0.05 is 0.05%), per_contract, per_order or probability_scaled, as \
             commission = {{ percent = 0.05 }}",
        SlippageNotOneKind { keys: String } => "profile.strategy.params.slippage_not_one_kind":
            "strategy.params.slippage = {{ {keys} }} names no one kind: write slippage = {{ percent = \
             0.05 }} (of the price, 0.05 is 0.05%) or slippage = {{ ticks = 2, tick_size = 0.25 }} \
             (tick_size, the price of one tick, beside ticks alone)",
        SlippageTicksWithoutTickSize =>
            "profile.strategy.params.slippage_ticks_without_tick_size":
            "strategy.params.slippage = {{ ticks = .. }} needs tick_size, the price of one tick: \
             slippage = {{ ticks = 2, tick_size = 0.25 }}",
        SlippageTickSizeZero => "profile.strategy.params.slippage_tick_size_zero":
            "strategy.params.slippage.tick_size must be the price of one tick, above zero, got 0",
        /// A retired spelling of the commission (`vike_model::COST_PARAMS_RETIRED`, a bare amount), with its new form.
        CommissionRetired { old: String, new: String } =>
            "profile.strategy.params.commission_retired":
            "strategy.params.{old} is no longer read: write strategy.params.{new} (the kind is the \
             table's one key: percent of the fill's value, 0.05 is 0.05%, per_contract, per_order or \
             probability_scaled)",
        /// A retired spelling of the slippage (`vike_model::COST_PARAMS_RETIRED`, a bare amount), with its new form.
        SlippageRetired { old: String, new: String } => "profile.strategy.params.slippage_retired":
            "strategy.params.{old} is no longer read: write strategy.params.{new} (the kind is the \
             table's one key: percent of the price, 0.05 is 0.05%, or ticks with tick_size, the price of \
             one tick)",
    }
}
