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
    tx: std::sync::mpsc::Sender<link::ToHold>,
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
        let sock = dir.join(link::STAGE_SOCK);
        if sock.as_os_str().len() > link::SUN_PATH_MAX {
            tracing::warn!(socket = %sock.display(), "journal stage holder: the socket path is longer than {} \
                bytes, so this journal runs unheld (a crash loses the write thread's backlog)", link::SUN_PATH_MAX);
            return None;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = dir.to_path_buf();
        std::thread::Builder::new()
            .name("vjl-hold".into())
            .spawn(move || ride::run_hold(&rx, &dir, &holder, &shared, segment_bytes))
            .map_err(
                |e| tracing::error!(error = %e, "journal stage holder: no vjl-hold thread; unheld"),
            )
            .ok()
            .map(|handle| Self { tx, handle: Some(handle) })
    }

    /// Hand the stage of ordinal `ordinal` over. Never blocks (the channel is unbounded).
    pub(crate) fn hold(&self, ordinal: u64, fd: std::fs::File) {
        let _ = self.tx.send(link::ToHold::Hold { ordinal, fd });
    }

    /// Stop `vjl-hold` and wait for it: release every stage when `drained`, keep every one held otherwise.
    pub(crate) fn stop(mut self, drained: bool) {
        let _ = self.tx.send(link::ToHold::Stop { drained });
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
        [dir] => ExitCode::from(holder::serve(Path::new(dir))),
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
        drain::drain(dir)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dir;
        Ok(Vec::new())
    }
}

#[cfg(target_os = "linux")]
mod link;

// ============================================================================================================
// `vjl-hold`
// ============================================================================================================
#[cfg(target_os = "linux")]
mod ride;

// ============================================================================================================
// The holder process
// ============================================================================================================
#[cfg(target_os = "linux")]
mod holder;

// ============================================================================================================
// The drain
// ============================================================================================================
#[cfg(target_os = "linux")]
mod drain;

#[path = "hold_tests.rs"]
#[cfg(all(test, target_os = "linux"))]
mod hold_tests;
