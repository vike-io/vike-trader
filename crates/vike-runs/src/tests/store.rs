//! The runs database itself (`crate::store`): a damaged file is reported and never recreated, whether a scan at its
//! open finds the damage or a read or a write meets it after a one-run open that ran none; a removal hands its pages
//! back, a file of a run grows by appends, and the two removers and the minter keep their rules. Two measurements
//! (`--ignored`) print what the first open and each deflate level cost.

use std::assert_matches;
use std::path::{Path, PathBuf};

use super::*;

/// The words every refusal of a damaged database carries (`crate::store`'s `damaged`).
const REFUSED: &str = "fails its integrity check";

/// **A file that is no SQLite database where the runs database belongs is REPORTED, never recreated**: every scan
/// names it as the unreadable root in the words of a failed check, and its bytes are what they were (it is user data,
/// whatever it is).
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
        assert_matches!(
            &scan.diagnostics[..],
            [ScanDiagnostic::RootUnreadable { error, .. }] if error.contains(REFUSED)
        );
    }
    assert!(create_run_dir(&runs, 1_756_000_000, None).is_err(), "nothing is minted over it");
    assert_eq!(std::fs::read(&runs).unwrap(), bytes.as_bytes(), "the file is untouched");
}

/// The bytes of a runs database holding one finished run, DAMAGED where a whole-file scan sees it at once and a read
/// or a write meets it only when it touches a part: the root page of its `part` table overwritten. The bytes and the
/// run's id; [`planted`] makes a database of them.
fn a_damaged_part_table(root: &Path) -> (Vec<u8>, String) {
    let whole = root.join("whole").join("runs.db");
    let run = create_run_dir(&whole, 1_756_000_000, None).unwrap();
    write_run(&run.path, &a_manifest(&run.run_id), &json!({})).unwrap();
    let handle = crate::store::database(&whole, false).unwrap().unwrap();
    let conn = handle.lock().unwrap();
    // Every page is in the file once the WAL is checkpointed into it.
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    let (page, size) = conn
        .query_row(
            "SELECT (SELECT rootpage FROM sqlite_schema WHERE name = 'part'),
                    (SELECT page_size FROM pragma_page_size())",
            [],
            |row| Ok((row.get::<_, i64>(0)? as usize, row.get::<_, i64>(1)? as usize)),
        )
        .unwrap();
    let mut bytes = std::fs::read(&whole).unwrap();
    bytes[(page - 1) * size..page * size].fill(0xff);
    (bytes, run.run_id)
}

/// `bytes` as the runs database of the home `name` under `root`, opened by nothing yet: its path.
fn planted(root: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let runs = root.join(name).join("runs").join("runs.db");
    std::fs::create_dir_all(runs.parent().unwrap()).unwrap();
    std::fs::write(&runs, bytes).unwrap();
    runs
}

/// Whether the database at `runs` is `bytes` still, the file's 100-byte header aside: SQLite counts there every open
/// that may write (`PRAGMA auto_vacuum` sets its cookie again at each, so the change counter moves), and a database
/// that was recreated, or that a transaction wrote, differs past it.
fn kept(runs: &Path, bytes: &[u8]) -> bool {
    std::fs::read(runs).unwrap()[100..] == bytes[100..]
}

/// **A one-run open runs NO whole-file scan, and every other open does**: of two copies of one damaged file, the one
/// a one-run process opens ([`RunsDatabaseCheck::NoScan`]) serves what the damage does not touch (a scan would have
/// refused it), and the one opened by its first read is refused by the scan, nothing minted over it, its pages what
/// they were. A one-run open of no database makes none.
#[test]
fn a_one_run_open_runs_no_scan_and_every_other_open_does() {
    let root = tempfile::tempdir().unwrap();
    let (bytes, id) = a_damaged_part_table(root.path());
    let one_run = planted(root.path(), "one-run", &bytes);
    let hub = planted(root.path(), "hub", &bytes);
    let absent = root.path().join("absent").join("runs.db");

    open_runs_database(&absent, RunsDatabaseCheck::NoScan).unwrap();
    assert!(!absent.exists(), "an open that is no write makes no database");
    open_runs_database(&one_run, RunsDatabaseCheck::NoScan)
        .expect("no scan ran: a scan refuses this file");
    assert!(read_manifest(&one_run.join(&id)).is_ok(), "what the damage does not touch reads");

    let scan = scan_runs(&hub);
    assert_matches!(
        &scan.diagnostics[..],
        [ScanDiagnostic::RootUnreadable { error, .. }] if error.contains(REFUSED)
    );
    assert!(create_run_dir(&hub, 1_756_000_009, None).is_err(), "nothing is minted over it");
    assert!(kept(&hub, &bytes), "nothing of the file moved but its header's counters");
}

/// **Damage a READ meets after a one-run open is refused as a failed check is**: the read answers the refusal's words,
/// never a missing section, every later read and write of the process is refused by them, and the file's pages are
/// what they were (never recreated, no run written onto it).
#[test]
fn damage_a_read_meets_after_a_one_run_open_is_refused_as_a_failed_check() {
    let root = tempfile::tempdir().unwrap();
    let (bytes, id) = a_damaged_part_table(root.path());
    let runs = planted(root.path(), "one-run", &bytes);
    let run = runs.join(&id);
    open_runs_database(&runs, RunsDatabaseCheck::NoScan).unwrap();

    let err = read_section(&run, REPORT_SECTION).unwrap_err();

    assert_matches!(&err, RunReadError::Read { why, .. } if why.contains(REFUSED), "{err:?}");
    assert!(err.to_string().contains("NOT recreated"), "it says what to do: {err}");
    assert_matches!(
        read_manifest(&run),
        Err(RunReadError::Read { why, .. }) if why.contains(REFUSED),
        "a read the damage does not touch is refused from then on"
    );
    assert!(create_run_dir(&runs, 1_756_000_009, None).is_err(), "and so is a write");
    assert_matches!(&scan_runs(&runs).diagnostics[..], [ScanDiagnostic::RootUnreadable { .. }]);
    assert!(kept(&runs, &bytes), "nothing of the file moved but its header's counters");
}

/// **Damage a WRITE meets after a one-run open is refused the same way**: saving a run answers the refusal's words,
/// its transaction leaves nothing in the file, and every later read is refused.
#[test]
fn damage_a_write_meets_after_a_one_run_open_is_refused_and_nothing_is_written() {
    let root = tempfile::tempdir().unwrap();
    let (bytes, id) = a_damaged_part_table(root.path());
    let runs = planted(root.path(), "one-run", &bytes);
    open_runs_database(&runs, RunsDatabaseCheck::NoScan).unwrap();
    let new = "1756000009-1-0";

    let err = write_run(&runs.join(new), &a_manifest(new), &json!({})).unwrap_err();

    assert_matches!(&err, RunPersistError::Write { why, .. } if why.contains(REFUSED), "{err:?}");
    assert_matches!(
        read_manifest(&runs.join(&id)),
        Err(RunReadError::Read { why, .. }) if why.contains(REFUSED),
        "a read is refused from then on"
    );
    assert!(kept(&runs, &bytes), "nothing of the file moved but its header's counters");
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

/// **A MEASUREMENT, not a check** (on a lane, `--release`, by name, `-- --ignored --nocapture`): the first open of a
/// runs database of about 70 MB whose last writer left a WAL of about 3.6 MB behind, scanned and not, each on a copy
/// no connection of this process has opened (the file in the page cache, as a second `--local` run finds it). The
/// open reads the WAL back in both; only the scan reads the whole file.
#[test]
#[ignore = "a measurement: run it by name on a lane, --release -- --ignored --nocapture"]
fn measure_the_first_open_scanned_and_not() {
    use crate::store::RunsDatabaseCheck::{NoScan, Scan};
    let root = tempfile::tempdir().unwrap();
    let runs = root.path().join("built").join("runs.db");
    let wal = runs.with_file_name("runs.db-wal");
    // A run of 500 kB that deflate cannot shrink, so the file holds what was written.
    let section = noise(500_000);
    let mut second = 1_756_000_000;
    let mut save = || {
        let run = create_run_dir(&runs, second, None).unwrap();
        second += 1;
        let mut results = RunWriter::create_in(&run.path).unwrap();
        results.section(EQUITY_LOG_SECTION, &section).unwrap();
        results.finish_run(&a_manifest(&run.run_id)).unwrap();
    };
    (0..140).for_each(|_| save());
    let handle = crate::store::database(&runs, false).unwrap().unwrap();
    handle.lock().unwrap().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    // The WAL the next opener finds: seven runs, under the 1000 pages at which SQLite checkpoints by itself.
    (0..7).for_each(|_| save());
    let length = |path: &Path| std::fs::metadata(path).unwrap().len();
    println!("database {} bytes, WAL {} bytes", length(&runs), length(&wal));

    for round in 0..5 {
        for check in [Scan, NoScan] {
            let copy = root.path().join(format!("{check:?}-{round}")).join("runs.db");
            std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
            std::fs::copy(&runs, &copy).unwrap();
            std::fs::copy(&wal, copy.with_file_name("runs.db-wal")).unwrap();
            let started = std::time::Instant::now();
            let opened = crate::store::opened(&copy, false, check).unwrap();
            let took = started.elapsed();
            assert!(opened.is_some());
            println!("round {round}: first open {check:?} {:.1} ms", took.as_secs_f64() * 1e3);
            // The copies are not kept: a round holds two databases, never ten.
            std::fs::remove_dir_all(copy.parent().unwrap()).unwrap();
        }
    }
}

/// **A MEASUREMENT, not a check** (on a lane, `--release`, by name, `-- --ignored --nocapture`): every part of a REAL
/// saved 250k-bar run deflated at every level from 1 to 6, its bytes and the best of five timings, and the totals
/// `crate::store`'s `DEFLATE_LEVEL` is chosen by. The parts are the files of the workspace's `tmp/runs-250k-parts/`,
/// left there by `crates/vike-backtesthub/tests/engine_cli/local_request_cli.rs`'s
/// `measure_leave_the_parts_of_a_250k_bar_run` (run it first, in the same lane command).
///
/// ⚠ Add `--features flate2/zlib-rs` for the backend the released binaries deflate with: `-p vike-runs` alone builds
/// flate2 on miniz_oxide, while a build that also holds the datahub's query engine (parquet's `flate2-zlib-rs`) puts
/// every binary on zlib-rs, whose levels are other algorithms at other costs.
#[test]
#[ignore = "a measurement: run it by name on a lane, --release -- --ignored --nocapture"]
fn measure_the_deflate_levels_on_a_saved_250k_bar_run() {
    use std::io::Write;
    const LEVELS: [u32; 6] = [1, 2, 3, 4, 5, 6];
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tmp/runs-250k-parts");
    let mut parts: Vec<(String, Vec<u8>)> = std::fs::read_dir(&folder)
        .unwrap_or_else(|e| {
            panic!("{}: {e}; run the backtesthub's measurement first", folder.display())
        })
        .map(|entry| entry.unwrap())
        .map(|entry| {
            (entry.file_name().into_string().unwrap(), std::fs::read(entry.path()).unwrap())
        })
        .collect();
    parts.sort();
    let deflated = |bytes: &[u8], level: u32| {
        let mut best = (0, std::time::Duration::MAX);
        for _ in 0..5 {
            let started = std::time::Instant::now();
            let mut encoder =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::new(level));
            encoder.write_all(bytes).unwrap();
            let out = encoder.finish().unwrap();
            best = (out.len(), best.1.min(started.elapsed()));
        }
        best
    };
    let mut totals = [(0, std::time::Duration::ZERO); LEVELS.len()];
    for (name, bytes) in &parts {
        print!("{name}: raw {}", bytes.len());
        for (total, level) in totals.iter_mut().zip(LEVELS) {
            let (len, took) = deflated(bytes, level);
            print!(" | L{level} {len} B {:.2} ms", took.as_secs_f64() * 1e3);
            *total = (total.0 + len, total.1 + took);
        }
        println!();
    }
    let raw: usize = parts.iter().map(|(_, bytes)| bytes.len()).sum();
    let level_6 = totals[LEVELS.len() - 1].0 as f64;
    println!("TOTAL: raw {raw}");
    for ((len, took), level) in totals.into_iter().zip(LEVELS) {
        let (ms, over) = (took.as_secs_f64() * 1e3, (len as f64 / level_6 - 1.0) * 100.0);
        println!("level {level}: {len} B ({over:+.1}% of level 6), {ms:.2} ms");
    }
}
