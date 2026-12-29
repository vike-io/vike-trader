//! **THE RESTORE WALK** (R28–R30, decision 0127's amendment of 2026-12-09): a crash restore brings a trailing arm's
//! extreme, an activation and a stop's adjustment from the journal clock its terms are as of up to the restart, over
//! the stored bars the caller reads (`vike_core::replay::RestoreReport::walk_arms`), and any stop kind the window crossed
//! (a plain stop and a stop-limit too) fires at the first live price. Each journal here is a CRASH: records
//! after the last `Snapshot` and no exit `Snapshot` (a clean stop always writes one, so a core cannot produce it).
//!
//! The reader is a double that returns every bar it was given whatever the window: which bars a window holds (those
//! that close after the arm's clock and by the restart) is the reader's, `vike-tradehub`'s `restore_window_bars`.

use super::*;
use vike_core::emulator::OrderEmulationArm;
use vike_core::replay::RestoreReport;
use vike_journal::{JournalRecord, JournalSnapshotOrderEmulationArm, OrderEmulationRecord};
use vike_marketdata::Bar;
use vike_model::{OrderKind, OrderResting, OrderStopAdjust, OrderStopAdjustTo, TriggerBy};

use crate::kit::events::ohlc_bar;
use crate::kit::journal::key_text;

/// The base `Snapshot`'s clock.
const T0: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;
/// The restart: ten minutes after the `Snapshot`.
const NOW: i64 = T0 + 10 * MIN;

/// One call the walk made: `(venue, symbol, since, to)`.
type Call = (String, String, i64, i64);

/// A sell trailing stop of 2 on sim/BTCUSDT, trail 5.
fn trailing_sell(extreme: Option<f64>, activation: Option<f64>) -> OrderResting {
    OrderResting {
        trail: Some(5.0),
        extreme,
        activation,
        ..OrderResting::new(OrderKind::Trailing, -1, 2.0)
    }
}

/// A sell stop at 95 that becomes a stop at 100 once the price reaches 105.
fn adjustable_sell() -> OrderResting {
    OrderResting {
        price: Some(95.0),
        adjust: Some(Box::new(OrderStopAdjust {
            at: 105.0,
            to: OrderStopAdjustTo::Stop { stop: 100.0 },
        })),
        ..OrderResting::new(OrderKind::Stop, -1, 2.0)
    }
}

/// `order` as the journal holds it under `arm_id`, on sim/BTCUSDT.
fn row(
    arm_id: &str,
    order: &OrderResting,
    trigger_by: Option<TriggerBy>,
) -> JournalSnapshotOrderEmulationArm {
    JournalSnapshotOrderEmulationArm {
        arm_id: vike_order_sessions::test_support::key(arm_id),
        terms: OrderEmulationRecord::of_arm(
            vike_model::Venue::Sim,
            "BTCUSDT".into(),
            order,
            trigger_by,
            false,
        ),
        route_key: None,
        mount_id: None,
    }
}

/// A crash journal at `dir`: one `Snapshot` at [`T0`] resting `base`, then each `(now_ms, arm)` of `tail` as its
/// `OrderEmulationArmed` record, and no exit `Snapshot`.
fn crash_journal(
    dir: &Path,
    base: &[JournalSnapshotOrderEmulationArm],
    tail: &[(i64, JournalSnapshotOrderEmulationArm)],
) {
    let mut j = Journal::open(dir, small_file()).unwrap();
    j.share_order_sessions(vike_order_sessions::test_support::table());
    let engines = vec![sim_engine().snapshot_state()];
    let hash = vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&engines));
    let books =
        JournalSnapshotParts { order_emulation_arms: base, ..JournalSnapshotParts::default() };
    j.append_snap(T0, &engines, "cafef00d", 0, base.len() as u64, books, hash).unwrap();
    for (at, arm) in tail {
        j.append_conditional_armed(*at, arm.arm_id, &arm.terms).unwrap();
    }
    vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
}

/// The boot restore of the crash journal at `dir`, at [`NOW`].
fn restored(dir: &Path, tmp: &Path) -> RestoreReport {
    restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal_at(dir, 1 << 20, 1_000)),
        tmp,
        NOW,
        &[],
    )
    .expect("readable")
}

/// [`RestoreReport::walk_arms`] to [`NOW`] over a reader that hands back all of `bars` (and no hole) on every call:
/// the calls it was asked. A core-held (reduce-only) arm is tick-law, any other bar-law.
fn walk(report: &mut RestoreReport, bars: &[Bar]) -> Vec<Call> {
    let mut calls = Vec::new();
    report.walk_arms(
        NOW,
        |row| row.terms.reduce_only,
        |venue, symbol, since, to| {
            calls.push((venue.to_string(), symbol.to_string(), since, to));
            Ok((bars.to_vec(), None))
        },
    );
    calls
}

/// The restored arm `arm_id` as the next core holds it.
fn arm(report: &RestoreReport, arm_id: &str) -> OrderEmulationArm {
    let found = report
        .conditionals()
        .iter()
        .find(|c| c.arm_id == vike_order_sessions::test_support::key(arm_id));
    let row = found.unwrap_or_else(|| panic!("{arm_id} restored: {:?}", report.conditionals()));
    OrderEmulationArm::from_record(&row.terms).expect("a holdable arm")
}

/// The level `arm_id` fires at.
fn level(report: &RestoreReport, arm_id: &str) -> f64 {
    arm(report, arm_id).trigger_level()
}

/// The bar `k` minutes after [`T0`].
fn at(k: i64, o: f64, h: f64, l: f64, c: f64) -> Bar {
    ohlc_bar(T0 + k * MIN, o, h, l, c)
}

/// **R28.** The `Snapshot` held the extreme at 110 (a stop at 105); the price ran to 120 before the crash. The walk
/// asks for the bars since the `Snapshot` and restores the extreme 120: the stop sits at 115, where the backtest has
/// it, and not at 105.
#[test]
fn a_crash_restore_walks_a_trailing_arm_to_the_extreme_the_stored_bars_reached() {
    let dir = Scratch::reserved("arm-walk-r28");
    let tmp = Scratch::created("arm-walk-r28-tmp");
    crash_journal(&dir, &[row("cafef00da0", &trailing_sell(Some(110.0), None), None)], &[]);
    let mut report = restored(&dir, &tmp);
    assert_eq!(level(&report, "cafef00da0"), 105.0, "precondition: the Snapshot's terms");

    let bars = [at(1, 110.0, 120.0, 110.0, 118.0), at(2, 118.0, 119.0, 116.0, 117.0)];
    let calls = walk(&mut report, &bars);

    assert_eq!(
        calls,
        vec![("sim".into(), "BTCUSDT".into(), T0, NOW)],
        "since the Snapshot, to now"
    );
    assert_eq!(level(&report, "cafef00da0"), 115.0, "{:?}", report.notes());
    assert!(
        report.notes().iter().any(|n| matches!(
            n,
            NoteCoreJournalRestore::ArmWalked { arm, fires, .. } if arm == "cafef00da0" && *fires == 115.0
        )),
        "a note says the arm moved: {:?}",
        report.notes()
    );
}

/// **R29.** The `Snapshot` held an arm waiting for 110; the price reached 112 before the crash. The walk activates it
/// at 112 (a stop at 107), where the backtest has it, instead of waiting for 110 again.
#[test]
fn a_crash_restore_activates_an_arm_whose_level_the_stored_bars_reached() {
    let dir = Scratch::reserved("arm-walk-r29");
    let tmp = Scratch::created("arm-walk-r29-tmp");
    crash_journal(&dir, &[row("cafef00da0", &trailing_sell(None, Some(110.0)), None)], &[]);
    let mut report = restored(&dir, &tmp);
    assert_eq!(level(&report, "cafef00da0"), 110.0, "precondition: still waiting for its level");

    walk(&mut report, &[at(1, 108.0, 112.0, 108.0, 111.0)]);

    let walked = arm(&report, "cafef00da0");
    assert_eq!(walked.order.extreme, Some(112.0), "{:?}", report.notes());
    assert_eq!(walked.trigger_level(), 107.0);
}

/// **R30.** The `Snapshot` held a stop at 95 that moves to 100 once the price reaches 105; it reached 106 before the
/// crash. The walk restores the stop at 100, its adjustment spent.
#[test]
fn a_crash_restore_adjusts_a_stop_whose_level_the_stored_bars_reached() {
    let dir = Scratch::reserved("arm-walk-r30");
    let tmp = Scratch::created("arm-walk-r30-tmp");
    crash_journal(&dir, &[row("cafef00da0", &adjustable_sell(), None)], &[]);
    let mut report = restored(&dir, &tmp);
    assert_eq!(level(&report, "cafef00da0"), 95.0, "precondition: the Snapshot's terms");

    walk(&mut report, &[at(1, 104.0, 106.0, 103.0, 105.0)]);

    let walked = arm(&report, "cafef00da0");
    assert_eq!(walked.order.adjust, None, "the adjustment is spent: {:?}", report.notes());
    assert_eq!(walked.trigger_level(), 100.0);
}

/// A crash-tail arm's terms are as of its own `OrderEmulationArmed`, so the walk asks for the bars from there (the
/// reader keeps those that close after it: `vike-tradehub`'s `restore_window_bars`).
#[test]
fn a_crash_tail_arm_is_walked_from_its_own_arm() {
    let dir = Scratch::reserved("arm-walk-tail");
    let tmp = Scratch::created("arm-walk-tail-tmp");
    let armed_at = T0 + 5 * MIN;
    crash_journal(
        &dir,
        &[],
        &[(armed_at, row("cafef00da0", &trailing_sell(Some(110.0), None), None))],
    );
    let mut report = restored(&dir, &tmp);
    assert_eq!(level(&report, "cafef00da0"), 105.0, "precondition: the record's terms");

    let calls = walk(&mut report, &[at(6, 112.0, 118.0, 112.0, 117.0)]);

    assert_eq!(calls, vec![("sim".into(), "BTCUSDT".into(), armed_at, NOW)], "since its own arm");
    assert_eq!(level(&report, "cafef00da0"), 113.0, "{:?}", report.notes());
}

/// **A `Snapshot` written just after a bar's close**: the bar forming at it (opened a second before) holds the prices
/// after it too, and at a mount's 1h or 4h interval that is hours of them. The live core judges a bar-law arm on every
/// closed bar in full at its close (`fire_conditionals_on_bar`, whatever the arm's age), so the walk judges the bar the
/// reader hands back across the arm's clock in full, as the node would have had it not crashed: the run to 120 inside
/// it puts the stop at 115. A tick-law arm does not
/// (`a_tick_law_arm_walks_from_the_first_bar_that_opens_at_or_after_its_clock`).
#[test]
fn a_snapshot_just_after_a_close_walks_the_bar_forming_at_it() {
    let dir = Scratch::reserved("arm-walk-straddle");
    let tmp = Scratch::created("arm-walk-straddle-tmp");
    crash_journal(&dir, &[row("cafef00da0", &trailing_sell(Some(110.0), None), None)], &[]);
    let mut report = restored(&dir, &tmp);

    walk(&mut report, &[ohlc_bar(T0 - 1_000, 110.0, 120.0, 110.0, 118.0)]);

    assert_eq!(level(&report, "cafef00da0"), 115.0, "{:?}", report.notes());
}

/// **A TICK-LAW arm walks from the first bar that OPENS at or after its clock** (the double-judgement spec of
/// 2026-12-09, after R15): the ticks judged the bar forming at the clock up to it. A core-held reduce-only trailing
/// sell, trail 500, its extreme at 61,000 (a stop at 60,500) in a clean stop's `Snapshot` at 10:59:20 ([`T0`]); the node
/// is back at 11:00:30. The 10:59 bar (O 60,000, H 61,000, L 59,600, C 60,800) printed its low before the rise the ticks
/// followed: walked, it would mark the stop crossed and fire it at the first live price, about 60,800, where the tick
/// run never fires. The same arm as a bar-law one (no tick lane judged it) walks that bar whole, as before, and is
/// crossed.
#[test]
fn a_tick_law_arm_walks_from_the_first_bar_that_opens_at_or_after_its_clock() {
    let dir = Scratch::reserved("arm-walk-tick-law");
    let tmp = Scratch::created("arm-walk-tick-law-tmp");
    let sell = |arm_id| {
        let order = OrderResting {
            trail: Some(500.0),
            extreme: Some(61_000.0),
            ..OrderResting::new(OrderKind::Trailing, -1, 2.0)
        };
        row(arm_id, &order, None)
    };
    let mut held = sell("cafef00da0");
    held.terms.reduce_only = true;
    crash_journal(&dir, &[held, sell("cafef00da1")], &[]);
    let mut report = restored(&dir, &tmp);

    walk(&mut report, &[ohlc_bar(T0 - 20_000, 60_000.0, 61_000.0, 59_600.0, 60_800.0)]);

    assert_eq!(level(&report, "cafef00da0"), 60_500.0, "{:?}", report.notes());
    let mut config = CoreConfig::default();
    report.apply_to(&mut config);
    let crossed: Vec<String> =
        config.restored_crossed_arms.iter().map(|(arm_id, _)| key_text(*arm_id)).collect();
    assert_eq!(crossed, ["cafef00da1"], "the bar-law arm alone is crossed");
}

/// The window crossed the stop (the backtest exited there) and the price then ran on. The walk itself fires nothing:
/// it stops at the crossing and restores the arm as that fire carries it (extreme 120, a stop at 115), never the 125
/// that came after, and says so. The core fires it at its first live price
/// (`a_window_that_crossed_the_stop_fires_it_at_the_first_live_price_wherever_it_is`).
#[test]
fn a_walk_that_crosses_the_stop_restores_the_arm_as_that_fire_carries_it() {
    let dir = Scratch::reserved("arm-walk-crossed");
    let tmp = Scratch::created("arm-walk-crossed-tmp");
    crash_journal(&dir, &[row("cafef00da0", &trailing_sell(Some(110.0), None), None)], &[]);
    let mut report = restored(&dir, &tmp);

    let bars = [
        at(1, 110.0, 120.0, 110.0, 118.0),
        at(2, 118.0, 118.0, 114.0, 116.0),
        at(3, 116.0, 125.0, 116.0, 124.0),
    ];
    walk(&mut report, &bars);

    let walked = arm(&report, "cafef00da0");
    assert_eq!(walked.order.extreme, Some(120.0), "{:?}", report.notes());
    assert_eq!(walked.trigger_level(), 115.0);
    assert!(
        report.notes().iter().any(|n| matches!(
            n,
            NoteCoreJournalRestore::ArmCrossed { arm, .. } if arm == "cafef00da0"
        )),
        "a note says the window crossed it: {:?}",
        report.notes()
    );
}

/// No stored bar, a hole the reader names, or a read that fails: the arm restores as the journal left it and a note
/// says why. The first failed read ends the walk (a link or a key that failed once fails for every arm).
#[test]
fn no_bar_or_a_failed_read_restores_the_journals_terms_and_says_so() {
    let dir = Scratch::reserved("arm-walk-none");
    let tmp = Scratch::created("arm-walk-none-tmp");
    let base = [
        row("cafef00da0", &trailing_sell(Some(110.0), None), None),
        row("cafef00da1", &trailing_sell(Some(110.0), None), None),
    ];
    crash_journal(&dir, &base, &[]);

    let mut report = restored(&dir, &tmp);
    let mut calls = 0;
    report.walk_arms(
        NOW,
        |_| false,
        |_, _, _, _| {
            calls += 1;
            Ok((Vec::new(), Some("the recorder holds nothing of sim BTCUSDT".to_string())))
        },
    );
    assert_eq!(calls, 2, "an empty window is not a failure: every arm asks");
    assert_eq!((level(&report, "cafef00da0"), level(&report, "cafef00da1")), (105.0, 105.0));
    for id in ["cafef00da0", "cafef00da1"] {
        assert!(
            report.notes().iter().any(|n| matches!(
                n,
                NoteCoreJournalRestore::ArmNotWalked { arm, .. } if arm == id
            )),
            "{id}: {:?}",
            report.notes()
        );
    }
    assert!(
        report.notes().iter().any(|n| matches!(
            n,
            NoteCoreJournalRestore::ArmHole { hole, .. } if hole == "the recorder holds nothing of sim BTCUSDT"
        )),
        "the reader's hole is said: {:?}",
        report.notes()
    );

    let mut report = restored(&dir, &tmp);
    let mut calls = 0;
    report.walk_arms(
        NOW,
        |_| false,
        |_, _, _, _| {
            calls += 1;
            Err("datahub 127.0.0.1:7171: connection refused".to_string())
        },
    );
    assert_eq!(calls, 1, "the first failed read ends the walk");
    assert_eq!((level(&report, "cafef00da0"), level(&report, "cafef00da1")), (105.0, 105.0));
    assert!(
        report.notes().iter().any(|n| matches!(
            n,
            NoteCoreJournalRestore::ArmsNotWalked { error, count: 2 } if error.contains("connection refused")
        )),
        "one note names the failure and the arms it left: {:?}",
        report.notes()
    );
}

/// A Mark-lane arm moves on marks, which no store keeps, and a take-profit (market- or limit-if-touched) is not a stop:
/// the walk asks for neither, and both restore byte for byte. A plain stop the window did not cross is asked for once
/// and restores byte for byte too (it never moves).
#[test]
fn a_mark_arm_and_a_take_profit_ask_the_datahub_nothing() {
    let dir = Scratch::reserved("arm-walk-skip");
    let tmp = Scratch::created("arm-walk-skip-tmp");
    let fixed = OrderResting { price: Some(95.0), ..OrderResting::new(OrderKind::Stop, -1, 2.0) };
    let touched = |limit| OrderResting {
        price: Some(105.0),
        limit,
        ..OrderResting::new(OrderKind::TakeProfit, -1, 2.0)
    };
    let base = [
        row("cafef00da0", &fixed, None),
        row("cafef00da1", &trailing_sell(Some(110.0), None), Some(TriggerBy::Mark)),
        row("cafef00da2", &touched(None), None),
        row("cafef00da3", &touched(Some(104.0)), None),
    ];
    crash_journal(&dir, &base, &[]);
    let mut report = restored(&dir, &tmp);
    let before = report.conditionals().to_vec();

    let calls = walk(&mut report, &[at(1, 100.0, 110.0, 96.0, 100.0)]);

    assert_eq!(calls, vec![("sim".into(), "BTCUSDT".into(), T0, NOW)], "the stop alone");
    assert_eq!(report.conditionals(), before.as_slice());
}

/// **End to end, R28's numbers**: restore, walk, hand the walked books to a core, and a first live quote at 113
/// fires the arm, where the backtest exited (its stop at 115). The journal's own terms (a stop at 105) would leave
/// the position open.
#[test]
fn the_walked_arm_fires_on_the_first_live_price_through_its_stop() {
    let dir = Scratch::reserved("arm-walk-e2e");
    let tmp = Scratch::created("arm-walk-e2e-tmp");
    let next = Scratch::reserved("arm-walk-e2e-next");
    crash_journal(&dir, &[row("cafef00da0", &trailing_sell(Some(110.0), None), None)], &[]);
    let mut report = restored(&dir, &tmp);
    walk(&mut report, &[at(1, 110.0, 120.0, 110.0, 118.0), at(2, 118.0, 119.0, 116.0, 117.0)]);

    assert_eq!(fires_at_first_quote(report, &next, 113.0), vec![market("cafef00da0")]);
}

/// **A window that CROSSED the stop fires it at the first live price, wherever that price is** (the owner's ruling A of
/// 2026-12-09, as R27(a)'s "crossed while the node was not watching fires as soon as it watches"). The window ran to
/// 120 (a stop at 115), fell to 114 through it (the backtest exits there), and came back to 125 before the restart. The
/// first live quote, at 130, is above the stop, and the arm fires on it all the same; the price never has to come back
/// down to 115.
#[test]
fn a_window_that_crossed_the_stop_fires_it_at_the_first_live_price_wherever_it_is() {
    let dir = Scratch::reserved("arm-walk-crossed-e2e");
    let tmp = Scratch::created("arm-walk-crossed-e2e-tmp");
    let next = Scratch::reserved("arm-walk-crossed-e2e-next");
    crash_journal(&dir, &[row("cafef00da0", &trailing_sell(Some(110.0), None), None)], &[]);
    let mut report = restored(&dir, &tmp);
    let bars = [
        at(1, 110.0, 120.0, 110.0, 118.0),
        at(2, 118.0, 118.0, 114.0, 116.0),
        at(3, 116.0, 125.0, 116.0, 124.0),
    ];
    walk(&mut report, &bars);

    assert_eq!(
        fires_at_first_quote(report, &next, 130.0),
        vec![market("cafef00da0")],
        "fired at 130, above its stop"
    );
}

/// **A PLAIN stop the downtime crossed fires at the first live price too** (the owner's «yes» of 2026-12-09: the rule
/// holds for every stop kind). The owner's example: a sell stop at 95, the node down from 12:00 to 12:10, a low of 94
/// at 12:03, the price back at 100 at the restart. The first live quote, at 100, fires it.
#[test]
fn a_plain_stop_the_downtime_crossed_fires_at_the_first_live_price() {
    let dir = Scratch::reserved("arm-walk-plain-e2e");
    let tmp = Scratch::created("arm-walk-plain-e2e-tmp");
    let next = Scratch::reserved("arm-walk-plain-e2e-next");
    let stop = OrderResting { price: Some(95.0), ..OrderResting::new(OrderKind::Stop, -1, 2.0) };
    crash_journal(&dir, &[row("cafef00da0", &stop, None)], &[]);
    let mut report = restored(&dir, &tmp);
    let bars = [at(3, 98.0, 99.0, 94.0, 99.0), at(5, 99.0, 100.5, 99.0, 100.0)];
    walk(&mut report, &bars);

    assert_eq!(fires_at_first_quote(report, &next, 100.0), vec![market("cafef00da0")]);
}

/// A STOP-LIMIT the downtime crossed releases its LIMIT at the first live price (the owner's «yes» of 2026-12-09): a
/// sell stop at 95 with a limit at 94.5, crossed by the low of 94, releases a sell limit at 94.5 into a price of 100.
#[test]
fn a_stop_limit_the_downtime_crossed_releases_its_limit_at_the_first_live_price() {
    let dir = Scratch::reserved("arm-walk-stop-limit-e2e");
    let tmp = Scratch::created("arm-walk-stop-limit-e2e-tmp");
    let next = Scratch::reserved("arm-walk-stop-limit-e2e-next");
    let stop_limit = OrderResting {
        price: Some(95.0),
        limit: Some(94.5),
        ..OrderResting::new(OrderKind::StopLimit, -1, 2.0)
    };
    crash_journal(&dir, &[row("cafef00da0", &stop_limit, None)], &[]);
    let mut report = restored(&dir, &tmp);
    let bars = [at(3, 98.0, 99.0, 94.0, 99.0), at(5, 99.0, 100.5, 99.0, 100.0)];
    walk(&mut report, &bars);

    assert_eq!(
        fires_at_first_quote(report, &next, 100.0),
        vec![("cafef00da0".to_string(), vike_model::OrderType::Limit, Some(94.5))]
    );
}

/// **A take-profit the downtime touched and the price left again does NOT fire at the first live price** (the owner's
/// ruling «Б» of 2026-12-09): a market-if-touched sell at 105, a downtime high of 106, the price back at 100 at the
/// restart. It rests at its level: the first live quote, at 100, fires nothing, and a later one at 106 fires it.
#[test]
fn a_take_profit_the_downtime_touched_rests_until_a_live_price_touches_it_again() {
    let dir = Scratch::reserved("arm-walk-tp-e2e");
    let tmp = Scratch::created("arm-walk-tp-e2e-tmp");
    let first = Scratch::reserved("arm-walk-tp-e2e-first");
    let later = Scratch::reserved("arm-walk-tp-e2e-later");
    let take_profit =
        OrderResting { price: Some(105.0), ..OrderResting::new(OrderKind::TakeProfit, -1, 2.0) };
    crash_journal(&dir, &[row("cafef00da0", &take_profit, None)], &[]);
    let bars = [at(3, 100.0, 106.0, 99.0, 101.0), at(5, 101.0, 101.0, 99.5, 100.0)];
    let walked = || {
        let mut report = restored(&dir, &tmp);
        walk(&mut report, &bars);
        report
    };

    assert_eq!(fires_at_quotes(walked(), &first, &[100.0]), vec![], "the first live price");
    assert_eq!(
        fires_at_quotes(walked(), &later, &[100.0, 106.0]),
        vec![market("cafef00da0")],
        "a later live price at its level"
    );
}

/// What one fire released: `(arm_id, order type, limit price)`.
type Fired = (String, vike_model::OrderType, Option<f64>);

/// A market fire of `arm_id`.
fn market(arm_id: &str) -> Fired {
    (arm_id.to_string(), vike_model::OrderType::Market, None)
}

/// `report` handed to a core journaling at `next`, and ONE live quote at `px` after the restart: the
/// `OrderEmulationFire` records that core wrote, in order.
fn fires_at_first_quote(report: RestoreReport, next: &Path, px: f64) -> Vec<Fired> {
    fires_at_quotes(report, next, &[px])
}

/// [`fires_at_first_quote`] over the live quotes `pxs`, one after the other.
fn fires_at_quotes(report: RestoreReport, next: &Path, pxs: &[f64]) -> Vec<Fired> {
    let mut config = CoreConfig {
        seed_cash: 10_000.0,
        clock: counter_clock(),
        conditionals_on_ticks: true,
        journal_fence_waits_out_stalls: true,
        journal: Some(journal_at(next, 1 << 20, 1_000)),
        ..CoreConfig::default()
    };
    report.apply_to(&mut config);
    let handle = spawn_core(sim_engine(), config);
    for (at, px) in (NOW + 1..).zip(pxs) {
        handle.tick_sender().quote(sim_quote(*px, at)).unwrap();
    }
    handle.shutdown_and_join();
    records(next)
        .into_iter()
        .filter_map(|r| match r {
            JournalRecord::OrderEmulationFire { arm_id, request, .. } => {
                Some((key_text(arm_id), request.order_type, request.price))
            }
            _ => None,
        })
        .collect()
}
