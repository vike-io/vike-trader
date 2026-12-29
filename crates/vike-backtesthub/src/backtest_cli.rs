//! `backtest` — the run driver, as a LIBRARY function.
//!
//! ⚠ This was `src/bin/backtesthub.rs`'s body until the multicall merge. `main` became [`run`], and
//! TWO pieces of ambient state became parameters rather than moving with it:
//!
//! * the ENVIRONMENT, because `crates/vike-ops/tests/settings_secrets/settings_registry.rs` asks libraries to take
//!   configuration as parameters and only binaries to read the process;
//! * the CLOCK, because `crates/vike-ops/tests/architecture/clock_pin.rs`'s `CLOCK_PIN` is a ratchet keeping
//!   ambient clock reads out of the library tree. A composition root may read a clock; everything
//!   below it takes the timestamp. The bin supplies the real one.
//!
//! Both ratchets are satisfied by threading, never by exemption. Everything below is the binary's
//! own documentation, unchanged.
//!
//! Usage (the operator-facing copy is the `clap` description in `args.rs`, which `backtest --help` prints):
//!   backtest --help | --version
//!   backtest --list
//!   backtest run.toml [--json]            (history from the datahub; `--store` is refused, 0084)
//!   backtest paramscan.toml [--json] [--rank-by sharpe|return|max_drawdown|equity|multi]
//!                       [--optimizer grid|euler|tpe|genetic]
//!                       [--euler-depth N] [--trials N] [--seed S]
//!   backtest trials <id>
//!
//! ⚠ **This binary computes and owns no store.** The verbs that manage one are `vike-backend datahub
//! store <verb>`, which is what `vike-trader data history` spawns, because only the datahub's code owns the
//! store (`docs/decisions/0084-only-the-datahub-touches-the-store.md`).
//!
//! ⚠ The profile is POSITIONAL (ruling 14 of
//! `docs/superpowers/specs/2026-09-09-optimizer-trait-design.md`), and `--profile PATH` is KEPT as
//! the older spelling: every `vike-trader` before `--request-stdin` spawned this binary with it, and
//! scripts write it. Giving both is refused rather than resolved — see [`profile_from_args`], which
//! also refuses a lone `trials` positional, since [`run`] routes that word to a subcommand.
//!
//! `--list` prints every strategy file of the project's `strategies/` folder (`strategy_roster`) and exits — no store,
//! no profile needed. Otherwise a profile is required: the profile (`ProfileBacktest::from_path`)
//! names the data slice (bar or tick mode — see `run::run_backtest`'s doc comment for how the
//! two modes differ) and the strategy to run. History is read from the datahub at the configured
//! address (loopback by default) — decision 0084; `--store` is refused on this path, with the
//! key-less local datahub named as its replacement.
//! `--json` prints `TradingResults` (or, for a sweep, `ParamscanReport`) as pretty JSON instead of
//! the human table.
//!
//! **A finished single run also PERSISTS** (`persist_run` below): a `<run_id>` directory under
//! `<project>/users/local/runs/` gets `manifest.json` — the COMMON, kind-agnostic manifest documented
//! on `vike_runs::RunManifest` — beside `report.json`, the same `TradingResults` `--json`
//! prints. Until this existed the bin saved NOTHING, so there was no history and nothing a UI could
//! list. It is ADDITIVE: the report reaches stdout first and a persist failure is reported on
//! stderr without changing the exit code, so saving a run can never become a way to lose one.
//! `--json` stdout is byte-identical to before.
//!
//! ⚠ **A SEARCH persists too, and this paragraph said the opposite until stage 5.** A grid, euler,
//! tpe or genetic search mints a parent run of its own (`open_search_run`/`write_search_run`) whose
//! `kind` is `search::trial_ledger::SEARCH_RUN_KIND` and whose `report.json` is a
//! `search::trial_ledger::TrialLedgerDocument` rather than a `ParamscanReport` — a different document because it
//! is a different question, which is what the separate kind records.
//!
//! ⚠ **A search can also carry ANTI-OVERFITTING STATISTICS in that document, and that costs an
//! opt-in.** `--keep-trials returns` makes each trial retain a bucketed return vector
//! (`search::paramscan::OverfitReturnBuckets`), which is the trial MATRIX
//! `vike_analytics::overfit::pbo_cscv` and `deflated_sharpe_with_effective_n` need and which the
//! search path used to destroy before a row existed; the numbers land as
//! `vike_analytics::overfit::OverfitStats` on that `report.json`, where `vike-trader backtest gate --fail-if`
//! names them as `overfit.pbo` and siblings. They are REPORT FIELDS and nothing prints them —
//! that is the owner's ruling, and it is what makes them actionable by a CI step rather than one
//! more line to read. [`KeepTrials`] carries what each mode retains and why `series` is still
//! refused.
//!
//! ⚠ **And since the `series_facts` merge it is content-ADDRESSED like a single run.** It records
//! the same `run_fingerprint::input_fingerprint` over the same facts and carries it in its run id,
//! for the one manifest parse per series it was already spending on its resume witness. The note
//! that used to stand here — a search records `fingerprint: null` and keeps the pid form, because
//! the collector costs two parses per series — described a cost that no longer exists;
//! `collect_data_fingerprint` and `run_detail_data` carry what changed.
//!
//! A profile with a `[paramscan]` table (`profile.is_paramscan()`) runs `search::paramscan::run_paramscan` instead of
//! a single `run_backtest`: the strategy runs once per point in the sweep's cartesian parameter
//! grid, and the result is a ranked `ParamscanReport` table rather than one `TradingResults`.
//! ⚠ **This BIN now SAYS `[paramscan]` too, and the exclusion that stood here is WITHDRAWN.** It
//! read "this bin's own usage text and refusals still say `[sweep]` and are deliberately untouched
//! by the rename" — true when written, and a surface that tells an operator to write the OLD
//! spelling of a section it has renamed is a rename half done. The help text and the
//! no-table refusal name `[paramscan]`; `crates/vike-backtesthub/tests/engine_cli/optimizer_cli/flags.rs`'s
//! `a_search_on_a_profile_with_no_sweep_table_is_refused_rather_than_ignored` is the test that
//! moved with them.
//!
//! ⚠ **What the binary ACCEPTS changed later.** The `sweep` serde alias is gone (the owner's ruling
//! 20): `ProfileBacktest` is `deny_unknown_fields`, so a profile still writing `[sweep]` is REFUSED
//! at load ("unknown field `sweep`"), held by `crates/vike-backtest/src/run/profile/tests/core_and_data.rs`'s
//! `the_grid_section_is_paramscan_and_sweep_is_refused`.
//! `--rank-by` picks the ranking metric (default `sharpe`). A VALID value is ignored — not an
//! error — on a non-sweep profile, which is what distinguishes it from `--optimizer`: it names how
//! to ORDER results, not what work to do. ⚠ An INVALID value is refused on either profile shape
//! now, where the old ladder swallowed a typo on the non-sweep one. `--rank-by multi` ranks by the
//! composite `vike_backtest::search::objective` multi-metric score instead (`objective::multi_metric` with default
//! `SearchObjectiveMultiMetricConfig`) — rows gain a `score` column/field; the four classic metric names keep the
//! score-clearing classic path on the grid, and their output is byte-identical.
//!
//! **`--optimizer` names the search METHOD, and it is the ONE selector** (ruling 13: there is no
//! `optimize` verb and no `compute` verb — the word lives in the flag). It replaced a hand-written
//! ladder that parsed each flag inside the branch that used it; [`parse_search_flags`] carries what
//! that cost and the four defects it produced. `--search` is RETIRED and refused by name.
//!
//! `--optimizer euler` replaces the exhaustive cartesian grid with a bounded successive-halving
//! refinement (`search::euler::SearchEuler`): the coarse grid runs once, then the per-axis step is
//! halved up to `--euler-depth` times (default 3) around the running best point. Each completed
//! halving doubles the effective resolution, for a small fraction of the backtests an equally fine
//! grid would cost — at the cost of being a LOCAL refinement (it can only descend into the basin the
//! coarse grid already found) and of requiring every `[sweep]` axis to be numeric AND
//! type-homogeneous (no mixed `[1, 2.5]`). The stderr budget line compares against the grid matching
//! the depth ACTUALLY reached, so a search that ran out of new candidates early reports the smaller,
//! honest saving. Scoring reuses `--rank-by` verbatim (the same objective seam), rows always carry
//! a `score`, and a one-line budget summary goes to stderr.
//!
//! `--optimizer tpe` is the Bayesian (Tree-structured Parzen Estimator) ask/tell search
//! (`search::tpe::SearchTpe`) — the smart alternative to enumerating the grid, converging on good
//! params in `--trials` backtests (default 64) by modelling which regions score well. `--seed`
//! (default 0) makes it fully reproducible. It reuses `--rank-by` as its objective (rows carry a
//! `score`) and returns the same ranked `ParamscanReport`.
//!
//! `--optimizer genetic` is the population search (`search::genetic::SearchGenetic`) — the FOURTH
//! method, wired here by the follow-up `crates/vike-backtest/src/search/genetic.rs` named when it
//! landed without a dispatch. Its genome is INDICES into the authored `[sweep]` axes, so unlike
//! euler and tpe it explores no point BETWEEN the values somebody wrote down; what it buys instead
//! is a combinatorial search whose reachable set is exactly the grid's, at a budget derived from
//! the space and hard-capped at what enumeration would have cost. Every sizing knob
//! (`population`, `generations`, `max_evaluations`) derives from the space and has NO flag —
//! deliberately, for now: this PR wires the method, and each knob is a spending decision that owes
//! its own argument and its own `METHOD_KNOBS` row. `--seed` is the one input it takes, and it is
//! REQUIRED rather than defaulted — the search selector's `require_seed` carries that argument in
//! full.
//!
//! `--optimizer grid` (the default) is byte-identical to before, and deliberately so: under one of
//! the four classic `--rank-by` metrics it is the one combination whose rows carry NO `score`, and
//! it is exactly what `crates/vike-trader/src/cmd/backtest.rs`'s `--local` arm spawns and prints
//! verbatim (that arm absorbed `vike-trader sweep`'s when ruling 13 deleted the second verb).
//! `crates/vike-backtesthub/src/backtest_cli/run_search.rs`'s `run_search` is where that evaluator is
//! constructed, and `search::select::uses_classic_evaluator` is where it is argued.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

// The SELECTOR — every method name, every knob's owner, every value parser and every refusal
// sentence — lives in `search::select` since stage 7, because `crate::backtesthub_server`
// resolves the identical rule for a REMOTE run and two copies is the defect that stage killed.
// ⚠ `Search` and `RankMetric` became TEST-ONLY here with that move: the value parsers and the
// `(method, rank)` evaluator match left this file, so the lib half names neither. The test module
// still reads `SearchGrid.name()` (which needs the trait in scope) and builds a `RankMetric` to pin
// `--rank-by`'s parse, so the imports are gated rather than deleted.
use vike_backtest::search::select;
use vike_model::run_request::keep_trials::KeepTrials;
use vike_model::run_request::method_knobs::METHOD_KNOBS;
use vike_model::run_request::progress::ProgressMode;
// The two OBSERVER types this file's argv door resolves and `select::arm_observers` arms, BY
// MODULE PATH: an observer a caller arms on an evaluator is the evaluator module's own
// knowledge, the same rule that keeps `genetic::SearchGeneticConfig` at its module path.
use crate::run_fingerprint;
#[cfg(test)]
use vike_analytics::paramscan::RankMetric;
use vike_backtest::run::profile::ProfileBacktest;
#[cfg(test)]
use vike_backtest::search::optimize::Search;
use vike_backtest::search::optimize::SearchTradeFloor;
use vike_backtest::search::select::{RankChoice, SearchMethod};
// Still imported after the value parsers moved into `search::select`: this file's own
// `tests::search_flags` drives the euler cap through the REAL argv parser, and it
// reads the cap off the config rather than writing a number.
#[cfg(test)]
use vike_backtest::search::SearchEulerConfig;
#[cfg(test)]
use vike_model::run_request::search_methods::{DEFAULT_SEARCH_METHOD, SEARCH_METHODS};
// The search ARTIFACT's documents. UNGATED, so this import costs nothing a default build does not
// already pay — `vike_backtest::search::trial_ledger`'s module doc says why they live outside `harness`.
use vike_backtest::search::trial_ledger;
#[cfg(test)]
use vike_store::HistoryStoreDataFusion;

mod args;
mod open_store;
// `pub(crate)`: the daemon's saved run lists itself with this module's `run_listing` and `run_figures`.
pub(crate) mod persist;
mod request_stdin;
// `pub(crate)`: the daemon's single backtest bounds its trade ledger with this module's `run_trades_from`.
pub(crate) mod run_record;
mod run_search;
mod run_single;
mod search_flags;
mod search_run;
// `pub(crate)`: `crate::test_support` serves over the `--addr` arm's own `serve::serving_study`.
pub(crate) mod serve;
mod trials_command;
mod usage;

use self::args::{
    AddressFlag, BacktestArgs, Verb, profile_from_args, program, usage_text, version_line,
};
use self::open_store::{OpenedStore, open_store};
use self::persist::{
    kept_rows_read, listed_curve, run_detail_data, run_detail_engine_labelled, run_detail_realism,
    run_figures, run_listing, strategy_text_of,
};
#[cfg(test)]
use self::run_record::{collect_data_fingerprint, keep_at_stride};
use self::run_record::{run_forecasts_from, run_series_from, run_trades_from};
use self::run_search::run_search;
use self::run_single::run_single;
#[cfg(test)]
use self::search_flags::parse_keep_trials;
use self::search_flags::parse_search_flags;
use self::serve::run_serve;
use self::trials_command::run_trials;
#[cfg(test)]
use self::trials_command::{TrialSort, parse_trial_sort};
#[cfg(test)]
use self::usage::{LIST_OPTIMIZERS_FLAG, SUBCOMMANDS};

/// **The strategy roster: the folders.** Every file the scan of `roots` lists (the user's own, then each
/// library file the user holds no copy of), by its path, broken ones included (a run of one is refused
/// with the reason the scan has for it). What `--list` prints and `Request::ListStrategies` answers.
pub(crate) fn strategy_roster(roots: &vike_strategy::file::scan::StrategyRoots) -> Vec<String> {
    roots.scan(None, None).files.into_iter().map(|entry| entry.path).collect()
}

/// The strategy files a one-shot arm reads: the user's folder and the library of this project (beside
/// the settings directory the boot answered, `crate::studio_run::strategy_roots`), and no `.rs` file
/// built in this process.
fn local_strategy_files(settings_dir: Option<&Path>) -> crate::studio_run::StrategyFiles {
    crate::studio_run::StrategyFiles::hub(crate::studio_run::strategy_roots(settings_dir))
}

/// The user's HOME, `<project>/users/local`, beside the settings directory the boot answered: its
/// `indicators/`, `runs/` and `marks/` — `VIKE_USER_DATA_DIR` names it outright and wins (the same rule
/// `vike-trader` applies over its boot; `vike_paths::state_path::user_home_beside`). Spelled as a
/// LITERAL: the settings registry's map-lookup sweep resolves constants CRATE-wide, so importing
/// `vike_paths::state_path::USER_DATA_DIR_ENV` would make this read invisible to
/// `crates/vike-ops/tests/settings_secrets/settings_registry.rs`.
pub(crate) fn user_home_dir(
    vars: &std::collections::HashMap<String, String>,
    settings_dir: Option<&Path>,
) -> Option<PathBuf> {
    vike_paths::state_path::user_home_beside(
        vars.get("VIKE_USER_DATA_DIR").map(String::as_str),
        settings_dir,
    )
}

/// Run the `backtest` verb.
pub fn run(
    vars: &std::collections::HashMap<String, String>,
    // The working directory, read ONCE by the binary: where the boot's project walk starts.
    cwd: Option<&Path>,
    args: &[String],
    now_unix_secs: &dyn Fn() -> i64,
    // ⚠ What the CALLING BINARY can say about its own build — see `vike_runs::BuildStamp` for why
    // this is a parameter. `crates/vike-backend/src/main.rs`'s `backtesthub_main` fills it; the standalone
    // `crates/vike-backtesthub/src/bin/backtesthub.rs` cannot and passes `None`.
    build: Option<vike_runs::BuildStamp<'_>>,
) -> ExitCode {
    // ⚠ argv FIRST, and `--help`/`--version` BEFORE `vike_log::init` — answering either must not
    // create a log directory. `--help` was not recognised at all: it fell through to the
    // required-argument check below, so `backtest --help` answered "--profile <path> is required"
    // on stderr with exit 2, telling the user they had forgotten a flag they never meant to pass.
    //
    // ⚠ **`clap` READS the whole line here, once** (decision 0155), through `vike_utility::cli`'s
    // `Program`: `-h`/`--help` and `-V`/`--version` print to STDOUT and exit 0, every usage error
    // prints `backtest: <message>` to STDERR and exits 2, and all of it happens before any I/O.
    // The hand-rolled scans this replaced read one flag at a time from a dozen functions
    // (`has_flag`, `arg`, `flag_given`, `parse_addr_flag`, the positional scan) and ignored an
    // unknown flag, which is how `--optimizer=tpe` once ran the GRID; they are deleted.
    //
    // `<name> <version>` is the shape every `--version` on the box prints (`git version 2.x`);
    // `args::version_line` says why the name is spelled literally.
    // A catalog id crosses our wires as its number (`vike_hub_protocol::catalog_id`): this process words it.
    vike_errors_table::teach_catalog();
    let version = version_line();
    let parsed: BacktestArgs = match program(&version).try_parse_from(args) {
        Ok(parsed) => parsed,
        // stdout + exit 0 for help and version, stderr + exit 2 for a refusal.
        Err(exit) => exit.emit(),
    };
    let BacktestArgs { verb, run: flags } = parsed;

    // ⚠ **THE BOOT, before the log subscriber and before anything starts a thread or a child**
    // (`serve::boot_root`'s `BootSpec` declares how this root departs). The ONE project walk of this
    // process: the settings, the credential store, the log home, the strategy files, the runs root and
    // the study folders all hang off its answer, and its step 0 marks every inherited descriptor
    // close-on-exec so none reaches the strategy process a `.rs` run starts. Every arm boots, the
    // informational ones included: their log file's level is the `preferences.log_file_level` row.
    // A refusal (a retired variable, a settings row that is illegal) parks the `--addr` daemon
    // (`vike_utility::cli::OPERATOR_NEEDED_EXIT`, which its unit does not restart) and is a usage-rung
    // 2 for a one-shot arm, the codes each had before it booted.
    let address = flags.address_flag();
    let daemon = address != AddressFlag::Absent;
    let who = if daemon { "backtesthub --addr" } else { "backtest" };
    // Row 4.3b: the jobs' cgroups, claimed BEFORE the boot's fence, which grants their folder (`vike_sandbox::cgroup`).
    let cgroups = daemon.then(vike_sandbox::cgroup::JobCgroups::claim);
    // Row 1.3: the `--addr` daemon reads its own device key (`server/backtesthub`, else this box's first) and the
    // store's findings ONCE, then the boot fences it (`vike_boot::fence`'s `Backtesthub` row: no `<settings>/db`,
    // no other daemon's state, the datahub's and the builder's ports alone, no UNIX socket). A one-shot run is not
    // fenced: it is the operator's, run and gone.
    let fence = if daemon {
        let mut extras = vike_boot::fence::FenceExtras::default();
        if let AddressFlag::Explicit(addr) = &address {
            extras.bind.extend(vike_boot::fence::port_of(addr));
        }
        if let Some(dir) = vars.get("VIKE_USER_DATA_DIR").filter(|d| !d.trim().is_empty()) {
            extras.write.push(std::path::PathBuf::from(dir.trim()));
        }
        extras.write.extend(cgroups.iter().flatten().map(|jobs| jobs.root().to_path_buf()));
        let own = vike_hub_protocol::access::BACKTESTHUB_DEVICE;
        vike_boot::Fence::Daemon(vike_boot::FenceSpec {
            daemon: vike_boot::fence::FenceDaemon::Backtesthub,
            keys: vike_boot::OwnKeys {
                device: vike_boot::DeviceKeyRead::NamedElseBoxOwn {
                    person: own.person,
                    device: own.device,
                },
                hub: vike_boot::HubKeyRead::Family(|_| false),
            },
            extras,
        })
    } else {
        vike_boot::Fence::None("a one-shot backtest is the operator's own, run and gone")
    };
    let booted = match serve::boot_root(vars, cwd, fence) {
        Ok(booted) => booted,
        Err(refusal) => {
            eprintln!("{who}: {refusal}");
            return ExitCode::from(if daemon {
                vike_utility::cli::OPERATOR_NEEDED_EXIT
            } else {
                2
            });
        }
    };
    for warning in &booted.settings.warnings {
        eprintln!("{who}: {warning}");
    }
    // The boot's answer is this process's project, for the paths the library resolves deep below a
    // request (`crate::studio_run::strategy_files_dir`, `crate::study_sandbox::studies_root`).
    crate::studio_run::declare_booted_settings_dir(booted.settings_dir.clone());
    // The user's home beside it: the indicators, the runs root and `trials` all read this one answer.
    let user_data = user_home_dir(vars, booted.settings_dir.as_deref());
    let runs_root = user_data.as_ref().map(|d| {
        d.join(vike_paths::state_path::RUNS_SUBDIR).join(vike_paths::state_path::RUNS_DB_FILE)
    });

    // `project_dir`: the rolling trace file goes to `<project>/settings/state/logs` (the boot's log
    // home) instead of vike-log's `<exe_dir>/logs` last resort (`target/debug/logs/…`, which `cargo
    // clean` deletes). `$VIKE_LOG_DIR` still wins; no project still lands beside the exe.
    let _log_guards = vike_log::init(log_config(
        Some(booted.settings.preferences.log_file_level.clone()),
        booted.log_home.clone(),
    ));
    if daemon {
        tracing::info!("{}", booted.identity_line);
    }
    booted.fence.report("backtesthub");
    if let Some(line) = vike_boot::descriptors::marked_line(booted.inherited_descriptors_marked) {
        tracing::info!("{line}");
    }

    if flags.list {
        for file in strategy_roster(&local_strategy_files(booted.settings_dir.as_deref()).roots) {
            println!("{file}");
        }
        return ExitCode::SUCCESS;
    }
    // ⚠ **The optimizer LISTING — the door `search::select`'s two renderers said did not
    // exist.** Both carried a "BUILT AND DEFERRED: no door calls this" note naming this flag, and
    // this arm is what withdraws it. It RENDERS
    // `vike_model::run_request::search_methods::SEARCH_METHODS` through those functions rather than naming a method
    // here, which is the whole content of their "one roster, every door" claim: a fifth method
    // reaches this listing with no edit in this file.
    //
    // Placed beside `--list` and for its reasons, not merely near it: it answers out of a const,
    // needs no store, no profile and no network, and it must sit ABOVE `parse_search_flags` and
    // `profile_from_args` so a listing is never asked for a profile it has no use for.
    //
    // ⚠ `--list` and `--list-optimizers` are two declared switches now, so they cannot be mistaken
    // for each other (the adjacency landmine `vike_model::run_request::flag_vocab`'s `spec` is
    // anchored against), and `--json=1` beside either is REFUSED by `clap` instead of printing the
    // plain listing to a script that asked for JSON. The residual the exact-token `has_flag`
    // declared for every bare boolean in this family is closed here.
    //
    // ⚠ And `backtest trials ID --list-optimizers` is a refusal now rather than a roster and exit
    // 0: a root flag and a subcommand cannot share a line (`args_conflicts_with_subcommands`).
    // The spelling is the `clap` field's: `the_optimizer_listing_flag_is_the_spelling_the_vocabulary_declares`
    // holds it against the vocabulary row and the command.
    if flags.list_optimizers {
        if flags.json {
            println!("{}", select::optimizer_roster_json());
        } else {
            println!("{}", select::optimizer_roster_lines());
        }
        return ExitCode::SUCCESS;
    }
    // ⚠ **ARTIFACT-ONLY**: no store, no profile, no socket. §6 of the CLI-surface design requires
    // the reading verbs to work "on a laptop with neither, on runs minted months ago", so this
    // routes first: otherwise `trials` reads as the POSITIONAL profile ([`SUBCOMMANDS`] refuses that
    // spelling).
    //
    // ⚠ It lives on the ENGINE binary rather than on `vike-trader` and that is a DEPENDENCY fact, not
    // a preference: `vike-trader` has no normal dependency on this crate (dev-only). Every document it
    // reads is plain JSON, so the operator-facing `vike-trader backtest trials` can be built later
    // over `serde_json::Value` or over a typed edge — a choice this binary does not make for it.
    if let Some(Verb::Trials(trials)) = verb {
        return run_trials(runs_root.as_deref(), &trials);
    }

    // ⚠ **User indicators, installed BEFORE any strategy is compiled.** A profile naming a `.rhai`
    // strategy (`ProfileStrategy::build`, `crates/vike-backtest/src/run/strategy_builder.rs` —
    // the create->backtest keystone) compiles the user's OWN script here, and that script may call
    // their OWN indicators. Nothing else installs them: `run_backtest` and every sweep/walkforward
    // sibling reach `RhaiStrategy::compile` with no indicator argument anywhere in the signature,
    // by design (`vike_rhai::install_user_indicators`' doc argues why the set is process-wide),
    // so a binary that skips this call hands the author a script that COMPILES and then raises
    // function-not-found on every bar until the consecutive-error cap switches the strategy off —
    // a backtest that runs to completion and reports zero trades.
    //
    // Placed after the three informational exits (`--help`/`--version`/`--list`), which answer out
    // of the BUILD and must not read a directory, and before the profile load, which is the first
    // step that can compile a script.
    //
    // Diagnostics go to **stderr**: `--json` writes a machine report on stdout, and one rejected
    // indicator file must not make that unparseable. They are never fatal, for the reason
    // `load_and_install_user_indicators` gives — a half-edited file the profile never calls must
    // not fail the run.
    //
    // ⚠ The DAEMON installs no process-wide set: it serves several users, so each connection's
    // `StudyDirs` holds its own user's (`vike_rhai::UserIndicators`, `serve::serving_study` for
    // `local`, `StudyDirs::for_user` for another), and a process-wide one would reach every user.
    if let Some(user_data) = user_data.as_ref().filter(|_| !daemon) {
        // Each line already says what it is (`indicator not loaded — …`): the binary adds only its name.
        for line in vike_rhai::load_and_install_user_indicators(user_data) {
            eprintln!("backtesthub: {line}");
        }
    }

    // The sweep's sequential pin, off the map this binary swept and handed down to the harness,
    // which reads no variable; both sweeping arms below (the daemon's verbs and `run_search`) read
    // it back. A LITERAL for the reason [`user_data_dir`] gives for `VIKE_USER_DATA_DIR`.
    vike_backtest::search::paramscan::install_paramscan_execution(
        vike_backtest::search::paramscan::ParamscanExecution::from_pin(
            vars.get("VIKE_PARAMSCAN_SEQUENTIAL").map(String::as_str),
        ),
    );

    // ⚠ THE DAEMON ARM (ruling 7 of
    // `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md`). It sits HERE — after
    // the informational exits, before the profile requirement — because `--addr` is the one
    // invocation that needs no profile. Its users' indicators are its connections' (the install
    // above skips it). Its settings and its store are the boot's, above. A BLANK `--addr` never
    // gets here: `Program` refuses a blank value for every argument, at the parse.
    if daemon {
        return run_serve(vars, booted, &flags, address, build.and_then(|b| b.git_sha), cgroups);
    }
    // `vike-trader backtest run --local`: ONE request answered as the daemon answers it, in this process
    // (`request_stdin`'s doc). Here for the daemon arm's reasons: no profile, the indicators installed.
    if flags.request_stdin {
        return request_stdin::answer(vars, cwd, &booted, &flags, build.and_then(|b| b.git_sha));
    }

    // ⚠ **ARGV TRIAGE BEFORE ANY I/O**, and it is a design property rather than tidiness: refusing
    // a command line must not load a profile and must not open (which means CREATE — every
    // `HistoryStoreDataFusion::open` `create_dir_all`s its root) a store. It is the rule `--help` and
    // `--version` already obey at the top of this function, extended to the flags that name WORK.
    // `crates/vike-backtesthub/tests/engine_cli/optimizer_cli/flags.rs`'s `a_refused_flag_never_opens_the_store`
    // is what makes it assertable: it names a `--store` path that must not exist afterwards.
    //
    // Placed after every arm that returns without a profile (`--list`, `--addr`), so neither of them
    // is newly constrained by it.
    let search = match parse_search_flags(&flags) {
        Ok(s) => s,
        Err(e) => {
            // ⚠ NO usage dump here, and that is deliberate. A refusal that names ONE flag answers
            // with one line naming that flag and the paste-ready fix; the help text is what you get
            // when you supplied nothing to talk about (the arm below). Dumping the usage after a
            // flag error also makes the flag's name unfindable in the noise — and it made five of
            // `optimizer_cli.rs`'s tests pass against the UNFIXED binary, because every flag name
            // they grep for appears somewhere in that text.
            eprintln!("backtesthub: {e}");
            return ExitCode::from(2);
        }
    };

    let profile_path = match profile_from_args(&flags) {
        Ok(Some(p)) => p,
        // The "you gave me nothing" arm KEEPS its usage dump — there is no specific mistake to
        // name, and `crates/vike-backtesthub/tests/engine_cli/help_cli.rs`'s
        // `a_missing_profile_still_exits_non_zero_on_stderr` pins that this still names `--profile`.
        Ok(None) => {
            eprintln!(
                "backtesthub: a profile is required — `backtest <profile.toml>` (or --profile PATH, \
                 or --list to show strategies)\n\n{}",
                usage_text()
            );
            return ExitCode::from(2);
        }
        Err(e) => {
            eprintln!("backtesthub: {e}");
            return ExitCode::from(2);
        }
    };

    // ⚠ The TEXT comes back with the profile and is threaded to the run record — never re-read at
    // persist time. An operator editing a profile while a long backtest runs is ordinary, and a
    // record holding bytes the run did not use is worse than no record: it looks authoritative.
    let (mut profile, profile_toml) =
        match ProfileBacktest::from_path_with_text(&PathBuf::from(&profile_path)) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("backtesthub: failed to load profile {profile_path:?}: {e}");
                return ExitCode::from(2);
            }
        };
    // The strategy FILES the profile names (`[strategy]`'s, or every mount's), under this project's
    // `strategies/` folder.
    if let Err(e) =
        local_strategy_files(booted.settings_dir.as_deref()).prepare_profile(&mut profile)
    {
        eprintln!("backtesthub: failed to load profile {profile_path:?}: {e}");
        return ExitCode::from(2);
    }

    // ⚠ A SEARCH WAS ASKED FOR AND THERE IS NOTHING TO SEARCH. Every one of these flags used to be
    // read INSIDE `if profile.is_paramscan()` below, so `backtest run.toml --optimizer tpe --trials 500`
    // ran ONE ordinary backtest and exited 0 — 500 trials of Bayesian search requested, one run
    // delivered, no diagnostic anywhere. §7.3 of the design signs off the refusal; ruling 13 is what
    // makes it a check on THIS verb rather than on the `optimize` verb it was written for.
    //
    // `--rank-by` deliberately keeps its DOCUMENTED ignore (this module's doc: a VALID value is
    // "ignored — not an error — on a non-sweep profile"), and the distinction is real rather than a
    // rationalisation: `--rank-by` names how to ORDER results and is meaningless-but-harmless with
    // nothing to order, while `--optimizer` and its per-method knobs name WHAT WORK TO DO.
    //
    // The message names `--optimizer` outright, which it can: a method-owned knob given WITHOUT
    // that flag is already refused above (no knob is owned by the default method), so
    // `search.requested` here proves `--optimizer` was written.
    //
    // ⚠ Since stage 5 the message names WHICH flag asked, because `--keep-trials` and `--resume`
    // also set `requested` and a line that always blamed `--optimizer` would name a flag the
    // operator never wrote. Both new flags describe a search's ARTIFACT, and a profile with no
    // search space has no artifact to keep either.
    //
    // ⚠ **The list this renders is DERIVED, and it was a six-element LITERAL until the observer
    // doors landed.** It is `--optimizer`, then [`METHOD_KNOBS`], then [`SEARCH_PROPERTY_FLAGS`] —
    // the same three sources [`parse_search_flags`] sets `requested` from, in the same order, so
    // the sentence renders exactly the bytes it did before and cannot go short. A literal here was
    // a second copy of "what asks for a search" living in a different function from the code that
    // decides it: `requested` would be true, this filter would match nothing, and the refusal
    // would name no flag at all.
    // A `[permutation]` table is a program this engine has no arm for (as it has none for a walk);
    // running the profile's single point or grid instead would answer a question nobody asked.
    if profile.permutation.is_some() {
        eprintln!(
            "backtesthub: {profile_path:?} declares a [permutation] table, and this one-shot run has \
             no permutation arm — run it with `vike-trader backtest run` (on the backtesthub, or with \
             --local on this machine), or drop the table to backtest the profile here"
        );
        return ExitCode::from(2);
    }
    if search.requested && !profile.is_paramscan() {
        let asked = std::iter::once("--optimizer")
            .chain(METHOD_KNOBS.iter().map(|(flag, _)| *flag))
            .chain(SEARCH_PROPERTY_FLAGS.iter().copied())
            .filter(|f| flags.search_value(f).is_some())
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!(
            "backtesthub: {asked} names a parameter SEARCH, but {profile_path:?} has no [paramscan] \
             table — there is nothing to search. Add one, or drop the search flags"
        );
        return ExitCode::from(2);
    }

    let OpenedStore { provenance, store } = match open_store(&booted, &flags) {
        Ok(v) => v,
        Err(code) => return code,
    };
    // The datahub's KEPT instrument rows this run reads its per-symbol facts from, asked once here; the
    // profile's symbols are read against them (decision 0290), and one no list names is refused before the run.
    if let Err(e) = profile.read_kept_rows(store.as_ref()) {
        eprintln!("backtesthub: {e}");
        return ExitCode::from(2);
    }

    // ⚠ **`data.explain`: PLAN AND STOP.** Placed here — after the store is open and BEFORE the
    // sweep branch, the clock read and the runs-root walk — because a plan must report what the
    // store actually holds, and because a planning run must mint no run directory, take no
    // `started_at` and evaluate no grid point. It is the local twin of
    // `crate::backtesthub_server`'s `explain_instead_of_running`, and both call the SAME
    // `vike_backtest::run::data_plan::explain_document`: a plan printed on the box and a plan returned over the
    // wire are one document, so `--local` stays a rehearsal for `--addr` here too.
    //
    // ⚠ Exit 0. A plan is a SUCCESS — it answered the question that was asked — and a non-zero rung
    // would make `vike-trader backtest run --explain-data` read as a failed run to every wrapper.
    if profile.data.explain {
        // ⚠ **On the WIRE arm there is NO rung, and `None` is the honest answer rather than a
        // missing one.** The local ladder still resolves a root — the disclosure below needs
        // something to fall back to — but nothing opened it, so reporting "the configured root
        // answered" would credit a rung that decided nothing on this run. The plan leads with the
        // ROUTE instead, which is the question "which store answered" actually has an answer to.
        // The series the strategy reads by name (decision 0271): the strategy is built to say which,
        // and a profile whose strategy cannot be built has no plan to give.
        let inputs = match vike_backtest::run::data_plan::declared_inputs(&profile) {
            Ok(i) => i,
            Err(e) => {
                eprintln!("backtesthub: {e}");
                return ExitCode::from(2);
            }
        };
        let plan = match vike_backtest::run::data_plan::plan_data(
            &profile,
            &inputs,
            store.as_ref(),
            &provenance,
            // ⚠ No ladder rung to credit: there is no local root any more. `plan_data`'s `rung`
            // parameter now receives `None` from ALL THREE of its callers, which makes it dead;
            // removing it is a separate change to `data_plan.rs` and its tests.
            None,
        ) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("backtesthub: {e}");
                return ExitCode::from(2);
            }
        };
        if flags.json {
            match vike_backtest::run::data_plan::explain_document(&profile, &plan) {
                Ok(explained) => match serde_json::to_string_pretty(&explained.document()) {
                    Ok(json) => println!("{json}"),
                    Err(e) => {
                        eprintln!("backtesthub: cannot render the data plan: {e}");
                        return ExitCode::from(2);
                    }
                },
                Err(e) => {
                    eprintln!("backtesthub: {e}");
                    return ExitCode::from(2);
                }
            }
        } else {
            match vike_backtest::run::data_plan::explain_lines(&profile, &plan) {
                Ok(lines) => {
                    for line in lines {
                        println!("{line}");
                    }
                }
                Err(e) => {
                    eprintln!("backtesthub: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        return ExitCode::SUCCESS;
    }

    // The run's own clock read, taken BEFORE the work: it is both the manifest's `started_at` and
    // the seconds half of the run id, so the directory name and the document inside it cannot
    // disagree about when this run began. Read HERE rather than inside `vike_runs`
    // because a crate carrying `backtest == paper == live` contains no ambient clock read at all —
    // `crates/vike-ops/tests/architecture/clock_pin.rs`'s `CLOCK_PIN` is the gate, and time is an INPUT.
    //
    // ⚠ Read ABOVE the sweep branch since stage 5: a SEARCH mints its parent run before it
    // evaluates anything (the ledger needs a directory), so both paths need the value here. For a
    // single-run profile the branch below is not entered, so this executes at exactly the point it
    // did before and the value cannot differ.
    let started_at = now_unix_secs();

    // ⚠ The runs root was resolved after the boot, from the SAME `user_data` the indicator load
    // used — so a run cannot land in one project while the strategy that produced it was read from
    // another, and `VIKE_USER_DATA_DIR` moves BOTH. ONE resolution decides for both paths below
    // (`persist_run`'s doc carries why this is a parameter rather than a walk inside the persisting
    // function).
    if profile.is_paramscan() {
        return run_search(
            flags.json,
            now_unix_secs,
            build,
            search,
            profile,
            profile_toml,
            profile_path,
            provenance,
            store,
            started_at,
            runs_root,
        );
    }

    run_single(
        flags.json,
        now_unix_secs,
        build,
        profile,
        profile_toml,
        profile_path,
        provenance,
        store,
        started_at,
        runs_root,
    )
}

/// **The rolling log of one invocation of [`run`]**: the file prefix every arm shares, the
/// project's log directory, and the `preferences.log_file_level` row as the FILE level
/// (`docs/decisions/0111-no-setting-lives-in-the-environment-or-a-toml-file.md`, verdict 3).
/// `file_level` is that row of the settings the boot loaded, before the subscriber; `None` keeps
/// `vike_log`'s compiled default.
fn log_config(file_level: Option<String>, project_dir: Option<PathBuf>) -> vike_log::LogConfig {
    let mut config = vike_log::LogConfig {
        file_prefix: "backtest".to_string(),
        project_dir,
        ..Default::default()
    };
    if let Some(level) = file_level {
        config.file_level = level;
    }
    config
}

// ⚠ `fingerprint_series_ids` MOVED out of this file, to
// `crates/vike-backtest/src/run/data_plan/verdict.rs`'s `planned_series_ids`, and the move is not
// tidiness. It is the ONE answer to "which stored series does this profile resolve to", and a
// SECOND consumer arrived that this file cannot serve: `vike_backtest::run::data_plan` runs the same resolution
// for the coverage gate and the `data.explain` plan, and both must work on the REMOTE route — where
// the store is a trait-only `Arc<dyn HistoryStore>` and this module, which opens the concrete store,
// cannot be reached from `vike-backtest`. So the resolver lives in the lower crate that both
// can reach. No `pub use` shim: every call site here names the canonical path.

/// Everything [`persist_run`] needs about a run, gathered into one value.
///
/// A struct rather than loose parameters for two reasons: clippy's `too_many_arguments` (the merge
/// gate is `-D warnings`) would refuse the eight this ends up carrying, and a call site that reads
/// as a list of named facts is what lets a later change ADD one without touching every caller.
/// `crates/vike-study-runner/src/study_run.rs`'s `RunInputs` is the same shape for the same reason.
struct BacktestRunInputs<'a> {
    profile: &'a ProfileBacktest,
    /// As the operator spelled it on the command line, NOT canonicalized: a canonical path answers
    /// about the box the run happened on; their own spelling is what they can paste back.
    profile_path: &'a str,
    /// The profile's own TEXT, as it was parsed — read ONCE by [`run`], never re-read here. See
    /// `vike_runs::CONFIG_FILE` for why the config is text rather than a serialized struct.
    profile_toml: &'a str,
    /// Which hist store the run read. The profile names a slice; only this says where the bytes
    /// behind it came from: the datahub's ADDRESS.
    /// ⚠ It was `store_root: &Path` until 2026-09-25 and recorded the LOCAL root this process
    /// resolved even on a wire run, where nothing opened it. The local read door is closed, so a
    /// path here would have been false on EVERY run; it carries the one provenance [`run`] computes.
    store: &'a str,
    /// Where run directories live. A PARAMETER — resolved once by [`run`], which already owns the
    /// process environment sweep — so this function is testable at all and so ONE walk decides
    /// which project a process is in.
    runs_root: &'a Path,
    /// What the store held for every series this run reads, captured BEFORE the run — `None` for a
    /// producer that could not ask (nothing in this file today, but the field is an `Option` so a
    /// test can persist without a store).
    data: Option<&'a run_fingerprint::DataFingerprint>,
    /// The run's INPUT ADDRESS — `crate::run_fingerprint::input_fingerprint`. `None` when this
    /// producer had no config text to hash, which no production path is today.
    fingerprint: Option<&'a str>,
    /// See `vike_runs::BuildStamp`. `None` from the standalone engine binary.
    build: Option<vike_runs::BuildStamp<'a>>,
    started_at: i64,
    finished_at: i64,
}

/// Write the finished run into the home's runs database, `<runs_root>` with the id `<run_id>` — its manifest (the
/// COMMON manifest every producer writes identically) with its report, series and trades, and its forecasts when the
/// strategy published one, in one transaction (decision 0078's amendment of 2026-12-15).
///
/// ⚠ **The path is NOT resolved here any more, and that is the point.** It used to call
/// `std::env::current_dir()` inside itself, which made this function untestable without mutating
/// the working directory — something `crates/vike-backtest/CLAUDE.md`'s test-grouping rule forbids,
/// and the reason it had no test at all. [`run`] resolves it now, through
/// `vike_paths::state_path::user_runs_db_from`, from the SAME environment sweep and the SAME
/// working directory the indicator load uses.
///
/// ⚠ **The `VIKE_USER_DATA_DIR` residual this function used to declare is CLOSED.** It redirects
/// the runs database now, because `user_runs_db_from` exists beside `RUNS_DB_FILE` in `vike-paths`
/// — which is exactly where the old doc said the fix belonged. An operator who redirects
/// `user_data` no longer gets their indicators from the override and their runs from the project.
///
/// ⚠ **The RESULT is persisted, not just the report.** `report.json` holds the ten derived scalars;
/// [`vike_runs::RunSeries`] and [`vike_runs::RunTrades`] hold what they were derived FROM, plus the
/// diagnostic counters that tell a zero-trade run apart from a broken one. Every one of those was
/// computed and dropped when this function took only a report.
///
/// Failures come back as a STRING rather than as an error type: every one of them ends up in the
/// same one-line stderr message, and there is no caller that could act on the difference.
fn persist_run(
    facts: &BacktestRunInputs<'_>,
    result: &vike_analytics::TradingRecord,
    report: &vike_analytics::results::TradingResults,
) -> Result<PathBuf, String> {
    // Adding the run's row is what MINTS the id, which is why it happens before the manifest is
    // built rather than after — `vike_runs::RunManifest::run_id` carries that argument.
    let run = vike_runs::create_run_dir(facts.runs_root, facts.started_at, facts.fingerprint)
        .map_err(|e| e.to_string())?;
    // The code the run ran: `[strategy]`'s file, or a portfolio's mounts joined (each mount's row of the
    // report names its own).
    let (strategy_file, strategy_sha256, strategy_sdk) = facts.profile.strategy_identity();
    let stamp = vike_backtest::run::report::realism_stamp_of_run(facts.profile, result);

    let manifest = vike_runs::RunManifest {
        schema: vike_runs::MANIFEST_SCHEMA,
        run_id: run.run_id.clone(),
        kind: vike_runs::BACKTEST_RUN_KIND.to_string(),
        // The BINARY's name, spelled literally — the same distinction `--version` above makes, and
        // for the same reason: `CARGO_PKG_NAME` is `vike-backtest`, which is not what was invoked.
        produced_by: "backtesthub".to_string(),
        started_at: vike_model::time::utc_rfc3339(facts.started_at),
        finished_at: vike_model::time::utc_rfc3339(facts.finished_at),
        git_sha: facts.build.and_then(|b| b.git_sha).map(str::to_string),
        strategy_sdk,
        fingerprint: facts.fingerprint.map(str::to_string),
        config: vike_runs::RunConfig {
            path: Some(facts.profile_path.to_string()),
            name: facts.profile.name.clone(),
        },
        // Everything below here is a BACKTEST's business and nests, so a listing that has never
        // heard of a backtest still renders every field above it.
        detail: run_detail_engine_labelled(
            serde_json::json!({
                // The strategy FILE and the sha256 of its text as the run read it: two records with
                // one hash ran the same code.
                "strategy_file": strategy_file,
                "strategy_sha256": strategy_sha256,
                // ⚠ Factored into [`run_detail_data`] so the SEARCH producer describes its slice with
                // the same keys. Byte-identical to the literal it replaced — this is a shared spelling,
                // not a shape change to a document already on people's disks.
                "data": run_detail_data(facts.profile, facts.data),
                // The COST MODEL, as the two keys a listing needs — see [`run_detail_realism`] for why
                // the whole stamp stays in `report.json`. Nothing above this line says what a fill was
                // charged, so a listing of forty runs could not tell the free ones from the costed
                // ones and every comparison across it was unsound.
                "realism": run_detail_realism(&stamp),
                // Where the run's history came from. The profile names a slice; only this says where the
                // bytes behind it came from — the datahub it dialled, or the archive it read.
                "store": facts.store,
                // The whole identity line — commit, tree state, build timestamp, rustc and target.
                // NESTS, because only the sha is a question every kind of run answers; `null` when this
                // binary could not name its build, which is the standalone engine's ordinary state.
                "build": facts.build.and_then(|b| b.summary),
            }),
            &stamp,
        ),
        // The kept instrument rows the run read its per-symbol facts from; absent when none.
        kept_rows: kept_rows_read(facts.profile, facts.data),
        cost: None,
    };

    let series = run_series_from(result, vike_runs::MAX_EQUITY_SAMPLES);
    // The trade list only where the profile keeps it (`[report] closed_trades_list`, decision 0078's amendment of
    // 2026-12-28), as the daemon's saved run keeps it.
    let trades = facts.profile.report.closed_trades_list.then(|| run_trades_from(result));
    let forecasts = run_forecasts_from(result);
    // What the runs list shows of it: its profile's slice, its report's numbers and its kept curve (thinned to the
    // list's points by the writer); no units, as no job ran it.
    let figures =
        vike_runs::RunFigures { curve: listed_curve(&series.equity), ..run_figures(report) };
    let listing = vike_runs::RunListing { figures, ..run_listing(facts.profile) };
    let extras = vike_runs::RunExtras {
        config_toml: Some(facts.profile_toml),
        series: Some(&series),
        trades: trades.as_ref(),
        forecasts: forecasts.as_ref(),
        // The engine's own run keeps its thinned series; only a summarized run keeps the whole curve (or its log).
        equity_curve: None,
        equity_log: None,
        day_stamps: None,
        // A local run answers no request again (decision 0078's amendment of 2026-11-20 is the daemon's).
        kept: None,
        // A local run is not summarized: nothing reads its trades by id from a daemon.
        points: None,
        // A local run's script output stays this one-shot program's own (the daemon's saved run keeps it).
        script_output: None,
        listing: Some(&listing),
        // A backtest keeps no study artifact.
        artifacts: &[],
        // The text of the file it ran (`vike_runs::SOURCE_FILE`): a portfolio's several keep none.
        strategy_text: strategy_text_of(facts.profile),
    };
    vike_runs::write_run_with(&run.path, &manifest, report, &extras).map_err(|e| e.to_string())?;
    Ok(run.path)
}

/// The parent run of a parameter search, opened BEFORE the search runs.
struct SearchRun {
    run_id: String,
    path: PathBuf,
    /// The id this search was resumed FROM, when it was — see
    /// `vike_backtest::search::trial_ledger::SearchHeader::resumed_from`.
    resumed_from: Option<String>,
}

/// The reading verb for a finished search. Spelled once, because [`run`] routes on it and
/// [`SUBCOMMANDS`] refuses it as a POSITIONAL profile for exactly that reason.
const TRIALS_SUBCOMMAND: &str = "trials";

/// The human table. `rank` is the row's position AFTER sorting; `#n` is its EVALUATION index, and
/// the two are deliberately separate columns — conflating them is how `<id>#<n>` stops being a
/// stable address.
fn render_trials(
    doc: &trial_ledger::TrialLedgerDocument,
    rows: &[trial_ledger::TrialRecord],
) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let seed = doc.identity.seed.map(|v| format!(", seed {v}")).unwrap_or_default();
    let _ = writeln!(
        s,
        "search {} — {}, ranked by {}{} ({} evaluated, {} reused, {} failed)",
        doc.run_id,
        doc.identity.method,
        doc.identity.rank_by,
        seed,
        doc.evaluated,
        doc.reused,
        doc.failed
    );
    if doc.unreadable > 0 || doc.superseded > 0 {
        let _ = writeln!(
            s,
            "  ⚠ {} ledger line(s) unreadable, {} superseded by a later line",
            doc.unreadable, doc.superseded
        );
    }
    let warnings = |t: &trial_ledger::TrialRecord| {
        t.metrics.as_ref()?.get("data_warnings")?.as_array().filter(|l| !l.is_empty()).cloned()
    };
    if let Some(lines) = rows.iter().find_map(warnings) {
        let _ = writeln!(s, "data_warnings:");
        for line in lines.iter().filter_map(|l| l.as_str()) {
            let _ = writeln!(s, "  {line}");
        }
    }
    if rows.is_empty() {
        let _ =
            writeln!(s, "no trials recorded (keep-trials = {}) — nothing to rank", doc.keep_trials);
        return s;
    }
    for (i, t) in rows.iter().enumerate() {
        let rank = if i == 0 { "*1".to_string() } else { (i + 1).to_string() };
        let overrides =
            t.overrides.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
        let score = if t.score.is_finite() { format!("{:.4}", t.score) } else { "n/a".to_string() };
        match (&t.metrics, &t.error) {
            (Some(m), _) => {
                let f = |k: &str| m.get(k).and_then(|v| v.as_f64()).unwrap_or(f64::NAN);
                let _ = writeln!(
                    s,
                    "{rank:<4} #{:<5} {overrides:<30} score={score} ret={:.4} sharpe={:.4} \
                     max_dd={:.4} trades={}",
                    t.n,
                    f("total_return"),
                    f("sharpe"),
                    f("max_drawdown"),
                    m.get("n_trades").and_then(|v| v.as_u64()).unwrap_or(0)
                );
            }
            (None, Some(e)) => {
                let _ = writeln!(s, "{rank:<4} #{:<5} {overrides:<30} FAILED: {e}", t.n);
            }
            (None, None) => {
                let _ = writeln!(s, "{rank:<4} #{:<5} {overrides:<30} (no metrics recorded)", t.n);
            }
        }
    }
    s
}

/// The flags that ask for a SEARCH without naming a METHOD: every one of them a property of the
/// search itself rather than of a searcher.
///
/// ⚠ **None is a [`METHOD_KNOBS`] row and none may become one.** That table answers "may this flag
/// be written at all under the named method", and every one of these is meaningful under all four:
/// two describe the search's ARTIFACT (`search::trial_ledger`'s documents, which every method
/// mints) and two arm OBSERVERS on the evaluator every method drives. A row there would refuse
/// `--min-trades 50` under three of the four methods for no reason at all —
/// `search::select`'s `resolve_min_trades` argues it and that module's
/// `the_trade_floor_is_owned_by_no_method` pins it.
///
/// ⚠ **ONE array, WALKED by the parser and RENDERED by the refusal** — the shape
/// `vike_backtest::run::data_plan`'s `OnGap::NAMES` established here. [`parse_search_flags`] sets `requested`
/// by iterating it, and [`run`]'s no-`[paramscan]`-table refusal renders `--optimizer`, then
/// [`METHOD_KNOBS`], then this. Until the observer doors landed those were two hand-written lists
/// in two functions, and a flag added to the parser's side alone would have produced a refusal
/// that named NO flag while `requested` was true.
const SEARCH_PROPERTY_FLAGS: &[&str] = &["--keep-trials", "--resume", "--min-trades", "--progress"];

/// Everything argv said about the search, resolved and validated in one pure act.
#[derive(Debug)]
struct SearchFlags {
    method: SearchMethod,
    rank: RankChoice,
    /// `--keep-trials`. See [`KeepTrials`].
    keep: KeepTrials,
    /// `--resume <id>` — the search run whose ledger warms this one. See
    /// `search::trials::TrialRecorder`.
    resume: Option<String>,
    /// `--min-trades` — the statistical-significance floor, resolved by
    /// `search::select::resolve_min_trades`. [`SearchTradeFloor::DISARMED`] when unwritten, which
    /// is what makes threading it unconditionally byte-identical to not having it.
    floor: SearchTradeFloor,
    /// `--progress` — which progress stream, resolved by
    /// `search::select::resolve_progress`. `ProgressMode::Auto` when unwritten, which emits
    /// only when stderr is a terminal.
    progress: ProgressMode,
    /// Whether argv asked for a SEARCH at all — an explicit `--optimizer`, any method-owned knob,
    /// or any [`SEARCH_PROPERTY_FLAGS`] member. A profile with no `[paramscan]` table then refuses
    /// instead of silently running one backtest. ⚠ `--rank-by` is deliberately NOT counted: it
    /// names how to ORDER results, not what work to do, and its ignore on a non-sweep profile is
    /// documented behaviour.
    requested: bool,
}

#[cfg(test)]
mod tests;
