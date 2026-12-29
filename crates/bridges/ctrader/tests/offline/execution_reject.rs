//! Scripted integration test for the venue-REJECT path (final-review Fix A): a submitted order
//! whose venue reply is an `ERROR_RES` (not an execution event) must NOT sit in `Submitted`
//! forever. `connect_and_auth_execution` against the in-process fake server, a `ExecutionClientCtrader` submits a
//! market order, the fake replies with an `ERROR_RES` carrying that order's envelope `clientMsgId`
//! (the order client id), and the actor thread correlates it and synthesizes a terminal `OrderRejected`.
//! Asserts the ingest lane saw `OrderSubmitted` then `OrderRejected` for that order client id — the
//! "no order silently vanishes" contract on the reject path (companion to `tests/offline/exec.rs`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_ctrader::transport::connection::{ConnectionConfig, connect_and_auth_execution};
use vike_execution::{ExecutionClient, event_channel};
use vike_model::events::Event;
use vike_order_sessions::test_support::{key, table};

use vike_ctrader::drain;
use vike_ctrader::test_support::{self, FakeCtrader, NoopSink, market_buy};

#[test]
fn submit_then_venue_error_res_yields_submitted_then_terminal_rejected() {
    let server = FakeCtrader::start_reject_scripted();
    let config = ConnectionConfig::for_test(server.addr(), "cid", "secret", "token");
    let (events, mut ingest) = event_channel(64);
    let handle =
        connect_and_auth_execution(config, Arc::new(NoopSink), events.clone()).expect("auth ok");
    let mut exec =
        test_support::execution_with_no_halt(handle, events, &std::env::temp_dir(), module_path!());

    exec.submit(&market_buy("c-err"), &table()).unwrap();

    // Poll the ingest lane until both events land (the venue ERROR_RES round-trips through the fake
    // server asynchronously after the NewOrder is written).
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut got: Vec<Event> = Vec::new();
    while got.len() < 2 && Instant::now() < deadline {
        got.extend(drain!(ingest));
        if got.len() < 2 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    let kinds: Vec<&str> = got
        .iter()
        .map(|e| match e {
            Event::OrderSubmitted(_) => "Submitted",
            Event::OrderRejected(_) => "Rejected",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, vec!["Submitted", "Rejected"], "got events: {got:?}");

    match &got[0] {
        Event::OrderSubmitted(s) => assert_eq!(s.order_client_id, key("c-err")),
        other => panic!("expected OrderSubmitted, got {other:?}"),
    }
    match &got[1] {
        Event::OrderRejected(r) => {
            assert_eq!(
                r.order_client_id,
                key("c-err"),
                "reject must carry the submitted order client id"
            );
            // The venue's error code/description — never a credential.
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                vike_bridge_core::refusals::RefusalBridgeCoreOrder::Said {
                    words: "NOT_ENOUGH_MONEY: insufficient funds".into()
                }
                .checked_error(),
                "the venue's refusal (order.venue_refused), in its error code: {r:?}"
            );
        }
        other => panic!("expected terminal OrderRejected, got {other:?}"),
    }

    server.assert_saw(&["NEW_ORDER_REQ"]);
}
