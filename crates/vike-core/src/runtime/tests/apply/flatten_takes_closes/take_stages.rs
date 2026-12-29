//! A take's steps (`crates/vike-core/src/runtime/cold/closes.rs`'s `OrderStageTake`), one test each: what the
//! settle does on each step, the step read back through `OrderTakeClose::stage`.

use super::*;
use crate::runtime::cold::closes::OrderStageTake;

/// The step of the one take the core holds.
fn stage(c: &CoreThread<LogClient>) -> OrderStageTake {
    assert_eq!(c.cold.takes.len(), 1, "one take: {:?}", c.hot.recent);
    c.cold.takes[0].stage()
}

/// **`Placed`**: a take begun here whose close stays LIVE (binance acknowledged the flatten's leg and says nothing more)
/// is waited for without bound. Its first look is `since`; past the bound from it ONE `closes_unconfirmed` names the leg
/// still out (`noted`), never again, and nothing it took goes back.
#[test]
fn stage_placed() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    arm_plain_stop(&mut c, 5.0);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert_eq!(stage(&c), OrderStageTake::Placed { since: None, noted: false });
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "binance", "BTCUSDT"), (-1, 0.0), 2);
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(stage(&c), OrderStageTake::Placed { since: Some(WEDNESDAY_NOON + 1), noted: false });
    c.settle_takes(WEDNESDAY_NOON + bound());
    assert!(said_note(&c, UNCONFIRMED).is_empty(), "within the bound: {:?}", c.hot.recent);
    c.settle_takes(WEDNESDAY_NOON + 1 + bound());
    assert_eq!(stage(&c), OrderStageTake::Placed { since: Some(WEDNESDAY_NOON + 1), noted: true });
    assert!(named(&c, UNCONFIRMED).starts_with(leg.as_str()), "{:?}", c.hot.recent);
    c.settle_takes(WEDNESDAY_NOON + 1 + 2 * bound());
    assert_eq!(said_note(&c, UNCONFIRMED).len(), 1, "said once: {:?}", c.hot.recent);
    assert!(arm_ids(&c).is_empty() && said_note(&c, LOST).is_empty(), "{:?}", c.hot.recent);
}

/// **`Restored`**: a restart brought the take back, its account owing its first pass, and the restored book is stale.
/// Nothing is judged by it: the take is kept, nothing said or cancelled. The pass lists the take-profit, and the next
/// look judges the take (`Settling`) with the SAME `since`: the take-profit the venue now holds at `PendingCancel` is
/// waited for to the bound from the first look, then named unconfirmed.
#[test]
fn stage_restored() {
    let mut c = restored_take_of_a_cancelled_take_profit();
    assert_eq!(stage(&c), OrderStageTake::Restored { since: None });
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(stage(&c), OrderStageTake::Restored { since: Some(WEDNESDAY_NOON + 1) });
    for word in [STILL_RESTING, LOST, UNCONFIRMED] {
        assert!(said_note(&c, word).is_empty(), "nothing judged: {word}: {:?}", c.hot.recent);
    }
    assert_eq!(tp_cancels(&c), 0, "nothing cancelled");
    let tp = vike_order_sessions::test_support::name(key("tp"));
    let listed =
        crate::runtime::restore_tests::report_on("binance", &tp, vike_model::OrderStatus::Accepted);
    c.reconcile_reports(crate::runtime::restore_tests::pass_for(
        "binance",
        None,
        vec![listed],
        Vec::new(),
    ));
    let order = c.hot.engine.registry.get_mut(&key("tp")).expect("the take-profit");
    order.status = vike_model::OrderStatus::PendingCancel;
    c.settle_takes(WEDNESDAY_NOON + 2);
    assert_eq!(stage(&c), OrderStageTake::Settling { since: WEDNESDAY_NOON + 1 });
    c.settle_takes(WEDNESDAY_NOON + bound());
    assert_eq!(c.cold.takes.len(), 1, "until the bound from the first look");
    c.settle_takes(WEDNESDAY_NOON + 1 + bound());
    assert_eq!(named(&c, UNCONFIRMED), "tp");
    assert!(c.cold.takes.is_empty());
}

/// **`Restored` is bounded, unlike `Placed`**: a restored take whose close reads live in the restored book (its end
/// never reached the node) and whose account owes no pass stays `Restored` while it is out, and settles at the bound
/// from the new core's first look, the leg named unconfirmed.
#[test]
fn stage_restored_with_its_close_out_settles_at_the_bound() {
    let mut c = restored_take_beside_a_live_leg();
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(stage(&c), OrderStageTake::Restored { since: Some(WEDNESDAY_NOON + 1) });
    c.settle_takes(WEDNESDAY_NOON + bound());
    assert_eq!(stage(&c), OrderStageTake::Restored { since: Some(WEDNESDAY_NOON + 1) });
    c.settle_takes(WEDNESDAY_NOON + 1 + bound());
    assert_eq!(named(&c, UNCONFIRMED), "leg");
    assert!(c.cold.takes.is_empty());
}

/// **`Settling`**: the flatten's leg filled whole, but the venue never answers the take-profit's cancel. The first look
/// once the close ended is `since`; the take waits for that answer no longer than the bound from it, then leaves the
/// list, the take-profit cancelled again and named unconfirmed.
#[test]
fn stage_settling() {
    let mut c = core_on(Venue::Binance, "BTCUSDT");
    hold(&mut c, Venue::Binance, "BTCUSDT", 5.0);
    rest_sell(&mut c, (Venue::Binance, "BTCUSDT"), "tp", (OrderType::Limit, 5.0, false));
    let tp = vike_order_sessions::test_support::name(key("tp"));
    venue_says(&mut c, (&tp, "binance", "BTCUSDT"), (-1, 0.0), 2);
    flatten(&mut c, Venue::Binance, "BTCUSDT", WEDNESDAY_NOON);
    assert_eq!(tp_cancels(&c), 1, "PREMISE: taken");
    let leg = leg_name(&c);
    venue_says(&mut c, (&leg, "binance", "BTCUSDT"), (-1, 5.0), 4);
    c.settle_takes(WEDNESDAY_NOON + 1);
    assert_eq!(stage(&c), OrderStageTake::Settling { since: WEDNESDAY_NOON + 1 });
    c.settle_takes(WEDNESDAY_NOON + bound());
    assert_eq!(stage(&c), OrderStageTake::Settling { since: WEDNESDAY_NOON + 1 });
    c.settle_takes(WEDNESDAY_NOON + 1 + bound());
    assert!(c.cold.takes.is_empty(), "settled at the bound");
    assert_eq!(named(&c, UNCONFIRMED), "tp");
    assert_eq!(param(&said_note(&c, UNCONFIRMED)[0], "again"), "1", "cancelled again");
    assert_eq!(tp_cancels(&c), 2);
}
