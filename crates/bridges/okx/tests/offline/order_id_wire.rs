//! **The order-id goldens of plan D's N5″-4 for okx**: today's exact bytes of every request this bridge builds that
//! names an order by OUR id (`clOrdId`; a stop's `algoClOrdId`), and today's exact events and reports of every
//! decoder that reads one back. When the bridge goes by key (the text boundary moves inside it, decision 0317 as
//! amended), the venue must see these bytes and every answer must parse to these events, unedited.
//!
//! OKX takes our id AS IS: no prefix, no length cap, no other transform (its own rule, case-sensitive alphanumerics
//! up to 32 characters, is the venue's to judge, and every id our generator mints keeps it). So the ids below are
//! our generator's shapes verbatim (a v1 `deadbeef17`, a v2 `abWS00A3k3x9q2mCLTP1R12`, a tagged v2 arm
//! `westWk3x9q2m7d1p4a42`) and the ones OKX writes itself (a fired stop's child `O4038740198576748544`, a hand order's
//! empty one), plus the frames captured on the demo account (`tests/fixtures/algo/`, `tests/fixtures/orders_channel/`).
//!
//! A request is pinned as the line the live transport would send: the door (`signed`, `requery` for the
//! short-timeout re-query, `json` for a pre-serialized ARRAY body), the method, the path with the query a GET signs,
//! and the body a POST signs, all from the request's own signer (`vike_bridge_core::signer::SignerJson`).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use vike_bridge_core::per_symbol::{ClientFactory, OrderClientIdSymbols, VenueRestPerSymbol};
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::signer::{PreparedRequest, SignerJson};
use vike_bridge_core::transport::json::RestTransportJson;
use vike_bridge_core::transport::{E_TIMEOUT_AMBIGUOUS, VenueApiError};
use vike_execution::RestoredOrder;
use vike_model::events::Event;
use vike_model::orders::client_id::with_order_table;
use vike_model::{FillReport, OrderRequest, OrderStatusReport, OrderType, SymbolProperties};
use vike_okx::execution::event_mapper::{map_okx_algo_frame, map_okx_perp_by_instrument};
use vike_okx::execution::rest::per_symbol::refused_no_client;
use vike_okx::execution::rest::{VenueRestOkx, parse_okx_perp_instruments};
use vike_okx::execution::resync::{map_okx_algo_history, map_okx_history};
use vike_okx::reconcile::{
    name_algo_children, parse_algo_children, parse_algo_pending, parse_fills, parse_orders_pending,
};
use vike_order_sessions::test_support::{key, table};

use crate::r6_okx_parity::{fixture, okx_perp};

const V1: &str = "deadbeef17";
const V2: &str = "abWS00A3k3x9q2mCLTP1R12";
const ARM: &str = "westWk3x9q2m7d1p4a42";
const SWAP: &str = "BTC-USDT-SWAP";
const ETH: &str = "ETH-USDT-SWAP";
const AT: i64 = 1_700_000_000_000;

type Reply = Result<Value, VenueApiError>;

#[derive(Default)]
struct Venue {
    replies: VecDeque<Reply>,
    sent: Vec<String>,
}

/// A scripted venue: answers each call with the next scripted reply and records the request as the live transport
/// would send it. Clones share one script, so every client of a router writes to one record.
#[derive(Clone, Default)]
struct Wire(Arc<Mutex<Venue>>);

impl Wire {
    fn answering(replies: impl IntoIterator<Item = Reply>) -> Self {
        Wire(Arc::new(Mutex::new(Venue {
            replies: replies.into_iter().collect(),
            sent: Vec::new(),
        })))
    }

    fn sent(&self) -> Vec<String> {
        self.0.lock().unwrap().sent.clone()
    }

    fn send(&self, door: &str, method: &str, path: &str, prepared: PreparedRequest) -> Reply {
        let query =
            if prepared.query.is_empty() { String::new() } else { format!("?{}", prepared.query) };
        let body = prepared
            .body
            .map_or_else(String::new, |b| format!(" {}", String::from_utf8(b).expect("UTF-8")));
        let mut venue = self.0.lock().unwrap();
        venue.sent.push(format!("{door} {method} {path}{query}{body}"));
        venue.replies.pop_front().unwrap_or_else(|| panic!("no reply scripted for {method} {path}"))
    }
}

impl RestTransportJson for Wire {
    fn signed(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, Value)],
        signer: &dyn SignerJson,
    ) -> Reply {
        self.send("signed", method, path, signer.prepare(params, method, path))
    }
    fn signed_requery(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        params: &[(&str, Value)],
        signer: &dyn SignerJson,
    ) -> Reply {
        self.send("requery", method, path, signer.prepare(params, method, path))
    }
    fn signed_json(
        &self,
        _base: &str,
        path: &str,
        method: &str,
        body: &str,
        signer: &dyn SignerJson,
    ) -> Reply {
        self.send("json", method, path, signer.prepare_body(body, method, path))
    }
    vike_bridge_core::no_public_call!();
}

fn ok(row: Value) -> Reply {
    Ok(json!({"code": "0", "msg": "", "data": [row]}))
}

fn refused(code: &str) -> Reply {
    Ok(
        json!({"code": "1", "msg": "All operations failed", "data": [{"sCode": code, "sMsg": "venue words"}]}),
    )
}

fn absent() -> Reply {
    Ok(json!({"code": "51603", "msg": "Order does not exist", "data": []}))
}

fn timeout() -> Reply {
    Err(VenueApiError {
        code: E_TIMEOUT_AMBIGUOUS,
        msg: "network error: timeout".into(),
        http_status: None,
    })
}

fn order(id: &str, order_type: OrderType, side: i32, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(id),
        venue: vike_model::Venue::Okx,
        symbol: SWAP.into(),
        side,
        qty,
        order_type,
        timestamp: AT,
        ..Default::default()
    }
}

/// Each event as JSON, its order's key written as its text in the process's test table (the one the code keyed in).
fn events(events: &[Event]) -> Vec<String> {
    with_order_table(&table(), || {
        events.iter().map(|e| serde_json::to_string(e).unwrap()).collect()
    })
}

/// [`events`] without each event's `timestamp`: a reply that states no time is stamped when it was received.
fn untimed(events: &[Event]) -> Vec<String> {
    let line = |e: &Event| {
        let mut v = serde_json::to_value(e).unwrap();
        v.as_object_mut().unwrap().remove("timestamp");
        v.to_string()
    };
    with_order_table(&table(), || events.iter().map(line).collect())
}

/// A report's order key writes its text through the test table it was parsed into
/// (`vike_order_sessions::test_support::table`), so the pins stay the text's.
fn reports(rows: &[OrderStatusReport]) -> Vec<String> {
    with_order_table(&table(), || rows.iter().map(|r| serde_json::to_string(r).unwrap()).collect())
}

/// [`reports`] for fills.
fn fills(rows: &[FillReport]) -> Vec<String> {
    with_order_table(&table(), || rows.iter().map(|r| serde_json::to_string(r).unwrap()).collect())
}

/// `got` held to `want` line for line. A difference panics with `got` spelled as the literal it would pin.
#[track_caller]
fn golden(got: &[String], want: &[&str]) {
    if got.iter().map(String::as_str).ne(want.iter().copied()) {
        let literal: String = got.iter().map(|line| format!("        r#\"{line}\"#,\n")).collect();
        panic!("the bytes moved; today's, as a literal:\n[\n{literal}]\nwant:\n{want:#?}");
    }
}

// ---- render: what the venue is sent ------------------------------------------------------------------

#[test]
fn a_submit_names_the_order_by_its_clordid() {
    let wire = Wire::answering([
        ok(json!({"clOrdId": V1, "ordId": "7001", "sCode": "0", "sMsg": ""})),
        ok(json!({"clOrdId": V2, "ordId": "7002", "sCode": "0", "sMsg": ""})),
        timeout(),
        ok(json!({"ordId": "7003", "clOrdId": "deadbeef18", "state": "live"})),
    ]);
    let rest = okx_perp(&fixture(), wire.clone());
    let limit = OrderRequest { price: Some(62584.567), ..order(V1, OrderType::Limit, -1, 0.0155) };
    let market = OrderRequest { reduce_only: true, ..order(V2, OrderType::Market, 1, 0.002) };
    let lost =
        OrderRequest { price: Some(60000.0), ..order("deadbeef18", OrderType::Limit, 1, 0.01) };
    let mut out = VenueRest::submit_order(&rest, &limit, &table());
    out.extend(VenueRest::submit_order(&rest, &market, &table()));
    out.extend(VenueRest::submit_order(&rest, &lost, &table()));
    golden(
        &wire.sent(),
        &[
            r#"signed POST /api/v5/trade/order {"instId":"BTC-USDT-SWAP","tdMode":"cross","side":"sell","ordType":"limit","sz":"1.55","clOrdId":"deadbeef17","posSide":"net","reduceOnly":false,"px":"62584.5"}"#,
            r#"signed POST /api/v5/trade/order {"instId":"BTC-USDT-SWAP","tdMode":"cross","side":"buy","ordType":"market","sz":"0.20","clOrdId":"abWS00A3k3x9q2mCLTP1R12","posSide":"net","reduceOnly":true}"#,
            r#"signed POST /api/v5/trade/order {"instId":"BTC-USDT-SWAP","tdMode":"cross","side":"buy","ordType":"limit","sz":"1.00","clOrdId":"deadbeef18","posSide":"net","reduceOnly":false,"px":"60000.0"}"#,
            r#"requery GET /api/v5/trade/order?instId=BTC-USDT-SWAP&clOrdId=deadbeef18"#,
        ],
    );
    golden(
        &events(&out),
        &[
            r#"{"type":"OrderSubmitted","order_client_id":"deadbeef17","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"deadbeef17","venue_order_id":"7001","timestamp":1700000000000}"#,
            r#"{"type":"OrderSubmitted","order_client_id":"abWS00A3k3x9q2mCLTP1R12","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"abWS00A3k3x9q2mCLTP1R12","venue_order_id":"7002","timestamp":1700000000000}"#,
            r#"{"type":"OrderSubmitted","order_client_id":"deadbeef18","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"deadbeef18","venue_order_id":"7003","timestamp":1700000000000}"#,
        ],
    );
}

/// A spot pair's order the account level refuses as `cross` goes once more as `cash`, under the same id.
#[test]
fn a_spot_order_sent_again_as_cash_keeps_its_clordid() {
    let wire = Wire::answering([
        Ok(json!({"code": "1", "msg": "All operations failed",
            "data": [{"clOrdId": ARM, "ordId": "", "sCode": "51000", "sMsg": "Parameter tdMode error "}]})),
        ok(json!({"clOrdId": ARM, "ordId": "7011", "sCode": "0", "sMsg": ""})),
    ]);
    let rows: Value =
        serde_json::from_str(include_str!("../fixtures/classes/demo_instruments_2026-10-30.json"))
            .unwrap();
    let id = rows["spot"]["instId"].as_str().unwrap().to_string();
    let row = parse_okx_perp_instruments(&json!({"data": [rows["spot"].clone()]}))[&id].clone();
    let rest = VenueRestOkx {
        signer: vike_okx::test_support::signer(),
        transport: wire.clone(),
        base_url: "https://stub".into(),
        symbol: id.clone(),
        properties: row.properties,
        ct_val: row.ct_val,
        leverage: 2.0,
        broker_code: None,
        sessions: vike_order_sessions::test_support::table(),
    };
    let buy =
        OrderRequest { symbol: id.as_str().into(), ..order(ARM, OrderType::Market, 1, 0.0002) };
    let out = VenueRest::submit_order(&rest, &buy, &table());
    golden(
        &wire.sent(),
        &[
            r#"signed POST /api/v5/trade/order {"instId":"BTC-USDT","tdMode":"cross","side":"buy","ordType":"market","sz":"0.00020000","clOrdId":"westWk3x9q2m7d1p4a42","tgtCcy":"base_ccy"}"#,
            r#"signed POST /api/v5/trade/order {"instId":"BTC-USDT","tdMode":"cash","side":"buy","ordType":"market","sz":"0.00020000","clOrdId":"westWk3x9q2m7d1p4a42","tgtCcy":"base_ccy"}"#,
        ],
    );
    golden(
        &events(&out),
        &[
            r#"{"type":"OrderSubmitted","order_client_id":"westWk3x9q2m7d1p4a42","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"westWk3x9q2m7d1p4a42","venue_order_id":"7011","timestamp":1700000000000}"#,
        ],
    );
}

/// The batch's answer rows are matched to its orders by `clOrdId`, not by position; an order no row names is
/// asked about by its `clOrdId`.
#[test]
fn a_batch_names_each_row_by_its_clordid_and_reads_the_answer_back_by_it() {
    let wire = Wire::answering([
        Ok(json!({"code": "1", "msg": "", "data": [
            {"clOrdId": V2, "ordId": "", "sCode": "51008", "sMsg": "Insufficient USDT margin in account"},
            {"clOrdId": "someone-else", "ordId": "9", "sCode": "0", "sMsg": ""},
            {"clOrdId": V1, "ordId": "7101", "sCode": "0", "sMsg": ""}
        ]})),
        ok(json!({"ordId": "7103", "clOrdId": ARM, "state": "live"})),
    ]);
    let rest = okx_perp(&fixture(), wire.clone());
    let batch: Vec<OrderRequest> = [V1, V2, ARM]
        .iter()
        .map(|id| OrderRequest { price: Some(60000.0), ..order(id, OrderType::Limit, 1, 0.002) })
        .collect();
    let out = VenueRest::submit_batch(&rest, &batch, &table());
    golden(
        &wire.sent(),
        &[
            r#"json POST /api/v5/trade/batch-orders [{"clOrdId":"deadbeef17","instId":"BTC-USDT-SWAP","ordType":"limit","posSide":"net","px":"60000.0","reduceOnly":false,"side":"buy","sz":"0.20","tdMode":"cross"},{"clOrdId":"abWS00A3k3x9q2mCLTP1R12","instId":"BTC-USDT-SWAP","ordType":"limit","posSide":"net","px":"60000.0","reduceOnly":false,"side":"buy","sz":"0.20","tdMode":"cross"},{"clOrdId":"westWk3x9q2m7d1p4a42","instId":"BTC-USDT-SWAP","ordType":"limit","posSide":"net","px":"60000.0","reduceOnly":false,"side":"buy","sz":"0.20","tdMode":"cross"}]"#,
            r#"requery GET /api/v5/trade/order?instId=BTC-USDT-SWAP&clOrdId=westWk3x9q2m7d1p4a42"#,
        ],
    );
    golden(
        &events(&out),
        &[
            r#"{"type":"OrderSubmitted","order_client_id":"deadbeef17","timestamp":1700000000000}"#,
            r#"{"type":"OrderSubmitted","order_client_id":"abWS00A3k3x9q2mCLTP1R12","timestamp":1700000000000}"#,
            r#"{"type":"OrderSubmitted","order_client_id":"westWk3x9q2m7d1p4a42","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"deadbeef17","venue_order_id":"7101","timestamp":1700000000000}"#,
            r#"{"type":"OrderRejected","order_client_id":"abWS00A3k3x9q2mCLTP1R12","timestamp":1700000000000,"error":{"id":12023209258547266725,"params":[{"text":"Insufficient USDT margin in account"}]}}"#,
            r#"{"type":"OrderAccepted","order_client_id":"westWk3x9q2m7d1p4a42","venue_order_id":"7103","timestamp":1700000000000}"#,
        ],
    );
}

/// Every algo order (a stop, a stop-limit, a take-profit, a trailing order by price and by percent) carries our id
/// as `algoClOrdId`; one whose POST timed out is asked about on `order-algo` by it.
#[test]
fn an_algo_order_names_itself_by_its_algoclordid() {
    let accepted = |algo: &str| ok(json!({"algoId": algo, "sCode": "0", "sMsg": ""}));
    let wire = Wire::answering([
        accepted("A1"),
        accepted("A2"),
        accepted("A3"),
        accepted("A4"),
        accepted("A5"),
        timeout(),
        ok(json!({"algoId": "A6", "algoClOrdId": "deadbeef21", "state": "live"})),
    ]);
    let rest = okx_perp(&fixture(), wire.clone());
    let sell =
        |id: &str, kind: OrderType| OrderRequest { reduce_only: true, ..order(id, kind, -1, 0.01) };
    let stops = [
        OrderRequest { trigger_price: Some(58000.0), ..sell(V1, OrderType::Stop) },
        OrderRequest {
            trigger_price: Some(57500.0),
            price: Some(57000.0),
            ..sell(V2, OrderType::StopLimit)
        },
        OrderRequest {
            trigger_price: Some(61500.0),
            price: Some(62000.0),
            ..sell(ARM, OrderType::TakeProfit)
        },
        OrderRequest {
            trail: Some(50.0),
            trigger_price: Some(61000.0),
            ..sell("deadbeef19", OrderType::Trailing)
        },
        OrderRequest { trail_percent: Some(1.5), ..sell("deadbeef20", OrderType::Trailing) },
        OrderRequest { trigger_price: Some(58000.0), ..sell("deadbeef21", OrderType::Stop) },
    ];
    let out: Vec<Event> =
        stops.iter().flat_map(|s| VenueRest::submit_order(&rest, s, &table())).collect();
    golden(
        &wire.sent(),
        &[
            r#"signed POST /api/v5/trade/order-algo {"instId":"BTC-USDT-SWAP","tdMode":"cross","side":"sell","ordType":"conditional","sz":"1.00","posSide":"net","reduceOnly":true,"algoClOrdId":"deadbeef17","slTriggerPx":"58000.0","slOrdPx":"-1"}"#,
            r#"signed POST /api/v5/trade/order-algo {"instId":"BTC-USDT-SWAP","tdMode":"cross","side":"sell","ordType":"conditional","sz":"1.00","posSide":"net","reduceOnly":true,"algoClOrdId":"abWS00A3k3x9q2mCLTP1R12","slTriggerPx":"57500.0","slOrdPx":"57000.0"}"#,
            r#"signed POST /api/v5/trade/order-algo {"instId":"BTC-USDT-SWAP","tdMode":"cross","side":"sell","ordType":"conditional","sz":"1.00","posSide":"net","reduceOnly":true,"algoClOrdId":"westWk3x9q2m7d1p4a42","tpTriggerPx":"61500.0","tpOrdPx":"62000.0"}"#,
            r#"signed POST /api/v5/trade/order-algo {"instId":"BTC-USDT-SWAP","tdMode":"cross","side":"sell","ordType":"move_order_stop","sz":"1.00","posSide":"net","reduceOnly":true,"algoClOrdId":"deadbeef19","callbackSpread":"50.0","activePx":"61000.0"}"#,
            r#"signed POST /api/v5/trade/order-algo {"instId":"BTC-USDT-SWAP","tdMode":"cross","side":"sell","ordType":"move_order_stop","sz":"1.00","posSide":"net","reduceOnly":true,"algoClOrdId":"deadbeef20","callbackRatio":"0.015"}"#,
            r#"signed POST /api/v5/trade/order-algo {"instId":"BTC-USDT-SWAP","tdMode":"cross","side":"sell","ordType":"conditional","sz":"1.00","posSide":"net","reduceOnly":true,"algoClOrdId":"deadbeef21","slTriggerPx":"58000.0","slOrdPx":"-1"}"#,
            r#"requery GET /api/v5/trade/order-algo?algoClOrdId=deadbeef21"#,
        ],
    );
    golden(
        &events(&out),
        &[
            r#"{"type":"OrderSubmitted","order_client_id":"deadbeef17","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"deadbeef17","venue_order_id":"A1","timestamp":1700000000000}"#,
            r#"{"type":"OrderSubmitted","order_client_id":"abWS00A3k3x9q2mCLTP1R12","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"abWS00A3k3x9q2mCLTP1R12","venue_order_id":"A2","timestamp":1700000000000}"#,
            r#"{"type":"OrderSubmitted","order_client_id":"westWk3x9q2m7d1p4a42","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"westWk3x9q2m7d1p4a42","venue_order_id":"A3","timestamp":1700000000000}"#,
            r#"{"type":"OrderSubmitted","order_client_id":"deadbeef19","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"deadbeef19","venue_order_id":"A4","timestamp":1700000000000}"#,
            r#"{"type":"OrderSubmitted","order_client_id":"deadbeef20","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"deadbeef20","venue_order_id":"A5","timestamp":1700000000000}"#,
            r#"{"type":"OrderSubmitted","order_client_id":"deadbeef21","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"deadbeef21","venue_order_id":"A6","timestamp":1700000000000}"#,
        ],
    );
}

/// A cancel names the order by `clOrdId`; one the regular book does not know goes to `cancel-algos` by
/// `algoClOrdId`, and a fired stop-limit's resting child is asked about by `algoClOrdId` and cancelled by its own
/// `ordId`.
#[test]
fn a_cancel_names_the_order_by_its_clordid_then_its_algoclordid() {
    let wire = Wire::answering([
        ok(json!({"clOrdId": V1, "ordId": "7001", "sCode": "0", "sMsg": ""})),
        refused("51400"),
        Ok(
            json!({"code": "1", "msg": "", "data": [{"algoClOrdId": V2, "sCode": "51400", "sMsg": "unknown"}]}),
        ),
        ok(
            json!({"algoId": "A2", "algoClOrdId": V2, "ordType": "conditional", "state": "effective",
            "slTriggerPx": "57500", "slOrdPx": "57000", "ordIdList": ["7200"], "ordId": "7200"}),
        ),
        ok(json!({"clOrdId": "", "ordId": "7200", "sCode": "0", "sMsg": ""})),
        refused("51401"),
        Ok(
            json!({"code": "0", "msg": "", "data": [{"algoClOrdId": ARM, "sCode": "0", "sMsg": ""}]}),
        ),
    ]);
    let rest = okx_perp(&fixture(), wire.clone());
    let acks: Vec<String> = [V1, V2, ARM]
        .iter()
        .map(|id| format!("{id}: {:?}", VenueRest::cancel_order(&rest, key(id), &table())))
        .collect();
    golden(
        &wire.sent(),
        &[
            r#"signed POST /api/v5/trade/cancel-order {"instId":"BTC-USDT-SWAP","clOrdId":"deadbeef17"}"#,
            r#"signed POST /api/v5/trade/cancel-order {"instId":"BTC-USDT-SWAP","clOrdId":"abWS00A3k3x9q2mCLTP1R12"}"#,
            r#"json POST /api/v5/trade/cancel-algos [{"algoClOrdId":"abWS00A3k3x9q2mCLTP1R12","instId":"BTC-USDT-SWAP"}]"#,
            r#"requery GET /api/v5/trade/order-algo?algoClOrdId=abWS00A3k3x9q2mCLTP1R12"#,
            r#"signed POST /api/v5/trade/cancel-order {"instId":"BTC-USDT-SWAP","ordId":"7200"}"#,
            r#"signed POST /api/v5/trade/cancel-order {"instId":"BTC-USDT-SWAP","clOrdId":"westWk3x9q2m7d1p4a42"}"#,
            r#"json POST /api/v5/trade/cancel-algos [{"algoClOrdId":"westWk3x9q2m7d1p4a42","instId":"BTC-USDT-SWAP"}]"#,
        ],
    );
    golden(
        &acks,
        &[
            r#"deadbeef17: Ok(Requested)"#,
            r#"abWS00A3k3x9q2mCLTP1R12: Ok(Canceled)"#,
            r#"westWk3x9q2m7d1p4a42: Ok(Canceled)"#,
        ],
    );
}

/// A limit order's modify is `amend-order` by `clOrdId`; a stop's, a stop-limit's (its trigger too) and a
/// take-profit's are `amend-algos` by `algoClOrdId`.
#[test]
fn a_modify_names_the_order_by_its_clordid_or_its_algoclordid() {
    let algo_ok = |id: &str, algo: &str| {
        ok(json!({"algoClOrdId": id, "algoId": algo, "sCode": "0", "sMsg": ""}))
    };
    let wire = Wire::answering([
        ok(
            json!({"clOrdId": V1, "ordId": "7001", "ts": "1700000000501", "sCode": "0", "sMsg": ""}),
        ),
        Ok(json!({"code": "1", "msg": "",
            "data": [{"clOrdId": V1, "ts": "1700000000502", "sCode": "51000", "sMsg": "Parameter sz error"}]})),
        algo_ok(V2, "A2"),
        algo_ok(ARM, "A3"),
        algo_ok("deadbeef18", "A4"),
    ]);
    let rest = okx_perp(&fixture(), wire.clone());
    let limit = OrderRequest { price: Some(60000.0), ..order(V1, OrderType::Limit, -1, 0.01) };
    let stop =
        OrderRequest { trigger_price: Some(58000.0), ..order(V2, OrderType::Stop, -1, 0.01) };
    let stop_limit = OrderRequest {
        trigger_price: Some(57500.0),
        price: Some(57000.0),
        ..order(ARM, OrderType::StopLimit, -1, 0.01)
    };
    let take_profit = OrderRequest {
        trigger_price: Some(61500.0),
        price: Some(62000.0),
        ..order("deadbeef18", OrderType::TakeProfit, -1, 0.01)
    };
    let mut out = VenueRest::modify_order(&rest, &limit, &table(), Some(0.02), Some(60100.0));
    out.extend(VenueRest::modify_order(&rest, &limit, &table(), Some(0.02), None));
    out.extend(VenueRest::modify_order(&rest, &stop, &table(), None, Some(58100.0)));
    out.extend(VenueRest::modify_trigger(&rest, &stop_limit, &table(), Some(0.02), None, 57600.0));
    out.extend(VenueRest::modify_order(&rest, &take_profit, &table(), None, Some(62100.0)));
    golden(
        &wire.sent(),
        &[
            r#"signed POST /api/v5/trade/amend-order {"instId":"BTC-USDT-SWAP","clOrdId":"deadbeef17","newSz":"2.00","newPx":"60100.0"}"#,
            r#"signed POST /api/v5/trade/amend-order {"instId":"BTC-USDT-SWAP","clOrdId":"deadbeef17","newSz":"2.00"}"#,
            r#"signed POST /api/v5/trade/amend-algos {"instId":"BTC-USDT-SWAP","algoClOrdId":"abWS00A3k3x9q2mCLTP1R12","newSlTriggerPx":"58100.0","newSlOrdPx":"-1"}"#,
            r#"signed POST /api/v5/trade/amend-algos {"instId":"BTC-USDT-SWAP","algoClOrdId":"westWk3x9q2m7d1p4a42","newSz":"2.00","newSlTriggerPx":"57600.0","newSlOrdPx":"57000.0"}"#,
            r#"signed POST /api/v5/trade/amend-algos {"instId":"BTC-USDT-SWAP","algoClOrdId":"deadbeef18","newTpTriggerPx":"61500.0","newTpOrdPx":"62100.0"}"#,
        ],
    );
    golden(
        &untimed(&out),
        &[
            r#"{"new_price":60100.0,"new_qty":0.02,"order_client_id":"deadbeef17","type":"OrderModified","venue_order_id":"7001"}"#,
            r#"{"error":{"id":12023209258547266725,"params":[{"text":"Parameter sz error"}]},"order_client_id":"deadbeef17","type":"OrderModifyRejected"}"#,
            r#"{"new_price":58100.0,"new_qty":null,"order_client_id":"abWS00A3k3x9q2mCLTP1R12","type":"OrderModified","venue_order_id":"A2"}"#,
            r#"{"new_price":null,"new_qty":0.02,"new_trigger_price":57600.0,"order_client_id":"westWk3x9q2m7d1p4a42","type":"OrderModified","venue_order_id":"A3"}"#,
            r#"{"new_price":62100.0,"new_qty":null,"order_client_id":"deadbeef18","type":"OrderModified","venue_order_id":"A4"}"#,
        ],
    );
}

/// The active confirm asks the regular book by `clOrdId`, then the algo book by `algoClOrdId`; a row found is read
/// under the id it was asked about, and absent on both is the "venue confirms absent" reject.
#[test]
fn the_confirm_asks_by_clordid_then_algoclordid() {
    let wire = Wire::answering([
        ok(json!({"ordId": "7001", "clOrdId": V1, "instId": SWAP, "state": "live",
            "fillSz": "0.5", "tradeId": "880001", "uTime": "1700000000401"})),
        absent(),
        ok(json!({"algoId": "A2", "algoClOrdId": V2, "instId": SWAP, "ordType": "conditional",
            "state": "effective", "uTime": "1700000000402"})),
        absent(),
        absent(),
    ]);
    let rest = okx_perp(&fixture(), wire.clone());
    let out: Vec<Event> = [V1, V2, ARM]
        .iter()
        .flat_map(|id| VenueRest::confirm_order(&rest, key(id), &table(), AT + 400))
        .collect();
    golden(
        &wire.sent(),
        &[
            r#"requery GET /api/v5/trade/order?instId=BTC-USDT-SWAP&clOrdId=deadbeef17"#,
            r#"requery GET /api/v5/trade/order?instId=BTC-USDT-SWAP&clOrdId=abWS00A3k3x9q2mCLTP1R12"#,
            r#"requery GET /api/v5/trade/order-algo?algoClOrdId=abWS00A3k3x9q2mCLTP1R12"#,
            r#"requery GET /api/v5/trade/order?instId=BTC-USDT-SWAP&clOrdId=westWk3x9q2m7d1p4a42"#,
            r#"requery GET /api/v5/trade/order-algo?algoClOrdId=westWk3x9q2m7d1p4a42"#,
        ],
    );
    golden(
        &events(&out),
        &[
            r#"{"type":"OrderAccepted","order_client_id":"deadbeef17","venue_order_id":"7001","timestamp":1700000000400}"#,
            r#"{"type":"OrderAccepted","order_client_id":"abWS00A3k3x9q2mCLTP1R12","venue_order_id":"A2","timestamp":1700000000400}"#,
            r#"{"type":"OrderTriggered","order_client_id":"abWS00A3k3x9q2mCLTP1R12","timestamp":1700000000402}"#,
            r#"{"type":"OrderRejected","order_client_id":"westWk3x9q2m7d1p4a42","timestamp":1700000000400,"error":{"id":14921216123153743212}}"#,
        ],
    );
}

/// The key -> instrument map (`OrderClientIdSymbols`, taught at submit and by a restored order): a cancel and a
/// confirm of a foreign order go on its own `instId`, an order the router never saw on the mounted one, through the
/// router's doors as the exec thread's.
#[test]
fn the_router_signs_an_order_on_the_instrument_its_id_was_taught() {
    let wire = Wire::answering([
        ok(json!({"clOrdId": V1, "ordId": "7301", "sCode": "0", "sMsg": ""})),
        ok(json!({"clOrdId": V1, "ordId": "7301", "sCode": "0", "sMsg": ""})),
        ok(json!({"clOrdId": ARM, "ordId": "7302", "sCode": "0", "sMsg": ""})),
        ok(json!({"clOrdId": V2, "ordId": "7303", "sCode": "0", "sMsg": ""})),
        ok(
            json!({"ordId": "7301", "clOrdId": V1, "instId": ETH, "state": "live", "uTime": "1700000000601"}),
        ),
    ]);
    let ids = Arc::new(OrderClientIdSymbols::default());
    let btc = SymbolProperties { tick_size: 0.1, step_size: 0.01, ..Default::default() };
    let eth = SymbolProperties { tick_size: 0.01, step_size: 0.01, ..Default::default() };
    let factory_wire = wire.clone();
    let make: ClientFactory<VenueRestOkx<Wire>> = Box::new(move |instrument: &str| {
        Ok(client_on(&instrument.to_uppercase(), eth, 0.1, factory_wire.clone()))
    });
    let mounted = client_on(SWAP, btc, 0.01, wire.clone());
    let router = VenueRestPerSymbol::new(SWAP, mounted, make, Arc::clone(&ids), refused_no_client);
    ids.adopt(&[RestoredOrder::new(key(ARM), ETH)]);
    let foreign = OrderRequest {
        symbol: ETH.into(),
        price: Some(2500.126),
        ..order(V1, OrderType::Limit, 1, 1.239)
    };
    let sessions = table();
    let mut out = VenueRest::submit_order(&router, &foreign, &table());
    let acks: Vec<String> = [V1, ARM, V2]
        .iter()
        .map(|id| format!("{id}: {:?}", VenueRest::cancel_order(&router, key(id), &sessions)))
        .collect();
    out.extend(VenueRest::confirm_order(&router, key(V1), &sessions, AT + 600));
    golden(
        &wire.sent(),
        &[
            r#"signed POST /api/v5/trade/order {"instId":"ETH-USDT-SWAP","tdMode":"cross","side":"buy","ordType":"limit","sz":"12.39","clOrdId":"deadbeef17","posSide":"net","reduceOnly":false,"px":"2500.12"}"#,
            r#"signed POST /api/v5/trade/cancel-order {"instId":"ETH-USDT-SWAP","clOrdId":"deadbeef17"}"#,
            r#"signed POST /api/v5/trade/cancel-order {"instId":"ETH-USDT-SWAP","clOrdId":"westWk3x9q2m7d1p4a42"}"#,
            r#"signed POST /api/v5/trade/cancel-order {"instId":"BTC-USDT-SWAP","clOrdId":"abWS00A3k3x9q2mCLTP1R12"}"#,
            r#"requery GET /api/v5/trade/order?instId=ETH-USDT-SWAP&clOrdId=deadbeef17"#,
        ],
    );
    golden(
        &acks,
        &[
            r#"deadbeef17: Ok(Requested)"#,
            r#"westWk3x9q2m7d1p4a42: Ok(Requested)"#,
            r#"abWS00A3k3x9q2mCLTP1R12: Ok(Requested)"#,
        ],
    );
    golden(
        &events(&out),
        &[
            r#"{"type":"OrderSubmitted","order_client_id":"deadbeef17","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"deadbeef17","venue_order_id":"7301","timestamp":1700000000000}"#,
            r#"{"type":"OrderAccepted","order_client_id":"deadbeef17","venue_order_id":"7301","timestamp":1700000000600}"#,
        ],
    );
    golden(&ids.take_touched(), &[r#"ETH-USDT-SWAP"#]);
}

fn client_on(
    instrument: &str,
    properties: SymbolProperties,
    ct_val: f64,
    wire: Wire,
) -> VenueRestOkx<Wire> {
    VenueRestOkx {
        signer: vike_okx::test_support::signer(),
        transport: wire,
        base_url: "https://stub".into(),
        symbol: instrument.to_string(),
        properties,
        ct_val,
        leverage: 2.0,
        broker_code: None,
        sessions: vike_order_sessions::test_support::table(),
    }
}

// ---- parse: what the venue's answers become --------------------------------------------------------------

fn ct_val(instrument: &str) -> Option<f64> {
    match instrument {
        SWAP => Some(0.01),
        ETH => Some(0.1),
        _ => None,
    }
}

/// The private `orders` push: ours by `clOrdId`, a fired stop's child by the stop's `algoClOrdId`, a hand order's
/// empty id, a refused row, a failed modify, and a MARGIN row (not ours) dropped.
#[test]
fn the_orders_push_files_each_row_under_its_id() {
    let frame = json!({"arg": {"channel": "orders", "instType": "ANY"}, "data": [
        {"instType": "SWAP", "instId": SWAP, "ordId": "7001", "clOrdId": V1, "algoClOrdId": "",
            "state": "live", "side": "sell", "px": "60000", "sz": "1.5", "fillSz": "0", "tradeId": "",
            "uTime": "1700000000101", "code": "0", "msg": "", "amendResult": ""},
        {"instType": "SWAP", "instId": SWAP, "ordId": "7002", "clOrdId": V2, "algoClOrdId": "",
            "state": "partially_filled", "side": "buy", "sz": "2", "accFillSz": "1", "fillSz": "1",
            "fillPx": "60010.5", "fillFee": "-0.12", "fillFeeCcy": "USDT", "tradeId": "880001", "execType": "M",
            "fillTime": "1700000000102", "fillMarkPx": "60011", "posSide": "net"},
        {"instType": "SWAP", "instId": ETH, "ordId": "7003", "clOrdId": ARM, "algoClOrdId": "",
            "state": "filled", "side": "sell", "sz": "3", "accFillSz": "3", "fillSz": "3", "fillPx": "2500.5",
            "fillFee": "-0.03", "fillFeeCcy": "USDT", "tradeId": "990001", "execType": "T",
            "fillTime": "1700000000103"},
        {"instType": "SWAP", "instId": SWAP, "ordId": "7004", "clOrdId": "deadbeef19", "algoClOrdId": "",
            "state": "canceled", "cancelSource": "31", "uTime": "1700000000104"},
        {"instType": "SWAP", "instId": SWAP, "ordId": "7005", "clOrdId": "O4038740198576748544",
            "algoClOrdId": "deadbeef20", "state": "live", "uTime": "1700000000105"},
        {"instType": "SWAP", "instId": SWAP, "ordId": "7005", "clOrdId": "O4038740198576748544",
            "algoClOrdId": "deadbeef20", "state": "filled", "side": "sell", "sz": "1", "accFillSz": "1",
            "fillSz": "1", "fillPx": "59000", "fillFee": "-0.3", "fillFeeCcy": "USDT", "tradeId": "880002",
            "execType": "T", "fillTime": "1700000000106"},
        {"instType": "SWAP", "instId": SWAP, "ordId": "7006", "clOrdId": "", "algoClOrdId": "",
            "state": "live", "uTime": "1700000000107"},
        {"instType": "SWAP", "instId": SWAP, "ordId": "7007", "clOrdId": "deadbeef21", "algoClOrdId": "",
            "state": "", "code": "51008", "msg": "Order failed. Insufficient USDT margin in account",
            "uTime": "1700000000108"},
        {"instType": "SWAP", "instId": SWAP, "ordId": "7001", "clOrdId": V1, "algoClOrdId": "",
            "state": "live", "amendResult": "-1", "px": "60000", "sz": "1.5", "msg": "amend failed",
            "uTime": "1700000000109"},
        {"instType": "MARGIN", "instId": "BTC-USDT", "ordId": "7008", "clOrdId": "deadbeef22",
            "state": "live", "uTime": "1700000000110"}
    ]});
    let out = map_okx_perp_by_instrument(&frame, vike_model::Venue::Okx, SWAP, ct_val, &table());
    golden(
        &events(&out),
        &[
            r#"{"type":"OrderAccepted","order_client_id":"deadbeef17","venue_order_id":"7001","timestamp":1700000000101}"#,
            r#"{"type":"FillEvent","trade_id":"880001","order_client_id":"abWS00A3k3x9q2mCLTP1R12","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.01,"last_price":60010.5,"commission":0.12,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000102,"mark_price":60011.0,"position_side":"BOTH"}"#,
            r#"{"type":"OrderPartiallyFilled","order_client_id":"abWS00A3k3x9q2mCLTP1R12","fill":{"trade_id":"880001","order_client_id":"abWS00A3k3x9q2mCLTP1R12","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.01,"last_price":60010.5,"commission":0.12,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000102,"mark_price":60011.0,"position_side":"BOTH"},"timestamp":1700000000102}"#,
            r#"{"type":"FillEvent","trade_id":"ETH-USDT-SWAP:990001","order_client_id":"westWk3x9q2m7d1p4a42","venue":"okx","symbol":"ETH-USDT-SWAP","side":-1,"last_qty":0.30000000000000004,"last_price":2500.5,"commission":0.03,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000103,"mark_price":null,"position_side":"BOTH"}"#,
            r#"{"type":"OrderFilled","order_client_id":"westWk3x9q2m7d1p4a42","fill":{"trade_id":"ETH-USDT-SWAP:990001","order_client_id":"westWk3x9q2m7d1p4a42","venue":"okx","symbol":"ETH-USDT-SWAP","side":-1,"last_qty":0.30000000000000004,"last_price":2500.5,"commission":0.03,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000103,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000103}"#,
            r#"{"type":"OrderCanceled","order_client_id":"deadbeef19","timestamp":1700000000104,"cause":"post_only"}"#,
            r#"{"type":"FillEvent","trade_id":"880002","order_client_id":"deadbeef20","venue":"okx","symbol":"BTC-USDT-SWAP","side":-1,"last_qty":0.01,"last_price":59000.0,"commission":0.3,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000106,"mark_price":null,"position_side":"BOTH"}"#,
            r#"{"type":"OrderFilled","order_client_id":"deadbeef20","fill":{"trade_id":"880002","order_client_id":"deadbeef20","venue":"okx","symbol":"BTC-USDT-SWAP","side":-1,"last_qty":0.01,"last_price":59000.0,"commission":0.3,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000106,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000106}"#,
            r#"{"type":"OrderAccepted","order_client_id":"","venue_order_id":"7006","timestamp":1700000000107}"#,
            r#"{"type":"OrderRejected","order_client_id":"deadbeef21","timestamp":1700000000108,"error":{"id":12023209258547266725,"params":[{"text":"Order failed. Insufficient USDT margin in account"}]}}"#,
            r#"{"type":"OrderModified","order_client_id":"deadbeef17","venue_order_id":null,"new_qty":0.015,"new_price":60000.0,"timestamp":1700000000109}"#,
            r#"{"type":"OrderModifyRejected","order_client_id":"deadbeef17","timestamp":1700000000109,"error":{"id":12023209258547266725,"params":[{"text":"amend failed"}]}}"#,
        ],
    );
}

/// The business socket's `orders-algo` and `algo-advance` pushes: a stop's own state under its `algoClOrdId`; a hand
/// stop (no id) and a non-trailing `algo-advance` row map to nothing.
#[test]
fn the_algo_pushes_file_each_stop_under_its_algoclordid() {
    let algo = json!({"arg": {"channel": "orders-algo", "instType": "ANY"}, "data": [
        {"instId": SWAP, "algoId": "A1", "algoClOrdId": V1, "ordType": "conditional", "state": "effective",
            "ordIdList": ["7201"], "uTime": "1700000000201"},
        {"instId": SWAP, "algoId": "A2", "algoClOrdId": V2, "ordType": "conditional", "state": "canceled",
            "uTime": "1700000000202"},
        {"instId": SWAP, "algoId": "A3", "algoClOrdId": ARM, "ordType": "conditional", "state": "order_failed",
            "failCode": "51169", "uTime": "1700000000203"},
        {"instId": SWAP, "algoId": "A4", "algoClOrdId": "deadbeef22", "ordType": "conditional", "state": "live",
            "uTime": "1700000000204"},
        {"instId": SWAP, "algoId": "A5", "algoClOrdId": "", "ordType": "conditional", "state": "canceled",
            "uTime": "1700000000205"}
    ]});
    let advance = json!({"arg": {"channel": "algo-advance", "instType": "ANY"}, "data": [
        {"instId": SWAP, "algoId": "A6", "algoClOrdId": "deadbeef23", "ordType": "move_order_stop",
            "state": "canceled", "uTime": "1700000000206"},
        {"instId": SWAP, "algoId": "A7", "algoClOrdId": "deadbeef24", "ordType": "iceberg",
            "state": "canceled", "uTime": "1700000000207"}
    ]});
    let mut out = map_okx_algo_frame(&algo, &table());
    out.extend(map_okx_algo_frame(&advance, &table()));
    golden(
        &events(&out),
        &[
            r#"{"type":"OrderTriggered","order_client_id":"deadbeef17","timestamp":1700000000201}"#,
            r#"{"type":"OrderCanceled","order_client_id":"abWS00A3k3x9q2mCLTP1R12","timestamp":1700000000202,"cause":"venue"}"#,
            r#"{"type":"OrderCanceled","order_client_id":"westWk3x9q2m7d1p4a42","timestamp":1700000000203,"error":{"id":13071865096670067220,"params":[{"text":"51169"}]},"cause":"refused"}"#,
            r#"{"type":"OrderCanceled","order_client_id":"deadbeef23","timestamp":1700000000206,"cause":"venue"}"#,
        ],
    );
}

/// The reconnect replays: an order row names its fills (whose own `clOrdId` is `"0"`) by `clOrdId`, a fired stop's
/// child by `algoClOrdId`; the algo history replays the stops that ended.
#[test]
fn the_replays_file_each_order_under_its_id() {
    let orders = json!([
        {"ordId": "o1", "clOrdId": V1, "algoClOrdId": "", "state": "filled", "uTime": "1700000000301"},
        {"ordId": "o2", "clOrdId": V2, "algoClOrdId": "", "state": "canceled", "cancelSource": "1",
            "uTime": "1700000000302"},
        {"ordId": "o3", "clOrdId": "O4038740198576748544", "algoClOrdId": "deadbeef20", "state": "filled",
            "uTime": "1700000000303"},
        {"ordId": "o4", "clOrdId": "", "algoClOrdId": "", "state": "canceled", "uTime": "1700000000304"}
    ]);
    let fill = |trade: &str, order: &str, px: &str, sz: &str, side: &str, sub: &str, ts: &str| {
        json!({"tradeId": trade, "ordId": order, "clOrdId": "0", "fillPx": px, "fillSz": sz, "side": side,
            "fee": "-0.06", "feeCcy": "USDT", "execType": "T", "subType": sub, "ts": ts})
    };
    let fill_rows = json!([
        fill("t2", "o1", "60001", "1", "buy", "1", "1700000000312"),
        fill("t1", "o1", "60000", "2", "buy", "1", "1700000000311"),
        fill("t3", "o3", "59000", "1", "sell", "6", "1700000000313"),
        fill("t4", "o1", "50000", "1", "sell", "100", "1700000000314")
    ]);
    let algo_rows = json!([
        {"algoId": "A1", "algoClOrdId": V1, "state": "canceled", "uTime": "1700000000321"},
        {"algoId": "A2", "algoClOrdId": V2, "state": "order_failed", "failCode": "51169", "uTime": "1700000000322"},
        {"algoId": "A3", "algoClOrdId": ARM, "state": "effective", "uTime": "1700000000323"}
    ]);
    let mut out =
        map_okx_history(&orders, &fill_rows, vike_model::Venue::Okx, SWAP, 0.01, &table());
    out.extend(map_okx_algo_history(&algo_rows, &table()));
    golden(
        &events(&out),
        &[
            r#"{"type":"FillEvent","trade_id":"t1","order_client_id":"deadbeef17","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.02,"last_price":60000.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000311,"mark_price":null,"position_side":"BOTH"}"#,
            r#"{"type":"OrderPartiallyFilled","order_client_id":"deadbeef17","fill":{"trade_id":"t1","order_client_id":"deadbeef17","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.02,"last_price":60000.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000311,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000311}"#,
            r#"{"type":"FillEvent","trade_id":"t2","order_client_id":"deadbeef17","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.01,"last_price":60001.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000312,"mark_price":null,"position_side":"BOTH"}"#,
            r#"{"type":"OrderFilled","order_client_id":"deadbeef17","fill":{"trade_id":"t2","order_client_id":"deadbeef17","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.01,"last_price":60001.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000312,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000312}"#,
            r#"{"type":"OrderCanceled","order_client_id":"abWS00A3k3x9q2mCLTP1R12","timestamp":1700000000302,"cause":"closed_during_gap"}"#,
            r#"{"type":"FillEvent","trade_id":"t3","order_client_id":"deadbeef20","venue":"okx","symbol":"BTC-USDT-SWAP","side":-1,"last_qty":0.01,"last_price":59000.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000313,"mark_price":null,"position_side":"BOTH"}"#,
            r#"{"type":"OrderFilled","order_client_id":"deadbeef20","fill":{"trade_id":"t3","order_client_id":"deadbeef20","venue":"okx","symbol":"BTC-USDT-SWAP","side":-1,"last_qty":0.01,"last_price":59000.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1700000000313,"mark_price":null,"position_side":"BOTH"},"timestamp":1700000000313}"#,
            r#"{"type":"OrderCanceled","order_client_id":"","timestamp":1700000000304,"cause":"closed_during_gap"}"#,
            r#"{"type":"OrderCanceled","order_client_id":"deadbeef17","timestamp":1700000000321,"cause":"venue"}"#,
            r#"{"type":"OrderCanceled","order_client_id":"abWS00A3k3x9q2mCLTP1R12","timestamp":1700000000322,"error":{"id":13071865096670067220,"params":[{"text":"51169"}]},"cause":"refused"}"#,
        ],
    );
}

/// The reconcile reads: an open order by `clOrdId` (a fired stop's resting child by the stop's `algoClOrdId`), a
/// resting stop by `algoClOrdId`, a fill by its row's `clOrdId` until the fired-stop join renames the child's;
/// a hand order's empty id is no id.
#[test]
fn the_reconcile_reads_name_each_row_by_its_id() {
    let pending = json!([
        {"instId": SWAP, "ordId": "7001", "clOrdId": V1, "algoClOrdId": "", "side": "sell", "ordType": "limit",
            "px": "60000", "sz": "1.5", "accFillSz": "0", "avgPx": "", "state": "live", "uTime": "1700000000701"},
        {"instId": SWAP, "ordId": "7200", "clOrdId": "O4038740198576748544", "algoClOrdId": V2, "side": "sell",
            "ordType": "limit", "px": "57000", "sz": "1", "accFillSz": "0", "avgPx": "", "state": "live",
            "uTime": "1700000000702"},
        {"instId": SWAP, "ordId": "7006", "clOrdId": "", "algoClOrdId": "", "side": "buy", "ordType": "limit",
            "px": "50000", "sz": "1", "accFillSz": "0", "avgPx": "", "state": "live", "uTime": "1700000000703"}
    ]);
    let algo_pending = json!([
        {"instId": SWAP, "algoId": "A3", "algoClOrdId": ARM, "side": "sell", "ordType": "conditional",
            "sz": "1", "state": "live", "slTriggerPx": "58000", "slOrdPx": "-1", "uTime": "1700000000704"},
        {"instId": SWAP, "algoId": "A8", "algoClOrdId": "", "side": "sell", "ordType": "conditional",
            "sz": "1", "state": "live", "slTriggerPx": "57000", "slOrdPx": "-1", "uTime": "1700000000705"}
    ]);
    let fill = |trade: &str, order: &str, id: &str| {
        json!({"instId": SWAP, "tradeId": trade, "ordId": order, "clOrdId": id, "fillPx": "60000",
            "fillSz": "1", "side": "buy", "fee": "-0.06", "feeCcy": "USDT", "execType": "M", "subType": "1",
            "ts": "1700000000711"})
    };
    let fill_rows = json!([
        fill("t1", "7001", V1),
        fill("t2", "7200", "O4038740198576748544"),
        fill("t3", "7006", "")
    ]);
    let fired = json!([{"algoId": "A2", "algoClOrdId": V2, "state": "effective", "ordIdList": ["7200"],
        "ordId": "7200"}]);
    let mut out = parse_orders_pending(&pending.to_string(), 0.01, &table()).unwrap();
    out.extend(parse_algo_pending(&algo_pending.to_string(), 0.01, &table()).unwrap());
    let mut read = parse_fills(&fill_rows.to_string(), 0.01, &table()).unwrap();
    let before = fills(&read);
    name_algo_children(&mut read, &parse_algo_children(&fired.to_string(), &table()).unwrap());
    golden(
        &reports(&out),
        &[
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","venue_order_id":"7001","order_client_id":"deadbeef17","side":-1,"order_type":"limit","qty":0.015,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1700000000701,"price":60000.0}"#,
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","venue_order_id":"7200","order_client_id":"abWS00A3k3x9q2mCLTP1R12","side":-1,"order_type":"limit","qty":0.01,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1700000000702,"price":57000.0}"#,
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","venue_order_id":"7006","order_client_id":null,"side":1,"order_type":"limit","qty":0.01,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1700000000703,"price":50000.0}"#,
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","venue_order_id":"A3","order_client_id":"westWk3x9q2m7d1p4a42","side":-1,"order_type":"stop","qty":0.01,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1700000000704,"trigger_price":58000.0}"#,
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","venue_order_id":"A8","order_client_id":null,"side":-1,"order_type":"stop","qty":0.01,"filled_qty":0.0,"average_price":0.0,"status":"ACCEPTED","timestamp":1700000000705,"trigger_price":57000.0}"#,
        ],
    );
    golden(
        &before,
        &[
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","trade_id":"t1","venue_order_id":"7001","order_client_id":"deadbeef17","side":1,"last_qty":0.01,"last_price":60000.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000711}"#,
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","trade_id":"t2","venue_order_id":"7200","order_client_id":"O4038740198576748544","side":1,"last_qty":0.01,"last_price":60000.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000711}"#,
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","trade_id":"t3","venue_order_id":"7006","order_client_id":null,"side":1,"last_qty":0.01,"last_price":60000.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000711}"#,
        ],
    );
    golden(
        &fills(&read),
        &[
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","trade_id":"t1","venue_order_id":"7001","order_client_id":"deadbeef17","side":1,"last_qty":0.01,"last_price":60000.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000711}"#,
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","trade_id":"t2","venue_order_id":"7200","order_client_id":"abWS00A3k3x9q2mCLTP1R12","side":1,"last_qty":0.01,"last_price":60000.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000711}"#,
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","trade_id":"t3","venue_order_id":"7006","order_client_id":null,"side":1,"last_qty":0.01,"last_price":60000.0,"commission":0.06,"commission_asset":"USDT","liquidity_side":"maker","timestamp":1700000000711}"#,
        ],
    );
}

macro_rules! captured {
    ($path:literal) => {
        serde_json::from_str::<Value>(include_str!(concat!("../fixtures/", $path))).unwrap()
    };
}

/// The frames captured on the demo account, through every decoder that reads an id.
#[test]
fn the_captured_frames_parse_as_today() {
    let mut out = Vec::new();
    for frame in [
        captured!("algo/ws_orders_child_live.json"),
        captured!("algo/ws_orders_child_filled.json"),
        captured!("algo/ws_orders_child_canceled.json"),
        captured!("algo/ws_orders_ordinary_filled.json"),
        captured!("orders_channel/market_buy_live.json"),
        captured!("orders_channel/market_buy_filled.json"),
    ] {
        out.extend(map_okx_perp_by_instrument(
            &frame,
            vike_model::Venue::Okx,
            SWAP,
            ct_val,
            &table(),
        ));
    }
    for frame in [
        captured!("algo/ws_orders_algo_effective.json"),
        captured!("algo/ws_orders_algo_canceled_by_us.json"),
        captured!("algo/ws_orders_algo_order_failed.json"),
    ] {
        out.extend(map_okx_algo_frame(&frame, &table()));
    }
    let history = captured!("algo/rest_orders_history.json");
    let fill_rows = captured!("algo/rest_fills.json");
    out.extend(map_okx_history(
        &history["data"],
        &fill_rows["data"],
        vike_model::Venue::Okx,
        SWAP,
        0.01,
        &table(),
    ));
    let ended = captured!("algo/rest_orders_algo_history_mixed.json");
    out.extend(map_okx_algo_history(&ended["data"], &table()));
    let mut read = parse_fills(&fill_rows["data"].to_string(), 0.01, &table()).unwrap();
    let fired = captured!("algo/rest_orders_algo_history_effective.json");
    name_algo_children(
        &mut read,
        &parse_algo_children(&fired["data"].to_string(), &table()).unwrap(),
    );
    golden(
        &events(&out),
        &[
            r#"{"type":"FillEvent","trade_id":"4540556207","order_client_id":"b7okxtsb","venue":"okx","symbol":"BTC-USDT-SWAP","side":-1,"last_qty":0.0001,"last_price":80200.0,"commission":0.00401,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1792866237442,"mark_price":80239.91,"position_side":"BOTH"}"#,
            r#"{"type":"OrderFilled","order_client_id":"b7okxtsb","fill":{"trade_id":"4540556207","order_client_id":"b7okxtsb","venue":"okx","symbol":"BTC-USDT-SWAP","side":-1,"last_qty":0.0001,"last_price":80200.0,"commission":0.00401,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1792866237442,"mark_price":80239.91,"position_side":"BOTH"},"timestamp":1792866237442}"#,
            r#"{"type":"OrderCanceled","order_client_id":"b7okxtsi","timestamp":1792866740993,"cause":"reduce_only"}"#,
            r#"{"type":"FillEvent","trade_id":"4540553530","order_client_id":"b7okxtsa","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.0001,"last_price":80252.0,"commission":0.0040126,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1792866181833,"mark_price":80278.21,"position_side":"BOTH"}"#,
            r#"{"type":"OrderFilled","order_client_id":"b7okxtsa","fill":{"trade_id":"4540553530","order_client_id":"b7okxtsa","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.0001,"last_price":80252.0,"commission":0.0040126,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1792866181833,"mark_price":80278.21,"position_side":"BOTH"},"timestamp":1792866181833}"#,
            r#"{"type":"OrderAccepted","order_client_id":"b97025411okb","venue_order_id":"4048464773758496769","timestamp":1793156052362}"#,
            r#"{"type":"FillEvent","trade_id":"4550131582","order_client_id":"b97025411okb","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.0001,"last_price":80911.64,"commission":0.004045582,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1793156052362,"mark_price":80930.68,"position_side":"BOTH"}"#,
            r#"{"type":"OrderFilled","order_client_id":"b97025411okb","fill":{"trade_id":"4550131582","order_client_id":"b97025411okb","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.0001,"last_price":80911.64,"commission":0.004045582,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1793156052362,"mark_price":80930.68,"position_side":"BOTH"},"timestamp":1793156052362}"#,
            r#"{"type":"OrderTriggered","order_client_id":"b7okxtsb","timestamp":1792866237441}"#,
            r#"{"type":"OrderCanceled","order_client_id":"b7okxtsd","timestamp":1792866477861,"cause":"venue"}"#,
            r#"{"type":"OrderCanceled","order_client_id":"b7okxtsk","timestamp":1792866798204,"error":{"id":13071865096670067220,"params":[{"text":"51169"}]},"cause":"refused"}"#,
            r#"{"type":"FillEvent","trade_id":"4540556207","order_client_id":"b7okxtsb","venue":"okx","symbol":"BTC-USDT-SWAP","side":-1,"last_qty":0.0001,"last_price":80200.0,"commission":0.00401,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1792866237450,"mark_price":80239.91,"position_side":"BOTH"}"#,
            r#"{"type":"OrderFilled","order_client_id":"b7okxtsb","fill":{"trade_id":"4540556207","order_client_id":"b7okxtsb","venue":"okx","symbol":"BTC-USDT-SWAP","side":-1,"last_qty":0.0001,"last_price":80200.0,"commission":0.00401,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1792866237450,"mark_price":80239.91,"position_side":"BOTH"},"timestamp":1792866237450}"#,
            r#"{"type":"FillEvent","trade_id":"4540553530","order_client_id":"b7okxtsa","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.0001,"last_price":80252.0,"commission":0.0040126,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1792866181833,"mark_price":80278.21,"position_side":"BOTH"}"#,
            r#"{"type":"OrderFilled","order_client_id":"b7okxtsa","fill":{"trade_id":"4540553530","order_client_id":"b7okxtsa","venue":"okx","symbol":"BTC-USDT-SWAP","side":1,"last_qty":0.0001,"last_price":80252.0,"commission":0.0040126,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1792866181833,"mark_price":80278.21,"position_side":"BOTH"},"timestamp":1792866181833}"#,
            r#"{"type":"OrderCanceled","order_client_id":"b7okxstopg2","timestamp":1792832585884,"error":{"id":13071865096670067220,"params":[{"text":"51169"}]},"cause":"refused"}"#,
            r#"{"type":"OrderCanceled","order_client_id":"b7okxtse","timestamp":1792866491258,"cause":"venue"}"#,
            r#"{"type":"OrderCanceled","order_client_id":"b7okxtsd","timestamp":1792866477861,"cause":"venue"}"#,
        ],
    );
    golden(
        &fills(&read),
        &[
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","trade_id":"4540556207","venue_order_id":"4038740198699216897","order_client_id":"b7okxtsb","side":-1,"last_qty":0.0001,"last_price":80200.0,"commission":0.00401,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1792866237450}"#,
            r#"{"venue":"okx","symbol":"BTC-USDT-SWAP","trade_id":"4540553530","venue_order_id":"4038738332804362241","order_client_id":"b7okxtsa","side":1,"last_qty":0.0001,"last_price":80252.0,"commission":0.0040126,"commission_asset":"USDT","liquidity_side":"taker","timestamp":1792866181833}"#,
        ],
    );
}
