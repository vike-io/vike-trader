//! A broken journal moved aside: its window unverified, its stream file, and the id of the fresh journal's window.

use super::*;

/// A journal ending in a frame another build wrote (`ParseFailed`): BROKEN, moved aside.
fn broken_journal(dir: &Path) {
    hand_journal(
        dir,
        &[sim_engine().snapshot_state()],
        SESSION,
        5,
        &[Ingest::Event(fill("op1", "f1", 1.0))],
    );
    let segment = only_segment(dir);
    let payload = br#"{"NotARecordOfThisBuild":{}}"#;
    let mut bytes = std::fs::read(&segment).unwrap();
    let at = record_frames(&bytes).last().unwrap().1;
    let mut frame = (payload.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(&vike_journal::fnv1a32(payload).to_le_bytes());
    frame.extend_from_slice(payload);
    bytes[at..at + frame.len()].copy_from_slice(&frame);
    std::fs::write(&segment, bytes).unwrap();
}

/// **A BROKEN JOURNAL'S CUT WINDOW IS UNVERIFIED.** Nothing is refolded from a journal moved aside, so its records
/// past the last report are ONE unverified record, under the id its stream file gives it, journaled in the fresh one.
#[test]
fn a_broken_journals_window_is_recorded_as_unverified() {
    let root = Scratch::created("report-crash-broken");
    let tmp = Scratch::created("report-crash-broken-tmp");
    let dir = root.join("journal");
    broken_journal(&dir);
    let id = "0123456789abcdef0123456789abcdef";
    let file = serde_json::json!({
        "journal_id": id, "acknowledged_sequence": 0, "acknowledged_ms": 10, "predecessors": []
    });
    std::fs::write(dir.join("execution_stream.json"), file.to_string()).unwrap();
    let restored = restore(&dir, &tmp);
    assert!(
        matches!(restored.outcome(), RestoreOutcome::Broken { moved_to: Some(_), .. }),
        "{:?}",
        restored.outcome()
    );
    let window =
        restored.owed_execution_reports().unverified.clone().expect("the window is unverified");
    assert_eq!(window.journal_id, id);
    assert_eq!((window.after_sequence, window.through_sequence), (0, 1));
    assert_eq!(window.order_client_ids, [vike_order_sessions::test_support::key("op1")]);
    assert!(
        matches!(
            window.causes.as_slice(),
            [vike_journal::JournalReportsUnverifiedCause::MovedAsideBroken { .. }]
        ),
        "{:?}",
        window.causes
    );
    let booted = boot(&dir, restored);
    assert_eq!(unverified(&booted).len(), 1, "journaled in the fresh journal: {booted:#?}");
}

/// The JSON of the execution stream file in `dir` (`execution_stream.json`, S1's `JournalExecutionStream`).
fn stream_file(dir: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(dir.join("execution_stream.json")).unwrap()).unwrap()
}

/// **A BROKEN JOURNAL IS THE FRESH JOURNAL'S PREDECESSOR.** The journal moved aside keeps its own stream file (one
/// with none gets one, under a fresh id), and the fresh journal's file names it as its predecessor with its path and
/// floor, so the publisher still sends its readable executions; the unverified record is of the moved journal's id.
#[test]
fn a_broken_journal_is_recorded_as_the_fresh_journals_predecessor() {
    for with_stream_file in [true, false] {
        let root = Scratch::created("report-crash-predecessor");
        let tmp = Scratch::created("report-crash-predecessor-tmp");
        let dir = root.join("journal");
        broken_journal(&dir);
        let id = "0123456789abcdef0123456789abcdef";
        if with_stream_file {
            let file = serde_json::json!({
                "journal_id": id, "acknowledged_sequence": 0, "acknowledged_ms": 10, "predecessors": []
            });
            std::fs::write(dir.join("execution_stream.json"), file.to_string()).unwrap();
        }
        let restored = restore(&dir, &tmp);
        let RestoreOutcome::Broken { moved_to: Some(moved), .. } = restored.outcome().clone()
        else {
            panic!("broken: {:?}", restored.outcome())
        };
        let moved_id = stream_file(&moved)["journal_id"].as_str().unwrap().to_string();
        if with_stream_file {
            assert_eq!(moved_id, id, "the moved journal keeps its own file");
        } else {
            assert_eq!(moved_id.len(), 32, "a moved journal with none gets one: {moved_id}");
        }
        let fresh = stream_file(&dir);
        let fresh_id = fresh["journal_id"].as_str().unwrap();
        assert!(fresh_id.len() == 32 && fresh_id != moved_id, "a fresh identity: {fresh}");
        let floor = if with_stream_file { serde_json::json!(0) } else { serde_json::Value::Null };
        assert_eq!(
            fresh["predecessors"],
            serde_json::json!([{
                "journal_id": moved_id,
                "path": moved.to_string_lossy(),
                "acknowledged_sequence": floor,
                "done": false,
            }])
        );
        let window =
            restored.owed_execution_reports().unverified.clone().expect("the window is unverified");
        assert_eq!(window.journal_id, moved_id);
        let booted = boot(&dir, restored);
        assert_eq!(unverified(&booted).len(), 1, "journaled in the fresh journal: {booted:#?}");
    }
}

/// **AN UNREADABLE STREAM FILE STOPS THE BOOT, AND NOTHING IS OVERWRITTEN.** The file holds the journal's id on the
/// execution stream, its floor and the journals moved aside that still owe the datahub. A boot that read it as none
/// moved a broken journal aside and wrote a fresh file over it under a new id, and booted an intact one under no id
/// at all. Both refuse the start now, in words that name the file, and the file, the segment and the directory stay
/// as they were.
#[test]
fn an_unreadable_stream_file_stops_the_boot_and_nothing_is_overwritten() {
    for broken in [true, false] {
        let root = Scratch::created("report-crash-unreadable-stream");
        let tmp = Scratch::created("report-crash-unreadable-stream-tmp");
        let dir = root.join("journal");
        if broken {
            broken_journal(&dir);
        } else {
            let tail = [Ingest::Watchdog, Ingest::Event(fill("op1", "f1", 1.0))];
            hand_journal(&dir, &[holding("op1")], SESSION, 5, &tail);
        }
        let file = dir.join("execution_stream.json");
        let torn = br#"{"journal_id": "0123456789abcdef0123456789abcdef", "predecessors": [{"#;
        std::fs::write(&file, torn).unwrap();
        let segment = std::fs::read(only_segment(&dir)).unwrap();
        let journal = journal_at(&dir, 1 << 20, 1_000);
        let Err(refused) = restore_for_boot::<vike_order_sessions::OrderSessions>(
            Some(&journal),
            &tmp,
            1_000_000,
            &[],
        ) else {
            panic!("an unreadable stream file stops the boot (broken: {broken})")
        };
        assert!(refused.contains(&file.display().to_string()), "the file is named: {refused}");
        assert_eq!(std::fs::read(&file).unwrap(), torn, "nothing is written over it");
        assert_eq!(std::fs::read(only_segment(&dir)).unwrap(), segment, "the journal is untouched");
        let names: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["journal"], "nothing is moved aside (broken: {broken})");
    }
}

/// **A WINDOW IS ALWAYS OF A REAL JOURNAL ID.** An open journal with no stream file yet, whose boot owes an unverified
/// window (a watchdog tick in it), is given its stream file by that boot, under one fresh 32-hex id, and the window
/// carries it: the publisher then streams the journal under that same id, never under an empty name.
#[test]
fn a_journal_with_no_stream_file_takes_its_id_from_the_boot_that_owes_a_window() {
    let dir = Scratch::reserved("report-crash-window-id");
    let tmp = Scratch::created("report-crash-window-id-tmp");
    let tail = [Ingest::Watchdog, Ingest::Event(fill("op1", "f1", 1.0))];
    hand_journal(&dir, &[holding("op1")], SESSION, 5, &tail);
    assert!(!dir.join("execution_stream.json").exists(), "no publisher ever ran here");
    let restored = restore(&dir, &tmp);
    let window = restored.owed_execution_reports().unverified.clone().expect("the tick's window");
    let id = stream_file(&dir)["journal_id"].as_str().unwrap().to_string();
    assert!(
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "{id}"
    );
    assert_eq!(window.journal_id, id, "the window is of the journal its file names");
    let booted = boot(&dir, restored);
    let journaled: Vec<&str> = booted
        .iter()
        .filter_map(|r| match r {
            JournalRecord::ExecutionReportsUnverified { journal_id, .. } => {
                Some(journal_id.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(journaled, [id.as_str()]);
    let kept = stream_file(&dir)["journal_id"].clone();
    assert_eq!(kept, id.as_str(), "the id the publisher streams under");
}
