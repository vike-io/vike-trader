//! A journaled `Command::SetAccountTradingState` through a REAL core with a journal: it reaches the
//! journal as one record, raises the segment to format 21 only then, replays to the state the live
//! run held (the `replay_offline` fence, and the multi-engine boot restore's tail), and a `Snapshot`
//! carries what a clamp left. The white-box half (precedence, the link-held engine, the refusals) is
//! `src/runtime/tests/account_trading_state.rs`.

use crate::scratch::Scratch;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use vike_core::replay::{RestoreOutcome, replay_offline, restore_for_boot};
use vike_core::{CoreConfig, JournalConfig, spawn_core, spawn_core_multi};
use vike_execution::testing::RecordingClient;
use vike_execution::{Command, CoreSnapshot, EngineSnapshot, Ingest};
use vike_journal::{Journal, JournalFileConfig, JournalRecord, JournalSnapshotParts};
use vike_model::{Clock, TradingState};

use crate::kit::engines::sim_engine;
use crate::kit::events::sim_bare_fill;
use crate::kit::handle::wait_for;
use vike_execution::testing::engine_on;
use vike_execution::testing::said_note_in;

fn config(dir: &Path, snapshot_every: u64) -> CoreConfig {
    // Message `k` dispatches at `now_ms == k`: no wall-clock wait, a distinct stamp per record.
    let t = Arc::new(AtomicI64::new(0));
    let clock: Box<dyn Clock + Send> = Box::new(move || t.fetch_add(1, Ordering::Relaxed));
    CoreConfig {
        seed_cash: 10_000.0,
        clock,
        order_client_id_session: Some(("cafef00d".into(), 0)),
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 8 },
            snapshot_every,
        }),
        ..CoreConfig::default()
    }
}

fn account(route_key: &str, state: TradingState) -> Command {
    Command::SetAccountTradingState {
        route_key: vike_execution::testing::account_key(route_key),
        state,
    }
}

/// Four bare fills (the 4th trips the cadence `Snapshot`: the replay BASE), then `tail` and one more fill.
fn single_engine_run(dir: &Path, tail: Vec<Command>) {
    let handle = spawn_core(sim_engine(), config(dir, 4));
    let sender = handle.event_sender();
    for tid in ["t0", "t1", "t2", "t3"] {
        sender.blocking_send(sim_bare_fill(tid, 1.0, 100.0)).unwrap();
    }
    for cmd in tail {
        handle.send_command(cmd);
    }
    sender.blocking_send(sim_bare_fill("t5", 1.0, 100.0)).unwrap();
    handle.shutdown_and_join();
}

/// **The stamp is lazy.** A run that never sends the command leaves the segment at the base version
/// (18) and so a rollback onto the previous build keeps working; the first such record raises it to 21
/// (a v20 build cannot parse the variant), and the record reads back verbatim.
#[test]
fn the_v21_stamp_appears_only_after_the_first_record() {
    let plain = Scratch::reserved("account-state-stamp-absent");
    single_engine_run(&plain, vec![Command::SetTradingState(TradingState::Active)]);
    assert_eq!(
        Journal::latest_segment_version(&plain).unwrap(),
        Some(50),
        "a node-wide word is a base-version record"
    );

    let used = Scratch::reserved("account-state-stamp-present");
    single_engine_run(&used, vec![account("sim", TradingState::Reducing)]);
    // a typed segment is stamped the base (50) from its first byte, which no lazy step raises
    assert_eq!(Journal::latest_segment_version(&used).unwrap(), Some(50));
    let commands: Vec<_> = Journal::read_all(&used, &vike_order_sessions::test_support::table())
        .unwrap()
        .into_iter()
        .filter_map(|r| match r {
            JournalRecord::Command {
                message: Ingest::Command(Command::SetAccountTradingState { route_key, state }),
                ..
            } => Some((route_key, state)),
            _ => None,
        })
        .collect();
    assert_eq!(
        commands,
        vec![(vike_execution::testing::account_key("sim"), TradingState::Reducing)],
        "one record, verbatim"
    );
}

/// **Replay reproduces the state.** The fence re-pumps the tail through a real core and compares its
/// `state_hash` (which covers each engine's trading state) with the source's exit `Snapshot`: a record the
/// replay core folded differently from the live one would fail it.
#[test]
fn a_journal_holding_the_record_replays_to_the_live_state() {
    let dir = Scratch::reserved("account-state-replay-fence");
    single_engine_run(&dir, vec![account("sim", TradingState::Halted)]);
    let out = replay_offline::<OrderSessions>(&dir).expect("the fence holds");
    assert_eq!(out.engines[0].trading_state, TradingState::Halted);
    assert!(out.records > 0 && out.snaps_compared >= 1);

    // ...and the same record moving the engine back: the journal is the whole history.
    let dir = Scratch::reserved("account-state-replay-fence-back");
    single_engine_run(
        &dir,
        vec![account("sim", TradingState::Halted), account("sim", TradingState::Active)],
    );
    let out = replay_offline::<OrderSessions>(&dir).expect("the fence holds");
    assert_eq!(out.engines[0].trading_state, TradingState::Active);
}

fn small_file() -> JournalFileConfig {
    JournalFileConfig { segment_bytes: 1 << 20, flush_every: 8 }
}

fn three_engines() -> Vec<EngineSnapshot> {
    vec![
        sim_engine().snapshot_state(),
        engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default())
            .snapshot_state(),
        engine_on(Venue::Okx, "SOLUSDT", RecordingClient::<OrderSessions>::default())
            .snapshot_state(),
    ]
}

/// A journal a crash left: one `Snapshot` of three Active engines, then `tail` (no exit `Snapshot`), so the
/// boot restore's multi-engine refold is what folds the records.
fn crash_journal(dir: &Path, tail: Vec<Command>) {
    let mut j = Journal::open(dir, small_file()).unwrap();
    j.share_order_sessions(vike_order_sessions::test_support::table());
    let engines = three_engines();
    let hash = vike_order_sessions::test_support::in_table(|| vike_execution::state_hash(&engines));
    j.append_snap(10, &engines, "cafef00d", 0, 0, JournalSnapshotParts::default(), hash).unwrap();
    for (i, cmd) in tail.into_iter().enumerate() {
        j.append_command(11 + i as i64, &Ingest::Command(cmd)).unwrap();
    }
}

fn restored_states(dir: &Path, tag: &str) -> Vec<(String, TradingState)> {
    let tmp = Scratch::created(tag);
    let restore = restore_for_boot::<OrderSessions>(
        Some(&JournalConfig::at(dir.to_path_buf())),
        &tmp,
        7,
        &[],
    )
    .expect("readable");
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    restore
        .restored_engines()
        .iter()
        .map(|e| (e.venue.word().to_owned(), e.trading_state))
        .collect()
}

/// **One engine halted, the others Active — through the replay.** The boot restore folds the tail
/// across all three engines through the same dispatch: only the addressed engines move.
#[test]
fn the_boot_restore_replays_the_record_onto_its_engine_alone() {
    use TradingState::{Active, Halted, Reducing};
    let dir = Scratch::reserved("account-state-restore-tail");
    crash_journal(&dir, vec![account("user", Halted), account("okx", Reducing)]);
    assert_eq!(
        restored_states(&dir, "account-state-restore-tail-tmp"),
        vec![
            ("sim".to_string(), Active),
            ("user".to_string(), Halted),
            ("okx".to_string(), Reducing)
        ]
    );

    let dir = Scratch::reserved("account-state-restore-tail-resume");
    crash_journal(&dir, vec![account("user", Halted), account("user", Active)]);
    assert_eq!(
        restored_states(&dir, "account-state-restore-tail-resume-tmp"),
        vec![
            ("sim".to_string(), Active),
            ("user".to_string(), Active),
            ("okx".to_string(), Active)
        ],
        "resuming the one engine leaves the others where they were"
    );
}

/// An unknown route key replays as the refusal it was: no engine moves.
#[test]
fn an_unknown_route_key_replays_as_a_refusal() {
    let dir = Scratch::reserved("account-state-restore-unknown");
    crash_journal(&dir, vec![account("sim#NINE", TradingState::Halted)]);
    let all = restored_states(&dir, "account-state-restore-unknown-tmp");
    assert!(all.iter().all(|(_, s)| *s == TradingState::Active), "{all:?}");
}

fn block_state(snap: &CoreSnapshot, venue: Venue) -> Option<TradingState> {
    snap.portfolio.venues.iter().find(|b| b.venue == venue).map(|b| b.trading_state)
}

/// **A real two-engine core, killed before it writes its exit `Snapshot`.** The node-wide `reduce` is the floor;
/// the second engine is halted and then asked `Active`: it lands AT the floor (the published block says so).
/// The journal is COPIED while the core still runs, which is what a crash leaves (no exit `Snapshot`: the
/// clean-stop `Snapshot` of a normal shutdown would carry the live state to the restore by itself), and the next
/// boot over that copy restores exactly what the live run held, not the `Active` an unclamped fold would give.
///
/// (That the clamp's own `Snapshot` is what carries it where the replay core could NOT reproduce the floor — the
/// drawdown latch is not journaled — is pinned white-box:
/// `a_clamp_writes_a_snap_and_a_plain_set_does_not`.)
#[test]
fn a_clamp_is_published_and_a_crash_before_the_exit_snap_restores_it() {
    use TradingState::{Active, Halted, Reducing};
    let dir = Scratch::reserved("account-state-clamp");
    let crash = Scratch::reserved("account-state-clamp-crash-copy");
    let handle = spawn_core_multi(
        sim_engine(),
        vec![(
            500.0,
            engine_on(Venue::User, "ETHUSDT", RecordingClient::<OrderSessions>::default()),
        )],
        config(&dir, 1_000),
    );
    handle.send_command(Command::SetTradingState(Reducing));
    handle.send_command(account("user", Halted));
    wait_for(&handle, "sim2 halted, sim reducing", |s| {
        block_state(s, Venue::User) == Some(Halted) && block_state(s, Venue::Sim) == Some(Reducing)
    });
    handle.send_command(account("user", Active));
    let snap = wait_for(&handle, "the clamp", |s| {
        !said_note_in(s, vike_core::NoteCoreLivenessId::AccountStateClamped.word()).is_empty()
    });
    assert_eq!(block_state(&snap, Venue::User), Some(Reducing), "the node's reduce holds");
    assert_eq!(block_state(&snap, Venue::Sim), Some(Reducing));
    // The crash: take the journal as it stands, before the clean stop writes its exit Snapshot, once the clamp's
    // Snapshot is in the files.
    crate::kit::journal::copy_journal_files_once(
        &dir,
        &crash,
        "the clamp's Snapshot in the journal files",
        holds_the_clamp,
    );
    handle.shutdown_and_join();

    assert_eq!(
        restored_states(&crash, "account-state-clamp-tmp"),
        vec![("sim".to_string(), Reducing), ("user".to_string(), Reducing)],
        "the restart restores what the live run held"
    );
}

/// Whether `records` hold a `Snapshot` with `sim2` at `Reducing` AFTER its `Halted` record: only the clamp writes one.
fn holds_the_clamp(records: &[JournalRecord]) -> bool {
    let halted = records.iter().position(|r| {
        matches!(r, JournalRecord::Command {
            message: Ingest::Command(Command::SetAccountTradingState { route_key, state: TradingState::Halted }),
            ..
        } if *route_key == vike_execution::testing::account_key("user"))
    });
    halted.is_some_and(|at| {
        records[at..].iter().any(|r| {
            matches!(r, JournalRecord::Snapshot { engines, .. }
                if engines.iter().any(|e| e.venue == vike_model::Venue::User && e.trading_state == TradingState::Reducing))
        })
    })
}

/// **A hold survives a node-wide resume — through the replay.** The account watcher's closing-only hold of
/// a kept-up lane twin, then a node-wide `resume`: the restore folds the tail through the same dispatch and
/// the held engine comes back closing-only, the others `Active` (a node-wide word cannot loosen a hold).
#[test]
fn a_hold_replays_and_a_node_wide_resume_does_not_loosen_it() {
    use TradingState::{Active, Halted, Reducing};
    let hold = |on| Command::HoldAccount {
        route_key: vike_execution::testing::account_key("user"),
        hold: on,
    };

    let dir = Scratch::reserved("account-state-hold-replay");
    crash_journal(
        &dir,
        vec![hold(true), Command::SetTradingState(Halted), Command::SetTradingState(Active)],
    );
    assert_eq!(
        restored_states(&dir, "account-state-hold-replay-tmp"),
        vec![
            ("sim".to_string(), Active),
            ("user".to_string(), Reducing),
            ("okx".to_string(), Active)
        ],
    );

    let dir = Scratch::reserved("account-state-hold-replay-released");
    crash_journal(&dir, vec![hold(true), Command::SetTradingState(Active), hold(false)]);
    assert_eq!(
        restored_states(&dir, "account-state-hold-replay-released-tmp"),
        vec![
            ("sim".to_string(), Active),
            ("user".to_string(), Active),
            ("okx".to_string(), Active)
        ],
        "the release lifts what the hold set"
    );

    // …and the record is a v21 one, so the segment is stamped.
    assert_eq!(Journal::latest_segment_version(&dir).unwrap(), Some(50));
}
