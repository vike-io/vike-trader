//! The release law: no increase before the last reduction ends, partials, supersede, the ends, Reducing, and the
//! cause a cancel the law sent is sent for.

use super::*;
use crate::runtime::core_thread::RARE_FILED_REBALANCE;

/// **No increase leaves before the last reduction ended** (spec row 4): two reductions acknowledged and filled
/// late and out of order, one in part first; the increase is released at the boundary after the last one's end, and
/// the rebalance is heard `Accepted`, then `Filled` once its increase filled.
#[test]
fn no_increase_leaves_before_the_last_reduction_ended() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.hold("", 2.0, 100.0);
    d.hold(ETH, 30.0, 10.0);
    let before = d.sent().len();
    d.rebalance("rb", &[(BTC, 0.01), (ETH, 0.01), (SOL, 0.02)]);
    assert_eq!(d.sent().len(), before, "the drain sends nothing itself");
    d.boundary();
    assert_eq!(d.heard("rb"), vec![OrderEventKind::Accepted]);
    assert_eq!(
        d.sent()[before..].to_vec(),
        vec![(BTC.into(), -1, 1.0, true), (ETH.into(), -1, 20.0, true)],
        "wave 1, the reductions, reduce-only markets in the request's leg order"
    );
    let (btc, eth) = (d.id("BTCUSDT/rb"), d.id("ETHUSDT/rb"));
    // ETH's answer comes first, whole; BTC is acknowledged and fills in part
    d.ack(&eth);
    d.fill(&eth, (ETH, -1, 20.0, 10.0), true);
    d.boundary();
    d.ack(&btc);
    d.fill(&btc, (BTC, -1, 0.4, 100.0), false);
    d.boundary();
    assert!(
        d.sent_on(SOL, before).is_empty(),
        "no increase while a reduction works: {:?}",
        d.sent()
    );
    d.fill(&btc, (BTC, -1, 0.6, 100.0), true);
    d.boundary();
    assert_eq!(
        d.sent_on(SOL, before),
        vec![(SOL.into(), 1, 10.0, false)],
        "released once both ended"
    );
    let sol = d.id("SOLUSDT/rb");
    d.ack(&sol);
    d.fill(&sol, (SOL, 1, 10.0, 20.0), true);
    d.boundary();
    assert_eq!(d.heard("rb"), vec![OrderEventKind::Accepted, OrderEventKind::Filled]);
    assert!(d.c.cold.rebalances.is_empty(), "the book lets an ended rebalance go");
    d.boundary();
    assert_eq!(d.sent().len(), before + 3, "nothing more is sent");
}

/// **A reduction its venue ends in part releases on the cash it raised** (spec row 2): a spot account of 1 000 holding
/// 9 BTC at 100 sells 4.5 to buy 450 of SOL; 2 fill and the venue ends the rest, so the increase is cut to what the
/// sale raised, less the buffer (300 − 2.5), and the end says what fell short.
#[test]
fn a_partial_reduction_releases_on_the_cash_it_raised() {
    let mut d = desk(1_000.0, true, CoreConfig::default());
    d.hold("", 9.0, 100.0);
    let before = d.sent().len();
    d.rebalance("rb", &[(BTC, 0.45), (SOL, 0.45)]);
    d.boundary();
    assert_eq!(d.sent()[before..].to_vec(), vec![(BTC.into(), -1, 4.5, true)]);
    let btc = d.id("BTCUSDT/rb");
    d.ack(&btc);
    d.fill(&btc, (BTC, -1, 2.0, 100.0), false);
    d.canceled(&btc);
    d.boundary();
    let sol = d.sent_on(SOL, before);
    let [(_, 1, qty, false)] = sol.as_slice() else { panic!("one increase: {sol:?}") };
    assert!((qty - 297.5 / 20.0).abs() < 1e-6, "cut to the cash the sale raised: {qty}");
    let sol = d.id("SOLUSDT/rb");
    d.ack(&sol);
    d.fill(&sol, (SOL, 1, *qty, 20.0), true);
    d.boundary();
    assert_eq!(d.ended_in("rb"), "node", "ended short: BTCUSDT 2 of 4.5");
}

/// **A reduction its venue refuses releases on what filled, nothing** (spec row 3): the increase is cut to the free
/// cash the account had (100 − 2.5), never to the cash the sale was expected to raise.
#[test]
fn a_refused_reduction_releases_on_what_filled() {
    let mut d = desk(1_000.0, true, CoreConfig::default());
    d.hold("", 9.0, 100.0);
    let before = d.sent().len();
    d.rebalance("rb", &[(BTC, 0.45), (SOL, 0.45)]);
    d.boundary();
    let btc = d.id("BTCUSDT/rb");
    d.rejected(&btc);
    d.boundary();
    let sol = d.sent_on(SOL, before);
    let [(_, 1, qty, false)] = sol.as_slice() else { panic!("one increase: {sol:?}") };
    assert!((qty - 97.5 / 20.0).abs() < 1e-6, "cut to the cash there is: {qty}");
}

/// **A new rebalance supersedes the one in flight** (ruling 3, spec row 11): the old one ends by its user, its working
/// reduction is cancelled, and the new one plans only once that cancel ended.
#[test]
fn a_new_rebalance_supersedes_the_one_in_flight_and_waits_for_its_children() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.hold("", 2.0, 100.0);
    let before = d.sent().len();
    d.rebalance("rb1", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    let old = d.id("BTCUSDT/rb1");
    d.ack(&old);
    d.rebalance("rb2", &[(BTC, 0.0), (SOL, 0.0)]);
    d.boundary();
    // ids: the hold 1, rb1 2, its reduction 3, rb2 4
    assert_eq!(d.ended_in("rb1"), "user", "superseded");
    assert_eq!(
        d.c.hot.engine.client.cancels,
        vec![old.to_string()],
        "its working child is cancelled"
    );
    assert_eq!(d.heard("rb2"), vec![OrderEventKind::Accepted]);
    assert_eq!(d.sent().len(), before + 1, "the new one waits for the old child to end");
    d.canceled(&old);
    d.boundary();
    assert_eq!(d.sent()[before + 1..].to_vec(), vec![(BTC.into(), -1, 2.0, true)], "then plans");
    assert!(d.sent_on(SOL, before).is_empty(), "and the old one's increase is never sent");
}

/// **A flatten during the reductions ends the rebalance, and nothing is bought back** (spec row 17): its working
/// child is cancelled and its increase is never sent, whatever the venue says after.
#[test]
fn a_flatten_during_the_reductions_ends_it_with_no_increase() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.hold("", 2.0, 100.0);
    let before = d.sent().len();
    d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    let child = d.id("BTCUSDT/rb");
    d.ack(&child);
    let flatten = OrderIntent::Flatten { venue: V, symbol: BTC.into(), account: None };
    let _ = d.c.handle(Ingest::Command(Command::Order(flatten)));
    d.boundary();
    assert_eq!(d.ended_in("rb"), "user", "cancelled by a flatten");
    assert_eq!(d.c.hot.engine.client.cancels, vec![child.to_string()]);
    d.canceled(&child);
    d.boundary();
    d.boundary();
    assert!(d.sent_on(SOL, before).is_empty(), "after a flatten nothing is bought: {:?}", d.sent());
    assert!(d.c.cold.rebalances.is_empty());
}

/// **The strategy's cancel of its rebalance's id ends it**, its working child cancelled by the law, a cancel sent for
/// `rebalance` (decision 0339: the place that answers it names the end by that; this desk's venue twin answers as a
/// bare venue does and the core stamps nothing); an OPERATOR's cancel of a child ends it too, that child not cancelled
/// twice, its cancel sent for `user` (spec row 17), and so does a one-id cancel BATCH of it. Ids: the hold 1, the
/// rebalance 2, its reduction 3.
#[test]
fn a_cancel_the_law_did_not_send_ends_it() {
    let canceled = |cause| OrderEventKind::Canceled { cause, error: None };
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.hold("", 2.0, 100.0);
    let before = d.sent().len();
    d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    let child = d.id("BTCUSDT/rb");
    d.name("child", d.sid("BTCUSDT/rb"));
    // acknowledged, or the venue's end of it is kept for its acknowledgement (the fold's `defer_refused`)
    d.ack(&child);
    let rb = d.sid("rb");
    d.hook(move |b| OrderBroker::cancel(b, rb));
    d.boundary();
    assert_eq!(d.ended_in("rb"), "user", "cancelled by the strategy");
    assert_eq!(
        d.c.hot.engine.client.cancel_causes,
        vec![(child.to_string(), OrderCancelIntent::Routine, CancelCause::Rebalance)],
        "the law's end sent its cancel, for its own cause"
    );
    d.canceled(&child);
    assert_eq!(
        d.heard("child").last(),
        Some(&canceled(CancelCause::Venue)),
        "the core keeps no list of its cancels: the answer is heard as it comes"
    );

    for batch in [false, true] {
        let mut d = desk(10_000.0, false, CoreConfig::default());
        d.hold("", 2.0, 100.0);
        d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
        d.boundary();
        let child = d.id("BTCUSDT/rb");
        d.name("child", d.sid("BTCUSDT/rb"));
        d.ack(&child);
        let named = vike_order_sessions::test_support::key(child.as_str());
        let cancel =
            if batch { OrderIntent::CancelBatch(vec![named]) } else { OrderIntent::Cancel(named) };
        let _ = d.c.handle(Ingest::Command(Command::Order(cancel)));
        d.boundary();
        assert_eq!(d.ended_in("rb"), "user", "batch {batch}: cancelled by a cancel of its child 3");
        assert_eq!(
            d.c.hot.engine.client.cancel_causes,
            vec![(child.to_string(), OrderCancelIntent::Unspecified, CancelCause::User)],
            "batch {batch}: one cancel, the operator's, sent for `user`"
        );
        d.canceled(&child);
        assert_eq!(
            d.heard("child").last(),
            Some(&canceled(CancelCause::Venue)),
            "batch {batch}: the operator's cancel keeps the venue's answer"
        );
        d.boundary();
        assert!(d.sent_on(SOL, before).is_empty(), "batch {batch}");
    }
}

/// **Under `Reducing` the reductions pass and the increases are Denied by the gate** (spec row 18): each child meets
/// the rule a hand-placed order of its kind meets, and the end says what was not bought.
#[test]
fn under_reducing_the_reductions_pass_and_the_increases_are_denied() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.hold("", 2.0, 100.0);
    let before = d.sent().len();
    let _ = d.c.handle(Ingest::Command(Command::SetTradingState(TradingState::Reducing)));
    d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    assert_eq!(
        d.sent()[before..].to_vec(),
        vec![(BTC.into(), -1, 1.0, true)],
        "a covered reduce passes"
    );
    let btc = d.id("BTCUSDT/rb");
    d.ack(&btc);
    d.fill(&btc, (BTC, -1, 1.0, 100.0), true);
    d.boundary();
    d.boundary();
    assert!(d.sent_on(SOL, before).is_empty(), "the increase reaches no venue");
    let rb = Some(d.sid("rb"));
    let denied: Vec<_> = d
        .heard
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.rebalance_strategy_id == rb)
        .map(|e| e.kind)
        .collect();
    assert!(
        denied.iter().any(|k| matches!(k, OrderEventKind::Denied { .. })),
        "the increase is Denied as a child of its rebalance: {denied:?}"
    );
    assert_eq!(d.ended_in("rb"), "node", "ended short: SOLUSDT 0 of 10");
}

/// A desk holding 2 BTC at 100 and 30 ETH at 10 against an open-position limit of two (RISK-10), rebalanced to
/// `legs`, its two reductions filled whole: what was sent before the rebalance, and the desk.
fn two_slots_rebalanced(legs: &[(&'static str, f64)], eth_sold: f64) -> (usize, Desk) {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.c.hot.engine.gate.limits.open_positions_max = Some(2);
    d.hold("", 2.0, 100.0);
    d.hold(ETH, 30.0, 10.0);
    let before = d.sent().len();
    d.rebalance("rb", legs);
    d.boundary();
    let (btc, eth) = (d.id("BTCUSDT/rb"), d.id("ETHUSDT/rb"));
    d.ack(&btc);
    d.fill(&btc, (BTC, -1, 1.0, 100.0), true);
    d.ack(&eth);
    d.fill(&eth, (ETH, -1, eth_sold, 10.0), true);
    d.boundary();
    d.boundary();
    (before, d)
}

/// **A rebalance swaps at the open-position limit** (RISK-10, spec row 9): out of ETH into SOL with both slots
/// taken, the reductions go first, and SOL's increase, released only once ETH's close ended, finds ETH's slot free.
#[test]
fn a_rebalance_swaps_at_the_limit() {
    let (before, d) = two_slots_rebalanced(&[(BTC, 0.01), (ETH, 0.0), (SOL, 0.02)], 30.0);
    assert_eq!(
        d.sent_on(SOL, before),
        vec![(SOL.into(), 1, 10.0, false)],
        "the increase passes: {:?}",
        d.heard.lock().unwrap()
    );
}

/// **A rebalance's increase with no free slot is Denied under its child's id** (RISK-10, spec row 9): both held
/// symbols kept, SOL's increase finds no free slot when it is released; it reaches no venue, and its strategy hears
/// `OverOpenPositions` under the child's own id, its rebalance's id beside it. The reductions passed: they are covered.
#[test]
fn a_rebalance_increase_with_no_free_slot_is_denied_under_its_child_id() {
    let (before, d) = two_slots_rebalanced(&[(BTC, 0.01), (ETH, 0.01), (SOL, 0.02)], 20.0);
    assert!(d.sent_on(SOL, before).is_empty(), "the increase reaches no venue: {:?}", d.sent());
    let rb = Some(d.sid("rb"));
    let denied: Vec<_> = d
        .heard
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.rebalance_strategy_id == rb)
        .filter_map(|e| match e.kind {
            OrderEventKind::Denied { denial, .. } => Some((denial, e.order_strategy_id)),
            _ => None,
        })
        .collect();
    assert!(
        matches!(
            denied.as_slice(),
            [(vike_model::RefusalOrderDenial::OverOpenPositions, Some(child))] if Some(*child) != rb
        ),
        "{denied:?}"
    );
}

/// **A release names its increases to a paper book only after a reduction FILLED** (spec §3.4): with every reduction
/// ended unfilled (refused at its intake, or cancelled) there is no open its fills met, so its increases are ordinary
/// orders placed after the bar, filled at the next open, as the simulator fills a release at intake; one whose wave 1
/// moved a leg meets the open those fills were at.
#[test]
fn a_release_names_its_increases_only_after_a_reduction_filled() {
    use vike_execution::rebalance::{RebalanceChild, RebalanceLaw, RebalancePhase};
    let child = |leg: &str, reduce_only: bool| RebalanceChild {
        leg: leg.into(),
        label: format!("{leg}/rb"),
        side: if reduce_only { -1 } else { 1 },
        qty: 1.0,
        reduce_only,
        id: None,
    };
    let law = |released: f64| RebalanceLaw {
        request: request("rb", &[(BTC, 0.0), (SOL, 0.5)]),
        phase: RebalancePhase::Increasing,
        waiting: Vec::new(),
        children: vec![child(BTC, true), child(SOL, false)],
        wanted: Vec::new(),
        at_plan: vec![(BTC.into(), 2.0), (SOL.into(), 0.0)],
        at_release: vec![(BTC.into(), released), (SOL.into(), 0.0)],
        notes: Vec::new(),
        restarted: false,
    };
    assert!(!reduced(&law(2.0)), "the reduction refused at its intake: no open to meet");
    assert!(reduced(&law(1.0)), "the reduction filled: its increases meet that open");
}

/// **A cancel the rebalance law sent is sent for `rebalance`** (`CancelCause::Rebalance`; decision 0339): wave 0 cancels
/// the buy limit of 1 at 9 the strategy rests on `ETHUSDT` under `limit`, acknowledged (an opening order on a leg), by
/// the cause the place that answers the cancel names its end by: a paper book itself (below), a venue's plain answer at
/// the gatewayhub's lease (`vike-gatewayhub-client`'s `TradeLeaseShared::stamp_cancel_cause`). The core keeps no list of
/// its cancels, so what this desk's venue twin answers is heard as it comes.
#[test]
fn a_cancel_the_law_sent_is_sent_for_rebalance() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.placing("limit", |b| {
        let leg = OrderBroker::symbol(b, ETH).expect("a leg of the mount");
        OrderBroker::place(b, leg, "limit", 1, 1.0, OrderPlacement::Limit { price: 9.0 }, false)
    });
    let limit = d.id("limit");
    d.ack(&limit);
    d.rebalance("rb", &[(ETH, 0.01)]);
    d.boundary();
    assert_eq!(
        d.c.hot.engine.client.cancel_causes,
        vec![(limit.to_string(), OrderCancelIntent::Routine, CancelCause::Rebalance)],
        "wave 0 cancels the opening limit, for the law's cause"
    );
    d.canceled_by(&limit, CancelCause::Acked);
    assert_eq!(
        d.heard("limit").last(),
        Some(&OrderEventKind::Canceled { cause: CancelCause::Acked, error: None }),
        "the core stamps nothing: {:?}",
        d.heard("limit")
    );
}

/// **A paper book's answer is heard as `rebalance`**: the book ends the cancelled order at once, inside the drain the
/// law's cancel runs in, by the cause the cancel was sent for. A buy limit rests far under a bar-clock paper
/// engine's market (id 1), then a rebalance on its leg (id 2), whose wave 0 cancels it.
#[test]
fn a_cancel_the_law_sent_to_a_paper_book_is_heard_as_rebalance() {
    use std::sync::atomic::AtomicI64;
    use vike_execution::BarUpdate;
    use vike_paper::ExecutionClientPaper;

    const H: i64 = 3_600_000;
    const T0: i64 = 472_222 * H;

    /// Rests a buy limit at 50 on bar 0 (id 1) and rebalances to 1 % on bar 1 (id 2); hears every order event.
    struct Rest {
        k: usize,
        heard: Heard,
    }
    impl Strategy<LiveBroker<'_>> for Rest {
        fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
            match self.k {
                0 => {
                    let rest = OrderPlacement::Limit { price: 50.0 };
                    OrderBroker::place(b, SymbolId::OWN, "limit", 1, 1.0, rest, false);
                }
                1 => {
                    let legs = legs_of(b, &[(BTC, 0.01)]);
                    b.rebalance("rb", &legs, RebalanceOptions::default());
                }
                _ => {}
            }
            self.k += 1;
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
    let strategy = Rest { k: 0, heard: Arc::clone(&heard) };
    let mut mount = crate::testkit::mount_of(V, BTC, "1h", Box::new(strategy));
    mount.controller_id = Some("rb".to_string());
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
    // bar k opens at 100 + k: the limit at 50 never fills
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
    let limit = Some(id(1));
    let heard: Vec<_> = heard
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.order_strategy_id == limit)
        .map(|e| e.kind)
        .collect();
    assert_eq!(
        heard.last(),
        Some(&OrderEventKind::Canceled { cause: CancelCause::Rebalance, error: None }),
        "the paper book answers the law's cause: {heard:?}"
    );
}

/// **A rebalance child tells the core's word, and what its strategy hears of it carries the rebalance's id**
/// (`RARE_FILED_REBALANCE`, which `CoreOrders::file_rebalance` alone writes; an order event and a fill each test
/// `RARE_ORDER_KINDS` once): the word is clear while the mount's hand-placed order is acknowledged and filled and its
/// rebalance is only asked, and nothing heard names a rebalance; the boundary that places the child sets it; the
/// child's acceptance (the event lane) and its completion (the fill lane) are heard as its rebalance's; and the word
/// stays set once the child has ended.
#[test]
fn a_rebalance_child_tells_the_cores_word_and_is_heard_as_its_rebalances() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.hold("", 2.0, 100.0);
    d.rebalance("rb", &[(BTC, 0.01)]);
    assert_eq!(
        d.c.rare & RARE_FILED_REBALANCE,
        0,
        "a hand-placed order and a request file no child"
    );
    assert!(
        d.heard.lock().unwrap().iter().all(|e| e.rebalance_strategy_id.is_none()),
        "nothing heard so far is a rebalance's child"
    );
    d.boundary();
    assert_ne!(d.c.rare & RARE_FILED_REBALANCE, 0, "the boundary placed its child");
    let (rb, child, btc) = (d.sid("rb"), d.sid("BTCUSDT/rb"), d.id("BTCUSDT/rb"));
    d.ack(&btc);
    d.fill(&btc, (BTC, -1, 1.0, 100.0), true);
    d.boundary();
    let heard: Vec<_> = {
        let heard = d.heard.lock().unwrap();
        heard.iter().filter(|e| e.order_strategy_id == Some(child)).copied().collect()
    };
    for kind in [OrderEventKind::Accepted, OrderEventKind::Filled] {
        assert!(heard.iter().any(|e| e.kind == kind), "PREMISE: its {kind:?} is heard: {heard:?}");
    }
    assert!(
        heard.iter().all(|e| e.rebalance_strategy_id == Some(rb)),
        "each as a child of its rebalance: {heard:?}"
    );
    assert_eq!(d.c.hot.orders.id_order(0, child), None, "PREMISE: the child ended");
    assert_ne!(d.c.rare & RARE_FILED_REBALANCE, 0, "the word is never cleared");
}
