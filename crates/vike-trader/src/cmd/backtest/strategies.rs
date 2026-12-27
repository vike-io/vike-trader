//! The `backtest` plane's STRATEGY-AUTHORING sub-verbs — four of them, each a dial of the backtesthub.
//!
//! * `strategies` — the roster the backtesthub can run, over the wire (spec §8.3).
//! * `templates` — the backtesthub's starter Rhai strategies (its library's files marked `starter = true`), over the wire,
//!   listed or emitted to a file.
//! * `script-api` — the complete callable surface of an authored Rhai strategy.
//! * `script-check` — have the backtesthub compile one and answer with the diagnostic and an EXIT CODE.
//!
//! They are in this module rather than in `crate::cmd::backtest::read` because they answer questions
//! about a strategy that does not exist yet — before there is a run to read — and
//! `crate::cmd::backtest::read`' whole identity is the run directory.
//!
//! # ⚠ Why three sub-verbs and not three flags on `strategies`
//!
//! The rule this plane already runs on: a DIFFERENT OPERATION earns a sub-verb, a MODIFIER of one
//! operation stays a flag. `--json` is a modifier (same product, different rendering); `--rank-by`
//! is a modifier (same computation, different order). These three are not modifiers of "list what
//! the server can run": each has its own PRODUCT (template source text; a host-function roster; a
//! compile verdict), its own ARITY (one optional positional; none; none plus a required `--script`)
//! and its own failure surface — and `templates` WRITES A FILE, which no flag on a reading verb
//! does.
//!
//! The decisive precedent is `--list-params`. It was a MODE FLAG on `backtest` for months and
//! decision 11 of `docs/superpowers/specs/2026-09-12-backtest-cli-surface-design.md` re-homed it as
//! `backtest params`, because a discovery runs no backtest and every action inside this plane gets
//! exactly one spelling. Three more discoveries are three more sub-verbs by that same ruling;
//! folding them onto `strategies` as `--templates` / `--api` / `--check` would rebuild the shape
//! that ruling deleted.
//!
//! # ⚠ The checks are the SERVER's, as MCP's and the Studio's are
//!
//! The backtesthub that RUNS a strategy says whether it compiles, what it declares, what it may start
//! from and what it may call (the owner's "server, not PC" of 2026-11-25), so a check cannot pass on
//! this box's build and fail on the server's: `templates` and `script-api` read
//! `Request::StrategyCatalog`, `script-check` and `params --script` send the file's TEXT to
//! `Request::CheckRhai`, and `params --strategy` reads the daemon's file through
//! `Request::ReadStrategyFile` (`crate::cmd::backtest::params`).
//! `crates/vike-mcp/src/backtest_tools.rs`'s `tool_list_templates`, `tool_validate_strategy` and
//! `tool_discover_params` ask the same verbs, so the two doors answer alike. With no backtesthub each
//! answers [`dial`]'s refusal on the CONNECT rung, which names `vike-backend backtesthub --addr` (a
//! local one is the offline path); nothing is compiled here.
//!
//! What stays in this binary is the RENDERING of `script-api`: the hooks, reads and verbs a script types,
//! with a sentence each, are the language reference (`crates/vike-rhai/src/reference.rs`'s `rows`, the
//! Rhai host's rows then `vike_tactics`' order language, each held to its roster in its own crate), the
//! same rows the backtesthub's `StrategyCatalog` answers as `reference`. The indicator spellings it prints
//! are the server's, its own included.
//!
//! `vike_hub_protocol::plane::Plane::verbs` puts every verb here on `Plane::Backtest` (:7880, ruling
//! 7). `ListStrategies`, `StrategyCatalog` and `ReadStrategyFile` are `VerbScope::Read`, so a key-less
//! dial is legal; `CheckRhai` is `VerbScope::Write`, because it compiles client-supplied Rhai.
//!
//! # The address ladder is `vike_client::resolved::backtesthub_dial_address` and nothing else
//!
//! `--addr` → `config.backtest_addr` → `vike_config::DEFAULT_BACKTEST_ADDRESS`, folded in ONE function
//! that `crates/vike-trader/src/cmd/research/study.rs` already calls, through [`dial`] here. Two copies
//! could disagree about a blank rung and aim one client at the wrong port.
//!
//! ⚠ **The defect these verbs closed is the AGENT SURFACE BEING WIDER THAN THE HUMAN ONE.**
//! `crates/vike-mcp/src/backtest_tools.rs`'s `tool_list_templates` and `tool_validate_strategy` had
//! shipped these answers to an agent for months, over a protocol a person cannot type; a human with
//! the same binary had neither. A release install has no source tree to read instead, and a roster
//! copied into prose over-advertises the day a verb is added or withdrawn.
//!
//! The starters are FILES of the strategy library since 2026-12-10 (marked `starter = true`), not consts of
//! this binary: `templates` reads them off the backtesthub's `StrategyCatalog`, the catalogue the Studio and MCP's
//! `list_templates` read, and a cloud user's CLI holds no library.

use vike_backtesthub_client::BacktesthubClient;
use vike_backtesthub_client::proto::WireStrategyCatalog;
use vike_hub_protocol::auth::Scope;

use crate::cmd::backtest::read::Context;
use crate::exit::{CliError, CommandResult, Exit};
use crate::refusals::RefusalCliFlag;

use self::script_api::{callable_indicator_spellings, host_api_json, render_host_api};
#[cfg(test)]
use self::script_api::{heading, wrap_names};

mod script_api;

/// The one dial of the authoring verbs and `params`: the address the ladder folds (`--addr` →
/// `config.backtest_addr` → the default) and a client on it at `scope`, under this box's device key
/// when it holds one. A failed dial is `crate::exit`'s `CliError` for it: the CONNECT rung, naming
/// `vike-backend backtesthub --addr`.
pub(crate) fn dial(
    ctx: &Context<'_>,
    cli_address: Option<&str>,
    scope: Scope,
) -> CommandResult<(String, BacktesthubClient)> {
    let addr = vike_client::resolved::backtesthub_dial_address(cli_address, ctx.configured_address);
    let dial = vike_client::resolved::hub_dial(&addr, ctx.hub_proxy);
    let client = BacktesthubClient::dial(&dial, ctx.keys, scope)?;
    Ok((addr, client))
}

/// The server's strategy catalogue (`Request::StrategyCatalog`, Read): its starters and the indicators
/// a script may call there. A server older than the checks is refused LOCALLY, nothing sent
/// (`vike_backtesthub_client::client`'s `RefusalBacktesthubAuthoring`).
fn catalog(ctx: &Context<'_>, cli_address: Option<&str>) -> CommandResult<WireStrategyCatalog> {
    let (_, mut client) = dial(ctx, cli_address, Scope::Read)?;
    Ok(client.strategy_catalog().map_err(|e| e.to_string())?)
}

/// `{ addr, count, strategies }` — the roster and the daemon it came FROM, because "which server
/// answered" is half the question the moment more than one exists.
pub(crate) fn strategies_json(addr: &str, names: &[String]) -> String {
    let doc = serde_json::json!({
        "addr": addr,
        "count": names.len(),
        "strategies": names,
    });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

pub(crate) fn run_strategies(
    ctx: &Context<'_>,
    cli_address: Option<&str>,
    json: bool,
) -> CommandResult<()> {
    let (addr, mut client) = dial(ctx, cli_address, Scope::Read)?;
    let names = client.list_strategies().map_err(|e| e.to_string())?;
    if json {
        println!("{}", strategies_json(&addr, &names));
    } else {
        // ⚠ ONE NAME PER LINE and nothing else — the same shape the engine's own `--list` prints,
        // so a script that piped one can pipe the other. The address goes in the `--json` document,
        // never on stdout in the plain mode.
        for name in &names {
            println!("{name}");
        }
    }
    Ok(())
}

// ---- templates ------------------------------------------------------------------------------

// The backtesthub's starters arrive as `(name, code)` rows: the `.rhai` files of its library marked `starter = true`
// (`vike_strategy::file::scan::starters`), which its `StrategyCatalog` serves to the Studio and to MCP's `list_templates` alike.
// A starter's NAME is its file's path under the library (`trend/sma_cross.rhai`): typeable bare, the one
// spelling this verb accepts, and the name `--strategy` runs it by.

/// One starter by its name, exactly. `None` for a name no row carries — answered by [`answer_templates`] with
/// the roster, never with a bare "not found".
fn find_template<'a>(rows: &'a [(String, String)], name: &str) -> Option<&'a (String, String)> {
    rows.iter().find(|(row, _)| row == name.trim())
}

/// `{ count, templates: [{ id, name, code }] }` — or, for one starter that was WRITTEN, the same
/// row plus the path.
///
/// ⚠ `name` is byte-identical to what `crates/vike-mcp/src/backtest_tools.rs`'s `tool_list_templates` emits
/// under that key (both read one catalogue), so an agent and a human cannot come to disagree about what a starter
/// is called. `id` is the spelling this verb accepts, the same name since the starters became library files: it
/// stays because a released field is only ever added to. `code` is the file's text verbatim.
pub(crate) fn templates_json(rows: &[(String, String)]) -> String {
    let templates: Vec<serde_json::Value> = rows
        .iter()
        .map(|(name, code)| serde_json::json!({ "id": name, "name": name, "code": code }))
        .collect();
    let doc = serde_json::json!({ "count": templates.len(), "templates": templates });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

/// `vike-trader backtest templates [NAME] [--write-strategy FILE] [--addr HOST:PORT] [--json]`: the starters of
/// the BACKTESTHUB's library ([`catalog`]), answered by [`answer_templates`]. The library is the daemon's, which
/// this machine need not hold.
pub(crate) fn run_templates(
    ctx: &Context<'_>,
    cli_address: Option<&str>,
    id: Option<&str>,
    write: Option<&str>,
    json: bool,
) -> CommandResult<()> {
    answer_templates(&catalog(ctx, cli_address)?.templates, id, write, json)
}

/// The answer of `backtest templates` over the served starters `rows`.
///
/// Three products from one verb, and each is the same question at a different grain: with no name it
/// is the ROSTER, with a name it is that starter's SOURCE, and with `--write-strategy` it is the
/// PATH it was saved to. Freqtrade's `new-strategy --template`, LEAN's `project-create` and Jesse's
/// `make-strategy` are the competitor shapes; the roster half is what none of them prints.
///
/// ⚠ **`--write-strategy` REFUSES AN EXISTING PATH**, which is the whole reason it exists beside a
/// shell redirect. `> my.rhai` clobbers, and the file it clobbers is a strategy somebody has been
/// editing — unrecoverable, from a flag typo. It is `--write-profile`'s rule
/// (`crate::cmd::backtest`'s `Args::write_profile`) for the same reason, and it is why `--out` was
/// NOT reused: that flag OVERWRITES on `ls` and `show`, and one flag with two clobber policies is a
/// trap whichever way a reader guesses.
fn answer_templates(
    rows: &[(String, String)],
    id: Option<&str>,
    write: Option<&str>,
    json: bool,
) -> CommandResult<()> {
    let Some(id) = id.map(str::trim).filter(|s| !s.is_empty()) else {
        // ⚠ A `--write-strategy` with nothing to write is a USAGE refusal rather than a roster
        // print: the operator asked for a file and would otherwise get a listing and exit 0, which
        // reads exactly like a write that happened.
        if let Some(path) = write {
            return Err(CliError::usage(
                RefusalCliFlag::WriteStrategyNeedsAStarter {
                    path: path.to_string(),
                    roster: template_roster(rows),
                }
                .rendered(),
            ));
        }
        if json {
            println!("{}", templates_json(rows));
        } else {
            // ⚠ ONE NAME PER LINE and nothing else — `run_strategies` above states the rule and this
            // is the same kind of answer, so a script that piped one can pipe the other.
            for (name, _) in rows {
                println!("{name}");
            }
        }
        return Ok(());
    };
    let row = find_template(rows, id).ok_or_else(|| {
        CliError::usage(format!(
            "no starter strategy named '{id}'. The ids are: {}",
            template_roster(rows)
        ))
    })?;
    let (name, code) = row;
    let Some(path) = write else {
        if json {
            println!("{}", templates_json(std::slice::from_ref(row)));
        } else {
            // The SOURCE verbatim and nothing around it, so `templates trend/sma_cross.rhai > s.rhai`
            // is the library file. `print!` rather than `println!`: the file already ends with a newline.
            print!("{code}");
        }
        return Ok(());
    };
    if std::path::Path::new(path).exists() {
        return Err(CliError::usage(
            RefusalCliFlag::WriteStrategyExists { path: path.to_string() }.rendered(),
        ));
    }
    std::fs::write(path, code).map_err(|e| {
        CliError::failed(
            RefusalCliFlag::WriteStrategyFailed { path: path.to_string(), io_error: e.to_string() }
                .rendered(),
        )
    })?;
    if json {
        let doc = serde_json::json!({ "id": name, "name": name, "written": path });
        println!(
            "{}",
            serde_json::to_string_pretty(&doc).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
        );
    } else {
        // The PATH alone, so `$(vike-trader backtest templates trend/sma_cross.rhai --write-strategy s.rhai)` is
        // usable.
        println!("{path}");
    }
    Ok(())
}

/// The names a refusal lists: the served roster itself.
fn template_roster(rows: &[(String, String)]) -> String {
    rows.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", ")
}

// ---- script-api -----------------------------------------------------------------------------

/// `vike-trader backtest script-api [--json] [--addr HOST:PORT]` — the whole callable surface.
///
/// The hooks, reads and verbs are the language reference this binary links (`vike_rhai::reference::rhai_rows`);
/// the indicator spellings are the SERVER's catalogue ([`catalog`]), its own `user_data/indicators`
/// included, because a script runs there and a spelling only this box installed is one it cannot call.
pub(crate) fn run_script_api(
    ctx: &Context<'_>,
    cli_address: Option<&str>,
    json: bool,
) -> CommandResult<()> {
    let indicators = callable_indicator_spellings(&catalog(ctx, cli_address)?);
    if json {
        println!("{}", host_api_json(&indicators));
        return Ok(());
    }
    print!("{}", render_host_api(&indicators));
    Ok(())
}

// ---- script-check ---------------------------------------------------------------------------

/// `{ script, ok, error, params }` — the MCP tool's two keys plus the file it judged.
///
/// ⚠ `ok` and `error` are spelled exactly as `crates/vike-mcp/src/backtest_tools.rs`'s `tool_validate_strategy` spells
/// them, because the two surfaces answer one question off one compile and a consumer should not
/// have to learn which one it is talking to. `params` is the COUNT the compile already produced,
/// never the list: `vike-trader backtest params --script` is the verb whose product is the list, and a
/// second copy of that document here would be two answers to one question.
pub(crate) fn check_json(path: &str, error: Option<&str>, params: usize) -> String {
    let doc = serde_json::json!({
        "script": path,
        "ok": error.is_none(),
        "error": error,
        "params": params,
    });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

/// `vike-trader backtest script-check --script <s.rhai> [--json] [--addr HOST:PORT]` — read the file
/// here, have the backtesthub compile it and run its top level once (`Request::CheckRhai`), and put
/// the answer in the EXIT CODE ([`answer_check`]).
///
/// A missing `--script` and an unreadable file are refused BEFORE the dial: neither is a verdict
/// about a script, and neither costs a socket. A call the server did not answer (no daemon, one older
/// than the check) is a failure through `CliError`, never a verdict.
///
/// ⚠ The server compiles through `vike_rhai::discover_params` rather than a bare `compile`: that path
/// compiles the script AND runs its top level exactly once, which is the error surface mounting the
/// strategy has. A bare `compile` would pass a script whose `param()` call raises, so "it checked"
/// would mean less than the operator thinks. `crates/vike-mcp/src/backtest_tools.rs`'s
/// `tool_validate_strategy` asks the same verb, so the agent and the human get one verdict.
pub(crate) fn run_script_check(
    ctx: &Context<'_>,
    cli_address: Option<&str>,
    script: Option<&str>,
    json: bool,
) -> CommandResult<Exit> {
    let path = script.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| {
        CliError::usage(
            "`backtest script-check` needs a script: --script <s.rhai>. The backtesthub compiles \
             that file and the answer is the exit code.",
        )
    })?;
    // An unreadable file is not a verdict about the script: nothing was compiled, so there is
    // nothing to print a diagnostic about. Same rung and same sentence `crate::cmd::backtest::params`' own
    // read uses, because it is the same failure.
    let src = std::fs::read_to_string(path)
        .map_err(|e| CliError::failed(format!("cannot read script {path}: {e}")))?;
    let (_, mut client) = dial(ctx, cli_address, Scope::Write)?;
    let verdict =
        client.check_rhai(&src).map_err(|e| e.to_string())?.map_err(|refused| refused.text);
    Ok(answer_check(path, &verdict, json))
}

/// The server's verdict on `path`, printed, and its rung.
///
/// # ⚠ A compile error is `Failed` (1), and the two rungs it is deliberately not
///
/// * NOT `Usage` (2). Rung 2 means the command line was wrong and re-running unchanged cannot
///   succeed. A script that does not compile was named correctly; the file is what has to change.
///   A MISSING `--script` is a genuine rung 2, and is the only one this verb produces.
/// * NOT `Breach` (6). That rung is a THRESHOLD verdict and
///   `crates/vike-trader/src/cmd/backtest/read/gate.rs`'s `rung` is its one producer; a compile failure is not
///   a breached criterion, and minting a second producer would blur the one rung a CI step
///   escalates on.
///
/// `1` is what `backtest params --script <bad>` already exits with for this very diagnostic
/// (`crate::cmd::backtest::params`' `run_script`), so one compile error has one number. A save hook or a
/// pre-commit reads any non-zero; what it must not have to do is tell a bad script from a bad
/// command line, and the ladder is what separates them.
///
/// # ⚠ Why the verdict goes to STDOUT and not through `CliError`
///
/// `crate::cmd::backtest::read::gate` argues it first: routing a verdict through `CliError` prints one stderr
/// line and throws the `--json` document away. This verb's product IS the diagnostic, so it is
/// printed in full on stdout in both modes and the rung is computed beside it — which is also why
/// this is the second arm of `execute_read` that returns an `Exit` rather than `()`.
pub(crate) fn answer_check(
    path: &str,
    verdict: &Result<Vec<(String, f64)>, String>,
    json: bool,
) -> Exit {
    match verdict {
        Ok(params) => {
            if json {
                println!("{}", check_json(path, None, params.len()));
            } else {
                println!("ok: {path} compiles ({} param() knob(s))", params.len());
            }
            Exit::Ok
        }
        Err(diag) => {
            if json {
                println!("{}", check_json(path, Some(diag.as_str()), 0));
            } else {
                println!("error: {path} does not compile");
                println!("{diag}");
            }
            Exit::Failed
        }
    }
}

#[path = "strategies_tests.rs"]
#[cfg(test)]
mod strategies_tests;
