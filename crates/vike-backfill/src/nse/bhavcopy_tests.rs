//! The bhavcopy parser against the files as NSE served them (`crate::testing`'s `NSE_*`, measured from the CI box on
//! 2026-12-21: the whole 1994-11-07 zip, the others trimmed to verbatim rows) and against inline files for the
//! shapes no real day holds (a quoted name, a BOM, a duplicate, an untraded row).

use super::*;
use crate::testing::{
    NSE_CM_19941107_ZIP, NSE_CM_20100104, NSE_CM_20240705, NSE_UDIFF_20240705, NSE_UDIFF_20240708,
    NSE_UDIFF_20241025, NSE_UDIFF_20241028, NSE_UDIFF_20250408, NSE_UDIFF_20250409,
    NSE_UDIFF_20261123, zip_of, zip_parts,
};

const OLD_HEADER: &str =
    "SYMBOL,SERIES,OPEN,HIGH,LOW,CLOSE,LAST,PREVCLOSE,TOTTRDQTY,TOTTRDVAL,TIMESTAMP,";
const UDIFF_HEADER: &str = "TradDt,BizDt,Sgmt,Src,FinInstrmTp,FinInstrmId,ISIN,TckrSymb,SctySrs,XpryDt,\
    FininstrmActlXpryDt,StrkPric,OptnTp,FinInstrmNm,OpnPric,HghPric,LwPric,ClsPric,LastPric,PrvsClsgPric,\
    UndrlygPric,SttlmPric,OpnIntrst,ChngInOpnIntrst,TtlTradgVol,TtlTrfVal,TtlNbOfTxsExctd,SsnId,NewBrdLotQty,\
    Rmks,Rsvd1,Rsvd2,Rsvd3,Rsvd4";

/// 00:00 UTC of a date.
fn ms(year: i64, month: u32, day: u32) -> i64 {
    days_from_civil(year, month, day) * MS_PER_DAY
}

/// One old-format line: the close is also the last, no ISIN column.
fn old_line(
    symbol: &str,
    series: &str,
    ohlc: [&str; 4],
    prev: &str,
    volume: &str,
    date: &str,
) -> String {
    let [o, h, l, c] = ohlc;
    format!("{symbol},{series},{o},{h},{l},{c},{c},{prev},{volume},0,{date},")
}

/// One unified-format line of the real 34 columns; `name` goes in as written (quotes and all).
fn udiff_line(
    date: &str,
    symbol: &str,
    series: &str,
    name: &str,
    ohlc: [&str; 4],
    prev: &str,
) -> String {
    let [o, h, l, c] = ohlc;
    format!(
        "{date},{date},CM,NSE,STK,1,INE000A01018,{symbol},{series},,,,,{name},{o},{h},{l},{c},{c},{prev},,{c},,,100,1.00,1,F1,1,,,,,"
    )
}

fn file(header: &str, lines: &[String]) -> String {
    let mut text = format!("{header}\n");
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    text
}

fn row<'a>(day: &'a BhavcopyDay, symbol: &str) -> &'a BhavcopyRow {
    day.rows.iter().find(|r| r.symbol == symbol).unwrap_or_else(|| panic!("no {symbol} in the day"))
}

fn symbols(day: &BhavcopyDay) -> Vec<&str> {
    day.rows.iter().map(|r| r.symbol.as_str()).collect()
}

/// The `why` of a `FileUnreadable` of `day`; any other answer fails the test.
fn unreadable(result: Result<BhavcopyDay, RefusalBackfillNse>, day: &str) -> String {
    match result {
        Err(RefusalBackfillNse::FileUnreadable { day: named, why }) => {
            assert_eq!(named, day);
            why
        }
        other => panic!("wanted FileUnreadable of {day}, got {other:?}"),
    }
}

#[test]
fn the_first_week_reads_its_bars_from_the_real_zip() {
    let day_ms = 784_166_400_000;
    assert_eq!(day_ms, ms(1994, 11, 7));
    let day = parse_zip(BhavcopyFormat::Cm, day_ms, NSE_CM_19941107_ZIP).expect("the real zip");
    assert_eq!(day.day_ms, day_ms);
    assert_eq!(
        row(&day, "RELIANCE").bar,
        Bar::ohlcv(day_ms, 396.0, 398.25, 393.0, 395.5, 58_700.0)
    );
    assert_eq!(row(&day, "RELIANCE").previous_close, 396.0);
    assert_eq!(row(&day, "ACC").bar, Bar::ohlcv(day_ms, 4530.0, 4600.0, 4500.0, 4600.0, 270.0));
    assert_eq!(row(&day, "ACC").previous_close, 4636.75);
    // Every row of that file is an `EQ` one (85 of them), and a file of 1994 states no ISIN.
    assert_eq!(day.rows.len(), 85);
    assert!(day.rows.iter().all(|r| r.series == KeptSeries::Eq && r.isin.is_none()));
    assert!(day.rows.windows(2).all(|w| w[0].symbol < w[1].symbol), "sorted by symbol");
}

#[test]
fn a_cm_row_closes_at_close_not_last() {
    let day_ms = ms(2010, 1, 4);
    let day = parse_csv(BhavcopyFormat::Cm, day_ms, NSE_CM_20100104).expect("2010-01-04");
    // RELIANCE's LAST was 1077.3: the bar closes at NSE's official CLOSE.
    assert_eq!(
        row(&day, "RELIANCE").bar,
        Bar::ohlcv(day_ms, 1091.1, 1091.1, 1021.85, 1075.5, 17_520_006.0)
    );
    assert_eq!(row(&day, "RELIANCE").previous_close, 1090.55);
    assert_eq!(row(&day, "ABHISHEK").series, KeptSeries::Be);
    // The `N1` row is a series that is kept out.
    assert_eq!(symbols(&day), ["ABHISHEK", "RELIANCE"]);
}

#[test]
fn the_overlap_day_reads_the_same_in_both_formats() {
    let day_ms = 1_720_137_600_000;
    assert_eq!(day_ms, ms(2024, 7, 5));
    let old = parse_csv(BhavcopyFormat::Cm, day_ms, NSE_CM_20240705).expect("old file");
    let unified =
        parse_csv(BhavcopyFormat::Udiff, day_ms, NSE_UDIFF_20240705).expect("unified file");
    assert_eq!(old, unified);
    assert_eq!(row(&old, "RELIANCE").bar.close, 3177.25);
    assert_eq!(row(&old, "RELIANCE").isin.as_deref(), Some("INE002A01018"));
    assert_eq!(
        symbols(&old),
        ["21STCENMGM", "ABSLBANETF", "ANSALAPI", "JISLDVREQS", "RELIANCE"],
        "SM, GS and N3 stay out"
    );
}

#[test]
fn a_udiff_file_reads_its_bars() {
    let day =
        parse_csv(BhavcopyFormat::Udiff, ms(2024, 7, 8), NSE_UDIFF_20240708).expect("2024-07-08");
    assert_eq!(
        row(&day, "RELIANCE").bar,
        Bar::ohlcv(1_720_396_800_000, 3178.0, 3217.6, 3165.05, 3201.8, 4_750_403.0)
    );
    assert_eq!(row(&day, "RELIANCE").previous_close, 3177.25);
    let day =
        parse_csv(BhavcopyFormat::Udiff, ms(2026, 11, 23), NSE_UDIFF_20261123).expect("2026-11-23");
    assert_eq!(
        row(&day, "RELIANCE").bar,
        Bar::ohlcv(1_795_392_000_000, 1381.0, 1390.0, 1346.9, 1351.0, 15_392_522.0)
    );
}

#[test]
fn only_the_kept_series_are_read() {
    let day =
        parse_csv(BhavcopyFormat::Udiff, ms(2026, 11, 23), NSE_UDIFF_20261123).expect("2026-11-23");
    let kept: Vec<(&str, KeptSeries)> =
        day.rows.iter().map(|r| (r.symbol.as_str(), r.series)).collect();
    assert_eq!(
        kept,
        [
            ("21STCENMGM", KeptSeries::Be),
            ("AGSTRA", KeptSeries::Bz),
            ("GOLD360", KeptSeries::Eq),
            ("JISLDVREQS", KeptSeries::Eq),
            ("RELIANCE", KeptSeries::Eq),
        ],
        "the SM (AATMAJ), GS (620GS2029) and N0 (114AFIL28A) rows are not read"
    );
}

#[test]
fn a_symbol_in_two_kept_series_keeps_the_eq_row() {
    let day_ms = ms(2024, 7, 8);
    let lines = [
        udiff_line("2024-07-08", "X", "BE", "X LTD", ["9", "9", "9", "9"], "9"),
        udiff_line("2024-07-08", "X", "EQ", "X LTD", ["10", "11", "9", "10.5"], "10"),
        udiff_line("2024-07-08", "X", "BZ", "X LTD", ["8", "8", "8", "8"], "8"),
        udiff_line("2024-07-08", "Y", "BZ", "Y LTD", ["5", "5", "5", "5"], "5"),
        udiff_line("2024-07-08", "Y", "BE", "Y LTD", ["6", "6", "6", "6"], "6"),
    ];
    let day = parse_csv(BhavcopyFormat::Udiff, day_ms, &file(UDIFF_HEADER, &lines)).expect("a day");
    assert_eq!(day.rows.len(), 2);
    assert_eq!((day.rows[0].symbol.as_str(), day.rows[0].series), ("X", KeptSeries::Eq));
    assert_eq!(day.rows[0].bar, Bar::ohlcv(day_ms, 10.0, 11.0, 9.0, 10.5, 100.0));
    assert_eq!((day.rows[1].symbol.as_str(), day.rows[1].series), ("Y", KeptSeries::Be));
}

#[test]
fn a_symbol_twice_in_one_series_refuses_the_day() {
    let line = udiff_line("2024-07-08", "X", "EQ", "X LTD", ["10", "11", "9", "10.5"], "10");
    let text = file(UDIFF_HEADER, &[line.clone(), line]);
    let why = unreadable(parse_csv(BhavcopyFormat::Udiff, ms(2024, 7, 8), &text), "2024-07-08");
    assert!(why.contains("X is listed twice in series EQ"), "{why}");
}

#[test]
fn a_quoted_name_with_a_comma_reads_the_prices_after_it() {
    let day_ms = ms(2024, 7, 8);
    let line = udiff_line(
        "2024-07-08",
        "FOO",
        "EQ",
        "\"FOO, BAR LTD\"",
        ["10.50", "11.00", "10.25", "10.75"],
        "10.40",
    );
    let day =
        parse_csv(BhavcopyFormat::Udiff, day_ms, &file(UDIFF_HEADER, &[line])).expect("a day");
    assert_eq!(row(&day, "FOO").bar, Bar::ohlcv(day_ms, 10.5, 11.0, 10.25, 10.75, 100.0));
    assert_eq!(row(&day, "FOO").previous_close, 10.4);
    // No file NSE served in the 18 measured holds a quote or a comma in a name: this shape is the guard.
}

#[test]
fn a_row_with_another_field_count_refuses_the_day() {
    // An UNquoted comma in a name shifts every column after it: the day is refused, never read shifted.
    let shifted =
        udiff_line("2024-07-08", "FOO", "EQ", "FOO, BAR LTD", ["10", "11", "9", "10"], "10");
    let why = unreadable(
        parse_csv(BhavcopyFormat::Udiff, ms(2024, 7, 8), &file(UDIFF_HEADER, &[shifted])),
        "2024-07-08",
    );
    assert!(why.contains("line 2 has 35 fields and the header 34"), "{why}");
    let short = "FOO,EQ,10,11,9,10,10,10,100,0,4-JAN-2010".to_string();
    let why = unreadable(
        parse_csv(BhavcopyFormat::Cm, ms(2010, 1, 4), &file(OLD_HEADER, &[short])),
        "2010-01-04",
    );
    assert!(why.contains("line 2 has 11 fields and the header 12"), "{why}");
}

#[test]
fn a_file_stating_another_day_is_refused() {
    let asked = ms(2024, 7, 5);
    assert_eq!(
        parse_csv(BhavcopyFormat::Udiff, asked, NSE_UDIFF_20240708),
        Err(RefusalBackfillNse::FileOfAnotherDay {
            day: "2024-07-05".to_string(),
            stated: "2024-07-08".to_string(),
        })
    );
    // The old file's `D-MON-YYYY` is worded as the same `YYYY-MM-DD`.
    assert_eq!(
        parse_csv(BhavcopyFormat::Cm, ms(2024, 7, 6), NSE_CM_20240705),
        Err(RefusalBackfillNse::FileOfAnotherDay {
            day: "2024-07-06".to_string(),
            stated: "2024-07-05".to_string(),
        })
    );
}

#[test]
fn a_stated_date_that_is_no_date_refuses_the_day() {
    for stated in ["32-JAN-2010", "4-JNA-2010", "4-JAN", "4-JAN-2010-1", "", "29-FEB-2010"] {
        let line = old_line("FOO", "EQ", ["10", "11", "9", "10"], "10", "5", stated);
        let why = unreadable(
            parse_csv(BhavcopyFormat::Cm, ms(2010, 1, 4), &file(OLD_HEADER, &[line])),
            "2010-01-04",
        );
        assert!(why.contains("is no date"), "{stated:?}: {why}");
    }
}

#[test]
fn a_value_that_is_no_number_or_no_column_refuses_the_day() {
    for bad in ["abc", "", "NaN", "inf"] {
        let line = old_line("FOO", "EQ", ["10", "11", "9", bad], "10", "5", "4-JAN-2010");
        let why = unreadable(
            parse_csv(BhavcopyFormat::Cm, ms(2010, 1, 4), &file(OLD_HEADER, &[line])),
            "2010-01-04",
        );
        assert!(why.contains("CLOSE") && why.contains("is no number"), "{bad:?}: {why}");
    }
    let header = "SYMBOL,SERIES,OPEN,HIGH,LOW,LAST,PREVCLOSE,TOTTRDQTY,TOTTRDVAL,TIMESTAMP,";
    let line = "FOO,EQ,10,11,9,10,10,5,50,4-JAN-2010,".to_string();
    let why = unreadable(
        parse_csv(BhavcopyFormat::Cm, ms(2010, 1, 4), &file(header, &[line])),
        "2010-01-04",
    );
    assert!(why.contains("the header has no column `CLOSE`"), "{why}");
}

#[test]
fn an_empty_file_is_refused() {
    let day_ms = ms(2024, 7, 8);
    for text in ["", "\u{feff}", "\n\n"] {
        unreadable(parse_csv(BhavcopyFormat::Udiff, day_ms, text), "2024-07-08");
    }
    let header_only = format!("{UDIFF_HEADER}\n");
    let why = unreadable(parse_csv(BhavcopyFormat::Udiff, day_ms, &header_only), "2024-07-08");
    assert!(why.contains("no data row"), "{why}");
    // Rows, but none of a kept series: a file of SME and bonds alone is no day of this provider.
    let sme =
        udiff_line("2024-07-08", "AATMAJ", "SM", "AATMAJ LTD", ["26", "27", "26", "27"], "26");
    let why = unreadable(
        parse_csv(BhavcopyFormat::Udiff, day_ms, &file(UDIFF_HEADER, &[sme])),
        "2024-07-08",
    );
    assert!(why.contains("no EQ, BE or BZ row"), "{why}");
}

#[test]
fn a_zip_not_holding_one_csv_is_refused() {
    let day_ms = ms(2010, 1, 4);
    let body = NSE_CM_20100104.as_bytes();
    // A good zip, written by the one zip writer, is read.
    let day =
        parse_zip(BhavcopyFormat::Cm, day_ms, &zip_of("cm04JAN2010bhav.csv", body)).expect("a zip");
    assert_eq!(symbols(&day), ["ABHISHEK", "RELIANCE"]);
    // Two `.csv` members, a member that is no `.csv`, and a member whose bytes do not hash to its CRC-32.
    for (zip, wants) in [
        (zip_parts("a.csv", 0, body, 0, 2), "2 of them .csv"),
        (zip_parts("a.txt", 0, body, 0, 1), "0 of them .csv"),
        (zip_parts("a.csv", 0, body, 0x1234_5678, 1), "damaged"),
    ] {
        let why = unreadable(parse_zip(BhavcopyFormat::Cm, day_ms, &zip), "2010-01-04");
        assert!(why.contains(wants), "{wants}: {why}");
    }
    // A cut download and bytes that are no zip.
    let cut = &NSE_CM_19941107_ZIP[..NSE_CM_19941107_ZIP.len() / 2];
    unreadable(parse_zip(BhavcopyFormat::Cm, ms(1994, 11, 7), cut), "1994-11-07");
    unreadable(parse_zip(BhavcopyFormat::Cm, day_ms, b"<html>403</html>"), "2010-01-04");
    // A zip of text that is not UTF-8.
    let why = unreadable(
        parse_zip(BhavcopyFormat::Cm, day_ms, &zip_of("a.csv", &[0xff, 0xfe, b'\n'])),
        "2010-01-04",
    );
    assert!(why.contains("not UTF-8"), "{why}");
}

#[test]
fn a_bom_and_padded_fields_read_as_plain() {
    let plain = file(
        OLD_HEADER,
        &[old_line("FOO", "EQ", ["10", "11", "9", "10.5"], "10", "300", "4-JAN-2010")],
    );
    let padded = "\u{feff} SYMBOL , SERIES ,OPEN,HIGH,LOW,CLOSE,LAST,PREVCLOSE,TOTTRDQTY,TOTTRDVAL, TIMESTAMP ,\r\n\
         \x20FOO , EQ , 10 ,11, 9 ,10.5,10.5, 10 , 300 ,0, 4-JAN-2010 ,\r\n\r\n";
    let day_ms = ms(2010, 1, 4);
    let expected = parse_csv(BhavcopyFormat::Cm, day_ms, &plain).expect("plain");
    assert_eq!(parse_csv(BhavcopyFormat::Cm, day_ms, padded).expect("padded"), expected);
    assert_eq!(row(&expected, "FOO").bar, Bar::ohlcv(day_ms, 10.0, 11.0, 9.0, 10.5, 300.0));
}

#[test]
fn an_untraded_row_is_skipped() {
    let day_ms = ms(2010, 1, 4);
    let lines = [
        // No volume (even with prices printed), and four zero prices (even with a volume): no trade.
        old_line("NOVOL", "EQ", ["10", "11", "9", "10"], "10", "0", "4-JAN-2010"),
        old_line("DEAD", "EQ", ["0", "0", "0", "0"], "10", "0", "4-JAN-2010"),
        old_line("ZEROED", "EQ", ["0", "0", "0", "0"], "10", "5", "4-JAN-2010"),
        old_line("LIVE", "EQ", ["10", "11", "9", "10"], "10", "5", "4-JAN-2010"),
    ];
    let day = parse_csv(BhavcopyFormat::Cm, day_ms, &file(OLD_HEADER, &lines)).expect("a day");
    assert_eq!(symbols(&day), ["LIVE"]);
    assert!(day.broken.is_empty(), "an untraded row is no broken one: {:?}", day.broken);
    // A file whose kept rows were all untraded is an empty day, not a refusal.
    let only_dead = old_line("DEAD", "EQ", ["0", "0", "0", "0"], "10", "0", "4-JAN-2010");
    let day =
        parse_csv(BhavcopyFormat::Cm, day_ms, &file(OLD_HEADER, &[only_dead])).expect("a day");
    assert!(day.rows.is_empty() && day.broken.is_empty());
}

/// A row that traded (a volume above 0) with a zero open, high, low or close is not stored and not dropped
/// silently: the day names it. Nothing is repaired.
#[test]
fn a_traded_row_with_a_zero_price_is_named_not_stored() {
    let day_ms = ms(2010, 1, 4);
    let lines = [
        old_line("ZOPEN", "BE", ["0", "11", "9", "10"], "10", "5", "4-JAN-2010"),
        old_line("ZLOW", "EQ", ["10", "11", "0", "10"], "10", "5", "4-JAN-2010"),
        old_line("ZCLOSE", "BZ", ["10", "11", "9", "0"], "10", "5", "4-JAN-2010"),
        // The broken BE row of a symbol whose EQ row is whole: the EQ row is stored, the BE one is named.
        old_line("BOTH", "EQ", ["10", "11", "9", "10"], "10", "5", "4-JAN-2010"),
        old_line("BOTH", "BE", ["0", "0", "0", "10"], "10", "5", "4-JAN-2010"),
        old_line("LIVE", "EQ", ["10", "11", "9", "10"], "10", "5", "4-JAN-2010"),
    ];
    let day = parse_csv(BhavcopyFormat::Cm, day_ms, &file(OLD_HEADER, &lines)).expect("a day");
    assert_eq!(symbols(&day), ["BOTH", "LIVE"]);
    assert_eq!(row(&day, "BOTH").series, KeptSeries::Eq);
    let named = |symbol: &str, series| (symbol.to_string(), series);
    assert_eq!(
        day.broken,
        [
            named("BOTH", KeptSeries::Be),
            named("ZCLOSE", KeptSeries::Bz),
            named("ZLOW", KeptSeries::Eq),
            named("ZOPEN", KeptSeries::Be),
        ],
        "sorted by symbol"
    );
    // The row measured on 2003-01-06 (AMTEKAUTO BE: open, high and low 0, close 193.7, 2,650 shares). It is the
    // file's only kept row, and the day still reads: an empty `rows` and the name.
    let amtek = "AMTEKAUTO,BE,0,0,0,193.7,469,193.45,2650,515067.5,6-JAN-2003,".to_string();
    let day =
        parse_csv(BhavcopyFormat::Cm, ms(2003, 1, 6), &file(OLD_HEADER, &[amtek])).expect("a day");
    assert!(day.rows.is_empty());
    assert_eq!(day.broken, [named("AMTEKAUTO", KeptSeries::Be)]);
}

#[test]
fn a_negative_price_or_volume_refuses_the_day() {
    let day_ms = ms(2010, 1, 4);
    for (ohlc, prev, volume, column) in [
        (["10", "11", "9", "-10"], "10", "5", "CLOSE"),
        (["-1", "11", "9", "10"], "10", "5", "OPEN"),
        (["10", "11", "-9", "10"], "10", "5", "LOW"),
        (["10", "11", "9", "10"], "-10", "5", "PREVCLOSE"),
        (["10", "11", "9", "10"], "10", "-5", "TOTTRDQTY"),
        // An otherwise untraded row is judged first: a negative is a corrupt file, never "no trade".
        (["-1", "0", "0", "0"], "10", "0", "OPEN"),
    ] {
        let line = old_line("FOO", "EQ", ohlc, prev, volume, "4-JAN-2010");
        let why = unreadable(
            parse_csv(BhavcopyFormat::Cm, day_ms, &file(OLD_HEADER, &[line])),
            "2010-01-04",
        );
        assert!(why.contains(column) && why.contains("is negative"), "{column}: {why}");
    }
    // Zero is no negative: a first-day previous close of 0 reads.
    let line = old_line("FOO", "EQ", ["10", "11", "9", "10"], "0", "5", "4-JAN-2010");
    parse_csv(BhavcopyFormat::Cm, day_ms, &file(OLD_HEADER, &[line]))
        .expect("a previous close of 0");
}

#[test]
fn a_pair_listed_twice_refuses_the_day_in_any_order() {
    let day_ms = ms(2010, 1, 4);
    let orders: [&[&str]; 4] =
        [&["BE", "BE"], &["EQ", "BE", "BE"], &["BE", "EQ", "BE"], &["BE", "BE", "EQ"]];
    for series in orders {
        let lines: Vec<String> = series
            .iter()
            .map(|s| old_line("X", s, ["10", "11", "9", "10"], "10", "5", "4-JAN-2010"))
            .collect();
        let why = unreadable(
            parse_csv(BhavcopyFormat::Cm, day_ms, &file(OLD_HEADER, &lines)),
            "2010-01-04",
        );
        assert!(why.contains("X is listed twice in series BE"), "{series:?}: {why}");
    }
    // The pair is judged before its row is classed: two untraded copies refuse as well.
    let dead = old_line("DEAD", "EQ", ["0", "0", "0", "0"], "10", "0", "4-JAN-2010");
    let why = unreadable(
        parse_csv(BhavcopyFormat::Cm, day_ms, &file(OLD_HEADER, &[dead.clone(), dead])),
        "2010-01-04",
    );
    assert!(why.contains("DEAD is listed twice in series EQ"), "{why}");
    // One symbol in each of the three series is no repeat.
    let lines: Vec<String> = ["BZ", "BE", "EQ"]
        .iter()
        .map(|s| old_line("X", s, ["10", "11", "9", "10"], "10", "5", "4-JAN-2010"))
        .collect();
    parse_csv(BhavcopyFormat::Cm, day_ms, &file(OLD_HEADER, &lines)).expect("three series");
}

#[test]
fn a_malformed_row_of_a_series_not_kept_is_skipped() {
    let day_ms = ms(2024, 7, 8);
    let live = udiff_line("2024-07-08", "LIVE", "EQ", "LIVE LTD", ["10", "11", "9", "10"], "10");
    let unkept = [
        // An unquoted comma in an SME name: 35 fields where the header has 34.
        udiff_line("2024-07-08", "AATMAJ", "SM", "AATMAJ, LTD", ["26", "27", "26", "27"], "26"),
        // A G-sec whose price is no number, a bond of another day, a negative price in an SME row.
        udiff_line("2024-07-08", "620GS2029", "GS", "620GS2029", ["abc", "1", "1", "1"], "1"),
        udiff_line("2024-07-09", "BOND", "N0", "BOND", ["1", "1", "1", "1"], "1"),
        udiff_line("2024-07-08", "NEG", "SM", "NEG LTD", ["-1", "1", "1", "1"], "1"),
        // The same pair twice in a series the provider ignores.
        udiff_line("2024-07-08", "TWICE", "SM", "TWICE", ["1", "1", "1", "1"], "1"),
        udiff_line("2024-07-08", "TWICE", "SM", "TWICE", ["1", "1", "1", "1"], "1"),
    ];
    let mut lines = vec![live];
    lines.extend(unkept);
    let day = parse_csv(BhavcopyFormat::Udiff, day_ms, &file(UDIFF_HEADER, &lines)).expect("a day");
    assert_eq!(symbols(&day), ["LIVE"]);
    // The same faults in a KEPT series still refuse (the field count: a_row_with_another_field_count...).
    let shifted =
        udiff_line("2024-07-08", "AATMAJ", "EQ", "AATMAJ, LTD", ["26", "27", "26", "27"], "26");
    let why = unreadable(
        parse_csv(BhavcopyFormat::Udiff, day_ms, &file(UDIFF_HEADER, &[shifted])),
        "2024-07-08",
    );
    assert!(why.contains("has 35 fields and the header 34"), "{why}");
    // A row too short to hold its series column cannot be told apart from a kept one: the day is refused.
    let why = unreadable(
        parse_csv(BhavcopyFormat::Cm, ms(2010, 1, 4), &file(OLD_HEADER, &["FOO".to_string()])),
        "2010-01-04",
    );
    assert!(why.contains("line 2 has 1 fields and the header 12"), "{why}");
}

#[test]
fn a_member_past_the_size_cap_refuses_the_day() {
    let day_ms = ms(2010, 1, 4);
    let body = NSE_CM_20100104.as_bytes();
    let zip = zip_of("a.csv", body);
    let cap = body.len() as u64;
    // A member of exactly the cap reads; one byte under it is past the cap.
    let day = parse_zip_capped(BhavcopyFormat::Cm, day_ms, &zip, cap).expect("at the cap");
    assert_eq!(symbols(&day), ["ABHISHEK", "RELIANCE"]);
    let why = unreadable(parse_zip_capped(BhavcopyFormat::Cm, day_ms, &zip, cap - 1), "2010-01-04");
    assert!(why.contains(&format!("past {} bytes", cap - 1)), "{why}");
    // The public reading is bound by the real cap (64 MiB), which this small file is far under.
    assert_eq!(MAX_CSV_BYTES, 64 * 1024 * 1024);
    parse_zip(BhavcopyFormat::Cm, day_ms, &zip).expect("under the real cap");
}

#[test]
fn the_format_and_url_follow_the_day() {
    let base = "https://nsearchives.nseindia.com";
    let last_old = 1_720_137_600_000;
    let first_unified = 1_720_396_800_000;
    assert_eq!((last_old, first_unified), (ms(2024, 7, 5), ms(2024, 7, 8)));
    assert_eq!(BhavcopyFormat::of_day(last_old), BhavcopyFormat::Cm);
    assert_eq!(BhavcopyFormat::of_day(first_unified), BhavcopyFormat::Udiff);
    assert_eq!(first_unified, UDIFF_FIRST_DAY_MS);
    assert_eq!(BhavcopyFormat::of_day(FIRST_DAY_MS), BhavcopyFormat::Cm);
    assert_eq!(FIRST_DAY_MS, ms(1994, 11, 3));
    assert_eq!(
        BhavcopyFormat::Cm.url(base, last_old),
        format!("{base}/content/historical/EQUITIES/2024/JUL/cm05JUL2024bhav.csv.zip")
    );
    assert_eq!(
        BhavcopyFormat::Udiff.url(base, first_unified),
        format!("{base}/content/cm/BhavCopy_NSE_CM_0_0_0_20240708_F_0000.csv.zip")
    );
    assert!(
        BhavcopyFormat::Cm
            .url(base, 784_166_400_000)
            .ends_with("/1994/NOV/cm07NOV1994bhav.csv.zip")
    );
    assert!(
        BhavcopyFormat::Cm
            .url(base, ms(1994, 11, 8))
            .ends_with("/1994/NOV/cm08NOV1994bhav.csv.zip"),
        "the URL's day is zero-padded though the member inside is not"
    );
    assert_eq!(
        BhavcopyFormat::Udiff.url(&format!("{base}/"), ms(2026, 11, 23)),
        format!("{base}/content/cm/BhavCopy_NSE_CM_0_0_0_20261123_F_0000.csv.zip"),
        "a trailing slash on the base is not doubled"
    );
}

#[test]
fn a_kept_symbol_with_a_path_hostile_char_refuses_the_day() {
    let day_ms = ms(2010, 1, 4);
    for hostile in ["A/B", "A\\B", "A:B", "A*B", "A?B", "A\"B", "A<B", "A>B", "A|B"] {
        let line = old_line(hostile, "EQ", ["10", "11", "9", "10"], "10", "5", "4-JAN-2010");
        let why = unreadable(
            parse_csv(BhavcopyFormat::Cm, day_ms, &file(OLD_HEADER, &[line])),
            "2010-01-04",
        );
        assert!(
            why.contains("line 2") && why.contains("cannot be a store key"),
            "{hostile}: {why}"
        );
    }
    // Only a KEPT series is judged: the same symbol in SME is no concern of the store.
    let sme = old_line("A/B", "SM", ["10", "11", "9", "10"], "10", "5", "4-JAN-2010");
    let live = old_line("LIVE", "EQ", ["10", "11", "9", "10"], "10", "5", "4-JAN-2010");
    let day =
        parse_csv(BhavcopyFormat::Cm, day_ms, &file(OLD_HEADER, &[sme, live])).expect("a day");
    assert_eq!(symbols(&day), ["LIVE"]);
    // NSE's own spellings are kept as spelled, a 1995 symbol with a `+` included.
    let lines: Vec<String> = ["M&M", "BAJAJ-AUTO", "SRERAYHY+H"]
        .iter()
        .map(|s| old_line(s, "EQ", ["10", "11", "9", "10"], "10", "5", "4-JAN-2010"))
        .collect();
    let day = parse_csv(BhavcopyFormat::Cm, day_ms, &file(OLD_HEADER, &lines)).expect("a day");
    assert_eq!(symbols(&day), ["BAJAJ-AUTO", "M&M", "SRERAYHY+H"]);
}

#[test]
fn the_kept_series_have_their_words_and_their_priority() {
    for (word, series) in [("EQ", KeptSeries::Eq), ("BE", KeptSeries::Be), ("BZ", KeptSeries::Bz)] {
        assert_eq!(KeptSeries::from_word(word), Some(series));
        assert_eq!(series.word(), word);
    }
    for word in ["eq", "SM", "ST", "GS", "N0", "", "EQ "] {
        assert_eq!(KeptSeries::from_word(word), None, "{word:?}");
    }
    assert!(KeptSeries::Eq < KeptSeries::Be && KeptSeries::Be < KeptSeries::Bz);
}

#[test]
fn a_rename_is_two_series_tied_by_one_isin() {
    let before =
        parse_csv(BhavcopyFormat::Udiff, ms(2025, 4, 8), NSE_UDIFF_20250408).expect("2025-04-08");
    let after =
        parse_csv(BhavcopyFormat::Udiff, ms(2025, 4, 9), NSE_UDIFF_20250409).expect("2025-04-09");
    let zomato = row(&before, "ZOMATO");
    let eternal = row(&after, "ETERNAL");
    assert_eq!(zomato.isin.as_deref(), Some("INE758T01015"));
    assert_eq!(zomato.isin, eternal.isin);
    assert!(symbols(&before).iter().all(|s| *s != "ETERNAL"));
    assert!(symbols(&after).iter().all(|s| *s != "ZOMATO"));
    // NSE's previous close carries across the rename: ETERNAL's first day opens from ZOMATO's last close.
    assert_eq!(eternal.previous_close, zomato.bar.close);
    assert_eq!(zomato.bar.close, 215.19);
}

#[test]
fn the_bonus_pair_chains_on_previous_close_even_across_the_ex_day() {
    let before =
        parse_csv(BhavcopyFormat::Udiff, ms(2024, 10, 25), NSE_UDIFF_20241025).expect("2024-10-25");
    let after =
        parse_csv(BhavcopyFormat::Udiff, ms(2024, 10, 28), NSE_UDIFF_20241028).expect("2024-10-28");
    let common: Vec<&str> =
        symbols(&before).into_iter().filter(|s| symbols(&after).contains(s)).collect();
    assert_eq!(common.len(), 45, "RELIANCE and 44 others: a base for the continuity check");
    for symbol in &common {
        assert_eq!(row(&after, symbol).previous_close, row(&before, symbol).bar.close, "{symbol}");
    }
    // RELIANCE's 1:1 bonus went ex on the 28th: the price halves, NSE's previous-close column does not follow it.
    assert_eq!(row(&before, "RELIANCE").bar.close, 2655.7);
    assert_eq!(row(&after, "RELIANCE").previous_close, 2655.7);
    assert_eq!(row(&after, "RELIANCE").bar.open, 1337.0);
}
