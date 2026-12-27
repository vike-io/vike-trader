//! **Splitting a store, and the check every server start makes** (row 1.2 of the research-cloud plan; decisions
//! 0054 and 0086, amended 2026-12-10). `vike-trader secrets split` is the one caller, run by the server start
//! (`deploy/docker/entrypoint.sh`'s `start_server`, the host's unit included), by `deploy/docker/vikectl` on a
//! deploy's probe copy and by `scripts/vike_tradehub_windows.ps1` before a daemon starts.
//!
//! * ⚠ **`vike.db` is READ-ONLY to everything here, by flag** (`SQLITE_OPEN_READ_ONLY`, or an ATTACH of its
//!   `mode=ro` URI, [`attach_read_only`]): the split and the check cannot write it even by a bug. Only the
//!   mirror's write connections (`crate::db::mirror`) wrote it, and none of them is opened here; with the mirror
//!   off (`mirror::MIRROR_TO_LEGACY`, since 2026-12-11) nothing writes it after the split.
//! * **No split store yet, `vike.db` there** (and no nightly copy of a split store, below): the store is COPIED, never
//!   moved. One read transaction on
//!   `vike.db` (its snapshot: no commit lands mid-copy) builds `rows/settings.db.split-partial` (every table,
//!   index and row with its `rowid`, `sqlite_sequence`, the version stamp; a venue key's value, and the secret column
//!   of each row 1.3 table (`mirror::MOVED_SECRET`: a hub key, a device's private key, an invitation's secret),
//!   written as `crate::IN_KEYS` from the start, so the file in `rows/` never held one) and `db/keys.db.split-partial`
//!   (those values, and row 1.3's tables whole, [`copy_into_keys`]). Then [`verify`], then the renames: `keys.db`
//!   first, `settings.db` last, so `settings.db` appearing is the split. `vike.db` is only read.
//! * **A split store**: row 1.3's move of the secret tables into `keys.db` ([`move_secret_tables`]), then, in the same
//!   transaction, the move of each plain `credential` value the write law (`mirror::Keyed::in_keys`) claims, the
//!   project's own keys first among them (decision 0054 as amended 2026-12-26, [`move_credential_values`]: copy,
//!   check, then `crate::IN_KEYS` over the plain value, no row deleted; the start names what moved,
//!   [`StoreSplit::AlreadySplitMoved`]), and with the mirror off nothing else: `vike.db`, where one is left, stays as
//!   it was at the switch and is not compared (it differs from the first write after). While the mirror ran, a split store with `vike.db` beside it got
//!   [`verify`] (counts and a digest per table) every time, and a difference REFUSED, named the table and repaired
//!   nothing.
//! * **Interrupted**: a killed split leaves only `*.split-partial` files, which the next run removes under the lock,
//!   once it has read their trace (below), and before any refusal after it (they are this function's own names, as the
//!   nightly copy's in-progress name is `crate::db::backup`'s: a copy in progress, never the store); one an older build
//!   wrote holds row 1.3's secrets in plain text, in a folder a builder's fence reads.
//! * **A first split killed between its two renames**, known by its own trace: `rows/settings.db.split-partial` beside
//!   `keys.db` and `vike.db`, no `settings.db`. A store that lost `settings.db` after a finished split never has that
//!   partial (it became `settings.db`), so the trace cannot be a lost store's. Split AGAIN from `vike.db` under the
//!   lock and checked, with two guards on top: no nightly copy of a split store in `settings/db/backups/`, and
//!   `keys.db` kept only when it is exactly what this run built (stamp, tables, columns, rows, AUTOINCREMENT marks);
//!   a difference is `StoreErrorKind::SplitKeysLeftover` and neither file is touched.
//! * ⚠ **`keys.db` without `settings.db`, in any other case: REFUSED** (`StoreErrorKind::SettingsDbMissing`, naming
//!   `settings/db/backups/` as the cure), by the probe every opener asks (`crate::database_present`). That is a split
//!   store that LOST its `settings.db`, and `vike.db` stopped at the switch: a split rebuilt from it passed the key
//!   check whenever no key had rotated since, and silently rolled every setting, account (`active`, `tier`) and
//!   `policy.*` row back to 2026-12-11; and no nightly copy proves no row younger than `vike.db` (a box with no
//!   gateway hub, a copy that failed, a write before the first copy). No store file is touched. A first install (no
//!   file at all) is still `NoStore`.
//! * ⚠ **Neither split file, and a nightly copy of a SPLIT store in `settings/db/backups/`: REFUSED**, `vike.db` there
//!   or not (`StoreErrorKind::SplitStoreLost`, naming the copy and the per-file restore), by the same probe of
//!   `vike.db`, so every reader, writer and `crate::create_store` refuses it too; here before the lock, so the run
//!   creates and removes nothing (and once more under it, for a pair lost meanwhile). A nightly copy carries the layout's own file name (`settings.db.<day>`,
//!   `keys.db.<day>`; a store before the split is copied as `vike.db.<day>`), so one is proof this store was split and
//!   lost BOTH files (a botched restore, a pair moved aside): splitting the frozen `vike.db` again is the same
//!   rollback, and an EMPTY store made in its place would be copied each night until the good copies aged out. A store
//!   before the split (its copies all `vike.db.<day>`) splits as ever, and a box with no `backups/` (a fresh one, a
//!   deploy's probe copy) is untouched. ⚠ The limit: a box that lost both files before its first nightly copy, or lost
//!   its copies too, holds no such proof and is split again. The split leaves no marker of its own (it would be a new
//!   file in `settings/db`, written at every start to cover a store split before it).
//!
//! * **Every outcome with a `settings.db`** then makes the write-open's schema changes on it alone (`carry`, nothing
//!   attached): `symbol_set`'s one rebuild for per-user names (decision 0117's amendment of 2026-12-10,
//!   `crate::symbol_set`'s module doc) and `access_key`'s one rebuild so its `CHECK` takes `backtester` (the amendment
//!   of 2026-12-11, `crate::access`'s `rebuild_for_backtester`), each skipped once made. A rebuild that does not verify
//!   refuses the start.
//!
//! One `split.lock` in `<settings>/db` (an OS advisory lock, `crate::db`'s siblings in `vike-boot` use the same
//! idiom) keeps two starts from splitting at once.

use std::hash::{Hash, Hasher};

use rusqlite::types::ValueRef;

use super::mirror::{self, Column, KEYED, Keyed, columns, quote, rowid_is_a_column, tables};
use super::open::{BUSY_TIMEOUT, create_dir_private, create_file_private};
use super::*;

/// The in-progress name of a file being built, beside the file it becomes.
const PARTIAL: &str = "split-partial";
/// The advisory lock file in `<settings>/db`.
const LOCK: &str = "split.lock";

/// What [`split_store_in`] found and did. Each table is `(name, rows)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreSplit {
    /// No settings store here at all.
    NoStore,
    /// A split store with nothing to compare it with: born split (no `vike.db`), or split before with the mirror
    /// off, its `vike.db` left as it was at the switch.
    AlreadySplit,
    /// [`StoreSplit::AlreadySplit`], at a start that moved plain `credential` values into `keys.db` (decision 0054's
    /// amendment of 2026-12-26, `move_credential_values`): the moved rows' NAMES, distinct and sorted, never a value.
    AlreadySplitMoved(Vec<String>),
    /// Split before; `vike.db` holds the same rows (only while the mirror runs).
    Verified(Vec<(String, i64)>),
    /// Split now, and checked.
    Split(Vec<(String, i64)>),
}

impl std::fmt::Display for StoreSplit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sum = |t: &[(String, i64)]| (t.len(), t.iter().map(|(_, n)| n).sum::<i64>());
        match self {
            StoreSplit::NoStore => f.write_str("no settings store here: nothing to split"),
            StoreSplit::AlreadySplit => f.write_str(
                "the settings store is split (settings.db and keys.db); no vike.db is kept in step with it, so \
                 there is nothing to check",
            ),
            StoreSplit::AlreadySplitMoved(names) => write!(
                f,
                "moved {} credential value(s) into keys.db: {}",
                names.len(),
                names.join(", ")
            ),
            StoreSplit::Verified(t) => {
                let (tables, rows) = sum(t);
                write!(
                    f,
                    "the settings store is split, and vike.db holds the same rows ({tables} tables, {rows} rows checked)"
                )
            }
            StoreSplit::Split(t) => {
                let (tables, rows) = sum(t);
                write!(
                    f,
                    "the settings store was split into rows/settings.db and db/keys.db ({tables} tables, {rows} rows \
                     copied and checked); vike.db stays as it was, and no write reaches it again"
                )
            }
        }
    }
}

/// **Split the store in `settings_dir`, or check a split one** (the module doc). Never writes `vike.db`.
///
/// # Errors
/// A file that will not open or is at another schema, a difference between the split store and `vike.db`
/// (naming the table), a `keys.db` with no `settings.db` beside it (`StoreErrorKind::SettingsDbMissing`; one a first
/// split left between its renames, its partial beside it, that differs from this run's, `SplitKeysLeftover`), neither split
/// file beside a nightly copy of one (`StoreErrorKind::SplitStoreLost`), or an I/O failure. On every error a store
/// that was not split stays unsplit and nothing of this run is left behind.
pub fn split_store_in(settings_dir: &Path) -> Result<StoreSplit, StoreError> {
    let main = crate::store_locator::split_db_path_in(settings_dir);
    let keys = crate::store_locator::keys_db_path_in(settings_dir);
    let legacy = crate::store_locator::legacy_db_path_in(settings_dir);
    // `settings.db` by a bare stat here: a lost one (`database_present`'s refusal) is judged after the lock, once a
    // split another start runs between its two renames is done. A lost PAIR is refused here, by the probe of
    // `vike.db` (`StoreErrorKind::SplitStoreLost`), before the lock: nothing is created or removed.
    let unseen = |path: &Path| matches!(std::fs::metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
    if unseen(&main) && !database_present(&legacy)? && !database_present(&keys)? {
        return Ok(StoreSplit::NoStore);
    }
    let db_dir = settings_dir.join(crate::store_locator::DB_DIR);
    create_dir_private(&db_dir).map_err(|e| StoreError::io(&db_dir, e))?;
    let lock_path = db_dir.join(LOCK);
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| StoreError::io(&lock_path, e))?;
    lock.lock().map_err(|e| StoreError::io(&lock_path, e))?;
    let main_part = partial(&main);
    let keys_part = partial(&keys);
    // A first split killed between its two renames, by its own trace: `rows/settings.db.split-partial` beside
    // `keys.db`, `vike.db` and no `settings.db`. A store that lost `settings.db` after a finished split has no such
    // partial (it became `settings.db`), and its rows may be newer than `vike.db`: that stays `SettingsDbMissing`.
    // Guards on top: no nightly copy of a split store, and (below) a `keys.db` that is exactly what this run builds.
    // Asked before the partials go.
    let between_renames = std::fs::metadata(&main_part).is_ok_and(|m| m.is_file())
        && unseen(&main)
        && database_present(&keys)?
        && database_present(&legacy)?
        && super::backup::newest_split_copy(settings_dir)?.is_none();
    // A killed split's partial files go next, before any refusal below (the module doc's "Interrupted"). Each is a copy
    // in progress, never the store: a store is only ever one of them renamed after its check, so this deletes no store.
    remove_partial(&main_part)?;
    remove_partial(&keys_part)?;

    if !between_renames && database_present(&main)? {
        if !mirror::MIRROR_TO_LEGACY || !database_present(&legacy)? {
            if !database_present(&keys)? {
                return Err(StoreError::io(
                    &keys,
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "settings.db is here and its keys.db is not: every venue key of this store is in that file",
                    ),
                ));
            }
            let moved = move_secret_tables(&main, &keys, None, mirror::MIRROR_TO_LEGACY)?;
            carry(&main)?;
            return Ok(if moved.is_empty() {
                StoreSplit::AlreadySplit
            } else {
                StoreSplit::AlreadySplitMoved(moved)
            });
        }
        // Row 1.3's move first (nothing on a store that made it), so the check below covers what it copied.
        move_secret_tables(&main, &keys, Some(&legacy), true)?;
        let checked = verify(&main, &keys, &legacy)?;
        carry(&main)?;
        return Ok(StoreSplit::Verified(checked));
    }
    // Asked again under the lock: a lost pair (`SplitStoreLost`) or a `vike.db` gone since the first probe.
    if !database_present(&legacy)? {
        return Ok(StoreSplit::NoStore);
    }

    // The store must be one this build reads before it is copied: opened READ-ONLY by flag (a killed writer's journal
    // is refused, never replayed here: any reader of the store before the split replays it).
    let looked = Connection::open_with_flags(
        &legacy,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| StoreError::sql(&legacy, e))?;
    check_version(&looked, "main", &legacy, SCHEMA_VERSION)?;
    drop(looked);
    if let Some(rows) = main.parent() {
        create_dir_private(rows).map_err(|e| StoreError::io(rows, e))?;
    }
    let built = build(&legacy, &main_part, &keys_part)
        .and_then(|()| verify(&main_part, &keys_part, &legacy));
    let checked = match built {
        Ok(checked) => checked,
        Err(e) => {
            let _ = std::fs::remove_file(&main_part);
            let _ = std::fs::remove_file(&keys_part);
            return Err(e);
        }
    };
    if between_renames {
        // Kept only when it holds exactly what this run built: anything else may be newer than `vike.db`.
        if !same_keys(&keys, &keys_part).unwrap_or(false) {
            let _ = std::fs::remove_file(&main_part);
            let _ = std::fs::remove_file(&keys_part);
            return Err(StoreError { path: keys, kind: StoreErrorKind::SplitKeysLeftover });
        }
        std::fs::remove_file(&keys_part).map_err(|e| StoreError::io(&keys_part, e))?;
    } else {
        std::fs::rename(&keys_part, &keys).map_err(|e| StoreError::io(&keys, e))?;
    }
    std::fs::rename(&main_part, &main).map_err(|e| StoreError::io(&main, e))?;
    move_secret_tables(&main, &keys, Some(&legacy), mirror::MIRROR_TO_LEGACY)?;
    carry(&main)?;
    Ok(StoreSplit::Split(checked))
}

/// The write-open's schema changes on `settings.db` alone, nothing attached (`crate::db`'s `open_carried`: decision
/// 0274's index drop and `symbol_set`'s per-user rebuild), so a rebuild that does not verify refuses the start.
fn carry(main: &Path) -> Result<(), StoreError> {
    super::open::open_carried(main, BUSY_TIMEOUT).map(drop)
}

/// **Row 1.3's move: the [`mirror::MOVED`] tables into `keys.db`, COPIED** (decision 0288 as amended 2026-12-10).
/// Each table `settings.db` holds and `keys.db` does not is created in `keys.db` from `settings.db`'s own statement
/// and filled with its rows, `rowid` and AUTOINCREMENT mark kept; a secret access table neither holds is created
/// empty there (a store born split). Then the check, before the commit: each moved table's rows, by count and digest,
/// the same in `keys.db`, in `settings.db` and in `vike.db` (`legacy`, when there). ONE transaction on the two (three)
/// files; a difference rolls it back and refuses, naming the table. Nothing is deleted: `settings.db` keeps its copy,
/// which the mirror keeps current (`crate::db::mirror`'s `moved_triggers`) while `mirror_on`; once the mirror stops
/// (`mirror_on` false), each copy's secret column is overwritten with `crate::IN_KEYS` (`secure_delete` on) and every
/// row kept. A store that made the move already does nothing but that last step, which is idempotent. Then, in the
/// same transaction, the `credential` values the write law now claims ([`move_credential_values`]); answers their
/// NAMES, distinct and sorted (empty: none moved).
fn move_secret_tables(
    main: &Path,
    keys: &Path,
    legacy: Option<&Path>,
    mirror_on: bool,
) -> Result<Vec<String>, StoreError> {
    let conn = Connection::open_with_flags(
        main,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| StoreError::sql(main, e))?;
    conn.busy_timeout(BUSY_TIMEOUT).map_err(|e| StoreError::sql(main, e))?;
    conn.execute("ATTACH DATABASE ?1 AS keys", [keys.to_string_lossy().as_ref()])
        .map_err(|e| StoreError::sql(keys, e))?;
    check_version(&conn, "keys", keys, mirror::KEYS_SCHEMA_VERSION)?;
    if let Some(legacy) = legacy {
        attach_read_only(&conn, legacy, "legacy")?;
        check_version(&conn, "legacy", legacy, SCHEMA_VERSION)?;
    }
    let sql = |e| StoreError::sql(main, e);
    conn.execute_batch("PRAGMA main.secure_delete = ON; BEGIN IMMEDIATE;").map_err(sql)?;
    let moved = move_into_keys(&conn).and_then(|moved| {
        if let Some(differs) = moved_differs(&conn, &moved, legacy.is_some())? {
            return Ok(Err(differs));
        }
        if !mirror_on {
            forget_moved_copies(&conn)?;
        }
        move_credential_values(&conn)
    });
    match moved {
        Ok(Ok(names)) => conn.execute_batch("COMMIT;").map_err(sql).map(|()| names),
        Ok(Err((table, why))) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(StoreError {
                path: main.to_path_buf(),
                kind: StoreErrorKind::SplitDiverged { table, why },
            })
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(sql(e))
        }
    }
}

/// The copy half of [`move_secret_tables`]: the tables it created in `keys.db`, in [`mirror::MOVED`]'s order.
fn move_into_keys(conn: &Connection) -> rusqlite::Result<Vec<&'static str>> {
    let mut moved = Vec::new();
    for table in mirror::MOVED {
        if mirror::has_table(conn, "keys", table)? {
            continue;
        }
        if !mirror::has_table(conn, "main", table)? {
            // A store born split: a secret access table neither file holds yet is born in `keys.db`.
            if crate::access::SECRET_TABLES.contains(&table) {
                conn.execute_batch(&crate::access::secret_ddl_in(table, "keys"))?;
            }
            continue;
        }
        copy_into_keys(conn, "main", table)?;
        moved.push(table);
    }
    Ok(moved)
}

/// **One [`mirror::MOVED`] table into `keys.db` whole, from `schema`** (`main`: row 1.3's move on a split store;
/// `legacy`: the split's [`copy`] from `vike.db`): created from `settings.db`'s own statement, indexes included (so
/// `main` must hold the table), every row with its `rowid`, and its AUTOINCREMENT mark.
fn copy_into_keys(conn: &Connection, schema: &str, table: &str) -> rusqlite::Result<()> {
    mirror::create_twin(conn, "keys", table)?;
    let cols = columns(conn, schema, table)?;
    let mut names: Vec<String> = cols.iter().map(|c| quote(&c.name)).collect();
    if !rowid_is_a_column(&cols) {
        names.insert(0, "rowid".to_string());
    }
    let names = names.join(", ");
    conn.execute_batch(&format!(
        "INSERT INTO keys.{table} ({names}) SELECT {names} FROM {schema}.{table} ORDER BY rowid;"
    ))?;
    if mirror::has_table(conn, "keys", "sqlite_sequence")?
        && sequence(conn, schema)?.contains_key(table)
    {
        conn.execute("DELETE FROM keys.sqlite_sequence WHERE name = ?1", [table])?;
        conn.execute(
            &format!(
                "INSERT INTO keys.sqlite_sequence (name, seq) \
                 SELECT name, seq FROM {schema}.sqlite_sequence WHERE name = ?1"
            ),
            [table],
        )?;
    }
    Ok(())
}

/// The secret column of a [`mirror::MOVED`] table ([`mirror::MOVED_SECRET`]), `None` for any other table.
fn moved_secret(table: &str) -> Option<&'static str> {
    mirror::MOVED_SECRET.iter().find(|(t, _)| *t == table).map(|(_, column)| *column)
}

/// What `settings.db`'s copy of a moved row holds in its secret column: `crate::IN_KEYS`, as a BLOB in a BLOB column
/// (a STRICT table takes no text there).
fn moved_marker(column: Option<&Column>) -> String {
    if column.is_some_and(|c| c.declared_type().eq_ignore_ascii_case("BLOB")) {
        format!("CAST('{}' AS BLOB)", crate::IN_KEYS)
    } else {
        format!("'{}'", crate::IN_KEYS)
    }
}

/// The check half of [`move_secret_tables`]: `None` when every table it copied holds the same rows in `keys.db` as in
/// `settings.db` (and `vike.db`, `with_legacy`), else the first table that differs and how.
fn moved_differs(
    conn: &Connection,
    moved: &[&'static str],
    with_legacy: bool,
) -> rusqlite::Result<Option<(String, String)>> {
    for table in moved {
        let (rows, ours) = moved_digest(conn, "keys", table)?;
        let mut theirs = vec![("settings.db", moved_digest(conn, "main", table)?)];
        if with_legacy && mirror::has_table(conn, "legacy", table)? {
            theirs.push(("vike.db", moved_digest(conn, "legacy", table)?));
        }
        for (file, (their_rows, digest)) in theirs {
            if (their_rows, digest) != (rows, ours) {
                return Ok(Some((
                    (*table).to_string(),
                    format!(
                        "keys.db holds {rows} rows, {file} {their_rows}, or the same count by count, not by content"
                    ),
                )));
            }
        }
    }
    Ok(None)
}

/// `(rows, digest)` of a moved table in `schema`, over its `rowid` and `keys.db`'s columns, in `rowid` order.
fn moved_digest(conn: &Connection, schema: &str, table: &str) -> rusqlite::Result<(i64, u64)> {
    let cols: Vec<String> = columns(conn, "keys", table)?.iter().map(|c| quote(&c.name)).collect();
    digest(conn, &format!("SELECT rowid, {} FROM {schema}.{table} ORDER BY rowid", cols.join(", ")))
}

/// Once the mirror has stopped: every row of `settings.db`'s copy of a moved table that `keys.db` holds keeps its row
/// and loses its secret, overwritten with `crate::IN_KEYS` (a BLOB column takes its bytes). Idempotent.
fn forget_moved_copies(conn: &Connection) -> rusqlite::Result<()> {
    for (table, column) in mirror::MOVED_SECRET {
        if !(mirror::has_table(conn, "keys", table)? && mirror::has_table(conn, "main", table)?) {
            continue;
        }
        let cols = columns(conn, "main", table)?;
        let marker = moved_marker(cols.iter().find(|c| c.name == column));
        conn.execute_batch(&format!(
            "UPDATE main.{table} SET {column} = {marker} \
             WHERE {column} IS NOT {marker} AND rowid IN (SELECT rowid FROM keys.{table});"
        ))?;
    }
    Ok(())
}

/// **The move of law 3: each plain `credential` value the write law claims, into `keys.db`** (decision 0054, amended
/// 2026-12-26), inside [`move_secret_tables`]'s transaction. The rows are those [`Keyed::movable`] and
/// [`Keyed::in_keys`] pick: live, superseded and retired alike (a retired row keeps its value). COPIED by row id
/// (`INSERT OR REPLACE`: the plain value is what every reader answers today, so a stale `keys.db` row an older build's
/// rotation left loses to it), CHECKED ([`credential_values_differ`]), and only then overwritten in `settings.db` with
/// `crate::IN_KEYS`, notes NULL (`secure_delete` is on). No row is deleted. Idempotent: a moved row holds the marker,
/// so it is no longer movable. A value never becomes a Rust value: SQL moves it, the check hashes borrowed views.
///
/// Answers the moved rows' NAMES, distinct and sorted, or (the inner `Err`) the check's `(table, why)` refusal.
fn move_credential_values(
    conn: &Connection,
) -> rusqlite::Result<Result<Vec<String>, (String, String)>> {
    let Some(k) = KEYED.iter().find(|k| k.table == "credential") else { return Ok(Ok(Vec::new())) };
    if !(mirror::has_table(conn, "main", k.table)? && mirror::has_table(conn, "keys", k.keys)?) {
        return Ok(Ok(Vec::new()));
    }
    let moved: Vec<(i64, String)> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT r.id, r.name FROM main.credential r WHERE {} AND {} ORDER BY r.id",
            Keyed::movable("r"),
            k.in_keys("main", "r.id")
        ))?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    };
    if moved.is_empty() {
        return Ok(Ok(Vec::new()));
    }
    let ids: Vec<i64> = moved.iter().map(|(id, _)| *id).collect();
    let list = id_list(&ids);
    conn.execute_batch(&format!(
        "INSERT OR REPLACE INTO keys.credential_value (credential_id, value, notes) \
         SELECT r.id, r.value, r.notes FROM main.credential r WHERE r.id IN ({list});"
    ))?;
    if let Some(differs) = credential_values_differ(conn, &ids)? {
        return Ok(Err(differs));
    }
    conn.execute_batch(&format!(
        "UPDATE main.credential SET value = '{}', notes = NULL WHERE id IN ({list});",
        crate::IN_KEYS
    ))?;
    let mut names: Vec<String> = moved.into_iter().map(|(_, name)| name).collect();
    names.sort();
    names.dedup();
    Ok(Ok(names))
}

/// The check half of [`move_credential_values`], before anything is overwritten: `None` when `keys.db` holds, for the
/// rows `ids`, the same `(id, value, notes)` as `settings.db` (count and digest), else `credential` and how they
/// differ, naming no value.
pub(super) fn credential_values_differ(
    conn: &Connection,
    ids: &[i64],
) -> rusqlite::Result<Option<(String, String)>> {
    let list = id_list(ids);
    let (rows, ours) = digest(
        conn,
        &format!("SELECT id, value, notes FROM main.credential WHERE id IN ({list}) ORDER BY id"),
    )?;
    let (kept, theirs) = digest(
        conn,
        &format!(
            "SELECT credential_id, value, notes FROM keys.credential_value \
             WHERE credential_id IN ({list}) ORDER BY credential_id"
        ),
    )?;
    Ok(((rows, ours) != (kept, theirs)).then(|| {
        (
            "credential".to_string(),
            format!(
                "settings.db holds {rows} value(s) to move, keys.db {kept} after the copy, or the same count by count, \
                 not by content"
            ),
        )
    }))
}

/// Row ids as an SQL list (`1, 2, 3`): integers, so no outside text reaches the SQL.
fn id_list(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")
}

/// [`move_secret_tables`] for a store [`crate::create_store`] has just made: its moved tables born in `keys.db`.
pub(super) fn move_for_new_store(main: &Path) -> Result<(), StoreError> {
    let Some(dir) = crate::store_locator::split_settings_dir_of(main) else { return Ok(()) };
    move_secret_tables(
        main,
        &crate::store_locator::keys_db_path_in(dir),
        None,
        mirror::MIRROR_TO_LEGACY,
    )
    .map(drop)
}

/// `<file>.split-partial`.
fn partial(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_os_string();
    name.push(format!(".{PARTIAL}"));
    PathBuf::from(name)
}

/// Remove a partial file a killed split left (absent: nothing to do).
fn remove_partial(path: &Path) -> Result<(), StoreError> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(StoreError::io(path, e)),
        _ => Ok(()),
    }
}

/// A read-only connection on `main` with `keys` and `legacy` attached, each READ-ONLY by its own URI too
/// ([`attach_read_only`]), every file at its version.
fn open_three(main: &Path, keys: &Path, legacy: &Path) -> Result<Connection, StoreError> {
    let conn = Connection::open_with_flags(
        main,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| StoreError::sql(main, e))?;
    conn.busy_timeout(BUSY_TIMEOUT).map_err(|e| StoreError::sql(main, e))?;
    for (path, name, version) in
        [(keys, "keys", mirror::KEYS_SCHEMA_VERSION), (legacy, "legacy", SCHEMA_VERSION)]
    {
        attach_read_only(&conn, path, name)?;
        check_version(&conn, name, path, version)?;
    }
    Ok(conn)
}

/// `PRAGMA <schema>.user_version` must be `expected`.
fn check_version(
    conn: &Connection,
    schema: &str,
    path: &Path,
    expected: i64,
) -> Result<(), StoreError> {
    let found: i64 = conn
        .query_row(&format!("PRAGMA {schema}.user_version"), [], |r| r.get(0))
        .map_err(|e| StoreError::sql(path, e))?;
    if found == expected {
        return Ok(());
    }
    Err(StoreError {
        path: path.to_path_buf(),
        kind: StoreErrorKind::SchemaVersion { found, expected },
    })
}

/// **Attach `path` as `name` READ-ONLY** (`mode=ro`), whatever the connection's own flags: the split and its check
/// can then not write `vike.db` even by a bug (the connection must carry `SQLITE_OPEN_URI`). A file that is not there
/// is refused by the engine, never created.
fn attach_read_only(conn: &Connection, path: &Path, name: &str) -> Result<(), StoreError> {
    conn.execute(&format!("ATTACH DATABASE ?1 AS {name}"), [read_only_uri(path)])
        .map_err(|e| StoreError::sql(path, e))?;
    Ok(())
}

/// The SQLite URI of `path`, read-only: `file:/abs/path?mode=ro`, or `file:///C:/abs/path?mode=ro` for a Windows
/// path (its separators turned to `/`); `%`, `?`, `#` and a space are percent-escaped so the path reads as itself.
pub(super) fn read_only_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut uri = String::from(if text.starts_with('/') { "file:" } else { "file:///" });
    for c in text.chars() {
        match c {
            '%' => uri.push_str("%25"),
            '?' => uri.push_str("%3f"),
            '#' => uri.push_str("%23"),
            ' ' => uri.push_str("%20"),
            c => uri.push(c),
        }
    }
    uri.push_str("?mode=ro");
    uri
}

/// **The check**: every table of the split store (its key values put back from `keys.db`) and of `vike.db`,
/// the same set, the same row count and the same digest over every row in `rowid` order (the columns both
/// files have), `vike.db`'s AUTOINCREMENT marks never ahead; and no key's value left in `settings.db`. ONE read transaction, so the
/// three files are one snapshot. The digest is `std`'s keyed hash, compared inside this process and never
/// printed. Answers each table's rows.
pub(super) fn verify(
    main: &Path,
    keys: &Path,
    legacy: &Path,
) -> Result<Vec<(String, i64)>, StoreError> {
    let conn = open_three(main, keys, legacy)?;
    let sql = |e| StoreError::sql(main, e);
    let differ = |table: &str, why: String| StoreError {
        path: main.to_path_buf(),
        kind: StoreErrorKind::SplitDiverged { table: table.to_string(), why },
    };
    let tx = conn.unchecked_transaction().map_err(sql)?;
    let here = tables(&tx, "main").map_err(sql)?;
    let there = tables(&tx, "legacy").map_err(sql)?;
    if let Some(only) = here
        .iter()
        .find(|t| !there.contains(*t))
        .or_else(|| there.iter().find(|t| !here.contains(*t)))
    {
        return Err(differ(only, "it is in one file only".to_string()));
    }
    let mut checked = Vec::with_capacity(there.len());
    for table in &there {
        let theirs = columns(&tx, "legacy", table).map_err(sql)?;
        let ours = columns(&tx, "main", table).map_err(sql)?;
        let shared: Vec<&Column> =
            theirs.iter().filter(|c| ours.iter().any(|o| o.name == c.name)).collect();
        let keyed = KEYED.iter().find(|k| k.table == table);
        let moved_back = match moved_secret(table) {
            Some(secret) if mirror::has_table(&tx, "keys", table).map_err(sql)? => Some(secret),
            _ => None,
        };
        let ours_select: Vec<String> = shared
            .iter()
            .map(|c| match moved_back {
                Some(secret) if c.name == secret => {
                    moved_column(table, secret, ours.iter().find(|o| o.name == secret))
                }
                _ => ours_column(keyed, &c.name),
            })
            .collect();
        let theirs_select: Vec<String> = shared.iter().map(|c| quote(&c.name)).collect();
        let t = quote(table);
        let (here_rows, here_digest) = digest(
            &tx,
            &format!("SELECT rowid, {} FROM main.{t} r ORDER BY rowid", ours_select.join(", ")),
        )
        .map_err(sql)?;
        let (there_rows, there_digest) = digest(
            &tx,
            &format!("SELECT rowid, {} FROM legacy.{t} ORDER BY rowid", theirs_select.join(", ")),
        )
        .map_err(sql)?;
        if here_rows != there_rows {
            return Err(differ(table, format!("{here_rows} rows here, {there_rows} in vike.db")));
        }
        if here_digest != there_digest {
            return Err(differ(
                table,
                format!("the same {here_rows} rows by count, not by content"),
            ));
        }
        checked.push((table.clone(), here_rows));
    }
    // The AUTOINCREMENT marks: `vike.db`'s may lag (an `INSERT OR IGNORE` that inserts nothing moves the store's mark
    // and fires no trigger, so it spends an id no row holds), never lead: a mark ahead of the store's is an id an
    // older build gave out after the split.
    let marks = sequence(&tx, "main").map_err(sql)?;
    for (name, seq) in sequence(&tx, "legacy").map_err(sql)? {
        if marks.get(&name).is_none_or(|ours| *ours < seq) {
            return Err(differ(
                "sqlite_sequence",
                format!("vike.db's AUTOINCREMENT mark of `{name}` is ahead"),
            ));
        }
    }
    for k in KEYED {
        if !here.iter().any(|t| t == k.table) {
            continue;
        }
        let left: i64 = tx
            .query_row(
                &format!(
                    "SELECT count(*) FROM main.{} r WHERE {} AND {}",
                    k.table,
                    Keyed::movable("r"),
                    k.in_keys("main", "r.id")
                ),
                [],
                |r| r.get(0),
            )
            .map_err(sql)?;
        if left > 0 {
            return Err(differ(
                k.table,
                format!("settings.db holds {left} venue key value(s) that belong in keys.db"),
            ));
        }
    }
    // Row 1.3's tables live in `keys.db` whole: their rows there are the ones `vike.db` holds.
    for table in mirror::MOVED {
        if !(mirror::has_table(&tx, "keys", table).map_err(sql)?
            && mirror::has_table(&tx, "legacy", table).map_err(sql)?)
        {
            continue;
        }
        let ours = moved_digest(&tx, "keys", table).map_err(sql)?;
        let theirs = moved_digest(&tx, "legacy", table).map_err(sql)?;
        if ours != theirs {
            return Err(differ(
                table,
                format!(
                    "keys.db holds {} rows, vike.db {}, or the same count by count, not by content",
                    ours.0, theirs.0
                ),
            ));
        }
    }
    Ok(checked)
}

/// `schema`'s AUTOINCREMENT marks by table (none: no such table yet).
fn sequence(conn: &Connection, schema: &str) -> rusqlite::Result<BTreeMap<String, i64>> {
    let present: i64 = conn.query_row(
        &format!("SELECT count(*) FROM {schema}.sqlite_master WHERE name = 'sqlite_sequence'"),
        [],
        |r| r.get(0),
    )?;
    if present == 0 {
        return Ok(BTreeMap::new());
    }
    let mut stmt = conn.prepare(&format!("SELECT name, seq FROM {schema}.sqlite_sequence"))?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    rows.collect()
}

/// One column of the split store's side of [`verify`]: a keyed table's `value` and `notes` come back from
/// `keys.db` where the row holds the marker (a missing value row reads blank, as a reader sees it).
fn ours_column(keyed: Option<&Keyed>, name: &str) -> String {
    match (keyed, name) {
        (Some(k), "value" | "notes") => format!(
            "CASE WHEN r.value IS '{in_keys}' THEN {fallback}(SELECT k.{name} FROM keys.{} k WHERE k.{} = r.id){close} \
             ELSE r.{name} END",
            k.keys,
            k.id,
            in_keys = crate::IN_KEYS,
            fallback = if name == "value" { "coalesce(" } else { "" },
            close = if name == "value" { ", '')" } else { "" },
        ),
        _ => format!("r.{}", quote(name)),
    }
}

/// A moved table's secret column on the split store's side of [`verify`]: `keys.db`'s value of the row (by `rowid`)
/// where `settings.db`'s copy holds the marker, which [`copy`] writes there from the start.
fn moved_column(table: &str, secret: &str, column: Option<&Column>) -> String {
    let c = quote(secret);
    format!(
        "CASE WHEN r.{c} IS {} THEN (SELECT k.{c} FROM keys.{} k WHERE k.rowid = r.rowid) ELSE r.{c} END",
        moved_marker(column),
        quote(table)
    )
}

/// `(rows, digest)` of a query's rows, every column hashed with its storage class.
fn digest(conn: &Connection, sql: &str) -> rusqlite::Result<(i64, u64)> {
    let mut stmt = conn.prepare(sql)?;
    let width = stmt.column_count();
    let mut rows = stmt.query([])?;
    let mut hasher = std::hash::DefaultHasher::new();
    let mut count = 0_i64;
    while let Some(row) = rows.next()? {
        count += 1;
        for i in 0..width {
            match row.get_ref(i)? {
                ValueRef::Null => 0_u8.hash(&mut hasher),
                ValueRef::Integer(v) => (1_u8, v).hash(&mut hasher),
                ValueRef::Real(v) => (2_u8, v.to_bits()).hash(&mut hasher),
                ValueRef::Text(v) => (3_u8, v).hash(&mut hasher),
                ValueRef::Blob(v) => (4_u8, v).hash(&mut hasher),
            }
        }
    }
    Ok((count, hasher.finish()))
}

/// **Build the two partial files from `vike.db`** in ONE transaction (see the module doc).
pub(super) fn build(legacy: &Path, main: &Path, keys: &Path) -> Result<(), StoreError> {
    for path in [main, keys] {
        if create_file_private(path).map_err(|e| StoreError::io(path, e))?.is_none() {
            return Err(StoreError::io(
                path,
                std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "a split is built into a NEW file",
                ),
            ));
        }
    }
    let conn = Connection::open_with_flags(
        main,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| StoreError::sql(main, e))?;
    conn.busy_timeout(BUSY_TIMEOUT).map_err(|e| StoreError::sql(main, e))?;
    // `vike.db` READ-ONLY by its URI, though this connection writes the two partial files.
    attach_read_only(&conn, legacy, "legacy")?;
    conn.execute("ATTACH DATABASE ?1 AS keys", [keys.to_string_lossy().as_ref()])
        .map_err(|e| StoreError::sql(keys, e))?;
    copy(&conn).map_err(|e| StoreError::sql(legacy, e))
}

/// The copy itself, inside one transaction (a `vike.db` read lock for its whole length).
fn copy(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(&mirror::keys_ddl("keys"))?;
    let objects: Vec<(String, String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT type, name, sql FROM legacy.sqlite_master \
             WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY rowid",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?
    };
    // Tables first (unqualified, so into `main`), then their rows, then the indexes, triggers and views.
    for (_, _, sql) in objects.iter().filter(|(kind, ..)| kind == "table") {
        tx.execute_batch(sql)?;
    }
    for (_, table, _) in objects.iter().filter(|(kind, ..)| kind == "table") {
        let cols = columns(&tx, "legacy", table)?;
        let keyed = KEYED.iter().find(|k| k.table == table);
        let mut names = Vec::new();
        let mut exprs = Vec::new();
        if !rowid_is_a_column(&cols) {
            names.push("rowid".to_string());
            exprs.push("r.rowid".to_string());
        }
        for c in &cols {
            names.push(quote(&c.name));
            exprs.push(match (keyed, c.name.as_str()) {
                (Some(k), "value") => format!(
                    "CASE WHEN {} AND {} THEN '{}' ELSE r.value END",
                    Keyed::movable("r"),
                    k.in_keys("legacy", "r.id"),
                    crate::IN_KEYS
                ),
                (Some(k), "notes") => format!(
                    "CASE WHEN {} AND {} THEN NULL ELSE r.notes END",
                    Keyed::movable("r"),
                    k.in_keys("legacy", "r.id")
                ),
                // Row 1.3's secret, which `copy_into_keys` below puts in `keys.db`: never a byte of it in `rows/`.
                _ if moved_secret(table) == Some(c.name.as_str()) => moved_marker(Some(c)),
                _ => format!("r.{}", quote(&c.name)),
            });
        }
        let t = quote(table);
        tx.execute_batch(&format!(
            "INSERT INTO main.{t} ({}) SELECT {} FROM legacy.{t} r;",
            names.join(", "),
            exprs.join(", ")
        ))?;
        if let Some(k) = keyed {
            tx.execute_batch(&format!(
                "INSERT INTO keys.{} ({}, value, notes) SELECT r.id, r.value, r.notes FROM legacy.{t} r WHERE {} AND {};",
                k.keys,
                k.id,
                Keyed::movable("r"),
                k.in_keys("legacy", "r.id")
            ))?;
        }
    }
    for (_, _, sql) in objects.iter().filter(|(kind, ..)| kind != "table") {
        tx.execute_batch(sql)?;
    }
    // Row 1.3 inside the copy, once `main` holds each table's indexes: the moved tables go to `keys.db` whole, so
    // `move_secret_tables` finds them there and `forget_moved_copies` has nothing to overwrite (and journal) in `rows/`.
    for table in mirror::MOVED {
        if mirror::has_table(&tx, "legacy", table)? {
            copy_into_keys(&tx, "legacy", table)?;
        }
    }
    let has_sequence: i64 = tx.query_row(
        "SELECT count(*) FROM legacy.sqlite_master WHERE name = 'sqlite_sequence'",
        [],
        |r| r.get(0),
    )?;
    if has_sequence > 0 {
        tx.execute_batch(
            "DELETE FROM main.sqlite_sequence; \
             INSERT INTO main.sqlite_sequence (name, seq) SELECT name, seq FROM legacy.sqlite_sequence;",
        )?;
    }
    tx.execute_batch(&format!(
        "PRAGMA main.user_version = {SCHEMA_VERSION}; PRAGMA keys.user_version = {};",
        mirror::KEYS_SCHEMA_VERSION
    ))?;
    tx.commit()
}

/// Whether two `keys.db` files are the same store (the leftover of a split killed between its renames, and what this
/// run built from the same `vike.db`): the same stamp, tables, columns, rows by `rowid` and AUTOINCREMENT marks.
fn same_keys(found: &Path, built: &Path) -> rusqlite::Result<bool> {
    let conn = Connection::open_with_flags(
        found,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.execute("ATTACH DATABASE ?1 AS built", [built.to_string_lossy().as_ref()])?;
    let version =
        |s: &str| conn.query_row(&format!("PRAGMA {s}.user_version"), [], |r| r.get::<_, i64>(0));
    let sorted = |s: &str| -> rusqlite::Result<Vec<String>> {
        let mut t = tables(&conn, s)?;
        t.sort();
        Ok(t)
    };
    let found_tables = sorted("main")?;
    if version("main")? != version("built")?
        || found_tables != sorted("built")?
        || sequence(&conn, "main")? != sequence(&conn, "built")?
    {
        return Ok(false);
    }
    for table in &found_tables {
        let names = |s: &str| -> rusqlite::Result<Vec<String>> {
            Ok(columns(&conn, s, table)?.iter().map(|c| quote(&c.name)).collect())
        };
        let cols = names("main")?;
        if cols != names("built")? {
            return Ok(false);
        }
        let select = |s: &str| {
            format!("SELECT rowid, {} FROM {s}.{} ORDER BY rowid", cols.join(", "), quote(table))
        };
        if digest(&conn, &select("main"))? != digest(&conn, &select("built"))? {
            return Ok(false);
        }
    }
    Ok(true)
}
