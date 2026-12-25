//! The order kinds and attributes refused before any transport, and the venue's own answers to a fresh order.

use super::*;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_model::RefusalOrderTerms;
use vike_model::events::CancelCause;

/// **A kind this bridge builds no IB order for is refused through the real loop, never sent as MARKET**: a word
/// outside the six (the core's preflight refuses it first; this is the net behind it) answers `OrderSubmitted` then a
/// terminal `OrderRejected` naming the kind, and nothing reaches the transport. A `take_profit`, refused the same way
/// until wave 2 of the new order kinds, is now placed: as IB's `LIT` (its limit `lmtPrice`, its trigger `auxPrice`).
#[test]
fn an_unknown_kind_is_refused_by_name_and_a_take_profit_is_placed_as_an_if_touched_order() {
    use vike_execution::{ExecutionClient, event_channel};
    vike_log::test_init();
    let (events, mut rx) = event_channel(16);
    let mut fake = IbkrTransportFake::new();
    fake.script(crate::testing::ScriptedInbound::NextValidId(101));
    fake.script(crate::testing::ScriptedInbound::AccountsReady);
    let specs = fake.place_specs();
    let mut handle = crate::run_execution_for_test(events, Box::new(fake));
    let lit = OrderRequest {
        order_type: OrderType::TakeProfit,
        trigger_price: Some(210.0),
        ..vike_bridge_core::execution_drive::limit(
            vike_model::Venue::Ibkr,
            "tp-1",
            "AAPL",
            1.0,
            211.0,
        )
    };
    handle
        .submit(
            &OrderRequest {
                order_client_id: key("trail-1"),
                order_type: OrderType::Unrecognized("trail".into()),
                ..lit.clone()
            },
            &table(),
        )
        .unwrap();
    let evs =
        vike_bridge_core::execution_drive::drain(|| rx.try_recv().ok(), 2, Duration::from_secs(2));
    assert!(matches!(evs.first(), Some(Event::OrderSubmitted(_))), "{evs:?}");
    match evs.get(1) {
        Some(Event::OrderRejected(r)) => {
            assert_eq!(r.order_client_id, key("trail-1"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalIbkrOrder::KindNotBuilt { kind: "trail".into() }.checked_error(),
                "a capability, naming the kind: {r:?}"
            );
        }
        other => panic!("expected the refusal, got {other:?} in {evs:?}"),
    }
    assert!(specs.lock().unwrap().is_empty(), "nothing was placed");

    handle.submit(&lit, &table()).unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || specs.lock().unwrap().len() == 1),
        "the take-profit is placed"
    );
    let spec = specs.lock().unwrap()[0].clone();
    assert_eq!(
        (spec.order_type, spec.lmt_price, spec.aux_price),
        ("LIT", Some(211.0), Some(210.0))
    );
    handle.detach();
}

/// **The doors' order-terms rule holds in the bridge too** (`vike_model::order_terms_refusal`): a stop-limit with no
/// trigger, sent by a caller with no door in front, is refused by name before anything is sent, where it would have gone
/// out as an `STP LMT` with no `auxPrice`. A stop-limit with both prices is placed.
#[test]
fn a_stop_limit_with_no_trigger_is_refused_by_name_and_reaches_no_transport() {
    use vike_execution::{ExecutionClient, event_channel};
    vike_log::test_init();
    let (events, mut rx) = event_channel(16);
    let mut fake = IbkrTransportFake::new();
    fake.script(crate::testing::ScriptedInbound::NextValidId(101));
    fake.script(crate::testing::ScriptedInbound::AccountsReady);
    let specs = fake.place_specs();
    let mut handle = crate::run_execution_for_test(events, Box::new(fake));
    let stop_limit = OrderRequest {
        order_type: OrderType::StopLimit,
        ..vike_bridge_core::execution_drive::limit(
            vike_model::Venue::Ibkr,
            "sl-bare",
            "AAPL",
            1.0,
            211.0,
        )
    };
    handle.submit(&stop_limit, &table()).unwrap();
    let evs =
        vike_bridge_core::execution_drive::drain(|| rx.try_recv().ok(), 2, Duration::from_secs(2));
    match evs.get(1) {
        Some(Event::OrderRejected(r)) => {
            assert_eq!(r.order_client_id, key("sl-bare"));
            let why = RefusalOrderTerms::TriggerPriceNeeded { order_type: OrderType::StopLimit };
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalIbkrOrder::OrderTerms { why }.checked_error(),
                "NOT sent: {r:?}"
            );
        }
        other => panic!("expected the refusal, got {other:?} in {evs:?}"),
    }
    assert!(specs.lock().unwrap().is_empty(), "nothing was placed");

    handle
        .submit(
            &OrderRequest {
                order_client_id: key("sl-full"),
                trigger_price: Some(210.0),
                ..stop_limit
            },
            &table(),
        )
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || specs.lock().unwrap().len() == 1),
        "a stop-limit with both prices is placed"
    );
    assert_eq!(specs.lock().unwrap()[0].order_type, "STP LMT");
    handle.detach();
}

/// **A lifetime IB has no order for is refused as a capability** (`deny_unsupported_time_in_force`'s id kept): a post-only
/// limit reaches no transport, where every other refusal of the submit's own checks is NOT SENT.
#[test]
fn a_post_only_limit_is_refused_as_a_capability_and_reaches_no_transport() {
    use vike_execution::{ExecutionClient, event_channel};
    vike_log::test_init();
    let (events, mut rx) = event_channel(16);
    let mut fake = IbkrTransportFake::new();
    fake.script(crate::testing::ScriptedInbound::NextValidId(101));
    fake.script(crate::testing::ScriptedInbound::AccountsReady);
    let specs = fake.place_specs();
    let mut handle = crate::run_execution_for_test(events, Box::new(fake));
    handle
        .submit(
            &OrderRequest {
                time_in_force: vike_model::TimeInForce::PostOnly,
                ..vike_bridge_core::execution_drive::limit(
                    vike_model::Venue::Ibkr,
                    "post-only",
                    "AAPL",
                    1.0,
                    211.0,
                )
            },
            &table(),
        )
        .unwrap();
    let evs =
        vike_bridge_core::execution_drive::drain(|| rx.try_recv().ok(), 2, Duration::from_secs(2));
    let unsupported = vike_venues::refusals::RefusalVenuesOrder::TimeInForceUnsupported {
        tif: format!("{:?}", vike_model::TimeInForce::PostOnly),
        venue: vike_model::Venue::Ibkr.word().into(),
    };
    match evs.get(1) {
        Some(Event::OrderRejected(r)) => assert_eq!(
            r.error.map(vike_errors::NestedError::written),
            unsupported.checked_error(),
            "a capability: {r:?}"
        ),
        other => panic!("expected the refusal, got {other:?} in {evs:?}"),
    }
    assert!(specs.lock().unwrap().is_empty(), "nothing was placed");
    handle.detach();
}

/// **The doors' attribute and adjustment rules hold in the bridge too** (`vike_model::attributes_refusal`,
/// `vike_model::stop_adjust_refusal`): an all-or-none `ioc` limit and a sell stop whose adjustment level sits below its stop
/// are refused by name with nothing sent; an all-or-none GTC limit is placed with `allOrNone`.
#[test]
fn an_attribute_or_an_adjustment_its_order_cannot_carry_is_refused_and_reaches_no_transport() {
    use vike_execution::{ExecutionClient, event_channel};
    use vike_model::{OrderAttributes, OrderStopAdjust, OrderStopAdjustTo, TimeInForce};
    vike_log::test_init();
    let (events, mut rx) = event_channel(16);
    let mut fake = IbkrTransportFake::new();
    fake.script(crate::testing::ScriptedInbound::NextValidId(101));
    fake.script(crate::testing::ScriptedInbound::AccountsReady);
    let specs = fake.place_specs();
    let mut handle = crate::run_execution_for_test(events, Box::new(fake));
    let aon = OrderRequest {
        attributes: Some(OrderAttributes { all_or_none: true, ..Default::default() }),
        ..vike_bridge_core::execution_drive::limit(
            vike_model::Venue::Ibkr,
            "aon-ioc",
            "AAPL",
            1.0,
            150.0,
        )
    };
    let low_adjust = OrderRequest {
        order_client_id: key("adj-low"),
        order_type: OrderType::Stop,
        side: -1,
        price: None,
        trigger_price: Some(180.0),
        attributes: None,
        adjust: Some(OrderStopAdjust { at: 170.0, to: OrderStopAdjustTo::Stop { stop: 165.0 } }),
        ..aon.clone()
    };
    handle
        .submit(&OrderRequest { time_in_force: TimeInForce::Ioc, ..aon.clone() }, &table())
        .unwrap();
    handle.submit(&low_adjust, &table()).unwrap();
    let evs =
        vike_bridge_core::execution_drive::drain(|| rx.try_recv().ok(), 4, Duration::from_secs(2));
    let refused: Vec<_> = evs
        .iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) => {
                Some((r.order_client_id, r.error.map(vike_errors::NestedError::written)))
            }
            _ => None,
        })
        .collect();
    let terms = |why| RefusalIbkrOrder::OrderTerms { why }.checked_error();
    assert_eq!(
        refused,
        [
            (key("aon-ioc"), terms(RefusalOrderTerms::AllOrNoneAtOnce { tif: TimeInForce::Ioc })),
            (
                key("adj-low"),
                terms(RefusalOrderTerms::AdjustLevelUnprotected { at: 170.0, stop: 180.0 })
            ),
        ],
        "each NOT sent, by name: {evs:?}"
    );
    assert!(specs.lock().unwrap().is_empty(), "nothing was placed");

    handle.submit(&OrderRequest { order_client_id: key("aon-gtc"), ..aon }, &table()).unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || specs.lock().unwrap().len() == 1),
        "an all-or-none GTC limit is placed"
    );
    let spec = specs.lock().unwrap()[0].clone();
    assert_eq!((spec.order_type, spec.all_or_none), ("LMT", true));
    handle.detach();
}

/// **The trailing kinds go through the real loop** (wave 3, as the paper gateway answered them on 2026-11-09): a trailing
/// order with no trail is refused by the doors' order-terms rule before anything is sent; a `trailing_limit` (IB wants its
/// starting stop) and a `trailing` with an activation (IB held its price condition unanswered) are refused by name, nothing
/// sent; a plain `trailing` is placed as IB's `TRAIL`, the trail as `auxPrice`, no `lmtPrice`, no activation.
#[test]
fn a_trailing_order_is_placed_as_trail_and_a_trailing_limit_or_an_activation_is_refused() {
    use vike_execution::{ExecutionClient, event_channel};
    vike_log::test_init();
    let (events, mut rx) = event_channel(16);
    let mut fake = IbkrTransportFake::new();
    fake.script(crate::testing::ScriptedInbound::NextValidId(101));
    fake.script(crate::testing::ScriptedInbound::AccountsReady);
    let specs = fake.place_specs();
    let mut handle = crate::run_execution_for_test(events, Box::new(fake));
    let trailing = OrderRequest {
        order_type: OrderType::TrailingLimit,
        price: None,
        trigger_price: Some(230.0),
        limit_offset: Some(0.5),
        side: -1,
        ..vike_bridge_core::execution_drive::limit(
            vike_model::Venue::Ibkr,
            "tl-bare",
            "AAPL",
            1.0,
            211.0,
        )
    };
    handle.submit(&trailing, &table()).unwrap();
    let evs =
        vike_bridge_core::execution_drive::drain(|| rx.try_recv().ok(), 2, Duration::from_secs(2));
    match evs.get(1) {
        Some(Event::OrderRejected(r)) => {
            assert_eq!(r.order_client_id, key("tl-bare"));
            let why = RefusalOrderTerms::TrailNeeded { order_type: OrderType::TrailingLimit };
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                RefusalIbkrOrder::OrderTerms { why }.checked_error(),
                "{r:?}"
            );
        }
        other => panic!("expected the refusal, got {other:?} in {evs:?}"),
    }
    assert!(specs.lock().unwrap().is_empty(), "nothing was placed");

    for (order_client_id, req, why) in [
        (
            "tl-full",
            OrderRequest {
                order_client_id: key("tl-full"),
                trail: Some(2.0),
                trigger_price: None,
                ..trailing.clone()
            },
            RefusalIbkrOrder::NoStartingStop { code: "TRAIL LIMIT".into() },
        ),
        (
            "tr-act",
            OrderRequest {
                order_client_id: key("tr-act"),
                order_type: OrderType::Trailing,
                trail: Some(2.0),
                limit_offset: None,
                ..trailing.clone()
            },
            RefusalIbkrOrder::TrailingActivation,
        ),
    ] {
        handle.submit(&req, &table()).unwrap();
        let evs = vike_bridge_core::execution_drive::drain(
            || rx.try_recv().ok(),
            2,
            Duration::from_secs(2),
        );
        match evs.get(1) {
            Some(Event::OrderRejected(r)) if r.order_client_id == key(order_client_id) => {
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    why.checked_error(),
                    "{r:?}"
                );
            }
            other => panic!("{order_client_id}: expected the refusal, got {other:?} in {evs:?}"),
        }
    }
    assert!(specs.lock().unwrap().is_empty(), "nothing was placed");

    handle
        .submit(
            &OrderRequest {
                order_client_id: key("tr-full"),
                order_type: OrderType::Trailing,
                trail: Some(2.0),
                trigger_price: None,
                limit_offset: None,
                ..trailing
            },
            &table(),
        )
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || specs.lock().unwrap().len() == 1),
        "a trailing order with its trail is placed"
    );
    let spec = specs.lock().unwrap()[0].clone();
    assert_eq!(
        (spec.order_type, spec.lmt_price, spec.aux_price, spec.lmt_price_offset, spec.activation),
        ("TRAIL", None, Some(2.0), None, None)
    );
    handle.detach();
}

/// **A refusal IB sends right behind its own end of a FRESH order reaches the core in IB's words** (paper #12,
/// 2026-11-09: IB accepted an all-or-none limit, ended it 0.2 ms later and sent `[201] ...` 2 ms after that; the end went
/// out bare and the words were only logged). Through the real loop: the end is held, the refusal ends the order as an
/// `OrderCanceled` carrying IB's words (the engine's FSM takes no reject after `Accepted`), and an end with no refusal
/// behind it goes out bare once the hold ran out.
#[test]
fn a_refusal_right_behind_ibs_own_end_of_a_fresh_order_reaches_the_core_in_ibs_words() {
    use crate::execution::event_mapper::REFUSAL_HOLD_MS;
    use crate::testing::ScriptedInbound;
    use vike_execution::{ExecutionClient, event_channel};
    vike_log::test_init();
    const WORDS: &str = "[201] Order rejected - reason:All-or-none orders not supported for this \
                         combination of exchange and security type.";
    let (events, mut rx) = event_channel(32);
    let mut fake = IbkrTransportFake::new();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    fake.on_place_order(|order_id| {
        let status = |word: &str| ScriptedInbound::OrderStatus {
            order_id,
            order_ref: String::new(),
            status: word.into(),
        };
        let mut ibkr = vec![status("PreSubmitted"), status("Cancelled")];
        if order_id == 101 {
            ibkr.push(ScriptedInbound::Error { code: 201, order_id, msg: WORDS.into() });
        }
        ibkr
    });
    let mut handle = crate::run_execution_for_test(events, Box::new(fake));
    let limit = |order_client_id: &str| {
        vike_bridge_core::execution_drive::limit(
            vike_model::Venue::Ibkr,
            order_client_id,
            "AAPL",
            1.0,
            150.0,
        )
    };

    handle.submit(&limit("aon"), &table()).unwrap();
    let evs =
        vike_bridge_core::execution_drive::drain(|| rx.try_recv().ok(), 3, Duration::from_secs(3));
    let ibs = RefusalBridgeCoreOrder::Said { words: WORDS.into() }.checked_error();
    assert!(
        matches!(
            evs.as_slice(),
            [Event::OrderSubmitted(_), Event::OrderAccepted(_), Event::OrderCanceled(c)]
                if c.order_client_id == key("aon") && c.cause == CancelCause::Refused
                    && c.error.map(vike_errors::NestedError::written) == ibs
        ),
        "{evs:?}"
    );

    let began = Instant::now();
    handle.submit(&limit("quiet"), &table()).unwrap();
    let evs =
        vike_bridge_core::execution_drive::drain(|| rx.try_recv().ok(), 3, Duration::from_secs(3));
    assert!(
        matches!(
            evs.as_slice(),
            [Event::OrderSubmitted(_), Event::OrderAccepted(_), Event::OrderCanceled(c)]
                if c.order_client_id == key("quiet") && c.cause == CancelCause::Venue && c.error.is_none()
        ),
        "{evs:?}"
    );
    assert!(
        began.elapsed() >= Duration::from_millis(REFUSAL_HOLD_MS as u64),
        "the bare end waited for IB's words first: {:?}",
        began.elapsed()
    );
    handle.detach();
}

/// **An order IB does not answer at all is looked for in the venue's open orders, once** (`SILENT_SUBMIT_ASK`). On paper
/// 2026-11-10 a limit-on-close placed inside the regular session drew no frame for its order id while IB held it, and the
/// core's watchdog rejects such an order at about 60 s although IB executes it at the close. Listed working, it is accepted.
#[test]
fn an_order_ibkr_does_not_answer_is_accepted_once_the_open_orders_list_it() {
    crate::testing::hold_operator_rows();
    use crate::transport::ScriptedInbound;
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(64);
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    // IB writes nothing for the order it was handed; its open orders list it, working.
    let placed: Arc<Mutex<Option<i32>>> = Arc::default();
    let seen = Arc::clone(&placed);
    fake.on_place_order(move |order_id| {
        *seen.lock().unwrap() = Some(order_id);
        Vec::new()
    });
    let listed = Arc::clone(&placed);
    fake.on_request_open_orders(move || {
        let id = *listed.lock().unwrap();
        id.map(|id| vec![ScriptedInbound::venue_order(id, "order-client-id-loc", 1.0)])
            .unwrap_or_default()
    });
    let asks = fake.open_order_requests();
    let (command_tx, command_rx) = channel();
    let transport = Box::new(fake.clone());
    let taught = Taught::default();
    let worker = std::thread::spawn(move || {
        run_loop_with(&command_rx, events, transport, taught, LoopTimes::PRODUCTION, unstepped());
    });
    let loc = OrderRequest {
        order_client_id: key("order-client-id-loc"),
        venue: vike_model::Venue::Ibkr,
        symbol: "AAPL".into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(150.0),
        time_in_force: vike_model::TimeInForce::AtClose,
        ..Default::default()
    };
    command_tx
        .send(ExecutionClientActorCommand::Submit(Box::new(loc), Instant::now(), table()))
        .unwrap();

    let mut answers = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline
        && !answers.iter().any(|e| matches!(e, Event::OrderAccepted(_) | Event::OrderRejected(_)))
    {
        match rx.try_recv() {
            Ok(Ingest::Event(e)) => answers.push(e),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    std::thread::sleep(Duration::from_secs(1)); // an answered order is asked about no more
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    worker.join().unwrap();

    assert!(placed.lock().unwrap().is_some(), "the order was written: {answers:?}");
    assert!(
        answers.iter().any(
            |e| matches!(e, Event::OrderAccepted(a) if a.order_client_id == key("order-client-id-loc"))
        ),
        "the order IB lists is accepted: {answers:?}"
    );
    assert_eq!(*asks.lock().unwrap(), 1, "one read of the open orders for the silent order");
}
