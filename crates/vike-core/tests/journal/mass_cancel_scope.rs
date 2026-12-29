//! **A mount's `mass_cancel` clears only what the mount owns** (`crates/vike-core/src/runtime/cold/exit.rs`'s
//! `lower_mass_cancel`): the core-held stores (held bracket exits, armed conditionals) are keyed by the EXCHANGE, so
//! the venue-wide clear a strategy's pull used to run stripped ANOTHER account's protective exits and stops on the
//! same pair. Two accounts on one venue and symbol: the DEFAULT account holds a bracket's held exits and an armed
//! stop, and a mount on the other account pulls. The default's protection survives, live and after a refold, as it
//! does when the other account did not start (decision 0305's ruling 3: its mount runs halted on a placeholder, and
//! its pull acts on nothing and is not journaled).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use crate::scratch::Scratch;

use vike_core::replay::{RestoreOutcome, restore_for_boot};
use vike_core::testkit::mount_of;
use vike_core::{CoreConfig, LiveBroker, spawn_core_multi};
use vike_execution::testing::{RecordingClient, engine_on};
use vike_execution::{Command, CoreSnapshot};
use vike_journal::{JournalRecord, JournalSnapshotContingency, JournalSnapshotOrderEmulationArm};
use vike_marketdata::TickQuote;
use vike_model::accounts::account_keys::{AccountLabel, AccountNamed};
use vike_model::{ConditionalIntent, OrderIntent};
use vike_model::{OrderBracket, Strategy};

use crate::kit::engines::sim_engine;
use crate::kit::events::sim_quote;
use crate::kit::handle::wait_for;
use crate::kit::journal::{copy_journal_files_once, counter_clock, journal_at, records};

/// On its first quote tick it protects (a bracket, whose two exits the core holds, and a sell stop it arms); on
/// every later one it pulls (`mass_cancel`). `ticks` counts the ticks it heard.
struct ProtectsThenPulls(Arc<AtomicUsize>);

impl Strategy<LiveBroker<'_>> for ProtectsThenPulls {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
            broker.submit_bracket(1, 1.0, Some(90.0), 80.0, 120.0);
            broker.submit_stop(-1, 1.0, 85.0);
        } else {
            broker.mass_cancel();
        }
    }
}

/// The ALT account's mount, under its own controller id (the default account's protection is the operator's).
fn alt_mount(ticks: &Arc<AtomicUsize>) -> vike_core::Mount {
    let mut mount = mount_of(
        vike_model::Venue::Sim,
        "BTCUSDT",
        "1m",
        Box::new(ProtectsThenPulls(Arc::clone(ticks))),
    );
    mount.account = Some(AccountLabel::parse("ALT").unwrap());
    mount.controller_id = Some("alt-puller".into());
    mount
}

/// The operator's protection of the DEFAULT account: a bracket (its entry rests at 90, its stop-loss and
/// take-profit are held) and an armed sell stop at 84.
fn protect_the_default(handle: &vike_core::CoreHandle) {
    handle.send_command(Command::Order(OrderIntent::Bracket(Box::new(OrderBracket {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        entry_price: Some(90.0),
        stop_loss: 81.0,
        take_profit: 121.0,
        account: Some(AccountLabel::Default),
        order_client_id: None,
    }))));
    handle.send_command(Command::Order(OrderIntent::ArmConditional(ConditionalIntent {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        price: Some(84.0),
        trail: None,
        trigger_by: None,
        kind_terms: None,
        account: Some(AccountLabel::Default),
    })));
}

/// The default account's held exits (the operator's stop-loss at 81 and take-profit at 121) among `held`.
fn default_exits(held: &[JournalSnapshotContingency]) -> usize {
    held.iter()
        .filter_map(|c| c.held_request.as_ref())
        .filter(|r| r.trigger_price == Some(81.0) || r.price == Some(121.0))
        .count()
}

/// The operator's armed stop (no mount armed it) among `arms`, and the mount's.
fn arms_by_owner(arms: &[JournalSnapshotOrderEmulationArm]) -> (usize, usize) {
    let operators = arms.iter().filter(|a| a.mount_id.is_none()).count();
    (operators, arms.len() - operators)
}

/// The last `Snapshot` of `recs`: its contingency legs and its armed conditionals.
fn last_books(
    recs: &[JournalRecord],
) -> (Vec<JournalSnapshotContingency>, Vec<JournalSnapshotOrderEmulationArm>) {
    recs.iter()
        .rev()
        .find_map(|r| match r {
            JournalRecord::Snapshot { contingencies, order_emulation_arms, .. } => {
                Some((contingencies.clone(), order_emulation_arms.clone()))
            }
            _ => None,
        })
        .expect("the run wrote a Snapshot")
}

fn config(dir: &Scratch, strategy: vike_core::Mount) -> CoreConfig {
    CoreConfig {
        seed_cash: 1_000.0,
        clock: counter_clock(),
        // a v1 session the boot switches off (decision 0270): the switch's `Snapshot` is the refold's base
        order_client_id_session: Some(("cafef00d".into(), 0)),
        order_client_id_switch: true,
        journal_fence_waits_out_stalls: true,
        journal: Some(journal_at(dir, 1 << 20, 1_000)),
        strategy: Some(strategy),
        ..CoreConfig::default()
    }
}

/// **The other account RUNS**: its mount protects, then pulls. Its own held exits and stop go; the default account's
/// exits and stop stay, in the live core's exit `Snapshot` and in a crash restart's refold of the same journal.
#[test]
fn a_mounts_mass_cancel_leaves_the_other_accounts_held_exits_and_stops_live_and_after_a_refold() {
    let dir = Scratch::reserved("mass-cancel-scope-running");
    let crash = Scratch::reserved("mass-cancel-scope-running-crash");
    let tmp = Scratch::created("mass-cancel-scope-running-tmp");
    let ticks = Arc::new(AtomicUsize::new(0));
    let mut alt = engine_on(Venue::Sim, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    alt.route_key = vike_execution::testing::account_key("sim#ALT");
    let handle =
        spawn_core_multi(sim_engine(), vec![(1_000.0, alt)], config(&dir, alt_mount(&ticks)));
    protect_the_default(&handle);
    let protected = |s: &CoreSnapshot, exits: usize, arms: usize| {
        s.held_exits.len() == exits && s.emulated_orders.len() == arms
    };
    wait_for(&handle, "the default's protection", |s| protected(s, 2, 1));
    handle.tick_sender().quote(sim_quote(100.0, 2)).unwrap();
    wait_for(&handle, "the ALT mount's own protection", |s| protected(s, 4, 2));
    handle.tick_sender().quote(sim_quote(100.5, 3)).unwrap();
    let pulled = |recs: &[JournalRecord]| {
        recs.iter().any(|r| {
            matches!(
                r,
                JournalRecord::StrategySubmit { intent: OrderIntent::MassCancel { .. }, .. }
            )
        })
    };
    copy_journal_files_once(&dir, &crash, "the ALT mount's pull", pulled);
    handle.shutdown_and_join();
    assert!(ticks.load(Ordering::SeqCst) >= 2, "the mount protected, then pulled");

    // live: the exit `Snapshot` holds the default's protection and none of the ALT mount's
    let (held, arms) = last_books(&records(&dir));
    let held: Vec<_> = held.into_iter().filter(|c| c.held_request.is_some()).collect();
    assert_eq!(held.len(), 2, "only the default's exits stay held: {held:?}");
    assert_eq!(default_exits(&held), 2, "they are the default's: {held:?}");
    assert_eq!(
        arms_by_owner(&arms),
        (1, 0),
        "the operator's stop stays, the mount's went: {arms:?}"
    );

    // after a refold of the crash copy (the tail holds the pull): the same books
    let restore =
        restore_for_boot::<OrderSessions>(Some(&journal_at(&crash, 1 << 20, 1_000)), &tmp, 42, &[])
            .expect("readable");
    assert_eq!(restore.outcome(), &RestoreOutcome::Full, "{:?}", restore.notes());
    let held: Vec<_> =
        restore.contingencies().iter().filter(|c| c.held_request.is_some()).cloned().collect();
    assert_eq!(default_exits(&held), 2, "the default's exits come back: {held:?}");
    assert_eq!(held.len(), 2, "and only they: {held:?}");
    assert_eq!(arms_by_owner(restore.conditionals()), (1, 0), "{:?}", restore.conditionals());
}

/// **The other account did NOT start**: its mount runs halted on the placeholder and pulls. It acts on nothing (the
/// placeholder holds no order, and no core-held order is cleared) and is not journaled, so the default's
/// protection stays live and the whole journal refolds to the live digest.
#[test]
fn a_placeholder_mounts_mass_cancel_acts_on_nothing_and_is_not_journaled() {
    let dir = Scratch::reserved("mass-cancel-scope-placeholder");
    let ticks = Arc::new(AtomicUsize::new(1)); // past its first tick: every tick pulls
    let mut cfg = config(&dir, alt_mount(&ticks));
    cfg.not_running = vec![vike_execution::ArmingNotRunningView {
        account: AccountNamed::of("sim", AccountLabel::parse("ALT").unwrap()),
        tier: None,
        reason: "no credentials".to_string(),
        block: Some(vike_model::ArmingBlock::NoCredentials),
        refusal_id: None,
    }];
    let placeholder = vike_core::not_running_placeholder(
        RecordingClient::<OrderSessions>::default(),
        vike_execution::testing::account_key("sim#ALT"),
        "BTCUSDT",
    );
    let handle = spawn_core_multi(sim_engine(), vec![(0.0, placeholder)], cfg);
    protect_the_default(&handle);
    wait_for(&handle, "the default's protection", |s| {
        s.held_exits.len() == 2 && s.emulated_orders.len() == 1
    });
    handle.tick_sender().quote(sim_quote(100.0, 2)).unwrap();
    crate::kit::handle::poll_within(std::time::Duration::from_secs(10), "the pull", || {
        ticks.load(Ordering::SeqCst) >= 2
    });
    handle.shutdown_and_join();

    let recs = records(&dir);
    let journaled = recs.iter().any(|r| {
        matches!(r, JournalRecord::StrategySubmit { intent: OrderIntent::MassCancel { .. }, .. })
    });
    assert!(!journaled, "a pull that acts on nothing is not journaled");
    let (held, arms) = last_books(&recs);
    assert_eq!(default_exits(&held), 2, "the default's exits stay held: {held:?}");
    assert_eq!(arms_by_owner(&arms), (1, 0), "the operator's stop stays armed: {arms:?}");
    vike_core::replay::replay_offline::<OrderSessions>(&dir)
        .expect("the refold reaches the live digest");
}
