//! The READING half: the read error, the documents a reader asks a run for, made from its sections in the runs
//! database ([`read_document`]), the files a run keeps ([`read_run_file`]), and one typed reader per document.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::store::{self, Part, RunsDatabaseCheck};
use super::{
    ANSWER_SECTION, CONFIG_FILE, CONFIG_SECTION, DAY_STAMPS_SECTION, EQUITY_CURVE_SECTION,
    EQUITY_LOG_SECTION, FORECASTS_FILE, FORECASTS_SECTION, JOB_FILE, JOB_SECTION, MANIFEST_FILE,
    MAX_TRADES, META_FILE, MODEL_ARTIFACT, MODEL_ONNX_ARTIFACT, REPORT_FILE, REPORT_SECTION,
    RUN_DOCUMENTS, RunEquityCurve, RunForecasts, RunManifest, RunSeries, RunTrades, SERIES_FILE,
    SERIES_SECTION, SOURCE_FILE, TRADES_FILE, TRADES_SECTION, read_section, run_document_bit,
};

#[cfg(doc)]
use super::{RunPersistError, write_run};

/// Why a run's manifest (or another of its documents) could not be READ back. The counterpart of [`RunPersistError`],
/// and it lives here rather than in whatever crate happens to list runs first: the schema is
/// [`RunManifest`]'s, so the code that turns bytes into one belongs beside the code that turns one
/// into bytes. A reader written up the dependency graph would be a second definition of a common
/// manifest, which this module's doc names as the one outcome that shape cannot survive.
///
/// ⚠ [`RunReadError::Missing`] is deliberately NOT folded into [`RunReadError::Read`], even though
/// both are "no manifest came back". A run's manifest lands when it finishes (the crate doc), so its
/// absence means the run is being written RIGHT NOW or its writer stopped before finishing —
/// while an unreadable one means a database that exists and cannot be read. A listing renders those
/// as different rows because they have different fixes: wait, versus go and look at the database.
#[derive(Debug)]
pub enum RunReadError {
    /// The run holds no such document (or there is no such run).
    ///
    /// For [`MANIFEST_FILE`] that is an unfinished run rather than a broken one. For
    /// [`SERIES_FILE`], [`TRADES_FILE`] and [`CONFIG_FILE`] it is ORDINARY: every run written
    /// before those documents existed has none, and a producer that keeps no curve never will.
    Missing {
        /// Where the document was looked for.
        path: PathBuf,
    },
    /// The document is there and could not be read — the runs database will not open or fails its integrity check,
    /// permissions, or not UTF-8.
    Read {
        /// What could not be read.
        path: PathBuf,
        /// The operating system's own words.
        why: String,
    },
    /// The text is not a [`RunManifest`]: not JSON at all, or JSON missing a COMMON field. Both are
    /// one variant because a listing acts on them identically — the document cannot produce a row,
    /// and `why` carries which of the two it was in the parser's own words.
    Parse {
        /// The file that could not be parsed.
        path: PathBuf,
        /// serde_json's own words.
        why: String,
    },
}

impl fmt::Display for RunReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // ⚠ The FILE comes off the path rather than being the manifest by assumption: this
            // error serves four documents since the run record grew past two, and a message
            // that said `no manifest.json` when a caller asked for `series.json` would send a
            // reader looking for the wrong absence. The half-written-run clause is
            // manifest-ONLY for the same reason: it is true of the completion marker and of
            // nothing else.
            Self::Missing { path } => {
                let file = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| MANIFEST_FILE.to_string());
                if file == MANIFEST_FILE {
                    write!(
                        f,
                        "no {MANIFEST_FILE} at {} — the run is still being written, or it \
                         stopped between its report and its manifest",
                        path.display()
                    )
                } else {
                    write!(f, "no {file} at {}", path.display())
                }
            }
            Self::Read { path, why } => write!(f, "cannot read {}: {why}", path.display()),
            Self::Parse { path, why } => write!(f, "cannot parse {}: {why}", path.display()),
        }
    }
}

impl std::error::Error for RunReadError {}

/// Read one run's [`MANIFEST_FILE`] — the READING half of this module, and the call any listing of a runs database is
/// written on top of (`crates/vike-runs/src/scan.rs`'s `scan_runs`).
///
/// Takes the run's ADDRESS (`<runs root>/<run id>`, `crate::store`'s module doc) rather than a manifest path,
/// symmetrically with [`write_run`], so where the manifest is kept stays this module's business.
///
/// Every failure is a value naming the path — nothing here panics, and nothing is silently skipped.
/// A run that vanishes from a listing is worse than one that shows as broken: the first is
/// unanswerable, the second names its own fix.
pub fn read_manifest(dir: &Path) -> Result<RunManifest, RunReadError> {
    let bytes = manifest_bytes(dir)?;
    parse(dir, MANIFEST_FILE, &bytes)
}

/// `bytes`, the document `file` of the run in `dir`, read as a `T`.
pub(crate) fn parse<T: serde::de::DeserializeOwned>(
    dir: &Path,
    file: &str,
    bytes: &[u8],
) -> Result<T, RunReadError> {
    serde_json::from_slice(bytes)
        .map_err(|e| RunReadError::Parse { path: dir.join(file), why: e.to_string() })
}

/// The JSON file `name` the run in `dir` keeps ([`read_run_file`]) read as a `T`.
pub(crate) fn read_doc<T: serde::de::DeserializeOwned>(
    dir: &Path,
    name: &str,
) -> Result<T, RunReadError> {
    let bytes = read_run_file(dir, name)?;
    parse(dir, name, &bytes)
}

/// The manifest of the run in `dir` as written: [`RunReadError::Missing`] at `<dir>/manifest.json` when the run is
/// unfinished (or there is no such run: its path then names the run itself).
pub(crate) fn manifest_bytes(dir: &Path) -> Result<Vec<u8>, RunReadError> {
    if store::is_folder(dir) {
        return read_loose(dir, MANIFEST_FILE);
    }
    let path = dir.join(MANIFEST_FILE);
    let Some((root, id)) = store::address(dir) else {
        return Err(RunReadError::Missing { path });
    };
    match store::run_row(root, id).map_err(|why| RunReadError::Read { path: path.clone(), why })? {
        store::RunRow::Finished(manifest) => Ok(manifest),
        store::RunRow::Unfinished => Err(RunReadError::Missing { path }),
        store::RunRow::Absent => Err(RunReadError::Missing { path: dir.to_path_buf() }),
    }
}

/// **The FILE `name` the run in `dir` keeps** (not a section: what the script wrote, the tag sidecar, a forward run's
/// end, a study's artifact, a search's ledger, the job's record), its bytes; in a FOLDER of loose documents, its file.
/// [`RunReadError::Missing`] when the run keeps none (or there is no such run).
pub fn read_run_file(dir: &Path, name: &str) -> Result<Vec<u8>, RunReadError> {
    if store::is_folder(dir) {
        return read_loose(dir, name);
    }
    let path = dir.join(name);
    let Some((root, id)) = store::address(dir) else {
        return Err(RunReadError::Missing { path });
    };
    match store::read_part(root, id, Part::File, name) {
        Ok(Some(bytes)) => Ok(bytes),
        Ok(None) => Err(RunReadError::Missing { path }),
        Err(why) => Err(RunReadError::Read { path, why }),
    }
}

/// The names of the FILES the run in `dir` keeps ([`read_run_file`]), in the order written: `None` when there is no
/// such run. A folder of loose documents answers its regular files.
pub fn run_files(dir: &Path) -> Result<Option<Vec<String>>, RunReadError> {
    if store::is_folder(dir) {
        let entries = std::fs::read_dir(dir)
            .map_err(|e| RunReadError::Read { path: dir.to_path_buf(), why: e.to_string() })?;
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        names.sort();
        return Ok(Some(names));
    }
    let Some((root, id)) = store::address(dir) else { return Ok(None) };
    store::part_names(root, id, Part::File)
        .map_err(|why| RunReadError::Read { path: dir.to_path_buf(), why })
}

/// Whether a run is minted at `dir`, finished or not (a search being written, a job running).
pub fn run_exists(dir: &Path) -> bool {
    if store::is_folder(dir) {
        return true;
    }
    store::address(dir).is_some_and(|(root, id)| {
        matches!(
            store::run_row(root, id),
            Ok(store::RunRow::Finished(_) | store::RunRow::Unfinished)
        )
    })
}

/// **The bytes the runs database `runs_root` holds** (`crate::store`'s module doc): its USED pages, a removed run's freed
/// pages not counted; 0 when there is none. What a home's byte budget counts of the file (its `-wal` beside it is a
/// file of its own).
pub fn used_bytes(runs_root: &Path) -> Result<u64, RunReadError> {
    store::used_bytes(runs_root)
        .map_err(|why| RunReadError::Read { path: runs_root.to_path_buf(), why })
}

/// **The runs database `runs_root` opened now, when it is there, its first open checked as `check` says**
/// (`crate::store`'s module doc, "The conditions it is opened under"). What a BINARY's entry calls before anything
/// reads or writes a run, to say what its process is: a one-run process hands [`RunsDatabaseCheck::NoScan`], and every
/// read and write after it uses this open. With no call, a database's first read or write opens it scanned. A
/// database that is not there is not made (the first write makes it, scanned, which costs nothing on an empty file).
pub fn open_runs_database(runs_root: &Path, check: RunsDatabaseCheck) -> Result<(), RunReadError> {
    store::opened(runs_root, false, check)
        .map(drop)
        .map_err(|why| RunReadError::Read { path: runs_root.to_path_buf(), why })
}

/// The bytes of one loose file of a FOLDER of documents, with the three-way failure distinction.
fn read_loose(dir: &Path, file: &str) -> Result<Vec<u8>, RunReadError> {
    let path = dir.join(file);
    match std::fs::read(&path) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(RunReadError::Missing { path }),
        Err(e) => Err(RunReadError::Read { path, why: e.to_string() }),
    }
}

/// The sections of one run, for a read that asks several ([`read_document`], [`held_documents`]).
struct Sections<'a> {
    root: &'a Path,
    id: &'a str,
    names: Vec<String>,
}

impl<'a> Sections<'a> {
    /// The sections of the run in `dir`; `None` when there is no such run.
    fn of(dir: &'a Path) -> Result<Option<Self>, RunReadError> {
        let Some((root, id)) = store::address(dir) else { return Ok(None) };
        let names = store::part_names(root, id, Part::Section)
            .map_err(|why| RunReadError::Read { path: dir.to_path_buf(), why })?;
        Ok(names.map(|names| Sections { root, id, names }))
    }

    fn has(&self, name: &str) -> bool {
        self.names.iter().any(|held| held == name)
    }

    fn read(&self, name: &str) -> Result<Option<Vec<u8>>, RunReadError> {
        store::read_part(self.root, self.id, Part::Section, name)
            .map_err(|why| RunReadError::Read { path: self.root.join(self.id).join(name), why })
    }
}

/// **The document `file` (one of [`RUN_DOCUMENTS`]) of the run in `dir`, as its bytes**, MADE from the run's sections
/// (`crate::results`' module doc), byte for byte what a run directory held as a file before:
/// - [`REPORT_FILE`]: [`REPORT_SECTION`] as written, or [`ANSWER_SECTION`] parsed and written again pretty, its keys
///   sorted, and a newline, as the backtesthub wrote it before;
/// - [`TRADES_FILE`]: [`TRADES_SECTION`]'s first [`MAX_TRADES`] trades (the section may keep more), pretty;
/// - [`SERIES_FILE`], [`FORECASTS_FILE`], [`CONFIG_FILE`]: their sections as written;
/// - [`MANIFEST_FILE`]: the manifest as written; [`META_FILE`]: the run's tag sidecar file;
/// - [`SOURCE_FILE`]: the strategy text the run ran, kept once per distinct text (`crate::store`'s module doc).
///
/// [`RunReadError::Missing`] (the path the document is named at) when the run holds none, an ORDINARY answer for every
/// document but the manifest. A `dir` that is a FOLDER of loose documents (a reader's copy of a server's run,
/// `vike-trader backtest`'s) answers its files.
pub fn read_document(dir: &Path, file: &str) -> Result<Vec<u8>, RunReadError> {
    if store::is_folder(dir) {
        return read_loose(dir, file);
    }
    match file {
        MANIFEST_FILE => return manifest_bytes(dir),
        META_FILE => return read_run_file(dir, META_FILE),
        SOURCE_FILE => return source_document(dir),
        _ => {}
    }
    let path = dir.join(file);
    let Some(sections) = Sections::of(dir)? else {
        return Err(RunReadError::Missing { path });
    };
    let unread = |why: String| RunReadError::Parse { path: dir.join(file), why };
    let section = match file {
        REPORT_FILE if sections.has(REPORT_SECTION) => REPORT_SECTION,
        REPORT_FILE => {
            let Some(answer) = sections.read(ANSWER_SECTION)? else {
                return Err(RunReadError::Missing { path });
            };
            let answer: serde_json::Value =
                serde_json::from_slice(&answer).map_err(|e| unread(e.to_string()))?;
            return pretty_bytes(&answer).map_err(unread);
        }
        TRADES_FILE => {
            let Some(trades) = sections.read(TRADES_SECTION)? else {
                return Err(RunReadError::Missing { path });
            };
            let mut trades: RunTrades =
                serde_json::from_slice(&trades).map_err(|e| unread(e.to_string()))?;
            trades.trades.truncate(MAX_TRADES);
            return pretty_bytes(&trades).map_err(unread);
        }
        other => match document_section(other) {
            Some(section) => section,
            None => return Err(RunReadError::Missing { path }),
        },
    };
    sections.read(section)?.ok_or(RunReadError::Missing { path })
}

/// The [`SOURCE_FILE`] of the run in `dir`: [`RunReadError::Missing`] when it keeps none (or there is no such run).
fn source_document(dir: &Path) -> Result<Vec<u8>, RunReadError> {
    let path = dir.join(SOURCE_FILE);
    let Some((root, id)) = store::address(dir) else {
        return Err(RunReadError::Missing { path });
    };
    match store::read_source(root, id) {
        Ok(Some(text)) => Ok(text),
        Ok(None) => Err(RunReadError::Missing { path }),
        Err(why) => Err(RunReadError::Read { path, why }),
    }
}

/// **The section the document `file` is made from** when it is kept as it was written ([`SERIES_FILE`],
/// [`FORECASTS_FILE`], [`CONFIG_FILE`], a producer's own [`REPORT_FILE`]), or the section of a [`RunTrades`]
/// ([`TRADES_FILE`]); `None` for the manifest, the tag sidecar and any name that is no run document.
pub fn document_section(file: &str) -> Option<&'static str> {
    match file {
        REPORT_FILE => Some(REPORT_SECTION),
        TRADES_FILE => Some(TRADES_SECTION),
        SERIES_FILE => Some(SERIES_SECTION),
        FORECASTS_FILE => Some(FORECASTS_SECTION),
        CONFIG_FILE => Some(CONFIG_SECTION),
        _ => None,
    }
}

/// `value` as pretty JSON and a newline, the bytes every JSON document of a run is kept as.
fn pretty_bytes<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, String> {
    let mut text = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    text.push(b'\n');
    Ok(text)
}

/// The JSON document `file` of the run in `dir` ([`read_document`]) read as a `T`.
fn read_json_document<T: serde::de::DeserializeOwned>(
    dir: &Path,
    file: &str,
) -> Result<T, RunReadError> {
    let bytes = read_document(dir, file)?;
    parse(dir, file, &bytes)
}

/// **The [`RUN_DOCUMENTS`] the run in `dir` holds**, one bit each ([`run_document_bit`]): its manifest once it
/// finished, its tag sidecar file, its strategy text when it keeps one, every other document by the section it is
/// made from. A folder of loose documents answers its files; a run that does not read holds none.
pub fn held_documents(dir: &Path) -> u32 {
    let held: Vec<&str> = if store::is_folder(dir) {
        RUN_DOCUMENTS
            .iter()
            .copied()
            .filter(|file| std::fs::symlink_metadata(dir.join(file)).is_ok_and(|m| m.is_file()))
            .collect()
    } else {
        let Ok(Some(sections)) = Sections::of(dir) else { return 0 };
        let files = run_files(dir).ok().flatten().unwrap_or_default();
        let finished = manifest_bytes(dir).is_ok();
        let source = store::address(dir)
            .is_some_and(|(root, id)| store::holds_source(root, id).unwrap_or(false));
        RUN_DOCUMENTS
            .iter()
            .copied()
            .filter(|file| match *file {
                MANIFEST_FILE => finished,
                META_FILE => files.iter().any(|held| held == META_FILE),
                SOURCE_FILE => source,
                REPORT_FILE => sections.has(REPORT_SECTION) || sections.has(ANSWER_SECTION),
                other => document_section(other).is_some_and(|section| sections.has(section)),
            })
            .collect()
    };
    held.into_iter().fold(0, |bits, file| bits | run_document_bit(file))
}

/// Read one run directory's [`SERIES_FILE`].
///
/// ⚠ [`RunReadError::Missing`] is an ORDINARY answer here, unlike for the manifest: every run
/// written before this document existed has none, and a producer that keeps no curve never will.
/// A caller renders "no series" rather than "broken run".
pub fn read_series(dir: &Path) -> Result<RunSeries, RunReadError> {
    read_json_document(dir, SERIES_FILE)
}

/// Read one run directory's [`TRADES_FILE`]. Same `Missing`-is-ordinary rule as [`read_series`].
pub fn read_trades(dir: &Path) -> Result<RunTrades, RunReadError> {
    read_json_document(dir, TRADES_FILE)
}

/// Read one run directory's [`EQUITY_CURVE_SECTION`] ([`RunEquityCurve::from_bytes`]). `Missing` is ORDINARY: only a
/// run the backtesthub answered as a summary, and whose curve no event log rebuilds, keeps one.
pub fn read_equity_curve(dir: &Path) -> Result<RunEquityCurve, RunReadError> {
    let bytes = read_section(dir, EQUITY_CURVE_SECTION)?;
    RunEquityCurve::from_bytes(&bytes)
        .map_err(|why| RunReadError::Parse { path: dir.join(EQUITY_CURVE_SECTION), why })
}

/// Read one run directory's [`EQUITY_LOG_SECTION`], its bytes unread (`vike_simulator::decode_ledger_events` reads
/// them). `Missing` is ORDINARY: only a summarized single bar run keeps one.
pub fn read_equity_log(dir: &Path) -> Result<Vec<u8>, RunReadError> {
    read_section(dir, EQUITY_LOG_SECTION)
}

/// Read one run directory's [`DAY_STAMPS_SECTION`], its bytes unread (the backtesthub's saver wrote them, and its curve
/// rebuild reads them). `Missing` is ORDINARY: only a run saved with an event log keeps one.
pub fn read_day_stamps(dir: &Path) -> Result<Vec<u8>, RunReadError> {
    read_section(dir, DAY_STAMPS_SECTION)
}

/// The JOB's record of the run in `dir`, its bytes unread (the backtesthub wrote them, [`JOB_FILE`]): the
/// [`JOB_SECTION`] once the run finished, else the file a running job keeps. `Missing` is ORDINARY: a run no job
/// opened keeps none.
pub fn read_job(dir: &Path) -> Result<Vec<u8>, RunReadError> {
    match read_section(dir, JOB_SECTION) {
        Err(RunReadError::Missing { .. }) => read_run_file(dir, JOB_FILE),
        read => read,
    }
}

/// Read one run directory's [`FORECASTS_FILE`]. `Missing` is ORDINARY, and more so than for the trades: a run
/// whose strategy published no forecast writes none.
pub fn read_forecasts(dir: &Path) -> Result<RunForecasts, RunReadError> {
    read_json_document(dir, FORECASTS_FILE)
}

/// Read one run directory's [`CONFIG_FILE`] — the resolved config as TEXT, unparsed. Parsing it is
/// `crates/vike-backtest/src/run/profile.rs`'s `ProfileBacktest::from_toml_str`'s job and this
/// module does not depend on that tree. Same `Missing`-is-ordinary rule.
pub fn read_config_toml(dir: &Path) -> Result<String, RunReadError> {
    let bytes = read_document(dir, CONFIG_FILE)?;
    String::from_utf8(bytes)
        .map_err(|e| RunReadError::Read { path: dir.join(CONFIG_FILE), why: e.to_string() })
}

/// The text of run `run_id`'s [`MODEL_ARTIFACT`] in the runs database `runs_root`: the model a study fitted, which a
/// host hands a strategy file for its `type = "model"` key (`vike_strategy::file`'s format note; the file reads no
/// file). A run whose model is a network, [`MODEL_ONNX_ARTIFACT`], answers the base64 (STANDARD engine) of its bytes
/// instead, because the key crosses as text; a run holding both is refused, never resolved by a preference.
///
/// `run_id` comes from a profile or a mount row, so it is held to [`super::run_id_at`]'s alphabet (ASCII letters,
/// digits and `-`). Only a FINISHED run answers ([`finished_run_dir`]): a run with no manifest is still being written
/// or stopped before it finished, and its model may be missing.
pub fn read_model_text(runs_root: &Path, run_id: &str) -> Result<String, RunReadError> {
    let dir = finished_run_dir(runs_root, run_id)?;
    let file = |name: &str| match read_run_file(&dir, name) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(RunReadError::Missing { .. }) => Ok(None),
        Err(other) => Err(other),
    };
    match (file(MODEL_ONNX_ARTIFACT)?, file(MODEL_ARTIFACT)?) {
        (Some(_), Some(_)) => Err(RunReadError::Read {
            path: dir,
            why: format!(
                "the run holds both {MODEL_ARTIFACT} and {MODEL_ONNX_ARTIFACT}: one run, one model"
            ),
        }),
        (Some(onnx), None) => Ok(STANDARD.encode(onnx)),
        (None, Some(text)) => String::from_utf8(text)
            .map_err(|e| RunReadError::Read { path: dir.join(MODEL_ARTIFACT), why: e.to_string() }),
        (None, None) => Err(RunReadError::Missing { path: dir.join(MODEL_ARTIFACT) }),
    }
}

/// Whether `run_id` is ONE id of [`super::run_id_at`]'s alphabet (ASCII letters, digits and `-`), so it names one run
/// and no path: [`finished_run_dir`]'s rule, the removers' (`super::retention`), and a reader's of an id another machine
/// sent (`vike-trader backtest`'s copy of the server's runs into a folder of its own).
pub fn is_one_run_id(run_id: &str) -> bool {
    !run_id.is_empty() && run_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The ADDRESS of the FINISHED run `run_id` in the runs database `runs_root` (`<runs_root>/<run_id>`), for a reader
/// handed a run id rather than an address ([`read_model_text`], a study's read of a run's forecasts): the id is held
/// to [`super::run_id_at`]'s alphabet (ASCII letters, digits and `-`), and its manifest must be there, because a run
/// with none is still being written or stopped before it finished, and what it holds may be cut short.
/// [`RunReadError::Missing`] names the run for no such run, and its `manifest.json` for an unfinished one.
pub fn finished_run_dir(runs_root: &Path, run_id: &str) -> Result<PathBuf, RunReadError> {
    if !is_one_run_id(run_id) {
        return Err(RunReadError::Read {
            path: runs_root.to_path_buf(),
            why: format!("{run_id:?} is not a run id (ASCII letters, digits and `-` only)"),
        });
    }
    let dir = runs_root.join(run_id);
    manifest_bytes(&dir)?;
    Ok(dir)
}
