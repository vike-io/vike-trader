//! Which file holds which week: the irregular week number, and what makes a file a week.

use std::assert_matches;

use crate::history::week_walk::{iso_week_of, week_candidates, weeks_in_iso_year};

use super::*;

// ── trap (a): the week number in the URL ───────────────────────────────────────────────────────

#[test]
fn iso_weeks_of_known_mondays() {
    assert_eq!(iso_week_of(day(2020, 1, 6)), (2020, 2));
    assert_eq!(iso_week_of(day(2021, 1, 4)), (2021, 1));
    assert_eq!(iso_week_of(day(2024, 12, 30)), (2025, 1));
    assert_eq!(iso_week_of(day(2025, 3, 3)), (2025, 10));
    assert_eq!(iso_week_of(day(2026, 10, 12)), (2026, 42));
    assert_eq!(iso_week_of(day(2020, 12, 28)), (2020, 53));
    assert_eq!((weeks_in_iso_year(2025), weeks_in_iso_year(2026)), (52, 53));
}

/// The candidates are the ISO week and its neighbours, the last good offset first, and a number
/// outside the ISO year wraps into the neighbouring one as the calendar does.
#[test]
fn candidates_surround_the_iso_week_and_wrap_at_the_year_edge() {
    let c = |y, m, d, first| week_candidates(day(y, m, d), first);
    assert_eq!(c(2025, 3, 3, 0), [(2025, 10, Some(0)), (2025, 9, Some(-1)), (2025, 11, Some(1))]);
    assert_eq!(
        c(2026, 10, 12, -1),
        [(2026, 41, Some(-1)), (2026, 42, Some(0)), (2026, 43, Some(1))]
    );
    // 2020 has 53 weeks, and its week 53 has no successor in 2020.
    assert_eq!(c(2020, 12, 28, 0), [(2020, 53, Some(0)), (2020, 52, Some(-1)), (2021, 1, Some(1))]);
    // ISO week 1 of 2021 opens on Sunday 3 January 2021: no week 0, so the one below is 2020's last.
    assert_eq!(c(2021, 1, 4, 0), [(2021, 1, Some(0)), (2020, 53, Some(-1)), (2021, 2, Some(1))]);
}

/// **The year-edge week is filed under the OLD year as number 53**, and that candidate comes FIRST
/// (and moves no memo). Monday 29 December 2025 is ISO week 1 of 2026 and its Sunday open is in 2025:
/// the archive's `2025/53`. Monday 30 December 2019 is the README's `2020/1` — which answers 404 —
/// and is really `2019/53`. Monday 1 January 2024 is `2023/53`.
#[test]
fn the_year_edge_week_is_filed_under_the_old_year() {
    let c = |y, m, d| week_candidates(day(y, m, d), 0);
    assert_eq!(
        c(2025, 12, 29),
        [(2025, 53, None), (2026, 1, Some(0)), (2025, 52, Some(-1)), (2026, 2, Some(1))]
    );
    assert_eq!(c(2019, 12, 30)[0], (2019, 53, None));
    assert_eq!(c(2019, 12, 30)[1], (2020, 1, Some(0)), "the README's example is the SECOND guess");
    assert_eq!(c(2024, 1, 1)[0], (2023, 53, None));
    // A Monday that is ISO week 1 with its Sunday in the same year has no such candidate.
    assert_eq!(c(2023, 1, 2)[0], (2023, 1, Some(0)));
    assert_eq!(c(2021, 1, 4)[0], (2021, 1, Some(0)));
}

/// Numbering that follows the ISO week of the Monday (the 2020..2025 regime): one request per
/// week, and the rows of both weeks come back in order.
#[test]
fn two_weeks_in_the_iso_regime_cost_two_requests() {
    let mut wire = FakeWire::with(&[
        (weekly_url("m1", "EURUSD", 2025, 10), M1_2025_10),
        (weekly_url("m1", "EURUSD", 2025, 11), M1_2025_11),
    ]);
    // (The second excerpt's last row is Monday 03:09; the end is exclusive, so the window ends a minute later.)
    let bars =
        fetch_excerpts(&mut wire, "EURUSD", "1m", at(2025, 3, 2, 22, 0), at(2025, 3, 10, 3, 10))
            .unwrap();
    assert_eq!(
        wire.asked,
        [weekly_url("m1", "EURUSD", 2025, 10), weekly_url("m1", "EURUSD", 2025, 11)]
    );
    assert_eq!(bars.len(), 720);
    assert_eq!(bars[0].timestamp, at(2025, 3, 2, 22, 0));
    assert_eq!(bars[360].timestamp, at(2025, 3, 9, 21, 6));
    assert!(bars.windows(2).all(|w| w[0].timestamp < w[1].timestamp));
}

/// **The 2026 regime: the number is one LOWER than the ISO week.** The week of Monday 5 October is
/// ISO week 41, and the file `2026/41` holds the week of 12 October. The walk asks `41` first (the
/// ISO number), READS that file's own dates, finds a different week, caches it under its true
/// Monday and goes on to `40`; the second week then costs no request at all. A source that trusted
/// the number would store the week of 12 October as the week of 5 October.
#[test]
fn a_shifted_year_is_found_by_reading_the_dates_not_the_number() {
    let mut wire = FakeWire::with(&[
        (weekly_url("m1", "EURUSD", 2026, 40), M1_2026_40),
        (weekly_url("m1", "EURUSD", 2026, 41), M1_2026_41),
    ]);
    // (The second excerpt's last row is Monday 03:05; the end is exclusive, so the window ends a minute later.)
    let bars =
        fetch_excerpts(&mut wire, "EURUSD", "1m", at(2026, 10, 4, 21, 0), at(2026, 10, 12, 3, 6))
            .unwrap();
    assert_eq!(
        wire.asked,
        [weekly_url("m1", "EURUSD", 2026, 41), weekly_url("m1", "EURUSD", 2026, 40)],
        "the ISO number first, then the lower one; the second week came from the cache"
    );
    assert_eq!(bars.len(), 720);
    assert_eq!(bars[0].timestamp, at(2026, 10, 4, 21, 3), "the week of 5 October first");
    assert_eq!(bars[360].timestamp, at(2026, 10, 11, 21, 3), "then the week of 12 October");
}

/// The last offset that worked is tried first: a one-week window after a hit costs one request.
#[test]
fn the_offset_that_worked_is_tried_first() {
    let mut wire = FakeWire::with(&[
        (weekly_url("m1", "EURUSD", 2026, 40), M1_2026_40),
        (weekly_url("m1", "EURUSD", 2026, 41), M1_2026_41),
    ]);
    let mut walk = WeekWalk::new(&mut wire, ARCHIVE, Grain::M1, "EURUSD", EXCERPT);
    assert_matches!(walk.week(day(2026, 10, 5)), Ok(Week::Rows(_)));
    assert_eq!(walk.offset, -1);
    assert_eq!(week_candidates(day(2026, 10, 19), walk.offset)[0], (2026, 42, Some(-1)));
}

/// **A year-edge week costs ONE request** because its candidate leads: `2025/53` holds the week of
/// Monday 29 December 2025 (ISO week 1 of 2026), found without the README-style `2026/1` guess.
#[test]
fn the_year_edge_week_is_found_in_one_request_under_the_old_year() {
    let mut wire = FakeWire::with(&[(weekly_url("m1", "EURUSD", 2025, 53), M1_2025_53)]);
    let bars =
        fetch_excerpts(&mut wire, "EURUSD", "1m", at(2025, 12, 28, 22, 0), at(2025, 12, 29, 3, 0))
            .unwrap();
    assert_eq!(wire.asked, [weekly_url("m1", "EURUSD", 2025, 53)]);
    assert_eq!(bars[0].timestamp, at(2025, 12, 28, 22, 54));
    assert!(bars.len() > 200 && bars.iter().all(|b| b.timestamp <= at(2025, 12, 29, 3, 0)));
}

/// **A 200 is not proof of a whole week either.** `2025/26` is a real file of 93 rows (one Friday
/// evening, ending at a Saturday stamp): it is skipped as truncated, the neighbours are asked, and
/// the week is NOT AVAILABLE — not stored as a one-evening week under a spent key.
#[test]
fn a_truncated_week_is_not_available() {
    let mut wire = FakeWire::with(&[(weekly_url("m1", "EURUSD", 2025, 26), M1_2025_26_TRUNCATED)]);
    let err = fetch_over(&mut wire, "EURUSD", "1m", at(2025, 6, 23, 0, 0), at(2025, 6, 27, 22, 0))
        .unwrap_err();
    let (count, listed, _, _) = holes(&err);
    let reason = truncated(M1_2025_26_TRUNCATED, Grain::M1);
    assert_eq!(reason, RefusalFxcmArchiveFile::ShortWeek { rows: 86, hours: 1, min_hours: 72 });
    assert!(
        count == 1 && listed.contains(&reason.to_string()),
        "the kept rows and their span: {err}"
    );
    assert_eq!(wire.asked.len(), 3, "the ISO week and its two neighbours");
    // The same file, parsed, is what it says: it is the fixture, not a bad copy.
    let bars = parsed(M1_2025_26_TRUNCATED, Grain::M1);
    assert_eq!((bars.len(), bars[0].timestamp), (93, at(2025, 6, 27, 19, 33)));
}

/// **A file with no bytes at all is a hole like a header-only week, not a stop.** `H1/EURUSD/2024/51` and
/// `/52` answer 200 with Content-Length 0; the walk used to die on the first with `not a readable gzip text
/// file (unexpected end of file)`, with no list of the other holes and no pieces. Now the week is reported in
/// NOT AVAILABLE, the walk goes on to the week after it, and the pieces it prints can be fetched. A gzip with
/// SOME bytes that is cut short stays an error: that is a damaged transfer, not an empty week.
#[test]
fn a_zero_byte_file_is_a_hole_with_pieces_not_a_stop() {
    // Weeks of Monday 2024-04-29 (the real `2024/18`), 2024-05-06 (zero bytes) and 2024-05-13 (synthetic).
    let w20 = synthetic_week(at(2024, 5, 12, 21, 0), at(2024, 5, 17, 20, 0), MS_PER_HOUR);
    let files = [
        (weekly_url("H1", "EURUSD", 2024, 18), H1_2024_18),
        (weekly_url("H1", "EURUSD", 2024, 19), ZERO_BYTES),
        (weekly_url("H1", "EURUSD", 2024, 20), w20.as_slice()),
    ];
    let mut wire = FakeWire::with(&files);
    let err = fetch_over(&mut wire, "EURUSD", "1h", at(2024, 4, 28, 0, 0), at(2024, 5, 18, 0, 0))
        .unwrap_err();
    let (count, listed, _, printed) = holes(&err);
    assert!(count == 1 && listed.contains("Monday 2024-05-06"), "{err}");
    let empty = Attempt {
        url: weekly_url("H1", "EURUSD", 2024, 19),
        answer: Answer::Unusable(RefusalFxcmArchiveFile::NoRowsKept),
    };
    assert!(listed.contains(&empty.to_string()), "{err}");
    let pieces = pieces_in(printed);
    assert_eq!(
        pieces,
        [
            (at(2024, 4, 28, 0, 0), at(2024, 5, 4, 0, 0)),
            (at(2024, 5, 12, 0, 0), at(2024, 5, 18, 0, 0)),
        ],
        "the walk went on past the empty file: {err}"
    );
    for (from, to) in pieces {
        let mut wire = FakeWire::with(&files);
        let bars = fetch_over(&mut wire, "EURUSD", "1h", from, to)
            .unwrap_or_else(|e| panic!("the printed piece {from}..{to} failed: {e}"));
        assert_eq!(bars.len(), 120, "{from}..{to}");
    }

    // The same for a year of `1d`, and at the decoder.
    let url = format!("{ARCHIVE}/D1/EURUSD/2020.csv.gz");
    let mut wire = FakeWire::with(&[(url, ZERO_BYTES)]);
    let err = fetch_over(&mut wire, "EURUSD", "1d", at(2020, 1, 1, 0, 0), at(2021, 1, 1, 0, 0))
        .unwrap_err();
    let (count, listed, _, _) = holes(&err);
    let none = RefusalFxcmArchiveFile::TruncatedYear { bars: 0 }.to_string();
    assert!(count == 1 && listed.contains("year 2020") && listed.contains(&none), "{err}");
    assert!(decode(ZERO_BYTES, Grain::H1).unwrap().is_empty());
    let cut = decode(&M1_2025_10[..100], Grain::M1).unwrap_err();
    assert!(matches!(cut, RefusalFxcmArchiveFile::NotGzip { .. }), "{cut}");
}

// ── what makes a file a week: its span ──────────────────────────────────────────────────────────

/// **A week is judged by its span, not by a row count measured on two pairs.** Every file here is a
/// full-strength fetch of a synthetic week. A Christmas week that opens Sunday 22:00 and ends Thursday
/// 19:03 with only a row every half hour (a thin pair) passes; so does a thin week of about 150 rows
/// over five days. A short fragment passes no row count: 2,880 rows packed into two days is refused,
/// and so are 50 rows spread over five days (under the very low sanity floor). The real truncated
/// `2025/26` is `a_truncated_week_is_not_available`.
#[test]
fn a_week_is_judged_by_its_span_not_by_how_many_rows_it_has() {
    let minute = 60_000;
    // (what, first row, last row, step, a week?)
    let christmas = (at(2020, 12, 20, 22, 0), at(2020, 12, 24, 19, 3));
    let march = (at(2025, 3, 2, 22, 0), at(2025, 3, 7, 21, 0));
    let fragment = (at(2025, 3, 4, 0, 0), at(2025, 3, 6, 0, 0));
    let cases = [
        ("a Christmas week ending Thursday, a row per half hour", christmas, 30 * minute, true),
        ("a thin pair, about 150 rows over five days", march, 47 * minute, true),
        ("a dense two-day fragment, 2,880 rows", fragment, minute, false),
        ("fifty rows over five days", march, 144 * minute, false),
    ];
    for (what, (first, last), step, is_a_week) in cases {
        let (monday, number, year) = if first < at(2021, 1, 1, 0, 0) {
            (day(2020, 12, 21), 52, 2020)
        } else {
            (day(2025, 3, 3), 10, 2025)
        };
        let file = synthetic_week(first, last, step);
        let mut wire =
            FakeWire::with(&[(weekly_url("m1", "EURUSD", year, number), file.as_slice())]);
        let (from, to) = ((monday - 1) * MS_PER_DAY, (monday + 5) * MS_PER_DAY);
        match (is_a_week, fetch_over(&mut wire, "EURUSD", "1m", from, to)) {
            (true, Ok(bars)) => assert!(bars.len() >= 100, "{what}: {} bars", bars.len()),
            (false, Err(err)) => {
                let (count, listed, _, _) = holes(&err);
                let reason = truncated(&file, Grain::M1);
                assert!(count == 1 && listed.contains(&reason.to_string()), "{what}: {err}");
            }
            (_, other) => panic!("{what}: expected a week = {is_a_week}, got {other:?}"),
        }
    }
}

/// The `1h` floor is the same span with a lower sanity count.
#[test]
fn an_h1_week_must_span_three_days_too() {
    let monday = day(2025, 3, 3);
    let full = synthetic_week(at(2025, 3, 2, 22, 0), at(2025, 3, 7, 21, 0), MS_PER_HOUR);
    let short = synthetic_week(at(2025, 3, 4, 0, 0), at(2025, 3, 5, 12, 0), MS_PER_HOUR);
    for (file, is_a_week) in [(full, true), (short, false)] {
        let mut wire = FakeWire::with(&[(weekly_url("H1", "EURUSD", 2025, 10), file.as_slice())]);
        let (from, to) = ((monday - 1) * MS_PER_DAY, (monday + 5) * MS_PER_DAY);
        let result = fetch_over(&mut wire, "EURUSD", "1h", from, to);
        assert_eq!(result.is_ok(), is_a_week, "{result:?}");
    }
}

/// **A file cut after exactly three days is not a whole week when it claims to be one.** A file whose
/// first kept row is the Sunday open claims a whole week and must reach Thursday 12:00 UTC (the
/// shortest real week measured, a Christmas week, ends Thursday 19:03; none of 321 Sunday-opening files
/// in the map ends earlier). Cut at Wednesday 23:00 it spans three days and an hour and passes the span
/// guard — and fails this. A holiday week that opens on Monday claims nothing and is held to the span
/// alone, so it passes with the same Thursday-morning end. Both directions.
#[test]
fn a_sunday_opening_week_must_reach_thursday_noon_but_a_holiday_week_claims_nothing() {
    let half_hour = 30 * 60_000;
    // (what, first row, last row, monday of the week, url year, url number, a week?)
    let cases = [
        (
            "Sunday open, cut Wednesday 23:00 (three days and an hour)",
            (at(2025, 3, 2, 22, 0), at(2025, 3, 5, 23, 0)),
            false,
        ),
        (
            "Sunday open, ends Thursday 11:30",
            (at(2025, 3, 2, 22, 0), at(2025, 3, 6, 11, 30)),
            false,
        ),
        ("Sunday open, ends Thursday 12:00", (at(2025, 3, 2, 22, 0), at(2025, 3, 6, 12, 0)), true),
        (
            "Sunday open, a Christmas week ending Thursday 19:03",
            (at(2025, 3, 2, 22, 0), at(2025, 3, 6, 19, 3)),
            true,
        ),
    ];
    for (what, (first, last), is_a_week) in cases {
        let file = synthetic_week(first, last, half_hour);
        let mut wire = FakeWire::with(&[(weekly_url("m1", "EURUSD", 2025, 10), file.as_slice())]);
        let (from, to) = (at(2025, 3, 2, 0, 0), at(2025, 3, 8, 0, 0));
        match (is_a_week, fetch_over(&mut wire, "EURUSD", "1m", from, to)) {
            (true, Ok(bars)) => assert!(bars.len() > 100, "{what}: {} bars", bars.len()),
            (false, Err(err)) => {
                let reason = truncated(&file, Grain::M1);
                assert!(
                    matches!(&reason, RefusalFxcmArchiveFile::EndsEarly { end } if end.starts_with("2025-03-0")),
                    "the end is named: {what}: {reason}"
                );
                assert!(holes(&err).1.contains(&reason.to_string()), "{what}: {err}");
            }
            (_, other) => panic!("{what}: expected a week = {is_a_week}, got {other:?}"),
        }
    }
    // A holiday week: a synthetic week shaped like 2023/1, cut short. It opens Monday 2023-01-02 06:09
    // and ends Thursday 08:00 UTC, three days and two hours later. No Sunday open, so no claim to be
    // whole: it is a week.
    let file = synthetic_week(at(2023, 1, 2, 6, 9), at(2023, 1, 5, 8, 0), half_hour);
    let mut wire = FakeWire::with(&[(weekly_url("m1", "EURUSD", 2023, 1), file.as_slice())]);
    let bars = fetch_over(&mut wire, "EURUSD", "1m", at(2023, 1, 1, 0, 0), at(2023, 1, 7, 0, 0))
        .expect("a holiday week that opens on Monday is a week");
    assert!(bars.len() > 100 && bars[0].timestamp == at(2023, 1, 2, 6, 9));
}
