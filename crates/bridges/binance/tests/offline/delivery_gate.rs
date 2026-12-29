//! The perp lane's delivery gate (`perp::deny_delivery`, okx's rule for every venue over
//! `vike_venues::venue_delivery_guard::delivery_verdict`): an OPENING order on a dated contract inside its last 24 h
//! and any order once it is delivered are the emitter-split pair `[OrderSubmitted, OrderRejected]` with the wire NEVER
//! touched, on the single submit (a stop too: the gate runs before the algo route) and per order inside the native
//! batch; a reduce-only order inside the window, and a perpetual, still go out.

use std::sync::Mutex;

use vike_binance::execution::rest::perp::{VenueRestBinancePerp, deny_delivery};
use vike_binance::refusals::RefusalBinanceOrder;
use vike_bridge_core::execution_drive;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::transport::RestTransport;
use vike_model::events::Event;
use vike_model::{MS_PER_DAY, MS_PER_HOUR, OrderRequest, OrderType, SymbolProperties};
use vike_venues::venue_delivery_guard::delivery_guard_for;

use crate::time_in_force_gate::{Capture, NoWire, NullSigner};
use vike_order_sessions::test_support::table;

/// The user name of the dated USDS-M contract delivered on the UTC day of `ms` (`BTCUSDT_YYMMDD`, decision 0290).
fn dated_on(ms: i64) -> String {
    let date = vike_model::time::epoch_ms_to_utc_date(ms); // YYYY-MM-DD
    format!("BTCUSDT_{}{}{}", &date[2..4], &date[5..7], &date[8..10])
}

/// A contract whose 08:00 UTC delivery is less than a day away from now: the day of `now + 16 h`.
fn inside_window() -> String {
    dated_on(vike_model::now_ms() + 16 * MS_PER_HOUR)
}

fn limit(order_client_id: &str, symbol: &str, reduce_only: bool) -> OrderRequest {
    OrderRequest {
        reduce_only,
        ..execution_drive::limit(vike_model::Venue::Binance, order_client_id, symbol, 0.01, 50000.0)
    }
}

fn client<T: RestTransport>(transport: T) -> VenueRestBinancePerp<NullSigner, T> {
    VenueRestBinancePerp {
        link_id: None,
        signer: NullSigner,
        transport,
        base_url: "https://unused.invalid".to_string(),
        ty: vike_venues::venue_urls::UrlType::Live,
        margining: vike_model::Margining::Linear,
        algo_order_client_ids: Default::default(),
        symbol: "BTCUSDT_261225".to_string(),
        properties: SymbolProperties::default(),
        leverage: 1.0,
        sessions: vike_order_sessions::test_support::table(),
    }
}

/// The verdict, read at a chosen instant: taken a day and a minute out, an opening order refused a minute inside the
/// last day and a reduce-only one taken, every order refused at the delivery. A perpetual names no day.
#[test]
fn the_gate_refuses_an_opening_order_inside_the_last_day_and_every_order_once_delivered() {
    let expiry = delivery_guard_for("binance").expiry_of("BTCUSDT_261225").expect("a dated name");
    let open = limit("c-open", "BTCUSDT_261225", false);
    let close = limit("c-close", "BTCUSDT_261225", true);
    assert!(deny_delivery(&open, expiry - MS_PER_DAY - 60_000).is_none(), "outside the window");
    let inside = deny_delivery(&open, expiry - MS_PER_DAY + 60_000).expect("refused inside");
    // 23 h and 59 min left, refused before the wire (not sent)
    let window = RefusalBinanceOrder::DeliveryWindow { symbol: "BTCUSDT_261225".into(), hours: 23 };
    assert!(
        matches!(&inside, Event::OrderRejected(r)
            if r.error.map(vike_errors::NestedError::written) == window.checked_error()),
        "{inside:?}"
    );
    assert!(deny_delivery(&close, expiry - 60_000).is_none(), "a reduce-only order is taken");
    let delivered = RefusalBinanceOrder::Delivered { symbol: "BTCUSDT_261225".into() };
    for request in [&open, &close] {
        let gone = deny_delivery(request, expiry).expect("refused at the delivery");
        assert!(
            matches!(&gone, Event::OrderRejected(r)
                if r.error.map(vike_errors::NestedError::written) == delivered.checked_error()),
            "{gone:?}"
        );
    }
    assert!(deny_delivery(&limit("c-perp", "BTCUSDT.P", false), expiry).is_none(), "a perpetual");
}

/// The single submit refuses an opening limit AND an opening stop inside the window with no wire call, and refuses
/// a reduce-only order once the contract is delivered.
#[test]
fn perp_submit_refuses_without_touching_the_wire() {
    let client = client(NoWire);
    let symbol = inside_window();
    let opening = VenueRest::submit_order(&client, &limit("c-open", &symbol, false), &table());
    let window =
        |hours| RefusalBinanceOrder::DeliveryWindow { symbol: symbol.as_str().into(), hours };
    execution_drive::assert_denied_pair(&opening, "c-open", &window(hours_left(&opening)));
    let stop = OrderRequest {
        order_type: OrderType::Stop,
        price: None,
        trigger_price: Some(40000.0),
        ..limit("c-stop", &symbol, false)
    };
    let stopped = VenueRest::submit_order(&client, &stop, &table());
    execution_drive::assert_denied_pair(&stopped, "c-stop", &window(hours_left(&stopped)));
    let delivered = dated_on(vike_model::now_ms() - 2 * MS_PER_DAY);
    execution_drive::assert_denied_pair(
        &VenueRest::submit_order(&client, &limit("c-late", &delivered, true), &table()),
        "c-late",
        &RefusalBinanceOrder::Delivered { symbol: delivered.as_str().into() },
    );
}

/// The hours a delivery-window refusal in `events` states, held inside the last day: they are the wall clock's, so
/// the test reads them rather than pins them.
fn hours_left(events: &[Event]) -> i64 {
    let error = events.last().and_then(execution_drive::error_of);
    match error.as_ref().map(vike_errors::ErrorCode::params) {
        Some([_, vike_errors::ParamValue::Int(hours)]) if (0..24).contains(hours) => *hours,
        _ => panic!("a delivery-window refusal inside the last day: {events:?}"),
    }
}

/// A reduce-only order inside the window reaches the wire, so no position is trapped at the delivery.
#[test]
fn perp_submit_sends_a_reduce_only_order_inside_the_window() {
    let client = client(Capture { calls: Mutex::new(Vec::new()) });
    let events =
        VenueRest::submit_order(&client, &limit("c-close", &inside_window(), true), &table());
    assert!(matches!(events.last(), Some(Event::OrderAccepted(_))), "{events:?}");
    assert_eq!(client.transport.calls.lock().unwrap().len(), 1, "one wire call");
}

/// Per order inside the native batch: the opening order inside the window is refused and never enters the wire
/// chunk; the reduce-only one and the far contract's batch as before.
#[test]
fn perp_batch_partitions_the_refused_opening_order_out_of_the_wire_chunk() {
    let client = client(Capture { calls: Mutex::new(Vec::new()) });
    let near = inside_window();
    let far = dated_on(vike_model::now_ms() + 30 * MS_PER_DAY);
    let events = client.submit_batch(&[
        limit("c-open", &near, false),
        limit("c-close", &near, true),
        limit("c-far", &far, false),
    ]);
    let rejected: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) => Some(r.order_client_id),
            _ => None,
        })
        .collect();
    assert_eq!(rejected, vike_order_sessions::test_support::keys(&["c-open"]), "{events:?}");
    let calls = client.transport.calls.lock().unwrap();
    assert_eq!(calls.len(), 1, "one wire chunk");
    let batch = calls[0].iter().find(|(k, _)| k == "batchOrders").map(|(_, v)| v.clone()).unwrap();
    assert!(
        batch.contains("c-close") && batch.contains("c-far") && !batch.contains("c-open"),
        "{batch}"
    );
}
