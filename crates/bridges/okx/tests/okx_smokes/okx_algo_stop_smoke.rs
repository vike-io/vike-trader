//! A resting STOP on the OKX DEMO account: place it, list it, cancel it through the bridge, prove the
//! algo list empties. The live proof of `VenueRestOkx::cancel_order`'s `cancel-algos` retry, the
//! `order-algo` lookup and the `orders-algo-pending` order report (`tests/offline/algo_stop.rs` pins the
//! same logic offline).
//!
//!     MSYS_NO_PATHCONV=1 BOX=the CI box LANE=<pinned> just the CI box <branch> env \
//!       VIKE_SETTINGS_DIR=/var/lib/vike/settings VIKE_NO_LIVE_KEYS=true \
//!       cargo test -p vike-okx --features exec --test okx_smokes -- --ignored --nocapture okx_algo_stop_smoke::
//!
//! ORDER-PLACING (`BTC-USDT-SWAP`), DEMO ONLY: one `conditional` SELL stop at HALF the last price (it
//! cannot trigger in a smoke's lifetime) for the instrument's MINIMUM size, `reduceOnly` (the demo account
//! is flat; if the venue refuses a reduce-only stop with no position the smoke says so and retries the
//! same far stop without the flag). Double-gated like every `*_smoke.rs` in this crate: network + the DEMO
//! account's creds via `vike_secrets::smoke_directory` (asked for `AccountTier::Demo`: no demo keys, no
//! run), a `tracing::warn!` and an early return when absent. Every transport is
//! `rest_transport(true)`, which always sends `x-simulated-trading: 1` (demo and mainnet share the
//! host, the HEADER is the switch). THAT pair is the demo-only fence; the two `assert!`s in `build_rest`
//! only re-read values the lines above them just set, so they catch a later edit of this file and prove
//! nothing about the keys or the account. Credentials are never printed: only venue words (codes,
//! messages, ids of this smoke's own orders) reach stdout.
//!
//! What it MEASURES (printed as `MEASURED ...`; the vendor docs are silent on all of them):
//!   * what the regular `cancel-order` answers to the stop's order client id, and whether the stop survives it;
//!   * whether `orders-pending` lists the stop;
//!   * what `cancel-algos` and `GET order-algo` answer to an unknown algo id;
//!   * the `state` word `GET order-algo` gives the stop AFTER the cancel (the bridge's second cancel
//!     reads it: only `canceled` counts as gone).
//!
//! The answers are what the bridge's code sets are rebuilt from (`cancel_says_gone` and `algo_unknown` in
//! `crates/bridges/okx/src/transport/error_codes.rs` and `crates/bridges/okx/src/execution/rest/stop_algo.rs`): both were
//! guesses until this smoke's run of 2026-10-23 on the demo account showed the words and found them
//! correct (the regular cancel of the stop `51400` with the stop surviving, `cancel-algos` of an
//! unknown id `51400`, `order-algo` of an unknown id `51603`, the cancelled stop's state `canceled`,
//! `orders-pending` not listing the stop). A request-shape refusal of
//! `orders-algo-pending` (`ordType` + `instId`) panics here with the venue's words. **Measure first,
//! assert last:** the unknown-id lines print right after the stop is placed, and the cancel answers
//! are collected and printed before the final asserts, so a wrong guess cannot hide the words that
//! rebuild the sets. How to READ the output against the code is
//! `crates/bridges/okx/CLAUDE.md`'s "Test binaries" (the smoke-run checklist).
//!
//! CLEANUP: a `Drop` guard cancels the stop on every exit path, first through the bridge, then straight
//! on `cancel-algos` (idempotent). A run killed from outside leaves a half-price SELL stop resting on the
//! demo account: cancel it by hand.

use crate::demo_credentials::load_demo_credentials;
use crate::demo_swap::build_rest;
use serde_json::{Value, json};
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::transport::json::{RestTransportJson, RestTransportJsonUreq};
use vike_execution::recon::ReconcileClient;
use vike_model::events::Event;
use vike_model::orders::client_id::with_order_table;
use vike_model::{OrderRequest, OrderStatus, OrderType, now_ms};
use vike_okx::ReconcileClientOkx;
use vike_okx::execution::rest::{
    PATH_CANCEL_ALGOS, PATH_ORDER_ALGO, PATH_ORDER_CANCEL, PATH_ORDERS_ALGO_PENDING,
    PATH_ORDERS_PENDING, VenueRestOkx,
};
use vike_okx::signer::OkxV5Signer;
use vike_okx::test_support::demo_net;
use vike_okx::transport::client::rest_transport;
use vike_okx::transport::client::unwrap_okx;
use vike_order_sessions::test_support::{key, table};

const SYMBOL: &str = "BTC-USDT-SWAP";

type SwapRest = VenueRestOkx<RestTransportJsonUreq>;

/// Cancels the stop when dropped: through the bridge, then straight on `cancel-algos`.
struct CancelOnDrop<'a> {
    rest: &'a SwapRest,
    order_client_id: &'a str,
}

impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.rest.cancel_order(key(self.order_client_id), &table()) {
            println!("CLEANUP: bridge cancel answered {} {}", e.code, e.msg);
        }
        let _ = raw_cancel_algos(self.rest, self.order_client_id);
    }
}

fn raw_cancel_algos(rest: &SwapRest, order_client_id: &str) -> Result<Value, String> {
    let body = json!([{ "instId": SYMBOL, "algoClOrdId": order_client_id }]).to_string();
    rest.transport
        .signed_json(&rest.base_url, PATH_CANCEL_ALGOS, "POST", &body, &rest.signer)
        .map_err(|e| format!("{} {}", e.code, e.msg))
        .and_then(|raw| unwrap_okx(raw).map_err(|e| format!("{} {}", e.code, e.msg)))
}

/// The `algoClOrdId`s of the account's untriggered `conditional` orders on the instrument.
fn pending_algo_order_client_ids(rest: &SwapRest) -> Vec<String> {
    let rows = rest
        .call_get(
            PATH_ORDERS_ALGO_PENDING,
            &[("ordType", json!("conditional")), ("instId", json!(SYMBOL))],
        )
        .expect("orders-algo-pending");
    rows.as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|r| r.get("algoClOrdId").and_then(|c| c.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// Did `order_client_id` leave `orders-algo-pending` within 10 s? A bool, not an assert: the caller prints the
/// measurement first and asserts last.
fn left_orders_algo_pending(rest: &SwapRest, order_client_id: &str) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while pending_algo_order_client_ids(rest).iter().any(|c| c == order_client_id) {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    true
}

fn stop_request(order_client_id: &str, qty: f64, trigger: f64, reduce_only: bool) -> OrderRequest {
    with_order_table(&table(), || {
        serde_json::from_value(json!({
            "order_client_id": order_client_id, "venue": "okx", "symbol": SYMBOL,
            "side": -1, "qty": qty, "order_type": "stop", "trigger_price": trigger,
            "reduce_only": reduce_only, "ts": now_ms()
        }))
        .unwrap()
    })
}

#[test]
#[ignore = "network + demo creds — places + cancels a real (non-triggering) demo stop — run manually (see module doc)"]
fn okx_stop_algo_is_listed_and_cancelled_on_the_algo_endpoint() {
    vike_log::test_init();
    let Some(creds) = load_demo_credentials() else { return };
    assert!(creds.passphrase.is_some(), "OKX needs the API passphrase");
    let rest = build_rest(&creds, SYMBOL);

    // --- 1. place a far SELL stop at the instrument's minimum size ------------------------------
    let mark = rest.last_price().expect("ticker");
    assert!(mark > 0.0, "live mark required");
    let qty = rest.properties.min_qty * rest.ct_val;
    let trigger = mark * 0.5;
    let order_client_id = format!("vtalgo{}", now_ms() % 100_000_000);
    let mut events = VenueRest::submit_order(
        &rest,
        &stop_request(&order_client_id, qty, trigger, true),
        &table(),
    );
    if !matches!(events.last(), Some(Event::OrderAccepted(_))) {
        println!("MEASURED reduce-only stop on a flat demo account refused: {events:?}");
        events = VenueRest::submit_order(
            &rest,
            &stop_request(&order_client_id, qty, trigger, false),
            &table(),
        );
    }
    // From here the stop may be resting: the guard cancels it on every exit path.
    let _cleanup = CancelOnDrop { rest: &rest, order_client_id: &order_client_id };
    let algo_id = match events.last() {
        Some(Event::OrderAccepted(a)) => a.venue_order_id.as_ref().map(|v| v.to_string()),
        other => panic!("the demo stop must be ACCEPTED: {events:?} / {other:?}"),
    };
    println!("placed stop {order_client_id} algoId={algo_id:?} trigger={trigger} qty={qty}");
    assert!(algo_id.is_some_and(|id| !id.is_empty()), "the ack must carry an algoId");

    // --- 1b. MEASURE the unknown-id words. They do not depend on the stop, so they are read and printed
    // NOW, before any step below can panic: the bridge's `algo_unknown` set is rebuilt from these lines.
    let bogus = format!("vtnone{}", now_ms() % 100_000_000);
    println!("MEASURED cancel-algos of an unknown id: {:?}", raw_cancel_algos(&rest, &bogus));
    let lookup = rest.transport.signed_requery(
        &rest.base_url,
        PATH_ORDER_ALGO,
        "GET",
        &[("algoClOrdId", json!(bogus))],
        &rest.signer,
    );
    match lookup {
        Ok(v) => println!("MEASURED GET order-algo of an unknown id: {v}"),
        Err(e) => println!("MEASURED GET order-algo of an unknown id: Err {} {}", e.code, e.msg),
    }
    let bogus_confirm = rest.confirm_order(key(&bogus), &table(), now_ms());
    println!(
        "MEASURED by-order-client-id lookup (both endpoints) of an unknown id: {bogus_confirm:?}"
    );

    // --- 2. it is listed: orders-algo-pending, the order report, the by-order-client-id lookup -------------
    assert!(
        pending_algo_order_client_ids(&rest).contains(&order_client_id),
        "the stop must be on orders-algo-pending"
    );
    let recon = ReconcileClientOkx::new(
        OkxV5Signer::new(&creds, now_ms),
        rest_transport(true).with_rate_gate(vike_okx::transport::ratelimit::rest_rate_gate()),
        demo_net().rest,
        SYMBOL,
        rest.ct_val,
        vike_order_sessions::test_support::table(),
    );
    let report = recon.fetch_order_status_reports(0).expect("order report");
    let mine = report
        .iter()
        .find(|r| {
            r.order_client_id == Some(vike_order_sessions::test_support::key(&order_client_id))
        })
        .unwrap_or_else(|| panic!("the order report must list the resting stop: {report:?}"));
    assert_eq!(mine.order_type, OrderType::Stop);
    assert_eq!(mine.status, OrderStatus::Accepted);
    assert!((mine.qty - qty).abs() <= qty * 1e-6 + 1e-12, "{} vs {qty}", mine.qty);
    match &rest.confirm_order(key(&order_client_id), &table(), now_ms())[..] {
        [Event::OrderAccepted(a)] => assert!(a.venue_order_id.is_some(), "{a:?}"),
        other => panic!("the by-order-client-id lookup must find the resting stop: {other:?}"),
    }
    let regular = rest
        .call_get(PATH_ORDERS_PENDING, &[("instType", json!("SWAP")), ("instId", json!(SYMBOL))])
        .expect("orders-pending");
    let listed = regular.as_array().is_some_and(|rows| {
        rows.iter().any(|r| r["clOrdId"] == order_client_id || r["algoClOrdId"] == order_client_id)
    });
    println!("MEASURED orders-pending lists the algo stop: {listed}");

    // --- 3. MEASURE: what does the REGULAR cancel answer, and does the stop survive it? ---------
    let probe = rest.transport.signed(
        &rest.base_url,
        PATH_ORDER_CANCEL,
        "POST",
        &[("instId", json!(SYMBOL)), ("clOrdId", json!(order_client_id))],
        &rest.signer,
    );
    match &probe {
        Ok(v) => println!("MEASURED regular cancel-order of the stop order client id: {v}"),
        Err(e) => {
            println!(
                "MEASURED regular cancel-order of the stop order client id: Err {} {}",
                e.code, e.msg
            )
        }
    }
    let survived = pending_algo_order_client_ids(&rest).contains(&order_client_id);
    println!("MEASURED the stop SURVIVES the regular cancel-order: {survived}");
    if !survived {
        println!(
            "VERDICT: the regular cancel-order cancels algo stops — the suspected defect is NOT real"
        );
        return;
    }

    // --- 4. the bridge's cancel: unknown on the regular book -> cancel-algos --------------------
    // Every answer is collected and PRINTED first; the asserts come last (step 5), so a wrong guess in
    // a code set cannot hide the words the sets are rebuilt from. The second cancel reads the
    // cancelled stop's `state` (`canceled` expected) to decide it is gone.
    let first = rest.cancel_order(key(&order_client_id), &table());
    println!("MEASURED bridge cancel of the resting stop: {first:?}");
    let left_list = left_orders_algo_pending(&rest, &order_client_id);
    println!("MEASURED the cancelled stop left orders-algo-pending within 10 s: {left_list}");
    let after = recon.fetch_order_status_reports(0);
    let finished = rest.transport.signed_requery(
        &rest.base_url,
        PATH_ORDER_ALGO,
        "GET",
        &[("algoClOrdId", json!(order_client_id))],
        &rest.signer,
    );
    match finished {
        Ok(v) => println!("MEASURED GET order-algo of the CANCELLED stop: {v}"),
        Err(e) => {
            println!("MEASURED GET order-algo of the CANCELLED stop: Err {} {}", e.code, e.msg)
        }
    }
    let second = rest.cancel_order(key(&order_client_id), &table());
    println!("MEASURED second bridge cancel of the cancelled stop: {second:?}");

    // --- 5. ASSERT, last -------------------------------------------------------------------------
    first.expect("the bridge cancel of a resting stop");
    assert!(
        left_list,
        "{order_client_id} is STILL on orders-algo-pending 10 s after the cancel returned Ok: the stop rests"
    );
    let after = after.expect("order report after");
    assert!(
        after
            .iter()
            .all(|r| r.order_client_id
                != Some(vike_order_sessions::test_support::key(&order_client_id))),
        "the cancelled stop must leave the order report: {after:?}"
    );
    second.expect("a second cancel of a gone stop is idempotent");
    match &bogus_confirm[..] {
        [Event::OrderRejected(_)] => {}
        other => panic!("an id unknown on BOTH endpoints is the 'absent' reject: {other:?}"),
    }
    println!(
        "okx algo stop smoke green: placed -> listed (algo list, report, lookup) -> bridge cancel -> gone"
    );
}
