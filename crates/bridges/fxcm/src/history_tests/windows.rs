//! A window's ends: the exclusive end, the weeks and years a window needs, the pieces around holes.

use vike_data::{HistoryStore, HistoryStoreMemory, TimestampRange};
use vike_marketdata::interval::BarInterval;

use super::*;

// ── the end of a window is EXCLUSIVE: adjacent windows share no bar ──────────────────────────────────

/// The commit key the shared ingest spends for a whole-window fetch, spelled as
/// `vike-backfill`'s `commit_key` spells it (`{venue}:{symbol}:{interval}:{start}-{end}`, over the
/// REQUEST's own bounds). That function is `pub(crate)` there, so this is a second spelling of it, here
/// only to model what the store does with the rows this source returns.
fn window_key(interval: &str, start_ms: i64, end_ms: i64) -> String {
    format!("fxcm:EURUSD:{interval}:{start_ms}-{end_ms}")
}

/// Fetch `[start_ms, end_ms)` of EURUSD through the fake archive `files` and append it to `store` under
/// the window's commit key, as the datahub's ingest does. Returns the rows written (0 when the key was
/// already spent) and the bars fetched.
fn store_window(
    store: &HistoryStoreMemory,
    files: &[(String, &[u8])],
    interval: &str,
    (start_ms, end_ms): (i64, i64),
    floor: Option<WeekFloor>,
) -> (usize, Vec<Bar>) {
    let mut wire = FakeWire::with(files);
    let bars = fetch_with(&mut wire, ARCHIVE, "EURUSD", interval, (start_ms, end_ms), LATER, floor)
        .unwrap();
    let key = window_key(interval, start_ms, end_ms);
    let bar = BarInterval::from_word(interval).expect("an interval word");
    let written = store.append_bars(FXCM, "EURUSD", bar, &bars, Some(&key)).unwrap();
    (written, bars)
}

fn stored_timestamp(store: &HistoryStoreMemory, interval: &str) -> Vec<i64> {
    let bar = BarInterval::from_word(interval).expect("an interval word");
    let bars = store.load_bars(FXCM, "EURUSD", bar, TimestampRange::all()).unwrap();
    bars.iter().map(|b| b.timestamp).collect()
}

/// **`--to` is EXCLUSIVE: the monthly windows `--to 2024-05-01` and `--from 2024-05-01` store the 00:00 bar
/// once.** Both ends used to be inclusive, so the bar stamped exactly at the end was in both windows and,
/// the store dedupping by commit key and never by row, was stored twice (the first window of the real week
/// `H1/EURUSD/2024/18` ended with Wednesday 2024-05-01 00:00 and the second began with it). Now the first
/// window stops one bar short, the second starts at the bar, the two together are the one window, the bar
/// at `--from` is still there, a window of one bar step is that bar, and repeating a window writes nothing
/// (the key is the request's `{start}-{end}`, unchanged, so a window stored before this change is still
/// a no-op when repeated).
#[test]
fn adjacent_1h_windows_store_the_boundary_bar_once() {
    let files = [(weekly_url("H1", "EURUSD", 2024, 18), H1_2024_18)];
    let store = HistoryStoreMemory::new();
    let boundary = at(2024, 5, 1, 0, 0);
    let (first_open, week_end) = (at(2024, 4, 28, 21, 0), at(2024, 5, 4, 0, 0));

    let (rows_a, a) = store_window(&store, &files, "1h", (at(2024, 4, 28, 0, 0), boundary), None);
    let (rows_b, b) = store_window(&store, &files, "1h", (boundary, week_end), None);
    assert_eq!(
        (rows_a, rows_b),
        (51, 69),
        "Sunday 21:00 to Tuesday 23:00, then Wednesday 00:00 on"
    );
    assert_eq!(
        a.last().map(|x| x.timestamp),
        Some(boundary - MS_PER_HOUR),
        "the first window stops a bar short"
    );
    assert_eq!(b.first().map(|x| x.timestamp), Some(boundary), "the second starts AT the bar");
    let ts = stored_timestamp(&store, "1h");
    assert_eq!(ts.len(), 120, "the whole real week, no bar twice");
    assert!(ts.windows(2).all(|w| w[0] < w[1]), "strictly increasing: no duplicate timestamp");
    assert_eq!(ts.iter().filter(|t| **t == boundary).count(), 1);
    // ...and the two windows are exactly the one window over the same days.
    let mut wire = FakeWire::with(&files);
    let whole = fetch_over(&mut wire, "EURUSD", "1h", at(2024, 4, 28, 0, 0), week_end).unwrap();
    assert_eq!(whole.iter().map(|x| x.timestamp).collect::<Vec<_>>(), ts);

    // The bar at `--from` is included, even when `--from` is the file's very first row.
    let (_, from_first) =
        store_window(&HistoryStoreMemory::new(), &files, "1h", (first_open, boundary), None);
    assert_eq!(from_first.first().map(|x| x.timestamp), Some(first_open));
    // A window of exactly one bar step is that bar (and not the next one).
    let (_, one) = store_window(
        &HistoryStoreMemory::new(),
        &files,
        "1h",
        (boundary, boundary + MS_PER_HOUR),
        None,
    );
    assert_eq!(one.iter().map(|x| x.timestamp).collect::<Vec<_>>(), [boundary]);
    // A window of ONE millisecond starting on a bar is the bar; one ending on it is the bar before.
    let (_, tick) =
        store_window(&HistoryStoreMemory::new(), &files, "1h", (boundary, boundary + 1), None);
    assert_eq!(tick.iter().map(|x| x.timestamp).collect::<Vec<_>>(), [boundary]);
    let (_, before) = store_window(
        &HistoryStoreMemory::new(),
        &files,
        "1h",
        (boundary - MS_PER_HOUR, boundary),
        None,
    );
    assert_eq!(before.iter().map(|x| x.timestamp).collect::<Vec<_>>(), [boundary - MS_PER_HOUR]);

    // Repeating a window writes nothing: same key, same rows, no second copy.
    let (again_a, _) = store_window(&store, &files, "1h", (at(2024, 4, 28, 0, 0), boundary), None);
    let (again_b, _) = store_window(&store, &files, "1h", (boundary, week_end), None);
    assert_eq!((again_a, again_b), (0, 0));
    assert_eq!(stored_timestamp(&store, "1h"), ts);
}

/// The same for `1m`, on the real excerpt of `m1/EURUSD/2025/10` (the first 360 rows of the week of
/// Monday 3 March 2025, Sunday 22:00 UTC on): split at an arbitrary row, the two windows are the whole
/// file, the row at the split is in the second only, and the first row stays in the first.
#[test]
fn adjacent_1m_windows_store_the_boundary_bar_once() {
    let files = [(weekly_url("m1", "EURUSD", 2025, 10), M1_2025_10)];
    let rows = parsed(M1_2025_10, Grain::M1);
    let (first, split, end) = (rows[0].timestamp, rows[180].timestamp, at(2025, 3, 3, 12, 0));
    assert_eq!(first, at(2025, 3, 2, 22, 0));
    let store = HistoryStoreMemory::new();

    let (rows_a, a) = store_window(&store, &files, "1m", (first, split), Some(EXCERPT));
    let (rows_b, b) = store_window(&store, &files, "1m", (split, end), Some(EXCERPT));
    assert_eq!((rows_a, rows_b), (180, 180));
    assert_eq!(a.first().map(|x| x.timestamp), Some(first), "the bar at `--from` is included");
    assert!(
        a.last().is_some_and(|x| x.timestamp < split),
        "the first window stops before the split"
    );
    assert_eq!(b.first().map(|x| x.timestamp), Some(split), "the second window starts at it");
    let ts = stored_timestamp(&store, "1m");
    assert_eq!(
        ts,
        rows.iter().map(|x| x.timestamp).collect::<Vec<_>>(),
        "the 360 rows of the file, once each"
    );

    // A window of exactly one bar step, `[t, t + 60 s)`, is the bar at `t`.
    let (_, one) = store_window(
        &HistoryStoreMemory::new(),
        &files,
        "1m",
        (split, split + 60_000),
        Some(EXCERPT),
    );
    assert_eq!(one.iter().map(|x| x.timestamp).collect::<Vec<_>>(), [split]);
    // Repeating either window writes nothing.
    assert_eq!(store_window(&store, &files, "1m", (first, split), Some(EXCERPT)).0, 0);
    assert_eq!(store_window(&store, &files, "1m", (split, end), Some(EXCERPT)).0, 0);
    assert_eq!(stored_timestamp(&store, "1m"), ts);
}

/// `1d`: a bar stamped 21:00/22:00 UTC is never at a midnight, so month windows never met this; a `--to`
/// that lands exactly ON a stamp follows the same rule (the real 2020 file has a bar at 2020-07-14 21:00).
#[test]
fn a_1d_window_ending_on_a_stamp_excludes_it_and_the_next_one_starts_with_it() {
    let url = format!("{ARCHIVE}/D1/EURUSD/2020.csv.gz");
    let files = [(url, D1_2020)];
    let stamp = at(2020, 7, 14, 21, 0);
    let store = HistoryStoreMemory::new();
    let (_, a) = store_window(&store, &files, "1d", (at(2020, 7, 1, 0, 0), stamp), None);
    let (_, b) = store_window(&store, &files, "1d", (stamp, at(2020, 7, 16, 0, 0)), None);
    assert!(
        a.last().is_some_and(|x| x.timestamp < stamp),
        "the window stops before the stamp it ends on"
    );
    assert_eq!(b.first().map(|x| x.timestamp), Some(stamp));
    let ts = stored_timestamp(&store, "1d");
    assert!(ts.windows(2).all(|w| w[0] < w[1]) && ts.iter().filter(|t| **t == stamp).count() == 1);
    // A midnight end (what `--to 2020-07-15` is) changes nothing: no stamp sits there.
    let mut wire = FakeWire::with(&files);
    let by_date =
        fetch_over(&mut wire, "EURUSD", "1d", at(2020, 7, 1, 0, 0), at(2020, 7, 16, 0, 0));
    assert_eq!(by_date.unwrap().iter().map(|x| x.timestamp).collect::<Vec<_>>(), ts);
}

/// **A window ending exactly at the Sunday open asks for no week beyond the one it ends in** — winter
/// (22:00 UTC) and summer (21:00) — and a window ending at Monday 00:00 still asks for the week whose
/// Sunday evening it ends in. A fake archive that holds only the earlier week answers the first two; the
/// third needs the later one. One millisecond past the open asks for it (`the_weeks_a_window_needs`).
#[test]
fn a_window_ending_at_the_sunday_open_does_not_ask_for_the_week_that_opens_there() {
    let week = |open: i64, close: i64| synthetic_week(open, close, 5 * 60_000);
    // Winter: the week of Monday 24 February 2025 is `2025/9`; Sunday 2 March opens 22:00 UTC.
    let winter = week(at(2025, 2, 23, 22, 0), at(2025, 2, 28, 21, 55));
    let files = [(weekly_url("m1", "EURUSD", 2025, 9), winter.as_slice())];
    let mut wire = FakeWire::with(&files);
    let bars = fetch_over(&mut wire, "EURUSD", "1m", at(2025, 2, 24, 0, 0), at(2025, 3, 2, 22, 0))
        .unwrap();
    assert_eq!(wire.asked, [weekly_url("m1", "EURUSD", 2025, 9)], "no `2025/10`");
    assert_eq!(bars.last().map(|b| b.timestamp), Some(at(2025, 2, 28, 21, 55)));
    // Summer: the week of Monday 7 July 2025 is `2025/28`; Sunday 13 July opens 21:00 UTC.
    let summer = week(at(2025, 7, 6, 21, 0), at(2025, 7, 11, 20, 55));
    let files = [(weekly_url("m1", "EURUSD", 2025, 28), summer.as_slice())];
    let mut wire = FakeWire::with(&files);
    fetch_over(&mut wire, "EURUSD", "1m", at(2025, 7, 7, 0, 0), at(2025, 7, 13, 21, 0)).unwrap();
    assert_eq!(wire.asked, [weekly_url("m1", "EURUSD", 2025, 28)], "no `2025/29`");
    // Monday 00:00: the Sunday evening of that week is inside the window, so its file is asked (and
    // holds the Sunday rows, which are kept). Here the later week is missing, so it is a hole.
    let mut wire = FakeWire::with(&files);
    let err = fetch_over(&mut wire, "EURUSD", "1m", at(2025, 7, 7, 0, 0), at(2025, 7, 14, 0, 0))
        .unwrap_err();
    assert!(holes(&err).1.contains("Monday 2025-07-14"), "{err}");
}

// ── which files a window needs: both ends are judged by the open and the close ───────────────────

#[test]
fn the_weeks_a_window_needs() {
    let (mon_3, mon_10) = (day(2025, 3, 3), day(2025, 3, 10));
    let weeks = |from, to| weeks_covering(from, to);
    // One minute on a Monday: that week. Sunday 22:00 UTC (the winter open): the week that opens then.
    assert_eq!(weeks(at(2025, 3, 3, 12, 0), at(2025, 3, 3, 12, 1)), Some((mon_3, mon_3)));
    assert_eq!(weeks(at(2025, 3, 2, 22, 0), at(2025, 3, 2, 22, 1)), Some((mon_3, mon_3)));
    // A START inside the closed window begins at the next open: Saturday, and Friday after the close.
    assert_eq!(weeks(at(2025, 3, 8, 0, 0), at(2025, 3, 11, 0, 0)), Some((mon_10, mon_10)));
    assert_eq!(weeks(at(2025, 3, 7, 22, 0), at(2025, 3, 11, 0, 0)), Some((mon_10, mon_10)));
    // ...and a Sunday START before the open already is the next week's.
    assert_eq!(weeks(at(2025, 3, 9, 0, 0), at(2025, 3, 11, 0, 0)), Some((mon_10, mon_10)));
    // An END inside the closed window ends at the week before: Saturday, Friday after the close, and
    // a Sunday before the open, which is what the open's own hour decides (summer 21:00, winter 22:00).
    assert_eq!(weeks(at(2025, 3, 3, 0, 0), at(2025, 3, 8, 23, 59)), Some((mon_3, mon_3)));
    assert_eq!(weeks(at(2025, 3, 3, 0, 0), at(2025, 3, 7, 22, 0)), Some((mon_3, mon_3)));
    assert_eq!(weeks(at(2025, 3, 3, 0, 0), at(2025, 3, 9, 0, 0)), Some((mon_3, mon_3)));
    assert_eq!(weeks(at(2025, 3, 3, 0, 0), at(2025, 3, 9, 20, 59)), Some((mon_3, mon_3)));
    // The end is EXCLUSIVE: ending exactly at the open (21:00 on this switch Sunday) asks for no more than
    // the week before, and a minute later asks for the week that opened.
    assert_eq!(weeks(at(2025, 3, 3, 0, 0), at(2025, 3, 9, 21, 0)), Some((mon_3, mon_3)));
    assert_eq!(weeks(at(2025, 3, 3, 0, 0), at(2025, 3, 9, 21, 1)), Some((mon_3, mon_10)));
    // The same edge in winter (open 22:00) and in summer (21:00), and the Monday 00:00 edge, which still
    // ends in the Sunday evening of the week it names.
    let (feb_24, jul_7, jul_14) = (day(2025, 2, 24), day(2025, 7, 7), day(2025, 7, 14));
    assert_eq!(weeks(at(2025, 2, 24, 0, 0), at(2025, 3, 2, 22, 0)), Some((feb_24, feb_24)));
    assert_eq!(weeks(at(2025, 2, 24, 0, 0), at(2025, 3, 2, 22, 1)), Some((feb_24, mon_3)));
    assert_eq!(weeks(at(2025, 7, 7, 0, 0), at(2025, 7, 13, 21, 0)), Some((jul_7, jul_7)));
    assert_eq!(weeks(at(2025, 7, 7, 0, 0), at(2025, 7, 13, 21, 1)), Some((jul_7, jul_14)));
    assert_eq!(weeks(at(2025, 3, 2, 12, 0), at(2025, 3, 3, 0, 0)), Some((mon_3, mon_3)));
    assert_eq!(weeks(at(2025, 7, 13, 12, 0), at(2025, 7, 14, 0, 0)), Some((jul_14, jul_14)));
    // A window wholly inside the closed window needs no week at all.
    assert_eq!(weeks(at(2025, 3, 8, 0, 0), at(2025, 3, 8, 23, 59)), None);
    assert_eq!(weeks(at(2025, 3, 7, 23, 0), at(2025, 3, 9, 20, 59)), None);
    // Friday 21:00 to the Sunday evening after the open: both weeks.
    assert_eq!(weeks(at(2025, 3, 7, 21, 0), at(2025, 3, 9, 22, 0)), Some((mon_3, mon_10)));
    assert_eq!(trading_monday(at(2025, 3, 2, 22, 0)), mon_3);
    assert_eq!(trading_monday(at(2025, 3, 7, 21, 58)), mon_3);
}

/// **A window that ends on a Sunday before the open does not ask for the next week.** The reviewer's
/// input `--from 2026-10-04 --to 2026-10-18` (a Sunday, midnight) on Tuesday 2026-10-20 used to demand
/// the unpublished week of Monday 2026-10-19 — Sunday maps to the NEXT Monday though that week's first
/// row is Sunday 21:00 — and failed whole. Only the two weeks it holds are asked. (The files are the
/// real `2026/40` and `2026/41` excerpts; the number-then-date walk is `a_shifted_year...` above.)
#[test]
fn a_window_ending_on_a_sunday_before_the_open_does_not_ask_for_the_next_week() {
    let mut wire = FakeWire::with(&[
        (weekly_url("m1", "EURUSD", 2026, 40), M1_2026_40),
        (weekly_url("m1", "EURUSD", 2026, 41), M1_2026_41),
    ]);
    let tuesday = at(2026, 10, 20, 12, 0);
    let bars = fetch_with(
        &mut wire,
        ARCHIVE,
        "EURUSD",
        "1m",
        (at(2026, 10, 4, 0, 0), at(2026, 10, 18, 0, 0)),
        tuesday,
        Some(EXCERPT),
    )
    .unwrap();
    assert_eq!(bars.len(), 720);
    assert_eq!(
        wire.asked,
        [weekly_url("m1", "EURUSD", 2026, 41), weekly_url("m1", "EURUSD", 2026, 40)],
        "no candidate of the week of Monday 2026-10-19 (`2026/42`, `/43`) was asked"
    );
}

/// **A `1d` window ending at midnight of New Year does not ask for the new year's file.** A `1d` stamp
/// is 21:00 or 22:00 UTC of its day, so `--to 2021-01-01` holds no stamp of 2021 and needs `D1/2020`
/// alone (it used to ask `D1/2021` too, and `--to 2022-01-01` asked `D1/2022`, which does not exist).
/// A window that runs on past 21:00 on New Year's Day can hold the first stamp of the year, and asks (the
/// end is exclusive, so one that ends AT 21:00 holds nothing of the year and does not).
#[test]
fn a_1d_window_ending_at_new_year_does_not_ask_for_the_new_years_file() {
    let url = format!("{ARCHIVE}/D1/EURUSD/2020.csv.gz");
    let mut wire = FakeWire::with(&[(url.clone(), D1_2020)]);
    let bars =
        fetch_over(&mut wire, "EURUSD", "1d", at(2020, 1, 1, 0, 0), at(2021, 1, 1, 0, 0)).unwrap();
    assert_eq!((wire.asked.as_slice(), bars.len()), ([url.clone()].as_slice(), 260));

    let mut wire = FakeWire::with(&[(url.clone(), D1_2020)]);
    let bars =
        fetch_over(&mut wire, "EURUSD", "1d", at(2020, 1, 1, 0, 0), at(2021, 1, 1, 21, 0)).unwrap();
    assert_eq!((wire.asked.as_slice(), bars.len()), ([url.clone()].as_slice(), 260));

    let mut wire = FakeWire::with(&[(url, D1_2020)]);
    let err = fetch_over(&mut wire, "EURUSD", "1d", at(2020, 1, 1, 0, 0), at(2021, 1, 1, 21, 1))
        .unwrap_err();
    assert!(holes(&err).1.contains("D1/EURUSD/2021.csv.gz"), "{err}");
    assert_eq!(wire.asked.len(), 2, "2020, then 2021");
}

/// **Every hole in ONE error, and the pieces it prints are fetchable.** A window over five weeks with
/// the weeks of Monday 10 and Monday 24 March 2025 missing: the walk goes on past the first hole, names
/// both, and prints the three pieces the archive does hold as `--from`/`--to` dates. Each piece is then
/// fetched through the same archive and succeeds — the advice is true (the earlier piece ends on the
/// Saturday, a Sunday before the open would do as well, the later one starts on the Sunday before its
/// Monday or on the Saturday before that).
#[test]
fn every_hole_is_listed_once_and_the_pieces_it_prints_can_be_fetched() {
    let week = |open: i64, close: i64| synthetic_week(open, close, 5 * 60_000);
    let (w10, w12, w14) = (
        week(at(2025, 3, 2, 22, 0), at(2025, 3, 7, 21, 55)),
        week(at(2025, 3, 16, 21, 0), at(2025, 3, 21, 20, 55)),
        week(at(2025, 3, 30, 21, 0), at(2025, 4, 4, 20, 55)),
    );
    let files = [
        (weekly_url("m1", "EURUSD", 2025, 10), w10.as_slice()),
        (weekly_url("m1", "EURUSD", 2025, 12), w12.as_slice()),
        (weekly_url("m1", "EURUSD", 2025, 14), w14.as_slice()),
    ];
    let mut wire = FakeWire::with(&files);
    let err = fetch_over(&mut wire, "EURUSD", "1m", at(2025, 3, 2, 0, 0), at(2025, 4, 5, 0, 0))
        .unwrap_err();
    let (count, listed, _, printed) = holes(&err);
    assert_eq!(count, 2, "{err}");
    assert!(listed.contains("Monday 2025-03-10") && listed.contains("Monday 2025-03-24"), "{err}");
    let pieces = pieces_in(printed);
    assert_eq!(
        pieces,
        [
            (at(2025, 3, 2, 0, 0), at(2025, 3, 8, 0, 0)),
            (at(2025, 3, 16, 0, 0), at(2025, 3, 22, 0, 0)),
            (at(2025, 3, 30, 0, 0), at(2025, 4, 5, 0, 0)),
        ],
        "{err}"
    );
    for (from, to) in pieces {
        let mut wire = FakeWire::with(&files);
        let bars = fetch_over(&mut wire, "EURUSD", "1m", from, to)
            .unwrap_or_else(|e| panic!("the printed piece {from}..{to} failed: {e}"));
        assert!(bars.len() > 1000 && bars.iter().all(|b| (from..=to).contains(&b.timestamp)));
    }
    // Other ways round the first hole: end on the Sunday before the open, start on the Saturday.
    let mut wire = FakeWire::with(&files);
    assert!(
        fetch_over(&mut wire, "EURUSD", "1m", at(2025, 3, 2, 0, 0), at(2025, 3, 9, 0, 0)).is_ok()
    );
    let mut wire = FakeWire::with(&files);
    assert!(
        fetch_over(&mut wire, "EURUSD", "1m", at(2025, 3, 15, 0, 0), at(2025, 3, 22, 0, 0)).is_ok()
    );
}

/// **The pieces keep the window's own ends.** The printed `--from`/`--to` read a UTC midnight as a date
/// and anything else as epoch milliseconds, because `vike-trader data history fetch` takes both: a window that
/// ends Friday 15:00 used to print `--to <Friday>`, which is Friday 00:00 and drops the session, and one
/// that ends Sunday 21:30 printed Sunday 00:00 and lost its last week. Here both windows are re-fetched
/// as printed and the last bar is the window's own last row.
#[test]
fn the_pieces_keep_the_windows_own_ends_when_they_are_not_midnights() {
    let week = |open: i64, close: i64| synthetic_week(open, close, 5 * 60_000);
    let (w10, w12, w14, w15) = (
        week(at(2025, 3, 2, 22, 0), at(2025, 3, 7, 21, 55)),
        week(at(2025, 3, 16, 21, 0), at(2025, 3, 21, 20, 55)),
        week(at(2025, 3, 30, 21, 0), at(2025, 4, 4, 20, 55)),
        week(at(2025, 4, 6, 21, 0), at(2025, 4, 11, 20, 55)),
    );
    let files = [
        (weekly_url("m1", "EURUSD", 2025, 10), w10.as_slice()),
        (weekly_url("m1", "EURUSD", 2025, 12), w12.as_slice()),
        (weekly_url("m1", "EURUSD", 2025, 14), w14.as_slice()),
        (weekly_url("m1", "EURUSD", 2025, 15), w15.as_slice()),
    ];
    let start = at(2025, 3, 2, 22, 0); // the winter open: not a midnight either
    for end in [at(2025, 4, 4, 15, 0), at(2025, 4, 6, 21, 30)] {
        let mut wire = FakeWire::with(&files);
        let err = fetch_over(&mut wire, "EURUSD", "1m", start, end).unwrap_err();
        let (count, _, _, printed) = holes(&err);
        assert_eq!(count, 2, "{err}");
        // Written out, not rounded: the milliseconds appear, the midnights stay dates.
        assert!(printed.contains(&format!("--from {start} --to 2025-03-08")), "{err}");
        assert!(printed.contains("--from 2025-03-16 --to 2025-03-22"), "{err}");
        assert!(printed.contains(&format!("--from 2025-03-30 --to {end}")), "{err}");
        let pieces = pieces_in(printed);
        assert_eq!(pieces.len(), 3, "{err}");
        assert_eq!((pieces[0].0, pieces[2].1), (start, end), "{err}");
        for (from, to) in pieces {
            let mut wire = FakeWire::with(&files);
            let bars = fetch_over(&mut wire, "EURUSD", "1m", from, to)
                .unwrap_or_else(|e| panic!("the printed piece {from}..{to} failed: {e}"));
            assert!(!bars.is_empty() && bars.iter().all(|b| (from..to).contains(&b.timestamp)));
        }
        // The last piece reaches the window's own last row (the file has a row every five minutes, and the
        // end is exclusive: Friday 14:55, or Sunday 21:25 into the next week) — the rows the rounded
        // `--to` would have cut.
        let mut wire = FakeWire::with(&files);
        let last = fetch_over(&mut wire, "EURUSD", "1m", at(2025, 3, 30, 0, 0), end).unwrap();
        assert_eq!(last.last().map(|b| b.timestamp), Some(end - 5 * 60_000));
    }
}

/// The holes of a `1d` window are listed together too, with the years between them as pieces.
#[test]
fn the_missing_years_of_a_1d_window_are_listed_together() {
    let url = format!("{ARCHIVE}/D1/EURUSD/2020.csv.gz");
    let mut wire = FakeWire::with(&[(url, D1_2020)]);
    let err = fetch_over(&mut wire, "EURUSD", "1d", at(2019, 6, 1, 0, 0), at(2022, 1, 1, 0, 0))
        .unwrap_err();
    let (count, listed, _, pieces) = holes(&err);
    assert_eq!(count, 2, "2019 and 2021: {err}");
    assert!(
        listed.contains("year 2019")
            && listed.contains("year 2021")
            && !listed.contains("year 2022")
    );
    assert_eq!(pieces_in(pieces), [(at(2020, 1, 1, 0, 0), at(2021, 1, 1, 0, 0))], "{err}");
}
