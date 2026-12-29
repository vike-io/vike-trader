//! **An order signs on the grid the gatewayhub LENT the exec loop, and a loop lent none refuses it** (decision 0337
//! item 4: the grid's one source is the datahub, and this bridge rounds no order on a grid of its own), over the
//! `IbkrTransportFake` and the SAME `run_execution` loop the socket backend runs.
//!
//! Feature-gated on `test-support` like `ibkr_lifecycle.rs`.
#![cfg(feature = "test-support")]

use std::time::Duration;

use vike_bridge_core::execution_drive::drain;
use vike_bridge_core::grid_cell::{GridBookLent, lender_of};
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_execution::{ExecutionClient, event_channel};
use vike_ibkr::refusals::RefusalIbkrOrder;
use vike_ibkr::run_execution_for_test_lent;
use vike_ibkr::testing::{IbkrTransportFake, ScriptedInbound};
use vike_model::events::Event;
use vike_model::{OrderRequest, SymbolProperties};
use vike_order_sessions::test_support::{key, table};

/// A venue that takes the order `order-client-id-lent` as venue id 101.
fn venue() -> IbkrTransportFake {
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script(ScriptedInbound::NextValidId(101));
    fake.script(ScriptedInbound::AccountsReady);
    fake.on_place_order(|order_id| {
        vec![ScriptedInbound::OrderStatus {
            order_id,
            order_ref: "order-client-id-lent".into(),
            status: "Submitted".into(),
        }]
    });
    fake
}

/// A buy limit of 13 at 150.033: off a 0.05 tick and a lot of 5.
fn limit() -> OrderRequest {
    let venue = vike_model::Venue::Ibkr;
    vike_bridge_core::execution_drive::limit(venue, "order-client-id-lent", "AAPL", 13.0, 150.033)
}

/// On a lent 0.05 tick and a lot of 5 the limit is written at 150.00 for 15, and its modify to 150.077 for 16 at 150.05
/// for 15 (a buy's limit goes down a tick, never up): a modify's size goes on the lot by the submit's own law.
#[test]
fn an_order_and_its_modify_sign_on_the_lent_grid() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let fake = venue();
    let (placed, modified) = (fake.place_specs(), fake.modify_specs());
    let lent = SymbolProperties { tick_size: 0.05, step_size: 5.0, ..Default::default() };
    let grids = GridBookLent::new(Some(lender_of(lent)));
    let mut handle = run_execution_for_test_lent(events, Box::new(fake), grids);
    let order = limit();
    handle.submit(&order, &table()).unwrap();
    let got = drain(|| rx.try_recv().ok(), 2, Duration::from_secs(3));
    assert!(got.iter().any(|e| matches!(e, Event::OrderAccepted(_))), "{got:?}");
    let spec = placed.lock().unwrap()[0].clone();
    assert_eq!((spec.lmt_price, spec.total_qty), (Some(150.0), 15.0), "{spec:?}");

    handle.modify(&order, &table(), Some(16.0), Some(150.077)).unwrap();
    let sent = || !modified.lock().unwrap().is_empty();
    vike_log::poll::wait_for(Duration::from_secs(3), "the modify's re-placed order", sent);
    let spec = modified.lock().unwrap()[0].clone();
    assert_eq!((spec.lmt_price, spec.total_qty), (Some(150.05), 15.0), "{spec:?}");
    handle.detach();
}

/// A loop lent no grid refuses the order `RefusalIbkrOrder::Grid`, terminally, and places nothing.
#[test]
fn a_loop_lent_no_grid_refuses_the_order_and_places_nothing() {
    vike_log::test_init();
    let (events, mut rx) = event_channel(64);
    let fake = venue();
    let placed = fake.place_calls();
    let mut handle = run_execution_for_test_lent(events, Box::new(fake), GridBookLent::new(None));
    handle.submit(&limit(), &table()).unwrap();
    let got = drain(|| rx.try_recv().ok(), 2, Duration::from_secs(3));
    let why = RefusalBridgeCoreOrder::GridNoLender { symbol: "AAPL".into() };
    let refused = RefusalIbkrOrder::Grid { why }.checked_error();
    assert!(
        got.iter().any(|e| matches!(e, Event::OrderRejected(r)
            if r.order_client_id == key("order-client-id-lent")
                && r.error.map(vike_errors::NestedError::written) == refused)),
        "{got:?}"
    );
    assert!(placed.lock().unwrap().is_empty(), "nothing was placed");
    handle.detach();
}
