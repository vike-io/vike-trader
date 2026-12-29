//! What a pass leaves alone (closed gate, off switch, out of scope) and whose account it judges.

use super::*;
use crate::runtime::test_support::said_times;
use vike_order_sessions::OrderSessions;

/// 5e — **An entry that leaves the restored collection leaves the unproven state with it.** The
/// prune of a terminal order's attribution (past the linger) and an explicit unmount both drop the
/// entry from `restored_orders`, its `Unproven` step with it, or it leaks an entry per such order for
/// the life of the process.
#[test]
fn an_entry_pruned_or_unmounted_leaves_the_unproven_state() {
    let dir = Scratch::reserved("vco-restore-unproven-pruned");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    run(&mut core, Vec::new(), Vec::new());
    assert!(core.unproven_named(&order_client_id).is_some(), "precondition: unproven");
    let order = core.hot.orders.id_of(&order_client_id).expect("the restored order is numbered");
    core.hot.order_client_id_terminal.push_back((order, 0));
    core.hot.engine.now_ms = ORDER_CLIENT_ID_PRUNE_LINGER_MS;
    core.dispatch_applied_fills();
    assert!(!core.restored_has(&order_client_id), "pruned past the linger");
    assert!(
        core.unproven_named(&order_client_id).is_none() && core.cold.restored_orders.is_empty(),
        "and out of the store, unproven step and all: {:?}",
        core.cold.restored_orders.values().map(|(_, s)| *s).collect::<Vec<_>>()
    );

    let dir = Scratch::reserved("vco-restore-unproven-unmounted");
    let (next, events) = (cell(), Events::default());
    let order_client_id = rest_one_on_a_runtime_mount(&dir, &next, &events);
    let mut core = restart_without_the_mount(&dir, &next, &events);
    run(&mut core, Vec::new(), Vec::new());
    assert!(
        core.unproven_named(&order_client_id).is_some(),
        "precondition: a pending entry is unproven"
    );
    core.dispatch(mount_command(spec("rt-b")));
    core.dispatch(unmount_command("rt-b"));
    assert!(
        core.unproven_named(&order_client_id).is_none() && core.cold.restored_orders.is_empty(),
        "unmounted: {:?}",
        core.cold.restored_orders.values().map(|(_, s)| *s).collect::<Vec<_>>()
    );
}

/// 6 — **A second pass changes nothing**, for each verdict: no second delivery, no recount, no
/// second note, no second registry write.
#[test]
fn a_second_pass_is_a_no_op_for_every_verdict() {
    for verdict in ["adopt", "gone", "filled", "unproven"] {
        let dir = Scratch::reserved("vco-restore-idem");
        let (order_client_id, nb, events) = rest_one(&dir);
        let mut core = restart(&dir, &nb, &events);
        let (orders, fills) = match verdict {
            "adopt" => (vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new()),
            // a terminal report is proof at once; silence ("unproven") needs the quiet passes
            "gone" => (vec![report(&order_client_id, OrderStatus::Canceled)], Vec::new()),
            "unproven" => (Vec::new(), Vec::new()),
            _ => (Vec::new(), vec![fill_of(&order_client_id)]),
        };
        run(&mut core, orders.clone(), fills.clone());
        let (counters, got, notes, registry) = (
            core.cold.restore_counters,
            heard(&events),
            restore_notes(&core),
            core.hot.engine.registry.len(),
        );
        assert_eq!(notes, 1, "{verdict}: the first pass left one note");

        run(&mut core, orders, fills);

        assert_eq!(core.cold.restore_counters, counters, "{verdict}: no recount");
        assert_eq!(heard(&events), got, "{verdict}: no second delivery");
        assert_eq!(restore_notes(&core), notes, "{verdict}: no second note");
        assert_eq!(core.hot.engine.registry.len(), registry, "{verdict}: no second registry write");
    }
}

/// 7 — **The gate off is inert**: with the DEFAULT gate (`sim` is no roster venue, so no row of the
/// table enables it) the entry waits, nothing is delivered or counted, and the venue order raises its
/// `UnknownOrder` exactly as before the feature. The default gate IS the declared table.
#[test]
fn a_venue_the_table_does_not_enable_restores_nothing() {
    let dir = Scratch::reserved("vco-restore-gate-off");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = assembled(config_on(&dir, vec![spy_mount(&nb, &events)]));
    assert!(core.restored_has(&order_client_id), "precondition: restored at boot");

    run_held(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());

    assert!(core.hot.engine.registry.is_empty());
    assert!(heard(&events).is_empty());
    assert_eq!(core.cold.restore_counters, RestoreCounters::default());
    assert!(core.restored_has(&order_client_id), "the entry waits for a later pass");
    assert_eq!(restore_notes(&core), 0);
    assert_eq!(alert_kinds(&core), vec![ReconcileDivergenceKind::UnknownOrder]);

    let default_gate = CoreConfig::default().restore_venue_gate;
    for &v in vike_model::VENUES {
        assert_eq!(
            default_gate(vike_model::Venue::from_word(v).unwrap()),
            vike_venues::venue_restore::restores_orders(vike_model::Venue::from_word(v).unwrap()),
            "{v}: the default gate is the declared table"
        );
    }
}

/// 8 — **`restore_orders_off` is inert** even when the collection holds entries and the gate is open.
#[test]
fn the_operator_off_switch_stops_the_hook() {
    let dir = Scratch::reserved("vco-restore-off");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    core.hot.config.restore_orders_off = true;

    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());

    assert!(core.hot.engine.registry.is_empty());
    assert!(heard(&events).is_empty());
    assert_eq!(core.cold.restore_counters, RestoreCounters::default());
    assert!(core.restored_has(&order_client_id));
    assert_eq!(restore_notes(&core), 0);
}

/// 9 — **Nothing restored costs nothing and changes nothing**: a first boot, a pass with a venue
/// order: no note, no counter, no registry write, and the `UnknownOrder` as before.
#[test]
fn a_core_with_nothing_restored_leaves_the_pass_as_it_was() {
    let dir = Scratch::reserved("vco-restore-empty");
    let (nb, events) = (cell(), Events::default());
    let mut core = assembled(open(config_on(&dir, vec![spy_mount(&nb, &events)])));
    assert!(core.cold.restored_orders.is_empty() && core.cold.pending_owners.is_empty());

    run_held(&mut core, vec![report(&oid("ext-1"), OrderStatus::Accepted)], Vec::new());

    assert!(core.hot.engine.registry.is_empty());
    assert_eq!(core.cold.restore_counters, RestoreCounters::default());
    assert_eq!(restore_notes(&core), 0);
    assert_eq!(alert_kinds(&core), vec![ReconcileDivergenceKind::UnknownOrder]);
}

/// 10 — **Entries outside the pass's scope stay for a later pass**: an entry on a symbol the engine
/// does not serve, and an old line with no venue or symbol, are not declared gone by a pass that
/// says nothing about them; the covered entry beside them is.
#[test]
fn entries_the_pass_cannot_speak_for_stay() {
    let dir = Scratch::reserved("vco-restore-scope");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    // no id on its line: one is minted at its restore, so it does not take the `q` order's
    let far = OrderOwnerEntry {
        symbol: Some("XYZUSDT".into()),
        tag: None,
        oid: None,
        ..restored_q(&oid("far-1"))
    };
    let old = OrderOwnerEntry {
        order_client_id: "old-1".into(),
        mount_id: "maker_b".into(),
        ..OrderOwnerEntry::default()
    };
    for o in [far, old] {
        core.set_mount_of_name(&o.order_client_id, 0);
        let key = vike_order_sessions::test_support::key(o.order_client_id.as_str());
        core.restore_owned_order(0, key, o);
    }

    run_silence_until_gone(&mut core);

    let left: Vec<&str> =
        core.cold.restored_orders.values().map(|(o, _)| o.order_client_id.as_str()).collect();
    assert_eq!(left, vec!["far-1", "old-1"], "only the covered entry was judged");
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1);
    let got = heard(&events);
    assert_eq!(got.len(), 1, "one Canceled, for {order_client_id}: {got:?}");
}

/// 11 — **The scope's account matches how the order's account was written, on both sides.** The
/// default account's entry carries no account and a labelled account's carries its label; a pass for
/// ONE account judges only its own entries (a silent `ALT` pass leaves the default entry alone), and
/// each adoption lands on its own engine.
#[test]
fn the_default_account_and_a_labelled_account_each_see_only_their_own_orders() {
    let dir = Scratch::reserved("vco-restore-accounts");
    let (ed, ea, (default_order_client_id, alt_order_client_id), mut core) = two_accounts(&dir);
    assert_eq!(core.restored_named(&default_order_client_id).unwrap().account, None);
    assert_eq!(
        core.restored_named(&alt_order_client_id).unwrap().account.and_then(|a| a.text()),
        Some("ALT")
    );

    // Silent ALT passes: ALT's order is gone; the default account's entry is not its business.
    for _ in 0..PASSES_TO_PROOF {
        core.reconcile_reports(pass_for("binance", Some("binance#ALT"), Vec::new(), Vec::new()));
        core.dispatch_applied_fills();
    }
    assert_eq!(heard(&ea).len(), 1, "ALT's mount hears its gone order: {:?}", heard(&ea));
    assert!(heard(&ed).is_empty(), "the default mount hears nothing from ALT's pass");
    assert!(core.restored_has(&default_order_client_id), "the default entry stays");
    assert!(!core.restored_has(&alt_order_client_id));

    // The default pass lists the default order: adopted onto engine 0 and nowhere else.
    core.reconcile_reports(pass_for(
        "binance",
        Some("binance"),
        vec![report_on("binance", &default_order_client_id, OrderStatus::Accepted)],
        Vec::new(),
    ));
    core.dispatch_applied_fills();
    assert!(
        core.hot.engine.registry.contains_key(&vike_order_sessions::test_support::key(
            default_order_client_id.as_str()
        )),
        "on the default engine"
    );
    assert!(core.hot.extra_engines[0].1.registry.is_empty(), "not on ALT's");
    assert_eq!(heard(&ed), vec![accepted_q()]);
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1);
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1);
}

/// 12 — **A labelled account's adoption lands on its engine and keeps its engine row.** The ALT pass
/// lists ALT's order: engine 1's registry holds it, `order_client_id_venue` routes its events there, and a real
/// cancel folds into engine 1 and reaches ALT's mount with its id.
#[test]
fn an_adopted_order_of_a_labelled_account_lands_on_that_accounts_engine() {
    let dir = Scratch::reserved("vco-restore-alt-engine");
    let (_ed, ea, (default_order_client_id, alt_order_client_id), mut core) = two_accounts(&dir);

    core.reconcile_reports(pass_for(
        "binance",
        Some("binance#ALT"),
        vec![report_on("binance", &alt_order_client_id, OrderStatus::Accepted)],
        Vec::new(),
    ));
    core.dispatch_applied_fills();

    assert!(
        core.hot.extra_engines[0].1.registry
            [&vike_order_sessions::test_support::key(alt_order_client_id.as_str())]
            .status
            .is_live()
    );
    assert!(core.hot.engine.registry.is_empty(), "not on the default engine");
    assert_eq!(core.row_of_name(&alt_order_client_id), Some(1), "its events route to engine 1");
    assert_eq!(heard(&ea), vec![accepted_q()]);
    assert!(core.restored_has(&default_order_client_id), "the default entry waits");

    let engine1 = &mut core.hot.extra_engines[0].1;
    core.hot.bus.publish(
        Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key(alt_order_client_id.as_str()),
            timestamp: 9,
            error: None,
            cause: vike_model::events::CancelCause::Venue,
            filled_qty: None,
        }),
        engine1,
    );
    core.dispatch_applied_fills();
    let got = heard(&ea);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[1].0.starts_with("Canceled") && got[1].1 == Some(q_id()), "{got:?}");
}

/// 13 — **A line this build cannot read is judged by no pass, and the boot counts it under its own word.** Such a
/// line can come from a newer build after a rollback: a venue word off this build's roster, or a label it cannot
/// parse. Here the order's mount trades on a `user` engine, the off-roster venue such a line must never be read as:
/// that engine's silent passes never declare it gone and its listing never adopts it. With the gate closed, the
/// boot's note names the word the line carries.
#[test]
fn a_line_this_build_cannot_read_is_judged_by_no_pass_and_noted_under_its_own_word() {
    let cases = [
        ("vco-restore-unread-venue", r#""venue":"no-such-venue""#, "no-such-venue"),
        ("vco-restore-unread-label", r#""venue":"user","account":"not a label""#, "user"),
    ];
    for (tag, words, noted_as) in cases {
        let dir = Scratch::created(tag);
        let line = format!(
            r#"{{"kind":"own","order_client_id":"u-1","mount_id":"maker_b","ts":{NOW},{words},"symbol":"BTCUSDT"}}"#
        );
        std::fs::write(dir.join(ORDER_OWNERS_FILE), format!("{line}\n")).unwrap();
        let (nb, events) = (cell(), Events::default());
        let boot = |open_gate: bool| {
            let mut mount = spy_mount(&nb, &events);
            mount.venue = Venue::User;
            let mut config = config_on(&dir, vec![mount]);
            if open_gate {
                config = open(config);
            }
            let mut engine = Engine::new(
                Account::new(1_000.0, Venue::User, None, BalanceMode::Delta),
                RiskGate::new(RiskLimits::new()),
                RecordingClient::<OrderSessions>::default(),
                Venue::User,
                "BTCUSDT",
            );
            engine.share_sessions(vike_order_sessions::test_support::table());
            engine.collect_applied_fills = true;
            core_of(engine, Vec::new(), config)
        };
        let id = oid("u-1");

        let closed = boot(false);
        assert!(closed.restored_has(&id), "{tag}: restored at boot");
        let note = NoteCoreRestore::OrderRestoreOff { venue: noted_as.to_string(), count: 1 };
        assert_eq!(
            said_times(&closed, note.error_code()),
            1,
            "{tag}: {:?}",
            closed.cold.recent_notes
        );
        drop(closed);

        let mut core = boot(true);
        assert_eq!(core.restored_named(&id).unwrap().venue, None, "{tag}: no venue, never `user`");
        for _ in 0..PASSES_TO_PROOF {
            core.reconcile_reports(pass_for("user", None, Vec::new(), Vec::new()));
            core.dispatch_applied_fills();
        }
        let listed = report_on("user", &id, OrderStatus::Accepted);
        core.reconcile_reports(pass_for("user", None, vec![listed], Vec::new()));
        core.dispatch_applied_fills();

        assert!(core.restored_has(&id), "{tag}: no pass judged it");
        assert_eq!(core.cold.restore_counters, RestoreCounters::default(), "{tag}");
        assert!(!core.hot.engine.registry.contains_key(&key(id.as_str())), "{tag}: not adopted");
        assert!(heard(&events).is_empty(), "{tag}: its mount heard nothing: {:?}", heard(&events));
        drop(core);
        let kept = std::fs::read_to_string(dir.join(ORDER_OWNERS_FILE)).unwrap();
        assert!(kept.lines().any(|l| l == line), "{tag}: its line is kept as read: {kept}");
    }
}
