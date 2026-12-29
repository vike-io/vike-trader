---
name: run-a-backtest
description: Run a strategy over stored history on the Vike backtest daemon (series inventory from a vike-datahub) and read the report. Use when the user asks to backtest, test a strategy on history, run a profile, check whether a strategy trades or profits on past bars, or try a strategy file against BTCUSDT (or any stored series). Also use when the user asks whether the server actually HAS the history a profile names, wants to see what a run will read first, asks to plan or dry-run a backtest, wants a run refused when the window is not covered, asks about missing bars, gaps or survivorship bias in a symbol list, or asks how a multi-symbol step is decided. Covers the profile TOML, discovering series and strategy files (list_series, list_strategies), planning with data.explain, arming the coverage gate (require_coverage, max_gap, on_gap, universe, run.decide), calling run_backtest, and reading TradingResults (final_equity, total_return, sharpe, max_drawdown, zero_trade, strategy_failures). Needs no credentials.
metadata:
  tools: "list_strategies list_series run_backtest read_trades run_status cancel_run"
  source: "ai/trader/backtesting ai/trader/tools/run_backtest ai/trader/tools/list_series ai/trader/tools/list_strategies trader/tutorials/rsi-mean-reversion-backtest"
---

# Run a backtest

A backtest runs a strategy over stored history and returns a `TradingResults`. ⚠ TWO servers answer
this skill and they are separate processes: `list_series` reads a `vike-datahub`'s inventory, while
`run_backtest` runs on the backtesthub at its own address — step 4 is where that starts costing
you something. It mutates nothing: the three tools this skill uses are all read-only, and the
zero-credentials promise holds end to end — no venue account and no API key are needed at any
step. The one key a run needs is this box's own device key on the hubs' access list (both hubs
always authenticate): `vike-trader backend mint-missing` makes it on the server's box, `vike-trader
backend connect` on any other.
(`https://vike.io/docs/ai/trader/backtesting`, `https://vike.io/docs/trader/tutorials/rsi-mean-reversion-backtest`,
`crates/vike-mcp/src/lib.rs`'s module doc.)

## What a profile is

The input to `run_backtest` is a **backtest profile TOML** string with a `[data]` table (which
series to run over), a `[strategy]` table (which strategy, and its params) and an `[account]` table
whose `cash` (the starting balance) is REQUIRED: the profile crosses verbatim, so nothing fills it
in for you. Minimal shape:

```toml
[data]
venue = "binance"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "1d"
from = "2024-01-01T00"
to = "2024-06-01T00"

[account]
initial_capital = 10000.0

[strategy]
file = "trend/buy_hold.rs"
```

The profile crosses the wire **verbatim**; the server's `ProfileBacktest::from_toml_str` is the
only parser. So a shape error — a bad range, a `[strategy] file` the server does not hold, a `[data]` table naming
a series the store does not hold — comes back from the server as `profile parse/validate failed:
…` after the connect, as an `isError` tool result. One parser, one error source.
(`https://vike.io/docs/ai/trader/tools/run_backtest`.)

`[data]` holds more than the keys that locate a series. It also carries the ones that answer *is
there enough history here to believe this run* — `explain`, `require_coverage`, `max_gap`, `on_gap`
and `universe` — and they matter most on THIS route, because the store sits on the server where you
cannot look at it. Absent, every one of them is byte-identical to a profile written before they
existed. Step 4 is the sequence that uses them.
(`crates/vike-backtest/src/run/profile/data_cfg.rs`'s `ProfileData`.)

A symbol whose NAME states a non-USD fiat quote (`USDJPY`, `EURGBP`) is refused on the default dollar
ledger. `[account] account_currency = "JPY"` states the ledger the run is booked in (the pair's own quote
currency): `cash` and the other money keys are then read in that currency, nothing is converted, and
mixed quotes stay refused. A server older than that key rejects the profile loudly (unknown field).
(`crates/vike-backtest/src/run/profile/account_config.rs`'s `ProfileAccount` and its sibling section files.)

⚠ The SERIES decides the account unless the profile says otherwise (one spot law in live, paper and
backtest): a spot pair (`BTCUSDT`) is a SPOT account, a perpetual (`BTCUSDT.P`) or another derivative a
margin account. On a spot account a sell past what it holds, less the sells already resting, is refused
in the live engine's words ("a spot account cannot sell more than it holds…"), so a strategy that goes
short trades long-only there: run it on the perpetual. `run_backtest` says each refusal and how many times
beside the report, as `refused_said`. `[account] margin_mode = "Cash"` makes every symbol spot, `"Cross"`
every symbol margin (a sell past the long opens a short, a spot pair's too); `"Isolated"` is refused
(vike does not run isolated margin yet); the word is written exactly so, and a lower-case `"cash"` is refused
naming the three. A server older than the key rejects the profile loudly (unknown
field). (`crates/vike-backtest/src/run/profile.rs`'s `cash_symbols`.)

⚠ At a shell those same five are FLAGS on `vike-trader backtest run` — `--explain-data`,
`--require-coverage`, `--max-gap`, `--on-gap`, `--universe` — sugar that writes exactly these keys,
so the two routes cannot answer differently:

```sh
vike-trader backtest run --profile run.toml --explain-data
vike-trader backtest run --profile run.toml --require-coverage --max-gap 1d --on-gap warn
```

Over a TOOL CALL there are no flags: the profile text is the entire input, which is why these are
keys at all. Do not look for a tool argument named after one, and do not put a `--flag` in the
TOML. (`--max-gap` and `--on-gap` are refused without `--require-coverage` — by the PROFILE, on the
far side, because they are the same keys; the whole flag table is published at
`crates/vike-trader/tests/fixtures/cli.json`.)

## Procedure

### 1. Find out what data exists — `list_series`

Call `list_series`, narrowed to what the user named (`{"venue": "bybit", "symbol": "SOLUSDT"}`):
`kind`, `venue` and `symbol` are each a case-insensitive substring, ANDed, and `{}` lists everything. It
returns `series`, one row per stored market series the filters kept:
`{kind, venue, symbol, group, interval, first_ts, last_ts, rows}`.

- `interval` is present for bar series and `null` for tick series.
- `first_ts`/`last_ts` are the coverage span (epoch milliseconds);
  pick the profile's `from`/`to` inside it instead of guessing.
- A blank `symbol` with a `group` means a **grouped** series (many symbols in one part file), not "no symbol".
- Account series (your own fills, orders, equity) are not rows; `withheld_account_series` counts them.
- The answer is capped (the tool's description says at how many rows): a cut one carries `truncated`
  and `total`. A series not shown may still be stored, so narrow with the filters rather than telling
  the user it is missing.
- Requires a reachable datahub at `--addr` (default `127.0.0.1:7878`). If nothing is listening,
  the result is a clean error beginning `cannot connect to datahub at` — not a panic.

(`https://vike.io/docs/ai/trader/tools/list_series`; `crates/vike-mcp/src/data_tools.rs`'s `tool_list_series`.)

If the store is empty, tell the user plainly that no data ships — no demo or synthetic tape
exists — and how to load REAL bars from the CLI: `vike-trader data history import FORMAT DATASET` reads a
vendor archive they downloaded onto the datahub's box, and
`vike-trader data history fetch VENUE:SYMBOL:INTERVAL --from … --to …` pulls real public bars with no
credentials and no venue account — ⚠ but it asks a DATAHUB to do the fetching, so it needs one
reachable (`--addr`, default `127.0.0.1:7878`), and that datahub asks `vike-gatewayhub` to make the
venue call, so that daemon must be running beside it. Where there is no server,
`vike-trader data history fetch --source starter` downloads the published dataset over plain HTTPS
instead. ⚠ Those are the only spellings that parse: the flat `data fetch-starter` and `data fetch`
that older text teaches are REFUSED (exit 2), each naming its replacement, and `--source demo` and
`seed-demo` are refused saying no demo data exists.
(`https://vike.io/docs/trader/tutorials/rsi-mean-reversion-backtest`.)

### 2. Find out which strategies the server holds — `list_strategies`

A strategy is a FILE in the backtest daemon's `strategies/` folder, a `.rs` or a `.rhai` file, and a
profile names it by its path under that folder: `[strategy] file = "trend/buy_hold.rs"`. Call
`list_strategies` with no arguments for the files the server holds, each by that path. Call it
rather than assuming a roster: the folder belongs to the server's box.

There is no inline script: a run carrying one is refused (step 5). A strategy you wrote runs once a
person puts its file in that folder; nothing here can put a file on that box.

A `[strategy] file` the server does not hold fails at profile load, so one call here before
authoring is worth it.
(`https://vike.io/docs/ai/trader/tools/list_strategies`; `crates/vike-mcp/src/backtest_tools.rs`'s
`tool_list_strategies`.)

### 3. Write the profile

Take `venue`, `symbols`, `kind` and `interval` from a `list_series` row and a `from`/`to` inside
its `first_ts..last_ts`. Set `[strategy] file` to a path from `list_strategies`, with
its knobs in `[strategy.params]`.

A params table is a READER, not a schema: keys the strategy does not read are ignored in silence
and every unread knob keeps its default. Check the knobs you set are ones the strategy reads.
(`https://vike.io/docs/trader/tutorials/rsi-mean-reversion-backtest`.)

**More than one symbol? Then `[run] decide` is a decision you are making either way.** Absent
(`"sequential"`) walks the symbols in the order `data.symbols` lists them — a list order nobody
chose, no profile records and no report shows. `"simultaneous"` makes the answer a property of the
instrument SET instead: the cross-sectional folds and the shared-cash allocator's tie-break walk a
canonical, name-derived order that no permutation of your list can change.

It is not free packaging, and the profile refuses the three combinations that would let a run claim
a cross-section it did not compute:

- it **implies `exchange.cash_gate`**, so the whole bar step routes through the shared-cash admission
  phase and the granular sub-bar lane is off — `data.detail_interval` is refused beside it, because
  the detail tape would be loaded, paid for and ignored;
- `kind = "tick"` is refused: the allocator it orders is reached only from the bar step, so a tick
  profile setting it would change nothing;
- an armed `[risk]` table or `risk.leverage_max` is refused — a DECLARED GAP rather than a
  preference. With a pre-trade gate armed the symbol judged first faces the whole step budget and
  later ones face the remainder, so the DECISION is still taken in list order; closing it needs a
  step-boundary budget snapshot that is not built.

Each of those comes back as `profile parse/validate failed: …` carrying that reason, before
anything computes. At a shell the same key is `--decide sequential|simultaneous`.
(`crates/vike-backtest/src/run/profile/account_config.rs`'s `ProfileAccount` and its sibling files; the refusals are `crates/vike-backtest/src/run/refusals.rs`'s `RefusalBacktestProfile`.)

**A portfolio of strategies: `[[mounts]]` instead of `[strategy]`.** Several strategy files over ONE
simulated account, each a mount as the live node runs it: one cash pool, one `[risk]` gate. Per closed
bar of each symbol, in the slice's order (its slots by first appearance in mount order), the mounts
that trade it decide in list order and each order is judged as it is placed: the live drain's
per-bar-event order.

```toml
[account]
initial_capital = 10000.0

[risk]
mount_leverage_max = 3.0   # every mount's default cap, never a cap on their sum

[[mounts]]
symbols = ["BTCUSDT.P", "ETHUSDT.P"]   # slots of the one [data] slice; two mounts may share one
max_leverage = 2.0                     # may only narrow risk.mount_leverage_max
max_loss = 1500.0                      # the mount's loss latch, in the run's ledger currency
[mounts.strategy]
file = "trend/lube.rs"

[[mounts]]
symbols = ["SOLUSDT.P"]
[mounts.strategy]
file = "mean_reversion/band.rs"
```

A profile names `[strategy]` OR `[[mounts]]`, never both: the `--param`, `--preset`, `--strategy`
flags and a `--set strategy.…` write `[strategy]`, so edit a mount's own
table instead. Every slot of `[data]` must be some mount's. The mounts must charge the same
commission and slippage and fill by the same header law. Refused beside `[walkforward]`, a
`[paramscan]` grid, `[permutation]`, `decide = "simultaneous"` and the tick lane, with two or
more mounts beside `[exchange.in_bar] fill_at_close` or `committed_stops`, and never answered from
a saved run. The report adds `mounts`: one row a mount (its trades, win %, profit
factor, PnL, leverage refusals, when its loss budget latched) and `unattributed_pnl`; the account's
figures above it are every mount's together.
(`crates/vike-backtest/src/run/profile/mounts_config.rs`'s `mount_refusals`.)

### 4. Plan before you compute — `data.explain`

⚠ **`list_series` is not looking at the store the backtest will read.** That call goes to the
datahub at `--addr`; `run_backtest` goes to the backtesthub at `--backtest-addr`, a separate
process that reads history from the datahub at ITS configured address, which need not be the one
`--addr` names. A series the inventory listed is therefore not by itself evidence the backtest
daemon can read it. `data.explain` is how you ask the side that will
actually run.

Set it and call `run_backtest` exactly as you would to run:

```toml
[data]
venue = "binance"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "1d"
from = "2024-01-01T00"
to = "2024-06-01T00"
explain = true

[account]
initial_capital = 10000.0

[strategy]
file = "trend/buy_hold.rs"
```

Nothing computes. The profile is still parsed and validated first — a plan for a profile that could
not run is a plan for nothing — and then the server returns the PLAN as the run's report document:
`{ "report": { "explained": true, … } }`, whatever `whole` says. **Test `explained` to tell a plan
from a report**: a run asked `whole: true` arrives under the same key. It needs no wire verb of its own for the same reason the flags are
keys: only the profile text crosses.
(`crates/vike-backtesthub/src/backtesthub_server/verbs.rs`'s `explain_instead_of_running`.)

The document carries its own rendered SENTENCES as well as its fields, because this client has no
renderer for a shape it has never seen. Read `report.explain` — an array of lines — before the
fields:

| line | what it answers |
| --- | --- |
| `store: …` | which store answered. ⚠ On this route it names no address and no rung: the daemon was handed an already-open handle, so the sentence points at the datahub address the daemon printed when it started instead. An address guessed here would be the most confidently wrong field in the document |
| `window: <from> .. <to>` | the resolved window, an unbounded side spelled `-inf`/`+inf` |
| `slice: kind=… interval=… · N series, M held · R rows` | how many series this run opens, and how many the store actually holds |
| `note: …` | what is not per-series — an un-enumerable store, a `[walkforward]` table that will slice this window, a gap query the store refused |
| `series kind=… venue=… symbol=… interval=… [role]` | one per series (`group=…` in place of `symbol=…` for a grouped one), with its role (`price`, `detail`, `funding`, `properties`), its rows/days/parts/bytes and its recorded span — or `NOT HELD`, or `PRESENT AND EMPTY` |
| `    MISSING <kind> <span> (<len>)` | indented under its series: what the window asked for and that series does not hold |
| `total: …` | the shortfall, ⚠ SUMMED ACROSS SERIES — one day short on two series reads as two days |

`M held` beside `N series` is the line most worth reading first: a run whose price lane is
`NOT HELD` has nothing to compute, and nothing in a report would have said so. The gate below is
what stops it. (`crates/vike-backtesthub-client/src/data_plan.rs`'s `DataPlan`.)

#### Arm the gate, and see its verdict before you obey it

`require_coverage = true` arms the coverage gate: a run whose window the store does not cover is
refused, with the missing spans named per series. It exists for one failure — a window with a
complete trade tape and no book at all runs to completion and **reports fills**, while per series
nothing looks wrong. Two keys tune it, and **both are refused without it**, because a disposition
or a tolerance for a gate nobody armed is a key that reads as though it stopped something:

- `max_gap = "1d"` — how much ONE missing span may be before it is a finding; absent is zero
  tolerance. Per SPAN, not a total — and a series the store does not hold AT ALL is exempt under
  every value, because that is a lane that was never recorded rather than a gap of some length. A
  bar count (`"200bars"`) and a calendar span (`"3mo"`) are refused by name: write fixed time.
- `on_gap = "refuse" | "warn" | "run"` — what an armed gate DOES. `refuse` is the default, because
  a gate that only warns is invisible on every run nobody reads. `run` leaves it inert while
  keeping the file's statement of what this run is supposed to require.

⚠ **`warn` still runs, and says so in the report's `data_warnings`.** That list carries the gate's
findings, `universe = "covered"`'s, and any tick symbol that had no rows (that run covers the other
symbols only); it is absent on a clean run, and the numbers are computed either way. Read it before
the numbers, and plan first rather than run and read.
(`crates/vike-backtest/src/run/dispatch.rs`'s `run_backtest`.)

`universe` is the point-in-time membership rule, and a different question from coverage: `declared`
(the default) takes the symbol list verbatim, `covered` names every member whose tape does not span
the window and runs anyway, `strict` refuses that run. It judges the ENDS of the window — a member
that was not there when it opened, or that stopped before it closed — where the coverage gate
judges interior holes. The bias it catches is the one that bites: a symbol list chosen TODAY is a
list of survivors. ⚠ **None of the three ever drops a member**, deliberately — editing the universe
stays your act, because a universe a run narrowed silently would not be the one the profile names.

So the sequence is three calls, and the middle one is the point:

1. `explain = true` alone — what does the store hold.
2. `explain = true` **beside** `require_coverage = true` (and `max_gap` / `on_gap` / `universe`) —
   the same plan, plus a `coverage` field whenever the gate is armed and a `universe` field
   whenever the rule is not `declared`. When either has a finding, `report.explain` grows a
   `-- data.require_coverage would report --` or `-- data.universe would report --` section saying
   what it is. Still nothing computes: the explain door is the first thing the server does, so it
   answers BEFORE the gate could refuse. This is how you read a verdict without obeying it.
3. Drop `explain`, call `run_backtest` again. Now the gate enforces and the run happens.

(`crates/vike-backtest/src/run/data_plan/verdict.rs`'s `explain_document` and `enforce`.)

### 5. Run it — `run_backtest`

Arguments (from `tools_spec`'s `inputSchema`):

| argument | type | required | meaning |
| --- | --- | :---: | --- |
| `profile` | string | yes | a backtest profile TOML with [data]/[account]/[strategy] ([account] initial_capital is required); a non-empty [paramscan] table is refused here (run_sweep runs it) |
| `script` | string | no | NO LONGER SUPPORTED, refused when given: a strategy is a FILE under the daemon's strategies/ folder, named by the profile's [strategy] file |
| `fresh` | boolean | no | run it even when the daemon saved an IDENTICAL run it could answer from (CLI: --fresh): a measurement, or a strategy that answers otherwise each time. An answer given back from a saved run is marked answered_from_saved_run. Default false |
| `price` | boolean | no | answer the run's ESTIMATE in CPU units before it runs, and run nothing (1 unit = 1 CPU-second of the server): its event-passes (bars, trades or quotes, times a search's variants or a walk's windows) at its strategy's own rate from your last runs of it, else a reference rate, plus a build of a new .rs text. Default false |
| `whole` | boolean | no | answer the WHOLE report (the forecasts, and every closed trade when the profile writes [report] closed_trades_list = true), exactly as the daemon wrote it, instead of the summary (CLI: --whole). It can be megabytes: read the trades page by page with read_trades instead. Default false |
| `background` | boolean | no | start it in the BACKGROUND, a job of the backtest daemon: the call answers a run_id at once, run_status reports the run and its answer, cancel_run stops it. The job outlives this server's process. Default false |

- A missing `profile` is a tool error before anything connects.
- A `script` is refused before anything connects, as `error [backtest.script_unsupported]`, naming
  the fix: put the strategy in a file under `strategies/` and name it with `[strategy] file`. It
  used to be injected as `[strategy.params].src`, which the run dropped unread while the profile's
  file ran, so an old call that seemed to test a script never did.
- Connect failure is a clean error naming the daemon it could not reach and how to start one —
  `cannot connect to the backtest daemon at …`, ending in the sentence that names
  `vike-backend backtesthub --addr` as the thing to start.
  ⚠ That is a DIFFERENT address from the one `list_series` dials: the inventory comes from
  the datahub at `--addr`, this run from the backtesthub at `--backtest-addr`, so one being up
  says nothing about the other.
- Every served backtesthub authenticates, and every run verb needs WRITE scope: a box whose device
  key is not on the daemon's access list is refused at connect, as `the backtest daemon at …
  refused this box: …`.

(`crates/vike-mcp/src/backtest_tools.rs`'s `backtest_body`; `crates/vike-mcp/src/tool_schemas.rs`'s `tools_spec`;
`https://vike.io/docs/ai/trader/tools/run_backtest`.)

### 6. Read the report

By default the result is `{ "summary": … }`, the run's SUMMARY: the document
`vike-trader backtest run --json` prints. The run's trades and its whole curve stay on the server.

| key | meaning |
| --- | --- |
| `summary.run` | the id `read_trades` pages this run's trades by |
| `summary.n_trades` | how many trades closed: the length of the list `read_trades` pages |
| `summary.rows` | every metric row as `[id, text]`, as the CLI's table prints it |
| `summary.curve` | the equity curve thinned to about 2,000 `[step, equity]` points; `curve_len` is its whole length |
| `summary.refused` | each reason the run refused an order, and how often (`refused_said` beside the answer words them) |
| `summary.results` | the `TradingResults` below, without its trade list and curves |

With `whole: true` the result is `{ "report": … }`: the whole `TradingResults` exactly as the
server serialized it, every closed trade included. That is megabytes on a long run, so ask for it
only when the trades must come back in one answer. Otherwise read them page by page with
`read_trades`: `run` is `summary.run`, `page` counts from 0, and `page_size` is 200 by default and
at most 1000. Each page answers `total`, `page`, `page_size` and its `trades` (entry and exit time
and price, size, pnl, commissions, mae and mfe, side). A profile with `explain = true` answers its
plan as `{ "report": … }` whatever `whole` says.

The `TradingResults` fields (`summary.results`, or `{ "report": … }` with `whole: true`):

| field | meaning |
| --- | --- |
| `name` | the profile's free-form `name`, or `null` |
| `final_equity` | closing equity |
| `total_return` | fractional return, first to last equity-curve point |
| `n_trades` · `win_rate` | trade count, and the fraction with positive PnL |
| `sharpe` | annualized Sharpe of per-bar returns (252 for daily bars), or of a tick run's per-step closes (`returns_interval_ms` names the step) |
| `max_drawdown` | largest peak-to-trough drop, a positive fraction of the peak |
| `profit_factor` | gross profit over gross loss; **`null` when non-finite** |
| `funding_paid` | net perp funding cashflow, received-positive; `0.0` for spot, and for any run whose profile does not say `[run] attach_funding = true` (absent is off) |
| `per_symbol_pnl` | multi-symbol event runs only; empty otherwise |
| `zero_trade` | present **only** when no trades closed and equity never moved |
| `strategy_failures` | present **only** when the strategy's hooks failed: `count`, `first_at` (epoch ms), the first five distinct `messages`, `disabled` |

⚠ **Read `strategy_failures` before every other field.** Present, the result is NOT trustworthy,
however normal it looks: say so first, quote its `messages`, and when `disabled` is `true` say the
strategy stopped trading (no earlier than `first_at`) and placed no order after it. At a shell it is
the `STRATEGY FAILED N time(s) …` line. The `read-a-backtest-report` skill's step 2 is the whole
reading.

Then read `zero_trade` on a disappointing run: it is a ranked list of probable causes (gate
drops, stale-price deferrals, session skips, warm-up), not an empty stats block. On a
mean-reversion strategy the usual cause is thresholds the tape never reached.

Never report one number as the verdict. The tutorial's own demo run shows a Sharpe of 1.6844 on a
run that lost fourteen times the account — Sharpe is computed on per-bar returns and says nothing
about whether the account survived, which is why drawdown and equity sit beside it. Also state
that one symbol over one range is one sample; the next step is a walk-forward, not a conclusion.
(`https://vike.io/docs/ai/trader/tools/run_backtest`, `https://vike.io/docs/trader/tutorials/rsi-mean-reversion-backtest`.)

## Failure checklist

- `cannot connect to datahub at …` — no server at `--addr` (`list_series`); nothing to retry until
  one is running. `cannot connect to the backtest daemon at …` is the other one, at
  `--backtest-addr`, and the two are separate processes.
- `profile parse/validate failed: …` — fix the profile shape from the message (unknown strategy,
  bad range, series not in the store); re-run `list_series`/`list_strategies` if unsure.
- `profile parse/validate failed: … data.on_gap is set without data.require_coverage = true …` (or
  the same for `data.max_gap`) — arm the gate, or remove the key. It is refused rather than
  ignored precisely because it reads as though it stopped something.
- `harness data error: data.require_coverage is armed …` (ending `Nothing ran.`) — the gate fired,
  and the missing spans are named in the message. Fill them, widen `max_gap` if the gap is
  genuinely acceptable, or set `on_gap = "warn"` — and re-plan with `explain = true` rather than
  guessing which of the three you meant.
- `harness data error: data.universe = "strict" …` (ending `Nothing ran.`) — move `from` to a date
  every member covers, drop the members that were not there, or set `universe = "covered"` to run
  with the finding on the record. Nothing narrows the slice for you.
- A flat curve from a Rhai script — a misspelled indicator errors on every bar and, after ten
  consecutive errors, the strategy switches itself off and never trades again. The report says so:
  `strategy_failures` with `disabled: true` and the error in `messages`.
- Silent wrong result — a params key the strategy never reads (see step 3).
