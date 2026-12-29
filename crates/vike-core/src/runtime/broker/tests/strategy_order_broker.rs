//! A MOUNTED STRATEGY ON THE PORTABLE ORDER SEAM (`vike_model::OrderBroker` on `LiveBroker`, decision
//! 0269's first wave). White-box, driven the way the runtime drives a strategy
//! (`drive_strategy_feed_status` -> the hook -> `drain_broker` -> `apply_strategy_intent`), then the
//! venue's answer folded and delivered (`dispatch_applied_fills`).
//!
//! What each test pins:
//!
//! * each verb buffers into the queue its inherent twin fills, under the id it mints and returns (decision
//!   0313): an order in the ORDER lane on the mount's own symbol (no symbol, `Gtc`, the kind's prices), a group
//!   with one id per leg, a modify and a cancel by id; the average-price read is `0.0` flat;
//! * the drain files an order, and every leg of a group, under its id against the order client id it mints;
//! * a FILL of an order names its id on `on_fill`, a partial fill and the completing one alike, and the
//!   completion's `Filled` lifecycle names it too as the id is retired, a label or none;
//! * a TRAILING leg of a group (decision 0269's W3c) is lowered with its trail and its links: in an OCO it
//!   is sent at once and its sibling's fill cancels it, in an OTO the core holds it until its entry fills.

use std::sync::{Arc, Mutex};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use super::*;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_model::events::{
    FillEvent, OrderAccepted, OrderFilled, OrderPartiallyFilled, OrderSubmitted, PositionSide,
    TradeId,
};
use vike_model::{
    ContingencyType, Fill, OrderBroker, OrderEvent, OrderEventKind, OrderListLeg, OrderPeg,
    OrderPegAnchor, OrderPlacement, OrderStrategyId, OrderType, TimeInForce,
};

use crate::runtime::test_support::core_of;
use vike_model::SymbolId;

type Core = CoreThread<RecordingClient<OrderSessions>>;
type Heard = Arc<Mutex<(Vec<Fill>, Vec<OrderEvent>)>>;
/// What the strategy does on its first feed-status call.
type Calls = fn(&mut LiveBroker);

const VENUE: Venue = Venue::Deribit;
const SYM: &str = "X";
const PEG: OrderPeg = OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.0 };

/// An empty-buffer, flat `LiveBroker`.
fn flat() -> LiveBrokerState {
    LiveBrokerState {
        data_delay: None,
        inputs: None,
        closed_trades: None,
        position: 0.0,
        average_price: 0.0,
        price: 100.0,
        equity: 10_000.0,
        bars: BarHistory::default(),
        index: 0,
        now: 0,
        bar_ms: 0,
        slot: 0,
        contract_value: vike_model::ContractValue::default(),
        quote_rate: 1.0,
        lot_size: 0.0,
        tick_size: 0.0,
        min_qty: 0.0,
        min_notional: 0.0,
        submissions: Default::default(),
        modifications: Default::default(),
        cancels: Default::default(),
        positions: Vec::new(),
        prices: Vec::new(),
        bar_views: Vec::new(),
        leg_values: None,
        brackets: Default::default(),
        order_lists: Default::default(),
        combos: Default::default(),
        order_emulation_arms: Default::default(),
        mass_cancel: Default::default(),
        forecasts: Default::default(),
        buffered: false,
        buffered_past_submissions: false,
        in_bar_facts: false,
        rests_reduce_only_while_flat: false,
        trading_status: Default::default(),
        max_leverage: None,
        initial_margin_requirement: None,
        ids: vike_model::OrderStrategyIds::default(),
        universe: None,
    }
}

/// The id `n`: the n-th order a mount places (decision 0313).
fn sid(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("an id is above zero")
}

/// An unlinked `gtc` leg selling 1, plain.
fn leg(order_type: OrderType, price: Option<f64>, trigger_price: Option<f64>) -> OrderListLeg {
    OrderListLeg {
        side: -1,
        qty: 1.0,
        order_type,
        price,
        trigger_price,
        trail: None,
        reduce_only: false,
        time_in_force: TimeInForce::Gtc,
        parent: None,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    }
}

/// A take-profit limit at 110 and a stop at 95, one-cancels-other, labelled `tp` and `sl`.
fn oco() -> Vec<(String, OrderListLeg)> {
    let link = |mut l: OrderListLeg, other: usize| {
        l.contingency = Some(ContingencyType::Oco);
        l.linked = vec![other];
        l
    };
    vec![
        ("tp".to_string(), link(leg(OrderType::Limit, Some(110.0), None), 1)),
        ("sl".to_string(), link(leg(OrderType::Stop, None, Some(95.0)), 0)),
    ]
}

#[test]
fn each_verb_buffers_into_the_queue_its_twin_fills() {
    let mut b = flat();
    let mut b = LiveBroker::new(&mut b);
    let orders = [
        OrderPlacement::Market,
        OrderPlacement::Limit { price: 99.0 },
        OrderPlacement::Stop { trigger: 105.0 },
        OrderPlacement::StopLimit { trigger: 105.0, limit: 106.0 },
        OrderPlacement::TakeProfit { trigger: 95.0, limit: None },
        OrderPlacement::Trailing { trail: 2.0, activation: Some(103.0) },
        OrderPlacement::Pegged { peg: PEG },
        OrderPlacement::Iceberg { price: 99.0, display: 0.25 },
    ];
    for (i, order) in orders.into_iter().enumerate() {
        let id =
            OrderBroker::place(&mut b, SymbolId::OWN, &format!("t{i}"), 1, 1.0, order, i % 2 == 1);
        assert_eq!(id, sid(i as u64 + 1), "the n-th place is id n");
    }
    let got: Vec<_> = b
        .submissions
        .iter()
        .map(|s| {
            let trail = BufferedSubmitTerms::of(s.terms.as_deref()).trail;
            (s.order_type.clone(), s.price, s.trigger, trail, s.reduce_only)
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (OrderType::Market, None, None, None, false),
            (OrderType::Limit, Some(99.0), None, None, true),
            (OrderType::Stop, None, Some(105.0), None, false),
            (OrderType::StopLimit, Some(106.0), Some(105.0), None, true),
            (OrderType::TakeProfit, None, Some(95.0), None, false),
            (OrderType::Trailing, None, Some(103.0), Some(2.0), true),
            (OrderType::Pegged, None, None, None, false),
            (OrderType::Limit, Some(99.0), None, None, true),
        ],
        "each kind as its inherent twin buffers it: the limit as `price`, the trigger (a trailing \
         order's activation) as `trigger`"
    );
    for (i, s) in b.submissions.iter().enumerate() {
        assert_eq!((s.id, s.label.as_str()), (Some(sid(i as u64 + 1)), format!("t{i}").as_str()));
        assert!(s.symbol.is_none(), "the mount's own symbol, \"\", rides as none");
        assert_eq!(s.time_in_force, TimeInForce::Gtc);
        let t = BufferedSubmitTerms::of(s.terms.as_deref());
        assert!(t.release.is_none() && t.attributes.is_none() && t.adjust.is_none());
        let (peg, display) = match i {
            6 => (Some(PEG), None),
            7 => (None, Some(0.25)),
            _ => (None, None),
        };
        assert_eq!((t.peg, t.display_quantity), (peg, display), "a peg rides a pegged order alone");
    }

    let legs = OrderBroker::place_group(&mut b, SymbolId::OWN, oco());
    assert_eq!(legs, vec![sid(9), sid(10)], "one id per leg, in leg order, after the places'");
    assert_eq!(b.order_lists.len(), 1);
    assert_eq!(b.order_lists[0].ids, legs);
    assert_eq!(b.order_lists[0].labels, vec!["tp".to_string(), "sl".to_string()]);
    assert_eq!(b.order_lists[0].legs.as_ref().map(Vec::len), Ok(2));

    // `t2` is id 3 and `t1` id 2: a modify and a cancel name their order by id
    OrderBroker::modify(&mut b, sid(3), Some(2.0), None, Some(104.0));
    OrderBroker::modify(&mut b, sid(2), None, Some(98.0), None);
    let modifies: Vec<_> = b
        .modifications
        .iter()
        .map(|m| (m.order, m.new_qty, m.new_price, m.new_trigger_price))
        .collect();
    assert_eq!(
        modifies,
        vec![(sid(3), Some(2.0), None, Some(104.0)), (sid(2), None, Some(98.0), None)]
    );

    OrderBroker::cancel(&mut b, sid(4));
    assert_eq!(b.cancels, vec![sid(4)]);

    assert_eq!(OrderBroker::average_price(&b, SymbolId::OWN), 0.0, "flat");
    let mut held = LiveBrokerState { position: 2.0, average_price: 101.5, ..flat() };
    let held = LiveBroker::new(&mut held);
    assert_eq!(OrderBroker::average_price(&held, SymbolId::OWN), 101.5);
    let mut stale = LiveBrokerState { position: 0.0, average_price: 101.5, ..flat() };
    let stale = LiveBroker::new(&mut stale);
    assert_eq!(
        OrderBroker::average_price(&stale, SymbolId::OWN),
        0.0,
        "a flat book answers 0.0, whatever it last held"
    );
}

/// The fields a buffered submission routes and prices by, written out to compare two rows: every field but
/// its id and its label, which only the seam's verbs carry (decision 0313). Its boxed terms are read as
/// `BufferedSubmitTerms::of` reads them, so a row that boxed none and one that boxed all `None` compare alike.
fn row(s: &BufferedSubmit) -> String {
    let t = BufferedSubmitTerms::of(s.terms.as_deref());
    let route = (&s.symbol, s.side, s.qty, &s.order_type, s.reduce_only, &t.refused);
    let terms = (s.price, s.trigger, t.trail, t.limit_offset, &s.time_in_force, t.gtd_expiry);
    let rest = (&t.release, &t.peg, t.display_quantity, &t.attributes, t.trail_percent, &t.adjust);
    format!("{route:?} {terms:?} {rest:?}")
}

/// An unlabelled seam order (`""`) buffers the row its inherent twin buffers, field for field (decision
/// 0277's rule 2), and beside it the id it minted (decision 0313): the symbol as the twin records it, `Gtc`
/// (a plain market or limit: the row the deleted `Broker::submit_market` / `submit_limit` buffered, written out
/// below); an unlabelled pegged order is an order like any other, its peg on the row, never refused for its label.
#[test]
fn an_unlabelled_order_buffers_its_inherent_twins_row_under_its_id() {
    let mut seam = flat();
    seam.set_universe_names(&["BTCUSDT", "ETHUSDT"]);
    let mut seam = LiveBroker::new(&mut seam);
    let mut twin = flat();
    let mut twin = LiveBroker::new(&mut twin);
    let eth = OrderBroker::symbol(&seam, "ETHUSDT").expect("a leg");
    OrderBroker::place(&mut seam, eth, "", 1, 1.0, OrderPlacement::Market, false);
    twin.buffer().submissions.push(BufferedSubmit {
        symbol: Some(vike_marketdata::Symbol::new("ETHUSDT")),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Market,
        ..Default::default()
    });
    OrderBroker::place(
        &mut seam,
        SymbolId::OWN,
        "",
        -1,
        2.0,
        OrderPlacement::Limit { price: 101.0 },
        false,
    );
    twin.buffer().submissions.push(BufferedSubmit {
        symbol: None,
        side: -1,
        qty: 2.0,
        order_type: OrderType::Limit,
        price: Some(101.0),
        ..Default::default()
    });
    OrderBroker::place(
        &mut seam,
        SymbolId::OWN,
        "",
        -1,
        2.0,
        OrderPlacement::Stop { trigger: 95.0 },
        true,
    );
    twin.submit_stop_reduce(-1, 2.0, 95.0);
    let take = OrderPlacement::TakeProfit { trigger: 105.0, limit: Some(105.5) };
    OrderBroker::place(&mut seam, SymbolId::OWN, "", -1, 1.0, take, false);
    twin.submit_take_profit(-1, 1.0, 105.0, Some(105.5));
    let rows = |b: &LiveBroker| b.submissions.iter().map(row).collect::<Vec<_>>();
    assert_eq!(rows(&seam), rows(&twin));
    let ids: Vec<_> = seam.submissions.iter().map(|s| (s.id, s.label.is_empty())).collect();
    assert_eq!(ids, [1, 2, 3, 4].map(|n| (Some(sid(n)), true)), "each under the id it minted");
    assert!(twin.submissions.iter().all(|s| s.id.is_none()), "an inherent verb mints none");

    let mut odd = flat();
    let mut odd = LiveBroker::new(&mut odd);
    let pegged = OrderBroker::place(
        &mut odd,
        SymbolId::OWN,
        "",
        1,
        1.0,
        OrderPlacement::Pegged { peg: PEG },
        false,
    );
    let [s] = odd.submissions.as_slice() else { panic!("one row") };
    let t = BufferedSubmitTerms::of(s.terms.as_deref());
    assert_eq!((s.id, t.peg, t.refused), (Some(pegged), Some(PEG), None));
}

/// A labelled plain limit through the seam on the mount's own symbol (`""`), its modify and its cancel, each
/// naming the order by the id its place returned (decision 0313): the rows an emulated law's child verbs
/// (`vike_execution::emulated::OrderEmulationChildSlot`) send, so `CoreThread::child_intents` reads them by id.
#[test]
fn a_labelled_limit_its_modify_and_its_cancel_buffer_rows_by_its_id() {
    let mut seam = flat();
    let mut seam = LiveBroker::new(&mut seam);
    let limit = OrderPlacement::Limit { price: 99.5 };
    let chase = OrderBroker::place(&mut seam, SymbolId::OWN, "chase", 1, 2.0, limit, false);
    let expected = BufferedSubmit {
        side: 1,
        qty: 2.0,
        order_type: OrderType::Limit,
        price: Some(99.5),
        ..Default::default()
    };
    let [s] = seam.submissions.as_slice() else { panic!("one row") };
    assert_eq!(row(s), row(&expected));
    assert_eq!((s.id, s.label.as_str()), (Some(chase), "chase"));
    OrderBroker::modify(&mut seam, chase, None, Some(100.0), None);
    let modifies: Vec<_> = seam
        .modifications
        .iter()
        .map(|m| (m.order, m.new_qty, m.new_price, m.new_trigger_price))
        .collect();
    assert_eq!(modifies, vec![(chase, None, Some(100.0), None)]);
    OrderBroker::cancel(&mut seam, chase);
    assert_eq!(seam.cancels, vec![chase]);
    assert_eq!((seam.submissions.len(), seam.modifications.len(), seam.cancels.len()), (1, 1, 1));
}

/// Calls its verbs on its first feed-status call and records every fill and lifecycle event it hears.
struct Seam {
    calls: Calls,
    heard: Heard,
}

impl Strategy<LiveBroker<'_>> for Seam {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        (self.calls)(broker);
    }

    fn on_fill(&mut self, _broker: &mut LiveBroker, fill: &Fill) {
        self.heard.lock().unwrap().0.push(fill.clone());
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &OrderEvent) {
        self.heard.lock().unwrap().1.push(*event);
    }
}

/// A core whose one engine is `deribit`'s, with one mount on `X` running [`Seam`], after the strategy ran once.
fn run(calls: Calls) -> (Core, Heard) {
    let heard: Heard = Arc::new(Mutex::new((Vec::new(), Vec::new())));
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("seam".to_string()),
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYM.into(),
        interval: "1m".into(),
        strategy: Box::new(Seam { calls, heard: Arc::clone(&heard) }).into(),
    };
    let engine = engine_on(VENUE, SYM, RecordingClient::<OrderSessions>::default());
    let mut c =
        core_of(engine, Vec::new(), CoreConfig { strategy: Some(mount), ..CoreConfig::default() });
    // What `spawn_core` turns on for a mounted primary, which `core_of` does not.
    c.hot.engine.collect_applied_fills = true;
    c.drive_strategy_feed_status(VENUE, SYM.into(), FeedStatus::Disconnected);
    (c, heard)
}

/// The order client id the mount's id `id` names, if the core files one under it (none once its order ended).
fn order_client_id_of(c: &Core, id: OrderStrategyId) -> Option<OrderClientId> {
    c.id_named(0, id).map(|name| oid(&name))
}

fn fill(order_client_id: &OrderClientId, trade: &str, qty: f64) -> FillEvent {
    FillEvent {
        trade_id: TradeId::prefixed("t-", trade),
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: VENUE,
        symbol: SYM.into(),
        side: 1,
        last_qty: qty,
        last_price: 99.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 0,
        mark_price: Some(99.0),
        position_side: PositionSide::Both,
    }
}

#[test]
fn an_orders_fills_name_its_id_partial_and_whole() {
    let (mut c, heard) = run(|b| {
        OrderBroker::place(
            b,
            SymbolId::OWN,
            "q",
            1,
            2.0,
            OrderPlacement::Limit { price: 99.0 },
            false,
        );
    });
    let order_client_id = order_client_id_of(&c, sid(1))
        .expect("the drain filed the id against the order client id it minted");
    let cid = || order_client_id.clone();
    for event in [
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(cid().as_str()),
            timestamp: 0,
        }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(cid().as_str()),
            venue_order_id: Some(format!("v-{order_client_id}").into()),
            timestamp: 0,
        }),
        Event::Fill(fill(&order_client_id, "a", 1.0)),
        Event::OrderPartiallyFilled(OrderPartiallyFilled {
            order_client_id: vike_order_sessions::test_support::key(cid().as_str()),
            fill: fill(&order_client_id, "a", 1.0),
            timestamp: 0,
        }),
    ] {
        c.dispatch(Ingest::Event(event));
    }
    c.dispatch_applied_fills();
    assert_eq!(
        order_client_id_of(&c, sid(1)),
        Some(order_client_id.clone()),
        "a partial fill keeps the id filed"
    );
    for event in [
        Event::Fill(fill(&order_client_id, "b", 1.0)),
        Event::OrderFilled(OrderFilled {
            order_client_id: vike_order_sessions::test_support::key(cid().as_str()),
            fill: fill(&order_client_id, "b", 1.0),
            timestamp: 0,
        }),
    ] {
        c.dispatch(Ingest::Event(event));
    }
    c.dispatch_applied_fills();

    let (fills, events) = heard.lock().unwrap().clone();
    let named: Vec<_> = fills.iter().map(|f| (f.size, f.order_strategy_id)).collect();
    assert_eq!(named, vec![(1.0, Some(sid(1))), (1.0, Some(sid(1)))], "each fill names its order");
    let filled: Vec<_> = events
        .iter()
        .filter(|e| e.kind == OrderEventKind::Filled)
        .map(|e| e.order_strategy_id)
        .collect();
    assert_eq!(filled, vec![Some(sid(1))], "the completion names it too");
    assert_eq!(order_client_id_of(&c, sid(1)), None, "and the id is retired with the order");
}

/// An order placed with the EMPTY label is an order like any other (decision 0313): filed under its id, its fill
/// names it, and its `Filled` end is heard under it, after the fill.
#[test]
fn an_unlabelled_orders_fill_and_end_name_its_id() {
    let (mut c, heard) = run(|b| {
        OrderBroker::place(
            b,
            SymbolId::OWN,
            "",
            1,
            1.0,
            OrderPlacement::Limit { price: 99.0 },
            false,
        );
    });
    let order_client_id = order_client_id_of(&c, sid(1)).expect("filed under its id");
    for event in [
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 0,
        }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            venue_order_id: Some(format!("v-{order_client_id}").into()),
            timestamp: 0,
        }),
        Event::Fill(fill(&order_client_id, "a", 1.0)),
        Event::OrderFilled(OrderFilled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            fill: fill(&order_client_id, "a", 1.0),
            timestamp: 0,
        }),
    ] {
        c.dispatch(Ingest::Event(event));
    }
    c.dispatch_applied_fills();
    let (fills, events) = heard.lock().unwrap().clone();
    assert_eq!(fills.len(), 1, "{fills:?}");
    assert_eq!(fills[0].order_strategy_id, Some(sid(1)));
    let ends: Vec<_> = events
        .iter()
        .filter(|e| e.kind.is_terminal())
        .map(|e| (e.order_strategy_id, e.kind))
        .collect();
    assert_eq!(ends, vec![(Some(sid(1)), OrderEventKind::Filled)], "heard as any order's end");
}

#[test]
fn the_drain_files_every_leg_of_a_group() {
    let (c, _heard) = run(|b| {
        OrderBroker::place_group(b, SymbolId::OWN, oco());
    });
    let (take_profit, stop_loss) = (order_client_id_of(&c, sid(1)), order_client_id_of(&c, sid(2)));
    assert!(
        take_profit.is_some() && stop_loss.is_some(),
        "both legs filed: {:?}",
        c.hot.orders.names_where(|f| f.strategy_id.is_some())
    );
    assert_ne!(take_profit, stop_loss, "each id names its own leg");
}

/// An unlinked `gtc` trailing leg selling 1 by `trail`, with no activation.
fn trailing(trail: f64) -> OrderListLeg {
    OrderListLeg { trail: Some(trail), ..leg(OrderType::Trailing, None, None) }
}

/// The venue's acknowledgement of `order_client_id`, folded.
fn accepted(c: &mut Core, order_client_id: &OrderClientId) {
    for event in [
        Event::OrderSubmitted(OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 0,
        }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            venue_order_id: Some(format!("v-{order_client_id}").into()),
            timestamp: 0,
        }),
    ] {
        c.dispatch(Ingest::Event(event));
    }
}

/// The whole fill of the accepted order `order_client_id` (1 at 99 on `side`), folded.
fn filled(c: &mut Core, order_client_id: &OrderClientId, side: i32) {
    let f = FillEvent { side, ..fill(order_client_id, "f", 1.0) };
    for event in [
        Event::Fill(f.clone()),
        Event::OrderFilled(OrderFilled {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            fill: f,
            timestamp: 0,
        }),
    ] {
        c.dispatch(Ingest::Event(event));
    }
}

/// The seam's two working kinds (`OrderPlacement::Iceberg`, `OrderPlacement::Pegged`), labelled or not: an iceberg
/// reaches the venue with its visible size where the row wires one (deribit), and a pegged order the row does not
/// hold is the core's to emulate (decision 0275), never refused for its kind or for a peg it lacks.
#[test]
fn an_iceberg_reaches_the_venue_with_its_slice_and_a_peg_is_taken_to_emulate() {
    const ICEBERG: OrderPlacement = OrderPlacement::Iceberg { price: 99.0, display: 0.5 };
    let (c, _heard) = run(|b| {
        OrderBroker::place(b, SymbolId::OWN, "", 1, 2.0, ICEBERG, false);
    });
    let sent = c.hot.engine.client.submissions.last().expect("deribit wires a visible size");
    assert_eq!(
        (sent.order_type.clone(), sent.price, sent.display_quantity),
        (OrderType::Limit, Some(99.0), Some(0.5))
    );

    let (mut c, heard) = run(|b| {
        OrderBroker::place(
            b,
            SymbolId::OWN,
            "p",
            1,
            2.0,
            OrderPlacement::Pegged { peg: PEG },
            false,
        );
    });
    c.dispatch_applied_fills();
    let ring: Vec<&str> = c.hot.recent.iter().map(|n| &**n).collect();
    assert!(
        ring.iter().all(|n| !n.contains("ORDER_KIND_UNSUPPORTED") && !n.contains("its peg")),
        "not refused for its kind or its peg: {ring:?}"
    );
    let heard = heard.lock().unwrap();
    let refused = |e: &&OrderEvent| {
        matches!(e.kind, OrderEventKind::Denied { .. } | OrderEventKind::Rejected { .. })
    };
    assert!(!heard.1.iter().any(|e| refused(&e)), "{:?}", heard.1);
}

/// The strategy's own refusal of an iceberg showing no slice (a stand-in id: the order language's catalog is above
/// this crate).
fn no_slice() -> vike_errors::ErrorCode {
    let params = [vike_errors::ParamValue::text("i"), vike_errors::ParamValue::float(0.0)];
    vike_errors::ErrorCode::new(vike_errors::ErrorId(1), &params).expect("two params")
}

/// `OrderBroker::deny` (the order language's refusal of terms it cannot send) reaches no venue and
/// ends as a terminal `Denied` the strategy hears, under the id it returned and with its own error, as any drain
/// refusal does (SPEC_NO_TEXT §2.2).
#[test]
fn a_denied_order_is_heard_under_its_id_with_its_error_and_sent_nowhere() {
    let (mut c, heard) = run(|b| {
        OrderBroker::deny(b, SymbolId::OWN, "i#1", 2.0, no_slice());
    });
    c.dispatch_applied_fills();
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    let heard = heard.lock().unwrap();
    // …and the operator's typed list holds it (`CoreSnapshot::denied_orders`), on the mount's venue and symbol, with
    // the error the strategy heard
    let [denied] = c.cold.denied_orders.as_deref().unwrap_or_default() else {
        panic!("one denial listed: {:?}", c.cold.denied_orders)
    };
    assert_eq!((denied.sequence, denied.venue, denied.symbol.as_str()), (1, VENUE, SYM));
    assert_eq!(
        denied.event.error.map(vike_errors::NestedError::written).as_ref(),
        Some(&no_slice()),
        "{denied:?}"
    );
    let heard_kind = OrderEventKind::Denied {
        error: vike_errors::NestedError::new(no_slice()),
        denial: vike_model::RefusalOrderDenial::StrategyRefused,
    };
    assert!(
        matches!(heard.1.as_slice(), [e] if e.order_strategy_id == Some(sid(1)) && e.kind == heard_kind),
        "{denied:?} / {:?}",
        heard.1
    );
}

#[test]
fn a_trailing_leg_in_an_oco_is_sent_with_its_trail_and_its_siblings_fill_cancels_it() {
    let (mut c, _heard) = run(|b| {
        let link = |mut l: OrderListLeg, other: usize| {
            l.contingency = Some(ContingencyType::Oco);
            l.linked = vec![other];
            l
        };
        OrderBroker::place_group(
            b,
            SymbolId::OWN,
            vec![
                ("tp".to_string(), link(leg(OrderType::Limit, Some(110.0), None), 1)),
                ("tr".to_string(), link(trailing(2.0), 0)),
            ],
        );
    });
    let (take_profit, tr) = (
        order_client_id_of(&c, sid(1)).expect("filed"),
        order_client_id_of(&c, sid(2)).expect("filed"),
    );
    let sent = c
        .hot
        .engine
        .client
        .submissions
        .iter()
        .find(|o| o.order_client_id == vike_order_sessions::test_support::key(tr.as_str()));
    let sent = sent.expect("the trailing leg goes to the venue at once");
    assert_eq!((sent.order_type.clone(), sent.trail), (OrderType::Trailing, Some(2.0)));
    let siblings = c.cold.contingency.siblings_of(c.number_named(&tr).expect("numbered"));
    let tp = c.number_named(&take_profit).expect("numbered");
    assert!(siblings.contains(&tp), "the core holds the link");

    accepted(&mut c, &take_profit);
    accepted(&mut c, &tr);
    filled(&mut c, &take_profit, -1);
    assert_eq!(c.hot.engine.client.cancels, vec![tr], "the target's fill cancels the trailing leg");
}

#[test]
fn a_trailing_leg_in_an_oto_is_held_until_its_entry_fills_then_sent_with_its_trail() {
    let (mut c, _heard) = run(|b| {
        let entry = OrderListLeg { side: 1, ..leg(OrderType::Limit, Some(99.0), None) };
        let exit = OrderListLeg { parent: Some(0), reduce_only: true, ..trailing(2.0) };
        OrderBroker::place_group(
            b,
            SymbolId::OWN,
            vec![("e".to_string(), entry), ("tr".to_string(), exit)],
        );
    });
    let (e, tr) = (
        order_client_id_of(&c, sid(1)).expect("filed"),
        order_client_id_of(&c, sid(2)).expect("filed"),
    );
    let ids = |c: &Core| {
        c.hot
            .engine
            .client
            .submissions
            .iter()
            .map(|o| vike_order_sessions::test_support::name(o.order_client_id))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&c), vec![e.clone()], "only the entry goes to the venue");
    let held = c.held_leg_named(&tr).map(|o| o.trail);
    assert_eq!(held, Some(Some(2.0)), "the trailing child is held with its trail");

    accepted(&mut c, &e);
    filled(&mut c, &e, 1);
    assert_eq!(ids(&c), vec![e, tr], "the entry's fill releases it");
    let sent = c.hot.engine.client.submissions.last().expect("released");
    assert_eq!(
        (sent.order_type.clone(), sent.trail, sent.reduce_only),
        (OrderType::Trailing, Some(2.0), true)
    );
}
