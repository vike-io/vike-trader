//! The resting ledger's and the bridge-learning record's unit tests.

use vike_model::events::{CancelCause, OrderAccepted, OrderCanceled, OrderRejected};

use vike_order_sessions::test_support::{key, keys, table};

use super::*;
use crate::trade::session::event_key;

/// `VenueLinkSupervisorResting::finished`, the event keyed as the forwarder keys it.
fn finished(resting: &mut VenueLinkSupervisorResting, event: &Event) {
    resting.finished(event, event_key(event), &table());
}

/// `BridgeLearning::note`, the event keyed as the forwarder keys it.
fn note(learning: &BridgeLearning, event: &Event) {
    learning.note(event, event_key(event));
}

fn rejected(order_client_id: &str) -> Event {
    Event::OrderRejected(OrderRejected {
        cause: None,
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        timestamp: 0,
        error: None,
    })
}

#[test]
fn an_order_stays_in_the_ledger_until_a_terminal_event_names_it() {
    let mut resting = VenueLinkSupervisorResting::default();
    assert!(resting.is_empty());
    resting.sent(key("a"), 1.0, "");
    resting.sent(key("b"), 1.0, "");
    finished(
        &mut resting,
        &Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key("a"),
            venue_order_id: None,
            timestamp: 0,
        }),
    );
    assert!(!resting.is_empty(), "an accept does not finish an order");
    finished(&mut resting, &rejected("a"));
    assert_eq!(resting.orders.len(), 1);
    finished(
        &mut resting,
        &Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key("b"),
            timestamp: 0,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }),
    );
    assert!(resting.is_empty());
}

/// An ibkr partial fill of AAPL at 190 (`crate::testkit::fixtures::partial_fill`).
fn partial(order_client_id: &str, trade_id: &str, qty: f64) -> Event {
    crate::testkit::fixtures::partial_fill("AAPL", 190.0, order_client_id, trade_id, qty)
}

/// F4 (re-review of Part B). A bridge that finds out an order finished while it was down reports the fills it
/// missed as PARTIAL fills (it cannot know the total), so the ledger used to keep such an order for ever and
/// hold every later rebuild of a live session. The fills that add up to the order's quantity retire it, each
/// execution counted once, so a replay of a fill does not.
#[test]
fn fills_that_add_up_to_the_quantity_retire_an_order_and_a_replayed_fill_counts_once() {
    let mut resting = VenueLinkSupervisorResting::default();
    resting.sent(key("c-a"), 10.0, "");
    finished(&mut resting, &partial("c-a", "t1", 4.0));
    assert!(!resting.is_empty(), "4 of 10");
    finished(&mut resting, &partial("c-a", "t1", 4.0));
    finished(&mut resting, &partial("c-a", "t1", 4.0));
    assert!(!resting.is_empty(), "the replay of t1 is not another 4");
    finished(&mut resting, &partial("c-a", "t2", 6.0));
    assert!(resting.is_empty(), "4 + 6 = 10: the order is done");
}

#[test]
fn an_order_of_unknown_quantity_is_retired_only_by_a_terminal_event() {
    let mut resting = VenueLinkSupervisorResting::default();
    resting.sent(key("c-a"), 0.0, "");
    finished(&mut resting, &partial("c-a", "t1", 4.0));
    finished(&mut resting, &partial("c-a", "t2", 400.0));
    assert!(!resting.is_empty());
    finished(&mut resting, &rejected("c-a"));
    assert!(resting.is_empty());
}

#[test]
fn fills_of_an_order_the_ledger_never_sent_change_nothing() {
    let mut resting = VenueLinkSupervisorResting::default();
    finished(&mut resting, &partial("c-x", "t1", 4.0));
    assert!(resting.is_empty());
}

#[test]
fn a_ledger_that_overflowed_is_never_empty() {
    let mut resting = VenueLinkSupervisorResting::default();
    for n in 0..=MAX_RESTING {
        resting.sent(key(&format!("c-{n}")), 1.0, "");
    }
    for n in 0..=MAX_RESTING {
        finished(&mut resting, &rejected(&format!("c-{n}")));
    }
    assert!(!resting.is_empty(), "past the bound the ledger only remembers that it overflowed");
    assert!(resting.overflowed());
}

/// A bridge that announced (accepted) these orders.
fn announcing(order_client_ids: &[&str]) -> BridgeLearning {
    let learning = BridgeLearning::default();
    for id in order_client_ids {
        note(
            &learning,
            &Event::OrderAccepted(OrderAccepted {
                order_client_id: key(id),
                venue_order_id: None,
                timestamp: 0,
            }),
        );
    }
    learning
}

/// `unaccounted`'s order client ids alone.
fn unaccounted_ids(held: &[OrderIdKey], learning: &BridgeLearning) -> Vec<OrderClientId> {
    let missing = unaccounted(held, learning, &table());
    assert!(missing.iter().all(|(id, k)| key(id.as_str()) == *k), "each id with its own key");
    missing.into_iter().map(|(id, _)| id).collect()
}

#[test]
fn the_unaccounted_are_the_ledger_order_client_ids_the_bridge_never_announced_sorted() {
    let held = keys(&["c-b", "c-a", "c-c"]);
    assert_eq!(unaccounted_ids(&held, &announcing(&["c-b", "x"])), ["c-a", "c-c"]);
    assert!(unaccounted_ids(&held, &announcing(&["c-a", "c-b", "c-c"])).is_empty());
    assert_eq!(unaccounted_ids(&held, &announcing(&[])), ["c-a", "c-b", "c-c"]);
}

#[test]
fn the_sample_is_the_first_ten_order_client_ids_sorted_by_text() {
    // `c-10` sorts before `c-2` as text, whatever the keys' own order.
    let ids: Vec<String> = (0..12).rev().map(|n| format!("c-{n}")).collect();
    let held: Vec<OrderIdKey> = ids.iter().map(|id| key(id)).collect();
    let words = sample(&held, &table());
    assert_eq!(words, "c-0, c-1, c-10, c-11, c-2, c-3, c-4, c-5, c-6, c-7");
}

#[test]
fn a_bridge_that_accounted_for_everything_lifts_on_any_tier() {
    for tier in [AccountTier::Demo, AccountTier::Live] {
        assert_eq!(decide(tier, vec![], false), VenueLinkSupervisorDecision::Lift);
    }
}

/// R1: the tier decides what an unaccounted order means. A live session rebuilds unattended and the hold is
/// its only barrier.
#[test]
fn an_unaccounted_order_lifts_a_demo_session_with_the_order_client_ids_named_and_holds_a_live_one()
{
    let missing = vec![OrderClientId::new("c-gone")];
    assert_eq!(
        decide(AccountTier::Demo, missing.clone(), false),
        VenueLinkSupervisorDecision::LiftNaming(missing.clone())
    );
    assert_eq!(
        decide(AccountTier::Live, missing.clone(), false),
        VenueLinkSupervisorDecision::Hold(missing)
    );
}

/// A ledger that overflowed cannot be accounted for, whatever the bridge announced.
#[test]
fn an_overflowed_ledger_is_never_accounted_for() {
    assert_eq!(
        decide(AccountTier::Demo, vec![], true),
        VenueLinkSupervisorDecision::LiftNaming(vec![])
    );
    assert_eq!(decide(AccountTier::Live, vec![], true), VenueLinkSupervisorDecision::Hold(vec![]));
}

#[test]
fn what_the_bridge_announces_is_noted_per_order() {
    let learning = BridgeLearning::default();
    note(
        &learning,
        &Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key("c-a"),
            venue_order_id: None,
            timestamp: 0,
        }),
    );
    note(&learning, &rejected("c-b"));
    note(
        &learning,
        &Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key("c-ignored"),
            timestamp: 0,
        }),
    );
    assert_eq!(
        unaccounted_ids(&keys(&["c-a", "c-b", "c-ignored"]), &learning),
        ["c-ignored"],
        "the accept and the reject announce; a submit does not"
    );
    assert!(!learning.is_learned());
    learning.mark_learned();
    assert!(learning.is_learned());
}

/// Finding 1: the ledger names the symbol each order was sent under: what a rebuilt bridge is taught before
/// it replays the day's executions.
#[test]
fn the_ledger_names_the_symbol_each_order_was_sent_under() {
    let pair = |c: &str, s: &str| vike_execution::RestoredOrder::new(key(c), s);
    let mut resting = VenueLinkSupervisorResting::default();
    resting.sent(key("c-b"), 1.0, "EURUSD");
    resting.sent(key("c-a"), 1.0, "AAPL");
    resting.sent(key("c-none"), 1.0, "");
    assert_eq!(
        resting.symbols(&table()),
        vec![pair("c-a", "AAPL"), pair("c-b", "EURUSD")],
        "sorted, and an order sent with no symbol is not taught"
    );
    finished(&mut resting, &rejected("c-a"));
    assert_eq!(
        resting.symbols(&table()),
        vec![pair("c-b", "EURUSD")],
        "a finished order leaves with its symbol"
    );
}

#[test]
fn the_unlearned_words_are_one_line_and_say_what_to_do() {
    let refusal = unlearned_refusal(vike_model::Venue::Ibkr, 120);
    let words = refusal.to_string();
    let error = refusal.checked_error().expect("the refusal is its error");
    assert_eq!(
        Some(vike_errors_table::words_of(vike_errors::HubKey::LOCAL, &error)).as_deref(),
        Some(words.as_str()),
        "a screen reads the same words"
    );
    assert!(!words.contains('\n') && !words.contains("  ") && !words.contains('\\'), "{words}");
    assert!(words.contains("120 s") && words.contains("IBKR session not learned"), "{words}");
    assert!(words.contains("restart the gatewayhub") && words.contains("NOT sent"), "{words}");
}
