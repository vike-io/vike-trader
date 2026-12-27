//! **The region and its two ends**: [`RingShmHost`] makes it (the sealed memfd, the header, the mapping) before the child
//! exists; [`RingShmChild`] maps what the host handed it and checks it is this build's. [`RingShm::cells`] is THE one
//! `unsafe` site of the crate (the crate doc): the whole mapping as atomic cells, the only view of shared memory there is.

use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use memmap2::{MmapOptions, MmapRaw};

use crate::layout::{
    FROM_CHILD_HEAD, FROM_CHILD_SLOTS, FROM_CHILD_TAIL, FROM_CHILD_WAIT, HEADER_LAYOUT,
    HEADER_MAGIC, HEADER_REGION_BYTES, HEADER_SLOT_BYTES, HEADER_SLOT_COUNT, LAYOUT, MAGIC,
    REGION_BYTES, REGION_CELLS, Ring, SLOT_BYTES, SLOT_CELLS, SLOT_COUNT, TO_CHILD_HEAD,
    TO_CHILD_SLOTS, TO_CHILD_TAIL, TO_CHILD_WAIT,
};
use crate::ring::{RingShmReader, RingShmWake, RingShmWriter, may_spin};

/// One mapped region: a `MAP_SHARED` mapping of exactly `REGION_BYTES` of a memfd that can neither shrink nor grow.
pub(crate) struct RingShm {
    map: MmapRaw,
}

/// One ring's cells, borrowed from [`RingShm::cells`].
pub(crate) struct RingCells<'a> {
    /// The producer's published position.
    pub(crate) head: &'a AtomicU32,
    /// The consumer's published position.
    pub(crate) tail: &'a AtomicU32,
    /// The consumer's futex word: 1 while it sleeps or is about to.
    pub(crate) wait: &'a AtomicU32,
    /// The slots, by position modulo `SLOT_COUNT`.
    pub(crate) slots: &'a [[AtomicU32; SLOT_CELLS]],
}

impl RingShm {
    /// Map `fd` (`REGION_BYTES` of a memfd its holder checked or sized) shared, read and write.
    fn map(fd: BorrowedFd<'_>) -> io::Result<RingShm> {
        let map = MmapOptions::new().len(REGION_BYTES).map_raw(&fd)?;
        if map.len() != REGION_BYTES {
            // not-a-refusal: memmap2 maps exactly the length asked; this guards the unsafe view's length, no person's act
            return Err(io::Error::other(format!("a mapping of {} bytes", map.len())));
        }
        Ok(RingShm { map })
    }

    /// The whole mapping as 32-bit atomic cells: the ONE view of shared memory this crate makes.
    #[expect(
        unsafe_code,
        reason = "shared memory has no safe atomic view; the owner's one site, 2026-12-16"
    )]
    pub(crate) fn cells(&self) -> &[AtomicU32; REGION_CELLS] {
        // SAFETY:
        // - Pointer: `self.map.as_ptr()` starts a live `MAP_SHARED` mapping of `self.map.len()` bytes, which `map` checked
        //   is exactly `REGION_BYTES` = `REGION_CELLS * 4`. It is page-aligned (mmap returns page-aligned addresses), so
        //   aligned for `AtomicU32`.
        // - Lifetime: the reference borrows `self`, and the mapping is unmapped only when `self.map` (`MmapRaw`) drops,
        //   which that borrow forbids. The file cannot shrink or grow (`F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL`, set
        //   by the host before any other process held it; the child refuses a file of another size), so no page under the
        //   view can disappear and no access can fault.
        // - Validity: every bit pattern is a valid `AtomicU32`, which has the size, alignment and bit validity of `u32`.
        // - Aliasing: `AtomicU32` is built on `UnsafeCell`, so mutation through a shared reference is allowed, by this
        //   process's threads and by the peer process alike. This crate never creates a `&mut` or a non-atomic reference
        //   into the mapping, and no API returns one, so every access in this process is atomic, whatever the peer
        //   writes.
        // - Mixed sizes: every access in this process through the mapping is 4 bytes wide.
        unsafe { &*self.map.as_ptr().cast::<[AtomicU32; REGION_CELLS]>() }
    }

    /// The cells of `ring`.
    pub(crate) fn ring(&self, ring: Ring) -> RingCells<'_> {
        let cells = self.cells();
        let (head, tail, wait, slots) = match ring {
            Ring::ToChild => (TO_CHILD_HEAD, TO_CHILD_TAIL, TO_CHILD_WAIT, TO_CHILD_SLOTS),
            Ring::FromChild => {
                (FROM_CHILD_HEAD, FROM_CHILD_TAIL, FROM_CHILD_WAIT, FROM_CHILD_SLOTS)
            }
        };
        let (slots, _) = cells[slots..slots + SLOT_COUNT * SLOT_CELLS].as_chunks::<SLOT_CELLS>();
        RingCells { head: &cells[head], tail: &cells[tail], wait: &cells[wait], slots }
    }
}

/// The header cells and their values, as the host writes them and the child requires them.
const HEADER: [(usize, &str, u32); 5] = [
    (HEADER_MAGIC, "magic", MAGIC),
    (HEADER_LAYOUT, "layout", LAYOUT),
    (HEADER_SLOT_BYTES, "slot bytes", SLOT_BYTES as u32),
    (HEADER_SLOT_COUNT, "slot count", SLOT_COUNT as u32),
    (HEADER_REGION_BYTES, "region bytes", REGION_BYTES as u32),
];

/// The hub's end: the region it makes for ONE child before it starts it ([`Self::file`] is what the spawn hands as fd 1),
/// then splits into the to-child writer, the from-child reader and the waker ([`Self::split`]).
pub struct RingShmHost {
    region: Arc<RingShm>,
    file: File,
    /// Where both rings start: 0, or near `u32::MAX` in a test that crosses the wrap.
    start: u32,
}

impl RingShmHost {
    /// A fresh region: `memfd_create` (close-on-exec, sealable, not executable; an older kernel's `EINVAL` for that last
    /// flag is retried without it), sized, sealed against shrinking, growing and new seals, mapped, its header written.
    ///
    /// # Errors
    /// The kernel's refusal of the memfd, its size, its seals or the mapping (an old kernel, a syscall filter).
    pub fn create() -> io::Result<RingShmHost> {
        RingShmHost::create_at(0)
    }

    /// [`Self::create`] with both rings starting at position `start`, which the child reads at attach.
    pub(crate) fn create_at(start: u32) -> io::Result<RingShmHost> {
        use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create};
        const NAME: &str = "vike-ring-shm";
        let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
        let fd = match memfd_create(NAME, flags | MemfdFlags::NOEXEC_SEAL) {
            Err(rustix::io::Errno::INVAL) => memfd_create(NAME, flags),
            made => made,
        }?;
        ftruncate(&fd, REGION_BYTES as u64)?;
        fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL)?;
        let file = File::from(fd);
        let region = RingShm::map(file.as_fd())?;
        let cells = region.cells();
        for (cell, _, value) in HEADER {
            cells[cell].store(value, Ordering::Relaxed);
        }
        for cell in [TO_CHILD_HEAD, TO_CHILD_TAIL, FROM_CHILD_HEAD, FROM_CHILD_TAIL] {
            cells[cell].store(start, Ordering::Relaxed);
        }
        Ok(RingShmHost { region: Arc::new(region), file, start })
    }

    /// The memfd, which the spawn hands the child as its fd 1. Close-on-exec: no other child inherits it.
    #[must_use]
    pub fn file(&self) -> &File {
        &self.file
    }

    /// The host's three handles: the writer of the to-child ring, the reader of the from-child ring, and the waker of
    /// that reader ([`RingShmWake`], which other threads hold). The memfd is closed: the child holds its own.
    #[must_use]
    pub fn split(self) -> (RingShmWriter, RingShmReader, RingShmWake) {
        let poked = Arc::new(AtomicBool::new(false));
        let writer = RingShmWriter::new(Arc::clone(&self.region), Ring::ToChild, self.start);
        let reader = RingShmReader::new(
            Arc::clone(&self.region),
            Ring::FromChild,
            self.start,
            Some(Arc::clone(&poked)),
        );
        (writer, reader, RingShmWake::new(self.region, poked))
    }
}

/// The child's end: the region its hub handed it as fd 1, mapped and checked BEFORE the child's jail
/// ([`Self::attach`]), then split into the to-child reader and the from-child writer ([`Self::split`]).
pub struct RingShmChild {
    region: Arc<RingShm>,
    /// The positions the host started the rings at, read once at attach (before any user code runs).
    to_child: u32,
    from_child: u32,
}

impl RingShmChild {
    /// Map `fd` and check it is this build's region: a regular file of exactly the region's size, its header this
    /// build's map. Opens nothing, starts no thread and takes no descriptor (the mapping outlives `fd`), so a jail
    /// applied after it sees the process it would have seen.
    ///
    /// # Errors
    /// `fd` is not such a file, its header is another layout's ([`io::ErrorKind::InvalidData`], in words), or the
    /// kernel refused the `fstat` or the mapping.
    pub fn attach(fd: impl AsFd) -> io::Result<RingShmChild> {
        use rustix::fs::FileType;
        let fd = fd.as_fd();
        let stat = rustix::fs::fstat(fd)?;
        let kind = FileType::from_raw_mode(stat.st_mode);
        if kind != FileType::RegularFile
            || u64::try_from(stat.st_size).ok() != Some(REGION_BYTES as u64)
        {
            return Err(refused(format!(
                "a {kind:?} of {} bytes where a region of {REGION_BYTES} goes",
                stat.st_size
            )));
        }
        let region = RingShm::map(fd)?;
        let cells = region.cells();
        for (cell, what, want) in HEADER {
            let seen = cells[cell].load(Ordering::Relaxed);
            if seen != want {
                return Err(refused(format!("the header's {what} is {seen:#x}, not {want:#x}")));
            }
        }
        let to_child = cells[TO_CHILD_HEAD].load(Ordering::Acquire);
        let from_child = cells[FROM_CHILD_TAIL].load(Ordering::Acquire);
        // Read once here, before a jail that may hide what `available_parallelism` reads.
        may_spin();
        Ok(RingShmChild { region: Arc::new(region), to_child, from_child })
    }

    /// The child's two handles: the reader of the to-child ring and the writer of the from-child ring.
    #[must_use]
    pub fn split(self) -> (RingShmReader, RingShmWriter) {
        let reader =
            RingShmReader::new(Arc::clone(&self.region), Ring::ToChild, self.to_child, None);
        (reader, RingShmWriter::new(self.region, Ring::FromChild, self.from_child))
    }

    /// TESTS ONLY: the region as a HOSTILE child sees it, every cell writable at any value (the `test-support` feature).
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn raw_cells(&self) -> &[AtomicU32] {
        self.region.cells()
    }
}

/// An attach refused in words.
fn refused(why: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("the shared ring is refused: {why}"))
}

#[cfg(test)]
#[path = "region_tests.rs"]
mod region_tests;
