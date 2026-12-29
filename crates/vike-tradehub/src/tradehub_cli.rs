//! `vike-tradehub` — the live trading daemon's command line, as a LIBRARY function.
//!
//! ⚠ This was `src/bin/main.rs`'s body until the multicall merge. `main` became [`run`], taking
//! the environment, the working directory and argv as parameters.
//!
//! ⚠ **THE ORDER OF THE FIRST STATEMENTS IS THE PROPERTY, NOT A STYLE.**
//! `crates/vike-ops/tests/container_deploy/graceful_stop_pin.rs`'s
//! `the_tradehub_handler_is_installed_before_anything_can_place_an_order` checks BY POSITION IN
//! THIS FILE that `install_handlers` precedes every mount call. Between a mount returning and the
//! handler installing, the maker is already folding ticks and may already hold RESTING ORDERS at
//! the venue while SIGTERM still carries the OS default disposition — the process would die where
//! it stands, no teardown, no cancel sweep, book abandoned. Do not reorder the opening of [`run`].
//!
//! ⚠ The environment reaches the credential store's opening (the settings directory,
//! `VIKE_NO_LIVE_KEYS`) through [`PROCESS_ENV`], seeded ONCE by [`resolve_settings`] from the
//! caller's map rather than swept again here. That is what keeps those reads seeing the SAME map the
//! boot consumed. No settings key is among them (each is a row, decision 0111) and no credential or
//! hub key (each is in the store, decision 0095).
//!
//! Everything below is the binary's own documentation, unchanged.
//! Runs a strategy on a server with NO GUI, controlled by the ACTIVE daemon-profile row of the
//! settings database (its body is TOML, lowered through `ProfileDaemon::from_toml_str`) +
//! newline-JSON stdio, and survives an SSH disconnect (it is a systemd service, detached from the login session — steal R7:
//! closing the laptop lid never affects the daemon).
//!
//! ## WHICH strategy — a strategy FILE, none compiled in
//! The profile's `[strategy] file = "…"` + `[strategy.params]` table names a strategy file under the
//! project's `strategies/` folder (the same key `vike-backtest`'s harness takes), and the daemon
//! mounts it through [`vike_tradehub_core::build_paper_strategy_core_with`] /
//! [`vike_tradehub_core::build_live_strategy_core`]: a `.rhai` file in this process, a `.rs` file in a
//! sandboxed process of its own ([`crate::config::ProfileDaemon::resolve_mount`]). So the profile that
//! was backtested is the profile that trades.
//!
//! A mount without a file is refused at LOAD, naming the folder: there is no default strategy. The
//! file's own header says where it may run (`runs_on`), and a file that may not run here — a backtest
//! only, or paper only while the live gate is on — is refused at resolve, before any core spawns.
//!
//! ## Two variants — PAPER (default) and the opt-in LIVE assemble_runtime core
//! By default the daemon proves the LIFECYCLE + stdio control over the PAPER exchange, CI-testable,
//! with zero GUI code: it mounts the resolved strategy on the PRODUCTION live core
//! ([`vike_core::spawn_core`]) with the paper exchange as the `ExecutionClient`, for its `paper`
//! accounts — so there is ZERO real-money / credential / geo risk and NO live feed (a maker only
//! quotes once a feed drives it).
//!
//! The `flags.tradehub_live` FLAG instead mounts the SAME strategy on the REAL wired-market [`vike_tradehub_core::assemble_runtime`] core,
//! its orders over the gatewayhub (which owns every venue connection and holds the keys, decision 0164)
//! and its prices over the datahub's strategy lane. OFF (the default) is a STOP, never a paper switch
//! (decision 0156): every `demo`/`live` account is NOT RUNNING with the switch as its reason, and a
//! mount on one starts halted on that account's placeholder (decision 0305's ruling 3). The path is defended by
//! FIVE gates: (1) the `tradehub_live` master gate; (2) per-account credentials, which the gatewayhub
//! reads and answers for (an account that does not arm is NOT RUNNING with its `ArmingBlock`, never a
//! paper stand-in); (3) each venue's own network gate —
//! for binance/bybit/okx/hyperliquid the ACCOUNT's own tier IS the network (decisions 0095 and
//! 0119: `live` means mainnet, `demo` the demo/testnet); (4) the daemon's own venue ALLOW-LIST
//! ([`live_runtime`] hard-errors on any unwired venue — never a silent paper fallback); (5) the
//! venue+symbol validation against the symbol each venue's default account's row states (`vike_config::account_arming::account_symbol`)
//! ([`crate::config::ProfileDaemon::validate_for_live`]). The live-wired venue set is
//! `crate::feeds::FEED_ARMS` — the one list `venue_feed_plan` dispatches on, so it is not restated here (a previous sentence here
//! named the set and was two venues stale within a month).
//!
//! ## Reconcile-on-restart — ON by default for a LIVE mount, QUARANTINE-FIRST (S2)
//! So a restarted LIVE daemon re-adopts open venue orders/positions instead of mounting a blind fresh
//! core, [`live_runtime`] mounts the reconciliation engine ([`vike_tradehub_core::spawn_reconcile`]) exactly as
//! `vike-app` did while the desktop mounted venues — same [`crate::reconcile_config`] builder over
//! the `config.reconcile_*` rows, same `node.reconcile_clients`/`node.reconcile_trigger`, same per-venue
//! `ReconcileConfig`. This daemon is the only reconciling root now.
//!
//! ⚠ **The gate is ON for a live mount, and that is the whole point of this section.** A live
//! daemon that restarted and never asked the venue what it held would be trading against a BELIEF.
//! The decision is
//! [`crate::reconcile_config::reconcile_gate`] — called once here (and once in `vike-app`, until
//! the desktop lost its local core, so the two binaries could not answer differently) — and it
//! takes three inputs: the resolved `flags.reconcile`
//! (force-on), the resolved `flags.reconcile_off` (the refusal, which wins), and the LENGTH of
//! [`vike_tradehub_core::armed_live_venues`] — this mount's own pre-assembly probe of how many venue ACCOUNTS it
//! is about to authenticate as. Non-zero ⇒ reconcile. A PAPER mount is unchanged and byte-identical:
//! the probe answers zero, `reconcile_enabled` stays `false`, `assemble_runtime` builds no reconnect-trigger
//! channel, no `ReconcileConfig` is built, `spawn_reconcile` is never called, and no `th-core-recon` thread
//! is spawned.
//!
//! The POLICY is **`quarantine`** (holds every divergence for operator confirm; auto-folds NOTHING)
//! unless the operator writes a `config.reconcile_policy` row — the default is
//! [`crate::reconcile_config::parse_policy`]'s, and the pairing is load-bearing rather than a
//! preference: under `hybrid` a default-on daemon would auto-apply `PositionDrift` at the
//! first pass after every restart, rewriting position size and booking realized PnL at the venue's
//! price before anyone has confirmed that venue's report is complete.
//! `docs/decisions/0043-reconcile-is-on-by-default-under-quarantine.md` is the verdict, and
//! `docs/ops/reconcile-on-restart.md` is the operator's side of it.
//!
//! (The `quarantine` default used to be justified by "an incomplete open-order fetch under `hybrid`
//! auto-cancels `OrphanLocalOrder`s"; that was false — the kind resolves to zero events under every
//! policy. The default stands on the `PositionDrift` ground instead. See
//! `crates/vike-execution/tests/recon/reconcile_policy_pin.rs`.) Health gate: this daemon holds no bridge
//! feed, so the feed-status map `StrategyLanesLive::reconcile_feed_statuses` hands reconcile is empty for every
//! arm and every reconciled venue reads [`vike_tradehub_core::ReconcileHealth::Healthy`] here (a pass
//! against a briefly-down venue fails soft, whereas a wrongly-suppressed pass can stay suppressed); a
//! dead pump suppresses a CEX venue's pass at the gatewayhub instead
//! (`crates/vike-gatewayhub/src/health.rs`'s `VenueHealth`).
//!
//! ## Optional observe + control server (PR-11/12/13)
//! When `config.tradehub_addr` is set, the daemon also starts an authenticated node
//! server (`crate::server` + `publish`) so a laptop GUI (`vike-desktop`) can WATCH this
//! live node's snapshots over an SSH tunnel — and, when the `tradehub_control` FLAG is on and the
//! dialling device's role on the access list is `trader` or `admin` (decision 0288), TRADE it
//! (place/cancel orders over a `Scope::Write` connection). When `config.datahub_advertise_addr` is ALSO set, every `Welcome.features` carries `datahub=<addr>` — the REQ-2 advertisement of
//! the datahub this backend fronts, so a client configures one address (advertisement, never
//! proxying). OFF by default: with no address the daemon is byte-identical to the pure-stdio PR-9
//! daemon; absent the control gate or role the server is read-only (an Observe peer's command is refused).
//! The publisher NEVER touches the vike-core fold (it reads only the arc-swap snapshot cell), so the
//! p99 latency gate is unaffected. Control is DOUBLE-GATED (role + `CommandSink`) and, at the server
//! edge, notional/rate-limited (the notional ceiling from
//! `policy.order_value_max`, the rate from `config.tradehub_control_rate` — both resolved ONCE at
//! startup and passed into `serve` as a `ControlLimitsConfig`, audit F13) as defense-in-depth
//! beyond the core `RiskGate` every remote order still passes through. ⚠ The ceiling was
//! `VIKE_TRADEHUB_MAX_ORDER_NOTIONAL` until Phase 5 of the settings-unification design removed it;
//! a daemon that still finds that variable set REFUSES TO START (see `resolve_settings`).
//!
//! ## The settings DATABASE is the standing configuration (decision 0086; settings-unification Phase 6c/6d)
//! `resolve_settings` loads `<project>/settings` (its `db/vike.db` rows) exactly once at startup —
//! BEFORE the log subscriber,
//! because the log destination and both log levels are themselves settings — and returns the whole
//! `vike_config::Settings`. These of its fields reach this daemon — no count is written down,
//! because `vike_config::CONSUMPTION` is the machine-checked list and a prose number beside it only
//! ever rots — each a row or its default (`the settings database > default`, resolved inside the
//! loader; no environment variable reaches one, decision 0111): `config.log_dir` plus
//! `preferences.log_level`/`log_file_level` build the `vike_log::LogConfig`; `config.tradehub_addr`
//! and `flags.tradehub_control` gate the node server (the Telegram channel's process reads
//! `flags.telegram_control` itself: `vike-telegram`, decision 0256); `flags.tradehub_live` the live mount; `flags.tradehub_record` the recorder; `flags.reconcile` the
//! reconciliation engine; `flags.oco_cancel_sibling_on_dead_exit` the bracket-sibling behaviour on
//! BOTH mounts. `vike_config::CONSUMPTION` is the machine-checked record of that list
//! (`crates/vike-config/tests/settings_are_consumed.rs`) AND of every setting this daemon still does
//! not read — a settings key that validates and is displayed as effective while nothing reads it is
//! worse than an unimplemented feature, and that gate is what makes it un-shippable.
//!
//! The POLICY half comes from the same one load: `live_runtime` projects it onto
//! `vike_tradehub_core::AdapterPolicy` and threads it into every `vike_tradehub_core::make_engine` call `assemble_runtime`
//! makes, and so into every venue's mount.
//!
//! ⚠ **The `account` table's `tier` + `active` decide whether this daemon trades at all**
//! (decision 0119). Each account trades at its own `tier` (`paper` / `demo` / `live`) while
//! `active = 1`, read at the top of `make_engine` above the credential read, or does NOT RUN with its
//! `ArmingBlock` (decision 0156): every active row `paper` runs the simulator, no active row is NOT
//! RUNNING whatever the credential store holds, and two ACTIVE non-paper tiers for one account are
//! `TierConflict`, NOT RUNNING until one is deactivated. That is deliberate: this daemon's own startup
//! log once printed nine live authenticated venues for a run profile that named one, because
//! credential presence was the only gate. ⚠ A credential write never creates an account or chooses its
//! tier (decision 0156 item 6): the operator creates the row with its tier (`vike-trader account add`),
//! born ACTIVE, and the running daemon follows the rows (`crate::account_follow`'s module doc, decision
//! 0169); `vike-trader account ls` lists the rows and `vike-trader account deactivate --id <N>`
//! is the per-account off switch.
//!
//! `market_slippage` is the other field that binds a venue arm — the aggression band a venue with
//! NO NATIVE MARKET ORDER prices its emulated market (and tripped stop-MARKET) orders at.
//! Hyperliquid is the only such venue on the roster and this daemon's primary live venue, so that
//! band is the worst price every one of its market intents is allowed to reach. For THAT field, no
//! `policy.market_slippage` row is byte-identical: `Policy::default()` carries `None` and
//! hyperliquid keeps its own compiled-in literal.
//!
//! ## The Telegram control channel is another process
//! This daemon starts no Telegram poller and links none: the channel is `vike-backend telegram`
//! (`crates/vike-telegram`, decision 0256), a client of the node server's control wire, so a chat
//! command reaches [`crate::server::control::accept_command`] as a `Request::Command` from one more
//! control peer, under the same `ControlLimits`, audit record and core `RiskGate`.
//!
//! ## Optional alerting (the rules FILE is the gate, OFF by default)
//! When `<project>/settings/state/alerts.json` is a rules file with at least one ENABLED rule, the daemon mounts `vike_alerting`'s `AlertEngine`
//! ([`crate::alerts`]) so alerts keep firing on an unattended node instead of dying with a
//! GUI window. It is a strict OFF-FOLD consumer: the engine is MOVED onto the existing periodic
//! snapshot thread and fed the same lossy `arc-swap` read the JSON summary already does, so the
//! `p99 < 10µs` core gate is untouched. Delivery is a `tracing` record always (stdout stays
//! protocol-only) plus any Telegram/webhook target the credential store configures. Absent file,
//! zero rules, or all-disabled rules ⇒ nothing is constructed (no engine, no sink, no resolved
//! webhook) and the daemon is byte-identical to before. SNAPSHOT-driven triggers
//! (`Price`/`Drawdown`/`ReconAlert`), `OrderRejected` (the refused orders the snapshot lists) and `Fill` (the
//! fills of the orders it lists) have a source here today; `Indicator`/`Feed`/`FillRateBreaker`/
//! `PolymarketResolution` rules load but cannot fire — see [`crate::alerts`]'s module doc for why each is unfed.
//!
//! ## The lifecycle, in one place
//! 0. [`vike_boot::stop::install_handlers`] — the FIRST statement of [`run`], before argv and before
//!    the settings load. Until it returns, SIGTERM carries the OS default disposition, so every
//!    later step of this list is a window in which a service stop runs no teardown at all.
//! 1. [`vike_log::init`] (the daemon HOLDS the returned guards for the whole process), then the
//!    STARTUP DISCLOSURE — `vike_buildinfo::version_line` (which commit this binary is),
//!    `vike_config::boot_lines` (the settings directory that answered, each file present or absent,
//!    the resolved ceilings, and whether a credential store sits beside them) — and
//!    `log_handler_outcome`, reporting what step 0 did. All four are the first moment there is a
//!    subscriber to say anything through, which is why none of them can happen earlier.
//! 2. Resolve the ACTIVE daemon-profile row (`load_daemon_profile`; `--config` is RETIRED and
//!    ignored) into a [`ProfileDaemon`](crate::config::ProfileDaemon) → a
//!    [`vike_tradehub_core::MountPlacement`].
//! 3. The arm the switch picks (`start_paper`, or [`live_runtime`] over the gatewayhub) → the live
//!    [`vike_core::CoreHandle`].
//! 4. A snapshot-summary thread prints a one-line JSON summary of the arc-swap snapshot to STDOUT on
//!    the profile cadence (a LOSSY reader — never touches the core fold).
//! 5. The stdin control thread reads newline-JSON [`vike_execution::Command`]s and lowers each through
//!    [`vike_core::CommandSink::send_blocking`] — the same ingest lane
//!    [`vike_core::CoreHandle::send_command`] feeds, and the EXACT seam the network control verb
//!    reuses (that one deliberately keeps the non-blocking `try_command`).
//! 6. The main thread waits on the stop flag ([`vike_boot::stop::StopSignal`]) — raised by the stdio
//!    word, by Ctrl-D on a TTY, or by SIGTERM/SIGINT.
//! 7. A bounded, graceful teardown ([`vike_boot::shutdown::run_with_deadline`] wrapping
//!    [`vike_core::CoreHandle::shutdown_and_join`]) — hard-capped so a wedged join can never hang exit.
//!
//! ## stdout is protocol-only
//! STDOUT carries ONLY the newline-JSON protocol (summaries + acks); every log/diagnostic rides the
//! `tracing` file/stderr layer ([`vike_log`]), never stdout.
//!
//! ## Shutdown trigger — ONE STOP FLAG, MANY TRIGGERS
//! A `shutdown`/`quit` word on stdin, Ctrl-D on a TTY, **SIGTERM/SIGINT** on unix, the console
//! control events on Windows, and — on Windows only — the appearance of
//! `<state>/`[`vike_boot::stop::STOP_FILE_NAME`] all raise the SAME
//! `AtomicBool`, and the main thread waits on it and then runs the bounded teardown exactly once.
//! That last one is what makes a DETACHED Windows run stoppable at all: a console event needs a
//! console, and a background host has none, so without it `taskkill` — no teardown, no cancel
//! sweep, the book abandoned — was the only stop. `docs/ops/tradehub-windows.md` is the operator's
//! page; `vike_boot::stop`'s module doc is why it is `cfg(windows)` and why unix keeps its refusal.
//! `vike_boot::stop` is the primitive and its module doc is the contract; the handler it installs
//! only STORES A BOOL, which is the only thing legal in a signal context. A NON-tty EOF (e.g.
//! systemd `StandardInput=null`) still does NOT stop the daemon — the control thread logs and ends,
//! and the daemon keeps trading headless until a signal arrives.
//!
//! Two ordering rules make that one stop rather than several, and both were found by review rather
//! than by testing:
//!
//! * the handler is installed **first**, above everything (step 0 of the lifecycle). A handler
//!   installed after the mount leaves a window in which the maker already has resting orders at the
//!   venue while SIGTERM still kills the process outright;
//! * the LOSER of [`vike_boot::stop::StopSignal::begin_teardown`] **waits** for the winner rather than
//!   returning. Returning from `main` ends the process, so the guard against a second teardown would
//!   otherwise be truncating the first one — a half-finished cancel sweep instead of a duplicated
//!   one.
//!
//! ### Why this is the change that makes `cancel_orders_on_shutdown` mean anything
//! `flags.cancel_orders_on_shutdown` makes the bounded teardown cancel
//! every resting order on the way out. Until this wiring, the teardown was what SIGTERM never
//! reached: the daemon's headless arm ended in `loop { std::thread::park(); }` and the WHOLE
//! teardown was written directly below it — correct, tested, and reachable only from a TTY. So
//! under `deploy/vike-tradehub.service` the flag was honoured on an interactive stop and BYPASSED by
//! `systemctl stop`, and anyone who turned it on had never once had it run as a service: the resting
//! book was abandoned at the venue, while `systemctl status` reported success.
//!
//! Three shapes were considered and two refused (`docs/ops/graceful-stop.md` has the the CI box
//! measurements behind each):
//!
//! * **`ExecStop=` cannot carry the stdio word.** It runs a SEPARATE process with its own stdio and
//!   has no way to write to this daemon's stdin, which systemd has already wired to `/dev/null`.
//!   Re-pointing stdin at a FIFO (`StandardInput=file:`) does not rescue it either: the reader sees
//!   EOF the moment no writer is attached, i.e. at startup.
//! * **A STOP sentinel an `ExecStop=` touches** does work — `ExecStop=` genuinely runs BEFORE
//!   SIGTERM with this process still alive — but only if the command WAITS on `$MAINPID`, and its
//!   correctness then lives in the unit FILE: a deployment running an older unit polls a sentinel
//!   nothing touches and behaves exactly as it did, with no error. It also covers no bare `kill`.
//! * **Hand-rolled `libc::sigaction`** saves the one package and costs an `unsafe` block plus an
//!   `UNSAFE_EXEMPT` carve-out in a binary that signs orders, to re-derive by hand what the package
//!   already gets right. Strictly dominated.
//!
//! `crates/vike-ops/tests/container_deploy/graceful_stop_pin.rs` pins the wiring that landed, so this paragraph
//! cannot outlive it.
//!
//! The phase functions `run` calls live in `tradehub_cli/` children (`mounts_wire_params` in
//! `mount_rows.rs`, the rest named by the `use` lines below);
//! `run` and `start_paper` stay in this file because text gates read
//! them here. The live mount — `LiveRuntime`, [`live_runtime`] and [`live_runtime_with`] — is
//! `tradehub_cli/live_runtime.rs`, which shares this file's `use` block; the gates that follow a value
//! from `run` into it read the two files together, this one first.
//!
//! [`live_runtime`]: live_runtime::live_runtime
//! [`live_runtime_with`]: live_runtime::live_runtime_with
//!
//! `live_runtime` and `live_runtime_with` were `live_mount` and `live_mount_with` until the
//! shape-and-names change (decision 0166).

use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::reconcile_config;
use crate::venue_backend::gateway::VenueBackendGateway;
use vike_boot::shutdown::run_with_deadline;
use vike_boot::stop::{self, StopSignal};
use vike_config::config::DEFAULT_GATEWAYHUB_CONNECT_WAIT_MS;
use vike_core::CoreHandle;
// LIVE path only: the live feed is wired through a `DataClientSink` onto the core lanes. `DataClient`
// itself is no longer named here — Task 3 moved every site that named it directly (`StrategyLaneFactories`,
// `StrategyLanesLive`'s `Oanda`/`Deribit` variants) into `feeds.rs`.
use vike_data::DataClientSink;
#[cfg(test)]
use vike_execution::Command;
use vike_tradehub_core::{MountPlacement, RuntimeConfig};
// `StrategyLanesLive`/`StrategyLaneCex`/`DataClientTracking`/`StrategyLaneFactories`/`StrategyLaneFactoriesProduction`/`StrategyLanesPost`/`StrategyLanesLiveTeardown` used to
// be private to this file; all moved to the library (`feeds.rs`) for the SAME reason `StrategyLanePlanCex`/
// `StrategyLanePlan` did — `venue_feed_plan`/`wire_venue_feeds`/`reconcile_feed_statuses_of` name them in
// their own signatures, and a library cannot name a type owned by the binary that depends on it.
use crate::feeds::{
    StrategyLaneFactories, StrategyLaneFactoriesProduction, StrategyLanesLive,
    StrategyLanesLiveTeardown, StrategyLanesPost, check_polymarket_token_intervals,
    reconcile_feed_statuses_of, venue_feed_plan, wire_venue_feeds,
};
// The feed objects have no production call site in this file (the arms that build them, in `feeds.rs`,
// hand them back inside `StrategyLanesLive`) — only `#[cfg(test)] mod tests` builds them directly.
#[cfg(test)]
use crate::feeds::{DataClientTracking, StrategyLaneCex};
use crate::hot_reload;
use crate::hub_server;
use crate::server;
// `StrategyLanePlanCex`/`StrategyLanePlan` used to be private to this file; both moved to the library (`types.rs`)
// because `venue_plan`'s plan-construction functions — moved for the SAME reason, so this crate's
// integration tests can reach them — needed to name them, and a library cannot name a type owned
// by the binary that depends on it. The per-venue arming helpers moved for the identical reason,
// into `venue_arming`. `MountResolved` joined `types.rs` later (main-split Task 3), for the
// identical reason again: `feeds::check_polymarket_token_intervals` needed to name it.
//
// ⚠ Task 3 also moved `venue_feed_plan`/`wire_venue_feeds` — the PRODUCTION callers of most of the
// names below — into `feeds.rs`, which imports its own copies from `venue_arming`/`venue_plan`
// directly. So most of what this file used to pull in for THOSE callers is now consumed ONLY by
// this file's own `#[cfg(test)] mod tests` (and `tests::feed_splice`, gated identically) —
// gated below accordingly rather than left unconditional and reported unused by a default-build
// clippy run. `check_ctrader_intervals`/`MountResolved`/`StrategyLanePlan` keep a REAL production call
// site here (`live_runtime_with`'s interval gate and the mount-resolution loop) and stay
// unconditional. `ArmingCexAnnouncement`/`cex_mainnet_enabled` had no real
// use site left ANYWHERE — production or test — and were deleted outright rather than gated.
#[cfg(test)]
use crate::StrategyLanePlanCex;
#[cfg(test)]
use crate::venue_arming::arming::EXECUTION_PAPER;
#[cfg(test)]
use crate::venue_arming::arming::{
    EXECUTION_LIVE, EXECUTION_LIVE_MULTI_ACCOUNT, EXECUTION_OTHER_ACCOUNT_LIVE,
};
#[cfg(test)]
use crate::venue_arming::arming::{alpaca_arming, cex_arming, ctrader_arming, data_only_arming};
#[cfg(test)]
use crate::venue_arming::arming::{deribit_arming, execution_badge, ig_arming, oanda_arming};
#[cfg(test)]
use crate::venue_arming::arming::{other_live_accounts, with_other_live_accounts};
use crate::venue_arming::deadman::{
    DeadManLinkDisclosure, PRICE_ONLY_SWEEP, adapter_link_disclosure, deadman_config_from_policy,
    link_deadman_arming_report, link_deadman_config_from_policy, price_only_config,
    price_only_link_disclosure,
};
use crate::venue_arming::mount_budget::{
    mount_budget_arming_line, mount_budget_default_from_policy, mount_budgets_from_columns,
    mount_leverage_arming_line,
};
use crate::venue_arming::warn_deadman_absent;
use crate::venue_plan::check_ctrader_intervals;
#[cfg(test)]
use crate::venue_plan::{alpaca_plan, cex_plan, ctrader_plan, deribit_plan, ig_plan, oanda_plan};
use crate::{MountResolved, StrategyLanePlan};

/// **Whether `symbol` is on `venue`'s KEPT instrument list** (`<project>/instruments/<venue>.msgpack`, or its JSON words
/// with none, which only the datahub writes, on the operator's refresh: no timer; read by `vike_catalog::read_kept_list`,
/// the one reader): the one row whose user name it is (decision 0290, `vike_catalog::kept_row_of_user_name`), or why
/// not, in words: no project resolved, no list (or one that does not parse: the reader logs why), or a list that
/// carries no such row (or two). Read at a live start, never written here.
fn on_kept_list(dir: Option<&std::path::Path>, venue: &str, symbol: &str) -> Result<(), String> {
    let Some(dir) = dir else {
        return Err("no project is resolved, so there is no kept instrument list to read".into());
    };
    let list = vike_catalog::read_kept_list(dir, venue).ok_or_else(|| {
        format!(
            "{venue} has no readable kept instrument list in {}; the datahub writes it on the operator's refresh \
             (`vike-trader data catalog refresh --venue {venue}`)",
            dir.display()
        )
    })?;
    vike_catalog::kept_row_of_user_name(&list.instruments, venue, symbol).map(|_| ()).map_err(
        |why| format!("it is not on {venue}'s kept instrument list in {}: {why}", dir.display()),
    )
}

mod args;
mod awaited_builds;
mod banner;
mod drift_watch;
mod empty_node;
mod first_balance;
pub(crate) mod forward_runs;
mod inputs;
mod lifecycle;
mod live_runtime;
mod mount_rows;
mod paper;
mod paper_feeds;
mod paths;
mod profile;
mod reference_marks;
mod refused;
pub(crate) mod settings;
mod stdio;

#[cfg(test)]
use args::Args;
use args::read_args;
#[cfg(test)]
use banner::{NO_VENUE_ARMED, STORE_UNREADABLE_BANNER, ready_mode_line};
use banner::{feeds_unavailable_mode, halted_mounts_mode, node_identity, ready_banner};
use lifecycle::{
    JOURNAL_STOP_GRACE, log_handler_outcome, report_teardown, spawn_summary_thread,
    wait_for_stopping_journals,
};
#[cfg(test)]
use live_runtime::VenueBackendFactory;
use live_runtime::live_runtime;
#[cfg(test)]
use live_runtime::live_runtime_with;
#[cfg(test)]
use mount_rows::{MountViewWireSeed, wire_mount_rows};
use paper::wire_mount_seeds_for;
use paper::{
    announce_paper_start, announce_unpriced_mounts, distinct_mount_venues, paper_arm_accounts,
    refuse_data_only_on_paper,
};
use paths::{log_dir, maybe_mount_alerts, restore_scratch_root, state_dir, strategy_state_dir};
use profile::{
    ProfileRefusal, check_profile, load_daemon_profile, paper_risk_budget, primary_mount_identity,
};
use profile::{refuse_an_active_run_row, resolve_mounts, resolve_run_profile};
#[cfg(test)]
use settings::{CREDENTIALS, credential_store_health, workspace_credentials};
use settings::{live_switch, resolve_settings, settings_warning_lines};
use stdio::control_loop;

/// `builder` is how this process has a `.rs` strategy file built (`crate::config::FileBuilder`): the
/// composition root's (`vike-backend tradehub`) hands the builder's client over, a binary without
/// one hands `None` and every `.rs` mount is refused by name.
pub fn run(
    env: &HashMap<String, String>,
    cwd: Option<&Path>,
    argv: &[String],
    builder: Option<crate::config::FileBuilder>,
) -> ExitCode {
    // ⚠ FIRST — before argv, before the settings load, before the log subscriber, and a long way
    // before anything that can place an order. ONE STOP FLAG, MANY TRIGGERS (`vike_boot::stop`'s
    // module doc is the contract): the stdio `shutdown`/`quit` word raises it, Ctrl-D on a TTY
    // raises it, and SIGTERM/SIGINT raise it too, so `systemctl stop`, a bare `kill` and a container
    // stop all reach the SAME teardown at the bottom of this function.
    //
    // ⚠ **Installing it late is a hole, not a style question**, and the first cut of this change had
    // one: the call sat ~140 lines further down, AFTER the core was mounted. Between the mount
    // returning and the handler installing, the maker is already folding ticks and can already have
    // RESTING ORDERS AT THE VENUE while SIGTERM still carries the OS default disposition — the
    // process dies where it stands, no teardown, no cancel sweep, book abandoned. On the LIVE arm
    // that window is the widest part of startup: per-venue blocking handshakes and instrument
    // pre-fetches.
    //
    // Nothing here needs the subscriber or the settings: the handler stores a bool into an
    // already-allocated flag, which is the only thing legal in a signal context anyway. The one
    // thing it cannot do yet is LOG, so the outcome is carried as DATA and reported by
    // [`log_handler_outcome`] the moment a subscriber exists — the same shape `resolve_settings`
    // already uses for its warnings, and for the same reason.
    let stop = StopSignal::new();
    let handler_outcome = stop::install_handlers(&stop.flag());
    // A catalog id crosses our wires as its number (`vike_hub_protocol::catalog_id`): this process words it.
    vike_errors_table::teach_catalog();
    if let Some(build) = builder {
        crate::config::use_builder(build);
    }
    // Journal fix C: this daemon's journal is held by this executable's holder verb (`crate::stage_holder`).
    crate::stage_holder::hold_this_process();
    // When this PROCESS started: the late arm's "never in the first 90 s" is the process's age, and
    // so is the `uptime_ms` every published frame carries (`crate::publish::process_started` fixes
    // the clock at this first call, so the frame's uptime is not counted from the publisher's spawn).
    let process_started = crate::publish::process_started();

    // ⚠ A command line that does not parse NEVER starts the daemon: `--help`, `--version` and every
    // refusal are answered here and the process exits (`CliExit::emit`), before the settings load,
    // the log subscriber, the core, any venue mount or the first snapshot line.
    //
    // **This daemon's stdout is a PROTOCOL** (a periodic one-line JSON snapshot summary; logs go to
    // the vike-log file/stderr layer), and stdout is still the right stream for `--help` and
    // `--version` — the two never coexist. They are answered before the first snapshot line is
    // written, so there is no protocol on that stream to corrupt; a reader parsing snapshot lines is
    // by definition reading a daemon that is RUNNING. Putting help on stderr to protect a stream
    // that is not in use yet would make this the one binary whose `--help | less` is blank. The
    // `--version` line is `<name> <version> (<build identity>)` — the same one
    // `vike-trader`'s own `--version` prints, so a packaging script reads the first two tokens without
    // knowing anything about this binary (`crates/vike-buildinfo/src/lib.rs` carries the near-miss
    // on the live recorder that made a bare version number insufficient). Every refusal is exit 2.
    let args = match read_args(argv) {
        Ok(a) => a,
        Err(exit) => exit.emit(),
    };

    // SETTINGS FIRST — before LOGGING, before the profile, before the core, before any venue mount.
    //
    // Two reasons it must precede `vike_log::init`, in order of weight: the log DIRECTORY
    // (`config.log_dir`) and both log LEVELS (`preferences.log_level` / `preferences.log_file_level`)
    // are settings, so a subscriber built before the load could only ever honour the defaults —
    // which is exactly the defect this ordering fixes; and a stale retired variable must stop a
    // daemon that signs real orders before it does anything at all. Nothing in the load logs:
    // `resolve_settings` is pure and reports through its `Err` and through `Settings::warnings`,
    // which is precisely why it CAN run before a subscriber exists. Its failures go to stderr, where
    // they were going anyway.
    // A refusal here is a refused configuration (a removed variable, an invalid row), which a restart meets again:
    // the operator-needed status, so the supervisor parks the daemon instead of restarting it every 5 s
    // (`refused`'s module doc). No project is known yet, so it leaves no note. `--check-profile` keeps its 1 for a
    // refusal: `vike-trader config check` reads its 78 as "no active row".
    let booted = match resolve_settings(env, cwd, args.check_profile) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("vike-tradehub: {e}");
            if args.check_profile {
                return ExitCode::FAILURE;
            }
            return ExitCode::from(vike_utility::cli::OPERATOR_NEEDED_EXIT);
        }
    };
    // `--check-profile`: the boot above, then the profile phase below (`load_daemon_profile`), and
    // out — before the log subscriber, whose file layer is the first thing that WRITES.
    if args.check_profile {
        return check_profile(&booted, &args);
    }
    let settings = &booted.settings;

    // Hold the guards for the whole process — dropping them would stop the non-blocking file writer.
    //
    // THREE layers of this config are settings rows. Only two environment variables still reach
    // `vike_log::init`, and neither is a settings key: `RUST_LOG` (the console-only developer
    // switch) and `$VIKE_LOG_DIR` (the logger's own bootstrap directory, read before any database
    // could be).
    //
    // `project_dir` is the DEFAULT log directory: `<state root>/logs`, the state directory this
    // daemon already resolves for `alerts.json` (`<project>/settings/state`). It sits BELOW
    // `config.log_dir` — a value a human wrote beats one the program derived for itself — and above
    // vike-log's `<exe_dir>/logs` last resort.
    // `init_with_reload` rather than `init`: the returned handles are the two filters' live
    // reload seam — what lets a `SetSetting` on `preferences.log_level`/`log_file_level` apply to
    // THIS process (REQ-7 v2, `crate::hot_reload`) instead of waiting for the next boot.
    let (_log_guards, log_reload) = vike_log::init_with_reload(vike_log::LogConfig {
        file_prefix: "vike-tradehub".to_string(),
        console_level: settings.preferences.log_level.clone(),
        file_level: settings.preferences.log_file_level.clone(),
        dir: settings.config.log_dir.clone(),
        project_dir: log_dir(),
        // …and the targets the global file level may not silence. `crate::audit::FILE_PIN` is
        // declared beside the `tracing` call it protects; this is the composition root that arms
        // it, because which records a BINARY may not lose is a binary's decision. Without it a
        // file level of `warn` swallowed every accepted control command on the live box — see
        // that constant's doc for the measurement. The list also carries the core's verdict on an
        // operator reconcile confirm (`crate::audit::CONFIRM_VERDICT_PIN`).
        file_target_pins: crate::audit::FILE_PINS
            .iter()
            .map(|(target, level)| (target.to_string(), level.to_string()))
            .collect(),
        ..Default::default()
    });

    // WHICH BINARY IS THIS — first line in the log, before anything it might be blamed for.
    // `Booted::identity_line` is the same string `--version` prints, so "which commit is running on
    // this box" is answerable from the log alone AND from the binary alone, and the two cannot
    // disagree. A release binary was once built on a test clone from a bare repo four commits
    // behind `main` and nearly installed on the live recorder.
    tracing::info!("{}", booted.identity_line);
    // The boot's credential read logged NOTHING (it ran before this subscriber existed): its
    // findings — an unreadable store at `error!`, an exposed one and the `VIKE_NO_LIVE_KEYS`
    // withheld count at `warn!` — are reported here, once.
    if let Some(credentials) = &booted.credentials {
        credentials.report();
    }
    // …and the boot's last step, the fence (row 1.3): closed, or absent and why.
    booted.fence.report(env!("CARGO_PKG_NAME"));

    // …and the KILL SWITCH's default path takes its project from that SAME one walk.
    //
    // `vike_boot::halt` is a library and may not read `$VIKE_SETTINGS_DIR` for itself
    // (`crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s `LIBRARY_PIN` is a ratchet that may shrink
    // and never grow), so the override reaches rung 2 — `<project>/settings/state/HALT` — only as a
    // PARAMETER from here. Without it the sentinel's default was decided by the WORKING DIRECTORY
    // even under the override; on the CI box the two happen to name the same project, so the defect was
    // LATENT there rather than live, and `deploy/vike-tradehub.service`'s own comment says the
    // variable is there to make the answer "independent of WorkingDirectory".
    //
    // The shipped units' `ReadWritePaths=` grants `<project>/settings/state`, which is this rung.
    //
    // Placed HERE rather than inside [`resolve_settings`] because it can fail — a declaration that
    // arrives after the path was already resolved changes nothing, and saying so is the point — and
    // this is the first line at which a subscriber exists. Nothing between the boot and here
    // resolves the sentinel: every caller is a venue mount, the paper book, or the advisory below.
    if let Err(e) = vike_boot::halt::declare_project_state_dir(booted.state_dir.clone()) {
        tracing::error!("{e}");
    }

    // …and only NOW can the loader's non-fatal resolutions be emitted. `vike_config` returns them as
    // DATA rather than logging them (it does not depend on `tracing`, because a library that writes
    // to a caller's stderr on its own initiative cannot be used by a binary whose stdout is a
    // protocol — which this daemon's is), so the obligation to emit them is the binary's.
    for line in settings_warning_lines(settings) {
        tracing::warn!("{line}");
    }
    // The signal handler was installed at the very top of `main`, before any of the above could
    // block; this is the first moment there is a subscriber to say so through. Same DATA-not-logging
    // discipline as the settings warnings directly above.
    log_handler_outcome(&handler_outcome);
    // ⚠ WINDOWS ONLY — the stop route for a daemon that has no console to be Ctrl-C'd in
    // (split-plane I13). `install_handlers` above catches console control events, and a background
    // host — a hidden `Start-Process`, a Task Scheduler job at boot, anything that is the Windows
    // analogue of `systemctl start` — has no console for one to be delivered from; stdin is not a
    // TTY there for the same reason it is not one under systemd. Without this the only stop left is
    // `taskkill`, which runs NO teardown: no cancel sweep, no state save, no terminal journal
    // snapshot, the resting book abandoned at the venue. One flag, many triggers — this adds a
    // trigger and nothing else. `docs/ops/tradehub-windows.md` is the operator's page for it.
    //
    // It is armed HERE, and here is load-bearing for the same reason `install_handlers` sits at the
    // top of `main`: this is the earliest point at which the state directory is known (the ONE boot
    // walk resolved it just above, and `vike_boot::stop` may not walk for itself), and it is still a
    // long way above every mount — so there is no window in which the maker is resting orders at a
    // venue while the only stop is a `taskkill`. The path is `Booted::state_dir`, the same rung
    // `declare_project_state_dir` just handed the HALT sentinel and the same one the shipped units'
    // write grant covers, so an operator has ONE directory to know about rather than two.
    #[cfg(windows)]
    match booted.state_dir.as_deref() {
        Some(dir) => {
            match vike_boot::stop::arm_stop_file(
                &dir.join(vike_boot::stop::STOP_FILE_NAME),
                &stop.flag(),
            ) {
                vike_boot::stop::StopFileOutcome::Armed(path) => tracing::info!(
                    stop_file = %path.display(),
                    "background stop armed — creating this file stops the daemon gracefully, the \
                     same teardown Ctrl-C runs (docs/ops/tradehub-windows.md)"
                ),
                // The one case an operator MUST see, and the same reasoning as a failed handler
                // install: a detached daemon whose stop file is not watched can only be `taskkill`ed.
                vike_boot::stop::StopFileOutcome::Failed(e) => tracing::error!(
                    error = %e,
                    "could NOT arm the background stop file — if this daemon is running detached, \
                     the ONLY stop left is a hard kill, which runs no teardown and leaves resting \
                     orders live at the venue; close the book yourself first \
                     (docs/ops/kill-switches.md section C)"
                ),
            }
        }
        // No project, hence no state directory — the same condition that leaves `alerts.json` and
        // the strategy sidecars unwritten. There is nowhere to put a stop file, and inventing a
        // location beside the executable is precisely the mistake the HALT sentinel's default made.
        None => tracing::warn!(
            "no project state directory resolved, so no background stop file is watched — a \
             detached run on this box can only be hard-killed. Set VIKE_SETTINGS_DIR."
        ),
    }
    // Disclose what was actually resolved — the operator otherwise has no way to tell an absent
    // set of `policy` rows from a settings store this process failed to find (the two produce
    // identical behaviour, which is the point, and therefore identical silence). On the CI box the walk answered with an
    // unrelated directory and this daemon ran with no policy and NO CREDENTIALS, every venue
    // silently on paper.
    //
    // ⚠ This REPLACES the four-field line that stood here. That line named the two policy ceilings
    // and the log destination, which is the part of the answer this daemon happens to consume — and
    // the failure it exists for is the one where NOTHING was consumed, where the useful fact is the
    // DIRECTORY and whether a credential store sits in it. `Booted::boot_lines`
    // (`vike_config::boot_lines`) renders all of it, the same rows `vike-trader config show` prints,
    // from the settings directory this process really loaded from —
    // `vike-boot` hands the renderer its OWN walk's answer, so nothing here can walk a second time.
    // It NEVER opens the credential store — see that module's doc — so no key name and no key value
    // can reach this log.
    for line in &booted.boot_lines {
        // ⚠ Not all INFO: a `credential store: ⚠` finding is a WARN line (`vike_config::BootLine::level`).
        match line.level {
            vike_config::BootLineLevel::Warn => tracing::warn!("{line}"),
            vike_config::BootLineLevel::Info => tracing::info!("{line}"),
        }
    }
    // The boot's step 0: how many inherited descriptors it marked so no strategy process inherits them.
    if let Some(line) = vike_boot::descriptors::marked_line(booted.inherited_descriptors_marked) {
        tracing::info!("{line}");
    }
    // The LIVE mount below takes the venue-facing projection (`vike_tradehub_core::AdapterPolicy`) from this
    // value, while the control-server ceiling rides the `POLICY_MAX_NOTIONAL` OnceLock
    // `resolve_settings` also set — ONE load, two consumers, no chance of the two disagreeing about
    // what this machine's `policy` rows say.
    let policy = settings.policy.clone();

    // …and the DURABLE anchor for those same ceilings — one JSONL line per start in
    // `<state root>/changes/`, actor origin `boot`.
    //
    // The disclosure emitted directly above is the console/journald copy and it is not a record a
    // week later: `vike_log::DEFAULT_MAX_LOG_DAYS` prunes the rolling file, and a
    // `preferences.log_file_level` row of `warn` silences the `info` layer the boot lines ride
    // outright. `vike_change_journal`'s module doc carries the
    // measurement from this very daemon's live log file; the anchor survives both.
    //
    // ⚠ **A BRACKET, not a detector.** Nothing in this daemon observes a hand edit of a settings
    // row's value in `<project>/settings/db/vike.db` — there is no file watcher in the tree and
    // this process does not notice the edit at all. Two consecutive anchors that DISAGREE prove something changed
    // between them, and that is the whole claim; `vike_boot::journal_boot_settings` carries the
    // argument and the rate arithmetic.
    //
    // It is [`state_dir`]: the anchor belongs in the same STATE tree as the rolling log
    // ([`log_dir`]) and `alerts.json` — the shipped units' `ReadWritePaths=`
    // grants exactly that tree. `None` (no project) writes NOTHING rather than inventing a location.
    //
    // Placed HERE rather than in [`resolve_settings`] for the reason `declare_project_state_dir`
    // above is: the write can fail, and this is the first point at which a subscriber exists to say
    // so through. That function runs before one does and returns everything it has to say as data.
    if let Some(Err(e)) = vike_boot::journal_boot_settings(
        state_dir().as_deref(),
        &policy,
        vike_buildinfo::VERSION,
        vike_model::now_ms(),
    ) {
        tracing::warn!("the boot anchor was not journalled: {e}");
    }

    // An earlier start's refusal note goes before anything here can refuse: from here every refusal only an operator
    // mends leaves its own (`refused::refused_start`, exit 78).
    refused::clear_refusal_note(state_dir().as_deref());
    // ⚠ WHICH PROFILE IS LIVE — since decision 0086 ("settings live only in the database") verdict
    // 1, the ACTIVE ROW IS THE ONLY SOURCE. [`load_daemon_profile`] carries the whole argument and
    // every refusal; an `Err` parks the daemon (exit 78), except NO ACTIVE ROW in a settings database
    // that exists: a fresh server, which starts EMPTY and restarts itself into its first profile
    // (the owner, 2026-11-16; `empty_node`'s module doc).
    let (store_profiles, active_daemon, profile) = match load_daemon_profile(&booted, &args) {
        Ok(loaded) => loaded,
        Err(ProfileRefusal::SetupNeeded(why)) => {
            return match empty_node::store_of(&booted) {
                Some(db) => empty_node::serve(&booted, &args, &stop, db),
                None => refused::refused_start(state_dir().as_deref(), &why),
            };
        }
        Err(refusal) => return refused::refused_start(state_dir().as_deref(), refusal.why()),
    };
    // An ACTIVE row of the retired `run` kind parks the daemon until it is folded (decision 0297).
    if let Err(why) = refuse_an_active_run_row(&store_profiles) {
        return refused::refused_start(state_dir().as_deref(), &why);
    }
    // Per-mount resolution (split-plane I10): the historical single-mount profile is ONE row
    // (`mount_rows` returns the profile itself), a `[[mounts]]` profile is N — and every row runs
    // the SAME lowering + resolve a single-mount profile always has, so the two spellings cannot
    // disagree about what one mount means.
    let multi = !profile.mounts.is_empty();
    // The user's folders still where they were before the move into `users/local/`: this build reads only
    // the home, so every mount would find no file. Parked with the `mv` of each, never moved here.
    if let Some(why) = crate::mount_factory::folders_before_the_move_refusal() {
        return refused::refused_start(state_dir().as_deref(), &why);
    }
    let strategies = crate::mount_factory::project_strategies_dir();
    let resolved =
        match resolve_mounts(&profile, multi, strategies.as_deref(), live_switch(settings)) {
            Ok(resolved) => resolved,
            Err(why) => return refused::refused_start(state_dir().as_deref(), &why),
        };
    // What each boot mount's forward run records (book chapter 22), as the start resolved it: the recorder
    // below opens the run when the mount shows live.
    for m in &resolved {
        let Some(file) = m.spec.strategy_file.as_ref() else { continue };
        forward_runs::note_mount(forward_runs::ForwardMountFacts {
            params: m.row.strategy.as_ref().map(|s| s.params.clone()).unwrap_or_default(),
            ..forward_runs::ForwardMountFacts::new(
                m.spec.controller_id.as_deref(),
                m.spec.venue.word(),
                &m.spec.symbol,
                m.spec.interval.word().as_str(),
                m.spec.account.as_ref(),
                file,
            )
        });
    }
    // The sandboxed mounts (`.rs` files), attached to the core's lane once it runs (below).
    let remotes: Vec<vike_tradehub_core::remote_strategy::RemoteHandle> =
        resolved.iter().filter_map(|m| m.remote.clone()).collect();
    // …and the `.rs` mounts the start did NOT build (the owner's ruling of 2026-11-14: the start never waits for a
    // build): each is deactivated `building <file>` and built on a thread of its own once the core runs (below).
    let awaited = awaited_builds::AwaitedMount::of_resolved(&resolved, multi);
    // …and the `[inputs]` rows the start could not judge while one builds: the last to open judges them.
    let inputs_awaited = awaited_builds::InputsAwaited::of_resolved(&profile.inputs, &resolved);
    let mount_builds = crate::config::MountBuilds::default();
    // A mount whose file the start refused stops alone (the owner's ruling of 2026-12-10): its row says why.
    awaited_builds::say_refused(&resolved, multi, &mount_builds);
    // Each sandboxed mount's process, read on its row and by the alert mount (decision 0281); a mount built later
    // is added by its build thread (`awaited_builds`).
    for remote in &remotes {
        mount_builds.set_sandbox(remote.mount_id(), crate::config::sandbox_reading(remote.clone()));
    }
    // The PRIMARY mount's identity — its config, the strategy name to echo and the params line to
    // echo. See [`primary_mount_identity`] for why the primary is a declared fact and not
    // `resolved[0]`.
    let (config, strategy_name, strategy_params) =
        primary_mount_identity(&profile, &resolved, multi);

    // The WAL's rows — `config.journal_dir` (the journal's switch and ONLY directory, decision
    // 0111 amended 2026-10-11) and `config.journal_snapshot_every` — resolved ONCE for the whole
    // process: the paper and live mounts' `CoreConfig::journal` and the tuning-without-a-row note
    // below all read it, and two resolutions could name two directories.
    let journal_rung = crate::profile_rows::JournalRung {
        dir: settings.config.journal_dir.clone(),
        snapshot_every: settings.config.journal_snapshot_every.map(u64::from),
    };
    let run_profile = match resolve_run_profile(&store_profiles, &journal_rung) {
        Ok(run_profile) => run_profile,
        Err(why) => return refused::refused_start(state_dir().as_deref(), &why),
    };
    // THE WAL, resolved ONCE from the two facts above: the directory row, tuned by the active run
    // row's `[sinks.journal]` when it carries one. The paper core takes THIS value (the live arm
    // computes the same function over the same two inputs).
    let journal = crate::profile_rows::journal_config_for(run_profile.as_ref(), &journal_rung);
    // THE BOOT RESTORE (decision 0127), ONCE, from the WAL resolved just above and BEFORE either
    // mount opens it: what the next core takes back from the journal (the order client id session, the books,
    // each engine's account state, the resting-order candidates), how deep that went, and — for a
    // torn or broken journal — the evidence copy or the move aside that has to happen while no
    // writer holds the directory. Both mounts below apply the SAME value (`RestoreReport::apply_to`).
    // Its replay core's scratch goes under `<settings>/state/restore-scratch` — NOT `<project>/tmp`,
    // which the unit's one `ReadWritePaths=` line does not grant (see [`restore_scratch_root`]); a
    // box with no resolved project falls back to the journal directory itself. The root is swept
    // ONCE here (the newest `DEFAULT_MAX_SCRATCH_ENTRIES` stay) for what a boot killed mid-restore
    // left behind — the replay's own `ScratchDir` removes everything a boot that returns made.
    // An `Err` is a journal the live core could not open either — refused here, by name, instead
    // of the core's `expect` panicking at the mount.
    let restore_scratch = restore_scratch_root(
        booted.state_dir.as_deref(),
        journal.as_ref().map(|j| j.dir.as_path()),
    );
    if booted.state_dir.is_some() {
        let swept = vike_paths::scratch::sweep(
            &restore_scratch,
            Some(vike_paths::scratch::DEFAULT_MAX_SCRATCH_ENTRIES),
        );
        if swept.removed > 0 || swept.failed > 0 {
            tracing::info!(
                "restore scratch {}: swept {} of {} abandoned entries ({} could not be removed)",
                restore_scratch.display(),
                swept.removed,
                swept.found,
                swept.failed
            );
        }
    }
    // This install's recorded order client id sessions go to the restore's replay cores too, so a report a crash cut
    // off on an id an OLDER session minted (one the readable journal no longer names) regenerates as ours.
    let recorded_sessions =
        live_runtime::recorded_order_client_id_sessions(booted.settings_dir.as_deref());
    let restored_at = vike_model::now_ms();
    let mut boot_restore =
        match vike_core::replay::restore_for_boot::<vike_order_sessions::OrderSessions>(
            journal.as_ref(),
            &restore_scratch,
            restored_at,
            &recorded_sessions,
        ) {
            Ok(restore) => restore,
            Err(e) => {
                tracing::error!("{e}");
                eprintln!("vike-tradehub: {e}");
                return ExitCode::FAILURE;
            }
        };
    // THE RESTORE WALK (R28–R30, decision 0127's amendment of 2026-12-09), before either arm takes the restore: each
    // restored stop arm walked over the datahub's stored bars from its journal clock to this restart (the downtime
    // included), so it rests where the backtest has it, or fires at the first live price when the window crossed it.
    // A tick-law arm walks from the first bar that opens at or after its clock (`live_runtime::restore_arm_ticks`).
    // Its notes join the line below.
    let walk_series = live_runtime::mount_series(&resolved);
    let walk_all = run_profile.as_ref().is_some_and(|p| p.guards.conditionals_on_ticks);
    let walk_accounts = live_runtime::read_account_directory();
    let walk_mounts: Vec<vike_model::accounts::account_keys::AccountRef> = resolved
        .iter()
        .map(|m| vike_model::accounts::account_keys::AccountRef {
            venue: m.spec.venue,
            label: m.spec.account.unwrap_or_default(),
        })
        .collect();
    boot_restore.walk_arms(
        restored_at,
        |row| live_runtime::restore_arm_ticks(row, walk_all, &walk_accounts, &walk_mounts),
        |venue, symbol, from_ms, to_ms| {
            live_runtime::restore_arm_bars(&walk_series, venue, symbol, from_ms, to_ms)
        },
    );
    // ONE line per boot when a journal is on (at the outcome's level), nothing when it is off.
    boot_restore.log_startup_line();
    // THIS INSTALL'S ORDER CLIENT ID SESSIONS (package 2's ownership check): the session the journal restored is
    // recorded in `vike.db` at the sequence it reached, and every session recorded there goes to the core of either
    // arm, so a late fill on an id a PAST session minted is reported as ours. Read before an arm consumes the restore.
    let order_client_id_past_sessions = live_runtime::order_client_id_sessions_at_boot(
        booted.settings_dir.as_deref(),
        boot_restore.order_client_id_session(),
    );
    // ...and the session the core of either arm mints under is recorded BEFORE it mints, so no id of it is ever
    // without its row (an id minted a moment before a crash is still ours after its journal is moved aside).
    let order_client_id_session_recorder =
        live_runtime::order_client_id_session_recorder(booted.settings_dir.as_deref());
    // The LATE-RETRY memory the control door consults (decision 0270, D7): the ids the journal says this node used
    // within 24 h before this boot, read-only for the process's life (the registries cover the ids it uses since).
    let boot_order_client_ids: std::sync::Arc<std::collections::HashSet<String>> =
        std::sync::Arc::new(
            boot_restore.recent_order_client_ids().iter().map(|(id, _)| id.to_string()).collect(),
        );
    let paper_risk_limits = match paper_risk_budget(&run_profile) {
        Ok(limits) => limits,
        Err(why) => return refused::refused_start(state_dir().as_deref(), &why),
    };

    // The LIVE master gate (safety gate #1) — the `flags.tradehub_live` row (resolved database >
    // default, inside the loader). OFF (the default, and the reading of an absent row) ⇒ the PAPER mount below,
    // byte-identical to the pre-live daemon: no assemble_runtime, no live feed, no creds. ON ⇒ the
    // credential-gated assemble_runtime core with the venue's live feed — real orders MAY be placed on any
    // venue whose creds are in the credential store.
    //
    // ⚠ Its `FLAG_REGISTRY` disposition is KEEP, and that argument survives the file layer intact:
    // a real-money arm must stay a deliberate decision. A file is not a weaker decision than an
    // exported variable — it is a REVIEWABLE one, which is the direction of travel — but the reason
    // the flag stays a flag is unchanged, and so is the one-line `warn!` on the arm below.
    // Believed only from settings that READ ([`live_switch`]; decision 0069's 2026-11-23 addendum).
    let live = live_switch(settings);
    if let Some(unread) = &settings.store_refusal {
        tracing::error!(
            "no demo or live account arms this run: {unread} Every limit would stand at its \
             compiled-in default (`policy.order_value_max`: no cap), so the live switch is \
             not believed from settings that did not read (decision 0069); a paper account still runs. \
             `vike-trader config check` names what is wrong; restart this daemon once it reads clean"
        );
    }
    // ⚠ THE ARMING OUTCOME, disclosed as ONE value rather than left to be inferred from three
    // separate lines. It is the value 0057's Phase 3 must preserve across a migration — the
    // OUTCOME, not the rows — and `crates/vike-tradehub/tests/daemon/profile_rows.rs` compares it
    // before and after for a the build runner pre-migration state. Emitting it here is what makes that
    // comparison a claim about production rather than about a test's own model.
    tracing::info!(
        outcome = ?crate::profile_rows::resolve_arming(live, run_profile.as_ref(), &profile),
        "the resolved ARMING OUTCOME — paper, live-refused, or live"
    );
    // The DISTINCT venues across the mount set, in mount order — one entry for a single-mount
    // profile. It is a LOG-LINE vec and nothing else: the two startup lines below render it as
    // "what did the operator ask for".
    //
    // ⚠ IT USED TO DRIVE THE B11 LOCK CLAIMS TOO, AND THAT WAS THE DEFECT. The lock is per venue
    // ACCOUNT and must cover what actually ARMS; this vec answers a different question, and the
    // measurement below is what it costs to confuse them. The claims moved to
    // [`live_runtime_with`]'s safety-gate-#6 block, over `vike_tradehub_core::armed_live_venues`.
    //
    // ⚠ THIS IS THE PROFILE'S SET, AND IT IS NOT WHAT THE READY BANNER MAY NAME. The two answer
    // different questions and neither contains the other: the profile decides which (venue,
    // symbol) pairs this daemon MOUNTS A STRATEGY ON, while `vike_tradehub_core::assemble_runtime` calls
    // `vike_tradehub_core::make_engine_with_legs` straight-line for every `wired_markets` row and arms a
    // REAL exec client wherever the credential store answers — credential presence is the whole
    // gate. MEASURED on the CI box, from one startup of the shipped daemon, two lines apart:
    //
    //   live_venues={"hyperliquid","deribit","okx","bybit","alpaca","aster","binance","ig","oanda"}
    //   {"kind":"ready","mode":"LIVE (venue=bybit)"}
    //
    // Nine live authenticated exec sessions; the banner named one, and NINE ACCOUNTS SAT BEHIND
    // ONE LOCK, because both were rendered from THIS vec. `mode` is now computed AFTER the mount
    // from the mount's own arming record (see its `let` below the mount arms) and the lock claims
    // are computed BEFORE it from the arming probe. This vec keeps the one job it is genuinely the
    // authority for: the "what did the operator ask for" half of the startup log lines.
    let mount_venues = distinct_mount_venues(&resolved);

    // The per-mount wire rows the `StrategyStatus` read verb answers with (split-plane B4 → I10:
    // that Vec was designed for exactly this), captured HERE as SEEDS and completed into rows
    // AFTER the mount. Two reasons it cannot simply be built here: both mount arms below MOVE
    // `resolved`, and each row's `live` is a per-VENUE ARMING FACT that does not exist until the
    // mount has run. See `wire_mounts` below the mount arms.
    let wire_mount_seeds = wire_mount_seeds_for(&resolved, multi, &strategy_name, &strategy_params);

    // ⚠ THE DOOR LISTENS BEFORE THE ENGINES START (2026-10-17: the v0.1.64 deploy). The mount below
    // starts every account's engine one after another, each as slow as its venue, and the observe /
    // control server needs the core that only exists after them — so a slow venue kept the port
    // closed and the deploy helper could not tell "still starting" from "dead". The LIVE arm now
    // opens the door here: the same listener, keys and handshake as the server that takes it over
    // after the mount, answering every authenticated peer, for ANY verb, with `starting: <progress>`
    // and nothing else — no snapshot, no command (`crate::server::starting`'s module doc). The paper
    // arm has no slow venue and keeps its listener where it was. The stdout `ready` line is still
    // printed by `spawn_stdin_control`, after the server took the listener over: an early port is not
    // a ready node, and nothing keyed on the port can say so.
    let door = hub_server::open_observe_door(
        settings.config.tradehub_addr.as_deref(),
        settings.flags.tradehub_control,
        settings.flags.tradehub_allow_public_bind || args.allow_public_bind,
        settings.config.tradehub_account_admin.as_deref(),
        booted.settings_dir.as_deref(),
        settings.config.datahub_advertise_addr.as_deref(),
        observer_stream(settings),
    );
    // Each step of the start also goes onto the protocol stream as `{"kind":"starting",...}`, where
    // the journal (and so the deploy helper) can see the start MOVING while no `ready` line exists.
    let start_progress = crate::server::starting::StartProgress::new().with_reporter(|detail| {
        let line = serde_json::json!({ "kind": "starting", "detail": detail });
        // A closed stdout has no reader to inform; never a panic from a boot thread.
        let _ = writeln!(std::io::stdout().lock(), "{line}");
    });
    let starting_door = door
        .as_ref()
        .filter(|_| live)
        .and_then(|door| door.answer_starting(start_progress.clone()));
    if starting_door.is_some() {
        start_progress.phase("starting the node");
    }
    // ⚠ THE START HEARTBEAT (2026-10-17: the v0.1.71 deploy rolled back). The progress lines above
    // are printed only when something CHANGES, and the deploy helper's health window moves only
    // when their count grows — so ONE account whose sidecar login hung for 70 s looked like a dead
    // daemon after 46 s of silence. While the start runs this repeats the line every
    // `START_HEARTBEAT` with `; waiting on <account> <N>s` appended, still `"kind":"starting"`.
    // The same arm as the door only (the paper arm starts at once); dropped once the real server
    // took the listener over, below.
    let start_heartbeat =
        starting_door.is_some().then(|| start_progress.heartbeat(START_HEARTBEAT));

    // Build the mount, uniformly reducing either arm to a live `CoreHandle` (+ the LIVE arm's extra
    // teardown handles). The PAPER arm stays behaviorally byte-identical to the pre-live daemon: the
    // returned handle's `fills` log is simply dropped (main never read it).
    // ⚠ No live-account lock is held here any more: the B11 sentinel `LIVE-<route key>.lock` is
    // claimed by the gatewayhub, which owns every venue client (wave 2, W11; see
    // `tradehub_cli/live_runtime.rs`'s module doc). The loop that stood here iterated
    // `mount_venues` — the RUN PROFILE's venues — and was moved into the live mount in 2026-08 for
    // the measured reason in the `mount_venues` comment above (nine live venues, one lock); it
    // left the process altogether with the venue clients.
    // The third element is the mount's ARMING RECORD — `vike_tradehub_core::assemble_runtime`'s own `live_venues`
    // set, into which `vike_tradehub_core::make_engine_with_legs` inserts a venue exactly when it
    // constructed a REAL exec client for it. It is the only value in this function that answers
    // "which venues' engines can send a real order" (over the gatewayhub, which signs it), and everything that REPORTS
    // paper-vs-live is derived from it below. The PAPER arm arms nothing, so its record is empty
    // by construction rather than by assertion.
    //
    // The fourth is every account the node knows and does NOT run, each with why (decision 0156):
    // the live arm's from `assemble_runtime` itself, the switch-off arm's from the `account` table (the
    // switch is a STOP for every demo/live account). The node publishes it with every frame.
    //
    // The fifth is the late-arm plan: `Some` only when a live mount left an account NOT RUNNING
    // for want of the gatewayhub (decision 0164, D7), and the thread it starts is the process's
    // way of arming that account when the gatewayhub comes up.
    //
    // The paper arm also says which venues it prices (`paper_priced`, published on the wire) and why a keyless one is
    // not (`paper_feeds_why`, the banner's `PRICE FEEDS UNAVAILABLE`): `paper_feeds.rs`'s module doc.
    // A sandboxed strategy's reply held for the core's lane is applied only while it is no older than the live
    // moment's wait (`config.bar_moment_timeout_ms`): said once, before either arm opens a `.rs` file.
    crate::config::use_held_reply_max_age(Duration::from_millis(
        MountConfigRows::from_config(&settings.config).moment_timeout_ms.unsigned_abs(),
    ));
    let mut paper_priced: Option<Vec<vike_model::Venue>> = None;
    let mut paper_feeds_why: Option<crate::feeds::FeedsDown> = None;
    let (handle, mut live_extras, live_venues, not_running, late_arm_plan): (
        CoreHandle,
        Option<StrategyLanesLiveTeardown>,
        std::collections::HashSet<vike_model::accounts::account_keys::AccountRef>,
        Vec<vike_execution::ArmingNotRunningView>,
        Option<crate::late_arm::LateArmPlan>,
    ) = if live {
        // Safety gate #5 (profile side): reject a (venue, symbol) that isn't a live-wired pair before
        // any core spawns, judged against the account rows (each default account states its symbol) and
        // the venues' kept instrument lists.
        let accounts = live_runtime::read_account_directory();
        let instruments =
            vike_paths::state_path::instruments_dir_beside(booted.settings_dir.as_deref());
        let kept = |venue: &str, symbol: &str| on_kept_list(instruments.as_deref(), venue, symbol);
        let live_box = crate::config::LiveBox { accounts: &accounts, kept: &kept };
        if let Err(e) = profile.validate_for_live(&live_box) {
            tracing::error!("the live gate is ON but the profile is not live-wireable: {e}");
            eprintln!("vike-tradehub: {e}");
            return refused::refused_start(
                booted.state_dir.as_deref(),
                &format!("the live gate is ON but the profile is not live-wireable: {e}"),
            );
        }
        // Safety gate #6's ANCHOR — the directory the live-account sentinels are claimed in. The
        // claims themselves are made inside [`live_runtime_with`], over the ARMED set and the
        // post-withhold account credentials (neither of which exists here); this site resolves the
        // directory and refuses when there is none.
        let Some(lock_dir) = booted.state_dir.as_deref() else {
            // No project resolved ⇒ no state dir to anchor the claim — and no credential store
            // either, so a live mount here was never going to trade. Refusing is strictly clearer
            // than failing later at the credential gate with the live flag on.
            tracing::error!(
                "refusing LIVE mount: no project settings dir resolved (the live-account lock and \
                 the credential store both live under <project>/settings)"
            );
            eprintln!("vike-tradehub: refusing LIVE mount: no project settings dir resolved");
            return ExitCode::from(vike_utility::cli::OPERATOR_NEEDED_EXIT);
        };
        tracing::warn!(
            venue = %mount_venues.join("+"),
            token = %config.symbol,
            interval = %config.interval,
            mounts = resolved.len(),
            strategy = %strategy_name,
            strategy_params = %strategy_params,
            "the live gate is ON (the `flags.tradehub_live` row) — mounting the \
             LIVE assemble_runtime core; real orders MAY be placed on any venue with creds in the \
             credential store and an ACTIVE account row (each account's network is its own \
             tier: `live` means mainnet)"
        );
        // `live_runtime` threads the profile's `[risk]` straight into `vike_tradehub_core::make_engine` for
        // every wired market, which judges it under the grid source of each mounted ACCOUNT's tier
        // (decision 0156 item 7): a `paper` account takes the profile's instrument fields, a
        // `demo`/`live` account refuses them at its merge, naming them. A run profile states no
        // tier, so there is no profile-level check left to make here: the "not live-mode" refusal
        // that stood here went with `mode`.
        let live_risk_profile = run_profile.as_ref().map(|p| p.risk.clone());
        match live_runtime(
            resolved,
            live_risk_profile,
            run_profile.clone(),
            &policy,
            settings.flags,
            lock_dir,
            // `config.instance_origin` — the daemon's own origin claim, threaded to the core's
            // order client id generator so a second deployment on this venue account is recognisable.
            settings.config.instance_origin.clone(),
            &journal_rung,
            // The ONE boot restore (above): applied to this core's `CoreConfig` inside.
            boot_restore,
            // The trading-mount batch's `config.*` rows, resolved here and handed down: the live
            // mount reads no setting of its own.
            MountConfigRows::from_config(&settings.config),
            // Where the gatewayhub is and how long this start waits for it (decision 0164, D7).
            GatewayDial::from_config(&settings.config, settings::credential_store())
                .with_progress(start_progress.clone())
                .with_stop(stop.flag())
                .with_running_program(),
            order_client_id_past_sessions,
            order_client_id_session_recorder,
        ) {
            Ok((handle, teardown, live_venues, late_arm_plan, not_running)) => {
                (handle, Some(teardown), live_venues, not_running, late_arm_plan)
            }
            Err(e) => {
                tracing::error!("live start failed: {}", e.why);
                eprintln!("vike-tradehub: live start failed: {}", e.why);
                // A refusal only an operator mends (a refused configuration, a CAP) parks the daemon (exit 78);
                // any other failure keeps the restart.
                if e.operator_needed {
                    return refused::refused_start(Some(lock_dir), &e.why);
                }
                return ExitCode::FAILURE;
            }
        }
    } else {
        if let Err(why) = refuse_data_only_on_paper(&resolved) {
            return refused::refused_start(state_dir().as_deref(), &why);
        }
        // THE SWITCH IS A STOP (decision 0156 item 4): a mount on a `demo`/`live` account — or on
        // one the table does not run — starts halted on that account's placeholder (decision 0305's
        // ruling 3); the paper simulator runs a `paper` account and stands in for no other. The
        // `account` table is read through the boot's credential-store handle, as the live arm reads
        // it; no credential is read.
        let paper_accounts = paper_arm_accounts(
            &resolved,
            vike_secrets::account_directory::AccountDirectory::read(
                settings::credential_store().accounts(),
                settings::credential_store().account_keys(),
                // The paper decision reads the account ROWS only: an empty book, so no credential
                // VALUE is read here.
                Ok::<_, String>(vike_secrets::account_credentials::CredentialRegistry::new()),
            ),
            settings.store_refusal.as_deref(),
        );
        let not_running = paper_accounts.not_running.clone();
        // One paper account, one set of costs and one maker law (decision 0327): every mount here that runs is on a
        // paper book, priced by its strategy's costs (`MountPlacement::costs`) and filling a tagged limit by its file's
        // word unless the run part states `[exchange.quotes]`, and mounts sharing an account must agree.
        let runs = |account: vike_model::accounts::account_keys::AccountRef| {
            !not_running.iter().any(|nr| nr.account_key() == Some(account))
        };
        let quotes_stated = run_profile.as_ref().is_some_and(|p| p.exchange.quotes.is_some());
        if let Err(why) = profile::paper_account_terms(&resolved, runs, quotes_stated) {
            eprintln!("{why}");
            return refused::refused_start(state_dir().as_deref(), &why);
        }
        announce_paper_start(
            &mount_venues,
            &config,
            &resolved,
            &strategy_name,
            &strategy_params,
            &profile,
        );
        let configs: Vec<MountPlacement> = resolved.iter().map(|m| m.spec.clone()).collect();
        let handle = start_paper(
            resolved,
            multi,
            paper_risk_limits,
            paper_accounts,
            settings,
            journal.clone(),
            boot_restore,
            run_profile.as_ref(),
            order_client_id_past_sessions,
            order_client_id_session_recorder,
        );
        // The KEYLESS venues' live prices (the owner's yes of 2026-11-16, `paper_feeds.rs`'s module doc): wired
        // once the core runs and the runtime mounts were replayed into it, so no market message folds ahead of them.
        let wired = paper_feeds::wire_paper_feeds(
            &configs,
            &handle,
            &live_runtime::production_feed_ctors(Some(stop.flag())),
        );
        announce_unpriced_mounts(&configs, &wired.priced);
        paper_priced = Some(wired.priced);
        paper_feeds_why = wired.unavailable;
        let teardown = (!wired.feeds.is_empty()).then(|| StrategyLanesLiveTeardown {
            feeds: wired.feeds,
            // No live-event forwarder runs on this arm: the flag is raised at the stop and read by nothing.
            forwarder_stop: Arc::new(AtomicBool::new(false)),
            post_feeds: None,
            reconcile_driver: None,
            symbol_sources: Default::default(),
            follow: None,
            late_feeds: None,
        });
        // No live client is constructed on this arm — no venue, no credential, no exception — so
        // the arming record is EMPTY, and every paper-vs-live report derived from it below reads
        // paper without a second boolean having to agree with this one.
        (handle, teardown, std::collections::HashSet::new(), not_running, None)
    };
    // A sandboxed mount's replies (its orders) wait for the core's lane: hand it over now the core runs.
    for remote in &remotes {
        remote.attach(handle.event_sender());
    }
    // The `.rs` mounts waiting for their build: each is built and started on its own thread, and mounts BY
    // ITSELF when that answers. Nothing here waits for it, so the ready line below never does. Once built, each meets
    // what the start would have judged and declared at its assembly: its legs are admitted into their engines through
    // the door's source (the trade leases; none on the paper arm), and the `[inputs]` rows are judged.
    let legs = live_extras
        .as_ref()
        .and_then(|t| t.symbol_sources.admitter.clone())
        .map(|facts| awaited_builds::LegAdmitter::new(facts, &handle));
    let late = awaited_builds::LateStart { legs, inputs: inputs_awaited };
    awaited_builds::start(awaited, &handle.event_sender(), &mount_builds, &stop.flag(), &late);

    // ⚠ THE PAPER-VS-LIVE BANNER names the set that is ACTUALLY ARMED — never the set the profile
    // mounts; [`ready_banner`] carries the argument and the measured the CI box startup it replaces. The
    // same arming record decides each wire row's `live`, so the banner and the `StrategyStatus`
    // verb cannot disagree about one startup.
    let (mode, wire_mounts) = ready_banner(live, &live_venues, wire_mount_seeds);
    // A start that is up but has no prices says so in the banner too (`PRICE FEEDS UNAVAILABLE: ...`).
    let mode = feeds_unavailable_mode(
        mode,
        late_arm_plan
            .as_ref()
            .and_then(|plan| plan.feeds_why.as_ref())
            .or(paper_feeds_why.as_ref()),
    );
    // ...and a mount whose account does not run starts HALTED, which the banner says too (`STRATEGY MOUNT(S) HALTED`).
    let mode = halted_mounts_mode(mode, &wire_mounts, &not_running);

    // ⚠ TOMBSTONE — the journal MATERIALIZER (unified-journaling #2: WAL fills/orders copied
    // off-path into the `kind=exec_fill`/`kind=execution_order` store series) was spawned here, behind
    // the `materialize` feature, until #2093 deleted both on 2026-09-22 (docs/decisions/0084). The
    // WAL is still written, and `tearsheet --journal DIR` reads it directly. Six lines of its
    // comment outlived the code here, cut off mid-sentence, until 2026-09-28.

    // ⚠ THE FIRST POINT WHERE A LATCHED SIGNAL CAN BE ACTED ON. `install_handlers` is the first
    // statement of `main`, so a SIGTERM arriving during startup is RECORDED from the very beginning —
    // but recording is not acting, and everything above this line is the widest part of a LIVE
    // startup: one blocking `AdapterStart` per account, each waiting on the venue's handshake at the
    // gatewayhub, and the instrument pre-fetches. Without this check the daemon would finish mounting every venue, wire the feeds and
    // let the maker start quoting before `stop.wait()` far below ever looked at the flag — and the
    // unit's `TimeoutStopSec=` is counted from the signal, not from here, so a slow mount could be
    // SIGKILLed with MORE venue state alive than the pre-handler build would have had at the same
    // instant.
    //
    // Falling through rather than exiting here is deliberate: the mount above may already hold
    // resting orders at a venue, and the cancel sweep lives in the teardown far below. This is the
    // earliest line at which that is true, which is why the check sits here and not higher.
    //
    // What this does NOT do is skip the wiring between here and `stop.wait()` — the observe server,
    // the optional alert mount, the summary and stdio threads. Those are local and
    // cheap, unlike the venue mount above, and `StopSignal::wait` tests the flag BEFORE it sleeps, so
    // once they are up the daemon goes straight into teardown without ever quoting.
    if stop.is_requested() {
        tracing::warn!(
            "stop requested during startup — mount completed, going straight to teardown without trading"
        );
    }

    // Optional authenticated, READ-ONLY observe server (PR-11). OFF by default — no address ⇒ NOT
    // started, so this is byte-identical to the pure-stdio PR-9 daemon. When set, a laptop watches
    // this live node's snapshots over an SSH tunnel. It NEVER touches the core fold: the publisher
    // reads only the arc-swap snapshot cell (the p99 latency gate is the merge condition). Held for
    // the bounded teardown below.
    //
    // BOTH inputs are settings rows — `config.tradehub_addr` and `flags.tradehub_control`. They
    // arrive as PARAMETERS rather than being read inside the function so this call site is the one
    // place that decides whether a remote order-write surface opens, and so that decision is
    // visible in a diff. The public-bind consent is the row ORed with `--allow-public-bind`, the
    // argument a bridge-network container's operator passes (see [`Args::allow_public_bind`]).
    // The open trade leases the control door asks about a new symbol (decision 0173), read BEFORE the
    // teardown slot below consumes `live_extras`.
    let symbol_sources = live_extras.as_ref().map(|t| t.symbol_sources.clone()).unwrap_or_default();
    let mut identity =
        node_identity(settings, &active_daemon, &strategy_name, &strategy_params, live);
    // What a paper-only node prices is a per-venue fact (`None` on the live arm, which prices what it arms).
    identity.priced_venues =
        paper_priced.map(|venues| venues.into_iter().map(vike_model::Named::Known).collect());
    // THE EXECUTION STREAM (package 2): every execution the OMS journals, sent to the datahub on its own thread from
    // what the journal made durable, on either arm. The core never names it, and it is no part of the start: a
    // datahub that is down only grows its lag. Joined as a bounded task at the stop.
    let execution_stream = live_runtime::start_execution_stream(
        &handle,
        journal.as_ref().map(|j| j.dir.as_path()),
        &identity.name,
        booted.settings_dir.clone(),
        stop.flag(),
    );
    // THE JOURNAL ARCHIVE (decision 0304): the segments the newest durable `Snapshot` superseded move out of the live
    // journal directory, on their own thread from the journal's files, its first pass now (the boot prunes nothing).
    // Joined as a bounded task at the stop.
    let journal_archive = live_runtime::start_journal_archive(
        &handle,
        journal.as_ref().map(|j| j.dir.as_path()),
        &settings.config,
        stop.flag(),
    );
    // The HOT-APPLY seam (REQ-7 v2): the server end goes into `SettingsShowSource.hot` below;
    // the ticker end is moved onto the summary thread, which drains it on every wake — so every
    // runtime apply executes on that ONE existing off-fold thread, never on a connection thread.
    let (hot_handle, hot_ticker) = hot_reload::hot_apply_channel();
    // The core is up: the start is over, so its heartbeat stops with it.
    drop(start_heartbeat);
    // The door stops answering `starting` and the server takes its listener over.
    // The decisions that open a remote order-write surface (the address, the control gate, the
    // public-bind consent, the account-admin declaration, the advertisement) were all taken at
    // `open_observe_door` above, from the same rows, as PARAMETERS.
    let observe =
        door.and_then(|door| door.stop_answering_starting(starting_door)).and_then(|door| {
            hub_server::start_observe_server(
                door,
                &handle,
                identity,
                wire_mounts,
                // The accounts this node does NOT run, each with why (decision 0156): published with
                // every frame, and read by the control edge so a command addressed to one is refused
                // with it.
                not_running.clone(),
                // The REQ-7 settings source, built HERE because this binary owns both of its facts:
                // the settings DIRECTORY the one boot walk resolved (so the wire can never describe a
                // different project than the one that is running), and the hot-apply seam — whose
                // `Some` is what makes `restart_required: false` REACHABLE at all: the write arm
                // consults it only for a key the classification calls hot-safe, and waits for the
                // summary tick's verdict before answering.
                server::settings::SettingsShowSource {
                    settings_dir: booted.settings_dir.clone(),
                    hot: Some(hot_handle),
                    // Every key this node is asked to write goes to the gatewayhub, which opens `keys.db` (row 1.3).
                    key_writer: Some(
                        GatewayDial::from_config(&settings.config, settings::credential_store())
                            .link,
                    ),
                    // Every accepted write of the command table is recorded beside `settings/` (row 11.1).
                    activity: server::settings::SettingsShowSource::activity_beside(
                        booted.settings_dir.as_deref(),
                    ),
                },
                // Where a symbol the engines were not started on is looked up (decision 0173): the live
                // mount's open trade leases; none on a mount with no lease to ask.
                symbol_sources.clone(),
                // The directory BOTH mount arms give `CoreConfig::state_dir`, where the core records its runtime mounts.
                strategy_state_dir(),
                boot_order_client_ids,
                mount_builds.clone(),
            )
        });

    // THE ACCOUNT WATCHER (decision 0169, slice S1): from here an account whose `active` flag is set while
    // this node runs STARTS in it. Spawned AFTER the observe server because it keeps the published NOT
    // RUNNING list current; `None` where nothing follows the rows (a paper mount, an in-process backend).
    let account_follow = live_extras
        .as_mut()
        .and_then(|teardown| teardown.follow.take())
        .and_then(|parts| crate::account_follow::spawn(parts, observe.clone(), stop.flag()));

    // The HEADLESS alerting mount — the whole point of running alerts on a daemon rather than in a
    // GUI that dies with its window. `None` unless a rules file with ≥1 ENABLED rule exists, and
    // `None` means NOTHING is built (no engine, no sink, no webhook target resolved), so the
    // summary thread below is byte-identical to the pre-alerting daemon. The engine carries the
    // per-rule edge/latch/cooldown state and is MUTATED (off-fold) on each tick after the move into
    // that thread — which happens in [`spawn_summary_thread`], so the `mut` is on its parameter.
    // A `Price` rule's pair is priced through the control door's own source too (the last trade print, then the
    // quote's side, where the core holds no bar series of it; its `1m` bars opened where its venue serves them).
    // A `ModelDrift` rule is measured on the drift watch's own thread (book W9), its readings drained on the tick.
    let alerts = maybe_mount_alerts().map(|m| {
        let m = m
            .with_prices(symbol_sources.admitter.clone())
            .with_order_sessions(Arc::clone(handle.order_sessions()));
        let readings = drift_watch::start(m.rules(), stop.flag());
        m.with_drift_readings(readings)
    });
    // Every frame says how many alerts failed every ask (`trade health`'s `alerts-unsent` row).
    if let (Some(publisher), Some(mount)) = (&observe, &alerts) {
        publisher.count_alert_deliveries(mount.deliveries_failed());
    }

    // THE FORWARD-RUN RECORDER (book chapter 22): every strategy-file mount recorded as a `forward` run, off the
    // fold on its own thread; ON unless the `flags.record_forward_runs` row says `false` (the owner's ruling of
    // 2026-11-17). Not joined at the teardown: a stop ends no forward test, so the thread just dies with us.
    let _forward_runs = forward_runs::start(
        settings.flags.record_forward_runs,
        // The optional writers' free-space floor (`config.optional_writes_min_free_mib`): no forward run fills
        // the disk this node's journal shares.
        vike_boot::disk_floor::DiskFloor::of(&settings.config),
        || forward_runs::live_mounts_of(&handle),
        stop.flag(),
    );

    // Periodic snapshot SUMMARY to stdout (the protocol/result surface). A LOSSY reader off the
    // arc-swap cell (`snapshot_cell`) — it never touches the core fold; its own thread so the stdin
    // control loop can block on the main thread. Sleeps in small increments so `stop` is prompt.
    // It is ALSO the alerting engine's one input tick (see `maybe_mount_alerts`): the engine is
    // MOVED onto this thread, so every rule evaluation happens off-fold, on the same lossy read the
    // summary line already does — never inside the core.
    // The journal's size and growth watch rides the same tick (`crate::journal_watch`), over the one
    // directory the core writes; no journal row, nothing to watch.
    let journal_watch = journal_rung.dir.clone().map(|dir| {
        crate::journal_watch::JournalWatch::new(
            dir,
            settings.config.journal_size_alert_mib,
            settings.config.journal_growth_alert_mib_per_hour,
        )
    });
    // Every frame carries its last measure (`trade health`'s `journal-size` row).
    if let (Some(publisher), Some(watch)) = (&observe, &journal_watch) {
        publisher.show_journal(watch.reading());
    }
    let (summary_stop, summary_handle) = spawn_summary_thread(
        &handle,
        &config,
        &profile,
        log_reload,
        &booted,
        hot_ticker,
        alerts,
        observe.clone(),
        journal_watch,
        mount_builds.clone(),
    );

    // stdio control on its OWN thread — it used to own the MAIN thread and block it inside
    // `stdin.lock().lines()`. That is not tidiness: a POSIX signal does not break a blocking read
    // out of the kernel (signal-hook registers with `SA_RESTART`, and std retries `EINTR`
    // regardless), so a main thread parked in a stdin read would never look at the stop flag. The
    // thread that must observe the flag has to be free to look.
    spawn_stdin_control(&handle, config.symbol.clone(), mode.clone(), stop.flag(), observe.clone());

    // The LATE ARM (decision 0164, D7; H1): when a live mount left an account NOT RUNNING for want
    // of the gatewayhub, a named thread polls it and, when it answers, raises THIS stop flag so the
    // graceful teardown below runs and the process exits `PLANNED_RESTART_EXIT` (75), non-zero, for the
    // supervisor to restart it armed. `None` on every start where nothing waits.
    let late_arm =
        late_arm_plan.and_then(|plan| crate::late_arm::spawn(plan, process_started, stop.flag()));
    // THE DEAD-CORE WATCH: a core thread that ends while nothing asked it to raises this stop flag, and the
    // process exits `CORE_DIED_EXIT` below for the supervisor to restart it (`lifecycle::spawn_core_watch`).
    let core_sink = handle.command_sink();
    let core_died = lifecycle::spawn_core_watch(move || core_sink.is_alive(), stop.flag());

    // …and this is where a headless daemon spends its life. It replaces `loop { thread::park(); }`,
    // under which EVERYTHING below this line — the resting-order cancel sweep, the strategy-state
    // save, the terminal journal snapshot, the feed quiesce, the bounded core join — was written,
    // correct, tested, and unreachable from the only stop a systemd box has. A non-tty EOF still
    // does NOT stop the daemon: the control thread logs and exits, this wait continues, and the
    // daemon keeps trading headless exactly as it did under the park.
    //
    // While it waits, this thread — the one that owns the core's handle and the feed list the teardown releases —
    // lets a price feed the start held back join the running node (decision 0314, `crate::late_feeds`): it is the
    // one place a feed can be wired after the start, so no restart is ordered for one.
    if let Some(mut late) = live_extras.as_mut().and_then(|teardown| teardown.late_feeds.take()) {
        while !stop.is_requested() && !late.is_idle() {
            if let Some(teardown) = live_extras.as_mut() {
                late.service(&handle, &mut teardown.feeds);
            }
            std::thread::sleep(LATE_FEEDS_POLL);
        }
    }
    stop.wait();

    // The teardown budget — the profile's `[daemon] shutdown_deadline_ms`, which the shipped unit's
    // `TimeoutStopSec=` is sized above. Resolved BEFORE the claim below because the losing arm needs
    // the same number: a loser that waited on a different budget than the winner runs on is a second
    // number to keep in step, and the unit was only ever sized against one.
    let deadline = profile.shutdown_deadline();

    // Claim the teardown — exactly once, however many triggers arrived (a typed `shutdown` and a
    // `systemctl stop` genuinely can land together). One claim site today, so this cannot lose; it
    // is here so a future second stop route cannot quietly become a second teardown, i.e. a second
    // cancel sweep against a book that is already closing. `vike_boot::stop`'s tests prove the claim
    // is exactly-once under concurrency.
    if !stop.begin_teardown() {
        // ⚠ It must WAIT here, and it must not return early. Returning from `main` TERMINATES THE
        // PROCESS — so a guard whose job is to stop a second teardown would instead be killing the
        // FIRST one at an arbitrary instruction: a cancel sweep abandoned halfway, with some of the
        // book cancelled and the rest still resting at the venue. That is worse than the duplicate
        // it prevents. Bounded by the same deadline the winner's own teardown runs under, because a
        // wedged winner must not hold the process open past `TimeoutStopSec=`, where SIGKILL is
        // waiting regardless.
        tracing::warn!("teardown already claimed — waiting for it, not running it twice");
        if !stop.await_teardown(deadline) {
            tracing::error!(
                ?deadline,
                "the running teardown outran its own budget — exiting anyway, because SIGKILL is \
                 already due; resting orders may not all have been cancelled"
            );
        }
        return ExitCode::SUCCESS;
    }

    // Bounded, graceful teardown — the EXACT window-close primitive the desktop uses. There are no
    // venue feeds to fan out on a paper mount, so `tasks` is empty and `shutdown_and_join` is the
    // sequential tail, hard-capped by the profile's deadline so a wedged join can never hang exit.
    // Raise the summary thread's stop flag HERE — as early as possible, so it has the whole
    // teardown to notice — but do NOT join it here. The join is a BOUNDED TASK below.
    //
    // ⚠ It used to be `summary_stop.store(true); let _ = summary_handle.join();` on this line, and
    // the claim that made that safe — "it sleeps in <=100 ms slices, so it is bounded by that" —
    // was FALSE. The same thread body also runs `AlertMount::on_snapshot` INLINE, whose production
    // sink is a `WebhookSink<UreqTransport>` built with `timeout_global(10s)`
    // (`crates/vike-alerting/src/delivery/webhook.rs`'s `UreqTransport::new`). A stop landing while an
    // alert is being delivered therefore paid up to 10 s per sink, on a join with NO timeout,
    // entirely OUTSIDE `run_with_deadline` — against a `TimeoutStopSec=10` in both shipped units.
    // One in-flight alert webhook was enough to lose the SIGKILL race, and
    // `the_default_shutdown_deadline_fits_inside_the_units_stop_timeout` was comparing two numbers
    // while excluding the step that blew the sum. Each webhook target now has its own delivery thread
    // (`crate::alerts::maybe_mount`), so the summary thread only enqueues; at its end it stops those
    // threads against `crate::alerts::DELIVERY_STOP_BUDGET`, inside this bounded join.
    summary_stop.store(true, Ordering::Relaxed);
    // Stop the observe publisher: its poll thread ends and every subscriber mailbox closes, so the
    // per-connection writer threads wake and exit. The accept-loop thread is DETACHED (like
    // vike-datahub) and reaped at process exit — a client parked in a full-buffer `write_all` is that
    // connection's own thread, isolated from this teardown.
    if let Some(p) = &observe {
        p.shutdown();
    }
    // In the LIVE arm, quiesce the live-event forwarder BEFORE the core shutdown (load-bearing
    // ordering — a live user-data pump can otherwise wedge the core join; see `crates/vike-tradehub-core/src/node.rs`'s
    // forwarder teardown-safety note), and fan the venue-feed teardown out as a bounded task (mirrors
    // the desktop's `feed_tasks`: `|mut f| Box::new(move || f.shutdown())`). The PAPER arm has NO
    // feeds, so `tasks` is empty and `shutdown_and_join` is the sole sequential tail —
    // byte-identical to the pre-live daemon.
    // The reconcile driver (LIVE mounts only; `None` on the paper mount AND on any live run the
    // operator refused with `flags.reconcile_off`) rides the SEQUENTIAL tail below, not a parallel
    // task.
    //
    // ONE bounded task PER venue feed (split-plane I10): `run_with_deadline` fans the tasks out as
    // parallel threads and joins them ALL before the sequential tail, so every mounted venue's
    // feed quiesces inside the ONE `[daemon] shutdown_deadline_ms` budget and a wedged venue
    // cannot serialize its siblings. A single-mount daemon builds exactly one task — the pre-I10
    // shape. `post_feeds` (the recorder's bounded flush) moves into the sequential TAIL, which
    // starts only after every feed task has joined — the same feeds → recorder → core order as
    // before, now stated by `run_with_deadline`'s own task/tail contract instead of by one
    // closure's statement order.
    //
    // `mut` is unconditional now: the summary-thread join below is pushed on every build, feature
    // or not.
    let (mut tasks, post_feeds, reconcile_driver): (
        Vec<Box<dyn FnOnce() + Send + 'static>>,
        StrategyLanesPost,
        _,
    ) = match live_extras {
        Some(StrategyLanesLiveTeardown {
            feeds,
            forwarder_stop,
            post_feeds,
            reconcile_driver,
            symbol_sources: _,
            follow: _,
            late_feeds: _,
        }) => {
            forwarder_stop.store(true, Ordering::Relaxed);
            let tasks: Vec<Box<dyn FnOnce() + Send + 'static>> = feeds
                .into_iter()
                .map(|mut f| Box::new(move || f.shutdown()) as Box<dyn FnOnce() + Send + 'static>)
                .collect();
            (tasks, post_feeds, reconcile_driver)
        }
        None => (Vec::new(), None, None),
    };
    // Join the account watcher as a BOUNDED task: it may be inside a venue handshake when the stop comes, and
    // it holds the core's own ingest lane, so it must be gone before the core is stopped (the tasks all join
    // before the sequential tail that stops the core).
    if let Some(follow) = account_follow {
        tasks.push(Box::new(move || follow.join()));
    }
    // Join the execution stream as a BOUNDED task: the stop flag it watches is raised, and its final send is bounded
    // (`crate::execution_stream::ExecutionStreamTimings::final_send`); a dial in flight is the hard cap's.
    if let Some(publisher) = execution_stream {
        tasks.push(Box::new(move || publisher.join()));
    }
    // The journal archive the same way: its flag is the same stop, and a pass in flight is the hard cap's.
    if let Some(archiver) = journal_archive {
        tasks.push(Box::new(move || archiver.join()));
    }
    // Join the summary thread as a BOUNDED task: it can be parked in a call it did not choose the
    // length of. Its flag was raised above, so in the ordinary case this task completes after its
    // last step and the alert delivery stop (`crate::alerts::DELIVERY_STOP_BUDGET`); anything longer
    // is hard-capped by the same deadline as everything else instead of adding to a 10 s
    // `TimeoutStopSec=`. As a task it is also COUNTED, so a stop it does
    // delay is reported as `1 task(s) still in flight` rather than as the `0` that made this class
    // of straggler undiagnosable.
    tasks.push(Box::new(move || {
        // A `join` Err is a summary-thread panic its hook already reported; teardown goes on.
        let _ = summary_handle.join();
    }));
    let join_core = move || {
        core_teardown_tail(post_feeds, reconcile_driver, move || {
            handle.shutdown_and_join();
        })
    };
    let teardown_started = std::time::Instant::now();
    let outcome = run_with_deadline(tasks, Box::new(join_core), deadline);
    let teardown_took = teardown_started.elapsed();
    // A journal still draining at the cap (a stalled filesystem) gets the unit's spare window first: its held stages'
    // holder dies with a whole-unit stop (journal fix C's second PR, `lifecycle::wait_for_stopping_journals`).
    if !matches!(outcome, vike_boot::shutdown::ShutdownOutcome::Graceful) {
        wait_for_stopping_journals(JOURNAL_STOP_GRACE);
    }
    // Release any loser of the claim above (`vike_boot::stop`'s module doc). Announced on BOTH
    // outcomes: a hard-capped teardown has finished WAITING, which is the only thing a loser can act
    // on, and leaving it parked past this point would add one bound to another.
    stop.finish_teardown();
    let graceful = matches!(outcome, vike_boot::shutdown::ShutdownOutcome::Graceful);
    let code = report_teardown(outcome, teardown_took, deadline);
    // A dead core is a failure whatever the teardown did: the supervisor restarts the process and the journal
    // restores the core (`vike_utility::cli::CORE_DIED_EXIT`; the late arm cannot have claimed this stop).
    if core_died.load(Ordering::SeqCst) {
        return ExitCode::from(vike_utility::cli::CORE_DIED_EXIT);
    }
    // A stop the late arm raised is NOT an operator's stop: the supervisor must restart this process
    // (the gatewayhub is back, and the accounts that waited for it arm at the next start), so it
    // exits non-zero where every other graceful stop exits 0. A teardown that did not complete keeps
    // its own status (`crate::late_arm::exit_status`).
    let fired = late_arm.is_some_and(|h| h.fired.load(Ordering::SeqCst));
    if let Some(late) = crate::late_arm::exit_status(fired, graceful) {
        return ExitCode::from(late);
    }
    code
}

/// How long the stop waits, AFTER the core has stopped, for the reconcile driver to finish a venue call it
/// was inside when the stop came. The core's lease detach fails the call's wait at once, so this is rarely
/// spent; it is a bound, not a policy.
const RECONCILE_DRIVER_JOIN_BOUND: Duration = Duration::from_secs(1);

/// How often the main thread looks at the late feeds while it waits for the stop (`crate::late_feeds`, decision
/// 0314): the stop is seen within one look, and a `live` Hyperliquid start's move of the feed within one too.
const LATE_FEEDS_POLL: Duration = Duration::from_millis(250);

/// How often a start still in progress repeats its `{"kind":"starting",...}` line. The deploy
/// helper moves its health deadline 45 s past the latest such line, so this must stay well under
/// that (10 s leaves three missed beats of slack); the format is the helper's and the n066
/// scripts', never this constant's to change.
const START_HEARTBEAT: Duration = Duration::from_secs(10);

/// The sequential tail of the stop: the recorder's bounded flush, then the reconcile driver and the core.
///
/// feeds → recorder → core: the recorder's flush runs FIRST (the caller starts this tail only after every
/// feed task has joined), so no in-flight tick is dropped.
///
/// ⚠ **The core stops BEFORE the reconcile driver is joined.** The core's own teardown runs the
/// `cancel_orders_on_shutdown` sweep and hands the cancels to the gatewayhub lease, and the whole tail
/// rides inside the shutdown deadline's hard cap. The driver used to be joined first with no bound, so
/// a reconcile fetch in flight at the signal (a slow venue call, a 30 s handshake, the hop's stall
/// bound) could eat the deadline and the process exited with the book resting and the sweep never
/// run. Now the driver is only TOLD to stop (no new pass or leg starts), the core tears down (its lease
/// detach also fails any fetch wait at once), and the driver is joined last, with a bound. It holds only a
/// WEAK core-ingest sender, so it cannot wedge the core join. `reconcile_driver` is `None` on the paper
/// mount AND on any live run the operator refused with `flags.reconcile_off`.
fn core_teardown_tail(
    post_feeds: StrategyLanesPost,
    reconcile_driver: Option<vike_tradehub_core::ReconcileDriver>,
    shutdown_core: impl FnOnce(),
) {
    if let Some(f) = post_feeds {
        f();
    }
    if let Some(driver) = &reconcile_driver {
        driver.begin_shutdown();
    }
    shutdown_core();
    if let Some(driver) = reconcile_driver
        && !driver.shutdown_within(RECONCILE_DRIVER_JOIN_BOUND)
    {
        tracing::warn!(
            "the reconcile driver is still inside a venue call after the core stopped; abandoning it \
             (it holds no core sender and ends when the call returns)"
        );
    }
}

/// **Paper-mount phase — build and spawn the PAPER core** (the production runtime over the paper
/// exchange), send it the run profile's starting trading state, then replay the runtime-mount
/// topology sidecar through it. Every input is a fact the caller resolved once: this function
/// reads no settings of its own.
///
/// `run_profile` is the active `run` row (or none); the paper arm consumes its `[risk]` through
/// `paper_risk_limits` and, beyond that, ONLY `guards.initial_trading_state` and `sinks.forecasts` — the rest
/// of `[guards]`/`[sinks]` is the live arm's (`vike_tradehub_core::apply_guards_and_sinks`).
///
/// Formerly `mount_paper`, renamed in the shape-and-names change (decision 0166).
fn start_paper(
    mut resolved: Vec<MountResolved>,
    multi: bool,
    paper_risk_limits: vike_model::RiskLimits,
    paper_accounts: paper::PaperArmAccounts,
    settings: &vike_config::Settings,
    journal: Option<vike_core::JournalConfig>,
    boot_restore: vike_core::replay::RestoreReport,
    run_profile: Option<&vike_config::ProfileRun>,
    order_client_id_past_sessions: Vec<(String, u64)>,
    order_client_id_session_recorder: Option<vike_core::OrderClientIdSessionRecorder>,
) -> CoreHandle {
    // The trading state each engine the journal restores comes back in — read BEFORE `opts` takes
    // the restore: a profile's `guards.initial_trading_state` is never sent over a STRICTER
    // restored state (`vike_tradehub_core::send_initial_trading_state`).
    let restored_trading_states =
        vike_tradehub_core::restored_trading_states(boot_restore.restored_engines());
    // A mount's INPUTS (decision 0271), read from the datahub by the live arm's own opener, through the
    // profile's `[inputs]` (every lowered row carries it), and a lane input read again on its timer: a paper
    // mount runs every strategy a live one runs. This arm dials no feed, so nothing keeps a VENUE series fresh.
    let input_remap = resolved.first().map(|m| m.row.inputs.clone()).unwrap_or_default();
    let (input_keep, input_opener) = inputs::datahub_inputs(input_remap);
    // Build + spawn the paper core (the PRODUCTION runtime) — the SAME mount the offline tests
    // use, plus the resolved operator risk budget (Task 2) armed via `StrategyCorePaperConfig::risk_limits`
    // (audit F12 collapsed the former `_with_risk_limits` twin into the one options variant).
    // `paper_risk_limits` is `RiskLimits::new()` absent a profile — the `StrategyCorePaperConfig::default()`
    // value; see `resolve_paper_risk_limits`'s doc. Feature-free: no live feed, no creds.
    // `oco_cancel_sibling_on_dead_exit` rides the SAME flag the live arm reads, so a paper
    // rehearsal of a bracket cannot disagree with the live run about what happens when a
    // released exit dies unfilled. `cancel_orders_on_shutdown` rides the same flag as the live arm
    // for the same reason: a paper rehearsal is where an operator should discover what their stop
    // does to the book, and it is the ONLY place they can discover it without pulling real quotes.
    let opts = vike_tradehub_core::StrategyCorePaperConfig {
        risk_limits: paper_risk_limits,
        oco_cancel_sibling_on_dead_exit: settings.flags.oco_cancel_sibling_on_dead_exit,
        cancel_orders_on_shutdown: settings.flags.cancel_orders_on_shutdown,
        // Runtime mount/unmount (split-plane B5): the SAME resolver the live arm injects,
        // so a paper rehearsal — single-mount OR the `[[mounts]]` multi (I10) — answers
        // `MountStrategy` the way the live node would.
        strategy_factory: Some(crate::mount_factory::strategy_factory(
            crate::mount_factory::project_strategies_dir(),
            false,
        )),
        // Durable strategy state + runtime-mount topology (B5 residual closed): the same
        // directory the live arm passes, so a rehearsal's runtime mounts survive a restart
        // exactly the way the live node's do. `None` (no project) disarms both, as before.
        state_dir: strategy_state_dir(),
        // The periodic strategy-state save (`config.strategy_state_save_ms`): the same cadence the
        // live arm reads, so a rehearsal of a crash loses what the live node would. `None` (no row,
        // or `0`) leaves only the save at a clean shutdown, as before; it needs the `state_dir`
        // above, so with no project the row does nothing here too.
        state_save: MountConfigRows::from_config(&settings.config).state_save,
        // The live moment's timeout (`config.bar_moment_timeout_ms`): the same wait the live arm reads, so a rehearsal
        // decides when the live node would.
        moment_timeout_ms: MountConfigRows::from_config(&settings.config).moment_timeout_ms,
        // Order ownership across a restart (decision 0113): the same file in the same directory
        // as the live arm's, so a rehearsal's resting orders find their mount after a restart.
        order_owners: strategy_state_dir()
            .map(|d| vike_tradehub_core::order_owners::OrderOwnerLog::in_state_dir(&d)),
        // The WAL, resolved ONCE for this process by `run` — the same answer the LIVE arm's
        // `CoreConfig::journal` gets (`crate::profile_rows::journal_config_for` over the same
        // active run row and the same `journal_rung`). The builder resolves nothing of its own,
        // so a rehearsal cannot journal somewhere else (or nowhere) than the live mount would.
        // Its stages held across a crash (journal fix C), by the one rule the live arm takes too.
        journal_stage_holder: crate::profile_rows::journal_stage_holder_for(journal.as_ref()),
        journal,
        // ...and what that journal restores (decision 0127), the value `run` computed once.
        journal_restore: Some(boot_restore),
        // The run profile's `sinks.forecasts` (OFF without it), as the live arm's `apply_guards_and_sinks` applies
        // it: a paper node journals forecasts only when told, and its journal format moves only then.
        journal_forecasts: run_profile.is_some_and(|p| p.sinks.forecasts),
        // The run part's `[exchange]` (decision 0327): every paper book this arm builds takes the keys the paper book
        // honours, as the live arm's paper accounts do (`AdapterPolicy::paper`).
        exchange: run_profile.map(|p| p.exchange.clone()).unwrap_or_default(),
        // Paper funding from the venue's public rate, as the live arm charges it, and the stored series a restart
        // catches up from.
        charge_paper_funding: true,
        funding_history: Some(live_runtime::datahub_funding_history()),
        // ...and a mount's inputs, read where the live arm reads them, and each series' calendar as it answers it.
        input_opener: Some(input_opener),
        series_calendar: Some(Box::new(inputs::series_calendar)),
        // The kept rows a restart's closed trades read a market's class from, as the live arm reads them.
        session_rows: settings::session_rows(),
        // A `.rs` mount waiting for its build is parked by the core until it is built, as on the live arm.
        mounts_awaiting_strategy: awaited_builds::awaiting_ids(&resolved),
        // Every paper account starts on the ONE paper balance (the owner's ruling of 2026-11-16), whatever a mount's
        // `seed_cash` states: no paper book takes another figure.
        account_seed: Some(vike_tradehub_core::PAPER_SEED_CASH),
        // This install's past order client id sessions, the ones the live arm hands its core (`run` read them once).
        order_client_id_past_sessions,
        // The accounts that do not run here (`paper_arm_accounts`): a mount on one waits on its placeholder.
        not_running: paper_accounts.not_running,
        // ...and the cash accounts that do (decision 0338): their books are `Cash`.
        cash_accounts: paper_accounts.cash,
        // ...and where the session this core mints under is recorded before it mints, as on the live arm.
        order_client_id_session_recorder,
        ..Default::default()
    };
    let handle = if multi {
        // The `[[mounts]]` rehearsal (split-plane I10): N strategies on ONE paper core — one
        // engine per distinct account, one single-symbol book per distinct `(account, symbol)`
        // (`vike_tradehub_core::build_paper_multi_strategy_core_with`'s own doc carries the layout
        // argument). Same `opts` as the single-mount call, so a multi rehearsal arms the same
        // risk budget, halt sentinel and shutdown flags a single one would.
        vike_tradehub_core::build_paper_multi_strategy_core_with(
            resolved.into_iter().map(MountResolved::into_build).collect(),
            opts,
        )
        .handle
    } else {
        vike_tradehub_core::build_paper_strategy_core_with(resolved.remove(0).into_build(), opts)
            .handle
    };
    // A lane input (a user's CSV import) is read again from the datahub on its timer, as on the live arm.
    inputs::spawn_datahub_lane_refresher(&input_keep, &handle);
    // The profile's STARTING trading state, sent down the same lossless lane as the live arm sends
    // it on (`live_runtime_with`): after the core spawned, before a resurrected mount can reach it.
    // `active` — the default — sends nothing, and a stricter restored state is never loosened.
    if let Some(p) = run_profile {
        vike_tradehub_core::send_initial_trading_state(p, &restored_trading_states, |c| {
            handle.send_command(c)
        });
    }
    // Resurrect RUNTIME strategy mounts (B5 residual closed): replay the topology sidecar
    // through the SAME lossless command lane a wire MountStrategy is lowered into — after
    // the core spawned, and (trivially here: a paper mount wires no feeds) before any market
    // message can fold, per `resurrect_runtime_mounts`'s ordering contract.
    if let Some(dir) = strategy_state_dir() {
        let outcome =
            crate::mount_factory::resurrect_runtime_mounts(&dir, |c| handle.send_command(c));
        if outcome.sent + outcome.skipped > 0 {
            tracing::info!(
                sent = outcome.sent,
                skipped = outcome.skipped,
                "runtime-mount resurrect replayed the topology sidecar"
            );
        }
    }
    handle
}

/// **The daemon's reconcile settings** — the `flags.reconcile_*` and `config.reconcile_*` rows its
/// ONE boot resolved, read into the one value [`crate::reconcile_config::build_reconcile_config`] takes.
///
/// Rows and nothing else (decision 0111): the `VIKE_RECONCILE_*` variables this used to start from
/// are refused at startup, so there is no second source for a pass to disagree with. It replaced
/// `daemon_recon_env`, which built the same knobs as a map starting from the process environment and
/// folded the rows in only where a variable was absent. The quarantine-first default that map
/// carried is [`crate::reconcile_config::parse_policy`]'s own now: no row is `quarantine`.
///
/// `flags` is the value the gate in `live_runtime_with` reads too, handed down rather than re-read, so
/// the verdict and the policy come from one resolution.
fn daemon_reconcile_settings(
    flags: vike_config::Flags,
    config: &vike_config::Config,
) -> reconcile_config::ReconcileSettings {
    reconcile_config::ReconcileSettings {
        policy: config.reconcile_policy,
        interval_ms: config.reconcile_interval_ms,
        audit_ms: config.reconcile_audit_ms,
        lookback_ms: config.reconcile_lookback_ms,
        startup_delay_ms: config.reconcile_startup_delay_ms,
        balance_tolerance_abs: config.reconcile_balance_tol_abs,
        balance_tolerance_rel: config.reconcile_balance_tol_rel,
        generate_missing: flags.reconcile_generate_missing,
        balance: flags.reconcile_balance,
    }
}

/// **The `config.*` rows a MOUNT reads beyond the reconcile family and the WAL rung**, as this
/// daemon's ONE boot resolved them — the trading-mount batch, each row lifting a number the mount
/// hard-coded. Rows only (no variable ever carried one), and every field's `Default` is what the
/// mount did before the row existed: a box without the rows is byte-identical to one before them.
///
/// Built once in [`run`] ([`MountConfigRows::from_config`] is the only reader of the rows) and handed down
/// as a PARAMETER — to [`live_runtime`] last, after `state_dir`, where
/// `crates/vike-tradehub/tests/source_gates/live_lock_claim_order_gate.rs` wants every addition — so neither
/// `vike-tradehub-core` nor `vike-core` reads a setting.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct MountConfigRows {
    // ⚠ `config.paper_slippage`, `config.paper_slippage_table` and `config.paper_volume_limit` stood first here and
    // are RETIRED (decision 0327): a paper book's slippage is what its strategy states and its volume cap the run
    // part's `exchange.volume_limit` (`vike_tradehub_core::PaperBookTerms`, set by `live_runtime_with`).
    /// `config.preflight_disk_warn_mib` and `config.preflight_disk_fail_mib`, as the one pair of
    /// byte floors the startup preflight's disk leg judges the journal directory by; an absent row
    /// keeps THAT floor's compiled default. Reaches the live mount's
    /// `AdapterPolicy::preflight_disk`.
    pub(super) preflight_disk: vike_tradehub_core::preflight::PreflightDiskThresholds,
    /// `config.inflight_confirm_ms`: the live core's fast in-flight confirm cadence; `None` — no
    /// row, or the row's own `0` — is OFF. Reaches `vike_core::CoreConfig::inflight_confirm` in the
    /// live mount's literal (the first root to set that field); the paper arm builds no such core.
    pub(super) inflight_confirm: Option<Duration>,
    /// `config.strategy_state_save_ms`: how often the core saves every stateful strategy mount's
    /// durable state while it runs; `None` — no row, or the row's own `0` — leaves only the save at
    /// a clean shutdown. Reaches BOTH mounts: the live mount's `CoreConfig::state_save` and the
    /// paper arm's `StrategyCorePaperConfig::state_save`. The core arms the timer only with a
    /// `state_dir` too, which both mounts take from the project.
    pub(super) state_save: Option<Duration>,
    /// `config.bar_moment_timeout_ms`: how long a live moment waits for the bars it expects (decision 0307), in
    /// ms; no row is `vike_core::MOMENT_TIMEOUT_DEFAULT_MS`. Reaches BOTH mounts: the live mount's
    /// `CoreConfig::moment_timeout_ms` and the paper arm's `StrategyCorePaperConfig::moment_timeout_ms`.
    pub(super) moment_timeout_ms: i64,
}

impl Default for MountConfigRows {
    fn default() -> Self {
        MountConfigRows::from_config(&vike_config::Config::default())
    }
}

/// The `config.bar_moment_timeout_ms` row as the core's timeout: the row's value, or the core's default without one.
fn moment_timeout_from_ms(ms: Option<u32>) -> i64 {
    ms.map_or(vike_core::MOMENT_TIMEOUT_DEFAULT_MS, i64::from)
}

impl MountConfigRows {
    /// The rows out of the boot's resolved `config` section. The bounds are the loader's: a value
    /// outside them never gets this far (it is refused at the write and at the load).
    pub(super) fn from_config(config: &vike_config::Config) -> Self {
        MountConfigRows {
            preflight_disk: vike_tradehub_core::preflight::PreflightDiskThresholds::from_rows(
                config.preflight_disk_warn_mib,
                config.preflight_disk_fail_mib,
            ),
            inflight_confirm: cadence_from_ms(config.inflight_confirm_ms),
            state_save: cadence_from_ms(config.strategy_state_save_ms),
            moment_timeout_ms: moment_timeout_from_ms(config.bar_moment_timeout_ms),
        }
    }
}

/// **Where the gatewayhub is and how long this start waits for it** (decision 0164; owner ruling
/// D7) — the two `config.*` rows the live mount's backend needs, resolved ONCE by [`run`] and handed
/// down as a PARAMETER (neither `vike-tradehub-core` nor `vike-core` reads a setting).
///
/// `config.gatewayhub_addr` is the address the gatewayhub BINDS and every client dials (one key for
/// both sides, loopback only: the daemon's bind guard refuses anything else); an unset row is the
/// compiled default. `config.gatewayhub_connect_wait_ms` bounds the wait for it at start, and is
/// asked only when some account needs a venue (`crate::venue_backend::gateway::needs_gateway`); an unset row
/// is a minute. The link carries this daemon's Trade key
/// ([`crate::hub_server::gateway_trade_link`]) and nothing else.
#[derive(Clone)]
pub(super) struct GatewayDial {
    pub(super) link: vike_gatewayhub_client::client::GatewayLink,
    pub(super) connect_wait: Duration,
    /// Where the start reports its progress while the node's door answers `starting`
    /// ([`GatewayDial::with_progress`]); `None` reports nowhere (every caller but [`run`]).
    pub(super) progress: Option<crate::server::starting::StartProgress>,
    /// The process's stop flag ([`GatewayDial::with_stop`]), which the production feed constructor watches
    /// while an arm waits to retry a refusal; `None` watches nothing (every caller but [`run`]).
    pub(super) stop: Option<Arc<AtomicBool>>,
}

impl GatewayDial {
    /// The dial out of the boot's resolved `config` section and the boot's credential-store handle.
    pub(super) fn from_config(
        config: &vike_config::Config,
        store: &vike_secrets::CredentialStore,
    ) -> Self {
        let addr = config
            .gatewayhub_addr
            .clone()
            .unwrap_or_else(|| vike_config::config::DEFAULT_GATEWAYHUB_ADDRESS.to_string());
        let wait_ms =
            config.gatewayhub_connect_wait_ms.unwrap_or(DEFAULT_GATEWAYHUB_CONNECT_WAIT_MS);
        GatewayDial {
            link: crate::hub_server::gateway_trade_link(addr, store),
            connect_wait: Duration::from_millis(u64::from(wait_ms)),
            progress: None,
            stop: None,
        }
    }

    /// This dial carrying the process's stop flag, so a wait inside the start (an arm retrying a refusal) ends
    /// when a stop is requested.
    #[must_use]
    pub(super) fn with_stop(mut self, stop: Arc<AtomicBool>) -> Self {
        self.stop = Some(stop);
        self
    }

    /// This dial reporting the start's progress to `progress` (the node's `starting` door reads it).
    #[must_use]
    pub(super) fn with_progress(
        mut self,
        progress: crate::server::starting::StartProgress,
    ) -> Self {
        self.progress = Some(progress);
        self
    }

    /// This dial stating the program this node runs, hashed now: a gatewayhub that runs the same one speaks the
    /// lease's compact order frames (`vike_gatewayhub_client::proto::FEATURE_TRADE_COMPACT_PREFIX`), any other, or
    /// a program that cannot be read (said once), named ones. The daemon's start alone: a one-shot command never
    /// opens a lease, so it never pays the hash.
    #[must_use]
    pub(super) fn with_running_program(mut self) -> Self {
        let build = vike_hub_protocol::hash::sha256_hex_of_running_program()
            .inspect(|sha256| {
                tracing::info!(
                    "vike-tradehub: this program is {sha256} (a gatewayhub of the same program speaks compact order frames)"
                );
            })
            .inspect_err(|e| {
                tracing::warn!(
                    "vike-tradehub: this program could not be hashed ({e}), so every gatewayhub lease speaks named frames"
                );
            })
            .ok();
        self.link = self.link.with_build(build);
        self
    }
}

/// This process's id for its trade leases: stable across the link's reconnects, unique per process
/// start (the gatewayhub keys the explicit takeover and the command_sequence watermark on it), and no secret.
fn client_id() -> String {
    format!("vike-tradehub-{}-{}", std::process::id(), vike_model::now_ms())
}

/// A cadence row in milliseconds as a `Duration`, with `0` — the rows' own word for "off" — and no
/// row both `None`. The one conversion every cadence in [`MountConfigRows`] goes through: a `Some(0)`
/// handed to the core would arm a timer that is due the instant it is set.
fn cadence_from_ms(ms: Option<u32>) -> Option<Duration> {
    ms.filter(|&ms| ms > 0).map(|ms| Duration::from_millis(u64::from(ms)))
}

/// The REAL process environment, swept ONCE at startup by [`resolve_settings`] — where the settings
/// directory (`VIKE_SETTINGS_DIR`) is named, when a deployment names it. See
/// [`settings::workspace_credentials`].
///
/// It must be the REAL process env and not the credential map: a systemd unit's `Environment=` /
/// `EnvironmentFile=` line is the only channel an unattended daemon has, and a store cannot name
/// where it itself lives.
static PROCESS_ENV: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();

/// [`PROCESS_ENV`], borrowed — the ONE sweep this binary owns, handed to the pure library functions
/// that take configuration as a parameter (the boot, the credential loader above).
///
/// `get_or_init` rather than `get().expect(..)`: [`resolve_settings`] fills it at startup, but a
/// helper that PANICS when called before it would make the ordering of two startup steps a crash
/// risk rather than a detail.
pub(crate) fn process_env() -> &'static HashMap<String, String> {
    PROCESS_ENV.get_or_init(|| std::env::vars().collect())
}

/// Print the `ready` banner (synchronously, so it precedes everything the thread prints), then run
/// the stdin control channel on its OWN thread with a handle on the shared stop flag.
///
/// It is a detached thread on purpose. Under systemd stdin is `/dev/null`, so the loop hits EOF at
/// once, logs, and ends; on a TTY it blocks in a read that nothing can interrupt, and the process
/// exit after the teardown is what reaps it. Either way it must never be joined — joining a thread
/// parked in a terminal read is a hang, and this is a SHUTDOWN path.
///
/// It takes the core's cloneable capabilities rather than the [`CoreHandle`] itself, because the
/// handle is MOVED into the teardown below (`shutdown_and_join` consumes it) and a `'static` thread
/// cannot borrow it: [`vike_core::CommandSink`] for the command lane, the core's order table a command's ids
/// are parsed into, and the arc-swap snapshot cell for `status`. All are what the network control server
/// already holds.
fn spawn_stdin_control(
    handle: &CoreHandle,
    token: String,
    mode: String,
    stop: Arc<AtomicBool>,
    observe: Option<crate::publish::PublisherHandle>,
) {
    println!(
        "{}",
        serde_json::json!({
            "kind": "ready",
            // PAPER vs LIVE (venue=<v>) — an operator always knows the mode from the ready banner.
            "mode": mode,
            "control": "newline-JSON vike_execution::Command on stdin; words: shutdown|quit|exit|status|help"
        })
    );
    // Best-effort flush of a status line: a closed stdout has no reader to inform.
    let _ = std::io::stdout().flush();

    let sink = handle.command_sink();
    let cell = handle.snapshot_cell();
    let sessions: Arc<dyn vike_model::orders::client_id::OrderSessionsRead> =
        vike_order_sessions::OrderSessions::of_face(handle.order_sessions());
    std::thread::Builder::new()
        .name("th-stdio".into())
        .spawn(move || {
            let is_tty = std::io::stdin().is_terminal();
            control_loop(
                std::io::stdin().lock(),
                is_tty,
                &stop,
                &mut std::io::stdout(),
                &sessions,
                // LOSSLESS, exactly as `CoreHandle::send_command` was here before: an operator's
                // typed order must not be dropped because the ingest lane was momentarily full.
                |cmd| sink.send_blocking(cmd),
                || {
                    let stopped = observe
                        .as_ref()
                        .map(crate::publish::PublisherHandle::not_running)
                        .unwrap_or_default();
                    crate::summary::summary_line(&cell.load_full(), &token, &stopped)
                },
            );
        })
        .expect("spawn th-stdio thread");
}

/// The observer stream's two settings rows, read once for the node server's publisher (both OFF with no row, the owner's
/// ruling of 2026-11-18): `crate::server::observer_push`'s module doc says what each does.
fn observer_stream(settings: &vike_config::Settings) -> crate::publish::ObserverStream {
    crate::publish::ObserverStream {
        frames_per_second: settings.config.observer_frames_per_second.unwrap_or(0),
        compression: settings.config.observer_frame_compression.unwrap_or(false),
    }
}

// The unit tests: `tradehub_cli/tests.rs` (the daemon CLI's own tests) and, beside them,
// `tradehub_cli/tests/feed_splice.rs` — the DETERMINISTIC venue-feed splice test, a whole scripted
// venue double rather than one more case, which `tests/daemon_spawn/venue_feed_splice_smoke.rs`'s module doc
// points at.
#[cfg(test)]
mod tests;
