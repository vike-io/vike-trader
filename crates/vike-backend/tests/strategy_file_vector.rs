//! **A strategy FILE's `vector` export runs through the vector door, end to end** (the vector door's spec of
//! 2026-12-27, its PR 5). A real file stating both `events` and `vector`
//! (`tests/fixtures/strategy_file_vector/sma_cross.rs`), built by the production builder, staged where a hub looks,
//! and run by a real hub through its `vike-backend strategy-sandbox backtest` child:
//!
//! - under `[run] engine = "vector"` its result EQUALS the same file's `[run] events = "core"` run of the same
//!   profile, at a size in units and at a size in percent of equity: every trade, every equity point and the final
//!   equity, by bits. The nine trade fields are the ones `crates/vike-backtest/tests/events_core/kit.rs`'s
//!   `trade_bits` holds the vector door to the core by; nothing is compared within a tolerance;
//! - the vector run says it is one (its stamp, and the first row of its rendered results); the event run says nothing;
//! - a search of the file under the vector door carries the label, each point the kernel's own run of it;
//! - the same file with its `vector` cut off is refused by name, in words.
//!
//! One `#[test]` for the phases: the hub resolves its folders from the process's working directory.
//!
//! ```text
//! LANE=the build runner MSYS_NO_PATHCONV=1 just the latency box <branch> cargo test -p vike-backend --test strategy_file_vector -- --nocapture
//! ```
#![cfg(all(feature = "vike-strategy-sandbox", target_os = "linux"))]

// The shared suite support: this binary stages its own two files, so the shared Pulse file and its helpers are
// unused here.
#[allow(dead_code, clippy::allow_attributes)]
#[path = "support/strategy_file.rs"]
mod strategy_file;

use std::net::SocketAddr;

use vike_analytics::results::TradingResults;
use vike_backtesthub::test_support::spawn_hub_over;
use vike_backtesthub_client::proto::{Request, Response};
use vike_backtesthub_client::summary::RunSummaryWire;
use vike_model::Trade;
use vike_model::run_request::engine::RunEngine;

use strategy_file::{
    ask, build_text, sandbox_children_once_reaped, seeded_store, stage,
    use_the_multicall_as_the_sandbox,
};

/// The file stating both entries.
const SOURCE: &str = include_str!("fixtures/strategy_file_vector/sma_cross.rs");
/// Its path under `strategies/`.
const FILE: &str = "trend/sma_cross.rs";
/// Where [`SOURCE`]'s vector export starts: the text before it is the same strategy with `events` alone.
const VECTOR_FROM: &str = "/// The vector export:";
/// That events-only file's path under `strategies/`.
const EVENTS_FILE: &str = "trend/sma_cross_events.rs";

/// The two engines of one profile, as its `[run]` names them.
const VECTOR: &str = "engine = \"vector\"";
const CORE: &str = "events = \"core\"";

/// `file` over binance BTCUSDT 1m, the whole store, at `size` under `[run] run`, `tables` after it: the ONE text
/// both engines run, `run` its only difference. It keeps its trade list (`[report] closed_trades_list`, decision
/// 0078's amendment of 2026-12-28), which [`ran`] reads.
fn profile(file: &str, size: &str, run: &str, tables: &str) -> String {
    format!(
        "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\ninterval = \"1m\"\n\
         from = \"\"\nto = \"\"\n\n[account]\ninitial_capital = 10000.0\nmargin_mode = \"Cross\"\n\n\
         [report]\nclosed_trades_list = true\n\n[run]\n{run}\n\n[strategy]\nfile = \"{file}\"\n[strategy.params]\nfast = 5\nslow = 20\n\
         size = {size}\n{tables}"
    )
}

/// One summarized run: its summary, its trades and its whole equity curve with each point's time.
struct Ran {
    summary: Box<RunSummaryWire>,
    trades: Vec<Trade>,
    equity: Vec<f64>,
    times: Vec<i64>,
}

fn ran(address: SocketAddr, profile: String) -> Ran {
    let request = Request::Summarized(Box::new(Request::RunBacktest(profile.clone())));
    let summary = match ask(address, &request) {
        Response::RunSummary(summary) => summary,
        other => panic!("the file must run:\n{profile}\n{other:?}"),
    };
    let run = summary.run.clone();
    let trades = match ask(
        address,
        &Request::ReadTrades { run: run.clone(), point: None, page: 0, page_size: 1000 },
    ) {
        Response::TradesPage(page) => page.trades,
        other => panic!("the hub holds the run's trades: {other:?}"),
    };
    let (equity, times) =
        match ask(address, &Request::ReadCurve { run, page: 0, page_size: 500_000 }) {
            Response::CurvePage(page) => (page.equity, page.timestamp),
            other => panic!("the hub holds the run's whole curve: {other:?}"),
        };
    Ran { summary, trades, equity, times }
}

/// One trade as `events_core/kit.rs`'s `trade_bits` holds it: symbol, side, entry time and price, exit time and
/// price, size, PnL and commissions, each number by its bits.
type TradeBits = (String, bool, i64, u64, i64, u64, u64, u64, u64);

fn trade_bits(trades: &[Trade]) -> Vec<TradeBits> {
    trades
        .iter()
        .map(|t| {
            (
                t.symbol.clone(),
                t.is_long,
                t.entry_timestamp,
                t.entry_price.to_bits(),
                t.exit_timestamp,
                t.exit_price.to_bits(),
                t.size.to_bits(),
                t.pnl.to_bits(),
                t.commissions.to_bits(),
            )
        })
        .collect()
}

/// The engine a summary's results are labelled with (`None`: an event run, which says nothing).
fn label(ran: &Ran) -> Option<RunEngine> {
    ran.summary.results.as_ref().and_then(TradingResults::engine_label)
}

/// The words the run of `profile` is refused in: the profile refusal's own id in brackets, then its sentence (a
/// refusal a hub carries crosses under its number, so the frame's `id` is not the word).
fn refused(address: SocketAddr, profile: String) -> String {
    match ask(address, &Request::RunBacktest(profile)) {
        Response::Refused(refusal) => refusal.text,
        other => panic!("a file with no vector export is refused: {other:?}"),
    }
}

#[test]
fn a_strategy_files_vector_run_equals_its_events_run_and_says_it_is_one() {
    // This test plays the hub, so it runs the boot's step 0 first, as a root does.
    let _ = vike_boot::descriptors::mark_inherited_close_on_exec();
    let events_only =
        SOURCE.split_once(VECTOR_FROM).expect("the fixture states its vector export last").0;
    let files = [(FILE, SOURCE), (EVENTS_FILE, events_only)];
    let artifacts = files.map(|(file, text)| {
        build_text(file, text)
            .unwrap_or_else(|e| panic!("the production builder must build {file}:\n{e}"))
    });

    let project = tempfile::tempdir().expect("project root");
    std::fs::create_dir_all(project.path().join("settings")).expect("plant the project marker");
    let strategies = project.path().join("users").join("local").join("strategies");
    for (file, text) in files {
        let path = strategies.join(file);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("plant strategies/trend");
        std::fs::write(&path, text).expect("write the strategy file");
    }
    let restore = std::env::current_dir().expect("current dir");
    std::env::set_current_dir(project.path()).expect("enter the project");
    for artifact in &artifacts {
        stage(artifact, &vike_backtesthub::studio_run::strategy_files_dir());
    }
    use_the_multicall_as_the_sandbox();
    let address = spawn_hub_over(seeded_store(400), strategies);

    // ---- the vector run equals the event run on the core, at a size in units and one in percent of equity ----
    let mut units_trades = 0;
    for size in ["{ order_units = 1.0 }", "{ percent_of_equity = 10 }"] {
        let vector = ran(address, profile(FILE, size, VECTOR, ""));
        let core = ran(address, profile(FILE, size, CORE, ""));
        println!(
            "size {size}: vector {} trades, final equity {:?} | events (core) {} trades, final equity {:?} | \
             {} equity points",
            vector.summary.n_trades,
            vector.summary.final_equity,
            core.summary.n_trades,
            core.summary.final_equity,
            vector.equity.len(),
        );
        assert!(
            core.summary.n_trades > 2,
            "{size}: the file trades and reverses: {:?}",
            core.trades
        );
        assert!(
            core.trades.iter().any(|t| t.is_long) && core.trades.iter().any(|t| !t.is_long),
            "{size}: both sides are traded"
        );
        assert_eq!(
            trade_bits(&vector.trades),
            trade_bits(&core.trades),
            "{size}: every trade is the core's, by bits"
        );
        assert_eq!(vector.times, core.times, "{size}: the equity points fall on the same bars");
        assert_eq!(vector.equity.len(), core.equity.len(), "{size}: the curves are as long");
        for (at, (v, c)) in vector.equity.iter().zip(&core.equity).enumerate() {
            assert_eq!(
                v.to_bits(),
                c.to_bits(),
                "{size}: equity at point {at}: vector {v:?}, core {c:?}"
            );
        }
        assert_eq!(
            (vector.summary.n_trades, vector.summary.final_equity.to_bits()),
            (core.summary.n_trades, core.summary.final_equity.to_bits()),
            "{size}: the trade count and the final equity"
        );

        // ---- the label: the vector run says it is one, the event run says nothing ----
        assert_eq!(label(&vector), Some(RunEngine::Vector), "{size}: the vector run's stamp");
        assert_eq!(label(&core), None, "{size}: an event run is not labelled");
        let rows = |ran: &Ran| {
            ran.summary.results.as_ref().map(TradingResults::rendered_rows).expect("its results")
        };
        assert_eq!(
            rows(&vector).first().map(|(id, text)| (*id, text.as_str())),
            Some((vike_analytics::ENGINE_LABEL, "vector")),
            "{size}: the label heads every rendering of the results"
        );
        assert!(
            rows(&core).iter().all(|(id, _)| *id != vike_analytics::ENGINE_LABEL),
            "{size}: an event run's rows carry no engine row"
        );
        if units_trades == 0 {
            units_trades = vector.summary.n_trades;
        }
    }

    // ---- a search under the vector door: labelled, each point the kernel's own run of it ----
    let sweep = Request::RunParamscanProfile {
        profile_toml: profile(
            FILE,
            "{ order_units = 1.0 }",
            VECTOR,
            "\n[paramscan]\nfast = [3, 5]\n",
        ),
        rank_by: None,
        search: None,
    };
    let report: serde_json::Value = match ask(address, &sweep) {
        Response::ParamscanReport(report) => {
            serde_json::from_str(&report.whole_text().expect("its document"))
                .expect("a search's report")
        }
        other => panic!("the search door must run the file's vector export: {other:?}"),
    };
    assert_eq!(
        report[vike_analytics::ENGINE_LABEL],
        "vector",
        "a vector search is labelled: {report}"
    );
    let trades_at = |fast: i64| {
        report["rows"]
            .as_array()
            .expect("its rows")
            .iter()
            .find(|row| row["overrides"] == serde_json::json!([["fast", fast]]))
            .and_then(|row| row["report"]["n_trades"].as_u64())
            .expect("the point")
    };
    println!(
        "search under the vector door: fast=3 {} trades, fast=5 {} trades",
        trades_at(3),
        trades_at(5)
    );
    assert_eq!(trades_at(5), units_trades as u64, "the point at the run's own `fast` is that run");
    assert_ne!(trades_at(3), trades_at(5), "a point's override reaches the file's vector export");

    // ---- the same strategy with no `vector` is refused by name; its events run as ever ----
    let words = refused(address, profile(EVENTS_FILE, "{ order_units = 1.0 }", VECTOR, ""));
    println!("a file with no vector export: {words}");
    assert!(words.contains("[profile.run.engine.strategy_no_vector]"), "by its id: {words}");
    assert!(
        words.contains(&format!("cannot run {EVENTS_FILE:?}: it has no vector export")),
        "the refusal names the file and what it lacks: {words}"
    );
    let events = ran(address, profile(EVENTS_FILE, "{ order_units = 1.0 }", CORE, ""));
    assert_eq!(
        events.summary.n_trades, units_trades,
        "the events-only file trades as the full one"
    );

    assert!(sandbox_children_once_reaped().is_empty(), "no child outlives the run it served");
    std::env::set_current_dir(restore).expect("restore the working directory");
}
