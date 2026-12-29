//! A journal this build wrote (TYPED, format 42) restores from its newest `Snapshot` and the tail after it
//! (`vike_journal::Journal::read_from_latest_snap_located`); the same history written NAMED (formats 34..=38, an
//! older build's msgpack) is below the floor (format 42, SPEC_NO_TEXT §5) and the boot refuses it in
//! `check_version`'s words, restoring nothing.

use std::path::Path;
use vike_order_sessions::OrderSessions;

use vike_core::replay::{RestoreOutcome, RestoreReport, restore_for_boot};
use vike_core::{CoreConfig, spawn_core};
use vike_execution::{Command, Ingest};
use vike_journal::{Journal, JournalRecord};
use vike_model::OrderIntent;

use crate::kit::engines::sim_engine;
use crate::kit::events::sim_bare_fill;
use crate::kit::journal::{copy_journal_files, counter_clock, journal_at};
use crate::kit::requests::sim_limit;
use crate::scratch::Scratch;

/// Small, so the typed run (a third of the named bytes) spans several segments.
const SEGMENT: u64 = 4 * 1024;

/// A real core's journal over several segments, with cadence `Snapshot`s and an exit one, then a tail of fills a
/// crash left after the exit `Snapshot` (appended as the live core appends them).
fn write_typed(dir: &Path) {
    let handle = spawn_core(
        sim_engine(),
        CoreConfig {
            seed_cash: 10_000.0,
            clock: counter_clock(),
            order_client_id_session: Some(("cafef00d".into(), 0)),
            journal_fence_waits_out_stalls: true,
            journal: Some(journal_at(dir, SEGMENT, 40)),
            ..CoreConfig::default()
        },
    );
    let events = handle.event_sender();
    for n in 0..160 {
        events.blocking_send(sim_bare_fill(&format!("t{n}"), 0.01, 100.0 + f64::from(n))).unwrap();
    }
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(sim_limit(
        "ord1", 1, 1.0, 90.0,
    )))));
    handle.shutdown_and_join();
    let mut j = Journal::open(dir, journal_at(dir, SEGMENT, 40).file).unwrap();
    j.share_order_sessions(vike_order_sessions::test_support::table());
    for n in 0..30 {
        j.append_command(
            10_000 + n,
            &Ingest::Event(sim_bare_fill(&format!("tail{n}"), 0.02, 101.0)),
        )
        .unwrap();
    }
    j.flush().unwrap();
}
fn restore(dir: &Path, tag: &str) -> Result<RestoreReport, String> {
    let tmp = Scratch::created(tag);
    restore_for_boot::<OrderSessions>(Some(&journal_at(dir, SEGMENT, 40)), &tmp, 42, &[])
}

/// A copy of `from`'s segments in a new scratch directory, each rewritten NAMED.
fn named_copy(from: &Path, tag: &str) -> Scratch {
    let to = Scratch::created(tag);
    copy_journal_files(from, &to);
    for path in Journal::segment_paths(&to).unwrap() {
        vike_journal::name_segment::<OrderSessions>(&path).unwrap();
    }
    to
}

fn stamps(dir: &Path) -> Vec<u32> {
    Journal::segment_paths(dir)
        .unwrap()
        .iter()
        .map(|p| u32::from_le_bytes(std::fs::read(p).unwrap()[4..8].try_into().unwrap()))
        .collect()
}

#[test]
fn a_typed_journal_restores_and_the_same_history_written_named_is_refused() {
    let typed = Scratch::reserved("typed-restore-typed");
    write_typed(&typed);
    let written = stamps(&typed);
    assert!(written.len() >= 4, "the journal spans segments: {written:?}");
    assert!(written.iter().all(|v| *v == 50), "this build writes every segment at 50: {written:?}");
    // the boot's own read: the newest Snapshot and its tail
    let read =
        Journal::read_from_latest_snap_located(&typed, &vike_order_sessions::test_support::table())
            .unwrap()
            .0;
    assert!(read.len() > 30, "a Snapshot and its tail: {}", read.len());
    assert!(matches!(read[0], JournalRecord::Snapshot { .. }));
    let a = restore(&typed, "typed-restore-a").expect("readable");
    assert_eq!(a.outcome(), &RestoreOutcome::Full, "{:?}", a.notes());
    let position: f64 =
        a.restored_engines().iter().flat_map(|e| &e.account.positions).map(|(_, p)| p.size).sum();
    assert!(position > 1.5, "the run's fills are in the restored book: {position}");

    // the same history as a build before format 42 wrote it: below the floor, refused before anything is restored
    let named = named_copy(&typed, "typed-restore-named");
    assert!(stamps(&named).iter().all(|v| *v < 39), "the named copy: {:?}", stamps(&named));
    let refused =
        Journal::read_from_latest_snap_located(&named, &vike_order_sessions::test_support::table())
            .unwrap_err();
    assert!(refused.to_string().contains("this build reads 42..=51"), "{refused}");
    let refused = restore(&named, "typed-restore-b").expect_err("a refused start");
    assert!(refused.contains("this build reads 42..=51"), "{refused}");
}
