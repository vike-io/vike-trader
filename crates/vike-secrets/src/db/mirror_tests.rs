//! Tests of `mirror.rs`'s guard: on a split store, a write connection that did not attach `keys.db` is refused a
//! venue key's or a project key's value (the writer of one attaches it), and writes every other row as ever.

use super::*;

#[test]
fn a_writer_without_keys_db_is_refused_a_key_and_writes_a_non_secret_deployment_row() {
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
    // Decision 0054's amendment of 2026-12-26: a deployment row is a secret too, unless the table of store keys
    // declares its name non-secret (fail closed: an unknown name is a secret).
    let refused = conn.execute(
        "INSERT INTO credential (field, value, name) VALUES ('PAGER', 'a-pager-value', 'PAGER')",
        [],
    );
    assert!(refused.is_err(), "a project key written without keys.db must be refused: {refused:?}");
    // The pager's chat id: under no venue's name, and declared non-secret.
    let plain = vike_venues::credential_keys::STORE_KEYS_OUTSIDE_THE_GRID
        .iter()
        .find(|(_, reader, secret)| *reader == "vike-alerting" && !secret)
        .map(|(name, ..)| *name)
        .expect("the pager's chat id");
    conn.execute(
        "INSERT INTO credential (field, value, name) VALUES (?1, 'a-plain-value', ?1)",
        [plain],
    )
    .expect("a non-secret deployment row is written as ever");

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
