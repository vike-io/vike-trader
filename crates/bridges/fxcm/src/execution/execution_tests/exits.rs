//! An exit over several trades through the exec thread's own glue: the legs' routes, the drain's folding, a split trade, its cancel and modify.

use super::*;

// ---- an exit over several trades, through the exec thread's own glue ---------------------------------------------------
//
// `execution/exit/group_tests.rs` holds the group; these hold what the exec thread does around it: the routes of every leg, the
// folding of the drain, the following of a split trade, and the cancel and the modify that reach the group and drop or
// add the routes of the legs they remove or add.

fn stop_leg(order: &str, trade: &str, units: i64) -> ExitLeg {
    ExitLeg {
        order_id: order.into(),
        trade_id: trade.into(),
        units,
        rate: 1.1175,
        account_id: "7".into(),
        offer_id: "1".into(),
        taken_over: false,
    }
}

/// What the exec thread holds for ONE stop over three 1000-unit trades: every leg routed to the order, the group, the first
/// leg in `placed`.
fn three_leg_stop() -> StopBook {
    let legs =
        vec![stop_leg("s1", "101", 1000), stop_leg("s2", "102", 1000), stop_leg("s3", "103", 1000)];
    let mut routes = RouteTable::default();
    for leg in &legs {
        routes.insert(leg.order_id.clone(), key("c-stop"));
    }
    let mut placed = OrderKeyIndex::default();
    placed.insert(key("c-stop"), legs[0].as_placed());
    let mut exits = OrderKeyIndex::default();
    exits.insert(key("c-stop"), ExitGroup::new(ExitKind::Stop, false, "EUR/USD", legs));
    (routes, placed, OrderKeyIndex::default(), exits)
}

/// **Every leg's fill reaches the one order and reads as ONE.** Drop the `exits` branch of `fold_envelope` and the first
/// leg's `OrderFilled` ends the order, so the second is an illegal edge.
#[test]
fn the_legs_of_a_stop_fill_one_order_and_prune_only_at_the_last() {
    let (mut routes, mut placed, mut closes, mut exits) = three_leg_stop();
    let mut fold =
        |v: serde_json::Value| folded(&v, &mut routes, &mut placed, &mut closes, &mut exits);
    assert_eq!(
        event_names(&fold(fill_envelope("s1", "101-close-s1", "S", 1000))),
        ["Fill", "OrderPartiallyFilled"]
    );
    assert_eq!(
        event_names(&fold(fill_envelope("s3", "103-close-s3", "S", 1000))),
        ["Fill", "OrderPartiallyFilled"]
    );
    assert!(
        exits.contains_key(key("c-stop")) && placed.contains_key(key("c-stop")),
        "still resting"
    );
    let last = folded(
        &fill_envelope("s2", "102-close-s2", "S", 1000),
        &mut routes,
        &mut placed,
        &mut closes,
        &mut exits,
    );
    assert_eq!(event_names(&last), ["Fill", "OrderFilled"]);
    assert!(exits.is_empty() && placed.is_empty(), "the order ended: nothing left to cancel");
    assert!(
        routes.routes().contains_key(&OrderVenueId::new("s2")),
        "a fill keeps its route (a reconnect replays it)"
    );
}

/// The venue removes one leg (its trade closed another way): the leg's route goes, the core is told the cover that remains
/// and the order lives; the last leg ends it cancelled.
#[test]
fn the_venues_removal_of_one_leg_narrows_the_order_and_drops_that_legs_route() {
    let (mut routes, mut placed, mut closes, mut exits) = three_leg_stop();
    let evs = folded(&canceled_envelope("s2"), &mut routes, &mut placed, &mut closes, &mut exits);
    assert_eq!(modified_to(&evs), Some(2000.0));
    assert!(
        !routes.routes().contains_key(&OrderVenueId::new("s2")),
        "the cancelled leg's route is dead"
    );
    assert!(exits.contains_key(key("c-stop")) && placed.contains_key(key("c-stop")));
    for last in ["s1", "s3"] {
        let evs =
            folded(&canceled_envelope(last), &mut routes, &mut placed, &mut closes, &mut exits);
        if last == "s3" {
            assert_eq!(event_names(&evs), ["OrderCanceled"]);
        }
    }
    assert!(exits.is_empty() && placed.is_empty() && routes.routes().is_empty());
}

/// A closing fill that left a remainder: the group's leg follows to the remainder's id, and the process learns that the
/// remainder is the same trade (the reconcile fill report reads it as the root).
#[test]
fn a_partial_close_is_followed_by_the_legs_and_by_the_trade_roots() {
    let (mut routes, mut placed, mut closes, mut exits) = three_leg_stop();
    routes.insert("close-1".into(), key("c-close"));
    let mut split = fill_envelope("close-1", "xs-102-close-close-1", "S", 400);
    split["remain_trade_id"] = serde_json::json!("xs-202");
    let evs = folded(&split, &mut routes, &mut placed, &mut closes, &mut exits);
    assert_eq!(event_names(&evs), ["Fill", "OrderFilled"], "the close's own fill is untouched");
    // the envelope's trade id is `<closed trade>-close-<closing order>`: here the closed trade is `xs-102`
    assert_eq!(crate::execution::trade_roots::process().root_of("xs-202"), "xs-102");
    let legs: Vec<&str> = exits
        .get(key("c-stop"))
        .expect("held")
        .legs()
        .iter()
        .map(|l| l.trade_id.as_str())
        .collect();
    assert_eq!(legs, ["101", "102", "103"], "no leg covers `xs-102`: none moved");

    // a leg that DOES cover the closed trade moves to the remainder and shrinks to its size
    let mut split = fill_envelope("close-1", "102-close-close-1", "S", 400);
    split["remain_trade_id"] = serde_json::json!("202");
    folded(&split, &mut routes, &mut placed, &mut closes, &mut exits);
    let moved: Vec<(&str, i64)> = exits
        .get(key("c-stop"))
        .expect("held")
        .legs()
        .iter()
        .map(|l| (l.trade_id.as_str(), l.units))
        .collect();
    assert_eq!(moved, [("101", 1000), ("202", 600), ("103", 1000)]);
    assert_eq!(crate::execution::trade_roots::process().root_of("202"), "102");
}

/// **The venue's trim of a partially closed trade's exits reaches the core** (the demo measurement of 2026-11-09, replayed):
/// a BUY 2000 (trade `187012853`) with a stop and a take-profit of 2000 each, then a reduce-only close of 1000 that left the
/// remainder `187013019`. The venue kept both exits under their order ids at 1000 and said nothing under either, so the core
/// is told ONCE per exit, after the close's own fill, and a replay of the envelope tells it nothing more. Drop the
/// `trimmed` events in `fold_envelope` and the core's stop and take-profit stay at 2000 while the venue holds 1000.
#[test]
fn a_partial_close_tells_the_core_the_size_each_exit_it_cut_now_covers() {
    let leg = |order: &str| stop_leg(order, "187012853", 2000);
    let mut routes = RouteTable::default();
    routes.insert("416261870".into(), key("c-stop"));
    routes.insert("416261872".into(), key("c-tp"));
    routes.insert("close-9".into(), key("c-close"));
    let mut exits = OrderKeyIndex::default();
    exits.insert(
        key("c-stop"),
        ExitGroup::new(ExitKind::Stop, false, "EUR/USD", vec![leg("416261870")]),
    );
    exits.insert(
        key("c-tp"),
        ExitGroup::new(ExitKind::Limit, false, "EUR/USD", vec![leg("416261872")]),
    );
    let (mut placed, mut closes) = (OrderKeyIndex::default(), OrderKeyIndex::default());
    let mut split = fill_envelope("close-9", "187012853-close-close-9", "S", 1000);
    split["remain_trade_id"] = serde_json::json!("187013019");

    let evs = folded(&split, &mut routes, &mut placed, &mut closes, &mut exits);
    assert_eq!(event_names(&evs), ["Fill", "OrderFilled", "other", "other"]);
    let told: Vec<(OrderIdKey, Option<f64>, Option<f64>)> = evs
        .iter()
        .filter_map(|e| match e {
            Event::OrderModified(m) => Some((m.order_client_id, m.new_qty, m.new_price)),
            _ => None,
        })
        .collect();
    assert_eq!(told, [(key("c-stop"), Some(1000.0), None), (key("c-tp"), Some(1000.0), None)]);
    for order_client_id in ["c-stop", "c-tp"] {
        let legs: Vec<(&str, i64)> = exits
            .get(key(order_client_id))
            .expect("held")
            .legs()
            .iter()
            .map(|l| (l.trade_id.as_str(), l.units))
            .collect();
        assert_eq!(legs, [("187013019", 1000)], "{order_client_id} follows the remainder");
    }

    // a ForexConnect reconnect replays the closing fill: no exit is cut twice, and the core hears no second resize
    let again = folded(&split, &mut routes, &mut placed, &mut closes, &mut exits);
    assert_eq!(modified_to(&again), None, "{again:?}");
    assert_eq!(exits.get(key("c-stop")).expect("held").legs()[0].units, 1000);
}

/// An envelope that says no remainder, one that is not a closing fill's and one whose remainder is the trade itself leave
/// the group and the table alone.
#[test]
fn an_envelope_with_no_real_remainder_follows_nothing() {
    let (_, _, _, mut exits) = three_leg_stop();
    for (trade, remain) in
        [("102-close-x1", ""), ("102", "202-no-close-suffix"), ("102-close-x1", "102")]
    {
        let mut v = fill_envelope("x1", trade, "S", 400);
        v["remain_trade_id"] = serde_json::json!(remain);
        assert!(
            super::note_split(&v, &mut exits, &table()).is_empty(),
            "{trade} / {remain}: nothing cut"
        );
    }
    let units: Vec<i64> =
        exits.get(key("c-stop")).expect("held").legs().iter().map(|l| l.units).collect();
    assert_eq!(units, [1000, 1000, 1000]);
    assert_eq!(
        crate::execution::trade_roots::process().root_of("202-no-close-suffix"),
        "202-no-close-suffix"
    );
}

/// A cancel removes every leg: the routes go (the venue's echo of the node's own cancel is then unroutable), the group is
/// gone and the core hears one cancel.
#[test]
fn a_cancel_of_a_stop_over_three_trades_drops_every_route_and_ends_it() {
    let (mut routes, _placed, _closes, mut exits) = three_leg_stop();
    let mut venue = Script::new("[]", "[]");
    let group = exits.get_mut(key("c-stop")).expect("the group");
    let (evs, gone) = super::cancel_exit(group, &mut routes, key("c-stop"), &mut venue);
    assert!(gone);
    assert_eq!(event_names(&evs), ["OrderCanceled"], "one cancel, whatever the number of legs");
    assert!(
        matches!(&evs[0], Event::OrderCanceled(c) if c.order_client_id == key("c-stop")),
        "{evs:?}"
    );
    assert!(routes.routes().is_empty());
    assert_eq!(venue.log, ["delete s1", "delete s2", "delete s3"]);
}

/// A cancel that removes only some: the routes of those go, the order lives on with the cover that remains, and the
/// refusal is the NON-terminal advisory.
#[test]
fn a_cancel_that_removes_some_legs_tells_what_remains_and_refuses_the_rest() {
    let (mut routes, _placed, _closes, mut exits) = three_leg_stop();
    let mut venue = Script::new("[]", "[]");
    venue.delete_refused.insert("s2".into());
    let group = exits.get_mut(key("c-stop")).expect("the group");
    let (evs, gone) = super::cancel_exit(group, &mut routes, key("c-stop"), &mut venue);
    assert!(!gone);
    assert_eq!(modified_to(&evs), Some(1000.0));
    let resting =
        crate::refusals::RefusalFxcmOrder::ExitsResting { left: 1, of: 3, legs: String::new() };
    assert!(
        matches!(evs.last(), Some(Event::OrderCancelRejected(r))
            if r.order_client_id == key("c-stop")
                && r.error.map(|e| e.written().id) == Some(resting.error_code().id)),
        "the legs that still rest, refused: {evs:?}"
    );
    assert_eq!(routes.routes().keys().map(OrderVenueId::as_str).collect::<Vec<_>>(), ["s2"]);
}

/// FX-2: when the only leg left got no answer to its cancel, the cancel of the order is OUTCOME UNKNOWN, and the leg and its
/// route stay, so the venue's own delete of it is heard.
#[test]
fn a_cancel_of_an_exit_whose_last_leg_got_no_answer_is_unknown_and_keeps_its_route() {
    let (mut routes, _placed, _closes, mut exits) = three_leg_stop();
    let mut venue = Script::new("[]", "[]");
    venue.delete_unknown.insert("s2".into());
    let group = exits.get_mut(key("c-stop")).expect("the group");
    let (evs, gone) = super::cancel_exit(group, &mut routes, key("c-stop"), &mut venue);
    assert!(!gone);
    assert_eq!(modified_to(&evs), Some(1000.0));
    assert!(
        matches!(evs.last(), Some(Event::OrderCancelRejected(r))
            if r.order_client_id == key("c-stop") && cancel_outcome_unknown(&r.error)),
        "{evs:?}"
    );
    assert_eq!(routes.routes().keys().map(OrderVenueId::as_str).collect::<Vec<_>>(), ["s2"]);
    assert_eq!(venue.log, ["delete s1", "delete s2", "delete s3"], "each sent once");
}

/// When the only leg left is one the venue no longer holds, the cancel of the order is the shared "already gone" answer,
/// no refusal, and the leg and its route stay for its own event.
#[test]
fn a_cancel_of_an_exit_whose_last_leg_is_gone_waits_for_its_own_end() {
    let (mut routes, _placed, _closes, mut exits) = three_leg_stop();
    let mut venue = Script::new("[]", "[]");
    venue.delete_gone.insert("s2".into());
    let group = exits.get_mut(key("c-stop")).expect("the group");
    let (evs, gone) = super::cancel_exit(group, &mut routes, key("c-stop"), &mut venue);
    assert!(!gone);
    assert!(
        matches!(evs.last(), Some(Event::OrderCancelRejected(r))
            if r.error == vike_bridge_core::refusals::RefusalBridgeCoreOrder::AlreadyGone
                    .checked_error()
                    .map(vike_errors::NestedError::new)),
        "{evs:?}"
    );
    assert_eq!(routes.routes().keys().map(OrderVenueId::as_str).collect::<Vec<_>>(), ["s2"]);
}

/// A modify of the size reaches the group, and the routes follow the legs it removes and adds.
#[test]
fn a_modify_of_the_size_drops_and_adds_the_routes_of_the_legs_it_changes() {
    let (mut routes, _placed, _closes, mut exits) = three_leg_stop();
    let group = exits.get_mut(key("c-stop")).expect("the group");
    let order =
        OrderRequest { order_client_id: key("c-stop"), qty: 3000.0, ..OrderRequest::default() };
    let mut venue = Script::new("[]", "[]");
    let evs = super::modify_exit(group, &mut routes, &order, Some(1000.0), None, &mut venue);
    assert_eq!(modified_to(&evs), Some(1000.0));
    assert_eq!(routes.routes().keys().map(OrderVenueId::as_str).collect::<Vec<_>>(), ["s1"]);

    // and a request this venue cannot read is a non-terminal refusal, nothing sent
    let evs = super::modify_exit(group, &mut routes, &order, None, None, &mut venue);
    assert!(matches!(&evs[..], [Event::OrderModifyRejected(m)]
            if m.error == crate::refusals::RefusalFxcmOrder::ExitModifyNamesNeither.checked_error().map(vike_errors::NestedError::new)));
    assert_eq!(venue.log, ["delete s3", "delete s2"]);
}
