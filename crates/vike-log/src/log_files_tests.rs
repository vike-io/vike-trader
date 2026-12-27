use super::*;
use crate::rolling_file::file_name;

/// 2024-01-01: day 19_723.
const D: i64 = 19_723;

/// `h:m:s` UTC on `day`.
fn at(day: i64, h: u64, m: u64, s: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(day as u64 * 86_400 + h * 3_600 + m * 60 + s)
}

/// One line as the file layer writes it, stamped `stamp` (`2024-01-01T10:00:00.000000Z`).
fn line(stamp: &str, message: &str) -> String {
    format!(
        "{{\"timestamp\":\"{stamp}\",\"level\":\"INFO\",\"fields\":{{\"message\":\"{message}\"}},\
         \"target\":\"app\"}}\n"
    )
}

fn cut(log: &str, since: SystemTime, until: SystemTime, max_bytes: u64) -> (String, Slice) {
    let mut out = Vec::new();
    let sliced =
        slice(log.as_bytes(), since, until, max_bytes, line_time, &mut out).expect("slice");
    assert_eq!(sliced.bytes, out.len() as u64);
    (String::from_utf8(out).expect("utf-8"), sliced)
}

fn touch(dir: &Path, name: &str) {
    fs::write(dir.join(name), "x\n").expect("plant a file");
}

fn listed(files: &[LogFile]) -> Vec<String> {
    files
        .iter()
        .map(|f| f.path.file_name().unwrap_or_default().to_string_lossy().into_owned())
        .collect()
}

/// Every slot and part of every prefix whose day meets the window, in (prefix, slot, day, part)
/// order; never a lock dotfile, a directory, another program's look-alike or a day outside.
#[test]
fn the_window_lists_every_slot_and_part_and_nothing_else() {
    let tmp = tempfile::tempdir().expect("scratch");
    let dir = tmp.path();
    for name in [
        "vike-tradehub.2024-01-02",
        "vike-tradehub@2.2024-01-02.3",
        "vike-tradehub.2024-01-01.1",
        "vike-tradehub@2.2024-01-01",
        "vike-tradehub.2024-01-01",
        "vike-trader@3.2024-01-01",
        "vike-trader.2024-01-01",
        "my.tool.2024-01-01",
        // Skipped: locks, look-alikes, a part 0 spelled out, a dotfile, a day outside.
        ".vike-tradehub.lock",
        ".vike-tradehub@2.lock",
        ".vike-trader@3.lock",
        "vike-tradehub.2024-01-01.bak",
        "vike-tradehub.2024-01-01.0",
        "vike-tradehub.log",
        "notes.txt",
        ".hidden.2024-01-01",
        "vike-tradehub.2023-12-31",
        "vike-tradehub.2024-01-03",
    ] {
        touch(dir, name);
    }
    fs::create_dir(dir.join("vike-trader.2024-01-02")).expect("a directory that parses");
    let (since, until) = (at(D, 0, 0, 0), at(D + 1, 12, 0, 0));

    let all = in_window(dir, None, since, until).expect("list");
    assert_eq!(
        listed(&all),
        [
            "my.tool.2024-01-01",
            "vike-tradehub.2024-01-01",
            "vike-tradehub.2024-01-01.1",
            "vike-tradehub.2024-01-02",
            "vike-tradehub@2.2024-01-01",
            "vike-tradehub@2.2024-01-02.3",
            "vike-trader.2024-01-01",
            "vike-trader@3.2024-01-01",
        ]
    );
    let slotted = &all[7];
    assert_eq!(
        (slotted.prefix.as_str(), slotted.slot, slotted.day, slotted.part),
        ("vike-trader", 3, D, 0)
    );
    assert_eq!(
        file_name(&slotted.prefix, slotted.slot, slotted.day, slotted.part),
        "vike-trader@3.2024-01-01"
    );

    let cli = in_window(dir, Some(&["vike-trader"][..]), since, until).expect("list");
    assert_eq!(listed(&cli), ["vike-trader.2024-01-01", "vike-trader@3.2024-01-01"]);
    // A prefix that prefixes another takes none of the other's files.
    assert!(in_window(dir, Some(&["vike"][..]), since, until).expect("list").is_empty());
    assert!(in_window(&dir.join("missing"), None, since, until).is_err());
}

/// A window ending just before midnight takes the next day's file too (a line stamped before
/// midnight may be written after it); a window starting at midnight leaves the day before out.
#[test]
fn a_file_spans_its_day_opened_by_the_write_lag() {
    let tmp = tempfile::tempdir().expect("scratch");
    for name in ["app.2024-01-01", "app.2024-01-02"] {
        touch(tmp.path(), name);
    }
    let names = |since, until| listed(&in_window(tmp.path(), None, since, until).expect("list"));
    assert_eq!(names(at(D, 23, 0, 0), at(D, 23, 59, 30)), ["app.2024-01-01", "app.2024-01-02"]);
    assert_eq!(names(at(D, 10, 0, 0), at(D, 11, 0, 0)), ["app.2024-01-01"]);
    assert_eq!(names(at(D + 1, 0, 0, 0), at(D + 1, 1, 0, 0)), ["app.2024-01-02"]);
}

/// The window cuts inside a file at the stamps, both ends inclusive.
#[test]
fn a_window_cuts_inside_a_file() {
    let log = [
        line("2024-01-01T09:59:59.999999Z", "before"),
        line("2024-01-01T10:00:00.000000Z", "first"),
        line("2024-01-01T10:30:00.123456Z", "middle"),
        line("2024-01-01T11:00:00.000000Z", "last"),
        line("2024-01-01T11:00:00.000001Z", "after"),
    ]
    .concat();
    let (out, sliced) = cut(&log, at(D, 10, 0, 0), at(D, 11, 0, 0), u64::MAX);
    let kept = [
        line("2024-01-01T10:00:00.000000Z", "first"),
        line("2024-01-01T10:30:00.123456Z", "middle"),
        line("2024-01-01T11:00:00.000000Z", "last"),
    ];
    assert_eq!(out, kept.concat());
    assert!(!sliced.truncated);
}

/// A line with no stamp belongs to the record before it: kept with a kept record, dropped with a
/// dropped one, and dropped before the file's first stamped line. CRLF endings change nothing and
/// stay as they are; a last line with no newline is kept.
#[test]
fn a_multi_line_record_stays_whole_and_crlf_is_kept() {
    let log = "  orphan continuation\r\n\
        {\"timestamp\":\"2024-01-01T09:00:00.000000Z\",\"m\":\"out\"}\r\n\
        out continuation\r\n\
        {\"timestamp\":\"2024-01-01T10:00:00.000000Z\",\"m\":\"in\"}\r\n\
        in continuation 1\r\n\
        \r\n\
        in continuation 2\r\n\
        {\"timestamp\":\"2024-01-01T12:00:00.000000Z\",\"m\":\"out again\"}\r\n\
        {\"timestamp\":\"2024-01-01T10:05:00Z\",\"m\":\"in, no fraction, no newline\"}";
    let (out, _) = cut(log, at(D, 10, 0, 0), at(D, 11, 0, 0), u64::MAX);
    assert_eq!(
        out,
        "{\"timestamp\":\"2024-01-01T10:00:00.000000Z\",\"m\":\"in\"}\r\n\
         in continuation 1\r\n\
         \r\n\
         in continuation 2\r\n\
         {\"timestamp\":\"2024-01-01T10:05:00Z\",\"m\":\"in, no fraction, no newline\"}"
    );
}

/// A file with no line in the window writes nothing and is not truncated.
#[test]
fn a_file_with_no_line_in_the_window_writes_nothing() {
    let log = [line("2024-01-01T08:00:00.000000Z", "a"), line("2024-01-01T09:00:00.000000Z", "b")]
        .concat();
    assert_eq!(
        cut(&log, at(D, 10, 0, 0), at(D, 11, 0, 0), u64::MAX),
        (String::new(), Slice { bytes: 0, truncated: false })
    );
    assert_eq!(cut("", at(D, 0, 0, 0), at(D, 1, 0, 0), u64::MAX).0, "");
}

/// Two days' files cut to a window across midnight hold its two halves, a line queued across
/// midnight included (stamped on the first day, written in the second day's file).
#[test]
fn a_window_across_midnight_takes_both_days() {
    let day1 =
        [line("2024-01-01T22:00:00.000000Z", "early"), line("2024-01-01T23:30:00.000000Z", "late")]
            .concat();
    let day2 = [
        line("2024-01-01T23:59:59.999990Z", "queued"),
        line("2024-01-02T00:20:00.000000Z", "night"),
        line("2024-01-02T02:00:00.000000Z", "later"),
    ]
    .concat();
    let (since, until) = (at(D, 23, 0, 0), at(D + 1, 1, 0, 0));
    assert_eq!(cut(&day1, since, until, u64::MAX).0, line("2024-01-01T23:30:00.000000Z", "late"));
    assert_eq!(
        cut(&day2, since, until, u64::MAX).0,
        [
            line("2024-01-01T23:59:59.999990Z", "queued"),
            line("2024-01-02T00:20:00.000000Z", "night")
        ]
        .concat()
    );
}

/// The cap stops before the piece that would cross it and says so; a cap the window fits is no
/// truncation.
#[test]
fn the_output_is_bounded_and_says_it_was_truncated() {
    let lines: Vec<String> =
        (0..10).map(|i| line(&format!("2024-01-01T10:00:0{i}.000000Z"), "x")).collect();
    let log = lines.concat();
    let three = lines[..3].concat();
    let (out, sliced) = cut(&log, at(D, 10, 0, 0), at(D, 11, 0, 0), three.len() as u64 + 5);
    assert_eq!(
        (out, sliced),
        (three, Slice { bytes: lines[..3].concat().len() as u64, truncated: true })
    );
    let (out, sliced) = cut(&log, at(D, 10, 0, 0), at(D, 11, 0, 0), log.len() as u64);
    assert_eq!(out, log);
    assert!(!sliced.truncated);
}

/// `bytes_by_age` counts each in-window record (its continuation included) in the step of its age
/// back from `until`, newest first, and nothing outside the window; summed it is what `slice` copies.
#[test]
fn the_window_s_bytes_are_counted_by_age_newest_first() {
    let old = line("2024-01-01T09:59:59.000000Z", "before the window");
    let a = line("2024-01-01T10:00:00.000000Z", "a");
    let b = format!("{}  a continuation of b\n", line("2024-01-01T10:00:30.000000Z", "b"));
    let c = line("2024-01-01T10:00:59.000000Z", "c");
    let late = line("2024-01-01T10:01:01.000000Z", "after the window");
    let log = [old, a.clone(), b.clone(), c.clone(), late].concat();
    let (since, until) = (at(D, 10, 0, 0), at(D, 10, 1, 0));
    let mut ages = Vec::new();
    bytes_by_age(log.as_bytes(), since, until, Duration::from_secs(20), line_time, &mut ages)
        .expect("counted");
    // c is 1 s old (step 0), b 30 s (step 1), a 60 s (step 3).
    assert_eq!(ages, vec![c.len() as u64, b.len() as u64, 0, a.len() as u64]);
    let (out, _) = cut(&log, since, until, u64::MAX);
    assert_eq!(ages.iter().sum::<u64>(), out.len() as u64);
}

/// The stamp is the caller's: a file of another shape (the MCP transcript's `ts_ms` records) is cut
/// by its own reader, and a line the reader does not stamp is a continuation.
#[test]
fn another_shape_of_stamped_line_is_cut_by_its_own_reader() {
    let ms = |line: &[u8]| {
        let digits = std::str::from_utf8(line.strip_prefix(b"ms=")?).ok()?.split(' ').next()?;
        UNIX_EPOCH.checked_add(Duration::from_millis(digits.parse().ok()?))
    };
    let log = "ms=1000 a\n  more of a\nms=5000 b\n";
    let mut out = Vec::new();
    let sliced = slice(
        log.as_bytes(),
        UNIX_EPOCH,
        UNIX_EPOCH + Duration::from_secs(2),
        u64::MAX,
        ms,
        &mut out,
    )
    .expect("slice");
    assert_eq!(String::from_utf8(out).expect("utf-8"), "ms=1000 a\n  more of a\n");
    assert!(!sliced.truncated);
}

/// A line longer than a piece is read in pieces: a later piece is a continuation of its own
/// record, kept or dropped with its head, never read as a line of its own, even when it opens with
/// a stamp.
#[test]
fn a_line_longer_than_a_piece_stays_whole() {
    let open = "{\"timestamp\":\"2024-01-01T09:00:00.000000Z\",\"m\":\"";
    let pad = "y".repeat(PIECE as usize - open.len());
    // Its second piece opens with an in-window stamp.
    let dropped = format!("{open}{pad}{{\"timestamp\":\"2024-01-01T10:30:00.000000Z\"}}\n");
    let long = "y".repeat(PIECE as usize * 2 + 7);
    let log = [
        dropped,
        line("2024-01-01T10:00:00.000000Z", &long),
        line("2024-01-01T12:00:00.000000Z", "z"),
    ]
    .concat();
    let (out, _) = cut(&log, at(D, 10, 0, 0), at(D, 11, 0, 0), u64::MAX);
    assert_eq!(out, line("2024-01-01T10:00:00.000000Z", &long));
}

/// Only the file layer's opening reads as a stamp: anything else is a continuation.
#[test]
fn only_a_well_formed_opening_stamp_counts() {
    let t = |s: &str| line_time(s.as_bytes());
    assert_eq!(
        t("{\"timestamp\":\"2024-01-01T10:00:00.5Z\""),
        Some(at(D, 10, 0, 0) + Duration::from_millis(500))
    );
    assert_eq!(t("{\"timestamp\":\"1970-01-01T00:00:00.000000Z\",\"x\":1}"), Some(UNIX_EPOCH));
    for other in [
        "",
        "2024-01-01T10:00:00.000000Z INFO plain text",
        " {\"timestamp\":\"2024-01-01T10:00:00.000000Z\"",
        "{\"level\":\"INFO\",\"timestamp\":\"2024-01-01T10:00:00.000000Z\"",
        "{\"timestamp\":\"2024-01-01T10:00:00.000000\"",
        "{\"timestamp\":\"2024-01-01 10:00:00.000000Z\"",
        "{\"timestamp\":\"2024-01-01T24:00:00.000000Z\"",
        "{\"timestamp\":\"2024-01-01T10:60:00.000000Z\"",
        "{\"timestamp\":\"2024-01-01T10:00:0.000000Z\"",
        "{\"timestamp\":\"2024-01-01T10:00:00.Z\"",
        "{\"timestamp\":\"2024-01-01T10:00:00.0000000000Z\"",
        "{\"timestamp\":\"2024-02-30T10:00:00.000000Z\"",
        "{\"timestamp\":\"+10000-01-01T10:00:00.000000Z\"",
        "{\"timestamp\":\"2024-01-01T10:00:00.000000Z",
    ] {
        assert_eq!(t(other), None, "{other}");
    }
}
