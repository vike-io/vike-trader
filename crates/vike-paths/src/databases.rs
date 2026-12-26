//! **Every SQLite database file the workspace opens, in ONE list** ([`SQLITE_DATABASES`]): its file name, the folder
//! it is in, and which processes write it. A database is the one kind of file a write fence cannot see into (a fence is
//! drawn around folders, and a database holds every row of its kind), so where each one lives and who writes it is
//! written down once, here, beside the layout it belongs to.
//!
//! `crates/vike-ops/tests/architecture/sqlite_databases_gate.rs` holds every function that opens a SQLite file to a row
//! of this list (`SQLITE_OPENERS`), and each row's name to the store's own constant (`vike_secrets`' and
//! [`crate::state_path::RUNS_DB_FILE`]), so code that opens a database not on this list does not pass CI.
//!
//! Data only, like the rest of this crate: nothing here opens a file.

/// One SQLite database file: what it is called, where, and who writes it. A database sits in a folder of its own where a
/// fence must reach it, so a grant of the folder is a grant of the file and SQLite's `-wal` and `-shm` beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqliteDatabase {
    /// Its file name (a pattern in `<..>` for a file named per day or by the operator).
    pub file: &'static str,
    /// The folder it is in, from the project root (`<settings>` is `<project>/settings`, `<id>` a site user's id).
    pub folder: &'static str,
    /// The processes that write it, and what for.
    pub writers: &'static str,
}

/// **Every SQLite database file the workspace opens** (this module's doc). Sorted by folder, then file.
pub const SQLITE_DATABASES: [SqliteDatabase; 9] = [
    SqliteDatabase {
        file: "keys.db",
        folder: "<settings>/db",
        writers: "the gatewayhub (the one daemon of venue keys) and `vike-trader secrets`; every other daemon reads its \
                  hub keys from it once at boot (decision 0054's addendum of 2026-12-10, row 1.3)",
    },
    SqliteDatabase {
        file: "vike.db",
        folder: "<settings>/db",
        writers: "the settings store BEFORE its split, read and written as it always was; beside a split store \
                  nothing writes it since the mirror stopped (2026-12-11) and the split reads it read-only",
    },
    SqliteDatabase {
        file: "<store file>.<YYYY-MM-DD>",
        folder: "<settings>/db/backups",
        writers: "the gatewayhub's nightly copy of each store file (`VACUUM INTO`, the newest seven kept)",
    },
    SqliteDatabase {
        file: "settings.db",
        folder: "<settings>/rows",
        writers: "every process that writes a settings row (the gatewayhub, the tradehub, the datahub, `vike-trader`'s \
                  config and secrets verbs), and the split that builds it",
    },
    SqliteDatabase {
        file: "devices.db",
        folder: "<settings>/state/accesshub",
        writers: "the accesshub door (a device registration it confirms) and `vike-trader access cloud-device revoke`",
    },
    SqliteDatabase {
        file: "<probe copy>",
        folder: "the deploy pre-flight probe's own folder",
        writers: "`vike-trader backend probe-copy`: a NEW copy of the settings store with every key a placeholder, \
                  read from the live store in one read transaction",
    },
    SqliteDatabase {
        file: "runs.db",
        folder: "users/.library/runs",
        writers: "the backtesthub, ONE per server: the shared answers of runs of untouched library files, for named \
                  users only (decision 0078's amendment of 2026-12-11)",
    },
    SqliteDatabase {
        file: "runs.db",
        folder: "users/<id>/runs",
        writers: "the backtesthub: every saved run of the research cloud's user `<id>` (decision 0078's amendment of \
                  2026-12-15)",
    },
    SqliteDatabase {
        file: "runs.db",
        folder: "users/local/runs",
        writers: "the box's own person's runs: the backtesthub, the tradehub (forward runs), the one-shot engine of \
                  `vike-trader backtest run --local` and its search ledger, and the study runner",
    },
];
