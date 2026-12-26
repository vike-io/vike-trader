# Strategies

One FILE per strategy, subfolders as you like: `trend/sma_cross.rhai` is that file's name
everywhere (a profile's `[strategy] file`, `backtest params --strategy`). This folder is the LIBRARY
(`<project>/vendor/vike-strategies/`, replaced by every release and read in place); your own files are
in `<project>/users/local/strategies/`, and one there by the same name is the one that runs. Copy a
file in and run it: nothing is rebuilt and nothing registers it.

## Layout

```text
trend/sma_cross.rhai              a starter: long or flat, on two averages
trend/sma_cross_exits.rhai        a starter: sma_cross whose long carries a stop and a target
trend/ema_trend.rhai              a starter: long-only trend filter
mean_reversion/rsi_reversion.rhai a starter: fades the extremes
breakout/breakout.rhai            a starter: buys above an average, sells below it
other/example.rs                  the release's smallest Rust file
```

A STARTER says `starter = true` under `[strategy]` in its header: the Studio's template list, MCP's
`list_templates`, `vike-trader backtest templates` and the presets `vike-trader init` writes all offer exactly
the library's marked files, in path order. Mark a `.rhai` file to add one; a `.rs` file may not be one.

Every file opens with a **header**: a fenced `toml` block in its leading comment lines, declaring
where it may run (`[strategy] runs_on`, `paper` when absent) and every knob it reads, each with its
type (`[params.<key>]`). A profile key the header does not declare is REFUSED, naming the keys it
does, so a typo cannot quietly run at a default. A `.rhai` file runs in the engine's own process
on every install; a `.rs` file is compiled by the strategy builder and runs in a sandboxed process,
on a Linux box that has one.

Presets (param tables for these three) are in `../user_data/presets/`.

## Run one

```sh
vike-trader backtest run --local --strategy trend/sma_cross.rhai \
    --venue <VENUE> --symbol <SYMBOL> --interval <INTERVAL> \
    --from <FROM> --to <TO> --cash <CASH>                            # over bars you loaded
vike-trader backtest params --strategy trend/sma_cross.rhai             # its knobs, offline
```

`<FROM>` and `<TO>` are UTC hours, `YYYY-MM-DDTHH` (or epoch-ms), inside the bars you loaded;
`<CASH>` is the starting balance. The window is required, a run has no default one; leave `--cash`
out and the run starts with 10000.

## The host surface

`vike-trader backtest script-api` prints all of it, read off the binding itself, with a line on each
name. The shape:

```rhai
let len = param("len", 20.0);            // a knob, at the top level
fn on_bar(strategy) {                    // the one hook a strategy needs
    let e = ema(len);                    // indicators first, every bar
    if e.is_nan() { return; }
    if close() > e {                     // the strategy's size: the header's `[params.size]`
        strategy.entry(Long);
    } else {
        strategy.close(Long);
    }
}
```

**Read the bar / account**

| call | returns |
|---|---|
| `open()` `high()` `low()` `close()` `volume()` | this bar |
| `position()` | signed position, your strategy's symbol |
| `price()` | the current mark |
| `equity()` | account equity |
| `index()` | bar number, from 0 |
| `now()` | engine clock, epoch ms |

**Place orders — only through `strategy`**, the argument your hooks take. Every order has a NAME,
never text: `Long` or `Short` (the side the order takes), `Long.part(2)` for more of a side, or one
`names Guard;` declares at the top of the script. Naming one again while it still rests replaces it
rather than sending a second, so two different orders in one bar need two names. `.label("text")`
only changes what the order is shown as.

- `strategy.entry(Long)` — an entry: a market order unless `.stop`/`.limit` sets a level. It
  closes an opposite position first, and sends nothing while that entry is already held.
- `strategy.order(Short)` — a plain order of exactly the size stated, neither an entry nor a
  close.
- `strategy.close(name)` / `strategy.close_all()` — close what the entry `name` opened / the whole
  position, at market.
- `strategy.exit(name)` — a stop, a target and a trail protecting what the entry `name` opened.
- `strategy.cancel(name)` / `strategy.cancel_all()` — cancel the orders under `name` / every order.

Options chain onto the verb. On an entry or an order: `.size(size)` (without it, the strategy's size:
the header's `[params.size]`, `type = "size"`, `default = { percent_of_equity = 10 }`, 10% of the equity
when the header declares none; `percent_of_equity(5)`, `order_value(500)`, or a number of units), `.stop(level)`, `.limit(level)`, `.group(name)`. On a close: `.size(qty)`, `.here()`.
On an exit: `.from(name)`, `.size(qty)`, `.stop(level)`, `.take(level)`, `.percent_stop(pct)`,
`.percent_take(pct)`, `.trail(#{ after_ticks, by_ticks })`, `.group(name)` — e.g.
`strategy.exit(Long).percent_stop(1.0).percent_take(2.0)`. The object reads too: `strategy.position()`,
`strategy.avg_entry_price()`, `strategy.equity()`, `strategy.price()`, `strategy.open_trades()`, and
more that `script-api` lists.

⚠ **`buy`, `sell`, `market` and `limit` were removed.** A script that still calls one is REFUSED
AT LOAD, and the error names the spelling that replaced it — `buy(qty)` is now
`strategy.order(Long).size(qty)` inside `fn on_bar(strategy)`. Check a file before you
run it:

```sh
vike-trader backtest script-check --script trend/sma_cross.rhai
```

**Indicators — the catalog, not a handful.**

```sh
vike-trader indicators                       # every name this build binds, by category
vike-trader indicators --category momentum   # one family
```

Call one the way the examples do — `sma(20)`, `rsi(len.to_int())`: numbers in, one number out.
Every listed indicator accepts anything from NO arguments (all of its defaults) up to its full
parameter list, and the listing prints those parameters with the values you get by leaving them out.

⚠ **A name that command does not print is not callable** — and a few of them are real
`vike-indicators` names held back on purpose, not typos. Ask which:

```sh
vike-trader indicators --name bollinger
```

That answers with the reason, so a missing name never has to be guessed at. What calling one anyway
looks like is the ⚠ rule below, and it does not look like an error.

**Knobs** — `param(name, default)` returns the default, or the value a sweep injected. Call it at
the TOP LEVEL (outside any `fn`); that is where `backtest params` and a `[paramscan]` grid look.

**Hooks** — `fn on_bar(strategy)` runs once per bar and is the one a strategy needs. Beside it,
each optional:

- `fn on_tick(strategy)` — a live quote, at most ten times a second, from the first bar on. Read
  `price()` there; keep every indicator call in `on_bar`.
- `fn after_fill(strategy)` — right after one of your own fills.
- `fn on_feed_status(strategy, status)` — the feed's health changed, from the first bar on: `status`
  is `FeedStatus::Disconnected`, `FeedStatus::Stale` or `FeedStatus::Live`.
  `if status != FeedStatus::Live { strategy.cancel_all(); }` pulls the orders on your own symbol.
- `fn on_trading_status(strategy, status)` — the account's right to trade changed, from the first bar
  on: `status.state` is `TradingState::Active`, `TradingState::Reducing` or `TradingState::Halted`, and
  `status.cause` says why (`()` while active). `trading_status()` reads it at any hook. An order the
  status refuses is denied, never sent.
- `fn on_stop(strategy)` — as the strategy stops. It may only READ: an order there is refused.
- `fn defaults() { #{ entries_max: 1 } }` — how many entries may add up; `commission: #{ percent: 0.05 }` and `slippage: #{ percent: 0.05 }`
  (or `#{ ticks: 2, tick_size: 0.5 }`) state the costs a backtest charges unless the run sets them.
- `fn inputs() { ["1d"] }` — other series, read with `strategy.input(name)`.

⚠ **Where they run**: every hook that takes `strategy` starts at the first bar, so a tick backtest
(`data.kind = "tick"`), which calls no `on_bar`, runs none of them: a tick backtest of a script with
`fn on_bar(strategy)` is refused before it starts. A backtest over bars calls no `on_tick` and hears
no feed status, so `fn on_tick(strategy)` and `fn on_feed_status(strategy, status)` run on paper and live
only. `feed_status()` reads the last status heard (`FeedStatus::Live` before any), so
`if feed_status() != FeedStatus::Live { return; }` keeps `on_bar` and `on_tick` from placing again
while the feed is down.

The hooks without `strategy` run too — `fn on_start()` once before the first bar, `fn on_bar()`
once per bar, `fn on_tick()` on a quote, `fn on_feed_status(status)` on a change of the feed's
health, `fn on_trading_status(status)` at the start and on a change of the account's right to trade,
`fn on_stop()` once after the last bar. They read, compute and `print`, and place NO
order: orders go through `strategy`, whose hooks are the ones above. They are the hooks a tick
backtest runs (`fn on_tick()` on its quotes, `fn on_feed_status(status)` with `data.feed_status`).
A script defines each hook one way (`fn on_bar()` or `fn on_bar(strategy)`, not both).

## ⚠ The one rule that will silently ruin a strategy

**Call every indicator on EVERY bar, unconditionally, before any branch or early return.**

An indicator only advances when your script calls it. Call `sma(20)` inside an `if` and it never
sees the bars where the branch was not taken — so it is no longer a 20-bar average of anything, and
it will not tell you. Every shipped example reads its indicators on the first lines of
`on_bar(strategy)` for exactly this reason.

```rhai
fn on_bar(strategy) {
    let f = sma(10);            // ✅ always, every bar, first
    let s = sma(30);
    if s.is_nan() { return; }   // then warm-up, then logic
    ...
}

fn on_bar(strategy) {
    if strategy.position() == 0.0 {
        let f = sma(10);        // ❌ skips every bar you hold a position
    }
}
```

Smaller rules that follow from the same place:

- **Warm up.** An indicator returns `NaN` until it has enough bars. Guard with `is_nan()` — the
  examples all do.
- **A period may be written either way.** `param()` hands you a float and an indicator takes a
  float or a whole number, so `sma(fast)` and `sma(fast.to_int())` both work; the examples convert
  because a period reads better as `20` than `20.0`. A STRING does not work — `sma("20")` is `NaN`
  for the whole run rather than a silent `20`, deliberately, so a typo cannot look like a number.
- ⚠ **A function that does not exist still compiles.** Names are resolved when the line RUNS, so a
  call to something unbound is not a load error — it fails on every bar, and after ten consecutive
  failures the strategy switches itself off. **A misspelled indicator therefore looks exactly like
  a strategy that saw no signal**: a flat equity curve, no error, nothing to notice.
  `../user_data/logs/compile.log` is where it says otherwise, and `vike-trader indicators` is the list of
  names that will not do this to you. (The four removed order functions are the exception: those
  are refused at load, above.)
- **No ternary.** There is no `?:` in Rhai — `if` is an expression, so write
  `let size = if f > s { qty } else { qty / 2.0 };`. Beyond the calls above, the host binds the
  standard arithmetic set — `abs`, `sqrt`, `floor`, `ceiling`, `round`, `to_int`, `is_nan`, `min`,
  `max` — and the usual operators.

## When a script misbehaves

A hook that errors places no orders that bar and the run continues. After 10 consecutive errors the
strategy switches itself off for the rest of the run. Both are recorded in `../user_data/logs/compile.log`
— look there first when a strategy loaded but never traded.

## In a source checkout

`crates/vike-rhai/src/engine/bindable.rs`'s `RHAI_INDICATORS` is the authoritative set of bound indicator
names — `vike-trader indicators` prints it, so that command and this page never need updating when an
indicator is added — and `crates/vike-rhai/src/engine/builtin.rs`'s `register_indicators` is the
authority for the CALL SHAPE (if it ever grows a richer one, the paragraph above is the stale half).
`crates/vike-rhai/src/engine/host.rs`'s `register_reads` is the authoritative read surface,
`crates/vike-rhai/src/tactics.rs`'s `register` the `strategy` object (its module doc is the
spelling), and `crates/vike-rhai/src/strategy.rs`'s `REMOVED_FUNCTIONS` the removed names; and
`crates/vike-rhai/src/lib.rs`'s own module doc is the authority for the call-unconditionally rule
above, down to why `engine::indicator_value`'s fed-once-per-bar cache makes a conditional call
silently wrong. If this README and those files ever disagree, they are right.
