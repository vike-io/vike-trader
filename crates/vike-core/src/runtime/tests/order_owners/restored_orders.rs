//! Order restore: the facts and the strategy id come back on the mount's new slot, on a terminal event and on an extra engine.

use super::*;

// ---------------------------------------------------------------------------------------------
// ORDER RESTORE: the facts an `own` carries, the strategy ids filed back at bind (decision 0313),
// the restored collection, the off switch and each mount's id floor.
// ---------------------------------------------------------------------------------------------

/// 9 — **The facts and the id come back on the mount's NEW slot** (decision 0313). B rests a `q` quote (its id 1);
/// the profile lists B first after the restart. The order is owned by slot 0, filed under slot 0's id 1 (and under
/// no other slot's), stamped with it, carried with every fact in the restored collection, and slot 0's counter
/// resumes above it; nothing is counted as adopted: adoption is the reconcile's, not the boot's.
#[test]
fn a_restart_restores_the_id_and_the_facts_on_the_mounts_new_slot() {
    let dir = Scratch::reserved("vco-owners-tag-boot");
    let (na, nb, h) = (cell(), cell(), heard());
    let mut first = assembled(config_on(
        &dir,
        vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)],
    ));
    let order_client_id = quote(&mut first, &nb, 1);
    assert_eq!(
        first.id_named(1, q_id()).as_deref(),
        Some(order_client_id.as_str()),
        "precondition: filed live"
    );
    drop(first);

    let second = assembled(config_on(
        &dir,
        vec![owner("B", "maker-b", &nb, &h), owner("A", "maker-a", &na, &h)],
    ));
    assert_eq!(second.mount_of_name(&order_client_id), Some(0));
    assert_eq!(
        second.id_named(0, q_id()).as_deref(),
        Some(order_client_id.as_str()),
        "the id, on B's slot 0"
    );
    assert_eq!(second.ids_count(), 1, "and nowhere else");
    assert_eq!(second.id_named(1, q_id()), None, "A has no claim on it");
    let stamped = second.hot.orders.strategy_ids(second.hot.orders.id_of(&order_client_id));
    assert_eq!(stamped, (Some(q_id()), None), "its events are stamped with it");
    assert_eq!(second.hot.mount_order_ids[0].last(), Some(q_id()), "B's next id is above it");
    assert_eq!(second.hot.mount_order_ids[1].last(), None, "A's counter is A's");
    assert_eq!(second.restored_named(&order_client_id), Some(&restored_q(&order_client_id)));
    assert_eq!(second.cold.restored_orders.len(), 1);
    assert_eq!(second.cold.restore_counters, RestoreCounters::default(), "nothing adopted at boot");
}

/// 10 — **A line from before the facts existed restores ownership, and an id minted for its mount** (decision 0313:
/// an old line names no `oid`). The entry sits in the collection with every other fact `None`, filed under its mount's
/// next id, and its fill still reaches the owner.
#[test]
fn an_old_line_without_facts_restores_ownership_only() {
    let dir = Scratch::created("vco-owners-old-own");
    let (na, nb, h) = (cell(), cell(), heard());
    std::fs::write(
        dir.join(ORDER_OWNERS_FILE),
        format!("{{\"kind\":\"own\",\"order_client_id\":\"old-1\",\"mount_id\":\"maker_b\",\"ts\":{NOW}}}\n"),
    )
    .unwrap();
    let mut second = assembled(config_on(
        &dir,
        vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)],
    ));
    assert_eq!(second.mount_of_name(&oid("old-1")), Some(1), "B owns it");
    assert_eq!(second.id_named(1, sid(1)).as_deref(), Some("old-1"), "under B's id minted at boot");
    assert_eq!(second.ids_count(), 1);
    let held = second.restored_named(&oid("old-1")).expect("ownership alone is a restored entry");
    assert_eq!(
        *held,
        OrderOwnerEntry {
            order_client_id: "old-1".into(),
            mount_id: "maker_b".into(),
            oid: Some(sid(1)),
            ..OrderOwnerEntry::default()
        }
    );
    fill(&mut second, &oid("old-1"), 1, 1.0, 100.0);
    assert_eq!(h.lock().unwrap().clone(), vec![("B", 1.0)], "its fill still reaches B");
}

/// 11 — **An order with facts but no id restores under one minted for its mount.** A submit no placing verb made (a
/// stop, a flatten, a plain `Submit`) is recorded with its venue and symbol and no label or id; the restore files it
/// under its mount's next id, which no strategy knows (decision 0313).
#[test]
fn an_order_its_line_names_no_id_is_restored_under_a_minted_one() {
    let dir = Scratch::reserved("vco-owners-untagged");
    let (nb, h) = (cell(), heard());
    let mut first = assembled(config_on(&dir, vec![owner("B", "maker-b", &nb, &h)]));
    let req = OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        timestamp: 1,
        ..Default::default()
    };
    let order_client_ids = first.apply_strategy_intent(OrderIntent::Submit(Box::new(req)), 1, 0);
    drop(first);

    let second = assembled(config_on(&dir, vec![owner("B", "maker-b", &nb, &h)]));
    let mut want = restored_q(&order_client_ids[0]);
    want.tag = None;
    // minted at the boot: the slot's first id (its line named none, so no floor)
    want.oid = Some(sid(1));
    assert_eq!(second.restored_named(&order_client_ids[0]), Some(&want));
    assert_eq!(second.mount_of_name(&order_client_ids[0]), Some(0));
    assert_eq!(second.id_named(0, sid(1)).as_deref(), Some(order_client_ids[0].as_str()));
}

/// 12 — **A pending entry brings its id when its runtime mount lands; an unmount takes both
/// away.** B's mount is absent at boot: its order waits, filed under no id and with no collection row. The
/// runtime mount of B's id binds it onto the new slot, its id included; unmounting that mount takes the
/// slot's orders out of the id index and drops the collection rows of the slot.
#[test]
fn a_pending_entry_binds_with_its_id_and_an_unmount_drops_both() {
    let dir = Scratch::reserved("vco-owners-tag-pending");
    let (na, nb, h) = (cell(), cell(), heard());
    let mut first = assembled(config_on(
        &dir,
        vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)],
    ));
    let resting = quote(&mut first, &nb, 1);
    drop(first);

    let step = Arc::new(TestMutex::new(Step::Idle));
    let rt_heard: Heard = heard();
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut config = config_on(&dir, Vec::new());
    config.strategy_factory = Some(quoter_factory("RT", &step, &rt_heard, None, &loaded));
    let mut second = assembled(config);
    assert_eq!(second.ids_count(), 0, "no slot, no id");
    assert!(!second.restored_has(&resting), "and no mounted slot's entry while it waits");
    assert_eq!(
        second.cold.restored_orders.values().map(|(_, s)| *s).collect::<Vec<_>>(),
        [crate::runtime::cold::restore::OrderStageRestore::AwaitsMount { adopted: false }],
        "it waits for its mount"
    );
    assert_eq!(
        second
            .cold
            .pending_owners
            .get(vike_model::MountId::new("maker_b"))
            .and_then(|p| p.ids_floor),
        Some(q_id()),
        "its mount's floor waits with it"
    );

    second.dispatch(mount_command(spec("maker-b")));
    assert_eq!(
        second.id_named(0, q_id()).as_deref(),
        Some(resting.as_str()),
        "the id, on the new slot"
    );
    assert_eq!(
        second.hot.mount_order_ids[0].last(),
        Some(q_id()),
        "the slot's next id is above it"
    );
    assert_eq!(second.restored_named(&resting), Some(&restored_q(&resting)));

    second.dispatch(unmount_command("maker-b"));
    assert_eq!(second.ids_count(), 0, "the unmount took the slot's ids out");
    assert!(second.cold.restored_orders.is_empty(), "and its restored rows");
}

/// 13 — **`restore_orders_off` restores ownership and fills as before and nothing else**: no id,
/// no collection row, at boot or on a runtime mount; the fill still reaches its owner.
#[test]
fn restore_orders_off_restores_no_id_and_fills_no_collection() {
    let dir = Scratch::reserved("vco-owners-restore-off");
    let (na, nb, h) = (cell(), cell(), heard());
    let mut first = assembled(config_on(
        &dir,
        vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)],
    ));
    let order_client_id = quote(&mut first, &nb, 1);
    drop(first);

    let mut config =
        config_on(&dir, vec![owner("A", "maker-a", &na, &h), owner("B", "maker-b", &nb, &h)]);
    config.restore_orders_off = true;
    let mut second = assembled(config);
    assert_eq!(second.mount_of_name(&order_client_id), Some(1), "ownership is restored as today");
    assert_eq!(second.ids_count(), 0, "no id");
    assert!(second.cold.restored_orders.is_empty(), "no collection row");
    fill(&mut second, &order_client_id, 1, 1.0, 100.0);
    assert_eq!(h.lock().unwrap().clone(), vec![("B", 1.0)], "the fill reaches B as before");
    assert_eq!(second.hot.mount_attribution[1].size, 1.0, "and B's ledger");
    drop(second);

    // The runtime-mount path is switched off the same way.
    let step = Arc::new(TestMutex::new(Step::Idle));
    let loaded = Arc::new(TestMutex::new(Vec::new()));
    let mut config = config_on(&dir, Vec::new());
    config.restore_orders_off = true;
    config.strategy_factory = Some(quoter_factory("RT", &step, &heard(), None, &loaded));
    let mut third = assembled(config);
    third.dispatch(mount_command(spec("maker-b")));
    assert_eq!(third.mount_of_name(&order_client_id), Some(0), "the runtime mount owns it");
    assert!(third.ids_count() == 0 && third.cold.restored_orders.is_empty());
}

/// 16 — **A terminal event for a restored order client id reaches the strategy WITH its id** (decision 0313), which
/// is what a strategy matches its own orders by. The registry is given the order the way the adoption step will (the
/// test stands in for it), then the venue's cancel is folded and delivered: the mount hears `Canceled` stamped with
/// id 1, and the id is retired.
#[test]
fn a_terminal_event_for_a_restored_order_client_id_is_stamped_with_its_restored_id() {
    let dir = Scratch::reserved("vco-owners-stamp");
    let (nb, events) = (cell(), Events::default());
    let mut first = assembled(config_on(&dir, vec![spy_mount(&nb, &events)]));
    let order_client_id = quote(&mut first, &nb, 1);
    drop(first);

    let mut second = assembled(config_on(&dir, vec![spy_mount(&nb, &events)]));
    assert_eq!(
        second.id_named(0, q_id()).as_deref(),
        Some(order_client_id.as_str()),
        "precondition: restored"
    );
    // What the adoption step will do: the order is back in the registry, resting.
    let request = OrderRequest {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        timestamp: 1,
        ..Default::default()
    };
    let mut adopted = vike_model::OrderRecord::new(request);
    adopted.status = vike_model::OrderStatus::Accepted;
    second
        .hot
        .engine
        .registry
        .insert(vike_order_sessions::test_support::key(order_client_id.as_str()), adopted);

    second.hot.bus.publish(
        Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 5,
            error: None,
            cause: vike_model::events::CancelCause::Venue,
            filled_qty: None,
        }),
        &mut second.hot.engine,
    );
    second.dispatch_applied_fills();

    let heard = events.lock().unwrap().clone();
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(heard[0].0.contains("Canceled"), "{heard:?}");
    assert_eq!(heard[0].1, Some(q_id()), "stamped with the RESTORED id: {heard:?}");
    assert_eq!(second.ids_count(), 0, "and the terminal retired it");
}

/// 17 — **A restored order on an EXTRA engine keeps its engine.** Two accounts of one venue; the
/// mount on account `ALT` rests a quote on engine 1. After the restart the order is owned, filed under its id,
/// carries its account label in the collection and has its `order_client_id_venue` row back, so its lifecycle
/// events route to engine 1 and not to the primary.
#[test]
fn a_restored_order_on_an_extra_engine_keeps_its_engine_row() {
    let dir = Scratch::reserved("vco-owners-extra-engine");
    let (nd, na, h) = (cell(), cell(), heard());
    let mount = |label: &'static str, cid: &str, account: AccountLabel, next: &NextQuote| {
        let mut m = owner(label, cid, next, &h);
        m.venue = vike_model::Venue::Binance;
        m.account = Some(account);
        m
    };
    let build = || {
        let mut config = config_on(
            &dir,
            vec![
                mount("D", "m-default", AccountLabel::Default, &nd),
                mount("ALT", "m-alt", AccountLabel::parse("ALT").unwrap(), &na),
            ],
        );
        config.seed_cash = 1_000.0;
        crate::runtime::test_support::core_of(
            binance_engine("binance", 1_000.0),
            vec![(2_000.0, binance_engine("binance#ALT", 2_000.0))],
            config,
        )
    };

    let mut first = build();
    *na.lock().unwrap() = Some(1);
    first.drive_strategy_feed_status(
        vike_model::Venue::Binance,
        "BTCUSDT".into(),
        FeedStatus::Live,
    );
    let order_client_id =
        first.hot.extra_engines[0].1.client.submissions.last().expect("ALT quoted").order_client_id;
    assert_eq!(
        first.row_of_name(&vike_order_sessions::test_support::name(order_client_id)),
        Some(1),
        "precondition: minted on engine 1"
    );
    drop(first);

    let second = build();
    assert_eq!(
        second.mount_of_name(&vike_order_sessions::test_support::name(order_client_id)),
        Some(1)
    );
    assert_eq!(
        second.row_of_name(&vike_order_sessions::test_support::name(order_client_id)),
        Some(1),
        "the engine row is back"
    );
    let held = second
        .restored_named(&vike_order_sessions::test_support::name(order_client_id))
        .expect("restored");
    assert_eq!(held.account.and_then(|a| a.text()), Some("ALT"));
    assert_eq!(held.venue, Some(vike_model::Venue::Binance));
    assert_eq!(held.tag.as_deref(), Some("q"));
    assert_eq!(held.oid, Some(q_id()));
    assert_eq!(
        second.id_named(1, q_id()).as_deref(),
        Some(vike_order_sessions::test_support::name(order_client_id).as_str())
    );
}
