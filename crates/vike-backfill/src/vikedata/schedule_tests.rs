use super::*;
// ⚠ Imported HERE rather than at module scope: nothing outside the tests calls it, and an
// `--all-targets` clippy compiles this lib without `cfg(test)`, where a module-level import
// would be an unused one and the merge gate is `-D warnings`.
use crate::vikedata::client::check_grading_applies;

/// 2026-08-24T00:00:00Z — a UTC midnight, so every offset below reads as a clock time.
const MIDNIGHT: i64 = 1_787_529_600;

fn windows(now: i64, catch_up: u32) -> Vec<CohortWindow> {
    scheduled_windows(now, catch_up).unwrap()
}

/// Do two INCLUSIVE windows share an hour?
fn overlap(a: &CohortWindow, b: &CohortWindow) -> bool {
    a.start_secs <= b.anchor_secs && b.start_secs <= a.anchor_secs
}

#[test]
fn a_scheduled_window_is_one_whole_utc_day_that_has_already_ended() {
    let w = windows(MIDNIGHT + 3 * SECONDS_PER_HOUR, 1);
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].start_secs, MIDNIGHT - SECONDS_PER_DAY, "yesterday 00:00");
    assert_eq!(w[0].anchor_secs, MIDNIGHT - SECONDS_PER_HOUR, "…through yesterday 23:00");
    assert_eq!(w[0].days, 1);
    assert!(w[0].pinned, "a scheduled window is an EXACT range — the endpoint serves past it");
}

/// ⚠ THE property this module exists for. The still-filling day is never fetched, because a
/// partial day stored under a key naming the whole day spends that key forever.
#[test]
fn the_day_the_clock_is_in_is_never_fetched_however_late_in_it_the_run_happens() {
    for offset in [0, SECONDS_PER_HOUR, 12 * SECONDS_PER_HOUR, SECONDS_PER_DAY - 1] {
        let w = windows(MIDNIGHT + offset, 7);
        let newest = w.last().unwrap().anchor_secs;
        assert!(
            newest < MIDNIGHT,
            "a run at +{offset}s reached {newest}, inside the day it is running in"
        );
        assert_eq!(newest, MIDNIGHT - SECONDS_PER_HOUR, "…and stops at the last complete hour");
    }
}

/// Property 1: the cadence cannot double a row. Every firing inside one UTC day asks for the
/// SAME windows, so every firing after the first is the store's own no-op.
#[test]
fn every_firing_inside_one_utc_day_asks_for_the_identical_windows() {
    let first = windows(MIDNIGHT, 3);
    for offset in [1, 3_599, SECONDS_PER_HOUR, 13 * SECONDS_PER_HOUR + 42, SECONDS_PER_DAY - 1] {
        assert_eq!(
            windows(MIDNIGHT + offset, 3),
            first,
            "a firing at +{offset}s inside the same UTC day asked for a DIFFERENT window set — \
                 that is a second commit key over shared hours, i.e. doubled rows"
        );
    }
}

/// Property 2: consecutive days are adjacent — no shared hour (no doubling) and no missing hour
/// (no gap). Both halves in one assertion, because either alone is satisfiable by a bug.
#[test]
fn consecutive_days_are_adjacent_sharing_no_hour_and_skipping_none() {
    let today = windows(MIDNIGHT + 6 * SECONDS_PER_HOUR, 1);
    let tomorrow = windows(MIDNIGHT + SECONDS_PER_DAY + 6 * SECONDS_PER_HOUR, 1);
    assert!(!overlap(&today[0], &tomorrow[0]), "consecutive firings must share NO hour");
    assert_eq!(
        today[0].anchor_secs + SECONDS_PER_HOUR,
        tomorrow[0].start_secs,
        "…and must skip none either: the next window starts the hour after this one ends"
    );
}

/// ⚠ The naive shape this replaces, PINNED rather than described. `--days N` on a timer is two
/// keys over one tape, and the same clocks through the grid are two keys over two tapes.
#[test]
fn the_trailing_shape_a_timer_would_reach_for_overlaps_where_the_grid_does_not() {
    let (early, late) = (MIDNIGHT + 4 * SECONDS_PER_HOUR, MIDNIGHT + 5 * SECONDS_PER_HOUR);
    let (a, b) = (CohortWindow::trailing(30, early), CohortWindow::trailing(30, late));
    assert_ne!(a, b, "a trailing window SLIDES with the clock — two firings, two commit keys");
    assert!(overlap(&a, &b), "…and those two keys share all but one hour of their tape");

    let (ga, gb) = (windows(early, 1), windows(late, 1));
    assert_eq!(ga, gb, "the grid answers the same thing at both clocks");
}

#[test]
fn no_two_windows_of_one_firing_overlap_at_any_look_back() {
    for catch_up in 1..=MAX_CATCH_UP {
        let w = windows(MIDNIGHT + 7 * SECONDS_PER_HOUR, catch_up);
        assert_eq!(w.len(), catch_up as usize);
        for i in 0..w.len() {
            for j in (i + 1)..w.len() {
                assert!(
                    !overlap(&w[i], &w[j]),
                    "catch_up={catch_up}: windows {i} and {j} share an hour ({w:?})"
                );
            }
        }
    }
}

#[test]
fn the_look_back_comes_back_oldest_first_and_ends_on_the_newest_complete_day() {
    let w = windows(MIDNIGHT + 9 * SECONDS_PER_HOUR, 3);
    assert_eq!(w[0].start_secs, MIDNIGHT - 3 * SECONDS_PER_DAY);
    assert_eq!(w[1].start_secs, MIDNIGHT - 2 * SECONDS_PER_DAY);
    assert_eq!(w[2].start_secs, MIDNIGHT - SECONDS_PER_DAY);
    assert!(w.windows(2).all(|p| p[0].start_secs < p[1].start_secs), "oldest first");
}

#[test]
fn a_look_back_of_zero_or_past_the_ceiling_is_refused_rather_than_quietly_collecting_nothing() {
    let zero = scheduled_windows(MIDNIGHT, 0).unwrap_err().to_string();
    assert!(zero.contains("at least 1"), "{zero}");
    let over = scheduled_windows(MIDNIGHT, MAX_CATCH_UP + 1).unwrap_err().to_string();
    assert!(over.contains(&MAX_CATCH_UP.to_string()), "{over}");
    assert!(scheduled_windows(MIDNIGHT, MAX_CATCH_UP).is_ok(), "the ceiling itself is allowed");
}

/// `div_euclid`, not `/`: a pre-epoch clock must floor DOWN to a day boundary like any other,
/// or the grid stops being a grid on one side of 1970 and windows from the two sides can share
/// an hour.
#[test]
fn the_grid_is_still_day_aligned_before_the_epoch() {
    let w = windows(-1, 1);
    assert_eq!(w[0].start_secs, -2 * SECONDS_PER_DAY, "the day before the one containing -1s");
    assert_eq!(w[0].anchor_secs, -SECONDS_PER_DAY - SECONDS_PER_HOUR);
    assert_eq!(w[0].start_secs.rem_euclid(SECONDS_PER_DAY), 0, "still on a day boundary");
}

// ---- a refill from a day ---------------------------------------------------------------------

/// ⚠ The refill's whole point: from any day, it answers the cells the timer answers for the days
/// both cover, so a refill met by a later firing is the store's own no-op, never a second key.
#[test]
fn a_refill_from_a_day_is_the_timers_own_cells() {
    let now = MIDNIGHT + 5 * SECONDS_PER_HOUR;
    let refill = windows_since(now, MIDNIGHT - 40 * SECONDS_PER_DAY, None).unwrap();
    assert_eq!(refill.len(), 40, "forty whole days, the clock's own day left out");
    assert_eq!(refill[refill.len() - 3..], windows(now, 3)[..], "the last three are the timer's");
    assert!(refill.windows(2).all(|p| p[0].anchor_secs + SECONDS_PER_HOUR == p[1].start_secs));
    // A day inside the first day of the refill names that day; `--until` bounds it inclusively.
    let bounded = windows_since(
        now,
        MIDNIGHT - 10 * SECONDS_PER_DAY + 7,
        Some(MIDNIGHT - 9 * SECONDS_PER_DAY),
    )
    .unwrap();
    assert_eq!(bounded.len(), 2);
    assert_eq!(bounded[0].start_secs, MIDNIGHT - 10 * SECONDS_PER_DAY);
}

#[test]
fn a_refill_never_reaches_the_day_the_clock_is_in_and_never_runs_backwards() {
    let now = MIDNIGHT + 5 * SECONDS_PER_HOUR;
    let today = windows_since(now, MIDNIGHT - SECONDS_PER_DAY, Some(MIDNIGHT)).unwrap_err();
    assert!(today.to_string().contains("--until"), "{today}");
    let backwards =
        windows_since(now, MIDNIGHT - SECONDS_PER_DAY, Some(MIDNIGHT - 3 * SECONDS_PER_DAY))
            .unwrap_err();
    assert!(backwards.to_string().contains("--since"), "{backwards}");
    let empty = windows_since(now, MIDNIGHT, None).unwrap_err();
    assert!(empty.to_string().contains("--since"), "today alone is nothing complete: {empty}");
}

// ---- the ladder word -------------------------------------------------------------------------

#[test]
fn a_ladder_labels_itself_as_the_axis_and_the_grading_a_stored_row_carries() {
    assert_eq!(Ladder { axis: Axis::Pnl, grading: Grading::Unrealized }.label(), "pnl/unrealized");
    assert_eq!(Ladder { axis: Axis::Size, grading: Grading::Realized }.label(), "size/realized");
}

/// The settings row names a ladder by its label, so the parse is the label's inverse over every
/// ladder that reaches the wire, and refuses every other word, the pairs the client refuses included.
#[test]
fn a_ladder_word_parses_back_and_a_pair_that_never_reaches_the_wire_does_not() {
    for axis in [Axis::Size, Axis::Pnl, Axis::Tier] {
        for grading in [Grading::Realized, Grading::Unrealized] {
            let ladder = Ladder { axis, grading };
            let parsed = Ladder::parse(&ladder.label());
            assert_eq!(
                parsed.is_some(),
                check_grading_applies(axis, grading).is_ok(),
                "{ladder:?}"
            );
            assert!(parsed.is_none_or(|p| p == ladder), "{ladder:?}");
        }
    }
    for word in [
        "",
        "size",
        "size/",
        "/realized",
        "SIZE/realized",
        "size/realized/x",
        "pnl/pit",
        "pnl/realized-pit",
    ] {
        assert_eq!(Ladder::parse(word), None, "{word:?}");
    }
}
