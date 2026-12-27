//! The indexed reads of a runs database (`crate::index`): they read as the common scan, the listing, the lookup and
//! the retention agree over them, a run written or removed is seen at the next read, and a database being read stalls
//! no other.

use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use super::*;

/// A finished backtest `run_id` of `file` keyed `key`, written through the production writer.
fn plant(runs: &Path, run_id: &str, file: &str, key: &str) {
    let mut manifest = a_manifest(run_id);
    manifest.detail = json!({ "protocol": "single", "strategy_file": file, INPUT_KEY: key, "equity_log": [1, 2] });
    write_run(&runs.join(run_id), &manifest, &json!({})).unwrap();
}

/// The same, under the row `row` while its manifest names `run_id` (a manifest written for another run).
fn plant_as(runs: &Path, row: &str, run_id: &str, file: &str, key: &str) {
    let mut manifest = a_manifest(run_id);
    manifest.detail = json!({ "protocol": "single", "strategy_file": file, INPUT_KEY: key });
    write_run(&runs.join(row), &manifest, &json!({})).unwrap();
}

fn ids(scan: &RunScan) -> Vec<&str> {
    scan.runs.iter().map(|run| run.run_id.as_str()).collect()
}

/// **The indexed listing reads as the common scan, and the listing, the lookup and the retention agree over it**:
/// over keyed backtests, a study, a run being written, a manifest that does not read and one naming another run, its
/// rows are [`scan_runs_common`]'s to the byte, each run's input key is its whole manifest's, the runs the retention
/// lets go are the ones it lets go over the whole read, and the prune removes them.
#[test]
fn the_indexed_listing_reads_as_the_common_scan_and_its_three_readers_agree() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    plant(&runs, "1800000000-a-0", "trend/sma.rs", "k1");
    plant(&runs, "1800000001-a-0", "trend/sma.rs", "k2");
    plant(&runs, "1800000002-a-0", "fade/rsi.rs", "k1");
    plant_as(&runs, "1800000003-moved-0", "1800000003-a-0", "fade/rsi.rs", "k3");
    let mut study = a_manifest("1800000004-s-0");
    study.kind = "study".to_string();
    study.detail = json!({ "anything": 1 });
    write_run(&runs.join("1800000004-s-0"), &study, &json!({})).unwrap();
    plant_unfinished(&runs, "1800000005-open-0", true);
    plant_raw(&runs, "1800000006-broken-0", "{", &[]);

    let indexed = scan_runs_indexed(&runs);
    assert_eq!(
        format!("{indexed:?}"),
        format!("{:?}", scan_runs_common(&runs)),
        "the listing's rows"
    );
    assert_eq!(
        ids(&indexed),
        [
            "1800000000-a-0",
            "1800000001-a-0",
            "1800000002-a-0",
            "1800000003-moved-0",
            "1800000004-s-0"
        ]
    );
    assert_eq!(indexed.diagnostics.len(), 3, "the moved, the open and the broken run");
    for run in &indexed.runs {
        let whole = read_manifest(&run.dir).unwrap();
        assert_eq!(
            run.manifest.input_key(),
            whole.input_key(),
            "the lookup's key of {}",
            run.run_id
        );
    }
    let keep = RunRetention { keep_per_strategy: 1, marks_root: root.path().join("marks") };
    let over = |scan: &RunScan| -> Vec<String> {
        keep.runs_to_prune(scan).unwrap().into_iter().map(|run| run.run_id.clone()).collect()
    };
    let chosen = over(&indexed);
    assert_eq!(chosen, over(&scan_runs(&runs)));
    assert_eq!(chosen, ["1800000002-a-0", "1800000000-a-0"], "by strategy file, then oldest first");
    assert_eq!(keep.prune(&runs).unwrap(), chosen);
    let after = scan_runs_indexed(&runs);
    assert_eq!(ids(&after), ["1800000001-a-0", "1800000003-moved-0", "1800000004-s-0"]);
    assert_eq!(format!("{after:?}"), format!("{:?}", scan_runs_common(&runs)));
}

/// **A run written or removed after a read is seen at the next**, with nothing told to anyone: the database is the
/// index. A job's run open from its submit is unfinished until its manifest lands.
#[test]
fn a_run_written_or_removed_after_a_read_is_seen_at_the_next() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    assert!(scan_runs_indexed(&runs).runs.is_empty(), "no database yet: no run, no diagnostic");
    plant(&runs, "1800000000-a-0", "a.rs", "k");
    assert_eq!(ids(&scan_runs_indexed(&runs)), ["1800000000-a-0"]);

    let open = plant_unfinished(&runs, "1800000001-a-0", true);
    let unfinished = ScanDiagnostic::RunUnfinished {
        run_id: "1800000001-a-0".to_string(),
        dir: open,
        report: true,
    };
    assert_eq!(scan_runs_indexed(&runs).diagnostics, [unfinished]);

    plant(&runs, "1800000001-a-0", "a.rs", "k");
    plant(&runs, "1800000002-a-0", "b.rs", "k");
    remove_run(&runs, "1800000000-a-0").unwrap();
    let after = scan_runs_indexed(&runs);
    assert_eq!(ids(&after), ["1800000001-a-0", "1800000002-a-0"]);
    assert!(after.diagnostics.is_empty(), "{:?}", after.diagnostics);
    assert_eq!(format!("{after:?}"), format!("{:?}", scan_runs_common(&runs)));
}

/// **The keyed lookup answers what the linear look over the rows answered** (the old `newest_keyed` filter, kept here
/// as the oracle): over runs sharing keys (a tie answers newest first), a key no lowercase sha256, an upper-case twin of
/// one, a run whose manifest names another, a study and a broken and an unfinished run, every key and a miss find the
/// same runs in the same order, and again after a run is added and one removed.
#[test]
fn the_keyed_lookup_answers_as_the_linear_look_over_the_rows() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let upper = FP.to_uppercase();
    let keys = [FP, "k1", upper.as_str(), FP, "k1", FP];
    for (i, key) in keys.iter().enumerate() {
        let id = format!("18000000{i:02}-a-0");
        let file = ["a.rs", "b.rs"][i % 2];
        if i == 3 {
            plant_as(&runs, "1800000003-moved-0", &id, file, key);
        } else {
            plant(&runs, &id, file, key);
        }
    }
    let mut study = a_manifest("1800000010-s-0");
    study.kind = "study".to_string();
    study.detail = json!({ INPUT_KEY: FP });
    write_run(&runs.join("1800000010-s-0"), &study, &json!({})).unwrap();
    plant_unfinished(&runs, "1800000011-open-0", false);
    plant_raw(&runs, "1800000012-broken-0", "{", &[]);

    let agree = |runs: &Path| {
        let scan = scan_runs_indexed(runs);
        for key in [FP, "k1", upper.as_str(), "k2", ""] {
            let linear: Vec<String> = scan
                .runs
                .iter()
                .rev()
                .filter(|run| run.manifest.input_key() == Some(key))
                .map(|run| run.run_id.clone())
                .collect();
            let keyed: Vec<String> = keyed_runs_indexed(runs, &InputKey::parse(key))
                .iter()
                .map(|run| run.run_id.clone())
                .collect();
            assert_eq!(keyed, linear, "{key:?}");
        }
    };
    agree(&runs);
    let found = |key: &str| keyed_runs_indexed(&runs, &InputKey::parse(key)).len();
    assert_eq!((found(FP), found("k1"), found(&upper)), (4, 2, 1));
    plant(&runs, "1800000020-a-0", "a.rs", FP);
    remove_run(&runs, "1800000000-a-0").unwrap();
    agree(&runs);
    let newest = keyed_runs_indexed(&runs, &InputKey::parse(FP));
    assert_eq!(newest[0].run_id, "1800000020-a-0", "newest first");
}

/// **A database being read stalls no other** (u25: with a runs database per user, one user's first request must not
/// stall everyone's lookups): while one database's connection is held, as a long read holds it, another's read
/// completes.
#[test]
fn a_database_being_read_stalls_no_other() {
    let tmp = tempfile::tempdir().unwrap();
    let (slow, other) = (tmp.path().join("slow.db"), tmp.path().join("other.db"));
    plant(&slow, "1800000000-a-0", "a.rs", "k");
    plant(&other, "1800000000-a-0", "a.rs", "k");
    let held = crate::store::database(&slow, false).unwrap().expect("the database is there");
    let _reading = held.lock().unwrap();
    let (sent, read) = mpsc::channel();
    let other_root = other;
    std::thread::spawn(move || sent.send(scan_runs_indexed(&other_root).runs.len()).unwrap());
    assert_eq!(
        read.recv_timeout(Duration::from_secs(60)),
        Ok(1),
        "the other database waited for this one"
    );
}
