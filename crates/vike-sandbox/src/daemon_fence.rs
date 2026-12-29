//! **A DAEMON's fence** (row 1.3 of the research-cloud plan; decision 0288 as amended 2026-12-10): what a whole
//! long-running process may read, write, execute and reach once its boot is done. Every daemon runs as ONE Linux user,
//! so a file's permissions cannot keep one daemon out of another's files; this does, with the same kernel mechanisms
//! a same-user process can use without privilege as the strategy process's jail (decision 0273), which a strategy
//! process still applies INSIDE its parent's fence (a fence is inherited and can only narrow).
//!
//! `vike_boot::boot` closes it ONCE, last, while the process runs ONE thread ([`apply`] refuses otherwise: Landlock and
//! seccomp bind the calling thread and what it starts, and a thread already running would stay outside). The rules
//! are `vike_boot::fence`'s table, one row per daemon; this module only applies them.
//!
//! - **Landlock ABI 4** (Linux 6.7+): read-and-execute under [`DaemonFence::read`], every right under
//!   [`DaemonFence::write`], nothing anywhere else; with [`DaemonFence::tcp`], TCP `bind` and `connect` only on the
//!   listed PORTS (ABI 4 knows no address). Without it TCP is not governed (the gatewayhub's venue ports come from rows
//!   and from the venue at run time).
//! - **seccomp**, with [`DaemonFence::refuse_unix_sockets`]: `socket(AF_UNIX, …)` answers `EACCES`, and so does every
//!   x32 call (they share the 64-bit audit arch, so a rule by number would not see them). Landlock 4 does not govern a
//!   UNIX socket's connect: without this a research daemon could reach `<state>/gatewayhub.sock`.
//! - **Checked first**: one thread, and no descriptor above stderr open on a path outside the grants (an open file is
//!   one Landlock no longer checks: a `keys.db` read at boot and not closed would stay readable).
//!
//! What it does not close, by design of ABI 4: UDP (DNS rides it), signals and `ptrace` between processes of the same
//! user, and `/proc/<pid>` of another of them where `/proc` is granted. Linux only: elsewhere [`apply`] refuses by
//! name ([`FenceRefusal::NotLinux`]) and the caller says the fence is absent.

use std::fmt;
use std::path::{Path, PathBuf};

/// The TCP ports a fenced process may use: `bind` its own, `connect` the ones it dials. Port `0` in `bind` allows an
/// ephemeral bind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TcpPorts {
    /// The ports it may bind.
    pub bind: Vec<u16>,
    /// The ports it may connect to.
    pub connect: Vec<u16>,
}

/// One daemon's fence. Paths that do not exist when it closes are skipped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DaemonFence {
    /// Read and execute (a file, or a directory and everything under it).
    pub read: Vec<PathBuf>,
    /// Every right: read, write, create, remove, rename, execute.
    pub write: Vec<PathBuf>,
    /// TCP by port, or `None`: TCP not governed.
    pub tcp: Option<TcpPorts>,
    /// `socket(AF_UNIX, …)` refused.
    pub refuse_unix_sockets: bool,
}

impl DaemonFence {
    /// Whether `path` lies under a grant, read or write (by its components, so `/a/bc` is not under `/a/b`).
    #[must_use]
    pub fn covers(&self, path: &Path) -> bool {
        self.read.iter().chain(&self.write).any(|grant| path.starts_with(grant))
    }

    /// Whether `path` lies under a WRITE grant.
    #[must_use]
    pub fn covers_write(&self, path: &Path) -> bool {
        self.write.iter().any(|grant| path.starts_with(grant))
    }
}

/// **Why a fence could not be closed**, one variant per cause, each with the kernel's or the platform's own words
/// where it has some. Its `Display` is the line the boot logs (or refuses with, under `flags.fence_required`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenceRefusal {
    /// The platform is not Linux.
    NotLinux,
    /// The socket filter is not written for this architecture: its name and the filter crate's words.
    Architecture(String),
    /// The kernel offers no Landlock ABI 4: the Landlock crate's words.
    KernelLacks(String),
    /// `/proc/self` could not be read to count the threads or the descriptors: the reason.
    ProcUnreadable(String),
    /// More than one thread runs: how many.
    Threads(usize),
    /// Descriptors open on paths outside the grants: `<fd> (<path>)` each.
    OpenDescriptors(Vec<String>),
    /// Landlock refused the ruleset: its words.
    Landlock(String),
    /// Landlock enforced it only partly: its status.
    PartlyEnforced(String),
    /// The socket filter could not be built or applied: its words.
    SocketFilter(String),
}

impl fmt::Display for FenceRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FenceRefusal::NotLinux => f.write_str(
                "the fence is Linux's Landlock and seccomp, and this platform is not Linux",
            ),
            FenceRefusal::Architecture(why) => {
                write!(f, "the fence's socket filter is not written for this architecture: {why}")
            }
            FenceRefusal::KernelLacks(why) => write!(
                f,
                "this kernel does not offer Landlock ABI 4 (Linux 6.7 or later, with `landlock` in \
                 /sys/kernel/security/lsm): {why}"
            ),
            FenceRefusal::ProcUnreadable(why) => {
                write!(
                    f,
                    "this process's threads and descriptors could not be listed (/proc): {why}"
                )
            }
            FenceRefusal::Threads(n) => write!(
                f,
                "the fence closes before any thread starts, and this process runs {n} threads: the others \
                 would stay outside it"
            ),
            FenceRefusal::OpenDescriptors(open) => write!(
                f,
                "descriptor(s) {} are open on paths the fence does not grant, and an open file is one it \
                 cannot close",
                open.join(", ")
            ),
            FenceRefusal::Landlock(why) => write!(f, "Landlock refused the fence: {why}"),
            FenceRefusal::PartlyEnforced(status) => {
                write!(f, "Landlock enforced the fence only partly: {status}")
            }
            FenceRefusal::SocketFilter(why) => write!(f, "the fence's socket filter failed: {why}"),
        }
    }
}

/// **Close `fence` over this whole process, irreversibly** — Landlock (with `no_new_privs`), then the seccomp filter.
///
/// # Errors
/// Why it could not be closed ([`FenceRefusal`]). A refusal before Landlock leaves the process untouched; one after it
/// leaves Landlock closed and the filter not.
pub fn apply(fence: &DaemonFence) -> Result<(), FenceRefusal> {
    imp::apply(fence)
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::BTreeMap;
    use std::path::Path;

    use landlock::{
        ABI, Access, AccessFs, AccessNet, CompatLevel, Compatible, NetPort, Ruleset, RulesetAttr,
        RulesetCreatedAttr, RulesetError, RulesetStatus, path_beneath_rules,
    };
    use seccompiler::{
        BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter,
        SeccompRule, TargetArch,
    };

    use super::{DaemonFence, FenceRefusal};

    /// Landlock's filesystem rights plus TCP `bind`/`connect`: kernel 6.7.
    const ABI_REQUIRED: ABI = ABI::V4;

    pub(super) fn apply(fence: &DaemonFence) -> Result<(), FenceRefusal> {
        let arch = TargetArch::try_from(std::env::consts::ARCH).map_err(|e| {
            FenceRefusal::Architecture(std::env::consts::ARCH.to_string() + ": " + &e.to_string())
        })?;
        one_thread()?;
        no_descriptor_outside(fence)?;
        landlock(fence)?;
        if fence.refuse_unix_sockets {
            refuse_unix_sockets(arch)?;
        }
        Ok(())
    }

    fn landlock(fence: &DaemonFence) -> Result<(), FenceRefusal> {
        let kernel_lacks = |e: RulesetError| FenceRefusal::KernelLacks(e.to_string());
        let mut ruleset = Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(AccessFs::from_all(ABI_REQUIRED))
            .map_err(kernel_lacks)?;
        if fence.tcp.is_some() {
            ruleset =
                ruleset.handle_access(AccessNet::from_all(ABI_REQUIRED)).map_err(kernel_lacks)?;
        }
        let existing = |paths: &[std::path::PathBuf]| -> Vec<std::path::PathBuf> {
            paths.iter().filter(|p| p.exists()).cloned().collect()
        };
        let (read, write) = (existing(&fence.read), existing(&fence.write));
        let ports: Vec<(u16, AccessNet)> = fence
            .tcp
            .iter()
            .flat_map(|tcp| {
                tcp.bind
                    .iter()
                    .map(|p| (*p, AccessNet::BindTcp))
                    .chain(tcp.connect.iter().map(|p| (*p, AccessNet::ConnectTcp)))
            })
            .collect();
        let status = ruleset
            .create()
            .and_then(|r| r.add_rules(path_beneath_rules(&read, AccessFs::from_read(ABI_REQUIRED))))
            .and_then(|r| r.add_rules(path_beneath_rules(&write, AccessFs::from_all(ABI_REQUIRED))))
            .and_then(|r| {
                r.add_rules(
                    ports
                        .into_iter()
                        .map(|(port, access)| Ok::<_, RulesetError>(NetPort::new(port, access))),
                )
            })
            .and_then(|r| r.restrict_self())
            .map_err(|e| FenceRefusal::Landlock(e.to_string()))?;
        if status.ruleset != RulesetStatus::FullyEnforced || !status.no_new_privs {
            let status = format!("{status:?}");
            return Err(FenceRefusal::PartlyEnforced(status));
        }
        Ok(())
    }

    /// `socket(AF_UNIX, …)` answers `EACCES`; every other call is untouched. Then every x32 call answers `EACCES`
    /// (x86_64 only): they carry the 64-bit audit arch, so the rule by number above would not see them.
    fn refuse_unix_sockets(arch: TargetArch) -> Result<(), FenceRefusal> {
        let failed = |e: &dyn std::fmt::Display| FenceRefusal::SocketFilter(e.to_string());
        let unix = SeccompCondition::new(
            0,
            SeccompCmpArgLen::Dword,
            SeccompCmpOp::Eq,
            libc::AF_UNIX as u64,
        )
        .and_then(|c| SeccompRule::new(vec![c]))
        .map_err(|e| failed(&e))?;
        let filter = SeccompFilter::new(
            BTreeMap::from([(libc::SYS_socket, vec![unix])]),
            SeccompAction::Allow,
            SeccompAction::Errno(libc::EACCES as u32),
            arch,
        )
        .map_err(|e| failed(&e))?;
        let program: BpfProgram = filter.try_into().map_err(|e| failed(&e))?;
        seccompiler::apply_filter(&program).map_err(|e| failed(&e))?;
        refuse_x32()
    }

    /// x86_64 only: refuse every x32 call (`nr | 0x4000_0000`), which a filter by number does not see.
    fn refuse_x32() -> Result<(), FenceRefusal> {
        #[cfg(target_arch = "x86_64")]
        {
            use seccompiler::sock_filter;
            const LD_W_ABS: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
            const JEQ_K: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
            const JGE_K: u16 = 0x35; // BPF_JMP | BPF_JGE | BPF_K
            const RET_K: u16 = 0x06; // BPF_RET | BPF_K
            const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
            const X32_SYSCALL_BIT: u32 = 0x4000_0000;
            let at = |code, jt, jf, k| sock_filter { code, jt, jf, k };
            let program: BpfProgram = vec![
                at(LD_W_ABS, 0, 0, 4), // seccomp_data.arch
                at(JEQ_K, 0, 3, AUDIT_ARCH_X86_64),
                at(LD_W_ABS, 0, 0, 0), // seccomp_data.nr
                at(JGE_K, 0, 1, X32_SYSCALL_BIT),
                at(RET_K, 0, 0, libc::SECCOMP_RET_ERRNO | libc::EACCES as u32),
                at(RET_K, 0, 0, libc::SECCOMP_RET_ALLOW),
            ];
            seccompiler::apply_filter(&program)
                .map_err(|e| FenceRefusal::SocketFilter(e.to_string()))?;
        }
        Ok(())
    }

    /// Refused unless this process runs ONE thread: the fence binds the calling thread and what it starts.
    fn one_thread() -> Result<(), FenceRefusal> {
        let threads = std::fs::read_dir("/proc/self/task")
            .map_err(|e| FenceRefusal::ProcUnreadable(e.to_string()))?
            .count();
        if threads == 1 { Ok(()) } else { Err(FenceRefusal::Threads(threads)) }
    }

    /// Refused when a descriptor above stderr is open on an existing path the fence does not grant: an open file is
    /// one Landlock no longer checks.
    fn no_descriptor_outside(fence: &DaemonFence) -> Result<(), FenceRefusal> {
        let listed: Vec<String> = std::fs::read_dir("/proc/self/fd")
            .map_err(|e| FenceRefusal::ProcUnreadable(e.to_string()))?
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect();
        // The listing's own descriptor is closed by now, so whatever still resolves is open.
        let outside: Vec<String> = listed
            .into_iter()
            .filter(|n| n.parse::<u32>().is_ok_and(|fd| fd > 2))
            .filter_map(|n| {
                let target = std::fs::read_link(format!("/proc/self/fd/{n}")).ok()?;
                let named = target.is_absolute() && target.exists();
                (named && !fence.covers(Path::new(&target)))
                    .then(|| format!("{n} ({})", target.display()))
            })
            .collect();
        if outside.is_empty() { Ok(()) } else { Err(FenceRefusal::OpenDescriptors(outside)) }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::{DaemonFence, FenceRefusal};

    pub(super) fn apply(_: &DaemonFence) -> Result<(), FenceRefusal> {
        Err(FenceRefusal::NotLinux)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_covers_its_own_tree_and_nothing_beside_it() {
        let fence = DaemonFence {
            read: vec![PathBuf::from("/p/settings/rows")],
            write: vec![PathBuf::from("/p/settings/state/logs")],
            ..DaemonFence::default()
        };
        assert!(fence.covers(Path::new("/p/settings/rows/settings.db")));
        assert!(fence.covers(Path::new("/p/settings/state/logs/vike.log")));
        assert!(!fence.covers(Path::new("/p/settings/db/keys.db")));
        assert!(!fence.covers(Path::new("/p/settings/rowsx")), "by component, not by prefix text");
        assert!(fence.covers_write(Path::new("/p/settings/state/logs/a")));
        assert!(!fence.covers_write(Path::new("/p/settings/rows/settings.db")));
    }

    #[test]
    fn a_refusal_says_its_cause_in_words_an_operator_acts_on() {
        assert!(FenceRefusal::Threads(3).to_string().contains("runs 3 threads"));
        assert!(FenceRefusal::NotLinux.to_string().contains("not Linux"));
        assert!(FenceRefusal::KernelLacks("v3".into()).to_string().contains("ABI 4"));
    }
}
