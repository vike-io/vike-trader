//! THE ONE WAY a test in this crate spawns the shipped `backtesthub` engine: inside a SCRATCH directory
//! the test owns, never inside the checkout it was built in.
//!
//! ⚠ **Why this is a helper and not a habit.** The engine persists every finished run and every
//! search under `<project>/user_data/runs/`, and it finds `<project>` by walking UP from its WORKING
//! DIRECTORY. A child spawned with no `current_dir` inherits the test process's, which under
//! `cargo test` is this crate's directory — so the walk found the checkout's `[workspace]` manifest
//! and every run the test made landed in `<checkout>/user_data/runs`, at exit 0, in a test that
//! passed. `optimizer_cli.rs`'s `run_via` did exactly that, and so did the `run` before it: on
//! 2026-09-26 every verification lane on both boxes held hundreds to thousands of run directories,
//! and the profile each manifest names attributed them to that file's fixtures almost to a run.
//! `search_persist_cli.rs` had pinned its child's directory all along — the file beside it had not,
//! and nothing said it must.
//!
//! So every spawn goes through [`Scratch::engine`], and `search_persist_cli.rs`'s
//! `every_engine_spawn_goes_through_the_scratch_helper` fails a test file that names the engine
//! binary anywhere else.
//!
//! What [`Scratch::engine`] pins, and why each one:
//!
//! * **The working directory** — the scratch itself. For a [`Scratch::project`] the walk then
//!   resolves THIS directory, so the log directory, `<project>/tmp` and the settings land in it too,
//!   not only the runs.
//! * **`VIKE_SETTINGS_DIR`** — always a settings directory this scratch owns, holding the
//!   `config.datahub_addr` row the child dials (see the last bullet). For a project scratch it is
//!   `<scratch>/settings`; for [`Scratch::outside_any_project`] it is a SEPARATE throwaway one.
//!   The boot's ONE walk answers from it, so it moves the runs root too (`<settings>/../user_data`
//!   unless `VIKE_USER_DATA_DIR` names one), which is why that scratch blocks its `user_data/`.
//! * **`VIKE_USER_DATA_DIR`** (a project scratch only) — named outright, so the runs directory
//!   does not depend on the walk at all. Not idle: a `settings/`
//!   marker does NOT outrank a `[workspace]` manifest above it (the walk ranks by the strength of the
//!   evidence, and `crates/vike-paths/src/state_path.rs`'s `project_settings_dir` names a
//!   deployment "installed INSIDE a checkout" as its one accepted residual), so a scratch created
//!   INSIDE a checkout — a `TMPDIR` pointed into one — would resolve the checkout again while
//!   every assertion here still read the scratch.
//! * **`VIKE_USER_DATA_DIR` REMOVED** for [`Scratch::outside_any_project`], whose subject is a run
//!   with nowhere to persist — a value inherited from the box would hand it one.
//! * **The retired variables removed** — a box that still exports one would have the child refuse to
//!   start (decision 0111) rather than run the test.
//! * **The `preferences.log_file_level` ROW at `off`** — the file log layer defaults to `trace`, and
//!   nothing here wants a JSON log, in the scratch or anywhere else. Every arm reads the row before
//!   its subscriber exists.
//! * **The datahub address is the `config.datahub_addr` ROW, defaulted to [`NO_DATAHUB`]** — a test
//!   that reached for history without naming a hub fails loudly instead of dialling
//!   `127.0.0.1:7878`, which on a the CI box lane is the box's REAL datahub. A caller that serves one
//!   (`local_datahub.rs`) writes its address with [`Scratch::dial`] before spawning.
//!
//! Declared ONCE, by the `engine_cli` group binary (`tests/engine_cli.rs`) whose three suites spawn
//! the engine (`help_cli`, `optimizer_cli`, `search_persist_cli`), so it compiles once: a file under
//! `tests/support/` is no test target of its own.

use std::path::{Path, PathBuf};
use std::process::Command;

use vike_paths::state_path::{
    PROJECT_SETTINGS_DIR, PROJECT_USER_DATA_DIR, RUNS_DB_FILE, RUNS_SUBDIR, SETTINGS_DIR_ENV,
    USER_DATA_DIR_ENV,
};

/// An address nothing listens on (port 1 is `tcpmux`, never served here) — what every spawn dials
/// unless its caller names a hub of its own. See this module's doc for why the default would be the
/// wrong answer.
pub const NO_DATAHUB: &str = "127.0.0.1:1";

/// The retired variables (decision 0111), REMOVED from every child so a box that still exports
/// one cannot turn a test into a startup refusal. Composed, so the registry's literal sweep reads
/// no fixture here.
const RETIRED_VARS: [&str; 3] = [
    concat!("VIKE", "_HIST_STORE"),
    concat!("VIKE", "_DATAHUB_STORE"),
    concat!("VIKE", "_LOG_FILE_LEVEL"),
];

/// Write `hub` as the `config.datahub_addr` row of the settings database under `settings`, beside
/// the `preferences.log_file_level` row at `off` — ONE plant, which replaces the whole settings
/// table (nothing else is planted here).
fn plant_hub(settings: &Path, hub: &str) {
    vike_secrets::plant_settings_rows(
        settings,
        &vike_secrets::StoredSettings {
            settings: vec![
                vike_secrets::SettingRow {
                    section: "config".to_string(),
                    key: "datahub_addr".to_string(),
                    value: serde_json::Value::String(hub.to_string()).to_string(),
                },
                vike_secrets::SettingRow {
                    section: "preferences".to_string(),
                    key: "log_file_level".to_string(),
                    value: "\"off\"".to_string(),
                },
            ],
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| {
        panic!("plant config.datahub_addr = {hub} under {}: {e}", settings.display())
    });
}

/// The text of `trend/buy_hold.rhai`, the strategy file every engine fixture profile names
/// (`[strategy] file`): one market buy of `size` (its trade size, `{ order_units = 1.0 }` unless the
/// run states one) on the first bar, held to the end. A `.rhai` file, so
/// the SHIPPED binary runs it in its own process: a `.rs` file would go to a sandboxed child, and these
/// suites test the engine's flags and documents, not the sandbox. Its header declares every key a
/// fixture hands it (a file accepts no undeclared key): `alpha` and `beta` it never reads, which is
/// what lets a grid carry axes that move nothing. Both are numbers: a `.rhai` file is refused a value
/// its script cannot read (`profile.strategy.params.value_not_number_for_rhai`).
const BUY_HOLD_SCRIPT: &str = "// A buy-and-hold test strategy: one market buy of `size`, held.\n\
// ```toml\n\
// [strategy]\n\
// runs_on = \"backtest\"\n\
// [params.size]\n\
// type = \"size\"\n\
// default = { order_units = 1.0 }\n\
// [params.alpha]\n\
// type = \"number\"\n\
// [params.beta]\n\
// type = \"number\"\n\
// ```\n\
fn on_bar(strategy) {\n\
    if strategy.position() == 0.0 { strategy.order(Long).label(\"buy\"); }\n\
}\n";

/// Plant `trend/buy_hold.rhai` in the user's `users/local/strategies/` folder of the project of `settings`, where
/// the engine reads it.
fn plant_strategies(settings: &Path) {
    let file = vike_paths::state_path::strategies_dir_beside(Some(settings))
        .expect("a settings directory has a parent")
        .join("trend")
        .join("buy_hold.rhai");
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("the strategies folder");
    std::fs::write(&file, BUY_HOLD_SCRIPT).expect("the buy-and-hold file");
}

/// A throwaway directory to run the engine in, removed with everything the engine wrote into it
/// when this is dropped.
pub struct Scratch {
    dir: tempfile::TempDir,
    /// Whether this scratch is a PROJECT (it carries the `settings/` marker and the engine is told
    /// so) or deliberately outside one.
    project: bool,
    /// The settings directory the child is pointed at — see the module doc's `VIKE_SETTINGS_DIR`
    /// bullet.
    settings: PathBuf,
    /// The separate throwaway that holds `settings` for a scratch OUTSIDE any project, kept so it
    /// lives as long as this scratch.
    _outside_settings: Option<tempfile::TempDir>,
}

impl Scratch {
    /// A scratch PROJECT: a `settings/` marker — the self-describing marker
    /// `vike_paths::state_path::project_settings_dir` answers with at the nearest level — so the
    /// engine resolves its project, and therefore its runs directory, HERE.
    ///
    /// `tempfile`, never a fixed name under the system temp directory —
    /// `crates/vike-ops/tests/hygiene/temp_path_gate.rs` says why.
    pub fn project() -> Self {
        let dir = tempfile::tempdir().expect("a scratch project");
        let settings = dir.path().join(PROJECT_SETTINGS_DIR);
        std::fs::create_dir_all(&settings).expect("the project marker");
        plant_hub(&settings, NO_DATAHUB);
        plant_strategies(&settings);
        Scratch { dir, project: true, settings, _outside_settings: None }
    }

    /// A scratch that is NOT a project — no marker, and no `VIKE_USER_DATA_DIR` handed down — for
    /// the tests whose subject is a run that has nowhere to persist.
    ///
    /// "Nowhere" is the project the boot answers from `VIKE_SETTINGS_DIR` (a separate throwaway,
    /// which must exist: it holds the datahub row the run dials): a FOLDER stands where its home's
    /// runs database would be, so no run can be saved (the store refuses a folder as a database).
    pub fn outside_any_project() -> Self {
        let dir = tempfile::tempdir().expect("a scratch directory");
        let outside = tempfile::tempdir().expect("a settings directory outside the scratch");
        let settings = outside.path().join(PROJECT_SETTINGS_DIR);
        std::fs::create_dir_all(&settings).expect("the settings directory");
        plant_hub(&settings, NO_DATAHUB);
        plant_strategies(&settings);
        // A FOLDER where the user's runs database would be (`users/local/runs/runs.db`), so no run can be saved.
        let runs = vike_paths::state_path::user_home_beside(None, Some(&settings))
            .expect("a settings directory has a parent")
            .join(RUNS_SUBDIR)
            .join(RUNS_DB_FILE);
        std::fs::create_dir_all(&runs).expect("a folder where users/local/runs/runs.db would be");
        Scratch { dir, project: false, settings, _outside_settings: Some(outside) }
    }

    /// Point the child at the datahub `hub` — the `config.datahub_addr` row of this scratch's
    /// settings database. Call it before [`Scratch::engine`].
    pub fn dial(&self, hub: &str) {
        plant_hub(&self.settings, hub);
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// `<scratch>/user_data/runs/runs.db` — the runs database a [`Scratch::project`]'s runs land in.
    pub fn runs_root(&self) -> PathBuf {
        self.dir.path().join(PROJECT_USER_DATA_DIR).join(RUNS_SUBDIR).join(RUNS_DB_FILE)
    }

    /// The address of every run of [`Scratch::runs_root`], finished or not (a search still writing its ledger is a
    /// scan's `RunUnfinished` row), sorted — the listing a Studio Research tab would build, and what a flood would
    /// show up in.
    pub fn run_dirs(&self) -> Vec<PathBuf> {
        let scan = vike_runs::scan_runs(&self.runs_root());
        let unfinished = scan.diagnostics.iter().filter_map(|d| match d {
            vike_runs::ScanDiagnostic::RunUnfinished { dir, .. } => Some(dir.clone()),
            _ => None,
        });
        let mut out: Vec<PathBuf> =
            scan.runs.iter().map(|run| run.dir.clone()).chain(unfinished).collect();
        out.sort();
        out
    }

    /// The shipped `backtesthub` binary as a `Command`, pinned to this scratch — see the module doc for
    /// what is pinned and why. Add the argv, and a datahub address if the run reads history.
    pub fn engine(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_backtesthub"));
        cmd.current_dir(self.path()).env(SETTINGS_DIR_ENV, &self.settings);
        for retired in RETIRED_VARS {
            cmd.env_remove(retired);
        }
        if self.project {
            cmd.env(USER_DATA_DIR_ENV, self.path().join(PROJECT_USER_DATA_DIR));
        } else {
            cmd.env_remove(USER_DATA_DIR_ENV);
        }
        cmd
    }
}
