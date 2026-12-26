//! A run's estimate from its parts: the reference rates against the table every user sees, the strategy's own rate
//! from its newest saved runs (its file's alone, with event-passes), and a study's mean units.

use super::*;
use vike_backtesthub_client::price::{REFERENCE, ReferenceExample};
use vike_runs::RunManifest;

/// A saved run `id` of `kind` whose `detail` is `detail`, its cost `cost`.
fn saved(
    id: &str,
    kind: &str,
    detail: serde_json::Value,
    cost: Option<RunCost>,
) -> Arc<ScannedRun> {
    let manifest: RunManifest = serde_json::from_value(serde_json::json!({
        "run_id": id,
        "kind": kind,
        "produced_by": "vike-backend backtesthub",
        "started_at": "2026-12-15T00:00:00Z",
        "finished_at": "2026-12-15T00:00:01Z",
        "git_sha": null,
        "config": { "path": null, "name": null },
        "detail": detail,
    }))
    .expect("a manifest");
    let manifest = RunManifest { cost, ..manifest };
    Arc::new(ScannedRun {
        run_id: id.to_string(),
        dir: std::path::PathBuf::from(id),
        manifest,
        has_report: true,
        figures: vike_runs::RunFigures::default(),
    })
}

fn backtest(id: &str, file: &str, cpu_ms: u64, events: u64) -> Arc<ScannedRun> {
    let cost = RunCost { cpu_ms, peak_rss_bytes: 0, events };
    saved(
        id,
        vike_runs::BACKTEST_RUN_KIND,
        serde_json::json!({ "strategy_file": file }),
        Some(cost),
    )
}

/// **The reference rates give the table every user sees** (the units spec's 4.3 and 4.4): a simple strategy over a
/// year of hourly bars and over a month of minute bars one unit, a day of ticks two; a heavy strategy's twelve and a
/// compile's 2 to 5 are what its own history and the build add.
#[test]
fn the_reference_rates_give_the_table_every_user_sees() {
    let units = |example: ReferenceExample| {
        let row = REFERENCE.iter().find(|row| row.example == example).expect("a row");
        (row.units_min, row.units_max)
    };
    assert_eq!(units_at(RUST_BAR_NS, 8_760), units(ReferenceExample::SimpleHourlyYear).0);
    assert_eq!(units_at(RHAI_BAR_NS, 43_200), units(ReferenceExample::SimpleMinuteMonth).0);
    assert_eq!(units_at(TICK_NS, 3_660_000), units(ReferenceExample::TickDay).0);
    let (low, high) = units(ReferenceExample::Compile);
    assert!((low..=high).contains(&BUILD_UNITS), "a build's add-on is the table's compile");
    assert_eq!(units(ReferenceExample::LstmStudyHourlyYear).0, STUDY_UNITS);
    assert_eq!(units_at(RUST_BAR_NS, 0), 1, "a job's start alone is one unit: the floor");
    assert_eq!(units_at(RUST_BAR_NS, 1_000_000), 4, "50 ms + 3 s, rounded up once");
}

/// **A strategy's rate is its own history** (the units spec's 4.2): the newest five runs of the SAME file that
/// recorded event-passes, newest first, `Σ cpu × 10⁶ / Σ events` ns; another file's runs and a run with no events are
/// not read; no such run is no history.
#[test]
fn a_strategys_rate_is_read_off_its_newest_runs_of_the_same_file() {
    let mut runs =
        vec![backtest("7", "trend/sma.rs", 100, 0), backtest("6", "other.rs", 900_000, 1)];
    for id in ["5", "4", "3", "2", "1"] {
        runs.push(backtest(id, "trend/sma.rs", 400, 100_000));
    }
    runs.push(backtest("0", "trend/sma.rs", 999_999, 1));
    let (rate, basis) = strategy_history("trend/sma.rs", &runs).expect("a history");
    assert_eq!(
        (rate, basis),
        (4_000, PriceBasis::History { runs: 5 }),
        "the five newest with events"
    );
    assert_eq!(units_at(rate, 1_000_000), 5, "4 s and the start, rounded up once");
    assert_eq!(strategy_history("new.rs", &runs), None, "no run of it: no history");
}

/// A study's estimate is the mean units of its newest runs that recorded a cost, each rounded up once, their mean
/// rounded up; another study's runs are not read; none is the reference study.
#[test]
fn a_studys_estimate_is_its_runs_mean_units() {
    let none = study_history("lstm", &[]);
    assert_eq!(
        (none.units, none.basis),
        (STUDY_UNITS, PriceBasis::Reference { case: ReferenceCase::Study })
    );
    let kind = vike_studio_core::STUDY_RUN_KIND;
    let of = |study: &str| serde_json::json!({ "study": study });
    let runs = [
        saved("3", kind, of("other"), Some(RunCost { cpu_ms: 90_000, ..RunCost::default() })),
        saved("2", kind, of("lstm"), Some(RunCost { cpu_ms: 8_200, ..RunCost::default() })),
        saved("1", kind, of("lstm"), Some(RunCost { cpu_ms: 11_000, ..RunCost::default() })),
        saved("0", kind, of("lstm"), None),
    ];
    let price = study_history("lstm", &runs);
    assert_eq!(
        (price.units, price.basis),
        (10, PriceBasis::History { runs: 2 }),
        "9 and 11 units: 10"
    );
}
