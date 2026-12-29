use super::*;
use vike_utility::calendar::days_from_civil;

/// Epoch-ms for a UTC instant, built from the workspace's one civil-calendar math
/// (`vike_utility::calendar`).
fn ms(y: i64, mo: u32, d: u32, h: i64, mi: i64) -> i64 {
    days_from_civil(y, mo, d) * 86_400_000 + h * 3_600_000 + mi * 60_000
}

const MIN: i64 = 60_000;

#[test]
fn week_minute_anchors_monday_at_zero() {
    // 2024-01-01 was a Monday.
    assert_eq!(week_minute(ms(2024, 1, 1, 0, 0)), 0);
    assert_eq!(week_minute(ms(2024, 1, 1, 0, 1)), 1);
    assert_eq!(week_minute(ms(2024, 1, 2, 0, 0)), DAY_MINUTES, "Tuesday");
    assert_eq!(week_minute(ms(2024, 1, 7, 0, 0)), 6 * DAY_MINUTES, "Sunday");
    // last minute of the week, then the wrap back to 0
    assert_eq!(week_minute(ms(2024, 1, 7, 23, 59)), WEEK_MINUTES - 1);
    assert_eq!(week_minute(ms(2024, 1, 8, 0, 0)), 0, "next Monday wraps to 0");
}

#[test]
fn week_minute_is_total_including_pre_epoch() {
    for t in [i64::MIN / 2, -86_400_000 - 1, -1, 0, 1, i64::MAX / 2] {
        let w = week_minute(t);
        assert!((0..WEEK_MINUTES).contains(&w), "week_minute({t}) = {w} out of range");
    }
    // 1970-01-01 was a Thursday (index 3), so epoch 0 sits at 3 whole days in.
    assert_eq!(week_minute(0), 3 * DAY_MINUTES);
}

#[test]
fn segment_is_half_open() {
    let s = SessionCalendarSegment::new(100, 200);
    assert!(!s.covers(99));
    assert!(s.covers(100), "start is inclusive");
    assert!(s.covers(199));
    assert!(!s.covers(200), "end is exclusive");
}

// --- the three shipped rows ---

#[test]
fn crypto_is_open_every_minute_of_the_week() {
    for wm in [0, 1, DAY_MINUTES, 4 * DAY_MINUTES + 1320, WEEK_MINUTES - 1] {
        // reconstruct an instant with that week-minute off a known Monday
        let t = ms(2024, 1, 1, 0, 0) + wm * MIN;
        assert!(CRYPTO_24_7.is_open(t), "crypto closed at week-minute {wm}");
    }
    assert_eq!(CRYPTO_24_7, SessionCalendar::ALWAYS_OPEN);
    // never closes → no next_close; already open → next_open is now
    let t = ms(2024, 1, 4, 12, 0);
    assert_eq!(CRYPTO_24_7.next_close(t), None);
    assert_eq!(CRYPTO_24_7.next_open(t), Some(t));
}

/// The FX week: open Mon 00:00 → Fri 22:00 UTC, closed until Sun 21:00 UTC. 2024-01-01 is a
/// Monday, so 2024-01-05 is that week's Friday and 2024-01-07 its Sunday.
#[test]
fn fx_week_weekend_gap_is_friday_2200_to_sunday_2100() {
    // mid-week: open
    assert!(FX_WEEK.is_open(ms(2024, 1, 3, 12, 0)));
    // Friday, either side of the 22:00 UTC close
    assert!(FX_WEEK.is_open(ms(2024, 1, 5, 21, 59)));
    assert!(!FX_WEEK.is_open(ms(2024, 1, 5, 22, 0)), "Fri 22:00 UTC closes the week");
    // the weekend
    assert!(!FX_WEEK.is_open(ms(2024, 1, 6, 12, 0)), "Saturday");
    assert!(!FX_WEEK.is_open(ms(2024, 1, 7, 20, 59)), "Sunday, pre-open");
    // Sunday 21:00 UTC reopens (the DST-union early edge)
    assert!(FX_WEEK.is_open(ms(2024, 1, 7, 21, 0)));
    assert!(FX_WEEK.is_open(ms(2024, 1, 7, 23, 59)));
    // straight into Monday
    assert!(FX_WEEK.is_open(ms(2024, 1, 8, 0, 0)));
}

/// The FX-week boundaries to the MILLISECOND, and the DST stance stated in assertions.
///
/// DST stance: we do NOT model daylight-saving transitions. The true week boundary is New
/// York 17:00, which is 21:00 UTC under EDT and 22:00 UTC under EST — so the row declares the
/// **union**: it CLOSES at the later edge (Fri 22:00 UTC) and REOPENS at the earlier edge
/// (Sun 21:00 UTC). Consequence, asserted below: the gate under-blocks by up to one hour and
/// never over-blocks. `week_minute` is minute-granular, so a boundary that falls exactly on a
/// minute (all of ours do) is respected to the millisecond.
#[test]
fn fx_week_boundaries_to_the_millisecond() {
    // --- Friday close: 22:00:00.000 UTC (the later, EST edge — DST-union close) ---
    // 21:59:59.999 is the same minute as 21:59, still inside the open segment
    assert!(FX_WEEK.is_open(ms(2024, 1, 5, 21, 59) + 59_999), "Fri 21:59:59.999 — open");
    assert!(!FX_WEEK.is_open(ms(2024, 1, 5, 22, 0)), "Fri 22:00:00.000 — closed");
    // one ms before the close minute is still the previous (open) minute
    assert!(FX_WEEK.is_open(ms(2024, 1, 5, 22, 0) - 1), "Fri 21:59:59.999 (as 22:00 - 1ms)");

    // --- Sunday reopen: 21:00:00.000 UTC (the earlier, EDT edge — DST-union open) ---
    assert!(!FX_WEEK.is_open(ms(2024, 1, 7, 20, 59) + 59_999), "Sun 20:59:59.999 — closed");
    assert!(FX_WEEK.is_open(ms(2024, 1, 7, 21, 0)), "Sun 21:00:00.000 — reopen");
    // The nominal "Sunday 22:00 GMT" is the LATE (EST) edge; we open an hour early and both
    // 21:59 and 22:00 are open — the deliberate under-block, never an over-block.
    assert!(FX_WEEK.is_open(ms(2024, 1, 7, 21, 59)), "Sun 21:59 — open (past the union edge)");
    assert!(FX_WEEK.is_open(ms(2024, 1, 7, 22, 0)), "Sun 22:00 — open (nominal GMT open)");

    // --- mid-week: open across a whole ordinary weekday ---
    assert!(FX_WEEK.is_open(ms(2024, 1, 3, 0, 0)), "Wed 00:00 — open");
    assert!(FX_WEEK.is_open(ms(2024, 1, 3, 12, 0)), "Wed 12:00 — open");
    assert!(FX_WEEK.is_open(ms(2024, 1, 3, 23, 59) + 59_999), "Wed 23:59:59.999 — open");
}

#[test]
fn fx_week_next_open_and_close_land_on_the_boundaries() {
    // from inside Saturday, the next open is Sunday 21:00 UTC
    assert_eq!(FX_WEEK.next_open(ms(2024, 1, 6, 12, 0)), Some(ms(2024, 1, 7, 21, 0)));
    // from mid-week, the next close is Friday 22:00 UTC
    assert_eq!(FX_WEEK.next_close(ms(2024, 1, 3, 12, 0)), Some(ms(2024, 1, 5, 22, 0)));
    // already open / already closed answer "now"
    let open_now = ms(2024, 1, 3, 12, 0);
    assert_eq!(FX_WEEK.next_open(open_now), Some(open_now));
    let closed_now = ms(2024, 1, 6, 12, 0);
    assert_eq!(FX_WEEK.next_close(closed_now), Some(closed_now));
    // the Sunday-open segment and Monday's segment are CONTIGUOUS across the week wrap, so a
    // Sunday-evening close scan runs through Monday to the following Friday rather than
    // stopping at the week boundary.
    assert_eq!(FX_WEEK.next_close(ms(2024, 1, 7, 22, 0)), Some(ms(2024, 1, 12, 22, 0)));
}

/// US equities: 13:30–21:00 UTC (the EDT∪EST union), weekdays only.
#[test]
fn us_equity_regular_session_bounds_and_weekend() {
    assert!(!US_EQUITY_REGULAR.is_open(ms(2024, 1, 3, 13, 29)));
    assert!(US_EQUITY_REGULAR.is_open(ms(2024, 1, 3, 13, 30)), "union open edge (EDT 09:30)");
    assert!(US_EQUITY_REGULAR.is_open(ms(2024, 1, 3, 20, 59)));
    assert!(!US_EQUITY_REGULAR.is_open(ms(2024, 1, 3, 21, 0)), "union close edge (EST 16:00)");
    // overnight
    assert!(!US_EQUITY_REGULAR.is_open(ms(2024, 1, 3, 2, 0)));
    // weekend
    assert!(!US_EQUITY_REGULAR.is_open(ms(2024, 1, 6, 15, 0)), "Saturday");
    assert!(!US_EQUITY_REGULAR.is_open(ms(2024, 1, 7, 15, 0)), "Sunday");
    // all five weekdays are open at 15:00 UTC
    for d in 1..=5 {
        assert!(US_EQUITY_REGULAR.is_open(ms(2024, 1, d, 15, 0)), "weekday {d}");
    }
}

#[test]
fn us_equity_next_open_skips_the_weekend() {
    // Friday after the close → Monday's open
    assert_eq!(US_EQUITY_REGULAR.next_open(ms(2024, 1, 5, 22, 0)), Some(ms(2024, 1, 8, 13, 30)));
    // Thursday after the close → Friday's open
    assert_eq!(US_EQUITY_REGULAR.next_open(ms(2024, 1, 4, 22, 0)), Some(ms(2024, 1, 5, 13, 30)));
    // inside the session → this session's close
    assert_eq!(US_EQUITY_REGULAR.next_close(ms(2024, 1, 3, 15, 0)), Some(ms(2024, 1, 3, 21, 0)));
}

/// The known limitation, pinned so it cannot be forgotten: no holiday database, so a US market
/// holiday reads OPEN. 2024-12-25 (Christmas) was a Wednesday; NYSE was closed.
#[test]
fn holidays_are_not_modeled_and_read_as_open() {
    assert!(
        US_EQUITY_REGULAR.is_open(ms(2024, 12, 25, 15, 0)),
        "holiday calendars are a deliberate deferral (see the module doc)"
    );
}

// --- the registry ---

/// [`session_for`] is the VENUE-ONLY default: single-session venues get their row; the
/// mixed-asset venues (alpaca/ibkr) get `ALWAYS_OPEN` on purpose (venue alone can't pick a
/// session — the (venue, asset-class) resolver does, tested in `vike-catalog`). One arm per
/// roster venue, so a new venue cannot slip in unclassified.
#[test]
fn venue_only_default_classes_every_roster_venue() {
    // `#[rustfmt::skip]`: a `just new-venue` marker at the TAIL of a bracketed literal is
    // re-indented by rustfmt once a row ending in a trailing `//` comment is generated above
    // it, which defeats `--remove`. Gated by `crates/vike-ops/tests/venues/new_venue_gate/rustfmt_rule.rs`'s
    // `a_trailing_comment_marker_is_rustfmt_skipped_unless_a_recognised_sibling_follows`.
    #[rustfmt::skip]
        let rows: &[(&str, SessionCalendar)] = &[
            ("binance", CRYPTO_24_7),
            ("bybit", CRYPTO_24_7),
            ("okx", CRYPTO_24_7),
            ("deribit", CRYPTO_24_7),
            ("aster", CRYPTO_24_7),
            ("hyperliquid", CRYPTO_24_7),
            ("polymarket", CRYPTO_24_7),
            ("oanda", FX_WEEK),
            ("ig", FX_WEEK),
            ("fxcm", FX_WEEK),
            ("dukascopy", FX_WEEK),
            ("ctrader", FX_WEEK),
            // mixed-asset venues: venue alone is insufficient ⇒ fail-permissive
            ("alpaca", SessionCalendar::ALWAYS_OPEN),
            ("ibkr", SessionCalendar::ALWAYS_OPEN),
            // vike:new-venue:row ("{venue}", SessionCalendar::ALWAYS_OPEN), // TODO(new-venue: {venue}): match the arm above
        ];
    assert_eq!(rows.len(), vike_model::VENUES.len(), "one declared row per roster venue");
    for &v in vike_model::VENUES {
        let (_, want) = rows
            .iter()
            .find(|(rv, _)| *rv == v)
            .unwrap_or_else(|| panic!("no SessionCalendar row declared for roster venue {v}"));
        assert_eq!(
            session_for(crate::venue_of(v)),
            *want,
            "{v}: venue-only default must serve its declared row"
        );
    }
    // the restricting equity session is NOT reachable by venue alone — that is the fix
    assert_ne!(session_for(Venue::Alpaca), US_EQUITY_REGULAR);
    assert_ne!(session_for(Venue::Ibkr), US_EQUITY_REGULAR);
}

/// [`is_crypto_native`] is THE set of crypto exchanges, and [`session_for`]'s 24/7 books are that set
/// plus the one documented exception, polymarket. Pinned by NAME, because the calendars cannot say:
/// [`CRYPTO_24_7`] equals [`SessionCalendar::ALWAYS_OPEN`] by value, so a venue-only default of
/// "24/7" is indistinguishable from the fail-permissive one and a value comparison would pass for
/// every roster venue. A venue joining the set, or the exception changing, is an edit to this test.
#[test]
fn the_crypto_native_set_is_pinned_and_polymarket_is_the_one_24_7_book_outside_it() {
    let mut native: Vec<&str> = vike_model::VENUES
        .iter()
        .copied()
        .filter(|v| is_crypto_native(crate::venue_of(v)))
        .collect();
    native.sort_unstable();
    assert_eq!(native, ["aster", "binance", "bybit", "deribit", "hyperliquid", "okx"]);
    for v in &native {
        assert_eq!(
            session_for(crate::venue_of(v)),
            CRYPTO_24_7,
            "{v}: a crypto exchange's book is 24/7"
        );
    }
    // the one difference from `session_for`'s 24/7 books: a prediction market, no derivatives listed
    assert!(!is_crypto_native(Venue::Polymarket));
    assert_eq!(session_for(Venue::Polymarket), CRYPTO_24_7);
    // fail-permissive on a name the set does not know, like every resolver here
    assert!(!is_crypto_native(Venue::User));
}

/// The fail-PERMISSIVE fallback — the deliberate inversion of `venue_caps`'s fail-closed one.
#[test]
fn unknown_venue_is_always_open() {
    assert_eq!(session_for(Venue::User), SessionCalendar::ALWAYS_OPEN);
    // ...at every minute, including the FX weekend and a US holiday
    for t in [ms(2024, 1, 6, 12, 0), ms(2024, 12, 25, 15, 0), ms(2024, 1, 3, 3, 0)] {
        assert!(venue_is_open(Venue::User, t), "an unknown venue must never be blocked");
    }
    assert_eq!(SessionCalendar::default(), SessionCalendar::ALWAYS_OPEN);
}

#[test]
fn venue_is_open_matches_the_calendar_query() {
    let weekend = ms(2024, 1, 6, 12, 0);
    assert!(!venue_is_open(Venue::Dukascopy, weekend));
    assert!(venue_is_open(Venue::Binance, weekend));
    // alpaca is a mixed-asset venue: venue alone can't restrict it, so the venue-only surface
    // reports open even on a Saturday. The (venue, asset-class) resolver is what closes it.
    assert!(venue_is_open(Venue::Alpaca, weekend));
    for v in vike_model::VENUES {
        assert_eq!(
            venue_is_open(crate::venue_of(v), weekend),
            session_for(crate::venue_of(v)).is_open(weekend),
            "{v}"
        );
    }
}

#[test]
fn state_mirrors_is_open() {
    let weekend = ms(2024, 1, 6, 12, 0);
    assert_eq!(FX_WEEK.state(weekend), SessionCalendarState::Closed);
    assert_eq!(CRYPTO_24_7.state(weekend), SessionCalendarState::Open);
}

// --- structural invariants every row must hold ---

#[test]
fn every_row_has_ascending_non_overlapping_in_range_segments() {
    for (name, cal) in [
        ("ALWAYS_OPEN", SessionCalendar::ALWAYS_OPEN),
        ("CRYPTO_24_7", CRYPTO_24_7),
        ("FX_WEEK", FX_WEEK),
        ("US_EQUITY_REGULAR", US_EQUITY_REGULAR),
        ("SHARE_WEEKDAYS", SHARE_WEEKDAYS),
    ] {
        let mut previous_end = 0;
        for s in cal.segments {
            assert!(s.start_min < s.end_min, "{name}: empty/inverted segment {s:?}");
            assert!(s.start_min >= previous_end, "{name}: segments must ascend, got {s:?}");
            assert!(
                (0..=WEEK_MINUTES).contains(&s.end_min) && s.start_min >= 0,
                "{name}: segment {s:?} out of the week"
            );
            previous_end = s.end_min;
        }
        assert!(!cal.tz.is_empty(), "{name}: tz provenance must be recorded");
    }
}

/// `next_open`/`next_close` agree with `is_open` at and just before every boundary they
/// report, for every row — the property that keeps the scan and the predicate one law.
#[test]
fn scan_results_agree_with_is_open() {
    let base = ms(2024, 1, 1, 0, 0);
    for cal in [CRYPTO_24_7, FX_WEEK, US_EQUITY_REGULAR, SHARE_WEEKDAYS] {
        for k in (0..WEEK_MINUTES).step_by(37) {
            let t = base + k * MIN;
            if let Some(o) = cal.next_open(t) {
                assert!(cal.is_open(o), "next_open({t}) = {o} is not open");
                assert!(o >= t);
                if o > t {
                    assert!(!cal.is_open(o - MIN), "next_open({t}) = {o} is not the FIRST open");
                }
            }
            if let Some(c) = cal.next_close(t) {
                assert!(!cal.is_open(c), "next_close({t}) = {c} is not closed");
                assert!(c >= t);
                if c > t {
                    assert!(cal.is_open(c - MIN), "next_close({t}) = {c} is not the FIRST close");
                }
            }
        }
    }
}

// --- the exact (civil) query: the live door's closed-market note reads it, never the fill gate ---

/// The US daylight-saving dates, pinned to the instant: second Sunday of March at 02:00 EST
/// (07:00 UTC) and first Sunday of November at 02:00 EDT (06:00 UTC), for the years around the
/// week of the note's brief (a leap year, and a year whose March Sunday is the 14th).
#[test]
fn new_york_offset_changes_at_the_us_dst_instants() {
    for (y, march, nov) in [(2024, 10, 3), (2025, 9, 2), (2026, 8, 1), (2027, 14, 7)] {
        assert_eq!(new_york_utc_offset_min(ms(y, 3, march, 6, 59)), 300, "{y}: still EST");
        assert_eq!(new_york_utc_offset_min(ms(y, 3, march, 7, 0)), 240, "{y}: EDT from 07:00 UTC");
        assert_eq!(new_york_utc_offset_min(ms(y, 11, nov, 5, 59)), 240, "{y}: still EDT");
        assert_eq!(new_york_utc_offset_min(ms(y, 11, nov, 6, 0)), 300, "{y}: EST from 06:00 UTC");
        assert_eq!(new_york_utc_offset_min(ms(y, 7, 1, 12, 0)), 240, "{y}: midsummer");
        assert_eq!(new_york_utc_offset_min(ms(y, 1, 15, 12, 0)), 300, "{y}: midwinter");
    }
}

/// The UK's summer-time dates, pinned to the instant: 01:00 UTC on the last Sunday of March and of
/// October, both edges half-open (the start is summer time, the end is not), for 2025 and 2026.
#[test]
fn uk_summer_time_changes_at_0100_utc_on_the_last_sundays_of_march_and_october() {
    for (y, march, october) in [(2025, 30, 26), (2026, 29, 25)] {
        let (starts, ends) = (ms(y, 3, march, 1, 0), ms(y, 10, october, 1, 0));
        assert_eq!(uk_summer_time(y), (starts, ends), "{y}");
        assert!(!in_uk_summer_time(starts - 1), "{y}: still winter time the ms before");
        assert!(in_uk_summer_time(starts), "{y}: summer time from 01:00 UTC, inclusive");
        assert!(in_uk_summer_time(ends - 1), "{y}: still summer time the ms before");
        assert!(!in_uk_summer_time(ends), "{y}: winter time from 01:00 UTC, the end excluded");
        assert!(in_uk_summer_time(ms(y, 7, 1, 12, 0)), "{y}: midsummer");
        assert!(!in_uk_summer_time(ms(y, 1, 15, 12, 0)), "{y}: midwinter");
    }
}

/// The New York close, in UTC, either side of the November 2026 change (clocks go back on Sunday
/// 1 November): Friday 30 October 17:00 EDT is 21:00 UTC, and the Sunday 1 November reopen at
/// 17:00 EST is 22:00 UTC. The union row says OPEN for the hour after each, which is what the exact
/// query must not.
#[test]
fn fx_week_exact_boundaries_either_side_of_the_november_2026_change() {
    // Friday 30 Oct, EDT: the week closes at 21:00 UTC, not the union's 22:00
    assert!(FX_WEEK.is_open_civil(ms(2026, 10, 30, 20, 59)));
    assert!(!FX_WEEK.is_open_civil(ms(2026, 10, 30, 21, 0)), "17:00 EDT = 21:00 UTC closes it");
    assert!(!FX_WEEK.is_open_civil(ms(2026, 10, 30, 21, 59)));
    assert!(FX_WEEK.is_open(ms(2026, 10, 30, 21, 30)), "the union row leaves that hour open");
    // Sunday 1 Nov, EST (the clocks went back at 06:00 UTC): it reopens at 22:00 UTC, not 21:00
    assert!(!FX_WEEK.is_open_civil(ms(2026, 11, 1, 21, 0)));
    assert!(!FX_WEEK.is_open_civil(ms(2026, 11, 1, 21, 59)));
    assert!(FX_WEEK.is_open_civil(ms(2026, 11, 1, 22, 0)), "17:00 EST = 22:00 UTC reopens it");
    assert!(FX_WEEK.is_open(ms(2026, 11, 1, 21, 30)), "the union row opens an hour early");
    // the first full week on standard time: Friday 6 Nov closes at 22:00 UTC, Sunday 8 Nov opens at 22:00
    assert!(FX_WEEK.is_open_civil(ms(2026, 11, 6, 21, 59)));
    assert!(!FX_WEEK.is_open_civil(ms(2026, 11, 6, 22, 0)));
    assert!(!FX_WEEK.is_open_civil(ms(2026, 11, 8, 21, 59)));
    assert!(FX_WEEK.is_open_civil(ms(2026, 11, 8, 22, 0)));
    // the week wrap is not a boundary: Sunday evening runs straight into Monday
    assert!(FX_WEEK.is_open_civil(ms(2026, 11, 8, 23, 59)));
    assert!(FX_WEEK.is_open_civil(ms(2026, 11, 9, 0, 0)));
}

/// …and either side of the March 2026 change (clocks go forward on Sunday 8 March at 07:00 UTC):
/// Friday 6 March is still EST (closes 22:00 UTC) and the reopen that Sunday is 17:00 EDT = 21:00 UTC.
#[test]
fn fx_week_exact_boundaries_either_side_of_the_march_2026_change() {
    assert!(FX_WEEK.is_open_civil(ms(2026, 3, 6, 21, 59)), "EST: the close is 22:00 UTC");
    assert!(!FX_WEEK.is_open_civil(ms(2026, 3, 6, 22, 0)));
    assert!(!FX_WEEK.is_open_civil(ms(2026, 3, 8, 20, 59)), "EDT: the reopen is 21:00 UTC");
    assert!(FX_WEEK.is_open_civil(ms(2026, 3, 8, 21, 0)));
    // and the Friday after it closes at 21:00 UTC
    assert!(FX_WEEK.is_open_civil(ms(2026, 3, 13, 20, 59)));
    assert!(!FX_WEEK.is_open_civil(ms(2026, 3, 13, 21, 0)));
}

/// The reopen the note names: from a closed instant, the first open instant in civil time.
#[test]
fn next_open_civil_names_the_real_reopen() {
    assert_eq!(
        FX_WEEK.next_open_civil(ms(2026, 10, 30, 21, 30)),
        Some(ms(2026, 11, 1, 22, 0)),
        "Friday 30 Oct, closed: reopens Sunday 1 Nov 22:00 UTC (EST)"
    );
    assert_eq!(
        FX_WEEK.next_open_civil(ms(2026, 3, 6, 22, 30)),
        Some(ms(2026, 3, 8, 21, 0)),
        "Friday 6 Mar, closed: reopens Sunday 8 Mar 21:00 UTC (EDT), the 47-hour weekend"
    );
    assert_eq!(
        FX_WEEK.next_open_civil(ms(2026, 10, 28, 12, 0)),
        Some(ms(2026, 10, 28, 12, 0)),
        "open now answers now"
    );
    assert_eq!(
        US_EQUITY_REGULAR.next_open_civil(ms(2026, 10, 30, 21, 0)),
        Some(ms(2026, 11, 2, 14, 30)),
        "Friday after the close: Monday 2 Nov, 09:30 EST = 14:30 UTC"
    );
}

/// US equities, 09:30-16:00 New York: 13:30-20:00 UTC under EDT, 14:30-21:00 under EST, and the
/// first Monday after each change reads the new offset.
#[test]
fn us_equity_exact_session_follows_the_daylight_saving_offset() {
    // EDT, Wednesday 1 July 2026
    assert!(!US_EQUITY_REGULAR.is_open_civil(ms(2026, 7, 1, 13, 29)));
    assert!(US_EQUITY_REGULAR.is_open_civil(ms(2026, 7, 1, 13, 30)));
    assert!(US_EQUITY_REGULAR.is_open_civil(ms(2026, 7, 1, 19, 59)));
    assert!(!US_EQUITY_REGULAR.is_open_civil(ms(2026, 7, 1, 20, 0)), "16:00 EDT = 20:00 UTC");
    // EST, Wednesday 7 January 2026
    assert!(!US_EQUITY_REGULAR.is_open_civil(ms(2026, 1, 7, 14, 29)), "09:30 EST = 14:30 UTC");
    assert!(US_EQUITY_REGULAR.is_open_civil(ms(2026, 1, 7, 14, 30)));
    assert!(US_EQUITY_REGULAR.is_open_civil(ms(2026, 1, 7, 20, 59)));
    assert!(!US_EQUITY_REGULAR.is_open_civil(ms(2026, 1, 7, 21, 0)));
    // Monday 2 Nov 2026, the first session after the clocks went back
    assert!(!US_EQUITY_REGULAR.is_open_civil(ms(2026, 11, 2, 14, 29)));
    assert!(US_EQUITY_REGULAR.is_open_civil(ms(2026, 11, 2, 14, 30)));
    // Monday 9 Mar 2026, the first session after they went forward
    assert!(!US_EQUITY_REGULAR.is_open_civil(ms(2026, 3, 9, 13, 29)));
    assert!(US_EQUITY_REGULAR.is_open_civil(ms(2026, 3, 9, 13, 30)));
    // the weekend is closed all day
    assert!(!US_EQUITY_REGULAR.is_open_civil(ms(2026, 7, 4, 15, 0)));
}

/// The narrowing is derived from the rows, so check it against an INDEPENDENT statement of the
/// civil week: every minute of 2026, for both New-York-quoted rows, against the New York local
/// clock read straight off `new_york_utc_offset_min` (FX: closed from Friday 17:00 to Sunday 17:00
/// local; equities: Monday-Friday 09:30-16:00 local).
#[test]
fn the_exact_query_is_the_new_york_local_week_every_minute_of_2026() {
    let from = ms(2026, 1, 1, 0, 0);
    let to = ms(2027, 1, 1, 0, 0);
    let mut t = from;
    while t < to {
        let local = week_minute(t - new_york_utc_offset_min(t) * MIN);
        let fx = !(4 * DAY_MINUTES + 17 * 60..6 * DAY_MINUTES + 17 * 60).contains(&local);
        let eq = local < 5 * DAY_MINUTES && (570..960).contains(&(local % DAY_MINUTES));
        assert_eq!(FX_WEEK.is_open_civil(t), fx, "FX at {t}");
        assert_eq!(US_EQUITY_REGULAR.is_open_civil(t), eq, "equity at {t}");
        t += MIN;
    }
}

/// A calendar quoted in another zone, and the 24/7 one, answer exactly as `is_open` does.
#[test]
fn a_calendar_outside_new_york_is_its_own_union_answer() {
    const UTC_ROW: SessionCalendar = SessionCalendar {
        tz: "UTC",
        segments: &[
            SessionCalendarSegment::new(60, 120),
            SessionCalendarSegment::new(DAY_MINUTES, 2 * DAY_MINUTES),
        ],
        day_start_min: 0,
    };
    let base = ms(2026, 11, 2, 0, 0);
    for k in (0..WEEK_MINUTES).step_by(7) {
        assert_eq!(UTC_ROW.is_open_civil(base + k * MIN), UTC_ROW.is_open(base + k * MIN));
    }
    assert!(CRYPTO_24_7.is_open_civil(ms(2026, 10, 31, 12, 0)), "crypto is open on a Saturday");
    assert_eq!(CRYPTO_24_7.next_open_civil(ms(2026, 10, 31, 12, 0)), Some(ms(2026, 10, 31, 12, 0)));
}

/// **An FX venue logs in only while the FX week is open** (owner ruling 2026-11-13). A Saturday, a Friday 22:30
/// and a Sunday 20:59 hold the login back to Sunday 21:00 UTC; the last minute before the close, the open itself
/// and a weekday let it through; a crypto venue and the mixed-asset ibkr (its `session_for` is not the FX week)
/// are never held.
#[test]
fn an_fx_venue_logs_in_only_while_the_fx_week_is_open() {
    let open = ms(2026, 11, 15, 21, 0);
    let mut fx: Vec<&str> = vike_model::VENUES
        .iter()
        .copied()
        .filter(|v| session_for(crate::venue_of(v)) == FX_WEEK)
        .collect();
    fx.sort_unstable();
    assert_eq!(fx, ["ctrader", "dukascopy", "fxcm", "ig", "oanda"], "the FX roster");
    for venue in fx {
        let held = |at: i64| fx_login_closed_until(crate::venue_of(venue), at);
        assert_eq!(held(ms(2026, 11, 14, 12, 0)), Some(open), "{venue} Saturday");
        assert_eq!(held(ms(2026, 11, 13, 22, 30)), Some(open), "{venue} Friday 22:30");
        assert_eq!(held(ms(2026, 11, 15, 20, 59)), Some(open), "{venue} Sunday 20:59");
        assert_eq!(held(ms(2026, 11, 13, 21, 59)), None, "{venue} Friday 21:59");
        assert_eq!(held(open), None, "{venue} at the open");
        assert_eq!(held(ms(2026, 11, 11, 12, 0)), None, "{venue} Wednesday");
    }
    for venue in [
        Venue::Binance,
        Venue::Hyperliquid,
        Venue::Polymarket,
        Venue::Ibkr,
        Venue::Alpaca,
        Venue::User,
    ] {
        assert_eq!(fx_login_closed_until(venue, ms(2026, 11, 14, 12, 0)), None, "{venue} Saturday");
    }
    assert_eq!(fx_login_closed_words(open), "FX market closed: login at 2026-11-15T21:00:00Z");
}

/// **A retry ladder never lands a login inside the closed window, and waits ONCE to the open.** A pause that ends
/// while the market is open is untouched; one that ends after Friday 22:00 (a drop at 21:58, a 10-minute pause), or
/// that starts inside the window (a drop at Friday 22:30), becomes the one wait to Sunday 21:00 UTC. A crypto venue's
/// pause is never held.
#[test]
fn a_pause_that_would_land_a_login_in_the_closed_window_waits_for_the_open() {
    use std::time::Duration;
    let nov = |day: u32, hour: i64, minute: i64| ms(2026, 11, day, hour, minute);
    let open = nov(15, 21, 0);
    let ten_minutes = Duration::from_secs(600);
    let wait_to_open =
        |from: i64| Duration::from_millis(u64::try_from(open - from).expect("before the open"));
    assert_eq!(
        fx_login_held_pause(Venue::Fxcm, ten_minutes, nov(11, 12, 0)),
        ten_minutes,
        "a Wednesday"
    );
    assert_eq!(
        fx_login_held_pause(Venue::Fxcm, ten_minutes, nov(13, 21, 40)),
        ten_minutes,
        "it lands at 21:50, still open"
    );
    assert_eq!(
        fx_login_held_pause(Venue::Ctrader, ten_minutes, nov(13, 21, 58)),
        wait_to_open(nov(13, 21, 58))
    );
    assert_eq!(
        fx_login_held_pause(Venue::Ig, Duration::from_secs(1), nov(13, 22, 30)),
        wait_to_open(nov(13, 22, 30))
    );
    assert_eq!(
        fx_login_held_pause(Venue::Dukascopy, Duration::ZERO, nov(14, 12, 0)),
        wait_to_open(nov(14, 12, 0))
    );
    assert_eq!(
        fx_login_held_pause(Venue::Oanda, ten_minutes, nov(15, 20, 55)),
        ten_minutes,
        "it lands at 21:05, open"
    );
    assert_eq!(
        fx_login_held_pause(Venue::Binance, ten_minutes, nov(14, 12, 0)),
        ten_minutes,
        "crypto is never held"
    );
}

/// **Which paper accounts follow a market clock comes from the table, not a list** ([`paper_waits_for_open`]): on a
/// closed Saturday a `paper` account of every roster venue whose session closes waits, until that session's open, and
/// only at the `paper` tier; today those are exactly the FX week's venues, and on a Wednesday none waits.
#[test]
fn a_paper_account_waits_for_the_open_exactly_on_the_venues_whose_session_closes() {
    let (saturday, wednesday, open) =
        (ms(2026, 11, 14, 12, 0), ms(2026, 11, 11, 12, 0), ms(2026, 11, 15, 21, 0));
    let paper = Some(vike_model::AccountTier::Paper);
    for &venue in Venue::BRIDGES {
        let session = session_for(venue);
        let closes = !session.is_open(saturday);
        assert_eq!(closes, session == FX_WEEK, "{venue}: only the FX week closes today");
        assert_eq!(paper_waits_for_open(paper, venue, saturday), closes.then_some(open), "{venue}");
        assert_eq!(paper_waits_for_open(paper, venue, wednesday), None, "{venue}");
        for tier in [Some(vike_model::AccountTier::Demo), Some(vike_model::AccountTier::Live), None]
        {
            assert_eq!(paper_waits_for_open(tier, venue, saturday), None, "{venue} {tier:?}");
        }
    }
}

// ---- stored gaps judged as trading time (`SessionCalendar::trading_gaps`) ----------------------

/// The store's inclusive range of the whole UTC days `y-m-d0 ..= y-m-d1`.
fn days(y: i64, m: u32, d0: u32, d1: u32) -> (i64, i64) {
    (ms(y, m, d0, 0, 0), ms(y, m, d1, 0, 0) + 86_400_000 - 1)
}

const ONE_MINUTE_BARS: Option<i64> = Some(60_000);
const DAILY_BARS: Option<i64> = Some(86_400_000);

/// An FX series whose only holes are weekends (Saturday alone, and Saturday with the closed hours of
/// Sunday before the 21:00 UTC open) has no gap: dukascopy listed 618 such "gaps" on one pair.
#[test]
fn an_fx_series_with_only_weekend_holes_has_no_gap() {
    // 2026-11-14 and 2026-11-07 are Saturdays.
    let weekends = [days(2026, 11, 14, 14), days(2026, 11, 7, 7)];
    assert_eq!(FX_WEEK.trading_gaps(&weekends, ONE_MINUTE_BARS), Vec::new());
    assert_eq!(FX_WEEK.trading_gaps(&weekends, None), Vec::new(), "a tick tape too");
}

/// A missing Wednesday inside the FX week is one gap, and a weekend beside it is trimmed off its end.
#[test]
fn a_missing_fx_wednesday_is_one_gap() {
    let wednesday = days(2026, 11, 11, 11);
    assert_eq!(FX_WEEK.trading_gaps(&[wednesday], ONE_MINUTE_BARS), vec![wednesday]);
    // Thursday 12 to Saturday 14: the Saturday is closed all day, so the gap ends with the Friday.
    let trimmed = FX_WEEK.trading_gaps(&[days(2026, 11, 12, 14)], ONE_MINUTE_BARS);
    assert_eq!(trimmed, vec![days(2026, 11, 12, 13)]);
}

/// A US share skips its weekend and a lone exchange holiday (Thanksgiving, Thursday 2026-11-26: one
/// whole session missing alone, the shape a holiday leaves), but two missing sessions are a gap.
#[test]
fn a_us_share_skips_weekends_and_an_exchange_holiday() {
    let weekend = days(2026, 11, 21, 22);
    let thanksgiving = days(2026, 11, 26, 26);
    for bars in [ONE_MINUTE_BARS, DAILY_BARS] {
        assert_eq!(US_EQUITY_REGULAR.trading_gaps(&[weekend, thanksgiving], bars), Vec::new());
    }
    let two_sessions = days(2026, 11, 17, 18);
    assert_eq!(US_EQUITY_REGULAR.trading_gaps(&[two_sessions], DAILY_BARS), vec![two_sessions]);
}

/// A share CFD whose row names no region runs whole weekdays: a series with only weekend holes has no
/// gap, and a missing Wednesday is one gap, at the minute and at the day.
#[test]
fn a_share_cfd_skips_weekends_and_counts_a_missing_wednesday() {
    let weekends = [days(2026, 11, 14, 15), days(2026, 11, 7, 8)];
    let wednesday = days(2026, 11, 11, 11);
    for bars in [ONE_MINUTE_BARS, DAILY_BARS, None] {
        assert_eq!(SHARE_WEEKDAYS.trading_gaps(&weekends, bars), Vec::new(), "{bars:?}");
        assert_eq!(SHARE_WEEKDAYS.trading_gaps(&[wednesday], bars), vec![wednesday], "{bars:?}");
    }
}

/// A 24/7 market has no closed day: its missing Saturday stays a gap.
#[test]
fn a_crypto_series_still_counts_a_saturday_hole() {
    let saturday = days(2026, 11, 14, 14);
    assert_eq!(CRYPTO_24_7.trading_gaps(&[saturday], ONE_MINUTE_BARS), vec![saturday]);
}

/// Daily FX bars are dated by the 17:00 New York roll, Sunday to Thursday on one venue and Monday to
/// Friday on another, so a week leaves a Friday or a Sunday evening with no bar of its own: neither is a
/// gap. A missing Thursday (a full day of trading) is.
#[test]
fn daily_fx_bars_leave_no_gap_over_the_weekend_label_shift() {
    // Friday 13 + Saturday 14 (Sunday-to-Thursday labels), Saturday 14 + Sunday 15 (Monday-to-Friday).
    let label_shifts = [days(2026, 11, 13, 14), days(2026, 11, 14, 15)];
    assert_eq!(FX_WEEK.trading_gaps(&label_shifts, DAILY_BARS), Vec::new());
    let thursday = days(2026, 11, 12, 12);
    assert_eq!(FX_WEEK.trading_gaps(&[thursday], DAILY_BARS), vec![thursday]);
}

/// **The FX days dated 25 December and 1 January are closed time to the judge of a missing stretch**, and nothing
/// else is: the FX day each side of them, a weekday FX day, and every other calendar keep their answer. The spans are
/// the ones oanda's `USDJPY` 1h left on the CI box (2026-12-21), the leading one cut at a run opened at 2024-01-01T00:00Z.
#[test]
fn the_fx_christmas_and_new_year_days_are_not_a_hole_and_a_weekday_fx_day_still_is() {
    let excused = |from: i64, to: i64| FX_WEEK.closed_or_one_session(from, to - 1);
    let christmas = (ms(2024, 12, 24, 22, 0), ms(2024, 12, 25, 22, 0));
    assert!(excused(christmas.0, christmas.1), "Christmas, a Wednesday");
    assert!(
        excused(ms(2023, 12, 31, 23, 0), ms(2024, 1, 1, 22, 0)),
        "New Year's Day, from inside it"
    );
    assert!(
        excused(ms(2023, 12, 29, 22, 0), ms(2024, 1, 1, 22, 0)),
        "a weekend into New Year's Day"
    );
    assert!(
        excused(ms(2020, 12, 24, 22, 0), ms(2020, 12, 27, 21, 0)),
        "a Christmas Friday into the weekend"
    );
    assert!(!excused(christmas.0, christmas.1 + 60 * MIN), "an hour of the 26th");
    assert!(!excused(christmas.0 - 60 * MIN, christmas.1), "an hour of the 24th");
    assert!(!excused(ms(2024, 12, 17, 22, 0), ms(2024, 12, 18, 22, 0)), "a weekday FX day");
    // 2025-12-25 is a Thursday: the Friday between it and the weekend is a trading day, not a holiday's session.
    assert!(!excused(ms(2025, 12, 25, 22, 0), ms(2025, 12, 26, 22, 0)), "the Friday after");
    assert!(!excused(ms(2025, 12, 24, 22, 0), ms(2025, 12, 26, 22, 0)), "Christmas and the Friday");
    // The open/closed answer lists no holiday, and no other calendar is touched.
    assert!(
        FX_WEEK.is_open_civil(ms(2024, 12, 25, 12, 0)) && FX_WEEK.is_open(ms(2024, 12, 25, 12, 0))
    );
    assert!(!SHARE_WEEKDAYS.closed_or_one_session(christmas.0, christmas.1 - 1));
    assert!(!CRYPTO_24_7.closed_or_one_session(christmas.0, christmas.1 - 1));
}

/// The date (days since 1970-01-01) of a UTC calendar day.
fn date(y: i64, mo: u32, d: u32) -> i64 {
    days_from_civil(y, mo, d)
}

/// **The FX trading day starts at 17:00 New York, each day by its own clock** (decision 0329): 22:00 UTC the evening
/// before in winter, 21:00 in summer; the day that holds a change of the clocks (a Sunday's: closed) is 23 hours long
/// in March and 25 in November, and the instant a day starts is that day's.
#[test]
fn the_fx_day_starts_at_17_new_york_in_both_seasons_and_across_both_changes() {
    use vike_marketdata::interval::MarketDay;
    let fx = FX_WEEK;
    assert_eq!(fx.day_start(ms(2024, 1, 8, 12, 0)), ms(2024, 1, 7, 22, 0), "winter Monday");
    assert_eq!(
        fx.trading_date(ms(2024, 1, 7, 22, 0)),
        date(2024, 1, 8),
        "Sunday 17:00 is Monday's"
    );
    assert_eq!(fx.trading_date(ms(2024, 1, 7, 21, 59)), date(2024, 1, 7));
    assert_eq!(fx.day_start(ms(2024, 7, 8, 12, 0)), ms(2024, 7, 7, 21, 0), "summer Monday");
    assert_eq!(fx.date_start(date(2024, 3, 9)), ms(2024, 3, 8, 22, 0));
    assert_eq!(fx.date_start(date(2024, 3, 10)), ms(2024, 3, 9, 22, 0));
    assert_eq!(fx.date_start(date(2024, 3, 11)), ms(2024, 3, 10, 21, 0), "23 hours after");
    assert_eq!(fx.date_start(date(2024, 11, 3)), ms(2024, 11, 2, 21, 0));
    assert_eq!(fx.date_start(date(2024, 11, 4)), ms(2024, 11, 3, 22, 0), "25 hours after");
    for d in date(2023, 12, 25)..date(2025, 1, 6) {
        let start = fx.date_start(d);
        assert_eq!(fx.trading_date(start), d, "{d} starts its own day");
        assert_eq!(
            fx.trading_date(start - 1),
            d - 1,
            "{d}: the instant before is the day before's"
        );
        assert_eq!(fx.day_start(start + 3_600_000), start);
    }
    // A US share's day is its date in New York; every row in UTC keeps the UTC day.
    assert_eq!(US_EQUITY_REGULAR.day_start(ms(2024, 1, 8, 15, 0)), ms(2024, 1, 8, 5, 0));
    assert_eq!(US_EQUITY_REGULAR.day_start(ms(2024, 3, 11, 15, 0)), ms(2024, 3, 11, 4, 0));
    assert_eq!(US_EQUITY_REGULAR.trading_date(ms(2024, 3, 11, 3, 59)), date(2024, 3, 10));
    for row in [CRYPTO_24_7, SessionCalendar::ALWAYS_OPEN, SHARE_WEEKDAYS] {
        assert!(row.starts_at_utc_midnight());
        assert_eq!(row.day_start(ms(2024, 3, 10, 21, 30)), ms(2024, 3, 10, 0, 0));
    }
    assert!(!FX_WEEK.starts_at_utc_midnight() && !US_EQUITY_REGULAR.starts_at_utc_midnight());
}

/// **The FX `4h` is OANDA's `H4`**: anchored on the FX day, a week's bars open at 22, 02, 06, 10, 14 and 18 UTC in
/// winter and an hour earlier in summer, and the first bar after the March weekend opens at Sunday 21:00 UTC, the
/// week's open. A day bar after the Saturday of a change opens at the next 17:00 New York (`bar_next_open`), a week
/// on seven New York days on; a crypto calendar keeps the epoch grid.
#[test]
fn the_fx_4h_opens_where_oanda_h4_does_and_a_day_keeps_17_new_york() {
    use vike_marketdata::interval::{bar_next_open, bar_open, bar_open_in};
    const H: i64 = 3_600_000;
    const DAY: i64 = 86_400_000;
    let opens = |from: i64| -> Vec<i64> {
        (0..24).map(|h| bar_open_in(from + h * H, 4 * H, &FX_WEEK)).collect()
    };
    let hour_of = |t: &i64| t.rem_euclid(DAY) / H;
    let mut winter: Vec<i64> = opens(ms(2024, 1, 9, 0, 0)).iter().map(hour_of).collect();
    winter.dedup();
    assert_eq!(winter, [22, 2, 6, 10, 14, 18, 22]);
    let mut summer: Vec<i64> = opens(ms(2024, 7, 9, 0, 0)).iter().map(hour_of).collect();
    summer.dedup();
    assert_eq!(summer, [21, 1, 5, 9, 13, 17, 21]);
    assert_eq!(bar_open_in(ms(2024, 3, 10, 21, 0), 4 * H, &FX_WEEK), ms(2024, 3, 10, 21, 0));
    assert_eq!(bar_next_open(ms(2024, 3, 10, 21, 0), 4 * H, &FX_WEEK), ms(2024, 3, 11, 1, 0));
    // Day bars: Saturday 17:00 EST + a day = Sunday 17:00 EDT; Saturday 17:00 EDT + a day = Sunday 17:00 EST.
    assert_eq!(bar_next_open(ms(2024, 3, 9, 22, 0), DAY, &FX_WEEK), ms(2024, 3, 10, 21, 0));
    assert_eq!(bar_next_open(ms(2024, 11, 2, 21, 0), DAY, &FX_WEEK), ms(2024, 11, 3, 22, 0));
    assert_eq!(bar_next_open(ms(2024, 3, 11, 21, 0), DAY, &FX_WEEK), ms(2024, 3, 12, 21, 0));
    assert_eq!(bar_next_open(ms(2024, 3, 8, 22, 0), 7 * DAY, &FX_WEEK), ms(2024, 3, 15, 21, 0));
    // A bar a venue rolls at UTC midnight is not on the FX day's grid (the core then keeps the plain step).
    assert_ne!(bar_open_in(ms(2024, 3, 11, 0, 0), DAY, &FX_WEEK), ms(2024, 3, 11, 0, 0));
    let t = ms(2024, 3, 9, 22, 0);
    assert_eq!(bar_open_in(t, 4 * H, &CRYPTO_24_7), bar_open(t, 4 * H));
    assert_eq!(bar_next_open(t, DAY, &CRYPTO_24_7), t + DAY);
}

/// Each row a symbol's market resolves to is one market day kind and back (decision 0329): the FX week's day starts
/// at 17:00 New York whatever the season, the always-open rows and a calendar no row is are the UTC day, and the UTC
/// day's market day is the epoch grid's own.
#[test]
fn each_row_is_its_market_day_kind_and_back() {
    use vike_model::MarketDayKind;
    for kind in MarketDayKind::ALL {
        let day = market_day_of(kind);
        if kind != MarketDayKind::Utc {
            let row = [FX_WEEK, US_EQUITY_REGULAR, SHARE_WEEKDAYS]
                .into_iter()
                .find(|row| row.market_day_kind() == kind)
                .expect("a row of every kind but the UTC day's");
            assert_eq!(format!("{day:?}"), format!("{row:?}"), "{kind:?} is its row");
        }
    }
    for open in [CRYPTO_24_7, SessionCalendar::ALWAYS_OPEN] {
        assert_eq!(open.market_day_kind(), MarketDayKind::Utc);
    }
    let bespoke = SessionCalendar { day_start_min: 60, ..SessionCalendar::ALWAYS_OPEN };
    assert_eq!(
        bespoke.market_day_kind(),
        MarketDayKind::Utc,
        "a calendar no row is keeps the UTC day"
    );
    let utc = market_day_of(MarketDayKind::Utc);
    assert!(utc.starts_at_utc_midnight());
    assert_eq!(format!("{utc:?}"), "MarketDayUtc");
    let fx = market_day_of(MarketDayKind::FxWeek);
    // 2024-01-08 (winter) starts on Sunday at 22:00 UTC, 2024-07-08 (summer) at 21:00 UTC: 17:00 New York both.
    let date = |y, m, d| days_from_civil(y, m, d);
    assert_eq!(fx.date_start(date(2024, 1, 8)), ms(2024, 1, 7, 22, 0));
    assert_eq!(fx.date_start(date(2024, 7, 8)), ms(2024, 7, 7, 21, 0));
}

/// **The published closures are well-formed and extend only the FX week** (RISK-5): every row is half-open on whole
/// minutes, a venue's rows ascend without overlapping, every row's venue runs [`FX_WEEK`] (the stock-holiday question
/// is a separate table), and each row STARTS while the weekly row is open: a row wholly inside a weekend would add
/// nothing, and one that starts in the weekend is a mistyped date.
#[test]
fn the_published_closures_are_half_open_ascending_and_extend_the_fx_week() {
    for (i, row) in SESSION_CLOSURES.iter().enumerate() {
        assert!(row.start_ms() < row.end_ms(), "row {i}: {row:?}");
        assert_eq!(session_for(row.venue), FX_WEEK, "row {i} is off the FX week: {row:?}");
        assert!(FX_WEEK.is_open_civil(row.start_ms()), "row {i} starts in a weekend: {row:?}");
        assert!(row.covers(row.start_ms()) && !row.covers(row.end_ms()), "row {i} is half-open");
        assert!(!row.covers(row.start_ms() - 1), "row {i}");
        for next in SESSION_CLOSURES[i + 1..].iter().filter(|r| r.venue == row.venue) {
            assert!(row.end_ms() <= next.start_ms(), "rows of {} overlap or descend", row.venue);
        }
    }
}

/// **Each venue's rows, to the minute, as its notice states them** (oanda in New York time, ig in UK time, both
/// converted to UTC in December), and every other venue publishes none: the 24 December early closes, the two
/// Friday holidays through to the weekly close, and the instant each venue's table ends.
#[test]
fn the_year_end_closures_are_each_venues_own() {
    let closed = |venue, y, mo, d, h, mi| session_closure_covers(venue, ms(y, mo, d, h, mi));
    // oanda: "Early close at 16:59" Eastern on the 24th and the 31st, "Closed" on the 25th and the 1st.
    assert!(
        !closed(Venue::Oanda, 2026, 12, 24, 21, 58) && closed(Venue::Oanda, 2026, 12, 24, 21, 59)
    );
    assert!(
        closed(Venue::Oanda, 2026, 12, 25, 21, 59) && !closed(Venue::Oanda, 2026, 12, 25, 22, 0)
    );
    assert!(!closed(Venue::Oanda, 2026, 12, 31, 21, 58) && closed(Venue::Oanda, 2027, 1, 1, 15, 0));
    // ig: "FX closes at 10pm" UK on the 24th and the 31st, "All markets are closed" on the 25th and the 1st.
    assert!(!closed(Venue::Ig, 2026, 12, 24, 21, 59) && closed(Venue::Ig, 2026, 12, 24, 22, 0));
    assert!(closed(Venue::Ig, 2027, 1, 1, 21, 59) && !closed(Venue::Ig, 2027, 1, 1, 22, 0));
    // The weekly row takes over at the Friday close, and Boxing Day (Monday 28th) is no FX closure on either.
    assert!(!FX_WEEK.is_open_civil(ms(2026, 12, 25, 22, 0)));
    assert!(!closed(Venue::Oanda, 2026, 12, 28, 12, 0) && !closed(Venue::Ig, 2026, 12, 28, 12, 0));
    assert_eq!(session_closures_end(Venue::Oanda), Some(ms(2027, 1, 1, 22, 0)));
    assert_eq!(session_closures_end(Venue::Ig), Some(ms(2027, 1, 1, 22, 0)));
    for venue in Venue::ALL {
        if !matches!(venue, Venue::Oanda | Venue::Ig) {
            assert_eq!(session_closures_end(venue), None, "{venue} published no row");
            assert!(!session_closure_covers(venue, ms(2027, 1, 1, 15, 0)), "{venue}");
        }
    }
}

/// **Past a venue's last row a holiday reads OPEN** (the table ending is not "no more holidays"): Christmas Eve and
/// New Year's Day of the next year close nothing in the table, so the link dead-man is armed on them as before.
#[test]
fn past_a_venues_last_row_a_holiday_reads_open() {
    for venue in [Venue::Oanda, Venue::Ig] {
        let end = session_closures_end(venue).expect("a row");
        assert!(!session_closure_covers(venue, end));
        for t in [ms(2027, 12, 24, 15, 0), ms(2027, 12, 24, 22, 0), ms(2027, 12, 31, 22, 0)] {
            assert!(!session_closure_covers(venue, t), "{venue} at {t}");
        }
    }
}
