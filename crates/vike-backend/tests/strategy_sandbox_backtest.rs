//! **A sandboxed run writes the bytes the in-process run writes** (plan 2b, F4): one strategy FILE, the
//! same requests, answered once in THIS process (the artifact loaded by hand, the hub's own dispatch over
//! the strategy files a sandboxed child answers with) and once by a real hub whose route hands them to a
//! `vike-backend strategy-sandbox` child. The answers' frame bodies must be equal byte for byte: a single
//! run, an 8-point search and a walk-forward, each a profile run (a Studio sends one too since its own verbs were
//! retired, the research-cloud plan's row 5.4).
//!
//! The in-process half names the loader, which `tests/strategy_file_run.rs` forbids itself so that it
//! proves the production route; that is why this is a separate file.
//!
//! A Rhai script (decision 0281's amendment of 2026-12-10) is proven the same way, through the same hub: every shipped
//! starter as an editor buffer, a `.rhai` file through the four verbs, and a script's check. Both proofs run each request
//! twice, the child's bulk once through its pipe and once through SHARED MEMORY
//! (`vike_backtesthub::strategy_sandbox::bulk::use_shared_memory`): the bytes are the in-process run's either way.
//! A portfolio mixing a `.rhai` and a `.rs` file runs in one child, each mount as its own portfolio runs it.
//!
//! [`measure_the_sandboxs_spawn_and_data_cost`] is the run-cost MEASUREMENT, `rhai_cost`'s
//! `measure_a_rhai_runs_cost_by_part` a Rhai script's, `shipped`'s `every_shipped_strategy_runs_in_its_jail` runs
//! every shipped strategy file in its jail, and `big_portfolio`'s `a_big_portfolio_is_saved` saves a Studio run of
//! sixteen symbols of a million bars each (all ignored; run one alone, naming it after `--ignored`):
//!
//! ```text
//! LANE=the build runner MSYS_NO_PATHCONV=1 just the CI box <branch> cargo test --release -p vike-backend --test strategy_sandbox_backtest -- --ignored --nocapture
//! ```
#![cfg(all(feature = "vike-strategy-sandbox", target_os = "linux"))]

#[path = "support/strategy_file.rs"]
mod strategy_file;

#[path = "strategy_sandbox_backtest/rhai_cost.rs"]
mod rhai_cost;

#[path = "strategy_sandbox_backtest/shipped.rs"]
mod shipped;

#[path = "strategy_sandbox_backtest/big_portfolio.rs"]
mod big_portfolio;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_backtesthub::strategy_sandbox::bulk::use_shared_memory;
use vike_backtesthub::test_support::{
    DayStamps, answer_here_reading, answer_in_a_child, answer_in_this_process, spawn_hub_over,
    stamping,
};
use vike_backtesthub_client::proto::{Request, Response};
use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_math::statistics::high_median_of_sorted;
use vike_model::Strategy;
use vike_simulator::OrderBrokerSimulator;

use strategy_file::{
    FILE, SOURCE, ask, ask_raw, build_the_artifact, enter_a_project_holding, file_profile,
    sandbox_children_once_reaped, seeded_store, use_the_multicall_as_the_sandbox,
};

/// The artifact loaded in THIS process, as the child loads it: the build the in-process half runs, asking the
/// file's own `refuse` first as the child's build does (`crates/vike-strategy-sandbox/src/lib.rs`'s
/// `backtest_verb`).
fn loaded_here(artifact: &Path) -> vike_backtesthub::studio_run::StrategyFileBuild {
    let vtable = vike_rust_strategy::loader::load(artifact).expect("load in this process").vtable;
    Box::new(move |params_toml: &str, facts_json: &str| {
        if let Some(why) = vike_rust_strategy::host::refusal(&vtable, params_toml) {
            return Err(why);
        }
        Ok(Box::new(vike_rust_strategy::host::StrategyFileHost::new(
            vtable,
            params_toml,
            facts_json,
        )) as Box<dyn Strategy<OrderBrokerSimulator>>)
    })
}

/// The first byte two bodies differ at, for a failure a reader can act on.
fn first_difference(a: &[u8], b: &[u8]) -> String {
    let at = a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
    let window = |s: &[u8]| {
        String::from_utf8_lossy(&s[at.saturating_sub(80).min(s.len())..(at + 80).min(s.len())])
            .into_owned()
    };
    format!(
        "lengths {} vs {}; first difference at byte {at}:\n  {}\n  {}",
        a.len(),
        b.len(),
        window(a),
        window(b)
    )
}

/// The starters of this checkout's strategy library, `(path, text)`: what a hub over it serves.
fn checkout_starters() -> Vec<(String, String)> {
    let library = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    vike_backtesthub::test_support::library_starters(&library)
}

/// A profile over the seeded walk naming [`FILE`], with `extra` appended (a `[paramscan]` grid, a `[walkforward]`
/// table).
fn profile(extra: &str) -> String {
    // `[report] closed_trades_list`: the run keeps its trade list, which these runs read (decision 0078's amendment
    // of 2026-12-28).
    format!(
        "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\ninterval = \"1m\"\n\
         from = \"0\"\nto = \"100000000\"\n\n[account]\ninitial_capital = 100000.0\n\n\
         [report]\nclosed_trades_list = true\n\n[strategy]\nfile = \
         \"{FILE}\"\n[strategy.params]\nevery = 5\n{extra}"
    )
}

/// A search of [`profile`] over `every`'s `values`.
fn search(values: &str) -> Request {
    Request::RunParamscanProfile {
        profile_toml: profile(&format!("\n[paramscan]\nevery = [{values}]\n")),
        rank_by: None,
        search: None,
    }
}

/// A walk-forward of [`profile`] over four anchored windows.
fn walk() -> Request {
    Request::RunWalkforwardProfile { profile_toml: profile("\n[walkforward]\nn_splits = 4\n") }
}

/// A run's whole equity curve and its times, as the hub at `address` holds it under `run` (a held run's name or a
/// saved run's id: every hub of this process shares the held runs).
fn whole_curve(address: std::net::SocketAddr, run: &str) -> (Vec<u64>, Vec<i64>) {
    match ask(address, &Request::ReadCurve { run: run.to_string(), page: 0, page_size: 500_000 }) {
        Response::CurvePage(page) => {
            (page.equity.iter().map(|v| v.to_bits()).collect(), page.timestamp)
        }
        other => panic!("{run}: the hub holds a whole curve: {other:?}"),
    }
}

#[test]
fn a_sandboxed_run_writes_the_bytes_the_in_process_run_writes() {
    // This test plays the hub, so it runs the boot's step 0 first, as a root does: no descriptor it
    // inherited (CI's runner hands it a pipe) reaches the strategy process, which would refuse it.
    let _ = vike_boot::descriptors::mark_inherited_close_on_exec();
    let artifact = build_the_artifact();
    let (_project, strategies, restore) = enter_a_project_holding(&artifact);
    use_the_multicall_as_the_sandbox();
    let store = seeded_store(400);
    let address = spawn_hub_over(Arc::clone(&store), strategies.clone());

    let requests = [Request::RunBacktest(profile("")), search("3, 4, 5, 7, 9, 11, 13, 17"), walk()];
    for (shared, request) in
        [false, true].into_iter().flat_map(|s| requests.iter().map(move |r| (s, r)))
    {
        use_shared_memory(shared);
        let here = answer_in_this_process(
            request.clone(),
            &store,
            loaded_here(&artifact),
            SOURCE.to_string(),
        );
        let here = serde_json::to_vec(&here).expect("encode the in-process answer");
        let there = ask_raw(address, request);
        assert!(
            there == here,
            "the sandboxed answer (shared memory: {shared}) differs from the in-process one: {}",
            first_difference(&there, &here)
        );
        // Not two equal refusals: each answer is the run it asked for.
        match serde_json::from_slice::<Response>(&there).expect("decode") {
            Response::Report(report) => {
                let json = report.whole_text().expect("its document");
                let report: serde_json::Value = serde_json::from_str(&json).expect("a report");
                assert!(report["n_trades"].as_u64().is_some_and(|n| n > 0), "the run traded");
            }
            Response::ParamscanReport(report) => {
                let json = report.whole_text().expect("its document");
                let report: serde_json::Value = serde_json::from_str(&json).expect("a report");
                assert_eq!(report["rows"].as_array().map(Vec::len), Some(8), "eight points");
            }
            Response::WalkforwardReport(_) => {}
            other => panic!("not a run: {other:?}"),
        }
        println!("identical (shared memory: {shared}): {} bytes", there.len());
    }
    match ask(address, &Request::RunBacktest(profile(""))) {
        Response::Report(_) => {}
        other => panic!("{FILE} must run on a second request too: {other:?}"),
    }
    // A SUMMARIZED run of the file (decision 0078's amendment of 2026-11-16, what a Studio Run sends): run in the
    // child, then summarized by the hub, which holds its trades. Its summary, trades and whole curve are the
    // in-process summarized run's (held in this process too, so the hub reads both by name).
    let run = Request::Summarized(Box::new(Request::RunBacktest(profile(""))));
    let Response::RunSummary(local) =
        answer_in_this_process(run.clone(), &store, loaded_here(&artifact), SOURCE.to_string())
    else {
        panic!("the in-process run answers its summary");
    };
    for shared in [false, true] {
        use_shared_memory(shared);
        let Response::RunSummary(summary) = ask(address, &run) else {
            panic!("a summarized run of {FILE} answers its summary");
        };
        assert_eq!(
            (summary.curve.clone(), summary.n_trades),
            (local.curve.clone(), local.n_trades)
        );
        // Its WHOLE curve (decision 0078's amendment of 2026-11-18): streamed up by the child in parts, held by
        // the hub, read back in one page, as long as the summary says (the in-process run held nothing: no job
        // asked for it).
        let (equity, times) = whole_curve(address, &summary.run);
        assert_eq!(
            equity.len(),
            summary.curve_len,
            "the child's whole curve, held by the hub ({shared})"
        );
        assert_eq!(times.len(), equity.len());
        let trades = match ask(
            address,
            &Request::ReadTrades {
                run: summary.run.clone(),
                point: None,
                page: 0,
                page_size: 1000,
            },
        ) {
            Response::TradesPage(page) => page.trades,
            other => panic!("the hub holds the run's trades: {other:?}"),
        };
        assert_eq!(
            trades.len(),
            summary.n_trades.min(1000),
            "the sandboxed run's trades ({shared})"
        );
    }
    a_summarized_walk_forward_carries_its_times_out_of_the_child(address);
    the_funding_switch_reaches_the_child(strategies.clone());
    a_summarized_profile_search_hands_up_its_rows_through_the_child(
        address,
        &store,
        &artifact,
        strategies.clone(),
    );
    a_pinned_run_is_held_and_saved_as_its_log(address, &store, strategies.clone());
    a_two_mount_portfolio_runs_in_one_child(strategies.clone(), &artifact);
    a_rhai_script_runs_in_its_child_with_the_bytes_it_had_here(&store, strategies.clone());
    a_mixed_portfolio_runs_in_one_jailed_child(strategies.clone());
    a_saving_hub_saves_every_run_its_child_answered(address, &store, strategies);
    assert!(sandbox_children_once_reaped().is_empty(), "no child outlives the request it served");
    std::env::set_current_dir(restore).expect("restore the working directory");
}

/// Binance BTCUSDT and ETHUSDT, 400 one-minute random-walk bars each: what a portfolio here runs over.
fn two_symbol_store() -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    for symbol in ["BTCUSDT", "ETHUSDT"] {
        let bars =
            vike_studio_core::test_support::walk::random_walk_bars(400, 60_000, Some(symbol));
        store
            .append_bars(
                SeriesOrigin::venue(Venue::Binance),
                symbol,
                BarInterval::Time { count: 1, unit: TimeUnit::Minute },
                &bars,
                None,
            )
            .expect("seed bars");
    }
    Arc::new(store)
}

/// **A `[[mounts]]` PORTFOLIO of two `.rs` mounts runs in ONE sandboxed child** (decision 0300, decision 0281): the
/// file twice, each mount on its own symbol with its own params (`every` 5 and 7), answered by a real hub's child
/// with the bytes this process writes with each mount's file loaded here, and its report's mount table carrying
/// each mount's own trades on its own symbol.
fn a_two_mount_portfolio_runs_in_one_child(strategies: std::path::PathBuf, artifact: &Path) {
    let store = two_symbol_store();
    let address = spawn_hub_over(Arc::clone(&store), strategies);
    let mount = |symbol: &str, every: i64| {
        format!(
            "\n[[mounts]]\nsymbols = [\"{symbol}\"]\n[mounts.strategy]\nfile = \"{FILE}\"\n\
             [mounts.strategy.params]\nevery = {every}\n"
        )
    };
    let profile = format!(
        "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\", \"ETHUSDT\"]\nkind = \"bar\"\n\
         interval = \"1m\"\nfrom = \"0\"\nto = \"100000000\"\n\n[account]\ninitial_capital = 100000.0\n{}{}",
        mount("BTCUSDT", 5),
        mount("ETHUSDT", 7)
    );
    let request = Request::RunBacktest(profile);
    let here = vike_backtesthub::test_support::answer_in_this_process_of_mounts(
        request.clone(),
        &store,
        vec![
            (loaded_here(artifact), SOURCE.to_string()),
            (loaded_here(artifact), SOURCE.to_string()),
        ],
    );
    let here = serde_json::to_vec(&here).expect("encode the in-process answer");
    let there = ask_raw(address, &request);
    assert!(
        there == here,
        "the sandboxed portfolio differs from the in-process one: {}",
        first_difference(&there, &here)
    );
    let Response::Report(report) = serde_json::from_slice::<Response>(&there).expect("decode")
    else {
        panic!("a portfolio answers its report: {}", String::from_utf8_lossy(&there));
    };
    let report: serde_json::Value =
        serde_json::from_str(&report.whole_text().expect("its document")).expect("a report");
    let rows = report["mounts"]["rows"].as_array().expect("the report's mount table");
    assert_eq!(rows.len(), 2, "{report}");
    for (row, symbol) in rows.iter().zip(["BTCUSDT", "ETHUSDT"]) {
        assert_eq!(row["symbols"], serde_json::json!([symbol]), "{row}");
        assert!(row["n_trades"].as_u64().is_some_and(|n| n > 0), "each mount trades: {row}");
    }
    assert_ne!(rows[0]["n_trades"], rows[1]["n_trades"], "each mount ran its own params");
    assert_eq!(report["strategy_file"], serde_json::json!(format!("{FILE} + {FILE}")));
}

/// **A summarized walk-forward of a `.rs` file carries its dates out of the sandboxed child** (2026-11-20): the
/// stitched curve's times live in memory only (`WalkforwardResults::equity_timestamp` is never serialized), so the
/// walk must be summarized IN the child, where they are, and its summary must reach the client with one time per
/// thinned point, inside the slice, in order, and each window's dates beside its bars.
fn a_summarized_walk_forward_carries_its_times_out_of_the_child(address: std::net::SocketAddr) {
    let Response::WalkforwardSummary(summary) =
        ask(address, &Request::Summarized(Box::new(walk())))
    else {
        panic!("a summarized walk-forward of {FILE} answers its summary");
    };
    let times = &summary.equity_curve_timestamp;
    assert!(!times.is_empty(), "the child's summary carries the stitched curve's times");
    assert_eq!(times.len(), summary.equity_curve.len(), "one time per thinned point");
    assert!(times.windows(2).all(|pair| pair[0] <= pair[1]), "in time order");
    for step in &summary.steps {
        let window = step.window_times.expect("each window carries its dates");
        assert!(window.test_start <= window.test_end, "{window:?}");
        assert!(times[0] <= window.test_end && window.test_start <= times[times.len() - 1]);
    }
}

/// **The funding switch reaches the sandboxed child** (2026-11-20): the file on a perpetual whose store holds funding
/// settlements pays none with `[run] attach_funding` OFF or absent (off since 2026-11-21) and some with it ON, so
/// the profile's switch reaches the child rather than being dropped.
fn the_funding_switch_reaches_the_child(strategies: std::path::PathBuf) {
    const PERP: &str = "BTCUSDT.P";
    let hour = 3_600_000;
    let store = HistoryStoreMemory::new();
    let bars = vike_studio_core::test_support::walk::random_walk_bars(48, hour, Some(PERP));
    // A settlement every 8 hours, its mark the bar's close: `perp_metrics` rows (decision 0328).
    let settlements: Vec<_> = bars
        .iter()
        .step_by(8)
        .skip(1)
        .map(|bar| vike_marketdata::PerpMetric {
            ts: bar.timestamp,
            funding_rate: Some(1e-3),
            mark: Some(bar.close),
            ..vike_marketdata::PerpMetric::default()
        })
        .collect();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Bybit),
            PERP,
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &bars,
            None,
        )
        .expect("seed bars");
    store
        .append_perp_metrics(SeriesOrigin::venue(Venue::Bybit), PERP, &settlements, None)
        .expect("seed funding");
    let address = spawn_hub_over(Arc::new(store), strategies);
    let funding_paid = |attach_funding: Option<bool>| {
        let switch =
            attach_funding.map_or(String::new(), |on| format!("[run]\nattach_funding = {on}\n"));
        let profile = format!(
            "[data]\nvenue = \"bybit\"\nsymbols = [\"{PERP}\"]\nkind = \"bar\"\ninterval = \"1h\"\nfrom = \"\"\n\
             to = \"\"\n\n[account]\ninitial_capital = 10000.0\n{switch}\n[strategy]\nfile = \"{FILE}\"\n\
             [strategy.params]\nevery = 3\n"
        );
        match ask(address, &Request::RunBacktest(profile)) {
            Response::Report(report) => {
                let json = report.whole_text().expect("its document");
                let report: serde_json::Value = serde_json::from_str(&json).expect("a report");
                // An unpaid run's report may leave the key out.
                report["funding_paid"].as_f64().unwrap_or(0.0)
            }
            other => panic!("the file runs on the perpetual: {other:?}"),
        }
    };
    assert_eq!(funding_paid(Some(false)), 0.0, "switched off in the child: no funding");
    assert_eq!(funding_paid(None), 0.0, "absent in the child: no funding");
    assert_ne!(funding_paid(Some(true)), 0.0, "switched on: the stored settlements are charged");
}

/// Book W35 through a REAL sandboxed child (the owner's word: every `.rs` backtest is a run): a SAVING hub answers each
/// profile verb of the file with the bytes the plain hub (`plain`) writes, and keeps one run per request, kind
/// `backtest`, its protocol and the file under `detail`. Each single run keeps the trade ledger its child sent up (the
/// summarized Run's included: the child summarized it, and its saved run came up in its own frame).
fn a_saving_hub_saves_every_run_its_child_answered(
    plain: std::net::SocketAddr,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    strategies: std::path::PathBuf,
) {
    let folder = tempfile::tempdir().expect("a folder");
    let runs = folder.path().join("runs").join("runs.db");
    let saving = vike_backtesthub::test_support::spawn_hub_over_saving_to(
        Arc::clone(store),
        strategies,
        runs.clone(),
    );
    let requests = [Request::RunBacktest(profile("")), search("3, 5, 9"), walk()];
    for request in &requests {
        let (saved, unsaved) = (ask_raw(saving, request), ask_raw(plain, request));
        assert!(
            saved == unsaved,
            "saving changed the answer: {}",
            first_difference(&saved, &unsaved)
        );
    }
    let run = Request::RunBacktest(profile(""));
    let Response::RunSummary(summary) = ask(saving, &Request::Summarized(Box::new(run))) else {
        panic!("the saving hub answers a summarized Run with its summary");
    };
    // A memory store stamps no day, so nothing pins the bars: the child sent its curve, and the saved run keeps it.
    let kept = vike_runs::finished_run_dir(&runs, &summary.saved_run).expect("the Run's run");
    assert!(vike_runs::read_equity_curve(&kept).is_ok(), "an unpinned run keeps its curve file");
    assert!(vike_runs::read_equity_log(&kept).is_err(), "and no log");

    let scan = vike_runs::scan_runs(&runs);
    assert!(scan.diagnostics.is_empty(), "{:?}", scan.diagnostics);
    let mut protocols = Vec::new();
    for run in &scan.runs {
        assert_eq!(run.manifest.kind, vike_runs::BACKTEST_RUN_KIND);
        assert_eq!(run.manifest.strategy_file(), Some(FILE), "counted under the file");
        // The file's `println!` crossed the child's reason pipe into the run's own file, not the hub's log.
        let output = vike_runs::read_run_file(&run.dir, vike_runs::SCRIPT_OUTPUT_FILE)
            .expect("the child's script output was saved");
        let output = String::from_utf8_lossy(&output);
        assert!(output.contains("pulse: first bar at"), "{output}");
        let protocol = run.manifest.detail["protocol"].as_str().expect("a protocol").to_string();
        if protocol == "single" {
            let ledger = vike_runs::read_trades(&run.dir).expect("the child's ledger was saved");
            assert!(!ledger.trades.is_empty(), "the run traded, and its trades came up whole");
            // Its equity series crossed the child's pipe in the report's own frame, as its ledger did.
            let series = vike_runs::read_series(&run.dir).expect("the child's series was saved");
            assert!(!series.equity.is_empty(), "the run's curve came up beside its report");
        }
        protocols.push(protocol);
    }
    protocols.sort();
    assert_eq!(protocols, ["paramscan", "single", "single", "walkforward"]);
    assert!(summary.n_trades > 0, "the summarized Run traded");
}

/// **The hub holds a pinned run's event log, not its curve** (decision 0078's amendment of 2026-11-19 on what the hub
/// holds), through a REAL sandboxed child: over a store that stamps every day of its bars, settled, a summarized single
/// run's child sends its log in its curve's place, the saving hub keeps that log and no curve file in the run it saves,
/// and the whole curve read back by the held name (rebuilt from the held log) and by the saved run's id (from the
/// saved log) is the curve the `plain` hub holds for the same run, its child's whole curve, to the bit (an in-process
/// run is held nowhere: no job asked for it).
fn a_pinned_run_is_held_and_saved_as_its_log(
    plain: std::net::SocketAddr,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    strategies: std::path::PathBuf,
) {
    let pinning = stamping(Arc::clone(store), DayStamps::Settled);
    let folder = tempfile::tempdir().expect("a folder");
    let runs = folder.path().join("runs").join("runs.db");
    let hub =
        vike_backtesthub::test_support::spawn_hub_over_saving_to(pinning, strategies, runs.clone());
    let run = Request::Summarized(Box::new(Request::RunBacktest(profile(""))));
    let Response::RunSummary(reference) = ask(plain, &run) else {
        panic!("the plain hub answers the run's summary");
    };
    let whole = whole_curve(plain, &reference.run);
    let Response::RunSummary(summary) = ask(hub, &run) else {
        panic!("a summarized run of {FILE} answers its summary");
    };
    for name in [&summary.run, &summary.saved_run] {
        assert_eq!(whole_curve(hub, name), whole, "{name}: to the bit, every step's time");
    }
    let dir = vike_runs::finished_run_dir(&runs, &summary.saved_run).expect("the run saved");
    assert!(vike_runs::read_equity_log(&dir).is_ok(), "the saved run keeps the log the child sent");
    assert!(vike_runs::read_equity_curve(&dir).is_err(), "and no curve file");
}

/// A SUMMARIZED PROFILE search of the file through a real sandboxed child (decision 0078's amendment of 2026-11-19):
/// the child hands up each row in its own frame, the hub answers each point's overrides and metric table (the very
/// rows the in-process search summarizes, and the whole search's numbers), and a saving hub's run is the plain verb's
/// whole report, byte for byte, written row by row as the rows came up.
fn a_summarized_profile_search_hands_up_its_rows_through_the_child(
    plain: std::net::SocketAddr,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    artifact: &Path,
    strategies: std::path::PathBuf,
) {
    let folder = tempfile::tempdir().expect("a folder");
    let runs = folder.path().join("runs").join("runs.db");
    let saving = vike_backtesthub::test_support::spawn_hub_over_saving_to(
        Arc::clone(store),
        strategies,
        runs.clone(),
    );
    let search = search("3, 4, 5, 7, 9, 11");
    let Response::ParamscanReport(whole) = ask(plain, &search) else {
        panic!("the plain search of {FILE} answers its whole report");
    };
    // What a saved search keeps: every point, its closed-trade LIST left out (the owner's word of 2026-12-15).
    let mut points = whole.clone();
    if let vike_backtesthub_client::report::ReportKindWire::Paramscan(scan) = &mut points.kind {
        for row in &mut scan.rows {
            if let Some(closed) = row.report.as_mut().and_then(|r| r.closed_trades.as_mut()) {
                closed.trades.clear();
            }
        }
    }
    let kept = points.whole_text().expect("its document");
    let whole = whole.whole_text().expect("its document");
    let summarized = Request::Summarized(Box::new(search));
    let Response::ParamscanProfileSummary(here) = answer_in_this_process(
        summarized.clone(),
        store,
        loaded_here(artifact),
        SOURCE.to_string(),
    ) else {
        panic!("the in-process summarized search answers its summary");
    };
    let Response::ParamscanProfileSummary(there) = ask(saving, &summarized) else {
        panic!("a summarized search of {FILE} answers its summary");
    };
    let rows = |s: &vike_backtesthub_client::summary::ParamscanProfileSummaryWire| {
        serde_json::to_string(&s.rows).expect("encode the rows")
    };
    assert_eq!(rows(&there), rows(&here), "the sandboxed rows are the in-process rows");
    let whole_report: serde_json::Value = serde_json::from_str(&whole).expect("the whole report");
    let sdk = whole_report["strategy_sdk"].as_u64().and_then(|n| u32::try_from(n).ok());
    assert_eq!(there.strategy_sdk, sdk, "the summary states the SDK the whole report states");
    let whole_rows = whole_report["rows"].as_array().expect("its rows");
    assert_eq!((there.total, there.rows.len(), whole_rows.len()), (6, 6, 6));
    for (row, point) in there.rows.iter().zip(whole_rows) {
        // Read off the summary's own wire document, by the key the whole report carries it under.
        let summary = serde_json::to_value(&row.report).expect("encode the metric table");
        let metric = |id: &str| summary[id].as_f64();
        let overrides = vike_backtesthub_client::summary::point_overrides(&there.axes, &row.values);
        assert_eq!(serde_json::to_value(&overrides).expect("encode"), point["overrides"]);
        assert_eq!(metric("n_trades"), point["report"]["n_trades"].as_f64(), "{point}");
        assert_eq!(metric("sharpe"), point["report"]["sharpe"].as_f64(), "{point}");
        assert!(metric("n_trades").is_some_and(|n| n > 0.0), "each point traded");
    }
    let dir = vike_runs::finished_run_dir(&runs, &there.saved_run).expect("the saved run");
    let saved = vike_runs::read_document(&dir, vike_runs::REPORT_FILE).expect("its report");
    assert_eq!(
        String::from_utf8(saved).expect("text"),
        format!("{kept}\n"),
        "the saved run is the plain verb's whole report, each point's trade list left out"
    );
    assert_eq!(
        vike_runs::read_manifest(&dir).expect("its manifest").detail["protocol"],
        "paramscan"
    );
    // Each point's `println!` (on its first bar) is the search run's script output, every point in the one file.
    let output = vike_runs::read_run_file(&dir, vike_runs::SCRIPT_OUTPUT_FILE)
        .expect("the search's script output was saved");
    let output = String::from_utf8_lossy(&output);
    assert!(output.matches("pulse: first bar at").count() >= 6, "{output}");
}

/// The `.rhai` strategy file the Rhai phase writes under the project's `strategies/` folder.
const RHAI_FILE: &str = "other/cross_probe.rhai";

/// A user indicator this process installs, as a hub installs its project's at its start: half the bar's close.
const HALVED_CLOSE: &str = "fn on_bar(bar) { bar.close / 2.0 }";

/// [`RHAI_FILE`]'s text: an SMA cross that enters only while the user indicator `halved_close` says the close is over
/// the fast average (a child without this process's indicators calls an unbound name and trades nothing), printing at
/// its top level and on every bar.
const CROSS_RHAI: &str = "// An SMA cross over a user indicator, printing.\n\
// ```toml\n\
// [strategy]\n\
// runs_on = \"backtest\"\n\
// [params.fast]\n\
// type = \"number\"\n\
// ```\n\
let fast = param(\"fast\", 5.0);\n\
print(\"top level\");\n\
fn on_bar(strategy) {\n\
    print(\"a bar\");\n\
    let f = sma(fast.to_int()); let s = sma(20); let c = halved_close() * 2.0;\n\
    if s.is_nan() { return; }\n\
    if f > s && c >= f { strategy.entry(Long).size(1.0); } else { strategy.close(Long); }\n\
}\n";

/// **A Rhai script runs in a sandboxed child and answers the bytes it answered in this process** (decision 0281's
/// amendment of 2026-12-10): every starter of the library as the Studio runs a buffer (its DRAFT file, row 5.4),
/// [`RHAI_FILE`] through the three profile verbs, and a
/// script's check (one that compiles, one that does not), each routed to a child (`answer_in_a_child` answers) and
/// answered by the real hub with this process's own dispatch's bytes, the script run HERE
/// (`answer_here_reading`). The user indicator reaches the child's script (the file trades): the hub's user's own
/// (`<home>/indicators/`, the set a serving hub binds for its user's runs, row 3.7), the very text this process
/// installs for the run here. What the script prints is the saved run's script output, byte for byte the capture the
/// run here writes.
fn a_rhai_script_runs_in_its_child_with_the_bytes_it_had_here(
    store: &Arc<dyn HistoryStore + Send + Sync>,
    strategies: std::path::PathBuf,
) {
    let indicator = vike_rhai::compile_indicator("halved_close", HALVED_CLOSE).expect("compiles");
    vike_rhai::install_user_indicators(vec![indicator]).expect("this process's one install");
    let indicators = strategies.parent().expect("the user's home").join("indicators");
    std::fs::create_dir_all(&indicators).expect("the user's indicators folder");
    std::fs::write(indicators.join("halved_close.rhai"), HALVED_CLOSE)
        .expect("write the indicator");
    let address = spawn_hub_over(Arc::clone(store), strategies.clone());
    let file = strategies.join(RHAI_FILE);
    std::fs::write(&file, CROSS_RHAI).expect("write the .rhai file");
    let rhai_profile = profile("").replace(FILE, RHAI_FILE).replace("every = 5", "fast = 5.0");
    // Each starter as the Studio runs a buffer: its DRAFT saved in the hub's folder, a `RunBacktest` of it.
    let starters = checkout_starters();
    let buffers = starters.iter().map(|(_, source)| {
        Request::RunBacktest(vike_backtesthub::test_support::rhai_draft_profile(
            &strategies,
            source,
        ))
    });
    let requests = buffers.chain([
        Request::RunBacktest(rhai_profile.clone()),
        Request::RunParamscanProfile {
            profile_toml: format!("{rhai_profile}\n[paramscan]\nfast = [3.0, 5.0, 8.0]\n"),
            rank_by: None,
            search: None,
        },
        Request::RunWalkforwardProfile {
            profile_toml: format!("{rhai_profile}\n[walkforward]\nn_splits = 4\n"),
        },
        Request::CheckRhai { script: CROSS_RHAI.to_string(), file: None },
        Request::CheckRhai { script: "fn on_bar( {".to_string(), file: None },
    ]);
    let requests: Vec<Request> = requests.collect();
    for (shared, request) in
        [false, true].into_iter().flat_map(|s| requests.iter().map(move |r| (s, r)))
    {
        use_shared_memory(shared);
        // The file's single run must trade: the indicator reached the child, and the bytes are a run's.
        let file_run = matches!(request, Request::RunBacktest(p) if *p == rhai_profile);
        let routed = answer_in_a_child(request, store, strategies.clone());
        assert!(routed.is_some(), "a script goes to a child: {request:?}");
        let here = answer_here_reading(request.clone(), store, strategies.clone());
        let here = serde_json::to_vec(&here).expect("encode the in-process answer");
        let there = ask_raw(address, request);
        assert!(
            there == here,
            "the sandboxed script's answer (shared memory: {shared}) differs from the in-process one: {}",
            first_difference(&there, &here)
        );
        match serde_json::from_slice::<Response>(&there).expect("decode") {
            Response::Report(report) => {
                let json = report.whole_text().expect("its document");
                let report: serde_json::Value = serde_json::from_str(&json).expect("a report");
                let traded = report["n_trades"].as_u64().is_some_and(|n| n > 0);
                assert!(!file_run || traded, "{RHAI_FILE} traded");
            }
            Response::ParamscanReport(report) => {
                let json = report.whole_text().expect("its document");
                let report: serde_json::Value = serde_json::from_str(&json).expect("a report");
                assert_eq!(report["rows"].as_array().map(Vec::len), Some(3), "three points");
            }
            Response::WalkforwardReport(_) => {}
            Response::RhaiChecked { params, error, .. } => {
                assert!(params.len() == 1 || error.is_some(), "{params:?} {error:?}");
            }
            other => panic!("not an answer: {other:?}"),
        }
    }
    // What the script prints: the saved run's file, the in-process run's capture byte for byte.
    let folder = tempfile::tempdir().expect("a folder");
    let runs = folder.path().join("runs").join("runs.db");
    let saving = vike_backtesthub::test_support::spawn_hub_over_saving_to(
        Arc::clone(store),
        strategies.clone(),
        runs.clone(),
    );
    let run = Request::RunBacktest(rhai_profile);
    let printed_here = vike_rhai::ScriptOutput::default();
    let _ = printed_here.capture(|| answer_here_reading(run.clone(), store, strategies));
    assert!(matches!(ask(saving, &run), Response::Report(_)), "the saving hub runs the file");
    let scan = vike_runs::scan_runs(&runs);
    let [saved] = &scan.runs[..] else { panic!("one saved run: {:?}", scan.diagnostics) };
    let printed = vike_runs::read_run_file(&saved.dir, vike_runs::SCRIPT_OUTPUT_FILE).ok();
    // A coverage build's jailed child cannot write its profile, and its profiler says so in the child's output.
    let printed = printed.map(|bytes| {
        bytes
            .split_inclusive(|b| *b == b'\n')
            .filter(|line| !line.starts_with(b"LLVM Profile Error"))
            .flatten()
            .copied()
            .collect::<Vec<u8>>()
    });
    assert!(printed.as_deref().is_some_and(|p| p.starts_with(b"top level\n")), "{printed:?}");
    assert_eq!(printed, printed_here.file_bytes(), "the child's print is the run's file, as here");
    std::fs::remove_file(file).expect("remove the .rhai file");
}

/// **A portfolio mixing a `.rhai` and a `.rs` file runs in ONE jailed child** (decision 0300's amendment of
/// 2026-12-14): [`RHAI_FILE`] on BTCUSDT, then [`FILE`] on ETHUSDT, answered by a real hub through one child named the
/// one artifact. Each mount's row is the row its file's own one-mount portfolio answers through the same hub, and the
/// account's trades are both mounts'. The `.rhai` mount reads the hub user's indicator (run after
/// [`a_rhai_script_runs_in_its_child_with_the_bytes_it_had_here`] put it in place), so it trades only where the child
/// installed the indicators beside the artifact it loaded.
fn a_mixed_portfolio_runs_in_one_jailed_child(strategies: std::path::PathBuf) {
    let address = spawn_hub_over(two_symbol_store(), strategies.clone());
    let file = strategies.join(RHAI_FILE);
    std::fs::write(&file, CROSS_RHAI).expect("write the .rhai file");
    let report = |mounts: &[(&str, &str, &str)]| -> serde_json::Value {
        let symbols: Vec<String> = mounts.iter().map(|(_, s, _)| format!("{s:?}")).collect();
        let mut profile = format!(
            "[data]\nvenue = \"binance\"\nsymbols = [{}]\nkind = \"bar\"\ninterval = \"1m\"\n\
             from = \"0\"\nto = \"100000000\"\n\n[account]\ninitial_capital = 100000.0\n",
            symbols.join(", ")
        );
        for (file, symbol, params) in mounts {
            profile.push_str(&format!(
                "\n[[mounts]]\nsymbols = [{symbol:?}]\n[mounts.strategy]\nfile = \"{file}\"\n\
                 [mounts.strategy.params]\n{params}\n"
            ));
        }
        match ask(address, &Request::RunBacktest(profile)) {
            Response::Report(report) => {
                serde_json::from_str(&report.whole_text().expect("its document")).expect("a report")
            }
            other => panic!("a portfolio answers its report: {other:?}"),
        }
    };
    let (rhai, rust) = (("BTCUSDT", "fast = 5.0"), ("ETHUSDT", "every = 7"));
    let mixed = report(&[(RHAI_FILE, rhai.0, rhai.1), (FILE, rust.0, rust.1)]);
    let alone = [report(&[(RHAI_FILE, rhai.0, rhai.1)]), report(&[(FILE, rust.0, rust.1)])];
    let rows = mixed["mounts"]["rows"].as_array().expect("the report's mount table");
    assert_eq!(rows.len(), 2, "{mixed}");
    for (i, (row, solo)) in rows.iter().zip(&alone).enumerate() {
        assert!(row["n_trades"].as_u64().is_some_and(|n| n > 0), "mount {i} trades: {row}");
        let mut row = row.clone();
        row["mount"] = 0.into();
        assert_eq!(row, solo["mounts"]["rows"][0], "mount {i} runs as it runs alone");
    }
    let trades = |report: &serde_json::Value| report["n_trades"].as_u64().expect("its trades");
    assert_eq!(trades(&mixed), trades(&alone[0]) + trades(&alone[1]), "both mounts' trades");
    std::fs::remove_file(file).expect("remove the .rhai file");
}

/// The median of `n` timed runs of `f`.
fn median(n: usize, mut f: impl FnMut()) -> Duration {
    let mut times: Vec<Duration> = (0..n)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .collect();
    times.sort();
    high_median_of_sorted(&times).expect("at least one timed run")
}

/// **MEASURED, not estimated** (plan 2b section 5): what a sandboxed run costs over the in-process one.
///
/// 1. Spawn, jail and load: the 400-bar slice, ten runs each way, medians.
/// 2. The data: `crates/vike-backtest/profiles/wf_momentum.toml`'s window and walk (BTCUSDT 1m over its
///    24 months, six anchored windows) over 1,051,200 SYNTHETIC bars of that window in a memory store,
///    run by [`FILE`] (the registry's `momentum` is no file on this branch), in this process and in a
///    child. The difference is the spawn and the 1.05M bars crossing the pipe; the answers must be equal.
#[test]
#[ignore = "a measurement: run it alone with --ignored --nocapture, release build, on a lane"]
fn measure_the_sandboxs_spawn_and_data_cost() {
    use_the_multicall_as_the_sandbox();
    let artifact = build_the_artifact();
    let (_project, strategies, restore) = enter_a_project_holding(&artifact);

    let small = seeded_store(400);
    let run = Request::RunBacktest(file_profile(5, 0, ""));
    let here = median(10, || {
        let _ = answer_in_this_process(run.clone(), &small, loaded_here(&artifact), SOURCE.into());
    });
    let there = median(10, || {
        let _ = answer_in_a_child(&run, &small, strategies.clone()).expect("a .rs file run");
    });
    println!(
        "spawn+jail+load (400-bar slice, median of 10): in-process {here:?}, sandboxed {there:?}, \
         cost {:?}",
        there.saturating_sub(here)
    );

    let walkforward_momentum = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../vike-backtest/profiles/wf_momentum.toml"),
    )
    .expect("read wf_momentum.toml");
    let window = |key: &str| {
        walkforward_momentum
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{key} = ")))
            .map(|v| v.trim_matches('"').to_string())
            .expect("the profile's window")
    };
    let (from, to) = (window("from"), window("to"));
    let n_splits = window("n_splits");
    let walk_toml = format!(
        "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\ninterval = \"1m\"\n\
         from = \"{from}\"\nto = \"{to}\"\n\n[account]\ninitial_capital = 100000.0\n\n\
         [strategy]\nfile = \"{FILE}\"\n[strategy.params]\nevery = 5\ncommission = {{ percent = 0.1 }}\n\n[walkforward]\nn_splits = \
         {n_splits}\n"
    );
    let n = 1_051_200;
    let start: i64 = from.parse().expect("from is epoch ms");
    let mut bars =
        vike_studio_core::test_support::walk::random_walk_bars(n, 60_000, Some("BTCUSDT"));
    let offset = start - bars[0].timestamp;
    for bar in &mut bars {
        bar.timestamp += offset;
    }
    let big = HistoryStoreMemory::new();
    big.append_bars(
        SeriesOrigin::venue(Venue::Binance),
        "BTCUSDT",
        BarInterval::Time { count: 1, unit: TimeUnit::Minute },
        &bars,
        None,
    )
    .expect("seed 1.05M bars");
    let big: Arc<dyn HistoryStore + Send + Sync> = Arc::new(big);
    let walk = Request::RunWalkforwardProfile { profile_toml: walk_toml };
    let (mut here, mut there) = (Vec::new(), Vec::new());
    // Three walks each way, medians: one walk is a second, and a lane's load moves within one.
    let here_took = median(3, || {
        let answer =
            answer_in_this_process(walk.clone(), &big, loaded_here(&artifact), SOURCE.into());
        here = serde_json::to_vec(&answer).expect("encode");
    });
    let there_took = median(3, || {
        let answer = answer_in_a_child(&walk, &big, strategies.clone()).expect("a .rs file run");
        there = serde_json::to_vec(&answer).expect("encode");
    });
    assert!(there == here, "the walk differs: {}", first_difference(&there, &here));
    assert!(
        matches!(serde_json::from_slice::<Response>(&here), Ok(Response::WalkforwardReport(_))),
        "the measurement must be a walk, not two equal refusals: {}",
        String::from_utf8_lossy(&here[..here.len().min(400)])
    );
    let cost = there_took.as_secs_f64() - here_took.as_secs_f64();
    println!(
        "wf_momentum window over {n} bars (median of 3): in-process {here_took:?}, sandboxed \
         {there_took:?}, cost {:+.1} ms ({:+.2}% of the in-process run)",
        cost * 1e3,
        100.0 * cost / here_took.as_secs_f64()
    );
    std::env::set_current_dir(restore).expect("restore the working directory");
}
