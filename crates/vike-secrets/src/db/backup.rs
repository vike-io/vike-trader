//! **The settings database's nightly copy, and its integrity check** — the owner's "agree" of 2026-11-23 to ruling Q5 of
//! the error-handling plan; the design is `docs/decisions/0054-settings-move-into-one-database.md`'s addendum of
//! 2026-11-23. One long-running process calls both (`crates/vike-gatewayhub/src/store_backup.rs`): the check at its start,
//! the copy once a UTC day.
//!
//! * [`check_store_in`] asks the engine's `PRAGMA quick_check` of the store, read-only. A store it finds damaged (or one
//!   the engine calls corrupt or not a database at all) is [`StoreIntegrity::Damaged`], which names the newest copy to
//!   restore from. Any other failure (a busy store, an absent one, another schema) is the [`StoreError`]: it is no damage
//!   and a restore would be the wrong advice.
//! * [`back_up_store_in`] writes ONE copy per UTC day of each store file into `<settings>/db/backups/`: on a split store
//!   `settings.db.YYYY-MM-DD` and `keys.db.YYYY-MM-DD`, on a store not yet split `vike.db.YYYY-MM-DD`. It does nothing
//!   for a file whose day's copy exists, so a restart makes no second one. It checks each file first and copies only a
//!   sound one: a damaged copy would push a sound one out. The copy is `VACUUM INTO` from ONE read transaction (a
//!   consistent snapshot; the store is only read), into a NEW file created at 0600 in a 0700 folder and then given the
//!   store's own permissions, checked the same way, and only then renamed to its day's name, so a name always holds a
//!   whole copy. Then each file's copies past its newest [`STORE_BACKUPS_KEPT`] are removed, oldest first.
//!
//! ⚠ **A copy IS a credential store** (the venue keys are in `keys.db`'s copy, `vike.db`'s before the split), and the
//! rules of one hold: it never leaves the box (it sits beside the store, and nothing here sends a byte anywhere), no row
//! value becomes a Rust value here (the copy is SQL inside the engine; a finding is the engine's own words about pages
//! and indexes), and it has the store's mode.
//! **What this file removes is a COPY of its own name, never the store**: the store is not in `backups/` and no name
//! `copy_day` accepts is the store's. A file of any other name there (an operator's hand copy, an older script's) is
//! never touched. The removal is the owner's ruling, and `crates/vike-ops/tests/settings_secrets/credential_writer_gate.rs`
//! keys [`back_up_store_in`] so each caller is argued.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, ErrorCode, OpenFlags};
use vike_model::MS_PER_DAY;

use super::open::{create_dir_private, create_file_private};
use super::{StoreError, StoreErrorKind, open_for_read};
use crate::store_locator::{DB_DIR, DB_FILE, db_path_in};

/// How many nightly copies stay: the newest seven, so a week of days to restore from (the owner's ruling).
pub const STORE_BACKUPS_KEPT: usize = 7;

/// The folder beside the store that holds the copies.
const BACKUP_DIR: &str = "backups";

/// The end of the name a copy is written under before it is whole, `vike.db.partial`: one name for every day, so a
/// copy a killed process left half-written is removed by the next attempt rather than kept.
const IN_PROGRESS: &str = "partial";

/// What `PRAGMA quick_check` found in a store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreIntegrity {
    /// The engine answered `ok`.
    Sound,
    /// The engine found damage.
    Damaged(StoreDamage),
}

/// A damaged store, and the copy to restore it from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreDamage {
    /// What the engine said: its own lines about pages and indexes, or its refusal to read the file at all. Never a row
    /// value.
    pub findings: Vec<String>,
    /// The newest nightly copy, the one to restore from; `None` when there is none yet.
    pub restore_from: Option<PathBuf>,
}

/// What one call of [`back_up_store_in`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreBackup {
    /// The day's copy was written; `removed` are the older copies past the newest [`STORE_BACKUPS_KEPT`].
    Made {
        /// The new copy.
        copy: PathBuf,
        /// The copies removed, oldest first.
        removed: Vec<PathBuf>,
    },
    /// The day's copy already exists: nothing was read, written or removed.
    AlreadyMade(PathBuf),
    /// The store is damaged, so nothing was copied and nothing removed.
    Damaged(StoreDamage),
}

/// **`PRAGMA quick_check` of the store in `settings_dir`**, read-only. A damaged store names the newest copy.
///
/// # Errors
/// The store could not be checked for a reason that is not damage: absent, busy, another schema, a read failure.
pub fn check_store_in(settings_dir: &Path) -> Result<StoreIntegrity, StoreError> {
    for db in store_files(settings_dir) {
        if let Some(findings) = quick_check(&db)? {
            return Ok(StoreIntegrity::Damaged(StoreDamage {
                restore_from: newest_copy(&backup_dir(settings_dir), file_name(&db)),
                findings,
            }));
        }
    }
    Ok(StoreIntegrity::Sound)
}

/// The files a copy and a check cover: the layout's settings database, and on a split store its `keys.db`
/// too (row 1.2). `vike.db` beside a split store is the store as the split (or the mirror, while it ran) left it,
/// and is not copied again.
fn store_files(settings_dir: &Path) -> Vec<PathBuf> {
    // With no store `db_path_in`'s report path stands alone, so the check names it and refuses.
    crate::store_locator::store_files_of(&db_path_in(settings_dir))
}

/// A store file's own name, the prefix of its dated copies.
fn file_name(db: &Path) -> &str {
    db.file_name().and_then(|n| n.to_str()).unwrap_or(DB_FILE)
}

/// Whether `db` is `keys.db` or one of its copies (`keys.db.partial`, `keys.db.<date>`). Checking the in-progress copy
/// by its exact name read it as a settings store, so the CI box's `keys.db` was never copied (2026-12-10 to 2026-12-11).
fn is_keys_file(db: &Path) -> bool {
    let rest = file_name(db).strip_prefix(crate::store_locator::KEYS_DB_FILE);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// **The day's copy of the store in `settings_dir`**, the day `now_ms`'s UTC date; see the module doc for the order.
///
/// # Errors
/// The store could not be checked (as [`check_store_in`]), the copy could not be written, checked or named, or
/// an old copy could not be removed (the new copy then stands, and the next call removes it).
pub fn back_up_store_in(settings_dir: &Path, now_ms: i64) -> Result<StoreBackup, StoreError> {
    let dir = backup_dir(settings_dir);
    let mut answer: Option<StoreBackup> = None;
    for db in store_files(settings_dir) {
        let made = back_up_one(&db, &dir, now_ms)?;
        answer = Some(match (answer, made) {
            // The first file's answer stands, a damaged second file's replaces it, and removals add up.
            (None, made) | (Some(_), made @ StoreBackup::Damaged(_)) => made,
            (
                Some(StoreBackup::Made { copy, mut removed }),
                StoreBackup::Made { removed: more, .. },
            ) => {
                removed.extend(more);
                StoreBackup::Made { copy, removed }
            }
            (Some(first), _) => first,
        });
    }
    // not-a-refusal: `store_files` answers at least one file, so an empty answer is a bug in this module
    answer.ok_or_else(|| StoreError::io(&dir, io::Error::other("no store file to copy")))
}

/// One store file's copy, under its own dated name.
fn back_up_one(db: &Path, dir: &Path, now_ms: i64) -> Result<StoreBackup, StoreError> {
    let prefix = file_name(db);
    let copy = dir.join(copy_name(prefix, now_ms));
    if copy.is_file() {
        return Ok(StoreBackup::AlreadyMade(copy));
    }
    if let Some(findings) = quick_check(db)? {
        return Ok(StoreBackup::Damaged(StoreDamage {
            findings,
            restore_from: newest_copy(dir, prefix),
        }));
    }
    let partial = dir.join(format!("{prefix}.{IN_PROGRESS}"));
    write_copy(db, &partial)?;
    fs::rename(&partial, &copy).map_err(|e| StoreError::io(&copy, e))?;
    let copies = copies(dir, prefix).map_err(|e| StoreError::io(dir, e))?;
    let mut removed = Vec::new();
    for old in &copies[..copies.len().saturating_sub(STORE_BACKUPS_KEPT)] {
        fs::remove_file(old).map_err(|e| StoreError::io(old, e))?;
        removed.push(old.clone());
    }
    Ok(StoreBackup::Made { copy, removed })
}

/// `<settings>/db/backups`.
fn backup_dir(settings_dir: &Path) -> PathBuf {
    settings_dir.join(DB_DIR).join(BACKUP_DIR)
}

/// `<file>.YYYY-MM-DD` (`vike.db`, or a split store's `settings.db` and `keys.db`), the UTC date of `now_ms`.
fn copy_name(prefix: &str, now_ms: i64) -> String {
    let (year, month, day) = vike_utility::calendar::civil_from_days(now_ms.div_euclid(MS_PER_DAY));
    format!("{prefix}.{year:04}-{month:02}-{day:02}")
}

/// The day a copy's name carries (`YYYY-MM-DD`), or `None` for every other name: the store's, the copy in progress, an
/// operator's hand copy, an older script's.
fn copy_day<'a>(prefix: &str, name: &'a str) -> Option<&'a str> {
    let day = name.strip_prefix(prefix)?.strip_prefix('.')?;
    let shaped = day.len() == 10
        && day
            .bytes()
            .enumerate()
            .all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    shaped.then_some(day)
}

/// **The newest nightly copy of a SPLIT store's file** in `settings_dir`'s backups folder (`settings.db.<day>`, else
/// `keys.db.<day>`): a copy carries the layout's own file name (`store_files`), and a store before the split is copied
/// as `vike.db.<day>`, so only a store that was split leaves one of these. `crate::split_store_in` refuses to split
/// `vike.db` again beside one.
///
/// # Errors
/// The folder is there and cannot be listed: never read as "no copy".
pub(super) fn newest_split_copy(settings_dir: &Path) -> Result<Option<PathBuf>, StoreError> {
    let dir = backup_dir(settings_dir);
    for prefix in [crate::store_locator::SETTINGS_DB_FILE, crate::store_locator::KEYS_DB_FILE] {
        if let Some(copy) = copies(&dir, prefix).map_err(|e| StoreError::io(&dir, e))?.pop() {
            return Ok(Some(copy));
        }
    }
    Ok(None)
}

/// Every copy in `dir`, oldest first (a name sorts by its day). No folder is no copy.
fn copies(dir: &Path, prefix: &str) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.file_name().and_then(|n| n.to_str()).and_then(|n| copy_day(prefix, n)).is_some()
            && path.is_file()
        {
            found.push(path);
        }
    }
    found.sort();
    Ok(found)
}

/// The newest copy in `dir`. A folder that cannot be listed names none, and the damage line says none was found.
/// [`open_for_read`] for a store file, `keys.db` and its copies checked against their own version
/// (`crate::KEYS_SCHEMA_VERSION`).
fn open_checked(db: &Path) -> Result<Connection, StoreError> {
    if !is_keys_file(db) {
        return open_for_read(db);
    }
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| StoreError::sql(db, e))?;
    conn.busy_timeout(super::open::BUSY_TIMEOUT).map_err(|e| StoreError::sql(db, e))?;
    let found: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| StoreError::sql(db, e))?;
    if found != super::KEYS_SCHEMA_VERSION {
        return Err(StoreError {
            path: db.to_path_buf(),
            kind: StoreErrorKind::SchemaVersion { found, expected: super::KEYS_SCHEMA_VERSION },
        });
    }
    Ok(conn)
}

fn newest_copy(dir: &Path, prefix: &str) -> Option<PathBuf> {
    copies(dir, prefix).ok().and_then(|mut found| found.pop())
}

/// `PRAGMA quick_check` of the database `db`: `None` when the engine answered `ok`, else what it found. The engine calling
/// the file corrupt or not a database, at the open or mid-check, is a finding too.
fn quick_check(db: &Path) -> Result<Option<Vec<String>>, StoreError> {
    let checked = open_checked(db).and_then(|conn| {
        let mut statement =
            conn.prepare("PRAGMA quick_check").map_err(|e| StoreError::sql(db, e))?;
        let rows = statement
            .query_map([], |r| r.get::<_, String>(0))
            .and_then(|found| found.collect::<rusqlite::Result<Vec<String>>>())
            .map_err(|e| StoreError::sql(db, e))?;
        Ok(rows)
    });
    match checked {
        Ok(rows) if rows == ["ok"] => Ok(None),
        Ok(rows) => Ok(Some(rows)),
        Err(e) if is_damage(&e) => Ok(Some(vec![e.to_string()])),
        Err(e) => Err(e),
    }
}

/// The engine's two words for a file that is damaged rather than busy, absent or of another schema.
fn is_damage(e: &StoreError) -> bool {
    matches!(
        &e.kind,
        StoreErrorKind::Sqlite(rusqlite::Error::SqliteFailure(inner, _))
            if matches!(inner.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

/// `VACUUM INTO` the NEW file `partial` from `db`, with `db`'s permissions, then checked. The engine opens the output
/// read-write even from this read-only connection, and syncs it at the store's own `synchronous` level.
fn write_copy(db: &Path, partial: &Path) -> Result<(), StoreError> {
    let io_error = |e: io::Error| StoreError::io(partial, e);
    if let Some(dir) = partial.parent() {
        create_dir_private(dir).map_err(io_error)?;
    }
    match fs::remove_file(partial) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_error(e)),
    }
    // Empty at 0600 before the engine writes a page into it (`create_file_private`'s doc); the store's mode after.
    create_file_private(partial).map_err(io_error)?;
    let conn = open_checked(db)?;
    conn.execute("VACUUM INTO ?1", [partial.to_string_lossy().as_ref()])
        .map_err(|e| StoreError::sql(db, e))?;
    drop(conn);
    let permissions = fs::metadata(db).map_err(|e| StoreError::io(db, e))?.permissions();
    fs::set_permissions(partial, permissions).map_err(io_error)?;
    match quick_check(partial)? {
        None => Ok(()),
        Some(findings) => Err(io_error(io::Error::other(format!(
            "the copy failed its own integrity check ({}); it stays under its in-progress name until the next attempt",
            findings.first().map_or("", String::as_str)
        )))),
    }
}
