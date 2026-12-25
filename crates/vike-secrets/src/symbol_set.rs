//! **`symbol_set`: the users' named symbol lists, one row per owner and name.**
//!
//! The desktop's Data Manager "DataSets" — a name, the symbols, and the provider, interval and benchmark the set
//! defaults to — saved through the data daemon's `SetSymbolSet` / `DeleteSymbolSet` verbs and read by its
//! `SymbolSets` verb (`crates/vike-datahub/src/server/symbol_sets.rs`). The owner's ruling of 2026-11-12: they live in
//! the one `vike.db` on the server, and the desktop's old `storage/datasets.json` is read by nothing. The table
//! starts EMPTY; nothing imports that file (`docs/decisions/0117-there-are-no-migrations.md`).
//!
//! # Whose list (row 3.8 of the research-cloud plan)
//!
//! `user_id` is the person a list belongs to: [`LOCAL_USER_ID`] for the install's own (every list of a single-person
//! install, and on a server with site users the SHARED lists every person reads), a site user's id otherwise. A person
//! reads the shared lists and their own, their own hiding a shared one of the same name ([`read_symbol_set_rows`]),
//! and writes only their own: a save is keyed by owner and name, and a delete removes the asker's row alone.
//!
//! # Names are per user: the one rebuild (decision 0117's amendment, the owner's word of 2026-12-10)
//!
//! The table is keyed `UNIQUE (user_id, name)`, so two persons may each hold a list called `Majors`. A store born
//! before that carried `UNIQUE (name)`, which no `ALTER` drops, so a split store's `settings.db` is REBUILT once, by
//! `rebuild_for_per_user_names` at its write-open (`crate::db`'s `open_for_write`) and at every start
//! (`crate::split_store_in`), before the `vike.db` mirror is attached: SQLite's documented procedure in ONE
//! transaction — create the new table, copy every row (a store without `user_id` gives each [`LOCAL_USER_ID`],
//! shared, which it is), verify both counts and every row both ways, drop the old table, rename the new one, and carry
//! the AUTOINCREMENT mark (never rewound: an id once given out stays spent). A table already keyed so is skipped, so
//! the rebuild runs once. A copy that does not verify is rolled back and refused
//! ([`StoreErrorKind::RebuildDiverged`]): the start stops and nothing is repaired. No other table is touched, and
//! nothing references this one.
//!
//! ⚠ **A `vike.db` is never rebuilt**: neither the one a split left beside its store nor a store before the split, whose
//! table keeps `UNIQUE (name)` (a build from before this row, rolled back to, writes it as it always did). Where the
//! key is still `name` (a store before the split), and wherever the mirror repeats a write into a `vike.db`
//! (`crate::db::mirror`'s `MIRROR_TO_LEGACY`, off since 2026-12-11), a name is ONE list for everyone: a save of a name
//! another owner holds would fail there, so it is refused before anything is written
//! ([`SymbolSetSaved::NameTaken`]). With the mirror off, two persons may hold one name on every split store. A store
//! before the split gains the owner column through
//! one `ALTER TABLE … ADD COLUMN` on its next symbol-list write, every row reading [`LOCAL_USER_ID`]'s; a reader
//! meeting a store no writer has carried reads every row so. On a split store the column is `settings.db`'s alone.
//!
//! # What this module may write
//!
//! * **One UPSERT or one DELETE of ONE row, by owner and name, and nothing else.** No other table, no other row; the
//!   schema changes are the rebuild and the column's `ALTER` above.
//! * **A bounded number of rows per owner** ([`SYMBOL_SETS_PER_USER_MAX`] lists, [`SYMBOL_SET_SYMBOLS_PER_USER_MAX`]
//!   symbols across them), counted inside the save's own `IMMEDIATE` transaction, so two writers cannot both pass:
//!   a site user saves lists remotely, and this database also holds the credentials and the access list. A save over a
//!   list the owner holds is never refused by the count, nor one that does not grow its list by the total.
//! * **A store that does not exist is refused, never created** ([`StoreErrorKind::NoSettingsDatabase`]).
//! * **No version stamp and no change-journal record**, `crate::strategy_code`'s argument: the table is in
//!   [`crate::DDL`], the seal counts `setting` alone, and a symbol list is not a credential, an account or a
//!   setting.

use std::path::Path;

use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use vike_paths::state_path::LOCAL_USER_ID;

use crate::db::{
    StoreError, StoreErrorKind, database_present, mirroring, open_for_read, open_for_write,
};
use crate::settings::has_column;
use crate::store_locator::db_path_in;

/// The owner column.
const USER_ID: &str = "user_id";
/// Its `ALTER` for a store before the split: [`crate::DDL`]'s declaration character for character, the default
/// [`LOCAL_USER_ID`].
const ADD_USER_ID: &str =
    "ALTER TABLE main.symbol_set ADD COLUMN user_id TEXT NOT NULL DEFAULT 'local';";
/// Every column but the owner, as both shapes name them.
const COLUMNS: &str = "id, name, symbols, provider, interval, benchmark, user";

/// The most lists one owner may hold (the module doc's "What this module may write").
pub const SYMBOL_SETS_PER_USER_MAX: usize = 100;
/// The most symbols one owner's lists may hold together (the module doc's "What this module may write").
pub const SYMBOL_SET_SYMBOLS_PER_USER_MAX: usize = 20_000;

/// What [`write_symbol_set_row`] did: only [`SymbolSetSaved::Written`] wrote anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolSetSaved {
    /// The owner's row of that name was added or replaced.
    Written,
    /// The name is another owner's list where a name is one list for everyone (the module doc).
    NameTaken,
    /// A NEW name for an owner already holding [`SYMBOL_SETS_PER_USER_MAX`] lists.
    ListsFull,
    /// The save grows its list and the owner's lists would then hold `total` symbols, more than
    /// [`SYMBOL_SET_SYMBOLS_PER_USER_MAX`].
    SymbolsFull {
        /// The symbols the owner's lists would hold after the save.
        total: usize,
    },
}

/// One saved list, as the table holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolSetRow {
    /// The list's name, its address among its owner's lists.
    pub name: String,
    /// The symbols, in the user's order.
    pub symbols: Vec<String>,
    /// The data provider the list defaults to (`Auto`, `binance`, ...).
    pub provider: String,
    /// The bar interval the list defaults to.
    pub interval: String,
    /// The benchmark symbol, or empty.
    pub benchmark: String,
    /// `true` for a list a user made, `false` for a built-in one a user saved over.
    pub user: bool,
    /// Whose list: [`LOCAL_USER_ID`] for the install's own, shared with every person; a site user's id otherwise.
    pub user_id: String,
}

/// Whether `symbol_set` is keyed `(user_id, name)`: born so, or rebuilt. `false` for a table keyed by `name` alone and
/// for none.
fn per_user_key(conn: &Connection) -> rusqlite::Result<bool> {
    let mut list = conn
        .prepare("SELECT name FROM pragma_index_list('symbol_set', 'main') WHERE \"unique\" = 1")?;
    let unique: Vec<String> = list.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut info = conn.prepare("SELECT name FROM pragma_index_info(?1, 'main') ORDER BY seqno")?;
    for index in unique {
        let columns: Vec<String> =
            info.query_map([&index], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        if columns == ["user_id", "name"] {
            return Ok(true);
        }
    }
    Ok(false)
}

/// **Rebuild `symbol_set` keyed `(user_id, name)`** (the module doc): `Ok(true)` when it ran, `Ok(false)` for a table
/// already keyed so, or none. `conn` is a write connection on a split store's `settings.db` with nothing attached
/// (`crate::db`'s `open_carried`, its one caller).
///
/// # Errors
/// [`StoreErrorKind::RebuildDiverged`] for a copy that does not verify, or the engine's refusal; either way the
/// transaction is rolled back and the table is as it was.
pub(crate) fn rebuild_for_per_user_names(
    conn: &Connection,
    path: &Path,
) -> Result<bool, StoreError> {
    let sql = |e| StoreError::sql(path, e);
    let present = |c: &Connection| -> rusqlite::Result<bool> {
        c.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type = 'table' AND name = 'symbol_set')",
            [],
            |r| r.get(0),
        )
    };
    if !present(conn).map_err(sql)? || per_user_key(conn).map_err(sql)? {
        return Ok(false);
    }
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(sql)?;
    // Another process may have rebuilt it between the look and the lock.
    if per_user_key(&tx).map_err(sql)? {
        return Ok(false);
    }
    // The new table is the DDL's own declaration under another name (the rebuild test pins that it is found: were it
    // not, the copy below would fail on the missing table and nothing would change).
    let ddl = crate::schema::DDL;
    let declared = ddl
        .find("CREATE TABLE IF NOT EXISTS symbol_set (")
        .and_then(|at| {
            ddl[at..].find(") STRICT;").map(|len| &ddl[at..at + len + ") STRICT;".len()])
        })
        .unwrap_or_default()
        .replacen("symbol_set (", "symbol_set_rebuilt (", 1);
    // A store without the owner column holds the install's lists alone. `LOCAL_USER_ID` is a compiled word.
    let owner = if has_column(&tx, "symbol_set", USER_ID).map_err(sql)? {
        USER_ID.to_string()
    } else {
        format!("'{LOCAL_USER_ID}'")
    };
    let mark: Option<i64> = tx
        .query_row("SELECT max(seq) FROM sqlite_sequence WHERE name = 'symbol_set'", [], |r| {
            r.get(0)
        })
        .map_err(sql)?;
    tx.execute_batch(&format!(
        "{declared} INSERT INTO symbol_set_rebuilt ({COLUMNS}, user_id) \
         SELECT {COLUMNS}, {owner} FROM symbol_set ORDER BY id;"
    ))
    .map_err(sql)?;
    let (before, copied, differing): (i64, i64, i64) = tx
        .query_row(
            &format!(
                "SELECT (SELECT count(*) FROM symbol_set), (SELECT count(*) FROM symbol_set_rebuilt), \
                 (SELECT count(*) FROM (SELECT {COLUMNS}, {owner} FROM symbol_set \
                   EXCEPT SELECT {COLUMNS}, user_id FROM symbol_set_rebuilt)) + \
                 (SELECT count(*) FROM (SELECT {COLUMNS}, user_id FROM symbol_set_rebuilt \
                   EXCEPT SELECT {COLUMNS}, {owner} FROM symbol_set))"
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(sql)?;
    if before != copied || differing != 0 {
        return Err(StoreError {
            path: path.to_path_buf(),
            kind: StoreErrorKind::RebuildDiverged {
                table: "symbol_set",
                before,
                copied,
                differing,
            },
        });
    }
    tx.execute_batch("DROP TABLE symbol_set; ALTER TABLE symbol_set_rebuilt RENAME TO symbol_set;")
        .map_err(sql)?;
    // The AUTOINCREMENT mark is carried, never rewound (`crates/vike-secrets/tests/gates/sqlite_sequence/mod.rs`).
    let carried = tx
        .execute(
            "UPDATE sqlite_sequence SET seq = max(seq, coalesce(?1, 0)) WHERE name = 'symbol_set'",
            [mark],
        )
        .map_err(sql)?;
    if carried == 0
        && let Some(mark) = mark
    {
        tx.execute("INSERT INTO sqlite_sequence (name, seq) VALUES ('symbol_set', ?1)", [mark])
            .map_err(sql)?;
    }
    tx.commit().map_err(sql)?;
    Ok(true)
}

/// Run one write transaction against an EXISTING store, the owner column carried into a store before the split
/// first (a split one was rebuilt at the open).
fn write_one<T>(
    settings_dir: &Path,
    statement: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<T>,
) -> Result<T, StoreError> {
    let db = db_path_in(settings_dir);
    let refused = |kind| StoreError { path: db.clone(), kind };
    let Some(mut conn) = open_for_write(&db)? else {
        return Err(refused(StoreErrorKind::NoSettingsDatabase));
    };
    let write = || -> rusqlite::Result<T> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::db::run_ddl(&tx, crate::schema::DDL)?;
        if !has_column(&tx, "symbol_set", USER_ID)? {
            tx.execute_batch(ADD_USER_ID)?;
        }
        let changed = statement(&tx)?;
        tx.commit()?;
        Ok(changed)
    };
    write().map_err(|e| StoreError::sql(&db, e))
}

/// **Save one list as `set.user_id`'s**, replacing that owner's row of the same name or adding it. Nothing is written
/// for [`SymbolSetSaved::NameTaken`] (the name is another owner's list where a name is one list for everyone: a store
/// keyed by `name`, or while the `vike.db` mirror runs, the module doc), nor past the owner's caps
/// ([`SymbolSetSaved::ListsFull`], [`SymbolSetSaved::SymbolsFull`]), counted in this write's transaction.
///
/// # Errors
/// [`StoreErrorKind::NoSettingsDatabase`] (none is created), a busy store, or one at another schema. Nothing was written.
pub fn write_symbol_set_row(
    settings_dir: &Path,
    set: &SymbolSetRow,
) -> Result<SymbolSetSaved, StoreError> {
    let symbols = serde_json::to_string(&set.symbols)
        .map_err(|e| StoreError::io(&db_path_in(settings_dir), std::io::Error::other(e)))?;
    write_one(settings_dir, |tx| {
        let per_user = per_user_key(tx)?;
        if !per_user || mirroring(tx)? {
            let taken: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM symbol_set WHERE name = ?1 AND user_id <> ?2)",
                [&set.name, &set.user_id],
                |r| r.get(0),
            )?;
            if taken {
                return Ok(SymbolSetSaved::NameTaken);
            }
        }
        // The owner's lists and their symbols, and the size of the row this save replaces (`None`: a new name).
        let (held, total, replaced): (u32, u32, Option<u32>) = tx.query_row(
            "SELECT count(*), coalesce(sum(json_array_length(symbols)), 0), \
             (SELECT json_array_length(symbols) FROM symbol_set WHERE user_id = ?1 AND name = ?2) \
             FROM symbol_set WHERE user_id = ?1",
            [&set.user_id, &set.name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if replaced.is_none() && held as usize >= SYMBOL_SETS_PER_USER_MAX {
            return Ok(SymbolSetSaved::ListsFull);
        }
        let old = replaced.unwrap_or(0) as usize;
        let after = (total as usize).saturating_sub(old) + set.symbols.len();
        if set.symbols.len() > old && after > SYMBOL_SET_SYMBOLS_PER_USER_MAX {
            return Ok(SymbolSetSaved::SymbolsFull { total: after });
        }
        let key = if per_user { "user_id, name" } else { "name" };
        tx.execute(
            &format!(
                "INSERT INTO symbol_set (name, symbols, provider, interval, benchmark, user, user_id) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                 ON CONFLICT ({key}) DO UPDATE SET symbols = excluded.symbols, \
                 provider = excluded.provider, interval = excluded.interval, \
                 benchmark = excluded.benchmark, user = excluded.user"
            ),
            params![
                set.name,
                symbols,
                set.provider,
                set.interval,
                set.benchmark,
                set.user,
                set.user_id
            ],
        )?;
        Ok(SymbolSetSaved::Written)
    })
}

/// **Remove `user_id`'s list called `name`.** `Ok(false)` when that owner has no list of that name: a shared list and
/// another person's are never removed.
///
/// # Errors
/// As [`write_symbol_set_row`].
pub fn delete_symbol_set_row(
    settings_dir: &Path,
    user_id: &str,
    name: &str,
) -> Result<bool, StoreError> {
    write_one(settings_dir, |tx| {
        tx.execute("DELETE FROM symbol_set WHERE name = ?1 AND user_id = ?2", [name, user_id])
    })
    .map(|n| n > 0)
}

/// **The lists `user_id` sees: their own and the shared ones ([`LOCAL_USER_ID`]'s) they hold no list of the same name
/// beside**, in the order they were first saved. Empty for a box with no store and for a store no writer has carried
/// this table into.
///
/// # Errors
/// A store that exists and cannot be read, or a row whose symbols do not parse.
pub fn read_symbol_set_rows(
    settings_dir: &Path,
    user_id: &str,
) -> Result<Vec<SymbolSetRow>, StoreError> {
    let db = db_path_in(settings_dir);
    if !database_present(&db)? {
        return Ok(Vec::new());
    }
    let conn = open_for_read(&db)?;
    type Raw = (String, String, String, String, String, bool, String);
    let query = || -> rusqlite::Result<Vec<Raw>> {
        let there: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'symbol_set')",
            [],
            |r| r.get(0),
        )?;
        if !there {
            return Ok(Vec::new());
        }
        let row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<Raw> {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
        };
        if has_column(&conn, "symbol_set", USER_ID)? {
            let mut stmt = conn.prepare(
                "SELECT name, symbols, provider, interval, benchmark, user, user_id FROM symbol_set \
                 WHERE user_id = ?2 OR (user_id = ?1 AND name NOT IN \
                 (SELECT name FROM symbol_set WHERE user_id = ?2)) ORDER BY id",
            )?;
            stmt.query_map([LOCAL_USER_ID, user_id], row)?.collect()
        } else {
            // A store no writer has carried holds the install's lists alone.
            let mut stmt = conn.prepare(
                "SELECT name, symbols, provider, interval, benchmark, user, ?1 FROM symbol_set ORDER BY id",
            )?;
            stmt.query_map([LOCAL_USER_ID], row)?.collect()
        }
    };
    query()
        .map_err(|e| StoreError::sql(&db, e))?
        .into_iter()
        .map(|(name, symbols, provider, interval, benchmark, user, user_id)| {
            let symbols = serde_json::from_str(&symbols).map_err(|e| {
                StoreError::io(
                    &db,
                    std::io::Error::other(format!("the `{name}` symbol list does not parse: {e}")),
                )
            })?;
            Ok(SymbolSetRow { name, symbols, provider, interval, benchmark, user, user_id })
        })
        .collect()
}
