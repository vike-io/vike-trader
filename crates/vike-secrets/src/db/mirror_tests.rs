//! Tests of `mirror.rs`'s guard: on a split store, a write connection that did not attach `keys.db` is refused a
//! venue key's value (the writer of one attaches it), and writes every other row as ever.

use super::*;

#[test]
fn a_writer_without_keys_db_is_refused_a_venue_key_and_writes_a_deployment_row() {
    let dir = tempfile::tempdir().expect("tempdir");
    let settings = dir.path().join("settings");
    crate::create_store(Some(settings.to_str().expect("utf-8"))).expect("a store born split");
    let db = crate::store_locator::split_db_path_in(&settings);
    let conn = open_for_write(&db).expect("open").expect("the store");
    let refused = conn.execute(
        "INSERT INTO credential (account_id, venue_id, field, value, name) \
         VALUES (NULL, (SELECT id FROM venue WHERE name = 'bybit'), 'API_KEY', 'a-venue-key-value', 'bybit.API_KEY')",
        [],
    );
    assert!(refused.is_err(), "a venue's key written without keys.db must be refused: {refused:?}");
    conn.execute(
        "INSERT INTO credential (field, value, name) VALUES ('PAGER', 'a-pager-value', 'PAGER')",
        [],
    )
    .expect("a deployment row under no venue's name is written as ever");

    // The writer of a key attaches keys.db, and the value goes there: settings.db keeps the marker.
    let keyed = open_for_key_write(&db).expect("open").expect("the store");
    keyed
        .execute(
            "INSERT INTO credential (account_id, venue_id, field, value, name) \
             VALUES (NULL, (SELECT id FROM venue WHERE name = 'bybit'), 'API_KEY', 'a-venue-key-value', 'bybit.API_KEY')",
            [],
        )
        .expect("the key writer's insert");
    let held: String = keyed
        .query_row("SELECT value FROM main.credential WHERE name = 'bybit.API_KEY'", [], |r| {
            r.get(0)
        })
        .expect("the row");
    assert_eq!(held, IN_KEYS);
    let moved: String = keyed
        .query_row(
            "SELECT k.value FROM keys.credential_value k JOIN main.credential c ON c.id = k.credential_id \
             WHERE c.name = 'bybit.API_KEY'",
            [],
            |r| r.get(0),
        )
        .expect("the value row");
    assert_eq!(moved, "a-venue-key-value");
}
