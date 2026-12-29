//! **The cause a cancel is sent for, end to end over the hop** (decision 0339): a mounted strategy on a real core,
//! over the tradehub's own `VenueBackendGateway`, its lease, a real gatewayhub server and the scripted venue
//! (`crate::hop_rig`'s `Stack`). The core cancels an OCO sibling for `oco`; the venue cannot echo a cause and answers
//! plain, twice (the bridge's synthetic `acked`, then its own stamped `user`); the lease names the answer by the cause
//! the cancel was sent for, and the order's strategy hears `oco`, once. The note is KEYED: another order's cancel,
//! answered while the stop's note is held, is heard as the venue answers it.
//!
//! The halves, each alone: what the core sends (`crates/vike-core/src/runtime/cold/tests/rebalance/cancel_causes.rs`), the
//! lease's stamp (`vike-gatewayhub-client`'s `TradeLeaseShared::stamp_cancel_cause` and its tests).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use vike_core::CoreConfig;
use vike_execution::StreamStatusUpdate;
use vike_log::poll::wait_until;
use vike_model::events::{CancelCause, Event, FillEvent, OrderFilled, PositionSide, TradeId};
use vike_model::{
    ContingencyType, FeedStatus, OrderBroker, OrderEvent, OrderEventKind, OrderListLeg,
    OrderStatus, OrderStrategyId, OrderType, StreamWord, SymbolId, TimeInForce,
};

use crate::hop_rig::{Call, SYMBOL, Stack, VENUE, order};

const WAIT: Duration = Duration::from_secs(15);

/// Places an OCO pair of resting buy limits on its first feed status (the target at 99, the stop at 98, ids in that
/// order into `placed`) and keeps every order event it hears.
struct Pair {
    placed: Arc<Mutex<Vec<OrderStrategyId>>>,
    heard: Arc<Mutex<Vec<OrderEvent>>>,
}

impl vike_model::Strategy<vike_core::LiveBroker<'_>> for Pair {
    fn on_feed_status(&mut self, broker: &mut vike_core::LiveBroker, _status: FeedStatus) {
        let mut placed = self.placed.lock().expect("the ids");
        if !placed.is_empty() {
            return;
        }
        let leg = |price: f64, other: usize| OrderListLeg {
            side: 1,
            qty: 1.0,
            order_type: OrderType::Limit,
            price: Some(price),
            trigger_price: None,
            trail: None,
            reduce_only: false,
            time_in_force: TimeInForce::Gtc,
            parent: None,
            contingency: Some(ContingencyType::Oco),
            linked: vec![other],
            order_client_id: None,
        };
        let legs = vec![("target".to_string(), leg(99.0, 1)), ("stop".to_string(), leg(98.0, 0))];
        *placed = OrderBroker::place_group(broker, SymbolId::OWN, legs);
    }

    fn on_order_event(&mut self, _broker: &mut vike_core::LiveBroker, event: &OrderEvent) {
        self.heard.lock().expect("the events").push(*event);
    }
}

/// Whether the daemon handed the venue's exec client a call `want` holds for, within [`WAIT`].
fn sent_to_venue(s: &Stack, want: impl Fn(&Call) -> bool) -> bool {
    wait_until(WAIT, || s.hop.lane.calls().iter().any(&want))
}

/// **A mount's OCO target fills, the core cancels the stop, the venue answers `acked` and then `user`, and the
/// strategy hears `oco` once; an operator's own cancel answered meanwhile is heard plain.** The pair rests at the
/// scripted venue; the target's fill is stated on the core's own event lane (the scripted venue fills an order only as
/// it takes it); the stop's cancel crosses the hop, and both of the venue's answers come back before the later
/// order's accept that the test waits for.
///
/// The venue's one thread is held at a submit while both cancels cross, the operator's first: the stop's cause is
/// noted in the lease before the venue answers either, so the operator's answer passes a lease that HOLDS a note of
/// another order. The daemon relays one end per accepted order (its once-memory drops the venue's second answer), so
/// that the stamp also REMOVES the note is not visible here: the lease's own tests pin it.
#[test]
fn an_oco_sibling_the_core_cancels_over_the_hop_is_heard_oco_once() {
    let placed: Arc<Mutex<Vec<OrderStrategyId>>> = Arc::default();
    let heard: Arc<Mutex<Vec<OrderEvent>>> = Arc::default();
    let strategy = Pair { placed: Arc::clone(&placed), heard: Arc::clone(&heard) };
    let mount = vike_core::testkit::mount_of(VENUE, SYMBOL, "1m", Box::new(strategy));
    let config = CoreConfig { seed_cash: 10_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let s = Stack::start(config);
    s.world().synthetic_then_stamped_cancels(true);

    // the strategy's one hook: it places the pair
    let status = StreamStatusUpdate {
        venue: VENUE,
        symbol: SYMBOL.into(),
        stream: StreamWord::from_word("ticks").expect("a stream's word"),
        status: FeedStatus::Live,
    };
    s.rig.core().tick_sender().stream_status(status).expect("the core is alive");
    assert!(
        wait_until(WAIT, || s.world().resting().len() == 2),
        "both legs rest at the venue: sent {:?}, heard {:?}",
        s.world().seen_submits(),
        heard.lock().expect("the events")
    );
    let sent = s.world().submitted_orders();
    let leg = |price: f64| {
        let order =
            sent.iter().find(|o| o.price == Some(price)).expect("the leg reached the venue");
        order.order_client_id
    };
    let (target, stop) = (leg(99.0), leg(98.0));
    let name = vike_order_sessions::test_support::name;
    for resting in [target, stop] {
        assert!(s.rig.wait_status(name(resting).as_str(), OrderStatus::Accepted, WAIT));
    }
    let stop_name = name(stop);

    // an operator's own order rests too; then the venue's thread is held at a submit, and the operator's cancel
    // queues behind it
    s.rig.submit(order("plain", 50.0));
    assert!(s.rig.wait_status("plain", OrderStatus::Accepted, WAIT));
    s.world().stall_submits(Duration::from_secs(3));
    s.rig.submit(order("stall", 51.0));
    assert!(sent_to_venue(&s, |c| *c == Call::Submit("stall".to_string())));
    s.rig.cancel("plain");
    assert!(sent_to_venue(&s, |c| matches!(c, Call::Cancel(id, _) if id == "plain")));

    // the venue fills the target
    let fill = FillEvent {
        trade_id: TradeId::prefixed("oco-", 1),
        order_client_id: target,
        venue: VENUE,
        symbol: SYMBOL.into(),
        side: 1,
        last_qty: 1.0,
        last_price: 99.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 1_700_000_000_002,
        mark_price: Some(99.0),
        position_side: PositionSide::Both,
    };
    let events = s.rig.core().event_sender();
    events.blocking_send(Event::Fill(fill.clone())).expect("the core is alive");
    let filled = OrderFilled { order_client_id: target, fill, timestamp: 1_700_000_000_002 };
    events.blocking_send(Event::OrderFilled(filled)).expect("the core is alive");

    // the stop's cancel is at the daemon, so the lease noted its cause; the venue has answered neither cancel yet
    assert!(sent_to_venue(&s, |c| matches!(c, Call::Cancel(id, _) if id == stop_name.as_str())));
    assert!(
        !s.world().seen_submits().contains(&"stall".to_string()),
        "PREMISE: the venue's thread is still held at the submit, both cancels behind it"
    );
    s.world().stall_submits(Duration::ZERO);

    assert!(
        s.rig.wait_status(stop_name.as_str(), OrderStatus::Canceled, WAIT),
        "the core cancelled the sibling and the venue's answer ended it: {:?}",
        s.rig.orders()
    );
    assert!(s.rig.wait_status("plain", OrderStatus::Canceled, WAIT));
    // a barrier: an order sent after the cancel is answered after both of the cancel's answers, on the same lane
    s.rig.submit(order("after", 50.0));
    assert!(s.rig.wait_status("after", OrderStatus::Accepted, WAIT));

    let plain = vike_order_sessions::test_support::key("plain");
    let answered = |order: vike_model::orders::client_id::OrderIdKey| -> Vec<CancelCause> {
        let relayed = s.rig.relayed.lock().expect("the relay's record");
        let cause = |e: &Event| match e {
            Event::OrderCanceled(c) if c.order_client_id == order => Some(c.cause),
            _ => None,
        };
        relayed.iter().filter_map(cause).collect()
    };
    assert_eq!(
        answered(stop),
        [CancelCause::Oco],
        "the lease named the venue's `acked` by the cause the cancel was sent for"
    );
    assert_eq!(
        answered(plain),
        [CancelCause::Acked],
        "the note is the stop's alone: the operator's cancel is heard as the venue answered it"
    );
    let stop_id = placed.lock().expect("the ids")[1];
    let ends: Vec<CancelCause> = {
        let heard = heard.lock().expect("the events");
        let cause = |e: &OrderEvent| match e.kind {
            OrderEventKind::Canceled { cause, .. } if e.order_strategy_id == Some(stop_id) => {
                Some(cause)
            }
            _ => None,
        };
        heard.iter().filter_map(cause).collect()
    };
    assert_eq!(ends, vec![CancelCause::Oco], "the strategy hears its stop's end as `oco`, once");
}
