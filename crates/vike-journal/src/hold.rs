//! **The stage HOLDER: a second process that keeps a journal's stages open across a crash of the process that framed
//! them, the `vjl-hold` thread that talks to it and JUDGES whether an order may ride a held stage, and the boot's DRAIN
//! of what it holds** (journal fix C: the holder and the drain its first PR, the ride its second).
//!
//! What a held stage adds is that a crash of this process (a kill, an OOM kill, a panic) no longer loses what the write
//! thread had not put in the file yet: a stalled filesystem's backlog and the lazy tail of non-order records. Each
//! stage is a memfd (`crate::stage`), so the holder's descriptor keeps its memory alive after this process is gone, and
//! the next boot copies its whole frames into the working file before anything reads. So a record framed into a held
//! stage is crash-safe, and an order's fence need not wait for the page cache while the ride is open (below;
//! `crate::handoff`'s module doc, "A held stage is ridden"; decision 0279's amendment of 2026-12-16).
//!
//! # The holder ([`run_stage_holder`], the `vike-backend journal-stage-holder <dir>` verb nobody types)
//!
//! ONE per journal folder: it takes `flock(<dir>/stage.lock)` (a loser exits 0), unlinks a dead `<dir>/stage.sock` (a
//! connect it REFUSES; a live peer makes it exit 0), binds it and serves ONE client at a time, of its own uid
//! (`SO_PEERCRED`). It maps nothing and holds descriptors, over fixed 16-byte frames (`op u32`, pad, `arg u64`):
//! `HOLD` with one memfd (`SCM_RIGHTS`) -> `HELD(id)`; `RELEASE(id)` -> `RELEASED(id)`; `LIST` -> `COUNT(n)`, then
//! `n` x `ITEM(id)` each with its memfd. A client that goes away while stages are held died: they are kept for the next
//! client (the boot's drain). It exits when it holds nothing and has no client, and, while it holds stages and has no
//! client, once its socket's path no longer names its socket (the folder was moved or deleted by hand: said at ERROR,
//! with the segments dropped). No time limit: a tradehub parked on 78 keeps its stages until someone restarts it. It
//! logs only on errors.
//!
//! # The `vjl-hold` thread (one per held journal, never on the fold)
//!
//! The core hands it each stage's memfd: `open`'s, and one per roll (one unbounded send). It connects, spawning a
//! holder when none answers (for up to `SPAWN_WAIT`); on every connect it first RELEASES whatever the holder lists
//! (the boot's drain emptied it, so anything there is this journal's own from before a lost link), then HOLDs every
//! stage the write thread has not left. Every `HOLD_TICK` it releases each stage below the write thread's segment
//! (whole in its working file's page cache) and drops its descriptor, even while the holder is down, and peeks the
//! link: a holder that died (EOF, or a call past `LINK_TIMEOUT`) drops `held_limit` to 0 first, then is spawned again
//! and every stage held again. A guard zeroes `held_limit` and `ride_open` if the thread ever ends.
//!
//! # The ride and its judge (journal fix C's second PR)
//!
//! Each tick `vjl-hold` also decides `ride_open`, which an order's fence reads beside `held_limit`
//! (`crate::handoff`'s `WriteFence::rides`): the holder is up, AND the write thread is caught up or moved within
//! `crate::handoff`'s `RIDE_BOUND` (30 s), AND it is less than one segment (`segment_bytes`) behind. The fence itself
//! also refuses to ride while a hand-off failure is open or the write thread is gone, so a failing disk halts within
//! the fence's bound as before: a stall is ridden, a failure is not. The tick lets the ride lag a closing condition by
//! one tick, or by `LINK_TIMEOUT` while a call to the holder hangs, and that only ever rides a stage still held. Only
//! transitions are said: a WARN once the write thread has been behind `RIDE_SAID_AFTER` while held ("orders go on
//! from the held stage"), a WARN when it has caught up (how long, the most it was behind), and an ERROR when a bound
//! closes the ride ("orders wait for the disk again"). Each ride that ends is counted in `crate::measure` (`rides`,
//! the longest). A write thread is BEHIND from the tick that saw an end it has not written by the next tick: a
//! healthy one writes within microseconds, so a 100 ms tick never mistakes one for a stall.
//!
//! # The stop (`crate::Journal`'s `Drop`, once the write thread is joined)
//!
//! Everything in the working files (a clean stop): every stage is released, and the holder exits. A stop the write
//! thread gave up on: the link closes WITHOUT a release, and the holder keeps the stages for the next boot.
//!
//! # The drain ([`drain_held_stages`], at boot, under the directory lock, before anything reads)
//!
//! It connects (no socket, or a refused connect: nothing is held), LISTs, reads each stage through its descriptor (the
//! control page, then the image: nothing mapped), and repairs the segments in index order with `crate::durable`'s
//! `repair_one`: the durable repair's walk, the stage its source, plus the stage's checks. A stage is RELEASED only
//! once its working file is synced, so a drain killed midway leaves the rest held and the next boot repeats it (it is
//! idempotent). A stage that fails its checks keeps its raw bytes under `<dir>/torn/`, is released, and the boot goes
//! on (reconcile is the net, as for a torn journal); a stage whose working file is gone while a LATER segment exists
//! was moved to the archive by the prune, and is released untouched. A read or write error is an `Err`: the boot
//! refuses, and the stages stay held.
//!
//! Linux only (memfd, `SCM_RIGHTS`, `SO_PEERCRED`): elsewhere a journal holds nothing, the drain finds nothing and the
//! verb refuses by name.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use crate::sync::JournalSyncShared;

/// The multicall verb a tradehub starts its holder with (`StageHolder::multicall`).
pub const STAGE_HOLDER_VERB: &str = "journal-stage-holder";

/// **How a journal starts its stage holder**: a program and its arguments, to which the journal appends the folder.
/// The tradehub passes [`StageHolder::multicall`]; a test re-runs its own binary as the holder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageHolder {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl StageHolder {
    /// This executable's [`STAGE_HOLDER_VERB`] (`vike-backend`'s multicall). A deploy stops the whole unit before it
    /// swaps binaries, so the path stays valid for a respawn.
    pub fn multicall() -> io::Result<Self> {
        Ok(Self { program: std::env::current_exe()?, args: vec![STAGE_HOLDER_VERB.into()] })
    }
}

/// The core's handle on `vjl-hold`. Off Linux there is none, and none can exist (an empty enum).
#[cfg(target_os = "linux")]
pub(crate) struct HoldThread {
    tx: std::sync::mpsc::Sender<linux::ToHold>,
    handle: Option<std::thread::JoinHandle<()>>,
}
#[cfg(not(target_os = "linux"))]
pub(crate) enum HoldThread {}

#[cfg(target_os = "linux")]
impl HoldThread {
    /// Start `vjl-hold` for the journal in `dir`, whose segments are `segment_bytes` long (the ride's backlog bound).
    /// `None` (the journal runs unheld) for a folder whose socket path is longer than `sun_path` takes, or a thread
    /// that does not start.
    pub(crate) fn spawn(
        dir: &Path,
        holder: StageHolder,
        shared: Arc<JournalSyncShared>,
        segment_bytes: u64,
    ) -> Option<Self> {
        let sock = dir.join(linux::STAGE_SOCK);
        if sock.as_os_str().len() > linux::SUN_PATH_MAX {
            tracing::warn!(socket = %sock.display(), "journal stage holder: the socket path is longer than {} \
                bytes, so this journal runs unheld (a crash loses the write thread's backlog)", linux::SUN_PATH_MAX);
            return None;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = dir.to_path_buf();
        std::thread::Builder::new()
            .name("vjl-hold".into())
            .spawn(move || linux::run_hold(&rx, &dir, &holder, &shared, segment_bytes))
            .map_err(
                |e| tracing::error!(error = %e, "journal stage holder: no vjl-hold thread; unheld"),
            )
            .ok()
            .map(|handle| Self { tx, handle: Some(handle) })
    }

    /// Hand the stage of ordinal `ordinal` over. Never blocks (the channel is unbounded).
    pub(crate) fn hold(&self, ordinal: u64, fd: std::fs::File) {
        let _ = self.tx.send(linux::ToHold::Hold { ordinal, fd });
    }

    /// Stop `vjl-hold` and wait for it: release every stage when `drained`, keep every one held otherwise.
    pub(crate) fn stop(mut self, drained: bool) {
        let _ = self.tx.send(linux::ToHold::Stop { drained });
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(not(target_os = "linux"))]
impl HoldThread {
    /// Off Linux a journal holds nothing: one INFO, and `None`.
    pub(crate) fn spawn(
        dir: &Path,
        _holder: StageHolder,
        _shared: Arc<JournalSyncShared>,
        _segment_bytes: u64,
    ) -> Option<Self> {
        tracing::info!(dir = %dir.display(), "journal stage holder: Linux only; this journal runs unheld");
        None
    }

    pub(crate) fn hold(&self, _ordinal: u64, _fd: std::fs::File) {
        match *self {}
    }

    pub(crate) fn stop(self, _drained: bool) {
        match self {}
    }
}

/// **The holder process**: `args` is the verb's tail, `<journal-dir>`, or `-h`/`--help`. Exit 0 also for a holder that
/// finds another one serving the folder; 2 for a usage error or off Linux.
pub fn run_stage_holder(args: &[String]) -> ExitCode {
    const USAGE: &str = "usage: journal-stage-holder <journal-dir>\n\
        Keeps a journal's stage memory open for the tradehub that started it, so a crash of the tradehub loses \
        nothing it framed; the next boot copies it into the journal. A tradehub starts it; nobody types it.\n";
    match args {
        [flag] if flag == "-h" || flag == "--help" => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        #[cfg(target_os = "linux")]
        [dir] => ExitCode::from(linux::serve(Path::new(dir))),
        #[cfg(not(target_os = "linux"))]
        [_] => {
            eprintln!(
                "journal-stage-holder: Linux only (memfd stages); every journal of this build runs unheld"
            );
            ExitCode::from(2)
        }
        _ => {
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// **Copy every stage the holder of `dir` keeps into its working segment, then release it** (the module doc's "The
/// drain"). Run under the directory lock, after `crate::durable`'s `repair_from_durable_copies` and before anything
/// reads. Returns one note per segment it changed or stage it refused.
pub fn drain_held_stages(dir: &Path) -> io::Result<Vec<String>> {
    #[cfg(target_os = "linux")]
    {
        linux::drain(dir)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        Ok(Vec::new())
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use std::collections::BTreeMap;
    use std::fs::{File, OpenOptions, TryLockError};
    use std::io::{self, IoSlice, IoSliceMut, Write};
    use std::mem::MaybeUninit;
    use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
    use std::os::unix::fs::{FileExt, MetadataExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::{Receiver, RecvTimeoutError};
    use std::time::{Duration, Instant};

    use rustix::net::{
        RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
        SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
    };

    use super::*;
    use crate::durable::{RepairSource, Repaired, repair_one};
    use crate::handoff::{RIDE_BOUND, off_of, ord_of};
    use crate::measure;
    use crate::segment::{segment_indices, segment_path};
    use crate::stage::{CTRL, StageCtrl};

    /// The holder's socket in a journal folder. Not `journal-*.vjl`: no segment scanner, the archive or the support
    /// bundle reads it.
    pub(crate) const STAGE_SOCK: &str = "stage.sock";
    /// The file the holder `flock`s: one holder per folder.
    pub(crate) const STAGE_LOCK: &str = "stage.lock";
    /// How often `vjl-hold` releases what the write thread has left and looks at the link.
    const HOLD_TICK: Duration = Duration::from_millis(100);
    /// A call to the holder that takes longer is its death.
    const LINK_TIMEOUT: Duration = Duration::from_secs(1);
    /// How long `vjl-hold` waits for a holder it spawned to answer.
    const SPAWN_WAIT: Duration = Duration::from_secs(1);
    /// After a holder did not come up, how long before `vjl-hold` tries again: never a spawn per tick.
    const RESPAWN_AFTER: Duration = Duration::from_secs(5);
    /// The drain's patience with the holder (a boot that refuses is retried by its supervisor).
    const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
    /// While the holder holds stages and has no client, how often it checks that its socket's path is still its own.
    const PATH_CHECK: Duration = Duration::from_secs(5);
    /// A holder that holds nothing waits this long for its first client, then exits.
    const FIRST_CLIENT_WAIT: Duration = Duration::from_secs(10);
    /// The longest socket path `sun_path` takes (108 bytes with its NUL): a longer journal folder runs unheld.
    pub(super) const SUN_PATH_MAX: usize = 107;
    /// A write thread behind this long while orders ride its held stage is said (once per ride): the write thread's
    /// own slow step (`crate::handoff`'s `SLOW_STEP`) is the same quarter of a second.
    const RIDE_SAID_AFTER: Duration = Duration::from_millis(250);

    /// What the core hands `vjl-hold`, in order.
    pub(super) enum ToHold {
        /// The memfd of the stage of segment ordinal `ordinal`.
        Hold { ordinal: u64, fd: File },
        /// The journal stops; `drained`: the working files hold everything (release all), else keep all held.
        Stop { drained: bool },
    }

    const HOLD: u32 = 1;
    const HELD: u32 = 2;
    const RELEASE: u32 = 3;
    const RELEASED: u32 = 4;
    const LIST: u32 = 5;
    const COUNT: u32 = 6;
    const ITEM: u32 = 7;
    /// One message: `op u32` LE, four bytes of pad, `arg u64` LE.
    const FRAME: usize = 16;

    /// Send one frame, with `fd` riding its first byte.
    fn send_frame(
        sock: &UnixStream,
        op: u32,
        arg: u64,
        fd: Option<BorrowedFd<'_>>,
    ) -> io::Result<()> {
        let mut b = [0u8; FRAME];
        b[0..4].copy_from_slice(&op.to_le_bytes());
        b[8..16].copy_from_slice(&arg.to_le_bytes());
        let fds: Vec<BorrowedFd<'_>> = fd.into_iter().collect();
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        if !fds.is_empty() && !control.push(SendAncillaryMessage::ScmRights(&fds)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the descriptor does not fit its control message",
            ));
        }
        let sent = sendmsg(sock, &[IoSlice::new(&b)], &mut control, SendFlags::NOSIGNAL)?;
        // the descriptor went with the first byte; a short send's rest is plain bytes
        (&*sock).write_all(&b[sent..])
    }

    /// Receive one frame and the descriptor it carried, if any. `None` at a clean end of the stream.
    fn recv_frame(sock: &UnixStream) -> io::Result<Option<(u32, u64, Option<OwnedFd>)>> {
        let mut b = [0u8; FRAME];
        let (mut got, mut fd) = (0, None);
        while got < FRAME {
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
            let mut control = RecvAncillaryBuffer::new(&mut space);
            let msg = recvmsg(
                sock,
                &mut [IoSliceMut::new(&mut b[got..])],
                &mut control,
                RecvFlags::CMSG_CLOEXEC,
            )?;
            for m in control.drain() {
                if let RecvAncillaryMessage::ScmRights(fds) = m {
                    for f in fds {
                        // one per frame; a second is closed here
                        if fd.is_none() {
                            fd = Some(f);
                        }
                    }
                }
            }
            if msg.bytes == 0 {
                return if got == 0 {
                    Ok(None)
                } else {
                    Err(io::Error::new(io::ErrorKind::UnexpectedEof, "a frame cut short"))
                };
            }
            got += msg.bytes;
        }
        let op = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        Ok(Some((op, u64::from_le_bytes(b[8..16].try_into().unwrap_or_default()), fd)))
    }

    fn protocol(what: String) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, what)
    }

    /// A client's link to the holder of one folder.
    pub(crate) struct Link(UnixStream);

    impl Link {
        pub(crate) fn connect(sock: &Path, timeout: Duration) -> io::Result<Self> {
            let s = UnixStream::connect(sock)?;
            s.set_read_timeout(Some(timeout))?;
            s.set_write_timeout(Some(timeout))?;
            Ok(Self(s))
        }

        fn ask(
            &self,
            op: u32,
            arg: u64,
            fd: Option<BorrowedFd<'_>>,
            answer: u32,
        ) -> io::Result<u64> {
            send_frame(&self.0, op, arg, fd)?;
            match recv_frame(&self.0)? {
                Some((got, arg, _)) if got == answer => Ok(arg),
                Some((got, ..)) => {
                    Err(protocol(format!("the holder answered {got}, not {answer}")))
                }
                None => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the holder went away")),
            }
        }

        /// Hold `stage`'s memfd; the holder's id for it.
        pub(crate) fn hold(&self, stage: &File) -> io::Result<u64> {
            self.ask(HOLD, 0, Some(stage.as_fd()), HELD)
        }

        pub(crate) fn release(&self, id: u64) -> io::Result<()> {
            match self.ask(RELEASE, id, None, RELEASED)? {
                got if got == id => Ok(()),
                got => Err(protocol(format!("the holder released {got}, not {id}"))),
            }
        }

        /// Every stage the holder keeps, with its id.
        pub(crate) fn list(&self) -> io::Result<Vec<(u64, File)>> {
            let n = self.ask(LIST, 0, None, COUNT)?;
            (0..n)
                .map(|_| match recv_frame(&self.0)? {
                    Some((ITEM, id, Some(fd))) => Ok((id, File::from(fd))),
                    other => Err(protocol(format!(
                        "the holder listed {:?}, not an item with its descriptor",
                        other.map(|(op, ..)| op)
                    ))),
                })
                .collect()
        }

        /// The holder's pid (`SO_PEERCRED`).
        #[cfg(any(test, feature = "test-support"))]
        pub(crate) fn peer_pid(&self) -> io::Result<u32> {
            Ok(rustix::net::sockopt::socket_peercred(&self.0)?.pid.as_raw_pid().unsigned_abs())
        }

        /// Whether the holder is still there: no EOF, no error, nothing it should not have sent. Never waits.
        fn alive(&self) -> bool {
            let mut b = [0u8; 1];
            matches!(
                rustix::net::recv(&self.0, &mut b[..], RecvFlags::PEEK | RecvFlags::DONTWAIT),
                Err(rustix::io::Errno::AGAIN)
            )
        }
    }

    // ============================================================================================================
    // `vjl-hold`
    // ============================================================================================================

    /// A stage `vjl-hold` has: its descriptor and, once the current holder acknowledged it, the holder's id.
    struct Held {
        ordinal: u64,
        fd: File,
        id: Option<u64>,
    }

    /// Zeroes `held_limit` and closes the ride however the thread ends.
    struct ZeroOnExit<'a>(&'a JournalSyncShared);
    impl Drop for ZeroOnExit<'_> {
        fn drop(&mut self) {
            self.0.held_limit.store(0, Ordering::Release);
            self.0.ride_open.store(false, Ordering::Release);
        }
    }

    /// What the judge remembers from one tick to the next (the module doc's "The ride and its judge").
    struct Judge {
        /// The previous tick: when, where the stage ended, where the write thread stood.
        at: Instant,
        end: u64,
        written: u64,
        /// When a tick last saw the write thread move or caught up.
        moved_at: Instant,
        /// Since when it has been behind (the tick that saw the end it had not written a tick later), while it is.
        behind_since: Option<Instant>,
        /// The most it was behind in this run, in bytes.
        most_behind: u64,
        /// A line said this run (the ride's WARN or a bound's ERROR), so its end is said too.
        said: bool,
        /// The ride as last stored in `ride_open`.
        open: bool,
    }

    /// How far the write thread at `written` is behind a stage ending at `end`, in bytes: `segment_bytes` for each
    /// segment between them (one sized up for a single frame counts as one).
    pub(super) fn behind_bytes(written: u64, end: u64, segment_bytes: u64) -> u64 {
        if written >= end {
            return 0;
        }
        let segments = ord_of(end) - ord_of(written);
        segments
            .saturating_mul(segment_bytes)
            .saturating_add(off_of(end) as u64)
            .saturating_sub(off_of(written) as u64)
    }

    /// How long the write thread may be silent while orders ride ([`RIDE_BOUND`], a test's own bound in a test).
    fn ride_bound(shared: &JournalSyncShared) -> Duration {
        #[cfg(test)]
        if let Some(ms) = std::num::NonZeroU64::new(shared.ride_bound_ms.load(Ordering::Relaxed)) {
            return Duration::from_millis(ms.get());
        }
        let _ = shared;
        RIDE_BOUND
    }

    struct Hold<'a> {
        dir: &'a Path,
        sock: PathBuf,
        holder: &'a StageHolder,
        shared: &'a JournalSyncShared,
        stages: Vec<Held>,
        link: Option<Link>,
        /// The holder this thread spawned, reaped once it exits.
        child: Option<Child>,
        /// No connect before this (a holder that did not come up).
        retry_at: Option<Instant>,
        /// The link was lost, said once; said again when it is back.
        down: bool,
        /// The `held_limit` last stored: stored again only when it moves (the cell shares lines the core writes).
        limit: u64,
        /// The journal's segment size: the ride's backlog bound.
        segment_bytes: u64,
        judge: Judge,
    }

    pub(super) fn run_hold(
        rx: &Receiver<ToHold>,
        dir: &Path,
        holder: &StageHolder,
        shared: &JournalSyncShared,
        segment_bytes: u64,
    ) {
        let _zero = ZeroOnExit(shared);
        let now = Instant::now();
        let written = shared.written.load(Ordering::Acquire);
        let mut h = Hold {
            dir,
            sock: dir.join(STAGE_SOCK),
            holder,
            shared,
            stages: Vec::new(),
            link: None,
            child: None,
            retry_at: None,
            down: false,
            limit: 0,
            segment_bytes,
            judge: Judge {
                at: now,
                end: written,
                written,
                moved_at: now,
                behind_since: None,
                most_behind: 0,
                said: false,
                open: false,
            },
        };
        loop {
            let mut msgs = Vec::new();
            match rx.recv_timeout(HOLD_TICK) {
                Ok(m) => msgs.push(m),
                Err(RecvTimeoutError::Timeout) => {}
                // the journal went without a stop: whatever is held stays held
                Err(RecvTimeoutError::Disconnected) => return,
            }
            msgs.extend(rx.try_iter());
            for m in msgs {
                match m {
                    ToHold::Hold { ordinal, fd } => h.stages.push(Held { ordinal, fd, id: None }),
                    ToHold::Stop { drained } => return h.finish(drained),
                }
            }
            h.tick();
        }
    }

    impl Hold<'_> {
        fn tick(&mut self) {
            if self.child.as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None))) {
                self.child = None;
            }
            if self.link.as_ref().is_some_and(|l| !l.alive()) {
                self.lost("the stage holder went away");
            }
            // Whole in their working files' page cache: released, and their descriptors dropped, holder or not.
            let written = ord_of(self.shared.written.load(Ordering::Acquire));
            let (link, mut failed) = (&self.link, None);
            self.stages.retain(|s| {
                if s.ordinal >= written {
                    return true;
                }
                if failed.is_none()
                    && let (Some(l), Some(id)) = (link, s.id)
                {
                    failed = l.release(id).err();
                }
                false
            });
            if let Some(e) = failed {
                self.lost(&format!("a release failed ({e})"));
            }
            if self.link.is_none()
                && !self.stages.is_empty()
                && self.retry_at.is_none_or(|t| Instant::now() >= t)
            {
                self.connect();
            }
            if let Some(l) = &self.link {
                let mut failed = None;
                for s in self.stages.iter_mut().filter(|s| s.id.is_none()) {
                    match l.hold(&s.fd) {
                        Ok(id) => s.id = Some(id),
                        Err(e) => {
                            failed = Some(e);
                            break;
                        }
                    }
                }
                if let Some(e) = failed {
                    self.lost(&format!("a hold failed ({e})"));
                }
            }
            let limit = self.limit();
            if limit != self.limit {
                self.limit = limit;
                self.shared.held_limit.store(limit, Ordering::Release);
            }
            self.judge_ride(Instant::now());
        }

        /// **The judge** (the module doc's "The ride and its judge"): whether an order's fence may ride a held stage
        /// from now to the next tick, stored in `ride_open` when it changes; its transitions said, never a tick.
        fn judge_ride(&mut self, now: Instant) {
            let sh = self.shared;
            // the end first: a `written` read after it can only be further on
            let end = sh.staged_end();
            let written = sh.written.load(Ordering::Acquire);
            let held = self.limit > 0;
            let behind = behind_bytes(written, end, self.segment_bytes);
            let bound = ride_bound(sh);
            let j = &mut self.judge;
            let caught_up = written >= end;
            if caught_up || written != j.written {
                j.moved_at = now;
            }
            if caught_up {
                if let Some(since) = j.behind_since.take() {
                    let took = now.saturating_duration_since(since);
                    if held {
                        measure::note_ride(took);
                    }
                    if j.said {
                        tracing::warn!(dir = %self.dir.display(), behind_ms = millis(took),
                            most_behind_bytes = j.most_behind, "journal write thread caught up after {took:?} \
                            (at most {} bytes behind); orders rode the held stage meanwhile", j.most_behind);
                    }
                }
                (j.most_behind, j.said) = (0, false);
            } else if written < j.end && j.behind_since.is_none() {
                // what the tick before saw in the stage is still not in the file: behind since that tick
                j.behind_since = Some(j.at);
            }
            if j.behind_since.is_some() {
                j.most_behind = j.most_behind.max(behind);
            }
            let silent = now.saturating_duration_since(j.moved_at);
            let open = held && (caught_up || silent < bound) && behind < self.segment_bytes;
            if let Some(since) = j.behind_since
                && open
                && !j.said
                && now.saturating_duration_since(since) >= RIDE_SAID_AFTER
            {
                j.said = true;
                let behind_for = now.saturating_duration_since(since);
                tracing::warn!(dir = %self.dir.display(), behind_ms = millis(behind_for), behind_bytes = behind,
                    "journal write thread behind for {behind_for:?} ({behind} bytes): orders go on from the held stage \
                    (a crash of this process loses none of it), for at most {bound:?} of its silence and one \
                    segment of backlog; said again when it catches up");
            }
            if j.open && !open && held {
                j.said = true;
                let why = if behind >= self.segment_bytes {
                    format!(
                        "{behind} bytes behind, past one segment ({} bytes)",
                        self.segment_bytes
                    )
                } else {
                    format!("silent for {silent:?}, past {bound:?}")
                };
                tracing::error!(dir = %self.dir.display(), behind_bytes = behind, silent_ms = millis(silent),
                    "journal write thread {why}: orders wait for the disk again: the fence's bound and halt as \
                    before");
            }
            if open != j.open {
                j.open = open;
                sh.ride_open.store(open, Ordering::Release);
            }
            (j.at, j.end, j.written) = (now, end, written);
        }

        /// Every stage below the first one the current holder has not acknowledged; 0 with no holder.
        fn limit(&self) -> u64 {
            if self.link.is_none() {
                return 0;
            }
            match self.stages.iter().find(|s| s.id.is_none()) {
                Some(s) => s.ordinal,
                None => self.stages.last().map_or(0, |s| s.ordinal + 1),
            }
        }

        /// The link is gone: nothing counts as held until a holder acknowledges the stages again.
        fn lost(&mut self, why: &str) {
            self.limit = 0;
            self.shared.held_limit.store(0, Ordering::Release);
            self.judge.open = false;
            self.shared.ride_open.store(false, Ordering::Release);
            #[cfg(any(test, feature = "test-support"))]
            self.shared.holder_pid.store(0, Ordering::Release);
            self.link = None;
            self.stages.iter_mut().for_each(|s| s.id = None);
            if !self.down {
                self.down = true;
                tracing::warn!(dir = %self.dir.display(), "journal stage holder: {why}; holding its stages \
                    again in a new one (meanwhile a crash of this process loses what the write thread has not \
                    written, as before journal fix C)");
            }
        }

        /// Connect, spawning a holder when none answers, for up to `SPAWN_WAIT`; on a link, release what the holder
        /// still lists from before.
        fn connect(&mut self) {
            let deadline = Instant::now() + SPAWN_WAIT;
            let mut spawns = 0;
            loop {
                if let Ok(link) = Link::connect(&self.sock, LINK_TIMEOUT)
                    && link
                        .list()
                        .and_then(|old| old.iter().try_for_each(|(id, _)| link.release(*id)))
                        .is_ok()
                {
                    #[cfg(any(test, feature = "test-support"))]
                    self.shared.holder_pid.store(link.peer_pid().unwrap_or(0), Ordering::Release);
                    if self.down {
                        self.down = false;
                        tracing::warn!(dir = %self.dir.display(), "journal stage holder: back; its stages are held again");
                    }
                    self.link = Some(link);
                    self.retry_at = None;
                    return;
                }
                // a holder spawned here that already exited lost the folder's lock to one on its way out: again
                if self.child.as_mut().is_none_or(|c| !matches!(c.try_wait(), Ok(None)))
                    && spawns < 3
                {
                    spawns += 1;
                    match self.spawn() {
                        Ok(child) => self.child = Some(child),
                        Err(e) => {
                            tracing::error!(error = %e, program = %self.holder.program.display(), "journal stage \
                                holder: it does not start; this journal runs unheld (tried again in {RESPAWN_AFTER:?})");
                            self.retry_at = Some(Instant::now() + RESPAWN_AFTER);
                            return;
                        }
                    }
                }
                if Instant::now() >= deadline {
                    if !self.down {
                        self.down = true;
                        tracing::error!(dir = %self.dir.display(), "journal stage holder: none answered within \
                            {SPAWN_WAIT:?}; this journal runs unheld (tried again in {RESPAWN_AFTER:?})");
                    }
                    self.retry_at = Some(Instant::now() + RESPAWN_AFTER);
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        /// The holder, in a process group of its own, stdin and stdout null, stderr this process's.
        fn spawn(&self) -> io::Result<Child> {
            Command::new(&self.holder.program)
                .args(&self.holder.args)
                .arg(self.dir)
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::inherit())
                .spawn()
        }

        /// The stop (the module doc's "The stop").
        fn finish(mut self, drained: bool) {
            if drained {
                if let Some(l) = &self.link {
                    for id in self.stages.iter().filter_map(|s| s.id) {
                        if l.release(id).is_err() {
                            break;
                        }
                    }
                }
                self.stages.clear();
            } else if !self.stages.is_empty() {
                tracing::warn!(dir = %self.dir.display(), stages = self.stages.len(), "journal stop: the write \
                    thread left frames out of the working files; the stage holder keeps them for the next boot");
            }
            self.shared.held_limit.store(0, Ordering::Release);
            self.shared.ride_open.store(false, Ordering::Release);
            self.link = None;
            // A holder released empty exits at once: reaped here, so no zombie outlives the journal.
            if drained && let Some(mut c) = self.child.take() {
                let until = Instant::now() + SPAWN_WAIT;
                while matches!(c.try_wait(), Ok(None)) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }

    // ============================================================================================================
    // The holder process
    // ============================================================================================================

    /// Whether a client of uid `peer` may talk to a holder of uid `own`: only its own user's.
    pub(crate) fn peer_allowed(peer: rustix::process::Uid, own: rustix::process::Uid) -> bool {
        peer == own
    }

    fn millis(d: Duration) -> u64 {
        u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
    }

    /// The socket file's identity, to tell it from another at the same path.
    fn identity(sock: &Path) -> Option<(u64, u64)> {
        std::fs::symlink_metadata(sock).ok().map(|m| (m.dev(), m.ino()))
    }

    /// The holder's body: its exit status (0: done, or another holder serves the folder; 1: a failure, said).
    pub(crate) fn serve(dir: &Path) -> u8 {
        let lock = match OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(STAGE_LOCK))
        {
            Ok(f) => f,
            Err(e) => {
                tracing::error!(error = %e, dir = %dir.display(), "journal stage holder: no lock file");
                return 1;
            }
        };
        match lock.try_lock() {
            Ok(()) => {}
            // another holder serves this folder
            Err(TryLockError::WouldBlock) => return 0,
            Err(TryLockError::Error(e)) => {
                tracing::error!(error = %e, dir = %dir.display(), "journal stage holder: the lock refused");
                return 1;
            }
        }
        let sock = dir.join(STAGE_SOCK);
        match UnixStream::connect(&sock) {
            Ok(_) => return 0,
            // a dead socket file: a holder that was killed
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                let _ = std::fs::remove_file(&sock);
            }
            Err(_) => {}
        }
        let listener = match UnixListener::bind(&sock).and_then(|l| {
            l.set_nonblocking(true)?;
            Ok(l)
        }) {
            Ok(l) => l,
            Err(e) => {
                tracing::error!(error = %e, socket = %sock.display(), "journal stage holder: cannot listen");
                return 1;
            }
        };
        let me = identity(&sock);
        let own = rustix::process::getuid();
        let mut held: BTreeMap<u64, OwnedFd> = BTreeMap::new();
        let mut next_id = 1;
        let (started, mut served, mut checked) = (Instant::now(), false, Instant::now());
        loop {
            match listener.accept() {
                Ok((client, _)) => {
                    let peer = rustix::net::sockopt::socket_peercred(&client).map(|c| c.uid);
                    if !peer.is_ok_and(|uid| peer_allowed(uid, own)) {
                        tracing::error!(peer = ?peer, "journal stage holder: refused a client of another user");
                        continue;
                    }
                    served = true;
                    if client.set_nonblocking(false).is_ok() {
                        serve_client(&client, &mut held, &mut next_id);
                    }
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => tracing::error!(error = %e, "journal stage holder: accept failed"),
            }
            if held.is_empty() && (served || started.elapsed() >= FIRST_CLIENT_WAIT) {
                break;
            }
            if !held.is_empty() && checked.elapsed() >= PATH_CHECK {
                checked = Instant::now();
                if identity(&sock) != me {
                    tracing::error!(socket = %sock.display(), segments = ?held_segments(&held), "journal stage \
                        holder: its socket is gone from the journal folder (moved or deleted by hand); the stages \
                        it held are dropped, with the frames their working files lack");
                    return 1;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // still this holder's: a holder on its way out leaves no dead socket behind
        if identity(&sock) == me {
            let _ = std::fs::remove_file(&sock);
        }
        drop(listener);
        let _ = lock.unlock();
        0
    }

    /// The segment index each held stage names (its control page), for the ERROR that drops them.
    fn held_segments(held: &BTreeMap<u64, OwnedFd>) -> Vec<Option<u64>> {
        held.values()
            .map(|fd| {
                let mut b = [0u8; CTRL];
                File::from(fd.try_clone().ok()?).read_exact_at(&mut b, 0).ok()?;
                StageCtrl::parse(&b).map(|c| c.index)
            })
            .collect()
    }

    /// Serve one client until it goes away (or breaks the protocol).
    fn serve_client(client: &UnixStream, held: &mut BTreeMap<u64, OwnedFd>, next_id: &mut u64) {
        loop {
            let (op, arg, fd) = match recv_frame(client) {
                Ok(Some(frame)) => frame,
                Ok(None) => return,
                Err(e) => {
                    tracing::error!(error = %e, "journal stage holder: a client's frame did not read");
                    return;
                }
            };
            let answered = match (op, fd) {
                (HOLD, Some(fd)) => {
                    let id = *next_id;
                    *next_id += 1;
                    held.insert(id, fd);
                    send_frame(client, HELD, id, None)
                }
                (RELEASE, None) => {
                    held.remove(&arg);
                    send_frame(client, RELEASED, arg, None)
                }
                (LIST, None) => send_frame(client, COUNT, held.len() as u64, None).and_then(|()| {
                    held.iter()
                        .try_for_each(|(id, fd)| send_frame(client, ITEM, *id, Some(fd.as_fd())))
                }),
                (op, _) => {
                    tracing::error!(
                        op,
                        "journal stage holder: a client sent what it does not speak"
                    );
                    return;
                }
            };
            if answered.is_err() {
                return;
            }
        }
    }

    // ============================================================================================================
    // The drain
    // ============================================================================================================

    pub(super) fn drain(dir: &Path) -> io::Result<Vec<String>> {
        // A holder on its way out (it holds nothing: an earlier drain released it all) resets a connect that landed in
        // its backlog as it closed: asked again, the socket is gone, and nothing is held.
        let mut tries = 0;
        loop {
            match drain_once(dir) {
                Err(e)
                    if tries < 3
                        && matches!(
                            e.kind(),
                            io::ErrorKind::ConnectionReset
                                | io::ErrorKind::BrokenPipe
                                | io::ErrorKind::UnexpectedEof
                        ) =>
                {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(50));
                }
                done => return done,
            }
        }
    }

    fn drain_once(dir: &Path) -> io::Result<Vec<String>> {
        let sock = dir.join(STAGE_SOCK);
        let link = match Link::connect(&sock, DRAIN_TIMEOUT) {
            Ok(link) => link,
            // no holder: nothing is held
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(Vec::new());
            }
            Err(e) if sock.as_os_str().len() > SUN_PATH_MAX => {
                tracing::debug!(error = %e, "journal stage drain: a socket path no holder can bind");
                return Ok(Vec::new());
            }
            Err(e) => return Err(e),
        };
        let mut stages = Vec::new();
        for (id, file) in link.list()? {
            let mut bytes = vec![0u8; usize::try_from(file.metadata()?.len()).unwrap_or(0)];
            file.read_exact_at(&mut bytes, 0)?;
            stages.push((StageCtrl::parse(&bytes), id, bytes));
        }
        stages.sort_by_key(|(ctrl, id, _)| (ctrl.map(|c| c.index), *id));
        let highest = segment_indices(dir)?.last().copied();
        let mut notes = Vec::new();
        for (ctrl, id, bytes) in stages {
            let outcome = match ctrl {
                Some(c) if bytes.len() >= CTRL => {
                    if !segment_path(dir, c.index).exists() && highest.is_some_and(|h| c.index < h)
                    {
                        notes.push(format!(
                            "journal segment {}: its held stage is released untouched: its working file is \
                             gone and a later segment exists (the prune moved it to the archive)",
                            c.index
                        ));
                        Repaired::Unchanged
                    } else {
                        repair_one(
                            dir,
                            c.index,
                            RepairSource::Stage {
                                image: &bytes[CTRL..],
                                first_sequence: c.first_sequence,
                                version: c.version,
                            },
                        )?
                    }
                }
                _ => Repaired::Refused(
                    "its control page is not one this build writes (magic or layout)".to_string(),
                ),
            };
            match outcome {
                Repaired::Unchanged => {}
                Repaired::Changed(note) => notes.push(note),
                Repaired::Refused(why) => {
                    let kept = keep_torn_stage(dir, ctrl.map(|c| c.index), &bytes)?;
                    tracing::error!(dir = %dir.display(), segment = ?ctrl.map(|c| c.index), kept = %kept.display(),
                        "journal stage drain: a held stage fails its checks ({why}): its bytes are kept, its working \
                         file is untouched, and the boot goes on (reconcile finds at the venue what it held)");
                    notes
                        .push(format!("journal stage refused ({why}), kept at {}", kept.display()));
                }
            }
            link.release(id)?;
        }
        Ok(notes)
    }

    /// Keep a refused stage's raw bytes (control page and image) at `<dir>/torn/stage-<index>-<unix ms>.bin`, synced.
    fn keep_torn_stage(dir: &Path, index: Option<u64>, bytes: &[u8]) -> io::Result<PathBuf> {
        let torn = dir.join(crate::TORN_DIR);
        std::fs::create_dir_all(&torn)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let index = index.map_or_else(|| "unknown".to_string(), |i| format!("{i:08}"));
        let path = torn.join(format!("stage-{index}-{stamp}.bin"));
        let mut f = File::create(&path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        vike_utility::atomic_file::sync_dir(&torn)?;
        Ok(path)
    }
}

#[path = "hold_tests.rs"]
#[cfg(all(test, target_os = "linux"))]
mod hold_tests;
