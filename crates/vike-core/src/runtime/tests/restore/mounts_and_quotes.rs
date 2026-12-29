//! A mount that is not mounted yet, and the quotes and cancels of a mount around the pass.

use super::*;
use crate::runtime::test_support::{nested, param, said_note, said_restore_lines, said_times};
use vike_order_sessions::OrderSessions;

/// `stage_awaits_mount` — **`OrderStageRestore::AwaitsMount`: an order whose mount is not mounted at the boot waits for
/// its mount's bind**, said in the boot's note. A pass that lists it adopts it into the registry and nobody hears it;
/// the mount's bind makes it its slot's (`Restored`), and the pass after confirms it to the new mount.
#[test]
fn stage_awaits_mount() {
    let dir = Scratch::reserved("vco-restore-stage-awaits-mount");
    let (next, events) = (cell(), Events::default());
    let order_client_id = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut core = restart_without_the_mount(&dir, &next, &events);
    let key = vike_order_sessions::test_support::key(order_client_id.as_str());
    let stage = |core: &Core| core.cold.restored_orders.get(key).map(|(_, s)| *s);
    assert_eq!(stage(&core), Some(OrderStageRestore::AwaitsMount { adopted: false }));
    let held = said_note(&core, NoteCoreRestoreId::OwnersHeld.word());
    assert!(held.iter().any(|code| param(code, "count") == "1"), "{held:?}");

    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());
    assert_eq!(stage(&core), Some(OrderStageRestore::AwaitsMount { adopted: true }));
    assert!(heard(&events).is_empty(), "nobody hears it: {:?}", heard(&events));

    core.dispatch(mount_command(spec("rt-b")));
    assert_eq!(stage(&core), Some(OrderStageRestore::Restored), "its slot's now");
    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());
    assert_eq!(heard(&events), vec![accepted_q()], "the new mount hears it is alive");
    assert_eq!(stage(&core), None, "spent");
}

/// 13 — **A mount that is not mounted yet: adopted, and told when it lands.** The order is adopted
/// into the registry by the pass (nobody to tell, the pending entry stays for the mount), and
/// when the runtime mount of that id lands, the next pass confirms it to the new mount WITHOUT
/// counting a second adoption.
#[test]
fn an_order_of_an_unmounted_mount_is_adopted_and_confirmed_when_its_mount_lands() {
    let dir = Scratch::reserved("vco-restore-pending-adopt");
    let (next, events) = (cell(), Events::default());
    let order_client_id = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut core = restart_without_the_mount(&dir, &next, &events);
    assert!(
        core.cold.pending_owners.contains_key(vike_model::MountId::new("rt_b")),
        "precondition: waiting for its mount"
    );

    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());
    assert!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(order_client_id.as_str())]
            .status
            .is_live(),
        "adopted though nobody owns it yet"
    );
    assert!(heard(&events).is_empty());
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1);
    let adopted = crate::runtime::cold::restore::OrderStageRestore::AwaitsMount { adopted: true };
    assert!(
        core.cold.pending_owners.contains_key(vike_model::MountId::new("rt_b"))
            && (core.cold.restored_orders.values())
                .any(|(o, s)| o.order_client_id == order_client_id && *s == adopted),
        "still pending, adopted"
    );

    core.dispatch(mount_command(spec("rt-b")));
    assert!(core.restored_has(&order_client_id), "bound with its mount");
    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());

    assert_eq!(heard(&events), vec![accepted_q()], "the new mount is told it is alive");
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1, "no second adoption");
    assert!(core.cold.restored_orders.is_empty());
}

/// **A waiting mount's order a pass adopted stays ADOPTED through a pass that could not see it**: the pass that then
/// resolves its unproven hold (here a fill of it) gives it back `AwaitsMount { adopted: true }` while its engine's
/// registry still holds it, never the `false` of an order no pass adopted.
#[test]
fn a_waiting_mounts_adopted_order_stays_adopted_through_an_unproven_pass() {
    let dir = Scratch::reserved("vco-restore-adopted-unproven-round-trip");
    let (next, events) = (cell(), Events::default());
    let order_client_id = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut core = restart_without_the_mount(&dir, &next, &events);
    let key = vike_order_sessions::test_support::key(order_client_id.as_str());
    let stage = |core: &Core| core.cold.restored_orders.get(key).map(|(_, s)| *s);
    let adopted = Some(OrderStageRestore::AwaitsMount { adopted: true });

    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());
    assert_eq!(stage(&core), adopted, "PREMISE: adopted while its mount waits");
    run(&mut core, Vec::new(), Vec::new());
    assert!(matches!(stage(&core), Some(OrderStageRestore::Unproven { .. })), "PREMISE: unseen");

    run(&mut core, Vec::new(), vec![fill_of(&order_client_id)]);
    assert!(core.hot.engine.registry.contains_key(&key), "PREMISE: its registry still holds it");
    assert_eq!(stage(&core), adopted, "still adopted");
}

/// 14 — **A mount that is not mounted: GONE skips the delivery.** The pass forgets the entry in the
/// file and says so in a note; no mount is told anything, and a mount of that id landing later
/// binds nothing.
#[test]
fn a_gone_order_of_an_unmounted_mount_is_forgotten_without_telling_anyone() {
    let dir = Scratch::reserved("vco-restore-pending-gone");
    let (next, events) = (cell(), Events::default());
    let order_client_id = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut core = restart_without_the_mount(&dir, &next, &events);

    run_silence_until_gone(&mut core);

    assert!(heard(&events).is_empty());
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1);
    let row = core.cold.pending_owners.get(vike_model::MountId::new("rt_b"));
    assert!(
        row.is_some_and(|p| p.ledger.is_none() && p.ids_floor.is_some()),
        "nothing left to wait for but the id it used: {row:?}"
    );
    let applied = said_note(&core, NoteCoreRestoreId::PassApplied.word());
    assert!(
        !applied.is_empty(),
        "the pass says what it did with them: {:?}",
        core.cold.recent_notes
    );

    core.dispatch(mount_command(spec("rt-b")));
    assert!(core.ids_count() == 0 && core.cold.restored_orders.is_empty(), "binds nothing");
    assert!(!file_owns(core, &dir).contains(&order_client_id), "and the file forgot it");
}

/// **A waiting mount keeps its id floor** (decision 0313): a mount unmounted before the restart leaves the file no order
/// and no ledger, only the highest id it used, which never shrinks. Its row stays through the boot's paper law and
/// through the passes that judge another waiting mount's order gone, so its bind resumes its counter above that id and
/// no id is handed out twice under one mount id.
#[test]
fn a_waiting_mount_with_only_its_id_floor_resumes_above_it_at_its_bind() {
    for paper_law in [true, false] {
        let dir = Scratch::reserved(&format!("vco-restore-id-floor-{paper_law}"));
        let (next, events) = (cell(), Events::default());
        let mut config = config_on(&dir, Vec::new());
        config.strategy_factory = Some(spy_factory(&next, &events));
        let mut first = assembled(config);
        first.dispatch(mount_command(spec("rt-b")));
        quote(&mut first, &next, 1);
        first.dispatch(unmount_command("rt-b"));
        first.dispatch(mount_command(spec("rt-c")));
        let other = quote(&mut first, &next, 1);
        drop(first);

        let mut config = open(config_on(&dir, Vec::new()));
        config.strategy_factory = Some(spy_factory(&next, &events));
        config.restored_paper_orders_gone = paper_law;
        let mut core = assembled(config);
        if !paper_law {
            run_silence_until_gone(&mut core);
        }
        let left: Vec<_> = (core.cold.restored_orders.values())
            .filter(|(o, _)| o.order_client_id == other)
            .collect();
        assert!(left.is_empty(), "paper law {paper_law}: PREMISE, rt-c's order is gone: {left:?}");

        core.dispatch(mount_command(spec("rt-b")));
        let slot = core.hot.mounts.len() - 1;
        assert_eq!(
            core.hot.mount_order_ids[slot].last(),
            Some(q_id()),
            "paper law {paper_law}: its counter resumes above the id it used"
        );
    }
}

/// **A PAPER book's order whose mount lands later is confirmed at its bind** (no pass ever judges a paper book): the
/// boot, or the late join of its paper account, rests it in the book again and keeps it for the mount, and the mount's
/// bind confirms it at once, `Accepted` once, the entry spent.
#[test]
fn a_paper_books_order_of_a_mount_that_lands_later_is_confirmed_at_its_bind() {
    for late_join in [false, true] {
        let dir = Scratch::reserved(&format!("vco-restore-paper-bind-{late_join}"));
        let (next, events) = (cell(), Events::default());
        let mut config = config_on(&dir, Vec::new());
        config.strategy_factory = Some(spy_factory(&next, &events));
        let mut first = assembled(config);
        first.dispatch(mount_command(spec("rt-b")));
        let order_client_id = quote(&mut first, &next, 1);
        let mut snap = first.hot.engine.snapshot_state();
        drop(first);
        events.lock().unwrap().clear();
        for (_, order) in &mut snap.registry {
            order.status = OrderStatus::Accepted;
        }

        let mut config = open(config_on(&dir, Vec::new()));
        config.strategy_factory = Some(spy_factory(&next, &events));
        config.restored_paper_orders_gone = true;
        config.restored_engines = vec![snap];
        let mut paper =
            crate::runtime::test_support::sim_engine_with(RecordingClient::<OrderSessions> {
                rests_restored: true,
                ..RecordingClient::<OrderSessions>::default()
            });
        paper.set_tier(vike_model::AccountTier::Paper);
        let mut core = if late_join {
            config.not_running = vec![vike_execution::ArmingNotRunningView {
                account: vike_model::accounts::account_keys::AccountNamed::of(
                    "sim",
                    AccountLabel::Default,
                ),
                tier: None,
                reason: "no credentials".to_string(),
                block: Some(vike_model::ArmingBlock::NoCredentials),
                refusal_id: None,
            }];
            let sim = vike_model::accounts::account_keys::AccountRef::sole_account_of(Venue::Sim);
            let placeholder = crate::runtime::not_running_placeholder(
                RecordingClient::<OrderSessions>::default(),
                sim,
                "BTCUSDT",
            );
            let primary = vike_execution::testing::engine_on(
                Venue::User,
                "ETHUSDT",
                RecordingClient::<OrderSessions>::default(),
            );
            let mut core = core_of(primary, vec![(0.0, placeholder)], config);
            core.cold.engine_door = Some(
                crate::runtime::cold::account_change::engine_of_parcel::<
                    RecordingClient<OrderSessions>,
                >,
            );
            core.apply_account_change(vike_execution::AccountChange::add_engine(500.0, paper), NOW);
            core
        } else {
            core_of(paper, Vec::new(), config)
        };
        core.hot.engine.collect_applied_fills = true;
        let book = if late_join { 2 } else { 0 };
        let key = vike_order_sessions::test_support::key(order_client_id.as_str());
        let why = format!("late join {late_join}");
        assert!(core.engine(book).registry.contains_key(&key), "{why}: PREMISE, in the paper book");

        core.dispatch(mount_command(spec("rt-b")));
        core.dispatch_applied_fills();

        assert_eq!(heard(&events), vec![accepted_q()], "{why}: the mount hears it rests, once");
        assert!(
            core.rare & RARE_RESTORED_ORDERS == 0 && !core.restored_has(&order_client_id),
            "{why}: spent: {:?}",
            core.cold.restored_orders.values().map(|(_, s)| *s).collect::<Vec<_>>()
        );
    }
}

/// **A paper book's order that ENDED before its mount binds is told its end at the bind, never `Accepted`**: the boot
/// rested it in its book for a mount not mounted yet, then the operator cancels it, the book fills it whole, or a
/// liquidation takes it, before the mount lands (and longer before than its id's linger). The bind tells the mount the
/// book's end once (`Filled`; for a cancel, whose why the book's record keeps none of, a `Canceled` by the venue; for a
/// liquidation, a `Canceled` by the margin) and spends the entry; that told end retires it, so nothing more is heard
/// and the file forgets it.
#[test]
fn a_paper_books_order_that_ended_before_its_mount_binds_is_told_its_end_not_accepted() {
    use vike_model::events::CancelCause;
    for (end, cause) in [
        ("canceled", Some(CancelCause::Venue)),
        ("filled", None),
        ("liquidated", Some(CancelCause::Margin)),
    ] {
        let dir = Scratch::reserved(&format!("vco-restore-paper-bind-ended-{end}"));
        let (next, events) = (cell(), Events::default());
        let mut config = config_on(&dir, Vec::new());
        config.strategy_factory = Some(spy_factory(&next, &events));
        let mut first = assembled(config);
        first.dispatch(mount_command(spec("rt-b")));
        let order_client_id = quote(&mut first, &next, 1);
        let mut snap = first.hot.engine.snapshot_state();
        drop(first);
        events.lock().unwrap().clear();
        for (_, order) in &mut snap.registry {
            order.status = OrderStatus::Accepted;
        }
        let mut config = open(config_on(&dir, Vec::new()));
        config.strategy_factory = Some(spy_factory(&next, &events));
        config.restored_paper_orders_gone = true;
        config.restored_engines = vec![snap];
        let mut paper =
            crate::runtime::test_support::sim_engine_with(RecordingClient::<OrderSessions> {
                rests_restored: true,
                ..RecordingClient::<OrderSessions>::default()
            });
        paper.set_tier(vike_model::AccountTier::Paper);
        let mut core = core_of(paper, Vec::new(), config);
        core.hot.engine.collect_applied_fills = true;
        let key = vike_order_sessions::test_support::key(order_client_id.as_str());
        let why = end;
        assert!(core.hot.engine.registry.contains_key(&key), "{why}: PREMISE, in the paper book");

        let ended = match end {
            "canceled" => vec![Event::OrderCanceled(OrderCanceled {
                order_client_id: key,
                timestamp: 6,
                error: None,
                cause: CancelCause::User,
                filled_qty: None,
            })],
            "filled" => {
                let Event::Fill(half) = super::fills_while_down::half_fill(&order_client_id, "t-1")
                else {
                    unreachable!()
                };
                let fill = vike_model::events::FillEvent { last_qty: 1.0, ..half };
                let order = vike_model::events::OrderFilled {
                    order_client_id: key,
                    fill: fill.clone(),
                    timestamp: 6,
                };
                vec![Event::Fill(fill), Event::OrderFilled(order)]
            }
            // the venue's liquidation of the symbol's position: the book's fold picks the order as its leg
            // (no paper producer sends one yet; the fold is the same). The account holds a position to close, a
            // fill no order of ours made: a frame that closes nothing marks no order.
            _ => {
                let Event::Fill(half) = super::fills_while_down::half_fill(&order_client_id, "t-0")
                else {
                    unreachable!()
                };
                let held = vike_model::events::FillEvent {
                    order_client_id: vike_model::orders::client_id::OrderIdKey::EMPTY,
                    ..half
                };
                let liquidated = vike_model::events::PositionLiquidated {
                    venue: Venue::Sim,
                    symbol: "BTCUSDT".into(),
                    position_side: vike_model::events::PositionSide::Both,
                    qty: 0.0,
                    liquidation_price: 90.0,
                    fee: 0.0,
                    timestamp: 6,
                    trade_id: Some("liq-1".into()),
                    route_key: None,
                    fee_currency: None,
                };
                vec![Event::Fill(held), Event::PositionLiquidated(liquidated)]
            }
        };
        for event in ended {
            core.publish_to(0, event);
        }
        core.dispatch_applied_fills();
        let status = core.hot.engine.registry[&key].status;
        let ended = [OrderStatus::Canceled, OrderStatus::Filled, OrderStatus::Liquidated];
        assert!(ended.contains(&status), "{why}: PREMISE, its book ended it: {status:?}");
        assert!(heard(&events).is_empty(), "{why}: PREMISE, no mount heard it end");
        // its own end's id linger runs out while no mount owns it
        core.hot.engine.now_ms += ORDER_CLIENT_ID_PRUNE_LINGER_MS;
        core.dispatch_applied_fills();

        core.dispatch(mount_command(spec("rt-b")));
        core.dispatch_applied_fills();

        let end = match cause {
            Some(cause) => vike_model::OrderEventKind::Canceled { cause, error: None },
            None => vike_model::OrderEventKind::Filled,
        };
        let told = vec![(format!("{end:?}"), Some(q_id()))];
        assert_eq!(heard(&events), told, "{why}: its end, once, never Accepted");
        assert!(
            core.rare & RARE_RESTORED_ORDERS == 0 && !core.restored_has(&order_client_id),
            "{why}: spent"
        );

        core.hot.engine.now_ms += ORDER_CLIENT_ID_PRUNE_LINGER_MS;
        core.dispatch_applied_fills();
        assert_eq!(heard(&events), told, "{why}: nothing after the end it was told");
        let owned = file_owns(core, &dir);
        assert!(!owned.contains(&order_client_id), "{why}: the told end makes the file forget it");
    }
}

/// **A paper order the boot could not match to its book is settled at its mount's bind, never left waiting**: its
/// ownership line names no account (the mount traded the venue's default account), and the mount now trades a labelled
/// paper account of that venue, so the boot finds no book for it and it waits unadopted. The bind finds the mount's
/// book, which never held it: the mount hears it gone (`Canceled`, `CancelCause::PaperLostAtRestart`) once, the entry
/// is spent and counted gone.
#[test]
fn a_paper_order_the_boot_could_not_match_to_its_book_is_settled_at_its_mounts_bind() {
    let dir = Scratch::reserved("vco-restore-paper-bind-unmatched");
    let (next, events) = (cell(), Events::default());
    let order_client_id = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut config = open(config_on(&dir, Vec::new()));
    config.strategy_factory = Some(spy_factory(&next, &events));
    config.restored_paper_orders_gone = true;
    let mut paper =
        crate::runtime::test_support::sim_engine_with(RecordingClient::<OrderSessions> {
            rests_restored: true,
            ..RecordingClient::<OrderSessions>::default()
        });
    paper.route_key = vike_execution::testing::account_key("sim#ALT");
    paper.set_tier(vike_model::AccountTier::Paper);
    let primary = vike_execution::testing::engine_on(
        Venue::User,
        "ETHUSDT",
        RecordingClient::<OrderSessions>::default(),
    );
    let mut core = core_of(primary, vec![(1_000.0, paper)], config);
    core.hot.engine.collect_applied_fills = true;
    let key = vike_order_sessions::test_support::key(order_client_id.as_str());
    let stage = core.cold.restored_orders.get(key).map(|(_, s)| *s);
    let waiting = Some(OrderStageRestore::AwaitsMount { adopted: false });
    assert_eq!(stage, waiting, "PREMISE: the boot found no book for it");

    let alt = vike_execution::MountSpec {
        account: Some(AccountLabel::parse("ALT").unwrap()),
        ..spec("rt-b")
    };
    core.dispatch(mount_command(alt));
    core.dispatch_applied_fills();

    let gone = vike_model::OrderEventKind::Canceled {
        cause: vike_model::events::CancelCause::PaperLostAtRestart,
        error: None,
    };
    assert_eq!(heard(&events), vec![(format!("{gone:?}"), Some(q_id()))], "told gone once");
    assert!(!core.restored_has(&order_client_id), "spent");
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1, "counted gone");
}

/// **A VENUE order of the venue's default account is left to that account's pass when its mount binds on a labelled
/// PAPER account of the venue**: the mount quoted on the default (demo) account, so its line names no account; it comes
/// back on the paper `sim#ALT` and binds before the first pass. The line's book is the default account's, a venue's, so
/// the bind tells it nothing and forgets nothing; the default account's pass adopts it and the mount hears `Accepted`
/// once.
#[test]
fn a_default_accounts_venue_order_is_left_to_its_pass_when_its_mount_binds_on_a_paper_account() {
    let dir = Scratch::reserved("vco-restore-paper-bind-default-venue");
    let (next, events) = (cell(), Events::default());
    let order_client_id = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut config = open(config_on(&dir, Vec::new()));
    config.strategy_factory = Some(spy_factory(&next, &events));
    config.restored_paper_orders_gone = true;
    let mut demo =
        crate::runtime::test_support::sim_engine_with(RecordingClient::<OrderSessions>::default());
    demo.set_tier(vike_model::AccountTier::Demo);
    let mut paper =
        crate::runtime::test_support::sim_engine_with(RecordingClient::<OrderSessions> {
            rests_restored: true,
            ..RecordingClient::<OrderSessions>::default()
        });
    paper.route_key = vike_execution::testing::account_key("sim#ALT");
    paper.set_tier(vike_model::AccountTier::Paper);
    let mut core = core_of(demo, vec![(1_000.0, paper)], config);
    core.hot.engine.collect_applied_fills = true;

    let alt = vike_execution::MountSpec {
        account: Some(AccountLabel::parse("ALT").unwrap()),
        ..spec("rt-b")
    };
    core.dispatch(mount_command(alt));
    core.dispatch_applied_fills();
    assert!(heard(&events).is_empty(), "the bind tells the default account's order nothing");
    assert!(core.restored_has(&order_client_id), "it waits for that account's pass");

    // its account's pass, by its key: `sim` runs two accounts
    let listed = vec![report(&order_client_id, OrderStatus::Accepted)];
    core.reconcile_reports(pass_for("sim", Some("sim"), listed, Vec::new()));
    core.dispatch_applied_fills();
    assert_eq!(heard(&events), vec![accepted_q()], "its pass confirms it once");
    assert!(!core.restored_has(&order_client_id), "spent");
    assert!(file_owns(core, &dir).contains(&order_client_id), "the file still owns it");
}

/// 15 — **An explicit unmount before the pass withdraws the order from the restore**: the operator
/// removed the strategy, its rows left the collection, so the venue order stays an external one.
#[test]
fn an_unmounted_mounts_order_is_not_adopted() {
    let dir = Scratch::reserved("vco-restore-unmounted");
    let (next, events) = (cell(), Events::default());
    let order_client_id = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut core = restart_without_the_mount(&dir, &next, &events);
    core.dispatch(mount_command(spec("rt-b")));
    core.dispatch(unmount_command("rt-b"));

    run_held(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());

    assert!(core.hot.engine.registry.is_empty(), "not adopted");
    assert_eq!(core.cold.restore_counters, RestoreCounters::default());
    assert_eq!(alert_kinds(&core), vec![ReconcileDivergenceKind::UnknownOrder]);
}

/// 16 — **After the adoption a fresh quote is a new order beside the adopted one** (decision 0313): the strategy
/// placed nothing since the restart, so its quote takes the mount's next id (2) and reaches the client; nothing is
/// refused, and id 1 keeps naming the adopted order.
#[test]
fn after_the_adoption_a_fresh_quote_is_a_new_order_beside_the_adopted_one() {
    let dir = Scratch::reserved("vco-restore-overwrite");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());
    events.lock().unwrap().clear();

    assert_eq!(try_quote(&mut core, &nb), 1, "the quote reaches the client");

    let fresh = core.hot.engine.client.submissions.last().unwrap().order_client_id;
    assert!(
        !heard(&events).iter().any(|(kind, _)| kind.starts_with("Denied")),
        "{:?}",
        heard(&events)
    );
    assert_eq!(
        core.id_named(0, sid(2)).as_deref(),
        Some(vike_order_sessions::test_support::name(fresh).as_str()),
        "under the next id"
    );
    assert_eq!(
        core.id_named(0, q_id()).as_deref(),
        Some(order_client_id.as_str()),
        "the adopted order keeps its id"
    );
}

/// 17 — **A burst of 1,000 restored orders adopts in one pass**: every order lands in the registry,
/// every mount-side confirmation is delivered with its own id, the note lists a bounded sample, and
/// nothing is left buffered on the engine. (Correctness only; the core-hop tail is the latency gate's.)
#[test]
fn a_thousand_restored_orders_adopt_in_one_pass() {
    const N: usize = 1_000;
    let dir = Scratch::reserved("vco-restore-burst");
    let (nb, events) = (cell(), Events::default());
    let mut core = assembled(open(config_on(&dir, vec![spy_mount(&nb, &events)])));
    for i in 0..N {
        let order = OrderOwnerEntry {
            tag: Some(format!("t{i}")),
            oid: Some(sid(i as u64 + 1)),
            ..restored_q(&oid(&format!("r{i:04}")))
        };
        core.set_mount_of_name(&order.order_client_id, 0);
        let key = vike_order_sessions::test_support::key(order.order_client_id.as_str());
        core.restore_owned_order(0, key, order);
    }
    let reports: Vec<_> =
        (0..N).map(|i| report(&oid(&format!("r{i:04}")), OrderStatus::Accepted)).collect();

    run(&mut core, reports, Vec::new());

    assert_eq!(core.hot.engine.registry.len(), N);
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, N as u64);
    assert!(core.cold.restored_orders.is_empty());
    assert!(core.hot.engine.order_events.is_empty(), "everything was delivered");
    let got = heard(&events);
    assert_eq!(got.len(), N);
    assert!(
        got.iter().all(|(kind, id)| kind == "Accepted" && id.is_some()),
        "every one with its id"
    );
    let lines = said_restore_lines(&core);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let sample = nested(&lines[0], "orders");
    assert_eq!(param(&sample, "more"), "992", "the sample is bounded: {sample:?}");
}

/// 18 — **The ownership file is untouched by an adoption**: the entry is still there for the next
/// boot until the order dies and is pruned the ordinary way.
#[test]
fn an_adoption_does_not_touch_the_ownership_file() {
    let dir = Scratch::reserved("vco-restore-file-kept");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());
    drop(core);
    let on_disk = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
    assert!(
        on_disk.contains(order_client_id.as_str()) && !on_disk.contains("\"kind\":\"forget\""),
        "{on_disk}"
    );
}

/// Drive the `q` mount's quote and return how many orders it put on the venue client. Unlike
/// `quote`, which expects the order to exist, a REFUSED submit leaves the count at zero.
fn try_quote(core: &mut Core, next: &NextQuote) -> usize {
    *next.lock().unwrap() = Some(1);
    let before = core.hot.engine.client.submissions.len();
    core.drive_strategy_feed_status(
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        vike_model::FeedStatus::Live,
    );
    core.dispatch_applied_fills();
    core.hot.engine.client.submissions.len() - before
}

/// 19 — **A quote before any pass is never refused** (decision 0313, В1(a): the core refuses nothing after a
/// restart): the strategy that saved nothing places beside its restored order. The quote reaches the venue client
/// under the mount's next id (2), nothing is denied, and the restored order keeps id 1 and its collection row for the
/// pass to judge.
#[test]
fn a_quote_before_the_pass_is_never_refused_and_takes_the_next_id() {
    let dir = Scratch::reserved("vco-restore-tag-denied");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);

    assert_eq!(try_quote(&mut core, &nb), 1, "the submit reaches the venue client");

    let fresh = core.hot.engine.client.submissions.last().unwrap().order_client_id;
    assert!(
        !heard(&events).iter().any(|(kind, _)| kind.starts_with("Denied")),
        "{:?}",
        heard(&events)
    );
    assert_eq!(
        core.id_named(0, sid(2)).as_deref(),
        Some(vike_order_sessions::test_support::name(fresh).as_str()),
        "under the next id"
    );
    assert_eq!(
        core.id_named(0, q_id()).as_deref(),
        Some(order_client_id.as_str()),
        "the restored order keeps its id"
    );
    assert!(core.restored_has(&order_client_id), "still unadjudicated");
}

/// 21 — **A restored order the venue REPORTS closed retires its id, and it is never handed out again**: the mount
/// hears the restore's `Canceled`, id 1 names nothing, and the next quote takes id 2. One pass is enough (a terminal
/// row is proof).
#[test]
fn a_restored_order_reported_closed_retires_its_id_and_the_next_quote_takes_a_new_one() {
    let dir = Scratch::reserved("vco-restore-tag-denied-gone");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);

    run(&mut core, vec![report(&order_client_id, OrderStatus::Canceled)], Vec::new());
    let got = heard(&events);
    assert!(got.iter().any(|(k, id)| k.starts_with("Canceled") && *id == Some(q_id())), "{got:?}");
    assert!(core.cold.restored_orders.is_empty() && core.ids_count() == 0);

    assert_eq!(try_quote(&mut core, &nb), 1, "a new quote is accepted");
    let fresh = core.hot.engine.client.submissions.last().unwrap().order_client_id;
    assert_eq!(
        core.id_named(0, sid(2)).as_deref(),
        Some(vike_order_sessions::test_support::name(fresh).as_str()),
        "a new id"
    );
    assert_eq!(core.id_named(0, q_id()), None, "the retired one names nothing");
}

/// 23 — **A venue the gate has not opened never refuses**: its restored entry waits for ever (no
/// pass judges it); the submit behaves exactly as before.
#[test]
fn a_closed_venue_gate_never_refuses_a_quote() {
    let dir = Scratch::reserved("vco-restore-tag-denied-gate-off");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = assembled(config_on(&dir, vec![spy_mount(&nb, &events)]));
    assert!(core.restored_has(&order_client_id), "precondition: restored at boot");

    assert_eq!(try_quote(&mut core, &nb), 1);

    assert!(heard(&events).is_empty(), "no Denied: {:?}", heard(&events));
}

/// 24 — **A venue the gate keeps closed says so once at boot, and names both causes.** The default
/// gate is the declared table, closed for `sim`; the live root closes it for every venue when the
/// operator refused reconcile, and the note cannot tell the two apart, so it names both. One line
/// per venue, with the count of the restored orders that wait.
#[test]
fn a_closed_venue_gate_notes_the_waiting_venue_once_and_names_both_causes() {
    let dir = Scratch::reserved("vco-restore-gate-note");
    let (order_client_id, nb, events) = rest_one(&dir);
    let core = assembled(config_on(&dir, vec![spy_mount(&nb, &events)]));
    assert!(core.restored_has(&order_client_id), "precondition: restored at boot");

    // the one id names both causes, the restore table and a refused reconcile, in its words
    let off = NoteCoreRestore::OrderRestoreOff { venue: "sim".to_string(), count: 1 };
    assert!(off.to_string().contains("restore table"), "the table is a cause: {off}");
    assert!(off.to_string().contains("refused reconcile"), "a refusal is the other: {off}");
    assert_eq!(said_times(&core, off.error_code()), 1, "{:?}", core.cold.recent_notes);
    let lines = said_note(&core, NoteCoreRestoreId::OrderRestoreOff.word()).len();
    assert_eq!(lines, 1, "one line per venue: {:?}", core.cold.recent_notes);
}

/// A mount on the id and series of [`spy_mount`] that pulls its `q` quote on the next feed status:
/// a `cancel` of the id the restored order was placed under (decision 0313).
struct Puller;

impl Strategy<LiveBroker<'_>> for Puller {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: vike_model::FeedStatus) {
        vike_model::OrderBroker::cancel(broker, q_id());
    }
}

/// [`Puller`] mounted where the ownership file's `q` order was placed (mount `maker-b`).
fn puller_mount() -> Mount {
    Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("maker-b".to_string()),
        underlying_symbol: None,
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        interval: "1m".into(),
        strategy: Box::new(Puller).into(),
    }
}

/// Run the pulling mount once and deliver what it buffered.
fn pull_q(core: &mut Core) {
    core.drive_strategy_feed_status(
        vike_model::Venue::Sim,
        "BTCUSDT".into(),
        vike_model::FeedStatus::Live,
    );
    core.dispatch_applied_fills();
}

/// 25 — **A cancel by id of a restored order reaches no venue until the pass has registered it.**
/// The strategy's `cancel` resolves its id to the restored order client id (boot filed it) and
/// `Engine::cancel_order_with_intent` finds no live order under that order client id, because boot
/// touches no registry. Nothing is sent, the id and the collection row stay for the pass to
/// judge, and once the pass has adopted the order the same pull is a real cancel. A future change
/// that sent a cancel for an order the registry does not hold would make the early pull a real
/// hazard (the restored order cancelled by a clock nobody tied to the pass), and this test is the
/// tripwire.
#[test]
fn a_cancel_by_id_of_a_restored_order_waits_for_the_pass_to_register_it() {
    let dir = Scratch::reserved("vco-restore-cancel-before-pass");
    let (order_client_id, _nb, _events) = rest_one(&dir);
    let mut core = assembled(open(config_on(&dir, vec![puller_mount()])));
    assert_eq!(
        core.id_named(0, q_id()).as_deref(),
        Some(order_client_id.as_str()),
        "precondition: the id is back"
    );
    assert!(core.hot.engine.registry.is_empty(), "precondition: boot touches no registry");

    pull_q(&mut core);
    assert!(
        core.hot.engine.client.cancels.is_empty(),
        "an order the registry does not hold is never cancelled: {:?}",
        core.hot.engine.client.cancels
    );
    assert_eq!(
        core.id_named(0, q_id()).as_deref(),
        Some(order_client_id.as_str()),
        "the pull took no id away"
    );
    assert!(core.restored_has(&order_client_id), "the pass still has the order to judge");

    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());
    assert!(
        core.hot
            .engine
            .registry
            .contains_key(&vike_order_sessions::test_support::key(order_client_id.as_str())),
        "precondition: the pass adopted it"
    );
    pull_q(&mut core);
    assert_eq!(
        core.hot.engine.client.cancels,
        vec![order_client_id.clone()],
        "registered, the same pull is a real cancel"
    );
}
