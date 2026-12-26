//! **The Rhai host's rows of the language reference, and the ONE list a reader iterates** ([`rows`]): this host's own
//! rows ([`RHAI_HOST`]: the hooks a script defines, the global reads, `param`) and vike-tactics' tables
//! (`crates/vike-tactics/src/reference.rs`'s `TABLES`: the order language a script and a Rust rule both write, then
//! what a Rust rule alone reads), merged by kind in print order. Here because this is the one crate that sees both. The
//! backtesthub's `StrategyCatalog` answers it whole as `reference`, one reference for both languages; `vike-trader
//! backtest script-api` renders its Rhai rows (a row with a `rhai` spelling), so a release install and a web page read
//! the surface from the build that runs the script.
//!
//! ⚠ **A describing table over exported rosters, not a second roster.** `reference_tests.rs` holds it to them both
//! ways: a global row to [`crate::HOST_FN_NAMES`] (what `crates/vike-rhai/src/engine/host.rs`'s `register_reads`
//! binds), a `strategy` row to [`crate::STRATEGY_FN_NAMES`] (what `crates/vike-rhai/src/tactics.rs`'s `register`
//! binds), a hook row to [`crate::HOOK_FORMS`] by call form. A row for a name the host does not bind advertises a call
//! that raises on every bar and self-disables the strategy; a bound name with no row is one nobody is told about, on a
//! release install with no source tree to read instead.
//!
//! The signatures were read from the registrations: `register_reads` binds eight `|| -> f64` getters plus `index`/`now`
//! as `|| -> i64` and `feed_status` as `|| -> FeedStatus`; `build_engine` binds `param(&str, Dynamic) -> f64`. A hook is
//! not a name the script calls, so `HOST_FN_NAMES` neither carries one nor should.

use vike_tactics::reference::{ReferenceKind, ReferenceRow, Spelling, TABLES};

/// Every row of both languages, in print order: kind by kind (`ReferenceKind::ALL`), [`RHAI_HOST`]'s then each of
/// vike-tactics' `TABLES` in turn, so the rows with a Rhai spelling keep the order the Rhai listing has always had.
pub fn rows() -> impl Iterator<Item = &'static ReferenceRow> {
    ReferenceKind::ALL.into_iter().flat_map(|kind| {
        std::iter::once(RHAI_HOST).chain(TABLES).flatten().filter(move |row| row.kind == kind)
    })
}

/// The rows a Rhai script writes, each with its spelling: what `vike-trader backtest script-api` prints.
pub fn rhai_rows() -> impl Iterator<Item = (&'static ReferenceRow, Spelling)> {
    rows().filter_map(|row| Some((row, row.rhai?)))
}

/// THIS host's rows: one per [`crate::HOOK_FORMS`] entry (the hooks), then one per [`crate::HOST_FN_NAMES`] entry
/// (the reads and `param`).
pub const RHAI_HOST: &[ReferenceRow] = &[
    ReferenceRow {
        name: "on_start",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_start()",
            returns: "nothing",
            note: "once, before the first bar. A hook the script does not define is skipped entirely, never attempted. It reads; it places no order.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "on_bar",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_bar()",
            returns: "nothing",
            note: "once per bar — where an indicator call has to live, because a conditionally-called indicator silently skips the bars it was not called on. It reads and computes; it places no order: orders go through fn on_bar(strategy).",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "on_tick",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_tick()",
            returns: "nothing",
            note: "on a live quote, at most once per 100 ms — a script works by candles AND by ticks. `price()` is the mark at that quote; call indicators from on_bar, not here. It places no order: on_tick(strategy) does.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "on_feed_status",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_feed_status(status)",
            returns: "nothing",
            note: "on every change of the feed's health, live, on paper and in a tick backtest with data.feed_status: status is FeedStatus::Disconnected, FeedStatus::Stale or FeedStatus::Live, compared with ==. It places no order: on_feed_status(strategy, status) does.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "on_trading_status",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_trading_status(status)",
            returns: "nothing",
            note: "at the start and on every change of the account's right to trade: status.state is TradingState::Active, TradingState::Reducing or TradingState::Halted, status.cause a TradingStatusCause (() while Active), compared with ==. It places no order: on_trading_status(strategy, status) does.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "on_order_resized",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_order_resized(order, asked, sent)",
            returns: "nothing",
            note: "when an account rule of [risk] cut an order of the script before it left (the open-risk ceiling, the drawdown size cut): order is its id, asked the size asked, sent the size it went out with and fills at. It places no order.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "on_stop",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_stop()",
            returns: "nothing",
            note: "once, after the last bar.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "on_bar",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_bar(strategy)",
            returns: "nothing",
            note: "once per bar, in place of on_bar(): the script places named orders through the strategy object below, a script's only door for an order (buy, sell, market and limit were removed and are refused at load). Every hook that takes strategy starts at the first bar, so a tick backtest, which calls no on_bar, refuses such a script.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "inputs",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn inputs()",
            returns: "array of strings",
            note: "beside on_bar(strategy), read once before the run: the series the script reads with strategy.input(name) (\"1d\" is its own symbol's daily bars; VENUE:SYMBOL:INTERVAL another series). A backtest loads only these.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "trades",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn trades()",
            returns: "array of strings",
            note: "beside on_bar(strategy), read once: the symbols the script trades beside its own, [\"ETHUSDT\"], each reached with strategy.on(symbol).",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "after_fill",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn after_fill(strategy)",
            returns: "nothing",
            note: "beside on_bar(strategy): right after one of the script's own fills during a bar, with the reads after that fill.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "defaults",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn defaults()",
            returns: "map",
            note: "beside on_bar(strategy), read once: #{ entries_max: 1 }, how many entries may add up; commission: #{ percent: 0.05 } and slippage: #{ percent: 0.05 } or #{ ticks: 2, tick_size: 0.5 } are the costs a backtest charges unless the run sets its commission or slippage param. The size an entry stating none takes is the strategy's size setting ([params.size] in the header), never a default here.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "on_tick",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_tick(strategy)",
            returns: "nothing",
            note: "beside on_bar(strategy), in place of on_tick(): a live quote, at most once per 100 ms, from the first bar on; paper and live only (a bar backtest calls no on_tick, a tick backtest no on_bar).",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "on_feed_status",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_feed_status(strategy, status)",
            returns: "nothing",
            note: "beside on_bar(strategy), in place of on_feed_status(status): each change of the feed's health from the first bar on, its orders placed as on_bar's (if status != FeedStatus::Live { strategy.cancel_all(); } pulls the orders on the script's own symbol); paper and live only.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "on_trading_status",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_trading_status(strategy, status)",
            returns: "nothing",
            note: "beside on_bar(strategy), in place of on_trading_status(status): each change of the account's right to trade from the first bar on, its orders placed as on_bar's (if status.state != TradingState::Active { strategy.cancel_all(); }); an order the status refuses is denied, never sent.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "on_stop",
        kind: ReferenceKind::Hook,
        rhai: Some(Spelling {
            call: "fn on_stop(strategy)",
            returns: "nothing",
            note: "beside on_bar(strategy), in place of on_stop(): runs as the strategy stops; its verbs meet the gate (a stopped live mount may close, never open). on_start takes no strategy: there is no price yet.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "close",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling { call: "close()", returns: "f64", note: "the current bar's close." }),
        rust: None,
    },
    ReferenceRow {
        name: "open",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling { call: "open()", returns: "f64", note: "the current bar's open." }),
        rust: None,
    },
    ReferenceRow {
        name: "high",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling { call: "high()", returns: "f64", note: "the current bar's high." }),
        rust: None,
    },
    ReferenceRow {
        name: "low",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling { call: "low()", returns: "f64", note: "the current bar's low." }),
        rust: None,
    },
    ReferenceRow {
        name: "volume",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling {
            call: "volume()",
            returns: "f64",
            note: "the current bar's volume.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "position",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling {
            call: "position()",
            returns: "f64",
            note: "signed position size — negative is short. This is how a script observes a fill; there is no fill callback.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "price",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling {
            call: "price()",
            returns: "f64",
            note: "the mark the engine is pricing against.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "equity",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling {
            call: "equity()",
            returns: "f64",
            note: "account equity, for sizing off the book rather than off a constant.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "index",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling {
            call: "index()",
            returns: "i64",
            note: "the bar's ordinal — 0 on the first bar, for a warm-up guard that does not depend on an indicator returning NaN.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "now",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling {
            call: "now()",
            returns: "i64",
            note: "the bar's timestamp in epoch milliseconds.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "feed_status",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling {
            call: "feed_status()",
            returns: "FeedStatus",
            note: "the last status of the feed's health the script heard (FeedStatus::Disconnected, FeedStatus::Stale or FeedStatus::Live), FeedStatus::Live before any: a hook may stay out of the market while it is not Live, if feed_status() != FeedStatus::Live { return; }.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "trading_status",
        kind: ReferenceKind::Read,
        rhai: Some(Spelling {
            call: "trading_status()",
            returns: "TradingStatus",
            note: "the mount-wide right to trade (every account the mount trades on, folded: what its orders are judged against), as the hook started: .state, .cause (() while Active), .route, .since; on one account, the value on_trading_status last heard (one event per account otherwise).",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "percent_of_equity",
        kind: ReferenceKind::Knob,
        rhai: Some(Spelling {
            call: "percent_of_equity(percent)",
            returns: "TradeSize",
            note: "a trade size, percent of the account's equity (10 is 10%) with the header's commission in it: strategy.entry(Long).size(percent_of_equity(10)). Worked out at the entry's price and floored to the lot; one under a lot is refused by name.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "order_value",
        kind: ReferenceKind::Knob,
        rhai: Some(Spelling {
            call: "order_value(money)",
            returns: "TradeSize",
            note: "a trade size, money in the account's currency worth that at the entry's price: strategy.entry(Long).size(order_value(500)). Floored to the lot; one under a lot is refused by name.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "order_units",
        kind: ReferenceKind::Knob,
        rhai: Some(Spelling {
            call: "order_units(units)",
            returns: "TradeSize",
            note: "a trade size in units (coins, shares, contracts, lots), sent as stated: .size(order_units(0.5)) is .size(0.5).",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "percent_risk",
        kind: ReferenceKind::Knob,
        rhai: Some(Spelling {
            call: "percent_risk(percent)",
            returns: "TradeSize",
            note: "a trade size that loses percent of the equity if the entry's protective stop fills: the stop the first exit issued for the entry in the same hook states (strategy.exit(Long).stop(level)). With no stop, or one on the entry's side of its price, the entry is refused by name.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "percent_risk_atr",
        kind: ReferenceKind::Knob,
        rhai: Some(Spelling {
            call: "percent_risk_atr(percent, atr)",
            returns: "TradeSize",
            note: "a trade size that loses percent of the equity on a move of one ATR (Wilder's, over atr of the script's own bars): percent_risk_atr(1, 14). Before the ATR has its bars the entry is refused by name.",
        }),
        rust: None,
    },
    ReferenceRow {
        name: "param",
        kind: ReferenceKind::Knob,
        rhai: Some(Spelling {
            call: "param(name, default)",
            returns: "f64",
            note: "a sweepable knob. Call it at the TOP LEVEL, not inside a hook: the top level runs exactly once, which is what bakes a swept value in. `vike-trader backtest params --script` lists what a script declares.",
        }),
        rust: None,
    },
];

#[cfg(test)]
#[path = "reference_tests.rs"]
mod reference_tests;
