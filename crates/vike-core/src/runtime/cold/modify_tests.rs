//! The replacement note's terms: what a modify's cancel-then-new says it moved.

use super::*;
use crate::runtime::test_support::core_of;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_model::OrderType::{Limit, Stop, StopLimit, TakeProfit};
use vike_order_sessions::OrderSessions;

fn body(
    order_type: vike_model::OrderType,
    price: Option<f64>,
    trigger: Option<f64>,
) -> OrderRequest {
    OrderRequest { order_type, price, trigger_price: trigger, qty: 2.0, ..Default::default() }
}

/// A stop-limit's and a take-profit's modify moves the LIMIT, so the note names it (the trigger rides
/// beside it); a limit's and a stop's are the bytes their lines always were. The note carries the figures (a price
/// it leaves out is `Unset`, written `-`) and renders back to those words.
#[test]
fn the_note_names_the_price_the_modify_moved() {
    use NoteCoreFigure::{Set, Unset};
    let mode = vike_venues::venue_modify_mode::NoteVenuesModifyMode::CancelThenNewLimit;
    let root = OrderClientId::from("R1");
    let cases = [
        (
            body(Limit, Some(101.5), None),
            NoteCoreOrderId::ModifyBegunLimit,
            [Set { value: 101.5 }, Unset],
            "price 101.5, qty 2",
        ),
        (
            body(Stop, None, Some(90_000.0)),
            NoteCoreOrderId::ModifyBegunTrigger,
            [Set { value: 90_000.0 }, Unset],
            "trigger 90000, qty 2",
        ),
        (
            body(StopLimit, Some(94.5), Some(95.0)),
            NoteCoreOrderId::ModifyBegunStopLimit,
            [Set { value: 94.5 }, Set { value: 95.0 }],
            "limit 94.5, trigger 95, qty 2",
        ),
        (
            body(TakeProfit, Some(105.5), Some(105.0)),
            NoteCoreOrderId::ModifyBegunStopLimit,
            [Set { value: 105.5 }, Set { value: 105.0 }],
            "limit 105.5, trigger 105, qty 2",
        ),
        (
            body(TakeProfit, None, Some(105.0)),
            NoteCoreOrderId::ModifyBegunStopLimit,
            [Unset, Set { value: 105.0 }],
            "limit -, trigger 105, qty 2",
        ),
    ];
    for (b, id, figures, want) in cases {
        let note = replacement_note(root.clone(), &b, mode);
        assert_eq!(note.id(), id, "{}", b.order_type);
        let said = match &note {
            NoteCoreOrder::ModifyBegunLimit { price, qty, .. } => ([*price, Unset], *qty),
            NoteCoreOrder::ModifyBegunTrigger { trigger, qty, .. } => ([*trigger, Unset], *qty),
            NoteCoreOrder::ModifyBegunStopLimit { limit, trigger, qty, .. } => {
                ([*limit, *trigger], *qty)
            }
            other => panic!("a begun modify's note: {other:?}"),
        };
        assert_eq!(said, (figures, 2.0), "{}", b.order_type);
        let words = format!("MODIFY R1 (new {want}): {mode}");
        assert_eq!(vike_execution::testing::said(Some(&note.error_code()), ""), words);
    }
    for kind in [StopLimit, TakeProfit] {
        assert!(
            !vike_model::modified_price_is_trigger(&kind),
            "{kind}: the line follows the model's rule"
        );
    }
}

/// A reduce-only SELL of 2 of `order_type` on deribit's `X`.
fn exit(
    order_type: vike_model::OrderType,
    price: Option<f64>,
    trigger: Option<f64>,
) -> OrderRequest {
    OrderRequest {
        venue: vike_model::Venue::Deribit,
        symbol: "X".into(),
        side: -1,
        reduce_only: true,
        ..body(order_type, price, trigger)
    }
}

/// **The ordering is the REPLACEMENT's.** A fired reduce-only stop-limit or limit-if-touched is replaced by
/// the plain limit it released (A2's `plan_replacement`: kind `limit`, the limit kept, no trigger): read
/// off the old order that would go new-first and rest two reduce-only limits at once; read off the
/// replacement it goes cancel-first. Every other replacement keeps the old kind and flag (the plan never
/// changes them), so its ordering is the old one's, exactly as before.
#[test]
fn a_released_limit_is_placed_cancel_first_and_every_other_kind_as_before() {
    let released = exit(Limit, Some(94.5), None);
    for fired in [exit(StopLimit, Some(94.5), Some(95.0)), exit(TakeProfit, Some(94.5), Some(95.0))]
    {
        assert_eq!(ModifyPlacement::of(&fired), ModifyPlacement::NewFirst, "{}", fired.order_type);
    }
    assert_eq!(
        ModifyPlacement::of(&released),
        ModifyPlacement::CancelFirst,
        "never two reduce-only limits"
    );
    for (old, want) in [
        (exit(Stop, None, Some(95.0)), ModifyPlacement::NewFirst),
        (exit(StopLimit, Some(94.5), Some(95.0)), ModifyPlacement::NewFirst),
        (exit(TakeProfit, None, Some(95.0)), ModifyPlacement::NewFirst),
        (exit(Limit, Some(94.5), None), ModifyPlacement::CancelFirst),
        (
            OrderRequest { reduce_only: false, ..exit(Stop, None, Some(95.0)) },
            ModifyPlacement::CancelFirst,
        ),
    ] {
        assert_eq!(ModifyPlacement::of(&old), want, "{}", old.order_type);
    }
}

/// **The carrier acts on the replacement it places.** A fired (`Triggered`) reduce-only stop-limit modified
/// through `begin_replace`: the first thing sent, the modify's ordering and its words follow the
/// replacement `plan_replacement` returned. Without A2's release (this branch) that is a stop-limit,
/// placed new-first; with it (from the merge of `research/ok1-paper`) it is the released limit, so the old
/// order is cancelled first and nothing new is sent yet. Each arm asserts its own shape.
#[test]
fn the_carrier_acts_on_the_replacement_it_places() {
    let mut c = core_of(
        engine_on(vike_model::Venue::Deribit, "X", RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig::default(),
    );
    let req = Box::new(exit(StopLimit, Some(94.5), Some(95.0)));
    let order_client_id = c.apply_intent(OrderIntent::Submit(req), 0).remove(0);
    for event in [
        Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 0,
        }),
        Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            venue_order_id: Some(format!("v-{order_client_id}").into()),
            timestamp: 0,
        }),
        Event::OrderTriggered(vike_model::events::OrderTriggered {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 1,
        }),
    ] {
        c.dispatch(Ingest::Event(event));
    }
    assert_eq!(
        c.hot.engine.registry[&vike_order_sessions::test_support::key(order_client_id.as_str())]
            .status,
        vike_model::OrderStatus::Triggered
    );

    let head = vike_order_sessions::test_support::key(order_client_id.as_str());
    c.begin_replace(0, head, None, Some(94.0), None, 10);

    let a = c.cold.modifies.last().expect("a modify is in flight");
    let sent = &c.hot.engine.client;
    match ModifyPlacement::of(&a.body) {
        ModifyPlacement::CancelFirst => {
            assert_eq!(
                (a.body.order_type.clone(), a.body.trigger_price),
                (Limit, None),
                "A2's shape"
            );
            let begun = NoteCoreOrder::ModifyBegunLimit {
                root: order_client_id.clone(),
                price: NoteCoreFigure::Set { value: 94.0 },
                qty: 2.0,
                mode: vike_venues::venue_modify_mode::NoteVenuesModifyMode::CancelThenNewLimit,
            };
            assert_eq!(sent.cancels, vec![order_client_id], "the old order is cancelled first");
            assert_eq!(sent.submissions.len(), 1, "and nothing new rests beside it");
            let said = crate::runtime::test_support::said_notes(
                &c,
                &[NoteCoreOrderId::ModifyBegunLimit.word()],
            );
            assert_eq!(said, [begun.error_code()], "it LOSES ITS PLACE IN THE QUEUE");
        }
        ModifyPlacement::NewFirst => {
            assert_eq!(a.body.order_type, StopLimit, "the shape before A2's release");
            assert!(sent.cancels.is_empty(), "new first: {:?}", sent.cancels);
            assert_eq!(sent.submissions.len(), 2, "the replacement is placed first");
        }
    }
}
