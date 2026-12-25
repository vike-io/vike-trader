//! The release law: no increase before the last reduction ends, partials, supersede, the ends, Reducing.

use super::*;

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

/// **The strategy's cancel of its rebalance's id ends it**, its working child cancelled; an OPERATOR's cancel of a
/// child ends it too, that child not cancelled twice (spec row 17), and so does a one-id cancel BATCH of it. Ids: the
/// hold 1, the rebalance 2, its reduction 3.
#[test]
fn a_cancel_the_law_did_not_send_ends_it() {
    let mut d = desk(10_000.0, false, CoreConfig::default());
    d.hold("", 2.0, 100.0);
    let before = d.sent().len();
    d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    let child = d.id("BTCUSDT/rb");
    let rb = d.sid("rb");
    d.hook(move |b| OrderBroker::cancel(b, rb));
    d.boundary();
    assert_eq!(d.ended_in("rb"), "user", "cancelled by the strategy");
    assert_eq!(d.c.hot.engine.client.cancels, vec![child.to_string()]);

    for batch in [false, true] {
        let mut d = desk(10_000.0, false, CoreConfig::default());
        d.hold("", 2.0, 100.0);
        d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
        d.boundary();
        let child = d.id("BTCUSDT/rb");
        let named = vike_model::test_support::key(child.as_str());
        let cancel =
            if batch { OrderIntent::CancelBatch(vec![named]) } else { OrderIntent::Cancel(named) };
        let _ = d.c.handle(Ingest::Command(Command::Order(cancel)));
        d.boundary();
        assert_eq!(d.ended_in("rb"), "user", "batch {batch}: cancelled by a cancel of its child 3");
        assert_eq!(
            d.c.hot.engine.client.cancels,
            vec![child.to_string()],
            "batch {batch}: one cancel, the operator's"
        );
        d.canceled(&child);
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
