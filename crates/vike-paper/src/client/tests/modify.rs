use super::support::drain;
use super::*;
use vike_execution::ExecutionClient;
use vike_model::OrderRequest;
use vike_model::Venue;
use vike_order_sessions::test_support::{key, table};

fn limit_request(order_client_id: &str, side: i32, qty: f64, price: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(price),
        ..Default::default()
    }
}

#[test]
fn modify_reprices_the_resting_order_in_place() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    c.submit(&limit_request("o1", 1, 1.0, 90.0), &table()).unwrap(); // rest a buy limit: qty 1 @ 90
    c.modify(&limit_request("o1", 1, 1.0, 90.0), &table(), Some(2.0), Some(95.0)).unwrap(); // re-quote: qty 2 @ 95

    // the modify surfaces as a canonical OrderModified
    assert!(
        std::iter::from_fn(|| c.poll_events()).any(|e| matches!(e, Event::OrderModified(_))),
        "modify emits OrderModified"
    );
    // and the resting order is updated IN PLACE (not canceled + re-created)
    let order = c.resting(key("o1")).expect("order still resting after modify");
    assert_eq!(order.size, 2.0, "resting qty modified");
    assert_eq!(order.price, Some(95.0), "resting price modified");
}

/// **A paper book names no venue order** (spec B's B1): its accept and its modify carry `venue_order_id: None`, since
/// our key already names the order. ⚠ `OrderRecord::apply_over_lost_prefix` walks an `Initialized` order over its lost
/// `OrderSubmitted` only for an accept that NAMES a venue order, so a paper order would stay `Initialized` there; the
/// book always says `OrderSubmitted` first, so that path is never reached.
#[test]
fn a_paper_book_submits_before_it_accepts_and_names_no_venue_order() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    let request = limit_request("o1", 1, 1.0, 90.0);
    c.submit(&request, &table()).unwrap();
    c.modify(&request, &table(), Some(2.0), None).unwrap();
    let said = drain(&mut c);
    let [Event::OrderSubmitted(s), Event::OrderAccepted(a), Event::OrderModified(m)] = &said[..]
    else {
        panic!("submitted, accepted, modified: {said:#?}");
    };
    assert_eq!((s.order_client_id, a.order_client_id), (key("o1"), key("o1")));
    assert_eq!((&a.venue_order_id, &m.venue_order_id), (&None, &None));

    let mut lost = vike_model::OrderRecord::new(request.clone());
    assert!(lost.apply_over_lost_prefix(&said[1]).is_err(), "no venue order: no implied submit");
    assert_eq!(lost.status, vike_model::OrderStatus::Initialized);
    let mut walked = vike_model::OrderRecord::new(request);
    for event in &said {
        walked.apply(event).unwrap();
    }
    assert_eq!((walked.status, walked.venue_order_id), (vike_model::OrderStatus::Accepted, None));
}

#[test]
fn modify_of_unknown_or_filled_order_is_a_noop() {
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    c.modify(&limit_request("ghost", 1, 1.0, 90.0), &table(), Some(2.0), Some(95.0)).unwrap(); // never submitted
    assert!(c.poll_events().is_none(), "modifying an unknown order emits nothing");
}

/// **A cancel is answered with the cause it was sent for** (decision 0339): the numbered door names the order's end
/// by its `cause`, for an order the core numbered (taken out by the number) and for one its submit gave no number
/// (by its key); the key door, which is handed no cause, answers `user`.
#[test]
fn a_cancel_is_answered_with_the_cause_it_was_sent_for() {
    use vike_model::events::CancelCause;
    let unspecified = vike_model::OrderCancelIntent::Unspecified;
    let number = vike_execution::OrderSlab::default().insert(());
    let symbol = vike_marketdata::Symbol::new("BTCUSDT");
    let mut c = ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    c.submit_numbered(&limit_request("numbered", 1, 1.0, 90.0), &table(), Some(number), symbol)
        .unwrap();
    c.submit(&limit_request("named", 1, 1.0, 90.0), &table()).unwrap();
    c.submit(&limit_request("plain", 1, 1.0, 90.0), &table()).unwrap();
    let _ = drain(&mut c);

    c.cancel_numbered(key("numbered"), &table(), Some(number), unspecified, CancelCause::Oco)
        .unwrap();
    c.cancel_numbered(key("named"), &table(), None, unspecified, CancelCause::Rebalance).unwrap();
    c.cancel(key("plain"), &table(), unspecified).unwrap();
    let ended: Vec<_> = drain(&mut c)
        .into_iter()
        .filter_map(|event| match event {
            Event::OrderCanceled(canceled) => Some((canceled.order_client_id, canceled.cause)),
            _ => None,
        })
        .collect();
    assert_eq!(
        ended,
        [
            (key("numbered"), CancelCause::Oco),
            (key("named"), CancelCause::Rebalance),
            (key("plain"), CancelCause::User),
        ]
    );
    for name in ["numbered", "named", "plain"] {
        assert!(c.resting(key(name)).is_none(), "{name} left the book");
    }
}
