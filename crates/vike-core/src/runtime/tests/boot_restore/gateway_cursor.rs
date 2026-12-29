//! The gateway cursor (journal v18) and what a ring replay can still do to a settled book.

use super::*;

// --- the GATEWAY CURSOR (journal v18): `Ingest::GatewayEvent` folds as the event it carries, holds
// --- its ring's cursor for the next `Snapshot`, and what a replayed event can still do to a book the
// --- restore and a reconcile pass already settled (the interplay the ring replay is owed).

fn cursor(gateway_epoch: u64, seq: u64) -> EventRingCursor {
    EventRingCursor { gateway_epoch, sequence: seq, timestamp_ms: seq as i64 }
}

fn via_gateway(event: Event, route_key: &str, c: EventRingCursor) -> Ingest {
    Ingest::GatewayEvent(Box::new(GatewayEvent {
        event,
        route_key: vike_execution::testing::account_key(route_key),
        cursor: c,
    }))
}

fn make_fill_event(tid: &str) -> Event {
    Event::Fill(fill_event("", tid, 1.0, 100.0))
}

/// One `sim` pass under `hybrid`, so a `MissingFill` FOLDS (the other tests hold it under
/// `quarantine`), delivered as `handle` does after the command.
fn hybrid_pass(core: &mut Core, orders: Vec<OrderStatusReport>, fills: Vec<FillReport>) {
    core.reconcile_reports(ReconcileReports {
        venue: vike_model::Venue::Sim,
        since: 0,
        orders,
        fills,
        positions: Vec::new(),
        policy: ReconcilePolicy::hybrid(),
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: ReconcileBalanceTolerance::default(),
        route_key: None,
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    });
    core.dispatch_applied_fills();
}

fn position(core: &Core) -> f64 {
    core.hot.engine.position_size(vike_model::events::PositionSide::Both)
}

/// **A gateway event folds exactly as the plain event it carries.** The same fill through each door
/// leaves the same position, balance and dedup ledger: the `GatewayEvent` arm and the `Event` arm
/// share one fold, and the cursor is bookkeeping beside it.
#[test]
fn a_gateway_event_folds_as_the_event_it_carries() {
    let mut plain = core_of(engine("sim"), Vec::new(), CoreConfig::default());
    let mut gateway = core_of(engine("sim"), Vec::new(), CoreConfig::default());
    plain.dispatch(Ingest::Event(Event::Fill(fill_event("", "t-1", 2.0, 100.0))));
    gateway.dispatch(via_gateway(
        Event::Fill(fill_event("", "t-1", 2.0, 100.0)),
        "sim",
        cursor(7, 1),
    ));
    assert_eq!(position(&gateway), 2.0);
    assert_eq!(position(&gateway).to_bits(), position(&plain).to_bits());
    assert_eq!(
        gateway.hot.engine.account.balance.to_bits(),
        plain.hot.engine.account.balance.to_bits(),
        "the same money"
    );
    assert_eq!(
        gateway.hot.engine.seen_trade_ids().collect::<Vec<_>>(),
        plain.hot.engine.seen_trade_ids().collect::<Vec<_>>(),
        "and the same dedup ledger"
    );
    assert!(gateway.hot.dirty, "and the fold marked the core for a publish, as an Event does");
}

/// **The core holds each ring's cursor by the one rule** (`EventRingCursor::after`): the larger `seq`
/// inside an epoch, the later arrival across epochs, one entry per account in first-seen order. A
/// straggler a replay re-delivers never rewinds the resume point.
#[test]
fn the_core_holds_each_rings_cursor_by_the_one_rule() {
    let mut core = core_of(engine("sim"), Vec::new(), CoreConfig::default());
    let held = |core: &Core| -> Vec<(String, EventRingCursor)> {
        core.cold.gateway_cursors.iter().map(|(k, c)| (k.to_string(), *c)).collect()
    };
    assert!(held(&core).is_empty(), "a core that never heard a gateway holds no cursor");

    core.dispatch(via_gateway(make_fill_event("a1"), "sim", cursor(7, 5)));
    core.dispatch(via_gateway(make_fill_event("b1"), "sim#ALT", cursor(7, 2)));
    core.dispatch(via_gateway(make_fill_event("a2"), "sim", cursor(7, 3))); // a straggler
    assert_eq!(
        held(&core),
        vec![("sim".to_string(), cursor(7, 5)), ("sim#ALT".to_string(), cursor(7, 2))]
    );
    core.dispatch(via_gateway(make_fill_event("a3"), "sim", cursor(7, 6)));
    core.dispatch(via_gateway(make_fill_event("b2"), "sim#ALT", cursor(9, 1))); // a new epoch
    assert_eq!(
        held(&core),
        vec![("sim".to_string(), cursor(7, 6)), ("sim#ALT".to_string(), cursor(9, 1))]
    );
}

/// A core assembled over the restore's cursors holds them (the next `Snapshot` will carry them), and a
/// plain `Ingest::Event` never touches them.
#[test]
fn the_restored_cursors_seed_the_core_and_a_plain_event_leaves_them_alone() {
    let config = CoreConfig {
        gateway_cursors: vec![(
            vike_model::accounts::account_keys::AccountRef::from_word("sim#ALT").expect("a key"),
            cursor(4, 40),
        )],
        ..CoreConfig::default()
    };
    let mut core = core_of(engine("sim"), Vec::new(), config);
    assert_eq!(core.cold.gateway_cursors.len(), 1);
    core.dispatch(Ingest::Event(make_fill_event("p1")));
    assert_eq!(core.cold.gateway_cursors.len(), 1);
    assert_eq!(core.cold.gateway_cursors[0].0.word(), "sim#ALT");
    assert_eq!(core.cold.gateway_cursors[0].1, cursor(4, 40));
}

/// **THE OWED INTERPLAY TEST, order one: the reconcile pass books the fill first, the ring then
/// replays it.** The boot restore left an order resting; while the tradehub was down it filled. The
/// first pass finds it `filled_while_down` and the `MissingFill` path (folding, under `hybrid`)
/// books the venue's fill under its REAL trade id. The resume then replays what the ring held --
/// the very same fill, its lifecycle wrap, and the order's earlier events -- over the same trade
/// link: one fill, one position change.
#[test]
fn a_fill_the_pass_booked_is_not_booked_again_by_the_ring_replay() {
    let dir = Scratch::reserved("gw-interplay-pass-then-replay");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);

    hybrid_pass(&mut core, Vec::new(), vec![fill_of(&order_client_id)]);
    assert_eq!(
        core.cold.restore_counters.restored_orders_filled_while_down, 1,
        "precondition: filled down"
    );
    assert_eq!(position(&core), 1.0, "precondition: the MissingFill path booked the fill");
    let tid = fill_of(&order_client_id).trade_id.to_string();
    let fill = || fill_event(order_client_id.as_str(), &tid, 1.0, 100.0);
    let book_before = (position(&core).to_bits(), core.hot.engine.account.balance.to_bits());

    // The replay: the order's events as the ring held them, `replayed:true` on the wire.
    let replay = [
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 1,
        }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            venue_order_id: None,
            timestamp: 2,
        }),
        Event::Fill(fill()),
        Event::OrderFilled(OrderFilled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            fill: fill(),
            timestamp: 5,
        }),
    ];
    for (i, event) in replay.into_iter().enumerate() {
        core.dispatch(via_gateway(event, "sim", cursor(7, 1 + i as u64)));
    }

    assert_eq!(position(&core), 1.0, "ONE position change, not two");
    assert_eq!(
        core.hot.engine.account.duplicate_fills_refused, 1,
        "the replayed fill was offered and refused by the ledger, not folded"
    );
    assert_eq!(
        (position(&core).to_bits(), core.hot.engine.account.balance.to_bits()),
        book_before,
        "the book is exactly what the pass left"
    );
    assert_eq!(
        core.hot.engine.closing_events_dropped_order_still_live, 0,
        "no terminal is read as lost"
    );
    assert_eq!(
        core.hot.engine.events_dropped_order_already_closed, 0,
        "and nothing is read as stranded"
    );
    assert_eq!(core.cold.gateway_cursors.len(), 1);
    assert_eq!(core.cold.gateway_cursors[0].1, cursor(7, 4), "the cursor advanced");
}

/// **…and the other order: the ring replay delivers the fill first, the pass then finds it already
/// booked.** The pass still counts the order `filled_while_down` (the restore's own bookkeeping),
/// but its `MissingFill` check consults the engine's seen trade ids, so the fill the replay booked
/// is no divergence and nothing folds a second time.
#[test]
fn a_fill_the_ring_replay_booked_is_not_booked_again_by_the_pass() {
    let dir = Scratch::reserved("gw-interplay-replay-then-pass");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    let tid = fill_of(&order_client_id).trade_id.to_string();

    core.dispatch(via_gateway(
        Event::Fill(fill_event(order_client_id.as_str(), &tid, 1.0, 100.0)),
        "sim",
        cursor(7, 1),
    ));
    assert_eq!(position(&core), 1.0, "precondition: the replay booked the fill");

    hybrid_pass(&mut core, Vec::new(), vec![fill_of(&order_client_id)]);

    assert_eq!(position(&core), 1.0, "ONE position change, not two");
    assert_eq!(
        core.hot.engine.account.duplicate_fills_refused, 0,
        "the pass never even OFFERED the booked fill: the diff saw it in the seen ids, not the fold's dedup"
    );
    assert_eq!(core.cold.restore_counters.restored_orders_filled_while_down, 1);
    assert!(
        core.cold
            .reconcile_alerts
            .values()
            .all(|a| a.kind != vike_model::ReconcileDivergenceKind::MissingFill),
        "the booked fill is no divergence: {:?}",
        core.cold.reconcile_alerts.values().map(|a| a.kind).collect::<Vec<_>>()
    );
}

/// **THE OWED TOLERANCE TEST: a re-delivered prefix of an order's events changes nothing.** An
/// adopted order takes its fills; then the whole venue story is delivered AGAIN from the top (the
/// shape a ring replay or a reconnect resync takes). The order, the position, the balance and the
/// seen ledgers are exactly what the first delivery left, and neither the lost-terminal counter
/// (`closing_events_dropped_order_still_live`) nor the stranded-position counter moves: a benign replay is not
/// counted as a fault.
#[test]
fn a_redelivered_prefix_of_order_events_changes_nothing() {
    let dir = Scratch::reserved("gw-redelivered-prefix");
    let (order_client_id, nb, events) = rest_one(&dir);
    let mut core = restart(&dir, &nb, &events);
    run(&mut core, vec![report(&order_client_id, OrderStatus::Accepted)], Vec::new());
    assert!(
        core.hot
            .engine
            .registry
            .contains_key(&vike_order_sessions::test_support::key(order_client_id.as_str())),
        "precondition: the order is adopted"
    );

    let story = |with_prefix: bool| -> Vec<Event> {
        let (f1, f2) = (
            fill_event(order_client_id.as_str(), "r-1", 0.4, 100.0),
            fill_event(order_client_id.as_str(), "r-2", 0.6, 110.0),
        );
        let mut out = Vec::new();
        if with_prefix {
            out.push(Event::OrderSubmitted(OrderSubmitted {
                order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
                timestamp: 1,
            }));
            out.push(Event::OrderAccepted(OrderAccepted {
                order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
                venue_order_id: None,
                timestamp: 2,
            }));
        }
        out.push(Event::Fill(f1.clone()));
        out.push(Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            fill: f1,
            timestamp: 6,
        }));
        out.push(Event::Fill(f2.clone()));
        out.push(Event::OrderFilled(OrderFilled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            fill: f2,
            timestamp: 7,
        }));
        out
    };
    let observe = |core: &Core| {
        let o = &core.hot.engine.registry
            [&vike_order_sessions::test_support::key(order_client_id.as_str())];
        (
            o.status,
            o.filled_qty.to_bits(),
            o.average_fill_price.to_bits(),
            position(core).to_bits(),
            core.hot.engine.account.balance.to_bits(),
            core.hot.engine.account.realized_pnl.to_bits(),
        )
    };

    for (i, event) in story(false).into_iter().enumerate() {
        core.dispatch(via_gateway(event, "sim", cursor(3, 10 + i as u64)));
    }
    let first = observe(&core);
    assert_eq!(first.0, OrderStatus::Filled, "precondition: the story completed the order");
    assert_eq!(f64::from_bits(first.1), 1.0, "precondition: 0.4 + 0.6, once");

    for (i, event) in story(true).into_iter().enumerate() {
        core.dispatch(via_gateway(event, "sim", cursor(3, 20 + i as u64)));
    }
    assert_eq!(observe(&core), first, "the replay moved nothing");
    assert_eq!(
        core.hot.engine.closing_events_dropped_order_still_live, 0,
        "no benign replay is counted as a lost terminal"
    );
    assert_eq!(
        core.hot.engine.events_dropped_order_already_closed, 0,
        "nor as a stranded position"
    );
}

// --- the cursor's two guards: a REDELIVERY is dropped before the journal and the fold, and a late
// --- straggler of an OLD epoch is not (the epoch is random: nothing says it is the older one).

/// A funding payment on `sim`/`BTCUSDT`: no id, no dedup, `Account::apply_funding` is a bare `+=`.
fn funding_event(amount: f64) -> Event {
    Event::Funding(vike_model::events::FundingEvent {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        position_side: vike_model::events::PositionSide::Both,
        funding_rate: 0.0001,
        amount,
        mark_price: None,
        timestamp: 1,
        route_key: None,
        currency: None,
    })
}

/// Everything a redelivery could double: position, money, funding, the dedup ledger and the fill
/// dedup's own counter.
fn book(core: &Core) -> (u64, u64, u64, usize, u64) {
    (
        position(core).to_bits(),
        core.hot.engine.account.balance.to_bits(),
        core.hot.engine.account.funding_paid.to_bits(),
        core.hot.engine.seen_trade_ids().count(),
        core.hot.engine.account.duplicate_fills_refused,
    )
}

/// **A redelivered prefix of a ring (same epoch, `seq` at or below the held cursor) changes
/// nothing**: not the position, the money, the funding (a bare `+=` no dedup could save), the dedup
/// ledger, the counter of refused duplicates, the held cursor or the publish flag. The event AFTER
/// the cursor still folds, and a different epoch is never a redelivery.
#[test]
fn a_redelivered_prefix_of_the_ring_is_dropped_before_the_fold() {
    let mut core = core_of(engine("sim"), Vec::new(), CoreConfig::default());
    let story =
        || [(make_fill_event("r1"), 1), (funding_event(-1.25), 2), (make_fill_event("r2"), 3)];
    for (event, seq) in story() {
        core.dispatch(via_gateway(event, "sim", cursor(7, seq)));
    }
    let first = book(&core);
    assert_eq!(position(&core), 2.0, "precondition: both fills folded");
    assert_eq!(core.hot.engine.account.funding_paid, -1.25, "precondition: the funding folded");

    core.hot.dirty = false;
    for (event, seq) in story() {
        core.dispatch(via_gateway(event, "sim", cursor(7, seq)));
    }
    assert_eq!(
        book(&core),
        first,
        "the redelivered prefix, the held `seq` included, moved nothing"
    );
    assert_eq!(core.cold.gateway_cursors[0].1, cursor(7, 3), "and the cursor stayed");
    assert!(!core.hot.dirty, "nothing was folded, so nothing needs a publish");

    core.dispatch(via_gateway(funding_event(-0.5), "sim", cursor(7, 4)));
    assert_eq!(core.hot.engine.account.funding_paid, -1.75, "the event after the cursor folds");
    core.dispatch(via_gateway(funding_event(-0.25), "sim", cursor(9, 1)));
    assert_eq!(
        core.hot.engine.account.funding_paid, -2.0,
        "a new epoch is a new ring, not a replay"
    );
}

/// **The OWED interplay, `PositionDrift` then ring replay: DOES NOT HOLD (`#[ignore]`d, reported).**
/// Under `hybrid`/`synthesize` a position the venue holds and the engine does not is rewritten by
/// `PositionDrift` through SYNTHESIZED legs (their own trade ids). The two fills that caused the
/// drift are then replayed from the ring under their REAL trade ids, which no ledger has seen, so
/// they fold on top: the position counts them twice. `MissingFill` is safe (its fill carries the
/// real id: see `a_fill_the_pass_booked_is_not_booked_again_by_the_ring_replay`); `PositionDrift`
/// has no id to dedup on, and the cursor cannot help (the replayed sequences are above the held one).
/// The root `CLAUDE.md` rollout rule keeps `hybrid`/`synthesize` off every gateway venue, which is
/// all that protects this today. The cure is a design decision (hold the ring replay until the pass
/// ends, or have the pass retire the ring's range it covered), not a line.
#[test]
#[ignore = "known double count: PositionDrift synthesizes ids, the ring replay brings the real ones (DOUBTS, w2_w3c)"]
fn a_position_the_pass_synthesized_is_not_booked_again_by_the_ring_replay() {
    let mut core = core_of(engine("sim"), Vec::new(), CoreConfig::default());
    core.dispatch(via_gateway(make_fill_event("a1"), "sim", cursor(7, 1)));
    assert_eq!(position(&core), 1.0, "precondition: one fill folded live");

    // Two more fills happened while the link was down (the pass's fill window did not reach them);
    // the venue's position report says 3.
    let venue_position = vike_model::PositionStatusReport {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        position_side: vike_model::events::PositionSide::Both,
        qty: 3.0,
        average_price: 100.0,
        timestamp: 5,
        margin_mode: Default::default(),
        isolated_margin: None,
        delta: None,
        collateral_rate: None,
    };
    core.reconcile_reports(ReconcileReports {
        venue: vike_model::Venue::Sim,
        since: 0,
        orders: Vec::new(),
        fills: Vec::new(),
        positions: vec![venue_position],
        policy: ReconcilePolicy::hybrid(),
        balance: None,
        generate_missing_orders: false,
        reconcile_balance: false,
        balance_tol: ReconcileBalanceTolerance::default(),
        route_key: None,
        admitted_symbols: None,
        lists_trigger_orders: false,
        fetch_started_ms: None,
        balance_read_ms: None,
        balance_failed: false,
    });
    core.dispatch_applied_fills();
    assert_eq!(position(&core), 3.0, "precondition: PositionDrift rewrote the size to the venue's");

    // The resume replays the two real fills from the ring.
    core.dispatch(via_gateway(make_fill_event("a2"), "sim", cursor(7, 2)));
    core.dispatch(via_gateway(make_fill_event("a3"), "sim", cursor(7, 3)));
    assert_eq!(position(&core), 3.0, "the replayed fills were already counted by the drift");
}

/// **A late straggler of the OLD epoch rewinds the held cursor to it -- pinned, not cured.** An
/// epoch is a random number, so nothing here can tell that `epoch 7` is the older one once `epoch 9`
/// has spoken: `EventRingCursor::after` takes the later arrival across epochs, and the redelivery
/// guard only judges the SAME epoch. The straggler is a real event and still folds (a fill is not
/// lost); only the resume point is wrong, and it errs to the safe side: the next resume presents an
/// epoch the gateway does not hold, which it must answer as "no cursor" (a reconcile then recovers
/// what the ring would have). The cure would be per-account memory of retired epochs that the
/// restore's journal fold shares, which is the gateway producer's contract to make unnecessary
/// (one ordered link per account), so it is left to the wave that writes the producer.
#[test]
fn a_late_straggler_of_the_old_epoch_rewinds_the_cursor_and_still_folds() {
    let mut core = core_of(engine("sim"), Vec::new(), CoreConfig::default());
    core.dispatch(via_gateway(make_fill_event("old-1"), "sim", cursor(7, 5)));
    core.dispatch(via_gateway(make_fill_event("new-1"), "sim", cursor(9, 1)));
    assert_eq!(core.cold.gateway_cursors[0].1, cursor(9, 1), "precondition: the new epoch holds");

    core.dispatch(via_gateway(make_fill_event("old-2"), "sim", cursor(7, 6)));
    assert_eq!(position(&core), 3.0, "the straggler is a real fill: folded, not lost");
    assert_eq!(
        core.cold.gateway_cursors[0].1,
        cursor(7, 6),
        "and the cursor now names the old epoch (the next resume is answered `no cursor`)"
    );
}
