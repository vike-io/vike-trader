//! An operator's explicit order client id that the engine already holds ANSWERED or FINISHED is refused
//! by `lower_submit`, and the held order is left exactly as it was (`CoreThread::answered_order_client_id_status`,
//! `CoreThread::refuse_held_order_client_id`; decision 0207).
//!
//! # The defect these gate
//!
//! The door refuses a reused order client id from the PUBLISHED snapshot, which is coalesced: a second command
//! for one id inside one publish interval saw the same snapshot and passed. Past the door the core
//! inserted the new request into the registry UNDER THE SAME KEY, so an order the venue had accepted
//! was replaced by an `INITIALIZED` entry that the gatewayhub's dedup then never answered (it read the
//! repeat as a retry and dropped it), and the stuck-order watchdog rejected that entry locally while
//! the venue still held the original; a finished order's id gave the same result.
//!
//! # What is NOT refused, and why a test says so
//!
//! An order the venue has not answered (`INITIALIZED`, `SUBMITTED`) is the in-flight retry, passed as it
//! always was. `crates/vike-core/tests/runtime_latency.rs`'s `run_submit_hop` re-sends ONE order client id to a
//! probe that never answers, so the same rule keeps the measured submit hop measuring the work it always
//! measured. A minted order client id (empty on the wire) never asks the question at all.

use super::*;
use tracing_test::traced_test;
use vike_model::OrderStatus;
use vike_model::Venue;
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

/// A resting limit order on the core's venue and symbol, with `price` as the only term a test varies.
fn limit(order_client_id: &str, price: f64) -> Box<OrderRequest> {
    Box::new(OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        price: Some(price),
        order_type: vike_model::OrderType::Limit,
        ..Default::default()
    })
}

/// The ring's refusals of an order client id (`vike_model::RefusalOrderClientId`) naming `id`, by id and params.
fn refusals(
    c: &CoreThread<RecordingClient<OrderSessions>>,
    id: &str,
) -> Vec<vike_errors::ErrorCode> {
    let all = said_notes(c, &vike_model::RefusalOrderClientIdId::WORDS);
    all.into_iter().filter(|r| texts(r).iter().any(|t| t == id)).collect()
}

/// THE MEASURED CASE: the venue accepted the order and the registry holds it LIVE. A second command
/// for the same id, with other terms, sends nothing, writes nothing, and says so.
#[test]
#[traced_test]
fn an_order_client_id_whose_order_the_venue_accepted_is_refused_and_that_order_is_untouched() {
    let mut c = test_core();
    assert_eq!(c.apply_intent(OrderIntent::Submit(limit("dup1", 100.0)), 0), vec!["dup1"]);
    accept(&mut c, &oid("dup1"));
    let held =
        c.hot.engine.registry.get(&key("dup1")).cloned().expect("premise: the order is held");
    assert_eq!(held.status, OrderStatus::Accepted, "premise: the venue answered it");

    let again = c.apply_intent(OrderIntent::Submit(limit("dup1", 101.0)), 0);

    assert!(
        again.is_empty(),
        "nothing was submitted, so no order client id is returned: {again:?}"
    );
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "the repeat never reached the client");
    assert_eq!(
        c.hot.engine.registry.get(&key("dup1")),
        Some(&held),
        "the held order is byte for byte as it was"
    );
    assert_eq!(c.hot.engine.registry.len(), 1);
    let said = refusals(&c, "dup1");
    assert_eq!(said.len(), 1, "one ring line: {:?}", c.hot.recent);
    let live = vike_model::RefusalOrderClientId::UsedByLiveOrder {
        order: oid("dup1"),
        status: "ACCEPTED",
    };
    assert_eq!(
        said[0],
        live.error_code(),
        "ACCEPTED (still live): a live order is changed by its id"
    );
    assert!(logs_contain("is already used by an order that is ACCEPTED"), "a WARN at the command");
}

/// A FINISHED order's id is not free either: the dedup downstream would swallow the repeat.
#[test]
fn an_order_client_id_whose_order_is_filled_is_refused_and_books_nothing_twice() {
    let mut c = test_core();
    c.apply_intent(OrderIntent::Submit(market_request("done1")), 0);
    for event in fill_events(&oid("done1"), "sim", "BTCUSDT", 1, 1.0, 100.0) {
        c.dispatch(Ingest::Event(event));
    }
    let held =
        c.hot.engine.registry.get(&key("done1")).cloned().expect("premise: the order is held");
    assert_eq!(held.status, OrderStatus::Filled, "premise: it filled");

    let again = c.apply_intent(OrderIntent::Submit(market_request("done1")), 0);

    assert!(again.is_empty(), "{again:?}");
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "the repeat never reached the client");
    assert_eq!(
        c.hot.engine.registry.get(&key("done1")),
        Some(&held),
        "the filled order is not replaced"
    );
    let said = refusals(&c, "done1");
    assert_eq!(said.len(), 1, "{:?}", c.hot.recent);
    let ended = vike_model::RefusalOrderClientId::UsedByEndedOrder {
        order: oid("done1"),
        status: "FILLED",
    };
    assert_eq!(said[0], ended.error_code(), "already used by an order that is FILLED");
}

/// PRESERVE: an order the venue has not answered is the in-flight retry and goes through as it always
/// did (the entry is rewritten, the client is sent the repeat and its dedup drops it). This is the
/// state `run_submit_hop`'s probe holds for the whole run.
#[test]
fn an_order_client_id_whose_order_is_not_yet_answered_is_not_refused() {
    let mut c = test_core();
    assert_eq!(c.apply_intent(OrderIntent::Submit(limit("retry1", 100.0)), 0), vec!["retry1"]);
    assert_eq!(
        c.hot.engine.registry.get(&key("retry1")).map(|o| o.status),
        Some(OrderStatus::Initialized),
        "premise: a recording client answers nothing"
    );

    assert_eq!(c.apply_intent(OrderIntent::Submit(limit("retry1", 100.0)), 0), vec!["retry1"]);
    c.dispatch(Ingest::Event(Event::OrderSubmitted(vike_model::events::OrderSubmitted {
        order_client_id: key("retry1"),
        timestamp: 0,
    })));
    assert_eq!(
        c.hot.engine.registry.get(&key("retry1")).map(|o| o.status),
        Some(OrderStatus::Submitted)
    );
    assert_eq!(c.apply_intent(OrderIntent::Submit(limit("retry1", 100.0)), 0), vec!["retry1"]);

    assert_eq!(
        c.hot.engine.client.submissions.len(),
        3,
        "each retry reached the client, as before"
    );
    assert_eq!(c.hot.engine.registry.len(), 1, "one entry under the id");
    assert!(refusals(&c, "retry1").is_empty(), "{:?}", c.hot.recent);
}

/// PRESERVE: an order client id the engine does not hold, and a minted one, are never asked about.
#[test]
fn a_new_order_client_id_and_a_minted_one_are_not_refused() {
    let mut c = test_core();
    c.apply_intent(OrderIntent::Submit(limit("a", 100.0)), 0);
    accept(&mut c, &oid("a"));

    assert_eq!(c.apply_intent(OrderIntent::Submit(limit("b", 100.0)), 0), vec!["b"]);
    let one = c.apply_intent(OrderIntent::Submit(limit("", 100.0)), 0);
    let two = c.apply_intent(OrderIntent::Submit(limit("", 100.0)), 0);

    assert_eq!((one.len(), two.len()), (1, 1), "a minted submit always lowers");
    assert_ne!(one, two, "two mints are two ids");
    assert_eq!(c.hot.engine.registry.len(), 4);
    assert!(
        said_notes(&c, &vike_model::RefusalOrderClientIdId::WORDS).is_empty(),
        "{:?}",
        c.hot.recent
    );
}

/// Which statuses refuse. An exhaustive `match`, so a new `OrderStatus` does not compile until its
/// reuse is decided here (the unanswered pair is the only exemption, and the reason is in
/// `answered_order_client_id_status`'s doc).
fn refused(status: OrderStatus) -> bool {
    match status {
        OrderStatus::Initialized | OrderStatus::Submitted => false,
        OrderStatus::Accepted
        | OrderStatus::Triggered
        | OrderStatus::PartiallyFilled
        | OrderStatus::Filled
        | OrderStatus::Canceled
        | OrderStatus::Rejected
        | OrderStatus::Denied
        | OrderStatus::Expired
        | OrderStatus::PendingCancel
        | OrderStatus::Liquidated
        | OrderStatus::Emulated
        | OrderStatus::Released => true,
    }
}

const EVERY_STATUS: [OrderStatus; 14] = [
    OrderStatus::Initialized,
    OrderStatus::Submitted,
    OrderStatus::Accepted,
    OrderStatus::Triggered,
    OrderStatus::PartiallyFilled,
    OrderStatus::Filled,
    OrderStatus::Canceled,
    OrderStatus::Rejected,
    OrderStatus::Denied,
    OrderStatus::Expired,
    OrderStatus::PendingCancel,
    OrderStatus::Liquidated,
    OrderStatus::Emulated,
    OrderStatus::Released,
];

/// Every status, planted directly on the registry entry: refused exactly when `refused` says so, and a
/// refusal leaves the entry (whatever its status) as it was.
#[test]
fn every_status_but_the_unanswered_pair_refuses_a_reused_order_client_id() {
    for status in EVERY_STATUS {
        let mut c = test_core();
        c.apply_intent(OrderIntent::Submit(limit("p", 100.0)), 0);
        c.hot.engine.registry.get_mut(&key("p")).expect("premise: held").status = status;
        let held = c.hot.engine.registry.get(&key("p")).cloned();

        let again = c.apply_intent(OrderIntent::Submit(limit("p", 100.0)), 0);

        if refused(status) {
            assert!(again.is_empty(), "{status:?} must refuse, got {again:?}");
            assert_eq!(
                c.hot.engine.registry.get(&key("p")),
                held.as_ref(),
                "{status:?}: entry untouched"
            );
            assert_eq!(c.hot.engine.client.submissions.len(), 1, "{status:?}: nothing sent");
        } else {
            assert_eq!(again, vec!["p"], "{status:?} is the in-flight retry and must pass");
            assert_eq!(c.hot.engine.client.submissions.len(), 2, "{status:?}: the retry was sent");
        }
    }
}

/// The probe is the ROUTED engine's registry: the same id on another account's engine is another
/// order (the adapters' dedup is per account), so it is not refused by a book it does not belong to.
#[test]
fn the_same_order_client_id_on_another_engine_is_not_refused() {
    let mut c = core_of(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        vec![(1.0, engine_on(Venue::User, "BTCUSDT", RecordingClient::<OrderSessions>::default()))],
        CoreConfig::default(),
    );
    c.apply_intent(OrderIntent::Submit(limit("shared", 100.0)), 0);
    accept(&mut c, &oid("shared"));
    assert_eq!(
        c.hot.engine.registry.get(&key("shared")).map(|o| o.status),
        Some(OrderStatus::Accepted)
    );

    let mut other = limit("shared", 100.0);
    other.venue = vike_model::Venue::User;
    let placed = c.apply_intent(OrderIntent::Submit(other), 0);

    assert_eq!(placed, vec!["shared"], "the other venue's engine holds no such id");
    assert!(c.hot.extra_engines[0].1.registry.contains_key(&key("shared")));
}
