//! What a crash leaves past the resume cursor, and that no read loses what is appended after it.

use super::super::*;
use super::{TAIL_SEGMENT, cancel_of, sequences_of, tail_config};
use crate::record::JournalRecord;
use crate::testutil::*;
use vike_model::test_support::file::plant;
use vike_order_sessions::test_support::table;

/// **A kill mid-frame, then a restart, then a roll: every record after the tear is read.** One shape a kill leaves
/// is the check and part of the payload with NO length (the shape the old mapped write left; the write thread's one
/// `pwrite` can leave this one or a length with a torn payload, which the boot reads as a torn tail): the read ends
/// clean there and no reader or boot sees a tear. The next open resumed AT it, so a shorter record left the torn payload
/// behind itself, the next record that did not fit rolled, and the closed segment ended in those bytes: every reader
/// halted there for good, journal-wide, over everything in the later segments.
#[test]
fn records_appended_after_a_tail_torn_by_a_kill_are_all_read() {
    let dir = tmp_dir("kill-torn");
    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    for i in 0..3 {
        j.append_command(1_000 + i as i64, &fat_ingest(i)).unwrap();
    }
    drop(j);
    let seg = segment_files(&dir).remove(0);
    let at = crate::end_of_frames(&seg);
    let room = TAIL_SEGMENT - at - 8;
    let record = JournalRecord::Command { sequence: 3, now_ms: 1_003, message: cancel_of(room) };
    let payload =
        vike_order_sessions::test_support::in_table(|| serde_json::to_vec(&record)).unwrap();
    plant(&seg, at + 4, &fnv1a32(&payload).to_le_bytes());
    plant(&seg, at + 8, &payload[..room]);
    let (records, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    assert_eq!((records.len(), halt), (3, None), "a kill writes no length: the read ends clean");

    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    assert_eq!(j.next_sequence(), 3);
    j.append_command(2_000, &ingest(10)).unwrap(); // short: it would end inside the torn payload
    j.append_command(2_001, &cancel_of(TAIL_SEGMENT / 3)).unwrap(); // too long for what is left there
    j.append_command(2_002, &ingest(12)).unwrap();
    drop(j);

    let (records, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    assert_eq!(halt, None, "nothing halts a read");
    assert_eq!(sequences_of(&records), (0..6).collect::<Vec<u64>>(), "every record, in order");
    assert_eq!(
        sequences_of(&crate::read_since(&dir, 2, &table()).unwrap()),
        [3, 4, 5],
        "the tail read agrees"
    );
    let bytes = std::fs::read(&seg).unwrap();
    assert_eq!(
        &bytes[at + 8..at + 8 + room],
        &payload[..room],
        "the torn bytes stay where they fell"
    );

    // A restart after that resumes the new segment: a clean tail takes no second roll.
    let segments = segment_files(&dir).len();
    let j = Journal::open(&dir, tail_config()).unwrap();
    assert_eq!((j.next_sequence(), segment_files(&dir).len()), (6, segments));
}

/// **A tear whose LENGTH landed (a power cut) closes its segment the same way, and only the length goes**: a read
/// reaches the records after it, and the rest of the torn bytes stay for whoever looks.
#[test]
fn a_tear_whose_length_landed_loses_only_its_length() {
    let dir = tmp_dir("power-torn");
    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    for i in 0..3 {
        j.append_command(1_000 + i as i64, &ingest(i)).unwrap();
    }
    drop(j);
    let seg = segment_files(&dir).remove(0);
    let at = crate::end_of_frames(&seg);
    let record = JournalRecord::Command { sequence: 3, now_ms: 1_003, message: ingest(3) };
    let payload =
        vike_order_sessions::test_support::in_table(|| serde_json::to_vec(&record)).unwrap();
    let landed = payload.len() / 2;
    plant(&seg, at, &(payload.len() as u32).to_le_bytes());
    plant(&seg, at + 4, &fnv1a32(&payload).to_le_bytes());
    plant(&seg, at + 8, &payload[..landed]);
    let (records, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    let halt = halt.expect("the tear halts the read");
    assert_eq!((records.len(), halt.cause), (3, crate::JournalCorruptCause::CheckMismatch));

    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    j.append_command(2_000, &ingest(10)).unwrap();
    drop(j);

    let (records, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    assert_eq!(halt, None);
    assert_eq!(sequences_of(&records), [0, 1, 2, 3]);
    let bytes = std::fs::read(&seg).unwrap();
    assert_eq!(&bytes[at..at + 4], &[0u8; 4], "the length no reader may follow");
    assert_eq!(&bytes[at + 8..at + 8 + landed], &payload[..landed], "and nothing else");
}

/// **Frames past a hole never come back behind a new frame.** A power cut can lose a page and keep the ones after it,
/// so valid frames lie past the stop. Resumed in place, a new record of the lost frame's length ended exactly on the
/// next old frame: every read then took the dead run's records for this one's.
#[test]
fn frames_past_a_hole_are_not_read_behind_a_new_frame() {
    let dir = tmp_dir("hole");
    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    for i in 0..5 {
        j.append_command(1_000 + i as i64, &ingest(i)).unwrap();
    }
    drop(j);
    let seg = segment_files(&dir).remove(0);
    let starts = frame_starts(&seg);
    plant(&seg, starts[2] + 8, &vec![0u8; starts[3] - starts[2] - 8]);

    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    assert_eq!(j.next_sequence(), 2);
    j.append_command(1_002, &ingest(7)).unwrap(); // the lost frame's own length
    drop(j);

    let records = Journal::read_all(&dir, &table()).unwrap();
    assert_eq!(sequences_of(&records), [0, 1, 2], "the two stale frames are not read");
}

/// A clean tail resumes where it stopped: an ordinary restart takes no roll, so a box that restarts often does not
/// spend a segment each time.
#[test]
fn a_clean_tail_resumes_in_its_own_segment() {
    let dir = tmp_dir("clean-tail");
    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    j.append_command(1_000, &ingest(0)).unwrap();
    drop(j);
    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    j.append_command(1_001, &ingest(1)).unwrap();
    drop(j);
    assert_eq!(segment_files(&dir).len(), 1);
    assert_eq!(sequences_of(&Journal::read_all(&dir, &table()).unwrap()), [0, 1]);
}

/// **A frame another build wrote is never overwritten by an open.** Its check passes, so it is a record that build can
/// read. The boot moves such a directory aside before the open; when that move failed, the open leaves the frame whole
/// and goes on in a new segment, and the next boot's read still names the frame.
#[test]
fn an_open_does_not_overwrite_a_frame_another_build_wrote() {
    let dir = tmp_dir("foreign-frame");
    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    j.append_command(1_000, &ingest(0)).unwrap();
    drop(j);
    let seg = segment_files(&dir).remove(0);
    let at = crate::end_of_frames(&seg);
    let payload = br#"{"NotAVariantOfThisBuild":{"sequence":1}}"#;
    let mut frame = (payload.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(&fnv1a32(payload).to_le_bytes());
    frame.extend_from_slice(payload);
    plant(&seg, at, &frame);

    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    j.append_command(2_000, &ingest(1)).unwrap();
    drop(j);

    assert_eq!(&std::fs::read(&seg).unwrap()[at..at + frame.len()], &frame[..]);
    let (_, halt) = Journal::read_all_located(&dir, &table()).unwrap();
    let halt = halt.expect("this build still cannot read it");
    assert_eq!((halt.cause, halt.in_tail), (crate::JournalCorruptCause::ParseFailed, false));
}

/// **A new segment a crash left unstamped carries the seq on.** `roll` names the file before it stamps the header, so a
/// kill between the two (or a power cut that lost the header page) leaves a highest segment of zeros. The open used to
/// stamp it `first_sequence` 0: sequences ran again from 0, `read_since` skipped them as already read, and the prune, which trusts
/// them to rise, deleted the NEWEST segment as older than the latest `Snapshot`.
#[test]
fn a_new_segment_a_crash_left_unstamped_carries_the_sequence_on() {
    let dir = tmp_dir("unstamped");
    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    for i in 0..3 {
        j.append_command(1_000 + i as i64, &ingest(i)).unwrap();
    }
    j.append_snap(
        1_003,
        &snap_engines(),
        "sess",
        7,
        0,
        crate::record::JournalSnapshotParts::default(),
        1,
    )
    .unwrap();
    drop(j);
    let next = segment_path(&dir, 1);
    std::fs::File::create(&next).unwrap().set_len(TAIL_SEGMENT as u64).unwrap();

    let mut j = Journal::open(&dir, tail_config()).unwrap();
    j.share_order_sessions(table());
    assert_eq!(j.next_sequence(), 4, "on from the segment before it");
    j.append_command(2_000, &ingest(4)).unwrap();
    drop(j);

    assert_eq!(sequences_of(&Journal::read_all(&dir, &table()).unwrap()), [0, 1, 2, 3, 4]);
    prune_closed(&dir).unwrap();
    assert_eq!(
        sequences_of(&crate::read_since(&dir, 3, &table()).unwrap()),
        [4],
        "the prune kept it"
    );
}

/// A by-hand comparison, run on two builds (it proved decision 0279 kept the format): the BYTES a
/// deterministic run leaves on disk, one line per segment file (its length and a 64-bit FNV-1a of the
/// whole file), so two builds' outputs compare line for line. 64 KiB segments so it rolls several
/// times; fat records cross pages; a v21 record raises the header mid-segment; a reopen resumes the
/// last segment and appends again.
#[test]
#[ignore = "investigation: run on two builds and compare the BYTEDUMP lines"]
fn dump_segment_digests() {
    fn fnv64(b: &[u8]) -> u64 {
        b.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &x| {
            (h ^ u64::from(x)).wrapping_mul(0x100_0000_01b3)
        })
    }
    let dir = tmp_dir("bytedump");
    let config = JournalFileConfig { segment_bytes: 64 * 1024, flush_every: 64 };
    let mut j = Journal::open(&dir, config.clone()).unwrap();
    j.share_order_sessions(table());
    for i in 0..400u64 {
        j.append_command(1_000 + i as i64, &ingest(i)).unwrap();
        if i % 50 == 7 {
            j.append_command(5_000 + i as i64, &fat_ingest(i)).unwrap();
        }
        if i == 250 {
            let state =
                vike_execution::Ingest::Command(vike_execution::Command::SetAccountTradingState {
                    route_key: vike_execution::testing::account_key("binance#ALT"),
                    state: vike_model::TradingState::Reducing,
                });
            j.append_command(9_000, &state).unwrap();
        }
    }
    drop(j);
    let mut j = Journal::open(&dir, config).unwrap();
    j.share_order_sessions(table());
    for i in 400..430u64 {
        j.append_command(1_000 + i as i64, &ingest(i)).unwrap();
    }
    drop(j);
    let mut segs = segment_files(&dir);
    segs.sort();
    for seg in &segs {
        let bytes = std::fs::read(seg).unwrap();
        let name = seg.file_name().unwrap().to_string_lossy().into_owned();
        println!("BYTEDUMP {name} len={} fnv64={:016x}", bytes.len(), fnv64(&bytes));
    }
    println!("BYTEDUMP records={}", Journal::read_all(&dir, &table()).unwrap().len());
}
