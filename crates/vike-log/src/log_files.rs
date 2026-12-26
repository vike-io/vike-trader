//! The READING side of [`crate::rolling_file`]'s files, for the support bundle (decision 0306):
//! which files of a log directory may hold a line of a time window ([`in_window`]), how many bytes
//! of the window a file holds by age ([`bytes_by_age`], so a budget is spent on the newest lines),
//! and one file cut to the lines inside a window ([`slice`](fn@slice)). The two readers take the line's stamp
//! as a function ([`line_time`] for this crate's files), so another stamped-line file (the MCP
//! transcript) is cut the same way.
//!
//! **Names.** A name counts only when `rolling_file`'s own `parse_name` reads it back, so the
//! writer and the reader share one grammar: every slot (`<prefix>@<n>.<date>`) and every part
//! (`<prefix>.<date>.<part>`), never a slot's `.<prefix>[@<n>].lock` dotfile, never another
//! program's file that only looks like one (`vike-tradehub.2026-11-25.bak`).
//!
//! **Lines.** The file layer writes one JSON object per line, opening with its timestamp
//! (`{"timestamp":"2026-11-25T19:00:00.123456Z",...`: tracing-subscriber's JSON format and its
//! `SystemTime` timer, as `crate::init_with_reload` builds the layer; `tests/writes_json.rs` reads
//! a real one back). A line that does not open so (the continuation of a record written across
//! lines) belongs to the record before it.

use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::rolling_file::{digits, parse_date, parse_name, utc_day};

/// One rolled log file, named as `rolling_file` names it. Ordered by prefix, slot, day, part.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LogFile {
    pub prefix: String,
    /// 1 for `<prefix>.<date>`, `n` for `<prefix>@<n>.<date>`.
    pub slot: u32,
    /// The UTC day the file was written on, in days since 1970-01-01.
    pub day: i64,
    /// 0 for the day's first file, `n` for `.<date>.<n>`.
    pub part: u32,
    pub path: PathBuf,
}

/// How much later than its timestamp a line may reach the file (the file layer's non-blocking
/// queue), so a line stamped just before midnight can sit in the next day's file.
const WRITE_LAG: Duration = Duration::from_secs(60);

/// The rolled log files in `dir` that may hold a line stamped inside `[since, until]`: of every
/// prefix (`None`) or of `prefixes` only, every slot and part, regular files only, sorted by
/// prefix, slot, day, part. A file spans its UTC day, from `WRITE_LAG` before its midnight. `Err`
/// when `dir` cannot be listed.
pub fn in_window(
    dir: &Path,
    prefixes: Option<&[&str]>,
    since: SystemTime,
    until: SystemTime,
) -> io::Result<Vec<LogFile>> {
    let first = utc_day(since);
    let last = utc_day(until.checked_add(WRITE_LAG).unwrap_or(until));
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name();
        let Some((prefix, slot, day, part)) = name.to_str().and_then(parse_any) else {
            continue;
        };
        if prefixes.is_some_and(|ps| !ps.contains(&prefix))
            || !(first..=last).contains(&day)
            || !entry.metadata().is_ok_and(|m| m.is_file())
        {
            continue;
        }
        files.push(LogFile { prefix: prefix.to_string(), slot, day, part, path: entry.path() });
    }
    files.sort();
    Ok(files)
}

/// The (prefix, slot, day, part) of any prefix's rolled file: the prefix is what is left once a
/// part, a date and a slot come off the right, and `parse_name` must read the whole name back with
/// it. A dotfile (a slot's lock) never counts.
fn parse_any(name: &str) -> Option<(&str, u32, i64, u32)> {
    if name.starts_with('.') {
        return None;
    }
    let dated = match name.rsplit_once('.') {
        Some((head, part)) if part.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    };
    let (stem, _date) = dated.rsplit_once('.')?;
    // `<prefix>@<n>` is slot n; a prefix holding an `@` no slot number follows parses as slot 1.
    let slotless = stem.rsplit_once('@').map(|(prefix, _)| prefix);
    slotless.into_iter().chain([stem]).filter(|p| !p.is_empty()).find_map(|prefix| {
        let (slot, day, part) = parse_name(prefix, name)?;
        Some((prefix, slot, day, part))
    })
}

/// What [`slice`](fn@slice) wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slice {
    /// The bytes written to `out`.
    pub bytes: u64,
    /// It stopped at `max_bytes` with more of the window unread.
    pub truncated: bool,
}

/// A line is read in pieces of at most this many bytes, so a line of any length costs this much
/// memory.
const PIECE: u64 = 64 * 1024;

/// Copy to `out` every record of `log` (one file, read from its start) stamped inside
/// `[since, until]`, with the continuation lines after it, bytes unchanged (a CRLF stays a CRLF).
/// `stamp` reads the instant a record's first line carries ([`line_time`] for this crate's files),
/// `None` for a continuation. Streams: memory is one `PIECE` whatever the file's size. Stops before
/// the piece that would take `out` past `max_bytes`, with [`Slice::truncated`]: a bound, not a
/// choice of lines; a caller that must keep the NEWEST lines picks `since` from [`bytes_by_age`]
/// first. A continuation before the file's first stamped line belongs to an earlier file's record
/// and is left out.
pub fn slice(
    log: impl BufRead,
    since: SystemTime,
    until: SystemTime,
    max_bytes: u64,
    stamp: impl Fn(&[u8]) -> Option<SystemTime>,
    out: &mut impl Write,
) -> io::Result<Slice> {
    let mut sliced = Slice { bytes: 0, truncated: false };
    walk(log, stamp, |piece, at| {
        if !(since <= at && at <= until) {
            return Ok(true);
        }
        if sliced.bytes.saturating_add(piece.len() as u64) > max_bytes {
            sliced.truncated = true;
            return Ok(false);
        }
        out.write_all(piece)?;
        sliced.bytes += piece.len() as u64;
        Ok(true)
    })?;
    Ok(sliced)
}

/// Add to `ages` the bytes of `log`'s records stamped inside `[since, until]`, by age: `ages[i]`
/// grows by each such record (its continuation lines included) stamped in the `i`-th `step` counted
/// back from `until`, so `ages[0]` holds the newest. Summed over several files, the `ages` tell a
/// caller where a byte budget spent NEWEST FIRST runs out, which [`slice`](fn@slice) then cuts from. Streams
/// like [`slice`](fn@slice); `ages` grows to `(until - since) / step + 1` entries at most.
pub fn bytes_by_age(
    log: impl BufRead,
    since: SystemTime,
    until: SystemTime,
    step: Duration,
    stamp: impl Fn(&[u8]) -> Option<SystemTime>,
    ages: &mut Vec<u64>,
) -> io::Result<()> {
    let step = step.as_nanos().max(1);
    walk(log, stamp, |piece, at| {
        if let (true, Ok(age)) = (since <= at, until.duration_since(at)) {
            let i = usize::try_from(age.as_nanos() / step).unwrap_or(usize::MAX);
            if i >= ages.len() {
                ages.resize(i + 1, 0);
            }
            ages[i] += piece.len() as u64;
        }
        Ok(true)
    })
}

/// Hand `each` every piece of `log` (a line, or a part of a line longer than a `PIECE`) with the
/// instant of the record it belongs to, until `each` says stop; a piece before the first stamped
/// line is not handed.
fn walk(
    mut log: impl BufRead,
    stamp: impl Fn(&[u8]) -> Option<SystemTime>,
    mut each: impl FnMut(&[u8], SystemTime) -> io::Result<bool>,
) -> io::Result<()> {
    let (mut piece, mut record, mut line_start) = (Vec::new(), None, true);
    loop {
        piece.clear();
        if (&mut log).take(PIECE).read_until(b'\n', &mut piece)? == 0 {
            return Ok(());
        }
        if line_start && let Some(at) = stamp(&piece) {
            record = Some(at);
        }
        line_start = piece.ends_with(b"\n");
        if let Some(at) = record
            && !each(&piece, at)?
        {
            return Ok(());
        }
    }
}

/// The instant a line of this crate's files opens with,
/// `{"timestamp":"YYYY-MM-DDTHH:MM:SS[.fraction]Z"`; `None` for any other line (a continuation).
pub fn line_time(line: &[u8]) -> Option<SystemTime> {
    let rest = line.strip_prefix(br#"{"timestamp":""#)?;
    let end = rest.iter().position(|&b| b == b'"')?;
    let stamp = std::str::from_utf8(rest.get(..end)?).ok()?.strip_suffix('Z')?;
    let (date, time) = stamp.split_once('T')?;
    let (hms, nanos) = match time.split_once('.') {
        None => (time, 0),
        Some((hms, f)) if (1..=9).contains(&f.len()) => {
            (hms, digits(f)? * 10u32.pow(9 - f.len() as u32))
        }
        Some(_) => return None,
    };
    let mut fields = hms.split(':').map(|f| if f.len() == 2 { digits(f) } else { None });
    let (h, m, s) = (fields.next()??, fields.next()??, fields.next()??);
    if fields.next().is_some() || h > 23 || m > 59 || s > 59 {
        return None;
    }
    let secs = u64::try_from(parse_date(date)?).ok()? * 86_400 + u64::from(h * 3_600 + m * 60 + s);
    UNIX_EPOCH.checked_add(Duration::new(secs, nanos))
}

#[cfg(test)]
#[path = "log_files_tests.rs"]
mod log_files_tests;
