//! **The RUNS DATABASE** (decision 0078's amendment of 2026-12-15, "one SQLite per home"): every run of a home in ONE
//! SQLite file, `users/<id>/runs/runs.db` (`vike_paths::state_path::RUNS_DB_FILE`), which is the RUNS ROOT every function of
//! this crate takes. A run is a ROW of the `run` table (its id, its manifest once it finished, and the columns a lookup
//! reads: its kind, its strategy file, its input key) and its PARTS: each SECTION the run computed and each FILE it keeps
//! (what the script wrote, the tag sidecar, a forward run's end, a study's artifacts, a search's ledger, the job's
//! record while it runs), each compressed on its own (deflate) so a read inflates only the part it reads. Nothing of a
//! run is a file of its own: a home's `runs/` folder holds `runs.db` and SQLite's `-wal` and `-shm` beside it, and
//! nothing else, so a write fence that grants `runs/` grants exactly the database (the tradehub's).
//!
//! # A run's ADDRESS is still a path
//!
//! Every reader keeps its signature: a run is addressed `<runs root>/<run id>` ([`crate::RunDir::path`],
//! [`crate::ScannedRun::dir`]), a path no folder holds: its parent names the database and its last part the run
//! ([`address`]). A path that IS a folder on disk is a FOLDER of loose documents instead (`vike-trader backtest`'s copy
//! of a server's run, `crates/vike-trader/src/cmd/backtest/read/source.rs`), read file by file ([`is_folder`]).
//!
//! # The conditions it is opened under
//!
//! - ONE connection per process per database, kept for the process's life ([`database`]), each statement under a busy
//!   wait ([`BUSY_WAIT`]): the backtesthub and the tradehub both write `users/local/runs/runs.db`, and WAL lets one read
//!   while the other writes. A first open (its steps' synced transaction, its integrity check) holds that database's
//!   place alone, never the process's map, so it never stalls a caller of another home's database.
//! - `journal_mode = WAL`, `synchronous = FULL` (a run is durable when its transaction commits, as a synced file was)
//!   and `auto_vacuum = INCREMENTAL`, its free pages handed back by `incremental_vacuum` after each removal
//!   ([`vacuum`]), so the file shrinks and the home budget counts used pages ([`used_bytes`]).
//! - An integrity check (`PRAGMA quick_check`, the WHOLE file) at a process's first open of a database
//!   ([`RunsDatabaseCheck::Scan`]): a long-lived hub pays it once per start. A ONE-RUN process (the engine
//!   `vike-trader backtest run --local` starts for each run) does NOT scan: its entry says so before anything reads or
//!   writes ([`RunsDatabaseCheck::NoScan`], `crate::open_runs_database`), or every run would pay for the whole file.
//!   Damage is refused the same way wherever it is met: a database that fails the check, or in which SQLite itself
//!   meets damage on a later read or write (`SQLITE_CORRUPT`, `SQLITE_NOTADB`: [`failed`]), is user data, REPORTED
//!   (`tracing::error!`, and every read and write of it by this process refused naming why from then on), never
//!   recreated.
//! - A read never creates the file: no database is no run.
//! - A writable open takes the [`STEPS`] the file has not taken, in one `IMMEDIATE` transaction (the backtesthub and
//!   the tradehub open one file: the first takes a step and the second finds it taken); a fresh file is made by
//!   [`SCHEMA`] and takes every step, so there is one path. A READ-ONLY open takes none, and every read of what a step
//!   added answers absent on a file that lacks it ([`holds_texts`], [`holds_listing`]).
//!
//! # `PRAGMA user_version` is the SET of steps taken
//!
//! Bit `b` is the step of bit `b`, never a count, so steps written on two branches land in either order and a file
//! either one stepped keeps what it has: bit 0 is the strategy texts' ([`TEXTS_STEP`]), bit 1 the listing's
//! ([`LISTING_STEP`]).
//!
//! # The strategy TEXTS (step bit 0, the owner's word of 2026-12-15 for the web Studio)
//!
//! Each run keeps the exact text of the strategy file it ran, ONCE per distinct text: the `source` table, keyed by the
//! text's sha256 (lowercase hex, the spelling of the manifest's `detail.strategy_sha256`) and deflated as a part is,
//! and `run.source_sha256` pointing at it. Written in the run's own finishing transaction ([`finish`]), removed with
//! the last run that points at it ([`delete`]), read as the run's document `crate::SOURCE_FILE` ([`read_source`]).
//!
//! # The LISTING (step bit 1, decision 0331)
//!
//! A run's row carries what the runs list shows without reading its manifest: its kind as a number, when it finished,
//! the series and window it read, the units it cost, its numbers and a curve of at most 60 points (`crate::listing`'s
//! module doc), set in the transaction that finishes it ([`finish`]), its tags, set with its tag sidecar
//! ([`put_file`]), and a forward run's window end, set with its end ([`RowUpdate::Ended`]). A job's run, still working,
//! carries its kind, its strategy file, its series and window from its submit ([`mint`]'s `crate::RunOpening`), which
//! its finish rewrites; every query that means a FINISHED run asks `manifest IS NOT NULL`. The step fills the kind
//! of every finished run from its manifest ([`kind_case`]) and the tags of every run with a sidecar; no number.
//! ⚠ SQLite stores a NaN `REAL` as `NULL`, so a NaN number reads absent.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior, params};

use crate::listing::{
    KINDS, PROTOCOL_ABSENT, PROTOCOLS, RunFilter, RunKind, RunList, RunListed, RunListing,
    RunOpening, RunSort, curve_bytes, curve_of,
};

/// How long a statement waits for another process's write (the tradehub's forward run beside the backtesthub's save)
/// before it fails.
pub(crate) const BUSY_WAIT: Duration = Duration::from_secs(30);

/// **How a process checks a runs database at its first open** (this module's doc). The first open decides: every
/// later read and write of the process is answered by that connection. Damage a read or a write meets later is
/// refused the same under both ([`failed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunsDatabaseCheck {
    /// The whole file is scanned (`PRAGMA quick_check`): every open that says nothing else, so a long-lived hub pays
    /// it once per start.
    Scan,
    /// No scan: a ONE-RUN process, which opens the database, saves one run and is gone, and would otherwise pay for
    /// the whole file at every run (`crate::open_runs_database`).
    NoScan,
}

/// The two tables. `run.manifest` is `NULL` while the run is unfinished (a job's run, opened at submit); a part's `file`
/// is 1 for a file the run keeps under a file name, 0 for a section; `deflated` is 0 only for a part appended to as it
/// grows (a search's ledger, [`append_file`]). The first schema: what came after it is [`STEPS`].
pub(crate) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS run (
    id TEXT PRIMARY KEY NOT NULL,
    manifest BLOB,
    kind TEXT,
    strategy_file TEXT,
    input_key TEXT
);
CREATE INDEX IF NOT EXISTS run_input_key ON run(input_key) WHERE input_key IS NOT NULL;
CREATE INDEX IF NOT EXISTS run_strategy_file ON run(strategy_file, id) WHERE strategy_file IS NOT NULL;
CREATE TABLE IF NOT EXISTS part (
    run_id TEXT NOT NULL REFERENCES run(id) ON DELETE CASCADE,
    file INTEGER NOT NULL,
    name TEXT NOT NULL,
    raw INTEGER NOT NULL,
    deflated INTEGER NOT NULL,
    bytes BLOB NOT NULL,
    UNIQUE (run_id, file, name)
);";

/// One step a database takes after [`SCHEMA`]: its bit in `PRAGMA user_version` and what it does (this module's doc).
type Step = (i64, fn(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>);

/// The steps, each taken ONCE; only ever appended, each with a bit of its own.
const STEPS: [Step; 2] = [(TEXTS_STEP, texts_step), (LISTING_STEP, listing_step)];

/// The strategy texts' bit in `PRAGMA user_version` (this module's doc).
const TEXTS_STEP: i64 = 1 << 0;

/// The strategy texts' table, column and index (this module's doc).
const TEXTS_SCHEMA: &str = "ALTER TABLE run ADD COLUMN source_sha256 TEXT;
CREATE TABLE source (sha256 TEXT PRIMARY KEY NOT NULL, raw INTEGER NOT NULL, bytes BLOB NOT NULL);
CREATE INDEX run_source ON run(source_sha256) WHERE source_sha256 IS NOT NULL;";

/// The listing's bit in `PRAGMA user_version` (this module's doc).
const LISTING_STEP: i64 = 1 << 1;

/// The listing's columns and indexes (this module's doc); `library_test` is 1 for a run the server saved as a test of
/// a library file (`crate::LIBRARY_TEST_KEY`).
const LISTING_COLUMNS: &str = "ALTER TABLE run ADD COLUMN run_kind INTEGER;
ALTER TABLE run ADD COLUMN finished_ms INTEGER;
ALTER TABLE run ADD COLUMN series TEXT;
ALTER TABLE run ADD COLUMN interval_ms INTEGER;
ALTER TABLE run ADD COLUMN from_ms INTEGER;
ALTER TABLE run ADD COLUMN to_ms INTEGER;
ALTER TABLE run ADD COLUMN units INTEGER;
ALTER TABLE run ADD COLUMN total_return REAL;
ALTER TABLE run ADD COLUMN max_drawdown REAL;
ALTER TABLE run ADD COLUMN n_trades INTEGER;
ALTER TABLE run ADD COLUMN win_rate REAL;
ALTER TABLE run ADD COLUMN sharpe REAL;
ALTER TABLE run ADD COLUMN profitable_step_share REAL;
ALTER TABLE run ADD COLUMN p_value REAL;
ALTER TABLE run ADD COLUMN curve BLOB;
ALTER TABLE run ADD COLUMN tags TEXT;
ALTER TABLE run ADD COLUMN library_test INTEGER NOT NULL DEFAULT 0;
CREATE INDEX run_kind_id ON run(run_kind, id) WHERE run_kind IS NOT NULL;
CREATE INDEX run_library_test ON run(strategy_file, id) WHERE library_test = 1;";

/// The listing's columns a list reads ([`list`]), each by its name.
const LISTED: [&str; 16] = [
    "run_kind",
    "finished_ms",
    "series",
    "interval_ms",
    "from_ms",
    "to_ms",
    "units",
    "total_return",
    "max_drawdown",
    "n_trades",
    "win_rate",
    "sharpe",
    "profitable_step_share",
    "p_value",
    "curve",
    "tags",
];

/// One open database, shared by every thread of the process.
pub(crate) type Handle = Arc<Mutex<Connection>>;

/// One database's place in [`OPEN`]: its handle once opened, or why it is refused (its integrity check failed, or a
/// read or a write met damage: [`refuse`]), so it is not opened again; empty until a caller opens it.
type Slot = Arc<Mutex<Option<Result<Handle, String>>>>;

/// Every database this process asked for, by its absolute path ([`database`]).
static OPEN: Mutex<BTreeMap<PathBuf, Slot>> = Mutex::new(BTreeMap::new());

/// The two kinds of part ([`SCHEMA`]'s `file` column).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// A section the run computed (`crate::REPORT_SECTION` and its siblings).
    Section,
    /// A file the run keeps under its file name (`crate::SCRIPT_OUTPUT_FILE`, `crate::META_FILE`, an artifact).
    File,
}

impl Part {
    fn column(self) -> i64 {
        match self {
            Part::Section => 0,
            Part::File => 1,
        }
    }
}

/// A part to write: its kind, its name, its length once inflated and its stored bytes.
pub(crate) struct Stored {
    pub(crate) part: Part,
    pub(crate) name: String,
    pub(crate) raw: u64,
    pub(crate) bytes: Vec<u8>,
}

impl Stored {
    /// `bytes` as the part `name`, deflated.
    pub(crate) fn of(part: Part, name: &str, bytes: &[u8]) -> io::Result<Stored> {
        Ok(Stored { part, name: name.to_string(), raw: bytes.len() as u64, bytes: deflate(bytes)? })
    }
}

/// A strategy text to keep (this module's doc): the sha256 of its bytes, its length and its bytes deflated.
pub(crate) struct Source {
    pub(crate) sha256: crate::Sha256,
    pub(crate) raw: u64,
    pub(crate) bytes: Vec<u8>,
}

impl Source {
    /// `text`, hashed and deflated.
    pub(crate) fn of(text: &str) -> io::Result<Source> {
        let bytes = text.as_bytes();
        Ok(Source {
            sha256: crate::Sha256::of(bytes),
            raw: bytes.len() as u64,
            bytes: deflate(bytes)?,
        })
    }
}

/// What the database holds of one run.
pub(crate) enum RunRow {
    /// No such run (or no database).
    Absent,
    /// The run is minted and holds no manifest yet.
    Unfinished,
    /// The run's manifest, as written.
    Finished(Vec<u8>),
}

/// One run as a scan reads it ([`runs`]).
pub(crate) struct Listed {
    pub(crate) id: String,
    pub(crate) manifest: Option<Vec<u8>>,
    /// It holds a report or an answer section.
    pub(crate) has_report: bool,
    /// It holds any part.
    pub(crate) has_parts: bool,
}

/// The columns a lookup and the list read, set from the manifest (and the producer's listing) when the run finishes.
pub(crate) struct Columns<'a> {
    pub(crate) kind: &'a str,
    pub(crate) strategy_file: Option<&'a str>,
    pub(crate) input_key: Option<&'a str>,
    pub(crate) run_kind: RunKind,
    pub(crate) finished_ms: Option<i64>,
    pub(crate) library_test: bool,
    pub(crate) listing: Option<&'a RunListing>,
}

/// `dir`, a run's address, as its database (the parent) and its run id (the last part); `None` for a path with no
/// parent or no name.
pub(crate) fn address(dir: &Path) -> Option<(&Path, &str)> {
    Some((dir.parent()?, dir.file_name()?.to_str()?))
}

/// Whether `dir` is a FOLDER of loose documents rather than a run's address in a database (this module's doc).
pub(crate) fn is_folder(dir: &Path) -> bool {
    dir.is_dir()
}

/// **The deflate level of every part and strategy text this crate compresses** ([`deflate`], `crate::RunWriter`'s
/// sections): ONE level for both encoders. Raw deflate stores no level, so [`inflate`] reads a part written at any
/// level, and an older binary reads what this one writes.
///
/// Level 3 by the rule "the fastest level whose output is at most 15% bigger than level 6's" (a home has a byte
/// budget, [`used_bytes`]; 6 was flate2's default, the level until 2026-12-27). MEASURED 2026-12-27 on a the CI box lane
/// (`--release`, one pinned core of a busy box, best of five) over every part of a saved 250k-bar single run
/// (3,198,443 bytes raw: its answer, series and trades), by `crates/vike-runs/src/tests/store.rs`'s
/// `measure_the_deflate_levels_on_a_saved_250k_bar_run`:
///
/// | level | zlib-rs bytes | over 6 | ms | miniz_oxide bytes | over 6 | ms |
/// |---|---|---|---|---|---|---|
/// | 1 | 738,191 | +64.7% | 5.8 | 621,497 | +40.8% | 10.8 |
/// | 2 | 533,306 | +19.0% | 10.5 | 534,713 | +21.2% | 15.6 |
/// | 3 | 487,587 | +8.8% | 14.7 | 483,980 | +9.7% | 25.4 |
/// | 4 | 468,498 | +4.5% | 18.2 | 462,519 | +4.8% | 30.3 |
/// | 5 | 453,587 | +1.2% | 20.6 | 454,195 | +2.9% | 40.8 |
/// | 6 | 448,155 | 0 | 32.8 | 441,299 | 0 | 76.3 |
///
/// ⚠ Two backends, one flate2: a build that also holds the datahub's query engine deflates with zlib-rs (parquet's
/// `flate2-zlib-rs` turns it on for every crate of that build, the released binaries among them), `-p vike-runs`
/// alone with miniz_oxide. A level is another algorithm at another cost in each; the rule picks 3 in both.
pub(crate) const DEFLATE_LEVEL: Compression = Compression::new(3);

/// An empty output with room for `raw` bytes deflated: a saved run's parts shrink about 6.5 times at
/// [`DEFLATE_LEVEL`] (its table), so the output is not grown step by step; a part that shrinks less grows it.
pub(crate) fn deflated_room(raw: usize) -> Vec<u8> {
    Vec::with_capacity(raw / 6)
}

/// `bytes` deflated.
pub(crate) fn deflate(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut encoder = DeflateEncoder::new(deflated_room(bytes.len()), DEFLATE_LEVEL);
    encoder.write_all(bytes)?;
    encoder.finish()
}

/// `bytes` inflated, checked against `raw`, the length its row says.
fn inflate(bytes: &[u8], raw: u64) -> Result<Vec<u8>, String> {
    // A damaged row cannot ask for more memory up front than this before the inflate proves the bytes are there.
    let mut out = Vec::with_capacity(raw.min(64 << 20) as usize);
    DeflateDecoder::new(bytes).read_to_end(&mut out).map_err(|e| e.to_string())?;
    if out.len() as u64 == raw { Ok(out) } else { Err(format_len(out.len(), raw)) }
}

/// A part whose inflated length is not the one its row says, in words.
fn format_len(got: usize, raw: u64) -> String {
    format!("{got} bytes once inflated, and its row says {raw}")
}

/// **The database at `path`, opened once per process** (this module's doc): `Ok(None)` when there is none and `create`
/// is false. `create` makes the file and the folder it is in. A first open here scans the whole file
/// ([`RunsDatabaseCheck::Scan`]): every reader's and writer's, so only [`opened`]'s other caller, a one-run process's
/// entry, opens one unscanned. A database whose integrity check fails is refused, now and at every later call, never
/// recreated.
pub(crate) fn database(path: &Path, create: bool) -> Result<Option<Handle>, String> {
    opened(path, create, RunsDatabaseCheck::Scan)
}

/// [`database`], a first open checked as `check` says; a database this process opened already is answered as it is,
/// whatever `check` names.
///
/// ⚠ Kept by its ABSOLUTE path, resolved at the call: a relative runs root (a hub's `users/local/runs/runs.db` when no
/// boot declared a project) names another database once the working directory moves, and must never be served the
/// first one's connection (two projects' runs of one id would answer each other's model).
pub(crate) fn opened(
    path: &Path,
    create: bool,
    check: RunsDatabaseCheck,
) -> Result<Option<Handle>, String> {
    let absolute = std::path::absolute(path);
    let path = absolute.as_deref().unwrap_or(path);
    // The map is held only to find this path's slot; the open below holds the slot alone (the module doc).
    let slot = Arc::clone(vike_utility::mutex::lock(&OPEN).entry(path.to_path_buf()).or_default());
    let mut slot = vike_utility::mutex::lock(&slot);
    if let Some(known) = slot.as_ref() {
        return known.clone().map(Some);
    }
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => {
            return Err(folder_not_database(path));
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound && !create => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
            }
        }
        Err(e) => return Err(e.to_string()),
    }
    let conn = match open_file(path, create) {
        Ok(conn) => conn,
        // The open itself met damage (a file that is no database): refused as a failed check is.
        Err(e) if is_damage(&e) => return Err(refuse(&mut slot, damaged(path, &e.to_string()))),
        Err(e) => return Err(e.to_string()),
    };
    if check == RunsDatabaseCheck::Scan
        && let Err(why) = checked(&conn, path)
    {
        return Err(refuse(&mut slot, why));
    }
    let handle = Arc::new(Mutex::new(conn));
    *slot = Some(Ok(Arc::clone(&handle)));
    Ok(Some(handle))
}

/// `why` REPORTED and kept as `slot`'s answer, so every later read and write of its database is refused by it; `why`.
fn refuse(slot: &mut Option<Result<Handle, String>>, why: String) -> String {
    tracing::error!("vike-runs: {why}");
    *slot = Some(Err(why.clone()));
    why
}

/// Whether `e` is damage SQLite itself met in the file: `SQLITE_CORRUPT` or `SQLITE_NOTADB`, on any statement.
fn is_damage(e: &rusqlite::Error) -> bool {
    matches!(e.sqlite_error_code(), Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase))
}

/// **`e`, an error of the database at `root`, in words.** Damage SQLite itself met on a read or a write
/// ([`is_damage`]) is refused as a failed check at open is: [`damaged`]'s words, REPORTED, and every later read and
/// write of this process refused by them ([`refuse`]); the file is never recreated. Any other error is its own text.
fn failed(root: &Path, e: rusqlite::Error) -> String {
    if !is_damage(&e) {
        return e.to_string();
    }
    let absolute = std::path::absolute(root);
    let path = absolute.as_deref().unwrap_or(root);
    // The map is held only to find this path's slot, as [`opened`] finds it.
    let slot = Arc::clone(vike_utility::mutex::lock(&OPEN).entry(path.to_path_buf()).or_default());
    refuse(&mut vike_utility::mutex::lock(&slot), damaged(path, &e.to_string()))
}

/// `path` named as a folder where a runs database belongs, in words.
fn folder_not_database(path: &Path) -> String {
    format!(
        "{} is a folder, not a runs database: runs are kept in one SQLite file per home since decision 0078's \
         amendment of 2026-12-15",
        path.display()
    )
}

/// A connection on `path`, the schema in place and its [`STEPS`] taken on a writable one.
fn open_file(path: &Path, create: bool) -> rusqlite::Result<Connection> {
    let write = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let flags = if create { write | OpenFlags::SQLITE_OPEN_CREATE } else { write };
    // SQLite opens a file it may not write read-only by itself; a reader whose fence refuses the open answers here.
    let mut conn = match Connection::open_with_flags(path, flags) {
        Ok(conn) => conn,
        Err(_) if !create => Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?,
        Err(e) => return Err(e),
    };
    conn.busy_timeout(BUSY_WAIT)?;
    if !conn.is_readonly(rusqlite::MAIN_DB)? {
        // `auto_vacuum` must precede the first table; on a database that has tables it changes nothing.
        conn.execute_batch(
            "PRAGMA auto_vacuum = INCREMENTAL; PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;",
        )?;
        conn.execute_batch(SCHEMA)?;
        take_steps(&mut conn)?;
    }
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    Ok(conn)
}

/// The [`STEPS`] `conn`'s file has not taken, in ONE `IMMEDIATE` transaction, each bit set as its step is taken.
fn take_steps(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut taken: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    for (bit, step) in STEPS {
        if taken & bit == 0 {
            step(&tx)?;
            taken |= bit;
            tx.execute_batch(&format!("PRAGMA user_version = {taken}"))?;
        }
    }
    tx.commit()
}

/// Whether `conn`'s file holds the listing ([`LISTING_STEP`]): a READ-ONLY connection takes no step, so a file no
/// writer opened since the listing was added has none of its columns.
fn holds_listing(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .map(|taken| taken & LISTING_STEP != 0)
}

/// **The listing's step** (this module's doc): its columns, then every finished run's kind read from its manifest and
/// every tag sidecar's tags copied to its run. A manifest that is no JSON keeps no kind; a sidecar that does not read
/// keeps no tags (said at `warn`): the step never fails on a run's bytes.
fn listing_step(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(LISTING_COLUMNS)?;
    tx.execute(
        &format!(
            "UPDATE run SET run_kind = {} WHERE manifest IS NOT NULL AND json_valid(CAST(manifest AS TEXT))",
            kind_case("CAST(manifest AS TEXT)")
        ),
        [],
    )?;
    let sidecars = {
        let mut statement = tx.prepare(
            "SELECT run_id, raw, deflated, bytes FROM part WHERE file = 1 AND name = ?1",
        )?;
        statement
            .query_map([crate::META_FILE], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, bool>(2)?,
                    row.get::<_, Vec<u8>>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, raw, deflated, bytes) in sidecars {
        let bytes = if deflated { inflate(&bytes, raw.max(0) as u64) } else { Ok(bytes) };
        let tags = bytes.and_then(|bytes| {
            let meta: crate::RunMeta = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            serde_json::to_string(&meta.tags).map_err(|e| e.to_string())
        });
        match tags {
            Ok(tags) => {
                tx.execute("UPDATE run SET tags = ?2 WHERE id = ?1", params![id, tags])?;
            }
            Err(why) => tracing::warn!(
                run = %id,
                "vike-runs: the tag sidecar does not read ({why}), so the run lists no tags until it is tagged again"
            ),
        }
    }
    Ok(())
}

/// **A run's kind as SQL**, read from `manifest` (an expression of the manifest's JSON TEXT: a bare BLOB is read as
/// JSONB, so the caller casts) by the very table [`RunKind::of`] reads ([`PROTOCOLS`], [`KINDS`]); its number.
pub(crate) fn kind_case(manifest: &str) -> String {
    let when = |table: &[(&str, RunKind)]| -> String {
        table.iter().map(|(word, kind)| format!(" WHEN '{word}' THEN {}", *kind as u8)).collect()
    };
    let other = RunKind::Other as u8;
    format!(
        "CASE json_extract({manifest}, '$.kind') WHEN '{}' THEN CASE coalesce(json_extract({manifest}, \
         '$.detail.{}'), '{PROTOCOL_ABSENT}'){} ELSE {other} END{} ELSE {other} END",
        crate::BACKTEST_RUN_KIND,
        crate::listing::PROTOCOL_KEY,
        when(&PROTOCOLS),
        when(&KINDS),
    )
}

/// **The strategy texts' step** (this module's doc): the `source` table, `run.source_sha256` and its index.
fn texts_step(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(TEXTS_SCHEMA)
}

/// Whether `conn`'s file holds the strategy texts ([`TEXTS_STEP`]): a READ-ONLY connection takes no step, so a file no
/// writer opened since the texts were added has neither the table nor the column, and every run of it answers none.
fn holds_texts(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
        .map(|taken| taken & TEXTS_STEP != 0)
}

/// The integrity check at open: `PRAGMA quick_check`'s first line must be `ok`.
fn checked(conn: &Connection, path: &Path) -> Result<(), String> {
    let first: String = conn
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(|e| if is_damage(&e) { damaged(path, &e.to_string()) } else { e.to_string() })?;
    if first == "ok" { Ok(()) } else { Err(damaged(path, &first)) }
}

/// A database whose integrity check answered `first` (or in which SQLite itself met the damage `first`), in words.
fn damaged(path: &Path, first: &str) -> String {
    format!(
        "the runs database {} fails its integrity check ({first}): it is the home's saved runs and is NOT recreated; \
         restore it from a copy, or move it aside to start an empty one",
        path.display()
    )
}

/// `f` over the database at `root`, opened if it exists: `Ok(None)` when there is none.
fn reading<T>(
    root: &Path,
    f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
) -> Result<Option<T>, String> {
    let Some(handle) = database(root, false)? else { return Ok(None) };
    let read = f(&vike_utility::mutex::lock(&handle));
    read.map(Some).map_err(|e| failed(root, e))
}

/// Why a write's transaction did not happen: the database's own error, which [`writing`] words ([`failed`]: damage it
/// met is refused there), or a refusal already in words.
enum Unwritten {
    Database(rusqlite::Error),
    Words(String),
}

impl From<rusqlite::Error> for Unwritten {
    fn from(e: rusqlite::Error) -> Self {
        Unwritten::Database(e)
    }
}

impl From<String> for Unwritten {
    fn from(why: String) -> Self {
        Unwritten::Words(why)
    }
}

/// `f` in ONE write transaction on the database at `root`, made when there is none.
fn writing<T>(
    root: &Path,
    f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, Unwritten>,
) -> Result<T, String> {
    let Some(handle) = database(root, true)? else {
        return Err(no_database(root));
    };
    let written = {
        let mut conn = vike_utility::mutex::lock(&handle);
        conn.transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Unwritten::from)
            .and_then(|tx| {
                let out = f(&tx)?;
                tx.commit()?;
                Ok(out)
            })
    };
    written.map_err(|unwritten| match unwritten {
        Unwritten::Database(e) => failed(root, e),
        Unwritten::Words(why) => why,
    })
}

/// A database that could not be made, in words.
fn no_database(root: &Path) -> String {
    format!("no runs database at {} could be made", root.display())
}

/// What the database at `root` holds of the run `id`.
pub(crate) fn run_row(root: &Path, id: &str) -> Result<RunRow, String> {
    let found = reading(root, |conn| {
        conn.query_row("SELECT manifest FROM run WHERE id = ?1", [id], |row| {
            row.get::<_, Option<Vec<u8>>>(0)
        })
        .optional()
    })?;
    Ok(match found.flatten() {
        None => RunRow::Absent,
        Some(None) => RunRow::Unfinished,
        Some(Some(manifest)) => RunRow::Finished(manifest),
    })
}

/// The part `name` of kind `part` of the run `id`, inflated: `Ok(None)` when the run holds none.
pub(crate) fn read_part(
    root: &Path,
    id: &str,
    part: Part,
    name: &str,
) -> Result<Option<Vec<u8>>, String> {
    let found = reading(root, |conn| {
        conn.query_row(
            "SELECT raw, deflated, bytes FROM part WHERE run_id = ?1 AND file = ?2 AND name = ?3",
            params![id, part.column(), name],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?, row.get::<_, Vec<u8>>(2)?)),
        )
        .optional()
    })?;
    match found.flatten() {
        None => Ok(None),
        Some((_, false, bytes)) => Ok(Some(bytes)),
        Some((raw, true, bytes)) => inflate(&bytes, raw.max(0) as u64).map(Some),
    }
}

/// **The strategy text the run `id` ran**, inflated (this module's doc): `Ok(None)` when it keeps none (a run saved
/// before texts were kept, one whose producer held no text) or there is no such run.
pub(crate) fn read_source(root: &Path, id: &str) -> Result<Option<Vec<u8>>, String> {
    let found = reading(root, |conn| {
        if !holds_texts(conn)? {
            return Ok(None);
        }
        conn.query_row(
            "SELECT source.raw, source.bytes FROM run JOIN source ON source.sha256 = run.source_sha256
             WHERE run.id = ?1",
            [id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
        )
        .optional()
    })?;
    match found.flatten() {
        None => Ok(None),
        Some((raw, bytes)) => inflate(&bytes, raw.max(0) as u64).map(Some),
    }
}

/// Whether the run `id` keeps a strategy text ([`read_source`]), asked without inflating it.
pub(crate) fn holds_source(root: &Path, id: &str) -> Result<bool, String> {
    let held = reading(root, |conn| {
        if !holds_texts(conn)? {
            return Ok(false);
        }
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM run JOIN source ON source.sha256 = run.source_sha256 WHERE run.id = ?1)",
            [id],
            |row| row.get(0),
        )
    })?;
    Ok(held.unwrap_or(false))
}

/// The names of the parts of kind `part` of the run `id`, in the order written: `Ok(None)` when there is no such run.
pub(crate) fn part_names(root: &Path, id: &str, part: Part) -> Result<Option<Vec<String>>, String> {
    let names = reading(root, |conn| {
        let exists: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM run WHERE id = ?1)", [id], |row| {
                row.get(0)
            })?;
        if !exists {
            return Ok(None);
        }
        let mut statement =
            conn.prepare("SELECT name FROM part WHERE run_id = ?1 AND file = ?2 ORDER BY rowid")?;
        let names = statement
            .query_map(params![id, part.column()], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(Some(names))
    })?;
    Ok(names.flatten())
}

/// Every run of the database at `root`, by id: `Ok(None)` when there is no database.
pub(crate) fn runs(root: &Path) -> Result<Option<Vec<Listed>>, String> {
    reading(root, |conn| {
        let mut statement = conn.prepare(
            "SELECT id, manifest,
                EXISTS(SELECT 1 FROM part WHERE part.run_id = run.id AND part.file = 0
                       AND part.name IN ('report', 'answer')),
                EXISTS(SELECT 1 FROM part WHERE part.run_id = run.id)
             FROM run ORDER BY id",
        )?;
        statement
            .query_map([], |row| {
                Ok(Listed {
                    id: row.get(0)?,
                    manifest: row.get(1)?,
                    has_report: row.get(2)?,
                    has_parts: row.get(3)?,
                })
            })?
            .collect()
    })
}

/// The finished runs of the database at `root` whose input key is `key`, NEWEST FIRST (the greatest id first).
pub(crate) fn keyed(root: &Path, key: &str) -> Result<Vec<Listed>, String> {
    let found = reading(root, |conn| {
        let mut statement = conn.prepare(
            "SELECT id, manifest,
                EXISTS(SELECT 1 FROM part WHERE part.run_id = run.id AND part.file = 0
                       AND part.name IN ('report', 'answer'))
             FROM run WHERE input_key = ?1 AND manifest IS NOT NULL ORDER BY id DESC",
        )?;
        statement
            .query_map([key], |row| {
                Ok(Listed {
                    id: row.get(0)?,
                    manifest: row.get(1)?,
                    has_report: row.get(2)?,
                    has_parts: true,
                })
            })?
            .collect()
    })?;
    Ok(found.unwrap_or_default())
}

/// **One page of the runs `filter` holds, in `sort`'s order, and how many it holds** (`crate::list_runs`): every
/// column a step added read as `NULL` on a file that lacks it, a filter by kind or tag then holding none.
pub(crate) fn list(
    root: &Path,
    filter: &RunFilter,
    sort: RunSort,
    page: usize,
    page_size: usize,
) -> Result<RunList, String> {
    let found = reading(root, |conn| {
        let (held, texts) = (holds_listing(conn)?, holds_texts(conn)?);
        let mut clauses: Vec<&str> = Vec::new();
        let mut args: Vec<SqlValue> = Vec::new();
        if let Some(file) = &filter.strategy_file {
            clauses.push("strategy_file = ?");
            args.push(SqlValue::Text(file.clone()));
        }
        if let Some(kind) = filter.kind {
            clauses.push(if held { "run_kind = ?" } else { "0" });
            args.extend(held.then_some(SqlValue::Integer(i64::from(kind as u8))));
        }
        if let Some(tag) = &filter.tag {
            clauses.push(if held {
                "EXISTS (SELECT 1 FROM json_each(run.tags) WHERE value = ?)"
            } else {
                "0"
            });
            args.extend(held.then(|| SqlValue::Text(tag.clone())));
        }
        let filtered = if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        };
        let total: i64 = conn.query_row(
            &format!("SELECT count(*) FROM run{filtered}"),
            rusqlite::params_from_iter(&args),
            |row| row.get(0),
        )?;
        // A file without the listing has no number to sort by: newest first is the order of all-absent numbers.
        let sort = if held { sort } else { RunSort::Newest };
        let order = match sort {
            RunSort::Newest => "id DESC",
            RunSort::Return => "total_return IS NULL, total_return DESC, id DESC",
            RunSort::Drawdown => "max_drawdown IS NULL, max_drawdown ASC, id DESC",
        };
        let limit = i64::try_from(page_size).unwrap_or(i64::MAX);
        let offset = i64::try_from(page.saturating_mul(page_size)).unwrap_or(i64::MAX);
        let mut statement = conn.prepare(&format!(
            "{} FROM run{filtered} ORDER BY {order} LIMIT {limit} OFFSET {offset}",
            listed_select(held, texts)
        ))?;
        let runs = statement
            .query_map(rusqlite::params_from_iter(&args), listed_row)?
            .collect::<rusqlite::Result<Vec<RunListed>>>()?;
        Ok(RunList { total: u64::try_from(total).unwrap_or(0), runs })
    })?;
    Ok(found.unwrap_or_default())
}

/// **The run `id` as [`list`] reads it**: `Ok(None)` when the database holds no such run (or there is none).
pub(crate) fn listed(root: &Path, id: &str) -> Result<Option<RunListed>, String> {
    let found = reading(root, |conn| {
        let select = format!(
            "{} FROM run WHERE id = ?1",
            listed_select(holds_listing(conn)?, holds_texts(conn)?)
        );
        conn.query_row(&select, [id], listed_row).optional()
    })?;
    Ok(found.flatten())
}

/// The `SELECT` of a run as [`listed_row`] reads it, every column the listing's step added read as `NULL` unless
/// `held`, and `has_source` false unless the file holds the strategy `texts`. Its producer is read off its manifest's
/// JSON text (a bare BLOB is read as JSONB, so it is cast; one that is no JSON, or whose producer is no text, names
/// none: a nested `CASE`, because only a `CASE` is sure to leave its other branches unread).
fn listed_select(held: bool, texts: bool) -> String {
    let listed: Vec<String> = LISTED
        .iter()
        .map(|column| if held { column.to_string() } else { format!("NULL AS {column}") })
        .collect();
    format!(
        "SELECT id, strategy_file, manifest IS NOT NULL AS finished,
            EXISTS(SELECT 1 FROM part WHERE part.run_id = run.id AND part.file = 1 AND part.name = '{}')
                AS forward_ended,
            EXISTS(SELECT 1 FROM part WHERE part.run_id = run.id AND part.file = 0
                   AND part.name IN ('report', 'answer')) AS has_report,
            {} AS has_source,
            CASE WHEN json_valid(CAST(manifest AS TEXT)) THEN
                CASE WHEN json_type(CAST(manifest AS TEXT), '$.produced_by') = 'text'
                    THEN json_extract(CAST(manifest AS TEXT), '$.produced_by') END
            END AS produced_by,
            {}",
        crate::FORWARD_END_FILE,
        if texts { "source_sha256 IS NOT NULL" } else { "0" },
        listed.join(", ")
    )
}

/// One row of [`list`]'s query as a run of the list: a count below 0 is absent, a series or tags that do not read are
/// none.
fn listed_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunListed> {
    let count = |column: &str| -> rusqlite::Result<Option<u64>> {
        Ok(row.get::<_, Option<i64>>(column)?.and_then(|n| u64::try_from(n).ok()))
    };
    let series: Option<String> = row.get("series")?;
    let tags: Option<String> = row.get("tags")?;
    let curve: Option<Vec<u8>> = row.get("curve")?;
    Ok(RunListed {
        run_id: row.get("id")?,
        strategy_file: row.get("strategy_file")?,
        finished: row.get("finished")?,
        forward_ended: row.get("forward_ended")?,
        has_report: row.get("has_report")?,
        run_kind: row.get::<_, Option<i64>>("run_kind")?.map(RunKind::of_column),
        finished_ms: row.get("finished_ms")?,
        listing: RunListing {
            series: series.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default(),
            interval_ms: row.get("interval_ms")?,
            from_ms: row.get("from_ms")?,
            to_ms: row.get("to_ms")?,
            units: count("units")?,
            figures: crate::RunFigures {
                total_return: row.get("total_return")?,
                max_drawdown: row.get("max_drawdown")?,
                n_trades: count("n_trades")?,
                win_rate: row.get("win_rate")?,
                sharpe: row.get("sharpe")?,
                profitable_step_share: row.get("profitable_step_share")?,
                p_value: row.get("p_value")?,
                curve: curve.as_deref().map(curve_of).unwrap_or_default(),
            },
        },
        tags: tags.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default(),
        has_source: row.get("has_source")?,
        produced_by: row.get("produced_by")?,
    })
}

/// Whether any strategy file has more than `keep` finished backtest runs, or more than one library test of one market
/// ([`library_tests`]): the retention reads every manifest only then.
pub(crate) fn over_count(root: &Path, keep: usize) -> Result<bool, String> {
    let keep = i64::try_from(keep).unwrap_or(i64::MAX);
    let over = reading(root, |conn| {
        let tests_over = if holds_listing(conn)? {
            " OR EXISTS(SELECT 1 FROM run WHERE library_test = 1 AND strategy_file IS NOT NULL
                        AND manifest IS NOT NULL GROUP BY strategy_file, series HAVING count(*) > 1)"
        } else {
            ""
        };
        conn.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM run WHERE strategy_file IS NOT NULL AND manifest IS NOT NULL
                               GROUP BY strategy_file HAVING count(*) > ?1){tests_over}"
            ),
            [keep],
            |row| row.get(0),
        )
    })?;
    Ok(over.unwrap_or(false))
}

/// **Every finished library test** (`library_test`, of a strategy file) and whether a NEWER test of the same file and
/// the same series is there (the retention keeps the newest one per file and market, `crate::RunRetention`); none on a
/// file without the listing.
pub(crate) fn library_tests(root: &Path) -> Result<Vec<(String, bool)>, String> {
    let found = reading(root, |conn| {
        if !holds_listing(conn)? {
            return Ok(Vec::new());
        }
        let mut statement = conn.prepare(
            "SELECT id, row_number() OVER (PARTITION BY strategy_file, series ORDER BY id DESC) > 1
             FROM run WHERE library_test = 1 AND strategy_file IS NOT NULL AND manifest IS NOT NULL",
        )?;
        statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect()
    })?;
    Ok(found.unwrap_or_default())
}

/// **Mint the run `id`** in the database at `root` (made when there is none), with `job` as its job's record when
/// given, and `opening`'s kind, file, series and window as its listing (this module's doc), in one transaction:
/// `Ok(false)` when the id is taken (creation IS the check, `crate::RunManifest::run_id`).
pub(crate) fn mint(
    root: &Path,
    id: &str,
    job: Option<&Stored>,
    opening: Option<&RunOpening>,
) -> Result<bool, String> {
    writing(root, |tx| {
        let added = tx.execute("INSERT OR IGNORE INTO run (id) VALUES (?1)", [id])?;
        if added == 0 {
            return Ok(false);
        }
        if let Some(job) = job {
            insert(tx, id, job, false)?;
        }
        if let Some(opening) = opening {
            tx.execute(
                "UPDATE run SET run_kind = ?2, strategy_file = ?3, series = ?4, interval_ms = ?5,
                     from_ms = ?6, to_ms = ?7
                 WHERE id = ?1",
                params![
                    id,
                    opening.kind as u8,
                    opening.strategy_file,
                    series_text(&opening.series)?,
                    opening.interval_ms,
                    opening.from_ms,
                    opening.to_ms,
                ],
            )?;
        }
        Ok(true)
    })
}

/// `series` as its column holds it: JSON, `None` when empty.
fn series_text(series: &[crate::RunDataSeries]) -> Result<Option<String>, String> {
    if series.is_empty() {
        return Ok(None);
    }
    serde_json::to_string(series).map(Some).map_err(|e| e.to_string())
}

/// One part written, a part of the same kind and name replaced when `replace`.
fn insert(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    part: &Stored,
    replace: bool,
) -> rusqlite::Result<()> {
    let verb = if replace { "INSERT OR REPLACE" } else { "INSERT" };
    tx.execute(
        &format!("{verb} INTO part (run_id, file, name, raw, deflated, bytes) VALUES (?1, ?2, ?3, ?4, 1, ?5)"),
        params![id, part.part.column(), part.name, i64::try_from(part.raw).unwrap_or(i64::MAX), part.bytes],
    )
    .map(drop)
}

/// **Finish the run `id`**: in ONE transaction its sections replaced by `parts`' sections, `parts`' files written (one
/// of the same name replaced), the job's record ([`crate::JOB_FILE`], folded into a section by the caller) removed,
/// `source` kept (once per distinct text, this module's doc), and `manifest` and its lookup columns set: the run is
/// finished the moment the transaction commits. A run not minted is added.
pub(crate) fn finish(
    root: &Path,
    id: &str,
    manifest: &[u8],
    columns: &Columns<'_>,
    parts: &[Stored],
    source: Option<&Source>,
) -> Result<(), String> {
    writing(root, |tx| {
        let source_sha256 = source.map(|source| source.sha256.to_string());
        if let (Some(source), Some(sha256)) = (source, &source_sha256) {
            tx.execute(
                "INSERT OR IGNORE INTO source (sha256, raw, bytes) VALUES (?1, ?2, ?3)",
                params![sha256, i64::try_from(source.raw).unwrap_or(i64::MAX), source.bytes],
            )?;
        }
        tx.execute(
            "INSERT INTO run (id, manifest, kind, strategy_file, input_key, source_sha256)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET manifest = excluded.manifest, kind = excluded.kind,
                 strategy_file = excluded.strategy_file, input_key = excluded.input_key,
                 source_sha256 = excluded.source_sha256",
            params![
                id,
                manifest,
                columns.kind,
                columns.strategy_file,
                columns.input_key,
                source_sha256
            ],
        )?;
        set_listing(tx, id, columns)?;
        tx.execute("DELETE FROM part WHERE run_id = ?1 AND file = 0", [id])?;
        tx.execute(
            "DELETE FROM part WHERE run_id = ?1 AND file = 1 AND name = ?2",
            params![id, crate::JOB_FILE],
        )?;
        parts.iter().try_for_each(|part| insert(tx, id, part, part.part == Part::File))?;
        Ok(())
    })
}

/// The listing's columns of the run `id` set from `columns` (this module's doc); a listing absent sets its every column
/// absent. A count past `i64` is kept as `i64::MAX`.
fn set_listing(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    columns: &Columns<'_>,
) -> Result<(), Unwritten> {
    let listing = columns.listing.cloned().unwrap_or_default();
    let figures = &listing.figures;
    let count = |n: Option<u64>| n.map(|n| i64::try_from(n).unwrap_or(i64::MAX));
    let series = series_text(&listing.series)?;
    tx.execute(
        "UPDATE run SET run_kind = ?2, finished_ms = ?3, library_test = ?4, series = ?5, interval_ms = ?6,
             from_ms = ?7, to_ms = ?8, units = ?9, total_return = ?10, max_drawdown = ?11, n_trades = ?12,
             win_rate = ?13, sharpe = ?14, profitable_step_share = ?15, p_value = ?16, curve = ?17
         WHERE id = ?1",
        params![
            id,
            columns.run_kind as u8,
            columns.finished_ms,
            columns.library_test,
            series,
            listing.interval_ms,
            listing.from_ms,
            listing.to_ms,
            count(listing.units),
            figures.total_return,
            figures.max_drawdown,
            count(figures.n_trades),
            figures.win_rate,
            figures.sharpe,
            figures.profitable_step_share,
            figures.p_value,
            curve_bytes(&figures.curve),
        ],
    )?;
    Ok(())
}

/// What a file's write also sets on its run's row, in the same transaction ([`put_file`]).
pub(crate) enum RowUpdate<'a> {
    /// The run's tags, a JSON array: the tag sidecar's (`crate::add_tags`).
    Tags(&'a str),
    /// A FORWARD run's end, epoch ms: its window's end and when it finished (`crate::end_forward_run`); a run of
    /// another kind keeps its row as it is.
    Ended(i64),
}

/// The file `part` of the run `id` written, one of the same name replaced, and `also` set on its row in the same
/// transaction when given: `Ok(false)` when there is no such run.
pub(crate) fn put_file(
    root: &Path,
    id: &str,
    part: &Stored,
    also: Option<RowUpdate<'_>>,
) -> Result<bool, String> {
    if database(root, false)?.is_none() {
        return Ok(false);
    }
    writing(root, |tx| {
        let exists: bool =
            tx.query_row("SELECT EXISTS(SELECT 1 FROM run WHERE id = ?1)", [id], |row| row.get(0))?;
        if exists {
            insert(tx, id, part, true)?;
            let updated = match also {
                Some(RowUpdate::Tags(tags)) => {
                    tx.execute("UPDATE run SET tags = ?2 WHERE id = ?1", params![id, tags])
                }
                Some(RowUpdate::Ended(ms)) => tx.execute(
                    "UPDATE run SET to_ms = ?2, finished_ms = ?2 WHERE id = ?1 AND run_kind = ?3",
                    params![id, ms, RunKind::Forward as u8],
                ),
                None => Ok(0),
            };
            updated?;
        }
        Ok(exists)
    })
}

/// `bytes` appended to the file `name` of the run `id`, kept as it is (not deflated), the file begun when absent:
/// `Ok(false)` when there is no such run. A file written deflated is not appended to.
pub(crate) fn append_file(root: &Path, id: &str, name: &str, bytes: &[u8]) -> Result<bool, String> {
    if database(root, false)?.is_none() {
        return Ok(false);
    }
    writing(root, |tx| {
        let exists: bool =
            tx.query_row("SELECT EXISTS(SELECT 1 FROM run WHERE id = ?1)", [id], |row| row.get(0))?;
        if !exists {
            return Ok(false);
        }
        let grown = tx.execute(
            "INSERT INTO part (run_id, file, name, raw, deflated, bytes) VALUES (?1, 1, ?2, ?3, 0, ?4)
                 ON CONFLICT(run_id, file, name) DO UPDATE SET bytes = CAST(part.bytes || excluded.bytes AS BLOB),
                     raw = part.raw + excluded.raw
                 WHERE part.deflated = 0",
            params![id, name, i64::try_from(bytes.len()).unwrap_or(i64::MAX), bytes],
        )?;
        if grown == 0 {
            return Err(deflated_not_appended(name).into());
        }
        Ok(true)
    })
}

/// A deflated file that cannot be appended to, in words.
fn deflated_not_appended(name: &str) -> String {
    format!("{name} is kept compressed and cannot be appended to")
}

/// **Remove the run `id` and every part of it**, `finished` saying which state it must be in (a finished run, or an
/// unfinished one), and its strategy text once no other run points at it: `Ok(false)` when there is no such run in that
/// state.
pub(crate) fn delete(root: &Path, id: &str, finished: bool) -> Result<bool, String> {
    if database(root, false)?.is_none() {
        return Ok(false);
    }
    writing(root, |tx| {
        let state = if finished { "IS NOT NULL" } else { "IS NULL" };
        let found: Option<Option<String>> = tx
            .query_row(
                &format!("SELECT source_sha256 FROM run WHERE id = ?1 AND manifest {state}"),
                [id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(source) = found else { return Ok(false) };
        tx.execute("DELETE FROM part WHERE run_id = ?1", [id])?;
        tx.execute("DELETE FROM run WHERE id = ?1", [id])?;
        if let Some(sha256) = source {
            tx.execute(
                "DELETE FROM source WHERE sha256 = ?1
                 AND NOT EXISTS (SELECT 1 FROM run WHERE source_sha256 = ?1)",
                [sha256],
            )?;
        }
        Ok(true)
    })
}

/// **The free pages of the database at `root` handed back** (`PRAGMA incremental_vacuum`, every page: it answers a row
/// per page, so it is stepped to its end), after a removal, so the file shrinks.
pub(crate) fn vacuum(root: &Path) -> Result<(), String> {
    reading(root, |conn| {
        let mut statement = conn.prepare("PRAGMA incremental_vacuum")?;
        let mut rows = statement.query([])?;
        while rows.next()?.is_some() {}
        Ok(())
    })
    .map(drop)
}

/// **The bytes the database at `root` holds for its runs**: its USED pages (`(page_count − freelist_count) ×
/// page_size`), a removed run's pages not counted though the file keeps them until a vacuum; 0 when there is none. Its
/// `-wal` and `-shm` are files of their own beside it.
pub(crate) fn used_bytes(root: &Path) -> Result<u64, String> {
    let pages = reading(root, |conn| {
        conn.query_row(
            "SELECT (SELECT page_count FROM pragma_page_count()) - (SELECT freelist_count FROM pragma_freelist_count()),
                    (SELECT page_size FROM pragma_page_size())",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
    })?;
    let (used, size) = pages.unwrap_or((0, 0));
    Ok((used.max(0) as u64).saturating_mul(size.max(0) as u64))
}
