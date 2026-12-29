//! `vike-trader backtest params [--script PATH | --strategy FILE] [--addr HOST:PORT]` — **what knobs
//! exist**, as the backtesthub reads them (spec §8.5). No store, no engine, no profile.
//!
//! Two sources, one verb, because the question is the same one: `--script` sends a Rhai file's TEXT
//! to the backtesthub, which discovers its `param(name, default)` calls by running its top level once
//! (`Request::CheckRhai`, the compile a mount makes; this is `backtest --list-params`, re-homed), and
//! `--strategy` reads a strategy FILE of the backtesthub's `strategies/` folder
//! (`Request::ReadStrategyFile`) and its header's `[params.*]` declarations
//! (`vike_strategy::file::StrategyFileHeader`, parsed here as the Studio parses it): the file is the
//! path a profile's `[strategy] file` names on that server. Both dial through
//! `crate::cmd::backtest::strategies`'s `dial`, so no backtesthub is that refusal on the CONNECT rung.
//!
//! ⚠ **The two answers are different shapes and the `--json` document says which it is.** A Rhai
//! knob's default is an `f64` — `CheckRhai` answers `Vec<(String, f64)>`, so a `param()` is
//! numeric-only — while a declared key carries its header TYPE and, where the header states one, a
//! default of that type. One document with a `source` discriminator beats two documents nobody can
//! tell apart.
//!
//! ⚠ A header with no `[params]` declares that the file accepts NO key, and that is what is printed:
//! it is the file's own rule (`vike_strategy::file`'s format note), not a gap in this answer. The
//! missing half §8.5 names — parameters can be SEEN and not SET — is `run --param`.

use vike_hub_protocol::auth::Scope;
use vike_strategy::file::StrategyFileHeader;

use crate::cmd::backtest::read::Context;
use crate::cmd::backtest::strategies::dial;
use crate::exit::{CliError, CommandResult};
use crate::refusals::RefusalCliFlag;

pub(crate) fn strategy_json(file: &str, header: &StrategyFileHeader) -> String {
    let params: Vec<serde_json::Value> = header
        .params
        .iter()
        .map(|(k, p)| {
            serde_json::json!({
                "name": k,
                "type": p.r#type.word(),
                "default": p.default.as_ref().map(ToString::to_string),
            })
        })
        .collect();
    let doc = serde_json::json!({ "source": "strategy", "strategy": file, "params": params });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

pub(crate) fn script_json(path: &str, params: &[(String, f64)]) -> String {
    let rows: Vec<serde_json::Value> =
        params.iter().map(|(n, d)| serde_json::json!({ "name": n, "default": d })).collect();
    let doc = serde_json::json!({ "source": "script", "script": path, "params": rows });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

/// Exactly one source is refused BEFORE the dial: a bad command line costs no socket.
pub(crate) fn run_params(
    ctx: &Context<'_>,
    cli_address: Option<&str>,
    script: Option<&str>,
    strategy: Option<&str>,
    json: bool,
) -> CommandResult<()> {
    match (script, strategy) {
        (Some(_), Some(_)) => Err(CliError::usage(RefusalCliFlag::ScriptAndStrategy.rendered())),
        (None, None) => Err(CliError::usage(RefusalCliFlag::ParamsNeedsASource.rendered())),
        (Some(path), None) => run_script(ctx, cli_address, path, json),
        (None, Some(file)) => run_strategy(ctx, cli_address, file, json),
    }
}

/// The file is read HERE (an unreadable one is refused before the dial) and its text compiled THERE.
fn run_script(
    ctx: &Context<'_>,
    cli_address: Option<&str>,
    path: &str,
    json: bool,
) -> CommandResult<()> {
    let src = std::fs::read_to_string(path).map_err(|e| {
        CliError::failed(
            RefusalCliFlag::ScriptUnreadable { path: path.to_string(), io_error: e.to_string() }
                .rendered(),
        )
    })?;
    let (_, mut client) = dial(ctx, cli_address, Scope::Write)?;
    let params = client.check_rhai(&src).map_err(|e| e.to_string())?.map_err(|refused| {
        CliError::failed(RefusalCliFlag::ScriptDoesNotCompile { err: refused.text }.rendered())
    })?;
    print_script_params(path, &params, json);
    Ok(())
}

fn print_script_params(path: &str, params: &[(String, f64)], json: bool) {
    if json {
        println!("{}", script_json(path, params));
        return;
    }
    if params.is_empty() {
        println!("(no tunable params — the script declares no param(name, default) calls)");
    }
    for (name, default) in params {
        println!("{name} = {default}");
    }
}

/// The header of the backtesthub's `file`. A file the daemon does not serve (outside its folder, a
/// link, not there) is the daemon's own sentence, on the failed rung.
fn run_strategy(
    ctx: &Context<'_>,
    cli_address: Option<&str>,
    file: &str,
    json: bool,
) -> CommandResult<()> {
    let (_, mut client) = dial(ctx, cli_address, Scope::Read)?;
    let text = client.read_strategy_file(file).map_err(|e| e.to_string())?;
    let header =
        StrategyFileHeader::parse(&text).map_err(|e| CliError::failed(format!("{file}: {e}")))?;
    print_strategy_params(file, &header, json);
    Ok(())
}

fn print_strategy_params(file: &str, header: &StrategyFileHeader, json: bool) {
    if json {
        println!("{}", strategy_json(file, header));
        return;
    }
    if header.params.is_empty() {
        println!("{file}: accepts no key (its header declares no [params])");
    }
    for (k, p) in &header.params {
        match &p.default {
            Some(d) => println!("{k} : {} = {d}", p.r#type.word()),
            None => println!("{k} : {}", p.r#type.word()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "//! ```toml\n//! [strategy]\n//! [params.qty]\n//! type = \"number\"\n\
                          //! default = 1.0\n//! [params.symbol]\n//! type = \"text\"\n//! ```\n";

    /// A context that names no project and no address: every case here is refused before a dial.
    fn no_project() -> Context<'static> {
        Context {
            runs_root: None,
            marks_root: None,
            configured_address: None,
            hub_proxy: None,
            keys: None,
            scratch_root: None,
        }
    }

    /// A file's declared keys come back in header order, each with its type word and default.
    #[test]
    fn a_strategy_file_answers_with_its_declared_keys() {
        let header = StrategyFileHeader::parse(HEADER).expect("the header parses");
        let doc: serde_json::Value =
            serde_json::from_str(&strategy_json("trend/demo.rs", &header)).unwrap();
        assert_eq!(doc["source"], serde_json::json!("strategy"));
        assert_eq!(doc["strategy"], serde_json::json!("trend/demo.rs"));
        assert_eq!(doc["params"][0]["name"], serde_json::json!("qty"));
        assert_eq!(doc["params"][0]["type"], serde_json::json!("number"));
        assert_eq!(doc["params"][0]["default"], serde_json::json!("1.0"));
        assert_eq!(doc["params"][1]["type"], serde_json::json!("text"));
        print_strategy_params("trend/demo.rs", &header, false);
    }

    #[test]
    fn exactly_one_of_script_and_strategy_is_required() {
        let ctx = no_project();
        let e = run_params(&ctx, None, None, None, false).expect_err("neither");
        assert_eq!(e.exit, crate::exit::Exit::Usage);
        assert!(e.message.contains("--script"), "{}", e.message);
        assert!(e.message.contains("--strategy"), "{}", e.message);

        let e = run_params(&ctx, None, Some("s.rhai"), Some("trend/buy_hold.rs"), false)
            .expect_err("both");
        assert_eq!(e.exit, crate::exit::Exit::Usage);
    }

    /// An unreadable script is refused before any dial, naming the file: nothing reached a server.
    #[test]
    fn an_unreadable_script_is_refused_before_the_dial() {
        let e = run_params(&no_project(), None, Some("no-such-params-script.rhai"), None, false)
            .expect_err("unreadable");
        assert_eq!(e.exit, crate::exit::Exit::Failed);
        assert!(e.message.contains("no-such-params-script.rhai"), "{}", e.message);
    }

    /// ⚠ A Rhai knob's default is an `f64` — `CheckRhai` answers `Vec<(String, f64)>` — so the
    /// `--json` document emits NUMBERS, never typed values. A declared key carries its header TYPE
    /// instead, and the two documents say which they are so nobody writes one parser for both.
    #[test]
    fn the_json_documents_declare_which_shape_they_are() {
        let doc: serde_json::Value =
            serde_json::from_str(&script_json("s.rhai", &[("threshold".to_string(), 60.0)]))
                .unwrap();
        assert_eq!(doc["source"], serde_json::json!("script"));
        assert!(doc["params"][0]["default"].is_number(), "a Rhai knob's default is a NUMBER");
    }
}
