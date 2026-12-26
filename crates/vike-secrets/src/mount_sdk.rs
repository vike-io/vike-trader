//! **`mount_sdk`: the SDK a LIVE mount's strategy file builds on when the file pins none, one row per
//! `(mount_id, strategy_file)`, written once** (the owner's ruling of 2026-12-10: a live-traded file always builds on
//! a FIXED SDK; a deploy never moves a live mount to a newer one).
//!
//! A Rust strategy file may pin `[strategy] sdk = N` (decision 0296); its pin is the SDK and no row is kept for it.
//! A file that pins none would build on the newest SDK of the box, so a deploy that cut a new one would move the
//! mount under it. So the first time the trading daemon builds such a file for a live mount it RECORDS the SDK the
//! build answered, here, beside the mount's other rows, and every later build of that mount's file asks for that SDK
//! (`crates/vike-tradehub/src/config/sandboxed.rs`'s `open_built`). The user's file is never edited for it. Moving the
//! mount is an explicit act: pin the SDK in the file's header (`vike-trader strategy migrate`, a save the live guard
//! asks to confirm), and the file's own pin wins over this row.
//!
//! # What this module may write
//!
//! * **The table, created by the first record, and ONE `INSERT` of ONE row, never an `UPDATE` or a `DELETE`.** A
//!   row once written stands: the same key asked again answers the SDK it holds. A mount pointed at another file is
//!   another key.
//! * **A store that does not exist is refused, never created** ([`StoreErrorKind::NoSettingsDatabase`]).
//! * **No version stamp and no change-journal record**, `crate::strategy_code`'s argument: a build fact of a mount,
//!   not a credential, an account or a setting row. The DDL stays out of [`crate::DDL`] (`crate::ibkr_cash_settled_root`'s
//!   reason): a box that runs no live Rust mount holds no table.

use std::path::Path;

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::db::{StoreError, StoreErrorKind, database_present, open_for_read, open_for_write};
use crate::store_locator::db_path_in;

/// The table.
const DDL: &str = "
CREATE TABLE IF NOT EXISTS mount_sdk (
    mount_id      TEXT    NOT NULL,
    strategy_file TEXT    NOT NULL,
    sdk           INTEGER NOT NULL CHECK (sdk >= 0),
    recorded_at   TEXT    NOT NULL,
    PRIMARY KEY (mount_id, strategy_file)
) STRICT;
";

/// One row, as a read gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountSdkRow {
    /// The mount (`vike_model::mount_id_with`'s id).
    pub mount_id: String,
    /// The strategy file the mount names, under the strategies folder.
    pub strategy_file: String,
    /// The SDK its builds ask for.
    pub sdk: u32,
}

fn table_present(conn: &rusqlite::Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'mount_sdk')",
        [],
        |r| r.get(0),
    )
}

/// **The SDK recorded for `mount_id`'s `strategy_file`, recording `sdk` when none is.** Answers the SDK the row
/// holds: `sdk` when this call wrote it, the earlier one when a row was already there (nothing written).
///
/// # Errors
/// [`StoreErrorKind::NoSettingsDatabase`] (none is created), a busy store, or one at another schema. Nothing was
/// written.
pub fn record_mount_sdk(
    settings_dir: &Path,
    mount_id: &str,
    strategy_file: &str,
    sdk: u32,
) -> Result<u32, StoreError> {
    let db = db_path_in(settings_dir);
    let Some(mut conn) = open_for_write(&db)? else {
        return Err(StoreError { path: db, kind: StoreErrorKind::NoSettingsDatabase });
    };
    let mut write = || -> rusqlite::Result<u32> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::db::run_ddl(&tx, DDL)?;
        let held: Option<u32> = tx
            .query_row(
                "SELECT sdk FROM mount_sdk WHERE mount_id = ?1 AND strategy_file = ?2",
                params![mount_id, strategy_file],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(held) = held {
            return Ok(held);
        }
        tx.execute(
            "INSERT INTO mount_sdk (mount_id, strategy_file, sdk, recorded_at) \
             VALUES (?1, ?2, ?3, datetime('now'))",
            params![mount_id, strategy_file, sdk],
        )?;
        tx.commit()?;
        Ok(sdk)
    };
    write().map_err(|e| StoreError::sql(&db, e))
}

/// **Every recorded row**, by mount and file. Empty for a box with no store and for a store no live build has
/// reached.
///
/// # Errors
/// A store that exists and cannot be read.
pub fn read_mount_sdks(settings_dir: &Path) -> Result<Vec<MountSdkRow>, StoreError> {
    let db = db_path_in(settings_dir);
    if !database_present(&db)? {
        return Ok(Vec::new());
    }
    let conn = open_for_read(&db)?;
    let query = || -> rusqlite::Result<Vec<MountSdkRow>> {
        if !table_present(&conn)? {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare(
            "SELECT mount_id, strategy_file, sdk FROM mount_sdk ORDER BY mount_id, strategy_file",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(MountSdkRow { mount_id: r.get(0)?, strategy_file: r.get(1)?, sdk: r.get(2)? })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    };
    query().map_err(|e| StoreError::sql(&db, e))
}

/// **The SDK recorded for `mount_id`'s `strategy_file`**; `None` when none is (or no store).
///
/// # Errors
/// As [`read_mount_sdks`].
pub fn recorded_mount_sdk(
    settings_dir: &Path,
    mount_id: &str,
    strategy_file: &str,
) -> Result<Option<u32>, StoreError> {
    Ok(read_mount_sdks(settings_dir)?
        .into_iter()
        .find(|row| row.mount_id == mount_id && row.strategy_file == strategy_file)
        .map(|row| row.sdk))
}

#[path = "mount_sdk_tests.rs"]
#[cfg(test)]
mod mount_sdk_tests;
