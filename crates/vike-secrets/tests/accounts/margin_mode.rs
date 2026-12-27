//! **`account.margin_mode`, whether one account is a CASH account** (decision 0338).
//!
//! | test | what would be true without it |
//! |---|---|
//! | [`a_margin_mode_round_trips_clears_and_repeats_as_no_change`] | `AccountEdit::SetMarginMode` storing nothing, moving another row, or reporting a re-run as a change |
//! | [`a_margin_mode_on_an_unknown_id_is_refused`] | a typo making nobody a cash account |
//! | [`isolated_and_an_unknown_word_are_refused_at_the_write`] | `Isolated`, a lower-case word, or a word that is no mode, reaching the column |
//! | [`an_old_store_keeps_its_rows_reads_none_and_gains_the_column_on_the_next_write`] | ⚠ the daemon's READ-ONLY boot read failing `no such column` on a store no writer has carried, or the `ALTER` losing a row |
//! | [`margin_mode_of_is_cash_when_any_active_row_says_cash`] | an inactive or another account's word reaching an engine, or two rows of one book leaving it on the looser mode |
//!
//! ⚠ Every value here is FICTIONAL.

use std::assert_matches;
use vike_model::MarginMode;
use vike_secrets::{AccountEdit, AccountRow, AccountRows, StoreErrorKind};

use crate::support;
use support::Fixture;

#[test]
fn a_margin_mode_round_trips_clears_and_repeats_as_no_change() {
    let fx = Fixture::seeded();
    let id = fx.id_of("binance", "demo");
    assert_eq!(fx.row(id).expect("the row").margin_mode, None, "a seeded row states none");

    let w = fx
        .edit(AccountEdit::SetMarginMode { id, margin_mode: Some(MarginMode::Cash) })
        .expect("set cash");
    assert_eq!(w.verb, "set-margin-mode");
    assert!(w.changed);
    assert_eq!(w.before.expect("the row before").margin_mode, None);
    assert_eq!(w.after.expect("the row after").margin_mode, Some(MarginMode::Cash));
    assert_eq!(fx.row(id).expect("the row").margin_mode, Some(MarginMode::Cash), "read back");

    let again = fx
        .edit(AccountEdit::SetMarginMode { id, margin_mode: Some(MarginMode::Cash) })
        .expect("again");
    assert!(!again.changed, "a repeat of the stored mode changes nothing and says so");

    let cross = fx
        .edit(AccountEdit::SetMarginMode { id, margin_mode: Some(MarginMode::Cross) })
        .expect("set cross");
    assert!(cross.changed);
    assert_eq!(fx.row(id).expect("the row").margin_mode, Some(MarginMode::Cross));

    let cleared = fx.edit(AccountEdit::SetMarginMode { id, margin_mode: None }).expect("clear it");
    assert!(cleared.changed);
    assert_eq!(fx.row(id).expect("the row").margin_mode, None, "`None` clears: the bridge's marks");

    // Only this row moved, and no other column with it.
    fx.edit(AccountEdit::SetMarginMode { id, margin_mode: Some(MarginMode::Cash) }).expect("set");
    let others: Vec<_> =
        fx.accounts().into_iter().filter(|a| a.id != id).map(|a| a.margin_mode).collect();
    assert!(others.iter().all(Option::is_none), "no other row became cash: {others:?}");
    let row = fx.row(id).expect("the row");
    assert_eq!((row.leverage, row.max_exposure), (None, None), "the other columns are untouched");
}

#[test]
fn a_margin_mode_on_an_unknown_id_is_refused() {
    let fx = Fixture::seeded();
    let err = fx
        .edit(AccountEdit::SetMarginMode { id: 9_999, margin_mode: Some(MarginMode::Cash) })
        .expect_err("no row carries that id");
    assert_matches!(err.kind, StoreErrorKind::NoSuchAccount { id: 9_999 }, "{err}");
}

/// The column takes the type's own `Cash` and `Cross` and nothing else: `Isolated` through the writer is refused by
/// its kind before the store opens (the row keeps what it had), and any other word written by hand, a lower-case
/// spelling included, is refused by the column's `CHECK`.
#[test]
fn isolated_and_an_unknown_word_are_refused_at_the_write() {
    let fx = Fixture::seeded();
    let id = fx.id_of("binance", "demo");
    fx.edit(AccountEdit::SetMarginMode { id, margin_mode: Some(MarginMode::Cash) }).expect("set");
    let err = fx
        .edit(AccountEdit::SetMarginMode { id, margin_mode: Some(MarginMode::Isolated) })
        .expect_err("no account is isolated");
    assert_matches!(err.kind, StoreErrorKind::AccountMarginModeIsolated, "{err}");
    assert_eq!(fx.row(id).expect("the row").margin_mode, Some(MarginMode::Cash), "nothing written");
    for bad in ["Isolated", "cash", "CASH", "cross", "margin", ""] {
        let err = fx
            .conn()
            .execute("UPDATE account SET margin_mode = ?2 WHERE id = ?1", (id, bad))
            .expect_err("the column CHECK refuses it");
        assert_matches!(
            err,
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error { code: rusqlite::ErrorCode::ConstraintViolation, .. },
                _
            ),
            "{bad:?}"
        );
    }
    for (word, mode) in [("Cash", MarginMode::Cash), ("Cross", MarginMode::Cross)] {
        assert_eq!(vike_secrets::margin_mode_from_column(word), Some(mode), "{word}");
        assert_eq!(vike_secrets::margin_mode_column_word(mode), word, "one spelling both ways");
    }
    assert_eq!(vike_secrets::margin_mode_from_column("cash"), None, "one spelling, the type's own");
    assert_eq!(vike_secrets::margin_mode_from_column("Isolated"), None, "no account is isolated");
}

/// The shipped DDL as a store born before decision 0338 holds it: no `margin_mode` column.
fn old_ddl() -> String {
    let from = "    margin_mode      TEXT CHECK (margin_mode IS NULL OR margin_mode IN ('Cash','Cross')),\n";
    let ddl = vike_secrets::DDL.to_string();
    assert_eq!(ddl.matches(from).count(), 1, "the shipped DDL carries the column exactly once");
    ddl.replace(from, "")
}

/// ⚠ The daemon reads its accounts READ-ONLY at boot, before any writer runs, and a read-only open
/// cannot `ALTER`: on a store without the column every row must read `None`, never `no such column`. The
/// next write of ANY kind adds the column, ADDITIVELY: every row the store held is still there, as it was.
#[test]
fn an_old_store_keeps_its_rows_reads_none_and_gains_the_column_on_the_next_write() {
    let fx = Fixture::empty();
    let db = fx.db();
    let conn = support::sql::plant_ddl(&db, &old_ddl());
    conn.execute_batch(
        "INSERT INTO venue (name) VALUES ('alpaca');
         INSERT INTO venue (name) VALUES ('ibkr');
         INSERT INTO account (venue_id, tier, symbol) VALUES (1, 'demo', 'AAPL');
         INSERT INTO account (venue_id, tier, label, leverage) VALUES (2, 'live', 'ALT', 2.0);",
    )
    .expect("the old rows");
    support::sql::stamp_version(&conn, vike_secrets::SCHEMA_VERSION);
    assert!(!support::sql::has_column(&conn, "account", "margin_mode"), "the planted store is OLD");
    drop(conn);

    let read = || -> Vec<AccountRow> {
        let AccountRows::Known(rows) = vike_secrets::read_accounts(&db).expect("the read") else {
            panic!("an old store with an `account` table answers")
        };
        rows
    };
    let before = read();
    assert_eq!(before.len(), 2, "{before:?}");
    assert!(before.iter().all(|a| a.margin_mode.is_none()), "every row reads none: {before:?}");
    assert!(
        !support::sql::has_column(&support::sql::open(&db), "account", "margin_mode"),
        "a READ never alters the store"
    );

    let id = before[0].id;
    vike_secrets::edit_account(&db, AccountEdit::SetActive { id, active: true })
        .expect("a no-op write over the old store");
    assert!(
        support::sql::has_column(&support::sql::open(&db), "account", "margin_mode"),
        "the write added it"
    );
    assert_eq!(read(), before, "the ALTER kept every row exactly as it was, the column NULL");
    vike_secrets::edit_account(
        &db,
        AccountEdit::SetMarginMode { id, margin_mode: Some(MarginMode::Cash) },
    )
    .expect("the altered column takes a mode");
    let after = read();
    assert_eq!(
        after.iter().find(|a| a.id == id).expect("the row").margin_mode,
        Some(MarginMode::Cash)
    );
    assert_eq!(after.len(), 2, "{after:?}");
}

fn row(
    id: i64,
    venue: &str,
    label: Option<&str>,
    active: bool,
    mode: Option<MarginMode>,
) -> AccountRow {
    AccountRow {
        label: label.map(str::to_string),
        margin_mode: mode,
        ..vike_secrets::account_row(id, venue, "live".parse().expect("a tier"), None, active)
    }
}

#[test]
fn margin_mode_of_is_cash_when_any_active_row_says_cash() {
    let rows = AccountRows::Known(vec![
        row(1, "alpaca", None, true, Some(MarginMode::Cross)),
        row(2, "alpaca", None, true, Some(MarginMode::Cash)),
        row(3, "ibkr", None, false, Some(MarginMode::Cash)),
        row(4, "ibkr", None, true, None),
        row(5, "ibkr", Some("ALT"), true, Some(MarginMode::Cash)),
        row(6, "binance", None, true, Some(MarginMode::Cross)),
    ]);
    assert_eq!(
        rows.margin_mode_of("alpaca", None),
        Some(MarginMode::Cash),
        "one cash row is enough"
    );
    assert_eq!(rows.margin_mode_of("ibkr", None), None, "an inactive cash row is ignored");
    assert_eq!(rows.margin_mode_of("ibkr", Some("ALT")), Some(MarginMode::Cash), "its own label");
    assert_eq!(rows.margin_mode_of("binance", None), Some(MarginMode::Cross));
    assert_eq!(rows.margin_mode_of("okx", None), None, "no row answers none");
}
