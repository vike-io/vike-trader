//! A link dead-man trip on the rebalance's venue (decision 0343): the rebalance ends as a mass cancel ends it (nothing
//! more is sent), and its children are judged per order: a working increase opens, so it is cancelled; a working
//! reduction only reduces, so it rests, and the law does not cancel it either.

use super::*;

/// A desk whose link dead-man arms its venue, with a grace of 1 s and no halt.
fn armed_desk() -> Desk {
    let link = vike_execution::link_deadman::DeadManLinkConfig {
        grace: std::time::Duration::from_millis(1000),
        action: vike_model::DeadManAction::CancelAll,
        venues: [V].into_iter().collect(),
        clock: None,
    };
    desk(10_000.0, false, CoreConfig { link_deadman: Some(link), ..CoreConfig::default() })
}

/// The venue's link reported down at 0 and swept past its grace: the trip.
fn trip(d: &mut Desk) {
    let latch = d.c.cold.link_deadman.as_mut().expect("armed");
    let _ = latch.observe(
        V,
        BTC.into(),
        vike_venues::link_deadman::DeadManLinkSource::Venue,
        FeedStatus::Disconnected,
        0,
    );
    d.c.sweep_link_deadman(2_000);
}

/// **A rebalance on the venue ends, and its opening child is cancelled**: its increase works when the link dies, so
/// the trip cancels it (risk-off), the rebalance ends by its user and nothing more is sent; a reduction working at the
/// trip is KEPT, the rebalance ends all the same, and nothing is bought after the reduction fills.
#[test]
fn a_rebalance_on_the_venue_ends_and_its_opening_children_are_cancelled() {
    // the increase works: it opens, so the trip cancels it
    let mut d = armed_desk();
    d.hold("", 2.0, 100.0);
    let before = d.sent().len();
    d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    let btc = d.id("BTCUSDT/rb");
    d.ack(&btc);
    d.fill(&btc, (BTC, -1, 1.0, 100.0), true);
    d.boundary();
    assert_eq!(d.sent_on(SOL, before), vec![(SOL.into(), 1, 10.0, false)], "PREMISE: it buys");
    let sol = d.id("SOLUSDT/rb");
    d.ack(&sol);
    trip(&mut d);
    assert_eq!(d.c.hot.engine.client.cancels, vec![sol.to_string()], "the increase is cancelled");
    d.boundary();
    assert_eq!(d.ended_in("rb"), "user", "the rebalance ends");
    assert_eq!(d.c.hot.engine.client.cancels.len(), 1, "the law cancels nothing twice");
    d.canceled(&sol);
    d.boundary();
    assert_eq!(d.sent().len(), before + 2, "nothing more is sent: {:?}", d.sent());

    // the reduction works: it only reduces, so it rests
    let mut d = armed_desk();
    d.hold("", 2.0, 100.0);
    let before = d.sent().len();
    d.rebalance("rb", &[(BTC, 0.01), (SOL, 0.02)]);
    d.boundary();
    let btc = d.id("BTCUSDT/rb");
    d.ack(&btc);
    trip(&mut d);
    d.boundary();
    assert_eq!(d.ended_in("rb"), "user", "the rebalance ends");
    assert!(
        d.c.hot.engine.client.cancels.is_empty(),
        "the reduction is kept, by the trip and by the law: {:?}",
        d.c.hot.engine.client.cancels
    );
    d.fill(&btc, (BTC, -1, 1.0, 100.0), true);
    d.boundary();
    d.boundary();
    assert!(d.sent_on(SOL, before).is_empty(), "nothing is bought after it: {:?}", d.sent());
}
