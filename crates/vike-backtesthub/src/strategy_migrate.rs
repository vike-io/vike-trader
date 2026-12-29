//! **A strategy file's text moved to a newer SDK IN MEMORY: the server's migrate** (decision 0296's amendment of
//! 2026-12-10; verdict 4's walk, which was `vike-trader strategy migrate`'s alone): `Request::MigrateStrategyFile`
//! ([`migrate`]), and a Build that asks `migrate` ([`build_or_migrate`]), so the Studio, MCP and the CLI move a file
//! through ONE walk on the box that holds the SDKs. Nothing here writes a file: the answer is the text, its diff and
//! what each step did, and keeping it is the client's act (`Request::SaveStrategyFile`, or the CLI's write of a file
//! on its own machine, with its numbered backup).
//!
//! # A `.rs` text, in order
//!
//! 0. **The entry's name** (`vike_model::host_build::entry_name`, the owner's word of 2026-12-27): a file's entry
//!    `pub fn rule(` or `pub fn build<` is renamed `events`, whatever SDK the text pins, since the name is the
//!    builder's and no SDK's (the builder refuses the old one, naming this walk). **The state signatures of
//!    `ABI_VERSION` 15 and 17** (`vike_model::host_build::state_signature`): a
//!    `save_state`/`load_state` still on `serde_json::Value` is carried onto `vike_model::StrategyState`, and a
//!    `load_state` that returns nothing onto `Result<(), vike_model::StrategyStateRefusal>`, first, since no SDK this
//!    server builds has either old one; a body of no shape that rule rewrites is left as it is, with a hint naming
//!    its line. **And the rows' symbol type of the SDK of 2026-11-20** (`vike_model::host_build::row_symbol`): a
//!    bar's or a tick's `symbol` read or written as a `String` is carried onto `vike_marketdata::Symbol`, for a text
//!    that pins no SDK or pins one whose rows held `String`s ([`MigrationSdks::symbol_rows`]). A text that pins NO
//!    SDK builds on the builder's newest usable SDK, so it was written against the one before: it takes this step
//!    and the step INTO that SDK's renames (as a text pinned to the SDK before it would), stays unpinned, and is
//!    built on that SDK; with nothing to carry or rename, a target asked, or a state hint, it is refused.
//! 1. **Refuses before anything is built**: a file that is neither `.rs` nor `.rhai`, a header that does not parse,
//!    a target below the pin, and a target this server does not build.
//! 2. **Builds the text as it stands** (after step 0) on its own SDK, and refuses one that does not build: every
//!    error after that is the migration's. ⚠ A pin this server no longer builds (retired, or cut with another
//!    boundary) cannot be checked, and moving such a file is what migrate is FOR: the walk starts unchecked, and
//!    says so.
//! 3. **Steps ONE SDK at a time** (Pine's model), N to N + 1 to … the target: applies the step's rename table
//!    (`vike_model::host_build::source_edits`), sets the pin to the step's SDK ([`with_sdk_pin`]) and builds. A step
//!    is kept only when it builds; the first that does not ends the walk, with rustc's words. A step whose SDK this
//!    server does not build is applied unchecked and checked by the next build, which the target always gets.
//! 4. **Answers the last step that built**, and why the walk stopped when it ended early.
//!
//! # A `.rhai` text
//!
//! A script pins no SDK and runs on this server's own code, so there is no build to gate on: the script must PARSE
//! as it stands (`vike_rhai::parse_check`, nothing run); the `rhai` rows of every step up to the target are applied
//! in order, each edit only where the old name still resolves to NOTHING here (`vike_rhai::binds_name`), which is
//! what makes a second run change nothing; a property or type row is only a hint naming the line; the result must
//! parse again.
//!
//! # Where the SDKs and their tables come from
//!
//! The SDK vocabulary is `crates/vike-rust-strategy/src/sdk.rs`'s, which no hub may link
//! (`crates/vike-ops/tests/architecture/named_run_closure_gate/fences.rs`'s `STRATEGY_FILE_LOADER_FENCE`), so the
//! composition root hands this process a reader ([`use_sdks`], from `crates/vike-backend/src/main.rs`'s
//! `backtesthub_main`), as it hands the SDK source's (`crate::sdk_source::use_reader`). It is asked at every request:
//! the SDKs installed under the server's project, whether each builds here, every step's rename table the box holds
//! (the WHOLE history the newest snapshot ships, else an installed SDK's own: the owner's retention option A), and
//! which SDKs lend `Symbol` rows. Each build is the builder this process asks (`crate::strategy_sandbox`'s builder seam).
//!
//! The pre-SDK names (`vike_model::host_build::source_edits::builtin_renames`) are NOT applied: a file that builds
//! on an SDK reaches none of them, and fed them, a word a later SDK gave to a new item would be renamed away.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::OnceLock;

use vike_backtesthub_client::proto::{Request, Response, WireMigratedStrategyFile, request_kind};
use vike_backtesthub_client::refusals::{
    RefusalBacktesthubLegacy, RefusalBacktesthubRequest, RefusalBacktesthubStrategyFile, frame,
};
use vike_hub_protocol::refusal::HubRefusal;
use vike_model::host_build::entry_name::entry_edits;
use vike_model::host_build::row_symbol::symbol_edits;
use vike_model::host_build::source_edits::{
    RhaiRename, SdkRename, SourceEdits, apply_edits, rhai_edits, source_edits,
};
use vike_model::host_build::state_signature::state_edits;
use vike_strategy::file::StrategyFileHeader;
use vike_strategy::file::scan::{StrategyFileLanguage, language_of};
use vike_utility::errors::{CarriedRefusal, Declared as _};

use crate::strategy_sandbox::BuiltFile;

vike_errors::error_enum! {
    /// Why the server's migrate moved nothing, each with its id (decision 0301): the walk's refusals, which were
    /// `vike-trader strategy migrate`'s words before the walk moved to the server, each kept. An id is part of the
    /// published contract: keep it when the text is reworded, and add a variant rather than repurpose one.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBacktesthubMigrate with ids RefusalBacktesthubMigrateId {
        /// A daemon started outside `vike-backend`, which hands no SDK reader.
        NoReader => "backtesthub.migrate.no_sdk_reader":
            "this backtest server moves no strategy file: it was started outside `vike-backend`, which \
             hands it the SDK reader. Run `vike-backend backtesthub --addr`.",
        /// No project above the daemon's working directory, so no SDK.
        NoProject => "backtesthub.migrate.no_project":
            "this backtest server found no project (no settings folder above its working directory), so it \
             holds no strategy SDK",
        /// The composition root's reader could not read the SDKs (its words).
        SdksUnread { why: String } => "backtesthub.migrate.sdks_unread": "{why}",
        /// A file that is neither `.rs` nor `.rhai`.
        NotAStrategyFile { file: String } => "backtesthub.migrate.not_a_strategy_file":
            "{file} is not a strategy file: migrate moves a Rust (`.rs`) or Rhai (`.rhai`) one",
        /// A Rust file whose header does not parse.
        Header { file: String, why: String } => "backtesthub.migrate.header": "{file}: {why}",
        /// No SDK installed here to move a file to.
        NoSdk => "backtesthub.migrate.no_sdk":
            "no strategy SDK is installed on this server, so there is nothing to move a file to",
        /// A target below the file's pin.
        Backwards { file: String, from: u32, to: u32 } => "backtesthub.migrate.backwards":
            "{file} pins SDK {from}, and migrate moves a file forward only: SDK {to} is older",
        /// An SDK this server does not hold (the text a step's log and a target's refusal say).
        NotInstalled { sdk: u32 } => "backtesthub.migrate.sdk_not_installed":
            "SDK {sdk} is not installed on this server",
        /// A target this server does not build.
        TargetUnbuilt { to: u32, why: String } => "backtesthub.migrate.target_not_built": "SDK {to}: {why}",
        /// An unpinned file whose state hook is of no shape step 0 rewrites.
        UnpinnedHinted { file: String } => "backtesthub.migrate.unpinned_hinted":
            "{file} pins no SDK, and a state hook is no shape migrate rewrites: change the lines the hints \
             name by hand, then migrate it again",
        /// An unpinned file asked for a target SDK.
        UnpinnedTarget { file: String } => "backtesthub.migrate.unpinned_target":
            "{file} pins no SDK, and a target SDK moves a pinned file: migrate it without one to rename its \
             entry and carry its state signature",
        /// An unpinned file with nothing for step 0 to carry.
        UnpinnedNothing { file: String } => "backtesthub.migrate.unpinned_nothing":
            "{file} pins no SDK, so it already builds against the newest one on the server: there is \
             nothing to move it from. Pin the SDK it was written for (`sdk = N` under `[strategy]`), then \
             migrate it.",
        /// An unpinned file whose step-0 rewrite does not build.
        StepZeroUnbuilt { diagnostics: String } => "backtesthub.migrate.step_zero_unbuilt":
            "the step-0 rewrite does not build, so nothing is kept:\n{diagnostics}",
        /// A pinned file that does not build on its own SDK as it stands.
        UnbuiltAsItStands { from: u32, diagnostics: String } => "backtesthub.migrate.unbuilt_as_it_stands":
            "it does not build on SDK {from} as it stands, and migrate moves only a file that builds (so \
             that every error after it is the migration's): fix it first.\n{diagnostics}",
        /// A step's rename table this box cannot read (its words).
        StepUnread { why: String } => "backtesthub.migrate.step_unread": "{why}",
        /// A Rhai script that does not parse as it stands.
        RhaiUnparsed { why: String } => "backtesthub.migrate.rhai_unparsed":
            "it does not parse as it stands, and migrate moves only a script that parses (so that a parse \
             error after it is the migration's): fix it first.\n{why}",
        /// A Rhai script the renames would leave unparsed.
        RhaiBroken { why: String } => "backtesthub.migrate.rhai_broken":
            "the renames leave a script that does not parse, so nothing is kept:\n{why}",
        /// A header the walk cannot place a step's pin in.
        PinUnplaced { sdk: u32 } => "backtesthub.migrate.pin_unplaced":
            "the pin cannot be placed in this header: write `sdk = {sdk}` under `[strategy]` by hand",
        /// A header whose placed pin does not parse back.
        PinUnparsed { sdk: u32, why: String } => "backtesthub.migrate.pin_unparsed":
            "the pin cannot be placed in this header: write `sdk = {sdk}` under `[strategy]` by hand: {why}",
        /// A Build that asked `migrate`: its pin is not built here, and moved in memory it does not build either.
        MovedUnbuilt { refusal: CarriedRefusal, why: String } => carries refusal,
            "backtesthub.migrate.moved_unbuilt":
            "{refusal}\n\nMoved in memory to this server's newest SDK, it does not build either (the file is \
             unchanged): {why}",
    }
}

vike_errors::error_enum! {
    /// **How far a walk moved a text** (`WireMigratedStrategyFile::reached`), with its catalog id (decision 0319): the
    /// SDK a `.rs` text reached, the renames a `.rhai` script took, or step 0's carried rules for a text that pins no
    /// SDK. Each template is the words the answer carries as text until the backtest plane carries ids (the typed-plane
    /// spec's P9).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteBacktesthubMigrateReached with ids NoteBacktesthubMigrateReachedId {
        /// A `.rs` text pinned to an SDK, at the last step that built.
        Sdk { sdk: u32 } => "backtesthub.migrate.reached.sdk": "SDK {sdk}",
        /// A `.rhai` script, through every step's renames up to `sdk`.
        RhaiRenames { sdk: u32 } => "backtesthub.migrate.reached.rhai_renames": "the renames through SDK {sdk}",
        /// A `.rs` text that pins no SDK: step 0's rules alone.
        StepZero => "backtesthub.migrate.reached.step_zero":
            "the entry's name, the state of ABI 15 and 17 and the `Symbol` rows",
    }
}

/// One step's rename rows, by the language a file is written in (the rename table's format:
/// `crates/vike-rust-strategy/src/sdk/rename_table.rs`'s module doc).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StepRenames {
    /// The `rust` rows.
    pub rust: Vec<SdkRename>,
    /// The `rhai` rows.
    pub rhai: Vec<RhaiRename>,
}

/// What the walk knows of this server's SDKs, as the composition root's reader found them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationSdks {
    /// Every installed SDK, ascending: `Ok` when it builds here (the vocabulary's one usability rule), else why not.
    pub installed: Vec<(u32, Result<(), String>)>,
    /// The rename table of the step INTO each SDK this box holds one for (the step from K - 1 under key K), or
    /// why it could not be read. A step absent here is applied as no renames, and its build checks it.
    pub steps: BTreeMap<u32, Result<StepRenames, String>>,
    /// The installed SDKs whose lent rows hold `vike_marketdata::Symbol`: a pin outside them takes step 0's symbol
    /// rule.
    pub symbol_rows: BTreeSet<u32>,
}

impl MigrationSdks {
    /// The newest SDK installed, usable or not.
    fn newest(&self) -> Option<u32> {
        self.installed.last().map(|(number, _)| *number)
    }

    /// Whether SDK `sdk` builds here, or why not.
    fn builds_here(&self, sdk: u32) -> Result<(), String> {
        match self.installed.iter().find(|(number, _)| *number == sdk) {
            Some((_, usable)) => usable.clone(),
            None => Err(RefusalBacktesthubMigrate::NotInstalled { sdk }.to_string()),
        }
    }

    /// The step into `sdk`'s rows; a step this box holds no table of is none, said in `log`.
    fn step(&self, sdk: u32, log: &mut Vec<String>) -> Result<StepRenames, String> {
        match self.steps.get(&sdk) {
            Some(step) => step.clone(),
            None => {
                log.push(format!(
                    "  no rename table of the step into SDK {sdk} is on this server: no renames \
                     applied, the next build checks the step"
                ));
                Ok(StepRenames::default())
            }
        }
    }
}

/// How a Build asks the builder: a text as the file, against an SDK (`None`: as its pin says), the artifact or the
/// builder's refusal whole (`crate::strategy_sandbox::build_file`).
pub(crate) type FileBuild<'a> =
    dyn FnMut(&str, Option<u32>) -> Result<BuiltFile, CarriedRefusal> + 'a;

/// How the walk builds a step: a text against an SDK (`None`: as its pin says), or the builder's refusal rendered.
pub(crate) type StepBuild<'a> = dyn FnMut(&str, Option<u32>) -> Result<(), String> + 'a;

/// How the walk reads a step's `rust` rows (the step into the SDK named), saying in the log what it could not read.
type StepTable<'a> = dyn FnMut(u32, &mut Vec<String>) -> Result<Vec<SdkRename>, String> + 'a;

/// How this process reads the SDKs under a project root for the walk: the composition root's function over the
/// SDK vocabulary, `Err` in words for a folder that cannot be read.
pub type MigrationReader = Box<dyn Fn(&Path) -> Result<MigrationSdks, String> + Send + Sync>;

/// The reader this process asks, set once by the composition root ([`use_sdks`]).
static MIGRATION_READER: OnceLock<MigrationReader> = OnceLock::new();

/// Read this process's SDKs for the walk with `reader` (the first call wins).
pub fn use_sdks(reader: MigrationReader) {
    let _ = MIGRATION_READER.set(reader);
}

/// This server's SDKs under `project`, or why none are read.
fn sdks_under(project: Option<&Path>) -> Result<MigrationSdks, RefusalBacktesthubMigrate> {
    let reader = MIGRATION_READER.get().ok_or(RefusalBacktesthubMigrate::NoReader)?;
    let project = project.ok_or(RefusalBacktesthubMigrate::NoProject)?;
    reader(project).map_err(|why| RefusalBacktesthubMigrate::SdksUnread { why })
}

/// **The two verbs this module answers** for the server's project `project`: a Build (`Request::BuildStrategyFile`,
/// forwarded to the strategy builder; [`build_or_migrate`] when it asks `migrate`) and `Request::MigrateStrategyFile`
/// ([`migrate`]). Every refusal is the hubs' refusal FRAME under its own id: a refused Build's with the rows of a
/// failed compile in it (u29, `HubRefusal::diagnostics`), one whose words carry no id under
/// `backtest.strategy_file.not_built`. Any other request is a caller's bug (`backtest.request.not_a_build`).
pub(crate) fn answer(request: Request, project: Option<&Path>) -> Result<Response, HubRefusal> {
    match request {
        Request::BuildStrategyFile { file, text, sdk, migrate } => {
            match build_or_migrate(&file, &text, sdk, migrate, project) {
                Ok((sha256, migrated)) => {
                    Ok(Response::StrategyFileBuilt { sha256, migrated: migrated.map(Box::new) })
                }
                Err(refusal) => {
                    let frame = match refusal.declared_id() {
                        Some(id) => HubRefusal::new(id, refusal.text()),
                        None => frame(&RefusalBacktesthubStrategyFile::NotBuilt {
                            why: refusal.text().to_string(),
                        }),
                    };
                    Ok(Response::Refused(frame.with_diagnostics(refusal.diagnostics().to_vec())))
                }
            }
        }
        Request::MigrateStrategyFile { file, text, to } => migrate(&file, &text, to, project)
            .map(Response::StrategyFileMigrated)
            .map_err(|refusal| frame(&refusal)),
        other => Err(RefusalBacktesthubRequest::NotABuild { verb: request_kind(&other) }.into()),
    }
}

/// **`Request::MigrateStrategyFile`**: `text`, built as `file`, moved to SDK `to` (`None`: the newest this server
/// holds) over the SDKs under `project`, each step built by this process's builder.
fn migrate(
    file: &str,
    text: &str,
    to: Option<u32>,
    project: Option<&Path>,
) -> Result<WireMigratedStrategyFile, RefusalBacktesthubMigrate> {
    let sdks = sdks_under(project)?;
    let mut build = |text: &str, sdk: Option<u32>| {
        crate::strategy_sandbox::build_text(file, text, sdk).map(drop)
    };
    migrate_with(file, text, to, &sdks, &mut build)
}

/// **A Build that asked `migrate`** (`Request::BuildStrategyFile`, the Studio's and MCP's; the research cloud plan's
/// u37): `text` built as `file`; when that is refused and the text's own pin is one this server does not build
/// (with no `sdk` asked: a picked SDK is never swapped), the text MOVED in memory to the newest SDK here by
/// [`migrate`]'s walk, and that text built: its sha256 and the moved text answer, the file untouched. A walk that
/// does not reach the newest SDK answers the pin's refusal, with why the move did not help.
fn build_or_migrate(
    file: &str,
    text: &str,
    sdk: Option<u32>,
    migrate: bool,
    project: Option<&Path>,
) -> Result<(String, Option<WireMigratedStrategyFile>), CarriedRefusal> {
    let mut build =
        |text: &str, sdk: Option<u32>| crate::strategy_sandbox::build_file(file, text, sdk);
    build_or_migrate_with(file, text, sdk, migrate, &|| sdks_under(project), &mut build)
}

/// [`build_or_migrate`] with the SDKs and the builder parameters.
pub(crate) fn build_or_migrate_with(
    file: &str,
    text: &str,
    sdk: Option<u32>,
    migrate: bool,
    sdks: &dyn Fn() -> Result<MigrationSdks, RefusalBacktesthubMigrate>,
    build: &mut FileBuild<'_>,
) -> Result<(String, Option<WireMigratedStrategyFile>), CarriedRefusal> {
    let refusal = match build(text, sdk) {
        Ok(built) => return Ok((built.sha256, None)),
        Err(refusal) => refusal,
    };
    let pin = StrategyFileHeader::parse(text).ok().and_then(|header| header.strategy.sdk);
    let Some(pin) = pin.filter(|_| migrate && sdk.is_none()) else {
        return Err(refusal);
    };
    // Only a pin this server does not build is moved: any other refusal (a compile error) is the text's own.
    let Ok(sdks) = sdks() else { return Err(refusal) };
    if sdks.builds_here(pin).is_ok() {
        return Err(refusal);
    }
    let mut step_build =
        |text: &str, sdk: Option<u32>| build(text, sdk).map(drop).map_err(|e| e.rendered());
    let why = match migrate_with(file, text, None, &sdks, &mut step_build) {
        Ok(moved) if moved.stopped.is_none() && moved.text != text => {
            // Its rows would point into a text the user never sees: the words alone.
            let built = build(&moved.text, None).map_err(|e| e.with_diagnostics(Vec::new()))?;
            return Ok((built.sha256, Some(moved)));
        }
        Ok(moved) => moved.stopped.unwrap_or_else(|| "it moves nothing".to_string()),
        Err(why) => why.to_string(),
    };
    Err(RefusalBacktesthubMigrate::MovedUnbuilt { refusal, why }.carried())
}

/// The walk of the module doc over `sdks`, `build(text, sdk)` building a text against that SDK (`None`: as its pin
/// says). Every line it would have printed goes to the answer's `log`.
pub(crate) fn migrate_with(
    file: &str,
    text: &str,
    to: Option<u32>,
    sdks: &MigrationSdks,
    build: &mut StepBuild<'_>,
) -> Result<WireMigratedStrategyFile, RefusalBacktesthubMigrate> {
    let Some(language) = language_of(Path::new(file)) else {
        return Err(RefusalBacktesthubMigrate::NotAStrategyFile { file: file.to_string() });
    };
    let mut log = Vec::new();
    if language == StrategyFileLanguage::Rhai {
        let to = to.or(sdks.newest()).ok_or(RefusalBacktesthubMigrate::NoSdk)?;
        let tables = sdks
            .steps
            .range(..=to)
            .map(|(&sdk, step)| step.clone().map(|step| (sdk, step.rhai)))
            .collect::<Result<Vec<_>, String>>()
            .map_err(|why| RefusalBacktesthubMigrate::StepUnread { why })?;
        let parses = |text: &str| vike_rhai::parse_check(text).map_err(|e| e.to_string());
        let moved = rhai_walk(text, &tables, &vike_rhai::binds_name, &parses, &mut log)?;
        let reached = NoteBacktesthubMigrateReached::RhaiRenames { sdk: to };
        return Ok(moved_text(text, moved, reached, log, None));
    }
    let header = StrategyFileHeader::parse_file(text, StrategyFileLanguage::Rust)
        .map_err(|why| RefusalBacktesthubMigrate::Header { file: file.to_string(), why })?;
    let entry = entry_edits(text);
    if !entry.edits.is_empty() {
        log.push(format!("{file}: the entry is named `events` now, {} edit(s)", entry.edits.len()));
    }
    let state = state_edits(text);
    log.extend(state.hints.iter().map(|hint| format!("hint: {hint}")));
    let symbol = symbol_edits(text);
    let Some(from) = header.strategy.sdk else {
        // An unpinned text builds on the newest SDK, whose rows hold `Symbol`s: every rule. It was written against
        // the SDK before that one, so the step into the newest renames it as it would a text pinned there.
        log.extend(symbol.hints.iter().map(|hint| format!("hint: {hint}")));
        let carried = step_zero(&entry, &state, Some(&symbol));
        let carried_text = apply_edits(text, &carried.edits);
        let newest =
            sdks.installed.iter().rev().find(|(_, usable)| usable.is_ok()).map(|(sdk, _)| *sdk);
        let rows = match newest.map(|sdk| sdks.step(sdk, &mut log)) {
            Some(Err(why)) => return Err(RefusalBacktesthubMigrate::StepUnread { why }),
            Some(Ok(step)) => step.rust,
            None => Vec::new(),
        };
        let renamed = source_edits(&carried_text, &rows);
        log.extend(renamed.hints.iter().map(|hint| format!("hint: {hint}")));
        let renamed_into = newest.filter(|_| !renamed.edits.is_empty());
        if let Some(sdk) = renamed_into {
            log.push(format!(
                "{file} pins no SDK, so it builds on SDK {sdk}: the step into it, {} edit(s)",
                renamed.edits.len()
            ));
        }
        let start = unpinned(file, &carried_text, &carried, &renamed, to)?;
        build(&start, None)
            .map_err(|diagnostics| RefusalBacktesthubMigrate::StepZeroUnbuilt { diagnostics })?;
        let reached = match renamed_into {
            Some(sdk) => NoteBacktesthubMigrateReached::Sdk { sdk },
            None => NoteBacktesthubMigrateReached::StepZero,
        };
        return Ok(moved_text(text, start, reached, log, None));
    };
    let to = to.or(sdks.newest()).ok_or(RefusalBacktesthubMigrate::NoSdk)?;
    if to < from {
        return Err(RefusalBacktesthubMigrate::Backwards { file: file.to_string(), from, to });
    }
    // The symbol rule carries a text written against `String` rows; one whose pin already lends `Symbol` rows was
    // written against them, and the rule would only undo its reads.
    let symbol = (!sdks.symbol_rows.contains(&from)).then_some(&symbol);
    if let Some(symbol) = symbol {
        log.extend(symbol.hints.iter().map(|hint| format!("hint: {hint}")));
    }
    let start = apply_edits(text, &step_zero(&entry, &state, symbol).edits);
    if to == from && start == text {
        log.push(format!("{file} is on SDK {from} already: nothing to move"));
        let reached = NoteBacktesthubMigrateReached::Sdk { sdk: from };
        return Ok(moved_text(text, text.to_string(), reached, log, None));
    }
    let builds_here = |sdk: u32| sdks.builds_here(sdk);
    builds_here(to).map_err(|why| RefusalBacktesthubMigrate::TargetUnbuilt { to, why })?;
    let mut migration = walk(
        &start,
        (from, to),
        &builds_here,
        &mut |sdk, log| sdks.step(sdk, log).map(|step| step.rust),
        &mut |text, sdk| build(text, Some(sdk)),
        &mut log,
    )?;
    if migration.reached == from && builds_here(from).is_err() {
        // No step built and the pin was never checked: step 0's edits built nowhere, so none is kept.
        migration.text = text.to_string();
    }
    let reached = NoteBacktesthubMigrateReached::Sdk { sdk: migration.reached };
    Ok(moved_text(text, migration.text, reached, log, migration.stopped))
}

/// The walk's answer: `moved` (what `original` became), its diff against `original`, `reached` as its note (protocol
/// 10: its id, the SDK a param), the log.
fn moved_text(
    original: &str,
    moved: String,
    reached: NoteBacktesthubMigrateReached,
    log: Vec<String>,
    stopped: Option<String>,
) -> WireMigratedStrategyFile {
    WireMigratedStrategyFile {
        diff: line_diff(original, &moved),
        text: moved,
        reached: RefusalBacktesthubLegacy::kept(&reached),
        log,
        stopped,
    }
}

/// What the walk decided.
#[derive(Debug, PartialEq, Eq)]
struct Migration {
    /// The last SDK the text builds on (the pin it started at, when no step built).
    reached: u32,
    /// The text at [`Self::reached`].
    text: String,
    /// Why the step after [`Self::reached`] was not kept, when the walk ended before the target.
    stopped: Option<String>,
}

/// Step 0's edits (the module doc): the entry rule's, the state rule's, and the symbol rule's when `symbol` applies,
/// sorted and never overlapping (the entry rule edits the entry's name, the state rule `save_state`/`load_state`, the
/// symbol rule a row's reads and literals; were two to meet, the first wins). Only the state rule's hints: a symbol
/// hint names a read migrate leaves, which may build as it stands, so it refuses nothing.
fn step_zero(
    entry: &SourceEdits,
    state: &SourceEdits,
    symbol: Option<&SourceEdits>,
) -> SourceEdits {
    let mut edits: Vec<_> = entry
        .edits
        .iter()
        .chain(&state.edits)
        .chain(symbol.into_iter().flat_map(|s| &s.edits))
        .cloned()
        .collect();
    edits.sort_by_key(|e| (e.at.start, e.at.end));
    let mut carried = SourceEdits { edits: Vec::new(), hints: state.hints.clone() };
    for e in edits {
        if carried.edits.last().is_none_or(|last| last.at.end <= e.at.start) {
            carried.edits.push(e);
        }
    }
    carried
}

/// An unpinned `.rs` text (the file `name`) builds against the newest SDK, so migrate carries step 0 (`state`, its
/// hints logged already; `carried` the text with its edits applied) and the step into that SDK (`renamed`, drawn on
/// `carried`), and leaves it unpinned: the text with both applied, or a refusal saying why there is none. A state
/// hint refuses it whole: a hook left on an old signature would fail the build anyway.
fn unpinned(
    name: &str,
    carried: &str,
    state: &SourceEdits,
    renamed: &SourceEdits,
    to: Option<u32>,
) -> Result<String, RefusalBacktesthubMigrate> {
    let file = name.to_string();
    let moves = !state.edits.is_empty() || !renamed.edits.is_empty();
    Err(match (moves, state.hints.is_empty(), to) {
        (true, true, None) => return Ok(apply_edits(carried, &renamed.edits)),
        (_, false, _) => RefusalBacktesthubMigrate::UnpinnedHinted { file },
        (true, true, Some(_)) => RefusalBacktesthubMigrate::UnpinnedTarget { file },
        (false, true, _) => RefusalBacktesthubMigrate::UnpinnedNothing { file },
    })
}

/// The `.rhai` half of the module doc: `original` must parse, each `(sdk, rows)` of `tables` is applied in order
/// where `binds` says the old name resolves to nothing here, and the result must parse again. `parses` is the parse
/// check (`vike_rhai::parse_check`); a row this walk will not edit (a property or a type) is a hint naming the line.
fn rhai_walk(
    original: &str,
    tables: &[(u32, Vec<RhaiRename>)],
    binds: &dyn Fn(&str) -> bool,
    parses: &dyn Fn(&str) -> Result<(), String>,
    log: &mut Vec<String>,
) -> Result<String, RefusalBacktesthubMigrate> {
    parses(original).map_err(|why| RefusalBacktesthubMigrate::RhaiUnparsed { why })?;
    let mut text = original.to_string();
    for (sdk, rows) in tables {
        let found = rhai_edits(&text, rows, binds);
        if found.edits.is_empty() && found.hints.is_empty() {
            continue;
        }
        log.push(format!("SDK {sdk}'s Rhai renames: {} edit(s)", found.edits.len()));
        log.extend(found.hints.iter().map(|hint| format!("  hint: {hint}")));
        text = apply_edits(&text, &found.edits);
    }
    parses(&text).map_err(|why| RefusalBacktesthubMigrate::RhaiBroken { why })?;
    Ok(text)
}

/// Steps 2 and 3 of the module doc, from SDK `from` to `to`: each step's table from `table_of(step, log)`, each text
/// judged by `build(text, step)` (built against that step's SDK) when `builds_here(step)` says this server builds it.
fn walk(
    original: &str,
    (from, to): (u32, u32),
    builds_here: &dyn Fn(u32) -> Result<(), String>,
    table_of: &mut StepTable<'_>,
    build: &mut dyn FnMut(&str, u32) -> Result<(), String>,
    log: &mut Vec<String>,
) -> Result<Migration, RefusalBacktesthubMigrate> {
    match builds_here(from) {
        Ok(()) => build(original, from).map_err(|diagnostics| {
            RefusalBacktesthubMigrate::UnbuiltAsItStands { from, diagnostics }
        })?,
        Err(why) => log.push(format!(
            "SDK {from}, the pin, does not build here ({why}): the walk starts unchecked"
        )),
    }
    let mut migration = Migration { reached: from, text: original.to_string(), stopped: None };
    // The walk's text: ahead of `migration.text` while a step's SDK is one this server does not build.
    let mut text = original.to_string();
    for sdk in from + 1..=to {
        let step = table_of(sdk, log).and_then(|table| {
            let found = source_edits(&text, &table);
            with_sdk_pin(&apply_edits(&text, &found.edits), sdk)
                .map(|pinned| (found, pinned))
                .map_err(|e| e.to_string())
        });
        let (found, pinned) = match step {
            Ok(step) => step,
            Err(e) => {
                migration.stopped = Some(format!(
                    "the step to SDK {sdk} cannot be made, so the file stays at SDK {}: {e}",
                    migration.reached
                ));
                break;
            }
        };
        log.push(format!("SDK {} to {sdk}: {} edit(s)", sdk - 1, found.edits.len()));
        log.extend(found.hints.iter().map(|hint| format!("  hint: {hint}")));
        text = pinned;
        if let Err(why) = builds_here(sdk) {
            log.push(format!(
                "  not built: SDK {sdk} does not build here ({why}); the next step checks it"
            ));
            continue;
        }
        match build(&text, sdk) {
            Ok(()) => {
                log.push(format!("  builds on SDK {sdk}"));
                migration = Migration { reached: sdk, text: text.clone(), stopped: None };
            }
            Err(e) => {
                migration.stopped = Some(format!(
                    "the step to SDK {sdk} does not build, so the file stays at SDK {}:\n{e}",
                    migration.reached
                ));
                break;
            }
        }
    }
    if migration.stopped.is_none() && migration.reached != to {
        migration.stopped = Some(format!(
            "SDK {to} does not build here, so nothing past SDK {} was checked",
            migration.reached
        ));
    }
    Ok(migration)
}

/// The lines `new` changed from `old`, each change under `@@ line N @@` (N in `new`): `-` the old line, `+` the new
/// one, a `+` alone for a line only `new` has.
///
/// shortcut: a greedy line walk, exact for what a migration changes (a rename keeps every line, the pin adds at most
/// one); an LCS diff is the upgrade the day an edit adds or removes lines elsewhere.
fn line_diff(old: &str, new: &str) -> String {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let (mut i, mut j, mut in_change) = (0, 0, false);
    let mut out = String::new();
    while i < old.len() || j < new.len() {
        if i < old.len() && old.get(i) == new.get(j) {
            (i, j, in_change) = (i + 1, j + 1, false);
            continue;
        }
        if !in_change {
            out.push_str(&format!("@@ line {} @@\n", j + 1));
            in_change = true;
        }
        let only_new = new.len() - j > old.len() - i && new.get(j + 1) == old.get(i);
        if !only_new && let Some(line) = old.get(i) {
            out.push_str(&format!("-{line}\n"));
            i += 1;
        }
        if let Some(line) = new.get(j) {
            out.push_str(&format!("+{line}\n"));
            j += 1;
        }
    }
    out
}

/// `text` with its header's `[strategy] sdk` set to `sdk`: the number of an `sdk = N` line under `[strategy]`
/// replaced (its trailing comment kept), or `sdk = N` added on the line after `[strategy]`. The header's lines are
/// found as `vike_strategy::file::StrategyFileHeader::parse` finds them, and the result is parsed back: an `Err`
/// names a header this edit cannot place the pin in, which is then the user's to write.
fn with_sdk_pin(text: &str, sdk: u32) -> Result<String, RefusalBacktesthubMigrate> {
    let mut edit: Option<(std::ops::Range<usize>, String)> = None;
    let (mut start, mut in_block, mut in_strategy) = (0, false, false);
    for line in text.split_inclusive('\n') {
        let at = start;
        start += line.len();
        let body = line.trim_end_matches(['\n', '\r']);
        let trimmed = body.trim_start();
        let Some(marker) = ["//!", "///", "//"].into_iter().find(|m| trimmed.starts_with(m)) else {
            if trimmed.is_empty() {
                continue;
            }
            break;
        };
        let after_marker = &trimmed[marker.len()..];
        let content = after_marker.strip_prefix(' ').unwrap_or(after_marker);
        let word = content.trim();
        if !in_block {
            in_block = word == "```toml";
            continue;
        }
        if word == "```" {
            break;
        }
        if word.starts_with('[') {
            in_strategy = word == "[strategy]";
            if in_strategy {
                let prefix = &body[..body.len() - content.len()];
                let eol = &line[body.len()..];
                edit =
                    Some((at + line.len()..at + line.len(), format!("{prefix}sdk = {sdk}{eol}")));
            }
            continue;
        }
        let value = content
            .trim_start()
            .strip_prefix("sdk")
            .map(str::trim_start)
            .and_then(|rest| rest.strip_prefix('='))
            .map(str::trim_start);
        if let Some(value) = value.filter(|_| in_strategy) {
            let digits = value.len() - value.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let from = at + body.len() - value.len();
            edit = Some((from..from + digits, sdk.to_string()));
            break;
        }
    }
    let (range, new) = edit.ok_or(RefusalBacktesthubMigrate::PinUnplaced { sdk })?;
    let pinned = format!("{}{new}{}", &text[..range.start], &text[range.end..]);
    match StrategyFileHeader::parse(&pinned) {
        Ok(header) if header.strategy.sdk == Some(sdk) => Ok(pinned),
        Ok(_) => Err(RefusalBacktesthubMigrate::PinUnplaced { sdk }),
        Err(why) => Err(RefusalBacktesthubMigrate::PinUnparsed { sdk, why }),
    }
}

#[cfg(test)]
#[path = "strategy_migrate_tests.rs"]
mod strategy_migrate_tests;
