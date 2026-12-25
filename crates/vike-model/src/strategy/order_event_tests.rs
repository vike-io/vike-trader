use super::*;
use crate::events::{
    CancelCause, FillEvent, OrderAccepted, OrderCanceled, OrderDenied, OrderExpired, OrderFilled,
    OrderRejected, OrderSubmitted,
};
use crate::test_support::key;
use vike_errors::ErrorCode;

/// An account rule's cut (`Event::OrderResized`, sdk-17) is NO order event: the strategy hears it by its own hook
/// (`Strategy::on_order_resized`), so the lifecycle view maps it to none.
#[test]
fn an_account_rules_cut_is_no_order_event() {
    let cut = crate::events::OrderResized {
        order_client_id: key("c1"),
        asked: 10.0,
        sent: 6.0,
        timestamp: 1,
    };
    assert_eq!(OrderEvent::from_event(&Event::OrderResized(cut)), None);
}

#[test]
fn from_event_maps_the_nonfill_transitions() {
    assert_eq!(
        OrderEvent::from_event(&Event::OrderAccepted(OrderAccepted {
            order_client_id: key("c1"),
            venue_order_id: None,
            timestamp: 0,
        })),
        Some(unstamped(OrderEventKind::Accepted)),
    );
    assert_eq!(
        OrderEvent::from_event(&Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: key("c2"),
            timestamp: 0,
            error: None,
        })),
        Some(unstamped(OrderEventKind::Rejected {
            error: vike_errors::NestedError::new(ErrorCode::UNSTATED),
            cause: None
        })),
        "a record that carries no error hands on id 0",
    );
    let error = || vike_errors::NestedError::new(crate::RefusalOrder::VenueRefused.error_code());
    assert_eq!(
        OrderEvent::from_event(&Event::OrderRejected(OrderRejected {
            cause: Some(crate::events::RejectCause::PostOnlyWouldCross),
            order_client_id: key("c2"),
            timestamp: 0,
            error: Some(error()),
        })),
        Some(unstamped(OrderEventKind::Rejected {
            error: error(),
            cause: Some(crate::events::RejectCause::PostOnlyWouldCross)
        })),
        "the error and the cause ride as they came",
    );
    assert_eq!(
        OrderEvent::from_event(&Event::OrderDenied(OrderDenied {
            order_client_id: key("c3"),
            timestamp: 0,
            denial: Some(crate::RefusalOrderDenial::Halted),
            error: None,
        })),
        Some(unstamped(OrderEventKind::Denied {
            error: vike_errors::NestedError::new(crate::RefusalOrderDenial::Halted.error_code()),
            denial: crate::RefusalOrderDenial::Halted
        })),
        "a denial that carries no error hands on its own code",
    );
    assert_eq!(
        OrderEvent::from_event(&Event::OrderCanceled(OrderCanceled {
            order_client_id: key("c4"),
            timestamp: 0,
            error: None,
            cause: CancelCause::User,
            filled_qty: None,
        })),
        Some(unstamped(OrderEventKind::Canceled { cause: CancelCause::User, error: None })),
    );
    assert_eq!(
        OrderEvent::from_event(&Event::OrderExpired(OrderExpired {
            order_client_id: key("c5"),
            timestamp: 0,
        })),
        Some(unstamped(OrderEventKind::Expired)),
    );
}

/// The event [`OrderEvent::from_event`] builds: the runtime stamps both ids before delivery, and no order client id
/// rides it (B3).
fn unstamped(kind: OrderEventKind) -> OrderEvent {
    OrderEvent { order_strategy_id: None, rebalance_strategy_id: None, kind }
}

#[test]
fn from_event_ignores_fills_and_submit_echo() {
    // fills flow on_fill, not on_order_event
    let fe = FillEvent {
        trade_id: "t".into(),
        order_client_id: key("c"),
        venue: crate::Venue::Binance,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 0,
        mark_price: None,
        position_side: crate::events::PositionSide::Both,
    };
    assert_eq!(
        OrderEvent::from_event(&Event::OrderFilled(OrderFilled {
            order_client_id: key("c"),
            fill: fe.clone(),
            timestamp: 0,
        })),
        None,
    );
    assert_eq!(OrderEvent::from_event(&Event::Fill(fe)), None);
    // the local submit echo is not a venue outcome the strategy observes here
    assert_eq!(
        OrderEvent::from_event(&Event::OrderSubmitted(OrderSubmitted {
            order_client_id: key("c"),
            timestamp: 0,
        })),
        None,
    );
}

/// The two ids ride serde as plain numbers (decision 0313), a rebalance child's beside its own.
#[test]
fn order_lifecycle_round_trips_serde() {
    let lc = OrderEvent {
        order_strategy_id: crate::OrderStrategyId::new(7),
        rebalance_strategy_id: crate::OrderStrategyId::new(3),
        kind: OrderEventKind::Canceled { cause: CancelCause::User, error: None },
    };
    let json = serde_json::to_string(&lc).unwrap();
    assert!(json.contains(r#""order_strategy_id":7"#), "{json}");
    assert!(json.contains(r#""rebalance_strategy_id":3"#), "{json}");
    assert!(!json.contains("order_client_id"), "no order client id rides it (B3): {json}");
    assert_eq!(lc, serde_json::from_str::<OrderEvent>(&json).unwrap());
}

/// A cancel's cause rides the kind's serde as its word, a cause the venue named that no bridge maps too, and a word
/// this build does not know reads as `Unstated`; a refusal's error rides as its id and params.
#[test]
fn a_kinds_cause_and_error_round_trip_serde() {
    let unknown = OrderEventKind::Canceled {
        cause: CancelCause::VenueUnknown,
        error: Some(vike_errors::NestedError::new(crate::RefusalOrder::VenueRefused.error_code())),
    };
    let json = serde_json::to_string(&unknown).unwrap();
    assert!(json.contains(r#""cause":"venue_words""#), "{json}");
    assert_eq!(unknown, serde_json::from_str::<OrderEventKind>(&json).unwrap());
    let newer = r#"{"canceled":{"cause":"a_later_cause","error":null}}"#;
    assert_eq!(
        serde_json::from_str::<OrderEventKind>(newer).unwrap(),
        OrderEventKind::Canceled { cause: CancelCause::Unstated, error: None }
    );
    let rejected = OrderEventKind::ModifyRejected {
        error: vike_errors::NestedError::new(ErrorCode::UNSTATED),
    };
    let json = serde_json::to_string(&rejected).unwrap();
    assert_eq!(rejected, serde_json::from_str::<OrderEventKind>(&json).unwrap());
}

/// A refused modify is heard, and never ends the order: our gate's refusal (typed) as `ModifyDenied`,
/// any other as `ModifyRejected`. An `OrderDenied` older than its typed field is heard as `Unstated`.
#[test]
fn from_event_hears_a_refused_modify_and_an_untyped_denial() {
    use crate::RefusalOrderDenial;
    use crate::events::OrderModifyRejected;
    let rejected = |denial| {
        OrderEvent::from_event(&Event::OrderModifyRejected(OrderModifyRejected {
            order_client_id: key("m1"),
            timestamp: 0,
            denial,
            error: None,
        }))
        .map(|e| e.kind)
    };
    let denied = rejected(Some(RefusalOrderDenial::Halted)).unwrap();
    assert_eq!(
        denied,
        OrderEventKind::ModifyDenied {
            error: vike_errors::NestedError::new(RefusalOrderDenial::Halted.error_code()),
            denial: RefusalOrderDenial::Halted
        }
    );
    let venue = rejected(None).unwrap();
    assert_eq!(
        venue,
        OrderEventKind::ModifyRejected {
            error: vike_errors::NestedError::new(ErrorCode::UNSTATED)
        }
    );
    assert!(!denied.is_terminal() && !venue.is_terminal());
    let old = OrderEvent::from_event(&Event::OrderDenied(OrderDenied {
        order_client_id: key("c3"),
        timestamp: 0,
        denial: None,
        error: None,
    }))
    .unwrap();
    assert_eq!(
        old.kind,
        OrderEventKind::Denied {
            error: vike_errors::NestedError::new(RefusalOrderDenial::Unstated.error_code()),
            denial: RefusalOrderDenial::Unstated
        }
    );
    assert!(old.kind.is_terminal());
}

/// The typed denial rides the wire event only when stated, and a word this build does not know reads
/// as none: the event's bytes without one are the ones before the field.
#[test]
fn the_wire_denial_is_written_only_when_stated_and_an_unknown_word_reads_as_none() {
    crate::test_support::in_table(|| {
        use crate::RefusalOrderDenial;
        let mut e =
            OrderDenied { order_client_id: key("c"), timestamp: 1, denial: None, error: None };
        let bare = serde_json::to_string(&e).unwrap();
        assert!(!bare.contains("denial"), "{bare}");
        e.denial = Some(RefusalOrderDenial::Halted);
        let typed = serde_json::to_string(&e).unwrap();
        assert!(typed.contains(r#""denial":"order.risk.halted""#), "{typed}");
        assert_eq!(serde_json::from_str::<OrderDenied>(&typed).unwrap(), e);
        let newer = typed.replace("order.risk.halted", "order.risk.some_later_id");
        assert_eq!(serde_json::from_str::<OrderDenied>(&newer).unwrap().denial, None);
    })
}

/// The kind sets the size of every order event a strategy hears and the core moves: a cancel's cause is one byte (the
/// venue's words ride no record), so no variant is bigger than an error's 8-byte handle and a byte behind its tag
/// byte (`repr(u8)`), and the kind is `Copy` with no drop glue. F0 of 2026-12-12: the words held in the cause made
/// the kind 32 bytes, its tag a decode of the words' spare values.
#[test]
fn an_order_event_keeps_its_size() {
    assert_eq!(size_of::<CancelCause>(), 1);
    assert_eq!(size_of::<Option<vike_errors::NestedError>>(), 8);
    assert_eq!(size_of::<OrderEventKind>(), 16);
    assert_eq!(size_of::<OrderEvent>(), 32);
    assert!(!std::mem::needs_drop::<OrderEvent>());
}
