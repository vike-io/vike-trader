//! The journal on disk: a sequence gap, a snapshot larger than a segment, and torn, broken and waker tails.

use super::*;

/// A segment's header length (`vike_journal`'s private `format::HEADER`: magic, version, first
/// seq). The byte surgery below starts after it.
const HEADER: usize = 16;

/// **A journal whose sequences skip is said, never refused.** A segment lost from the middle (what a write thread
/// that gave up at a stop could not keep) leaves a gap no reader notices: the restore names the missing records, in an
/// ERROR and a note, and goes on.
#[test]
fn a_gap_in_the_sequences_is_named_and_the_restore_goes_on() {
    let dir = Scratch::reserved("boot-restore-gap");
    let tmp = Scratch::created("boot-restore-gap-tmp");
    let mut j = Journal::open(&dir, JournalFileConfig { segment_bytes: 16 * 1024, flush_every: 8 })
        .unwrap();
    j.share_order_sessions(vike_order_sessions::test_support::table());
    for n in 0..9_u64 {
        // ~4 KiB each into 16 KiB segments: three segments
        let fat = OrderIntent::Cancel(vike_order_sessions::test_support::key(&format!(
            "c{n}-{}",
            "x".repeat(4000)
        )));
        j.append_command(n as i64, &Ingest::Command(Command::Order(fat))).unwrap();
    }
    drop(j);
    let segment = |index: u64| dir.join(format!("journal-{index:08}.vjl"));
    let first_sequence = |index: u64| {
        u64::from_le_bytes(std::fs::read(segment(index)).unwrap()[8..16].try_into().unwrap())
    };
    let missing = (first_sequence(1), first_sequence(2) - 1);
    std::fs::remove_file(segment(1)).unwrap();

    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal_at(&dir, 16 * 1024, 1_000)),
        &tmp,
        42,
        &[],
    )
    .expect("a gap never refuses the start");
    assert!(
        restore.notes().iter().any(|n| matches!(
            n,
            NoteCoreJournalRestore::RecordsMissing { first, last, .. } if (*first, *last) == missing
        )),
        "no note says records {missing:?} are missing: {:?}",
        restore.notes()
    );
}

/// **A `Snapshot` larger than a journal segment is written, read back and restored** (decision 0302: a core must not
/// die on data it wrote itself). The late-retry memory alone makes a `Snapshot` megabytes long, and a run profile's
/// `sinks.journal.segment_bytes` is only checked to be above zero: the core thread panicked in the journal's
/// `stage_write` ("a frame past the stage") at its first such `Snapshot`, the cadence one and the exit one alike.
#[test]
fn a_snapshot_larger_than_a_segment_is_written_and_restored() {
    const SEGMENT: u64 = 64 * 1024;
    let dir = Scratch::reserved("boot-restore-oversized-snapshot");
    let tmp = Scratch::created("boot-restore-oversized-snapshot-tmp");
    // ~40 bytes a pair: every `Snapshot` is several segments long, every other record fits in one.
    let memory: Vec<(OrderClientId, i64)> =
        (0..10_000).map(|n| (format!("late-retry-order-client-id-{n:06}").into(), n)).collect();
    let handle = spawn_core(
        sim_engine(),
        CoreConfig {
            seed_cash: 1_000.0,
            clock: counter_clock(),
            // each a key of the table the test core files under
            recent_order_client_ids: memory
                .iter()
                .map(|(id, at)| (vike_order_sessions::test_support::key(id.as_str()), *at))
                .collect(),
            // a cadence `Snapshot` after every journaled record, then the exit one
            journal_fence_waits_out_stalls: true,
            journal: Some(journal_at(&dir, SEGMENT, 1)),
            ..CoreConfig::default()
        },
    );
    handle.event_sender().blocking_send(sim_bare_fill("t-big", 1.0, 100.0)).unwrap();
    wait_for(&handle, "the position", |s| every_position(s).len() == 1);
    handle.shutdown_and_join();

    let longest = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| {
            let p = e.unwrap().path();
            p.extension().is_some_and(|x| x == "vjl").then(|| std::fs::metadata(&p).unwrap().len())
        })
        .max();
    assert!(longest > Some(SEGMENT), "a Snapshot's segment is sized for it: {longest:?}");
    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal_at(&dir, SEGMENT, 1)),
        &tmp,
        42,
        &[],
    )
    .expect("readable");
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    assert_eq!(restore.restored_engines().len(), 1);
    let recent = restore.recent_order_client_ids();
    let restored: std::collections::HashSet<_> = recent.iter().collect();
    assert!(
        memory.iter().all(|pair| restored.contains(pair)),
        "the late-retry memory came back whole from the oversized Snapshot ({} of {})",
        restored.len(),
        memory.len()
    );
}

/// A TORN length prefix at the end of the last segment (an ordinary crash mid-append): the readable
/// prefix restores, the segment is COPIED to `torn/` first (a later prune deletes the segment),
/// the note says so, and the journal then opens and continues.
#[test]
fn a_torn_tail_restores_the_readable_prefix_keeps_the_evidence_and_says_so() {
    let dir = Scratch::reserved("boot-restore-torn");
    let tmp = Scratch::created("boot-restore-torn-tmp");
    build_source_journal(&dir);
    let intact =
        Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap().len();
    let seg = last_segment(&dir);
    plant(&seg, end_of_frames(&seg), &u32::MAX.to_le_bytes());

    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        7,
        &[],
    )
    .expect("readable");
    let RestoreOutcome::TornTail { cause, kept_evidence, refolded } = restore.outcome() else {
        panic!("a torn tail, got {:?}", restore.outcome());
    };
    assert_eq!(*cause, JournalCorruptCause::OobLen);
    assert!(
        *refolded,
        "the readable prefix ends in the exit Snapshot: nothing to fold but it refolds"
    );
    let evidence = kept_evidence.as_ref().expect("the copy was kept");
    assert!(evidence.starts_with(dir.join(vike_journal::TORN_DIR)), "{}", evidence.display());
    assert_eq!(std::fs::read(evidence).unwrap(), std::fs::read(&seg).unwrap(), "byte for byte");
    assert!(
        matches!(restore.notes()[0], NoteCoreJournalRestore::TailTorn { .. }),
        "{:?}",
        restore.notes()
    );
    assert!(!restore.restored_engines().is_empty(), "the prefix restored");
    let mut config = CoreConfig::default();
    restore.apply_to(&mut config);
    assert!(config.restored_downtime_ms.is_some(), "the refolded prefix states its downtime");

    // The live core's open closes the segment at the torn frame, and the journal goes on.
    let mut j = Journal::open(&dir, small_file()).unwrap();
    j.share_order_sessions(vike_order_sessions::test_support::table());
    j.append_command(9_999, &Ingest::Event(sim_bare_fill("after", 1.0, 100.0))).unwrap();
    drop(j);
    assert_eq!(
        Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap().len(),
        intact + 1
    );
}

/// **A tail a KILL tore, a restart, and a roll: the next boot restores, never BROKEN.** A kill writes
/// no length, so the first boot reads a clean end. The records the node then appends must stay in
/// reach of every later read, across the roll the torn payload's bytes used to end a segment with
/// (every reader then halted there, and the next boot moved the whole directory aside).
#[test]
fn a_tail_a_kill_tore_never_breaks_a_later_restore() {
    let dir = Scratch::reserved("boot-restore-kill-torn");
    let tmp = Scratch::created("boot-restore-kill-torn-tmp");
    build_source_journal(&dir);
    let intact =
        Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap().len();
    let seg = last_segment(&dir);
    let at = end_of_frames(&seg);
    let room = (1 << 20) - at - 8;
    plant(&seg, at + 4, &0xDEAD_BEEF_u32.to_le_bytes());
    plant(&seg, at + 8, &vec![b'k'; room]);

    let first = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        7,
        &[],
    )
    .expect("readable");
    assert_eq!(*first.outcome(), RestoreOutcome::Full, "no length: the read ends clean");

    let mut j = Journal::open(&dir, small_file()).unwrap();
    j.share_order_sessions(vike_order_sessions::test_support::table());
    j.append_command(9_999, &Ingest::Event(sim_bare_fill("after-1", 1.0, 100.0))).unwrap();
    let long = Ingest::Command(Command::Order(OrderIntent::Cancel(
        vike_order_sessions::test_support::key(&"x".repeat(room)),
    )));
    j.append_command(10_000, &long).unwrap();
    j.append_command(10_001, &Ingest::Event(sim_bare_fill("after-2", 1.0, 100.0))).unwrap();
    drop(j);

    assert_eq!(
        Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap().len(),
        intact + 3,
        "every record reads"
    );
    let second = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        8,
        &[],
    )
    .expect("readable");
    assert!(!matches!(second.outcome(), RestoreOutcome::Broken { .. }), "{:?}", second.outcome());
}

/// A frame whose length was written whole and whose payload was not (`CheckMismatch`) at the end
/// of the last segment is a torn tail too.
#[test]
fn a_check_mismatch_tail_is_a_torn_tail_too() {
    let dir = Scratch::reserved("boot-restore-check-mismatch");
    let tmp = Scratch::created("boot-restore-check-mismatch-tmp");
    build_source_journal(&dir);
    let seg = last_segment(&dir);
    let mut frame = 8u32.to_le_bytes().to_vec();
    frame.extend_from_slice(&0xDEAD_BEEF_u32.to_le_bytes());
    frame.extend_from_slice(b"\x01\x02\x03\x04\x05\x06\x07\x08");
    plant(&seg, end_of_frames(&seg), &frame);

    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        7,
        &[],
    )
    .expect("readable");
    assert!(
        matches!(
            restore.outcome(),
            RestoreOutcome::TornTail { cause: JournalCorruptCause::CheckMismatch, .. }
        ),
        "{:?}",
        restore.outcome()
    );
}

/// Corruption ABOVE the newest `Snapshot` in an earlier segment than the last, with records written after it, is
/// BROKEN: every later read would stop at the same frame, so nothing is restored from it, the directory is moved aside
/// (not deleted), the line and the notes say so, and a fresh journal opens in its place. (Corruption BELOW the newest
/// `Snapshot`'s segment is never read, decision 0304: `crates/vike-core/src/runtime/tests/boot_reads_from_the_snapshot.rs`.)
#[test]
fn a_corrupt_frame_before_the_last_segment_moves_the_journal_aside_and_restores_nothing() {
    let root = Scratch::created("boot-restore-broken");
    let tmp = Scratch::created("boot-restore-broken-tmp");
    let dir = root.join("journal");
    let handle = spawn_core_multi(
        sim_engine(),
        Vec::new(),
        CoreConfig {
            seed_cash: 1_000.0,
            clock: counter_clock(),
            journal_fence_waits_out_stalls: true,
            journal: Some(journal_at(&dir, 4 * 1024, 8)),
            ..CoreConfig::default()
        },
    );
    let events = handle.event_sender();
    for i in 0..60 {
        events.blocking_send(sim_bare_fill(&format!("f{i}"), 1.0, 100.0)).unwrap();
    }
    handle.shutdown_and_join();
    // More records after the exit `Snapshot`, over several segments: a run that wrote no `Snapshot` before it died.
    let mut j = Journal::open(&dir, journal_at(&dir, 4 * 1024, 8).file).unwrap();
    j.share_order_sessions(vike_order_sessions::test_support::table());
    for i in 0..120 {
        j.append_command(5_000 + i, &Ingest::Event(sim_bare_fill(&format!("g{i}"), 1.0, 100.0)))
            .unwrap();
    }
    drop(j);
    // The first segment past the newest `Snapshot`'s: its first frame is corrupt, and a later segment holds records.
    let (from_newest, _) =
        Journal::read_from_latest_snap_located(&dir, &vike_order_sessions::test_support::table())
            .unwrap();
    let snap_sequence = vike_journal::record_sequence(&from_newest[0]);
    let first_sequence =
        |p: &Path| u64::from_le_bytes(std::fs::read(p).unwrap()[8..16].try_into().unwrap());
    let mut segments: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "vjl"))
        .collect();
    segments.sort();
    let corrupt = segments.iter().find(|p| first_sequence(p) > snap_sequence).unwrap().clone();
    assert!(last_segment(&dir) != corrupt, "the scenario must roll past the corrupt segment");
    let byte = std::fs::read(&corrupt).unwrap()[HEADER + 8];
    plant(&corrupt, HEADER + 8, &[byte ^ 0xFF]);

    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&journal_at(&dir, 4 * 1024, 8)),
        &tmp,
        42,
        &[],
    )
    .expect("readable");
    let RestoreOutcome::Broken { cause, moved_to } = restore.outcome() else {
        panic!("broken, got {:?}", restore.outcome());
    };
    assert_eq!(*cause, JournalCorruptCause::CheckMismatch);
    let moved = moved_to.as_ref().expect("moved aside");
    assert_eq!(moved, &root.join("journal.broken-0000000000042"));
    assert!(moved.join("journal-00000000.vjl").exists(), "nothing was deleted");
    assert_eq!(
        dir_names(&dir),
        ["execution_stream.json"],
        "the journal directory is free for a fresh journal: no segment, only the stream file naming its predecessor"
    );
    assert!(restore.restored_engines().is_empty() && restore.order_client_id_session().is_none());
    let line = restore.startup_note().unwrap();
    assert!(
        matches!(
            line,
            NoteCoreJournalRestore::Started {
                outcome: NoteCoreJournalOutcome::BrokenMoved { cause: "check_mismatch", .. },
                ..
            }
        ),
        "{line:?}"
    );
    assert!(
        restore.notes().iter().any(|n| matches!(
            n,
            NoteCoreJournalRestore::Broken { .. } | NoteCoreJournalRestore::BrokenUnreached { .. }
        )),
        "{:?}",
        restore.notes()
    );
    assert!(
        !restore.notes().iter().any(|n| matches!(
            n,
            NoteCoreJournalRestore::ProtectionLostUncounted
                | NoteCoreJournalRestore::ProtectionLost { .. }
                | NoteCoreJournalRestore::ProtectionLostHeld { .. }
        )),
        "the checkpoint below the corrupt frame read, and it armed nothing, so nothing is lost: {:?}",
        restore.notes()
    );
    let mut fresh = Journal::open(&dir, small_file()).unwrap();
    fresh.share_order_sessions(vike_order_sessions::test_support::table());
    drop(fresh);
    assert!(
        Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap().is_empty(),
        "a fresh journal"
    );
}

/// A frame that passes its checksum and is not a record (`ParseFailed`: another build wrote it) is
/// BROKEN even at the very end of the journal — it is not the shape a crash leaves.
#[test]
fn a_parse_failed_frame_is_broken_not_torn() {
    let root = Scratch::created("boot-restore-parse-failed");
    let tmp = Scratch::created("boot-restore-parse-failed-tmp");
    let dir = root.join("journal");
    build_source_journal(&dir);
    let seg = last_segment(&dir);
    let payload = br#"{"NotARecordOfThisBuild":{}}"#;
    let mut frame = (payload.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(&fnv1a32(payload).to_le_bytes());
    frame.extend_from_slice(payload);
    plant(&seg, end_of_frames(&seg), &frame);

    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(dir.clone())),
        &tmp,
        5,
        &[],
    )
    .expect("readable");
    assert!(
        matches!(
            restore.outcome(),
            RestoreOutcome::Broken { cause: JournalCorruptCause::ParseFailed, moved_to: Some(_) }
        ),
        "{:?}",
        restore.outcome()
    );
    assert_eq!(
        dir_names(&dir),
        ["execution_stream.json"],
        "no segment, only the predecessor's stream file"
    );
}

/// The names of what directory `dir` holds, sorted.
fn dir_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A crash tail of WAKER records (the live node arms the stuck-order watchdog, so its journal
/// always carries them): the refold skips them instead of refusing, counts them on the line, and
/// still folds the fill behind them.
#[test]
fn a_watchdog_tail_skips_the_waker_records_and_reports_the_count() {
    let dir = Scratch::reserved("boot-restore-wakers");
    let tmp = Scratch::created("boot-restore-wakers-tmp");
    {
        let mut j = Journal::open(&dir, small_file()).unwrap();
        j.share_order_sessions(vike_order_sessions::test_support::table());
        let engines = vec![sim_engine().snapshot_state()];
        let hash =
            vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&engines));
        j.append_snap(10, &engines, "cafef00d", 0, 0, JournalSnapshotParts::default(), hash)
            .unwrap();
        for t in 11..14 {
            j.append_command(t, &Ingest::Watchdog).unwrap();
        }
        j.append_command(14, &Ingest::Event(sim_bare_fill("w1", 1.0, 100.0))).unwrap();
    }

    let restore = restore_for_boot::<vike_order_sessions::OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        7,
        &[],
    )
    .expect("readable");
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let line = restore.startup_note().unwrap();
    assert!(
        matches!(
            line,
            NoteCoreJournalRestore::StartedCounted {
                counts: NoteCoreJournalCounts::Wakers { wakers: 3, .. },
                ..
            }
        ),
        "{line:?}"
    );
    let engine = &restore.restored_engines()[0];
    assert!(engine.seen_trade_ids.iter().any(|t| t == "w1"), "the fill behind them folded");
    assert!(engine.account.positions.iter().any(|(_, p)| p.size == 1.0));
}
