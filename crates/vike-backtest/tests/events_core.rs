//! `[run] events` from OUTSIDE the crate: the key a backtest names the live core by, the bar door's run on the core
//! and on both engines, the runs of the doors that run many on the core, and the refusal the tick door keeps.
//!
//! An absent key and a named `simulator` give the same run (`a_named_simulator_and_an_absent_key_give_the_same_run`:
//! two runs of THIS tree, so it holds the key's default, not equality with the tree before the key existed, which the
//! rest of the suite's key-less profiles hold). `core` and `both` run at the bar door
//! (`crates/vike-backtest/src/run/core_route.rs`'s `run_on_core`), `core` at each door that runs many too (a sweep's
//! points, a walk's windows and searches, a permutation test's histories, each its own run on the core, built for the
//! core alone), where `both` is refused by `RefusalBacktestProfile::RunEventsBothOneRun`, and the tick door answers
//! `RefusalBacktestProfile::RunEventsNotBuilt` for both words, a sweep or a walk over ticks included, so no door hands
//! them to the simulator unasked: `events_core_refuses_every_door_it_is_not_built_at` holds the doors a profile reaches
//! through the common entries, and the tests after it each door that carries its own refusal line: Euler's entry, the
//! sweeps over a tick tape (the tick door's, answered once), the searched and the combinatorial walks, and the walks
//! over a tick tape. The sweep driver (`sweep`) has no line of its own: it passes through `optimize`, the funnel
//! `run_paramscan` also takes, so a test of each goes red when that one line goes.
//!
//! **The run on the core** is held against the simulator's run of the same profile, store and strategy: the shipped
//! `strategies/trend/backtest_single_ema_cross.rs`, compiled in here by `#[path]` and built for each engine by a
//! stand-in ([`sim_probe`], [`core_probe`]) that records what its mount heard ([`Heard`]), over the deterministic
//! hourly series of `crates/vike-bench/benches/core_stepper.rs`'s `bars` ([`lcg_bars`]). What the mount heard on
//! the core (each fill, each closed-trade row) is the simulator's, bit for bit; the record the core reports counts
//! and stamps as the simulator's does, and says what it could not keep. `both` runs the two and answers the core's
//! record and one line more: the first difference with both values, or the agreement
//! (`crates/vike-backtest/src/run/core_route/both.rs`). A run that books a symbol through a conversion pair runs on
//! `both` too (`conversion`, decision 0243 phase 3). A live core's link dead-man trip and a backtest's `LinkDeadman`
//! point keep the same orders (`link_deadman`, decision 0343). Every `[exchange.in_bar]` rule runs on the core, each
//! against `both` (`in_bar`). Every difference the two engines declare is pinned where a profile reaches it on the
//! core (`declared`, the table in `both.rs`'s module doc).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use vike_analytics::paramscan::{ParamscanReport, RankMetric};
use vike_analytics::record::DataWarning;
use vike_analytics::validation::WalkforwardMode;
use vike_analytics::{TradingRecord, TradingRecordSource};
use vike_backtest::HarnessError;
use vike_backtest::permutation::run_permutation_profile;
use vike_backtest::run::StrategySource;
use vike_backtest::run::core_route::record::fill_event;
use vike_backtest::run::data_notes::{
    EventsCompared, NoteBacktestEvents, NoteBacktestEventsCounts, NoteBacktestEventsPlace,
    NoteBacktestEventsUncompared, NoteBacktestEventsValue,
};
use vike_backtest::run::profile::{EventsDoor, EventsEngine, ProfileBacktest};
use vike_backtest::run::refusals::RefusalBacktestProfile;
use vike_backtest::run::run_backtest;
use vike_backtest::search::SearchEulerConfig;
use vike_backtest::search::driver::{SweepPlan, sweep};
use vike_backtest::search::euler::run_paramscan_euler_execution;
use vike_backtest::search::paramscan::{ParamscanExecution, run_paramscan};
use vike_backtest::search::select::{RankChoice, SearchMethod};
use vike_backtest::walkforward::combinatorial::{
    CombinatorialSplits, run_walkforward_combinatorial, run_walkforward_combinatorial_profile,
};
use vike_backtest::walkforward::runner::{
    WalkforwardWindowSearch, run_walkforward, run_walkforward_optimized,
    run_walkforward_optimized_with,
};
use vike_core::LiveBroker;
use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_marketdata::test_support::flat_bar_unit_volume;
use vike_marketdata::{Bar, Symbol};
use vike_model::events::FillEvent;
use vike_model::params::Params;
use vike_model::{
    CommissionSchedule, Fill, MarketDayKind, OrderBroker, OrderEvent, OrderPlacement,
    ProfileEngineSlippage, SeriesOrigin, Strategy, SymbolId, TradeClosedRow, Venue,
};
use vike_simulator::{NoteSimulatorData, OrderBrokerSimulator};
use vike_tactics::{Rule, RuleRun};

mod closed_block;
mod conversion;
mod declared;
mod detail;
#[path = "../../../strategies/trend/backtest_single_ema_cross.rs"]
mod ema_cross;
mod funding;
mod in_bar;
// `vector_core` runs over the same series
pub(crate) mod kit;
mod link_deadman;
mod margin_call;
mod open_positions;
mod simultaneous;
mod warmup;
use kit::{HOUR, SEED, START, lcg_bars, trade_bits};

const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::User);
const SYMBOL: &str = "TESTUSDT";
const INTERVAL: BarInterval = BarInterval::Time { count: 1, unit: TimeUnit::Day };
const BARS: usize = 250;

/// One bar series, `buy_hold` at 1 unit: the profile every door below starts from. `extra` appends further TOML
/// tables, each closed before the string ends.
const BASE: &str = r#"
name = "events-core"

[data]
venue = "user"
symbols = ["TESTUSDT"]
kind = "bar"
interval = "1d"
from = "0"
to = "1000000"

[account]
initial_capital = 1000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = { order_units = 1.0 }
symbol = "TESTUSDT"
"#;

/// The tick door's profile: a polymarket tape, which no door below reads (the refusal comes first).
const TICK: &str = r#"
name = "events-core-ticks"

[data]
venue = "polymarket"
symbols = ["0xTOK"]
kind = "tick"
from = "2026-04-13T19"
to = "2026-04-13T20"

[account]
initial_capital = 10000.0

[exchange]
snap_to_properties = true

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = { order_units = 1.0 }
"#;

fn profile(text: &str, tables: &str) -> ProfileBacktest {
    ProfileBacktest::from_toml_str(&format!("{text}{tables}"))
        .expect("fixture profile parses")
        .with_stand_in(vike_strategy_lab::stand_in)
}

/// [`BARS`] strictly-rising bars for the one series, in a store with no DataFusion tree.
fn store() -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    let bars: Vec<Bar> =
        (0..BARS).map(|i| flat_bar_unit_volume(i as i64 * 1_000, 100.0 + i as f64 * 0.1)).collect();
    store.append_bars(VENUE, SYMBOL, INTERVAL, &bars, None).expect("the double stores bars");
    Arc::new(store)
}

fn refused<T>(run: Result<T, HarnessError>) -> HarnessError {
    run.err().expect("the run is refused")
}

fn not_built(word: EventsEngine, door: EventsDoor) -> HarnessError {
    HarnessError::from(RefusalBacktestProfile::RunEventsNotBuilt { word, door })
}

fn events(word: EventsEngine) -> String {
    format!("\n[run]\nevents = \"{}\"\n", word.word())
}

/// The two words whose driver is not built at the tick door: every tick door below must refuse each.
const UNBUILT: [EventsEngine; 2] = [EventsEngine::Core, EventsEngine::Both];

/// What this holds is the key's DEFAULT: a profile that omits `events` and one that names `simulator` produce the
/// same record. Both sides are this tree's code, so it says nothing about the tree before the key existed (the
/// suite's other profiles, which never name the key, are what hold that).
#[test]
fn a_named_simulator_and_an_absent_key_give_the_same_run() {
    let absent = run_backtest(&profile(BASE, ""), store()).expect("the simulator runs");
    let named = run_backtest(&profile(BASE, &events(EventsEngine::Simulator)), store())
        .expect("the simulator runs");
    assert!(
        absent.equity_curve.len() > 1,
        "the run stepped, so the comparison below compares something"
    );
    assert_eq!(format!("{named:?}"), format!("{absent:?}"));
}

fn both_one_run(door: EventsDoor) -> HarnessError {
    HarnessError::from(RefusalBacktestProfile::RunEventsBothOneRun { door })
}

/// How many hours [`core_only`]'s series holds: enough for the cross to trade in each window.
const SWEPT_HOURS: usize = 500;

/// The probe's size searched, for the doors that run a grid.
const PROBE_GRID: &str = "[paramscan]\nsize.order_units = [1.0, 2.0]\n";

/// A profile on the core: the probe's `cross` rule over [`SYMBOL`]'s [`SWEPT_HOURS`] hours ([`core_store`]), `tables`
/// after it, built for the core ALONE (no simulator stand-in), so a door that built the simulator's strategy fails.
fn core_only(tables: &str) -> ProfileBacktest {
    let text = probe_text(EventsEngine::Core, &[SYMBOL], SWEPT_HOURS, "doors", "cross", tables);
    let profile = ProfileBacktest::from_toml_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    profile.with_stand_in_core(core_probe)
}

/// [`core_only`]'s bars.
fn core_store() -> Arc<dyn HistoryStore + Send + Sync> {
    hourly_store(&[SYMBOL], SWEPT_HOURS)
}

/// Every row of a sweep ran: each holds its results and no error.
fn every_row_ran(report: &ParamscanReport) {
    assert!(!report.rows.is_empty(), "the sweep has rows");
    for row in &report.rows {
        assert!(row.error.is_none(), "{:?}: {:?}", row.overrides, row.error);
        assert!(row.report.is_some(), "{:?} holds its results", row.overrides);
    }
}

/// `core` and `both` run at the bar door, `core` at each door that runs many too (a sweep, a walk-forward, a
/// permutation test), where `both` is refused by its own words (`RunEventsBothOneRun`): the tick door refuses both
/// words by its own name.
#[test]
fn events_core_refuses_every_door_it_is_not_built_at() {
    let swept = run_paramscan(&core_only(PROBE_GRID), core_store(), RankMetric::Sharpe);
    every_row_ran(&swept.expect("core runs at the sweep door"));
    let walk = run_walkforward(&core_only("[walkforward]\nn_splits = 4\n"), core_store());
    assert_eq!(walk.expect("core runs at the walk-forward door").steps.len(), 4);
    let permutation = core_only("[permutation]\npermutations = 3\n");
    let tested = run_permutation_profile(&permutation, core_store(), None);
    assert_eq!(tested.expect("core runs at the permutation door").permuted_scores.len(), 3);
    let both = events(EventsEngine::Both);
    let sweep = format!("\n[paramscan]\nsize.order_units = [1.0, 2.0]\n{both}");
    assert_eq!(
        refused(run_paramscan(&profile(BASE, &sweep), store(), RankMetric::default())),
        both_one_run(EventsDoor::Sweep)
    );
    assert_eq!(
        refused(run_walkforward(
            &profile(BASE, &format!("\n[walkforward]\nn_splits = 4\n{both}")),
            store()
        )),
        both_one_run(EventsDoor::WalkForward)
    );
    let permutation = format!("\n[permutation]\npermutations = 3\n{both}");
    assert_eq!(
        refused(run_permutation_profile(&profile(BASE, &permutation), store(), None)),
        both_one_run(EventsDoor::Permutation)
    );
    for word in UNBUILT {
        assert_eq!(
            refused(run_backtest(&profile(TICK, &events(word)), store())),
            not_built(word, EventsDoor::Ticks)
        );
    }
}

/// `[paramscan]` over the base profile's one param, then `events`: the sweep and walk doors below read the grid.
fn grid(word: EventsEngine) -> String {
    format!("\n[paramscan]\nsize.order_units = [1.0, 2.0]\n{}", events(word))
}

/// The sweep driver, on the core and under `both`. It carries no line of its own: the grid and TPE both pass through
/// `optimize`, so this goes red when `optimize`'s refusal goes, as the `run_paramscan` case of
/// `events_core_refuses_every_door_it_is_not_built_at` does (each point would refuse `both` in a row of its own).
#[test]
fn events_core_runs_at_the_sweep_driver_and_both_is_refused_there() {
    let plan = || {
        SweepPlan::new(
            SearchMethod::Grid,
            RankChoice::Metric(RankMetric::Sharpe),
            ParamscanExecution::Sequential,
        )
    };
    let swept = sweep(&core_only(PROBE_GRID), core_store(), plan());
    every_row_ran(&swept.expect("core runs at the sweep driver").report);
    let run = sweep(&profile(BASE, &grid(EventsEngine::Both)), store(), plan());
    assert_eq!(refused(run), both_one_run(EventsDoor::Sweep));
}

/// Euler's entry spells the search's steps out and never calls `optimize`: its own line is the only one it has.
#[test]
fn events_core_runs_at_the_euler_entry_and_both_is_refused_there() {
    let euler = |profile: &ProfileBacktest, store| {
        run_paramscan_euler_execution(
            profile,
            store,
            &RankMetric::default().objective(),
            "sharpe",
            &SearchEulerConfig::with_depth(0),
            ParamscanExecution::Sequential,
        )
    };
    let (report, _) =
        euler(&core_only(PROBE_GRID), core_store()).expect("core runs at the euler entry");
    every_row_ran(&report);
    let run = euler(&profile(BASE, &grid(EventsEngine::Both)), store());
    assert_eq!(refused(run), both_one_run(EventsDoor::Sweep));
}

/// A sweep over a tick tape runs its points on the tick lane, so both sweep entries answer the tick door's refusal
/// once, before any point (not one failed row a point).
#[test]
fn events_core_is_refused_at_the_sweep_doors_over_a_tick_tape() {
    for word in UNBUILT {
        let swept = tick_walk(word, TICK_GRID);
        let run = run_paramscan(&swept, store(), RankMetric::default());
        assert_eq!(refused(run), not_built(word, EventsDoor::Ticks), "{word}: the grid");
        let run = run_paramscan_euler_execution(
            &swept,
            store(),
            &RankMetric::default().objective(),
            "sharpe",
            &SearchEulerConfig::with_depth(0),
            ParamscanExecution::Sequential,
        );
        assert_eq!(refused(run), not_built(word, EventsDoor::Ticks), "{word}: euler");
    }
}

/// The searched walk (`optimized_walk`, the body of every `run_walkforward_optimized*`), over bars: it runs on the
/// core, every window's points scored on it, and refuses `both`.
#[test]
fn events_core_runs_at_the_searched_walk_and_both_is_refused_there() {
    let searched = |profile: &ProfileBacktest, store| {
        run_walkforward_optimized_with(
            profile,
            store,
            WalkforwardWindowSearch::Sweep,
            WalkforwardMode::Anchored,
            &RankMetric::default().objective(),
        )
    };
    let walk = core_only(&format!("{PROBE_GRID}[walkforward]\nn_splits = 4\n"));
    let report = searched(&walk, core_store()).expect("core runs at the searched walk");
    assert_eq!(report.steps.len(), 4);
    assert!(report.steps.iter().all(|step| step.chosen_params.is_some()), "every window chose");
    let walk = format!("\n[walkforward]\nn_splits = 4\n{}", grid(EventsEngine::Both));
    let run = searched(&profile(BASE, &walk), store());
    assert_eq!(refused(run), both_one_run(EventsDoor::WalkForward));
}

/// The combinatorial walk (`combinatorial_walk`), over bars: the fixed cut and the searched one run on the core, and
/// `both` is refused.
#[test]
fn events_core_runs_at_the_combinatorial_walk_and_both_is_refused_there() {
    let cut = |profile: &ProfileBacktest, store, search| {
        run_walkforward_combinatorial(
            profile,
            store,
            CombinatorialSplits { groups: 4, test_groups: 1, embargo_bars: 0 },
            search,
            &RankMetric::default().objective(),
            None,
        )
    };
    for search in [WalkforwardWindowSearch::None, WalkforwardWindowSearch::Sweep] {
        let run = cut(&core_only(PROBE_GRID), core_store(), search);
        run.unwrap_or_else(|e| panic!("{search:?}: core runs at the combinatorial walk: {e:?}"));
    }
    let run =
        cut(&profile(BASE, &events(EventsEngine::Both)), store(), WalkforwardWindowSearch::None);
    assert_eq!(refused(run), both_one_run(EventsDoor::WalkForward));
}

/// A tick tape's walk profile: the in-crate tick walks' momentum over two days
/// (`walkforward::ticks_tests`'s `walk_text`), `events` in the one `[run]` table and `tail` after the params.
/// The tape is never read: each walk reads the key before it prepares one, so the store here is any store.
fn tick_walk(word: EventsEngine, tail: &str) -> ProfileBacktest {
    ProfileBacktest::from_toml_str(&format!(
        r#"
[data]
venue = "binance"
symbols = ["BTCUSDT"]
kind = "tick"
from = "0"
to = "172799999"

[account]
initial_capital = 1000000.0

[run]
seed_bar_interval_ms = 60000
events = "{}"

[strategy]
file = "trend/momentum.rs"
[strategy.params]
qty = 0.05
sl = 450.0
time_limit_ms = 3600000
cooldown_ms = 300000

{tail}
"#,
        word.word()
    ))
    .expect("the tick walk profile loads")
    .with_stand_in(vike_strategy_lab::stand_in)
}

/// The tick walks' `[paramscan]` grid, for the searched and the combinatorial cuts.
const TICK_GRID: &str = "[paramscan]\nthreshold = [40.0, 80.0]\ntp = [300.0, 600.0]\n";

/// Each of the three walks over a tick tape reads the key BEFORE it branches to the tick lane, at the tick door (a
/// walk over ticks runs its windows on the tick lane): these reach the refusal with a profile the tick lane would
/// otherwise run (`walkforward::ticks_tests`' own), one test a walk so each goes red for its own line.
#[test]
fn events_core_is_refused_at_the_fixed_walk_over_a_tick_tape() {
    for word in UNBUILT {
        let run = run_walkforward(&tick_walk(word, "[walkforward]\nn_splits = 3\n"), store());
        assert_eq!(refused(run), not_built(word, EventsDoor::Ticks));
    }
}

#[test]
fn events_core_is_refused_at_the_searched_walk_over_a_tick_tape() {
    let walk = "[walkforward]\ntrain = \"6h\"\ntest = \"6h\"\nmode = \"rolling\"\nsearch = \"paramscan\"\n";
    for word in UNBUILT {
        let run =
            run_walkforward_optimized(&tick_walk(word, &format!("{TICK_GRID}\n{walk}")), store());
        assert_eq!(refused(run), not_built(word, EventsDoor::Ticks));
    }
}

#[test]
fn events_core_is_refused_at_the_combinatorial_walk_over_a_tick_tape() {
    let walk = "[walkforward]\ngroups = 4\ntest_groups = 2\nsearch = \"paramscan\"\n";
    for word in UNBUILT {
        let profile = tick_walk(word, &format!("{TICK_GRID}\n{walk}"));
        let run = run_walkforward_combinatorial_profile(&profile, store(), None);
        assert_eq!(refused(run), not_built(word, EventsDoor::Ticks));
    }
}

#[test]
fn an_unknown_events_word_is_refused_by_name_at_a_door() {
    let run = run_backtest(&profile(BASE, "\n[run]\nevents = \"vector\"\n"), store());
    assert_eq!(
        refused(run),
        HarnessError::from(RefusalBacktestProfile::RunEventsUnknown { other: "vector".into() })
    );
}

// ---- the run on the core, against the simulator's ----

/// The probe runs' bars, on [`VENUE`].
const HOURLY: BarInterval = BarInterval::Time { count: 1, unit: TimeUnit::Hour };
/// Each mount's capital.
const CASH: f64 = 100_000.0;
/// How many orders [`Mode::Flood`] places, past what the core keeps of its denials.
const FLOOD: usize = 40;
/// How many bars [`Mode::Stop`]'s run holds: its last is the one it places a market buy at.
const STOP_BARS: usize = 50;

/// `n` bars of each of `symbols`, each on its own seed, in a store with no DataFusion tree.
fn hourly_store(symbols: &[&str], n: usize) -> Arc<dyn HistoryStore + Send + Sync> {
    let store = HistoryStoreMemory::new();
    for (k, symbol) in symbols.iter().enumerate() {
        let bars = lcg_bars(n, SEED ^ (k as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        store.append_bars(VENUE, symbol, HOURLY, &bars, None).expect("the double stores bars");
    }
    Arc::new(store)
}

/// What one mount heard on one engine.
#[derive(Default)]
struct Heard {
    fills: Vec<Fill>,
    trades: Vec<TradeClosedRow>,
    /// [`Mode::Read`]'s reads, one a bar: its own symbol's tick (bits) and market day.
    reads: Vec<(Option<u64>, MarketDayKind)>,
    /// [`Mode::Price`]'s one limit, at the price it named; [`Mode::Stop`]'s one market buy, which names none (NaN).
    placed: Vec<f64>,
    /// [`Mode::Lot`]'s reads, one a bar: its own symbol's position (bits).
    positions: Vec<u64>,
}

/// Every mount's [`Heard`], by `{engine}/{tag}/{symbol}`: a stand-in is a `fn`, so it finds its mount's here. Each
/// test names its own tag; a strategy the run builds and never steps (the simulator's, built beside the core's) hears
/// nothing.
static HEARD: Mutex<Vec<(String, Arc<Mutex<Heard>>)>> = Mutex::new(Vec::new());

fn heard_at(key: &str) -> Arc<Mutex<Heard>> {
    let mut all = HEARD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, heard)) = all.iter().find(|(k, _)| k == key) {
        return Arc::clone(heard);
    }
    let heard = Arc::new(Mutex::new(Heard::default()));
    all.push((key.to_string(), Arc::clone(&heard)));
    heard
}

/// What the mount of `symbol` heard on `engine` in the test `tag`.
fn heard(engine: &str, tag: &str, symbol: &str) -> Arc<Mutex<Heard>> {
    heard_at(&format!("{engine}/{tag}/{symbol}"))
}

/// What a [`Probe`] does at each bar.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// The strategy file's rule.
    Cross,
    /// Nothing: no order.
    Idle,
    /// One market order of one unit a bar from the second bar, [`FLOOD`] of them.
    Flood,
    /// One market buy at the second bar, of [`Probe::lot`]: one unit on the simulator, two on the core.
    Lopsided,
    /// No order: its own symbol's tick and market day read each bar ([`Heard::reads`]).
    Read,
    /// [`Mode::Read`]'s reads, and on the first bar one sell limit a little above the close, off its tick's grid
    /// ([`Heard::placed`]): the bar after opens at that close, so the limit fills at its own price once a high
    /// reaches it.
    Price,
    /// [`Mode::Price`]'s limit put on its own tick's grid first (`vike_model::sent_on_grid`, a sell up): the core's
    /// gate leaves it where it is, so the two engines fill it at one price.
    OnGrid,
    /// One post-only buy far above the second bar's close: it would take the ask that bar offered.
    PostOnly,
    /// A buy of 0.03 every 97th bar and a sell of 0.02 every 151st: a position added to at many prices, so a slot
    /// holds several open lots at once, closed first in first out, in part.
    Pyramid,
    /// One buy limit at half the first bar's close, which rests to the run's end unfilled; a market buy of a half
    /// on the last bar ([`STOP_BARS`]); one market buy in `on_stop`, after the last bar ([`Heard::placed`]).
    Stop,
    /// [`Mode::Flood`]'s orders but on the sixth bar, which places one post-only buy of 0.02 far above the close in
    /// its stead, which the book refuses: a rejection among the denials, on a bar of its own.
    FloodRejected,
    /// One post-only buy far above the close a bar from the second bar, [`FLOOD`] of them: each the book refuses.
    RejectFlood,
    /// [`Mode::Flood`]'s orders, and a post-only buy of 0.02 far above the close a bar from the second bar,
    /// [`FLOOD`] and a half of them: denials and rejections, each past the core's cap at its own bar.
    FloodBoth,
    /// Its own symbol's position read each bar ([`Heard::positions`]), and [`LOT_ORDERS`] placed: 0.1 and 0.2
    /// bought, then 0.1 and 0.2 sold, sums a 0.1 lot holds only within float dust.
    Lot,
    /// One market buy of one unit on each bar it is flat, and on that buy's fill a sell trailing stop that waits for
    /// [`TRAIL_ACTIVATION`] of the fill's price and trails [`TRAIL_DISTANCE`] of it: an exit placed in a fill's hook.
    Trail,
    /// [`Mode::Lopsided`]'s market SELL: one at the second bar, of [`Probe::lot`] (the open-position limits' short twin).
    LopsidedShort,
    /// One buy limit at half the first bar's close, which rests to the run's end unfilled: an entry that holds its
    /// open-position slot while it rests.
    Rest,
    /// [`Mode::Lopsided`]'s buy, and at the fifth bar a market sell of it: a close placed in a step.
    SwapOut,
    /// One market buy of one unit at the fifth bar and one at the sixth: an entry in [`Mode::SwapOut`]'s step and the
    /// same entry a step later.
    SwapIn,
}

/// [`Mode::Trail`]'s activation, as a fraction of its entry's fill price: just under it, so the close of the bar
/// before (the bar's open on these bars) has reached it and a falling bar's own close has not.
const TRAIL_ACTIVATION: f64 = 0.999;
/// [`Mode::Trail`]'s trailing distance, as a fraction of its entry's fill price.
const TRAIL_DISTANCE: f64 = 0.002;

/// [`Mode::Lot`]'s market orders: at which bar, which side, how much.
const LOT_ORDERS: [(usize, i32, f64); 4] = [(2, 1, 0.1), (4, 1, 0.2), (6, -1, 0.1), (8, -1, 0.2)];

/// The post-only verb, which each engine's broker names its own way (`OrderBroker` carries none).
trait PostOnly {
    fn buy_post_only(&mut self, symbol: &str, qty: f64, price: f64);
}

impl PostOnly for OrderBrokerSimulator {
    fn buy_post_only(&mut self, symbol: &str, qty: f64, price: f64) {
        self.submit_limit_post_only(symbol, 1, qty, price, 1.0, true, None);
    }
}

impl PostOnly for LiveBroker<'_> {
    fn buy_post_only(&mut self, _symbol: &str, qty: f64, price: f64) {
        self.submit_limit_post_only(SymbolId::OWN, 1, qty, price);
    }
}

/// The strategy file's `RuleRun` with every hook `RuleRun` implements forwarded (the bench's `Probe`), what it heard
/// recorded, its mount named by its params: `symbol`, `tag` and `mode` (`cross`, `idle`, `flood`, `lopsided`, `read`,
/// `price`, `postonly`, `pyramid`, `stop`, `floodrejected`, `rejectflood`, `floodboth`, `lot`, `trail`,
/// `lopsidedshort`, `rest`, `swapout` or `swapin`); the rule's
/// entries take the run's `size`.
struct Probe {
    run: RuleRun<Box<dyn Rule + Send>>,
    heard: Arc<Mutex<Heard>>,
    mode: Mode,
    bars: usize,
    /// What [`Mode::Lopsided`] buys on this engine.
    lot: f64,
    symbol: String,
    /// The closed rows of THIS run already recorded: the points of a sweep share one log by their tag.
    booked: usize,
}

impl Probe {
    fn of(engine: &str, params: &Params) -> Result<Self, String> {
        let word = |key: &str| {
            params.get(key).and_then(|v| v.as_str()).ok_or(format!("the probe reads a {key}"))
        };
        let symbol = word("symbol")?;
        let mode = match word("mode")? {
            "cross" => Mode::Cross,
            "idle" => Mode::Idle,
            "flood" => Mode::Flood,
            "lopsided" => Mode::Lopsided,
            "read" => Mode::Read,
            "price" => Mode::Price,
            "ongrid" => Mode::OnGrid,
            "postonly" => Mode::PostOnly,
            "pyramid" => Mode::Pyramid,
            "stop" => Mode::Stop,
            "floodrejected" => Mode::FloodRejected,
            "rejectflood" => Mode::RejectFlood,
            "floodboth" => Mode::FloodBoth,
            "lot" => Mode::Lot,
            "trail" => Mode::Trail,
            "lopsidedshort" => Mode::LopsidedShort,
            "rest" => Mode::Rest,
            "swapout" => Mode::SwapOut,
            "swapin" => Mode::SwapIn,
            other => return Err(format!("no probe mode {other}")),
        };
        let heard = heard_at(&format!("{engine}/{}/{symbol}", word("tag")?));
        // the run's `size`, as a built file reads it (every probe profile states one)
        let size = vike_model::TradeSize::resolve(params.get("size"), None);
        let run = RuleRun::new(ema_cross::events(params), Symbol::new(symbol))
            .trade_size(size.map_err(|e| e.to_string())?.size)
            .bound_exits(true);
        let lot = if engine == "core" { 2.0 } else { 1.0 };
        Ok(Probe { run, heard, mode, bars: 0, lot, symbol: symbol.to_string(), booked: 0 })
    }

    /// [`Mode::Read`]'s read: its own symbol's tick and market day; the tick.
    fn read<B: OrderBroker>(&self, broker: &B) -> Option<f64> {
        let tick = broker.instrument_grid(SymbolId::OWN).and_then(|g| g.tick_size);
        let day = broker.market_day(SymbolId::OWN);
        let mut heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        heard.reads.push((tick.map(f64::to_bits), day));
        tick
    }
}

impl<B: OrderBroker + PostOnly> Strategy<B> for Probe {
    fn inputs(&self) -> Vec<String> {
        Strategy::<B>::inputs(&self.run)
    }
    fn symbols(&self) -> Vec<String> {
        Strategy::<B>::symbols(&self.run)
    }
    fn commission_stated(&self) -> Option<CommissionSchedule> {
        Strategy::<B>::commission_stated(&self.run)
    }
    fn stated_slippage(&self) -> Option<ProfileEngineSlippage> {
        Strategy::<B>::stated_slippage(&self.run)
    }
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        self.bars += 1;
        match self.mode {
            Mode::Cross => self.run.on_bar(broker, bar),
            Mode::Idle => {}
            Mode::Flood if (2..FLOOD + 2).contains(&self.bars) => {
                broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
            }
            Mode::Flood => {}
            Mode::RejectFlood if (2..FLOOD + 2).contains(&self.bars) => {
                broker.buy_post_only(&self.symbol, 1.0, bar.close * 1.1);
            }
            Mode::RejectFlood => {}
            Mode::FloodRejected if self.bars == 6 => {
                broker.buy_post_only(&self.symbol, 0.02, bar.close * 1.1);
            }
            Mode::FloodRejected if (2..FLOOD + 2).contains(&self.bars) => {
                broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
            }
            Mode::FloodRejected => {}
            Mode::FloodBoth => {
                if (2..FLOOD + 2).contains(&self.bars) {
                    broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
                }
                if (2..FLOOD * 3 / 2 + 2).contains(&self.bars) {
                    broker.buy_post_only(&self.symbol, 0.02, bar.close * 1.1);
                }
            }
            Mode::Lopsided if self.bars == 2 => {
                broker.place(SymbolId::OWN, "", 1, self.lot, OrderPlacement::Market, false);
            }
            Mode::Lopsided => {}
            Mode::LopsidedShort if self.bars == 2 => {
                broker.place(SymbolId::OWN, "", -1, self.lot, OrderPlacement::Market, false);
            }
            Mode::LopsidedShort => {}
            Mode::Rest if self.bars == 1 => {
                let price = bar.close * 0.5;
                broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Limit { price }, false);
            }
            Mode::Rest => {}
            Mode::SwapOut if self.bars == 2 || self.bars == 5 => {
                let side = if self.bars == 2 { 1 } else { -1 };
                broker.place(SymbolId::OWN, "", side, self.lot, OrderPlacement::Market, false);
            }
            Mode::SwapOut => {}
            Mode::SwapIn if self.bars == 5 || self.bars == 6 => {
                broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
            }
            Mode::SwapIn => {}
            Mode::Read => {
                self.read(broker);
            }
            Mode::Price | Mode::OnGrid => {
                let tick = self.read(broker);
                if self.bars == 1 {
                    let mut price = bar.close * 1.0005 + 0.4 * tick.expect("its own symbol's tick");
                    if self.mode == Mode::OnGrid {
                        price = vike_model::sent_on_grid(-1, Some(price), 1.0, tick, None)
                            .0
                            .expect("a price");
                    }
                    broker.place(
                        SymbolId::OWN,
                        "",
                        -1,
                        1.0,
                        OrderPlacement::Limit { price },
                        false,
                    );
                    let mut heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
                    heard.placed.push(price);
                }
            }
            Mode::PostOnly if self.bars == 2 => {
                broker.buy_post_only(&self.symbol, 1.0, bar.close * 1.1);
            }
            Mode::PostOnly => {}
            Mode::Pyramid if self.bars % 97 == 2 => {
                broker.place(SymbolId::OWN, "", 1, 0.03, OrderPlacement::Market, false);
            }
            Mode::Pyramid if self.bars % 151 == 7 => {
                broker.place(SymbolId::OWN, "", -1, 0.02, OrderPlacement::Market, false);
            }
            Mode::Stop if self.bars == 1 => {
                let price = bar.close * 0.5;
                broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Limit { price }, false);
            }
            Mode::Stop if self.bars == STOP_BARS => {
                broker.place(SymbolId::OWN, "", 1, 0.5, OrderPlacement::Market, false);
            }
            Mode::Pyramid | Mode::Stop => {}
            Mode::Lot => {
                let position = broker.position(SymbolId::OWN).to_bits();
                self.heard.lock().unwrap_or_else(PoisonError::into_inner).positions.push(position);
                if let Some(&(_, side, size)) = LOT_ORDERS.iter().find(|(at, ..)| *at == self.bars)
                {
                    broker.place(SymbolId::OWN, "", side, size, OrderPlacement::Market, false);
                }
            }
            Mode::Trail if broker.position(SymbolId::OWN) == 0.0 => {
                broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
            }
            Mode::Trail => {}
        }
    }
    fn on_stop(&mut self, broker: &mut B) {
        if self.mode == Mode::Stop {
            broker.place(SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
            self.heard.lock().unwrap_or_else(PoisonError::into_inner).placed.push(f64::NAN);
        }
    }
    fn on_fill(&mut self, broker: &mut B, fill: &Fill) {
        if self.mode == Mode::Cross {
            self.run.on_fill(broker, fill);
        }
        if self.mode == Mode::Trail && fill.side > 0 {
            let (trail, activation) = (fill.price * TRAIL_DISTANCE, fill.price * TRAIL_ACTIVATION);
            let exit = OrderPlacement::Trailing { trail, activation: Some(activation) };
            broker.place(SymbolId::OWN, "", -1, fill.size, exit, true);
        }
        let mut heard = self.heard.lock().unwrap_or_else(PoisonError::into_inner);
        heard.fills.push(fill.clone());
        if let Some(rows) = broker.closed_trades() {
            heard.trades.extend_from_slice(&rows[self.booked..]);
            self.booked = rows.len();
        }
    }
    fn on_order_event(&mut self, broker: &mut B, event: &OrderEvent) {
        if self.mode == Mode::Cross {
            self.run.on_order_event(broker, event);
        }
    }
}

/// The simulator's stand-in for the probe's file ([`ProfileBacktest::with_stand_in`]).
fn sim_probe(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn Strategy<OrderBrokerSimulator> + Send>, String> {
    Ok(Box::new(Probe::of("sim", params)?))
}

/// The core's ([`ProfileBacktest::with_stand_in_core`]).
fn core_probe(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String> {
    Ok(Box::new(Probe::of("core", params)?))
}

/// A probe's `[strategy.params]` (or a mount's) on `symbol`.
fn probe_params(symbol: &str, tag: &str, mode: &str) -> String {
    format!(
        "size = {{ order_units = 1.0 }}\nsymbol = \"{symbol}\"\ntag = \"{tag}\"\nmode = \"{mode}\"\n"
    )
}

/// `n` hourly bars of `symbols` on `word`, each symbol its own probe in `mode` (one symbol: the `[strategy]`;
/// several: a portfolio, a mount a symbol, [`CASH`] each), every table of `tables` after them.
fn probe_text(
    word: EventsEngine,
    symbols: &[&str],
    n: usize,
    tag: &str,
    mode: &str,
    tables: &str,
) -> String {
    let file = "trend/backtest_single_ema_cross.rs";
    let strategies = match symbols {
        [one] => {
            format!(
                "[strategy]\nfile = \"{file}\"\n[strategy.params]\n{}",
                probe_params(one, tag, mode)
            )
        }
        several => several.iter().map(|s| probe_mount(s, tag, mode)).collect(),
    };
    probe_text_of(word, symbols, n, &strategies, tables)
}

/// A `[[mounts]]` row of one probe on `symbol`.
fn probe_mount(symbol: &str, tag: &str, mode: &str) -> String {
    format!(
        "[[mounts]]\nsymbols = [\"{symbol}\"]\n[mounts.strategy]\nfile = \"trend/backtest_single_ema_cross.rs\"\n\
         [mounts.strategy.params]\n{}\n",
        probe_params(symbol, tag, mode)
    )
}

/// [`probe_text`] with its strategies written out: `strategies` the `[strategy]` or `[[mounts]]` tables.
fn probe_text_of(
    word: EventsEngine,
    symbols: &[&str],
    n: usize,
    strategies: &str,
    tables: &str,
) -> String {
    let names: Vec<String> = symbols.iter().map(|s| format!("\"{s}\"")).collect();
    format!(
        r#"
name = "events-core-probe"

[data]
venue = "user"
symbols = [{names}]
kind = "bar"
interval = "1h"
from = "{START}"
to = "{to}"

[account]
initial_capital = {capital:?}
margin_mode = "Cross"

[run]
events = "{word}"

{strategies}
{tables}
"#,
        names = names.join(", "),
        to = START + n as i64 * HOUR,
        capital = CASH * symbols.len() as f64,
        word = word.word(),
    )
}

/// `text` loaded, every probe built by both stand-ins.
fn probe_profile(text: &str) -> ProfileBacktest {
    ProfileBacktest::from_toml_str(text)
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
        .with_stand_in(sim_probe)
        .with_stand_in_core(core_probe)
}

/// The run of [`probe_text`] over [`hourly_store`].
fn probe_run(
    word: EventsEngine,
    symbols: &[&str],
    n: usize,
    tag: &str,
    mode: &str,
    tables: &str,
) -> Result<TradingRecord, HarnessError> {
    let profile = probe_profile(&probe_text(word, symbols, n, tag, mode, tables));
    run_backtest(&profile, hourly_store(symbols, n))
}

/// A fill as the two engines must agree on it: when, which side, how much, at what price and commission, maker or not.
fn fill_bits(fills: &[Fill]) -> Vec<(i64, i32, u64, u64, u64, bool)> {
    fills
        .iter()
        .map(|f| {
            (
                f.timestamp,
                f.side,
                f.size.to_bits(),
                f.price.to_bits(),
                f.commission.to_bits(),
                f.is_maker,
            )
        })
        .collect()
}

/// A closed-trade row as the two engines must agree on it (the bar indices are each engine's own count).
type RowBits = (Symbol, i32, i64, u64, i64, u64, u64, u64, u64, u64);

fn row_bits(rows: &[TradeClosedRow]) -> Vec<RowBits> {
    rows.iter()
        .map(|r| {
            (
                r.symbol,
                r.side,
                r.entry_timestamp,
                r.entry_price.to_bits(),
                r.exit_timestamp,
                r.exit_price.to_bits(),
                r.qty.to_bits(),
                r.pnl.to_bits(),
                r.commission.to_bits(),
                r.net.to_bits(),
            )
        })
        .collect()
}

/// The mount of each of `symbols` heard on the core what it heard on the simulator, fill for fill and row for row,
/// and traded enough for that to say something.
fn assert_heard_alike(tag: &str, symbols: &[&str]) {
    for symbol in symbols {
        let (sim, core) = (heard("sim", tag, symbol), heard("core", tag, symbol));
        let sim = sim.lock().unwrap_or_else(PoisonError::into_inner);
        let core = core.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(
            sim.fills.len() >= 11,
            "{symbol}: the simulator traded ({} fills)",
            sim.fills.len()
        );
        assert_eq!(fill_bits(&core.fills), fill_bits(&sim.fills), "{symbol}: the fills");
        assert!(!sim.trades.is_empty(), "{symbol}: the simulator closed trades");
        assert_eq!(row_bits(&core.trades), row_bits(&sim.trades), "{symbol}: the closed rows");
    }
}

#[test]
fn a_single_symbol_run_on_the_core_fills_and_closes_as_the_simulator() {
    let (tag, symbols) = ("single", ["BTCUSDT"]);
    probe_run(EventsEngine::Simulator, &symbols, 20_000, tag, "cross", "").expect("the sim runs");
    probe_run(EventsEngine::Core, &symbols, 20_000, tag, "cross", "").expect("the core runs");
    assert_heard_alike(tag, &symbols);
}

#[test]
fn a_portfolio_run_on_the_core_fills_and_closes_as_the_simulator() {
    let (tag, symbols) = ("folio", ["BTCUSDT", "S1USDT", "S2USDT"]);
    probe_run(EventsEngine::Simulator, &symbols, 5_000, tag, "cross", "").expect("the sim runs");
    probe_run(EventsEngine::Core, &symbols, 5_000, tag, "cross", "").expect("the core runs");
    assert_heard_alike(tag, &symbols);
}

/// The record's round trips are the fills the mount heard, folded: what the paper book captured is what the core
/// delivered.
#[test]
fn the_captured_fills_are_the_fills_the_mount_heard() {
    let tag = "captured";
    let record = probe_run(EventsEngine::Core, &["BTCUSDT"], 5_000, tag, "cross", "")
        .expect("the core runs");
    let heard = heard("core", tag, "BTCUSDT");
    let heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
    let events: Vec<FillEvent> =
        heard.fills.iter().zip(0u64..).map(|(f, n)| fill_event(f, Venue::User, n)).collect();
    let folded = vike_analytics::reconstruct_trades(&events);
    assert!(!folded.is_empty(), "the mount traded");
    assert_eq!(trade_bits(&record.trades), trade_bits(&folded));
    let TradingRecordSource::Backtest(counts) = &record.source else {
        panic!("not a backtest's record")
    };
    assert_eq!((counts.maker_fills + counts.taker_fills) as usize, heard.fills.len());
}

/// Refused under the word the profile wrote, `core` or `both`.
#[test]
fn a_strategy_with_no_core_route_is_refused() {
    for word in UNBUILT {
        let text = probe_text(word, &["BTCUSDT"], 100, "no-core", "cross", "");
        let profile =
            ProfileBacktest::from_toml_str(&text).expect("it loads").with_stand_in(sim_probe);
        let file = "trend/backtest_single_ema_cross.rs".to_string();
        assert_eq!(
            refused(run_backtest(&profile, hourly_store(&["BTCUSDT"], 100))),
            HarnessError::from(RefusalBacktestProfile::RunEventsStrategyNoCore { word, file })
        );
    }
}

/// How many times [`sim_refusing`] was asked to build.
static SIM_ASKED: AtomicUsize = AtomicUsize::new(0);

/// A simulator build that refuses, counting each ask in [`SIM_ASKED`].
fn sim_refusing(
    _file: &str,
    _params: &Params,
) -> Result<Box<dyn Strategy<OrderBrokerSimulator> + Send>, String> {
    SIM_ASKED.fetch_add(1, Ordering::SeqCst);
    Err("this file's simulator build refuses".to_string())
}

/// **A run on the core never builds the simulator's strategy**: a file whose simulator build refuses runs on the core,
/// and every reader of what it states around a run reads the core's build too, never asking the simulator's: its
/// inputs (`ProfileBacktest::declared_input_names`, and through it the door's `ProfileBacktest::read_kept_rows`) and
/// its costs (`vike_backtest::run::costs::run_costs`, and through it the report's
/// `vike_backtest::run::report::realism_stamp`). The same file on the simulator asks it, and is refused by it: the
/// count counts.
#[test]
fn a_run_on_the_core_never_builds_the_simulators_strategy() {
    let profile = |word| {
        ProfileBacktest::from_toml_str(&probe_text(word, &["BTCUSDT"], 200, "no-sim", "cross", ""))
            .expect("it loads")
            .with_stand_in(sim_refusing)
            .with_stand_in_core(core_probe)
    };
    let mut core = profile(EventsEngine::Core);
    let store = hourly_store(&["BTCUSDT"], 200);
    core.read_kept_rows(store.as_ref()).expect("its kept rows, the venues off the core's build");
    run_backtest(&core, store).expect("the core runs");
    core.declared_input_names().expect("its inputs, off the core's build");
    vike_backtest::run::costs::run_costs(&core).expect("its costs, off the core's build");
    vike_backtest::run::report::realism_stamp(&core);
    assert_eq!(SIM_ASKED.load(Ordering::SeqCst), 0, "the simulator's build was asked");
    let sim = run_backtest(&profile(EventsEngine::Simulator), hourly_store(&["BTCUSDT"], 200));
    assert!(sim.is_err(), "the simulator's build refuses its run");
    assert!(SIM_ASKED.load(Ordering::SeqCst) > 0, "the simulator's run asks its build");
}

/// The owner's ruling of 2026-12-22: a position within float dust of a whole number of lots IS that many lots, in the
/// book itself, on both engines alike. On a `[risk]` lot of 0.1, 0.1 and 0.2 bought hold 0.3 (the raw sum
/// `0.30000000000000004`), 0.1 sold leaves 0.2 (raw `0.20000000000000004`), 0.2 sold closes it at exactly 0; the
/// fills, the closed rows, the round trips and the money agree to the bit.
#[test]
fn a_position_on_its_lot_is_that_many_lots_on_both_engines() {
    let (tag, symbols, lot) = ("lot", ["BTCUSDT"], "[risk]\nlot_size = 0.1\n");
    let sim =
        probe_run(EventsEngine::Simulator, &symbols, 20, tag, "lot", lot).expect("the sim runs");
    let core = probe_run(EventsEngine::Core, &symbols, 20, tag, "lot", lot).expect("the core runs");
    let (sim_heard, core_heard) = (heard("sim", tag, "BTCUSDT"), heard("core", tag, "BTCUSDT"));
    let sim_heard = sim_heard.lock().unwrap_or_else(PoisonError::into_inner);
    let core_heard = core_heard.lock().unwrap_or_else(PoisonError::into_inner);
    let mut held = sim_heard.positions.clone();
    held.dedup();
    let on_lot: Vec<u64> = [0.0f64, 0.1, 0.3, 0.2, 0.0].iter().map(|p| p.to_bits()).collect();
    assert_eq!(held, on_lot, "the simulator's position, bar by bar");
    assert_eq!(core_heard.positions, sim_heard.positions, "the core's, bar by bar");
    assert_eq!(fill_bits(&core_heard.fills), fill_bits(&sim_heard.fills), "the fills");
    assert_eq!(row_bits(&core_heard.trades), row_bits(&sim_heard.trades), "the closed rows");
    assert_eq!(trade_bits(&core.trades), trade_bits(&sim.trades), "the round trips");
    assert_money_alike(&core, &sim);
}

/// A fill at the bar's close on the core, by the profile's `[exchange.in_bar] fill_at_close` and by the strategy
/// file's header `fill = "close"` alike: [`Mode::Lot`]'s market orders, placed on bars 2 to 8 of 20 (none on the
/// last), each fill at the close of the bar it was placed on (`vike_model::FillMode::Close`, at that close's price),
/// not at the next open. Each bar opens one above the previous close, so the price tells the two apart.
/// The backtest's engine is told no tier, and the core's close drain opens for it (`CoreThread::closes_on_paper`).
#[test]
fn a_market_order_fills_at_its_bars_close_under_fill_at_close_on_the_core() {
    let header = "//! ```toml\n//! [strategy]\n//! fill = \"close\"\n//! ```\nfn on_bar() {}\n";
    let cases = [
        ("lot-close", "[exchange.in_bar]\nfill_at_close = true\n", None),
        ("lot-close-file", "", Some(header)),
    ];
    // `lcg_bars` opens each bar at the previous close: one above it instead (the high with it, so it bounds the open)
    let gapped =
        lcg_bars(20, SEED).into_iter().map(|b| Bar { open: b.open + 1.0, high: b.high + 1.0, ..b });
    let bars: Vec<Bar> = gapped.collect();
    // the order placed on bar `bar` (1-based) meets that bar's close, at its end
    let at_close = LOT_ORDERS.map(|(bar, ..)| {
        (START + bar as i64 * HOUR, vike_model::FillMode::Close, bars[bar - 1].close.to_bits())
    });
    for (tag, tables, source) in cases {
        let text = probe_text(EventsEngine::Core, &["BTCUSDT"], 20, tag, "lot", tables);
        let mut profile = probe_profile(&text);
        if let Some(source) = source {
            for strategy in profile.strategies_mut() {
                strategy.source = Some(StrategySource::of(source.to_string()));
            }
        }
        let store = HistoryStoreMemory::new();
        store.append_bars(VENUE, "BTCUSDT", HOURLY, &bars, None).expect("the double stores bars");
        run_backtest(&profile, Arc::new(store)).expect("the core runs");
        let heard = heard("core", tag, "BTCUSDT");
        let heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
        let fills: Vec<_> =
            heard.fills.iter().map(|f| (f.timestamp, f.mode, f.price.to_bits())).collect();
        assert_eq!(fills, at_close, "{tag}: each at its own bar's end, at its close");
    }
}

/// The account rules of `[risk]` run on the core, and are refused at load on the simulator, which does not run them.
#[test]
fn an_account_rule_runs_on_the_core_and_is_refused_on_the_simulator() {
    let rule = "[risk]\nopen_risk_percent_max = 50.0\n";
    probe_run(EventsEngine::Core, &["BTCUSDT"], 500, "rule", "cross", rule)
        .expect("the core runs it");
    let text = probe_text(EventsEngine::Simulator, &["BTCUSDT"], 500, "rule", "cross", rule);
    assert_eq!(
        ProfileBacktest::from_toml_str(&text).err(),
        Some(HarnessError::from(RefusalBacktestProfile::RiskAccountRuleOnSimulator {
            key: "open_risk_percent_max"
        }))
    );
}

// ---- the core run's record ----

#[test]
fn an_idle_run_on_the_core_keeps_its_capital_and_one_point_a_step() {
    let record =
        probe_run(EventsEngine::Core, &["BTCUSDT"], 5_000, "idle", "idle", "").expect("it runs");
    assert_eq!(record.final_equity.to_bits(), CASH.to_bits());
    assert_eq!(record.equity_curve.len(), 5_000);
    let opens: Vec<i64> = (0..5_000).map(|i| START + i * HOUR).collect();
    assert_eq!(record.equity_timestamp, opens, "one point a step, stamped at its bars' open");
    assert!(record.equity_curve.iter().all(|e| e.to_bits() == CASH.to_bits()));
    assert_eq!(record.n_trades, 0);
    let closed = record.closed_trades.as_ref().expect("the closed-trade block is on by default");
    assert!(closed.trades.is_empty());
    // what the record does not carry yet is said, once
    let said = NoteBacktestEvents::CoreForecastsUnread.to_string();
    let lines = record.data_warnings.iter().filter(|w| w.words == said).count();
    assert_eq!(lines, 1, "{said}: {:?}", record.data_warnings);
}

/// 2020-01-07T00:00Z, a Tuesday: the kept-row runs' first bar, two whole FX days from any closed time.
const FX_START: i64 = START + 6 * 24 * HOUR;

/// One oanda pair of a kept-row run: its name, its kept row's name, the row's tick.
type KeptPair = (&'static str, &'static str, f64);

/// EURUSD on oanda's kept row of it (its tick `0.00001`).
const EURUSD: KeptPair = ("EURUSD", "EUR_USD", 0.00001);

/// A probe in `mode` on each of `pairs` over 48 hourly bars from [`FX_START`] on `word` (one pair: the `[strategy]`;
/// several: a portfolio, a mount a pair), handed each pair's kept row as a door holds it (its tick, its calendar the
/// FX week's).
fn kept_rows_run(
    word: EventsEngine,
    tag: &str,
    mode: &str,
    pairs: &[KeptPair],
) -> Result<TradingRecord, HarnessError> {
    kept_rows_run_dated(word, tag, mode, pairs, None, false).0
}

/// The tick of [`kept_rows_run_dated`]'s dated record: ten of EURUSD's kept tick.
const DATED_TICK: f64 = 0.0001;

/// [`kept_rows_run`] over a store that also holds, when `dated` states a tick, each pair's dated properties record of
/// it from a day before [`FX_START`], under `run.attach_dated_ticks` when `attach`; and how many properties reads the
/// run asked its store for ([`PropertiesCounted`]).
fn kept_rows_run_dated(
    word: EventsEngine,
    tag: &str,
    mode: &str,
    pairs: &[KeptPair],
    dated: Option<f64>,
    attach: bool,
) -> (Result<TradingRecord, HarnessError>, usize) {
    use vike_model::{Contract, ContractFx, Instrument, SymbolProperties};
    let n = 48;
    let file = "trend/backtest_single_ema_cross.rs";
    let strategies: String = match pairs {
        [(one, ..)] => {
            format!(
                "[strategy]\nfile = \"{file}\"\n[strategy.params]\n{}",
                probe_params(one, tag, mode)
            )
        }
        several => several.iter().map(|(s, ..)| probe_mount(s, tag, mode)).collect(),
    };
    let names: Vec<String> = pairs.iter().map(|(s, ..)| format!("\"{s}\"")).collect();
    let text = format!(
        "[data]\nvenue = \"oanda\"\nsymbols = [{names}]\nkind = \"bar\"\ninterval = \"1h\"\nfrom = \"{FX_START}\"\n\
         to = \"{to}\"\n\n[account]\ninitial_capital = {capital:?}\nmargin_mode = \"Cross\"\n\n[run]\n\
         events = \"{word}\"\n{attach}\n{strategies}",
        names = names.join(", "),
        to = FX_START + n * HOUR,
        capital = CASH * pairs.len() as f64,
        word = word.word(),
        attach = if attach { "attach_dated_ticks = true\n" } else { "" },
    );
    let mut profile = probe_profile(&text);
    let rows = pairs.iter().map(|&(_, name, tick)| {
        let (base, quote) = name.split_once('_').expect("a row named BASE_QUOTE");
        let mut row =
            Instrument::new(Venue::Oanda, name, base, quote, Contract::Fx(ContractFx::default()));
        row.properties.tick_size = tick;
        row
    });
    let series: Vec<(String, String)> =
        pairs.iter().map(|(s, ..)| ("oanda".to_string(), s.to_string())).collect();
    profile.kept =
        vike_backtest::run::KeptRows::of(&vike_catalog::spelled(rows.collect()), &series);
    let store = HistoryStoreMemory::new();
    for (k, (symbol, ..)) in pairs.iter().enumerate() {
        let bars: Vec<Bar> = lcg_bars(n as usize, SEED ^ k as u64)
            .into_iter()
            .map(|bar| Bar { timestamp: bar.timestamp - START + FX_START, ..bar })
            .collect();
        let origin = SeriesOrigin::venue(Venue::Oanda);
        store.append_bars(origin, symbol, HOURLY, &bars, None).expect("the double stores bars");
        if let Some(tick_size) = dated {
            let record =
                [(FX_START - 24 * HOUR, SymbolProperties { tick_size, ..Default::default() })];
            store
                .append_symbol_properties(origin, symbol, &record, None)
                .expect("the double stores it");
        }
    }
    let counted = Arc::new(PropertiesCounted { store, asks: AtomicUsize::new(0) });
    let record =
        run_backtest(&profile, Arc::clone(&counted) as Arc<dyn HistoryStore + Send + Sync>);
    (record, counted.asks.load(Ordering::Relaxed))
}

/// A store's bars and properties records, counting each properties read a run asks it for (a scan or an as-of).
struct PropertiesCounted {
    store: HistoryStoreMemory,
    asks: AtomicUsize,
}

impl HistoryStore for PropertiesCounted {
    fn load_bars(
        &self,
        origin: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: vike_data::TimestampRange,
    ) -> Result<Vec<Bar>, vike_data::HistoryStoreError> {
        self.store.load_bars(origin, symbol, interval, range)
    }
    fn scan_symbol_properties(
        &self,
        origin: SeriesOrigin,
        symbol: &str,
        range: vike_data::TimestampRange,
    ) -> Result<Vec<(i64, vike_model::SymbolProperties)>, vike_data::HistoryStoreError> {
        self.asks.fetch_add(1, Ordering::Relaxed);
        self.store.scan_symbol_properties(origin, symbol, range)
    }
    fn properties_as_of(
        &self,
        origin: SeriesOrigin,
        symbol: &str,
        ts: i64,
    ) -> Result<Option<vike_model::SymbolProperties>, vike_data::HistoryStoreError> {
        self.asks.fetch_add(1, Ordering::Relaxed);
        self.store.properties_as_of(origin, symbol, ts)
    }
    vike_data::hist_store_stubs!(inert: writes, scan_quotes, scan_trades, scan_book_updates, scan_equity,
        scan_exec_fills, scan_exec_orders);
}

/// A strategy on a venue with kept rows reads its symbol's tick and market day off the row on the core as on the
/// simulator: the row's tick (the core route carries it into the core's grid) and the FX week's day (the core's
/// series calendar), every bar; and the run says it read the kept row's tick in the simulator's own line.
#[test]
fn a_kept_rows_tick_and_market_day_read_on_the_core_as_on_the_simulator() {
    let tag = "kept";
    let sim = kept_rows_run(EventsEngine::Simulator, tag, "read", &[EURUSD]).expect("the sim runs");
    let core = kept_rows_run(EventsEngine::Core, tag, "read", &[EURUSD]).expect("the core runs");
    let (sim_heard, core_heard) = (heard("sim", tag, "EURUSD"), heard("core", tag, "EURUSD"));
    let sim_heard = sim_heard.lock().unwrap_or_else(PoisonError::into_inner);
    let core_heard = core_heard.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(sim_heard.reads.len(), 48, "a read a bar");
    let kept = (Some(0.00001f64.to_bits()), MarketDayKind::FxWeek);
    assert!(
        sim_heard.reads.iter().all(|read| *read == kept),
        "the simulator reads the row: {:?}",
        sim_heard.reads
    );
    assert_eq!(core_heard.reads, sim_heard.reads);
    // the kept-tick line, whichever reason the simulator gives for it
    let (symbol, tick) = ("EURUSD".to_string(), 0.00001);
    let lines: Vec<String> = [
        NoteSimulatorData::KeptTickUndated { symbol: symbol.clone(), tick },
        NoteSimulatorData::KeptTickNoRecordForDays { symbol: symbol.clone(), tick },
        NoteSimulatorData::KeptTickRecordWithoutTick { symbol: symbol.clone(), tick },
        NoteSimulatorData::KeptTickMixedDays { symbol, tick },
    ]
    .iter()
    .map(|note| DataWarning::of(note).words)
    .collect();
    let kept_lines =
        |r: &TradingRecord| r.data_warnings.iter().filter(|w| lines.contains(&w.words)).count();
    assert_eq!(kept_lines(&sim), 1, "{:?}", sim.data_warnings);
    let said = |r: &TradingRecord| {
        r.data_warnings.iter().find(|w| lines.contains(&w.words)).map(|w| w.words.clone())
    };
    assert_eq!((kept_lines(&core), said(&core)), (1, said(&sim)), "{:?}", core.data_warnings);
}

/// A portfolio of two pairs on two ticks (EURUSD's kept row `0.00001`, GBPUSD's `0.0001`) runs on the core, as the
/// owner ruled of 2026-12-21 (a usual multi-symbol portfolio with different ticks runs, each mount on its own
/// symbol's grid): each mount reads its own pair's tick every bar, as on the simulator, and its sell limit, named off
/// that grid, fills at its price put onto its own pair's grid in the trader's favour, a sell UP (the core's gate puts a
/// priced order on the grid of its symbol by `vike_risk::sent_terms`, whose limit is `vike_model::sent_on_grid`'s; the
/// simulator's reads the `[risk]` tick alone, so its fill is at the price named).
#[test]
fn a_portfolio_on_two_ticks_runs_on_the_core_each_mount_on_its_own_grid() {
    let tag = "kept-two";
    let pairs = [EURUSD, ("GBPUSD", "GBP_USD", 0.0001)];
    kept_rows_run(EventsEngine::Simulator, tag, "price", &pairs).expect("the sim runs");
    kept_rows_run(EventsEngine::Core, tag, "price", &pairs).expect("the core runs");
    for (symbol, _, tick) in pairs {
        let (sim, core) = (heard("sim", tag, symbol), heard("core", tag, symbol));
        let sim = sim.lock().unwrap_or_else(PoisonError::into_inner);
        let core = core.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(sim.reads.len(), 48, "{symbol}: a read a bar");
        let own = (Some(tick.to_bits()), MarketDayKind::FxWeek);
        assert!(sim.reads.iter().all(|read| *read == own), "{symbol}: {:?}", sim.reads);
        assert_eq!(core.reads, sim.reads, "{symbol}: its own tick on both engines");
        let [placed] = core.placed[..] else { panic!("{symbol}: one limit, {:?}", core.placed) };
        let fill = core.fills.first().unwrap_or_else(|| panic!("{symbol}: the limit filled"));
        // the probe's limit is a sell (`Mode::Price`), of size 1
        let (on_grid, _) = vike_model::sent_on_grid(-1, Some(placed), 1.0, Some(tick), None);
        let on_grid = on_grid.expect("a limit's price");
        assert_ne!(
            on_grid.to_bits(),
            placed.to_bits(),
            "{symbol}: the limit was named off its grid"
        );
        assert_eq!(fill.price.to_bits(), on_grid.to_bits(), "{symbol}: filled on its own grid");
    }
}

/// **Without `run.attach_dated_ticks` neither engine asks its store for a properties record** (the owner's ruling of
/// 2026-12-28): over a store holding a dated record of another tick ([`DATED_TICK`]), the strategy reads its CURRENT
/// kept row's tick every bar on the core as on the simulator, each run says so in the undated line, and the store is
/// asked no properties read; under the key both read the record's tick, as before, after asking for it.
#[test]
fn a_run_reads_the_kept_rows_tick_and_no_properties_record_unless_it_attaches_dated_ticks() {
    let (symbol, kept) = ("EURUSD", EURUSD.2);
    let undated = DataWarning::of(&NoteSimulatorData::KeptTickUndated {
        symbol: symbol.to_string(),
        tick: kept,
    })
    .words;
    for (attach, tick) in [(false, kept), (true, DATED_TICK)] {
        let tag = format!("dated-{attach}");
        let mut asks = Vec::new();
        for word in [EventsEngine::Simulator, EventsEngine::Core] {
            let (record, asked) =
                kept_rows_run_dated(word, &tag, "read", &[EURUSD], Some(DATED_TICK), attach);
            let record = record.unwrap_or_else(|e| panic!("{word:?}: the run runs: {e}"));
            let said = record.data_warnings.iter().any(|w| w.words == undated);
            assert_eq!(said, !attach, "{word:?} {attach}: {:?}", record.data_warnings);
            asks.push(asked);
        }
        if attach {
            assert!(
                asks.iter().all(|&n| n > 0),
                "under the key each engine reads the record: {asks:?}"
            );
        } else {
            assert_eq!(asks, [0, 0], "no properties read on either engine without the key");
        }
        let (sim, core) = (heard("sim", &tag, symbol), heard("core", &tag, symbol));
        let sim = sim.lock().unwrap_or_else(PoisonError::into_inner);
        let core = core.lock().unwrap_or_else(PoisonError::into_inner);
        assert_eq!(sim.reads.len(), 48, "{attach}: a read a bar");
        let read = (Some(tick.to_bits()), MarketDayKind::FxWeek);
        assert!(sim.reads.iter().all(|r| *r == read), "{attach}: {:?}", sim.reads);
        assert_eq!(core.reads, sim.reads, "{attach}: the core reads the simulator's tick");
    }
}

/// **`both` agrees on a priced order with and without `run.attach_dated_ticks`**: a sell limit the strategy puts on
/// the grid of the tick it reads ([`Mode::OnGrid`]: the kept row's without the key, the dated record's under it)
/// fills at one price on both engines, so the core's gate rounded it on that same tick, and `both`'s answer is the
/// core's record and the agreeing line.
#[test]
fn both_agrees_on_a_limit_on_its_read_ticks_grid_with_and_without_attach_dated_ticks() {
    let symbol = "EURUSD";
    for (attach, tick) in [(false, EURUSD.2), (true, DATED_TICK)] {
        let tag = format!("both-ongrid-{attach}");
        let run = |word, tag: &str| {
            kept_rows_run_dated(word, tag, "ongrid", &[EURUSD], Some(DATED_TICK), attach).0
        };
        let both = run(EventsEngine::Both, &tag).expect("both run");
        let core = run(EventsEngine::Core, &format!("{tag}-core")).expect("the core runs");
        {
            let (sim, core) = (heard("sim", &tag, symbol), heard("core", &tag, symbol));
            let sim = sim.lock().unwrap_or_else(PoisonError::into_inner);
            let core = core.lock().unwrap_or_else(PoisonError::into_inner);
            let [placed] = core.placed[..] else {
                panic!("{attach}: one limit, {:?}", core.placed)
            };
            let (on_grid, _) = vike_model::sent_on_grid(-1, Some(placed), 1.0, Some(tick), None);
            assert_eq!(on_grid.map(f64::to_bits), Some(placed.to_bits()), "{attach}: on its grid");
            assert_eq!(core.fills.len(), 1, "{attach}: the limit filled");
            assert_eq!(core.fills[0].price.to_bits(), placed.to_bits(), "{attach}: at its price");
            assert_eq!(fill_bits(&core.fills), fill_bits(&sim.fills), "{attach}: the fills");
            assert_eq!(row_bits(&core.trades), row_bits(&sim.trades), "{attach}: the closed rows");
        }
        assert_both_is_the_cores_record(&tag, &[symbol], &both, &core);
    }
}

#[test]
fn the_core_record_counts_and_times_as_the_simulator() {
    let (tag, symbols) = ("record", ["BTCUSDT"]);
    let sim = probe_run(EventsEngine::Simulator, &symbols, 20_000, tag, "cross", "")
        .expect("the sim runs");
    let core =
        probe_run(EventsEngine::Core, &symbols, 20_000, tag, "cross", "").expect("the core runs");
    assert_eq!(core.equity_timestamp, sim.equity_timestamp);
    assert_eq!(core.equity_curve.len(), sim.equity_curve.len());
    assert!(sim.n_trades > 0, "the run traded");
    assert_eq!(core.n_trades, sim.n_trades);
    assert_eq!(trade_bits(&core.trades), trade_bits(&sim.trades));
    // each trade's excursions are the one law's over the run's own bars (`hourly_store`'s first symbol's), to the
    // bit, the sign as is; the simulator's are not compared (it reads them its own way)
    let bars = lcg_bars(20_000, SEED);
    for t in &core.trades {
        let side = if t.is_long { 1 } else { -1 };
        let (mae, mfe) = vike_analytics::excursions::mae_mfe(t, &bars, Some(side));
        assert_eq!((t.mae.to_bits(), t.mfe.to_bits()), (mae.to_bits(), mfe.to_bits()), "{t:?}");
    }
    assert!(core.trades.iter().any(|t| t.mae > 0.0 && t.mfe > 0.0), "the excursions are read");
    assert_money_alike(&core, &sim);
    let closed = core.closed_trades.as_ref().expect("the closed-trade block is on by default");
    let rows =
        heard("core", tag, "BTCUSDT").lock().unwrap_or_else(PoisonError::into_inner).trades.len();
    assert_eq!(closed.trades.len(), rows, "the block holds every row the mount heard");
    let sim_closed = sim.closed_trades.as_ref().expect("the simulator's block");
    // `Debug` prints each f64 to the bit (a NaN ratio included), so the two blocks' figures are compared exactly
    assert_eq!(format!("{:?}", closed.account), format!("{:?}", sim_closed.account), "the account");
    assert!(closed.account.total_pnl != 0.0, "the account's figures are figures");
    assert!(!closed.buy_hold_curve.is_empty(), "the buy-and-hold line is drawn");
    assert_eq!(
        format!("{:?}", closed.buy_hold_curve),
        format!("{:?}", sim_closed.buy_hold_curve),
        "the buy-and-hold line"
    );
}

/// The two records' money, to the bit: the final equity, each point of the curve, the commissions, each slot's curve and PnL.
fn assert_money_alike(core: &TradingRecord, sim: &TradingRecord) {
    assert_eq!(core.final_equity.to_bits(), sim.final_equity.to_bits(), "the final equity");
    let bits = |curve: &[f64]| curve.iter().map(|e| e.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&core.equity_curve), bits(&sim.equity_curve), "the curve");
    assert_eq!(core.commissions_paid.to_bits(), sim.commissions_paid.to_bits(), "the commissions");
    let slots = |r: &TradingRecord| {
        r.per_symbol_curves.iter().map(|(s, c)| (s.clone(), bits(c))).collect::<Vec<_>>()
    };
    assert_eq!(slots(core), slots(sim), "each slot's curve");
    let pnl = |r: &TradingRecord| {
        r.per_symbol_pnl.iter().map(|(s, p)| (s.clone(), p.to_bits())).collect::<Vec<_>>()
    };
    assert_eq!(pnl(core), pnl(sim), "each slot's PnL");
}

/// Each mount's row is the simulator's (its PnL, its trades, its win rate, to the bit), nothing is unattributed on
/// either, and the rows with the publish's residual sum to the account: two sums of the same fills in their own
/// orders, so within the bound `tests/portfolio_mounts.rs` holds an account to.
/// Each row is bit-equal to the simulator's; the sum's 1-ulp gap is inside the running sums, never a row's.
#[test]
fn the_core_mount_rows_are_the_simulators_and_sum_to_the_account() {
    let (tag, symbols) = ("rows", ["BTCUSDT", "S1USDT", "S2USDT"]);
    let sim = probe_run(EventsEngine::Simulator, &symbols, 5_000, tag, "cross", "")
        .expect("the sim runs");
    let record =
        probe_run(EventsEngine::Core, &symbols, 5_000, tag, "cross", "").expect("the core runs");
    let mounts = record.mounts.as_ref().expect("a portfolio's record carries its mounts");
    let sim_mounts = sim.mounts.as_ref().expect("the simulator's mounts");
    assert_eq!(mounts.rows.len(), 3);
    assert!(mounts.rows.iter().all(|row| row.n_trades > 0), "{mounts:?}");
    for (row, sim_row) in mounts.rows.iter().zip(&sim_mounts.rows) {
        assert_eq!(row.pnl.to_bits(), sim_row.pnl.to_bits(), "{row:?}\n{sim_row:?}");
        assert_eq!((row.n_trades, row.win_rate), (sim_row.n_trades, sim_row.win_rate), "{row:?}");
    }
    assert!(mounts.unattributed_pnl.abs() < 1e-9, "every fill is a mount's: {mounts:?}");
    assert!(sim_mounts.unattributed_pnl.abs() < 1e-9, "{sim_mounts:?}");
    let pnl = mounts.rows.iter().map(|row| row.pnl).chain([mounts.unattributed_pnl]);
    let sum = vike_math::summation::compensated_sum(pnl);
    assert!((sum - (record.final_equity - 3.0 * CASH)).abs() < 1e-9, "{sum} {mounts:?}");
}

/// Buy one unit every fourth bar and sell it two bars later (`tests/portfolio_mounts.rs`' `ROUND_TRIPS`).
const ROUND_TRIPS: &str = r#"
let size = param("size", 1.0);
fn on_bar(strategy) {
    let i = index();
    if i % 4 == 0 { strategy.order(Long).label("in").size(size); }
    if i % 4 == 2 { strategy.order(Short).label("out").size(size); }
}"#;

/// A hook that fails at every bar: the script stops itself after its tenth failure in a row.
const THROWS: &str = r#"
fn on_bar(strategy) {
    throw "bad bar";
}"#;

/// `script` over `n` hourly bars of `symbols` on `word`, paying 0.1%: one symbol its `[strategy]`, several a
/// portfolio of one mount a symbol.
fn rhai_run(
    word: EventsEngine,
    symbols: &[&str],
    n: usize,
    script: &str,
) -> Result<TradingRecord, HarnessError> {
    let names: Vec<String> = symbols.iter().map(|s| format!("\"{s}\"")).collect();
    let params = "size = 1.0\ncommission = { percent = 0.1 }\n";
    let mounts: String = match symbols {
        [one] => format!("[strategy]\nfile = \"test/{one}.rhai\"\n[strategy.params]\n{params}"),
        several => several
            .iter()
            .map(|s| {
                format!(
                    "[[mounts]]\nsymbols = [\"{s}\"]\n[mounts.strategy]\nfile = \"test/{s}.rhai\"\n\
                     [mounts.strategy.params]\n{params}\n"
                )
            })
            .collect(),
    };
    let text = format!(
        "[data]\nvenue = \"user\"\nsymbols = [{names}]\nkind = \"bar\"\ninterval = \"1h\"\nfrom = \"{START}\"\n\
         to = \"{to}\"\n\n[account]\ninitial_capital = {capital:?}\nmargin_mode = \"Cross\"\n\n[run]\n\
         events = \"{word}\"\n\n{mounts}",
        names = names.join(", "),
        to = START + n as i64 * HOUR,
        capital = CASH * symbols.len() as f64,
        word = word.word(),
    );
    let mut profile =
        ProfileBacktest::from_toml_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    for strategy in profile.strategies_mut() {
        strategy.source = Some(StrategySource::of(script.to_string()));
    }
    run_backtest(&profile, hourly_store(symbols, n))
}

/// A `.rhai` run on the core books its money as on the simulator, a portfolio's and a `[strategy]`'s: the final
/// equity, the curve, the commissions and each slot's curve (a lot open at the end in it), to the bit.
#[test]
fn a_rhai_run_on_the_core_books_its_money_as_the_simulator() {
    // the last bar's index is 1 past a buy's: each slot ends holding a lot, its entry commission paid
    let n = 2_002;
    for symbols in [&["BTCUSDT", "S1USDT"][..], &["BTCUSDT"][..]] {
        let sim = rhai_run(EventsEngine::Simulator, symbols, n, ROUND_TRIPS).expect("the sim runs");
        let core = rhai_run(EventsEngine::Core, symbols, n, ROUND_TRIPS).expect("the core runs");
        assert!(
            sim.n_trades > 0 && sim.commissions_paid > 0.0,
            "{symbols:?}: the scripts trade and pay"
        );
        assert_eq!(core.n_trades, sim.n_trades, "{symbols:?}");
        if symbols.len() > 1 {
            assert_eq!(sim.per_symbol_curves.len(), symbols.len(), "a slot's curve each");
        }
        assert_money_alike(&core, &sim);
    }
}

/// A `.rhai` script's failed hooks reach the core's record as the simulator's: how many, what they said, and that the
/// script stopped itself.
#[test]
fn a_rhai_scripts_failures_reach_the_core_record_as_the_simulators() {
    let symbols = ["BTCUSDT", "S1USDT"];
    let sim = rhai_run(EventsEngine::Simulator, &symbols, 50, THROWS).expect("the sim runs");
    let core = rhai_run(EventsEngine::Core, &symbols, 50, THROWS).expect("the core runs");
    let (sim, core) = (&sim.strategy_failures, &core.strategy_failures);
    assert!(sim.count > 0 && sim.disabled, "{sim:?}");
    assert_eq!(
        (core.count, &core.messages, core.disabled),
        (sim.count, &sim.messages, sim.disabled)
    );
    assert!(core.first_at.is_some(), "{core:?}");
}

#[test]
fn more_denials_than_the_snapshot_keeps_are_counted_and_said() {
    let cap = "[risk]\norder_value_max = 100.0\n";
    let record = probe_run(EventsEngine::Core, &["BTCUSDT"], 200, "denials", "flood", cap)
        .expect("the core runs");
    let TradingRecordSource::Backtest(counts) = &record.source else {
        panic!("not a backtest's record")
    };
    assert_eq!(counts.dropped.len(), 32, "the newest the core keeps");
    assert_eq!(counts.dropped_at.len(), 32);
    assert_eq!(record.n_trades, 0, "every order was denied");
    let said =
        NoteBacktestEvents::CoreDenialsTruncated { kept: 32, total: FLOOD as u64 }.to_string();
    let lines = record.data_warnings.iter().filter(|w| w.words == said).count();
    assert_eq!(lines, 1, "{:?}", record.data_warnings);
}

// ---- both engines ----

/// `record` with the one line `both` adds, `note`, after its own: the record `both` answers when the core's run is
/// `record`.
fn with_line(record: &TradingRecord, note: &NoteBacktestEvents) -> String {
    let mut record = record.clone();
    record.data_warnings.push(DataWarning::of(note));
    format!("{record:?}")
}

/// The probe runs above on `both`, and one with a commission on every fill: each mount heard the same on the two
/// engines, every slot's P&L is before commission on both (a run of one slot's too), and the answer is the core's
/// record and one line more, saying the engines agree, what each booked and what was not compared.
#[test]
fn both_says_the_engines_agree_in_one_line() {
    assert_both_agrees("both-single", &["BTCUSDT"], 20_000, false, "cross");
    assert_both_agrees("both-folio", &FOLIO, 5_000, false, "cross");
    assert_both_agrees("both-fees", &FOLIO, 5_000, true, "cross");
}

/// Three slots adding to their open positions, with a commission: each ends holding several open lots, and `both`
/// finds every figure it compares equal to the bit, each slot's P&L included (the core values a slot's open position
/// once at its average price, as the simulator does).
#[test]
fn both_agrees_on_a_slot_holding_several_open_lots() {
    assert_both_agrees("both-pyramid", &FOLIO, 5_000, true, "pyramid");
}

/// A trailing exit placed in its entry's fill hook trails from the close of the bar that filled the entry, the last
/// price the core's book has seen, and first meets the bar after: on a falling bar the close of the bar before has
/// reached its activation and that bar's own close has not, so the two engines fire it on one bar (the simulator
/// trailed from the bar before's close and fired it a bar early:
/// `crates/vike-simulator/src/engine/sim_broker/intake.rs`'s `seed_trailing`).
#[test]
fn both_agrees_on_a_trailing_exit_placed_on_its_entrys_fill() {
    assert_both_agrees("both-trail", &["BTCUSDT"], 2_000, false, "trail");
}

/// **T5: a run stating no commission pays its kept row's venue table on the core as on the simulator** (the owner's
/// law of 2026-12-25): bybit's spot pair, handed its kept row as a door holds it, pays the table's spot row on every
/// fill of both engines, and `both` finds every figure it compares equal (the core's paper book of the slot charges
/// the slot's `fee_schedules` entry, `crates/vike-backtest/src/run/core_route/book.rs`'s `paper_book_of`).
#[test]
fn both_agrees_on_a_run_paying_its_kept_rows_table() {
    use vike_model::{Contract, Instrument};
    let (symbols, n) = (["BTCUSDT"], 5_000);
    let run = |word, tag: &str| {
        let text = probe_text(word, &symbols, n, tag, "cross", "")
            .replace("venue = \"user\"", "venue = \"bybit\"");
        let mut profile = probe_profile(&text);
        let row = Instrument::new(Venue::Bybit, "BTCUSDT", "BTC", "USDT", Contract::CryptoSpot);
        let series = [("bybit".to_string(), "BTCUSDT".to_string())];
        profile.kept = vike_backtest::run::KeptRows::of(&vike_catalog::spelled(vec![row]), &series);
        let store = HistoryStoreMemory::new();
        let origin = SeriesOrigin::venue(Venue::Bybit);
        let bars = lcg_bars(n, SEED);
        store.append_bars(origin, "BTCUSDT", HOURLY, &bars, None).expect("the double stores bars");
        run_backtest(&profile, Arc::new(store))
    };
    assert_both_runs_agree("both-table", &symbols, true, "cross", run);
}

/// `both`'s answer is the core's record and [`NoteBacktestEvents::EnginesAgree`], each mount hearing the same on the
/// two engines (charging [`with_commission`]'s commission when `fee`); a `pyramid` run ends with every slot holding at least
/// two open lots.
fn assert_both_agrees(tag: &str, symbols: &[&str], n: usize, commission: bool, mode: &str) {
    let run = |word, tag: &str| {
        let text = probe_text(word, symbols, n, tag, mode, "");
        let text = if commission { with_commission(&text) } else { text };
        run_backtest(&probe_profile(&text), hourly_store(symbols, n))
    };
    assert_both_runs_agree(tag, symbols, commission, mode, run);
}

/// [`assert_both_agrees`] over the runs `run` makes, `run(word, tag)` each engine's run of the probes tagged `tag`:
/// the run pays a commission when `commission`.
fn assert_both_runs_agree(
    tag: &str,
    symbols: &[&str],
    commission: bool,
    mode: &str,
    run: impl Fn(EventsEngine, &str) -> Result<TradingRecord, HarnessError>,
) {
    let both = run(EventsEngine::Both, tag).expect("both run");
    assert_heard_alike(tag, symbols);
    let core = run(EventsEngine::Core, &format!("{tag}-core")).expect("the core runs");
    assert_eq!(core.per_symbol_pnl.len(), symbols.len(), "{tag}: every slot's P&L");
    if commission {
        assert!(core.commissions_paid > 0.0, "{tag}: the run charges a commission");
    }
    let block = core.closed_trades.as_ref().expect("the block is on by default");
    if mode == "pyramid" {
        for s in symbols {
            let lots = block.open_trades.iter().filter(|lot| lot.symbol == *s).count();
            assert!(lots >= 2, "{tag}: {s} ends holding several open lots, {lots}");
        }
    }
    assert_both_is_the_cores_record(tag, symbols, &both, &core);
}

/// `both`'s answer `both` is the core's record `core` and one line more, [`NoteBacktestEvents::EnginesAgree`] over
/// the fills the core's mounts tagged `tag` heard, the core's closed rows and its curve's points.
fn assert_both_is_the_cores_record(
    tag: &str,
    symbols: &[&str],
    both: &TradingRecord,
    core: &TradingRecord,
) {
    let block = core.closed_trades.as_ref().expect("the block is on by default");
    let fills: usize = symbols
        .iter()
        .map(|s| heard("core", tag, s).lock().unwrap_or_else(PoisonError::into_inner).fills.len())
        .sum();
    let (closed, points) = (block.trades.len(), core.equity_curve.len());
    let counts = NoteBacktestEventsCounts::Counted {
        fills_simulator: fills,
        fills_core: fills,
        closed_simulator: closed,
        closed_core: closed,
        points_simulator: points,
        points_core: points,
        curve_points_differing: 0,
    };
    let agree = NoteBacktestEvents::EnginesAgree {
        counts,
        uncompared: NoteBacktestEventsUncompared::Kinds,
    };
    assert_eq!(
        format!("{both:?}"),
        with_line(core, &agree),
        "{tag}: the core's record, one line more"
    );
}

/// The simulator's probe buys one unit where the core's buys two: the first difference is that fill's size, with each
/// engine's value, where it is and what each booked, and the answer is the core's record (its two units) and that line.
#[test]
fn both_names_the_first_difference_with_both_values() {
    let run = |word, tag| {
        probe_run(word, &["BTCUSDT"], 200, tag, "lopsided", "").expect("the engines run")
    };
    let both = run(EventsEngine::Both, "both-lopsided");
    let sim = run(EventsEngine::Simulator, "both-lopsided-sim");
    let core = run(EventsEngine::Core, "both-lopsided-core");
    let block = core.closed_trades.as_ref().expect("the block is on by default");
    let [lot] = block.open_trades.as_slice() else { panic!("one lot open: {block:?}") };
    assert_eq!(lot.qty.to_bits(), 2.0_f64.to_bits(), "the core's buy is the record's");
    let differing = sim
        .equity_curve
        .iter()
        .zip(&core.equity_curve)
        .filter(|(a, b)| a.to_bits() != b.to_bits())
        .count();
    assert!(differing > 0, "the two units move the core's equity apart");
    let counts = NoteBacktestEventsCounts::Counted {
        fills_simulator: 1,
        fills_core: 1,
        closed_simulator: 0,
        closed_core: 0,
        points_simulator: sim.equity_curve.len(),
        points_core: core.equity_curve.len(),
        curve_points_differing: differing,
    };
    let note = NoteBacktestEvents::EnginesDiffer {
        what: EventsCompared::FillSize,
        at: 0,
        place: NoteBacktestEventsPlace::Entry {
            symbol: "BTCUSDT".to_string(),
            timestamp: lot.entry_timestamp,
        },
        simulator: NoteBacktestEventsValue::Number { value: 1.0 },
        core: NoteBacktestEventsValue::Number { value: 2.0 },
        counts,
        uncompared: NoteBacktestEventsUncompared::Kinds,
    };
    assert!(DataWarning::of(&note).note.is_some(), "the line carries its note: {note}");
    assert_eq!(format!("{both:?}"), with_line(&core, &note), "the core's record, one line more");
}

/// One post-only buy both engines refuse, each judging it where its bar step decided, the bar's CLOSE (T2, ruling (a)
/// of 2026-12-21: a bar step's order is born at `bar_step_close`; the simulator's fan-out at that close,
/// `StrategyEngine::run_bars`). So the two drops meet at one time: the same order's drop, its time and symbol agree,
/// and what differs is its refusal, each engine's own id
/// (`a_rejected_order_is_a_dropped_order_on_the_core_as_on_the_simulator`).
#[test]
fn both_names_a_refused_orders_refusal_each_engines_own_at_its_bars_close() {
    let run = |word, tag| probe_run(word, &["BTCUSDT"], 50, tag, "postonly", "").expect("it runs");
    let both = run(EventsEngine::Both, "both-postonly");
    let sim = run(EventsEngine::Simulator, "both-postonly-sim");
    let core = run(EventsEngine::Core, "both-postonly-core");
    let (sim_drops, core_drops) = (drop_numbers(&sim), drop_numbers(&core));
    let ([(at, _)], [(core_at, _)]) = (&sim_drops[..], &core_drops[..]) else {
        panic!("each engine drops the one order: {sim_drops:?}, {core_drops:?}")
    };
    assert_eq!(core_at, at, "both engines drop it at its bar's close");
    let (simulator, paper) = post_only_refusals();
    let note = NoteBacktestEvents::EnginesDiffer {
        what: EventsCompared::DropReason,
        at: 0,
        place: NoteBacktestEventsPlace::Entry {
            symbol: "BTCUSDT".to_string(),
            timestamp: *core_at,
        },
        simulator,
        core: paper,
        counts: no_trade_counts(core.equity_curve.len()),
        uncompared: NoteBacktestEventsUncompared::Kinds,
    };
    assert_eq!(format!("{both:?}"), with_line(&core, &note), "the core's record, one line more");
}

/// The the CI box pilot's shape (2026-12-22, a portfolio's 714 margin refusals, every core one then a bar later): both
/// engines refuse every order of the flood by ONE refusal, the order-value ceiling's, past the core's cap, each judging
/// it at the close its bar step decided at (the core's `bar_step_close`, the simulator's fan-out at that close). So the
/// drops meet at one time, refusal for refusal: the engines agree, and the drops the core cut are counted alone.
#[test]
fn a_bar_steps_refusal_judged_at_one_close_on_both_engines_is_no_difference() {
    let cap = "[risk]\norder_value_max = 1000.0\n";
    let run = |word, tag| probe_run(word, &["BTCUSDT"], 200, tag, "flood", cap).expect("it runs");
    let both = run(EventsEngine::Both, "both-one-close");
    let sim = run(EventsEngine::Simulator, "both-one-close-sim");
    let core = run(EventsEngine::Core, "both-one-close-core");
    let (sim_drops, kept) = (drop_numbers(&sim), drop_numbers(&core));
    assert_eq!((sim_drops.len(), kept.len()), (FLOOD, 32), "every drop, the core's newest");
    assert_eq!(sim_drops[FLOOD - 32..], kept[..], "the simulator's newest, as the core's");
    let agree = NoteBacktestEvents::EnginesAgree {
        counts: no_trade_counts(core.equity_curve.len()),
        uncompared: NoteBacktestEventsUncompared::KindsCut { until: kept[0].0 },
    };
    assert_eq!(format!("{both:?}"), with_line(&core, &agree), "the core's record, one line more");
}

/// The counts `both` says of a run with no fill and no trade, `points` equity points on each side, all equal.
fn no_trade_counts(points: usize) -> NoteBacktestEventsCounts {
    NoteBacktestEventsCounts::Counted {
        fills_simulator: 0,
        fills_core: 0,
        closed_simulator: 0,
        closed_core: 0,
        points_simulator: points,
        points_core: points,
        curve_points_differing: 0,
    }
}

/// `record`'s dropped orders' times, each beside its refusal's catalog number, in `both`'s order (time, then
/// refusal: every drop here is of one symbol).
fn drop_numbers(record: &TradingRecord) -> Vec<(i64, u64)> {
    let TradingRecordSource::Backtest(counts) = &record.source else {
        panic!("not a backtest's record: {:?}", record.source)
    };
    let mut drops: Vec<(i64, u64)> = counts
        .dropped_at
        .iter()
        .copied()
        .zip(counts.dropped.iter().map(|d| d.reason.id().0))
        .collect();
    drops.sort_unstable();
    drops
}

/// The simulator's refusal of a post-only buy that would cross, and the paper book's, as `both` names them.
fn post_only_refusals() -> (NoteBacktestEventsValue, NoteBacktestEventsValue) {
    let refusal = |number| NoteBacktestEventsValue::Refusal { number };
    (
        refusal(vike_model::RefusalBacktestOrderId::PostOnlyWouldCross.number().0),
        refusal(vike_paper::refusals::RefusalPaperOrderId::PostOnlyBuyCross.number().0),
    )
}

/// Past the core's denial cap, a book's rejection among the cut denials: the flood's orders denied by the order-value
/// ceiling on both engines (the core keeping its newest 32) but on the sixth bar one post-only buy, which each book
/// refuses, before the oldest denial the core kept. The two engines drop as many orders. Each judges the rejection at
/// the sixth bar's CLOSE (T2, ruling (a) of 2026-12-21: `bar_step_close`; the simulator's fan-out at that close), so
/// the core's rejection meets the simulator's own (never the flood's denial of the seventh bar, at that bar's close),
/// and `both` names the two by each engine's own id.
#[test]
fn past_the_denial_cap_both_counts_every_drop_and_pairs_each_with_its_own() {
    let cap = "[risk]\norder_value_max = 1000.0\n";
    let run =
        |word, tag| probe_run(word, &["BTCUSDT"], 200, tag, "floodrejected", cap).expect("it runs");
    let both = run(EventsEngine::Both, "both-capped");
    let sim = run(EventsEngine::Simulator, "both-capped-sim");
    let core = run(EventsEngine::Core, "both-capped-core");
    assert_eq!(drop_numbers(&sim).len(), FLOOD, "every order the simulator dropped");
    let kept = drop_numbers(&core);
    assert_eq!(kept.len(), 32 + 1, "the core's newest denials and its rejection");
    let truncated =
        NoteBacktestEvents::CoreDenialsTruncated { kept: 32, total: FLOOD as u64 - 1 }.to_string();
    assert!(core.data_warnings.iter().any(|w| w.words == truncated), "{:?}", core.data_warnings);
    let (simulator, paper) = post_only_refusals();
    let note = NoteBacktestEvents::EnginesDiffer {
        what: EventsCompared::DropReason,
        at: 0,
        // the rejection on the sixth bar, the oldest the core kept; its oldest kept denial is the cut
        place: NoteBacktestEventsPlace::Entry {
            symbol: "BTCUSDT".to_string(),
            timestamp: kept[0].0,
        },
        simulator,
        core: paper,
        counts: no_trade_counts(core.equity_curve.len()),
        uncompared: NoteBacktestEventsUncompared::KindsCut { until: kept[1].0 },
    };
    assert_eq!(format!("{both:?}"), with_line(&core, &note), "the core's record, one line more");
}

/// Both lists past the core's cap, each at its own bar: [`FLOOD`] orders the order-value ceiling denies (the core
/// keeps them from the tenth bar) and half as many again post-only buys each book refuses (kept from the thirtieth).
/// Every drop the core kept is compared: its denials from the tenth bar agree, and the first difference is its oldest
/// kept rejection, at the later cut, by each engine's own id.
#[test]
fn both_lists_past_the_cap_both_compares_every_drop_the_core_kept() {
    let cap = "[risk]\norder_value_max = 1000.0\n";
    let run =
        |word, tag| probe_run(word, &["BTCUSDT"], 200, tag, "floodboth", cap).expect("it runs");
    let both = run(EventsEngine::Both, "both-cut-apart");
    let sim = run(EventsEngine::Simulator, "both-cut-apart-sim");
    let core = run(EventsEngine::Core, "both-cut-apart-core");
    assert_eq!(drop_numbers(&sim).len(), FLOOD * 5 / 2, "every order the simulator dropped");
    let kept = drop_numbers(&core);
    assert_eq!(kept.len(), 32 * 2, "the core's newest denials and its newest rejections");
    let rejections = FLOOD as u64 * 3 / 2;
    for truncated in [
        NoteBacktestEvents::CoreDenialsTruncated { kept: 32, total: FLOOD as u64 },
        NoteBacktestEvents::CoreRejectionsTruncated { kept: 32, total: rejections },
    ] {
        let said = truncated.to_string();
        assert!(core.data_warnings.iter().any(|w| w.words == said), "{:?}", core.data_warnings);
    }
    let (simulator, paper) = post_only_refusals();
    let NoteBacktestEventsValue::Refusal { number } = &paper else { unreachable!() };
    let at = kept.iter().position(|&(_, id)| id == *number).expect("the core kept a rejection");
    let until = kept[at].0;
    assert!(until > kept[0].0, "the rejections are cut later than the denials: {kept:?}");
    let note = NoteBacktestEvents::EnginesDiffer {
        what: EventsCompared::DropReason,
        at,
        place: NoteBacktestEventsPlace::Entry { symbol: "BTCUSDT".to_string(), timestamp: until },
        simulator,
        core: paper,
        counts: no_trade_counts(core.equity_curve.len()),
        uncompared: NoteBacktestEventsUncompared::KindsCut { until },
    };
    assert_eq!(format!("{both:?}"), with_line(&core, &note), "the core's record, one line more");
}

/// Past the cap with rejections alone: [`FLOOD`] post-only buys each book refuses. The core keeps its newest 32 and
/// says it cut the rest, the two engines drop as many orders, and `both` compares each the core kept against the
/// simulator's own: the first it names is the oldest the core kept, by each engine's own refusal id.
#[test]
fn past_the_cap_with_rejections_alone_the_core_keeps_its_newest_and_both_pairs_each() {
    let run =
        |word, tag| probe_run(word, &["BTCUSDT"], 200, tag, "rejectflood", "").expect("it runs");
    let both = run(EventsEngine::Both, "both-rejected");
    let sim = run(EventsEngine::Simulator, "both-rejected-sim");
    let core = run(EventsEngine::Core, "both-rejected-core");
    assert_eq!(drop_numbers(&sim).len(), FLOOD, "every order the simulator dropped");
    let kept = drop_numbers(&core);
    assert_eq!(kept.len(), 32, "the core's newest rejections");
    let truncated =
        NoteBacktestEvents::CoreRejectionsTruncated { kept: 32, total: FLOOD as u64 }.to_string();
    assert!(core.data_warnings.iter().any(|w| w.words == truncated), "{:?}", core.data_warnings);
    let (simulator, paper) = post_only_refusals();
    let note = NoteBacktestEvents::EnginesDiffer {
        what: EventsCompared::DropReason,
        at: 0,
        // the oldest the core kept, which is the cut
        place: NoteBacktestEventsPlace::Entry {
            symbol: "BTCUSDT".to_string(),
            timestamp: kept[0].0,
        },
        simulator,
        core: paper,
        counts: no_trade_counts(core.equity_curve.len()),
        uncompared: NoteBacktestEventsUncompared::KindsCut { until: kept[0].0 },
    };
    assert_eq!(format!("{both:?}"), with_line(&core, &note), "the core's record, one line more");
}

/// A post-only buy that would take the ask the last bar offered is refused on both engines, and the core's record
/// lists it among its dropped orders as the simulator's does: its symbol and its time, by the refusal that judged it
/// (the paper book's on the core, the simulator's own on the simulator: the same cross, each engine's id). Its time is
/// where each engine judges the order, its bar's CLOSE (T2, ruling (a) of 2026-12-21: a bar step's order is born at
/// `bar_step_close`; the simulator's fan-out at that close, `StrategyEngine::run_bars`): one time on both.
#[test]
fn a_rejected_order_is_a_dropped_order_on_the_core_as_on_the_simulator() {
    let run =
        |word| probe_run(word, &["BTCUSDT"], 50, "rejected", "postonly", "").expect("it runs");
    let drops = |record: TradingRecord| match record.source {
        TradingRecordSource::Backtest(counts) => (counts.dropped, counts.dropped_at),
        other => panic!("not a backtest's record: {other:?}"),
    };
    let (sim, sim_at) = drops(run(EventsEngine::Simulator));
    let (core, core_at) = drops(run(EventsEngine::Core));
    let [sim] = &sim[..] else { panic!("the simulator drops the one order: {sim:?}") };
    let [core] = &core[..] else { panic!("the core drops the one order: {core:?}") };
    assert_eq!(core.symbol, sim.symbol);
    assert_eq!(core_at, sim_at, "dropped at its bar's close on both engines");
    let paper = vike_paper::refusals::RefusalPaperOrderId::PostOnlyBuyCross;
    assert_eq!(core.reason.id(), paper.number(), "{core:?}");
    let simulator = vike_model::RefusalBacktestOrderId::PostOnlyWouldCross;
    assert_eq!(sim.reason.id(), simulator.number(), "{sim:?}");
}

/// A hook that fails at the run's end: `on_stop`, which each engine tells every strategy once, after the last bar.
const STOP_THROWS: &str = r#"
fn on_bar(strategy) {
}
fn on_stop(strategy) {
    throw "bad stop";
}"#;

/// A run on the core ends as the simulator's does, every mount told `on_stop`: a failure there reaches the core's
/// record as the simulator's.
#[test]
fn an_on_stop_failure_reaches_the_core_record_as_the_simulators() {
    let symbols = ["BTCUSDT", "S1USDT"];
    let sim = rhai_run(EventsEngine::Simulator, &symbols, 50, STOP_THROWS).expect("the sim runs");
    let core = rhai_run(EventsEngine::Core, &symbols, 50, STOP_THROWS).expect("the core runs");
    let (sim, core) = (&sim.strategy_failures, &core.strategy_failures);
    assert!(sim.count > 0, "the simulator heard on_stop fail: {sim:?}");
    assert_eq!(
        (core.count, &core.messages, core.disabled),
        (sim.count, &sim.messages, sim.disabled)
    );
}

/// The three slots the both-engines runs below share.
const FOLIO: [&str; 3] = ["BTCUSDT", "S1USDT", "S2USDT"];

/// `text`'s probes charging 0.05% on every fill.
fn with_commission(text: &str) -> String {
    let size = "size = { order_units = 1.0 }";
    text.replace(size, &format!("{size}\ncommission = {{ percent = 0.05 }}"))
}

/// Three slots adding to their positions and closing them in part, with a commission: each ends holding several open
/// lots, and the core's record books its money as the simulator's to the bit, each slot's PnL included (the core
/// values a slot's open position as its equity does, once at its average price, never lot by lot: R6's probe,
/// `both_agrees_on_a_slot_holding_several_open_lots`, where the lot by lot sum missed by 96 ulps on BTCUSDT).
#[test]
fn a_slot_holding_several_open_lots_books_its_pnl_as_the_simulator() {
    let (tag, n) = ("pyramid", 5_000);
    let run = |word| {
        let text = with_commission(&probe_text(word, &FOLIO, n, tag, "pyramid", ""));
        run_backtest(&probe_profile(&text), hourly_store(&FOLIO, n))
    };
    let sim = run(EventsEngine::Simulator).expect("the sim runs");
    let core = run(EventsEngine::Core).expect("the core runs");
    assert!(core.commissions_paid > 0.0, "the run charges a commission");
    let block = core.closed_trades.as_ref().expect("the block is on by default");
    for s in FOLIO {
        let lots = block.open_trades.iter().filter(|lot| lot.symbol == s).count();
        assert!(lots >= 2, "{s} ends holding several open lots, {lots}");
    }
    assert_money_alike(&core, &sim);
}

/// The closed-trade block of a portfolio is the simulator's (its round trips and open lots counted, the account's
/// figures and the buy-and-hold line to the bit): three slots of a mount each, and two mounts on one slot, whose
/// fills the block books as the simulator books them.
#[test]
fn a_portfolios_closed_trade_block_is_the_simulators() {
    let folio = |word| probe_run(word, &FOLIO, 5_000, "block-folio", "cross", "").expect("it runs");
    let (core, sim) = (folio(EventsEngine::Core), folio(EventsEngine::Simulator));
    assert_blocks_alike("three slots", &core, &sim);
    let shared = |word| {
        let mounts = [
            probe_mount("BTCUSDT", "block-a", "pyramid"),
            probe_mount("BTCUSDT", "block-b", "pyramid"),
        ]
        .concat();
        let text = probe_text_of(word, &["BTCUSDT"], 2_000, &mounts, "");
        run_backtest(&probe_profile(&text), hourly_store(&["BTCUSDT"], 2_000)).expect("it runs")
    };
    let (core, sim) = (shared(EventsEngine::Core), shared(EventsEngine::Simulator));
    assert_blocks_alike("two mounts on one slot", &core, &sim);
}

fn assert_blocks_alike(what: &str, core: &TradingRecord, sim: &TradingRecord) {
    let block = |r: &TradingRecord| r.closed_trades.clone().expect("the block is on by default");
    let (core, sim) = (block(core), block(sim));
    assert!(!core.trades.is_empty(), "{what}: the block holds round trips");
    let counts = |b: &vike_trade_ledger::TradeClosedMetrics| (b.trades.len(), b.open_trades.len());
    assert_eq!(counts(&core), counts(&sim), "{what}: the round trips and the open lots");
    // `Debug` prints each f64 to the bit (a NaN ratio included), so the figures are compared exactly
    assert_eq!(format!("{:?}", core.account), format!("{:?}", sim.account), "{what}: the account");
    assert_eq!(
        format!("{:?}", core.buy_hold_curve),
        format!("{:?}", sim.buy_hold_curve),
        "{what}: the buy-and-hold line"
    );
}

/// The orders no bar is left to fill, on each engine, a bars-only book's and a `fill_at_close` mount's
/// ([`Mode::Stop`]): a market buy placed in `on_stop`, after the last bar, and a market buy of a half placed on the
/// last bar. A bars-only book fills neither buy on either engine (it holds each for a bar that never comes), and the
/// fills, money and trades are the simulator's to the bit. Under `fill_at_close` the core fills the last bar's buy
/// at that bar's close and the simulator does not (the simulator's gap, the core's fill being the right one: `both`
/// lists it as a difference). The core's record lists each order left unfilled DROPPED, at the stop's time, by its own
/// reason: the last bar's buy on a bars-only book as no bar left to fill it, the `on_stop` buy as placed after the
/// run's last moment. The buy limit resting since the first bar is listed by neither engine (an open order, not one
/// a bar was due to fill). The simulator lists neither yet: it follows the core once the numbers are in (DEFERRED's
/// row), and this test then holds the two lists equal again.
#[test]
fn an_order_no_bar_is_left_to_fill_is_listed_dropped_on_the_core() {
    let n = STOP_BARS;
    let cases =
        [("stop-order", ""), ("stop-order-close", "[exchange.in_bar]\nfill_at_close = true\n")];
    // the dropped orders: each one's symbol, time, refusal number and size
    let drops = |record: &TradingRecord| match &record.source {
        TradingRecordSource::Backtest(counts) => {
            let at = counts.dropped_at.iter();
            let rows = counts
                .dropped
                .iter()
                .zip(at)
                .map(|(d, &at)| (d.symbol.to_string(), at, d.reason.id().0, d.size.to_bits()));
            rows.collect::<Vec<_>>()
        }
        other => panic!("not a backtest's record: {other:?}"),
    };
    for (tag, tables) in cases {
        let run = |word| probe_run(word, &["BTCUSDT"], n, tag, "stop", tables).expect("it runs");
        let (sim, core) = (run(EventsEngine::Simulator), run(EventsEngine::Core));
        // each fill's time, mode, size and price
        let heard_of = |engine| {
            let heard = heard(engine, tag, "BTCUSDT");
            let heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
            let fill = |f: &Fill| (f.timestamp, f.mode, f.size.to_bits(), f.price.to_bits());
            let fills: Vec<_> = heard.fills.iter().map(fill).collect();
            (heard.placed.len(), fills)
        };
        let ((sim_placed, sim_fills), (core_placed, core_fills)) =
            (heard_of("sim"), heard_of("core"));
        let (sim_drops, core_drops) = (drops(&sim), drops(&core));
        println!(
            "{tag}: placed sim {sim_placed} core {core_placed}; the simulator's fills {sim_fills:?}, the \
             core's {core_fills:?}; dropped sim {sim_drops:?} core {core_drops:?}"
        );
        assert_eq!((sim_placed, core_placed), (1, 1), "{tag}: each engine's on_stop placed it");
        assert!(sim_fills.is_empty(), "{tag}: the simulator fills neither buy");
        assert!(sim_drops.is_empty(), "{tag}: the simulator lists no dropped order yet");
        // at the core's clock at the stop (the last bar's close), each order's whole size, by its own reason
        let stop = START + n as i64 * HOUR;
        let row = |reason: vike_model::RefusalBacktestOrderId, size: f64| {
            ("BTCUSDT".to_string(), stop, reason.number().0, size.to_bits())
        };
        let after = row(vike_model::RefusalBacktestOrderId::PlacedAfterLastMoment, 1.0);
        if tables.is_empty() {
            assert!(core_fills.is_empty(), "{tag}: a bars-only book fills neither buy");
            let listed = [row(vike_model::RefusalBacktestOrderId::NoBarLeftToFill, 0.5), after];
            assert_eq!(core_drops, listed, "{tag}: the core lists both buys, dropped");
            assert_eq!(core.n_trades, sim.n_trades, "{tag}: the trades");
            assert_money_alike(&core, &sim);
        } else {
            // the core meets the last bar's close with the last bar's buy; the simulator does not (the doc)
            let last_close = lcg_bars(n, SEED)[n - 1].close.to_bits();
            let closed = [(stop, vike_model::FillMode::Close, 0.5f64.to_bits(), last_close)];
            assert_eq!(core_fills, closed, "{tag}: the core fills it at the last close");
            assert_eq!(core_drops, [after], "{tag}: the core lists the on_stop buy alone, dropped");
        }
    }
}

/// [`hourly_store`]'s bars where every read of the dated properties record fails (the datahub went away).
struct PropertiesGone(Arc<dyn HistoryStore + Send + Sync>);

impl HistoryStore for PropertiesGone {
    fn load_bars(
        &self,
        origin: SeriesOrigin,
        symbol: &str,
        interval: BarInterval,
        range: vike_data::TimestampRange,
    ) -> Result<Vec<Bar>, vike_data::HistoryStoreError> {
        self.0.load_bars(origin, symbol, interval, range)
    }
    vike_data::hist_store_stubs!(
        refuse(|_| vike_data::HistoryStoreError::Io("the datahub went away".to_string())):
        scan_symbol_properties
    );
    vike_data::hist_store_stubs!(inert: writes, scan_quotes, scan_trades, scan_book_updates, scan_equity,
        scan_exec_fills, scan_exec_orders);
}

/// A run on the core under `run.attach_dated_ticks` whose read of the dated tick a strategy reads failed is refused,
/// as the simulator's: the core's gate would have rounded every priced order on a tick nobody could read
/// (`core_route/ticks.rs`'s `tick_of` asks each UTC day before the first bar; `refuse_after_failed_properties` refuses
/// the run).
#[test]
fn a_failed_dated_tick_read_refuses_the_run_on_the_core_as_on_the_simulator() {
    let n = 48;
    let refused = |word| {
        let mut profile =
            probe_profile(&probe_text(word, &["BTCUSDT"], n, "dated-gone", "read", ""));
        profile.run.attach_dated_ticks = true;
        match run_backtest(&profile, Arc::new(PropertiesGone(hourly_store(&["BTCUSDT"], n)))) {
            Err(HarnessError::Data(why)) => why,
            other => panic!("{word:?}: a Data refusal, got {other:?}"),
        }
    };
    let (sim, core) = (refused(EventsEngine::Simulator), refused(EventsEngine::Core));
    println!("Simulator: {sim}\nCore: {core}");
    assert!(sim.contains("went away"), "the store's fault: {sim}");
    assert_eq!(core, sim, "the core refuses in the simulator's words");
}
