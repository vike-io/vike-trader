//! The SCAN RULES of a runs database (`users/<id>/runs/runs.db`, `crate::store`'s module doc) — every run of every kind,
//! read through the COMMON manifest. The ONE scan: `vike-trader`'s `runs` verbs call [`scan_runs`] directly, and the
//! Studio's results surface (`crates/vike-study-runner/src/listing.rs`'s `list_runs`, which decision 0031
//! pins the study runner beside) calls it too; each keeps only its own rendering. They used to
//! carry a twin each, the rules restated by hand. The owner's ruling of 2026-11-09 is the split:
//! the rules here, the listing there (decision 0031's amendment).
//!
//! # What a listing may assume about a run, and what it may not
//!
//! It reads the COMMON manifest and nothing else, so ONE row renders a backtest, a research run and
//! a kind invented next year — the kind-specific `detail` subtree is carried through untouched for
//! a caller that recognises it. Nothing here opens the report: its NAME is common and its CONTENT is
//! the producer's own business, so this reports whether it is THERE: whether the run holds the section it is made
//! from, no section read.
//!
//! # A run saved in a FOLDER is not listed
//!
//! A run saved before the runs database (decision 0078's amendment of 2026-12-15) is a folder under `<home>/runs/`,
//! beside `runs.db` in the same folder: it is not read and not migrated, and the scan names each such folder (a
//! sub-folder named like a run id) as a [`ScanDiagnostic::RunUnreadable`] that says to remove it, never a row and never
//! a crash (the owner's word of that day, as decision 0325 left the runs before its split). The database file is never
//! taken for one: a run's address is `<runs.db>/<id>`, under the FILE, so no folder is ever an address of a run.
//!
//! # Absent is silent; unreadable is an ERROR with its own row
//!
//! A fresh install has no runs database at all (`vike_paths::state_path::user_runs_db` answers with where it BELONGS
//! rather than one it found), so "nothing there" is the ordinary state. A database that EXISTS and cannot be read (or
//! fails its integrity check) is the opposite: a permissions bug wearing the "not configured yet" answer looks exactly
//! like a correct fresh install while every run silently vanishes — the line the credential store draws too.
//!
//! # Nothing is skipped in silence
//!
//! Every failure is a named [`ScanDiagnostic`] carrying its path and its fix. A manifest that will
//! not parse, and a run with no manifest yet, are rows rather than absences.
//!
//! # Determinism
//!
//! Runs are sorted by id, which for a minted id is chronological: only the
//! `<unix-seconds>` PREFIX of `<unix-seconds>-<address|pid>-<seq>` is load-bearing for the sort, and
//! unix seconds are ten digits until the year 2286 (`crate::run_id_at`).
//!
//! The root is a `&Path` PARAMETER and nothing here resolves one — the crate doc's rule.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use vike_utility::errors::DiagnosticSeverity;

use crate::store::{self, Listed};
use crate::{MANIFEST_FILE, RunManifest, RunReadError};

/// One run whose COMMON manifest was read.
#[derive(Debug, Clone)]
pub struct ScannedRun {
    /// The run's id in its database, which is the address the run is found at.
    ///
    /// ⚠ Deliberately the row's id rather than [`RunManifest::run_id`], which is duplicated into
    /// the document and can therefore disagree with it (a manifest written for another run). The row is
    /// what a caller opens, so the row decides — and the disagreement is reported as
    /// [`ScanDiagnostic::RunIdMismatch`] rather than silently resolved.
    pub run_id: String,
    /// The run's ADDRESS, `<runs root>/<run id>` (`crate::store`'s module doc): what every reader takes.
    pub dir: PathBuf,
    /// The common manifest, verbatim — including the kind-specific `detail` subtree, untouched ([`scan_runs`]; a
    /// [`scan_runs_common`] row keeps `detail` as its `strategy_file` and `input_key` alone).
    pub manifest: RunManifest,
    /// Whether the run holds its report document ([`crate::REPORT_FILE`], read with `crate::read_document`). Nothing here
    /// opens it.
    pub has_report: bool,
    /// The numbers its runs-list row carries (decision 0331): a backtest server's `ListRuns` row, which a reader of a
    /// copied run reads before its report. Every one absent from [`scan_runs`], which reads no row column.
    pub figures: crate::RunFigures,
}

/// What one scan of a runs database found.
#[derive(Debug, Clone)]
pub struct RunScan {
    /// The root that was scanned — carried so a rendered list says WHICH tree it is about, which
    /// matters the moment `VIKE_USER_DATA_DIR` is in play.
    pub root: PathBuf,
    /// The runs, in id order, each row shared ([`std::sync::Arc`]) with whoever reads it next.
    pub runs: Vec<Arc<ScannedRun>>,
    /// Everything the scan could not use, named.
    pub diagnostics: Vec<ScanDiagnostic>,
}

/// Everything a scan could not use, NAMED — one variant per thing that actually goes wrong, each
/// carrying the path it is about and enough to act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanDiagnostic {
    /// The runs database exists and could not be read (or fails its integrity check). Deliberately distinct from "no
    /// database", which is silent — see this module's doc.
    RootUnreadable {
        /// The directory that would not open.
        root: PathBuf,
        /// The operating system's own words.
        error: String,
    },

    /// A run's manifest is there and cannot be turned into a row: unreadable, not JSON, or JSON
    /// missing a common field; or a run saved in a FOLDER before the runs database (this module's doc). One variant on
    /// purpose: to the user they are one event, and `error` carries which one it was in the reader's own words.
    RunUnreadable {
        /// The run's id (a folder's name).
        run_id: String,
        /// The manifest that could not be used.
        path: PathBuf,
        /// [`RunReadError`]'s own words.
        error: String,
    },

    /// A run holding no manifest yet.
    ///
    /// A run's manifest lands with its parts when it finishes (the crate doc), so this is a run being written RIGHT
    /// NOW (a job that is running, a search mid-ledger) or one whose writer stopped before finishing — not a corrupt
    /// one. A [`DiagnosticSeverity::Warning`] for that reason.
    RunUnfinished {
        /// The run's id.
        run_id: String,
        /// The run's address.
        dir: PathBuf,
        /// Whether it holds any part (a job's record, a search's ledger) — "something was kept" versus "nothing".
        report: bool,
    },

    /// A manifest whose `run_id` is not the run it is kept for. The run still lists, addressed by
    /// its row — see [`ScannedRun::run_id`].
    RunIdMismatch {
        /// The row's id, which is what the listing uses.
        run_id: String,
        /// What the manifest calls itself.
        declared: String,
        /// The manifest that disagrees.
        path: PathBuf,
    },
}

impl ScanDiagnostic {
    /// Did this cost the user a row they should have had? The two [`DiagnosticSeverity::Warning`]s both leave
    /// something listed or recoverable: an unfinished run may still finish, and a mismatched id still lists under its
    /// row.
    pub fn severity(&self) -> DiagnosticSeverity {
        match self {
            ScanDiagnostic::RunUnfinished { .. } | ScanDiagnostic::RunIdMismatch { .. } => {
                DiagnosticSeverity::Warning
            }
            ScanDiagnostic::RootUnreadable { .. } | ScanDiagnostic::RunUnreadable { .. } => {
                DiagnosticSeverity::Error
            }
        }
    }
}

impl std::fmt::Display for ScanDiagnostic {
    /// ONE line each, and every line names the fix.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanDiagnostic::RootUnreadable { root, error } => write!(
                f,
                "{}: the runs database exists but cannot be read ({error}) — nothing in it was \
                 listed; fix its permissions, or restore it from a copy",
                root.display()
            ),
            ScanDiagnostic::RunUnreadable { run_id, path, error } => write!(
                f,
                "{run_id}: {} cannot be used — {error}. The run cannot be listed; remove it \
                 (its home's `runs/<id>`, or the folder it is) if it is junk.",
                path.display()
            ),
            ScanDiagnostic::RunUnfinished { run_id, dir, report } => {
                let kept = if *report { "some of it is kept" } else { "nothing of it is kept" };
                write!(
                    f,
                    "{run_id}: {} holds no {MANIFEST_FILE} — the run is still being written, or it \
                     stopped before finishing ({kept}).",
                    dir.display()
                )
            }
            ScanDiagnostic::RunIdMismatch { run_id, declared, path } => write!(
                f,
                "{run_id}: {} calls the run '{declared}' — listed under its own id, which is where \
                 it is actually found.",
                path.display()
            ),
        }
    }
}

/// Scan the runs database `runs_root` — every run of every kind, read through the COMMON manifest.
///
/// `runs_root` comes from `vike_paths::state_path::user_runs_db` (or the home an already resolved directory names),
/// resolved by the BINARY.
///
/// Never fails. An absent database is an empty scan with no diagnostic; everything else that goes
/// wrong is a named row.
pub fn scan_runs(runs_root: &Path) -> RunScan {
    scan_runs_reading(runs_root, |dir, bytes| crate::read::parse(dir, MANIFEST_FILE, bytes))
}

/// [`scan_runs`] for a reader of the COMMON fields only: the same runs, diagnostics and order, each manifest's
/// `detail` visited without being built and kept as its `strategy_file` and `input_key` alone (`crate::retention`'s
/// `parse_counted_manifest`): a listing renders none of `detail`.
pub fn scan_runs_common(runs_root: &Path) -> RunScan {
    scan_runs_reading(runs_root, crate::retention::parse_counted_manifest)
}

/// [`scan_runs`] with each manifest's bytes read by `parse` (handed the run's address for its errors): every rule
/// above, and only how much of a manifest is kept differs (the retention's read, `crate::retention`'s
/// `parse_counted_manifest`).
pub(crate) fn scan_runs_reading(
    runs_root: &Path,
    parse: impl Fn(&Path, &[u8]) -> Result<RunManifest, RunReadError>,
) -> RunScan {
    let mut scan = RunScan {
        root: runs_root.to_path_buf(),
        runs: Vec::new(),
        diagnostics: folder_runs(runs_root),
    };
    let listed = match store::runs(runs_root) {
        Ok(listed) => listed.unwrap_or_default(),
        Err(error) => {
            scan.diagnostics
                .push(ScanDiagnostic::RootUnreadable { root: runs_root.to_path_buf(), error });
            return scan;
        }
    };
    for row in listed {
        let (run, diagnostic) = scanned(runs_root, row, &parse);
        scan.runs.extend(run.map(Arc::new));
        scan.diagnostics.extend(diagnostic);
    }
    scan
}

/// One run of a database as a scan reads it, its manifest read by `parse`: its row and its diagnostic (a row whose
/// manifest names another run carries one too).
pub(crate) fn scanned(
    runs_root: &Path,
    row: Listed,
    parse: &impl Fn(&Path, &[u8]) -> Result<RunManifest, RunReadError>,
) -> (Option<ScannedRun>, Option<ScanDiagnostic>) {
    let Listed { id: run_id, manifest, has_report, has_parts } = row;
    let dir = runs_root.join(&run_id);
    let Some(bytes) = manifest else {
        return (None, Some(ScanDiagnostic::RunUnfinished { run_id, dir, report: has_parts }));
    };
    match parse(&dir, &bytes) {
        Ok(manifest) => {
            let mismatch = (manifest.run_id != run_id).then(|| ScanDiagnostic::RunIdMismatch {
                run_id: run_id.clone(),
                declared: manifest.run_id.clone(),
                path: dir.join(MANIFEST_FILE),
            });
            let figures = crate::RunFigures::default();
            (Some(ScannedRun { run_id, dir, manifest, has_report, figures }), mismatch)
        }
        Err(RunReadError::Missing { path }) => {
            let error = "its manifest is missing".to_string();
            (None, Some(ScanDiagnostic::RunUnreadable { run_id, path, error }))
        }
        Err(RunReadError::Read { path, why } | RunReadError::Parse { path, why }) => {
            (None, Some(ScanDiagnostic::RunUnreadable { run_id, path, error: why }))
        }
    }
}

/// Every run saved in a FOLDER before the runs database `runs_root`: a sub-folder of the runs folder the database is
/// in (`users/<id>/runs/<id>/` beside `users/<id>/runs/runs.db`, decision 0078's amendment of 2026-12-15) whose name is
/// a run id's ([`looks_like_a_run_id`]), named: not read, never migrated (this module's doc). The database and its
/// `-wal`/`-shm` are files, never named; a folder that cannot be listed is named once.
fn folder_runs(runs_root: &Path) -> Vec<ScanDiagnostic> {
    let Some(folder) = runs_root.parent().filter(|folder| folder.is_dir()) else {
        return Vec::new();
    };
    let error = "it was saved in a folder before the runs database (decision 0078's amendment of 2026-12-15) and \
                 is not read; remove the folder"
        .to_string();
    match run_folders(folder) {
        Ok(folders) => folders
            .into_iter()
            .filter(|(name, _)| looks_like_a_run_id(name))
            .map(|(run_id, path)| ScanDiagnostic::RunUnreadable {
                run_id,
                path,
                error: error.clone(),
            })
            .collect(),
        // Never the database's own diagnostic: a folder that cannot be listed must not stop a prune of the database.
        Err(unreadable) => unreadable
            .map(|diagnostic| ScanDiagnostic::RunUnreadable {
                run_id: folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path: folder.to_path_buf(),
                error: diagnostic.to_string(),
            })
            .into_iter()
            .collect(),
    }
}

/// Whether `name` is shaped like a run id (`crate::run_id_at`'s `<seconds>-<address|pid>-<seq>`, or a backtesthub
/// job's `job-<seconds>-<n>`): three parts joined by `-`, each of ASCII letters and digits, the last digits alone. What
/// else a runs folder may hold (`runs.db`, its `-wal`, a stray folder) is no old run.
pub(crate) fn looks_like_a_run_id(name: &str) -> bool {
    let parts: Vec<&str> = name.splitn(3, '-').collect();
    let [_, _, seq] = parts[..] else { return false };
    crate::is_one_run_id(name)
        && parts.iter().all(|part| !part.is_empty())
        && seq.bytes().all(|b| b.is_ascii_digit())
}

/// The run folders of `runs_root`, by name. `Err` is a root that cannot be listed: its
/// [`ScanDiagnostic::RootUnreadable`], or none when there is no root (this module's doc).
pub(crate) fn run_folders(
    runs_root: &Path,
) -> Result<Vec<(String, PathBuf)>, Option<ScanDiagnostic>> {
    let entries = match std::fs::read_dir(runs_root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(None),
        Err(e) => {
            return Err(Some(ScanDiagnostic::RootUnreadable {
                root: runs_root.to_path_buf(),
                error: e.to_string(),
            }));
        }
    };

    // A per-ENTRY error is skipped: the entry failed to materialise, so there is no name to attach a
    // diagnostic to — unlike the root failure above, which names the directory.
    let mut folders: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string();
            let name = name.unwrap_or_else(|name| name.to_string_lossy().into_owned());
            if name.starts_with('.') {
                return None;
            }
            let path = entry.path();
            // The listing's own type, no `stat`; a LINK is followed, as `Path::is_dir` follows one.
            let folder = entry
                .file_type()
                .is_ok_and(|kind| kind.is_dir() || (kind.is_symlink() && path.is_dir()));
            folder.then_some((name, path))
        })
        .collect();
    folders.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    Ok(folders)
}
