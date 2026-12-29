//! Margin-mode step-2 LIVE demo smoke — proves the OKX un-hardcode against the real venue
//! (simulated-trading): rests a tiny far-from-market limit BUY with a NON-default requested
//! mode (`margin_mode: Some(Isolated)` → `tdMode:"isolated"`), asserts the venue ACCEPTS it,
//! reads the resting order back off `/api/v5/trade/orders-pending` to pin that the venue
//! itself reports `tdMode == "isolated"` (not just that our request said so), then cancels.
//! Never fills (price is ~50% below market).
//!
//!     cargo test -p vike-okx --test okx_smokes -- --ignored --nocapture okx_margin_mode_smoke::
//!
//! Double-gated exactly like every other `*_smoke.rs` in this crate (network + the default
//! DEMO account's creds + passphrase via `vike_secrets::smoke_directory`; self-skips with a
//! `tracing::warn!` when absent — see `okx_perp_smoke.rs` / `okx_reconcile_smoke.rs`).
//! The offline byte-identity twins (unset ≡ pre-flip golden bytes, Cash denied without a wire
//! call) live in `execution/rest/mod.rs::margin_mode_tests` and `tests/offline/r6_okx_parity.rs`.

use serde_json::json;
use std::assert_matches;

use crate::demo_credentials::load_demo_credentials;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::transport::json::RestTransportJson;
use vike_model::MarginMode;
use vike_model::events::Event;
use vike_model::now_ms;
use vike_model::orders::client_id::with_order_table;
use vike_okx::execution::rest::{
    PATH_INSTRUMENTS, PATH_ORDERS_PENDING, VenueRestOkx, parse_okx_perp_instruments,
};
use vike_okx::signer::OkxV5Signer;
use vike_okx::test_support::demo_net;
use vike_okx::transport::client::rest_transport;
use vike_okx::transport::client::unwrap_okx;
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "BTC-USDT-SWAP";

#[test]
#[ignore = "network + demo creds — run manually (see module doc)"]
fn okx_isolated_margin_order_rests_and_cancels() {
    vike_log::test_init();
    let Some(creds) = load_demo_credentials() else { return };
    assert!(creds.passphrase.is_some(), "OKX needs the API passphrase");

    let transport =
        rest_transport(true).with_rate_gate(vike_okx::transport::ratelimit::rest_rate_gate()); // demo: x-simulated-trading: 1
    let info = transport
        .public(
            &demo_net().rest,
            PATH_INSTRUMENTS,
            &[("instType", "SWAP".into()), ("instId", SYMBOL.into())],
        )
        .expect("public instruments");
    let instrument = parse_okx_perp_instruments(
        &unwrap_okx(info).map(|d| json!({ "data": d })).expect("instruments data"),
    )[SYMBOL]
        .clone();

    let rest = VenueRestOkx {
        signer: OkxV5Signer::new(&creds, now_ms),
        transport: rest_transport(true)
            .with_rate_gate(vike_okx::transport::ratelimit::rest_rate_gate()),
        base_url: demo_net().rest,
        symbol: SYMBOL.to_string(),
        properties: instrument.properties,
        ct_val: instrument.ct_val,
        leverage: 2.0,
        broker_code: None,
        sessions: vike_order_sessions::test_support::table(),
    };
    let mark = rest.last_price().expect("ticker");

    // one contract's worth of BASE, ~50% below market → rests, never fills
    let leg_base = instrument.properties.min_qty * instrument.ct_val;
    let px = mark * 0.5;
    let order_client_id = format!("vtMgnIso{}", now_ms() % 100_000_000);
    let mut req: vike_model::OrderRequest = with_order_table(&table(), || {
        serde_json::from_value(json!({
            "order_client_id": order_client_id, "venue": "okx", "symbol": SYMBOL,
            "side": 1, "qty": leg_base, "order_type": "limit", "price": px, "ts": now_ms()
        }))
        .unwrap()
    });
    req.margin_mode = Some(MarginMode::Isolated); // THE non-default mode under test

    let events = rest.submit_order(&req, &table());
    tracing::info!(target: "vike_okx", "submit events: {events:?}");
    assert_eq!(events.len(), 2, "{events:?}");
    assert_matches!(events[0], Event::OrderSubmitted(_));
    match &events[1] {
        Event::OrderAccepted(a) => {
            tracing::info!(target: "vike_okx", "ACCEPTED isolated order: venue_order_id={:?}", a.venue_order_id);
        }
        Event::OrderRejected(r) => {
            panic!("venue rejected the isolated-mode order (report, don't force): {r:?}")
        }
        other => panic!("unexpected event: {other:?}"),
    }

    // Venue-truth read-back: the resting row must carry tdMode == "isolated".
    let pending = rest
        .call_get(PATH_ORDERS_PENDING, &[("instType", json!("SWAP")), ("instId", json!(SYMBOL))])
        .expect("orders-pending");
    let row = pending
        .as_array()
        .and_then(|rows| {
            rows.iter().find(|o| {
                o.get("clOrdId").and_then(|c| c.as_str()) == Some(order_client_id.as_str())
            })
        })
        .expect("our resting order is in orders-pending")
        .clone();
    let td_mode = row.get("tdMode").and_then(|t| t.as_str()).unwrap_or("");
    tracing::info!(target: "vike_okx", "venue reports resting tdMode={td_mode}");
    assert_eq!(td_mode, "isolated", "venue must report the ISOLATED trade mode: {row}");

    rest.cancel_order(key(&order_client_id), &table()).expect("cancel");
    tracing::info!(
        target: "vike_okx",
        "okx margin-mode smoke green: isolated limit rested (venue-confirmed tdMode) -> canceled"
    );
}
