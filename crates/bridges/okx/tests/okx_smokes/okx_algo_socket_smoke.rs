//! The OKX ALGO socket on the DEMO account: log in on the BUSINESS url, subscribe `orders-algo`, place a
//! far-from-market stop, cancel it through the bridge, and see the stop's `canceled` come back on the
//! socket as `OrderCanceled` under the stop's own id. The live proof of
//! `crates/bridges/okx/src/execution/user_data.rs`'s `open_okx_user_data_websocket` on the business url and of
//! `crates/bridges/okx/src/execution/event_mapper.rs`'s `map_okx_algo_frame` over a frame the venue just sent
//! (`tests/offline/algo_channel.rs` replays the captured frames offline). It does NOT run the pump
//! thread or its resync.
//!
//!     MSYS_NO_PATHCONV=1 BOX=the CI box LANE=<pinned> just the CI box <branch> env \
//!       VIKE_SETTINGS_DIR=/var/lib/vike/settings VIKE_NO_LIVE_KEYS=true \
//!       cargo test -p vike-okx --test okx_smokes -- --ignored --nocapture okx_algo_socket_smoke::
//!
//! ORDER-PLACING (`BTC-USDT-SWAP`), DEMO ONLY: one `conditional` SELL stop at HALF the last price (it
//! cannot trigger in a smoke's lifetime) for the instrument's minimum size, `reduceOnly`; the demo
//! account is flat and the stop is cancelled before the test ends (a `Drop` guard cancels it on every
//! exit path). Gated like every `*_smoke.rs` here: the DEMO account's creds through
//! `vike_secrets::smoke_directory` (asked for `AccountTier::Demo`), a `tracing::warn!` and an early
//! return when absent; every transport is `rest_transport(true)` (the simulated-trading header)
//! and the socket url is the demo business socket (`vike_okx::test_support::demo_net`'s `business_websocket`, the
//! release's seed row). Credentials are never printed.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use crate::demo_credentials::load_demo_credentials;
use crate::demo_swap::build_rest;
use serde_json::json;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::transport::json::RestTransportJsonUreq;
use vike_bridge_core::websocket_session::user::{
    WebsocketSessionUserError, WebsocketSessionUserMessage, WebsocketSessionUserOpenOutcome,
    WebsocketSessionUserStream,
};
use vike_model::events::Event;
use vike_model::orders::client_id::with_order_table;
use vike_model::{OrderRequest, now_ms};
use vike_okx::execution::event_mapper::map_okx_algo_frame;
use vike_okx::execution::rest::VenueRestOkx;
use vike_okx::execution::user_data::open_okx_user_data_websocket;
use vike_okx::test_support::demo_net;
use vike_okx::transport::ws_auth::PING_TEXT;
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "BTC-USDT-SWAP";

type SwapRest = VenueRestOkx<RestTransportJsonUreq>;

/// Cancels the stop when dropped (idempotent: the bridge's second cancel of a cancelled stop is `Ok`).
struct CancelOnDrop<'a> {
    rest: &'a SwapRest,
    order_client_id: &'a str,
}

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.rest.cancel_order(key(self.order_client_id), &table()) {
            println!("CLEANUP: bridge cancel answered {} {}", e.code, e.msg);
        }
    }
}

/// Read the socket for up to `within`, mapping every text frame; stop at the first batch of events
/// that satisfies `done`. Returns every event seen.
fn read_until(
    ws: &mut impl WebsocketSessionUserStream,
    within: Duration,
    done: impl Fn(&[Event]) -> bool,
) -> Vec<Event> {
    let deadline = Instant::now() + within;
    let mut seen = Vec::new();
    while Instant::now() < deadline && !done(&seen) {
        match ws.recv() {
            Ok(WebsocketSessionUserMessage::Text(text)) => {
                if let Ok(frame) = serde_json::from_str::<serde_json::Value>(&text) {
                    println!("FRAME {}", frame.get("data").map_or(text.clone(), |d| d.to_string()));
                    seen.extend(map_okx_algo_frame(&frame, &table()));
                }
            }
            Ok(_) | Err(WebsocketSessionUserError::Timeout) => {}
            Err(WebsocketSessionUserError::Closed(why)) => panic!("the algo socket closed: {why}"),
        }
    }
    seen
}

#[test]
#[ignore = "network + demo creds — places + cancels a real (non-triggering) demo stop — run manually (see module doc)"]
fn okx_algo_socket_delivers_a_stops_cancel() {
    vike_log::test_init();
    let Some(creds) = load_demo_credentials() else { return };
    let Some(passphrase) = creds.passphrase.as_ref() else {
        tracing::warn!(target: "vike_okx", "SKIP: OKX_DEMO passphrase absent");
        return;
    };
    let rest = build_rest(&creds, SYMBOL);

    // --- 1. the business socket: login + subscribe `orders-algo` -------------------------------
    let stop = AtomicBool::new(false);
    let gate = vike_okx::transport::ratelimit::websocket_rate_gate();
    let business_websocket = demo_net().business_websocket;
    let mut ws = match open_okx_user_data_websocket(
        &business_websocket,
        creds.api_key.expose(),
        creds.api_secret.expose(),
        passphrase.expose(),
        now_ms,
        "orders-algo",
        "SWAP",
        &stop,
        &gate,
    ) {
        WebsocketSessionUserOpenOutcome::Ready(ws) => ws,
        WebsocketSessionUserOpenOutcome::Transport(e)
        | WebsocketSessionUserOpenOutcome::Refused(e) => {
            panic!("okx algo socket connect failed: {e}")
        }
        WebsocketSessionUserOpenOutcome::Auth(e) => panic!("okx algo socket auth failed: {e}"),
        WebsocketSessionUserOpenOutcome::Stopped => unreachable!("stop flag is never raised here"),
    };
    println!(
        "MEASURED the business socket accepted login + subscribe(orders-algo) on {business_websocket}"
    );

    // --- 2. place a far SELL stop, see its `live` on the socket (mapped to nothing) --------------
    let mark = rest.last_price().expect("ticker");
    assert!(mark > 0.0, "live mark required");
    let qty = rest.properties.min_qty * rest.ct_val;
    let order_client_id = format!("vtsock{}", now_ms() % 100_000_000);
    let request: OrderRequest = with_order_table(&table(), || {
        serde_json::from_value(json!({
        "order_client_id": order_client_id, "venue": "okx", "symbol": SYMBOL, "side": -1, "qty": qty,
        "order_type": "stop", "trigger_price": mark * 0.5, "reduce_only": true, "ts": now_ms()
    })).unwrap()
    });
    let events = VenueRest::submit_order(&rest, &request, &table());
    let _cleanup = CancelOnDrop { rest: &rest, order_client_id: &order_client_id };
    assert!(matches!(events.last(), Some(Event::OrderAccepted(_))), "the demo stop: {events:?}");
    let _ = ws.send_text(PING_TEXT);
    let live = read_until(&mut ws, Duration::from_secs(3), |_| false);
    println!("MEASURED events mapped from the stop's `live` push: {live:?}");
    assert!(live.is_empty(), "`live` maps to nothing: the REST ack accepted the stop");

    // --- 3. cancel it through the bridge; the socket pushes `canceled` --------------------------
    rest.cancel_order(key(&order_client_id), &table()).expect("the bridge cancels the stop");
    let seen = read_until(&mut ws, Duration::from_secs(10), |evs| {
        evs.iter().any(
            |e| matches!(e, Event::OrderCanceled(c) if c.order_client_id == key(&order_client_id)),
        )
    });
    println!("MEASURED events mapped from the socket after the cancel: {seen:?}");
    assert!(
        seen.iter().any(
            |e| matches!(e, Event::OrderCanceled(c) if c.order_client_id == key(&order_client_id))
        ),
        "the socket must push the stop's cancel as OrderCanceled({order_client_id}): {seen:?}"
    );
}
