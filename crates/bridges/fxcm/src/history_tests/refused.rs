//! Windows refused or unanswerable: before the archive, the unfinished week, nothing sent.

use std::assert_matches;

use super::*;

// ── a window the archive cannot answer: before it begins, and where it holds nothing ──────────────

/// **A window that starts before the archive does is refused up front.** `--from 2010-01-01 --to
/// 2011-12-30` used to walk about four hundred weeks of 404 (some 420 GETs, three and a half minutes)
/// before saying NOT AVAILABLE. The earliest sample is the week of Monday 2012-01-02; the cut is the
/// start of 2012.
#[test]
fn a_window_starting_before_the_archive_is_refused_before_a_request() {
    assert_eq!(ARCHIVE_FROM_MS, at(2012, 1, 1, 0, 0));
    for interval in ["1m", "1h", "1d"] {
        let mut wire = FakeWire::default();
        for (start, end) in [
            (at(2010, 1, 1, 0, 0), at(2011, 12, 30, 0, 0)),
            (at(2011, 12, 31, 23, 59), at(2012, 6, 1, 0, 0)), // one minute short of the cut
            (0, at(2012, 6, 1, 0, 0)),
            (i64::MIN / 4, at(2012, 6, 1, 0, 0)),
        ] {
            let err =
                fetch_at(i64::MAX / 2, &mut wire, "EURUSD", interval, start, end).unwrap_err();
            assert!(
                matches!(err, RefusalFxcmHistory::BeforeArchive { .. }),
                "{interval} {start}: {err:?}"
            );
        }
        assert!(wire.asked.is_empty(), "{interval} asked the archive");
    }
    // ...and the cut itself is the first instant that is asked (the empty archive says NOT AVAILABLE).
    let mut wire = FakeWire::default();
    let err = fetch_over(&mut wire, "EURUSD", "1m", at(2012, 1, 1, 0, 0), at(2012, 1, 6, 0, 0))
        .unwrap_err();
    assert!(matches!(err, RefusalFxcmHistory::HolesNotArchived { .. }), "{err:?}");
    assert!(!wire.asked.is_empty());
}

/// **The walk gives up on a stretch with no file at all.** An archive that holds nothing for the pair
/// answers 404 to every candidate; the walk used to ask them all (about three and a half minutes for a
/// two-year window). It stops after eight consecutive weeks of that, says which weeks it did not ask,
/// and prints no piece for them.
#[test]
fn the_walk_stops_after_eight_weeks_with_no_file_at_all() {
    let mut wire = FakeWire::default();
    let err = fetch_over(&mut wire, "EURUSD", "1m", at(2022, 1, 2, 0, 0), at(2023, 12, 23, 0, 0))
        .unwrap_err();
    let (count, _, not_asked, pieces) = holes(&err);
    assert_eq!(count, 8, "{err}");
    // The stop is one clause of the refusal, rendered from the walk's figures: its grammar is what is held here.
    assert!(
        not_asked.contains("STOPPED") && not_asked.contains("after 8 consecutive weeks"),
        "{err}"
    );
    assert!(not_asked.contains("later weeks of the window were not asked"), "{err}");
    assert!(pieces_in(pieces).is_empty(), "{err}");
    // About a request per week plus the neighbours' guesses, not four hundred of them.
    assert!(wire.asked.len() < 50, "{} requests", wire.asked.len());

    // One week left over (nine in the window, eight asked) reads in the singular.
    let mut wire = FakeWire::default();
    let err = fetch_over(&mut wire, "EURUSD", "1m", at(2022, 1, 2, 0, 0), at(2022, 3, 5, 0, 0))
        .unwrap_err();
    assert!(
        holes(&err)
            .2
            .contains("the 1 later week of the window was not asked and is not in the pieces"),
        "{err}"
    );

    // The same rule over the years of a 1d window (an empty archive: the ten years the archive holds).
    let mut wire = FakeWire::default();
    let err = fetch_over(&mut wire, "EURUSD", "1d", at(2012, 1, 1, 0, 0), at(2022, 1, 1, 0, 0))
        .unwrap_err();
    let not_asked = holes(&err).2;
    assert!(
        not_asked.contains("STOPPED") && not_asked.contains("after 8 consecutive years"),
        "{err}"
    );
    assert_eq!(wire.asked.len(), 8, "eight years asked, two not");
}

/// ...but a file BETWEEN the holes resets the count: seven weeks of nothing, one good week, seven more
/// of nothing is walked to the end, listing all fourteen and printing the one piece in the middle.
#[test]
fn a_good_week_between_holes_resets_the_count() {
    let good = synthetic_week(at(2025, 2, 23, 22, 0), at(2025, 2, 28, 21, 55), 5 * 60_000);
    let mut wire = FakeWire::with(&[(weekly_url("m1", "EURUSD", 2025, 9), good.as_slice())]);
    let err = fetch_over(&mut wire, "EURUSD", "1m", at(2025, 1, 5, 22, 0), at(2025, 4, 19, 0, 0))
        .unwrap_err();
    let (count, _, not_asked, pieces) = holes(&err);
    assert!(count == 14 && not_asked.is_empty(), "walked to the end: {err}");
    // The Sunday before the good week's Monday, to the Saturday after its Friday.
    assert_eq!(pieces_in(pieces), [(at(2025, 2, 23, 0, 0), at(2025, 3, 1, 0, 0))], "{err}");
}

// ── a window that reaches the unfinished week ─────────────────────────────────────────────────────

/// **The unfinished week is refused before any request**, with the Saturday to end on. `--days N` ends
/// now and always lands here; so does the chart seed. Wednesday 2026-10-21: the first week the archive
/// has not published is the one of Monday 2026-10-19 (the week of 2026-10-12 appeared on Monday the
/// 19th, about 04:10 UTC).
#[test]
fn a_window_reaching_the_unfinished_week_is_refused_before_a_request_and_names_the_saturday() {
    let wednesday = at(2026, 10, 21, 12, 0);
    let mut wire = FakeWire::default();
    for (start, end) in [
        (wednesday - 30 * MS_PER_DAY, wednesday), // `--days 30`
        (at(2026, 10, 4, 0, 0), at(2026, 10, 19, 0, 0)), // up to the Monday morning
        (at(2026, 10, 4, 0, 0), at(2026, 10, 18, 21, 30)), // past the Sunday open
        (at(2026, 10, 4, 0, 0), at(2027, 6, 1, 0, 0)), // the future
    ] {
        let err = fetch_at(wednesday, &mut wire, "EURUSD", "1m", start, end).unwrap_err();
        let RefusalFxcmHistory::UnpublishedWeek { monday, saturday, .. } = &err else {
            panic!("{start}..{end}: {err:?}")
        };
        assert_eq!((monday.as_str(), saturday.as_str()), ("2026-10-19", "2026-10-17"), "{err}");
        // Two lines. The first is what a GUI shows (a chart seed lands here too): no flag, no tool,
        // just the week and why. The second is the command-line hint.
        let text = err.to_string();
        let (first, second) = text.split_once('\n').unwrap_or_else(|| panic!("one line: {text}"));
        assert!(
            !first.contains("--") && !first.contains("vike-trader") && !first.contains('`'),
            "the first line names no command: {first}"
        );
        assert!(second.starts_with("From the command line:"), "{text}");
        assert!(!second.contains('\n'), "{text}");
    }
    assert!(wire.asked.is_empty(), "nothing was asked of the archive");
}

/// ...and what is NOT in the unpublished weeks is asked as usual: the Sunday midnight before the open,
/// the Saturday, and — on a Saturday, with the week just ended — the Saturday a week earlier (the hint
/// of the refusal), whose week is published. `1d` has no such refusal (its own is the next test's).
#[test]
fn a_window_that_stops_before_the_unfinished_week_is_asked_for_real() {
    let wednesday = at(2026, 10, 21, 12, 0);
    for end in [at(2026, 10, 18, 0, 0), at(2026, 10, 18, 20, 59), at(2026, 10, 17, 0, 0)] {
        let mut wire = FakeWire::default();
        let err =
            fetch_at(wednesday, &mut wire, "EURUSD", "1m", at(2026, 10, 4, 0, 0), end).unwrap_err();
        assert!(matches!(err, RefusalFxcmHistory::HolesNotArchived { .. }), "{end}: {err:?}");
        assert!(!wire.asked.is_empty());
    }
    // Saturday 2026-10-17: the week of Monday 10-12 has ended and is not published until Monday 10-19.
    let saturday = at(2026, 10, 17, 12, 0);
    let mut wire = FakeWire::default();
    let err =
        fetch_at(saturday, &mut wire, "EURUSD", "1m", at(2026, 10, 4, 0, 0), saturday).unwrap_err();
    assert!(
        matches!(err, RefusalFxcmHistory::UnpublishedWeek { .. }),
        "the week that just ended is refused: {err:?}"
    );
    assert!(wire.asked.is_empty());
    let mut wire = FakeWire::default();
    let err = fetch_at(
        saturday,
        &mut wire,
        "EURUSD",
        "1m",
        at(2026, 10, 4, 0, 0),
        at(2026, 10, 10, 0, 0),
    )
    .unwrap_err();
    assert!(
        matches!(err, RefusalFxcmHistory::HolesNotArchived { .. }),
        "the Saturday before it is asked: {err:?}"
    );
    assert!(!wire.asked.is_empty());
    let mut wire = FakeWire::default();
    // `1d` has no week to wait for: it is refused for its own reason (the yearly files stop), up front.
    let err = fetch_at(wednesday, &mut wire, "EURUSD", "1d", at(2026, 1, 1, 0, 0), wednesday)
        .unwrap_err();
    assert!(
        matches!(err, RefusalFxcmHistory::AfterLastYear { .. }),
        "the yearly files' end, not the unfinished-week refusal: {err:?}"
    );
    assert!(wire.asked.is_empty());
}

/// **A `1d` window that reaches a year after the last yearly file is refused before a request, with the
/// day to end on.** `--days 7` used to ask the archive and fail with `NOT AVAILABLE: year 2026 (HTTP 404)`
/// and no pieces or hint; `1h` and `1m` were refused up front. Measured 2026-10-24: 2021 is the last year
/// with a `D1` file on all 21 pairs and 2022 to 2025 are over and still 404, so this is the archive's end,
/// not a year that is not published yet.
#[test]
fn a_1d_window_past_the_last_yearly_file_is_refused_before_a_request_and_names_the_day() {
    assert_eq!(D1_LAST_YEAR, 2021);
    let wednesday = at(2026, 10, 21, 12, 0);
    let mut wire = FakeWire::default();
    for (start, end) in [
        (wednesday - 7 * MS_PER_DAY, wednesday),        // `--days 7`
        (at(2026, 1, 1, 0, 0), at(2026, 10, 19, 0, 0)), // inside the current year
        (at(2023, 1, 3, 0, 0), at(2023, 6, 1, 0, 0)),   // a past year the archive never had
        (at(2020, 1, 1, 0, 0), at(2022, 6, 1, 0, 0)),   // straddling the end
        (at(2021, 6, 1, 0, 0), at(2022, 1, 1, 21, 1)),  // one minute past the last possible stamp
        (at(2012, 1, 1, 0, 0), i64::MAX / 4),           // an absurd end
    ] {
        let err = fetch_at(wednesday, &mut wire, "EURUSD", "1d", start, end).unwrap_err();
        let RefusalFxcmHistory::AfterLastYear { held_until, to, .. } = &err else {
            panic!("{start}..{end}: {err:?}")
        };
        assert_eq!((*held_until, to.as_str()), (2021, "2022-01-01"), "{err}");
        // Two lines, as for the unfinished week: the first is what a GUI shows and names no command.
        let text = err.to_string();
        let (first, second) = text.split_once('\n').unwrap_or_else(|| panic!("one line: {text}"));
        assert!(!first.contains("--") && !first.contains('`'), "{first}");
        assert!(second.starts_with("From the command line:"), "{text}");
        assert!(!second.contains('\n'), "{text}");
    }
    assert!(wire.asked.is_empty(), "nothing was asked of the archive");
    // The hint's own window and the edges below it are asked as usual (the empty archive says NOT
    // AVAILABLE for 2021): the end is exclusive and a stamp is never earlier than 21:00 UTC of its day.
    let url = format!("{ARCHIVE}/D1/EURUSD/2021.csv.gz");
    for end in [at(2022, 1, 1, 0, 0), at(2022, 1, 1, 21, 0)] {
        let mut wire = FakeWire::default();
        let err =
            fetch_at(wednesday, &mut wire, "EURUSD", "1d", at(2021, 6, 1, 0, 0), end).unwrap_err();
        assert!(matches!(err, RefusalFxcmHistory::HolesNotArchived { .. }), "{end}: {err:?}");
        assert_eq!(wire.asked.as_slice(), std::slice::from_ref(&url), "{end}");
    }
}

/// **A week counts as published from the following Monday 06:00 UTC, and the refusal's hint then works.**
/// On Saturday 2026-10-24 `--days 7` used to reach the archive and fail with the generic NOT AVAILABLE
/// for the week of Monday 10-19 and no pieces, and the hint named that very Saturday. Now the specific
/// refusal answers from the Friday close, its hint names Saturday 10-17 (the week of Monday 10-12 was
/// published on Monday 10-19), and the window that hint describes is not refused. The edge is Monday
/// 06:00 UTC: the stamps measured are 04:10 (summer) and 05:10 (winter).
#[test]
fn a_week_counts_as_published_from_the_following_monday_0600_utc() {
    let hint_end = at(2026, 10, 17, 0, 0);
    let last_saturday = at(2026, 10, 24, 0, 0);
    // Friday after the close, Saturday, the Sunday before and after the open, Monday before 06:00: the
    // week of Monday 10-19 (and, from Sunday evening on, the next) is not there, and 10-17 is the hint.
    for now in [
        at(2026, 10, 23, 22, 30),
        at(2026, 10, 24, 12, 0),
        at(2026, 10, 25, 12, 0),
        at(2026, 10, 25, 23, 0),
        at(2026, 10, 26, 0, 0),
        at(2026, 10, 26, 5, 59),
    ] {
        let refusal = unfinished_week_refusal(now, now)
            .unwrap_or_else(|| panic!("{now}: a window ending now must be refused"));
        let RefusalFxcmHistory::UnpublishedWeek { monday, hours, minutes, saturday, .. } = &refusal
        else {
            panic!("{refusal:?}")
        };
        assert_eq!((monday.as_str(), saturday.as_str()), ("2026-10-19", "2026-10-17"));
        // The refusal states the edge the code uses, not the archive's own stamp (04:10 and 05:10).
        assert_eq!(PUBLISHED_FROM_MONDAY_MS, 6 * MS_PER_HOUR);
        assert_eq!((*hours, *minutes), (6, 0), "{refusal}");
        assert!(
            unfinished_week_refusal(last_saturday, now).is_some(),
            "{now}: the Saturday ends it"
        );
        assert!(unfinished_week_refusal(hint_end, now).is_none(), "{now}: the hint's own window");
    }
    // From Monday 06:00 the week of 10-19 is published, the first unpublished one is Monday 10-26, and
    // the Saturday that ended the week of 10-19 is now the hint.
    for now in [at(2026, 10, 26, 6, 0), at(2026, 10, 27, 12, 0), at(2026, 10, 30, 21, 0)] {
        assert!(unfinished_week_refusal(last_saturday, now).is_none(), "{now}: published");
        let refusal = unfinished_week_refusal(now, now).expect("a window ending now is refused");
        let RefusalFxcmHistory::UnpublishedWeek { monday, saturday, .. } = &refusal else {
            panic!("{refusal:?}")
        };
        assert_eq!((monday.as_str(), saturday.as_str()), ("2026-10-26", "2026-10-24"));
    }
}

/// A window needing more than the cap of weekly files is refused BEFORE a request, however absurd its
/// bounds — computed from the two end weeks, never by building the list. The cap is per interval:
/// about two years of `1m` and five of `1h`, and the refusal says why.
#[test]
fn a_window_of_too_many_weeks_is_refused_without_building_it() {
    // The whole archive (fourteen years of weeks) and a far end at the edge of `i64`, with `now` further
    // off still so that the unfinished-week refusal is not what answers.
    let (whole, far) =
        ((at(2012, 1, 1, 0, 0), at(2026, 1, 1, 0, 0)), (at(2012, 1, 1, 0, 0), i64::MAX / 4));
    let cases = [("1m", whole), ("1h", whole), ("1m", far), ("1h", far), ("1d", far)];
    for (interval, (start, end)) in cases {
        let mut wire = FakeWire::default();
        let err = fetch_at(i64::MAX / 2, &mut wire, "EURUSD", interval, start, end).unwrap_err();
        assert!(
            matches!(
                err,
                RefusalFxcmHistory::TooManyWeeks { .. } | RefusalFxcmHistory::AfterLastYear { .. }
            ),
            "{interval}: {err:?}"
        );
        assert!(wire.asked.is_empty(), "{interval} asked the archive");
    }
    // The boundary of `1m`: 105 weeks (2024-01-01 to 2026-01-01) is asked, three years is not.
    let mut wire = FakeWire::default();
    let two_years =
        fetch_over(&mut wire, "EURUSD", "1m", at(2024, 1, 1, 0, 0), at(2026, 1, 1, 0, 0));
    assert_matches!(two_years, Err(RefusalFxcmHistory::HolesNotArchived { .. }));
    assert!(!wire.asked.is_empty(), "two years passed the cap and reached the archive");
    let mut wire = FakeWire::default();
    let three_years =
        fetch_over(&mut wire, "EURUSD", "1m", at(2023, 1, 1, 0, 0), at(2026, 1, 1, 0, 0));
    let Err(RefusalFxcmHistory::TooManyWeeks { span, .. }) = three_years else {
        panic!("{three_years:?}")
    };
    assert_eq!(span, "two years");
    // `1h` allows more: four years passes (208 weeks), six does not (313).
    let mut wire = FakeWire::default();
    assert_matches!(
        fetch_over(&mut wire, "EURUSD", "1h", at(2022, 1, 1, 0, 0), at(2026, 1, 1, 0, 0)),
        Err(RefusalFxcmHistory::HolesNotArchived { .. })
    );
    assert!(!wire.asked.is_empty(), "the 1h window passed the cap and reached the archive");
    let mut wire = FakeWire::default();
    assert_matches!(
        fetch_over(&mut wire, "EURUSD", "1h", at(2020, 1, 1, 0, 0), at(2026, 1, 1, 0, 0)),
        Err(RefusalFxcmHistory::TooManyWeeks { .. })
    );
}

// ── refusals send nothing ─────────────────────────────────────────────────────────────────────

#[test]
fn what_cannot_be_expressed_is_refused_before_a_request() {
    let (s, e) = (at(2025, 3, 3, 0, 0), at(2025, 3, 4, 0, 0));
    let cases = [
        ("EURUSD", "5m", s, e),
        ("EURUSD", "1w", s, e),
        ("eurusd", "1m", s, e),
        ("EUR_USD", "1m", s, e),
        ("EUR/USD", "1m", s, e),
        ("../../x", "1m", s, e),
        ("EURUSD", "1m", at(2015, 1, 1, 0, 0), at(2025, 1, 1, 0, 0)),
    ];
    for (symbol, interval, start, end) in cases {
        let mut wire = FakeWire::default();
        let err = fetch_over(&mut wire, symbol, interval, start, end).unwrap_err();
        assert!(err.is_refused(), "{symbol} {interval}: {err:?}");
        assert!(wire.asked.is_empty(), "{symbol} {interval} sent a request");
    }
    let mut wire = FakeWire::default();
    assert!(fetch_over(&mut wire, "EURUSD", "1m", e, s).unwrap().is_empty(), "inverted window");
}

/// **No list of pairs gates the fetch: a symbol of a pair's shape is ASKED**, and when every file of the
/// window answers 404 the NOT AVAILABLE error says the symbol may be NOT ARCHIVED, naming it, for a
/// weekly and a yearly window alike. Only the window's own files are asked: no probe.
#[test]
fn a_pair_whose_every_file_answers_404_may_be_not_archived() {
    for (interval, start, end) in [
        ("1h", at(2025, 3, 3, 0, 0), at(2025, 3, 8, 0, 0)),
        ("1d", at(2019, 1, 1, 0, 0), at(2020, 1, 1, 0, 0)),
    ] {
        let mut wire = FakeWire::default();
        let err = fetch_over(&mut wire, "XAUUSD", interval, start, end).unwrap_err();
        let RefusalFxcmHistory::HolesNotArchived { pair, .. } = &err else {
            panic!("{interval}: {err:?}")
        };
        assert_eq!(pair, "XAUUSD", "{interval}");
        assert!(
            wire.asked.iter().all(|url| url.contains("/XAUUSD/")),
            "{interval}: {:?}",
            wire.asked
        );
    }
}

/// **An attempt's kind is a value, its words only its rendering**: the walk counts a URL as "no file" by
/// [`Answer::NoFile`], never by the `(HTTP 404)` it is listed with, so an unusable file worded the same cannot
/// read as one; the words stay byte for byte what a hole always listed.
#[test]
fn an_attempt_is_no_file_by_its_answer_and_keeps_its_words() {
    let url = weekly_url("m1", "EURUSD", 2025, 9);
    let no_file = Attempt { url: url.clone(), answer: Answer::NoFile };
    let unusable = Attempt {
        url: url.clone(),
        answer: Answer::Unusable(RefusalFxcmArchiveFile::Status { status: 404 }),
    };
    assert!(no_file.found_no_file());
    assert!(!unusable.found_no_file(), "words that read like a 404 are not one");
    assert_eq!(no_file.to_string(), format!("{url} (HTTP 404)"));
    assert_eq!(unusable.to_string(), no_file.to_string(), "the same words, another kind");
}

/// A window with a usable week and a hole is the hole alone: the not-archived sentence is for a symbol of
/// which NOTHING answered.
#[test]
fn a_hole_beside_a_usable_week_never_says_not_archived() {
    let mut wire = FakeWire::with(&[(weekly_url("m1", "EURUSD", 2025, 10), M1_2025_10)]);
    let err =
        fetch_excerpts(&mut wire, "EURUSD", "1m", at(2025, 3, 2, 22, 0), at(2025, 3, 10, 3, 9))
            .unwrap_err();
    assert!(matches!(err, RefusalFxcmHistory::Holes { .. }), "the hole alone: {err:?}");
}

/// The public face: the registry row's type refuses without touching the network.
#[test]
fn the_source_names_the_venue_and_refuses_a_bad_request_offline() {
    let source = seeded();
    assert_eq!(source.venue(), "fxcm");
    assert!(matches!(source.fetch("EURUSD", "5m", 0, 1), Err(SourceError::Refused(_))));
    assert!(matches!(source.fetch("eurusd", "1m", 0, 1), Err(SourceError::Refused(_))));
}
