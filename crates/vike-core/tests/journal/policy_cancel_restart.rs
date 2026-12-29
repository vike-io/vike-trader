//! **A mount's not-active policy cancels for good** (decision 0305, `crates/vike-core/src/runtime/mount/mount_policy.rs`):
//! `pause` ends the orders the core holds itself (an emulated parent, an order held for its release) with no venue
//! event, so the drain-loop boundary writes a `Snapshot` right after (`RARE_MOUNT_SNAP_DUE`). A crash after
//! it restores neither: the restart cannot trade an order the strategy and the operator were both told was cancelled.
//! A `stop` is durable the same way: it rides the `Snapshot` (`JournalSnapshotMountAttribution::stopped`) and a boot
//! from it starts the mount stopped. So is the OPERATOR's stop of a profile mount (decision 0113's verdict 5 as amended
//! 2026-12-28): the profile mounts it again stopped, whatever its policy.

use crate::scratch::Scratch;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use vike_core::replay::restore_from_journal;
use vike_core::testkit::mount_of;
use vike_core::{CoreConfig, JournalConfig, LiveBroker, spawn_core};
use vike_execution::testing::{RecordingClient, engine_on};
use vike_execution::{Command, Ingest};
use vike_journal::{JournalFileConfig, JournalRecord};
use vike_marketdata::TickQuote;
use vike_model::{
    OrderBroker, OrderPeg, OrderPegAnchor, OrderPlacement, OrderRelease, Strategy, TimeInForce,
    TradingState,
};

use crate::kit::events::{sim_bare_fill, sim_quote};
use crate::kit::handle::wait_for;
use vike_model::SymbolId;

/// A release far after any clock a test core reads (2100-01-01).
const FAR: i64 = 4_102_444_800_000;

/// On its first quote: a pegged buy (emulated on `sim`) and a buy limit held for its release, both opening.
struct HeldOpeners {
    placed: bool,
}

impl Strategy<LiveBroker<'_>> for HeldOpeners {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        if std::mem::replace(&mut self.placed, true) {
            return;
        }
        let peg = OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.0 };
        broker.place(SymbolId::OWN, "peg", 1, 1.0, OrderPlacement::Pegged { peg }, false);
        let release = OrderRelease { at: FAR, price: None };
        broker.submit_limit_at(SymbolId::OWN, 1, 1.0, 90.0, TimeInForce::Gtc, None, release);
    }
}

/// Whether `records` hold a `Snapshot` after the operator's halt: the policy's.
fn a_snapshot_after_the_halt(records: &[JournalRecord]) -> bool {
    let halted = records.iter().position(|r| {
        matches!(
            r,
            JournalRecord::Command {
                message: Ingest::Command(Command::SetTradingState(TradingState::Halted)),
                ..
            }
        )
    });
    halted
        .is_some_and(|at| records[at..].iter().any(|r| matches!(r, JournalRecord::Snapshot { .. })))
}

/// **Cancelled by the policy, crashed, restored without them**: the mount's pegged parent and its held release are
/// worked and held; the operator's halt makes its `pause` policy cancel both; the journal is copied as a crash leaves
/// it (no exit `Snapshot`) once the policy's `Snapshot` is in the files, and the restore holds neither.
#[test]
fn the_policys_cancel_of_core_held_orders_survives_a_crash() {
    let dir = Scratch::reserved("policy-cancel-restart");
    let crash = Scratch::reserved("policy-cancel-restart-crash-copy");
    let config = CoreConfig {
        clock: Box::new(vike_model::ClockTest::new(1_000)),
        order_client_id_session: Some(("W00000000abcd".into(), 0)),
        strategy: Some(mount_of(
            vike_model::Venue::Sim,
            "BTCUSDT",
            "1m",
            Box::new(HeldOpeners { placed: false }),
        )),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig::default(),
            snapshot_every: u64::MAX,
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        config,
    );
    handle.tick_sender().quote(sim_quote(100.0, 1)).unwrap();
    wait_for(&handle, "the pegged parent worked and the release held", |s| {
        s.emulated_orders.len() == 1 && s.held_exits.iter().any(|h| h.release.is_some())
    });
    handle.send_command(Command::SetTradingState(TradingState::Halted));
    wait_for(&handle, "both cancelled by the policy", |s| {
        s.emulated_orders.is_empty() && !s.held_exits.iter().any(|h| h.release.is_some())
    });
    crate::kit::journal::copy_journal_files_once(
        &dir,
        &crash,
        "the policy's Snapshot in the journal files",
        a_snapshot_after_the_halt,
    );
    handle.shutdown_and_join();

    let state = restore_from_journal(&crash, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("a Snapshot to restore from");
    assert!(state.emulated.is_empty(), "no emulated parent comes back: {:?}", state.emulated);
    assert!(
        state.held_releases.is_empty(),
        "no held release comes back: {:?}",
        state.held_releases
    );
}

/// Trades nothing: a mount for the policy to stop.
struct Idle;

impl Strategy<LiveBroker<'_>> for Idle {}

/// A core on `sim` journaling into `dir`, one idle mount whose not-active policy is `stop`, restored from `rows`.
fn stopping_core(
    dir: &Scratch,
    rows: Vec<vike_journal::JournalSnapshotMountAttribution>,
) -> vike_core::CoreHandle {
    spawn_core(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        stopping_config(dir, rows),
    )
}

/// [`stopping_core`]'s config.
fn stopping_config(
    dir: &Scratch,
    rows: Vec<vike_journal::JournalSnapshotMountAttribution>,
) -> CoreConfig {
    let id = vike_model::mount_id_with(None, "sim", "BTCUSDT", "1m");
    CoreConfig {
        clock: Box::new(vike_model::ClockTest::new(1_000)),
        order_client_id_session: Some(("W00000000abcd".into(), 0)),
        strategy: Some(mount_of(vike_model::Venue::Sim, "BTCUSDT", "1m", Box::new(Idle))),
        mount_not_active_policies: [(
            vike_model::MountId::new(&id),
            vike_model::NotActivePolicy::Stop,
        )]
        .into_iter()
        .collect(),
        mount_attribution: rows,
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig::default(),
            snapshot_every: u64::MAX,
        }),
        ..CoreConfig::default()
    }
}

/// **A stop survives a crash and a restart** (decision 0305, verdict 8: `stop` resumes by no restart, a deploy
/// included): the operator's halt makes the mount's `stop` policy stop it, which asks for a `Snapshot` at once; the
/// journal is copied as a crash leaves it once that `Snapshot` is in the files, the restore's mount row says
/// `stopped`, and a core booted from it publishes the mount stopped.
#[test]
fn a_stop_survives_a_crash_and_a_restart() {
    let dir = Scratch::reserved("policy-stop-restart");
    let crash = Scratch::reserved("policy-stop-restart-crash-copy");
    let handle = stopping_core(&dir, Vec::new());
    handle.send_command(Command::SetTradingState(TradingState::Halted));
    wait_for(&handle, "the mount stopped", |s| s.mounts.iter().any(|m| m.stopped.is_some()));
    crate::kit::journal::copy_journal_files_once(
        &dir,
        &crash,
        "the stop's Snapshot in the journal files",
        a_snapshot_after_the_halt,
    );
    handle.shutdown_and_join();

    let state = restore_from_journal(&crash, &vike_order_sessions::test_support::table())
        .unwrap()
        .expect("a Snapshot to restore from");
    assert!(
        state.mount_attribution.iter().any(|r| r.stopped),
        "the restored mount row keeps the stop: {:?}",
        state.mount_attribution
    );
    // …and through the PRODUCTION boot path: the boot restore over the crash copy, handed to the next core's config
    let tmp = Scratch::created("policy-stop-restart-tmp");
    let journal = JournalConfig {
        dir: crash.to_path_buf(),
        file: JournalFileConfig::default(),
        snapshot_every: u64::MAX,
    };
    let restore =
        vike_core::replay::restore_for_boot::<OrderSessions>(Some(&journal), &tmp, 42, &[])
            .expect("readable");
    let again = Scratch::reserved("policy-stop-restart-2");
    let mut config = stopping_config(&again, Vec::new());
    restore.apply_to(&mut config);
    let handle = spawn_core(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        config,
    );
    // any message brings the core to a publish; the halt it states stops nothing more (the mount is stopped)
    handle.send_command(Command::SetTradingState(TradingState::Halted));
    wait_for(&handle, "booted stopped", |s| s.mounts.iter().any(|m| m.stopped.is_some()));
    handle.shutdown_and_join();
}

/// A core on `sim` journaling into `dir` whose profile is ONE idle mount `pf-a` (a controller id), restored from
/// `rows`, its policy the default (`pause`).
fn profile_config(
    dir: &Scratch,
    rows: Vec<vike_journal::JournalSnapshotMountAttribution>,
) -> CoreConfig {
    CoreConfig {
        clock: Box::new(vike_model::ClockTest::new(1_000)),
        order_client_id_session: Some(("W00000000abcd".into(), 0)),
        strategy: Some(vike_core::Mount {
            controller_id: Some("pf-a".into()),
            ..mount_of(vike_model::Venue::Sim, "BTCUSDT", "1m", Box::new(Idle))
        }),
        profile_mount_ids: Some([vike_model::MountId::new("pf_a")].into_iter().collect()),
        mount_attribution: rows,
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig::default(),
            snapshot_every: u64::MAX,
        }),
        ..CoreConfig::default()
    }
}

/// Whether the published mount `pf_a` is listed and its `stopped` reads `stopped`.
fn pf_a_listed(s: &vike_execution::CoreSnapshot, stopped: bool) -> bool {
    s.mounts.iter().any(|m| m.mount_id.name() == "pf_a" && m.stopped.is_some() == stopped)
}

/// **The operator's stop of a PROFILE mount survives a restart** (decision 0113's verdict 5 as amended 2026-12-28): the
/// operator stops the profile's mount, keeping its position or closing it (flat, it is unmounted at once), and the node
/// stops; the production boot restore over its journal hands the next core the `Snapshot`, and the profile mounts the
/// strategy again STOPPED, its policy `pause` notwithstanding, until the operator's resume runs it.
#[test]
fn an_operators_stop_of_a_profile_mount_survives_a_restart() {
    for (name, position) in
        [("keep", vike_model::UnmountPosition::Keep), ("close", vike_model::UnmountPosition::Close)]
    {
        let dir = Scratch::reserved(&format!("profile-stop-restart-{name}"));
        let handle = spawn_core(
            engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
            profile_config(&dir, Vec::new()),
        );
        handle.send_command(Command::UnmountStrategy { controller_id: "pf-a".into(), position });
        wait_for(&handle, "the operator stopped it", |s| {
            !s.mounts.iter().any(|m| m.mount_id.name() == "pf_a")
        });
        handle.shutdown_and_join();

        let tmp = Scratch::created(&format!("profile-stop-restart-{name}-tmp"));
        let journal = JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig::default(),
            snapshot_every: u64::MAX,
        };
        let restore =
            vike_core::replay::restore_for_boot::<OrderSessions>(Some(&journal), &tmp, 42, &[])
                .expect("readable");
        let again = Scratch::reserved(&format!("profile-stop-restart-{name}-2"));
        let mut config = profile_config(&again, Vec::new());
        restore.apply_to(&mut config);
        let handle = spawn_core(
            engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
            config,
        );
        // a resume of no mount brings the core to a publish and changes nothing
        handle.send_command(Command::ResumeMount { mount_id: "nonsuch".into() });
        wait_for(&handle, &format!("{name}: booted STOPPED"), |s| pf_a_listed(s, true));
        handle.send_command(Command::ResumeMount { mount_id: "pf-a".into() });
        wait_for(&handle, &format!("{name}: the resume runs it"), |s| pf_a_listed(s, false));
        handle.shutdown_and_join();
    }
}

/// Rests one labelled limit in its `on_start`, and nothing else.
struct StartsResting;

impl Strategy<LiveBroker<'_>> for StartsResting {
    fn on_start(&mut self, broker: &mut LiveBroker) {
        vike_model::OrderBroker::place(
            broker,
            SymbolId::OWN,
            "start",
            1,
            1.0,
            vike_model::OrderPlacement::Limit { price: 90.0 },
            false,
        );
    }
}

/// **An order `on_start` places replays to the same `state_hash`** (the lifecycle, decision 0305): the lazy start
/// runs at the mount's first hook, its order is journaled as any strategy order, and the replay re-applies the
/// journaled intent without running the hook. Four bare fills make the replay's base `Snapshot`; the first quote
/// starts the mount; the clean stop's `Snapshot` is the fence's target.
#[test]
fn an_order_placed_in_on_start_replays_to_the_same_state_hash() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};
    let dir = Scratch::reserved("on-start-replay");
    let t = Arc::new(AtomicI64::new(0));
    let clock: Box<dyn vike_model::Clock + Send> =
        Box::new(move || t.fetch_add(1, Ordering::Relaxed));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        clock,
        order_client_id_session: Some(("cafef00d".into(), 0)),
        strategy: Some(mount_of(vike_model::Venue::Sim, "BTCUSDT", "1m", Box::new(StartsResting))),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig {
            dir: dir.to_path_buf(),
            file: JournalFileConfig { segment_bytes: 1024 * 1024, flush_every: 8 },
            snapshot_every: 4,
        }),
        ..CoreConfig::default()
    };
    let handle = spawn_core(
        engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default()),
        config,
    );
    let sender = handle.event_sender();
    for tid in ["t0", "t1", "t2", "t3"] {
        sender.blocking_send(sim_bare_fill(tid, 1.0, 100.0)).unwrap(); // the 4th: the base Snapshot
    }
    handle.tick_sender().quote(sim_quote(100.0, 6)).unwrap();
    wait_for(&handle, "the on_start order rests", |s| s.orders.len() == 1);
    handle.shutdown_and_join();
    let out =
        vike_core::replay::replay_offline::<OrderSessions>(&dir).expect("the session replays");
    assert!(out.snaps_compared >= 1, "a fence was compared: {out:?}");
}
