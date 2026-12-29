---
name: write-a-rust-strategy
description: Author a Rust trading strategy for Vike as an order-language rule — the file header ([strategy], [params.*], [run]), the pub fn events entry, the Rule trait's on_bar, the strategy object's verbs (entry, exit, close, cancel) spelled in Rust, knobs read from Params, indicators through IndicatorLine — then build it on the server (build_strategy_file answers the compiler's diagnostics), save it and backtest it. Use when asked to write, port, edit, fix or build a Rust strategy or .rs strategy file, when a Rust strategy does not build or never trades, or when you need the Rust spelling of a verb a Rhai script writes.
metadata:
  tools: "list_strategies read_strategy_file build_strategy_file save_strategy_file run_backtest"
  source: "ai/trader/authoring ai/trader/tools/build_strategy_file ai/trader/tools/save_strategy_file ai/trader/tools/run_backtest"
---

# Write a Rust strategy

Every tool here asks the backtest daemon (`vike-mcp --backtest-addr`, default
`config.backtest_addr`), the server that builds and runs the strategy, so nothing is compiled on this
box and a build cannot pass here and fail there. The one write is `save_strategy_file` (step 4),
which takes `confirm` and a `preview_token` like every write; nothing in this procedure can place,
cancel or modify an order.

## What a file is

- A Rust strategy is ONE `.rs` file in the daemon's `strategies/` folder, built by the server's
  strategy builder. Almost every shipped file is a RULE written in the order language, the same one a
  Rhai script writes on its `strategy` object: the verbs, their options and the reads keep their
  names (`strategy.entry(Long)`, `strategy.exit(Long).percent_stop(1.0)`), and the table below gives each
  Rust spelling. The few files that drive the broker themselves are the low level (the table's last
  block); write a rule unless the language cannot say what the strategy does.
- **The header** is the FIRST fenced `toml` block in the file's leading `//!` comment lines, the
  same format a `.rhai` file uses:
  - `[strategy]` is required. `runs_on` is `backtest` (simulator only), `paper` (the default) or
    `live` (its `why` says why it is safe there); `fill` is `next_open` (the default: an order placed on a bar fills
    at the first price after it) or `close` (at that bar's close); `sdk` pins the numbered SDK the
    file builds against (absent: the newest). `starter = true` is refused in a `.rs` file: a
    template is Rhai text.
  - `[params.<key>]`, one per key the file reads, `type` required (`number`, `integer`, `text`,
    `bool`, …), with an optional `default` and `range`. A file with no `[params]` accepts NO key: a
    profile handing it one is refused with "declare it in the file's header". The `default` is
    SHOWN, never injected: the code's own fallback must be the same number.
  - `[params.size]`, `type = "size"`, is a key the HOST applies, its `default` included: the trade size
    an entry that states none takes, of one kind, `{ percent_of_equity = 10 }`, `{ order_value = 1000 }`,
    `{ order_units = 0.5 }`, `{ percent_risk = 1 }` or `{ percent_risk_atr = 1, atr = 14 }`. A run sets
    it as `size = { order_value = 1000 }` under `[strategy.params]` (refused when the header declares
    no `[params.size]`); with no `[params.size]`, 10% of equity. The code reads no `size` knob.
  - `[run]`, a rule file's run options, each `false` unless set: `bound_exits`, `stacked_closes`,
    `touch_at_market`, and `fills_a_day` (no cap unless set).
- **The entry** is `pub fn events(params: &Params) -> Box<dyn Rule + Send>`, which the host calls
  with the run's `[strategy.params]` and runs on the mount's symbol. The low level's entry has the
  same name and is generic over the broker (`pub fn events<B: OrderBroker + 'static>`); `refuse`
  and `echo` are optional beside either. A file whose entry is still named `rule` or `build` is
  refused at its build, and the refusal names the command that renames it.
- **The rule** is a struct implementing `vike_tactics::Rule`: `defaults` (`RuleDefaults::PLAIN`
  unless `entries_max`, a commission or a slippage differs), `on_bar`, and optionally
  `after_fill` and `inputs`. Its state (indicators, counters, the last signal) lives in the struct:
  unlike a script, a rule keeps its fields across bars. Many shipped files that hold one position by
  a signal implement `vike_tactics::signal::SignalSource` (`fn signal(&mut self, bar: &Bar) -> Signal`)
  and return `Box::new(SignalRule(source))`.
- **A vector export** is optional, beside the entry:
  `pub fn vector(bars: &[Bar], params: &Params) -> Vec<Signal>` answers one signal for every bar of
  a run, all at once and in the bars' order. Only a backtest whose profile says
  `[run] engine = "vector"` asks it (a single run, a sweep's point or a walk-forward's window of ONE
  symbol over bars), and such a run of a file with no `vector` is refused by name
  (`profile.run.engine.strategy_no_vector`); no events run, paper or live mount ever asks it. Each
  signal is a market order of the strategy's size filled at the next bar's open, so a vector run
  has no stop or take inside a bar, no bracket, no named order and no `after_fill`: a rule that
  needs one has no `vector`. Its result is labelled `engine: vector` wherever it is shown. A file
  built on a `SignalSource` states both from the one source ("A vector export beside the events"
  below); nothing checks that the two agree, so run both once and compare.
- **A verb records; the order is sent** when the next verb starts or the hook returns. Naming an
  order again replaces it, so two orders in one bar need two names. A name is a TYPE, never text:
  `Long` and `Short` are the side (`use vike_model::OrderSide::{Long, Short};`), `Long.part(2)` is
  more of a side (bring `vike_tactics::Part` into scope), `vike_tactics::names!(Guard);` declares a
  name of the rule's own.
- **Indicators**: `IndicatorLine::new("sma", &[20.0])` (`vike_indicators::strategy_kit`) builds a
  registry indicator by its registry name, in `events()`, kept in the struct; `.next(bar)` feeds it
  and answers one value per output line, `[0]` the first, NaN while it warms up. Call every
  indicator's `next` on EVERY bar, on the first lines of `on_bar`, before any branch or early
  return: a bar it was not fed is a bar it never saw, and the value is silently wrong.
- **Knobs**: read each in `events()`,
  `params.get("len").and_then(ParamValue::as_f64).unwrap_or(20.0)`, the fallback equal to the
  header's `default`. `as_integer` takes an integer only, so a value written `2.0` is absent to it.
- **Sizes**: an entry that states no size takes the strategy's (`[params.size]` above), so most
  entries need no `.size(..)`. One that states its own builds it by a function at `vike_model`'s
  root (`use vike_model::percent_of_equity;`):
  `.size(percent_of_equity(10.0))`, `order_value(500.0)` (money in the account's currency),
  `order_units(0.5)` (a bare `f64` is units too: `1.0`, never `1`), `percent_risk(1.0)` (the loss to
  the protective stop, which the entry's exit must state in the same pass:
  `strategy.exit(Long).stop(level)`) or `percent_risk_atr(1.0, 14)` (the loss on one ATR of the
  rule's own bars). Each is worked out at the entry's price and floored to the lot; one under a lot
  is refused by name. For an explicit number,
  `strategy.sizing().order_units_for(percent_of_equity(10.0), price)` is `Ok(units)` a size is at
  `price`; a `percent_risk` or `percent_risk_atr` size has no stop or ATR there and comes back as
  `Err(size)`, which `.size(..)` takes as the size itself.
- A file may name the crates the builder compiles it with: `vike_tactics`, `vike_model`,
  `vike_marketdata`, `vike_indicators` and the rest of the strategy SDK. It reads no file; its host
  does.

## Procedure

1. **Start from a shipped file.** Call `list_strategies` (no arguments): every file the daemon's
   `strategies/` folder holds, by its path under it. Read a small rule with `read_strategy_file`
   (`strategy: "<path>.rs"`): its header, its `events` entry and its `on_bar` are the shape to copy.
   The library's `.rhai` starters (`trend/sma_cross.rhai`, `trend/sma_cross_exits.rhai`, …) port
   line for line, as the example below does.

2. **Write the file**: the header, the entry, the rule. Check every name against the table below,
   never memory: a verb takes a `Name`, a symbol is a `SymbolId` (`strategy.symbol_of("ETHUSDT")`,
   asked once and kept), an input is a `&'static str` that `inputs` declares.

3. **Build — the build IS validation.** Call `build_strategy_file` with `strategy: "<path>.rs"` and
   `text: "<source>"`. It answers `{strategy, sha256}`; a compile failure is a tool ERROR carrying
   rustc's diagnostics verbatim: read them, fix the text, build again. It builds the `text` given,
   never the saved file, and can take minutes. A text whose header pins an SDK the server no longer
   builds is moved to the newest one in memory: the answer then carries `migrated`, which saves
   nothing.

4. **Save it.** Call `save_strategy_file` (`strategy: "<path>.rs"`, `text: "<source>"`): a preview
   first, then the same arguments with `confirm: true` and that preview's `preview_token`. It needs
   this box's device key on the daemon's access list (role backtester, trader or admin). A `.rs`
   file lists as `not built` until the text saved is the text built; a run builds an unbuilt file
   itself, and waits.

5. **Run it.** Call `run_backtest` with `profile: "<backtest profile TOML>"` whose `[strategy]`
   says `file = "<path>.rs"`, with `[strategy.params]` naming only keys the header declares.
   - Read `strategy_failures` and `refused_said` first: either present, the result is not the
     strategy as written. Say so, fix the file, run again.
   - Then read `n_trades`. Zero trades with no failure: an indicator fed behind a branch, a
     comparison that is never true, a `runs_on` or a window that keeps the verbs from acting, or a
     symbol the data is not tagged with.
   - One backtest is the weakest evidence the platform produces: hand the declared keys to
     run_sweep and run_walk_forward before believing a parameter.

## Minimal shape to copy

`trend/sma_cross_exits.rhai`, the starter, as a Rust rule:

```rust
//! sma_cross_exits as a rule: long while the fast average is above the slow one, with a stop and a target.
//!
//! ```toml
//! [strategy]
//! runs_on = "paper"
//!
//! [params.fast]
//! type = "number"
//! default = 5.0
//! [params.slow]
//! type = "number"
//! default = 20.0
//! [params.stop_pct]
//! type = "number"
//! default = 2.0
//! [params.take_pct]
//! type = "number"
//! default = 4.0
//! [params.size]
//! type = "size"
//! default = { percent_of_equity = 10 }
//! ```

use vike_indicators::strategy_kit::IndicatorLine;
use vike_marketdata::Bar;
use vike_model::OrderSide::Long;
use vike_model::params::{ParamValue, Params};
use vike_tactics::{Rule, RuleDefaults, Tactics};

struct SmaCrossExits {
    fast: IndicatorLine,
    slow: IndicatorLine,
    stop_pct: f64,
    take_pct: f64,
}

/// The knob the run set, else the header's default (shown, never injected).
fn knob(params: &Params, key: &str, default: f64) -> f64 {
    params.get(key).and_then(ParamValue::as_f64).unwrap_or(default)
}

pub fn events(params: &Params) -> Box<dyn Rule + Send> {
    Box::new(SmaCrossExits {
        fast: IndicatorLine::new("sma", &[knob(params, "fast", 5.0)]),
        slow: IndicatorLine::new("sma", &[knob(params, "slow", 20.0)]),
        stop_pct: knob(params, "stop_pct", 2.0),
        take_pct: knob(params, "take_pct", 4.0),
    })
}

impl Rule for SmaCrossExits {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        // every indicator, every bar, before any branch
        let (f, s) = (self.fast.next(bar)[0], self.slow.next(bar)[0]);
        if s.is_nan() {
            return;
        }
        if f > s && strategy.position() <= 0.0 {
            // no `.size(..)`: the entry takes the strategy's size, `[params.size]` above
            strategy.entry(Long);
            strategy.exit(Long).percent_stop(self.stop_pct).percent_take(self.take_pct);
        }
        if f < s && strategy.position() > 0.0 {
            strategy.close(Long);
        }
    }
}
```

## A vector export beside the events

One signal source, both entries: `events` trades it bar by bar, `vector` asks it every bar of the
run at once. Run it with `[run] engine = "vector"` in the profile (`events = …` is then refused
beside it); without the key the same file runs on the events as ever.

```rust
//! Long when the fast average crosses above the slow one, short when it crosses below.
//!
//! ```toml
//! [strategy]
//! runs_on = "paper"
//!
//! [params.fast]
//! type = "number"
//! default = 10.0
//! [params.slow]
//! type = "number"
//! default = 50.0
//! [params.size]
//! type = "size"
//! default = { percent_of_equity = 10 }
//! ```

use vike_indicators::indicators::Sma;
use vike_marketdata::Bar;
use vike_model::params::{ParamValue, Params};
use vike_tactics::Rule;
use vike_tactics::signal::{Cross, Signal, SignalRule, SignalSource};

struct S {
    fast: Sma,
    slow: Sma,
    cross: Cross,
}

fn source(params: &Params) -> S {
    let length = |key: &str, default: f64| {
        params.get(key).and_then(ParamValue::as_f64).unwrap_or(default)
    };
    S {
        fast: Sma::new(length("fast", 10.0)).expect("a valid length"),
        slow: Sma::new(length("slow", 50.0)).expect("a valid length"),
        cross: Cross::new(),
    }
}

impl SignalSource for S {
    fn signal(&mut self, bar: &Bar) -> Signal {
        // every indicator, every bar
        let (fast, slow) = (self.fast.next(bar), self.slow.next(bar));
        self.cross.step(fast, slow)
    }
}

/// The events: bar by bar.
pub fn events(params: &Params) -> Box<dyn Rule + Send> {
    Box::new(SignalRule(source(params)))
}

/// The vector: the whole history at once, one signal a bar, in the bars' order.
pub fn vector(bars: &[Bar], params: &Params) -> Vec<Signal> {
    let mut source = source(params);
    bars.iter().map(|bar| source.signal(bar)).collect()
}
```

A `vector` that answers another number of signals than the run has bars is refused
(`profile.run.engine.vector_signals`), and one that panics or cannot read its params by
`profile.run.engine.vector_failed`; a `vector` with another signature does not build, and the
diagnostics state the signature.

## The order language in Rust

Rendered from the language reference this build runs (the backtest daemon's catalog carries the
same rows, beside each one's Rhai spelling). A note borrowed from the Rhai spelling means both;
where Rust differs, the note says how.

**The rule's hooks, and the entries its file exports**

| call | returns | note |
| --- | --- | --- |
| `pub fn events(params: &Params)` | `Box<dyn Rule + Send>` | the file's entry: the host calls it with the run's [strategy.params] (vike_model::params::Params) and runs the rule on the mount's symbol with the header's [run] options. A file exports this or the low level's generic events, one entry under the one name. |
| `pub fn vector(bars: &[Bar], params: &Params)` | `Vec<Signal>` | optional, beside events: one vike_tactics::signal::Signal (Hold, Long, Short, Close) for every bar of the run, all at once and in the bars' order. Only a backtest whose profile says [run] engine = "vector" asks it: the vectorized kernel fills each signal at the next bar's open, at the strategy's size, and the result is labelled engine: vector. Such a run of a file with no vector is refused by name. Answer what events would trade (one SignalSource can state both); nothing checks that the two agree. |
| `pub fn refuse(params: &Params)` | `Option<String>` | optional: a refusal of the whole params table in words, asked before the strategy is built; None takes them. |
| `pub fn echo(params: &Params)` | `Vec<(&'static str, String)>` | optional: what each declared key resolved to, in the header's order (the mount's effective-params line); echo(params, facts) is handed the mount's facts (vike_model::params::MountFacts) too. |
| `fn defaults(&self)` | `RuleDefaults` | the defaults the verbs take where a call states none: RuleDefaults { entries_max, commission, slippage }, commission a vike_model::Commission and slippage a vike_model::Slippage, charged by a backtest unless the run sets the commission or slippage param. RuleDefaults::PLAIN is one entry a side, no commission and no slippage, so a rule states what differs: RuleDefaults { commission: Commission::percent(0.04), ..RuleDefaults::PLAIN }. The size an entry stating none takes is the strategy's size setting ([params.size] in the header, size in the run's [strategy.params]; 10% of equity without either), never a default here. |
| `fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar)` | `nothing` | runs on EVERY bar the run is fed, so indicators warm up; the verbs do nothing outside the run's trading window, so a rule never has to ask. A verb's order is sent when the next verb starts or the hook returns. |
| `fn after_fill(&mut self, strategy: &mut Tactics<'_>, bar: &Bar)` | `nothing` | optional: runs again right after one of the rule's own fills inside bar, once a bar has closed (never after a fill at a close), reading bar whole; what it issues works from the next point of that walk. |
| `fn inputs(&self)` | `Vec<String>` | optional: the stored series the rule reads beside its own bars (strategy.input), each by name: "1d" its own symbol at another bar length, VENUE:SYMBOL:INTERVAL another series, LANE:VENUE:SYMBOL:INTERVAL a lane. Read once, before the run, which loads only these. |

**What `on_bar` reads of its `bar`**

| call | returns | note |
| --- | --- | --- |
| `bar.timestamp` | `i64` | when the bar OPENED, in epoch ms (UTC); it closes one interval later. |
| `bar.open` | `f64` | the bar's first price. |
| `bar.high` | `f64` | the bar's highest price. |
| `bar.low` | `f64` | the bar's lowest price. |
| `bar.close` | `f64` | the bar's last price: on_bar runs at the bar's close. |
| `bar.volume` | `f64` | the traded volume over the bar, in the instrument's size unit (the tick count for a bar built from quotes). |
| `bar.symbol` | `Option<Symbol>` | the instrument's bare symbol (an interned vike_marketdata::Symbol), as a backtest and a live mount stamp it; None for a bare series. bar.symbol.as_deref() == Some("BTCUSDT") compares it. |

**How the entry reads a knob from its `params`**

| call | returns | note |
| --- | --- | --- |
| `params.get(key: &str)` | `Option<&ParamValue>` | the value the run set for key ([strategy.params], or a sweep point), None when it set none: the rule then takes its own default, the one its header's [params.`<key>`] shows (the host never injects it). A key the header does not declare is refused before the rule is built. |
| `params.contains_key(key: &str)` | `bool` | whether the run set key at all. |
| `.as_f64()` | `Option<f64>` | a number, a float or an integer widened to one: the lenient read, params.get("len").and_then(ParamValue::as_f64).unwrap_or(20.0). |
| `.as_float()` | `Option<f64>` | a float only: a value written as an integer is absent to it. |
| `.as_integer()` | `Option<i64>` | an integer only: a value written 2.0 is absent to it. |
| `.as_str()` | `Option<&str>` | a text. |
| `.as_bool()` | `Option<bool>` | a bool. |
| `.as_array()` | `Option<&Vec<ParamValue>>` | a list, each item read with the same calls. |
| `.as_table()` | `Option<&Params>` | a table, read with the same calls. |

**How a rule reads an indicator**

| call | returns | note |
| --- | --- | --- |
| `IndicatorLine::new(name: &str, params: &[f64])` | `IndicatorLine` | a registry indicator by its registry name and parameters, IndicatorLine::new("sma", &[20.0]), built in events() and kept in the rule's struct; an unknown name panics as the rule is built. The typed indicators of vike_indicators::indicators (Sma::new(20.0), answering a Result) are the other door, each with its own next. |
| `.next(bar: &Bar)` | `&[f64]` | feeds the bar and answers one value per output line, [0] the first, NaN while it warms up. Call it on every bar, before any branch: one skipped is a bar it never saw. |

**The `strategy` object's order verbs, a rule's only orders**

| call | returns | note |
| --- | --- | --- |
| `strategy.entry(name: impl Into<Name>)` | `&mut TacticsEntry` | an entry under name, on its side (Long buys, Short sells, Long.part(2) is a second long), a market order unless .stop or .limit sets a level. It closes the opposite position first and counts against the header's entries_max; naming it again replaces it. A name is a type, never text: Long or Short (use vike_model::OrderSide::{Long, Short}), Long.part(2), or a vike_tactics::names! constant, which states no side, so an entry under one is refused by name. |
| `strategy.order(name: impl Into<Name>)` | `&mut TacticsOrder` | a plain order under name, on its side, exactly the size stated: neither an entry nor a close. |
| `strategy.close(name: impl Into<Name>)` | `&mut TacticsClose` | closes what the entry name opened, with a market order; nothing when none is held. |
| `strategy.close_all()` | `&mut TacticsClose` | closes the whole position. |
| `strategy.exit(name: impl Into<Name>)` | `&mut TacticsExit` | a stop, a target and a trail protecting what the entry name opened (or will open); naming it again moves them. The name is required: there is no form without one. |
| `strategy.cancel(name: impl Into<Name>)` | `nothing` | cancels every order under name, an exit's legs included. |
| `strategy.cancel_all()` | `nothing` | cancels every order of the current symbol. |
| `strategy.forecast(forecast: vike_model::Forecast)` | `nothing` | publishes a forecast for the current symbol; no order moves, a backtest keeps it with the run. The forecast is built first, Forecast::new(value, horizon_ms, confidence: Option of f64), which answers an Err in words for a value that is not finite, a horizon that is not positive or a confidence outside [0, 1]. |
| `strategy.on(symbol: SymbolId)` | `&mut Tactics` | makes symbol current until the next on or the hook's end, its verbs and reads with it: strategy.on(eth).entry(Long). It takes the id strategy.symbol_of(name) answers (ask once, keep it), SymbolId::OWN the run's own. A rule file is run on its mount's symbol alone (it has no twin of a script's fn trades()), so live an order on any other symbol is refused. |

**Their options, chained onto the verb that made the order, and the names**

| call | returns | note |
| --- | --- | --- |
| `.size(size: impl Into<TradeSize>)` | `&mut Self` | on entry and order: the size instead of the strategy's size setting, a vike_model::TradeSize built by its function: order_units(0.5) (an f64 is units, sent as stated), percent_of_equity(5.0), order_value(500.0) (money in the account's currency), percent_risk(1.0) (the loss to the stop the entry's exit states in the same pass) or percent_risk_atr(1.0, 14) (the loss on one ATR of the rule's own bars). Worked out at the entry's price (the last price, a limit's or a stop's level) and floored to the lot; one under a lot is refused by name. On close and exit: .size(qty: f64), at most this many units of what is held. strategy.size() is the size the run resolved (the size setting, else 10% of equity), for an order sized at a price of its own: sizing.order_units_for(strategy.size(), level). |
| `.stop(level: f64)` | `&mut Self` | on entry and order: rest as a stop at level (with .limit too, a stop-limit). On exit: the stop-loss level. |
| `.limit(level: f64)` | `&mut Self` | on entry and order: rest as a limit at level. |
| `.chase()` | `&mut Self` | on entry and order: rest pegged to the order's own side of the touch (the best bid for a buy, the best ask for a sell), following it as it moves; it states no level, so with stop, limit or iceberg the order is refused by name (a Denied order event). |
| `.iceberg(visible: f64)` | `&mut Self` | on entry and order, with limit: show only visible of the order's size. Without a limit, with a stop, or with a visible not above zero (a hidden order) the order is refused by name (a Denied order event). |
| `.group(name: impl Into<Name>)` | `&mut Self` | on entry, order and exit: when one order of the group fills, the others are cancelled. |
| `.label(text: &str)` | `&mut Self` | on entry, order and exit: the text the order is shown by instead of its name's (Long, Long 2). Display only: never compared. |
| `Long.part(n: u32)` | `Name` | the n-th name of a side (or of a declared name), labelled Long n: more entries of one side, a second exit of one lots. On a side it is the trait vike_tactics::Part, which must be in scope; Name::part numbers any name. |
| `vike_tactics::names!(Guard)` | `a const Guard: Name` | declares names of the rule's own beside Long and Short, each labelled by its identifier: names!(Guard, Target), then strategy.exit(Guard).from(Long). A declared name states no side, so an entry or an order under one is refused by name. |
| `name.side()` | `Option<OrderSide>` | the side an entry under this name takes: Long, Short and their parts their own, None for a declared name (a lot's: lot.name.side()). |
| `.here()` | `&mut Self` | on close, and on a market entry too: fill at this bar's close, not with the next market fill. An entry with a level, a chase or an iceberg is then refused by name, and an exit issued with it waits for its fill. |
| `.from(name: impl Into<Name>)` | `&mut Self` | on exit: protect what the entry name opened, instead of the exit's own name. |
| `.take(level: f64)` | `&mut Self` | on exit: the target, a limit at level. |
| `.percent_stop(pct: f64)` | `&mut Self` | on exit: a stop pct percent from the entry price, against the position. |
| `.percent_take(pct: f64)` | `&mut Self` | on exit: a target pct percent from the entry price, with the position. |
| `.trail(TacticsTrail { after_ticks: f64, by_ticks: f64 })` | `&mut Self` | on exit: a trailing stop that cannot fire until the price is after_ticks ticks past the entry, then follows the best price by_ticks behind (with by_ticks 0, it exits at the first touch of that level). |

**The `strategy` object's reads**

| call | returns | note |
| --- | --- | --- |
| `strategy.position()` | `f64` | the signed position, negative short. |
| `strategy.symbol()` | `SymbolId` | the symbol the verbs and reads act on: the run's own (SymbolId::OWN), or the one strategy.on made current. |
| `strategy.symbol_of(name: &str)` | `Option<SymbolId>` | the id of the symbol named name ("" the run's own): what on, position_of and price_of take. It searches by name, so ask once and keep the id; None for a symbol the broker does not trade. |
| `strategy.position_of(symbol: SymbolId)` | `f64` | the signed position of symbol, an id strategy.symbol_of(name) answered, whichever is current. |
| `strategy.avg_entry_price()` | `f64` | the average entry price of the open lots, oldest first out; NaN when none is open. |
| `strategy.equity()` | `f64` | account equity. |
| `strategy.trading_status()` | `vike_model::TradingStatus` | the account's right to trade for the CURRENT symbol (strategy.on moves it), now: .state(), .cause() (None while Active), .route(), .since_ms(). |
| `strategy.sizing()` | `TacticsSizing` | what a size is worked out from, now: the equity, the contract's value, the header's commission, the run's slippage and quantity step. .order_units_for(size, price) -> Result<f64, TradeSize> is the units a vike_model::TradeSize is at price (sizing.order_units_for(percent_of_equity(10.0), bar.close), order_value(500.0) the same way), floored to the lot, Ok(0.0) under one; a percent_risk or percent_risk_atr size has no stop or ATR here and comes back as Err(size), which .size(..) takes as the size itself; .floor(qty), .slipped(side, price). |
| `strategy.price()` | `f64` | the last mark of the symbol. |
| `strategy.window()` | `Option<(i64, i64)>` | the run's trading window, (from_ms, to_ms) with to_ms its last bar; None on a paper or live mount, which has no end. A rule reads its run's clock here, never a date of its own. |
| `strategy.price_of(symbol: SymbolId)` | `f64` | the last mark of symbol, an id strategy.symbol_of(name) answered, whichever is current. |
| `strategy.symbols()` | `SymbolIds` | the run's symbol universe, its ids in the run's order, the own first: an iterator of ids that allocates nothing, empty on a broker with no universe. strategy.symbol_name(id) is each one's text. |
| `strategy.symbol_name(symbol: SymbolId)` | `&str` | the text of symbol, for a log line or a display, never a decision; "" for an id past the universe. |
| `strategy.contract_value(symbol: SymbolId)` | `Option<vike_model::ContractValue>` | what one unit of symbol's quantity is worth, its kind and factor as the engine's ledger books it; None where the broker cannot answer for it. |
| `strategy.index()` | `usize` | the engine's step index now: bars processed so far minus one. |
| `strategy.now()` | `i64` | the engine's time now, in epoch ms: on a bar, the bar's close; in after_fill, the fill's. |
| `strategy.perp_metrics(input: InputId)` | `&[PerpMetric]` | every row seen by now, oldest first, of the perp-metrics input at its place among Rule::inputs (vike_model::InputId::nth(i), a perp_metrics:VENUE:SYMBOL name), each field None where no producer set it; empty before its first row and for a place naming a bar input. |
| `strategy.quote_vwap(symbol: SymbolId, side: OrderSide, qty: f64)` | `Option<f64>` | the volume-weighted price qty units on side would pay against symbol's resting book now; None where there is no book or its depth does not cover qty: do not trade that size, never read it as the last price. |
| `strategy.depth_within_price(symbol: SymbolId, side: OrderSide, limit_px: f64)` | `f64` | the size displayed on side of symbol's book at limit_px or better, what to size down to; 0.0, nothing available, where there is no book. |
| `strategy.open_trades()` | `&[TacticsBookLot]` | the open lots, oldest first, each a TacticsBookLot { name, side, qty, price, entry_timestamp }. |
| `strategy.bindings()` | `&[TacticsBookBinding]` | the entries still bound, oldest first, each { name, side, entry_ms, price, size, left }: what the header's [run] bound_exits option keeps. |
| `strategy.snap_stop(side: OrderSide, price: f64)` | `f64` | where a stop at price lands on the tick grid: a buy stop up, a sell stop down. |
| `strategy.snap_limit(side: OrderSide, price: f64)` | `f64` | where a limit at price lands on the tick grid: a buy limit down, a sell limit up. |
| `strategy.tick()` | `Option<f64>` | the tick the two snaps and a trail use: the run's, else the broker's grid; None when neither is known. |
| `strategy.input(name: &'static str)` | `TacticsInput<'_>` | an input Rule::inputs declares, as of now: .close() and the reads below are its last closed bar's, None before one closes or for an undeclared name, never NaN. |
| `strategy.input_at(place: InputId)` | `TacticsInput<'_>` | the input at its place among Rule::inputs (vike_model::InputId::nth(i)), as strategy.input reads it: the door of a front end that holds the places itself. |
| `strategy.input_whole(name: &'static str)` | `Option<&[Bar]>` | the input's WHOLE series, the bars still to come included: the one read into the future. None on paper, live, and in a backtest of a file whose header does not say runs_on = "backtest". Copied across a file's boundary on every call: read it once. |
| `strategy.input(name).open()` | `Option<f64>` | the input's last closed bar's open (.high(), .low(), .close() and .volume() alike). |
| `strategy.input(name).high()` | `Option<f64>` | the input's last closed bar's high. |
| `strategy.input(name).low()` | `Option<f64>` | the input's last closed bar's low. |
| `strategy.input(name).volume()` | `Option<f64>` | the input's last closed bar's volume. |
| `strategy.input(name).time()` | `Option<i64>` | when the input's last closed bar opened, in epoch ms. |
| `strategy.input(name).bars(n: usize)` | `&[Bar]` | the input's last n closed bars, oldest first, fewer while fewer have closed, with no cap: bars(usize::MAX) is every one. |
| `strategy.input(name).since(ts: i64)` | `&[Bar]` | the input's closed bars opened at or after ts, oldest first, with no cap: on a bar, since(bar.timestamp) is the lower timeframe inside it. |
| `strategy.input(name).bar()` | `Option<&Bar>` | the LAST closed bar, taking no index: the i-th, oldest first, is bars(usize::MAX).get(i). |
| `strategy.input(name).market_day()` | `MarketDayKind` | whose trading day a frame built from the input is cut by: the run's own symbol's market as its broker names it (an FX pair's day from 17:00 New York), the UTC day for a coin; the frames of vike_tactics::higher read it themselves. |
| `strategy.closed_trades()` | `Option<&[TradeClosedRow]>` | the run's closed trades in closing order, as its closed-trade ledger booked them, with no cap; None where the broker keeps no ledger, which is not "nothing closed". |
| `strategy.closed_net()` | `Option<f64>` | the net of the closed trades, added in closing order; None where the broker keeps no ledger. |

**The low level: a `vike_model::Strategy` file driving its broker itself**

| call | returns | note |
| --- | --- | --- |
| `pub fn events<B: OrderBroker + 'static>(params: &Params)` | `Box<dyn Strategy<B> + Send>` | the low level's file entry, generic over the broker, instead of a rule's events(params): a vike_model::Strategy driving the broker itself. Written events(params, facts), it is handed the mount's facts (vike_model::params::MountFacts) too. |
| `fn inputs(&self)` | `Vec<String>` | the stored series the strategy reads beside its own bars (broker.input_bars), as Rule::inputs names them. Read once, before the run. |
| `fn symbols(&self)` | `Vec<String>` | the symbols it trades beside the one it is mounted on: live each is a leg of the mount, and an order on any other symbol is refused. Read once, before the mount. |
| `fn on_start(&mut self, broker: &mut B)` | `nothing` | the strategy starts: once before the first bar in a backtest; live at each start of the node and at a resume, after a restart restored its state and its book. |
| `fn on_bar(&mut self, broker: &mut B, bar: &Bar)` | `nothing` | each closed bar of each of its series (the bar carries its symbol). |
| `fn on_fill(&mut self, broker: &mut B, fill: &Fill)` | `nothing` | an order this strategy placed filled, fully or partly (fill.order_strategy_id names it), with the position and equity as they stood after that fill. |
| `fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent)` | `nothing` | a lifecycle event of one of its orders, by event.order_strategy_id (OrderEventKind: Accepted, Rejected, Denied, Canceled, Expired, Filled, ModifyDenied): every way a resting order ends comes through it. |
| `fn on_order_resized(&mut self, broker: &mut B, order: OrderStrategyId, asked: f64, sent: f64)` | `nothing` | an account rule of [risk] (the open-risk ceiling, the drawdown size cut) cut one of its orders before it left: order is the id its placing verb returned, asked the size asked, sent the size it went out with and fills at. Heard before the order's own first event. |
| `fn on_stop(&mut self, broker: &mut B)` | `nothing` | the strategy stops: when a backtest is over, or when the mount's not-active policy stopped it (what it sends may then close, never open). An unmount or a shutdown calls it never. |
| `broker.place(symbol: SymbolId, label: &str, side: i32, qty: f64, order: OrderPlacement, reduce_only: bool)` | `OrderStrategyId` | places one order (side +1 buy, -1 sell, qty raw units) and answers its id, minted at the call: a refused order is heard Denied under it. The label is text for people, compared nowhere. |
| `broker.place_on_terms(symbol: SymbolId, label: &str, side: i32, qty: f64, order: OrderPlacement, reduce_only: bool, terms: OrderTerms)` | `OrderStrategyId` | places one order as place does, on its terms: its time in force (a gtd one with its expiry) and its release. Plain terms (OrderTerms::default: gtc, no expiry, no release) are place itself; an engine that works no termed order refuses any other by name, heard Denied. |
| `broker.place_exit_leg(symbol: SymbolId, joins: Option<OrderStrategyId>, label: &str, side: i32, qty: f64, order: OrderPlacement)` | `OrderStrategyId` | a reduce-only leg of an exit, joining the exit whose first leg is joins (None for the first); nothing links the legs, the strategy cancels them. |
| `broker.place_at_close(symbol: SymbolId, label: &str, side: i32, qty: f64, reduce_only: bool)` | `OrderStrategyId` | a market order that fills at THIS bar's close (live, a market order sent at the close). |
| `broker.place_close_from_fill(symbol: SymbolId, label: &str, side: i32, qty: f64, level: f64)` | `OrderStrategyId` | a reduce-only market close sent in reaction to a fill at level (a backtest fills it where the walk reaches level). |
| `broker.place_group(symbol: SymbolId, legs: Vec<(String, OrderListLeg)>)` | `Vec<OrderStrategyId>` | one order list (OTO through a leg's parent, OCO or OUO through its contingency), judged and refused whole; one id per leg, in leg order. |
| `broker.modify(order: OrderStrategyId, new_qty: Option<f64>, new_price: Option<f64>, new_trigger: Option<f64>)` | `nothing` | modifies a working order in place, each None unchanged; an id naming none is heard ModifyDenied. |
| `broker.cancel(order: OrderStrategyId)` | `nothing` | cancels the order the id names, of any kind; nothing for an id naming no working order. |
| `broker.deny(symbol: SymbolId, label: &str, qty: f64, error: ErrorCode)` | `OrderStrategyId` | refuses an order the strategy judged it cannot send: nothing is sent, and it ends Denied carrying error, heard as any refused order. |
| `broker.rebalance(label: &str, legs: &[(SymbolId, f64)], options: RebalanceOptions)` | `OrderStrategyId` | rebalances the mount to the legs' target weights of its equity, reductions first; one a mount, a new one replacing the one in flight. A broker that works none refuses it. |
| `broker.publish_forecast(symbol: SymbolId, forecast: Forecast)` | `nothing` | publishes a forecast for a symbol of the universe, beside the orders: nothing is sent. |

## Diagnosing

| Symptom | Likely cause | Check |
| --- | --- | --- |
| build error at `.size(1)`: no `TradeSize` from an integer | `.size(1)` | write `1.0` (units), or `percent_of_equity(1.0)` |
| build error: `RuleDefaults` has no field `size` | the size is the strategy's now | delete it; set `[params.size]` in the header |
| build error: no method `part` on `OrderSide` | `vike_tactics::Part` not in scope | `use vike_tactics::Part;` |
| build error: `on`, `position_of` or `price_of` given a `&str` | a symbol is an id | `strategy.symbol_of("ETHUSDT")`, kept in the struct |
| refused before the run: "declare it in the file's header" | a profile key the header does not declare | add `[params.<key>]`, or drop the key |
| zero trades, no failure | an indicator's `next` behind an `if` or after a `return` | move every `next` to the top of `on_bar` |
| an entry under a `names!` name is refused | a declared name states no side | enter under `Long`/`Short` (or a part), exit under the name |
| `input` always `None` | the name is not in `inputs`, or nothing has closed yet | declare it in `fn inputs(&self)` |

## References

- `https://vike.io/docs/ai/trader/authoring` — the authoring tools, answered by the backtest daemon.
- `https://vike.io/docs/ai/trader/tools/build_strategy_file`, `https://vike.io/docs/ai/trader/tools/save_strategy_file`,
  `https://vike.io/docs/ai/trader/tools/run_backtest`.
- The `write-a-rhai-strategy` skill: the same order language, written in a script.
