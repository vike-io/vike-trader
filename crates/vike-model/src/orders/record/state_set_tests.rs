use super::*;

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

/// PIN: `is_live()` is NOT `!is_terminal()` — they disagree on exactly `Liquidated`, BY DESIGN
/// (`Liquidated` is a live perp force-close excluded from `is_terminal`, yet never worth a
/// cancel/modify). Do not "simplify" one into the other.
#[test]
fn is_live_is_not_the_negation_of_is_terminal_they_disagree_on_liquidated() {
    assert!(
        !OrderStatus::Liquidated.is_terminal(),
        "Liquidated is non-terminal BY DESIGN (perp force-close is a live state)"
    );
    assert!(
        !OrderStatus::Liquidated.is_live(),
        "Liquidated is NOT live for the cancel-send gate — never worth canceling/modifying"
    );
    for s in ALL {
        let expected = !s.is_terminal() && *s != OrderStatus::Liquidated;
        assert_eq!(
            s.is_live(),
            expected,
            "{}: is_live must equal !is_terminal for every status EXCEPT Liquidated",
            s.as_str()
        );
    }
}

/// PIN: both sets in absolute terms, one row per status. `is_live` is spelled through `is_terminal`,
/// so the relation above cannot see a status move into or out of `is_terminal`; this table can, and
/// its `match` is exhaustive, so a new status does not compile here until it is placed.
#[test]
fn is_terminal_and_is_live_per_status() {
    for s in ALL {
        let (terminal, live) = match s {
            S::Filled | S::Canceled | S::Rejected | S::Denied | S::Expired => (true, false),
            S::Liquidated => (false, false),
            S::Initialized
            | S::Submitted
            | S::Accepted
            | S::Triggered
            | S::PartiallyFilled
            | S::PendingCancel
            | S::Emulated
            | S::Released => (false, true),
        };
        assert_eq!((s.is_terminal(), s.is_live()), (terminal, live), "{}", s.as_str());
    }
}

/// PIN: the cancel-SEND gate (`is_live`) and the FSM's `OrderCanceled` allowed-from set
/// (`can_receive_cancel`) answer DIFFERENT questions and are intentionally different sets:
/// INITIALIZED/SUBMITTED/EMULATED/RELEASED are live (a cancel may be worth sending) yet may NOT
/// receive `OrderCanceled` — the documented gap being a venue-honored cancel of a SUBMITTED
/// order (OrderCanceled → OrderTransitionError → dropped, masked by in-order WS delivery).
/// This test fails if the two sets are ever merged.
#[test]
fn cancel_send_gate_and_can_receive_cancel_are_distinct_sets() {
    // The FSM allowed-from set, exactly.
    assert_eq!(
        OrderStatus::CAN_RECEIVE_CANCEL,
        &[S::Accepted, S::Triggered, S::PartiallyFilled, S::PendingCancel],
        "OrderCanceled allowed-from set must not change in a naming-only refactor"
    );
    // Strictly narrower than the send gate: everything cancelable is live…
    for s in OrderStatus::CAN_RECEIVE_CANCEL {
        // The method's POSITIVE direction: every member of its own set must answer true, so a
        // body mutated to `false` cannot pass by satisfying only the negative assertions below.
        assert!(
            s.can_receive_cancel(),
            "{}: can_receive_cancel must return true for every status in CAN_RECEIVE_CANCEL",
            s.as_str()
        );
        assert!(s.is_live(), "{}: can_receive_cancel ⊆ is_live", s.as_str());
    }
    // …but NOT vice versa — the designed divergence, per status.
    for s in [S::Initialized, S::Submitted, S::Emulated, S::Released] {
        assert!(s.is_live(), "{}: live (cancel worth sending)", s.as_str());
        assert!(
            !s.can_receive_cancel(),
            "{}: yet may NOT receive OrderCanceled (the sets must stay distinct)",
            s.as_str()
        );
    }
}

/// The modifiable set, exactly — {ACCEPTED, TRIGGERED, PARTIALLY_FILLED}; a naming-only
/// refactor must not change membership.
#[test]
fn modifiable_set_membership_is_pinned() {
    assert_eq!(OrderStatus::MODIFIABLE, &[S::Accepted, S::Triggered, S::PartiallyFilled]);
    for s in ALL {
        assert_eq!(s.is_modifiable(), OrderStatus::MODIFIABLE.contains(s), "{}", s.as_str());
    }
}

fn status_report(
    order_client_id: Option<&str>,
    status: OrderStatus,
    venue_order_id: &str,
) -> OrderStatusReport {
    OrderStatusReport {
        venue: crate::Venue::Binance,
        symbol: "BTCUSDT".into(),
        venue_order_id: venue_order_id.into(),
        order_client_id: order_client_id.map(crate::test_support::key),
        side: -1,
        order_type: OrderType::Limit,
        qty: 2.0,
        filled_qty: 0.5,
        average_price: 100.0,
        status,
        timestamp: 5,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    }
}

/// PIN: `OrderRecord::from_status_report` is the ONE report -> order construction behind
/// `Engine::reregister_orders`; every field it fills is asserted here, so a change to
/// how an adopted order looks fails loudly.
#[test]
fn from_status_report_rebuilds_the_adopted_order_field_by_field() {
    let o = OrderRecord::from_status_report(&status_report(Some("c1"), S::PartiallyFilled, "v7"))
        .expect("a report with an order client id builds an order");
    assert_eq!(o.request.order_client_id, crate::test_support::key("c1"));
    assert_eq!(o.request.venue, crate::Venue::Binance);
    assert_eq!(o.request.symbol, "BTCUSDT");
    assert_eq!(o.request.side, -1);
    assert_eq!(o.request.qty, 2.0);
    assert_eq!(o.request.order_type, OrderType::Limit);
    assert_eq!(o.request.price, None, "a report that states no price rebuilds none");
    assert_eq!(
        (o.request.trigger_price, o.request.trail, o.request.trail_percent),
        (None, None, None)
    );
    assert_eq!(o.status, S::PartiallyFilled);
    assert_eq!(o.venue_order_id.as_ref().map(|v| v.as_str()), Some("v7"));
    assert_eq!(o.filled_qty, 0.5);
    assert_eq!(o.average_fill_price, 100.0);
    assert_eq!(o.created_ms, None, "adopted: never swept by the stuck-order watchdog");
}

#[test]
fn from_status_report_edge_cases_no_order_client_id_empty_venue_id() {
    assert_eq!(OrderRecord::from_status_report(&status_report(None, S::Accepted, "v7")), None);
    let o = OrderRecord::from_status_report(&status_report(Some("c1"), S::Triggered, "")).unwrap();
    assert_eq!(o.status, S::Triggered, "the report's status is taken as the parser mapped it");
    assert_eq!(o.venue_order_id, None, "an empty venue id is None, not Some(\"\")");
}

/// An adopted order keeps the report's order type as the venue parser mapped it: a kind with no
/// twin among ours stays `Unrecognized` with the parser's text, a recognised one is its variant.
#[test]
fn from_status_report_keeps_the_venue_order_type_text() {
    let mut r = status_report(Some("c1"), S::Accepted, "v1");
    r.order_type = OrderType::Unrecognized("trailing_stop_market".into());
    let o = OrderRecord::from_status_report(&r)
        .expect("a report with an order client id builds an order");
    assert_eq!(o.request.order_type, OrderType::Unrecognized("trailing_stop_market".into()));
    assert_eq!(o.request.order_type.as_str(), "trailing_stop_market");
    r.order_type = OrderType::Stop;
    assert_eq!(OrderRecord::from_status_report(&r).unwrap().request.order_type, OrderType::Stop);
}

/// The terms a report STATES ride onto the rebuilt request, each in its own slot (a stop-limit's limit and
/// trigger, a trailing order's distance in price or in percent); a non-finite one is dropped, never kept.
#[test]
fn from_status_report_keeps_the_terms_the_report_states() {
    let mut r = status_report(Some("c1"), S::Accepted, "v1");
    r.order_type = OrderType::StopLimit;
    r.price = Some(99.5);
    r.trigger_price = Some(100.0);
    let o = OrderRecord::from_status_report(&r).unwrap();
    assert_eq!((o.request.price, o.request.trigger_price), (Some(99.5), Some(100.0)));
    assert_eq!((o.request.trail, o.request.trail_percent), (None, None));

    r.order_type = OrderType::Trailing;
    r.price = None;
    r.trigger_price = Some(f64::NAN);
    r.trail = Some(2.5);
    r.trail_percent = Some(f64::INFINITY);
    let o = OrderRecord::from_status_report(&r).unwrap();
    assert_eq!((o.request.price, o.request.trigger_price), (None, None), "NaN is dropped");
    assert_eq!((o.request.trail, o.request.trail_percent), (Some(2.5), None), "infinity too");
    assert!(o.lifetime_unknown, "a report still carries no lifetime");
}
