//! A scratch RUNS DATABASE for this crate's unit tests: `<tmp>/runs/runs.db` (`vike_paths::state_path::RUNS_DB_FILE`), the
//! folder held with it. A runs root is a database's path, never a folder (`crates/vike-runs/CLAUDE.md`'s traps), and
//! a sibling a test names (a marks store, a home's files) goes beside it in the folder.

use std::path::{Path, PathBuf};

/// A scratch runs database and the folder it is in, both removed when dropped.
pub(crate) struct ScratchRuns {
    folder: tempfile::TempDir,
    db: PathBuf,
}

impl ScratchRuns {
    pub(crate) fn new() -> Self {
        let folder = tempfile::tempdir().expect("a scratch folder");
        let db = folder
            .path()
            .join(vike_paths::state_path::RUNS_SUBDIR)
            .join(vike_paths::state_path::RUNS_DB_FILE);
        ScratchRuns { folder, db }
    }

    /// The runs database: the runs root a test hands the code.
    pub(crate) fn path(&self) -> &Path {
        &self.db
    }

    /// The folder the database is in, for its siblings (a marks store).
    pub(crate) fn folder(&self) -> &Path {
        self.folder.path()
    }
}

/// Every run of the runs database `runs`, finished or not (a run minted and not yet finished is a scan's
/// `RunUnfinished` row), by id.
pub(crate) fn every_run(runs: &Path) -> Vec<String> {
    let scan = vike_runs::scan_runs(runs);
    let unfinished = scan.diagnostics.iter().filter_map(|d| match d {
        vike_runs::ScanDiagnostic::RunUnfinished { run_id, .. } => Some(run_id.clone()),
        _ => None,
    });
    let mut ids: Vec<String> =
        scan.runs.iter().map(|run| run.run_id.clone()).chain(unfinished).collect();
    ids.sort();
    ids
}
