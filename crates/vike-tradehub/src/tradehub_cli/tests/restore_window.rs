//! **The restore walk's reader** (R28–R30, decision 0127's amendment of 2026-12-09; `live_runtime`'s
//! `restore_arm_bars`): an arm is read at the finest fixed-width interval a mount hears its symbol at, one no mount
//! hears is a hole said without a dial, the bar forming at the arm's clock is read whole (a bar-law arm walks it, a
//! tick-law one does not: `restore_arm_ticks`), and a window's hole is counted on the interval's grid.

use vike_marketdata::interval::BarInterval;
use vike_model::{InstrumentKey, SeriesKey, Venue};
use vike_order_sessions::OrderSessions;

use super::super::live_runtime::{
    restore_arm_bars, restore_arm_ticks, restore_window_hole, restore_window_keeps,
};

const MIN: i64 = 60_000;

/// **The tick law the walk reads** (the double-judgement spec of 2026-12-09): a tick lane judges every arm under the
/// profile's knob, a core-held reduce-only one, and one on a PAPER account, whether its route key names that account or
/// it has none and its venue's mounts (else its default account) are paper. A plain arm on a demo account is bar-law.
#[test]
fn a_tick_lane_judges_a_core_held_arm_a_paper_accounts_and_every_arm_under_the_knob() {
    use vike_model::accounts::account_keys::{AccountLabel, AccountRef};
    let accounts = vike_secrets::account_directory::AccountDirectory::from_rows(
        vike_secrets::AccountRows::Known(vec![
            vike_secrets::account_row(1, "bybit", vike_model::AccountTier::Paper, None, true),
            vike_secrets::account_row(2, "binance", vike_model::AccountTier::Demo, None, true),
            vike_secrets::account_row(
                3,
                "binance",
                vike_model::AccountTier::Paper,
                Some("ALT"),
                true,
            ),
        ]),
        None,
    );
    let arm = |venue: Venue, reduce_only: bool, route_key: Option<AccountRef>| {
        let stop = vike_model::OrderResting {
            price: Some(95.0),
            ..vike_model::OrderResting::new(vike_model::OrderKind::Stop, -1, 1.0)
        };
        vike_journal::JournalSnapshotOrderEmulationArm {
            arm_id: OrderSessions::new().parse("cafef00da0"),
            terms: vike_journal::OrderEmulationRecord::of_arm(
                venue,
                "BTCUSDT".into(),
                &stop,
                None,
                reduce_only,
            ),
            route_key,
            mount_id: None,
        }
    };
    let paper_binance =
        AccountRef { venue: Venue::Binance, label: AccountLabel::parse("ALT").expect("a label") };
    let ticks = |row, all, mounts: &[AccountRef]| restore_arm_ticks(&row, all, &accounts, mounts);

    assert!(!ticks(arm(Venue::Binance, false, None), false, &[]), "a plain arm on a demo account");
    assert!(ticks(arm(Venue::Binance, false, None), true, &[]), "the knob");
    assert!(ticks(arm(Venue::Binance, true, None), false, &[]), "core-held");
    assert!(
        ticks(arm(Venue::Bybit, false, None), false, &[]),
        "the venue's default account is paper"
    );
    assert!(ticks(arm(Venue::Binance, false, Some(paper_binance)), false, &[]), "its route key");
    assert!(ticks(arm(Venue::Binance, false, None), false, &[paper_binance]), "its venue's mount");
}

#[test]
fn a_symbol_no_mount_hears_is_a_hole_said_without_a_dial() {
    let heard = |interval: &str| SeriesKey {
        instrument: InstrumentKey::new(Venue::Bybit, "BTCUSDT.P"),
        interval: BarInterval::from_word(interval).expect("an interval word"),
    };
    // trade bars have no width: a mount hearing the symbol only so is no mount for the walk
    let series = [heard("60t")];
    for (venue, symbol) in
        [("bybit", "ETHUSDT.P"), ("binance", "BTCUSDT.P"), ("bybit", "BTCUSDT.P")]
    {
        let (bars, hole) = restore_arm_bars(&series, venue, symbol, 0, 10 * MIN).expect("no dial");
        assert!(bars.is_empty(), "{venue} {symbol}");
        let hole = hole.expect("said");
        assert!(hole.contains("no mount of this node hears") && hole.contains(symbol), "{hole}");
    }
}

#[test]
fn the_bar_forming_at_the_arms_clock_is_walked_whole() {
    // an arm clocked at 1:00:01 (a Snapshot just after a close): the bar that closed at 1:00 is the live arm's past,
    // the one forming at 1:00:01 is walked whole, and the one still forming at the restart is not yet a bar
    let (from, to) = (MIN + 1_000, 10 * MIN + 1_000);
    let opened = |at: i64| vike_marketdata::Bar::ohlcv(at, 100.0, 101.0, 99.0, 100.0, 1.0);
    assert!(!restore_window_keeps(&opened(0), MIN, from, to), "closed at 1:00, before the clock");
    assert!(restore_window_keeps(&opened(MIN), MIN, from, to), "forming at the clock");
    assert!(
        restore_window_keeps(&opened(9 * MIN), MIN, from, to),
        "closed at 10:00, before the restart"
    );
    assert!(!restore_window_keeps(&opened(10 * MIN), MIN, from, to), "forming at the restart");
}

#[test]
fn a_hole_is_counted_on_the_intervals_grid() {
    // from 0:30 to 10:00: the bars opened at 0:00 ..= 9:00, the one forming at 0:30 included, ten of them
    let (from, to) = (MIN / 2, 10 * MIN);
    assert_eq!(restore_window_hole(10, MIN, from, to), None, "whole");
    assert_eq!(restore_window_hole(9, MIN, from, to), Some(10));
    assert_eq!(restore_window_hole(0, MIN, from, to), Some(10));
    // a window on the grid starts with the bar opening at it; one shorter than a bar expects none
    assert_eq!(restore_window_hole(0, MIN, 0, 10 * MIN), Some(10));
    assert_eq!(restore_window_hole(0, MIN, 0, MIN - 1), None);
}
