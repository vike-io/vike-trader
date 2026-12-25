//! The node-wide DEFAULT mount budget (`CoreConfig::mount_budget_default`, decision 0249): the source the
//! keyed `mount_budgets` map never had. With none (the default) a mount is watched by nothing, exactly as
//! before; with one, every mount that names no key of its own latches at the stated loss on the 30 s risk
//! clock, the operator's un-latch clears and re-arms it, and a restart restores it. A keyed entry still wins. A latch
//! carried for a mount that does not run is kept only while the profile (or the runtime-mount record) names it.

use super::mount_budget::{
    budget_journal_dir, budget_mount, loss_action, one_budget, order_client_id_fill,
    reduce_only_sent,
};
use super::*;
use crate::runtime::test_support::{MOUNT_BUDGET_NOTES, order_client_id_of, said_notes};
use vike_journal::JournalSnapshotMountAttribution;

/// The budget the live mount derives from `policy.mount_loss_max = 50` (flattening by default).
fn default_budget(flatten: bool) -> MountBudget {
    MountBudget {
        max_loss: Some(50.0),
        max_notional: None,
        loss_action: loss_action(flatten),
        max_leverage: None,
    }
}

/// A node whose risk clock is armed (`venues` empty: every venue is mounted), one mount with NO key of its
/// own in `mount_budgets`, and the node-wide `default`. The mount rests an order and takes a long 1 at 100.
fn default_core(
    default: Option<MountBudget>,
    keyed: std::collections::HashMap<vike_model::MountId, MountBudget>,
    journal: Option<JournalConfig>,
) -> CoreThread<RecordingClient> {
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount("BTCUSDT")),
        mount_budgets: keyed,
        mount_budget_default: default,
        price_only: Some(PriceOnlyConfig {
            venues: Default::default(),
            sweep_interval: std::time::Duration::from_secs(30),
            max_price_age: std::time::Duration::from_secs(60),
            price_source: Default::default(),
        }),
        journal_fence_waits_out_stalls: true,
        journal,
        ..CoreConfig::default()
    };
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;
    core.drive_strategy_tick_named("sim", "BTCUSDT", 100.0, 100.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
    let order_client_id = order_client_id_of(&core, 0);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(order_client_id.as_str(), "BTCUSDT", 1, 1.0, 100.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    core.arm_boundary_timers(0);
    core
}

fn mount_id() -> String {
    vike_model::mount_id_with(None, "sim", "BTCUSDT", "1m")
}

fn unlatch(core: &mut CoreThread<RecordingClient>, id: &str) {
    core.dispatch(Ingest::Command(Command::UnlatchMount { mount_id: id.into() }));
}

fn latch_notes(core: &CoreThread<RecordingClient>) -> usize {
    said_notes(core, &MOUNT_BUDGET_NOTES.map(NoteCoreRiskId::word)).len()
}

/// ⚠ **No default budget is the path every node ran before the key: nothing is watched.** The same loss that
/// latches the budgeted mount below (a long 1 at 100 marked at 40) is not judged, the sweep is never armed
/// and no order is cancelled. The control half of every test in this file.
#[test]
fn no_default_budget_watches_nothing_on_the_clock() {
    let mut core = default_core(None, std::collections::HashMap::new(), None);
    assert!(core.rare & RARE_MOUNT_BUDGET == 0, "no budget anywhere must leave the sweep un-armed");
    assert_eq!(core.cold.mount_budget[0], None);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.drive_due_timers(30_100);
    core.drive_due_timers(61_000);
    assert!(!core.hot.mount_latched[0], "a loss of 60 is nobody's business without a budget");
    assert!(core.hot.engine.client.cancels.is_empty(), "…and nothing is cancelled");
    assert_eq!(latch_notes(&core), 0, "{:?}", core.hot.recent);
    assert_eq!(core.hot.engine.trading_state, TradingState::Active);
}

/// An INACTIVE default (no positive arm) is inert exactly like an inactive keyed entry: it never arms the
/// sweep. (The live mount never builds one — the file edge refuses a non-positive number — but the core must
/// not depend on that.)
#[test]
fn an_inactive_default_budget_arms_nothing() {
    let inert = MountBudget {
        max_loss: Some(0.0),
        max_notional: None,
        loss_action: vike_model::MountLossAction::Flatten,
        max_leverage: None,
    };
    let mut core = default_core(Some(inert), std::collections::HashMap::new(), None);
    assert!(core.rare & RARE_MOUNT_BUDGET == 0);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.drive_due_timers(30_100);
    assert!(!core.hot.mount_latched[0]);
}

/// ⚠ **A default budget latches a mount that has no key of its own, at the stated loss, on the 30 s clock —
/// between bars, once.** A long 1 at 100: marked at 60 it is 40 down (inside a budget of 50) and is not
/// latched; marked at 40 it is 60 down and the first sweep after that latches the mount, cancels its own
/// order, and (the budget flattens) sends ONE reduce-only market close of its position. The account's state
/// is not touched, and the next sweeps add nothing.
#[test]
fn a_default_budget_latches_a_keyless_mount_at_the_stated_loss_on_the_clock() {
    let mut core = default_core(Some(default_budget(true)), std::collections::HashMap::new(), None);
    assert!(core.rare & RARE_MOUNT_BUDGET != 0, "the default arms the sweep");
    assert_eq!(core.cold.mount_budget[0], Some(default_budget(true)), "the mount took the default");
    let order_client_id = order_client_id_of(&core, 0);

    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        60.0,
        25_000,
    );
    core.drive_due_timers(30_100);
    assert!(
        !core.hot.mount_latched[0],
        "a loss of 40 is inside the budget of 50: {:?}",
        core.hot.recent
    );

    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        55_000,
    );
    core.drive_due_timers(60_100);
    assert!(core.hot.mount_latched[0], "a loss of 60 is over it: {:?}", core.hot.recent);
    assert!(
        core.hot.engine.client.cancels.iter().any(|c| *c == order_client_id),
        "its own resting order is cancelled"
    );
    assert_eq!(reduce_only_sent(&core), (1, 1.0), "the budget flattens: one close of its 1");
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "a mount latch never touches the account"
    );

    core.drive_due_timers(91_000);
    assert_eq!(latch_notes(&core), 1, "fire-once: {:?}", core.hot.recent);
    assert_eq!(reduce_only_sent(&core).0, 1, "…and no second close beside the first");
}

/// The mode is the default's own: a cancel-only default cancels the mount's order and sends no close.
#[test]
fn a_cancel_only_default_cancels_and_leaves_the_position() {
    let mut core =
        default_core(Some(default_budget(false)), std::collections::HashMap::new(), None);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.drive_due_timers(30_100);
    assert!(core.hot.mount_latched[0], "{:?}", core.hot.recent);
    assert_eq!(reduce_only_sent(&core), (0, 0.0), "cancel-only sends no close");
    assert_eq!(core.hot.mount_attribution[0].size, 1.0, "the position stays for the operator");
}

/// A mount's OWN key wins over the default: a mount given a wider budget is not also held to the node's.
#[test]
fn a_keyed_budget_wins_over_the_default() {
    let keyed = one_budget(
        "BTCUSDT",
        MountBudget {
            max_loss: Some(500.0),
            max_notional: None,
            loss_action: vike_model::MountLossAction::CancelOnly,
            max_leverage: None,
        },
    );
    let mut core = default_core(Some(default_budget(true)), keyed, None);
    assert_eq!(core.cold.mount_budget[0].map(|b| b.max_loss), Some(Some(500.0)), "its own key");
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.drive_due_timers(30_100);
    assert!(
        !core.hot.mount_latched[0],
        "a loss of 60 is inside ITS budget of 500: {:?}",
        core.hot.recent
    );
}

/// ⚠ **The operator's un-latch clears a default-budget latch and re-arms it from where the mount stands**, and
/// the mount then latches again only after a further loss of the stated 50. (The finished verb of decision
/// 0239 is the clearing half of the budget this source feeds.)
#[test]
fn the_unlatch_clears_a_default_budget_latch_and_re_arms_it() {
    let mut core = default_core(Some(default_budget(true)), std::collections::HashMap::new(), None);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.drive_due_timers(30_100);
    assert!(core.hot.mount_latched[0], "{:?}", core.hot.recent);
    // The flatten fills at 40: the mount is flat, its realized PnL is -60. Its other orders end.
    let flatten = core
        .hot
        .engine
        .registry
        .iter()
        .find(|(_, mo)| mo.request.reduce_only && mo.status.is_live())
        .map(|(order_client_id, _)| vike_model::test_support::name(order_client_id))
        .expect("the flatten is out");
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(flatten.as_str(), "BTCUSDT", -1, 1.0, 40.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    let live: Vec<OrderClientId> = core
        .hot
        .engine
        .registry
        .iter()
        .filter(|(_, mo)| mo.status.is_live())
        .map(|(order_client_id, _)| vike_model::test_support::name(order_client_id))
        .collect();
    for order_client_id in &live {
        core.hot.bus.publish(
            Event::OrderRejected(vike_model::events::OrderRejected {
                cause: None,
                order_client_id: vike_model::test_support::key(order_client_id.as_str()),
                timestamp: 0,
                error: None,
            }),
            &mut core.hot.engine,
        );
    }
    assert_eq!(core.hot.mount_attribution[0].size, 0.0, "precondition, flat");
    assert_eq!(
        core.hot.mount_attribution[0].realized_pnl, -60.0,
        "precondition, the loss that latched it"
    );

    unlatch(&mut core, &mount_id());
    assert!(!core.hot.mount_latched[0], "cleared: {:?}", core.hot.recent);
    assert_eq!(core.cold.mount_loss_base[0], -60.0, "re-armed from where it stands");
    core.drive_due_timers(60_100);
    assert!(!core.hot.mount_latched[0], "not judged on its history: {:?}", core.hot.recent);
}

/// ⚠ **A restart restores a default-budget mount latched, and unlatched with its base after the verb** — the
/// latch rides the journal's `Snapshot` and the restart restores it for a mount that still has an ACTIVE budget,
/// which here is the node-wide default. Removing the default at the restart (the control) lifts the latch:
/// a latch is restored only for a mount that still has a budget.
#[test]
fn a_restart_restores_a_default_budget_latch_and_only_while_the_default_stands() {
    let dir = budget_journal_dir();
    let mut core = default_core(
        Some(default_budget(false)),
        std::collections::HashMap::new(),
        Some(JournalConfig::at(dir.to_path_buf())),
    );
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.drive_due_timers(30_100);
    assert!(core.hot.mount_latched[0], "{:?}", core.hot.recent);
    core.write_snap(30_200);
    crate::testkit::waiting_out_stalls(|| {
        core.cold.journal.get_mut().expect("journaling is on").flush()
    })
    .expect("flush");
    drop(core);

    let rows = vike_journal::Journal::read_all(&dir, &vike_model::test_support::table())
        .expect("the journal reads back")
        .iter()
        .rev()
        .find_map(|r| match r {
            vike_journal::JournalRecord::Snapshot {
                mount_attribution: mount_attribute, ..
            } => Some(mount_attribute.clone()),
            _ => None,
        })
        .expect("a Snapshot was written");
    assert!(rows.len() == 1 && rows[0].latched, "the latch rides the Snapshot: {rows:?}");

    let restart = |default: Option<MountBudget>| {
        core_with(CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(budget_mount("BTCUSDT")),
            mount_budget_default: default,
            mount_attribution: rows.clone(),
            ..CoreConfig::default()
        })
    };
    let back = restart(Some(default_budget(false)));
    assert!(back.hot.mount_latched[0], "the restart restores the latch under the same default");
    let without = restart(None);
    assert!(
        !without.hot.mount_latched[0],
        "the control: with the row removed the mount has no budget and the latch is not restored"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

fn eth_id() -> String {
    vike_model::mount_id_with(None, "sim", "ETHUSDT", "1m")
}

/// A `Snapshot` row of mount `id` saying its budget latch is spent, and nothing else.
fn latched_row(id: &str) -> JournalSnapshotMountAttribution {
    JournalSnapshotMountAttribution {
        mount_id: id.into(),
        latched: true,
        ..JournalSnapshotMountAttribution::default()
    }
}

/// A boot under the default budget, journaling into `dir`, whose journal carries `rows`: it runs `running`'s mount and
/// is told `profile` as the profile's mount ids (`CoreConfig::profile_mount_ids`).
fn profile_boot(
    dir: &std::path::Path,
    rows: Vec<JournalSnapshotMountAttribution>,
    running: &str,
    profile: &[String],
    state_dir: Option<&std::path::Path>,
) -> CoreThread<RecordingClient> {
    core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount(running)),
        mount_budget_default: Some(default_budget(false)),
        mount_attribution: rows,
        profile_mount_ids: Some(profile.iter().map(|id| id.as_str().into()).collect()),
        state_dir: state_dir.map(std::path::Path::to_path_buf),
        journal_fence_waits_out_stalls: true,
        journal: Some(JournalConfig::at(dir.to_path_buf())),
        ..CoreConfig::default()
    })
}

/// The rows of the latest `Snapshot` `core` journaled, `None` when it wrote none: what a restore hands the next boot.
fn latest_rows(
    mut core: CoreThread<RecordingClient>,
    dir: &std::path::Path,
) -> Option<Vec<JournalSnapshotMountAttribution>> {
    crate::testkit::waiting_out_stalls(|| {
        core.cold.journal.get_mut().expect("journaling is on").flush()
    })
    .expect("flush");
    drop(core);
    vike_journal::Journal::read_all(dir, &vike_model::test_support::table())
        .expect("the journal reads back")
        .iter()
        .rev()
        .find_map(|r| match r {
            vike_journal::JournalRecord::Snapshot { mount_attribution, .. } => {
                Some(mount_attribution.clone())
            }
            _ => None,
        })
}

fn latched_in(rows: &[JournalSnapshotMountAttribution], id: &str) -> bool {
    rows.iter().any(|r| r.mount_id.name() == id && r.latched)
}

/// ⚠ **A latch carried for a mount REMOVED from the profile is dropped at the boot, durably**: the boot that no longer
/// names the latched mount carries no row for it and writes its own `Snapshot` without it (no cadence needed), so a
/// restore from that `Snapshot` carries none either, and the mount added AGAIN under the same id starts unlatched.
#[test]
fn a_latch_of_a_mount_removed_from_the_profile_is_dropped_and_a_re_add_starts_unlatched() {
    let first = budget_journal_dir();
    let removed =
        profile_boot(&first, vec![latched_row(&mount_id())], "ETHUSDT", &[eth_id()], None);
    assert!(removed.carried_mount_rows().is_empty(), "removed from the profile: nothing carried");
    let rows = latest_rows(removed, &first).expect("the boot journaled the drop in a Snapshot");
    assert!(!latched_in(&rows, &mount_id()), "{rows:?}");

    // a restore from that `Snapshot`, the mount still removed
    let second = budget_journal_dir();
    let restored = profile_boot(&second, rows.clone(), "ETHUSDT", &[eth_id()], None);
    assert!(restored.carried_mount_rows().is_empty(), "the restore agrees");

    // …and the mount added again under its id: it starts unlatched
    let third = budget_journal_dir();
    let back = profile_boot(&third, rows, "BTCUSDT", &[mount_id()], None);
    assert!(!back.hot.mount_latched[0], "really removed in between: it comes back unlatched");
}

/// ⚠ **A latch carried for a profile mount that does not RUN (its file refused at the boot) is kept**: the profile still
/// names it, so every `Snapshot` carries its row, a restore keeps it, and the mount comes back latched once it runs.
/// Without a removal the boot writes no `Snapshot` of its own.
#[test]
fn a_latch_of_a_profile_mount_whose_file_was_refused_is_kept_across_a_restore() {
    let first = budget_journal_dir();
    let profile = [eth_id(), mount_id()];
    let mut refused =
        profile_boot(&first, vec![latched_row(&mount_id())], "ETHUSDT", &profile, None);
    assert_eq!(refused.carried_mount_rows(), vec![latched_row(&mount_id())], "still the profile's");
    refused.write_snap(1_000);
    let rows = latest_rows(refused, &first).expect("a Snapshot");
    assert!(latched_in(&rows, &mount_id()), "{rows:?}");

    let second = budget_journal_dir();
    let restored = profile_boot(&second, rows.clone(), "ETHUSDT", &profile, None);
    assert_eq!(restored.carried_mount_rows(), vec![latched_row(&mount_id())], "the restore agrees");
    assert!(latest_rows(restored, &second).is_none(), "nothing dropped: no boot Snapshot");

    let third = budget_journal_dir();
    let back = profile_boot(&third, rows, "BTCUSDT", &profile, None);
    assert!(back.hot.mount_latched[0], "its file runs again: it comes back latched");
}

/// **A latch carried for a RUNTIME mount is kept although no profile names it**: the runtime-mount record brings the
/// mount back after the boot (`crate::mount_topology`), which then takes its latch, as before the profile was told.
#[test]
fn a_latch_of_a_recorded_runtime_mount_is_kept_without_the_profile() {
    let journal = budget_journal_dir();
    let state = budget_journal_dir();
    let spec = crate::runtime::runtime_mount_tests::spec("rt-a");
    crate::mount_topology::upsert(&state, crate::mount_topology::MountRecord::stamped(spec, 0))
        .expect("the record is written");
    let core =
        profile_boot(&journal, vec![latched_row("rt_a")], "ETHUSDT", &[eth_id()], Some(&state));
    assert_eq!(core.carried_mount_rows(), vec![latched_row("rt_a")], "kept for its return");
}
