---
name: run-a-backtest-locally
description: Run a backtest or a parameter search on THIS machine with `vike-trader backtest run --local` — the engine runs here, with no backtest server, and reads its history from a datahub, which for files on this box is one started on them. Use when a user asks to backtest without a backtest server, asks to run a profile on their laptop or over a local history store, asks what `--local` does, or asks what a `vike-trader` exit code means. Covers the local versus remote choice, the profile and script flags, where the standalone engine is looked for, why it is a Linux and container asset, and the exit ladder a wrapper script should branch on.
metadata:
  tools: ""
  source: "ai/trader/backtesting trader/tutorials/rsi-mean-reversion-backtest"
---

# Run a backtest locally

`vike-trader backtest run` has two modes, and the whole skill is choosing between them honestly.

| mode | what it needs | when |
| --- | --- | --- |
| REMOTE (the default) | a reachable backtest daemon at `--addr`, holding the data | somebody else runs the store; you have a thin client |
| `--local` | the standalone engine on THIS box, plus a datahub it can reach — for files here, one started on them | no backtest server, or the data is here |

⚠ **`--local` moves the ENGINE, not the history.** Every history read goes through a datahub since
2026-09-25 (decision 0084), so a local run over files on this box needs one serving them first:

```sh
vike-backend datahub --store DIR   # binds loopback only
```

The engine dials loopback by default. Like every datahub, that one admits only the device keys on its
project's access list, and the engine signs with this box's: `vike-trader backend mint-missing` registers it. `--store DIR` used to name
the directory instead and is now REFUSED by name, with that command in the refusal. There is no
longer a way to compute over history with no datahub process at all.

The MCP tools this repository serves are the REMOTE half only. If a user wants a run with no
backtest server, that is a command line, not a tool call — hand them the command.

| verb | what it does |
| --- | --- |
| `vike-trader backtest` | compute a strategy over history and judge what came back: `backtest run` runs one on a remote backtesthub — `vike-backend backtesthub --addr`, config.backtest_addr — or --local, and the PROFILE says what — a [paramscan] grid searches the parameter space, a [walkforward] table walks it forward, and declaring both ships the profile whole to the walk-forward runner. Then `backtest ls\|show` over the backtesthub's saved runs (`show --json` is a run's document for a script), `tag` to name a run, `diff` to see what moved between two, `gate` to turn that into a CI exit code, and `params` and `strategies` for what can be tuned and what can be run. Before a strategy exists: `templates` ships starters, `script-api` prints everything a Rhai script may call, and `script-check` compiles one and answers in the exit code. `prune --dry-run` lists the saved runs config.saved_runs_per_strategy would remove, and `cancel `<job-id>`` stops a run still running (Ctrl-C during `backtest run` sends it) |
| `vike-trader data` | market data, every verb under a REQUIRED group: `data history` is a past window in the hist store — fetch, import or load the published real bars into it (no demo or synthetic tape ships), read and export what it holds, report coverage and gaps (over --addr); `realtime` is now (watch, status, record), `catalog` what is addressable, `source` where rows may come from, and `instruments` and `splits` the operator's own rows |
| `vike-trader config` | this box's settings: provenance (`show`), a validating pre-flight (`check`) and journalled one-key changes (`set`, `unset`), plus the stored rows a deploy builds and an operator edits — the profiles this box runs from, a symbol rename, the instruments the operator added, the venue address rows (`url`) and the IBKR cash-settled futures roots; `config --help` lists every verb |
| `vike-trader trade` | observe + control a running vike-tradehub: the NODE-WIDE words take no group — `trade status\|health\|links` read the node and `trade halt\|resume` set its trading mode — and the rest live under a REQUIRED group: one account, its orders, positions and strategies, its venue's own reads, and the reconcile divergences held for an operator (`trade --help` lists them; `watch` is named and refused as designed-not-built); a bare `trade` opens the interactive REPL (for a human) |
| `vike-trader report` | the results of a run on this machine (`report run:@last`) or of a live account read from the datahub (`report account:binance/MAIN`), two side by side with `--compare`; read-only — the live-journal `--node` and a bare run selector are retired and refused, naming the spelling that replaced each |
| `vike-trader research` | investigate a signal and FIT a model — the plane BEFORE a strategy exists: `research study` asks the backtesthub (`vike-backend backtesthub --addr`, config.backtest_addr) to run a study FILE over the hist store it holds; a peer that does not advertise `study` (the data server, an older backtesthub) is refused by name and pointed at `vike-backend study` |
| `vike-trader strategy` | what a strategy FILE does across the numbered SDKs it can be built against: `strategy sdk-diff` runs one backtest with the file built against SDK N and against SDK M on the backtesthub and compares every metric, the trades and every recorded field (exit 0 identical, 6 they differ, 7 neither traded so nothing was compared, 1 a run or a build failed); `--all` reports a folder, a line a file. `strategy migrate` first rewrites a Rust file's JSON `save_state`/`load_state` onto `StrategyState` (ABI 15), pinned or not, and a bar's or a tick's `String` symbol onto `vike_marketdata::Symbol` unless its pinned SDK already lends `Symbol` rows (a hook or read of another shape gets a hint and is left as it is), then moves a file pinned to `sdk = N` to a newer SDK one SDK at a time, each step built before it is kept, or applies the renamed names to a Rhai script; the original is kept as a numbered backup, and `--dry-run` writes nothing |
| `vike-trader secrets` | inspect the credential store THIS box reads — the settings database `<project>`/settings/rows/settings.db with each venue key's value in `<project>`/settings/db/keys.db, which `secrets path` reports — set ONE key in it, remove one, and create it EMPTY (ls \| path \| set \| rm \| init \| split \| copy-hub-keys \| ibc-start \| ibkr-cp-login) |
| `vike-trader account` | the ACCOUNT TABLE of the settings database: list it (`account ls`), add a row with the venue and the tier it trades at, rename, re-tier, cap, deactivate, activate or remove one (`account rm`), copy one row's credentials onto another, write the venue's own account id (`set-book`) and fold what live venues confirmed (`confirm`) |
| `vike-trader connect` | attach this box to its server in one command, from the line the server printed (`connect user@host:/folder`): register this box's own device key there over ssh, raise the tunnel, record the dial rows and verify with a signed round trip; a bare ssh host uses the key this box already holds, and `--invitation` reads a guest's paste from stdin |
| `vike-trader backend` | this box and its hubs, and a client's link to a vike-tradehub: on the server's box `mint-missing` mints every hub key the project lacks and `probe-copy` copies the settings database with every key replaced, for a deploy's pre-flight; on the client's box `connect` attaches this box to a tradehub, `status` says what it reaches and `disconnect` closes the tunnel; `ping` asks any datahub or backtesthub address what it serves |
| `vike-trader gatewayhub` | MINT the hub keys a vike-gatewayhub server authenticates with (setup): the observe and control pair and the trade key, on that server's box |
| `vike-trader access` | who may reach the hubs, on the server's box: every device signs with its own key and this box keeps the public halves (add \| ls \| role \| revoke \| invite \| swap) |
| `vike-trader support` | collect this box's evidence into ONE zip for support (`support bundle`), masked except the server's raw journal: every program's log lines of the last hours, the settings, the node's health as seen from here, the run profile and, on the server, the journal; it prints the file list first and sends nothing — the user sends the file in Discord |
| `vike-trader journal` | read the command journal as one readable line per record (`journal show <dir\|segment>`, with --from, --kind and --limit): every format this build reads, decoded by its own reader; `show` takes no lock and changes no file, so it is safe beside a running node |
| `vike-trader init` | create `<project>`/user_data — starter strategies, presets, notebooks; no run profile and no data ship — and print how to load real bars and run a strategy file |
| `vike-trader indicators` | print the indicators a Rhai strategy can call, with their parameters |
| `vike-trader surface` | write this binary's own command surface as JSON, for the documentation the docs site generates rather than hand-writes. Reads nothing and dials nothing: the table is compiled in, so the answer is a property of THIS build |
| `vike-trader completions` | print the script that makes bash, elvish, fish, powershell or zsh tab-complete this binary's verbs, sub-verbs and flags, rendered from the same compiled-in tree; turn it on once, e.g. `vike-trader completions powershell >> $PROFILE` |

## The local commands

```sh
vike-trader backtest run --local --strategy trend/sma_cross.rhai --venue VENUE --symbol SYMBOL --interval 1h --from FROM --to TO --cash CASH   # no profile; the window is required, --cash defaults to 10000
vike-trader backtest run --local --profile run.toml   # the user's own profile; none ships
vike-trader backtest run --local --profile run.toml --explain-data   # what it WILL read, then stop
vike-trader backtest run --local --profile run.toml --strategy trend/sma_cross.rhai   # the file it runs
vike-trader backtest run --local --profile sweep.toml --rank-by sharpe   # a [paramscan] table SEARCHES
vike-trader backtest run --local --profile sweep.toml --optimizer tpe --trials 128
vike-trader backtest run --profile sweep.toml --optimizer tpe --trials 128 --addr 127.0.0.1:7880
```

⚠ **There is no `sweep` verb.** A profile carrying a non-empty `[paramscan]` table IS a parameter
search — the same predicate the engine and the server both branch on — and `--optimizer` names the
method. `vike-trader sweep` fails naming this command. (The section was `[sweep]` before; that
spelling is now REFUSED at load, "unknown field `sweep`": rename the table `[paramscan]`.)

Flags `backtest run` takes in both modes, meaning the same thing in each:

- `--profile <run.toml>` — a BASE profile file the other flags override. Optional: with none, the
  flags build the profile, and a line that builds nothing is refused as `nothing to run`.
- `--strategy <file>` — the strategy FILE the run executes, its path under the project's
  `strategies/` folder (`[strategy] file`): a `.rhai` file runs in the engine's process, a `.rs`
  file in a sandboxed one. `--script` is retired on `run` and refused with this fix.
- `--preset <p.toml>` — a preset whose keys are merged into `[strategy.params]`.
- `--json` — machine-readable output.

A parameter search takes five more flags. The two SELECTORS (`--rank-by`, `--optimizer`) are
spelling-checked locally, so a typo is a usage error rather than a wasted round trip; the three
KNOBS are forwarded as typed and judged where the run happens, which is what keeps ONE refusal
sentence for both modes:

- `--rank-by sharpe|return|max_dd|equity|multi`, or any metric id of the catalog — how to ORDER the rows. It is IGNORED, not an
  error, on a profile with no `[paramscan]` table: it says how to order results, not what work to do.
- `--optimizer grid|euler|tpe|genetic` — the search METHOD (default `grid`, the exhaustive
  product). ⚠ `genetic` REQUIRES `--seed`: a genetic search reports one sample of a distribution,
  and a seed nobody typed is a constant the result silently depends on.
- `--euler-depth N` / `--trials N` / `--seed S` — the per-method knobs, each refused under a method
  that does not own it.

⚠ The method and its knobs work in BOTH modes. `Request::RunParamscanProfile` carries a `search`
selector, and one module resolves it on whichever side runs — so a knob handed to a method that
does not own it (`--trials` under `--optimizer euler`) is refused with the same sentence either
way. Against a backtest daemon OLDER than that capability the command is refused by name before
anything is sent, rather than quietly running the grid.

Flags that exist for `--local` only, because they name things a server would own:

- ~~`--store DIR`~~ — REFUSED in both modes since 2026-09-25: history comes from a datahub, and
  the refusal names the local one above.
- `--engine PATH` — name the standalone engine outright instead of searching for it.

`vike-trader backtest params --script s.rhai` is its own SUB-VERB: it reads the script here and the
backtesthub compiles it — the one this box dials, `--addr` or config.backtest_addr — so it needs no
store, and there is no local/remote choice to make. It prints a script's tunable
`param(name, default)` knobs and exits. (It was the `--list-params` flag on `backtest` until the
sub-verbs landed; the old spelling answers with this one.)

## Plan the data before you spend the compute

A local run reads through the datahub it dials, so "is the data actually there" is answerable before
anything computes. `--explain-data` resolves the whole slice, prints it, and stops:

```sh
vike-trader backtest run --local --profile run.toml --explain-data
```

What comes back is a PLAN, not a report — the datahub it asked, the resolved window, one line per series the run will open with its row count and recorded span, and a `MISSING`
line under any series that falls short of the window. Where the short series is a per-symbol bar
series, the plan prints the `vike-trader data history fetch` line that would fill it, so the next command is
one you copy rather than compose (`crates/vike-backtest/src/run/data_plan/verdict.rs`'s `fetch_hint`). It exits
`0` — a plan that found holes ANSWERED the question — and mints no run directory. With `--json`,
the same document comes back as JSON.

⚠ It proves what the STORE holds and nothing else: the strategy is not compiled and the engine
params are not built, so a profile that plans cleanly can still fail on either.

Four more flags turn that finding into the run's own verdict, so a wrapper never has to parse a
plan:

- `--require-coverage` — refuse a run whose window the store does not cover, naming the missing
  spans per series. The failure it ends: a window with a complete trade tape and no book runs to
  completion and REPORTS FILLS.
- `--max-gap 1d` and `--on-gap warn` — the tolerance and the disposition. Both are read only once
  `--require-coverage` has armed the gate, and neither arms it. Unset, the tolerance is zero and
  the disposition is `refuse`.
- `--universe strict` — what to do about a member whose tape does not span the window: `declared`
  takes the list verbatim, `covered` names the short members and runs anyway, `strict` refuses.
  None of the three DROPS a member.
- `--decide simultaneous` — WHEN a multi-symbol step is decided. It makes the answer a property of
  the instrument SET rather than of the order `data.symbols` happens to list them in. Bar mode
  only, and refused beside an armed `[risk]` table or `risk.leverage_max`.

So the sequence a local run is actually worth, once a plan has named a hole:

```sh
vike-trader backtest run --local --profile run.toml --explain-data
vike-trader data history fetch binance:BTCUSDT:1h --from 2026-01-01 --to 2026-02-01   # asks a datahub; --addr
vike-trader backtest run --local --profile run.toml --require-coverage
vike-trader backtest show @last --metrics
```

⚠ **None of those six reaches the engine as a flag — that is what keeps `--local` a rehearsal.**
Each one writes a profile key — `data.explain`, `data.require_coverage`, `data.max_gap`,
`data.on_gap`, `data.universe`, `run.decide` — while `crates/vike-trader/src/cmd/backtest/execute.rs`'s
`execute_local` hands the child the very request a remote server would have been sent, profile
text and search selection inside it, on its stdin. The child answers it with the backtesthub's own
request handler and saves the run with the daemon's own writer, so a local run and a served run of
one profile are one answer and one saved run: only the pipe differs. It also means the side that
RUNS owns the refusals — a `--max-gap` whose span grammar does not parse is refused by
`crates/vike-backtest/src/run/profile/data_cfg.rs`'s `ProfileData`, in the same sentence on either
route. ONE thing is local alone: a profile may open the files it names (`data.file`,
`[exchange.resolution] path`), a relative one beside the profile file, because the engine runs on
your machine; a server refuses such a profile. A walk-forward and a permutation test run locally
too.

## ⚠ Where the engine comes from, and the Windows asymmetry

`--local` does not do the work in process: it SPAWNS the `backtesthub` engine, hands it the
request, reads its answer back and prints it as it prints a served one; the engine's stderr is
inherited. That is not a shortcut — the engine carries the whole harness and the store tool beside it
(`vike-backend datahub store`) links DataFusion, and this CLI's whole identity is being DataFusion-free and small enough to be the thing an agent installs.

It is looked for in this order:

1. `--engine PATH`, if given.
2. `<project>/bin/backtesthub` — the runtime home project tools are installed into.
3. A standalone `backtesthub` beside the `vike-trader` executable.
4. The `vike-backend` multicall, in those same two places, run as `vike-backend backtesthub …` —
   the rung that answers on an ordinary Linux install, because a release attaches `vike-trader` and
   `vike-backend` and no standalone engine.
5. `backtesthub` on `PATH`, by bare name — the developer case.

**On Windows, rungs 2 to 5 find nothing that came from a release**, because neither
`backtesthub.exe` nor `vike-backend.exe` is published. So `--local` and the whole `data` verb are
unavailable on Windows until the user supplies an engine themselves. A miss on every rung is a
clean failure naming what is missing and how to get it, per platform — read that message rather
than re-deriving it (`crates/vike-trader/src/cmd/engine.rs`'s `locate`).

⚠ **Two search flags belong to that engine binary and cannot be typed on `vike-trader backtest run`
at all** — `--min-trades N`, the significance FLOOR below which a trial is UNRANKABLE rather than
merely penalised, and `--progress auto|none|json`, the stream a search writes to stderr. On the
client both are unknown arguments, so they exit `2`. Reach them by driving the engine directly; it
takes the profile as its first positional argument (a standalone `backtesthub` takes the same line):

```sh
vike-backend backtesthub sweep.toml --optimizer tpe --trials 128 --seed 7 --min-trades 30 --progress json
```

`crates/vike-model/src/run_request/flag_vocab.rs`'s `BACKTEST_FLAGS` is where that split is recorded,
one reason per row. `--min-trades` is engine-only because the WIRE cannot carry it: a client that
accepted it would have to forward it on `--local` and DROP it on `--addr`, which is the silent
downgrade the capability handshake exists to refuse. `--progress` is engine-only by NATURE and will
not change — `crates/vike-backtest/src/search/optimize/progress.rs`'s `SearchProgressStderr` writes to the
process's own stderr, and over a socket that stream is the daemon's terminal rather than yours.

## Reading the exit code

A wrapper script, a CI step or an agent loop branches on the process exit code, so it is a public
interface and each rung licenses a different response — FIX a `2`, WAIT on a `3`, treat a `1` as
the ordinary "it ran and failed".

| code | meaning |
| :---: | --- |
| `0` | The command did what was asked. |
| `1` | The command ran and failed — the pre-existing catch-all, and still where every failure that has not been deliberately classified lands (see `From<String> for CliError`). |
| `2` | The command line was wrong: an unknown verb, an unknown flag, a missing required flag, a bad value. |
| `3` | A service could not be reached: no datahub, no node, a refused or timed-out connection. |
| `4` | Refused LOCALLY — by a ceiling, a client-side guardrail, a book selector naming an account a READ has no row field to check against (`crates/vike-trader/src/cmd/trade/selector.rs`'s `refuse_an_unaddressable_book`, its first live producer), or a capability the connected node does not advertise — which is how a risk-reducing verb naming a book (a mass-cancel, flatten or close-all) is refused today — before anything was sent in every case. |
| `5` | The venue or the node accepted the request and REJECTED it: the far side spoke, and it said no. |
| `6` | A DECLARED THRESHOLD WAS BREACHED — the product of this crate's JUDGING verbs, one per plane (`vike-trader backtest gate`, `vike-trader data history gate` and `vike-trader strategy sdk-diff`, whose threshold is "the two SDKs' results are identical"), and the one rung on this ladder that is a RESULT rather than a failure. |
| `7` | NOTHING WAS EVALUATED — an empty slice, no coverage, zero trials, a run directory with no report in it, or a set of criteria that named no key the document carries. |
| `8` | The OUTCOME IS UNKNOWN — a write was sent and no verdict came back, so it may or may not have happened: read the book before resending it. |

⚠ **The spawned engine has its OWN ladder and the numbers do not mean the same things.**
Its `2` covers a bad command line AND failures no command line caused (a datahub or store it
cannot open) — so `vike-trader` deliberately does not re-publish that `2`: every nonzero
engine exit is its own `1` (`crates/vike-trader/src/cmd/engine.rs`'s `fold_status`). Do not read a
local run's exit code as if you had run the engine directly.

## Procedure

1. **Check there is data, and a datahub serving it.** A local run needs a store with the profile's
   series in it AND a datahub in front of that store — `vike-backend datahub --store DIR`
   for files on this box; without one there is nothing for the engine to read. If the user has no
   data, that is the `get-market-data` skill first — `vike-trader data history import`,
   `vike-trader data history fetch`, or `--source starter`; no demo data ships. Ask with `--explain-data` before you run: an empty store and a
   strategy that found no trades produce the same disappointing report.
2. **Check the profile names what the store holds** — venue, symbol, kind, interval, and a
   `from`/`to` inside the covered span. A mismatch is a server-side parse or validate failure with
   the reason in the message. `--require-coverage` turns that check into the run's own refusal,
   which is what a wrapper script arms rather than re-deriving from a plan.
3. **Run it**, with `--local`.
4. **Read the report the same way as any other** — a `STRATEGY FAILED` line (the report's
   `strategy_failures`) first on every run, because the result is then not trustworthy; `zero_trade`
   first on a disappointing run, then
   drawdown and equity beside the Sharpe, never one number as the verdict. That is the
   `read-a-backtest-report` skill, and nothing about it changes because the run was local.
5. **Do not stop at one sample.** One symbol over one range is one sample whether the engine ran
   here or on a server; the next step is a walk-forward, not a conclusion.

## When NOT to use this

- The user already has a server. Remote is the default for a reason — the data is where the
  server is, and shipping a profile is cheaper than shipping a tape.
- The user is on Windows and has no engine. Say so plainly instead of suggesting a flag that
  cannot work there.
- The question is about interpreting a report rather than producing one. That is a different
  skill, and it needs no run at all.
