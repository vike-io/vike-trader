# `compare/`: vike against other backtest engines

The test behind the Performance page. Every engine runs ONE strategy over the SAME bars and must trade exactly the
same, fill for fill; only then is its time published.

- **Strategy.** SMA 10/50 on closes, long and short. When the fast average crosses above the slow one, go long 1
  unit. When it crosses below, reverse into a short of 1 unit. A fill happens at the next bar's open. No commission,
  1,000,000 USD of cash. A cross means: fast above slow on this bar, at or below it on the bar before (vike's `Cross`).
  vike runs [`strategies/trend/sma_10_50_long_short.rs`](strategies/trend/sma_10_50_long_short.rs) through
  [`profiles/sma.toml`](profiles/sma.toml). Each other engine writes the same rules in its own form.
- **Bars.** [`datasets.toml`](datasets.toml) lists them. Each data set is one series of vike's datahub, exported with
  `vike-trader data history export --format csv`, and pinned by its sha256. Every engine reads the same CSV, except
  `vike_cli` and `vike_mcp`: they read the same bars from the datahub, as a user's run does.
- **Proof.** Each engine prints a fills hash: the sha256 over every fill's (bar, side, size, price bits). A reversal
  counts as one fill. [`check.py`](check.py) holds every line to `vike_direct:core`'s trades and hash. A line that
  differs is not published.

## Layout

```
compare/
├── datasets.toml        the data sets; a new size is one [[dataset]] here
├── profiles/sma.toml    the one profile every vike engine fills in
├── strategies/          the one strategy file vike runs
├── engines/<name>/      one folder an engine: engine.toml, its run, requirements.txt
├── common/bench.py      the contract, for the engines written in Python
├── common/run.py        the runner (run.sh)
├── run.sh               runs the engines and data sets you NAME, nothing else
├── check.py             which lines may be published
├── tables.py            the page's tables, from the lines check.py passes
└── results/             published lines, committed by hand
```

| engine | variants (class) | what it is |
|---|---|---|
| `vike_direct` | `core` (event), `vector` (vector) | vike in one process: the product's `run_backtest` and report over the CSV, no service and no socket (`main.rs`, a bench target of this crate) |
| `vike_cli` | `core`, `vector` | `vike-trader backtest run --local`, as a user runs it on their own server |
| `vike_mcp` | `core`, `vector` | `vike-mcp`'s `run_backtest`, as an agent runs it, on a backtest daemon of its own |
| `numpy` | `signals` (vector) | NumPy and pandas, vectorized |
| `vectorbt` | `signals` (vector), `events` (event) | `Portfolio.from_signals`; `Portfolio.from_order_func` with a numba callback per bar |
| `backtesting_py` | `events` (event) | backtesting.py's `next()` loop |

The class decides the table. A `vector` engine computes the whole series at once. An `event` engine steps bar by bar.

## The contract

An engine is a command in `engines/<name>/engine.toml`. The runner hands it these arguments:

```
--csv FILE --variant V --series VENUE:SYMBOL:INTERVAL --from MS --to MS [--parts P] [--repeats N]
[--count-ctl FIFO --count-ack FIFO]
```

The engine then does the following:

1. It reads the bars before any timer.
2. It runs the FIRST pass: the biggest pass it can do, over every bar, timed apart and kept out of the passes' numbers.
   This one pays a JIT, a library build, every first-call setup and the first touch of the bars' memory; the line
   shows it as `first`, so the page shows that one-time cost beside the steady numbers instead of hiding it. A cost
   kept on disk between runs (vike's built strategy library, a numba cache where an engine turns one on) is paid only
   by the very first run on a box, so a later `first` does not hold it.
3. It runs each pass `--repeats` times (default 5), the passes in turn (lean, full, lean, full, ...), each timed. A
   pass's `ms` is the median of its `ms_runs`, every repeat's time in order, and its own clocks are each the median of
   theirs. A pass is a set of parts:
   - `engine`: the run and its equity;
   - `metrics`: the run's report metrics;
   - `block`: the closed-trade statistics;
   - `list`: the closed-trade list (only with `block`).

   Without `--parts` there are two passes: lean (`engine,metrics`) and full (all four). An engine that cannot do a
   pass reports it as `unsupported`. backtesting.py builds everything at once, so it has no lean pass. The CLI and
   the service always build the report, so their passes always hold `metrics`.
4. With the fifos given, it writes `enable` and `disable` around each pass's first repeat, so `perf stat --control`
   counts that one repeat's instructions and nothing else.
5. It prints ONE JSON line:

   ```
   {bars, repeats, first: {parts, ms}, passes: [{parts, ms, ms_runs, ...}], trades, fills, fills_hash, final_equity, versions?}
   ```

   Every pass, the first and every repeat, must trade the same and end at the same equity, or the engine fails.

Where the data is read:

| engine | the data's read | timed |
|---|---|---|
| Python engines | the CSV, before the timer | not timed |
| `vike_direct` | the CSV, before the timer; the run then takes the bars from memory | `load_ms`: the run's own load stage, from memory |
| `vike_cli` | the datahub, inside the call | inside its one wall time: the CLI prints no stages |
| `vike_mcp` | the datahub, inside the call | `load_ms`: the service's own clock |

`vike_direct` runs `run_backtest_logged`, the function the service runs for one backtest, and prints the same stages
the service records: `load_ms` (the first store read to the engine's start), `engine_ms` (the engine), and beside them
`run_ms` (the whole call) and `metrics_ms` (the report's metrics). Its clock is µs; the service's is whole ms.
`vike_mcp` prints the service's `load_ms`, `engine_ms` and `report_ms`.

## Running

The runner needs Linux, a checkout that can build this crate (`vike_direct`), and a quiet box at niceness 0; it warns
at any other. Inside this workspace that means a lane with `LANE_NICE=0 LANE_SLICE=`, never the dev box.

```sh
export VIKE_BENCH_PYTHON=~/venv/bin/python   # a venv with every engines/*/requirements.txt
export VIKE_BENCH_DATA=~/bench/data          # the folder holding the data sets' CSVs
export VIKE_PROJECT=/path/to/installed/vike  # vike_cli and vike_mcp: the project whose bin/ they run
crates/vike-bench/compare/run.sh             # lists the engines and data sets; runs nothing
crates/vike-bench/compare/run.sh --engines vike_direct,numpy --datasets 250k
crates/vike-bench/compare/run.sh --engines vike_direct:core --datasets 250k --count   # + VIKE_BENCH_PERF if perf is elsewhere
"$VIKE_BENCH_PYTHON" -I crates/vike-bench/compare/check.py tmp/bench/compare/results-*.jsonl
"$VIKE_BENCH_PYTHON" -I crates/vike-bench/compare/tables.py tmp/bench/compare/results-*.jsonl
```

A run is one engine process on one data set. The runner pins it on the idlest whole core its own process may use,
and it prints the plan before it starts. More than 5 runs need `--max N`. `--count` puts every pass in its own
process, because perf's count is the sum over a whole process. So a counted run of two passes is two runs.

Each line goes to stdout and to `tmp/bench/compare/`, with these fields added:

- engine, variant, class and data set;
- date, CPU, the pinned CPUs, niceness and load;
- the commit, the wall time, and the peak RSS of the process tree.

## Adding an engine or a data set

- **An engine:** add `engines/<name>/` with `engine.toml`, a run that keeps the contract (a Python one calls
  `common/bench.py`'s `main`) and `requirements.txt`. Its fills must pass `check.py` before any of its numbers is
  shown.
- **A data set:** add one `[[dataset]]` to `datasets.toml`: the series, `from`/`to` (the first and the last bar's
  open, both included), the bar count, the file and its sha256.
