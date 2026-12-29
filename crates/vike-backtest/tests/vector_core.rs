//! **The vector door held to the event route on the core** (the vector door's spec of 2026-12-27, its table of the
//! runs that must be equal): ONE profile text, two runs through `vike_backtest::run::run_backtest`, one under
//! `[run] engine = "vector"` and one under `[run] events = "core"`, of one stand-in strategy whose plan gives the
//! core its orders (`vike_tactics::signal::SignalRule`) and the kernel its signals. Where the two differ on what both
//! carry, the core is right: nothing here is tuned to the simulator, and no figure is compared within a tolerance (a
//! figure that differs is named, with its bar and both values).
//!
//! - `rows`: the table's rows 1 to 7 and 10 to 13 (the sizes, a reversal, a repeated entry, the four commissions, a
//!   slippage, a signal on the last bar, a size under one lot, the benchmark, the equity);
//! - `conversion`: rows 8 and 9 (a symbol booked through a conversion pair, and the runs the core refuses for a rate);
//! - `carried`: the keys the kernel carries and a run on the core refuses (the multiplier, the margin call, funding),
//!   which no row can hold: each is held to reach the kernel;
//! - here: the doors. A vector run is a single run, a sweep's point or a walk-forward's window; every door refuses it
//!   by the key the kernel does not carry, the tick and permutation doors by name, and a file with no vector export
//!   by name.
//!
//! The stand-in ([`Plan`]) answers one signal a bar from its `plan` param, a letter a bar (`L` long, `S` short, `C`
//! close, anything else nothing), from the start again where `repeat` is set. Its size is the run's `size`, read as a
//! built file reads it (`vike_model::TradeSize::resolve`); the door reads the same one through the file's header
//! ([`HEADER`], accepted as a door accepts a file's text).

use std::sync::Arc;

use vike_analytics::paramscan::RankMetric;
use vike_analytics::validation::WalkforwardMode;
use vike_analytics::{TradingRecord, TradingRecordSource};
use vike_backtest::HarnessError;
use vike_backtest::permutation::run_permutation_profile;
use vike_backtest::run::profile::{EventsDoor, EventsEngine, ProfileBacktest};
use vike_backtest::run::refusals::RefusalBacktestProfile;
use vike_backtest::run::run_backtest;
use vike_backtest::search::SearchEulerConfig;
use vike_backtest::search::euler::run_paramscan_euler_execution;
use vike_backtest::search::paramscan::{ParamscanExecution, run_paramscan};
use vike_backtest::walkforward::combinatorial::{
    CombinatorialSplits, run_walkforward_combinatorial,
};
use vike_backtest::walkforward::runner::{
    WalkforwardWindowSearch, run_walkforward, run_walkforward_optimized_with,
};
use vike_core::LiveBroker;
use vike_data::{HistoryStore, HistoryStoreMemory};
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_marketdata::{Bar, Symbol};
use vike_model::params::Params;
use vike_model::{Commission, SeriesOrigin, Strategy, TradeSize, Venue};
use vike_simulator::OrderBrokerSimulator;
use vike_tactics::signal::{Signal, SignalRule, SignalSource};
use vike_tactics::{RuleDefaults, RuleRun};

mod carried;
mod conversion;
mod rows;
use crate::events_core::kit::{HOUR, SEED, START, lcg_bars, trade_bits};

const HOURLY: BarInterval = BarInterval::Time { count: 1, unit: TimeUnit::Hour };
/// The account's capital.
const CASH: f64 = 100_000.0;
/// The stand-in's file: none on disk, a name the stand-ins answer for.
const FILE: &str = "trend/signal_plan.rs";
/// Its header, as a door reads a file's: the params it declares, `size` the one every run's size is read through.
const HEADER: &str = "//! A plan of signals, one a bar.\n//!\n//! ```toml\n//! [strategy]\n//! runs_on = \"paper\"\n//!\n\
     //! [params.size]\n//! type = \"size\"\n//! default = { percent_of_equity = 10 }\n//!\n//! [params.symbol]\n\
     //! type = \"text\"\n//! route = \"symbol\"\n//!\n//! [params.plan]\n//! type = \"text\"\n//!\n\
     //! [params.repeat]\n//! type = \"bool\"\n//!\n//! [params.file_commission]\n//! type = \"number\"\n//! ```\n";

/// The plan's signal at each bar (the module doc).
struct Plan {
    signals: Vec<Signal>,
    repeat: bool,
    at: usize,
}

impl Plan {
    fn of(params: &Params) -> Result<Self, String> {
        let plan =
            params.get("plan").and_then(|v| v.as_str()).ok_or("the plan stand-in reads a plan")?;
        let letter = |c| match c {
            'L' => Signal::Long,
            'S' => Signal::Short,
            'C' => Signal::Close,
            _ => Signal::Hold,
        };
        let repeat = params.get("repeat").and_then(|v| v.as_bool()).unwrap_or(false);
        Ok(Plan { signals: plan.chars().map(letter).collect(), repeat, at: 0 })
    }
}

impl SignalSource for Plan {
    fn signal(&mut self, _bar: &Bar) -> Signal {
        let at = if self.repeat { self.at % self.signals.len().max(1) } else { self.at };
        self.at += 1;
        self.signals.get(at).copied().unwrap_or(Signal::Hold)
    }
}

/// The plan as an event engine runs it: the signal rule at the run's size, its header stating `file_commission`
/// percent where the params name one (the commission a FILE states, which a run that states none charges).
fn events(params: &Params) -> Result<RuleRun<SignalRule<Plan>>, String> {
    let symbol =
        params.get("symbol").and_then(|v| v.as_str()).ok_or("the plan stand-in reads a symbol")?;
    let size = TradeSize::resolve(params.get("size"), None).map_err(|e| e.to_string())?.size;
    let stated = params.get("file_commission").and_then(|v| v.as_f64());
    let header = RuleDefaults {
        commission: stated.map_or(Commission::None, Commission::percent),
        ..RuleDefaults::PLAIN
    };
    let run = RuleRun::new(SignalRule(Plan::of(params)?), Symbol::new(symbol));
    Ok(run.defaults(header).trade_size(size))
}

fn sim_plan(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn Strategy<OrderBrokerSimulator> + Send>, String> {
    Ok(Box::new(events(params)?))
}

fn core_plan(
    _file: &str,
    params: &Params,
) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String> {
    Ok(Box::new(events(params)?))
}

/// The plan's vector export: the same source asked every bar of the run at once.
fn vector_plan(_file: &str, bars: &[Bar], params: &Params) -> Result<Vec<Signal>, String> {
    let mut plan = Plan::of(params)?;
    Ok(bars.iter().map(|bar| plan.signal(bar)).collect())
}

/// [`vector_plan`] one signal short: an export that does not answer one a bar.
fn short_plan(file: &str, bars: &[Bar], params: &Params) -> Result<Vec<Signal>, String> {
    vector_plan(file, &bars[1..], params)
}

/// Which engine a profile's `[run]` names.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Route {
    Vector,
    Core,
}

impl Route {
    fn run(self) -> &'static str {
        match self {
            Route::Vector => "engine = \"vector\"",
            Route::Core => "events = \"core\"",
        }
    }
}

/// One profile, written once for both routes: its series, and what it states beyond the plain run.
#[derive(Clone, Copy)]
struct Case<'a> {
    venue: &'a str,
    symbol: &'a str,
    interval: &'a str,
    /// One bar's length.
    step: i64,
    /// How many bars the window holds after its first: it ends at the open of bar `bars`.
    bars: usize,
    /// `[data]` lines beyond the series.
    data: &'a str,
    /// `[strategy.params]` lines beyond `symbol`: the plan, the size, the costs.
    params: &'a str,
    /// Tables after the strategy's.
    tables: &'a str,
}

/// Sixty hourly bars of one symbol on the user's venue, nothing stated.
const CASE: Case<'static> = Case {
    venue: "user",
    symbol: "TESTUSDT",
    interval: "1h",
    step: HOUR,
    bars: 60,
    data: "",
    params: "",
    tables: "",
};

impl Case<'_> {
    fn text(&self, route: Route) -> String {
        format!(
            "name = \"vector-core\"\n\n[data]\nvenue = \"{venue}\"\nsymbols = [\"{symbol}\"]\nkind = \"bar\"\n\
             interval = \"{interval}\"\nfrom = \"{START}\"\nto = \"{to}\"\n{data}\n[account]\n\
             initial_capital = {CASH:?}\nmargin_mode = \"Cross\"\n\n[run]\n{run}\n\n[strategy]\n\
             file = \"{FILE}\"\n[strategy.params]\nsymbol = \"{symbol}\"\n{params}\n{tables}\n",
            venue = self.venue,
            symbol = self.symbol,
            interval = self.interval,
            to = START + self.bars as i64 * self.step,
            data = self.data,
            run = route.run(),
            params = self.params,
            tables = self.tables,
        )
    }
}

/// `text` loaded, the plan built for every engine with `vector` as its vector export, and its header read as a door
/// reads a file's.
fn profile_with(
    text: &str,
    vector: vike_backtest::run::strategy_builder::StandInVector,
) -> ProfileBacktest {
    let mut profile = ProfileBacktest::from_toml_str(text)
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
        .with_stand_in(sim_plan)
        .with_stand_in_core(core_plan)
        .with_stand_in_vector(vector);
    for strategy in profile.strategies_mut() {
        strategy.accept_text(HEADER.to_string()).unwrap_or_else(|e| panic!("{e}"));
    }
    profile
}

fn profile(text: &str) -> ProfileBacktest {
    profile_with(text, vector_plan)
}

type Store = Arc<dyn HistoryStore + Send + Sync>;

/// A store of each `(venue, symbol, interval, bars)`, with no DataFusion tree.
fn store(series: &[(Venue, &str, BarInterval, &[Bar])]) -> Store {
    let store = HistoryStoreMemory::new();
    for &(venue, symbol, interval, bars) in series {
        store
            .append_bars(SeriesOrigin::venue(venue), symbol, interval, bars, None)
            .expect("the double stores bars");
    }
    Arc::new(store)
}

/// `case`'s own series: its bars from [`START`], the window's last included.
fn store_of(case: &Case) -> Store {
    let venue = Venue::from_word(case.venue).expect("a venue word");
    store(&[(venue, case.symbol, HOURLY, &lcg_bars(case.bars + 1, SEED))])
}

fn run(case: &Case, route: Route, held: &Store) -> Result<TradingRecord, HarnessError> {
    run_backtest(&profile(&case.text(route)), Arc::clone(held))
}

/// `case` on both routes over its own series, each profile first handed to `prepare`: the kernel's record, then the
/// core's.
fn both_with(case: &Case, prepare: fn(&mut ProfileBacktest)) -> (TradingRecord, TradingRecord) {
    let held = store_of(case);
    let ran = |route: Route| {
        let mut profile = profile(&case.text(route));
        prepare(&mut profile);
        run_backtest(&profile, Arc::clone(&held)).unwrap_or_else(|e| panic!("{route:?}: {e}"))
    };
    (ran(Route::Vector), ran(Route::Core))
}

fn both(case: &Case) -> (TradingRecord, TradingRecord) {
    both_with(case, |_| {})
}

fn refused<T>(run: Result<T, HarnessError>) -> HarnessError {
    run.err().expect("the run is refused")
}

/// Every round trip of the two records, bit for bit: its bars, its side, its quantity, its two prices, its PnL and
/// its commission.
fn assert_trades_alike(tag: &str, vector: &TradingRecord, core: &TradingRecord) {
    assert_eq!(
        trade_bits(&vector.trades),
        trade_bits(&core.trades),
        "{tag}: the kernel's trades, then the core's"
    );
    assert_eq!(vector.n_trades, core.n_trades, "{tag}: the count");
}

/// Row 13: the equity after every bar, stamped at its open, and the final equity, bit for bit (the tolerance of
/// `crates/vike-simulator/tests/parity/engine_kernel_parity.rs`, which is none). The first bar that differs is named
/// with both values.
fn assert_equity_alike(tag: &str, vector: &TradingRecord, core: &TradingRecord) {
    assert_eq!(
        vector.equity_timestamp, core.equity_timestamp,
        "{tag}: one point a bar, at its open"
    );
    let pairs = vector.equity_curve.iter().zip(&core.equity_curve);
    if let Some((bar, (kernel, core))) =
        pairs.enumerate().find(|(_, (kernel, core))| kernel.to_bits() != core.to_bits())
    {
        panic!(
            "{tag}: the equity differs first at bar {bar}: the kernel's {kernel:?}, the core's {core:?}"
        );
    }
    assert_eq!(vector.equity_curve.len(), core.equity_curve.len(), "{tag}: one point a bar");
    assert_eq!(
        vector.final_equity.to_bits(),
        core.final_equity.to_bits(),
        "{tag}: the final equity: the kernel's {:?}, the core's {:?}",
        vector.final_equity,
        core.final_equity
    );
}

/// A record's dropped orders: each one's symbol, the instant it was judged at, its refusal's number and its size.
fn drops(record: &TradingRecord) -> Vec<(String, i64, u64, u64)> {
    let TradingRecordSource::Backtest(counts) = &record.source else {
        panic!("not a backtest's record: {:?}", record.source)
    };
    let rows = counts.dropped.iter().zip(&counts.dropped_at);
    rows.map(|(d, &at)| (d.symbol.to_string(), at, d.reason.id().0, d.size.to_bits())).collect()
}

/// The rows' plan at one unit over [`CASE`], on the kernel, and `tables` after it.
fn doors_profile(tables: &str) -> ProfileBacktest {
    let params = rows::params("order_units = 1.0", "");
    profile(&Case { params: &params, tables, ..CASE }.text(Route::Vector))
}

const GRID: &str = "[paramscan]\nsize.order_units = [1.0, 2.0]\n";
const WALK: &str = "[walkforward]\nn_splits = 4\n";

/// **Every door reads `run.engine` first**: a key the kernel does not carry refuses a vector run by its name at the
/// bar door, the sweep's funnel, Euler's entry, the fixed, the searched and the combinatorial walks, each of which
/// carries its own line (one assertion a line, so each goes red for its own).
#[test]
fn a_key_the_kernel_does_not_carry_is_refused_at_every_door() {
    let key = || {
        let key = "risk.order_value_max".to_string();
        HarnessError::from(RefusalBacktestProfile::RunEngineVectorKey { key })
    };
    let risk = "[risk]\norder_value_max = 1000000.0\n";
    let objective = RankMetric::default().objective();
    let held = || store_of(&CASE);

    assert_eq!(refused(run_backtest(&doors_profile(risk), held())), key(), "the bar door");
    let sweep = doors_profile(&format!("{risk}{GRID}"));
    assert_eq!(refused(run_paramscan(&sweep, held(), RankMetric::default())), key(), "the sweep");
    let euler = run_paramscan_euler_execution(
        &sweep,
        held(),
        &objective,
        "sharpe",
        &SearchEulerConfig::with_depth(0),
        ParamscanExecution::Sequential,
    );
    assert_eq!(refused(euler), key(), "Euler's entry");
    let walk = doors_profile(&format!("{risk}{WALK}"));
    assert_eq!(refused(run_walkforward(&walk, held())), key(), "the fixed walk");
    let searched = run_walkforward_optimized_with(
        &doors_profile(&format!("{risk}{WALK}{GRID}")),
        held(),
        WalkforwardWindowSearch::Sweep,
        WalkforwardMode::Anchored,
        &objective,
    );
    assert_eq!(refused(searched), key(), "the searched walk");
    let combinatorial = run_walkforward_combinatorial(
        &doors_profile(risk),
        held(),
        CombinatorialSplits { groups: 4, test_groups: 1, embargo_bars: 0 },
        WalkforwardWindowSearch::None,
        &objective,
        None,
    );
    assert_eq!(refused(combinatorial), key(), "the combinatorial walk");
}

/// The kernel has no run over ticks and none for a permutation test: each door refuses a vector profile by its name.
#[test]
fn a_vector_profile_is_refused_by_name_at_the_tick_and_permutation_doors() {
    let door = |door| HarnessError::from(RefusalBacktestProfile::RunEngineVectorDoor { door });
    let params = rows::params("order_units = 1.0", "");
    let ticks = Case { params: &params, ..CASE }
        .text(Route::Vector)
        .replace("kind = \"bar\"", "kind = \"tick\"");
    assert_eq!(refused(run_backtest(&profile(&ticks), store_of(&CASE))), door(EventsDoor::Ticks));
    let permutation = doors_profile("[permutation]\npermutations = 3\n");
    assert_eq!(
        refused(run_permutation_profile(&permutation, store_of(&CASE), None)),
        door(EventsDoor::Permutation)
    );
}

/// A word the key does not have never runs the events unasked: `core` is `run.events`' word.
#[test]
fn an_unknown_engine_word_is_refused_by_name_at_a_door() {
    let params = rows::params("order_units = 1.0", "");
    let text = Case { params: &params, ..CASE }
        .text(Route::Vector)
        .replace("engine = \"vector\"", "engine = \"core\"");
    assert_eq!(
        refused(run_backtest(&profile(&text), store_of(&CASE))),
        HarnessError::from(RefusalBacktestProfile::RunEngineUnknown { other: "core".into() })
    );
}

/// A file with no vector export is refused by name, never run on the events unasked: a `.rs` file built for the
/// event engines alone, at the bar door and inside a walk's window, and a `.rhai` file.
#[test]
fn a_file_with_no_vector_export_is_refused_by_name() {
    let no_vector = |file: &str| {
        let file = file.to_string();
        HarnessError::from(RefusalBacktestProfile::RunEngineStrategyNoVector { file })
    };
    let params = rows::params("order_units = 1.0", "");
    let events_only = |tables: &str| {
        let text = Case { params: &params, tables, ..CASE }.text(Route::Vector);
        ProfileBacktest::from_toml_str(&text)
            .unwrap_or_else(|e| panic!("{e}\n{text}"))
            .with_stand_in(sim_plan)
            .with_stand_in_core(core_plan)
    };
    assert_eq!(refused(run_backtest(&events_only(""), store_of(&CASE))), no_vector(FILE));
    assert_eq!(refused(run_walkforward(&events_only(WALK), store_of(&CASE))), no_vector(FILE));

    let rhai = Case { params: "", ..CASE }
        .text(Route::Vector)
        .replace(FILE, "trend/signal_plan.rhai")
        .replace("symbol = \"TESTUSDT\"\n", "");
    let rhai = ProfileBacktest::from_toml_str(&rhai).unwrap_or_else(|e| panic!("{e}\n{rhai}"));
    assert_eq!(refused(run_backtest(&rhai, store_of(&CASE))), no_vector("trend/signal_plan.rhai"));
}

/// An export answers one signal a bar: another number is refused by name with both counts, never padded or cut.
#[test]
fn an_export_that_does_not_answer_one_signal_a_bar_is_refused() {
    let params = rows::params("order_units = 1.0", "");
    let short = profile_with(&Case { params: &params, ..CASE }.text(Route::Vector), short_plan);
    let (given, bars) = (CASE.bars, CASE.bars + 1);
    assert_eq!(
        refused(run_backtest(&short, store_of(&CASE))),
        HarnessError::from(RefusalBacktestProfile::RunEngineVectorSignals {
            file: FILE.into(),
            given,
            bars
        })
    );
}

/// **A sweep's point runs on the kernel**: each point of a grid over the size is the single vector run at that size,
/// its trades counted and its final equity bit for bit, and the two points are two runs. A point runs on the BARE
/// kernel: no closed-trade block, said once, where the single run at its size carries the block.
#[test]
fn a_sweep_runs_each_point_on_the_kernel() {
    let held = store_of(&CASE);
    let report = run_paramscan(&doors_profile(GRID), Arc::clone(&held), RankMetric::default())
        .expect("the sweep runs");
    let said = vike_backtest::run::data_notes::NoteBacktestData::VectorNoClosedTrades.to_string();
    let mut finals = Vec::new();
    for row in &report.rows {
        let units = row.overrides[0].1.as_f64().expect("the axis is a number");
        let params = rows::params(&format!("order_units = {units:?}"), "");
        let single = run(&Case { params: &params, ..CASE }, Route::Vector, &held)
            .expect("the point runs alone");
        let point = row.report.as_ref().unwrap_or_else(|| panic!("the point ran: {:?}", row.error));
        assert!(single.n_trades > 0, "the plan traded at {units} units");
        assert_eq!(
            (point.n_trades, point.final_equity.to_bits()),
            (single.n_trades, single.final_equity.to_bits()),
            "the point at {units} units"
        );
        assert!(single.closed_trades.is_some(), "the single run at {units} units has its block");
        assert!(point.closed_trades.is_none(), "the point at {units} units has none");
        let lines = point.data_warnings.iter().filter(|w| w.words == said).count();
        assert_eq!(lines, 1, "the point at {units} units says so once");
        finals.push(point.final_equity.to_bits());
    }
    assert_eq!(finals.len(), 2, "the grid's two points");
    assert_ne!(finals[0], finals[1], "each point ran at its own size");
}

/// **A walk-forward's window runs on the kernel**: each out-of-sample step is the single vector run over that step's
/// own bars, its trades counted and its final equity bit for bit, and its closed-trade block's rows.
#[test]
fn a_walk_runs_each_window_on_the_kernel() {
    let params = "plan = \"L...C...S...C...\"\nrepeat = true\nsize = { order_units = 1.0 }\n";
    let case = Case { bars: 400, params, ..CASE };
    let held = store_of(&case);
    let walk = profile(&Case { tables: WALK, ..case }.text(Route::Vector));
    let walk = run_walkforward(&walk, Arc::clone(&held)).expect("the walk runs");
    assert!(!walk.steps.is_empty(), "the walk cut its windows");
    for step in &walk.steps {
        let times = step.window_times.expect("a window of bars");
        let window = case
            .text(Route::Vector)
            .replace(&format!("from = \"{START}\""), &format!("from = \"{}\"", times.test_start))
            .replace(
                &format!("to = \"{}\"", START + case.bars as i64 * HOUR),
                &format!("to = \"{}\"", times.test_end),
            );
        let single = run_backtest(&profile(&window), Arc::clone(&held)).expect("the window runs");
        assert!(single.n_trades > 0, "the plan traded in the window {:?}", step.test_range);
        assert_eq!(
            (step.results.n_trades, step.results.final_equity.to_bits()),
            (single.n_trades, single.final_equity.to_bits()),
            "the window {:?}",
            step.test_range
        );
        let rows = |block: Option<&vike_trade_ledger::TradeClosedMetrics>| {
            block.map(|b| b.all.trades).expect("the block")
        };
        assert_eq!(
            rows(step.results.closed_trades.as_ref()),
            rows(single.closed_trades.as_ref()),
            "the window {:?}'s block",
            step.test_range
        );
    }
}
