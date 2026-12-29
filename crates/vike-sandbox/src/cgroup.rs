//! **A research JOB's own cgroup** (cgroup v2; the research-cloud plan's row 4.3b): every process a job starts (its
//! sandboxed child, the trainers its fits start, its study's backtest child) sits in ONE leaf of its own, bounded as a
//! whole by `memory.max` (with no swap, and the whole leaf killed together on an out-of-memory: `memory.oom.group`),
//! `pids.max` (a fork or thread loop stops there, not at the user's task limit every daemon shares) and `cpu.max`
//! (its core cap); its stop is `cgroup.kill`, which ends the whole tree; what it cost is the leaf's own count
//! (`cpu.stat`'s `usage_usec`, `memory.peak`), every process of the run included.
//!
//! # The layout (cgroup v2's "no internal processes" rule)
//!
//! A cgroup that hands controllers on to children holds no process itself. So the daemon that owns the jobs
//! ([`JobCgroups::claim`], ONCE, at its start, before its fence closes) moves ITSELF out of its own cgroup into a
//! [`DAEMON_LEAF`], turns `cpu memory pids` on for its children, and makes [`JOBS_DIR`] beside it, whose children are
//! the jobs' leaves:
//!
//! ```text
//! <its cgroup>/          delegated to it (the host-mode unit's `Delegate=yes`, its supervisor's per-daemon leaf
//! │                      and that leaf's memory cap); subtree: +cpu +memory +pids
//! ├── daemon/            this process: its threads and its in-process runs, under its cgroup's caps alone
//! └── jobs/              subtree: +cpu +memory +pids; the one place its fence lets it write
//!     ├── job-1/         memory.max, memory.swap.max 0, memory.oom.group 1, pids.max, cpu.max
//!     └── job-2/ …
//! ```
//!
//! Its own cgroup's caps (its supervisor's `memory.max`) still hold the daemon and every job together. A RESTART that
//! finds the split made (its supervisor puts the new process straight into [`DAEMON_LEAF`]) takes it as it is and ends
//! whatever a dead daemon's jobs left running (`cgroup.kill` on each leftover leaf).
//!
//! # Where it cannot be made
//!
//! [`JobCgroups::claim`] answers WHY ([`Unclaimed`]): not Linux, no cgroup v2, a controller not delegated, other
//! processes sharing its cgroup (a container's, a shell's), a cgroup it may not write (Docker mounts it read-only; a
//! unit with no delegation), a kernel without `cgroup.kill` (5.14) or `memory.peak` (5.19). The caller keeps its
//! per-process limits and says so once; nothing is refused. The mode is DETECTED, never configured: no setting, no
//! box name. A refusal after it moved itself puts it back, so its cgroup is left as it was found.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

/// The leaf a daemon that claimed its cgroup holds ITSELF in. Its supervisor's restart enters it
/// (`deploy/docker/entrypoint.sh`'s `server_cgroup_enter` spells the same word).
pub const DAEMON_LEAF: &str = "daemon";

/// The cgroup beside [`DAEMON_LEAF`] whose children are the jobs' leaves.
pub const JOBS_DIR: &str = "jobs";

/// The controllers a job's leaf is bounded by, every one needed.
const CONTROLLERS: [&str; 3] = ["cpu", "memory", "pids"];

/// `cpu.max`'s period, in microseconds (the kernel's default).
const CPU_PERIOD_US: u64 = 100_000;

/// How often a removed leaf is looked at for its last process to leave, and how many times.
const POLL: Duration = Duration::from_millis(10);
const LEAVE_POLLS: u32 = 500;

/// **Why no cgroup holds the jobs here**: the caller keeps its per-process limits and says this once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unclaimed {
    /// Not Linux.
    NotLinux,
    /// This process's cgroup is no cgroup v2 directory it can read: where, and the OS's words.
    NoCgroup2(String),
    /// Controllers its cgroup is not handed: which.
    Controllers(String),
    /// Other processes share its cgroup, which it does not leave for them: how many.
    Shared(usize),
    /// It may not write its cgroup (no delegation): where, and the OS's words.
    NotWritable(String),
    /// The kernel lacks a file a job's leaf needs: which.
    Kernel(&'static str),
}

impl fmt::Display for Unclaimed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unclaimed::NotLinux => {
                f.write_str("a job's cgroup is Linux's, and this platform is not Linux")
            }
            Unclaimed::NoCgroup2(why) => write!(f, "no cgroup v2 here ({why})"),
            Unclaimed::Controllers(missing) => {
                write!(f, "the controllers {missing} are not delegated to this process's cgroup")
            }
            Unclaimed::Shared(n) => write!(
                f,
                "{n} other process(es) share this process's cgroup, so it cannot hand that cgroup on (a container's, \
                 a shell's)"
            ),
            Unclaimed::NotWritable(why) => {
                write!(f, "this process may not write its cgroup ({why})")
            }
            Unclaimed::Kernel(file) => {
                write!(f, "this kernel has no {file} (cgroup.kill: Linux 5.14; memory.peak: 5.19)")
            }
        }
    }
}

/// **The jobs' cgroups of one daemon** ([`JobCgroups::claim`]): where each job's leaf is made.
#[derive(Debug)]
pub struct JobCgroups {
    jobs: PathBuf,
    made: AtomicU64,
}

/// What ONE job's leaf may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeafLimits {
    /// `memory.max`, its swap none; `None`: no cap of its own.
    pub memory_bytes: Option<u64>,
    /// `cpu.max`: this many cores' time each period.
    pub cores: usize,
    /// `pids.max`: processes and threads together.
    pub tasks: u64,
}

/// What a leaf's processes cost, every one that ever ran in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spent {
    /// CPU time, user and system, in milliseconds (`cpu.stat`'s `usage_usec`).
    pub cpu_ms: u64,
    /// The leaf's highest memory, in bytes (`memory.peak`: resident memory and the page cache it charged).
    pub peak_bytes: u64,
}

/// **One job's leaf** ([`JobCgroups::leaf`]): dropped, every process still in it is killed and the leaf removed.
#[derive(Debug)]
pub struct JobLeaf {
    dir: PathBuf,
    placed: AtomicBool,
}

impl JobCgroups {
    /// **Claim THIS process's cgroup for its jobs** (the module doc's layout): its `/proc/self/cgroup` path under
    /// `/sys/fs/cgroup`, [`Self::claim_in`]. Call it before any thread or child starts.
    ///
    /// # Errors
    /// Why no cgroup holds the jobs here ([`Unclaimed`]).
    pub fn claim() -> Result<Self, Unclaimed> {
        if !cfg!(target_os = "linux") {
            return Err(Unclaimed::NotLinux);
        }
        let own = fs::read_to_string("/proc/self/cgroup")
            .map_err(|e| Unclaimed::NoCgroup2(format!("/proc/self/cgroup: {e}")))?;
        // cgroup v2's one line is `0::<path>`; a v1 box has none.
        let rel =
            own.lines().find_map(|line| line.strip_prefix("0::")).filter(|r| r.starts_with('/'));
        let rel =
            rel.ok_or_else(|| Unclaimed::NoCgroup2("/proc/self/cgroup names no v2 path".into()))?;
        Self::claim_in(
            &Path::new("/sys/fs/cgroup").join(rel.trim_start_matches('/')),
            std::process::id(),
        )
    }

    /// **Claim the cgroup `own` holding process `pid`** ([`Self::claim`] with both named): split it (or find it split,
    /// `own` being its [`DAEMON_LEAF`]), and end what a former start's jobs left in it.
    ///
    /// # Errors
    /// Why no cgroup holds the jobs here ([`Unclaimed`]); `own` is then as it was.
    pub fn claim_in(own: &Path, pid: u32) -> Result<Self, Unclaimed> {
        let restarted = own.file_name().is_some_and(|name| name == DAEMON_LEAF);
        let top = if restarted { own.parent().unwrap_or(own) } else { own };
        let at = |e: io::Error| format!("{}: {e}", top.display());
        let controllers = fs::read_to_string(top.join("cgroup.controllers"))
            .map_err(|e| Unclaimed::NoCgroup2(at(e)))?;
        let missing: Vec<&str> = CONTROLLERS
            .into_iter()
            .filter(|c| !controllers.split_whitespace().any(|offered| offered == *c))
            .collect();
        if !missing.is_empty() {
            return Err(Unclaimed::Controllers(missing.join(" ")));
        }
        if !restarted {
            let procs = fs::read_to_string(top.join("cgroup.procs"))
                .map_err(|e| Unclaimed::NoCgroup2(at(e)))?;
            let others = procs.lines().filter(|p| p.trim() != pid.to_string()).count();
            if others > 0 {
                return Err(Unclaimed::Shared(others));
            }
        }
        for file in ["cgroup.kill", "memory.peak"] {
            if !top.join(file).exists() {
                return Err(Unclaimed::Kernel(file));
            }
        }
        let daemon = top.join(DAEMON_LEAF);
        if !restarted {
            make_dir(&daemon)
                .and_then(|()| fs::write(daemon.join("cgroup.procs"), pid.to_string()))
                .map_err(|e| Unclaimed::NotWritable(at(e)))?;
        }
        let jobs = top.join(JOBS_DIR);
        let split = hand_on(top).and_then(|()| make_dir(&jobs)).and_then(|()| hand_on(&jobs));
        if let Err(e) = split {
            if !restarted {
                // Back as it was: it held this process, so it handed no controller on; this process in it again.
                let _ = fs::remove_dir(&jobs);
                let _ = fs::write(top.join("cgroup.subtree_control"), "-cpu -memory -pids");
                let _ = fs::write(top.join("cgroup.procs"), pid.to_string());
                let _ = fs::remove_dir(&daemon);
            }
            return Err(Unclaimed::NotWritable(at(e)));
        }
        for leftover in fs::read_dir(&jobs).into_iter().flatten().flatten() {
            if leftover.path().is_dir() {
                remove_leaf(&leftover.path());
            }
        }
        Ok(JobCgroups { jobs, made: AtomicU64::new(0) })
    }

    /// The jobs' folder ([`JOBS_DIR`]): what the daemon's fence lets it write.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.jobs
    }

    /// **A new leaf for one job, bounded by `limits`.**
    ///
    /// # Errors
    /// The cgroup filesystem's own (a write the kernel refused); the leaf is removed again.
    pub fn leaf(&self, limits: &LeafLimits) -> io::Result<JobLeaf> {
        let dir = loop {
            let n = self.made.fetch_add(1, Ordering::Relaxed) + 1;
            let dir = self.jobs.join(format!("job-{n}"));
            match fs::create_dir(&dir) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                made => break made.map(|()| dir)?,
            }
        };
        let leaf = JobLeaf { dir, placed: AtomicBool::new(false) };
        let memory = limits.memory_bytes.map_or_else(|| "max".to_string(), |b| b.to_string());
        let cores = u64::try_from(limits.cores.max(1)).unwrap_or(u64::MAX);
        leaf.write("memory.max", &memory)?;
        // Absent where the kernel accounts no swap: then there is none to take.
        match leaf.write("memory.swap.max", "0") {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            other => other?,
        }
        leaf.write("memory.oom.group", "1")?;
        leaf.write("pids.max", &limits.tasks.to_string())?;
        leaf.write("cpu.max", &format!("{} {CPU_PERIOD_US}", cores.saturating_mul(CPU_PERIOD_US)))?;
        Ok(leaf)
    }
}

impl JobLeaf {
    /// Its folder.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// **Put process `pid` (a child just started, before it is handed anything) in the leaf**: it and everything it
    /// starts afterwards count there.
    ///
    /// # Errors
    /// The kernel's refusal; the process then stays where it was.
    pub fn place(&self, pid: u32) -> io::Result<()> {
        self.write("cgroup.procs", &pid.to_string())?;
        self.placed.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// **Kill every process in it** (`cgroup.kill`): the job's stop.
    pub fn kill(&self) {
        let _ = self.write("cgroup.kill", "1");
    }

    /// What its processes cost so far; `None` before any was placed in it.
    #[must_use]
    pub fn cost(&self) -> Option<Spent> {
        if !self.placed.load(Ordering::Relaxed) {
            return None;
        }
        let usage_usec = self.count("cpu.stat", "usage_usec").unwrap_or(0);
        let peak_bytes = fs::read_to_string(self.dir.join("memory.peak"))
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0);
        Some(Spent { cpu_ms: usage_usec / 1000, peak_bytes })
    }

    /// Whether the kernel killed a process in it for passing its `memory.max` (`memory.events`' `oom_kill`).
    #[must_use]
    pub fn out_of_memory(&self) -> bool {
        self.count("memory.events", "oom_kill").is_some_and(|kills| kills > 0)
    }

    fn write(&self, file: &str, value: &str) -> io::Result<()> {
        fs::write(self.dir.join(file), value)
    }

    /// The number a flat-keyed file (`<key> <n>` lines) gives `key`.
    fn count(&self, file: &str, key: &str) -> Option<u64> {
        let text = fs::read_to_string(self.dir.join(file)).ok()?;
        text.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(' ')?.trim().parse().ok())
    }
}

impl Drop for JobLeaf {
    fn drop(&mut self) {
        remove_leaf(&self.dir);
    }
}

/// Make `dir`, or find it made.
fn make_dir(dir: &Path) -> io::Result<()> {
    match fs::create_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        made => made,
    }
}

/// Hand `cpu memory pids` on to the children of cgroup `dir` (one write: the kernel takes all or none).
fn hand_on(dir: &Path) -> io::Result<()> {
    let wanted: Vec<String> = CONTROLLERS.iter().map(|c| format!("+{c}")).collect();
    fs::write(dir.join("cgroup.subtree_control"), wanted.join(" "))
}

/// Kill every process in leaf `dir`, wait up to `LEAVE_POLLS` polls for the last to leave (`cgroup.events`'
/// `populated 0`; an unreadable file is a leaf already gone), and remove it. One that will not go stays, for the next
/// claim to end.
fn remove_leaf(dir: &Path) {
    let _ = fs::write(dir.join("cgroup.kill"), "1");
    for _ in 0..LEAVE_POLLS {
        match fs::read_to_string(dir.join("cgroup.events")) {
            Ok(events) if events.lines().any(|line| line == "populated 1") => thread::sleep(POLL),
            _ => break,
        }
    }
    let _ = fs::remove_dir(dir);
}

#[cfg(test)]
#[path = "cgroup_tests.rs"]
mod cgroup_tests;
