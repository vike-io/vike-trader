//! **Each daemon's FENCE, in one table** (row 1.3 of the research-cloud plan; decision 0288 as amended 2026-12-10).
//!
//! Every daemon of a box runs as ONE Linux user, so a file's permissions cannot keep the research side out of the
//! key store or another daemon's files. So each daemon closes a fence over itself at boot: [`crate::boot`]'s last
//! step, while the process still runs one thread, after the keys it signs with were read (its own device key and
//! its hub keys, which live in `keys.db` and are read there ONCE: `crate::FenceSpec::keys`). [`rules`] is the one
//! table — one `match` arm per [`FenceDaemon`], no `_` — and `vike_sandbox::daemon_fence` applies it.
//!
//! What every arm shares: the system libraries and the DNS files to read, `/dev/null` to write, the running
//! binary's folder to read and execute. What each adds is derived from what that daemon's code opens (the row's
//! design, `cloud_r1_3_design.md` outside the repository): the settings rows, its own part of `<settings>/state`,
//! its part of the project, and the TCP ports it binds and dials, from the same settings rows it dials by.
//!
//! **`<settings>/db` (`keys.db`, `vike.db`, the nightly copies)** is the gatewayhub's, and while
//! `vike_secrets::MIRROR_TO_LEGACY` holds, also every daemon's that WRITES the store (the tradehub, the datahub):
//! a write then attaches `vike.db`, whose journal file SQLite creates in that folder, and Landlock has no "the
//! folder but not that file". The research daemons (the backtesthub, the builder, `vike-mcp`, the Telegram channel,
//! the accesshub door) never get it. [`rules`] takes the switch as a parameter so its test holds both positions.
//!
//! The strategy builder has no row: it jails ITSELF and every build it starts (decision 0273,
//! `crates/vike-strategy-builder/src/jail.rs`) once its one key read and its bind are done, a jail stricter than any row
//! here (no settings folder at all, no TCP once its one crate fetch is done).
//!
//! What a fence cannot close by ABI 4 — UDP, signals and `ptrace` between processes of one user, `/proc/<pid>` of
//! another where `/proc` is granted — is `vike_sandbox::daemon_fence`'s module doc. A fence that cannot be closed
//! (not Linux, no Landlock ABI 4, a second thread) is [`FenceState::Absent`] and the daemon runs as before, unless
//! the box's `flags.fence_required` row refuses that ([`close`]).

use std::path::{Path, PathBuf};

use vike_config::Settings;
use vike_paths::state_path::{
    INDICATORS_SUBDIR, LOCAL_USER_ID, LOGS_SUBDIR, MARKS_SUBDIR, PROJECT_BIN_DIR, PROJECT_DATA_DIR,
    PROJECT_INSTRUMENTS_DIR, PROJECT_STRATEGIES_DIR, PROJECT_TMP_DIR, PROJECT_USER_DATA_DIR,
    PROJECT_USERS_DIR, RUNS_SUBDIR, RUNTIME_MOUNTS_SUBDIR, STATE_SUBDIR, STRATEGY_BUILDS_SUBDIR,
    STRATEGY_STATE_SUBDIR, TRACE_SUBDIR,
};
use vike_sandbox::daemon_fence::{DaemonFence, TcpPorts};

/// The daemons that close a fence at boot, one [`rules`] arm each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceDaemon {
    /// `vike-backend tradehub`: signs orders through the gatewayhub. Its boot reads `keys.db` once, read-only (the
    /// deployment names it declares at step 3, fenced or not, and its hub keys when fenced); it never opens
    /// `keys.db` after its boot.
    Tradehub,
    /// `vike-backend gatewayhub`: the one daemon of venue connections and keys (decision 0164).
    Gatewayhub,
    /// `vike-backend datahub`: the market-data store and its feeds.
    Datahub,
    /// `vike-backend backtesthub --addr`: research, the cloud's face.
    Backtesthub,
    /// `vike-telegram`: the owner's control channel.
    Telegram,
    /// `vike-mcp`: the AI tools server (stdio); `trace` while its transcript goes to `<state>/agent` (its default).
    Mcp {
        /// The transcript is on and goes to its default folder.
        trace: bool,
    },
    /// `vike-backend accesshub`: the door, MCP over HTTPS for the research cloud's users (row 10.1).
    Accesshub,
}

impl FenceDaemon {
    /// Its word in `config.daemon_fence` (`vike_config::config::FENCEABLE_DAEMONS`).
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            FenceDaemon::Tradehub => "tradehub",
            FenceDaemon::Gatewayhub => "gatewayhub",
            FenceDaemon::Datahub => "datahub",
            FenceDaemon::Backtesthub => "backtesthub",
            FenceDaemon::Telegram => "telegram",
            FenceDaemon::Mcp { .. } => "mcp",
            FenceDaemon::Accesshub => "accesshub",
        }
    }
}

/// **Whether the box's `config.daemon_fence` row names `daemon`** — the rollout switch: no row fences no daemon.
#[must_use]
pub fn enabled(daemon: FenceDaemon, settings: &Settings) -> bool {
    let row = settings.config.daemon_fence.as_deref();
    row.is_some_and(|words| words.split(',').map(str::trim).any(|word| word == daemon.word()))
}

/// What a daemon the switch leaves off WOULD close ([`FenceState::Off`]): the same line a closed fence says.
#[must_use]
pub fn would_apply(
    daemon: FenceDaemon,
    settings_dir: Option<&Path>,
    settings: &Settings,
    extras: &FenceExtras,
) -> String {
    describe(daemon, &rules(daemon, settings_dir, settings, extras, vike_secrets::MIRROR_TO_LEGACY))
}

/// What only the ROOT knows: paths and ports out of its argv (`--store`, `--out-dir`, `--port`, `--addr`, `--node`)
/// or out of its own environment sweep, added to its [`rules`] arm.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FenceExtras {
    /// Read and execute.
    pub read: Vec<PathBuf>,
    /// Every right.
    pub write: Vec<PathBuf>,
    /// TCP ports to bind (ignored by an arm that governs no TCP).
    pub bind: Vec<u16>,
    /// TCP ports to connect to (likewise).
    pub connect: Vec<u16>,
}

/// What [`crate::boot`] did about the fence, which the root says once it can log ([`FenceState::report`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenceState {
    /// The root declared no fence (`crate::Fence::None`), and why.
    NotDeclared(&'static str),
    /// The box's `config.daemon_fence` row does not name this daemon: nothing was read and nothing closed; the
    /// rules it WOULD apply, for the operator to read before widening the row.
    Off(String),
    /// Closed: which daemon's, and what it lets through.
    Closed(String),
    /// Could not be closed, and why; the daemon runs unfenced (`flags.fence_required` is off).
    Absent(String),
}

impl FenceState {
    /// **Say it**, once a subscriber exists: `info` for a closed fence, `error` for an absent one, nothing when none
    /// was declared. The one other line this crate logs besides `halt`'s report (target `vike_boot::fence`).
    pub fn report(&self, bin: &str) {
        match self {
            FenceState::NotDeclared(_) => {}
            FenceState::Off(what) => tracing::info!(
                target: "vike_boot::fence",
                "{bin}: fence OFF (`config.daemon_fence` does not name this daemon); it would apply: {what}"
            ),
            FenceState::Closed(what) => {
                tracing::info!(target: "vike_boot::fence", "{bin}: fence closed: {what}");
            }
            FenceState::Absent(why) => tracing::error!(
                target: "vike_boot::fence",
                "{bin}: ⚠ fence ABSENT ({why}): this daemon reaches every file and port its Linux user reaches; \
                 `flags.fence_required = true` makes this a refusal to start"
            ),
        }
    }
}

/// What every daemon reads besides its own: the dynamic loader's cache and the system libraries (children and
/// `dlopen` included), the files a name lookup reads, the clock's zone. NOT `/etc` whole, `/home`, `/proc`.
const SYSTEM_READ: &[&str] = &[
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
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
    "/etc/gai.conf",
    "/etc/host.conf",
    "/etc/localtime",
    "/run/systemd/resolve",
    "/usr/share/zoneinfo",
    "/dev/urandom",
];

/// What every daemon writes besides its own: the null device a child's quiet stream opens.
const SYSTEM_WRITE: &[&str] = &["/dev/null"];

/// HTTPS, every outside service this workspace dials.
const HTTPS: u16 = 443;
/// A name lookup over TCP (glibc's fallback for a long answer; UDP is not governed).
const DNS: u16 = 53;
/// The strategy builder's port: `vike_strategy_builder::builder::DEFAULT_PORT`, a compiled constant its clients
/// dial (this crate cannot name that crate).
const BUILDER_PORT: u16 = 7881;

/// The port of an address row (`127.0.0.1:7879`, `[::1]:7879`, `host:7879`), or `None` when it names none.
#[must_use]
pub fn port_of(address: &str) -> Option<u16> {
    address.trim().rsplit(':').next()?.parse().ok()
}

/// The port of `row`, else of `default`.
fn port_or(row: Option<&String>, default: &str) -> Option<u16> {
    row.and_then(|a| port_of(a)).or_else(|| port_of(default))
}

/// **The table: `daemon`'s fence** over the project whose settings directory is `settings_dir`, by its `settings`,
/// plus what its root knows (`extras`). `mirror` is `vike_secrets::MIRROR_TO_LEGACY` (the module doc).
#[must_use]
pub fn rules(
    daemon: FenceDaemon,
    settings_dir: Option<&Path>,
    settings: &Settings,
    extras: &FenceExtras,
    mirror: bool,
) -> DaemonFence {
    use vike_config::config::{DEFAULT_GATEWAYHUB_ADDRESS, DEFAULT_TRADEHUB_ADDRESS};
    use vike_config::{DEFAULT_BACKTEST_ADDRESS, DEFAULT_DATAHUB_ADDRESS};
    let config = &settings.config;
    let project = settings_dir.and_then(Path::parent);
    let settings_sub = |sub: &str| settings_dir.map(|d| d.join(sub));
    let project_sub = |sub: &str| project.map(|d| d.join(sub));
    let user = |sub: &str| project.map(|d| d.join(PROJECT_USER_DATA_DIR).join(sub));
    // The local user's home (`vike_paths::state_path::user_home`): its strategies, indicators, runs and marks.
    let home = |sub: &str| project.map(|d| d.join(PROJECT_USERS_DIR).join(LOCAL_USER_ID).join(sub));
    let rows = settings_sub(vike_secrets::ROWS_DIR);
    let db = settings_sub(vike_secrets::DB_DIR);
    let state = settings_sub(STATE_SUBDIR);
    let logs = state.as_ref().map(|s| s.join(LOGS_SUBDIR));
    // The store's writers attach `vike.db` while the mirror runs, and its journal is created in `<settings>/db`.
    let writer_db = if mirror { db.clone() } else { None };
    let running = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let running_lib = running.as_deref().and_then(Path::parent).map(|root| root.join("lib"));
    // The ACTIVITY journal beside `settings/` (`vike_change_journal::ACTIVITY_DIR`, the research-cloud plan's row 11.1):
    // every hub records each write it accepts there.
    let activity = project_sub(vike_change_journal::ACTIVITY_DIR);

    let mut read: Vec<Option<PathBuf>> =
        vec![running, project_sub(PROJECT_BIN_DIR), config.log_dir.clone()];
    let mut write: Vec<Option<PathBuf>> = vec![config.log_dir.clone()];
    let (tcp, refuse_unix_sockets) = match daemon {
        FenceDaemon::Tradehub => {
            read.extend([
                home(PROJECT_STRATEGIES_DIR),
                project_sub(PROJECT_INSTRUMENTS_DIR),
                user(STRATEGY_BUILDS_SUBDIR),
                home(INDICATORS_SUBDIR),
                // The strategy child counts its threads and descriptors there before it jails itself.
                Some(PathBuf::from("/proc")),
            ]);
            write.extend([
                rows,
                writer_db,
                state,
                config.journal_dir.clone(),
                home(RUNS_SUBDIR),
                home(MARKS_SUBDIR),
                activity,
            ]);
            let connect = [
                port_or(config.gatewayhub_addr.as_ref(), DEFAULT_GATEWAYHUB_ADDRESS),
                port_or(config.datahub_addr.as_ref(), DEFAULT_DATAHUB_ADDRESS),
                Some(BUILDER_PORT),
                Some(HTTPS),
                Some(DNS),
            ];
            let bind = config.tradehub_addr.as_deref().and_then(port_of);
            (Some(ports(bind, connect)), false)
        }
        FenceDaemon::Gatewayhub => {
            // Its venue ports come from rows the operator edits and from the venue at run time (IG, FXCM, the
            // JForex child): TCP is not governed. Its `java` child reads the JRE, `/proc`, `/sys` and `/etc`.
            read.extend(["/usr", "/bin", "/etc", "/proc", "/sys"].map(|p| Some(PathBuf::from(p))));
            read.push(project_sub(PROJECT_INSTRUMENTS_DIR));
            // FXCM's `libfcshim.so` and the ForexConnect libraries it links: `<exe_dir>/../lib`, the first place
            // `vike_fxcm`'s loader looks (`crates/bridges/fxcm/src/transport/loader.rs`). Without it FXCM does not run.
            read.push(running_lib);
            write.extend([rows, db, state, Some(PathBuf::from("/tmp"))]);
            (None, false)
        }
        FenceDaemon::Datahub => {
            write.extend([
                rows,
                writer_db,
                logs,
                project_sub(PROJECT_DATA_DIR),
                project_sub(PROJECT_INSTRUMENTS_DIR),
                project_sub(PROJECT_TMP_DIR),
                config.store_root.clone(),
                activity,
            ]);
            let bind = port_or(config.datahub_bind_addr.as_ref(), DEFAULT_DATAHUB_ADDRESS);
            let connect = [
                port_or(config.gatewayhub_addr.as_ref(), DEFAULT_GATEWAYHUB_ADDRESS),
                Some(HTTPS),
                Some(DNS),
            ];
            (Some(ports(bind, connect)), true)
        }
        FenceDaemon::Backtesthub => {
            read.extend([
                rows,
                project_sub("vendor"),
                user(STRATEGY_BUILDS_SUBDIR),
                // The save guard reads the runtime mounts there (`vike_secrets::live_strategy::live_mounts_trading`);
                // without it every `local` save on a box whose live switch is on is refused `live_unread`. Their own
                // folder, not the file (the tradehub replaces the file by a rename, which a rule on the file would
                // not follow) and not `strategy-state/` (the order owners and the strategies' saved states).
                runtime_mounts_dir(settings_dir),
                // Its strategy and study children count their threads and descriptors there; the trainers read
                // the CPU layout.
                Some(PathBuf::from("/proc")),
                Some(PathBuf::from("/sys")),
            ]);
            write.extend([
                logs,
                // Every user's home (`vike_paths::state_path::user_home`): their strategies, indicators, research,
                // runs and marks, and the study scratch beside the runs (`vike_study_runner::study_dispatch`'s
                // `default_study_scratch`).
                project_sub(PROJECT_USERS_DIR),
                activity,
            ]);
            let bind = port_or(config.backtest_addr.as_ref(), DEFAULT_BACKTEST_ADDRESS);
            let connect = [
                port_or(config.datahub_addr.as_ref(), DEFAULT_DATAHUB_ADDRESS),
                Some(BUILDER_PORT),
            ];
            (Some(ports(bind, connect)), true)
        }
        FenceDaemon::Telegram => {
            read.push(rows);
            // Its update ledger sits in the state root, and its compaction renames there.
            write.push(state);
            let connect = [
                port_or(config.tradehub_addr.as_ref(), DEFAULT_TRADEHUB_ADDRESS),
                Some(HTTPS),
                Some(DNS),
            ];
            (Some(ports(None, connect)), true)
        }
        FenceDaemon::Mcp { trace } => {
            read.push(rows);
            if trace {
                write.push(state.map(|s| s.join(TRACE_SUBDIR)));
            }
            let connect = [
                config.node_addr.as_deref().and_then(port_of),
                port_or(config.datahub_addr.as_ref(), DEFAULT_DATAHUB_ADDRESS),
                port_or(config.backtest_addr.as_ref(), DEFAULT_BACKTEST_ADDRESS),
                // The tunnel's one SOCKS5 port every hub dial then goes through (decision 0342).
                config.hub_proxy.map(|proxy| proxy.port()),
            ];
            (Some(ports(None, connect)), true)
        }
        FenceDaemon::Accesshub => {
            // The face to the internet holds the least: the rows, its TLS files (read, never written), its logs and
            // its own `<state>/accesshub` (the device registrations, row 11.3); no `<settings>/db`, no other part of
            // the state root, no project, no `/proc`. Its sessions' tools reach the two research hubs only: no
            // tradehub, gatewayhub, builder, HTTPS or DNS.
            read.extend([
                rows,
                config.accesshub_tls_cert.clone(),
                config.accesshub_tls_client_ca.clone(),
            ]);
            write.extend([
                logs,
                state.as_ref().map(|s| s.join(vike_secrets::cloud_devices::DEVICES_SUBDIR)),
            ]);
            let bind = config.accesshub_addr.as_deref().and_then(port_of);
            let connect = [
                port_or(config.datahub_addr.as_ref(), DEFAULT_DATAHUB_ADDRESS),
                port_or(config.backtest_addr.as_ref(), DEFAULT_BACKTEST_ADDRESS),
            ];
            (Some(ports(bind, connect)), true)
        }
    };
    let tcp = tcp.map(|mut tcp| {
        tcp.bind.extend(&extras.bind);
        tcp.connect.extend(&extras.connect);
        tcp.bind.sort_unstable();
        tcp.bind.dedup();
        tcp.connect.sort_unstable();
        tcp.connect.dedup();
        tcp
    });
    let paths = |base: &[&str], own: Vec<Option<PathBuf>>, more: &[PathBuf]| -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = base
            .iter()
            .map(PathBuf::from)
            .chain(own.into_iter().flatten())
            .chain(more.iter().cloned())
            .collect();
        all.sort();
        all.dedup();
        all
    };
    DaemonFence {
        read: paths(SYSTEM_READ, read, &extras.read),
        write: paths(SYSTEM_WRITE, write, &extras.write),
        tcp,
        refuse_unix_sockets,
    }
}

/// The runtime mounts' folder, `<settings>/state/strategy-state/mounts` (`vike_tradehub_core::mount_topology`'s file): the one
/// part of the state root the backtesthub reads.
fn runtime_mounts_dir(settings_dir: Option<&Path>) -> Option<PathBuf> {
    settings_dir
        .map(|d| d.join(STATE_SUBDIR).join(STRATEGY_STATE_SUBDIR).join(RUNTIME_MOUNTS_SUBDIR))
}

/// The TCP half of an arm: its own port to bind (if any) and the ports it dials.
fn ports(bind: Option<u16>, connect: impl IntoIterator<Item = Option<u16>>) -> TcpPorts {
    TcpPorts { bind: bind.into_iter().collect(), connect: connect.into_iter().flatten().collect() }
}

/// **Close `daemon`'s fence**, the boot's last step: the write folders it grants that are missing are created
/// first (0700: a log folder made after the fence could not be), then `vike_sandbox::daemon_fence::apply`. When it
/// cannot be closed, `settings.flags.fence_required` decides: refuse the boot (`Err`, the root exits naming why)
/// or run without it ([`FenceState::Absent`], said by the root at `error`).
///
/// # Errors
/// [`FenceRequired`]: the fence could not be closed and the box's `flags.fence_required` row is on.
pub(crate) fn close(
    daemon: FenceDaemon,
    settings_dir: Option<&Path>,
    settings: &Settings,
    extras: &FenceExtras,
) -> Result<FenceState, FenceRequired> {
    let fence = rules(daemon, settings_dir, settings, extras, vike_secrets::MIRROR_TO_LEGACY);
    // Every write grant is a folder its daemon would create anyway (the system's `/dev/null` and `/tmp` exist): one
    // made after the fence could not be, and a missing one would be skipped from the rules. So is the backtesthub's
    // read of the runtime mounts' folder, which the tradehub makes only when it first records a mount: skipped, the
    // save guard would meet `EACCES` from then on.
    let mounts = runtime_mounts_dir(settings_dir).filter(|_| daemon == FenceDaemon::Backtesthub);
    for folder in fence.write.iter().chain(mounts.as_ref()).filter(|p| !p.exists()) {
        let _ = create_private_dir(folder);
    }
    match vike_sandbox::daemon_fence::apply(&fence) {
        Ok(()) => Ok(FenceState::Closed(describe(daemon, &fence))),
        Err(why) if settings.flags.fence_required => Err(FenceRequired { daemon, why }),
        Err(why) => Ok(FenceState::Absent(why.to_string())),
    }
}

/// **The boot's refusal under `flags.fence_required`**: which daemon's fence, and why it could not be closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FenceRequired {
    /// The daemon whose fence it was.
    pub daemon: FenceDaemon,
    /// Why it could not be closed.
    pub why: vike_sandbox::daemon_fence::FenceRefusal,
}

impl std::fmt::Display for FenceRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the {:?} fence could not be closed and flags.fence_required is on, so this daemon does not start: {}",
            self.daemon, self.why
        )
    }
}

/// A folder and its missing parents, each made 0700 on Unix.
fn create_private_dir(folder: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// One line: the daemon, its write folders, its ports.
fn describe(daemon: FenceDaemon, fence: &DaemonFence) -> String {
    let writes: Vec<String> = fence.write.iter().map(|p| p.display().to_string()).collect();
    let tcp = match &fence.tcp {
        Some(tcp) => format!("tcp bind {:?} connect {:?}", tcp.bind, tcp.connect),
        None => "tcp not governed".to_string(),
    };
    let unix = if fence.refuse_unix_sockets { ", no unix sockets" } else { "" };
    format!("{daemon:?}: writes {}; {tcp}{unix}", writes.join(", "))
}

#[cfg(test)]
#[path = "fence_tests.rs"]
mod fence_tests;
