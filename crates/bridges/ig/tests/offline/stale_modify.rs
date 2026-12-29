//! **A modify that waited past `MAX_MODIFY_WAIT` on the exec thread's queue is refused unsent, a fresh one is
//! sent, and a cancel queued behind stale modifies goes out** (`vike_bridge_core::exec_actor`'s `run_loop` twin, on
//! IG's own loop; the CI box 2026-11-19: a maker's modifies queued behind a slow venue and each went out minutes old).
//! Driven through the real exec client over `fake_ig` (a hand-written loopback gateway, never IG): IG answers the
//! first cancel only after `MAX_MODIFY_WAIT`, so the two modifies the actor stamped behind it are stale when the
//! thread reaches them. Each holds a `dealId`, so without the age check each would have been PUT.

use std::time::{Duration, Instant};

use serde_json::json;
use vike_bridge_core::exec_actor::MAX_MODIFY_WAIT;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_execution::{ExecutionClient, Ingest, RestoredOrder, event_channel};
use vike_ig::spawn_execution_client;
use vike_model::OrderCancelIntent;
use vike_model::events::Event;
use vike_model::{OrderRequest, OrderType};
use vike_order_sessions::test_support::{key, table};

use crate::fake_ig::{self, Route};

const EPIC: &str = "CS.D.USDCHF.MINI.IP";

#[test]
fn a_stale_modify_is_refused_unsent_and_a_cancel_behind_stale_modifies_goes_out() {
    let deleted = json!({ "dealStatus": "ACCEPTED", "status": "DELETED" });
    let ig = fake_ig::serve(vec![
        fake_ig::login_route(),
        Route {
            delay: MAX_MODIFY_WAIT + Duration::from_millis(500),
            ..Route::ok(
                "DELETE /workingorders/otc/DEAL_SLOW",
                json!({ "dealReference": "del-slow" }),
            )
        },
        Route::ok("DELETE /workingorders/otc/DEAL_REST", json!({ "dealReference": "del-rest" })),
        Route::ok("GET /confirms/del", deleted),
        Route::ok("PUT /workingorders/otc/DEAL_FRESH", json!({ "dealReference": "amd-fresh" })),
        Route::ok("GET /confirms/amd", json!({ "dealStatus": "ACCEPTED", "status": "AMENDED" })),
    ]);
    let (events, mut rx) = event_channel(64);
    let mut client =
        spawn_execution_client(ig.config(), events, None, table(), crate::fake_ig::unstepped());
    let resting = [
        ("slow", "DEAL_SLOW"),
        ("stale-1", "DEAL_S1"),
        ("stale-2", "DEAL_S2"),
        ("resting", "DEAL_REST"),
        ("fresh", "DEAL_FRESH"),
    ];
    client.adopt_restored(
        &resting.map(|(order_client_id, deal_id)| RestoredOrder {
            venue_order_id: Some(deal_id.into()),
            ..RestoredOrder::new(key(order_client_id), EPIC)
        }),
        &table(),
    );
    let limit = |order_client_id: &str| OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Ig,
        symbol: EPIC.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(0.9),
        ..Default::default()
    };
    let mut seen = Vec::new();
    let mut pump = |seen: &mut Vec<Event>, done: &dyn Fn(&Event) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline && !seen.iter().any(done) {
            match rx.try_recv() {
                Ok(Ingest::Event(event)) => seen.push(event),
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    };

    client.cancel(key("slow"), &table(), OrderCancelIntent::Unspecified).unwrap();
    client.modify(&limit("stale-1"), &table(), None, Some(0.91)).unwrap();
    client.modify(&limit("stale-2"), &table(), None, Some(0.92)).unwrap();
    client.cancel(key("resting"), &table(), OrderCancelIntent::Unspecified).unwrap();
    let rested =
        |e: &Event| matches!(e, Event::OrderCanceled(c) if c.order_client_id == key("resting"));
    pump(&mut seen, &rested);
    client.modify(&limit("fresh"), &table(), None, Some(0.93)).unwrap();
    pump(&mut seen, &|e: &Event| matches!(e, Event::OrderModified(_)));
    client.detach();

    let sessions = table();
    let label = |event: &Event| match event {
        Event::OrderCanceled(c) => format!("canceled {}", sessions.display(c.order_client_id)),
        Event::OrderModifyRejected(r) => {
            format!("modify refused {}", sessions.display(r.order_client_id))
        }
        Event::OrderModified(m) => format!("modified {}", sessions.display(m.order_client_id)),
        other => format!("{other:?}"),
    };
    assert_eq!(
        seen.iter().map(label).collect::<Vec<_>>(),
        [
            "canceled slow",
            "modify refused stale-1",
            "modify refused stale-2",
            "canceled resting",
            "modified fresh",
        ]
    );
    // not sent: its wait is measured, its 5 s ceiling is not
    let too_old =
        RefusalBridgeCoreOrder::TooOldToModify { waited_s: 0.0, max_s: 0 }.error_code().id;
    for event in &seen {
        if let Event::OrderModifyRejected(refused) = event {
            let error =
                refused.error.map(vike_errors::NestedError::written).expect("a typed refusal");
            assert_eq!(error.id, too_old, "{refused:?}");
            assert_eq!(error.params()[1], vike_errors::ParamValue::Uint(5), "{refused:?}");
        }
    }
    assert_eq!(
        ig.count("PUT /workingorders/otc/"),
        1,
        "only the fresh modify reached IG: {:?}",
        ig.served()
    );
    assert_eq!(ig.count("PUT /workingorders/otc/DEAL_FRESH"), 1);
    assert_eq!(
        ig.count("DELETE /workingorders/otc/DEAL_REST"),
        1,
        "the cancel behind them went out"
    );
}
