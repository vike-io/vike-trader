//! Task 5 gate: deterministic replay through the REAL core + the state-hash determinism fence.
//!
//! `replay_offline` restores the engine from the journal's FIRST `Snapshot` (the earliest full-config
//! checkpoint), spawns a real core with a PURE no-op `ExecutionClientJournalReplay` + a
//! `JournalReplayQueueClock` that replays the tail commands' recorded `now_ms`, re-pumps every
//! post-checkpoint `Command` in order, and fences
//! the replayed exit-snapshot hash against the SOURCE journal's LAST `Snapshot` hash.
//!
//! The core scenarios below deliberately use `RecordingClient` (records, but synthesizes NO venue
//! events): every state change therefore rides the exec lane as a JOURNALED `Ingest` record, so the
//! no-op replay client re-derives the identical state, and the scenario stays minimal. A self-
//! advancing clock stamps a distinct `now_ms` per message, and the tail carries a `Command::Submit`
//! whose `OrderRecord.created_ms` is `now_ms`-derived and hashed — so the fence genuinely exercises
//! `JournalReplayQueueClock` ordering.
//!
//! SINK-ENABLEMENT payoff (`synthesizing_client_session_now_replays`): a `TestExecutionClient`
//! synthesizes Submitted/Accepted/Fill/Filled INSIDE the submit dispatch and returns them via
//! `poll_events` — the `pump_client` path. Those events historically bypassed the journal's write-
//! ahead site, so a paper/test session's fills were NOT durable and replay could not reproduce them
//! (the reason the scenarios above avoid a synthesizing client). `pump_client` now journals each
//! polled event as the same `Ingest::Event` record a real venue event rides, so a synthesizing-
//! client session's fills are both durable (the live tearsheet reads them back) AND replay-
//! reproducible — pinned by that new test.
//!
//! PR-5 T3 adds `mounted_strategy_session_replays_deterministically`: the same fence, but the
//! source session has a MOUNTED submitting strategy instead of external `Command::Order`s — the
//! payoff of folding `JournalRecord::StrategySubmit` through `apply_intent` on replay (see
//! `crates/vike-core/src/replay.rs`'s module doc). `old_journal_without_strategy_submit_still_
//! replays` is the explicit regression guard: an old-shape (mount-free) journal is unaffected.

use crate::scratch::Scratch;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use vike_core::{CoreConfig, JournalConfig, LiveBroker, Mount, spawn_core};
use vike_execution::testing::TestExecutionClient;
use vike_execution::{Command, Ingest, MarketTick, QuoteUpdate};
use vike_journal::{Journal, JournalFileConfig, JournalRecord, JournalSnapshotParts};
use vike_marketdata::TickQuote;
use vike_model::OrderIntent;
use vike_model::events::{Event, FillEvent, OrderAccepted, OrderFilled, OrderSubmitted};
use vike_model::{Clock, OrderBroker, OrderPlacement, Strategy};

use crate::kit::engines::{sim_engine, sim_engine_with};
use crate::kit::events::sim_bare_fill;
use crate::kit::journal::{build_source_journal, copy_journal_files, rewrite_journal};
use crate::kit::requests::sim_limit;
use vike_core::testkit::mount_of;

/// A scratch journal directory, removed when the returned guard drops. The journal's own `open`
/// calls `create_dir_all`, so the path is RESERVED rather than created. Hold the guard for the
/// whole test — see `crates/vike-core/src/scratch.rs` for the leak this closed.
fn unique_dir(tag: &str) -> Scratch {
    Scratch::reserved(tag)
}

// ---- PR-5 T3: mounted-strategy replay -----------------------------------------------------

/// A minimal maker-shaped mount: submits exactly ONE market buy, on the FIRST quote tick it
/// sees, then goes quiet. `crates/vike-core/src/testkit.rs`'s `AlwaysSubmitStrategy`, but fired
/// once instead of every tick, so the scenario mints exactly one deterministic order client id.
struct SubmitOnceStrategy {
    submitted: bool,
}
impl Strategy<LiveBroker<'_>> for SubmitOnceStrategy {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        if !self.submitted {
            self.submitted = true;
            broker.place(
                broker.symbol("BTCUSDT").expect("the mount's own"),
                "",
                1,
                1.0,
                OrderPlacement::Market,
                false,
            );
        }
    }
}

fn submit_once_mount() -> Mount {
    mount_of(
        vike_model::Venue::Sim,
        "BTCUSDT",
        "1m",
        Box::new(SubmitOnceStrategy { submitted: false }),
    )
}

/// Deterministically-minted order_client_id of the mount's one-and-only order. `order_client_id_session`
/// seeds `("cafef00d", 0)` in [`build_source_journal_with_mount`] and NOTHING else in that
/// scenario ever calls `order_client_id_gen.generate()` before the strategy's submit (the 4 warmup fills are
/// bare — no order client id), so the mint is `<session><seq>` = "cafef00d0", pinned by
/// `order_client_id.rs::generate_starts_at_zero_and_increments`.
const MOUNT_ORDER_CLIENT_ID: &str = "cafef00d0";

/// A venue fill tied to [`MOUNT_ORDER_CLIENT_ID`] (unlike [`fill`]'s bare/untied fills) — used for both
/// the raw `Event::Fill` (Account bookkeeping) and the `Event::OrderFilled` wrap (FSM terminal).
fn mount_fill(tid: &'static str, qty: f64, px: f64) -> FillEvent {
    FillEvent {
        trade_id: tid.into(),
        order_client_id: key(MOUNT_ORDER_CLIENT_ID),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: qty,
        last_price: px,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 5,
        mark_price: Some(px),
        position_side: vike_model::events::PositionSide::Both,
    }
}

/// Build a source journal from a REAL spawned core with a MOUNTED submitting strategy — the PR-5
/// payoff scenario. `snapshot_every: 4`, 4 bare warmup fills (the 4th trips the cadence Snapshot = the
/// replay BASE), then a quote tick that drives [`SubmitOnceStrategy`] to submit ONE market buy
/// (journaled as `StrategySubmit`, PR-5 T2, minted [`MOUNT_ORDER_CLIENT_ID`]), followed by the venue's
/// Submitted -> Accepted -> Fill -> OrderFilled lifecycle for that exact order, delivered
/// EXTERNALLY over the exec lane (`handle.event_sender()`) exactly as a real venue WS pump would —
/// `RecordingClient` (unlike `TestExecutionClient`) synthesizes NO lifecycle events on its own (not
/// even `OrderSubmitted` — that is a real adapter's synchronous-emit convention, not the engine's;
/// see `gate_and_register`), so every state change here rides the JOURNALED lane replay re-derives.
/// The resulting tail interleaves a `StrategySubmit` record with four ordinary `Command` records, in
/// file order — exactly the shape T3's new replay arm must fold correctly.
fn build_source_journal_with_mount(dir: &Path) {
    let engine = sim_engine();
    let t = Arc::new(AtomicI64::new(0));
    let clock: Box<dyn Clock + Send> = Box::new(move || t.fetch_add(1, Ordering::Relaxed));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock,
        order_client_id_session: Some(("cafef00d".into(), 0)),
        strategy: Some(submit_once_mount()),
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
    sender.blocking_send(sim_bare_fill("t0", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t1", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t2", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t3", 1.0, 100.0)).unwrap(); // 4th record -> cadence Snapshot (BASE)

    // quote tick drives the mount -> journaled StrategySubmit, minted MOUNT_ORDER_CLIENT_ID
    handle
        .tick_sender()
        .quote(QuoteUpdate {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            quote: TickQuote {
                timestamp: 4,
                local_timestamp: 4,
                bid: 99.0,
                ask: 101.0,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: "BTCUSDT".into(),
            },
            lane: vike_execution::TickLaneNo::NONE,
        })
        .unwrap();

    // the venue's lifecycle for that exact order, delivered externally (journaled Command records).
    // OrderSubmitted first: RecordingClient (unlike TestExecutionClient) never synthesizes it, so
    // without this the order would be stuck INITIALIZED forever (Accepted is illegal from there).
    sender
        .blocking_send(Event::OrderSubmitted(OrderSubmitted {
            order_client_id: key(MOUNT_ORDER_CLIENT_ID),
            timestamp: 5,
        }))
        .unwrap();
    sender
        .blocking_send(Event::OrderAccepted(OrderAccepted {
            order_client_id: key(MOUNT_ORDER_CLIENT_ID),
            venue_order_id: None,
            timestamp: 5,
        }))
        .unwrap();
    let f = mount_fill("t4", 1.0, 100.0);
    sender.blocking_send(Event::Fill(f.clone())).unwrap();
    sender
        .blocking_send(Event::OrderFilled(OrderFilled {
            order_client_id: key(MOUNT_ORDER_CLIENT_ID),
            fill: f,
            timestamp: 5,
        }))
        .unwrap();

    handle.shutdown_and_join();
}

fn last_snap_hash(recs: &[JournalRecord]) -> u64 {
    recs.iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { hash, .. } => Some(*hash),
            _ => None,
        })
        .expect("a Snapshot is always written on shutdown")
}

/// POSITIVE: replay through the real core reproduces the source's final state hash bit-for-bit.
#[test]
fn replay_reproduces_final_state_hash() {
    let dir = unique_dir("replay-pos");
    build_source_journal(&dir);

    let recs = Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    let snaps = recs.iter().filter(|r| matches!(r, JournalRecord::Snapshot { .. })).count();
    assert!(snaps >= 2, "scenario must span a cadence Snapshot + the exit Snapshot (got {snaps})");

    let out = vike_core::replay::replay_offline::<OrderSessions>(&dir).expect("replay verifies");
    let live_final = last_snap_hash(&recs);
    assert_eq!(out.final_hash, live_final, "determinism fence: replay reproduces final state");
    let first_snap_hash = recs
        .iter()
        .find_map(|r| match r {
            JournalRecord::Snapshot { hash, .. } => Some(*hash),
            _ => None,
        })
        .unwrap();
    assert_ne!(
        first_snap_hash, live_final,
        "replayed tail must change state — else the fence is vacuous"
    );
    assert!(out.snaps_compared >= 1);
    assert!(out.records > 0);
    // the restored+replayed single engine is surfaced for Task 6/7 reuse
    assert_eq!(out.engines.len(), 1, "v1 single-engine replay");
    assert_eq!(out.order_client_id_session, "cafef00d");
}

/// NEGATIVE: a journal whose LAST Snapshot carries a corrupted hash fails the fence — replay's honest
/// recomputation of the true final state cannot equal the doctored recorded hash.
#[test]
fn corrupted_final_hash_fails_the_fence() {
    let good = unique_dir("replay-neg-good");
    build_source_journal(&good);
    let bad = unique_dir("replay-neg-bad");
    copy_journal_files(&good, &bad);

    // read the good LAST snap, then re-append a doctored final Snapshot into `bad` with a correctly
    // framed (CRC-valid) record but a deliberately WRONG stored hash, so read_all keeps it AS the
    // last Snapshot (a raw byte-flip of the hash would fail the frame CRC and be dropped as a torn
    // tail — leaving the honest last Snapshot in place, which would NOT test the fence).
    let recs = Journal::read_all(&good, &vike_order_sessions::test_support::table()).unwrap();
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
        j.share_order_sessions(vike_order_sessions::test_support::table());
        j.append_snap(999, &engines, &session, seq, 0, JournalSnapshotParts::default(), wrong_hash)
            .unwrap();
        vike_core::testkit::waiting_out_stalls(|| j.flush()).unwrap();
    }

    match vike_core::replay::replay_offline::<OrderSessions>(&bad) {
        Err(vike_core::replay::JournalReplayError::HashMismatch { expected, got }) => {
            assert_eq!(expected, wrong_hash, "fence target is the corrupted recorded hash");
            assert_eq!(got, good_hash, "replay honestly recomputes the TRUE final hash");
        }
        other => panic!("expected HashMismatch, got {other:?}"),
    }
}

/// A TORN TAIL is reported as TRUNCATION, not as a determinism divergence.
///
/// The same journal, twice: intact it verifies; with its LAST record's payload cut short (a crash
/// between the length write and the payload write — the ordinary shape after a power cut) the read
/// halts before the exit `Snapshot`, so the fence target becomes the surviving mid-session cadence
/// `Snapshot` and the honestly re-folded tail cannot match it. That used to surface as `HashMismatch`
/// — "the engine diverged / this journal cannot be trusted" — for the most benign failure mode the
/// journal has. It now surfaces as `Truncated { cause: OobLen }`.
///
/// DIAGNOSTIC ONLY: the intact half of this test pins that nothing about a clean journal moved, and
/// the halt policy (`read_all` keeps the valid prefix and discards the rest) is untouched.
#[test]
fn a_torn_tail_reports_truncation_not_a_determinism_divergence() {
    let good = unique_dir("replay-torn-good");
    build_source_journal(&good);
    vike_core::replay::replay_offline::<OrderSessions>(&good)
        .expect("the INTACT journal still verifies");

    let torn = unique_dir("replay-torn");
    copy_journal_files(&good, &torn);
    let intact_records =
        Journal::read_all(&torn, &vike_order_sessions::test_support::table()).unwrap().len();

    // Cut the journal ONE byte short inside the first `Snapshot` that no command follows (the exit one, or
    // a cadence one the execution reports moved past the last command): that frame then claims more bytes
    // than the segment holds, which is `JournalCorruptCause::OobLen`, and the surviving `Snapshot` is one
    // a command follows, so the replay re-folds a tail past it. Everything before the cut is
    // byte-identical, so this plants exactly one defect. The frames are walked as `walk_frames` does
    // (`[len u32][check u32][payload]` after the 16-byte header): the write cursor is not exposed.
    let seg = std::fs::read_dir(&torn)
        .unwrap()
        .filter_map(|e| {
            let p = e.unwrap().path();
            (p.extension().and_then(|s| s.to_str()) == Some("vjl")).then_some(p)
        })
        .next()
        .expect("the scenario writes one segment");
    let bytes = std::fs::read(&seg).unwrap();
    let mut frame_ends = Vec::new();
    let mut at = 16;
    while at + 8 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        if len == 0 {
            break;
        }
        // a typed segment's dictionary frame (format 39: `0xC1 0xFF`, before the record naming its words) is no record
        let record = bytes[at + 8..at + 10] != [0xC1, 0xFF];
        at += 8 + len;
        if record {
            frame_ends.push(at);
        }
    }
    let records = Journal::read_all(&good, &vike_order_sessions::test_support::table()).unwrap();
    assert_eq!(frame_ends.len(), records.len(), "one record frame per record");
    let tear = (0..records.len())
        .find(|&i| {
            matches!(records[i], JournalRecord::Snapshot { .. })
                && !records[i + 1..].iter().any(|r| matches!(r, JournalRecord::Command { .. }))
        })
        .expect("a Snapshot follows the last command");
    std::fs::write(&seg, &bytes[..frame_ends[tear] - 1]).unwrap();

    let kept = Journal::read_all(&torn, &vike_order_sessions::test_support::table()).unwrap();
    assert!(
        kept.len() < intact_records,
        "the scenario must actually LOSE the tail (kept {} of {intact_records})",
        kept.len()
    );
    assert!(
        kept.iter().any(|r| matches!(r, JournalRecord::Snapshot { .. })),
        "a mid-session Snapshot must survive — else this would be `Empty`, a different path"
    );

    match vike_core::replay::replay_offline::<OrderSessions>(&torn) {
        Err(vike_core::replay::JournalReplayError::Truncated { cause }) => assert_eq!(
            cause,
            vike_journal::JournalCorruptCause::OobLen,
            "a cut-short final frame is a torn LENGTH, the benign post-crash cause"
        ),
        other => panic!("expected Truncated{{ cause: OobLen }}, got {other:?}"),
    }
}

/// Like [`build_source_journal`], but sends a NON-journaled market/mark tick AFTER the last exec
/// `Command`. That tick overwrites the (sim, BTCUSDT) mark the fills set (100.0 -> 42_000.0) via
/// `set_mark` and — because the core stamps `engine.now_ms = clock.now_ms()` for EVERY dispatched
/// message — bumps the source's final `now_ms`. Neither is carried on the journaled exec lane, so
/// offline replay (which re-folds only that lane) cannot re-derive them. This is exactly the live-
/// session shape that made the fence spuriously fail before the hash excluded those two fields.
fn build_source_journal_with_trailing_mark(dir: &Path) {
    let engine = sim_engine();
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
    sender.blocking_send(sim_bare_fill("t0", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t1", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t2", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t3", 1.0, 100.0)).unwrap(); // 4th record -> cadence Snapshot (BASE)
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(sim_limit(
        "ord1", 1, 1.0, 100.0,
    )))));
    sender.blocking_send(sim_bare_fill("t5", 1.0, 100.0)).unwrap();
    handle.send_command(Command::Order(OrderIntent::Cancel(
        vike_order_sessions::test_support::key("ord1"),
    )));
    // The load-bearing line: a NON-journaled mark tick AFTER the last exec Command (FIFO-ordered ahead
    // of the Shutdown that shutdown_and_join sends). It lands in the source's final snapshot but
    // never in the journal.
    handle.market_sender().publish(MarketTick {
        key: vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        price: 42_000.0,
        timestamp: 999,
    });
    handle.shutdown_and_join();
}

/// FIX-1 GATE (whole-branch review): a non-journaled market tick after the last exec `Command` must NOT
/// break the determinism fence. Before Fix 1 (`state_hash` hashed `now_ms`/`marks`) the source's
/// final snapshot — carrying the tick's 42_000.0 mark + bumped now_ms — could not be reproduced by
/// replay, so `replay_offline` returned `HashMismatch` on a perfectly valid live journal. After Fix
/// 1 both fields are excluded, so replay SUCCEEDS. Fails before Fix 1, passes after — pins the
/// boundary.
#[test]
fn market_tick_after_last_command_does_not_break_fence() {
    let dir = unique_dir("replay-market-tick");
    build_source_journal_with_trailing_mark(&dir);

    let recs = Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    // Non-vacuous: the source's final snapshot really DID record the non-journaled mark, so the fence
    // genuinely exercises the excluded-field path (replay can never re-derive this mark).
    let final_marks = recs
        .iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { engines, .. } => Some(engines[0].account.marks.clone()),
            _ => None,
        })
        .expect("a Snapshot is always written on shutdown");
    assert!(
        final_marks.iter().any(|((_, symbol), px)| symbol.as_str() == "BTCUSDT" && *px == 42_000.0),
        "source final snapshot must carry the non-journaled mark tick (else the test is vacuous)"
    );

    // The fence must PASS: now_ms/marks are excluded from state_hash, so re-folding only the exec
    // lane reproduces the recoverable state. (This returned HashMismatch before Fix 1.)
    let out = vike_core::replay::replay_offline::<OrderSessions>(&dir)
        .expect("fence must hold: now_ms/marks are excluded from state_hash");
    assert_eq!(out.final_hash, last_snap_hash(&recs), "replay reproduces the fenced final state");
}

/// THE PAYOFF (PR-5 T3): a session with a MOUNTED submitting strategy — previously out of v1
/// replay scope per this module's own docs, surfacing as `HashMismatch` because a strategy's
/// resolved order intents rode `JournalRecord::StrategySubmit`, which the tail-extraction
/// `filter_map` dropped (`_ => None`) instead of folding through `apply_intent` — now replays
/// deterministically. `build_source_journal_with_mount` drives `SubmitOnceStrategy` to submit ONE
/// market order (journaled `StrategySubmit`) and then feeds that exact order's venue lifecycle
/// (Accepted -> Fill -> OrderFilled) over the exec lane, so the scenario exercises submit AND
/// fill, with the `StrategySubmit` record interleaved with ordinary `Command` records in the tail.
#[test]
fn mounted_strategy_session_replays_deterministically() {
    let dir = unique_dir("replay-mount");
    build_source_journal_with_mount(&dir);

    let recs = Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    // Non-vacuous: the scenario really did journal a StrategySubmit (else this test would pass
    // trivially without ever exercising the new arm).
    assert!(
        recs.iter().any(|r| matches!(r, JournalRecord::StrategySubmit { .. })),
        "scenario must produce a StrategySubmit record (mounted strategy actually submitted)"
    );
    let snaps = recs.iter().filter(|r| matches!(r, JournalRecord::Snapshot { .. })).count();
    assert!(snaps >= 2, "scenario must span a cadence Snapshot + the exit Snapshot (got {snaps})");
    // The submitted order really did reach FILLED, so the fenced state includes the fill's
    // effect on both the registry (FSM) and the account (position/pnl) — not just a bare submit.
    let final_engines = recs
        .iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { engines, .. } => Some(engines.clone()),
            _ => None,
        })
        .expect("a Snapshot is always written on shutdown");
    let mo = final_engines[0]
        .registry
        .iter()
        .find(|(order_client_id, _)| order_client_id == MOUNT_ORDER_CLIENT_ID)
        .map(|(_, mo)| mo)
        .expect("the mount's order is in the final registry");
    assert_eq!(
        mo.status,
        vike_model::OrderStatus::Filled,
        "the mount's order must have reached FILLED (else the fence is a weaker submit-only check)"
    );

    let source_hash = last_snap_hash(&recs);
    let out = vike_core::replay::replay_offline::<OrderSessions>(&dir).expect(
        "replay must fold StrategySubmit through apply_intent and reproduce the source's final hash",
    );
    assert_eq!(
        out.final_hash, source_hash,
        "mounted-session replay (submit + fill) reproduces the source's final state"
    );

    // Non-vacuous the other way too: the replayed tail must actually have changed state from the
    // base cadence snap, else the fence would trivially hold on an unchanged restore.
    let base_hash = recs
        .iter()
        .find_map(|r| match r {
            JournalRecord::Snapshot { hash, .. } => Some(*hash),
            _ => None,
        })
        .unwrap();
    assert_ne!(base_hash, source_hash, "the replayed tail (submit + fill) must change state");
}

/// Build a source journal from a REAL spawned core whose client is a `TestExecutionClient` — a
/// SYNTHESIZING client (unlike `RecordingClient`): it emits the full Submitted → Accepted → Fill →
/// Filled lifecycle for each submitted order via `poll_events`, drained by `pump_client`. Four bare
/// warmup fills over the exec lane trip the cadence Snapshot (the replay BASE); then one EXTERNAL
/// `Command::Order` (`op1`) drives the client to synthesize its lifecycle, which `pump_client`
/// journals at teardown (sink-enablement — the submit dispatch itself does not pump). Before sink-
/// enablement that lifecycle never reached the journal, so this journal would have been
/// unreplayable; now the tail carries the command plus the four synthesized `Ingest::Event` records.
fn build_source_journal_with_test_client(dir: &Path) {
    let engine = sim_engine_with(TestExecutionClient::<OrderSessions>::new(Venue::Sim, 100.0));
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
    sender.blocking_send(sim_bare_fill("t0", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t1", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t2", 1.0, 100.0)).unwrap();
    sender.blocking_send(sim_bare_fill("t3", 1.0, 100.0)).unwrap(); // 4th record -> cadence Snapshot (BASE)
    // External submit -> TestExecutionClient synthesizes Submitted/Accepted/Fill/Filled into its
    // pending queue; pump_client drains + (now) journals them at teardown.
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(sim_limit(
        "op1", 1, 1.0, 100.0,
    )))));
    handle.shutdown_and_join();
}

/// SINK-ENABLEMENT payoff: a session driven by a SYNTHESIZING client (`TestExecutionClient`) — whose
/// fills were previously invisible to the journal and thus unreplayable (see this module's doc) —
/// now (a) carries its synthesized `Event::Fill` in the journal and (b) replays to the source's
/// exact final state hash, because `pump_client` journals each polled event as an `Ingest::Event`.
#[test]
fn synthesizing_client_session_now_replays() {
    let dir = unique_dir("replay-paper");
    build_source_journal_with_test_client(&dir);

    let recs = Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    // (a) Non-vacuous: the paper-synthesized Fill really is in the journal now — the whole point.
    assert!(
        recs.iter().any(|r| matches!(
            r,
            JournalRecord::Command { message: Ingest::Event(Event::Fill(f)), .. }
                if f.order_client_id == key("op1")
        )),
        "sink-enablement: the paper-synthesized Fill for op1 must be journaled as an Ingest::Event"
    );
    let snaps = recs.iter().filter(|r| matches!(r, JournalRecord::Snapshot { .. })).count();
    assert!(snaps >= 2, "scenario must span a cadence Snapshot + the exit Snapshot (got {snaps})");

    // (b) The determinism fence must hold: the journaled synthesized lifecycle re-folds to the
    // source's exact final state.
    let source_hash = last_snap_hash(&recs);
    let out = vike_core::replay::replay_offline::<OrderSessions>(&dir).expect(
        "a synthesizing-client session now replays: its fills are journaled at pump_client",
    );
    assert_eq!(
        out.final_hash, source_hash,
        "paper-session replay (external submit + synthesized fill) reproduces the final state"
    );
    // Non-vacuous the other way: the replayed tail must have moved state off the base cadence snap.
    let base_hash = recs
        .iter()
        .find_map(|r| match r {
            JournalRecord::Snapshot { hash, .. } => Some(*hash),
            _ => None,
        })
        .unwrap();
    assert_ne!(
        base_hash, source_hash,
        "the replayed tail (submit + synthesized fill) must change state"
    );
}

/// Regression guard (PR-5 T3): an OLD-SHAPE journal — exec-lane only, no mounted strategy, so it
/// carries zero `StrategySubmit` records — must keep replaying exactly as it did before the new
/// arm was added. `replay_reproduces_final_state_hash` above already exercises this journal shape
/// end-to-end; this test pins "old journal shape has zero StrategySubmit records" explicitly, so
/// the regression intent is a named assertion rather than incidental.
#[test]
fn old_journal_without_strategy_submit_still_replays() {
    let dir = unique_dir("replay-old-shape");
    build_source_journal(&dir);

    let recs = Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap();
    assert!(
        !recs.iter().any(|r| matches!(r, JournalRecord::StrategySubmit { .. })),
        "an unmounted session must carry zero StrategySubmit records (the old journal shape)"
    );

    let source_hash = last_snap_hash(&recs);
    let out = vike_core::replay::replay_offline::<OrderSessions>(&dir)
        .expect("old-shape journal still replays clean");
    assert_eq!(
        out.final_hash, source_hash,
        "old-shape replay is unaffected by the new StrategySubmit arm"
    );
}

/// **An OLD paper segment replays to the hash it recorded** (spec B's B1). A build before B1 wrote a paper order's
/// own id as its venue order id, in each `OrderAccepted` and so in the `Snapshot`'s record of the order; this build
/// writes none, so a paper engine's `state_hash` VALUE differs. The fence holds because the fold copies what each
/// journaled accept carries. The old segment is this build's paper session with those two places written as the
/// old build wrote them, each `Snapshot` hash taken again over them.
#[test]
fn an_old_paper_segment_whose_accepts_carry_our_id_replays() {
    let source = unique_dir("replay-paper-new");
    let book = vike_paper::ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock: crate::kit::journal::counter_clock(),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(crate::kit::journal::journal_at(&source, 1024 * 1024, 4)),
        ..CoreConfig::default()
    };
    let handle = spawn_core(sim_engine_with(book), config);
    let sender = handle.event_sender();
    for t in ["t0", "t1", "t2", "t3"] {
        sender.blocking_send(sim_bare_fill(t, 1.0, 100.0)).unwrap(); // the 4th: the cadence Snapshot (BASE)
    }
    // the book rests it: no bar yet
    handle.send_command(Command::Order(OrderIntent::Submit(Box::new(sim_limit(
        "ord1", 1, 1.0, 90.0,
    )))));
    handle.shutdown_and_join();

    let mut recs = Journal::read_all(&source, &vike_order_sessions::test_support::table()).unwrap();
    let new_hash = last_snap_hash(&recs);
    let replayed = vike_core::replay::replay_offline::<OrderSessions>(&source)
        .expect("this build's segment replays");
    assert_eq!(replayed.final_hash, new_hash);

    let table = vike_order_sessions::test_support::table();
    let (mut accepts, mut records) = (0, 0);
    for r in &mut recs {
        match r {
            JournalRecord::Command { message: Ingest::Event(Event::OrderAccepted(a)), .. } => {
                assert_eq!(
                    a.venue_order_id, None,
                    "this build's paper accept names no venue order"
                );
                a.venue_order_id = Some(table.render(a.order_client_id).as_str().into());
                accepts += 1;
            }
            JournalRecord::Snapshot { engines, hash, .. } => {
                let rehash = |e: &[vike_execution::EngineSnapshot]| {
                    vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(e))
                };
                assert_eq!(rehash(engines.as_slice()), *hash, "a Snapshot hashes its engines");
                let accepted = engines
                    .iter_mut()
                    .flat_map(|e| e.registry.iter_mut())
                    .filter(|(_, o)| o.status == vike_model::OrderStatus::Accepted);
                for (id, o) in accepted {
                    o.venue_order_id = Some(id.as_str().into());
                    records += 1;
                }
                *hash = rehash(engines.as_slice());
            }
            _ => {}
        }
    }
    assert_eq!((accepts, records), (1, 1), "ord1's accept, and its record in the exit Snapshot");
    let old_hash = last_snap_hash(&recs);
    assert_ne!(old_hash, new_hash, "the old build's hash VALUE is another");

    let old = unique_dir("replay-paper-old");
    rewrite_journal(&old, recs);
    let out =
        vike_core::replay::replay_offline::<OrderSessions>(&old).expect("the old segment replays");
    assert_eq!(out.final_hash, old_hash, "the fence holds over the old build's bytes");
    let (_, ord1) = &out.engines[0].registry[0];
    assert_eq!(
        ord1.venue_order_id.as_ref().map(|v| v.as_str()),
        Some("ord1"),
        "the fold kept what the accept carried"
    );
}

/// **An OLD segment holding a STAND-IN replays through the fence** (spec B's B6b). A build before journal format 40
/// wrote a stand-in's account as one word ending `#stopped` (`no-account#stopped` for a no-account core's
/// placeholder) and hashed that word; this build reads the word into the typed pair
/// (`vike_execution::EngineSnapshot::read_route_word`) and hashes a stand-in as that word again, so the replay
/// reproduces the hash the old build recorded. The old segment is a no-account core's journal written NAMED, its
/// placeholder's account spelled as the old build spelled it.
#[test]
fn an_old_segment_holding_a_stand_in_replays_through_the_fence() {
    let dir = unique_dir("replay-stand-in-old");
    let config = CoreConfig {
        clock: crate::kit::journal::counter_clock(),
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal_fence_waits_out_stalls: true,
        journal: Some(crate::kit::journal::journal_at(&dir, 1024 * 1024, 4)),
        ..CoreConfig::default()
    };
    let handle = vike_core::spawn_core_without_accounts(
        vike_core::replay::ExecutionClientJournalReplay::<vike_order_sessions::OrderSessions>::default(),
        Vec::new(),
        config,
    );
    handle.shutdown_and_join();
    let recorded = last_snap_hash(
        &Journal::read_all(&dir, &vike_order_sessions::test_support::table()).unwrap(),
    );
    let segments = Journal::segment_paths(&dir).unwrap();
    let stamp = |p: &Path| u32::from_le_bytes(std::fs::read(p).unwrap()[4..8].try_into().unwrap());
    assert_eq!(
        segments.iter().map(|p| stamp(p)).collect::<Vec<_>>(),
        vec![50],
        "stamped the base (50, a trade's charge named «commission»), which a Snapshot holding a stand-in does not raise"
    );

    // Byte surgery: each segment NAMED, each stand-in's account the old word, re-framed.
    const HEADER: usize = 16; // magic u32 | version u32 | first_sequence u64 (stable format)
    let mut doctored = 0;
    for path in &segments {
        vike_journal::name_segment::<OrderSessions>(path).unwrap();
        let bytes = std::fs::read(path).unwrap();
        let mut out = bytes[..HEADER].to_vec();
        let mut at = HEADER;
        while at + 8 <= bytes.len() {
            let len = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            if len == 0 || at + 8 + len > bytes.len() {
                break;
            }
            let mut v = vike_journal::payload_as_value(&bytes[at + 8..at + 8 + len]);
            let engines = v.pointer_mut("/Snapshot/engines").and_then(|e| e.as_array_mut());
            for e in engines.into_iter().flatten().filter_map(|e| e.as_object_mut()) {
                if e.remove("stand_in") == Some(serde_json::Value::Bool(true)) {
                    assert_eq!(e["route_key"], "user", "this build's typed placeholder account");
                    e.insert("route_key".into(), "no-account#stopped".into());
                    doctored += 1;
                }
            }
            let payload = vike_journal::payload_of_value(&v);
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&vike_journal::fnv1a32(&payload).to_le_bytes());
            out.extend_from_slice(&payload);
            at += 8 + len;
        }
        out.resize(bytes.len().max(out.len()), 0);
        std::fs::write(path, out).unwrap();
    }
    assert_eq!(doctored, 1, "the placeholder, in the exit Snapshot");

    let out =
        vike_core::replay::replay_offline::<OrderSessions>(&dir).expect("the old segment replays");
    assert_eq!(out.final_hash, recorded, "the fence holds over the old build's word");
    assert_eq!(out.engines.len(), 1);
    assert_eq!(out.engines[0].account(), (vike_core::NO_ACCOUNT_ROUTE_KEY, true));
    assert_eq!(out.engines[0].route_word().as_deref(), Some("no-account#stopped"));
}

/// **A journal a build before format 50 wrote replays to the hash it recorded** (journal format 50, which named a trade's
/// charge «commission»). Such a build named it `fees_paid`, `fees_by_asset` and `fee_adjusted` in the engine document it
/// hashed, so each `Snapshot` it wrote records another VALUE for the same state; its typed rows are positional and hold
/// no key, so they are the bytes this build writes. The old journal is this build's session with each `Snapshot` hash
/// taken in those words (`vike_execution::state_hash_before_commission_names`) and its segments stamped 49. The replay
/// reproduces it: the fence takes the hash in either build's words, and the state is this build's hash of the same.
#[test]
fn a_journal_from_before_format_50_replays_to_the_hash_it_recorded() {
    let source = unique_dir("replay-before-50-new");
    build_source_journal(&source);
    let mut recs = Journal::read_all(&source, &vike_order_sessions::test_support::table()).unwrap();
    let new_hash = last_snap_hash(&recs);
    for r in &mut recs {
        if let JournalRecord::Snapshot { engines, hash, .. } = r {
            let engines = engines.as_slice();
            assert_eq!(
                vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(engines)),
                *hash,
                "a Snapshot hashes its engines"
            );
            *hash = vike_order_sessions::test_support::in_table(|| {
                vike_execution::state_hash_before_commission_names(engines)
            });
        }
    }
    let old_hash = last_snap_hash(&recs);
    assert_ne!(old_hash, new_hash, "the old build's hash VALUE is another");
    // the fence's hash in the old words renders an order key: the scope it is taken under must render one
    let exit = recs.iter().rev().find_map(|r| match r {
        JournalRecord::Snapshot { engines, .. } => Some(engines),
        _ => None,
    });
    assert!(exit.is_some_and(|e| e.iter().any(|e| !e.registry.is_empty())), "an order is held");

    let old = unique_dir("replay-before-50-old");
    rewrite_journal(&old, recs);
    for path in Journal::segment_paths(&old).unwrap() {
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[4..8].copy_from_slice(&49u32.to_le_bytes());
        std::fs::write(&path, bytes).unwrap();
    }
    assert_eq!(Journal::latest_segment_version(&old).unwrap(), Some(49), "a v49 journal");
    let out =
        vike_core::replay::replay_offline::<OrderSessions>(&old).expect("a v49 journal replays");
    assert_eq!(out.final_hash, new_hash, "this build's hash of the state recorded as {old_hash}");
}
