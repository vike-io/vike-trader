//! **The order language's REFERENCE**: one describing row per verb, option and read a strategy writes through
//! [`Tactics`](crate::Tactics) and its builders, each with its spelling per language (`Spelling`: the call a reader
//! copies, what comes back, one line on what it means), and the rows a RUST rule alone writes: the [`Rule`](crate::Rule)
//! trait and the file's entries ([`RULE`]), the bar it reads ([`BAR`]), how it reads a knob ([`KNOBS`]) and an
//! indicator ([`INDICATORS`]), and the low level the few files below the language are written in ([`LOW_LEVEL`]).
//! What the backtesthub's `StrategyCatalog` answers (`reference`) and `vike-trader backtest script-api` prints (its
//! Rhai rows), so a reader is told the surface by the build that runs it.
//!
//! ⚠ **A describing table over the language, not a second language.** The rows live here because the language is this
//! crate's: a Rhai script spells it on its `strategy` object (`crates/vike-rhai/src/tactics.rs`'s `register`) and a
//! Rust rule calls the same methods. Checks hold every table, both ways (`reference_tests.rs` here): the order
//! language's names to the methods `Tactics`, its builders, `TacticsInput` and `Name` declare, each Rust spelling to a
//! method of the language; [`RULE`] to the `Rule` trait and the entries the strategy builder looks for; [`BAR`] to
//! `vike_marketdata::Bar`'s fields; [`KNOBS`] to the reads of `vike_model::params`; [`INDICATORS`] to
//! `vike_indicators::strategy_kit::IndicatorLine`; [`LOW_LEVEL`] to `vike_model::Strategy` and `OrderBroker`'s order
//! verbs. vike-rhai holds the `rhai` spellings to the names its object binds
//! (`crates/vike-rhai/src/reference_tests.rs`'s `the_strategy_rows_are_exactly_the_objects_names`).
//!
//! The Rust-only tables describe other crates' types and live HERE because the row type does: `vike_marketdata`,
//! `vike_model` and `vike_indicators` sit at or below this crate's layer and cannot name it, so each of those tables
//! reads its owner's source in its check instead. The Rhai host's own rows (its hooks, its bar reads, `param`) are
//! vike-rhai's (`crates/vike-rhai/src/reference.rs`'s `RHAI_HOST`), the ONE list a reader iterates (both languages,
//! grouped by kind) being that crate's `rows`, the one crate that sees every table.
//!
//! A Rust spelling's `note` is empty where the row's Rhai note means both, and says the whole row in Rust's terms
//! where Rust differs, so either note alone is a reader's meaning (`reference_tests.rs`'s
//! `every_rust_spelling_names_its_row_and_says_what_it_returns` keeps a borrowed one free of Rhai's words). A row Rust
//! has no method for keeps `rust: None`: the walks `count`, `closed_count` and `closed_trade`, a Rhai script's way past
//! its capped arrays (`reference_tests.rs`'s `RHAI_ONLY`).

/// Which family a row belongs to, in print order ([`ReferenceKind::ALL`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReferenceKind {
    /// A hook the strategy DEFINES and the host CALLS (a Rust rule's trait methods and its file's entries too).
    Hook,
    /// A read of the bar the strategy runs on (a Rhai script's global reads, a Rust rule's `bar` fields).
    Read,
    /// A sweepable knob (a Rhai script's `param`, a Rust file's `Params` reads).
    Knob,
    /// How a Rust rule reads an indicator (a Rhai script's indicators are the catalog's `indicators`).
    Indicator,
    /// A verb of the `strategy` object: a script's only orders.
    StrategyVerb,
    /// An option a verb's builder takes, chained onto that verb.
    StrategyOption,
    /// A read of the `strategy` object.
    StrategyRead,
    /// The low level below the order language (`vike_model::Strategy` over an `OrderBroker`), for the few Rust files
    /// that drive the broker themselves.
    LowLevel,
}

impl ReferenceKind {
    /// Every kind, in print order.
    pub const ALL: [ReferenceKind; 8] = [
        ReferenceKind::Hook,
        ReferenceKind::Read,
        ReferenceKind::Knob,
        ReferenceKind::Indicator,
        ReferenceKind::StrategyVerb,
        ReferenceKind::StrategyOption,
        ReferenceKind::StrategyRead,
        ReferenceKind::LowLevel,
    ];

    /// The kind's word: what `script-api --json` and the catalog's `reference` carry as `kind`.
    pub const fn word(self) -> &'static str {
        match self {
            ReferenceKind::Hook => "hook",
            ReferenceKind::Read => "read",
            ReferenceKind::Knob => "knob",
            ReferenceKind::Indicator => "indicator",
            ReferenceKind::StrategyVerb => "strategy-verb",
            ReferenceKind::StrategyOption => "strategy-option",
            ReferenceKind::StrategyRead => "strategy-read",
            ReferenceKind::LowLevel => "low-level",
        }
    }
}

/// How one language writes a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spelling {
    /// The call form, argument names included (a Rust spelling's with their types): what a reader copies.
    pub call: &'static str,
    /// What comes back, in the types that language sees. `nothing` for a verb and a hook.
    pub returns: &'static str,
    /// One line on what it means, or what it refuses. A Rust spelling of a row Rhai spells too is empty where the Rhai
    /// note means both, and says the whole row in Rust's terms where Rust differs.
    pub note: &'static str,
}

/// One callable (or, for [`ReferenceKind::Hook`], one definable) name, spelled per language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReferenceRow {
    /// The name, the same in every language.
    pub name: &'static str,
    pub kind: ReferenceKind,
    /// A Rhai script's spelling, `None` for a row a Rust rule alone writes.
    pub rhai: Option<Spelling>,
    /// A Rust rule's spelling, `None` for a row a Rhai script alone writes.
    pub rust: Option<Spelling>,
}

/// Every table of this crate, the order language first: what `crates/vike-rhai/src/reference.rs`'s `rows` merges with
/// its host's rows, by kind.
pub const TABLES: [&[ReferenceRow]; 6] = [ORDER_LANGUAGE, RULE, BAR, KNOBS, INDICATORS, LOW_LEVEL];

/// A Rust spelling of a row both languages write.
const fn rust(call: &'static str, returns: &'static str, note: &'static str) -> Option<Spelling> {
    Some(Spelling { call, returns, note })
}

/// The Rust spelling of a builder option, which answers the builder it was chained onto.
const fn option(call: &'static str, note: &'static str) -> Option<Spelling> {
    rust(call, "&mut Self", note)
}

/// A row a Rust rule alone writes.
const fn rust_only(
    name: &'static str,
    kind: ReferenceKind,
    call: &'static str,
    returns: &'static str,
    note: &'static str,
) -> ReferenceRow {
    ReferenceRow { name, kind, rhai: None, rust: rust(call, returns, note) }
}

/// THE order language's rows: the `strategy` object's verbs, their options and its reads, in print order; the rows
/// with no Rhai spelling are methods a Rust rule alone calls (Rhai's object takes its symbols by name and its names
/// from `names Guard;`).
///
/// Every row is of a `Strategy*` kind (`reference_tests.rs`'s `every_row_is_the_strategy_objects`). The global order
/// functions (`buy`, `sell`, `market`, `limit`) have no row: they were removed on 2026-11-10 and a script calling one is
/// refused at load (`crates/vike-rhai/src/strategy.rs`'s `REMOVED_FUNCTIONS`).
pub const ORDER_LANGUAGE: &[ReferenceRow] = &[
    ReferenceRow {
        name: "entry",
        kind: ReferenceKind::StrategyVerb,
        rhai: Some(Spelling {
            call: "strategy.entry(name)",
            returns: "Entry",
            note: "an entry under name, on its side (Long buys, Short sells, Long.part(2) is a second long), a market order unless .stop or .limit sets a level. It closes the opposite position first and counts against the header's entries_max; naming it again replaces it.",
        }),
        rust: rust(
            "strategy.entry(name: impl Into<Name>)",
            "&mut TacticsEntry",
            "an entry under name, on its side (Long buys, Short sells, Long.part(2) is a second long), a market order unless .stop or .limit sets a level. It closes the opposite position first and counts against the header's entries_max; naming it again replaces it. A name is a type, never text: Long or Short (use vike_model::OrderSide::{Long, Short}), Long.part(2), or a vike_tactics::names! constant, which states no side, so an entry under one is refused by name.",
        ),
    },
    ReferenceRow {
        name: "order",
        kind: ReferenceKind::StrategyVerb,
        rhai: Some(Spelling {
            call: "strategy.order(name)",
            returns: "Order",
            note: "a plain order under name, on its side, exactly the size stated: neither an entry nor a close.",
        }),
        rust: rust("strategy.order(name: impl Into<Name>)", "&mut TacticsOrder", ""),
    },
    ReferenceRow {
        name: "close",
        kind: ReferenceKind::StrategyVerb,
        rhai: Some(Spelling {
            call: "strategy.close(name)",
            returns: "Close",
            note: "closes what the entry name opened, with a market order; nothing when none is held.",
        }),
        rust: rust("strategy.close(name: impl Into<Name>)", "&mut TacticsClose", ""),
    },
    ReferenceRow {
        name: "close_all",
        kind: ReferenceKind::StrategyVerb,
        rhai: Some(Spelling {
            call: "strategy.close_all()",
            returns: "Close",
            note: "closes the whole position.",
        }),
        rust: rust("strategy.close_all()", "&mut TacticsClose", ""),
    },
    ReferenceRow {
        name: "exit",
        kind: ReferenceKind::StrategyVerb,
        rhai: Some(Spelling {
            call: "strategy.exit(name)",
            returns: "Exit",
            note: "a stop, a target and a trail protecting what the entry name opened (or will open); naming it again moves them. strategy.exit() with no name is an error.",
        }),
        rust: rust(
            "strategy.exit(name: impl Into<Name>)",
            "&mut TacticsExit",
            "a stop, a target and a trail protecting what the entry name opened (or will open); naming it again moves them. The name is required: there is no form without one.",
        ),
    },
    ReferenceRow {
        name: "cancel",
        kind: ReferenceKind::StrategyVerb,
        rhai: Some(Spelling {
            call: "strategy.cancel(name)",
            returns: "nothing",
            note: "cancels every order under name, an exit's legs included.",
        }),
        rust: rust("strategy.cancel(name: impl Into<Name>)", "nothing", ""),
    },
    ReferenceRow {
        name: "cancel_all",
        kind: ReferenceKind::StrategyVerb,
        rhai: Some(Spelling {
            call: "strategy.cancel_all()",
            returns: "nothing",
            note: "cancels every order of the current symbol.",
        }),
        rust: rust("strategy.cancel_all()", "nothing", ""),
    },
    ReferenceRow {
        name: "forecast",
        kind: ReferenceKind::StrategyVerb,
        rhai: Some(Spelling {
            call: "strategy.forecast(value, horizon_ms[, confidence])",
            returns: "nothing",
            note: "publishes a forecast for the current symbol (a finite value over a positive horizon in \
                   ms, a confidence in [0, 1]); no order moves, a backtest keeps it with the run.",
        }),
        rust: rust(
            "strategy.forecast(forecast: vike_model::Forecast)",
            "nothing",
            "publishes a forecast for the current symbol; no order moves, a backtest keeps it with the run. The forecast is built first, Forecast::new(value, horizon_ms, confidence: Option of f64), which answers an Err in words for a value that is not finite, a horizon that is not positive or a confidence outside [0, 1].",
        ),
    },
    ReferenceRow {
        name: "on",
        kind: ReferenceKind::StrategyVerb,
        rhai: Some(Spelling {
            call: "strategy.on(symbol)",
            returns: "Tactics",
            note: "makes a symbol fn trades() declares current until the next on or the hook's end, its verbs and reads with it: strategy.on(\"ETHUSDT\").entry(Long). \"\" is the run's own, where each hook starts. Live, the mount declares what fn trades() names and refuses an order on any other symbol.",
        }),
        rust: rust(
            "strategy.on(symbol: SymbolId)",
            "&mut Tactics",
            "makes symbol current until the next on or the hook's end, its verbs and reads with it: strategy.on(eth).entry(Long). It takes the id strategy.symbol_of(name) answers (ask once, keep it), SymbolId::OWN the run's own. A rule file is run on its mount's symbol alone (it has no twin of a script's fn trades()), so live an order on any other symbol is refused.",
        ),
    },
    ReferenceRow {
        name: "size",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".size(size)",
            returns: "the same builder",
            note: "on entry and order: the size instead of the strategy's size setting: order_units(0.5) (a bare number is units, sent as stated), percent_of_equity(5), order_value(500) (money in the account's currency), percent_risk(1) (the loss to the stop the entry's exit states in the same pass) or percent_risk_atr(1, 14) (the loss on one ATR of the rule's own bars). Worked out at the entry's price (the last price, a limit's or a stop's level) and floored to the lot; one under a lot is refused by name. On close and exit: at most this many units of what is held. strategy.size() is the size the run resolved (the size setting, else 10% of equity), for an order sized at a price of its own: strategy.order_units_for(strategy.size(), level).",
        }),
        rust: option(
            ".size(size: impl Into<TradeSize>)",
            "on entry and order: the size instead of the strategy's size setting, a vike_model::TradeSize built by its function: order_units(0.5) (an f64 is units, sent as stated), percent_of_equity(5.0), order_value(500.0) (money in the account's currency), percent_risk(1.0) (the loss to the stop the entry's exit states in the same pass) or percent_risk_atr(1.0, 14) (the loss on one ATR of the rule's own bars). Worked out at the entry's price (the last price, a limit's or a stop's level) and floored to the lot; one under a lot is refused by name. On close and exit: .size(qty: f64), at most this many units of what is held. strategy.size() is the size the run resolved (the size setting, else 10% of equity), for an order sized at a price of its own: sizing.order_units_for(strategy.size(), level).",
        ),
    },
    ReferenceRow {
        name: "stop",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".stop(level)",
            returns: "the same builder",
            note: "on entry and order: rest as a stop at level (with .limit too, a stop-limit). On exit: the stop-loss level.",
        }),
        rust: option(".stop(level: f64)", ""),
    },
    ReferenceRow {
        name: "limit",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".limit(level)",
            returns: "the same builder",
            note: "on entry and order: rest as a limit at level.",
        }),
        rust: option(".limit(level: f64)", ""),
    },
    ReferenceRow {
        name: "chase",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".chase()",
            returns: "the same builder",
            note: "on entry and order: rest pegged to the order's own side of the touch (the best bid for a buy, the best ask for a sell), following it as it moves; it states no level, so with stop, limit or iceberg the order is refused by name (a Denied order event).",
        }),
        rust: option(".chase()", ""),
    },
    ReferenceRow {
        name: "iceberg",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".iceberg(visible)",
            returns: "the same builder",
            note: "on entry and order, with limit: show only visible of the order's size. Without a limit, with a stop, or with a visible not above zero (a hidden order) the order is refused by name (a Denied order event).",
        }),
        rust: option(".iceberg(visible: f64)", ""),
    },
    ReferenceRow {
        name: "group",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".group(name)",
            returns: "the same builder",
            note: "on entry, order and exit: when one order of the group fills, the others are cancelled.",
        }),
        rust: option(".group(name: impl Into<Name>)", ""),
    },
    ReferenceRow {
        name: "label",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".label(text)",
            returns: "the same builder",
            note: "on entry, order and exit: the text the order is shown by instead of its name's (Long, Long 2). Display only: never compared.",
        }),
        rust: option(".label(text: &str)", ""),
    },
    ReferenceRow {
        name: "part",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: "Long.part(n)",
            returns: "Name",
            note: "the n-th name of a side (or of a declared name), labelled Long n: more entries of one side, a second exit of one lots.",
        }),
        rust: rust(
            "Long.part(n: u32)",
            "Name",
            "the n-th name of a side (or of a declared name), labelled Long n: more entries of one side, a second exit of one lots. On a side it is the trait vike_tactics::Part, which must be in scope; Name::part numbers any name.",
        ),
    },
    rust_only(
        "names",
        ReferenceKind::StrategyOption,
        "vike_tactics::names!(Guard)",
        "a const Guard: Name",
        "declares names of the rule's own beside Long and Short, each labelled by its identifier: names!(Guard, Target), then strategy.exit(Guard).from(Long). A declared name states no side, so an entry or an order under one is refused by name.",
    ),
    rust_only(
        "side",
        ReferenceKind::StrategyOption,
        "name.side()",
        "Option<OrderSide>",
        "the side an entry under this name takes: Long, Short and their parts their own, None for a declared name (a lot's: lot.name.side()).",
    ),
    ReferenceRow {
        name: "here",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".here()",
            returns: "the same builder",
            note: "on close: fill at this bar's close, not with the next market fill.",
        }),
        rust: option(
            ".here()",
            "on close, and on a market entry too: fill at this bar's close, not with the next market fill. An entry with a level, a chase or an iceberg is then refused by name, and an exit issued with it waits for its fill.",
        ),
    },
    ReferenceRow {
        name: "from",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".from(name)",
            returns: "the same builder",
            note: "on exit: protect what the entry name opened, instead of the exit's own name.",
        }),
        rust: option(".from(name: impl Into<Name>)", ""),
    },
    ReferenceRow {
        name: "take",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".take(level)",
            returns: "the same builder",
            note: "on exit: the target, a limit at level.",
        }),
        rust: option(".take(level: f64)", ""),
    },
    ReferenceRow {
        name: "percent_stop",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".percent_stop(pct)",
            returns: "the same builder",
            note: "on exit: a stop pct percent from the entry price, against the position.",
        }),
        rust: option(".percent_stop(pct: f64)", ""),
    },
    ReferenceRow {
        name: "percent_take",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".percent_take(pct)",
            returns: "the same builder",
            note: "on exit: a target pct percent from the entry price, with the position.",
        }),
        rust: option(".percent_take(pct: f64)", ""),
    },
    ReferenceRow {
        name: "trail",
        kind: ReferenceKind::StrategyOption,
        rhai: Some(Spelling {
            call: ".trail(#{ after_ticks, by_ticks })",
            returns: "the same builder",
            note: "on exit: a trailing stop that cannot fire until the price is after_ticks ticks past the entry, then follows the best price by_ticks behind (with by_ticks 0, it exits at the first touch of that level).",
        }),
        rust: option(".trail(TacticsTrail { after_ticks: f64, by_ticks: f64 })", ""),
    },
    ReferenceRow {
        name: "position",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.position()",
            returns: "f64",
            note: "the signed position, negative short.",
        }),
        rust: rust("strategy.position()", "f64", ""),
    },
    rust_only(
        "symbol",
        ReferenceKind::StrategyRead,
        "strategy.symbol()",
        "SymbolId",
        "the symbol the verbs and reads act on: the run's own (SymbolId::OWN), or the one strategy.on made current.",
    ),
    rust_only(
        "symbol_of",
        ReferenceKind::StrategyRead,
        "strategy.symbol_of(name: &str)",
        "Option<SymbolId>",
        "the id of the symbol named name (\"\" the run's own): what on, position_of and price_of take. It searches by name, so ask once and keep the id; None for a symbol the broker does not trade.",
    ),
    ReferenceRow {
        name: "position_of",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.position_of(symbol)",
            returns: "f64",
            note: "the signed position of the run's own symbol or one fn trades() declares, whichever is current.",
        }),
        rust: rust(
            "strategy.position_of(symbol: SymbolId)",
            "f64",
            "the signed position of symbol, an id strategy.symbol_of(name) answered, whichever is current.",
        ),
    },
    ReferenceRow {
        name: "avg_entry_price",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.avg_entry_price()",
            returns: "f64",
            note: "the average entry price of the open lots, oldest first out; NaN when none is open.",
        }),
        rust: rust("strategy.avg_entry_price()", "f64", ""),
    },
    ReferenceRow {
        name: "equity",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling { call: "strategy.equity()", returns: "f64", note: "account equity." }),
        rust: rust("strategy.equity()", "f64", ""),
    },
    ReferenceRow {
        name: "trading_status",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.trading_status()",
            returns: "TradingStatus",
            note: "the account's right to trade for the CURRENT symbol (strategy.on(symbol) moves it), as the hook started: .state, .cause (() while Active), .route, .since.",
        }),
        rust: rust(
            "strategy.trading_status()",
            "vike_model::TradingStatus",
            "the account's right to trade for the CURRENT symbol (strategy.on moves it), now: .state(), .cause() (None while Active), .route(), .since_ms().",
        ),
    },
    rust_only(
        "sizing",
        ReferenceKind::StrategyRead,
        "strategy.sizing()",
        "TacticsSizing",
        "what a size is worked out from, now: the equity, the contract's value, the header's commission, the run's slippage and quantity step. .order_units_for(size, price) -> Result<f64, TradeSize> is the units a vike_model::TradeSize is at price (sizing.order_units_for(percent_of_equity(10.0), bar.close), order_value(500.0) the same way), floored to the lot, Ok(0.0) under one; a percent_risk or percent_risk_atr size has no stop or ATR here and comes back as Err(size), which .size(..) takes as the size itself; .floor(qty), .slipped(side, price).",
    ),
    ReferenceRow {
        name: "order_units_for",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.order_units_for(size, price)",
            returns: "f64 or TradeSize",
            note: "the units size is at price, as the hook started: order_units_for(percent_of_equity(10), close()), order_value(500) the same way, with the header's commission in a percent and floored to the lot, 0.0 under one. percent_risk and percent_risk_atr have no stop or ATR here: the size itself comes back, never a number, and .size(..) takes it, so the entry sizes it at its own stop or ATR.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "price",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.price()",
            returns: "f64",
            note: "the last mark of the symbol.",
        }),
        rust: rust("strategy.price()", "f64", ""),
    },
    rust_only(
        "window",
        ReferenceKind::StrategyRead,
        "strategy.window()",
        "Option<(i64, i64)>",
        "the run's trading window, (from_ms, to_ms) with to_ms its last bar; None on a paper or live mount, which has no end. A rule reads its run's clock here, never a date of its own.",
    ),
    ReferenceRow {
        name: "price_of",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.price_of(symbol)",
            returns: "f64",
            note: "the last mark of the run's own symbol or one fn trades() declares, whichever is current.",
        }),
        rust: rust(
            "strategy.price_of(symbol: SymbolId)",
            "f64",
            "the last mark of symbol, an id strategy.symbol_of(name) answered, whichever is current.",
        ),
    },
    rust_only(
        "symbols",
        ReferenceKind::StrategyRead,
        "strategy.symbols()",
        "SymbolIds",
        "the run's symbol universe, its ids in the run's order, the own first: an iterator of ids that allocates nothing, empty on a broker with no universe. strategy.symbol_name(id) is each one's text.",
    ),
    rust_only(
        "symbol_name",
        ReferenceKind::StrategyRead,
        "strategy.symbol_name(symbol: SymbolId)",
        "&str",
        "the text of symbol, for a log line or a display, never a decision; \"\" for an id past the universe.",
    ),
    rust_only(
        "contract_value",
        ReferenceKind::StrategyRead,
        "strategy.contract_value(symbol: SymbolId)",
        "Option<vike_model::ContractValue>",
        "what one unit of symbol's quantity is worth, its kind and factor as the engine's ledger books it; None where the broker cannot answer for it.",
    ),
    rust_only(
        "index",
        ReferenceKind::StrategyRead,
        "strategy.index()",
        "usize",
        "the engine's step index now: bars processed so far minus one.",
    ),
    rust_only(
        "now",
        ReferenceKind::StrategyRead,
        "strategy.now()",
        "i64",
        "the engine's time now, in epoch ms: on a bar, the bar's close; in after_fill, the fill's.",
    ),
    rust_only(
        "perp_metrics",
        ReferenceKind::StrategyRead,
        "strategy.perp_metrics(input: InputId)",
        "&[PerpMetric]",
        "every row seen by now, oldest first, of the perp-metrics input at its place among Rule::inputs (vike_model::InputId::nth(i), a perp_metrics:VENUE:SYMBOL name), each field None where no producer set it; empty before its first row and for a place naming a bar input.",
    ),
    rust_only(
        "quote_vwap",
        ReferenceKind::StrategyRead,
        "strategy.quote_vwap(symbol: SymbolId, side: OrderSide, qty: f64)",
        "Option<f64>",
        "the volume-weighted price qty units on side would pay against symbol's resting book now; None where there is no book or its depth does not cover qty: do not trade that size, never read it as the last price.",
    ),
    rust_only(
        "depth_within_price",
        ReferenceKind::StrategyRead,
        "strategy.depth_within_price(symbol: SymbolId, side: OrderSide, limit_px: f64)",
        "f64",
        "the size displayed on side of symbol's book at limit_px or better, what to size down to; 0.0, nothing available, where there is no book.",
    ),
    ReferenceRow {
        name: "open_trades",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.open_trades()",
            returns: "array of maps",
            note: "the open lots, oldest first, each #{ name, side, qty, price, entry_timestamp }.",
        }),
        rust: rust(
            "strategy.open_trades()",
            "&[TacticsBookLot]",
            "the open lots, oldest first, each a TacticsBookLot { name, side, qty, price, entry_timestamp }.",
        ),
    },
    rust_only(
        "bindings",
        ReferenceKind::StrategyRead,
        "strategy.bindings()",
        "&[TacticsBookBinding]",
        "the entries still bound, oldest first, each { name, side, entry_ms, price, size, left }: what the header's [run] bound_exits option keeps.",
    ),
    ReferenceRow {
        name: "snap_stop",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.snap_stop(side, price)",
            returns: "f64",
            note: "where a stop at price lands on the tick grid: a buy stop up, a sell stop down.",
        }),
        rust: rust("strategy.snap_stop(side: OrderSide, price: f64)", "f64", ""),
    },
    ReferenceRow {
        name: "snap_limit",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.snap_limit(side, price)",
            returns: "f64",
            note: "where a limit at price lands on the tick grid: a buy limit down, a sell limit up.",
        }),
        rust: rust("strategy.snap_limit(side: OrderSide, price: f64)", "f64", ""),
    },
    rust_only(
        "tick",
        ReferenceKind::StrategyRead,
        "strategy.tick()",
        "Option<f64>",
        "the tick the two snaps and a trail use: the run's, else the broker's grid; None when neither is known.",
    ),
    ReferenceRow {
        name: "input",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.input(name)",
            returns: "Input",
            note: "an input fn inputs() names, as of now: .close() and the reads below are its last closed bar's; () before one closes or for an undeclared name, never NaN.",
        }),
        rust: rust(
            "strategy.input(name: &'static str)",
            "TacticsInput<'_>",
            "an input Rule::inputs declares, as of now: .close() and the reads below are its last closed bar's, None before one closes or for an undeclared name, never NaN.",
        ),
    },
    rust_only(
        "input_at",
        ReferenceKind::StrategyRead,
        "strategy.input_at(place: InputId)",
        "TacticsInput<'_>",
        "the input at its place among Rule::inputs (vike_model::InputId::nth(i)), as strategy.input reads it: the door of a front end that holds the places itself.",
    ),
    rust_only(
        "input_whole",
        ReferenceKind::StrategyRead,
        "strategy.input_whole(name: &'static str)",
        "Option<&[Bar]>",
        "the input's WHOLE series, the bars still to come included: the one read into the future. None on paper, live, and in a backtest of a file whose header does not say runs_on = \"backtest\". Copied across a file's boundary on every call: read it once.",
    ),
    ReferenceRow {
        name: "open",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.input(name).open()",
            returns: "f64 or ()",
            note: "the input's last closed bar's open (.high(), .low(), .close() and .volume() alike).",
        }),
        rust: rust("strategy.input(name).open()", "Option<f64>", ""),
    },
    ReferenceRow {
        name: "high",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.input(name).high()",
            returns: "f64 or ()",
            note: "the input's last closed bar's high.",
        }),
        rust: rust("strategy.input(name).high()", "Option<f64>", ""),
    },
    ReferenceRow {
        name: "low",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.input(name).low()",
            returns: "f64 or ()",
            note: "the input's last closed bar's low.",
        }),
        rust: rust("strategy.input(name).low()", "Option<f64>", ""),
    },
    ReferenceRow {
        name: "volume",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.input(name).volume()",
            returns: "f64 or ()",
            note: "the input's last closed bar's volume.",
        }),
        rust: rust("strategy.input(name).volume()", "Option<f64>", ""),
    },
    ReferenceRow {
        name: "time",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.input(name).time()",
            returns: "i64 or ()",
            note: "when the input's last closed bar opened, in epoch ms.",
        }),
        rust: rust("strategy.input(name).time()", "Option<i64>", ""),
    },
    ReferenceRow {
        name: "bars",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.input(name).bars(n)",
            returns: "array of maps",
            note: "the input's last n closed bars, oldest first, each #{ time, open, high, low, close, volume }; at most 682 (one array's limit): walk more with count() and bar(i).",
        }),
        rust: rust(
            "strategy.input(name).bars(n: usize)",
            "&[Bar]",
            "the input's last n closed bars, oldest first, fewer while fewer have closed, with no cap: bars(usize::MAX) is every one.",
        ),
    },
    ReferenceRow {
        name: "since",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.input(name).since(ts)",
            returns: "array of maps",
            note: "the input's closed bars opened at or after ts: on a bar, since(bar time) is the lower timeframe inside it; refused past 682 bars.",
        }),
        rust: rust(
            "strategy.input(name).since(ts: i64)",
            "&[Bar]",
            "the input's closed bars opened at or after ts, oldest first, with no cap: on a bar, since(bar.timestamp) is the lower timeframe inside it.",
        ),
    },
    ReferenceRow {
        name: "count",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.input(name).count()",
            returns: "i64",
            note: "how many closed bars of the input the run holds: what bar(i) walks.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "bar",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.input(name).bar(i)",
            returns: "map or ()",
            note: "the i-th closed bar, OLDEST FIRST (0 the oldest, -1 the newest), #{ time, open, high, low, close, volume }; () outside them. One map an answer, so any length walks.",
        }),
        rust: rust(
            "strategy.input(name).bar()",
            "Option<&Bar>",
            "the LAST closed bar, taking no index: the i-th, oldest first, is bars(usize::MAX).get(i).",
        ),
    },
    rust_only(
        "market_day",
        ReferenceKind::StrategyRead,
        "strategy.input(name).market_day()",
        "MarketDayKind",
        "whose trading day a frame built from the input is cut by: the run's own symbol's market as its broker names it (an FX pair's day from 17:00 New York), the UTC day for a coin; the frames of vike_tactics::higher read it themselves.",
    ),
    ReferenceRow {
        name: "closed_trades",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.closed_trades()",
            returns: "array of maps or ()",
            note: "the run's closed trades in closing order, as its closed-trade ledger booked them; () where the broker keeps none (paper, live); refused past 315 (one array's limit): walk more with closed_count() and closed_trade(i).",
        }),
        rust: rust(
            "strategy.closed_trades()",
            "Option<&[TradeClosedRow]>",
            "the run's closed trades in closing order, as its closed-trade ledger booked them, with no cap; None where the broker keeps no ledger, which is not \"nothing closed\".",
        ),
    },
    ReferenceRow {
        name: "closed_count",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.closed_count()",
            returns: "i64 or ()",
            note: "how many trades the run's ledger has closed; () where the broker keeps none.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "closed_trade",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.closed_trade(i)",
            returns: "map or ()",
            note: "the i-th closed trade, OLDEST FIRST (0 the first to close, -1 the last), with TradeClosedRow's fields; () outside them or where no ledger is kept.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "closed_net",
        kind: ReferenceKind::StrategyRead,
        rhai: Some(Spelling {
            call: "strategy.closed_net()",
            returns: "f64 or ()",
            note: "the net of the closed trades, added in closing order; () where the broker keeps no ledger.",
        }),
        rust: rust(
            "strategy.closed_net()",
            "Option<f64>",
            "the net of the closed trades, added in closing order; None where the broker keeps no ledger.",
        ),
    },
];

/// A Rust rule's own hooks: the [`Rule`](crate::Rule) trait's methods, and the entries its FILE exports for the host to
/// call (`crates/vike-strategy/src/file.rs`'s module doc, "The entry a file exports"; the low level's `events<B>` is
/// [`LOW_LEVEL`]'s). A Rhai script's hooks are vike-rhai's rows.
pub const RULE: &[ReferenceRow] = &[
    rust_only(
        "events",
        ReferenceKind::Hook,
        "pub fn events(params: &Params)",
        "Box<dyn Rule + Send>",
        "the file's entry: the host calls it with the run's [strategy.params] (vike_model::params::Params) and runs the rule on the mount's symbol with the header's [run] options. A file exports this or the low level's generic events, one entry under the one name.",
    ),
    rust_only(
        "vector",
        ReferenceKind::Hook,
        "pub fn vector(bars: &[Bar], params: &Params)",
        "Vec<Signal>",
        "optional, beside events: one vike_tactics::signal::Signal (Hold, Long, Short, Close) for every bar of the run, all at once and in the bars' order. Only a backtest whose profile says [run] engine = \"vector\" asks it: the vectorized kernel fills each signal at the next bar's open, at the strategy's size, and the result is labelled engine: vector. Such a run of a file with no vector is refused by name. Answer what events would trade (one SignalSource can state both); nothing checks that the two agree.",
    ),
    rust_only(
        "refuse",
        ReferenceKind::Hook,
        "pub fn refuse(params: &Params)",
        "Option<String>",
        "optional: a refusal of the whole params table in words, asked before the strategy is built; None takes them.",
    ),
    rust_only(
        "echo",
        ReferenceKind::Hook,
        "pub fn echo(params: &Params)",
        "Vec<(&'static str, String)>",
        "optional: what each declared key resolved to, in the header's order (the mount's effective-params line); echo(params, facts) is handed the mount's facts (vike_model::params::MountFacts) too.",
    ),
    rust_only(
        "defaults",
        ReferenceKind::Hook,
        "fn defaults(&self)",
        "RuleDefaults",
        "the defaults the verbs take where a call states none: RuleDefaults { entries_max, commission, slippage }, commission a vike_model::Commission and slippage a vike_model::Slippage, charged by a backtest unless the run sets the commission or slippage param. RuleDefaults::PLAIN is one entry a side, no commission and no slippage, so a rule states what differs: RuleDefaults { commission: Commission::percent(0.04), ..RuleDefaults::PLAIN }. The size an entry stating none takes is the strategy's size setting ([params.size] in the header, size in the run's [strategy.params]; 10% of equity without either), never a default here.",
    ),
    rust_only(
        "on_bar",
        ReferenceKind::Hook,
        "fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar)",
        "nothing",
        "runs on EVERY bar the run is fed, so indicators warm up; the verbs do nothing outside the run's trading window, so a rule never has to ask. A verb's order is sent when the next verb starts or the hook returns.",
    ),
    rust_only(
        "after_fill",
        ReferenceKind::Hook,
        "fn after_fill(&mut self, strategy: &mut Tactics<'_>, bar: &Bar)",
        "nothing",
        "optional: runs again right after one of the rule's own fills inside bar, once a bar has closed (never after a fill at a close), reading bar whole; what it issues works from the next point of that walk.",
    ),
    rust_only(
        "inputs",
        ReferenceKind::Hook,
        "fn inputs(&self)",
        "Vec<String>",
        "optional: the stored series the rule reads beside its own bars (strategy.input), each by name: \"1d\" its own symbol at another bar length, VENUE:SYMBOL:INTERVAL another series, LANE:VENUE:SYMBOL:INTERVAL a lane. Read once, before the run, which loads only these.",
    ),
];

/// What a Rust rule reads of its bar (`on_bar`'s `bar: &vike_marketdata::Bar`): the struct's fields, in declaration
/// order. ⚠ `Bar` is SDK boundary (a strategy file reads the host's bars in place): this table describes it and never
/// moves it.
pub const BAR: &[ReferenceRow] = &[
    rust_only(
        "timestamp",
        ReferenceKind::Read,
        "bar.timestamp",
        "i64",
        "when the bar OPENED, in epoch ms (UTC); it closes one interval later.",
    ),
    rust_only("open", ReferenceKind::Read, "bar.open", "f64", "the bar's first price."),
    rust_only("high", ReferenceKind::Read, "bar.high", "f64", "the bar's highest price."),
    rust_only("low", ReferenceKind::Read, "bar.low", "f64", "the bar's lowest price."),
    rust_only(
        "close",
        ReferenceKind::Read,
        "bar.close",
        "f64",
        "the bar's last price: on_bar runs at the bar's close.",
    ),
    rust_only(
        "volume",
        ReferenceKind::Read,
        "bar.volume",
        "f64",
        "the traded volume over the bar, in the instrument's size unit (the tick count for a bar built from quotes).",
    ),
    rust_only(
        "symbol",
        ReferenceKind::Read,
        "bar.symbol",
        "Option<Symbol>",
        "the instrument's bare symbol (an interned vike_marketdata::Symbol), as a backtest and a live mount stamp it; None for a bare series. bar.symbol.as_deref() == Some(\"BTCUSDT\") compares it.",
    ),
];

/// How a Rust file reads a knob: the `params` its entry is handed (`vike_model::params::Params`, the run's
/// `[strategy.params]`) and the value each key holds (`ParamValue`).
pub const KNOBS: &[ReferenceRow] = &[
    rust_only(
        "get",
        ReferenceKind::Knob,
        "params.get(key: &str)",
        "Option<&ParamValue>",
        "the value the run set for key ([strategy.params], or a sweep point), None when it set none: the rule then takes its own default, the one its header's [params.<key>] shows (the host never injects it). A key the header does not declare is refused before the rule is built.",
    ),
    rust_only(
        "contains_key",
        ReferenceKind::Knob,
        "params.contains_key(key: &str)",
        "bool",
        "whether the run set key at all.",
    ),
    rust_only(
        "as_f64",
        ReferenceKind::Knob,
        ".as_f64()",
        "Option<f64>",
        "a number, a float or an integer widened to one: the lenient read, params.get(\"len\").and_then(ParamValue::as_f64).unwrap_or(20.0).",
    ),
    rust_only(
        "as_float",
        ReferenceKind::Knob,
        ".as_float()",
        "Option<f64>",
        "a float only: a value written as an integer is absent to it.",
    ),
    rust_only(
        "as_integer",
        ReferenceKind::Knob,
        ".as_integer()",
        "Option<i64>",
        "an integer only: a value written 2.0 is absent to it.",
    ),
    rust_only("as_str", ReferenceKind::Knob, ".as_str()", "Option<&str>", "a text."),
    rust_only("as_bool", ReferenceKind::Knob, ".as_bool()", "Option<bool>", "a bool."),
    rust_only(
        "as_array",
        ReferenceKind::Knob,
        ".as_array()",
        "Option<&Vec<ParamValue>>",
        "a list, each item read with the same calls.",
    ),
    rust_only(
        "as_table",
        ReferenceKind::Knob,
        ".as_table()",
        "Option<&Params>",
        "a table, read with the same calls.",
    ),
];

/// How a Rust rule reads an indicator: `vike_indicators::strategy_kit::IndicatorLine`, a registry indicator by name, the
/// door most shipped files use.
pub const INDICATORS: &[ReferenceRow] = &[
    rust_only(
        "new",
        ReferenceKind::Indicator,
        "IndicatorLine::new(name: &str, params: &[f64])",
        "IndicatorLine",
        "a registry indicator by its registry name and parameters, IndicatorLine::new(\"sma\", &[20.0]), built in events() and kept in the rule's struct; an unknown name panics as the rule is built. The typed indicators of vike_indicators::indicators (Sma::new(20.0), answering a Result) are the other door, each with its own next.",
    ),
    rust_only(
        "next",
        ReferenceKind::Indicator,
        ".next(bar: &Bar)",
        "&[f64]",
        "feeds the bar and answers one value per output line, [0] the first, NaN while it warms up. Call it on every bar, before any branch: one skipped is a bar it never saw.",
    ),
];

/// The LOW LEVEL, for the few Rust files the order language does not reach: `vike_model::Strategy<B>` hooks a file
/// implements, and the order verbs of the `vike_model::OrderBroker` it is handed (each answering the
/// `vike_model::OrderStrategyId` it minted). Its other hooks and its reads are `vike_model::Strategy`'s and
/// `OrderBroker`'s own docs.
pub const LOW_LEVEL: &[ReferenceRow] = &[
    rust_only(
        "events",
        ReferenceKind::LowLevel,
        "pub fn events<B: OrderBroker + 'static>(params: &Params)",
        "Box<dyn Strategy<B> + Send>",
        "the low level's file entry, generic over the broker, instead of a rule's events(params): a vike_model::Strategy driving the broker itself. Written events(params, facts), it is handed the mount's facts (vike_model::params::MountFacts) too.",
    ),
    rust_only(
        "inputs",
        ReferenceKind::LowLevel,
        "fn inputs(&self)",
        "Vec<String>",
        "the stored series the strategy reads beside its own bars (broker.input_bars), as Rule::inputs names them. Read once, before the run.",
    ),
    rust_only(
        "symbols",
        ReferenceKind::LowLevel,
        "fn symbols(&self)",
        "Vec<String>",
        "the symbols it trades beside the one it is mounted on: live each is a leg of the mount, and an order on any other symbol is refused. Read once, before the mount.",
    ),
    rust_only(
        "on_start",
        ReferenceKind::LowLevel,
        "fn on_start(&mut self, broker: &mut B)",
        "nothing",
        "the strategy starts: once before the first bar in a backtest; live at each start of the node and at a resume, after a restart restored its state and its book.",
    ),
    rust_only(
        "on_bar",
        ReferenceKind::LowLevel,
        "fn on_bar(&mut self, broker: &mut B, bar: &Bar)",
        "nothing",
        "each closed bar of each of its series (the bar carries its symbol).",
    ),
    rust_only(
        "on_fill",
        ReferenceKind::LowLevel,
        "fn on_fill(&mut self, broker: &mut B, fill: &Fill)",
        "nothing",
        "an order this strategy placed filled, fully or partly (fill.order_strategy_id names it), with the position and equity as they stood after that fill.",
    ),
    rust_only(
        "on_order_event",
        ReferenceKind::LowLevel,
        "fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent)",
        "nothing",
        "a lifecycle event of one of its orders, by event.order_strategy_id (OrderEventKind: Accepted, Rejected, Denied, Canceled, Expired, Filled, ModifyDenied): every way a resting order ends comes through it.",
    ),
    rust_only(
        "on_order_resized",
        ReferenceKind::LowLevel,
        "fn on_order_resized(&mut self, broker: &mut B, order: OrderStrategyId, asked: f64, sent: f64)",
        "nothing",
        "an account rule of [risk] (the open-risk ceiling, the drawdown size cut) cut one of its orders before it left: order is the id its placing verb returned, asked the size asked, sent the size it went out with and fills at. Heard before the order's own first event.",
    ),
    rust_only(
        "on_stop",
        ReferenceKind::LowLevel,
        "fn on_stop(&mut self, broker: &mut B)",
        "nothing",
        "the strategy stops: when a backtest is over, or when the mount's not-active policy stopped it (what it sends may then close, never open). An unmount or a shutdown calls it never.",
    ),
    rust_only(
        "place",
        ReferenceKind::LowLevel,
        "broker.place(symbol: SymbolId, label: &str, side: i32, qty: f64, order: OrderPlacement, reduce_only: bool)",
        "OrderStrategyId",
        "places one order (side +1 buy, -1 sell, qty raw units) and answers its id, minted at the call: a refused order is heard Denied under it. The label is text for people, compared nowhere.",
    ),
    rust_only(
        "place_on_terms",
        ReferenceKind::LowLevel,
        "broker.place_on_terms(symbol: SymbolId, label: &str, side: i32, qty: f64, order: OrderPlacement, reduce_only: bool, terms: OrderTerms)",
        "OrderStrategyId",
        "places one order as place does, on its terms: its time in force (a gtd one with its expiry) and its release. Plain terms (OrderTerms::default: gtc, no expiry, no release) are place itself; an engine that works no termed order refuses any other by name, heard Denied.",
    ),
    rust_only(
        "place_exit_leg",
        ReferenceKind::LowLevel,
        "broker.place_exit_leg(symbol: SymbolId, joins: Option<OrderStrategyId>, label: &str, side: i32, qty: f64, order: OrderPlacement)",
        "OrderStrategyId",
        "a reduce-only leg of an exit, joining the exit whose first leg is joins (None for the first); nothing links the legs, the strategy cancels them.",
    ),
    rust_only(
        "place_at_close",
        ReferenceKind::LowLevel,
        "broker.place_at_close(symbol: SymbolId, label: &str, side: i32, qty: f64, reduce_only: bool)",
        "OrderStrategyId",
        "a market order that fills at THIS bar's close (live, a market order sent at the close).",
    ),
    rust_only(
        "place_close_from_fill",
        ReferenceKind::LowLevel,
        "broker.place_close_from_fill(symbol: SymbolId, label: &str, side: i32, qty: f64, level: f64)",
        "OrderStrategyId",
        "a reduce-only market close sent in reaction to a fill at level (a backtest fills it where the walk reaches level).",
    ),
    rust_only(
        "place_group",
        ReferenceKind::LowLevel,
        "broker.place_group(symbol: SymbolId, legs: Vec<(String, OrderListLeg)>)",
        "Vec<OrderStrategyId>",
        "one order list (OTO through a leg's parent, OCO or OUO through its contingency), judged and refused whole; one id per leg, in leg order.",
    ),
    rust_only(
        "modify",
        ReferenceKind::LowLevel,
        "broker.modify(order: OrderStrategyId, new_qty: Option<f64>, new_price: Option<f64>, new_trigger: Option<f64>)",
        "nothing",
        "modifies a working order in place, each None unchanged; an id naming none is heard ModifyDenied.",
    ),
    rust_only(
        "cancel",
        ReferenceKind::LowLevel,
        "broker.cancel(order: OrderStrategyId)",
        "nothing",
        "cancels the order the id names, of any kind; nothing for an id naming no working order.",
    ),
    rust_only(
        "deny",
        ReferenceKind::LowLevel,
        "broker.deny(symbol: SymbolId, label: &str, qty: f64, error: ErrorCode)",
        "OrderStrategyId",
        "refuses an order the strategy judged it cannot send: nothing is sent, and it ends Denied carrying error, heard as any refused order.",
    ),
    rust_only(
        "rebalance",
        ReferenceKind::LowLevel,
        "broker.rebalance(label: &str, legs: &[(SymbolId, f64)], options: RebalanceOptions)",
        "OrderStrategyId",
        "rebalances the mount to the legs' target weights of its equity, reductions first; one a mount, a new one replacing the one in flight. A broker that works none refuses it.",
    ),
    rust_only(
        "publish_forecast",
        ReferenceKind::LowLevel,
        "broker.publish_forecast(symbol: SymbolId, forecast: Forecast)",
        "nothing",
        "publishes a forecast for a symbol of the universe, beside the orders: nothing is sent.",
    ),
];

#[cfg(test)]
#[path = "reference_tests.rs"]
mod reference_tests;
