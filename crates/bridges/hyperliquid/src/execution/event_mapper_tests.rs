use super::*;
use serde_json::json;
use std::assert_matches;
use vike_order_sessions::test_support::{key, table};

const V: vike_model::Venue = vike_model::Venue::Hyperliquid;

fn order(order_client_id: &str, coin: &str, side: i32, req_sz: f64) -> SubmittedOrder {
    SubmittedOrder {
        order_client_id: key(order_client_id),
        coin: coin.to_string(),
        side,
        req_sz,
        ts: 1000,
    }
}

// --- 1. /exchange response ---

#[test]
fn response_resting_filled_error_positional() {
    let response = json!({
        "status": "ok",
        "response": {"type": "order", "data": {"statuses": [
            {"resting": {"oid": 77738308}},
            {"filled": {"totalSz": "0.02", "avgPx": "1891.4", "oid": 77738309}},
            {"error": "Order must have minimum value of $10."}
        ]}}
    });
    let orders = [
        order("c-rest", "ETH", 1, 0.5),
        order("c-fill", "ETH", 1, 0.02), // fully filled
        order("c-err", "PURR/USDC", -1, 3.0),
    ];
    let evs = map_order_response(&response, V, &orders);
    assert_eq!(evs.len(), 3);

    match &evs[0] {
        Event::OrderAccepted(a) => {
            assert_eq!(a.order_client_id, key("c-rest"));
            assert_eq!(a.venue_order_id.as_ref().map(|v| v.as_str()), Some("77738308"));
        }
        other => panic!("expected OrderAccepted, got {other:?}"),
    }
    match &evs[1] {
        Event::OrderFilled(w) => {
            assert_eq!(w.order_client_id, key("c-fill"));
            assert_eq!(w.fill.trade_id, "77738309"); // oid keys the FSM wrap dedup
            assert_eq!(w.fill.venue, V);
            assert_eq!(w.fill.symbol, "ETH"); // coin carried through verbatim
            assert_eq!(w.fill.side, 1);
            assert_eq!(w.fill.last_qty, 0.02);
            assert_eq!(w.fill.last_price, 1891.4);
        }
        other => panic!("expected OrderFilled, got {other:?}"),
    }
    match &evs[2] {
        Event::OrderRejected(r) => {
            assert_eq!(r.order_client_id, key("c-err"));
            let said = RefusalBridgeCoreOrder::Said {
                words: "Order must have minimum value of $10.".into(),
            };
            assert_eq!(r.error.map(vike_errors::NestedError::written), said.checked_error());
        }
        other => panic!("expected OrderRejected, got {other:?}"),
    }
}

/// A crossing post-only (`Alo`) order is refused by the venue with a fixed sentence and no code; the
/// rejection carries the typed cause for that sentence and for nothing else.
#[test]
fn a_crossing_alo_order_is_a_typed_rejection_and_other_errors_are_not() {
    let response = json!({"status": "ok", "response": {"type": "order", "data": {"statuses": [
        {"error": "Post only order would have immediately matched, bbo was 100.0@100.5. asset=3"},
        {"error": "Order must have minimum value of $10."}
    ]}}});
    let orders = [order("c-alo", "ETH", 1, 1.0), order("c-min", "ETH", 1, 0.001)];
    let evs = map_order_response(&response, V, &orders);
    let crossed = RefusalBridgeCoreOrder::Said {
        words: "Post only order would have immediately matched, bbo was 100.0@100.5. asset=3"
            .into(),
    };
    assert_matches!(
        evs.as_slice(),
        [Event::OrderRejected(a), Event::OrderRejected(b)]
            if a.cause == Some(vike_model::events::RejectCause::PostOnlyWouldCross)
                && a.error.map(vike_errors::NestedError::written) == crossed.checked_error()
                && b.cause.is_none()
    );
}

/// ...and the socket repeats it as the status word `badAloPxRejected` (measured on the testnet), which
/// carries the same typed cause; any other reject status keeps none.
#[test]
fn the_alo_reject_status_word_on_the_socket_is_typed_too() {
    let row = |status: &str| {
        json!({"order": {"coin": "ETH", "side": "B", "limitPx": "1", "sz": "1", "oid": 7,
                         "cloid": "0x01", "timestamp": 5}, "status": status, "statusTimestamp": 6})
    };
    let typed = map_order_update(&row("badAloPxRejected"), V, &table()).expect("a reject");
    assert_matches!(
        typed,
        Event::OrderRejected(r) if r.cause == Some(vike_model::events::RejectCause::PostOnlyWouldCross)
    );
    let plain = map_order_update(&row("minTradeNtlRejected"), V, &table()).expect("a reject");
    assert_matches!(plain, Event::OrderRejected(r) if r.cause.is_none());
}

#[test]
fn response_partial_fill_when_totalsz_below_requested() {
    let response = json!({"status": "ok", "response": {"data": {"statuses": [
        {"filled": {"totalSz": "0.02", "avgPx": "1891.4", "oid": 5}}
    ]}}});
    let orders = [order("c1", "ETH", 1, 0.05)]; // requested 0.05, only 0.02 filled
    let evs = map_order_response(&response, V, &orders);
    match &evs[0] {
        Event::OrderPartiallyFilled(w) => {
            assert_eq!(w.fill.last_qty, 0.02);
            assert_eq!(w.order_client_id, key("c1"));
        }
        other => panic!("expected OrderPartiallyFilled, got {other:?}"),
    }
}

/// An answered fill (whole or part) implies the accept, naming the answer's oid on the order's own
/// order client id and ts; a `resting` row (already an accept), a refusal and a bare accept imply nothing.
#[test]
fn an_answered_fill_implies_an_accept_naming_its_oid_and_nothing_else_does() {
    let response = json!({"status": "ok", "response": {"data": {"statuses": [
        {"filled": {"totalSz": "0.02", "avgPx": "1891.4", "oid": 77738309}},
        {"filled": {"totalSz": "0.01", "avgPx": "1891.4", "oid": 77738310}},
        {"resting": {"oid": 5}},
        {"error": "Order must have minimum value of $10."}
    ]}}});
    let orders = [
        order("full", "ETH", 1, 0.02),
        order("part", "ETH", 1, 0.05),
        order("rest", "ETH", 1, 1.0),
        order("err", "ETH", 1, 1.0),
    ];
    let evs = map_order_response(&response, V, &orders);
    assert_eq!(evs.len(), 4, "the mapper itself stays one event per status");

    let accepts: Vec<Option<Event>> = evs
        .iter()
        .map(|event| vike_bridge_core::event_map::accept_implied_by_fill(event, true))
        .collect();
    for (accept, order_client_id, oid) in
        [(&accepts[0], "full", "77738309"), (&accepts[1], "part", "77738310")]
    {
        match accept {
            Some(Event::OrderAccepted(a)) => {
                assert_eq!(a.order_client_id, key(order_client_id));
                assert_eq!(a.venue_order_id.as_ref().map(|v| v.as_str()), Some(oid));
                assert_eq!(a.timestamp, 1000);
            }
            other => panic!("expected an OrderAccepted for {order_client_id}, got {other:?}"),
        }
    }
    assert!(accepts[2].is_none(), "a resting row is its own accept");
    assert!(accepts[3].is_none(), "a refusal implies no accept");
}

#[test]
fn response_top_level_err_rejects_every_order() {
    let response = json!({"status": "err", "response": "Insufficient margin to place order."});
    let orders = [order("a", "BTC", 1, 1.0), order("b", "ETH", -1, 2.0)];
    let evs = map_order_response(&response, V, &orders);
    assert_eq!(evs.len(), 2);
    let said = RefusalBridgeCoreOrder::Said { words: "Insufficient margin to place order.".into() };
    for (event, order_client_id) in evs.iter().zip(["a", "b"]) {
        match event {
            Event::OrderRejected(r) => {
                assert_eq!(r.order_client_id, key(order_client_id));
                assert_eq!(r.error.map(vike_errors::NestedError::written), said.checked_error());
            }
            other => panic!("expected OrderRejected, got {other:?}"),
        }
    }
}

/// HL-2: a pre-validation error is said ONCE for the whole batch (the venue's error-responses page), so one `error`
/// status refuses every order of it with its words; the old zip refused the first order and left the rest to the
/// confirm's `unknownOid`. A one-entry answer that is no error says nothing of the others: positional, as before.
#[test]
fn one_error_status_for_a_batch_refuses_every_order_of_it() {
    let one = |status: Value| json!({"status": "ok", "response": {"type": "order", "data": {"statuses": [status]}}});
    let orders = [order("a", "BTC", 1, 1.0), order("b", "ETH", -1, 2.0), order("c", "ETH", 1, 3.0)];
    let words = "Order price cannot be more than 80% away from the reference price";
    let evs = map_order_response(&one(json!({ "error": words })), V, &orders);
    let refused: Vec<(OrderIdKey, Option<vike_errors::ErrorCode>)> = evs
        .iter()
        .map(|e| match e {
            Event::OrderRejected(r) => {
                (r.order_client_id, r.error.map(vike_errors::NestedError::written))
            }
            other => panic!("expected OrderRejected, got {other:?}"),
        })
        .collect();
    let said = RefusalBridgeCoreOrder::Said { words: words.into() }.checked_error();
    assert_eq!(refused, [(key("a"), said), (key("b"), said), (key("c"), said)]);
    let evs = map_order_response(&one(json!({"resting": {"oid": 5}})), V, &orders);
    assert_matches!(evs.as_slice(), [Event::OrderAccepted(a)] if a.order_client_id == key("a"));
}

#[test]
fn response_waiting_for_trigger_is_accepted() {
    let response =
        json!({"status": "ok", "response": {"data": {"statuses": ["waitingForTrigger"]}}});
    let orders = [order("c1", "BTC", 1, 1.0)];
    let evs = map_order_response(&response, V, &orders);
    match &evs[0] {
        Event::OrderAccepted(a) => {
            assert_eq!(a.order_client_id, key("c1"));
            assert_eq!(a.venue_order_id, None); // no oid until it rests/triggers
        }
        other => panic!("expected OrderAccepted, got {other:?}"),
    }
}

// --- 2. orderUpdates ---

fn update(status: &str, oid: u64, cloid: &str) -> Value {
    json!({
        "order": {
            "coin": "BTC", "side": "B", "limitPx": "50000.0", "sz": "0.0",
            "origSz": "0.1", "oid": oid, "cloid": cloid, "timestamp": 1234
        },
        "status": status,
        "statusTimestamp": 5678
    })
}

#[test]
fn order_update_open_is_accepted_with_oid() {
    let event = map_order_update(&update("open", 42, "0xabc"), V, &table()).expect("event");
    match event {
        Event::OrderAccepted(a) => {
            assert_eq!(a.order_client_id, key("0xabc")); // cloid carried (caller remaps to order client id)
            assert_eq!(a.venue_order_id.as_ref().map(|v| v.as_str()), Some("42"));
            assert_eq!(a.timestamp, 5678); // statusTimestamp preferred
        }
        other => panic!("expected OrderAccepted, got {other:?}"),
    }
}

#[test]
fn order_update_filled_is_orderfilled_from_origsz() {
    let event = map_order_update(&update("filled", 7, "0xdef"), V, &table()).expect("event");
    match event {
        Event::OrderFilled(w) => {
            assert_eq!(w.order_client_id, key("0xdef"));
            assert_eq!(w.fill.trade_id, "7"); // oid keys the FSM-wrap dedup
            assert_eq!(w.fill.last_qty, 0.1); // origSz, not the (drained) sz=0.0
            assert_eq!(w.fill.last_price, 50000.0); // limitPx (lifecycle approximation)
            assert_eq!(w.fill.side, 1); // "B" = buy
            assert_eq!(w.fill.symbol, "BTC");
        }
        other => panic!("expected OrderFilled, got {other:?}"),
    }
}

#[test]
fn order_update_prefixed_canceled_by_suffix() {
    // a *Canceled variant not spelled plain "canceled"
    let event = map_order_update(&update("marginCanceled", 9, "0x1"), V, &table()).expect("event");
    match event {
        Event::OrderCanceled(c) => {
            assert_eq!(c.order_client_id, key("0x1"));
            assert_eq!(c.cause, vike_model::events::CancelCause::Margin);
        }
        other => panic!("expected OrderCanceled, got {other:?}"),
    }
    // the dead-man's-switch cancel that lacks the -ed suffix
    assert_matches!(
        map_order_update(&update("scheduledCancel", 9, "0x1"), V, &table()),
        Some(Event::OrderCanceled(_))
    );
}

#[test]
fn order_update_prefixed_rejected_by_suffix() {
    let event = map_order_update(&update("tickRejected", 3, "0x2"), V, &table()).expect("event");
    match event {
        Event::OrderRejected(r) => {
            assert_eq!(r.order_client_id, key("0x2"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalBridgeCoreOrder::Said { words: "tickRejected".into() }.checked_error()
            );
        }
        other => panic!("expected OrderRejected, got {other:?}"),
    }
}

#[test]
fn order_update_triggered() {
    assert_matches!(
        map_order_update(&update("triggered", 1, "0x3"), V, &table()),
        Some(Event::OrderTriggered(_))
    );
}

#[test]
fn order_update_unknown_status_is_soft_none() {
    // an unmapped status (the Hummingbot #7689 crash class) must be a soft no-op, not a panic
    assert!(map_order_update(&update("someBrandNewStatus", 1, "0x4"), V, &table()).is_none());
}

#[test]
fn order_update_falls_back_to_oid_when_no_cloid() {
    let row = json!({
        "order": {"coin": "BTC", "side": "A", "sz": "1.0", "oid": 555, "timestamp": 1},
        "status": "open"
    });
    match map_order_update(&row, V, &table()).expect("event") {
        Event::OrderAccepted(a) => assert_eq!(a.order_client_id, key("555")),
        other => panic!("expected OrderAccepted, got {other:?}"),
    }
}

#[test]
fn order_updates_frame_maps_recognized_rows_only() {
    let frame = json!({"channel": "orderUpdates", "data": [
        update("open", 1, "0xa"),
        update("weirdUnknown", 2, "0xb"), // dropped (soft no-op)
        update("filled", 3, "0xc")
    ]});
    let evs = map_order_updates(&frame, V, &table());
    assert_eq!(evs.len(), 2, "the unknown-status row drops out");
    assert_matches!(evs[0], Event::OrderAccepted(_));
    assert_matches!(evs[1], Event::OrderFilled(_));
}

// --- 3. userFills ---

fn fills_frame(is_snapshot: bool) -> Value {
    json!({"channel": "userFills", "data": {
        "isSnapshot": is_snapshot,
        "user": "0xmaster",
        "fills": [
            { // taker BUY
                "coin": "BTC", "px": "50000.0", "sz": "0.1", "side": "B",
                "oid": 100, "cloid": "0xc1", "tid": 900, "fee": "2.5",
                "feeToken": "USDC", "crossed": true, "dir": "Open Long",
                "startPosition": "0.0", "closedPnl": "0.0", "time": 111
            },
            { // maker SELL with a rebate (negative commission)
                "coin": "ETH", "px": "3000.0", "sz": "1.0", "side": "A",
                "oid": 101, "tid": 901, "fee": "-0.3",
                "feeToken": "USDC", "crossed": false, "dir": "Close Long",
                "startPosition": "1.0", "closedPnl": "5.0", "time": 222
            }
        ]
    }})
}

#[test]
fn user_fills_stream_taker_and_maker() {
    let out = map_user_fills(&fills_frame(false), V, &table());
    assert!(!out.is_snapshot);
    assert_eq!(out.fills.len(), 2);

    let taker = &out.fills[0];
    assert_eq!(taker.trade_id, "900"); // tid keys the Account-lane dedup
    assert_eq!(taker.order_client_id, key("0xc1")); // cloid carried
    assert_eq!(taker.venue, V);
    assert_eq!(taker.symbol, "BTC");
    assert_eq!(taker.side, 1); // "B" = buy
    assert_eq!(taker.last_qty, 0.1);
    assert_eq!(taker.last_price, 50000.0);
    assert_eq!(taker.commission, 2.5); // positive = cost
    assert_eq!(taker.commission_asset, vike_model::Asset::from_word("USDC"));
    assert_eq!(taker.liquidity_side, LiquiditySide::Taker); // crossed = true
    assert_eq!(taker.timestamp, 111);
    assert_eq!(taker.position_side, PositionSide::Both);

    let maker = &out.fills[1];
    assert_eq!(maker.trade_id, "901");
    assert_eq!(maker.order_client_id, key("101")); // no cloid -> oid fallback
    assert_eq!(maker.symbol, "ETH");
    assert_eq!(maker.side, -1); // "A" = sell
    assert_eq!(maker.commission, -0.3); // negative = maker rebate (SIGNED, kept as-is)
    assert_eq!(maker.liquidity_side, LiquiditySide::Maker); // crossed = false
}

#[test]
fn user_fills_exposes_snapshot_flag() {
    let out = map_user_fills(&fills_frame(true), V, &table());
    assert!(out.is_snapshot, "the initial snapshot flag must be surfaced, not dropped");
    assert_eq!(out.fills.len(), 2);
}

#[test]
fn user_fills_accepts_bare_body_without_envelope() {
    // the pump may hand us the inner {isSnapshot, fills} body directly
    let body = json!({
        "isSnapshot": false,
        "fills": [{"coin": "SOL", "px": "150.0", "sz": "2.0", "side": "B",
                   "oid": 1, "tid": 2, "fee": "0.1", "feeToken": "USDC",
                   "crossed": true, "time": 5}]
    });
    let out = map_user_fills(&body, V, &table());
    assert_eq!(out.fills.len(), 1);
    assert_eq!(out.fills[0].symbol, "SOL");
}

// --- 3b. the id-less fill is REFUSED on both lanes ---
//
// These gate the `TradeId::new` handling, not merely the type. Reverting any of the three sites
// to a permissive id (`unwrap_or_default()`, a `""` fallback, or an id synthesized from
// qty/px/ts) reddens them: each asserts the fill/wrap is ABSENT, so a permissive site turns the
// count from 0 back to 1. The hazard being gated is double-booking — `seen_trade_ids` cannot
// hold an id that does not exist, so an admitted id-less fill re-folds on every replay.

/// `userFills` (ACCOUNT lane): a row with `tid` absent, null or `""` yields no fill at all, on
/// an incremental frame AND on a snapshot. A tagged sibling in the same frame is unaffected.
#[test]
fn user_fill_without_a_tid_is_not_emitted() {
    let row = |tid: Value| {
        json!({"coin": "BTC", "px": "50000.0", "sz": "0.1", "side": "B", "oid": 100,
                   "cloid": "0xc1", "tid": tid, "fee": "1.0", "feeToken": "USDC",
                   "crossed": true, "time": 111})
    };
    let mut absent = row(Value::Null);
    absent.as_object_mut().expect("object").remove("tid");

    for (label, bad) in
        [("absent", absent), ("null", row(Value::Null)), ("empty string", row(json!("")))]
    {
        for is_snapshot in [false, true] {
            let frame = json!({"isSnapshot": is_snapshot, "fills": [bad.clone()]});
            let out = map_user_fills(&frame, V, &table());
            assert!(
                out.fills.is_empty(),
                "a `tid`-{label} fill must NOT be emitted (is_snapshot={is_snapshot}): an \
                     un-dedupable fill double-books position and PnL on replay"
            );
        }
    }

    // ...and the drop is per-row, not per-frame.
    let frame = json!({"isSnapshot": false, "fills": [row(json!("")), row(json!(900))]});
    let out = map_user_fills(&frame, V, &table());
    assert_eq!(out.fills.len(), 1, "only the untagged row drops");
    assert_eq!(out.fills[0].trade_id, "900");
}

/// `orderUpdates` (FSM lane): a `filled` row with no `oid` emits NOTHING — no `OrderFilled`
/// wrap, because `oid` is that wrap's dedup key and an un-dedupable wrap re-adds `filled_qty`
/// on every replay. Sibling rows in the same frame still map.
#[test]
fn order_update_filled_without_an_oid_is_not_emitted() {
    let bad = json!({
        "order": {"coin": "BTC", "side": "B", "sz": "1.0", "origSz": "1.0",
                  "limitPx": "50000.0", "cloid": "0xc9", "timestamp": 7},
        "status": "filled", "statusTimestamp": 8
    });
    assert!(
        map_order_update(&bad, V, &table()).is_none(),
        "a `filled` row with no `oid` must yield no FSM wrap"
    );

    let frame = json!({"channel": "orderUpdates", "data": [bad, update("filled", 3, "0xc")]});
    let evs = map_order_updates(&frame, V, &table());
    assert_eq!(evs.len(), 1, "only the oid-less row drops out");
    assert_matches!(evs[0], Event::OrderFilled(_));
}

/// `/exchange` (FSM lane): a `filled` status with no `oid` yields no event for THAT slot, and
/// the positional zip keeps every other slot's event — the emitter-split rule (no order
/// silently vanishes) is still served by the other slots plus the exec-side watchdog.
#[test]
fn response_filled_without_an_oid_is_not_emitted() {
    let response = json!({"status": "ok", "response": {"type": "order", "data": {"statuses": [
        {"filled": {"totalSz": "0.02", "avgPx": "1891.4"}},          // no oid
        {"filled": {"totalSz": "0.02", "avgPx": "1891.4", "oid": 5}} // fine
    ]}}});
    let orders = [order("c-noid", "ETH", 1, 0.02), order("c-ok", "ETH", 1, 0.02)];
    let evs = map_order_response(&response, V, &orders);
    assert_eq!(evs.len(), 1, "the oid-less slot emits nothing");
    match &evs[0] {
        Event::OrderFilled(w) => {
            assert_eq!(w.order_client_id, key("c-ok"));
            assert_eq!(w.fill.trade_id, "5");
        }
        other => panic!("expected the tagged OrderFilled, got {other:?}"),
    }
}

// --- 4. cloid determinism ---

#[test]
fn cloid_is_deterministic_and_well_formed() {
    let a = cloid_from_order_client_id("vike-000123");
    let b = cloid_from_order_client_id("vike-000123");
    assert_eq!(a, b, "same order client id -> same cloid (idempotent, no mapping table)");
    assert_ne!(
        a,
        cloid_from_order_client_id("vike-000124"),
        "distinct order client ids -> distinct cloids"
    );
    // "0x" + 16 bytes as 32 lowercase hex chars = 34 chars total
    assert_eq!(a.len(), 34);
    assert!(a.starts_with("0x"));
    assert!(
        a[2..].chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "lowercase hex only, got {a}"
    );
}

/// F-7: a `fee` HL sent that is not a number is COUNTED on the stream's `userFills` leg and on the
/// reconcile read of the same rows (`recon_client::parse_fills`), not booked as a silent `0.0`. Red
/// before the fix: both read it with `get_f64`/`json_number` and counted nothing.
#[test]
fn a_commission_that_is_not_a_number_is_counted_on_the_stream_and_the_reconcile_read() {
    use vike_bridge_core::json::malformed_commission_count;
    let row = |fee: serde_json::Value| {
        json!({"coin": "ETH", "px": "1891.4", "sz": "0.02", "side": "B", "time": 5, "tid": 77,
               "oid": 9, "crossed": true, "fee": fee, "feeToken": "USDC"})
    };
    let stream =
        |fee| map_user_fills(&json!({"fills": [row(fee)]}), V, &table()).fills[0].commission;
    let reconcile = |fee| {
        let body = json!([row(fee)]).to_string();
        let sessions = vike_order_sessions::test_support::table();
        crate::reconcile::parse_fills(&body, &sessions).unwrap()[0].commission
    };
    type Read<'a> = &'a dyn Fn(serde_json::Value) -> f64;
    let legs: [(&str, Read<'_>); 2] = [("stream", &stream), ("reconcile", &reconcile)];
    for (leg, read) in legs {
        let before = malformed_commission_count();
        assert_eq!(read(json!("oops")), 0.0, "{leg}: the fill still books, fee-free");
        assert!(
            malformed_commission_count() > before,
            "{leg}: the unreadable `fee` must be counted"
        );
        assert_eq!(read(json!("0.25")), 0.25, "{leg}: a readable fee is booked as stated");
    }
}

/// An id (`oid`, `tid`) is a JSON number or string as its text and anything else is empty (no venue id,
/// no fill); a text field (`cloid`, `coin`, `feeToken`) is a JSON string only. Pinned on the edge inputs
/// before the two reads moved onto `vike_bridge_core::json`.
#[test]
fn an_id_reads_a_number_or_a_string_and_a_text_field_a_string_only() {
    let accepted = |order: Value| match map_order_update(
        &json!({"status": "open", "order": order}),
        V,
        &table(),
    ) {
        Some(Event::OrderAccepted(a)) => (
            table().render(a.order_client_id).as_str().to_string(),
            a.venue_order_id.as_ref().map(|v| v.to_string()),
        ),
        other => panic!("an open row is an accept: {other:?}"),
    };
    assert_eq!(accepted(json!({"oid": 42})), ("42".to_string(), Some("42".to_string())));
    assert_eq!(accepted(json!({"oid": "43"})), ("43".to_string(), Some("43".to_string())));
    assert_eq!(accepted(json!({"oid": 1.5})), ("1.5".to_string(), Some("1.5".to_string())));
    for no_id in [json!({"oid": true}), json!({"oid": null}), json!({"oid": ["1"]}), json!({})] {
        assert_eq!(accepted(no_id.clone()), (String::new(), None), "{no_id}");
    }
    // a `cloid` that is not a string is no cloid: the key falls back to the oid
    assert_eq!(accepted(json!({"oid": 7, "cloid": 5})).0, "7");
    assert_eq!(accepted(json!({"oid": 7, "cloid": "0xab"})).0, "0xab");

    let fills = map_user_fills(
        &json!({"fills": [
            {"tid": 900, "coin": "BTC", "feeToken": "USDC", "sz": "1.0", "px": "100.0"},
            {"tid": "901", "coin": 3, "feeToken": true, "sz": "1.0", "px": "100.0"},
            {"tid": true, "coin": "ETH"},
            {"tid": null},
            {"coin": "ETH"},
        ]}),
        V,
        &table(),
    )
    .fills;
    assert_eq!(fills.len(), 2, "a fill with no readable tid is dropped");
    assert_eq!(fills[0].trade_id, "900");
    assert_eq!(
        (fills[0].symbol.as_str(), vike_model::asset_word(&fills[0].commission_asset)),
        ("BTC", "USDC")
    );
    assert_eq!(fills[1].trade_id, "901");
    assert_eq!(
        (fills[1].symbol.as_str(), vike_model::asset_word(&fills[1].commission_asset)),
        ("", "")
    );
}
