//! **The door's device registrations, `<state>/accesshub/devices.db`** (the research-cloud plan's row 11.3): which site
//! user a PC's device key works for through the door's tunnel, under which tariff, until when. The door
//! (`vike-accesshub`) writes a row when a person confirms a registration in the browser (`/v1/device/confirm`) and
//! reads one at every tunnel's handshake; `vike-trader access cloud-device revoke KEY_ID` revokes one on the server,
//! and `vike-trader access cloud-device ls` lists them ([`list`], read only).
//!
//! A revoked row stays, and its key is never registered again ([`record`] refuses it): the access list's rule.
//!
//! It lives here, in the crate that holds the workspace's one SQLite engine, because two programs on two sides of the
//! layer ladder must agree on it: the door (above) writes and reads, the CLI (below it) revokes. It is NOT the
//! settings store: the rows are PUBLIC keys and their owners, no secret, and the door writes no settings row (its
//! fence grants it `<state>/accesshub` and nothing of `settings/`). The door CREATES this file at its first
//! registration; a reader or the revoke never does: no file is no registration.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};

/// The folder under the state root that holds the door's own state (the fence's `Accesshub` row writes it).
pub const DEVICES_SUBDIR: &str = "accesshub";
/// The registrations' file inside [`DEVICES_SUBDIR`].
pub const DEVICES_FILE: &str = "devices.db";

/// How long a statement waits for another connection's write lock (the door's and a revoke's) before it fails.
const BUSY_WAIT: Duration = Duration::from_secs(5);

/// The one table.
const DDL: &str = "CREATE TABLE IF NOT EXISTS cloud_device (
    key_id TEXT PRIMARY KEY NOT NULL,
    public_key BLOB NOT NULL,
    device TEXT NOT NULL,
    sub TEXT NOT NULL,
    tariff TEXT,
    expires_ms INTEGER NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0
);";

/// One registration: a device key and whom it works for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudDevice {
    /// The key's id (`vike_hub_protocol::access::DeviceKey::key_id`), the row's key.
    pub key_id: String,
    /// Its 32 public bytes.
    pub public_key: Vec<u8>,
    /// The name the PC gave its device.
    pub device: String,
    /// The site user it works for (the confirming pass's `sub`).
    pub sub: String,
    /// The tariff that user works under (the confirming pass's `tariff`); `None`: no quota.
    pub tariff: Option<String>,
    /// When the registration ends, in Unix milliseconds: past it the door admits the key no more.
    pub expires_ms: i64,
    /// Whether `vike-trader access cloud-device revoke` took it back.
    pub revoked: bool,
}

/// What [`record`] did with a registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    /// Written: the key's first row, or a renewal of a live one.
    Written,
    /// Refused: the key's row is revoked, and stays so. Nothing was written; the PC needs a NEW key.
    Revoked,
}

/// `<state_dir>/accesshub/devices.db`.
pub fn devices_path(state_dir: &Path) -> PathBuf {
    state_dir.join(DEVICES_SUBDIR).join(DEVICES_FILE)
}

/// How [`open`] opens the file.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Read only; no file is none.
    Read,
    /// Read and written; no file is none.
    Write,
    /// Read and written, created (with its folder and table) when it is not there.
    Create,
}

/// The file at `path`, opened as `mode` says. `Ok(None)`: no file, and none to be made.
fn open(path: &Path, mode: Mode) -> Result<Option<Connection>, String> {
    if mode == Mode::Create {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| said(path, e))?;
        }
    } else if !path.exists() {
        return Ok(None);
    }
    let access = match mode {
        Mode::Read => OpenFlags::SQLITE_OPEN_READ_ONLY,
        Mode::Write => OpenFlags::SQLITE_OPEN_READ_WRITE,
        Mode::Create => OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
    };
    let flags = access | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).map_err(|e| said(path, e))?;
    conn.busy_timeout(BUSY_WAIT).map_err(|e| said(path, e))?;
    if mode == Mode::Create {
        conn.execute_batch(DDL).map_err(|e| said(path, e))?;
    }
    Ok(Some(conn))
}

/// **Record `device`**, replacing the key's earlier LIVE row (a renewal, or the key moved to another user): the door's
/// write at a confirmed registration. Creates the file at its first. A revoked row is never replaced and never
/// un-revoked: [`Recorded::Revoked`], nothing written.
///
/// # Errors
/// The file could not be made, opened or written.
pub fn record(path: &Path, device: &CloudDevice) -> Result<Recorded, String> {
    let conn = open(path, Mode::Create)?.ok_or_else(|| said(path, "not created"))?;
    // One statement: a revoke between a read and a write cannot be overwritten.
    let written = conn
        .execute(
            "INSERT INTO cloud_device
             (key_id, public_key, device, sub, tariff, expires_ms, revoked) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (key_id) DO UPDATE SET public_key = excluded.public_key, device = excluded.device,
             sub = excluded.sub, tariff = excluded.tariff, expires_ms = excluded.expires_ms,
             revoked = excluded.revoked
             WHERE cloud_device.revoked = 0",
            params![
                device.key_id,
                device.public_key,
                device.device,
                device.sub,
                device.tariff,
                device.expires_ms,
                device.revoked,
            ],
        )
        .map_err(|e| said(path, e))?;
    Ok(if written == 0 { Recorded::Revoked } else { Recorded::Written })
}

/// Whether the file `conn` holds the table (a file the door created holds it; another may not).
fn holds_table(conn: &Connection, path: &Path) -> Result<bool, String> {
    conn.query_row("SELECT count(*) FROM sqlite_master WHERE name = 'cloud_device'", [], |r| {
        r.get::<_, i64>(0)
    })
    .map(|n| n > 0)
    .map_err(|e| said(path, e))
}

/// The registration one selected row holds (the columns in the table's order).
fn device_of(r: &Row<'_>) -> rusqlite::Result<CloudDevice> {
    Ok(CloudDevice {
        key_id: r.get(0)?,
        public_key: r.get(1)?,
        device: r.get(2)?,
        sub: r.get(3)?,
        tariff: r.get(4)?,
        expires_ms: r.get(5)?,
        revoked: r.get(6)?,
    })
}

/// **The row of `key_id`, read now**: `Ok(None)` for no row, or no file.
///
/// # Errors
/// A file that is there and cannot be read.
pub fn find(path: &Path, key_id: &str) -> Result<Option<CloudDevice>, String> {
    let Some(conn) = open(path, Mode::Write)? else { return Ok(None) };
    if !holds_table(&conn, path)? {
        return Ok(None);
    }
    conn.query_row(
        "SELECT key_id, public_key, device, sub, tariff, expires_ms, revoked FROM cloud_device WHERE key_id = ?1",
        params![key_id],
        device_of,
    )
    .optional()
    .map_err(|e| said(path, e))
}

/// **Every registration, read now** (the file opened read only), by user, device and key id: empty for no file.
///
/// # Errors
/// A file that is there and cannot be read.
pub fn list(path: &Path) -> Result<Vec<CloudDevice>, String> {
    let Some(conn) = open(path, Mode::Read)? else { return Ok(Vec::new()) };
    if !holds_table(&conn, path)? {
        return Ok(Vec::new());
    }
    let mut select = conn
        .prepare(
            "SELECT key_id, public_key, device, sub, tariff, expires_ms, revoked FROM cloud_device
             ORDER BY sub, device, key_id",
        )
        .map_err(|e| said(path, e))?;
    let rows = select.query_map([], device_of).map_err(|e| said(path, e))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| said(path, e))
}

/// **Revoke `key_id`**: its row stays, marked, so the door admits the key no more at its next handshake and never
/// registers it again. `Ok(false)`: no such row (or no file): nothing to revoke.
///
/// # Errors
/// A file that is there and cannot be written.
pub fn revoke(path: &Path, key_id: &str) -> Result<bool, String> {
    let Some(conn) = open(path, Mode::Write)? else { return Ok(false) };
    if find(path, key_id)?.is_none() {
        return Ok(false);
    }
    conn.execute("UPDATE cloud_device SET revoked = 1 WHERE key_id = ?1", params![key_id])
        .map(|n| n > 0)
        .map_err(|e| said(path, e))
}

/// The file `path`'s failure `e`, in words: the caller (the door's answer, the CLI's line) names its own refusal.
fn said(path: &Path, e: impl std::fmt::Display) -> String {
    // not-a-refusal: a disk or SQLite failure of the door's own file, which the caller wraps in its typed refusal
    format!("{}: {e}", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(key_id: &str, sub: &str) -> CloudDevice {
        CloudDevice {
            key_id: key_id.to_string(),
            public_key: vec![7; 32],
            device: "laptop".to_string(),
            sub: sub.to_string(),
            tariff: Some("basic".to_string()),
            expires_ms: 1_000,
            revoked: false,
        }
    }

    /// No file is no registration, for a read, a list and a revoke, and none makes one; the first record does, a second
    /// replaces the key's row, and a revoke marks it.
    #[test]
    fn a_registration_is_recorded_replaced_and_revoked_and_no_file_is_none() {
        let dir = tempfile::tempdir().expect("a state root");
        let path = devices_path(dir.path());
        assert_eq!(find(&path, "k1").expect("no file reads"), None);
        assert_eq!(list(&path).expect("no file lists"), Vec::new());
        assert!(!revoke(&path, "k1").expect("no file revokes nothing"));
        assert!(!path.exists(), "a read, a list and a revoke create nothing");

        assert_eq!(record(&path, &device("k1", "u1")), Ok(Recorded::Written));
        assert_eq!(find(&path, "k1").expect("read"), Some(device("k1", "u1")));
        assert_eq!(record(&path, &device("k1", "u2")), Ok(Recorded::Written), "replaced");
        assert_eq!(find(&path, "k1").expect("read").map(|d| d.sub), Some("u2".to_string()));
        assert_eq!(find(&path, "k2").expect("read"), None);

        assert!(revoke(&path, "k1").expect("revoked"));
        assert!(find(&path, "k1").expect("read").expect("the row stays").revoked);
        assert!(!revoke(&path, "k2").expect("no row"), "an unknown key revokes nothing");
    }

    /// **A revoked key is never registered again**: a record of it is refused, writes nothing, and the row stays
    /// revoked under its old user, as the access list keeps a revoked row.
    #[test]
    fn a_revoked_key_is_never_recorded_again_and_stays_revoked() {
        let dir = tempfile::tempdir().expect("a state root");
        let path = devices_path(dir.path());
        assert_eq!(record(&path, &device("k1", "u1")), Ok(Recorded::Written));
        assert!(revoke(&path, "k1").expect("revoked"));
        assert_eq!(record(&path, &device("k1", "u2")), Ok(Recorded::Revoked), "refused");
        let row = find(&path, "k1").expect("read").expect("the row stays");
        assert!(row.revoked, "still revoked");
        assert_eq!(row.sub, "u1", "and nothing of the refused record was written");
    }

    /// `list` reads every row, by user, device and key id, revoked ones included.
    #[test]
    fn every_registration_is_listed_by_user() {
        let dir = tempfile::tempdir().expect("a state root");
        let path = devices_path(dir.path());
        for (key_id, sub) in [("k3", "u2"), ("k1", "u1"), ("k2", "u1")] {
            assert_eq!(record(&path, &device(key_id, sub)), Ok(Recorded::Written));
        }
        assert!(revoke(&path, "k2").expect("revoked"));
        let listed = list(&path).expect("listed");
        let shown: Vec<(&str, &str, bool)> =
            listed.iter().map(|d| (d.key_id.as_str(), d.sub.as_str(), d.revoked)).collect();
        assert_eq!(shown, [("k1", "u1", false), ("k2", "u1", true), ("k3", "u2", false)]);
    }
}
