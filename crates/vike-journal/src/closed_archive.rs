//! **The CLOSED-TRADE ARCHIVE**: the append-only file beside the journal's segments that keeps every closed trade a
//! live mount booked (decision 0271 item 8, `vike_core`'s `runtime/mount/closed_trades.rs`), so a `Snapshot` carries only
//! "archived through #N", the few rows not yet archived and the open lots, and its size does not grow with the
//! trades a mount closed.
//!
//! # The files
//!
//! Two files in `<journal dir>/`, never a second SQLite file, each a run of the journal's own frame
//! `[len: u32 LE][check: u32 FNV-1a32(payload)][payload]`, one per closed trade, each carrying its mount and its NUMBER
//! (its index in that mount's whole list): [`ARCHIVE_FILE`], whose payload is `serde_json(TradeClosedArchiveEntry)`,
//! FROZEN (read, never appended again), and [`TYPED_ARCHIVE_FILE`], the one written now (below). No segment scanner
//! names either (`journal-{idx}.vjl` is a segment), so the prune never deletes them, and a journal moved aside takes them
//! along.
//!
//! # Written once, off the fold
//!
//! The core only ENQUEUES a trade ([`TradeClosedArchive::enqueue`], an unbounded channel send that never blocks); the
//! thread `th-closed-archive` encodes it through the typed file's word table, appends a batch with one write, forces it
//! to disk (`sync_data`) and only then publishes how far it got ([`TradeClosedArchive::durable`]). So "archived" means
//! ON DISK: a `Snapshot` counts a row as
//! archived only once its write was synced, and a row the thread had not synced when the process died is still in
//! that `Snapshot`, or in the journal's tail as the fill it came from. A write that fails is said once (an ERROR) and the
//! thread publishes nothing more, so the rows stay in every `Snapshot` until the core restarts.
//!
//! # The typed file (SPEC_B B7, archive format 1)
//!
//! `<journal dir>/`[`TYPED_ARCHIVE_FILE`] holds the rows as numbers: about a third of a JSON row
//! (`closed_archive_tests.rs`'s `a_typed_row_is_under_a_third_of_its_json_frame`). This build WRITES it and never
//! appends [`ARCHIVE_FILE`] again, so a node rolled back to a build that reads only [`ARCHIVE_FILE`] (before PR 9a,
//! the reader) misses the rows written since: it says so at ERROR (`with_archived_rows` in vike-core's boot restore),
//! and no money moves (SPEC_B §4 B7 (a)). Its bytes, all of them:
//!
//! - **Header**, 8 bytes at offset 0, written with the file: [`TYPED_HEADER`], the magic `VJTA` then the archive format
//!   `1` as a `u32` LE (`56 4A 54 41 01 00 00 00`). A file shorter than it holds no row (a crash before it was whole);
//!   one whose 8 bytes differ (another file, a later archive format) is not read at all (one ERROR, one torn stretch),
//!   so a later build's file is never guessed at.
//! - **Frames** after it, the `.vja` frame: `[len: u32 LE][check: u32 LE FNV-1a32(payload)][payload]`, `len > 0`.
//! - **Payload**: a code byte, then
//!   - [`TYPED_DICTIONARY`] (`0`), a DICTIONARY frame: `count:u`, then `count` entries `(kind:u8, id:u, len:u, UTF-8)`,
//!     `SegmentDictionary::take_new`'s shape (`crate::codec::dictionary`). `kind` is `DictKind`'s code: `1` a
//!     Symbol (a row's `symbol`), `4` a Mount (a row's `mount_id`). The FILE is one scope: ids are dense from 1 in
//!     file order across every dictionary frame and kind, id 0 is the null word `""` and is never defined. An entry
//!     whose id is not the next one refuses its frame (torn), and an entry another frame of the file defined is never
//!     written again;
//!   - [`TYPED_ROW`] (`1`), a ROW (`crate::codec::wire`'s module doc: `len:u`, `n:u`, a `⌈n/8⌉`-byte presence bitmap,
//!     the present positions) of three positions: `0` `mount_id` (`M`: the Mount entry's id, absent for `""`), `1` `n`
//!     (`U`: a varint, absent for 0), `2` `row` (`Ty`: [`TradeClosedRow`]'s format-39 row, `crate::codec::rows`, never
//!     absent). The writer's encoder is `put_row!(w; M => &mount_id, U => &n, Ty => &row)` through the file's table.
//!   - Nothing may follow the row or the entries, and any other code is not this format: the frame is torn.
//! - **Numbers**: `u` is an unsigned LEB128 varint, as everywhere in the typed journal (`crate::codec::wire`).
//! - **The writer's duty** (stated here so the reader and it cannot drift): a word's dictionary frame goes in the SAME
//!   write and the same `sync_data` as the first row naming it, ahead of it; at open the writer seeds its table with
//!   [`read_typed`]'s walk of the file (so the words of a torn frame are defined again under the same next ids, as
//!   the reader resynchronizes to them), begins a file shorter than the header again from offset 0, and never appends
//!   to a file whose header differs ([`open_typed`], [`push_typed`]).
//!
//! # Read once, at a restart
//!
//! [`read_closed_archive`] walks [`ARCHIVE_FILE`] whole, then [`TYPED_ARCHIVE_FILE`]. A torn frame (a crash mid-append:
//! a length past the end, a payload that fails its check or does not parse, a typed row naming an id no EARLIER
//! dictionary frame of its file defined) is DROPPED, and the walk resynchronizes a byte at a time to the next frame
//! that passes its check, so the frames a later process appended after the torn bytes are read. A DUPLICATE (one
//! mount's number written twice: a restart writes again the rows its `Snapshot` and tail rebuilt) is dropped too, by
//! number: the LAST copy stands, the one the newest process wrote (the typed file's after the JSON file's). Cold: once
//! per boot, O(files).

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;

use serde::{Deserialize, Serialize};

use crate::codec::dictionary::SegmentDictionary;
use crate::codec::fields::{M, Ty, U};
use crate::codec::wire::{CodecError, CodecResult, Dec, Enc, get_row, put_row};
use crate::frame::fnv1a32;
use vike_model::{MountId, TradeClosedRow};

/// The JSON archive's file name in the journal's directory: the builds before the typed file wrote it, and it is
/// read first, never appended again.
pub const ARCHIVE_FILE: &str = "closed-trades.vja";

/// The TYPED archive's file name in the journal's directory (the module doc's "The typed file"), read after
/// [`ARCHIVE_FILE`].
pub const TYPED_ARCHIVE_FILE: &str = "closed-trades.vjt";

/// The typed archive's 8-byte header: the magic `VJTA`, then archive format 1 as a `u32` LE.
pub(crate) const TYPED_HEADER: [u8; 8] = *b"VJTA\x01\x00\x00\x00";

/// A typed payload's code: a dictionary frame.
pub(crate) const TYPED_DICTIONARY: u8 = 0;

/// A typed payload's code: one archived trade's row.
pub(crate) const TYPED_ROW: u8 = 1;

/// One frame of the archive: mount `mount_id`'s closed trade number `n` (its index in the mount's whole list).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TradeClosedArchiveEntry {
    pub mount_id: MountId,
    pub n: u64,
    pub row: TradeClosedRow,
}

/// **The archive's writer**, held by the core: [`Self::enqueue`] on the fold, the thread does the rest. Closing
/// ([`Self::close`]) or dropping it lets the thread write what is queued and joins it.
pub struct TradeClosedArchive {
    tx: Option<mpsc::Sender<TradeClosedArchiveEntry>>,
    /// The last sequence number handed out (`1` is the first trade enqueued).
    sent: u64,
    durable: Arc<AtomicU64>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for TradeClosedArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TradeClosedArchive")
            .field("sent", &self.sent)
            .field("durable", &self.durable())
            .finish()
    }
}

impl TradeClosedArchive {
    /// Open (or create) `dir`'s TYPED archive ([`TYPED_ARCHIVE_FILE`], `open_typed`) for appending and start its
    /// thread; [`ARCHIVE_FILE`] is never opened to write again. A typed file whose header this build does not write is
    /// an error, never appended to. Session start, never the fold.
    pub fn open(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(TYPED_ARCHIVE_FILE);
        let (file, dict) = open_typed(&path)?;
        let (tx, rx) = mpsc::channel();
        let durable = Arc::new(AtomicU64::new(0));
        let published = Arc::clone(&durable);
        let thread = std::thread::Builder::new()
            .name("th-closed-archive".into())
            .spawn(move || run_writer(file, dict, &rx, &published, &path))?;
        Ok(TradeClosedArchive { tx: Some(tx), sent: 0, durable, thread: Some(thread) })
    }

    /// Queue mount `mount_id`'s closed trade number `n` for the archive, and return its sequence number (the
    /// trade is on disk once [`Self::durable`] reaches it). Never blocks and touches no disk: the fold's one cost
    /// is the send.
    pub fn enqueue(&mut self, mount_id: MountId, n: u64, row: TradeClosedRow) -> u64 {
        self.sent += 1;
        if let Some(tx) = &self.tx {
            // A send fails only once the thread is gone (it panicked): nothing then reaches `durable`, so every
            // later row stays in the `Snapshot`.
            let _ = tx.send(TradeClosedArchiveEntry { mount_id, n, row });
        }
        self.sent
    }

    /// The highest sequence number whose trade is on disk (synced): every trade enqueued at or before it is.
    pub fn durable(&self) -> u64 {
        self.durable.load(Ordering::Acquire)
    }

    /// **Let the thread write everything queued, and join it**: [`Self::durable`] is then FINAL (every trade, unless a
    /// write failed), and a later [`Self::enqueue`] reaches no disk. No time bound: a clean stop joined this thread
    /// anyway, and a bound only let the exit `Snapshot` race the thread's last `sync_data` (a loaded disk lost it).
    /// Cold: a clean stop's exit `Snapshot`, and the drop.
    pub fn close(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for TradeClosedArchive {
    fn drop(&mut self) {
        self.close();
    }
}

/// **The typed file at `path`, opened to append, and the word table its frames define** (the module doc's "The
/// writer's duty"). The table is [`read_typed`]'s own walk, so a word a torn frame lost is defined again under the id the
/// reader resynchronizes to, and a word another frame defined is never written twice. A file shorter than the header
/// (new, or a crash cut it before its header was whole: it holds no row) begins again at offset 0 with the header,
/// synced; one whose header differs (another file, a later archive format) is refused.
fn open_typed(path: &Path) -> io::Result<(File, SegmentDictionary)> {
    let bytes = read_if_present(path)?.unwrap_or_default();
    let mut dict = SegmentDictionary::default();
    if !read_typed(&bytes, &mut dict, &mut TradeClosedArchiveRead::default()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{}: a header this build does not write (another file, or a later archive format)",
                path.display()
            ),
        ));
    }
    if bytes.len() >= TYPED_HEADER.len() {
        return Ok((OpenOptions::new().append(true).open(path)?, dict));
    }
    // `write`, since `append` cannot truncate: the cursor then stands at the header's end, where an append's would.
    let mut file = OpenOptions::new().create(true).write(true).truncate(true).open(path)?;
    file.write_all(&TYPED_HEADER)?;
    file.sync_data()?;
    Ok((file, dict))
}

/// The thread: each batch the channel holds, encoded through the file's word table `dict`, appended with one write,
/// synced, then published.
fn run_writer(
    mut file: File,
    mut dict: SegmentDictionary,
    rx: &mpsc::Receiver<TradeClosedArchiveEntry>,
    durable: &AtomicU64,
    path: &Path,
) {
    let mut written: u64 = 0;
    let mut buffer: Vec<u8> = Vec::new();
    while let Ok(first) = rx.recv() {
        buffer.clear();
        let mut batch = 0u64;
        for t in std::iter::once(first).chain(rx.try_iter()) {
            push_typed(&mut buffer, &mut dict, &t);
            batch += 1;
        }
        if let Err(e) = file.write_all(&buffer).and_then(|()| file.sync_data()) {
            tracing::error!(
                file = %path.display(),
                error = %e,
                "closed-trade archive: a write failed; the rows stay in every Snapshot until the core restarts"
            );
            // Publish nothing more, ever: a later success would publish numbers past the lost batch, and a `Snapshot`
            // would then count rows the file does not hold. The rest is drained so the core's sends cost nothing.
            while rx.recv().is_ok() {}
            return;
        }
        written += batch;
        durable.store(written, Ordering::Release);
    }
}

/// Appends `t`'s row frame to `buffer`, behind ONE dictionary frame of the words it names first, so both ride the
/// batch's one write and its one `sync_data` (the module doc's "The writer's duty").
fn push_typed(buffer: &mut Vec<u8>, dict: &mut SegmentDictionary, t: &TradeClosedArchiveEntry) {
    let mut row = vec![TYPED_ROW];
    put_typed_row(&mut Enc { out: &mut row, dict, sessions: None }, t)
        .expect("a closed trade encodes: no codec of its row refuses a value");
    if dict.has_new() {
        let mut words = vec![TYPED_DICTIONARY];
        dict.take_new(&mut Enc {
            out: &mut words,
            dict: &mut SegmentDictionary::default(),
            sessions: None,
        });
        push_payload(buffer, &words);
    }
    push_payload(buffer, &row);
}

/// `t` as the typed row `[mount_id M, n U, row Ty]`.
fn put_typed_row(w: &mut Enc<'_>, t: &TradeClosedArchiveEntry) -> CodecResult<()> {
    put_row!(w; M => &t.mount_id, U => &t.n, Ty => &t.row);
    Ok(())
}

/// Appends `payload`'s frame to `buffer`.
fn push_payload(buffer: &mut Vec<u8>, payload: &[u8]) {
    let len = u32::try_from(payload.len()).expect("a closed row is far below 4 GiB");
    buffer.extend_from_slice(&len.to_le_bytes());
    buffer.extend_from_slice(&fnv1a32(payload).to_le_bytes());
    buffer.extend_from_slice(payload);
}

/// What [`read_closed_archive`] found: each mount's trades by number, and what it dropped.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TradeClosedArchiveRead {
    pub trades: HashMap<MountId, BTreeMap<u64, TradeClosedRow>>,
    /// Stretches of torn bytes skipped (a crash mid-append leaves one; so does a typed file whose header this build
    /// does not read, skipped whole).
    pub torn: usize,
    /// Copies of a mount's number dropped for a later one.
    pub duplicates: usize,
}

/// **Read `dir`'s archive once** (the module doc's "Read once"): [`ARCHIVE_FILE`], then [`TYPED_ARCHIVE_FILE`], every
/// frame that passes its check and parses, the last copy of each mount's number standing. A directory with neither file
/// reads empty; a file that exists and cannot be read is an error.
pub fn read_closed_archive(dir: &Path) -> io::Result<TradeClosedArchiveRead> {
    let mut out = TradeClosedArchiveRead::default();
    if let Some(bytes) = read_if_present(&dir.join(ARCHIVE_FILE))? {
        walk(&bytes, 0, &mut out, |payload| serde_json::from_slice(payload).ok().map(Some));
    }
    let typed = dir.join(TYPED_ARCHIVE_FILE);
    if let Some(bytes) = read_if_present(&typed)?
        && !read_typed(&bytes, &mut SegmentDictionary::default(), &mut out)
    {
        tracing::error!(
            file = %typed.display(),
            header = ?&bytes[..TYPED_HEADER.len()],
            "closed-trade archive: a header this build does not read (another file, or a later archive format); \
             none of its rows is restored"
        );
    }
    Ok(out)
}

/// `path`'s bytes, `None` when there is no such file.
fn read_if_present(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// **A typed file's rows into `out`, its words into `dict`** (the module doc's "The typed file"; the writer seeds its
/// table with this walk). `false` for a header this build does not read: nothing is read, one torn stretch. A file
/// shorter than the header reads no row, its bytes (if any) one torn stretch.
pub(crate) fn read_typed(
    bytes: &[u8],
    dict: &mut SegmentDictionary,
    out: &mut TradeClosedArchiveRead,
) -> bool {
    let Some(header) = bytes.get(..TYPED_HEADER.len()) else {
        out.torn += usize::from(!bytes.is_empty());
        return true;
    };
    if header != TYPED_HEADER {
        out.torn += 1;
        return false;
    }
    walk(bytes, TYPED_HEADER.len(), out, |payload| typed_payload(payload, dict).ok());
    true
}

/// One typed payload: a dictionary frame defines its words in `dict` (all or none) and reads as `None`; a row is
/// read through `dict`.
fn typed_payload(
    payload: &[u8],
    dict: &mut SegmentDictionary,
) -> CodecResult<Option<TradeClosedArchiveEntry>> {
    let (&code, body) = payload.split_first().ok_or(CodecError::Truncated)?;
    match code {
        TYPED_DICTIONARY => {
            let (before, empty) = (dict.len(), SegmentDictionary::default());
            let mut r = Dec::new(body, &empty);
            let read = dict.read_entries(&mut r).and_then(|()| whole(&r));
            if read.is_err() {
                dict.truncate(before);
            }
            read.map(|()| None)
        }
        TYPED_ROW => {
            let r = &mut Dec::new(body, dict);
            let (mount_id, n, row) = get_row!(r; M, U, Ty);
            whole(r)?;
            Ok(Some(TradeClosedArchiveEntry { mount_id, n, row }))
        }
        _ => Err(CodecError::UnknownCode),
    }
}

/// Refuses bytes left after what `r` read.
fn whole(r: &Dec<'_>) -> CodecResult<()> {
    if r.remaining() == 0 { Ok(()) } else { Err(CodecError::NotTyped) }
}

/// Walks the frames of `bytes` from `at` into `out`: `take` reads a payload as a row, `Some(None)` for one that holds
/// none, `None` for one that does not parse (torn: resynchronized a byte at a time).
fn walk(
    bytes: &[u8],
    mut at: usize,
    out: &mut TradeClosedArchiveRead,
    mut take: impl FnMut(&[u8]) -> Option<Option<TradeClosedArchiveEntry>>,
) {
    let mut in_torn = false;
    while at + 8 <= bytes.len() {
        match frame_at(bytes, at).and_then(|(payload, next)| Some((take(payload)?, next))) {
            Some((entry, next)) => {
                if let Some(t) = entry
                    && out.trades.entry(t.mount_id).or_default().insert(t.n, t.row).is_some()
                {
                    out.duplicates += 1;
                }
                (at, in_torn) = (next, false);
            }
            None => {
                out.torn += usize::from(!in_torn);
                (at, in_torn) = (at + 1, true);
            }
        }
    }
    out.torn += usize::from(!in_torn && at < bytes.len());
}

/// The payload of the frame at `at` and the offset after it, when one starts there whole and passes its check.
fn frame_at(bytes: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let len = u32::from_le_bytes(bytes[at..at + 4].try_into().ok()?) as usize;
    let end = at.checked_add(8)?.checked_add(len)?;
    if len == 0 || end > bytes.len() {
        return None;
    }
    let check = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().ok()?);
    let payload = &bytes[at + 8..end];
    (fnv1a32(payload) == check).then_some((payload, end))
}

/// Each frame of the typed file `bytes` up to the first torn one: where it starts, where it ends, and the trade it
/// holds (`None` for a dictionary frame). Test support: a crash test cuts the file inside one
/// (`crates/vike-core/tests/journal/closed_trades_restart.rs`).
#[cfg(any(test, feature = "test-support"))]
pub fn typed_archive_frames(bytes: &[u8]) -> Vec<(usize, usize, Option<TradeClosedArchiveEntry>)> {
    let (mut dict, mut at, mut frames) =
        (SegmentDictionary::default(), TYPED_HEADER.len(), Vec::new());
    while at + 8 <= bytes.len()
        && let Some((payload, end)) = frame_at(bytes, at)
        && let Ok(entry) = typed_payload(payload, &mut dict)
    {
        frames.push((at, end, entry));
        at = end;
    }
    frames
}

#[path = "closed_archive_tests.rs"]
#[cfg(test)]
mod closed_archive_tests;
