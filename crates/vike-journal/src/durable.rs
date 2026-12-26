//! **The DURABLE COPY of a live segment, and the repair a boot runs from it.**
//!
//! The asynchronous journal, option C (decision 0279, the owner,
//! 2026-11-12). The WORKING segment (`journal-{idx}.vjl`, the file every reader reads, its format
//! unchanged) is written by the write thread and is NEVER synced while it is live: on btrfs a sync
//! holds the file's lock, and an order waiting on the write thread would wait behind it. What a power
//! cut must not lose goes to a second file instead, `journal-{idx}.vjl.dur`, which the SYNC thread
//! writes from the same stage bytes, at the same offsets, and syncs on the cadence the working segment
//! used to be synced on (a chunk, a snap). The copy of a segment `open` resumed holds nothing below the
//! resume point (a hole): those bytes were already durable in the working file.
//!
//! The `.dur` suffix is load-bearing exactly as `.prep`'s is: every segment scanner resolves an index
//! with `strip_suffix(".vjl")`, so a copy is invisible to all of them.
//!
//! # Lifecycle, and what a crash leaves at each step
//!
//! * **Live:** the sync thread creates the copy when the segment becomes the core's (at `open` and at a
//!   roll), syncs the directory once so its NAME survives, and appends + syncs on each request. A crash
//!   leaves the copy with every frame up to the last sync (a torn last frame at worst).
//! * **Roll:** when the write thread leaves a segment, the sync thread syncs the WORKING file whole, then
//!   deletes the copy. Crash before that sync: the copy is still there and the boot repairs from it.
//!   Crash between the sync and the delete: a stale copy the working file already contains; the boot
//!   finds nothing to repair and deletes it.
//! * **Clean shutdown:** the same as a roll for the live segment: sync the working file, delete the copy.
//! * **Boot** ([`repair_from_durable_copies`], run under the directory lock before anything reads):
//!   for each copy, the working file's longest valid prefix is extended by the copy's whole frames that
//!   follow it, the working file is synced, and only THEN is the copy deleted. A crash mid-repair leaves
//!   the copy, and the next boot repeats the repair (it is idempotent).
//!
//! # Disk
//!
//! One extra file per live segment: at most one segment's size (64 MiB at the default), less for a
//! resumed segment (a hole below the resume point). Two while a roll's seal is in flight.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use crate::codec::dictionary::SegmentDictionary;
use crate::format::{HEADER, MAGIC};
use crate::frame::{JournalWalkEnd, walk_frames_in};
use crate::handoff::write_at;
use crate::record::record_sequence;
use crate::segment::segment_path;

/// The durable copy of segment `index`.
pub(crate) fn durable_path(dir: &Path, index: u64) -> PathBuf {
    dir.join(format!("journal-{index:08}.vjl.dur"))
}

/// The index of every durable copy in `dir`, ascending. An entry the directory listing cannot read
/// is said at ERROR (it may be a copy this repair then cannot see) and skipped.
fn durable_indices(dir: &Path) -> io::Result<Vec<u64>> {
    let mut idxs: Vec<u64> = std::fs::read_dir(dir)?
        .filter_map(|e| {
            let name = match e {
                Ok(entry) => entry.file_name().to_string_lossy().into_owned(),
                Err(e) => {
                    tracing::error!(error = %e, dir = %dir.display(), "journal directory entry \
                        unreadable at the durable-copy repair: a copy it hides is not repaired from");
                    return None;
                }
            };
            name.strip_prefix("journal-")?.strip_suffix(".vjl.dur")?.parse().ok()
        })
        .collect();
    idxs.sort_unstable();
    Ok(idxs)
}

/// Create (or empty) the durable copy of segment `index`, and sync the directory once so its NAME
/// survives a power cut too. A directory sync that fails is the `Err`: a copy whose name may not
/// survive is not a durable copy, so the caller treats it as one that could not be made (the open
/// refuses; a roll's segment is durable only at its seal).
pub(crate) fn create_durable(dir: &Path, index: u64) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(durable_path(dir, index))?;
    vike_utility::atomic_file::sync_dir(dir)?;
    Ok(file)
}

/// Delete the durable copy of segment `index` (gone already is fine).
pub(crate) fn remove_durable(dir: &Path, index: u64) -> io::Result<()> {
    match std::fs::remove_file(durable_path(dir, index)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// A header whose magic this build writes.
fn header_ok(b: &[u8]) -> bool {
    b.len() >= HEADER && u32::from_le_bytes(b[0..4].try_into().unwrap()) == MAGIC
}

/// The version field of a header, or 0 when the bytes are not there.
fn version_of(b: &[u8]) -> u32 {
    if b.len() >= 8 { u32::from_le_bytes(b[4..8].try_into().unwrap()) } else { 0 }
}

/// **Repair every working segment of `dir` from its durable copy, then delete the copies.** Run under
/// the directory's single-writer lock, before anything reads the journal: `Journal::open` and
/// the boot restore both call it. Returns one note per segment it changed.
///
/// Per copy: the working file's longest valid prefix (whole frames whose check passes, from the
/// header) is extended by the copy's whole frames that follow it — never a torn frame, the walk stops
/// at the first one in either file. A working file with no readable header takes the copy's; a
/// working file that does not exist (a crash mid-roll, after the copy was made and before the write
/// thread made the file) is made from the copy. A version the copy's header raised is raised in the
/// working file too. The working file is then synced, whether or not anything changed (after a process
/// crash its newest bytes may sit in the page cache only), and only then is the copy deleted.
pub fn repair_from_durable_copies(dir: &Path) -> io::Result<Vec<String>> {
    let mut notes = Vec::new();
    for index in durable_indices(dir)? {
        let durable = std::fs::read(durable_path(dir, index))?;
        // (a durable copy is checked for nothing, so it is never refused)
        match repair_one(dir, index, RepairSource::Durable(&durable))? {
            Repaired::Changed(note) | Repaired::Refused(note) => notes.push(note),
            Repaired::Unchanged => {}
        }
        remove_durable(dir, index)?;
    }
    Ok(notes)
}

/// What a repair copies whole frames from: a segment's DURABLE COPY, or a STAGE a holder kept past a crash
/// (`crate::hold`'s `drain_held_stages`), with what its control page says of it (`crate::stage`'s `StageCtrl`).
#[derive(Clone, Copy)]
#[cfg_attr(
    not(target_os = "linux"),
    expect(dead_code, reason = "a stage is drained on Linux only (`crate::hold`)")
)]
pub(crate) enum RepairSource<'a> {
    Durable(&'a [u8]),
    Stage { image: &'a [u8], first_sequence: u64, version: u32 },
}

/// What [`repair_one`] did to a working file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Repaired {
    Unchanged,
    /// The note a boot logs.
    Changed(String),
    /// A stage that failed its checks: the working file is untouched, and the reason.
    Refused(String),
}

/// **Extend segment `index`'s working file by the source's whole frames** that follow its longest valid prefix, then
/// sync it. A working file with no readable header takes the source's; one that does not exist is made from it. The
/// header version becomes the higher of the file's and the source's (a stage's: its control page's, written before the
/// frame that needed it). Dedup is by OFFSET: the working file is a byte prefix of its source from the resume point
/// on, so a frame already in it is never copied, and a part-written one is overwritten with itself.
///
/// A STAGE is checked first, and a stage that fails is [`Repaired::Refused`] with the file untouched: its control
/// page's first sequence is the working file header's, the frames it adds follow the file's last record by exactly
/// one sequence each (the header's first sequence for a file with no record), and its walk ends on a clean end,
/// never a frame that fails its check (the core writes a frame's length last, so a kill mid-frame leaves a zero
/// length). A held stage fails only when code is wrong, never when the disk is. A DURABLE COPY is checked for
/// nothing, as it never was.
pub(crate) fn repair_one(dir: &Path, index: u64, source: RepairSource<'_>) -> io::Result<Repaired> {
    let (src, what) = match source {
        RepairSource::Durable(bytes) => (bytes, "its durable copy"),
        RepairSource::Stage { image, .. } => (image, "its held stage"),
    };
    let path = segment_path(dir, index);
    let work = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    let work_has_header = header_ok(&work);
    // The segment's typed dictionary (format 39) as it stands at `from`: collected from the WORKING file's header,
    // because a resumed segment's copy holds nothing below the resume point. Without it every typed frame of the copy
    // past `from` would name words the walk never met and read as `ParseFailed`, and the power cut's window would not
    // be carried back.
    let mut dict = SegmentDictionary::default();
    // the walks keep no record: their order keys go to a table of their own
    let keys = std::sync::Arc::default();
    let mut last = None;
    // Where the source's frames are taken from: after the working file's last whole frame, or from the
    // source's own header when the working file has none.
    let from = if work_has_header {
        walk_frames_in(&work, HEADER, &mut dict, &keys, |rec| last = Some(record_sequence(&rec))).0
    } else if header_ok(src) {
        HEADER
    } else {
        // Neither file can be read from its start: nothing to recover from the source.
        return Ok(Repaired::Unchanged);
    };
    let mut copied = Vec::new();
    let (to, end) = walk_frames_in(src, from.max(HEADER).min(src.len()), &mut dict, &keys, |rec| {
        copied.push(record_sequence(&rec))
    });
    let to = to.max(from);
    let (have, copy) = match source {
        RepairSource::Durable(_) => {
            (if work_has_header { version_of(&work) } else { version_of(src) }, version_of(src))
        }
        RepairSource::Stage { first_sequence, version, .. } => {
            let header = if work_has_header { &work[..] } else { src };
            if let Some(why) = stage_refusal(header, first_sequence, last, &copied, &end) {
                return Ok(Repaired::Refused(why));
            }
            (version_of(header), version.max(version_of(src)))
        }
    };
    let existed = path.exists();
    let file =
        OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)?;
    let mut changed = Vec::new();
    if !work_has_header {
        write_at(&file, &src[..HEADER], 0)?;
        changed.push("the header".to_string());
    }
    if to > from {
        if file.metadata()?.len() < to as u64 {
            file.set_len(to as u64)?;
        }
        write_at(&file, &src[from..to], from as u64)?;
        changed.push(format!("frames at {from}..{to}"));
    }
    // A raised version reaches the source before any frame that needs it (the sync thread's copy, the core's control
    // page).
    if copy > have {
        write_at(&file, &copy.to_le_bytes(), 4)?;
        changed.push(format!("version {have} -> {copy}"));
    }
    file.sync_all()?;
    // a file made here keeps its NAME through a power cut too
    if !existed {
        vike_utility::atomic_file::sync_dir(dir)?;
    }
    Ok(if changed.is_empty() {
        Repaired::Unchanged
    } else {
        Repaired::Changed(format!(
            "journal segment {index}: repaired from {what} ({})",
            changed.join(", ")
        ))
    })
}

/// Why a held stage fails [`repair_one`]'s checks, or `None`. `header` is the one the repaired file will carry (the
/// working file's, else the stage's own), `last` the working file's last record, `copied` the sequences the stage adds,
/// `end` how its walk ended.
fn stage_refusal(
    header: &[u8],
    first_sequence: u64,
    last: Option<u64>,
    copied: &[u64],
    end: &JournalWalkEnd,
) -> Option<String> {
    // `header_ok` held for it: 16 bytes at least
    let header_first = u64::from_le_bytes(header[8..16].try_into().unwrap_or_default());
    if header_first != first_sequence {
        return Some(format!(
            "its control page names first sequence {first_sequence}, its segment's header {header_first}"
        ));
    }
    if let JournalWalkEnd::Corrupt(cause) = end {
        return Some(format!(
            "a frame in it fails ({}): the core writes every frame whole",
            cause.as_str()
        ));
    }
    let expected = last.map_or(header_first, |s| s + 1);
    if let Some(at) = copied.iter().enumerate().position(|(i, &s)| s != expected + i as u64) {
        return Some(format!(
            "it holds sequence {} where {} follows its working file",
            copied[at],
            expected + at as u64
        ));
    }
    None
}

#[path = "durable_tests.rs"]
#[cfg(test)]
mod durable_tests;
