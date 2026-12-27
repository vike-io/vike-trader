//! **Row 1.2: the settings store split into `rows/settings.db` and `db/keys.db`, `vike.db` left as it was**
//! (`vike_secrets::split_store_in`; `crates/vike-secrets/src/db/mirror.rs`'s module doc is the contract, and its
//! `MIRROR_TO_LEGACY` is OFF since 2026-12-11).
//!
//! Over a store as a box held it before the split (an account's two keys, a venue-named deployment row, a project
//! key, the archive download's AWS key the datahub reads by name, the pager's chat id, Polymarket's SECRET proxy
//! field): the split COPIES it (vike.db's bytes unchanged), `settings.db` never holds a key's bytes and `keys.db` holds
//! them (decision 0054's amendment of 2026-12-26: the project's own keys too), a full handle reads every value back, a
//! `NoVenueKeys` handle reads the non-secret deployment row and still sees the account's key as present, and a second
//! run finds it split. A store split before that amendment moves its plain project keys at the next start (copy,
//! check, then the marker). After the split no writer's change reaches `vike.db`
//! (a table created after the split included) and nothing compares it: a change an older build makes there is
//! neither refused nor carried; a killed split's partial files are removed by the next run, and a `keys.db`
//! without its `settings.db` is refused, never rebuilt from `vike.db`. A store created now is born split, with no
//! `vike.db`.

use std::path::{Path, PathBuf};

use vike_model::AccountTier;
use vike_secrets::venue_setting::SettingTier;
use vike_secrets::{
    CredentialKeyScope, CredentialOwner, CredentialScope, CredentialUpsertIntent, StoreErrorKind,
    StoreSplit, StoreTable, split_store_in,
};
use vike_venues::credential_keys::{
    ARCHIVE_DOWNLOAD_KEYS, FINNHUB_API_KEY, STORE_KEYS_OUTSIDE_THE_GRID,
};
use vike_venues::venue_fields::SOCKS_PROXY;

use crate::support::fixture::Fixture;
use crate::support::store::{scoped_store_in, store_in};

const API_KEY: &str = "split-api-key-value-4f1a";
const API_SECRET: &str = "split-api-secret-value-7c2b";
const BROKER: &str = "split-broker-code-value-9d3e";
const PAGER: &str = "split-pager-token-value-2a5f";
const ARCHIVE: &str = "split-archive-aws-value-6b8c";
const PROXY: &str = "socks5://split-user:split-proxy-pass-3e4d@<host>:1080";
const CHAT: &str = "split-chat-id-value-8a1c";

/// The pager's chat id, a deployment name `STORE_KEYS_OUTSIDE_THE_GRID` declares non-secret (spelled through it).
fn chat_id_name() -> &'static str {
    STORE_KEYS_OUTSIDE_THE_GRID
        .iter()
        .find(|(_, reader, secret)| *reader == "vike-alerting" && !secret)
        .map(|(name, ..)| *name)
        .expect("the pager's chat id")
}

/// A store before the split, holding every kind of row the split sorts; answers the account id.
fn before_split() -> (Fixture, i64) {
    let fx = Fixture::before_the_split();
    let id = fx.create_account("bybit", AccountTier::Demo, None);
    owned(
        &fx,
        id,
        &[("API_KEY", API_KEY), ("API_SECRET", API_SECRET)],
        CredentialUpsertIntent::Add,
    );
    fx.write(
        [
            ("BYBIT_BROKER_CODE", BROKER),
            ("PAGER_TOKEN", PAGER),
            (ARCHIVE_DOWNLOAD_KEYS[0], ARCHIVE),
            (chat_id_name(), CHAT),
        ],
        |_| false,
    );
    vike_secrets::set_venue_setting_in_unjournalled(
        fx.dir(),
        "polymarket",
        None,
        &SOCKS_PROXY,
        PROXY,
    )
    .expect("the proxy field");
    (fx, id)
}

fn owned(fx: &Fixture, id: i64, fields: &[(&str, &str)], intent: CredentialUpsertIntent) {
    let rows: Vec<(String, String)> =
        fields.iter().map(|(f, v)| ((*f).to_string(), (*v).to_string())).collect();
    vike_secrets::save_owned_credentials_unjournalled(
        fx.dir(),
        &CredentialOwner::Account(id),
        &rows,
        intent,
    )
    .expect("the account's keys");
}

fn holds(path: &Path, needle: &str) -> bool {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
}

fn files(fx: &Fixture) -> (PathBuf, PathBuf, PathBuf) {
    (
        vike_secrets::split_db_path_in(fx.dir()),
        vike_secrets::keys_db_path_in(fx.dir()),
        vike_secrets::legacy_db_path_in(fx.dir()),
    )
}

fn proxy(dir: &Path) -> Option<String> {
    let venues = vike_secrets::venue_setting::load_venue_settings(dir).expect("the venue settings");
    venues.get("polymarket")?.get(SettingTier::Any, &SOCKS_PROXY).map(str::to_string)
}

#[test]
fn a_store_is_copied_into_settings_and_keys_and_vike_db_is_only_read() {
    let (fx, id) = before_split();
    let (settings, keys, legacy) = files(&fx);
    let before = std::fs::read(&legacy).expect("vike.db");

    let split = split_store_in(fx.dir()).expect("the split");
    let StoreSplit::Split(tables) = &split else { panic!("not a split: {split:?}") };
    assert!(tables.iter().any(|(t, n)| t == "credential" && *n == 6), "{tables:?}");
    assert_eq!(std::fs::read(&legacy).expect("vike.db"), before, "vike.db is only read");
    // A project key and the archive pair are keys too (decision 0054's amendment of 2026-12-26).
    for secret in [API_KEY, API_SECRET, BROKER, PROXY, PAGER, ARCHIVE] {
        assert!(!holds(&settings, secret), "settings.db never holds a key's bytes: {secret}");
        assert!(holds(&keys, secret), "keys.db holds it: {secret}");
    }
    assert!(
        holds(&settings, CHAT) && !holds(&keys, CHAT),
        "a deployment row the table declares non-secret stays in its row"
    );

    let name = vike_secrets::account_credential_name("bybit", id, "API_KEY");
    let all = store_in(fx.dir()).read_all().expect("a full read").secrets.into_map();
    assert_eq!(all.get(&name).map(String::as_str), Some(API_KEY));
    assert_eq!(all.get("BYBIT_BROKER_CODE").map(String::as_str), Some(BROKER));
    assert_eq!(all.get("PAGER_TOKEN").map(String::as_str), Some(PAGER));
    assert_eq!(all.get(ARCHIVE_DOWNLOAD_KEYS[0]).map(String::as_str), Some(ARCHIVE));
    let narrow = scoped_store_in(fx.dir(), CredentialScope::NoVenueKeys);
    let deployment = narrow.read_all().expect("a narrow read").secrets.into_map();
    assert_eq!(deployment.get(chat_id_name()).map(String::as_str), Some(CHAT));
    assert_ne!(
        deployment.get("PAGER_TOKEN").map(String::as_str),
        Some(PAGER),
        "a handle that never opens keys.db never reads a value held there"
    );
    assert!(!deployment.contains_key(&name) && !deployment.contains_key("BYBIT_BROKER_CODE"));
    let present = narrow.present_names(&CredentialKeyScope::of([name.as_str()])).expect("presence");
    assert!(present.contains(&name), "a NoVenueKeys handle still sees the key is there");
    assert_eq!(
        proxy(fx.dir()).as_deref(),
        Some(PROXY),
        "the venue clients' read puts the secret field back"
    );

    let again = split_store_in(fx.dir()).expect("the next start");
    assert_eq!(again, StoreSplit::AlreadySplit, "nothing compares vike.db with the mirror off");
    assert_eq!(
        std::fs::read(&legacy).expect("vike.db"),
        before,
        "the next start writes nothing there"
    );
}

#[test]
fn no_write_after_the_split_reaches_vike_db_and_the_store_reads_every_one() {
    const ROTATED: &str = "split-rotated-key-value-8e9f";
    const OKX_BROKER: &str = "split-okx-broker-value-1c2d";
    const NEW_PROXY: &str = "socks5://split-user:split-new-pass-5f6a@<host>:1080";
    const NEW_DEPLOYMENT: &str = "split-new-deployment-value-4b7e";
    let (fx, id) = before_split();
    split_store_in(fx.dir()).expect("the split");
    let (settings, keys, legacy) = files(&fx);
    let at_the_split = untouched(&legacy);

    owned(&fx, id, &[("API_KEY", ROTATED)], CredentialUpsertIntent::Replace);
    // A deployment name the table does not declare non-secret is a key (fail closed).
    fx.write([("OKX_BROKER_CODE", OKX_BROKER), ("NEW_DEPLOYMENT_ROW", NEW_DEPLOYMENT)], |_| false);
    vike_secrets::retire_credential_in_store_unjournalled(
        fx.dir(),
        StoreTable::Credential,
        "PAGER_TOKEN",
    )
    .expect("the retire");
    vike_secrets::set_venue_setting_in_unjournalled(
        fx.dir(),
        "polymarket",
        None,
        &SOCKS_PROXY,
        NEW_PROXY,
    )
    .expect("the proxy field");
    let code = vike_secrets::strategy_code::strategy_code_for(fx.dir(), "mount-a", "ma_cross")
        .expect("a code");
    // A table the store did not have at the split, created by its writer after it.
    vike_secrets::order_client_id_sessions::raise_order_client_id_session(
        fx.dir(),
        "session-1",
        7,
        1_000,
    )
    .expect("a session row");

    assert_eq!(untouched(&legacy), at_the_split, "no write reached vike.db, not even its mtime");
    let check = split_store_in(fx.dir()).expect("the next start");
    assert_eq!(check, StoreSplit::AlreadySplit, "nothing compares vike.db with the mirror off");
    assert_eq!(untouched(&legacy), at_the_split, "nor did the next start");
    for secret in [ROTATED, OKX_BROKER, NEW_PROXY, NEW_DEPLOYMENT] {
        assert!(!holds(&settings, secret), "settings.db never holds it: {secret}");
        assert!(holds(&keys, secret), "keys.db does: {secret}");
        assert!(!holds(&legacy, secret), "vike.db, left as it was, does not: {secret}");
    }

    // The store itself reads every write.
    let name = vike_secrets::account_credential_name("bybit", id, "API_KEY");
    let read = store_in(fx.dir()).read_all().expect("a full read").secrets.into_map();
    assert_eq!(read.get(&name).map(String::as_str), Some(ROTATED));
    assert_eq!(read.get("OKX_BROKER_CODE").map(String::as_str), Some(OKX_BROKER));
    assert_eq!(read.get("NEW_DEPLOYMENT_ROW").map(String::as_str), Some(NEW_DEPLOYMENT));
    assert!(!read.contains_key("PAGER_TOKEN"), "the retire reached it");
    assert_eq!(proxy(fx.dir()).as_deref(), Some(NEW_PROXY));
    let row = vike_secrets::strategy_code::strategy_name_for(fx.dir(), code)
        .expect("read")
        .expect("the code");
    assert_eq!(row.strategy_name, "ma_cross");
    let raw = rusqlite::Connection::open(&settings).expect("raw");
    let session: i64 = raw
        .query_row(
            "SELECT last_sequence FROM order_client_id_session WHERE session = 'session-1'",
            [],
            |r| r.get(0),
        )
        .expect("the session row, in settings.db");
    assert_eq!(session, 7);
    let in_legacy: bool = rusqlite::Connection::open(&legacy)
        .expect("raw")
        .query_row(
            "SELECT count(*) > 0 FROM sqlite_master WHERE name = 'order_client_id_session'",
            [],
            |r| r.get(0),
        )
        .expect("vike.db's tables");
    assert!(!in_legacy, "a table created after the split has no twin in vike.db");
}

/// With the mirror off `vike.db` is compared no more: a change an older build makes there after the split is not
/// refused, not carried into the store, and not undone.
#[test]
fn a_change_in_vike_db_after_the_split_is_neither_refused_nor_carried() {
    let (fx, _) = before_split();
    split_store_in(fx.dir()).expect("the split");
    let (settings, _, legacy) = files(&fx);
    rusqlite::Connection::open(&legacy)
        .expect("an older build's connection")
        .execute(
            "UPDATE credential SET notes = 'an older build was here' WHERE name = 'PAGER_TOKEN'",
            [],
        )
        .expect("its write");
    let before = untouched(&legacy);

    let started = split_store_in(fx.dir()).expect("the next start is not refused");
    assert_eq!(started, StoreSplit::AlreadySplit);
    assert_eq!(untouched(&legacy), before, "vike.db is left as the older build left it");
    let notes: Option<String> = rusqlite::Connection::open(&settings)
        .expect("raw")
        .query_row("SELECT notes FROM credential WHERE name = 'PAGER_TOKEN'", [], |r| r.get(0))
        .expect("the row");
    assert_ne!(notes.as_deref(), Some("an older build was here"), "nor carried into settings.db");
}

#[test]
fn a_killed_splits_partial_files_are_removed_by_the_next_run() {
    let (fx, _) = before_split();
    let (settings, keys, _) = files(&fx);
    std::fs::create_dir_all(fx.dir().join("rows")).expect("rows/");
    let partial = |p: &Path| PathBuf::from(format!("{}.split-partial", p.display()));
    std::fs::write(partial(&settings), b"half a file").expect("a partial");
    std::fs::write(partial(&keys), b"half a file").expect("a partial");

    let split = split_store_in(fx.dir()).expect("the split");
    assert!(matches!(split, StoreSplit::Split(_)), "{split:?}");
    assert!(!partial(&settings).exists() && !partial(&keys).exists());
}

/// ⚠ **A split store that LOST its `settings.db` is refused by every opener, never read from or rebuilt from
/// `vike.db`**: `vike.db` stopped at the switch, and a split rebuilt from it passed the key check (no key rotated since)
/// and rolled every setting, account and `policy.*` row back, while every reader read it through `db_path_in`. Now the
/// layout's path is the missing `settings.db`, and the split, a credential read, a settings read and `secrets init`'s
/// creation each refuse with `SettingsDbMissing`, `vike.db` there and not; nothing is created, neither file is
/// touched, and the refusal names the nightly copies. A first install (no file at all) is still nothing to split, the
/// split creates nothing there, and `secrets init` creates the store.
#[test]
fn a_keys_db_without_its_settings_db_is_refused_by_every_opener_and_nothing_is_rebuilt() {
    let first = Fixture::empty();
    assert_eq!(split_store_in(first.dir()).expect("a first install"), StoreSplit::NoStore);
    assert!(!first.dir().join("db").exists(), "a first install's split creates nothing");
    assert!(first.init().created, "a first install initialises");

    let (fx, _) = before_split();
    let (settings, keys, legacy) = files(&fx);
    split_store_in(fx.dir()).expect("the split");
    std::fs::remove_file(&settings).expect("settings.db lost");
    let before = (untouched(&legacy), std::fs::read(&keys).expect("keys.db"));
    let missing =
        |e: &vike_secrets::StoreError| matches!(e.kind, StoreErrorKind::SettingsDbMissing);

    assert_eq!(vike_secrets::db_path_in(fx.dir()), settings, "the layout's path, never vike.db");
    let refused = split_store_in(fx.dir()).expect_err("the split refuses");
    assert!(missing(&refused), "{refused}");
    assert!(refused.to_string().contains("settings/db/backups/"), "names the cure: {refused}");
    let read = vike_secrets::read_settings_in(fx.dir()).expect_err("a settings read refuses");
    assert!(missing(&read), "{read}");
    let credentials = store_in(fx.dir()).read_all().expect_err("a credential read refuses");
    assert!(credentials.to_string().contains("MISSING"), "{credentials}");
    assert!(!settings.exists(), "nothing was rebuilt from vike.db");
    assert_eq!(
        (untouched(&legacy), std::fs::read(&keys).expect("keys.db")),
        before,
        "neither file was touched"
    );

    std::fs::remove_file(&legacy).expect("no vike.db either");
    let refused = split_store_in(fx.dir()).expect_err("still refused, never NoStore");
    assert!(missing(&refused), "{refused}");
    let init = vike_secrets::create_store(fx.dir().to_str()).expect_err("`secrets init` refuses");
    assert!(missing(&init), "{init}");
    assert!(!settings.exists() && !legacy.exists(), "init created nothing");
    assert_eq!(std::fs::read(&keys).expect("keys.db"), before.1, "keys.db untouched");
}

#[test]
fn a_store_created_now_is_born_split_with_no_vike_db() {
    let fx = Fixture::empty();
    assert!(fx.init().created, "vike-trader secrets init's creator");
    let (settings, keys, legacy) = files(&fx);
    assert!(settings.is_file() && keys.is_file() && !legacy.exists());
    let id = fx.create_account("bybit", AccountTier::Demo, None);
    owned(&fx, id, &[("API_KEY", API_KEY)], CredentialUpsertIntent::Add);
    fx.write([("BYBIT_BROKER_CODE", BROKER), ("PAGER_TOKEN", PAGER)], |_| false);
    assert!(!holds(&settings, API_KEY) && holds(&keys, API_KEY));
    assert!(
        !holds(&settings, BROKER) && holds(&keys, BROKER),
        "a venue-named deployment row is a key"
    );
    let name = vike_secrets::account_credential_name("bybit", id, "API_KEY");
    let all = store_in(fx.dir()).read_all().expect("a full read").secrets.into_map();
    assert_eq!(all.get(&name).map(String::as_str), Some(API_KEY));
    // The declared-name read and the presence read agree, name for name, under each scope.
    let declared = CredentialKeyScope::of(["BYBIT_BROKER_CODE", "PAGER_TOKEN"]);
    let full = store_in(fx.dir()).read(&declared).expect("a declared read").into_map();
    assert_eq!(full.get("BYBIT_BROKER_CODE").map(String::as_str), Some(BROKER));
    assert_eq!(full.get("PAGER_TOKEN").map(String::as_str), Some(PAGER));
    let present = scoped_store_in(fx.dir(), CredentialScope::NoVenueKeys)
        .present_names(&declared)
        .expect("presence");
    assert!(present.contains("BYBIT_BROKER_CODE") && present.contains("PAGER_TOKEN"));
    assert!(!legacy.exists(), "no mirror without a vike.db");
    assert_eq!(split_store_in(fx.dir()).expect("nothing to split"), StoreSplit::AlreadySplit);
}

/// Every table of the file at `path` with its row count, by name.
fn row_counts(path: &Path) -> Vec<(String, i64)> {
    let conn = rusqlite::Connection::open(path).expect("open");
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
        .expect("the tables");
    tables
        .into_iter()
        .map(|t| {
            let n = conn
                .query_row(&format!("SELECT count(*) FROM \"{t}\""), [], |r| r.get(0))
                .unwrap_or_else(|e| panic!("{t}: {e}"));
            (t, n)
        })
        .collect()
}

/// ⚠ **A store split before decision 0054's amendment of 2026-12-26 moves its plain project keys at the next start:
/// copy, check, then the marker.** Planted as an older build left them in `settings.db`: a project key with notes,
/// the archive pair, a retired key, a leftover no table knows (fail closed), the pager's chat id (declared
/// non-secret) and a blank key. The start copies each secret's value and notes into `keys.db` by row id and writes
/// `IN_KEYS` over it, notes NULL; the chat id and the blank row stay as they were, no row of any table goes, a full
/// read answers every value, and the answer names what moved and no value. The start after answers `AlreadySplit` and
/// changes no byte.
#[test]
fn a_split_stores_plain_project_keys_move_into_keys_db_copy_check_then_marker() {
    let fx = Fixture::empty();
    assert!(fx.init().created, "a store born split");
    let (settings, keys, _) = files(&fx);
    let secrets: [(&str, &str, Option<&str>, Option<&str>); 5] = [
        (FINNHUB_API_KEY, "move-finnhub-value-1f2e", Some("move-finnhub-note-3a4b"), None),
        (ARCHIVE_DOWNLOAD_KEYS[0], "move-archive-id-value-5c6d", None, None),
        (ARCHIVE_DOWNLOAD_KEYS[1], "move-archive-secret-value-7e8f", None, None),
        ("RETIRED_PROJECT_KEY", "move-retired-value-9a0b", None, Some("2026-12-01T00:00:00Z")),
        ("LEFTOVER_BUILDER_KEY", "move-leftover-value-1c2d", None, None),
    ];
    let mut ids = Vec::new();
    {
        // An older build's plain connection: no key trigger, so every value lands in its row.
        let raw = rusqlite::Connection::open(&settings).expect("settings.db");
        let insert = "INSERT INTO credential (field, value, name, notes, superseded_at) VALUES (?1, ?2, ?1, ?3, ?4)";
        for (name, value, notes, superseded) in secrets {
            raw.execute(insert, rusqlite::params![name, value, notes, superseded]).expect(name);
            ids.push(raw.last_insert_rowid());
        }
        raw.execute(insert, rusqlite::params![chat_id_name(), CHAT, None::<&str>, None::<&str>])
            .expect("the chat id");
        raw.execute(
            insert,
            rusqlite::params!["BLANK_PROJECT_KEY", "  ", None::<&str>, None::<&str>],
        )
        .expect("a blank key");
    }
    let counts = row_counts(&settings);
    for (_, value, ..) in secrets {
        assert!(holds(&settings, value), "premise: the plain value is in settings.db: {value}");
    }

    let moved = split_store_in(fx.dir()).expect("the start that moves them");
    let mut names: Vec<String> = secrets.iter().map(|s| s.0.to_string()).collect();
    names.sort();
    assert_eq!(moved, StoreSplit::AlreadySplitMoved(names), "{moved}");
    let said = moved.to_string();
    assert!(said.starts_with("moved 5 credential value(s) into keys.db: "), "{said}");

    let in_keys = rusqlite::Connection::open(&keys).expect("keys.db");
    let rows = rusqlite::Connection::open(&settings).expect("settings.db");
    let pair = |conn: &rusqlite::Connection, sql: &str, id: i64| -> (String, Option<String>) {
        conn.query_row(sql, [id], |r| Ok((r.get(0)?, r.get(1)?))).expect("the row")
    };
    for ((name, value, notes, _), id) in secrets.iter().zip(&ids) {
        assert!(!said.contains(value), "the answer names no value: {said}");
        assert_eq!(
            pair(
                &in_keys,
                "SELECT value, notes FROM credential_value WHERE credential_id = ?1",
                *id
            ),
            ((*value).to_string(), notes.map(str::to_string)),
            "{name}: keys.db holds its value and notes"
        );
        assert_eq!(
            pair(&rows, "SELECT value, notes FROM credential WHERE id = ?1", *id),
            (vike_secrets::IN_KEYS.to_string(), None),
            "{name}: settings.db holds the marker"
        );
        assert!(!holds(&settings, value), "{name}: no byte of it is left in settings.db");
    }
    for (name, kept) in [(chat_id_name(), CHAT), ("BLANK_PROJECT_KEY", "  ")] {
        let (id, value): (i64, String) = rows
            .query_row("SELECT id, value FROM credential WHERE name = ?1", [name], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .expect(name);
        assert_eq!(value, kept, "{name} stays in its row");
        let held: i64 = in_keys
            .query_row(
                "SELECT count(*) FROM credential_value WHERE credential_id = ?1",
                [id],
                |r| r.get(0),
            )
            .expect(name);
        assert_eq!(held, 0, "{name}: nothing of it in keys.db");
    }
    drop((in_keys, rows));
    assert_eq!(row_counts(&settings), counts, "no row of any table is deleted");
    let all = store_in(fx.dir()).read_all().expect("a full read").secrets.into_map();
    for (name, value, ..) in secrets.iter().filter(|s| s.3.is_none()) {
        assert_eq!(
            all.get(*name).map(String::as_str),
            Some(*value),
            "{name}: a full read answers it"
        );
    }

    let bytes =
        || (std::fs::read(&settings).expect("settings.db"), std::fs::read(&keys).expect("keys.db"));
    let before = bytes();
    assert_eq!(split_store_in(fx.dir()).expect("the start after"), StoreSplit::AlreadySplit);
    assert!(bytes() == before, "the start after changes no byte");
}

/// `vike.db`'s bytes and its modification time.
fn untouched(path: &Path) -> (Vec<u8>, std::time::SystemTime) {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).expect("vike.db's mtime");
    (std::fs::read(path).expect("vike.db"), modified)
}

/// **`vike.db` is READ-ONLY to the split and every start after it**: an interrupted split (a killed run's partial
/// files, then a run refused by a `keys.db` it cannot vouch for), the split itself and the next start each leave the
/// file byte-identical with its modification time unchanged.
#[test]
fn a_split_an_interrupted_split_and_a_check_leave_vike_db_byte_identical_and_unmodified() {
    let (fx, _) = before_split();
    let (settings, keys, legacy) = files(&fx);
    let before = untouched(&legacy);

    std::fs::create_dir_all(fx.dir().join("rows")).expect("rows/");
    std::fs::write(format!("{}.split-partial", settings.display()), b"a killed run")
        .expect("a partial");
    std::fs::write(format!("{}.split-partial", keys.display()), b"a killed run")
        .expect("a partial");
    std::fs::write(&keys, b"a keys.db the split cannot vouch for").expect("a leftover");
    split_store_in(fx.dir()).expect_err("an interrupted split it cannot finish is refused");
    assert!(!settings.exists(), "nothing was split");
    assert_eq!(untouched(&legacy), before, "the refused split left vike.db as it was");

    std::fs::remove_file(&keys).expect("the planted leftover goes");
    assert!(matches!(split_store_in(fx.dir()).expect("the split"), StoreSplit::Split(_)));
    assert_eq!(untouched(&legacy), before, "the split left vike.db as it was");

    assert_eq!(split_store_in(fx.dir()).expect("the next start"), StoreSplit::AlreadySplit);
    assert_eq!(untouched(&legacy), before, "the next start left vike.db as it was");
}

// ---------------------------------------------------------------------------------------------
// Row 1.3: the hub keys, the device keys and the invitations live in `keys.db` WHOLE
// ---------------------------------------------------------------------------------------------

const HUB: &str = "moved-hub-key-value-1a2b";
const DEVICE: &str = "moved-device-key-pkcs8-3c4d";
const INVITE: &str = "moved-invite-secret-5e6f";
const LATER: &str = "moved-later-device-pkcs8-7a8b";
const HUB_NAME: &str = "VIKE_GATEWAYHUB_TRADE_KEY";

/// A store before the split that also holds one row of each moved table.
fn before_split_with_secrets() -> Fixture {
    let (fx, _) = before_split();
    fx.write([(HUB_NAME, HUB)], |_| true);
    vike_secrets::access::device_key_insert(
        fx.dir(),
        "nk-moved",
        "server",
        "backtesthub",
        DEVICE.as_bytes(),
    )
    .expect("a device key");
    vike_secrets::access::add_access_invite(
        fx.dir(),
        "0a1b2c3d",
        "guest",
        "observe",
        INVITE.as_bytes(),
        i64::MAX,
    )
    .expect("an invitation");
    fx
}

/// The moved tables read back from where they now live, through every reader: the device key, the hub key under
/// both scopes, the invitation's row.
fn the_secrets_read_back(dir: &Path) {
    let device = vike_secrets::access::device_key_named(dir, "server", "backtesthub")
        .expect("readable")
        .expect("held");
    assert_eq!(device.private_key, DEVICE.as_bytes());
    for scope in [CredentialScope::Full, CredentialScope::NoVenueKeys] {
        let hubs = scoped_store_in(dir, scope).hub_keys(|n| n == HUB_NAME).expect("hub keys");
        assert_eq!(
            hubs.secrets.into_map().get(HUB_NAME).map(String::as_str),
            Some(HUB),
            "{scope:?}"
        );
    }
    let invites = vike_secrets::access::list_access_invites(dir).expect("the invitations");
    assert_eq!(invites.len(), 1);
}

#[test]
fn the_secret_tables_are_copied_into_keys_db_and_a_later_write_lands_there_alone() {
    let fx = before_split_with_secrets();
    let (settings, keys, legacy) = files(&fx);
    let split = split_store_in(fx.dir()).expect("the split");
    assert!(matches!(split, StoreSplit::Split(_)), "{split:?}");
    for secret in [HUB, DEVICE, INVITE] {
        assert!(holds(&keys, secret), "keys.db holds it: {secret}");
        assert!(!holds(&settings, secret), "settings.db's copy lost it, the mirror off: {secret}");
        assert!(holds(&legacy, secret), "vike.db is only read: {secret}");
    }
    the_secrets_read_back(fx.dir());

    // A write after the move lands in keys.db, and in neither copy.
    vike_secrets::access::device_key_insert(
        fx.dir(),
        "nk-later",
        "owner",
        "telegram",
        LATER.as_bytes(),
    )
    .expect("a later device key");
    assert!(holds(&keys, LATER), "keys.db holds the later key");
    for file in [&settings, &legacy] {
        assert!(!holds(file, LATER), "{} does not", file.display());
    }
    let again = split_store_in(fx.dir()).expect("the next start");
    assert_eq!(again, StoreSplit::AlreadySplit);
    the_secrets_read_back(fx.dir());
}

/// The first start with the mirror off on a box split by row 1.2 while it ran: `keys.db` holds no moved table and
/// `settings.db` holds them whole, secrets included, beside a `vike.db` in step. That start copies them into
/// `keys.db`, checks the copy, writes the marker over `settings.db`'s secrets and keeps its rows, and leaves `vike.db`
/// as it was.
#[test]
fn a_store_split_before_row_1_3_moves_its_secret_tables_at_the_next_start() {
    let fx = before_split_with_secrets();
    let (settings, keys, legacy) = files(&fx);
    split_store_in(fx.dir()).expect("the split");
    // The store as row 1.2 left it: `keys.db` holds its values and none of the moved tables, and `settings.db`'s
    // copies hold their secrets, as `vike.db` (kept in step by the mirror then) does.
    {
        let conn = rusqlite::Connection::open(&keys).expect("keys.db");
        conn.execute_batch(
            "PRAGMA secure_delete = ON; \
             DROP TABLE hub_key; DROP TABLE device_key; DROP TABLE access_invite; \
             DELETE FROM sqlite_sequence WHERE name = 'hub_key'; VACUUM;",
        )
        .expect("back to row 1.2's keys.db");
        let conn = rusqlite::Connection::open(&settings).expect("settings.db");
        conn.execute("ATTACH DATABASE ?1 AS legacy", [legacy.to_string_lossy().as_ref()])
            .expect("vike.db");
        conn.execute_batch(
            "PRAGMA main.secure_delete = ON; \
             UPDATE main.hub_key SET value = (SELECT l.value FROM legacy.hub_key l WHERE l.rowid = hub_key.rowid); \
             UPDATE main.device_key SET private_key = \
               (SELECT l.private_key FROM legacy.device_key l WHERE l.rowid = device_key.rowid); \
             UPDATE main.access_invite SET auth_secret = \
               (SELECT l.auth_secret FROM legacy.access_invite l WHERE l.rowid = access_invite.rowid);",
        )
        .expect("back to row 1.2's settings.db");
    }
    assert!(!holds(&keys, DEVICE), "row 1.2's keys.db held no device key");
    assert!(holds(&settings, DEVICE), "row 1.2's settings.db did");
    let vike_db = untouched(&legacy);
    let moved = split_store_in(fx.dir()).expect("the start that moves them");
    assert_eq!(moved, StoreSplit::AlreadySplit);
    for secret in [HUB, DEVICE, INVITE] {
        assert!(holds(&keys, secret), "moved into keys.db: {secret}");
        assert!(!holds(&settings, secret), "and settings.db's copy lost it: {secret}");
    }
    assert!(holds(&settings, "nk-moved"), "the row stays: its key id is no secret");
    assert_eq!(untouched(&legacy), vike_db, "vike.db is left as it was");
    the_secrets_read_back(fx.dir());
}

#[test]
fn a_store_created_now_holds_its_secret_tables_in_keys_db_alone() {
    let fx = Fixture::empty();
    assert!(fx.init().created);
    let (settings, keys, _) = files(&fx);
    vike_secrets::access::device_key_insert(
        fx.dir(),
        "nk-fresh",
        "server",
        "backtesthub",
        DEVICE.as_bytes(),
    )
    .expect("a device key");
    fx.write([(HUB_NAME, HUB)], |_| true);
    vike_secrets::access::add_access_invite(
        fx.dir(),
        "0a1b2c3d",
        "guest",
        "observe",
        INVITE.as_bytes(),
        i64::MAX,
    )
    .expect("an invitation");
    for secret in [HUB, DEVICE, INVITE] {
        assert!(
            holds(&keys, secret) && !holds(&settings, secret),
            "only keys.db holds it: {secret}"
        );
    }
    the_secrets_read_back(fx.dir());
    // `access_key` stays in settings.db: every hub reads it at every handshake, and never opens keys.db for it.
    let row = vike_secrets::access::AccessKeyRow {
        key_id: "nk-public".into(),
        person: "guest".into(),
        device: "laptop".into(),
        role: "observe".into(),
        public_key: vec![7; 32],
        granted_ms: 1,
        revoked_ms: None,
    };
    vike_secrets::access::add_access_key(fx.dir(), &row).expect("a grant");
    let found =
        vike_secrets::access::find_access_key(fx.dir(), "nk-public").expect("read").expect("held");
    assert_eq!(found.person, "guest");
    assert!(holds(&settings, "nk-public"));
}

#[test]
fn with_the_mirror_off_settings_db_keeps_the_rows_and_loses_the_secrets_at_every_start() {
    let fx = before_split_with_secrets();
    let (settings, keys, _) = files(&fx);
    split_store_in(fx.dir()).expect("the split");
    for _ in 0..2 {
        for secret in [HUB, DEVICE, INVITE] {
            assert!(
                !holds(&settings, secret),
                "settings.db holds no secret of a moved table: {secret}"
            );
            assert!(holds(&keys, secret), "keys.db still does: {secret}");
        }
        assert!(holds(&settings, "nk-moved"), "the row stays: its key id is no secret");
        the_secrets_read_back(fx.dir());
        assert_eq!(split_store_in(fx.dir()).expect("idempotent"), StoreSplit::AlreadySplit);
    }
}
