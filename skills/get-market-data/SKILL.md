---
name: get-market-data
description: Get market data into the local history store so a backtest has something to run over. Use when a user says they have no data, asks how to download or fetch bars, asks for BTCUSDT (or any symbol) history, says list_series came back empty, asks what a fresh install can run, or asks for demo or sample data to try the tools on (none ships; say so, and load real data). Covers `vike-trader data history fetch VENUE:SYMBOL:INTERVAL` for REAL public bars (most venues need no credentials and no venue account; `vike-trader data source show VENUE` says what one needs), `vike-trader data history fetch --source starter` for the PUBLISHED dataset where no venue can be reached, `vike-trader data history export` for getting a slice back out through a datahub, `vike-trader data history import` for a vendor archive the user synced onto the datahub's box (Dukascopy's tick files, Binance's aggTrades zips), choosing a window, where the store lives, and reading the result back with list_series before believing the fetch landed.
metadata:
  tools: "list_series"
  source: "ai/trader/backtesting ai/trader/tools/list_series trader/tutorials/rsi-mean-reversion-backtest"
---

# Get market data

A backtest reads a **history store** — a Parquet tree the `vike-datahub` server opens and serves.
The backtest engine, like every other history reader, reads it THROUGH that server rather than
opening the files itself (decision 0084). A fresh install has an empty one, and an empty store is
the single commonest reason a backtest cannot be run at all.

Filling it is a CLI job, not a tool call. There is no MCP tool that fetches data, deliberately:
fetching writes the store and needs the whole DataFusion/Parquet stack, which the light CLI that
serves these tools does not link. What you CAN do from here is read the result back.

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

## Step 1 — find out what is already there

Call `list_series`, with `venue` and `symbol` when the user named them (each a case-insensitive
substring; `{}` lists everything). It returns one row per stored market series the filters kept —
`{kind, venue, symbol, group, interval, first_ts, last_ts, rows}` — and answers the question before
anybody downloads anything twice. Account series (your own fills, orders, equity) are not rows: the answer
counts them under `withheld_account_series`.

- An EMPTY `series` list means the store is empty. That is the case this skill is for.
- `cannot connect to datahub at …` means there is no server to ask, which is a different problem
  (start one, or point `--addr` at it). The store may well be full.

## Step 2 — pick which of the two you want

**Real public bars.** Most venues need nothing from you — no credentials and no venue account,
because this is public market data — and a venue that needs something is marked:
`vike-trader data source show VENUE` says what it needs. OANDA's lane is credentialed: the daemon that
makes the datahub's venue calls, `vike-gatewayhub`, reads one practice-tier token from its own box when
the request arrives, the CLI and the datahub never hold it, and a fetch for OANDA is refused until that
token is stored there. **Dukascopy needs a Dukascopy account, even for history alone; a free demo account
is enough.** Its tick files are public, but vike reads each instrument's price scale from the instrument list
the account's own login states, and no list is built into the program. Until a Dukascopy account has logged
in, every Dukascopy fetch and import is refused with one line that starts `no Dukascopy instrument list yet`.
The steps, as that line gives them: open a free Dukascopy demo account, add it with
`vike-trader account add --venue dukascopy --tier demo --no-label`, file its login with
`vike-trader secrets set --id <ID> LOGIN` and `PASSWORD` (each value on stdin, never on the command line),
and start it; the list arrives at its first login. (`vike-trader data source show dukascopy` calls the hour-file
feed keyless, and the FEED is; vike's lane over it is not.) ⚠ It does need a **reachable datahub, with
`vike-gatewayhub` running beside it**: this verb asks a server to fetch the window into the store, and that server asks the gateway to
call the exchange, rather than calling it itself. Default `127.0.0.1:7878`, else `--addr HOST:PORT`.
With no server, use `vike-trader data history fetch --source starter` (below), which needs nothing but HTTPS.

```sh
vike-trader data history fetch binance:BTCUSDT:1h --days 180
vike-trader data history fetch okx:BTC-USDT:1h --from 2024-01-01 --to 2024-06-01 --addr 203.0.113.7:7878
```

The spec is `VENUE:SYMBOL:INTERVAL`, three non-empty parts. A window is REQUIRED and there is no
default — "fetch everything" is not a thing any venue serves, and a silent default would decide
how much of somebody's rate limit to spend. Use `--days N` counting back from now, OR `--from` and
`--to` together (epoch milliseconds, or a UTC date `YYYY-MM-DD`, which means that day's midnight
UTC — an hour label such as `2024-01-01T00` is refused), never a mixture.

A fetch is synchronous: one request, and the command prints its answer when the datahub has
written the window. A window LONGER than a year at a venue whose datahub lane stores whole UTC days
(the lane `vike-trader data source show VENUE` calls `CredentialedKlines` — OANDA's) is sent as one
request per calendar year instead, with a line on stderr as each year finishes. If one year fails
the run stops there, the years before it stay stored, and running the same command again resumes
— days already stored are skipped. Every other venue's window is one request, however long.

A fetch error that names `gatewayhub <address>` — then `cannot connect`, or
`no … hub key is configured for this link` — means the datahub answered and the daemon that calls
the venue for it did not: it is not running on the datahub's box, or that box holds no key pair for
it. The store still reads; a
venue fetch waits for the operator to start `vike-gatewayhub`, or to mint its keys on that box with
`vike-trader gatewayhub setup`. Retrying the fetch fixes neither.

**Stopping a fetch.** Interrupting the command (Ctrl-C, a closed tunnel) stops the datahub's side
too, at its next chunk boundary: the chunk in flight finishes and is stored, nothing after it is
fetched. A fetch nobody can interrupt — left running in another session or on another machine —
is stopped from any shell that reaches the datahub:

```sh
vike-trader data history running
vike-trader data history cancel oanda:EUR_USD:5s
```

`running` lists every fetch the datahub is serving, each with the spec it was asked for; `cancel`
takes that spec and stops every running fetch on it at its next chunk boundary. It removes nothing
and asks no confirmation: the chunks already stored stay, and running the same fetch again resumes.
It does not wait — the stopped fetch's own command exits with an error naming the cancel. A
ONE-BATCH lane (a keyless kline venue, a funding series) has no boundary to stop at: the cancel
names it and it runs to its end. Against a datahub older than these two verbs both are refused by
name with nothing sent, and such a datahub keeps fetching after the command is interrupted:
restarting it is the only stop there.

**There is no demo or synthetic data.** Vike ships none and generates none: a fresh store holds
NOTHING until real bars are loaded, and no shipped profile names a slice. If a user asks for a
"demo tape" or sample data, say exactly that, and load real data with one of the routes here.
(`vike-trader data history fetch --source demo` is refused by name and says the same.)

**The PUBLISHED starter dataset** — real bars over plain HTTPS, for a box no venue can be reached
from (a geoblock, a locked-down network):

```sh
vike-trader data history fetch --source starter
```

It takes no spec and no window: the dataset is a fixed published span, and each file is verified
against the release's `SHA256SUMS` before it is loaded. Safe to re-run.

**A vendor ARCHIVE** — this page covers two of the formats a datahub registers, Dukascopy's daily tick
files and Binance's daily aggTrades zips (below); asked for a format it does not register, a datahub
names the ones it does. The DATAHUB downloads Dukascopy's itself, from the vendor's Requester-Pays S3 bucket, with
the user's OWN AWS key stored on the datahub's box and billed to that key's account. Store the key
once, on that box, each value on stdin and never on the command line:
`vike-trader secrets set DUKASCOPY_ARCHIVE_AWS_ACCESS_KEY_ID` and
`vike-trader secrets set DUKASCOPY_ARCHIVE_AWS_SECRET_ACCESS_KEY` (its IAM user needs `s3:ListBucket`
and `s3:GetObject` on the bucket). The import needs the Dukascopy account above too:
the datahub reads each dataset's price scale from the instrument list it keeps from that account's login, and
refuses every dataset with the same `no Dukascopy instrument list yet` line until it has one. The files land in,
and are read from, the DATAHUB's
`<project>/market_data/imports/dukascopy-bi5/SYMBOL/` folder:

```sh
vike-trader data history import dukascopy-bi5 EURUSD --from 2024-01-01 --to 2024-01-31 --fetch --dry-run
vike-trader data history import dukascopy-bi5 EURUSD --from 2024-01-01 --to 2024-01-31 --fetch --yes
vike-trader data history import dukascopy-bi5 EURUSD --dry-run
vike-trader data history import dukascopy-bi5 EURUSD --dry-run --verify
```

`--fetch` needs `--from` and `--to`, and its plan comes first: what the bucket holds in the window,
what the folder already has, and what the download would fetch, with its ESTIMATED AWS cost. Beside
`--dry-run` nothing is downloaded. Show the user that plan and its cost before anything is
downloaded: the download asks for `fetch N files` to be typed (`--yes` replaces that), fetches one
calendar month per request, and then the import runs. A file already in the folder is never fetched
again, so the same command resumes. Without `--fetch` the import reads what the folder holds.

Run `--dry-run` FIRST and show the user the plan: it names the folder on the datahub's box, which
days are already held, which are refused and why, and how many it would import. `--verify` also
decodes every importable file and writes nothing. The import itself asks for `import N days` to be
typed at a terminal; `--yes` replaces that, so pass it only once the user has seen the plan and
agreed. `--from`/`--to` are inclusive UTC days (default the whole dataset), and the bars derived
per imported day default to `1m` (`--bars`). It sends one request per calendar month, and running
the same command again resumes. If the folder is missing, the plan names the folder's path on the
datahub's box and the two ways to fill it. A datahub up to v0.1.41 has no import lane and refuses
the verb by name; one without the archive download refuses `--fetch` by name.

**Binance's public aggTrades archive** is the second format, `binance-aggtrades`: the DAILY zips
under `data/futures/um/daily/aggTrades/SYMBOL/` on data.binance.vision, public, so no account and
no key. They go flat into `<project>/market_data/imports/binance-aggtrades/SOLUSDT.P/` on the
datahub's box; the dataset is the store's name of the perpetual (`SOLUSDT.P`; a bare `SOLUSDT`
is the spot pair and is refused), and the trades land as venue `binance`, symbol `SOLUSDT.P`. A
monthly zip is never read. The same flow, the same flags:

```sh
vike-trader data history import binance-aggtrades SOLUSDT.P --dry-run --verify
vike-trader data history import binance-aggtrades SOLUSDT.P --from 2026-10-01 --to 2026-10-31 --yes
```

What differs, and what to tell the user before they run it:

- **No bars unless `--bars` names a step, and never among the candles.** They land in the
  `source=aggtrades` lane: an aggregated trade carries its first fill's time, so these bars differ
  from Binance's klines, and a chart or a backtest keeps reading the klines `data history fetch`
  stores. `data history get` and `data history export` reach the lane with `--lane aggtrades`.
- **A day the live recorder already wrote is `overlapped`**: never imported and never completed,
  however little the recorder caught. Import a symbol's history BEFORE recording it.
- **`--verify` lists ids that do not run on under `reported`.** Those days are verified, and an
  import stores them as published; the verify still exits 0.
- A datahub that predates this format answers that it registers no archive format by that name,
  and names the ones it does.

**Getting a slice back OUT** as a standalone Parquet file:

```sh
vike-trader data history export binance:BTCUSDT:1h --out btc-1h.parquet
vike-trader data history export binance:BTCUSDT:1h --out btc-1h.parquet --from 2024-01-01T00
```

⚠ An export is a READ, and every history read goes through a **datahub** — decision 0084. The bars
come from the datahub this box is configured for (the `config.datahub_addr` row in the settings;
loopback by default) and only the Parquet encoding happens locally, so
`--store` is REFUSED on `export` by name. For files that are only on this machine, start a
datahub on them first and export from that: `vike-backend datahub --store DIR` — it
binds loopback only and, like every datahub, admits only the device keys on its project's access
list (`vike-trader backend mint-missing` registers this box's own).

⚠ `--from` and `--to` are INDEPENDENT here and neither is required — an export bounds a slice that
is already in the store, so all four combinations are meaningful — where `fetch` requires a window
and `--from` needs a matching `--to`. `--days` is refused on `export` by name: it counts back from
NOW, which says nothing about what a store holds.

⚠ The bounds are SPELT differently too. This export (no `--addr`) hands them to the engine, which
reads epoch milliseconds, a bare date (that day's midnight UTC) or a UTC hour `YYYY-MM-DDTHH`
(`2024-01-01T00`, as above), where `fetch` takes a bare date and refuses an hour.

The local WRITER (`fetch --source starter`) writes into the store root, which
`--store DIR` names outright when the user wants a particular one; a venue `fetch` asks the datahub,
which writes into the store IT serves. `export` reads, so it takes no `--store` at all — and neither
do the read verbs (`ls`, `get`, `coverage`, …), which refuse it with the same sentence.

## Step 3 — read the result back

Call `list_series` again. A fetch that worked shows up as a row with a `first_ts`/`last_ts` span
covering the window that was asked for. Two things to check rather than assume:

- The row's `interval` is the one that was fetched (present for bar series, `null` for tick
  series). A profile naming a different interval will not resolve.
- The span actually covers the range a profile will ask for. A venue serving less history than the
  window requested is normal and silent; pick the profile's `from`/`to` INSIDE the reported span
  instead of guessing.

A blank `symbol` in a row means a GROUPED series (many symbols in one part file), not "no symbol".

## What is validated where

The command line's SHAPE is checked locally — the three-part spec, and exactly one of the two
window forms — so a typo is a usage error rather than a diagnostic from a process the user never
named. The VENUE and the INTERVAL are not: which venues a build can reach is a property of the
engine that does the work, and its own error names what it can do. So an unknown venue is a clean
failure from the fetch, not a refusal at the door.

## ⚠ The engine has to exist, and on Windows it may not

The `data history` verbs that write a store on this machine (`fetch --source starter`, a local
`rm`, `repair`) and `export`'s Parquet route drive a standalone `backtesthub` engine rather than doing
the work in process. On Linux a release attaches that engine beside `vike-trader`, so it is simply
there. On
**Windows there is no published engine binary**, and `data` and `backtest run --local`
are unavailable until the user supplies one — `--engine PATH` names it outright. The failure
message says this in those words; if a user reports it, the answer is the engine, not the command
line.

## Reporting back

Say which route you had them run. Then name the series `list_series` now reports — venue, symbol, interval
and the covered span — because that is what a profile's `[data]` table has to match, and it is the
next thing they will need.
