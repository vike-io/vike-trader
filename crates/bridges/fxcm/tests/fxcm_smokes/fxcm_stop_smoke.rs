//! LIVE FXCM demo smoke of the TRADE-BOUND STOP-LOSS and TAKE-PROFIT (2026-10-26): on the HEDGING demo account a
//! reduce-only `stop` and a reduce-only priced `limit` are bound to the trade they protect (`crates/bridges/fxcm/src/execution/exit/mod.rs`),
//! rest at the venue, and are removed by the venue with their trade.
//!
//! ```text
//! export FCSDK_DIR=<repo>/vendor/fcsdk/linux LD_LIBRARY_PATH=$FCSDK_DIR/lib VIKE_SETTINGS_DIR=<project>/settings
//! cargo test -p vike-fxcm --features fxcm --test fxcm_smokes -- --ignored --nocapture fxcm_stop_smoke::
//! ```
//!
//! **PLACES REAL ORDERS on the demo account**: a handful of EUR/USD market orders of 1000 units, one trade open at a
//! time, and it ends FLAT with no resting order (it asserts so, and closes what is left if a step fails). It needs the
//! market OPEN and LIQUID (Monday to Thursday, 12:30-15:30 UTC), a demo account that holds NO EUR/USD trade and no
//! resting order (it refuses to start otherwise), and the daemon's own FXCM account stopped
//! (`vike-trader account deactivate --id <N>`; reactivate it after): it opens TWO sessions of the demo login.
//!
//! What it proves, each step against the VENUE's own tables read back through the reconcile client:
//!
//! 1. a reduce-only `stop` and a reduce-only priced `limit` on a long are ACCEPTED and rest as a Stop and a Limit order;
//!    the refusals that never reach the venue are named (a part of a trade, a stop that is not reduce-only, a mark trigger,
//!    a second stop);
//! 2. a modify moves the stop in place; a cancel removes the take-profit and leaves the stop;
//! 3. the trade closed by a reduce-only market order takes its exit with it: the venue deletes it and the node hears
//!    ONE `OrderCanceled`;
//! 4. a stop that REALLY FIRES (re-set toward the market until it is hit): it is a fill under the STOP's order client id,
//!    at the stop's rate, under a closing trade id of its own, the venue holds NO trade afterwards (no hedge), and the
//!    take-profit beside it is cancelled by the venue;
//! 5. a SHORT: a buy stop above the market is placed, and cancelled.
//!
//! `fxcm_measure_a_partial_close_with_exits_and_the_exit_modifies` is a MEASUREMENT, not a proof: it prints what the venue
//! holds after a partial close of a trade carrying a stop and a take-profit, and what a price and a size modify of the
//! stop do at the venue (`MEASURED` lines), under the same preconditions, and ends flat.
//!
//! Triple-gated like the other `*_smoke.rs`: `#[ignore]`, self-skips with no fxcm demo account in the store, and
//! self-skips on a box whose shim did not load (`no ForexConnect shim` is NOT a pass: look for `LOGIN OK`).

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::time::{Duration, Instant};

use vike_bridge_core::exec_actor::ExecutionClientActor;
use vike_execution::recon::ReconcileClient;
use vike_execution::{ExecutionClient, Ingest, event_channel};
use vike_fxcm::reconcile_client_for;
use vike_fxcm::refusals::RefusalFxcmOrderId;
use vike_model::OrderCancelIntent;
use vike_model::events::{Event, OrderRejected};
use vike_model::orders::client_id::OrderIdKey;
use vike_model::{OrderRequest, OrderType, TriggerBy};
use vike_order_sessions::test_support::{key, table};

use crate::common;

const SYMBOL: &str = "EURUSD";
const INSTRUMENT: &str = "EUR/USD";
/// ONE lot of EUR/USD on the demo is its base unit size, 1000 (measured).
const LOT: f64 = 1000.0;
/// The trade of the first steps: two lots, so that a stop for ONE of them is a part of the trade.
const TRADE: f64 = 2.0 * LOT;
/// One pip of EUR/USD.
const PIP: f64 = 0.0001;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// A price on EUR/USD's five-decimal grid.
fn grid(px: f64) -> f64 {
    (px * 1e5).round() / 1e5
}

fn request(
    order_client_id: &str,
    side: i32,
    qty: f64,
    order_type: OrderType,
    reduce_only: bool,
) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Fxcm,
        symbol: SYMBOL.into(),
        side,
        qty,
        order_type,
        reduce_only,
        timestamp: now_ms(),
        ..Default::default()
    }
}

fn stop(order_client_id: &str, side: i32, qty: f64, trigger: f64) -> OrderRequest {
    OrderRequest {
        trigger_price: Some(trigger),
        ..request(order_client_id, side, qty, OrderType::Stop, true)
    }
}

fn limit(order_client_id: &str, side: i32, qty: f64, price: f64) -> OrderRequest {
    OrderRequest {
        price: Some(price),
        ..request(order_client_id, side, qty, OrderType::Limit, true)
    }
}

/// The order client id an event is about.
fn order_client_id_of(e: &Event) -> Option<OrderIdKey> {
    let id = match e {
        Event::OrderSubmitted(x) => &x.order_client_id,
        Event::OrderAccepted(x) => &x.order_client_id,
        Event::OrderRejected(x) => &x.order_client_id,
        Event::OrderCanceled(x) => &x.order_client_id,
        Event::OrderFilled(x) => &x.order_client_id,
        Event::OrderPartiallyFilled(x) => &x.order_client_id,
        Event::OrderModified(x) => &x.order_client_id,
        Event::OrderModifyRejected(x) => &x.order_client_id,
        Event::Fill(x) => &x.order_client_id,
        _ => return None,
    };
    Some(*id)
}

fn names(evs: &[Event]) -> Vec<&'static str> {
    evs.iter()
        .map(|e| match e {
            Event::OrderSubmitted(_) => "OrderSubmitted",
            Event::OrderAccepted(_) => "OrderAccepted",
            Event::Fill(_) => "Fill",
            Event::OrderPartiallyFilled(_) => "OrderPartiallyFilled",
            Event::OrderFilled(_) => "OrderFilled",
            Event::OrderCanceled(_) => "OrderCanceled",
            Event::OrderRejected(_) => "OrderRejected",
            Event::OrderModified(_) => "OrderModified",
            Event::OrderModifyRejected(_) => "OrderModifyRejected",
            _ => "other",
        })
        .collect()
}

/// Has `order_client_id` ended (filled, cancelled or rejected) in `seen`?
fn ended(seen: &[Event], order_client_id: &str) -> bool {
    seen.iter().any(|e| {
        order_client_id_of(e) == Some(key(order_client_id))
            && matches!(
                e,
                Event::OrderFilled(_) | Event::OrderCanceled(_) | Event::OrderRejected(_)
            )
    })
}

/// Has `order_client_id` been answered (accepted, or ended)?
fn answered(seen: &[Event], order_client_id: &str) -> bool {
    ended(seen, order_client_id)
        || seen.iter().any(|e| {
            order_client_id_of(e) == Some(key(order_client_id))
                && matches!(e, Event::OrderAccepted(_))
        })
}

/// How many modify answers (`OrderModified` + `OrderModifyRejected`) `order_client_id` has so far, and how many were `OrderModified`.
fn modifies(seen: &[Event], order_client_id: &str) -> (usize, usize) {
    let all = seen
        .iter()
        .filter(|e| {
            order_client_id_of(e) == Some(key(order_client_id))
                && matches!(e, Event::OrderModified(_) | Event::OrderModifyRejected(_))
        })
        .count();
    let ok = seen
        .iter()
        .filter(|e| {
            order_client_id_of(e) == Some(key(order_client_id))
                && matches!(e, Event::OrderModified(_))
        })
        .count();
    (all, ok)
}

type Books = (Vec<(String, i32, f64)>, Vec<(String, i32, f64)>);

/// The exec client, the ingest lane it answers on, a reconcile session to read the venue's tables back with, and the
/// events seen so far (every order's, in arrival order).
struct Venue {
    client: ExecutionClientActor,
    rx: tokio::sync::mpsc::Receiver<Ingest>,
    reconcile: Box<dyn ReconcileClient>,
    seen: Vec<Event>,
    sequence: u32,
}

impl Venue {
    fn order_client_id(&mut self, tag: &str) -> String {
        self.sequence += 1;
        format!("fxst{tag}{}x{}", now_ms() % 100_000_000, self.sequence)
    }

    /// Read events into `seen` until `done(&seen)` or `secs` pass.
    fn wait(&mut self, secs: u64, what: &str, done: impl Fn(&[Event]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !done(&self.seen) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; saw {:?}",
                names(&self.seen)
            );
            self.pump(Duration::from_millis(500));
        }
    }

    /// Read whatever events arrive in `duration`.
    fn pump(&mut self, duration: Duration) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let deadline = Instant::now() + duration;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            match rt.block_on(async { tokio::time::timeout(left, self.rx.recv()).await }) {
                Ok(Some(Ingest::Event(event))) => self.seen.push(event),
                Ok(Some(other)) => panic!("expected Ingest::Event, got {other:?}"),
                Ok(None) => panic!("ingest channel closed"),
                Err(_) => return,
            }
        }
    }

    /// The events about `order_client_id` so far.
    fn about(&self, order_client_id: &str) -> Vec<Event> {
        self.seen
            .iter()
            .filter(|e| order_client_id_of(e) == Some(key(order_client_id)))
            .cloned()
            .collect()
    }

    /// Submit and wait for the order to be ANSWERED (accepted, filled, cancelled or rejected).
    fn submit(&mut self, req: &OrderRequest) -> Vec<Event> {
        let order_client_id = table().render(req.order_client_id).as_str().to_owned();
        self.client.submit(req, &table()).unwrap();
        self.wait(60, &order_client_id, |seen| answered(seen, &order_client_id));
        self.about(&order_client_id)
    }

    /// A market order, waited for until it ENDS.
    fn market(&mut self, side: i32, qty: f64, reduce_only: bool) -> Vec<Event> {
        let order_client_id = self.order_client_id(if reduce_only { "mc" } else { "mo" });
        self.client
            .submit(&request(&order_client_id, side, qty, OrderType::Market, reduce_only), &table())
            .unwrap();
        self.wait(60, &order_client_id, |seen| ended(seen, &order_client_id));
        self.about(&order_client_id)
    }

    /// The venue's open trades `(trade id, side, units)` and its working orders `(type, side, units)`.
    fn books(&self) -> Books {
        let mut trades: Vec<_> = self
            .reconcile
            .fetch_fill_reports(0)
            .expect("the reconcile read of the open trades")
            .into_iter()
            .map(|f| (f.trade_id.to_string(), f.side, f.last_qty))
            .collect();
        trades.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut orders: Vec<_> = self
            .reconcile
            .fetch_order_status_reports(0)
            .expect("the reconcile read of the orders")
            .into_iter()
            .map(|o| (o.order_type.as_str().to_string(), o.side, o.qty))
            .collect();
        orders.sort_by(|a, b| a.partial_cmp(b).unwrap());
        (trades, orders)
    }

    /// The EUR/USD quote now, `(bid, ask)`, from the reconcile session's Offers table.
    fn quote(&self) -> (f64, f64) {
        let reads = vike_fxcm::account::reads::account_reads("")
            .expect("the reconcile session is registered");
        let offers = reads.offers().expect("the Offers table");
        let o = offers
            .iter()
            .find(|o| o.instrument == INSTRUMENT)
            .expect("EUR/USD in the Offers table");
        (o.bid, o.ask)
    }

    /// Close whatever is open by reduce-only market orders (the path under test, used as the cleanup too): the venue
    /// takes the exits of a closed trade with it.
    fn flatten(&mut self) {
        for _ in 0..6 {
            let (trades, orders) = self.books();
            if trades.is_empty() && orders.is_empty() {
                return;
            }
            let long: f64 = trades.iter().filter(|t| t.1 > 0).map(|t| t.2).sum();
            let short: f64 = trades.iter().filter(|t| t.1 < 0).map(|t| t.2).sum();
            if long > 0.0 {
                self.market(-1, long, true);
            }
            if short > 0.0 {
                self.market(1, short, true);
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    }
}

fn bare_fills(evs: &[Event]) -> Vec<(String, i32, f64, f64)> {
    evs.iter()
        .filter_map(|e| match e {
            Event::Fill(f) => Some((f.trade_id.to_string(), f.side, f.last_qty, f.last_price)),
            _ => None,
        })
        .collect()
}

fn rejection(evs: &[Event]) -> OrderRejected {
    match evs.last() {
        Some(Event::OrderRejected(r)) => r.clone(),
        other => panic!("expected a rejection, got {other:?} in {:?}", names(evs)),
    }
}

/// Whether `r` is refused as `id` ([`common::refused_as`]).
fn is(r: &OrderRejected, id: RefusalFxcmOrderId) -> bool {
    common::refused_as(r.error.map(vike_errors::NestedError::written).as_ref(), id.word())
}

fn count(evs: &[Event], name: &str) -> usize {
    names(evs).iter().filter(|n| **n == name).count()
}

fn the_steps(v: &mut Venue) {
    // 1. a plain BUY opens the trade the exits will protect (TWO lots, so that half of it can be asked for).
    let evs = v.market(1, TRADE, false);
    let trade = bare_fills(&evs)[0].0.clone();
    let (bid, _) = v.quote();
    assert_eq!(v.books().0, vec![(trade.clone(), 1, TRADE)]);
    println!("S1 BUY 2000: trade {trade}, bid {bid}");

    // The refusals that never reach the venue, each named.
    let c = v.order_client_id("p");
    let why = rejection(&v.submit(&stop(&c, -1, LOT, grid(bid - 20.0 * PIP))));
    assert!(is(&why, RefusalFxcmOrderId::NoWholeTrades), "a part of a trade: {why:?}");
    println!("S1 stop of 1000 on a trade of 2000: {why:?}");
    let c = v.order_client_id("n");
    let plain = OrderRequest { reduce_only: false, ..stop(&c, -1, TRADE, grid(bid - 20.0 * PIP)) };
    let why = rejection(&v.submit(&plain));
    assert!(
        is(&why, RefusalFxcmOrderId::StopNotReduceOnly),
        "a stop that is not reduce-only: {why:?}"
    );
    println!("S1 stop that is not reduce-only: {why:?}");
    let c = v.order_client_id("m");
    let mark = OrderRequest {
        trigger_by: Some(TriggerBy::Mark),
        ..stop(&c, -1, TRADE, grid(bid - 20.0 * PIP))
    };
    let why = rejection(&v.submit(&mark));
    assert!(is(&why, RefusalFxcmOrderId::StopTriggerSource), "a mark trigger: {why:?}");
    println!("S1 stop with a mark trigger: {why:?}");
    assert_eq!(v.books().1, vec![], "the refusals rested nothing");

    // 2. the stop and the take-profit bind the SAME trade and rest at the venue.
    let stop_order_client_id = v.order_client_id("s");
    let take_profit_order_client_id = v.order_client_id("t");
    let stop_request = stop(&stop_order_client_id, -1, TRADE, grid(bid - 20.0 * PIP));
    let evs = v.submit(&stop_request);
    assert_eq!(names(&evs), ["OrderSubmitted", "OrderAccepted"], "{evs:?}");
    let evs = v.submit(&limit(&take_profit_order_client_id, -1, TRADE, grid(bid + 20.0 * PIP)));
    assert_eq!(names(&evs), ["OrderSubmitted", "OrderAccepted"], "{evs:?}");
    let (trades, orders) = v.books();
    assert_eq!(trades, vec![(trade.clone(), 1, TRADE)], "binding an exit opens nothing");
    assert_eq!(
        orders,
        vec![("limit".to_string(), -1, TRADE), ("stop".to_string(), -1, TRADE)],
        "the venue holds the stop and the take-profit"
    );
    println!(
        "S2 stop {stop_order_client_id} and take-profit {take_profit_order_client_id} rest at the venue: {orders:?}"
    );
    let c = v.order_client_id("d");
    let why = rejection(&v.submit(&stop(&c, -1, TRADE, grid(bid - 25.0 * PIP))));
    assert!(is(&why, RefusalFxcmOrderId::EveryTradeBound), "{why:?}");
    println!("S2 second stop: {why:?}");

    // a modify moves the stop in place
    v.client.modify(&stop_request, &table(), None, Some(grid(bid - 19.0 * PIP))).unwrap();
    v.wait(30, "the modify", |seen| modifies(seen, &stop_order_client_id).0 >= 1);
    assert_eq!(
        modifies(&v.seen, &stop_order_client_id),
        (1, 1),
        "{:?}",
        names(&v.about(&stop_order_client_id))
    );
    println!("S2 modify of the stop: OrderModified");
    // a cancel removes the take-profit and leaves the stop
    v.client
        .cancel(key(take_profit_order_client_id.as_str()), &table(), OrderCancelIntent::Unspecified)
        .unwrap();
    v.wait(30, "the cancel", |seen| ended(seen, &take_profit_order_client_id));
    assert_eq!(
        names(&v.about(&take_profit_order_client_id)),
        ["OrderSubmitted", "OrderAccepted", "OrderCanceled"],
        "one cancel"
    );
    assert_eq!(v.books().1, vec![("stop".to_string(), -1, TRADE)]);
    println!("S2 cancel of the take-profit: the stop stays");

    // 3. the trade closed by a reduce-only market SELL takes the stop with it.
    let evs = v.market(-1, TRADE, true);
    assert_eq!(names(&evs), ["OrderSubmitted", "OrderAccepted", "Fill", "OrderFilled"], "{evs:?}");
    v.wait(30, "the venue's removal of the stop", |seen| ended(seen, &stop_order_client_id));
    let gone = v.about(&stop_order_client_id);
    assert_eq!(count(&gone, "OrderCanceled"), 1, "the stop is cancelled ONCE: {:?}", names(&gone));
    assert_eq!(count(&gone, "OrderFilled"), 0, "{:?}", names(&gone));
    assert_eq!(v.books(), (vec![], vec![]), "no trade, no resting order");
    println!("S3 trade closed by a market order: the venue removed the stop, one OrderCanceled");

    // 4. a stop that REALLY FIRES, with a take-profit beside it.
    let evs = v.market(1, LOT, false);
    let trade = bare_fills(&evs)[0].0.clone();
    let (bid, _) = v.quote();
    let stop_order_client_id = v.order_client_id("s");
    let take_profit_order_client_id = v.order_client_id("t");
    let mut accepted = grid(bid - 20.0 * PIP);
    let stop_request = stop(&stop_order_client_id, -1, LOT, accepted);
    v.submit(&stop_request);
    v.submit(&limit(&take_profit_order_client_id, -1, LOT, grid(bid + 20.0 * PIP)));
    println!(
        "S4 trade {trade}; stop at {accepted} and take-profit rest; chasing the stop to the market"
    );
    let deadline = Instant::now() + Duration::from_secs(420);
    let mut asked = accepted;
    while !ended(&v.seen, &stop_order_client_id) {
        assert!(
            Instant::now() < deadline,
            "the stop did not fire in 7 minutes: try a livelier hour"
        );
        let (bid, _) = v.quote();
        let want = grid(bid - 0.6 * PIP);
        if want > accepted && want != asked {
            let before = modifies(&v.seen, &stop_order_client_id);
            v.client.modify(&stop_request, &table(), None, Some(want)).unwrap();
            asked = want;
            v.wait(20, "the chase modify", |seen| {
                modifies(seen, &stop_order_client_id).0 > before.0
                    || ended(seen, &stop_order_client_id)
            });
            if modifies(&v.seen, &stop_order_client_id).1 > before.1 {
                accepted = want;
            } else {
                asked = accepted;
            }
        }
        v.pump(Duration::from_millis(1200));
    }
    v.wait(30, "the take-profit's cancel", |seen| ended(seen, &take_profit_order_client_id));
    let fired = v.about(&stop_order_client_id);
    assert_eq!(count(&fired, "OrderFilled"), 1, "{:?}", names(&fired));
    assert_eq!(
        count(&fired, "OrderCanceled"),
        0,
        "a fired stop is not also cancelled: {:?}",
        names(&fired)
    );
    let (id, side, qty, px) = bare_fills(&fired)[0].clone();
    assert!(id.starts_with(&format!("{trade}-close-")), "the closing fill's own id: {id}");
    assert_eq!((side, qty), (-1, LOT));
    assert!((px - accepted).abs() <= 2.0 * PIP, "filled at {px}, the stop rested at {accepted}");
    let take_profit = v.about(&take_profit_order_client_id);
    assert_eq!(
        count(&take_profit, "OrderCanceled"),
        1,
        "the take-profit is cancelled once: {:?}",
        names(&take_profit)
    );
    assert_eq!(v.books(), (vec![], vec![]), "the stop CLOSED the trade: no hedge, nothing resting");
    println!(
        "S4 the stop FIRED: {id} at {px} (rested at {accepted}); take-profit cancelled by the venue; flat"
    );

    // 5. a SHORT: a buy stop above the market is placed, and cancelled.
    let evs = v.market(-1, LOT, false);
    let short = bare_fills(&evs)[0].0.clone();
    let (_, ask) = v.quote();
    let c = v.order_client_id("b");
    let evs = v.submit(&stop(&c, 1, LOT, grid(ask + 20.0 * PIP)));
    assert_eq!(names(&evs), ["OrderSubmitted", "OrderAccepted"], "{evs:?}");
    assert_eq!(v.books().1, vec![("stop".to_string(), 1, LOT)]);
    v.client.cancel(key(c.as_str()), &table(), OrderCancelIntent::Unspecified).unwrap();
    v.wait(30, "the buy stop's cancel", |seen| ended(seen, &c));
    assert_eq!(v.books(), (vec![(short.clone(), -1, LOT)], vec![]));
    let evs = v.market(1, LOT, true);
    assert_eq!(names(&evs), ["OrderSubmitted", "OrderAccepted", "Fill", "OrderFilled"], "{evs:?}");
    assert_eq!(v.books(), (vec![], vec![]));
    println!("S5 short {short}: a buy stop above the ask rested and was cancelled; closed");
}

#[test]
#[ignore = "live demo; PLACES REAL ORDERS on the demo account (a handful of EUR/USD market orders of 1000 units); opens two sessions of the demo login"]
fn fxcm_a_stop_and_a_take_profit_bind_to_the_trade_and_the_stop_fires_on_the_hedging_demo() {
    vike_log::test_init();
    let Some(config) = common::demo_config() else {
        eprintln!("skip: no fxcm demo account credentials");
        return;
    };
    if !vike_fxcm::sdk_available() {
        eprintln!("skip: no ForexConnect shim on this box (NOT a pass)");
        return;
    }
    println!("shim: {:?} abi {:?}", vike_fxcm::sdk_shim_path(), vike_fxcm::sdk_abi_version());
    let sessions = vike_order_sessions::test_support::table();
    let recon = reconcile_client_for(&config, SYMBOL, "", &sessions).expect(
        "the reconcile login failed (re-run with --nocapture: the session thread logs FXCM's words)",
    );
    println!("LOGIN OK (reconcile session)");
    assert_eq!(
        recon.fetch_order_status_reports(0).expect("orders").len(),
        0,
        "the demo account holds a resting {SYMBOL} order: this smoke touches only its own"
    );
    let before = recon.fetch_fill_reports(0).expect("trades");
    assert!(before.is_empty(), "the demo account holds {SYMBOL} trades already: {before:?}");
    println!("balance before: {:?}", recon.fetch_balance());

    let (events, rx) = event_channel(256);
    let client = common::spawn_client(config, events);
    let mut venue = Venue { client, rx, reconcile: recon, seen: Vec::new(), sequence: 0 };
    let outcome = catch_unwind(AssertUnwindSafe(|| the_steps(&mut venue)));
    // Whatever happened above, leave the account flat by the path under test.
    venue.flatten();
    let (left, orders) = venue.books();
    println!("balance after: {:?}", venue.reconcile.fetch_balance());
    venue.client.detach();
    if let Err(panic) = outcome {
        resume_unwind(panic);
    }
    assert_eq!(
        (left.len(), orders.len()),
        (0, 0),
        "the account must end flat: {left:?} {orders:?}"
    );
    println!("FXCM STOP SMOKE DONE: flat, no resting order");
}

/// The venue's exits now: `(venue order id, kind, side, units)`, sorted.
fn exits(v: &Venue) -> Vec<(String, String, i32, f64)> {
    let mut out: Vec<_> = v
        .reconcile
        .fetch_order_status_reports(0)
        .expect("the reconcile read of the orders")
        .into_iter()
        .map(|o| (o.venue_order_id.to_string(), o.order_type.as_str().to_string(), o.side, o.qty))
        .collect();
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out
}

/// Send one modify of the stop and wait for its answer; the answer's events.
fn modify_stop(v: &mut Venue, req: &OrderRequest, qty: Option<f64>, px: Option<f64>) -> Vec<Event> {
    let order_client_id = table().render(req.order_client_id).as_str().to_owned();
    let before = modifies(&v.seen, &order_client_id).0;
    v.client.modify(req, &table(), qty, px).unwrap();
    v.wait(30, "the modify's answer", |seen| modifies(seen, &order_client_id).0 > before);
    v.about(&order_client_id)
        .into_iter()
        .filter(|e| matches!(e, Event::OrderModified(_) | Event::OrderModifyRejected(_)))
        .skip(before)
        .collect()
}

/// The two MEASUREMENTS of 2026-11-09 (decision 0264's fxcm reopen condition, and `venue_modify_mode`'s fxcm rows):
/// (a) a PARTIAL close of a trade that carries a stop and a take-profit: what the venue holds afterwards;
/// (b) a modify of the stop: its price (in place?) and its SIZE (in place, or whole venue orders added and removed?).
/// It prints `MEASURED` lines and asserts only what it needs to go on; one EUR/USD trade of 2000, then one of 1000.
fn the_measurement(v: &mut Venue) {
    let evs = v.market(1, TRADE, false);
    let trade = bare_fills(&evs)[0].0.clone();
    let (bid, _) = v.quote();
    let stop_order_client_id = v.order_client_id("s");
    let take_profit_order_client_id = v.order_client_id("t");
    let mut stop_request = stop(&stop_order_client_id, -1, TRADE, grid(bid - 30.0 * PIP));
    assert_eq!(names(&v.submit(&stop_request)), ["OrderSubmitted", "OrderAccepted"]);
    let take_profit = limit(&take_profit_order_client_id, -1, TRADE, grid(bid + 30.0 * PIP));
    assert_eq!(names(&v.submit(&take_profit)), ["OrderSubmitted", "OrderAccepted"]);
    println!(
        "M1 trade {trade} BUY 2000; stop {stop_order_client_id}, take-profit {take_profit_order_client_id}; venue exits: {:?}",
        exits(v)
    );

    // (a) close 1000 of the 2000 by a reduce-only market SELL (by trade id), then read the venue again
    let evs = v.market(-1, LOT, true);
    println!("M2 partial close of 1000: {:?}", names(&evs));
    v.pump(Duration::from_secs(5));
    let (trades, _) = v.books();
    println!("MEASURED a: open trades after the partial close: {trades:?}");
    println!("MEASURED a: venue exits after the partial close: {:?}", exits(v));
    println!(
        "MEASURED a: events for the stop {:?}, for the take-profit {:?}",
        names(&v.about(&stop_order_client_id)),
        names(&v.about(&take_profit_order_client_id))
    );

    // (b1) the stop's PRICE moved 1 pip: the same venue order id?
    let before = exits(v);
    let px = grid(bid - 29.0 * PIP);
    let ans = modify_stop(v, &stop_request, None, Some(px));
    println!("MEASURED b1 price modify: {ans:?}");
    println!("MEASURED b1 venue exits before {before:?} after {:?}", exits(v));
    stop_request.trigger_price = Some(px);

    // (b2) the stop's SIZE to 1000 (what the remainder holds) and to 500 (a part of it). The request carries the size
    // the core would hold, as the bridge reads a size equal to it as no change.
    for q in [LOT, LOT / 2.0] {
        let ans = modify_stop(v, &stop_request, Some(q), None);
        println!("MEASURED b2 size modify to {q}: {ans:?}; venue exits {:?}", exits(v));
        if ans.iter().any(|e| matches!(e, Event::OrderModified(_))) {
            stop_request.qty = q;
        }
    }

    // (b3) a second trade of 1000, then the stop's SIZE to 2000 and back to 1000
    let evs = v.market(1, LOT, false);
    println!("M3 second trade {}: BUY 1000", bare_fills(&evs)[0].0);
    for q in [TRADE, LOT] {
        let before = exits(v);
        let ans = modify_stop(v, &stop_request, Some(q), None);
        println!("MEASURED b3 size modify to {q}: {ans:?}");
        println!("MEASURED b3 venue exits before {before:?} after {:?}", exits(v));
        if ans.iter().any(|e| matches!(e, Event::OrderModified(_))) {
            stop_request.qty = q;
        }
    }
}

#[test]
#[ignore = "live demo MEASUREMENT; PLACES REAL ORDERS on the demo account (EUR/USD trades of 2000 and 1000, a stop and a take-profit); opens two sessions of the demo login"]
fn fxcm_measure_a_partial_close_with_exits_and_the_exit_modifies() {
    vike_log::test_init();
    let Some(config) = common::demo_config() else {
        eprintln!("skip: no fxcm demo account credentials");
        return;
    };
    if !vike_fxcm::sdk_available() {
        eprintln!("skip: no ForexConnect shim on this box (NOT a pass)");
        return;
    }
    println!("shim: {:?} abi {:?}", vike_fxcm::sdk_shim_path(), vike_fxcm::sdk_abi_version());
    let sessions = vike_order_sessions::test_support::table();
    let recon =
        reconcile_client_for(&config, SYMBOL, "", &sessions).expect("the reconcile login failed");
    println!("LOGIN OK (reconcile session)");
    assert!(recon.fetch_order_status_reports(0).expect("orders").is_empty(), "an order rests");
    assert!(recon.fetch_fill_reports(0).expect("trades").is_empty(), "the account holds trades");

    let (events, rx) = event_channel(256);
    let client = common::spawn_client(config, events);
    let mut venue = Venue { client, rx, reconcile: recon, seen: Vec::new(), sequence: 0 };
    let outcome = catch_unwind(AssertUnwindSafe(|| the_measurement(&mut venue)));
    venue.flatten();
    let (left, orders) = venue.books();
    venue.client.detach();
    if let Err(panic) = outcome {
        resume_unwind(panic);
    }
    assert_eq!(
        (left.len(), orders.len()),
        (0, 0),
        "the account must end flat: {left:?} {orders:?}"
    );
    println!("FXCM MEASUREMENT DONE: flat, no resting order");
}

/// **The refusal that needs no trade, on a flat account, with whichever shim is installed - and NO order placed.** A
/// reduce-only stop with nothing to protect must never rest as an entry order: with the shim of this release the binder
/// refuses it ("no open long trade ..."); with an OLDER shim (no `forex_connect_open_exits` / `forex_connect_place_exit`) the bridge refuses it
/// BEFORE the wire, naming the missing export and the remedy. Run it from a directory whose `../lib/libfcshim.so` is the
/// old shim to see the second (the loader's first rung); the account is checked flat before and after.
#[test]
#[ignore = "live demo; needs a FLAT account; places NO order when it passes (the order is refused before the wire)"]
fn fxcm_a_stop_with_nothing_to_protect_is_refused_by_name_and_rests_nothing() {
    vike_log::test_init();
    let Some(config) = common::demo_config() else {
        eprintln!("skip: no fxcm demo account credentials");
        return;
    };
    if !vike_fxcm::sdk_available() {
        eprintln!("skip: no ForexConnect shim on this box (NOT a pass)");
        return;
    }
    println!("shim: {:?} abi {:?}", vike_fxcm::sdk_shim_path(), vike_fxcm::sdk_abi_version());
    let sessions = vike_order_sessions::test_support::table();
    let recon =
        reconcile_client_for(&config, SYMBOL, "", &sessions).expect("the reconcile login failed");
    println!("LOGIN OK (reconcile session)");
    let held = recon.fetch_fill_reports(0).expect("trades");
    assert!(held.is_empty(), "the demo account holds {SYMBOL} trades already: {held:?}");

    let (events, rx) = event_channel(64);
    let client = common::spawn_client(config, events);
    let mut venue = Venue { client, rx, reconcile: recon, seen: Vec::new(), sequence: 0 };
    let c = venue.order_client_id("z");
    let evs = venue.submit(&stop(&c, -1, LOT, 0.5));
    let why = rejection(&evs);
    println!("REFUSED: {why:?}");
    assert!(
        !evs.iter().any(|e| matches!(e, Event::OrderAccepted(_))),
        "nothing may be accepted: {evs:?}"
    );
    assert!(
        is(&why, RefusalFxcmOrderId::NoTradeToBind) || is(&why, RefusalFxcmOrderId::ExitGap),
        "a refusal that names neither the missing trade nor the missing export: {why:?}"
    );
    let after = venue.books();
    venue.client.detach();
    assert_eq!(after, (vec![], vec![]), "a refused stop rested an order or opened a trade");
    println!("FXCM STOP REFUSAL SMOKE DONE: nothing rested");
}
