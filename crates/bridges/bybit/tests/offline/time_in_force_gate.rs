//! tif step-2 submit-gate pins (offline): a TIF bybit cannot express (GTD/Day) yields the
//! emitter-split pair `[OrderSubmitted, OrderRejected]` and the wire is NEVER touched — on the
//! single submit and per-order inside the native create-batch (denied orders are partitioned out
//! of the wire chunk; supported ones still batch). The mapped GTC/IOC/FOK wire strings and the
//! default-TIF byte-identity are pinned in `r6_bybit_parity.rs` against the golden fixture.

use std::assert_matches;
use std::sync::Mutex;

use serde_json::{Value, json};
use vike_bridge_core::execution_drive;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::SignerJson;
use vike_bridge_core::transport::VenueApiError;
use vike_bridge_core::transport::json::RestTransportJson;
use vike_bybit::execution::rest::VenueRestBybit;
use vike_bybit::signer::BybitV5Signer;
use vike_model::events::{CancelCause, Event};
use vike_model::{OrderRequest, SymbolProperties, TimeInForce};
use vike_order_sessions::test_support::{key, table};
use vike_secrets::credentials::Credentials;
use vike_venues::refusals::RefusalVenuesOrder;

fn signer() -> BybitV5Signer {
    BybitV5Signer::new(
        &Credentials {
            api_key: "k".to_string().into(),
            api_secret: "s".to_string().into(),
            passphrase: None,
        },
        || 0,
    )
}

/// A transport that PANICS on any wire touch — proves the deny gate returns before the POST.
struct NoWire;
impl RestTransportJson for NoWire {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        _method: &str,
        _params: &[(&str, Value)],
        _signer: &dyn SignerJson,
    ) -> Result<Value, VenueApiError> {
        panic!("denied TIF must never reach the wire ({path})");
    }
}

/// Captures the signed params and acks every order — for the mixed-batch partition pin.
struct Capture {
    calls: Mutex<Vec<Vec<(String, Value)>>>,
}
impl RestTransportJson for Capture {
    fn signed(
        &self,
        _base: &str,
        _path: &str,
        _method: &str,
        params: &[(&str, Value)],
        _signer: &dyn SignerJson,
    ) -> Result<Value, VenueApiError> {
        self.calls
            .lock()
            .unwrap()
            .push(params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect());
        let n = params
            .iter()
            .find(|(k, _)| *k == "request")
            .and_then(|(_, v)| v.as_array().map(Vec::len))
            .unwrap_or(1);
        let acks: Vec<Value> = (0..n).map(|i| json!({ "orderId": format!("oid-{i}") })).collect();
        let exts: Vec<Value> = (0..n).map(|_| json!({ "code": 0, "msg": "OK" })).collect();
        Ok(json!({
            "retCode": 0, "retMsg": "OK",
            "result": { "list": acks },
            "retExtInfo": { "list": exts },
        }))
    }
}

fn make<T: RestTransportJson>(transport: T) -> VenueRestBybit<T> {
    VenueRestBybit {
        sessions: vike_order_sessions::test_support::table(),
        category: vike_bybit::history::Category::Linear,
        signer: signer(),
        transport,
        base_url: "https://unused.invalid".to_string(),
        mainnet: false,
        symbol: "BTCUSDT".to_string(),
        properties: SymbolProperties::default(),
        leverage: 1.0,
    }
}

fn limit_request(order_client_id: &str, tif: TimeInForce) -> OrderRequest {
    OrderRequest {
        time_in_force: tif,
        ..execution_drive::limit(
            vike_model::Venue::Bybit,
            order_client_id,
            "BTCUSDT",
            0.01,
            50000.0,
        )
    }
}

#[test]
fn submit_denies_gtd_and_day_without_touching_the_wire() {
    let client = make(NoWire);
    for (order_client_id, tif) in [("c-gtd", TimeInForce::Gtd), ("c-day", TimeInForce::Day)] {
        let events =
            VenueRest::submit_order(&client, &limit_request(order_client_id, tif), &table());
        execution_drive::assert_denied_pair(
            &events,
            order_client_id,
            &RefusalVenuesOrder::TimeInForceUnsupported {
                tif: format!("{tif:?}"),
                venue: "bybit".to_string(),
            },
        );
    }
}

/// A mixed batch partitions: the denied order is terminally rejected and never enters the wire
/// chunk; the supported orders still batch (ONE wire call whose request array carries only the
/// two supported order client ids, with their honored TIFs).
#[test]
fn batch_partitions_denied_tifs_out_of_the_wire_chunk() {
    let client = make(Capture { calls: Mutex::new(Vec::new()) });
    let requests = vec![
        limit_request("c-ok-1", TimeInForce::Gtc),
        limit_request("c-bad", TimeInForce::Day),
        limit_request("c-ok-2", TimeInForce::Fok),
    ];
    let events = client.submit_batch(&requests);
    let rejected: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) => Some(r.order_client_id),
            _ => None,
        })
        .collect();
    assert_eq!(rejected, [key("c-bad")], "only the denied TIF is rejected");
    let accepted: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::OrderAccepted(a) => Some(a.order_client_id),
            _ => None,
        })
        .collect();
    assert_eq!(accepted, [key("c-ok-1"), key("c-ok-2")], "the supported orders still batch");

    let calls = client.transport.calls.lock().unwrap();
    assert_eq!(calls.len(), 1, "one wire chunk for the two supported orders");
    let batch = calls[0].iter().find(|(k, _)| k == "request").map(|(_, v)| v.clone()).unwrap();
    let order_client_ids: Vec<_> = batch
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.get("orderLinkId").and_then(|v| v.as_str()).unwrap().to_string())
        .collect();
    assert_eq!(order_client_ids, ["c-ok-1", "c-ok-2"], "the denied order never reaches the wire");
    let tifs: Vec<_> = batch
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.get("timeInForce").and_then(|v| v.as_str()).unwrap().to_string())
        .collect();
    assert_eq!(tifs, ["GTC", "FOK"], "honored TIFs ride the wire");
}

/// POST-ONLY rides V5's own `timeInForce=PostOnly` on a limit order (the family's row, no special
/// casing), and a post-only order that is not a LIMIT order is denied before the wire: the flag would
/// be dropped and the order would take liquidity.
#[test]
fn post_only_rides_the_wire_as_post_only_and_a_market_one_is_denied() {
    let client = make(NoWire);
    let params = client.build_order_params(&limit_request("c-po", TimeInForce::PostOnly));
    let tif = params.iter().find(|(k, _)| *k == "timeInForce").map(|(_, v)| v.clone());
    assert_eq!(tif, Some(json!("PostOnly")));

    let mut market = limit_request("c-po-mkt", TimeInForce::PostOnly);
    market.order_type = vike_model::OrderType::Market;
    market.price = None;
    let events = VenueRest::submit_order(&client, &market, &table());
    execution_drive::assert_denied_pair(
        &events,
        "c-po-mkt",
        &RefusalVenuesOrder::PostOnlyNeedsLimit {
            venue: "bybit".to_string(),
            order_type: vike_model::OrderType::Market,
        },
    );
}

/// The venue ACCEPTS a crossing post-only order and then ends it (`rejectReason`
/// `EC_PostOnlyWillTakeLiquidity`): the order stream's row becomes the typed terminal, an
/// `OrderCanceled` (the state machine allows a reject before the accept only), whatever status word
/// the venue used. Any other cancel keeps its own cause.
#[test]
fn a_crossing_post_only_order_the_venue_ends_is_a_typed_cancel() {
    for status in ["Cancelled", "Rejected"] {
        let row = json!({
            "orderLinkId": "c-po", "orderId": "o1", "orderStatus": status,
            "rejectReason": "EC_PostOnlyWillTakeLiquidity", "cancelType": "CancelByUser",
            "updatedTime": "5"
        });
        let mapped = vike_bybit::execution::event_mapper::map_order(
            &row,
            vike_model::Venue::Bybit,
            "BTCUSDT",
            &vike_order_sessions::test_support::table(),
        );
        assert_matches!(
            mapped.as_slice(),
            [Event::OrderCanceled(c)] if c.cause == CancelCause::PostOnly
                && c.order_client_id == key("c-po") && c.error.is_none(),
            "{status}: {mapped:?}"
        );
    }
    let plain = json!({
        "orderLinkId": "c-x", "orderStatus": "Cancelled", "cancelType": "CancelByUser",
        "rejectReason": "EC_NoError", "updatedTime": "5"
    });
    let mapped = vike_bybit::execution::event_mapper::map_order(
        &plain,
        vike_model::Venue::Bybit,
        "BTCUSDT",
        &vike_order_sessions::test_support::table(),
    );
    assert_matches!(
        mapped.as_slice(),
        [Event::OrderCanceled(c)] if c.cause == CancelCause::User && c.error.is_none(),
        "the venue's CancelByUser: {mapped:?}"
    );
}
