//! (2c) A core-held stop that crosses while its account's TRADE LINK is down is HELD with its crossing and fires the
//! moment that link is back up (the owner's «yes» of 2026-12-27 to RISK-8's Q3: his law Б, as after a restart), instead
//! of spending its fire, and then its re-arms, into a link that delivers nothing. A restored stop's hold still lapses at
//! its window as before.

use super::*;

/// The trade link of `c`'s sole account goes `up` (or down) at `now`, as `Ingest::TradeLink` says it.
fn link(c: &mut Core, up: bool, now: i64) {
    let route_key = c.account_key(0);
    let u = vike_execution::TradeLinkUpdate { route_key, venue: V, up, at_timestamp_ms: now };
    c.note_execution_link(u, now);
}

/// The note of stop `arm`'s fire at `trigger`: its capped SELL 2 market went out as the order `c` sent first.
fn fired(c: &Core, arm: &str, trigger: f64) -> NoteCoreHeldStopArm {
    let order =
        vike_order_sessions::test_support::name(c.hot.engine.client.submissions[0].order_client_id);
    let (venue, symbol, sent) = (V, SYM.into(), vike_errors::List::texts([order]));
    let (arm, side, qty) = (oid(arm), "SELL", 2.0);
    NoteCoreHeldStopArm::FiredSpent { arm, trigger, side, qty, venue, symbol, sent }
}

/// The one close a released crossing sends: capped to the position of 2, reduce-only, a market at the price then, and
/// its note names the FIRST crossing's price.
fn the_first_crossing_fired(c: &Core, arm: &str, crossed_at: f64) {
    let out = &c.hot.engine.client.submissions;
    assert_eq!(out.len(), 1, "the held crossing fires at once: {:?}", c.hot.recent);
    assert_eq!(
        (out[0].side, out[0].qty, out[0].reduce_only, &out[0].order_type),
        (-1, 2.0, true, &OrderType::Market),
        "capped to the book, reduce-only, a market at the price then"
    );
    let note = fired(c, arm, crossed_at);
    let said = said_notes(c, &[note.id().word()]);
    assert_eq!(said, [note.error_code()], "the FIRST crossing is what fired: {:?}", c.hot.recent);
    assert_eq!(armed(c), 0, "spent at the fire");
}

/// THE CASE. The operator's sell stop 95 over a position of 2; the account's trade link goes down; ticks at 94 and 93
/// cross it. Nothing is sent and the stop stays in its book, and a sweep long after neither lapses it nor re-arms
/// anything (no close was sent, so none can fail). The link comes back: the FIRST crossing fires at once, once.
#[test]
fn a_crossing_while_the_trade_link_is_down_fires_once_the_link_is_up() {
    let mut c = core(2.0);
    let id = arm(&mut c, 5.0, 95.0, 0);
    link(&mut c, false, 1);
    tick(&mut c, 94.0, 2);
    tick(&mut c, 93.0, 3);
    assert_eq!(sent(&c), 0, "a close into a dead link is not sent: {:?}", c.hot.recent);
    assert_eq!(armed(&c), 1, "the stop is put back in its book, its own terms");
    assert_eq!(
        c.stop_hold(&id).map(|h| h.end),
        Some(OrderEmulationStopWaitEnd::TradeLinkUp),
        "…held until the link is up"
    );
    let crossed = says(&c, NoteCoreHeldStopId::CrossedWhileLinkDown);
    assert_eq!(crossed, 1, "said ONCE, not per tick: {:?}", c.hot.recent);
    let listed = c.core_held_stop_views()[0].held;
    assert!(!listed, "the listing's HELD names the first pass, not the link");

    c.sweep_core_held_stops(10 * RESTORED_STOP_HOLD_MS);
    assert_eq!(sent(&c), 0, "a link hold never lapses: {:?}", c.hot.recent);
    assert!(c.stop_hold(&id).is_some(), "…and the sweep leaves it");
    assert_eq!(lapsed(&c), 0);
    let burnt = [NoteCoreHeldStopId::Rearmed, NoteCoreHeldStopId::GaveUpMaxRearms];
    assert_eq!(burnt.map(|id| says(&c, id)), [0, 0], "no re-arm is spent: {:?}", c.hot.recent);

    link(&mut c, true, 20);
    the_first_crossing_fired(&c, &id, 94.0);
    assert_eq!(says(&c, NoteCoreHeldStopId::ReleasedLinkUp), 1, "{:?}", c.hot.recent);
    assert!(c.cold.stop_holds.is_empty(), "the link's return released it");
    tick(&mut c, 92.0, 21);
    assert_eq!(sent(&c), 1, "…once: the next crossing finds nothing armed");
}

/// **The price goes back before the link returns.** Sell stop 95, a tick at 94.6 while the link is down, then 95.3: the
/// crossing the hold kept still fires the moment the link is up, at the price then. That is law Б as the restart's code
/// has it (`core_held.rs`'s `fire_held_crossings` judges no price at the release: "whether or not the price is still
/// through it"), so the link hold answers the same.
#[test]
fn a_held_crossing_fires_when_the_link_is_up_though_the_price_went_back() {
    let mut c = core(2.0);
    let id = arm(&mut c, 5.0, 95.0, 0);
    link(&mut c, false, 1);
    tick(&mut c, 94.6, 2);
    tick(&mut c, 95.3, 3);
    assert_eq!(sent(&c), 0, "held while the link is down: {:?}", c.hot.recent);

    link(&mut c, true, 4);
    the_first_crossing_fired(&c, &id, 94.6);
}

/// **A restored stop's hold still LAPSES** at its window, as it does today: the link hold does not stand in for it. Its
/// account's trade link is down when the window runs out, so the crossing the lapse releases is not sent into the dead
/// link either: it is held for the link (which never lapses) and fires when the link is up.
#[test]
fn a_restored_hold_still_lapses() {
    let mut c = restored(vec![snap_arm("r0", None, 5.0, 95.0)], 2.0);
    link(&mut c, false, 500);
    c.sweep_core_held_stops(1_000); // the lapse clock starts
    c.hot.engine.now_ms = 2_000;
    tick(&mut c, 94.6, 2); // held for the first pass
    c.sweep_core_held_stops(1_000 + RESTORED_STOP_HOLD_MS - 1);
    assert_eq!((sent(&c), lapsed(&c)), (0, 0), "inside the window");

    c.sweep_core_held_stops(1_000 + RESTORED_STOP_HOLD_MS);
    assert_eq!(lapsed(&c), 1, "the restored hold lapsed at its window: {:?}", c.hot.recent);
    assert_eq!(sent(&c), 0, "…and its crossing is not sent into the dead link: {:?}", c.hot.recent);
    let end = c.stop_hold("r0").map(|h| h.end);
    assert_eq!(end, Some(OrderEmulationStopWaitEnd::TradeLinkUp), "it waits for the link now");
    c.sweep_core_held_stops(1_000 + 10 * RESTORED_STOP_HOLD_MS);
    assert_eq!(sent(&c), 0, "a link hold never lapses");

    link(&mut c, true, 3_000);
    the_first_crossing_fired(&c, "r0", 94.6);
}
