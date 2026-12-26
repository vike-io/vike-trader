//! The `vjl-hold` thread: it keeps every stage held, releases what the write thread has left, and judges the ride.

use std::fs::File;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::link::{
    HOLD_TICK, LINK_TIMEOUT, Link, RESPAWN_AFTER, RIDE_SAID_AFTER, SPAWN_WAIT, STAGE_SOCK, ToHold,
};
use super::*;
use crate::handoff::{RIDE_BOUND, off_of, ord_of};
use crate::measure;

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
                format!("{behind} bytes behind, past one segment ({} bytes)", self.segment_bytes)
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
            if self.child.as_mut().is_none_or(|c| !matches!(c.try_wait(), Ok(None))) && spawns < 3 {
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

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}
