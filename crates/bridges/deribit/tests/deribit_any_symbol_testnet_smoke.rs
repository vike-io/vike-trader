//! Deribit ANY-SYMBOL LIVE TESTNET drill (`docs/ops/deribit-any-symbol-plan.md`): the new single-client
//! adapter (`VenueRestDeribit::with_foreign_instruments`, `MoneyModel`, the settlement-currency scope of the
//! label lookup) against the real testnet, where the offline fake could only say what we believe.
//!
//!     MSYS_NO_PATHCONV=1 LANE=<free lane> just the CI box feat/deribit-any-symbol env \
//!       VIKE_SETTINGS_DIR=/var/lib/vike/settings VIKE_NO_LIVE_KEYS=true \
//!       cargo test -p vike-deribit --test integration -- --ignored --nocapture deribit_any_symbol_testnet_smoke::
//!
//! ORDER-PLACING, TESTNET ONLY. Every socket and every read is spelled `TESTNET_WEBSOCKET` / `TESTNET_REST`
//! (the adapter has no mainnet path) and [`only_testnet`] refuses to run on anything else. At most
//! [`MAX_ORDERS`] orders, three on the happy path (a fourth only if the T1 step's duplicate frame is
//! delivered after all): LIMIT BUYs of the minimum amount at 75% (else 70%) of the LOWEST of index, mark
//! and best ask, so none can cross. ⚠ The bridge writes `post_only: false` on every order by design (a
//! marketable limit must be able to take), so these are not venue-side post-only; their distance is
//! what keeps them from filling. No market order, no position, no fill: the end of the run asserts it.
//! Labels all start with [`PREFIX`]; a `Drop` guard cancels by label (OUR labels only, never
//! `cancel_all`), and a run starts by sweeping what a killed earlier run left.
//!
//! Double-gated like every `*_smoke.rs`: network + the default DEMO account's keys through
//! `vike_secrets::smoke_directory`; absent credentials print `SKIP` and return.
//!
//! What it proves, in order:
//!   1. an INVERSE mount (`BTC-PERPETUAL`) REFUSES `ETH-PERPETUAL` by name, nothing written (one settle coin
//!      per engine, decision 0258: its books are in BTC and the venue keeps one wallet per coin), and places a
//!      far buy on its own perpetual, which reads back by label in BTC, by id, and as `[]` in ETH;
//!   2. a LINEAR mount (`BTC_USDC-PERPETUAL`) does the same for `ETH_USDC-PERPETUAL` (USDC lookup);
//!   3. refusals by name, nothing written: linear on inverse, inverse on linear, a dated future, an option;
//!   4. `get_open_orders` with no currency lists both, `get_positions currency=any` is unchanged;
//!   5. the audit-T1 path: the session is logged out, so the next frame meets a dead socket (read-half
//!      failure = ambiguous); re-submitting the SAME label must come back ACCEPTED under the first
//!      order's venue id, i.e. the re-query asked the order's OWN currency (BTC) and an empty answer did
//!      not become a reject. Tolerant of the venue's timing: if the frame was delivered (a real duplicate)
//!      or the send failed definitely, it prints that and does not claim the proof;
//!   6. a cancel of an order this client never submitted: found in the currency the client knows, by a
//!      second client and by a fresh one; an absent label is a no-op `Ok`;
//!   7. (decision 0233) the INVERSE mount places a far buy on a DATED inverse future on its own grid and
//!      reads it back in BTC; the LINEAR mount places a far buy on a USDC OPTION on its 5-tick tier, and a
//!      SALE-TO-OPEN of that option is refused by the venue (the client sends an added option's sale
//!      reduce-only: code 11030 `invalid_reduce_only_order`);
//!   8. the end: zero resting orders under [`PREFIX`], positions as at the start.
//!
//! KILLED FROM OUTSIDE (SIGKILL, power loss) skips destructors: at most the resting orders above stay on
//! testnet, far from the market; the next run of this test sweeps them first, or cancel `n067dr*`.
//!
//! ⚠ The labels are FIXED, and the venue lists a cancelled order by label for about 31 minutes: a run that
//! follows another one (a failed run included) within that time reads the earlier run's cancelled order as a
//! second order under the label and fails step 1. Wait the 31 minutes after any run that placed an order.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use vike_bridge_core::execution_drive::error_texts;
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_bridge_core::rest::VenueRest;
use vike_bridge_core::transport::VenueApiError;
use vike_deribit::execution::rest::{InstrumentRows, VenueRestDeribit, money_model_of_mount_row};
use vike_deribit::execution::{fetch_instrument_row, settlement_currency_of};
use vike_deribit::refusals::{RefusalDeribitForeign, RefusalDeribitForeignId};
use vike_deribit::test_support::{
    TESTNET_REST, TESTNET_WEBSOCKET, TestnetConnection, connect, only_testnet, public,
};
use vike_model::accounts::account_keys::AccountLabel;
use vike_model::events::Event;
use vike_model::{AccountTier, MoneyModel, OrderRequest, OrderType, SymbolProperties};
use vike_order_sessions::test_support::{key, table};
use vike_secrets::credentials::api_credentials;

/// Every label of this drill starts with it (`n067dr01`...), and nothing else on the account does.
const PREFIX: &str = "n067dr";
/// The hard ceiling on orders that reached the venue in one run.
const MAX_ORDERS: usize = 9;
/// How far below the reference price a buy rests, nearest first (both >= 25% away).
const FAR: [f64; 2] = [0.75, 0.70];

const ETH_INVERSE: &str = "ETH-PERPETUAL";
const ETH_LINEAR: &str = "ETH_USDC-PERPETUAL";
/// The far buy on the inverse mount's own perpetual (an inverse contract of another coin is refused).
const ORDER_CLIENT_ID_INVERSE: &str = "n067dr01";
const ORDER_CLIENT_ID_USDC: &str = "n067dr02";
const ORDER_CLIENT_ID_RESTART: &str = "n067dr03";
const ORDER_CLIENT_ID_ABSENT: &str = "n067dr98";
/// Decision 0233: a dated inverse future on the inverse mount, a USDC option on the linear one, and the
/// sale-to-open of that option (the long-only fence: the venue must refuse it).
const ORDER_CLIENT_ID_DATED: &str = "n067dr05";
const ORDER_CLIENT_ID_OPT: &str = "n067dr06";
const ORDER_CLIENT_ID_OPT_SELL: &str = "n067dr96";
/// Refused orders: nothing may ever rest under these.
const REFUSED: [&str; 5] = ["n067dr91", "n067dr92", "n067dr93", "n067dr94", "n067dr95"];

fn err_s(e: &VenueApiError) -> String {
    format!("ERR code={} msg={}", e.code, e.msg)
}

/// One authed testnet socket for the READS and the cleanup (the clients under test own their own): the
/// crate's [`TestnetConnection`] (it prints a read's re-dial), with this drill's reads.
struct Conn(TestnetConnection);

impl std::ops::Deref for Conn {
    type Target = TestnetConnection;
    fn deref(&self) -> &TestnetConnection {
        &self.0
    }
}

impl std::ops::DerefMut for Conn {
    fn deref_mut(&mut self) -> &mut TestnetConnection {
        &mut self.0
    }
}

impl Conn {
    fn open(key: &str, secret: &str) -> Result<Self, String> {
        Ok(Self(TestnetConnection::open(key, secret)?.saying_redials()))
    }

    fn array(&mut self, method: &str, params: &Value) -> Vec<Value> {
        let v = self.rpc(method, params).unwrap_or_else(|e| panic!("{method}: {}", err_s(&e)));
        v.as_array().cloned().unwrap_or_default()
    }

    /// The orders under `label` as the venue states them in `currency` (`[]` for a wrong currency).
    fn by_label(&mut self, currency: &str, label: &str) -> Vec<Value> {
        self.array(
            "private/get_order_state_by_label",
            &json!({ "currency": currency, "label": label }),
        )
    }

    /// Every open order of the account, ALL currencies, whose label starts with [`PREFIX`].
    fn open_ours(&mut self) -> Vec<Value> {
        let all = self.array("private/get_open_orders", &json!({}));
        all.into_iter()
            .filter(|o| o["label"].as_str().is_some_and(|l| l.starts_with(PREFIX)))
            .collect()
    }

    /// Non-zero positions, `currency=any`: instrument -> size.
    fn positions(&mut self) -> BTreeMap<String, f64> {
        self.array("private/get_positions", &json!({ "currency": "any" }))
            .iter()
            .filter(|p| p["size"].as_f64().is_some_and(|s| s != 0.0))
            .map(|p| {
                (
                    p["instrument_name"].as_str().unwrap_or("?").to_string(),
                    p["size"].as_f64().unwrap(),
                )
            })
            .collect()
    }
}

/// Cancels, by label, every label this drill may have used, then whatever else rests under [`PREFIX`]
/// (OUR labels only, never `cancel_all`). Used at the start (a killed run's residue) and as the `Drop`
/// guard, so a failed assertion or panic leaves nothing resting.
fn sweep(key: &str, secret: &str) {
    let mut c = match Conn::open(key, secret) {
        Ok(c) => c,
        Err(e) => {
            println!(
                "CLEANUP FAILED: no testnet socket ({e}); cancel `{PREFIX}*` on testnet by hand"
            );
            return;
        }
    };
    let mut labels: Vec<String> = [
        ORDER_CLIENT_ID_INVERSE,
        ORDER_CLIENT_ID_USDC,
        ORDER_CLIENT_ID_RESTART,
        ORDER_CLIENT_ID_ABSENT,
    ]
    .iter()
    .chain([ORDER_CLIENT_ID_DATED, ORDER_CLIENT_ID_OPT, ORDER_CLIENT_ID_OPT_SELL].iter())
    .chain(REFUSED.iter())
    .map(|s| s.to_string())
    .collect();
    match c.rpc("private/get_open_orders", &json!({})) {
        Ok(v) => labels.extend(
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| o["label"].as_str())
                .filter(|l| l.starts_with(PREFIX))
                .map(String::from),
        ),
        Err(e) => println!(
            "CLEANUP: open-orders read failed ({}); cancelling the known labels",
            err_s(&e)
        ),
    }
    labels.sort();
    labels.dedup();
    for l in labels {
        match c.send("private/cancel_by_label", &json!({ "label": l })) {
            Ok(v) => {
                if v.as_i64() != Some(0) {
                    println!("cleanup cancel_by_label {l}: cancelled {v}");
                }
            }
            Err(e) => println!("CLEANUP cancel_by_label {l} FAILED: {}", err_s(&e)),
        }
    }
}

struct Guard {
    key: String,
    secret: String,
}

impl Drop for Guard {
    fn drop(&mut self) {
        sweep(&self.key, &self.secret);
    }
}

/// What an account is mounted on: the row, and what the exec thread's `run` derives from it.
struct Mount {
    symbol: String,
    properties: SymbolProperties,
    currency: String,
    model: MoneyModel,
}

fn mount(symbol: &str) -> Mount {
    let row = fetch_instrument_row(TESTNET_REST, symbol)
        .unwrap_or_else(|why| panic!("{symbol} is not on the testnet: {why}"));
    Mount {
        symbol: symbol.to_string(),
        properties: vike_deribit::catalog::properties_of(&row).expect("the mounted grid"),
        currency: settlement_currency_of(&row).expect("the mounted settlement currency"),
        model: money_model_of_mount_row(&row).expect("a perpetual mount"),
    }
}

/// A fresh client on its own authed testnet order socket, wired as `execution/mod.rs`'s `run` wires it.
fn client(key: &str, secret: &str, m: &Mount) -> VenueRestDeribit {
    let t = connect(key, secret).expect("testnet order-WS auth");
    let rows: InstrumentRows = Box::new(|name| {
        fetch_instrument_row(TESTNET_REST, name).map_err(|why| {
            println!("  `{name}` could not be read from the testnet: {why}");
            RefusalDeribitForeign::RowUnread { name: name.to_string() }
        })
    });
    VenueRestDeribit::new(t, &m.symbol, m.properties, &m.currency)
        .with_order_sessions(vike_order_sessions::test_support::table())
        .with_foreign_instruments(m.model.clone(), rows)
}

fn limit(order_client_id: &str, symbol: &str, qty: f64, price: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Deribit,
        symbol: symbol.into(),
        side: 1,
        qty,
        order_type: OrderType::Limit,
        price: Some(price),
        timestamp: vike_model::now_ms(),
        ..Default::default()
    }
}

/// `[OrderSubmitted, X]`; returns X.
fn outcome(events: Vec<Event>) -> Event {
    assert_eq!(events.len(), 2, "the emitter split is [OrderSubmitted, terminal-or-accepted]");
    events.into_iter().nth(1).expect("second event")
}

fn refusal(rest: &VenueRestDeribit, order_client_id: &str, symbol: &str, why: &str) {
    match outcome(rest.submit_order(&limit(order_client_id, symbol, 1.0, 1.0), &table())) {
        Event::OrderRejected(r) => {
            // a coin-settled option is refused by name (`RefusalDeribitOrder::NameNotKept`), its words in a text
            // param; every other row as `RefusalDeribitOrder::CannotSign`, whose `why` travels as its own error, named
            // here by its id: both name the symbol and `why`
            let error = r.error.map(vike_errors::NestedError::written);
            let mut words = error.as_ref().map(error_texts).unwrap_or_default();
            words.extend(error.iter().flat_map(|e| e.params().to_vec()).filter_map(|p| {
                match p {
                    vike_errors::ParamValue::Error(inner) => {
                        RefusalDeribitForeignId::from_number(inner.written().id)
                            .map(|id| id.word().to_string())
                    }
                    _ => None,
                }
            }));
            let words = words.join(" ");
            assert!(words.contains(why) && words.contains(symbol), "{symbol}: {r:?}");
            println!("  refused {symbol}: {words}");
        }
        other => panic!("{symbol} must be refused by name, got {other:?}"),
    }
}

/// The lowest positive of index, mark and best ask: what a buy must sit far below.
fn reference_price(symbol: &str) -> f64 {
    let t = public("/api/v2/public/ticker", &[("instrument_name", symbol.to_string())]);
    ["index_price", "mark_price", "best_ask_price"]
        .iter()
        .filter_map(|k| t[*k].as_f64())
        .filter(|p| *p > 0.0)
        .fold(f64::INFINITY, f64::min)
}

fn on_grid(x: f64, step: f64) -> bool {
    ((x / step).round() * step - x).abs() < step / 100.0
}

struct Placed {
    order_client_id: String,
    order_id: String,
    price: f64,
    tick: f64,
    qty: f64,
}

/// One far LIMIT BUY of `symbol`'s minimum amount through `rest`, priced on the order's OWN tick and
/// deliberately NOT on `mounted_tick` (so a wrong grid would show), 25-30% below the reference.
fn place(
    rest: &VenueRestDeribit,
    placed: &mut usize,
    order_client_id: &str,
    symbol: &str,
    mounted_tick: f64,
) -> Placed {
    let row = fetch_instrument_row(TESTNET_REST, symbol).expect("the order's own row");
    let own = vike_deribit::catalog::properties_of(&row).expect("the order's own grid");
    let reference = reference_price(symbol);
    assert!(reference.is_finite() && reference > 0.0, "{symbol}: no usable reference price");
    for far in FAR {
        let mut price = (reference * far / own.tick_size).floor() * own.tick_size;
        if on_grid(price, mounted_tick) {
            price -= own.tick_size; // farther from the market, and off the mounted grid
        }
        price = (price * 1e8).round() / 1e8;
        assert!(price <= reference * 0.75 + 1e-9, "{symbol}: {price} is not 25% below {reference}");
        match outcome(
            rest.submit_order(&limit(order_client_id, symbol, own.min_qty, price), &table()),
        ) {
            Event::OrderAccepted(a) => {
                let id =
                    a.venue_order_id.as_ref().map(|v| v.as_str().to_string()).unwrap_or_default();
                assert!(!id.is_empty(), "{symbol}: accepted without a venue order id");
                *placed += 1;
                assert!(*placed <= MAX_ORDERS, "order budget exceeded");
                println!(
                    "  placed {order_client_id} on {symbol}: order_id={id} price={price} (reference {reference}, tick {} vs mounted {mounted_tick}) amount={}",
                    own.tick_size, own.min_qty
                );
                return Placed {
                    order_client_id: order_client_id.into(),
                    order_id: id,
                    price,
                    tick: own.tick_size,
                    qty: own.min_qty,
                };
            }
            Event::OrderRejected(r) => {
                println!("  {symbol} at {far}*reference rejected: {:?}", r.error)
            }
            other => panic!("{symbol}: unexpected {other:?}"),
        }
    }
    panic!("{symbol}: the venue took neither far price");
}

/// The venue's own account of one order, as the venue states it.
fn assert_resting(o: &Value, p: &Placed, symbol: &str, how: &str) {
    assert_eq!(o["order_id"].as_str(), Some(p.order_id.as_str()), "{how}: order id");
    assert_eq!(o["instrument_name"], symbol, "{how}: instrument");
    assert_eq!(o["label"], p.order_client_id.as_str(), "{how}: label");
    assert_eq!(o["order_state"], "open", "{how}: state");
    assert!(
        (o["price"].as_f64().unwrap_or(0.0) - p.price).abs() < p.tick / 100.0,
        "{how}: signed on ITS grid: {o}"
    );
    assert!((o["amount"].as_f64().unwrap_or(0.0) - p.qty).abs() < 1e-12, "{how}: amount: {o}");
}

/// Reads one placed order back: by label in its own currency, `[]` in the wrong one, and by id.
fn read_back(c: &mut Conn, p: &Placed, symbol: &str, own_current: &str, wrong_current: &str) {
    let own = c.by_label(own_current, &p.order_client_id);
    assert_eq!(own.len(), 1, "{symbol}: by label in {own_current}: {own:?}");
    assert_resting(&own[0], p, symbol, &format!("label/{own_current}"));
    let wrong = c.by_label(wrong_current, &p.order_client_id);
    assert!(
        wrong.is_empty(),
        "{symbol}: the wrong currency {wrong_current} must answer []: {wrong:?}"
    );
    let by_id =
        c.rpc("private/get_order_state", &json!({ "order_id": p.order_id })).expect("by id");
    assert_resting(&by_id, p, symbol, "id");
    println!(
        "  read back {}: label/{own_current} 1 order, label/{wrong_current} [], by id; price {} amount {}",
        p.order_client_id, p.price, p.qty
    );
}

fn assert_cancelled(c: &mut Conn, p: &Placed) {
    let o = c.rpc("private/get_order_state", &json!({ "order_id": p.order_id })).expect("by id");
    assert_eq!(o["order_state"], "cancelled", "{} must be cancelled: {o}", p.order_client_id);
    println!("  {} cancelled at the venue ({})", p.order_client_id, p.order_id);
}

#[test]
#[ignore = "network + testnet creds - places + cancels real (non-filling) testnet orders - run manually (see module doc)"]
fn deribit_any_symbol_testnet_drill() {
    vike_log::test_init();
    only_testnet();
    let directory = vike_secrets::smoke_directory();
    let account = directory.credentials_for("deribit", &AccountLabel::Default, AccountTier::Demo);
    let Some(creds) = api_credentials(&account, "deribit") else {
        println!("SKIP: DERIBIT_DEMO creds absent");
        return;
    };
    println!("TESTNET endpoint: {TESTNET_WEBSOCKET}");
    let (key, secret) = (creds.api_key.expose().to_string(), creds.api_secret.expose().to_string());
    sweep(&key, &secret);
    let _guard = Guard { key: key.clone(), secret: secret.clone() };
    let mut c = Conn::open(&key, &secret).expect("testnet order-WS auth");
    let mut placed_count = 0usize;

    let baseline = c.positions();
    println!("positions at the start (non-zero): {baseline:?}");
    assert!(c.open_ours().is_empty(), "the sweep left something under {PREFIX}");

    let inverse = mount("BTC-PERPETUAL");
    let linear = mount("BTC_USDC-PERPETUAL");
    assert_eq!((inverse.currency.as_str(), linear.currency.as_str()), ("BTC", "USDC"));
    let a = client(&key, &secret, &inverse);
    let b = client(&key, &secret, &linear);

    // ---- 1. inverse mount: another coin refused, its own perpetual placed ------------------------
    println!("\n===== 1. INVERSE mount BTC-PERPETUAL refuses {ETH_INVERSE}, places its own =====");
    refusal(&a, REFUSED[4], ETH_INVERSE, RefusalDeribitForeignId::SettleCoinOnInverse.word());
    let own = place(
        &a,
        &mut placed_count,
        ORDER_CLIENT_ID_INVERSE,
        &inverse.symbol,
        inverse.properties.tick_size,
    );
    read_back(&mut c, &own, &inverse.symbol, "BTC", "ETH");

    // ---- 2. linear mount, another linear perpetual -----------------------------------------------
    println!("\n===== 2. LINEAR mount BTC_USDC-PERPETUAL places {ETH_LINEAR} =====");
    let usdc =
        place(&b, &mut placed_count, ORDER_CLIENT_ID_USDC, ETH_LINEAR, linear.properties.tick_size);
    read_back(&mut c, &usdc, ETH_LINEAR, "USDC", "BTC");

    // ---- 3. refusals by name, nothing written ----------------------------------------------------
    println!("\n===== 3. REFUSALS =====");
    refusal(&a, REFUSED[0], ETH_LINEAR, RefusalDeribitForeignId::KindLinearOnInverse.word());
    refusal(&b, REFUSED[1], ETH_INVERSE, RefusalDeribitForeignId::KindInverseOnLinear.word());
    let option = public(
        "/api/v2/public/get_instruments",
        &[("currency", "BTC".into()), ("kind", "option".into()), ("expired", "false".into())],
    );
    let option = option[0]["instrument_name"].as_str().expect("a listed BTC option").to_string();
    refusal(&a, REFUSED[2], &option, "coin-settled option");
    // a dated LINEAR future on the INVERSE mount: the other money model, refused by name (a dated
    // INVERSE future is the same model and is admitted since decision 0233)
    let futures = public(
        "/api/v2/public/get_instruments",
        &[("currency", "USDC".into()), ("kind", "future".into()), ("expired", "false".into())],
    );
    match futures.as_array().into_iter().flatten().find(|r| r["settlement_period"] != "perpetual") {
        Some(r) => refusal(
            &a,
            REFUSED[3],
            r["instrument_name"].as_str().expect("name"),
            RefusalDeribitForeignId::KindLinearOnInverse.word(),
        ),
        None => println!(
            "  (no dated USDC future is listed on the testnet: that refusal is offline-only)"
        ),
    }

    // ---- 4. the account's view: open orders without a currency, positions currency=any -----------
    println!("\n===== 4. OPEN ORDERS (no currency) and POSITIONS (currency=any) =====");
    let open = c.open_ours();
    let mut seen: Vec<(String, String)> = open
        .iter()
        .map(|o| {
            (
                o["label"].as_str().unwrap_or("").into(),
                o["instrument_name"].as_str().unwrap_or("").into(),
            )
        })
        .collect();
    seen.sort();
    println!("  resting under {PREFIX}: {seen:?}");
    assert_eq!(
        seen,
        vec![
            (ORDER_CLIENT_ID_INVERSE.into(), inverse.symbol.clone()),
            (ORDER_CLIENT_ID_USDC.into(), ETH_LINEAR.into())
        ],
        "exactly the two placed orders rest, none of the refused ones"
    );
    assert_eq!(c.positions(), baseline, "a resting far order opens no position");

    // ---- 5. the audit-T1 path ----------------------------------------------------------------------
    println!(
        "\n===== 5. T1: the same label, a dead session, the re-query in the order's own currency ====="
    );
    let logout =
        a.transport.lock().unwrap().call("private/logout", &json!({ "invalidate_token": true }));
    println!(
        "  logout of the placing session: {}",
        logout.map_or_else(|e| err_s(e.error()), |_| "ok".into())
    );
    let again = outcome(a.submit_order(
        &limit(ORDER_CLIENT_ID_INVERSE, &inverse.symbol, own.qty, own.price),
        &table(),
    ));
    let copies = c.by_label("BTC", ORDER_CLIENT_ID_INVERSE).len();
    println!(
        "  re-submit of {ORDER_CLIENT_ID_INVERSE} -> {again:?}; orders under the label now: {copies}"
    );
    if copies > 1 {
        placed_count += 1;
        assert!(placed_count <= MAX_ORDERS, "order budget exceeded");
        println!(
            "  the logout did not sever the session: the frame was delivered as a real second order; the T1 path was NOT exercised"
        );
        for o in c.by_label("BTC", ORDER_CLIENT_ID_INVERSE) {
            if o["order_id"].as_str() != Some(own.order_id.as_str()) {
                let id = o["order_id"].clone();
                let r = c.rpc("private/cancel", &json!({ "order_id": id }));
                println!("  duplicate {id} cancelled: {}", r.is_ok());
            }
        }
    } else {
        match &again {
            Event::OrderAccepted(accepted) => {
                let id = accepted.venue_order_id.as_ref().map(|v| v.as_str().to_string());
                assert_eq!(
                    id.as_deref(),
                    Some(own.order_id.as_str()),
                    "the re-query must find the BTC order under its own venue id"
                );
                println!(
                    "  T1 PROVED: ambiguous submit -> label re-query in BTC -> adopted {}",
                    own.order_id
                );
            }
            Event::OrderRejected(r) => {
                // A reject here is a definite send failure in the venue's or transport's own
                // words: an empty label answer says nothing (`vike_bridge_core`'s
                // `resolve_ambiguous_submit`).
                println!(
                    "  the send failed definitely ({:?}); the T1 path was NOT exercised",
                    r.error
                );
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    // ---- 6. a cancel of an order this client never submitted ---------------------------------------
    println!("\n===== 6. CANCEL MISS =====");
    let a2 = client(&key, &secret, &inverse);
    let restart = place(
        &a2,
        &mut placed_count,
        ORDER_CLIENT_ID_RESTART,
        &inverse.symbol,
        inverse.properties.tick_size,
    );
    a2.cancel_order(vike_order_sessions::test_support::key(ORDER_CLIENT_ID_INVERSE), &table())
        .expect("cancel of an order the client never submitted");
    assert_cancelled(&mut c, &own);
    println!("  A2 cancelled {ORDER_CLIENT_ID_INVERSE} it never submitted");
    let fresh = client(&key, &secret, &inverse);
    fresh
        .cancel_order(vike_order_sessions::test_support::key(ORDER_CLIENT_ID_RESTART), &table())
        .expect("cancel of an order a fresh client never submitted");
    assert_cancelled(&mut c, &restart);
    println!("  a fresh client cancelled {ORDER_CLIENT_ID_RESTART} it never submitted");
    fresh
        .cancel_order(vike_order_sessions::test_support::key(ORDER_CLIENT_ID_ABSENT), &table())
        .expect("an absent label is a no-op");
    println!("  an absent label is Ok(()), no order touched");
    b.cancel_order(vike_order_sessions::test_support::key(ORDER_CLIENT_ID_USDC), &table())
        .expect("cancel by the client's own map");
    assert_cancelled(&mut c, &usdc);

    // ---- 6b. a dated future and a USDC option (decision 0233) ----------------------------------------
    println!("\n===== 6b. DATED FUTURE and USDC OPTION =====");
    let now = vike_model::now_ms();
    let listed = |currency: &str, kind: &str| -> Vec<Value> {
        public(
            "/api/v2/public/get_instruments",
            &[("currency", currency.into()), ("kind", kind.into()), ("expired", "false".into())],
        )
        .as_array()
        .cloned()
        .unwrap_or_default()
    };
    let days = |r: &Value| (r["expiration_timestamp"].as_i64().unwrap_or(0) - now) / 86_400_000;
    let dated = listed("BTC", "future")
        .into_iter()
        .find(|r| r["settlement_period"] != "perpetual" && days(r) >= 3)
        .and_then(|r| r["instrument_name"].as_str().map(String::from))
        .expect("a dated BTC future at least 3 days out is listed");
    let d =
        place(&a2, &mut placed_count, ORDER_CLIENT_ID_DATED, &dated, inverse.properties.tick_size);
    read_back(&mut c, &d, &dated, "BTC", "ETH");
    a2.cancel_order(vike_order_sessions::test_support::key(ORDER_CLIENT_ID_DATED), &table())
        .expect("cancel the dated future's far order");
    assert_cancelled(&mut c, &d);
    println!(
        "  the inverse mount signed the dated future {dated} on its own grid and cancelled it"
    );

    let index = public("/api/v2/public/get_index_price", &[("index_name", "btc_usd".into())])
        ["index_price"]
        .as_f64()
        .expect("the BTC index");
    let option = listed("USDC", "option")
        .into_iter()
        .filter(|r| {
            r["base_currency"] == "BTC" && r["option_type"] == "call" && (4..=14).contains(&days(r))
        })
        .min_by(|x, y| {
            let gap = |r: &Value| (r["strike"].as_f64().unwrap_or(0.0) - index).abs();
            gap(x).total_cmp(&gap(y))
        })
        .expect("a BTC call 4 to 14 days out is listed in the USDC book");
    let opt = option["instrument_name"].as_str().expect("name").to_string();
    let lot = option["min_trade_amount"].as_f64().expect("the option's minimum");
    let mark = public("/api/v2/public/ticker", &[("instrument_name", opt.clone())])["mark_price"]
        .as_f64()
        .expect("the option's mark");
    // half the mark on the 5 tier (every price below 1000 USDC), so the grid is the base tick's
    let px = ((mark * 0.5 / 5.0).floor() * 5.0).max(5.0);
    assert!(px < 1000.0, "{opt}: a mark of {mark} puts the far price on the 20 tier");
    let event = outcome(b.submit_order(&limit(ORDER_CLIENT_ID_OPT, &opt, lot, px), &table()));
    let Event::OrderAccepted(accepted) = event else { panic!("the option's far buy: {event:?}") };
    placed_count += 1;
    assert!(placed_count <= MAX_ORDERS, "order budget exceeded");
    let oid = accepted.venue_order_id.as_ref().map(|v| v.as_str().to_string()).expect("a venue id");
    let state = c.rpc("private/get_order_state", &json!({ "order_id": oid })).expect("by id");
    assert_eq!(state["order_state"], "open", "{state}");
    assert_eq!(state["instrument_name"], opt.as_str());
    assert!((state["price"].as_f64().unwrap_or(0.0) - px).abs() < 1e-9, "{state}");
    assert_eq!(state["reduce_only"], json!(false), "a BUY opens a long: {state}");
    println!(
        "  the linear mount signed the USDC option {opt}: {lot} at {px} (mark {mark}), resting"
    );
    // the long-only fence through the production client: a SALE-TO-OPEN must be refused by the venue
    let sale = OrderRequest { side: -1, ..limit(ORDER_CLIENT_ID_OPT_SELL, &opt, lot, px * 4.0) };
    match outcome(b.submit_order(&sale, &table())) {
        Event::OrderRejected(r) => {
            let why = r.error.map(vike_errors::NestedError::written).expect("a typed refusal");
            let words = error_texts(&why).join(" ");
            let said = RefusalBridgeCoreOrder::Said { words: String::new() }.error_code().id;
            assert!(
                why.id == said && words.contains("invalid_reduce_only_order"),
                "the venue's words: {why:?}"
            );
            println!("  sale-to-open of {opt} refused: {words}");
        }
        other => panic!("a sale-to-open of an added option must be refused: {other:?}"),
    }
    b.cancel_order(vike_order_sessions::test_support::key(ORDER_CLIENT_ID_OPT), &table())
        .expect("cancel the option's far order");
    let state = c.rpc("private/get_order_state", &json!({ "order_id": oid })).expect("by id");
    assert_eq!(state["order_state"], "cancelled", "{state}");

    // ---- 7. the end ---------------------------------------------------------------------------------
    println!("\n===== 7. END =====");
    let left = c.open_ours();
    assert!(left.is_empty(), "orders still rest under {PREFIX}: {left:?}");
    assert_eq!(c.positions(), baseline, "the drill opened a position");
    println!(
        "orders that reached the venue: {placed_count} (cap {MAX_ORDERS}); resting: 0; positions unchanged"
    );
    for rest in [&a, &a2, &b, &fresh] {
        rest.detach();
    }
}
