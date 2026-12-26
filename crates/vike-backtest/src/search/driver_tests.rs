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
