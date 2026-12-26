use super::*;
use crate::events::OrderAccepted;
use crate::test_support::key;

const ALL: &[OrderStatus] = &[
    S::Initialized,
    S::Submitted,
    S::Accepted,
    S::Triggered,
    S::PartiallyFilled,
    S::Filled,
    S::Canceled,
    S::Rejected,
    S::Denied,
    S::Expired,
    S::PendingCancel,
    S::Liquidated,
    S::Emulated,
    S::Released,
];

/// A paper book's typed `Submitted` / `Accepted` (`take_book_step`) moves an order exactly as the book's
/// `OrderSubmitted` / `OrderAccepted` (which names no venue order id) does through `apply`, from every status: the
/// same refusals, the same record after.
#[test]
fn a_typed_book_step_is_the_events_transition_from_every_status() {
    let request = OrderRequest {
        order_client_id: key("ord-7"),
        symbol: "BTCUSDT".into(),
        qty: 1.0,
        timestamp: 5,
        ..OrderRequest::default()
    };
    for &status in ALL {
        let mut base = OrderRecord::new(request.clone());
        base.status = status;
        let events = [
            (
                LifecycleStep::Submitted,
                Event::OrderSubmitted(OrderSubmitted {
                    order_client_id: key("ord-7"),
                    timestamp: 5,
                }),
            ),
            (
                LifecycleStep::Accepted,
                Event::OrderAccepted(OrderAccepted {
                    order_client_id: key("ord-7"),
                    venue_order_id: None,
                    timestamp: 5,
                }),
            ),
        ];
        for (step, event) in events {
            assert_eq!(LifecycleStep::of(&event), Some(step));
            let (mut by_event, mut by_step) = (base.clone(), base.clone());
            let a = by_event.apply(&event);
            let b = by_step.take_book_step(step);
            assert_eq!(a.is_ok(), b.is_ok(), "{status:?} + {step:?}");
            assert_eq!(base.can_take(step), a.is_ok(), "{status:?} + {step:?}");
            assert_eq!(by_event, by_step, "{status:?} + {step:?}: the record after");
            assert_eq!(by_step.venue_order_id, None, "{status:?} + {step:?}: no venue order id");
        }
    }
}

/// A paper book's typed fill wrap (`take_book_fill`) moves a plain order exactly as its `OrderFilled` /
/// `OrderPartiallyFilled` does through `apply_valued`, from every status and on an inverse contract too: the same
/// refusals, the same quantity and running VWAP, the same record after; a combo's wrap is the event's alone.
#[test]
fn a_typed_fill_wrap_is_the_wraps_transition_from_every_status() {
    use crate::events::{FillEvent, OrderFilled, OrderPartiallyFilled};
    let request = OrderRequest {
        order_client_id: key("ord-9"),
        symbol: "BTCUSD".into(),
        qty: 3.0,
        ..OrderRequest::default()
    };
    let fill = FillEvent {
        order_client_id: key("ord-9"),
        ..crate::test_support::reports::fill_event(1, 1.25, 101.5, 5, 0.1)
    };
    for value in [ContractValue::default(), ContractValue::inverse(100.0)] {
        for &status in ALL {
            let mut base = OrderRecord::new(request.clone());
            base.status = status;
            base.filled_qty = 0.5;
            base.average_fill_price = 99.0;
            let wraps = [
                (
                    LifecycleStep::Filled,
                    Event::OrderFilled(OrderFilled {
                        order_client_id: key("ord-9"),
                        fill: fill.clone(),
                        timestamp: 5,
                    }),
                ),
                (
                    LifecycleStep::PartiallyFilled,
                    Event::OrderPartiallyFilled(OrderPartiallyFilled {
                        order_client_id: key("ord-9"),
                        fill: fill.clone(),
                        timestamp: 5,
                    }),
                ),
            ];
            for (step, event) in wraps {
                let (mut by_event, mut by_step) = (base.clone(), base.clone());
                let a = by_event.apply_valued(&event, value);
                let b = by_step.take_book_fill(step, fill.last_qty, fill.last_price, value);
                assert_eq!(a.is_ok(), b.is_ok(), "{status:?} + {step:?}");
                assert_eq!(by_event, by_step, "{status:?} + {step:?}: the record after");
            }
        }
    }
    let leg = crate::OrderComboLeg { symbol: "BTCUSD".into(), ratio: 1, limit: None };
    let mut combo = OrderRecord::new(OrderRequest { combo_legs: vec![leg], ..request });
    combo.status = S::Accepted;
    assert!(
        combo.take_book_fill(LifecycleStep::Filled, 1.0, 1.0, ContractValue::default()).is_err()
    );
}

/// Every other step is refused by the typed door, whatever the status: no typed answer carries one.
#[test]
fn the_typed_door_takes_no_other_step() {
    let mut record = OrderRecord::new(OrderRequest::default());
    record.status = S::Accepted;
    for step in [
        LifecycleStep::Rejected,
        LifecycleStep::Denied,
        LifecycleStep::Triggered,
        LifecycleStep::PartiallyFilled,
        LifecycleStep::Filled,
        LifecycleStep::Canceled,
        LifecycleStep::Expired,
        LifecycleStep::Liquidated,
    ] {
        assert!(record.take_book_step(step).is_err(), "{step:?}");
        assert_eq!(record.status, S::Accepted, "{step:?}: nothing moved");
    }
}
