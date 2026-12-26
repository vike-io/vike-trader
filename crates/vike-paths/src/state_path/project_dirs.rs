//! Every directory resolved off the project root (a user's home among them), the state directory's write
//! path, and its project token's read.

use std::path::{Path, PathBuf};

#[cfg(doc)]
use super::USER_DATA_DIR_ENV;
use super::project_root::{
    declares_a_workspace, project_root, project_root_from, project_settings_dir,
    project_settings_dir_from, project_user_data_dir,
};
use super::{
    HIST_SUBDIR, IMPORTS_SUBDIR, INDICATORS_SUBDIR, LOCAL_USER_ID, LOGS_SUBDIR, PROJECT_BIN_DIR,
    PROJECT_DATA_DIR, PROJECT_INSTRUMENTS_DIR, PROJECT_MODELS_DIR, PROJECT_STRATEGIES_DIR,
    PROJECT_TMP_DIR, PROJECT_TOKEN_FILE, PROJECT_USER_DATA_DIR, PROJECT_USERS_DIR, RESEARCH_SUBDIR,
    RHAI_SUBDIR, RUNS_DB_FILE, RUNS_SUBDIR, RUST_SUBDIR, SETTINGS_DIR_ENV, SHIPPED_STRATEGIES_DIR,
    STATE_SUBDIR, STRATEGY_BUILDS_SUBDIR, STUDIES_SUBDIR, USER_HOME_DIRS,
};

/// **THE data directory: `<project>/market_data`** — see [`PROJECT_DATA_DIR`] for what lives under it and
/// why it is a sibling of `settings/` rather than a child.
///
/// Resolved by the SAME walk as [`project_settings_dir`] and [`project_user_data_dir`], for the same
/// reason: "which project am I in" must have ONE answer, or a run could write tape into one
/// project while reading another's credentials. The walk's rules have been revised three times
/// (#1089, #1101, the deployment shape) and reusing it rather than restating it is what keeps that
/// true across the next revision.
///
/// Like `user_data/` and unlike `settings/`, this answers with where the directory BELONGS whether
/// or not it exists yet: `market_data/` is NOT a marker. A project with no `market_data/` is a fresh install that
/// has recorded nothing, not evidence of a mis-resolution, and the store creates its own root on
/// first write.
pub fn project_data_dir(start: &Path) -> Option<PathBuf> {
    Some(project_root(start)?.join(PROJECT_DATA_DIR))
}

/// [`project_data_dir`] under [`SETTINGS_DIR_ENV`]'s value — the data twin of
/// [`project_state_dir_from`], so ONE variable relocates a whole project rather than half of one.
///
/// See [`project_root_from`] for the strip, the empty-parent refusal and the one residual.
pub fn project_data_dir_from(override_dir: Option<&str>, start: &Path) -> Option<PathBuf> {
    Some(project_root_from(override_dir, start)?.join(PROJECT_DATA_DIR))
}

/// **THE runtime-tool directory: `<project>/bin`** — see [`PROJECT_BIN_DIR`] for what lives under
/// it, why it is a sibling rather than a child, and why it is not `vendor/`.
///
/// Resolved by the SAME walk as every other sibling, for the reason that walk exists: "which
/// project am I in" must have ONE answer. A tool resolved by a second rule could be the one from
/// another project while the credentials came from this one.
///
/// Like `user_data/` and `market_data/` and unlike `settings/`, this answers with where the directory
/// BELONGS whether or not it exists yet: `bin/` is NOT a marker. A project that has never
/// installed a tool is an ordinary fresh install, and the caller's own "is it there" check is what
/// distinguishes that from a mis-resolution.
///
/// ⚠ **The answer is a DIRECTORY, and every tool under it owns a subdirectory rather than sitting
/// loose.** That is not tidiness: `bin/lightgbm/` holds the binary AND the `PROVENANCE` file
/// `vike_ml_training::train::cli::LightGbmCli::new` refuses to start without, so a tool is a directory's worth of
/// files even when only one of them is executable.
pub fn project_bin_dir(start: &Path) -> Option<PathBuf> {
    Some(project_root(start)?.join(PROJECT_BIN_DIR))
}

/// [`project_bin_dir`] under [`SETTINGS_DIR_ENV`]'s value — the tool twin of
/// [`project_data_dir_from`], so ONE variable relocates a whole project rather than part of one.
///
/// **This is the form a binary should call.** The bare walk is `$VIKE_SETTINGS_DIR`-BLIND, so a
/// unit whose service file relocates the project would find its settings in one place and its
/// tools in another — the exact split [`project_log_dir_from`] was added to close after a daemon
/// on the CI box wrote its log beside the executable while reading a relocated settings directory.
///
/// See [`project_root_from`] for the strip, the empty-parent refusal and the one residual.
pub fn project_bin_dir_from(override_dir: Option<&str>, start: &Path) -> Option<PathBuf> {
    Some(project_root_from(override_dir, start)?.join(PROJECT_BIN_DIR))
}

/// **THE scratch directory: `<project>/tmp`** — see [`PROJECT_TMP_DIR`] for what belongs under it,
/// why it is a sibling rather than a child, why it carries no variable of its own, and — the half
/// that is not optional — why nothing may write here without the ownership and sweep in
/// [`crate::scratch`].
///
/// Resolved by the SAME walk as every other sibling, for the reason that walk exists: "which project
/// am I in" must have ONE answer. Scratch resolved by a second rule could land outside the mounted
/// volume while everything else landed inside it, which is the exact failure this directory replaces.
///
/// Like `user_data/`, `market_data/` and `bin/` and unlike `settings/`, this answers with where the
/// directory BELONGS whether or not it exists yet: `tmp/` is NOT a marker. A project that has never
/// staged anything is an ordinary fresh install, and [`crate::scratch::ScratchDir::create_in`]
/// creates the root on first use.
pub fn project_tmp_dir(start: &Path) -> Option<PathBuf> {
    Some(project_root(start)?.join(PROJECT_TMP_DIR))
}

/// [`project_tmp_dir`] under [`SETTINGS_DIR_ENV`]'s value — the scratch twin of
/// [`project_bin_dir_from`], so ONE variable relocates a whole project rather than part of one.
///
/// **This is the form a binary should call**, and here the bare walk's blindness is more than an
/// inconsistency. `$VIKE_SETTINGS_DIR` is how a deployment says where its project folder is — all
/// three shipped units set it precisely so the answer stops depending on `WorkingDirectory=` — and
/// a unit that relocated its project while its scratch kept resolving off the working directory
/// would stage gigabytes somewhere nobody mounted, backs up, or sweeps.
///
/// See [`project_root_from`] for the strip, the empty-parent refusal and the one residual.
pub fn project_tmp_dir_from(override_dir: Option<&str>, start: &Path) -> Option<PathBuf> {
    Some(project_root_from(override_dir, start)?.join(PROJECT_TMP_DIR))
}

/// `<project>/market_data/hist` — the historical-market-data store inside [`project_data_dir`], and the
/// PROJECT rung of [`crate::store_path::resolve_store_root`].
///
/// The caller passes the result down as that function's `project_default` parameter: `store_path`
/// performs no walk and no environment read of its own, so the two modules stay independently
/// testable and the precedence stays a pure function of its arguments. In practice binaries reach
/// this through [`crate::store_path::resolve_store_root_from`], which calls the
/// [`project_hist_store_dir_from`] twin below so the override is never forgotten at a call site.
///
/// ⚠ **No `VIKE_DATA_DIR` variable exists, deliberately.** The `config.store_root` row already
/// names this store outright and already wins over this rung, so a variable would be a second way
/// to say one thing — and the two would then need a documented precedence between them. `user_data/`
/// got its own [`USER_DATA_DIR_ENV`] precisely because it had no such existing override.
pub fn project_hist_store_dir(start: &Path) -> Option<PathBuf> {
    Some(project_data_dir(start)?.join(HIST_SUBDIR))
}

/// [`project_hist_store_dir`] under [`SETTINGS_DIR_ENV`]'s value — **the form every binary should
/// use**, and the one [`crate::store_path::resolve_store_root_from`] calls.
///
/// `VIKE_SETTINGS_DIR` moves settings, credentials and state; it must move the store's default with
/// them, or an operator who relocated their project would read one project's credentials while
/// writing another project's tape. That defect shipped in the first cut of this rung and is what
/// this function exists to close.
pub fn project_hist_store_dir_from(override_dir: Option<&str>, start: &Path) -> Option<PathBuf> {
    Some(project_data_dir_from(override_dir, start)?.join(HIST_SUBDIR))
}

/// [`project_user_data_dir`] with [`USER_DATA_DIR_ENV`]'s value, which WINS over the whole walk.
///
/// Same contract as [`project_settings_dir_from`]: the CALLER reads the variable and passes the
/// value, so this module still touches no environment, and a blank or whitespace-only value is
/// IGNORED rather than honoured — an empty `VIKE_USER_DATA_DIR=` line would otherwise resolve user
/// content to `""` and scan the working directory for strategies.
pub fn project_user_data_dir_from(override_dir: Option<&str>, start: &Path) -> Option<PathBuf> {
    match override_dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => Some(PathBuf::from(p)),
        None => project_user_data_dir(start),
    }
}

/// **THE project root, `<project>`, over an already-resolved settings directory**: the folder the
/// boot's ONE walk found `settings/` in (`vike_boot::boot`'s `Booted::settings_dir`, or the state
/// directory's parent a booted process declared), recovered by stripping that one component. Every
/// `*_beside` resolver below is this root joined with a name.
///
/// It resolves NOTHING. `None` when there is no settings directory, or when its parent is empty (a
/// bare relative `VIKE_SETTINGS_DIR=settings`, whose `""` parent would resolve everything against the
/// WORKING DIRECTORY): the refusal [`project_root_from`] keeps for the walk.
///
/// ⚠ **Never take the root as the strategies folder's parent.** That folder moves into a user's home
/// ([`user_home`]), and its parent is then `users/<id>`, not the project.
pub fn project_root_beside(settings_dir: Option<&Path>) -> Option<PathBuf> {
    settings_dir?.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf)
}

/// [`project_user_data_dir_from`] over an **already-resolved settings directory** instead of a
/// fresh walk — the form a composition root must use, and the reason it exists is a
/// mis-resolution rather than tidiness.
///
/// [`project_user_data_dir_from`]'s own fallback is [`project_user_data_dir`], which WALKS, and that
/// walk is `$VIKE_SETTINGS_DIR`-BLIND. So a root that had already resolved `<project>/settings`
/// through [`project_settings_dir_from`] — honouring the override — then asked for the sibling and
/// silently got a DIFFERENT project's `user_data/` back, whenever the override and the working
/// directory disagreed. Which is the one case the override exists for: all three shipped units set
/// it precisely so the answer stops depending on `WorkingDirectory=`.
///
/// `settings_dir` is that already-resolved `<project>/settings`; the sibling is recovered by
/// stripping the trailing component, exactly as [`project_root_from`] does, with the same
/// empty-parent refusal (a bare relative `VIKE_SETTINGS_DIR=settings` has `""` for a parent, and
/// joining onto that would resolve user content against the WORKING DIRECTORY).
///
/// ⚠ **`override_dir` here is [`USER_DATA_DIR_ENV`], not [`SETTINGS_DIR_ENV`]** — the two are
/// deliberately separate variables, and the settings one has already been spent in producing
/// `settings_dir`. Passing the wrong one relocates user content to the settings directory itself.
///
/// Equal to [`project_user_data_dir_from`] whenever `settings_dir` came from a walk with no
/// settings override — pinned by `the_sibling_agrees_with_the_walk_when_nothing_overrides_it`, so
/// the two spellings cannot drift into two answers for the ordinary case.
pub fn user_data_dir_beside(
    override_dir: Option<&str>,
    settings_dir: Option<&Path>,
) -> Option<PathBuf> {
    match override_dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => Some(PathBuf::from(p)),
        None => Some(project_root_beside(settings_dir)?.join(PROJECT_USER_DATA_DIR)),
    }
}

/// [`project_bin_dir`] over an **already-resolved settings directory** instead of a fresh walk —
/// the [`user_data_dir_beside`] twin, and it exists for that function's reason exactly.
///
/// A composition root has ALREADY resolved `<project>/settings` (through `vike_boot::boot`, which
/// honours `$VIKE_SETTINGS_DIR`), and `crates/vike-boot/tests/one_owner.rs` forbids it asking the
/// filesystem a second time: the bare walk is override-BLIND, so a unit whose service file
/// relocates the project would find its settings in one place and its runtime tools in another.
/// This resolves NOTHING — it strips a component off a directory the caller already has.
///
/// ⚠ **No `override_dir` parameter, and that is [`PROJECT_BIN_DIR`]'s own rule rather than an
/// omission**: that constant has no variable of its own "because every tool under it already has
/// one of its own". `$VIKE_SETTINGS_DIR` relocates the whole project and has already been spent in
/// producing `settings_dir`.
///
/// Same empty-parent refusal as [`user_data_dir_beside`] and [`project_root_from`]: a bare relative
/// `VIKE_SETTINGS_DIR=settings` has `""` for a parent, and joining onto that would resolve tools
/// against the WORKING DIRECTORY.
pub fn bin_dir_beside(settings_dir: Option<&Path>) -> Option<PathBuf> {
    Some(project_root_beside(settings_dir)?.join(PROJECT_BIN_DIR))
}

/// `<project>/market_data/imports` ([`IMPORTS_SUBDIR`]) over an **already-resolved settings
/// directory** — the [`bin_dir_beside`] twin for the archive import root, and for that function's
/// reason exactly: the data daemon has already booted (`vike_boot::boot`, which honours
/// `$VIKE_SETTINGS_DIR`), and `crates/vike-boot/tests/one_owner.rs` forbids it asking the filesystem
/// a second time. This resolves NOTHING — it strips a component off a directory the caller already
/// has and joins two constant names.
///
/// `None` when there is no settings directory, or when it has no parent (a bare relative
/// `VIKE_SETTINGS_DIR=settings`, whose `""` parent would resolve the root against the WORKING
/// DIRECTORY) — the same refusal as [`bin_dir_beside`]. A daemon with no project above it therefore
/// has no imports root and mounts no import lane, which is the design's §2.3 rule rather than a
/// default to invent.
///
/// It does not say whether the directory EXISTS: an archive nobody has synced yet is an ordinary
/// state, and the import lane reports it per dataset rather than refusing to mount.
pub fn imports_dir_beside(settings_dir: Option<&Path>) -> Option<PathBuf> {
    Some(project_root_beside(settings_dir)?.join(PROJECT_DATA_DIR).join(IMPORTS_SUBDIR))
}

/// `<project>/instruments` ([`PROJECT_INSTRUMENTS_DIR`]) over an **already-resolved settings
/// directory** — the [`bin_dir_beside`] twin for the fetched instrument lists, for that function's
/// reason: the data daemon has already booted, and `crates/vike-boot/tests/one_owner.rs` forbids it
/// asking the filesystem a second time. It resolves nothing and says nothing about whether the
/// directory exists: the daemon creates it at its first write. `None` under the same refusal as
/// [`bin_dir_beside`] (no settings directory, or one with an empty parent).
pub fn instruments_dir_beside(settings_dir: Option<&Path>) -> Option<PathBuf> {
    Some(project_root_beside(settings_dir)?.join(PROJECT_INSTRUMENTS_DIR))
}

/// `<project>/models` ([`PROJECT_MODELS_DIR`]), the downloaded model weights, over an
/// **already-resolved settings directory** — the [`bin_dir_beside`] twin, for that function's reason:
/// `vike-nlp` has booted, and asking the filesystem a second time could answer with another project's
/// folder. It resolves nothing and says nothing about whether the folder exists (the fetch creates it).
/// `None` under the same refusal as [`bin_dir_beside`] (no settings directory, or one with an empty
/// parent).
pub fn models_dir_beside(settings_dir: Option<&Path>) -> Option<PathBuf> {
    Some(project_root_beside(settings_dir)?.join(PROJECT_MODELS_DIR))
}

/// `<project>/users/local/strategies` ([`PROJECT_STRATEGIES_DIR`] in [`LOCAL_USER_ID`]'s home), the
/// user's own strategy FILES, over an **already-resolved settings directory** — the [`bin_dir_beside`]
/// twin, for that function's reason: a hub that runs a profile has resolved its settings, and asking
/// the filesystem a second time could answer with another project's folder. It resolves nothing and
/// says nothing about whether the folder exists (a missing folder lists no file). `None` under the same
/// refusal as [`bin_dir_beside`] (no settings directory, or one with an empty parent).
///
/// A mount trades a file of THIS folder only; a backtest also reads the library behind it
/// ([`library_strategies_dir`]).
pub fn strategies_dir_beside(settings_dir: Option<&Path>) -> Option<PathBuf> {
    Some(
        user_home(&project_root_beside(settings_dir)?, LOCAL_USER_ID)?.join(PROJECT_STRATEGIES_DIR),
    )
}

/// **The user's HOME over an already-resolved settings directory**: [`LOCAL_USER_ID`]'s
/// [`user_home`] under [`project_root_beside`], the folder a user's indicators, research, runs and
/// marks hang off ([`USER_HOME_DIRS`]). `override_dir` is [`USER_DATA_DIR_ENV`]'s value, which names
/// the folder OUTRIGHT, as it named those four before they moved out of `user_data/` (a blank value is
/// ignored, as [`user_data_dir_beside`] ignores it). `None` under [`bin_dir_beside`]'s refusal.
pub fn user_home_beside(
    override_dir: Option<&str>,
    settings_dir: Option<&Path>,
) -> Option<PathBuf> {
    match override_dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => Some(PathBuf::from(p)),
        None => user_home(&project_root_beside(settings_dir)?, LOCAL_USER_ID),
    }
}

/// **The strategy LIBRARY under `project_root`**: the release's shipped files at
/// [`SHIPPED_STRATEGIES_DIR`], read-only and replaced by every deploy; in a SOURCE CHECKOUT (a root
/// whose `Cargo.toml` declares a `[workspace]`) the tracked `strategies/` folder those files are packed
/// from. A backtest reads a file here when the user's own folder ([`strategies_dir_beside`]) has none
/// by that name; a mount never does. Says nothing about whether the folder exists.
pub fn library_strategies_dir(project_root: &Path) -> PathBuf {
    if declares_a_workspace(&project_root.join(super::CARGO_MANIFEST)) == Some(true) {
        return project_root.join(PROJECT_STRATEGIES_DIR);
    }
    SHIPPED_STRATEGIES_DIR.split('/').fold(project_root.to_path_buf(), |p, c| p.join(c))
}

/// **The user folders still at their place from before the move into a home**: each
/// `(old place, new place)` whose old place exists while the new one does not, for [`LOCAL_USER_ID`]
/// under `project_root`. The old places are `strategies/` and `user_data/{indicators,research,runs,marks}`;
/// a source checkout's tracked `strategies/` is the library, never one of them. Empty once moved.
///
/// Nothing here moves a folder: `deploy/docker/vikectl`'s `match_layout` does, on a server, in its stop
/// window; an own install moves them by hand (`mv OLD NEW`, each pair). A reader names them in words.
pub fn folders_before_the_move(project_root: &Path) -> Vec<(PathBuf, PathBuf)> {
    let Some(home) = user_home(project_root, LOCAL_USER_ID) else { return Vec::new() };
    let checkout = declares_a_workspace(&project_root.join(super::CARGO_MANIFEST)) == Some(true);
    USER_HOME_DIRS
        .iter()
        .filter(|name| !(checkout && **name == PROJECT_STRATEGIES_DIR))
        .map(|name| {
            let old = if *name == PROJECT_STRATEGIES_DIR {
                project_root.join(name)
            } else {
                project_root.join(PROJECT_USER_DATA_DIR).join(name)
            };
            (old, home.join(name))
        })
        .filter(|(old, new)| old.is_dir() && !new.exists())
        .collect()
}

/// **A user's HOME, `<project>/users/<user_id>`** ([`PROJECT_USERS_DIR`]): the folder of that person's
/// own files, [`USER_HOME_DIRS`], with [`LOCAL_USER_ID`] on a single-person install. `project_root` is
/// the booted project's ([`project_root_beside`]); this resolves nothing and creates nothing.
///
/// `None` when `user_id` is not a plain name (1 to 64 ASCII letters, digits, `_` or `-`): the id comes
/// from outside, a site's account, and becomes a path component, so a `..`, a separator or a drive
/// prefix would lead out of `users/`. Refused, never rewritten.
pub fn user_home(project_root: &Path, user_id: &str) -> Option<PathBuf> {
    let plain = (1..=64).contains(&user_id.len())
        && user_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    plain.then(|| project_root.join(PROJECT_USERS_DIR).join(user_id))
}

/// [`LOCAL_USER_ID`]'s [`user_home`] under the project the WALK finds from `start`: what every walked
/// user resolver below joins onto. `None` when no project is found.
fn walked_home(start: &Path) -> Option<PathBuf> {
    user_home(&project_root(start)?, LOCAL_USER_ID)
}

/// `<project>/users/local/indicators` — user-WRITTEN indicators, resolved by the same walk.
///
/// `None` when no project is found, exactly like its siblings: an absent project is the ordinary
/// unconfigured state, not an error.
pub fn user_indicators_dir(start: &Path) -> Option<PathBuf> {
    Some(walked_home(start)?.join(INDICATORS_SUBDIR))
}

/// `<project>/user_data/strategy-builds` — the BUILT `cdylib` artifacts a runtime-loaded Rust strategy is
/// `dlopen`ed from, one `<name>-<sha256>.so` per build.
///
/// ⚠ **Not a source directory.** The `.rs` a user writes lives under the user's `strategies/`
/// folder ([`strategies_dir_beside`]); this holds what the BUILDER SERVICE produced from it, named
/// by the sha256 of the source so a run can be bound to the exact code it reports on.
///
/// ⚠ **ONLY THE READER RESOLVES THROUGH THIS FUNCTION, and the asymmetry is the load-bearing
/// part.** This doc claimed "both halves of the runtime-strategy-file flow resolve it through this one
/// function — the builder writes here and the backtest server reads here", and the builder half
/// was simply false: `vike-strategy-builder` resolves nothing at all. It takes its output
/// directory as an environment variable its unit sets to a literal, deliberately (that binary
/// performs no project walk — see its own module doc's scope note), so the two halves are NOT one
/// resolution. What makes them meet is an operator substituting ONE project root into both units
/// while both name the same root-relative leaf, which is the same arrangement the hist store
/// already uses for the datahub/backtest pair — and because that is a deployment fact rather than
/// a code fact, it is held by a gate over the unit files rather than by this function:
/// `crates/vike-ops/tests/container_deploy/deploy_layout_gate/strategy_file_and_profile.rs`'s
/// `every_shipped_strategy_file_artifact_dir_is_one_spelling`.
///
/// `None` when no project is found, exactly like its siblings: an absent project is the ordinary
/// unconfigured state, and a checkout that has built no strategy file simply has no such directory.
pub fn user_strategy_files_dir(start: &Path) -> Option<PathBuf> {
    Some(project_user_data_dir(start)?.join(STRATEGY_BUILDS_SUBDIR))
}

/// `<project>/users/local/runs/runs.db` — EVERY run the user has produced, of every kind, in one database. See
/// [`RUNS_DB_FILE`] and [`RUNS_SUBDIR`] for why there is one such store rather than one per kind of run.
///
/// Resolved by the SAME walk as [`project_user_data_dir`] and its siblings, so "which project am I
/// in" keeps ONE answer: a run must not land in one project while the strategy that produced it was
/// read from another.
///
/// Like every user resolver and unlike [`project_settings_dir`], this answers with where the
/// database BELONGS whether or not it exists. The home is not a marker and neither is `runs/runs.db`:
/// a project that has run nothing is a fresh install, not a mis-resolution, and creating the
/// database belongs to whoever writes the first run.
pub fn user_runs_db(start: &Path) -> Option<PathBuf> {
    Some(walked_home(start)?.join(RUNS_SUBDIR).join(RUNS_DB_FILE))
}

/// [`user_runs_db`] with the `VIKE_USER_DATA_DIR` override applied (it names the folder that holds
/// `runs/runs.db`, as [`user_home_beside`] reads it), so the runs database and every other user folder
/// answer from ONE walk.
///
/// ⚠ It exists because they did not. `crates/vike-backtesthub/src/backtest_cli.rs`'s `persist_run`
/// carried this as a DECLARED RESIDUAL: an operator who redirected `user_data` got their indicators
/// from the override and their runs from the project walk, silently, in one process.
///
/// The value is a PARAMETER and nothing here reads the environment — the BINARY sweeps
/// `std::env::vars()` once and hands the answer down, which is the rule
/// `crates/vike-ops/tests/settings_secrets/settings_registry.rs`'s `LIBRARY_PIN` ratchets. A blank value is ignored
/// rather than honoured, exactly as [`project_user_data_dir_from`] already does.
pub fn user_runs_db_from(explicit: Option<&str>, start: &Path) -> Option<PathBuf> {
    match explicit.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => Some(PathBuf::from(p).join(RUNS_SUBDIR).join(RUNS_DB_FILE)),
        None => user_runs_db(start),
    }
}

/// `<project>/users/local/research/studies` — BOTH study tiers under one root, which is what a
/// listing over the tree needs. See [`STUDIES_SUBDIR`] for why the tiers are the strategy tree's
/// own, and [`RESEARCH_SUBDIR`] for why a study is filed apart from a strategy.
///
/// It exists as its own resolver, unlike its strategy twin, because a listing over both tiers takes
/// their PARENT, and a caller stripping a component off a tier resolver's answer ("minus its leaf")
/// is one edit away from stripping the wrong one. `crates/vike-study-runner/src/listing.rs`'s
/// `list_studies` takes this directly.
pub fn user_studies_dir(start: &Path) -> Option<PathBuf> {
    Some(walked_home(start)?.join(RESEARCH_SUBDIR).join(STUDIES_SUBDIR))
}

/// `<project>/users/local/research/studies/rhai` — user-authored interpreted studies.
///
/// Present on every install, including a shipped binary: an interpreted artifact needs no
/// toolchain.
pub fn user_rhai_studies_dir(start: &Path) -> Option<PathBuf> {
    Some(user_studies_dir(start)?.join(RHAI_SUBDIR))
}

/// `<project>/users/local/research/studies/rust` — user-authored Rust study FILES, one folder each
/// (`<name>/<name>.rs` and its sibling modules).
///
/// Since 2026-11-15 (the owner's rule: a study is a FILE, built, loaded and sandboxed exactly like a
/// strategy file) a study copied here runs on an installed release too: the runtime builder builds
/// it and the sandbox runs it, with no rebuild of vike.
pub fn user_rust_studies_dir(start: &Path) -> Option<PathBuf> {
    Some(user_studies_dir(start)?.join(RUST_SUBDIR))
}

/// Whether `name` may name a Rust study's folder under [`user_rust_studies_dir`]: `[a-z][a-z0-9_]*`, because
/// the folder's name is its entry file's stem, a Rust module. One rule for the host that reads the folder
/// (`vike-backtesthub`'s `study_sandbox`) and the builder that compiles it (`vike-strategy-builder`'s
/// `render`); a name arrives on the wire, so it is refused, never rewritten. The Rhai tier's charset is wider.
pub fn is_rust_study_name(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `<project>/user_data/logs` — logs belonging to work the USER ran, distinct from the app's own
/// runtime log under [`project_log_dir`].
///
/// The split is by owner, which is how MetaTrader draws it too (platform `Logs/` vs the tester's own
/// tree): a daemon on a server has no `user_data/` at all, while a backtest trace is the user's to
/// read and delete.
///
/// ⚠ **The two files under it have deliberately OPPOSITE defaults.** `compile.log` is always
/// written — it is bounded by the number of strategies rather than by runtime, and a user whose
/// script failed to parse needs one obvious place to look. Per-run backtest traces are OPT-IN,
/// because their size scales with runtime and this workspace has already written 6.4 GB in an hour
/// and 341 GB on one long run. Freqtrade writes no log at all without `--logfile`, and that instinct
/// is right for anything unbounded.
///
/// ⚠ **`$VIKE_LOG_DIR` must NOT redirect this.** That variable moves the APP log; if a user's run
/// history followed it, setting it for a daemon would silently relocate their backtests.
pub fn user_logs_dir(start: &Path) -> Option<PathBuf> {
    Some(project_user_data_dir(start)?.join(LOGS_SUBDIR))
}

/// The project's STATE directory — `<project>/settings/state` — where program-written JSON lives
/// (`pace.json`, workspace state).
///
/// A sub-directory of [`project_settings_dir`], not a sibling, so everything the app owns is under
/// one folder. It is separate from the TOMLs beside it because these files are written by the
/// PROGRAM: a program rewriting a file a human is editing loses that human's work, and keeping the
/// two in one directory invites exactly that.
pub fn project_state_dir(start: &Path) -> Option<PathBuf> {
    Some(project_settings_dir(start)?.join(STATE_SUBDIR))
}

/// [`project_state_dir`] under [`project_settings_dir_from`]'s override — the state twin, so a
/// binary that relocates settings relocates the state under them with the same one variable.
pub fn project_state_dir_from(override_dir: Option<&str>, start: &Path) -> Option<PathBuf> {
    Some(project_settings_dir_from(override_dir, start)?.join(STATE_SUBDIR))
}

/// [`project_state_dir_from`] with the override taken out of a composition root's own
/// `std::env::vars()` sweep — [`SETTINGS_DIR_ENV`] and nothing else, the one fact
/// `vike_secrets::open_credential_store` takes out of the same map, so a
/// root handing its sweep to both gets ONE answer to "which project".
///
/// For a root that owns a sweep and boots nothing: a one-shot tool in a bridge crate, where a
/// lookup of `VIKE_SETTINGS_DIR` by name in the tool itself would be a `Layer::Binary` row read by
/// a bridge, which `crates/vike-ops/tests/settings_secrets/settings_registry/library_ratchet.rs`'s
/// `no_venue_setting_is_read_from_the_environment` refuses. PURE by this module's rule: `env` is a
/// parameter, and nothing here reads the process environment.
pub fn project_state_dir_from_env(
    env: &std::collections::HashMap<String, String>,
    start: &Path,
) -> Option<PathBuf> {
    project_state_dir_from(env.get(SETTINGS_DIR_ENV).map(String::as_str), start)
}

/// The project's LOG directory — `<project>/settings/state/logs`, [`project_state_dir`] plus
/// [`LOGS_SUBDIR`].
///
/// A rolling trace file is program-written state by this module's own test (delete it and the
/// program writes a new one; nothing about behaviour changes permanently), so it belongs under the
/// state root with everything else the program owns. It had ended up in `<exe_dir>/logs` instead —
/// `target/debug/logs/vike-tradehub.<date>` in a checkout, a directory `cargo clean` deletes, and
/// on a deployment a directory beside the binary an operator has no reason to open.
///
/// A DIRECTORY rather than a file, because `tracing_appender` rolls a file per day per binary
/// inside it (`vike-tradehub.2026-08-05`, `vike-recorder.2026-08-05`, …).
///
/// PURE, like everything here: `start` is the caller's working directory, and the BINARY hands the
/// result to `vike_log::LogConfig::project_dir`. vike-log cannot compute this itself — it is
/// deliberately the bottom layer and depends on no crate at all — and `$VIKE_LOG_DIR` still wins
/// over whatever this returns.
pub fn project_log_dir(start: &Path) -> Option<PathBuf> {
    Some(project_state_dir(start)?.join(LOGS_SUBDIR))
}

/// [`project_log_dir`] under [`project_settings_dir_from`]'s override — the log twin of
/// [`project_state_dir_from`], so ONE variable relocates a whole project rather than most of one.
///
/// It exists because [`project_log_dir`] was the one member of this family with no `_from` sibling,
/// and the daemon that needed it (`vike-recorder`) therefore resolved its rolling log purely from
/// the working directory while its shipped unit set `VIKE_SETTINGS_DIR` and its runbook claimed
/// that made the answer "independent of WorkingDirectory". Measured: with the variable set to one
/// directory and the CWD under no project marker at all, the log landed in `<exe_dir>/logs`.
pub fn project_log_dir_from(override_dir: Option<&str>, start: &Path) -> Option<PathBuf> {
    Some(project_state_dir_from(override_dir, start)?.join(LOGS_SUBDIR))
}

/// The path to WRITE `name` to: `<state_dir>/<name>`, creating `<state_dir>` lazily.
///
/// `Err` (never a panic) when there is no resolvable state dir, when it cannot be created (a
/// read-only `HOME`, or a plain file sitting where the directory should be), or when the target
/// file is a SYMLINK (below). The caller reports it or skips the save; there is no second location
/// to fall back to.
///
/// # A symlinked state FILE is refused; a symlinked state DIRECTORY is not
///
/// Every caller takes this path and `fs::write`s it, which TRUNCATES whatever a link points at and
/// replaces its contents with something the program chose. So the refusal is aimed at exactly
/// that: the WRITE TARGET.
///
/// * **The file: refused.** Nothing under `settings/state` has a reason to be redirected
///   file-by-file. These files are program-written and re-derivable by definition (that is the test
///   that put them here rather than beside the TOMLs), their names are constants in the calling
///   crates, and a link at one of them buys an operator nothing they cannot get by relocating the
///   directory. What it DOES buy anyone else is a truncate-and-overwrite primitive aimed wherever
///   they point it.
/// * **The directory: allowed.** Pointing `settings/` or `settings/state` at shared or larger
///   storage is a legitimate setup — the filesystem's spelling of the same intent
///   [`SETTINGS_DIR_ENV`] and `VIKE_STATE_ROOT` serve — and the write still lands inside a
///   directory the operator chose, under that directory's own permissions. Refusing it would break
///   real deployments and prevent nothing: the target would still be a plain file.
///
/// ⚠ **This is a CHECK, not an enforcement.** The path is returned and opened later, so a symlink
/// planted in between is not caught — closing that needs `O_NOFOLLOW` at the caller's own `open`
/// (which the cTrader authorize tool's token-file writer did, for the file with the worst payload,
/// until that file was deleted on 2026-10-31). What this DOES close is the realistic case: a link
/// that is already sitting there when the program starts.
pub fn write_path(state_dir: Option<&Path>, name: &str) -> std::io::Result<PathBuf> {
    let dir = state_dir.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no state directory: no state-root override and no per-user data/home directory is set",
        )
    })?;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(name);
    // `symlink_metadata`, so the link itself is what is inspected rather than whatever it points
    // at. An `Err` here is "nothing is there yet", the normal first-write case.
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "{} is a symlink: refusing to write program state through it, because the write \
                 would truncate whatever it points at. Remove the link, or relocate the whole \
                 state directory with {SETTINGS_DIR_ENV} (a symlinked DIRECTORY is fine).",
                path.display()
            ),
        ));
    }
    Ok(path)
}

/// **The project token**: the content of [`PROJECT_TOKEN_FILE`] under the already-resolved `state_dir`, trimmed
/// (`""` for a file of whitespace). It resolves nothing and creates nothing: the gatewayhub makes the file, and a
/// caller that finds no token makes or refuses as its own rule says.
///
/// # Errors
///
/// The read's own (no file, an unreadable one), for the caller to word. The token names a folder and is no
/// secret, so the error may be shown.
pub fn read_project_token(state_dir: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(state_dir.join(PROJECT_TOKEN_FILE)).map(|text| text.trim().to_string())
}
