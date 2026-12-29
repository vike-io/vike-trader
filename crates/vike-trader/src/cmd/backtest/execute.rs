//! `run` executed: rewrite the profile, route it, then dial the daemon or spawn the engine.

use std::path::Path;

use serde_json::Value;
use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::client::{BacktestAnswer, ParamscanProfileAnswer};
use vike_backtesthub_client::data_plan::asks_for_a_plan;
use vike_backtesthub_client::proto::{Request, Response};
use vike_backtesthub_client::refusals::call_error;
use vike_client::resolved::{backtesthub_dial_address, hub_dial};
use vike_hub_protocol::auth::{HubKeys, Scope};

use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliFlag;

use super::Args;
use super::profile::{build_profile_toml, merge_preset_params, render_effective};
use super::render::{
    print_paramscan, print_paramscan_summary, print_permutation, print_summary, table_words,
};
use super::route::{Route, refuse_a_permutation_flag, refuse_a_walkforward_flag, route_of};

/// Read the profile, ship it to the backtesthub, and print the answer — a single backtest's or a
/// search's summary unless `--whole` asks for its report, pretty by default, raw under `--json`. Every failure path
/// funnels into ONE [`CliError`] the caller prints to stderr and
/// exits on; the ones that are not explicitly classified arrive through `From<String>` on the
/// pre-existing rung, which is what let this file be converted without re-judging every `?`.
pub(super) fn execute(
    args: &Args,
    project_root: Option<&Path>,
    user_data_dir: Option<&Path>,
    configured_address: Option<&str>,
    hub_proxy: Option<std::net::SocketAddr>,
    keys: Option<&HubKeys>,
) -> CommandResult<()> {
    // THE INVERSION (spec §5.3). `--profile` is now a BASE rather than the whole input: the file's
    // text, when there is one, is the document every override is applied onto. Everything below
    // this point sees only the resulting TEXT, which is what keeps `--local` a byte-identical
    // rehearsal of `--addr`.
    let base = match args.profile_path.as_deref() {
        Some(path) => Some(std::fs::read_to_string(path).map_err(|e| {
            RefusalCliFlag::ProfileUnreadable { path: path.to_string(), e: e.to_string() }
                .rendered()
        })?),
        None => None,
    };
    let mut profile_toml =
        build_profile_toml(base.as_deref(), &args.overrides).map_err(CliError::usage)?;

    // --preset: merge the preset file's knobs into `[strategy.params]` (a preset carrying `src` at all
    // is refused outright — see `merge_preset_params`).
    if let Some(preset_path) = &args.preset_path {
        let preset = std::fs::read_to_string(preset_path).map_err(|e| {
            RefusalCliFlag::PresetUnreadable { preset_path: preset_path.clone(), e: e.to_string() }
                .rendered()
        })?;
        profile_toml = merge_preset_params(&profile_toml, &preset).map_err(|why| {
            RefusalCliFlag::PresetRefused { preset_path: preset_path.clone(), why }.rendered()
        })?;
    }

    // ⚠ BELOW the rewrite, deliberately: what `--write-profile` writes and what `--show-effective`
    // prints must be the text that would ACTUALLY have been run, `--preset`'s merge included. Writing the pre-rewrite document would produce a file
    // that runs differently from the command line that produced it, which is the one thing spec
    // §15.4's round-trip gate exists to prevent.
    if let Some(path) = &args.write_profile {
        if std::path::Path::new(path).exists() {
            return Err(CliError::usage(
                RefusalCliFlag::WriteProfileExists { path: path.clone() }.rendered(),
            ));
        }
        std::fs::write(path, &profile_toml).map_err(|e| {
            RefusalCliFlag::WriteProfileFailed { path: path.clone(), e: e.to_string() }.rendered()
        })?;
    }
    if args.show_effective {
        print!("{}", render_effective(&profile_toml, &args.overrides));
        return Ok(());
    }

    // ⚠ THE PROFILE ROUTES, not a flag — ruling 7's two axes, folded in ONE function so the
    // carrier choice and the fall-throughs cannot come to disagree. Computed on the REWRITTEN
    // text, for the reason the `--local` branch below is placed this far down: a local run and a
    // remote run are given byte-identical profile text, so they must route identically too. It is
    // INFALLIBLE (ruling 5 withdrew its only refusal), so there is nothing to lift onto an exit
    // rung here.
    let route = route_of(&profile_toml, args.search_requested());

    // A walk and a permutation test carry no search flag, on either route (the local engine answers
    // both with the backtesthub's own handler since the cloud plan's (щ)).
    if matches!(route, Route::Walkforward | Route::CombinatorialWalkforward) {
        refuse_a_walkforward_flag(args).map_err(CliError::usage)?;
    }
    if route == Route::Permutation {
        refuse_a_permutation_flag(args).map_err(CliError::usage)?;
    }
    // ⚠ **A data plan is ONE answer whatever the run kind**: every profile arm of the backtesthub answers it as a
    // `Response::Report` before it reads its own table (`crates/vike-backtesthub/src/backtesthub_server/verbs.rs`'s
    // `explain_instead_of_running`), so a plan rides the plain `RunBacktest` and prints as one. Kept on the
    // profile's route, a walk or a permutation test expected its own report kind and called the plan a protocol
    // desync, and a search rendered the plan as an empty table.
    let route = if asks_for_a_plan(&profile_toml) { Route::Single } else { route };

    // ⚠ `--local` DIVERGES HERE, and everything above it is deliberately shared: the profile has
    // been read and the client-side rewrite has been applied, so a local run and a remote run
    // are given byte-identical profile TEXT. That is the whole point of putting the branch this
    // far down — `--preset` is resolved against THIS filesystem in both modes, and
    // a local run that quietly resolved it differently would answer differently from the remote
    // run it is supposed to be a rehearsal for. Only the PIPE differs below ([`execute_local`]):
    // the same request, the same handler, and the same rendering of its report.
    if args.local {
        let report_json = execute_local(args, project_root, user_data_dir, route, &profile_toml)?;
        return print_report(vike_errors::HubKey::LOCAL, args, route, &report_json);
    }

    // ⚠ THE one site on this path that is worth its own rung: the server was not there. Same
    // sentence as before, on the CONNECT rung — the caller that should back off and retry (or go
    // open its SSH tunnel) can now tell this apart from a profile it typed wrong.
    // ⚠ Scope::Write, not Observe: `vike_datahub_client::proto`'s `required_scope` groups every
    // profile-running verb with the WRITE and DESTRUCTIVE ones, because each COMPILES
    // client-supplied Rhai on the server. `None` keeps the unauthenticated dial a key-less
    // server has always answered.
    // ⚠ THE LADDER IS FOLDED HERE, not in the parser: `config.backtest_addr` is resolved by the
    // composition root and handed in, because a `src/cmd/` file reads no settings of its own.
    let addr =
        hub_dial(&backtesthub_dial_address(args.addr.as_deref(), configured_address), hub_proxy);
    let mut client = BacktesthubClient::dial(&addr, keys, Scope::Write)?;
    client.set_fresh(args.fresh);
    // A closed connection no longer stops the server's run (it is a job), so Ctrl-C cancels the job by its id.
    super::cancel::cancel_on_ctrl_c(&addr, keys, client.job_in_flight());
    let key = vike_hub_protocol::conn::hub_key(vike_errors::Producer::Backtesthub, &addr.target);
    let answered = answer_remote(key, args, route, &mut client, &profile_toml);
    say_units(&mut client);
    answered
}

/// Under a tariff (decision 0330), what the run's submit estimated and what it was charged, read from its job's final
/// state, on stderr: «≈ 5 units estimated, charged 4». Nothing for a run of an unmetered daemon, nor one never
/// submitted (a refusal at its submit says why).
fn say_units(client: &mut BacktesthubClient) {
    let Some(submitted) = client.last_submit().filter(|job| job.unit_cap.is_some()).cloned() else {
        return;
    };
    let estimate = submitted.units_estimate.map_or_else(|| "?".to_string(), |n| n.to_string());
    match client.job_status(&submitted.job).ok().and_then(|job| job.units) {
        Some(charged) => eprintln!("≈ {estimate} units estimated, charged {charged}"),
        None => eprintln!("≈ {estimate} units estimated"),
    }
}

/// The run `route` names, sent over `client` and its answer printed under the backtesthub's catalog `key`: [`execute`]'s
/// remote half.
fn answer_remote(
    key: vike_errors::HubKey,
    args: &Args,
    route: Route,
    client: &mut BacktesthubClient,
    profile_toml: &str,
) -> CommandResult<()> {
    // ⚠ **THE PROFILE ROUTES, not a flag** — and this is where `vike-trader sweep` went (ruling 13:
    // there is no second verb, `--optimizer` is where the word "optimize" is spelled) and, since
    // decision 3, where `vike-trader walkforward` went too. [`route_of`] is the whole map.
    //
    // ⚠ It also closes a divergence that predates the merge. The ENGINE has always branched on
    // the grid predicate, so `--local` on a grid profile ran the grid — while this arm called
    // `run_backtest` unconditionally, and the server's `run_backtest` runs `run::run_backtest`,
    // which ignores the `[sweep]` table and reports ONE point. Same profile, same verb, same
    // flags: a grid here and a single backtest there, with nothing in the output saying which had
    // happened. See [`declares_a_paramscan_grid`]. A `[walkforward]` table was the same defect wearing
    // a second section name, and [`route_of`] closes both.
    //
    let report_json = match route {
        Route::Walkforward => {
            client.run_walkforward_profile(profile_toml).map_err(|e| e.to_string())?
        }
        Route::CombinatorialWalkforward => {
            client.run_combinatorial_walkforward_profile(profile_toml).map_err(|e| e.to_string())?
        }
        Route::Permutation => {
            client.run_permutation_profile(profile_toml).map_err(|e| e.to_string())?
        }
        // A transport failure and the daemon's refusal (`error [<id>]: …`) both arrive as the call error and stay on
        // the pre-existing rung, its words: once the connection is open, a failure is the run's.
        //
        // ⚠ **A search answers its SUMMARY where the backtesthub has one** (decision 0078's amendment of
        // 2026-11-19): each point's overrides and metric table, paged, the whole report in the run the
        // backtesthub saved, so a search of any size answers. `--whole`, or a backtesthub without
        // `FEATURE_PARAMSCAN_PROFILE_SUMMARY`, answers the whole report as before (the client's one fallback).
        Route::Search => match client
            .run_paramscan_profile_answer(
                profile_toml,
                args.rank_by.as_deref(),
                args.wire_search().as_ref(),
                args.whole,
            )
            .map_err(|e| e.to_string())?
        {
            ParamscanProfileAnswer::Summary(summary) => {
                print_paramscan_summary(
                    &summary.to_document(&|note| table_words(key, note)),
                    args.json,
                )?;
                return Ok(());
            }
            ParamscanProfileAnswer::Whole(json) => json,
        },
        // ⚠ **A single backtest answers its SUMMARY unless `--whole` asks for the report** (decision 0078's
        // amendment of 2026-11-18): `Request::Summarized` around the same `RunBacktest`, the summarizer a
        // Studio Run gets, so the answer is a few tens of kilobytes whatever the window, and the trades and
        // the whole equity curve stay on the backtesthub. A daemon without `FEATURE_RUN_CURVE` is refused in
        // words naming `--whole`, never sent the verb. A data plan is its own whole answer. The choice is the
        // client's, the one the MCP `run_backtest` makes too.
        Route::Single => {
            match client.run_backtest_answer(profile_toml, args.whole).map_err(|e| e.to_string())? {
                BacktestAnswer::Summary(summary) => {
                    print_summary(
                        key,
                        &summary.to_document(&|note| table_words(key, note)),
                        args.json,
                    )?;
                    return Ok(());
                }
                BacktestAnswer::Whole(json) => json,
            }
        }
    };
    print_report(key, args, route, &report_json)
}

/// Print a whole report `route` answered, from a backtesthub or from the `--local` engine alike: verbatim under
/// `--json`, rendered by route otherwise, its refusals under the catalog `key` the answering hub's connection picks.
fn print_report(
    key: vike_errors::HubKey,
    args: &Args,
    route: Route,
    report_json: &str,
) -> CommandResult<()> {
    if args.json {
        // Verbatim: exactly the JSON the server emitted. THREE different documents, one per
        // carrier — a `TradingResults`, a `ParamscanReport` for a search, a `WalkforwardResults` for a
        // window — and they always were different; the route is what says which one arrived.
        println!("{report_json}");
        return Ok(());
    }
    // Re-parse to a generic `Value` so we do not need `TradingResults` to derive `Deserialize` (it
    // does not yet — see the proto doc); a parse failure means the server sent something that is
    // not the report JSON, which is worth surfacing.
    let value: Value = serde_json::from_str(report_json)
        .map_err(|e| format!("server report was not valid JSON: {e}"))?;
    if let Some(id) = value.get("answered_from_saved_run").and_then(Value::as_str) {
        println!("answered from saved run {id} (an identical run; `--fresh` runs it again)");
    }
    match route {
        // The stitched OOS table — one row per window, plus the `chosen` column an OPTIMIZING walk
        // earns and a fixed one does not print at all. Rendered by
        // `super::render::walkforward::print_walkforward`.
        Route::Walkforward => super::render::walkforward::print_walkforward(&value),
        // One summary row per path, the combinatorial walk's whole answer.
        Route::CombinatorialWalkforward => {
            super::render::walkforward::print_combinatorial_walkforward(&value)
        }
        Route::Permutation => print_permutation(&value),
        // The ranked table, rendered from the SERVER's own per-row statistics in the SERVER's own
        // order. Absorbed from the deleted `sweep` verb unchanged — see [`print_paramscan`].
        Route::Search => print_paramscan(&value),
        Route::Single => {
            let pretty = serde_json::to_string_pretty(&value)
                .map_err(|e| format!("cannot pretty-print report: {e}"))?;
            println!("{pretty}");
            // The honesty block's refused rows in words, under the JSON: the report holds each refusal's id and
            // figures (decision 0078's amendment of 2026-12-13), and its words are put together here, at display.
            for line in super::render::report_refused_lines(key, &value) {
                println!("{line}");
            }
        }
    }
    Ok(())
}

/// The `--local` arm: the request the `--addr` arm sends for `route`, answered by the engine on THIS machine; its
/// report, for [`print_report`].
///
/// ⚠ **Only the PIPE differs** (the cloud plan's (щ)). The request is the `--addr` arm's whole-report verb for the
/// route (a single run, a search, a walk-forward or a permutation test), built from the same profile text and the same
/// search selection, handed to `backtesthub --request-stdin` on its stdin instead of a socket, and the engine
/// answers it with the backtesthub's own request handler, as a job saved by the daemon's own run writer under this
/// project's runs root (`crates/vike-backtesthub/src/backtest_cli/request_stdin.rs`). So the answer and the saved run
/// are a served run's, with ONE allowance a served daemon never makes: the profile may open the files it names, on
/// this machine. It answers the whole report as it always did (decision 0078's amendments), never a summary: the
/// engine holds nothing once it exits for a page to be read from.
///
/// ⚠ **It spawns rather than links, and that is not a shortcut** — `crates/vike-trader/src/cmd/
/// engine.rs` carries the whole argument (this crate's identity is DataFusion-free, and the engine
/// opens a `HistoryStoreDataFusion`), the search order, and the fold from the child's exit status onto this
/// crate's ladder.
///
/// # What the child is TOLD beside its request
///
/// `user_data_dir` — the directory the reading verbs join their runs root onto — goes to the child
/// in its environment, so the run it saves is the run `backtest ls` lists. The child's own answer
/// comes from a walk that does not read `$VIKE_SETTINGS_DIR`; [`run`]'s doc carries the incident.
pub(super) fn execute_local(
    args: &Args,
    project_root: Option<&Path>,
    user_data_dir: Option<&Path>,
    route: Route,
    profile_toml: &str,
) -> CommandResult<String> {
    // The `--addr` arm's whole-report verb per route (`BacktesthubClient::run_walkforward_profile` and
    // its combinatorial twin, `run_permutation_profile`, `run_paramscan_profile`, `run_backtest`). The
    // search selection is its TOKENS (`Args::wire_search`), so the engine's one parser
    // (`vike_backtest::search::select`) refuses a bad knob in the words it gives a served run.
    let profile_toml = profile_toml.to_string();
    let request = match route {
        Route::Walkforward | Route::CombinatorialWalkforward => {
            Request::RunWalkforwardProfile { profile_toml }
        }
        // An EMPTY selector goes as `None`, as `BacktesthubClient::run_paramscan_profile` sends it.
        Route::Search => Request::RunParamscanProfile {
            profile_toml,
            rank_by: args.rank_by.clone(),
            search: args.wire_search().filter(|s| !s.is_empty()),
        },
        Route::Permutation | Route::Single => Request::RunBacktest(profile_toml),
    };
    // A request of plain strings always serializes.
    let input = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
    // ⚠ TOLD where `user_data` is, rather than left to find it: the child's own resolution is a walk
    // from its working directory that does not read `$VIKE_SETTINGS_DIR`, so without this a run
    // could land in a project `backtest ls` never looks in. See [`run`]'s doc and
    // `crate::cmd::engine`'s `Engine::with_user_data_dir`.
    let program = crate::cmd::engine::locate(args.engine.as_deref(), project_root)
        .with_user_data_dir(user_data_dir);
    // ⚠ The ONE thing a local run does that a served one may not: open a file its profile names (`data.file`,
    // `[exchange.resolution] path`), on the operator's own machine. A relative one is read beside the profile FILE
    // (`--profile-dir`); a profile built from flags reads one under the working directory, which the child shares.
    let mut argv = vec!["--request-stdin"];
    let profile_dir = args.profile_path.as_deref().and_then(|p| Path::new(p).parent());
    if let Some(dir) = profile_dir.and_then(Path::to_str).filter(|dir| !dir.is_empty()) {
        argv.extend(["--profile-dir", dir]);
    }
    let output = crate::cmd::engine::answer(&program, &argv, &input, "backtest")?;
    // The answer as the `--addr` arm reads it: a report (its document, the text it crossed as before protocol 10), the
    // run's own error, or a refusal in the client's words.
    match serde_json::from_slice::<Response>(&output) {
        Ok(
            Response::Report(report)
            | Response::ParamscanReport(report)
            | Response::WalkforwardReport(report)
            | Response::CombinatorialWalkforwardReport(report)
            | Response::PermutationReport(report),
        ) => report.whole_text().map_err(|e| {
            // not-a-refusal: a report no document is made of is the engine's bug, never the operator's input
            CliError::failed(format!(
                "{} answered a report no document reads: {e}",
                program.display()
            ))
        }),
        Ok(Response::Error(why)) => Err(why.into()),
        Ok(Response::Refused(refusal)) => Err(call_error(refusal).to_string().into()),
        // Another verb's answer to a run, or no answer at all: the engine's bug, never the operator's input.
        Ok(_) => {
            let why = format!("protocol desync: {} answered no report", program.display());
            Err(CliError::failed(why))
        }
        Err(e) => {
            let why = format!("{} answered no backtesthub answer: {e}", program.display());
            Err(CliError::failed(why))
        }
    }
}
