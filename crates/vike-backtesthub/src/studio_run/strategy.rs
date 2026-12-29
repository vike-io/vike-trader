//! The strategy FILES of the hub's folder: where a profile's `[strategy]` file is read, saved, listed and built. A
//! `.rs` file is built only in the sandboxed child that loaded it ([`RustFileBuild::Loaded`]); this crate links no
//! loader. (The Studio spec that a run's table was built from here, `build_strategy`, an editor buffer included, went with the Studio's
//! verbs, the research-cloud plan's row 5.4: an unsaved buffer runs as a draft FILE, `vike_strategy::file::draft`.)

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use vike_backtest::HarnessError;
use vike_backtest::run::profile::ProfileStrategy;
use vike_backtest::run::refusals::RefusalBacktestProfile;
use vike_backtest::run::strategy_builder::{StandIn, StrategyBuilder, vector_signals_of};
use vike_backtesthub_client::proto::{StrategyFileBuildWire, WireStrategyFile};
use vike_backtesthub_client::refusals::RefusalBacktesthubStrategyFile;
use vike_core::LiveBroker;
use vike_marketdata::Bar;
use vike_model::Strategy;
use vike_model::params::Params;
use vike_simulator::OrderBrokerSimulator;
use vike_strategy::file::StrategyFileHeader;
use vike_strategy::file::scan::{StrategyFileLanguage, StrategyRoots};

/// The settings directory THIS process's boot answered (`crate::backtest_cli::run`, the one root of this
/// crate that boots), declared once before any request is served: `Some(None)` is a boot that found no
/// project. First declaration wins.
static BOOTED_SETTINGS_DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// Declare the settings directory the boot answered, so [`strategy_files_dir`] and
/// `crate::study_sandbox::studies_root` derive from it instead of walking again. Called once, by the
/// booted root, before it serves or runs anything; a later call changes nothing.
pub fn declare_booted_settings_dir(settings_dir: Option<PathBuf>) {
    let _first_wins = BOOTED_SETTINGS_DIR.set(settings_dir);
}

/// **The strategy folders of the project whose settings directory is `settings_dir`**: the user's own
/// (`<project>/users/local/strategies`) and the library behind it
/// (`vike_paths::state_path::library_strategies_dir`). With no project both are relative to the working
/// directory, as every other default of this crate is.
pub fn strategy_roots(settings_dir: Option<&Path>) -> StrategyRoots {
    StrategyRoots::of_project(
        &vike_paths::state_path::project_root_beside(settings_dir).unwrap_or_default(),
    )
}

/// The user's home, `<project>/users/local`, beside the boot's declared settings directory: `None` when no
/// boot declared one (a process that runs no boot), `Some(None)` when the boot found no project.
pub(crate) fn booted_home_dir() -> Option<Option<PathBuf>> {
    BOOTED_SETTINGS_DIR
        .get()
        .map(|dir| vike_paths::state_path::user_home_beside(None, dir.as_deref()))
}

/// `<project>/user_data` beside the boot's declared settings directory: `None` when no boot declared
/// one (a process that runs no boot), `Some(None)` when the boot found no project.
pub(crate) fn booted_user_data_dir() -> Option<Option<PathBuf>> {
    BOOTED_SETTINGS_DIR
        .get()
        .map(|dir| vike_paths::state_path::user_data_dir_beside(None, dir.as_deref()))
}

/// Where a `.rs` strategy file's built artifact is looked up (by the sandboxed child, under the build
/// folder only it can name): `<project>/user_data/strategy-builds`.
///
/// ⚠ **In a booted process the project is the BOOT's** ([`declare_booted_settings_dir`]): the
/// `--addr` daemon and every one-shot `backtest` arm declare it before anything is served, so a
/// daemon booted with `VIKE_SETTINGS_DIR` pointing somewhere other than its working directory loads
/// its strategy files from the project it booted into, not the one its working directory sits
/// above. Only a process that runs NO boot (`vike-study`, an in-process test server) falls back to
/// `vike_paths::state_path`'s ordinary project walk from its working directory — there is no first
/// answer for that walk to disagree with.
///
/// The last fallback is the plain relative path, which is what the builder service's own out-dir
/// setting already defaults to: with no project there is nothing to resolve, and refusing outright
/// would turn "no project" into a different failure from the `LoadError::Missing` a caller is about
/// to get anyway — with a worse message.
#[must_use]
pub fn strategy_files_dir() -> PathBuf {
    match booted_user_data_dir() {
        Some(Some(user_data)) => user_data.join(vike_paths::state_path::STRATEGY_BUILDS_SUBDIR),
        Some(None) => strategy_files_dir_from(None),
        None => strategy_files_dir_from(std::env::current_dir().ok().as_deref()),
    }
}

/// [`strategy_files_dir`] with the working directory supplied — `None` meaning "this process has none"
/// (a deleted or unreadable CWD, which `std::env::current_dir` reports as an error).
///
/// ⚠ **Split out so the FALLBACK branch can be proved rather than assumed.** The test that used to
/// cover it handed the resolver a temp directory and asserted `None` only *if* the resolver
/// happened to answer `None` — a conditional assertion, so the fallback was still reachable by
/// nothing. It cannot be made unconditional against a real filesystem either: the walk climbs to
/// `/`, and no test can promise that no ancestor of a temp directory carries a project marker.
/// Passing `None` here is the one input that reaches the fallback deterministically, on every box.
pub(super) fn strategy_files_dir_from(cwd: Option<&Path>) -> PathBuf {
    cwd.and_then(vike_paths::state_path::user_strategy_files_dir).unwrap_or_else(|| {
        PathBuf::from(vike_paths::state_path::PROJECT_USER_DATA_DIR)
            .join(vike_paths::state_path::STRATEGY_BUILDS_SUBDIR)
    })
}

/// The loaded strategy file a sandboxed child builds from: a strategy over a params table (TOML text)
/// and the run's mount facts (JSON text, `vike_model::params::MountFacts`, `ABI_VERSION` 9), or the
/// file's own refusal of those params in its words (its `refuse` export, asked before any strategy
/// exists). The child's own crate (`vike-strategy-sandbox`) makes it from the loader; this crate links no
/// loader.
pub type StrategyFileBuild = Box<
    dyn Fn(&str, &str) -> Result<Box<dyn Strategy<OrderBrokerSimulator>>, String> + Send + Sync,
>;

/// [`StrategyFileBuild`] for a run on the live core (`run.events = "core"` or `"both"`, which build the same one): the
/// same loaded file's strategy as a core mount holds it (the child's crate hosts it on the core's own broker, in a slot
/// of the core's thread: `vike-strategy-sandbox`'s `StrategyThreadSlot`), behind the same refusal of its params. Its
/// third text is the strategy file's name, which its refusal of a file that created nothing names. Under `"both"` it
/// runs beside [`StrategyFileBuild`]'s strategy of the same file, each its own instance.
pub type StrategyFileBuildCore = Box<
    dyn Fn(&str, &str, &str) -> Result<Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>, String>
        + Send
        + Sync,
>;

/// [`StrategyFileBuild`] for a run of the vectorized kernel (`run.engine = "vector"`): the same loaded file's `vector`
/// export over the run's bars and the params table (TOML text), with no strategy created. In plain types, since the
/// child's crate names no harness type and this crate no loader: `Ok(Some(bytes))` is one signal byte a bar
/// (`vike_tactics::signal::Signal::byte`), `Ok(None)` a file that states no `vector`, `Err(Some(given))` an answer of
/// `given` signals, not one a bar, and `Err(None)` an export that panicked or could not read its params.
/// `vike_backtest::run::strategy_builder::vector_signals_of` reads each into signals or its refusal.
pub type StrategyFileBuildVector =
    Box<dyn Fn(&[Bar], &str) -> Result<Option<Vec<u8>>, Option<usize>> + Send + Sync>;

/// One loaded file's builds: the simulator's, the live core's beside it (`None`: a test's double that builds for
/// the simulator alone, so a run on the core (`run.events = "core"` or `"both"`) refuses it,
/// `RefusalBacktestProfile::RunEventsStrategyNoCore`), and its vector export (`None`: a double with none, so a run of
/// the vectorized kernel refuses it, `RefusalBacktestProfile::RunEngineStrategyNoVector`; the child hands one for
/// every file, and a file that states no `vector` says so when it is called).
pub type StrategyFileBuilds =
    (StrategyFileBuild, Option<StrategyFileBuildCore>, Option<StrategyFileBuildVector>);

/// The [`StrategyBuilder`] over a loaded file: each build hands `build` (a run on the live core, `run.events = "core"`
/// or `"both"`: `core`, when the file has that build, and `file`, the mount's strategy file; a run of the vectorized
/// kernel, `run.engine = "vector"`: `vector`, with the run's bars) the (overridden) params
/// table as TOML text and `facts_json`.
/// Params cross the C-ABI as TEXT, never as a `Params`: `toml::to_string` of the sorted table
/// (`crates/vike-config/tests/params_wire_identity.rs`'s `b_toml_document_bytes_are_identical` pins its bytes). An
/// empty table is an empty string. The file's refusal is the build's error, so a run refuses before it plans or reads
/// any data.
///
/// `header` is the file's, when it declares a `type = "model"` key: each such key's run id is replaced by
/// its text in `models` (by run id, what the hub read: `crate::strategy_sandbox::model_texts_of`) before the
/// params cross, and a run id `models` does not hold refuses the build. `None` hands the params over as they are.
pub fn loaded_file_builder(
    (build, core, vector): StrategyFileBuilds,
    file: String,
    facts_json: String,
    header: Option<StrategyFileHeader>,
    models: BTreeMap<String, String>,
) -> StrategyBuilder {
    let params_text = Arc::new(move |params: &Params| -> Result<String, HarnessError> {
        let with_models = match &header {
            Some(header) => Some(
                header
                    .with_model_texts(params, |run| {
                        models
                            .get(run)
                            .cloned()
                            .ok_or_else(|| RefusalBacktesthubStrategyFile::NoModel.to_string())
                    })
                    .map_err(|refusal| {
                        HarnessError::from(RefusalBacktestProfile::StrategyModelTextsRefused {
                            refusal,
                        })
                    })?,
            ),
            None => None,
        };
        toml::to_string(with_models.as_ref().unwrap_or(params)).map_err(|e| {
            HarnessError::from(RefusalBacktestProfile::StrategyParamsNotSerialized {
                e: e.to_string(),
            })
        })
    });
    let refused = |refusal: String| {
        HarnessError::from(RefusalBacktestProfile::StrategyFileBuildRefused { refusal })
    };
    let (text, facts) = (Arc::clone(&params_text), facts_json.clone());
    let mut builder =
        StrategyBuilder::new(move |params| build(&text(params)?, &facts).map_err(refused));
    if let Some(vector) = vector {
        let (text, file) = (Arc::clone(&params_text), file.clone());
        builder = builder.with_vector(Arc::new(move |bars: &[Bar], params: &Params| {
            vector_signals_of(&file, bars.len(), vector(bars, &text(params)?))
        }));
    }
    match core {
        Some(core) => builder.with_core(Arc::new(move |params: &Params| {
            core(&params_text(params)?, &facts_json, &file).map_err(refused)
        })),
        None => builder,
    }
}

/// **Where a profile's strategy FILE comes from**: the folders it is read under (the user's own, then the
/// library), how a `.rs` file is built in THIS process, and whether a profile may make this process open a file
/// it names.
#[derive(Debug, Clone)]
pub struct StrategyFiles {
    /// The user's folder (`vike_paths::state_path::strategies_dir_beside`) and the library behind it
    /// (`vike_paths::state_path::library_strategies_dir`): a file is read from the first that holds it,
    /// and saved to the user's.
    pub roots: StrategyRoots,
    /// How a `.rs` file is built here.
    pub rust: RustFileBuild,
    /// **`Some(dir)`: a profile may make this process open the files it names** (`data.file`,
    /// `[exchange.resolution] path`), a relative one under `dir`, the profile's own directory. Set by
    /// `crate::backtest_cli`'s `--request-stdin` alone: its request is its own operator's, on their own
    /// machine (`vike-trader backtest run --local`). `None`, every served daemon's, its sandboxed child's
    /// and every test server's: such a profile is refused (`crate::backtesthub_server`'s `wire_profile`).
    pub local_profile_dir: Option<PathBuf>,
}

/// How a `.rs` strategy file of a run is built in this process.
#[derive(Debug, Clone)]
pub enum RustFileBuild {
    /// Never here: a hub hands a `.rs` run to a sandboxed child, and a run that reaches this
    /// process anyway is refused (`ProfileStrategy::build`'s words).
    Sandboxed,
    /// The files the sandboxed child loaded, ONE PER MOUNT in mount order (one for a `[strategy]` run; a
    /// portfolio's `.rs` mounts each, decision 0281), looked up by mount
    /// ([`StrategyFiles::prepare_mount`]): two mounts of one file are two entries, because each builds
    /// over its own mount facts.
    Loaded(Vec<LoadedMount>),
    /// **Test support, never a door**: the file built in this process by a test's stand-in
    /// (`StrategyBuilder::stand_in`).
    StandIn(StandIn),
}

/// One mount's file as a sandboxed child loaded it ([`RustFileBuild::Loaded`]): a `.rs` file's builder (over
/// that mount's facts; `None` for a `.rhai` file, compiled from its text), and the text the hub read it as: the
/// child reads no folder, so the file's header checks and recorded sha256 are run over this text
/// (`ProfileStrategy::accept_text`), exactly as the hub's read would have run them. `sdk` is the numbered SDK
/// the artifact was built against (read off its path by the child's crate, `vike_strategy_sandbox::artifact_of`),
/// which every result of the run records.
#[derive(Debug, Clone)]
pub struct LoadedMount {
    pub builder: Option<StrategyBuilder>,
    pub text: String,
    pub sdk: Option<u32>,
}

impl StrategyFiles {
    /// A hub's: its folders, and no `.rs` file built in its process.
    pub fn hub(roots: StrategyRoots) -> Self {
        StrategyFiles { roots, rust: RustFileBuild::Sandboxed, local_profile_dir: None }
    }

    /// **Test support, never a door**: no folder, and every `.rs` file built by `build`, a test's
    /// stand-in (the library names no builder of its own).
    pub fn stand_in(build: StandIn) -> Self {
        StrategyFiles {
            roots: StrategyRoots::mine_only(PathBuf::new()),
            rust: RustFileBuild::StandIn(build),
            local_profile_dir: None,
        }
    }

    /// Every file of [`Self::roots`] with its states, as a Studio lists them
    /// (`Request::ListStrategyFiles`): the user's files and each library file the user holds no copy of
    /// (`StrategyRoots::scan`), with the path, build state and broken reason, plus the `edited` mark.
    ///
    /// shortcut: no sandbox probe reaches the list, so `cannot run here` is never listed; a run on a
    /// box without the sandbox is still refused by name. Upgrade when the hub holds that answer.
    ///
    /// shortcut: this process cannot name THIS release's build folder (only the loader's crate can,
    /// and a hub links none), so a `.rs` file's state is read from whichever build folder under the
    /// artifact directory holds its sha; the builder removes every other folder at its start and
    /// after each build. Upgrade when the folder's name moves to a crate both may link.
    pub fn listing(&self) -> Vec<WireStrategyFile> {
        let folders = build_folders();
        self.roots
            .scan(None, None)
            .files
            .into_iter()
            .map(|entry| WireStrategyFile {
                build: match (&entry.build, &entry.sha256) {
                    (Some(_), Some(sha)) => Some(build_wire(build_state_in(&folders, sha))),
                    _ => None,
                },
                broken: entry.header.err().unwrap_or_default(),
                edited: self.edited(&entry.path),
                file: entry.path,
            })
            .collect()
    }

    /// The `edited` mark: the user's copy of `relative` differs from its library twin
    /// (`vike_strategy::differs_from_shipped`). A library file the user holds no copy of, and a box with no
    /// library, carry no mark.
    fn edited(&self, relative: &str) -> bool {
        self.roots.library.as_deref().is_some_and(|library| {
            vike_strategy::differs_from_shipped(library, &self.roots.mine, Path::new(relative))
        })
    }

    /// **May `file` of the user's folder be written by this writer?** Never a name in the strategy library's spelling
    /// (`vendor/vike-strategies/…`, refused for every role); and the ONE verdict on a file a LIVE mount trades
    /// (`vike_backtesthub_client::strategy_save`, the owner's ruling of 2026-12-10), over the facts of `project`,
    /// the project this daemon serves (`<project>/settings`, whose profiles and runtime mounts name the files the
    /// trading daemon reads in the OWNER's folder: `vike_paths::state_path::strategies_dir_beside`), compared with the
    /// real file the save writes under [`StrategyRoots::mine`] (`vike_secrets::live_strategy::live_mounts_trading`), so
    /// a research-cloud user's own file of a traded name is no mount's. `user` is the connection's: a NAMED user's save
    /// (not `vike_hub_protocol::access::LOCAL_USER_ID`) lands in their own home, and every mount names a file of the
    /// owner's folder (`vike_strategy::file::scan::resolve` refuses an absolute path and `..` at every mount), so no
    /// live mount trades it and the box's live records are not read for it. `may_confirm`:
    /// the writer is a `trader`, an `admin` or the box's own key. Asked by the connection before [`Self::save_text`].
    ///
    /// # Errors
    /// The refusal, nothing written.
    pub fn live_save_verdict(
        &self,
        project: Option<&Path>,
        user: &str,
        file: &str,
        may_confirm: bool,
        confirm_live: bool,
    ) -> Result<(), vike_backtesthub_client::strategy_save::RefusalBacktesthubStrategySave> {
        let traded = match project {
            _ if user != vike_hub_protocol::access::LOCAL_USER_ID => Ok(Vec::new()),
            // The file this save writes, under THIS connection's folder: a cloud user's own file is not the owner's.
            // The detail names the box's own paths: it goes to the log, and the answer, which a cloud user reads, says
            // what failed without them.
            Some(project) => vike_secrets::live_strategy::live_mounts_trading(
                &project.join(vike_paths::state_path::PROJECT_SETTINGS_DIR),
                &self.roots.mine.join(file),
            )
            .map_err(|why| {
                tracing::warn!(%why, file, "backtesthub: the save guard could not read the live mounts");
                "the box's live-mount records could not be read; its log has the detail".to_string()
            }),
            // No project: no store, so no mount trades it.
            None => Ok(Vec::new()),
        };
        // A name in the library's spelling is never written, wherever it would land (the owner's ruling of 2026-12-10).
        let in_library = vike_strategy::library_relative(file).is_some();
        vike_backtesthub_client::strategy_save::live_save_verdict(
            file,
            in_library,
            traded,
            may_confirm,
            confirm_live,
        )
    }

    /// **Write one file of the user's folder** (`Request::SaveStrategyFile`, the owner's ruling of
    /// 2026-11-13: the backtesthub manages the strategy files), created or replaced ATOMICALLY by
    /// `vike_utility::atomic_file::write_atomic` (a temporary file beside it, then a rename: a reader
    /// sees the old text or the new, never a torn file). Answers the text's sha256 and the file's
    /// states as the list now shows them (the `edited` mark against the library). A file a live mount trades is
    /// written only past [`Self::live_save_verdict`], which the connection asks first; a running mount keeps the
    /// code it opened until it restarts. Saving a library file is how a user gets a copy of it: the save lands in
    /// the user's folder under the same name and hides the library's.
    ///
    /// Refused, nothing written: a path `vike_strategy::file::scan::resolve` refuses (empty,
    /// absolute, `..`, neither `.rs` nor `.rhai`); and what the home's one write guard refuses
    /// (`crate::home_files::checked_write`: a folder on the way that is a link or not a folder, checked BEFORE any
    /// folder is created, the created parent's real path out of the folder, a destination that is a link).
    ///
    /// A Studio DRAFT's save (`drafts/<hex>.rhai`) also prunes the drafts folder
    /// (`vike_strategy::file::draft::prune_drafts`); a prune that fails is logged and the save stands.
    pub fn save_text(
        &self,
        file: &str,
        text: &str,
    ) -> Result<(String, WireStrategyFile), RefusalBacktesthubStrategyFile> {
        let mine = &self.roots.mine;
        let path = vike_strategy::file::scan::resolve(mine, file)
            .map_err(|why| RefusalBacktesthubStrategyFile::Path { why })?;
        let refuse =
            |why: String| RefusalBacktesthubStrategyFile::NotSaved { file: file.to_string(), why };
        std::fs::create_dir_all(mine).map_err(|e| refuse(e.to_string()))?;
        crate::home_files::checked_write(mine, &path).map_err(|why| refuse(why.to_string()))?;
        vike_utility::atomic_file::write_atomic(&path, text.as_bytes())
            .map_err(|e| refuse(e.to_string()))?;
        match vike_strategy::file::draft::prune_drafts(mine, file) {
            Ok(removed) if !removed.is_empty() => {
                tracing::info!("backtesthub: saving {file} pruned {} old drafts", removed.len());
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("backtesthub: saving {file} pruned no drafts: {e}"),
        }
        let sha256 = vike_hub_protocol::hash::sha256_hex(text.as_bytes());
        let rust =
            vike_strategy::file::scan::language_of(&path) == Some(StrategyFileLanguage::Rust);
        let entry = WireStrategyFile {
            build: rust.then(|| build_wire(build_state_in(&build_folders(), &sha256))),
            broken: vike_strategy::file::StrategyFileHeader::parse(text).err().unwrap_or_default(),
            edited: self.edited(file),
            file: file.to_string(),
        };
        Ok((sha256, entry))
    }

    /// One file's text by its path, the user's copy first, then the library's (`Request::ReadStrategyFile`,
    /// `StrategyRoots::resolve`). Refused: a
    /// path `vike_strategy::file::scan::resolve` refuses, a symbolic link (the scan lists one
    /// unread, and a run reads none), a file that resolves outside the folder, a missing or non-UTF-8
    /// file.
    pub fn read_text(&self, file: &str) -> Result<String, RefusalBacktesthubStrategyFile> {
        use crate::home_files::ReadRefusal;
        let path =
            self.roots.resolve(file).map_err(|why| RefusalBacktesthubStrategyFile::Path { why })?;
        let cannot = |e: std::io::Error| {
            let (file, why) = (file.to_string(), e.to_string());
            RefusalBacktesthubStrategyFile::Unreadable { file, why }
        };
        // The folder it was found in: the library's when it is not under the user's.
        let folder = match &self.roots.library {
            Some(library) if !path.starts_with(&self.roots.mine) => library,
            _ => &self.roots.mine,
        };
        // The home's one read guard: no link, and the real path inside the folder (a linked FOLDER could lead out).
        let real =
            crate::home_files::checked_read(folder, &path).map_err(|refusal| match refusal {
                ReadRefusal::Link => {
                    RefusalBacktesthubStrategyFile::Link { file: file.to_string() }
                }
                ReadRefusal::LeadsOut => {
                    RefusalBacktesthubStrategyFile::LeadsOut { file: file.to_string() }
                }
                ReadRefusal::Io(e) => cannot(e),
            })?;
        std::fs::read_to_string(&real).map_err(cannot)
    }

    /// [`Self::prepare_mount`] of a run with ONE strategy table (a `[strategy]` profile):
    /// mount 0. Refused in a child that loaded several mounts' files, where a table that names no mount
    /// would build with the first mount's facts.
    pub fn prepare(&self, strategy: &mut ProfileStrategy) -> Result<(), HarnessError> {
        if matches!(&self.rust, RustFileBuild::Loaded(mounts) if mounts.len() > 1) {
            return Err(HarnessError::from(
                RefusalBacktestProfile::MountsPreparedAsOneStrategyTable,
            ));
        }
        self.prepare_mount(0, strategy)
    }

    /// Mount `mount`'s `strategy` file (its index among the profile's strategy tables in profile order;
    /// 0 for `[strategy]`) made ready to run in this process: a `.rhai` file read under
    /// [`Self::roots`]; a `.rs` file read there too in a hub (its hash, its header; the run itself goes to a
    /// sandboxed child). In that child ([`RustFileBuild::Loaded`]) each is given that mount's text the hub read,
    /// a `.rs` file with its loaded file; in a test a `.rs` file is its stand-in.
    pub fn prepare_mount(
        &self,
        mount: usize,
        strategy: &mut ProfileStrategy,
    ) -> Result<(), HarnessError> {
        let not_loaded = |strategy: &ProfileStrategy, loaded: usize| {
            HarnessError::from(RefusalBacktestProfile::StrategyFileMountNotLoaded {
                file: strategy.file.clone(),
                mount,
                loaded,
            })
        };
        match (strategy.language()?, &self.rust) {
            (StrategyFileLanguage::Rhai, RustFileBuild::Loaded(mounts)) => {
                match mounts.get(mount) {
                    Some(loaded) => strategy.accept_text(loaded.text.clone()),
                    None => Err(not_loaded(strategy, mounts.len())),
                }
            }
            (StrategyFileLanguage::Rhai, _)
            | (StrategyFileLanguage::Rust, RustFileBuild::Sandboxed) => {
                strategy.read_file(&self.roots)
            }
            (StrategyFileLanguage::Rust, RustFileBuild::Loaded(mounts)) => {
                let Some(LoadedMount { builder: Some(builder), text, sdk }) = mounts.get(mount)
                else {
                    return Err(not_loaded(strategy, mounts.len()));
                };
                strategy.accept_text(text.clone())?;
                if let Some(source) = &mut strategy.source {
                    source.sdk = *sdk;
                }
                strategy.builder = Some(builder.clone());
                Ok(())
            }
            (StrategyFileLanguage::Rust, RustFileBuild::StandIn(build)) => {
                strategy.builder = Some(StrategyBuilder::stand_in(&strategy.file, *build));
                Ok(())
            }
        }
    }
}

impl StrategyFiles {
    /// Every strategy file `profile` names made ready: its `[strategy]` through the one-table entry
    /// ([`Self::prepare`], which a child that loaded several mounts' files refuses), or each of its `[[mounts]]`'
    /// as its mount in mount order ([`Self::prepare_mount`]: a sandboxed child loaded one file a mount, decision
    /// 0281).
    pub fn prepare_profile(
        &self,
        profile: &mut vike_backtest::run::profile::ProfileBacktest,
    ) -> Result<(), HarnessError> {
        if let Some(strategy) = &mut profile.strategy {
            return self.prepare(strategy);
        }
        for (mount, strategy) in profile.strategies_mut().enumerate() {
            self.prepare_mount(mount, strategy)?;
        }
        Ok(())
    }
}

/// The build folders under the artifact directory ([`strategy_files_dir`]) a listed `.rs` file's
/// state is read from (`StrategyFiles::listing`'s second shortcut says why every one): every folder
/// inside each SDK's folder (`<builds>/sdk-N/<folder>/`, decision 0296), and, for a directory an older
/// release wrote, every folder directly under it.
fn build_folders() -> Vec<PathBuf> {
    let folders_in = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .map(|entries| entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
            .unwrap_or_default()
    };
    folders_in(&strategy_files_dir())
        .into_iter()
        .flat_map(|top| {
            let inner = folders_in(&top);
            std::iter::once(top).chain(inner)
        })
        .collect()
}

/// `state` as the wire carries it (protocol 10): `vike_backtesthub_client::proto::StrategyFileBuildWire`, its mirror,
/// the same words by `Display` (`crates/vike-backtesthub/src/studio_run/tests/strategy.rs`'s
/// `a_build_state_crosses_as_its_mirror_in_the_same_words`).
pub(crate) fn build_wire(
    state: vike_strategy::file::scan::StrategyFileBuildState,
) -> StrategyFileBuildWire {
    use vike_strategy::file::scan::StrategyFileBuildState;
    match state {
        StrategyFileBuildState::NotBuilt => StrategyFileBuildWire::NotBuilt,
        StrategyFileBuildState::Built { sha256 } => StrategyFileBuildWire::Built { sha256 },
        StrategyFileBuildState::BuildFailed { message } => {
            StrategyFileBuildWire::BuildFailed { message }
        }
        StrategyFileBuildState::CannotRunHere { why } => {
            StrategyFileBuildWire::CannotRunHere { why }
        }
    }
}

/// The build state of a `.rs` file whose text hashes to `sha256`: the first of `folders` that holds
/// a build or a failure for it, else `not built`.
fn build_state_in(
    folders: &[PathBuf],
    sha256: &str,
) -> vike_strategy::file::scan::StrategyFileBuildState {
    use vike_strategy::file::scan::{StrategyFileBuildState, build_state};
    folders
        .iter()
        .map(|folder| build_state(sha256, Some(folder), None))
        .find(|state| *state != StrategyFileBuildState::NotBuilt)
        .unwrap_or(StrategyFileBuildState::NotBuilt)
}
