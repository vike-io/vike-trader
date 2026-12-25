//! The runs database itself (`crate::store`): a damaged file is reported and never recreated, a removal hands its
//! pages back, a file of a run grows by appends, and the two removers and the minter keep their rules.

use std::assert_matches;

use super::*;

/// **A file that is no SQLite database where the runs database belongs is REPORTED, never recreated**: every scan
/// names it as the unreadable root, and its bytes are what they were (it is user data, whatever it is).
#[test]
fn a_file_that_is_no_database_is_reported_and_never_recreated() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let bytes = "not a database ".repeat(400);
    std::fs::create_dir_all(runs.parent().unwrap()).unwrap();
    std::fs::write(&runs, &bytes).unwrap();

    for _ in 0..2 {
        let scan = scan_runs(&runs);
        assert!(scan.runs.is_empty());
        assert_matches!(&scan.diagnostics[..], [ScanDiagnostic::RootUnreadable { .. }]);
    }
    assert!(create_run_dir(&runs, 1_756_000_000, None).is_err(), "nothing is minted over it");
    assert_eq!(std::fs::read(&runs).unwrap(), bytes.as_bytes(), "the file is untouched");
}

/// A deterministic run of incompressible bytes (xorshift), so a section keeps its size once deflated.
fn noise(len: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect()
}

/// **A removal hands its pages back**: the used bytes a home's budget counts fall by about the run's size at once, and
/// the file itself shrinks after the vacuum `remove_run` runs (`auto_vacuum = INCREMENTAL`).
#[test]
fn a_removed_run_frees_its_used_bytes_and_shrinks_the_file() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let kept = create_run_dir(&runs, 1_756_000_000, None).unwrap();
    write_run(&kept.path, &a_manifest(&kept.run_id), &json!({})).unwrap();
    let big = create_run_dir(&runs, 1_756_000_001, None).unwrap();
    let mut results = RunWriter::create_in(&big.path).unwrap();
    results.section(EQUITY_LOG_SECTION, &noise(1 << 20)).unwrap();
    results.finish_run(&a_manifest(&big.run_id)).unwrap();
    let file = |runs: &std::path::Path| {
        // The WAL holds the pages until a checkpoint; the file's length is read once they are in it.
        let handle = crate::store::database(runs, false).unwrap().unwrap();
        handle.lock().unwrap().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
        std::fs::metadata(runs).unwrap().len()
    };
    let (used, length) = (used_bytes(&runs).unwrap(), file(&runs));
    assert!(used > 1 << 20, "the run's megabyte is counted: {used}");

    remove_run(&runs, &big.run_id).unwrap();

    let (after, shrunk) = (used_bytes(&runs).unwrap(), file(&runs));
    assert!(
        after + (1 << 20) <= used + 64 * 1024,
        "the used bytes fell by the run: {used} -> {after}"
    );
    assert!(shrunk + (1 << 19) < length, "the vacuum gave the pages back: {length} -> {shrunk}");
    assert!(read_manifest(&kept.path).is_ok(), "the other run is whole");
}

/// **A file of a run grows by appends** (a search's ledger): two appends read back as their concatenation, kept as
/// they are; a file written whole replaces its namesake; a run that is not minted takes no file.
#[test]
fn a_runs_file_grows_by_appends_and_a_run_not_minted_takes_none() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let run = create_run_dir(&runs, 1_756_000_000, None).unwrap();
    append_run_file(&run.path, "trials.jsonl", b"{\"n\":0}\n").unwrap();
    append_run_file(&run.path, "trials.jsonl", b"{\"n\":1}\n").unwrap();
    assert_eq!(read_run_file(&run.path, "trials.jsonl").unwrap(), b"{\"n\":0}\n{\"n\":1}\n");
    write_run_file(&run.path, "search.json", b"{}\n").unwrap();
    write_run_file(&run.path, "search.json", b"{\"again\":1}\n").unwrap();
    assert_eq!(read_run_file(&run.path, "search.json").unwrap(), b"{\"again\":1}\n");
    assert_eq!(run_files(&run.path).unwrap().unwrap(), ["trials.jsonl", "search.json"]);

    let nowhere = runs.join("1756000099-1-0");
    assert_matches!(
        write_run_file(&nowhere, "search.json", b"{}"),
        Err(RunPersistError::Write { .. })
    );
    assert_matches!(
        append_run_file(&nowhere, "trials.jsonl", b"{}"),
        Err(RunPersistError::Write { .. })
    );
    assert!(!run_exists(&nowhere), "writing a file mints no run");
    assert!(
        append_run_file(&run.path, "search.json", b"x").is_err(),
        "a file kept compressed is not appended to"
    );
}

/// **The unfinished remover takes a minted run and refuses a finished one**, and the finished remover the reverse.
#[test]
fn each_remover_takes_its_own_state_of_run_only() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let minted = create_run_dir(&runs, 1_756_000_000, None).unwrap();
    let finished = create_run_dir(&runs, 1_756_000_001, None).unwrap();
    write_run(&finished.path, &a_manifest(&finished.run_id), &json!({})).unwrap();

    assert!(remove_unfinished_run(&runs, &finished).unwrap_err().contains("finished run"));
    assert!(remove_run(&runs, &minted.run_id).is_err(), "a run still being written is not removed");
    remove_unfinished_run(&runs, &minted).unwrap();
    assert!(!run_exists(&minted.path));
    assert!(run_exists(&finished.path), "the finished run is untouched");
}

/// **The minter's collision rule holds in the database**: a second run in the same second with the same address
/// takes the next seq.
#[test]
fn a_second_run_of_one_second_and_one_address_takes_the_next_seq() {
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("runs").join("runs.db");
    let first = create_run_dir(&runs, 1_756_000_000, Some(FP)).unwrap();
    let second = create_run_dir(&runs, 1_756_000_000, Some(FP)).unwrap();
    assert_eq!(first.run_id, run_id_at(1_756_000_000, Some(FP), 0));
    assert_eq!(second.run_id, run_id_at(1_756_000_000, Some(FP), 1));
}

/// **A database's first open holds that database alone**: while one home's open waits (here on another writer holding
/// its file), another home's database opens at once, never queued behind it (`crate::store::database`'s slot).
#[test]
fn an_open_that_waits_on_its_file_never_holds_another_homes_database() {
    let root = tempfile::tempdir().unwrap();
    let held = root.path().join("a").join("runs").join("runs.db");
    let other = root.path().join("b").join("runs").join("runs.db");
    std::fs::create_dir_all(held.parent().unwrap()).unwrap();
    // Another writer holds the file: the open's pragmas and steps wait on it for up to `BUSY_WAIT`.
    let writer = rusqlite::Connection::open(&held).unwrap();
    writer.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    let opening = std::thread::spawn({
        let held = held.clone();
        move || crate::store::database(&held, true).map(|handle| handle.is_some())
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    let started = std::time::Instant::now();
    assert!(crate::store::database(&other, true).unwrap().is_some());
    let waited = started.elapsed();
    assert!(!opening.is_finished(), "the held file's open is still waiting on its writer");
    writer.execute_batch("COMMIT;").unwrap();
    drop(writer);
    assert_eq!(opening.join().unwrap(), Ok(true), "the held file opens once its writer lets go");
    assert!(waited < crate::store::BUSY_WAIT / 3, "another home's open waited {waited:?}");
}
