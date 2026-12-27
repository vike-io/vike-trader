//! **`access_key` is rebuilt once so its `CHECK` takes `backtester`** (decision 0117's amendment of 2026-12-11, the
//! cloud plan's row 10.4; `crates/vike-secrets/src/access.rs`'s `rebuild_for_backtester`): a list from before
//! 2026-12-10, carried into a split store's `settings.db` by the split, keeps every row, its `rowid` and its order, and
//! then takes the research cloud's door row at `backtester`; a second start rebuilds nothing; a copy that does not
//! verify refuses the start and leaves the table as it was; `vike.db` is never rebuilt.

use rusqlite::Connection;
use vike_secrets::access::{AccessAdded, AccessKeyRow, add_access_key};
use vike_secrets::{StoreErrorKind, StoreSplit, split_store_in};

use crate::support::Fixture;
use crate::support::sql;

/// The list as a build from before 2026-12-10 declared it, three rows planted out of `rowid` order, one revoked.
const OLD_LIST: &str = "CREATE TABLE IF NOT EXISTS access_key (
    key_id     TEXT PRIMARY KEY,
    person     TEXT NOT NULL,
    device     TEXT NOT NULL,
    role       TEXT NOT NULL CHECK (role IN ('observe', 'control', 'admin')),
    public_key BLOB NOT NULL,
    granted_ms INTEGER NOT NULL,
    revoked_ms INTEGER
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS access_key_live ON access_key (person, device) WHERE revoked_ms IS NULL;
INSERT INTO access_key (rowid, key_id, person, device, role, public_key, granted_ms, revoked_ms) VALUES
    (7, 'nk-7', 'owner', 'server', 'admin', x'07', 1, NULL),
    (2, 'nk-2', 'alice', 'pc', 'control', x'02', 2, NULL),
    (5, 'nk-5', 'bob', 'pc', 'observe', x'05', 3, 4);";

/// A table under the rebuild's own scratch name whose trigger alters every row copied into it: a copy that does not
/// verify.
const ALTERED_COPY: &str = "CREATE TABLE access_key_rebuilt (key_id TEXT PRIMARY KEY, person TEXT NOT NULL, \
    device TEXT NOT NULL, role TEXT NOT NULL, public_key BLOB NOT NULL, granted_ms INTEGER NOT NULL, \
    revoked_ms INTEGER) STRICT;
    CREATE TRIGGER access_key_rebuilt_altered AFTER INSERT ON access_key_rebuilt \
    BEGIN UPDATE access_key_rebuilt SET person = 'mallory' WHERE rowid = NEW.rowid; END;";

type Row = (i64, String, String, String, String, Vec<u8>, i64, Option<i64>);

/// Every row with its `rowid`, in the order the table holds them.
fn rows(conn: &Connection) -> Vec<Row> {
    conn.prepare(
        "SELECT rowid, key_id, person, device, role, public_key, granted_ms, revoked_ms FROM access_key",
    )
    .expect("sql")
    .query_map([], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
    })
    .expect("rows")
    .collect::<Result<_, _>>()
    .expect("rows")
}

fn rootpage(conn: &Connection) -> i64 {
    conn.query_row("SELECT rootpage FROM sqlite_master WHERE name = 'access_key'", [], |r| r.get(0))
        .expect("the table")
}

fn takes_backtester(conn: &Connection) -> bool {
    sql::table_sql(conn, "access_key").contains("'backtester'")
}

#[test]
fn an_old_list_is_rebuilt_once_keeping_every_row_and_then_takes_backtester() {
    let fx = Fixture::before_the_split();
    let legacy = vike_secrets::legacy_db_path_in(fx.dir());
    sql::open(&legacy).execute_batch(OLD_LIST).expect("the old list");
    let before = rows(&sql::open(&legacy));
    assert_eq!(before.iter().map(|r| r.0).collect::<Vec<_>>(), [2, 5, 7]);
    let legacy_before = std::fs::read(&legacy).expect("vike.db");

    assert!(matches!(split_store_in(fx.dir()).expect("the split"), StoreSplit::Split(_)));
    let settings_db = vike_secrets::split_db_path_in(fx.dir());
    let settings = sql::open(&settings_db);
    assert!(takes_backtester(&settings), "{}", sql::table_sql(&settings, "access_key"));
    assert_eq!(rows(&settings), before, "every row, its rowid and its order");
    assert!(
        sql::object_sql(&settings, "access_key_live").contains("WHERE revoked_ms IS NULL"),
        "the live index is made again"
    );
    let built = rootpage(&settings);
    drop(settings);

    let door = AccessKeyRow {
        key_id: "nk-door".into(),
        person: "server".into(),
        device: "accesshub".into(),
        role: "backtester".into(),
        public_key: vec![9; 32],
        granted_ms: 5,
        revoked_ms: None,
    };
    assert_eq!(add_access_key(fx.dir(), &door).expect("the door's row"), AccessAdded::Added);
    assert_eq!(split_store_in(fx.dir()).expect("the next start"), StoreSplit::AlreadySplit);
    let settings = sql::open(&settings_db);
    assert_eq!(
        rootpage(&settings),
        built,
        "rebuilt once: neither the write nor the next start rebuilt it"
    );
    assert_eq!(rows(&settings).len(), 4);
    assert_eq!(
        std::fs::read(&legacy).expect("vike.db"),
        legacy_before,
        "vike.db is never rebuilt or written"
    );
}

#[test]
fn a_rebuild_that_does_not_verify_refuses_the_start_and_changes_nothing() {
    let fx = Fixture::before_the_split();
    assert!(matches!(split_store_in(fx.dir()).expect("the split"), StoreSplit::Split(_)));
    let settings_db = vike_secrets::split_db_path_in(fx.dir());
    sql::open(&settings_db).execute_batch(&format!("{OLD_LIST} {ALTERED_COPY}")).expect("plant");
    let before = rows(&sql::open(&settings_db));

    let refused = split_store_in(fx.dir()).expect_err("the start is refused");
    assert!(
        matches!(
            &refused.kind,
            StoreErrorKind::RebuildDiverged { table: "access_key", before: 3, copied: 3, differing }
                if *differing > 0
        ),
        "{refused}"
    );
    let settings = sql::open(&settings_db);
    assert!(!takes_backtester(&settings), "rolled back: the table is as it was");
    assert_eq!(rows(&settings), before);
}
