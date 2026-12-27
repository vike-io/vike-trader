//! The backtesthub: `vike-backend backtesthub --addr`, the blocking thread-per-connection server
//! for the verbs that RUN something (and for the two roster verbs that say what it would run).
//!
//! # What this is, and why it is in THIS crate
//!
//! Ruling 7 of `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md` split one
//! served surface into two daemons. `RunBacktest`, the Studio's three verbs (retired since: the research-cloud plan's
//! row 5.4), `RunParamscanProfile`, `RunWalkforwardProfile` and `ListStrategies` left `vike-datahub` and are
//! served here; the store verbs stayed there. The owner's argument was responsibility —
//! *"за бэктест и форвард-тест отвечает крейт бэктеста"*, the BACKTEST CRATE is responsible — and
//! this file is that sentence in code: the socket that answers a backtest is opened by the crate
//! that runs one. (The crate that RUNS one is `vike-backtest`, a library; the socket is opened one
//! layer up, in `vike-backtesthub`, beside the other daemons.)
//!
//! **No engine moved.** `vike-datahub` never held one; it FORWARDED to `vike_backtest`.
//! What moved is which socket answers, which is why this file is a dispatcher and a handshake and
//! nothing else — the three profile-shaped verbs below are the same `run::run_backtest` /
//! `run_paramscan` / `run_walkforward` calls, character for character, that the data server used to
//! make.
//!
//! ⚠ **One kind of run, one server.** The profile-shaped and roster verbs are pure `vike_backtest` and are served
//! directly; `RunStudy` calls `crate::studio_run`'s runner (`run_study_local`) DIRECTLY, and every daemon serves and
//! advertises it. The Studio's three verbs (`RunSlice`/`RunParamscan`/`RunWalkforward`), which ran the Studio's own
//! spec-and-slice pipeline here, are retired (the research-cloud plan's row 5.4, the owner's "yes" of 2026-12-09): a
//! Studio sends a profile like every other client, and a frame of a retired verb is refused in words
//! (`vike_hub_protocol::plane::retired_verb`, `connection`'s loop).
//!
//! The one thing the runners need that a request does not carry is the STUDY's two directories,
//! which are the daemon's configuration and never wire fields: [`StudyDirs`].
//!
//! # Transport, handshake and posture — the SAME protocol the data daemon speaks
//!
//! Length-prefixed `serde_json` frames over blocking [`std::net`], thread-per-connection, the
//! `Hello` → `Welcome{nonce}` → `Auth` → `AuthOk` handshake, `vike_backtesthub_client::proto`'s
//! [`Scope`] rules, and `vike_datahub_client::bind`'s bind guard. Its own client since decision 0252
//! (`vike_backtesthub_client::BacktesthubClient`), its own [`Request`](vike_backtesthub_client::proto::Request),
//! the same bytes on the wire.
//!
//! ⚠ **What is SHARED, stated because the difference is the whole of the workspace's "two sides must not
//! disagree" rule.** `vike-hub-protocol`, the crate below both clients, holds which plane a verb belongs to
//! and what a wrong-plane refusal says (`vike_hub_protocol::plane`), and the keyed handshake
//! (`vike_hub_protocol::handshake`); `vike-backtesthub-client` holds which scope each of this plane's verbs
//! needs (`required_scope`) and what its name is (`request_kind`); and `vike_datahub_client::bind` says
//! whether an address may be bound (`bind_decision`). Those are the facts a second copy would eventually
//! contradict, and there is exactly one copy of each.
//!
//! The CONNECTION LIMITS — the idle read timeout, the pre-auth frame cap, the handshake deadline —
//! are SHARED too: `vike_hub_protocol::limits` holds the one definition every node daemon reads
//! (`SERVER_IDLE_READ_TIMEOUT`, `SERVER_HANDSHAKE_MAX_FRAME_LEN`, `SERVER_HANDSHAKE_DEADLINE`), and a test there pins
//! their values. They were hand-kept copies of `vike_datahub::server`'s, with no test comparing them,
//! until a third daemon had joined and the note that said "if a third daemon appears, hoist it" was
//! acted on.
//!
//! ⚠ **The NONCE is the exception, and it was not a choice.** `fresh_nonce` DID move down to
//! `vike_hub_protocol::auth` — because `crates/vike-ops/tests/architecture/clock_pin/ratchet.rs`'s
//! `no_scoped_crate_declares_an_rng_dependency` forbids THIS crate from naming an RNG at all: it is
//! one of the two sides `tests/r7_gate.rs` compares bit for bit, and randomness in the fold breaks
//! replay exactly as a wall clock does. The gate is right, and what it forced is better than what it
//! refused: one generator, two servers.
//!
//! ⚠ **This daemon COMPILES CLIENT-SUPPLIED RHAI, and that is now ITS posture rather than the data
//! server's.** Every `Run*` verb reaches a Rhai compiler — `RunBacktest`/`RunParamscanProfile`/`RunWalkforwardProfile`
//! through a profile's Rhai strategy FILE (one the same client may just have saved, a Studio's draft among them) and
//! `ProfileStrategy::build` — so every one of them is `Scope::Write`, and a key-less non-loopback bind is REFUSED
//! (`vike_datahub_client::bind`). The user INDICATORS those scripts call are the connection's user's
//! (`StudyDirs::indicators`), never a process-wide set: the note after `serve_authed` below.
//!
//! ⚠ **`required_scope` classifies by REQUEST TYPE, not by which strategy a frame names**: a profile verb can name a
//! `.rhai` file, so it structurally CAN reach the compiler whatever file one instance names, and 0064's fence (a verb
//! resolves only through crates that cannot name `vike-rhai`) is not met. A file-only path that earned
//! `VerbScope::Read` would need its OWN verb, structurally unable to name a Rhai file — the shape the named run was
//! (`docs/decisions/0064-a-named-run-carries-no-source.md`'s status: deleted).
//!
//! ⚠ `RunStudy` compiles nothing and is Control because it WRITES a run directory
//! (`docs/decisions/0064-a-named-run-carries-no-source.md`'s decision 6); every `Run*` verb is Write.
//! **The bind guard is unchanged and must stay unchanged**: this daemon
//! still holds a compiler for its Control verbs, so a key-less non-loopback bind is still refused.
//! What changed is which credential reaches which verb, not what the process can be made to do.
//!
//! Logging is at CONNECTION boundaries only (open/close/fault, plus the auth verdict), never per
//! frame.

use std::io;
use std::net::TcpListener;
#[cfg(test)]
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

#[cfg(test)]
use vike_backtesthub_client::proto::{Request, Response};
use vike_data::HistoryStore;
use vike_hub_protocol::access::{AccessEntry, AccessList};
#[cfg(doc)]
use vike_hub_protocol::auth::FEATURE_AUTH;
use vike_hub_protocol::auth::HubKeys;
#[cfg(doc)]
use vike_hub_protocol::auth::Scope;
#[cfg(test)]
use vike_hub_protocol::frame::write_frame;
use vike_hub_protocol::limits::{ConnSlot, SERVER_IDLE_READ_TIMEOUT};

// `pub`: `StudyDirs::answers_from_saved` names its `AnswersFromSaved`, which the `--addr` arm and the test servers build.
pub mod answer_from_saved;
mod connection;
// A run's estimate in CPU units (decision 0330): `PriceRun`'s answer and what a metered submit is checked by.
mod estimate;
// `pub(crate)` for the sandboxed child, which answers its one request with `dispatch::handle_request_here`.
pub(crate) mod dispatch;
// A run is a job with an id, held by no connection (decision 0078's amendment of 2026-12-10). `pub(crate)` for a run's
// sandboxed children, which read the job they run for (`jobs::running`): their caps, their stop, where their cost goes;
// for `crate::run_summary`'s reads, which ask whose a saved run is (`jobs::run_is_users`); and for `crate::backtest_cli`'s
// `--request-stdin` arm, which runs a local request as the same job.
pub(crate) mod jobs;
// `pub`: `StudyDirs::quota` names its `Quota` (the research-cloud plan's row 4.6, in CPU units since decision 0330).
pub mod quota;
// A connection's reads behind its `vike_model::DataRule` (the research cloud's row 9.1).
mod ruled_store;
// `pub(crate)` for `test_support`'s in-process answer, which a client must read as the daemon answers it.
pub(crate) mod saved_run;
// `pub`: `StudyDirs::home_budget` names its `HomeBudget`, and the refusal catalog walks its `RefusalUserWriteId`.
pub mod user_writes;
mod verbs;

use self::connection::handle_connection;

/// **The access list this server admits devices by** (decision 0288): one `access_key` row read by key id, afresh
/// at every call (`vike_secrets::access::find_access_key`), so a revoke or a role change needs no restart. A store
/// that exists and cannot be read admits nobody and says so at `error` (the store policy is
/// `AccessList::from_store`'s).
pub fn access_list(settings_dir: PathBuf) -> AccessList {
    let held_dir = settings_dir.clone();
    AccessList::from_store(
        move |key_id| {
            vike_secrets::access::find_access_key(&settings_dir, key_id).map(|row| {
                row.map(|r| AccessEntry {
                    person: r.person,
                    device: r.device,
                    role: r.role,
                    public_key: r.public_key,
                    revoked: r.revoked_ms.is_some(),
                })
            })
        },
        move || vike_secrets::access::access_list_held(&held_dir),
        |e| tracing::error!(error = %e, "backtesthub: the access list is UNREADABLE — it admits nobody"),
    )
}

/// The two directories the `RunStudy` verb needs and a request does not carry: the runs root a study
/// run is written under, and the pinned `lightgbm` trainer, when the box has one.
///
/// **One per CONNECTION** (the cloud plan's row 3.6): the daemon's own is `local`'s, and a connection whose
/// handshake named another user answers from that user's home ([`Self::for_user`]).
///
/// ⚠ **The DAEMON's configuration, and deliberately not wire fields** — both name paths on the
/// backend's box, and a client may not steer a filesystem it cannot see (`vike-trader research study`
/// refuses `--store` and `--lightgbm` by name for exactly that reason). They are resolved by the
/// rung that already walks for the daemon's settings (`crate::backtest_cli`'s `--addr` arm), never
/// by the multicall dispatcher, which `crates/vike-ops/tests/container_deploy/multicall_gate.rs`'s
/// `the_dispatcher_starts_nothing` forbids a `state_path::` call.
///
/// ⚠ An ABSENT trainer is a WORKING state, not an error: the study refuses BY NAME
/// (`vike_user_research::StudyError::NoLearner`) and a run made with no learner is a different
/// experiment rather than a failed one.
#[derive(Debug, Clone)]
pub struct StudyDirs {
    /// The connection's user's runs database (`users/<id>/runs/runs.db`, `vike_paths::state_path::RUNS_DB_FILE`): every run
    /// this daemon saves for them, and every run it reads back.
    pub runs_root: PathBuf,
    /// The pinned `lightgbm` binary, if the box has one.
    pub learner_bin: Option<PathBuf>,
    /// The network trainer `vike-ml-neural-training`, if the box has one ([`installed_neural_trainer`]): what a
    /// recipe whose `[learner]` says `kind = "neural"` fits with (decision 0292).
    pub neural_trainer_bin: Option<PathBuf>,
    /// The strategy FILES every run names: the project's `strategies/` folder, and how a `.rs` file
    /// is built in this process (a daemon builds none: it is the sandboxed child's).
    pub strategies: crate::studio_run::StrategyFiles,
    /// Whether a backtest this daemon answers leaves a run under [`Self::runs_root`] (`super::saved_run`): `true` for
    /// a serving daemon (`crate::backtest_cli`'s `--addr` arm), `false` for [`Self::working_directory`], so a test
    /// server and a sandboxed child never write a run under the working directory.
    pub save_backtest_runs: bool,
    /// The saved-run retention applied under [`Self::runs_root`] after each run this daemon saves
    /// (`config.saved_runs_per_strategy`): `None` removes nothing, the default and every test server's.
    pub run_retention: Option<vike_runs::RunRetention>,
    /// The free-space floor every write a user causes asks first (`config.optional_writes_min_free_mib`,
    /// `vike_boot::disk_floor`, through [`user_writes`]): below it a backtest is answered and NOT saved, logged at
    /// `error`, and a save, a study or a Build is refused, so no user's write fills the disk a trading node's journal
    /// shares. `None` (every test server) writes without asking.
    pub disk_floor: Option<vike_boot::disk_floor::DiskFloor>,
    /// The user's home and its byte budget (`config.user_home_budget_mib`, [`user_writes`]): a write into the home
    /// that would pass it is refused as the floor refuses. `None`, the default and an own install's: no budget.
    /// The daemon's own value is only the size [`Self::for_user`] gives each NAMED user's home: `local`'s
    /// directories never carry one.
    pub home_budget: Option<user_writes::HomeBudget>,
    /// This daemon's BUILD as its binary names it (`vike_runs::BuildStamp::git_sha`; `None`: it names none). A saved
    /// bar run's event log records it, and a rebuild of its curve by another build says so
    /// (`vike_backtest::run::equity_log::rebuild_curve`).
    pub build: Option<String>,
    /// What this daemon answers an IDENTICAL run request from its saved runs with (decision 0078's amendment of
    /// 2026-11-20, `answer_from_saved::AnswersFromSaved`: the program its sandboxed children run, hashed when it
    /// started, and its datahub). `None`: it answers nothing from a saved run and keys nothing, every test server's
    /// and the sandboxed child's; the `--addr` arm sets it (`crate::backtest_cli`'s `serving_study`).
    pub answers_from_saved: Option<answer_from_saved::AnswersFromSaved>,
    /// The strategy LIBRARY's runs root (`<project>/users/.library/runs`, `vike_paths::state_path::LIBRARY_HOME_DIR`):
    /// where the answer of a run of an UNTOUCHED library file is shared, and looked up, for every user (decision
    /// 0078's amendment of 2026-12-11, `answer_from_saved`'s module doc). Set by [`Self::for_user`] for a NAMED user
    /// alone: `local`'s is `None` (an own install shares nothing), and so is every test server's.
    pub library_runs: Option<PathBuf>,
    /// The project this daemon's walk found (the folder holding its settings), under which the strategy
    /// SDKs it serves are read (`crate::sdk_source`) and every user's home sits ([`Self::for_user`]). `None`: no
    /// project, so it serves no SDK and no user but `local`; every test server's, unless the test plants one.
    pub project_root: Option<PathBuf>,
    /// What this daemon's runs may use: how many run at once, each sandboxed child's memory, each run's deadline
    /// ([`RunLimits::of_this_box`] for a serving daemon and every test server, a test's own otherwise).
    pub limits: RunLimits,
    /// Where each JOB's processes get a cgroup of their own (`vike_sandbox::cgroup`, the research-cloud plan's row
    /// 4.3b), claimed by the `--addr` daemon at its start ([`job_cgroups_said`]). `None`, every test server's and a
    /// daemon whose cgroup is not delegated to it: each sandboxed child keeps its own caps ([`RunLimits`]' doc).
    pub job_cgroups: Option<Arc<vike_sandbox::cgroup::JobCgroups>>,
    /// The user's study folder, both tiers (`<home>/research/studies`): what `ListStudies` lists and `RunStudy`
    /// runs from (`crate::study_sandbox::studies_root` for `local`).
    pub studies_root: PathBuf,
    /// The user's own Rhai indicators (`<home>/indicators`), which every engine a request of this connection builds
    /// binds (`vike_rhai::UserIndicators`, the cloud plan's row 3.7): a serving daemon installs no process-wide set.
    pub indicators: vike_rhai::UserIndicators,
    /// The tariff table, `config.tariff_limits` (`vike_config::tariffs`), read at this daemon's start: what a
    /// connection's tariff is looked up in ([`Self::with_tariff`]). Empty, the default and an own install's: no table.
    pub tariffs: Vec<vike_config::tariffs::TariffEntry>,
    /// The connection's tariff and its user's ledger ([`quota`], [`Self::with_tariff`]): what a job's units are
    /// settled to when it ends. `None`, every connection of an own install and the daemon's own: no quota.
    pub quota: Option<quota::Quota>,
    /// What a `backtester` device's connection may not read (`config.backtester_closed_data`, the research cloud's
    /// row 9.1): its reads go through `ruled_store::under` with it (`vike_datahub_client::data_rule::connection_rule`),
    /// every other role's read everything. The default closes nothing.
    pub backtester_rule: vike_model::DataRule,
    /// The ACTIVITY journal (`<project>/activity`, the research-cloud plan's row 11.1): every accepted write of the
    /// command table is recorded there (`connection`'s `journal_accepted`). `None`, every test server's unless it plants
    /// one: nothing is recorded.
    pub activity: Option<vike_change_journal::ChangeJournal>,
    /// The summarized runs this daemon holds in memory in front of the runs they saved (`crate::run_summary`'s
    /// `HeldRuns`): ONE per daemon, every connection's directories sharing it ([`Self::for_user`] clones the `Arc`), so
    /// another daemon in the same process (a test's) holds, drops and reads only its own.
    pub held: Arc<crate::run_summary::HeldRuns>,
}

impl StudyDirs {
    /// The fallback a daemon with no project to walk to uses: the local home's `runs/runs.db` and `strategies`
    /// (`users/local/...`) under the working directory and no trainer — the same answer
    /// `crate::backtest_cli`'s `--addr` arm gives when its walk finds no project.
    pub fn working_directory() -> Self {
        let strategies = crate::studio_run::strategy_roots(None);
        Self {
            runs_root: strategies
                .mine
                .with_file_name(vike_paths::state_path::RUNS_SUBDIR)
                .join(vike_paths::state_path::RUNS_DB_FILE),
            learner_bin: None,
            neural_trainer_bin: None,
            strategies: crate::studio_run::StrategyFiles::hub(strategies),
            save_backtest_runs: false,
            run_retention: None,
            disk_floor: None,
            home_budget: None,
            build: None,
            answers_from_saved: None,
            library_runs: None,
            project_root: None,
            limits: RunLimits::of_this_box(),
            job_cgroups: None,
            studies_root: crate::study_sandbox::studies_root(),
            indicators: vike_rhai::UserIndicators::default(),
            tariffs: Vec::new(),
            quota: None,
            backtester_rule: vike_model::DataRule::default(),
            activity: None,
            held: Arc::default(),
        }
    }

    /// **This daemon's directories for the connection of `user`** (the cloud plan's row 3.6: the handshake names the
    /// user, `vike_hub_protocol::access::acting_for`): `local`'s are this daemon's own, resolved at its start; any
    /// other user's are that user's home under [`Self::project_root`] (`vike_paths::state_path::user_home`): its
    /// strategy files before the shared library, its runs and marks, its studies and its indicators, loaded now. So
    /// every command answers from the connection's user's home and none needs a user field of its own.
    ///
    /// # Errors
    /// A user with no home here (a daemon with no project, or an id that is not a plain name), in words.
    pub fn for_user(&self, user: &str) -> Result<StudyDirs, String> {
        use vike_paths::state_path::{
            LIBRARY_HOME_DIR, MARKS_SUBDIR, PROJECT_STRATEGIES_DIR, PROJECT_USERS_DIR,
            RESEARCH_SUBDIR, RUNS_DB_FILE, RUNS_SUBDIR, STUDIES_SUBDIR, user_home,
        };
        if user == vike_hub_protocol::access::LOCAL_USER_ID {
            // The box's own person is never budgeted (the owner, 2026-12-15): the row caps a NAMED user's home only.
            return Ok(StudyDirs { home_budget: None, ..self.clone() });
        }
        let root = self.project_root.as_deref();
        let home = root.and_then(|root| user_home(root, user));
        // not-a-refusal: only logged as the connection closes; the handshake admits only a name a home takes
        let home = home.ok_or_else(|| format!("no home for the user {user:?} here"))?;
        let library_runs = root.map(|root| {
            root.join(PROJECT_USERS_DIR).join(LIBRARY_HOME_DIR).join(RUNS_SUBDIR).join(RUNS_DB_FILE)
        });
        let (indicators, rejected) = vike_rhai::UserIndicators::load(&home);
        for line in rejected {
            tracing::warn!(user, "backtesthub: {line}");
        }
        let roots = vike_strategy::file::scan::StrategyRoots {
            mine: home.join(PROJECT_STRATEGIES_DIR),
            library: self.strategies.roots.library.clone(),
        };
        Ok(StudyDirs {
            runs_root: home.join(RUNS_SUBDIR).join(RUNS_DB_FILE),
            strategies: crate::studio_run::StrategyFiles { roots, ..self.strategies.clone() },
            run_retention: self.run_retention.as_ref().map(|r| vike_runs::RunRetention {
                keep_per_strategy: r.keep_per_strategy,
                marks_root: home.join(MARKS_SUBDIR),
            }),
            studies_root: home.join(RESEARCH_SUBDIR).join(STUDIES_SUBDIR),
            indicators,
            library_runs,
            // The budget is per HOME: this user's, never the daemon's own (`local`'s), which no write here lands in.
            home_budget: self.home_budget.as_ref().map(|budget| user_writes::HomeBudget {
                home: home.clone(),
                max_bytes: budget.max_bytes,
            }),
            ..self.clone()
        })
    }
}

/// **What one daemon's runs may use** (the research-cloud plan's row 4.3): the queue's width, each sandboxed child's
/// address space, each run's deadline. How the queue applies them is `backtesthub_server/jobs.rs`'s module doc.
///
/// ⚠ **A run's CORES are its sweep pool**, not a number here: each run's search runs on a rayon pool of its own,
/// `vike_backtest::search::paramscan::threads::paramscan_threads` workers (the `preferences.sweep_threads` row, else
/// `min(4, cores)`), in this process and in a sandboxed child alike (handed down in its start message). What took every
/// core was many runs at once, which [`Self::runs_at_once`] bounds.
///
/// ⚠ **Where the daemon has cgroups for its jobs** ([`StudyDirs::job_cgroups`], row 4.3b) the caps hold the JOB, every
/// process it starts together (its sandboxed children, its trainers), in its own cgroup ([`Self::leaf`]): memory
/// [`Self::child_address_space_bytes`] as `memory.max`, its sweep pool's cores as `cpu.max`, [`JOB_TASKS`] as
/// `pids.max`; a child then gets no `RLIMIT_AS` of its own. Elsewhere each child has its address space, as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunLimits {
    /// How many jobs RUN at once; the rest wait in the queue, the owner's first.
    pub runs_at_once: usize,
    /// The address space (`RLIMIT_AS`) of each sandboxed child a run starts, a `.rs` strategy file's and a research
    /// study file's (`vike_sandbox::ADDRESS_SPACE_ARG`); past it the child's allocation fails and the job answers
    /// `backtest.job.memory`. In a job's own cgroup it is the whole job's `memory.max` instead, and an out-of-memory
    /// kill there answers the same. `None` leaves it to the unit's cgroup. ⚠ An IN-PROCESS run (a `.rhai` file, a Rhai
    /// study) has no cap of its own: the unit's `MemoryMax` bounds the whole daemon, Rhai's own limits a script's values.
    pub child_address_space_bytes: Option<u64>,
    /// The wall clock a run may take from its start (its wait in the queue is not counted): past it the job is stopped
    /// as a cancel stops it (a sandboxed child killed, an in-process run at its next point, series load or window) and
    /// answers `backtest.job.deadline`.
    pub deadline: Duration,
}

/// A run's sandboxed child's address space: 8 GiB. The unit's `MemoryMax` (`deploy/vike-backtesthub.service`, 24 GiB)
/// also holds the bar and tick caches (12 GiB by default), so one runaway child fails alone before the kernel's OOM kill
/// takes the whole daemon. `RLIMIT_AS` counts address space, not memory: the binary, the threads' stacks and the
/// allocator's arenas are in it too, a few hundred MiB.
///
/// shortcut: one number for every run; lower it from the peaks the runs record (`vike_runs::RunCost`) once measured.
pub const CHILD_ADDRESS_SPACE_BYTES: u64 = 8 << 30;

/// A run's deadline: 12 hours, a guard against a run that never ends, not a quota: the last guard for every job, the
/// owner's own too (a tariff's own stop is its cap and its user's last unit, decision 0330, `jobs`' `meter`).
pub const RUN_DEADLINE: Duration = Duration::from_secs(12 * 60 * 60);

impl RunLimits {
    /// The limits of a daemon on this box: HALF its cores to the queue (the other half stays with the trading
    /// daemons and the datahub beside it), each run's sweep pool a share of them, so `cores / 2 / sweep threads` runs
    /// at once, at least one; [`CHILD_ADDRESS_SPACE_BYTES`]; [`RUN_DEADLINE`].
    pub fn of_this_box() -> Self {
        let cores = thread::available_parallelism().map_or(1, std::num::NonZero::get);
        let threads = vike_backtest::search::paramscan::threads::paramscan_threads().max(1);
        RunLimits {
            runs_at_once: (cores / 2 / threads).max(1),
            child_address_space_bytes: Some(CHILD_ADDRESS_SPACE_BYTES),
            deadline: RUN_DEADLINE,
        }
    }

    /// What ONE job's own cgroup may use (row 4.3b, this type's doc): its memory cap, its sweep pool's cores, and
    /// [`JOB_TASKS`].
    #[must_use]
    pub fn leaf(&self) -> vike_sandbox::cgroup::LeafLimits {
        vike_sandbox::cgroup::LeafLimits {
            memory_bytes: self.child_address_space_bytes,
            cores: vike_backtest::search::paramscan::threads::paramscan_threads().max(1),
            tasks: JOB_TASKS,
        }
    }
}

/// The processes and threads ONE job may hold in its own cgroup (`pids.max`, row 4.3b): a fork or thread loop stops
/// there, not at the task limit every daemon of the user shares. A run's own need is its sweep pool and its trainers'
/// threads, a few dozen.
///
/// shortcut: one number for every box; raise it if a run's trainers on a many-core box are refused a thread.
pub const JOB_TASKS: u64 = 1024;

vike_errors::error_enum! {
    /// **Which caps this daemon's jobs run under, said ONCE at its start** (the research-cloud plan's row 4.3b,
    /// [`job_cgroups_said`]). A note, never a refusal: the daemon serves either way.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteBacktesthubJobLimits with ids NoteBacktesthubJobLimitsId {
        /// Each job's processes run in a cgroup of their own under `root` ([`RunLimits::leaf`]).
        Cgroup { root: String, mib: u64, cores: usize, tasks: u64 } => "backtesthub.job_limits.cgroup":
            "each job's processes run together in a cgroup of their own under {root}: {mib} MiB of memory (0: no \
             cap), {cores} cores, {tasks} processes and threads; a cancel or a deadline ends every one of them",
        /// No cgroup for the jobs (`why`, `vike_sandbox::cgroup::Unclaimed`'s words): each sandboxed child keeps its
        /// own address-space cap and each run its sweep pool, as before.
        PerChild { why: String } => "backtesthub.job_limits.per_child":
            "no cgroup for the jobs here ({why}): each sandboxed child runs under its own address-space cap and each \
             run on its sweep pool's threads",
    }
}

/// **Say ONCE which caps the jobs run under, and keep the cgroups when there are some** (row 4.3b): `claimed` is
/// `vike_sandbox::cgroup::JobCgroups::claim`'s answer, made before the boot closed this daemon's fence over the jobs'
/// folder alone (`crate::backtest_cli`'s `run`); `limits` the daemon's. Where none could be made the daemon goes on
/// under the per-child caps: an `info` line too, since an own install run from a shell is that case at every start.
pub fn job_cgroups_said(
    claimed: Result<vike_sandbox::cgroup::JobCgroups, vike_sandbox::cgroup::Unclaimed>,
    limits: &RunLimits,
) -> Option<Arc<vike_sandbox::cgroup::JobCgroups>> {
    match claimed {
        Ok(cgroups) => {
            let leaf = limits.leaf();
            let root = cgroups.root().display().to_string();
            let mib = leaf.memory_bytes.unwrap_or(0) >> 20;
            let note = NoteBacktesthubJobLimits::Cgroup {
                root,
                mib,
                cores: leaf.cores,
                tasks: leaf.tasks,
            };
            tracing::info!("backtesthub: {}", note.rendered());
            Some(Arc::new(cgroups))
        }
        Err(why) => {
            let note = NoteBacktesthubJobLimits::PerChild { why: why.to_string() };
            tracing::info!("backtesthub: {}", note.rendered());
            None
        }
    }
}

/// The trainer's file name inside `<project>/bin/lightgbm/`.
const TRAINER_FILE: &str = if cfg!(windows) { "lightgbm.exe" } else { "lightgbm" };

/// The pinned LightGBM trainer this project has INSTALLED: `<project>/bin/lightgbm/lightgbm`, the
/// project `settings_dir` (an already-resolved `<project>/settings`, never a fresh walk) sits in, or
/// `None` when the box has none.
///
/// That is where the release puts it: the `lightgbm` and `lightgbm.PROVENANCE` assets land as
/// `bin/lightgbm/lightgbm` and `bin/lightgbm/PROVENANCE` (`deploy/docker/vikectl`'s `RUNTIME_TOOLS`,
/// `scripts/fetch_release_tools.sh`'s `TOOL_TABLE`), and `vike_ml_training::train::cli::LightGbmCli::new`
/// refuses a binary with no `PROVENANCE`, so a found binary is still CHECKED before it fits anything.
/// The ONE spelling of the trainer's place: the daemon's [`StudyDirs::learner_bin`] and `vike-study`
/// with no `--lightgbm` both call it, so the two doors cannot disagree about which trainer a box has.
pub fn installed_trainer(settings_dir: Option<&Path>) -> Option<PathBuf> {
    installed_tool(settings_dir, "lightgbm", TRAINER_FILE)
}

/// The network trainer's file name inside `<project>/bin/vike-ml-neural-training/`.
const NEURAL_TRAINER_FILE: &str =
    if cfg!(windows) { "vike-ml-neural-training.exe" } else { "vike-ml-neural-training" };

/// The network trainer this project has INSTALLED: `<project>/bin/vike-ml-neural-training/vike-ml-neural-training`
/// beside the same settings directory as [`installed_trainer`], or `None`. The release ships it beside
/// LightGBM, and the host DRIVES it outside the study's jail (`vike_ml_training::NeuralLearner`), so
/// `burn` is in no binary that trades and no study build (decision 0292). The ONE spelling of its
/// place, for the daemon's [`StudyDirs::neural_trainer_bin`] and for `vike-study`.
pub fn installed_neural_trainer(settings_dir: Option<&Path>) -> Option<PathBuf> {
    installed_tool(settings_dir, "vike-ml-neural-training", NEURAL_TRAINER_FILE)
}

/// `<project>/bin/<folder>/<file>` when that is a file, beside `settings_dir`.
fn installed_tool(settings_dir: Option<&Path>, folder: &str, file: &str) -> Option<PathBuf> {
    let bin = vike_paths::state_path::bin_dir_beside(settings_dir)?;
    Some(bin.join(folder).join(file)).filter(|p| p.is_file())
}

/// How a `data.explain` plan names the store on THIS route.
///
/// ⚠ It names no address and no rung, and that is the honest answer rather than a gap. This process
/// was handed an already-open `Arc<dyn HistoryStore + Send + Sync>` by [`serve`]'s caller, so it cannot say which datahub
/// is behind it. The operator asking "which store answered" has a real place to look, which the
/// sentence names: the address the daemon printed at startup.
///
/// ⚠ It named the daemon's own `--store` / `VIKE_HIST_STORE` as the authority until 2026-09-25. That
/// stopped being true the day the local READ door closed (decision 0084): the daemon refuses
/// `--store` and reads every byte of history from a datahub, so the old sentence sent the operator to
/// a flag that is refused and a variable nothing on this route reads.
const REMOTE_STORE_LABEL: &str = "the datahub this backtesthub reads history from (its \
     `config.datahub_addr`, printed at its startup — this process was handed an open handle and names \
     no address)";

/// How many connections this server handles at once. Beyond it a connection is accepted by the
/// kernel and immediately DROPPED: no frame written, no thread spawned.
///
/// Each connection owns a THREAD for its lifetime (a run holds it for as long as the run takes), so
/// without a cap anyone who can reach the socket spawns threads until the process runs out of them.
/// 64 is the value `crates/vike-tradehub/src/server.rs`'s `MAX_CONNECTIONS` argues for and
/// `crates/vike-datahub/src/server/limits.rs`'s adopts: the real population is a desktop or two plus a
/// CLI. It bounds THREADS, not authorization: a stranger holds a slot until its handshake deadline.
pub const MAX_CONNECTIONS: usize = 64;

// The tradehub `confirm.rs` idiom: a RANGE, so "the bound was removed" and "the cap refuses every
// connection" both fail to compile.
const _: () = assert!(
    MAX_CONNECTIONS > 0 && MAX_CONNECTIONS <= 4096,
    "MAX_CONNECTIONS must stay a POSITIVE, bounded number of connection threads"
);

/// Accept connections forever, handling each on its own thread over the shared `store`. No keys —
/// every connection is unauthenticated, which is the ordinary developer configuration behind the
/// loopback bind guard — and the study directories are [`StudyDirs::working_directory`].
pub fn serve(listener: TcpListener, store: Arc<dyn HistoryStore + Send + Sync>) -> io::Result<()> {
    serve_authed(listener, store, StudyDirs::working_directory(), None, SERVER_IDLE_READ_TIMEOUT)
}

/// [`serve`] with OPTIONAL `HubKeys` authentication and the daemon's own [`StudyDirs`] — the full
/// entry, and the one the `backtesthub --addr` daemon arm calls.
///
/// `keys`:
/// - **`None`** — key-LESS. No handshake is required, `Hello` is optional and informs rather than
///   gates, and `Welcome` carries no nonce and does not advertise [`FEATURE_AUTH`]. The loopback
///   bind guard is then the entire barrier — which for THIS daemon is the barrier in front of a
///   Rhai compiler, so `vike_datahub_client::bind`'s `bind_decision` refuses a key-less
///   non-loopback bind outright, opt-in or no opt-in.
/// - **`Some(keys)`** — every connection MUST complete `Hello` → `Welcome{nonce}` → `Auth` →
///   `AuthOk` before any verb is answered, and each verb is then checked against
///   `vike_backtesthub_client::proto`'s `required_scope`.
///
/// ⚠ **The access list is the SAME one the data daemon reads, and the separator is this daemon's
/// OWN, `vike_hub_protocol::auth::BACKTESTHUB_DOMAIN`** (decision 0288's amendment of 2026-11-16).
/// Until then it verified under the datahub's separator and version, a choice that saved a credential
/// migration while the two daemons shared one key pair; with device keys a separator costs no key, and
/// the shared one let a login a client was lured into signing for one daemon be replayed at the
/// other. A device the list admits still reaches both the store write and this daemon's Rhai
/// compiler, as its role allows.
pub fn serve_authed(
    listener: TcpListener,
    store: Arc<dyn HistoryStore + Send + Sync>,
    study: StudyDirs,
    keys: Option<HubKeys>,
    // ⚠ The idle read timeout of every connection, INJECTED rather than read here: the composition
    // root (`crate::backtest_cli`'s `run_serve`) builds it from the `config.node_idle_read_timeout_ms`
    // row with `vike_hub_protocol::limits::server_idle_read_timeout`, and `serve` above passes
    // `SERVER_IDLE_READ_TIMEOUT` — what every connection ran before the row existed. It bounds the
    // gap BETWEEN request frames and never a run's length (that constant's doc), and the range is
    // `vike-config`'s refusal, not this function's: a test hands a short one on purpose.
    idle_read_timeout: Duration,
) -> io::Result<()> {
    let study = Arc::new(study);
    let keys = keys.map(Arc::new);
    match keys.as_deref() {
        Some(k) => tracing::info!(
            keys = ?k,
            "backtesthub: AUTHENTICATION REQUIRED — every connection must complete the \
             HubKeys handshake before any verb is answered (the `Debug` above reports key \
             PRESENCE only)"
        ),
        None => tracing::info!(
            "backtesthub: no access list holds a row — serving UNAUTHENTICATED (the loopback \
             bind guard is the whole barrier, and what it guards here is a Rhai compiler). \
             Register a device on this box's access list (`vike-trader backend mint-missing`) to \
             require authentication"
        ),
    }
    let live = Arc::new(AtomicUsize::new(0));
    // Every run this daemon answers is a job of these, held by no connection (`jobs`'s module doc).
    let jobs = Arc::new(jobs::Jobs::new(Arc::clone(&store), Arc::clone(&study)));
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                // Reserve the slot BEFORE spawning and release it from the thread's own `ConnSlot`
                // (a failed spawn drops the closure, and the slot with it): the tradehub's and the
                // datahub's accept loop, including the drop-without-a-reply.
                let taken = live.fetch_add(1, Ordering::AcqRel) + 1;
                let slot = ConnSlot(Arc::clone(&live));
                if taken > MAX_CONNECTIONS {
                    // No error frame: it would spend a thread on the peer already exhausting them, and
                    // on a KEYED server answer an unauthenticated stranger. `slot`/`stream` drop here.
                    tracing::warn!(
                        peer = ?stream.peer_addr().ok(),
                        live = MAX_CONNECTIONS,
                        "backtesthub: connection REFUSED — already at MAX_CONNECTIONS; dropping \
                         without a reply"
                    );
                    continue;
                }
                let store = Arc::clone(&store);
                let study = study.clone();
                let jobs = Arc::clone(&jobs);
                let keys = keys.clone();
                let spawned = thread::Builder::new().name("bt-conn".into()).spawn(move || {
                    let _slot = slot;
                    let keys = keys.as_deref();
                    handle_connection(stream, store, &study, &jobs, keys, idle_read_timeout)
                });
                // No thread is THAT connection's refusal (its stream closed with the closure), never the daemon's.
                if let Err(e) = spawned {
                    tracing::warn!(error = %e, "backtesthub: no thread for a connection, refused it, continuing");
                }
            }
            Err(e) => {
                // A failed accept is per-connection; keep serving.
                tracing::warn!(error = %e, "backtesthub: accept failed, continuing");
            }
        }
    }
    Ok(())
}

// ⚠ THE USER INDICATORS ARE THE CONNECTION'S, never this process's (the cloud plan's row 3.7): each
// connection's `StudyDirs::indicators` is the set of the user its handshake named, `local`'s loaded at
// the daemon's start (`backtest_cli/serve.rs`'s `serving_study`), any other user's from that user's home
// per connection (`StudyDirs::for_user`), and every engine a request builds binds it
// (`dispatch::handle_request`). The daemon installs no process-wide set, so one user's indicators
// never reach another user's run.
//
// ⚠ What is left of the hazard the datahub's copy carried: a script calling `my_ind()` binds the
// file of that name in the user's home ON THE SERVER, and `vike-trader backtest` ships the script, never
// the indicator files, so a local copy edited and not saved to the server answers with the server's.
// A rejected file is reported (the daemon's stderr for `local`, its log for another user).

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;

    /// The accepted socket carries `TCP_NODELAY` (`vike_hub_protocol::frame::configure_hub_stream`),
    /// as every node server's does. Read off the socket itself rather than timed, so it holds on any
    /// OS: a clone of the accepted stream is the same socket, and once a `Pong` has come back
    /// `handle_connection` is past the line that arms it. (`tests/backtest_plane.rs`'s
    /// `back_to_back_answers_cost_no_delayed_ack` pins what it is FOR, on Linux.)
    #[test]
    fn the_accepted_socket_has_nagle_off() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let mut client = TcpStream::connect(listener.local_addr().expect("addr")).expect("connect");
        let (accepted, _) = listener.accept().expect("accept");
        let clone = accepted.try_clone().expect("clone the accepted socket");
        assert!(!clone.nodelay().expect("read TCP_NODELAY"), "guard: a fresh socket has Nagle on");
        let store: Arc<dyn HistoryStore + Send + Sync> =
            Arc::new(vike_data::HistoryStoreMemory::new());
        thread::spawn(move || {
            let study = Arc::new(StudyDirs::working_directory());
            let jobs = jobs::Jobs::new(Arc::clone(&store), Arc::clone(&study));
            handle_connection(accepted, store, &study, &jobs, None, SERVER_IDLE_READ_TIMEOUT)
        });
        write_frame(&mut client, &Request::Ping).expect("ping");
        let answer =
            vike_hub_protocol::frame::read_frame::<_, Response>(&mut client).expect("pong");
        assert_matches!(answer, Response::Pong, "expected Pong, got {answer:?}");
        assert!(clone.nodelay().expect("read TCP_NODELAY"), "the accepted socket has Nagle on");
    }

    /// The connection past [`MAX_CONNECTIONS`] is dropped WITHOUT a reply, as the tradehub and the
    /// datahub drop theirs (`crates/vike-datahub/tests/default_build/backfill_cancel.rs`'s
    /// `served_connection` watches the same), and a slot a closed connection frees is served again.
    #[test]
    fn the_connection_past_the_cap_is_dropped_unanswered_and_a_freed_slot_serves_again() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("addr");
        let store: Arc<dyn HistoryStore + Send + Sync> =
            Arc::new(vike_data::HistoryStoreMemory::new());
        thread::spawn(move || serve(listener, store));
        // A connection the server SERVED (a `Ping` answered); `None` when it was dropped unanswered.
        let served = || -> Option<TcpStream> {
            let mut stream = TcpStream::connect(addr).ok()?;
            stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
            write_frame(&mut stream, &Request::Ping).ok()?;
            match vike_hub_protocol::frame::read_frame::<_, Response>(&mut stream) {
                Ok(Response::Pong) => Some(stream),
                _ => None,
            }
        };
        let mut idle: Vec<TcpStream> = (0..MAX_CONNECTIONS)
            .map(|n| served().unwrap_or_else(|| panic!("connection {n} was refused under the cap")))
            .collect();
        assert!(served().is_none(), "the connection past MAX_CONNECTIONS was served");

        drop(idle.pop());
        // The slot frees when its thread reads the close: poll rather than sleep a guess.
        let served_again = (0..50).any(|_| {
            if served().is_some() {
                return true;
            }
            thread::sleep(Duration::from_millis(100));
            false
        });
        assert!(served_again, "a closed connection's slot was never released");
    }

    /// The handshake's own user is the paths' local user: `vike-hub-protocol` restates the word, naming no
    /// `vike-paths`.
    #[test]
    fn the_handshakes_own_user_is_the_paths_local_user() {
        assert_eq!(vike_hub_protocol::access::LOCAL_USER_ID, vike_paths::state_path::LOCAL_USER_ID);
    }

    /// The user a door may name is exactly a name a home takes: `vike-hub-protocol`'s `valid_user_id` restates
    /// `vike_paths::state_path::user_home`'s rule, so a user the handshake admits always has a home, and no admitted
    /// name leads out of `users/`.
    #[test]
    fn the_handshakes_user_rule_is_the_paths_home_rule() {
        let long = "u".repeat(64);
        let too_long = "u".repeat(65);
        let names = [
            "u42",
            "a_b-C9",
            "",
            "..",
            "../x",
            "a/b",
            "a\\b",
            "c:",
            "u 42",
            "é",
            long.as_str(),
            too_long.as_str(),
        ];
        for name in names {
            let home = vike_paths::state_path::user_home(std::path::Path::new("p"), name).is_some();
            assert_eq!(vike_hub_protocol::access::valid_user_id(name), home, "{name:?}");
        }
    }

    /// **Every id the paths give a meaning of their own is out of a site user's reach** (the strings audit's D7): the
    /// install's own user is the handshake's reserved one in every spelling, and the library's home is no name a
    /// handshake admits. So no door-named user lands in the owner's home or the shared answers.
    #[test]
    fn every_reserved_folder_of_the_paths_is_a_reserved_or_unnamable_user() {
        use vike_hub_protocol::access::{reserved_user_id, valid_user_id};
        use vike_paths::state_path::{LIBRARY_HOME_DIR, LOCAL_USER_ID};
        assert!(reserved_user_id(LOCAL_USER_ID));
        assert!(reserved_user_id(&LOCAL_USER_ID.to_ascii_uppercase()));
        assert!(!valid_user_id(LIBRARY_HOME_DIR));
    }

    /// **Each user's connection answers from that user's home alone** (the cloud plan's rows 3.6 and 3.7): over
    /// one daemon's directories, Alice's and Bob's (`StudyDirs::for_user`) each list only their own strategy file,
    /// indicator and study, a script calling Alice's indicator runs for Alice and not for Bob, and Alice's runs
    /// are saved where Bob's listing never reads. `local` keeps the daemon's own; a user with no home is refused.
    #[test]
    fn each_user_sees_only_their_own_strategies_indicators_studies_and_runs() {
        use vike_marketdata::interval::{BarInterval, TimeUnit};
        use vike_model::{SeriesOrigin, Venue};

        let project = tempfile::tempdir().expect("a project");
        let root = project.path();
        for user in ["alice", "bob"] {
            let home = vike_paths::state_path::user_home(root, user).expect("a plain id");
            let write = |rel: String, text: &str| {
                let path = home.join(rel);
                std::fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
                std::fs::write(path, text).expect("written");
            };
            write(format!("strategies/{user}_strategy.rhai"), "fn on_bar() {}");
            write(format!("indicators/{user}_ind.rhai"), "fn on_bar(bar) { bar.close }");
            write(format!("research/studies/rhai/{user}_study/{user}_study.rhai"), "");
        }
        let daemon = StudyDirs {
            project_root: Some(root.to_path_buf()),
            save_backtest_runs: true,
            strategies: crate::studio_run::StrategyFiles::hub(
                vike_strategy::file::scan::StrategyRoots::mine_only(root.join("the-daemons-own")),
            ),
            ..StudyDirs::working_directory()
        };
        let local = vike_hub_protocol::access::LOCAL_USER_ID;
        assert_eq!(daemon.for_user(local).expect("local").runs_root, daemon.runs_root);
        // The library's shared answers are a named user's alone, one folder for all (decision 0078, 2026-12-11).
        assert_eq!(daemon.for_user(local).expect("local").library_runs, None);
        let shared = root
            .join("users")
            .join(".library")
            .join(vike_paths::state_path::RUNS_SUBDIR)
            .join(vike_paths::state_path::RUNS_DB_FILE);
        for user in ["alice", "bob"] {
            assert_eq!(
                daemon.for_user(user).expect("a home").library_runs.as_deref(),
                Some(&*shared)
            );
        }
        assert!(daemon.for_user("../bob").is_err(), "an id that is not a plain name");
        assert!(StudyDirs::working_directory().for_user("alice").is_err(), "no project, no home");

        let memory = vike_data::HistoryStoreMemory::new();
        let bars =
            vike_studio_core::test_support::walk::random_walk_bars(400, 60_000, Some("BTCUSDT"));
        let minute = BarInterval::Time { count: 1, unit: TimeUnit::Minute };
        memory
            .append_bars(SeriesOrigin::venue(Venue::Binance), "BTCUSDT", minute, &bars, None)
            .expect("seed");
        let store: Arc<dyn HistoryStore + Send + Sync> = Arc::new(memory);
        let ask = |study: &StudyDirs, request: Request| {
            dispatch::handle_request(request, &store, study, None, None, None).0
        };
        // A buffer runs as the Studio's DRAFT (row 5.4), saved in the user's own folder.
        let run = |study: &StudyDirs, script: String| {
            let profile =
                crate::test_support::rhai_draft_profile(&study.strategies.roots.mine, &script);
            match ask(study, Request::RunBacktest(profile)) {
                Response::Report(report) => match report.kind {
                    vike_backtesthub_client::report::ReportKindWire::Backtest(single) => {
                        Some(single.results.n_trades as u64)
                    }
                    _ => None,
                },
                _ => None,
            }
        };
        let (alice, bob) =
            (daemon.for_user("alice").expect("a home"), daemon.for_user("bob").expect("a home"));

        for (user, study, other) in [("alice", &alice, "bob"), ("bob", &bob, "alice")] {
            let Response::Strategies(files) = ask(study, Request::ListStrategies) else {
                panic!("{user}: no strategy roster");
            };
            assert!(
                files.iter().any(|f| f.contains(&format!("{user}_strategy"))),
                "{user}: {files:?}"
            );
            assert!(!files.iter().any(|f| f.contains(other)), "{user} sees {other}'s: {files:?}");
            let Response::StrategyCatalog(catalog) = ask(study, Request::StrategyCatalog) else {
                panic!("{user}: no catalog");
            };
            let names: Vec<_> =
                catalog.user_indicators.iter().map(|row| row["name"].clone()).collect();
            assert_eq!(names, vec![serde_json::json!(format!("{user}_ind"))], "{user}");
            let Response::Studies(studies) = ask(study, Request::ListStudies) else {
                panic!("{user}: no study listing");
            };
            let names: Vec<_> = studies.studies.iter().map(|s| s.name.clone()).collect();
            assert_eq!(names, vec![format!("{user}_study")], "{user}");
            // A script's top level calling an indicator: the user's own binds, the other user's is unknown.
            for (owner, binds) in [(user, true), (other, false)] {
                let script = format!("let x = {owner}_ind();\nfn on_bar() {{}}");
                let Response::RhaiChecked { error, .. } =
                    ask(study, Request::CheckRhai { script, file: None })
                else {
                    panic!("{user}: no check");
                };
                assert_eq!(error.is_none(), binds, "{user} calling {owner}'s indicator: {error:?}");
            }
        }

        // A run calling Alice's indicator trades for Alice as the plain script does, and never for Bob.
        let cross = vike_studio_core::test_support::cross_script::LONG_CROSS_SCRIPT;
        let calling = cross.replace("let f = sma(5);", "let f = sma(5) + alice_ind() * 0.0;");
        assert_ne!(calling, cross, "the script calls the indicator");
        let plain = run(&alice, cross.to_string()).expect("the plain run");
        assert!(plain > 0, "the plain script trades on this walk");
        assert_eq!(run(&alice, calling.clone()), Some(plain), "alice's run calls her indicator");
        assert_ne!(
            run(&bob, calling).unwrap_or(0),
            plain,
            "bob's run must not reach alice's indicator"
        );

        // Each saved run is its user's: Alice lists her two, Bob his one (a run id is unique within ONE runs root
        // only, so the two may share an id; the counts are what tell the roots apart).
        let runs_of = |study: &StudyDirs| {
            let all = vike_runs::RunFilter::default();
            let sort = vike_runs::RunSort::default();
            crate::study_files::runs_page(&study.runs_root, &all, sort, 0, 50, false, |_| None)
        };
        let mine = runs_of(&alice);
        assert_eq!(mine.total, 2, "{mine:?}");
        let theirs = runs_of(&bob);
        assert_eq!(theirs.total, 1, "bob lists his own run alone: {theirs:?}");
        assert_ne!(mine.root, theirs.root);
    }

    /// The trainer is found where the release installs it, beside the settings directory the boot
    /// answered; nothing there, or a DIRECTORY in the file's place, answers `None` rather than a
    /// path that cannot run.
    #[test]
    fn the_installed_trainer_is_the_projects_bin_lightgbm_file() {
        let project = tempfile::tempdir().expect("a project");
        let settings = project.path().join("settings");
        std::fs::create_dir_all(&settings).expect("a settings directory");
        let settings = Some(settings.as_path());
        let trainer = project.path().join("bin").join("lightgbm").join(TRAINER_FILE);

        assert_eq!(installed_trainer(settings), None, "nothing installed");
        std::fs::create_dir_all(&trainer).expect("a directory where the binary belongs");
        assert_eq!(installed_trainer(settings), None, "a directory");
        std::fs::remove_dir(&trainer).expect("remove it");
        std::fs::write(&trainer, b"a trainer").expect("install a trainer");
        assert_eq!(installed_trainer(settings), Some(trainer));

        // The network trainer is found the same way, in its own folder, and never for LightGBM's.
        let neural =
            project.path().join("bin").join("vike-ml-neural-training").join(NEURAL_TRAINER_FILE);
        assert_eq!(installed_neural_trainer(settings), None);
        std::fs::create_dir_all(neural.parent().expect("a folder")).expect("its folder");
        std::fs::write(&neural, b"a network trainer").expect("install it");
        assert_eq!(installed_neural_trainer(settings), Some(neural));
    }
}
