//! Tests of `open.rs` and error classification: journal arms, modes, version stamp, header probe.

use super::open::{check_schema_version, stamp_schema_version};
use super::*;
use std::assert_matches;

/// A `rusqlite::Error` carrying one extended code — the classifier's INPUT, so nothing here has to plant an on-disk state.
fn failure(extended: i32) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(extended), None)
}

/// **The whole finding, as a classification.** `SQLITE_READONLY_ROLLBACK` used to reach
/// [`StoreErrorKind::Sqlite`], where the operator got the engine's six words — *attempt to write
/// a readonly database* — about a READ, on a store whose permissions are perfect, naming no
/// repair.
#[test]
fn a_surviving_rollback_journal_is_its_own_named_kind() {
    let e = StoreError::sql(Path::new("/x/settings/db/vike.db"), failure(776));
    assert_matches!(
        e.kind,
        StoreErrorKind::ReadOnlyRollback,
        "SQLITE_READONLY_ROLLBACK must not fall through to the engine's own words: {:?}",
        e.kind
    );
    assert_eq!(
        rusqlite::ffi::SQLITE_READONLY_ROLLBACK,
        776,
        "the extended code this arm keys on moved under it"
    );
}

/// ⚠ **The other `SQLITE_READONLY_*` codes are NOT this arm**, and that is the half a match on
/// the primary `rusqlite::ErrorCode::ReadOnly` would have got wrong. A `chmod 400` store, a
/// read-only directory and a database moved out from under an open handle all raise
/// `ErrorCode::ReadOnly`, and telling any of those operators *a writer died mid-write* would be
/// this arm committing the defect it was added to fix.
#[test]
fn the_other_read_only_codes_are_not_a_dead_writer() {
    // SQLITE_READONLY (8), _RECOVERY (264), _CANTLOCK (520), _DBMOVED (1032).
    for code in [8, 264, 520, 1032] {
        let e = StoreError::sql(Path::new("/x/settings/db/vike.db"), failure(code));
        assert_matches!(
            e.kind,
            StoreErrorKind::Sqlite(_),
            "extended code {code} must stay unclassified, not borrow the rollback story: {:?}",
            e.kind
        );
    }
}

/// **The message must name the REPAIR, and say the daemon cannot perform it.**
///
/// Asserted as PROPERTIES rather than as a verbatim string: the wording is meant to be improved
/// again, and a `assert_eq!` on the whole sentence turns every improvement into a test edit
/// that says nothing about whether the sentence got better. What may not regress is what an
/// operator can DO with it.
#[test]
fn the_rollback_message_names_the_repair_and_who_must_perform_it() {
    let msg = StoreError::sql(Path::new("/x/settings/db/vike.db"), failure(776)).to_string();
    for needle in [
        // the command, spelled so it can be pasted
        "vike-trader secrets",
        // ...from where, because the daemon's own namespace is the one place it does not work
        "OPERATOR SHELL",
        // ...and the thing an operator fears first, answered before anything else
        "NOTHING IS CORRUPT",
        // ...and that it names no cause it did not see
        "the file stayed busy, or this process may not write",
        // ...and that a backup is the one wrong answer
        "NEVER restore a backup",
        // ...and WHICH file is sitting there
        "-journal",
    ] {
        assert!(msg.contains(needle), "the repair is not reachable from the message: {msg}");
    }
    assert!(
        !msg.contains("could not be read"),
        "this arm replaces the opaque sentence rather than prefixing it — the outer \
             `StoreReadError` already says the store could not be read once: {msg}"
    );
}

/// The busy arm is untouched by the widening — it is matched FIRST and on the primary code, so
/// a future extended code in the busy family cannot be stolen by the rollback branch.
#[test]
fn the_busy_arm_still_wins_its_own_codes() {
    // SQLITE_BUSY (5), SQLITE_BUSY_SNAPSHOT (517), SQLITE_LOCKED (6).
    for code in [5, 517, 6] {
        let e = StoreError::sql(Path::new("/x/settings/db/vike.db"), failure(code));
        assert_matches!(
            e.kind,
            StoreErrorKind::StoreBusy,
            "extended code {code} must stay the named busy arm: {:?}",
            e.kind
        );
    }
}
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// The journal path SQLite uses in DELETE mode: the database's own path plus `-journal`.
#[cfg(unix)]
fn journal_of(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_os_string();
    name.push("-journal");
    PathBuf::from(name)
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path).expect("stat").permissions().mode() & 0o777
}

#[cfg(unix)]
#[test]
fn the_rollback_journal_is_0600_while_a_transaction_is_in_flight() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("db").join("vike.db");

    let (mut conn, created) = open_or_create_for_write(&db).expect("open");
    assert!(created);
    assert_eq!(mode_of(&db), 0o600, "the database itself must be 0600 — the precondition");

    let journal = journal_of(&db);
    assert!(!journal.exists(), "no journal before a transaction starts");

    // In flight: a transaction with a real row in it, NOT committed. This is the only window in
    // which the journal exists, so the `stat` has to happen here.
    let tx = conn.transaction().expect("begin");
    tx.execute(
        "INSERT INTO credential (name, value, field) VALUES (?1, ?2, 'API_KEY')",
        ("ACME_DEMO_API_KEY", "a-value-that-must-not-become-world-readable"),
    )
    .expect("insert");

    assert!(
        journal.exists(),
        "no rollback journal appeared — if SQLite stopped writing one this test measures \
             nothing and must be re-derived, not deleted"
    );
    // ⚠ THE MEASUREMENT. If this ever fails at 0644/0664, the fix is to PRE-CREATE the journal
    // path at 0600 before the transaction the way `create_file_private` pre-creates the database
    // — not to relax the assertion.
    let measured = mode_of(&journal);
    assert_eq!(
        measured, 0o600,
        "the rollback journal holds PAGES OF THE DATABASE — i.e. plaintext venue credentials — \
             and was created at {measured:o} rather than 0600"
    );

    tx.commit().expect("commit");
    stamp_schema_version(&db, &conn).expect("stamp");
    drop(conn);
    assert!(!journal.exists(), "and nothing is left at rest — DELETE mode's whole point");
}

/// **`open_or_create_for_write` leaves the version UNSTAMPED — only a committed caller stamps it.**
///
/// ⚠ This is the mutation-provable half of the crash story, and it exists because its
/// integration twin is not.
/// `crates/vike-secrets/tests/store/database/refusals.rs`'s
/// `a_creation_interrupted_before_its_commit_is_a_loud_error_not_an_empty_map` PLANTS the state
/// a crash leaves and proves a reader is loud about it — a real and necessary property, and one
/// that stays GREEN if the stamp moves back into [`open_or_create_for_write`], because the planted state
/// is the same either way. An assertion that cannot fail for its stated reason is worse than no
/// assertion, so the ORDER gets its own test, here, where the two functions are visible.
///
/// Move `pragma_update(user_version)` back into [`open_or_create_for_write`] and this goes RED on its
/// first assertion. That is the whole of its job.
#[test]
fn the_creation_open_leaves_the_version_unstamped_until_the_caller_commits() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("db").join("vike.db");

    let (conn, created) = open_or_create_for_write(&db).expect("open");
    assert!(created, "a fresh path must report that this call created it");
    let version = |c: &Connection| -> i64 {
        c.query_row("PRAGMA user_version", [], |r| r.get(0)).expect("read user_version")
    };
    assert_eq!(
        version(&conn),
        0,
        "opening for write must NOT declare the database finished — a failure between here and \
             the caller's commit would leave a schema-stamped, ZERO-ROW store that \
             `check_schema_version` accepts and `Backend` then prefers forever, which is an empty \
             credential map and therefore the LIVE GATE"
    );
    // …and the schema IS there, so what the stamp withholds is the VERSION and nothing else.
    // (`field` joined this statement with schema 2 — it is `NOT NULL`, so even a DEPLOYMENT row
    // carries one: its whole name.)
    conn.execute(
        "INSERT INTO credential (name, value, field) VALUES (?1, ?2, ?3)",
        ("ACME_DEMO_API_KEY", "a-value", "API_KEY"),
    )
    .expect("the tables must exist even though the version is unstamped");

    // The reader's verdict on that state, asked of the real function.
    let refused = check_schema_version(&db, &conn).expect_err("an unstamped store is refused");
    assert_matches!(refused.kind, StoreErrorKind::SchemaVersion { found: 0, .. }, "{refused}");

    stamp_schema_version(&db, &conn).expect("stamp");
    assert_eq!(version(&conn), SCHEMA_VERSION, "…and the stamp is what finishes it");
    check_schema_version(&db, &conn).expect("a stamped store reads");
}

/// **The version-0 refusal tells the operator HOW TO GET OUT, because nothing else will.**
///
/// ⚠ The state is unrecoverable and that was written down only in a doc comment. A process
/// killed between [`open_or_create_for_write`]'s schema batch and the commit that carries
/// [`stamp_schema_version`] leaves a file at `user_version = 0`; every fallible reader then refuses
/// LOUDLY, which is the designed behaviour AND a box with no readable store until a human deletes a
/// file by hand.
/// There is no resume, no repair verb and no `--force`, so the one message anybody actually
/// sees has to carry the recipe — `schema version 0, not 1` is a number and a dead end.
///
/// The second half is the part a widened message would break: a database at some OTHER version
/// is not this story (a future schema, or a file this project did not write), and telling its
/// operator to delete it would be advice to destroy a store a newer binary can read.
#[test]
fn the_unfinished_database_says_it_cannot_be_resumed_and_names_the_way_out() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("db").join("vike.db");
    let (conn, _) = open_or_create_for_write(&db).expect("open");

    let refused = check_schema_version(&db, &conn).expect_err("an unstamped store is refused");
    let said = refused.to_string();
    assert!(
        said.contains(&db.display().to_string()),
        "the refusal must name the file to delete, not just describe one: {said}"
    );
    for needle in ["never finished", "delete", "again"] {
        assert!(
            said.contains(needle),
            "the version-0 refusal no longer says `{needle}`. This is the ONE place an operator \
                 is told that the half-written database cannot be resumed and what to do instead; \
                 a doc comment beside code they are not reading is not that place: {said}"
        );
    }
    assert!(
        said.contains("holds no credential row"),
        "…and that an unfinished store holds no credential row, which is what makes deleting the \
             database a safe instruction rather than a frightening one: {said}"
    );

    // A DIFFERENT version is a different story and must not carry the same recipe.
    let newer = StoreError {
        path: db.clone(),
        kind: StoreErrorKind::SchemaVersion { found: SCHEMA_VERSION + 1, expected: SCHEMA_VERSION },
    };
    assert!(
        !newer.to_string().contains("delete"),
        "a database at a LATER schema version is not an interrupted migration — telling that \
             operator to delete it is telling them to destroy a store a newer binary reads: {newer}"
    );
}

/// The directory holding both is 0700, so even a journal that did NOT inherit 0600 would not be
/// reachable by another user. Stated as a SECOND, independent floor rather than as a reason to
/// skip the measurement above: a directory mode protects the path, not the file, and a backup
/// job or an operator `cp -r` carries the file's own mode onward.
#[cfg(unix)]
#[test]
fn the_directory_holding_the_journal_is_0700() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("db").join("vike.db");
    let (conn, _) = open_or_create_for_write(&db).expect("open");
    drop(conn);
    assert_eq!(mode_of(db.parent().expect("parent")), 0o700);
}

/// **MEASURED: `PRAGMA user_version` and DDL are BOTH rolled back with the transaction that
/// set them** — which is what lets `create_store` stamp a created store INSIDE its fill's transaction.
///
/// ⚠ This is a measurement of the ENGINE, pinned rather than assumed, and the design above it
/// rests on it: a create that fails before its commit must leave `user_version = 0`, the loud
/// unfinished state, and never a stamp over a store that holds nothing. If this ever fails, the fix
/// is a different create — **not** a relaxed assertion.
#[test]
fn the_schema_stamp_and_the_ddl_are_both_transactional() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("db").join("vike.db");
    let (mut conn, _) = open_or_create_for_write(&db).expect("open");
    stamp_schema_version(&db, &conn).expect("stamp");

    let tx = conn.transaction().expect("begin");
    tx.pragma_update(None, "user_version", 99i64).expect("set the version inside a transaction");
    tx.execute_batch("CREATE TABLE a_probe (a TEXT) STRICT;").expect("ddl inside it too");
    let inside: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0)).expect("read");
    assert_eq!(inside, 99, "the precondition: the write took effect inside the transaction");
    tx.rollback().expect("rollback");

    let after: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).expect("read");
    assert_eq!(
        after, SCHEMA_VERSION,
        "`PRAGMA user_version` SURVIVED a rollback. A create's all-or-nothing stamp rests on it \
             not doing that: a stamp that outlived its rolled-back fill is a finished-looking store \
             that holds nothing."
    );
    let probe: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master WHERE name = 'a_probe'", [], |r| r.get(0))
        .expect("count");
    assert_eq!(probe, 0, "DDL survived a rollback, so the table rebuild is not atomic either");
}

/// **`PRAGMA foreign_keys` is ON, so schema 2's two `REFERENCES` clauses are a gate.**
///
/// It is OFF by default and PER CONNECTION, so this is the difference between a schema that
/// refuses a credential naming an account row that does not exist and one that merely
/// describes refusing it. Asserted by attempting the dangling write, because asking the pragma
/// what it is set to would pass against a connection that had set it and an engine that had
/// ignored it.
#[test]
fn a_credential_naming_an_account_that_does_not_exist_is_refused() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("db").join("vike.db");
    let (conn, created) = open_or_create_for_write(&db).expect("open");
    assert!(created);

    let refused = conn.execute(
        "INSERT INTO credential (account_id, field, value, name) VALUES (?1, ?2, ?3, ?4)",
        (9999i64, "API_KEY", "a-value", "ACME_DEMO_API_KEY"),
    );
    assert!(
        refused.is_err(),
        "a credential row naming account 9999 was ACCEPTED — `PRAGMA foreign_keys` did not \
             take, and schema 2's two REFERENCES clauses enforce nothing"
    );
}

/// **The write open of an EXISTING store creates nothing on a path that holds none**: no file, no
/// directory, so no caller ever has a file of its own making to remove (the seventeen `remove_file`
/// repairs this replaced removed by PATH, which deleted whatever an operator had moved there since).
#[test]
fn the_write_open_answers_none_and_creates_nothing_where_no_store_is() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("db").join("vike.db");

    assert!(open_for_write(&db).expect("an absent store is an answer, not an error").is_none());
    assert!(
        open_for_write_within(&db, std::time::Duration::from_millis(250))
            .expect("absent")
            .is_none()
    );
    assert!(!db.exists(), "the write open created the database");
    assert!(!dir.path().join("db").exists(), "the write open created the store's directory");
    assert!(!database_present(&db).expect("stat"));
}
