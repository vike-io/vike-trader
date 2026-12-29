//! LIVE DEMO drill for the bybit position-mode / margin-mode heal (`crates/bridges/bybit/src/account/modes.rs`).
//!
//!     cargo test -p vike-bybit --test bybit_smokes -- --ignored --nocapture --test-threads=1 bybit_modes_smoke::
//!
//! HAND-RUN ONLY: no workflow lists this file. DEMO host and DEMO tier only (`assert_demo_only`); the
//! account is the venue's default demo account, or the ONE active labelled `demo` row (the CI box's is
//! labelled `DEMO`: the same `demo_label` rule as `bybit_restore_smoke.rs`), self-skipping when absent.
//! `--test-threads=1`: the tests share one demo account.
//!
//! * `bybit_modes_read_smoke` — READ-ONLY. Prints the sanitized `account/info`, `position/list`
//!   (symbol-scoped and account-wide) and `order/realtime` answers: the shapes `account/modes.rs`'s parsers read.
//! * `bybit_wire_drill` — the venue's raw answers, no bridge code: a mode switch each way, a repeat of it,
//!   the order that names `positionIdx 0` on a hedge symbol, and `set-margin-mode`.
//! * `bybit_hedge_symbol_is_set_one_way_and_an_order_goes_through` — the BRIDGE: `SYMBOL` is put in HEDGE
//!   mode while flat; (A) an exec client mounted on it sets one-way at its start and its far limit order is
//!   accepted and cancelled; (B) a client mounted elsewhere does the same at the first order for `SYMBOL`;
//!   (C) with an order resting on the hedge symbol the order is REFUSED in words and nothing changes, and
//!   after the order is gone the next client puts the mode right.
//! * `bybit_isolated_account_is_set_cross_by_the_bridge` — flips the ACCOUNT to `ISOLATED_MARGIN` while the
//!   whole linear book is flat and empty, and asserts a client's start puts it back to `REGULAR_MARGIN`.
//!   The host answered `ISOLATED_MARGIN` with `10032 Demo trading are not supported` on 2026-07-19 and took
//!   it on 2026-10-26: the test self-skips, printing the answer, when it refuses.
//!
//! The mutating tests flip the POSITION MODE of `SYMBOL`, a minor symbol no engine of the running node
//! mounts, and put it back (and cancel what they rest on it) from a drop guard even when an assertion
//! fails. Every one self-skips while the account holds a position or a resting order on the symbols it uses.

use std::time::{Duration, Instant};

use crate::demo_label::demo_label;
use serde_json::{Value, json};
use vike_bridge_core::capture::print_sanitized;
use vike_bridge_core::execution_drive::error_texts;
use vike_bridge_core::format::format_to_step_f;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::transport::json::{RestTransportJson, RestTransportJsonUreq};
use vike_bybit::execution::rest::{VenueRestBybit, parse_bybit_perp_instruments, seed_endpoints};
use vike_bybit::refusals::RefusalBybitOrder;
use vike_bybit::signer::BybitV5Signer;
use vike_bybit::transport::client::rest_transport;
use vike_execution::{ExecutionClient, Ingest, event_channel};
use vike_model::events::Event;
use vike_model::{AccountTier, OrderRequest, SymbolProperties, now_ms};
use vike_order_sessions::test_support::table;
use vike_secrets::credentials::{Credentials, api_credentials};

/// A minor perpetual no engine of the running node mounts: the drill flips ITS position mode. Its USER name (decision
/// 0290), what an exec client is mounted on and an order names, read as its kept row's [`WIRE`] in `linear`
/// (`vike_bybit::history::kept_list_for_tests`; the bare `DOGEUSDT` is the spot pair).
const SYMBOL: &str = "DOGEUSDT.P";
/// The venue's own name of [`SYMBOL`]: what every raw read and write of this file names, and the refusal's words.
const WIRE: &str = "DOGEUSDT";
/// The perpetual the exec client is MOUNTED on in the legs that test the first order of another symbol (its USER name).
const MOUNT: &str = "XRPUSDT.P";
/// The venue's own name of [`MOUNT`], for the raw reads.
const MOUNT_WIRE: &str = "XRPUSDT";
/// The only tier this file resolves an account at.
const TIER: AccountTier = AccountTier::Demo;

fn assert_demo_only() {
    assert_eq!(TIER, AccountTier::Demo, "a modes drill resolves the DEMO account only");
    assert!(!seed_endpoints(TIER).mainnet, "the demo tier's hosts are the demo type's");
}

/// The demo host every request of this file signs against: the release seed's demo `trade` row.
fn demo_rest() -> String {
    seed_endpoints(TIER).rest
}

fn load_demo_credentials() -> Option<Credentials> {
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("bybit", &demo_label(&directory), TIER);
    let creds = api_credentials(&account, "bybit");
    if creds.is_none() {
        tracing::warn!(target: "vike_bybit", "SKIP: BYBIT_DEMO creds absent");
    }
    creds
}

/// One signed call on the demo host whose answer is ALWAYS an envelope: a non-2xx answer or a transport
/// failure becomes `{"retCode": <code>, "retMsg": ..., "transport": true}` so a refusal is printed, not unwrapped.
struct Wire {
    signer: BybitV5Signer,
    transport: RestTransportJsonUreq,
}

impl Wire {
    fn new(creds: &Credentials) -> Self {
        Wire {
            signer: BybitV5Signer::new(creds, now_ms),
            transport: rest_transport()
                .with_rate_gate(vike_bybit::transport::ratelimit::rest_rate_gate()),
        }
    }

    fn raw(&self, method: &str, path: &str, params: &[(&str, Value)]) -> Value {
        match self.transport.signed(&demo_rest(), path, method, params, &self.signer) {
            Ok(envelope) => envelope,
            Err(e) => json!({"retCode": e.code, "retMsg": e.msg, "transport": true}),
        }
    }

    fn get(&self, path: &str, params: &[(&str, Value)]) -> Value {
        self.raw("GET", path, params)
    }

    fn post(&self, path: &str, params: &[(&str, Value)]) -> Value {
        self.raw("POST", path, params)
    }

    fn switch(&self, symbol: &str, mode: i64) -> Value {
        self.post(
            "/v5/position/switch-mode",
            &[("category", json!("linear")), ("symbol", json!(symbol)), ("mode", json!(mode))],
        )
    }

    /// `SYMBOL` into HEDGE mode (`110025` = it already was), read back.
    fn to_hedge(&self) {
        let answer = self.switch(WIRE, 3);
        assert!(
            matches!(code(&answer), 0 | 110025),
            "the demo host refused the switch to hedge: {answer}"
        );
        assert_eq!(self.position_mode(WIRE), Some(3));
    }

    /// `Some(0)` one-way, `Some(3)` hedge, `None` anything this drill will not mutate under.
    fn position_mode(&self, symbol: &str) -> Option<i64> {
        let index: Vec<i64> = rows(&self.get("/v5/position/list", &linear(symbol)))
            .iter()
            .filter_map(|r| r.get("positionIdx").and_then(Value::as_i64))
            .collect();
        match index.as_slice() {
            [0] => Some(0),
            [1, 2] | [2, 1] => Some(3),
            _ => None,
        }
    }

    /// True when `symbol` is flat and nothing rests on it.
    fn flat_and_empty(&self, symbol: &str) -> bool {
        let flat = rows(&self.get("/v5/position/list", &linear(symbol))).iter().all(|r| {
            r.get("size")
                .and_then(Value::as_str)
                .is_none_or(|s| s.parse::<f64>().unwrap_or(1.0) == 0.0)
        });
        flat && rows(&self.get("/v5/order/realtime", &linear(symbol))).is_empty()
    }

    /// The leverage the venue holds for `symbol` now.
    fn held_leverage(&self, symbol: &str) -> Option<f64> {
        rows(&self.get("/v5/position/list", &linear(symbol)))
            .first()
            .and_then(|r| r.get("leverage"))
            .and_then(Value::as_str)
            .and_then(|l| l.parse().ok())
    }

    /// The account's `marginMode` verbatim.
    fn margin_mode(&self) -> Option<String> {
        self.get("/v5/account/info", &[])["result"]["marginMode"].as_str().map(str::to_string)
    }

    /// True when no linear position exists and no linear order rests, for either settle coin.
    fn account_flat_and_empty(&self) -> bool {
        ["USDT", "USDC"].iter().all(|coin| {
            let by_coin = [("category", json!("linear")), ("settleCoin", json!(coin))];
            let positions = rows(&self.get("/v5/position/list", &by_coin));
            let orders = rows(&self.get("/v5/order/realtime", &by_coin));
            positions.is_empty() && orders.is_empty()
        })
    }
}

fn show(what: &str, raw: &Value) {
    print_sanitized("bybit", what, raw);
}

fn code(envelope: &Value) -> i64 {
    envelope.get("retCode").and_then(Value::as_i64).unwrap_or(-1)
}

fn rows(envelope: &Value) -> Vec<Value> {
    envelope
        .get("result")
        .and_then(|r| r.get("list"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn linear(symbol: &str) -> [(&'static str, Value); 2] {
    [("category", json!("linear")), ("symbol", json!(symbol))]
}

/// What the drill needs of a symbol to rest a far bid on it: its grid, and a size and price that cannot fill.
struct Bid {
    properties: SymbolProperties,
    qty: f64,
    price: f64,
}

fn far_bid(wire: &Wire, symbol: &str) -> Bid {
    let info = wire.get("/v5/market/instruments-info", &linear(symbol));
    let properties = parse_bybit_perp_instruments(&info)
        .get(symbol)
        .unwrap_or_else(|| panic!("no instrument row for {symbol}: {info}"))
        .properties;
    let last: f64 = rows(&wire.get("/v5/market/tickers", &linear(symbol)))
        .first()
        .and_then(|t| t.get("lastPrice"))
        .and_then(Value::as_str)
        .and_then(|p| p.parse().ok())
        .expect("a last price");
    let price = (last * 0.9 / properties.tick_size).round() * properties.tick_size;
    let qty = ((properties.min_notional * 1.5 / price).max(properties.min_qty)
        / properties.step_size)
        .ceil()
        * properties.step_size;
    Bid { properties, qty, price }
}

fn request(order_client_id: &str, symbol: &str, bid: &Bid) -> OrderRequest {
    vike_model::orders::client_id::with_order_table(
        &vike_order_sessions::test_support::table(),
        || {
            serde_json::from_value(json!({
                "order_client_id": order_client_id, "venue": "bybit", "symbol": symbol, "side": 1,
                "qty": bid.qty, "order_type": "limit", "price": bid.price, "ts": now_ms()
            }))
        },
    )
    .expect("an order request")
}

fn order_client_id(tag: &str) -> String {
    format!("mode{tag}{}", now_ms() % 100_000_000)
}

/// Puts the account back as found: cancels what the drill rests on `SYMBOL`, restores its position mode
/// and (when the margin test flipped it) the account's margin mode. Runs from `Drop`, so a panic in the
/// middle of a leg still ends with the account as it was; never panics itself.
struct Restore<'a> {
    wire: &'a Wire,
    original: i64,
    margin: Option<String>,
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let cancelled = self.wire.post(
            "/v5/order/cancel-all",
            &[("category", json!("linear")), ("symbol", json!(WIRE))],
        );
        eprintln!("restore: cancel-all {WIRE} -> {}", code(&cancelled));
        let answer = self.wire.switch(WIRE, self.original);
        // 0 = restored, 110025 = it was already there.
        if matches!(code(&answer), 0 | 110025) {
            eprintln!("restore: {WIRE} position mode {} (answer {})", self.original, code(&answer));
        } else {
            eprintln!(
                "RESTORE FAILED: set the DEMO account's {WIRE} position mode to {} by hand: {answer}",
                self.original
            );
        }
        if let Some(mode) = &self.margin {
            let answer =
                self.wire.post("/v5/account/set-margin-mode", &[("setMarginMode", json!(mode))]);
            if code(&answer) == 0 {
                eprintln!("restore: account margin mode {mode}");
            } else {
                eprintln!(
                    "RESTORE FAILED: set the DEMO account's margin mode to {mode} by hand: {answer}"
                );
            }
        }
    }
}

/// The next event for `order_client_id` of the kind `want`, within `secs`. `poll` drains the client's event channel.
fn wait_for(
    poll: &mut dyn FnMut() -> Option<Ingest>,
    order_client_id: &str,
    want: &str,
    secs: u64,
) -> Option<Event> {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        match poll() {
            Some(Ingest::Event(e)) => {
                let (c, kind) = match &e {
                    Event::OrderSubmitted(x) => (x.order_client_id, "Submitted"),
                    Event::OrderAccepted(x) => (x.order_client_id, "Accepted"),
                    Event::OrderRejected(x) => (x.order_client_id, "Rejected"),
                    Event::OrderCanceled(x) => (x.order_client_id, "Canceled"),
                    _ => continue,
                };
                let c = vike_order_sessions::test_support::table().render(c);
                tracing::info!(target: "vike_bybit", "adapter event: {c} -> {kind}");
                if c == order_client_id && kind == want {
                    return Some(e);
                }
            }
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    None
}

#[test]
#[ignore = "network + demo creds — run manually (see module doc)"]
fn bybit_modes_read_smoke() {
    vike_log::test_init();
    vike_bybit::history::kept_list_for_tests();
    assert_demo_only();
    let Some(creds) = load_demo_credentials() else { return };
    let wire = Wire::new(&creds);
    show("account-info", &wire.get("/v5/account/info", &[]));
    show(&format!("position-list {WIRE}"), &wire.get("/v5/position/list", &linear(WIRE)));
    show(&format!("order-realtime {WIRE}"), &wire.get("/v5/order/realtime", &linear(WIRE)));
    for coin in ["USDT", "USDC"] {
        let params = [("category", json!("linear")), ("settleCoin", json!(coin))];
        show(&format!("position-list settleCoin={coin}"), &wire.get("/v5/position/list", &params));
        show(
            &format!("order-realtime settleCoin={coin}"),
            &wire.get("/v5/order/realtime", &params),
        );
    }
}

/// WIRE FACTS, with no bridge code: what the venue answers to a switch-mode in each direction, to a
/// repeat of it, to an order that names `positionIdx 0` on a hedge-mode symbol, and to
/// `set-margin-mode` asked for the mode the account already has.
#[test]
#[ignore = "network + demo creds + flips a demo symbol's position mode and puts it back — run manually (see module doc)"]
fn bybit_wire_drill() {
    vike_log::test_init();
    vike_bybit::history::kept_list_for_tests();
    assert_demo_only();
    let Some(creds) = load_demo_credentials() else { return };
    let wire = Wire::new(&creds);
    if !wire.flat_and_empty(WIRE) {
        tracing::warn!(target: "vike_bybit", "SKIP: the demo account holds a position or a resting order on {WIRE}");
        return;
    }
    let Some(original) = wire.position_mode(WIRE) else {
        tracing::warn!(target: "vike_bybit", "SKIP: {WIRE}'s position mode could not be read (see read smoke)");
        return;
    };
    println!("\n=== {WIRE} original position mode: {original} (0 one-way, 3 hedge) ===");
    let _restore = Restore { wire: &wire, original, margin: None };

    show("switch-mode -> hedge (3)", &wire.switch(WIRE, 3));
    show(
        &format!("position-list {WIRE} in hedge mode"),
        &wire.get("/v5/position/list", &linear(WIRE)),
    );
    show("switch-mode -> hedge (3) AGAIN", &wire.switch(WIRE, 3));

    // The base behaviour: an order that names positionIdx 0 on a hedge-mode symbol.
    let bid = far_bid(&wire, WIRE);
    let id = order_client_id("wire");
    let refused = wire.post(
        "/v5/order/create",
        &[
            ("category", json!("linear")),
            ("symbol", json!(WIRE)),
            ("side", json!("Buy")),
            ("orderType", json!("Limit")),
            ("qty", json!(format_to_step_f(bid.qty, bid.properties.step_size))),
            ("price", json!(format_to_step_f(bid.price, bid.properties.tick_size))),
            ("timeInForce", json!("GTC")),
            ("orderLinkId", json!(id)),
            ("positionIdx", json!(0)),
            ("reduceOnly", json!(false)),
        ],
    );
    show("order/create positionIdx 0 on a HEDGE-mode symbol", &refused);
    assert_ne!(
        code(&refused),
        0,
        "the venue took a one-way order on a hedge symbol: re-read the module doc"
    );

    show("switch-mode -> one-way (0)", &wire.switch(WIRE, 0));
    show(
        &format!("position-list {WIRE} in one-way mode"),
        &wire.get("/v5/position/list", &linear(WIRE)),
    );
    show("switch-mode -> one-way (0) AGAIN", &wire.switch(WIRE, 0));

    // Asked for the mode the account already has, so nothing changes whatever the host answers.
    let mode = wire.margin_mode().unwrap_or_else(|| "REGULAR_MARGIN".to_string());
    show(
        &format!("set-margin-mode {mode} (the account's own, a no-op)"),
        &wire.post("/v5/account/set-margin-mode", &[("setMarginMode", json!(mode))]),
    );
}

#[test]
#[ignore = "network + demo creds + flips a demo symbol's position mode, rests and cancels far demo orders, puts the mode back — run manually (see module doc)"]
fn bybit_hedge_symbol_is_set_one_way_and_an_order_goes_through() {
    vike_log::test_init();
    vike_bybit::history::kept_list_for_tests();
    assert_demo_only();
    let Some(creds) = load_demo_credentials() else { return };
    let wire = Wire::new(&creds);
    for symbol in [WIRE, MOUNT_WIRE] {
        if !wire.flat_and_empty(symbol) {
            tracing::warn!(target: "vike_bybit", "SKIP: the demo account holds a position or a resting order on {symbol}");
            return;
        }
    }
    let (Some(original), Some(mount_mode)) =
        (wire.position_mode(WIRE), wire.position_mode(MOUNT_WIRE))
    else {
        tracing::warn!(target: "vike_bybit", "SKIP: a position mode could not be read (see read smoke)");
        return;
    };
    let (Some(symbol_leverage), Some(mount_leverage)) =
        (wire.held_leverage(WIRE), wire.held_leverage(MOUNT_WIRE))
    else {
        tracing::warn!(target: "vike_bybit", "SKIP: a leverage could not be read (see read smoke)");
        return;
    };
    println!(
        "\n=== before: {WIRE} mode {original} {symbol_leverage}x, {MOUNT_WIRE} mode {mount_mode} {mount_leverage}x ==="
    );
    let _restore = Restore { wire: &wire, original, margin: None };
    let doge = far_bid(&wire, WIRE);

    // BASE: without the rule, an order on a hedge symbol is the venue's own 10001.
    wire.to_hedge();
    let bare = VenueRestBybit {
        sessions: vike_order_sessions::test_support::table(),
        category: vike_bybit::history::Category::Linear,
        signer: BybitV5Signer::new(&creds, now_ms),
        transport: rest_transport()
            .with_rate_gate(vike_bybit::transport::ratelimit::rest_rate_gate()),
        base_url: demo_rest(),
        mainnet: false,
        symbol: WIRE.to_string(),
        properties: doge.properties,
        leverage: symbol_leverage,
    };
    let before = bare.submit_order(&request(&order_client_id("base"), SYMBOL, &doge), &table());
    println!("=== BASE (no rule): {before:?} ===");
    // the venue's live words: the refusal's id, and the needle in its words
    let failed = RefusalBybitOrder::Failed { request: String::new(), code: 0, msg: String::new() }
        .error_code()
        .id;
    assert!(
        matches!(before.last(), Some(Event::OrderRejected(r)) if r.error.map(vike_errors::NestedError::written).as_ref().is_some_and(|e| {
            e.id == failed
                && error_texts(e).iter().any(|t| t.contains("position idx not match position mode"))
        })),
        "{before:?}"
    );

    // A. The MOUNTED symbol is hedge: the client's start sets one-way, before any order.
    let (events, mut rx) = event_channel(512);
    let mut poll = || rx.try_recv().ok();
    let mut client = vike_bybit::execution::spawn_with_recorder(
        creds.clone(),
        SYMBOL.to_string(),
        events,
        None,
        None,
        None,
        seed_endpoints(TIER),
        symbol_leverage,
        false,
        std::sync::Arc::default(),
        vike_bridge_core::signer::VenueClock::default(),
        vike_order_sessions::test_support::table(),
    );
    std::thread::sleep(Duration::from_secs(5)); // start: grid, modes, leverage, pump
    let after_start = wire.position_mode(WIRE);
    println!(
        "=== A: {WIRE} position mode after the start of a client mounted on it: {after_start:?} ==="
    );
    assert_eq!(after_start, Some(0), "the start did not put the mounted symbol in one-way");
    let id = order_client_id("a");
    client
        .submit(&request(&id, SYMBOL, &doge), &vike_order_sessions::test_support::table())
        .expect("our table gave the key");
    assert!(wait_for(&mut poll, &id, "Accepted", 15).is_some(), "{id} never Accepted");
    assert!(
        rows(&wire.get("/v5/order/realtime", &linear(WIRE))).len() == 1,
        "the accepted order is not resting at the venue"
    );
    client
        .cancel(
            vike_order_sessions::test_support::key(&id),
            &vike_order_sessions::test_support::table(),
            vike_model::OrderCancelIntent::Unspecified,
        )
        .expect("our table gave the key");
    assert!(wait_for(&mut poll, &id, "Canceled", 15).is_some(), "{id} never Canceled");
    client.detach();

    // B. An ADMITTED symbol is hedge: a client mounted elsewhere sets one-way at the first order for it.
    wire.to_hedge();
    let (events, mut rx) = event_channel(512);
    let mut poll = || rx.try_recv().ok();
    let mut client = vike_bybit::execution::spawn_with_recorder(
        creds.clone(),
        MOUNT.to_string(),
        events,
        None,
        None,
        None,
        seed_endpoints(TIER),
        mount_leverage,
        false,
        std::sync::Arc::default(),
        vike_bridge_core::signer::VenueClock::default(),
        vike_order_sessions::test_support::table(),
    );
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(
        wire.position_mode(WIRE),
        Some(3),
        "a client mounted elsewhere must not touch {WIRE} before an order"
    );
    let id = order_client_id("b");
    client
        .submit(&request(&id, SYMBOL, &doge), &vike_order_sessions::test_support::table())
        .expect("our table gave the key");
    assert!(wait_for(&mut poll, &id, "Accepted", 20).is_some(), "{id} never Accepted");
    let after_order = wire.position_mode(WIRE);
    println!(
        "=== B: {WIRE} position mode after the first order for it from a client mounted on {MOUNT_WIRE}: {after_order:?} ==="
    );
    assert_eq!(after_order, Some(0));
    client
        .cancel(
            vike_order_sessions::test_support::key(&id),
            &vike_order_sessions::test_support::table(),
            vike_model::OrderCancelIntent::Unspecified,
        )
        .expect("our table gave the key");
    assert!(wait_for(&mut poll, &id, "Canceled", 15).is_some(), "{id} never Canceled");
    client.detach();

    // C. A resting order on the hedge symbol: the fix is blocked, the order is refused in words and the
    // mode is left alone; after the order is gone the next client puts it right.
    wire.to_hedge();
    let resting = wire.post(
        "/v5/order/create",
        &[
            ("category", json!("linear")),
            ("symbol", json!(WIRE)),
            ("side", json!("Buy")),
            ("orderType", json!("Limit")),
            ("qty", json!(format_to_step_f(doge.qty, doge.properties.step_size))),
            ("price", json!(format_to_step_f(doge.price, doge.properties.tick_size))),
            ("timeInForce", json!("GTC")),
            ("orderLinkId", json!(order_client_id("hedgeleg"))),
            ("positionIdx", json!(1)),
            ("reduceOnly", json!(false)),
        ],
    );
    show("a resting hedge-leg order (positionIdx 1)", &resting);
    assert_eq!(code(&resting), 0, "the hedge-leg order the drill rests was refused");
    let (events, mut rx) = event_channel(512);
    let mut poll = || rx.try_recv().ok();
    let mut client = vike_bybit::execution::spawn_with_recorder(
        creds.clone(),
        MOUNT.to_string(),
        events,
        None,
        None,
        None,
        seed_endpoints(TIER),
        mount_leverage,
        false,
        std::sync::Arc::default(),
        vike_bridge_core::signer::VenueClock::default(),
        vike_order_sessions::test_support::table(),
    );
    std::thread::sleep(Duration::from_secs(5));
    let id = order_client_id("c");
    client
        .submit(&request(&id, SYMBOL, &doge), &vike_order_sessions::test_support::table())
        .expect("our table gave the key");
    let rejected =
        wait_for(&mut poll, &id, "Rejected", 20).expect("the blocked order was not refused");
    let Event::OrderRejected(rejected) = rejected else { unreachable!() };
    let error = rejected.error.map(vike_errors::NestedError::written);
    let why = error.as_ref().map(error_texts).unwrap_or_default().concat();
    println!("=== C: the refusal in words: {why} ===");
    assert_eq!(
        error,
        RefusalBybitOrder::ModeRefused { why: why.clone() }.checked_error(),
        "the mode rule's refusal: {rejected:?}"
    );
    for word in [WIRE, "HEDGE", "resting order"] {
        assert!(why.contains(word), "{word}: {why}");
    }
    assert_eq!(wire.position_mode(WIRE), Some(3), "a refused symbol's mode must be left alone");
    client.detach();
    show(
        "cancel-all of the resting hedge-leg order",
        &wire.post(
            "/v5/order/cancel-all",
            &[("category", json!("linear")), ("symbol", json!(WIRE))],
        ),
    );
    let (events, mut rx) = event_channel(512);
    let mut poll = || rx.try_recv().ok();
    let mut client = vike_bybit::execution::spawn_with_recorder(
        creds.clone(),
        MOUNT.to_string(),
        events,
        None,
        None,
        None,
        seed_endpoints(TIER),
        mount_leverage,
        false,
        std::sync::Arc::default(),
        vike_bridge_core::signer::VenueClock::default(),
        vike_order_sessions::test_support::table(),
    );
    std::thread::sleep(Duration::from_secs(5));
    let id = order_client_id("d");
    client
        .submit(&request(&id, SYMBOL, &doge), &vike_order_sessions::test_support::table())
        .expect("our table gave the key");
    assert!(
        wait_for(&mut poll, &id, "Accepted", 20).is_some(),
        "{id} never Accepted after the order was gone"
    );
    assert_eq!(wire.position_mode(WIRE), Some(0));
    client
        .cancel(
            vike_order_sessions::test_support::key(&id),
            &vike_order_sessions::test_support::table(),
            vike_model::OrderCancelIntent::Unspecified,
        )
        .expect("our table gave the key");
    assert!(wait_for(&mut poll, &id, "Canceled", 15).is_some(), "{id} never Canceled");
    client.detach();

    // Left as found: the guard puts {SYMBOL} back; {MOUNT} and the leverages were never changed.
    assert_eq!(wire.position_mode(MOUNT_WIRE), Some(mount_mode));
    assert_eq!(wire.held_leverage(MOUNT_WIRE), Some(mount_leverage));
    assert_eq!(wire.held_leverage(WIRE), Some(symbol_leverage));
}

#[test]
#[ignore = "network + demo creds + flips the DEMO ACCOUNT's margin mode for seconds and puts it back — run manually (see module doc)"]
fn bybit_isolated_account_is_set_cross_by_the_bridge() {
    vike_log::test_init();
    vike_bybit::history::kept_list_for_tests();
    assert_demo_only();
    let Some(creds) = load_demo_credentials() else { return };
    let wire = Wire::new(&creds);
    let Some(original) = wire.position_mode(WIRE) else {
        tracing::warn!(target: "vike_bybit", "SKIP: {WIRE}'s position mode could not be read");
        return;
    };
    let Some(leverage) = wire.held_leverage(WIRE) else {
        tracing::warn!(target: "vike_bybit", "SKIP: {WIRE}'s leverage could not be read");
        return;
    };
    if wire.margin_mode().as_deref() != Some("REGULAR_MARGIN") || !wire.account_flat_and_empty() {
        tracing::warn!(target: "vike_bybit", "SKIP: the account is not REGULAR_MARGIN, flat and empty");
        return;
    }
    let mut restore = Restore { wire: &wire, original, margin: None };
    let flip =
        wire.post("/v5/account/set-margin-mode", &[("setMarginMode", json!("ISOLATED_MARGIN"))]);
    show("set-margin-mode ISOLATED_MARGIN (the drill's own flip)", &flip);
    if code(&flip) != 0 {
        println!(
            "=== the host does not take ISOLATED_MARGIN ({}): the bridge's margin write is proven by fixtures only ===",
            code(&flip)
        );
        return;
    }
    restore.margin = Some("REGULAR_MARGIN".to_string());
    assert_eq!(wire.margin_mode().as_deref(), Some("ISOLATED_MARGIN"));

    let (events, _rx) = event_channel(512);
    let mut client = vike_bybit::execution::spawn_with_recorder(
        creds.clone(),
        SYMBOL.to_string(),
        events,
        None,
        None,
        None,
        seed_endpoints(TIER),
        leverage,
        false,
        std::sync::Arc::default(),
        vike_bridge_core::signer::VenueClock::default(),
        vike_order_sessions::test_support::table(),
    );
    std::thread::sleep(Duration::from_secs(5));
    let after = wire.margin_mode();
    println!(
        "=== margin mode after the start of a client on an ISOLATED_MARGIN account: {after:?} ==="
    );
    client.detach();
    assert_eq!(
        after.as_deref(),
        Some("REGULAR_MARGIN"),
        "the start did not put the account in cross"
    );
}
