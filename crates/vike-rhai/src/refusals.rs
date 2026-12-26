//! The refusals this crate words for a script's author, declared once (`vike_errors::error_enum!`, decision
//! 0301): each variant carries its ONE text and its id, published in the workspace's `refusals.json`
//! (`crates/vike-backend/tests/refusal_catalog.rs`). A script's runtime error reads the rendered refusal
//! (`error [<id>]: <text>`).

vike_errors::error_enum! {
    /// A script's order-language NAME the engine refuses (`crate::tactics`'s `part`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalRhaiName with ids RefusalRhaiNameId {
        /// `Long.part(n)` with an `n` no part is: a part is from 0 to `u32::MAX`.
        PartOutOfRange { n: i64 } => "rhai.name.part_out_of_range":
            "part({n}): a number from 0 up to 4294967295",
    }
}

vike_errors::error_enum! {
    /// A script's `fn defaults()` map the order language refuses (`crate::tactics`'s `defaults_of`): its keys are
    /// `entries_max`, `commission` and `slippage`, the costs a map of one kind (the trading-names step 2; no `size`:
    /// `RefusalRhaiSize::InDefaults`).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalRhaiDefaults with ids RefusalRhaiDefaultsId {
        /// A key that is no field of the map.
        UnknownKey { key: String } => "rhai.defaults.unknown_key":
            "defaults: `{key}` is not one of its fields (entries_max, commission, slippage)",
        /// A key the trading-names step 2 renamed (`crate::tactics`'s `RENAMED_DEFAULTS`), `now` what to write.
        Renamed { key: String, now: String } => "rhai.defaults.renamed": "defaults: `{key}` {now}",
        /// `entries_max` that is no number.
        NotANumber { key: String } => "rhai.defaults.not_a_number": "defaults: `{key}` must be a number",
        /// `entries_max` with a fraction or below zero.
        EntriesMaxNotWhole => "rhai.defaults.entries_max_not_whole":
            "defaults: `entries_max` is a whole number of entries",
        /// A cost map's kind whose amount is no number >= 0.
        CostAmount { param: String, kind: String } => "rhai.defaults.cost_amount":
            "defaults: `{param}.{kind}` must be a number >= 0",
    }
}

vike_errors::error_enum! {
    /// A standard-library function every engine's sandbox (`crate::engine::host`'s `sandboxed_engine`) refuses.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalRhaiScript with ids RefusalRhaiScriptId {
        /// `sleep(n)`/`sleep(x)`: rhai's would block the script's thread past the operations limit.
        SleepUnavailable => "rhai.script.sleep_unavailable": "`sleep` is not available to scripts",
    }
}

vike_errors::error_enum! {
    /// A trade size a script writes wrong (`vike_model::TradeSize`: its five functions, `.size(..)`,
    /// `strategy.order_units_for`, and `fn defaults()`, which states none).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalRhaiSize with ids RefusalRhaiSizeId {
        /// A size function handed something that is no number.
        NotANumber { kind: String } => "rhai.size.not_a_number": "{kind}(x) takes a number, as {kind}(10)",
        /// `percent_risk_atr(x, atr)` with an `atr` that is no whole number of bars from 1.
        AtrNotLength { atr: i64 } => "rhai.size.atr_not_length":
            "percent_risk_atr(x, {atr}): the ATR's length is a whole number of bars from 1, as percent_risk_atr(1, 14)",
        /// `.size(v)` on an entry or an order with a `v` that is neither a number nor a size.
        NotASize => "rhai.size.not_a_size":
            ".size(size) takes a number of units or a size: order_units(0.5), percent_of_equity(10), \
             order_value(500), percent_risk(1), percent_risk_atr(1, 14)",
        /// `.size(v)` on a close or an exit with a `v` that is no number.
        NotUnits => "rhai.size.not_units": ".size(units) on a close or an exit takes a number of units",
        /// `strategy.order_units_for(size, price)` with a `price` that is no number.
        PriceNotANumber => "rhai.size.price_not_a_number":
            "strategy.order_units_for(size, price): the price is a number",
        /// `fn defaults()` stating `size`: the size is the strategy's setting.
        InDefaults => "rhai.size.in_defaults":
            "defaults: `size` is no default of the script's: the size is the strategy's setting, `[params.size]` in \
             the file's header (`type = \"size\"`, `default = {{ percent_of_equity = 10 }}`), or `.size(..)` on an \
             entry",
    }
}
