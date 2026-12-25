use super::*;
use std::time::Duration;

/// 2024-01-01: 1_704_067_200 s after the epoch, day 19_723.
const D: i64 = 19_723;

fn parts(
    dir: &Path,
    max_days: Option<usize>,
    max_file_bytes: Option<u64>,
    max_total_bytes: Option<u64>,
) -> Parts {
    Parts::new(dir, "app", max_days, max_file_bytes, max_total_bytes)
}

/// The files in `dir`, the slots' lock files left out.
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .expect("read scratch")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.ends_with(".lock"))
        .collect();
    v.sort();
    v
}

fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).expect("read a part")
}

fn write(w: &mut RollingFile, day: i64, line: &str) {
    assert_eq!(w.write_on(day, line.as_bytes()).expect("write"), line.len());
}

/// Every name the writer spells parses back to its slot, day and part, and nothing else parses:
/// another prefix (one this prefix prefixes included), a date no calendar has, a slot or part
/// spelled otherwise, a lock file.
#[test]
fn names_parse_back_and_nothing_else_does() {
    assert_eq!(utc_day(UNIX_EPOCH + Duration::from_secs(1_704_067_200)), D);
    assert_eq!(utc_day(UNIX_EPOCH + Duration::from_secs(1_704_067_199)), D - 1);
    assert_eq!(file_name("app", 1, 0, 0), "app.1970-01-01");
    assert_eq!(file_name("app", 1, D, 0), "app.2024-01-01");
    assert_eq!(file_name("app", 1, D + 59, 2), "app.2024-02-29.2");
    assert_eq!(file_name("app", 2, D, 0), "app@2.2024-01-01");
    assert_eq!(file_name("app", 12, D, 3), "app@12.2024-01-01.3");
    for (slot, day, part) in [
        (1, 0, 0),
        (1, -1, 3),
        (1, D, 0),
        (1, D, 1),
        (1, D + 59, 12),
        (1, D + 366, 0),
        (2, D, 0),
        (9, D, 4),
    ] {
        let name = file_name("app", slot, day, part);
        assert_eq!(parse_name("app", &name), Some((slot, day, part)), "{name}");
    }
    assert_eq!(parse_name("vike-tradehub", "vike-tradehub.2024-01-01.3"), Some((1, D, 3)));
    for other in [
        "app@1.2024-01-01",
        "app@02.2024-01-01",
        "app@.2024-01-01",
        "app@x.2024-01-01",
        "app@BTC.2024-01-01",
        "app@2",
        ".app.lock",
        "app.lock",
        "app@2.lock",
        "app",
        "app.",
        "app.2024-01-01.",
        "app.2024-01-01.0",
        "app.2024-01-01.01",
        "app.2024-01-01.x",
        "app.2024-01-01.1.2",
        "app.2024-01-01.log",
        "app.2024-1-01",
        "app.+024-01-01",
        "app.2024-01-0\u{e9}",
        "app.2023-02-29",
        "app.2024-13-01",
        "app.2024-01-00",
        "apps.2024-01-01",
        "app-x.2024-01-01",
    ] {
        assert_eq!(parse_name("app", other), None, "{other}");
    }
    assert_eq!(parse_name("vike", "vike-tradehub.2024-01-01"), None, "a prefix of another prefix");
}

/// A write that would cross the cap opens the next part of the SAME day first: every part holds
/// whole lines, and a line longer than the cap goes whole into a fresh part.
#[test]
fn a_part_at_its_cap_continues_in_the_next_part_of_the_same_day() {
    let tmp = tempfile::tempdir().expect("scratch");
    let mut w = RollingFile::open_on(parts(tmp.path(), None, Some(10), None), D).expect("open");
    for line in ["line-1\n", "line-2\n", "line-3\n", "a-line-longer-than-the-cap\n", "line-5\n"] {
        write(&mut w, D, line);
    }
    drop(w);
    assert_eq!(
        names(tmp.path()),
        [
            "app.2024-01-01",
            "app.2024-01-01.1",
            "app.2024-01-01.2",
            "app.2024-01-01.3",
            "app.2024-01-01.4"
        ]
    );
    assert_eq!(read(tmp.path(), "app.2024-01-01"), "line-1\n");
    assert_eq!(read(tmp.path(), "app.2024-01-01.2"), "line-3\n");
    assert_eq!(read(tmp.path(), "app.2024-01-01.3"), "a-line-longer-than-the-cap\n");
    assert_eq!(read(tmp.path(), "app.2024-01-01.4"), "line-5\n");
}

/// A restart appends to the day's newest part while it has room, and opens the next one when an
/// earlier run left it full; nothing is truncated.
#[test]
fn a_restart_appends_to_the_newest_part_or_opens_the_next_when_it_is_full() {
    let tmp = tempfile::tempdir().expect("scratch");
    let open = || RollingFile::open_on(parts(tmp.path(), None, Some(10), None), D).expect("open");
    let mut w = open();
    write(&mut w, D, "line-1\n");
    drop(w);
    let mut w = open();
    write(&mut w, D, "ab\n");
    drop(w);
    assert_eq!(names(tmp.path()), ["app.2024-01-01"]);
    assert_eq!(read(tmp.path(), "app.2024-01-01"), "line-1\nab\n");
    // Part 0 now holds the cap's 10 bytes.
    let mut w = open();
    write(&mut w, D, "next\n");
    drop(w);
    assert_eq!(names(tmp.path()), ["app.2024-01-01", "app.2024-01-01.1"]);
    assert_eq!(read(tmp.path(), "app.2024-01-01"), "line-1\nab\n");
    assert_eq!(read(tmp.path(), "app.2024-01-01.1"), "next\n");
}

/// A new UTC day starts at its part 0, under today's exact name.
#[test]
fn a_new_day_starts_a_new_part_zero_file() {
    let tmp = tempfile::tempdir().expect("scratch");
    let mut w = RollingFile::open_on(parts(tmp.path(), None, Some(10), None), D).expect("open");
    write(&mut w, D, "line-1\n");
    write(&mut w, D, "line-2\n");
    write(&mut w, D + 1, "line-3\n");
    drop(w);
    assert_eq!(names(tmp.path()), ["app.2024-01-01", "app.2024-01-01.1", "app.2024-01-02"]);
    assert_eq!(read(tmp.path(), "app.2024-01-02"), "line-3\n");
}

/// The total cap removes the OLDEST first, by day and then part, and counts the open part at its
/// cap: 7-byte lines, 10-byte parts and 25 in all leave the other files 15.
#[test]
fn the_total_cap_removes_the_oldest_files_first() {
    let tmp = tempfile::tempdir().expect("scratch");
    fs::write(tmp.path().join("app.2023-12-31"), "older-\n").expect("plant");
    let mut w = RollingFile::open_on(parts(tmp.path(), None, Some(10), Some(25)), D).expect("open");
    write(&mut w, D, "line-1\n");
    write(&mut w, D, "line-2\n");
    assert_eq!(names(tmp.path()), ["app.2023-12-31", "app.2024-01-01", "app.2024-01-01.1"]);
    // Opening part 2: the others hold 21 > 15, so the older day goes.
    write(&mut w, D, "line-3\n");
    assert_eq!(names(tmp.path()), ["app.2024-01-01", "app.2024-01-01.1", "app.2024-01-01.2"]);
    // Opening part 3: today's part 0 is now the oldest.
    write(&mut w, D, "line-4\n");
    drop(w);
    assert_eq!(names(tmp.path()), ["app.2024-01-01.1", "app.2024-01-01.2", "app.2024-01-01.3"]);
    assert_eq!(read(tmp.path(), "app.2024-01-01.3"), "line-4\n");
}

/// The day count still holds: `Some(2)` keeps today and the day before, each with all its parts.
#[test]
fn the_day_count_keeps_that_many_days_today_included() {
    let tmp = tempfile::tempdir().expect("scratch");
    let mut w = RollingFile::open_on(parts(tmp.path(), Some(2), Some(10), None), D).expect("open");
    write(&mut w, D, "line-1\n");
    write(&mut w, D, "line-2\n");
    write(&mut w, D + 1, "line-3\n");
    assert_eq!(names(tmp.path()), ["app.2024-01-01", "app.2024-01-01.1", "app.2024-01-02"]);
    write(&mut w, D + 2, "line-4\n");
    drop(w);
    assert_eq!(names(tmp.path()), ["app.2024-01-02", "app.2024-01-03"]);
}

/// A log folder removed under a running writer comes back at the next part, made by the writer
/// itself, and the part lands in it: the open, unlinked part grows no further unseen.
#[cfg(unix)] // Windows refuses to remove a directory that holds an open file.
#[test]
fn a_removed_log_folder_is_made_again_for_the_next_part() {
    let tmp = tempfile::tempdir().expect("scratch");
    let dir = tmp.path().join("logs");
    let mut w = RollingFile::open_on(parts(&dir, None, Some(10), None), D).expect("open");
    write(&mut w, D, "line-1\n");
    fs::remove_dir_all(&dir).expect("remove the log dir");
    write(&mut w, D + 1, "line-2\n");
    drop(w);
    assert_eq!(names(&dir), ["app.2024-01-02"]);
    assert_eq!(read(&dir, "app.2024-01-02"), "line-2\n");
    assert!(dir.join(".app.lock").is_file(), "the slot's lock came back with the folder");
}

/// A part that cannot be opened (a FILE stands where the folder was) keeps its line in the open
/// part; once the way is clear the writer makes the folder itself, and the day it failed still
/// starts at its part 0.
#[cfg(unix)] // Windows refuses to remove a directory that holds an open file.
#[test]
fn a_part_that_cannot_be_opened_keeps_the_line_and_the_day_still_starts_at_part_zero() {
    let tmp = tempfile::tempdir().expect("scratch");
    let dir = tmp.path().join("logs");
    let mut w = RollingFile::open_on(parts(&dir, None, Some(10), None), D).expect("open");
    write(&mut w, D, "line-1\n");
    fs::remove_dir_all(&dir).expect("remove the log dir");
    fs::write(&dir, "").expect("a file where the folder was");
    // The next day's part cannot be opened: the line goes on in the open part.
    write(&mut w, D + 1, "line-2\n");
    fs::remove_file(&dir).expect("clear the way");
    // A cap's worth later the writer tries again.
    write(&mut w, D + 1, "line-3\n");
    drop(w);
    assert_eq!(names(&dir), ["app.2024-01-02"]);
    assert_eq!(read(&dir, "app.2024-01-02"), "line-3\n");
}

/// Two writers of one prefix in one folder take two slots: neither appends to the other's file,
/// and neither prune removes the other's open part, under the total cap or the day count. Once the
/// second is gone, its files are pruned like any other.
#[test]
fn two_writers_of_one_prefix_never_share_a_file_nor_remove_the_others_open_part() {
    let tmp = tempfile::tempdir().expect("scratch");
    let open = || RollingFile::open_on(parts(tmp.path(), Some(1), Some(10), Some(25)), D);
    let mut a = open().expect("open a");
    let mut b = open().expect("open b");
    write(&mut a, D, "a-1\n");
    write(&mut b, D, "b-1\n");
    assert_eq!(names(tmp.path()), ["app.2024-01-01", "app@2.2024-01-01"]);
    // `a` rolls past the total cap: its own oldest parts go, `b`'s open part stays.
    for _ in 0..5 {
        write(&mut a, D, "a-line\n");
    }
    assert!(names(tmp.path()).contains(&"app@2.2024-01-01".to_string()), "{:?}", names(tmp.path()));
    // `a` starts a new day under a one-day retention: `b`'s open part stays still.
    write(&mut a, D + 1, "a-day-2\n");
    assert_eq!(names(tmp.path()), ["app.2024-01-02", "app@2.2024-01-01"]);
    write(&mut b, D, "b-2\n");
    assert_eq!(read(tmp.path(), "app@2.2024-01-01"), "b-1\nb-2\n", "only b writes b's file");
    // `b` is gone: `a`'s next part prunes b's old day.
    drop(b);
    write(&mut a, D + 1, "a-line\n");
    drop(a);
    assert_eq!(names(tmp.path()), ["app.2024-01-02", "app.2024-01-02.1"]);
}

/// A file that cannot be removed frees nothing: the total cap removes the next-oldest instead.
#[test]
fn a_file_that_cannot_be_removed_is_not_counted_as_freed() {
    let tmp = tempfile::tempdir().expect("scratch");
    fs::write(tmp.path().join("app.2023-12-30"), "older-\n").expect("plant");
    fs::write(tmp.path().join("app.2023-12-31"), "older-\n").expect("plant");
    // 10-byte parts and 17 in all leave the other files 7: one of the two 7-byte files must go.
    let mut p = parts(tmp.path(), None, Some(10), Some(17));
    p.claim().expect("claim a slot");
    let found = p.list().expect("list");
    // The oldest turns into a directory after the listing, so removing it as a file fails.
    let stuck = tmp.path().join("app.2023-12-30");
    fs::remove_file(&stuck).expect("unplant");
    fs::create_dir(&stuck).expect("a directory in its place");
    fs::write(stuck.join("held"), "x").expect("keep it non-empty");
    p.prune(&found, D, 0, 0);
    assert!(stuck.is_dir(), "the stuck one is still there");
    assert!(!tmp.path().join("app.2023-12-31").exists(), "so the next-oldest went instead");
}

/// The harshest caps still keep the part being written.
#[test]
fn the_open_part_is_never_removed() {
    let tmp = tempfile::tempdir().expect("scratch");
    fs::write(tmp.path().join("app.2023-12-31"), "older-\n").expect("plant");
    let mut w =
        RollingFile::open_on(parts(tmp.path(), Some(0), Some(0), Some(0)), D).expect("open");
    write(&mut w, D, "line-1\n");
    drop(w);
    assert_eq!(names(tmp.path()), ["app.2024-01-01"]);
}
