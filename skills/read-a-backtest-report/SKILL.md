---
name: read-a-backtest-report
description: Read a vike backtest report honestly — every TradingResults row (final_equity, total_return, n_trades, win_rate, sharpe, max_drawdown, profit_factor, funding_paid, per_symbol_pnl, zero_trade, strategy_failures), what the Sharpe annualization factor is for the profile's interval, the overfitting checks (n_candidates, deflated Sharpe, PBO, walk-forward consistency) to run before believing a Sharpe, and what the compact report cannot tell you (no trade list, no equity curve, no Monte Carlo). Use when a user asks to interpret, explain, evaluate, trust, compare or summarize backtest results, a Sharpe ratio, a drawdown, a win rate, a zero-trade run, a strategy that failed or was disabled during the run, or asks "is this strategy overfit" / "is this Sharpe real" after run_backtest. Also covers re-reading a run already on disk — the whole tearsheet as one HTML page, the metric catalog, and which section flags are still refused and what answers instead.
metadata:
  tools: "run_backtest read_trades"
  source: "trader/guides/read-a-report trader/tutorials/monte-carlo-and-overfitting ai/trader/tools/run_backtest"
---

# Read a backtest report

A finished backtest returns one flat summary. Its numbers are trustworthy for one reason:
`crates/vike-analytics/src/results.rs`'s `TradingResults` does no metric maths of its own — every
field is a pass-through from the run result or a single `metrics::` call — so a wrong number is a
wiring bug, not a maths bug. What the report is NOT is a verdict: the Sharpe is the maximum of
however many configurations were searched, and the equity path is the order the trades happened to
land in. This procedure reads the rows, names the scale they are on, and lists the checks that stand
between a number and a belief.

## Procedure

### 1. Get the report (or take the one the user already has)

Call `run_backtest` with:

- `profile` (string, **required**) — the backtest profile TOML: `[data]`, `[strategy]` and
  `[account]`, whose `cash` is required. A missing `profile` is a tool error before anything connects. The strategy is a FILE
  under the server's `strategies/` folder, named by `[strategy] file` (its path under that folder),
  with its knobs in `[strategy.params]`.
- `script` — no longer supported: a call carrying one is refused before anything connects, as
  `error [backtest.script_unsupported]`, naming the fix: put the strategy in a file under
  `strategies/` and name it with `[strategy] file`. A strategy you wrote runs once a person puts its
  file in that folder.

The tool is `readOnlyHint: true` — a backtest mutates nothing — so there is no preview/confirm
gate. It returns `{ "summary": … }`: the run's summary, whose `results` is the `TradingResults`
without its trade list and curves, and whose `run` names the run `read_trades` pages the trades of.
With `whole: true` it returns `{ "report": … }`, the whole `TradingResults` exactly as the server
serialized it. Every field below reads the same in either.

Two failure shapes to recognise, both clean tool errors rather than reports:
- `cannot connect to the backtest daemon at …` — the backtesthub named by `--backtest-addr` is
  unreachable (`the backtest daemon at … refused this box` when it answered and this box's device
  key is not on its access list).
- `profile parse/validate failed: …` — the server's own parser (the only one in the loop) rejected
  the profile: a bad range, a `[strategy] file` the server does not hold, a `[data]` table naming a series the store
  does not hold. This arrives as an `isError` result.

Reference: `https://vike.io/docs/ai/trader/tools/run_backtest`.

### 2. Read `strategy_failures` FIRST on every run, then `zero_trade` on a disappointing one

`strategy_failures` is present **only** when the strategy's own hooks failed during the run (a `.rs`
file's hook that panicked, a `.rhai` script's hook that raised), and when it is present **the result
is NOT trustworthy**, however normal its numbers look: the strategy did not run as written. Say so
FIRST, before any number, and quote what it carries
(`crates/vike-model/src/strategy/failures.rs`'s `StrategyFailures`):

- `count`: how many hook calls failed;
- `first_at`: the strategy clock of the first failure, epoch ms (absent when there was no clock);
- `messages`: the first five DISTINCT messages, in the order first seen. Quote them as they are. A
  `.rhai` one reads `<hook>: <Rhai's error>`; a `.rs` one names only the hook and that it panicked,
  because the panic's own text stays on the engine's stderr;
- `disabled`: `true` when the strategy STOPPED running its hooks (a `.rhai` script after ten errors in
  a row) and placed no order after it. Then say the strategy stopped trading, no earlier than
  `first_at` (the block holds the first failure's time, not the switch-off's): what follows is the
  account sitting still, not the strategy's result.

Decide on those typed fields, never on the messages' words. On a portfolio (`[[mounts]]`) the block is
every mount's together and does not say which mount failed. `vike-trader` prints it as one line,
`STRATEGY FAILED N time(s), first at <UTC>: <messages>`, ending
`; the strategy was DISABLED and placed no order after it` when `disabled`. A clean run has no key,
and neither has a run from a backtest daemon older than the block.

`zero_trade` is present **only** when the run closed no trades AND equity never moved off the
starting cash. Then it is a ranked list of probable causes, most-probable first — not an empty stats
block — composed by `crates/vike-analytics/src/zero_trade.rs`'s `ZeroTradeReport::analyze` from
counters the engine already accumulated. Each cause carries a stable kebab-case code:
`no-data`, `warmup-shortfall`, `orders-denied`, `stale-price`, `session-closed`, `no-orders`
(the catch-all, so the list is never empty). If this field is present, report its top cause and
stop: "total return 0%, Sharpe NaN, max drawdown 0%" says nothing about why. When `strategy_failures`
is present beside it, THAT is the cause: a strategy that failed on every bar placed no order, which
`zero_trade` can only rank as `no-orders`.

It is inert by construction: a run that closed a trade OR moved equity gets no `zero_trade`. An
open-and-hold position (zero closed trades, real marked position) is deliberately not flagged —
its equity curve moved.

### 3. Read every row, in this order

| Field | What it is | How to read it |
| --- | --- | --- |
| `name` | the profile's free-form `name`, or `null` | identification only |
| `final_equity` | closing equity | the absolute number `total_return` is relative to |
| `total_return` | fractional return, first to last equity-curve point | a fraction, not a percent, in JSON |
| `n_trades` | closed trade count | the denominator of everything below; a small count makes every ratio noise |
| `win_rate` | fraction of trades with positive PnL | says nothing about size — pair it with `profit_factor` |
| `sharpe` | annualized Sharpe of per-bar returns, or of a tick run's per-step closes | on the scale in step 4 — the row most often misread |
| `max_drawdown` | largest peak-to-trough drop, a POSITIVE fraction of the peak | one path's drawdown; see step 6 |
| `profit_factor` | gross profit over gross loss | `null` when non-finite: no losing trades but some profit is "no meaningful ratio", not a number. In-struct sentinel is `INFINITY` for that case and `0.0` when there is neither profit nor loss. Not printed in the human table — it exists for ranking objectives and JSON consumers |
| `funding_paid` | net perp funding cashflow, received-positive, paid-negative | `0.0` for a spot run, and for any run whose profile does not say `[run] attach_funding = true` (absent is off); prints in the human table only when nonzero |
| `per_symbol_pnl` | per-symbol PnL | populated on multi-symbol event runs only; empty for single-symbol and vector runs |

The human table (`vike-trader backtest run`) prints `total_return`, `win_rate` and `max_drawdown` as
percentages at four decimals and `sharpe` at four; the JSON carries fractions. Do not mix the two in
a write-up. Reference: `https://vike.io/docs/trader/guides/read-a-report`.

Those rows are what the flat summary carries — they are not everything this tree can measure. The
catalog is a command, and it is the one reading call that needs no run at all:

```sh
vike-trader backtest show --metrics-list
```

`crates/vike-analytics/src/metric_catalog/selection.rs`'s `metric_list_text` prints one line per metric id
with where it is stored and what it measures, each tagged `core` (on every `report.json`) or `ext`
(in its `extended` block, which a run recorded before that block existed does not have), then the
rows declared ABSENT — computable by this tree and not answerable from a run record at all. It
names no run, reads no runs directory and needs no project above the working directory, which is the
whole shape of the flag: it answers "what can I ask for" on a box where nothing has been run yet.
`--out FILE` composes with it. `--json` does not, and neither does anything that renders a run — the
listing and a rendering are two documents and picking one would be a guess.

⚠ **Do not type the selection grammar that table's own header advertises.** It names `--metrics
compact`, `--metrics full` and a comma list; `show --metrics` is a bare switch today and answers a
value with `--metrics takes no value`. The parser that grammar belongs to is
`crates/vike-analytics/src/metric_catalog/selection.rs`'s `parse_metric_selection`, and no door reaches it
yet. A bare `--metrics` renders `report.json`'s keys, one `key = value` line each.

### 4. Name the annualization factor before quoting the Sharpe

The factor is DERIVED from the profile's `[data].interval`, by
`crates/vike-backtest/src/run/report.rs`'s `periods_per_year` — the single source of truth, so
the single-run binary and a sweep rank on the same scale:

- daily bars anchor at **252**;
- every other interval scales off that by how many fit in a day:
  `252 · (86_400_000 / interval_ms)` — so `1h` is 6,048 and `1m` is 362,880;
- a **tick** report that carries `returns_interval_ms` (every tick run since 2026-11-20) is
  annualized at that step: its curve keeps one equity close a step (the seed bars' interval, else a
  minute), so `returns_interval_ms: 60000` is the `1m` factor, 362,880, on a bar run's scale. Its
  `max_drawdown` is still every tick's. A tick report WITHOUT it (saved earlier, or run with
  `report.equity_sample_every = 1`) has per-tick returns at the default factor: no honest
  observation count, and not comparable with one that has the key. Say which when quoting a tick
  run's Sharpe.

Two stated limits to carry into the write-up: 252 is the equity convention of 252 trading days,
while these markets trade 24/7 (a defensible crypto anchor would be 365 — a separate decision, not
applied). And the factor used to be 252 for everything, which understated every intraday Sharpe by
about 37.9 (`sqrt(1440)`) while still looking like a Sharpe; a report from before that fix is on a
different scale from one after it.

⚠ **The factor is fixed when the run RUNS, and a stored run cannot be re-annualized.**
`vike-trader report run:<run> --periods-per-year N` is REFUSED rather than quietly dropped, and the reason
is the honest one: that Sharpe was annualized at run time, and redoing it needs the per-bar returns
a decimated curve cannot give back. Changing `[data].interval` and re-running is what moves it. The
flag belongs to a LIVE account's report (`report account:<venue>/<LABEL>`), which is not a backtest.

### 5. Run the overfitting checks before believing the Sharpe

From ONE run you can compute the probabilistic Sharpe and nothing more. The deflated Sharpe and the
probability of backtest overfitting (PBO) both need the **set of trials** the winner was picked
from. So, before calling a Sharpe real:

1. **Ask how many configurations were tried.** `n_candidates` is the first number to check when a
   result looks too good. A report handed over alone has an unknown trial count; say that.
2. **Feed the candidates, not the survivors.** `crates/vike-analytics/src/overfit.rs`'s
   `audit_selection` takes the full candidate arrays PLUS the selected index; a survivors-only call
   reports `n_candidates == 1` and says so in the verdict, and inconsistent inputs return `None` —
   an unauditable selection is not a passing one. `effective_n_trials` and `pbo_cscv` are only as
   good as the trial set they are given, and the failure is silent.
3. **Never hand `overfit::` an annualized Sharpe.** `sharpe_moments(equity_curve)` is the one
   sanctioned entry, producing `sr_per_obs`, `n_obs`, `skew`, `kurt`; the annualized figure is a
   display quantity for a different reader.
4. **Read `selected_trades` beside the Sharpe.** A mean-reversion family dies by starvation (too
   few divergences) before it dies by unprofitability, and a Sharpe-ranked sweep cannot see that.
5. **Score the verdict** with `overfit_verdict(pbo, deflated_sharpe, profitable_step_share)`: PBO above 0.5
   scores two points, above 0.2 one; deflated Sharpe below 0.5 scores two, below 0.9 one;
   walk-forward consistency below 0.5 scores one. Three or more is `High`, one or two `Medium`,
   zero `Low`. A `NaN` PBO is NOT assessed — it gets its own reason row, not a vote toward `Low`.

Producing the trial set honestly is the job of sweeps and walk-forward
(`https://vike.io/docs/trader/backtesting/sweeps`, `https://vike.io/docs/trader/backtesting/walk-forward`); reference for the
checks: `https://vike.io/docs/trader/tutorials/monte-carlo-and-overfitting`.

### 6. Ask how much of the path was ordering (Monte Carlo)

`vike_analytics::montecarlo` resamples the observed trade list into synthetic equity paths:
- `Shuffle` reorders the trades — same terminal equity on every path, what varies is the SHAPE and
  so the drawdown;
- `Bootstrap` samples with replacement — terminal equity varies too.

`mc_summary(trade_pnls, start_equity, n_sims, seed, ruin_percent)` is the one-call shuffle version:
terminal equity at the 5th/50th/95th percentiles, max drawdown at the 50th/95th, `prob_loss` (share
of paths ending at or below start) and `risk_of_ruin` (share ending at or below
`ruin_percent × start_equity`). Decide and STATE which P&L was fed: `Trade.pnl` is gross price P&L,
`Trade.commissions` is the round-trip cost carried separately — `pnl − commissions` is the one you can spend. The
seed reproduces run-to-run within this implementation only; there is no golden fixture.

### 7. Hand the whole run over as one page (`--html`)

Steps 3–6 read numbers. Somebody who wants to LOOK at the run wants the document, and a run that
persisted has one — re-rendered off the artifact, with no engine, no store and no socket:

```sh
vike-trader backtest ls                                  # what is on disk
vike-trader backtest show @last --html --out sheet.html  # the whole tearsheet, one file
```

⚠ `--html` is a BARE SWITCH and `--out` is the destination — there is no `--html PATH`. Without
`--out` the document goes to stdout. The selector is a run id, a unique prefix, `@last`,
`@last:<kind>` or a `@mark`, and never empty.

`crates/vike-analytics/src/html.rs`'s `render_html` writes one self-contained page: a metrics
table, an equity-curve chart, an underwater-drawdown chart, and a monthly-returns table when the
stored timestamps support calendar bucketing.

⚠ **Two provenances meet in that document, and telling them apart is this procedure's whole
subject.** The metrics table is `report.json` carried through value by value by
`crates/vike-analytics/src/results_table.rs`'s `TradingResultsTable::from_report` — including its `None`s,
so a report with no `extended` block renders `not recorded` for every extended metric rather than
a tearsheet of zeros. Everything DRAWN is read off `series.json` as stored: past
`crates/vike-runs/src/lib.rs`'s `MAX_EQUITY_SAMPLES` that curve is thinned (`stride` above `1`),
and the charts, their range captions and `crates/vike-analytics/src/html.rs`'s `monthly_table` cells
are then a picture of a sample. So the underwater chart's worst point can be SHALLOWER than the
`max_drawdown` printed in the table above it, and the monthly cells are returns between KEPT
samples. Find out which run you are holding before quoting either:

```sh
vike-trader backtest show @last --export equity          # the curve, with its stride and source_len
```

A run that stored no `series.json` renders its metrics and no chart, says so on stderr, and is the
honest document for such a run rather than an error. A run with no `report.json` is refused instead:
the manifest is written LAST, so that run stopped before it finished.

⚠ `--html` is refused BY NAME beside every other flag that decides what is rendered — the section
flags, `--export`, the metric listing — and beside `--json`, each with its own sentence
(`crates/vike-trader/src/cmd/backtest/read/show.rs`'s `refuse_a_second_document`). Two documents were asked for
and picking one would be a guess. Run the verb twice; `--out` is the one flag that composes.

### 8. Say what the report cannot tell you

- **`engine: vector` means the vectorized kernel made these numbers, not the event engine.** A run
  whose profile says `[run] engine = "vector"` answers `engine: "vector"` beside its report, its
  stamp carries `run.engine = "vector"`, and the human table prints `engine: vector`; an event run
  carries none of them. Such a run filled the strategy file's `vector` signals at the next bar's
  open: no stop or take inside a bar, no bracket, no pre-trade ceiling, no detail bars, and a
  sweep's point no closed-trade block (it runs on the bare kernel; run the point alone for it).
  Quote the label with every number, never set a vector result beside an event result as the same
  run, and take the event run's figure where the two differ.

- **No trade list, no equity curve.** `TradingResults` is deliberately compact — the human table,
  the `--json` schema and the sweep's ranking source. Steps 5 and 6 read `TradingRecord`'s
  `trades` and `equity_curve` in process, from the caller that ran the backtest — NOT from the
  report `run_backtest` returns and not from a persisted `report.json`. Through MCP, `read_trades`
  pages a run's round trips by its `summary.run`.
- **A stored RUN keeps both, bounded, in other files.** `report.json` holds neither, but the run
  directory does: `backtest show <run> --export trades` prints `trades.json` and `--export equity`
  prints `series.json`. Each is capped. The ledger is a chronological PREFIX — never a sample — once
  its `source_len` exceeds the trades it kept, and the curve is decimated past
  `MAX_EQUITY_SAMPLES`. So a Monte Carlo over an exported ledger resamples that prefix rather than
  the run: compare the two numbers and say which you had. `--export fills` is refused by NAME, at
  every run size — a backtest computes fills, consumes them into `report.json`'s scalars and drops
  them.
- **A search is ONE run, not one per point.** A sweep, a euler refinement or a TPE run answers with
  a `ParamscanReport` — a different document: every point's overrides and report, best first — and
  the backtesthub saves it as one run whose `report.json` is that table (`saved_run`); no point gets
  a run directory of its own
  (`crates/vike-backtesthub/src/backtesthub_server/saved_run.rs`'s module doc).
- **One `max_drawdown` is one path.** The distribution is step 6's answer, not the report's.
- **`--drawdowns` is refused, and NOT for the reason the flag's old message gave.** The renderer is
  not missing: `crates/vike-analytics/src/periods.rs`'s `drawdown_table` folds the episodes and
  `drawdown_table_text` renders them, both linked into the binary, and the curve they read is in the
  run record. What is missing is the WIRING. What works today: `--export equity` hands you the
  curve, and `vike-trader report run:<run>` recomputes the single WORST drawdown from it — exact at
  `stride` 1, and `null` with the reason printed beside it on a thinned curve
  (`crates/vike-trader/src/cmd/report/stored.rs`'s `derived_of`).
- **`--breakdown` is refused at PARSE time, before any run is resolved.** Its reason — a period
  breakdown recomputed off a decimated curve would disagree with `report.json`'s own numbers — is
  true only of a thinned run, and that guard reads the command line alone, so it cannot tell whether
  YOURS was one. `vike-trader report run:<run> --breakdown day|month` evaluates the condition per run off
  the same `series.json` and refuses only the runs that really were thinned, naming the stride
  (`crates/vike-trader/src/cmd/report/stored.rs`'s `breakdown_of`). That is the command to type; the
  `show` flag is not a smaller version of it.
- **A Sharpe with no trial count is unaudited.** State the annualization factor and that
  `n_candidates` is unknown if it is.
- **`vike-trader report run:<run>` re-reads a finished run off disk, and `run:` is part of the
  spelling.** A bare `report <run>` and the live-journal `report --node HOST:PORT` are retired and
  refused, each naming the spelling that replaced it; a live account's report is
  `report account:<venue>/<LABEL>`. `--cash CASH` and `--periods-per-year N` belong to a live report
  ALONE and are REFUSED on a stored run rather than dropped — a silently-ignored `--cash` would hand
  somebody ratios they believe were rescaled to their account.

## Write-up template

State, in this order: `strategy_failures` if present (the result is not trustworthy, its count, its
first messages, and whether the strategy was disabled); `zero_trade` cause if present; `n_trades`; `total_return` and
`final_equity`; `sharpe` WITH its factor ("annualized at 6,048 for 1h bars"); `max_drawdown`;
`profit_factor` (or "no meaningful ratio" when `null`); `funding_paid` if nonzero; the trial count
(or "unknown — unaudited"); which P&L any Monte Carlo used; and, if you handed over a tearsheet,
whether the curve behind its charts was thinned. Numbers without those qualifiers are not a reading,
they are a table.
