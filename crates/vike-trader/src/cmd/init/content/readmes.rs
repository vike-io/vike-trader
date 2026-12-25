//! The README each `user_data` folder ships, one const per file `vike-trader init` writes.

// ─────────────────────────────────────────────────────────────────────────────────────────────
// profiles/
// ─────────────────────────────────────────────────────────────────────────────────────────────

/// `profiles/README.md`. No profile ships beside it (the owner's ruling of 2026-11-13): a profile is
/// the user's own run recipe.
pub const PROFILES_README: &str = r##"# Run profiles

A profile answers three questions: **which data**, **which costs**, **which strategy**. It is the
whole input to a run, so a result is reproducible by keeping the file that produced it.

**None ships.** A profile is YOUR run recipe: the Studio saves one, or you write one. A run needs
none — flags build it, and `--write-profile FILE` keeps what they built:

```sh
vike-trader backtest run --local --strategy trend/sma_cross.rhai \
    --venue <VENUE> --symbol <SYMBOL> --interval <INTERVAL> \
    --from <FROM> --to <TO> --cash <CASH> --write-profile mine.toml
vike-trader backtest run --local --profile mine.toml
```

The strategy is a FILE: `[strategy] file = "trend/sma_cross.rhai"`, a path under the project's
`strategies/` folder (`../../strategies/` from here).

Add `--addr HOST:PORT` to reach a backtesthub (`vike-backend backtesthub --addr`) that is not on
`127.0.0.1:7880`, and `--json` for machine-readable output.

## ⚠ Two things to get right

1. **The data slice must exist in your store.** A fresh install holds NO market data and none ships:
   load real bars first (`vike-trader data history import`, a venue fetch, or `--source starter`). A slice
   with no data is a run with no trades, which reads like a bad strategy rather than an empty query.
2. **The costs are a guess about your venue, not a fact.** A run charges the strategy's own
   commission and slippage, else none: set `[strategy.params] commission` and `slippage` to your
   venue's. Too low and a dead strategy looks alive.

## Fields worth knowing

- `[data] kind` — `"bar"` or `"tick"`. `interval` applies to bars.
- `[data] from` / `to` — `YYYY-MM-DDTHH` UTC, or a bare epoch-ms integer as a string.
- `[account] cash` — starting equity, and the denominator of every percentage in the report.
- `[strategy] file` — the strategy file, a path under `strategies/`: a `.rhai` file runs in the
  engine's own process, a `.rs` file in a sandboxed one.
- `[strategy.params]` — knobs. Each must be declared in the file's header with its type: a key the
  header does not declare is refused, naming the keys it does.
- `[paramscan]` — each key names a `[strategy.params]` field and lists values to cross-product.
- `[walkforward] n_splits` — how many anchored out-of-sample windows to walk.
"##;

// ─────────────────────────────────────────────────────────────────────────────────────────────
// backtest_results/ and notebooks/
// ─────────────────────────────────────────────────────────────────────────────────────────────

/// `backtest_results/README.md`.
pub const RESULTS_README: &str = r##"# Backtest results

Reports you chose to keep. Nothing writes here on its own — `--json` prints to stdout, and saving
it is your decision:

```sh
vike-trader backtest run --local --strategy trend/sma_cross.rhai \
    --venue <VENUE> --symbol <SYMBOL> --interval <INTERVAL> \
    --from <FROM> --to <TO> --cash <CASH> --json > sma_cross.json
```

No result ships: a result nobody ran would be invented numbers. This folder fills as you save runs.

## The shape

One JSON object per run:

| field | meaning |
|---|---|
| `name` | the run's `name` |
| `final_equity` | equity at the last bar |
| `total_return` | fraction, first to last equity point — `0.0731` is 7.31% |
| `n_trades` | closed round trips |
| `win_rate` | fraction of trades with positive PnL |
| `sharpe` | annualized, from per-bar returns |
| `max_drawdown` | largest peak-to-trough drop, positive fraction |
| `profit_factor` | gross profit / gross loss. `null` when there is no meaningful ratio. |
| `funding_paid` | net perp funding; `0.0` for spot |
| `per_symbol_pnl` | `[symbol, pnl]` pairs, multi-symbol runs only |

⚠ **`sharpe` is annualized with 252 periods for anything that is not daily bars.** On 1-hour or
1-minute data the number is understated by a large factor. Compare runs to each other; do not
compare one to a published Sharpe.
"##;

/// `notebooks/README.md`.
pub const NOTEBOOKS_README: &str = r##"# Notebooks

Analysis over the files in `../backtest_results/`.

`backtest_report.ipynb` reads the newest result saved in `../backtest_results/` and prints a
summary. No result ships, so it says so until you have saved one; point it at another file by
changing one line.

```sh
jupyter lab backtest_report.ipynb
```

The first cells use only the Python standard library, so they run in any interpreter with no
install. The plotting cell needs `matplotlib` and says so; skip it if you do not have it.

## Notebooks are yours

Nothing here is read by the program. This folder is a place to keep your analysis beside the
results it analyses, so a notebook and its input travel together when you copy `user_data/`.
"##;

// ─────────────────────────────────────────────────────────────────────────────────────────────
// logs/
// ─────────────────────────────────────────────────────────────────────────────────────────────

/// `logs/README.md` — the ONE folder that ships no example.
///
/// See this module's doc: a committed sample log would be invented timestamps describing a run that
/// never happened, and `compile.log` is rewritten on the next start regardless. The README is what
/// keeps the folder discoverable.
pub const LOGS_README: &str = r##"# Logs

Logs for work **you** ran. The program's own runtime log lives elsewhere (under `settings/state/`);
this folder is yours to read and delete.

This folder is empty until something runs. That is expected — there is no sample here, because a
committed example log would be invented timestamps describing a run that never happened.

## `compile.log`

**Every strategy load, pass and fail. Look here first when a strategy does not appear.**

Written whenever strategies are loaded, and replaced on each start. A strategy that is missing from
the app, or that mounted but never traded, has its reason recorded here — a parse error with a line
number, an unknown indicator name, or the point at which a script errored ten times in a row and
switched itself off.

It is always written: it is bounded by how many strategies you have, not by how long anything runs.

## Backtest run traces

Opt-in, and off by default — their size grows with runtime, and an unbounded log in this workspace
has previously reached gigabytes in an hour. Turn one on per run when you need it.

⚠ `$VIKE_LOG_DIR` does not redirect this folder. That variable moves the APP log; if your run
history followed it, setting it for a service would silently relocate your backtests.
"##;
