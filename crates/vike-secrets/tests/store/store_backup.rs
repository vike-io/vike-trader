//! **The settings database's nightly copy and its integrity check** (`vike_secrets::back_up_store_in`,
//! `vike_secrets::check_store_in`; the owner's ruling of 2026-11-23).
//!
//! Over a real store, born split and from before the split alike: the day's copy is a whole store (its rows and its
//! schema version) with the store's own permissions; a second look the same day writes nothing; the copy past the
//! newest seven of each store file is removed while every other file in the folder (an operator's hand copy, an older
//! script's) stays and the store is never touched; and a damaged store file fails the check naming its newest copy,
//! and is not copied.

use std::fs;
use std::path::{Path, PathBuf};

use vike_secrets::{
    STORE_BACKUPS_KEPT, SettingRow, StoreBackup, StoreIntegrity, StoredSettings, back_up_store_in,
    check_store_in, db_path_in,
};

use crate::support::Fixture;

/// An instant inside the UTC day `y-m-d`.
fn on(y: i64, m: u32, d: u32) -> i64 {
    vike_utility::calendar::days_from_civil(y, m, d) * vike_model::MS_PER_DAY + 3_600_000
}

/// Each layout a store is found in: born SPLIT (`rows/settings.db` beside `db/keys.db`, what `secrets init` makes),
/// and BEFORE the split (`db/vike.db`).
const SPLIT: [bool; 2] = [true, false];

/// A project's settings directory holding a store with one settings row and a table of filler pages (so a damaged
/// page is a page of a table, not the header), split or before the split.
fn store(split: bool) -> Fixture {
    let fx = if split { Fixture::empty() } else { Fixture::before_the_split() };
    vike_secrets::plant_settings_rows(
        fx.dir(),
        &StoredSettings {
            settings: vec![SettingRow {
                section: "config".to_string(),
                key: "tradehub_addr".to_string(),
                value: "\"127.0.0.1:17879\"".to_string(),
            }],
            ..Default::default()
        },
    )
    .expect("a store with one settings row");
    fill(&db_path_in(fx.dir()));
    assert_eq!(vike_secrets::keys_db_path_in(fx.dir()).is_file(), split, "the layout asked for");
    fx
}

/// A table of filler pages in the database `db`.
fn fill(db: &Path) {
    rusqlite::Connection::open(db)
        .and_then(|conn| {
            conn.execute_batch(
                "CREATE TABLE filler (id INTEGER PRIMARY KEY, body BLOB); \
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 400) \
                 INSERT INTO filler (body) SELECT randomblob(1000) FROM n;",
            )
        })
        .expect("filler pages");
}

/// The files a copy covers, in its order: the layout's settings database, and a split store's `keys.db`.
fn store_files(settings: &Path) -> Vec<PathBuf> {
    let keys = vike_secrets::keys_db_path_in(settings);
    let mut files = vec![db_path_in(settings)];
    if keys.is_file() {
        files.push(keys);
    }
    files
}

/// A store file's name, the prefix of its dated copies.
fn name_of(db: &Path) -> String {
    db.file_name().expect("a file").to_string_lossy().into_owned()
}

fn backups(settings: &Path) -> PathBuf {
    settings.join("db").join("backups")
}

fn made(outcome: StoreBackup) -> (PathBuf, Vec<PathBuf>) {
    match outcome {
        StoreBackup::Made { copy, removed } => (copy, removed),
        other => panic!("a copy was expected: {other:?}"),
    }
}

/// The store's bytes and its modification time: what "never touched" is measured by.
fn fingerprint(db: &Path) -> (Vec<u8>, std::time::SystemTime) {
    (
        fs::read(db).expect("the store"),
        fs::metadata(db).and_then(|m| m.modified()).expect("its time"),
    )
}

/// The last page of `db` (a page of `filler`) overwritten, as a torn write or a bad sector leaves it.
fn damage_last_page(db: &Path) {
    let mut bytes = fs::read(db).expect("the store");
    let page: i64 = rusqlite::Connection::open(db)
        .and_then(|c| c.query_row("PRAGMA page_size", [], |r| r.get(0)))
        .expect("page size");
    let end = bytes.len();
    bytes[end - usize::try_from(page).expect("a page size")..].fill(0xFF);
    fs::write(db, bytes).expect("damage the store");
}

#[test]
fn the_days_copy_is_a_whole_store_and_a_second_look_writes_nothing() {
    for split in SPLIT {
        let fx = store(split);
        let settings = fx.dir();
        let file = name_of(&db_path_in(settings));
        let (copy, removed) = made(back_up_store_in(settings, on(2026, 11, 23)).expect("the copy"));
        assert_eq!(copy, backups(settings).join(format!("{file}.2026-11-23")), "split={split}");
        assert!(removed.is_empty(), "{removed:?}");
        let conn = rusqlite::Connection::open(&copy).expect("the copy opens");
        let version: i64 =
            conn.query_row("PRAGMA user_version", [], |r| r.get(0)).expect("version");
        assert_eq!(version, vike_secrets::SCHEMA_VERSION);
        let value: String = conn
            .query_row("SELECT value FROM setting WHERE key = 'tradehub_addr'", [], |r| r.get(0))
            .expect("the row");
        assert_eq!(value, "\"127.0.0.1:17879\"");
        let fillers: i64 =
            conn.query_row("SELECT count(*) FROM filler", [], |r| r.get(0)).expect("count");
        assert_eq!(fillers, 400);
        drop(conn);
        for db in store_files(settings) {
            let name = name_of(&db);
            assert!(
                backups(settings).join(format!("{name}.2026-11-23")).is_file(),
                "{name}'s copy"
            );
            assert!(
                !backups(settings).join(format!("{name}.partial")).exists(),
                "no copy in progress is left"
            );
        }

        let later_that_day = on(2026, 11, 23) + 20 * 3_600_000;
        assert_eq!(
            back_up_store_in(settings, later_that_day).expect("a second look"),
            StoreBackup::AlreadyMade(copy)
        );
        assert_eq!(check_store_in(settings).expect("the check"), StoreIntegrity::Sound);
    }
}

/// Each store file keeps the newest seven of its OWN copies: a split store's `settings.db` and `keys.db` each lose
/// their eighth, and no other name (the copies of the `vike.db` a store was split from among them) is touched.
#[test]
fn the_copy_past_the_newest_seven_is_removed_and_the_store_is_never_touched() {
    for split in SPLIT {
        let fx = store(split);
        let settings = fx.dir();
        let folder = backups(settings);
        fs::create_dir_all(&folder).expect("the folder");
        let files = store_files(settings);
        let older: Vec<Vec<PathBuf>> = files
            .iter()
            .map(|db| {
                let name = name_of(db);
                (15..=21).map(|day| folder.join(format!("{name}.2026-11-{day}"))).collect()
            })
            .collect();
        for path in older.iter().flatten() {
            fs::write(path, b"an older copy").expect("plant");
        }
        // Names that are not this code's copies: an operator's hand copy, an older script's, a stray file, and on a
        // split store the nightly copies of the `vike.db` it was split from.
        let mut others: Vec<PathBuf> =
            ["notes.txt", "vike.db.pre-mode-delete-20261013", "vike.db.20261003T000233Z"]
                .iter()
                .map(|name| folder.join(name))
                .collect();
        if split {
            others.extend((15..=21).map(|day| folder.join(format!("vike.db.2026-11-{day}"))));
            others.push(folder.join("keys.db.pre-split-hand-copy"));
        }
        for path in &others {
            fs::write(path, b"not a nightly copy").expect("plant");
        }
        let before: Vec<_> = files.iter().map(|db| fingerprint(db)).collect();

        let (copy, removed) = made(back_up_store_in(settings, on(2026, 11, 23)).expect("the copy"));
        let oldest: Vec<PathBuf> = older.iter().map(|copies| copies[0].clone()).collect();
        assert_eq!(removed, oldest, "split={split}: each file's eighth, the oldest, goes");
        for copies in &older {
            assert!(!copies[0].exists());
            assert_eq!(
                copies.len(),
                STORE_BACKUPS_KEPT,
                "seven planted, so the new one makes eight"
            );
            for kept in &copies[1..] {
                assert!(kept.is_file(), "{} stays", kept.display());
            }
        }
        for db in &files {
            let name = name_of(db);
            assert!(folder.join(format!("{name}.2026-11-23")).is_file(), "{name}'s new copy");
        }
        assert!(copy.is_file());
        for other in &others {
            let kept = fs::read(other).expect("untouched");
            assert_eq!(kept, b"not a nightly copy", "{}", other.display());
        }
        let after: Vec<_> = files.iter().map(|db| fingerprint(db)).collect();
        assert_eq!(after, before, "split={split}: the store is never touched");
    }
}

/// A damaged store file fails the check naming ITS newest copy and is not copied: the settings database in either
/// layout, and a split store's `keys.db`.
#[test]
fn a_damaged_store_fails_the_check_naming_the_newest_copy_and_is_not_copied() {
    for (split, damaged_keys) in [(true, false), (true, true), (false, false)] {
        let case = format!("split={split} keys.db={damaged_keys}");
        let fx = store(split);
        let settings = fx.dir();
        let db = if damaged_keys {
            vike_secrets::keys_db_path_in(settings)
        } else {
            db_path_in(settings)
        };
        if damaged_keys {
            fill(&db);
        }
        made(back_up_store_in(settings, on(2026, 11, 22)).expect("yesterday's copy"));
        let copy = backups(settings).join(format!("{}.2026-11-22", name_of(&db)));
        let copy_bytes = fs::read(&copy).expect("the copy");

        damage_last_page(&db);

        let StoreIntegrity::Damaged(damage) = check_store_in(settings).expect("the check runs")
        else {
            panic!("{case}: a damaged store passed its check");
        };
        assert!(!damage.findings.is_empty());
        assert_eq!(damage.restore_from.as_ref(), Some(&copy), "{case}: the copy to restore from");

        let StoreBackup::Damaged(again) =
            back_up_store_in(settings, on(2026, 11, 23)).expect("a look")
        else {
            panic!("{case}: a damaged store was copied");
        };
        assert_eq!(again.restore_from.as_ref(), Some(&copy), "{case}");
        assert!(
            !backups(settings).join(format!("{}.2026-11-23", name_of(&db))).exists(),
            "{case}: no copy of a damaged store"
        );
        assert_eq!(
            fs::read(&copy).expect("the copy"),
            copy_bytes,
            "the sound copy stays as it was"
        );
    }
}

#[test]
fn a_store_that_is_no_database_fails_the_check_and_names_no_copy_before_the_first() {
    let fx = store(true);
    let db = db_path_in(fx.dir());
    let mut bytes = fs::read(&db).expect("the store");
    bytes[..100].fill(0x5A);
    fs::write(&db, bytes).expect("damage the header");
    let StoreIntegrity::Damaged(damage) = check_store_in(fx.dir()).expect("the check runs") else {
        panic!("a file that is no database passed its check");
    };
    assert_eq!(damage.restore_from, None, "no copy exists yet");
}

#[cfg(unix)]
#[test]
fn the_copy_carries_the_stores_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let fx = store(true);
    let settings = fx.dir();
    let db = db_path_in(settings);
    let keys = vike_secrets::keys_db_path_in(settings);
    fs::set_permissions(&db, fs::Permissions::from_mode(0o640)).expect("chmod");
    fs::set_permissions(&keys, fs::Permissions::from_mode(0o600)).expect("chmod keys.db");
    let (copy, _) = made(back_up_store_in(settings, on(2026, 11, 23)).expect("the copy"));
    let mode = |path: &Path| fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode(&copy), mode(&db), "the store's own mode");
    // Each file's copy carries its OWN file's mode: `keys.db`'s is not `settings.db`'s.
    let keys_copy = backups(settings).join("keys.db.2026-11-23");
    assert_eq!(mode(&keys_copy), mode(&keys), "keys.db's copy carries keys.db's mode");
    assert_eq!(mode(&backups(settings)), 0o700, "the folder is private");
}

/// A split store's `keys.db` is copied beside its `settings.db`, a whole `keys.db` at its own schema version. the CI box,
/// 2026-12-10 to 2026-12-11: the in-progress copy was checked as a settings store and refused every night.
#[test]
fn a_split_stores_keys_db_is_copied_too() {
    let fx = Fixture::empty();
    assert!(fx.init().created, "a store born split");
    made(back_up_store_in(fx.dir(), on(2026, 12, 11)).expect("both copies"));
    let dir = backups(fx.dir());
    let keys = dir.join("keys.db.2026-12-11");
    assert!(dir.join("settings.db.2026-12-11").is_file(), "settings.db's copy");
    assert!(keys.is_file(), "keys.db's copy");
    assert!(!dir.join("keys.db.partial").exists(), "no copy left half-made");
    let version: i64 = rusqlite::Connection::open(&keys)
        .and_then(|c| c.query_row("PRAGMA user_version", [], |r| r.get(0)))
        .expect("the copy's version");
    assert_eq!(version, vike_secrets::KEYS_SCHEMA_VERSION);
}
