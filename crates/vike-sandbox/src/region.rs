//! **The memory a strategy process shares with its hub** (a sandboxed backtest's bulk: decision 0281's amendment of
//! 2026-12-10 on shared memory). The hub creates ONE anonymous file ([`SharedRegion::create`]: `memfd_create`,
//! close-on-exec, sealed against shrinking at once) BEFORE it starts the process, and hands it as the process's STDOUT
//! ([`spawn_strategy_process_sharing`]); the protocol then runs both ways over a connected UNIX socket on its STDIN, and
//! its stderr stays the reason pipe. So the process starts with descriptors 0, 1 and 2 only, as the jail requires
//! ([`crate::StrategyProcessPolicy::apply`] refuses any other), and no descriptor is placed by NUMBER, which would take
//! `unsafe` (a `pre_exec`), forbidden in this crate.
//!
//! What each reaches: the file its own pages, no path and no other process; the socket the hub alone (the jailed
//! process cannot make another: seccomp refuses `socket` and `socketpair`, and a descriptor sent over it to a hub that
//! reads no ancillary data is dropped by the kernel).
//!
//! Both sides move bytes with `pwrite` and `pread` (`std::os::unix::fs::FileExt`): no mapping, so no `unsafe` either.
//! ⚠ **A write by the JAILED process is held to its `RLIMIT_FSIZE`**, and the kernel checks a write's END against it
//! however large the file already is (sizing the file in the hub does not lift it): [`write_limit`] is where its
//! writes must stop, and a writer with more takes another way (a write past it raises `SIGXFSZ`, which ends the
//! process). Reads are not held to it, nor is [`release`]. The hub's reads stay valid whatever the process does to
//! the file: the shrink seal keeps every page in place, and the hub never maps it.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use rustix::fs::{FallocateFlags, MemfdFlags, SealFlags};
use rustix::process::Resource;

/// The anonymous file a hub shares with ONE strategy process (the module doc).
#[derive(Debug)]
pub struct SharedRegion {
    file: File,
}

impl SharedRegion {
    /// A new region `len` bytes long, sparse (a page costs memory only once written), sealed against SHRINKING (its
    /// holder may still grow it; nobody can cut a page from under a reader), its descriptor close-on-exec.
    ///
    /// # Errors
    /// The kernel's refusal of `memfd_create`, the size or the seal (an old kernel, a syscall filter).
    pub fn create(len: u64) -> io::Result<Self> {
        let fd = rustix::fs::memfd_create(
            "vike-strategy-region",
            MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
        )?;
        let file = File::from(fd);
        file.set_len(len)?;
        rustix::fs::fcntl_add_seals(&file, SealFlags::SHRINK)?;
        Ok(Self { file })
    }

    /// The file, to read and write at offsets (`std::os::unix::fs::FileExt`).
    #[must_use]
    pub fn file(&self) -> &File {
        &self.file
    }
}

impl AsFd for SharedRegion {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

/// [`crate::spawn_strategy_process`] with `region` shared (the module doc): the process's stdin is one end of a
/// connected UNIX stream socket, the protocol both ways, its stdout a copy of `region` (a [`SharedRegion`], or the
/// sealed memfd of a live mount's shared ring, `vike_ring_shm::RingShmHost::file`), its stderr piped (the reason).
/// Its environment is EMPTY, a live mount's included: a backtest's is [`spawn_backtest_process_sharing`].
/// The socket's other end comes back beside the child; [`Child::stdin`] and [`Child::stdout`] are `None`.
///
/// ⚠ The process sees the end of the protocol only once the hub SHUTS its end for writing
/// (`UnixStream::shutdown`), not when it drops one clone of it.
///
/// # Errors
/// The socket pair's, the descriptor copy's or the spawn's own.
pub fn spawn_strategy_process_sharing(
    program: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    region: impl AsFd,
) -> io::Result<(Child, UnixStream)> {
    sharing(program, args, region, None)
}

/// [`spawn_strategy_process_sharing`] for a strategy process that runs ONE backtest and exits: its environment is
/// `GLIBC_TUNABLES` = [`crate::BACKTEST_GLIBC_TUNABLES`] and nothing else, as [`crate::spawn_backtest_process`]'s.
///
/// # Errors
/// The socket pair's, the descriptor copy's or the spawn's own.
pub fn spawn_backtest_process_sharing(
    program: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    region: impl AsFd,
) -> io::Result<(Child, UnixStream)> {
    sharing(program, args, region, Some(crate::BACKTEST_GLIBC_TUNABLES))
}

/// The two sharing starts' one body: `tunables`, when given, is the child's `GLIBC_TUNABLES` and its whole environment.
fn sharing(
    program: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    region: impl AsFd,
    tunables: Option<&str>,
) -> io::Result<(Child, UnixStream)> {
    let (hub, process) = UnixStream::pair()?;
    let stdout = region.as_fd().try_clone_to_owned()?;
    let mut command = Command::new(program);
    command.args(args).env_clear();
    if let Some(tunables) = tunables {
        command.env("GLIBC_TUNABLES", tunables);
    }
    let child = command
        .current_dir("/")
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(process)))
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::piped())
        .spawn()?;
    Ok((child, hub))
}

/// The pages of `file` over `[at, at + len)` handed back to the kernel (a hole punched, the size kept): what a reader
/// does once it holds what it read, so the region costs no memory for bytes nobody reads again.
///
/// # Errors
/// The kernel's refusal of the punch.
pub fn release(file: &File, at: u64, len: u64) -> io::Result<()> {
    rustix::fs::fallocate(file, FallocateFlags::PUNCH_HOLE | FallocateFlags::KEEP_SIZE, at, len)?;
    Ok(())
}

/// Where THIS process's writes into a file must end: its `RLIMIT_FSIZE` (the jail's, in a strategy process), `None`
/// when unlimited. A `pwrite` ending past it is cut short or raises `SIGXFSZ` (the module doc).
#[must_use]
pub fn write_limit() -> Option<u64> {
    rustix::process::getrlimit(Resource::Fsize).current
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::FileExt;

    use super::*;

    /// A region holds what is written into it, cannot be cut shorter by anyone holding it, and gives back the pages
    /// [`release`] names (they read as zeros), its size kept.
    #[test]
    fn a_region_keeps_its_length_and_frees_what_is_released() {
        let region = SharedRegion::create(1 << 20).expect("a region");
        let file = region.file().try_clone().expect("a second holder, as the child is");
        file.write_all_at(b"columns", 4096).expect("write");
        let mut read = [0; 7];
        region.file().read_exact_at(&mut read, 4096).expect("read");
        assert_eq!(&read, b"columns");
        assert!(file.set_len(4096).is_err(), "the shrink seal holds for every holder");
        file.set_len(2 << 20).expect("growing stays allowed");
        release(&file, 4096, 4096).expect("punch");
        region.file().read_exact_at(&mut read, 4096).expect("read");
        assert_eq!(read, [0; 7]);
        assert_eq!(region.file().metadata().expect("stat").len(), 2 << 20);
    }
}
