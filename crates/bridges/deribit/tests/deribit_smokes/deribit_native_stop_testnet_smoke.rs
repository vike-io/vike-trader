//! Deribit NATIVE STOP LIVE TESTNET drill: the stop kinds `VenueRestDeribit` builds (`order_params_on`),
//! driven through the PRODUCTION client (`spawn_deribit_execution_client`: the order socket, the
//! `user.trades` pump, the audit-A3 resync, the submit fence) against the real testnet, where the
//! offline fake (`tests/offline/native_stops.rs`) can only say what we believe.
//!
//!     MSYS_NO_PATHCONV=1 LANE=<free lane> just the CI box server/deribit-native-stops env \
//!       VIKE_SETTINGS_DIR=/var/lib/vike/settings VIKE_NO_LIVE_KEYS=true \
//!       cargo test -p vike-deribit --test deribit_smokes -- --ignored --nocapture deribit_native_stop_testnet_smoke::
//!
//! ORDER-PLACING, TESTNET ONLY: every socket is `TESTNET_WEBSOCKET` and [`only_testnet`] refuses to run
//! on anything else. Instrument `BTC-PERPETUAL` (INVERSE: the amount is US dollars, one lot is 10).
//! ⚠ NOT leave-flat by construction: step 1 opens a 10 USD LONG with a market order that FILLS, and
//! step 3 closes it with a stop that really triggers; a `Drop` guard cancels our labels (all start
//! with [`PREFIX`], never `cancel_all`) and flattens whatever position this run added, so a failed
//! assertion or a panic still ends flat. A run killed from outside (SIGKILL) skips destructors:
//! cancel `n0stp*` and close the position on testnet by hand.
//!
//! Double-gated like every `*_smoke.rs`: network + the default DEMO account's keys through
//! `vike_secrets::smoke_directory`; absent credentials print `SKIP` and return. The running node
//! holds a Deribit demo session of its own (the venue allows several); a reconcile pass of the
//! node that lands while one of these rests may HOLD it as an `UnknownOrder` row, so read the
//! node's `recon ls` after the run.
//!
//! What it proves, in order:
//!   1. a market BUY through the client opens the position (the stop below needs one to reduce);
//!   2. a FAR reduce-only sell stop is `preflight_order`-clean, ACCEPTED, reads back from the venue
//!      as `untriggered` / `stop_market` / `reduce_only` (by label, by instrument and through the
//!      real `ReconcileClientDeribit`, which lists it as a live `Stop` carrying our order client id), and the
//!      client's cancel ends it;
//!   2. (b) a stop-limit, a take-profit (trigger on the MARK series) and a stop on the INDEX series
//!      are accepted as `stop_limit` / `take_market` / `stop_market` with the series asked for, read
//!      back `untriggered` and cancelled;
//!   3. a TIGHT stop (one tick under the last price) TRIGGERS on the venue and closes the position:
//!      the events are `OrderSubmitted`, `OrderAccepted`, the stop's `Fill`, then `OrderFilled`
//!      (printed with their times), the position is back where it started and nothing rests. The
//!      stop's own venue id ceases to exist when it triggers (a NEW market order executes and
//!      carries the stop's `label`), which is why the fill joins by order client id;
//!   4. a stop on the wrong side of the market is refused by the venue (code 10034
//!      `trigger_price_too_high`) and surfaces as a terminal `OrderRejected` naming the cause;
//!   4. (b) (A27) a stop CANCELLED FROM ANOTHER SESSION (`private/cancel_by_label` on the drill's second
//!      socket, which the client under test never sees) is told to the node as `OrderCanceled`: the
//!      client's pump subscribes `user.orders.any.any.raw` and `map_deribit_order_row` ends the stop;
//!   5. (A27, judged) a reduce-only stop that fires with NO position to reduce leaves the venue's open
//!      orders, and the node is told it ended (`OrderCanceled`) instead of keeping it `Accepted`.
//!
//! A27's evidence is the RAW frames: a second socket subscribes `user.orders.any.any.raw` for the whole
//! run and the drill prints every frame about its own labels as `CAPTURED user.orders ...`, also when an
//! assertion fails. The row shapes `tests/offline/stop_events.rs` builds are the DOCUMENTED ones; what
//! this prints is what replaces them (and what to read first when step 4b or 5 fails: a mapper that
//! ignores the venue's real shape is the finding, not the test).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::demo_credentials::load_demo_credentials;
use tungstenite::Message;
use vike_bridge_core::websocket_session::spec::CONNECT_10S;
use vike_deribit::test_support::{
    TESTNET_REST, TESTNET_WEBSOCKET, TestnetConnection, only_testnet, public, testnet_urls,
};
use vike_deribit::transport::rpc::parse_response;
use vike_deribit::transport::ws_auth::{build_client_credentials_auth, build_private_subscribe};
use vike_deribit::{
    ReconcileClientDeribit, fetch_deribit_properties, spawn_deribit_execution_client,
};
use vike_execution::recon::ReconcileClient;
use vike_execution::{ExecutionClient, Ingest, event_channel};
use vike_model::events::Event;
use vike_model::{OrderCancelIntent, OrderRequest, OrderStatus, OrderType, TriggerBy, now_ms};
use vike_order_sessions::test_support::{key, table};
use vike_transport::websocket::{configure_websocket_stream, is_timeout};
use vike_transport::websocket_proxy::connect_websocket;

/// Every label of this drill starts with it, and nothing else on the account does.
const PREFIX: &str = "n0stp";
const INSTRUMENT: &str = "BTC-PERPETUAL";
/// `BTC-PERPETUAL`'s tick, and the lot (and minimum amount) in US dollars.
const TICK: f64 = 0.5;
const LOT: f64 = 10.0;
/// How many times the tight stop is re-placed when the market does not touch it in [`WAIT_TRIGGER`].
const ATTEMPTS: usize = 8;
const WAIT_TRIGGER: Duration = Duration::from_secs(40);

/// The last traded price of the instrument.
fn last_price() -> f64 {
    let t = public("/api/v2/public/ticker", &[("instrument_name", INSTRUMENT.to_string())]);
    let last = t["last_price"].as_f64().expect("a last price");
    println!("ticker: last={last} mark={} index={}", t["mark_price"], t["index_price"]);
    last
}

fn snap(x: f64) -> f64 {
    (x / TICK).round() * TICK
}

/// One authed testnet socket for the READS and the cleanup (the client under test owns its own): the
/// crate's [`TestnetConnection`], with this drill's reads.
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
        TestnetConnection::open(key, secret).map(Self)
    }

    fn array(&mut self, method: &str, params: &Value) -> Vec<Value> {
        let v = self.send(method, params).unwrap_or_else(|e| panic!("{method}: {}", e.msg));
        v.as_array().cloned().unwrap_or_default()
    }

    /// The net `BTC-PERPETUAL` position (US dollars, signed).
    fn position(&mut self) -> f64 {
        self.array("private/get_positions", &json!({"currency": "BTC", "kind": "future"}))
            .iter()
            .find(|p| p["instrument_name"] == INSTRUMENT)
            .and_then(|p| p["size"].as_f64())
            .unwrap_or(0.0)
    }

    /// Every open order of the account whose label starts with [`PREFIX`].
    fn open_ours(&mut self) -> Vec<Value> {
        self.array("private/get_open_orders", &json!({}))
            .into_iter()
            .filter(|o| o["label"].as_str().is_some_and(|l| l.starts_with(PREFIX)))
            .collect()
    }
}

/// Cancels, by label, whatever rests under [`PREFIX`] (OUR labels only), then returns the position to
/// `start` with a plain market order. The `Drop` guard's body, and also what the drill ends on.
fn sweep(key: &str, secret: &str, start: f64) {
    let Ok(mut c) = Conn::open(key, secret) else {
        println!("CLEANUP FAILED: no testnet socket; cancel `{PREFIX}*` and flatten by hand");
        return;
    };
    for o in c.open_ours() {
        let label = o["label"].as_str().unwrap_or_default().to_string();
        let r = c.send("private/cancel_by_label", &json!({ "label": label }));
        println!("cleanup cancel_by_label {label}: {r:?}");
    }
    let delta = c.position() - start;
    if delta.abs() > 1e-9 {
        let method = if delta > 0.0 { "private/sell" } else { "private/buy" };
        let r = c.send(
            method,
            &json!({"instrument_name": INSTRUMENT, "amount": delta.abs(), "type": "market",
                    "label": format!("{PREFIX}99")}),
        );
        println!("cleanup flatten {delta}: {:?}", r.map(|v| v["order"]["order_state"].clone()));
    }
}

struct Guard {
    key: String,
    secret: String,
    start: f64,
}

impl Drop for Guard {
    fn drop(&mut self) {
        sweep(&self.key, &self.secret, self.start);
    }
}

/// A RAW `user.orders.any.any.raw` capture on a socket of its own (A27's evidence: the frames the
/// mapper must read, VERBATIM). It authenticates and subscribes on a worker thread and keeps every
/// notification of that channel; dropping it stops the thread and PRINTS the frames about this
/// drill's own labels, so a failed assertion still leaves them in the output.
struct Capture {
    frames: Arc<Mutex<Vec<(u128, String)>>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Capture {
    fn start(key: &str, secret: &str) -> Self {
        only_testnet();
        let frames = Arc::new(Mutex::new(Vec::new()));
        let (stop, ready) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (key, secret) = (key.to_string(), secret.to_string());
        let (log, flag, up) = (Arc::clone(&frames), Arc::clone(&stop), Arc::clone(&ready));
        let t0 = Instant::now();
        let handle = std::thread::spawn(move || {
            let mut socket = connect_websocket(TESTNET_WEBSOCKET, None, Some(CONNECT_10S))
                .expect("capture WS connect");
            configure_websocket_stream(&socket, Duration::from_millis(500));
            let say = |socket: &mut tungstenite::WebSocket<_>, frame: Value, id: i64| {
                socket.send(Message::Text(frame.to_string().into())).expect("capture WS send");
                let deadline = Instant::now() + Duration::from_secs(10);
                while Instant::now() < deadline {
                    let Ok(Message::Text(raw)) = socket.read() else { continue };
                    let Ok(frame) = serde_json::from_str::<Value>(raw.as_str()) else { continue };
                    let (fid, _result, error) = parse_response(&frame);
                    if fid == Some(id) {
                        assert!(error.is_none_or(|e| e.is_null()), "capture WS ack {id}: {frame}");
                        return;
                    }
                }
                panic!("capture WS ack {id} timed out");
            };
            say(&mut socket, build_client_credentials_auth(&key, &secret, None, 1), 1);
            let channels = ["user.orders.any.any.raw".to_string()];
            say(&mut socket, build_private_subscribe(&channels, 2), 2);
            up.store(true, Ordering::SeqCst);
            while !flag.load(Ordering::Relaxed) {
                match socket.read() {
                    Ok(Message::Text(raw)) => log
                        .lock()
                        .unwrap()
                        .push((t0.elapsed().as_millis(), raw.as_str().to_string())),
                    Ok(Message::Ping(p)) => {
                        let _ = socket.send(Message::Pong(p));
                    }
                    Ok(_) => {}
                    Err(e) if is_timeout(&e) => {}
                    Err(e) => {
                        println!("capture WS read ended: {e}");
                        return;
                    }
                }
            }
            let _ = socket.close(None);
        });
        let deadline = Instant::now() + Duration::from_secs(15);
        while !ready.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(ready.load(Ordering::SeqCst), "the user.orders capture socket never came up");
        Self { frames, stop, handle: Some(handle) }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        std::thread::sleep(Duration::from_secs(2)); // the last frames of the run
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        let frames = self.frames.lock().unwrap();
        let ours: Vec<_> = frames.iter().filter(|(_, f)| f.contains(PREFIX)).collect();
        println!(
            "== CAPTURED user.orders (RAW): {} frame(s) about {PREFIX}* of {} seen",
            ours.len(),
            frames.len()
        );
        for (ms, frame) in ours {
            println!("CAPTURED user.orders {ms:>7}ms {frame}");
        }
    }
}

/// The events the client pushed into its ingest lane, printed as they arrive with their time.
struct Events {
    /// One non-blocking read of the ingest lane.
    next: Box<dyn FnMut() -> Option<Ingest>>,
    t0: Instant,
    seen: Vec<(String, String)>,
}

fn word(e: &Event) -> (String, String) {
    let table = vike_order_sessions::test_support::table();
    let id = |key| table.render(key).to_string();
    match e {
        Event::OrderSubmitted(x) => (id(x.order_client_id), "OrderSubmitted".to_string()),
        Event::OrderAccepted(x) => {
            (id(x.order_client_id), format!("OrderAccepted venue_order_id={:?}", x.venue_order_id))
        }
        Event::OrderRejected(x) => {
            (id(x.order_client_id), format!("OrderRejected error={:?}", x.error))
        }
        Event::OrderCanceled(x) => (
            id(x.order_client_id),
            format!("OrderCanceled cause={:?} error={:?}", x.cause, x.error),
        ),
        Event::OrderTriggered(x) => (id(x.order_client_id), "OrderTriggered".to_string()),
        Event::OrderFilled(x) => (id(x.order_client_id), "OrderFilled".to_string()),
        Event::OrderPartiallyFilled(x) => {
            (id(x.order_client_id), "OrderPartiallyFilled".to_string())
        }
        Event::Fill(f) => (
            id(f.order_client_id),
            format!(
                "Fill trade_id={} side={} qty={} px={}",
                f.trade_id, f.side, f.last_qty, f.last_price
            ),
        ),
        other => (String::new(), format!("{other:?}")),
    }
}

impl Events {
    /// Drain for up to `secs` until an event of `order_client_id` starts with `want`; every event is printed.
    fn wait_for(&mut self, order_client_id: &str, want: &str, secs: Duration) -> bool {
        let deadline = Instant::now() + secs;
        while Instant::now() < deadline {
            match (self.next)().map(Ingest::into_venue_event) {
                Some(Some(e)) => {
                    let (c, w) = word(&e);
                    if !c.is_empty() {
                        println!("  <<{:>6}ms {c}: {w}", self.t0.elapsed().as_millis());
                        self.seen.push((c.clone(), w.clone()));
                        if c == order_client_id && w.starts_with(want) {
                            return true;
                        }
                    }
                }
                Some(None) => {}
                None => std::thread::sleep(Duration::from_millis(100)),
            }
        }
        false
    }

    /// The words seen for `order_client_id`, in order.
    fn words_of(&self, order_client_id: &str) -> Vec<&str> {
        self.seen.iter().filter(|(c, _)| c == order_client_id).map(|(_, w)| w.as_str()).collect()
    }
}

fn order(
    order_client_id: &str,
    side: i32,
    kind: OrderType,
    trigger: Option<f64>,
    reduce: bool,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Deribit,
        symbol: INSTRUMENT.into(),
        side,
        qty: LOT,
        order_type: kind,
        trigger_price: trigger,
        reduce_only: reduce,
        timestamp: now_ms(),
        ..Default::default()
    }
}

#[test]
#[ignore = "places TESTNET orders that FILL (opens and closes a 10 USD position); run by hand"]
fn deribit_native_stops_on_the_testnet() {
    vike_log::test_init();
    only_testnet();
    let Some(creds) = load_demo_credentials() else { return };
    let (key, secret) = (creds.api_key.expose().to_string(), creds.api_secret.expose().to_string());
    let mut raw = Conn::open(&key, &secret).expect("testnet order-WS auth");
    let start = raw.position();
    if start != 0.0 || !raw.open_ours().is_empty() {
        println!(
            "SKIP: the testnet account holds a {INSTRUMENT} position ({start}) or `{PREFIX}*` orders"
        );
        return;
    }
    let _guard = Guard { key: key.clone(), secret: secret.clone(), start };
    // Declared AFTER the guard, so it drops first: the raw `user.orders` frames are printed, then the
    // account is swept.
    let _capture = Capture::start(&key, &secret);

    let grid = fetch_deribit_properties(TESTNET_REST, INSTRUMENT).expect("the instrument grid");
    assert_eq!((grid.tick_size, grid.step_size), (TICK, LOT), "BTC-PERPETUAL's grid moved");
    let (tx, mut rx) = event_channel(512);
    let mut client = spawn_deribit_execution_client(
        testnet_urls(),
        creds,
        INSTRUMENT.to_string(),
        tx,
        None,
        vike_order_sessions::test_support::table(),
    );
    let recon = ReconcileClientDeribit::connect(
        &testnet_urls(),
        &load_demo_credentials().expect("creds"),
        INSTRUMENT,
        vike_order_sessions::test_support::table(),
    )
    .expect("the recon client's own authed socket");
    let mut event =
        Events { next: Box::new(move || rx.try_recv().ok()), t0: Instant::now(), seen: Vec::new() };
    std::thread::sleep(Duration::from_secs(4)); // the pump's auth + subscribe settle

    // 1. open the smallest long
    println!("== 1. open +{LOT}");
    // The venue keeps a cancelled or filled order under its label for ~31 minutes, so a label is
    // unique to the RUN (a later run, or the probe before it, must not read this run's rows).
    let run = format!("{PREFIX}{:05}", now_ms() % 100_000);
    let lab = |n: &str| format!("{run}{n}");
    let buy = lab("01");
    client.submit(&order(&buy, 1, OrderType::Market, None, false), &table()).unwrap();
    assert!(event.wait_for(&buy, "OrderAccepted", Duration::from_secs(15)), "{buy} never accepted");
    assert!(event.wait_for(&buy, "OrderFilled", Duration::from_secs(30)), "{buy} never filled");
    assert_eq!(raw.position(), LOT, "the market buy opened one lot");

    // 2. a far reduce-only stop: accepted, untriggered at the venue, listed by the recon client,
    //    cancelled by the client
    println!("== 2. a far reduce-only stop");
    let far = lab("02");
    let far_stop = order(&far, -1, OrderType::Stop, Some(snap(last_price() * 0.8)), true);
    vike_venues::preflight_order(&far_stop)
        .expect("the capability row lets a deribit stop through");
    client.submit(&far_stop, &table()).unwrap();
    assert!(event.wait_for(&far, "OrderAccepted", Duration::from_secs(15)), "{far} never accepted");
    let rows =
        raw.array("private/get_order_state_by_label", &json!({"currency": "BTC", "label": far}));
    assert_eq!(rows.len(), 1, "the label finds the stop: {rows:?}");
    let row = &rows[0];
    println!("  venue row: {row}");
    assert_eq!(row["order_state"], "untriggered");
    assert_eq!(row["order_type"], "stop_market");
    assert_eq!(row["reduce_only"], true);
    assert_eq!(row["trigger"], "last_price", "no trigger_by asked: the default series");
    assert_eq!(row["direction"], "sell");
    let by_instrument = raw.array(
        "private/get_open_orders_by_instrument",
        &json!({"instrument_name": INSTRUMENT, "type": "all"}),
    );
    assert!(
        by_instrument.iter().any(|o| o["label"] == far.as_str()),
        "the venue's own open-order read (type=all, what the recon client asks) lists the stop"
    );
    let reports = recon.fetch_order_status_reports(0).expect("the recon read");
    let report = reports
        .iter()
        .find(|r| r.order_client_id == Some(vike_order_sessions::test_support::key(&far)))
        .unwrap_or_else(|| panic!("the restart reconcile must see the resting stop: {reports:?}"));
    assert_eq!(report.order_type, OrderType::Stop);
    assert_eq!(report.status, OrderStatus::Accepted);
    assert_eq!(report.side, -1);
    client
        .cancel(
            vike_order_sessions::test_support::key(&far),
            &table(),
            OrderCancelIntent::Unspecified,
        )
        .unwrap();
    assert!(
        event.wait_for(&far, "OrderCanceled", Duration::from_secs(15)),
        "{far} cancel not evented"
    );
    assert!(
        raw.open_ours().iter().all(|o| o["label"] != far.as_str()),
        "the cancelled stop no longer rests"
    );

    // 2b. the other kinds and the other trigger series rest too, each read back and cancelled
    println!("== 2b. stop-limit, take-profit, mark and index triggers");
    let reference = last_price();
    struct Kind {
        order_client_id: String,
        kind: OrderType,
        trigger: f64,
        limit: Option<f64>,
        by: Option<TriggerBy>,
        wire: &'static str,
        series: &'static str,
    }
    let kinds = [
        Kind {
            order_client_id: lab("03"),
            kind: OrderType::StopLimit,
            trigger: reference * 0.8,
            limit: Some(reference * 0.79),
            by: None,
            wire: "stop_limit",
            series: "last_price",
        },
        Kind {
            order_client_id: lab("04"),
            kind: OrderType::TakeProfit,
            trigger: reference * 1.2,
            limit: None,
            by: Some(TriggerBy::Mark),
            wire: "take_market",
            series: "mark_price",
        },
        Kind {
            order_client_id: lab("05"),
            kind: OrderType::Stop,
            trigger: reference * 0.8,
            limit: None,
            by: Some(TriggerBy::Index),
            wire: "stop_market",
            series: "index_price",
        },
    ];
    for Kind { order_client_id, kind, trigger, limit, by, wire, series } in kinds {
        let order_client_id = order_client_id.as_str();
        let mut req = order(order_client_id, -1, kind, Some(snap(trigger)), true);
        req.price = limit.map(snap);
        req.trigger_by = by;
        vike_venues::preflight_order(&req).expect("the capability row lets it through");
        client.submit(&req, &table()).unwrap();
        assert!(
            event.wait_for(order_client_id, "OrderAccepted", Duration::from_secs(15)),
            "{order_client_id} not accepted"
        );
        let rows = raw.array(
            "private/get_order_state_by_label",
            &json!({"currency": "BTC", "label": order_client_id}),
        );
        assert_eq!(rows.len(), 1, "{order_client_id}: {rows:?}");
        assert_eq!(rows[0]["order_type"], wire, "{order_client_id}");
        assert_eq!(rows[0]["trigger"], series, "{order_client_id}");
        assert_eq!(rows[0]["order_state"], "untriggered", "{order_client_id}");
        client
            .cancel(
                vike_order_sessions::test_support::key(order_client_id),
                &table(),
                OrderCancelIntent::Unspecified,
            )
            .unwrap();
        assert!(
            event.wait_for(order_client_id, "OrderCanceled", Duration::from_secs(15)),
            "{order_client_id} not cancelled"
        );
    }
    assert!(raw.open_ours().is_empty(), "everything above was cancelled");

    // 3. a tight stop that really triggers and closes the position
    println!("== 3. a tight stop that triggers");
    let mut closed = None;
    for attempt in 1..=ATTEMPTS {
        let order_client_id = lab(&format!("1{attempt}"));
        let trigger = snap(last_price()) - TICK;
        client
            .submit(&order(&order_client_id, -1, OrderType::Stop, Some(trigger), true), &table())
            .unwrap();
        assert!(
            event.wait_for(&order_client_id, "OrderAccepted", Duration::from_secs(15)),
            "{order_client_id} never accepted"
        );
        if event.wait_for(&order_client_id, "OrderFilled", WAIT_TRIGGER) {
            closed = Some(order_client_id);
            break;
        }
        println!(
            "  {order_client_id}: the market did not touch {trigger} in {WAIT_TRIGGER:?}; re-placing"
        );
        client
            .cancel(
                vike_order_sessions::test_support::key(&order_client_id),
                &table(),
                OrderCancelIntent::Unspecified,
            )
            .unwrap();
        event.wait_for(&order_client_id, "OrderCanceled", Duration::from_secs(15));
    }
    let closed = closed.expect("no tight stop was triggered by the testnet market");
    println!("  events of {closed}: {:?}", event.words_of(&closed));
    let words = event.words_of(&closed);
    assert!(words[0].starts_with("OrderSubmitted"), "{words:?}");
    assert!(words[1].starts_with("OrderAccepted"), "{words:?}");
    assert!(
        words.iter().any(|w| w.starts_with("Fill ")),
        "the stop's fill carries its order client id: {words:?}"
    );
    assert!(words.last().is_some_and(|w| w.starts_with("OrderFilled")), "{words:?}");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(raw.position(), 0.0, "the stop closed the position");
    assert!(raw.open_ours().is_empty(), "nothing rests after the trigger");

    // 4. the wrong side of the market is refused by the venue and surfaces as a terminal reject
    println!("== 4. a stop on the wrong side");
    let wrong = lab("06");
    client
        .submit(
            &order(&wrong, -1, OrderType::Stop, Some(snap(last_price() * 1.2)), false),
            &table(),
        )
        .unwrap();
    assert!(
        event.wait_for(&wrong, "OrderRejected", Duration::from_secs(15)),
        "{wrong} not refused"
    );
    let words = event.words_of(&wrong);
    assert!(
        words.iter().any(|w| w.contains("trigger_price_too_high")),
        "the venue's reason is carried: {words:?}"
    );
    assert!(raw.open_ours().is_empty(), "a refused stop rests nowhere");

    // 4b. (A27) a stop cancelled from ANOTHER session: the drill's `raw` socket is a session the client
    //     under test never sees, so the only way the node can learn of the end is the pump's
    //     `user.orders` subscription. A reduce-only stop is accepted with no position (measured).
    println!("== 4b. a stop cancelled from another session");
    let elsewhere = lab("07");
    client
        .submit(
            &order(&elsewhere, -1, OrderType::Stop, Some(snap(last_price() * 0.8)), true),
            &table(),
        )
        .unwrap();
    assert!(
        event.wait_for(&elsewhere, "OrderAccepted", Duration::from_secs(15)),
        "{elsewhere} not accepted"
    );
    let cancelled = raw.send("private/cancel_by_label", &json!({ "label": elsewhere.as_str() }));
    println!("  cancel_by_label from the drill's own session: {cancelled:?}");
    let told = event.wait_for(&elsewhere, "OrderCanceled", Duration::from_secs(15));
    println!("  events the node got for {elsewhere}: {:?}", event.words_of(&elsewhere));
    assert!(
        told,
        "{elsewhere} was cancelled by another session and the node was never told (read the CAPTURED \
         user.orders frames: a row the mapper does not read is the finding)"
    );
    assert!(raw.open_ours().is_empty(), "the stop cancelled elsewhere no longer rests");

    // 5. a reduce-only stop whose position is GONE: the venue accepts it, holds it, and when it
    //    triggers it executes nothing. JUDGED (A27): the node must be told it ended, instead of keeping
    //    it ACCEPTED; the venue's own rows (history, label lookup) and the captured frames are printed.
    println!("== 5. a reduce-only stop with no position to reduce");
    let mut fired = false;
    for attempt in 1..=ATTEMPTS {
        let order_client_id = lab(&format!("2{attempt}"));
        client
            .submit(
                &order(
                    &order_client_id,
                    -1,
                    OrderType::Stop,
                    Some(snap(last_price()) - TICK),
                    true,
                ),
                &table(),
            )
            .unwrap();
        assert!(
            event.wait_for(&order_client_id, "OrderAccepted", Duration::from_secs(15)),
            "{order_client_id} not accepted"
        );
        let t = Instant::now();
        let mut vanished = false;
        while t.elapsed() < WAIT_TRIGGER {
            std::thread::sleep(Duration::from_millis(500));
            if raw.open_ours().is_empty() {
                vanished = true;
                break;
            }
        }
        if !vanished {
            client
                .cancel(
                    vike_order_sessions::test_support::key(&order_client_id),
                    &table(),
                    OrderCancelIntent::Unspecified,
                )
                .unwrap();
            event.wait_for(&order_client_id, "OrderCanceled", Duration::from_secs(15));
            continue;
        }
        println!("  {order_client_id} left the venue's open orders after {:?}", t.elapsed());
        std::thread::sleep(Duration::from_secs(2));
        let by_label = raw.send(
            "private/get_order_state_by_label",
            &json!({"currency": "BTC", "label": order_client_id}),
        );
        println!("  by label: {by_label:?}");
        let hist = raw.array(
            "private/get_order_history_by_instrument",
            &json!({"instrument_name": INSTRUMENT, "count": 4, "include_old": true, "include_unfilled": true}),
        );
        for o in hist.iter().filter(|o| o["label"] == order_client_id.as_str()) {
            println!(
                "  history: id={} state={} type={} reject={} cancel={} filled={}",
                o["order_id"],
                o["order_state"],
                o["order_type"],
                o["reject_reason"],
                o["cancel_reason"],
                o["filled_amount"]
            );
        }
        let told = event.wait_for(&order_client_id, "OrderCanceled", Duration::from_secs(20));
        let words = event.words_of(&order_client_id);
        println!("  events the node got for {order_client_id}: {words:?}");
        assert!(
            told,
            "{order_client_id} left the venue's open orders without a fill and the node was never told it \
             ended (read the CAPTURED user.orders frames and the history rows above): {words:?}"
        );
        assert!(
            !words.iter().any(|w| w.starts_with("Fill ") || w.starts_with("OrderFilled")),
            "a reduce-only stop on a flat position filled nothing: {words:?}"
        );
        fired = true;
        break;
    }
    assert!(fired, "no reduce-only stop fired in {ATTEMPTS} attempts: step 5 was not exercised");
    assert_eq!(raw.position(), 0.0, "a reduce-only stop never opens a position");

    // 6. the restart reconcile sees nothing of ours
    let reports = recon.fetch_order_status_reports(0).expect("the recon read");
    assert!(
        reports.iter().all(|r| !r.order_client_id.is_some_and(|k| {
            vike_order_sessions::test_support::table().render(k).as_str().starts_with(PREFIX)
        })),
        "no resting order of ours: {reports:?}"
    );
    assert_eq!(raw.position(), 0.0, "flat");
    client.detach();
    println!("END: flat, nothing resting");
}
