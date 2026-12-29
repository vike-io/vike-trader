//! Tests of `split.rs`: its read-only URI (`vike.db` is attached by it, so a path must read back as itself), the
//! refusal of every opener, the split and the creation on a box whose nightly copies prove it was split and lost both
//! files, a hot `keys.db` journal, a split killed after its copy (no secret in `rows/`) and between its renames (built
//! again only when its `keys.db` is what it builds), the check of row 1.3's secrets in `keys.db`, and the check of the
//! move of plain `credential` values into it.

use super::split::read_only_uri;
use super::{StoreError, StoreErrorKind, StoreSplit, split_store_in};
use crate::store_locator::{keys_db_path_in, legacy_db_path_in, split_db_path_in};
use std::path::{Path, PathBuf};

/// A UTC day's moment (2025-12-23) for a nightly copy.
const NIGHT_MS: i64 = 1_766_448_000_000;

/// A lost pair's refusal.
fn lost(e: &StoreError) -> bool {
    matches!(e.kind, StoreErrorKind::SplitStoreLost { .. })
}

#[test]
fn a_unix_and_a_windows_path_become_read_only_uris_that_name_the_same_file() {
    assert_eq!(
        read_only_uri(Path::new("/srv/x/settings/db/vike.db")),
        "file:/srv/x/settings/db/vike.db?mode=ro"
    );
    assert_eq!(
        read_only_uri(Path::new(r"C:\vike tradehub\settings\db\vike.db")),
        "file:///C:/vike%20tradehub/settings/db/vike.db?mode=ro"
    );
    assert_eq!(
        read_only_uri(Path::new("/p/a%b?c#d/vike.db")),
        "file:/p/a%25b%3fc%23d/vike.db?mode=ro"
    );
}

/// A settings directory under `root` holding only a store before the split, `db/vike.db`: an empty store at this
/// schema, copied out of a store `create_store` made (as the integration suite's fixture plants one).
fn before_split(root: &Path) -> PathBuf {
    let made = root.join("made");
    crate::create_store(Some(made.to_str().expect("utf-8"))).expect("a store");
    let settings = root.join("settings");
    std::fs::create_dir_all(settings.join("db")).expect("db/");
    std::fs::copy(split_db_path_in(&made), legacy_db_path_in(&settings)).expect("vike.db");
    settings
}

/// A file named `name` in `settings/db/backups/`, as the nightly copy names one.
fn plant_copy(settings: &Path, name: &str) -> PathBuf {
    let dir = settings.join("db").join("backups");
    std::fs::create_dir_all(&dir).expect("backups/");
    let copy = dir.join(name);
    std::fs::write(&copy, b"a nightly copy").expect("the copy");
    copy
}

/// A file's bytes and its modification time.
fn untouched(path: &Path) -> (Vec<u8>, std::time::SystemTime) {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).expect("the mtime");
    (std::fs::read(path).expect("the bytes"), modified)
}

/// ⚠ **A box that was split and lost BOTH files is refused, never split from `vike.db` again nor read from it**: a
/// nightly copy named `settings.db.<day>` or `keys.db.<day>` is made only of a split store, and `vike.db` stopped at the
/// switch. The split refuses before its lock (no `rows/`, no split file, no partial, no `split.lock`), and so do a
/// settings read, a credential read (what `vike-trader secrets ls` reads) and a write-open of `vike.db`, the path
/// `db_path_in` still answers; `vike.db` and the copy keep their bytes and mtime, and the refusal names the copy and
/// the restore.
#[test]
fn both_split_files_lost_beside_a_split_stores_nightly_copy_is_refused_and_nothing_is_touched() {
    for copy_name in ["settings.db.2026-12-20", "keys.db.2026-12-20"] {
        let root = tempfile::tempdir().expect("tempdir");
        let settings = before_split(root.path());
        let legacy = legacy_db_path_in(&settings);
        let copy = plant_copy(&settings, copy_name);
        let before = (untouched(&legacy), untouched(&copy));

        let refused = split_store_in(&settings).expect_err("a re-split is refused");
        assert!(
            matches!(&refused.kind, StoreErrorKind::SplitStoreLost { copy: named } if *named == copy),
            "{copy_name}: {refused}"
        );
        let text = refused.to_string();
        assert!(
            text.contains("settings/db/backups/") && text.contains(copy_name),
            "names the cure: {text}"
        );
        assert!(!settings.join("rows").exists(), "{copy_name}: no rows/ was made");
        assert!(!keys_db_path_in(&settings).exists(), "{copy_name}: no keys.db was made");
        assert!(
            !settings.join("db").join("keys.db.split-partial").exists(),
            "{copy_name}: no partial file"
        );
        assert!(
            !settings.join("db").join("split.lock").exists(),
            "{copy_name}: refused before the lock"
        );
        let again = split_store_in(&settings).expect_err("still refused");
        assert!(lost(&again), "{again}");

        assert_eq!(crate::db_path_in(&settings), legacy, "the layout's answer is unchanged");
        let read = crate::read_settings_in(&settings).expect_err("a settings read refuses");
        assert!(lost(&read), "{copy_name}: {read}");
        let credentials = crate::CredentialStore::open(
            Some(crate::StoreLocation::new(&settings)),
            crate::CredentialScope::Full,
        )
        .read_all()
        .expect_err("a credential read refuses");
        assert!(credentials.to_string().contains("both MISSING"), "{copy_name}: {credentials}");
        let write = super::open_for_write(&legacy).expect_err("a write-open refuses");
        assert!(lost(&write), "{copy_name}: {write}");
        assert_eq!(
            (untouched(&legacy), untouched(&copy)),
            before,
            "{copy_name}: no file was touched"
        );
    }
}

/// ⚠ **A store born split that lost both files beside its nightly copies is not created again**: `vike-trader secrets
/// init` (the entrypoint's next step after a `NoStore`) would make an EMPTY store, and its nightly copies would age the
/// good ones out of `backups/` in a week. The split refuses too (never `NoStore`), and nothing is created. A fresh box,
/// and one whose `backups/` holds only a store before the split's copies, still initialise.
#[test]
fn a_store_born_split_that_lost_both_files_is_not_created_again_and_a_fresh_box_still_is() {
    let root = tempfile::tempdir().expect("tempdir");
    let settings = root.path().join("settings");
    let dir = settings.to_str().expect("utf-8");
    assert!(crate::create_store(Some(dir)).expect("a store born split").created);
    crate::back_up_store_in(&settings, NIGHT_MS).expect("its nightly copies");
    let (main, keys) = (split_db_path_in(&settings), keys_db_path_in(&settings));
    std::fs::remove_file(&main).expect("settings.db lost");
    std::fs::remove_file(&keys).expect("keys.db lost");

    let init = crate::create_store(Some(dir)).expect_err("`secrets init` refuses");
    assert!(lost(&init), "{init}");
    let split = split_store_in(&settings).expect_err("the split refuses, never NoStore");
    assert!(lost(&split), "{split}");
    assert!(
        !main.exists() && !keys.exists() && !legacy_db_path_in(&settings).exists(),
        "nothing was created"
    );
    assert!(!settings.join("db").join("split.lock").exists(), "refused before the lock");

    let fresh = root.path().join("fresh");
    assert!(crate::create_store(fresh.to_str()).expect("a fresh box").created);
    let pre_split_copies = root.path().join("pre-split-copies");
    plant_copy(&pre_split_copies, "vike.db.2026-12-09");
    assert!(crate::create_store(pre_split_copies.to_str()).expect("no split store's copy").created);
}

/// A store before the split splits as ever: its own nightly copies are `vike.db.<day>`, and no other name in
/// `backups/` (an operator's hand copy, an in-progress copy) is proof of a split.
#[test]
fn a_store_before_the_split_with_its_own_copies_splits_as_ever() {
    let root = tempfile::tempdir().expect("tempdir");
    let settings = before_split(root.path());
    plant_copy(&settings, "vike.db.2026-12-09");
    plant_copy(&settings, "settings.db.partial");
    plant_copy(&settings, "settings.db.before-the-restore");
    let legacy = legacy_db_path_in(&settings);
    let before = untouched(&legacy);

    let split = split_store_in(&settings).expect("the split");
    assert!(matches!(split, StoreSplit::Split(_)), "{split:?}");
    assert!(split_db_path_in(&settings).is_file() && keys_db_path_in(&settings).is_file());
    assert_eq!(untouched(&legacy), before, "vike.db is only read");
}

/// Leave `keys` as a key writer killed inside a commit leaves it (a stamped journal beside a file the transaction already
/// wrote into), the way `crate::db::test_support`'s `plant_hot_journal` leaves a store's; answers the journal.
fn plant_hot_keys_journal(keys: &Path) -> PathBuf {
    let journal = PathBuf::from(format!("{}-journal", keys.display()));
    let twin = keys.with_extension("hot-twin");
    std::fs::copy(keys, &twin).expect("the twin");
    {
        let conn = rusqlite::Connection::open(&twin).expect("open the twin");
        conn.execute_batch(
            "PRAGMA cache_size = 1;
             BEGIN IMMEDIATE;
             CREATE TABLE killed_writer_filler (x TEXT);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5000)
             INSERT INTO killed_writer_filler SELECT hex(zeroblob(200)) FROM n;",
        )
        .expect("a write big enough to spill to the file");
        std::fs::copy(&twin, keys).expect("keys.db as the kill left it");
        std::fs::copy(format!("{}-journal", twin.display()), &journal).expect("its journal");
    }
    std::fs::remove_file(&twin).expect("the twin goes");
    journal
}

/// ⚠ **A killed key writer's `keys.db` journal**: a read that may write in `settings/db` replays it by itself and
/// answers, and so does the split (settings.db opened read-write, keys.db attached). A reader that may NOT write there
/// (a fenced daemon, a read-only bind) is refused with the words that name `vike-trader secrets split`, and changes no
/// byte.
#[test]
fn a_hot_keys_db_journal_is_replayed_by_a_writable_read_and_the_split_and_named_to_a_reader_that_may_not_write()
 {
    let root = tempfile::tempdir().expect("tempdir");
    let settings = root.path().join("settings");
    crate::create_store(Some(settings.to_str().expect("utf-8"))).expect("a store born split");
    let (main, keys) = (split_db_path_in(&settings), keys_db_path_in(&settings));

    let journal = plant_hot_keys_journal(&keys);
    super::open_for_values(&main).expect("a read that may write replays it and answers");
    assert!(!journal.exists(), "the read replayed and removed the journal");

    let journal = plant_hot_keys_journal(&keys);
    assert_eq!(split_store_in(&settings).expect("the split replays it"), StoreSplit::AlreadySplit);
    assert!(!journal.exists(), "the split replayed and removed the journal");

    #[cfg(unix)]
    a_reader_that_may_not_write_is_told_the_split(&main, &keys);
}

/// The read-only half of the test above: `keys.db`, its journal and `settings/db` made read-only. Skips LOUDLY where
/// mode bits do not take (a run as root), as the integration suite's read-only cases do.
#[cfg(unix)]
fn a_reader_that_may_not_write_is_told_the_split(main: &Path, keys: &Path) {
    use std::os::unix::fs::PermissionsExt;

    /// Gives the folder back to the temp tree's own removal, whatever the test did.
    struct Writable(PathBuf);
    impl Drop for Writable {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
        }
    }

    let journal = plant_hot_keys_journal(keys);
    let dir = keys.parent().expect("settings/db").to_path_buf();
    let _writable = Writable(dir.clone());
    for (path, mode) in [(keys, 0o444), (journal.as_path(), 0o444), (dir.as_path(), 0o555)] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
    }
    if std::fs::OpenOptions::new().append(true).open(keys).is_ok() {
        eprintln!(
            "SKIP: this process ignores mode bits (root), so the read-only shape cannot be built here"
        );
        return;
    }
    let before = (std::fs::read(keys).expect("keys.db"), std::fs::read(&journal).expect("journal"));

    let refused =
        super::open_for_values(main).expect_err("a reader that may not write cannot replay it");
    assert!(
        matches!(refused.kind, StoreErrorKind::ReadOnlyRollback) && refused.path == keys,
        "{refused}"
    );
    let text = refused.to_string();
    assert!(
        text.contains("`vike-trader secrets split` replays it")
            && !text.contains("secrets ls` is enough"),
        "names the command that repairs keys.db: {text}"
    );
    let after = (std::fs::read(keys).expect("keys.db"), std::fs::read(&journal).expect("journal"));
    assert!(after == before, "a reader that may not write changed a byte");
}

/// A split store, split from `vike.db` or born split, is unchanged by its own nightly copies: every start finds it
/// split.
#[test]
fn a_split_store_beside_its_nightly_copies_is_already_split() {
    let root = tempfile::tempdir().expect("tempdir");
    let settings = before_split(root.path());
    assert!(matches!(split_store_in(&settings).expect("the split"), StoreSplit::Split(_)));
    plant_copy(&settings, "settings.db.2026-12-20");
    plant_copy(&settings, "keys.db.2026-12-20");
    assert_eq!(split_store_in(&settings).expect("the next start"), StoreSplit::AlreadySplit);

    let born = root.path().join("born");
    crate::create_store(Some(born.to_str().expect("utf-8"))).expect("a store born split");
    plant_copy(&born, "settings.db.2026-12-20");
    assert_eq!(split_store_in(&born).expect("a start"), StoreSplit::AlreadySplit);
}

const HUB_SECRET: &str = "split-hub-key-secret-1a2b";
const DEVICE_SECRET: &str = "split-device-private-3c4d";
const INVITE_SECRET: &str = "split-invite-secret-5e6f";
const SECRETS: [&str; 3] = [HUB_SECRET, DEVICE_SECRET, INVITE_SECRET];

/// Row 1.3's three secrets (a hub key, a device's private key, an invitation's secret) planted in `vike.db` by SQL, as
/// a store before the split held them.
fn plant_moved_secrets(legacy: &Path) {
    let conn = rusqlite::Connection::open(legacy).expect("vike.db");
    conn.execute_batch(&format!(
        "{}{}
         INSERT INTO hub_key (name, value) VALUES ('SPLIT_TEST_HUB_KEY', '{HUB_SECRET}');
         INSERT INTO device_key (key_id, person, device, private_key, created_ms)
             VALUES ('nk-split', 'owner', 'pc', CAST('{DEVICE_SECRET}' AS BLOB), 1);
         INSERT INTO access_invite (id, person, role, auth_secret, expires_ms)
             VALUES ('inv-split', 'owner', 'observe', CAST('{INVITE_SECRET}' AS BLOB), 1);",
        crate::access::secret_ddl_in("device_key", "main"),
        crate::access::secret_ddl_in("access_invite", "main"),
    ))
    .expect("row 1.3's secrets in the store before the split");
}

/// Whether the file's bytes hold `needle`.
fn holds(path: &Path, needle: &str) -> bool {
    let bytes = std::fs::read(path).expect("the file");
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// A store before the split holding row 1.3's secrets, split as far as its copy (the two partial files, built): the
/// settings directory, `settings.db`, `keys.db` and the two partials.
struct Copied {
    settings: PathBuf,
    legacy: PathBuf,
    main: PathBuf,
    keys: PathBuf,
    main_part: PathBuf,
    keys_part: PathBuf,
}

fn copied(root: &Path) -> Copied {
    let settings = before_split(root);
    let legacy = legacy_db_path_in(&settings);
    plant_moved_secrets(&legacy);
    let (main, keys) = (split_db_path_in(&settings), keys_db_path_in(&settings));
    let main_part = PathBuf::from(format!("{}.split-partial", main.display()));
    let keys_part = PathBuf::from(format!("{}.split-partial", keys.display()));
    std::fs::create_dir_all(settings.join("rows")).expect("rows/");
    super::split::build(&legacy, &main_part, &keys_part).expect("the copy");
    Copied { settings, legacy, main, keys, main_part, keys_part }
}

/// ⚠ **A split killed right after its copy leaves no secret in `rows/`**: row 1.3's tables go to `keys.db`'s partial
/// whole and into `settings.db`'s with the marker in each secret column. A kill between the two renames then leaves
/// `keys.db` and that partial, the kill's own trace: the next run (no nightly copy of a split store) removes it and
/// builds the split again, keeping `keys.db` (what it builds): each secret in `keys.db` alone, and a read finds the
/// hub key.
#[test]
fn a_split_killed_after_its_copy_leaves_no_secret_in_rows_and_the_next_run_finishes_it() {
    let root = tempfile::tempdir().expect("tempdir");
    let c = copied(root.path());
    for secret in SECRETS {
        assert!(!holds(&c.main_part, secret), "the partial in rows/ holds no secret: {secret}");
        assert!(holds(&c.keys_part, secret), "keys.db's partial holds it: {secret}");
    }

    std::fs::rename(&c.keys_part, &c.keys).expect("the first rename, then the kill");
    let before = untouched(&c.legacy);
    assert!(matches!(split_store_in(&c.settings).expect("built again"), StoreSplit::Split(_)));
    assert!(c.main.is_file() && c.keys.is_file(), "the split store");
    assert!(!c.main_part.exists() && !c.keys_part.exists(), "no partial is left");
    assert_eq!(untouched(&c.legacy), before, "vike.db is only read");
    for secret in SECRETS {
        assert!(!holds(&c.main, secret), "settings.db never held it: {secret}");
        assert!(holds(&c.keys, secret), "keys.db holds it: {secret}");
    }
    let conn = super::open_for_moved(&c.main).expect("a read of the moved tables");
    let hub: String = conn
        .query_row("SELECT value FROM hub_key WHERE name = 'SPLIT_TEST_HUB_KEY'", [], |r| r.get(0))
        .expect("the hub key");
    assert_eq!(hub, HUB_SECRET);
}

/// ⚠ **A `keys.db` without `settings.db` is built over only beside the kill's own partial, only with no nightly copy
/// of a split store, and only when it is exactly what the split builds**: with no partial (a finished split, then
/// `settings.db` lost: its rows may be newer than `vike.db`, and no copy says otherwise) it is a lost `settings.db`
/// (`SettingsDbMissing`), and so is one beside a split store's copy; a `keys.db` that differs (a rotated hub key) is
/// `SplitKeysLeftover`. Each way `keys.db` keeps its bytes, no `settings.db` appears and no partial is left.
#[test]
fn a_keys_db_without_the_kills_partial_or_beside_a_split_copy_or_that_differs_is_refused() {
    for (case, expected) in [
        ("no partial", "SettingsDbMissing"),
        ("copied", "SettingsDbMissing"),
        ("rotated", "SplitKeysLeftover"),
    ] {
        let root = tempfile::tempdir().expect("tempdir");
        let c = copied(root.path());
        if case == "no partial" {
            assert!(matches!(
                split_store_in(&c.settings).expect("the split"),
                StoreSplit::Split(_)
            ));
            std::fs::remove_file(&c.main).expect("settings.db lost after a finished split");
        } else {
            std::fs::rename(&c.keys_part, &c.keys).expect("the first rename, then the kill");
        }
        if case == "rotated" {
            rusqlite::Connection::open(&c.keys)
                .and_then(|k| k.execute_batch("UPDATE hub_key SET value = 'rotated-since';"))
                .expect("a hub key rotated in keys.db");
        } else if case == "copied" {
            plant_copy(&c.settings, "keys.db.2026-12-20");
        }
        let before = std::fs::read(&c.keys).expect("keys.db");

        let refused = split_store_in(&c.settings).expect_err(case);
        let kind = match refused.kind {
            StoreErrorKind::SplitKeysLeftover => "SplitKeysLeftover",
            StoreErrorKind::SettingsDbMissing => "SettingsDbMissing",
            _ => "another",
        };
        assert_eq!(kind, expected, "{case}: {refused}");
        assert_eq!(std::fs::read(&c.keys).expect("keys.db"), before, "{case}: keys.db untouched");
        assert!(!c.main.exists(), "{case}: no settings.db");
        assert!(!c.main_part.exists() && !c.keys_part.exists(), "{case}: no partial is left");
    }
}

/// ⚠ **The check refuses a `keys.db` that lacks a moved secret or holds a wrong one**: `settings.db`'s copy holds only
/// the marker, so the secret compared with `vike.db` is `keys.db`'s; the refusal names the table.
#[test]
fn the_check_refuses_a_keys_db_that_lacks_a_moved_secret_or_holds_a_wrong_one() {
    for (table, change) in [
        ("hub_key", "DELETE FROM hub_key;"),
        ("device_key", "UPDATE device_key SET private_key = CAST('wrong' AS BLOB);"),
        ("access_invite", "UPDATE access_invite SET auth_secret = CAST('wrong' AS BLOB);"),
    ] {
        let root = tempfile::tempdir().expect("tempdir");
        let c = copied(root.path());
        super::split::verify(&c.main_part, &c.keys_part, &c.legacy).expect("the copy as built");
        rusqlite::Connection::open(&c.keys_part)
            .and_then(|k| k.execute_batch(change))
            .expect("keys.db changed");
        let refused = super::split::verify(&c.main_part, &c.keys_part, &c.legacy).expect_err(table);
        assert!(
            matches!(&refused.kind, StoreErrorKind::SplitDiverged { table: t, .. } if t.as_str() == table),
            "{table}: {refused}"
        );
    }
}

/// ⚠ **The move's check refuses a `keys.db` that lacks a moved value or holds a wrong one** (decision 0054's amendment
/// of 2026-12-26): before any plain `credential` value is overwritten, `credential_values_differ` compares it, its notes
/// and its row id with the copy in `keys.db`; a difference answers `credential` and names no value.
#[test]
fn the_move_check_refuses_a_keys_db_that_lacks_a_moved_value_or_holds_a_wrong_one() {
    const PLAIN: &str = "move-check-plain-test-value";
    let root = tempfile::tempdir().expect("tempdir");
    let settings = root.path().join("settings");
    crate::create_store(Some(settings.to_str().expect("utf-8"))).expect("a store born split");
    // A plain connection lays no key trigger, so the value stays in its row, as before the amendment.
    let conn = rusqlite::Connection::open(split_db_path_in(&settings)).expect("settings.db");
    conn.execute(
        "ATTACH DATABASE ?1 AS keys",
        [keys_db_path_in(&settings).to_string_lossy().as_ref()],
    )
    .expect("keys.db");
    conn.execute(
        "INSERT INTO main.credential (field, value, name, notes) \
         VALUES ('MOVE_CHECK_KEY', ?1, 'MOVE_CHECK_KEY', 'a note')",
        [PLAIN],
    )
    .expect("a plain deployment value");
    let id = conn.last_insert_rowid();
    let copy = "INSERT OR REPLACE INTO keys.credential_value (credential_id, value, notes) \
                SELECT id, value, notes FROM main.credential WHERE name = 'MOVE_CHECK_KEY';";
    conn.execute_batch(copy).expect("the copy");
    let check = |case: &str| {
        super::split::credential_values_differ(&conn, &[id])
            .unwrap_or_else(|e| panic!("{case}: the check: {e}"))
    };
    assert_eq!(check("the right copy"), None, "the right copy passes");

    for (case, change) in [
        ("lacks", "DELETE FROM keys.credential_value;"),
        ("wrong value", "UPDATE keys.credential_value SET value = 'a-wrong-test-value';"),
        ("wrong notes", "UPDATE keys.credential_value SET notes = NULL;"),
    ] {
        conn.execute_batch(copy).expect("the copy");
        conn.execute_batch(change).expect("keys.db changed");
        let (table, why) = check(case).unwrap_or_else(|| panic!("{case}: refused"));
        assert_eq!(table, "credential", "{case}");
        // secret-absent
        assert!(!why.contains(PLAIN), "{case}: the refusal names no value: {why}");
    }
}
