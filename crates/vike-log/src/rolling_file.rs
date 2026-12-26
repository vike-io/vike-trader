//! The FILE layer's writer: one JSON log file per UTC day per prefix, with a size cap per file and
//! one over all of the prefix's files. Std only (this crate is a leaf), handed to
//! `tracing_appender::non_blocking`, so every call runs on its one worker thread.
//!
//! **Names.** A day's first part is `<prefix>.<YYYY-MM-DD>`, the name `tracing_appender`'s daily
//! roll wrote, so whatever reads today's file keeps working. A part that reaches
//! [`crate::LogConfig::file_max_bytes`] continues in `<prefix>.<YYYY-MM-DD>.1`, then `.2`, ...:
//! a write that would cross the cap opens the next part FIRST, so a line is never split or dropped.
//! A new UTC day starts at its part 0. Files are created, appended to and removed, never renamed (a
//! rename onto an existing name fails on Windows).
//!
//! **One writer per file.** Processes sharing a prefix and a directory (a templated unit's
//! instances, parallel batch runs) each take a SLOT: the first whose lock file (`.<prefix>.lock`,
//! then `.<prefix>@2.lock`, ...) no other process holds, by `std::fs::File::try_lock` (released when
//! the process ends, however it ends). Slot 1 writes the names above, slot `n` writes
//! `<prefix>@<n>.<YYYY-MM-DD>[.<part>]`, so no process appends to a file another one writes. A
//! filesystem without locks shares slot 1, as before slots existed, rather than lose the file layer.
//! What reads the files back ([`crate::log_files`]) parses each name with [`parse_name`] too: a new
//! name shape here must pass its tests as well.
//!
//! **Retention** runs whenever a part is opened (at `init`, at each next part, at each new day),
//! over the names that parse as THIS prefix's, every slot's ([`parse_name`]), oldest (day, then
//! part) first:
//! - [`crate::LogConfig::file_max_days`] keeps that many DAYS, today's included; a day's parts
//!   count once.
//! - [`crate::LogConfig::file_max_total_bytes`] keeps the prefix's files within that total with the
//!   open part counted at its cap (at its size so far when it has none), so with a per-file cap the
//!   bound also holds between two opens. A file that cannot be removed is not counted as freed: the
//!   next-oldest goes instead, and one stderr line per pass says so.
//!
//! It never removes the part being written, nor the newest file of a slot another process holds
//! (that process's open part); a slot found free is held locked while it is pruned, so no process
//! claims it meanwhile. A name that does not parse is never touched, so a prefix that prefixes
//! another (`vike` and `vike-tradehub.<date>`) prunes nothing of the other's.
//!
//! **Failure.** [`RollingFile::open`] failing is `init`'s cue to drop the file layer. Every open
//! first makes the folder again, so one removed under a running process (and the slot's lock with
//! it, which the open then claims again) is back at the next part. A part that cannot be opened
//! leaves the writer on the current one with one stderr line (a log line over the cap beats a lost
//! one); it tries again after another cap's worth of bytes, or at the next day.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The rolled log file of one prefix in one directory; see the module doc.
#[derive(Debug)]
pub struct RollingFile {
    parts: Parts,
    /// The open part: its UTC day (days since the epoch), its number, its handle and its size.
    day: i64,
    part: u32,
    file: File,
    size: u64,
}

impl RollingFile {
    /// Open today's part in `dir` (appending to the newest one when it has room) and prune. `Err`
    /// when the directory cannot be listed or the file cannot be opened.
    pub fn open(
        dir: &Path,
        prefix: &str,
        max_days: Option<usize>,
        max_file_bytes: Option<u64>,
        max_total_bytes: Option<u64>,
    ) -> io::Result<Self> {
        let parts = Parts::new(dir, prefix, max_days, max_file_bytes, max_total_bytes);
        Self::open_on(parts, utc_day(SystemTime::now()))
    }

    /// [`Self::open`] on a given UTC `day`, the clock seam the tests drive.
    pub(crate) fn open_on(mut parts: Parts, day: i64) -> io::Result<Self> {
        let (part, file, size) = parts.open(day, 0)?;
        Ok(Self { parts, day, part, file, size })
    }

    /// [`Write::write`] on a given UTC `day`.
    pub(crate) fn write_on(&mut self, day: i64, buf: &[u8]) -> io::Result<usize> {
        let cap = self.parts.max_file_bytes.unwrap_or(u64::MAX);
        let full = self.size > 0 && self.size.saturating_add(buf.len() as u64) > cap;
        if day != self.day || full {
            let from = if day == self.day { self.part + 1 } else { 0 };
            match self.parts.open(day, from) {
                Ok((part, file, size)) => (self.part, self.file, self.size) = (part, file, size),
                Err(e) => {
                    eprintln!(
                        "vike-log: the next log file in {} could not be opened ({e}); writing on in \
                         the current one",
                        self.parts.dir.display()
                    );
                    // Try again after another cap's worth of bytes or at the next day, not per line.
                    self.size = 0;
                }
            }
            self.day = day;
        }
        self.file.write_all(buf)?;
        self.size = self.size.saturating_add(buf.len() as u64);
        Ok(buf.len())
    }
}

impl Write for RollingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_on(utc_day(SystemTime::now()), buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// One prefix's files in one directory, the caps over them (`None` is no cap) and this writer's
/// slot.
#[derive(Debug)]
pub(crate) struct Parts {
    dir: PathBuf,
    prefix: String,
    max_days: Option<usize>,
    max_file_bytes: Option<u64>,
    max_total_bytes: Option<u64>,
    /// This writer's slot, 0 until the first open claims one.
    slot: u32,
    /// The lock that holds the slot while it lives (never read); `None` on a filesystem without
    /// locks.
    _lock: Option<File>,
}

/// One file of [`Parts`] found on disk.
struct Found {
    slot: u32,
    day: i64,
    part: u32,
    bytes: u64,
    path: PathBuf,
}

impl Parts {
    /// The caps over `prefix`'s files in `dir`; no I/O until the first open.
    pub(crate) fn new(
        dir: &Path,
        prefix: &str,
        max_days: Option<usize>,
        max_file_bytes: Option<u64>,
        max_total_bytes: Option<u64>,
    ) -> Self {
        Self {
            dir: dir.to_path_buf(),
            prefix: prefix.to_string(),
            max_days,
            max_file_bytes,
            max_total_bytes,
            slot: 0,
            _lock: None,
        }
    }

    /// Open `day`'s newest part of this writer's slot numbered at least `from` for appending (the
    /// next one when that part is already full; part 0 while the day has no file), then prune.
    /// Returns the part's number, handle and size.
    fn open(&mut self, day: i64, from: u32) -> io::Result<(u32, File, u64)> {
        // A folder removed under a running process comes back here, or every later part would fail
        // and the open, unlinked one grow unseen by either cap.
        let _ = fs::create_dir_all(&self.dir);
        // The first open claims a slot, and so does one whose lock went with a removed folder.
        let from = if self.slot == 0 || !self.lock_path(self.slot).exists() {
            self.claim()?;
            0
        } else {
            from
        };
        let found = self.list()?;
        let newest =
            found.iter().filter(|f| f.slot == self.slot && f.day == day).map(|f| f.part).max();
        // A day with no file starts at part 0, even after its first open failed.
        let mut part = newest.map_or(0, |n| n.max(from));
        let mut file = self.append(day, part)?;
        let mut size = file.metadata()?.len();
        // A full part an earlier run left: today continues in the next one.
        if size > 0 && size >= self.max_file_bytes.unwrap_or(u64::MAX) {
            part += 1;
            file = self.append(day, part)?;
            size = file.metadata()?.len();
        }
        self.prune(&found, day, part, size);
        Ok((part, file, size))
    }

    /// Take the first slot no other process holds.
    fn claim(&mut self) -> io::Result<()> {
        let mut slot = 1;
        let lock = loop {
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(self.lock_path(slot))?;
            match file.try_lock() {
                Ok(()) => break Some(file),
                Err(TryLockError::WouldBlock) => slot += 1,
                // No locks here: this slot, unlocked, rather than no file layer.
                Err(TryLockError::Error(_)) => break None,
            }
        };
        (self.slot, self._lock) = (slot, lock);
        Ok(())
    }

    /// Whether another process holds `slot`. A slot found free stays locked in `free` until the
    /// caller drops it, so no process claims it while its files go.
    fn is_held(&self, slot: u32, free: &mut Vec<File>) -> bool {
        // No lock file: no process has claimed the slot since the folder was made.
        let Ok(file) = OpenOptions::new().write(true).open(self.lock_path(slot)) else {
            return false;
        };
        match file.try_lock() {
            Ok(()) => {
                free.push(file);
                false
            }
            // Held, or no way to tell: its newest file stays.
            Err(_) => true,
        }
    }

    fn lock_path(&self, slot: u32) -> PathBuf {
        self.dir.join(format!(".{}.lock", slot_prefix(&self.prefix, slot)))
    }

    fn append(&self, day: i64, part: u32) -> io::Result<File> {
        OpenOptions::new().create(true).append(true).open(self.dir.join(file_name(
            &self.prefix,
            self.slot,
            day,
            part,
        )))
    }

    /// This prefix's files, every slot's, oldest (day, then part) first.
    fn list(&self) -> io::Result<Vec<Found>> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.dir)?.flatten() {
            let name = entry.file_name();
            let Some((slot, day, part)) = name.to_str().and_then(|n| parse_name(&self.prefix, n))
            else {
                continue;
            };
            // Only a regular file: never a directory or a symlink that happens to match.
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                found.push(Found { slot, day, part, bytes: meta.len(), path: entry.path() });
            }
        }
        found.sort_by_key(|f| (f.day, f.part, f.slot));
        Ok(found)
    }

    /// Remove, oldest first, every file older than the kept days and as many more as the total cap
    /// needs, never the open part (`day`, `part`, `size` bytes so far) nor a held slot's newest file.
    fn prune(&self, found: &[Found], day: i64, part: u32, size: u64) {
        let mut days: Vec<i64> = found.iter().map(|f| f.day).chain([day]).collect();
        days.sort_unstable();
        days.dedup();
        let first_kept_day = match self.max_days.map(|n| n.max(1)) {
            Some(n) if days.len() > n => days[days.len() - n],
            _ => i64::MIN,
        };
        // What the other files may hold: the total less the most the open part can reach.
        let reserve = self.max_file_bytes.map_or(size, |cap| cap.max(size));
        let budget = self.max_total_bytes.map_or(u64::MAX, |total| total.saturating_sub(reserve));
        let open = (self.slot, day, part);
        // Every open part: this writer's, and the newest file of each slot another process holds.
        let mut kept = vec![open];
        let mut free = Vec::new();
        let mut slots: Vec<u32> =
            found.iter().map(|f| f.slot).filter(|&s| s != self.slot).collect();
        slots.sort_unstable();
        slots.dedup();
        for slot in slots {
            if self.is_held(slot, &mut free)
                && let Some(f) =
                    found.iter().filter(|f| f.slot == slot).max_by_key(|f| (f.day, f.part))
            {
                kept.push((slot, f.day, f.part));
            }
        }
        let mut held: u64 =
            found.iter().filter(|f| (f.slot, f.day, f.part) != open).map(|f| f.bytes).sum();
        let mut failed = false;
        for f in found.iter().filter(|f| !kept.contains(&(f.slot, f.day, f.part))) {
            if f.day < first_kept_day || held > budget {
                match fs::remove_file(&f.path) {
                    Ok(()) => held -= f.bytes,
                    // Gone already (another writer's prune): freed all the same.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => held -= f.bytes,
                    // Still on disk: not freed, so the next-oldest goes instead.
                    Err(e) => {
                        if !failed {
                            eprintln!(
                                "vike-log: the old log file {} could not be removed ({e}); it \
                                 still counts against the cap",
                                f.path.display()
                            );
                        }
                        failed = true;
                    }
                }
            }
        }
    }
}

/// The name stem of `slot`: the prefix itself for slot 1, `<prefix>@<slot>` from slot 2 on.
fn slot_prefix(prefix: &str, slot: u32) -> String {
    if slot <= 1 { prefix.to_string() } else { format!("{prefix}@{slot}") }
}

/// The file name of `slot`'s `part` of `day`: `<prefix>.<YYYY-MM-DD>` (`<prefix>@<slot>.` from
/// slot 2 on), then `.<part>` from part 1 on.
pub(crate) fn file_name(prefix: &str, slot: u32, day: i64, part: u32) -> String {
    let (y, m, d) = civil_from_days(day);
    let stem = slot_prefix(prefix, slot);
    match part {
        0 => format!("{stem}.{y:04}-{m:02}-{d:02}"),
        n => format!("{stem}.{y:04}-{m:02}-{d:02}.{n}"),
    }
}

/// The (slot, UTC day, part) a [`file_name`] of `prefix` names; `None` for any other name, a real
/// calendar date and a slot and part spelled exactly as [`file_name`] spells them required.
pub(crate) fn parse_name(prefix: &str, name: &str) -> Option<(u32, i64, u32)> {
    let rest = name.strip_prefix(prefix)?;
    let (slot, rest) = match rest.strip_prefix('@') {
        None => (1, rest.strip_prefix('.')?),
        Some(rest) => {
            let (slot, rest) = rest.split_once('.')?;
            (number(slot).filter(|&n| n >= 2)?, rest)
        }
    };
    let (date, part) = match rest.split_once('.') {
        None => (rest, 0),
        Some((date, part)) => (date, number(part)?),
    };
    Some((slot, parse_date(date)?, part))
}

/// The UTC day (days since 1970-01-01) of a `YYYY-MM-DD` date as [`file_name`] spells it; `None`
/// for any other text or a date no calendar has. Also the date of a line's timestamp
/// (`crate::log_files`).
pub(crate) fn parse_date(date: &str) -> Option<i64> {
    let mut fields = date.split('-');
    let (y, m, d) = (fields.next()?, fields.next()?, fields.next()?);
    if fields.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    let (y, m, d) = (i64::from(digits(y)?), digits(m)?, digits(d)?);
    let day = days_from_civil(y, m, d);
    // The round trip refuses a date no calendar has (`2026-02-30`, month `13`).
    (civil_from_days(day) == (y, m, d)).then_some(day)
}

/// A slot or part number as [`file_name`] spells it: decimal digits, no leading zero.
fn number(s: &str) -> Option<u32> {
    if s.starts_with('0') { None } else { digits(s) }
}

pub(crate) fn digits(s: &str) -> Option<u32> {
    if s.bytes().all(|b| b.is_ascii_digit()) { s.parse().ok() } else { None }
}

/// Days since 1970-01-01 of `now`, in UTC; day 0 for a clock before the epoch.
pub(crate) fn utc_day(now: SystemTime) -> i64 {
    now.duration_since(UNIX_EPOCH).map_or(0, |d| (d.as_secs() / 86_400) as i64)
}

/// The proleptic Gregorian (year, month, day) of a day count since 1970-01-01 (H. Hinnant's
/// `civil_from_days`).
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m as u32, d as u32)
}

/// The inverse of [`civil_from_days`] (H. Hinnant's `days_from_civil`).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let (m, d) = (i64::from(m), i64::from(d));
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
#[path = "rolling_file_tests.rs"]
mod rolling_file_tests;
