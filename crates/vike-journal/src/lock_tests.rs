//! The duplicate-instance interlock tests: `JournalLock` itself, then `Journal::open`.

use super::*;
use vike_order_sessions::test_support::table;

use crate::format::BASE_VERSION;
use crate::record::record_sequence;
use crate::testutil::{caught_up, ingest, prune_closed, segment_files, small_config, tmp_dir};
use crate::{Journal, JournalFileConfig};

/// A first acquire on a fresh directory succeeds and materializes the sentinel.
#[test]
fn acquire_creates_the_sentinel_and_succeeds() {
    let dir = tmp_dir("acquire");
    let g = JournalLock::acquire(&dir).unwrap();
    assert!(dir.join(LOCK_FILE).exists(), "the sentinel file is created inside the dir");
    drop(g);
}

/// **A dropped lock is free at once while a copy of its handle lives**: the copy a child process holds between its
/// fork and its `exec` when another thread spawns it while the lock is held (the module doc's RELEASE). Before the
/// guard unlocked on drop, the reacquire here was refused, as a boot restore's then the core's open was in the
/// vike-core integration binary under load.
#[test]
fn a_dropped_lock_is_free_while_a_copy_of_its_handle_lives() {
    let dir = tmp_dir("held-copy");
    let first = JournalLock::acquire(&dir).unwrap();
    let copy = first.file.try_clone().expect("a second handle on the same open file");
    drop(first);
    let again =
        JournalLock::acquire(&dir).expect("the dropped lock is free, the copy alive or not");
    drop(again);
    drop(copy);
}

/// A second acquire while the first guard LIVES is refused, with an actionable error that
/// names the directory.
#[test]
fn a_second_acquire_while_the_first_lives_is_refused() {
    let dir = tmp_dir("contend");
    let first = JournalLock::acquire(&dir).unwrap();
    let err = JournalLock::acquire(&dir).expect_err("the second acquire must be refused");
    assert_eq!(err.kind(), io::ErrorKind::AddrInUse, "refusal is AddrInUse, not a generic io");
    let msg = err.to_string();
    let want = dir.display().to_string();
    assert!(msg.contains(want.as_str()), "the error names the journal dir: {msg}");
    drop(first);
}

/// The lock releases on drop — a LEFTOVER sentinel file is not a stale lock, so the next
/// instance starts cleanly (the crash-restart case).
#[test]
fn the_lock_releases_on_drop_and_a_leftover_sentinel_is_not_stale() {
    let dir = tmp_dir("release");
    let first = JournalLock::acquire(&dir).unwrap();
    drop(first);
    assert!(dir.join(LOCK_FILE).exists(), "the sentinel file survives (never unlinked)");
    let second = JournalLock::acquire(&dir).expect("a released lock re-acquires");
    drop(second);
}

/// Two DIFFERENT directories lock independently — the interlock is per journal dir, not global.
#[test]
fn two_different_dirs_lock_independently() {
    let a = tmp_dir("indep-a");
    let b = tmp_dir("indep-b");
    let ga = JournalLock::acquire(&a).unwrap();
    let gb = JournalLock::acquire(&b).expect("a different dir is unaffected");
    drop(ga);
    drop(gb);
}

// ---- duplicate-instance interlock (see `crate::lock`) ---------------------------------------

/// (a) A FIRST open of a fresh directory succeeds and takes the directory lock.
#[test]
fn first_open_succeeds_and_takes_the_directory_lock() {
    let dir = tmp_dir("lock-first");
    let j = Journal::open(&dir, small_config()).unwrap();
    assert!(
        dir.join(crate::lock::LOCK_FILE).exists(),
        "opening a journal materializes the interlock sentinel next to the segments"
    );
    assert_eq!(j.next_sequence(), 0, "a fresh journal still starts at seq 0");
    drop(j);
}

/// (b) A SECOND open of the SAME directory while the first journal is ALIVE is refused — fast,
/// with an actionable error naming the directory, never a silent second writer. This is the
/// double-launch case: two writers interleave frames and break the replay determinism fence.
#[test]
fn a_second_open_of_the_same_dir_is_refused_while_the_first_lives() {
    let dir = tmp_dir("lock-second");
    let first = Journal::open(&dir, small_config()).unwrap();
    // `Journal` holds an `MmapMut` (no `Debug`), so `unwrap_err()` isn't available —
    // match, exactly as `open_refuses_to_resume_a_segment_with_an_unsupported_version` does.
    match Journal::open(&dir, small_config()) {
        Ok(_) => panic!(
            "a second writer on one journal directory must be refused — two mmap writers \
                 interleave WAL frames and corrupt the determinism fence"
        ),
        Err(e) => {
            assert_eq!(
                e.kind(),
                io::ErrorKind::AddrInUse,
                "the refusal is the distinctive AddrInUse, not a generic io error"
            );
            let msg = e.to_string();
            let want = dir.display().to_string();
            assert!(msg.contains(want.as_str()), "the error names the journal dir: {msg}");
        }
    }
    drop(first);
}

/// (c) After the first guard DROPS the lock is released, so a later open of the same directory
/// succeeds and resumes the sequence. The leftover `LOCK` file is not a stale lock — which is
/// exactly the crash-restart shape (a killed process's handle is closed by the OS).
#[test]
fn a_new_open_succeeds_after_the_first_journal_drops() {
    let dir = tmp_dir("lock-release");
    let mut first = Journal::open(&dir, small_config()).unwrap();
    first.share_order_sessions(table());
    first.append_command(1_000, &ingest(0)).unwrap();
    drop(first);
    assert!(
        dir.join(crate::lock::LOCK_FILE).exists(),
        "the sentinel FILE survives the drop (only the lock is released)"
    );
    let second = Journal::open(&dir, small_config())
        .expect("a released directory re-opens — a leftover sentinel is never a stale lock");
    assert_eq!(second.next_sequence(), 1, "the re-opened journal resumes the sequence");
    drop(second);
}

/// (d) Two DIFFERENT directories open fine at the same time — the interlock is per journal
/// directory, not a process-global singleton (multi-core/multi-profile sessions still work).
#[test]
fn two_different_journal_dirs_open_concurrently() {
    let a = tmp_dir("lock-dir-a");
    let b = tmp_dir("lock-dir-b");
    let mut ja = Journal::open(&a, small_config()).unwrap();
    ja.share_order_sessions(table());
    let mut jb = Journal::open(&b, small_config())
        .expect("a DIFFERENT journal dir is unaffected by the first one's lock");
    jb.share_order_sessions(table());
    ja.append_command(1_000, &ingest(0)).unwrap();
    jb.append_command(1_000, &ingest(1)).unwrap();
    drop(ja);
    drop(jb);
    assert_eq!(Journal::read_all(&a, &table()).unwrap().len(), 1);
    assert_eq!(Journal::read_all(&b, &table()).unwrap().len(), 1);
}

/// The OFF/unchanged path: the interlock adds a sibling sentinel FILE and NOTHING else. No
/// journal record, no segment byte, no new dir entry any reader sees — `read_all`,
/// `latest_segment_version` and `prune_before_latest_snap` all key off the `journal-*.vjl`
/// name, so the recorded stream (and therefore every `state_hash`) is byte-for-byte what it was
/// before the lock existed. Pruning likewise never touches the sentinel.
#[test]
fn the_interlock_adds_no_record_and_is_invisible_to_every_reader() {
    let dir = tmp_dir("lock-inert");
    let mut j = Journal::open(&dir, small_config()).unwrap();
    j.share_order_sessions(table());
    for i in 0..5 {
        j.append_command(1_000 + i as i64, &ingest(i)).unwrap();
    }
    drop(j);

    assert!(dir.join(crate::lock::LOCK_FILE).exists(), "the sentinel is present");
    assert_eq!(segment_files(&dir).len(), 1, "the sentinel is NOT counted as a segment");
    let back = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(back.len(), 5, "the interlock appends no record of its own");
    let sequences: Vec<u64> = back.iter().map(record_sequence).collect();
    assert_eq!(sequences, vec![0, 1, 2, 3, 4], "seqs are exactly what they were before the lock");
    assert_eq!(
        Journal::latest_segment_version(&dir).unwrap(),
        Some(BASE_VERSION),
        "the sentinel is skipped by the version probe (it carries no MAGIC)"
    );

    // No Snapshot anywhere ⇒ prune is a no-op, and it never removes the sentinel.
    prune_closed(&dir).unwrap();
    assert_eq!(segment_files(&dir).len(), 1);
    assert!(dir.join(crate::lock::LOCK_FILE).exists(), "prune leaves the sentinel");
    assert_eq!(Journal::read_all(&dir, &table()).unwrap().len(), 5);
}

/// A segment ROLL must CARRY the directory lock, not drop it: `roll` rebuilds the whole
/// `Journal` and assigns it over `*self`, so a naive swap would release the interlock
/// mid-session and let a second instance in. Roll the journal, then prove a concurrent open is
/// STILL refused while the rolled journal lives.
#[test]
fn the_lock_survives_a_segment_roll() {
    let dir = tmp_dir("lock-roll");
    let config = JournalFileConfig { segment_bytes: 4 * 1024, flush_every: 64 };
    let mut j = Journal::open(&dir, config.clone()).unwrap();
    j.share_order_sessions(table());
    for i in 0..200 {
        j.append_command(1_000 + i as i64, &ingest(i)).unwrap();
    }
    // The write thread makes a rolled segment's file; wait for it before counting the files.
    caught_up(&j);
    j.flush().unwrap();
    assert!(segment_files(&dir).len() >= 2, "precondition: the journal actually rolled");
    match Journal::open(&dir, config.clone()) {
        Ok(_) => panic!("the interlock must still be held after a segment roll"),
        Err(e) => assert_eq!(e.kind(), io::ErrorKind::AddrInUse),
    }
    drop(j);
    // and it IS released once the rolled journal drops
    let reopened = Journal::open(&dir, config).expect("released after the rolled drop");
    drop(reopened);
}
