//! The pass's verdicts on a restored order: adopted, external, unproven, gone, filled while down.

use super::*;
use crate::runtime::test_support::{param, said_note, said_restore_lines, sampled};
use vike_order_sessions::OrderSessions;

/// `stage_restored` — **`OrderStageRestore::Restored`: a mounted mount's order on a running account waits for its
/// account's first pass.** Nothing is heard or sent meanwhile, and a modify does not read it as absent; the pass that
/// lists it confirms it to its mount once and spends the entry.
#[test]
fn stage_restored() {
    let dir = Scratch::reserved("vco-restore-stage-restored");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    core.hot.engine.tier = vike_model::AccountTier::Demo;
    let key = vike_order_sessions::test_support::key(order_client_id.as_str());
    let stage = |core: &Core| core.cold.restored_orders.get(key).map(|(_, s)| *s);
    assert_eq!(stage(&core), Some(OrderStageRestore::Restored));
    let sent = core.hot.engine.client.submissions.len();

    core.dispatch_applied_fills();
    assert!(heard(&events).is_empty(), "nothing heard while it waits: {:?}", heard(&events));
    assert_eq!(core.hot.engine.client.submissions.len(), sent, "nothing placed");
    assert!(core.hot.engine.client.cancels.is_empty(), "nothing cancelled");
    assert!(!core.modify_names_no_order(key), "a modify does not call it absent");

    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());

    assert_eq!(heard(&events), vec![accepted_q()], "confirmed once");
    assert_eq!(stage(&core), None, "the entry is spent");
}

/// 1 — **ADOPT.** The venue still reports the order: the registry holds it live, its mount hears
/// `Accepted` stamped with the RESTORED id, the collection is spent, the counter and one note say
/// so, and the order raises no `UnknownOrder`.
#[test]
fn a_resting_order_is_adopted_and_its_mount_hears_accepted_with_its_id() {
    let dir = Scratch::reserved("vco-restore-adopt");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    assert!(core.hot.engine.registry.is_empty(), "precondition: the registry starts empty");

    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());

    assert!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(order_client_id.as_str())]
            .status
            .is_live(),
        "adopted live"
    );
    assert_eq!(
        heard(&events),
        vec![accepted_q()],
        "the mount's liveness confirmation, with its id"
    );
    assert!(core.cold.restored_orders.is_empty(), "the collection is spent");
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1);
    assert_eq!(
        (
            core.cold.restore_counters.restored_orders_gone,
            core.cold.restore_counters.restored_orders_filled_while_down
        ),
        (0, 0)
    );
    let lines = said_restore_lines(&core);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let orders = sampled(&lines[0], "orders");
    assert!(
        orders.iter().any(|o| o == order_client_id.as_str()),
        "the note names the order client id"
    );
    assert!(alert_kinds(&core).is_empty(), "adoption precedes the diff: {:?}", alert_kinds(&core));
    assert_eq!(
        core.id_named(0, q_id()).as_deref(),
        Some(order_client_id.as_str()),
        "the id still names the order"
    );
}

/// 2 — **The headline.** After the adoption a REAL venue cancel folds against the adopted order and
/// reaches the mount's `on_order_event` stamped with the restored id, and the id is
/// retired: the delivery that restore exists for.
#[test]
fn a_real_cancel_after_the_adoption_reaches_the_mount_with_the_restored_id() {
    let dir = Scratch::reserved("vco-restore-real-cancel");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());
    events.lock().unwrap().clear();

    core.hot.bus.publish(
        Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 9,
            error: None,
            cause: vike_model::events::CancelCause::Venue,
            filled_qty: None,
        }),
        &mut core.hot.engine,
    );
    core.dispatch_applied_fills();

    let got = heard(&events);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].0.starts_with("Canceled"), "{got:?}");
    assert_eq!(got[0].1, Some(q_id()), "stamped with the restored id: {got:?}");
    assert_eq!(core.ids_count(), 0, "the terminal retired the id");
}

/// 3 — **Group 2 stays external.** A venue order the file does not know is not adopted and still
/// raises its `UnknownOrder`; the restored order beside it is adopted and raises none.
#[test]
fn a_venue_order_the_file_does_not_know_stays_external() {
    let dir = Scratch::reserved("vco-restore-external");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);

    run_held(
        &mut core,
        vec![
            report(&order_client_id, OrderStatus::Accepted),
            report(&oid("ext-1"), OrderStatus::Accepted),
        ],
        Vec::new(),
    );

    assert!(
        core.hot
            .engine
            .registry
            .contains_key(&vike_order_sessions::test_support::key(order_client_id.as_str()))
    );
    assert!(
        !core.hot.engine.registry.contains_key(&key("ext-1")),
        "an external order is untouched"
    );
    assert_eq!(alert_kinds(&core), vec![ReconcileDivergenceKind::UnknownOrder]);
    assert_eq!(heard(&events), vec![accepted_q()], "the external order reached no mount");
    assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1);
}

/// The venue's replay of one execution as a bridge emits it (`[Fill, wrap]`), folded.
fn replay_partial(core: &mut Core, order_client_id: &OrderClientId, trade_id: &str, qty: f64) {
    let fill = vike_model::events::FillEvent {
        trade_id: TradeId::new(trade_id).unwrap(),
        ..super::runtime_mount_tests::order_client_id_fill(order_client_id.as_str(), 1, qty, 100.0)
    };
    core.hot.bus.publish(Event::Fill(fill.clone()), &mut core.hot.engine);
    let wrap = vike_model::events::OrderPartiallyFilled {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        fill,
        timestamp: 6,
    };
    core.hot.bus.publish(Event::OrderPartiallyFilled(wrap), &mut core.hot.engine);
    core.dispatch_applied_fills();
}

/// **A fill the adoption's report already holds is not counted twice** (an IBKR order partly filled while the node was
/// down, its execution replayed by the next rebuilt connection under an id the engine never saw). `filled_qty` stays
/// the venue's, the position books the execution once, and a genuinely new fill still counts.
#[test]
fn a_partial_fill_inside_the_adopted_report_is_not_counted_again_when_it_is_replayed() {
    let dir = Scratch::reserved("vco-restore-partial-replay");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    let row = OrderStatusReport {
        filled_qty: 0.4,
        average_price: 100.0,
        ..report(&order_client_id, OrderStatus::PartiallyFilled)
    };
    let fill = FillReport { last_qty: 0.4, ..fill_of(&order_client_id) };
    let replayed = fill.trade_id.to_string();

    run(&mut core, vec![row], vec![fill]);
    assert_eq!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(order_client_id.as_str())]
            .filled_qty,
        0.4,
        "seeded by the report"
    );

    replay_partial(&mut core, &order_client_id, &replayed, 0.4);
    let order = &core.hot.engine.registry
        [&vike_order_sessions::test_support::key(order_client_id.as_str())];
    assert_eq!(order.filled_qty, 0.4, "the replay is inside the report");
    assert_eq!(order.average_fill_price, 100.0);
    let position = vike_model::events::PositionSide::Both;
    assert_eq!(core.hot.engine.position_size(position), 0.4, "the position books it once");

    replay_partial(&mut core, &order_client_id, "t-new", 0.1);
    assert!(
        (core.hot.engine.registry
            [&vike_order_sessions::test_support::key(order_client_id.as_str())]
            .filled_qty
            - 0.5)
            .abs()
            < 1e-12,
        "a new fill counts"
    );
    assert!((core.hot.engine.position_size(position) - 0.5).abs() < 1e-12);
}

/// **A report older than its fill rows holds none of them**: its execution is counted when it is replayed, not lost.
#[test]
fn a_fill_row_beyond_the_adopted_report_is_counted_when_it_arrives() {
    let dir = Scratch::reserved("vco-restore-partial-lag");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    let fill = FillReport { last_qty: 0.4, ..fill_of(&order_client_id) };
    let replayed = fill.trade_id.to_string();

    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], vec![fill]);
    replay_partial(&mut core, &order_client_id, &replayed, 0.4);

    assert_eq!(
        core.hot.engine.registry[&vike_order_sessions::test_support::key(order_client_id.as_str())]
            .filled_qty,
        0.4
    );
}

/// 3b — **A stop the report does not list is UNPROVEN, not gone, when the client lists no trigger
/// orders** (`ReconcileClient::lists_trigger_orders`, default `false`): the venue may keep it where the
/// client does not look (okx's algo list). No mount is told, the id and the collection row stay,
/// the file keeps the entry, ONE note says so, and a repeat pass is silent.
#[test]
fn an_absent_stop_is_held_unproven_not_gone_when_the_client_lists_no_trigger_orders() {
    let dir = Scratch::reserved("vco-restore-unproven-stop");
    let (order_client_id, nb, events) = rest_one_stop(&dir);
    let mut core = restart(&dir, &nb, &events);

    run(&mut core, Vec::new(), Vec::new());

    assert!(heard(&events).is_empty(), "no mount is told: {:?}", heard(&events));
    assert!(core.restored_has(&order_client_id), "the entry stays for a later pass");
    assert_eq!(
        core.id_named(0, q_id()).as_deref(),
        Some(order_client_id.as_str()),
        "the id is untouched"
    );
    assert_eq!(core.cold.restore_counters, RestoreCounters::default(), "nothing counted");
    let unproven = said_note(&core, NoteCoreRestoreId::Unproven.word());
    assert!(unproven.iter().any(|code| param(code, "count") == "1"), "the note: {unproven:?}");
    assert_eq!(restore_notes(&core), 1);

    run(&mut core, Vec::new(), Vec::new());
    assert_eq!(restore_notes(&core), 1, "once per order, not once per pass: {:?}", core.hot.recent);
    assert!(file_owns(core, &dir).contains(&order_client_id), "the ownership file keeps the entry");
}

/// 3c — **…and a client that DOES list trigger orders speaks for it**: the same silence, on a pass
/// carrying the claim and after the quiet passes, is gone — the mount hears the restore reason with
/// its id and the file forgets the entry — and the entry leaves the unproven edge set. Without the
/// claim the quiet passes alone never get there (the stop stays held however long the silence).
#[test]
fn an_absent_stop_is_gone_when_the_client_lists_trigger_orders() {
    let dir = Scratch::reserved("vco-restore-claimed-stop");
    let (order_client_id, nb, events) = rest_one_stop(&dir);
    let mut core = restart(&dir, &nb, &events);
    run_silence_until_gone(&mut core); // no claim: every quiet pass is counted, none proves a stop
    assert!(core.unproven_named(&order_client_id).is_some(), "precondition: held first");
    assert!(heard(&events).is_empty() && core.restored_has(&order_client_id));

    run_claiming_trigger_orders(&mut core, Vec::new(), Vec::new());

    let got = heard(&events);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].0.contains(RESTORE_GONE), "{got:?}");
    assert_eq!(got[0].1, Some(q_id()), "{got:?}");
    assert!(
        core.cold.restored_orders.is_empty() && core.unproven_named(&order_client_id).is_none()
    );
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1);
    assert!(!file_owns(core, &dir).contains(&order_client_id), "the file forgets it");
}

/// 3d — **A LISTED stop is adopted whatever the client claims**: the claim governs silence only.
#[test]
fn a_listed_stop_is_adopted_with_or_without_the_claim() {
    for claim in [false, true] {
        let dir = Scratch::reserved("vco-restore-listed-stop");
        let (order_client_id, nb, events) = rest_one_stop(&dir);
        let mut core = restart(&dir, &nb, &events);
        let row = OrderStatusReport {
            side: -1,
            order_type: vike_model::OrderType::Stop,
            ..report(&order_client_id, OrderStatus::Accepted)
        };
        if claim {
            run_claiming_trigger_orders(&mut core, vec![row], Vec::new());
        } else {
            run(&mut core, vec![row], Vec::new());
        }
        let adopted = core
            .hot
            .engine
            .registry
            .get(&vike_order_sessions::test_support::key(order_client_id.as_str()))
            .unwrap_or_else(|| panic!("claim {claim}"));
        assert!(adopted.request.reduce_only, "claim {claim}: terms from the file");
        assert_eq!(adopted.request.trigger_price, Some(90.0), "claim {claim}");
        assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1, "claim {claim}");
    }
}

/// Boot 1 of a TAKE-PROFIT on `venue`: a reduce-only sell `Limit` at 110 rests under mount `maker-b` on `venue`/`BTCUSDT`,
/// minted through the one writer like [`rest_stop`]'s stop, then the process "dies"; boot 2 over the same file, gate
/// open. Returns the order client id, the mount's events and the boot-2 core.
fn restart_with_take_profit(dir: &Scratch, venue: Venue) -> (OrderClientId, Events, Core) {
    let (next, events) = (cell(), Events::default());
    let build = |open_gate: bool| {
        let mut m = spy_mount(&next, &events);
        m.venue = venue;
        let mut config = config_on(dir, vec![m]);
        if open_gate {
            config = open(config);
        }
        let mut engine = vike_execution::testing::engine_on(
            venue,
            "BTCUSDT",
            RecordingClient::<OrderSessions>::default(),
        );
        engine.collect_applied_fills = true;
        core_of(engine, Vec::new(), config)
    };
    let mut first = build(false);
    let order_client_id = oid("tp-q");
    let key = vike_order_sessions::test_support::key(order_client_id.as_str());
    let mut resting = vike_model::OrderRecord::new(vike_model::OrderRequest {
        order_client_id: key,
        venue,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(110.0),
        reduce_only: true,
        ..Default::default()
    });
    resting.status = OrderStatus::Accepted;
    first.hot.engine.registry.insert(key, resting);
    let order = first.numbered(order_client_id.as_str());
    first.own_order_client_id(order, 0, Some((q_id(), "q")));
    drop(first);
    events.lock().unwrap().clear();
    let second = build(true);
    (order_client_id, events, second)
}

/// 3e — **A restored take-profit absent from a DUKASCOPY pass stays held** (RISK-3's protection hold,
/// `vike_venues::venue_restore::PROTECTION_HOLD_RESTORE_VENUES`): a reduce-only limit is a price on a filled order there,
/// which a restarted client cannot name, so however many quiet passes are counted it stays UNPROVEN, its step says its
/// kind is not listed (a resumed modify never reads the silence as its end), no mount is told and the entry stays. The
/// control: the same take-profit on binance, a venue off the list, is gone after the quiet passes as ever.
#[test]
fn a_restored_take_profit_absent_from_a_dukascopy_pass_stays_held() {
    for venue in [Venue::Dukascopy, Venue::Binance] {
        let held = vike_venues::venue_restore::PROTECTION_HOLD_RESTORE_VENUES.contains(&venue);
        let dir = Scratch::reserved(&format!("vco-restore-take-profit-{venue}"));
        let (take_profit, events, mut core) = restart_with_take_profit(&dir, venue);
        let entry =
            core.restored_named(&take_profit).expect("PREMISE: the take-profit is restored");
        assert!(entry.reduce_only, "{venue}: PREMISE: the line says reduce-only: {entry:?}");

        for _ in 0..PASSES_TO_PROOF {
            core.reconcile_reports(pass_for(venue.word(), None, Vec::new(), Vec::new()));
            core.dispatch_applied_fills();
        }

        if held {
            assert!(
                matches!(
                    core.unproven_named(&take_profit),
                    Some(&OrderStageRestore::Unproven {
                        quiet: RESTORE_QUIET_PASSES,
                        kind_listed: false,
                        ..
                    })
                ),
                "{venue}: held with every quiet pass counted: {:?}",
                core.unproven_named(&take_profit)
            );
            assert!(heard(&events).is_empty(), "{venue}: no mount is told: {:?}", heard(&events));
            assert!(core.restored_has(&take_profit), "{venue}: the entry stays");
        } else {
            let got = heard(&events);
            assert_eq!(got.len(), 1, "{venue}: {got:?}");
            assert!(got[0].0.contains(RESTORE_GONE), "{venue}: gone by silence: {got:?}");
            assert!(!core.restored_has(&take_profit), "{venue}: the entry is spent");
        }
    }
}

/// 4 — **GONE needs proof; silence alone makes an order UNPROVEN** (the audit's G2). One pass that
/// does not list the order proves nothing: the mount hears no "cancelled", the id, the collection
/// row and the file entry stay, nothing is counted gone, and one note says why. Only the quiet
/// passes ([`RESTORE_QUIET_PASSES`]) make it gone: then the mount hears a synthetic `Canceled` with
/// the restore reason, stamped with the restored id, and the id, the collection row and the FILE
/// entry are gone.
#[test]
fn an_absent_order_is_unproven_then_gone_the_mount_hears_the_reason_and_the_file_forgets_it() {
    let dir = Scratch::reserved("vco-restore-gone");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);

    run(&mut core, Vec::new(), Vec::new());

    assert!(heard(&events).is_empty(), "silence alone cancels nothing: {:?}", heard(&events));
    assert!(core.restored_has(&order_client_id), "kept");
    assert_eq!(core.id_named(0, q_id()).as_deref(), Some(order_client_id.as_str()), "the id stays");
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 0);
    let unproven = said_note(&core, NoteCoreRestoreId::Unproven.word());
    assert!(unproven.iter().any(|code| param(code, "count") == "1"), "{unproven:?}");
    for _ in 1..PASSES_TO_PROOF - 1 {
        run(&mut core, Vec::new(), Vec::new());
        assert!(heard(&events).is_empty() && core.restored_has(&order_client_id));
    }

    run(&mut core, Vec::new(), Vec::new());

    let got = heard(&events);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].0.starts_with("Canceled"), "{got:?}");
    assert!(got[0].0.contains(RESTORE_GONE), "the cause rides the event: {got:?}");
    assert_eq!(got[0].1, Some(q_id()), "stamped with its restored id: {got:?}");
    assert_eq!(core.ids_count(), 0, "the id is retired");
    assert!(core.cold.restored_orders.is_empty());
    assert!(core.hot.engine.registry.is_empty(), "a gone order is never put in the registry");
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1);
    assert_eq!(restore_notes(&core), 2, "the hold and the verdict: {:?}", core.hot.recent);
    assert!(!file_owns(core, &dir).contains(&order_client_id), "the ownership entry is forgotten");
}

/// 4a — **A restored order the venue lists LIQUIDATED is told the margin's end**, the word a paper book's liquidated
/// order is told (`boot_restore.rs`'s `paper_restore_word`): one fact, one cause. Nothing of it rests, so it is gone
/// at once; its mount hears `Canceled` for `CancelCause::Margin` once, under its restored id, and the file forgets it.
#[test]
fn a_restored_order_the_venue_lists_liquidated_is_told_canceled_for_margin() {
    let dir = Scratch::reserved("vco-restore-gone-liquidated");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);

    run(&mut core, vec![report(&order_client_id, OrderStatus::Liquidated)], Vec::new());

    let margin = vike_model::OrderEventKind::Canceled {
        cause: vike_model::events::CancelCause::Margin,
        error: None,
    };
    assert_eq!(heard(&events), vec![(format!("{margin:?}"), Some(q_id()))]);
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 1);
    assert!(!file_owns(core, &dir).contains(&order_client_id), "the ownership entry is forgotten");
}

/// 4b — **The quiet passes are counted only past the lookback, and never on a lookback shorter than
/// [`RESTORE_MIN_QUIET_SPAN_MS`].** A pass whose fill window opened BEFORE the first silent pass
/// could still be missing a fill from the downtime, so it is not quiet: only passes with `since` at
/// or after that first pass count. And a window that reaches back one millisecond is read as ten
/// minutes: passes seconds after the first silence count nothing, however narrow their window, until
/// that span has gone by. (The core clock is stepped by hand below.)
#[test]
fn only_passes_whose_fill_window_opened_after_the_first_silence_count_as_quiet() {
    let dir = Scratch::reserved("vco-restore-quiet-lookback");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    let now = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(NOW));
    let stepping = now.clone();
    core.hot.config.clock = Box::new(move || stepping.load(std::sync::atomic::Ordering::Relaxed));
    // One silent pass at `at` (ms after NOW) whose fill window reaches `lookback` ms back.
    let silent = |core: &mut Core, at: i64, lookback: i64| {
        now.store(NOW + at, std::sync::atomic::Ordering::Relaxed);
        core.reconcile_reports(ReconcileReports {
            since: NOW + at - lookback,
            ..pass_for("sim", None, Vec::new(), Vec::new())
        });
        core.dispatch_applied_fills();
    };
    let span = RESTORE_MIN_QUIET_SPAN_MS;

    silent(&mut core, 0, 3_600_000); // the first silence: UNPROVEN, quiet 0
    for step in 1..=PASSES_TO_PROOF as i64 + 2 {
        // the window opens after the first silence, but only a millisecond wide and seconds on
        silent(&mut core, 1_000 * step, 1);
    }
    assert!(core.restored_has(&order_client_id), "a floor of ten minutes, not a millisecond");
    assert!(heard(&events).is_empty(), "{:?}", heard(&events));
    assert!(
        matches!(
            core.unproven_named(&order_client_id),
            Some(OrderStageRestore::Unproven { quiet: 0, .. })
        ),
        "nothing counted inside the span"
    );

    for step in 1..=PASSES_TO_PROOF as i64 + 2 {
        // the span has gone by, but the window still reaches back before the first silence
        silent(&mut core, span + step, span + step + 1);
    }
    assert!(core.restored_has(&order_client_id), "uncounted passes never prove it");
    assert!(heard(&events).is_empty(), "{:?}", heard(&events));
    assert!(matches!(
        core.unproven_named(&order_client_id),
        Some(OrderStageRestore::Unproven { quiet: 0, .. })
    ));

    for counted in 1..=RESTORE_QUIET_PASSES as i64 {
        assert!(core.restored_has(&order_client_id), "{counted} quiet passes so far");
        // ten minutes on: the window opens at the first silence (and a millisecond wide is enough)
        silent(&mut core, span + 100 * counted, 1);
    }
    assert!(core.cold.restored_orders.is_empty(), "the counted passes made it gone");
    assert_eq!(heard(&events).len(), 1, "{:?}", heard(&events));
}

/// 5 — **FILLED WHILE DOWN** is neither adopted nor gone. The fill report in the pass window takes
/// the existing `MissingFill` path (held here), the mount hears nothing from the restore, the file
/// keeps its entry, and the planner stops seeing the order client id so a later pass cannot count it twice.
#[test]
fn a_fill_in_the_pass_window_is_counted_and_left_to_the_missing_fill_path() {
    let dir = Scratch::reserved("vco-restore-filled");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);

    run(&mut core, Vec::new(), vec![fill_of(&order_client_id)]);

    assert!(heard(&events).is_empty(), "the restore tells the mount nothing: {:?}", heard(&events));
    assert!(core.hot.engine.registry.is_empty(), "not adopted");
    assert_eq!(core.cold.restore_counters.restored_orders_filled_while_down, 1);
    assert_eq!(
        (
            core.cold.restore_counters.restored_orders_adopted,
            core.cold.restore_counters.restored_orders_gone
        ),
        (0, 0)
    );
    assert!(!core.restored_has(&order_client_id), "off the planner's set, so it is counted once");
    assert_eq!(
        core.id_named(0, q_id()).as_deref(),
        Some(order_client_id.as_str()),
        "the id is untouched"
    );
    assert!(
        alert_kinds(&core).contains(&ReconcileDivergenceKind::MissingFill),
        "the existing path owns the fill: {:?}",
        alert_kinds(&core)
    );
    assert!(file_owns(core, &dir).contains(&order_client_id), "the file keeps the entry");
}

/// Boot 1 that also lets the venue ACKNOWLEDGE the quote with `venue_order_id` (the accept the
/// engine folds, carrying the venue's own id), so the ownership line learns it; then the process
/// "dies".
pub(super) fn rest_one_acknowledged(
    dir: &Scratch,
    venue_order_id: &str,
) -> (OrderClientId, NextQuote, Events) {
    let (nb, events) = (cell(), Events::default());
    let mut first = assembled(config_on(dir, vec![spy_mount(&nb, &events)]));
    let order_client_id = quote(&mut first, &nb, 1);
    first.hot.bus.publish(
        Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            venue_order_id: Some(venue_order_id.into()),
            timestamp: 2,
        }),
        &mut first.hot.engine,
    );
    first.dispatch_applied_fills();
    drop(first);
    events.lock().unwrap().clear();
    (order_client_id, nb, events)
}

/// A venue fill row of the order the venue knows as `venue_order_id`, carrying NO order client id: what
/// binance, aster, cTrader, IG and Alpaca report, and what a triggered stop's child looks like.
fn order_client_id_less_fill(venue_order_id: &str) -> FillReport {
    FillReport {
        order_client_id: None,
        venue_order_id: venue_order_id.into(),
        ..fill_of(&oid("unused"))
    }
}

/// 5b — **The venue order id the venue acknowledged rides the ownership line** (the audit's G2): the
/// engine folds the accept, the core writes the id on the entry's line (a record of its own, because
/// the `own` line is written at the mint, before any acknowledgement exists), and the next boot's
/// restored entry carries it.
#[test]
fn the_acknowledged_venue_order_id_rides_the_ownership_line() {
    let dir = Scratch::reserved("vco-restore-venue-id");
    let (order_client_id, nb, events) = rest_one_acknowledged(&dir, "7001");
    let core = restart(&dir, &nb, &events);
    let entry = core.restored_named(&order_client_id).expect("restored");
    assert_eq!(entry.venue_order_id, Some("7001".into()), "{entry:?}");
}

/// 5c — **A fill that carries no order client id joins its order by the acknowledged venue id**: the order is
/// FILLED WHILE DOWN (counted once, off the planner's set, the existing `MissingFill` path owns the
/// fill) and its mount is NOT told "cancelled"; without the id on the line the same fill is a
/// stranger and the order stays merely unproven.
#[test]
fn an_order_client_id_less_fill_of_the_acknowledged_venue_id_is_filled_while_down_not_gone() {
    let dir = Scratch::reserved("vco-restore-venue-id-fill");
    let (order_client_id, nb, events) = rest_one_acknowledged(&dir, "7001");
    let mut core = restart(&dir, &nb, &events);

    run(&mut core, Vec::new(), vec![order_client_id_less_fill("7001")]);

    assert_eq!(core.cold.restore_counters.restored_orders_filled_while_down, 1);
    assert_eq!(core.cold.restore_counters.restored_orders_gone, 0);
    assert!(heard(&events).is_empty(), "no false cancel: {:?}", heard(&events));
    assert!(!core.restored_has(&order_client_id), "spent, so a later pass cannot recount it");
    assert!(core.unproven_named(&order_client_id).is_none());

    // the control: the same fill against an order whose acknowledgement was never learned
    let dir = Scratch::reserved("vco-restore-venue-id-fill-control");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    run(&mut core, Vec::new(), vec![order_client_id_less_fill("7001")]);
    assert_eq!(
        core.cold.restore_counters.restored_orders_filled_while_down, 0,
        "a stranger's fill"
    );
    assert!(core.unproven_named(&order_client_id).is_some(), "the order is merely unproven");
}

/// 5c2 — **A restart of BOTH daemons on a venue whose rows carry no order client id of ours** (fxcm's Orders table names an order
/// by a numeric order id, IG's working orders by a `dealId`): the open-order row lists the resting order with no order client id.
/// The pass names it by the venue order id the ownership line learned, so it is ADOPTED under our order client id, the mount hears
/// its liveness, the diff raises nothing for it, and the client is taught the order WITH that id (what lets the bridge
/// name it from then on). A row whose venue id is nobody's stays FOREIGN: an `UnknownOrder`, and our order unproven.
#[test]
fn an_order_client_id_less_row_of_the_acknowledged_venue_id_is_adopted_and_taught_and_a_strangers_stays_foreign()
 {
    let order_client_id_less =
        |order_client_id: &OrderClientId, venue_id: &str| OrderStatusReport {
            order_client_id: None,
            venue_order_id: venue_id.into(),
            ..report(order_client_id, OrderStatus::Accepted)
        };
    for (shape, venue_id) in [("fxcm", "416262101"), ("ig", "DIAAA9")] {
        let dir = Scratch::reserved(&format!("vco-restore-order-client-id-less-{shape}"));
        let (order_client_id, nb, events) = rest_one_acknowledged(&dir, venue_id);
        let mut core = restart(&dir, &nb, &events);
        run(&mut core, vec![order_client_id_less(&order_client_id, venue_id)], Vec::new());

        assert!(
            core.hot
                .engine
                .registry
                .contains_key(&vike_order_sessions::test_support::key(order_client_id.as_str())),
            "{shape}: adopted under our order client id"
        );
        assert_eq!(core.cold.restore_counters.restored_orders_adopted, 1, "{shape}");
        assert_eq!(
            heard(&events),
            vec![accepted_q()],
            "{shape}: the mount's liveness confirmation"
        );
        assert_eq!(
            core.hot.engine.client.adopted,
            vec![vike_execution::RestoredOrder {
                venue_order_id: Some(venue_id.into()),
                ..vike_execution::RestoredOrder::new(
                    vike_order_sessions::test_support::key(order_client_id.as_str()),
                    "BTCUSDT"
                )
            }],
            "{shape}: the client is taught the order with its venue id"
        );
        assert!(
            alert_kinds(&core).is_empty(),
            "{shape}: the row is ours: {:?}",
            alert_kinds(&core)
        );

        // The control: a row of an id nobody acknowledged is a stranger's.
        let dir = Scratch::reserved(&format!("vco-restore-order-client-id-less-{shape}-stranger"));
        let (order_client_id, nb, events) = rest_one_acknowledged(&dir, venue_id);
        let mut core = restart(&dir, &nb, &events);
        run_held(&mut core, vec![order_client_id_less(&order_client_id, "not-ours-1")], Vec::new());
        assert!(
            !core
                .hot
                .engine
                .registry
                .contains_key(&vike_order_sessions::test_support::key(order_client_id.as_str())),
            "{shape}: nothing adopted"
        );
        assert!(core.hot.engine.client.adopted.is_empty(), "{shape}: nothing taught");
        assert!(
            core.unproven_named(&order_client_id).is_some(),
            "{shape}: ours is merely unproven"
        );
        assert!(
            alert_kinds(&core).contains(&ReconcileDivergenceKind::UnknownOrder),
            "{shape}: the stranger's row: {:?}",
            alert_kinds(&core)
        );
    }
}

/// 5d — **A trigger kind records no venue id**: the id a venue acknowledges a stop with is its
/// trigger-order id (binance's `algoId`), not the id the stop's fill carries (the child order's), so
/// a fill joined by it could be an unrelated order's. The same acknowledgement of a plain limit (5b)
/// does ride the line.
#[test]
fn a_stops_acknowledged_id_is_not_written_to_its_ownership_line() {
    let dir = Scratch::reserved("vco-restore-stop-no-venue-id");
    let (order_client_id, nb, events) = rest_stop(&dir, Some("9001"));
    let core = restart(&dir, &nb, &events);
    let entry = core.restored_named(&order_client_id).expect("the stop is restored");
    assert_eq!(entry.order_type, Some(vike_model::OrderType::Stop), "precondition: {entry:?}");
    assert_eq!(entry.venue_order_id, None, "no id learned for a trigger kind: {entry:?}");
}
