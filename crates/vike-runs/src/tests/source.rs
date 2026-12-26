//! The strategy TEXT a run keeps (`crate::store`'s module doc): once per distinct text, removed with the last run that
//! points at it, kept only when the manifest names it, and absent from a run saved before texts were kept.

use std::assert_matches;

use super::*;

const TEXT: &str = "//! sma cross\nfn on_bar(ctx) { ctx.buy(1.0); }\n";

/// [`a_manifest`] naming `text` as the strategy text its run ran (`detail.strategy_sha256`).
fn naming(run_id: &str, text: &str) -> RunManifest {
    let mut manifest = a_manifest(run_id);
    manifest.detail["strategy_sha256"] = json!(Sha256::of(text.as_bytes()).to_string());
    manifest
}

/// A finished run in `runs` whose manifest names `named` and whose writer was handed `text`; its address.
fn a_run(runs: &std::path::Path, second: i64, named: &str, text: &str) -> std::path::PathBuf {
    let run = create_run_dir(runs, second, None).unwrap();
    let extras = RunExtras { strategy_text: Some(text), ..RunExtras::default() };
    write_run_with(&run.path, &naming(&run.run_id, named), &json!({}), &extras).unwrap();
    run.path
}

/// How many texts the database `runs` keeps.
fn texts(runs: &std::path::Path) -> i64 {
    let handle = crate::store::database(runs, false).unwrap().unwrap();
    let conn = handle.lock().unwrap();
    conn.query_row("SELECT count(*) FROM source", [], |row| row.get(0)).unwrap()
}

/// **Two runs of one text keep it ONCE**, and each reads it back whole as its document, its bit held.
#[test]
fn two_runs_of_one_text_keep_it_once() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let first = a_run(&runs, 1_756_000_000, TEXT, TEXT);
    let second = a_run(&runs, 1_756_000_001, TEXT, TEXT);

    assert_eq!(texts(&runs), 1, "one row for one text");
    for run in [&first, &second] {
        assert_eq!(read_document(run, SOURCE_FILE).unwrap(), TEXT.as_bytes());
        assert_ne!(held_documents(run) & run_document_bit(SOURCE_FILE), 0);
    }
    a_run(&runs, 1_756_000_002, "another", "another");
    assert_eq!(texts(&runs), 2, "a second text is a second row");
}

/// **A text goes with the LAST run that points at it**: removing one run of two keeps it for the other, removing the
/// other removes it.
#[test]
fn a_text_goes_with_the_last_run_that_points_at_it() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let first = a_run(&runs, 1_756_000_000, TEXT, TEXT);
    let second = a_run(&runs, 1_756_000_001, TEXT, TEXT);
    let id = |dir: &std::path::Path| dir.file_name().unwrap().to_str().unwrap().to_string();

    remove_run(&runs, &id(&first)).unwrap();
    assert_eq!(texts(&runs), 1, "the other run still points at it");
    assert_eq!(read_document(&second, SOURCE_FILE).unwrap(), TEXT.as_bytes());

    remove_run(&runs, &id(&second)).unwrap();
    assert_eq!(texts(&runs), 0, "no run points at it: it is gone");
}

/// **A text the manifest does not name is not kept**: the run is saved whole without it, and answers it absent.
#[test]
fn a_text_the_manifest_does_not_name_is_not_kept() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let run = a_run(&runs, 1_756_000_000, TEXT, "a text edited after the run read it");

    assert!(read_manifest(&run).is_ok(), "the run is saved");
    assert_matches!(read_document(&run, SOURCE_FILE), Err(RunReadError::Missing { .. }));
    assert_eq!(held_documents(&run) & run_document_bit(SOURCE_FILE), 0);
    assert_eq!(texts(&runs), 0);
}

/// **A run saved before texts were kept answers its text ABSENT, never an error**: a database of the first schema
/// ([`crate::store::SCHEMA`], `user_version` 0) holding a finished run takes the texts' step at its first open, its run
/// answers [`SOURCE_FILE`] missing and holds no bit of it, and a run saved after keeps its text in the same file.
#[test]
fn a_run_saved_before_texts_answers_the_document_absent() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    std::fs::create_dir_all(runs.parent().unwrap()).unwrap();
    let old = "1756000000-1-0";
    {
        let conn = rusqlite::Connection::open(&runs).unwrap();
        conn.execute_batch(crate::store::SCHEMA).unwrap();
        let manifest = serde_json::to_vec(&a_manifest(old)).unwrap();
        conn.execute(
            "INSERT INTO run (id, manifest, kind) VALUES (?1, ?2, ?3)",
            rusqlite::params![old, manifest, BACKTEST_RUN_KIND],
        )
        .unwrap();
    }
    let dir = runs.join(old);

    assert_matches!(read_document(&dir, SOURCE_FILE), Err(RunReadError::Missing { .. }));
    let held = held_documents(&dir);
    assert_eq!(held & run_document_bit(SOURCE_FILE), 0);
    assert_ne!(held & run_document_bit(MANIFEST_FILE), 0, "the old run reads as it did");

    let new = a_run(&runs, 1_756_000_001, TEXT, TEXT);
    assert_eq!(read_document(&new, SOURCE_FILE).unwrap(), TEXT.as_bytes());
    remove_run(&runs, old).unwrap();
    assert_eq!(texts(&runs), 1, "removing a run with no text leaves the others' texts");
}
