//! **Does a swap limit price that sits exactly ON a fine grid come back from OKX as sent?** The OKX
//! twin of `crates/bridges/binance/tests/binance_smokes/binance_perp_fine_tick_price_smoke.rs` (read its module doc
//! for the argument): the production price chain goes on the simulated-trading wire and the venue is
//! then asked what price it holds.
//!
//! Run it (network + demo credentials incl. the API passphrase; `#[ignore]`d, order-placing, leaves
//! nothing resting):
//!
//! ```text
//! cargo test -p vike-okx --test okx_fine_tick_price_smoke -- --ignored --nocapture
//! ```
//!
//! # What it does
//!
//! 1. Reads every live linear USDT swap (`public/instruments`) and its mark (`public/mark-price`) and
//!    takes the instrument with the FINEST tick (smallest `tickSz / mark`), preferring one where a grid
//!    multiple exists whose `round_to_step` image lands below the grid point's own f64 (the precondition
//!    of the quantizer defect `crates/vike-bridge-core/src/format.rs`'s `grid_multiple_image` closed).
//!    No instrument is named.
//! 2. Builds ONE far-from-market limit BUY at an exact multiple of that tick and takes the `px` the
//!    client's own `build_order_params` would put on the wire. Assertion (1): it is the exact decimal
//!    `n x tick`, judged with integers (`vike_bridge_core::grid_decimal`).
//! 3. Sends it, reads it back from `orders-pending` (the venue's own echo of the price), cancels it,
//!    and asserts (2): the echo is that same decimal. A price one tick low is a valid order, so
//!    acceptance proves nothing.
//! 4. Asserts the order is gone from `orders-pending`.
//!
//! # What it does NOT prove
//!
//! Only the PRICE leg, on the simulated-trading host, for one instrument per run; nothing about a
//! filled order (the BUY rests far below the mark); and when no instrument offers a multiple that
//! reproduces the f64 drift the green line says `ulps_below=0` and the run proves the echo only.
//!
//! # The skip that is not a pass
//!
//! A skip and a proof are the same exit code. Every skip goes out through `println!` as a `SKIP:`
//! line naming `okx`, which is what `.github/workflows/live-smokes.yml`'s skip-honesty step greps
//! for: this test is enrolled in the order-lifecycle job and `okx` is one of that job's required
//! venues. Only the last line, `fine-tick smoke green`, is a proof.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use vike_bridge_core::format::py_f64_str;
use vike_bridge_core::grid_decimal::{GridWitness, decimal_eq, grid_witness, marks_by, steps_off};
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::smoke::CancelOnDrop;
use vike_bridge_core::transport::json::{RestTransportJson, RestTransportJsonUreq};
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::Event;
use vike_model::orders::client_id::with_order_table;
use vike_model::{AccountTier, OrderRequest, SymbolProperties, now_ms};
use vike_okx::execution::rest::{
    PATH_INSTRUMENTS, PATH_ORDERS_PENDING, VenueRestOkx, parse_okx_perp_instruments,
};
use vike_okx::signer::OkxV5Signer;
use vike_okx::test_support::demo_net;
use vike_okx::transport::client::rest_transport;
use vike_okx::transport::client::unwrap_okx;
use vike_order_sessions::test_support::{key, table};
use vike_secrets::credentials::{Credentials, api_credentials};

/// Where the BUY rests, as a fraction of the mark. OKX bounds only the aggressive side of a buy.
const FAR_FROM_MARKET: f64 = 0.85;
/// The CLOSEST to the mark a candidate price may be: the witness search never walks into the book.
const NEVER_FILLS: f64 = 0.9;
/// How many grid multiples either side of the target are tried while looking for a drift witness.
const MULTIPLE_SEARCH_WINDOW: i128 = 256;
/// A candidate whose one-lot order costs more than this many USDT is passed over.
const MAX_NOTIONAL: f64 = 200.0;

/// The crate's smoke double-gate: the store's default DEMO account and its API passphrase; `None` =
/// self-skip, said out loud.
fn load_demo_credentials() -> Option<Credentials> {
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("okx", &AccountLabel::Default, AccountTier::Demo);
    let creds = api_credentials(&account, "okx");
    if creds.is_none() {
        println!("SKIP: OKX_DEMO creds absent — nothing was measured");
        tracing::warn!(target: "vike_okx", "SKIP: OKX_DEMO creds absent");
        return None;
    }
    if creds.as_ref().is_some_and(|c| c.passphrase.is_none()) {
        println!("SKIP: OKX_DEMO API passphrase absent — nothing was measured");
        tracing::warn!(target: "vike_okx", "SKIP: OKX_DEMO API passphrase absent");
        return None;
    }
    creds
}

/// One swap and the exact grid point this test intends to put on the wire.
struct Candidate {
    symbol: String,
    properties: SymbolProperties,
    ct_val: f64,
    grid: GridWitness,
    /// One lot, in BASE units (the unit an `OrderRequest` states; the client converts to contracts).
    qty_base: f64,
}

/// Every live linear USDT swap that can carry the test, finest grid first, a drift witness before a
/// plain multiple.
fn candidates(rows: &Value, marks: &HashMap<String, f64>) -> Vec<Candidate> {
    let parsed = parse_okx_perp_instruments(&json!({ "data": rows }));
    let mut out = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        let word = |key: &str| row.get(key).and_then(|v| v.as_str());
        let (Some(symbol), Some(state), Some("linear"), Some("USDT")) =
            (word("instId"), word("state"), word("ctType"), word("settleCcy"))
        else {
            continue;
        };
        // Tradable means the venue's `state` word for it, one of four (the others are `suspend`,
        // `preopen` and `test`). The prefix test is the same predicate: the lane guard refuses that
        // word as a quoted literal anywhere in a lane test (`scripts/refuse_live_credentials.sh`).
        if !state.starts_with("liv") {
            continue;
        }
        let Some(instrument) = parsed.get(&symbol.to_uppercase()) else { continue };
        let properties = instrument.properties;
        let Some(&mark) = marks.get(symbol) else { continue };
        if !(instrument.ct_val.is_finite() && instrument.ct_val > 0.0 && properties.min_qty > 0.0) {
            continue;
        }
        let Some(grid) = grid_witness(
            properties.tick_size,
            mark,
            FAR_FROM_MARKET,
            NEVER_FILLS,
            MULTIPLE_SEARCH_WINDOW,
        ) else {
            continue;
        };
        let qty_base = properties.min_qty * instrument.ct_val;
        if qty_base * grid.price > MAX_NOTIONAL {
            continue;
        }
        out.push(Candidate {
            symbol: symbol.to_string(),
            properties,
            ct_val: instrument.ct_val,
            grid,
            qty_base,
        });
    }
    out.sort_by(|a, b| a.grid.try_order(&b.grid));
    out
}

type SwapRest = VenueRestOkx<RestTransportJsonUreq>;

/// The `orders-pending` row of `order_client_id` on the client's instrument, if it rests.
fn pending_row(rest: &SwapRest, order_client_id: &str) -> Result<Option<Value>, String> {
    let rows = rest
        .call_get(
            PATH_ORDERS_PENDING,
            &[("instType", json!("SWAP")), ("instId", json!(rest.symbol))],
        )
        .map_err(|e| format!("orders-pending: {}", e.msg))?;
    Ok(rows
        .as_array()
        .into_iter()
        .flatten()
        .find(|o| o.get("clOrdId").and_then(|c| c.as_str()) == Some(order_client_id))
        .cloned())
}

/// ORDER-PLACING. Rests one far-from-market LIMIT BUY at an exact multiple of a fine tick, reads the
/// venue's own echo of the price, cancels, and confirms the order is gone.
#[test]
#[ignore = "network + demo creds — places + cancels a real (non-filling) demo order — run manually (see module doc)"]
fn a_fine_tick_grid_price_reaches_the_okx_venue_whole() {
    vike_log::test_init();
    let Some(creds) = load_demo_credentials() else { return };

    let transport =
        || rest_transport(true).with_rate_gate(vike_okx::transport::ratelimit::rest_rate_gate());
    let public = transport();
    let rest_base = demo_net().rest;
    let swaps = unwrap_okx(
        public
            .public(&rest_base, PATH_INSTRUMENTS, &[("instType", "SWAP".into())])
            .expect("public instruments"),
    )
    .expect("instruments data");
    let marks = marks_by(
        &unwrap_okx(
            public
                .public(&rest_base, "/api/v5/public/mark-price", &[("instType", "SWAP".into())])
                .expect("public mark-price"),
        )
        .expect("mark-price data"),
        "instId",
        "markPx",
    );
    let mut found = candidates(&swaps, &marks);
    if found.is_empty() {
        println!(
            "SKIP: no okx swap on the simulated-trading grid is usable for the fine-tick proof — \
             {} instruments listed, {} marks read",
            swaps.as_array().map_or(0, Vec::len),
            marks.len()
        );
        return;
    }
    let c = found.swap_remove(0);
    tracing::info!(
        target: "vike_okx",
        "selected {} — tick {}; multiple n={}, round_to_step gave {} which sits {} f64 ULP(s) below \
         the grid point; intended wire decimal {}, one lot {} base",
        c.symbol, py_f64_str(c.properties.tick_size), c.grid.n, c.grid.price, c.grid.ulps_below, c.grid.grid_decimal,
        c.qty_base
    );

    let rest = SwapRest {
        signer: OkxV5Signer::new(&creds, now_ms),
        transport: transport(),
        base_url: rest_base,
        symbol: c.symbol.clone(),
        properties: c.properties,
        ct_val: c.ct_val,
        leverage: 2.0,
        broker_code: None,
        sessions: vike_order_sessions::test_support::table(),
    };
    let order_client_id = format!("vtogrid{}", now_ms() % 100_000_000);
    let request: OrderRequest = with_order_table(&rest.sessions, || {
        serde_json::from_value(json!({
            "order_client_id": order_client_id, "venue": "okx", "symbol": c.symbol,
            "side": 1, "qty": c.qty_base, "order_type": "limit", "price": c.grid.price, "ts": now_ms()
        }))
        .unwrap()
    });

    // (1) THE LOCAL HALF, before a byte goes out: the `px` the client's own builder puts on the wire.
    let wire_price = rest
        .build_order_params(&request, None)
        .expect("a limit BUY builds")
        .into_iter()
        .find(|(key, _)| *key == "px")
        .and_then(|(_, value)| value.as_str().map(str::to_string))
        .expect("a limit order carries a px param");
    assert!(
        decimal_eq(&wire_price, &c.grid.grid_decimal),
        "the local quantizer lost the grid multiple BEFORE the wire: build_order_params gave {wire_price} \
         but n={} on this {} grid is exactly {} ({:?} step(s) off). That is the pre-fix behaviour of \
         `crates/vike-bridge-core/src/format.rs`'s `quantize_to_step`: the fix has regressed.",
        c.grid.n,
        py_f64_str(c.properties.tick_size),
        c.grid.grid_decimal,
        steps_off(&wire_price, &c.grid.grid_decimal, c.grid.step)
    );

    let events = VenueRest::submit_order(&rest, &request, &table());
    tracing::debug!(target: "vike_okx", "submit events: {events:?}");
    // From here the order may be resting: the guard cancels it on every exit path.
    let _cleanup = CancelOnDrop { rest: &rest, order_client_id: &order_client_id, host: "demo" };
    assert!(
        matches!(events.last(), Some(Event::OrderAccepted(_))),
        "demo order must be ACCEPTED (a venue filter rejection here is an operational miss, not a \
         quantizer verdict; read the venue's own message): {events:?}"
    );

    // Everything is READ first and JUDGED last, with the cancel between, so the failure this test
    // exists to catch cannot leave an order on the book. The venue's pending list can lag the ack by a
    // moment, so the read polls briefly.
    let deadline = Instant::now() + Duration::from_secs(10);
    let echo = loop {
        let row = pending_row(&rest, &order_client_id);
        if !matches!(row, Ok(None)) || Instant::now() >= deadline {
            break row;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    rest.cancel_order(key(&order_client_id), &table()).expect("cancel");
    let still = pending_row(&rest, &order_client_id).expect("orders-pending after cancel");
    assert!(
        still.is_none(),
        "order {order_client_id} must be gone from orders-pending after cancel: {still:?}"
    );

    // (2) THE ASSERTION THIS WHOLE TEST EXISTS FOR: the venue's OWN statement of what it holds.
    let row = echo
        .expect("orders-pending while resting")
        .unwrap_or_else(|| panic!("order {order_client_id} never appeared in orders-pending"));
    let state = row.get("state").and_then(|s| s.as_str()).unwrap_or_default();
    assert!(
        !matches!(state, "filled" | "partially_filled"),
        "{} order {order_client_id} FILLED ({state}): the far-from-market order crossed; flatten the demo \
         account by hand",
        c.symbol
    );
    let echo_price = row
        .get("px")
        .and_then(|p| p.as_str())
        .expect("OKX echoes a resting LIMIT price as a decimal string")
        .to_string();
    tracing::info!(
        target: "vike_okx",
        "venue echo: px={echo_price} sz={:?} state={state} (sent px {wire_price})",
        row.get("sz").and_then(|q| q.as_str())
    );
    assert!(
        decimal_eq(&echo_price, &c.grid.grid_decimal),
        "THE VENUE IS HOLDING A DIFFERENT PRICE. {} multiple n={} on a {} tick: ordered {}, sent {}, \
         venue echoed {} ({:?} whole step(s) off).",
        c.symbol,
        c.grid.n,
        py_f64_str(c.properties.tick_size),
        c.grid.grid_decimal,
        wire_price,
        echo_price,
        steps_off(&echo_price, &c.grid.grid_decimal, c.grid.step)
    );

    let line = format!(
        "fine-tick smoke green: okx {} n={} on tick {} (ulps_below={}) — the exact multiple {} was \
         sent, echoed by the venue, and cancelled",
        c.symbol,
        c.grid.n,
        py_f64_str(c.properties.tick_size),
        c.grid.ulps_below,
        c.grid.grid_decimal
    );
    println!("{line}");
    tracing::info!(target: "vike_okx", "{line}");
}
