//! **The deploy's move of a journal records it as the predecessor, as the boot's own move aside does** (decision 0295):
//! the shipped binary's `journal move-aside`, which `deploy/docker/vikectl`'s `move_journal_aside` runs in the stop
//! window (and `probe_copy` on each pre-flight's copy), renames the journal and writes the fresh journal's
//! `execution_stream.json` naming it, so the new build's publisher still sends what the datahub had not stored. Before
//! it the deploy renamed the directory alone, and the fresh journal's stream named no predecessor. The settings
//! directory holds the journal and no database: a pre-flight's copy has none yet when its journal is moved.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use vike_journal::{JournalExecutionStream, JournalExecutionStreamPredecessor};

use crate::support::settings_project;

const BIN: &str = env!("CARGO_BIN_EXE_vike-trader");

/// `vike-trader journal move-aside <dir> --to <to>` on the settings directory `settings`.
fn move_aside(settings: &Path, dir: &Path, to: &Path) -> Output {
    Command::new(BIN)
        .arg("journal")
        .arg("move-aside")
        .arg(dir)
        .arg("--to")
        .arg(to)
        .env_clear()
        .envs(crate::coverage_env::profile())
        .env("VIKE_SETTINGS_DIR", settings)
        .stdin(Stdio::null())
        .output()
        .expect("the vike-trader binary must run")
}

fn show(out: &Output) -> String {
    format!(
        "status {:?}\n--- stdout\n{}\n--- stderr\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A journal at `<settings>/state/journal` holding one segment (a format the new build refuses: 41) and, when given,
/// its stream file. Returns the directory.
fn journal(settings: &Path, stream: Option<&JournalExecutionStream>) -> PathBuf {
    let dir = settings.join("state/journal");
    std::fs::create_dir_all(&dir).expect("journal dir");
    let mut segment = b"VJL1".to_vec();
    segment.extend_from_slice(&41u32.to_le_bytes());
    segment.extend_from_slice(&[0u8; 120]);
    std::fs::write(dir.join("journal-00000008.vjl"), segment).expect("segment");
    if let Some(stream) = stream {
        stream.store(&dir).expect("stream file");
    }
    dir
}

/// Every file name in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|r| r.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

fn predecessor(id: &str, path: &str, floor: u64, done: bool) -> JournalExecutionStreamPredecessor {
    JournalExecutionStreamPredecessor {
        journal_id: id.into(),
        path: path.into(),
        acknowledged_sequence: Some(floor),
        done,
    }
}

/// The moved journal keeps its files and its stream file; the fresh journal's stream file, under a NEW id with no
/// floor, lists the predecessors the moved one had not drained and then the moved one, at its floor. A journal with no
/// stream file is given one in its new place first, and is listed under that id with no floor.
#[test]
fn a_journal_moved_aside_is_the_predecessor_of_the_fresh_one() {
    let undrained = predecessor("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "/old/undrained", 7, false);
    let file = JournalExecutionStream {
        journal_id: "0123456789abcdef0123456789abcdef".into(),
        acknowledged_sequence: Some(41),
        acknowledged_ms: Some(1_764_633_600_041),
        predecessors: vec![
            predecessor("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "/old/drained", 3, true),
            undrained.clone(),
        ],
    };
    for stream in [Some(&file), None] {
        let case = format!("a stream file: {}", stream.is_some());
        let (_root, settings) = settings_project("vike-trader-journal-move-aside-");
        let dir = journal(&settings, stream);
        let segment = std::fs::read(dir.join("journal-00000008.vjl")).expect("segment");
        let moved = settings.join("state/journal.moved.20261228T000000Z");

        let out = move_aside(&settings, &dir, &moved);
        assert!(out.status.success(), "{case}: {}", show(&out));

        assert_eq!(
            std::fs::read(moved.join("journal-00000008.vjl")).ok(),
            Some(segment),
            "{case}: the segment moved with its bytes"
        );
        let kept = JournalExecutionStream::load(&moved).expect("reads").expect("a stream file");
        if let Some(file) = stream {
            assert_eq!(&kept, file, "{case}: the moved journal's stream file is its own");
        } else {
            assert_eq!((kept.acknowledged_sequence, kept.predecessors.len()), (None, 0), "{case}");
        }
        assert_eq!(names(&dir), vec![JournalExecutionStream::FILE], "{case}: the fresh journal");
        let fresh = JournalExecutionStream::load(&dir).expect("reads").expect("a stream file");
        assert_ne!(fresh.journal_id, kept.journal_id, "{case}: the fresh journal has its own id");
        assert_eq!(fresh.journal_id.len(), 32, "{case}: {}", fresh.journal_id);
        assert_eq!((fresh.acknowledged_sequence, fresh.acknowledged_ms), (None, None), "{case}");
        let mut want = if stream.is_some() { vec![undrained.clone()] } else { Vec::new() };
        want.push(JournalExecutionStreamPredecessor {
            journal_id: kept.journal_id.clone(),
            path: moved.clone(),
            acknowledged_sequence: kept.acknowledged_sequence,
            done: false,
        });
        assert_eq!(fresh.predecessors, want, "{case}");
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(said.contains(&kept.journal_id), "{case}: {}", show(&out));
    }
}

/// A move that cannot be made as the boot makes it moves nothing: a relative path, a destination that exists, a
/// stream file that does not read (a fresh one would lose the journal's id, its floor and its predecessors).
#[test]
fn a_move_aside_that_cannot_be_made_moves_nothing() {
    for case in ["relative", "destination exists", "unreadable stream file"] {
        let (_root, settings) = settings_project("vike-trader-journal-move-aside-refused-");
        let dir = journal(&settings, None);
        let mut moved = settings.join("state/journal.moved.20261228T000000Z");
        match case {
            "relative" => moved = PathBuf::from("journal.moved.20261228T000000Z"),
            "destination exists" => std::fs::create_dir_all(&moved).expect("in the way"),
            _ => {
                std::fs::write(dir.join(JournalExecutionStream::FILE), "{not a stream").expect("w")
            }
        }
        let before = names(&dir);

        let out = move_aside(&settings, &dir, &moved);
        assert!(!out.status.success(), "{case}: {}", show(&out));
        assert_eq!(out.status.code(), Some(if case == "relative" { 2 } else { 1 }), "{case}");
        // the lock the move takes before it reads the stream file leaves its sentinel, as every open journal has
        let mut after = names(&dir);
        after.retain(|n| n != vike_journal::lock::LOCK_FILE);
        assert_eq!(after, before, "{case}: the journal is where it was: {}", show(&out));
        assert!(names(&moved).is_empty(), "{case}: nothing went to {}", moved.display());
    }
}
