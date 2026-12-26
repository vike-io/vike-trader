//! **`symbol_set`: one row per owner and name, saved over and deleted by its owner alone, and a box with no store
//! refused** — through the public writers and reader (row 3.8; `crates/vike-secrets/src/symbol_set.rs`'s module doc).
//! The install's lists (`LOCAL_USER_ID`) are shared. With the `vike.db` mirror off (since 2026-12-11) two persons may
//! hold one name on every split store, a `vike.db` beside it or not; a store before the split refuses a name another
//! person holds. An old split store is rebuilt for per-user names once, at the start, keeping every row and its
//! AUTOINCREMENT mark, and `vike.db` is never rebuilt or written.

use std::path::Path;

use rusqlite::Connection;
use vike_paths::state_path::LOCAL_USER_ID;
use vike_secrets::symbol_set::{
    SymbolSetRow, SymbolSetSaved, delete_symbol_set_row, read_symbol_set_rows, write_symbol_set_row,
};
use vike_secrets::{StoreErrorKind, StoreSplit, split_store_in};

use crate::support::Fixture;
use crate::support::sql;

fn owned(user_id: &str, name: &str, symbols: &[&str]) -> SymbolSetRow {
    SymbolSetRow {
        name: name.into(),
        symbols: symbols.iter().map(|s| (*s).to_string()).collect(),
        provider: "binance".into(),
        interval: "1h".into(),
        benchmark: "BTCUSDT".into(),
        user: true,
        user_id: user_id.into(),
    }
}

fn set(name: &str, symbols: &[&str]) -> SymbolSetRow {
    owned(LOCAL_USER_ID, name, symbols)
}

fn read(dir: &Path, user_id: &str) -> Vec<SymbolSetRow> {
    read_symbol_set_rows(dir, user_id).expect("read")
}

fn names(dir: &Path, user_id: &str) -> Vec<String> {
    read(dir, user_id).into_iter().map(|r| r.name).collect()
}

/// Save `row`: whether it was written.
fn saved(dir: &Path, row: &SymbolSetRow) -> bool {
    write_symbol_set_row(dir, row).expect("a save") == SymbolSetSaved::Written
}

/// The table as a build from before row 3.8 left it: keyed by `name`, no owner column; three lists saved and the
/// last removed, so the AUTOINCREMENT mark (3) is above every id (1, 2).
const OLD_SHAPE: &str = "DROP TABLE symbol_set; \
    CREATE TABLE symbol_set (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, symbols TEXT NOT NULL, \
    provider TEXT NOT NULL, interval TEXT NOT NULL, benchmark TEXT NOT NULL, user INTEGER NOT NULL DEFAULT 1, \
    UNIQUE (name), CHECK (user IN (0, 1))) STRICT; \
    INSERT INTO symbol_set (name, symbols, provider, interval, benchmark, user) VALUES \
    ('Majors', '[\"BTCUSDT\"]', 'binance', '1h', 'BTCUSDT', 1), \
    ('Alts', '[\"SOLUSDT\"]', 'binance', '1h', 'BTCUSDT', 0), \
    ('Gone', '[]', 'binance', '1h', '', 1); \
    DELETE FROM symbol_set WHERE name = 'Gone';";

fn age(db: &Path) {
    sql::open(db).execute_batch(OLD_SHAPE).expect("age the store");
}

/// The two lists [`OLD_SHAPE`] keeps, as the install's.
fn old_lists() -> Vec<SymbolSetRow> {
    let mut alts = set("Alts", &["SOLUSDT"]);
    alts.user = false;
    vec![set("Majors", &["BTCUSDT"]), alts]
}

fn keyed_per_user(conn: &Connection) -> bool {
    sql::table_sql(conn, "symbol_set").contains("UNIQUE (user_id, name)")
}

fn rootpage(conn: &Connection) -> i64 {
    conn.query_row("SELECT rootpage FROM sqlite_master WHERE name = 'symbol_set'", [], |r| r.get(0))
        .expect("the table")
}

fn mark(conn: &Connection) -> i64 {
    conn.query_row("SELECT seq FROM sqlite_sequence WHERE name = 'symbol_set'", [], |r| r.get(0))
        .expect("the mark")
}

/// The split store's `settings.db` and the `vike.db` beside it.
fn files(fx: &Fixture) -> (Connection, std::path::PathBuf) {
    (
        sql::open(&vike_secrets::split_db_path_in(fx.dir())),
        vike_secrets::legacy_db_path_in(fx.dir()),
    )
}

#[test]
fn a_set_is_saved_over_by_name_and_deleted_by_name() {
    let fx = Fixture::initialised();
    assert!(read(fx.dir(), LOCAL_USER_ID).is_empty(), "starts empty");

    assert!(saved(fx.dir(), &set("Alts", &["SOLUSDT", "AVAXUSDT"])));
    assert!(saved(fx.dir(), &set("Majors", &["BTCUSDT"])));
    let newer = set("Alts", &["SOLUSDT"]);
    assert!(saved(fx.dir(), &newer));
    assert_eq!(read(fx.dir(), LOCAL_USER_ID), vec![newer, set("Majors", &["BTCUSDT"])]);

    assert!(delete_symbol_set_row(fx.dir(), LOCAL_USER_ID, "Alts").expect("delete"));
    assert!(
        !delete_symbol_set_row(fx.dir(), LOCAL_USER_ID, "Alts").expect("a second delete"),
        "nothing left to delete"
    );
    assert_eq!(read(fx.dir(), LOCAL_USER_ID), vec![set("Majors", &["BTCUSDT"])]);
}

#[test]
fn with_no_mirror_two_persons_hold_one_name_and_each_changes_only_their_own() {
    let fx = Fixture::empty();
    fx.init();
    let dir = fx.dir();
    assert!(saved(dir, &set("Majors", &["BTCUSDT"])));
    assert!(saved(dir, &owned("user-a", "Majors", &["SOLUSDT"])));
    assert!(saved(dir, &owned("user-b", "B metals", &["XAUUSD"])));

    assert_eq!(
        read(dir, "user-a"),
        vec![owned("user-a", "Majors", &["SOLUSDT"])],
        "A's own hides the shared"
    );
    assert_eq!(names(dir, "user-b"), ["Majors", "B metals"], "B never sees A's");
    assert_eq!(
        read(dir, LOCAL_USER_ID),
        vec![set("Majors", &["BTCUSDT"])],
        "the shared one stands"
    );

    // A deletes neither a shared list nor B's; A's own is A's to remove.
    assert!(!delete_symbol_set_row(dir, "user-a", "B metals").expect("B's"));
    assert!(delete_symbol_set_row(dir, "user-a", "Majors").expect("A's own"));
    assert!(!delete_symbol_set_row(dir, "user-a", "Majors").expect("the shared one"));
    assert_eq!(read(dir, "user-a"), vec![set("Majors", &["BTCUSDT"])]);
    assert_eq!(names(dir, "user-b"), ["Majors", "B metals"]);
}

#[test]
fn an_old_store_is_rebuilt_once_at_the_start_and_keeps_every_row() {
    let fx = Fixture::before_the_split();
    age(&fx.db());
    let legacy_before = std::fs::read(vike_secrets::legacy_db_path_in(fx.dir())).expect("vike.db");

    assert!(matches!(split_store_in(fx.dir()).expect("the split"), StoreSplit::Split(_)));
    let (settings, legacy) = files(&fx);
    assert!(keyed_per_user(&settings), "{}", sql::table_sql(&settings, "symbol_set"));
    let rows: Vec<(i64, String, String)> = settings
        .prepare("SELECT id, name, user_id FROM symbol_set ORDER BY id")
        .expect("sql")
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("rows");
    assert_eq!(
        rows,
        [
            (1, "Majors".to_string(), LOCAL_USER_ID.to_string()),
            (2, "Alts".into(), LOCAL_USER_ID.into())
        ],
        "every row, its id kept, the install's"
    );
    assert_eq!(read(fx.dir(), "user-a"), old_lists(), "and every column");
    assert_eq!(mark(&settings), 3, "the AUTOINCREMENT mark is carried, never rewound");
    assert_eq!(std::fs::read(&legacy).expect("vike.db"), legacy_before, "vike.db is never rebuilt");
    let built = rootpage(&settings);

    // A second start, and a write-open, rebuild nothing.
    assert_eq!(split_store_in(fx.dir()).expect("the next start"), StoreSplit::AlreadySplit);
    assert!(saved(fx.dir(), &set("Majors", &["ETHUSDT"])));
    let (settings, _) = files(&fx);
    assert_eq!(rootpage(&settings), built, "the table was not rebuilt again");
    assert_eq!(split_store_in(fx.dir()).expect("the start after"), StoreSplit::AlreadySplit);
    assert_eq!(std::fs::read(&legacy).expect("vike.db"), legacy_before, "nor written");
}

#[test]
fn with_the_mirror_off_two_persons_hold_one_name_beside_a_vike_db_nothing_writes() {
    let fx = Fixture::before_the_split();
    age(&fx.db());
    split_store_in(fx.dir()).expect("the split");
    let (_, legacy_path) = files(&fx);
    let legacy_before = std::fs::read(&legacy_path).expect("vike.db");

    assert!(saved(fx.dir(), &set("Majors", &["BTCUSDT", "ETHUSDT"])));
    assert!(saved(fx.dir(), &owned("user-a", "Majors", &["X"])));
    assert!(saved(fx.dir(), &owned("user-a", "A alts", &["SOLUSDT"])));
    assert!(saved(fx.dir(), &owned("user-b", "A alts", &["X"])));
    assert!(saved(fx.dir(), &owned("user-b", "B alts", &["AVAXUSDT"])));
    assert!(delete_symbol_set_row(fx.dir(), "user-b", "B alts").expect("B's own"));
    assert_eq!(
        names(fx.dir(), "user-a"),
        ["Alts", "Majors", "A alts"],
        "A's Majors hides the shared"
    );
    assert_eq!(names(fx.dir(), "user-b"), ["Majors", "Alts", "A alts"]);
    assert_eq!(read(fx.dir(), LOCAL_USER_ID)[0], set("Majors", &["BTCUSDT", "ETHUSDT"]));

    assert_eq!(split_store_in(fx.dir()).expect("the next start"), StoreSplit::AlreadySplit);
    assert_eq!(
        std::fs::read(&legacy_path).expect("vike.db"),
        legacy_before,
        "no write reached vike.db"
    );
    assert!(
        sql::table_sql(&sql::open(&legacy_path), "symbol_set").contains("UNIQUE (name)"),
        "vike.db keeps its key"
    );
}

#[test]
fn a_store_before_the_split_is_never_rebuilt_and_keeps_one_list_per_name() {
    let fx = Fixture::before_the_split();
    age(&fx.db());
    assert_eq!(read(fx.dir(), "user-a"), old_lists(), "an uncarried store's lists are shared");

    assert!(saved(fx.dir(), &owned("user-a", "A alts", &["SOLUSDT"])));
    let conn = fx.conn();
    assert!(sql::has_column(&conn, "symbol_set", "user_id"), "the write carried the column");
    assert!(!keyed_per_user(&conn), "and rebuilt nothing: {}", sql::table_sql(&conn, "symbol_set"));
    assert_eq!(
        write_symbol_set_row(fx.dir(), &owned("user-a", "Majors", &["X"])).expect("refused"),
        SymbolSetSaved::NameTaken
    );
    assert!(!delete_symbol_set_row(fx.dir(), "user-a", "Majors").expect("the shared one"));
    assert_eq!(names(fx.dir(), "user-b"), ["Majors", "Alts"]);
}

#[test]
fn no_store_is_refused_and_none_is_created() {
    let fx = Fixture::empty();
    let err = write_symbol_set_row(fx.dir(), &set("Alts", &["SOLUSDT"])).expect_err("no store");
    assert!(matches!(err.kind, StoreErrorKind::NoSettingsDatabase), "{err}");
    let err = delete_symbol_set_row(fx.dir(), LOCAL_USER_ID, "Alts").expect_err("no store");
    assert!(matches!(err.kind, StoreErrorKind::NoSettingsDatabase), "{err}");
    assert!(!fx.db().exists(), "nothing created the database");
    assert!(read(fx.dir(), LOCAL_USER_ID).is_empty());
}
