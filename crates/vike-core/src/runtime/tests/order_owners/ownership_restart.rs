//! Ownership across a restart: by mount id, through a missing, resurrected or unmounted mount, the ledger, and the file over the journal.

use super::*;
use crate::runtime::runtime_mount_tests::{
    ShareOrders, place, share_orders, sharer_factory, ticket, trade,
};
use crate::runtime::test_support::{MOUNT_BUDGET_NOTES, param, said_note, said_notes};

/// Whether the boot said mount `mount` is not mounted and its restored orders wait for it (`ORDER OWNERS HELD`).
fn owners_held<C: ExecutionClient>(core: &CoreThread<C>, mount: &str) -> bool {
    let held = [NoteCoreRestoreId::OwnersHeld.word(), NoteCoreRestoreId::OwnersHeldLedger.word()];
    said_notes(core, &held).iter().any(|code| param(code, "mount") == mount)
}

/// 1 — **The restart.** Mount B rests an order; the process restarts with the same profile; the
/// order's fill reaches B's `on_fill` and B's ledger, and A hears nothing.
#[test]
fn a_resting_orders_fill_after_a_restart_reaches_the_mount_that_placed_it() {
    let dir = Scratch::reserved("vco-owners-restart");
    let (na, nb, h) = (cell(), cell(), heard());
    let mut first = assembled(config_on(
        &dir,
        vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)],
    ));
    let order_client_id = quote(&mut first, &nb, 1);
    drop(first);

    let mut second = assembled(config_on(
        &dir,
        vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)],
    ));
    assert_eq!(
        second.mount_of_name(&order_client_id),
        Some(1),
        "B owns its pre-restart order again"
    );
    fill(&mut second, &order_client_id, 1, 1.0, 100.0);

    assert_eq!(h.lock().unwrap().clone(), vec![("B", 1.0)], "only B hears its order's fill");
    assert_eq!(second.hot.mount_attribution[1].size, 1.0, "the fill folded into B's ledger");
    assert_eq!(
        second.hot.mount_attribution[0].size.to_bits(),
        0.0_f64.to_bits(),
        "A's ledger is untouched"
    );
}

/// 2 — **Slot indices are not identities.** The profile lists the mounts the other way round after
/// the restart; ownership follows the mount ID, so B (now slot 0) still gets its fill.
#[test]
fn ownership_follows_the_mount_id_when_the_profile_is_reordered() {
    let dir = Scratch::reserved("vco-owners-reorder");
    let (na, nb, h) = (cell(), cell(), heard());
    let mut first = assembled(config_on(
        &dir,
        vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)],
    ));
    let order_client_id = quote(&mut first, &nb, 1);
    drop(first);

    let mut second = assembled(config_on(
        &dir,
        vec![owner("B", "maker-b", &nb, &h), owner("A", "maker-a", &na, &h)],
    ));
    assert_eq!(second.hot.mount_ids.slot_name(0), "maker_b");
    assert_eq!(
        second.mount_of_name(&order_client_id),
        Some(0),
        "B is slot 0 now, and owns its order"
    );
    fill(&mut second, &order_client_id, 1, 1.0, 100.0);

    assert_eq!(h.lock().unwrap().clone(), vec![("B", 1.0)]);
    assert_eq!(second.hot.mount_attribution[0].size, 1.0, "B's ledger, on B's new slot");
}

/// 3 — **A mount dropped from the profile keeps its ownership waiting.** After the restart no
/// mount of B's id exists: B's entries are held (a recent-events note says so), the file keeps
/// them, and a fill on the pair reaches nobody. A later RUNTIME mount of B's id takes them back —
/// the resting order AND the ledger — and the next fill reaches it.
#[test]
fn a_mount_missing_at_boot_keeps_its_entries_until_a_mount_of_its_id_arrives() {
    let dir = Scratch::reserved("vco-owners-missing-mount");
    let (na, nb, h) = (cell(), cell(), heard());
    let mut first = assembled(config_on(
        &dir,
        vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)],
    ));
    let bought = quote(&mut first, &nb, 1);
    fill(&mut first, &bought, 1, 1.0, 100.0);
    let resting = quote(&mut first, &nb, -1);
    assert_ne!(resting, bought, "a second order rests");
    drop(first);
    h.lock().unwrap().clear();

    let step = Arc::new(TestMutex::new(Step::Idle));
    let rt_heard: Heard = heard();
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut config = config_on(&dir, Vec::new());
    config.strategy_factory = Some(quoter_factory("RT", &step, &rt_heard, None, &loaded));
    let mut second = assembled(config);

    let held = second
        .cold
        .pending_owners
        .get(vike_model::MountId::new("maker_b"))
        .expect("B's entries wait for B");
    assert!(
        second.cold.restored_orders.values().any(|(o, s)| o.order_client_id == resting
            && *s
                == crate::runtime::cold::restore::OrderStageRestore::AwaitsMount {
                    adopted: false
                }),
        "the resting order is held"
    );
    assert_eq!(held.ledger.as_ref().map(|l| l.size), Some(1.0), "and B's ledger with it");
    assert!(owners_held(&second, "maker_b"), "recent: {:?}", second.cold.recent_notes);
    let on_disk = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
    assert!(on_disk.contains(resting.as_str()), "the file keeps the entry");

    fill(&mut second, &resting, -1, 0.4, 110.0);
    assert!(rt_heard.lock().unwrap().is_empty() && h.lock().unwrap().is_empty(), "nobody heard it");

    second.dispatch(mount_command(spec("maker-b")));
    let bound = said_note(&second, NoteCoreMountId::OwnersBound.word());
    assert_eq!(
        bound.iter().map(|c| (param(c, "mount"), param(c, "held"))).collect::<Vec<_>>(),
        [("maker_b".to_string(), "2".to_string())],
        "recent: {:?}",
        second.hot.recent
    );
    assert!(second.cold.pending_owners.is_empty());
    assert_eq!(second.mount_of_name(&resting), Some(0), "the runtime mount owns it");
    assert_eq!(second.hot.mount_attribution[0].size, 1.0, "and holds B's restored ledger");

    fill(&mut second, &resting, -1, 0.6, 111.0);
    assert_eq!(rt_heard.lock().unwrap().clone(), vec![("RT", 0.6)], "the next fill reaches it");
    let left = second.hot.mount_attribution[0].size;
    assert!((left - 0.4).abs() < 1e-12, "1.0 restored − 0.6 sold = 0.4, got {left}");
}

/// 4 — **A resurrected runtime mount gets its ownership.** The composition root resurrects a
/// runtime mount by sending `Command::MountStrategy` after the core spawned
/// (`resurrect_runtime_mounts`); that mount is bound to the orders it rested before the restart.
#[test]
fn a_resurrected_runtime_mount_takes_back_its_resting_orders() {
    let dir = Scratch::reserved("vco-owners-resurrect");
    let step = Arc::new(TestMutex::new(Step::Quote));
    let rt_heard: Heard = heard();
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut config = config_on(&dir, Vec::new());
    config.strategy_factory = Some(quoter_factory("RT", &step, &rt_heard, None, &loaded));
    let mut first = assembled(config);
    first.dispatch(mount_command(spec("rt-b")));
    first.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id =
        first.hot.engine.client.submissions.last().expect("quoted").order_client_id;
    drop(first);

    *step.lock().unwrap() = Step::Idle;
    let mut config = config_on(&dir, Vec::new());
    config.strategy_factory = Some(quoter_factory("RT", &step, &rt_heard, None, &loaded));
    let mut second = assembled(config);
    assert!(owners_held(&second, "rt_b"), "recent: {:?}", second.cold.recent_notes);
    second.dispatch(mount_command(spec("rt-b"))); // what `resurrect_runtime_mounts` sends
    assert_eq!(second.mount_of_name(&vike_model::test_support::name(order_client_id)), Some(0));
    fill(&mut second, &vike_model::test_support::name(order_client_id), 1, 1.0, 100.0);

    assert_eq!(rt_heard.lock().unwrap().clone(), vec![("RT", 1.0)]);
    assert_eq!(second.hot.mount_attribution[0].size, 1.0);
}

/// 5 — **An explicit unmount forgets once nothing of the mount is left** (decision 0113's verdict 5 as amended
/// 2026-12-22). A FLAT mount is stopped with its quote resting; once the quote's cancel lands the file carries an
/// `unmount`, and a reload hands back nothing of that mount: a later mount of the same id must not inherit a removed
/// strategy's orders.
#[test]
fn an_explicit_unmount_forgets_the_mounts_ownership() {
    let dir = Scratch::reserved("vco-owners-unmount");
    let step = Arc::new(TestMutex::new(Step::Quote));
    let rt_heard: Heard = heard();
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut config = config_on(&dir, Vec::new());
    config.strategy_factory = Some(quoter_factory("RT", &step, &rt_heard, None, &loaded));
    let mut first = assembled(config);
    first.dispatch(mount_command(spec("rt-b")));
    first.drive_strategy_feed_status(vike_model::Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id =
        first.hot.engine.client.submissions.last().expect("quoted").order_client_id;
    // the venue rests it (a cancel lands only on an accepted order; `OrderSubmitted` first, `apply.rs`'s note)
    first.dispatch(Ingest::Event(Event::OrderSubmitted(OrderSubmitted {
        order_client_id,
        timestamp: 0,
    })));
    first.dispatch(Ingest::Event(Event::OrderAccepted(OrderAccepted {
        order_client_id,
        venue_order_id: Some("v-rt-b".to_string().into()),
        timestamp: 0,
    })));
    first.dispatch(unmount_command("rt-b"));
    first.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id,
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    // its end delivered, as the run loop's drain does after `dispatch` (the `fill` helper's call)
    first.dispatch_applied_fills();
    drop(first);

    let on_disk = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
    assert!(on_disk.contains("\"kind\":\"unmount\""), "the unmount is on disk: {on_disk}");
    let reloaded = OrderOwnerLog::in_state_dir(&dir).start(NOW);
    assert!(
        reloaded.order_client_ids.iter().all(|o| o.mount_id.name() != "rt_b"),
        "no ownership of rt_b: {reloaded:?}"
    );
    assert!(reloaded.ledgers.iter().all(|(m, _)| m.name() != "rt_b"), "no ledger of rt_b");
}

/// 5b — **A forced close of a share is on disk.** A runtime mount fills 1, the venue liquidates it; the share it
/// folded is the ledger line the next boot reads: flat, not the 1 it held before the liquidation.
#[test]
fn a_forced_close_of_a_share_is_on_disk_after_a_restart() {
    let dir = Scratch::reserved("vco-owners-forced-close");
    let step = Arc::new(TestMutex::new(Step::Quote));
    let rt_heard: Heard = heard();
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut config = config_on(&dir, Vec::new());
    config.strategy_factory = Some(quoter_factory("RT", &step, &rt_heard, None, &loaded));
    let mut first = assembled(config);
    first.dispatch(mount_command(spec("rt-b")));
    first.drive_strategy_feed_status(Venue::Sim, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id =
        first.hot.engine.client.submissions.last().expect("quoted").order_client_id;
    fill(&mut first, &vike_model::test_support::name(order_client_id), 1, 1.0, 100.0);
    assert_eq!(first.hot.mount_attribution[0].size, 1.0, "the mount holds 1");
    let liquidated = vike_model::events::PositionLiquidated {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        position_side: vike_model::events::PositionSide::Both,
        qty: 0.0,
        liquidation_price: 90.0,
        fee: 0.0,
        timestamp: NOW,
        trade_id: Some("liq-1".into()),
        route_key: None,
        fee_currency: None,
    };
    first.dispatch(Ingest::Event(Event::PositionLiquidated(liquidated)));
    drop(first);

    let reloaded = OrderOwnerLog::in_state_dir(&dir).start(NOW);
    let share = reloaded.ledgers.iter().find(|(m, _)| m.name() == "rt_b").map(|(_, l)| l.size);
    assert_eq!(share, Some(0.0), "the liquidated share is flat on disk: {reloaded:?}");
}

/// 6 — **Ledger continuity.** B is long 1 at 100 before the restart and rests a sell at 110. After
/// the restart the sell's fill closes B FLAT with a realized 10 — not short 1 from zero — and a
/// notional budget of 50 does NOT latch: an un-restored ledger would read short 1 at 110 (notional
/// 110) and latch B for a position it does not have.
#[test]
fn a_restored_ledger_closes_flat_and_trips_no_budget_latch() {
    let dir = Scratch::reserved("vco-owners-ledger");
    let (na, nb, h) = (cell(), cell(), heard());
    let mut first = assembled(config_on(
        &dir,
        vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)],
    ));
    let bought = quote(&mut first, &nb, 1);
    fill(&mut first, &bought, 1, 1.0, 100.0);
    let selling = quote(&mut first, &nb, -1);
    assert_ne!(selling, bought, "a second order rests");
    drop(first);

    let mut config =
        config_on(&dir, vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)]);
    config.mount_budgets.insert(
        vike_model::MountId::new("maker_b"),
        MountBudget {
            max_loss: None,
            max_notional: Some(50.0),
            loss_action: vike_model::MountLossAction::CancelOnly,
            max_leverage: None,
        },
    );
    let mut second = assembled(config);
    assert_eq!(second.hot.mount_attribution[1].size, 1.0, "B's long is restored");
    assert_eq!(second.hot.mount_attribution[1].average_price, 100.0);

    fill(&mut second, &selling, -1, 1.0, 110.0);
    assert_eq!(second.hot.mount_attribution[1].size, 0.0, "the sell closed B flat");
    assert_eq!(second.hot.mount_attribution[1].realized_pnl, 10.0, "and realized (110 − 100) × 1");

    second.dispatch(Ingest::BarClose(BarUpdate {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: vike_marketdata::test_support::bar_interval("1m"),
        bar: Bar {
            timestamp: 60_000,
            open: 110.0,
            high: 110.0,
            low: 110.0,
            close: 110.0,
            volume: 1.0,
            symbol: None,
        },
        sides: None,
        lane: vike_execution::SeriesLaneNo::NONE,
    }));
    assert!(!second.hot.mount_latched[1], "no budget latch: recent {:?}", second.hot.recent);
    assert!(
        said_notes(&second, &MOUNT_BUDGET_NOTES.map(NoteCoreRiskId::word)).is_empty(),
        "recent {:?}",
        second.hot.recent
    );
}

/// 7 — **The FILE wins over the journal** (decision 0127, amending decision 0113's verdict 4).
/// With `CoreConfig::journal_orders` naming another owner for B's order and `mount_attribution` carrying
/// ledgers for both mounts, the file's owner and the file's ledger are applied, the journal fills
/// only the ledger the file does not have (A never filled, so the file holds none for it), the
/// conflict is noted, and the file still records this session's orders.
#[test]
fn the_file_wins_over_the_journal_for_ownership_and_ledgers() {
    let dir = Scratch::reserved("vco-owners-file-wins");
    let (na, nb, h) = (cell(), cell(), heard());
    let mut first = assembled(config_on(
        &dir,
        vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)],
    ));
    let order_client_id = quote(&mut first, &nb, 1);
    fill(&mut first, &order_client_id, 1, 0.5, 100.0);
    drop(first);

    let mut config =
        config_on(&dir, vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)]);
    config.journal_orders = vec![OrderOwnerCandidate {
        order_client_id: order_client_id.clone(),
        mount_id: "maker_a".into(),
        ..OrderOwnerCandidate::default()
    }];
    let ledger = |mount_id: &str, size: f64| vike_journal::JournalSnapshotMountAttribution {
        mount_id: mount_id.into(),
        size,
        average_price: 1.0,
        realized_pnl: 0.0,
        commissions_paid: 0.0,
        ..vike_journal::JournalSnapshotMountAttribution::default()
    };
    config.mount_attribution = vec![ledger("maker_a", 3.0), ledger("maker_b", 5.0)];
    let mut second = assembled(config);
    assert_eq!(
        second.mount_of_name(&order_client_id),
        Some(1),
        "the file's owner (B), not the journal's"
    );
    assert_eq!(
        second.hot.mount_attribution[1].size.to_bits(),
        0.5_f64.to_bits(),
        "the file's B ledger"
    );
    assert_eq!(
        second.hot.mount_attribution[0].size, 3.0,
        "the journal fills A's, which the file lacks"
    );
    let conflict = said_note(&second, NoteCoreRestoreId::OwnerConflict.word());
    assert!(!conflict.is_empty(), "recent {:?}", second.cold.recent_notes);
    assert!(second.restored_has(&order_client_id), "and the file's entry is restored");
    assert!(second.cold.pending_owners.is_empty());
    let next = quote(&mut second, &na, 1);
    drop(second);
    assert!(
        std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap().contains(next.as_str()),
        "the file still records this session's orders"
    );
}

/// 7b — **An order client id only the journal knows fills the gap the file left.** It is owned by the mount the
/// journal names, restored with the journal's facts (and its price, for the adoption), and
/// recorded into the file so the next boot knows it without the journal.
#[test]
fn a_journal_only_order_client_id_fills_the_gap_the_file_left() {
    let dir = Scratch::reserved("vco-owners-journal-gap");
    let (na, nb, h) = (cell(), cell(), heard());
    let mut config =
        config_on(&dir, vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)]);
    config.journal_orders = vec![OrderOwnerCandidate {
        order_client_id: "j-1".into(),
        mount_id: "maker_b".into(),
        venue: Some(vike_model::Venue::Sim),
        symbol: Some("BTCUSDT".into()),
        account: None,
        price: Some(101.5),
        ..OrderOwnerCandidate::default()
    }];
    let second = assembled(config);
    assert_eq!(second.mount_of_name(&oid("j-1")), Some(1), "B owns it");
    let held = second.restored_named(&oid("j-1")).expect("a restored entry, like a file one");
    assert_eq!(held.price, Some(101.5), "with the journal's price");
    assert_eq!(held.venue, Some(vike_model::Venue::Sim));
    let from_journal =
        [NoteCoreRestoreId::OwnersFromJournal.word(), NoteCoreRestoreId::OwnersNoFile.word()];
    assert!(
        !said_notes(&second, &from_journal).is_empty(),
        "recent {:?}",
        second.cold.recent_notes
    );
    drop(second);
    let text = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
    assert!(text.contains("\"j-1\"") && text.contains("maker_b"), "recorded into the file: {text}");
}

/// 7c — **A journal-only order client id of a mount that is not mounted waits**, in the pending-owner table,
/// exactly like a file entry of that mount.
#[test]
fn a_journal_only_order_client_id_of_an_unmounted_mount_waits_in_pending_owners() {
    let dir = Scratch::reserved("vco-owners-journal-pending");
    let (na, h) = (cell(), heard());
    let mut config = config_on(&dir, vec![owner("A", "maker-a", &na, &h)]);
    config.journal_orders = vec![OrderOwnerCandidate {
        order_client_id: "j-2".into(),
        mount_id: "maker_z".into(),
        ..OrderOwnerCandidate::default()
    }];
    let second = assembled(config);
    assert!(second.mount_of_name(&oid("j-2")).is_none(), "no slot owns it");
    let maker_z = vike_model::MountId::new("maker_z");
    assert!(second.cold.pending_owners.contains_key(maker_z), "it waits for its mount");
    let waiting: Vec<_> = (second.cold.restored_orders.values())
        .filter(|(o, s)| o.mount_id == maker_z && s.matched() == RARE_RESTORED_ORDERS)
        .collect();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].0.order_client_id, "j-2");
    assert!(owners_held(&second, "maker_z"), "recent {:?}", second.cold.recent_notes);
}

/// 7d — **A journal restore keeps `restore_owned_order` running** (the latent bug decision 0127
/// closes: a journal restore used to skip the file outright, which left `restored_orders` empty and
/// switched decision 0120's adoption off). With journal candidates present, the file's entry still
/// comes back under its id and in the restored collection.
#[test]
fn journal_restore_keeps_restore_owned_order_running() {
    let dir = Scratch::reserved("vco-owners-journal-keeps-restore");
    let (na, nb, h) = (cell(), cell(), heard());
    let mut first = assembled(config_on(
        &dir,
        vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)],
    ));
    let order_client_id = quote(&mut first, &nb, 1);
    drop(first);

    let mut config =
        config_on(&dir, vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)]);
    config.journal_orders = vec![OrderOwnerCandidate {
        order_client_id: "j-3".into(),
        mount_id: "maker_a".into(),
        ..OrderOwnerCandidate::default()
    }];
    let second = assembled(config);
    assert_eq!(
        second.restored_named(&order_client_id),
        Some(&restored_q(&order_client_id)),
        "the file's entry"
    );
    assert_eq!(second.id_named(1, q_id()).as_deref(), Some(order_client_id.as_str()), "and its id");
    assert!(second.restored_has(&oid("j-3")), "beside the journal's own");
}

/// 8 — **`order_owners: None` is today's core.** Nothing is created, read or written.
#[test]
fn no_ownership_file_means_nothing_is_written() {
    let dir = Scratch::reserved("vco-owners-none");
    let (na, nb, h) = (cell(), cell(), heard());
    let mut config =
        config_on(&dir, vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)]);
    config.order_owners = None;
    config.state_dir = Some(dir.to_path_buf());
    let mut core = assembled(config);
    let order_client_id = quote(&mut core, &nb, 1);
    fill(&mut core, &order_client_id, 1, 1.0, 100.0);
    assert!(core.cold.order_owners.is_none());
    drop(core);
    assert!(!dir.join(ORDER_OWNERS_FILE).exists(), "no ownership file without the log");
}

/// A config of one "process" over the ownership file in `dir`, no profile mount, whose factory builds a sharing
/// strategy over `orders` (`runtime_mount.rs`'s `sharer_factory`).
fn share_config(dir: &Scratch, orders: &ShareOrders) -> CoreConfig {
    CoreConfig { strategy_factory: Some(sharer_factory(orders)), ..config_on(dir, Vec::new()) }
}

/// A closed-trade ledger as [`closed_of`] reads it: its closed rows `(qty, entry, exit)` and open lots `(side, qty,
/// price)`.
type ClosedTradesSeen = (Vec<(f64, f64, f64)>, Vec<(i32, f64, f64)>);

/// The closed rows and open lots of mount `mount`'s closed-trade ledger as a `Snapshot` carries it.
fn closed_of<C: ExecutionClient>(core: &CoreThread<C>, mount: &str) -> ClosedTradesSeen {
    let snaps = core.closed_trades_for_snap();
    let Some(s) = snaps.iter().find(|s| s.mount_id.name() == mount) else {
        return (Vec::new(), Vec::new());
    };
    let rows = s.rows.iter().map(|r| (r.qty, r.entry_price, r.exit_price)).collect();
    (rows, s.lots.iter().map(|l| (l.side, l.qty, l.price)).collect())
}

/// B1 9 — **A restart between a stop-keep and its remount gives back the share and its closed trades** (A1): the same
/// own row (size, average, realized, commissions) and no leg, the same closed rows and lots.
#[test]
fn a_restart_between_a_stop_keep_and_its_remount_gives_back_the_share_and_its_closed_trades() {
    let dir = Scratch::reserved("vco-owners-park-restart");
    let orders = share_orders();
    let mut first = assembled(share_config(&dir, &orders));
    first.dispatch(mount_command(spec("rt-a")));
    trade(&mut first, &orders, 1, 4.0, 100.0);
    trade(&mut first, &orders, -1, 1.0, 102.0);
    first.dispatch(unmount_command("rt-a"));
    let parked = first.hot.mount_attribution[0].clone();
    let closed = closed_of(&first, "rt_a");
    assert_eq!(closed.1, [(1, 3.0, 100.0)], "the parked ledger holds the lot");
    let (rows, snaps) = (first.carried_mount_rows(), first.closed_trades_for_snap());
    drop(first);

    let mut config = share_config(&dir, &orders);
    config.mount_attribution = rows;
    config.closed_trades = snaps;
    let mut second = assembled(config);
    second.dispatch(mount_command(spec("rt-a")));
    let back = &second.hot.mount_attribution[0];
    let row = |a: &MountAttribution| (a.size, a.average_price, a.realized_pnl, a.commissions_paid);
    assert_eq!(row(back), row(&parked));
    assert_eq!(row(back), (3.0, 100.0, 2.0, 0.0));
    assert!(back.legs.is_empty(), "the own row, no leg: {back:?}");
    assert_eq!(closed_of(&second, "rt_a"), closed, "the closed trades come back with it");
}

/// B1 10 — **A journal-only restart keeps a parked own row as the own row** (path e: no ownership file, A1): the
/// `Snapshot`'s carried park is keyless, so the remount takes it as its own row.
#[test]
fn a_journal_only_restart_keeps_a_parked_own_row_as_the_own_row() {
    let orders = share_orders();
    let config = || CoreConfig {
        seed_cash: 10_000.0,
        strategy_factory: Some(sharer_factory(&orders)),
        ..CoreConfig::default()
    };
    let mut first = core_with(config());
    first.dispatch(mount_command(spec("rt-a")));
    trade(&mut first, &orders, 1, 4.0, 100.0);
    trade(&mut first, &orders, -1, 1.0, 102.0);
    first.dispatch(unmount_command("rt-a"));
    let rows = first.carried_mount_rows();
    drop(first);

    let mut second = core_with(CoreConfig { mount_attribution: rows, ..config() });
    second.dispatch(mount_command(spec("rt-a")));
    let back = &second.hot.mount_attribution[0];
    assert_eq!((back.size, back.average_price, back.realized_pnl), (3.0, 100.0, 2.0));
    assert!(back.legs.is_empty(), "the own row, no leg: {back:?}");
}

/// B1 11 — **A hand close after a restart clamps the parked share**: the restart runs NO mount (`mounts` empty), and
/// the core is built as a composition root builds one, its fill capture armed by the assembly alone (the refresh's
/// finding a: the park's own venue arms it). The account holds the 3 it held; a ticket sells 2; the park is 1.
#[test]
fn a_hand_close_after_a_restart_clamps_the_parked_share() {
    let dir = Scratch::reserved("vco-owners-park-hand-close");
    let orders = share_orders();
    let mut first = assembled(share_config(&dir, &orders));
    first.dispatch(mount_command(spec("rt-a")));
    trade(&mut first, &orders, 1, 3.0, 100.0);
    first.dispatch(unmount_command("rt-a"));
    let book = first.hot.engine.snapshot_state();
    drop(first);

    let mut config = config_on(&dir, Vec::new());
    config.restored_engines = vec![book];
    let mut second = core_with(config);
    assert!(second.hot.mounts.is_empty(), "every mount is parked");
    assert_eq!(second.hot.engine.gate_position_size_of_key("BTCUSDT".into()), 3.0);
    ticket(&mut second, "hand-1", -1, 2.0, 101.0);
    let park = second.cold.pending_owners.get(vike_model::MountId::new("rt_a"));
    let park = park.and_then(|p| p.ledger.as_ref()).map(|l| l.size);
    assert_eq!(park, Some(1.0), "the park never exceeds what the operator's share holds");
}

/// B1 12 — **An order whose cancel had not landed at a crash is cancelled by the boot's pass** (A5, a venue's book): the
/// stop's cancel never landed, the process died, and no mount of the id comes back. Its pass adopts it and ONE
/// `CancelBatch` names it; its entry and its `own` line go once its `Canceled` lands.
#[test]
fn an_order_whose_cancel_had_not_landed_at_a_crash_is_cancelled_by_the_boot_pass() {
    let dir = Scratch::reserved("vco-owners-park-a5-venue");
    let orders = share_orders();
    let mut first = assembled(crate::runtime::restore_tests::open(share_config(&dir, &orders)));
    first.dispatch(mount_command(spec("rt-a")));
    trade(&mut first, &orders, 1, 2.0, 100.0);
    let resting = place(&mut first, &orders, 1, 1.0);
    first.dispatch(unmount_command("rt-a"));
    drop(first);

    let mut second = assembled(crate::runtime::restore_tests::open(share_config(&dir, &orders)));
    let report = crate::runtime::restore_tests::report(&resting, OrderStatus::Accepted);
    crate::runtime::restore_tests::run(&mut second, vec![report], Vec::new());
    let cancels = &second.hot.engine.client.cancels;
    assert_eq!(cancels.iter().filter(|c| c.as_str() == resting.as_str()).count(), 1, "{cancels:?}");

    let key = vike_model::test_support::key(resting.as_str());
    second.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id: key,
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    assert!(second.cold.restored_orders.get(key).is_none(), "its entry is spent");
    drop(second);
    let reloaded = OrderOwnerLog::in_state_dir(&dir).start(NOW);
    assert!(
        reloaded.order_client_ids.iter().all(|o| o.order_client_id != resting),
        "its own line is forgotten: {reloaded:?}"
    );
}

/// B1 13 — **A paper order of a parked id left resting at a crash is cancelled at boot** (A5, a paper book): the paper
/// law settles a waiting entry at the boot (`boot_restore.rs`'s `restored_paper_orders_gone_at_boot`), so a parked id's
/// order the journal rests again is cancelled there, and its entry and its `own` line go once its `Canceled` lands.
#[test]
fn a_paper_order_of_a_parked_id_left_resting_at_a_crash_is_cancelled_at_boot() {
    let dir = Scratch::reserved("vco-owners-park-a5-paper");
    let orders = share_orders();
    let mut first = assembled(share_config(&dir, &orders));
    first.dispatch(mount_command(spec("rt-a")));
    trade(&mut first, &orders, 1, 2.0, 100.0);
    let resting = place(&mut first, &orders, 1, 1.0);
    first.dispatch(unmount_command("rt-a"));
    let mut book = first.hot.engine.snapshot_state();
    drop(first);
    for (_, order) in &mut book.registry {
        if order.status.is_live() {
            order.status = OrderStatus::Accepted;
        }
    }

    let mut config = share_config(&dir, &orders);
    config.restored_paper_orders_gone = true;
    config.restored_engines = vec![book];
    let client = RecordingClient { rests_restored: true, ..RecordingClient::default() };
    let engine = crate::runtime::test_support::sim_engine_with(client);
    let mut second = crate::runtime::test_support::core_of(engine, Vec::new(), config);
    second.hot.engine.collect_applied_fills = true;
    let cancels = &second.hot.engine.client.cancels;
    assert_eq!(cancels.iter().filter(|c| c.as_str() == resting.as_str()).count(), 1, "{cancels:?}");

    let key = vike_model::test_support::key(resting.as_str());
    second.dispatch(Ingest::Event(Event::OrderCanceled(OrderCanceled {
        order_client_id: key,
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    })));
    assert!(second.cold.restored_orders.get(key).is_none(), "its entry is spent");
    drop(second);
    let reloaded = OrderOwnerLog::in_state_dir(&dir).start(NOW);
    assert!(
        reloaded.order_client_ids.iter().all(|o| o.order_client_id != resting),
        "its own line is forgotten: {reloaded:?}"
    );
}

/// B1 14 — **A restart, then a stop and a remount, keep the one holder**: the mount bound its ledger from the file at
/// its runtime mount after the restart, so the stop parks it on the tombstone and the remount takes it from there, once
/// (the bind's assert that no pending row is left holds in a debug build).
#[test]
fn a_restart_then_a_stop_and_a_remount_keep_the_one_holder() {
    let dir = Scratch::reserved("vco-owners-park-one-holder");
    let orders = share_orders();
    let mut first = assembled(share_config(&dir, &orders));
    first.dispatch(mount_command(spec("rt-a")));
    trade(&mut first, &orders, 1, 2.0, 100.0);
    drop(first);

    let mut second = assembled(share_config(&dir, &orders));
    second.dispatch(mount_command(spec("rt-a")));
    assert_eq!(second.hot.mount_attribution[0].size, 2.0, "the bind took the file's ledger");
    second.dispatch(unmount_command("rt-a"));
    second.dispatch(mount_command(spec("rt-a")));
    assert_eq!(second.hot.mount_attribution[1].size, 2.0, "the remount takes it");
    assert_eq!(second.hot.mount_attribution[0].size, 0.0, "from the tombstone, once");
    assert!(second.cold.pending_owners.get(vike_model::MountId::new("rt_a")).is_none());
}
