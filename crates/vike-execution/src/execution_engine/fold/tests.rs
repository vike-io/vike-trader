use super::*;
use vike_order_sessions::OrderSessions;

/// One event of a wire tag: each payload reads what it needs of this one body and ignores the rest.
fn event_of(tag: &str) -> Event {
    serde_json::from_value(serde_json::json!({
        "type": tag, "order_client_id": "c1", "trade_id": "t1", "venue": "sim", "symbol": "s",
        "position_side": "BOTH", "qty": 1.0, "average_price": 1.0, "funding_rate": 0.0, "amount": 0.0,
        "liquidation_price": 1.0, "side": 1, "last_qty": 1.0, "last_price": 1.0, "extra_commission": 0.0,
        "asked": 2.0, "sent": 1.0,
        "fill": { "trade_id": "t1", "order_client_id": "c1", "venue": "sim", "symbol": "s",
                  "side": 1, "last_qty": 1.0, "last_price": 1.0 },
    }))
    .unwrap_or_else(|e| panic!("{tag}: {e}"))
}

/// `is_terminal_event`'s answers over the whole `Event::TABLE`, so a move cannot change them.
#[test]
fn five_variants_of_the_table_are_terminal_and_no_other() {
    vike_order_sessions::test_support::in_table(|| {
        let yes: Vec<&str> = Event::TABLE
            .iter()
            .map(|row| row.wire_tag)
            .filter(|tag| is_terminal_event(&event_of(tag)))
            .collect();
        assert_eq!(
            yes,
            ["OrderRejected", "OrderDenied", "OrderFilled", "OrderCanceled", "OrderExpired"]
        );
    })
}

/// An engine holding one order the core numbered `number`, sent unanswered: on a registry that frees its finished
/// orders (`flat`, a history core's) a FLAT row still `Initialized`, else (a live core's) a row kept as a record. Its
/// position.
fn born_engine(
    number: crate::OrderCoreId,
    flat: bool,
) -> (Engine<crate::testing::RecordingClient<OrderSessions>>, Option<usize>) {
    let mut e = crate::testing::EngineBuilder::default().build();
    e.collect_applied_fills = true;
    if flat {
        e.registry.free_finished();
    }
    let order = vike_model::OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("o1"),
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        timestamp: 7,
        ..crate::testing::market_order(vike_order_sessions::test_support::key("t1"), 1, 1.0)
    };
    let names = Some((order.venue, order.symbol));
    let mut outbox = EventBusOutbox::default();
    let sent =
        e.submit_order_owned(Box::new(order), Some(number), names, None, false, 9, &mut outbox);
    assert!(sent.is_ok(), "admitted: {:?}", outbox.0);
    let at = e.registry.position_of(number);
    (e, at)
}

/// What a born fold of the order at `at` leaves: its status, its write stamp, the captured order events, the answers
/// dropped.
fn born_left(e: &Engine<crate::testing::RecordingClient<OrderSessions>>, at: usize) -> String {
    let status = e.registry.figures_at(at).map(|f| f.status);
    let stamp = e.registry.write_stamp(at).map(|(_, written)| written);
    format!("{status:?} {stamp:?} {:?} {}", e.order_events, e.events_dropped_order_unknown)
}

/// **A born order's answers fold in one write as each step's general fold folds them** (`Engine::fold_book_born`
/// against `Engine::fold_book_at` of each step): on a row still `Initialized`, flat (a history core's) or kept as a
/// record (as a registry filed by key keeps its orders), an `Accepted` (its `Submitted` with it) and a lone `Submitted`
/// leave the same status, write stamp and captured order events as the steps one by one; a row past `Initialized` and
/// an order not held are not folded, and nothing moves.
#[test]
fn a_born_order_folds_in_one_write_as_its_steps_fold() {
    use crate::{BookEvent, BookEventKind};
    let number = crate::OrderSlab::<usize>::default().insert(0);
    for flat in [true, false] {
        for kind in [BookEventKind::Accepted, BookEventKind::Submitted] {
            let last = BookEvent { order: number, at: 7, kind };
            let ((mut one, at), (mut steps, _)) =
                (born_engine(number, flat), born_engine(number, flat));
            assert!(
                one.fold_book_born(at, last),
                "{flat} {kind:?}: a row still Initialized takes it"
            );
            steps.fold_book_at(at, BookEvent { kind: BookEventKind::Submitted, ..last });
            if kind == BookEventKind::Accepted {
                steps.fold_book_at(at, last);
            }
            let at = at.expect("held");
            let what = born_left(&steps, at);
            assert_eq!(born_left(&one, at), what, "{flat} {kind:?}: what the steps fold");
            assert!(
                !one.fold_book_born(Some(at), last),
                "{flat} {kind:?}: a row past Initialized is not"
            );
            assert_eq!(born_left(&one, at), what, "{flat} {kind:?}: and nothing moves");
        }
    }
    let last = BookEvent { order: number, at: 7, kind: BookEventKind::Accepted };
    let (mut held, at) = born_engine(number, true);
    let at = at.expect("held");
    let left = born_left(&held, at);
    assert!(!held.fold_book_born(None, last), "an order not held is not folded");
    assert_eq!(born_left(&held, at), left, "and nothing moves");
}
