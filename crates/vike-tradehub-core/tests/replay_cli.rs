//! The `replay_journal` support CLI, invoked as a real child process — the `fake_jforex_bridge` pattern
//! (`env!("CARGO_BIN_EXE_replay_journal")` + `std::process::Command`). Exercises all three CLI exit paths: 0 (fence
//! verified), 1 (`replay_offline` returns `Err`), 2 (usage error — no argv).
//!
//! It moved here from `crates/vike-core/tests/journal/` with the bin on 2026-12-28: the bin reads journal text into keys
//! under the node's session table, which no crate of vike-core's closure links (decision 0317's amendment of
//! 2026-12-28). The journal-building scenario is the one vike-core's `replay_fence.rs` fences
//! (`crates/vike-core/tests/support/journal.rs`'s `build_source_journal`), spelled once more here: that kit is
//! vike-core's integration binary's, which this crate cannot name.

use std::path::{Path, PathBuf};
use std::process::Command as OsCommand;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use vike_core::{CoreConfig, JournalConfig, spawn_core};
use vike_execution::Command;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_journal::{Journal, JournalFileConfig, JournalRecord, JournalSnapshotParts};
use vike_model::events::{Event, FillEvent, PositionSide, TradeId};
use vike_model::{Clock, OrderIntent, OrderRequest, OrderType, Venue};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, table};

/// Path of the `replay_journal` bin (cargo builds crate bins for integration tests).
const REPLAY_JOURNAL: &str = env!("CARGO_BIN_EXE_replay_journal");

/// A scratch journal directory under a self-deleting guard: the journal's own `open` calls `create_dir_all`, so the
/// path is RESERVED (`journal`, inside the guard's directory) rather than created. Hold the guard for the whole test.
fn unique_dir() -> (tempfile::TempDir, PathBuf) {
    let scratch = tempfile::tempdir().expect("scratch dir");
    let dir = scratch.path().join("journal");
    (scratch, dir)
}

/// A sim BTCUSDT fill no order of ours made (`crates/vike-core/tests/support/events.rs`'s `sim_bare_fill`).
fn sim_bare_fill(tid: &str, qty: f64, px: f64) -> Event {
    Event::Fill(FillEvent {
        trade_id: TradeId::new(tid).expect("test trade ids are non-empty"),
        order_client_id: Default::default(),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: Some(px),
        position_side: PositionSide::Both,
    })
}

/// Copy only the `.vjl` segment files (not any temp/lock artifacts) from `src` into `dst`.
fn copy_journal_files(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let p = e.unwrap().path();
        if p.extension().and_then(|s| s.to_str()) == Some("vjl") {
            std::fs::copy(&p, dst.join(p.file_name().unwrap())).unwrap();
        }
    }
}

/// Run the source scenario, producing a journal at `dir` that spans a cadence Snapshot + the exit Snapshot.
/// `snapshot_every = 4`, 7 exec-lane messages: 4 bare fills (the 4th trips the cadence Snapshot = the replay BASE),
/// then a `Submit` + a bare fill + a `Cancel` in the tail.
fn build_source_journal(dir: &Path) {
    let engine = engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    // self-advancing clock: message k is dispatched with now_ms == k
    let t = Arc::new(AtomicI64::new(0));
    let clock: Box<dyn Clock + Send> = Box::new(move || t.fetch_add(1, Ordering::Relaxed));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock,
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 8 },
            snapshot_every: 4,
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(engine, config);
    let sender = handle.event_sender();
    for tid in ["t0", "t1", "t2", "t3"] {
        sender.blocking_send(sim_bare_fill(tid, 1.0, 100.0)).unwrap(); // the 4th -> cadence Snapshot (BASE)
    }
    let limit = OrderRequest {
        order_client_id: key("ord1"),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    };
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(limit))));
    sender.blocking_send(sim_bare_fill("t5", 1.0, 100.0)).unwrap();
    handle.send_command(Command::Order(OrderIntent::Cancel(key("ord1"))));
    handle.shutdown_and_join();
}

/// POSITIVE: a valid journal replays clean through the real bin — exit 0, stdout carries the
/// summary lines (records/snaps/hash + the one engine's venue/symbol/order/position/balance).
#[test]
fn replay_journal_reports_success_on_valid_journal() {
    let (_scratch, dir) = unique_dir();
    build_source_journal(&dir);

    let out = OsCommand::new(REPLAY_JOURNAL).arg(&dir).output().expect("spawn replay_journal");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "expected exit 0, got {:?}; stderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("journal records"), "stdout missing records line: {stdout}");
    assert!(stdout.contains("snaps verified"), "stdout missing snaps line: {stdout}");
    assert!(stdout.contains("final state hash"), "stdout missing hash line: {stdout}");
    assert!(stdout.contains("sim/BTCUSDT"), "stdout missing per-engine line: {stdout}");
}

/// NEGATIVE: a journal whose LAST Snapshot carries a corrupted hash fails the determinism fence
/// inside `replay_offline` — the CLI must surface that as exit 1 + a `REPLAY FAILED` stderr line
/// (doctoring pattern duplicated from `replay_fence.rs::corrupted_final_hash_fails_the_fence`).
#[test]
fn replay_journal_exits_nonzero_on_corrupted_journal() {
    let (_good_scratch, good) = unique_dir();
    build_source_journal(&good);
    let (_bad_scratch, bad) = unique_dir();
    copy_journal_files(&good, &bad);

    let recs = Journal::read_all(&good, &table()).unwrap();
    let (engines, session, seq, good_hash) = recs
        .iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot {
                engines,
                order_client_id_session,
                order_client_id_sequence,
                hash,
                ..
            } => Some((
                engines.clone(),
                order_client_id_session.clone(),
                *order_client_id_sequence,
                *hash,
            )),
            _ => None,
        })
        .unwrap();
    let wrong_hash = good_hash.wrapping_add(1);
    {
        let mut j =
            Journal::open(&bad, JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 8 })
                .unwrap();
        j.share_order_sessions(table());
        j.append_snap(999, &engines, &session, seq, 0, JournalSnapshotParts::default(), wrong_hash)
            .unwrap();
        vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
    }

    let out = OsCommand::new(REPLAY_JOURNAL).arg(&bad).output().expect("spawn replay_journal");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(1),
        "expected exit 1, got {:?}; stderr: {stderr}",
        out.status
    );
    assert!(out.stdout.is_empty(), "Err path must not print the success summary to stdout");
    assert!(stderr.contains("REPLAY FAILED"), "stderr missing failure line: {stderr}");
    assert!(stderr.contains("HashMismatch"), "stderr should surface the fence variant: {stderr}");
}

/// NEGATIVE (Io path): a nonexistent journal dir also fails — exercises `JournalReplayError::Io`/`Empty`
/// rather than `HashMismatch`, still surfacing as exit 1 + `REPLAY FAILED`.
#[test]
fn replay_journal_exits_nonzero_on_missing_dir() {
    let (_scratch, missing) = unique_dir(); // never created
    let out = OsCommand::new(REPLAY_JOURNAL).arg(&missing).output().expect("spawn replay_journal");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(1),
        "expected exit 1, got {:?}; stderr: {stderr}",
        out.status
    );
    assert!(stderr.contains("REPLAY FAILED"), "stderr missing failure line: {stderr}");
}

/// Usage error: no journal-dir argv → exit 2, nothing on stdout.
#[test]
fn replay_journal_usage_error_without_argv() {
    let out = OsCommand::new(REPLAY_JOURNAL).output().expect("spawn replay_journal");
    assert_eq!(out.status.code(), Some(2), "expected exit 2, got {:?}", out.status);
    assert!(out.stdout.is_empty(), "usage error must not print to stdout");
    let stderr = String::from_utf8_lossy(&out.stderr);
    // clap's wording (decision 0155): the missing argument is named and its `Usage:` line follows.
    assert!(stderr.contains("JOURNAL_DIR"), "stderr missing the argument name: {stderr}");
    assert!(stderr.contains("Usage:"), "stderr missing usage line: {stderr}");
}
