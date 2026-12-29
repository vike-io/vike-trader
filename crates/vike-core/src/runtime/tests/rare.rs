//! `CoreThread::rare` (`core_thread.rs`'s `Rare`): each rare container's bit of the hot byte is set exactly while the
//! container holds anything, by its one door, and a set bit still takes the fold to the code that names the container.

use super::*;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_order_sessions::OrderSessions;

use crate::runtime::cold::restore::OrderStageRestore;
use crate::runtime::core_thread::{
    RARE_FAULT, RARE_FILED_REBALANCE, RARE_RESTORE_UNREAD, RARE_RUN_CLOSE_PLAIN, RARE_SHARES_PARKED,
};
use crate::runtime::test_support::{RARE_FLAGS, core_of};
use vike_execution::order_owners::OrderOwnerEntry;

type Core = CoreThread<RecordingClient<OrderSessions>>;

fn core() -> Core {
    core_of(
        engine_on(vike_model::Venue::Deribit, "X", RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig::default(),
    )
}

fn held_release(request: OrderRequest) -> vike_journal::OrderHeldRelease {
    vike_journal::OrderHeldRelease {
        route_key: vike_execution::testing::account_key("deribit"),
        request,
    }
}

/// Each door sets its own bit with the first entry, keeps it while one is left, clears it with the last, and moves no
/// other bit.
#[test]
fn each_bit_follows_its_container() {
    let mut c = core();
    assert_eq!(c.rare & !RARE_FLAGS, 0, "a new core holds nothing rare");
    let (a, b) = (c.numbered("a"), c.numbered("b"));

    c.cold.held_orders.with(&mut c.rare, |s| s.insert(a, OrderRequest::default()));
    c.cold.held_orders.with(&mut c.rare, |s| s.insert(b, OrderRequest::default()));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_HELD_ORDERS, "held orders");
    c.cold.held_orders.with(&mut c.rare, |s| s.shift_remove(a));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_HELD_ORDERS, "one held order left");
    c.cold.held_orders.with(&mut c.rare, |s| s.shift_remove(b));
    assert_eq!(c.rare & !RARE_FLAGS, 0, "no held order left");

    c.cold.held_releases.with(&mut c.rare, |s| s.insert(a, held_release(OrderRequest::default())));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_HELD_RELEASES, "a held release");
    c.cold.held_releases.with(&mut c.rare, |s| s.shift_remove(a));
    assert_eq!(c.rare & !RARE_FLAGS, 0, "its release came");

    let ka = vike_order_sessions::test_support::key("ka");
    let filled = OrderStageRestore::FilledWhileDown { left: None, told: false };
    c.cold
        .restored_orders
        .with(&mut c.rare, |o| o.insert(ka, (OrderOwnerEntry::default(), filled)));
    assert_eq!(
        c.rare & !RARE_FLAGS,
        RARE_RESTORE_FILLED,
        "a restored order spent as filled while down"
    );

    c.cold.liquidation_order_client_ids.with(&mut c.rare, |s| s.insert(b));
    assert_eq!(
        c.rare & !RARE_FLAGS,
        RARE_RESTORE_FILLED | RARE_LIQUIDATION,
        "a margin call's close beside it"
    );
    c.cold.liquidation_order_client_ids.with(&mut c.rare, |s| s.remove(b));
    assert_eq!(
        c.rare & !RARE_FLAGS,
        RARE_RESTORE_FILLED,
        "the close ended, the restore's bit stands"
    );

    c.cold.held_orders.with(&mut c.rare, |s| s.insert(a, OrderRequest::default()));
    c.cold.held_orders.with(&mut c.rare, |s| s.clear());
    assert_eq!(c.rare & !RARE_FLAGS, RARE_RESTORE_FILLED, "a clear clears the bit");
    #[cfg(debug_assertions)]
    c.debug_check_rare();
}

/// The bits of the containers moved to `CoreCold` behind them (hot/cold PR 2's part C): each is set by its door with
/// what makes its container hold anything and cleared with what empties it again, moving no other bit.
#[test]
fn each_moved_containers_bit_follows_it() {
    let mut c = core();
    let (a, b) = (c.numbered("a"), c.numbered("b"));
    let (ka, kb) = (
        vike_order_sessions::test_support::key("ka"),
        vike_order_sessions::test_support::key("kb"),
    );

    // one store entry through its steps: not judged yet, then filled while down, then its prune
    let entry = OrderOwnerEntry::default;
    let unproven = OrderStageRestore::Unproven { first_ms: 0, quiet: 0, kind_listed: false };
    let filled = OrderStageRestore::FilledWhileDown { left: None, told: false };
    let restored = OrderStageRestore::Restored;
    c.cold.restored_orders.with(&mut c.rare, |o| o.insert(ka, (entry(), restored)));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_RESTORED_ORDERS, "a restored order");
    c.cold.restored_orders.with(&mut c.rare, |o| o.insert(ka, (entry(), unproven)));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_RESTORED_ORDERS, "unproven, still not judged");
    c.cold.restored_orders.with(&mut c.rare, |o| o.insert(ka, (entry(), filled)));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_RESTORE_FILLED, "its pass found it filled while down");
    c.cold.restored_orders.with(&mut c.rare, |o| o.shift_remove(ka));
    assert_eq!(c.rare & !RARE_FLAGS, 0, "its terminal prune");

    let adopted = OrderStageRestore::Adopted;
    c.cold.restored_orders.with(&mut c.rare, |o| o.insert(kb, (entry(), adopted)));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_OPERATOR_STOPS, "an adopted operator's stop");
    c.cold.restored_orders.with(&mut c.rare, |o| o.shift_remove(kb));
    assert_eq!(c.rare & !RARE_FLAGS, 0, "it ended");

    for bit in [RARE_PENDING_OWNERS, RARE_RESTORE_UNREAD, RARE_UNMOUNT_CLOSES] {
        assert_eq!(bit.count_ones(), 1, "its own bit");
        let apart = bit & (RARE_FLAGS | RARE_OWED | RARE_BOUNDARY);
        assert_eq!(apart, 0, "no flag, owed by no step or boundary");
    }
    let waits = vike_model::MountId::new("waits");
    c.cold.pending_owners.with(&mut c.rare, |t| {
        t.get_or_default(waits);
    });
    assert_eq!(c.rare & !RARE_FLAGS, RARE_PENDING_OWNERS, "a mount that has no slot yet");
    c.cold.pending_owners.with(&mut c.rare, |t| t.remove(waits));
    assert_eq!(c.rare & !RARE_FLAGS, 0, "its mount bound");

    c.cold.unmount_closes.with(&mut c.rare, |m| m.push((0, UnmountStage::Closing)));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_UNMOUNT_CLOSES, "a mount closing for its unmount");
    c.cold.unmount_closes.with(&mut c.rare, Vec::clear);
    assert_eq!(c.rare & !RARE_FLAGS, 0, "it is flat and unmounted");

    c.cold.restore_unread.with(&mut c.rare, |u| u.insert(a));
    assert_eq!(
        c.rare & !RARE_FLAGS,
        RARE_RESTORE_UNREAD,
        "a restored order its pass could not read"
    );
    c.cold.restore_unread.with(&mut c.rare, |u| u.remove(a));
    assert_eq!(c.rare & !RARE_FLAGS, 0, "its symbol read again");

    let oco = Some(vike_model::ContingencyType::Oco);
    c.cold.contingency.with(&mut c.rare, |k| k.insert(a, oco, None, vec![b]));
    c.cold.contingency.with(&mut c.rare, |k| k.insert(b, oco, None, vec![a]));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_CONTINGENCY, "a linked pair");
    c.cold.contingency.with(&mut c.rare, |k| k.remove(a));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_CONTINGENCY, "one leg left");
    c.cold.contingency.with(&mut c.rare, |k| k.clear());
    assert_eq!(c.rare & !RARE_FLAGS, 0, "a clear clears the bit");

    let route = OrderEmulationArmRoute {
        engine: 0,
        mount: None,
        reduce_only: false,
        covered: false,
        rearms: 0,
        id: None,
        named: None,
    };
    c.cold.emulated.with(&mut c.rare, |e| e.cond_engine.insert(ka, route));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_EMULATED_ARMS, "an arm's route");
    c.cold.emulated.with(&mut c.rare, |e| e.forget_arm(ka));
    assert_eq!(c.rare & !RARE_FLAGS, 0, "the arm left");
    c.cold.emulated.with(&mut c.rare, |e| e.spent_order_client_ids.insert_absent(kb, 0));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_EMULATED_ARMS, "an operator's id spent on an arm");
    c.cold.emulated.with(&mut c.rare, |e| e.spent_order_client_ids = Default::default());
    assert_eq!(c.rare & !RARE_FLAGS, 0, "no spent id left");
    let key = vike_model::InstrumentKey::new(vike_model::Venue::Deribit, "X");
    c.cold.emulated.with(&mut c.rare, |e| {
        e.order_emulation_arms.entry(key).or_default();
    });
    assert_eq!(c.rare & !RARE_FLAGS, RARE_EMULATED_ARMS, "a filed book, empty or not");
    c.cold.emulated.with(&mut c.rare, |e| e.order_emulation_arms.clear());
    assert_eq!(c.rare & !RARE_FLAGS, 0, "no book filed");

    let deadline = c.cold.timers.with(&mut c.rare, |t| t.insert(30_000, TimerKind::StepAwaiting));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_TIMERS, "an armed timer");
    c.cold.timers.with(&mut c.rare, |t| t.cancel(deadline));
    assert_eq!(c.rare & !RARE_FLAGS, 0, "its cancel");

    let delay = vike_model::StreamDelay::Delayed { lag_ms: None };
    c.cold.data_delays.with(&mut c.rare, |d| d.insert(key, delay));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_DATA_DELAYS, "a labelled feed");
    c.cold.data_delays.with(&mut c.rare, |d| d.remove(&key));
    assert_eq!(c.rare & !RARE_FLAGS, 0, "no label left");

    let budget = MountBudget {
        max_loss: Some(5.0),
        max_notional: None,
        loss_action: vike_model::MountLossAction::CancelOnly,
        max_leverage: None,
    };
    c.cold.mount_budget.with(&mut c.rare, |m| m.0.push(Some(budget)));
    assert_eq!(c.rare & !RARE_FLAGS, 0, "a budget that caps no leverage is not the bit's");
    c.cold
        .mount_budget
        .with(&mut c.rare, |m| m.0[0] = Some(MountBudget { max_leverage: Some(3.0), ..budget }));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_MOUNT_LEVERAGE_CAP, "a leverage cap");
    c.cold.mount_budget.with(&mut c.rare, |m| m.0[0] = None);
    assert_eq!(c.rare & !RARE_FLAGS, 0, "its slot unmounted");
    #[cfg(debug_assertions)]
    c.debug_check_rare();
}

/// The emulated book's WORKING bit, [`RARE_EMULATED_WORKING`], beside its arm side's: set by the arm of a working
/// parent (a pegged order on a venue that holds none) and cleared at its end, the arm side's bit left clear.
#[test]
fn the_working_bit_follows_the_working_parents() {
    let (venue, symbol) = (vike_model::Venue::Bybit, "BTCUSDT");
    let mut c = core_of(
        engine_on(venue, symbol, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig::default(),
    );
    let pegged = OrderRequest {
        venue,
        symbol: symbol.into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Pegged,
        peg: Some(vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Best, offset: 0.0 }),
        ..Default::default()
    };
    let id = c.apply_intent(OrderIntent::Submit(Box::new(pegged)), 1_000).pop().expect("an id");
    let both = RARE_EMULATED_ARMS | RARE_EMULATED_WORKING;
    assert_eq!(c.rare & both, RARE_EMULATED_WORKING, "a working parent: {:?}", c.hot.recent);
    let key = vike_order_sessions::test_support::key(id.as_str());
    let parent = c.emulated_parent_of_key(key).expect("a working parent");
    assert!(c.cancel_emulated(parent, vike_model::events::CancelCause::User), "the parent ends");
    assert_eq!(c.rare & both, 0, "no parent is worked");
    #[cfg(debug_assertions)]
    c.debug_check_rare();
}

/// The one bit that is no container's, [`HEARS_ORDER_UPDATES`]: set while a mount's strategy hears its orders' updates
/// (the trait's default), clear for one that declares it hears no order event, or their ends alone (`RuleRun`'s), written
/// where the slots' strategies change.
#[test]
fn the_order_event_gate_follows_the_mounts_declaration() {
    struct Hears;
    impl Strategy<LiveBroker<'_>> for Hears {}
    struct Deaf;
    impl Strategy<LiveBroker<'_>> for Deaf {
        fn hears_order_events(&self) -> bool {
            false
        }
    }
    struct EndsOnly;
    impl Strategy<LiveBroker<'_>> for EndsOnly {
        fn hears(&self) -> vike_model::StrategyHears {
            vike_model::StrategyHears::ALL.without(vike_model::StrategyHears::ORDER_UPDATES)
        }
    }
    let with = |strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>| {
        let mount = crate::testkit::mount_of(vike_model::Venue::Deribit, "X", "1h", strategy);
        core_of(
            engine_on(vike_model::Venue::Deribit, "X", RecordingClient::<OrderSessions>::default()),
            Vec::new(),
            CoreConfig { strategy: Some(mount), ..CoreConfig::default() },
        )
        .rare
            & !RARE_FLAGS
    };
    assert_eq!(with(Box::new(Hears)), HEARS_ORDER_UPDATES, "a hearing mount sets it");
    assert_eq!(with(Box::new(Deaf)), 0, "a deaf one leaves it clear");
    assert_eq!(with(Box::new(EndsOnly)), 0, "so does one hearing its orders' ends alone");
    // the second gate: set while a mount is deaf to its fills
    struct NoFills;
    impl Strategy<LiveBroker<'_>> for NoFills {
        fn hears(&self) -> vike_model::StrategyHears {
            vike_model::StrategyHears::ALL.without(vike_model::StrategyHears::FILLS)
        }
    }
    assert_eq!(
        with(Box::new(NoFills)),
        HEARS_ORDER_UPDATES | DEAF_TO_FILLS,
        "a mount deaf to fills sets it"
    );
}

/// A set bit takes each guarded ask to the rare code, which finds what the container holds; a clear one answers
/// "nothing" without it.
#[test]
fn a_set_bit_takes_the_rare_path() {
    let mut c = core();
    let (leg, rel, spent) = (oid("leg"), oid("rel"), oid("spent"));
    let leg_key = vike_order_sessions::test_support::key(leg.as_str());
    assert!(c.held_leg_named(&leg).is_none() && !c.core_holds_key(leg_key));
    let spent_key = vike_order_sessions::test_support::key(spent.as_str());
    assert!(c.held_release_number(&rel).is_none() && !c.spent_filled_of_key(spent_key));

    let n = c.numbered(&leg);
    let req = OrderRequest { qty: 2.0, ..Default::default() };
    c.cold.held_orders.with(&mut c.rare, |s| s.insert(n, req));
    assert_eq!(
        c.held_leg_named(&leg).map(|r| r.qty),
        Some(2.0),
        "the held leg, found past its bit"
    );
    assert!(c.core_holds_key(leg_key) && c.keys_a_leg(leg_key));

    let n = c.numbered(&rel);
    c.cold.held_releases.with(&mut c.rare, |s| s.insert(n, held_release(OrderRequest::default())));
    assert_eq!(c.held_release_number(&rel), Some(n), "the held release, found past its bit");

    let filled = OrderStageRestore::FilledWhileDown { left: None, told: false };
    let entry = (OrderOwnerEntry::default(), filled);
    c.cold.restored_orders.with(&mut c.rare, |o| o.insert(spent_key, entry));
    assert!(c.spent_filled_of_key(spent_key), "the spent order, found past its bit");
    #[cfg(debug_assertions)]
    c.debug_check_rare();
}

/// Each rare `Option` (`RareContainer for Option`) sets its bit with its value, clears it with `None`, and moves no
/// other bit; an in-place edit (`get_mut`) keeps it.
#[test]
fn each_option_bit_follows_its_value() {
    let mut c = core();
    let fault = || Some(Fault::of(crate::runtime::refusals::FaultCore::PublishPanic));
    c.cold.fault.with(&mut c.rare, |f| *f = fault());
    assert_eq!(c.rare & !RARE_FLAGS, RARE_FAULT, "a fault");
    assert!(c.faulted());
    c.cold.fault.with(&mut c.rare, |f| *f = None);
    assert_eq!(c.rare & !RARE_FLAGS, 0, "the fault lifted");

    c.cold.closing_ids.with(&mut c.rare, |h| *h = Some((0, Vec::new())));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_CLOSING_IDS, "a close hold");
    let held = c.numbered("held");
    c.cold.closing_ids.get_mut().expect("held").1.push(held);
    assert_eq!(c.rare & !RARE_FLAGS, RARE_CLOSING_IDS, "an order filed under it keeps the bit");
    assert_eq!(
        c.cold.closing_ids.with(&mut c.rare, Option::take).map(|(_, ids)| ids.len()),
        Some(1)
    );
    assert_eq!(c.rare & !RARE_FLAGS, 0, "the hold released");

    let successor = vike_order_sessions::test_support::key("o-R1");
    c.cold.order_client_id_successor.with(&mut c.rare, |s| *s = Some(successor));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_SUCCESSOR, "a replacement's pending id");
    c.cold.order_client_id_successor.with(&mut c.rare, |s| *s = None);
    assert_eq!(c.rare & !RARE_FLAGS, 0, "taken by the mint or cleared");

    let rebalance = Some(vike_model::OrderStrategyId::NEVER_MINTED);
    let outer = c.cold.placing_rebalance.with(&mut c.rare, |p| std::mem::replace(p, rebalance));
    assert_eq!(
        (outer, c.rare & !RARE_FLAGS),
        (None, RARE_PLACING_REBALANCE),
        "a rebalance places its children"
    );
    c.cold.placing_rebalance.with(&mut c.rare, |p| *p = outer);
    assert_eq!(c.rare & !RARE_FLAGS, 0, "and is done");

    // the fence's door raises its halt and the fault with it; each clears its own bit
    c.halt_for_unwritable_journal();
    assert_eq!(c.rare & !RARE_FLAGS, RARE_JOURNAL_FENCE_HALT | RARE_FAULT, "a journal fence halt");
    c.cold.journal_fence_halt.with(&mut c.rare, |h| *h = None);
    assert_eq!(c.rare & !RARE_FLAGS, RARE_FAULT, "the halt lifted, the fault stands");
    c.cold.fault.with(&mut c.rare, |f| *f = None);
    assert_eq!(c.rare & !RARE_FLAGS, 0);
    #[cfg(debug_assertions)]
    c.debug_check_rare();
}

/// What an assembly opens (a journal and the closed-trade archive beside it, the ownership file, the dead-man's
/// switch) goes in through its door, so its bit is set from the first message; a core with none has none.
#[test]
fn the_assembly_sets_the_bits_of_what_it_opens() {
    assert_eq!(core().rare & !RARE_FLAGS, 0, "a core that opens nothing");
    let dir = crate::scratch::Scratch::reserved("rare-assembly-opens");
    let mut c = core_of(
        engine_on(vike_model::Venue::Deribit, "X", RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig {
            journal: Some(crate::runtime::JournalConfig::at(dir.join("journal"))),
            order_owners: Some(Box::new(
                vike_tradehub_core::order_owners::OrderOwnerLog::in_state_dir(&dir),
            )),
            deadman: Some(DeadManSilenceConfig {
                timeout: std::time::Duration::from_secs(5),
                action: vike_model::DeadManAction::CancelAll,
                halt_file: None,
            }),
            ..CoreConfig::default()
        },
    );
    let opened = RARE_JOURNAL | RARE_CLOSED_ARCHIVE | RARE_ORDER_OWNERS | RARE_DEADMAN;
    assert_eq!(c.rare & opened, opened, "{:#x}", c.rare);
    assert!(c.cold.journal.is_some() && c.cold.closed_archive.is_some());
    #[cfg(debug_assertions)]
    c.debug_check_rare();
    c.cold.deadman.with(&mut c.rare, |d| *d = None);
    c.cold.order_owners.with(&mut c.rare, |o| *o = None);
    c.cold.closed_archive.with(&mut c.rare, |a| *a = None);
    c.cold.journal.with(&mut c.rare, |j| *j = None);
    assert_eq!(c.rare & opened, 0, "each cleared with its value");
    #[cfg(debug_assertions)]
    c.debug_check_rare();
}

/// The engine lists PR 2 moved into `CoreCold` behind a bit (`RARE_RETIRED_ENGINES`, `RARE_PLACEHOLDERS`,
/// `RARE_ADMITTED_FANOUT`): each `Rare::with` sets its own bit with the first entry and clears it with the last. The
/// modify, contingency-race, open-moment, fired-stop and mount-policy lists are filled by their own flows, whose tests
/// assert their bits at the same two points (`flatten_takes_closes.rs`, `order_list.rs`, `moment.rs`,
/// `held_store_order_client_id.rs`, `mount_policy.rs`).
#[test]
fn each_engine_list_follows_its_bit() {
    let mut c = core();
    assert_eq!(c.rare & !RARE_FLAGS, 0, "a new core lists no engine");
    c.cold.retired_engines.with(&mut c.rare, |v| v.push(1));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_RETIRED_ENGINES, "a tombstone");
    c.cold.placeholders.with(&mut c.rare, |v| v.push(2));
    assert_eq!(
        c.rare & !RARE_FLAGS,
        RARE_RETIRED_ENGINES | RARE_PLACEHOLDERS,
        "a placeholder beside it"
    );
    c.cold.retired_engines.with(&mut c.rare, Vec::clear);
    assert_eq!(
        c.rare & !RARE_FLAGS,
        RARE_PLACEHOLDERS,
        "the tombstone's bit cleared, the placeholder's stands"
    );
    c.cold.placeholders.with(&mut c.rare, Vec::clear);
    c.cold.admitted_fanout.with(&mut c.rare, |v| v.push(1));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_ADMITTED_FANOUT, "a fanned-out engine");
    c.cold.admitted_fanout.with(&mut c.rare, |v| *v = Vec::new());
    assert_eq!(c.rare & !RARE_FLAGS, 0, "none left");
}

/// The input book's ONE bit (`RARE_INPUTS`) is set while it holds a key or a filled slot: an empty slot (a mount with
/// no inputs) holds nothing.
#[test]
fn the_input_book_follows_its_bit() {
    let mut c = core();
    assert_eq!(c.rare & RARE_INPUTS, 0, "a core with no inputs");
    c.cold.inputs.with(&mut c.rare, |book| book.slots.push(None));
    assert_eq!(c.rare & RARE_INPUTS, 0, "an empty slot holds nothing");
    let key = vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("roster words");
    c.cold.inputs.with(&mut c.rare, |book| book.keys.push(key));
    assert_ne!(c.rare & RARE_INPUTS, 0, "an input key sets it");
    assert!(c.cold.inputs.agrees(c.rare));
    c.cold.inputs.with(&mut c.rare, |book| book.keys.clear());
    assert_eq!(c.rare & RARE_INPUTS, 0, "no key and no filled slot clear it");
}

/// The ONE mask a history run's word tests for the rare work a step owes (`RARE_OWED`, `dispatch.rs`'s
/// `run_shared_owes`): exactly the owed states' bits, each once, and never a capability bit or a bit a whole run or
/// every live node keeps set (with one, the word would owe on every step there); a new core owes nothing by it.
#[test]
fn the_owed_mask_is_the_owed_bits_alone() {
    let owed = [
        RARE_FAULT,
        RARE_OPEN_MOMENTS,
        RARE_EMULATED_ARMS,
        RARE_STATUS_TELL,
        RARE_STEP_TAIL,
        RARE_MOMENT_TAIL,
        RARE_TIMERS,
        RARE_MODIFIES,
        RARE_CONTINGENCY_RACES,
        RARE_WORKS_ORDERS,
        RARE_MOUNT_POLICY_DUE,
        RARE_MOUNT_SNAP_DUE,
    ];
    assert_eq!(RARE_OWED, owed.iter().fold(0u64, |m, b| m | b), "the owed bits");
    assert_eq!(RARE_OWED.count_ones() as usize, owed.len(), "each its own bit");
    let never = [
        (HEARS_ORDER_UPDATES, "a capability bit"),
        (DEAF_TO_FILLS, "a capability bit"),
        (
            RARE_INTAKE_WORK,
            "set from the assembly to the first intake, for a converting run, or once a combo was lowered",
        ),
        (RARE_ROW_AFTER_FOLD, "set on every node with an ownership file"),
        (RARE_MULTI_ACCOUNT, "the core's shape"),
        (RARE_MOUNT_MULTI, "the core's shape"),
        (RARE_MOUNT_REF, "the core's shape"),
        (RARE_ASSEMBLE_MOMENTS, "the core's shape"),
        (RARE_MOUNT_BUDGET, "a whole run's budget"),
        (RARE_TICK_CONDITIONALS, "a profile's guard"),
        (RARE_ADMITTED_FANOUT, "an admitted symbol's engines"),
        (RARE_SHARES_PARKED, "a stopped strategy's share"),
    ];
    for (bit, why) in never {
        assert_eq!(RARE_OWED & bit, 0, "{bit:#x} is owed by no step: {why}");
    }
    // its first status tell is owed work too (the assembly's `refresh_status`), told at its first step
    assert_eq!(
        core().rare & RARE_OWED,
        RARE_STATUS_TELL,
        "a new core owes nothing rare but its first tell"
    );
}

/// The bit of the modifies a `Snapshot` kept waiting for their mount or account, [`RARE_PENDING_MODIFIES`]: its own
/// bit, a container's (no flag), owed by no step or boundary (a bind or a join resumes them), set with the first and
/// cleared with the last; [`CoreThread::modifies_open`] reads it beside the in-flight modifies' bit in one test.
#[test]
fn the_pending_modifies_bit_follows_its_container() {
    use crate::runtime::apply::modify::OrderStageModify;
    assert_eq!(RARE_PENDING_MODIFIES.count_ones(), 1, "its own bit");
    let apart = RARE_PENDING_MODIFIES & (RARE_FLAGS | RARE_OWED | RARE_BOUNDARY);
    assert_eq!(apart, 0, "no flag, owed by no step or boundary");
    let mut c = core();
    assert!(!c.modifies_open(), "a new core has no modify open");
    let old = vike_order_sessions::test_support::key("kept");
    let row = vike_journal::JournalSnapshotOrderModify {
        route_key: c.hot.engine.route_key,
        mount_id: Some(vike_model::MountId::new("m")),
        root: old,
        old,
        request: OrderRequest::default(),
        since_ms: 0,
        filled_at_plan: 0.0,
    };
    let waits = OrderStageModify::Restored { gone: false };
    c.cold.pending_modifies.with(&mut c.rare, |p| p.push((row, waits)));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_PENDING_MODIFIES, "a kept modify waiting for its mount");
    assert!(c.modifies_open(), "a waiting modify is open");
    #[cfg(debug_assertions)]
    c.debug_check_rare();
    c.drop_pending_modifies_of(vike_model::MountId::new("m"));
    assert_eq!(c.rare & !RARE_FLAGS, 0, "dropped at its mount's unmount");
    assert!(!c.modifies_open(), "none open");
    #[cfg(debug_assertions)]
    c.debug_check_rare();
}

/// The status cache's gate bit, [`RARE_STATUS_NOT_ACTIVE`]: its own bit, owed by no step or boundary, written by the
/// status refresh with the cache: clear on a core whose every status is `Active`, set once an engine halts, clear again
/// once it trades.
#[test]
fn the_status_not_active_bit_follows_the_status_cache() {
    assert_eq!(RARE_STATUS_NOT_ACTIVE.count_ones(), 1, "its own bit");
    assert_eq!(
        RARE_STATUS_NOT_ACTIVE & (RARE_OWED | RARE_BOUNDARY),
        0,
        "owed by no step or boundary"
    );
    let mut c = core();
    assert_eq!(c.rare & RARE_STATUS_NOT_ACTIVE, 0, "every status active");
    c.hot.engine.trading_state = vike_model::TradingState::Halted;
    assert_eq!(c.rare & RARE_STATUS_NOT_ACTIVE, 0, "the cache moves at its refresh alone");
    c.refresh_status();
    assert_ne!(c.rare & RARE_STATUS_NOT_ACTIVE, 0, "a halted engine");
    c.hot.engine.trading_state = vike_model::TradingState::Active;
    c.refresh_status();
    assert_eq!(c.rare & RARE_STATUS_NOT_ACTIVE, 0, "trading again");
}

/// The bit of the ended modify-chain records a boot read, [`RARE_RESTORED_CHAIN_ENDS`]: its own bit, a container's (no
/// flag), owed by no step or boundary (only a `Snapshot` and an OTO parent's end read them), set with the first engine's
/// records and cleared with the last.
#[test]
fn the_restored_chain_ends_bit_follows_its_container() {
    assert_eq!(RARE_RESTORED_CHAIN_ENDS.count_ones(), 1, "its own bit");
    let apart = RARE_RESTORED_CHAIN_ENDS & (RARE_FLAGS | RARE_OWED | RARE_BOUNDARY);
    assert_eq!(apart, 0, "no flag, owed by no step or boundary");
    let mut c = core();
    assert_eq!(c.rare & RARE_RESTORED_CHAIN_ENDS, 0, "a core no boot restored holds none");
    let root = vike_order_sessions::test_support::key("root");
    let mut ended =
        vike_model::OrderRecord::new(OrderRequest { order_client_id: root, ..Default::default() });
    (ended.status, ended.replaces) = (vike_model::OrderStatus::Canceled, Some(root));
    c.cold.restored_chain_ends.with(&mut c.rare, |t| t.push((0, vec![(root, ended)])));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_RESTORED_CHAIN_ENDS, "an engine's ended chain records");
    #[cfg(debug_assertions)]
    c.debug_check_rare();
    c.cold.restored_chain_ends.with(&mut c.rare, Vec::clear);
    assert_eq!(c.rare & !RARE_FLAGS, 0, "cleared with the last");
    #[cfg(debug_assertions)]
    c.debug_check_rare();
}

/// The bit of the live mounts whose warm start is due, [`RARE_MOUNT_WARM_DUE`]: its own bit, a container's (no flag),
/// owed by no step or boundary (a seed and a moment's intake ask it), set with the first waiting slot and cleared with
/// the last.
#[test]
fn the_mount_warm_due_bit_follows_its_container() {
    assert_eq!(RARE_MOUNT_WARM_DUE.count_ones(), 1, "its own bit");
    let apart = RARE_MOUNT_WARM_DUE & (RARE_FLAGS | RARE_OWED | RARE_BOUNDARY);
    assert_eq!(apart, 0, "no flag, owed by no step or boundary");
    let mut c = core();
    assert_eq!(c.rare & RARE_MOUNT_WARM_DUE, 0, "a core no live door built waits for none");
    c.cold.mount_warm_due.with(&mut c.rare, |due| due.push(0));
    assert_eq!(c.rare & !RARE_FLAGS, RARE_MOUNT_WARM_DUE, "a slot waits");
    #[cfg(debug_assertions)]
    c.debug_check_rare();
    c.cold.mount_warm_due.with(&mut c.rare, Vec::clear);
    assert_eq!(c.rare & !RARE_FLAGS, 0, "cleared with the last");
}

/// Each FLAG of PR 2 (bits 35 to 50), `RARE_RUN_CLOSE_PLAIN` (bit 56), `RARE_FILED_REBALANCE` (bit 57),
/// `RARE_SHARES_PARKED` (bit 58) and `RARE_MOUNT_WARMING` (bit 60) is its own
/// bit, apart from the capability
/// bits: `set_rare_flag` sets and clears it alone, leaving every other bit (a container's included) as it was.
macro_rules! flag_is_its_own_bit {
    ($($name:ident: $bit:ident),* $(,)?) => {$(
        #[test]
        fn $name() {
            let mut c = core();
            assert_eq!($bit.count_ones(), 1, stringify!($bit));
            assert_eq!($bit & (HEARS_ORDER_UPDATES | DEAF_TO_FILLS), 0, "never a capability bit");
            assert_eq!($bit & !RARE_FLAGS, 0, "a flag bit");
            c.cold.placeholders.with(&mut c.rare, |v| v.push(1));
            let others = c.rare & !$bit;
            set_rare_flag(&mut c.rare, $bit, true);
            assert_eq!(c.rare, others | $bit, "set: {}", stringify!($bit));
            set_rare_flag(&mut c.rare, $bit, false);
            assert_eq!(c.rare, others, "cleared: {}", stringify!($bit));
        }
    )*};
}

flag_is_its_own_bit! {
    works_orders_is_its_own_bit: RARE_WORKS_ORDERS,
    releasing_is_its_own_bit: RARE_RELEASING,
    multi_account_is_its_own_bit: RARE_MULTI_ACCOUNT,
    step_tail_is_its_own_bit: RARE_STEP_TAIL,
    moment_tail_is_its_own_bit: RARE_MOMENT_TAIL,
    tick_conditionals_is_its_own_bit: RARE_TICK_CONDITIONALS,
    execution_reports_is_its_own_bit: RARE_EXECUTION_REPORTS,
    status_tell_is_its_own_bit: RARE_STATUS_TELL,
    intake_work_is_its_own_bit: RARE_INTAKE_WORK,
    row_after_fold_is_its_own_bit: RARE_ROW_AFTER_FOLD,
    assemble_moments_is_its_own_bit: RARE_ASSEMBLE_MOMENTS,
    mount_snap_due_is_its_own_bit: RARE_MOUNT_SNAP_DUE,
    mount_multi_is_its_own_bit: RARE_MOUNT_MULTI,
    drains_late_is_its_own_bit: RARE_DRAINS_LATE,
    mount_ref_is_its_own_bit: RARE_MOUNT_REF,
    mount_budget_is_its_own_bit: RARE_MOUNT_BUDGET,
    run_close_plain_is_its_own_bit: RARE_RUN_CLOSE_PLAIN,
    filed_rebalance_is_its_own_bit: RARE_FILED_REBALANCE,
    shares_parked_is_its_own_bit: RARE_SHARES_PARKED,
    mount_warming_is_its_own_bit: RARE_MOUNT_WARMING,
}
