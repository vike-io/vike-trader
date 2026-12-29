//! A WAITING mount's own order that the STREAM fills before its strategy arrives: the account folds the fill at once,
//! and the mount's share (its pending row's ledger, `CoreCold::pending_owners`), its closed trades and its ownership
//! line take it then, so the bind hands over what its own order did.
//!
//! A child of `fills_while_down.rs` on purpose: it reuses that file's private `stream_fill`, `half_fill` and
//! `PROD2_*` stamps, and the parent is already near the crate's 1,000-line file cap.

use super::*;
use vike_order_sessions::OrderSessions;

/// The id every mount here waits under: `maker-b`'s (`spy_mount`'s controller id), whatever its venue or symbol.
fn waiting() -> vike_model::MountId {
    vike_model::MountId::new(&vike_model::mount_id_with(Some("maker-b"), "sim", "BTCUSDT", "1m"))
}

/// Boot 2's config over `dir` with `mount` PARKED (`CoreConfig::mounts_awaiting_strategy`, as the CI box boots a mount whose
/// strategy file still builds): no slot carries it, so its restored order waits for it (`AwaitsMount`).
fn parked_config(dir: &Scratch, mount: Mount) -> CoreConfig {
    let mut config = open(config_on(dir, vec![mount]));
    config.mounts_awaiting_strategy = vec![waiting()];
    config.restored_downtime_ms = DOWNTIME;
    config
}

/// [`parked_config`] assembled on one `sim` engine, its venue link started at [`PROD2_LINK_START`].
fn restart_parked(dir: &Scratch, mount: Mount) -> Core {
    let mut core = assembled(parked_config(dir, mount));
    core.hot.engine.venue_link_started_ms = Some(PROD2_LINK_START);
    assert!(core.hot.mount_ids.position(waiting()).is_none(), "PREMISE: the mount is parked");
    core
}

/// The strategy of the parked mount arrives (`AccountChange::AddMounts`, the door production uses): its slot.
fn arrive(core: &mut Core, mount: Mount) -> usize {
    let mounts = Box::new(vec![mount]);
    core.apply_account_change(vike_execution::AccountChange::AddMounts { mounts }, NOW);
    core.dispatch_applied_fills();
    core.hot.mount_ids.position(waiting()).expect("PREMISE: the strategy arrived")
}

/// The ledger the waiting mount's pending row holds (`None`: no row, or a row with no ledger).
fn pending_ledger(core: &Core) -> Option<&vike_execution::MountAttribution> {
    core.cold.pending_owners.get(waiting())?.ledger.as_ref()
}

/// [`stream_fill`] and its delivery: the account folds it, `dispatch_applied_fills` hands it on.
fn stream(core: &mut Core, order_client_id: &OrderClientId) {
    core.publish_to(0, stream_fill(order_client_id));
    core.dispatch_applied_fills();
    assert_eq!(open_position(core), (1.0, 100.0), "PREMISE: the account folded the fill");
}

/// 38a′ — **A PARKED mount's own restored order that the STREAM fills before its strategy arrives is its mount's
/// fill** (the CI box bybit#DEMO, 2026-12-01 01:47:53: the gateway delivered the fill of the maker's restored bid
/// `S000204gbqnkk7d2v5fOL` 20 s before its mount bound; the account folded it, its report named no mount, and the
/// mount's ledger never took it, so the account and the mount's own share parted by one lot; the 2026-12-23 18:17
/// spread_maker fill again). The account folds the fill at once, and so does the waiting mount's pending row; once the
/// strategy arrives and the next pass runs, the mount's own share and its closed-trade ledger hold what its own order
/// did. No pass books it later: the account already holds its trade id.
#[test]
fn a_parked_mounts_own_fill_the_stream_folds_before_its_strategy_arrives_is_its_mounts() {
    let dir = Scratch::reserved("vco-restore-parked-streamed");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_parked(&dir, spy_mount(&nb, &events));

    stream(&mut core, &order_client_id);
    let slot = arrive(&mut core, spy_mount(&nb, &events));
    let row = FillReport { timestamp: PROD2_HELD_FILL, ..fill_of(&order_client_id) };
    run(&mut core, Vec::new(), vec![row]);

    assert_eq!(open_position(&core), (1.0, 100.0), "folded once");
    assert_eq!(core.hot.mount_attribution[slot].size, 1.0, "its own share holds its order's fill");
    let lots = core.hot.mount_closed[slot].as_deref().map_or(0, |l| l.lots().len());
    assert_eq!(lots, 1, "and its closed-trade ledger holds it as one open lot");
}

/// **The waiting mount's share of the stream's fill outlives a crash before its strategy arrives**: the fold writes its
/// pending row's ledger to the ownership file (a `ledger` line under its id, as a live mount's fill does), so the next
/// boot's pending row holds it and the bind hands it over.
#[test]
fn a_waiting_mounts_fill_survives_a_crash_before_its_strategy_arrives() {
    let dir = Scratch::reserved("vco-restore-parked-streamed-crash");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_parked(&dir, spy_mount(&nb, &events));
    stream(&mut core, &order_client_id);
    drop(core); // the process dies before the strategy arrives

    let mut core = restart_parked(&dir, spy_mount(&nb, &events));
    let slot = arrive(&mut core, spy_mount(&nb, &events));

    assert_eq!(core.hot.mount_attribution[slot].size, 1.0, "the file kept its share of the fill");
}

/// **The waiting mount's order the stream ENDED is told `Filled` once, by the end of the bind's settlement**: on a PAPER
/// book at the bind itself (`boot_restore.rs`'s `paper_restore_word`), on a VENUE's at the next pass, the one judge of a
/// venue's restored order, whether its read lists the order filled or lists only its fill. Never `Canceled`, never
/// twice.
#[test]
fn a_waiting_mounts_order_the_stream_ends_is_told_filled_once_at_the_bind() {
    let filled = vec![("Filled".to_string(), Some(q_id()))];
    // a paper book: the boot rested the order again in its book, which then fills it whole
    {
        let dir = Scratch::reserved("vco-restore-parked-streamed-told-paper");
        let (nb, events) = (cell(), Events::default());
        let mut first = assembled(config_on(&dir, vec![spy_mount(&nb, &events)]));
        let order_client_id = quote(&mut first, &nb, 1);
        let mut snap = first.hot.engine.snapshot_state();
        drop(first);
        events.lock().unwrap().clear();
        for (_, order) in &mut snap.registry {
            order.status = OrderStatus::Accepted;
        }
        let mut config = parked_config(&dir, spy_mount(&nb, &events));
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
        assert!(core.hot.engine.registry.contains_key(&key), "paper: PREMISE, in the paper book");

        let Event::Fill(half) = half_fill(&order_client_id, "t-1") else { unreachable!() };
        let fill = vike_model::events::FillEvent { last_qty: 1.0, ..half };
        let step = vike_model::events::OrderFilled {
            order_client_id: key,
            fill: fill.clone(),
            timestamp: 6,
        };
        core.publish_to(0, Event::Fill(fill));
        core.publish_to(0, Event::OrderFilled(step));
        core.dispatch_applied_fills();
        assert!(heard(&events).is_empty(), "paper: PREMISE, no mount heard it end");
        // its book ended the order before the unrouted step folds the fill: the step still finds its entry
        let ledger = pending_ledger(&core).expect("paper: its pending row holds a ledger");
        assert_eq!(ledger.size, 1.0, "paper: its own share holds its order's fill");
        core.hot.engine.now_ms += ORDER_CLIENT_ID_PRUNE_LINGER_MS;
        core.dispatch_applied_fills();

        arrive(&mut core, spy_mount(&nb, &events));
        assert_eq!(heard(&events), filled, "paper: Filled once at the bind");
    }
    // a venue's book: the order is in no registry, its fill came over the stream
    for (n, listed) in [(1, false), (2, true)] {
        let dir = Scratch::reserved(&format!("vco-restore-parked-streamed-told-venue-{n}"));
        let (order_client_id, nb, events) = rest_one(&dir);
        let mut config = parked_config(&dir, spy_mount(&nb, &events));
        config.restored_paper_orders_gone = true; // as production runs it
        let mut venue = crate::runtime::test_support::sim_engine_with(RecordingClient::<
            OrderSessions,
        >::default());
        venue.set_tier(vike_model::AccountTier::Demo);
        let mut core = core_of(venue, Vec::new(), config);
        core.hot.engine.collect_applied_fills = true;
        core.hot.engine.venue_link_started_ms = Some(PROD2_LINK_START);

        stream(&mut core, &order_client_id);
        arrive(&mut core, spy_mount(&nb, &events));
        assert!(
            heard(&events).is_empty(),
            "venue {n}: PREMISE, the bind tells a venue's order nothing"
        );
        let orders = match listed {
            true => vec![OrderStatusReport {
                filled_qty: 1.0,
                average_price: 100.0,
                ..report(&order_client_id, OrderStatus::Filled)
            }],
            false => Vec::new(),
        };
        let row = FillReport { timestamp: PROD2_HELD_FILL, ..fill_of(&order_client_id) };
        run(&mut core, orders, vec![row]);

        assert_eq!(heard(&events), filled, "venue {n}: Filled once by the end of the pass");
        assert_eq!(open_position(&core), (1.0, 100.0), "venue {n}: folded once");
    }
}

/// **A waiting mount's fill on an instrument that is not its own folds into its LEG row**: the parked mount trades
/// `ETHUSDT`, its restored order was on `BTCUSDT`, so the pending row's own row stays flat and its first leg row holds
/// the buy of 1, keyed by the fill's instrument.
#[test]
fn a_waiting_mounts_leg_fill_folds_into_its_leg_row() {
    let dir = Scratch::reserved("vco-restore-parked-streamed-leg");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core =
        restart_parked(&dir, Mount { symbol: "ETHUSDT".into(), ..spy_mount(&nb, &events) });

    stream(&mut core, &order_client_id);

    let ledger = pending_ledger(&core).expect("its pending row holds a ledger");
    assert_eq!(ledger.size, 0.0, "its own row is flat");
    assert_eq!(ledger.legs.len(), 1, "one leg row: {:?}", ledger.legs);
    let leg = &ledger.legs[0];
    assert_eq!(
        leg.key,
        vike_model::InstrumentKey::new(Venue::Sim, "BTCUSDT"),
        "the fill's own key"
    );
    assert!(leg.account.is_none(), "on the mount's own account");
    assert_eq!((leg.attr.size, leg.attr.average_price), (1.0, 100.0));
}

/// **An operator's fill on a waiting mount's symbol stays the residual's**: a ticket the ownership file does not own
/// moves the account and no pending ledger.
#[test]
fn an_operator_fill_on_a_waiting_mounts_symbol_stays_the_residual() {
    let dir = Scratch::reserved("vco-restore-parked-operator-fill");
    let (_, nb, events) = rest_one(&dir);
    let mut core = restart_parked(&dir, spy_mount(&nb, &events));
    let before = pending_ledger(&core).cloned();

    let Event::Fill(f) = stream_fill(&oid("operator-ticket")) else { unreachable!() };
    let ticket = vike_model::events::FillEvent { trade_id: TradeId::new("t-op").unwrap(), ..f };
    core.publish_to(0, Event::Fill(ticket));
    core.dispatch_applied_fills();

    assert_eq!(open_position(&core), (1.0, 100.0), "the account moved");
    assert_eq!(pending_ledger(&core).cloned(), before, "no pending ledger did");
}

/// A core of a `sim` primary and a `binance` EXTRA engine over `config`.
fn sim_and_binance(config: CoreConfig) -> Core {
    let mut core = core_of(
        crate::runtime::test_support::sim_engine_with(RecordingClient::<OrderSessions>::default()),
        vec![(10_000.0, binance_engine("binance", 10_000.0))],
        config,
    );
    core.hot.engine.collect_applied_fills = true;
    core
}

/// **A waiting mount whose venue is the EXTRA engine's folds its stream fill into its pending row**: that engine
/// collects its applied fills while the mount waits (it left `mounts` when it was parked), and the fill folds there.
#[test]
fn a_waiting_mounts_fill_on_a_second_engine_folds_into_its_pending_row() {
    let dir = Scratch::reserved("vco-restore-parked-streamed-extra");
    let (nb, events) = (cell(), Events::default());
    let on_binance =
        |nb: &NextQuote, events: &Events| Mount { venue: Venue::Binance, ..spy_mount(nb, events) };
    let mut first = sim_and_binance(config_on(&dir, vec![on_binance(&nb, &events)]));
    *nb.lock().unwrap() = Some(1);
    first.drive_strategy_feed_status(Venue::Binance, "BTCUSDT".into(), FeedStatus::Live);
    let order_client_id = vike_order_sessions::test_support::name(
        first.hot.extra_engines[0].1.client.submissions.last().expect("it quoted").order_client_id,
    );
    drop(first);
    let mut core = sim_and_binance(parked_config(&dir, on_binance(&nb, &events)));
    assert!(core.hot.mount_ids.position(waiting()).is_none(), "PREMISE: the mount is parked");
    assert!(
        core.hot.extra_engines[0].1.collect_applied_fills,
        "the engine of a waiting mount's venue collects its fills"
    );

    let Event::Fill(f) = stream_fill(&order_client_id) else { unreachable!() };
    core.publish_to(1, Event::Fill(vike_model::events::FillEvent { venue: Venue::Binance, ..f }));
    core.dispatch_applied_fills();

    let held = core.hot.extra_engines[0].1.account.positions.values().find(|p| p.size != 0.0);
    assert_eq!(held.map(|p| p.size), Some(1.0), "PREMISE: the extra engine's account folded it");
    let ledger = pending_ledger(&core).expect("its pending row holds a ledger");
    assert_eq!((ledger.size, ledger.average_price), (1.0, 100.0), "its own row holds the buy");
}

/// **A protective stop's fill while every mount waits stays the operator's**: the boot filed the operator's stop under
/// `vike_model::MountId::PROTECTIVE_STOP`, which no mount binds; its fill moves the account and no pending ledger,
/// neither the waiting mount's nor the pseudo mount's.
#[test]
fn a_protective_stops_fill_while_every_mount_waits_stays_the_operators() {
    let protective = vike_model::MountId::PROTECTIVE_STOP;
    let dir = Scratch::reserved("vco-restore-parked-protective-fill");
    let (_, nb, events) = rest_one(&dir);
    let mut config = parked_config(&dir, spy_mount(&nb, &events));
    config.journal_orders = vec![crate::replay::OrderOwnerCandidate {
        order_client_id: vike_order_sessions::test_support::key("op-stop"),
        mount_id: protective.name().into(),
        venue: Some(Venue::Sim),
        symbol: Some("BTCUSDT".into()),
        reduce_only: true,
        trigger_price: Some(90.0),
        tier: Some(vike_model::AccountTier::Demo),
        ..Default::default()
    }];
    let mut core = assembled(config);
    core.hot.engine.tier = vike_model::AccountTier::Demo;
    assert!(core.cold.pending_owners.contains_key(protective), "PREMISE: the stop waits under it");
    let before = pending_ledger(&core).cloned();

    let Event::Fill(f) = stream_fill(&oid("op-stop")) else { unreachable!() };
    let stop = vike_model::events::FillEvent {
        trade_id: TradeId::new("t-op-stop").unwrap(),
        side: -1,
        last_price: 90.0,
        ..f
    };
    core.publish_to(0, Event::Fill(stop));
    core.dispatch_applied_fills();

    assert_eq!(open_position(&core), (-1.0, 90.0), "the account moved");
    assert_eq!(pending_ledger(&core).cloned(), before, "the waiting mount's ledger did not");
    let theirs = core.cold.pending_owners.get(protective).and_then(|p| p.ledger.as_ref());
    assert!(theirs.is_none(), "nor the pseudo mount's: {theirs:?}");
}

/// **A commission correction of a waiting mount's stream fill moves its pending row's commissions and no position**
/// (`Event::CommissionCorrection`, decision 0238): the venue states the execution's commission as 0 + 1.25 after the
/// fill folded.
#[test]
fn a_waiting_mounts_commission_correction_moves_its_pending_commissions() {
    let dir = Scratch::reserved("vco-restore-parked-streamed-commission");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart_parked(&dir, spy_mount(&nb, &events));
    stream(&mut core, &order_client_id);

    core.publish_to(
        0,
        Event::CommissionCorrection(vike_model::events::CommissionCorrectionEvent {
            trade_id: fill_of(&order_client_id).trade_id,
            order_client_id: key(order_client_id.as_str()),
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            last_price: 100.0,
            extra_commission: 1.25,
            commission_asset: None,
            timestamp: PROD2_HELD_FILL + 1,
        }),
    );
    core.dispatch_applied_fills();

    assert_eq!(core.hot.engine.account.commissions_paid, 1.25, "PREMISE: the account booked it");
    let ledger = pending_ledger(&core).expect("its pending row holds a ledger");
    assert_eq!(ledger.commissions_paid, 1.25, "its pending commissions follow the account's");
    assert_eq!(ledger.size, 1.0, "no position moved");
}
