//! The cause each cancel the core sends is sent for (decision 0339): a fill's resting OCO / OUO sibling and the
//! dead-exit knob's (`cold/contingency.rs`), a strategy's own, and the rebalance law's of an order the core holds
//! itself. This desk's venue twin records what it was sent (`RecordingClient::cancel_causes`) and answers as a bare
//! venue does: the core keeps no list of its cancels, so a venue's plain answer is named by the gatewayhub's lease
//! (`vike-gatewayhub-client`'s `TradeLeaseShared::stamp_cancel_cause`), and here it is heard as it comes. A paper book
//! answers the cause itself, heard end to end.

use super::*;
use vike_model::{ContingencyType, OrderListLeg, OrderType, TimeInForce};
use vike_order_sessions::OrderSessions;

/// A `gtc` leg of 1 on `side`, of `order_type` at `price` / `trigger_price`, unlinked and not reduce-only.
fn leg(side: i32, order_type: OrderType, price: Option<f64>, trigger: Option<f64>) -> OrderListLeg {
    OrderListLeg {
        side,
        qty: 1.0,
        order_type,
        price,
        trigger_price: trigger,
        trail: None,
        reduce_only: false,
        time_in_force: TimeInForce::Gtc,
        parent: None,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    }
}

/// `leg` linked by `law` to the leg at index `other`.
fn linked(leg: OrderListLeg, law: ContingencyType, other: usize) -> OrderListLeg {
    OrderListLeg { contingency: Some(law), linked: vec![other], ..leg }
}

/// A target selling 1 at 110 and a stop selling 1 at 95, linked by `law`.
fn pair(law: ContingencyType) -> Vec<(&'static str, OrderListLeg)> {
    vec![
        ("target", linked(leg(-1, OrderType::Limit, Some(110.0), None), law, 1)),
        ("stop", linked(leg(-1, OrderType::Stop, None, Some(95.0)), law, 0)),
    ]
}

/// The end `Canceled` for `cause`, as a strategy hears it.
fn ended_by(cause: CancelCause) -> OrderEventKind {
    OrderEventKind::Canceled { cause, error: None }
}

impl Desk {
    /// The strategy places `legs` as one list on its own symbol, each leg's id kept under its label.
    fn place_list(&mut self, legs: Vec<(&'static str, OrderListLeg)>) {
        let named = Arc::clone(&self.named);
        self.hook(move |b| {
            let labels: Vec<String> = legs.iter().map(|(l, _)| l.to_string()).collect();
            let legs = legs.into_iter().map(|(l, leg)| (l.to_string(), leg)).collect();
            let ids = OrderBroker::place_group(b, SymbolId::OWN, legs);
            named.lock().unwrap().extend(labels.into_iter().zip(ids));
        });
    }

    /// The pair of `law` placed and acknowledged, its target filled whole by the venue: answers the stop's order.
    fn target_fills(&mut self, law: ContingencyType) -> OrderClientId {
        self.place_list(pair(law));
        let (target, stop) = (self.id("target"), self.id("stop"));
        self.ack(&target);
        self.ack(&stop);
        self.fill(&target, (BTC, -1, 1.0, 110.0), true);
        stop
    }

    /// Every cancel the venue twin was sent, `(order, intent, cause)`, in send order.
    fn cancels_sent(&self) -> &[(String, OrderCancelIntent, CancelCause)] {
        &self.c.hot.engine.client.cancel_causes
    }

    /// The strategy runs `react` in every hook that hears an order event, from now on.
    fn reacting(&mut self, react: impl FnMut(&mut LiveBroker, &OrderEvent) + Send + 'static) {
        *self.react.lock().unwrap() = Some(Box::new(react));
    }
}

/// **An OCO sibling the core cancels is sent `oco`** (T10, parity row 2): the target of an OCO pair fills whole and
/// the core cancels the resting stop, for the cause a held sibling is told. The twin's `acked` is heard as it comes:
/// the core stamps nothing.
#[test]
fn an_oco_sibling_the_core_cancels_is_sent_oco() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    let stop = d.target_fills(ContingencyType::Oco);
    assert_eq!(
        d.cancels_sent(),
        [(stop.to_string(), OrderCancelIntent::Unspecified, CancelCause::Oco)],
        "the core cancels it, for `oco`"
    );
    d.canceled_by(&stop, CancelCause::Acked);
    let heard = d.heard("stop");
    assert_eq!(
        heard.last(),
        Some(&ended_by(CancelCause::Acked)),
        "no stamp in the core: {heard:?}"
    );
}

/// **An OUO sibling a fill leaves nothing of is sent `ouo`** (T11, parity row 3): the target of an OUO pair of one each
/// fills whole, which leaves the stop nothing; the core cancels it, not resizes it.
#[test]
fn an_ouo_sibling_a_fill_leaves_nothing_of_is_sent_ouo() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    let stop = d.target_fills(ContingencyType::Ouo);
    assert!(d.c.hot.engine.client.modifies.is_empty(), "nothing left: cancelled, not resized");
    assert_eq!(
        d.cancels_sent(),
        [(stop.to_string(), OrderCancelIntent::Unspecified, CancelCause::Ouo)]
    );
}

/// **The dead-exit knob's sibling is sent `oco`, the dead exit heard by its own reason** (T12, parity row 5): with
/// `oco_cancel_sibling_on_dead_exit`, an entry's stop and target (its OTO children, OCO to each other) are released by
/// its fill and rest; the venue ends the stop `margin` unfilled, which its strategy hears, and the core cancels the
/// target.
#[test]
fn the_dead_exit_knobs_sibling_is_sent_oco_and_the_dead_exit_heard_by_its_own_reason() {
    let config = CoreConfig { oco_cancel_sibling_on_dead_exit: true, ..CoreConfig::default() };
    let mut d = desk(10_000.0, false, config);
    let exit =
        |l, other| OrderListLeg { parent: Some(0), ..linked(l, ContingencyType::Oco, other) };
    d.place_list(vec![
        ("entry", leg(1, OrderType::Limit, Some(100.0), None)),
        ("stop", exit(leg(-1, OrderType::Stop, None, Some(95.0)), 2)),
        ("target", exit(leg(-1, OrderType::Limit, Some(110.0), None), 1)),
    ]);
    let entry = d.id("entry");
    d.ack(&entry);
    d.fill(&entry, (BTC, 1, 1.0, 100.0), true);
    assert_eq!(d.sent().len(), 3, "PREMISE: the entry's fill released both exits");
    let (stop, target) = (d.id("stop"), d.id("target"));
    d.ack(&stop);
    d.ack(&target);
    d.canceled_by(&stop, CancelCause::Margin);
    assert_eq!(
        d.cancels_sent(),
        [(target.to_string(), OrderCancelIntent::Unspecified, CancelCause::Oco)],
        "the knob cancels it, for `oco`"
    );
    assert_eq!(d.heard("stop").last(), Some(&ended_by(CancelCause::Margin)), "its own reason");
}

/// **A paper book answers `oco` itself, heard end to end** (T13): an OCO pair rests on a bar-clock paper engine (ids 1
/// and 2), a sell limit at 101.5 that the next bar (high 102) crosses and a sell stop at 50 no bar reaches; the book
/// fills the limit, the core cancels the stop in the same pump, and the book ends it by the cause that cancel was sent
/// for.
#[test]
fn an_oco_sibling_the_core_cancels_on_a_paper_book_is_heard_oco() {
    use std::sync::atomic::AtomicI64;
    use vike_execution::BarUpdate;
    use vike_paper::ExecutionClientPaper;

    const H: i64 = 3_600_000;
    const T0: i64 = 472_222 * H;

    /// Places the pair on its first bar; hears every order event.
    struct Pair {
        placed: bool,
        heard: Heard,
    }
    impl Strategy<LiveBroker<'_>> for Pair {
        fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
            if !std::mem::replace(&mut self.placed, true) {
                let oco = |l, other| linked(l, ContingencyType::Oco, other);
                let legs = vec![
                    ("target".to_string(), oco(leg(-1, OrderType::Limit, Some(101.5), None), 1)),
                    ("stop".to_string(), oco(leg(-1, OrderType::Stop, None, Some(50.0)), 0)),
                ];
                OrderBroker::place_group(b, SymbolId::OWN, legs);
            }
        }
        fn on_order_event(&mut self, _b: &mut LiveBroker, event: &OrderEvent) {
            self.heard.lock().unwrap().push(*event);
        }
    }

    let heard: Heard = Arc::new(Mutex::new(Vec::new()));
    let mut engine = Engine::new(
        Account::new(1.0, V, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(V, BTC, 0.0, 0.0, 0.0),
        V,
        BTC,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    let strategy = Pair { placed: false, heard: Arc::clone(&heard) };
    let mount = crate::testkit::mount_of(V, BTC, "1h", Box::new(strategy));
    let now = Arc::new(AtomicI64::new(T0 + H));
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let mut c = core_of(engine, Vec::new(), config);
    c.hot.engine.collect_applied_fills = true;
    // bar k opens at 100 + k, a point either side
    for k in 0..3_i64 {
        now.store(T0 + (k + 1) * H, Ordering::Relaxed);
        let open = 100.0 + k as f64;
        let bar = Bar::ohlcv(T0 + k * H, open, open + 1.0, open - 1.0, open + 0.5, 1.0);
        let update = BarUpdate {
            venue: V,
            symbol: BTC.into(),
            interval: vike_marketdata::test_support::bar_interval("1h"),
            bar,
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        };
        let _ = c.handle(Ingest::BarClose(update));
        c.boundary();
    }
    let heard = heard.lock().unwrap();
    let of = |n| -> Vec<OrderEventKind> {
        heard.iter().filter(|e| e.order_strategy_id == Some(id(n))).map(|e| e.kind).collect()
    };
    let (target, stop) = (of(1), of(2));
    assert_eq!(
        stop.last(),
        Some(&ended_by(CancelCause::Oco)),
        "the paper book answers the core's cause: target {target:?}, stop {stop:?}"
    );
}

/// **A leg its own strategy cancels is sent `user`** (T14, a guard; parity row 1): before any fill the strategy cancels
/// the stop of an OCO pair by its id; the venue's bare `venue` is heard as it is, and the target rests.
#[test]
fn an_oco_leg_its_strategy_cancels_is_sent_user() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.place_list(pair(ContingencyType::Oco));
    let (target, stop) = (d.id("target"), d.id("stop"));
    d.ack(&target);
    d.ack(&stop);
    let sid = d.sid("stop");
    d.hook(move |b| OrderBroker::cancel(b, sid));
    assert_eq!(
        d.cancels_sent(),
        [(stop.to_string(), OrderCancelIntent::Routine, CancelCause::User)],
        "the strategy's alone, for its user's cause"
    );
    d.canceled_by(&stop, CancelCause::Venue);
    assert_eq!(d.heard("stop").last(), Some(&ended_by(CancelCause::Venue)));
    let target_ended =
        d.heard("target").iter().any(|k| matches!(k, OrderEventKind::Canceled { .. }));
    assert!(!target_ended, "the target rests: {:?}", d.heard("target"));
}

/// **A strategy's own cancel while a rebalance works, outside the law's carry, is sent `user`** (a guard): the law
/// works a reduction on `BTCUSDT` (the core works an order of its own, so the drain asks
/// `CoreThread::rebalance_cancel_cause`), and the strategy cancels the limit it rests on `SOLUSDT`, no leg of that
/// rebalance: its own cancel, for its user's cause, and the rebalance works on.
#[test]
fn a_strategys_own_cancel_while_a_rebalance_works_is_sent_user() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.placing("limit", |b| {
        let leg = OrderBroker::symbol(b, SOL).expect("a leg of the mount");
        OrderBroker::place(b, leg, "limit", 1, 1.0, OrderPlacement::Limit { price: 9.0 }, false)
    });
    let limit = d.id("limit");
    d.ack(&limit);
    d.hold("", 2.0, 100.0);
    d.rebalance("rb", &[(BTC, 0.01)]);
    d.boundary();
    assert!(d.cancels_sent().is_empty(), "PREMISE: wave 0 found nothing to cancel on its leg");
    assert!(!d.c.cold.rebalances.is_empty(), "PREMISE: the rebalance works its reduction");
    let sid = d.sid("limit");
    d.hook(move |b| OrderBroker::cancel(b, sid));
    assert_eq!(
        d.cancels_sent(),
        [(limit.to_string(), OrderCancelIntent::Routine, CancelCause::User)],
        "outside the law's carry a cancel is its strategy's"
    );
    assert!(!d.c.cold.rebalances.is_empty(), "and the rebalance works on");
}

/// **A strategy's own cancel from the hook that hears its rebalance's end is sent `user`** (a regression guard against
/// main): the strategy cancels its rebalance, and ONE carry of the boundary holds both of the law's acts. Its `Cancel`
/// act cancels the working reduction, sent for `rebalance`; its `End` act delivers the rebalance's end to its strategy
/// INSIDE the carry, and in that hook the strategy cancels the limit it rests on `SOLUSDT`, no child of the rebalance.
/// That cancel is its own: only the law's `Cancel` act is sent for `rebalance` (`CoreCold::rebalance_cancelling`). The
/// venue twin's answer is heard as it comes.
#[test]
fn a_strategys_own_cancel_on_hearing_its_rebalances_end_is_sent_user() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.placing("limit", |b| {
        let leg = OrderBroker::symbol(b, SOL).expect("a leg of the mount");
        OrderBroker::place(b, leg, "limit", 1, 1.0, OrderPlacement::Limit { price: 9.0 }, false)
    });
    let limit = d.id("limit");
    d.ack(&limit);
    d.hold("", 2.0, 100.0);
    d.rebalance("rb", &[(BTC, 0.01)]);
    d.boundary();
    let child = d.id("BTCUSDT/rb");
    d.ack(&child);
    let (rb, own) = (d.sid("rb"), d.sid("limit"));
    d.reacting(move |b, event| {
        if event.order_strategy_id == Some(rb) && event.kind.is_terminal() {
            OrderBroker::cancel(b, own);
        }
    });
    d.hook(move |b| OrderBroker::cancel(b, rb));
    d.boundary();
    assert_eq!(
        d.ended_in("rb"),
        "user",
        "PREMISE: the boundary ended it and its strategy heard so"
    );
    assert_eq!(
        d.cancels_sent(),
        [
            (child.to_string(), OrderCancelIntent::Routine, CancelCause::Rebalance),
            (limit.to_string(), OrderCancelIntent::Routine, CancelCause::User)
        ],
        "the law's own cancel, then the strategy's, though the law's carry delivered the hook it came from"
    );
    d.canceled_by(&limit, CancelCause::User);
    assert_eq!(d.heard("limit").last(), Some(&ended_by(CancelCause::User)));
}

/// **A cancel batch reads its cause as the single cancel does, for every order it names** (the batch arm of
/// `apply_intent_routed`; the law itself cancels one order at a time, so this pins the arm alone): while a rebalance
/// works, a batch lowered outside the law's `Cancel` act is sent `user`, and one lowered under it
/// (`CoreCold::rebalance_cancelling`, raised here by hand) is sent `rebalance` on each of its two orders.
#[test]
fn a_cancel_batch_is_sent_rebalance_on_every_order_only_under_the_laws_cancel_act() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    for (label, price) in [("alone", 7.0), ("a", 9.0), ("b", 8.0)] {
        d.placing(label, move |b| {
            let leg = OrderBroker::symbol(b, SOL).expect("a leg of the mount");
            OrderBroker::place(b, leg, label, 1, 1.0, OrderPlacement::Limit { price }, false)
        });
    }
    let [alone, a, b] = ["alone", "a", "b"].map(|label| d.id(label));
    for id in [&alone, &a, &b] {
        d.ack(id);
    }
    d.hold("", 2.0, 100.0);
    d.rebalance("rb", &[(BTC, 0.01)]);
    d.boundary();
    assert!(d.cancels_sent().is_empty(), "PREMISE: wave 0 found nothing to cancel on its leg");
    assert!(!d.c.cold.rebalances.is_empty(), "PREMISE: the rebalance works its reduction");
    let batch = |ids: &[&OrderClientId]| {
        OrderIntent::CancelBatch(
            ids.iter().map(|id| vike_order_sessions::test_support::key(id.as_str())).collect(),
        )
    };
    let unspecified = OrderCancelIntent::Unspecified;
    let _ = d.c.apply_intent_with_cancel_intent(batch(&[&alone]), 0, unspecified);
    d.c.cold.rebalance_cancelling = true;
    let _ = d.c.apply_intent_with_cancel_intent(batch(&[&a, &b]), 0, unspecified);
    d.c.cold.rebalance_cancelling = false;
    assert_eq!(
        d.cancels_sent(),
        [
            (alone.to_string(), unspecified, CancelCause::User),
            (a.to_string(), unspecified, CancelCause::Rebalance),
            (b.to_string(), unspecified, CancelCause::Rebalance)
        ]
    );
}

/// **A cancel by the order's number reads its cause as the text verb's arm does** (`hot/numbered.rs`'s
/// `cancel_by_number`, a history core's door): with nothing worked it is sent `user`; under the law's `Cancel` act
/// (`CoreCold::rebalance_cancelling`, raised here by hand with `RARE_WORKS_ORDERS`, as a law that ends at its accept
/// carries its cancels: its book holds no law yet, so the verb still goes by number) it is sent `rebalance`.
#[test]
fn a_cancel_by_number_is_sent_rebalance_only_under_the_laws_cancel_act() {
    let mut engine =
        crate::runtime::test_support::sim_engine_with(RecordingClient::<OrderSessions>::default());
    engine.registry.free_finished();
    let mut history = core_of(engine, Vec::new(), CoreConfig::default());
    let routine = OrderCancelIntent::Routine;
    let mut sent = Vec::new();
    for (name, cause) in [("h-1", CancelCause::User), ("h-2", CancelCause::Rebalance)] {
        let request = OrderRequest {
            order_client_id: vike_order_sessions::test_support::key(name),
            venue: V,
            symbol: BTC.into(),
            side: 1,
            qty: 1.0,
            order_type: OrderType::Market,
            ..Default::default()
        };
        let id = history.apply_intent(OrderIntent::Submit(Box::new(request)), 0).remove(0);
        let order = history.number_named(id.as_str()).expect("numbered");
        if cause == CancelCause::Rebalance {
            history.rare |= crate::runtime::core_thread::RARE_WORKS_ORDERS;
            history.cold.rebalance_cancelling = true;
        }
        assert!(history.cancel_by_number(order, routine), "PREMISE: it goes by its number");
        history.cold.rebalance_cancelling = false;
        sent.push((id.to_string(), routine, cause));
    }
    assert_eq!(history.hot.engine.client.cancel_causes, sent);
}

/// **A held leg and an emulated parent the law ends are heard `rebalance`** (parity rows 6 and 13): neither is at the
/// venue, so the core states each end itself, with the cause the law's cancel carries. A pegged buy on `ETHUSDT` is
/// armed by the core on this off-roster venue (id 1, emulated, no child yet: no quote came); a held opening buy on that
/// leg is planted under the mount's next id (2), filed as a placing verb files it; a rebalance on the leg (id 3) cancels
/// both in its wave 0.
#[test]
fn a_held_leg_and_an_emulated_parent_the_law_ends_are_heard_rebalance() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.placing("peg", |b| {
        let leg = OrderBroker::symbol(b, ETH).expect("a leg of the mount");
        let peg = vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Best, offset: 0.0 };
        OrderBroker::place(b, leg, "peg", 1, 1.0, OrderPlacement::Pegged { peg }, false)
    });
    assert_eq!(d.c.cold.emulated.working.len(), 1, "PREMISE: the pegged order is armed");
    assert!(d.sent().is_empty(), "PREMISE: and nothing of it is at the venue");
    let held = d.c.mint_order_id(0);
    let request = OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("H"),
        venue: V,
        symbol: ETH.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(9.0),
        ..Default::default()
    };
    let n = d.c.numbered("H");
    d.c.cold.held_orders.with(&mut d.c.rare, |s| s.insert(n, request));
    d.c.file_id_named(0, held, "H");
    d.name("held", held);

    d.rebalance("rb", &[(ETH, 0.01)]);
    d.boundary();
    assert_eq!(
        d.heard("peg").last(),
        Some(&ended_by(CancelCause::Rebalance)),
        "the emulated parent: {:?}",
        d.heard("peg")
    );
    assert_eq!(d.heard("held"), vec![ended_by(CancelCause::Rebalance)], "the held leg");
    assert!(d.c.cold.emulated.working.is_empty() && d.c.cold.held_orders.is_empty());
    assert!(d.cancels_sent().is_empty(), "neither was at the venue: no cancel is sent");
}
