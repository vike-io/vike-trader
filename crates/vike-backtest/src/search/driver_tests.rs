//! The sweep driver: every trial in the ledger, the deflated Sharpe and PBO on the report, and nothing else moved.

use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_marketdata::test_support::flat_bar_zero_volume;
use vike_model::{SeriesOrigin, Venue};
// The store-backed tests build bars into a concrete `HistoryStoreDataFusion` (the `vike-store` DEV dependency).
use vike_store::HistoryStoreDataFusion;

use super::*;
use crate::search::paramscan::paramscan_tests::base_with_paramscan;
use crate::search::paramscan::run_paramscan_execution;
use crate::search::trial_ledger;
use vike_analytics::paramscan::RankMetric;

/// Forty daily bars of a price that wanders, so every point holds a curve with returns to bucket.
fn wandering_store() -> (tempfile::TempDir, Arc<dyn HistoryStore + Send + Sync>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let bars: Vec<_> =
        (0..40i64).map(|i| flat_bar_zero_volume(i * 1000, 100.0 + ((i * 7) % 11) as f64)).collect();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &bars,
            None,
        )
        .unwrap();
    (dir, store)
}

/// A server's plan over the grid, ranked by Sharpe, one point at a time.
fn grid_plan() -> SweepPlan<'static> {
    SweepPlan::new(
        SearchMethod::Grid,
        RankChoice::Metric(RankMetric::Sharpe),
        ParamscanExecution::Sequential,
    )
}

/// One sweep records every trial in the ledger, in evaluation order, and stamps the overfitting statistics over
/// all of them on its report.
#[test]
fn a_sweep_records_every_trial_and_stamps_its_overfit_block() {
    let (_dir, store) = wandering_store();
    let root = tempfile::tempdir().unwrap();
    // The search's run, minted in a runs database: its ledger is a file of the run.
    let ledger =
        vike_runs::create_run_dir(&root.path().join("runs").join("runs.db"), 1_756_000_000, None)
            .unwrap()
            .path;
    let base = base_with_paramscan("[paramscan]\nsize.order_units = [1.0, 2.0, 3.0]");
    let swept = sweep(&base, store, SweepPlan { ledger: Some(ledger.clone()), ..grid_plan() })
        .expect("the sweep runs");

    assert_eq!(swept.report.rows.len(), 3, "one row a point");
    assert!(swept.report.rows.iter().all(|r| r.error.is_none()), "every point ran");
    let overfit = swept.report.overfit.as_ref().expect("forty bars give a measurable matrix");
    assert_eq!((overfit.trials, overfit.excluded), (3, 0), "every trial is a column");
    assert_eq!(overfit.splits, DEFAULT_CSCV_SPLITS);
    assert!(
        overfit.buckets >= DEFAULT_CSCV_SPLITS,
        "T clears the split count: {}",
        overfit.buckets
    );
    assert!(overfit.deflated_sharpe.is_some_and(|d| (0.0..=1.0).contains(&d)), "{overfit:?}");

    assert_eq!(swept.tally.evaluated, 3, "the recorder counted every trial");
    assert_eq!(swept.ledger_error, None);
    let read = trial_ledger::read_trials(&ledger).expect("the ledger was written");
    assert!(read.unreadable.is_empty());
    let numbered: Vec<usize> = read.trials.iter().map(|t| t.n).collect();
    assert_eq!(numbered, vec![0, 1, 2], "one line per trial, in evaluation order");
    assert!(
        read.trials.iter().all(|t| t.metrics.is_some()),
        "each line carries its trial's report"
    );
}

/// The driver moves nothing but the `overfit` key: disarmed, its report is the plain library search's byte for
/// byte, and armed it is that report plus the block.
#[test]
fn the_driver_adds_the_overfit_block_and_nothing_else() {
    let (_dir, store) = wandering_store();
    let base = base_with_paramscan("[paramscan]\nsize.order_units = [1.0, 2.0, 3.0]");
    let plain = run_paramscan_execution(
        &base,
        Arc::clone(&store),
        RankMetric::Sharpe,
        ParamscanExecution::Sequential,
    )
    .expect("the plain search runs");
    let plain = serde_json::to_value(&plain).unwrap();

    let disarmed = sweep(
        &base,
        Arc::clone(&store),
        SweepPlan { buckets: OverfitReturnBuckets::DISARMED, ..grid_plan() },
    )
    .expect("the sweep runs");
    assert_eq!(disarmed.report.overfit, None, "nothing captured, nothing judged");
    assert_eq!(serde_json::to_value(&disarmed.report).unwrap(), plain, "byte for byte");

    let armed = sweep(&base, store, grid_plan()).expect("the sweep runs");
    let mut armed = serde_json::to_value(&armed.report).unwrap();
    let block = armed.as_object_mut().and_then(|o| o.remove("overfit"));
    assert!(
        block.is_some_and(|b| b["pbo"].is_number() || b["pbo"].is_null()),
        "the block is there"
    );
    assert_eq!(armed, plain, "and nothing else moved");
}

/// A searched point carries its ranking's numbers alone (the owner's ruling of 2026-12-29: no long-form or
/// closed-trade block), and that point run again as a profile, as a point's whole report is made, answers its row's
/// five numbers bit for bit beside the whole report.
#[test]
fn a_point_run_again_answers_its_rows_five_numbers() {
    let (_dir, store) = wandering_store();
    let base = base_with_paramscan("[paramscan]\nsize.order_units = [1.0, 2.0, 3.0]");
    let swept = sweep(&base, Arc::clone(&store), grid_plan()).expect("the sweep runs");
    let five = |r: &vike_analytics::results::TradingResults| {
        let bits = [r.sharpe, r.total_return, r.final_equity, r.max_drawdown].map(f64::to_bits);
        (bits, r.n_trades, r.invalid.clone())
    };
    for row in &swept.report.rows {
        let point = row.report.as_ref().expect("every point ran");
        assert!(point.extended.is_none() && point.closed_trades.is_none(), "{:?}", row.overrides);
        let (profile, _) =
            crate::search::paramscan::profile_with_overrides(&base, row.overrides.clone());
        let record =
            crate::run::run_backtest(&profile, Arc::clone(&store)).expect("the point runs");
        let periods_per_year = crate::run::report::periods_per_year(&profile);
        let whole = vike_analytics::results::TradingResults::from_record(
            base.name.clone(),
            &record,
            periods_per_year,
        );
        assert!(whole.extended.is_some(), "the run again is the whole report");
        assert_eq!(five(point), five(&whole), "{:?}", row.overrides);
    }
}

/// A search ranked by a metric outside the four classic words (the owner's «rank_by принимает любую метрику из
/// каталога», 2026-12-29) orders its rows as the points' WHOLE reports, each that point run again as a profile,
/// rank by that metric, and each row carries that metric's value bit for bit beside the whole report's. `cagr` grows
/// with the size on a price that ends up, so its order is the grid's reversed; `ulcer_index` ranks the smaller first.
#[test]
fn a_sweep_ranked_by_a_catalog_metric_orders_as_the_whole_reports_do() {
    use vike_analytics::metric_catalog::MetricId;
    let (_dir, store) = wandering_store();
    let base = base_with_paramscan("[paramscan]\nsize.order_units = [1.0, 2.0, 3.0]");
    for (word, id, higher_first) in [
        ("cagr", MetricId::Cagr, true),
        ("ULCER_INDEX", MetricId::UlcerIndex, false),
        ("closed_net_profit", MetricId::ClosedNetProfit, true),
    ] {
        let rank = select::resolve_rank(Some(word)).expect("a catalog id ranks a search");
        let plan = SweepPlan::new(SearchMethod::Grid, rank, ParamscanExecution::Sequential);
        let swept = sweep(&base, Arc::clone(&store), plan).expect("the sweep runs");
        let mut wholes = Vec::new();
        for row in &swept.report.rows {
            let point = row.report.as_ref().expect("every point ran");
            let (profile, _) =
                crate::search::paramscan::profile_with_overrides(&base, row.overrides.clone());
            let record =
                crate::run::run_backtest(&profile, Arc::clone(&store)).expect("the point runs");
            let periods_per_year = crate::run::report::periods_per_year(&profile);
            let whole = vike_analytics::results::TradingResults::from_record(
                base.name.clone(),
                &record,
                periods_per_year,
            );
            let value = whole.metric_value(id).expect("the whole report holds it");
            assert_eq!(
                point.metric_value(id).map(f64::to_bits),
                Some(value.to_bits()),
                "{word} {:?}: the row carries the whole report's bits",
                row.overrides
            );
            wholes.push((row.overrides.clone(), value));
        }
        let mut ranked = wholes.clone();
        // Stable, so points the metric ties keep the order the search gave them.
        ranked.sort_by(|a, b| {
            let order = a.1.partial_cmp(&b.1).expect("no NaN on this curve");
            if higher_first { order.reverse() } else { order }
        });
        assert_eq!(wholes, ranked, "{word}: the rows are the whole reports' order");
    }
    let rank = select::resolve_rank(Some("cagr")).unwrap();
    let plan = SweepPlan::new(SearchMethod::Grid, rank, ParamscanExecution::Sequential);
    let swept = sweep(&base, store, plan).expect("the sweep runs");
    let sizes: Vec<String> =
        swept.report.rows.iter().map(|r| format!("{:?}", r.overrides)).collect();
    assert!(
        sizes[0].contains("3.0") && sizes[2].contains("1.0"),
        "cagr reorders the grid: {sizes:?}"
    );
}

/// A search ranked by a closed-trade metric on a profile whose `report.closed_trades_statistics = false` leaves that
/// block out of every point is refused at its entry by name, before any point runs, rather than ranked by nothing.
#[test]
fn a_closed_trade_rank_without_the_block_is_refused_at_entry() {
    let (_dir, store) = wandering_store();
    let base = base_with_paramscan(
        "[report]\nclosed_trades_statistics = false\n[paramscan]\nsize.order_units = [1.0, 2.0]",
    );
    let rank = select::resolve_rank(Some("closed_net_profit")).expect("a catalog id");
    let plan = SweepPlan::new(SearchMethod::Grid, rank, ParamscanExecution::Sequential);
    let refused = sweep(&base, store, plan).err().expect("refused at entry").to_string();
    assert!(
        refused.contains(
            "a --rank-by of a closed-trade metric ranks each point by its closed-trade block"
        ) && refused.contains("report.closed_trades_statistics = false"),
        "{refused}"
    );
}

/// The census of a whole search, run by hand under `perf stat -e instructions:u` (the search-point-rank-only
/// report's): 64 points over 50 000 bars, each point composed as the search composes it. It asserts only that every
/// point ran; the store's build is the same on both sides of a before/after count.
#[test]
#[ignore = "a census, run by hand under perf stat"]
fn census_a_sixty_four_point_search() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(HistoryStoreDataFusion::open(dir.path()).unwrap());
    let bars: Vec<_> = (0..50_000i64)
        .map(|i| flat_bar_zero_volume(i * 1000, 100.0 + ((i * 7919) % 101) as f64 * 0.1))
        .collect();
    store
        .append_bars(
            SeriesOrigin::venue(Venue::Binance),
            "BTCUSDT",
            BarInterval::Time { count: 1, unit: TimeUnit::Day },
            &bars,
            None,
        )
        .unwrap();
    let sizes: Vec<String> = (1..=64).map(|n| format!("{n}.0")).collect();
    let base = crate::run::profile::ProfileBacktest::from_toml_str(&format!(
        "[data]\nvenue = \"binance\"\nsymbols = [\"BTCUSDT\"]\nkind = \"bar\"\nfrom = \"0\"\nto = \"100000000\"\n\
         [account]\ninitial_capital = 1000000.0\n[strategy]\nfile = \"trend/buy_hold.rs\"\n\
         [strategy.params]\nsize = {{ order_units = 1.0 }}\n[paramscan]\nsize.order_units = [{}]\n",
        sizes.join(", ")
    ))
    .unwrap()
    .with_stand_in(vike_strategy_lab::stand_in);
    let swept = sweep(&base, store, grid_plan()).expect("the sweep runs");
    assert_eq!(swept.report.rows.len(), 64);
    assert!(swept.report.rows.iter().all(|row| row.report.is_some()), "every point ran");
}
