use super::day_owner::{key_head, parse_bounds};
use super::*;
use crate::archive_import::{ArchiveDayClass, DayOwners};
use std::assert_matches;
use vike_marketdata::interval::TimeUnit;

// `whole_buckets` is private, and `crates/vike-backfill/tests/dukascopy_backfill.rs` reaches it only
// through `backfill_quotes_then_bars`, over small positive windows. Two claims its doc makes lie
// outside anything such a window can reach — a pre-1970 stamp rounds like any other, and a window
// at the edge of `i64` answers `None` rather than overflowing — so the helper is pinned directly.

const MINUTE: i64 = 60_000;
const ONE_MINUTE: BarInterval = BarInterval::Time { count: 1, unit: TimeUnit::Minute };

/// The three shapes the lane's integration tests drive, stated on the helper itself: on the grid,
/// an unaligned start, an unaligned end — plus a window that is exactly one bucket.
#[test]
fn the_trim_keeps_exactly_the_whole_buckets() {
    assert_eq!(whole_buckets(0, 119_999, MINUTE), Some((0, 119_999)), "on the grid: untouched");
    assert_eq!(whole_buckets(30_000, 119_999, MINUTE), Some((60_000, 119_999)), "start rounds UP");
    assert_eq!(whole_buckets(0, 90_000, MINUTE), Some((0, 59_999)), "end rounds DOWN");
    assert_eq!(whole_buckets(60_000, 119_999, MINUTE), Some((60_000, 119_999)), "one exact bucket");
}

/// A window holding no whole bucket answers `None` — whether it sits inside one bucket, straddles a
/// boundary without covering either side, or stops one millisecond short of its first bucket's end.
#[test]
fn a_window_holding_no_whole_bucket_answers_none() {
    assert_eq!(whole_buckets(10_000, 50_000, MINUTE), None, "inside one bucket");
    assert_eq!(
        whole_buckets(30_000, 89_999, MINUTE),
        None,
        "across a boundary, whole on neither side"
    );
    assert_eq!(whole_buckets(0, 59_998, MINUTE), None, "one millisecond short of the first bucket");
}

/// ⚠ A pre-1970 stamp rounds the same way as any other, which is why the helper uses `rem_euclid`
/// rather than `%`: `%` takes the SIGN of the dividend. Under `%` the start `-90_000` would round up
/// to `0` rather than `-60_000`, losing the whole `[-60_000, -1]` bucket, and the exclusive end
/// `-30_000` would move up to `0` rather than down to `-60_000`, keeping the partial
/// `[-60_000, -30_001]` one.
#[test]
fn a_pre_1970_window_rounds_like_any_other() {
    assert_eq!(whole_buckets(-90_000, -1, MINUTE), Some((-60_000, -1)));
    assert_eq!(whole_buckets(-120_000, -30_001, MINUTE), Some((-120_000, -60_001)));
}

/// A window at the edge of `i64` answers `None` instead of overflowing: unchecked arithmetic would
/// panic in a debug build and wrap into a nonsense range in a release one.
#[test]
fn a_window_at_the_edge_of_i64_answers_none_instead_of_overflowing() {
    assert_eq!(whole_buckets(i64::MAX - 10, i64::MAX, MINUTE), None, "the start cannot round up");
    assert_eq!(whole_buckets(i64::MIN, i64::MIN + 10, MINUTE), None, "the end cannot round down");
}

// ── the chunk grid ─────────────────────────────────────────────────────────────────────────────
//
// `chunk_len`, `chunk_windows` and `settled` are pinned directly for the reason `whole_buckets` is:
// the lane's integration tests reach them only at `1m`, over small positive windows or well clear
// of the margin's edge, while their docs make claims about other steps, pre-1970 stamps, the edges
// of `i64` and the margin's exact boundary.

/// A chunk is the most whole bars that fit in a UTC day — exactly a day when the step divides one,
/// a little less when it does not — and one bar when a bar is longer than a day.
#[test]
fn a_chunk_is_the_most_whole_bars_that_fit_in_a_day() {
    assert_eq!(chunk_len(MINUTE), MS_PER_DAY, "1m divides a day");
    assert_eq!(chunk_len(MS_PER_DAY), MS_PER_DAY, "1d is one bar");
    assert_eq!(chunk_len(7 * MINUTE), 205 * 7 * MINUTE, "7m does not divide a day: 205 bars fit");
    assert_eq!(chunk_len(2 * MS_PER_DAY), 2 * MS_PER_DAY, "a bar longer than a day is one chunk");
}

/// A window is cut at every chunk edge inside it and nowhere else: a window inside one chunk comes
/// back whole, one reaching a chunk's first millisecond gains a one-millisecond last piece, one
/// crossing two edges comes back in three — and an inverted window is passed through whole, which
/// is what keeps it byte-identical to the one fetch it always made.
#[test]
fn a_window_is_cut_at_every_chunk_edge_inside_it_and_nowhere_else() {
    let cut = |start, end| chunk_windows(start, end, MS_PER_DAY).collect::<Vec<_>>();
    assert_eq!(cut(30_000, 119_999), vec![(30_000, 119_999)], "inside one chunk");
    assert_eq!(cut(0, MS_PER_DAY - 1), vec![(0, MS_PER_DAY - 1)], "exactly one chunk");
    assert_eq!(
        cut(0, MS_PER_DAY),
        vec![(0, MS_PER_DAY - 1), (MS_PER_DAY, MS_PER_DAY)],
        "one millisecond into the next chunk"
    );
    assert_eq!(
        cut(30_000, 2 * MS_PER_DAY + 90_000),
        vec![
            (30_000, MS_PER_DAY - 1),
            (MS_PER_DAY, 2 * MS_PER_DAY - 1),
            (2 * MS_PER_DAY, 2 * MS_PER_DAY + 90_000),
        ],
        "across two edges"
    );
    assert_eq!(cut(119_999, 30_000), vec![(119_999, 30_000)], "an inverted window");
}

/// ⚠ A pre-1970 window is cut like any other, which is why the cut uses `rem_euclid`: `%` takes the
/// SIGN of the dividend, so under it the start `-MS_PER_DAY - 30_000` would sit `-30_000` into its
/// chunk rather than 30 s short of that chunk's end. Its chunk would then seem to end at `-1`, and
/// the window would come back whole — uncut at the `-MS_PER_DAY` edge inside it.
#[test]
fn a_pre_1970_window_is_cut_like_any_other() {
    assert_eq!(
        chunk_windows(-MS_PER_DAY - 30_000, -MS_PER_DAY + 30_000, MS_PER_DAY).collect::<Vec<_>>(),
        vec![(-MS_PER_DAY - 30_000, -MS_PER_DAY - 1), (-MS_PER_DAY, -MS_PER_DAY + 30_000)]
    );
}

/// A chunk takes the shared keys only once its last millisecond is MORE than the publication margin
/// old: at exactly the margin it is still recent, and so is a chunk ending now or later. Pinned
/// here, against a fixed `now`, because the lane itself reads the wall clock — its integration test
/// can only stand well clear of this edge, never on it.
#[test]
fn a_chunk_is_settled_only_once_it_ends_more_than_the_margin_ago() {
    let now = 10 * MS_PER_DAY;
    assert!(settled(now - PUBLICATION_MARGIN_MS - 1, now), "one millisecond past the margin");
    assert!(!settled(now - PUBLICATION_MARGIN_MS, now), "exactly the margin: still recent");
    assert!(!settled(now, now), "ending now");
    assert!(!settled(now + MS_PER_DAY, now), "ending tomorrow");
}

/// A window at the edge of `i64` is cut without overflowing. At the top, the last chunk starting
/// below `i64::MAX` would END past it, so its piece saturates to the window's own end — and the cut
/// stops there rather than stepping to `i64::MAX + 1`. At the bottom, the chunk holding `i64::MIN`
/// STARTS below it, which the cut never computes: it works from each piece's end.
#[test]
fn a_window_at_the_edge_of_i64_is_cut_without_overflowing() {
    let last_edge = i64::MAX - i64::MAX.rem_euclid(MS_PER_DAY);
    assert_eq!(
        chunk_windows(last_edge - 10, i64::MAX, MS_PER_DAY).collect::<Vec<_>>(),
        vec![(last_edge - 10, last_edge - 1), (last_edge, i64::MAX)]
    );
    assert_eq!(
        chunk_windows(i64::MIN, i64::MIN + 10, MS_PER_DAY).collect::<Vec<_>>(),
        vec![(i64::MIN, i64::MIN + 10)]
    );
}

// ── the archive half: the day table, the key grammar, and the HTTP lane's pieces ───────────────
//
// `crates/vike-backfill/tests/dukascopy_backfill/archive.rs` drives these through a real store; the claims
// pinned here are the ones a store-backed test reaches only one row at a time — the table's ORDER,
// a key that does not parse, another symbol's key, the margin's exact edge, and the cut of a chunk
// the archive holds part of.

/// 2024-01-15 00:00 UTC.
const DAY: i64 = 19_737 * MS_PER_DAY;
const DAY_END: i64 = DAY + MS_PER_DAY - 1;
/// Long after [`DAY`], so it is settled unless a test says otherwise.
const LATER: i64 = DAY + 400 * MS_PER_DAY;

fn owners(keys: &[String]) -> DayOwners {
    DayOwners::parse("EURUSD", keys)
}

/// The archive's key is the HTTP lane's shape in a namespace of its own, and the parser reads the
/// three lanes' heads off their formatters — so a template edited in one place is read in one place.
#[test]
fn the_archive_key_has_the_canonical_shape_and_each_head_is_read_off_its_formatter() {
    assert_eq!(
        archive_quote_commit_key("EURUSD", 0, 86_399_999),
        "dukascopy-archive:EURUSD:0-86399999"
    );
    assert_eq!(key_head(quote_commit_key, "EURUSD"), "dukascopy:EURUSD:");
    assert_eq!(key_head(provisional_quote_commit_key, "EURUSD"), "dukascopy-provisional:EURUSD:");
    assert_eq!(key_head(archive_quote_commit_key, "EURUSD"), "dukascopy-archive:EURUSD:");
}

/// Bounds parse on either side of 1970 and refuse anything else — which the table then reads as
/// meeting every day.
#[test]
fn a_keys_bounds_parse_across_1970_and_garbage_parses_to_none() {
    assert_eq!(parse_bounds("1-2"), Some((1, 2)));
    assert_eq!(parse_bounds("-5-10"), Some((-5, 10)));
    assert_eq!(parse_bounds("-10--5"), Some((-10, -5)));
    for garbage in ["", "1", "1-", "-1", "a-b", "1-2-3", "1:2", "*-*"] {
        assert_eq!(parse_bounds(garbage), None, "{garbage:?}");
    }
}

/// THE TABLE'S ORDER, row by row: each row is put beside the row below it that would also apply, and
/// must win — so a recent day is never imported and a held day is never reported as overlapped.
#[test]
fn the_day_table_is_checked_in_order_and_the_first_row_that_applies_decides() {
    let archive = archive_quote_commit_key("EURUSD", DAY, DAY_END);
    let http = quote_commit_key("EURUSD", DAY, DAY_END);
    let provisional = provisional_quote_commit_key("EURUSD", DAY, DAY_END);
    let ragged = quote_commit_key("EURUSD", DAY + 1_000, DAY_END);

    // TOO RECENT beats a held day: a day ending inside the margin is never even looked up.
    let recent_now = DAY_END + PUBLICATION_MARGIN_MS;
    assert_eq!(
        owners(std::slice::from_ref(&archive)).classify(DAY, recent_now),
        ArchiveDayClass::TooRecent
    );
    // ...and the margin's edge is the HTTP lane's own `settled`: one millisecond later it is not.
    assert_eq!(owners(&[]).classify(DAY, recent_now + 1), ArchiveDayClass::Free);
    // HELD by the archive beats HELD by the HTTP lane, and both beat the provisional twin each
    // settled commit pre-spends beside them.
    let both = [archive.clone(), http.clone(), provisional.clone()];
    assert_eq!(owners(&both).classify(DAY, LATER), ArchiveDayClass::HeldByArchive);
    assert_eq!(
        owners(&[http.clone(), provisional.clone()]).classify(DAY, LATER),
        ArchiveDayClass::HeldByHttp
    );
    // HELD by the HTTP lane beats an overlap: its canonical day key plus a ragged edge is held.
    assert_eq!(owners(&[http, ragged.clone()]).classify(DAY, LATER), ArchiveDayClass::HeldByHttp);
    // SUPERSEDE only when the provisional day key is the ONLY key meeting the day...
    assert_eq!(
        owners(std::slice::from_ref(&provisional)).classify(DAY, LATER),
        ArchiveDayClass::Supersede { key: provisional.clone() }
    );
    // ...and OVERLAPPED the moment anything else meets it too.
    assert_eq!(
        owners(&[provisional.clone(), ragged.clone()]).classify(DAY, LATER),
        ArchiveDayClass::Overlapped { keys: vec![provisional, ragged] }
    );
}

/// What MEETS a day and what does not: a millisecond of overlap at either edge meets it; a key ending
/// the millisecond before or starting the millisecond after does not; a provisional window cut other
/// than to the day overlaps rather than supersedes; a key whose bounds do not parse meets EVERY day;
/// and another symbol's or another producer's key owns no day of this series.
#[test]
fn a_day_is_met_by_any_shared_millisecond_and_by_nothing_else() {
    let at_start = quote_commit_key("EURUSD", DAY - 5_000, DAY);
    let at_end = provisional_quote_commit_key("EURUSD", DAY_END, DAY_END + 5_000);
    let before = quote_commit_key("EURUSD", DAY - MS_PER_DAY, DAY - 1);
    let after = archive_quote_commit_key("EURUSD", DAY_END + 1, DAY_END + MS_PER_DAY);
    let other_cut = provisional_quote_commit_key("EURUSD", DAY, DAY + 3_600_000);
    let unparsed = "dukascopy:EURUSD:yesterday".to_string();
    let other_symbol = quote_commit_key("EURUSDX", DAY, DAY_END);
    let other_producer = format!("live-dukascopy-EURUSD-q-{DAY}-{DAY_END}-0");

    for key in [&at_start, &at_end, &other_cut, &unparsed] {
        assert_matches!(
            owners(std::slice::from_ref(key)).classify(DAY, LATER),
            ArchiveDayClass::Overlapped { .. },
            "{key} meets the day"
        );
    }
    for key in [&before, &after, &other_symbol, &other_producer] {
        assert_eq!(
            owners(std::slice::from_ref(key)).classify(DAY, LATER),
            ArchiveDayClass::Free,
            "{key}"
        );
    }
    // An unparsed key meets EVERY day, not just one — the conservative direction.
    let far = DAY + 3_000 * MS_PER_DAY;
    assert_matches!(
        owners(&[unparsed]).classify(far, far + 400 * MS_PER_DAY),
        ArchiveDayClass::Overlapped { .. }
    );
}

/// The UTC days a chunk touches that could carry an archive key: the days it spans, none before 1970
/// (no archive day is), none for an inverted window, and no overflow at the edge of `i64`.
#[test]
fn a_chunk_touches_the_utc_days_it_spans_from_1970_on() {
    assert_eq!(archive_days_touched((DAY + 5, DAY_END)), vec![DAY]);
    assert_eq!(archive_days_touched((DAY - 5, DAY + 5)), vec![DAY - MS_PER_DAY, DAY]);
    assert_eq!(archive_days_touched((DAY_END, DAY)), Vec::<i64>::new(), "inverted");
    assert_eq!(archive_days_touched((-MS_PER_DAY, 5)), vec![0], "nothing before 1970");
    let last = archive_days_touched((i64::MAX - 10, i64::MAX));
    assert!(last.iter().all(|day| day.checked_add(MS_PER_DAY - 1).is_some()), "{last:?}");
}

/// The pieces of a chunk the HTTP lane may still fetch: the whole chunk — inverted included — when
/// the archive holds none of its days, what is left either side of the days it holds, and nothing
/// when it holds them all.
#[test]
fn a_chunk_is_cut_around_the_days_the_archive_holds() {
    let (from, to) = (DAY - 3_600_000, DAY + 3_600_000);
    assert_eq!(unowned_pieces((from, to), &[]), vec![(from, to)], "nothing held: the chunk");
    assert_eq!(unowned_pieces((to, from), &[]), vec![(to, from)], "inverted, untouched");
    assert_eq!(unowned_pieces((from, to), &[DAY]), vec![(from, DAY - 1)], "the second day held");
    assert_eq!(
        unowned_pieces((from, to), &[DAY - MS_PER_DAY]),
        vec![(DAY, to)],
        "the first day held"
    );
    assert_eq!(
        unowned_pieces((from, to), &[DAY - MS_PER_DAY, DAY]),
        Vec::<(i64, i64)>::new(),
        "both held"
    );
    // A chunk of a longer interval, with its MIDDLE day held, comes back in two pieces.
    let (start, end) = (DAY, DAY + 3 * MS_PER_DAY - 1);
    assert_eq!(
        unowned_pieces((start, end), &[DAY + MS_PER_DAY]),
        vec![(DAY, DAY_END), (DAY + 2 * MS_PER_DAY, end)]
    );
}

/// What was fetched before an import landed is cut to the pieces left under the lock: a piece the
/// archive now holds whole is dropped, a piece it now holds part of keeps the ticks inside its new
/// bounds, under those bounds.
#[test]
fn fetched_ticks_are_cut_to_the_pieces_left_under_the_lock() {
    let tick = |ts| TickQuote {
        timestamp: ts,
        local_timestamp: 0,
        bid: 1.0,
        ask: 1.0,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: "EURUSD".into(),
    };
    let (from, to) = (DAY - 3_600_000, DAY + 3_600_000);
    let fetched = vec![((from, to), vec![tick(from), tick(DAY - 1), tick(DAY), tick(to)])];
    let clipped = clip_to(fetched.clone(), &unowned_pieces((from, to), &[DAY]));
    assert_eq!(clipped.len(), 1);
    assert_eq!(clipped[0].0, (from, DAY - 1));
    assert_eq!(clipped[0].1.iter().map(|q| q.timestamp).collect::<Vec<_>>(), vec![from, DAY - 1]);
    assert!(clip_to(fetched, &[]).is_empty(), "held whole: nothing left to store");
}

/// A held chunk's resample (`resample_stored_chunk`, the settled and the recent chunk's two copies
/// made one) says what it found in its OWN mode's words, line for line: no whole bucket, the ticks
/// resampled, then both keys spent — and each mode spends its own resample key, so the repeat finds
/// it. A mutant that swaps a mode's words or its key goes red here.
#[test]
fn a_held_chunk_reports_its_resample_in_its_own_modes_words() {
    use vike_data::HistoryStore;
    let (_dir, hist) = crate::test_support::store();
    for symbol in ["EURUSD", "GBPUSD"] {
        let tick = |ts| vike_marketdata::TickQuote {
            symbol: symbol.into(),
            ..vike_marketdata::test_support::quote(ts, 1.1, 1.1002)
        };
        hist.append_quotes(ORIGIN, symbol, &[tick(10_000), tick(70_000)], Some(symbol)).unwrap();
    }
    let utc = vike_venues::SessionCalendar::ALWAYS_OPEN;
    let said = |symbol: &str, span, mode| {
        let (bars, events) = vike_log::capture::captured(|| {
            resample_stored_chunk(&hist, symbol, (ONE_MINUTE, &utc), MINUTE, span, mode).unwrap()
        });
        let lines = events.into_iter().map(|e| e.message).filter(|m| m.starts_with("dukascopy "));
        (bars, lines.collect::<Vec<_>>())
    };
    let one = |bars, line: &str| (bars, vec![line.to_string()]);
    assert_eq!(
        said("EURUSD", (0, 30_000), StoreMode::Settled),
        one(
            0,
            "dukascopy EURUSD [0, 30000]: already ingested (commit key spent) — skipping the fetch; \
             no whole 1m bar inside the chunk"
        )
    );
    assert_eq!(
        said("EURUSD", (0, 119_999), StoreMode::Settled),
        one(
            2,
            "dukascopy EURUSD [0, 119999]: ticks already ingested (commit key spent) — 2 1m bars \
             resampled from the store over [0, 119999], no fetch"
        )
    );
    assert_eq!(
        said("EURUSD", (0, 119_999), StoreMode::Settled),
        one(
            0,
            "dukascopy EURUSD [0, 119999]: already ingested and resampled at 1m (both commit keys \
             spent) — skipping the fetch"
        )
    );
    assert_eq!(
        said("GBPUSD", (0, 30_000), StoreMode::Recent),
        one(
            0,
            "dukascopy GBPUSD [0, 30000]: recent, already fetched (provisional key spent) — \
             skipping the fetch; no whole 1m bar inside the chunk"
        )
    );
    assert_eq!(
        said("GBPUSD", (0, 119_999), StoreMode::Recent),
        one(
            2,
            "dukascopy GBPUSD [0, 119999]: recent, ticks already fetched (provisional key spent) — \
             2 1m bars resampled from the store over [0, 119999], no fetch"
        )
    );
    assert_eq!(
        said("GBPUSD", (0, 119_999), StoreMode::Recent),
        one(
            0,
            "dukascopy GBPUSD [0, 119999]: recent, already fetched and resampled at 1m (both \
             provisional keys spent) — skipping the fetch"
        )
    );
}

/// **An FX day is built from two UTC days of ticks, once both are stored** (decision 0329): Monday 2024-01-08's FX
/// day runs from Sunday 22:00 UTC (17:00 New York) to Monday 22:00 UTC, so Sunday's file alone builds no day bar and
/// no `4h` bar of the evening; once Monday's is stored, the day folds every tick of both, opened by Sunday's first
/// tick, and the `4h` bars open at 22, 02, 06 ... UTC. A day already built is not built again.
#[test]
fn an_fx_day_is_built_from_two_utc_days_of_ticks_once_both_are_stored() {
    use super::market_day::derive_market_bars;
    use vike_data::HistoryStore;
    const H: i64 = 3_600_000;
    let (_dir, hist) = crate::test_support::store();
    let fx = vike_venues::session::FX_WEEK;
    let symbol = "EURUSD";
    let sunday = 19_729 * MS_PER_DAY; // 2024-01-07
    let monday = sunday + MS_PER_DAY;
    let tick = |ts: i64, bid: f64| vike_marketdata::TickQuote {
        symbol: symbol.into(),
        ..vike_marketdata::test_support::quote(ts, bid, bid + 0.0002)
    };
    let store_day = |day: i64, ticks: &[vike_marketdata::TickQuote]| {
        let key = quote_commit_key(symbol, day, day + MS_PER_DAY - 1);
        hist.append_quotes(ORIGIN, symbol, ticks, Some(&key)).unwrap();
    };
    let day = BarInterval::from_word("1d").unwrap();
    let four = BarInterval::from_word("4h").unwrap();
    store_day(sunday, &[tick(sunday + 22 * H + 60_000, 1.10), tick(sunday + 23 * H, 1.12)]);
    let sunday_range = (sunday, sunday + MS_PER_DAY - 1);
    assert_eq!(derive_market_bars(&hist, symbol, day, &fx, sunday_range).unwrap(), 0);
    assert_eq!(derive_market_bars(&hist, symbol, four, &fx, sunday_range).unwrap(), 0);
    let monday_ticks: Vec<_> =
        (0..22).map(|h| tick(monday + h * H, 1.2 + h as f64 * 0.001)).collect();
    store_day(monday, &monday_ticks);
    let monday_range = (monday, monday + MS_PER_DAY - 1);
    assert_eq!(derive_market_bars(&hist, symbol, day, &fx, monday_range).unwrap(), 1);
    assert_eq!(derive_market_bars(&hist, symbol, day, &fx, sunday_range).unwrap(), 0, "built once");
    let days = hist.load_bars(ORIGIN, symbol, day, TimestampRange::all()).unwrap();
    assert_eq!(days.len(), 1);
    let fx_monday = &days[0];
    assert_eq!(fx_monday.timestamp, sunday + 22 * H, "Sunday 17:00 New York");
    assert_eq!(fx_monday.volume, 24.0, "both days' ticks");
    assert_eq!(fx_monday.open, tick(0, 1.10).mid(), "Sunday's first tick opens it");
    assert_eq!(fx_monday.close, monday_ticks[21].mid());
    assert!(derive_market_bars(&hist, symbol, four, &fx, monday_range).unwrap() >= 5);
    let fours = hist.load_bars(ORIGIN, symbol, four, TimestampRange::all()).unwrap();
    let hours: Vec<i64> = fours.iter().map(|b| b.timestamp.rem_euclid(MS_PER_DAY) / H).collect();
    assert_eq!(hours[..3], [22, 2, 6]);
    assert_eq!(fours[0].volume, 4.0, "Sunday's two ticks and Monday's first two hours");
}

/// **`store market-days`' rebuild** (`market_day.rs`'s `rebuild_market_days`): a rehearsal plans the FX week's five
/// days from the stored hours and writes nothing; the run writes them at 17:00 New York, each the fold of its hours,
/// and a re-run writes nothing. A series still holding a day bar of the UTC day is HELD: nothing is written into it.
#[test]
fn a_rebuild_writes_the_fx_days_of_the_stored_hours_and_never_beside_an_old_utc_day() {
    use super::market_day::rebuild_market_days;
    use vike_data::HistoryStore;
    const H: i64 = 3_600_000;
    let (_dir, hist) = crate::test_support::store();
    let fx = vike_venues::session::FX_WEEK;
    let (hour, day) =
        (BarInterval::from_word("1h").unwrap(), BarInterval::from_word("1d").unwrap());
    let open = 19_729 * MS_PER_DAY + 22 * H; // Sunday 2024-01-07 22:00 UTC: Monday's FX day
    let hours: Vec<vike_marketdata::Bar> = (0..5 * 24)
        .map(|i| {
            let p = 1.1 + (i % 7) as f64 * 0.001;
            vike_marketdata::Bar::ohlcv(open + i * H, p, p + 0.002, p - 0.002, p + 0.001, 10.0)
        })
        .collect();
    for symbol in ["EURUSD", "GBPUSD"] {
        hist.append_bars(ORIGIN, symbol, hour, &hours, Some(&format!("seed:{symbol}"))).unwrap();
    }
    let rehearsed = rebuild_market_days(&hist, "EURUSD", day, &fx, true).unwrap().unwrap();
    assert_eq!((rehearsed.to_write, rehearsed.written, rehearsed.off_cut), (5, 0, 0));
    assert!(rehearsed.verified(), "{}", rehearsed.line());
    assert!(hist.load_bars(ORIGIN, "EURUSD", day, TimestampRange::all()).unwrap().is_empty());
    let done = rebuild_market_days(&hist, "EURUSD", day, &fx, false).unwrap().unwrap();
    assert_eq!((done.to_write, done.written, done.mismatched), (5, 5, 0), "{}", done.line());
    let days = hist.load_bars(ORIGIN, "EURUSD", day, TimestampRange::all()).unwrap();
    let opens: Vec<i64> = days.iter().map(|b| b.timestamp).collect();
    assert_eq!(opens, (0..5).map(|d| open + d * 24 * H).collect::<Vec<_>>());
    assert_eq!(days[0].volume, 240.0, "24 hours of ten");
    let again = rebuild_market_days(&hist, "EURUSD", day, &fx, false).unwrap().unwrap();
    assert_eq!((again.to_write, again.written, again.on_cut), (0, 0, 5));
    // GBPUSD still holds the UTC day's bar: held, nothing written beside it.
    let utc_day = vike_marketdata::Bar::ohlcv(19_730 * MS_PER_DAY, 1.0, 1.0, 1.0, 1.0, 1.0);
    hist.append_bars(ORIGIN, "GBPUSD", day, &[utc_day], Some("seed:utc-day")).unwrap();
    let held = rebuild_market_days(&hist, "GBPUSD", day, &fx, false).unwrap().unwrap();
    assert_eq!((held.off_cut, held.to_write, held.written), (1, 5, 0));
    assert!(held.line().contains("HELD"), "{}", held.line());
    assert_eq!(hist.load_bars(ORIGIN, "GBPUSD", day, TimestampRange::all()).unwrap().len(), 1);
    // A coin's market is the UTC day's: nothing to rebuild.
    let crypto = vike_venues::session::CRYPTO_24_7;
    assert_eq!(rebuild_market_days(&hist, "EURUSD", day, &crypto, true).unwrap(), None);
}

/// **A rebuild replaces the old bars only from a source that keeps every one** (the CI box, 2026-12-15: EURUSD's `1h` held
/// four days beside eight years of `30m`, and "1h first" planned three FX days in place of 2,949 UTC days). Three FX
/// weeks of half hours: EURUSD's short `1h` does not reach over its old `1d` and `4h`, its `30m` does, so the plan reads
/// the `30m` and builds the five FX days and thirty `4h` bars of each week (six UTC days and thirty-one bars were
/// stored: Sunday's evening folds into Monday) with every old bar meeting one, and only then says HELD. Removed, the
/// series is rebuilt from the series of the most days, never the short `1h`. NZDUSD's `1h` spans its old days with holes
/// between (the CI box, 2026-12-16: 36 days over 2015..2026): the plan still reads the `30m`, and each day is checked against
/// the hours where they hold it, else against the `30m`. GBPUSD's finer series do not reach over
/// its old days, AUDUSD's `30m` misses a week, USDJPY has no finer series: each is REFUSED with its loss named, and
/// nothing is written. A share CFD's day and a coin's are the UTC day's: nothing to rebuild.
#[test]
fn a_rebuild_replaces_the_old_bars_only_from_a_source_that_keeps_every_one() {
    use super::market_day::{
        MarketDaySourceChoice, RefusalBackfillMarketDay, RefusalBackfillMarketDayId,
        rebuild_market_days,
    };
    use vike_data::HistoryStore;
    use vike_marketdata::Bar;
    const H: i64 = 3_600_000;
    let (_dir, hist) = crate::test_support::store();
    let fx = vike_venues::session::FX_WEEK;
    let word = |w: &str| BarInterval::from_word(w).unwrap();
    let (half, hour, four, day) = (word("30m"), word("1h"), word("4h"), word("1d"));
    let sunday = 19_729 * MS_PER_DAY; // 2024-01-07: the FX week opens at 22:00 UTC (17:00 New York, EST)
    let bar = |ts: i64| {
        let p = 1.1 + (ts / (H / 2) % 11) as f64 * 0.001;
        Bar::ohlcv(ts, p, p + 0.002, p - 0.002, p + 0.001, 5.0)
    };
    // Weeks `weeks` of half hours, Sunday 22:00 to Friday 22:00 UTC.
    let halves = |weeks: &[i64]| -> Vec<Bar> {
        let opens = weeks.iter().map(|w| sunday + w * 7 * MS_PER_DAY + 22 * H);
        opens.flat_map(|open| (0..5 * 48).map(move |i| bar(open + i * H / 2))).collect()
    };
    let all_weeks = halves(&[0, 1, 2]);
    // The old series, cut by the UTC grid from the same hours.
    let utc = |step: i64| {
        let mut opens: Vec<i64> =
            all_weeks.iter().map(|b| b.timestamp - b.timestamp.rem_euclid(step)).collect();
        opens.dedup();
        opens.into_iter().map(|ts| Bar::ohlcv(ts, 1.0, 1.0, 1.0, 1.0, 1.0)).collect::<Vec<_>>()
    };
    let (old_days, old_fours) = (utc(MS_PER_DAY), utc(4 * H));
    assert_eq!((old_days.len(), old_fours.len()), (18, 93), "six UTC days and 31 4h bars a week");
    // The last two days' hours, Wednesday 22:00 to Friday 22:00 of the third week.
    let close = sunday + 14 * MS_PER_DAY + 5 * MS_PER_DAY + 22 * H;
    let last_hours: Vec<Bar> = (0..48).map(|i| bar(close - (48 - i) * H)).collect();
    let seed = |symbol: &str, interval: BarInterval, bars: &[Bar]| {
        let key = format!("seed:{symbol}:{interval}");
        hist.append_bars(ORIGIN, symbol, interval, bars, Some(&key)).unwrap();
    };
    for symbol in ["EURUSD", "GBPUSD", "AUDUSD", "USDJPY"] {
        seed(symbol, day, &old_days);
    }
    seed("EURUSD", four, &old_fours);
    seed("EURUSD", hour, &last_hours);
    seed("EURUSD", half, &all_weeks);
    seed("GBPUSD", hour, &last_hours);
    seed("GBPUSD", half, &halves(&[2]));
    seed("AUDUSD", half, &halves(&[0, 2]));
    // NZDUSD's `1h`: the fold of its `30m` on the first FX day and the last, nothing between.
    let edges: Vec<Bar> = all_weeks
        .iter()
        .filter(|b| b.timestamp < sunday + MS_PER_DAY + 22 * H || b.timestamp >= close - MS_PER_DAY)
        .cloned()
        .collect();
    seed("NZDUSD", day, &old_days);
    seed("NZDUSD", half, &all_weeks);
    seed("NZDUSD", hour, &vike_marketdata::resample_in(&edges, H, &fx));

    for (interval, old, rebuilt) in [(day, 18, 15), (four, 93, 90)] {
        let plan = rebuild_market_days(&hist, "EURUSD", interval, &fx, false).unwrap().unwrap();
        let source = plan.source.unwrap();
        assert_eq!(
            (source.interval, source.choice),
            (half, MarketDaySourceChoice::ReachesOverTheStoredBars),
            "{}",
            plan.line()
        );
        let counts = (plan.off_cut, plan.rebuilt, plan.stranded, plan.to_write, plan.written);
        assert_eq!(counts, (old, rebuilt, 0, rebuilt, 0), "{}", plan.line());
        assert!(plan.verified() && plan.refusal.is_none(), "{}", plan.line());
        assert!(plan.line().contains("HELD [backfill.market_days.held]"), "{}", plan.line());
        assert!(
            plan.line().contains(&format!("→ {rebuilt} of the market's day")),
            "{}",
            plan.line()
        );
    }
    // Removed on the owner's word: rebuilt from the stored series of the most days, never the short `1h`.
    let id = SeriesId::per_symbol(StoreKindId::Bar, ORIGIN, "EURUSD", Some(day));
    hist.delete_series_checked(&id, None).unwrap();
    let done = rebuild_market_days(&hist, "EURUSD", day, &fx, false).unwrap().unwrap();
    let source = done.source.map(|s| (s.interval, s.choice));
    assert_eq!(source, Some((half, MarketDaySourceChoice::MostDays)), "{}", done.line());
    assert_eq!((done.off_cut, done.written, done.mismatched), (0, 15, 0), "{}", done.line());
    assert_eq!(hist.load_bars(ORIGIN, "EURUSD", day, TimestampRange::all()).unwrap().len(), 15);

    // NZDUSD's `1h` spans the old days and holds two of them: the plan reads the `30m`, and checks clean.
    let nzd = rebuild_market_days(&hist, "NZDUSD", day, &fx, true).unwrap().unwrap();
    let source = nzd.source.map(|s| (s.interval, s.choice));
    assert_eq!(
        source,
        Some((half, MarketDaySourceChoice::ReachesOverTheStoredBars)),
        "{}",
        nzd.line()
    );
    let counts = (nzd.off_cut, nzd.rebuilt, nzd.stranded, nzd.mismatched, nzd.written);
    assert_eq!(counts, (18, 15, 0, 0, 0), "{}", nzd.line());
    assert!(nzd.line().contains("HELD [backfill.market_days.held]"), "{}", nzd.line());
    let id = SeriesId::per_symbol(StoreKindId::Bar, ORIGIN, "NZDUSD", Some(day));
    hist.delete_series_checked(&id, None).unwrap();
    let done = rebuild_market_days(&hist, "NZDUSD", day, &fx, false).unwrap().unwrap();
    let source = done.source.map(|s| (s.interval, s.choice));
    assert_eq!(source, Some((half, MarketDaySourceChoice::MostDays)), "{}", done.line());
    assert_eq!((done.written, done.mismatched), (15, 0), "{}", done.line());

    let refused = |symbol: &str| {
        let plan = rebuild_market_days(&hist, symbol, day, &fx, false).unwrap().unwrap();
        assert_eq!(plan.written, 0, "{}", plan.line());
        let stored = hist.load_bars(ORIGIN, symbol, day, TimestampRange::all()).unwrap();
        assert_eq!(stored.len(), 18, "the old series stays whole");
        plan
    };
    let gbp = refused("GBPUSD");
    let Some(why @ RefusalBackfillMarketDay::NoCoveringSource { .. }) = &gbp.refusal else {
        panic!("{}", gbp.line())
    };
    assert_eq!(
        why.to_string(),
        "no stored finer series reaches over the 18 stored bars (2024-01-07..2024-01-26), and a rebuild would \
         lose the old bars outside its source: 1h holds 2024-01-24..2024-01-26 (15 stored bars outside it), 30m \
         holds 2024-01-21..2024-01-26 (12 stored bars outside it). Nothing is built and the old series stays; \
         fetch the finer bars of the whole span, then run this again"
    );
    assert!(
        gbp.line().contains("error [backfill.market_days.no_covering_source]"),
        "{}",
        gbp.line()
    );
    assert!(!gbp.line().contains("HELD"), "never told to remove it: {}", gbp.line());
    // AUDUSD's `30m` reaches over the old days but misses the second week: six old days would meet no FX day.
    let aud = refused("AUDUSD");
    assert_eq!((aud.rebuilt, aud.stranded), (10, 6), "{}", aud.line());
    assert_eq!(
        aud.refusal,
        Some(RefusalBackfillMarketDay::WouldLoseBars {
            stranded: 6,
            first: "2024-01-14T00:00:00Z".into(),
            source: "30m".into(),
            allowed: super::market_day::STRANDED_ALLOWED,
        }),
        "{}",
        aud.line()
    );
    let jpy = refused("USDJPY");
    assert_eq!(
        jpy.refusal.as_ref().map(RefusalBackfillMarketDay::id),
        Some(RefusalBackfillMarketDayId::NoFinerSeries),
        "{}",
        jpy.line()
    );
    // Dukascopy's share CFDs (AAPL.CFD, SPY.CFD) are whole weekdays from 00:00 UTC, a coin's day is the UTC day's.
    for market in [vike_venues::session::SHARE_WEEKDAYS, vike_venues::session::CRYPTO_24_7] {
        assert_eq!(rebuild_market_days(&hist, "AAPL.CFD", day, &market, true).unwrap(), None);
    }
}
