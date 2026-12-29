//! [`Journal`] — the single-writer append side: open/resume, framing, the segment roll, the
//! flush barrier and the `Drop` that stops the journal's threads live in this file. The `append_*`
//! verbs are `writer/append.rs`'s and the offline readers and prune (`read_all`,
//! `latest_segment_version`, `prune_before_latest_snap`) are `writer/offline.rs`'s — each an
//! `impl Journal` block over the private state this file owns.
//!
//! ⚠ This is the FOLD-PATH type. The asynchronous journal (decision 0279): after [`Journal::open`] it touches NO segment file. Every frame goes into an
//! STAGE laid out like the segment (a memfd on Linux, `crate::stage`), and the position is published with one
//! Release store;
//! the WRITE thread (`handoff.rs`) hands the frames to the kernel with `pwrite` and the SYNC thread
//! (`sync.rs`) makes them durable. A roll swaps the stage and sends the write thread one message; a
//! header stamp is one message. The one wait the fold may run is an order's [`WriteFence::wait`],
//! from `vike_execution::Engine::fence_send`. [`Journal::flush`] is a barrier for tools and
//! tests, NOT for the fold.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use memmap2::{MmapMut, MmapRaw};
use vike_model::orders::client_id::OrderSessionsRender;

use super::frame::{JournalCorruptCause, JournalWalkEnd, fnv1a32, walk_frames_in};
use super::handoff::{Segment, ToWriter, WriteFence, WriteThread, pos};
use super::record::record_sequence;
use super::segment::{
    PREP_WATERMARK_PERCENT, prep_path, reserve_blocks, segment_path, warm_ahead_raw,
};
use super::sync::{JournalDurableWatch, JournalSyncShared, JournalSyncer, sync_chunk_bytes};
use crate::codec::dictionary::SegmentDictionary;
use crate::format::{
    BASE_VERSION, HEADER, MAGIC, MIN_READABLE_VERSION, TYPED_VERSION, check_range,
};
use crate::hold::{HoldThread, StageHolder};
use crate::lock::JournalLock;
use crate::stage::{CTRL_VERSION, StageMemory, ctrl_bytes};

mod append;
mod offline;
pub use offline::{EXECUTION_STREAM_HOLD_MS, JournalReadHalt, TORN_DIR};

#[derive(Debug, Clone)]
pub struct JournalFileConfig {
    pub segment_bytes: u64,
    /// No longer read: it paced the per-`flush_every` `msync(MS_ASYNC)` of the mapped write, which
    /// the asynchronous journal does not have. Kept so every config literal still compiles.
    pub flush_every: u32,
}
impl Default for JournalFileConfig {
    fn default() -> Self {
        JournalFileConfig { segment_bytes: 64 * 1024 * 1024, flush_every: 256 }
    }
}

pub struct Journal {
    dir: PathBuf,
    config: JournalFileConfig,
    /// Where `frame_checked` puts every frame: memory (`crate::stage`) laid out like the live segment, offset
    /// for offset (a rolled segment's header included). Shared with the write and sync threads.
    stage: Arc<MmapRaw>,
    /// The live segment's ordinal in this process (0 = the one `open` resumed or made): the high half
    /// of every published position (`handoff::pos`).
    ordinal: u64,
    pub(super) segment_index: u64,
    pub(super) cursor: usize,
    /// The format version the live segment's header carries right now (see
    /// [`crate::format::BASE_VERSION`]): raised by `require_version`, carried across a roll, never
    /// lowered.
    version: u32,
    sequence: u64,
    /// Offset up to which a sync has been REQUESTED of the sync thread — deliberately NOT one that
    /// has completed (that is `JournalSyncShared::synced_to`, which the appender never reads and never
    /// waits on). `queued_to..cursor` is the region no sync has been asked for yet;
    /// [`sync_chunk_bytes`] bounds how large it is allowed to get before one is.
    pub(super) queued_to: usize,
    /// This segment's un-synced debt ceiling (see [`sync_chunk_bytes`]).
    pub(super) sync_chunk: usize,
    /// The duplicate-instance interlock on `dir`, held for this journal's whole lifetime and
    /// released on drop (see [`crate::lock`]), after `Drop` has stopped both threads.
    _lock: JournalLock,
    /// In-flight preparation of the NEXT segment (see `prepare_next`): its file, which the write
    /// thread renames into place, and the warmed stage the core goes on in. Joined by
    /// [`Self::roll`] once it has finished: a roll never waits for it.
    prep: Option<std::thread::JoinHandle<Option<StageMemory>>>,
    /// The live stage's control page and the `vjl-hold` thread ([`StageCold`]), BOXED: read at a roll and a version
    /// raise only, so the fold's state carries one pointer for them.
    cold: Box<StageCold>,
    /// The watermarks the core, the write thread and the sync thread share.
    shared: Arc<JournalSyncShared>,
    /// The write thread. `Option` only so `Drop` can stop it; always `Some` while the journal lives.
    writer: Option<WriteThread>,
    /// The sync thread. `Option` only so `Drop` can stop it AFTER the write thread.
    syncer: Option<JournalSyncer>,
    /// A cadence `Snapshot` is with the write thread (`append_snap_deferred`) and not framed yet: it holds the next
    /// sequence, so [`Self::settle_snapshot`] frames it before anything else is.
    snapshot_pending: bool,
    /// The write-ahead records of ONE strategy submit the core is holding (`append.rs`'s `defer_submits`), framed
    /// before any other record, or dropped unwritten when the core coalesces the order's denial. `None` while
    /// nothing is held, which is all any other append pays.
    deferred: Option<Vec<append::DeferredSubmit>>,
    /// The encoder's state ([`WriterCodec`]), BOXED: a core holds its `Journal` inline in its fold's state, so it
    /// takes one pointer there.
    codec: Box<WriterCodec>,
}

/// The stage's rare state, behind one pointer of [`Journal`] (journal fix C: `crate::stage`, `crate::hold`).
struct StageCold {
    /// The live stage's CONTROL page (`crate::stage`'s module doc): written at `open`, at a roll and at a raise.
    ctrl: MmapRaw,
    /// The thread that hands every stage's memfd to the holder process: `Some` only for a journal opened with a
    /// [`StageHolder`] on Linux ([`Journal::open_held`]).
    hold: Option<HoldThread>,
}

/// What the writer's encoder keeps between appends (format 39, decision 0316), behind one pointer of [`Journal`].
struct WriterCodec {
    /// The buffer every record is encoded into (`append.rs`'s `frame_record`), kept so the next one allocates nothing.
    payload: Vec<u8>,
    /// The live segment's WORD TABLE: every word its records name, by id. Seeded from the segment's dictionary frames
    /// when `open` resumes it, emptied by [`Journal::roll`]: a table never outlives its file.
    dict: SegmentDictionary,
    /// The buffer a dictionary frame is encoded into (`append.rs`'s `frame_typed`), kept like the record's.
    words: Vec<u8>,
    /// The table every order key this journal writes is rendered through ([`Journal::share_order_sessions`]): the
    /// core's. `None` until it is shared: a record that names an order is refused then, never written under another.
    sessions: Option<Arc<dyn OrderSessionsRender>>,
    /// TEST SUPPORT: this journal writes the NAMED payload a build before format 39 wrote (`Journal::open_named`).
    #[cfg(any(test, feature = "test-support"))]
    named: bool,
}

impl Journal {
    /// Open (or resume) the journal directory `dir` as its EXCLUSIVE writer.
    ///
    /// Takes the duplicate-instance lock FIRST — before any segment is mapped — so a second
    /// instance fails fast with a clear [`io::ErrorKind::AddrInUse`] error naming the directory
    /// instead of silently interleaving WAL frames into a live journal. The lock is held until
    /// this value drops. Read-only entry points (`read_all`, `latest_segment_version`,
    /// `read_since`, `prune_before_latest_snap`) are unaffected — they never lock.
    ///
    /// It resumes the highest segment at the end of its readable frames when nothing lies past them;
    /// otherwise it closes that segment and goes on in a new one (`close_dirty_tail`). This is the
    /// one place the core thread maps a segment file: session start, to read it.
    ///
    /// Every segment it begins is TYPED (format 39, decision 0316). A typed segment is resumed with its word table
    /// (its dictionary frames, read by the same walk); a NAMED one (34..=38, an older build's) is left as it is and
    /// never appended to: the records go on in a new typed segment.
    pub fn open(dir: &Path, config: JournalFileConfig) -> io::Result<Self> {
        Self::open_writing(dir, config, false, None)
    }

    /// [`Self::open`], with every stage HELD by a holder process `holder` starts (`crate::hold`'s module doc): a crash
    /// of this process then loses nothing it framed, as the next boot's drain copies it into the working segment. On
    /// Linux only; `None`, or elsewhere, is [`Self::open`]. The tradehub's cores pass one
    /// ([`StageHolder::multicall`]); no other journal does.
    pub fn open_held(
        dir: &Path,
        config: JournalFileConfig,
        holder: Option<StageHolder>,
    ) -> io::Result<Self> {
        Self::open_writing(dir, config, false, holder)
    }

    /// TEST SUPPORT: [`Self::open`] for a journal that writes the NAMED payload (msgpack, formats 34..=38) a build
    /// before format 39 wrote, stamped 34 from its first byte and raised lazily as that build raised it: the fixture
    /// of an older build's segment, which this build reads and restores. It resumes a named segment and closes a
    /// typed one, going on in a segment stamped 38, the last named format.
    #[cfg(any(test, feature = "test-support"))]
    pub fn open_named(dir: &Path, config: JournalFileConfig) -> io::Result<Self> {
        Self::open_writing(dir, config, true, None)
    }

    /// **The table every order key this journal writes is rendered through**: the core's (`vike_execution`'s
    /// `OrderRegistry::sessions`, decision 0317), handed once, right after [`Self::open`]. Until then a record that names
    /// an order is refused (an append fails), never written under another table, which would render it as some other
    /// text. Its render face alone: a writer reads no text (decision 0317's amendment of 2026-12-28).
    pub fn share_order_sessions(&mut self, sessions: Arc<dyn OrderSessionsRender>) {
        // the rows the table's keys were written from are another table's now
        self.codec.dict.forget_session_rows();
        self.codec.sessions = Some(sessions);
    }

    /// [`Self::open`], writing the named payload when `named` (a test's `Journal::open_named`, never a shipped build),
    /// its stages held when `holder` is `Some` ([`Self::open_held`]).
    fn open_writing(
        dir: &Path,
        config: JournalFileConfig,
        named: bool,
        holder: Option<StageHolder>,
    ) -> io::Result<Self> {
        let floor = if named { crate::format::BINARY_VERSION } else { BASE_VERSION };
        // A frame of any size fits (`roll`); a segment that cannot hold its own header cannot be opened.
        if config.segment_bytes < HEADER as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "journal segment_bytes {} is below a segment's {HEADER}-byte header",
                    config.segment_bytes
                ),
            ));
        }
        std::fs::create_dir_all(dir)?;
        // Duplicate-instance interlock. Acquired before the segment scan/map so a refused second
        // instance never touches (let alone extends or restamps) the live journal's files. On the
        // error paths below the guard drops here and releases — a failed open leaves no lock held.
        let lock = JournalLock::acquire(dir)?;
        // A power cut may have left a working segment shorter than its durable copy: repair every
        // one BEFORE anything below reads a segment (`durable.rs`).
        for note in crate::durable::repair_from_durable_copies(dir)? {
            tracing::warn!(dir = %dir.display(), "{note}");
        }
        // A crash of the process before this one may have left frames in stages a holder keeps (`crate::hold`): copied
        // into their working segments here, before anything below reads one.
        for note in crate::hold::drain_held_stages(dir)? {
            tracing::warn!(dir = %dir.display(), "{note}");
        }
        // resume: find the highest existing segment, else create segment 0
        let mut max_index: Option<u64> = None;
        for e in std::fs::read_dir(dir)? {
            let name = e?.file_name().to_string_lossy().into_owned();
            if let Some(n) = name.strip_prefix("journal-").and_then(|s| s.strip_suffix(".vjl"))
                && let Ok(i) = n.parse::<u64>()
            {
                max_index = Some(max_index.map_or(i, |m: u64| m.max(i)));
            }
        }
        let (segment_index, first_sequence) = match max_index {
            Some(index) => (index, Self::first_sequence_if_unstamped(dir, index)?),
            None => (0, 0),
        };
        let (mut map, file, version) =
            Self::map_segment(dir, segment_index, first_sequence, &config, floor)?;
        // scan existing records to find cursor + next seq (validates as it goes), and a typed segment's word table
        let mut seq = u64::from_le_bytes(map[8..16].try_into().unwrap());
        let mut dict = SegmentDictionary::default();
        // the scan keeps no record: its order keys are read and dropped
        let (cursor, end) =
            walk_frames_in(&map, HEADER, &mut dict, None, |rec| seq = record_sequence(&rec) + 1);
        // A directory with no segment has no tail to read.
        let dirty =
            max_index.is_some() && close_dirty_tail(&mut map, cursor, &end, dir, segment_index);
        // No segment mixes two codecs. A typed segment, for a test's named writer, is left as it is: closed where its
        // frames end, as a dirty tail is, and the records go on in a new named segment (the stamp a roll carries). A
        // typed writer never resumes a named one: it is below the floor (`map_segment`).
        let (version, roll) = if (version >= TYPED_VERSION) != named {
            (version, dirty)
        } else {
            (crate::format::REBALANCE_ID_VERSION, true)
        };
        let segment_len = map.len();
        // `open_writing` refused a segment shorter than its header
        let header: [u8; HEADER] = map[..HEADER].try_into().unwrap_or_default();
        // From here on the core holds no mapping of any segment file.
        drop(map);
        // The resumed bytes must be durable in the working file itself: the new durable copy holds
        // nothing below the resume point. Session start, once (cheap after a clean stop, which
        // synced it already).
        file.sync_all()?;
        let StageMemory { ctrl, image, fd } = StageMemory::new(segment_len)?;
        let stage = Arc::new(image);
        // The stage carries its segment's header, and its control page what a drain needs to place it: the first
        // sequence and version its file's header carries (`crate::stage`). No thread copies below the cursor here.
        stage_write(&stage, 0, &header);
        let first = u64::from_le_bytes(header[8..16].try_into().unwrap_or_default());
        let header_version = u32::from_le_bytes(header[4..8].try_into().unwrap_or_default());
        stage_write(&ctrl, 0, &ctrl_bytes(segment_index, first, header_version));
        warm_ahead_raw(&stage, cursor);
        // Every watermark starts at the resumed cursor: those bytes are in the file already (and
        // durable), so no thread owes anything for them.
        let shared = Arc::new(JournalSyncShared::default());
        for w in [&shared.appended, &shared.staged, &shared.written, &shared.target] {
            w.store(pos(0, cursor), Ordering::Release);
        }
        let syncer = JournalSyncer::spawn(
            dir.to_path_buf(),
            segment_index,
            Arc::clone(&stage),
            cursor,
            Arc::clone(&shared),
        )?;
        let writer = WriteThread::spawn(
            Segment {
                ordinal: 0,
                index: segment_index,
                file,
                stage: Arc::clone(&stage),
                off: cursor,
            },
            Arc::clone(&shared),
            syncer.sender(),
            dir.to_path_buf(),
            config.clone(),
        )?;
        let segment_bytes = config.segment_bytes;
        let mut j = Journal {
            dir: dir.to_path_buf(),
            sync_chunk: sync_chunk_bytes(segment_bytes),
            config,
            stage,
            ordinal: 0,
            segment_index,
            cursor,
            version,
            sequence: seq,
            // Re-base the sync debt onto the RESUMED cursor: starting at HEADER would make this
            // session's first chunk sync re-cover the whole resumed prefix.
            queued_to: cursor,
            _lock: lock,
            prep: None,
            cold: Box::new(StageCold {
                ctrl,
                hold: holder
                    .and_then(|h| HoldThread::spawn(dir, h, Arc::clone(&shared), segment_bytes)),
            }),
            shared,
            writer: Some(writer),
            syncer: Some(syncer),
            snapshot_pending: false,
            deferred: None,
            codec: Box::new(WriterCodec {
                payload: Vec::new(),
                dict,
                words: Vec::new(),
                sessions: None,
                #[cfg(any(test, feature = "test-support"))]
                named,
            }),
        };
        if let (Some(h), Some(fd)) = (&j.cold.hold, fd) {
            h.hold(0, fd);
        }
        if roll {
            j.roll(HEADER)?;
        }
        Ok(j)
    }

    /// Map segment `index` for `open` to read (session start, never the append path), creating it
    /// sized and block-reserved when it is new, and stamp or restamp its header.
    ///
    /// `floor` is the format version the segment is stamped with at least: a fresh segment gets
    /// `floor`; a resumed one gets the higher of what it carries and `floor`.
    ///
    /// One of this journal's audited unsafe sites (`MmapMut::map_mut`): the crate lint is
    /// `unsafe_code = "deny"`, and this per-fn `#[expect(unsafe_code)]` is a named carve-out.
    #[expect(unsafe_code)]
    fn map_segment(
        dir: &Path,
        index: u64,
        first_sequence: u64,
        config: &JournalFileConfig,
        floor: u32,
    ) -> io::Result<(MmapMut, File, u32)> {
        // `map[0..16]` below is in range: `open` refused a `segment_bytes` under HEADER.
        let path = segment_path(dir, index);
        // truncate(false) is load-bearing: reopening an existing segment MUST keep its bytes so
        // the resume scan can find the prior records; truncating would wipe the journal.
        let file =
            OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)?;
        if file.metadata()?.len() < config.segment_bytes {
            file.set_len(config.segment_bytes)?; // size it: appends never extend the file
        }
        // ...and materialize its BLOCKS (`reserve_blocks`), so the write thread's `pwrite`s never
        // pay a filesystem allocation either.
        reserve_blocks(&file, config.segment_bytes);
        // SAFETY: `MmapMut::map_mut` is unsafe by signature — the caller promises the file is not
        // resized/truncated by another handle while mapped. This journal owns `path` exclusively
        // (the directory lock), the mapping lives only for `open`'s scan, and nothing resizes the
        // file meanwhile, so the contract holds.
        let mut map = unsafe { MmapMut::map_mut(&file)? };
        let version = if u32::from_le_bytes(map[0..4].try_into().unwrap()) != MAGIC {
            // fresh (zero-filled) segment — stamp magic | version | first_sequence
            map[0..4].copy_from_slice(&MAGIC.to_le_bytes());
            map[4..8].copy_from_slice(&floor.to_le_bytes());
            map[8..16].copy_from_slice(&first_sequence.to_le_bytes());
            floor
        } else {
            // Resuming an EXISTING segment. A version this build cannot read (too old, or FORWARD
            // of it) still fails loudly — appending frames next to an incompatible serde shape
            // would interleave records no single reader can walk. A SUPPORTED-but-older version is
            // UPGRADED IN PLACE, up to `floor` and no further (see `crate::format::BASE_VERSION`),
            // and never across the codec: a named segment stamped typed would read as rows (`open`
            // closes it instead).
            let found = u32::from_le_bytes(map[4..8].try_into().unwrap());
            // `check_version`'s range; a test's named writer resumes the named segments it writes, all below the floor
            check_range(found, floor.min(MIN_READABLE_VERSION))?;
            let same_codec = (found >= TYPED_VERSION) == (floor >= TYPED_VERSION);
            let version = if same_codec { found.max(floor) } else { found };
            if version != found {
                map[4..8].copy_from_slice(&version.to_le_bytes());
            }
            version
        };
        Ok((map, file, version))
    }

    /// ASK the sync thread to make everything appended so far durable, and return immediately. **This
    /// is the whole append-side cost of the sync policy**: one atomic store, one atomic swap, and at
    /// most one channel send — never a sync, never a wait.
    ///
    /// `queued_to` advances even when the send is skipped (a wake is already queued) or fails (the
    /// sync thread is gone). A failure is the documented degradation, not an append error.
    ///
    /// # The SECOND caller: the cadence-snapshot checkpoint
    ///
    /// `pub` for `crates/vike-core/src/runtime/cold/publish.rs`'s `write_snap`, which ends every `Snapshot` by
    /// asking for the checkpoint to reach disk. What the sync thread does with the request is the
    /// live-segment policy (`crate::measure::LiveFlush`).
    #[inline]
    pub fn queue_sync(&mut self) {
        self.queued_to = self.cursor;
        if let Some(s) = &self.syncer {
            s.request(pos(self.ordinal, self.cursor));
        }
    }

    /// Build the NEXT segment ahead of time on a worker thread: its file, sized AND block-reserved
    /// (renamed into place by the write thread at the roll), and the stage the core will write it into
    /// (`crate::stage`), its first window warmed. Its control page is the roll's to write: a busy worker's stage
    /// serves a LATER roll. One `std::thread::spawn` on ONE append per segment —
    /// the append that first crosses [`PREP_WATERMARK_PERCENT`].
    ///
    /// Best-effort throughout, like [`reserve_blocks`]: an I/O error leaves no `.prep` file (the
    /// write thread then makes the segment itself), and a failed stage leaves the roll to map one.
    fn prepare_next(&mut self) {
        if self.prep.is_some() {
            return;
        }
        let path = prep_path(&self.dir, self.segment_index + 1);
        let live = segment_path(&self.dir, self.segment_index + 1);
        let len = self.config.segment_bytes;
        self.prep = std::thread::Builder::new()
            .name("vjl-prep".into())
            .spawn(move || {
                // `create(true).truncate(true)`: a leftover `.prep` from a previous crash is
                // reused rather than tripping us up. Nothing reads this file until the write
                // thread renames it, so truncating is safe.
                if let Ok(f) = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&path)
                {
                    if f.set_len(len).is_err() {
                        let _ = std::fs::remove_file(&path); // never leave a short file
                    } else {
                        reserve_blocks(&f, len);
                    }
                }
                // A roll that did not wait for this worker (`roll`) had the write thread make the segment itself:
                // nothing renames this `.prep` any more. (One the write thread renamed is gone already; one it made
                // its segment past before this look, it removed after its create: `handoff.rs`'s `open_rolled`.)
                if live.exists() {
                    let _ = std::fs::remove_file(&path);
                }
                let stage = StageMemory::new(usize::try_from(len).ok()?).ok()?;
                warm_ahead_raw(&stage.image, 0);
                Some(stage)
            })
            .ok();
    }

    /// The sequence the next record appended takes (a `Snapshot` still with the write thread holds the one before, and
    /// the records [`Self::defer_submits`] holds the ones before it).
    pub fn next_sequence(&self) -> u64 {
        let held = self.deferred.as_ref().map_or(0, |d| d.len() as u64);
        self.sequence + u64::from(self.snapshot_pending) + held
    }

    /// Hand a cadence `Snapshot`'s encode to the write thread (`append.rs`'s `append_snap_deferred`) and wake it.
    pub(super) fn hand_snapshot(&mut self, job: crate::handoff::SnapshotJob) {
        self.shared.snapshot.hand(job);
        if let Some(w) = &self.writer {
            w.wake();
        }
        self.snapshot_pending = true;
    }

    /// Wake a parked write thread ahead of an order's fence (`append.rs`'s order records; decision 0279's amendment
    /// of 2026-11-27): one futex wake when it is parked, one atomic swap when it spins.
    #[inline]
    pub(super) fn wake_writer(&self) {
        if let Some(w) = &self.writer {
            w.wake();
        }
    }

    /// Frame the `Snapshot` the write thread holds, if any: at once when it is encoded, after the wait when it is
    /// being encoded, encoded here when the write thread has not started it (`crate::handoff`'s `SnapshotSlot`). Then
    /// ask for the checkpoint's sync. One bool read when none is pending.
    #[inline]
    pub(super) fn settle_snapshot(&mut self) -> io::Result<()> {
        if !self.snapshot_pending {
            return Ok(());
        }
        self.frame_snapshot()
    }

    #[cold]
    #[inline(never)]
    fn frame_snapshot(&mut self) -> io::Result<()> {
        self.snapshot_pending = false;
        let (check, payload) = self.shared.snapshot.settle().ok_or_else(|| {
            io::Error::other(
                "the journal write thread could not encode the Snapshot (its encode panicked or was refused)",
            )
        })?;
        self.frame_checked(check, &payload, false)?;
        self.queue_sync();
        Ok(())
    }

    /// Whether a cadence `Snapshot` is with the write thread, not framed yet ([`Self::append_snap_deferred`]).
    #[inline]
    pub fn snapshot_pending(&self) -> bool {
        self.snapshot_pending
    }

    /// The core's idle point, before it parks on its lanes: frame the `Snapshot` the write thread holds once it is
    /// ENCODED (a copy into the stage), and otherwise leave it, so the caller decides how to wait: waiting
    /// unconditionally, or encoding it here, would put the encode back in front of a message arriving meanwhile
    /// (measured on the A/B, decision 0279's amendment). vike-core's idle point polls this while no message waits
    /// (`crates/vike-core/src/runtime/cold/run_loop.rs`'s `settle_snapshot_while_idle`). One bool read when none is pending.
    #[inline]
    pub fn settle_pending_snapshot(&mut self) -> io::Result<()> {
        if self.snapshot_pending && self.shared.snapshot.is_done() {
            return self.frame_snapshot();
        }
        Ok(())
    }

    /// The core's idle point once it has waited past its bound (`crates/vike-core/src/runtime/cold/run_loop.rs`'s
    /// `settle_snapshot_while_idle`): [`Self::settle_pending_snapshot`], and also encode here a `Snapshot` the write
    /// thread has NOT taken up (one retrying a failed hand-off never does). One it is encoding is left to finish. One
    /// bool read when none is pending.
    #[inline]
    pub fn settle_snapshot_unless_encoding(&mut self) -> io::Result<()> {
        if self.snapshot_pending && !self.shared.snapshot.is_taken() {
            return self.frame_snapshot();
        }
        Ok(())
    }

    /// The wait an order runs before it leaves the process (`handoff.rs`'s "The order path"): it
    /// returns once every record appended so far, a lazy tail of execution reports excepted, is in the segment
    /// file's page cache, or at once while a held journal's ride is open (`handoff.rs`'s "A held stage is ridden").
    pub fn write_fence(&self) -> WriteFence {
        self.writer.as_ref().expect("open spawns the write thread").fence()
    }

    /// How the write thread stands ([`crate::JournalWriteHealth`]): five atomic loads, for a core its fence halted,
    /// never the fold.
    pub fn write_health(&self) -> crate::JournalWriteHealth {
        crate::JournalWriteHealth::of(&self.shared)
    }

    /// Tests only: hold every hand-off of the write thread (`true`) as a stalled filesystem holds a `pwrite`, or let
    /// it go on (`false`). Release it before the journal drops: a held stop never ends.
    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_writes(&self, hold: bool) {
        self.shared.hold_writes.store(hold, Ordering::Release);
    }

    /// Tests only: every stage of a segment ordinal below this the holder process holds (0: none,
    /// [`Self::open_held`]); and the live stage's ordinal, to compare it with.
    #[cfg(all(target_os = "linux", any(test, feature = "test-support")))]
    pub fn stages_held_below(&self) -> (u64, u64) {
        (self.shared.held_limit.load(Ordering::Acquire), self.ordinal)
    }

    /// Tests only: whether an order's fence would ride a held stage now (`handoff.rs`'s "A held stage is ridden").
    #[cfg(all(target_os = "linux", any(test, feature = "test-support")))]
    pub fn rides(&self) -> bool {
        self.write_fence().rides(self.shared.appended.load(Ordering::Acquire))
    }

    /// Tests only: the pid of the holder process `vjl-hold` talks to, 0 while none.
    #[cfg(any(test, feature = "test-support"))]
    pub fn stage_holder_pid(&self) -> u32 {
        self.shared.holder_pid.load(Ordering::Acquire)
    }

    /// Raise the live segment's header to `needed` BEFORE a record a reader of the old stamp cannot
    /// parse is written into it (see [`crate::format::BASE_VERSION`]); a no-op once it is there, so
    /// the append path pays one integer compare. The core sends the stamp and touches no file: the
    /// WRITE thread puts it in the working file before any byte of that record (no sync there), and
    /// the SYNC thread writes it into the durable copy and syncs it before any frame past it, so a
    /// hard power cut cannot keep the frame without the header that reads it. It fires at most once
    /// per format step (19 to 24, the doors in the crate doc); `self.version` latches. A typed segment (39) needs none
    /// of the steps 19..=38, so on it every arm answering one of them is a no-op; a `Snapshot` holding a stand-in
    /// raises it to [`crate::format::STAND_IN_VERSION`].
    fn require_version(&mut self, needed: u32) {
        // a named test journal: the base a record answers (39) needs nothing there, and no named segment turns typed
        // (a stand-in's 40 included: its named payload names `stand_in`)
        #[cfg(any(test, feature = "test-support"))]
        if self.codec.named && needed >= TYPED_VERSION {
            return;
        }
        if needed > self.version {
            if let Some(w) = &self.writer {
                w.send(ToWriter::Stamp { at: pos(self.ordinal, self.cursor), version: needed });
                self.shared.stamps_sent.fetch_add(1, Ordering::Release);
            }
            // The durable copy carries it too, synced before any frame past it.
            if let Some(s) = &self.syncer {
                s.stamp(pos(self.ordinal, self.cursor), needed);
            }
            // ...and the stage's control page, before the frame: a drain stamps the file it makes from the stage.
            stage_write(&self.cold.ctrl, CTRL_VERSION, &needed.to_le_bytes());
            self.version = needed;
        }
    }

    /// [`Self::frame_into_stage`] of an eager frame: the measurement seam `writer_tests.rs` times.
    #[cfg(test)]
    fn write_framed(&mut self, payload: &[u8]) -> io::Result<()> {
        self.frame_into_stage(payload, false)
    }

    /// Frame `[len][crc][payload]` into the stage at the cursor, rolling to a fresh segment first if it
    /// won't fit (one sized for it when it is larger than a segment, [`Self::roll`]); bump the seq; publish the new end (one Release store). The write thread copies the
    /// published bytes into the file in one `pwrite` (`crate::handoff`'s `copy_span` says what a reader
    /// racing it may see, and why that is safe).
    ///
    /// A LAZY frame, one no order waits for, is published as `staged`, so the write thread hands it to the
    /// file with the next eager frame's `pwrite`, or once it has nothing eager to do, and a fence does not wait
    /// for it (`crate::handoff`'s module doc). The bytes, the sequence and the order in the segment are exactly
    /// an eager frame's.
    #[inline(always)]
    fn frame_into_stage(&mut self, payload: &[u8], lazy: bool) -> io::Result<()> {
        self.frame_checked(fnv1a32(payload), payload, lazy)
    }

    /// [`Self::frame_into_stage`] with the check already computed (a `Snapshot` the write thread encoded).
    #[inline(always)]
    fn frame_checked(&mut self, check: u32, payload: &[u8], lazy: bool) -> io::Result<()> {
        self.frame_unnumbered(check, payload, lazy)?;
        self.sequence += 1;
        Ok(())
    }

    /// [`Self::frame_checked`] of a frame that is no record and takes no sequence: a typed segment's dictionary frame
    /// (`append.rs`'s `frame_typed`, which made room for it and its record first, so it never rolls here).
    #[inline(always)]
    fn frame_unnumbered(&mut self, check: u32, payload: &[u8], lazy: bool) -> io::Result<()> {
        if self.cursor + 8 + payload.len() > self.stage.len() {
            self.roll(HEADER + 8 + payload.len())?;
        }
        let c = self.cursor;
        stage_write(&self.stage, c + 4, &check.to_le_bytes());
        stage_write(&self.stage, c + 8, payload);
        // The length LAST, in program order too (no instruction): a kill mid-frame leaves a zero length (the clean end) in
        // a held stage, never a length over a payload that is not there (`crate::hold`'s drain).
        std::sync::atomic::compiler_fence(Ordering::Release);
        stage_write(&self.stage, c, &(payload.len() as u32).to_le_bytes());
        self.cursor = c + 8 + payload.len();
        let end = if lazy { &self.shared.staged } else { &self.shared.appended };
        end.store(pos(self.ordinal, self.cursor), Ordering::Release);
        // Bound the un-synced debt. One integer compare per append; the REQUEST fires once per
        // `sync_chunk` and the sync itself happens on the sync thread.
        if self.cursor - self.queued_to >= self.sync_chunk {
            self.queue_sync();
        }
        // Once this segment is mostly full, start building its successor off-thread.
        if self.prep.is_none() && self.cursor * 100 >= self.stage.len() * PREP_WATERMARK_PERCENT {
            self.prepare_next();
        }
        Ok(())
    }

    /// Swap in the next segment: a new stage (the prepared one when `prepare_next` got it ready) with
    /// the new segment's header in its first bytes, and ONE message to the write thread, which ends
    /// the old file where the core's frames end, makes or renames the new one, and hands the old one
    /// to the sync thread for its seal. No file is touched here.
    ///
    /// The new segment holds at least `needed` bytes (its header and the frame that rolled): a frame
    /// larger than `segment_bytes` (a `Snapshot` of many engines and their late-retry memory) gets a
    /// segment of its own sized for it, file and stage (`handoff.rs`'s `open_rolled` sizes the file to
    /// the stage), instead of a panic in `stage_write` (decision 0302). The frame format is unchanged:
    /// every reader walks a segment to its file's end.
    fn roll(&mut self, needed: usize) -> io::Result<()> {
        // shortcut: a segment's FIRST frame that is too big leaves that segment header-only, which the prune keeps
        // (it cannot bound an empty one); grow the live segment in place instead if such files ever pile up.
        let len = usize::try_from(self.config.segment_bytes).unwrap_or(usize::MAX).max(needed);
        // Never JOIN a worker still at work: its `posix_fallocate` waits on the filesystem as long as a full btrfs
        // holds it. It stays in `prep` (its stage serves the next roll, `Drop` joins it, and it removes a `.prep`
        // nothing renames), and this roll maps a stage, as when the worker failed; the write thread makes the file.
        let prepared = match self.prep.take() {
            Some(h) if h.is_finished() => h.join().ok().flatten(),
            running => {
                self.prep = running;
                None
            }
        }
        .filter(|s| s.image.len() >= len);
        // A stage made here when the worker is late or failed: shmem calls, no filesystem I/O (`crate::stage`).
        let StageMemory { ctrl, image, fd } = match prepared {
            Some(s) => s,
            None => StageMemory::new(len)?,
        };
        let stage = Arc::new(image);
        // The fresh segment's header — magic | version | first_sequence — written into the file by the
        // write thread with the segment's first frames.
        stage_write(&stage, 0, &MAGIC.to_le_bytes());
        stage_write(&stage, 4, &self.version.to_le_bytes());
        stage_write(&stage, 8, &self.sequence.to_le_bytes());
        // Its control page here, never in the worker: a busy worker's stage serves a later roll.
        stage_write(&ctrl, 0, &ctrl_bytes(self.segment_index + 1, self.sequence, self.version));
        let previous_end = self.cursor;
        self.ordinal += 1;
        self.segment_index += 1;
        if let (Some(h), Some(fd)) = (&self.cold.hold, fd) {
            h.hold(self.ordinal, fd);
        }
        self.cold.ctrl = ctrl;
        if let Some(w) = &self.writer {
            w.send(ToWriter::Roll {
                ordinal: self.ordinal,
                index: self.segment_index,
                stage: Arc::clone(&stage),
                previous_end,
            });
        }
        // The new segment's durable copy starts now, before any frame of it is asked for.
        if let Some(s) = &self.syncer {
            s.live(self.segment_index, self.ordinal, Arc::clone(&stage), previous_end);
        }
        self.stage = stage;
        self.cursor = HEADER;
        self.queued_to = HEADER;
        // a table never outlives its file: the new segment defines its words again
        self.codec.dict = SegmentDictionary::default();
        Ok(())
    }

    /// Make everything appended so far durable, on the CALLER's thread's time: wait for the write
    /// thread (an error once its fence gives up on a write thread that keeps failing), then for one
    /// full sync on the sync thread.
    ///
    /// The explicit "make it durable NOW" barrier for tools and tests, and therefore **not safe to call
    /// from the vike-core fold**. **NO fold-path caller may be added** — a checkpoint wants
    /// [`Self::queue_sync`].
    pub fn flush(&mut self) -> io::Result<()> {
        self.settle_snapshot()?;
        self.end_deferred_submits()?;
        // a lazy tail is everything appended too: published as eager, so the fence waits for it
        self.shared
            .appended
            .fetch_max(self.shared.staged.load(Ordering::Acquire), Ordering::AcqRel);
        // in the files NOW: never ridden on a held stage
        self.write_fence()
            .wait_written()
            .map_err(|_| io::Error::other(crate::RefusalJournalIo::FenceSilent.to_string()))?;
        if let Some(s) = &self.syncer {
            s.flush_now()?;
        }
        // Everything up to the cursor is now on disk, so the appender owes the sync thread nothing
        // for it; without this the next chunk boundary would ask for an already-synced region.
        self.queued_to = self.cursor;
        Ok(())
    }

    /// How far this journal is durable, for a reader of its files on another thread
    /// ([`JournalDurableWatch`]). Take it once, off the fold.
    pub fn durable_watch(&self) -> JournalDurableWatch {
        JournalDurableWatch::new(Arc::clone(&self.shared), self.segment_index - self.ordinal)
    }

    /// Test seam: the shared cell, cloned so a test can OUTLIVE the journal and assert what the
    /// threads did — in particular the shutdown sync, which completes after the journal is gone.
    #[cfg(test)]
    pub(super) fn sync_shared(&self) -> Arc<JournalSyncShared> {
        Arc::clone(&self.shared)
    }
}

/// **Close a segment that holds anything past the resume cursor** (at `open`): `true` when the
/// records must go on in a new one.
///
/// What can lie there is what a crash left: a kill's check and part-written payload with NO length (the
/// length is written last, so the walk ends [`JournalWalkEnd::Clean`]), a power cut's frame whose length landed
/// and whose payload did not, or a dead run's whole frames past a lost page. Resuming over it is the
/// defect this fixes: a new record shorter than those bytes would leave them behind itself and every
/// reader would halt there for good. So the segment ends HERE: the one length no reader may follow is
/// zeroed (in the open-time mapping, sealed by the sync thread when the write thread leaves the segment),
/// which is the clean end every reader already knows, and the records go on in the next segment. A frame
/// that PASSED its check and does not parse is a record another build can read, so it keeps even its
/// length. A clean tail changes nothing, so an ordinary restart resumes in place.
fn close_dirty_tail(
    map: &mut MmapMut,
    cursor: usize,
    end: &JournalWalkEnd,
    dir: &Path,
    index: u64,
) -> bool {
    static ZEROS: [u8; 4096] = [0; 4096];
    let dirty = matches!(end, JournalWalkEnd::Corrupt(_))
        || map[cursor..].chunks(ZEROS.len()).any(|c| c != &ZEROS[..c.len()]);
    if !dirty {
        return false;
    }
    tracing::warn!(
        segment = %segment_path(dir, index).display(),
        offset = cursor,
        cause = match end {
            JournalWalkEnd::Clean => "no_length",
            JournalWalkEnd::Corrupt(cause) => cause.as_str(),
        },
        "journal open: bytes lie past the last readable frame (a crash mid-write): this segment is \
         closed where the frames end, those bytes stay in it, and the records go on in a new one"
    );
    if !matches!(end, JournalWalkEnd::Corrupt(JournalCorruptCause::ParseFailed))
        && cursor + 8 <= map.len()
    {
        map[cursor..cursor + 4].fill(0);
    }
    true
}

/// Write `bytes` into the stage at `off` (the core thread's only way into the stage), or into a stage's control page
/// (`crate::stage`).
///
/// An audited unsafe site of the asynchronous journal (decision 0279), pinned by the unsafe gate.
#[expect(unsafe_code)]
fn stage_write(stage: &MmapRaw, off: usize, bytes: &[u8]) {
    assert!(off + bytes.len() <= stage.len(), "a frame past the stage (roll first)");
    // SAFETY: in bounds (asserted above). The core thread is the stage's only writer and writes only
    // at and past its cursor, or into a stage no other thread has yet (a roll's new one); the write
    // and sync threads read only below a position the core published with a Release store AFTER
    // these writes, and never a byte past it. A control page has the core as its only writer and no
    // reader in this process (the holder maps nothing; a drain reads it in a later process).
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), stage.as_mut_ptr().add(off), bytes.len());
    }
}

/// The journals of this process inside their stop, waiting for the write thread to drain ([`journals_stopping`]).
static STOPPING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// **How many journals of this process are stopping with their write thread still draining into the working files**
/// (journal fix C's second PR). A stalled filesystem holds that drain for as long as it stalls, and a daemon whose own
/// teardown is capped would exit meanwhile: a held journal's tail then lives only in the stage holder, which a
/// whole-unit stop kills next. So the tradehub waits past its cap while this is above 0
/// (`crates/vike-tradehub/src/tradehub_cli/lifecycle.rs`'s `wait_for_stopping_journals`).
pub fn journals_stopping() -> usize {
    STOPPING.load(Ordering::Acquire)
}

impl Drop for Journal {
    fn drop(&mut self) {
        // A `Snapshot` the write thread holds is framed first (an exit `Snapshot` is the one a clean restart
        // restores from), while the write thread still runs to encode it.
        if let Err(e) = self.settle_snapshot() {
            tracing::error!(error = %e, "journal: the last Snapshot could not be framed at the stop");
        }
        if let Err(e) = self.end_deferred_submits() {
            tracing::error!(error = %e, "journal: a held strategy submit could not be framed at the stop");
        }
        // The write thread first: it drains everything appended into the files, hands the last
        // sealed segment to the sync thread and ends (dropping its sender). Then the sync thread:
        // it seals what it was handed, syncs the live segment once more and ends. The joins are the
        // guarantee that a graceful stop leaves the tail on disk.
        if let Some(w) = self.writer.take() {
            STOPPING.fetch_add(1, Ordering::AcqRel);
            w.stop_and_join();
            STOPPING.fetch_sub(1, Ordering::AcqRel);
        }
        // The held stages: released when the working files hold everything, else kept for the next boot's drain
        // (`crate::hold`'s "The stop").
        if let Some(h) = self.cold.hold.take() {
            let drained = self.shared.written.load(Ordering::Acquire) >= self.shared.staged_end();
            h.stop(drained);
        }
        if let Some(s) = self.syncer.take() {
            s.shutdown_and_join();
        }
        // Join any in-flight segment preparation. Without this a worker could still be sizing a
        // `.prep` file after the journal (and, in tests, its whole directory) is gone.
        if let Some(h) = self.prep.take() {
            let _ = h.join();
        }
    }
}

#[path = "writer_tests.rs"]
#[cfg(test)]
mod writer_tests;

#[path = "writer_typed_tests.rs"]
#[cfg(test)]
mod writer_typed_tests;
