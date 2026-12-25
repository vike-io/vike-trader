//! A BOUNDED process tree (row 7.2 of the research-cloud plan): a program started so that it and every
//! process it starts hold an address-space cap and a file-size cap, end at a wall-clock deadline, and end
//! with the caller. The strategy builder runs each `cargo build` this way
//! (`crates/vike-strategy-builder/src/render.rs`'s `cargo_build_jailed`): cargo, every rustc, the linker.
//!
//! **How, with no `unsafe` and no `pre_exec` hook** (the workspace forbids both). [`run`] starts the
//! program through `/bin/sh` running a fixed GUARD script, as the leader of a process group of its own:
//!
//! 1. the guard waits for one line on its stdin, and meanwhile the caller sets `RLIMIT_AS` and
//!    `RLIMIT_FSIZE` on it (`prlimit`, a safe call on another process of the same user). So the limits
//!    are in place before the program runs, and every process it starts inherits them;
//! 2. the guard leaves a WATCHER in the group that reads the rest of that stdin and, at its end, kills the
//!    whole group (`kill -9 0`). The caller holds the pipe's only writing end until the tree has ended,
//!    so the caller's death (a crash, a `SIGKILL`) closes it and takes the WHOLE tree down: cargo and
//!    every rustc and linker it started. `PR_SET_PDEATHSIG` would reach cargo alone: the kernel clears it
//!    in every child a process forks;
//! 3. the guard becomes the program (`exec`).
//!
//! Past [`Limits::deadline`] the caller kills the whole group (`kill(-pgid, SIGKILL)`) and [`run`] answers
//! [`Ended::OutOfTime`]. A limit a process meets ends that process the kernel's way (an allocation that
//! fails, `SIGXFSZ`), and the program reports it as its own failure.
//!
//! **What the tree cost** (the research-cloud units spec's 2.3): its CPU, user and system, of the program and of
//! every process it reaped (cargo reaps each rustc and linker), with no `/proc` (the builder's jail grants none). The
//! program is waited for WITHOUT a reap once its output ended (`waitid` with `WNOWAIT`, as [`crate::exited`]), then
//! reaped under ONE lock of this process between two `getrusage(RUSAGE_CHILDREN)`: the kernel's count of every child
//! this process reaped, so the difference is this tree's, and the lock keeps another tree's reap (a build of another
//! work directory, at the same time) out of it. A process that left the tree unwaited (the guard's watcher) is not
//! counted. Reaps this module does not make (a `Command::output` elsewhere in the caller) take no lock: one landing in
//! the same instant would be counted too.
//!
//! ⚠ A process that leaves the group (`setsid`, `setpgid`) keeps the rlimits and leaves the deadline and
//! the caller's death behind. cargo and rustc never do, and a build runs no code of a caller's: the
//! template's manifest and build script are fixed.

use std::io;
use std::process::{Command, Output};
use std::time::Duration;

/// The bounds of one tree. Plain data: the caller states them (the builder's are
/// `crates/vike-strategy-builder/src/jail.rs`'s `BUILD_LIMITS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Wall-clock time from the start; past it the whole group is killed.
    pub deadline: Duration,
    /// `RLIMIT_AS` of every process of the tree, soft and hard (never above what this process holds).
    pub address_space_bytes: u64,
    /// `RLIMIT_FSIZE` of every process of the tree: the largest file one may write (never above what this
    /// process holds).
    pub file_size_bytes: u64,
}

/// How a bounded tree ended.
#[derive(Debug)]
pub enum Ended {
    /// The program ended by itself, a limit's own signal included: its status, stdout and stderr, and the CPU the
    /// whole tree took, user and system, in milliseconds (the module doc's "What the tree cost").
    Output { output: Output, cpu_ms: u64 },
    /// The deadline passed first, and the whole tree was killed.
    OutOfTime,
}

/// Run `cmd`'s program and arguments as a bounded tree (the module doc), and wait for it.
///
/// What is taken from `cmd`: the program, its arguments, the working directory, and the variables it SETS
/// (the environment is exactly those, as after `env_clear`: the guard unsets the ones a shell exports of its
/// own, `PWD`, `OLDPWD` and `SHLVL`, before it becomes the program). Its stdin is `/dev/null`; its stdout and
/// stderr are captured.
///
/// # Errors
/// The spawn's own (no `/bin/sh`), or a limit that could not be set (the tree is then killed before the
/// program ran). Off Linux, always (`Unsupported`).
pub fn run(cmd: &Command, limits: &Limits) -> io::Result<Ended> {
    imp::run(cmd, limits)
}

#[cfg(target_os = "linux")]
mod imp {
    use std::io::{self, Read, Write as _};
    use std::os::unix::process::CommandExt as _;
    use std::process::{Child, Command, Output, Stdio};
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::sync::{Mutex, PoisonError};

    use nix::sys::resource::{UsageWho, getrusage};
    use rustix::process::{Pid, Resource, Rlimit, Signal};

    use super::{Ended, Limits};

    /// Held for one tree's reap alone (the module doc's "What the tree cost"): two reaps never share a count.
    static REAP: Mutex<()> = Mutex::new(());

    /// The guard (the module doc's three steps). `$0` is the program and `$@` its arguments; a stdin
    /// that ends before the go line (the caller gave up) exits before anything ran. The watcher writes
    /// nowhere, so the captured stdout and stderr end with the program's own.
    pub(super) const GUARD: &str = "read -r _ || exit 125\n\
                                    exec 3<&0\n\
                                    (read -r _ <&3; kill -9 0) </dev/null >/dev/null 2>&1 &\n\
                                    unset PWD OLDPWD SHLVL\n\
                                    exec \"$0\" \"$@\" </dev/null 3<&-\n";

    pub(super) fn run(cmd: &Command, limits: &Limits) -> io::Result<Ended> {
        let mut guard = Command::new("/bin/sh");
        guard.arg("-c").arg(GUARD).arg(cmd.get_program()).args(cmd.get_args()).env_clear();
        for (key, value) in cmd.get_envs() {
            if let Some(value) = value {
                guard.env(key, value);
            }
        }
        if let Some(dir) = cmd.get_current_dir() {
            guard.current_dir(dir);
        }
        let mut child = guard
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let group = Pid::from_child(&child);
        let go = child.stdin.take();
        // Always a pipe (`Stdio::piped` above); `BrokenPipe` only names the impossible case.
        let started =
            go.ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe)).and_then(|mut go| {
                limit(group, Resource::As, limits.address_space_bytes)?;
                limit(group, Resource::Fsize, limits.file_size_bytes)?;
                go.write_all(b"go\n").map(|()| go)
            });
        let go = match started {
            Ok(go) => go,
            Err(e) => {
                let _ = rustix::process::kill_process_group(group, Signal::KILL);
                let _ = child.wait();
                return Err(e);
            }
        };
        let deadline = limits.deadline;
        let (output, late) = std::thread::scope(|s| {
            let (done, ended) = channel::<()>();
            let watch = s.spawn(move || {
                let late = matches!(ended.recv_timeout(deadline), Err(RecvTimeoutError::Timeout));
                if late {
                    let _ = rustix::process::kill_process_group(group, Signal::KILL);
                }
                late
            });
            let output = reap_measured(child);
            drop(done);
            (output, watch.join().unwrap_or(false))
        });
        // The program has ended: the pipe's end stops the guard's watcher, the group's last member.
        drop(go);
        let (output, cpu_ms) = output?;
        // A tree that finished in the instant the deadline passed is a finished one.
        Ok(if late && !output.status.success() {
            Ended::OutOfTime
        } else {
            Ended::Output { output, cpu_ms }
        })
    }

    /// `child`'s stdout and stderr read to their end (both at once, as `Child::wait_with_output` reads them, so neither
    /// pipe fills and stalls the tree), its exit waited for unreaped, then its reap under [`REAP`] between two counts
    /// of this process's reaped children: its output and the CPU its tree took, in milliseconds.
    fn reap_measured(mut child: Child) -> io::Result<(Output, u64)> {
        let (out, err) = (child.stdout.take(), child.stderr.take());
        let (stdout, stderr) = std::thread::scope(|s| {
            let err = s.spawn(move || drain(err));
            let out = drain(out);
            let err = err.join().unwrap_or_else(|_| {
                // not-a-refusal: a reader that panicked is a bug of this module, answered as its I/O failure
                Err(io::Error::other("the stderr reader panicked"))
            });
            (out, err)
        });
        crate::exited(&mut child, true);
        let _one = REAP.lock().unwrap_or_else(PoisonError::into_inner);
        let before = children_cpu_ms();
        let status = child.wait()?;
        let cpu_ms = children_cpu_ms().saturating_sub(before);
        Ok((Output { status, stdout: stdout?, stderr: stderr? }, cpu_ms))
    }

    /// Every byte of `pipe` (none for no pipe).
    fn drain(pipe: Option<impl Read>) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut bytes)?;
        }
        Ok(bytes)
    }

    /// The CPU, user and system, of every child this process has reaped (and of what each of them reaped), in
    /// milliseconds. 0 where the kernel refuses the count (it does only for a bad argument): a tree is then counted
    /// as nothing, never refused.
    fn children_cpu_ms() -> u64 {
        let ms = |t: nix::sys::time::TimeVal| {
            let secs = u64::try_from(t.tv_sec()).unwrap_or(0);
            let micros = u64::try_from(t.tv_usec()).unwrap_or(0);
            secs.saturating_mul(1000).saturating_add(micros / 1000)
        };
        getrusage(UsageWho::RUSAGE_CHILDREN)
            .map_or(0, |usage| ms(usage.user_time()).saturating_add(ms(usage.system_time())))
    }

    /// `resource` of the process `pid`, soft and hard, at `bytes` or at the hard limit THIS process holds
    /// (the child inherited it, and only privilege raises a hard limit), whichever is lower.
    fn limit(pid: Pid, resource: Resource, bytes: u64) -> io::Result<()> {
        let bytes =
            rustix::process::getrlimit(resource).maximum.map_or(bytes, |hard| hard.min(bytes));
        rustix::process::prlimit(
            Some(pid),
            resource,
            Rlimit { current: Some(bytes), maximum: Some(bytes) },
        )
        .map(drop)
        .map_err(io::Error::from)
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::io;
    use std::process::Command;

    use super::{Ended, Limits};

    /// `Unsupported`: the guard, `prlimit` and the group kill are Linux's.
    pub(super) fn run(_: &Command, _: &Limits) -> io::Result<Ended> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}
