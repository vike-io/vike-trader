//! Duplicate-instance interlock for a write-ahead journal directory.
//!
//! CONTRACT: at most ONE writer may hold a journal directory at a time — one
//! [`crate::Journal`], in one process. This is a desktop product; a double-launch
//! (second shortcut click, an operator restarting before the old process died, a stray
//! `cargo run`) is not hypothetical, and two writers on one WAL is silent corruption in four
//! distinct ways: interleaved frames break the replay determinism fence (`state_hash` replay
//! fails), the two `OrderClientIdGenerator`s resume the SAME `order_client_id_session` and mint duplicate
//! order-client-ids, two mounted makers quote against each other on ONE venue account, and both
//! reconcile drivers fold the same divergence twice.
//!
//! MECHANISM: an EXCLUSIVE advisory lock (`std::fs::File::try_lock`, which is `flock(LOCK_EX |
//! LOCK_NB)` on Unix and `LockFileEx(LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY)` on
//! Windows) taken on a sentinel file `<journal_dir>/`[`LOCK_FILE`]. On the two platforms this
//! ships on — Unix `flock` and Windows `LockFileEx` — the lock is keyed on the open file
//! description / file handle, NOT on the process, so a second `Journal` in the SAME process
//! is refused exactly like a second process — which is what makes the interlock unit-testable at
//! all. (That is a property of those two primitives, not a universal one: a port to a target
//! whose `try_lock` is backed by POSIX `fcntl` record locks would key on the PROCESS instead, and
//! the same-process test would then pass the second acquire — such a port must re-verify this
//! paragraph, not inherit it.) Deliberately std-only: no new dependency, no `unsafe`, no `config` fork
//! (the crate carries a single audited `unsafe` carve-out for `MmapMut::map_mut` and this must not
//! widen it).
//!
//! FAILURE MODE: fail FAST and LOUD. A refused acquire returns an [`io::ErrorKind::AddrInUse`]
//! error whose message NAMES the directory and the lock file and says what to do about it — never
//! a silent second writer, never a bare panic.
//!
//! RELEASE: the guard is held for the writer's lifetime and UNLOCKS when it drops ([`File::unlock`]),
//! then its handle closes. The explicit unlock is load-bearing: the lock lives on the open file
//! description, and a child process another thread spawns while the lock is held shares that
//! description until its `exec` (the handle is close-on-exec). Closing our handle alone would leave
//! the directory locked through that window, so a restart in the same process (a boot restore, then
//! the core) was refused at random: the vike-core integration binary's `exit status: 1` of
//! 2026-11-30. A hard crash needs no unlock: the OS closes the handle, so a leftover `LOCK` file is
//! NEVER stale — the file persisting on disk carries no state, only the live lock does. No
//! cleanup/unlink is attempted (unlinking a lock file is a race, not a tidy-up).
//!
//! SCOPE: only the WRITE path locks. The dir-scanning readers
//! ([`crate::Journal::read_all`], `latest_segment_version`, `read_since`,
//! `prune_before_latest_snap`) take no lock, so offline inspection/replay tooling keeps working
//! against a directory a live core owns, exactly as it does today. The sentinel is invisible to
//! all of them: every one keys off the `journal-<idx>.vjl` name.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

/// The sentinel file name inside a journal directory. Deliberately NOT `*.vjl`: every reader on
/// [`crate::Journal`] selects segments by the `journal-` prefix + `.vjl` suffix, so this file is
/// inert to `read_all` / `latest_segment_version` / `prune_before_latest_snap`.
pub const LOCK_FILE: &str = "LOCK";

/// An acquired exclusive lock on one journal directory. Hold it for as long as the journal is
/// open; dropping it releases the lock (see the module doc).
///
/// `Debug` is derived (and NOT hand-written): `File`'s own `Debug` prints only the handle/fd and
/// path, nothing sensitive, and the derive is what lets a caller `expect_err` on a refused
/// acquire — which the contention test does.
#[derive(Debug)]
pub struct JournalLock {
    /// The locked sentinel handle: its LIFETIME is the lock, ended by [`JournalLock`]'s `Drop`.
    file: File,
}

impl Drop for JournalLock {
    /// Unlock, then close: a child spawned while the lock was held still shares the handle until its
    /// `exec` (the module doc's RELEASE). An unlock that fails changes nothing the close would not.
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

impl JournalLock {
    /// Take the exclusive lock on `dir`, creating `<dir>/`[`LOCK_FILE`] if absent. `dir` must
    /// already exist (the journal's `create_dir_all` runs first).
    ///
    /// Errors:
    /// - [`io::ErrorKind::AddrInUse`] — another live writer holds it. This is the double-launch
    ///   case and the message is written for the operator who sees it.
    /// - anything else — the sentinel could not be created/opened, or the platform refused the
    ///   lock; surfaced verbatim rather than degraded into "no lock".
    pub fn acquire(dir: &Path) -> io::Result<Self> {
        let path = dir.join(LOCK_FILE);
        // truncate(false): the sentinel's bytes are meaningless, but never rewrite a file another
        // process currently holds. read+write (not append) — Windows refuses to lock an
        // append-opened handle.
        let file =
            OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&path)?;
        // Bind the attempt BEFORE the match so the `&file` autoref is unambiguously dead by the
        // time the success arm MOVES `file` into the guard.
        let attempt = file.try_lock();
        match attempt {
            Ok(()) => Ok(JournalLock { file }),
            Err(TryLockError::WouldBlock) => Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!(
                    "another vike instance is already writing the journal directory {} \
                     (lock file {}). Exactly one process may write a journal: two writers \
                     interleave WAL frames (replay's determinism fence then fails), re-mint the \
                     same order client ids, and double-fold reconciliation. Close the other \
                     instance, or point this one at a different journal directory.",
                    dir.display(),
                    path.display()
                ),
            )),
            Err(other) => Err(io::Error::other(
                crate::RefusalJournalIo::LockUnavailable {
                    path: path.display().to_string(),
                    why: format!("{other:?}"),
                }
                .to_string(),
            )),
        }
    }
}

#[path = "lock_tests.rs"]
#[cfg(test)]
mod lock_tests;
