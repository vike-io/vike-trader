//! The wiring of a close, of a trade's stop-loss and take-profit and of a cancel, driven by scripted shim envelopes.

use super::*;

// ---- the wiring of a close, driven by SCRIPTED shim envelopes (what `drain_events` does with each one) ----------------
//
// The pure pieces (`execution/close.rs`) have their own tests; these hold the glue the exec thread owns: that every further leg's
// closing order id is ROUTED to the order, that the order's tracker is REGISTERED and read by the drain, and the pruning
// the drain does around it. Before they existed that glue was proven by the ignored live smoke alone.

/// What the exec thread holds for ONE close order of two legs (`o1` routed like any placement, `o2` by `register_close`).
fn two_leg_close(
    stopped: Option<crate::refusals::RefusalFxcmOrder>,
    sent: i64,
) -> (RouteTable, OrderKeyIndex<super::PlacedOrder>, OrderKeyIndex<CloseTracker>) {
    let mut routes = RouteTable::default();
    let placed = OrderKeyIndex::default();
    let mut closes = OrderKeyIndex::default();
    routes.insert("o1".into(), key("c-close"));
    super::register_close(
        &mut routes,
        &mut closes,
        key("c-close"),
        vec!["o2".into()],
        CloseTracker::new(sent, stopped),
    );
    (routes, placed, closes)
}

/// **Every leg's fill reaches the order, and the order reads as ONE.** Drop `register_close`'s routing of `more_ids` and the
/// second leg's envelope is for an order "this process did not place": nothing is published and the core never hears the
/// last fill. Drop the registration of the tracker and the first leg's `OrderFilled` ends the order, so the second is an
/// illegal edge. Either breaks this test.
#[test]
fn both_legs_of_a_close_reach_the_order_and_read_as_one() {
    let (mut routes, mut placed, mut closes) = two_leg_close(None, 2000);

    let first = fold_without_exits(
        &fill_envelope("o1", "101-close-o1", "S", 1000),
        &mut routes,
        &mut placed,
        &mut closes,
    );
    assert_eq!(
        event_names(&first),
        ["Fill", "OrderPartiallyFilled"],
        "the first leg is a partial fill"
    );
    assert!(closes.contains_key(key("c-close")), "the close is still in progress");

    let second = fold_without_exits(
        &fill_envelope("o2", "102-close-o2", "S", 1000),
        &mut routes,
        &mut placed,
        &mut closes,
    );
    assert_eq!(
        event_names(&second),
        ["Fill", "OrderFilled"],
        "the second leg's order id is routed to the same order and its fill is the last"
    );
    assert!(closes.is_empty(), "a completed close is forgotten");
    assert_eq!(order_client_id_of(&second), Some(key("c-close")));
}

/// Legs that were not sent end the order cancelled AFTER the fills of the legs that were, and the drain's own pruning
/// still runs around it (the last order's route and the order's cancel ids go).
#[test]
fn a_close_that_stopped_short_ends_cancelled_after_its_last_fill_and_prunes() {
    let ran_out =
        crate::refusals::RefusalFxcmOrder::CloseTimeRanOut { trade_id: "102".into(), more: 0 };
    let (mut routes, mut placed, mut closes) = two_leg_close(Some(ran_out), 1000);
    placed.insert(
        key("c-close"),
        super::PlacedOrder {
            order_id: "o1".into(),
            offer_id: "1".into(),
            account_id: "A".into(),
            rate: 0.0,
        },
    );
    let evs = fold_without_exits(
        &fill_envelope("o1", "101-close-o1", "S", 1000),
        &mut routes,
        &mut placed,
        &mut closes,
    );
    assert_eq!(event_names(&evs), ["Fill", "OrderPartiallyFilled", "OrderCanceled"]);
    assert!(closes.is_empty());
    assert!(
        !routes.routes().contains_key(&OrderVenueId::new("o1")),
        "the cancel closed that order's route"
    );
    assert!(
        routes.routes().contains_key(&OrderVenueId::new("o2")),
        "the leg that was never sent keeps its row until evicted"
    );
}

/// The control: an order that is NOT a registered close is decoded exactly as before this change (one `OrderFilled`, no
/// relabel), so a plain fill is never mistaken for a leg.
#[test]
fn a_fill_of_an_ordinary_order_is_not_relabelled() {
    let mut routes = RouteTable::default();
    routes.insert("o9".into(), key("c-plain"));
    let mut placed = OrderKeyIndex::default();
    let mut closes = OrderKeyIndex::default();
    let evs = fold_without_exits(
        &fill_envelope("o9", "T9", "B", 1000),
        &mut routes,
        &mut placed,
        &mut closes,
    );
    assert_eq!(event_names(&evs), ["Fill", "OrderFilled"]);
}

/// A long of 10 000 EUR/USD (trade 101), as `forex_connect_open_trades` writes it.
const LONG_10K: &str =
    r#"[{"trade_id":"101","instrument":"EUR/USD","buysell":"B","amount":10000,"open_time":1.0}]"#;

/// What the exec thread holds for a stop-limit's Close Limit "sell 10 000, never below 1.0945" the venue answered with
/// order `o1`: routed, and its tracker knows the leg and where the limit rests.
fn close_limit_sent() -> (RouteTable, OrderKeyIndex<super::PlacedOrder>, OrderKeyIndex<CloseTracker>)
{
    let mut routes = RouteTable::default();
    let mut closes = OrderKeyIndex::default();
    routes.insert("o1".into(), key("c-sl"));
    let rest = crate::execution::close::LimitRest {
        instrument: "EUR/USD".into(),
        buy: false,
        rate: 1.0945,
    };
    let track =
        CloseTracker::new(10_000, None).with_legs(vec![("o1".into(), 10_000)]).resting_at(rest);
    super::register_close(&mut routes, &mut closes, key("c-sl"), Vec::new(), track);
    (routes, OrderKeyIndex::default(), closes)
}

/// **Finding 1(a) of the 2026-11-16 review: the venue ACCEPTED the Close Limit and then removed it unfilled** (the bid moved
/// from 1.0946 to 1.0943 on the way). The core already holds the order `Accepted`, and an `OrderRejected` from there is
/// refused by the FSM: it stayed `Accepted` for ever and trade 101 had neither close nor `L`. Now the removal says nothing
/// to the core, the leg's route goes, and the limit RESTS as trade 101's take-profit at 1.0945 (`rest_missed`): the order
/// stays accepted, and when the bid comes back the take-profit's fill ends it `OrderFilled`. Both of the venue's words.
#[test]
fn a_close_limit_the_venue_accepted_then_removed_rests_as_the_take_profit_and_its_fill_ends_the_order()
 {
    for kind in ["rejected", "canceled"] {
        let (mut routes, mut placed, mut closes) = close_limit_sent();
        let mut exits = OrderKeyIndex::default();
        let removed = serde_json::json!({"kind": kind, "order_id": "o1", "timestamp": 5});
        let evs = folded(&removed, &mut routes, &mut placed, &mut closes, &mut exits);
        assert!(evs.is_empty(), "{kind}: never an OrderRejected after the accept: {evs:?}");
        assert!(
            !routes.routes().contains_key(&OrderVenueId::new("o1")),
            "{kind}: the removed leg's route is dead"
        );
        let mut missed = crate::execution::close::take_missed(&mut closes);
        let (missed_key, missed) = missed.pop().expect("one miss");
        let mut venue = Script::new(LONG_10K, "[]");
        let evs = super::rest_missed(
            missed_key,
            missed,
            &mut routes,
            &mut placed,
            &mut exits,
            &mut venue,
        );
        assert!(evs.is_empty(), "{kind}: the order stays accepted, now resting: {evs:?}");
        assert_eq!(venue.log, ["place 101 10000 1.0945"], "{kind}");
        let sl = OrderClientId::new("c-sl");
        assert!(
            exits.contains_key(id_key(&sl))
                && placed.get(id_key(&sl)).expect("held").order_id.as_str() == "P1",
            "{kind}"
        );
        let evs = folded(
            &fill_envelope("P1", "101-close-P1", "S", 10_000),
            &mut routes,
            &mut placed,
            &mut closes,
            &mut exits,
        );
        assert_eq!(event_names(&evs), ["Fill", "OrderFilled"], "{kind}");
        assert!(
            matches!(&evs[1], Event::OrderFilled(f) if f.order_client_id == vike_order_sessions::test_support::key("c-sl")),
            "{kind}"
        );
    }
}

/// When the missed Close Limit's limit cannot rest either (here the trade is gone), the order ends `OrderCanceled`, the
/// legal terminal from `Accepted`, naming both reasons and stamped with the venue's removal.
#[test]
fn a_removed_close_limit_that_cannot_rest_ends_cancelled_naming_both_reasons() {
    let (mut routes, mut placed, mut closes) = close_limit_sent();
    let mut exits = OrderKeyIndex::default();
    let removed = serde_json::json!({"kind": "rejected", "order_id": "o1", "timestamp": 5});
    assert!(folded(&removed, &mut routes, &mut placed, &mut closes, &mut exits).is_empty());
    let (missed_key, missed) =
        crate::execution::close::take_missed(&mut closes).pop().expect("one miss");
    let mut venue = Script::new("[]", "[]");
    let evs =
        super::rest_missed(missed_key, missed, &mut routes, &mut placed, &mut exits, &mut venue);
    let [Event::OrderCanceled(c)] = &evs[..] else { panic!("one cancel: {evs:?}") };
    assert_eq!((c.order_client_id, c.timestamp), (key("c-sl"), 5));
    use crate::refusals::RefusalFxcmOrder as R;
    let both = R::MissedCannotRest {
        missed: Box::new(R::CloseLegRejected {
            owed: 10_000,
            oid: "o1".into(),
            why: Box::new(R::RejectedAfterAccepting { words: "rejected".into() }),
        }),
        why: Box::new(R::NoTradeToBind {
            held: "long",
            instrument: "EUR/USD".into(),
            order: "sell",
            word: ExitKind::Limit.word(),
            units: 10_000,
        }),
    };
    // The node's own end: its `error` says which (SPEC_NO_TEXT §1.1), both reasons in it.
    assert_eq!(
        (c.cause, c.error),
        (
            vike_model::events::CancelCause::Node,
            both.checked_error().map(vike_errors::NestedError::new)
        )
    );
    let words = both.to_string();
    assert!(
        words.contains("without filling it")
            && words.contains("could not rest as the trade's take-profit")
            && words.contains("no open long trade"),
        "{words}"
    );
    assert!(exits.is_empty() && venue.log.is_empty());
}

/// **Finding 1(b): the venue REFUSED the Close Limit outright.** Nothing was accepted, so the limit rests as trade 101's
/// take-profit at 1.0945 and the order is accepted as that (`rest_refused`); when it cannot rest either, the refusal names
/// both reasons.
#[test]
fn a_close_limit_the_venue_refused_rests_as_the_take_profit_or_names_both_reasons() {
    let ask = crate::execution::exit::Ask {
        instrument: "EUR/USD",
        buy: false,
        kind: ExitKind::Limit,
        units: 10_000,
        rate: 1.0945,
    };
    let refused = crate::refusals::RefusalFxcmOrder::Native {
        code: -6,
        message: "price is not available".into(),
    };
    let mut venue = Script::new(LONG_10K, "[]");
    let (first, group) = super::rest_refused(
        &refused,
        &ask,
        &table().display(key("c-sl")),
        &|_: &OrderVenueId| false,
        &mut venue,
    )
    .expect("rests");
    assert_eq!((first.order_id.as_str(), group.covered()), ("P1", 10_000));
    assert_eq!(venue.log, ["place 101 10000 1.0945"]);
    let mut gone = Script::new("[]", "[]");
    let (unknown, why, _) = super::rest_refused(
        &refused,
        &ask,
        &table().display(key("c-sl")),
        &|_: &OrderVenueId| false,
        &mut gone,
    )
    .expect_err("no trade");
    assert!(!unknown);
    assert!(
        matches!(&*why, crate::refusals::RefusalFxcmOrder::CloseLimitRefusedCannotRest { missed, .. }
            if **missed == refused),
        "{why:?}"
    );
    let why = why.to_string();
    assert!(
        why.contains("price is not available")
            && why.contains("could not rest")
            && why.contains("no open long trade"),
        "{why}"
    );
}

/// The venue's answer on the live demo of 2026-11-16 (account fxcm #9), word for word: a SELL `L` at 1.10011 on a long trade
/// while the bid stood at 1.1004, below the market where a take-profit may not rest.
const LIVE_ORA_20115: &str = "Description=19915;DAS 19915: ZDas Exception ORA-20115: Stop/Limit price did not pass \
     validation 1.10066(1.1004) vs 1.10004";

/// **The live ORA-20115, scripted.** The stop-limit "sell 1000 at 1.10041, not below 1.10011" fired; its Close Limit missed
/// (the bid came back up past the limit on the way) and its limit could not rest as the trade's `L` either: the venue
/// refuses an `L` below the market with ORA-20115. The order is refused ONCE, naming both reasons and the venue's own words,
/// and nothing else is sent: never a plain limit, never a second try.
#[test]
fn the_live_ora_20115_on_the_take_profit_refuses_the_order_once_naming_both_reasons() {
    let one_long = r#"[{"trade_id":"101","instrument":"EUR/USD","buysell":"B","amount":1000,"open_time":1.0}]"#;
    let ask = crate::execution::exit::Ask {
        instrument: "EUR/USD",
        buy: false,
        kind: ExitKind::Limit,
        units: 1000,
        rate: 1.10011,
    };
    let mut venue = Script::new(one_long, "[]");
    venue.placements.push_back(Err(crate::transport::sys::FxcmError::Native {
        code: -6,
        message: LIVE_ORA_20115.into(),
    }));
    let missed = crate::refusals::RefusalFxcmOrder::Native {
        code: -6,
        message: "the price is not available".into(),
    };
    let (unknown, why, _) = super::rest_refused(
        &missed,
        &ask,
        &table().display(key("c-sl")),
        &|_: &OrderVenueId| false,
        &mut venue,
    )
    .expect_err("refused");
    assert!(!unknown, "a definite refusal, never an unknown outcome");
    let why = why.to_string();
    assert!(
        why.contains("never worse than 1.10011")
            && why.contains("the price is not available")
            && why.contains("could not rest as the trade's take-profit")
            && why.contains("ORA-20115"),
        "{why}"
    );
    assert_eq!(venue.log, ["place 101 1000 1.10011"], "one try at the take-profit, nothing more");
}

/// An envelope for an order nobody routed publishes nothing (the declared restart hole), whatever the closes hold.
#[test]
fn an_envelope_for_an_unrouted_order_publishes_nothing() {
    let (mut routes, mut placed, mut closes) = two_leg_close(None, 2000);
    let evs = fold_without_exits(
        &fill_envelope("o-stranger", "T0", "S", 1000),
        &mut routes,
        &mut placed,
        &mut closes,
    );
    assert!(evs.is_empty());
    assert_eq!(closes.len(), 1, "and the close in progress is untouched");
}

/// **A trade's stop-loss and take-profit through the exec thread's own folding** (the venue's measured batch of a FIRED
/// stop, 2026-10-26: the take-profit's Orders Delete with status `C` first, then the ClosedTrades fill whose order id is
/// the stop's): the take-profit is cancelled exactly once and leaves BOTH bookkeeping maps (it has no resting order and
/// nothing further can arrive for it), the stop is FILLED (never relabelled: it is no close in progress), leaves the cancel
/// map (a fill ends cancelability) and KEEPS its route (a fill never closes routing: a reconnect replays it).
#[test]
fn a_fired_stop_and_the_venues_cancel_of_its_take_profit_each_prune_what_they_end() {
    let (stop, take_profit) = (OrderClientId::new("stop"), OrderClientId::new("take-profit"));
    let mut routes = RouteTable::default();
    routes.insert("416154904".into(), id_key(&stop));
    routes.insert("416154901".into(), id_key(&take_profit));
    let mut placed = OrderKeyIndex::default();
    placed.insert(id_key(&stop), exit_order("416154904"));
    placed.insert(id_key(&take_profit), exit_order("416154901"));
    let mut closes = OrderKeyIndex::default();

    let evs =
        fold_without_exits(&canceled_envelope("416154901"), &mut routes, &mut placed, &mut closes);
    assert_eq!(event_names(&evs), ["OrderCanceled"]);
    assert_eq!(order_client_id_of(&evs), Some(id_key(&take_profit)));
    assert!(
        !placed.contains_key(id_key(&take_profit))
            && !routes.routes().contains_key(&OrderVenueId::new("416154901"))
    );
    assert!(
        placed.contains_key(id_key(&stop))
            && routes.routes().contains_key(&OrderVenueId::new("416154904"))
    );

    let evs = fold_without_exits(
        &fill_envelope("416154904", "186983241-close-416154904", "S", 1000),
        &mut routes,
        &mut placed,
        &mut closes,
    );
    assert_eq!(
        event_names(&evs),
        ["Fill", "OrderFilled"],
        "the stop is filled, not a partial fill"
    );
    assert_eq!(order_client_id_of(&evs), Some(id_key(&stop)));
    assert!(!placed.contains_key(id_key(&stop)), "a filled order has nothing left to cancel");
    assert!(
        routes.routes().contains_key(&OrderVenueId::new("416154904")),
        "a fill keeps its route"
    );
    assert!(closes.is_empty());
}

/// An exit the node cancelled ITSELF: the `Cancel` arm removes the routing row when the venue confirms, so the venue's own
/// `canceled` envelope for it (its Orders Delete, status `C`) is unroutable and publishes nothing: one cancel event, not two.
#[test]
fn the_venues_echo_of_a_cancel_the_node_made_publishes_nothing_and_touches_nothing() {
    let stop = OrderClientId::new("stop");
    let mut routes = RouteTable::default();
    routes.insert("416154901".into(), key("take-profit"));
    routes.insert("416154904".into(), id_key(&stop));
    let mut placed = OrderKeyIndex::default();
    placed.insert(id_key(&stop), exit_order("416154904"));
    let mut closes = OrderKeyIndex::default();
    routes.remove(&"416154901".into()); // what the Cancel arm does once `delete_order` answered
    let evs =
        fold_without_exits(&canceled_envelope("416154901"), &mut routes, &mut placed, &mut closes);
    assert!(evs.is_empty());
    assert!(
        placed.contains_key(id_key(&stop))
            && routes.routes().contains_key(&OrderVenueId::new("416154904"))
    );
}

/// **FX-2: a cancel SENT with no answer is OUTCOME UNKNOWN, never a refusal** (decision 0303): the shared answer
/// (`vike_bridge_core::rest::cancel_rejected`), sent once, the order's rows KEPT, so the venue's own Orders Delete (status
/// `C`) then ends the order. The venue's refusal stays one.
#[test]
fn a_cancel_with_no_answer_is_unknown_and_the_venues_delete_then_ends_the_order() {
    use crate::transport::sys::FxcmError;
    let entry = OrderClientId::new("entry");
    let mut routes = RouteTable::default();
    routes.insert("416154901".into(), id_key(&entry));
    let mut placed = OrderKeyIndex::default();
    placed.insert(id_key(&entry), exit_order("416154901"));
    let unbuilt = OrderKeyIndex::default();
    let mut sent = 0;
    let event = super::cancel_resting(&mut placed, &mut routes, &unbuilt, id_key(&entry), |_| {
        sent += 1;
        Err(FxcmError::SentUnknown { code: -11, message: "no answer".into(), lookup: None })
    });
    assert_eq!(sent, 1);
    assert!(
        matches!(&event, Event::OrderCancelRejected(r) if cancel_outcome_unknown(&r.error)),
        "{event:?}"
    );
    assert!(
        placed.contains_key(id_key(&entry))
            && routes.routes().contains_key(&OrderVenueId::new("416154901"))
    );

    let refused = super::cancel_resting(&mut placed, &mut routes, &unbuilt, id_key(&entry), |_| {
        Err(FxcmError::Native { code: -6, message: "ORA-20136: order being executed".into() })
    });
    let said = crate::refusals::RefusalFxcmOrder::Native {
        code: -6,
        message: "ORA-20136: order being executed".into(),
    };
    assert!(
        matches!(&refused, Event::OrderCancelRejected(r) if r.error == said.checked_error().map(vike_errors::NestedError::new)),
        "the venue's refusal, in its words: {refused:?}"
    );

    let mut closes = OrderKeyIndex::default();
    let evs =
        fold_without_exits(&canceled_envelope("416154901"), &mut routes, &mut placed, &mut closes);
    assert_eq!(event_names(&evs), ["OrderCanceled"]);
    assert_eq!(order_client_id_of(&evs), Some(id_key(&entry)));
    assert!(placed.is_empty() && routes.routes().is_empty());
}

/// **A cancel of an order FXCM no longer holds is no refusal** (`ORA-20186` / `ORA-20169`, read by the transport as
/// `AlreadyGone`): the shared loop's non-terminal answer (`ALREADY_GONE_REASON`, no refusal id), the rows KEPT, so the
/// order's own event ends it: here its fill, which a cancel read as final would have made illegal.
#[test]
fn a_cancel_of_an_order_the_venue_no_longer_holds_waits_for_its_own_end() {
    let entry = OrderClientId::new("entry");
    let mut routes = RouteTable::default();
    routes.insert("416154904".into(), id_key(&entry));
    let mut placed = OrderKeyIndex::default();
    placed.insert(id_key(&entry), exit_order("416154904"));
    let event = super::cancel_resting(
        &mut placed,
        &mut routes,
        &OrderKeyIndex::default(),
        id_key(&entry),
        |_| Ok(super::OrderCancelAck::AlreadyGone),
    );
    // The venue's "no such order" refused the cancel, as the shared loop's answer says.
    assert!(
        matches!(&event, Event::OrderCancelRejected(r)
            if r.error == vike_bridge_core::refusals::RefusalBridgeCoreOrder::AlreadyGone
                .checked_error()
                .map(vike_errors::NestedError::new)),
        "{event:?}"
    );
    assert!(
        placed.contains_key(id_key(&entry))
            && routes.routes().contains_key(&OrderVenueId::new("416154904"))
    );
    let fill = fill_envelope("416154904", "186983241", "B", 1000);
    let evs = fold_without_exits(&fill, &mut routes, &mut placed, &mut OrderKeyIndex::default());
    assert_eq!(event_names(&evs), ["Fill", "OrderFilled"]);
    assert_eq!(order_client_id_of(&evs), Some(id_key(&entry)));
}

/// **A close's or an exit's failure names what it was** (`leg_failure`): a leg sent with no answer is OUTCOME UNKNOWN, a
/// failure before anything was sent (a read of the book, the shim's refusal before the send, no shim) is NOT SENT, and
/// any other definite failure is the venue's refusal, so the id agrees with the outcome the refusal declares.
#[test]
fn a_leg_failure_is_unknown_not_sent_or_refused_by_what_it_was() {
    use crate::refusals::RefusalFxcmOrder as R;
    use vike_model::RefusalOrderId::{NotSent, OutcomeUnknown, VenueRefused};
    let unread = R::OpenTradesUnread { error: Box::new(R::ShimNotLoaded) };
    let shim = R::NativeNotSent { code: -3, message: "offer not found".into() };
    let venue = R::Native { code: -6, message: "ORA-20115".into() };
    let none =
        R::NoTradeToClose { held: "long", instrument: "EUR/USD".into(), order: "sell", units: 1 };
    for why in [&unread, &shim, &R::ShimNotLoaded, &venue, &none] {
        assert_eq!(leg_failure(true, why), OutcomeUnknown, "{why:?}");
    }
    for why in [&unread, &shim, &R::ShimNotLoaded] {
        assert_eq!(leg_failure(false, why), NotSent, "{why:?}");
    }
    for why in [&venue, &none] {
        assert_eq!(leg_failure(false, why), VenueRefused, "{why:?}");
    }
}
