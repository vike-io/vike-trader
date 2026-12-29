//! Store-backed `run_backtest` tests over a concrete `HistoryStoreDataFusion` fixture.

use super::*;
use vike_marketdata::interval::BarInterval;
use vike_marketdata::interval::TimeUnit;
use vike_model::SeriesOrigin;
use vike_model::Venue;

// The concrete store the tests build; the non-test code drives `run_backtest` through the
// `Arc<dyn HistoryStore>` seam, so this import belongs to the tests alone.
use vike_marketdata::test_support::{flat_bar_zero_volume, quote};
use vike_model::SymbolProperties;
use vike_store::HistoryStoreDataFusion;

const VENUE: SeriesOrigin = SeriesOrigin::venue(Venue::Binance);
const SYMBOL: &str = "BTCUSDT";

/// `strategy.params.symbol` is set explicitly; `bar_mode_no_symbol_param_runs_without_panic` runs
/// `BuyHold` on its `bar.symbol` fallback instead.
fn bar_profile(kind: &str, extra_engine: &str) -> String {
    format!(
        r#"
[data]
venue = "{VENUE}"
symbols = ["{SYMBOL}"]
kind = "{kind}"
interval = "1d"
from = "0"
to = "100000"

[account]
initial_capital = 1000.0

[exchange]
{extra_engine}

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
symbol = "{SYMBOL}"
"#
    )
}

/// The kept row of [`SYMBOL`] on [`VENUE`] stating `grid`, as the datahub keeps it: what a snapping run rounds its
/// fills on (`KeptRows::grids`, decision 0337).
fn kept_of(grid: SymbolProperties) -> crate::run::KeptRows {
    let spot = vike_model::Contract::CryptoSpot;
    let row = vike_model::Instrument::new(Venue::Binance, SYMBOL, "BTC", "USDT", spot)
        .with_properties(grid);
    let series = [(VENUE.word().to_string(), SYMBOL.to_string())];
    crate::run::KeptRows::of(&vike_catalog::spelled(vec![row]), &series)
}

/// [`VENUE`]'s kept list as the datahub serves it with NO row of [`SYMBOL`] (ETHUSDT's alone): the live mount's
/// refusal, and its words.
fn kept_without_symbol() -> (crate::run::KeptRows, String) {
    let spot = vike_model::Contract::CryptoSpot;
    let other = vike_model::Instrument::new(Venue::Binance, "ETHUSDT", "ETH", "USDT", spot);
    let all = vike_catalog::spelled(vec![other]);
    let live = vike_catalog::kept_row_of_store_name(&all, VENUE.word(), SYMBOL).unwrap_err();
    let series = [(VENUE.word().to_string(), SYMBOL.to_string())];
    (crate::run::KeptRows::of(&all, &series), live)
}

/// A grid every order of these tests lies on.
fn fine_grid() -> SymbolProperties {
    SymbolProperties { tick_size: 0.01, step_size: 0.001, ..Default::default() }
}

#[test]
fn bar_mode_runs() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let bars = vec![
        flat_bar_zero_volume(0, 100.0),
        flat_bar_zero_volume(1000, 101.0),
        flat_bar_zero_volume(2000, 102.0),
    ];
    store
        .append_bars(
            VENUE,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &bars,
            None,
        )
        .unwrap();

    let profile = ProfileBacktest::from_toml_str(&bar_profile("bar", ""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    let result = run_backtest(&profile, store).unwrap();

    // BuyHold opens a 1.0-unit position on the first bar and holds — no CLOSED trade, but
    // final_equity tracks the mark against the last bar's close (100.0 cash spent -> equity
    // re-marked at 102.0), so equity has moved off the starting cash.
    assert_ne!(result.final_equity, 1000.0, "buy_hold should open a position and move equity");
}

/// `buy_hold` with no `strategy.params.symbol` routes on `bar.symbol`, the bare symbol whether or not
/// the run snaps (and so states its venue, `default_venue`): the owner's Q1 of 2026-12-02. A snapping
/// run stamped `"BTCUSDT.BINANCE"` before it, and the buy that named it traded nothing.
#[test]
fn bar_mode_no_symbol_param_runs_without_panic() {
    for engine in ["", "snap_to_properties = true"] {
        bar_mode_no_symbol_param_run(engine);
    }
}

fn bar_mode_no_symbol_param_run(engine: &str) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let bars = vec![
        flat_bar_zero_volume(0, 100.0),
        flat_bar_zero_volume(1000, 101.0),
        flat_bar_zero_volume(2000, 102.0),
    ];
    store
        .append_bars(
            VENUE,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &bars,
            None,
        )
        .unwrap();

    let toml = format!(
        r#"
[data]
venue = "{VENUE}"
symbols = ["{SYMBOL}"]
kind = "bar"
interval = "1d"
from = "0"
to = "100000"
[account]
initial_capital = 1000.0
[exchange]
{engine}
[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
"#
    );
    let mut profile =
        ProfileBacktest::from_toml_str(&toml).unwrap().with_stand_in(vike_strategy_lab::stand_in);
    profile.kept = kept_of(fine_grid());
    let result = run_backtest(&profile, store).unwrap();
    assert_ne!(
        result.final_equity, 1000.0,
        "buy_hold opened a position (no symbol param): {engine}"
    );
}

#[test]
fn tick_mode_runs() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let quotes = vec![quote(0, 10.0, 11.0), quote(1000, 12.0, 13.0)];
    store.append_quotes(VENUE, SYMBOL, &quotes, None).unwrap();

    let profile = ProfileBacktest::from_toml_str(&bar_profile("tick", ""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    let result = run_backtest(&profile, store).unwrap();

    assert_ne!(result.final_equity, 1000.0, "buy_hold should open a position and move equity");
}

/// **A snapping run reads its grid from its symbol's KEPT row, never from the `kind=properties` tape** (decision
/// 0337, the owner's ruling of 2026-12-20), on both lanes (bar mode sets `params.properties` itself, the tick lane
/// in its loader): a kept row whose `min_qty` is over the opening buy gates it though the tape states no minimum, and
/// a tape whose `min_qty` would gate it changes nothing beside a kept row that states none.
#[test]
fn a_snap_run_reads_its_grid_from_the_kept_list_not_the_tape() {
    let gating = SymbolProperties { min_qty: 1e9, ..fine_grid() };
    for kind in ["bar", "tick"] {
        let gated = snap_run(kind, "snap_to_properties = true", &[], Some(gating));
        assert_eq!(gated.final_equity, 1000.0, "{kind}: the kept row's min_qty gates the open");
        let filled = snap_run(kind, "snap_to_properties = true", &[(0, gating)], Some(fine_grid()));
        assert_ne!(filled.final_equity, 1000.0, "{kind}: the tape is not read");
        let unlisted = snap_run(kind, "snap_to_properties = true", &[(0, gating)], None);
        assert_ne!(unlisted.final_equity, 1000.0, "{kind}: no list: still no tape read");
        let off = snap_run(kind, "snap_to_properties = false", &[], Some(gating));
        assert_ne!(off.final_equity, 1000.0, "{kind}: a run that does not snap fills raw");
    }
}

/// Bars and quotes for any range, where ONE `properties_as_of` of the store's life fails and every
/// other truly finds no record. One failed lookup among many is the hard case: the run goes on, every
/// other order looks normal, and only this store knows one tick was never read.
struct OnePropertiesReadFails {
    reads: std::sync::atomic::AtomicUsize,
    failing: usize,
}

impl OnePropertiesReadFails {
    /// The first read of the store's life fails.
    fn new() -> Arc<Self> {
        Arc::new(Self { reads: std::sync::atomic::AtomicUsize::new(0), failing: 0 })
    }
}

impl HistoryStore for OnePropertiesReadFails {
    fn load_bars(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: BarInterval,
        _: vike_data::TimestampRange,
    ) -> Result<Vec<Bar>, vike_data::HistoryStoreError> {
        Ok((0..20).map(|i| flat_bar_zero_volume(i * 1000, 100.0 + i as f64)).collect())
    }
    fn scan_quotes(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: vike_data::TimestampRange,
    ) -> Result<Vec<vike_marketdata::TickQuote>, vike_data::HistoryStoreError> {
        Ok((0..20)
            .map(|i| vike_marketdata::TickQuote {
                symbol: SYMBOL.into(),
                ..quote(i * 1000, 10.0, 11.0)
            })
            .collect())
    }
    fn scan_symbol_properties(
        &self,
        _: SeriesOrigin,
        _: &str,
        _: vike_data::TimestampRange,
    ) -> Result<Vec<(i64, SymbolProperties)>, vike_data::HistoryStoreError> {
        if self.reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == self.failing {
            return Err(vike_data::HistoryStoreError::Io("the datahub went away".to_string()));
        }
        Ok(Vec::new())
    }
    vike_data::hist_store_stubs!(inert: writes, scan_trades, scan_book_updates, scan_equity,
        scan_exec_fills, scan_exec_orders);
}

/// **A snapping run of a venue's symbol its kept list holds no row of is refused, in the words a live mount with
/// none meets** (`vike_catalog::kept_row_of_store_name`'s, decision 0337), on every route: both lanes, a run over held
/// bars, a walk and its optimizing twin. No grid is read off the tape in its place: this store, whose every
/// properties read fails, is asked for none.
#[test]
fn a_snap_run_with_no_kept_row_is_refused_in_the_live_words() {
    let (without, live) = kept_without_symbol();
    let refused = |route: &str, outcome: Result<(), HarnessError>| match outcome {
        Err(HarnessError::Data(why)) => {
            assert!(why.contains(&live) && why.contains("Nothing ran"), "{route}: {why}");
        }
        Err(other) => panic!("{route}: a Data refusal, got {other}"),
        Ok(()) => panic!("{route}: a run with no grid ran"),
    };
    let tape = OnePropertiesReadFails::new();
    let store: Arc<dyn HistoryStore + Send + Sync> = tape.clone();
    let snapping = |tail: &str, kind: &str| {
        let toml = format!("{}{tail}", bar_profile(kind, "snap_to_properties = true"));
        let mut profile = ProfileBacktest::from_toml_str(&toml)
            .unwrap()
            .with_stand_in(vike_strategy_lab::stand_in);
        profile.kept = without.clone();
        profile
    };
    for kind in ["bar", "tick"] {
        refused(kind, run_backtest(&snapping("", kind), Arc::clone(&store)).map(drop));
    }
    let held = snapping("", "bar");
    let (bars, funding, _) = load_profile_bars(&held, &store, None, &mut Vec::new()).unwrap();
    let over_bars =
        run_backtest_over_bars(&held, &store, bars, &funding, &[], &Arc::default(), true);
    refused("held bars", over_bars.map(drop));
    let walk = snapping("\n[walkforward]\nn_splits = 2\n", "bar");
    refused(
        "walk",
        crate::walkforward::runner::run_walkforward(&walk, Arc::clone(&store)).map(drop),
    );
    let optimized = snapping("\n[walkforward]\nn_splits = 2\nsearch = \"none\"\n", "bar");
    let outcome = crate::walkforward::runner::run_walkforward_optimized(&optimized, store);
    refused("optimizing walk", outcome.map(drop));
    assert_eq!(tape.reads.load(std::sync::atomic::Ordering::Relaxed), 0, "no route read the tape");
}

/// **A snapping run with no list to hold its symbol's row runs, as before decision 0337, with the "no grid" note
/// once**: a profile no door handed the lists (a venue the store served no kept list of), both lanes. Only a venue
/// whose served list lacks the row is refused (above).
#[test]
fn a_snap_run_with_no_kept_list_runs_with_the_no_grid_note_once() {
    for kind in ["bar", "tick"] {
        let result = snap_run(kind, "snap_to_properties = true", &[], None);
        assert_ne!(result.final_equity, 1000.0, "{kind}: no list: the open fills unchecked");
        let found = findings(&result);
        assert_eq!(found.len(), 1, "{kind}: once: {:?}", result.data_warnings);
        assert!(found[0].starts_with(SYMBOL), "{kind}: names the symbol: {}", found[0]);
        assert!(found[0].contains("no kept instrument row"), "{kind}: {}", found[0]);
    }
}

/// One symbol's prices on both lanes under `kind`'s own profile, `tape` as its `kind=properties` rows and `kept` the
/// grid its kept row states (`None`: no list was served, the profile no door handed the lists).
fn snap_run(
    kind: &str,
    snap: &str,
    tape: &[(i64, SymbolProperties)],
    kept: Option<SymbolProperties>,
) -> TradingRecord {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let bars = vec![
        flat_bar_zero_volume(0, 100.0),
        flat_bar_zero_volume(1000, 101.0),
        flat_bar_zero_volume(2000, 102.0),
    ];
    store
        .append_bars(
            VENUE,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &bars,
            None,
        )
        .unwrap();
    store
        .append_quotes(VENUE, SYMBOL, &[quote(0, 10.0, 11.0), quote(1000, 12.0, 13.0)], None)
        .unwrap();
    if !tape.is_empty() {
        store.append_symbol_properties(VENUE, SYMBOL, tape, None).unwrap();
    }
    let mut profile = ProfileBacktest::from_toml_str(&bar_profile(kind, snap))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    profile.kept = kept.map(kept_of).unwrap_or_default();
    run_backtest(&profile, store).unwrap()
}

/// A run's findings, every line of its data warnings (a BTCUSDT run's USDT is a dollar and says nothing: decision
/// 0243, amended 2026-12-27).
fn findings(result: &vike_analytics::TradingRecord) -> Vec<&String> {
    result.data_warnings.iter().map(|l| &l.words).collect()
}

/// **`exchange.snap_to_properties` over a kept row that states no grid says so in the result.** "No record" is a
/// legal answer to a fill's lookup, so the fills skip the rounding and the minimums and the report would read as a
/// clean run. It still runs: the finding is on the record.
#[test]
fn a_snap_run_says_when_its_kept_row_states_no_grid() {
    let none = Some(SymbolProperties::default());
    for kind in ["bar", "tick"] {
        let result = snap_run(kind, "snap_to_properties = true", &[], none);
        assert_ne!(result.final_equity, 1000.0, "{kind}: the run still runs");
        let found = findings(&result);
        assert_eq!(found.len(), 1, "{kind}: {:?}", result.data_warnings);
        let line = found[0];
        assert!(line.starts_with(SYMBOL), "{kind}: names the symbol: {line}");
        assert!(line.contains("no grid a fill can round on"), "{kind}: {line}");
        assert!(line.contains("min_qty"), "{kind}: says what the fills skipped: {line}");

        let off = snap_run(kind, "snap_to_properties = false", &[], none);
        assert!(findings(&off).is_empty(), "{kind}: {:?}", off.data_warnings);
    }
}

/// **A run on the kept list's grid says ONCE per symbol that it is the CURRENT list's** (decision 0337: one grid a
/// symbol for the whole run, not the one the venue had over the window): one line of the report however many bars
/// and quotes the run steps, and none for a run that does not snap.
#[test]
fn a_snap_run_says_once_per_symbol_that_its_grid_is_the_current_lists() {
    for kind in ["bar", "tick"] {
        let result = snap_run(kind, "snap_to_properties = true", &[], Some(fine_grid()));
        let found = findings(&result);
        assert_eq!(found.len(), 1, "{kind}: once, not per bar: {:?}", result.data_warnings);
        assert!(found[0].starts_with(SYMBOL), "{kind}: names the symbol: {}", found[0]);
        assert!(found[0].contains("states NOW"), "{kind}: {}", found[0]);
        let off = snap_run(kind, "snap_to_properties = false", &[], Some(fine_grid()));
        assert!(findings(&off).is_empty(), "{kind}: {:?}", off.data_warnings);
    }
}

/// `ProfileExchange::emulator_release_stops` reaches the BAR-mode `StrategyEngineConfig` construction site
/// (`bar_engine_params`): absent, a profile carries the harness default `false` (matching
/// `StrategyEngineConfig::default()`); an explicit `true` survives into the built params. Before this
/// fix, `bar_engine_params`'s literal assigned neither and `..Default::default()` silently
/// discarded the profile's value on this lane (the tick lane's own inline literal had the same
/// hole — see `ProfileExchange::emulator_release_stops`'s doc).
#[test]
fn emulator_release_stops_survives_into_engine_params() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());

    let profile_absent = ProfileBacktest::from_toml_str(&bar_profile("bar", ""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    let params = bar_engine_params(
        &profile_absent,
        &store,
        &Arc::default(),
        &crate::run::costs::run_costs(&profile_absent).unwrap(),
    )
    .unwrap();
    assert!(!params.emulator_release_stops, "absent -> the harness default, false");

    let profile_true =
        ProfileBacktest::from_toml_str(&bar_profile("bar", "emulator_release_stops = true"))
            .unwrap()
            .with_stand_in(vike_strategy_lab::stand_in);
    let params = bar_engine_params(
        &profile_true,
        &store,
        &Arc::default(),
        &crate::run::costs::run_costs(&profile_true).unwrap(),
    )
    .unwrap();
    assert!(params.emulator_release_stops, "explicit true must survive into StrategyEngineConfig");

    let profile_false =
        ProfileBacktest::from_toml_str(&bar_profile("bar", "emulator_release_stops = false"))
            .unwrap()
            .with_stand_in(vike_strategy_lab::stand_in);
    let params = bar_engine_params(
        &profile_false,
        &store,
        &Arc::default(),
        &crate::run::costs::run_costs(&profile_false).unwrap(),
    )
    .unwrap();
    assert!(
        !params.emulator_release_stops,
        "explicit false must survive into StrategyEngineConfig"
    );
}

/// A profile that names no commission, over a strategy that states none, is charged none by the run: with no kept
/// list served, no venue table either (the owner's law of 2026-12-25, `KeptRows::commissions`). A `commission` param
/// reaches the engine as the very schedule a rule stating it builds (`vike_model::Commission::schedule`), never as
/// the flat rate.
#[test]
fn the_commission_param_reaches_the_engine_as_its_schedule() {
    use vike_model::CommissionSchedule::{PerShareWithFloor, PercentMakerTaker};
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let commissions_of = |params: &str| {
        let size = "size = { order_units = 1.0 }";
        let toml = bar_profile("bar", "").replace(size, &format!("{size}\n{params}"));
        let profile = ProfileBacktest::from_toml_str(&toml)
            .unwrap()
            .with_stand_in(vike_strategy_lab::stand_in);
        let p = bar_engine_params(
            &profile,
            &store,
            &Arc::default(),
            &crate::run::costs::run_costs(&profile).unwrap(),
        )
        .unwrap();
        (p.commission_rate, p.commission_schedule)
    };
    assert_eq!(commissions_of(""), (0.0, None), "no kept row, no table");
    assert_eq!(
        commissions_of("commission = { percent = 0.05 }"),
        (0.0, Some(PercentMakerTaker { maker_bps: 5.0, taker_bps: 5.0 }))
    );
    assert_eq!(
        commissions_of("commission = { per_order = 1.0 }"),
        (0.0, Some(PerShareWithFloor { per_share: 0.0, min: 1.0, max_percent: 0.0 }))
    );
}

/// A bar profile with extra `[data]` lines — the twin of [`bar_profile`], which splices into
/// `[engine]` instead. `data.warmup` and `data.detail_interval` are `[data]` keys, so neither
/// can be reached through that helper. The range is wide enough for a multi-DAY fixture (the
/// detail-tape tests need one coarse bar per day and 24 finer bars inside each).
fn data_profile(extra_data: &str) -> String {
    format!(
        r#"
[data]
venue = "{VENUE}"
symbols = ["{SYMBOL}"]
kind = "bar"
interval = "1d"
from = "0"
to = "300000000"
{extra_data}

[account]
initial_capital = 1000.0

[strategy]
file = "trend/buy_hold.rs"
[strategy.params]
size = {{ order_units = 1.0 }}
"#
    )
}

/// Parse a profile WITHOUT `ProfileBacktest::validate` — serde only.
///
/// ⚠ Load-bearing for the refusal tests below, not a shortcut. `from_toml_str` validates, and
/// the cross-table half of these keys' rules (`detail_interval` against `[walkforward]` and
/// `exchange.cash_gate`) belongs in `ProfileBacktest::refusals`; the moment the resolvers are
/// ALSO called from there, a `from_toml_str` on a deliberately-bad profile would fail at the
/// parse instead of reaching the resolver under test, and the assertion would silently stop
/// testing the thing it names. Going through serde alone keeps each test pinned to the
/// resolver that owns the sentence.
fn parse_unvalidated(toml_source: &str) -> ProfileBacktest {
    toml::from_str::<ProfileBacktest>(toml_source)
        .expect("the fixture is well-formed TOML")
        .with_stand_in(vike_strategy_lab::stand_in)
}

/// `data.warmup` reaches `StrategyEngineConfig::warmup` through `bar_engine_params`, in both span
/// shapes — and absent leaves it `None`, which is the byte-identical no-op every profile
/// written before the key existed relies on.
///
/// The duration arm is the one worth a case each way: `"3d"` over `1d` bars is exactly 3, and
/// `"25h"` over `1d` bars is 1.04 bars of history — which must round UP to 2, because the key
/// states a MINIMUM and 1 bar is not 25 hours.
#[test]
fn warmup_reaches_engine_params_in_both_span_shapes() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());

    let absent = ProfileBacktest::from_toml_str(&data_profile(""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    assert_eq!(
        bar_engine_params(
            &absent,
            &store,
            &Arc::default(),
            &crate::run::costs::run_costs(&absent).unwrap()
        )
        .unwrap()
        .warmup,
        None,
        "an absent data.warmup must leave the gate at exactly Strategy::warmup()"
    );

    let bars = ProfileBacktest::from_toml_str(&data_profile("warmup = \"200bars\""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    assert_eq!(
        bar_engine_params(
            &bars,
            &store,
            &Arc::default(),
            &crate::run::costs::run_costs(&bars).unwrap()
        )
        .unwrap()
        .warmup,
        Some(200)
    );

    let exact = ProfileBacktest::from_toml_str(&data_profile("warmup = \"3d\""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    assert_eq!(
        bar_engine_params(
            &exact,
            &store,
            &Arc::default(),
            &crate::run::costs::run_costs(&exact).unwrap()
        )
        .unwrap()
        .warmup,
        Some(3)
    );

    let rounds_up = ProfileBacktest::from_toml_str(&data_profile("warmup = \"25h\""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    assert_eq!(
        bar_engine_params(
            &rounds_up,
            &store,
            &Arc::default(),
            &crate::run::costs::run_costs(&rounds_up).unwrap()
        )
        .unwrap()
        .warmup,
        Some(2),
        "a duration that is not a whole number of bars rounds UP — 1 bar is not 25 hours"
    );
}

/// The `data.warmup` spellings that are refused rather than coerced, each by name.
///
/// A calendar span has no fixed step count, a duration has no meaning on a tick tape, and a
/// duration over an unparseable base interval has no divisor — in every one of those cases the
/// alternative to refusing is silently picking a number, which is the irreproducible answer
/// the key exists to remove.
#[test]
fn warmup_refuses_the_spellings_it_cannot_resolve() {
    let months = parse_unvalidated(&data_profile("warmup = \"3mo\""));
    let err = months.data.warmup_steps().unwrap_err().to_string();
    assert!(err.contains("CALENDAR span"), "got {err:?}");

    // Tick lane: the count spelling is fine (the gate counts closed seed bars), the duration is not.
    let tick = parse_unvalidated(
        &data_profile("warmup = \"7d\"").replace("kind = \"bar\"", "kind = \"tick\""),
    );
    let err = tick.data.warmup_steps().unwrap_err().to_string();
    assert!(err.contains("bar-mode only"), "got {err:?}");
    let tick_count = parse_unvalidated(
        &data_profile("warmup = \"200bars\"").replace("kind = \"bar\"", "kind = \"tick\""),
    );
    assert_eq!(tick_count.data.warmup_steps().unwrap(), Some(200));

    // A duration needs the base interval as its divisor, so an unparseable one is refused
    // HERE rather than guessed at.
    let bad_base = parse_unvalidated(
        &data_profile("warmup = \"7d\"").replace("interval = \"1d\"", "interval = \"1fortnight\""),
    );
    let err = bad_base.data.warmup_steps().unwrap_err().to_string();
    assert!(err.contains("data.interval"), "got {err:?}");

    // The grammar itself refuses a zero count, so there is no spelling meaning "no warm-up".
    let zero = parse_unvalidated(&data_profile("warmup = \"0bars\""));
    assert!(zero.data.warmup_steps().is_err());
}

/// The gate the key opens is REAL, and the number the report carries is the number the run
/// gated on — the pair that makes a declared warm-up auditable rather than merely accepted.
///
/// Three bars and `warmup = "3bars"` means `index >= 3` is never true, so `buy_hold` never
/// submits and equity never leaves the starting cash; the control (no key) opens a position on
/// the first bar. `TradingRecordSimulator::warmup` reading 3 is what lets
/// `vike_analytics::zero_trade` diagnose the flat run as `warmup-shortfall` instead of
/// reporting a strategy that "never signalled".
#[test]
fn a_declared_warmup_gates_the_run_and_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let bars = vec![
        flat_bar_zero_volume(0, 100.0),
        flat_bar_zero_volume(1000, 101.0),
        flat_bar_zero_volume(2000, 102.0),
    ];
    store
        .append_bars(
            VENUE,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &bars,
            None,
        )
        .unwrap();

    let gated = ProfileBacktest::from_toml_str(&data_profile("warmup = \"3bars\""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    let result = run_backtest(&gated, store.clone()).unwrap();
    assert_eq!(
        result.final_equity, 1000.0,
        "a 3-bar warm-up over 3 bars must never open the dispatch gate"
    );
    assert_eq!(
        result.simulator().unwrap().warmup,
        3,
        "the report must carry the number the run actually gated on"
    );

    let control = ProfileBacktest::from_toml_str(&data_profile(""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    let result = run_backtest(&control, store).unwrap();
    assert_ne!(result.final_equity, 1000.0, "the control must trade from the first bar");
    assert_eq!(result.simulator().unwrap().warmup, 0);
}

/// A strategy declaring its own warm-up, so [`StrategyEngineConfig::warmup`]'s `max` semantics can be
/// proven in BOTH directions. Counts the `on_bar` calls that got past the gate.
struct DeclaresWarmup {
    declared: usize,
    fired: std::rc::Rc<std::cell::Cell<usize>>,
}

impl vike_model::Strategy<vike_simulator::OrderBrokerSimulator> for DeclaresWarmup {
    fn warmup(&self) -> usize {
        self.declared
    }
    fn on_bar(&mut self, _context: &mut vike_simulator::OrderBrokerSimulator, _bar: &Bar) {
        self.fired.set(self.fired.get() + 1);
    }
}

/// `StrategyEngineConfig::warmup` is a FLOOR on `Strategy::warmup()`, never a replacement — the
/// property `data.warmup`'s doc promises an operator, and the one that makes the key safe to
/// expose at all.
///
/// Driven at the ENGINE rather than through a profile because no shipped strategy file declares a
/// non-zero warm-up, so a profile-level test could only ever exercise the `0` side of the
/// `max` and would pass just as well against a plain assignment. Five bars, and the gate is
/// asserted by COUNTING dispatches (`5 - effective`) as well as by reading the reported
/// number, so a resolution that agreed with the report but not with the fold loop would still
/// fail.
#[test]
fn the_configured_warmup_is_a_floor_not_a_replacement() {
    let series = vec![(
        SYMBOL.to_string(),
        vec![
            flat_bar_zero_volume(0, 100.0),
            flat_bar_zero_volume(1, 100.0),
            flat_bar_zero_volume(2, 100.0),
            flat_bar_zero_volume(3, 100.0),
            flat_bar_zero_volume(4, 100.0),
        ],
    )];
    let run = |declared: usize, configured: Option<usize>| -> (usize, usize) {
        let fired = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let strategy = DeclaresWarmup { declared, fired: std::rc::Rc::clone(&fired) };
        let params = StrategyEngineConfig { warmup: configured, ..Default::default() };
        let result = StrategyEngine::new(series.clone(), strategy, params).run();
        (fired.get(), result.simulator().unwrap().warmup)
    };

    // The configured floor is HIGHER: it wins.
    assert_eq!(run(1, Some(4)), (1, 4), "a higher configured floor must raise the gate");
    // The strategy's own requirement is HIGHER: it wins, and the configured number is inert.
    assert_eq!(
        run(4, Some(1)),
        (1, 4),
        "a lower configured floor must NOT lower a strategy's own warm-up — a run on \
         unconverged indicators is the failure this gate exists to prevent"
    );
    // Neither side asks for anything: the frozen behaviour.
    assert_eq!(run(0, None), (5, 0));
    // Only the strategy asks: unchanged from before the field existed.
    assert_eq!(run(2, None), (3, 2));
}

/// `data.detail_interval` loads one finer series per resolved symbol into the shape
/// `StrategyEngineConfig::granular_by_symbol` takes — the door onto the granular sub-bar lane, which
/// no profile could reach before.
#[test]
fn detail_interval_loads_one_finer_series_per_symbol() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let coarse = vec![
        flat_bar_zero_volume(0, 100.0),
        flat_bar_zero_volume(86_400_000, 101.0),
        flat_bar_zero_volume(172_800_000, 102.0),
    ];
    store
        .append_bars(
            VENUE,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &coarse,
            None,
        )
        .unwrap();
    let fine: Vec<Bar> =
        (0..72).map(|h| flat_bar_zero_volume(h * 3_600_000, 100.0 + h as f64 * 0.01)).collect();
    store
        .append_bars(
            VENUE,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Hour },
            &fine,
            None,
        )
        .unwrap();

    let absent = ProfileBacktest::from_toml_str(&data_profile(""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    assert!(
        load_profile_detail_bars(&absent, &store).unwrap().is_empty(),
        "an absent key must load nothing at all — the byte-identical no-op"
    );

    let on = ProfileBacktest::from_toml_str(&data_profile("detail_interval = \"1h\""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    let loaded = load_profile_detail_bars(&on, &store).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].0, SYMBOL, "the key must be a symbol of the run, by construction");
    assert_eq!(loaded[0].1.len(), 72);

    // ...and it reaches the engine: the whole run must still complete with the tape mounted.
    let result = run_backtest(&on, store).unwrap();
    assert_ne!(result.final_equity, 1000.0, "the run must still trade with a detail tape on");
}

/// The four `data.detail_interval` refusals, each replacing a silence that would read as a
/// working realism knob.
#[test]
fn detail_interval_refuses_every_silent_no_op() {
    // Not an interval the store could hold.
    let bad = parse_unvalidated(&data_profile("detail_interval = \"3mo\""));
    let err = bad.data.detail_interval_ms().unwrap_err().to_string();
    assert!(err.contains("not a valid interval"), "got {err:?}");

    // Equal to the base: at most one sub-bar per step, so no ambiguity is resolved.
    let equal = parse_unvalidated(&data_profile("detail_interval = \"1d\""));
    let err = equal.data.detail_interval_ms().unwrap_err().to_string();
    assert!(err.contains("strictly FINER"), "got {err:?}");

    // Coarser than the base: the same, and the opposite of what the operator asked for.
    let coarser = parse_unvalidated(
        &data_profile("detail_interval = \"4h\"").replace("interval = \"1d\"", "interval = \"1h\""),
    );
    let err = coarser.data.detail_interval_ms().unwrap_err().to_string();
    assert!(err.contains("strictly FINER"), "got {err:?}");

    // Tick mode: `run_ticks` never reads the per-symbol sub-bar buckets.
    let tick = parse_unvalidated(
        &data_profile("detail_interval = \"1h\"").replace("kind = \"bar\"", "kind = \"tick\""),
    );
    let err = tick.data.detail_interval_ms().unwrap_err().to_string();
    assert!(err.contains("bar-mode only"), "got {err:?}");
}

/// A detail interval the store holds NOTHING for is refused, not silently downgraded.
///
/// `StrategyEngine::new` skips an empty sub-bar vector, so without this the run would fall
/// back to the coarse adverse-first guess for that symbol alone while the operator believed
/// the tape was mounted — a per-symbol silence, which is the hardest kind to notice.
#[test]
fn a_detail_interval_the_store_cannot_serve_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    store
        .append_bars(
            VENUE,
            SYMBOL,
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &[flat_bar_zero_volume(0, 100.0)],
            None,
        )
        .unwrap();

    let on = ProfileBacktest::from_toml_str(&data_profile("detail_interval = \"1h\""))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    match load_profile_detail_bars(&on, &store) {
        Err(HarnessError::Validation(refusal)) => {
            use crate::run::refusals::RefusalBacktestProfileId;
            assert_eq!(refusal.id(), RefusalBacktestProfileId::DataSeriesNoBarsInWindow);
            assert!(refusal.to_string().contains(&format!("{VENUE}:{SYMBOL}:1h")), "{refusal}");
        }
        other => panic!("not refused by its id: {:?}", other.err()),
    }
}

/// The deribit USDC option of the measured demo fill, and the perpetual of its book, by their USER names (decision
/// 0290: an option keeps the venue's own; the venue's `BTC_USDC-PERPETUAL` is `BTCUSDC.P`).
const OPTION: &str = "BTC_USDC-27NOV26-80000-C";
const OPTION_BOOK_PERP: &str = "BTCUSDC.P";

/// Deribit's options schedule, as a strategy file states it: no commission unit names it, so only a
/// file's own `vike_model::Strategy::commission_stated` reaches a run (the owner's ruling of 2026-11-18).
const OPTIONS_COMMISSION: vike_model::CommissionSchedule =
    vike_model::CommissionSchedule::PercentOfUnderlying { bps: 3.0, premium_cap_percent: 0.125 };

/// Buys `size` of `symbol` once, at its first bar or quote, stating [`OPTIONS_COMMISSION`].
struct BuyOnceStatingOptionsCommission {
    symbol: String,
    size: f64,
    bought: bool,
}

impl BuyOnceStatingOptionsCommission {
    fn buy(&mut self, broker: &mut vike_simulator::OrderBrokerSimulator) {
        use vike_model::OrderBroker;
        if !self.bought {
            self.bought = true;
            let symbol = broker.symbol(&self.symbol).expect("a symbol of the run");
            broker.place(symbol, "", 1, self.size, vike_model::OrderPlacement::Market, false);
        }
    }
}

impl Strategy<vike_simulator::OrderBrokerSimulator> for BuyOnceStatingOptionsCommission {
    fn commission_stated(&self) -> Option<vike_model::CommissionSchedule> {
        Some(OPTIONS_COMMISSION)
    }
    fn on_bar(&mut self, broker: &mut vike_simulator::OrderBrokerSimulator, _: &Bar) {
        self.buy(broker);
    }
    fn on_tick_quote(
        &mut self,
        broker: &mut vike_simulator::OrderBrokerSimulator,
        _: &vike_marketdata::TickQuote,
    ) {
        self.buy(broker);
    }
}

/// A buy of 0.01 `buy` over deribit's `symbols`, by a strategy stating deribit's options schedule.
fn deribit_options_profile(kind: &str, symbols: &[&str], buy: &str) -> ProfileBacktest {
    let symbols = symbols.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(", ");
    let mut profile = ProfileBacktest::from_toml_str(&format!(
        r#"
[data]
venue = "deribit"
symbols = [{symbols}]
kind = "{kind}"
interval = "1d"
from = "0"
to = "100000"

[account]
initial_capital = 1000000.0

[strategy]
file = "trend/buy_hold.rs"
"#
    ))
    .unwrap()
    .with_stand_in(vike_strategy_lab::stand_in);
    let symbol = buy.to_string();
    profile.strategy.as_mut().unwrap().builder =
        Some(crate::run::strategy_builder::StrategyBuilder::new(move |_| {
            Ok(Box::new(BuyOnceStatingOptionsCommission {
                symbol: symbol.clone(),
                size: 0.01,
                bought: false,
            }))
        }));
    profile
}

/// Twelve flat rows of deribit's `symbol` at `px`, as bars and as quotes.
fn append_flat_deribit(store: &HistoryStoreDataFusion, symbol: &str, px: f64) {
    let bars: Vec<_> = (0..12).map(|i| flat_bar_zero_volume(i * 1000, px)).collect();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Deribit),
            symbol,
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &bars,
            None,
        )
        .unwrap();
    let quotes: Vec<_> = (0..12).map(|i| quote(i * 1000, px, px)).collect();
    store.append_quotes(SeriesOrigin::venue(Venue::Deribit), symbol, &quotes, None).unwrap();
}

/// A deribit option is charged on its UNDERLYING's series, on both lanes. The measured demo fill: 0.01
/// at a premium of 1,900 with BTC at 77,266.67 paid 0.2318 USDC, 3 bps of the underlying (12.5 % of the
/// premium is 2.375). The run charged 0.0057, 3 bps of the PREMIUM, before.
#[test]
fn a_deribit_option_is_charged_on_its_underlying_series() {
    for kind in ["bar", "tick"] {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
        append_flat_deribit(&store, OPTION_BOOK_PERP, 77_266.67);
        append_flat_deribit(&store, OPTION, 1_900.0);
        let profile = deribit_options_profile(kind, &[OPTION_BOOK_PERP, OPTION], OPTION);
        let result = run_backtest(&profile, store).unwrap_or_else(|e| panic!("{kind}: {e:?}"));
        assert!(
            (result.commissions_paid - 0.2318).abs() < 1e-6,
            "{kind}: {}",
            result.commissions_paid
        );
    }
}

/// Without its underlying's series an option's commission could only be charged on the premium: refused, naming
/// the option and the series that would price it, before a bar is read.
#[test]
fn a_deribit_option_without_its_underlying_series_is_refused() {
    for kind in ["bar", "tick"] {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
        append_flat_deribit(&store, OPTION, 1_900.0);
        let profile = deribit_options_profile(kind, &[OPTION], OPTION);
        let Err(HarnessError::Data(m)) = run_backtest(&profile, store) else {
            panic!("{kind}: an option ran with its commission on the premium");
        };
        assert!(m.contains(OPTION) && m.contains(OPTION_BOOK_PERP), "{kind}: {m}");
    }
}

/// A deribit symbol that is no option keeps the schedule's plain reading: 3 bps of its own notional.
#[test]
fn a_deribit_symbol_that_is_no_option_is_charged_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    append_flat_deribit(&store, OPTION_BOOK_PERP, 77_266.67);
    let profile = deribit_options_profile("bar", &[OPTION_BOOK_PERP], OPTION_BOOK_PERP);
    let result = run_backtest(&profile, store).unwrap();
    let want = 0.01 * 77_266.67 * 0.0003;
    assert!(
        (result.commissions_paid - want).abs() < 1e-12,
        "{} vs {want}",
        result.commissions_paid
    );
}

/// The bar lane's engine params of `bar_profile("bar", engine)` over `store`, a failed read kept in `error`.
fn engine_params_over(
    engine: &str,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    error: &Arc<OnceLock<String>>,
) -> StrategyEngineConfig {
    let mut profile = ProfileBacktest::from_toml_str(&bar_profile("bar", engine))
        .unwrap()
        .with_stand_in(vike_strategy_lab::stand_in);
    profile.kept = kept_of(fine_grid());
    bar_engine_params(&profile, store, error, &crate::run::costs::run_costs(&profile).unwrap())
        .unwrap()
}

/// A store that holds no properties kind, as a CSV or synthetic store answers.
struct HoldsNoProperties;

fn holds_none(verb: &'static str) -> vike_data::HistoryStoreError {
    vike_data::HistoryStoreError::Unsupported(format!("{verb}: this store holds no properties"))
}

impl HistoryStore for HoldsNoProperties {
    vike_data::hist_store_stubs!(refuse(holds_none): all);
}

/// The `[run]` table that turns the dated ticks on, as [`engine_params_over`]'s engine text appends it.
const ATTACH_DATED_TICKS: &str = "[run]\nattach_dated_ticks = true";

/// **Without `run.attach_dated_ticks` no site wires a dated tick and no store is asked** (the owner's ruling of
/// 2026-12-28): the tick is `[risk]`'s, else the current kept row's, so a store holding a record, and one whose
/// every properties read fails, give the same run, and neither refuses it.
#[test]
fn a_run_without_attach_dated_ticks_wires_no_dated_tick_and_reads_no_record() {
    let dir = tempfile::tempdir().unwrap();
    let datafusion = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let record = SymbolProperties { tick_size: 0.05, ..Default::default() };
    datafusion.append_symbol_properties(VENUE, SYMBOL, &[(1_000, record)], None).unwrap();
    let held: Arc<dyn HistoryStore + Send + Sync> = Arc::new(datafusion);
    let failing: Arc<dyn HistoryStore + Send + Sync> = OnePropertiesReadFails::new();
    for store in [&held, &failing] {
        let error = Arc::default();
        let params = engine_params_over("", store, &error);
        assert!(params.dated_ticks.is_none(), "no dated tick without the key");
        assert!(!params.kept_ticks.is_empty(), "the kept row's tick answers");
        assert!(error.get().is_none(), "{error:?}");
        refuse_after_failed_properties(&error).unwrap();
    }
}

/// Under `run.attach_dated_ticks`, the strategy's dated tick (`dated_ticks`, the owner's precedence of 2026-11-19)
/// is wired in a run that does not snap and in no snapping run, whose gate answers its kept row's grid. It answers
/// the record's tick under the run's slot; a store that holds no properties kind answers no record; any other
/// failed read answers none and refuses the run.
#[test]
fn a_run_under_attach_dated_ticks_that_does_not_snap_reads_the_dated_tick_and_a_failed_read_refuses_it()
 {
    let dir = tempfile::tempdir().unwrap();
    let datafusion = HistoryStoreDataFusion::open(dir.path()).unwrap();
    let record = SymbolProperties { tick_size: 0.05, ..Default::default() };
    datafusion.append_symbol_properties(VENUE, SYMBOL, &[(1_000, record)], None).unwrap();
    let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(datafusion);
    let snapping = engine_params_over(
        &format!("snap_to_properties = true\n{ATTACH_DATED_TICKS}"),
        &store,
        &Arc::default(),
    );
    assert!(snapping.dated_ticks.is_none(), "a snapping run reads its grid through its gate");
    let grid = snapping.properties.expect("a snapping run's grid");
    assert_eq!(
        grid("ANY", SYMBOL, 2_000),
        Some(SymbolProperties {
            asset_class: Some(vike_model::AssetClass::CryptoSpot),
            ..fine_grid()
        }),
        "the kept row's, not the record's"
    );

    let error = Arc::default();
    let dated = engine_params_over(ATTACH_DATED_TICKS, &store, &error)
        .dated_ticks
        .expect("a run that does not snap");
    assert_eq!(dated(SYMBOL, 0), None, "before the record");
    assert_eq!(dated(SYMBOL, 2_000), Some(0.05));
    assert_eq!(dated("OTHER", 2_000), None, "a slot the run does not hold");
    assert!(error.get().is_none());

    let none: Arc<dyn HistoryStore + Send + Sync> = Arc::new(HoldsNoProperties);
    let error = Arc::default();
    let dated = engine_params_over(ATTACH_DATED_TICKS, &none, &error).dated_ticks.unwrap();
    assert_eq!(dated(SYMBOL, 2_000), None);
    assert!(error.get().is_none(), "holding no properties is no failure: {error:?}");

    let failing: Arc<dyn HistoryStore + Send + Sync> = OnePropertiesReadFails::new();
    let error = Arc::default();
    let dated = engine_params_over(ATTACH_DATED_TICKS, &failing, &error).dated_ticks.unwrap();
    assert_eq!(dated(SYMBOL, 2_000), None);
    let refused = refuse_after_failed_properties(&error).unwrap_err().to_string();
    assert!(
        refused.contains("went away") && refused.contains("tick the strategy reads"),
        "{refused}"
    );
}

/// **The four backtest `[risk]` ceilings the trading names renamed (2026-12-18) judge as before**: a profile
/// written in the old words, moved by the saved-run reader's own conversion
/// (`crate::run::profile::renamed_profile_text`), and the same profile written in the new words build the very
/// same engine figures through the run's own builder (`bar_engine_params`): the run's mount leverage cap and the
/// three open-position ceilings, each number unchanged. The old words as a NEW run are refused.
#[test]
fn the_renamed_backtest_ceilings_reach_the_engine_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn HistoryStore + Send + Sync> =
        Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let figures = |text: &str| {
        let profile = ProfileBacktest::from_toml_str(text)
            .unwrap()
            .with_stand_in(vike_strategy_lab::stand_in);
        let costs = crate::run::costs::run_costs(&profile).unwrap();
        let p = bar_engine_params(&profile, &store, &Arc::default(), &costs).unwrap();
        (p.max_mount_leverage, p.max_open_positions, p.max_open_long, p.max_open_short)
    };
    for (old, new, want) in [
        ("max_mount_leverage = 2.5", "mount_leverage_max = 2.5", (Some(2.5), 0, 0, 0)),
        ("max_open_positions = 3", "open_positions_max = 3", (None, 3, 0, 0)),
        ("max_open_long = 2", "open_long_max = 2", (None, 0, 2, 0)),
        ("max_open_short = 1", "open_short_max = 1", (None, 0, 0, 1)),
    ] {
        let old_text = format!("{}\n[risk]\n{old}\n", bar_profile("bar", ""));
        let new_text = format!("{}\n[risk]\n{new}\n", bar_profile("bar", ""));
        assert!(ProfileBacktest::from_toml_str(&old_text).is_err(), "`{old}` starts no new run");
        let moved = crate::run::profile::renamed_profile_text(&old_text);
        assert_eq!(figures(&new_text), want, "{new}");
        assert_eq!(figures(&moved), figures(&new_text), "`{old}` moved judges as `{new}`");
    }
}
