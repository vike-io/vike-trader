//! What a boot restore says: its scratch root, no journal, the refused starts, and the downtime it states.

use super::*;

/// The replay core's scratch goes under the root the caller hands in, never the system temp: a root
/// that cannot hold a directory (a FILE) makes the refold fail, naming that root, and the restore
/// falls back to the latest `Snapshot`.
#[test]
fn restore_for_boot_writes_its_scratch_under_the_given_root_not_the_system_temp() {
    let dir = Scratch::reserved("boot-restore-scratch");
    let tmp = Scratch::created("boot-restore-scratch-tmp");
    build_source_journal(&dir);
    let not_a_dir = tmp.join("not-a-dir");
    std::fs::write(&not_a_dir, b"a file").unwrap();

    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &not_a_dir,
        7,
        &[],
    )
    .unwrap();
    let RestoreOutcome::SnapOnly { why } = restore.outcome() else {
        panic!("snap-only, got {:?}", restore.outcome());
    };
    assert!(why.contains("not-a-dir"), "the refold named the root it was given: {why}");
    assert!(!restore.restored_engines().is_empty(), "the latest Snapshot still restores");
}

/// No journal configured: nothing is read, nothing is said. A configured journal whose directory
/// does not exist yet is a FRESH restore, which is said.
#[test]
fn no_journal_means_no_restore_and_no_line_and_a_missing_directory_is_fresh() {
    let tmp = Scratch::created("boot-restore-off-tmp");
    let off = restore_for_boot::<vike_order_sessions::OrderSessions>(None, &tmp, 1, &[]).unwrap();
    assert_eq!(off.outcome(), &RestoreOutcome::Off);
    assert!(off.startup_note().is_none());

    let dir = Scratch::reserved("boot-restore-fresh");
    let fresh = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        1,
        &[],
    )
    .unwrap();
    assert!(matches!(fresh.outcome(), RestoreOutcome::Fresh { .. }), "{:?}", fresh.outcome());
    let line = fresh.startup_note().unwrap();
    let NoteCoreJournalRestore::Started { outcome: NoteCoreJournalOutcome::Fresh { why }, .. } =
        &line
    else {
        panic!("{line:?}")
    };
    assert_eq!(why, "the journal directory does not exist yet");
    assert!(!dir.exists(), "a restore creates no journal directory");
}

/// A segment a NEWER build stamped (a rollback without moving the journal aside) is a refused start
/// that names the cure — not the core's `expect` panicking at the mount a moment later.
#[test]
fn a_journal_a_newer_build_wrote_is_a_refused_start() {
    let dir = Scratch::reserved("boot-restore-newer");
    let tmp = Scratch::created("boot-restore-newer-tmp");
    build_source_journal(&dir);
    let seg = last_segment(&dir);
    plant(&seg, 4, &99u32.to_le_bytes());

    let err = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        1,
        &[],
    )
    .expect_err("refused");
    assert!(err.contains("format version") && err.contains("moved aside"), "{err}");
}

/// A journal ANOTHER instance is writing (its single-writer lock held) is a refused start that
/// reads and changes nothing — even a corrupt one is not moved aside under a live writer.
#[test]
fn a_journal_another_instance_is_writing_is_refused_and_left_untouched() {
    let dir = Scratch::reserved("boot-restore-locked");
    let tmp = Scratch::created("boot-restore-locked-tmp");
    build_source_journal(&dir);
    let before =
        Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap().len();
    let mut live = Journal::open(&dir, small_file()).unwrap();
    live.share_order_sessions(vike_order_sessions::test_support::table());

    let err = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        1,
        &[],
    )
    .expect_err("refused while another writer holds the lock");
    assert!(err.contains("refused, nothing read or changed"), "{err}");
    assert!(!dir.join(vike_journal::TORN_DIR).exists(), "no copy was taken");
    drop(live);
    assert_eq!(
        Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap().len(),
        before,
        "the journal is untouched"
    );
}

/// **Only a restore that folded the journal through its last record states the node's DOWNTIME**, from that record
/// to the restore's own clock (`CoreConfig::restored_downtime_ms`, decisions 0043 and 0120 amended 2026-11-20): the
/// first reconcile pass books a fill of our own restored order only when it is stamped after that record (and before
/// the account's venue link start, else that clock). A journal a deploy moved aside leaves
/// no directory, the next boot's restore is fresh and states none, so that pass books nothing: its empty ledger
/// reads every fill the previous process folded as missing.
#[test]
fn only_a_journal_folded_to_its_last_record_states_its_end() {
    let dir = Scratch::reserved("boot-restore-journal-end");
    let tmp = Scratch::created("boot-restore-journal-end-tmp");
    build_source_journal(&dir);
    let last = records(&dir).iter().map(vike_journal::record_now_ms).max();
    assert!(last.is_some_and(|ms| ms > 0), "{last:?}");

    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        7,
        &[],
    )
    .expect("readable");
    assert_eq!(*restore.outcome(), RestoreOutcome::Full, "{:?}", restore.notes());
    let mut config = CoreConfig::default();
    restore.apply_to(&mut config);
    assert_eq!(
        config.restored_downtime_ms,
        last.map(|end| (end, 7)),
        "from the newest record's clock to the boot's"
    );

    let moved = Scratch::reserved("boot-restore-journal-end-moved");
    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(moved.to_path_buf())),
        &tmp,
        7,
        &[],
    )
    .expect("a missing directory is a fresh journal");
    assert!(matches!(restore.outcome(), RestoreOutcome::Fresh { .. }), "{:?}", restore.outcome());
    let mut config = CoreConfig::default();
    restore.apply_to(&mut config);
    assert_eq!(config.restored_downtime_ms, None, "a fresh journal states no downtime");
}
