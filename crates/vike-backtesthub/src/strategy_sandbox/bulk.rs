//! **A sandboxed run's bulk through SHARED MEMORY** (decision 0281's amendment of 2026-12-10 on shared memory). When a
//! process crosses its children's bulk that way ([`shared`], chosen ONCE per process and logged), the hub creates one
//! region per child BEFORE it starts it ([`Bulk::create`], `vike_sandbox::region`'s module doc: an anonymous file the
//! child gets as its stdout, the protocol both ways on a socket on its stdin), and the bulk crosses the region instead
//! of the pipe, the pipe saying where:
//!
//! - **Down**: each part of a bar or tick answer (the columns body its frame would carry, through the same reused
//!   buffer) is written at the next free offset past [`RESULT_WINDOW`] ([`Bulk::put`]) and named on the pipe in its
//!   place by `super::wire::ReadAnswerFrame::InRegion`; the child reads it into its reused part buffer, decodes it and
//!   frees those pages ([`ChildBulk::take`]), while this side writes the next.
//! - **Up**: the child's LAST frames (a summarized run's held parts, the saved run, the answer), framed as on the
//!   pipe, are written one after another from the region's start ([`ChildBulk::put_at`]) and named by ONE
//!   `super::wire::ChildFrame::InRegion` after them; the parent reads them into ONE buffer and decodes each frame where
//!   it lies ([`Bulk::last`]). A frame with no room left goes on the pipe, the region's frames named first.
//!
//! ⚠ **Copies, not a mapping**: each side moves the bytes with `pwrite` and `pread`, so neither holds a view of memory
//! the other can change and no `unsafe` is needed (`vike_sandbox::region`'s module doc). The bytes are copied as often
//! as through the pipe, once in and once out; what the region saves is the pipe's wake-ups, and what it costs is fresh
//! pages for every part and the overlap the pipe gives (the parent decodes one frame while the child encodes the next).
//! ⚠ **MEASURED no faster, so the PIPE is the default** ([`SHARED_BY_DEFAULT`]): through copies the region lost to the
//! widened pipe in isolation (`crossing_cost_tests.rs`'s `measure_the_crossing_by_part`) and matched it within the box's
//! noise in a real child (the amendment's table). The gain of that work is the binary columns (`super::wire`'s
//! `trade_columns` and `log_events`), which cross the pipe too. A test forces the region (`use_shared_memory`, `test-support` only), so
//! both ways stay proven byte for byte.
//!
//! ⚠ **The child's writes are held to its `RLIMIT_FSIZE`** (the jail's, `vike_sandbox::region::write_limit`), which the
//! kernel checks at each write's END however large the file already is: the last frames past that, or past
//! [`RESULT_WINDOW`], cross the pipe as before, the same bytes. Nothing is refused for its size. The parent's writes are
//! not held to it (the hub sets no such limit).
//!
//! Off Linux, where no region can be made (an old kernel, a syscall filter), or while [`SHARED_BY_DEFAULT`] is off, every
//! byte crosses the pipe.

use std::fs::File;

/// The region's first bytes, where the child writes its last frames (sparse: a page costs memory only once written).
/// The bar and tick bodies go down past it. 256 MiB, four frame caps: no run's last frames come near it.
pub const RESULT_WINDOW: u64 = 256 << 20;

/// Whether a process crosses its sandboxed runs' bulk through shared memory by default: OFF, the module doc's
/// measurement (copies through a region are no faster than the widened pipe). Turn it on only with a measurement that
/// shows the region faster, a mapped one (zero copy, which needs `unsafe` and its exemption) the candidate.
pub const SHARED_BY_DEFAULT: bool = false;

/// Whether this process crosses its sandboxed runs' bulk through shared memory (the module doc), chosen ONCE
/// ([`SHARED_BY_DEFAULT`], then a probe region made and dropped) and logged; a test may force either way
/// ([`use_shared_memory`]).
pub(crate) fn shared() -> bool {
    #[cfg(feature = "test-support")]
    match FORCED.load(std::sync::atomic::Ordering::Relaxed) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    static SHARED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SHARED.get_or_init(|| match SHARED_BY_DEFAULT.then(imp::probe) {
        None => {
            tracing::info!(
                "strategy sandbox: a run's bars and its result cross the pipe (shared memory is off by default: \
                 measured no faster)"
            );
            false
        }
        Some(Ok(())) => {
            tracing::info!(
                "strategy sandbox: a run's bars and its result cross through shared memory (one region per child)"
            );
            true
        }
        Some(Err(why)) => {
            tracing::warn!(
                "strategy sandbox: a run's bars and its result cross the pipe, no shared memory: {why}"
            );
            false
        }
    })
}

#[cfg(feature = "test-support")]
static FORCED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Cross every sandboxed run's bulk through shared memory (`true`) or the pipe (`false`) from now on, whatever
/// [`shared`] chose: what a measurement interleaves. `test-support` only.
#[cfg(feature = "test-support")]
pub fn use_shared_memory(shared: bool) {
    FORCED.store(if shared { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
}

// The one platform's halves, named here only (`imp` is private).
pub use imp::Bulk;
pub(crate) use imp::ChildBulk;

#[cfg(target_os = "linux")]
mod imp {
    use std::fs::File;
    use std::io;
    use std::os::unix::fs::FileExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    use vike_sandbox::region::SharedRegion;

    use super::RESULT_WINDOW;

    pub(super) fn probe() -> Result<(), String> {
        SharedRegion::create(RESULT_WINDOW).map(drop).map_err(|e| e.to_string())?;
        std::os::unix::net::UnixStream::pair().map(drop).map_err(|e| e.to_string())
    }

    /// The parent's half of one child's region (the module doc).
    #[derive(Debug)]
    pub struct Bulk {
        region: SharedRegion,
        /// Where the next body down goes.
        next: AtomicU64,
    }

    impl Bulk {
        /// A region for ONE child: [`RESULT_WINDOW`] for its last frames, the bodies down past it.
        ///
        /// # Errors
        /// `vike_sandbox::region::SharedRegion::create`'s.
        pub fn create() -> io::Result<Self> {
            Ok(Self {
                region: SharedRegion::create(RESULT_WINDOW)?,
                next: AtomicU64::new(RESULT_WINDOW),
            })
        }

        /// The region, to start the child with (`vike_sandbox::region::spawn_backtest_process_sharing`).
        pub(crate) fn region(&self) -> &SharedRegion {
            &self.region
        }

        /// The region's file for a child half that runs in THIS process (a test's), as the child gets it on its stdout.
        ///
        /// # Errors
        /// The descriptor copy's.
        pub fn child_file(&self) -> io::Result<File> {
            self.region.file().try_clone()
        }

        /// `body` written at the next free offset past [`RESULT_WINDOW`]: where, and how long.
        pub(crate) fn put(&self, body: &[u8]) -> io::Result<(u64, u64)> {
            let len = body.len() as u64;
            let at = self.next.fetch_add(len, Ordering::Relaxed);
            self.region.file().write_all_at(body, at)?;
            Ok((at, len))
        }

        /// The child's last frames, the region's first `len` bytes, read into one buffer.
        pub(crate) fn last(&self, len: u64) -> io::Result<Vec<u8>> {
            if len > RESULT_WINDOW {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("the child named {len} bytes of last frames, past the region's window"),
                ));
            }
            let mut frames = vec![0; len as usize];
            self.region.file().read_exact_at(&mut frames, 0)?;
            Ok(frames)
        }
    }

    /// The child's half of its region (the module doc).
    #[derive(Debug)]
    pub(crate) struct ChildBulk {
        file: File,
        /// Where the child's writes must end: [`RESULT_WINDOW`], or its `RLIMIT_FSIZE` when lower.
        limit: u64,
    }

    impl ChildBulk {
        /// The child's half over `file`, the region its hub handed it.
        pub(crate) fn new(file: File) -> Option<Self> {
            let limit =
                vike_sandbox::region::write_limit().map_or(RESULT_WINDOW, |l| l.min(RESULT_WINDOW));
            Some(Self { file, limit })
        }

        /// The body at `[at, at + len)` read into `into` (what it held is gone, its allocation reused), then those pages
        /// handed back.
        pub(crate) fn take(&self, at: u64, len: u64, into: &mut Vec<u8>) -> io::Result<()> {
            let len_bytes = usize::try_from(len).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "a body past this machine's memory")
            })?;
            into.clear();
            into.resize(len_bytes, 0);
            self.file.read_exact_at(into, at)?;
            // Best effort: pages not handed back cost memory until the child exits, nothing else.
            let _ = vike_sandbox::region::release(&self.file, at, len);
            Ok(())
        }

        /// The child's half over `file` with its writes ending at `limit`, as a jail's `RLIMIT_FSIZE` would end them.
        #[cfg(test)]
        pub(crate) fn limited(file: File, limit: u64) -> Self {
            Self { file, limit }
        }

        /// `frame` written at `at` when it ends under the child's limit: whether it was.
        pub(crate) fn put_at(&self, at: u64, frame: &[u8]) -> io::Result<bool> {
            if at.saturating_add(frame.len() as u64) > self.limit {
                return Ok(false);
            }
            self.file.write_all_at(frame, at)?;
            Ok(true)
        }
    }
}

/// Off Linux no region is ever made ([`shared`] is false), so neither half exists.
#[cfg(not(target_os = "linux"))]
mod imp {
    use std::convert::Infallible;
    use std::fs::File;
    use std::io;

    pub(super) fn probe() -> Result<(), String> {
        // not-a-refusal: a line of the log at start, which no run answers
        Err("shared memory is Linux's here, and this is not Linux".to_string())
    }

    #[derive(Debug)]
    pub struct Bulk(Infallible);

    impl Bulk {
        /// # Errors
        /// Always: no region off Linux.
        pub fn create() -> io::Result<Self> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "no shared region off Linux"))
        }

        /// # Errors
        /// Never reached.
        pub fn child_file(&self) -> io::Result<File> {
            match self.0 {}
        }

        pub(crate) fn put(&self, _: &[u8]) -> io::Result<(u64, u64)> {
            match self.0 {}
        }

        pub(crate) fn last(&self, _: u64) -> io::Result<Vec<u8>> {
            match self.0 {}
        }
    }

    #[derive(Debug)]
    pub(crate) struct ChildBulk(Infallible);

    impl ChildBulk {
        pub(crate) fn new(_: File) -> Option<Self> {
            None
        }

        pub(crate) fn take(&self, _: u64, _: u64, _: &mut Vec<u8>) -> io::Result<()> {
            match self.0 {}
        }

        pub(crate) fn put_at(&self, _: u64, _: &[u8]) -> io::Result<bool> {
            match self.0 {}
        }
    }
}

/// A child half's region (`serve_child`'s `region`), when it was handed one this system can use.
pub(crate) fn child_half(region: Option<File>) -> Option<ChildBulk> {
    region.and_then(ChildBulk::new)
}
