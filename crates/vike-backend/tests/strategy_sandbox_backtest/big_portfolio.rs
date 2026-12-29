//! **A Studio run of a BIG portfolio is saved** (the 12-18 result-columns spec's side finding 1, its design A1 and the
//! owner's ruling on the report's closed rows of 2026-12-18): sixteen symbols of a million one-minute bars each, the
//! summarized run a Studio sends, through a SAVING hub whose `.rs` file runs in its real sandboxed child. Its saved run
//! was 96.7 MB on the child's pipe, past the 64 MiB frame cap, so the run was answered with no saved run and only a
//! line on stderr said why. Now its report's closed rows cross in columns and list their first 50,000, its trade
//! ledger stays in the child, and the run is saved: its report names every closed row and lists the first ones, its
//! trades keep the bounded prefix of every trade it closed. Ignored (about a minute of a lane's CPU, 5 GB of the
//! child's memory):
//!
//! ```text
//! cargo test --release -p vike-backend --test strategy_sandbox_backtest -- --ignored a_big_portfolio_is_saved
//! ```

use std::sync::Arc;

use vike_backtesthub::test_support::spawn_hub_over_saving_to;
use vike_backtesthub_client::proto::{Request, Response};
use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::{SeriesOrigin, Venue};

use super::strategy_file::{
    FILE, ask, build_the_artifact, enter_a_project_holding, use_the_multicall_as_the_sandbox,
};

/// The portfolio's symbols, and the one-minute bars of each.
const SYMBOLS: usize = 16;
const BARS: usize = 1_000_000;

#[test]
#[ignore = "a minute of CPU and 5 GB: run it alone with --ignored, release build, on a lane"]
fn a_big_portfolio_is_saved() {
    let _ = vike_boot::descriptors::mark_inherited_close_on_exec();
    let artifact = build_the_artifact();
    let (_project, strategies, restore) = enter_a_project_holding(&artifact);
    use_the_multicall_as_the_sandbox();
    let (symbols, bars) = (SYMBOLS, BARS);
    let names: Vec<String> = (0..symbols).map(|i| format!("S{i:02}USDT")).collect();
    let store = HistoryStoreMemory::new();
    for name in &names {
        let rows = vike_studio_core::test_support::walk::random_walk_bars(
            bars,
            60_000,
            Some(name.as_str()),
        );
        let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
        store
            .append_bars(SeriesOrigin::venue(Venue::Binance), name, minute, &rows, None)
            .expect("seed bars");
    }
    let list: Vec<String> = names.iter().map(|s| format!("{s:?}")).collect();
    let mut profile = format!(
        "[data]\nvenue = \"binance\"\nsymbols = [{}]\nkind = \"bar\"\ninterval = \"1m\"\nfrom = \"0\"\n\
         to = \"{}\"\n\n[account]\ncash = 1000000.0\n\n[report]\nclosed_trades_list = true\n",
        list.join(", "),
        (bars as i64 + 2) * 60_000
    );
    for name in &names {
        profile.push_str(&format!(
            "\n[[mounts]]\nsymbols = [{name:?}]\n[mounts.strategy]\nfile = \"{FILE}\"\n\
             [mounts.strategy.params]\nevery = 20\npause_ms = 0\nsize = {{ order_units = 1.0 }}\n"
        ));
    }
    let folder = tempfile::tempdir().expect("a folder");
    let runs = folder.path().join("runs").join("runs.db");
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(store);
    let hub = spawn_hub_over_saving_to(store, strategies, runs.clone());
    let run = Request::Summarized(Box::new(Request::RunBacktest(profile)));
    let summary = match ask(hub, &run) {
        Response::RunSummary(summary) => summary,
        other => panic!("the portfolio answers its summary: {other:?}"),
    };
    assert!(!summary.saved_run.is_empty(), "the portfolio was SAVED");
    let dir = vike_runs::finished_run_dir(&runs, &summary.saved_run).expect("the saved run");
    let report = vike_runs::read_document(&dir, vike_runs::REPORT_FILE).expect("its report");
    let report: serde_json::Value = serde_json::from_slice(&report).expect("a report");
    let closed = &report["closed_trades"];
    let rows = closed["all"]["trades"].as_u64().expect("its closed rows counted") as usize;
    let listed = closed["trades"].as_array().map_or(0, Vec::len);
    assert_eq!(listed, rows.min(vike_runs::MAX_TRADES), "the first closed rows are listed");
    let named = closed.get("trades_of").and_then(serde_json::Value::as_u64);
    assert_eq!(named, (rows > listed).then_some(rows as u64), "and the cut names all of them");
    let ledger = vike_runs::read_trades(&dir).expect("its trades");
    assert_eq!(ledger.source_len, summary.n_trades, "every trade the run closed is counted");
    assert_eq!(ledger.trades.len(), summary.n_trades.min(vike_runs::MAX_TRADES));
    println!(
        "BIG_PORTFOLIO saved {} ({symbols} x {bars} bars): {} trades, {listed} of {rows} closed rows listed",
        summary.saved_run, summary.n_trades
    );
    std::env::set_current_dir(restore).expect("restore the working directory");
}
