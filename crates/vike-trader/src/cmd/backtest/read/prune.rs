//! `vike-trader backtest prune --dry-run` — the saved runs the backtesthub's retention (`config.saved_runs_per_strategy`
//! on the SERVER) would remove, listed, and nothing removed.
//!
//! The server answers it (`Request::ListPrunableRuns`, `vike_runs::RunRetention::runs_to_prune` over its runs and the
//! marks beside them), so the list is what its next save removes (apart from what that new run itself pushes over the
//! count). `--dry-run` is REQUIRED (`crate::cmd::backtest::read`'s `ReadCommand::into_args`): this verb deletes
//! nothing, and the daemon is the one remover. Without the row on the server the rule is off and nothing is listed.

use crate::cmd::backtest::read::ReadArgs;
use crate::cmd::backtest::read::{Context, source};
use crate::exit::CommandResult;

/// List what the server's retention would remove, on stdout (`--json`: one document).
pub(crate) fn run_prune(ctx: &Context<'_>, a: &ReadArgs) -> CommandResult<()> {
    let (mut client, _) = source::dial(ctx, a)?;
    let listed = client.prunable_runs().map_err(|e| e.to_string())?;
    let Some(keep) = listed.keep_per_strategy else {
        if a.json {
            print_json(&serde_json::json!({ "schema": 1, "keep_per_strategy": null, "runs": [] }));
        } else {
            println!(
                "config.saved_runs_per_strategy is not set on the backtesthub: the saved-run retention is off and \
                 it removes no saved run"
            );
        }
        return Ok(());
    };
    if a.json {
        let rows: Vec<serde_json::Value> = listed
            .runs
            .iter()
            .map(|run| {
                serde_json::json!({
                    "run_id": run.run_id,
                    "strategy_file": run.strategy_file,
                    "finished_at": run.finished_ms.map(source::rfc3339_of),
                })
            })
            .collect();
        print_json(&serde_json::json!({ "schema": 1, "keep_per_strategy": keep, "runs": rows }));
        return Ok(());
    }
    println!(
        "config.saved_runs_per_strategy = {keep}: {} saved run(s) would be removed (--dry-run: none was)",
        listed.runs.len()
    );
    for run in &listed.runs {
        let finished = run.finished_ms.map_or_else(|| "?".to_string(), source::rfc3339_of);
        println!("  {}  {finished}  {}", run.run_id, run.strategy_file);
    }
    Ok(())
}

fn print_json(doc: &serde_json::Value) {
    match serde_json::to_string_pretty(doc) {
        Ok(text) => println!("{text}"),
        // A document that cannot be serialized is a bug here, not the user's: say so rather than print half of one.
        Err(e) => eprintln!("vike-trader backtest prune: cannot render the JSON document: {e}"),
    }
}
