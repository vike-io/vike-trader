//! The SANDBOX: what a jailed thread or process may read, write and reach, closed with kernel
//! mechanisms a same-user process can use without privilege (decision 0273). Two users:
//!
//! - **the strategy builder** jails itself and every build it starts to [`Grants`]
//!   ([`restrict_current_thread`], [`run_jailed`]); the cargo-specific grants stay in
//!   `crates/vike-strategy-builder/src/jail.rs`;
//! - **a strategy process** — the child a hub spawns to run its compiled strategy files (one, or each
//!   `.rs` mount of a portfolio backtest) — jails ITSELF with [`strategy_process_policy`]'s
//!   [`StrategyProcessPolicy::apply`] before it loads them (a user file can run code at load time
//!   through `.init_array`, so the jail comes first). A parent starts it with [`spawn_strategy_process`] (a live
//!   mount's), or [`spawn_backtest_process`] (a backtest's or a study's: [`BACKTEST_GLIBC_TUNABLES`]).
//!
//! A build's PROCESS TREE is bounded apart from its jail, by [`bounded`]: a deadline, an address-space and a
//! file-size cap, and the tree's end with the builder's.
//!
//! The mechanisms, each applied to the CALLING THREAD (so whatever that thread starts inherits it,
//! and no other thread is touched):
//!
//! - **Landlock** (ABI 4, Linux 6.7+): the filesystem rights, and TCP `bind`/`connect` refused.
//! - **seccomp**: what Landlock 4 does not govern. For a build, every socket (UDP, UNIX, abstract) and `io_uring`
//!   (a deny filter of those two calls). For a strategy process, an ALLOW-list: only the calls "The allow-list" below
//!   names, the rest refused.
//!
//! # The strategy process policy (a same-user process's channels, each closed by name)
//!
//! "Off the list" means seccomp answers `EPERM`: the call is not on "The allow-list" below.
//!
//! | channel | closed by |
//! |---|---|
//! | read `vike.db`, `.ssh`, `/etc/vike`, `/proc/<ppid>/mem`, any file | Landlock: READ only (no execute, no write anywhere) on each listed artifact as the INODE [`StrategyProcessPolicy::apply`] opened (never its folder, never a link's target: "The artifact grant" below), the dynamic loader's cache and the system libraries |
//! | TCP bind/connect | Landlock network rules, none granted (and `socket` is off the list) |
//! | UNIX sockets, UDP, raw sockets, `io_uring` | off the list: `socket`, `socketpair`, `io_uring_setup` |
//! | signal the hub (`kill`, `tkill`, `tgkill`, `rt_sigqueueinfo`, `rt_tgsigqueueinfo`, `pidfd_send_signal`) | listed only when the target is its own pid (argument 0), so `abort` still works; `pidfd_send_signal` off the list |
//! | read or write another process (`ptrace`, `process_vm_readv/writev`, `pidfd_getfd`, `kcmp`) | off the list |
//! | slow the hub down (`prlimit64`, `setpriority`, `ioprio_set`, `sched_setaffinity`, `sched_setscheduler`, `sched_setparam`, `sched_setattr` on another pid) | listed only when the target is itself (`0` or its pid) |
//! | the user's kernel keyrings (`keyctl`, `add_key`, `request_key`) | off the list |
//! | a signal by descriptor ownership (`fcntl` `F_SETOWN`, `F_SETOWN_EX`, `F_SETSIG`: the kernel would signal the owner, the hub or its whole process group, when its pipe turns readable) | `fcntl` listed with every command but those three |
//! | System V IPC (`shmget`, `shmat`, `shmctl`, `shmdt`, `msgget`, `msgsnd`, `msgrcv`, `msgctl`, `semget`, `semop`, `semtimedop`, `semctl`) and POSIX queues (`mq_open`, `mq_unlink`): objects any process of the same user reaches by key or id | off the list |
//! | the kernel's wider surface (`bpf`, `perf_event_open`, `userfaultfd`, `memfd_secret`, `pkey_alloc`, `name_to_handle_at`, …) and namespaces (`unshare`, `setns`) | off the list |
//! | start a program (`execve`, `execveat`) | off the list (and Landlock grants no execute) |
//! | fork (`fork`, `vfork`, `clone` without `CLONE_THREAD`) | `clone` listed only with `CLONE_THREAD`, so a fork is refused AT the `clone`; `fork`, `vfork` off the list. `clone3` answers `ENOSYS` (a filter of its own, before the list), so glibc falls back to `clone`, whose flags seccomp can read |
//! | undo its own jail (clear the parent-death signal, become dumpable again) | `prctl` listed with the options "The allow-list" names only |
//! | x32 system calls (x86_64) | off the list: an x32 number (`nr \| 0x4000_0000`) matches no listed one. An i386 call carries another audit arch, and the filter's arch check KILLS the process |
//! | outlive the hub, hog memory or descriptors | `PR_SET_PDEATHSIG(SIGKILL)`, `RLIMIT_AS` ([`LIVE_ADDRESS_SPACE_BYTES`], or the unit's cgroup), `RLIMIT_NOFILE` [`OPEN_FILES`], `no_new_privs` |
//! | leave its memory behind (a core dump) or grow a file (a `memfd`, or a stdio an operator pointed at a file) | `PR_SET_DUMPABLE(0)` (no core whatever the box's `core_pattern`), `RLIMIT_CORE` 0, `RLIMIT_FSIZE` [`OUTPUT_FILE_BYTES`] |
//! | an inherited descriptor (an already-open file bypasses Landlock) | REFUSED: [`StrategyProcessPolicy::apply`] refuses a process with any descriptor above stderr. Closing one would take `unsafe`, which this workspace forbids |
//! | the stdio a hub that SHARES memory hands it (Linux): a backtest's bulk, a live mount's shared ring | `region`'s module doc: stdout is the hub's anonymous memory file (its own pages, no path), stdin a socket connected to the hub alone. A live mount maps its ring BEFORE the jail and then gives fd 1 up, so after the jail it holds no descriptor of the file, only the mapping (`mmap`, `munmap`, `madvise`, `futex` were already allowed) |
//!
//! # The allow-list (a strategy process's system calls, MEASURED)
//!
//! [`StrategyProcessPolicy::apply`] ends with two seccomp filters, in this order:
//!
//! 1. `clone3` answers `ENOSYS`, so glibc falls back to `clone`, whose flags the list reads.
//! 2. The list. A call it names passes, with the arguments it names where it narrows them; every other call answers
//!    `EPERM`. The list ALLOWS `clone3`: where two filters each answer an errno, the kernel answers the newer one's, and
//!    the list's `EPERM` would stop every thread. It goes last because it refuses `seccomp` itself.
//!
//! **Why `EPERM`.** Not a kill: a refused call fails where it is made, and the run ends in words rather than a signal.
//! Not `EACCES`, which the deny filters answered before 2026-12-11:
//! - `EPERM` is the answer of Docker's default seccomp profile, so code that runs in containers already reads it as
//!   "this call is not here" and falls back. The `getrandom` crate's `linux_android_with_fallback` backend, for one,
//!   reads `EPERM` as "blocked by seccomp" and turns to `/dev/urandom`.
//! - Landlock answers `EACCES`, so the errno tells which layer refused.
//! - The fork refusal already answered `EPERM`.
//!
//! **The list** is `ANY_ARGUMENTS`, `ARCH_ANY_ARGUMENTS`, `PRCTL_OPTIONS`, `TCGETS` and `allow_list` in this file;
//! those are the authority. It was MEASURED on 2026-12-11 by `scripts/seccomp_measure.sh` in a the CI box lane (Linux 6.8,
//! glibc 2.39, Rust 1.100, x86_64):
//! - the suites traced 759 jailed processes: every shipped strategy file (632 `.rs`, 5 `.rhai`), the Rhai, `.rs`,
//!   portfolio, model and ONNX backtests through the pipe and the shared region, a study, and a live mount and its load;
//! - between them those processes made 39 calls: `brk`, `mmap`, `munmap`, `mprotect`, `mremap`, `madvise`, `read`,
//!   `write`, `pread64`, `pwrite64`, `lseek`, `fallocate`, `openat`, `close`, `fstat`, `statx`, `getcwd`, `dup2`,
//!   `fcntl`, `ioctl`, `rt_sigaction`, `rt_sigprocmask`, `sigaltstack`, `futex`, `sched_yield`, `sched_getaffinity`,
//!   `set_robust_list`, `rseq`, `clone3`, `clone`, `prctl`, `prlimit64`, `clock_nanosleep`, `getpid`, `gettid`,
//!   `tgkill`, `getrandom`, `exit`, `exit_group`;
//! - with these arguments: `clone` always with `CLONE_THREAD`, `fcntl` with `F_GETFD` and `F_DUPFD_CLOEXEC`, `ioctl`
//!   with `TCGETS` only, `prctl` with `PR_SET_NAME` only, `prlimit64` on itself (`0`), and `tgkill` on its own pid
//!   (an `abort`).
//!
//! The same suites, MEASURED again under the list that day, made the same 39 calls with the same errors and no `EPERM`.
//!
//! Every call the list holds beyond those comes from a path named in its comment:
//! - `rt_sigreturn`: a signal handler's return;
//! - `restart_syscall`: a sleep the kernel restarts;
//! - `clock_gettime`: the clock where the vDSO falls back to the kernel;
//! - the `prctl` reads `PR_GET_NAME`, `PR_GET_PDEATHSIG` and `PR_GET_DUMPABLE`;
//! - the argument rules the deny filters held, kept as conditional allows: signals, scheduling and limits only on
//!   itself, `fcntl` without its three owner commands.
//!
//! On aarch64, which no box runs, the list is the same names, with `dup3` where x86_64 measured `dup2`.
//!
//! **Measure it again** when what runs in the jail changes (a verb, the loader, the engine, glibc or Rust):
//! `just the CI box <branch> bash scripts/seccomp_measure.sh`. It prints every call a jailed process made, with its count
//! and the arguments the list judges, and every error those calls answered. Under the list, an `EPERM` line is a call
//! the list lacks.
//!
//! **What it costs**: the kernel skips the filters for a call whose answer is always ALLOW whatever its arguments (its
//! per-architecture action cache, Linux 5.11+), so `read`, `write`, `futex` and `mmap` cost nothing more. MEASURED on
//! the same lane before and after: `crates/vike-backend/tests/strategy_sandbox_backtest/rhai_cost.rs`'s SMA cross over
//! 100,000 bars in its child, median of 9 runs. The numbers are in decision 0281's amendment of 2026-12-11.
//!
//! The BUILD jail ([`restrict_current_thread`]) is not this list. It stays a deny filter of `socket` and
//! `io_uring_setup`, since a build runs cargo, rustc and the linker, which no list was measured for.
//!
//! # The artifact grant (what a symbolic link, or a path swapped later, cannot widen)
//!
//! [`StrategyProcessPolicy::apply`] opens [`StrategyProcessPolicy::artifact_root`] (resolved as given: an
//! operator's link ABOVE it is followed), then walks each artifact's path beneath it ONE COMPONENT AT A TIME
//! from the folder's descriptor (`openat(O_PATH | O_NOFOLLOW)`, no `..`, no root), requiring `fstat` to say a
//! DIRECTORY for each folder on the way and a REGULAR file at the end. So an artifact
//! path holding a symbolic link in ANY of its components (a link to a file, to a directory, a linked folder on
//! the way), a `..` or an absolute path that leaves the root, a directory or a device is REFUSED, naming the
//! artifact, and the whole jail with it: nothing is granted and nothing loads. ⚠ Not `openat2(RESOLVE_BENEATH |
//! RESOLVE_NO_SYMLINKS)`: systemd's `RestrictSUIDSGID=yes` (the host-mode unit's) answers EVERY `openat2`
//! `ENOSYS`, because its flags sit behind a pointer seccomp cannot read, and the strategy process inherits that
//! filter (the CI box, 2026-11-24: every live mount refused). The Landlock rule is then built
//! from THAT descriptor (`landlock::PathBeneath` over it, `ReadFile` only), never from the path, so the grant is
//! the inode opened: a path swapped afterwards (renamed over, or replaced by a link to `vike.db`) names another
//! inode, which no rule grants, and a read through it is refused. The descriptors close as their rules are
//! added (Landlock holds the inode, not the descriptor), so none outlives `apply`.
//!
//! A third user, a whole DAEMON, closes its own fence at boot: [`daemon_fence`] (row 1.3; `vike_boot::boot` applies
//! it, and a strategy process's jail then narrows it further).
//!
//! A research JOB's processes (its strategy process, the trainers its fits start) are bounded TOGETHER, apart from
//! each one's jail, by [`cgroup`]: one cgroup v2 leaf per job, where the daemon's own cgroup is delegated (row 4.3b).
//!
//! ⚠ **Where the jail cannot be applied, the caller REFUSES; it never runs unjailed.** [`probe`] says
//! why (a platform other than Linux, a kernel without Landlock ABI 4, an architecture seccomp is not
//! written for). There is no override (decision 0273). ⚠ A systemd unit whose `SystemCallFilter=`
//! lacks `@sandbox` KILLS the process at the first Landlock call (systemd 255's `@system-service`
//! does not include it): [`probe_in_child`] asks a CHILD, so only that child dies and the caller
//! refuses by name.

pub mod daemon_fence;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

pub mod bounded;
pub mod cgroup;
#[cfg(target_os = "linux")]
pub mod region;

/// The hidden argument that makes a program answer [`probe`] and exit (0: the jail can be applied;
/// 3: it cannot, the reason on stderr) — what [`probe_in_child`] re-enters it with.
pub const PROBE_ARG: &str = "--jail-probe";

/// What a hub puts FIRST after a backtest's or a study's verb to cap that strategy process's address space at its run's
/// memory cap (the research-cloud plan's row 4.3): `--address-space=<bytes>`, which the child sets as
/// [`StrategyProcessPolicy::address_space_bytes`] before it loads anything. Without it a cgroup bounds the run: its
/// job's own ([`cgroup`], where the hub has one and so passes no cap), else the unit's.
pub const ADDRESS_SPACE_ARG: &str = "--address-space=";

/// The reason [`probe_in_child`] found, kept for the process: once set, [`probe`] answers it and this
/// process makes no Landlock call at all.
static UNAVAILABLE: OnceLock<String> = OnceLock::new();

/// What a jailed thread, and everything it starts, may touch. Paths that do not exist are skipped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grants {
    /// Read and execute.
    pub read: Vec<PathBuf>,
    /// Read, execute, write, create and remove.
    pub write: Vec<PathBuf>,
    /// TCP and new sockets allowed. Only the builder's one-time crate fetch sets it
    /// (`render::prefetch`): cargo's own code over the fixed template manifest, no build script.
    pub network: bool,
}

/// Run `f` on a fresh thread jailed to `grants`, and return what it returned. Only that thread and
/// what it starts are jailed; the caller's thread is untouched.
///
/// # Errors
/// Why the jail could not be applied (`f` then never ran), or that the thread panicked.
pub fn run_jailed<T: Send>(grants: &Grants, f: impl FnOnce() -> T + Send) -> Result<T, String> {
    std::thread::scope(|s| {
        s.spawn(|| {
            restrict_current_thread(grants)?;
            Ok(f())
        })
        .join()
        .unwrap_or_else(|_| Err("the jailed build thread panicked".to_string()))
    })
}

/// Whether this box can apply the jail: `Ok` on Linux with Landlock ABI 4 and an architecture the
/// seccomp filters are written for; otherwise the reason, in words an operator acts on.
///
/// # Errors
/// The reason no jail can be applied here.
pub fn probe() -> Result<(), String> {
    if let Some(why) = UNAVAILABLE.get() {
        return Err(why.clone());
    }
    imp::probe()
}

/// [`probe`], asked of a CHILD — this program re-entered with `reentry` then [`PROBE_ARG`] — so a
/// syscall filter that KILLS on a Landlock call kills the child, not the caller. A refusal is
/// remembered for the process ([`probe`] then answers it without a syscall). The program must
/// answer [`PROBE_ARG`] by calling [`probe`] and exiting 0 or 3 (the reason on stderr).
///
/// # Errors
/// Why no jail can be applied: the child's own reason, that a signal ended it (the unit's filter),
/// or that this program's own path is unknown.
pub fn probe_in_child(reentry: &[&str]) -> Result<(), String> {
    let verdict = std::env::current_exe()
        .map_err(|e| {
            format!("this program's own path is unknown ({e}), so the jail cannot be probed")
        })
        .and_then(|program| imp::probe_in_child(&program, reentry));
    if let Err(why) = &verdict {
        let _ = UNAVAILABLE.set(why.clone());
    }
    verdict
}

/// Jail the CALLING thread to `grants`, irreversibly. Everything it starts afterwards inherits it.
///
/// # Errors
/// Why the jail could not be applied; the thread is then in an unknown state and must not go on to
/// run a build.
pub fn restrict_current_thread(grants: &Grants) -> Result<(), String> {
    imp::restrict_current_thread(grants)
}

/// `RLIMIT_AS` of a LIVE strategy process: 2 GiB of address space. A backtest's or a study's is its run's memory cap,
/// handed on its command line ([`ADDRESS_SPACE_ARG`]), because a whole run with its data lives inside; without one the
/// unit's cgroup bounds it (`address_space_bytes: None`).
pub const LIVE_ADDRESS_SPACE_BYTES: u64 = 2 << 30;

/// `RLIMIT_NOFILE` of a strategy process: its three pipes plus what the dynamic loader opens. The loader's
/// descriptors are transient (each artifact is opened, mapped and closed in turn), so the count does not grow with
/// a portfolio's artifacts. MEASURED 2026-11-23 on the CI box (`crates/vike-strategy-sandbox/tests/backtest_child.rs`):
/// one artifact and eight load under a limit of 5 alike, and the backtest verb holds 4 open once they are loaded.
pub const OPEN_FILES: u64 = 16;

/// `RLIMIT_FSIZE` of a strategy process: 16 MiB. It writes no file (Landlock grants no write), so this bounds what
/// is left: each `memfd` it makes (memory outside `RLIMIT_AS` until mapped, at most [`OPEN_FILES`] of them) and a
/// stdio pointed at a regular file. Every parent hands it pipes, which no file size limit touches.
pub const OUTPUT_FILE_BYTES: u64 = 16 << 20;

/// What a strategy process reads besides its artifacts, by path: the dynamic loader's cache and the system
/// libraries the artifact links (`libc`, `libgcc_s`, `libm`, the loader itself). NOT `/proc`, `/etc`,
/// `/dev`, `/home`, the toolchain or the project. A missing path is skipped.
const SYSTEM_LIBRARIES: &[&str] = &[
    "/lib",
    "/lib64",
    "/lib32",
    "/libx32",
    "/usr/lib",
    "/usr/lib64",
    "/usr/lib32",
    "/usr/libx32",
    "/usr/local/lib",
    "/etc/ld.so.cache",
];

/// The jail of a strategy process (this module's table). Plain data, so a caller adjusts what its
/// mode needs (a backtest sets `address_space_bytes` to `None`) before the child applies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrategyProcessPolicy {
    /// The directory the artifacts are opened beneath: the builds directory, for a backtest, a study and
    /// a live mount alike.
    pub artifact_root: PathBuf,
    /// The compiled files the process loads, each RELATIVE to [`Self::artifact_root`], read only:
    /// granted by the inode [`Self::apply`] opens, never by the path (the module doc's "The artifact grant").
    pub artifacts: Vec<PathBuf>,
    /// Read only, by path — no execute, no write, no directory outside these: the dynamic loader's
    /// cache and the system libraries.
    pub read: Vec<PathBuf>,
    /// `RLIMIT_AS`, soft and hard; `None` leaves the address space to the unit's cgroup.
    pub address_space_bytes: Option<u64>,
    /// `RLIMIT_NOFILE`, soft and hard.
    pub open_files: u64,
}

/// The live policy for a strategy process that runs the compiled `artifacts` (each relative to
/// `artifact_root`, the files the child then `dlopen`s: a live mount's one, a portfolio backtest's one per
/// `.rs` mount). Each is granted as the regular FILE [`StrategyProcessPolicy::apply`] opens beneath the root,
/// so a sibling in its folder stays unreadable; nothing else is added for a second artifact.
pub fn strategy_process_policy(
    artifact_root: &Path,
    artifacts: &[PathBuf],
) -> StrategyProcessPolicy {
    StrategyProcessPolicy {
        artifact_root: artifact_root.to_path_buf(),
        artifacts: artifacts.to_vec(),
        read: SYSTEM_LIBRARIES.iter().map(PathBuf::from).collect(),
        address_space_bytes: Some(LIVE_ADDRESS_SPACE_BYTES),
        open_files: OPEN_FILES,
    }
}

impl StrategyProcessPolicy {
    /// Jail THIS WHOLE PROCESS to the policy, irreversibly: the artifacts opened (the module doc's "The
    /// artifact grant"), `PR_SET_PDEATHSIG(SIGKILL)`, Landlock (with `no_new_privs`), `PR_SET_DUMPABLE(0)`, the
    /// rlimits, then the seccomp filters.
    ///
    /// ⚠ **Call it FIRST in the child's `main`, before the artifact loads**: before any thread
    /// starts (Landlock and seccomp bind the calling thread, so a thread already running would stay
    /// free — it is refused here) and before anything opens a descriptor (an inherited or early one
    /// is an open file Landlock no longer checks — refused here too, naming it).
    ///
    /// # Errors
    /// Why the jail could not be applied, by name: not Linux, a kernel without Landlock ABI 4, an
    /// unknown architecture, a second thread, a descriptor above stderr, an artifact that is not a regular
    /// file reached beneath the root without a symbolic link, a refused filter. An artifact's refusal comes
    /// before anything changes; any other leaves the process in an unknown state. Either way it must exit
    /// without loading the artifact.
    pub fn apply(&self) -> Result<(), String> {
        imp::apply(self)
    }
}

/// Start `program args` as a strategy process: an EMPTY environment, working directory `/`, stdin and
/// stdout piped (the protocol), stderr piped (the reason; the reader bounds what it keeps). Every
/// other descriptor Rust opens is close-on-exec, so the child starts with exactly these three; it
/// then jails itself ([`StrategyProcessPolicy::apply`]).
///
/// ⚠ **Spawn from the thread that owns the child for its whole life** (its supervisor): the kernel
/// sends `PR_SET_PDEATHSIG` when the THREAD that forked the child exits, not the process, so a child
/// started from a short-lived thread is killed when that thread ends. A parent that dies before the
/// child set it is still seen: the protocol pipe then reads end-of-file.
///
/// # Errors
/// The spawn's own (`program` missing or not executable).
pub fn spawn_strategy_process(
    program: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> std::io::Result<Child> {
    strategy_command(program, args).spawn()
}

/// glibc's malloc tunables of a strategy process that runs ONE backtest or study and exits, its whole environment
/// ([`spawn_backtest_process`]): a block under 32 MiB comes from the heap (`mmap_threshold`), and memory it frees stays
/// its own until it exits (`trim_threshold` 1 GiB, `top_pad` 64 MiB), so a run reuses pages it already touched instead
/// of faulting fresh ones. MEASURED 2026-12-18 on the latency box, two builds against each other: a 1M-bar run's child faults
/// 9–13k fewer pages (−17…−23 %, the near-empty file's Studio run −6 % CPU), a 50-point search's 136k fewer (−46 %,
/// its system time −0.6 s). ⚠ Its peak memory is HIGHER: +5–8 MiB on a 1M-bar run (+2–4 %), +35 MiB on a 16 × 1M
/// portfolio (+1.3 %), what the heap keeps of blocks under 32 MiB; the owner accepted that cost on 2026-12-19. Without
/// the threshold the rise goes, and so does half the search's gain (setting any one tunable pins glibc's dynamic
/// threshold at 128 KiB).
///
/// ⚠ **Not a setting**: a constant the PARENT writes into the child's process environment at the spawn, read by the
/// child's dynamic loader (`ld.so`) before `main` and by nothing else. No environment layer configures anything in this
/// workspace (decision 0111), and nothing a strategy does changes it. The child is not set-uid, so glibc's tunables
/// overflow of 2023 (CVE-2023-4911, a hostile value in a set-uid program) does not apply. A LIVE strategy process
/// ([`spawn_strategy_process`], or `region::spawn_strategy_process_sharing` on its shared ring) keeps glibc's defaults:
/// it lives for days, and a 1 GiB trim threshold would hold its peak that long. So only the backtest starts set it
/// ([`spawn_backtest_process`], `region::spawn_backtest_process_sharing`), never a spawn both kinds share.
pub const BACKTEST_GLIBC_TUNABLES: &str = "glibc.malloc.mmap_threshold=33554432:\
                                           glibc.malloc.trim_threshold=1073741824:\
                                           glibc.malloc.top_pad=67108864";

/// [`spawn_strategy_process`] for a strategy process that runs ONE backtest or study and exits: its environment is
/// `GLIBC_TUNABLES` = [`BACKTEST_GLIBC_TUNABLES`] and nothing else.
///
/// # Errors
/// The spawn's own (`program` missing or not executable).
pub fn spawn_backtest_process(
    program: &Path,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> std::io::Result<Child> {
    strategy_command(program, args).env("GLIBC_TUNABLES", BACKTEST_GLIBC_TUNABLES).spawn()
}

/// The command [`spawn_strategy_process`] spawns: an empty environment, `/`, three pipes.
fn strategy_command(program: &Path, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// The capacity [`widen_pipe`] asks for: 1 MiB, the default `/proc/sys/fs/pipe-max-size` (the most an
/// unprivileged process may set).
pub const WIDE_PIPE_BYTES: usize = 1 << 20;

/// Raise `pipe`'s kernel buffer from the default 64 KiB to [`WIDE_PIPE_BYTES`] (or the box's
/// `/proc/sys/fs/pipe-max-size`, if lower), so a writer streaming bulk frames to a child is not held to
/// 64 KiB a wake. The capacity is the PIPE's, so the parent's end sets it for both. Best effort: a refusal
/// (a user over `pipe-user-pages-soft`, an older kernel) keeps the default, silently. Linux only.
#[cfg(target_os = "linux")]
pub fn widen_pipe(pipe: impl std::os::fd::AsFd) {
    let max = std::fs::read_to_string("/proc/sys/fs/pipe-max-size")
        .ok()
        .and_then(|max| max.trim().parse().ok())
        .unwrap_or(WIDE_PIPE_BYTES);
    let _ = rustix::pipe::fcntl_setpipe_size(pipe, WIDE_PIPE_BYTES.min(max));
}

/// Elsewhere the pipe keeps the platform's buffer.
#[cfg(not(target_os = "linux"))]
pub fn widen_pipe<P>(_pipe: P) {}

/// Whether `child` has exited, WAITING for it when `hang`. On Linux it is NOT reaped (`waitid` with `WNOWAIT`), so its
/// `/proc` entry still answers [`cpu_ms`] until `Child::wait` reaps it: what a run's cost is read from (the
/// research-cloud plan's u26). Elsewhere it is reaped (`Child::try_wait`, `Child::wait`, whose status `Child::wait`
/// answers again).
#[cfg(target_os = "linux")]
pub fn exited(child: &mut Child, hang: bool) -> bool {
    use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
    let Some(pid) = i32::try_from(child.id()).ok().and_then(Pid::from_raw) else { return false };
    let mut options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    if !hang {
        options |= WaitIdOptions::NOHANG;
    }
    matches!(rustix::io::retry_on_intr(|| waitid(WaitId::Pid(pid), options)), Ok(Some(_)))
}

/// Elsewhere `child` is reaped when it has exited.
#[cfg(not(target_os = "linux"))]
pub fn exited(child: &mut Child, hang: bool) -> bool {
    if hang { child.wait().is_ok() } else { matches!(child.try_wait(), Ok(Some(_))) }
}

/// Process `pid`'s CPU time so far, user and system, of every thread it ran (`/proc/<pid>/stat`'s 14th and 15th
/// fields), in milliseconds. Still read once it exited, until it is reaped ([`exited`]); `None` elsewhere than Linux.
#[cfg(target_os = "linux")]
pub fn cpu_ms(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name (the 2nd field) may hold spaces and parentheses: the fields after its LAST `)` are positional,
    // the state (the 3rd) first.
    let mut ticks = stat.rsplit_once(')')?.1.split_whitespace().skip(11);
    let (user, system) = (ticks.next()?.parse::<u64>().ok()?, ticks.next()?.parse::<u64>().ok()?);
    let per_second = rustix::param::clock_ticks_per_second().max(1);
    Some(user.saturating_add(system).saturating_mul(1000) / per_second)
}

/// Elsewhere no CPU time is read.
#[cfg(not(target_os = "linux"))]
pub fn cpu_ms(_pid: u32) -> Option<u64> {
    None
}

/// The CALLING THREAD's CPU time so far, user and system (`CLOCK_THREAD_CPUTIME_ID`, a system call: the vDSO does not
/// serve it), in microseconds: what a daemon's thread spent working as a research job (the backtesthub's
/// `jobs::running_as`, the research-cloud units spec's 2.2 b). Microseconds, so the many short threads of one job are
/// summed before anything is rounded. `None` elsewhere than Linux.
#[cfg(target_os = "linux")]
pub fn thread_cpu_us() -> Option<u64> {
    let spent = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    let (secs, nanos) = (u64::try_from(spent.tv_sec).ok()?, u64::try_from(spent.tv_nsec).ok()?);
    Some(secs.saturating_mul(1_000_000).saturating_add(nanos / 1_000))
}

/// Elsewhere no thread's CPU time is read.
#[cfg(not(target_os = "linux"))]
pub fn thread_cpu_us() -> Option<u64> {
    None
}

/// Process `pid`'s peak resident memory so far (`/proc/<pid>/status`'s `VmHWM`), in bytes, while it lives: an exited
/// process holds no memory, so it answers `None`, as every platform but Linux does.
pub fn peak_rss_bytes(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kib = status.lines().find_map(|line| line.strip_prefix("VmHWM:"))?;
    let kib = kib.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()?;
    Some(kib.saturating_mul(1024))
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::BTreeMap;
    use std::os::fd::{AsFd, OwnedFd};
    use std::path::{Component, Path, PathBuf};

    use landlock::{
        ABI, Access, AccessFs, AccessNet, BitFlags, CompatLevel, Compatible, PathBeneath, Ruleset,
        RulesetAttr, RulesetCreatedAttr, RulesetError, RulesetStatus, path_beneath_rules,
    };
    use rustix::fs::{FileType, Mode, OFlags};
    use rustix::process::{DumpableBehavior, Resource, Rlimit, Signal};
    use seccompiler::{
        BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
        SeccompRule, TargetArch,
    };

    use super::{Grants, StrategyProcessPolicy};

    /// Landlock's filesystem rights plus TCP `bind`/`connect`: kernel 6.7.
    const ABI_REQUIRED: ABI = ABI::V4;

    /// The allow-list's calls taken with any arguments, by names every architecture it is written for has. Each was
    /// MEASURED (the module doc's "The allow-list") unless its comment names the path the measure did not walk.
    const ANY_ARGUMENTS: &[i64] = &[
        // Memory: the allocator, the dynamic loader, thread stacks.
        libc::SYS_brk,
        libc::SYS_mmap,
        libc::SYS_munmap,
        libc::SYS_mprotect,
        libc::SYS_mremap,
        libc::SYS_madvise,
        // Its descriptors (stdio, the shared region) and the files Landlock lets it open.
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_pread64,
        libc::SYS_pwrite64,
        libc::SYS_lseek,
        libc::SYS_fallocate,
        libc::SYS_openat,
        libc::SYS_close,
        libc::SYS_fstat,
        libc::SYS_statx,
        libc::SYS_getcwd,
        // Signals, threads and their waits.
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_sigaltstack,
        libc::SYS_futex,
        libc::SYS_sched_yield,
        libc::SYS_sched_getaffinity,
        libc::SYS_set_robust_list,
        libc::SYS_rseq,
        // Allowed here so that its own filter's `ENOSYS` answers it (`apply`).
        libc::SYS_clone3,
        libc::SYS_clock_nanosleep,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_getrandom,
        libc::SYS_exit,
        libc::SYS_exit_group,
        // Named, not measured: a signal handler's return (Rust's SIGSEGV and SIGBUS handler returns when the fault
        // is not its guard page), a sleep the kernel restarts after a stop, the clock where the vDSO falls back to
        // the kernel (a clock source it cannot read).
        libc::SYS_rt_sigreturn,
        libc::SYS_restart_syscall,
        libc::SYS_clock_gettime,
    ];

    /// The calls one architecture spells its own way. x86_64: `dup2` (MEASURED: the verb puts its output on stdout).
    #[cfg(target_arch = "x86_64")]
    const ARCH_ANY_ARGUMENTS: &[i64] = &[libc::SYS_dup2];
    /// The generic table has no `dup2`; glibc and rustix make it `dup3`.
    #[cfg(not(target_arch = "x86_64"))]
    const ARCH_ANY_ARGUMENTS: &[i64] = &[libc::SYS_dup3];

    /// The `prctl` options the allow-list takes: a thread's name (MEASURED: `PR_SET_NAME`), read back, and READING
    /// the jail's own marks. Setting the parent-death signal or the dumpable mark is not among them, so a strategy
    /// cannot undo the jail.
    const PRCTL_OPTIONS: &[i32] =
        &[libc::PR_SET_NAME, libc::PR_GET_NAME, libc::PR_GET_PDEATHSIG, libc::PR_GET_DUMPABLE];

    /// The one `ioctl` request the allow-list takes (MEASURED): `TCGETS`, whether a descriptor is a terminal
    /// (`isatty`). The asm-generic value, the same on x86_64 and aarch64.
    const TCGETS: u64 = 0x5401;

    fn kernel_lacks(e: impl std::fmt::Display) -> String {
        format!(
            "this kernel does not offer Landlock ABI 4 (Linux 6.7 or later, with `landlock` in \
             /sys/kernel/security/lsm): {e}"
        )
    }

    pub(super) fn probe() -> Result<(), String> {
        arch()?;
        Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(AccessFs::from_all(ABI_REQUIRED))
            .and_then(|r| r.handle_access(AccessNet::from_all(ABI_REQUIRED)))
            .and_then(|r| r.create())
            .map(drop)
            .map_err(kernel_lacks)
    }

    pub(super) fn probe_in_child(
        program: &std::path::Path,
        reentry: &[&str],
    ) -> Result<(), String> {
        use std::os::unix::process::ExitStatusExt;
        use std::process::{Command, Stdio};
        let out = Command::new(program)
            .args(reentry)
            .arg(super::PROBE_ARG)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("the jail probe could not start ({}): {e}", program.display()))?;
        if out.status.success() {
            return Ok(());
        }
        if let Some(signal) = out.status.signal() {
            return Err(format!(
                "this process's syscall filter refuses the Landlock calls (the probe was ended by \
                 signal {signal}); a systemd unit running the builder needs \
                 `SystemCallFilter=@sandbox`, which `vikectl` writes into the host-mode unit"
            ));
        }
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if said.is_empty() {
            format!("the jail probe exited with status {:?}", out.status.code())
        } else {
            said
        })
    }

    fn arch() -> Result<TargetArch, String> {
        TargetArch::try_from(std::env::consts::ARCH).map_err(|e| {
            format!("the socket filter is not written for {}: {e}", std::env::consts::ARCH)
        })
    }

    pub(super) fn restrict_current_thread(g: &Grants) -> Result<(), String> {
        landlock(&g.read, AccessFs::from_read(ABI_REQUIRED), &g.write, g.network, Vec::new())?;
        if g.network {
            Ok(())
        } else {
            // A DENY filter: a build runs the whole toolchain, which no list was measured for.
            install(
                [libc::SYS_socket, libc::SYS_io_uring_setup].into_iter().map(|nr| (nr, Vec::new())),
                SeccompAction::Allow,
                SeccompAction::Errno(libc::EACCES as u32),
            )
        }
    }

    /// Landlock over the calling thread: `read` paths at `read_access`, `write` paths at every right,
    /// each of `files` (regular files, [`open_artifacts`]'s) at `ReadFile` by the inode its descriptor holds,
    /// TCP refused unless `network`. Refuses a partial enforcement or a missing `no_new_privs`.
    fn landlock(
        read: &[PathBuf],
        read_access: BitFlags<AccessFs>,
        write: &[PathBuf],
        network: bool,
        files: Vec<OwnedFd>,
    ) -> Result<(), String> {
        let mut ruleset = Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(AccessFs::from_all(ABI_REQUIRED))
            .map_err(kernel_lacks)?;
        if !network {
            // Handled with no port rule: every TCP bind and connect is refused.
            ruleset =
                ruleset.handle_access(AccessNet::from_all(ABI_REQUIRED)).map_err(kernel_lacks)?;
        }
        // Each rule closes its descriptor once added: the kernel keeps the inode, not the descriptor.
        let files = files
            .into_iter()
            .map(|file| Ok::<_, RulesetError>(PathBeneath::new(file, AccessFs::ReadFile)));
        let status = ruleset
            .create()
            .and_then(|r| r.add_rules(path_beneath_rules(read, read_access)))
            .and_then(|r| r.add_rules(path_beneath_rules(write, AccessFs::from_all(ABI_REQUIRED))))
            .and_then(|r| r.add_rules(files))
            .and_then(|r| r.restrict_self())
            .map_err(|e| format!("Landlock refused the jail: {e}"))?;
        if status.ruleset != RulesetStatus::FullyEnforced || !status.no_new_privs {
            return Err(format!("Landlock enforced the jail only partly: {status:?}"));
        }
        Ok(())
    }

    /// One seccomp filter over the calling thread: each listed call whose rules match (no rule: always)
    /// answers `listed`; every other call answers `otherwise`.
    fn install(
        rules: impl IntoIterator<Item = (i64, Vec<SeccompRule>)>,
        otherwise: SeccompAction,
        listed: SeccompAction,
    ) -> Result<(), String> {
        let filter = SeccompFilter::new(
            rules.into_iter().collect::<BTreeMap<_, _>>(),
            otherwise,
            listed,
            arch()?,
        )
        .map_err(|e| format!("a seccomp filter could not be built: {e}"))?;
        let program: BpfProgram =
            filter.try_into().map_err(|e| format!("a seccomp filter did not compile: {e}"))?;
        seccompiler::apply_filter(&program)
            .map_err(|e| format!("a seccomp filter could not be applied: {e}"))
    }

    /// A rule matching when every `(argument, value)` pair compares by `op` (32-bit compare: pids, flags, commands).
    fn rule(op: &SeccompCmpOp, args: &[(u8, u64)]) -> Result<SeccompRule, String> {
        let conditions = args
            .iter()
            .map(|&(arg, value)| {
                SeccompCondition::new(arg, SeccompCmpArgLen::Dword, op.clone(), value)
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("a seccomp condition could not be built: {e}"))?;
        SeccompRule::new(conditions).map_err(|e| format!("a seccomp rule could not be built: {e}"))
    }

    pub(super) fn apply(p: &StrategyProcessPolicy) -> Result<(), String> {
        arch()?;
        only_thread()?;
        no_inherited_descriptor()?;
        // After the descriptor check (these are this process's own) and before anything changes.
        let artifacts = open_artifacts(&p.artifact_root, &p.artifacts)?;
        // Undumpable: no core of its memory whatever the box's `core_pattern` (a pipe handler ignores
        // `RLIMIT_CORE`), and no other process of the user may trace it or read its memory.
        rustix::process::set_parent_process_death_signal(Some(Signal::KILL))
            .and_then(|()| rustix::process::set_dumpable_behavior(DumpableBehavior::NotDumpable))
            .map_err(|e| {
                format!("the parent-death signal or the undumpable mark could not be set: {e}")
            })?;
        // Before the rlimits: the artifacts' descriptors stay open until their rules are added.
        landlock(&p.read, AccessFs::ReadFile | AccessFs::ReadDir, &[], false, artifacts)?;
        if let Some(bytes) = p.address_space_bytes {
            limit(Resource::As, bytes, "RLIMIT_AS")?;
        }
        limit(Resource::Nofile, p.open_files, "RLIMIT_NOFILE")?;
        limit(Resource::Core, 0, "RLIMIT_CORE")?;
        limit(Resource::Fsize, super::OUTPUT_FILE_BYTES, "RLIMIT_FSIZE")?;

        let me = u64::from(rustix::process::getpid().as_raw_nonzero().get().unsigned_abs());
        let list = allow_list(me)?;
        // `clone3` hides its flags behind a pointer seccomp cannot read: `ENOSYS` makes glibc retry with `clone`, whose
        // flags the list reads. A filter of its own, FIRST: the list refuses `seccomp` itself, and it ALLOWS `clone3`,
        // because where two filters answer an errno the kernel answers the newer one's (its `EPERM` would stop every
        // thread).
        install(
            [(libc::SYS_clone3, Vec::new())],
            SeccompAction::Allow,
            SeccompAction::Errno(libc::ENOSYS as u32),
        )?;
        install(list, SeccompAction::Errno(libc::EPERM as u32), SeccompAction::Allow)
    }

    /// The allow-list (the module doc's "The allow-list"): [`ANY_ARGUMENTS`] and [`ARCH_ANY_ARGUMENTS`] with whatever
    /// arguments, then the calls allowed only with the arguments named here. `me` is this process's pid.
    pub(super) fn allow_list(me: u64) -> Result<Vec<(i64, Vec<SeccompRule>)>, String> {
        let eq = |args: &[(u8, u64)]| rule(&SeccompCmpOp::Eq, args);
        let mut list: Vec<(i64, Vec<SeccompRule>)> =
            ANY_ARGUMENTS.iter().chain(ARCH_ANY_ARGUMENTS).map(|&nr| (nr, Vec::new())).collect();
        // A signal only to itself: argument 0 is the target pid (`kill(0)` and `kill(-1)` stay refused), so `abort`
        // still works.
        for nr in [
            libc::SYS_kill,
            libc::SYS_tkill,
            libc::SYS_tgkill,
            libc::SYS_rt_sigqueueinfo,
            libc::SYS_rt_tgsigqueueinfo,
        ] {
            list.push((nr, vec![eq(&[(0, me)])?]));
        }
        // Scheduling and limits only on itself: argument 0 is the pid, `0` meaning the caller.
        for nr in [
            libc::SYS_prlimit64,
            libc::SYS_sched_setaffinity,
            libc::SYS_sched_setscheduler,
            libc::SYS_sched_setparam,
            libc::SYS_sched_setattr,
        ] {
            list.push((nr, vec![eq(&[(0, 0)])?, eq(&[(0, me)])?]));
        }
        // `setpriority(which, who, …)`/`ioprio_set(which, who, …)`: only "this process", by 0 or pid.
        const PRIO_PROCESS: u64 = 0;
        const IOPRIO_WHO_PROCESS: u64 = 1;
        for (nr, process) in
            [(libc::SYS_setpriority, PRIO_PROCESS), (libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS)]
        {
            list.push((nr, vec![eq(&[(0, process), (1, 0)])?, eq(&[(0, process), (1, me)])?]));
        }
        // `fcntl(fd, cmd, …)`: every command but the three that make the kernel signal the descriptor's owner. The
        // asm-generic values, the same on every architecture written for.
        const F_SETOWN: u64 = 8;
        const F_SETSIG: u64 = 10;
        const F_SETOWN_EX: u64 = 15;
        let owner = [(1, F_SETOWN), (1, F_SETSIG), (1, F_SETOWN_EX)];
        list.push((libc::SYS_fcntl, vec![rule(&SeccompCmpOp::Ne, &owner)?]));
        // `clone(flags, …)`: a thread only. A fork (no `CLONE_THREAD`) is refused AT the call.
        let thread = libc::CLONE_THREAD as u64;
        list.push((libc::SYS_clone, vec![rule(&SeccompCmpOp::MaskedEq(thread), &[(0, thread)])?]));
        // `ioctl(fd, request, …)`: [`TCGETS`] only.
        list.push((libc::SYS_ioctl, vec![eq(&[(1, TCGETS)])?]));
        // `prctl(option, …)`: [`PRCTL_OPTIONS`] only, so the jail's own marks cannot be cleared.
        let options = PRCTL_OPTIONS.iter().map(|&option| eq(&[(0, option as u64)]));
        list.push((libc::SYS_prctl, options.collect::<Result<_, _>>()?));
        Ok(list)
    }

    /// Each of `artifacts` opened beneath `root` with no symbolic link followed and no way out of it (a walk,
    /// one `openat(O_PATH | O_NOFOLLOW)` per component from the folder's descriptor: every component a plain
    /// name, each folder on the way a directory), and required to be a regular file: the descriptors
    /// [`landlock`] grants by inode (the module doc's "The artifact grant", which says why not `openat2`). The
    /// first refusal is the whole jail's, naming the artifact.
    fn open_artifacts(root: &Path, artifacts: &[PathBuf]) -> Result<Vec<OwnedFd>, String> {
        let folder = rustix::fs::open(
            root,
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| {
            format!("the artifacts' folder {} could not be opened: {e}", root.display())
        })?;
        artifacts
            .iter()
            .map(|artifact| {
                let refused = |why: String| {
                    format!(
                        "the artifact {} under {} is refused: {why}",
                        artifact.display(),
                        root.display()
                    )
                };
                let names = artifact
                    .components()
                    .filter(|c| *c != Component::CurDir)
                    .map(|c| match c {
                        Component::Normal(name) => Ok(name),
                        _ => Err(refused(
                            "its path leaves that folder (a `..`, a root or a prefix)".to_string(),
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut at: Option<OwnedFd> = None;
                for (step, name) in names.iter().enumerate() {
                    let last = step + 1 == names.len();
                    let beneath = at.as_ref().map_or(folder.as_fd(), AsFd::as_fd);
                    // `O_NOFOLLOW` with `O_PATH` opens a link ITSELF, so `fstat` below names it.
                    let next = rustix::fs::openat(
                        beneath,
                        *name,
                        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                        Mode::empty(),
                    )
                    .map_err(|e| {
                        refused(format!(
                            "`{}` could not be opened inside that folder ({e})",
                            name.display()
                        ))
                    })?;
                    let (wanted, noun) = if last {
                        (FileType::RegularFile, "regular file")
                    } else {
                        (FileType::Directory, "folder")
                    };
                    let kind = rustix::fs::fstat(&next).map(|s| FileType::from_raw_mode(s.st_mode));
                    match kind {
                        Ok(kind) if kind == wanted => at = Some(next),
                        Ok(kind) => {
                            return Err(refused(format!(
                                "`{}` is a {kind:?}, not a {noun}",
                                name.display()
                            )));
                        }
                        Err(e) => {
                            return Err(refused(format!(
                                "the kind of `{}` could not be read ({e})",
                                name.display()
                            )));
                        }
                    }
                }
                at.ok_or_else(|| refused("it names no file".to_string()))
            })
            .collect()
    }

    fn limit(resource: Resource, value: u64, name: &str) -> Result<(), String> {
        rustix::process::setrlimit(resource, Rlimit { current: Some(value), maximum: Some(value) })
            .map_err(|e| format!("{name} could not be set to {value}: {e}"))
    }

    /// Refused unless this process runs ONE thread: the jail binds the calling thread only.
    fn only_thread() -> Result<(), String> {
        let threads = std::fs::read_dir("/proc/self/task")
            .map_err(|e| format!("this process's threads could not be counted (/proc): {e}"))?
            .count();
        if threads == 1 {
            Ok(())
        } else {
            Err(format!(
                "the strategy process policy must be applied before any thread starts, and this \
                 process runs {threads}: the others would stay outside the jail"
            ))
        }
    }

    /// Refused when a descriptor above stderr is open: an open file is one Landlock no longer checks.
    fn no_inherited_descriptor() -> Result<(), String> {
        let listed: Vec<String> = std::fs::read_dir("/proc/self/fd")
            .map_err(|e| format!("this process's descriptors could not be listed (/proc): {e}"))?
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        // The listing's own descriptor is closed by now, so whatever still resolves is open.
        let open: Vec<String> = listed
            .into_iter()
            .filter(|n| n.parse::<u32>().is_ok_and(|fd| fd > 2))
            .filter_map(|n| {
                let target = std::fs::read_link(format!("/proc/self/fd/{n}")).ok()?;
                Some(format!("{n} ({})", target.display()))
            })
            .collect();
        if open.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "a strategy process starts with stdin, stdout and stderr only, and this one holds \
                 descriptor(s) {}: the spawning process leaked them (one not close-on-exec)",
                open.join(", ")
            ))
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::{Grants, StrategyProcessPolicy};

    const NOT_LINUX: &str =
        "the jail is Linux's Landlock and seccomp, and this platform is not Linux";

    pub(super) fn probe() -> Result<(), String> {
        Err(NOT_LINUX.to_string())
    }

    pub(super) fn probe_in_child(_: &std::path::Path, _: &[&str]) -> Result<(), String> {
        Err(NOT_LINUX.to_string())
    }

    pub(super) fn restrict_current_thread(_: &Grants) -> Result<(), String> {
        Err(NOT_LINUX.to_string())
    }

    pub(super) fn apply(_: &StrategyProcessPolicy) -> Result<(), String> {
        Err(NOT_LINUX.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strategy_policy_reads_the_artifact_and_the_system_libraries_only() {
        let root = Path::new("/srv/p/user_data/strategy-builds");
        let artifact = PathBuf::from("sdk-1/0123abcd/cd.so");
        let p = strategy_process_policy(root, std::slice::from_ref(&artifact));
        assert_eq!((p.artifact_root.as_path(), p.artifacts.as_slice()), (root, &[artifact][..]));
        for secret in
            ["/srv/p/settings", "/srv/p/user_data", "/home", "/etc/vike", "/proc", "/dev", "/tmp"]
        {
            assert!(
                !p.read.iter().any(|g| Path::new(secret).starts_with(g)),
                "the strategy policy shows {secret}"
            );
        }
        assert_eq!(p.address_space_bytes, Some(LIVE_ADDRESS_SPACE_BYTES));
        assert_eq!(p.open_files, OPEN_FILES);
    }

    /// A portfolio's artifacts are each granted as itself, and a second artifact adds nothing else: the artifacts
    /// are exactly those named, in order, and the read list is the system libraries a one-artifact policy reads.
    #[test]
    fn several_artifacts_add_themselves_and_nothing_else() {
        let artifacts: Vec<PathBuf> = ["a", "b", "c"]
            .iter()
            .map(|s| PathBuf::from(format!("sdk-1/0123abcd/{s}.so")))
            .collect();
        let p = strategy_process_policy(Path::new("/b"), &artifacts);
        let one = strategy_process_policy(Path::new("/b"), &artifacts[..1]);
        assert_eq!(p.artifacts, artifacts);
        assert_eq!(p.read, one.read, "the same system libraries, nothing new");
        assert_eq!(
            (p.address_space_bytes, p.open_files),
            (one.address_space_bytes, one.open_files)
        );
    }

    /// A run's cost is read off its child (u26): its peak memory while it lives, its CPU time once it exited and
    /// before its reap ([`exited`] leaves it unreaped), and nothing of either once it is reaped.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_childs_cost_is_read_after_its_exit_and_before_its_reap() {
        let busy = "i=0; while [ $i -lt 300000 ]; do i=$((i+1)); done";
        let mut child = Command::new("/bin/sh").args(["-c", busy]).spawn().expect("a shell");
        let pid = child.id();
        assert!(peak_rss_bytes(pid).is_some_and(|bytes| bytes > 0), "a live child's peak");
        assert!(exited(&mut child, true), "it exits");
        assert!(Path::new(&format!("/proc/{pid}")).exists(), "and is not reaped yet");
        assert_eq!(peak_rss_bytes(pid), None, "an exited process holds no memory");
        let cpu = cpu_ms(pid).expect("an exited child's CPU time, before its reap");
        assert!(cpu > 0, "a busy loop costs CPU: {cpu} ms");
        assert!(child.wait().expect("the reap").success(), "and the reap still has its status");
    }

    /// The allow-list builds, and names each call ONCE: the filter is a map by number, so a call listed twice would be
    /// judged by one of its entries only. `clone3` is on it (its own filter's `ENOSYS` must win, and the list's `EPERM`
    /// would win over it); what the jail exists to refuse is not.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_allow_list_names_each_call_once_and_none_it_refuses() {
        let list = imp::allow_list(4242).expect("the allow-list builds");
        let mut numbers: Vec<i64> = list.iter().map(|(nr, _)| *nr).collect();
        let listed = numbers.len();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), listed, "a call is listed twice");
        assert!(numbers.contains(&libc::SYS_clone3), "clone3 must reach its ENOSYS filter");
        for refused in [
            libc::SYS_socket,
            libc::SYS_socketpair,
            libc::SYS_io_uring_setup,
            libc::SYS_execve,
            libc::SYS_execveat,
            libc::SYS_ptrace,
            libc::SYS_process_vm_readv,
            libc::SYS_pidfd_send_signal,
            libc::SYS_seccomp,
            libc::SYS_bpf,
            libc::SYS_unshare,
            libc::SYS_keyctl,
        ] {
            assert!(!numbers.contains(&refused), "system call {refused} is on the allow-list");
        }
    }
}
