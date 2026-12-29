//! The operator's un-latch of one mount's budget (`Command::UnlatchMount`, decision 0239): refused in words unless
//! the mount is latched, flat and quiet; accepted, it clears the latch and re-arms the loss budget from the mount's
//! current net realized PnL; and the result rides the journal's `Snapshot`, so a restart puts the mount back UNLATCHED
//! with its new base (the latch itself is `mount_budget_latch.rs`'s subject).

use super::mount_budget::{
    budget_journal_dir, budget_mount, clock_budget_core, latched_core, live_flatten, one_budget,
    order_client_id_fill, reduce_only_sent, venue_rejects,
};
use super::*;
use crate::runtime::test_support::{listed, nested, param, said_note, said_notes, word_id};
use vike_execution::testing::cents;
use vike_order_sessions::OrderSessions;

/// The id the (controller-id-less) budget mount is published under.
fn mount_id() -> String {
    vike_model::mount_id_with(None, "sim", "BTCUSDT", "1m")
}

fn unlatch(core: &mut CoreThread<RecordingClient<OrderSessions>>, id: &str) {
    core.dispatch(Ingest::Command(Command::UnlatchMount { mount_id: id.into() }));
}

/// The refusals the ring holds (`NoteCoreRisk::MountUnlatchRefused`'s `why`), oldest first.
fn refusals(core: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<vike_errors::ErrorCode> {
    said_note(core, NoteCoreRiskId::MountUnlatchRefused.word())
        .iter()
        .map(|c| nested(c, "why"))
        .collect()
}

/// Every accepted un-latch the ring holds (its four shapes), oldest first.
fn unlatched(core: &CoreThread<RecordingClient<OrderSessions>>) -> Vec<vike_errors::ErrorCode> {
    said_notes(
        core,
        &[
            NoteCoreRiskId::MountUnlatched.word(),
            NoteCoreRiskId::MountUnlatchedNoNotional.word(),
            NoteCoreRiskId::MountUnlatchedNoLossArm.word(),
            NoteCoreRiskId::MountUnlatchedNoArms.word(),
        ],
    )
}

/// Whether `code` is the un-latch refusal `id`.
fn is(code: &vike_errors::ErrorCode, id: RefusalCoreUnlatchId) -> bool {
    code.id == word_id(id.word())
}

/// The tail of a `HoldsPosition` refusal: what is closing the position.
fn tail(code: &vike_errors::ErrorCode) -> vike_errors::ErrorCode {
    assert!(
        is(code, RefusalCoreUnlatchId::HoldsPosition),
        "still holds, once it is flat: {code:?}"
    );
    nested(code, "tail")
}

/// [`latched_core`] with its flatten FILLED at 40: the mount is flat, its realized PnL is -60 and nothing of it
/// is live. `journal` turns the command journal on.
///
/// `RecordingClient` emits no accept, so the entry and the flatten stay `Initialized` in the registry beside their
/// folded fills (a bare `Fill` moves the ledger and not the order's lifecycle): a mount with an order the registry
/// still holds live is NOT quiet and the un-latch refuses it, which is the point of that check. So the venue ends
/// them here (a rejection is the one terminal the FSM takes straight from `Initialized`), as it would have filled
/// them.
fn flat_latched_core(journal: Option<JournalConfig>) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut core = clock_budget_core(true, journal);
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        25_000,
    );
    core.drive_due_timers(30_100);
    assert!(core.hot.mount_latched[0], "precondition, latched: {:?}", core.hot.recent);
    let flatten = live_flatten(&core);
    core.hot.bus.publish(
        Event::Fill(order_client_id_fill(flatten.as_str(), "BTCUSDT", -1, 1.0, 40.0)),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();
    assert_eq!(core.hot.mount_attribution[0].size, 0.0, "precondition, flat");
    assert_eq!(
        core.hot.mount_attribution[0].realized_pnl, -60.0,
        "precondition, the loss that latched it"
    );
    let live: Vec<OrderClientId> = core
        .hot
        .engine
        .registry
        .iter()
        .filter(|(_, mo)| mo.status.is_live())
        .map(|(order_client_id, _)| vike_order_sessions::test_support::name(order_client_id))
        .collect();
    for order_client_id in &live {
        venue_rejects(&mut core, order_client_id);
    }
    assert!(
        core.hot.engine.registry.iter().all(|(_, mo)| !mo.status.is_live()),
        "precondition, quiet: no order of the mount is live"
    );
    core
}

/// One quote tick for the budgeted mount: its strategy submits one market order per hook call.
fn tick(core: &mut CoreThread<RecordingClient<OrderSessions>>) {
    core.drive_strategy_tick_named("sim", "BTCUSDT", 40.0, 40.0, 0, |s, ctx| {
        s.on_tick_quote(ctx, &quote_tick())
    });
}

/// ⚠ **The un-latch of a flat, quiet mount clears the latch and re-arms the loss budget from where the mount
/// stands.** Without a new base the sweep judges the cumulative loss that latched the mount and latches it again
/// at the next interval (the control below: the flag cleared alone). With one, the mount trades again, is not
/// judged on its history, and latches again only after a further loss of `max_loss`. The account's state and the
/// mount's orders are not touched, and the note SAYS the new base.
#[test]
fn an_unlatch_of_a_flat_quiet_mount_clears_the_latch_and_re_arms_the_loss_budget_from_where_it_stands()
 {
    // The control: the flag alone is not an un-latch, the mount latches again at the next sweep.
    let mut naive = flat_latched_core(None);
    naive.hot.mount_latched[0] = false;
    naive.drive_due_timers(60_100);
    assert!(
        naive.hot.mount_latched[0],
        "without a new base the cumulative loss of 60 latches it again: {:?}",
        naive.hot.recent
    );

    let mut core = flat_latched_core(None);
    let sent = core.hot.engine.client.submissions.len();
    tick(&mut core);
    assert_eq!(
        core.hot.engine.client.submissions.len(),
        sent,
        "latched: the mount's intent is discarded"
    );

    unlatch(&mut core, &mount_id());
    assert!(!core.hot.mount_latched[0], "cleared: {:?}", core.hot.recent);
    assert_eq!(core.cold.mount_loss_base[0], -60.0, "the base is the mount's net realized PnL");
    assert!(refusals(&core).is_empty(), "{:?}", core.hot.recent);
    let said = unlatched(&core);
    let [note] = said.as_slice() else { panic!("the operator is told: {:?}", core.hot.recent) };
    assert_eq!(cents(note, "base"), "-60.00", "the new base is named: {note:?}");
    assert_eq!(
        (cents(note, "was_loss"), cents(note, "max_loss")),
        ("60.00".to_string(), "50.00".to_string()),
        "what it counted, what it may lose: {note:?}"
    );
    assert_eq!(param(note, "mount_id"), mount_id(), "{note:?}");
    assert_eq!(
        core.hot.engine.trading_state,
        TradingState::Active,
        "an un-latch never touches the account"
    );

    tick(&mut core);
    assert_eq!(
        core.hot.engine.client.submissions.len(),
        sent + 1,
        "un-latched: the mount trades again"
    );

    // The base keeps it free at the sweeps…
    core.drive_due_timers(60_100);
    assert!(!core.hot.mount_latched[0], "not judged on its history: {:?}", core.hot.recent);
    // …a loss of 20 beyond the base does not latch it…
    core.hot.mount_attribution[0].size = 1.0;
    core.hot.mount_attribution[0].average_price = 100.0;
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        80.0,
        85_000,
    );
    core.drive_due_timers(90_100);
    assert!(
        !core.hot.mount_latched[0],
        "a further loss of 20 is inside the budget: {:?}",
        core.hot.recent
    );
    // …and one of 60 does.
    core.hot.engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        40.0,
        115_000,
    );
    core.drive_due_timers(120_100);
    assert!(
        core.hot.mount_latched[0],
        "a further loss of 60 latches it again: {:?}",
        core.hot.recent
    );
}

/// A mount that is not latched, one the node does not run and an empty id are refused in words, and nothing moves.
#[test]
fn an_unlatch_refuses_a_mount_that_is_not_latched_and_one_that_does_not_exist() {
    let mut core = clock_budget_core(false, None);
    assert!(!core.hot.mount_latched[0]);
    unlatch(&mut core, &mount_id());
    let said = refusals(&core);
    assert_eq!(said.len(), 1, "{:?}", core.hot.recent);
    assert!(is(&said[0], RefusalCoreUnlatchId::NotLatched), "nothing to clear: {said:?}");
    assert_eq!(param(&said[0], "mount_id"), mount_id(), "{said:?}");
    assert_eq!(core.cold.mount_loss_base[0], 0.0, "no base was written");

    unlatch(&mut core, "no-such-mount");
    let said = refusals(&core);
    assert!(is(&said[1], RefusalCoreUnlatchId::NoMount), "no live strategy mount: {said:?}");
    assert_eq!(
        listed(&said[1], "live"),
        [mount_id()],
        "the refusal lists the mounts that run: {said:?}"
    );
    unlatch(&mut core, "   ");
    assert!(is(&refusals(&core)[2], RefusalCoreUnlatchId::EmptyId), "{:?}", refusals(&core));
    assert!(unlatched(&core).is_empty());
}

/// The id is read the way an unmount reads it (`mount_id_with`'s sanitizing): a near miss names no mount and is
/// refused, the published spelling finds it.
#[test]
fn an_unlatch_names_the_mount_by_its_published_id_and_a_near_miss_is_refused() {
    let mut core = flat_latched_core(None);
    unlatch(&mut core, "sim-BTCUSDT-1m");
    assert_eq!(
        refusals(&core).len(),
        1,
        "`sim_BTCUSDT_1m` is not this mount's id (`sim__BTCUSDT__1m`)"
    );
    assert!(core.hot.mount_latched[0]);
    unlatch(&mut core, &mount_id());
    assert!(!core.hot.mount_latched[0], "{:?}", core.hot.recent);
}

/// ⚠ **A mount that still holds a position is refused, and the refusal says what is closing it.** A budget that
/// flattens has its close offered again when the operator asks (it is out already: none is stacked on it; it was
/// rejected: it is sent again now; the engine is halted: it waits), a cancel-only budget is closed by hand. The
/// latch stays.
#[test]
fn an_unlatch_refuses_a_mount_that_still_holds_a_position_and_says_what_is_closing_it() {
    let mut core = latched_core(true);
    assert_eq!(reduce_only_sent(&core), (1, 1.0), "the latch's own flatten");
    unlatch(&mut core, &mount_id());
    let said = refusals(&core);
    assert!(
        is(&tail(&said[0]), RefusalCoreUnlatchId::FlattenInFlight),
        "none was stacked: {said:?}"
    );
    assert!(core.hot.mount_latched[0], "the latch stays");
    assert_eq!(reduce_only_sent(&core).0, 1, "no second close beside the first");

    // The venue refused the flatten: the unlatch attempt offers it again, now.
    let first = live_flatten(&core);
    venue_rejects(&mut core, &first);
    unlatch(&mut core, &mount_id());
    let said = refusals(&core);
    assert!(
        is(&tail(&said[1]), RefusalCoreUnlatchId::FlattenSent),
        "offered again just now: {said:?}"
    );
    assert_eq!(
        reduce_only_sent(&core),
        (2, 2.0),
        "the missing quantity went out: {:?}",
        core.hot.recent
    );
    assert!(core.hot.mount_latched[0]);

    // A halted engine refuses even a close: it waits for the operator's resume.
    let second = live_flatten(&core);
    venue_rejects(&mut core, &second);
    core.hot.engine.trading_state = TradingState::Halted;
    unlatch(&mut core, &mount_id());
    assert!(
        is(&tail(&refusals(&core)[2]), RefusalCoreUnlatchId::FlattenWaits),
        "{:?}",
        refusals(&core)
    );
    assert_eq!(reduce_only_sent(&core).0, 2, "nothing was sent into a halted engine");

    // A cancel-only budget never flattens: the operator closes it by hand.
    let mut cancel_only = latched_core(false);
    unlatch(&mut cancel_only, &mount_id());
    let said = refusals(&cancel_only);
    assert!(is(&tail(&said[0]), RefusalCoreUnlatchId::CancelOnly), "closed by hand: {said:?}");
    assert_eq!(reduce_only_sent(&cancel_only), (0, 0.0), "no flatten was invented for it");
    assert!(cancel_only.hot.mount_latched[0]);

    // The operator's stop-and-close of it: its budget goes, and the core closes it now, so its words are no
    // cancel-only budget's "close it by hand"
    cancel_only.dispatch(Ingest::Command(Command::UnmountStrategy {
        controller_id: mount_id(),
        position: vike_model::UnmountPosition::Close,
    }));
    assert_eq!(reduce_only_sent(&cancel_only), (1, 1.0), "PREMISE: its close is out");
    unlatch(&mut cancel_only, &mount_id());
    let said = refusals(&cancel_only);
    assert!(
        is(&tail(&said[1]), RefusalCoreUnlatchId::UnmountClosing),
        "the core closes it for the stop-and-close: {said:?}"
    );
    assert_eq!(reduce_only_sent(&cancel_only).0, 1, "and the refusal sends nothing beside it");
}

/// A flat mount that still has a live order, or an armed conditional, is refused too: the latch cancels its
/// resting orders ONCE and a cancel the venue held back is not offered again. The order the refusal names is the
/// mount's own, and once it ends the un-latch goes through.
#[test]
fn an_unlatch_refuses_a_mount_with_a_live_order_or_an_armed_conditional() {
    let mut core = flat_latched_core(None);
    let req = vike_model::OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(10.0),
        timestamp: 31_000,
        ..Default::default()
    };
    let (order_client_ids, numbers) = core.apply_intent_numbered(
        OrderIntent::Submit(Box::new(req)),
        31_000,
        OrderCancelIntent::Unspecified,
        EngineRoute::Mount(0),
    );
    assert_eq!(order_client_ids.len(), 1, "precondition: one order out");
    for &order in &numbers {
        core.own_order_client_id(order, 0, None);
    }
    #[cfg(debug_assertions)]
    let mark = vike_order_sessions::parses_on_this_thread();
    unlatch(&mut core, &mount_id());
    // the mount's live orders are judged by their keys: the one it names is rendered for the words, never parsed back
    #[cfg(debug_assertions)]
    assert_eq!(vike_order_sessions::parses_on_this_thread(), mark, "no order id parsed");
    let said = refusals(&core);
    assert!(is(&said[0], RefusalCoreUnlatchId::LiveOrdersNamed), "{said:?}");
    assert_eq!(
        (param(&said[0], "live"), param(&said[0], "first"), param(&said[0], "arms")),
        ("1".to_string(), order_client_ids[0].as_str().to_string(), "0".to_string()),
        "{said:?}"
    );
    assert!(core.hot.mount_latched[0]);

    venue_rejects(&mut core, &order_client_ids[0]);
    let arm1 = vike_order_sessions::test_support::key("arm-1");
    core.cold.emulated.with(&mut core.rare, |e| {
        e.cond_engine.insert(
            arm1,
            OrderEmulationArmRoute {
                engine: 0,
                mount: Some(0),
                reduce_only: false,
                covered: false,
                rearms: 0,
                id: None,
                named: None,
            },
        )
    });
    unlatch(&mut core, &mount_id());
    let said = refusals(&core);
    assert!(is(&said[1], RefusalCoreUnlatchId::LiveOrders), "{said:?}");
    assert_eq!(
        (param(&said[1], "live"), param(&said[1], "arms")),
        ("0".into(), "1".into()),
        "{said:?}"
    );
    assert!(core.hot.mount_latched[0]);

    core.cold.emulated.with(&mut core.rare, |e| e.cond_engine.clear());
    unlatch(&mut core, &mount_id());
    assert!(!core.hot.mount_latched[0], "quiet at last: {:?}", core.hot.recent);
}

/// An un-latch of a budget with no loss arm says so (it re-arms nothing it does not have), and keeps the notional
/// cap, which judges the open exposure and has no history.
#[test]
fn an_unlatch_of_a_notional_only_budget_says_it_has_no_loss_arm() {
    let mut core = core_with(CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(budget_mount("BTCUSDT")),
        mount_budgets: one_budget(
            "BTCUSDT",
            MountBudget {
                max_loss: None,
                max_notional: Some(500.0),
                loss_action: vike_model::MountLossAction::CancelOnly,
                max_leverage: None,
            },
        ),
        ..CoreConfig::default()
    });
    core.hot.mount_latched[0] = true;
    unlatch(&mut core, &mount_id());
    assert!(!core.hot.mount_latched[0], "{:?}", core.hot.recent);
    let said = said_note(&core, NoteCoreRiskId::MountUnlatchedNoLossArm.word());
    let [note] = said.as_slice() else { panic!("said, with no loss arm: {:?}", core.hot.recent) };
    assert_eq!(cents(note, "max_notional"), "500.00", "its notional cap: {note:?}");
    assert_eq!(unlatched(&core).len(), 1);
}

/// ⚠ **The un-latch rides the journal's `Snapshot` and a restart puts the mount back UNLATCHED with its new base.**
/// It writes no `Command` record of its own (a new journaled variant is one a build from before it cannot parse): the
/// `Snapshot` it writes at once carries `latched` (absent now) and `loss_base`. The control: the same restart WITHOUT
/// the base would latch the mount again at its first sweep.
#[test]
fn the_unlatch_rides_the_snap_and_a_restart_restores_the_mount_unlatched_with_its_base() {
    let dir = budget_journal_dir();
    let mut core = flat_latched_core(Some(JournalConfig::at(dir.to_path_buf())));
    unlatch(&mut core, &mount_id());
    assert!(!core.hot.mount_latched[0], "{:?}", core.hot.recent);
    crate::testkit::waiting_out_stalls(|| {
        core.cold.journal.get_mut().expect("journaling is on").flush()
    })
    .expect("flush");
    drop(core);

    let records =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table())
            .expect("the journal reads back");
    assert!(
        !records.iter().any(|r| matches!(
            r,
            vike_journal::JournalRecord::Command {
                message: Ingest::Command(Command::UnlatchMount { .. }),
                ..
            }
        )),
        "no Command record: the Snapshot is the durable half"
    );
    let rows = records
        .iter()
        .rev()
        .find_map(|r| match r {
            vike_journal::JournalRecord::Snapshot {
                mount_attribution: mount_attribute, ..
            } => Some(mount_attribute.clone()),
            _ => None,
        })
        .expect("the un-latch wrote a Snapshot");
    assert_eq!(rows.len(), 1, "one live mount: {rows:?}");
    assert!(!rows[0].latched, "no longer latched: {rows:?}");
    assert_eq!(rows[0].loss_base, -60.0, "the new base rides the Snapshot: {rows:?}");
    assert_eq!(rows[0].realized_pnl, -60.0, "…beside the ledger it always carried");

    let restart = |rows: Vec<vike_journal::JournalSnapshotMountAttribution>| {
        core_with(CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(budget_mount("BTCUSDT")),
            mount_budgets: one_budget(
                "BTCUSDT",
                MountBudget {
                    max_loss: Some(50.0),
                    max_notional: None,
                    loss_action: vike_model::MountLossAction::Flatten,
                    max_leverage: None,
                },
            ),
            mount_attribution: rows,
            ..CoreConfig::default()
        })
    };
    let mut back = restart(rows.clone());
    assert!(!back.hot.mount_latched[0], "the restart restores the mount unlatched");
    assert_eq!(back.cold.mount_loss_base[0], -60.0, "…with its base");
    back.sweep_mount_budgets(60_000);
    assert!(!back.hot.mount_latched[0], "and the first sweep does not latch it on its history");

    // The control: a row without the base (a build from before the key) judges the whole history.
    let mut without = rows;
    without[0].loss_base = 0.0;
    let mut naive = restart(without);
    naive.sweep_mount_budgets(60_000);
    assert!(
        naive.hot.mount_latched[0],
        "without the base the restart latches it again: {:?}",
        naive.hot.recent
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A runtime unmount forgets the base with the slot, and a mount of the same id starts from none.
#[test]
fn an_unmount_resets_the_loss_base_of_its_slot() {
    let mut core = flat_latched_core(None);
    unlatch(&mut core, &mount_id());
    assert_eq!(core.cold.mount_loss_base[0], -60.0);
    core.dispatch(Ingest::Command(Command::UnmountStrategy {
        controller_id: mount_id(),
        position: vike_model::UnmountPosition::Keep,
    }));
    assert_eq!(
        core.cold.mount_loss_base[0], 0.0,
        "the tombstone keeps no base: {:?}",
        core.hot.recent
    );
    assert!(!core.hot.mount_latched[0]);
}
