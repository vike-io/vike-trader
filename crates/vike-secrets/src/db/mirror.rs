//! **A split store's connections: where a venue key's value goes, and the `vike.db` mirror** (row 1.2 of the
//! research-cloud plan; decisions 0054 and 0086, amended 2026-12-10).
//!
//! A split store is `<settings>/rows/settings.db` (every row of the store, with a key's value replaced by
//! [`IN_KEYS`]) and `<settings>/db/keys.db` (those values and their notes, by row id: [`keys_ddl`]). Which value is a
//! key is ONE predicate per table ([`Keyed::in_keys`]): a `credential` row the `NoVenueKeys` scope withholds from the
//! whole map (`crate::db::read`'s `withheld_sql`), a DEPLOYMENT `credential` row (no account, no venue: the
//! project's own keys) that `vike_venues::credential_keys::STORE_KEYS_OUTSIDE_THE_GRID` does not declare
//! non-secret ([`deployment_secret_sql`], decision 0054 as amended 2026-12-26), and a SECRET `venue_setting` field
//! (`vike_venues::venue_fields`). A blank value is no secret and stays in its row. A plain value a store holds from
//! before that amendment moves at the next start (`crate::db::split`'s `move_credential_values`). Everything that
//! knows the split is in this file:
//!
//! * **A read that may hand a key out** ([`open_for_values`]) attaches `keys.db` READ-ONLY and shadows the two
//!   tables with TEMP views that put each value back, so every reader's SQL is the one it was. A handle under
//!   `NoVenueKeys` takes this door once, at its boot, for the deployment names its root declares
//!   (`crate::db::read`'s `read_table_scoped_values`); every other read of it opens `settings.db` alone, where a key's
//!   row holds [`IN_KEYS`]: a presence check counts it present, and a value read passes it over.
//! * **A write** ([`arm_write`]). The writers of a key (`crate::db::upsert`, the venue-setting writer) open with
//!   `keys` and a TEMP trigger moves the value into `keys.db` the moment it lands, leaving [`IN_KEYS`]
//!   (`secure_delete` zeroes the bytes it overwrote). Every other writer gets a trigger that REFUSES a key's value
//!   instead, so none reaches `settings.db` by another door.
//! * **The tables that live in `keys.db` WHOLE** ([`MOVED`], row 1.3): the hub keys, this box's device keys and the
//!   invitations. A reader of them ([`open_for_moved`], and [`open_for_values`] too) attaches `keys.db` READ-ONLY and
//!   shadows each with a TEMP view over `keys`, so its SQL is the one it was; a writer names the table's [`home`].
//!   `crate::db::split` copies them there from `settings.db` (copy, check, nothing deleted). While the mirror ran a
//!   TEMP trigger repeated every change of `keys.<table>` into `settings.db`'s copy (and on into `vike.db`); with it
//!   off, `crate::db::split` writes [`IN_KEYS`] over each copy's secret ([`MOVED_SECRET`]) at every start and keeps
//!   the rows, and nothing writes the copies again.
//! * **The mirror** ([`MIRROR_TO_LEGACY`], the owner's «Б»), ⚠ **OFF since 2026-12-11** (the const's doc): while it
//!   ran and `vike.db` existed beside a split store, every write connection attached it and TEMP triggers repeated
//!   every row change there in the SAME transaction, so a build from before the split, rolled back to, read a current
//!   store and needed no step of its own. All three files were held to `journal_mode = DELETE` (a WAL file is
//!   REFUSED, as `set_write_pragmas` refuses one for the store itself), so SQLite committed them together through its
//!   super-journal. A table a writer created later was mirrored by [`refresh`], which every DDL batch runs through
//!   (`crate::db::run_ddl`). `crate::db::split`'s check against `vike.db` ran at every server start. Now `vike.db`
//!   stays as it was at the switch: nothing here attaches, writes or compares it.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::*;

/// **Whether a split store's writes are repeated into `vike.db`** (the owner's «Б», 2026-12-10), and the ONE switch
/// row 1.3 hangs on: while it holds, the moved tables' copies in `settings.db` stay current too ([`MOVED`]), and
/// `vike_boot`'s fence leaves `<settings>/db` to every daemon that writes the store (a write's journal file is
/// created there).
///
/// ⚠ **OFF since 2026-12-11** (the owner: the mirror goes off before the first outside user). No write attaches
/// `vike.db`, which stays as it was at the switch and is never read, written or compared again; no moved table is
/// copied back; `crate::db::split` writes [`IN_KEYS`] over `settings.db`'s copies of the moved tables' secrets
/// ([`MOVED_SECRET`]) at every start and keeps the rows; the fence keeps `<settings>/db` for the gatewayhub alone. So
/// a build from before the switch no longer starts on a store this one has started on: its start check finds
/// `vike.db` different and refuses.
///
/// shortcut: the `true` half is dead code kept for one cleanup PR. To delete it: the `legacy` attach in
/// `arm_write`, `lay`'s `vike.db` twin and its three trigger sets (`mirror_triggers`, `moved_triggers`, the
/// `keys.db` value triggers), `mirroring` and `crate::symbol_set`'s refusal through it, `crate::db::split`'s
/// `StoreSplit::Verified` branch and `move_secret_tables`'s `mirror_on`, and `vike_boot::fence::rules`'s `mirror`
/// parameter; then this const.
pub const MIRROR_TO_LEGACY: bool = false;

/// **The tables whose WHOLE rows live in `keys.db`** (row 1.3; decision 0288 as amended 2026-12-10): the hub keys,
/// this box's own device keys and the invitations. Each holds a secret a daemon must not reach after its fence
/// closes; `access_key`, the list of PUBLIC keys every hub reads at every handshake, stays in `settings.db`.
pub(crate) const MOVED: [&str; 3] = ["hub_key", "device_key", "access_invite"];

/// Each [`MOVED`] table's secret column: what `settings.db`'s copy of the row stops holding once the mirror is off.
pub(crate) const MOVED_SECRET: [(&str, &str); 3] =
    [("hub_key", "value"), ("device_key", "private_key"), ("access_invite", "auth_secret")];

/// What a `settings.db` row holds in place of a venue key's value that lives in `keys.db`. Not blank, so a
/// presence read (`trim(value) <> ''`) under `NoVenueKeys` still says the key is there; words, so no reader
/// takes it for a key or a file name.
pub const IN_KEYS: &str = "held in keys.db";

/// `PRAGMA user_version` of `keys.db`, its own number: `crate::SCHEMA_VERSION` stays the settings rows'.
pub const KEYS_SCHEMA_VERSION: i64 = 1;

/// The schema name `keys.db` is attached under.
const KEYS: &str = "keys";
/// The schema name `vike.db` is attached under while the mirror runs.
const LEGACY: &str = "legacy";

/// `keys.db`'s tables, created in `schema` (`main` when `keys.db` is the connection's own file).
pub(crate) fn keys_ddl(schema: &str) -> String {
    KEYED
        .iter()
        .map(|k| {
            format!(
                "CREATE TABLE IF NOT EXISTS {schema}.{} ({} INTEGER PRIMARY KEY, value TEXT NOT NULL, notes TEXT) STRICT;",
                k.keys, k.id
            )
        })
        .collect()
}

/// A table whose value may live in `keys.db`, and where.
#[derive(Debug, Clone, Copy)]
pub(super) struct Keyed {
    /// The row's table, in `settings.db`.
    pub(super) table: &'static str,
    /// Its value's table, in `keys.db`.
    pub(super) keys: &'static str,
    /// The value table's row-id column (the row's `id`).
    pub(super) id: &'static str,
}

pub(super) const KEYED: [Keyed; 2] = [
    Keyed { table: "credential", keys: "credential_value", id: "credential_id" },
    Keyed { table: "venue_setting", keys: "venue_setting_value", id: "venue_setting_id" },
];

impl Keyed {
    /// **Whether the row of `schema`'s table whose `id` is `id` keeps its value in `keys.db`**, as SQL — the ONE
    /// predicate the split, the routing, the guard and the move share (decision 0054, amended 2026-12-26). A
    /// `credential` row is the `NoVenueKeys` scope's withheld row in its WHOLE-map form (`read`'s `withheld_sql`:
    /// the archive download's AWS pair included; its exemption is the declared READ's alone), or a DEPLOYMENT row
    /// that is a secret ([`deployment_secret_sql`]); a `venue_setting` row is a field `vike_venues::venue_fields`
    /// declares SECRET.
    pub(super) fn in_keys(self, schema: &str, id: &str) -> String {
        if self.table == "credential" {
            format!(
                "EXISTS (SELECT 1 FROM {schema}.credential AS credential WHERE credential.id = {id} AND ({} OR {}))",
                read::withheld_sql(StoreTable::Credential, crate::CredentialScope::NoVenueKeys),
                deployment_secret_sql()
            )
        } else {
            // Compiled venue ids and field names: no outside text reaches the SQL.
            let pairs: Vec<String> = vike_venues::venue_fields::VENUE_FIELDS
                .iter()
                .filter(|f| f.secret)
                .map(|f| {
                    format!(
                        "(v.name = '{}' AND upper(t.field) = '{}')",
                        f.venue,
                        f.field.store_spelling().to_uppercase()
                    )
                })
                .collect();
            let pairs = if pairs.is_empty() { "0".to_string() } else { pairs.join(" OR ") };
            format!(
                "EXISTS (SELECT 1 FROM {schema}.venue_setting AS t JOIN {schema}.venue v ON v.id = t.venue_id \
                 WHERE t.id = {id} AND ({pairs}))"
            )
        }
    }

    /// `value` is a key's value to move: neither the marker nor blank. `row` is the alias holding the columns.
    pub(super) fn movable(row: &str) -> String {
        format!(
            "{row}.value IS NOT '{IN_KEYS}' AND trim({row}.value, {}) <> ''",
            read::BLANK_PADDING_SQL
        )
    }
}

/// **The write law's deployment half** (decision 0054, amended 2026-12-26: the owner's «these keys are for me as for
/// project owner!!!»): a `credential` row filed against no account and no venue keeps its value in `keys.db` unless
/// `vike_venues::credential_keys::STORE_KEYS_OUTSIDE_THE_GRID` declares its exact name non-secret (third column
/// `false`). Fail closed: a name the table does not know, a leftover nothing reads, is a secret.
fn deployment_secret_sql() -> String {
    let plain: Vec<String> = vike_venues::credential_keys::STORE_KEYS_OUTSIDE_THE_GRID
        .iter()
        .filter(|(_, _, secret)| !secret)
        .map(|(name, ..)| {
            // Compiled names: no outside text reaches the SQL, and none may close the literal.
            assert!(!name.contains('\''), "a store key name holds a quote: {name}");
            format!("'{name}'")
        })
        .collect();
    format!(
        "(credential.account_id IS NULL AND credential.venue_id IS NULL AND credential.name NOT IN ({}))",
        plain.join(", ")
    )
}

/// The settings directory of a split store's `settings.db` at `main`, or `None` (the store before the split).
fn split_dir(main: &Path) -> Option<&Path> {
    crate::store_locator::split_settings_dir_of(main)
}

/// Attach the database at `path` as `name`, refusing one that is not there: a split store missing a file is an
/// ERROR, never an empty answer. The connection was opened without `SQLITE_OPEN_CREATE`, which an attached
/// database shares, so nothing is created either way.
fn attach(conn: &Connection, path: &Path, name: &str) -> Result<(), StoreError> {
    if !database_present(path)? {
        return Err(StoreError::io(
            path,
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "this file of the split settings store is missing (`vike-trader secrets split` names the cure)",
            ),
        ));
    }
    conn.execute(&format!("ATTACH DATABASE ?1 AS {name}"), [path.to_string_lossy().as_ref()])
        .map_err(|e| StoreError::sql(path, e))?;
    Ok(())
}

/// `PRAGMA <schema>.user_version` must be `expected`: the check every opener makes, for an attached file.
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

/// `journal_mode = DELETE` on an attached file, believed only when the engine answers it (`set_write_pragmas`).
fn journal_delete(conn: &Connection, schema: &str, path: &Path) -> Result<(), StoreError> {
    let answered: String = conn
        .query_row(&format!("PRAGMA {schema}.journal_mode = DELETE"), [], |r| r.get(0))
        .map_err(|e| StoreError::sql(path, e))?;
    if answered.eq_ignore_ascii_case("delete") {
        return Ok(());
    }
    Err(StoreError { path: path.to_path_buf(), kind: StoreErrorKind::JournalMode { answered } })
}

/// **Open a store to read rows a venue key's value may be read from** (the `credential` reads of a handle wider
/// than `NoVenueKeys`, and `crate::venue_setting::load_venue_settings`). On a split store `keys.db` is attached
/// READ-ONLY and TEMP views named `credential` and `venue_setting` shadow the tables with each value put back
/// (a missing value row reads blank: absent, the live gate). Any other store opens as [`open_for_read`] does.
pub(crate) fn open_for_values(path: &Path) -> Result<Connection, StoreError> {
    let conn = open_for_read(path)?;
    let Some(dir) = split_dir(path) else { return Ok(conn) };
    attach_keys_for_read(&conn, &crate::store_locator::keys_db_path_in(dir))?;
    let mut views = String::new();
    for k in KEYED {
        let columns = columns(&conn, "main", k.table).map_err(|e| StoreError::sql(path, e))?;
        if columns.is_empty() {
            continue;
        }
        let select: Vec<String> = columns
            .iter()
            .map(|c| match c.name.as_str() {
                "value" => format!(
                    "CASE WHEN r.value IS '{IN_KEYS}' THEN coalesce(k.value, '') ELSE r.value END AS value"
                ),
                "notes" => {
                    format!("CASE WHEN r.value IS '{IN_KEYS}' THEN k.notes ELSE r.notes END AS notes")
                }
                other => format!("r.{} AS {}", quote(other), quote(other)),
            })
            .collect();
        let _ = write!(
            views,
            "CREATE TEMP VIEW {table} AS SELECT {} FROM main.{table} r LEFT JOIN {KEYS}.{} k ON k.{} = r.id;",
            select.join(", "),
            k.keys,
            k.id,
            table = k.table,
        );
    }
    conn.execute_batch(&views).map_err(|e| StoreError::sql(path, e))?;
    lay_moved_views(&conn).map_err(|e| StoreError::sql(path, e))?;
    Ok(conn)
}

/// **A keyed row's value as a reader would answer it**, on a writer's connection: `value` itself, or, when it is the
/// [`IN_KEYS`] marker, the value `keys.db` holds for the row `id` of `table` (attached as the writers of a key attach
/// it). `None` when `keys.db` holds no value for the row: never the marker.
///
/// # Errors
/// The engine's, reading `keys.db`: a store that exists and cannot be read is an error, never "no value".
pub(crate) fn held_value(
    conn: &Connection,
    table: &str,
    id: i64,
    value: String,
) -> rusqlite::Result<Option<String>> {
    if value != IN_KEYS {
        return Ok(Some(value));
    }
    let Some(k) = KEYED.iter().find(|k| k.table == table) else { return Ok(None) };
    conn.query_row(&format!("SELECT value FROM {KEYS}.{} WHERE {} = ?1", k.keys, k.id), [id], |r| {
        r.get(0)
    })
    .optional()
}

/// **Open a store to read a [`MOVED`] table** (a hub key, a device key, an invitation): on a split store `keys.db`
/// attached READ-ONLY and each moved table it holds shadowed by a TEMP view over it ([`lay_moved_views`]), and no
/// venue key's value put back. Any other store opens as [`open_for_read`] does. A process reads its own keys this
/// way BEFORE its fence closes (`vike_boot`), and never again.
pub(crate) fn open_for_moved(path: &Path) -> Result<Connection, StoreError> {
    let conn = open_for_read(path)?;
    let Some(dir) = split_dir(path) else { return Ok(conn) };
    attach_keys_for_read(&conn, &crate::store_locator::keys_db_path_in(dir))?;
    lay_moved_views(&conn).map_err(|e| StoreError::sql(path, e))?;
    Ok(conn)
}

/// **`keys.db` attached to a READ-ONLY connection, at its version**, with the one recovery [`open_for_read`] makes
/// for the main file: a key writer killed inside a commit leaves `keys.db-journal`, which this connection may not
/// replay, so [`replay_hot_journal`] replays it (SQLite takes it as hot only while no writer holds `keys.db`) and
/// the attach is checked again. Every other refusal stands, and so does this one for a process that may not write.
fn attach_keys_for_read(conn: &Connection, keys: &Path) -> Result<(), StoreError> {
    let attach_checked = || -> Result<(), StoreError> {
        if !attached(conn).map_err(|e| StoreError::sql(keys, e))?.contains(KEYS) {
            attach(conn, keys, KEYS)?;
        }
        check_version(conn, KEYS, keys, KEYS_SCHEMA_VERSION)
    };
    match attach_checked() {
        Err(StoreError { kind: StoreErrorKind::ReadOnlyRollback, .. }) => {
            replay_hot_journal(keys);
            attach_checked()
        }
        checked => checked,
    }
}

/// A TEMP view named like each [`MOVED`] table `keys.db` holds, over `keys.<table>` with its `rowid`, so an
/// unqualified read finds the rows there and not `settings.db`'s copy (TEMP is searched first).
fn lay_moved_views(conn: &Connection) -> rusqlite::Result<()> {
    let mut views = String::new();
    for table in MOVED {
        if has_table(conn, KEYS, table)? {
            let _ = write!(
                views,
                "CREATE TEMP VIEW {table} AS SELECT rowid AS rowid, * FROM {KEYS}.{table};"
            );
        }
    }
    conn.execute_batch(&views)
}

/// Whether `schema` (attached on `conn`, or not: then `false`) holds the table `table`.
pub(crate) fn has_table(conn: &Connection, schema: &str, table: &str) -> rusqlite::Result<bool> {
    if schema != "main" && !attached(conn)?.contains(schema) {
        return Ok(false);
    }
    conn.query_row(
        &format!(
            "SELECT count(*) > 0 FROM {schema}.sqlite_master WHERE type = 'table' AND name = ?1"
        ),
        [table],
        |r| r.get(0),
    )
}

/// **Where a [`MOVED`] table lives on a write connection**: `keys` when `keys.db` is attached and holds it, or holds
/// it not while `settings.db` does not either (a store born split creates it there); `main` otherwise (a store
/// before the split, or one split before row 1.3 that `crate::db::split` has not moved yet).
pub(crate) fn home(conn: &Connection, table: &str) -> rusqlite::Result<&'static str> {
    let keys = attached(conn)?.contains(KEYS);
    Ok(if keys && (has_table(conn, KEYS, table)? || !has_table(conn, "main", table)?) {
        KEYS
    } else {
        "main"
    })
}

/// **The FILE the store at `db` keeps its `hub_key` table in**, by [`home`]: `keys.db` on a split store whose
/// `keys.db` holds it (born split, or moved by `crate::db::split`), else `db` itself (before the split, or split
/// before the table moved). For a sentence or a change-journal record naming where hub keys are; reads the schema
/// only, never a row. `db` is a store [`crate::store_locator::db_path_in`] answered and that exists.
///
/// # Errors
/// The store's [`StoreError`] when it, or a split store's `keys.db`, will not open.
pub fn hub_key_file_of(db: &Path) -> Result<PathBuf, StoreError> {
    let Some(dir) = split_dir(db) else { return Ok(db.to_path_buf()) };
    let conn = open_for_moved(db)?;
    let home = home(&conn, "hub_key").map_err(|e| StoreError::sql(db, e))?;
    Ok(if home == KEYS { crate::store_locator::keys_db_path_in(dir) } else { db.to_path_buf() })
}

/// **Arm a write connection on a split store** (any other store: nothing): `secure_delete`, `vike.db` attached
/// while [`MIRROR_TO_LEGACY`] holds and the file is there, then the triggers ([`lay`]: on this connection the
/// one that REFUSES a key's value). An attached file is refused unless it is `journal_mode = DELETE` and at its
/// schema version, as the store itself is.
pub(crate) fn arm_write(conn: &Connection, main: &Path) -> Result<(), StoreError> {
    let Some(dir) = split_dir(main) else { return Ok(()) };
    conn.execute_batch("PRAGMA main.secure_delete = ON;").map_err(|e| StoreError::sql(main, e))?;
    let legacy = crate::store_locator::legacy_db_path_in(dir);
    if MIRROR_TO_LEGACY && database_present(&legacy)? {
        attach(conn, &legacy, LEGACY)?;
        journal_delete(conn, LEGACY, &legacy)?;
        check_version(conn, LEGACY, &legacy, SCHEMA_VERSION)?;
        // Decision 0274's one schema change, made on the mirror as on the store (`open_carried`).
        conn.execute_batch("DROP INDEX IF EXISTS legacy.account_one_account_per_book;")
            .map_err(|e| StoreError::sql(&legacy, e))?;
    }
    lay(conn).map_err(|e| StoreError::sql(main, e))
}

/// **Arm an armed write connection for a key's value** (the writers of a key): `keys.db` attached and checked like
/// `vike.db`, the refusing triggers dropped and the MOVING ones laid in their place ([`lay`]). Any other store:
/// nothing.
pub(crate) fn arm_keys(conn: &Connection, main: &Path) -> Result<(), StoreError> {
    let Some(dir) = split_dir(main) else { return Ok(()) };
    let path = crate::store_locator::keys_db_path_in(dir);
    attach(conn, &path, KEYS)?;
    journal_delete(conn, KEYS, &path)?;
    check_version(conn, KEYS, &path, KEYS_SCHEMA_VERSION)?;
    let mut drop = String::new();
    for k in KEYED {
        let _ = write!(
            drop,
            "DROP TRIGGER IF EXISTS temp.keys_ins_{t}; DROP TRIGGER IF EXISTS temp.keys_upd_{t};",
            t = k.table
        );
    }
    conn.execute_batch(&drop).map_err(|e| StoreError::sql(main, e))?;
    lay(conn).map_err(|e| StoreError::sql(main, e))
}

/// **After a DDL batch**: the triggers (and, while the mirror runs, the `vike.db` twin) of every table the batch
/// created. A connection with nothing attached (a store before the split) does nothing here.
pub(crate) fn refresh(conn: &Connection) -> rusqlite::Result<()> {
    if attached(conn)?.is_empty() { Ok(()) } else { lay(conn) }
}

/// **Whether `conn`'s writes are repeated into `vike.db`** (it is attached): a writer whose table there keeps an older
/// key refuses up front what that key would refuse (`crate::symbol_set`'s module doc).
pub(crate) fn mirroring(conn: &Connection) -> rusqlite::Result<bool> {
    Ok(attached(conn)?.contains(LEGACY))
}

/// The attached schemas of this file's two kinds that are present on `conn`.
fn attached(conn: &Connection) -> rusqlite::Result<BTreeSet<String>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_database_list")?;
    let names = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut found = BTreeSet::new();
    for name in names {
        let name = name?;
        if name == KEYS || name == LEGACY {
            found.insert(name);
        }
    }
    Ok(found)
}

/// One column of a table, as `PRAGMA table_info` answers it.
#[derive(Debug, Clone)]
pub(super) struct Column {
    pub(super) name: String,
    declared: String,
    pk: i64,
}

impl Column {
    /// The column's declared type, as `PRAGMA table_info` answers it (`TEXT`, `BLOB`, `INTEGER`, …).
    pub(super) fn declared_type(&self) -> &str {
        &self.declared
    }
}

/// `schema`'s columns of `table`, in order (empty: no such table).
pub(super) fn columns(
    conn: &Connection,
    schema: &str,
    table: &str,
) -> rusqlite::Result<Vec<Column>> {
    let mut stmt = conn.prepare(&format!("PRAGMA {schema}.table_info({})", quote(table)))?;
    let rows =
        stmt.query_map([], |r| Ok(Column { name: r.get(1)?, declared: r.get(2)?, pk: r.get(5)? }))?;
    rows.collect()
}

/// Whether a table's `rowid` is its own `INTEGER PRIMARY KEY` column (so naming `rowid` beside it names it twice).
pub(super) fn rowid_is_a_column(columns: &[Column]) -> bool {
    let mut keys = columns.iter().filter(|c| c.pk > 0);
    matches!((keys.next(), keys.next()), (Some(c), None) if c.declared.eq_ignore_ascii_case("INTEGER"))
}

/// The user tables of `schema`, in creation order.
pub(super) fn tables(conn: &Connection, schema: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT name FROM {schema}.sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY rowid"
    ))?;
    let names = stmt.query_map([], |r| r.get::<_, String>(0))?;
    names.collect()
}

/// An identifier, double-quoted.
pub(super) fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// **Lay every trigger this connection lacks.** Names are per table and kind, so a second call adds only what a
/// DDL batch created since the first.
fn lay(conn: &Connection) -> rusqlite::Result<()> {
    let attached = attached(conn)?;
    let keys = attached.contains(KEYS);
    let legacy = attached.contains(LEGACY);
    let mut have: BTreeSet<String> = BTreeSet::new();
    {
        let mut stmt =
            conn.prepare("SELECT name FROM temp.sqlite_master WHERE type = 'trigger'")?;
        for name in stmt.query_map([], |r| r.get::<_, String>(0))? {
            have.insert(name?);
        }
    }
    let legacy_tables: BTreeSet<String> =
        if legacy { tables(conn, LEGACY)?.into_iter().collect() } else { BTreeSet::new() };
    let mut sql = String::new();
    for table in tables(conn, "main")? {
        if let Some(k) = KEYED.iter().find(|k| k.table == table)
            && !have.contains(&format!("keys_ins_{table}"))
        {
            sql.push_str(&key_triggers(*k, keys));
        }
        if legacy && !have.contains(&format!("mirror_ins_{table}")) {
            if !legacy_tables.contains(&table) {
                create_twin(conn, LEGACY, &table)?;
            }
            sql.push_str(&mirror_triggers(conn, &table)?);
        }
    }
    // A moved table's copy in `settings.db` follows `keys.db` while the mirror runs (and its own trigger above
    // carries the change on into `vike.db`), so a build from before row 1.3, rolled back to, reads current rows. A
    // store with no `vike.db` (born split) has nothing to roll back to the mirror serves: no copy is made there.
    if keys && legacy {
        for table in MOVED {
            if !have.contains(&format!("mirror_moved_ins_{table}"))
                && has_table(conn, KEYS, table)?
                && has_table(conn, "main", table)?
            {
                sql.push_str(&moved_triggers(conn, table)?);
            }
        }
    }
    if keys && legacy {
        for k in KEYED {
            if !have.contains(&format!("mirror_keys_ins_{}", k.keys)) {
                for (event, kind) in [("INSERT", "ins"), ("UPDATE", "upd")] {
                    let _ = write!(
                        sql,
                        "CREATE TEMP TRIGGER mirror_keys_{kind}_{keys} AFTER {event} ON {keys} BEGIN \
                         UPDATE {LEGACY}.{table} SET value = NEW.value, notes = NEW.notes WHERE id = NEW.{id}; END;",
                        keys = k.keys,
                        table = k.table,
                        id = k.id,
                    );
                }
            }
        }
    }
    conn.execute_batch(&sql)
}

/// The two triggers on a keyed table: with `keys.db` attached they MOVE a key's value there; without it they
/// REFUSE the write (`RAISE(ABORT)` undoes the statement).
fn key_triggers(k: Keyed, keys: bool) -> String {
    let table = k.table;
    let in_keys = k.in_keys("main", "NEW.id");
    let insert_when = format!("{} AND {in_keys}", Keyed::movable("NEW"));
    let update_when = format!(
        "({} OR NEW.value IS '{IN_KEYS}' AND NEW.notes IS NOT NULL) AND {in_keys}",
        Keyed::movable("NEW")
    );
    if !keys {
        let refuse = format!(
            "SELECT RAISE(ABORT, 'a venue key is written only into keys.db, by the writer of {table} that attaches it');"
        );
        return format!(
            "CREATE TEMP TRIGGER keys_ins_{table} AFTER INSERT ON {table} WHEN {insert_when} BEGIN {refuse} END;\
             CREATE TEMP TRIGGER keys_upd_{table} AFTER UPDATE OF value, notes ON {table} WHEN {update_when} BEGIN {refuse} END;"
        );
    }
    let (values, id) = (k.keys, k.id);
    let keep = format!(
        "CASE WHEN NEW.value IS '{IN_KEYS}' THEN (SELECT value FROM {KEYS}.{values} WHERE {id} = NEW.id) ELSE NEW.value END"
    );
    let marker =
        format!("UPDATE main.{table} SET value = '{IN_KEYS}', notes = NULL WHERE id = NEW.id;");
    format!(
        "CREATE TEMP TRIGGER keys_ins_{table} AFTER INSERT ON {table} WHEN {insert_when} BEGIN \
           INSERT OR REPLACE INTO {KEYS}.{values} ({id}, value, notes) VALUES (NEW.id, NEW.value, NEW.notes); {marker} END;\
         CREATE TEMP TRIGGER keys_upd_{table} AFTER UPDATE OF value, notes ON {table} WHEN {update_when} BEGIN \
           INSERT OR REPLACE INTO {KEYS}.{values} ({id}, value, notes) VALUES (NEW.id, {keep}, NEW.notes); {marker} END;\
         CREATE TEMP TRIGGER keys_clr_{table} AFTER UPDATE OF value ON {table} \
           WHEN OLD.value IS '{IN_KEYS}' AND NEW.value IS NOT '{IN_KEYS}' AND NOT ({}) BEGIN \
           DELETE FROM {KEYS}.{values} WHERE {id} = NEW.id; END;",
        Keyed::movable("NEW")
    )
}

/// The twin, in the attached `into`, of `settings.db`'s table `table`, empty, from the store's own statement:
/// `vike.db`'s of a table the store created after the split, and `keys.db`'s of a [`MOVED`] table
/// (`crate::db::split`).
pub(super) fn create_twin(conn: &Connection, into: &str, table: &str) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare(
        "SELECT type, sql FROM main.sqlite_master WHERE tbl_name = ?1 AND sql IS NOT NULL \
         AND type IN ('table', 'index') ORDER BY type = 'index', rowid",
    )?;
    let objects: Vec<(String, String)> = stmt
        .query_map([table], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (kind, sql) in objects {
        // `sqlite_master.sql` is normalised: `CREATE TABLE <name>`, `CREATE [UNIQUE] INDEX <name> ON …`, with no
        // schema and no `IF NOT EXISTS`, so the schema goes in front of the object's own name.
        let anchor = if kind == "table" { "TABLE " } else { "INDEX " };
        if let Some(at) = sql.find(anchor) {
            let cut = at + anchor.len();
            conn.execute_batch(&format!("{}{into}.{}", &sql[..cut], &sql[cut..]))?;
        }
    }
    Ok(())
}

/// The three triggers that repeat a [`MOVED`] table's row changes from `keys.db` into `settings.db`'s copy, over
/// the columns both have, matched by `rowid` (the move kept it). `settings.db`'s own mirror triggers carry each
/// change on into `vike.db`.
fn moved_triggers(conn: &Connection, table: &str) -> rusqlite::Result<String> {
    let main: BTreeSet<String> =
        columns(conn, "main", table)?.into_iter().map(|c| c.name).collect();
    let ours = columns(conn, KEYS, table)?;
    let shared: Vec<String> =
        ours.iter().filter(|c| main.contains(&c.name)).map(|c| quote(&c.name)).collect();
    let mut names: Vec<String> = Vec::new();
    let mut values: Vec<String> = Vec::new();
    if !rowid_is_a_column(&ours) {
        names.push("rowid".into());
        values.push("NEW.rowid".into());
    }
    for q in &shared {
        names.push(q.clone());
        values.push(format!("NEW.{q}"));
    }
    let sets: Vec<String> = shared.iter().map(|q| format!("{q} = NEW.{q}")).collect();
    Ok(format!(
        "CREATE TEMP TRIGGER mirror_moved_ins_{table} AFTER INSERT ON {KEYS}.{table} BEGIN \
         INSERT INTO main.{table} ({}) VALUES ({}); END;\
         CREATE TEMP TRIGGER mirror_moved_upd_{table} AFTER UPDATE ON {KEYS}.{table} BEGIN \
         UPDATE main.{table} SET {} WHERE rowid = OLD.rowid; END;\
         CREATE TEMP TRIGGER mirror_moved_del_{table} AFTER DELETE ON {KEYS}.{table} BEGIN \
         DELETE FROM main.{table} WHERE rowid = OLD.rowid; END;",
        names.join(", "),
        values.join(", "),
        sets.join(", "),
    ))
}

/// The three triggers that repeat a table's row changes in `vike.db`, over the columns both files have (a
/// column a later build added is one an older build does not read). A row is matched by `rowid`, which the split
/// kept; a key's value is never copied from a row holding [`IN_KEYS`] (the `keys.db` triggers carry it).
fn mirror_triggers(conn: &Connection, table: &str) -> rusqlite::Result<String> {
    let legacy: BTreeSet<String> =
        columns(conn, LEGACY, table)?.into_iter().map(|c| c.name).collect();
    let main = columns(conn, "main", table)?;
    let shared: Vec<&Column> = main.iter().filter(|c| legacy.contains(&c.name)).collect();
    let keyed = KEYED.iter().any(|k| k.table == table);
    let with_rowid = !rowid_is_a_column(&main);
    let mut names: Vec<String> = Vec::new();
    let mut values: Vec<String> = Vec::new();
    if with_rowid {
        names.push("rowid".into());
        values.push("NEW.rowid".into());
    }
    let mut sets: Vec<String> = Vec::new();
    for c in &shared {
        let q = quote(&c.name);
        names.push(q.clone());
        values.push(format!("NEW.{q}"));
        if keyed && (c.name == "value" || c.name == "notes") {
            sets.push(format!(
                "{q} = CASE WHEN NEW.value IS '{IN_KEYS}' THEN {q} ELSE NEW.{q} END"
            ));
        } else {
            sets.push(format!("{q} = NEW.{q}"));
        }
    }
    let t = quote(table);
    let tag = table.replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "_");
    let mut sql = format!(
        "CREATE TEMP TRIGGER mirror_ins_{tag} AFTER INSERT ON {t} BEGIN \
         INSERT INTO {LEGACY}.{t} ({}) VALUES ({}); END;",
        names.join(", "),
        values.join(", ")
    );
    if !sets.is_empty() {
        let _ = write!(
            sql,
            "CREATE TEMP TRIGGER mirror_upd_{tag} AFTER UPDATE ON {t} BEGIN \
             UPDATE {LEGACY}.{t} SET {} WHERE rowid = OLD.rowid; END;",
            sets.join(", ")
        );
    }
    let _ = write!(
        sql,
        "CREATE TEMP TRIGGER mirror_del_{tag} AFTER DELETE ON {t} BEGIN \
         DELETE FROM {LEGACY}.{t} WHERE rowid = OLD.rowid; END;"
    );
    Ok(sql)
}
