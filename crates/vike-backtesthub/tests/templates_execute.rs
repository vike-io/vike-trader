//! ⚠ **The gate behind "a starter template actually trades."** Every template in
//! of the checkout's strategy library (its `.rhai` files marked `starter = true`, read by
//! `vike_strategy::file::scan::starters`, what this daemon's `StrategyCatalog` serves) is EXECUTED here — as a
//! Studio runs an editor buffer since its own verbs were retired
//! (the research-cloud plan's row 5.4): saved as a DRAFT file and run by the backtesthub's `RunBacktest` over a real
//! store — and must produce a closed trade.
//!
//! # Why a compile check is the wrong bar
//!
//! `templates.rs`'s in-crate test (and `vike-trader`'s hand copy of the same sources) pins that each
//! template COMPILES and declares `param()` knobs. Neither can see the property that matters,
//! because of how Rhai resolves names: a REGISTERED function is looked up when its line RUNS, not
//! when the script is parsed, and the compile path
//! (`RhaiStrategy::compile_with_params` / `discover_params`) runs the script's TOP LEVEL exactly
//! once. Every call a template makes lives inside `fn on_bar(strategy)`, which that one-time run
//! never enters — `AST::iter_functions` merely notes the function exists.
//!
//! So three distinct mistakes land in the same blind spot, indistinguishably:
//!
//! - an unbound NAME — a plain typo, or any name outside `vike_rhai::RHAI_INDICATORS`, the set
//!   `crates/vike-rhai/src/engine/builtin.rs`'s `register_indicators` actually registers;
//! - a wrong ARITY;
//! - a wrong ARGUMENT TYPE — `rhai`'s `resolve_fn` hashes each argument's `TypeId` and performs no
//!   INT->FLOAT coercion for a registered function, so an order's `.size(1)` misses exactly as hard
//!   as a misspelling does.
//!
//! Each raises `ErrorFunctionNotFound` on every bar. `RhaiStrategy`'s hook runner is deliberately
//! FAIL-SAFE: it drops that bar's orders, logs, and self-disables after ten consecutive errors —
//! no `Result` reaches the caller. The strategy looks mounted and silently never trades, which a
//! backtest reports as a flat curve, i.e. as "no signal". Only execution tells the two apart.
//!
//! # Why it lives in `tests/` rather than beside the sources
//!
//! It needs `tempfile` (a dev-dependency) for the throwaway store, and it drives the whole public
//! Run pipeline rather than `templates.rs`'s internals — an integration test is the honest shape
//! for both. It deliberately does NOT hand-drive a broker double: `vike_model::OrderBrokerMock` is
//! behind that crate's `test-support` feature, which this crate does not take, and re-declaring a
//! local `OrderBroker` impl is exactly the per-crate duplication that double was consolidated to end.
//! Going through a real backtesthub is stronger anyway — it proves the orders FILL through the real
//! engine, not merely that they were submitted.

use std::sync::Arc;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

use vike_backtesthub::test_support::{rhai_draft_profile, spawn_hub_over};
use vike_backtesthub_client::BacktesthubClient;
use vike_data::HistoryStore;
use vike_marketdata::Bar;
use vike_store::HistoryStoreDataFusion;

/// The starters of this checkout's library, `(path under the library, text)`; never none.
fn starters() -> Vec<(String, String)> {
    let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../strategies");
    let found = vike_strategy::file::scan::starters(&library);
    assert!(!found.is_empty(), "{} holds no file marked `starter = true`", library.display());
    found
}

/// A function name NOTHING binds — the specimen `an_unbound_call_compiles_and_then_trades_nothing`
/// rewrites a template to call. Typo-shaped on purpose: the failure it stands for is a misspelling,
/// and the assertion at the call site proves it is unbound rather than trusting this comment.
const UNBOUND_WITNESS: &str = "sma_typo";

/// Half a cycle of [`triangle_bars`], in bars. Comfortably longer than the slowest lookback any
/// template uses (`sma(20)`, `rsi(14)`), so each leg fully re-saturates its indicators.
const LEG: usize = 20;
/// Bar-to-bar move of the triangle wave, in price units.
const STEP: f64 = 2.0;
/// Full up-down cycles seeded into the store — ten of them, so every template gets many chances to
/// close a round trip and a failure cannot be read as "it just needed a longer series".
const CYCLES: usize = 10;

/// A deterministic TRIANGLE wave: `LEG` strictly rising bars, then `LEG` strictly falling ones,
/// repeated. Chosen over a random walk (which `run.rs`'s own tests use) because this gate asserts
/// something about EVERY template, and each needs a different thing from the series:
///
/// - the SMA cross needs `sma(5)` to cross `sma(20)` in both directions — a wave does that once
///   per leg;
/// - the RSI reversion needs `rsi(14)` to leave BOTH ends of its 30/70 band, which a run of `LEG`
///   consecutive same-signed moves guarantees outright (a run of >= 14 rises pins RSI at 100, a
///   run of >= 14 falls pins it at 0) rather than probably;
/// - the breakout needs price on both sides of its channel.
///
/// A random walk supplies all three only with high probability. This supplies them by
/// construction, so a failure here is always the template's fault and never the fixture's.
fn triangle_bars(cycles: usize) -> Vec<Bar> {
    (0..cycles * LEG * 2)
        .map(|i| {
            let phase = i % (LEG * 2);
            // rise across the first leg, fall across the second — a symmetric peak at `phase == LEG`
            let rungs = if phase < LEG { phase } else { LEG * 2 - phase };
            let px = 100.0 + rungs as f64 * STEP;
            Bar {
                timestamp: 60_000 * (i as i64 + 1),
                open: px,
                high: px,
                low: px,
                close: px,
                volume: 1.0,
                symbol: Some("BTCUSDT".into()),
            }
        })
        .collect()
}

/// A throwaway `HistoryStoreDataFusion` holding [`CYCLES`] triangle cycles of `binance BTCUSDT 1m` bars. The
/// `TempDir` is returned alongside the handle and must be held for the store's lifetime — dropping
/// it deletes the directory out from under an open store.
fn seeded_store() -> (tempfile::TempDir, Arc<dyn HistoryStore + Send + Sync>) {
    let dir = tempfile::tempdir().unwrap();
    let store = HistoryStoreDataFusion::open(dir.path()).unwrap();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            &triangle_bars(CYCLES),
            None,
        )
        .unwrap();
    (dir, Arc::new(store) as Arc<dyn HistoryStore + Send + Sync>)
}

/// The closed trades of the Rhai buffer `src` run as the Studio runs one: its draft saved under `strategies`, then
/// `RunBacktest` of the draft over the store's `binance BTCUSDT 1m` bars, on a hub reading that folder.
fn trades_of(
    client: &mut BacktesthubClient,
    strategies: &std::path::Path,
    src: &str,
) -> Result<u64, String> {
    let report =
        client.run_backtest(&rhai_draft_profile(strategies, src)).map_err(|e| e.to_string())?;
    let report: serde_json::Value = serde_json::from_str(&report).map_err(|e| e.to_string())?;
    report["n_trades"].as_u64().ok_or_else(|| format!("no n_trades in {report}"))
}

/// A hub over the seeded triangle wave, reading its strategy files under `strategies`.
fn hub(strategies: &std::path::Path) -> (tempfile::TempDir, BacktesthubClient) {
    let (dir, store) = seeded_store();
    let addr = spawn_hub_over(store, strategies.to_path_buf());
    (dir, BacktesthubClient::connect(addr).expect("connect"))
}

/// Every shipped template, run through the real pipeline, must close at least one trade.
///
/// `n_trades` (not "an order was submitted") is the assertion on purpose: it counts ROUND TRIPS
/// booked by the engine, so it proves the template's orders were accepted AND filled — a strictly
/// stronger statement, and the one a user reading the templates dropdown is implicitly promised.
#[test]
fn every_template_actually_trades_through_the_real_run_pipeline() {
    let strategies = tempfile::tempdir().unwrap();
    let (_dir, mut client) = hub(strategies.path());
    for (name, src) in starters() {
        let n_trades = trades_of(&mut client, strategies.path(), &src)
            .unwrap_or_else(|e| panic!("template {name} must run: {e}"));
        assert!(
            n_trades > 0,
            "template {name} closed no trade over {} bars of a triangle wave that crosses every \
             band it could gate on — a starter a user copies must actually trade. Check that \
             every function it calls is host-bound (`vike_rhai::RHAI_INDICATORS`, plus \
             `crates/vike-rhai/src/engine/host.rs`'s `register_reads`/`build_engine` and the \
             `strategy` object's `crates/vike-rhai/src/tactics.rs`'s `register`) and that each \
             call's arity and ARGUMENT TYPES match the registration \
             exactly: rhai resolves a registered function by exact TypeId per argument and \
             coerces neither.",
            LEG * 2 * CYCLES
        );
    }
}

/// The proof that the gate above is not vacuous, and a live specimen of the failure it catches.
///
/// The SMA-cross template with its `sma(` calls rewritten to [`UNBOUND_WITNESS`] still COMPILES and
/// still declares its knobs — so both compile-only gates stay green on it — yet it trades nothing.
/// Without this, `every_template_actually_trades_through_the_real_run_pipeline` would be a claim
/// about the fixture as much as about the templates.
///
/// ⚠ The witness used to be `wma`, a REAL registry indicator the host did not bind. That stopped
/// being true when the host widened to the registry, so the witness is now a typo-shaped name
/// NOTHING binds, asserted against `vike_rhai::RHAI_INDICATORS` rather than assumed. Do not
/// restore a registry name here: a witness that IS bound makes this test pass for the wrong reason
/// and quietly turns the gate above into a claim about nothing.
#[test]
fn an_unbound_call_compiles_and_then_trades_nothing() {
    let strategies = tempfile::tempdir().unwrap();
    let (_dir, mut client) = hub(strategies.path());
    // Whichever template calls `sma` — found rather than indexed, so reordering the list cannot
    // silently turn this into a test of a template with nothing to rewrite.
    let starters = starters();
    let (name, src) = starters
        .iter()
        .find(|(_, src)| src.contains("sma("))
        .expect("test premise: some template calls sma()");
    let call = format!("{UNBOUND_WITNESS}(");
    let unbound = src.replace("sma(", &call);
    assert!(unbound.contains(&call), "test premise: {name} must contain the rewritten call");
    assert!(
        vike_rhai::discover_params(&unbound).is_ok(),
        "test premise: a call to an unbound function still COMPILES — that is the whole hazard"
    );
    assert!(
        !vike_rhai::RHAI_INDICATORS.contains(&UNBOUND_WITNESS),
        "test premise: the witness must stay outside the host-bound set"
    );

    let n_trades = trades_of(&mut client, strategies.path(), &unbound)
        .expect("an unbound CALL is a run-time error per bar, never a compile error");
    assert_eq!(
        n_trades, 0,
        "a script whose indicator call is unbound must trade nothing — otherwise \
         `every_template_actually_trades_through_the_real_run_pipeline` could not detect one"
    );
}
