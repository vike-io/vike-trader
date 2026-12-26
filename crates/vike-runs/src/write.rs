//! The WRITING half: the persist error, the run id, the minter and the writers.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::{
    ANSWER_SECTION, CONFIG_SECTION, DAY_STAMPS_SECTION, EQUITY_CURVE_SECTION, EQUITY_LOG_SECTION,
    FORECASTS_FILE, FORECASTS_SECTION, ID_FINGERPRINT_LEN, JOB_FILE, KEPT_SECTION, MINT_ATTEMPTS,
    POINTS_SECTION, REPORT_FILE, REPORT_SECTION, RunDir, RunExtras, RunManifest, RunOpening,
    RunWriter, SCRIPT_OUTPUT_FILE, SERIES_FILE, SERIES_SECTION, TRADES_FILE, TRADES_SECTION,
};
use crate::store::{self, Part, Stored};

#[cfg(doc)]
use super::RESERVED_FILES;

/// Why a run could not be persisted. Every variant names the PATH it failed on, because "the run
/// was not saved" without a location is a message an operator cannot act on.
#[derive(Debug)]
pub enum RunPersistError {
    /// The runs database (or the folder it is in) could not be opened or made, or a run could not be minted in it.
    Dir {
        /// The runs database.
        path: PathBuf,
        /// The operating system's own words.
        why: String,
    },
    /// A file could not be written.
    Write {
        /// The file that could not be written.
        path: PathBuf,
        /// The operating system's own words.
        why: String,
    },
    /// A value could not be turned into JSON.
    Serialize {
        /// Which document it was — one of [`RESERVED_FILES`].
        file: &'static str,
        /// serde_json's own words.
        why: String,
    },
    /// [`MINT_ATTEMPTS`] ids in a row were already taken — not a genuine flood of runs.
    IdExhausted {
        /// The runs database that yielded no free id.
        root: PathBuf,
        /// How many ids were tried.
        attempts: u32,
    },
}

impl fmt::Display for RunPersistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dir { path, why } => write!(f, "cannot create {}: {why}", path.display()),
            Self::Write { path, why } => write!(f, "cannot write {}: {why}", path.display()),
            Self::Serialize { file, why } => write!(f, "cannot serialize {file}: {why}"),
            Self::IdExhausted { root, attempts } => {
                write!(f, "no free run id under {} after {attempts} tries", root.display())
            }
        }
    }
}

impl std::error::Error for RunPersistError {}

/// The id a run started at `started_at` takes at attempt `seq`.
///
/// `<unix-seconds>-<address|pid>-<seq>`. Public and pure so a test can plant the id the minter
/// WOULD produce rather than re-spelling the format, and so a reader can recognise one.
///
/// ⚠ **The address is SANITIZED, because this becomes a DIRECTORY NAME.** A fingerprint carrying
/// `/`, `\` or `..` would be a path traversal assembled out of a value some producer computed, and
/// slicing a `&str` by BYTES would panic on a non-char-boundary — so this filters to ASCII
/// alphanumerics, takes at most [`ID_FINGERPRINT_LEN`] CHARACTERS, and falls back to the pid form
/// when nothing usable survives.
pub fn run_id_at(started_at: i64, fingerprint: Option<&str>, seq: u32) -> String {
    let addr: Option<String> = fingerprint.map(|fp| {
        fp.chars().filter(char::is_ascii_alphanumeric).take(ID_FINGERPRINT_LEN).collect()
    });
    match addr {
        Some(a) if !a.is_empty() => format!("{started_at}-{a}-{seq}"),
        // No address, or nothing usable in it: the pre-address form, pid and all. Every producer
        // that cannot content-address its inputs keeps exactly the ids it minted before.
        _ => format!("{started_at}-{}-{seq}", std::process::id()),
    }
}

/// **Mint a fresh run in the runs database `runs_root`** (`users/<id>/runs/runs.db`, made with its folder when absent: a home
/// that has run nothing has none, which is a fresh install rather than an error), an id that cannot collide with
/// another run's — [`RunManifest::run_id`] carries the rule and why creation IS the check: the id's row is added, and a
/// taken id tries the next.
///
/// `started_at` is the run's own clock read in unix seconds, passed IN rather than read here so the
/// id and [`RunManifest::started_at`] name the same instant.
///
/// `fingerprint` is the run's INPUT ADDRESS ([`RunManifest::fingerprint`]) or `None` for a producer
/// that cannot compute one. It rides in the id as a SUFFIX, never as the whole name: the seconds
/// stay in front because `crates/vike-runs/src/scan.rs`'s `scan_runs` sorts by id and its module doc
/// calls that chronological for exactly that reason, and `crates/vike-studio/src/panes/research/mod.rs`
/// reverses the same list for "Newest first". A bare content hash would make both arbitrary with nothing
/// going red.
///
/// The run is UNFINISHED until its writer finishes it ([`RunWriter::finish_run`]); its [`RunDir::path`] is its address,
/// `<runs_root>/<run id>`, no folder.
pub fn create_run_dir(
    runs_root: &Path,
    started_at: i64,
    fingerprint: Option<&str>,
) -> Result<RunDir, RunPersistError> {
    mint(runs_root, started_at, fingerprint, None, None)
}

/// The run minted with `job` as its job's record and `opening` as what the list shows of it, in one transaction
/// ([`create_run_dir`], [`open_run`]).
fn mint(
    runs_root: &Path,
    started_at: i64,
    fingerprint: Option<&str>,
    job: Option<&Stored>,
    opening: Option<&RunOpening>,
) -> Result<RunDir, RunPersistError> {
    for seq in 0..MINT_ATTEMPTS {
        let run_id = run_id_at(started_at, fingerprint, seq);
        match store::mint(runs_root, &run_id, job, opening) {
            Ok(true) => return Ok(RunDir { path: runs_root.join(&run_id), run_id }),
            // The whole collision rule, in one arm: somebody else owns that id, so try the next.
            // Reached by a second run in the same second of the same process, by a second PROCESS
            // that shares this one's pid — which is the case a clock-derived discriminator would
            // have called impossible — and by a second run over the SAME INPUTS in one second,
            // which is two runs and must be two rows.
            Ok(false) => continue,
            Err(why) => return Err(RunPersistError::Dir { path: runs_root.to_path_buf(), why }),
        }
    }
    Err(RunPersistError::IdExhausted { root: runs_root.to_path_buf(), attempts: MINT_ATTEMPTS })
}

/// **Open a run for a JOB** (decision 0078's amendment of 2026-12-10): [`create_run_dir`] with no address, its row
/// minted with `job`, the job's record (opaque here), as its [`JOB_FILE`] in the same transaction, so the run names
/// its job from the moment it exists and one id names the job from its submit to its finished run. `opening` is what
/// the runs list shows of it while it works ([`RunOpening`], in the same transaction; `None`: nothing, its kind unknown
/// until it ends). The run's parts follow under the same id, the manifest with them, as every run's
/// ([`write_run_with`]).
pub fn open_run(
    runs_root: &Path,
    started_at: i64,
    job: &[u8],
    opening: Option<&RunOpening>,
) -> Result<RunDir, RunPersistError> {
    let job = Stored::of(Part::File, JOB_FILE, job).map_err(|e| RunPersistError::Write {
        path: runs_root.join(JOB_FILE),
        why: e.to_string(),
    })?;
    mint(runs_root, started_at, None, Some(&job), opening)
}

/// Write the results of a run and its manifest, in one transaction ([`RunWriter::finish_run`]).
///
/// Kept as the two-document door because that is what a producer with nothing else to write wants,
/// and because its two callers should not have to say "no extras" to mean it.
///
/// `report` is generic rather than a named type because the report is the KIND-SPECIFIC half: this
/// function's contract is the names and the ordering, never the schema of what a particular
/// producer computed.
pub fn write_run<R>(dir: &Path, manifest: &RunManifest, report: &R) -> Result<(), RunPersistError>
where
    R: Serialize + ?Sized,
{
    write_run_with(dir, manifest, report, &RunExtras::default())
}

/// [`write_run`] plus the optional documents in [`RunExtras`]: `report` kept as [`REPORT_FILE`]'s bytes (pretty JSON
/// and a newline) in [`REPORT_SECTION`], each extra in its own part ([`write_results`]).
pub fn write_run_with<R>(
    dir: &Path,
    manifest: &RunManifest,
    report: &R,
    extras: &RunExtras<'_>,
) -> Result<(), RunPersistError>
where
    R: Serialize + ?Sized,
{
    let report = pretty(REPORT_FILE, report)?;
    write_results(dir, manifest, (REPORT_SECTION, report.as_bytes()), extras)
}

/// **A backtest's run, kept as its ANSWER** (the backtesthub's saved run, decision 0078's amendment of 2026-12-15):
/// [`write_run_with`] with `answer`, the plain verb's answer document as its compact text (a single backtest's without
/// its forecasts, which [`RunExtras::forecasts`] holds), in [`ANSWER_SECTION`] in the report's place. [`REPORT_FILE`]
/// is made from it on read, and an identical request is answered from it, so the answer is kept once.
pub fn write_answered_run(
    dir: &Path,
    manifest: &RunManifest,
    answer: &str,
    extras: &RunExtras<'_>,
) -> Result<(), RunPersistError> {
    write_results(dir, manifest, (ANSWER_SECTION, answer.as_bytes()), extras)
}

/// The ONE writer of a run's results: `first` (the report's section and bytes), then every extra in its section, what
/// the script wrote as the run's [`SCRIPT_OUTPUT_FILE`] and a study's artifacts as its files, the strategy text
/// ([`RunWriter::strategy_text`]), then [`RunWriter::finish_run`]: every part and the manifest in one transaction, so a
/// listing tells a half-written run (no manifest) from a finished one with no lock file.
fn write_results(
    dir: &Path,
    manifest: &RunManifest,
    first: (&str, &[u8]),
    extras: &RunExtras<'_>,
) -> Result<(), RunPersistError> {
    let mut results = RunWriter::create_in(dir)?;
    results.section(first.0, first.1)?;
    if let Some(toml) = extras.config_toml {
        results.section(CONFIG_SECTION, toml.as_bytes())?;
    }
    if let Some(series) = extras.series {
        results.section(SERIES_SECTION, pretty(SERIES_FILE, series)?.as_bytes())?;
    }
    if let Some(trades) = extras.trades {
        let compact = serde_json::to_vec(trades)
            .map_err(|e| RunPersistError::Serialize { file: TRADES_FILE, why: e.to_string() })?;
        results.section(TRADES_SECTION, &compact)?;
    }
    if let Some(forecasts) = extras.forecasts {
        results.section(FORECASTS_SECTION, pretty(FORECASTS_FILE, forecasts)?.as_bytes())?;
    }
    if let Some(curve) = extras.equity_curve {
        results.section(EQUITY_CURVE_SECTION, &curve.to_bytes())?;
    }
    if let Some(log) = extras.equity_log {
        results.section(EQUITY_LOG_SECTION, log)?;
    }
    if let Some(days) = extras.day_stamps {
        results.section(DAY_STAMPS_SECTION, days)?;
    }
    if let Some(kept) = extras.kept {
        results.section(KEPT_SECTION, kept)?;
    }
    if let Some(points) = extras.points {
        results.section(POINTS_SECTION, points)?;
    }
    if let Some(output) = extras.script_output {
        results.file(SCRIPT_OUTPUT_FILE, output)?;
    }
    for (name, bytes) in extras.artifacts {
        results.file(name, bytes)?;
    }
    if let Some(listing) = extras.listing {
        results.listing(listing.clone());
    }
    if let Some(text) = extras.strategy_text {
        results.strategy_text(text)?;
    }
    results.finish_run(manifest)
}

/// **Write the FILE `name` the run at `dir` keeps** (the tag sidecar, a forward run's end, a search's header), whole,
/// compressed, one of the same name replaced, in its own transaction: a file written after the run finished is
/// optional by construction (the crate doc). A run that is not minted is refused: nothing here creates one.
pub fn write_run_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), RunPersistError> {
    put_run_file(dir, name, bytes, None)
}

/// [`write_run_file`], and `also` set on the run's row in the same transaction when given: the tag sidecar's writer
/// (`crate::add_tags`) and a forward run's end (`crate::end_forward_run`).
pub(crate) fn put_run_file(
    dir: &Path,
    name: &str,
    bytes: &[u8],
    also: Option<store::RowUpdate<'_>>,
) -> Result<(), RunPersistError> {
    let failed = |why: String| RunPersistError::Write { path: dir.join(name), why };
    let Some((root, id)) = store::address(dir) else {
        return Err(failed("it names no run".to_string()));
    };
    let stored = Stored::of(Part::File, name, bytes).map_err(|e| failed(e.to_string()))?;
    match store::put_file(root, id, &stored, also) {
        Ok(true) => Ok(()),
        Ok(false) => Err(failed("there is no such run".to_string())),
        Err(why) => Err(failed(why)),
    }
}

/// **`bytes` appended to the FILE `name` of the run at `dir`**, the file begun when absent, kept uncompressed so an
/// append costs its own bytes and a run cut short keeps what it appended (a search's ledger,
/// `vike_backtest::search::trial_ledger::TRIALS_FILE`). A run that is not minted is refused.
pub fn append_run_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), RunPersistError> {
    let failed = |why: String| RunPersistError::Write { path: dir.join(name), why };
    let Some((root, id)) = store::address(dir) else {
        return Err(failed("it names no run".to_string()));
    };
    match store::append_file(root, id, name, bytes) {
        Ok(true) => Ok(()),
        Ok(false) => Err(failed("there is no such run".to_string())),
        Err(why) => Err(failed(why)),
    }
}

/// `value` as pretty JSON and a trailing newline: the bytes every JSON document of a run is kept as, `file` naming it in a
/// [`RunPersistError::Serialize`].
pub(crate) fn pretty<T>(file: &'static str, value: &T) -> Result<String, RunPersistError>
where
    T: Serialize + ?Sized,
{
    let mut json = serde_json::to_string_pretty(value)
        .map_err(|e| RunPersistError::Serialize { file, why: e.to_string() })?;
    json.push('\n');
    Ok(json)
}
