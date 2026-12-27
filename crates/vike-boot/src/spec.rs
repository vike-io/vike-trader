//! The sequence's vocabulary: what a root declares ([`BootSpec`]) and gets back ([`Booted`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use vike_config::Settings;
use vike_secrets::{CredentialRead, CredentialStore};

/// What a binary calls itself in its first log line: `<name> <version> (<build identity>)`.
///
/// The name comes from the ROOT's own `env!("CARGO_PKG_NAME")` — that macro expands in the crate it
/// is written in, so this crate cannot supply it and must not try. The version is not a field: it is
/// the release number, `vike_buildinfo::VERSION`, one for every binary (decision 0341).
#[derive(Debug, Clone, Copy)]
pub struct Identity<'a> {
    pub name: &'a str,
}

/// Step 1: whether this root refuses a REMOVED environment variable.
#[derive(Debug, Clone, Copy)]
pub enum RemovedEnv {
    /// Refuse to start, naming what replaces it. Every root that loads settings.
    Refuse,
    /// This root does not refuse, and says why. A reason rather than a bare `false`: turning a
    /// startup refusal off is exactly the change that should have to justify itself in a diff.
    Ignore(&'static str),
}

/// Step 4: whether this root loads the settings for its own use.
#[derive(Debug, Clone, Copy)]
pub enum SettingsLoad {
    Load,
    /// Load them, and **REFUSE TO BOOT when the settings SEAL is unsound** —
    /// [`vike_config::Settings::seal_refusal`] set.
    ///
    /// ⚠ **This arm REVERSES `docs/decisions/0013-degrade-vs-refuse.md` for one state, and the
    /// narrowness is the whole of its justification.** 0013's rule is that a fault in a CAPABILITY
    /// degrades and announces rather than refusing — a daemon that will not start helps nobody.
    /// Here what degrades is the CEILING: a box whose seal is unsound resolves
    /// `policy.order_value_max` from the compiled-in default, which is `None`, which is NO
    /// SIZE CAP on the edge every remote control command funnels through. The degrade is toward
    /// MORE exposure, and it is silent.
    ///
    /// So: a root that can PLACE OR GATE AN ORDER takes this arm; everything else takes
    /// [`SettingsLoad::Load`] and reports the mark. The repair verbs must keep running — the
    /// reason the refusal is a mark in the first place — so `vike-trader` does NOT take this arm even
    /// though it gates orders: it refuses per-VERB instead (`vike_trader::SEAL_REFUSING_VERBS`),
    /// keeping `config check`, `config show` and `config set` alive.
    ///
    /// ⚠ What this COSTS: the unit restart-loops. That is louder than a silent uncapped daemon and
    /// is the intended trade, but the box needs an operator, and `vike-trader config check` tells them
    /// which row is wrong.
    LoadAndRefuseUnsoundSeal,
    /// This root consumes no setting, and says why. [`Booted::settings`] is then the compiled-in
    /// defaults — never a half-loaded tree, so a consumer cannot accidentally read one.
    Skip(&'static str),
}

/// Step 3: whether the credential map is READ at boot, and whether this root may ever hold a venue
/// credential VALUE.
///
/// The store itself is opened by [`boot`](crate::boot) for every root, whatever this says:
/// [`Booted::store`] is a handle and opening it performs no I/O. This decides whether the boot
/// also READS the whole map through it, and (the two `NoVenueKeys` arms) the SCOPE the handle is
/// opened under.
///
/// ⚠ **The `NoVenueKeys` arms are the only way a process takes `CredentialScope::NoVenueKeys`, and
/// they are chosen IN CODE by the root.** `VIKE_NO_LIVE_KEYS` can still only narrow to
/// `NoLiveKeys` (strictly `true`/`false`); no environment spelling selects the stricter scope,
/// because a ceiling the environment can raise is not a ceiling (decision 0111). The scope is a
/// property of the BINARY — the hubs that hold no venue connection read no venue key value
/// (decision 0146's second reopener, decision 0164) — so a deployment cannot widen it either.
#[derive(Debug, Clone, Copy)]
pub enum Credentials {
    /// Read the whole credential map HERE, through [`Booted::store`] (so under its scope), and hand
    /// it back as [`Booted::credentials`]. The read logs NOTHING (this crate runs before a
    /// subscriber exists): its findings ride on the returned `vike_secrets::CredentialRead`, and the root
    /// calls `CredentialRead::report` once it can log. A store that exists and will not open is NOT a
    /// refusal: it is the empty answer `vike_secrets::CredentialRead::unreadable` builds, carrying
    /// `StoreHealth::Unreadable`, which `report` logs at `error` — the live gate, as before.
    Read,
    /// This root does not need credentials at boot, and says why: a read invented here would open
    /// the store on a path that deliberately does not. [`Booted::store`] is still there for the
    /// read the root performs later.
    Deferred(&'static str),
    /// [`Credentials::Read`], with the handle opened under `CredentialScope::NoVenueKeys`: the map
    /// holds the deployment rows and no account's or venue's credential value.
    ///
    /// **The slice is the deployment names this root's readers read** — the readers' OWN name
    /// constants (`&[&vike_alerting::WEBHOOK_KEYS]`), never a copied list; empty when it reads none.
    /// A split store keeps those values in `keys.db`, which a `NoVenueKeys` handle never opens after
    /// its boot (row 1.3's fence closes it), so step 3 reads them ONCE, before any fence, whatever
    /// `config.daemon_fence` says, and holds them in [`Booted::store`]
    /// (`vike_secrets::CredentialStore::hold_deployment_keys`), so the map carries them too. A key
    /// written or removed after the start is seen at the next start.
    ReadNoVenueKeys(&'static [&'static [&'static str]]),
    /// [`Credentials::Deferred`], with the handle opened under `CredentialScope::NoVenueKeys`, and
    /// the same reason owed: the datahub's arm (its reads are hub keys, the alert webhook names and
    /// the data providers' keys, each a read of this handle). The slice is its deployment names, as
    /// in [`Credentials::ReadNoVenueKeys`].
    DeferredNoVenueKeys(&'static str, &'static [&'static [&'static str]]),
}

impl Credentials {
    /// Whether the boot reads the whole map.
    pub(crate) fn reads_map(self) -> bool {
        matches!(self, Credentials::Read | Credentials::ReadNoVenueKeys(_))
    }

    /// Whether this root holds no venue credential value, so its handle takes
    /// `CredentialScope::NoVenueKeys`.
    pub(crate) fn no_venue_keys(self) -> bool {
        matches!(self, Credentials::ReadNoVenueKeys(_) | Credentials::DeferredNoVenueKeys(..))
    }

    /// The deployment names step 3 reads from `keys.db` and holds; none for a root that may hold a
    /// venue value (its handle reads `keys.db` on every read).
    pub(crate) fn deployment_keys(self) -> &'static [&'static [&'static str]] {
        match self {
            Credentials::ReadNoVenueKeys(keys) | Credentials::DeferredNoVenueKeys(_, keys) => keys,
            Credentials::Read | Credentials::Deferred(_) => &[],
        }
    }
}

/// Step 5's input: where the rolling log file goes by default.
#[derive(Debug, Clone, Copy)]
pub enum LogHome {
    /// `<settings dir>/state/logs`, off the ONE walk this boot performed — the layer BELOW the
    /// `config.log_dir` setting and `$VIKE_LOG_DIR`, and ABOVE `vike-log`'s `<exe_dir>/logs` last
    /// resort.
    UnderSettings,
    /// This root does not take its log home from the settings walk, and says why — it derives one
    /// of its own (`vike-tradehub`, whose `$VIKE_STATE_ROOT` relocates the whole state tree) or it
    /// builds no subscriber at all (`vike-mcp`). [`Booted::log_home`] is then `None`.
    Elsewhere(&'static str),
}

/// Step 6: whether the startup disclosure is rendered.
#[derive(Debug, Clone, Copy)]
pub enum Disclosure {
    /// Render [`vike_config::boot_lines`]. It re-derives every row's ORIGIN, by design (an origin
    /// cannot be recovered from a merged [`Settings`]), so it is worth skipping on a short-lived
    /// command-line invocation and worth paying for on a daemon.
    ///
    /// ⚠ **The settings STORE is NOT read a second time**, and that is a correctness property
    /// rather than an optimisation: [`boot`](crate::boot) hands the arm it already read into
    /// `boot_lines`, so the block cannot describe a source this process did not resolve from
    /// (`crates/vike-config/src/boot.rs`'s module doc argues it).
    Render,
    /// This root renders no disclosure, and says why.
    Skip(&'static str),
}

/// One composition root's declaration of its own startup.
pub struct BootSpec<'a> {
    /// The single `std::env::vars()` sweep the BINARY owns. This crate reads no environment.
    pub env: &'a HashMap<String, String>,
    /// Where the project WALK starts — the binary's `std::env::current_dir()`.
    ///
    /// ⚠ `None` (an unreadable working directory) disables the WALK, not the resolution: a
    /// `$VIKE_SETTINGS_DIR` in [`BootSpec::env`] NAMES the directory and is still honoured, because
    /// a name needs nowhere to start. `None` on BOTH rungs is what means no project can be found,
    /// and that is the legitimate answer the disclosure states out loud.
    ///
    /// A FIELD rather than a read of this crate's own: this crate reads no process state, and a
    /// test can then reach the no-working-directory arm without the process-global
    /// `std::env::set_current_dir`. `vike_secrets::project_settings_dir_for` takes it the same way.
    pub cwd: Option<&'a Path>,
    pub identity: Identity<'a>,
    pub removed_env: RemovedEnv,
    pub settings: SettingsLoad,
    pub credentials: Credentials,
    pub log_home: LogHome,
    pub disclosure: Disclosure,
    /// Steps 4a and 7: the keys this process signs with, read once, and the fence closed over it (row 1.3).
    pub fence: Fence,
}

/// Steps 4a and 7 (row 1.3; decision 0288 as amended 2026-12-10): whether this root is a DAEMON that closes a fence
/// over itself at boot, after reading the keys it signs with.
#[derive(Debug, Clone)]
pub enum Fence {
    /// A daemon: its keys read at step 4a, its fence ([`crate::fence::rules`]) closed at step 7.
    Daemon(FenceSpec),
    /// This root closes no fence, and says why (an operator's one-shot verb, the desktop on its owner's PC, a
    /// test). Its keys are read where it reads them today.
    None(&'static str),
}

/// A daemon's fence: which row of the table, the keys it reads before the fence closes, and what only its root
/// knows.
#[derive(Debug, Clone)]
pub struct FenceSpec {
    /// Its row of [`crate::fence::rules`].
    pub daemon: crate::fence::FenceDaemon,
    /// The keys it signs with, read at step 4a and never again.
    pub keys: OwnKeys,
    /// Paths and ports out of its argv and its own environment sweep.
    pub extras: crate::fence::FenceExtras,
}

/// The keys a fenced daemon signs with: both live in `keys.db` (row 1.3), which its fence closes, so the boot reads
/// them before it does.
#[derive(Debug, Clone, Copy)]
pub struct OwnKeys {
    /// Its own device key, into [`Booted::device_key`].
    pub device: DeviceKeyRead,
    /// Its hub keys, into [`Booted::store`] (`vike_secrets::CredentialStore::hold_hub_keys`): every later
    /// `hub_keys` read of that handle answers from this one.
    pub hub: HubKeyRead,
}

/// Which `device_key` row a daemon signs with (decision 0288 item 8).
#[derive(Debug, Clone, Copy)]
pub enum DeviceKeyRead {
    /// This box's first pair (`vike_secrets::access::device_key_load`): `owner/server` on a server.
    BoxOwn,
    /// A daemon's own named device (`vike_secrets::access::device_key_named`): `owner/telegram`.
    Named {
        /// The row's person.
        person: &'static str,
        /// The row's device.
        device: &'static str,
    },
    /// The named device where this box holds it, else this box's first (the backtesthub's `server/backtesthub`).
    NamedElseBoxOwn {
        /// The row's person.
        person: &'static str,
        /// The row's device.
        device: &'static str,
    },
    /// It signs as no device, and says why.
    None(&'static str),
}

/// Which hub keys a daemon reads, by the same family predicate its readers name
/// (`vike_secrets::CredentialStore::hub_keys`).
#[derive(Clone, Copy)]
pub enum HubKeyRead {
    /// The names this predicate admits (`|_| false` still reads the store's findings, its health and its warning).
    Family(fn(&str) -> bool),
    /// It reads no hub key, and says why.
    None(&'static str),
}

impl std::fmt::Debug for HubKeyRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HubKeyRead::Family(_) => f.write_str("HubKeyRead::Family"),
            HubKeyRead::None(why) => write!(f, "HubKeyRead::None({why:?})"),
        }
    }
}

/// Everything the sequence resolved — the value a binary destructures and keeps.
pub struct Booted {
    /// The resolved settings, or the compiled-in defaults under [`SettingsLoad::Skip`].
    ///
    /// ⚠ Its `warnings` are the loader's own non-fatal resolutions and are returned, never logged
    /// (this crate runs before a subscriber). The binary emits them — see the crate doc.
    pub settings: Settings,
    /// `<project>/settings` as the ONE resolution answered — `$VIKE_SETTINGS_DIR` if it named one,
    /// else the walk — or `None` when NEITHER rung could. Every other path in this struct hangs off
    /// it. It answers WHERE; [`Booted::settings_dir_override`] answers WHICH RUNG.
    pub settings_dir: Option<PathBuf>,
    /// The `$VIKE_SETTINGS_DIR` value that was HONOURED — trimmed, and `None` when blank or unset,
    /// which is the resolver's own rule (an empty `Environment=VIKE_SETTINGS_DIR=` line must fall
    /// through to the walk rather than resolve settings to the working directory).
    ///
    /// Returned because two roots need to distinguish "named" from "walked" and neither may read
    /// the environment for itself: `vike-trader config check` fails on a NAMED directory that is not
    /// on disk (set-but-unhonoured) while merely warning on a walked one, and `vike-datahub`
    /// threads the override into its alerting credential read.
    ///
    /// ⚠ **It is the RUNG, not a spare copy of the directory.** `Some` here implies `Some` in
    /// [`Booted::settings_dir`], holding the same path — a name is honoured whether or not there is
    /// a working directory.
    pub settings_dir_override: Option<String>,
    /// `<settings dir>/state` — the PROGRAM-WRITTEN state root, off the same one walk.
    ///
    /// Returned so no root re-derives it: `vike_paths::state_path::project_state_dir(&cwd)`
    /// is `$VIKE_SETTINGS_DIR`-BLIND, so the log home, `alerts.json`, the telegram at-most-once
    /// ledger and the strategy-state sidecars would hang off a SECOND walk that can answer with a
    /// different project from the one the settings and credentials came from.
    ///
    /// ⚠ **A root with its own state-root variable still layers it ON TOP.** `$VIKE_STATE_ROOT`
    /// relocates the whole state tree and outranks this; that read stays in the binary that owns it
    /// (see [`LogHome::Elsewhere`]), and this is the rung below it.
    pub state_dir: Option<PathBuf>,
    /// **THE credential store of this process** — opened over [`Booted::settings_dir`] (the ONE
    /// walk; `None` there is a handle with no location, whose every read is empty) under the scope
    /// `VIKE_NO_LIVE_KEYS` named, parsed once at step 3. A cheap `Clone`: every reader and every
    /// writer in the process takes it from here rather than resolving the store again.
    pub store: CredentialStore,
    /// The whole credential map, read through [`Booted::store`], under [`Credentials::Read`];
    /// `None` under [`Credentials::Deferred`]. Its findings are DATA; the root logs them with
    /// `CredentialRead::report` once a subscriber exists.
    pub credentials: Option<CredentialRead>,
    /// `<settings dir>/state/logs` under [`LogHome::UnderSettings`], else `None`. Goes straight
    /// into `vike_log::LogConfig::project_dir`.
    pub log_home: Option<PathBuf>,
    /// `<name> <version> (<build identity>)` — WHICH BINARY IS THIS, the first line in the log and
    /// the same string `--version` prints, so the answer is readable from the log alone and from
    /// the binary alone and the two cannot disagree.
    pub identity_line: String,
    /// The startup disclosure, or empty under [`Disclosure::Skip`]. Kept SEPARATE from
    /// [`Booted::identity_line`] because two roots interleave other lines between them.
    pub boot_lines: Vec<vike_config::BootLine>,
    /// How many INHERITED descriptors step 0 marked close-on-exec (`crate::descriptors`). The root logs
    /// `crate::descriptors::marked_line` of it beside the disclosure; it is not one of
    /// [`Booted::boot_lines`], which a test pins line for line (and a test process under CI's runner
    /// inherits descriptors a lane's does not).
    pub inherited_descriptors_marked: usize,
    /// **This process's own device key**, read at step 4a before its fence closed, under the root's
    /// [`OwnKeys::device`] arm: `None` when the root asked for none (or declared no fence). The read's own answer
    /// otherwise, the store's fault included, for the root to judge (`vike_client::resolved::device_key_of`). The
    /// file it came from is closed to the process from then on (row 1.3).
    pub device_key:
        Option<Result<Option<vike_secrets::access::DeviceKeyRow>, vike_secrets::StoreError>>,
    /// What step 7 did about the fence; the root says it once it can log (`crate::fence::FenceState::report`).
    pub fence: crate::fence::FenceState,
}
