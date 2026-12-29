//! **A Rust strategy file's backtest runs in a SANDBOXED child, never in this process** (plan 2b): the
//! backtesthub loads no strategy file and links no loader, as the order-signing daemon does not
//! (decisions 0082/0083).
//!
//! - **The route.** `backtesthub_server::dispatch`'s `handle_request` hands every request whose strategy is
//!   a `.rs` FILE ([`rust_files_of`]: a profile verb's `[strategy] file`, or a mount's)
//!   to [`run_in_child`] before anything runs, on a hub (`RustFileBuild::Sandboxed`). The hub READS the file
//!   first, as it reads every file (`ProfileStrategy::read_file`: the path, the link refusal, the header's
//!   checks over the params); a file that read refuses is not routed, and the run in this process refuses
//!   it in those same words. A test's compiled stand-in runs here.
//! - **A Rhai script goes the same way** (decision 0281's amendment of 2026-12-10), wherever [`rhai_in_child`]: a
//!   `.rhai` file's backtest (a Studio's draft among them) and `Request::CheckRhai` (`child_route`). The child is
//!   named no artifact: a `.rhai` file crosses as the text the hub read (a read that refuses is the run's answer:
//!   the script never runs here), a check inside the request itself, and the user indicators this process
//!   installed as their sources, which the child compiles and installs before it builds the script. What the
//!   script prints is the child's stderr, which the relay keeps as the run's script output
//!   (`vike_rhai::ScriptOutput::to_stderr`).
//! - **The child** is `vike-backend strategy-sandbox backtest <builds-dir> <artifact>...`
//!   (`crates/vike-strategy-sandbox`, the one crate that links the loader): each `<artifact>` is the path the
//!   builder answered (`sdk-N/<folder>/<sha256>.so`, decision 0296, [`ensure_built`]), which the child
//!   checks by its shape. It jails itself to those artifacts and nothing else new, loads each, and answers
//!   with [`serve_child`]: the UNCHANGED dispatch (`dispatch::answer_here`, `handle_request_here`, and for a
//!   summarized run the saved run it leaves, sent up in its own frame) with
//!   `StudyDirs.strategies.rust = RustFileBuild::Loaded` (each mount's loaded file, and the TEXT the hub read,
//!   over which the header's checks and the recorded sha256 run again) and a [`pipe_store::PipeHistStore`], so
//!   its answer is the answer this process would have written. A file never built has no artifact: the
//!   loader's refusal names the build.
//! - **A portfolio** (decision 0281: a Rust strategy file runs sandboxed with its whole backtest) runs its `.rs`
//!   mounts in ONE child: one [`RustRun`] per mount in mount order ([`resolve`]), one artifact on the argv per
//!   `.rs` mount in that order, and the child's [`RustFileBuild::Loaded`] one builder per mount, each over its own
//!   mount facts ([`facts_of`]), looked up by mount (`StrategyFiles::prepare_mount`). A `[strategy]` run is the one-mount
//!   case, byte for byte what it was. A portfolio may mix `.rhai` and `.rs` files (decision 0300's amendment of
//!   2026-12-14): a `.rhai` mount is named no artifact, and the child compiles it from the text the hub read, by its
//!   mount ([`script_mounts`]).
//! - **The history** the run reads crosses the channel as the parent store's own answers, read verbs
//!   only (`wire`'s module doc). A sweep's rayon pool runs inside the one child.
//! - **The kept instrument lists** the run reads its names and per-symbol facts from (`vike_backtest::run::KeptRows`)
//!   are asked by the child, for the venues the run reads (its series, the inputs the loaded file declares, its
//!   conversion pairs: `vike_backtest::run::profile::ProfileBacktest::read_kept_rows`), as one history read
//!   (`wire::StoreRead::KeptInstruments`) this daemon answers from its store, never handed whole.
//! - **The model texts** of the file's `type = "model"` keys are read here, from this daemon's runs root by run
//!   id, and handed over in the same start message ([`model_texts_of`]); the child puts each text in place of
//!   its id as it builds the file, so the run's own params (and every report of them) keep the id.
//! - **Cancel** is a SIGKILL of the child, which stops a run already inside the engine.
//! - **The bulk** (a bar or tick answer's columns down, the child's last frames up) can cross a SHARED-MEMORY region,
//!   the pipe saying where ([`bulk`]'s module doc: chosen once per process, logged, OFF by default as measured no
//!   faster); the answer is the same bytes either way.
//!
//! ⚠ **Which series a child may read is NOT narrowed to the run's plan.** The plan's
//! `run::data_plan::planned_series_ids` leaves out the detail tape and the funding history a run also opens
//! (`auxiliary_series`), a snapping run's polymarket tokens' recorded facts (`KeptRows::with_recorded_facts`,
//! PM-2), and a strategy's own declared inputs (decision 0271) are known
//! only to the loaded file, which this process never loads. A list built here would refuse reads the
//! in-process run made; the child reads only, from this daemon's store, and writes nothing.

// `pub`: a test's half over its own streams shares a region too (`relay_over`, `bulk::use_shared_memory`).
pub mod bulk;
mod pipe_store;
// `pub(crate)`: the research study's sandboxed run (`crate::study_sandbox`) keeps a child's reason tail and
// reaps it with this relay's two functions.
pub(crate) mod relay;
// `pub(crate)`: the event log's codec on the child pipe (`wire::log_events`) is named by the two types that carry one,
// `crate::run_summary::HeldLog` and `crate::backtesthub_server::saved_run::StudioRun`.
pub(crate) mod wire;
// `pub(crate)`: a request that may be answered from its saved run hands the relay its `ReadWitnesses`
// (`crate::backtesthub_server`'s `answer_from_saved`).
pub(crate) mod witness;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use vike_backtest::HarnessError;
use vike_backtest::run::refusals::RefusalBacktestProfile;
use vike_backtest::run::strategy_builder::StrategyBuilder;
use vike_backtest::run::{
    StrategySource,
    profile::{ProfileBacktest, ProfileStrategy},
};
use vike_backtesthub_client::proto::{Request, Response};
use vike_backtesthub_client::refusals::RefusalBacktesthubRun;
use vike_backtesthub_client::report::ReportKindWire;
use vike_data::HistoryStore;
use vike_hub_protocol::child_pipe;
use vike_model::params::Params;
use vike_strategy::file::StrategyFileHeader;
use vike_strategy::file::scan::{StrategyFileLanguage, StrategyRoots};
use vike_utility::errors::CarriedRefusal;

use crate::backtesthub_server::StudyDirs;
use crate::backtesthub_server::dispatch::{
    answer_here, answer_whole_here, is_paramscan_profile_summary, paramscan_summary_parts,
};
use crate::backtesthub_server::saved_run::StudioRun;
use crate::studio_run::{
    LoadedMount, RustFileBuild, StrategyFileBuilds, StrategyFiles, loaded_file_builder,
    strategy_files_dir,
};

/// **Every mount `profile` runs, in mount order**: its strategy table and the symbol it trades first (its mount
/// facts' `symbol`, [`facts_of`]). A `[strategy]` profile is ONE mount over its `[data] symbols`. The one place this
/// module reads the profile's strategy shape.
fn profile_mounts(profile: ProfileBacktest) -> Vec<(ProfileStrategy, Option<String>)> {
    match profile.strategy {
        Some(s) => vec![(s, profile.data.symbols.first().cloned())],
        None => profile
            .mounts
            .into_iter()
            .map(|m| {
                let x = m.symbols.first().cloned();
                (m.strategy, x)
            })
            .collect(),
    }
}

/// The strategy tables `request` runs, in mount order, as the request names them (no file read): a profile verb's
/// mounts ([`profile_mounts`]). Empty for every other request.
fn strategies_of(request: &Request, roots: &StrategyRoots) -> Vec<ProfileStrategy> {
    match request {
        // A summarized run runs the request it wraps, and so does one asked fresh.
        Request::Summarized(inner) | Request::Fresh(inner) => strategies_of(inner, roots),
        Request::RunBacktest(profile_toml)
        | Request::RunParamscanProfile { profile_toml, .. }
        | Request::RunWalkforwardProfile { profile_toml } => {
            ProfileBacktest::from_toml_str_in(profile_toml, roots)
                .map(|profile| {
                    profile_mounts(profile).into_iter().map(|(table, _)| table).collect()
                })
                .unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// **Which of `request`'s mounts run a `.rhai` file**, in mount order ([`strategies_of`], no file read): the mounts its
/// sandboxed child is named no artifact for, each compiled there from the text the hub read. A mount past the
/// request's tables reads as no script.
fn script_mounts(request: &Request) -> Vec<bool> {
    let roots = StrategyRoots::mine_only(PathBuf::new());
    strategies_of(request, &roots).iter().map(runs_a_script).collect()
}

/// Whether `table` runs a `.rhai` file: one of [`script_mounts`].
fn runs_a_script(table: &ProfileStrategy) -> bool {
    matches!(table.language(), Ok(StrategyFileLanguage::Rhai))
}

/// The sha256 of every strategy file `request`'s mounts name, read under `files.roots` as the run would read it, in
/// mount order (a file that does not read is its path's refusal, which the run answers too): what a job's key holds so
/// a file saved between two identical requests makes them two jobs (`crate::backtesthub_server`'s jobs). Empty for a
/// request that names no file.
pub(crate) fn named_file_hashes(request: &Request, files: &StrategyFiles) -> Vec<String> {
    strategies_of(request, &files.roots)
        .into_iter()
        .map(|mut table| match table.read_file(&files.roots) {
            Ok(()) => table.source.map_or_else(String::new, |source| source.sha256),
            Err(e) => format!("{}: {e}", table.file),
        })
        .collect()
}

/// Whether `request` runs a script it CARRIES: `Request::CheckRhai`, the one since the Studio's buffer runs as a DRAFT
/// file (row 5.4). A `.rhai` file is a strategy table ([`strategies_of`]).
fn carries_a_script(request: &Request) -> bool {
    match request {
        Request::Summarized(inner) => carries_a_script(inner),
        Request::CheckRhai { .. } => true,
        _ => false,
    }
}

/// **Whether a Rhai script this process is asked to run goes to a sandboxed child** (decision 0281's amendment of
/// 2026-12-10): on Linux, the one system with the jail, in a process its composition root handed the child's build
/// ([`use_build`]: `vike-backend`'s hubs). A process handed none (a test's server, the standalone `backtesthub` bin) and
/// another system run it here, as before. Where the jail cannot be applied on Linux the child refuses it by name.
fn rhai_in_child() -> bool {
    cfg!(target_os = "linux") && PIPE_BUILD.get().is_some()
}

/// The strategy tables `request` runs ([`strategies_of`]) when this process hands it to a sandboxed child, beside
/// whether it runs a Rhai script there; `None` when it runs here. A hub (`RustFileBuild::Sandboxed`) hands a child
/// every request that runs a `.rs` file, and, where [`rhai_in_child`], every one that runs a script.
fn child_route(request: &Request, files: &StrategyFiles) -> Option<(Vec<ProfileStrategy>, bool)> {
    if !matches!(files.rust, RustFileBuild::Sandboxed) {
        return None;
    }
    let tables = strategies_of(request, &files.roots);
    let runs = |language| tables.iter().any(|table| table.language().is_ok_and(|l| l == language));
    let script = rhai_in_child() && (carries_a_script(request) || runs(StrategyFileLanguage::Rhai));
    let rust = runs(StrategyFileLanguage::Rust);
    (script || rust).then_some((tables, script))
}

/// **Whether `request` would run a strategy in THIS process** ([`child_route`] answers no child): a profile run of a
/// file, or a script it carries, where the route keeps it here (a test's server, a process handed no build). A metered
/// job is refused it (`crate::backtesthub_server`'s jobs, decision 0330): nothing could count it live or stop it.
pub(crate) fn runs_in_this_process(request: &Request, files: &StrategyFiles) -> bool {
    let runs = carries_a_script(request) || !strategies_of(request, &files.roots).is_empty();
    runs && child_route(request, files).is_none()
}

/// **Each mount's strategy file and whether it is a `.rhai` script**, in mount order (no file read): what a run's
/// estimate reads its history by and takes its reference rate from (`crate::backtesthub_server`'s `estimate`). Empty
/// for a request that runs no profile.
pub(crate) fn mount_files(request: &Request, files: &StrategyFiles) -> Vec<(String, bool)> {
    let script =
        |table: &ProfileStrategy| matches!(table.language(), Ok(StrategyFileLanguage::Rhai));
    strategies_of(request, &files.roots)
        .into_iter()
        .map(|table| (table.file.clone(), script(&table)))
        .collect()
}

/// **How many of `request`'s `.rs` texts have no artifact built yet** ([`already_built`] finds none under
/// [`strategy_files_dir`]): each a build its run will wait for, which a run's estimate adds. 0 for a request this
/// process runs itself, and for one whose files do not read (its run refuses them).
pub(crate) fn unbuilt_texts(request: &Request, files: &StrategyFiles) -> u64 {
    let Some(Ok(read)) = rust_files_of(request, files) else { return 0 };
    let builds = strategy_files_dir();
    let rust = |table: &ProfileStrategy| matches!(table.language(), Ok(StrategyFileLanguage::Rust));
    let unbuilt = read
        .iter()
        .filter(|(table, source)| rust(table) && already_built(&builds, &source.sha256).is_none());
    u64::try_from(unbuilt.count()).unwrap_or(u64::MAX)
}

/// The files `request`'s mounts run in a sandboxed child (`child_route`), in mount order, each read under
/// `files.roots` as the run itself would read it: its table (its path, its params, and the SDK a profile's `sdk` key
/// asks a `.rs` file built against: `None`, as the file says) and its text and sha256, for the builder and the child.
/// Empty for a script the request carries. A portfolio may mix `.rhai` and `.rs` files: the child is handed every
/// mount's text and an artifact for each `.rs` one ([`script_mounts`]). `None` when the request runs here, or when a
/// read refuses a `.rs` file (the run in this process then refuses it, in the read's own words). `Err`: a refused
/// read of a run that carries a script, which never runs here.
pub(crate) fn rust_files_of(
    request: &Request,
    files: &StrategyFiles,
) -> Option<Result<Vec<(ProfileStrategy, StrategySource)>, String>> {
    let (tables, script) = child_route(request, files)?;
    let mut read = Vec::new();
    for mut table in tables {
        if let Err(e) = table.read_file(&files.roots) {
            return script.then(|| Err(e.message()));
        }
        let source = table.source.take()?;
        read.push((table, source));
    }
    Some(Ok(read))
}

/// **The model texts a run hands a mount's `.rs` file** (`source`, as the hub read it), by run id: each
/// `type = "model"` key the file's header declares, as the mount's own `params` name it, read
/// under `runs_root` (`vike_runs::read_model_text`: one run directory of this daemon's runs root, its fixed
/// `model.txt`, never a path the request spells). The jailed child reads no file, so the texts cross in its
/// start message and are put in place of the ids as the file is built (`loaded_file_builder`). Empty for a
/// file with no model key.
///
/// shortcut: only the request's own params are read, so a sweep axis over a model key names runs the child was
/// not handed and is refused by name there; read the axis values here when a model sweep is wanted.
///
/// # Errors
///
/// A model run that cannot be read, naming the key, the run and why: the run's strategy error.
pub(crate) fn model_texts_of(
    params: &Params,
    source: &StrategySource,
    runs_root: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let mut texts = BTreeMap::new();
    let Ok(header) = StrategyFileHeader::parse(&source.text) else {
        return Ok(texts);
    };
    header.with_model_texts(params, |run| {
        let text = vike_runs::read_model_text(runs_root, run).map_err(|e| e.to_string())?;
        texts.insert(run.to_string(), text.clone());
        Ok(text)
    })?;
    Ok(texts)
}

/// **One mount's run in a child, resolved ONCE before it runs** ([`resolve`]): the text the hub read, the artifact the
/// builder answered for a `.rs` file (its path under [`strategy_files_dir`]; `None` for a `.rhai` file, which the
/// child compiles from its text) and the model texts its keys read, which the child is handed. Its mount facts are not
/// here: the child states them from the request ([`facts_of`]).
#[derive(Debug)]
pub(crate) struct RustRun {
    pub(crate) source: StrategySource,
    pub(crate) artifact: Option<String>,
    pub(crate) models: BTreeMap<String, String>,
    /// Whether the text is the LIBRARY's own file, untouched ([`untouched_library`]): what may answer, and be answered
    /// by, every user's identical run (`crate::backtesthub_server`'s `answer_from_saved`).
    pub(crate) library: bool,
}

/// **Whether `source`, read for `file`, is the LIBRARY's own text of it**: the user's folder holds nothing by that
/// name (so the file read was the library's), and the library's file is still that very text. A user's copy, edited or
/// not, is the user's own.
fn untouched_library(roots: &StrategyRoots, file: &str, source: &StrategySource) -> bool {
    let Some(library) = roots.library.as_deref() else { return false };
    roots.resolve(file).is_ok_and(|path| {
        path.starts_with(library)
            && std::fs::read(&path)
                .is_ok_and(|bytes| vike_hub_protocol::hash::sha256_hex(&bytes) == source.sha256)
    })
}

/// `request`'s files read ([`rust_files_of`]), each `.rs` one built ([`ensure_built`]) and its model texts read
/// ([`model_texts_of`]) ONCE, one [`RustRun`] per mount in mount order, for the run and for the key an identical
/// request is answered by (`crate::backtesthub_server`'s `answer_from_saved`): `None` for a request this process runs
/// itself, `Err` the refusal its run answers instead (a refused read of a run with a script, a file that does not
/// build, a builder that is down, a model run that does not read: the first mount's that fails). Empty for a script
/// the request carries.
pub(crate) fn resolve(
    request: &Request,
    study: &StudyDirs,
) -> Option<Result<Vec<RustRun>, String>> {
    let tables = rust_files_of(request, &study.strategies)?;
    Some(tables.and_then(|tables| {
        tables
            .into_iter()
            .map(|(table, source)| {
                let library = untouched_library(&study.strategies.roots, &table.file, &source);
                if matches!(table.language(), Ok(StrategyFileLanguage::Rhai)) {
                    let models = BTreeMap::new();
                    return Ok(RustRun { source, artifact: None, models, library });
                }
                let artifact = Some(ensure_built(&table.file, &source, table.sdk)?);
                let models = model_texts_of(&table.params, &source, &study.runs_root)?;
                Ok(RustRun { source, artifact, models, library })
            })
            .collect()
    }))
}

/// What the builder answered for a file (or a study, `crate::study_sandbox::StudyBuilder`): the sha256 of its text,
/// and its artifact's path under the builds directory, `sdk-N/<folder>/<sha256>.so` (decision 0296: the SDK it built
/// against and its build folder), which the sandboxed child checks by its shape (`vike_strategy_sandbox::artifact_of`);
/// and the CPU of the build, in milliseconds, its asker is chargeable for (0: a cache hit, a work directory's first
/// build), which a run's job adds to its own ([`ensure_built`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltFile {
    pub sha256: String,
    pub artifact: String,
    pub cpu_ms: u64,
}

/// How this process asks the strategy builder for a file's artifact: `(path, text, sdk)` in, what it
/// built ([`BuiltFile`]) out, or the refusal with its id (the builder's own, a compile's
/// `strategy.build.compile_failed`), which this process renders once where a person reads it. `sdk` is a
/// backtest profile's `[strategy] sdk` override, or a Studio's pick (decision 0296); `None` builds as the
/// file says. Blocking for as long as the build takes.
pub type FileBuilder =
    Box<dyn Fn(&str, &str, Option<u32>) -> Result<BuiltFile, CarriedRefusal> + Send + Sync>;

/// The builder this process asks (plan 2b §3: the process that needs a file built asks the builder). Set
/// once by the composition root (`crates/vike-backend/src/main.rs`'s `backtesthub_main`: the builder's client is a
/// crate this one cannot name); absent, a file is run only when its artifact is already built.
static FILE_BUILDER: std::sync::OnceLock<FileBuilder> = std::sync::OnceLock::new();

/// Ask `build` for every `.rs` file this process runs, before its child starts (the first call wins).
pub fn use_builder(build: FileBuilder) {
    let _ = FILE_BUILDER.set(build);
}

/// This daemon's own device key (`server/backtesthub`) as its boot read it before the fence closed `keys.db` (row
/// 1.3, `vike_boot::Booted::device_key`), the fault kept as its words: what the builder's client signs a strategy's
/// or a study's build with (`vike_strategy_builder::client::device_key`). Unset when the boot read none (the fence
/// off, a one-shot run): the client reads the store at each build.
static BOOTED_DEVICE_KEY: std::sync::OnceLock<
    Result<Option<vike_secrets::access::DeviceKeyRow>, String>,
> = std::sync::OnceLock::new();

/// Hold the boot's read of this daemon's device key for its builds (the first call wins).
pub(crate) fn hold_device_key(read: Result<Option<vike_secrets::access::DeviceKeyRow>, String>) {
    let _ = BOOTED_DEVICE_KEY.set(read);
}

/// The read [`hold_device_key`] held, `None` when the boot read none.
pub fn booted_device_key()
-> Option<&'static Result<Option<vike_secrets::access::DeviceKeyRow>, String>> {
    BOOTED_DEVICE_KEY.get()
}

/// This process's build, the first frame of every sandboxed child's pipe (`wire`'s module doc), which the child
/// must match. Set once by the composition root (`crates/vike-backend/src/main.rs`'s `backtesthub_main`, with
/// `vike_buildinfo::summary`): a library links no `vike-buildinfo`. Absent, a `.rs` file's run is refused in words.
static PIPE_BUILD: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// State `build` first on every sandboxed child's pipe this process starts (the first call wins).
pub fn use_build(build: String) {
    let _ = PIPE_BUILD.set(build);
}

/// The build [`use_build`] stated, also the daemon's status block's (`None`: no composition root stated one).
pub(crate) fn this_build() -> Option<String> {
    PIPE_BUILD.get().cloned()
}

/// **A build of a text, rendered** (each step of the server's migrate, `crate::strategy_migrate`; a Studio's Build
/// goes through [`build_file`] there, decision 0288's amendment of 2026-11-16): `text` built
/// as the file `file` by the builder this process asks, the text's sha256 out, or the builder's refusal as it
/// came, rendered with its one id (the compiler's diagnostics verbatim under `strategy.build.compile_failed`:
/// the `Error` text is the last carrier, so Studio and the CLI show it as it is), against `sdk` when the Studio
/// picked one. Blocking for as long
/// as the build takes. Refused in words when no builder is set: a daemon started outside `vike-backend`
/// reaches none.
pub(crate) fn build_text(file: &str, text: &str, sdk: Option<u32>) -> Result<String, String> {
    build_file(file, text, sdk).map(|built| built.sha256).map_err(|refusal| refusal.rendered())
}

/// [`build_text`]'s ask with the refusal kept whole and the artifact answered: what a Build is answered with
/// (`crate::strategy_migrate`'s `answer`, whose move of a retired pin carries the pin's refusal whole). Refused in
/// words when no builder is set.
pub(crate) fn build_file(
    file: &str,
    text: &str,
    sdk: Option<u32>,
) -> Result<BuiltFile, CarriedRefusal> {
    let Some(build) = FILE_BUILDER.get() else {
        return Err(CarriedRefusal::from(
            "BuildStrategyFile refused: this backtesthub reaches no strategy builder (it was \
                    started outside `vike-backend`, which hands it the builder's client). Run \
                    `vike-backend backtesthub --addr`.",
        ));
    };
    let built = build(file, text, sdk)?;
    BUILD_CPU_MS.with(|spent| spent.set(spent.get().map(|ms| ms.saturating_add(built.cpu_ms))));
    Ok(built)
}

thread_local! {
    /// The chargeable CPU of the builds [`build_file`] answered on this thread inside [`metering_builds`], in
    /// milliseconds: `None` outside one.
    static BUILD_CPU_MS: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// **Run `work`, counting the chargeable CPU of every build [`build_file`] answers on this thread meanwhile** (a
/// Build or a migrate outside a job, decision 0330: settled to its caller's tariff when any compiled), in
/// milliseconds. shortcut: a build the builder refuses (a compile error) carries no CPU, so it is never counted; count
/// it once the builder's refusal states its CPU.
pub(crate) fn metering_builds<R>(work: impl FnOnce() -> R) -> (R, u64) {
    let before = BUILD_CPU_MS.replace(Some(0));
    let answer = work();
    let spent = BUILD_CPU_MS.replace(before).unwrap_or(0);
    (answer, spent)
}

/// The file's artifact built against `sdk` (`None`: as the file says), or found in the builder's cache
/// (the same text is one artifact), when a builder is set: the run WAITS for it. `Ok` is the artifact's
/// path under the builds directory ([`BuiltFile::artifact`]), the child's argument. `Err` is the builder's
/// refusal (the compiler's diagnostics, an SDK the file cannot build against, a missing key, a builder
/// that is down), which the run answers instead of starting a child. With no builder set, the artifact
/// already built from the text is the one run ([`already_built`]), and a named SDK is refused: only the
/// builder can say which SDK an artifact came from. The build's chargeable CPU ([`BuiltFile::cpu_ms`]) is added to the
/// job this thread works for (`crate::backtesthub_server::jobs::Job::built`).
pub(crate) fn ensure_built(
    file: &str,
    source: &StrategySource,
    sdk: Option<u32>,
) -> Result<String, String> {
    let Some(build) = FILE_BUILDER.get() else {
        if let Some(sdk) = sdk {
            return Err(format!(
                "strategy.sdk = {sdk} asks for a build against that SDK, and this backtesthub \
                 reaches no strategy builder (it was started outside `vike-backend`, which hands it \
                 the builder's client)"
            ));
        }
        return already_built(&strategy_files_dir(), &source.sha256).ok_or_else(|| {
            format!(
                "strategy.file {file:?} is not built, and this backtesthub reaches no strategy \
                 builder (it was started outside `vike-backend`, which hands it the builder's client)"
            )
        });
    };
    let built = build(file, &source.text, sdk)
        .map_err(|e| format!("strategy.file {file:?} could not be built: {}", e.rendered()))?;
    // A build that compiled is its run's job's CPU (the research-cloud units spec's 2.2 c).
    if let Some(job) = crate::backtesthub_server::jobs::running() {
        job.built(built.cpu_ms);
    }
    if built.sha256 != source.sha256 {
        return Err(format!(
            "strategy.file {file:?}: the builder built text hashing to {}, and this hub read {}",
            built.sha256, source.sha256
        ));
    }
    Ok(built.artifact)
}

/// The artifact already built from text hashing to `sha256` under `builds`, by its path there
/// (`sdk-N/<folder>/<sha256>.so`, two folders down: a folder of the layout before SDKs is never run),
/// the last in name order. `None` when none holds one.
///
/// shortcut: with several SDKs holding the text the last path in name order wins, not the SDK the file
/// would resolve to; a process with no builder is a test's, and one SDK's folder is all it holds.
fn already_built(builds: &Path, sha256: &str) -> Option<String> {
    let names = |dir: &Path| -> Vec<String> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect()
    };
    names(builds)
        .into_iter()
        .flat_map(|sdk| {
            names(&builds.join(&sdk))
                .into_iter()
                .map(move |folder| format!("{sdk}/{folder}/{sha256}.so"))
        })
        .filter(|relative| builds.join(relative).is_file())
        .max()
}

/// The mount facts mount `mount` of a backtest of `request` states, as JSON text: its symbol and interval ALONE
/// (`vike_model::params::MountFacts`'s doc: a live mount's venue, grid and commissions are not a backtest's): the profile
/// mount's ([`profile_mounts`]); nothing for a request that names none.
pub(crate) fn facts_of(request: &Request, mount: usize) -> String {
    let (symbol, interval) = match request {
        Request::Summarized(inner) => return facts_of(inner, mount),
        Request::RunBacktest(profile_toml)
        | Request::RunParamscanProfile { profile_toml, .. }
        | Request::RunWalkforwardProfile { profile_toml } => {
            match ProfileBacktest::from_toml_str_in(
                profile_toml,
                &vike_strategy::file::scan::StrategyRoots::mine_only(std::path::PathBuf::new()),
            ) {
                Ok(p) => {
                    let interval = p.data.interval.clone();
                    (
                        profile_mounts(p).into_iter().nth(mount).and_then(|(_, symbol)| symbol),
                        interval,
                    )
                }
                Err(_) => (None, String::new()),
            }
        }
        _ => (None, String::new()),
    };
    let facts = vike_model::params::MountFacts {
        symbol: symbol.filter(|s| !s.is_empty()).map(|s| vike_marketdata::Symbol::new(&s)),
        interval: vike_marketdata::interval::BarInterval::from_word(&interval),
        ..Default::default()
    };
    serde_json::to_string(&facts).unwrap_or_else(|_| "{}".to_string())
}

/// The strategy files of the process that LOADED the files, one per mount in mount order
/// ([`RustFileBuild::Loaded`]), `builds` and `mounts` side by side: each mount's builds (the simulator's, the
/// live core's a run with `run.events = "core"` builds through, `StrategyBuilder::with_core`, and the vector export a
/// run with `run.engine = "vector"` reads its signals through, `StrategyBuilder::with_vector`; or its load's refusal,
/// which the simulator's build and the vector export of that mount then answer) and the SDK its artifact was built against, which the run's results
/// record, over THAT mount's facts ([`facts_of`]), the text the hub read and the model texts it read for that text's
/// model keys ([`model_texts_of`]). `builds` holds the `.rs` mounts' alone ([`script_mounts`]): a `.rhai` mount, a
/// portfolio's beside them or every mount of a run of scripts alone, is the text the hub read, which the run compiles
/// here.
pub(crate) fn loaded_strategy_files(
    request: &Request,
    builds: Vec<(Result<StrategyFileBuilds, CarriedRefusal>, Option<u32>)>,
    mounts: Vec<(String, BTreeMap<String, String>)>,
) -> StrategyFiles {
    // Each mount's table ([`script_mounts`]'s walk): whether it runs a script, and its file as the profile names it,
    // which the core build's refusal of a file that created nothing names.
    let tables = strategies_of(request, &StrategyRoots::mine_only(PathBuf::new()));
    let mut builds = builds.into_iter();
    let mounts = mounts
        .into_iter()
        .enumerate()
        .map(|(mount, (text, models))| {
            // A `.rhai` mount takes no build: the next one is the next `.rs` mount's.
            let script = tables.get(mount).is_some_and(runs_a_script);
            let Some((build, sdk)) = (if script { None } else { builds.next() }) else {
                return LoadedMount { builder: None, text, sdk: None };
            };
            let builder = match build {
                Ok(builds) => {
                    // A file with no model key crosses its params untouched.
                    let header = StrategyFileHeader::parse(&text)
                        .ok()
                        .filter(|header| header.model_keys().next().is_some());
                    let file =
                        tables.get(mount).map(|table| table.file.clone()).unwrap_or_default();
                    loaded_file_builder(builds, file, facts_of(request, mount), header, models)
                }
                Err(refusal) => {
                    let refused = move || {
                        HarnessError::from(RefusalBacktestProfile::StrategyFileLoadRefused {
                            refusal: refusal.clone(),
                        })
                    };
                    // A vector export too, answering the same: a run of the vectorized kernel asks for the export
                    // before it builds, and a file that did not load is refused as that, never as one with no export.
                    let vector = refused.clone();
                    StrategyBuilder::new(move |_| Err(refused())).with_vector(Arc::new(
                        move |_: &[vike_marketdata::Bar], _: &Params| Err(vector()),
                    ))
                }
            };
            LoadedMount { builder: Some(builder), text, sdk }
        })
        .collect();
    StrategyFiles {
        roots: vike_strategy::file::scan::StrategyRoots::mine_only(PathBuf::new()),
        rust: RustFileBuild::Loaded(mounts),
        local_profile_dir: None,
    }
}

/// The program a child runs: this executable unless a test pointed it elsewhere (a research study's
/// child too, `crate::study_sandbox::runner`).
pub(crate) fn program() -> std::io::Result<PathBuf> {
    #[cfg(feature = "test-support")]
    if let Some(program) = TEST_PROGRAM.get() {
        return Ok(program.clone());
    }
    std::env::current_exe()
}

#[cfg(feature = "test-support")]
static TEST_PROGRAM: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Wait until the child this thread's last answered sandboxed run left exiting is reaped (`relay`'s reaper): a
/// measurement times each run from no child alive and counts its child's usage once it is reaped. `test-support` only.
#[cfg(feature = "test-support")]
pub fn wait_for_the_last_child() {
    relay::wait_for_the_last_reap();
}

/// Run every sandboxed child of this process as `program` (a test hands it `vike-backend`'s binary; in
/// production the child is this executable). `test-support` only; the first call wins.
#[cfg(feature = "test-support")]
pub fn use_program(program: PathBuf) {
    let _ = TEST_PROGRAM.set(program);
}

/// **The parent's half over two streams a test holds** (`test-support` only): `request` handed to the child at the
/// far end of `to_child`/`from_child`, its history answered from `store` and no model text, exactly as
/// [`run_in_child`]'s relay serves a spawned child's pipes; the bulk through `bulk` when given (the child half then
/// holds its file: [`bulk::Bulk::child_file`]). The answer, with the trades and the whole curve a
/// summarized single run held (empty when the child sent its event log in the curve's place, `pinned_log`: a store
/// that stamps no day, as a memory store, never pins one), or why the relay stopped. What
/// `tests/sandbox_child_memory.rs` drives. The test owns
/// the far end, so nothing is killed when the relay ends with an answer unwritten: the far end must read them all.
#[cfg(feature = "test-support")]
pub fn relay_over(
    to_child: &mut (impl Write + Send),
    from_child: &mut impl Read,
    build: &str,
    request: &Request,
    text: &str,
    store: &(dyn HistoryStore + Send + Sync),
    bulk: Option<&bulk::Bulk>,
) -> Result<(Response, Vec<vike_model::Trade>, vike_runs::RunEquityCurve), String> {
    let models = BTreeMap::new();
    let answered = relay::relay_witnessed(
        to_child,
        from_child,
        build,
        request,
        vec![(text, &models)],
        store,
        &|| {},
        None,
        None,
        bulk,
    )
    .map_err(|stopped| stopped.why)?;
    Ok((answered.response, answered.trades, answered.curve))
}

/// Run `request` in ONE sandboxed child loading every mount's artifact (`runs`, one per `.rs` mount in mount order, as
/// [`resolve`] answered them: each the artifact built from its `source`, its path under [`strategy_files_dir`], and its
/// model keys' texts, [`model_texts_of`]), its history read from `store`; `client_gone` set kills the child. A child that
/// fails is a strategy error naming why, its exit and its last words. Where the jail cannot be applied
/// (not Linux, an older kernel, a unit without `@sandbox`) the child says so by name and loads nothing: the
/// run's strategy error carries that sentence. Beside the answer: the saved run a summarized run of the file left
/// (`crate::backtesthub_server::saved_run::StudioRun`), sent up in its own frame. `witness`, when given, records every
/// read the relay answers with its witness ([`witness::ReadWitnesses`]: a request that may be answered from its saved
/// run later).
pub(crate) fn run_in_child(
    request: &Request,
    runs: &[RustRun],
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
    witness: Option<&witness::ReadWitnesses>,
) -> (Response, Option<StudioRun>) {
    match child_answer(request, runs, store, client_gone, None, witness) {
        Ok(answered) => (answered.response, answered.studio_run),
        Err(answer) => (*answer, None),
    }
}

/// **A `Request::Summarized` run of a `.rs` file** (`summarized`, the request itself): the child runs the
/// wrapped request and summarizes it with `crate::run_summary`'s one summarizer, streaming each point's
/// summary and trades ([`serve_child`]); THIS process holds them (`crate::run_summary::hold_summary`), as
/// it holds an in-process summarized run's, a single run's event log in its curve's place when the child sent one
/// ([`pinned_log`]), stamped with `build`, this daemon's, under `job` (`crate::run_summary::HeldAs`). `runs`, `witness`
/// and the saved run beside the answer as [`run_in_child`]'s.
pub(crate) fn run_summarized_in_child(
    summarized: &Request,
    runs: &[RustRun],
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
    build: Option<&str>,
    witness: Option<&witness::ReadWitnesses>,
    job: Option<crate::run_summary::HeldAs<'_>>,
    strategies: &StrategyRoots,
) -> (Response, Option<StudioRun>) {
    match child_answer(summarized, runs, store, client_gone, None, witness) {
        Ok(answered) => hold_from_child(answered, summarized, build, job, strategies),
        Err(answer) => (*answer, None),
    }
}

/// **A summarized PROFILE search of a `.rs` file** (`summarized`, `Request::Summarized` around
/// `Request::RunParamscanProfile`, decision 0078's amendment of 2026-11-19): the child runs the search and hands up each
/// row, best first, one a frame (its summary and its whole JSON, [`serve_child`]); `save` writes each row's JSON into the
/// saved run as it arrives, and THIS process holds the summaries under `job` (`crate::run_summary::hold_paramscan`). No
/// frame carries more than one point, so the search has no point-count ceiling of the frame cap's; what it may write is
/// `save`'s caps (`crate::backtesthub_server::saved_run::MAX_SAVED_REPORT_BYTES`: past them the child is killed and the
/// cap is the answer). `runs` and `witness` as [`run_in_child`]'s.
pub(crate) fn run_paramscan_summary_in_child(
    summarized: &Request,
    runs: &[RustRun],
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
    save: &mut crate::backtesthub_server::saved_run::ParamscanSave<'_>,
    witness: Option<&witness::ReadWitnesses>,
    job: Option<crate::run_summary::HeldAs<'_>>,
) -> Response {
    match child_answer(summarized, runs, store, client_gone, Some(save), witness) {
        Ok(answered) => match answered.response {
            Response::ParamscanProfileSummary(summary) => {
                crate::run_summary::hold_paramscan(*summary, answered.rows, job)
            }
            other => other,
        },
        Err(answer) => *answer,
    }
}

/// [`run_summarized_in_child`]'s hold of what its child `answered` to `summarized`: the summary the client gets, its
/// run held here under `job`, and the saved run beside it.
///
/// A single run's saved run came up with NO trade ledger (`pipe_store::PipeHistStore::send_studio_run` keeps it in the
/// child): a run held under a job is saved with every trade it holds (`crate::run_summary::saved_points_of`), which
/// stands for the ledger, and one held under none gets the ledger made HERE from the trades its held parts carried,
/// the bounded prefix the child's was (`vike_runs::RunTrades::bounded`). Either only where the run's profile keeps its
/// trade list, which this process reads off the request it sent (`crate::run_summary::summary_terms`, over
/// `strategies`), as the child did: the child sent no trade of a run that keeps none.
fn hold_from_child(
    answered: relay::Answered,
    summarized: &Request,
    build: Option<&str>,
    job: Option<crate::run_summary::HeldAs<'_>>,
    strategies: &StrategyRoots,
) -> (Response, Option<StudioRun>) {
    let relay::Answered { response, trades, curve, mut log, mut studio_run, summary, .. } =
        answered;
    let trades_kept = match summarized {
        Request::Summarized(inner) => crate::run_summary::summary_terms(inner, strategies)
            .is_ok_and(|terms| terms.trades_kept),
        _ => false,
    };
    let trades = trades_kept.then_some(trades);
    if job.is_none()
        && let Some(trades) = &trades
        && let Some(StudioRun { answer: Response::Report(report), .. }) = studio_run.as_mut()
        && let ReportKindWire::Backtest(single) = &mut report.kind
    {
        single.trade_ledger = Some(vike_runs::RunTrades::bounded(trades));
    }
    // The child stamped the days; the build is this daemon's, as `equity_log::stamp` records it here.
    if let Some(held) = &mut log {
        held.log.recipe.build = build.map(str::to_string);
        // The profile this process SENT, not the child's copy: a `RunBacktest`'s text is the profile itself.
        if let Request::Summarized(inner) = summarized
            && let Request::RunBacktest(sent) = &**inner
        {
            held.profile_toml.clone_from(sent);
        }
    }
    let summary = crate::run_summary::summary_from_child(summary, response, trades, curve, log);
    (crate::run_summary::hold_summary(summary, job), studio_run)
}

/// `request` answered by a sandboxed child (see [`run_in_child`]), or the refusal it ended with, in its words; a
/// summarized search's rows written by `save` as they come up, each read recorded with its witness in `witness` when
/// given.
fn child_answer(
    request: &Request,
    runs: &[RustRun],
    store: &Arc<dyn HistoryStore + Send + Sync>,
    client_gone: Option<&AtomicBool>,
    save: Option<&mut crate::backtesthub_server::saved_run::ParamscanSave<'_>>,
    witness: Option<&witness::ReadWitnesses>,
) -> Result<relay::Answered, Box<Response>> {
    let refused = |refusal: RefusalBacktesthubRun| Box::new(Response::Refused(refusal.into()));
    let Some(build) = PIPE_BUILD.get() else {
        return Err(refused(RefusalBacktesthubRun::SandboxUnstarted));
    };
    let outcome = match program() {
        Ok(program) => relay::run(
            &program,
            build,
            request,
            &strategy_files_dir(),
            runs,
            store.as_ref(),
            client_gone,
            save,
            witness,
        ),
        Err(e) => relay::Outcome::Failed(format!(
            "the strategy sandbox could not be started: this program's path is unknown ({e})"
        )),
    };
    match outcome {
        relay::Outcome::Answer(answered) => Ok(*answered),
        // The job's cancel (`crate::backtesthub_server`'s jobs), its frame as every other route's.
        relay::Outcome::Cancelled => {
            let cancelled = vike_backtesthub_client::refusals::RefusalBacktesthub::Cancelled {
                stopped: "its strategy sandbox was killed".to_string(),
            };
            Err(Box::new(Response::Refused(cancelled.into())))
        }
        relay::Outcome::Failed(why) => Err(refused(RefusalBacktesthubRun::Strategy { why })),
    }
}

/// **The sandboxed child's half**: its build out and the parent's checked (another build is refused in words on
/// stderr, exit 3: `wire`'s module doc), then read ONE request from `input`, answer it with this crate's own dispatch
/// over the history piped from the parent, and write the answer to `output` (a `Request::Summarized` run
/// summarized here, its held parts written first: [`run_summarized_in_child`]). `region`: the memory the parent
/// shares with this child for the bulk ([`bulk`]'s module doc), when it handed one. `builds` holds, per artifact the
/// child was named (one per `.rs` mount, in mount order), the strategy file it loaded (built for the simulator and for
/// the live core, [`StrategyFileBuilds`]), or the jail's or the load's
/// refusal, the jail's id kept (it becomes the run's strategy error, at the point the run builds that mount's
/// strategy: `vike_backtest::run::refusals::RefusalBacktestProfile::StrategyFileLoadRefused`), and the
/// numbered SDK its artifact was built against (`None` for a development tree's), which the run's results record; a
/// start message naming another count of `.rs` mounts ([`script_mounts`]) is refused on stderr, exit 3. `identity` is
/// this binary's build (`vike_buildinfo::summary`, handed in by the composition root).
///
/// A child named NO artifact runs a Rhai script (the module doc's "A Rhai script goes the same way"), and so does one
/// whose portfolio has a `.rhai` mount beside its `.rs` ones: it installs the user indicators the parent sent, compiled
/// here, before anything builds a script, and outside the script output (so an indicator's top level writes where the
/// parent's install wrote it, never into the run's file). Every script this child builds then writes to its stderr
/// (`vike_rhai::ScriptOutput::to_stderr`), which the parent keeps. A portfolio's script never runs where every build
/// is refused, which is what a jail that did not apply leaves: exit 3, the refusal on stderr.
///
/// The multicall dispatcher hands this to `vike_strategy_sandbox::run` as its `BacktestServe`.
pub fn serve_child(
    mut input: Box<dyn Read + Send>,
    mut output: Box<dyn Write + Send>,
    region: Option<std::fs::File>,
    identity: &str,
    builds: Vec<(Result<StrategyFileBuilds, CarriedRefusal>, Option<u32>)>,
) -> ExitCode {
    // This build first, then the parent's checked: the frames after it are positional (`wire`'s module doc).
    let checked = child_pipe::send_build(&mut output, identity)
        .and_then(|()| child_pipe::check_build(&mut input, identity, "the backtesthub"));
    if let Err(e) = checked {
        eprintln!("strategy-sandbox: {e}");
        return ExitCode::from(3);
    }
    let first: wire::ChildRequest<Request, String, BTreeMap<String, String>> =
        match child_pipe::read_message(&mut input) {
            Ok(first) => first,
            Err(e) => {
                eprintln!("strategy-sandbox: no request on the protocol channel: {e}");
                return ExitCode::from(3);
            }
        };
    // One artifact per `.rs` mount: a `.rhai` mount crosses as its text alone.
    let scripts =
        script_mounts(&first.request).into_iter().take(first.mounts.len()).filter(|s| *s).count();
    if !builds.is_empty() && first.mounts.len() - scripts != builds.len() {
        eprintln!(
            "strategy-sandbox: the backtesthub sent {} mount(s), {scripts} of them `.rhai`, and this child \
             was named {} artifact(s)",
            first.mounts.len(),
            builds.len()
        );
        return ExitCode::from(3);
    }
    // No script runs unjailed: where the jail did not apply, every build carries its refusal
    // (`crates/vike-strategy-sandbox/src/lib.rs`'s `backtest_verb`), so a portfolio that also runs a script ends here,
    // as a run of scripts alone ends there. Every `.rs` load refused under a jail ends here too: that run fails anyway.
    if scripts > 0
        && let Some((Err(refusal), _)) = builds.first()
        && builds.iter().all(|(build, _)| build.is_err())
    {
        eprintln!("strategy-sandbox backtest: {}", refusal.rendered());
        return ExitCode::from(3);
    }
    if (builds.is_empty() || scripts > 0) && !first.indicators.is_empty() {
        let compiled = first.indicators.iter().filter_map(|(name, source)| {
            vike_rhai::compile_indicator(name, source)
                .inspect_err(|e| eprintln!("strategy-sandbox: indicator not loaded — {e}"))
                .ok()
        });
        if let Err(e) = vike_rhai::install_user_indicators(compiled.collect()) {
            eprintln!("strategy-sandbox: {e}");
        }
    }
    vike_rhai::ScriptOutput::set_current(Some(vike_rhai::ScriptOutput::to_stderr()));
    vike_backtest::search::paramscan::threads::install_paramscan_threads(Some(
        first.paramscan_threads,
    ));
    let study = StudyDirs {
        strategies: loaded_strategy_files(&first.request, builds, first.mounts),
        ..StudyDirs::working_directory()
    };
    let pipe = Arc::new(pipe_store::PipeHistStore::serving(
        &first.request,
        input,
        output,
        bulk::child_half(region),
    ));
    let store: Arc<dyn HistoryStore + Send + Sync> = pipe.clone();
    let answer = |request| {
        let (response, studio_run) = answer_here(request, &store, &study, None);
        (pipe_store::answer_frame(response), studio_run)
    };
    let (last, studio_run) = match first.request {
        // A summarized PROFILE search: each row goes up in its own frame, best first, its whole JSON beside its
        // summary, then the report's tail, then the header as the answer (`run_paramscan_summary_in_child`).
        request if is_paramscan_profile_summary(&request) => {
            let parts = paramscan_summary_parts(request, &store, &study, None, |row, json| {
                pipe.send_paramscan_row(row, json)
            });
            let response = match parts {
                Ok((summary, tail)) => match pipe.send_paramscan_tail(tail) {
                    Ok(()) => Response::ParamscanProfileSummary(Box::new(summary)),
                    Err(e) => {
                        eprintln!("strategy-sandbox: the search's tail could not be written: {e}");
                        return ExitCode::from(3);
                    }
                },
                Err(answer) => *answer,
            };
            (pipe_store::answer_frame(response), None)
        }
        // A SUMMARIZED run is summarized HERE, by `crate::run_summary`'s one summarizer, and what the parent
        // holds streams to it point by point ahead of the answer (`run_summarized_in_child`). The wrapped
        // request answers whole (`answer_whole_here`: a `RunBacktest` its run's result, not its report).
        Request::Summarized(inner) => {
            match crate::run_summary::summary_terms(&inner, &study.strategies.roots) {
                Ok(terms) => {
                    // Summarized over the full records the run holds HERE, so nothing more crosses the pipe.
                    let (whole, mut studio_run, held) =
                        answer_whole_here(*inner, &store, &study, None);
                    let mut summary = crate::run_summary::summarize_answer(whole, held, terms);
                    pinned_log(&mut summary, studio_run.as_mut(), store.as_ref());
                    match pipe.send_summary(summary) {
                        Ok(last) => (last, studio_run),
                        Err(e) => {
                            eprintln!("strategy-sandbox: the summary could not be written: {e}");
                            return ExitCode::from(3);
                        }
                    }
                }
                Err(refusal) => (pipe_store::answer_frame(Response::Refused(refusal.into())), None),
            }
        }
        request => answer(request),
    };
    // The saved run a summarized run left goes up ahead of the answer. One past the frame cap, of which nothing was
    // written, is refused in the answer's place, by its size: the user reads why the run was not saved
    // (`backtest.run.saved_run_too_large`), where it was answered once with no saved run and a line on stderr.
    let last = match studio_run.map(|run| pipe.send_studio_run(run)) {
        Some(Ok(Some(bytes))) => {
            let limit = u64::from(vike_hub_protocol::frame::MAX_FRAME_LEN);
            let refused = RefusalBacktesthubRun::SavedRunTooLarge { bytes, limit };
            pipe_store::answer_frame(Response::Refused(refused.into()))
        }
        Some(Err(e)) => {
            eprintln!("strategy-sandbox: the summarized run will not be saved: {e}");
            last
        }
        Some(Ok(None)) | None => last,
    };
    match pipe.send_last(last) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("strategy-sandbox: the answer could not be written: {e}");
            ExitCode::from(3)
        }
    }
}

/// **The pin check, made BEFORE the child chooses what to send** (decision 0078's amendment of 2026-11-19 on what the
/// hub holds). A summarized SINGLE run's event log (`run`'s, the saved run it left) is stamped with the parent store's
/// day stamps of the bars the run marked, asked through the pipe (`vike_backtest::run::equity_log::stamp`, the check
/// the hub made after the child until then, over `wire::StoreRead::BarDays`), and when the store PINS them all (every
/// day stamped, none provisional) it moves into `summary` ([`crate::run_summary::HeldLog`]) to go up in the whole
/// curve's place. Otherwise it is dropped and the curve goes up, which the saved run keeps, as when the hub dropped it:
/// a log that came up is pinned, so the hub never drops one with no curve beside it. Any other summary, or a run that
/// left no log (a tick run, a file's bars, a log its own check refused), sends what it always sent.
fn pinned_log(
    summary: &mut crate::run_summary::Summary,
    run: Option<&mut StudioRun>,
    store: &dyn HistoryStore,
) {
    let (crate::run_summary::Summary::Run(_, _, _, held), Some(run)) = (summary, run) else {
        return;
    };
    let Some(mut log) = run.equity_log.take() else { return };
    if vike_backtest::run::equity_log::stamp(&mut log.recipe, store, None) {
        let log = crate::run_summary::HeldLog::new(run.profile_toml.clone(), log);
        *held = Some(Box::new(log));
    }
}

#[cfg(test)]
#[path = "strategy_sandbox_tests.rs"]
mod strategy_sandbox_tests;

#[cfg(test)]
#[path = "strategy_sandbox/log_not_curve_tests.rs"]
mod log_not_curve_tests;

#[cfg(test)]
#[path = "strategy_sandbox/in_flight_tests.rs"]
mod in_flight_tests;

#[cfg(test)]
#[path = "strategy_sandbox/tick_columns_tests.rs"]
mod tick_columns_tests;

#[cfg(test)]
#[path = "strategy_sandbox/tick_run_tests.rs"]
mod tick_run_tests;

#[cfg(test)]
#[path = "strategy_sandbox/mixed_portfolio_tests.rs"]
mod mixed_portfolio_tests;

#[cfg(test)]
#[path = "strategy_sandbox/vector_export_tests.rs"]
mod vector_export_tests;
