//! **The memory a segment is framed into before the write thread puts it in its file, and its CONTROL page**
//! (journal fix C, its first PR: the stage is held, the order's fence is unchanged).
//!
//! A stage is laid out offset for offset like its segment (`crates/vike-journal/src/writer.rs`'s `frame_checked`), and
//! the write and sync threads copy from it exactly as before. On Linux it is a MEMFD, sealed so nobody holding it can
//! shrink or grow it under the core, which another process can keep open: the stage holder
//! (`crates/vike-journal/src/hold.rs`'s `run_stage_holder`) keeps it past a crash of this process, and the next boot
//! copies its whole frames into the working segment before anything reads (`hold.rs`'s `drain_held_stages`). Every
//! Linux journal stages in a memfd, held or not, so one path builds stages and the latency gate measures production
//! memory; a held stage and an unheld one cost the fold the same stores. Off Linux, and on a Linux whose
//! `memfd_create` refuses (one WARN per stage), it is anonymous memory with no descriptor, as every stage was before.
//!
//! A memfd holds one CONTROL page ([`CTRL`] bytes), then the image. The control page says what the image is, for the
//! drain, which reads both through the descriptor: magic [`CTRL_MAGIC`], layout [`CTRL_LAYOUT`], the segment's index,
//! its first sequence and the header version its file carries or is about to (a raise is written here before the
//! frame that needs it, `writer.rs`'s `require_version`). ⚠ Only the core writes it, through `writer.rs`'s
//! `stage_write` (the audited unsafe site, so this file has none), at `open`, at a roll and at a raise, and no thread
//! of this process reads it. A stage without a descriptor still has one, anonymous, so the writes need no branch.

use std::fs::File;
use std::io;

use memmap2::{MmapMut, MmapRaw};

/// The control page's size, ahead of the image in a memfd. A whole 4 KiB page, so the image starts page-aligned on
/// x86-64; on a larger page `memmap2` maps from the page below and the two mappings share it, at different bytes.
pub(crate) const CTRL: usize = 4096;
/// The control page's first four bytes: a page another build of this file wrote, or no stage at all, reads otherwise.
pub(crate) const CTRL_MAGIC: [u8; 4] = *b"VJS1";
/// The control page's layout (`u32` LE at 4): the drain refuses a stage of another one.
pub(crate) const CTRL_LAYOUT: u32 = 1;
/// Where the segment's file index sits (`u64` LE).
pub(crate) const CTRL_INDEX: usize = 8;
/// Where the segment's first sequence sits (`u64` LE): its header's.
pub(crate) const CTRL_FIRST_SEQUENCE: usize = 16;
/// Where the header version sits (`u32` LE).
pub(crate) const CTRL_VERSION: usize = 24;
/// The bytes of the control page that carry anything.
pub(crate) const CTRL_USED: usize = 28;

/// One stage: its control page, its image (what the core frames into and the threads copy from) and, on Linux, the
/// memfd both live in, which a holder keeps open.
pub(crate) struct StageMemory {
    pub(crate) ctrl: MmapRaw,
    pub(crate) image: MmapRaw,
    /// The memfd. `None`: anonymous memory, nothing another process can hold.
    pub(crate) fd: Option<File>,
}

impl StageMemory {
    /// A stage of `len` image bytes: a sealed memfd on Linux, anonymous memory elsewhere or when the memfd is refused.
    /// Every byte reads zero.
    pub(crate) fn new(len: usize) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        match memfd(len) {
            Ok(stage) => return Ok(stage),
            Err(e) => tracing::warn!(
                error = %e,
                len,
                "journal stage: no memfd (anonymous memory instead): this stage cannot be held, and a crash of this \
                 process loses what the write thread has not put in the file, as before journal fix C"
            ),
        }
        Ok(Self {
            ctrl: MmapRaw::from(MmapMut::map_anon(CTRL)?),
            image: MmapRaw::from(MmapMut::map_anon(len)?),
            fd: None,
        })
    }
}

/// The sealed memfd stage (the module doc). `MFD_NOEXEC_SEAL` is a kernel 6.3 flag, so an older kernel's `EINVAL` is
/// retried without it.
#[cfg(target_os = "linux")]
fn memfd(len: usize) -> io::Result<StageMemory> {
    use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create};
    const NAME: &str = "vike-journal-stage";
    let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
    let fd = match memfd_create(NAME, flags | MemfdFlags::NOEXEC_SEAL) {
        Err(rustix::io::Errno::INVAL) => memfd_create(NAME, flags),
        made => made,
    }?;
    ftruncate(&fd, (CTRL + len) as u64)?;
    fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL)?;
    let file = File::from(fd);
    let ctrl = memmap2::MmapOptions::new().len(CTRL).map_raw(&file)?;
    let image = memmap2::MmapOptions::new().offset(CTRL as u64).len(len).map_raw(&file)?;
    Ok(StageMemory { ctrl, image, fd: Some(file) })
}

/// The control page's bytes for a stage of segment `index`, first sequence `first_sequence`, header `version`.
pub(crate) fn ctrl_bytes(index: u64, first_sequence: u64, version: u32) -> [u8; CTRL_USED] {
    let mut b = [0u8; CTRL_USED];
    b[0..4].copy_from_slice(&CTRL_MAGIC);
    b[4..8].copy_from_slice(&CTRL_LAYOUT.to_le_bytes());
    b[CTRL_INDEX..CTRL_INDEX + 8].copy_from_slice(&index.to_le_bytes());
    b[CTRL_FIRST_SEQUENCE..CTRL_FIRST_SEQUENCE + 8].copy_from_slice(&first_sequence.to_le_bytes());
    b[CTRL_VERSION..CTRL_VERSION + 4].copy_from_slice(&version.to_le_bytes());
    b
}

/// A control page read back (the drain, Linux only): `None` for another magic or layout.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StageCtrl {
    pub(crate) index: u64,
    pub(crate) first_sequence: u64,
    pub(crate) version: u32,
}

#[cfg(target_os = "linux")]
impl StageCtrl {
    pub(crate) fn parse(b: &[u8]) -> Option<Self> {
        if b.len() < CTRL_USED
            || b[0..4] != CTRL_MAGIC
            || u32::from_le_bytes(b[4..8].try_into().ok()?) != CTRL_LAYOUT
        {
            return None;
        }
        Some(Self {
            index: u64::from_le_bytes(b[CTRL_INDEX..CTRL_INDEX + 8].try_into().ok()?),
            first_sequence: u64::from_le_bytes(
                b[CTRL_FIRST_SEQUENCE..CTRL_FIRST_SEQUENCE + 8].try_into().ok()?,
            ),
            version: u32::from_le_bytes(b[CTRL_VERSION..CTRL_VERSION + 4].try_into().ok()?),
        })
    }
}
