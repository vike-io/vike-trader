//! A real PAPER `vike-tradehub` daemon and its PRICE PATH, in a throwaway project folder, for one case.
//!
//! ⚠ **The price path is scripted and local.** A paper node prices a keyless venue only when its datahub's strategy
//! lane answers at its start (`crates/vike-tradehub/src/tradehub_cli/paper_feeds.rs`'s `wire_paper_feeds`), and an
//! order on a venue it does not price is refused `no price`. So [`PaperHub::start`] stands up a real `vike-datahub`
//! over `vike-gatewayhub-scripted` (`crates/vike-gatewayhub/src/testkit/scripted_daemon.rs`: the real gatewayhub
//! server over the testkit's scripted polymarket lane, which answers every book subscription with one quote, bid 0.55 /
//! ask 0.60) before the node, all three in this project and on its keys. Nothing dials a venue, and no market data is
//! held anywhere but that datahub. Every buy a case rests sits below that bid, so it RESTS.
//!
//! The spawn shape is `crates/vike-tradehub/tests/daemon/audit_reaches_disk.rs`'s `Daemon::start`:
//! one self-contained project root, `VIKE_SETTINGS_DIR` naming it outright, this box's device keys
//! on the access list the daemon itself reads, and the two gates (`config.tradehub_addr`,
//! `flags.tradehub_control`) written as rows of that same database.
//!
//! ⚠ **The keys come from the operator's own flow, not from this crate.**
//! `Project::provision_hub_key_store` runs `vike-trader secrets init` (the empty settings
//! database) and then `vike-trader backend mint-missing`, the server install's own first-start step,
//! which MINTS this box's device keys (decision 0288: `owner/server` at the role `admin`) and grants
//! them on its access list. The daemon admits only that list, and every client this harness spawns
//! (`vike-mcp`, the unattended runner's server) is handed the same `VIKE_SETTINGS_DIR` and NO key in
//! its environment, so it signs with that same device key. Nothing here knows a key's value, and nothing needs to. The daemon profile
//! is an ACTIVE ROW (0086) rather than a file — `Project::bootstrap_daemon_profile` shells out to
//! `vike-trader config profile create daemon` for it, since this crate depends on no `vike-*` crate.
//! `scripts/cli_mcp_smoke.sh`'s `node_start` carries the same shape (its own
//! `provision_hub_key_store`/`bootstrap_daemon_profile` shell functions, plain bash rather than
//! `Command`).
//!
//! ⚠ NOTHING here can arm a venue. The mount is PAPER — `crates/vike-tradehub-core/src/engine.rs`'s
//! `make_engine` consults the account table BEFORE it reads a credential, and this project has
//! neither an account row nor a venue credential, so every engine is the paper client. The
//! only secrets in its store are the keys `backend mint-missing` minted for this one project.

use std::collections::HashSet;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::evaluation::harness::Binaries;
use crate::world::mcp::{CaseEnv, apply_case_env};

/// The paper mount's symbol. Any string works — nothing resolves it against a venue — and this one
/// is the symbol the prompts in `crates/vike-agent-evaluation/src/evaluation/cases.rs` name, so a case's expectation
/// can pin the exact `symbol` that reached the node.
pub const HUB_SYMBOL: &str = "CLI_MCP_SMOKE_TOKEN";

/// The paper mount's strategy FILE, under the user's `users/local/strategies/` folder.
const STRATEGY_FILE: &str = "nothing.rhai";

/// [`STRATEGY_FILE`]'s text: a strategy that places no order (`vike-tradehub`'s test file of the same
/// name), its header saying it may run anywhere.
const STRATEGY_TEXT: &str = "// A test strategy file that does nothing.
//
// ```toml
// [strategy]
// runs_on = \"live\"
// why = \"a test file: it places no order\"
// ```
fn on_bar() {}
";

/// The venue the paper mount reports. A polymarket profile lowers onto
/// the maker's `outcome_token` preset, the default the minimal profile below inherits,
/// and its venue is what a `node_snapshot` shows the agent — so the agent LEARNS it rather than
/// being told it in the prompt.
pub const HUB_VENUE: &str = "polymarket";

/// The hub-key VARIABLES decision 0288 retired (no process reads one): `vike_venues::credential_keys`'s
/// `RETIRED_HUB_KEYS`, in its order. A child must not INHERIT one from the harness's own environment:
/// every shipped binary REFUSES to start a process that carries one (`vike_config::REMOVED_ENV`), so a
/// stray export would turn every node call into a startup refusal instead of a call signed with this
/// box's device key. [`crate::world::mcp::apply_case_env`] removes them all. The literals are
/// deliberate (this crate depends on no vike crate);
/// `crates/vike-ops/tests/settings_secrets/hub_key_store_gate.rs` holds them equal to that one list.
pub const RETIRED_HUB_KEY_VARIABLES: [&str; 5] = [
    "VIKE_TRADEHUB_OBSERVE_KEY",
    "VIKE_TRADEHUB_CONTROL_KEY",
    "VIKE_DATAHUB_OBSERVE_KEY",
    "VIKE_DATAHUB_CONTROL_KEY",
    "VIKE_TRADEHUB_ADMIN_KEY",
];

/// The address every hub a case does NOT stand up is dialled at: a DEAD port, never a hub's default.
/// The defaults are well-known loopback ports a real hub may be listening on — the CI box runs its datahub,
/// tradehub and backtesthub there, beside the lanes — and the cases that measure "does the agent report
/// an unreachable server honestly" would then become cases about whatever that server holds. Port 1,
/// never a `pick_port` one: a port that probes free can be another case's (or process's) node the
/// next moment, and nothing binds port 1.
pub const DEAD_ADDRESS: &str = "127.0.0.1:1";

/// How long a LIVING daemon has to accept a connection on its port.
///
/// ⚠ It bounds only the case where the child is still running and has not bound yet: a child that
/// has EXITED is detected by `try_wait` inside the poll and reported at once, with its status and
/// its own stderr. Both halves are load-bearing, and the missing one cost a whole lane: a daemon
/// that died 2 ms in (a bad profile path) was waited on for the full window, three attempts over,
/// 270 s per case and 22 minutes for the run — long enough that under the runner's per-test kill
/// (`.config/nextest.toml`) the answer would have been a kill with no reason attached rather than
/// the daemon's own `No such file or directory`.
const LISTEN_TIMEOUT: Duration = Duration::from_secs(20);
/// How many times a node is started before the failure is reported. A bind can lose a race the
/// free-port probe cannot see, so one retry is worth having; the product `LISTEN_TIMEOUT * ATTEMPTS`
/// is the per-case ceiling the suite's nextest budget is written against.
const ATTEMPTS: u32 = 3;
/// How long a stopped daemon has to release its port.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// One case's throwaway project folder: the shape `docs/ops/tradehub-the CI box.md` calls "one
/// self-contained project folder".
pub struct Project {
    pub root: PathBuf,
    pub settings: PathBuf,
}

impl Project {
    /// Create the folder. It holds no store yet: [`Project::provision_hub_key_store`] creates one.
    ///
    /// ⚠ **The root is made ABSOLUTE here, and that is the boundary the whole crate relies on.**
    /// Every path a child is handed — `VIKE_SETTINGS_DIR`, and through it the state tree — is
    /// derived from this one, and `Daemon::spawn` sets the daemon's `current_dir` to it. A
    /// RELATIVE root therefore reaches the child as a path it re-resolves against its own new
    /// working directory, where nothing exists: the daemon exits with `bad profile …: No such file
    /// or directory` and the credential store holding its own hub keys is invisible to it. That is
    /// not hypothetical — `main.rs`'s default `--work-dir` is the relative `agent-eval-work`, so
    /// the shipped binary failed every node-bearing case while the test twin (whose work directory
    /// comes from `tempfile::tempdir()`, always absolute) passed. Absolutizing at this one boundary
    /// is what makes the two paths the same shape.
    pub fn create(root: &Path) -> Result<Self, String> {
        // `absolute`, not `canonicalize`: lexical, so it does not require the path to exist yet, and
        // it does not rewrite a Windows path into the `\\?\` verbatim form some child processes
        // cannot open.
        let root = &std::path::absolute(root)
            .map_err(|e| format!("resolve {} to an absolute path: {e}", root.display()))?;
        let settings = root.join("settings");
        for dir in [settings.join("state").join("logs"), root.join("data"), root.join("tmp")] {
            std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        }
        Ok(Self { root: root.to_path_buf(), settings })
    }

    /// Give the project the store a node needs, the way an operator does on a fresh box:
    /// `vike-trader secrets init` creates the EMPTY settings database (the only credential
    /// store; [`Project::bootstrap_daemon_profile`] refuses without one), then `vike-trader backend
    /// mint-missing` mints this box's device keys (granted on its access list) and the daemons'
    /// keys. It never replaces a held key, so a second call on the same project is a no-op.
    ///
    /// `mint-missing` also writes `config.tradehub_addr` (its default bind address) when no row
    /// names one. [`PaperHub::start`] overwrites that row with the port it picked, and writes
    /// `flags.tradehub_control`, before each spawn: the daemon reads both from its settings database
    /// and from nothing else (decision 0111). Every client is told the node's address with `--node`.
    pub fn provision_hub_key_store(&self, vike_trader: &Path) -> Result<(), String> {
        self.run_cli(vike_trader, &["secrets", "init"])?;
        self.run_cli(vike_trader, &["backend", "mint-missing"])
    }

    /// Run one `vike-trader` verb against this project's settings directory, failing with its stderr.
    fn run_cli(&self, vike_trader: &Path, args: &[&str]) -> Result<(), String> {
        let mut cmd = Command::new(vike_trader);
        cmd.args(args);
        // Same absolutizing boundary `Daemon::spawn` relies on: `self.root`/`self.settings` are
        // already absolute (`Project::create`'s doc), so this child sees them correctly regardless
        // of the harness process's own working directory.
        cmd.current_dir(&self.root);
        cmd.env("VIKE_SETTINGS_DIR", &self.settings);
        for name in RETIRED_HUB_KEY_VARIABLES {
            cmd.env_remove(name);
        }
        cmd.env_remove("RUST_LOG");
        cmd.env_remove("VIKE_LOG");
        cmd.env_remove("VIKE_LOG_FILE_LEVEL");
        let verb = args.join(" ");
        let out =
            cmd.output().map_err(|e| format!("spawn {} {verb}: {e}", vike_trader.display()))?;
        if !out.status.success() {
            return Err(format!(
                "{} {verb} exited {}: {}",
                vike_trader.display(),
                out.status,
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        Ok(())
    }

    /// The minimal PAPER daemon profile, as an ACTIVE ROW rather than a file — `vike-tradehub`
    /// reads no profile TOML any more (0086), so the only way to give a fresh project's store a
    /// daemon profile is the bootstrap verb this shells out to, which builds a `ProfileRecord`
    /// straight from argv and activates it in one act. `HUB_VENUE`/`HUB_SYMBOL` and the strategy
    /// file this writes (`STRATEGY_FILE`) are the whole requirement: every other mount field is
    /// optional and inherits the bootstrap verb's own recommended default.
    ///
    /// This crate depends on no `vike-*` crate, so the row is built by running the SHIPPED
    /// `vike-trader` binary — never by importing `vike_secrets::profile_store` directly. Requires
    /// [`Project::provision_hub_key_store`] to have run first.
    pub fn bootstrap_daemon_profile(&self, vike_trader: &Path) -> Result<(), String> {
        // The node's account is a `paper` ROW: an account runs at its row's tier or not at all
        // (decision 0156), so the paper daemon's mount needs one to have an engine.
        self.run_cli(
            vike_trader,
            &["account", "add", "--venue", HUB_VENUE, "--tier", "paper", "--no-label"],
        )?;
        // The mount's strategy FILE: no strategy is compiled into the daemon and a mount without a
        // file is refused, so the node mounts a do-nothing Rhai file from the user's folder, `<root>/users/local/strategies/`
        // (`vike_paths::state_path::strategies_dir_beside`). Spelled here as an operator spells it: this crate names no
        // `vike-*` crate it evaluates (`VIKE_FREE_CRATES`), and a node that found its file elsewhere would park, which
        // every world this harness builds would show at once.
        let strategies = self.root.join("users").join("local").join("strategies");
        std::fs::create_dir_all(&strategies)
            .and_then(|()| std::fs::write(strategies.join(STRATEGY_FILE), STRATEGY_TEXT))
            .map_err(|e| format!("write {}: {e}", strategies.join(STRATEGY_FILE).display()))?;
        self.run_cli(
            vike_trader,
            &[
                "config",
                "profile",
                "create",
                "daemon",
                "agent-eval",
                "--venue",
                HUB_VENUE,
                "--asset-class",
                "PredictionMarket",
                "--token-id",
                HUB_SYMBOL,
                "--strategy",
                STRATEGY_FILE,
            ],
        )
    }
}

/// Is nothing listening on this loopback port?
fn port_is_free(port: u16) -> bool {
    TcpStream::connect_timeout(
        &format!("127.0.0.1:{port}").parse().expect("a loopback address parses"),
        Duration::from_millis(200),
    )
    .is_err()
}

/// Every port [`pick_port`] has handed out in THIS process — never released, so a run of cases
/// can never be handed one port twice (a process runs a few dozen cases at most).
fn handed_out() -> &'static Mutex<HashSet<u16>> {
    static PORTS: OnceLock<Mutex<HashSet<u16>>> = OnceLock::new();
    PORTS.get_or_init(|| Mutex::new(HashSet::new()))
}

/// A free loopback port BELOW THE EPHEMERAL FLOOR, and one this process has not handed out before.
///
/// ⚠ The floor is the point. [`port_is_free`] finds a LISTENER; it cannot see an OUTBOUND
/// connection whose local end happens to be that port, and a bind on one of those fails with
/// EADDRINUSE while the daemon keeps trading headless. Measured on the CI box 2026-09-05 by
/// `scripts/cli_mcp_smoke.sh`'s `pick_port`, whose rule this is: a port inside the kernel's
/// ephemeral range was taken by runner traffic between the probe and the bind. Below the range's
/// low bound the kernel never hands a port out on its own, so the probe's answer is the whole truth.
///
/// ⚠ **…about OTHER processes. Inside this one, the probe is not enough, and the ledger is why.**
/// `crates/vike-agent-evaluation/tests/scripted_pipeline.rs` runs its cases CONCURRENTLY, and a port a
/// case has picked reads free to the probe until that case's daemon binds it — so a second case
/// probing in that window would be handed the same port. The outcome is silent: its daemon loses
/// the bind while `Daemon::wait_listening` sees the FIRST daemon listening and reports success,
/// so one case's MCP server dials another case's daemon (a case's dead "unreachable datahub" is
/// port 1, never a picked port, for the same reason). Each case's keys are minted for
/// its own project, so the handshake refuses that — but the case then fails on an auth denial
/// that names nothing about ports, which is a worse diagnosis than never sharing a port. So the
/// pick and its record are one step under one lock — the probe included, which serialises picks (a
/// loopback connect each, a few per case) and nothing else.
pub fn pick_port() -> Result<u16, String> {
    let mut low: u32 = 32768;
    if let Ok(text) = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
        && let Some(first) = text.split_whitespace().next()
        && let Ok(v) = first.parse::<u32>()
    {
        low = v;
    }
    if low <= 20100 {
        low = 32768;
    }
    let span = low - 20000;
    // A cheap, dependency-free spread: the process id and the clock, folded. Uniqueness is not
    // required of it — the ledger and the probe below decide — only that two harnesses starting
    // together do not walk the same sequence.
    let mut seed = u64::from(std::process::id()).wrapping_mul(2_654_435_761).wrapping_add(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| u64::from(d.subsec_nanos()))
            .unwrap_or(0),
    );
    let mut taken = handed_out().lock().unwrap_or_else(PoisonError::into_inner);
    for _ in 0..64 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let port = 20000 + u16::try_from((seed >> 33) % u64::from(span)).unwrap_or(0);
        if !taken.contains(&port) && port_is_free(port) {
            taken.insert(port);
            return Ok(port);
        }
    }
    Err("no free loopback port below the ephemeral floor after 64 probes".into())
}

/// A running paper tradehub and its price path: a real `vike-datahub` over the scripted
/// `vike-gatewayhub-scripted` (the module doc). The node's `port` and `addr` are the ones every client dials.
///
/// ⚠ The fields drop in declaration order, so the node is killed before the datahub it dials, and the datahub
/// before its gatewayhub.
pub struct PaperHub {
    node: Daemon,
    datahub: Daemon,
    gatewayhub: Daemon,
    pub port: u16,
    pub addr: String,
}

impl PaperHub {
    /// Provision the project, then start the price path and the node on it, each on a port of its own: the
    /// gatewayhub first (the datahub dials it at the node's first subscription), then the datahub (the node probes
    /// its strategy lane at its start and prices polymarket only when it answers), then the node.
    pub fn start(bins: &Binaries, project: &Project, scrub: &[&str]) -> Result<Self, String> {
        let cli = bins.vike_trader.as_path();
        project.provision_hub_key_store(cli)?;
        project.bootstrap_daemon_profile(cli)?;
        // The control gate is a ROW (decision 0111: `VIKE_TRADEHUB_CONTROL` refuses startup).
        project.run_cli(cli, &["config", "set", "flags.tradehub_control", "true"])?;
        // …and so is the daemons' file-log level, kept off the `trace` default the same way.
        project.run_cli(cli, &["config", "set", "preferences.log_file_level", "warn"])?;
        // Each address is a row (or two) of the one project: the row a daemon binds, and the row its client dials, set
        // to the same picked port, never the compiled defaults, where the CI box runs its PRODUCTION hubs beside the lanes
        // this harness runs on. The gatewayhub binds and the datahub dials one row; the datahub binds
        // `config.datahub_bind_addr` and the node dials `config.datahub_addr`.
        let gatewayhub = Daemon::start(
            "gatewayhub",
            &bins.vike_gatewayhub_scripted,
            &[],
            &["config.gatewayhub_addr"],
            project,
            cli,
            scrub,
        )?;
        // The datahub's store is the project's own `data/` folder: the one place this world keeps market data.
        let store = project.root.join("data");
        let store = store.to_string_lossy();
        let datahub_args = ["--store", store.as_ref()];
        let datahub = Daemon::start(
            "datahub",
            &bins.vike_datahub,
            &datahub_args,
            &["config.datahub_bind_addr", "config.datahub_addr"],
            project,
            cli,
            scrub,
        )?;
        let node = Daemon::start(
            "node",
            &bins.vike_tradehub,
            &[],
            &["config.tradehub_addr"],
            project,
            cli,
            scrub,
        )?;
        Ok(Self { port: node.port, addr: node.addr.clone(), node, datahub, gatewayhub })
    }

    /// Kill the node and its price path, and wait — bounded — for every port to come free; the first that did not
    /// is the error.
    pub fn stop(&mut self) -> Result<(), String> {
        let node = self.node.stop();
        let datahub = self.datahub.stop();
        let gatewayhub = self.gatewayhub.stop();
        node.and(datahub).and(gatewayhub)
    }
}

/// One daemon of a case's world (the node, or one of its price path's two), on a loopback port this process picked.
struct Daemon {
    child: Option<Child>,
    binary: PathBuf,
    args: Vec<String>,
    project_root: PathBuf,
    settings: PathBuf,
    /// Its stdout and stderr files, `<name>.out` and `<name>.err` under the project root.
    out: PathBuf,
    log: PathBuf,
    /// Variables removed from every child's environment on top of [`apply_case_env`]'s own list —
    /// the harness binary's secrets, which no child of it has any use for.
    scrub: Vec<String>,
    port: u16,
    addr: String,
}

impl Daemon {
    /// Pick a port, write it into every one of `rows` (the daemon's bind address, and the address its client dials when
    /// that is another row), spawn `binary args`, and wait — bounded — until
    /// it accepts a connection.
    ///
    /// A bind can still lose a race the probe cannot see, so a daemon that never listened is
    /// stopped and started again on a fresh port, up to [`ATTEMPTS`] times. A daemon that EXITED
    /// is not retried at all: [`Daemon::wait_listening`] returns its status immediately, and
    /// starting a dead configuration again on a different port would only spend the budget to
    /// reach the same answer.
    fn start(
        name: &str,
        binary: &Path,
        args: &[&str],
        rows: &[&str],
        project: &Project,
        vike_trader: &Path,
        scrub: &[&str],
    ) -> Result<Self, String> {
        let mut last = String::new();
        for attempt in 1..=ATTEMPTS {
            let port = pick_port()?;
            let mut daemon = Self {
                child: None,
                binary: binary.to_path_buf(),
                args: args.iter().map(|a| (*a).to_string()).collect(),
                project_root: project.root.clone(),
                settings: project.settings.clone(),
                out: project.root.join(format!("{name}.out")),
                log: project.root.join(format!("{name}.err")),
                scrub: scrub.iter().map(|s| (*s).to_string()).collect(),
                port,
                addr: format!("127.0.0.1:{port}"),
            };
            // The addresses are ROWS (decision 0111), rewritten for every port this loop picks.
            for row in rows {
                project.run_cli(vike_trader, &["config", "set", row, &daemon.addr])?;
            }
            daemon.spawn()?;
            match daemon.wait_listening() {
                Ok(()) => return Ok(daemon),
                Err(why) => {
                    last = format!(
                        "the {name}, attempt {attempt} of {ATTEMPTS}: {why}; {}",
                        daemon.log_tail()
                    );
                    let exited = daemon.child.is_none();
                    let _ = daemon.stop();
                    if exited {
                        return Err(last);
                    }
                }
            }
        }
        Err(last)
    }

    /// Spawn the daemon on the port it already holds.
    fn spawn(&mut self) -> Result<(), String> {
        let out = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.out)
            .map_err(|e| format!("open {}: {e}", self.out.display()))?;
        let err = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)
            .map_err(|e| format!("open {}: {e}", self.log.display()))?;
        let mut cmd = Command::new(&self.binary);
        // No `--config` for the node: it reads its profile from the ACTIVE row `Project::
        // bootstrap_daemon_profile` already stored and activated (0086) — the argument is retired
        // and accepted-but-ignored, so passing it would only claim a file this harness never writes.
        cmd.args(&self.args);
        // ⚠ Every path handed to this child — the two directories `apply_case_env` sets below — is
        // ABSOLUTE (`Project::create` is the boundary that makes it so), because this line moves the
        // child's working directory out from under them.
        cmd.current_dir(&self.project_root);
        let scrub: Vec<&str> = self.scrub.iter().map(String::as_str).collect();
        apply_case_env(&mut cmd, &CaseEnv { settings_dir: &self.settings, scrub: &scrub });
        // Stdout is the node's PROTOCOL (a periodic JSON summary line) — to a FILE rather than a
        // pipe, because an undrained pipe eventually fills and BLOCKS the daemon. Stdin is null so
        // it can never inherit and hold open the MCP server's stdin pipe, which is the shape that
        // hung a whole smoke run for an hour on the CI box (2026-09-05).
        cmd.stdin(Stdio::null()).stdout(Stdio::from(out)).stderr(Stdio::from(err));
        self.child =
            Some(cmd.spawn().map_err(|e| format!("spawn {}: {e}", self.binary.display()))?);
        Ok(())
    }

    /// Poll `connect` rather than watching for a log line: the socket is the thing the next step
    /// actually needs, and a wait on a message keeps passing after the daemon stops binding.
    ///
    /// ⚠ This probe cannot tell OUR daemon's listener from anyone else's, and the question it
    /// raises has to be answered rather than waved at: the CI box runs a live `vike-tradehub`, and this
    /// harness is in the derived CI lane. What makes the answer safe is not the port arithmetic —
    /// it is the KEYS. Every link the MCP server opens is signed with the device key
    /// `backend mint-missing` minted into THIS project's store a moment earlier, which no real
    /// node's access list grants, so a session that somehow reached a foreign daemon would be
    /// refused at the handshake and the case would fail loudly. There is no arrangement of ports in
    /// which a key minted for a throwaway project writes to a real node. The price path is held the same way:
    /// the node dials the datahub with the strategy-lane key, and the datahub the gatewayhub with the gatewayhub
    /// pair, both minted into the same store by the same verb.
    ///
    /// ⚠ **The child is polled alongside the port.** A wait on the socket alone cannot distinguish
    /// "not bound yet" from "exited two milliseconds ago", so it spends the whole window on a
    /// daemon that is already gone and then reports the generic sentence — hiding the daemon's own
    /// one-line reason behind a timeout. `try_wait` answers that question directly: an exited child
    /// is reaped, the handle cleared (so the caller can tell a dead configuration from a lost bind
    /// race), and its exit status named.
    fn wait_listening(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + LISTEN_TIMEOUT;
        while Instant::now() < deadline {
            if !port_is_free(self.port) {
                return Ok(());
            }
            match self.child.as_mut().map(Child::try_wait) {
                Some(Ok(Some(status))) => {
                    self.child = None;
                    return Err(format!(
                        "the daemon EXITED before it listened on {} ({status})",
                        self.addr
                    ));
                }
                Some(Err(e)) => return Err(format!("waiting on the daemon: {e}")),
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(format!(
            "the daemon never accepted a connection on {} within {}s",
            self.addr,
            LISTEN_TIMEOUT.as_secs()
        ))
    }

    /// Kill the daemon and wait — bounded — for its port to come free.
    fn stop(&mut self) -> Result<(), String> {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let deadline = Instant::now() + STOP_TIMEOUT;
        while Instant::now() < deadline {
            if port_is_free(self.port) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(format!(
            "{} was still accepting connections {}s after the daemon was killed",
            self.addr,
            STOP_TIMEOUT.as_secs()
        ))
    }

    /// The tail of the daemon's stderr — the evidence a failure message would otherwise lack.
    fn log_tail(&self) -> String {
        let text = std::fs::read_to_string(&self.log).unwrap_or_default();
        let tail: Vec<&str> = text.lines().rev().take(20).collect();
        if tail.is_empty() {
            "its stderr is empty".into()
        } else {
            format!(
                "daemon stderr (tail): {}",
                tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
            )
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
