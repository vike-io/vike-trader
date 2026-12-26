//! The refusals the order language words for a rule's author, declared once (`vike_errors::error_enum!`,
//! decision 0301): each variant carries its ONE text and its id, published in the workspace's `refusals.json`
//! (`crates/vike-backend/tests/refusal_catalog.rs`). A verb's refusal reaches the broker's denial TYPED, as its
//! `error_code()` (`OrderBroker::deny`'s `error`, SPEC_NO_TEXT §2.2): a screen puts it into these words.

vike_errors::error_enum! {
    /// A rule's NAME the language refuses (`Books::register`, `crate::Name`'s "one id, one label").
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalTacticsName with ids RefusalTacticsNameId {
        /// A known id arriving under another label: two names the language could not tell apart.
        SharedId { known: String, name: String } => "tactics.name.shared_id":
            "two names share one id: {known} and {name}, so the language cannot tell them apart: rename one: \
             order refused",
    }
}

vike_errors::error_enum! {
    /// An order the language refuses for terms no order kind states, or under a name that states no side
    /// (`crate::Tactics`' `kind_of` and `side_of`): nothing is sent, and the broker ends it `Denied` with this.
    /// `name` is the order as it is shown: its own label, else its name's.
    #[derive(Debug, Clone, PartialEq)]
    pub enum RefusalTacticsOrder with ids RefusalTacticsOrderId {
        /// `.here()` on an order that is not a plain market one.
        HereNotMarket { name: String } => "tactics.order.here_not_market":
            "order \"{name}\": .here() fills at this bar's close as a market order, so it states no .stop(), \
             .limit(), .chase() or .iceberg(): order refused",
        /// `.chase()` with a level or a visible size.
        ChaseWithTerms { name: String } => "tactics.order.chase_with_terms":
            "order \"{name}\": .chase() rests at the touch, so it states no .stop(), .limit() or .iceberg(): \
             order refused",
        /// `.iceberg(display)` on a limit, `display` not above zero (a hidden order).
        IcebergNoSlice { name: String, display: f64 } => "tactics.order.iceberg_no_slice":
            "order \"{name}\": .iceberg({display}) shows no slice: the visible size must be above zero (a hidden \
             order is refused): order refused",
        /// `.iceberg(display)` with no limit, or with a stop.
        IcebergNotLimit { name: String, display: f64 } => "tactics.order.iceberg_not_limit":
            "order \"{name}\": .iceberg({display}) is a limit's visible size, so it needs .limit(level) and no \
             .stop(): order refused",
        /// An entry or an order under a declared name, which states no side.
        NameStatesNoSide { name: String } => "tactics.order.name_states_no_side":
            "order \"{name}\": a declared name states no side, so an entry or an order under it is entry(Long) or \
             entry(Short), and more of a side Long.part(2): order refused",
        /// An entry or an order whose size (`vike_model::TradeSize`, written as a run writes it) floors below one
        /// lot at its price: never sent as 0, which would only close the opposite position.
        SizeBelowLot { name: String, size: String, price: f64 } => "tactics.order.size_below_lot":
            "order \"{name}\": a size of {size} at {price} is less than one lot: raise the size, or size it in \
             units (`order_units`): order refused",
        /// A `percent_risk` size whose entry's exit, in the same pass, states no protective stop.
        SizeNeedsStop { name: String, size: String } => "tactics.order.size_needs_stop":
            "order \"{name}\": a size of {size} is the loss to its protective stop, and no exit of this entry \
             states one in the same pass: issue `strategy.exit(..).stop(level)` (or `.percent_stop(percent)`) right \
             after the entry: order refused",
        /// A `percent_risk` size whose stop is on the entry's own side of its price, or at it.
        SizeStopWrongSide { name: String, size: String, stop: f64, price: f64 } =>
            "tactics.order.size_stop_wrong_side":
            "order \"{name}\": a size of {size} is the loss to its protective stop, and the stop {stop} is not on \
             the losing side of the entry's price {price} (below it for a buy, above it for a sell): order refused",
        /// A `percent_risk_atr` size before the ATR over the rule's own bars has its length of bars, or while it
        /// moves nothing.
        SizeNeedsAtr { name: String, size: String } => "tactics.order.size_needs_atr":
            "order \"{name}\": a size of {size} is the loss on one ATR of the rule's own bars, and that ATR does \
             not have its bars yet (or moves nothing): order refused",
        /// `refusal` of a re-issued order, which also cancels the order resting under its name and leg (`label`).
        RestingCancelled { refusal: Box<RefusalTacticsOrder>, label: String } => "tactics.order.resting_cancelled":
            "{refusal}; the order resting under \"{label}\" is cancelled",
    }
}

vike_errors::error_enum! {
    /// A restart's saved book the run refuses (`crate::saved`'s `load`), having loaded none of it: the core starts the
    /// strategy on an empty book and logs this (`vike_model::StrategyStateRefusal` carries its words).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalTacticsSaved with ids RefusalTacticsSavedId {
        /// A book saved in another form than this build reads (`crate::saved`'s `SAVED_VERSION`).
        Version { saved: u32, reads: u32 } => "tactics.saved.version":
            "the saved order book is version {saved}, this build reads {reads}: the strategy starts with an empty book",
        /// A book of a symbol the run no longer trades (`crate::RuleRun::trades`).
        SymbolGone { symbol: String } => "tactics.saved.symbol_gone":
            "the saved order book holds \"{symbol}\", which this strategy no longer trades: the strategy starts with \
             an empty book",
    }
}
