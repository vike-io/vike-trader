//! The file: what its rows become, the `1d` stamps, the closed-market rows and its strict format.

use crate::history::csv::{is_new_york_close, ny_close_utc_hour};
use crate::history::week_walk::market_closed;

use super::*;

// ── what a file becomes ─────────────────────────────────────────────────────────────────────────

/// **The side convention: the MID, per price.** The first row of a real week, computed by hand from
/// the CSV line `03/02/2025 22:00:00.000,1.04025,1.04025,1.04018,1.04018,1.04075,1.04075,1.04067,
/// 1.04067`. Volume is the codec's "none" and the store-dropped `bid`/`ask` stay `None`.
#[test]
fn a_winter_week_head_is_stored_as_mid_bars_with_no_volume() {
    let bars = parsed(M1_2025_10, Grain::M1);
    assert_eq!(bars.len(), 360);
    let first = &bars[0];
    assert_eq!(first.timestamp, at(2025, 3, 2, 22, 0));
    assert_eq!(first.open, (1.04025 + 1.04075) / 2.0);
    assert_eq!(first.high, (1.04025 + 1.04075) / 2.0);
    assert_eq!(first.low, (1.04018 + 1.04067) / 2.0);
    assert_eq!(first.close, (1.04018 + 1.04067) / 2.0);
    assert_eq!(first.volume, 0.0);
    assert!(bars.windows(2).all(|w| w[0].timestamp < w[1].timestamp), "strictly increasing");
}

/// **The column mapping, on a row where every price differs.** The first row of a file has open equal
/// to high and low equal to close on both sides, so a swapped mapping reads the same there and the test
/// above cannot see it. This is row 6 of the same real file, `03/02/2025 22:05:00.000,1.04037,1.0404,
/// 1.04019,1.04021,1.04055,1.04056,1.04048,1.0405` — bid O/H/L/C then ask O/H/L/C, all eight distinct —
/// and ALL FOUR mids are asserted, so any permutation of the O/H/L/C columns, or of bid against ask,
/// moves at least one of them. (Shown red against a source that swaps high and low: the lane run in the
/// report.)
#[test]
fn every_price_of_a_row_where_all_eight_differ_lands_in_its_own_column() {
    let bars = parsed(M1_2025_10, Grain::M1);
    let row = &bars[5];
    assert_eq!(row.timestamp, at(2025, 3, 2, 22, 5));
    assert_eq!(row.open, (1.04037 + 1.04055) / 2.0, "open is bid open + ask open");
    assert_eq!(row.high, (1.0404 + 1.04056) / 2.0, "high is bid high + ask high");
    assert_eq!(row.low, (1.04019 + 1.04048) / 2.0, "low is bid low + ask low");
    assert_eq!(row.close, (1.04021 + 1.0405) / 2.0, "close is bid close + ask close");
    assert!(row.low < row.open && row.open < row.high && row.low < row.close);
}

/// A JPY pair keeps its three decimals (the mid of two 3-decimal prices), and a row whose bid side is
/// all four prices apart and whose ask side differs from its bid: row 4 of the real USDJPY file,
/// `03/02/2025 22:10:00.000,150.673,150.684,150.646,150.683,150.737,150.737,150.714,150.724`.
#[test]
fn a_yen_pair_is_parsed_with_its_own_decimals_in_the_right_columns() {
    let bars = parsed(M1_USDJPY_2025_10, Grain::M1);
    assert_eq!(bars[0].timestamp, at(2025, 3, 2, 22, 7));
    assert_eq!(bars[0].open, (150.728 + 150.777) / 2.0);
    assert_eq!(bars[0].close, (150.685 + 150.77) / 2.0);
    let row = &bars[3];
    assert_eq!(row.timestamp, at(2025, 3, 2, 22, 10));
    assert_eq!(row.open, (150.673 + 150.737) / 2.0);
    assert_eq!(row.high, (150.684 + 150.737) / 2.0);
    assert_eq!(row.low, (150.646 + 150.714) / 2.0);
    assert_eq!(row.close, (150.683 + 150.724) / 2.0);
}

/// The weekly open moves with US summer time (22:00 UTC, then 21:xx after 9 March 2025), and the
/// parser reads the file's own UTC stamps without a calendar rule of its own.
#[test]
fn the_weekly_open_moves_with_us_summer_time_and_the_stamps_are_taken_as_utc() {
    assert_eq!(parsed(M1_2025_10, Grain::M1)[0].timestamp, at(2025, 3, 2, 22, 0));
    assert_eq!(parsed(M1_2025_11, Grain::M1)[0].timestamp, at(2025, 3, 9, 21, 6));
}

#[test]
fn an_h1_week_has_hour_marks() {
    let bars = parsed(H1_2026_40, Grain::H1);
    assert_eq!(bars.len(), 120);
    assert_eq!(bars[0].timestamp, at(2026, 10, 4, 21, 0));
    assert!(bars.iter().all(|b| b.timestamp % 3_600_000 == 0));
}

// ── trap (c): D1 stamps are 17:00 New York ─────────────────────────────────────────────────────

/// A real D1 year holds both seasons AND both switch weekends, and every stamp passes the rule:
/// 22:00 UTC in winter, 21:00 UTC in US summer time — including the Saturday 7 March stamp (still
/// winter) and the Sunday 8 March one (summer began that day).
#[test]
fn d1_stamps_are_17_00_new_york_in_both_seasons() {
    let bars = parsed(D1_2020, Grain::D1);
    assert_eq!(bars.len(), 311);
    let has = |ts| bars.iter().any(|b| b.timestamp == ts);
    assert!(has(at(2020, 1, 2, 22, 0)), "a January stamp is 22:00 UTC");
    assert!(has(at(2020, 7, 14, 21, 0)), "a July stamp is 21:00 UTC");
    assert!(has(at(2020, 3, 7, 22, 0)) && has(at(2020, 3, 8, 21, 0)), "the March switch");
    assert!(has(at(2020, 10, 31, 21, 0)) && has(at(2020, 11, 1, 22, 0)), "the November switch");
    assert!(bars.iter().all(|b| is_new_york_close(b.timestamp)));
}

#[test]
fn new_york_17_00_is_21_utc_in_summer_time_and_22_otherwise() {
    let hour = |y, m, d| ny_close_utc_hour(day(y, m, d));
    // 2020: summer time from Sunday 8 March to Saturday 31 October.
    assert_eq!(hour(2020, 3, 7), Some(22));
    assert_eq!(hour(2020, 3, 8), Some(21));
    assert_eq!(hour(2020, 10, 31), Some(21));
    assert_eq!(hour(2020, 11, 1), Some(22));
    // 2021: from Sunday 14 March to Saturday 6 November.
    assert_eq!(hour(2021, 3, 13), Some(22));
    assert_eq!(hour(2021, 3, 14), Some(21));
    assert_eq!(hour(2021, 11, 6), Some(21));
    assert_eq!(hour(2021, 11, 7), Some(22));
    assert_eq!(hour(2020, 1, 15), Some(22));
    assert_eq!(hour(2020, 7, 15), Some(21));
    // 2007, the rule's first year: from Sunday 11 March to Saturday 3 November.
    assert_eq!(hour(2007, 1, 1), Some(22));
    assert_eq!(hour(2007, 3, 10), Some(22));
    assert_eq!(hour(2007, 3, 11), Some(21));
    assert_eq!(hour(2007, 11, 3), Some(21));
    assert_eq!(hour(2007, 11, 4), Some(22));
    // Before 2007 the US rule differed, so nothing is claimed: not its own switch days (2 April,
    // 29 October 2006), not the ones the 2007 rule would give, not its last day.
    assert_eq!(hour(2006, 7, 1), None);
    for (m, d) in [(4, 2), (10, 29), (3, 12), (11, 5), (12, 31)] {
        assert_eq!(hour(2006, m, d), None, "2006-{m}-{d}");
    }
}

/// A D1 row at any other instant — the winter hour in July, or midnight — fails the whole file: a
/// file whose convention changed is refused, not stored shifted.
#[test]
fn a_d1_stamp_at_another_instant_refuses_the_file() {
    let prices = "1.1,1.2,1.0,1.1,1.1,1.2,1.0,1.1";
    for stamp in ["07/14/2020 22:00:00.000", "07/14/2020 00:00:00.000", "01/02/2020 21:00:00.000"] {
        let err =
            parse_csv(&format!("{HEADER}\r\n{stamp},{prices}\r\n"), Grain::D1).expect_err(stamp);
        let off_the_close =
            RefusalFxcmArchiveFile::NotNewYorkClose { row: 2, stamp: stamp.to_string() };
        assert_eq!(err, off_the_close, "{stamp}");
    }
    // ...and the same stamp is fine in an m1 file, which has no such rule.
    assert!(
        parse_csv(&format!("{HEADER}\r\n07/14/2020 22:00:00.000,{prices}\r\n"), Grain::M1).is_ok()
    );
}

/// **The `1d` Saturday-stamped bars are the WEEKEND GAP, and they are dropped knowing that.** The real
/// 2020 file has 311 rows, 51 of them stamped on a Saturday. They are not slivers: each OPENS at the
/// previous bar's close and CLOSES at the next bar's open (equal to the digit, so exactly), and their
/// range is the gap's own path — 48 of the 51 are over five pips wide on the mid and the widest is
/// 70.7 pips (2020-03-07, 1.12871 to 1.13578). Dropping them leaves 260 bars, none on a Saturday; the
/// Friday-to-Monday jump stays visible between the kept bars (the Sunday-stamped bar opens 70+ pips
/// from the Friday-session close), and what is lost is the gap's own extremes: the 2020-03-14 bar's low
/// is below the next session's low. The Sunday-stamped bar is Monday's session and stays.
#[test]
fn the_weekend_gap_bars_stamped_on_saturday_are_dropped_and_the_jump_stays_visible() {
    let raw = parsed(D1_2020, Grain::D1);
    let is_saturday = |b: &Bar| weekday(b.timestamp.div_euclid(MS_PER_DAY)) == 5;
    let saturdays: Vec<usize> = (0..raw.len()).filter(|&i| is_saturday(&raw[i])).collect();
    assert_eq!((raw.len(), saturdays.len()), (311, 51));

    // They are the gap: open == the previous bar's close, close == the next bar's open, in all 51.
    for &i in &saturdays {
        assert_eq!(
            raw[i].open,
            raw[i - 1].close,
            "{}: opens at the Friday session's close",
            raw[i].timestamp
        );
        assert_eq!(
            raw[i].close,
            raw[i + 1].open,
            "{}: closes at the next session's open",
            raw[i].timestamp
        );
    }
    // ...and their range is the gap, not nothing: 48 over five pips, the widest 70.7.
    let range = |i: usize| raw[i].high - raw[i].low;
    assert_eq!(saturdays.iter().filter(|&&i| range(i) > 0.0005).count(), 48);
    let widest = saturdays.iter().copied().max_by(|&a, &b| range(a).total_cmp(&range(b))).unwrap();
    assert_eq!(raw[widest].timestamp, at(2020, 3, 7, 22, 0));
    assert_eq!(raw[widest].low, (1.12855 + 1.12887) / 2.0);
    assert_eq!(raw[widest].high, (1.13569 + 1.13587) / 2.0);
    assert!((0.0070..0.0071).contains(&range(widest)), "{}", range(widest));

    let url = format!("{ARCHIVE}/D1/EURUSD/2020.csv.gz");
    let mut wire = FakeWire::with(&[(url.clone(), D1_2020)]);
    let bars =
        fetch_over(&mut wire, "EURUSD", "1d", at(2020, 1, 1, 0, 0), at(2021, 1, 1, 0, 0)).unwrap();
    assert_eq!(wire.asked, [url]);
    assert_eq!(bars.len(), 260);
    assert!(bars.iter().all(|b| weekday(b.timestamp.div_euclid(MS_PER_DAY)) != 5));
    assert!(
        bars.iter().any(|b| b.timestamp == at(2020, 1, 5, 22, 0)),
        "the Sunday-stamped bar stays"
    );
    assert!(
        !bars.iter().any(|b| b.timestamp == at(2020, 1, 4, 22, 0)),
        "the Saturday gap bar goes"
    );

    // The jump is still there between the kept bars of 2020-03-06/08: the Friday-session close and the
    // next session's open are 70+ pips apart.
    let at_timestamp = |ts: i64| bars.iter().find(|b| b.timestamp == ts).expect("a kept bar");
    let thursday_stamped = at_timestamp(at(2020, 3, 5, 22, 0));
    let sunday_stamped = at_timestamp(at(2020, 3, 8, 21, 0));
    assert!(sunday_stamped.open - thursday_stamped.close > 0.0065);

    // What the drop costs: the 2020-03-14 gap bar's low is below the next kept session's low.
    let march_14 = raw.iter().find(|b| b.timestamp == at(2020, 3, 14, 21, 0)).expect("the gap bar");
    let next_kept = at_timestamp(at(2020, 3, 15, 21, 0));
    assert!(march_14.low < next_kept.low, "the gap's own extreme is not kept");
}

/// A yearly file keeping fewer than `D1_MIN_ROWS` bars is a truncated year, not stored as the year —
/// and the real full year, right above it, passes. Both directions.
#[test]
fn a_1d_year_is_judged_by_the_bars_it_keeps() {
    let full = gz_text(D1_2020);
    let head: String = full.lines().take(151).map(|l| format!("{l}\r\n")).collect();
    let url = format!("{ARCHIVE}/D1/EURUSD/2020.csv.gz");
    let mut wire = FakeWire::with(&[(url.clone(), gz(&head).as_slice())]);
    let err = fetch_over(&mut wire, "EURUSD", "1d", at(2020, 1, 1, 0, 0), at(2021, 1, 1, 0, 0))
        .unwrap_err();
    let (count, listed, _, _) = holes(&err);
    let kept = open_rows(parsed(&gz(&head), Grain::D1), Grain::D1).len();
    let short = RefusalFxcmArchiveFile::TruncatedYear { bars: kept }.to_string();
    assert!(count == 1 && listed.contains("year 2020") && listed.contains(&short), "{err}");
    // (150 raw rows keep at most 150 bars, under the floor; the whole real year keeps 260 and passes
    // in the test above.)
}

/// **The 2019 `D1` files pad every price with a leading space** (`D1/USDJPY/2019.csv.gz`, and EURUSD's and
/// GBPUSD's: all 311 rows, `01/01/2019 22:00:00.000, 109.68400, 109.68400, ...`), which used to refuse the
/// whole year (`row 2: bad price " 109.68400"`) and with it every `1d` window touching 2019. Whitespace around
/// a price is forgiven; nothing else is. The fixture is the real header and first five rows as served.
#[test]
fn a_d1_file_that_pads_every_price_with_a_space_is_read() {
    assert!(gz_text(D1_2019_PADDED_HEAD).contains(", 109.68400, 109.68400,"), "the file as served");
    let bars = parsed(D1_2019_PADDED_HEAD, Grain::D1);
    assert_eq!(bars.len(), 5);
    // `01/01/2019 22:00:00.000, 109.68400, 109.68400, 108.70900, 108.87400, 109.69000, 109.69000, 108.70900, 108.89900`
    let first = &bars[0];
    assert_eq!(first.timestamp, at(2019, 1, 1, 22, 0));
    assert_eq!(first.open, (109.684 + 109.69) / 2.0);
    assert_eq!(first.high, (109.684 + 109.69) / 2.0);
    assert_eq!(first.low, (108.709 + 108.709) / 2.0);
    assert_eq!(first.close, (108.874 + 108.899) / 2.0);
    // `01/02/2019 22:00:00.000, 108.87400, 108.89900, 104.65600, 107.65600, 108.89900, 108.91900, 104.87600, 107.67800`
    let second = &bars[1];
    assert_eq!(second.timestamp, at(2019, 1, 2, 22, 0));
    assert_eq!(second.open, (108.874 + 108.899) / 2.0);
    assert_eq!(second.high, (108.899 + 108.919) / 2.0);
    assert_eq!(second.low, (104.656 + 104.876) / 2.0);
    assert_eq!(second.close, (107.656 + 107.678) / 2.0);

    // The same padding over a whole real year (2020's, every price given a leading space as 2019's are)
    // loads through a fetch exactly as the unpadded one does.
    let padded: String = gz_text(D1_2020)
        .lines()
        .enumerate()
        .map(|(n, line)| {
            if n == 0 {
                format!("{line}\r\n")
            } else {
                format!("{}\r\n", line.replacen(',', ", ", 8))
            }
        })
        .collect();
    assert!(padded.contains(", 1.") && !padded.contains(",1."), "every price is padded");
    let url = format!("{ARCHIVE}/D1/EURUSD/2020.csv.gz");
    let window = (at(2020, 1, 1, 0, 0), at(2021, 1, 1, 0, 0));
    let mut wire = FakeWire::with(&[(url.clone(), gz(&padded).as_slice())]);
    let loaded = fetch_over(&mut wire, "EURUSD", "1d", window.0, window.1).unwrap();
    let mut wire = FakeWire::with(&[(url, D1_2020)]);
    let plain = fetch_over(&mut wire, "EURUSD", "1d", window.0, window.1).unwrap();
    let ohlc = |bars: &[Bar]| -> Vec<_> {
        bars.iter().map(|b| (b.timestamp, b.open, b.high, b.low, b.close)).collect()
    };
    assert_eq!(loaded.len(), 260);
    assert_eq!(ohlc(&loaded), ohlc(&plain));

    // Only whitespace is forgiven: a price that is not a positive number is still refused, padded or not,
    // and a space INSIDE a number is not a number.
    let row = |first: &str| {
        format!("{HEADER}\r\n03/02/2025 22:00:00.000,{first},1.2,1.0,1.1,1.1,1.2,1.0,1.1\r\n")
    };
    for good in [" 1.1", "1.1 ", " 1.1 ", "\t1.1"] {
        assert!(parse_csv(&row(good), Grain::M1).is_ok(), "{good:?}");
    }
    for bad in [" x", " 0", " NaN", " inf", " -1.1", " ", "1. 1", "1 .1"] {
        assert!(parse_csv(&row(bad), Grain::M1).is_err(), "{bad:?}");
    }
}

/// A file's bytes as text, to cut a real fixture down.
fn gz_text(bytes: &[u8]) -> String {
    let mut text = String::new();
    GzDecoder::new(bytes).read_to_string(&mut text).expect("a fixture is gzip text");
    text
}

// ── rows stamped while the market is shut ────────────────────────────────────────────────────────

/// The closed window is Friday 17:00 New York to Sunday 17:00 New York — 21:00 UTC in US summer time,
/// 22:00 otherwise — and all of Saturday. Each edge is tested one minute either side, in both seasons
/// and on the weekends the clocks change.
#[test]
fn the_market_is_shut_from_the_friday_close_to_the_sunday_open_in_both_seasons() {
    let shut = |y, mo, d, h, mi| market_closed(at(y, mo, d, h, mi));
    // Summer (2025-07): Friday 11th closes 21:00, Sunday 13th opens 21:00.
    assert!(!shut(2025, 7, 11, 20, 59) && shut(2025, 7, 11, 21, 0));
    assert!(shut(2025, 7, 13, 20, 59) && !shut(2025, 7, 13, 21, 0));
    // Winter (2025-01): Friday 10th closes 22:00, Sunday 12th opens 22:00.
    assert!(!shut(2025, 1, 10, 21, 59) && shut(2025, 1, 10, 22, 0));
    assert!(shut(2025, 1, 12, 21, 59) && !shut(2025, 1, 12, 22, 0));
    // The Friday before the March switch is still winter, the Sunday of it is summer already.
    assert!(!shut(2025, 3, 7, 21, 59) && shut(2025, 3, 7, 22, 0));
    assert!(shut(2025, 3, 9, 20, 59) && !shut(2025, 3, 9, 21, 0));
    // The Friday before the November switch is still summer, the Sunday of it is winter already.
    assert!(!shut(2025, 10, 31, 20, 59) && shut(2025, 10, 31, 21, 0));
    assert!(shut(2025, 11, 2, 21, 59) && !shut(2025, 11, 2, 22, 0));
    // All of Saturday, and the open week around it.
    assert!(shut(2025, 7, 12, 0, 0) && shut(2025, 7, 12, 23, 59));
    assert!(!shut(2025, 7, 9, 3, 0) && !shut(2025, 7, 14, 0, 0));
    // Before the DST rule is known (2007) a Friday or Sunday instant is left alone; a Saturday is not.
    assert!(!market_closed(at(2006, 7, 7, 23, 0)) && market_closed(at(2006, 7, 8, 12, 0)));
}

/// The real `1h` week that ends on a Saturday: 122 rows, the last two stamped Saturday 08:00 and 09:00
/// UTC (flat bars, a 6.6-pip spread). The 120 rows of the open week remain, the last one Friday 20:00
/// (summer: the close is 21:00), and the two flat bars are not stored.
#[test]
fn the_saturday_rows_of_a_real_week_are_dropped() {
    let raw = parsed(H1_2024_18, Grain::H1);
    assert_eq!((raw.len(), raw[121].timestamp), (122, at(2024, 5, 4, 9, 0)));
    let kept = open_rows(raw, Grain::H1);
    assert_eq!(kept.len(), 120);
    assert_eq!(kept[119].timestamp, at(2024, 5, 3, 20, 0));
    assert!(kept.iter().all(|b| !market_closed(b.timestamp)));

    let url = weekly_url("H1", "EURUSD", 2024, 18);
    let mut wire = FakeWire::with(&[(url.clone(), H1_2024_18)]);
    let week = fetch_over(&mut wire, "EURUSD", "1h", at(2024, 4, 28, 21, 0), at(2024, 5, 4, 23, 0))
        .unwrap();
    assert_eq!((week.len(), week[119].timestamp), (120, at(2024, 5, 3, 20, 0)));
}

/// The truncated `2025/26`'s rows to Saturday 21:00 are shut-market rows too: what is kept ends at the
/// Friday close, whatever the file claims.
#[test]
fn a_1m_week_loses_its_friday_close_and_saturday_rows() {
    let raw = parsed(M1_2025_26_TRUNCATED, Grain::M1);
    let kept = open_rows(raw.clone(), Grain::M1);
    assert!(kept.len() < raw.len() && !kept.is_empty());
    assert!(
        kept.iter().all(|b| b.timestamp < at(2025, 6, 27, 21, 0)),
        "summer: the Friday close is 21:00"
    );
    assert_eq!(raw.last().map(|b| b.timestamp), Some(at(2025, 6, 28, 21, 0)));
}

/// **The 2012 close-stamp rule has its evidence in the repo.** The tail of the real `m1/EURUSD/2012/4`
/// (its last twenty rows, fetched 2026-10-20) ends with a bar stamped Friday 2012-01-27 22:00:00 UTC —
/// exactly the winter close, 17:00 New York — one minute after the last bar of the open week (21:59).
/// The map run found the same last bar in `m1` and `H1` of weeks 4 and 5 of 2012 (four files); this
/// excerpt is the one committed. The bar opens when the market has just shut, and is not kept.
#[test]
fn a_bar_stamped_exactly_at_the_friday_close_is_not_kept() {
    let raw = parsed(M1_2012_04_TAIL, Grain::M1);
    assert_eq!((raw.len(), raw[0].timestamp), (20, at(2012, 1, 27, 21, 41)));
    assert_eq!(raw[19].timestamp, at(2012, 1, 27, 22, 0), "the last row is stamped at the close");
    assert!(market_closed(raw[19].timestamp) && !market_closed(raw[18].timestamp));
    let kept = open_rows(raw, Grain::M1);
    assert_eq!((kept.len(), kept[18].timestamp), (19, at(2012, 1, 27, 21, 59)));
}

/// A window wholly inside the closed window holds nothing we keep, so it needs no file and is an empty
/// `Ok` (the one empty answer this source gives, and a true one: nothing there is ever stored).
#[test]
fn a_window_inside_the_closed_window_needs_no_file() {
    let mut wire = FakeWire::default();
    for (start, end) in [
        (at(2025, 3, 8, 0, 0), at(2025, 3, 8, 23, 59)), // a Saturday
        (at(2025, 3, 7, 23, 0), at(2025, 3, 9, 20, 59)), // Friday after the winter close to Sunday before the summer open
    ] {
        let bars = fetch_over(&mut wire, "EURUSD", "1m", start, end).unwrap();
        assert!(bars.is_empty());
    }
    assert!(wire.asked.is_empty());
}

// ── the file is held to its format ────────────────────────────────────────────────────────────

#[test]
fn a_drifted_or_damaged_file_fails_whole() {
    let row = "03/02/2025 22:00:00.000,1.1,1.2,1.0,1.1,1.1,1.2,1.0,1.1";
    let ok = |text: String| parse_csv(&text, Grain::M1);
    assert!(ok(format!("{HEADER}\r\n{row}\r\n")).is_ok());
    assert!(ok(format!("{HEADER}\r\n{row}\r\n\r\n")).is_ok(), "a blank trailing line");
    // The header drifted (a volume column appeared, or the order changed).
    assert!(matches!(
        ok(format!("{HEADER},Volume\r\n{row}\r\n")),
        Err(RefusalFxcmArchiveFile::UnexpectedHeader { .. })
    ));
    assert!(ok(format!("DateTime,BidOpen\r\n{row}\r\n")).is_err());
    // A price that is not a positive finite number, a short row, a date no calendar holds.
    for bad in [
        "03/02/2025 22:00:00.000,x,1.2,1.0,1.1,1.1,1.2,1.0,1.1",
        "03/02/2025 22:00:00.000,0,1.2,1.0,1.1,1.1,1.2,1.0,1.1",
        "03/02/2025 22:00:00.000,NaN,1.2,1.0,1.1,1.1,1.2,1.0,1.1",
        "03/02/2025 22:00:00.000,1.1,1.2,1.0,1.1,1.1,1.2,1.0",
        "02/31/2025 22:00:00.000,1.1,1.2,1.0,1.1,1.1,1.2,1.0,1.1",
        "2025-03-02 22:00:00,1.1,1.2,1.0,1.1,1.1,1.2,1.0,1.1",
        "03/02/2025 24:00:00.000,1.1,1.2,1.0,1.1,1.1,1.2,1.0,1.1",
    ] {
        assert!(ok(format!("{HEADER}\r\n{bad}\r\n")).is_err(), "{bad}");
    }
    // A repeated minute, and a minute that steps back.
    let later = "03/02/2025 22:01:00.000,1.1,1.2,1.0,1.1,1.1,1.2,1.0,1.1";
    assert!(matches!(
        ok(format!("{HEADER}\r\n{row}\r\n{row}\r\n")),
        Err(RefusalFxcmArchiveFile::NotAfter { row: 3, .. })
    ));
    assert!(matches!(
        ok(format!("{HEADER}\r\n{later}\r\n{row}\r\n")),
        Err(RefusalFxcmArchiveFile::NotAfter { row: 3, .. })
    ));
}

#[test]
fn a_body_that_is_not_gzip_or_expands_past_the_cap_is_refused() {
    assert!(matches!(
        decode(b"<html>blocked</html>", Grain::M1),
        Err(RefusalFxcmArchiveFile::NotGzip { .. })
    ));
    let err = decode_capped(M1_2025_10, Grain::M1, 1000).unwrap_err();
    assert_eq!(err, RefusalFxcmArchiveFile::DecompressesPast { cap: 1000 });
    assert!(decode_capped(&gz(&format!("{HEADER}\r\n")), Grain::M1, 1000).unwrap().is_empty());
}

/// Two files that overlap would store a minute twice (the store dedups by commit key, never by row).
#[test]
fn files_that_overlap_are_an_error_not_a_duplicate() {
    let mut out = parsed(M1_2025_10, Grain::M1);
    let again = parsed(M1_2025_10, Grain::M1);
    let err = append_window(&mut out, again, 0, i64::MAX, "x").unwrap_err();
    assert!(matches!(err, RefusalFxcmHistory::Overlap { .. }), "{err}");
}

/// A weekly file whose rows run past one trading week is not a weekly file.
#[test]
fn a_file_spanning_more_than_a_week_is_refused() {
    let text = format!(
        "{HEADER}\r\n03/02/2025 22:00:00.000,1.1,1.2,1.0,1.1,1.1,1.2,1.0,1.1\r\n\
         03/09/2025 22:00:00.000,1.1,1.2,1.0,1.1,1.1,1.2,1.0,1.1\r\n"
    );
    let mut wire = FakeWire::with(&[(weekly_url("m1", "EURUSD", 2025, 10), gz(&text).as_slice())]);
    let err = fetch_excerpts(&mut wire, "EURUSD", "1m", at(2025, 3, 3, 0, 0), at(2025, 3, 4, 0, 0))
        .unwrap_err();
    let past = RefusalFxcmHistory::File {
        url: weekly_url("m1", "EURUSD", 2025, 10),
        why: RefusalFxcmArchiveFile::PastOneWeek,
    };
    assert_eq!(err, past);
}
