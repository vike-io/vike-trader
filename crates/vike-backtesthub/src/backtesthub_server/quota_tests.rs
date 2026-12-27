//! A tariff's ledger in units: it starts full, the daily credit replaces what was left at 00:00 UTC and the monthly one
//! adds to it; a settle takes `min(units, cap, left)` and never goes below zero; a renamed tariff keeps its ledger.

use super::*;
use vike_model::MS_PER_HOUR;

/// 2025-11-18T00:00:00Z.
const MIDNIGHT: i64 = 1_763_424_000_000;

fn tariff(units: u64, period: QuotaPeriod) -> Tariff {
    Tariff {
        name: "basic".to_string(),
        id: "basic".to_string(),
        units,
        period,
        at_once: 1,
        cap: 60,
    }
}

/// A daily tariff starts full, is credited at the next 00:00 UTC with what was left REPLACED, and catches up a gap of
/// days at once; a monthly one is credited a month after its first job with what was left CARRIED; another tariff
/// starts afresh.
#[test]
fn a_day_replaces_what_was_left_and_a_month_carries_it() {
    let day = tariff(50, QuotaPeriod::Day);
    let first = credited(None, &day, MIDNIGHT + 10 * MS_PER_HOUR);
    assert_eq!((first.left, first.anchor_ms, first.credits), (50, MIDNIGHT, 0));
    assert_eq!(next_credit_ms(QuotaPeriod::Day, &first), MIDNIGHT + MS_PER_DAY);
    let spent = Ledger { left: 1, ..first };
    let next_day = credited(Some(spent.clone()), &day, MIDNIGHT + MS_PER_DAY);
    assert_eq!((next_day.left, next_day.credits), (50, 1), "replaced, not added");
    let a_week_on = credited(Some(spent.clone()), &day, MIDNIGHT + 7 * MS_PER_DAY + 1);
    assert_eq!((a_week_on.left, a_week_on.credits), (50, 7));
    assert_eq!(credited(Some(spent.clone()), &day, MIDNIGHT + MS_PER_DAY - 1).left, 1, "same day");

    let month = tariff(3000, QuotaPeriod::Month);
    let started = MIDNIGHT + 10 * MS_PER_HOUR;
    let first = credited(None, &month, started);
    assert_eq!((first.left, first.anchor_ms), (3000, started));
    let spent = Ledger { left: 40, ..first };
    let a_month_on = credited(Some(spent.clone()), &month, add_calendar_months(started, 1));
    assert_eq!((a_month_on.left, a_month_on.credits), (3040, 1), "carried over");

    let other =
        Tariff { name: "plus".to_string(), id: "plus".to_string(), ..tariff(9, QuotaPeriod::Day) };
    assert_eq!(credited(Some(spent), &other, started).left, 9, "another tariff starts afresh");
}

/// **A settle takes `min(units, cap, left)`** (the units spec's 3.1): a job's units within both are taken whole, past
/// its cap only the cap, past what is left only what is left, and the ledger never goes below zero; the ledger is
/// `units.json`, a new file, so a user with a ledger of runs starts FULL.
#[test]
fn a_settle_takes_the_least_of_units_cap_and_left_and_never_goes_below_zero() {
    let home = tempfile::tempdir().expect("a home");
    std::fs::write(
        home.path().join("quota.json"),
        r#"{"tariff":"basic","left":0,"anchor_ms":0,"credits":0}"#,
    )
    .expect("a ledger of runs");
    let quota =
        Quota { tariff: tariff(100, QuotaPeriod::Day), ledger: home.path().join(UNITS_FILE) };
    let now = MIDNIGHT + MS_PER_HOUR;
    assert_eq!(
        quota.left(now),
        (100, MIDNIGHT + MS_PER_DAY),
        "full at the switch: runs are not converted"
    );
    assert_eq!(quota.settle(7, now), 7, "within cap and left");
    assert_eq!(quota.settle(90, now), 60, "past its cap: the cap");
    assert_eq!(quota.left(now).0, 33);
    assert_eq!(quota.settle(50, now), 33, "past what is left: what is left");
    assert_eq!(quota.left(now).0, 0);
    assert_eq!(quota.settle(5, now), 0, "nothing left: nothing taken, never below zero");
    let credit_at = vike_model::time::epoch_ms_to_utc_timestamp(quota.left(now).1);
    assert_eq!(credit_at, "2025-11-19T00:00:00Z");
    assert_eq!(quota.left(MIDNIGHT + MS_PER_DAY).0, 100, "the next day's credit");
}

/// **A renamed tariff keeps every ledger** (audit row D6): the ledger is kept by the tariff's id, so `basic` renamed
/// `starter` with its id kept still has what was left, and a new id starts afresh.
#[test]
fn a_renamed_tariff_keeps_its_ledger() {
    let home = tempfile::tempdir().expect("a home");
    let ledger = home.path().join(UNITS_FILE);
    let now = MIDNIGHT + MS_PER_HOUR;
    let basic = Quota { tariff: tariff(50, QuotaPeriod::Day), ledger: ledger.clone() };
    basic.settle(30, now);
    let renamed = Tariff { name: "starter".to_string(), ..tariff(50, QuotaPeriod::Day) };
    let starter = Quota { tariff: renamed, ledger: ledger.clone() };
    assert_eq!(starter.left(now).0, 20, "renamed, its id kept: the same ledger");
    assert_eq!(starter.wire_left(now, 0).name, "starter", "shown by its new name");
    let new_id = Tariff { id: "starter".to_string(), ..starter.tariff.clone() };
    let fresh = Quota { tariff: new_id, ledger: ledger.clone() };
    assert_eq!(fresh.left(now).0, 50, "another id starts afresh");
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&ledger).expect("the ledger")).expect("json");
    assert_eq!((written["tariff"].as_str(), written["left"].as_u64()), (Some("basic"), Some(20)));
}

/// What `Request::Quota` states: units left, per credit, the period typed, jobs at once, the cap and the units in use.
#[test]
fn the_wire_states_every_figure_of_the_tariff() {
    let home = tempfile::tempdir().expect("a home");
    let quota =
        Quota { tariff: tariff(3000, QuotaPeriod::Month), ledger: home.path().join(UNITS_FILE) };
    let now = MIDNIGHT + MS_PER_HOUR;
    quota.settle(60, now);
    let left = quota.wire_left(now, 7);
    assert_eq!(
        left,
        TariffLeftWire {
            name: "basic".to_string(),
            units_left: 2940,
            units_per_credit: 3000,
            next_credit_ms: add_calendar_months(now, 1),
            period: QuotaPeriodWire::Month,
            at_once: 1,
            cap: 60,
            units_in_use: 7,
        }
    );
}

/// No tariff is no quota; a tariff of the table counts into the ledger beside the user's runs; a tariff the table does
/// not hold, and one still in the runs form, close the connection rather than run unmetered, in words naming why.
#[test]
fn a_connection_is_metered_only_under_a_units_tariff_of_the_table() {
    let home = tempfile::tempdir().expect("a home");
    let study = StudyDirs {
        runs_root: home.path().join("runs").join("runs.db"),
        tariffs: vec![
            TariffEntry::Units(tariff(50, QuotaPeriod::Day)),
            TariffEntry::RunsForm { name: "plus".to_string() },
        ],
        ..StudyDirs::working_directory()
    };
    let own = study.clone().with_tariff(None).expect("an own install");
    assert_eq!(
        wire(&own, "local", MIDNIGHT, 0),
        QuotaWire { user: "local".to_string(), tariff: None }
    );
    let metered = study.clone().with_tariff(Some("basic")).expect("a tariff of the table");
    assert_eq!(
        metered.quota.as_ref().map(|quota| quota.ledger.clone()),
        Some(home.path().join(UNITS_FILE))
    );
    let left = wire(&metered, "local", MIDNIGHT, 3).tariff.expect("metered");
    assert_eq!((left.units_left, left.units_in_use), (50, 3));
    let gold = study.clone().with_tariff(Some("gold")).expect_err("no row, no run");
    assert!(gold.contains("no row"), "{gold}");
    let plus = study.with_tariff(Some("plus")).expect_err("the runs form meters nothing");
    assert_eq!(
        plus,
        "config.tariff_limits still holds the runs form for `plus`: rewrite it in units"
    );
}
