//! A strategy's REBALANCE on the live core (`crates/vike-core/src/runtime/cold/rebalance.rs`): the drain's arm, the
//! boundary drive and the external ends, white-box over a `RecordingClient` venue twin that acknowledges and fills
//! LATER, out of order, in part, or refuses, as a venue does. A mount on `BTCUSDT` declares `ETHUSDT` and `SOLUSDT`
//! as same-venue legs; its positions are its own hand-placed orders, filled. What each test pins:
//!
//! * no increase leaves before the LAST reduction ended, however its fills arrive (spec row 4);
//! * a reduction that fills in part and is ended by its venue, or that its venue refuses, releases the increases on
//!   the cash it actually raised (spec rows 2, 3);
//! * a new rebalance supersedes the one in flight and waits for its children (ruling 3, row 11);
//! * a flatten, the strategy's cancel of its id, or an operator's cancel of a child ends it with no increase (row 17);
//! * under `Reducing` the reductions pass and the increases are Denied by the gate (row 18);
//! * a leg the mount did not declare refuses it whole, a commanded one is refused, a `Pending` mount's is dropped
//!   (rows 14, 22);
//! * a cancel the law sent is sent for `CancelCause::Rebalance` (decision 0339): a paper book answers it, and an order
//!   the core holds itself (a held leg, an emulated parent) is ended by the core with it; so is each cancel the core
//!   sends for a cause of its own (`rebalance/cancel_causes.rs`);
//! * a link dead-man trip on its venue ends it, its opening child cancelled and a reduction kept
//!   (`rebalance/link_deadman_trip.rs`, decision 0343).
//!
//! The simulator runs the same law: `crates/vike-simulator/tests/laws/rebalance_law.rs`.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use vike_order_sessions::OrderSessions;

use super::*;
use vike_execution::Account;
use vike_execution::testing::RecordingClient;
use vike_model::events::{
    CancelCause, FillEvent, OrderAccepted, OrderCanceled, OrderFilled, OrderRejected,
    OrderSubmitted, PositionSide, TradeId,
};
use vike_model::{
    MarginMode, OrderEvent, OrderStrategyId, RebalanceLeg, RebalanceOptions, RiskLimits, Venue,
};
use vike_risk::RiskGate;

use crate::runtime::cold::rebalance::RebalanceWork;
use crate::runtime::test_support::core_of;
use vike_model::SymbolId;

#[path = "rebalance/release_law.rs"]
#[cfg(test)]
mod release_law;

#[path = "rebalance/refusals_and_journal.rs"]
#[cfg(test)]
mod refusals_and_journal;

#[path = "rebalance/mint_gate.rs"]
#[cfg(test)]
mod mint_gate;

#[path = "rebalance/cancel_causes.rs"]
#[cfg(test)]
mod cancel_causes;

#[path = "rebalance/link_deadman_trip.rs"]
#[cfg(test)]
mod link_deadman_trip;

type Core = CoreThread<RecordingClient<OrderSessions>>;
type Heard = Arc<Mutex<Vec<OrderEvent>>>;
type Call = Box<dyn FnOnce(&mut LiveBroker) + Send>;
/// The id each placing verb the strategy ran answered, under the test's own label for it.
type Named = Arc<Mutex<Vec<(String, OrderStrategyId)>>>;
/// What the strategy does in the hook that hears an order event, once a test sets it.
type React = Arc<Mutex<Option<Box<dyn FnMut(&mut LiveBroker, &OrderEvent) + Send>>>>;

const V: Venue = Venue::Sim;
const BTC: &str = "BTCUSDT";
const ETH: &str = "ETHUSDT";
const SOL: &str = "SOLUSDT";

/// Runs the next queued call on each feed-status hook, and hears every order event (then `react`, when a test set it).
struct Rb {
    calls: Arc<Mutex<VecDeque<Call>>>,
    heard: Heard,
    react: React,
}

impl Strategy<LiveBroker<'_>> for Rb {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        let call = self.calls.lock().unwrap().pop_front();
        if let Some(call) = call {
            call(broker);
        }
    }

    fn on_order_event(&mut self, broker: &mut LiveBroker, event: &OrderEvent) {
        self.heard.lock().unwrap().push(*event);
        if let Some(react) = self.react.lock().unwrap().as_mut() {
            react(broker, event);
        }
    }
}

/// The core, its strategy's queue, what it heard, the ids its verbs answered and its reaction to an order event.
struct Desk {
    c: Core,
    calls: Arc<Mutex<VecDeque<Call>>>,
    heard: Heard,
    named: Named,
    trades: u32,
    react: React,
}

/// A core on `sim` whose one mount on `BTCUSDT` declares `ETHUSDT` and `SOLUSDT`, seeded `seed`; a SPOT account (every
/// symbol `MarginMode::Cash`) when `spot`. Marks: BTC 100, ETH 10, SOL 20.
fn desk(seed: f64, spot: bool, config: CoreConfig) -> Desk {
    let calls: Arc<Mutex<VecDeque<Call>>> = Arc::new(Mutex::new(VecDeque::new()));
    let heard: Heard = Arc::new(Mutex::new(Vec::new()));
    let react: React = Arc::default();
    let mut account = Account::new(1.0, V, None, BalanceMode::Delta);
    if spot {
        let modes = [BTC, ETH, SOL].map(|s| (s.to_string(), MarginMode::Cash));
        account = account.with_default_margin_modes(Some(modes.into_iter().collect()));
    }
    let mut engine = Engine::new(
        account,
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        V,
        BTC,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_extra_symbols(vec![ETH.into(), SOL.into()]);
    engine.equity_seed = seed;
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: vec![MountLeg::same_venue(ETH), MountLeg::same_venue(SOL)],
        controller_id: Some("rb".to_string()),
        underlying_symbol: None,
        venue: V,
        symbol: BTC.into(),
        interval: "1m".into(),
        strategy: Box::new(Rb {
            calls: Arc::clone(&calls),
            heard: Arc::clone(&heard),
            react: Arc::clone(&react),
        })
        .into(),
    };
    let config = CoreConfig { strategy: Some(mount), seed_cash: seed, ..config };
    let mut c = core_of(engine, Vec::new(), config);
    // What `spawn_core` turns on for a mounted primary, which `core_of` does not.
    c.hot.engine.collect_applied_fills = true;
    for (symbol, px) in [(BTC, 100.0), (ETH, 10.0), (SOL, 20.0)] {
        c.hot.engine.price_board.set_mark(vike_model::InstrumentKey::new(V, symbol), px, 0);
    }
    Desk { c, calls, heard, named: Arc::new(Mutex::new(Vec::new())), trades: 0, react }
}

/// A rebalance labelled `label` to `legs`' weights, the law's default terms; its broker stamps its id.
fn request(label: &str, legs: &[(&str, f64)]) -> RebalanceRequest {
    RebalanceRequest {
        label: label.into(),
        legs: legs.iter().map(|&(leg, weight)| RebalanceLeg { leg: leg.into(), weight }).collect(),
        options: RebalanceOptions::default(),
        id: None,
    }
}

/// `legs` as the strategy names them: each symbol's id through its broker's door (`OrderBroker::symbol`; `""` its
/// own, a symbol the mount does not trade its own id outside the universe).
fn legs_of(b: &LiveBroker, legs: &[(&str, f64)]) -> Vec<(SymbolId, f64)> {
    let id = |name: &str| OrderBroker::symbol(b, name).expect("a mount's broker has a universe");
    legs.iter().map(|&(name, weight)| (id(name), weight)).collect()
}

/// The id `n` a mount's counter mints `n`-th (decision 0313: every placing verb takes the next, from 1).
fn id(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("an id is above zero")
}

impl Desk {
    /// The strategy runs `call` on its next hook, now.
    fn hook(&mut self, call: impl FnOnce(&mut LiveBroker) + Send + 'static) {
        self.calls.lock().unwrap().push_back(Box::new(call));
        self.c.drive_strategy_feed_status(V, BTC.into(), FeedStatus::Disconnected);
        self.c.dispatch_applied_fills();
    }

    /// The strategy runs `call` on its next hook, now, and the id its placing verb answered is kept under `label`.
    fn placing(
        &mut self,
        label: &str,
        call: impl FnOnce(&mut LiveBroker) -> OrderStrategyId + Send + 'static,
    ) {
        let (named, label) = (Arc::clone(&self.named), label.to_string());
        self.hook(move |b| {
            let id = call(b);
            named.lock().unwrap().push((label, id));
        });
    }

    /// `label` names `id`, which no verb of this desk answered (a restored rebalance's).
    fn name(&self, label: &str, id: OrderStrategyId) {
        self.named.lock().unwrap().push((label.to_string(), id));
    }

    /// The strategy rebalances to `legs`, labelled `label`.
    fn rebalance(&mut self, label: &str, legs: &[(&'static str, f64)]) {
        let legs = legs.to_vec();
        let named = label.to_string();
        self.placing(label, move |b| {
            let legs = legs_of(b, &legs);
            b.rebalance(&named, &legs, RebalanceOptions::default())
        });
    }

    /// One drain-loop boundary.
    fn boundary(&mut self) {
        self.c.boundary();
    }

    /// The strategy's id of what `label` names: the last verb kept under it, else the child of that label of a
    /// rebalance working now (as its `Children` step named it).
    fn sid(&self, label: &str) -> OrderStrategyId {
        let kept = self.named.lock().unwrap().iter().rev().find(|(l, _)| l == label).map(|k| k.1);
        kept.or_else(|| {
            let working = self.c.cold.rebalances.iter().filter_map(|r| match &r.work {
                RebalanceWork::Working(w) => Some(w),
                RebalanceWork::Asked { .. } => None,
            });
            working.flat_map(|w| w.children.iter()).rev().find(|c| c.label == label)?.id
        })
        .unwrap_or_else(|| panic!("no id under {label}"))
    }

    /// The order `label`'s id names now.
    fn id(&self, label: &str) -> OrderClientId {
        let id = self.sid(label);
        let order = self.c.hot.orders.id_order(0, id).and_then(|o| self.c.hot.orders.name(o));
        order
            .map(std::borrow::Cow::into_owned)
            .unwrap_or_else(|| panic!("{label} ({id}) names no order"))
    }

    fn event(&mut self, event: Event) {
        let _ = self.c.handle(Ingest::Event(event));
    }

    /// The venue acknowledges `id`.
    fn ack(&mut self, id: &OrderClientId) {
        self.event(Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(id.as_str()),
            timestamp: 0,
        }));
        self.event(Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(id.as_str()),
            venue_order_id: Some(format!("v-{id}").into()),
            timestamp: 0,
        }));
    }

    /// The venue fills `qty` of `id` on `symbol` at `px` (`whole`: and the order is done).
    fn fill(
        &mut self,
        id: &OrderClientId,
        (symbol, side, qty, px): (&str, i32, f64, f64),
        whole: bool,
    ) {
        self.trades += 1;
        let f = FillEvent {
            trade_id: TradeId::prefixed("t-", self.trades),
            order_client_id: vike_order_sessions::test_support::key(id.as_str()),
            venue: V,
            symbol: symbol.into(),
            side,
            last_qty: qty,
            last_price: px,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "taker".to_string().into(),
            timestamp: 0,
            mark_price: Some(px),
            position_side: PositionSide::Both,
        };
        self.event(Event::Fill(f.clone()));
        if whole {
            self.event(Event::OrderFilled(OrderFilled {
                order_client_id: vike_order_sessions::test_support::key(id.as_str()),
                fill: f,
                timestamp: 0,
            }));
        }
    }

    /// The venue ends what is left of `id`.
    fn canceled(&mut self, id: &OrderClientId) {
        self.canceled_by(id, CancelCause::Venue);
    }

    /// The venue ends what is left of `id`, saying `cause`.
    fn canceled_by(&mut self, id: &OrderClientId, cause: CancelCause) {
        self.event(Event::OrderCanceled(OrderCanceled {
            order_client_id: vike_order_sessions::test_support::key(id.as_str()),
            timestamp: 0,
            error: None,
            cause,
            filled_qty: None,
        }));
    }

    /// The venue refuses `id` before it accepts it.
    fn rejected(&mut self, id: &OrderClientId) {
        self.event(Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(id.as_str()),
            timestamp: 0,
        }));
        self.event(Event::OrderRejected(OrderRejected {
            order_client_id: vike_order_sessions::test_support::key(id.as_str()),
            timestamp: 0,
            cause: None,
            error: None,
        }));
    }

    /// The mount holds `qty` of `symbol` (`""`: its own), bought by hand at `px` and filled.
    fn hold(&mut self, symbol: &'static str, qty: f64, px: f64) {
        let label = format!("seed-{symbol}");
        let placed = label.clone();
        self.placing(&label, move |b| {
            let id = OrderBroker::symbol(b, symbol).expect("a symbol of the mount");
            OrderBroker::place(b, id, &placed, 1, qty, OrderPlacement::Market, false)
        });
        let id = self.id(&label);
        self.ack(&id);
        let on = if symbol.is_empty() { BTC } else { symbol };
        self.fill(&id, (on, 1, qty, px), true);
    }

    /// Every order the venue was sent, `(symbol, side, qty, reduce_only)`, in send order.
    fn sent(&self) -> Vec<(String, i32, f64, bool)> {
        let sent = &self.c.hot.engine.client.submissions;
        sent.iter().map(|r| (r.symbol.to_string(), r.side, r.qty, r.reduce_only)).collect()
    }

    /// What the strategy heard under `label`'s id, in order.
    fn heard(&self, label: &str) -> Vec<OrderEventKind> {
        let id = Some(self.sid(label));
        let heard = self.heard.lock().unwrap();
        heard.iter().filter(|e| e.order_strategy_id == id).map(|e| e.kind).collect()
    }

    /// The cause the rebalance `label` ended `Canceled` by, as its word (`user` or `node`); the node's end carries its
    /// error (its words are the law's own tests', `crates/vike-execution/src/rebalance/law_tests.rs`).
    fn ended_in(&self, label: &str) -> String {
        match self.heard(label).last() {
            Some(OrderEventKind::Canceled { cause: CancelCause::Node, error: None }) => {
                panic!("{label}: the node's end carries its error ({:?})", self.heard(label))
            }
            Some(OrderEventKind::Canceled { cause, .. }) => cause.word().to_string(),
            other => panic!("{label} did not end Canceled: {other:?} ({:?})", self.heard(label)),
        }
    }

    /// The `Denied` a request `broken` refuses whole is heard as (`DrainRefusal::rebalance`): its error the
    /// refusal's own.
    fn broken(broken: vike_execution::rebalance::RebalanceBroken) -> OrderEventKind {
        let denial = RefusalOrderDenial::BrokenRebalance;
        let error = broken.checked_error().unwrap_or_else(|| denial.error_code());
        OrderEventKind::Denied { error: vike_errors::NestedError::new(error), denial }
    }

    /// The orders sent on `symbol` since the first `skip`.
    fn sent_on(&self, symbol: &str, skip: usize) -> Vec<(String, i32, f64, bool)> {
        self.sent().into_iter().skip(skip).filter(|s| s.0 == symbol).collect()
    }
}

/// **A release over a BAR-clock paper engine fills its increases at the open its reductions filled at** (spec
/// §3.4): a long 1 flipped short is two children of one rebalance; the close fills at the next bar's open in its
/// moment, and the open the boundary then releases is named to the book (`ExecutionClient::fill_at_open`), so it fills
/// at that SAME open, stamped with that bar's window start, not one bar late.
#[test]
fn a_release_over_a_bar_clock_paper_engine_fills_at_its_reductions_open() {
    use std::sync::atomic::AtomicI64;
    use vike_execution::BarUpdate;
    use vike_model::Fill;
    use vike_paper::ExecutionClientPaper;

    const H: i64 = 3_600_000;
    const T0: i64 = 472_222 * H;
    type Fills = Arc<Mutex<Vec<Fill>>>;

    /// Buys 1 on bar 0 (id 1) and rebalances to -1 % on bar 2 (id 2); hears every fill and order event.
    struct Flip {
        k: usize,
        fills: Fills,
        heard: Heard,
    }
    impl Strategy<LiveBroker<'_>> for Flip {
        fn on_bar(&mut self, b: &mut LiveBroker, _bar: &Bar) {
            match self.k {
                0 => {
                    OrderBroker::place(
                        b,
                        SymbolId::OWN,
                        "seed",
                        1,
                        1.0,
                        OrderPlacement::Market,
                        false,
                    );
                }
                2 => {
                    let legs = legs_of(b, &[(BTC, -0.01)]);
                    b.rebalance("rb", &legs, RebalanceOptions::default());
                }
                _ => {}
            }
            self.k += 1;
        }
        fn on_fill(&mut self, _b: &mut LiveBroker, fill: &Fill) {
            self.fills.lock().unwrap().push(fill.clone());
        }
        fn on_order_event(&mut self, _b: &mut LiveBroker, event: &OrderEvent) {
            self.heard.lock().unwrap().push(*event);
        }
    }

    let fills: Fills = Arc::new(Mutex::new(Vec::new()));
    let heard: Heard = Arc::new(Mutex::new(Vec::new()));
    let mut engine = Engine::new(
        Account::new(1.0, V, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(V, BTC, 0.0, 0.0, 0.0),
        V,
        BTC,
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    let strategy = Flip { k: 0, fills: Arc::clone(&fills), heard: Arc::clone(&heard) };
    let mut mount = crate::testkit::mount_of(V, BTC, "1h", Box::new(strategy));
    mount.controller_id = Some("rb".to_string());
    let now = Arc::new(AtomicI64::new(T0 + H));
    let clock = Arc::clone(&now);
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        clock: Box::new(move || clock.load(Ordering::Relaxed)),
        ..CoreConfig::default()
    };
    let mut c = core_of(engine, Vec::new(), config);
    c.hot.engine.collect_applied_fills = true;
    // bar k opens at 100 + k and closes half a point higher
    for k in 0..5_i64 {
        now.store(T0 + (k + 1) * H, Ordering::Relaxed);
        let open = 100.0 + k as f64;
        let bar = Bar::ohlcv(T0 + k * H, open, open + 1.0, open - 1.0, open + 0.5, 1.0);
        let update = BarUpdate {
            venue: V,
            symbol: BTC.into(),
            interval: vike_marketdata::test_support::bar_interval("1h"),
            bar,
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        };
        let _ = c.handle(Ingest::BarClose(update));
        c.boundary();
    }
    let (seed_id, rb) = (Some(id(1)), Some(id(2)));
    let fills = fills.lock().unwrap().clone();
    let seed: Vec<_> = fills
        .iter()
        .filter(|f| f.order_strategy_id == seed_id)
        .map(|f| (f.price, f.timestamp))
        .collect();
    assert_eq!(
        seed,
        [(101.0, T0 + H)],
        "PREMISE: the bar clock fills an order at the next bar's open"
    );
    let children: Vec<_> = fills
        .iter()
        .filter(|f| f.rebalance_strategy_id == rb)
        .map(|f| (f.side, f.price, f.timestamp))
        .collect();
    assert_eq!(
        children,
        [(-1, 103.0, T0 + 3 * H), (-1, 103.0, T0 + 3 * H)],
        "the close and the open both at bar 3's open: {fills:?}"
    );
    let heard: Vec<_> = heard
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.order_strategy_id == rb)
        .map(|e| e.kind)
        .collect();
    assert_eq!(heard, vec![OrderEventKind::Accepted, OrderEventKind::Filled]);
}
