//! What one `orderStatus` answer becomes, from the reply's shape to the events. The `{order, status,
//! statusTimestamp}` row is the WS `orderUpdates` row's shape as the venue's docs give it, hand-written:
//! no `orderStatus` reply of a closed order has been captured off the wire (decision 0171 owes that read).

use super::*;
use serde_json::json;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_model::events::CancelCause;
use vike_model::orders::client_id::with_order_table;
use vike_order_sessions::test_support::{key, table};

fn symbology() -> Symbology {
    let meta = json!({"universe": [{"name": "BTC", "szDecimals": 5, "maxLeverage": 40}]});
    Symbology::from_meta(&meta, &json!({"tokens": [], "universe": []}))
}

fn reply(status: &str) -> Value {
    json!({"status": "order", "order": {
        "order": {"coin": "BTC", "side": "B", "limitPx": "50000.0", "sz": "0.0", "origSz": "0.01",
                  "oid": 77, "cloid": "0xabc", "timestamp": 1000},
        "status": status, "statusTimestamp": 2000}})
}

fn events_of(read: Result<Value, VenueApiError>) -> Vec<Event> {
    confirm_events(key("c1"), 5, read, true, &symbology())
}

fn accepted_77(e: &Event) -> bool {
    matches!(e, Event::OrderAccepted(a)
        if a.order_client_id == key("c1") && a.venue_order_id.as_ref().map(|v| v.as_str()) == Some("77"))
}

/// The case this exists for: the order rests, the WS missed its `open` row, and the answer keeps it
/// from the watchdog's backstop reject.
#[test]
fn an_open_order_is_accepted_under_its_order_client_id_and_oid() {
    for word in ["open", "resting"] {
        let events = events_of(Ok(reply(word)));
        assert!(matches!(&events[..], [e] if accepted_77(e)), "{word}: {events:?}");
    }
}

/// A closed order is the accept and its terminal, on the order client id (the row carries the hash) and, for the
/// fill, under the engine's symbol.
#[test]
fn a_closed_order_is_the_accept_and_its_terminal() {
    let events = events_of(Ok(reply("filled")));
    match &events[..] {
        [a, Event::OrderFilled(f)] if accepted_77(a) => {
            assert_eq!(f.order_client_id, key("c1"));
            assert_eq!(
                f.fill.order_client_id,
                key("c1"),
                "the fill must carry the order client id too"
            );
            assert_eq!(f.fill.symbol.as_str(), "BTCUSDC.P", "the coin BTC under its user name");
            assert_eq!(f.fill.trade_id, "77", "the wrap's dedup key is the oid");
        }
        other => panic!("filled: {other:?}"),
    }
    for (word, cause) in [
        ("canceled", CancelCause::User),
        ("reduceOnlyCanceled", CancelCause::ReduceOnly),
        ("scheduledCancel", CancelCause::Disconnect),
    ] {
        let events = events_of(Ok(reply(word)));
        match &events[..] {
            [a, Event::OrderCanceled(c)] if accepted_77(a) => {
                assert_eq!(c.order_client_id, key("c1"), "{word}");
                assert_eq!(c.cause, cause, "{word}");
            }
            other => panic!("{word}: {other:?}"),
        }
    }
    let events = events_of(Ok(reply("triggered")));
    assert!(matches!(&events[..], [a, Event::OrderTriggered(_)] if accepted_77(a)), "{events:?}");
}

/// Refused by the venue: the terminal alone, because a refused order was never accepted.
#[test]
fn a_refused_order_is_the_terminal_reject_alone() {
    let events = events_of(Ok(reply("tickRejected")));
    match &events[..] {
        [Event::OrderRejected(r)] => {
            assert_eq!(r.order_client_id, key("c1"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalBridgeCoreOrder::Said { words: "tickRejected".into() }.checked_error()
            );
        }
        other => panic!("{other:?}"),
    }
}

/// A word this crate does not know proves the order exists, and nothing more.
#[test]
fn a_status_word_not_known_here_is_the_accept_alone() {
    for word in ["replaced", "somethingNewTheVenueAdded"] {
        let events = events_of(Ok(reply(word)));
        assert!(matches!(&events[..], [e] if accepted_77(e)), "{word}: {events:?}");
    }
}

/// Decision 0171's rule: `unknownOid` is the terminal reject for an order whose POST returned, and
/// nothing while it may still be in flight (or after a restart, which empties the ledger).
#[test]
fn absent_rejects_only_a_dispatched_order() {
    match &events_of(Ok(json!({"status": "unknownOid"})))[..] {
        [Event::OrderRejected(r)] => {
            assert_eq!(r.order_client_id, key("c1"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalBridgeCoreOrder::SubmitAbsent.checked_error(),
                "{r:?}"
            );
        }
        other => panic!("{other:?}"),
    }
    let undispatched =
        confirm_events(key("c1"), 5, Ok(json!({"status": "unknownOid"})), false, &symbology());
    assert!(undispatched.is_empty(), "{undispatched:?}");
}

/// A read that failed, and an answer of no shape this crate knows, say nothing about the order, even
/// for one whose POST returned.
#[test]
fn a_failed_read_and_a_wrong_shape_say_nothing() {
    assert!(
        events_of(Err(VenueApiError { code: 429, msg: "throttled".into(), http_status: None }))
            .is_empty()
    );
    for body in [
        json!(null),
        json!({}),
        json!({"status": "order"}),
        json!({"status": "order", "order": {"status": "open"}}),
        json!({"status": "order", "order": {"status": "open", "order": {"coin": "BTC"}}}),
        json!({"status": "order", "order": {"order": {"oid": 77}}}),
        json!({"status": "somethingElse"}),
    ] {
        assert!(events_of(Ok(body.clone())).is_empty(), "{body}");
    }
}

/// The ledger the exec thread marks is the one the confirm reads: a confirm handed a second, empty one
/// would stay silent on absent for good, and nothing else would notice.
#[test]
fn the_client_builds_one_ledger_and_hands_it_to_both_sides() {
    let client = include_str!("client.rs");
    assert_eq!(client.matches("DispatchLedger::default()").count(), 1);
    assert!(client.contains("ledger.clone(),"), "the confirm's handle");
    assert!(client.contains(" ledger,"), "the exec thread's handle");
    assert!(!include_str!("confirm.rs").contains("DispatchLedger::default()"));
}

/// **Every answer of the status read, as the events it becomes** (plan D's N5″-4, phase 1: today's behaviour, pinned
/// before the confirm goes by key): one line per answer, the events as JSON.
#[test]
fn golden_every_answer_of_the_status_read() {
    const EVENTS: &[&str] = &[
        r#"open: [{"type":"OrderAccepted","order_client_id":"c1","venue_order_id":"77","timestamp":5}]"#,
        r#"filled: [{"type":"OrderAccepted","order_client_id":"c1","venue_order_id":"77","timestamp":5},{"type":"OrderFilled","order_client_id":"c1","fill":{"trade_id":"77","order_client_id":"c1","venue":"hyperliquid","symbol":"BTCUSDC.P","side":1,"last_qty":0.01,"last_price":50000.0,"commission":0.0,"liquidity_side":"","timestamp":2000,"mark_price":null,"position_side":"BOTH"},"timestamp":2000}]"#,
        r#"canceled: [{"type":"OrderAccepted","order_client_id":"c1","venue_order_id":"77","timestamp":5},{"type":"OrderCanceled","order_client_id":"c1","timestamp":2000,"cause":"user"}]"#,
        r#"triggered: [{"type":"OrderAccepted","order_client_id":"c1","venue_order_id":"77","timestamp":5},{"type":"OrderTriggered","order_client_id":"c1","timestamp":2000}]"#,
        r#"tickRejected: [{"type":"OrderRejected","order_client_id":"c1","timestamp":2000,"error":{"id":12023209258547266725,"params":[{"text":"tickRejected"}]}}]"#,
        r#"replaced: [{"type":"OrderAccepted","order_client_id":"c1","venue_order_id":"77","timestamp":5}]"#,
        r#"unknownOid: [{"type":"OrderRejected","order_client_id":"c1","timestamp":5,"error":{"id":14921216123153743212}}]"#,
        r#"unknownOid, not dispatched: []"#,
        r#"a failed read: []"#,
    ];
    let mut lines = Vec::new();
    let mut case = |name: &str, events: Vec<Event>| {
        let events: Vec<String> = with_order_table(&table(), || {
            events.iter().map(|e| serde_json::to_string(e).expect("an event serializes")).collect()
        });
        lines.push(format!("{name}: [{}]", events.join(",")));
    };
    for word in ["open", "filled", "canceled", "triggered", "tickRejected", "replaced"] {
        case(word, events_of(Ok(reply(word))));
    }
    case("unknownOid", events_of(Ok(json!({"status": "unknownOid"}))));
    case(
        "unknownOid, not dispatched",
        confirm_events(key("c1"), 5, Ok(json!({"status": "unknownOid"})), false, &symbology()),
    );
    case(
        "a failed read",
        events_of(Err(VenueApiError { code: 429, msg: "throttled".into(), http_status: None })),
    );
    let misses = crate::test_support::golden_misses("EVENTS", &lines, EVENTS);
    assert!(misses.is_none(), "{}", misses.unwrap_or_default());
}

#[test]
fn the_read_tells_the_three_answers_apart() {
    assert!(read_status(json!({"status": "unknownOid"})).unwrap().is_none());
    assert!(read_status(reply("open")).unwrap().is_some());
    assert_eq!(read_status(json!({})).unwrap_err().code, E_TIMEOUT_AMBIGUOUS);
}
