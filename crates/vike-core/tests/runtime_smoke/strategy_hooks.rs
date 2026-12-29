//! The strategy hooks `on_feed_status`, `on_flow_toxicity` and `on_order_event` through the live runtime.

use vike_execution::{FlowUpdate, StreamStatusUpdate};
use vike_model::Venue;
use vike_model::events::OrderRejected;
use vike_model::{FeedStatus, FlowToxicity, OrderEvent, OrderEventKind, StreamLabel, StreamWord};
use vike_order_sessions::OrderSessions;

use super::*;
use crate::kit::events::binance_quote;
use vike_model::SymbolId;

// ---- feed-health hook: Strategy::on_feed_status (audit co7) ------------------------------------
//
// Feed-death signals (StreamHealth Gap/Stale/Live) reach a MOUNTED strategy through the additive
// Ingest::StreamStatus lane + the runtime's drive_strategy_feed_status dispatch. The hook fires
// ONLY on a status change (an occasional control event), NOT per market message — so it never
// touches the per-tick / event-fold hot path.

/// Records every `on_feed_status` transition, and separately counts `on_tick_quote` — so one test
/// can assert (a) a StreamStatus lane message fires `on_feed_status` with the mapped `FeedStatus`,
/// and (b) a plain market quote fires `on_tick_quote` but NOT `on_feed_status`.
struct FeedStatusRecorder {
    statuses: Arc<Mutex<Vec<FeedStatus>>>,
    quotes: Arc<AtomicUsize>,
}
impl Strategy<LiveBroker<'_>> for FeedStatusRecorder {
    fn on_tick_quote(&mut self, _broker: &mut LiveBroker, _q: &TickQuote) {
        self.quotes.fetch_add(1, Ordering::Relaxed);
    }
    fn on_feed_status(&mut self, _broker: &mut LiveBroker, status: FeedStatus) {
        self.statuses.lock().unwrap().push(status);
    }
}

/// The required gate: a stream-status transition on the ingest lane fires `on_feed_status` (down
/// then up), while a normal market quote fires `on_tick_quote` and NEVER `on_feed_status`. Both
/// lanes are lossless + shutdown is lossless, so all three messages fold before join — deterministic.
#[test]
fn feed_status_hook_fires_on_change_not_per_market_message() {
    let engine = engine_on(Venue::Binance, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let statuses = Arc::new(Mutex::new(Vec::new()));
    let quotes = Arc::<AtomicUsize>::default();
    let mut config = test_config(1.0);
    config.strategy = Some(mount_of(
        Venue::Binance,
        "BTCUSDT",
        "1m",
        Box::new(FeedStatusRecorder {
            statuses: Arc::clone(&statuses),
            quotes: Arc::clone(&quotes),
        }),
    ));
    let handle = spawn_core(engine, config);
    let ticks = handle.tick_sender();

    // a normal market message (quote) — fires on_tick_quote, must NOT fire on_feed_status
    ticks
        .quote(QuoteUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            quote: TickQuote {
                timestamp: 1,
                local_timestamp: 0,
                bid: 100.0,
                ask: 100.2,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: Default::default(),
            },
            lane: vike_execution::TickLaneNo::NONE,
        })
        .unwrap();
    // feed dies, then recovers — each transition fires on_feed_status exactly once
    let status = |s: FeedStatus| StreamStatusUpdate {
        venue: Venue::Binance,
        symbol: "BTCUSDT".into(),
        stream: StreamWord::Lane(StreamLabel::Quotes),
        status: s,
    };
    ticks.stream_status(status(FeedStatus::Disconnected)).unwrap();
    ticks.stream_status(status(FeedStatus::Live)).unwrap();

    handle.shutdown_and_join();

    assert_eq!(quotes.load(Ordering::Relaxed), 1, "the market quote fired on_tick_quote once");
    assert_eq!(
        *statuses.lock().unwrap(),
        vec![FeedStatus::Disconnected, FeedStatus::Live],
        "on_feed_status fired once per status change (down then up) and NOT for the market quote"
    );
}

/// A status update for a DIFFERENT (venue, symbol) than the mount must never reach the strategy —
/// the dispatch routes by (venue, symbol), so an unrelated feed's death is ignored.
#[test]
fn feed_status_for_other_symbol_is_ignored() {
    let engine = engine_on(Venue::Binance, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let statuses = Arc::new(Mutex::new(Vec::new()));
    let mut config = test_config(1.0);
    config.strategy = Some(mount_of(
        Venue::Binance,
        "BTCUSDT",
        "1m",
        Box::new(FeedStatusRecorder {
            statuses: Arc::clone(&statuses),
            quotes: Arc::<AtomicUsize>::default(),
        }),
    ));
    let handle = spawn_core(engine, config);
    let ticks = handle.tick_sender();

    // ETHUSDT feed dies — the BTCUSDT mount must not hear it
    ticks
        .stream_status(StreamStatusUpdate {
            venue: Venue::Binance,
            symbol: "ETHUSDT".into(),
            stream: StreamWord::Lane(StreamLabel::Quotes),
            status: FeedStatus::Disconnected,
        })
        .unwrap();
    // the mounted symbol's feed dies — this one DOES reach the strategy
    ticks
        .stream_status(StreamStatusUpdate {
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            stream: StreamWord::Lane(StreamLabel::Quotes),
            status: FeedStatus::Disconnected,
        })
        .unwrap();
    handle.shutdown_and_join();

    assert_eq!(
        *statuses.lock().unwrap(),
        vec![FeedStatus::Disconnected],
        "only the mounted (venue, symbol)'s status change reaches the strategy"
    );
}

// ---- flow-toxicity hook: Strategy::on_flow_toxicity (RTDS wallet-toxicity guard, 5c) --------------------
//
// Per-side toxic-flow readings reach a MOUNTED strategy through the additive Ingest::Flow lane +
// the runtime's drive_strategy_flow dispatch — the exact twin of the feed-status lane above. The
// hook fires only on a toxicity update (an occasional control event), routed by the mount's OWN
// (venue, symbol), never touching the per-tick / event-fold hot path.

/// Records every `on_flow_toxicity` reading so a test can assert the runtime routed the right FlowToxicity.
struct FlowRecorder {
    flows: Arc<Mutex<Vec<FlowToxicity>>>,
}
impl Strategy<LiveBroker<'_>> for FlowRecorder {
    fn on_flow_toxicity(&mut self, _broker: &mut LiveBroker, flow: FlowToxicity) {
        self.flows.lock().unwrap().push(flow);
    }
}

/// A flow update for the MOUNTED (venue, symbol) fires `on_flow_toxicity` with exactly the delivered reading,
/// while a flow for a DIFFERENT (venue, symbol) never reaches the strategy — the dispatch routes by
/// the mount's own key, the same predicate the feed-status lane uses.
#[test]
fn flow_hook_fires_for_the_mounted_pair_only() {
    let engine = engine_on(Venue::Binance, "BTCUSDT", RecordingClient::<OrderSessions>::default());
    let flows = Arc::new(Mutex::new(Vec::new()));
    let mut config = test_config(1.0);
    config.strategy = Some(mount_of(
        Venue::Binance,
        "BTCUSDT",
        "1m",
        Box::new(FlowRecorder { flows: Arc::clone(&flows) }),
    ));
    let handle = spawn_core(engine, config);
    let ticks = handle.tick_sender();

    // a DIFFERENT symbol's toxicity — the BTCUSDT mount must not hear it
    ticks
        .flow(FlowUpdate {
            venue: Venue::Binance,
            symbol: "ETHUSDT".into(),
            flow: FlowToxicity { bid: 0.9, ask: 0.9, timestamp: 1 },
        })
        .unwrap();
    // the mounted (venue, symbol)'s toxicity — this one DOES reach the strategy
    ticks
        .flow(FlowUpdate {
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            flow: FlowToxicity { bid: 0.25, ask: 0.75, timestamp: 2 },
        })
        .unwrap();

    handle.shutdown_and_join();

    assert_eq!(
        *flows.lock().unwrap(),
        vec![FlowToxicity { bid: 0.25, ask: 0.75, timestamp: 2 }],
        "only the mounted (venue, symbol)'s toxicity reaches on_flow_toxicity"
    );
}

/// Rests a quote on the first market quote, then PULLS it via `mass_cancel` when the feed
/// disconnects — the canonical "pull my quotes when my feed dies" behavior. Proves orders buffered
/// INSIDE `on_feed_status` route through the one live path (drain_broker) exactly like the tick lanes.
struct PullOnDisconnect {
    rested: Arc<AtomicBool>,
}
impl Strategy<LiveBroker<'_>> for PullOnDisconnect {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        if !self.rested.swap(true, Ordering::Relaxed) {
            broker.place(
                SymbolId::OWN,
                "bid",
                1,
                1.0,
                OrderPlacement::Limit { price: 100.0 },
                false,
            );
        }
    }
    fn on_feed_status(&mut self, broker: &mut LiveBroker, status: FeedStatus) {
        if matches!(status, FeedStatus::Disconnected | FeedStatus::Stale) {
            broker.mass_cancel(); // pull all resting quotes on a dead/stale feed
        }
    }
}

#[test]
fn feed_status_disconnect_pulls_resting_quotes() {
    let rested = Arc::<AtomicBool>::default();
    let mut config = test_config(1.0);
    config.strategy = Some(mount_of(
        Venue::Binance,
        "BTCUSDT",
        "1m",
        Box::new(PullOnDisconnect { rested: Arc::clone(&rested) }),
    ));
    let handle = spawn_core(batch_engine(RiskLimits::new()), config);
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();

    // rest a quote (BatchTestClient accepts → Accepted)
    ticks
        .quote(QuoteUpdate {
            venue: vike_model::Venue::Binance,
            symbol: "BTCUSDT".into(),
            quote: TickQuote {
                timestamp: 1,
                local_timestamp: 0,
                bid: 100.0,
                ask: 100.2,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: Default::default(),
            },
            lane: vike_execution::TickLaneNo::NONE,
        })
        .unwrap();
    // feed dies → the strategy pulls its resting quote from inside on_feed_status
    ticks
        .stream_status(StreamStatusUpdate {
            venue: Venue::Binance,
            symbol: "BTCUSDT".into(),
            stream: StreamWord::Lane(StreamLabel::Quotes),
            status: FeedStatus::Disconnected,
        })
        .unwrap();
    handle.shutdown_and_join();

    let snap = cell.load();
    assert_eq!(snap.orders.len(), 1, "the one resting quote (pulled, not re-created)");
    assert_eq!(
        snap.orders[0].status,
        OrderStatus::Canceled,
        "the resting quote was pulled on disconnect via on_feed_status → mass_cancel"
    );
}

// ---- order-lifecycle hook: Strategy::on_order_event (position-executor stage 3) ----------------
//
// A NON-FILL order outcome (a venue REJECT / CANCEL / EXPIRE, or a RiskGate DENY) reaches the
// mounted strategy that OWNS the order through the additive on_order_event hook: the engine captures
// the transition (tagged with the order's (venue, symbol)) and the runtime routes it to that mount's
// hook — the on_fill lane's twin. It fires at ORDER cadence, never per market message, so a plain
// quote NEVER fires it. Fills stay on on_fill (never double-delivered here).

/// Rejects every order at the venue (emits OrderRejected for the submitted order client id). The gate passes
/// first, so the order registers then goes Submitted → Rejected — the venue-reject path
/// on_order_event must surface.
#[derive(Default)]
struct RejectingClient {
    events: VecDeque<Event>,
}
impl ExecutionClient for RejectingClient {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        self.events.push_back(Event::OrderRejected(OrderRejected {
            cause: None,
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
            error: None,
        }));
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    } // never canceled in the reject test
    fn poll_events(&mut self) -> Option<Event> {
        self.events.pop_front()
    }
}

/// Records every on_order_event, counts on_tick_quote, and places ONE labelled limit on its first
/// quote (so an order client id is minted and its outcome routes back). When `cancel_on_later` is set it cancels
/// that order by its id on every subsequent quote — driving a venue cancel through the same hook.
struct OrderEventRecorder {
    events: Arc<Mutex<Vec<OrderEvent>>>,
    quotes: Arc<AtomicUsize>,
    cancel_on_later: bool,
    label: &'static str,
    /// The id `place` answered for the one limit.
    placed: Option<vike_model::OrderStrategyId>,
}
impl Strategy<LiveBroker<'_>> for OrderEventRecorder {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        self.quotes.fetch_add(1, Ordering::Relaxed);
        if let Some(placed) = self.placed {
            if self.cancel_on_later {
                broker.cancel(placed);
            }
        } else {
            let limit = OrderPlacement::Limit { price: 100.0 };
            self.placed = Some(broker.place(SymbolId::OWN, self.label, 1, 1.0, limit, false));
        }
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &OrderEvent) {
        self.events.lock().unwrap().push(*event);
    }
}

/// The required gate: a venue REJECT of the strategy's own order fires on_order_event exactly once
/// (with the reject reason + the strategy's order client id), while a plain market quote fires on_tick_quote and
/// NEVER on_order_event. The tick lane is lossless + shutdown is lossless, so all messages fold
/// before join — deterministic.
#[test]
fn order_event_hook_fires_on_reject_not_per_market_message() {
    let engine = engine_on(Venue::Binance, "BTCUSDT", RejectingClient::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let quotes = Arc::<AtomicUsize>::default();
    let mut config = test_config(1.0);
    config.strategy = Some(mount_of(
        Venue::Binance,
        "BTCUSDT",
        "1m",
        Box::new(OrderEventRecorder {
            events: Arc::clone(&events),
            quotes: Arc::clone(&quotes),
            cancel_on_later: false,
            label: "entry",
            placed: None,
        }),
    ));
    let handle = spawn_core(engine, config);
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();

    ticks.quote(binance_quote(1)).unwrap(); // submit → venue REJECTS → on_order_event(Rejected)
    ticks.quote(binance_quote(2)).unwrap(); // a plain market quote — on_tick_quote, NOT on_order_event
    handle.shutdown_and_join();

    assert_eq!(quotes.load(Ordering::Relaxed), 2, "both market quotes fired on_tick_quote");
    let got = events.lock().unwrap().clone();
    assert_eq!(
        got.len(),
        1,
        "exactly ONE order event (the reject), NOT one per market quote: {got:?}"
    );
    let snap = cell.load();
    assert_eq!(snap.orders.len(), 1, "the one submitted-then-rejected order");
    assert_eq!(snap.orders[0].status, OrderStatus::Rejected);
    assert_eq!(
        got[0],
        OrderEvent {
            // The STRATEGY's own address for the order — the id `place` answered (its first: 1),
            // stamped by the runtime from the order's record (decision 0313). It is the only one a
            // strategy hears: no order client id rides the event (plan D's B3).
            order_strategy_id: vike_model::OrderStrategyId::new(1),
            rebalance_strategy_id: None,
            // a venue reject that names no error is heard as the unstated one (SPEC_NO_TEXT §2.1)
            kind: OrderEventKind::Rejected {
                error: vike_errors::NestedError::new(vike_errors::ErrorCode::UNSTATED),
                cause: None,
            },
        },
        "on_order_event delivered the venue reject (its error + the strategy's OWN order id)",
    );
}

/// A venue ACCEPT then CANCEL of the strategy's own order each fire on_order_event once, in order,
/// for the same order client id — and fills are NOT among them (they flow on_fill). Uses BatchTestClient
/// (accepts on submit, cancels on cancel).
#[test]
fn order_event_hook_fires_on_accept_then_cancel() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut config = test_config(1.0);
    config.strategy = Some(mount_of(
        Venue::Binance,
        "BTCUSDT",
        "1m",
        Box::new(OrderEventRecorder {
            events: Arc::clone(&events),
            quotes: Arc::<AtomicUsize>::default(),
            cancel_on_later: true,
            label: "entry",
            placed: None,
        }),
    ));
    let handle = spawn_core(batch_engine(RiskLimits::new()), config);
    let ticks = handle.tick_sender();

    ticks.quote(binance_quote(1)).unwrap(); // submit → BatchTestClient ACCEPTS → on_order_event(Accepted)
    ticks.quote(binance_quote(2)).unwrap(); // cancel by id → CANCELED → on_order_event(Canceled)
    handle.shutdown_and_join();

    let got = events.lock().unwrap().clone();
    let kinds: Vec<_> = got.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![
            OrderEventKind::Accepted,
            OrderEventKind::Canceled { cause: vike_model::events::CancelCause::Acked, error: None }
        ],
        "on_order_event saw the venue accept then the cancel, in order (no fill among them): {got:?}",
    );
    assert!(
        got.iter()
            .all(|e| e.order_strategy_id.is_some()
                && e.order_strategy_id == got[0].order_strategy_id),
        "both transitions carried the SAME order id: {got:?}",
    );
}

/// Accepts every order at the venue, then FULLY FILLS it — the market maker's ordinary outcome, and
/// the one that used to reach a quoting strategy as nothing at all.
#[derive(Default)]
struct FillingClient {
    events: VecDeque<Event>,
}
impl ExecutionClient for FillingClient {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        // Initialized → Submitted → Accepted → Filled: the FSM takes each step, so the submit echo
        // leads (the `BatchTestClient` shape).
        accept_submit(&mut self.events, request);
        // ...then the fill, in the order a real venue mapper emits it: `Fill` (the MONEY lane —
        // `Account::apply_fill`, which is what populates `applied_fills` and drives `on_fill`) then
        // `OrderFilled` (the FSM terminal). `crates/bridges/binance/src/family/execution/event_mapper/spot.rs`'s
        // `map_execution_report` produces exactly this pair, in exactly this order.
        let fill = FillEvent {
            trade_id: "t1".into(),
            order_client_id: request.order_client_id,
            venue: request.venue,
            symbol: request.symbol,
            side: request.side,
            last_qty: request.qty, // the WHOLE order — this terminalizes it
            last_price: request.price.unwrap_or(100.0),
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "maker".into(),
            timestamp: request.timestamp,
            mark_price: None,
            position_side: vike_model::events::PositionSide::Both,
        };
        self.events.push_back(Event::Fill(fill.clone()));
        self.events.push_back(Event::OrderFilled(vike_model::events::OrderFilled {
            order_client_id: request.order_client_id,
            fill,
            timestamp: request.timestamp,
        }));
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn poll_events(&mut self) -> Option<Event> {
        self.events.pop_front()
    }
}

/// ⚠ THE WEDGE, at the runtime seam. A quote that FILLS COMPLETELY must reach its strategy as
/// a terminal `OrderEvent` carrying the strategy's OWN id (the one `place` answered) — the only
/// address a strategy can match, since it never sees an order-client-id.
///
/// Before this existed the fill lane delivered `on_fill` and stopped: `OrderEvent::from_event`
/// returns `None` for every fill event, so a full fill produced NO lifecycle event at all, and
/// `Fill` carries neither order identity nor remaining quantity. A maker therefore went on believing
/// its filled quote was resting, re-priced a terminal order client id every tick, and
/// `Engine::modify_order`'s not-modifiable early return swallowed each one silently —
/// measured on the the CI box live mount as a permanent `orders:2` ceiling with `working` at 0.
#[test]
fn a_fully_filled_order_reaches_the_strategy_as_a_terminal_event_with_its_id() {
    let engine = engine_on(Venue::Binance, "BTCUSDT", FillingClient::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut config = test_config(1000.0);
    config.strategy = Some(mount_of(
        Venue::Binance,
        "BTCUSDT",
        "1m",
        Box::new(OrderEventRecorder {
            events: Arc::clone(&events),
            quotes: Arc::<AtomicUsize>::default(),
            cancel_on_later: false,
            label: "bid",
            placed: None,
        }),
    ));
    let handle = spawn_core(engine, config);
    let ticks = handle.tick_sender();
    ticks.quote(binance_quote(1)).unwrap(); // submit "bid" → the client queues ACCEPTED + a FULL fill
    ticks.quote(binance_quote(2)).unwrap(); // a second dispatch folds them (as the reject test does)
    handle.shutdown_and_join();

    let got = events.lock().unwrap().clone();
    let kinds: Vec<_> = got.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![OrderEventKind::Accepted, OrderEventKind::Filled],
        "the accept, then the ORDER's completion — the death `on_fill` cannot express: {got:?}",
    );
    assert!(
        got.iter().all(|e| e.order_strategy_id == vike_model::OrderStrategyId::new(1)),
        "every transition named the strategy's OWN id, the only address it can match: {got:?}",
    );
}

/// Accepts every order at the venue, fills HALF of it and ends the rest `Canceled` in `CancelCause::VolumeCap`, all
/// queued at the submit, the fill first: what a paper book under the backtest's volume cap emits for a capped order
/// (`vike_paper::ExecutionClientPaper::with_volume_limit`).
#[derive(Default)]
struct CappingClient {
    events: VecDeque<Event>,
}
impl ExecutionClient for CappingClient {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        accept_submit(&mut self.events, request);
        let half = request.qty / 2.0;
        self.events.push_back(Event::Fill(FillEvent {
            trade_id: "t1".into(),
            order_client_id: request.order_client_id,
            venue: request.venue,
            symbol: request.symbol,
            side: request.side,
            last_qty: half,
            last_price: request.price.unwrap_or(100.0),
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "maker".into(),
            timestamp: request.timestamp,
            mark_price: None,
            position_side: vike_model::events::PositionSide::Both,
        }));
        self.events.push_back(Event::OrderCanceled(OrderCanceled {
            order_client_id: request.order_client_id,
            timestamp: request.timestamp,
            error: None,
            cause: CancelCause::VolumeCap,
            filled_qty: Some(half),
        }));
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn poll_events(&mut self) -> Option<Event> {
        self.events.pop_front()
    }
}

/// Accepts every order at the venue and fills it in two halves, each its `Fill` and then its lifecycle step
/// (`OrderPartiallyFilled`, then `OrderFilled`), all queued at the submit: one order filled 1 + 1 in one pump.
#[derive(Default)]
struct HalvesClient {
    events: VecDeque<Event>,
}
impl ExecutionClient for HalvesClient {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        request: &OrderRequest,
        _sessions: &std::sync::Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        accept_submit(&mut self.events, request);
        let half = |trade_id: &'static str| FillEvent {
            trade_id: trade_id.into(),
            order_client_id: request.order_client_id,
            venue: request.venue,
            symbol: request.symbol,
            side: request.side,
            last_qty: request.qty / 2.0,
            last_price: request.price.unwrap_or(100.0),
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "maker".into(),
            timestamp: request.timestamp,
            mark_price: None,
            position_side: vike_model::events::PositionSide::Both,
        };
        let (order_client_id, timestamp) = (request.order_client_id, request.timestamp);
        let (first, last) = (half("t1"), half("t2"));
        self.events.push_back(Event::Fill(first.clone()));
        self.events.push_back(Event::OrderPartiallyFilled(
            vike_model::events::OrderPartiallyFilled { order_client_id, fill: first, timestamp },
        ));
        self.events.push_back(Event::Fill(last.clone()));
        self.events.push_back(Event::OrderFilled(vike_model::events::OrderFilled {
            order_client_id,
            fill: last,
            timestamp,
        }));
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &std::sync::Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn poll_events(&mut self) -> Option<Event> {
        self.events.pop_front()
    }
}

/// What a strategy heard, in the order it heard it: a fill, by the order id it names, or an order event.
#[derive(Debug, Clone, Copy, PartialEq)]
enum HeardInOrder {
    Fill(Option<vike_model::OrderStrategyId>),
    Event(OrderEvent),
}

/// Places one limit at its first quote and records every fill and order event it hears, in one list; with
/// `modify_on_fill`, each fill's hook also modifies the order the fill names.
struct FillAndEventRecorder {
    heard: Arc<Mutex<Vec<HeardInOrder>>>,
    placed: bool,
    modify_on_fill: bool,
}
impl Strategy<LiveBroker<'_>> for FillAndEventRecorder {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        if !std::mem::replace(&mut self.placed, true) {
            let limit = OrderPlacement::Limit { price: 100.0 };
            broker.place(SymbolId::OWN, "capped", 1, 1.0, limit, false);
        }
    }
    fn on_fill(&mut self, broker: &mut LiveBroker, fill: &Fill) {
        self.heard.lock().unwrap().push(HeardInOrder::Fill(fill.order_strategy_id));
        if let (true, Some(id)) = (self.modify_on_fill, fill.order_strategy_id) {
            broker.modify(id, None, Some(99.0), None);
        }
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &OrderEvent) {
        self.heard.lock().unwrap().push(HeardInOrder::Event(*event));
    }
}

/// [`FillAndEventRecorder`] mounted alone on a [`CappingClient`], run over two quotes: what it heard, in order.
fn capped_run(modify_on_fill: bool) -> Vec<HeardInOrder> {
    heard_on(CappingClient::default(), modify_on_fill)
}

/// [`FillAndEventRecorder`] mounted alone on `client`, run over two quotes: what it heard, in order.
fn heard_on(
    client: impl ExecutionClient<Sessions = OrderSessions> + Send + 'static,
    modify_on_fill: bool,
) -> Vec<HeardInOrder> {
    let engine = engine_on(Venue::Binance, "BTCUSDT", client);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mut config = test_config(1000.0);
    let strategy =
        FillAndEventRecorder { heard: Arc::clone(&heard), placed: false, modify_on_fill };
    config.strategy = Some(mount_of(Venue::Binance, "BTCUSDT", "1m", Box::new(strategy)));
    let handle = spawn_core(engine, config);
    let ticks = handle.tick_sender();
    ticks.quote(binance_quote(1)).unwrap(); // places the limit: the client queues its accept, the half fill, the cancel
    ticks.quote(binance_quote(2)).unwrap(); // a second dispatch folds them (as the fully-filled test does)
    handle.shutdown_and_join();
    heard.lock().unwrap().clone()
}

/// **A capped fill reaches its strategy under its order's id, then its order's ONE end, the `Canceled`** (decision
/// 0313: a fill of an order reaches `on_fill` before its order's end, on both engines; the simulator's capped order
/// ends `Canceled`, never `Filled`). The book folds the part fill and the volume cap's `Canceled` in one pump; the core
/// holds the end until that pump's fills are delivered (`crates/vike-core/src/runtime/hot/order_events.rs`'s
/// `dispatch_order_events`), and the fill lane hands the fill no `Filled` of its own: it read the order's status after
/// the whole pump, `Canceled`, and took it for its fill's end, so the strategy heard `Filled` and then `Canceled` (B9).
/// The rebalance parity's S3 runs a capped child on a paper book
/// (`crates/vike-simulator/tests/parity/rebalance_live_parity.rs`).
#[test]
fn a_capped_fill_reaches_the_strategy_with_its_id_before_its_orders_canceled() {
    let id = vike_model::OrderStrategyId::new(1);
    let event = |kind| {
        HeardInOrder::Event(OrderEvent { order_strategy_id: id, rebalance_strategy_id: None, kind })
    };
    let canceled = OrderEventKind::Canceled { cause: CancelCause::VolumeCap, error: None };
    assert_eq!(
        capped_run(false),
        [event(OrderEventKind::Accepted), HeardInOrder::Fill(id), event(canceled)],
        "the accept, the capped fill under its order's id, then its order's end",
    );
}

/// **A capped order's last fill reaches its hook with no id naming the order** (B9): its end is held for after the
/// pump's fills, and its id is retired when it is held (`crates/vike-core/src/runtime/cold/order_events.rs`'s
/// `retire_held_ends`), as a fill that ends its order retires it before that fill's hooks. So a modify of it from
/// that `on_fill` is refused `NoSuchOrder`, as the simulator refuses a modify of an order that ended; the order's
/// events are as without the modify.
#[test]
fn a_modify_from_a_capped_orders_last_fill_is_refused_no_such_order() {
    let id = vike_model::OrderStrategyId::new(1);
    let (denied, rest): (Vec<_>, Vec<_>) = capped_run(true).into_iter().partition(|h| {
        matches!(
            h,
            HeardInOrder::Event(OrderEvent { kind: OrderEventKind::ModifyDenied { .. }, .. })
        )
    });
    assert!(
        matches!(
            denied.as_slice(),
            [HeardInOrder::Event(OrderEvent {
                order_strategy_id,
                kind: OrderEventKind::ModifyDenied {
                    denial: vike_model::RefusalOrderDenial::NoSuchOrder,
                    ..
                },
                ..
            })] if *order_strategy_id == id
        ),
        "the modify from the last fill's hook, refused: no id names the order: {denied:?}",
    );
    assert_eq!(rest, capped_run(false), "and the order's events are as without it");
}

/// **An order filled 1 + 1 in one pump ends ONCE, after its last fill** (B9-2): both fills reach `on_fill` under the
/// order's id, then its one `Filled`. Each fill used to read the order's status after the whole pump, `Filled`, so the
/// strategy heard its order end after the first fill, and again after the second. The simulator hears each order's
/// end once (`crates/vike-simulator/src/engine/delivery.rs`'s `deliver_order_ends`).
#[test]
fn an_order_filled_in_two_fills_of_one_pump_ends_once_after_its_last() {
    let id = vike_model::OrderStrategyId::new(1);
    let event = |kind| {
        HeardInOrder::Event(OrderEvent { order_strategy_id: id, rebalance_strategy_id: None, kind })
    };
    assert_eq!(
        heard_on(HalvesClient::default(), false),
        [
            event(OrderEventKind::Accepted),
            HeardInOrder::Fill(id),
            HeardInOrder::Fill(id),
            event(OrderEventKind::Filled)
        ],
        "the accept, both fills under the order's id, then its one end",
    );
}

/// Records on_order_event per mount, tagging each event with the mount that received it, so a test
/// can prove an event for an order owned by one mount NEVER reaches the other. With `burn`, it refuses one order of
/// its own first (`OrderBroker::deny`), so its placed order is its id 2 where the other mount's is its id 1: the two
/// accepts differ by the only id a strategy hears (plan D's B3).
struct TaggedOrderEventRecorder {
    label: &'static str,
    events: Arc<Mutex<Vec<(&'static str, OrderEvent)>>>,
    submitted: Arc<AtomicBool>,
    order_label: &'static str,
    burn: bool,
}
impl Strategy<LiveBroker<'_>> for TaggedOrderEventRecorder {
    fn on_tick_quote(&mut self, broker: &mut LiveBroker, _q: &TickQuote) {
        if !self.submitted.swap(true, Ordering::Relaxed) {
            if self.burn {
                broker.deny(
                    SymbolId::OWN,
                    self.order_label,
                    1.0,
                    vike_model::RefusalOrderDenial::StrategyRefused.error_code(),
                );
            }
            let limit = OrderPlacement::Limit { price: 100.0 };
            broker.place(SymbolId::OWN, self.order_label, 1, 1.0, limit, false);
        }
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &OrderEvent) {
        self.events.lock().unwrap().push((self.label, *event));
    }
}

/// Multi-mount isolation: two mounts (BTCUSDT + ETHUSDT over ONE engine via extra_symbols /
/// extra_mounts) each submit their own order; the ACCEPT for each routes to the mount that OWNS that
/// order's (venue, symbol) and to NO other — the same routing key on_fill uses.
#[test]
fn order_event_routes_to_the_owning_mount_only() {
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Binance, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        BatchTestClient::default(),
        Venue::Binance,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_extra_symbols(vec!["ETHUSDT".into()]);

    let events = Arc::new(Mutex::new(Vec::new()));
    let mount = |label, symbol: &str, order_label, burn| {
        mount_of(
            Venue::Binance,
            symbol,
            "1m",
            Box::new(TaggedOrderEventRecorder {
                label,
                events: Arc::clone(&events),
                submitted: Arc::<AtomicBool>::default(),
                order_label,
                burn,
            }),
        )
    };
    let mut config = test_config(1.0);
    config.strategy = Some(mount("btc", "BTCUSDT", "b", false));
    config.extra_mounts = vec![mount("eth", "ETHUSDT", "e", true)];
    let handle = spawn_core(engine, config);
    let cell = handle.snapshot_cell();
    let ticks = handle.tick_sender();

    let quote = |symbol: &str, ts: i64| QuoteUpdate {
        venue: vike_model::Venue::Binance,
        symbol: symbol.into(),
        quote: TickQuote {
            timestamp: ts,
            local_timestamp: 0,
            bid: 100.0,
            ask: 100.2,
            bid_size: 1.0,
            ask_size: 1.0,
            symbol: Default::default(),
        },
        lane: vike_execution::TickLaneNo::NONE,
    };
    ticks.quote(quote("BTCUSDT", 1)).unwrap(); // btc mount submits its id 1 → Accepted
    ticks.quote(quote("ETHUSDT", 2)).unwrap(); // eth mount refuses its id 1, submits its id 2 → Accepted
    handle.shutdown_and_join();

    let snap = cell.load();
    let order_client_id_of = |symbol: &str| {
        snap.order_sessions
            .render(snap.orders.iter().find(|o| o.symbol == symbol).unwrap().order_client_id)
    };
    let (btc_order_client_id, eth_order_client_id) =
        (order_client_id_of("BTCUSDT"), order_client_id_of("ETHUSDT"));
    assert_ne!(btc_order_client_id, eth_order_client_id, "distinct orders, one per symbol");

    let got = events.lock().unwrap().clone();
    // each mount heard EXACTLY its own order's accept — and never the other's. Each mount mints its
    // ids from 1 and the eth mount burned its 1 on a refusal, so the btc order is id 1 and the eth one id 2:
    // the id the event names tells them apart.
    let accepted = |label: &str| -> Vec<OrderEvent> {
        got.iter()
            .filter(|(l, e)| *l == label && e.kind == OrderEventKind::Accepted)
            .map(|(_, e)| *e)
            .collect()
    };
    let accept = |id| OrderEvent {
        order_strategy_id: vike_model::OrderStrategyId::new(id),
        rebalance_strategy_id: None,
        kind: OrderEventKind::Accepted,
    };
    assert_eq!(
        accepted("btc"),
        vec![accept(1)],
        "the BTC mount heard only its own order's accept: {got:?}",
    );
    assert_eq!(
        accepted("eth"),
        vec![accept(2)],
        "the ETH mount heard only its own order's accept: {got:?}",
    );
}
