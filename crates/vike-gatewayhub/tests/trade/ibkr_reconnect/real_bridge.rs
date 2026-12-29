//! The REAL IBKR bridge's exec loop, over its no-gateway transport double, under the gatewayhub's session.

use vike_ibkr::run_execution_for_test;
use vike_ibkr::testing::{FAKE_CLIENT_ID, IbkrTransportFake, ScriptedInbound, SnapshotMode};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

use super::*;

/// A lane that starts the real bridge loop, one scripted transport per generation of the adapter.
struct BridgeLane {
    inner: TradeLaneScript,
    /// Builds generation `n`'s transport (1-based).
    script: Box<dyn Fn(usize) -> IbkrTransportFake + Send + Sync>,
    made: Mutex<Vec<IbkrTransportFake>>,
    /// Build the client the way production does (`vike_ibkr::client_for_test_with_handover`: the bridge holds its learning's
    /// executions replay for its host's first `adopt_restored`) instead of the bare actor.
    real_client: bool,
}

impl BridgeLane {
    fn transport(&self, generation: usize) -> IbkrTransportFake {
        self.made.lock().unwrap_or_else(PoisonError::into_inner)[generation - 1].clone()
    }
}

impl TradeLane for BridgeLane {
    fn venues(&self) -> Vec<vike_model::Venue> {
        self.inner.venues()
    }
    fn account_tier(&self, account: AccountRef) -> Result<AccountTier, ArmingBlock> {
        self.inner.account_tier(account)
    }
    fn arming_table(&self) -> ArmingTableWire {
        self.inner.arming_table()
    }
    fn preflight(&self, venues: &[vike_model::Venue], step: PreflightStep) -> PreflightAnswer {
        self.inner.preflight(venues, step)
    }
    fn start_adapter(
        &self,
        _account: AccountRef,
        tier: AccountTier,
        _start: &AdapterStart,
        events: EventSender,
        _trigger: Option<Sender<()>>,
    ) -> Result<StartedAdapter, AdapterRefusal> {
        let n = self.made.lock().unwrap_or_else(PoisonError::into_inner).len() + 1;
        let fake = (self.script)(n);
        self.made.lock().unwrap_or_else(PoisonError::into_inner).push(fake.clone());
        let client: Box<dyn vike_execution::ExecutionClient<Sessions = OrderSessions> + Send> =
            if self.real_client {
                let (client, awaiting_handover) =
                    vike_ibkr::client_for_test_with_handover(events, Box::new(fake.clone()));
                // The PRODUCTION ordering, with no pause: the start returns only once the bridge has done all
                // it can do ahead of its host. With the replay held for the handover that is: parked on it. A
                // bridge that did not hold it has asked for the replay and folded it by now, which is exactly
                // how the symbol teach arrived AFTER the replay on a 23:45 rebuild.
                assert!(
                    wait_until(WAIT, || {
                        awaiting_handover()
                            || (*fake.execution_requests().lock().unwrap() > 0
                                && fake.undelivered() == 0)
                    }),
                    "the bridge neither parked its replay nor ran it"
                );
                Box::new(client)
            } else {
                Box::new(run_execution_for_test(events, Box::new(fake)))
            };
        Ok(StartedAdapter {
            bound_tier: tier,
            grid: None,
            contract_value: None,
            margin_mode: None,
            leg_grids: Vec::new(),
            client,
            reconcile: None,
        })
    }
    fn record_identity(
        &self,
        account: AccountRef,
        tier: AccountTier,
        bound_tier: AccountTier,
        recon: Option<&dyn ReconcileClient>,
    ) -> Result<(), String> {
        self.inner.record_identity(account, tier, bound_tier, recon)
    }
    fn resolves_by_order_client_id(&self, venue: Venue) -> bool {
        self.inner.resolves_by_order_client_id(venue)
    }
    fn link_watch(
        &self,
        account: AccountRef,
        tier: AccountTier,
        start: &AdapterStart,
    ) -> Option<Arc<dyn VenueLinkWatchSource>> {
        self.inner.link_watch(account, tier, start)
    }
    fn reconcile_degraded(&self, venue: Venue) -> Option<String> {
        self.inner.reconcile_degraded(venue)
    }
    /// The bridge's test doors read and render their keys in this table, so the hub must read them in it too.
    fn order_sessions(&self) -> Arc<OrderSessions> {
        vike_ibkr::testing::order_sessions()
    }
}

/// An order on `AAPL`, the user name of the bridge's test rows (`vike_ibkr::testing::operator_rows`, decision
/// 0290), which the bridge's test clients hold.
fn aapl(order_client_id: &str) -> OrderRequest {
    OrderRequest { symbol: "AAPL".into(), ..order(order_client_id) }
}

/// What generation 1 does: the connect seed, and an accepted order for whatever is placed.
fn first_generation(order_client_id: &'static str) -> IbkrTransportFake {
    let mut fake = IbkrTransportFake::new().with_socket_identity();
    fake.script_socket_connect(101);
    fake.on_place_order(move |order_id| {
        vec![ScriptedInbound::OrderStatus {
            order_id,
            order_ref: order_client_id.into(),
            status: "Submitted".into(),
        }]
    });
    fake
}

struct Rig {
    gw: Arc<FakeGateway>,
    lane: Arc<BridgeLane>,
    hub: SocketlessHub,
    first: TradeLeaseOpenAcceptance,
}

/// A session over the real bridge, with `c-rest` placed and accepted by generation 1.
fn rig(second_generation: impl Fn() -> IbkrTransportFake + Send + Sync + 'static) -> Rig {
    rig_with("AAPL", false, second_generation)
}

/// [`rig`] with `c-rest` on `symbol`, and the client built the way production builds it when `real_client`.
fn rig_with(
    symbol: &'static str,
    real_client: bool,
    second_generation: impl Fn() -> IbkrTransportFake + Send + Sync + 'static,
) -> Rig {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let scripted = TradeLaneScript::new(&["ibkr"]).with_link_watch("ibkr", watch(&gw, &rows));
    let lane = Arc::new(BridgeLane {
        inner: scripted,
        script: Box::new(
            move |n| {
                if n == 1 { first_generation("c-rest") } else { second_generation() }
            },
        ),
        made: Mutex::new(Vec::new()),
        real_client,
    });
    let hub = SocketlessHub(AccountSessions::new(
        Arc::clone(&lane) as Arc<dyn TradeLane>,
        hub_config(),
        Arc::new(Budget::new()),
    ));
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    assert_eq!(
        first.lease.handle(TradeUp::Submit {
            command_sequence: 1,
            order: OrderRequest { symbol: symbol.into(), qty: 10.0, ..order("c-rest") },
        }),
        TradeLeaseHoldFlow::Continue
    );
    let g1 = lane.transport(1);
    assert!(wait_until(WAIT, || !g1.place_calls().lock().unwrap().is_empty()));
    Rig { gw, lane, hub, first }
}

/// Lose the gateway, bring it back, and open the second lease on the rebuilt session; returns it
/// with its connection thread.
fn rebuilt(rig: &Rig) -> (TradeLeaseOpenAcceptance, Conn) {
    rebuilt_keeping(rig, &mut Vec::new())
}

/// [`rebuilt`], keeping the frames the restored lease leads with (the carried events of the rebuilt bridge
/// among them) in `kept`.
fn rebuilt_keeping(rig: &Rig, kept: &mut Vec<TradeDown>) -> (TradeLeaseOpenAcceptance, Conn) {
    let conn = connection(Arc::clone(&rig.first.lease));
    rig.gw.close();
    assert!(wait_until(WAIT, || !adapter_up(&rig.hub)), "the loss is seen");
    assert!(wait_until(WAIT, || conn.ended()), "the lease ends at the loss");
    rig.gw.reopen();
    assert!(
        wait_until(WAIT, || {
            rig.lane.made.lock().unwrap_or_else(PoisonError::into_inner).len() == 2
                && adapter_up(&rig.hub)
        }),
        "the adapter is rebuilt"
    );
    let second = open(
        &rig.hub,
        "tradehub-1",
        Some(EventRingCursor {
            gateway_epoch: rig.first.reply.gateway_epoch,
            sequence: 1,
            timestamp_ms: 0,
        }),
    );
    assert!(matches!(start_keeping(&second.lease, 8, kept), AdapterReply::Running { .. }));
    let connection2 = connection(Arc::clone(&second.lease));
    (second, connection2)
}

/// `start`, skipping the frames a restored lease leads with (the gap, the owed reconcile, the carried
/// events of the rebuilt bridge).
fn start_keeping(lease: &Arc<TradeLeaseHold>, rid: u64, kept: &mut Vec<TradeDown>) -> AdapterReply {
    let mut s = start_args();
    s.rid = rid;
    s.route_key = vike_execution::testing::account_key("ibkr");
    assert_eq!(lease.handle(TradeUp::AdapterStart(s)), TradeLeaseHoldFlow::Continue);
    for _ in 0..10 {
        match expect_frame(lease) {
            TradeDown::AdapterReply { reply, .. } => return *reply,
            other => kept.push(other),
        }
    }
    panic!("no AdapterReply");
}

fn cancel(lease: &Arc<TradeLeaseHold>, cseq: u64, order_client_id: &str) {
    assert_eq!(
        lease.handle(TradeUp::Cancel {
            command_sequence: cseq,
            order_client_id: key(order_client_id),
            intent: vike_model::OrderCancelIntent::RiskOff,
        }),
        TradeLeaseHoldFlow::Continue
    );
}

/// **The release, end to end.** Generation 2 lists the order generation 1 placed. The rebuilt bridge
/// rebinds it, announces the connection learned, and the daemon lifts the hold: the cancel of the order
/// reaches the transport under IB's own id, and a new order is placed.
#[test]
fn a_rebuilt_bridge_that_learned_the_order_releases_the_hold_and_can_cancel_it() {
    let rig = rig(|| {
        let mut fake = IbkrTransportFake::new().with_socket_identity();
        fake.script_socket_connect(102);
        fake.on_request_open_orders(|| vec![ScriptedInbound::venue_order(101, "c-rest", 10.0)]);
        fake
    });
    let (second, connection2) = rebuilt(&rig);
    let g2 = rig.lane.transport(2);
    let cancels = g2.cancel_calls();

    // The bridge's rebinding is what the first lease sees first (the carried events).
    // The cancel works once the hold is released: try until it reaches the transport.
    let mut n = 0u64;
    assert!(
        wait_until(WAIT, || {
            n += 1;
            cancel(&second.lease, n, "c-rest");
            std::thread::sleep(Duration::from_millis(40));
            !cancels.lock().unwrap().is_empty()
        }),
        "the cancel of the learned order reaches the transport"
    );
    // The loop above may send its cancel more than once before the first one lands (each retry that
    // finds the hold lifted reaches the transport too), so every cancel that arrived is checked, not
    // their count. The copy is taken first: a panic while holding the lock would poison it for the
    // bridge's exec thread.
    let arrived = cancels.lock().unwrap().clone();
    assert!(arrived.iter().all(|&id| id == 101), "under IB's own order id: {arrived:?}");
    assert_eq!(
        second.lease.handle(TradeUp::Submit { command_sequence: 500, order: aapl("c-new") }),
        TradeLeaseHoldFlow::Continue
    );
    let places = g2.place_calls();
    assert!(wait_until(WAIT, || !places.lock().unwrap().is_empty()), "a new order is placed");
    assert_eq!(places.lock().unwrap().as_slice(), &[102], "above the learned order's id");
    drop(connection2);
}

/// **The fallback.** Generation 2's open-order request FAILS, so the bridge never announces: the
/// hold stays, a cancel and a submit are refused with the words, and nothing reaches the transport.
#[test]
fn a_rebuilt_bridge_that_failed_to_learn_keeps_the_session_held() {
    let rig = rig(|| {
        let mut fake = IbkrTransportFake::new().with_socket_identity();
        fake.script_socket_connect(102);
        fake.open_orders_end(SnapshotMode::Failed);
        fake
    });
    let (second, connection2) = rebuilt(&rig);
    let g2 = rig.lane.transport(2);
    std::thread::sleep(Duration::from_millis(700)); // long past any announcement
    cancel(&second.lease, 1, "c-rest");
    assert_eq!(
        second.lease.handle(TradeUp::Submit { command_sequence: 2, order: aapl("c-new") }),
        TradeLeaseHoldFlow::Continue
    );
    assert!(connection2.wait_reason("not manageable"));
    assert!(wait_until(WAIT, || {
        let frames = connection2.frames.lock().unwrap_or_else(PoisonError::into_inner).clone();
        reasons(&frames).len() >= 2
    }));
    let frames = connection2.frames.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert!(
        reasons(&frames).iter().all(|r| r.contains("not manageable")),
        "both are refused by the HOLD, not by the bridge: {:?}",
        reasons(&frames)
    );
    assert!(g2.cancel_calls().lock().unwrap().is_empty(), "no cancel was sent");
    assert!(g2.place_calls().lock().unwrap().is_empty(), "no order was sent");
}

/// An order client id the venue no longer lists FINISHED while the connection was down. The bridge learned the
/// venue (nothing is listed), so the hold lifts; a cancel of the unlisted order client id is refused by the bridge
/// with its own words (nothing is sent), and a new order is placed.
#[test]
fn an_order_the_rebuilt_bridge_does_not_find_is_finished_and_the_session_is_released() {
    let rig = rig(|| {
        let mut fake = IbkrTransportFake::new().with_socket_identity();
        fake.script_socket_connect(102);
        fake
    });
    let (second, _connection2) = rebuilt(&rig);
    let g2 = rig.lane.transport(2);
    let places = g2.place_calls();
    let mut n = 0u64;
    assert!(wait_until(WAIT, || {
        n += 1;
        let _ = second.lease.handle(TradeUp::Submit {
            command_sequence: 100 + n,
            order: aapl(&format!("c-new-{n}")),
        });
        std::thread::sleep(Duration::from_millis(40));
        !places.lock().unwrap().is_empty()
    }));
    // The submits above were answered with the HOLD's words until it lifted (under load, several), and
    // those words may still be in flight to the connection. Frames reach it in the order the daemon stamped
    // them, so everything the hold said before the cancel precedes the bridge's answer to the cancel: only
    // what is said FROM that answer on can show the hold is back.
    cancel(&second.lease, 900, "c-rest");
    // The bridge's OWN refusal (not the hold's, which is lifted): the order is not known to this connection.
    assert!(
        _connection2.wait_reason("no venue order is known for this order client id"),
        "the bridge refuses the cancel of an unlisted order client id with its own words"
    );
    let frames = _connection2.frames.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let words = reasons(&frames);
    let answer = words
        .iter()
        .position(|r| r.contains("no venue order is known for this order client id"))
        .expect("the bridge's refusal was just read");
    assert!(
        !words[answer..].iter().any(|r| r.contains("not manageable")),
        "and the hold is gone: {:?}",
        &words[answer..]
    );
    assert!(g2.cancel_calls().lock().unwrap().is_empty(), "nothing to cancel: it is not listed");
}

/// **R1, the blind decoder, end to end.** The rebuilt bridge's open-order rows are all tagged and none is
/// attributed to this client (a decoder that left the client id empty looks exactly like that). The
/// bridge does NOT announce it learned, so the hold STAYS.
#[test]
fn a_rebuilt_bridge_whose_decoder_attributes_nothing_to_us_keeps_the_session_held() {
    let rig = rig(|| {
        let mut fake = IbkrTransportFake::new().with_socket_identity();
        fake.script_socket_connect(102);
        fake.on_request_open_orders(|| {
            vec![ScriptedInbound::VenueOrder {
                order_id: 101,
                order_ref: "c-rest".into(),
                client_id: 0, // the decoder did not fill it
                account: String::new(),
                total_qty: 10.0,
                status: "Submitted".into(),
                filled_qty: 0.0,
            }]
        });
        fake
    });
    let (second, connection2) = rebuilt(&rig);
    let g2 = rig.lane.transport(2);
    std::thread::sleep(Duration::from_millis(700));
    cancel(&second.lease, 1, "c-rest");
    assert!(connection2.wait_reason("not manageable"), "held: the bridge never said it learned");
    assert!(g2.cancel_calls().lock().unwrap().is_empty());
}

// ---- W14f, finding 1: the symbol teach must reach the rebuilt bridge BEFORE the replay ----

/// An engine that mounts `mounted` and holds `c-rest` (a buy of 10 on `mounted`), the way the tradehub's
/// does, with nothing behind it: only its account is looked at.
struct NullClient;

impl vike_execution::ExecutionClient for NullClient {
    type Sessions = OrderSessions;

    fn submit(
        &mut self,
        _request: &OrderRequest,
        _sessions: &Arc<OrderSessions>,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn cancel(
        &mut self,
        _key: vike_model::orders::client_id::OrderIdKey,
        _sessions: &Arc<OrderSessions>,
        _intent: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
}

/// The position the REAL engine reads after the venue session was rebuilt over `c-rest` (placed on `mounted`
/// by generation 1, 4 of its 10 filled while the gateway was down) and the rebuilt bridge replayed the day's
/// executions, the venue echoing `echoed` as the instrument. Everything the first lease received after the
/// rebuild, the carried events included, is folded into the engine in order.
///
/// The ORDERING is production's and nothing is paused: the lane returns the client only once the bridge has
/// run all it can run ahead of its host (`BridgeLane::start_adapter`), and the teach, if any, is the
/// session's own (`start_adapter_locked`).
fn position_after_the_rebuild(mounted: &'static str, echoed: &'static str) -> f64 {
    use vike_execution::{Account, BalanceMode, Engine, EventBusOutbox, EventHandler};
    use vike_model::RiskLimits;
    use vike_model::events::PositionSide;
    use vike_risk::RiskGate;

    let rig = rig_with(mounted, true, move || {
        let mut fake = IbkrTransportFake::new().with_socket_identity();
        fake.script_socket_connect(102);
        fake.on_request_open_orders(|| vec![ScriptedInbound::venue_order(101, "c-rest", 10.0)]);
        fake.on_request_executions(move || {
            vec![
                ScriptedInbound::ExecutionOf {
                    order_id: 101,
                    order_ref: "c-rest".into(),
                    exec_id: "e1".into(),
                    symbol: echoed.into(),
                    shares: 4.0,
                    price: 190.0,
                    client_id: FAKE_CLIENT_ID,
                },
                ScriptedInbound::Commission { exec_id: "e1".into(), commission: 1.0 },
            ]
        });
        fake
    });
    let mut kept = Vec::new();
    let (_second, connection2) = rebuilt_keeping(&rig, &mut kept);
    let filled = |frames: &[TradeDown]| {
        frames.iter().any(|f| {
            matches!(f, TradeDown::Event { event: Event::OrderPartiallyFilled(p), .. }
                if p.order_client_id == key("c-rest"))
        })
    };
    assert!(
        wait_until(WAIT, || {
            filled(&kept)
                || filled(&connection2.frames.lock().unwrap_or_else(PoisonError::into_inner))
        }),
        "the rebuilt bridge's replay of the fill reaches the first lease"
    );
    let mut frames = kept;
    frames
        .extend(connection2.frames.lock().unwrap_or_else(PoisonError::into_inner).iter().cloned());

    let mut engine = Engine::new(
        Account::new(1.0, Venue::Ibkr, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        NullClient,
        Venue::Ibkr,
        mounted,
    );
    let mut outbox = EventBusOutbox::default();
    let placed = OrderRequest { symbol: mounted.into(), qty: 10.0, ..order("c-rest") };
    engine.submit_order(&placed, 1, &mut outbox);
    for frame in &frames {
        if let TradeDown::Event { event, .. } = frame {
            engine.on_event(event, &mut outbox);
        }
    }
    engine.position_size(PositionSide::Both)
}

/// **Finding 1, a stock.** IB echoes the execution on the exchange it ran on (measured overnight: `AAPL.IBEOS.USD`;
/// this fixture spells another exchange, `AAPL.NASDAQ.USD`), the order and the engine are the user name `AAPL`
/// (decision 0290). The rebuilt bridge replays the fill BEFORE any client reteach could arrive
/// (the tradehub's own `adopt_restored` comes seconds later); the gatewayhub's handover teaches the symbol it
/// sent the order under first, so the fill is booked. Without it the engine dropped it in silence for good.
#[test]
fn a_stock_fill_the_rebuilt_bridge_replays_is_booked_under_the_symbol_the_gatewayhub_taught() {
    assert!((position_after_the_rebuild("AAPL", "AAPL.NASDAQ.USD") - 4.0).abs() < 1e-9);
}

/// **Finding 1, forex.** The order is the user name `EURUSD`; the exec contract reconstructs `EUR.IDEALPRO.USD`.
#[test]
fn a_forex_fill_the_rebuilt_bridge_replays_is_booked_under_the_symbol_the_gatewayhub_taught() {
    assert!((position_after_the_rebuild("EURUSD", "EUR.IDEALPRO.USD") - 4.0).abs() < 1e-9);
}

/// The control: an echo of the very contract the order went out on (`AAPL.SMART.USD`) is booked too.
#[test]
fn a_fill_replayed_under_the_same_symbol_is_booked_too() {
    assert!((position_after_the_rebuild("AAPL", "AAPL.SMART.USD") - 4.0).abs() < 1e-9);
}

/// **The recovered arm, end to end: the seam the three tests above do not reach.** They script an OPEN rebound
/// order (`venue_order(101, "c-rest")`), which resolves by its number and never takes the recovered path. Here the
/// venue lists NO open order and replays the executions of two orders that FINISHED during the outage:
/// `c-rest`, which the daemon sent (its ledger teaches the bridge the symbol before the replay), and `c-other`, which
/// only the tradehub knew (the ledger never held it). IB echoes `c-rest` under the overnight venue and `c-other`
/// under the very symbol the engine mounts, the one spelling an echo-stamped fill would have been BOOKED under. The
/// ledger's order books under the taught symbol; the other's replay is dropped in the bridge (a bridge that
/// recovered it would put 11 in the position, not 4) and no event about it reaches the lease.
#[test]
fn a_finished_orders_replay_books_the_ledgers_order_client_id_and_drops_one_the_daemon_never_sent()
{
    use vike_execution::{Account, BalanceMode, Engine, EventBusOutbox, EventHandler};
    use vike_model::RiskLimits;
    use vike_model::events::PositionSide;
    use vike_risk::RiskGate;

    let rig = rig_with("AAPL", true, || {
        let mut fake = IbkrTransportFake::new().with_socket_identity();
        fake.script_socket_connect(102);
        fake.on_request_executions(|| {
            let mut rows = Vec::new();
            // The untaught order FIRST: once the taught one's partial has reached the lease, it was folded.
            for (order_id, order_client_id, exec_id, echoed, shares) in [
                (900, "c-other", "e-other", "AAPL", 7.0),
                (101, "c-rest", "e-rest", "AAPL.IBEOS.USD", 4.0),
            ] {
                rows.push(ScriptedInbound::ExecutionOf {
                    order_id,
                    order_ref: order_client_id.into(),
                    exec_id: exec_id.into(),
                    symbol: echoed.into(),
                    shares,
                    price: 190.0,
                    client_id: FAKE_CLIENT_ID,
                });
                rows.push(ScriptedInbound::Commission { exec_id: exec_id.into(), commission: 1.0 });
            }
            rows
        });
        fake
    });
    let mut kept = Vec::new();
    let (_second, connection2) = rebuilt_keeping(&rig, &mut kept);
    let filled = |frames: &[TradeDown], order_client_id: &str| {
        frames.iter().any(|f| {
            matches!(f, TradeDown::Event { event: Event::OrderPartiallyFilled(p), .. }
                if p.order_client_id == key(order_client_id))
        })
    };
    assert!(
        wait_until(WAIT, || {
            filled(&kept, "c-rest")
                || filled(
                    &connection2.frames.lock().unwrap_or_else(PoisonError::into_inner),
                    "c-rest",
                )
        }),
        "the rebuilt bridge's replay of the ledger's order reaches the first lease"
    );
    let mut frames = kept;
    frames
        .extend(connection2.frames.lock().unwrap_or_else(PoisonError::into_inner).iter().cloned());
    assert!(
        !frames.iter().any(|f| matches!(
            f,
            TradeDown::Event { event: Event::Fill(x), .. } if x.order_client_id == key("c-other")
        )) && !filled(&frames, "c-other"),
        "nothing about the order the daemon never sent leaves the bridge: {frames:?}"
    );

    let mut engine = Engine::new(
        Account::new(1.0, Venue::Ibkr, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        NullClient,
        Venue::Ibkr,
        "AAPL",
    );
    let mut outbox = EventBusOutbox::default();
    for order_client_id in ["c-rest", "c-other"] {
        let placed = OrderRequest { symbol: "AAPL".into(), qty: 10.0, ..order(order_client_id) };
        engine.submit_order(&placed, 1, &mut outbox);
    }
    for frame in &frames {
        if let TradeDown::Event { event, .. } = frame {
            engine.on_event(event, &mut outbox);
        }
    }
    assert!(
        (engine.position_size(PositionSide::Both) - 4.0).abs() < 1e-9,
        "only the ledger's order is booked"
    );
}

// ---- W14f, finding 2: a bridge that never learns the venue is a state, not a journal line ----

/// A first start whose bridge cannot learn (the open-order request fails every time): the adapter looks up,
/// but within the learning budget the session is HELD with words that say what failed and what to do, and
/// every order verb is answered with them. (It used to be a session that looked Live with an `error!` in the
/// journal and nothing else.)
#[test]
fn a_bridge_that_never_learns_the_venue_holds_its_session_with_words() {
    let gw = FakeGateway::start();
    let rows = Rows::new(Ok(AccountTier::Demo));
    let scripted = TradeLaneScript::new(&["ibkr"]).with_link_watch("ibkr", watch(&gw, &rows));
    let lane = Arc::new(BridgeLane {
        inner: scripted,
        script: Box::new(|_| {
            let mut fake = IbkrTransportFake::new().with_socket_identity();
            fake.script_socket_connect(101);
            fake.open_orders_end(SnapshotMode::Failed);
            fake
        }),
        made: Mutex::new(Vec::new()),
        real_client: false,
    });
    let hub = SocketlessHub(AccountSessions::new(
        Arc::clone(&lane) as Arc<dyn TradeLane>,
        hub_config(),
        Arc::new(Budget::new()),
    ));
    hub.set_learning_budget(Duration::from_millis(400));
    let first = open(&hub, "tradehub-1", None);
    assert!(matches!(start(&first.lease, 7), AdapterReply::Running { .. }));
    let conn = connection(Arc::clone(&first.lease));
    // The BARE actor learns only when it folds the connect seed's `Connected` (a few loop turns after its
    // thread starts, longer under load), and until then a submit is placed. Production never submits
    // that early: the real client is handed over only after the bridge parked its replay or ran it
    // (`BridgeLane::start_adapter`, `real_client`). So the test waits for the learning to have BEGUN, which
    // is the moment the open orders are asked for.
    assert!(
        wait_until(WAIT, || {
            lane.made.lock().unwrap_or_else(PoisonError::into_inner).len() == 1
                && *lane.transport(1).open_order_requests().lock().unwrap() > 0
        }),
        "the bridge began learning the venue (asked for the open orders)"
    );
    // The handover released the bridge, whose first learning fails: a bridge that cannot learn refuses a
    // submit with its own words, then, past the budget, the session does with the hold's.
    let mut n = 0u64;
    assert!(
        wait_until(WAIT, || {
            n += 1;
            let _ = first.lease.handle(TradeUp::Submit {
                command_sequence: n,
                order: aapl(&format!("c-try-{n}")),
            });
            std::thread::sleep(Duration::from_millis(50));
            let frames = conn.frames.lock().unwrap_or_else(PoisonError::into_inner).clone();
            reasons(&frames).iter().any(|r| r.contains("has not reported that it learned"))
        }),
        "the session is held with the learning watch's words"
    );
    let frames = conn.frames.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let words = reasons(&frames);
    let held = words.iter().find(|r| r.contains("has not reported that it learned")).unwrap();
    assert!(held.contains("restart the gatewayhub") && held.contains("NOT sent"), "{held}");
    assert!(!held.contains('\n') && !held.contains("  "), "one plain line: {held:?}");
    assert!(
        words.iter().any(|r| r.contains("has not learned the orders this client already has")),
        "and before the budget the bridge refused with its own words: {words:?}"
    );
    assert!(lane.transport(1).place_calls().lock().unwrap().is_empty(), "nothing was placed");
}
