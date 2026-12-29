use super::*;
use compact_str::CompactString;
use vike_execution::RecentLine;
use vike_model::events::*;
use vike_order_sessions::test_support::key;

/// The pre-change `describe_event` body, VERBATIM but for one change. This is the oracle: it is what the GUI /
/// `vike-trader trade` event pane / live smokes were reading before the ring went lazy, so the
/// twin's rendering is only correct if it reproduces this character for character. The one change (SPEC_NO_TEXT Q4,
/// 2026-12-12): the four refusal lines lost their `({reason})`, whose error is the line's typed twin now.
fn describe_event_reference(event: &Event) -> String {
    match event {
        Event::Fill(e) => {
            format!(
                "FillEvent {} {}@{}",
                vike_order_sessions::test_support::name(e.order_client_id),
                e.last_qty,
                e.last_price
            )
        }
        Event::OrderSubmitted(e) => {
            format!("OrderSubmitted {}", vike_order_sessions::test_support::name(e.order_client_id))
        }
        Event::OrderAccepted(e) => {
            format!("OrderAccepted {}", vike_order_sessions::test_support::name(e.order_client_id))
        }
        Event::OrderRejected(e) => {
            format!("OrderRejected {}", vike_order_sessions::test_support::name(e.order_client_id))
        }
        Event::OrderDenied(e) => {
            format!("OrderDenied {}", vike_order_sessions::test_support::name(e.order_client_id))
        }
        Event::OrderTriggered(e) => {
            format!("OrderTriggered {}", vike_order_sessions::test_support::name(e.order_client_id))
        }
        Event::OrderPartiallyFilled(e) => {
            format!(
                "OrderPartiallyFilled {}",
                vike_order_sessions::test_support::name(e.order_client_id)
            )
        }
        Event::OrderFilled(e) => {
            format!("OrderFilled {}", vike_order_sessions::test_support::name(e.order_client_id))
        }
        Event::OrderCanceled(e) => {
            format!("OrderCanceled {}", vike_order_sessions::test_support::name(e.order_client_id))
        }
        Event::OrderExpired(e) => {
            format!("OrderExpired {}", vike_order_sessions::test_support::name(e.order_client_id))
        }
        Event::OrderLiquidated(e) => {
            format!(
                "OrderLiquidated {}",
                vike_order_sessions::test_support::name(e.order_client_id)
            )
        }
        Event::OrderModified(e) => {
            format!(
                "OrderModified {} qty={:?} px={:?}",
                vike_order_sessions::test_support::name(e.order_client_id),
                e.new_qty,
                e.new_price
            )
        }
        Event::OrderCancelRejected(e) => {
            format!(
                "OrderCancelRejected {}",
                vike_order_sessions::test_support::name(e.order_client_id)
            )
        }
        Event::OrderModifyRejected(e) => {
            format!(
                "OrderModifyRejected {}",
                vike_order_sessions::test_support::name(e.order_client_id)
            )
        }
        Event::PositionOpened(e) => format!("PositionOpened {}", e.symbol),
        Event::PositionChanged(e) => format!("PositionChanged {}", e.symbol),
        Event::PositionClosed(e) => format!("PositionClosed {}", e.symbol),
        Event::AccountState(e) => format!("AccountState {}", e.venue),
        Event::Funding(e) => format!("FundingEvent {} {}", e.symbol, e.amount),
        Event::PositionLiquidated(e) => format!("PositionLiquidated {} {}", e.symbol, e.qty),
        // The one line that changed (B1.22): it now names the event by its wire tag, as every other does.
        Event::CommissionCorrection(e) => {
            format!("CommissionCorrectionEvent {} {}", e.symbol, e.extra_commission)
        }
        Event::OrderResized(e) => {
            format!("OrderResized {}", vike_order_sessions::test_support::name(e.order_client_id))
        }
    }
}

fn fill() -> FillEvent {
    FillEvent {
        trade_id: "t1".into(), // a source literal — `TradeId: From<&'static str>`
        order_client_id: key("deadbeef12"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 1.5,
        last_price: 100.25,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: LiquiditySide::Maker,
        timestamp: 7,
        mark_price: None,
        position_side: PositionSide::Both,
    }
}

/// One instance of EVERY `Event` variant. A new variant makes the exhaustive `match` in
/// `vike_execution::RecentLine::of` fail to compile, and this list is where its line gets pinned.
fn every_variant() -> Vec<Event> {
    let order_client_id = || vike_model::OrderClientId::new("deadbeef12");
    vec![
        Event::Fill(fill()),
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            timestamp: 1,
        }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            venue_order_id: Some("v1".into()),
            timestamp: 1,
        }),
        // The error rides the twin, never the line.
        Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            timestamp: 1,
            error: Some(vike_errors::NestedError::new(an_error())),
        }),
        Event::OrderDenied(OrderDenied {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            timestamp: 1,
            denial: None,
            error: None,
        }),
        Event::OrderTriggered(OrderTriggered {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            timestamp: 1,
        }),
        Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            fill: fill(),
            timestamp: 1,
        }),
        Event::OrderFilled(OrderFilled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            fill: fill(),
            timestamp: 1,
        }),
        Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            timestamp: 1,
            error: None,
            cause: CancelCause::User,
            filled_qty: None,
        }),
        Event::OrderExpired(OrderExpired {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            timestamp: 1,
        }),
        Event::OrderLiquidated(OrderLiquidated {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            liquidation_price: 9.0,
            timestamp: 1,
        }),
        // both Option arms of the `{:?}` rendering
        Event::OrderModified(OrderModified {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            venue_order_id: None,
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
            timestamp: 1,
        }),
        Event::OrderModified(OrderModified {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            venue_order_id: None,
            new_qty: None,
            new_price: Some(101.5),
            new_trigger_price: None,
            timestamp: 1,
        }),
        Event::OrderCancelRejected(OrderCancelRejected {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            timestamp: 1,
            error: None,
        }),
        Event::OrderModifyRejected(OrderModifyRejected {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            timestamp: 1,
            denial: None,
            error: None,
        }),
        Event::PositionOpened(PositionOpened {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            position_side: PositionSide::Both,
            qty: 1.0,
            average_price: 100.0,
            timestamp: 1,
            mark_price: None,
        }),
        Event::PositionChanged(PositionChanged {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            position_side: PositionSide::Both,
            qty: 2.0,
            average_price: 100.0,
            realized_pnl: 0.0,
            timestamp: 1,
            mark_price: None,
        }),
        Event::PositionClosed(PositionClosed {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            position_side: PositionSide::Both,
            realized_pnl: 5.0,
            timestamp: 1,
        }),
        Event::AccountState(AccountState {
            venue: vike_model::Venue::Sim,
            balances: vec![(vike_model::Asset::USDT, 10.0)],
            timestamp: 1,
            route_key: None,
        }),
        Event::Funding(FundingEvent {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            position_side: PositionSide::Both,
            funding_rate: 0.0001,
            amount: -0.25,
            mark_price: None,
            timestamp: 1,
            route_key: None,
            currency: None,
        }),
        Event::PositionLiquidated(PositionLiquidated {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            position_side: PositionSide::Both,
            qty: 3.0,
            liquidation_price: 50.0,
            fee: 0.1,
            timestamp: 1,
            trade_id: Some("l1".into()),
            route_key: None,
            fee_currency: None,
        }),
        Event::CommissionCorrection(vike_model::events::CommissionCorrectionEvent {
            trade_id: "t1".into(),
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            venue: vike_model::Venue::Ibkr,
            symbol: "AAPL.SMART.USD".into(),
            last_price: 190.0,
            extra_commission: 1.25,
            commission_asset: vike_model::Asset::from_word("USD"),
            timestamp: 1,
        }),
        Event::OrderResized(vike_model::events::OrderResized {
            order_client_id: vike_order_sessions::test_support::key(order_client_id().as_str()),
            asked: 10.0,
            sent: 6.0,
            timestamp: 1,
        }),
    ]
}

/// A refusal's error, as a producer states one.
fn an_error() -> vike_errors::ErrorCode {
    vike_errors::ErrorCode::of(vike_errors::ErrorId(7), [vike_errors::ParamValue::Uint(3)])
}

/// `event`'s twin and its line, as `note_event` makes them.
fn twin_and_line(event: &Event) -> (RecentLine, String) {
    let twin = RecentLine::of(event, error_of(event).as_ref());
    let mut line = String::new();
    twin.write_to(&mut line, &vike_order_sessions::test_support::table());
    (twin, line)
}

/// **A line names an order exactly when its event does, and that line's twin carries the event's error and kind**:
/// every order-lifecycle line (a refusal's included), a fill's and a modify's name one, a position, account, funding or
/// commission line none; the error is the event's own, for the refusal that states one, and none for a line whose event
/// carries none; the twin's kind is the event's.
#[test]
fn a_line_that_names_an_order_has_a_twin_with_the_events_error() {
    for event in every_variant() {
        let (twin, _) = twin_and_line(&event);
        let expected = match &event {
            Event::CommissionCorrection(_) => None,
            other => other.order_client_id().copied(),
        };
        assert_eq!(twin.order_client_id(), expected, "{event:?}");
        assert_eq!(twin.kind(), Some(event.kind()), "{event:?}");
        let error = error_of(&event);
        let carried = matches!(&event, Event::OrderRejected(_)).then(an_error);
        assert_eq!(error, carried, "{event:?}");
        let kept = match &twin {
            RecentLine::Order { error, .. } => error.as_deref().map(vike_errors::KeptError::code),
            _ => None,
        };
        assert_eq!(kept, carried, "{event:?}");
    }
}

/// THE contract: the twin's line is byte-identical to the eager `format!` it replaced, for every event variant (and
/// both `Option` arms of the `OrderModified` line), and the twin holds exactly the figures its line shows.
#[test]
fn render_matches_the_reference_format() {
    for event in every_variant() {
        let want = describe_event_reference(&event);
        let (_, got) = twin_and_line(&event);
        assert_eq!(got, want, "the twin's line drifted from the reference for {event:?}");
        // Every line opens with the event's wire tag (`FillEvent` and `OrderModified` are spelled
        // in `vike_execution::RecentLineWords`, the rest come from `EventKind::wire_tag`).
        let tag = format!("{} ", event.wire_tag());
        assert!(got.starts_with(&tag), "{got:?} does not open with {tag:?}");
    }
}

/// The salvaged-event line keeps its prefix, byte-identically to the old nested `format!`, and its twin is the
/// event's own behind `Lost`, which decides nothing (no kind, no order).
#[test]
fn lost_note_keeps_the_panic_prefix() {
    for event in every_variant() {
        let want = format!("LOST(panic mid-fold) {}", describe_event_reference(&event));
        let (inner, _) = twin_and_line(&event);
        let lost = RecentLine::Lost(Box::new(inner.clone()));
        let mut got = String::new();
        lost.write_to(&mut got, &vike_order_sessions::test_support::table());
        assert_eq!(got, want);
        assert_eq!((lost.kind(), lost.order_client_id()), (None, None), "{event:?}");
    }
}

/// The figures at their edges render as the reference does: `Display` of an `f64` (shortest round-trip, `-0`, `inf`,
/// `NaN`) and `Debug` of a modify's `Option<f64>`.
#[test]
fn edge_figures_render_as_the_reference() {
    for figure in
        [0.0, -0.0, 1e-9, 1e300, f64::MAX, f64::MIN_POSITIVE, 0.1 + 0.2, f64::NAN, f64::INFINITY]
    {
        let fill = Event::Fill(FillEvent { last_qty: figure, last_price: -figure, ..fill() });
        let modify = Event::OrderModified(OrderModified {
            order_client_id: key("deadbeef12"),
            venue_order_id: None,
            new_qty: Some(figure),
            new_price: Some(-figure),
            new_trigger_price: None,
            timestamp: 1,
        });
        let funding = Event::Funding(FundingEvent {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            position_side: PositionSide::Both,
            funding_rate: 0.0,
            amount: figure,
            mark_price: None,
            timestamp: 1,
            route_key: None,
            currency: None,
        });
        for event in [fill, modify, funding] {
            assert_eq!(twin_and_line(&event).1, describe_event_reference(&event), "{event:?}");
        }
    }
}

/// The allocation claim the module doc makes: a live-shaped order client id fits `CompactString`'s inline
/// budget, so capturing a fill's line never touches the heap for the id.
#[test]
fn a_live_shaped_order_client_id_stays_inline() {
    // `<8-hex session><seq>` — the `OrderClientIdGenerator` wire form, at an absurd seq.
    let order_client_id = CompactString::new("deadbeef18446744073709551615");
    assert!(
        order_client_id.len() > 24,
        "precondition: this one is deliberately over the inline budget"
    );
    assert!(order_client_id.is_heap_allocated(), "…and therefore heap");
    // A realistic one is not.
    let real = CompactString::new("deadbeef1234567");
    assert!(
        !real.is_heap_allocated(),
        "a live order client id must stay inline (no fold-path malloc)"
    );
}
