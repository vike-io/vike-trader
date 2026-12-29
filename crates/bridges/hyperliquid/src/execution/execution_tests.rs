//! Pure command→action→event wiring — a fake [`HyperliquidExchange`] (NO network, NO real orders) proves:
//! `submit_batch` is ONE native `order` action of N wires; a market order is emulated as an `Ioc`
//! at ±5% off the fake mid; `cancel`/`modify` build the native `cancelByCloid`/`modify` actions
//! (modify keyed by the resting oid); and every failure path (build error, definite transport
//! error) synthesizes the terminal reject while the ambiguous timeout does NOT.
use super::*;
use serde_json::json;
use std::assert_matches;
use std::collections::VecDeque;
use std::time::Instant;
use vike_bridge_core::confirm::DispatchLedger;
use vike_bridge_core::exec_actor::{ExecutionClientActor, ExecutionClientActorCommand};
use vike_bridge_core::execution_drive::{drain_ready, error_of};
use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
use vike_errors::ParamValue;
use vike_execution::event_channel;
use vike_execution::testing::RecordingClient;
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderStatus, OrderStatusReport};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::{key, table};

use crate::refusals::RefusalHyperliquidOrder;

/// Pins the routed hyperliquid row of `vike_venues::venue_time_in_force::venue_time_in_force` byte-for-byte.
/// NOTE the Fok→Ioc fold: the OPPOSITE direction of polymarket's Ioc→FOK (step-2 flip).
#[test]
fn hl_time_in_force_row_is_pinned() {
    assert_eq!(hl_time_in_force(TimeInForce::Gtc), "Gtc");
    assert_eq!(hl_time_in_force(TimeInForce::Ioc), "Ioc");
    assert_eq!(hl_time_in_force(TimeInForce::Fok), "Ioc");
    assert_eq!(hl_time_in_force(TimeInForce::Gtd), "Gtc");
    assert_eq!(hl_time_in_force(TimeInForce::Day), "Gtc");
    // post-only is the venue's own `Alo` (add liquidity only)
    assert_eq!(hl_time_in_force(TimeInForce::PostOnly), "Alo");
}

/// POST-ONLY goes out as `Alo` on a plain limit order, and on nothing else: a market order (the
/// emulated `Ioc`) or a trigger order would drop the flag and take liquidity, so the adapter refuses
/// them whole, in words, with nothing sent.
#[test]
fn post_only_rides_the_wire_as_alo_and_only_on_a_limit_order() {
    let (tx, _rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    let mut po = limit_request("po1", 1, 47_000.0, 0.01);
    po.time_in_force = TimeInForce::PostOnly;
    st.submit(&symbology(), std::slice::from_ref(&po));
    {
        let actions = st.exchange.actions.lock().unwrap();
        match &actions[0] {
            Action::Order(a) => match &a.orders[0].order_type {
                OrderKind::Limit(l) => assert_eq!(l.tif, "Alo"),
                other => panic!("expected a limit order, got {other:?}"),
            },
            other => panic!("expected an Order action, got {other:?}"),
        }
    }

    let (tx, mut rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    let mut market = limit_request("po2", 1, 47_000.0, 0.01);
    market.order_type = vike_model::OrderType::Market;
    market.price = None;
    market.time_in_force = TimeInForce::PostOnly;
    let mut stop = stop_request("po3", -1, 46_000.0, None, 0.01);
    stop.time_in_force = TimeInForce::PostOnly;
    st.submit(&symbology(), &[market, stop]);
    assert!(st.exchange.actions.lock().unwrap().is_empty(), "nothing is sent");
    let mut refused = Vec::new();
    while let Ok(ingest) = rx.try_recv() {
        if let Some(Event::OrderRejected(r)) = ingest.into_venue_event() {
            refused.push(r.error.map(vike_errors::NestedError::written));
        }
    }
    let needs_limit =
        |order_type| RefusalHyperliquidOrder::PostOnlyNeedsLimit { order_type }.checked_error();
    assert_eq!(
        refused,
        [needs_limit(vike_model::OrderType::Market), needs_limit(vike_model::OrderType::Stop)],
        "PostOnly needs a plain limit order"
    );
}

fn symbology() -> Symbology {
    let meta = json!({"universe":[
        {"name":"BTC","szDecimals":5,"maxLeverage":40},
        {"name":"ETH","szDecimals":4,"maxLeverage":25}
    ]});
    let spot = json!({
        "tokens":[
            {"name":"USDC","szDecimals":8,"index":0},
            {"name":"PURR","szDecimals":0,"index":1},
            {"name":"HYPE","szDecimals":2,"index":150}
        ],
        "universe":[
            {"name":"PURR/USDC","tokens":[1,0],"index":0},
            {"name":"@107","tokens":[150,0],"index":107}
        ]
    });
    Symbology::from_meta(&meta, &spot)
}

#[derive(Default)]
struct FakeExchange {
    actions: Mutex<Vec<Action>>,
    responses: Mutex<VecDeque<Result<Value, VenueApiError>>>,
    mid: Option<f64>,
    /// What an `orderStatus`-by-cloid requery answers, and how many were asked.
    status_oid: Option<u64>,
    /// The `orderStatus` request itself fails (a transport error, not a "not open" answer).
    status_fails: bool,
    /// The venue answers `unknownOid` (a DEFINITIVE not-open) instead of a lagging canceled/filled.
    status_unknown: bool,
    status_calls: Mutex<u32>,
    /// What `frontendOpenOrders` lists (a row's venue coin on its `symbol`), and whether that read
    /// fails (a transport error, not an empty list).
    open_orders: Vec<OrderStatusReport>,
    open_orders_fails: bool,
    /// What `info` answers, keyed by the request's `type`, or `type:coin` for a per-coin read; a read
    /// with no entry FAILS, like a venue that is down.
    info_answers: HashMap<String, Value>,
    /// Every `info` body asked, in order.
    info_asked: Mutex<Vec<Value>>,
    /// The fake signs on mainnet instead of the testnet.
    mainnet: bool,
    /// Asked inside `place`: is `c1` already marked dispatched while its POST is in flight?
    watched_ledger: Option<Arc<DispatchLedger>>,
    dispatched_mid_post: Mutex<Vec<bool>>,
}
impl HyperliquidExchange for FakeExchange {
    fn info(&self, body: &Value) -> Result<Value, VenueApiError> {
        self.info_asked.lock().unwrap().push(body.clone());
        let ty = body.get("type").and_then(Value::as_str).unwrap_or_default();
        let per_coin = body.get("coin").and_then(Value::as_str).map(|c| format!("{ty}:{c}"));
        // A builder dex's read (`meta` with a `dex` param) is scripted as `type:dex:<name>`.
        let per_dex = body.get("dex").and_then(Value::as_str).map(|d| format!("{ty}:dex:{d}"));
        per_dex
            .and_then(|key| self.info_answers.get(&key))
            .or_else(|| per_coin.and_then(|key| self.info_answers.get(&key)))
            .or_else(|| self.info_answers.get(ty))
            .cloned()
            .ok_or_else(|| VenueApiError {
                code: 0,
                msg: format!("no scripted answer to {ty}"),
                http_status: None,
            })
    }
    fn resting_orders(&self, _sessions: &OrderSessions) -> Result<Vec<OrderStatusReport>, ()> {
        if self.open_orders_fails { Err(()) } else { Ok(self.open_orders.clone()) }
    }
    fn resting_oid(&self, _cloid: &str) -> Result<order_wire::OrderStatusAnswer, ()> {
        use order_wire::OrderStatusAnswer as A;
        *self.status_calls.lock().unwrap() += 1;
        if self.status_fails {
            return Err(());
        }
        Ok(match (self.status_oid, self.status_unknown) {
            (Some(oid), _) => A::Open(oid),
            (None, true) => A::UnknownOid,
            (None, false) => A::NotOpen,
        })
    }
    fn place(&self, action: &Action) -> Result<Value, VenueApiError> {
        if let Some(ledger) = &self.watched_ledger {
            self.dispatched_mid_post
                .lock()
                .unwrap()
                .push(ledger.provably_dispatched(key("c1"), None));
        }
        self.actions.lock().unwrap().push(action.clone());
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(json!({"status":"ok","response":{"data":{"statuses":[]}}})))
    }
    fn mid(&self, _coin: &str) -> Option<f64> {
        self.mid
    }
    fn network(&self) -> vike_model::VenueNetwork {
        if self.mainnet {
            vike_model::VenueNetwork::Mainnet
        } else {
            vike_model::VenueNetwork::Testnet
        }
    }
    fn master(&self) -> &str {
        "0xmaster"
    }
}

/// An `ExecutionState` at the venue's historical band — so every pre-existing test below keeps
/// asserting the exact prices it always did.
fn state(exchange: FakeExchange, events: EventSender) -> ExecutionState<FakeExchange> {
    state_with_slippage(exchange, events, DEFAULT_MARKET_SLIPPAGE)
}

fn state_with_slippage(
    exchange: FakeExchange,
    events: EventSender,
    slippage: f64,
) -> ExecutionState<FakeExchange> {
    ExecutionState {
        exchange,
        registry: OrderClientIdVenueRegistry::new(),
        events,
        // The test's keys are the process's test table's (`limit_request`'s `key`), so the code reads them in it too.
        sessions: table(),
        orders: vike_execution::OrderKeyIndex::default(),
        builder: None,
        slippage,
        margin: crate::account::modes::MarginGuard::default(),
        wallet: None,
        ledger: Arc::default(),
        grids: None,
    }
}

fn limit_request(order_client_id: &str, side: i32, price: f64, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: "BTCUSDC.P".into(),
        side,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(price),
        ..Default::default()
    }
}

/// A "stop" request: `trigger` is the activation price; `limit = None` ⇒ stop-MARKET, `Some(px)`
/// ⇒ stop-LIMIT.
fn stop_request(
    order_client_id: &str,
    side: i32,
    trigger: f64,
    limit: Option<f64>,
    qty: f64,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: "BTCUSDC.P".into(),
        side,
        qty,
        order_type: vike_model::OrderType::Stop,
        price: limit,
        trigger_price: Some(trigger),
        ..Default::default()
    }
}

fn kind(e: &Event) -> &'static str {
    match e {
        Event::OrderSubmitted(_) => "Submitted",
        Event::OrderAccepted(_) => "Accepted",
        Event::OrderRejected(_) => "Rejected",
        Event::OrderCanceled(_) => "Canceled",
        Event::OrderCancelRejected(_) => "CancelRejected",
        Event::OrderModified(_) => "Modified",
        Event::OrderModifyRejected(_) => "ModifyRejected",
        Event::OrderFilled(_) => "Filled",
        Event::OrderPartiallyFilled(_) => "PartiallyFilled",
        Event::Fill(_) => "Fill",
        _ => "other",
    }
}

#[test]
fn submit_batch_is_one_native_order_action() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([Ok(json!({"status":"ok","response":{"data":{
            "statuses":[{"resting":{"oid":11}},{"resting":{"oid":12}}]
        }}}))])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    let reqs = vec![limit_request("c1", 1, 50000.0, 0.01), limit_request("c2", -1, 51000.0, 0.02)];
    st.submit(&symbology(), &reqs);

    let actions = st.exchange.actions.lock().unwrap();
    assert_eq!(actions.len(), 1, "native batch: ONE action for N orders");
    match &actions[0] {
        Action::Order(a) => {
            assert_eq!(a.orders.len(), 2);
            assert_eq!(a.grouping, "na");
            assert_eq!(a.orders[0].asset, 0); // BTC = universe index 0
            assert!(a.orders[0].is_buy);
            assert!(!a.orders[1].is_buy);
            assert_eq!(a.orders[0].limit_px, "50000");
            assert_matches!(&a.orders[0].order_type, OrderKind::Limit(l) if l.tif == "Gtc");
            assert!(a.orders[0].cloid.is_some(), "cloid derived + set on the wire");
        }
        other => panic!("expected an Order action, got {other:?}"),
    }
    drop(actions);

    let evs = drain_ready(|| rx.try_recv().ok());
    assert_eq!(
        evs.iter().map(kind).collect::<Vec<_>>(),
        vec!["Submitted", "Submitted", "Accepted", "Accepted"]
    );
    assert_eq!(st.meta("c1").oid, Some(11), "resting oid captured for modify");
}

/// **Any core perp is placeable (decision 0174), proven on the wire builder**: an order on a coin
/// other than the first is signed on THAT coin's asset index with its own `szDecimals` size and its
/// own price clamp (five significant figures, then `6 - szDecimals` decimals), its cancel finds the
/// same asset by order client id, and a coin the loaded symbology lacks is a terminal local reject with nothing
/// on the wire (never an order on another coin's asset).
#[test]
fn an_order_on_another_core_coin_is_signed_on_its_own_asset_and_cancels_there() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([
            Ok(json!({"status":"ok","response":{"data":{
                "statuses":[{"resting":{"oid":21}},{"resting":{"oid":22}}]}}})),
            Ok(json!({"status":"ok","response":{"data":{"statuses":["success"]}}})),
        ])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    let mut eth = limit_request("c-eth", 1, 3000.123456, 0.123456);
    eth.symbol = "ETHUSDC.P".into();
    let mut nope = limit_request("c-nope", 1, 1.0, 1.0);
    nope.symbol = "KNOPEUSDC.P".into();
    st.submit(&symbology(), &[limit_request("c-btc", 1, 50000.0, 0.01), eth, nope]);

    st.cancel(&[key("c-eth")]);
    let actions = st.exchange.actions.lock().unwrap();
    assert_eq!(actions.len(), 2, "the unknown coin put nothing on the wire: one order, one cancel");
    match &actions[0] {
        Action::Order(a) => {
            let wires: Vec<(u32, &str, &str)> =
                a.orders.iter().map(|o| (o.asset, o.limit_px.as_str(), o.sz.as_str())).collect();
            // BTC is universe index 0 (szDecimals 5), ETH index 1 (szDecimals 4: size floored to
            // 4 dp, price rounded to 5 significant figures, then to 6 - 4 = 2 decimals).
            assert_eq!(wires, vec![(0, "50000", "0.01"), (1, "3000.1", "0.1234")]);
        }
        other => panic!("expected an Order action, got {other:?}"),
    }
    match &actions[1] {
        Action::CancelByCloid(c) => {
            let got: Vec<u32> = c.cancels.iter().map(|x| x.asset).collect();
            assert_eq!(
                got,
                vec![1],
                "the cancel is keyed by the ETH asset the order was placed on"
            );
        }
        other => panic!("expected a CancelByCloid, got {other:?}"),
    }
    drop(actions);
    let evs = drain_ready(|| rx.try_recv().ok());
    let nope_reject = evs.iter().find_map(|e| match e {
        Event::OrderRejected(r) if r.order_client_id == key("c-nope") => {
            Some(r.error.map(vike_errors::NestedError::written))
        }
        _ => None,
    });
    let unknown = RefusalHyperliquidOrder::UnknownSymbolTestnet { symbol: "KNOPEUSDC.P".into() };
    assert_eq!(
        nope_reject,
        Some(unknown.checked_error()),
        "a coin the symbology lacks is a terminal reject: {evs:?}"
    );
}

/// **An order names its instrument by its USER name** (decision 0290): `BTCUSDC.P` signs the perpetual's asset 0,
/// `HYPEUSDC` the spot pair's 10107 (10000 + pair 107), and the spot fill the venue streams on coin `@107` books as
/// `HYPEUSDC`. The old spellings (`BTC`, `HYPE/USDC`) name no row: a terminal reject, nothing on the wire.
#[test]
fn a_user_name_signs_its_rows_asset_and_its_fill_books_under_it() {
    let (tx, mut rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    let btc = limit_request("u-btc", 1, 50000.0, 0.01);
    let hype = OrderRequest { symbol: "HYPEUSDC".into(), ..limit_request("u-hype", 1, 25.0, 1.0) };
    let old = |order_client_id: &str, symbol: &str| OrderRequest {
        symbol: symbol.into(),
        ..limit_request(order_client_id, 1, 1.0, 1.0)
    };
    st.submit(&symbology(), &[btc, hype, old("u-old", "BTC"), old("u-pair", "HYPE/USDC")]);
    match st.exchange.actions.lock().unwrap().as_slice() {
        [Action::Order(a)] => {
            let assets: Vec<u32> = a.orders.iter().map(|o| o.asset).collect();
            assert_eq!(assets, [0, 10_107], "BTCUSDC.P is asset 0, HYPEUSDC 10000 + 107");
        }
        other => panic!("expected one Order action, got {other:?}"),
    }
    let refused: Vec<OrderIdKey> = drain_ready(|| rx.try_recv().ok())
        .into_iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) => Some(r.order_client_id),
            _ => None,
        })
        .collect();
    assert_eq!(refused, [key("u-old"), key("u-pair")], "an old spelling names no row");

    let frame = json!({"channel":"userFills","data":{"isSnapshot":false,"fills":[{
        "coin":"@107","px":"25","sz":"1","side":"B","time":3,"oid":5,
        "cloid":cloid_from_order_client_id("u-hype"),"tid":778,"crossed":true,"fee":"0.01",
        "feeToken":"USDC"}]}});
    let events = crate::execution::user_data::map_frame_to_events(
        &frame,
        &symbology(),
        &st.registry,
        &table(),
        &AtomicBool::new(true),
        0,
    );
    match events.as_slice() {
        [Event::Fill(f)] => {
            assert_eq!(f.symbol.as_str(), "HYPEUSDC", "the wire coin @107 books as the user name");
            assert_eq!(f.order_client_id, key("u-hype"));
        }
        other => panic!("expected one Fill, got {other:?}"),
    }
}

/// **An opening order on the other wallet's product is refused in words before anything is sent, and a closing one
/// goes** (`crate::reconcile::WalletGuard`, the owner's ruling of 2026-12-28): a perpetual mount whose account's mode no
/// read has answered yet (fail closed) refuses the spot BUY with a terminal `OrderRejected` naming
/// `hyperliquid.account.other_wallet`, after its `OrderSubmitted`, and signs the spot SELL and the perpetual in the
/// same batch. The modes' table is the guard's own test (`crate::reconcile`'s tests).
#[test]
fn an_opening_order_on_the_other_wallets_product_is_refused_before_anything_is_sent() {
    let (tx, mut rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    let recon = crate::ReconcileClientHyperliquid::new(
        crate::test_support::seed_transport(vike_model::VenueNetwork::Testnet),
        "0xmaster",
        vike_model::AssetClass::CryptoPerp,
        table(),
    );
    st.wallet = Some(recon.wallet_guard());
    let spot = |order_client_id: &str, side: i32| OrderRequest {
        symbol: "HYPEUSDC".into(),
        ..limit_request(order_client_id, side, 25.0, 1.0)
    };
    st.submit(
        &symbology(),
        &[spot("w-buy", 1), spot("w-sell", -1), limit_request("w-btc", 1, 50000.0, 0.01)],
    );
    match st.exchange.actions.lock().unwrap().as_slice() {
        [Action::Order(a)] => {
            let wires: Vec<(u32, bool)> = a.orders.iter().map(|o| (o.asset, o.is_buy)).collect();
            assert_eq!(
                wires,
                [(10_107, false), (0, true)],
                "the sell and the perpetual are signed"
            );
        }
        other => panic!("expected one Order action, got {other:?}"),
    }
    let evs = drain_ready(|| rx.try_recv().ok());
    let refused: Vec<_> = evs
        .iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) => {
                Some((r.order_client_id, r.error.map(vike_errors::NestedError::written)))
            }
            _ => None,
        })
        .collect();
    let other_wallet =
        crate::refusals::RefusalHyperliquidAccount::OtherWallet { symbol: "HYPEUSDC".into() };
    assert!(other_wallet.checked_error().is_some(), "the refusal renders back to its words");
    assert_eq!(refused, [(key("w-buy"), other_wallet.checked_error())], "{evs:?}");
    let submitted = evs.iter().filter(|e| matches!(e, Event::OrderSubmitted(_))).count();
    assert_eq!(submitted, 3, "each order is said submitted first: {evs:?}");
}

/// The exec-level wiring twin of `signing::action::tests::
/// order_wire_carries_builder_when_configured_and_omits_when_not` — proves `ExecutionState::submit`
/// actually carries `self.builder` onto the sent `Action`, and that the default `None` (no
/// `.env` config) omits it entirely, exactly like before this field existed.
#[test]
fn submit_carries_the_configured_builder_and_omits_it_when_unset() {
    let (tx, _rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    st.builder = Some(HyperliquidBuilderFee { address: "0x0c8d".to_string(), fee_tenths_bp: 0 });
    st.submit(&symbology(), &[limit_request("c1", 1, 50000.0, 0.01)]);
    let actions = st.exchange.actions.lock().unwrap();
    match &actions[0] {
        Action::Order(a) => assert_eq!(
            a.builder,
            Some(HyperliquidBuilderFee { address: "0x0c8d".to_string(), fee_tenths_bp: 0 })
        ),
        other => panic!("expected an Order action, got {other:?}"),
    }
    drop(actions);

    let (tx2, _rx2) = event_channel(64);
    let mut st2 = state(FakeExchange::default(), tx2); // builder: None (the default state)
    st2.submit(&symbology(), &[limit_request("c2", 1, 50000.0, 0.01)]);
    let actions2 = st2.exchange.actions.lock().unwrap();
    match &actions2[0] {
        Action::Order(a) => {
            assert!(a.builder.is_none(), "unconfigured ⇒ no builder on the wire")
        }
        other => panic!("expected an Order action, got {other:?}"),
    }
}

#[test]
fn market_order_is_emulated_ioc_at_slippage() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        mid: Some(50000.0),
        responses: Mutex::new(VecDeque::from([Ok(json!({"status":"ok","response":{"data":{
            "statuses":[{"filled":{"totalSz":"0.01","avgPx":"52000","oid":9}}]
        }}}))])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    let req = OrderRequest {
        order_client_id: key("m1"),
        venue: VENUE,
        symbol: "BTCUSDC.P".into(),
        side: 1,
        qty: 0.01,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    st.submit(&symbology(), std::slice::from_ref(&req));

    let actions = st.exchange.actions.lock().unwrap();
    match &actions[0] {
        Action::Order(a) => {
            assert_matches!(&a.orders[0].order_type, OrderKind::Limit(l) if l.tif == "Ioc");
            // buy mid*1.05 = 52500, clamped to the BTC grid.
            assert_eq!(a.orders[0].limit_px, "52500");
        }
        other => panic!("{other:?}"),
    }
    drop(actions);
    // `filled` is the venue's whole answer to this order: the accept is said ahead of the fill, whose end waits for
    // its `userFills` rows (the pump sends it)
    assert_eq!(
        drain_ready(|| rx.try_recv().ok()).iter().map(kind).collect::<Vec<_>>(),
        vec!["Submitted", "Accepted"]
    );
}

// --- An order the venue fills in its ANSWER carries its own accept ------------------------------------
//
// the CI box 2026-10-24 (the b6 drill, testnet account, a crossing limit): the venue answered the place with
// `filled`, the bridge sent `OrderSubmitted` and then `OrderFilled`, and the engine's order table has no
// `Submitted -> Filled` edge: `terminal event dropped on a live order ... status="SUBMITTED"`, the order
// stayed SUBMITTED for good and the next reconcile pass held an `OrphanLocalOrder` for it.

fn market_buy(order_client_id: &str, qty: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: "BTCUSDC.P".into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    }
}

/// The venue's whole answer to a place that crossed the book: `filled`, and no `resting` row.
fn filled_answer(total_sz: &str, oid: u64) -> Value {
    json!({"status":"ok","response":{"data":{"statuses":[
        {"filled":{"totalSz":total_sz,"avgPx":"52000","oid":oid}}]}}})
}

/// `reqs` submitted as one batch against a fake venue (mid 50000) that answers the place with
/// `answer`: what exec put on the lane, in order, and the exec state left behind.
fn submit_against(
    reqs: &[OrderRequest],
    answer: Value,
) -> (Vec<Event>, ExecutionState<FakeExchange>) {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        mid: Some(50000.0),
        responses: Mutex::new(VecDeque::from([Ok(answer)])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    st.submit(&symbology(), reqs);
    (drain_ready(|| rx.try_recv().ok()), st)
}

/// The WS pump's part of the same fill through the REAL decode, in the order it sends it: the `userFills` row (the
/// bare `Fill`: the commission, and the only thing that moves the position) with the answer's held end right after it,
/// then the `orderUpdates` `filled` row's end, covered at once. Both ends carry the row's trade id.
fn websocket_instant_fill(
    st: &ExecutionState<FakeExchange>,
    order_client_id: &str,
    oid: u64,
) -> Vec<Event> {
    let mut pumped = websocket_fill_row(st, order_client_id, oid);
    pumped.extend(websocket_row(st, order_client_id, oid, "filled"));
    assert_eq!(
        pumped.iter().map(kind).collect::<Vec<_>>(),
        ["Fill", "Filled", "Filled"],
        "the row, the answer's end, the row's own end"
    );
    pumped
}

/// What the WS pump decodes the instant fill's `userFills` row (trade 777, the whole 0.01 at 52000) to.
fn websocket_fill_row(
    st: &ExecutionState<FakeExchange>,
    order_client_id: &str,
    oid: u64,
) -> Vec<Event> {
    let cloid = cloid_from_order_client_id(order_client_id);
    let frame = json!({"channel":"userFills","data":{"isSnapshot":false,"fills":[{
        "coin":"BTC","px":"52000","sz":"0.01","side":"B","time":3,"oid":oid,"cloid":cloid,
        "tid":777,"crossed":true,"fee":"0.1","feeToken":"USDC"}]}});
    crate::execution::user_data::map_frame_to_events(
        &frame,
        &symbology(),
        &st.registry,
        &table(),
        &AtomicBool::new(true),
        0,
    )
}

/// An engine mounted on BTC that holds `req` as the core registers a submit (`Initialized`), with
/// `events` folded through it in arrival order.
fn fold(
    req: &OrderRequest,
    events: &[Event],
) -> vike_execution::Engine<RecordingClient<OrderSessions>> {
    use vike_execution::{Account, BalanceMode, Engine, EventBusOutbox, EventHandler};
    use vike_risk::RiskGate;
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(vike_model::RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        VENUE,
        "BTCUSDC.P",
    );
    // The engine reads the events' keys in the test's table, and files the order under the same one.
    engine.share_sessions(table());
    engine.registry.insert(req.order_client_id, vike_model::OrderRecord::new(req.clone()));
    let mut outbox = EventBusOutbox::default();
    for event in events {
        engine.on_event(event, &mut outbox);
    }
    engine
}

/// THE FIX. The instant fill's exec lane is `Submitted`, `Accepted` (naming the venue's oid); its wrap
/// goes out on the pump right after the `userFills` row (the bare `Fill`) under the row's trade id: the
/// order walks the table's own edges and ends `Filled` with the venue's quantity and average price, the
/// position moves on the row, and nothing is refused. The `orderUpdates` wrap of the same fill (the same
/// trade id) is the second delivery of the wrap and is dropped by the engine's dedup, so the response's
/// own average stands.
#[test]
fn an_order_filled_in_the_venues_answer_is_accepted_first_and_ends_filled() {
    let req = market_buy("m1", 0.01);
    let (mut events, st) = submit_against(std::slice::from_ref(&req), filled_answer("0.01", 9));
    assert_eq!(events.iter().map(kind).collect::<Vec<_>>(), ["Submitted", "Accepted"]);
    assert_matches!(&events[1], Event::OrderAccepted(a)
        if a.order_client_id == key("m1") && a.venue_order_id.as_ref().map(|v| v.as_str()) == Some("9"));
    // the instantly filled order is not a resting one: a modify of it still has no oid to aim at
    assert_eq!(st.meta("m1").oid, None);

    events.extend(websocket_instant_fill(&st, "m1", 9));
    let engine = fold(&req, &events);
    let order = &engine.registry[&key("m1")];
    assert_eq!(order.status, OrderStatus::Filled);
    assert_eq!(order.filled_qty, 0.01);
    assert!((order.average_fill_price - 52000.0).abs() < 1e-6, "avg {}", order.average_fill_price);
    assert_eq!(order.venue_order_id.as_ref().map(|v| v.as_str()), Some("9"));
    assert_eq!(
        engine.closing_events_dropped_order_still_live, 0,
        "no terminal refused on a live order"
    );
    assert!(order.deferred_events.is_empty());
    assert_eq!(engine.position_size(vike_model::events::PositionSide::Both), 0.01);
}

/// THE CONTROL: the lane order before the fix (no accept). It documents what the accept cures and
/// proves the harness CAN strand the order: `Submitted + OrderFilled` is not an edge, so the order
/// rests SUBMITTED with nothing filled while the account (the bare `Fill`) holds the position.
#[test]
fn without_the_accept_the_filled_order_is_stranded_submitted() {
    let req = market_buy("m1", 0.01);
    let (events, st) = submit_against(std::slice::from_ref(&req), filled_answer("0.01", 9));
    let pumped = websocket_instant_fill(&st, "m1", 9);
    let mut inverted: Vec<Event> =
        events.into_iter().filter(|e| !matches!(e, Event::OrderAccepted(_))).collect();
    inverted.extend(pumped);
    let engine = fold(&req, &inverted);
    let order = &engine.registry[&key("m1")];
    assert_eq!(order.status, OrderStatus::Submitted);
    assert_eq!(order.filled_qty, 0.0);
    assert!(engine.closing_events_dropped_order_still_live > 0);
    assert_eq!(engine.position_size(vike_model::events::PositionSide::Both), 0.01);
}

/// An IOC that fills only part of its size is answered `filled` with a smaller `totalSz`: accepted
/// first too, then `PartiallyFilled` with the filled part.
#[test]
fn a_partly_filled_answer_is_accepted_first_and_ends_partially_filled() {
    let req = market_buy("m1", 0.02);
    let (events, _st) = submit_against(std::slice::from_ref(&req), filled_answer("0.005", 9));
    assert_eq!(
        events.iter().map(kind).collect::<Vec<_>>(),
        ["Submitted", "Accepted", "PartiallyFilled"]
    );
    let engine = fold(&req, &events);
    let order = &engine.registry[&key("m1")];
    assert_eq!(order.status, OrderStatus::PartiallyFilled);
    assert_eq!(order.filled_qty, 0.005);
    assert_eq!(engine.closing_events_dropped_order_still_live, 0);
}

/// ONE native batch whose slots are answered differently: the accept is said for the filled slot only
/// (the resting slot's own `resting` row is its accept), each slot's events keep their slot order (the
/// filled slot's end waits for its rows), and only the resting order has an oid for a modify to aim at,
/// as before.
#[test]
fn only_the_filled_slot_of_a_batch_gets_a_synthesized_accept() {
    let resting = limit_request("c1", 1, 50000.0, 0.01);
    let instant = market_buy("c2", 0.01);
    let answer = json!({"status":"ok","response":{"data":{"statuses":[
        {"resting":{"oid":11}},
        {"filled":{"totalSz":"0.01","avgPx":"52000","oid":12}}]}}});
    let (events, mut st) = submit_against(&[resting.clone(), instant.clone()], answer);
    assert_eq!(
        events.iter().map(kind).collect::<Vec<_>>(),
        ["Submitted", "Submitted", "Accepted", "Accepted"]
    );
    let accepted: Vec<(OrderIdKey, Option<&str>)> = events
        .iter()
        .filter_map(|e| match e {
            Event::OrderAccepted(a) => {
                Some((a.order_client_id, a.venue_order_id.as_ref().map(|v| v.as_str())))
            }
            _ => None,
        })
        .collect();
    assert_eq!(accepted, [(key("c1"), Some("11")), (key("c2"), Some("12"))]);
    assert_eq!(st.meta("c1").oid, Some(11), "the resting order's oid is captured as before");
    assert_eq!(st.meta("c2").oid, None, "the filled order's is not");

    // and a modify of the filled one is still refused locally, nothing sent
    let (tx, mut rx) = event_channel(8);
    st.events = tx;
    st.modify(&symbology(), &instant, None, Some(50500.0), Instant::now());
    assert_matches!(drain_ready(|| rx.try_recv().ok()).as_slice(), [Event::OrderModifyRejected(m)]
        if m.error.map(vike_errors::NestedError::written) == RefusalHyperliquidOrder::NoRestingOrder.checked_error());
    assert_eq!(st.exchange.actions.lock().unwrap().len(), 1, "only the place was sent");
}

/// The residual the accept does NOT close, pinned: the WS rows can still beat the response to the
/// engine (an HTTP answer and a socket push race), the `filled` row's wrap sent after its `userFills`
/// row. The engine refuses that first wrap on the `Submitted` order and counts it (a warning in the
/// log), and the response's own `Accepted` and wrap (released by the pump's next frame) then land the
/// order `Filled` at the venue's own average: the reason the bridge dedups no wrap. (The answer's wrap goes out with
/// the pump's next frame or the exec thread's next tick.) Correct state, one
/// counted refusal.
#[test]
fn a_websocket_wrap_that_overtakes_the_answer_costs_one_counted_refusal_and_not_the_order() {
    let req = market_buy("m1", 0.01);
    let (events, st) = submit_against(std::slice::from_ref(&req), filled_answer("0.01", 9));
    let pumped = websocket_instant_fill(&st, "m1", 9);
    let (fill, answer_wrap, socket_wrap) = (&pumped[0], &pumped[1], &pumped[2]);
    // Submitted, then the socket's row and its wrap, then the answer's Accepted and wrap
    let raced = [&events[0], fill, socket_wrap, &events[1], answer_wrap].map(Event::clone);
    let engine = fold(&req, &raced);
    let order = &engine.registry[&key("m1")];
    assert_eq!(order.status, OrderStatus::Filled);
    assert_eq!(order.filled_qty, 0.01);
    assert!(
        (order.average_fill_price - 52000.0).abs() < 1e-6,
        "the answer's average, not the row's limit"
    );
    assert_eq!(engine.closing_events_dropped_order_still_live, 1, "the early wrap, counted");
    assert_eq!(engine.position_size(vike_model::events::PositionSide::Both), 0.01);
}

/// **The answer's end waits for its money**: the exec lane carries the accept the answer implies and nothing more, and
/// the answer's `OrderFilled` goes out on the pump right after the `userFills` row that covers it, under that row's
/// trade id, with the answer's own size and average.
#[test]
fn the_answers_wrap_goes_out_after_the_row_that_covers_it() {
    let req = market_buy("m1", 0.01);
    let (events, st) = submit_against(std::slice::from_ref(&req), filled_answer("0.01", 9));
    assert_eq!(
        events.iter().map(kind).collect::<Vec<_>>(),
        ["Submitted", "Accepted"],
        "the end is not on the exec lane"
    );
    assert_matches!(websocket_fill_row(&st, "m1", 9).as_slice(), [Event::Fill(f), Event::OrderFilled(w)]
        if f.trade_id.text().as_str() == "777"
            && w.fill.trade_id.text().as_str() == "777"
            && (w.fill.last_qty, w.fill.last_price) == (0.01, 52000.0));
}

/// **The exec thread's tick sends an end held past its deadline** (`ExecutionState::send_held_ends`), with no pump
/// frame to let it go (the socket down): as it came, no row of it having been counted. Inside the deadline the tick
/// sends nothing. The deadline runs on the pump's clock (here a virtual one: no sleep).
#[test]
fn the_exec_threads_tick_sends_an_end_held_past_its_deadline() {
    use crate::execution::registry::{WRAP_HOLD_DEADLINE, WrapRelease};
    let clock = vike_bridge_core::pump_clock::VirtualClock::new(1);
    let _seat = clock.enter();
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        mid: Some(50000.0),
        responses: Mutex::new(VecDeque::from([Ok(filled_answer("0.01", 9))])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    st.submit(&symbology(), &[market_buy("m1", 0.01)]);
    let lane = drain_ready(|| rx.try_recv().ok());
    assert_eq!(lane.iter().map(kind).collect::<Vec<_>>(), ["Submitted", "Accepted"]);
    clock.sleep(WRAP_HOLD_DEADLINE - std::time::Duration::from_secs(1));
    st.send_held_ends(WrapRelease::Tick);
    assert!(drain_ready(|| rx.try_recv().ok()).is_empty(), "inside the deadline");
    clock.sleep(std::time::Duration::from_secs(1));
    st.send_held_ends(WrapRelease::Tick);
    assert_matches!(drain_ready(|| rx.try_recv().ok()).as_slice(), [Event::OrderFilled(w)]
        if w.fill.trade_id.text().as_str() == "9" && w.fill.last_qty == 0.01);
}

/// **The answer's end, already covered when it comes, goes out on the exec thread's next tick**, not at the pump's next
/// frame (up to the 30 s pong): the socket beat the HTTP answer, so its row and the row's own end went out first. Inside
/// the tick its row was counted in it waits, so it cannot overtake a row the pump decoded and has not sent yet.
#[test]
fn the_answers_end_covered_before_it_came_goes_out_on_the_next_tick() {
    use crate::execution::registry::{HELD_ENDS_TICK, WrapRelease};
    let clock = vike_bridge_core::pump_clock::VirtualClock::new(1);
    let _seat = clock.enter();
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        mid: Some(50000.0),
        responses: Mutex::new(VecDeque::from([Ok(filled_answer("0.01", 9))])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    // the cloid `submit` registers before the place, then the socket's row and the row's end ahead of the answer
    st.registry.register("m1");
    let mut pumped = websocket_fill_row(&st, "m1", 9);
    pumped.extend(websocket_row(&st, "m1", 9, "filled"));
    assert_eq!(pumped.iter().map(kind).collect::<Vec<_>>(), ["Fill", "Filled"]);
    st.submit(&symbology(), &[market_buy("m1", 0.01)]);
    let lane = drain_ready(|| rx.try_recv().ok());
    assert_eq!(lane.iter().map(kind).collect::<Vec<_>>(), ["Submitted", "Accepted"]);
    st.send_held_ends(WrapRelease::Tick);
    assert!(
        drain_ready(|| rx.try_recv().ok()).is_empty(),
        "inside the tick its row was counted in"
    );
    clock.sleep(HELD_ENDS_TICK);
    st.send_held_ends(WrapRelease::Tick);
    assert_matches!(drain_ready(|| rx.try_recv().ok()).as_slice(), [Event::OrderFilled(w)]
        if w.fill.trade_id.text().as_str() == "777" && w.fill.last_qty == 0.01);
}

/// **A graceful stop sends every end still held** (`ExecutionState::send_held_ends`, after the pump stopped): one
/// inside its deadline goes too, as it came, so the core is not left with the order open.
#[test]
fn a_graceful_stop_sends_every_end_still_held() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        mid: Some(50000.0),
        responses: Mutex::new(VecDeque::from([Ok(filled_answer("0.01", 9))])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    st.submit(&symbology(), &[market_buy("m1", 0.01)]);
    assert_eq!(drain_ready(|| rx.try_recv().ok()).len(), 2, "the submit and the accept");
    st.send_held_ends(crate::execution::registry::WrapRelease::All);
    assert_matches!(drain_ready(|| rx.try_recv().ok()).as_slice(), [Event::OrderFilled(w)]
        if w.fill.trade_id.text().as_str() == "9");
}

/// THE property that makes this safe to ship onto a live account: an operator who configures
/// nothing gets the exact band this adapter has always priced with. NO network — `market_slippage_for`
/// is the pure decision the composition root calls once, before anything is spawned.
#[test]
fn an_unset_band_is_the_historical_five_percent() {
    assert_eq!(market_slippage_for(None), DEFAULT_MARKET_SLIPPAGE);
    assert_eq!(market_slippage_for(None), 0.05, "the historical hardcoded MARKET_SLIPPAGE");
}

/// Drift alarm: the venue's own literal must itself be a legal band. If a future edit moves
/// `DEFAULT_MARKET_SLIPPAGE` outside the workspace bounds, the unset path would be pricing at a
/// value the config edge would refuse — the two must not be able to disagree.
#[test]
fn the_venue_default_is_within_the_workspace_bounds() {
    assert!(vike_model::market_slippage::is_usable_market_slippage(DEFAULT_MARKET_SLIPPAGE));
    // The ceiling IS this literal, which is what makes the knob a one-way ratchet.
    assert_eq!(DEFAULT_MARKET_SLIPPAGE, vike_model::market_slippage::MAX_MARKET_SLIPPAGE);
}

/// A configured band can only tighten: no value reaches the wire wider than the historical one.
#[test]
fn no_configured_band_can_price_more_aggressively_than_the_default() {
    for absurd in [0.5, 50.0, f64::INFINITY, f64::NAN, -1.0] {
        assert!(
            market_slippage_for(Some(absurd)) <= DEFAULT_MARKET_SLIPPAGE,
            "{absurd} widened the band"
        );
    }
    assert_eq!(market_slippage_for(Some(0.002)), 0.002, "a usable band rides through");
}

/// The tightened band on the real build path, BOTH sides — a buy prices UP, a sell prices DOWN.
/// Mid 50000 at 0.2% ⇒ buy 50100 / sell 49900 (vs 52500 / 47500 at the historical 5%).
#[test]
fn a_tightened_band_prices_both_sides_off_the_mid() {
    for (side, expected) in [(1i32, "50100"), (-1, "49900")] {
        let (tx, _rx) = event_channel(64);
        let fake = FakeExchange { mid: Some(50000.0), ..Default::default() };
        let mut st = state_with_slippage(fake, tx, 0.002);
        let req = OrderRequest {
            order_client_id: key("tight"),
            venue: VENUE,
            symbol: "BTCUSDC.P".into(),
            side,
            qty: 0.01,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        };
        st.submit(&symbology(), std::slice::from_ref(&req));
        let actions = st.exchange.actions.lock().unwrap();
        match &actions[0] {
            Action::Order(a) => {
                assert_eq!(a.orders[0].is_buy, side > 0);
                // Still an Ioc — only the band moved, never the order construction.
                assert_matches!(&a.orders[0].order_type, OrderKind::Limit(l) if l.tif == "Ioc");
                assert_eq!(a.orders[0].limit_px, expected, "side {side}");
            }
            other => panic!("{other:?}"),
        }
    }
}

/// The band bounds the PROTECTIVE stop too — the second, easily-forgotten site. A sell stop at
/// trigger 48000 with a 0.2% band prices at 47904, not the historical 45600.
#[test]
fn a_tightened_band_also_bounds_the_protective_stop_market() {
    let (tx, _rx) = event_channel(64);
    let mut st = state_with_slippage(FakeExchange::default(), tx, 0.002);
    let req = stop_request("s-tight", -1, 48000.0, None, 0.01);
    st.submit(&symbology(), std::slice::from_ref(&req));
    let actions = st.exchange.actions.lock().unwrap();
    match &actions[0] {
        Action::Order(a) => {
            match &a.orders[0].order_type {
                // The trigger LEVEL is untouched — only the protective bound moved.
                OrderKind::Trigger(t) => {
                    assert!(t.is_market);
                    assert_eq!(t.trigger_px, "48000");
                    assert_eq!(t.tpsl, "sl");
                }
                other => panic!("expected a Trigger, got {other:?}"),
            }
            assert_eq!(a.orders[0].limit_px, "47904");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn market_order_without_a_mid_is_rejected_locally() {
    let (tx, mut rx) = event_channel(64);
    let mut st = state(FakeExchange { mid: None, ..Default::default() }, tx);
    let req = OrderRequest {
        order_client_id: key("m2"),
        venue: VENUE,
        symbol: "BTCUSDC.P".into(),
        side: 1,
        qty: 0.01,
        order_type: vike_model::OrderType::Market,
        ..Default::default()
    };
    st.submit(&symbology(), std::slice::from_ref(&req));
    assert!(
        st.exchange.actions.lock().unwrap().is_empty(),
        "no action placed when the build fails"
    );
    let said = drain_ready(|| rx.try_recv().ok());
    assert_eq!(said.iter().map(kind).collect::<Vec<_>>(), vec!["Submitted", "Rejected"]);
    let Event::OrderRejected(r) = &said[1] else { panic!("{said:?}") };
    let no_mid = RefusalHyperliquidOrder::NoMid { symbol: "BTCUSDC.P".into() };
    assert_eq!(r.error.map(vike_errors::NestedError::written), no_mid.checked_error(), "not sent");
}

#[test]
fn stop_market_order_builds_trigger_kind_at_slippage() {
    let (tx, mut rx) = event_channel(64);
    // The venue parks a stop until it trips → "waitingForTrigger" (mapped to OrderAccepted).
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([Ok(json!({"status":"ok","response":{"data":{
            "statuses":["waitingForTrigger"]
        }}}))])),
        ..Default::default() // mid: None — a stop needs NO mid (unlike the emulated market)
    };
    let mut st = state(fake, tx);
    // A protective SELL stop for a long: trigger 48000, no limit ⇒ stop-MARKET.
    let req = stop_request("s1", -1, 48000.0, None, 0.01);
    st.submit(&symbology(), std::slice::from_ref(&req));

    let actions = st.exchange.actions.lock().unwrap();
    assert_eq!(actions.len(), 1, "one native order action, no mid fetch needed");
    match &actions[0] {
        Action::Order(a) => {
            assert_eq!(a.orders.len(), 1);
            assert!(!a.orders[0].is_buy);
            match &a.orders[0].order_type {
                OrderKind::Trigger(t) => {
                    assert!(t.is_market, "no limit price ⇒ stop-MARKET (is_market=true)");
                    assert_eq!(t.trigger_px, "48000");
                    assert_eq!(t.tpsl, "sl", "a plain stop is a stop-loss");
                }
                other => panic!("expected an OrderKind::Trigger, got {other:?}"),
            }
            // stop-MARKET limit_px = trigger*(1-5% slippage) for a sell = 45600 (aggressive bound).
            assert_eq!(a.orders[0].limit_px, "45600");
        }
        other => panic!("expected an Order action, got {other:?}"),
    }
    drop(actions);
    assert_eq!(
        drain_ready(|| rx.try_recv().ok()).iter().map(kind).collect::<Vec<_>>(),
        vec!["Submitted", "Accepted"]
    );
}

#[test]
fn stop_limit_order_builds_trigger_kind_with_resting_limit() {
    let (tx, _rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    // A SELL stop-LIMIT: trigger 48000, rest at limit 47900 once tripped.
    let req = stop_request("s2", -1, 48000.0, Some(47900.0), 0.01);
    st.submit(&symbology(), std::slice::from_ref(&req));

    let actions = st.exchange.actions.lock().unwrap();
    match &actions[0] {
        Action::Order(a) => match &a.orders[0].order_type {
            OrderKind::Trigger(t) => {
                assert!(!t.is_market, "a limit price present ⇒ stop-LIMIT (is_market=false)");
                assert_eq!(t.trigger_px, "48000");
                assert_eq!(t.tpsl, "sl");
                // rests at the requested limit, NOT a slipped bound.
                assert_eq!(a.orders[0].limit_px, "47900");
            }
            other => panic!("expected an OrderKind::Trigger, got {other:?}"),
        },
        other => panic!("expected an Order action, got {other:?}"),
    }
}

/// **A REAL tie between the adapter and its `VenueCapabilities` row** — the deribit
/// `modify_answers_with_an_event_and_the_capabilities_say_it_is_supported` pattern: drive the actual code path, then assert the
/// declaration, in ONE test. (The crate's `capabilities_test` module cannot do this: every assertion
/// there compares fields of the SAME constant the row defines, so it is a restatement.)
///
/// The bug this pins: `HYPERLIQUID.supported_order_kinds` omitted `"stop_limit"`, so
/// `vike_venues::preflight_order` returned `TRIGGER_UNSUPPORTED` and `vike-core` terminally
/// REJECTED the order — while `build_order_wire` builds it perfectly. The sibling test above
/// proves the wire SHAPE using `order_type: "stop"`; this one uses the literal `"stop_limit"`
/// spelling, because that string is what the preflight classifies. The routing keys off
/// `trigger_price.is_some()`, not the spelling, which is exactly why the two never disagreed
/// on the wire and the gap could hide in the declaration alone.
#[test]
fn stop_limit_kind_is_declared_and_built() {
    // 1. The DECLARATION: the row must list the kind, or the core edge refuses the order.
    let capabilities = vike_venues::capabilities_for(vike_model::Venue::Hyperliquid);
    assert!(
        capabilities.supported_order_kinds.contains(&vike_model::OrderType::StopLimit),
        "the row must declare stop_limit — preflight_order refuses undeclared trigger kinds"
    );
    // ...and the core-edge preflight must therefore ADMIT it.
    let mut pf = stop_request("pf1", -1, 48_000.0, Some(47_900.0), 0.01);
    pf.order_type = vike_model::OrderType::StopLimit;
    assert_eq!(vike_venues::preflight_order(&pf), Ok(()), "core edge must admit stop_limit");

    // 2. The REALITY: the same request through the real `build_order_wire` path rests as a
    //    stop-LIMIT at the requested price (is_market=false), not a slipped market bound.
    let (tx, _rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    st.submit(&symbology(), std::slice::from_ref(&pf));
    let actions = st.exchange.actions.lock().unwrap();
    match &actions[0] {
        Action::Order(a) => match &a.orders[0].order_type {
            OrderKind::Trigger(t) => {
                assert!(!t.is_market, "price present ⇒ resting stop-LIMIT");
                assert_eq!(t.trigger_px, "48000");
                assert_eq!(t.tpsl, "sl", "stop_limit is a stop-LOSS, not a take-profit");
                assert_eq!(a.orders[0].limit_px, "47900", "rests at the requested limit");
            }
            other => panic!("expected an OrderKind::Trigger, got {other:?}"),
        },
        other => panic!("expected an Order action, got {other:?}"),
    }
}

#[test]
fn take_profit_order_builds_trigger_kind_with_tp_tpsl() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([Ok(json!({"status":"ok","response":{"data":{
            "statuses":["waitingForTrigger"]
        }}}))])),
        ..Default::default() // a take-profit needs NO mid either — it references its own trigger
    };
    let mut st = state(fake, tx);
    // A take-profit SELL (lock a long's gain): order_type "take_profit", trigger 70000, no limit
    // ⇒ tp-MARKET. Same trigger machinery as a stop, only `tpsl` flips to "tp".
    let mut req = stop_request("tp1", -1, 70000.0, None, 0.01);
    req.order_type = vike_model::OrderType::TakeProfit;
    st.submit(&symbology(), std::slice::from_ref(&req));

    let actions = st.exchange.actions.lock().unwrap();
    assert_eq!(actions.len(), 1, "one native order action, no mid fetch needed");
    match &actions[0] {
        Action::Order(a) => match &a.orders[0].order_type {
            OrderKind::Trigger(t) => {
                assert!(t.is_market, "no limit price ⇒ tp-MARKET (is_market=true)");
                assert_eq!(t.trigger_px, "70000");
                assert_eq!(t.tpsl, "tp", "order_type take_profit ⇒ tpsl tp");
                // tp-MARKET sell limit_px = trigger*(1-5%) = 66500 (same aggressive bound).
                assert_eq!(a.orders[0].limit_px, "66500");
            }
            other => panic!("expected an OrderKind::Trigger, got {other:?}"),
        },
        other => panic!("expected an Order action, got {other:?}"),
    }
    drop(actions);
    assert_eq!(
        drain_ready(|| rx.try_recv().ok()).iter().map(kind).collect::<Vec<_>>(),
        vec!["Submitted", "Accepted"]
    );
}

/// **The wire of every shape that works today, byte for byte**, serialized as it is signed: the native
/// stop-limit path and its neighbours. The guard that refuses every other kind must not move one of them.
#[test]
fn the_wire_of_every_working_kind_is_pinned_byte_for_byte() {
    use vike_model::OrderType::{Limit, Market, Stop, StopLimit, TakeProfit};
    let with = |ty, price: Option<f64>, trigger: Option<f64>| OrderRequest {
        order_client_id: key("pin"),
        venue: VENUE,
        symbol: "BTCUSDC.P".into(),
        side: -1,
        qty: 0.01,
        order_type: ty,
        price,
        trigger_price: trigger,
        ..Default::default()
    };
    let stop_loss = |is_market: bool, px: &str| {
        format!(
            r#""p":"{px}","s":"0.01","r":false,"t":{{"trigger":{{"isMarket":{is_market},"triggerPx":"48000","tpsl":"sl"}}}}"#
        )
    };
    let take_profit = |is_market: bool, px: &str| {
        format!(
            r#""p":"{px}","s":"0.01","r":false,"t":{{"trigger":{{"isMarket":{is_market},"triggerPx":"70000","tpsl":"tp"}}}}"#
        )
    };
    let cases = [
        (
            with(Market, None, None),
            r#""p":"47500","s":"0.01","r":false,"t":{"limit":{"tif":"Ioc"}}"#.to_string(),
        ),
        (
            with(Limit, Some(47_000.0), None),
            r#""p":"47000","s":"0.01","r":false,"t":{"limit":{"tif":"Gtc"}}"#.to_string(),
        ),
        (with(Stop, None, Some(48_000.0)), stop_loss(true, "45600")),
        (with(Stop, Some(47_900.0), Some(48_000.0)), stop_loss(false, "47900")),
        (with(StopLimit, Some(47_900.0), Some(48_000.0)), stop_loss(false, "47900")),
        (with(TakeProfit, None, Some(70_000.0)), take_profit(true, "66500")),
        (with(TakeProfit, Some(69_900.0), Some(70_000.0)), take_profit(false, "69900")),
        // a market or a limit that carries a trigger is a stop, as it always was
        (with(Market, None, Some(48_000.0)), stop_loss(true, "45600")),
        (with(Limit, Some(47_900.0), Some(48_000.0)), stop_loss(false, "47900")),
    ];
    let cloid = crate::execution::event_mapper::cloid_from_order_client_id("pin");
    for (req, body) in cases {
        let (tx, _rx) = event_channel(64);
        let mut st = state(FakeExchange { mid: Some(50_000.0), ..Default::default() }, tx);
        st.submit(&symbology(), std::slice::from_ref(&req));
        let actions = st.exchange.actions.lock().unwrap();
        let Some(Action::Order(a)) = actions.first() else {
            panic!("{:?}: expected one Order action, got {actions:?}", req.order_type)
        };
        assert_eq!(
            serde_json::to_string(&a.orders[0]).expect("an order wire serializes"),
            format!(r#"{{"a":0,"b":false,{body},"c":"{cloid}"}}"#),
            "{:?} price {:?} trigger {:?}",
            req.order_type,
            req.price,
            req.trigger_price
        );
    }
}

/// A kind this adapter does not build, and a stop-limit short of either price, is a terminal reject that
/// NAMES the kind, with nothing sent. The stop-limit used to rest as a plain limit (no trigger) or go out
/// as a stop-MARKET (no limit). A trailing stop is refused even in the shape the venue documents (an
/// activation, a trail in price, `trigger_by` Mark): its action carries no cloid (`execution/state.rs`'s
/// `trailing_refusal`); a trailing limit has no venue form.
#[test]
fn a_kind_it_does_not_build_or_a_stop_limit_short_of_a_price_is_refused_by_name() {
    let mut unknown = stop_request("u1", -1, 48_000.0, Some(47_900.0), 0.01);
    unknown.order_type = vike_model::OrderType::Unrecognized("market_if_touched".into());
    let mut no_trigger = limit_request("u2", -1, 47_900.0, 0.01);
    no_trigger.order_type = vike_model::OrderType::StopLimit;
    let mut no_limit = stop_request("u3", -1, 48_000.0, None, 0.01);
    no_limit.order_type = vike_model::OrderType::StopLimit;
    let mut trailing = stop_request("u4", -1, 52_000.0, None, 0.01);
    trailing.order_type = vike_model::OrderType::Trailing;
    trailing.trail = Some(500.0);
    trailing.trigger_by = Some(vike_model::TriggerBy::Mark);
    let mut trailing_limit = trailing.clone();
    trailing_limit.order_client_id = key("u5");
    trailing_limit.order_type = vike_model::OrderType::TrailingLimit;
    trailing_limit.limit_offset = Some(10.0);
    let stop_limit = || RefusalHyperliquidOrder::StopLimitNeedsBothPrices {
        order_type: vike_model::OrderType::StopLimit,
    };
    for (req, why) in [
        (
            unknown,
            RefusalHyperliquidOrder::UnsupportedKind {
                order_type: vike_model::OrderType::Unrecognized("market_if_touched".into()),
            },
        ),
        (no_trigger, stop_limit()),
        (no_limit, stop_limit()),
        (trailing, RefusalHyperliquidOrder::TrailingNoCloid),
        (trailing_limit, RefusalHyperliquidOrder::NoTrailingLimit),
    ] {
        let (tx, mut rx) = event_channel(64);
        let mut st = state(FakeExchange { mid: Some(50_000.0), ..Default::default() }, tx);
        st.submit(&symbology(), std::slice::from_ref(&req));
        assert!(st.exchange.actions.lock().unwrap().is_empty(), "{why}: nothing is sent");
        let evs = drain_ready(|| rx.try_recv().ok());
        assert_eq!(evs.iter().map(kind).collect::<Vec<_>>(), vec!["Submitted", "Rejected"]);
        match &evs[1] {
            Event::OrderRejected(r) => {
                assert_eq!(r.order_client_id, req.order_client_id);
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    why.checked_error(),
                    "wanted `{why}`"
                );
            }
            other => panic!("expected OrderRejected, got {other:?}"),
        }
    }
}

/// Trigger-source law (`vike_bridge_core::trigger`, hyperliquid row): HL has NO trigger-by
/// field and evaluates triggers against MARK by venue law — a requested Last/Index is a LOUD
/// local reject (the wire is never touched), a requested Mark proceeds identically to `None`,
/// and `None` stays byte-identical as ever.
#[test]
fn trigger_by_mark_matches_venue_law_and_last_index_are_denied() {
    // Mark: accepted — same action as an unrequested stop.
    let (tx, mut rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    let mut req = stop_request("s-mark", -1, 48000.0, None, 0.01);
    req.trigger_by = Some(vike_model::TriggerBy::Mark);
    st.submit(&symbology(), std::slice::from_ref(&req));
    assert_eq!(st.exchange.actions.lock().unwrap().len(), 1, "Mark IS the venue law");
    assert!(!drain_ready(|| rx.try_recv().ok()).iter().map(kind).any(|k| k == "Rejected"));

    // Last / Index: denied locally, terminal, no action placed — on stops AND take-profits.
    for (order_client_id, tb) in
        [("s-last", vike_model::TriggerBy::Last), ("s-index", vike_model::TriggerBy::Index)]
    {
        let (tx, mut rx) = event_channel(64);
        let mut st = state(FakeExchange::default(), tx);
        let mut req = stop_request(order_client_id, -1, 48000.0, None, 0.01);
        req.trigger_by = Some(tb);
        st.submit(&symbology(), std::slice::from_ref(&req));
        assert!(st.exchange.actions.lock().unwrap().is_empty(), "{tb:?}: wire never touched");
        let evs = drain_ready(|| rx.try_recv().ok());
        assert_eq!(evs.iter().map(kind).collect::<Vec<_>>(), vec!["Submitted", "Rejected"]);
        match &evs[1] {
            Event::OrderRejected(r) => {
                assert_eq!(r.order_client_id, key(order_client_id));
                let law = RefusalHyperliquidOrder::TriggerByNotMark { source: format!("{tb:?}") };
                assert_eq!(
                    r.error.map(vike_errors::NestedError::written),
                    law.checked_error(),
                    "MARK by venue law"
                );
            }
            other => panic!("expected OrderRejected, got {other:?}"),
        }
    }
}

#[test]
fn cancel_uses_native_cancel_by_cloid() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}})),
            Ok(json!({"status":"ok","response":{"data":{"statuses":["success"]}}})),
        ])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    st.submit(&symbology(), std::slice::from_ref(&limit_request("c1", 1, 50000.0, 0.01)));
    st.cancel(&[key("c1")]);

    let actions = st.exchange.actions.lock().unwrap();
    assert_eq!(actions.len(), 2);
    match &actions[1] {
        Action::CancelByCloid(a) => {
            assert_eq!(a.cancels.len(), 1);
            assert_eq!(a.cancels[0].asset, 0);
        }
        other => panic!("expected a CancelByCloid action, got {other:?}"),
    }
    drop(actions);
    let evs = drain_ready(|| rx.try_recv().ok());
    assert!(
        evs.iter().any(|e| matches!(e, Event::OrderCanceled(c) if c.order_client_id == key("c1")))
    );
}

#[test]
fn cancel_of_an_unknown_order_is_rejected_not_swallowed() {
    let (tx, mut rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    st.cancel(&[key("ghost")]);
    assert!(
        st.exchange.actions.lock().unwrap().is_empty(),
        "nothing to place for an unknown order client id"
    );
    match drain_ready(|| rx.try_recv().ok()).as_slice() {
        [Event::OrderCancelRejected(e)] => {
            assert_eq!(e.order_client_id, key("ghost"));
            assert_eq!(
                e.error.map(vike_errors::NestedError::written),
                RefusalHyperliquidOrder::NoCancelMapping.checked_error(),
                "not sent"
            );
        }
        other => panic!("expected one OrderCancelRejected, got {other:?}"),
    }
}

#[test]
fn modify_is_native_cancel_replace_by_oid() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}})),
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":22}}]}}})),
        ])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    let req = limit_request("c1", 1, 50000.0, 0.01);
    st.submit(&symbology(), std::slice::from_ref(&req));
    st.modify(&symbology(), &req, None, Some(50500.0), Instant::now());

    let actions = st.exchange.actions.lock().unwrap();
    match &actions[1] {
        Action::Modify(m) => {
            assert_eq!(m.oid, 11, "cancel-replace keyed by the captured resting oid");
            assert_eq!(m.order.limit_px, "50500");
        }
        other => panic!("expected a Modify action, got {other:?}"),
    }
    drop(actions);
    let evs = drain_ready(|| rx.try_recv().ok());
    assert!(evs.iter().any(|e| matches!(
            e,
            Event::OrderModified(m) if m.order_client_id == key("c1") && m.venue_order_id.as_ref().map(|v| v.as_str()) == Some("22")
        )));
    assert_eq!(st.meta("c1").oid, Some(22), "meta oid rolled to the new one");
}

/// A modify of a STOP moves the TRIGGER (the modify seam's one price is the trigger of a stop, as its
/// FSM reads it): the replacement goes out as a stop-MARKET with the new trigger and its slippage
/// bound, and NOT as a stop at the old trigger with a limit price (what the price used to become).
#[test]
fn modify_of_a_stop_moves_the_trigger_in_the_replacement() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([
            Ok(json!({"status":"ok","response":{"data":{"statuses":["waitingForTrigger"]}}})),
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":22}}]}}})),
        ])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    let req = stop_request("s1", -1, 48000.0, None, 0.01);
    st.submit(&symbology(), std::slice::from_ref(&req));
    // `oid` is learned from the venue's resting answer; the stop's `waitingForTrigger` carries none,
    // so give the order the oid a reconcile would (the modify needs a venue order to replace).
    st.meta_mut("s1").oid = Some(11);
    st.modify(&symbology(), &req, None, Some(47000.0), Instant::now());

    let actions = st.exchange.actions.lock().unwrap();
    match &actions[1] {
        Action::Modify(m) => {
            assert_eq!(m.oid, 11);
            match &m.order.order_type {
                OrderKind::Trigger(t) => {
                    assert_eq!(t.trigger_px, "47000", "the new trigger");
                    assert!(t.is_market, "still a stop-MARKET: no limit price appeared");
                }
                other => panic!("expected a Trigger, got {other:?}"),
            }
            // 47000 less the 5% slippage bound a sell stop-market carries
            assert_eq!(m.order.limit_px, "44650");
        }
        other => panic!("expected a Modify action, got {other:?}"),
    }
    drop(actions);
    assert!(
        drain_ready(|| rx.try_recv().ok()).iter().any(|e| matches!(e, Event::OrderModified(_)))
    );
}

#[test]
fn modify_without_a_resting_oid_is_rejected() {
    let (tx, mut rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    let req = limit_request("c1", 1, 50000.0, 0.01);
    st.modify(&symbology(), &req, None, Some(51000.0), Instant::now()); // never submitted → no oid
    assert!(st.exchange.actions.lock().unwrap().is_empty());
    match drain_ready(|| rx.try_recv().ok()).as_slice() {
        [Event::OrderModifyRejected(e)] => {
            assert_eq!(e.order_client_id, key("c1"));
            assert_eq!(
                e.error.map(vike_errors::NestedError::written),
                RefusalHyperliquidOrder::NoRestingOrder.checked_error(),
                "the modify refused"
            );
        }
        other => panic!("expected one OrderModifyRejected, got {other:?}"),
    }
}

/// A replacement that cannot be built (its size rounds below the coin's step) is refused before anything is
/// sent: non-terminal, and NOT SENT.
#[test]
fn a_modify_whose_replacement_cannot_be_built_is_refused_unsent() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([Ok(
            json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}}),
        )])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    let req = limit_request("c1", 1, 50000.0, 0.01);
    st.submit(&symbology(), std::slice::from_ref(&req));
    let _ = drain_ready(|| rx.try_recv().ok()); // Submitted + Accepted
    st.modify(&symbology(), &req, Some(1e-9), None, Instant::now());
    assert_eq!(st.exchange.actions.lock().unwrap().len(), 1, "only the place was sent");
    match drain_ready(|| rx.try_recv().ok()).as_slice() {
        [Event::OrderModifyRejected(e)] => {
            let below = RefusalHyperliquidOrder::SizeBelowStep { qty: 1e-9, sz_decimals: 5 };
            assert_eq!(
                e.error.map(vike_errors::NestedError::written),
                below.checked_error(),
                "not sent"
            );
        }
        other => panic!("expected one OrderModifyRejected, got {other:?}"),
    }
}

/// Submit `c1` (resting oid 11), then answer the modify with `reply`; return the events AFTER the
/// submit's own, plus the state (to read the rolled `oid`).
fn modify_with_reply(
    reply: Result<Value, VenueApiError>,
) -> (Vec<Event>, ExecutionState<FakeExchange>) {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}})),
            reply,
        ])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    let req = limit_request("c1", 1, 50000.0, 0.01);
    st.submit(&symbology(), std::slice::from_ref(&req));
    let _ = drain_ready(|| rx.try_recv().ok()); // Submitted + Accepted
    st.modify(&symbology(), &req, None, Some(50500.0), Instant::now());
    (drain_ready(|| rx.try_recv().ok()), st)
}

/// `/exchange` answers HTTP 200 to a refused modify, so `place` returns `Ok`: a top-level
/// `{status:"err"}` must surface as a NON-terminal `OrderModifyRejected` with the venue's reason
/// (never an `OrderModified`), and the resting oid must NOT roll.
#[test]
fn modify_top_level_err_is_rejected_not_modified() {
    let (evs, st) =
        modify_with_reply(Ok(json!({"status":"err","response":"Order has zero size."})));
    match evs.as_slice() {
        [Event::OrderModifyRejected(e)] => {
            assert_eq!(e.order_client_id, key("c1"));
            let said = RefusalBridgeCoreOrder::Said { words: "Order has zero size.".into() };
            assert_eq!(e.error.map(vike_errors::NestedError::written), said.checked_error());
        }
        other => panic!("expected one OrderModifyRejected, got {other:?}"),
    }
    assert_eq!(st.meta("c1").oid, Some(11), "a refused modify keeps the oid");
}

/// **A modify that waited past `MAX_MODIFY_WAIT` is refused unsent in the shared loop's words, a fresh one is sent,
/// and a cancel queued behind stale modifies goes out** (the CI box, 2026-11-19: a maker's modifies sent minutes old). Both
/// stale modifies aim at orders with a resting oid, so the age is what refuses them, at the last point before the venue.
#[test]
fn a_stale_modify_is_refused_unsent_and_a_cancel_behind_stale_modifies_goes_out() {
    use std::time::Duration;
    use vike_bridge_core::exec_actor::MAX_MODIFY_WAIT;
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([
            Ok(json!({"status":"ok","response":{"data":{
                "statuses":[{"resting":{"oid":11}},{"resting":{"oid":12}}]
            }}})),
            Ok(json!({"status":"ok","response":{"data":{"statuses":["success"]}}})),
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":22}}]}}})),
        ])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    let (a, b) = (limit_request("a", 1, 50000.0, 0.01), limit_request("b", 1, 50000.0, 0.01));
    st.submit(&symbology(), &[a.clone(), b.clone()]);
    let _ = drain_ready(|| rx.try_recv().ok()); // Submitted + Accepted, twice
    let stale = Instant::now() - MAX_MODIFY_WAIT - Duration::from_secs(1);
    st.modify(&symbology(), &a, None, Some(50500.0), stale);
    st.modify(&symbology(), &b, None, Some(50500.0), stale);
    st.cancel_any(&symbology(), key("a"));
    st.modify(&symbology(), &b, None, Some(50600.0), Instant::now());

    match st.exchange.actions.lock().unwrap().as_slice() {
        [Action::Order(_), Action::CancelByCloid(_), Action::Modify(m)] => {
            assert_eq!((m.oid, m.order.limit_px.as_str()), (12, "50600"), "only the fresh modify")
        }
        other => panic!("expected [Order, CancelByCloid, Modify], got {other:?}"),
    }
    let said = drain_ready(|| rx.try_recv().ok());
    assert_eq!(
        said.iter().map(kind).collect::<Vec<_>>(),
        ["ModifyRejected", "ModifyRejected", "Canceled", "Modified"],
        "{said:?}"
    );
    // the shared loop's words: NOT sent, past the 5 s a modify may wait (`waited_s` is measured)
    let too_old =
        RefusalBridgeCoreOrder::TooOldToModify { waited_s: 0.0, max_s: 0 }.error_code().id;
    for (event, order_client_id) in said[..2].iter().zip(["a", "b"]) {
        assert_matches!(event, Event::OrderModifyRejected(r)
            if r.order_client_id == key(order_client_id)
                && error_of(event).is_some_and(|e| e.id == too_old
                    && e.params().get(1) == Some(&ParamValue::Uint(5)))
                && r.timestamp > 0);
    }
    assert_eq!(st.meta("b").oid, Some(22), "the fresh replace rolled the oid");
}

/// The per-order flavour of the same refusal: `statuses[0].error` inside an `ok` envelope.
#[test]
fn modify_status_error_is_rejected_not_modified() {
    let (evs, st) = modify_with_reply(Ok(
        json!({"status":"ok","response":{"type":"order","data":{"statuses":[{"error":"Cannot modify canceled or filled order"}]}}}),
    ));
    match evs.as_slice() {
        [Event::OrderModifyRejected(e)] => {
            assert_eq!(e.order_client_id, key("c1"));
            let said = RefusalBridgeCoreOrder::Said {
                words: "Cannot modify canceled or filled order".into(),
            };
            assert_eq!(e.error.map(vike_errors::NestedError::written), said.checked_error());
        }
        other => panic!("expected one OrderModifyRejected, got {other:?}"),
    }
    assert_eq!(st.meta("c1").oid, Some(11));
}

/// A replacement that crosses the book answers `filled`, which carries the new oid: the modify is
/// applied, the oid rolls, and the fill itself arrives through the WS lanes.
#[test]
fn modify_filled_status_is_applied_and_rolls_the_oid() {
    let (evs, st) = modify_with_reply(Ok(
        json!({"status":"ok","response":{"data":{"statuses":[{"filled":{"totalSz":"0.01","avgPx":"50500","oid":33}}]}}}),
    ));
    assert!(
        matches!(
            evs.as_slice(),
            [Event::OrderModified(m)] if m.venue_order_id.as_ref().map(|v| v.as_str()) == Some("33")
        ),
        "got {evs:?}"
    );
    assert_eq!(st.meta("c1").oid, Some(33));
}

/// A post-send timeout may have applied the replace: it is neither success nor a terminal failure,
/// and it must not be only a log line — one explicit NON-terminal advisory says the outcome is unknown.
#[test]
fn modify_ambiguous_timeout_is_an_explicit_unknown_advisory() {
    let before = vike_model::now_ms();
    let (evs, st) = modify_with_reply(Err(VenueApiError {
        code: vike_bridge_core::transport::E_TIMEOUT_AMBIGUOUS,
        msg: "timed out".into(),
        http_status: None,
    }));
    match evs.as_slice() {
        [Event::OrderModifyRejected(e)] => {
            assert_eq!(e.order_client_id, key("c1"));
            let unknown =
                RefusalBridgeCoreOrder::ModifyOutcomeUnknown { words: "timed out".into() };
            assert_eq!(e.error.map(vike_errors::NestedError::written), unknown.checked_error());
            // the owner's 2026-11-12 ruling: stamped when the timeout was had, never at the order's own
            // time (this order's is 0)
            assert!(e.timestamp >= before, "{}", e.timestamp);
        }
        other => panic!("expected one OrderModifyRejected advisory, got {other:?}"),
    }
    assert_eq!(st.meta("c1").oid, Some(11));
}

/// A definite send failure keeps the transport's words, stamped when it was had.
#[test]
fn modify_definite_send_failure_is_rejected_in_its_own_words() {
    let before = vike_model::now_ms();
    let (evs, st) = modify_with_reply(Err(VenueApiError {
        code: 0,
        msg: "connect refused".into(),
        http_status: None,
    }));
    match evs.as_slice() {
        [Event::OrderModifyRejected(e)] => {
            let unreached = RefusalBridgeCoreOrder::Unreached { words: "connect refused".into() };
            assert_eq!(
                (e.order_client_id, e.error.map(vike_errors::NestedError::written)),
                (key("c1"), unreached.checked_error())
            );
            assert!(e.timestamp >= before, "{}", e.timestamp);
        }
        other => panic!("expected one OrderModifyRejected, got {other:?}"),
    }
    assert_eq!(st.meta("c1").oid, Some(11));
    assert!(st.meta("c1").unknown_since.is_none(), "a definite failure leaves no doubt");
}

#[test]
fn definite_transport_error_rejects_every_order() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([Err(VenueApiError {
            code: 500,
            msg: "boom".into(),
            http_status: None,
        })])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    st.submit(
        &symbology(),
        &[limit_request("c1", 1, 50000.0, 0.01), limit_request("c2", -1, 51000.0, 0.02)],
    );
    assert_eq!(
        drain_ready(|| rx.try_recv().ok()).iter().map(kind).collect::<Vec<_>>(),
        vec!["Submitted", "Submitted", "Rejected", "Rejected"],
        "a definite failure rejects every order (none vanishes)"
    );
}

/// A definite submit failure is worded by its code: coded `0` the POST never left this host (NOT SENT,
/// `Unreached`), any other code is the venue's answer (`Said`), the words the error's either way.
#[test]
fn a_definite_submit_failure_is_worded_by_its_code() {
    let words = || "connect refused".to_string();
    for (code, want) in [
        (0, RefusalBridgeCoreOrder::Unreached { words: words() }),
        (422, RefusalBridgeCoreOrder::Said { words: words() }),
    ] {
        let (tx, mut rx) = event_channel(64);
        let fake = FakeExchange {
            responses: Mutex::new(VecDeque::from([Err(VenueApiError {
                code,
                msg: words(),
                http_status: None,
            })])),
            ..Default::default()
        };
        let mut st = state(fake, tx);
        st.submit(&symbology(), std::slice::from_ref(&limit_request("c1", 1, 50000.0, 0.01)));
        let events = drain_ready(|| rx.try_recv().ok());
        let rejected = events.iter().find(|e| matches!(e, Event::OrderRejected(_)));
        assert_eq!(rejected.and_then(error_of), want.checked_error(), "code {code}: {events:?}");
    }
}

#[test]
fn ambiguous_timeout_never_rejects() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([Err(VenueApiError {
            code: vike_bridge_core::transport::E_TIMEOUT_AMBIGUOUS,
            msg: "timed out".into(),
            http_status: None,
        })])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    st.submit(&symbology(), std::slice::from_ref(&limit_request("c1", 1, 50000.0, 0.01)));
    assert_eq!(
        drain_ready(|| rx.try_recv().ok()).iter().map(kind).collect::<Vec<_>>(),
        vec!["Submitted"],
        "the ambiguous timeout must NOT synthesize a reject (would strand a phantom position)"
    );
}

/// What the confirm's "absent" stands on (decision 0171): an order client id is dispatched once the venue ANSWERED
/// its POST (an ok body or a definite refusal), and not while it is in flight or when it never went out. **Nor after a
/// POST that timed out (HL-1)**: the action carries no `expiresAfter`, so the venue may still place it, and marking it
/// let the confirm's `unknownOid` reject, as NOT SENT, an order that can land later.
#[test]
fn an_order_client_id_is_dispatched_only_once_the_venue_answered_its_post() {
    let timed_out = VenueApiError {
        code: vike_bridge_core::transport::E_TIMEOUT_AMBIGUOUS,
        msg: "timed out".into(),
        http_status: None,
    };
    let refused = VenueApiError {
        code: 422,
        msg: "Failed to deserialize the JSON body".into(),
        http_status: None,
    };
    for (answer, answered) in [
        (
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}})),
            true,
        ),
        (Err(refused), true),
        (Err(timed_out), false),
    ] {
        let (tx, _rx) = event_channel(64);
        let ledger = Arc::new(DispatchLedger::default());
        let fake = FakeExchange {
            responses: Mutex::new(VecDeque::from([answer])),
            watched_ledger: Some(ledger.clone()),
            ..Default::default()
        };
        let mut st = state(fake, tx);
        st.ledger = ledger.clone();
        st.submit(&symbology(), std::slice::from_ref(&limit_request("c1", 1, 50000.0, 0.01)));
        assert_eq!(*st.exchange.dispatched_mid_post.lock().unwrap(), [false], "in flight");
        assert_eq!(ledger.provably_dispatched(key("c1"), None), answered, "answered: {answered}");
    }

    // Refused before the wire: nothing was sent, and the terminal is already said.
    let (tx, _rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    st.submit(&symbology(), std::slice::from_ref(&limit_request("c1", 0, 50000.0, 0.01)));
    assert!(!st.ledger.provably_dispatched(key("c1"), None), "never sent");
}

/// A cancel that timed out after the send may have landed or not: it is not a terminal, and it must
/// not be only a log line - one NON-terminal `OrderCancelRejected` per order client id says the outcome is unknown.
#[test]
fn cancel_ambiguous_timeout_is_an_explicit_unknown_advisory() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}})),
            Err(VenueApiError {
                code: vike_bridge_core::transport::E_TIMEOUT_AMBIGUOUS,
                msg: "timed out".into(),
                http_status: None,
            }),
        ])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    st.submit(&symbology(), std::slice::from_ref(&limit_request("c1", 1, 50000.0, 0.01)));
    let _ = drain_ready(|| rx.try_recv().ok());
    st.cancel(&[key("c1")]);
    match drain_ready(|| rx.try_recv().ok()).as_slice() {
        [Event::OrderCancelRejected(e)] => {
            assert_eq!(e.order_client_id, key("c1"));
            let unknown = RefusalHyperliquidOrder::CancelTimedOut { words: "timed out".into() };
            assert_eq!(
                e.error.map(vike_errors::NestedError::written),
                unknown.checked_error(),
                "outcome unknown"
            );
        }
        other => panic!("expected one OrderCancelRejected advisory, got {other:?}"),
    }
}

/// What a cancel's answer says it was, by its error: the venue's `err` envelope and a status's `error` are
/// its refusal, a status that is neither `success` nor an error leaves the outcome unknown, and a definite
/// failure is NOT SENT or the venue's refusal by its code.
#[test]
fn a_refused_cancel_carries_the_id_of_what_its_answer_says() {
    let said = |words: &str| RefusalBridgeCoreOrder::Said { words: words.into() }.checked_error();
    let cases = [
        (
            Ok(json!({"status":"err","response":"User or API Wallet does not exist"})),
            said("User or API Wallet does not exist"),
            "the venue refused",
        ),
        (
            Ok(
                json!({"status":"ok","response":{"data":{"statuses":[{"error":"Order was never placed"}]}}}),
            ),
            said("Order was never placed"),
            "the venue refused",
        ),
        (
            Ok(json!({"status":"ok","response":{"data":{"statuses":["waiting"]}}})),
            RefusalHyperliquidOrder::CancelNotConfirmed.checked_error(),
            "outcome unknown",
        ),
        (
            Err(VenueApiError { code: 0, msg: "connect refused".into(), http_status: None }),
            RefusalBridgeCoreOrder::Unreached { words: "connect refused".into() }.checked_error(),
            "not sent",
        ),
        (
            Err(VenueApiError {
                code: 422,
                msg: "Failed to deserialize".into(),
                http_status: None,
            }),
            said("Failed to deserialize"),
            "the venue refused",
        ),
    ];
    for (answer, error, id) in cases {
        let (tx, mut rx) = event_channel(64);
        let fake = FakeExchange {
            responses: Mutex::new(VecDeque::from([
                Ok(
                    json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}}),
                ),
                answer,
            ])),
            ..Default::default()
        };
        let mut st = state(fake, tx);
        st.submit(&symbology(), std::slice::from_ref(&limit_request("c1", 1, 50000.0, 0.01)));
        let _ = drain_ready(|| rx.try_recv().ok());
        st.cancel(&[key("c1")]);
        match drain_ready(|| rx.try_recv().ok()).as_slice() {
            [Event::OrderCancelRejected(e)] => {
                assert_eq!(e.error.map(vike_errors::NestedError::written), error, "{id}: {e:?}")
            }
            other => panic!("{id}: expected one OrderCancelRejected, got {other:?}"),
        }
    }
}

/// The client the start builds (the shared actor with this venue's hooks over `registry`, `client.rs`'s
/// `with_venue_hooks`) on a command loop that hands every command but `Shutdown` to `commands`: the shape that
/// lets the halt arms and the restore seam be driven with no `Signer`, no private-WS pump and no dial. A
/// command the client queues lands on `commands`, in order; one it refuses never does.
fn client_over(
    events: EventSender,
    halt_path: Option<std::path::PathBuf>,
    registry: OrderClientIdVenueRegistry,
) -> (ExecutionClientActor, Receiver<ExecutionClientActorCommand>) {
    let (tx, commands) = channel();
    let actor = ExecutionClientActor::spawn("hyperliquid-exec-test", events, move |rx| {
        while let Ok(command) = rx.recv() {
            if matches!(command, ExecutionClientActorCommand::Shutdown) {
                break;
            }
            let _ = tx.send(command);
        }
    });
    let actor = super::client::with_venue_hooks(actor, registry);
    (if let Some(path) = halt_path { actor.with_halt_path(path) } else { actor }, commands)
}

/// [`client_over`] with a fresh registry.
fn halt_client(
    events: EventSender,
    halt_path: Option<std::path::PathBuf>,
) -> (ExecutionClientActor, Receiver<ExecutionClientActorCommand>) {
    client_over(events, halt_path, OrderClientIdVenueRegistry::new())
}

/// The next command the client queued (it crosses the actor's thread first).
fn queued(commands: &Receiver<ExecutionClientActorCommand>) -> ExecutionClientActorCommand {
    commands.recv_timeout(std::time::Duration::from_secs(5)).expect("a command reached the loop")
}

/// The order client id of a queued single submit.
fn submitted(command: ExecutionClientActorCommand) -> String {
    match command {
        ExecutionClientActorCommand::Submit(request, ..) => {
            table().render(request.order_client_id).as_str().to_string()
        }
        _ => panic!("expected a single Submit"),
    }
}

/// `confirm` reaches the read this client was handed, on a worker of its own, and the answer lands on
/// the event lane, through the `Box<dyn>` the engine holds it by (a wrapper that left `confirm` out would
/// inherit the trait's no-op and nothing here would come back). Dropping the client joins the worker.
#[test]
fn confirm_runs_the_read_and_its_answer_lands_on_the_lane() {
    let (events, mut rx) = event_channel(64);
    let (client, _commands) = halt_client(events, None);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    // The read runs on the actor's worker, handed the order's key and the caller's table.
    let client = client.with_confirm(Arc::new(move |key: OrderIdKey, sessions: &OrderSessions| {
        seen.lock().unwrap().push(sessions.render(key).to_string());
        vec![Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: key,
            venue_order_id: Some("77".to_string().into()),
            timestamp: 5,
        })]
    }));
    let mut boxed: Box<dyn ExecutionClient<Sessions = OrderSessions> + Send> = Box::new(client);
    boxed.confirm(key("c1"), &table()).unwrap();
    drop(boxed);
    assert_eq!(*asked.lock().unwrap(), ["c1"]);
    assert_eq!(
        drain_ready(|| rx.try_recv().ok()).iter().map(kind).collect::<Vec<_>>(),
        ["Accepted"]
    );
}

/// With no read wired `confirm` is the clean no-op; nothing lands.
#[test]
fn confirm_with_no_read_wired_is_a_no_op() {
    let (events, mut rx) = event_channel(64);
    let (mut client, _commands) = halt_client(events, None);
    client.confirm(key("c1"), &table()).unwrap();
    client.detach();
    assert!(drain_ready(|| rx.try_recv().ok()).is_empty());
}

/// The answers the watchdog's confirm exists for: a reply that names no status for an order, a short
/// list and a status word not known here are NO terminal. A terminal reject here is what stranded a
/// resting order; the confirm reads what the answer did not say.
#[test]
fn an_answer_that_says_nothing_about_an_order_rejects_nothing() {
    for (shape, answer) in [
        ("no statuses", json!({"status": "ok", "response": {"type": "order"}})),
        ("short list", json!({"status": "ok", "response": {"data": {"statuses": []}}})),
        (
            "unknown status",
            json!({"status": "ok", "response": {"data": {"statuses": [{"newWord": {}}]}}}),
        ),
    ] {
        let (tx, mut rx) = event_channel(64);
        let fake = FakeExchange {
            responses: Mutex::new(VecDeque::from([Ok(answer)])),
            ..Default::default()
        };
        let mut st = state(fake, tx);
        st.submit(&symbology(), std::slice::from_ref(&limit_request("c1", 1, 50000.0, 0.01)));
        assert_eq!(
            drain_ready(|| rx.try_recv().ok()).iter().map(kind).collect::<Vec<_>>(),
            vec!["Submitted"],
            "{shape}"
        );
    }
}

/// **This client's halt arms, driven for the first time** — and the decision-0099 property they
/// exist to prove: it watches the sentinel its START handed it (`with_halt_path`), not a file it
/// resolves for itself. Until now no test could reach `submit`'s, `submit_batch`'s or `modify`'s
/// refusal, because a client could not be built without a `Signer` and a dialled private-WS pump;
/// the builder seam is what made one constructible over a dead channel.
///
/// Four phases in ONE sentinel, each the other's control: engaged + OPENING is refused with the
/// shared wording and never reaches the exec thread; engaged + REDUCING is admitted (a halt never
/// traps a position); a MODIFY is refused with the non-terminal advisory; and with the sentinel
/// removed the same opening order is admitted, which a client that had simply stopped submitting
/// would fail.
#[test]
fn a_hyperliquid_client_watches_the_sentinel_it_was_handed() {
    let dir = vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "vike-hl-halt")
        .expect("scratch dir for the sentinel");
    let sentinel = dir.path().join("HALT");
    let (events, mut rx) = event_channel(64);
    let (mut client, commands) = halt_client(events, Some(sentinel.clone()));
    std::fs::write(&sentinel, b"").expect("engage the sentinel");

    // 1. OPENING, halted: refused terminally, wording shared with every enforcing client.
    client.submit(&limit_request("opening", 1, 50000.0, 0.01), &table()).unwrap();
    let events = drain_ready(|| rx.try_recv().ok());
    match events.as_slice() {
        [Event::OrderRejected(r)] => {
            assert_eq!(r.order_client_id, key("opening"));
            assert_eq!(
                r.error.map(vike_errors::NestedError::written),
                vike_model::RefusalOrderDenial::HaltFile.checked_error(),
                "the shared HALT wording"
            );
        }
        other => panic!("an opening submit under the handed sentinel must be refused: {other:?}"),
    }

    // 1b. …and a native BATCH is refused as a unit when any leg opens.
    client
        .submit_batch(
            &[limit_request("b1", 1, 50000.0, 0.01), limit_request("b2", -1, 51000.0, 0.02)],
            &table(),
        )
        .unwrap();
    assert_eq!(
        drain_ready(|| rx.try_recv().ok()).iter().map(kind).collect::<Vec<_>>(),
        vec!["Rejected", "Rejected"]
    );

    // 2. REDUCING, still halted: admitted, and said in the shared actor's line (F-6).
    let exit = OrderRequest { reduce_only: true, ..limit_request("exit", -1, 50000.0, 0.01) };
    let ((), log) = vike_log::capture::captured(|| client.submit(&exit, &table()).unwrap());
    assert!(
        drain_ready(|| rx.try_recv().ok()).is_empty(),
        "an admitted submit emits nothing of its own here"
    );
    // The loop sees commands in order, so this first one also proves nothing refused above was queued.
    assert_eq!(
        submitted(queued(&commands)),
        "exit",
        "the reducing order goes out, and nothing before it"
    );
    let admits: Vec<_> = log.iter().filter(|e| e.target == "vike_bridge_core::halt").collect();
    let [admit] = admits.as_slice() else { panic!("one HALT admit line: {log:?}") };
    assert_eq!(admit.level, tracing::Level::WARN);
    assert_eq!(admit.field("order_client_id"), Some("exit"));
    assert!(admit.message.starts_with("HALT engaged: admitting a reduce_only submit"), "{admit:?}");

    // 3. MODIFY, halted: non-terminal advisory, nothing sent.
    client.modify(&limit_request("opening", 1, 50000.0, 0.01), &table(), Some(0.02), None).unwrap();
    assert_eq!(
        drain_ready(|| rx.try_recv().ok()).iter().map(kind).collect::<Vec<_>>(),
        vec!["ModifyRejected"]
    );

    // 4. Sentinel removed: the SAME opening order is admitted (and the halted modify was never queued).
    std::fs::remove_file(&sentinel).expect("rm the sentinel");
    client.submit(&limit_request("resumed", 1, 50000.0, 0.01), &table()).unwrap();
    assert_eq!(submitted(queued(&commands)), "resumed", "resumed trading goes out");
    assert!(drain_ready(|| rx.try_recv().ok()).is_empty());
}

/// A client handed NO path watches nothing — an engaged file elsewhere on the box (here: a path the
/// test engages and never gives the client) changes no verdict. The decision-0099 regression: the
/// process-wide fallback this client used to take is gone.
#[test]
fn a_hyperliquid_client_handed_no_sentinel_watches_nothing() {
    let dir = vike_paths::scratch::ScratchDir::create_in(&std::env::temp_dir(), "vike-hl-nohalt")
        .expect("scratch dir");
    let somewhere = dir.path().join("HALT");
    std::fs::write(&somewhere, b"").expect("a sentinel the client was never told about");
    let (events, mut rx) = event_channel(64);
    let (mut client, commands) = halt_client(events, None);
    client.submit(&limit_request("opening", 1, 50000.0, 0.01), &table()).unwrap();
    assert_eq!(submitted(queued(&commands)), "opening");
    assert!(drain_ready(|| rx.try_recv().ok()).is_empty());
}

/// **An order too old to sign is refused by name and a younger one is untouched.**
/// `crates/bridges/hyperliquid/src/execution/actor.rs`'s `run` asks this before the universe read and the
/// signature; the old loop signed whatever it dequeued.
#[test]
fn an_order_past_its_wait_is_refused_before_it_can_be_signed() {
    use super::actor::refused_too_old;
    use std::time::{Duration, Instant};
    use vike_bridge_core::exec_actor::MAX_SUBMIT_WAIT;
    let (events, mut rx) = event_channel(64);
    let (a, b) = (limit_request("a", 1, 50000.0, 0.01), limit_request("b", 1, 50000.0, 0.01));
    let young = Instant::now() - (MAX_SUBMIT_WAIT - Duration::from_secs(1));
    assert_eq!(refused_too_old(&events, vec![a.clone()], young).len(), 1);
    assert!(drain_ready(|| rx.try_recv().ok()).is_empty(), "a younger order says nothing here");

    let old = Instant::now() - MAX_SUBMIT_WAIT - Duration::from_secs(1);
    assert!(refused_too_old(&events, vec![a, b], old).is_empty());
    let said = drain_ready(|| rx.try_recv().ok());
    assert_eq!(
        said.iter().map(kind).collect::<Vec<_>>(),
        vec!["Submitted", "Rejected", "Submitted", "Rejected"],
        "{said:?}"
    );
    // NOT sent, in the shared loop's words (`waited_s` is measured)
    let too_old = RefusalBridgeCoreOrder::TooOldToSend { waited_s: 0.0, max_s: 0 }.error_code().id;
    assert_matches!(&said[1], Event::OrderRejected(_)
        if error_of(&said[1]).is_some_and(|e| e.id == too_old));
}

/// **The age is asked again at the signature**: a re-read universe, the margin guard and an emulated market's mid sit
/// in front of it, and that time counts. The old order is refused by name and left out; the close beside it is signed.
#[test]
fn an_order_past_its_wait_at_the_signature_is_left_out_and_a_close_is_not() {
    use std::time::{Duration, Instant};
    use vike_bridge_core::exec_actor::{MAX_SUBMIT_WAIT, serving_submit};
    let (tx, mut rx) = event_channel(64);
    let mut st = state(FakeExchange { mid: Some(50000.0), ..Default::default() }, tx);
    let leg = OrderRequest {
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        price: None,
        ..limit_request("leg", -1, 50000.0, 0.01)
    };
    let old = Instant::now() - MAX_SUBMIT_WAIT - Duration::from_secs(1);
    serving_submit(old, || st.submit(&symbology(), &[limit_request("a", 1, 50000.0, 0.01), leg]));
    {
        let actions = st.exchange.actions.lock().unwrap();
        match actions.as_slice() {
            [Action::Order(a)] => assert_eq!(a.orders.len(), 1, "the close alone: {a:?}"),
            other => panic!("expected one order action, got {other:?}"),
        }
    }
    let said = drain_ready(|| rx.try_recv().ok());
    let too_old = RefusalBridgeCoreOrder::TooOldToSend { waited_s: 0.0, max_s: 0 }.error_code().id;
    assert!(
        said.iter().any(|e| matches!(e, Event::OrderRejected(r) if r.order_client_id == key("a"))
            && error_of(e).is_some_and(|e| e.id == too_old)),
        "NOT sent: {said:?}"
    );
}

/// **A close past its wait still goes, alone or inside a batch**, and an opening order beside it is refused: a flatten
/// leg refused for its age would leave the position open with nothing asking again.
#[test]
fn a_close_past_its_wait_is_signed_and_an_order_beside_it_is_not() {
    use super::actor::refused_too_old;
    use std::time::{Duration, Instant};
    use vike_bridge_core::exec_actor::MAX_SUBMIT_WAIT;
    let (events, mut rx) = event_channel(64);
    let leg = OrderRequest {
        order_type: vike_model::OrderType::Market,
        reduce_only: true,
        price: None,
        ..limit_request("leg", -1, 50000.0, 0.01)
    };
    let old = Instant::now() - MAX_SUBMIT_WAIT - Duration::from_secs(1);
    let still = refused_too_old(&events, vec![limit_request("a", 1, 50000.0, 0.01), leg], old);
    assert_eq!(still.iter().map(|r| r.order_client_id).collect::<Vec<_>>(), [key("leg")]);
    let said = drain_ready(|| rx.try_recv().ok());
    assert_matches!(said.as_slice(), [Event::OrderSubmitted(s), Event::OrderRejected(r)]
        if s.order_client_id == key("a") && r.order_client_id == key("a"));
}

// --- restoring a previous session's order (decision 0121): the wire id the core asks for, the
// --- registry and asset map `adopt_restored` rebuilds, and a cancel after a restart.

/// `wire_id_for` is the cloid the wire carries for the order client id — the very string `submit` registers and
/// the recon client reads back off `frontendOpenOrders`/`userFills` — and it needs no state a
/// restart loses (a fresh client with an empty registry answers it).
#[test]
fn wire_id_for_is_the_cloid_a_submit_puts_on_the_wire() {
    let (events, _rx) = event_channel(64);
    let (client, _commands) = halt_client(events, None);
    let wire = table()
        .render(
            client
                .wire_id_for(key("vike-1"), &table())
                .expect("hyperliquid names its orders by a wire id"),
        )
        .to_string();
    assert_eq!(wire, cloid_from_order_client_id("vike-1"));
    assert_eq!(
        wire,
        OrderClientIdVenueRegistry::new().register("vike-1"),
        "what a submit registers"
    );
    assert!(wire.starts_with("0x") && wire.len() == 34, "a 128-bit 0x cloid: {wire}");
    // The row of the restore table that leans on this override: it may skip the echo rule only
    // because this client names the wire id, so the exception and the override travel together.
    assert!(
        vike_venues::venue_restore::WIRE_ID_RESTORE_VENUES.contains(&VENUE),
        "hyperliquid answers wire_id_for, so the restore table must name it as the exception"
    );
}

/// **An order placed before a restart, resting now.** A restart empties the map, so the first pass's
/// row keeps the hash, which is exactly what the core's translation asks `wire_id_for` about (decision
/// 0121): were it `None` or anything else, the restore would find nothing. The adoption teaches the
/// client, and from the next pass the row reads by the order client id, so the order is not an `UnknownOrder`
/// beside an `OrphanLocalOrder` for the rest of its life. It stays RESTORED for the first-snapshot floor.
#[test]
fn after_a_restart_a_row_keeps_the_hash_until_the_adoption_names_it() {
    use crate::reconcile::ReconcileClientHyperliquid;
    let (events, _rx) = event_channel(64);
    let registry = OrderClientIdVenueRegistry::new();
    let (mut client, _commands) = client_over(events, None, registry.clone());
    let recon = ReconcileClientHyperliquid::new(
        crate::test_support::seed_transport(vike_model::VenueNetwork::Testnet),
        "0xmaster",
        vike_model::AssetClass::CryptoPerp,
        vike_order_sessions::test_support::table(),
    )
    .with_cloids(registry.clone());
    let wire = table()
        .render(client.wire_id_for(key("old-1"), &table()).expect("hyperliquid names a wire id"))
        .to_string();
    let body = format!(
        r#"[{{"coin":"BTC","limitPx":"38123.0","oid":42177013,"orderType":"Limit","origSz":"0.0003",
             "reduceOnly":false,"side":"B","sz":"0.0003","timestamp":1794013444000,"tif":"Gtc","cloid":"{wire}"}}]"#
    );
    let pass = || recon.orders_of(&body).expect("a frontendOpenOrders body");

    let first = pass();
    assert_eq!(first[0].order_client_id, Some(key(&wire)), "an empty map names nothing");

    client.adopt_restored(&[vike_execution::RestoredOrder::new(key("old-1"), "BTC")], &table());
    let second = pass();
    assert_eq!(second[0].order_client_id, Some(key("old-1")));
    assert!(registry.is_restored(&wire), "named back, but no proof of authorship");

    let mut engine = vike_execution::testing::EngineBuilder {
        venue: VENUE,
        symbol: "BTC".to_string(),
        ..Default::default()
    }
    .build::<OrderSessions>();
    assert_eq!(engine.reregister_orders(&second), 1, "what the pass's adoption wrote");
    let local = engine.local_view();
    let held = vike_execution::recon::diff(&second, &[], &[], &local.as_view(), None);
    assert!(held.is_empty(), "the second pass raises nothing: {held:?}");
}

/// `adopt_restored` seeds the SHARED registry synchronously (so a WS frame or fill resolves the
/// moment the call returns) and queues an `Adopt` for the exec thread — one per order, in order; the
/// loop reads the venue order id as HL's numeric oid, and one that is not a number teaches none.
#[test]
fn adopt_restored_seeds_the_registry_and_queues_an_adopt_per_order() {
    let (events, _rx) = event_channel(64);
    let registry = OrderClientIdVenueRegistry::new();
    let (mut client, commands) = client_over(events, None, registry.clone());
    let numbered = vike_execution::RestoredOrder {
        venue_order_id: Some("42177013".into()),
        ..vike_execution::RestoredOrder::new(key("old-1"), "BTCUSDC.P")
    };
    let worded = vike_execution::RestoredOrder {
        venue_order_id: Some("not-a-number".into()),
        ..vike_execution::RestoredOrder::new(key("old-2"), "HYPEUSDC")
    };
    client.adopt_restored(&[numbered.clone(), worded.clone()], &table());
    assert_eq!(registry.resolve(&cloid_from_order_client_id("old-1")).as_deref(), Some("old-1"));
    assert_eq!(registry.resolve(&cloid_from_order_client_id("old-2")).as_deref(), Some("old-2"));
    client.detach();
    let adopted: Vec<_> = commands
        .try_iter()
        .map(|command| match command {
            ExecutionClientActorCommand::Adopt(order, _) => order,
            _ => panic!("only Adopt commands"),
        })
        .collect();
    assert_eq!(adopted, [numbered, worded], "exactly two Adopt commands, in order");
    let order_ids: Vec<_> = adopted.iter().map(super::actor::taught_oid).collect();
    assert_eq!(order_ids, [Some(42_177_013), None]);
}

/// **A modify after a restart.** An adopted order used to have no `oid`, so a native modify of it was
/// refused ("no resting venue order to modify"); with the oid the core taught it is the venue's
/// cancel-replace of exactly that order, as in the session that placed it.
#[test]
fn a_modify_after_an_adopt_with_the_taught_oid_reaches_the_wire() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([Ok(
            json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":22}}]}}}),
        )])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    st.adopt(&symbology(), key("old-btc"), "BTCUSDC.P", Some(11));
    st.modify(
        &symbology(),
        &limit_request("old-btc", 1, 50000.0, 0.01),
        None,
        Some(50500.0),
        Instant::now(),
    );
    match st.exchange.actions.lock().unwrap().as_slice() {
        [Action::Modify(m)] => assert_eq!(m.oid, 11, "keyed by the oid the core taught"),
        other => panic!("expected one Modify action, got {other:?}"),
    }
    assert_eq!(st.meta("old-btc").oid, Some(22), "rolled to the replacement's");
    let _ = drain_ready(|| rx.try_recv().ok());
}

/// **The cancel the restore exists for.** After a restart the exec thread's asset map is empty, so a
/// cancel by order client id used to die as "no local order mapping to cancel". Once `Adopt` has run it reaches
/// the wire as `cancelByCloid` with the cloid recomputed from the order client id and the asset resolved from
/// the USER name (a perp and a spot pair, each; decision 0290).
#[test]
fn a_cancel_after_adopt_reaches_the_wire_with_the_right_asset() {
    let (tx, mut rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    let symbol = symbology();
    st.adopt(&symbol, key("old-eth"), "ETHUSDC.P", None);
    st.adopt(&symbol, key("old-hype"), "HYPEUSDC", None);

    st.cancel(&[key("old-eth"), key("old-hype")]);

    let actions = st.exchange.actions.lock().unwrap();
    match &actions[..] {
        [Action::CancelByCloid(a)] => {
            let got: Vec<(u32, String)> =
                a.cancels.iter().map(|c| (c.asset, c.cloid.clone())).collect();
            assert_eq!(
                got,
                vec![
                    (1, cloid_from_order_client_id("old-eth")),
                    (10_107, cloid_from_order_client_id("old-hype")),
                ],
                "perp ETH is asset 1, spot @107 is 10000 + 107"
            );
        }
        other => panic!("expected one CancelByCloid, got {other:?}"),
    }
    drop(actions);
    let _ = drain_ready(|| rx.try_recv().ok());
}

/// Without an `Adopt` the cancel is rejected exactly as before (never swallowed, nothing placed);
/// an adopt for a symbol the symbology does not know inserts nothing, so it does not turn a
/// reject into a guess at an asset id.
#[test]
fn a_cancel_without_a_usable_adopt_still_rejects() {
    let (tx, mut rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    st.adopt(&symbology(), key("old-1"), "HYPE/USDC", None);
    st.cancel(&[key("old-1")]);
    assert!(st.exchange.actions.lock().unwrap().is_empty(), "no asset, so nothing to place");
    match drain_ready(|| rx.try_recv().ok()).as_slice() {
        [Event::OrderCancelRejected(e)] => assert_eq!(e.order_client_id, key("old-1")),
        other => panic!("expected one OrderCancelRejected, got {other:?}"),
    }
}

// --- cancelling an order this process never placed, by the cloid the venue printed for it (the node's
// --- `recon cancel` of a held `UnknownOrder` row: its id is the hash of an order client id nothing stores).

/// A cloid as a `recon ls` row prints it (`0x` and 32 hex digits), and a second order's.
const HEX: &str = "0xb395aaaab395aaaab395aaaab395aaaa";
const OTHER_HEX: &str = "0x00000000000000000000000000000001";

/// One `frontendOpenOrders` row: a resting buy on venue coin `coin` carrying `cloid`.
fn listed(cloid: &str, coin: &str) -> OrderStatusReport {
    OrderStatusReport {
        venue: VENUE,
        symbol: coin.into(),
        venue_order_id: "168136755771512".into(),
        order_client_id: Some(key(cloid)),
        side: 1,
        order_type: vike_model::OrderType::Limit,
        qty: 0.0002,
        filled_qty: 0.0,
        average_price: 0.0,
        status: OrderStatus::Accepted,
        timestamp: 1_000,
        price: None,
        trigger_price: None,
        trail: None,
        trail_percent: None,
    }
}

fn cancel_ok() -> Mutex<VecDeque<Result<Value, VenueApiError>>> {
    Mutex::new(VecDeque::from([Ok(
        json!({"status":"ok","response":{"data":{"statuses":["success"]}}}),
    )]))
}

/// **The cancel of an order this process never placed.** The id is sent VERBATIM on the asset of the
/// coin the account's open-order list shows for it (hashing it again would name another order, and
/// the exec thread has no entry to take the asset from), the other listed order is left alone, and
/// it ends in exactly one `OrderCanceled` naming the hex, with nothing added to the asset map.
#[test]
fn a_venue_cloid_is_cancelled_verbatim_on_the_listed_asset() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        open_orders: vec![listed(OTHER_HEX, "ETH"), listed(HEX, "BTC")],
        responses: cancel_ok(),
        ..Default::default()
    };
    let mut st = state(fake, tx);

    st.cancel_any(&symbology(), key(HEX));

    match &st.exchange.actions.lock().unwrap()[..] {
        [Action::CancelByCloid(a)] => {
            let got: Vec<(u32, &str)> =
                a.cancels.iter().map(|c| (c.asset, c.cloid.as_str())).collect();
            assert_eq!(got, vec![(0, HEX)], "BTC is asset 0; only the named order");
            assert_ne!(
                a.cancels[0].cloid,
                cloid_from_order_client_id(HEX),
                "the printed cloid is not hashed a second time"
            );
        }
        other => panic!("expected one CancelByCloid, got {other:?}"),
    }
    match drain_ready(|| rx.try_recv().ok()).as_slice() {
        [Event::OrderCanceled(c)] => assert_eq!(c.order_client_id, key(HEX)),
        other => panic!("expected exactly one OrderCanceled, got {other:?}"),
    }
    assert!(st.orders.is_empty(), "a venue cloid is not an order this thread tracks");
}

/// A spot coin (`@107`) takes its asset from the symbology like a perp does: 10000 + 107.
#[test]
fn a_venue_cloid_on_a_spot_coin_is_cancelled_on_the_spot_asset() {
    let (tx, _rx) = event_channel(64);
    let fake = FakeExchange {
        open_orders: vec![listed(HEX, "@107")],
        responses: cancel_ok(),
        ..Default::default()
    };
    let mut st = state(fake, tx);

    st.cancel_any(&symbology(), key(HEX));

    match &st.exchange.actions.lock().unwrap()[..] {
        [Action::CancelByCloid(a)] => {
            let got: Vec<(u32, &str)> =
                a.cancels.iter().map(|c| (c.asset, c.cloid.as_str())).collect();
            assert_eq!(got, vec![(10_107, HEX)]);
        }
        other => panic!("expected one CancelByCloid, got {other:?}"),
    }
}

/// Every way the order cannot be shown to exist is ONE `OrderCancelRejected` naming the hex and NOTHING
/// on the wire: the order is not listed (gone, filled, or another account's), the list cannot be read,
/// the listed coin is one the symbology lacks, and only a DIFFERENT cloid is listed (never the
/// neighbour's order).
#[test]
fn a_venue_cloid_that_cannot_be_shown_to_rest_is_rejected_and_sends_nothing() {
    let cases = [
        ("not listed", FakeExchange::default(), RefusalHyperliquidOrder::WireCancelNotListed),
        (
            "the list cannot be read",
            FakeExchange {
                open_orders: vec![listed(HEX, "BTC")],
                open_orders_fails: true,
                ..Default::default()
            },
            RefusalHyperliquidOrder::WireCancelListUnread,
        ),
        (
            "an unknown coin",
            FakeExchange { open_orders: vec![listed(HEX, "kNOPE")], ..Default::default() },
            RefusalHyperliquidOrder::WireCancelUnknownCoin { coin: "kNOPE".into() },
        ),
        (
            "only a different cloid is listed",
            FakeExchange { open_orders: vec![listed(OTHER_HEX, "BTC")], ..Default::default() },
            RefusalHyperliquidOrder::WireCancelNotListed,
        ),
    ];
    for (name, fake, why) in cases {
        let (tx, mut rx) = event_channel(64);
        let mut st = state(fake, tx);

        st.cancel_any(&symbology(), key(HEX));

        assert!(st.exchange.actions.lock().unwrap().is_empty(), "{name}: nothing placed");
        match drain_ready(|| rx.try_recv().ok()).as_slice() {
            [Event::OrderCancelRejected(e)] => {
                assert_eq!(e.order_client_id, key(HEX), "{name}");
                assert_eq!(
                    e.error.map(vike_errors::NestedError::written),
                    why.checked_error(),
                    "{name}: not sent"
                );
            }
            other => panic!("{name}: expected one OrderCancelRejected, got {other:?}"),
        }
    }
}

/// The venue is not known to keep a cloid unique across coins: two listed rows carrying the SAME
/// cloid on different coins name no single order, so nothing is sent (never "the first one") and the
/// operator hears it once, naming the id and saying it is listed more than once.
#[test]
fn a_venue_cloid_listed_twice_is_rejected_and_sends_nothing() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        open_orders: vec![listed(HEX, "BTC"), listed(HEX, "ETH")],
        responses: cancel_ok(),
        ..Default::default()
    };
    let mut st = state(fake, tx);

    st.cancel_any(&symbology(), key(HEX));

    assert!(st.exchange.actions.lock().unwrap().is_empty(), "neither coin's order was cancelled");
    match drain_ready(|| rx.try_recv().ok()).as_slice() {
        [Event::OrderCancelRejected(e)] => {
            assert_eq!(e.order_client_id, key(HEX));
            assert_eq!(
                e.error.map(vike_errors::NestedError::written),
                RefusalHyperliquidOrder::WireCancelListedTwice.checked_error()
            );
        }
        other => panic!("expected exactly one OrderCancelRejected, got {other:?}"),
    }
}

/// The new door changes nothing for an id that is ours: an order client id this thread placed cancels exactly as
/// `cancel` always did (the cloid is the hash of the order client id), and an unknown one still says so.
#[test]
fn cancel_any_of_our_own_order_client_id_is_todays_cancel() {
    let (tx, mut rx) = event_channel(64);
    let fake = FakeExchange {
        // a listing that would let the new path cancel something, to show it is not consulted
        open_orders: vec![listed(HEX, "BTC")],
        responses: Mutex::new(VecDeque::from([
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}})),
            Ok(json!({"status":"ok","response":{"data":{"statuses":["success"]}}})),
        ])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    st.submit(&symbology(), std::slice::from_ref(&limit_request("c1", 1, 50000.0, 0.01)));

    st.cancel_any(&symbology(), key("c1"));
    st.cancel_any(&symbology(), key("ghost"));

    match &st.exchange.actions.lock().unwrap()[1..] {
        [Action::CancelByCloid(a)] => {
            let got: Vec<(u32, String)> =
                a.cancels.iter().map(|c| (c.asset, c.cloid.clone())).collect();
            assert_eq!(got, vec![(0, cloid_from_order_client_id("c1"))]);
        }
        other => panic!("expected the one cancel of c1 after the order, got {other:?}"),
    }
    let evs = drain_ready(|| rx.try_recv().ok());
    assert!(
        evs.iter().any(|e| matches!(e, Event::OrderCanceled(c) if c.order_client_id == key("c1")))
    );
    let ghost: Vec<Option<vike_errors::ErrorCode>> = evs
        .iter()
        .filter_map(|e| match e {
            Event::OrderCancelRejected(r) if r.order_client_id == key("ghost") => {
                Some(r.error.map(vike_errors::NestedError::written))
            }
            _ => None,
        })
        .collect();
    assert_eq!(ghost, vec![RefusalHyperliquidOrder::NoCancelMapping.checked_error()]);
}

/// A hex id this thread DOES hold (an adopted restore) is not taken for a foreign one: it keeps the
/// path it had, which hashes the held id as it always did.
#[test]
fn a_hex_id_the_thread_holds_takes_the_old_cancel_path() {
    let (tx, _rx) = event_channel(64);
    let fake = FakeExchange {
        open_orders: vec![listed(HEX, "ETH")],
        responses: cancel_ok(),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    st.adopt(&symbology(), key(HEX), "BTCUSDC.P", None);

    st.cancel_any(&symbology(), key(HEX));

    match &st.exchange.actions.lock().unwrap()[..] {
        [Action::CancelByCloid(a)] => {
            let got: Vec<(u32, String)> =
                a.cancels.iter().map(|c| (c.asset, c.cloid.clone())).collect();
            assert_eq!(got, vec![(0, cloid_from_order_client_id(HEX))], "the adopted BTC asset");
        }
        other => panic!("expected one CancelByCloid, got {other:?}"),
    }
}

/// The shape of a venue cloid: `0x` and exactly 32 hex digits, nothing a minted order client id can be.
#[test]
fn only_0x_and_thirty_two_hex_digits_is_a_venue_cloid() {
    assert!(order_wire::is_wire_cloid(HEX));
    assert!(order_wire::is_wire_cloid(&cloid_from_order_client_id("any")));
    assert!(order_wire::is_wire_cloid("0xABCDEFabcdef0123456789ABCDEFabcd"));
    assert!(!order_wire::is_wire_cloid(&HEX[..HEX.len() - 1]), "31 digits");
    assert!(!order_wire::is_wire_cloid(&format!("{HEX}0")), "33 digits");
    assert!(!order_wire::is_wire_cloid(&HEX[2..]), "no 0x prefix");
    assert!(!order_wire::is_wire_cloid("0xg395aaaab395aaaab395aaaab395aaaa"), "not hex");
    assert!(
        !order_wire::is_wire_cloid("0Xb395aaaab395aaaab395aaaab395aaaa"),
        "prefix is lower-case"
    );
    assert!(!order_wire::is_wire_cloid(""));
    assert!(!order_wire::is_wire_cloid("c1"));
}

/// An adopt never clobbers what a live order already knows: re-announcing an order client id this session placed
/// (its `oid` captured from the response) keeps the `oid` a later modify needs.
#[test]
fn an_adopt_keeps_the_oid_of_an_order_this_session_placed() {
    let (tx, _rx) = event_channel(64);
    let fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([Ok(
            json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}}),
        )])),
        ..Default::default()
    };
    let mut st = state(fake, tx);
    st.submit(&symbology(), std::slice::from_ref(&limit_request("c1", 1, 50000.0, 0.01)));
    // A taught oid never overwrites the one this session's own accept named.
    st.adopt(&symbology(), key("c1"), "BTCUSDC.P", Some(99));
    assert_eq!(st.meta("c1").oid, Some(11));
}

/// After a modify whose outcome is UNKNOWN (post-send timeout, or an `Applied` reply naming no oid)
/// the held oid may be dead: it is RETIRED (the stale `canceled` for it is suppressed, one-shot) and
/// the next modify is refused with an explicit reason instead of aiming a replace at it.
#[test]
fn an_unknown_modify_retires_the_old_oid_and_refuses_the_next_modify() {
    let timeout = Err(VenueApiError {
        code: vike_bridge_core::transport::E_TIMEOUT_AMBIGUOUS,
        msg: "timed out".into(),
        http_status: None,
    });
    let no_oid = Ok(json!({"status":"ok","response":{"data":{"statuses":[{}]}}}));
    for (what, reply) in [("timeout", timeout), ("no new oid", no_oid)] {
        let (tx, mut rx) = event_channel(64);
        let fake = FakeExchange {
            responses: Mutex::new(VecDeque::from([
                Ok(
                    json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}}),
                ),
                reply,
            ])),
            ..Default::default()
        };
        let mut st = state(fake, tx);
        let req = limit_request("c1", 1, 50000.0, 0.01);
        st.submit(&symbology(), std::slice::from_ref(&req));
        let _ = drain_ready(|| rx.try_recv().ok());
        st.modify(&symbology(), &req, None, Some(50500.0), Instant::now());
        let _ = drain_ready(|| rx.try_recv().ok());
        assert!(st.registry.take_retired(11), "{what}: the possibly-dead oid is retired");
        let actions_before = st.exchange.actions.lock().unwrap().len();

        st.modify(&symbology(), &req, None, Some(50600.0), Instant::now());
        match drain_ready(|| rx.try_recv().ok()).as_slice() {
            [Event::OrderModifyRejected(e)] => {
                assert_eq!(
                    e.error.map(vike_errors::NestedError::written),
                    RefusalHyperliquidOrder::PreviousModifyUnknown.checked_error(),
                    "{what}: the modify refused"
                );
            }
            other => panic!("{what}: expected one OrderModifyRejected, got {other:?}"),
        }
        assert_eq!(
            st.exchange.actions.lock().unwrap().len(),
            actions_before,
            "{what}: nothing was sent at a possibly-dead oid"
        );
    }
}

/// Submit `c1` (oid 11), then time its modify out: the new oid is unknown to exec.
fn after_ambiguous_modify(
    tx: EventSender,
    fake_tail: impl FnOnce(&mut FakeExchange),
) -> (ExecutionState<FakeExchange>, OrderRequest) {
    let mut fake = FakeExchange {
        responses: Mutex::new(VecDeque::from([
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}})),
            Err(VenueApiError {
                code: vike_bridge_core::transport::E_TIMEOUT_AMBIGUOUS,
                msg: "timed out".into(),
                http_status: None,
            }),
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":99}}]}}})),
        ])),
        ..Default::default()
    };
    fake_tail(&mut fake);
    let mut st = state(fake, tx);
    let req = limit_request("c1", 1, 50000.0, 0.01);
    st.submit(&symbology(), std::slice::from_ref(&req));
    st.modify(&symbology(), &req, None, Some(50500.0), Instant::now());
    (st, req)
}

/// Feed one `orderUpdates` row for `c1`'s cloid through the REAL pump mapper.
fn websocket_row(
    st: &ExecutionState<FakeExchange>,
    order_client_id: &str,
    oid: u64,
    status: &str,
) -> Vec<Event> {
    let cloid = cloid_from_order_client_id(order_client_id);
    let frame = json!({"channel":"orderUpdates","data":[{
        "order":{"coin":"BTC","side":"B","limitPx":"50500","sz":"0.01","oid":oid,"cloid":cloid,"timestamp":1},
        "status":status,"statusTimestamp":2
    }]});
    crate::execution::user_data::map_frame_to_events(
        &frame,
        &symbology(),
        &st.registry,
        &table(),
        &AtomicBool::new(true),
        0,
    )
}

/// The reply timed out, then the WS streams the replacement `open` (same cloid, NEW oid 22): the next
/// modify is no longer refused and targets 22; the old oid's stale `canceled` is still suppressed
/// (once); an update for another order, or a non-open row, teaches nothing.
#[test]
fn a_ws_open_with_a_new_oid_after_an_ambiguous_modify_is_learned() {
    let (tx, mut rx) = event_channel(64);
    let (mut st, req) = after_ambiguous_modify(tx, |_| {});
    let _ = drain_ready(|| rx.try_recv().ok());
    // unrelated: a foreign cloid, and a non-open row of ours, are not an oid to adopt
    let other = st.registry.register("other");
    let foreign = json!({"channel":"orderUpdates","data":[{
        "order":{"coin":"BTC","side":"B","limitPx":"1","sz":"1","oid":777,"cloid":other,"timestamp":1},
        "status":"open","statusTimestamp":2}]});
    let _ = crate::execution::user_data::map_frame_to_events(
        &foreign,
        &symbology(),
        &st.registry,
        &table(),
        &AtomicBool::new(true),
        0,
    );
    assert_eq!(websocket_row(&st, "c1", 33, "triggered").len(), 1);

    // the stale cancel of the retired old oid: dropped, one-shot
    assert!(websocket_row(&st, "c1", 11, "canceled").is_empty(), "stale canceled suppressed");
    // the replacement
    assert_eq!(websocket_row(&st, "c1", 22, "open").len(), 1);

    st.modify(&symbology(), &req, None, Some(50600.0), Instant::now());
    let actions = st.exchange.actions.lock().unwrap();
    match actions.last().unwrap() {
        Action::Modify(m) => assert_eq!(m.oid, 22, "next modify targets the learned oid"),
        other => panic!("expected a Modify, got {other:?}"),
    }
    drop(actions);
    assert_eq!(st.meta("c1").oid, Some(99), "and then rolls to the reply's oid");
    assert!(matches!(drain_ready(|| rx.try_recv().ok()).as_slice(), [Event::OrderModified(_)]));
    assert_eq!(*st.exchange.status_calls.lock().unwrap(), 0, "the WS answered; no requery");
}

/// Nothing streamed: ONE `orderStatus` requery is spent at the next modify. `open` under a new oid
/// is adopted; a second attempt does not ask again.
#[test]
fn an_order_status_requery_learns_the_oid_once() {
    let (tx, mut rx) = event_channel(64);
    let (mut st, req) = after_ambiguous_modify(tx, |f| f.status_oid = Some(22));
    let _ = drain_ready(|| rx.try_recv().ok());
    st.modify(&symbology(), &req, None, Some(50600.0), Instant::now());
    match st.exchange.actions.lock().unwrap().last().unwrap() {
        Action::Modify(m) => assert_eq!(m.oid, 22),
        other => panic!("expected a Modify, got {other:?}"),
    }
    assert_eq!(*st.exchange.status_calls.lock().unwrap(), 1);
    let _ = drain_ready(|| rx.try_recv().ok());

    // a definitive `unknownOid`: still refused inside the window, and not asked a second time
    let (tx, mut rx) = event_channel(64);
    let (mut st, req) = after_ambiguous_modify(tx, |f| f.status_unknown = true);
    let _ = drain_ready(|| rx.try_recv().ok());
    for _ in 0..2 {
        st.modify(&symbology(), &req, None, Some(50600.0), Instant::now());
        assert!(matches!(
            drain_ready(|| rx.try_recv().ok()).as_slice(),
            [Event::OrderModifyRejected(_)]
        ));
    }
    assert_eq!(*st.exchange.status_calls.lock().unwrap(), 1, "one-shot");
}

/// The venue says the order is open under the HELD oid, but the unknown mark is younger than
/// `RETIRED_TTL`: the first modify may still be in flight (or `/info` lags it), so NOTHING is lifted --
/// the retirement, the mark and the oid stay, the next modify is still refused with the clear text,
/// and the requery is not spent (the next modify asks again).
#[test]
fn a_requery_that_finds_the_same_oid_inside_the_window_lifts_nothing() {
    let (tx, mut rx) = event_channel(64);
    let (mut st, req) = after_ambiguous_modify(tx, |f| f.status_oid = Some(11));
    let _ = drain_ready(|| rx.try_recv().ok());
    for asked in 1..=2 {
        st.modify(&symbology(), &req, None, Some(50600.0), Instant::now());
        match drain_ready(|| rx.try_recv().ok()).as_slice() {
            [Event::OrderModifyRejected(e)] => assert_eq!(
                e.error.map(vike_errors::NestedError::written),
                RefusalHyperliquidOrder::PreviousModifyUnknown.checked_error()
            ),
            other => panic!("expected one OrderModifyRejected, got {other:?}"),
        }
        assert_eq!(*st.exchange.status_calls.lock().unwrap(), asked, "not spent: asked again");
    }
    assert!(st.meta("c1").unknown_since.is_some(), "the unknown mark stays");
    assert_eq!(st.meta("c1").oid, Some(11));
    assert_eq!(st.exchange.actions.lock().unwrap().len(), 2, "no modify was sent at the old oid");
    assert!(st.registry.take_retired(11), "the retirement stays");
}

/// ...and once `RETIRED_TTL` has passed since the mark, open-under-the-held-oid is believed: the
/// modify proceeds on it and the retirement is withdrawn, so a real cancel of that oid is not swallowed.
#[test]
fn a_requery_that_finds_the_same_oid_after_the_window_unretires_it() {
    let (tx, _rx) = event_channel(64);
    let (mut st, req) = after_ambiguous_modify(tx, |f| {
        f.status_oid = Some(11);
        // the replace re-reports the same oid, so its own reply does not retire it again
        *f.responses.lock().unwrap().back_mut().unwrap() =
            Ok(json!({"status":"ok","response":{"data":{"statuses":[{"resting":{"oid":11}}]}}}));
    });
    st.meta_mut("c1").unknown_since = std::time::Instant::now()
        .checked_sub(super::registry::RETIRED_TTL + std::time::Duration::from_secs(1));
    st.modify(&symbology(), &req, None, Some(50600.0), Instant::now());
    match st.exchange.actions.lock().unwrap().last().unwrap() {
        Action::Modify(m) => assert_eq!(m.oid, 11),
        other => panic!("expected a Modify, got {other:?}"),
    }
    assert!(!st.registry.take_retired(11));
}

/// A `canceled`/`filled`/`replaced` status (or any reply that is not an open order) can lag or flip
/// under a replace: it settles nothing and must not spend the one-shot. Only the venue's definitive
/// `unknownOid` does (`an_order_status_requery_learns_the_oid_once`).
#[test]
fn a_not_open_order_status_does_not_spend_the_requery() {
    let (tx, mut rx) = event_channel(64);
    let (mut st, req) = after_ambiguous_modify(tx, |_| {});
    let _ = drain_ready(|| rx.try_recv().ok());
    for asked in 1..=2 {
        st.modify(&symbology(), &req, None, Some(50600.0), Instant::now());
        assert!(matches!(
            drain_ready(|| rx.try_recv().ok()).as_slice(),
            [Event::OrderModifyRejected(_)]
        ));
        assert_eq!(*st.exchange.status_calls.lock().unwrap(), asked, "asked again each time");
    }
    st.exchange.status_oid = Some(22);
    st.modify(&symbology(), &req, None, Some(50600.0), Instant::now());
    match st.exchange.actions.lock().unwrap().last().unwrap() {
        Action::Modify(m) => assert_eq!(m.oid, 22, "the later answer is still learned"),
        other => panic!("expected a Modify, got {other:?}"),
    }
}

/// A WS `open` row under the HELD oid proves nothing (it may predate the modify, or the modify may
/// not be processed yet): it must not lift the old oid's retirement nor clear the unknown mark, so the
/// real stale `canceled` of the old oid is still dropped and the next modify is still refused.
#[test]
fn a_ws_open_under_the_held_oid_lifts_nothing() {
    let (tx, mut rx) = event_channel(64);
    let (mut st, req) = after_ambiguous_modify(tx, |_| {});
    let _ = drain_ready(|| rx.try_recv().ok());
    let _ = websocket_row(&st, "c1", 11, "open");
    st.modify(&symbology(), &req, None, Some(50600.0), Instant::now());
    assert!(
        matches!(drain_ready(|| rx.try_recv().ok()).as_slice(), [Event::OrderModifyRejected(_)]),
        "still refused"
    );
    assert!(st.meta("c1").unknown_since.is_some(), "the unknown mark stays");
    assert_eq!(st.meta("c1").oid, Some(11));
    assert!(
        websocket_row(&st, "c1", 11, "canceled").is_empty(),
        "the stale canceled is still suppressed"
    );
}

/// A failed `orderStatus` request says nothing about the order and must not spend the one-shot: the
/// next modify asks again and adopts what the venue then answers.
#[test]
fn a_failed_order_status_read_does_not_spend_the_requery() {
    let (tx, mut rx) = event_channel(64);
    let (mut st, req) = after_ambiguous_modify(tx, |f| f.status_fails = true);
    let _ = drain_ready(|| rx.try_recv().ok());
    st.modify(&symbology(), &req, None, Some(50600.0), Instant::now());
    assert!(matches!(
        drain_ready(|| rx.try_recv().ok()).as_slice(),
        [Event::OrderModifyRejected(_)]
    ));
    assert_eq!(*st.exchange.status_calls.lock().unwrap(), 1);
    st.exchange.status_fails = false;
    st.exchange.status_oid = Some(22);
    st.modify(&symbology(), &req, None, Some(50600.0), Instant::now());
    assert_eq!(*st.exchange.status_calls.lock().unwrap(), 2, "asked again");
    match st.exchange.actions.lock().unwrap().last().unwrap() {
        Action::Modify(m) => assert_eq!(m.oid, 22),
        other => panic!("expected a Modify, got {other:?}"),
    }
}

#[test]
fn order_status_reply_yields_only_an_open_oid() {
    use order_wire::OrderStatusAnswer::{NotOpen, Open, UnknownOid};
    use order_wire::parse_order_status as p;
    let open = json!({"status":"order","order":{"order":{"oid":22,"cloid":"0x1"},"status":"open"}});
    assert_eq!(p(&open), Open(22));
    let filled = json!({"status":"order","order":{"order":{"oid":22},"status":"filled"}});
    assert_eq!(p(&filled), NotOpen);
    assert_eq!(p(&json!({"status":"unknownOid"})), UnknownOid);
    assert_eq!(p(&json!({"status":"err"})), NotOpen);
}

/// **A key the session table did not give, reaching the exec thread, is answered and never sent** (plan D's N5″-4).
/// The key doors refuse one before the queue (`client_tests`'
/// `a_key_from_another_table_is_refused_at_the_door_and_nothing_reaches_the_venue`); should one reach this thread all
/// the same, the submit is the terminal `OrderRejected` and the cancel the not-sent advisory, each naming the key, and
/// nothing is signed, the margin guard's venue writes included: an order never goes out under an empty id.
#[test]
fn a_key_from_another_table_reaching_the_exec_thread_is_answered_and_never_sent() {
    use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdSuffix};
    let (tx, mut rx) = event_channel(64);
    let mut st = state(FakeExchange::default(), tx);
    let stranger = OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key carries no suffix");
    let req = OrderRequest { order_client_id: stranger, ..limit_request("c1", 1, 50000.0, 0.01) };
    st.submit(&symbology(), std::slice::from_ref(&req));
    st.cancel(&[stranger]);
    assert!(st.exchange.actions.lock().unwrap().is_empty(), "nothing is signed");
    let said = drain_ready(|| rx.try_recv().ok());
    assert!(said.iter().all(|e| e.order_client_id() == Some(&stranger)), "{said:?}");
    // both NOT SENT: the submit for the key the table did not give, the cancel for an order it holds nothing of
    let not_in_table =
        vike_execution::execution_engine::RefusalExecutionOrder::OrderKeyNotInTable.checked_error();
    let no_mapping = RefusalHyperliquidOrder::NoCancelMapping.checked_error();
    assert_matches!(
        said.as_slice(),
        [Event::OrderSubmitted(_), Event::OrderRejected(r), Event::OrderCancelRejected(c)]
            if r.error.map(vike_errors::NestedError::written) == not_in_table
                && c.error.map(vike_errors::NestedError::written) == no_mapping,
        "{said:?}"
    );
}

// The margin guard and the universe reload share this fake venue and live in their own file.
#[path = "exec_margin_tests.rs"]
mod margin_guard;
