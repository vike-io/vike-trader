//! A modify and a cancel through transports that refuse, lose or never answer them.

use super::*;

// ---- order modify ----------------------------------------------------------------------------------------------

/// A transport that implements only the REQUIRED methods: what a backend with no modify looks like.
struct NoModify;

impl IbkrTransport for NoModify {
    fn place_order(
        &mut self,
        _: i32,
        _: &crate::execution::order::IbkrOrderSpec,
        _: &crate::instrument::contract::IbkrContract,
    ) {
    }
    fn cancel_order(&mut self, _: i32) -> Result<(), RefusalIbkrOrder> {
        Ok(())
    }
    fn request_open_orders(&mut self) {}
    fn next_recv(&mut self, _: Duration) -> Option<IbkrInbound> {
        None
    }
}

/// A transport that locates every restored order it is asked about under `-1` (the cpapi backend's first synthetic id)
/// and cannot address it: its cancel and its modify are refused in its words, nothing sent.
struct LocatedWithoutAnAddress;

impl IbkrTransport for LocatedWithoutAnAddress {
    fn place_order(
        &mut self,
        _: i32,
        _: &crate::execution::order::IbkrOrderSpec,
        _: &crate::instrument::contract::IbkrContract,
    ) {
    }
    fn cancel_order(&mut self, order_id: i32) -> Result<(), RefusalIbkrOrder> {
        assert_eq!(order_id, -1, "the cancel goes to the order the teaching bound");
        Err(RefusalIbkrOrder::CpapiCancelNotSent { words: "no gateway id".to_string() })
    }
    fn request_open_orders(&mut self) {}
    fn next_recv(&mut self, _: Duration) -> Option<IbkrInbound> {
        None
    }
    fn locate_restored(&mut self, order_client_ids: &[String]) -> Vec<(i32, String)> {
        order_client_ids.iter().map(|order_client_id| (-1, order_client_id.clone())).collect()
    }
}

/// **A restored order the host taught is bound by what the transport locates, and a cancel the transport refuses is
/// an `OrderCancelRejected` in its words** (non-terminal: the order may still rest), never a silent no-op and never an
/// `OrderCanceled`. Run synchronously: the loop ends at the `Shutdown` queued after the cancel.
#[test]
fn a_restored_order_is_bound_by_the_teaching_and_a_refused_cancel_says_why() {
    use std::sync::mpsc::channel;
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(16);
    let taught = Taught::default();
    taught.teach(&[RestoredOrder::new(key("order-client-id-r"), "AAPL")], &table());
    let (command_tx, command_rx) = channel();
    command_tx.send(cancel_of("order-client-id-r")).unwrap();
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    run_loop(
        command_rx,
        events,
        Box::new(LocatedWithoutAnAddress),
        taught,
        Duration::from_secs(30),
        Duration::from_millis(100),
    );
    let mut got = Vec::new();
    while let Ok(i) = rx.try_recv() {
        if let Ingest::Event(event) = i {
            got.push(event);
        }
    }
    let not_sent = RefusalIbkrOrder::CpapiCancelNotSent { words: "no gateway id".to_string() };
    assert!(
        matches!(got.as_slice(), [Event::OrderCancelRejected(r)]
            if r.order_client_id == vike_order_sessions::test_support::key("order-client-id-r")
                && r.error.map(vike_errors::NestedError::written) == not_sent.checked_error()),
        "NOT sent, in the transport's words: {got:?}"
    );
}

/// A transport whose cancel of every order is of OUTCOME UNKNOWN (a reply lost after the write).
struct CancelOutcomeUnknown;

impl IbkrTransport for CancelOutcomeUnknown {
    fn place_order(
        &mut self,
        _: i32,
        _: &crate::execution::order::IbkrOrderSpec,
        _: &crate::instrument::contract::IbkrContract,
    ) {
    }
    fn cancel_order(&mut self, _: i32) -> Result<(), RefusalIbkrOrder> {
        Err(RefusalIbkrOrder::CpapiCancelUnknown {
            key: "-1".to_string(),
            words: "no reply".to_string(),
        })
    }
    fn request_open_orders(&mut self) {}
    fn next_recv(&mut self, _: Duration) -> Option<IbkrInbound> {
        None
    }
    fn locate_restored(&mut self, order_client_ids: &[String]) -> Vec<(i32, String)> {
        order_client_ids.iter().map(|order_client_id| (-1, order_client_id.clone())).collect()
    }
}

/// **A cancel of OUTCOME UNKNOWN is never a refusal** (IB-3, decision 0303): the shared answer, a non-terminal
/// `OrderCancelRejected` that says the venue may have cancelled the order (`order.outcome_unknown`), and no end.
#[test]
fn a_cancel_of_unknown_outcome_is_answered_unknown_never_refused() {
    use std::sync::mpsc::channel;
    use vike_execution::{Ingest, event_channel};

    let (events, mut rx) = event_channel(16);
    let taught = Taught::default();
    taught.teach(&[RestoredOrder::new(key("order-client-id-r"), "AAPL")], &table());
    let (command_tx, command_rx) = channel();
    command_tx.send(cancel_of("order-client-id-r")).unwrap();
    command_tx.send(ExecutionClientActorCommand::Shutdown).unwrap();
    run_loop(
        command_rx,
        events,
        Box::new(CancelOutcomeUnknown),
        taught,
        Duration::from_secs(30),
        Duration::from_millis(100),
    );
    let mut got = Vec::new();
    while let Ok(i) = rx.try_recv() {
        if let Ingest::Event(event) = i {
            got.push(event);
        }
    }
    let unknown = RefusalIbkrOrder::CpapiCancelUnknown {
        key: "-1".to_string(),
        words: "no reply".to_string(),
    };
    assert!(
        matches!(got.as_slice(), [Event::OrderCancelRejected(r)]
            if r.order_client_id == vike_order_sessions::test_support::key("order-client-id-r")
                && r.error.map(vike_errors::NestedError::written) == unknown.checked_error()),
        "outcome unknown: {got:?}"
    );
}

/// A backend that cannot modify REFUSES, in words. The trait default used to be a silent no-op, which is exactly
/// how a modify came to be accepted by the control door and then do nothing.
#[test]
fn a_transport_without_a_modify_refuses_in_words() {
    let spec = crate::execution::order::IbkrOrderSpec {
        action: crate::execution::order::IbkrSide::Buy,
        total_qty: 1.0,
        order_type: "LMT",
        lmt_price: Some(1.0),
        aux_price: None,
        tif: crate::execution::order::IbkrTif::Gtc,
        order_ref: "c".into(),
        display_size: None,
        lmt_price_offset: None,
        activation: None,
        ..Default::default()
    };
    let contract = crate::instrument::contract::parse_simplified("AAPL.SMART.USD").unwrap();
    let out = NoModify.modify_order(101, &spec, &contract);
    assert!(
        matches!(&out, ModifyOutcome::Refused(why, vike_model::RefusalOrderId::VenueCapability)
            if why.to_string().contains("no way to modify")),
        "got {out:?}"
    );
}

/// The loop's upkeep reports a modify TWS never echoed, once, after the bound; before it nothing goes out.
#[test]
fn a_modify_no_echo_answers_is_reported_unconfirmed_by_the_upkeep() {
    use vike_execution::{Ingest, event_channel};
    let (events, mut rx) = event_channel(16);
    let mut m = mapper_with_buffered_execution();
    let mut t = IbkrTransportFake::new();
    assert!(
        m.note_modify(
            &"order-client-id-A".into(),
            PendingModify::new(101, (10.0, Some(1.0)), (10.0, Some(2.0)), false)
        )
        .is_none()
    );
    sweep_tick(&mut m, &mut t, &events, 0, GRACE, 500);
    sweep_tick(&mut m, &mut t, &events, MODIFY_CONFIRM_WAIT_MS - 1, GRACE, 500);
    assert!(
        !matches!(rx.try_recv(), Ok(Ingest::Event(Event::OrderModifyRejected(_)))),
        "inside the bound nothing is reported"
    );
    sweep_tick(&mut m, &mut t, &events, MODIFY_CONFIRM_WAIT_MS, GRACE, 500);
    let mut rejected = 0;
    while let Ok(i) = rx.try_recv() {
        if let Ingest::Event(Event::OrderModifyRejected(r)) = i {
            assert_eq!(r.order_client_id, key("order-client-id-A"));
            rejected += 1;
        }
    }
    assert_eq!(rejected, 1);
    sweep_tick(&mut m, &mut t, &events, 3 * MODIFY_CONFIRM_WAIT_MS, GRACE, 500);
    assert!(
        !matches!(rx.try_recv(), Ok(Ingest::Event(Event::OrderModifyRejected(_)))),
        "reported once"
    );
}
