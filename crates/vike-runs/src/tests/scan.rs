//! The run scan's rules (`crate::scan`), over a real runs database. Moved here with the rules from the two
//! twins that used to restate them (the Studio's listing, the CLI's `runs` scan).

use std::path::{Path, PathBuf};

use vike_utility::errors::DiagnosticSeverity;

use super::{plant_raw, plant_unfinished};
use crate::{MANIFEST_FILE, REPORT_FILE, ScanDiagnostic, scan_runs};

/// A manifest exactly as `crate::write_run` lays one out, written as TEXT on purpose: these tests
/// pin the STORED document a scan has to survive, not a round trip through the writer's own struct.
fn manifest_json(run_id: &str, kind: &str) -> String {
    format!(
        r#"{{
  "run_id": "{run_id}",
  "kind": "{kind}",
  "produced_by": "{kind}",
  "started_at": "2026-08-24T09:15:04Z",
  "finished_at": "2026-08-24T09:15:16Z",
  "git_sha": null,
  "config": {{ "path": "profiles/sma.toml", "name": "sma cross" }},
  "detail": {{ "anything": "the producer's own business" }}
}}
"#
    )
}

/// A finished run: its report section and its manifest, in one transaction as the writer finishes one.
fn finished_run(root: &Path, run_id: &str, kind: &str) -> PathBuf {
    let report: &[u8] = b"{ \"sharpe\": 1.25 }\n";
    plant_raw(root, run_id, &manifest_json(run_id, kind), &[(crate::REPORT_SECTION, report)])
}

/// A fresh install has no runs database at all, so an absent one is the ORDINARY state and must be silent, and a
/// scan creates none.
#[test]
fn an_absent_runs_database_scans_nothing_and_says_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("users").join("local").join("runs").join("runs.db");
    let scan = scan_runs(&root);
    assert!(scan.runs.is_empty());
    assert!(scan.diagnostics.is_empty(), "absence is not a failure");
    assert!(!root.exists(), "a read creates no database");
}

/// A database that EXISTS and cannot be read is a permissions bug (or damage) wearing the "not configured yet"
/// answer, so it is its own named row.
#[test]
fn a_runs_database_that_exists_and_cannot_be_read_is_its_own_diagnostic() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("runs").join("runs.db");
    std::fs::create_dir_all(root.parent().unwrap()).unwrap();
    std::fs::write(&root, "not a database ".repeat(400)).unwrap();

    let scan = scan_runs(&root);

    assert!(scan.runs.is_empty());
    match &scan.diagnostics[..] {
        [ScanDiagnostic::RootUnreadable { root: reported, error }] => {
            assert_eq!(reported, &root);
            assert!(!error.is_empty(), "the engine's own words must be carried through");
        }
        other => panic!("expected one RootUnreadable, got {other:?}"),
    }
    assert_eq!(scan.diagnostics[0].severity(), DiagnosticSeverity::Error);
}

/// THE property the common manifest exists for: one scan reads every KIND of run off the top-level
/// fields, with no parser per kind — including a kind this crate has never heard of.
#[test]
fn every_kind_of_run_scans_off_the_common_fields_with_no_per_kind_parser() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("runs").join("runs.db");
    finished_run(&root, "1756000000-1-0", "backtest");
    finished_run(&root, "1756000100-1-0", "a-kind-invented-next-year");

    let scan = scan_runs(&root);

    assert!(scan.diagnostics.is_empty(), "unexpected: {:?}", scan.diagnostics);
    assert_eq!(scan.runs.len(), 2);
    let first = &scan.runs[0];
    assert_eq!(first.run_id, "1756000000-1-0");
    assert_eq!(
        first.dir,
        root.join("1756000000-1-0"),
        "a run's address is the database and its id"
    );
    assert_eq!(first.manifest.kind, "backtest");
    assert_eq!(first.manifest.config.name.as_deref(), Some("sma cross"));
    assert!(first.has_report);
    let report = crate::read_document(&first.dir, REPORT_FILE).unwrap();
    assert_eq!(report, b"{ \"sharpe\": 1.25 }\n", "the report reads as it was written");
    assert_eq!(scan.runs[1].manifest.kind, "a-kind-invented-next-year");
    assert!(!first.dir.exists(), "a run is a row, no folder");
}

/// A corrupt manifest is a NAMED row, never a dropped run.
#[test]
fn a_run_whose_manifest_is_corrupt_is_reported_rather_than_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("runs").join("runs.db");
    finished_run(&root, "1756000000-1-0", "backtest");
    plant_raw(&root, "1756000100-1-0", "{ not json", &[]);

    let scan = scan_runs(&root);

    assert_eq!(scan.runs.len(), 1, "the good run still scans");
    match &scan.diagnostics[..] {
        [ScanDiagnostic::RunUnreadable { run_id, path, error }] => {
            assert_eq!(run_id, "1756000100-1-0");
            assert!(path.ends_with(MANIFEST_FILE), "{path:?}");
            assert!(!error.is_empty(), "the parser's own words must be carried through");
        }
        other => panic!("expected one RunUnreadable, got {other:?}"),
    }
    assert_eq!(scan.diagnostics[0].severity(), DiagnosticSeverity::Error);
}

/// A run's manifest lands when it finishes, so a run without one is in flight or its writer stopped: a WARNING, and
/// the row says whether anything of it is kept.
#[test]
fn a_run_with_no_manifest_is_reported_as_unfinished_not_dropped() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("runs").join("runs.db");
    plant_unfinished(&root, "1756000100-1-0", true);
    plant_unfinished(&root, "1756000200-1-0", false);

    let scan = scan_runs(&root);

    assert!(scan.runs.is_empty(), "a run with no manifest produces no row");
    match &scan.diagnostics[..] {
        [
            ScanDiagnostic::RunUnfinished { run_id: a, report: true, .. },
            ScanDiagnostic::RunUnfinished { run_id: b, report: false, .. },
        ] => {
            assert_eq!(a, "1756000100-1-0");
            assert_eq!(b, "1756000200-1-0");
        }
        other => panic!("expected two RunUnfinished rows, got {other:?}"),
    }
    assert_eq!(scan.diagnostics[0].severity(), DiagnosticSeverity::Warning);
    assert!(scan.diagnostics[0].to_string().contains(MANIFEST_FILE), "{}", scan.diagnostics[0]);
}

/// The ROW is the address: a manifest naming another id still scans under its row's id, with the disagreement
/// reported.
#[test]
fn a_manifest_that_names_a_different_run_id_than_its_row_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("runs").join("runs.db");
    plant_raw(&root, "1756000000-1-0", &manifest_json("some-other-run", "backtest"), &[]);

    let scan = scan_runs(&root);

    assert_eq!(scan.runs.len(), 1);
    assert_eq!(scan.runs[0].run_id, "1756000000-1-0", "the row is the address");
    match &scan.diagnostics[..] {
        [ScanDiagnostic::RunIdMismatch { run_id, declared, .. }] => {
            assert_eq!(run_id, "1756000000-1-0");
            assert_eq!(declared, "some-other-run");
        }
        other => panic!("expected one RunIdMismatch, got {other:?}"),
    }
    assert_eq!(scan.diagnostics[0].severity(), DiagnosticSeverity::Warning);
}

/// Insertion order is whatever the writers did; the scan's order is a RULE, by id.
#[test]
fn runs_are_scanned_in_id_order_whatever_order_they_were_written_in() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("runs").join("runs.db");
    for id in ["1756000200-1-0", "1756000000-1-0", "1756000100-1-0"] {
        finished_run(&root, id, "backtest");
    }
    let ids: Vec<String> = scan_runs(&root).runs.iter().map(|r| r.run_id.clone()).collect();
    assert_eq!(ids, vec!["1756000000-1-0", "1756000100-1-0", "1756000200-1-0"]);
}

/// ⚠ THE SEARCH-PARENT LAYOUT DECISION: a parameter search keeps its trials as LINES of one file of its run
/// (`trials.jsonl`), so three trials plus the search's extra files are ONE row and ZERO diagnostics
/// (`crates/vike-backtest/src/search/trial_ledger.rs`'s `TRIALS_FILE` carries the argument).
#[test]
fn a_search_parent_lists_as_one_row_whatever_it_holds() {
    let tmp = tempfile::tempdir().unwrap();
    let runs = tmp.path().join("runs").join("runs.db");
    let dir = plant_raw(&runs, "1756000000-77-0", &manifest_json("1756000000-77-0", "search"), &[]);
    crate::write_run_file(&dir, "search.json", b"{}\n").unwrap();
    crate::append_run_file(&dir, "trials.jsonl", b"{\"n\":0}\n{\"n\":1}\n{\"n\":2}\n").unwrap();
    let scan = scan_runs(&runs);
    assert_eq!(scan.runs.len(), 1, "one row, not one per trial: {:?}", scan.runs);
    assert!(scan.diagnostics.is_empty(), "{:?}", scan.diagnostics);
}

/// …and the measurement that makes the row above worth having: runs named `<id>#<n>` — the spelling the search
/// layout rejected — DO become rows, one per trial.
#[test]
fn sibling_child_runs_would_each_become_a_row() {
    let tmp = tempfile::tempdir().unwrap();
    let siblings = tmp.path().join("siblings.db");
    for name in ["1756000000-77-0", "1756000000-77-0#0", "1756000000-77-0#1"] {
        finished_run(&siblings, name, "search");
    }
    assert_eq!(scan_runs(&siblings).runs.len(), 3, "the cost the one-run-per-search layout avoids");
}

/// A run saved in a FOLDER before the runs database (decision 0078's amendment of 2026-12-15: `<home>/runs/<id>/`
/// beside `<home>/runs/runs.db`) is NOT read: each is a named diagnostic saying to remove it, never a row and never a crash,
/// and a dot-entry or a loose file in that folder is not named.
#[test]
fn a_run_saved_in_a_folder_before_the_database_is_named_and_not_read() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("runs").join("runs.db");
    finished_run(&root, "1756000000-1-0", "backtest");
    let old = tmp.path().join("runs").join("1756000100-1-0");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join(MANIFEST_FILE), manifest_json("1756000100-1-0", "backtest")).unwrap();
    std::fs::create_dir_all(tmp.path().join("runs").join(".git")).unwrap();
    std::fs::write(tmp.path().join("runs").join("README.md"), "# my runs\n").unwrap();
    // A folder whose name is no run id is no old run either.
    std::fs::create_dir_all(tmp.path().join("runs").join("scratch")).unwrap();

    let scan = scan_runs(&root);

    assert_eq!(scan.runs.len(), 1, "only the database's run lists");
    match &scan.diagnostics[..] {
        [ScanDiagnostic::RunUnreadable { run_id, path, error }] => {
            assert_eq!(run_id, "1756000100-1-0");
            assert_eq!(path, &old);
            assert!(error.contains("remove the folder"), "{error}");
        }
        other => panic!("expected one RunUnreadable, got {other:?}"),
    }
    assert!(crate::read_manifest(&root.join("1756000100-1-0")).is_err(), "nothing migrated it");
}

/// A run lists whether it holds its report by the sections it holds (the section the report is made from, or a
/// backtest's answer), no section inflated: a run with neither lists with no report.
#[test]
fn a_run_lists_whether_it_holds_its_report() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("runs").join("runs.db");
    for (id, section) in
        [("1756000000-1-0", crate::ANSWER_SECTION), ("1756000100-1-0", crate::CONFIG_SECTION)]
    {
        let mut results = crate::RunWriter::create_in(&root.join(id)).unwrap();
        results.section(section, b"{}").unwrap();
        results.finish_run(&super::a_manifest(id)).unwrap();
    }
    let scan = scan_runs(&root);
    let held: Vec<bool> = scan.runs.iter().map(|run| run.has_report).collect();
    assert_eq!(held, [true, false], "{:?}", scan.diagnostics);
}
