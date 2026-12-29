//! **An order signs on the grid its start is LENT** (decision 0337 item 4: the datahub's row, which the gatewayhub hands
//! a start as `AdapterRequest::grids`), and a start lent none refuses every order with nothing sent, never on a grid of
//! its own. Through the real exec client over `fake_ig` (a hand-written loopback gateway, never IG).

use std::time::{Duration, Instant};

use serde_json::json;
use vike_bridge_core::grid_cell::{GridLender, lender_of};
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_execution::{ExecutionClient, Ingest, event_channel};
use vike_ig::spawn_execution_client;
use vike_model::events::Event;
use vike_model::{OrderRequest, OrderType, SymbolProperties};
use vike_order_sessions::test_support::{key, table};

use crate::fake_ig::{self, FakeIg, Route};

const GBPUSD: &str = "CS.D.GBPUSD.MINI.IP";

/// The gateway: a login, the working-order endpoint answering one reference, its confirm, and the epic's table.
fn gateway() -> FakeIg {
    fake_ig::serve(vec![
        fake_ig::login_route(),
        Route::ok("POST /workingorders/otc", json!({ "dealReference": "DREF1" })),
        Route::ok(
            "GET /confirms/",
            json!({ "dealStatus": "ACCEPTED", "dealReference": "DREF1", "dealId": "DIAAA1" }),
        ),
        Route::ok(
            "GET /markets/CS.D.GBPUSD",
            json!({ "instrument": { "epic": GBPUSD, "type": "CURRENCIES", "expiry": "-",
                                    "currencies": [{ "code": "USD", "isDefault": true }] } }),
        ),
    ])
}

/// A LIMIT buy of 1.3 at 1.27333 on the USER name of the GBP/USD Mini.
fn limit_buy() -> OrderRequest {
    OrderRequest {
        order_client_id: key("c-grid"),
        venue: vike_model::Venue::Ig,
        symbol: crate::kept_rows::user_name(GBPUSD).into(),
        side: 1,
        qty: 1.3,
        order_type: OrderType::Limit,
        price: Some(1.27333),
        timestamp: 42,
        ..Default::default()
    }
}

/// Submit [`limit_buy`] on a client lent `grids`; the events it said until it ended or a POST went out, and the gateway.
fn submit(grids: Option<GridLender>) -> (Vec<Event>, FakeIg) {
    crate::kept_rows::hold();
    let ig = gateway();
    let (events, mut rx) = event_channel(64);
    let mut client = spawn_execution_client(ig.config(), events, None, table(), grids);
    client.submit(&limit_buy(), &table()).unwrap();
    let (mut seen, deadline) = (Vec::new(), Instant::now() + Duration::from_secs(10));
    while Instant::now() < deadline && ig.count("POST /workingorders/otc") == 0 {
        match rx.try_recv() {
            Ok(Ingest::Event(event)) => {
                let end = matches!(event, Event::OrderRejected(_));
                seen.push(event);
                if end {
                    break;
                }
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    client.detach();
    (seen, ig)
}

/// The level and the size go out on the LENT grid (a 0.0005 tick, a 0.5 lot): 1.27300 for 1.5 (a buy's limit goes down
/// a tick, never up), the gate's own rounding of the order, where the bridge alone would write 1.27333 for 1.3.
#[test]
fn a_limit_order_is_written_on_its_lent_grid() {
    let lent = SymbolProperties { tick_size: 0.0005, step_size: 0.5, ..Default::default() };
    let (_, ig) = submit(Some(lender_of(lent)));
    let posted = ig.bodies_of("POST /workingorders/otc");
    assert_eq!(posted.len(), 1, "{:?}", ig.served());
    assert_eq!((&posted[0]["level"], &posted[0]["size"]), (&json!("1.27300"), &json!(1.5)));
}

/// A start lent no grid (outside a gatewayhub) refuses the order as `GridNoLender`, and nothing is posted.
#[test]
fn a_start_lent_no_grid_refuses_the_order_and_posts_nothing() {
    let (events, ig) = submit(None);
    let symbol = crate::kept_rows::user_name(GBPUSD).as_str().into();
    let why = RefusalBridgeCoreOrder::GridNoLender { symbol }.checked_error();
    let refused: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) => Some(r.error.map(vike_errors::NestedError::written)),
            _ => None,
        })
        .collect();
    assert_eq!(refused, [why], "{events:?}");
    assert_eq!(ig.count("POST /workingorders/otc"), 0, "nothing is posted: {:?}", ig.served());
}
