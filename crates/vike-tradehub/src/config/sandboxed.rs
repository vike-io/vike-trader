//! **The seam a `.rs` strategy file runs through: its own sandboxed process.**
//!
//! No hub process loads strategy code (decisions 0082/0083 stand): a Rust strategy file is built by
//! the builder and runs in a `vike-backend strategy-sandbox` child this daemon spawns over a pipe
//! (owner 2026-11-13, Q2), jailed before it loads the artifact. The daemon mounts the PROXY of that
//! process, an ordinary `Strategy<LiveBroker>` (`vike_tradehub_core`'s `RemoteStrategy`), and every
//! order the child asks for passes the core's gates like any other strategy's.
//!
//! [`open`] is the ONE place the profile's resolution hands a `.rs` file over:
//! `ProfileDaemon::resolve_mount` has read the file, hashed it, parsed its header and judged the
//! params table against it, and gives [`open`] everything the child's `Open` frame carries. What
//! comes back is the proxy plus the rows the file's `echo` answered, or the file's own refusal
//! (`Refused{reason}`: its `refuse` export, a build failure, no sandbox on this box) in its words.
//!
//! [`open`] has the file built first (the builder [`use_builder`] set: the process that needs a file
//! built asks the builder, plan 2b §3); a process started without a builder refuses every `.rs` file
//! by name. A file is opened only from the profile at startup: a runtime (wire) mount of one is refused
//! ([`not_at_runtime`]), because its build and its child's start would run on the core's thread.
//!
//! ## The start never waits for a build (the owner's ruling of 2026-11-14)
//!
//! The daemon's START resolves a `.rs` file without building it ([`awaiting_build`]): everything up to
//! the build is judged at once (the file, its header, its `runs_on`, its params, its sha256), and the
//! mount is DEACTIVATED with the reason `building <file>` ([`building_words`]). Its placeholder
//! ([`AwaitingBuild`]) rides the assembly only so the mount is laid out with the others, and the core
//! parks it (`vike_core::CoreConfig::mounts_awaiting_strategy`); the build and the child's start run on a
//! thread of their own ([`SandboxBuild::open`], driven by `tradehub_cli`'s `awaited_builds`), and the
//! mount starts BY ITSELF when they answer. A build the compiler refuses leaves it deactivated with the
//! diagnostic ([`OpenRefusal::Refused`]); a builder that does not answer, or answers "not now", is asked
//! again ([`OpenRefusal::BuilderUnanswered`]). The node never exits for either, and its ready line waits on
//! neither.
//!
//! What the file is told when it opens (`vike_model::params::MountFacts`): its own series, the mount's
//! price grid and the static commission lane's floor; the ACCOUNT's own rate reaches it through the mount's
//! commission re-arm (`vike_tradehub_core::remote_strategy::RemoteHandle::commission_rearm`), which rebuilds it in a
//! fresh child at that rate, as the in-process maker was re-armed. For a mount that waited for its build,
//! the rate the assembly resolved for its account is kept ([`SandboxBuild::commission_capture`]) and the re-arm
//! runs right after its child opens.
//!
//! A key the file's header declares `type = "model"` names a run of `<project>/users/local/runs/`, and the
//! file is opened with that run's model TEXT in its place ([`params_with_models`]; the jailed child reads
//! no file). A run that cannot be read refuses the mount before its build.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use vike_model::params::Params;
use vike_strategy::file::StrategyFileHeader;
use vike_tradehub_client::wire::{MountSandboxState, MountSandboxWire};
use vike_tradehub_core::StrategyHosted;
use vike_tradehub_core::remote_strategy::{
    NoteTradehubCoreSandbox, RemoteHandle, RemoteSpec, RemoteStatus, SandboxCommand,
    StrategySandboxed,
};

use vike_utility::errors::CarriedRefusal;

use crate::refusals::RefusalTradehubMountProfile;

/// Why a `.rs` file did not come to run: refused for good, or its builder did not answer. Each holds the refusal with
/// its one id kept (what the mount row's `error` carries), its text bare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenRefusal {
    /// The file does not run, and asking again changes nothing: the compiler's diagnostics, the file's own
    /// refusal, no builder or no sandbox in this process, a build of other text than was read.
    Refused(CarriedRefusal),
    /// The strategy builder did not answer (not up yet, a version skew, its key unreadable or refused), or
    /// answered "not now" (its disk, its toolchain, its cargo home: a refusal whose `failure_outcome` is not
    /// `Refused`): the build is asked for again.
    BuilderUnanswered(CarriedRefusal),
}

impl std::fmt::Display for OpenRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenRefusal::Refused(why) | OpenRefusal::BuilderUnanswered(why) => write!(f, "{why}"),
        }
    }
}

/// How this daemon has a `.rs` file built: `(builds directory, file path, file text, the SDK to build on)` in
/// (the SDK `None`: the file's own pin, else the newest; `Some(n)`: a live mount held to SDK n, [`held_sdk`]), the
/// path of the built artifact on this box and the numbered SDK it was built against out (`None`: a development
/// tree's, which is not frozen; decision 0296), or why not ([`OpenRefusal`]: the compiler's verdict, the builder's
/// refusal of a retired SDK and a build of another SDK than asked are [`OpenRefusal::Refused`], a builder that did
/// not answer [`OpenRefusal::BuilderUnanswered`]). The builder's client, and the sandboxed child's own check of the
/// artifact's path. Blocking for as long as the build takes.
pub type FileBuilder = Box<
    dyn Fn(&Path, &str, &str, Option<u32>) -> Result<(PathBuf, Option<u32>), OpenRefusal>
        + Send
        + Sync,
>;

/// The builder this daemon asks. Set once by the composition root (`crates/vike-backend/src/main.rs`'s
/// `tradehub_main`): the builder's client is a crate this one cannot name (both layer 65).
static FILE_BUILDER: OnceLock<FileBuilder> = OnceLock::new();

/// Build every `.rs` file this daemon mounts with `build` (the first call wins).
pub fn use_builder(build: FileBuilder) {
    let _ = FILE_BUILDER.set(build);
}

/// This daemon's own device key (`server/tradehub`) as its boot read it before the fence closed `keys.db` (row 1.3,
/// `vike_boot::Booted::device_key`), the fault kept as its words: what the builder's client signs with
/// (`vike_strategy_builder::client::device_key`). Unset when the boot read none (the fence off): the client reads
/// the store at each build.
static BOOTED_DEVICE_KEY: OnceLock<Result<Option<vike_secrets::access::DeviceKeyRow>, String>> =
    OnceLock::new();

/// Hold the boot's read of this daemon's device key for its builds (the first call wins).
pub(crate) fn hold_device_key(read: Result<Option<vike_secrets::access::DeviceKeyRow>, String>) {
    let _ = BOOTED_DEVICE_KEY.set(read);
}

/// The read [`hold_device_key`] held, `None` when the boot read none.
pub fn booted_device_key()
-> Option<&'static Result<Option<vike_secrets::access::DeviceKeyRow>, String>> {
    BOOTED_DEVICE_KEY.get()
}

/// How long a sandboxed strategy's reply held for the core's lane may have waited and still be applied: the box's
/// live moment timeout (`config.bar_moment_timeout_ms`, `RemoteSpec::held_reply_max_age`). Set once by the daemon's
/// `run` from its rows, before any mount opens a file; `vike_core::MOMENT_TIMEOUT_DEFAULT_MS` until then.
static HELD_REPLY_MAX_AGE: OnceLock<std::time::Duration> = OnceLock::new();

/// Open every `.rs` file this daemon mounts with `age` as its held reply's bound (the first call wins).
pub fn use_held_reply_max_age(age: std::time::Duration) {
    let _ = HELD_REPLY_MAX_AGE.set(age);
}

/// What a `.rs` file's sandboxed process is opened with: the file, the bytes the daemon read (the
/// builder builds from text, never from the folder), and the mount facts the file is told (its
/// venue, symbol, interval and price grid, and the maker round-trip commission floor of the venue's static
/// commission lane).
#[derive(Clone, Copy)]
pub struct SandboxOpen<'a> {
    /// The project's strategies folder the file was read from. Its builds live under the BOOTED project's
    /// `user_data/strategy-builds` ([`open_built`]), never beside this folder.
    pub strategies: &'a Path,
    /// The file as the profile named it (relative to the strategies folder).
    pub file: &'a str,
    /// The file on this box.
    pub path: &'a Path,
    /// The bytes that were read and hashed.
    pub source: &'a str,
    /// Lowercase-hex sha256 of [`Self::source`].
    pub sha256: &'a str,
    /// The file's parsed header.
    pub header: &'a StrategyFileHeader,
    /// The `[strategy.params]` table, already judged against the header.
    pub params: &'a Params,
    /// The mount the file trades: venue, symbol, interval and price grid.
    pub mount: &'a vike_tradehub_core::MountPlacement,
    /// The break-even round-trip maker commission of the mount's static commission lane
    /// (`vike_tradehub_core::commission_round_trip_maker_for`), `None` when no lane states one.
    pub commission_round_trip_maker: Option<f64>,
    /// The daemon's live gate (`flags.tradehub_live`): its mounts trade a demo or live account, and run
    /// only a frozen SDK ([`frozen_for_live`]).
    pub live: bool,
}

/// What an opened `.rs` file answers.
pub struct SandboxOpened {
    /// The proxy of the sandboxed process, sealed so it mounts only with its gate (a placeholder or a stand-in runs
    /// in this process).
    pub strategy: StrategyHosted,
    /// The rows the file's `echo` export answered: each knob and what it RESOLVED to, in the
    /// file's order (empty when the file exports no `echo`).
    pub echo: Vec<(String, String)>,
    /// The host's handle on the sandboxed mount: the core's lane is attached through it once the
    /// core runs, and the mount's commission re-arm is taken from it. `None` from a stand-in.
    pub remote: Option<RemoteHandle>,
    /// The SDK the builder built the file against (`BuildOk`'s `sdk`, decision 0296): what the journal's
    /// `JournalStrategyFile::sdk` records. `None` for a development tree's build, a placeholder or a stand-in.
    pub sdk: Option<u32>,
}

/// Open `request`'s file in its own sandboxed process: build it, then start the child and open the
/// strategy in it. [`open_built`] with the refusal in words, for a caller that waits.
///
/// # Errors
///
/// As [`open_built`], in words.
pub(crate) fn open(request: &SandboxOpen<'_>) -> Result<SandboxOpened, String> {
    open_built(request).map_err(|e| e.to_string())
}

/// [`open`]'s body: build `request`'s file (the mount does not run while it builds), then start the child
/// and open the strategy in it. Blocking for as long as the build takes.
///
/// # Errors
///
/// [`OpenRefusal::BuilderUnanswered`] when the builder did not answer or answered "not now" (its disk, its
/// toolchain, its cargo home); [`OpenRefusal::Refused`] for every other reason: no builder in this process,
/// no project to keep the build in, the compiler's diagnostics, a refusal a retry does not cure, a build of
/// other text than was read, or the child's own refusal.
pub(crate) fn open_built(request: &SandboxOpen<'_>) -> Result<SandboxOpened, OpenRefusal> {
    let file = request.file;
    let Some(build) = FILE_BUILDER.get() else {
        return Err(OpenRefusal::Refused(
            RefusalTradehubMountProfile::NoBuilder { file: file.to_string() }.carried(),
        ));
    };
    // The builds dir is the BOOTED project's (`mount_factory::project_root`), never walked for again
    // (vike-boot's `one_owner` gate: a booting crate resolves the project once), and never the strategies
    // folder's parent: that folder moves into a user's home.
    let user_data = crate::mount_factory::project_root()
        .map(|root| root.join(vike_paths::state_path::PROJECT_USER_DATA_DIR))
        .ok_or_else(|| {
            OpenRefusal::Refused(
                RefusalTradehubMountProfile::NoProjectForBuild {
                    file: file.to_string(),
                    strategies: request.strategies.display().to_string(),
                }
                .carried(),
            )
        })?;
    let builds = user_data.join(vike_paths::state_path::STRATEGY_BUILDS_SUBDIR);
    // Before the build: a model run that cannot be read refuses the mount without one. The runs root is
    // the local home's, `<project>/users/local/runs`.
    let runs = crate::mount_factory::local_home()
        .map(|home| {
            home.join(vike_paths::state_path::RUNS_SUBDIR)
                .join(vike_paths::state_path::RUNS_DB_FILE)
        })
        .unwrap_or_default();
    let params = params_with_models(request.header, request.params, &runs)
        .map_err(|why| OpenRefusal::Refused(not_running(file, why.into())))?;
    tracing::warn!(file, sha256 = request.sha256, "NOT RUNNING: building strategy file {file}");
    let settings = crate::tradehub_cli::settings::booted_settings_dir();
    let held = held_sdk(request, settings)?;
    let (artifact, sdk) = build(&builds, file, request.source, held).map_err(|e| match e {
        OpenRefusal::Refused(why) => OpenRefusal::Refused(
            RefusalTradehubMountProfile::BuildFailed { file: file.to_string(), why }.carried(),
        ),
        OpenRefusal::BuilderUnanswered(why) => OpenRefusal::BuilderUnanswered(
            RefusalTradehubMountProfile::BuilderUnanswered { file: file.to_string(), why }
                .carried(),
        ),
    })?;
    if artifact.file_stem().and_then(|s| s.to_str()) != Some(request.sha256) {
        return Err(OpenRefusal::Refused(
            RefusalTradehubMountProfile::BuiltOtherText {
                file: file.to_string(),
                artifact: artifact.display().to_string(),
                sha256: request.sha256.to_string(),
            }
            .carried(),
        ));
    }
    frozen_for_live(file, request.live, sdk)?;
    hold_sdk(request, settings, held, sdk)?;
    if request.header.strategy.sdk.is_none() && held.is_none() {
        tracing::warn!(
            file,
            sdk = ?sdk,
            "strategy file {file} pins no SDK, so it was built against {}, the newest on this box: it \
             moves to a newer SDK when one is installed. Pin it with `[strategy] sdk = N` in its header \
             to keep it where it is",
            sdk_words(sdk)
        );
    }
    let params = toml::to_string(&params).map_err(|e| {
        OpenRefusal::Refused(
            format!("strategy file {file}: its params table did not serialize: {e}").into(),
        )
    })?;
    let mount = request.mount;
    let spec = RemoteSpec {
        file: file.to_string(),
        sha256: request.sha256.to_string(),
        params,
        facts: vike_model::params::MountFacts {
            symbol: Some(vike_marketdata::Symbol::new(&mount.symbol)),
            venue: Some(mount.venue),
            interval: Some(mount.interval),
            tick_size: Some(mount.tick_size),
            commission_round_trip_rate_static: request.commission_round_trip_maker,
            commission_round_trip_rate_account: None,
        },
        controller_id: mount.controller_id.clone(),
        build: vike_buildinfo::summary(),
        held_reply_max_age: HELD_REPLY_MAX_AGE.get().copied().unwrap_or(
            std::time::Duration::from_millis(vike_core::MOMENT_TIMEOUT_DEFAULT_MS.unsigned_abs()),
        ),
    };
    // The child is named the builds directory and the artifact under it, and opens it beneath that.
    let beneath = artifact.strip_prefix(&builds).map_err(|_| {
        OpenRefusal::Refused(
            RefusalTradehubMountProfile::ArtifactOutsideBuilds {
                file: file.to_string(),
                artifact: artifact.display().to_string(),
                builds: builds.display().to_string(),
            }
            .carried(),
        )
    })?;
    let launcher = SandboxCommand::multicall(&builds, beneath)
        .map_err(|e| {
            OpenRefusal::Refused(
                RefusalTradehubMountProfile::OwnProgramUnreadable {
                    file: file.to_string(),
                    why: e.to_string(),
                }
                .carried(),
            )
        })?
        .launcher();
    // The child's refusal keeps its id (`FromChild::Refused`'s), which the row shows.
    let (proxy, remote) = StrategySandboxed::open(spec, launcher)
        .map_err(|why| OpenRefusal::Refused(not_running(file, why)))?;
    let echo = proxy.proxy().echo().map(<[_]>::to_vec).unwrap_or_default();
    tracing::info!(
        file,
        sdk = ?sdk,
        artifact = %artifact.display(),
        "strategy file built against {} and opened in its sandboxed process",
        sdk_words(sdk)
    );
    Ok(SandboxOpened {
        strategy: StrategyHosted::Sandboxed(proxy),
        echo,
        remote: Some(remote),
        sdk,
    })
}

/// **The SDK a LIVE mount's file is held to when it pins none** (the owner's ruling of 2026-12-10: a live-traded file
/// always builds on a FIXED SDK; a deploy never moves it to a newer one): the SDK recorded for this mount and file in
/// the settings store (`vike_secrets::mount_sdk`), asked of the builder in place of the newest. `None` for a paper
/// mount, a file that pins its own SDK (the pin is the SDK), a mount with nothing recorded yet (its first live build
/// records what it answers, [`hold_sdk`]), and a process with no store (`settings` `None`: a test that never booted).
///
/// # Errors
/// A store that does not answer: [`OpenRefusal::BuilderUnanswered`], asked again; the file is never built on a guess.
pub(crate) fn held_sdk(
    request: &SandboxOpen<'_>,
    settings: Option<&Path>,
) -> Result<Option<u32>, OpenRefusal> {
    if !request.live || request.header.strategy.sdk.is_some() {
        return Ok(None);
    }
    let Some(settings) = settings else { return Ok(None) };
    vike_secrets::mount_sdk::recorded_mount_sdk(settings, &mount_id_of(request.mount), request.file)
        .map_err(|e| held_sdk_unread(request.file, &e.to_string()))
}

/// After a LIVE mount's build: a build on another SDK than [`held_sdk`] asked is refused for good (no silent move);
/// the first build of a file that pins none records the SDK it answered, from then on the mount's, said at INFO.
///
/// # Errors
/// [`RefusalTradehubMountProfile::OtherSdkThanHeld`]; a store that does not answer, asked again.
pub(crate) fn hold_sdk(
    request: &SandboxOpen<'_>,
    settings: Option<&Path>,
    held: Option<u32>,
    built: Option<u32>,
) -> Result<(), OpenRefusal> {
    let file = request.file;
    if let Some(held) = held {
        return match built {
            Some(built) if built == held => Ok(()),
            other => Err(OpenRefusal::Refused(
                RefusalTradehubMountProfile::OtherSdkThanHeld {
                    file: file.to_string(),
                    held,
                    built: sdk_words(other),
                }
                .carried(),
            )),
        };
    }
    let (Some(built), true, None) = (built, request.live, request.header.strategy.sdk) else {
        return Ok(());
    };
    let Some(settings) = settings else { return Ok(()) };
    let mount_id = mount_id_of(request.mount);
    let recorded = vike_secrets::mount_sdk::record_mount_sdk(settings, &mount_id, file, built)
        .map_err(|e| held_sdk_unread(file, &e.to_string()))?;
    if recorded != built {
        // Another writer recorded first: the mount is held to that SDK, never to this build's.
        return hold_sdk(request, Some(settings), Some(recorded), Some(built));
    }
    tracing::info!(
        file,
        mount_id = %mount_id,
        sdk = built,
        "strategy file {file} pins no SDK: this live mount is now held to SDK {built}, recorded in the settings \
         store; a deploy never moves it. Move it on purpose with `[strategy] sdk = N` in its header"
    );
    Ok(())
}

/// The id the core names `mount`'s mount by (`vike_model::mount_id_with`).
pub(crate) fn mount_id_of(mount: &vike_tradehub_core::MountPlacement) -> String {
    vike_model::mount_id_with(
        mount.controller_id.as_deref(),
        mount.venue.word(),
        &mount.symbol,
        mount.interval.word().as_str(),
    )
}

/// The held SDK's store did not answer: asked again.
fn held_sdk_unread(file: &str, why: &str) -> OpenRefusal {
    OpenRefusal::BuilderUnanswered(
        RefusalTradehubMountProfile::HeldSdkUnread { file: file.to_string(), why: why.to_string() }
            .carried(),
    )
}

/// A `.rs` file that does not run for `why` (a model run it reads, or its sandboxed process's refusal).
fn not_running(file: &str, why: CarriedRefusal) -> CarriedRefusal {
    RefusalTradehubMountProfile::SandboxNotRunning { file: file.to_string(), why }.carried()
}

/// The SDK a build answered, in the words a log line says it: `SDK 3`, or the development tree's.
fn sdk_words(sdk: Option<u32>) -> String {
    sdk.map_or_else(|| "the development tree (no numbered SDK)".to_string(), |n| format!("SDK {n}"))
}

/// **A live or demo daemon runs only a FROZEN SDK** (decision 0296; the research behind it: a live mount
/// refuses an SDK not yet frozen). `sdk` `None` is a build against a development tree (a builder started
/// on a checkout, `--workspace-root`), whose sources move under the file with every commit: refused on a
/// `live` daemon, in words with the fix. A numbered SDK is installed once and never changes, and a paper
/// daemon runs either.
///
/// # Errors
///
/// [`OpenRefusal::Refused`] for a development tree's build on a live daemon.
pub(crate) fn frozen_for_live(file: &str, live: bool, sdk: Option<u32>) -> Result<(), OpenRefusal> {
    if !live || sdk.is_some() {
        return Ok(());
    }
    Err(OpenRefusal::Refused(
        RefusalTradehubMountProfile::DevelopmentSdkOnLive { file: file.to_string() }.carried(),
    ))
}

/// The params table the file is opened with: `params` with each `type = "model"` key's run id replaced by
/// that run's model text under `runs` (`vike_strategy::file::StrategyFileHeader::with_model_texts`, read by
/// `vike_runs::read_model_text`). The mount keeps the id; only the file is handed the text.
///
/// # Errors
///
/// A model run that cannot be read, naming the key, the run and why.
pub(crate) fn params_with_models(
    header: &StrategyFileHeader,
    params: &Params,
    runs: &Path,
) -> Result<Params, String> {
    header.with_model_texts(params, |run| {
        vike_runs::read_model_text(runs, run).map_err(|e| e.to_string())
    })
}

/// The reason a `.rs` mount waiting for its build is NOT RUNNING with: `NOT RUNNING: building <file>`.
#[must_use]
pub(crate) fn building_words(file: &str) -> String {
    format!("NOT RUNNING: building {file}")
}

/// The placeholder a `.rs` mount rides the assembly on while its file builds. The core PARKS that mount
/// (`vike_core::CoreConfig::mounts_awaiting_strategy`), so this strategy is never called: it has every
/// default hook, declares no input and no leg, and places nothing.
struct AwaitingBuild;

impl vike_model::Strategy<vike_core::LiveBroker<'_>> for AwaitingBuild {}

/// The placeholder a mount whose strategy file was REFUSED at the start rides the assembly on (the owner's ruling of
/// 2026-12-10: a file that no longer resolves or builds stops its own mount, never the node). The core parks it
/// (`vike_core::CoreConfig::mounts_awaiting_strategy`) and nothing ever hands it a strategy before the next start.
pub(crate) fn parked_strategy()
-> Box<dyn for<'a> vike_model::Strategy<vike_core::LiveBroker<'a>> + Send> {
    Box::new(AwaitingBuild)
}

/// **A `.rs` file the start resolved and did not build**: everything `open_built` takes, owned, so the
/// build and the child's start run on a thread of their own after the node is up. Cloned at the start,
/// the clones sharing [`Self::commission_capture`]'s slot.
#[derive(Clone)]
pub struct SandboxBuild {
    strategies: PathBuf,
    file: String,
    path: PathBuf,
    source: String,
    sha256: String,
    header: StrategyFileHeader,
    params: Params,
    mount: vike_tradehub_core::MountPlacement,
    commission_round_trip_maker: Option<f64>,
    live: bool,
    /// The commission schedule the assembly resolved for the mount's ACCOUNT, once the commission arm ran (live only).
    account_commission: Arc<OnceLock<Option<vike_model::CommissionSchedule>>>,
}

impl SandboxBuild {
    fn of(request: &SandboxOpen<'_>) -> Self {
        SandboxBuild {
            strategies: request.strategies.to_path_buf(),
            file: request.file.to_string(),
            path: request.path.to_path_buf(),
            source: request.source.to_string(),
            sha256: request.sha256.to_string(),
            header: request.header.clone(),
            params: request.params.clone(),
            mount: request.mount.clone(),
            commission_round_trip_maker: request.commission_round_trip_maker,
            live: request.live,
            account_commission: Arc::default(),
        }
    }

    /// The file as the profile named it.
    #[must_use]
    pub fn file(&self) -> &str {
        &self.file
    }

    /// The id the core names this mount by (`vike_model::mount_id_with`).
    #[must_use]
    pub fn mount_id(&self) -> String {
        mount_id_of(&self.mount)
    }

    /// The mount's commission re-arm at the assembly (`vike_tradehub_core::CommissionRearm`): it KEEPS the schedule its
    /// account resolved, for [`Self::account_commission`], and replaces nothing (the placeholder is parked).
    pub fn commission_capture(&self) -> vike_tradehub_core::CommissionRearm {
        let slot = Arc::clone(&self.account_commission);
        Box::new(move |schedule| {
            let _ = slot.set(schedule);
            None
        })
    }

    /// What the assembly's commission arm handed [`Self::commission_capture`]: `None` when it never ran (the paper arm).
    #[must_use]
    pub fn account_commission(&self) -> Option<Option<vike_model::CommissionSchedule>> {
        self.account_commission.get().copied()
    }

    /// Build the file and open it in its sandboxed process, with `open` (`open_built` in the daemon).
    ///
    /// # Errors
    ///
    /// As `open`.
    pub fn open(
        &self,
        open: &dyn Fn(&SandboxOpen<'_>) -> Result<SandboxOpened, OpenRefusal>,
    ) -> Result<SandboxOpened, OpenRefusal> {
        open(&SandboxOpen {
            strategies: &self.strategies,
            file: &self.file,
            path: &self.path,
            source: &self.source,
            sha256: &self.sha256,
            header: &self.header,
            params: &self.params,
            mount: &self.mount,
            commission_round_trip_maker: self.commission_round_trip_maker,
            live: self.live,
        })
    }
}

/// The start's `.rs` opener: it builds NOTHING. It keeps `request` in `kept` (under `controller_id`, the id
/// the core keys the mount by) and answers the placeholder ([`AwaitingBuild`]), so the resolution around it
/// (the file, its header, its params, its sha256) is judged exactly as for an opened file.
pub(crate) fn awaiting_build(
    request: &SandboxOpen<'_>,
    controller_id: Option<&str>,
    kept: &std::cell::RefCell<Option<SandboxBuild>>,
) -> SandboxOpened {
    let mut mount = request.mount.clone();
    mount.controller_id = controller_id.map(str::to_string);
    *kept.borrow_mut() = Some(SandboxBuild::of(&SandboxOpen { mount: &mount, ..*request }));
    SandboxOpened {
        strategy: StrategyHosted::InProcess(Box::new(AwaitingBuild)),
        echo: Vec::new(),
        remote: None,
        sdk: None,
    }
}

/// **What each `.rs` mount the start deactivated for its build says now**, by mount id: `Err(why)` while it
/// does not run (building, or its build failed: the row's params text, under the refusal's id when it has one),
/// `Ok(params)` once it runs (its row's params line); a mount whose FILE the node refused (its build failed, or the
/// start refused it) is said with [`Self::refuse`], so [`Self::refused`] tells it from one that waits (building, or a
/// builder that does not answer). Written by the build threads, read by the publisher's mount
/// rows and its identity block's params line (`crate::publish::PublisherHandle::with_mount_builds`). And, once a
/// `.rs` mount's child opens (at the start or by its build thread), how its sandboxed process reads
/// ([`Self::set_sandbox`]): the publisher lays it on the mount's row (`MountViewWire::sandbox`) and the alert mount
/// tells a stop or a run of restarts (`crate::alerts::AlertMount::on_sandboxes`). A cheap `Clone`.
#[derive(Clone, Default)]
pub struct MountBuilds(Arc<MountBuildsShared>);

/// One mount's state ([`MountBuilds::get`]), and whether the node REFUSED its file ([`MountBuilds::refuse`]).
type MountBuildState = (Result<String, CarriedRefusal>, bool);

/// How one sandboxed mount's process reads now ([`sandbox_reading`] in production).
type SandboxRead = Arc<dyn Fn() -> MountSandboxWire + Send + Sync>;

#[derive(Default)]
struct MountBuildsShared {
    /// Each mount's state, by mount id.
    states: Mutex<BTreeMap<String, MountBuildState>>,
    /// Bumped by every answer, after it is written ([`MountBuilds::generation`]).
    generation: AtomicU64,
    /// Each sandboxed mount's reading, by mount id ([`MountBuilds::set_sandbox`]).
    sandboxes: Mutex<BTreeMap<String, SandboxRead>>,
}

/// How `remote`'s process reads on its mount's row (`MountViewWire::sandbox`), read at each call: its status, the
/// crashes its supervisor counted at its last one and why it last died, its words with their typed twin
/// (`RemoteHandle::status`, `crashes`, `last_death`; a stop's words have no twin). Off the fold: a status lock and two
/// reads.
pub(crate) fn sandbox_reading(
    remote: RemoteHandle,
) -> impl Fn() -> MountSandboxWire + Send + Sync + 'static {
    move || {
        let (state, death) = match remote.status() {
            RemoteStatus::Running => {
                (MountSandboxState::Running, remote.last_death().unwrap_or_default())
            }
            RemoteStatus::Restarting { reason, .. } => (MountSandboxState::Restarting, reason),
            RemoteStatus::Stopped { reason } => (MountSandboxState::Stopped, reason.into()),
        };
        // The death's twin alone crosses (protocol 6); a death the catalog does not name crosses as its words, `Said`.
        let says = death.says.or_else(|| {
            (!death.words.is_empty())
                .then(|| NoteTradehubCoreSandbox::Said { words: death.words }.checked_error())
                .flatten()
                .map(vike_errors::KeptError::from)
        });
        MountSandboxWire {
            state: vike_model::Named::Known(state),
            crashes: u32::try_from(remote.crashes()).unwrap_or(u32::MAX),
            says,
        }
    }
}

impl MountBuilds {
    /// Say `state` for `mount_id`: it runs, or it waits (an `Err` that is no refusal: [`Self::refuse`] says one).
    pub fn set(&self, mount_id: &str, state: Result<String, CarriedRefusal>) {
        self.put(mount_id, state, false);
    }

    /// Say the node REFUSED `mount_id`'s file for `why` (its build failed, or the start refused it): it does not run
    /// until the file is fixed and the node restarted (`MountViewWire::refused`).
    pub fn refuse(&self, mount_id: &str, why: CarriedRefusal) {
        self.put(mount_id, Err(why), true);
    }

    fn put(&self, mount_id: &str, state: Result<String, CarriedRefusal>, refused: bool) {
        let mut states = self.0.states.lock().unwrap_or_else(PoisonError::into_inner);
        states.insert(mount_id.to_string(), (state, refused));
        self.0.generation.fetch_add(1, Ordering::Release);
    }

    /// What `mount_id` says now; `None` for a mount that never waited for a build.
    #[must_use]
    pub fn get(&self, mount_id: &str) -> Option<Result<String, CarriedRefusal>> {
        let states = self.0.states.lock().unwrap_or_else(PoisonError::into_inner);
        states.get(mount_id).map(|(state, _)| state.clone())
    }

    /// Whether the node refused `mount_id`'s file ([`Self::refuse`]); `false` while it runs or waits.
    #[must_use]
    pub fn refused(&self, mount_id: &str) -> bool {
        let states = self.0.states.lock().unwrap_or_else(PoisonError::into_inner);
        states.get(mount_id).is_some_and(|(_, refused)| *refused)
    }

    /// How many answers were said so far: while it holds, every [`Self::get`] answers as before, so a reader
    /// may keep what it made of them (the publisher's identity line, `crate::publish`).
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::Acquire)
    }

    /// Read `mount_id`'s sandboxed process with `read` from now on (`sandbox_reading` over its `RemoteHandle`).
    pub fn set_sandbox(
        &self,
        mount_id: &str,
        read: impl Fn() -> MountSandboxWire + Send + Sync + 'static,
    ) {
        let mut sandboxes = self.0.sandboxes.lock().unwrap_or_else(PoisonError::into_inner);
        sandboxes.insert(mount_id.to_string(), Arc::new(read));
    }

    /// How `mount_id`'s sandboxed process reads now; `None` for an in-process mount and one whose child is not open.
    #[must_use]
    pub fn sandbox(&self, mount_id: &str) -> Option<MountSandboxWire> {
        let read =
            self.0.sandboxes.lock().unwrap_or_else(PoisonError::into_inner).get(mount_id).cloned();
        read.map(|read| read())
    }

    /// Every sandboxed mount's process as it reads now, by mount id.
    #[must_use]
    pub fn sandboxes(&self) -> Vec<(String, MountSandboxWire)> {
        let reads: Vec<(String, SandboxRead)> = self
            .0
            .sandboxes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(id, read)| (id.clone(), Arc::clone(read)))
            .collect();
        reads.into_iter().map(|(id, read)| (id, read())).collect()
    }
}

/// The `.rs` arm of a RUNTIME (wire) mount: refused, because its build and its child's start would
/// run on the core's thread. A `.rs` file mounts from the profile at startup ([`open`]).
///
/// # Errors
///
/// Always, naming the file.
pub(crate) fn not_at_runtime(request: &SandboxOpen<'_>) -> Result<SandboxOpened, String> {
    Err(RefusalTradehubMountProfile::RsAtRuntime { file: request.file.to_string() }.to_string())
}
