use super::{
    ConfirmRequest, ExecutionClientActorCommand, MAX_ROUTES, MAX_UNKNOWN, RouteTable, Spell,
    UnknownTable, announce_learned, answer_stale_modify, open_session, order_client_id_of,
    refuse_every_command,
};
// What the children name as `super::<name>`.
use super::{
    OrderCancelAck, PlacedOrder, Placement, adopt_restored_hook, adopt_taught, bind_restored,
    cancel_exit, cancel_resting, ensure_for_order, leg_failure, modify_exit, no_resting_order,
    note_split, nothing_to_act_on, register_close, rest_missed, rest_refused,
    with_subscription_note,
};
use crate::execution::event_mapper::map_fxcm_event;
use std::time::{Duration, Instant};
use vike_bridge_core::execution_drive::drain_ready;
use vike_model::OrderCancelIntent;
use vike_model::OrderClientId;
use vike_model::OrderRequest;
use vike_model::OrderVenueId;
use vike_model::Venue;
use vike_model::events::Event;
use vike_order_sessions::test_support::{key, table};

/// A cancel command's key: `id`'s in the process's test table.
fn cancel_key(id: &str) -> vike_bridge_core::exec_actor::OrderKeyed {
    vike_bridge_core::exec_actor::OrderKeyed { key: key(id), sessions: table() }
}

/// A deadline no test reaches: the loop under test must leave by another road.
fn far() -> Instant {
    Instant::now() + Duration::from_secs(3600)
}

fn submit(order_client_id: &str) -> ExecutionClientActorCommand {
    ExecutionClientActorCommand::Submit(
        Box::new(OrderRequest {
            order_client_id: key(order_client_id),
            venue: vike_model::Venue::Fxcm,
            symbol: "EURUSD".into(),
            side: 1,
            qty: 1000.0,
            order_type: vike_model::OrderType::Limit,
            timestamp: 7,
            ..Default::default()
        }),
        std::time::Instant::now(),
        table(),
    )
}

use crate::execution::close::CloseTracker;
use vike_execution::OrderKeyIndex;
use vike_model::orders::client_id::OrderIdKey;

/// `id`'s key in the process's test table.
fn id_key(id: &OrderClientId) -> OrderIdKey {
    key(id.as_str())
}

/// `fold_envelope` for an order that is no exit group: the tests of closes and of a single resting order, which hold no
/// group (the group's own wiring is tested below, with `exits`).
fn fold_without_exits(
    v: &serde_json::Value,
    routes: &mut RouteTable,
    placed: &mut OrderKeyIndex<super::PlacedOrder>,
    closes: &mut OrderKeyIndex<CloseTracker>,
) -> Vec<Event> {
    folded(v, routes, placed, closes, &mut OrderKeyIndex::default())
}

/// [`super::fold_envelope`]'s events.
fn folded(
    v: &serde_json::Value,
    routes: &mut RouteTable,
    placed: &mut OrderKeyIndex<super::PlacedOrder>,
    closes: &mut OrderKeyIndex<CloseTracker>,
    exits: &mut OrderKeyIndex<ExitGroup>,
) -> Vec<Event> {
    super::fold_envelope(v, routes, placed, closes, exits)
}

/// One shim fill envelope, in the grammar `fcshim.cpp`'s `pushFill` writes.
fn fill_envelope(order_id: &str, trade_id: &str, side: &str, amount: i64) -> serde_json::Value {
    serde_json::json!({"kind":"fill","order_id":order_id,"trade_id":trade_id,"instrument":"EUR/USD",
        "side":side,"amount":amount,"rate":1.1,"commission":0.0,"remain_trade_id":"","timestamp":0})
}

fn event_names(evs: &[Event]) -> Vec<&'static str> {
    evs.iter()
        .map(|e| match e {
            Event::Fill(_) => "Fill",
            Event::OrderFilled(_) => "OrderFilled",
            Event::OrderPartiallyFilled(_) => "OrderPartiallyFilled",
            Event::OrderCanceled(_) => "OrderCanceled",
            Event::OrderRejected(_) => "OrderRejected",
            _ => "other",
        })
        .collect()
}

fn exit_order(order_id: &str) -> super::PlacedOrder {
    super::PlacedOrder {
        order_id: order_id.into(),
        offer_id: "1".into(),
        account_id: "7".into(),
        rate: 1.1175,
    }
}

fn canceled_envelope(order_id: &str) -> serde_json::Value {
    serde_json::json!({"kind":"canceled","order_id":order_id,"timestamp":0})
}

/// Whether `error` is the shared OUTCOME UNKNOWN answer to a cancel (`vike_bridge_core::rest::cancel_rejected` of a lost
/// reply), by its id: a refusal is read by its `error` (4c step 1).
fn cancel_outcome_unknown(error: &Option<vike_errors::NestedError>) -> bool {
    let unknown = vike_bridge_core::refusals::RefusalBridgeCoreOrder::CancelOutcomeUnknown {
        words: String::new(),
    };
    error.is_some_and(|e| e.written().id == unknown.error_code().id)
}

use crate::execution::exit::ExitLeg;
use crate::execution::exit::group::ExitGroup;
use crate::exit_script::Script;
use vike_bridge_core::exit::ExitKind;

/// The exec thread's four maps for an exit test: routes, cancel ids, closes in progress, exit groups.
type StopBook = (
    RouteTable,
    OrderKeyIndex<super::PlacedOrder>,
    OrderKeyIndex<CloseTracker>,
    OrderKeyIndex<ExitGroup>,
);

/// The new quantity the first `OrderModified` among `evs` states (`exit_group_tests` reads it too).
pub(crate) fn modified_to(evs: &[Event]) -> Option<f64> {
    evs.iter().find_map(|e| match e {
        Event::OrderModified(m) => m.new_qty,
        _ => None,
    })
}

/// The routing table is a BOUND, not a leak: it holds what it is given, and past the cap the
/// OLDEST placement is the one that goes. Driven at a deliberately tiny scale against
/// `MAX_ROUTES` itself so the property is the cap's, not a magic number's.
#[test]
fn the_route_table_evicts_oldest_first_at_its_cap() {
    let mut t = RouteTable::default();
    for i in 0..MAX_ROUTES {
        t.insert(format!("v-{i}").into(), key(&format!("c-{i}")));
    }
    assert_eq!(t.routes().len(), MAX_ROUTES, "everything up to the cap is retained");
    assert!(t.routes().contains_key(&OrderVenueId::new("v-0")), "…including the very first");

    // One past the cap: the oldest row goes, the newest is held, the total does not grow.
    t.insert("v-new".into(), key("c-new"));
    assert_eq!(t.routes().len(), MAX_ROUTES, "the table must not grow past its cap");
    assert!(
        !t.routes().contains_key(&OrderVenueId::new("v-0")),
        "the OLDEST placement is the one evicted"
    );
    assert_eq!(t.routes().get(&OrderVenueId::new("v-new")).copied(), Some(key("c-new")));
}

/// An explicit removal drops the row from BOTH halves, so a later eviction cannot "free" an
/// already-freed id and take a live row with it. Re-inserting one id likewise enqueues once.
#[test]
fn route_removal_and_reinsertion_are_stable() {
    let mut t = RouteTable::default();
    t.insert("v-1".into(), key("c-1"));
    t.remove(&"v-1".into());
    assert!(t.routes().is_empty(), "a canceled/rejected order's route is dropped");

    t.insert("v-2".into(), key("c-2"));
    t.insert("v-2".into(), key("c-2-again"));
    assert_eq!(t.routes().len(), 1, "re-inserting one id must not enqueue it twice");
    assert_eq!(t.routes().get(&OrderVenueId::new("v-2")).copied(), Some(key("c-2-again")));

    // The dangling-id hazard, driven at the cap: a removal followed by enough inserts to
    // trigger eviction must not evict one row too many. Without the queue-side removal above,
    // the freed id would be popped first, count as a freed slot, and drop a LIVE row.
    let mut t = RouteTable::default();
    t.insert("v-first".into(), key("c-first"));
    t.remove(&"v-first".into());
    for i in 0..MAX_ROUTES {
        t.insert(format!("v-{i}").into(), key(&format!("c-{i}")));
    }
    assert_eq!(t.routes().len(), MAX_ROUTES, "the cap holds exactly, not one short");
    assert!(t.routes().contains_key(&OrderVenueId::new("v-0")), "no live row was evicted early");
}

/// The pruning key: `drain_events` removes the CANCEL entry for whichever order client id the decoded
/// events name, so a fill on order A can never evict order B's cancel ids.
#[test]
fn the_pruned_order_client_id_is_the_one_the_events_name() {
    let fill = map_fxcm_event(
        &serde_json::json!({"kind":"fill","trade_id":"T1","instrument":"EUR/USD","side":"B",
                                "amount":10000,"rate":1.09,"commission":0.0,"timestamp":0}),
        key("c-A"),
    );
    assert_eq!(order_client_id_of(&fill), Some(key("c-A")));
    let cancel = map_fxcm_event(&serde_json::json!({"kind":"canceled","timestamp":0}), key("c-B"));
    assert_eq!(order_client_id_of(&cancel), Some(key("c-B")));
    assert_eq!(order_client_id_of(&[]), None, "a heartbeat names no order, so nothing is pruned");
}

fn lost_placement() -> super::UnknownPlacement {
    super::UnknownPlacement {
        lookup: crate::transport::sys::PendingLookup {
            request_id: "R-1".into(),
            account_id: "ACC".into(),
            offer_id: "1".into(),
            side: crate::transport::sys::OrderSideWire::Buy,
            amount: 10_000,
            limit: true,
            rate: 1.0925,
        },
        timestamp: 42,
    }
}

fn unknown_with(order_client_id: &str) -> UnknownTable {
    let mut t = UnknownTable::default();
    t.insert_key(key(order_client_id), lost_placement());
    t
}

/// A `confirm` that finds the order turns a lost reply into the SAME accept a normal placement
/// emits AND the rows a normal accept creates, so the order can be cancelled and its fills routed.
#[test]
fn a_confirm_that_finds_the_lost_order_accepts_it_and_teaches_the_routes() {
    let mut unknown = unknown_with("c-1");
    let (mut placed, mut routes) = (OrderKeyIndex::default(), RouteTable::default());
    let seen = std::cell::RefCell::new(None);
    let evs = super::confirm_unknown(&mut unknown, &mut placed, &mut routes, key("c-1"), |l| {
        *seen.borrow_mut() = Some(l.clone());
        Ok(Some("V-9".into()))
    });
    assert_eq!(seen.borrow().as_ref().map(|l| l.request_id.as_str()), Some("R-1"));
    match evs.as_slice() {
        [Event::OrderAccepted(a)] => {
            assert_eq!(a.order_client_id, key("c-1"));
            assert_eq!(a.venue_order_id.as_ref().map(|v| v.as_str()), Some("V-9"));
            assert_eq!(a.timestamp, 42, "the request's own timestamp");
        }
        other => panic!("expected exactly one OrderAccepted, got {other:?}"),
    }
    assert!(unknown.as_key_index().is_empty(), "a resolved placement is no longer unknown");
    let p = placed.get(key("c-1")).expect("cancel ids taught");
    assert_eq!(
        (p.order_id.as_str(), p.offer_id.as_str(), p.account_id.as_str()),
        ("V-9", "1", "ACC")
    );
    assert_eq!(routes.routes().get(&OrderVenueId::new("V-9")).copied(), Some(key("c-1")));
}

/// ...and every other answer is SILENCE, never a terminal: the order may be booked late, and the row
/// stays for the watchdog's next confirm. An order client id this process never left unknown is not looked up.
#[test]
fn a_confirm_that_cannot_find_the_order_says_nothing_and_keeps_the_row() {
    for answer in [Ok(None), Err("timeout waiting for the refresh-table response".to_string())] {
        let mut unknown = unknown_with("c-1");
        let (mut placed, mut routes) = (OrderKeyIndex::default(), RouteTable::default());
        let evs =
            super::confirm_unknown(&mut unknown, &mut placed, &mut routes, key("c-1"), |_| answer);
        assert!(evs.is_empty(), "no verdict on an absence: {evs:?}");
        assert!(
            unknown.as_key_index().contains_key(key("c-1"))
                && placed.is_empty()
                && routes.routes().is_empty()
        );
    }
    let mut unknown = UnknownTable::default();
    let (mut placed, mut routes) = (OrderKeyIndex::default(), RouteTable::default());
    let evs = super::confirm_unknown(&mut unknown, &mut placed, &mut routes, key("c-x"), |_| {
        panic!("an order client id never left unknown must not reach the venue")
    });
    assert!(evs.is_empty());
}

/// The `confirm` worker never waits on a dead exec thread, and returns once the thread acks.
#[test]
fn the_confirm_worker_asks_the_execution_thread_and_survives_its_absence() {
    let (tx, rx) = std::sync::mpsc::channel::<super::ConfirmRequest>();
    drop(rx);
    let t0 = std::time::Instant::now();
    super::ask_execution_thread(&tx, key("c-1"));
    assert!(t0.elapsed() < std::time::Duration::from_secs(5), "a closed lane returns at once");

    let (tx, rx) = std::sync::mpsc::channel::<super::ConfirmRequest>();
    let asked = key("c-7");
    let t = std::thread::spawn(move || {
        let req = rx.recv().expect("one request");
        assert_eq!(req.key, asked);
        req.reply.send(()).expect("the worker is still waiting for its ack");
    });
    super::ask_execution_thread(&tx, key("c-7"));
    t.join().expect("the exec side");
}

fn request(order_client_id: &str) -> (super::ConfirmRequest, std::sync::mpsc::Receiver<()>) {
    let (reply, ack) = std::sync::mpsc::channel();
    (super::ConfirmRequest { key: key(order_client_id), reply }, ack)
}

/// THE late-confirm hole: the exec thread finds the order after the worker gave up (its ack receiver
/// is gone). The events must still go out from the exec thread, or the order stays Submitted with
/// its routes already taught.
#[test]
fn a_confirm_whose_worker_gave_up_still_emits_its_events() {
    let (tx, rx) = std::sync::mpsc::channel();
    let (req, ack) = request("c-1");
    drop(ack);
    tx.send(req).expect("queued");
    let mut unknown = unknown_with("c-1");
    let (mut placed, mut routes) = (OrderKeyIndex::default(), RouteTable::default());
    let mut out = Vec::new();
    super::serve_confirms(
        &rx,
        std::time::Duration::from_secs(10),
        &mut unknown,
        &mut placed,
        &mut routes,
        |_| Ok(Some("V-9".into())),
        |event| out.push(event),
    );
    assert!(
        matches!(out.as_slice(), [Event::OrderAccepted(a)] if a.order_client_id == vike_order_sessions::test_support::key("c-1")),
        "the accept was lost with the worker: {out:?}"
    );
    assert!(placed.contains_key(key("c-1")), "the cancel row is taught either way");
}

/// A burst of confirms is bounded in total time: past the budget the rest stay QUEUED (not dropped,
/// not acked early) for the next pass of the loop.
#[test]
fn a_confirm_burst_stops_at_the_budget_and_keeps_the_rest_queued() {
    let (tx, rx) = std::sync::mpsc::channel();
    let acks: Vec<_> = (0..3)
        .map(|i| {
            let (req, ack) = request(&format!("c-{i}"));
            tx.send(req).expect("queued");
            ack
        })
        .collect();
    let (mut unknown, mut placed) = (UnknownTable::default(), OrderKeyIndex::default());
    let mut routes = RouteTable::default();
    super::serve_confirms(
        &rx,
        std::time::Duration::ZERO,
        &mut unknown,
        &mut placed,
        &mut routes,
        |_| panic!("no order client id here is unknown"),
        |_| {},
    );
    assert!(acks[0].try_recv().is_ok(), "the first was served");
    assert!(
        acks[1].try_recv().is_err() && acks[2].try_recv().is_err(),
        "the rest wait for the next pass"
    );
    assert_eq!(rx.try_iter().count(), 2, "two requests are still queued");
}

/// A lookup that lands on an order id this session already holds for ANOTHER order client id (a RequestID
/// reused across sessions) must not accept it for this order client id, however it is held. The same order client id
/// finding its own id again is not a collision.
#[test]
fn a_confirm_never_adopts_an_order_id_held_under_another_order_client_id() {
    use crate::transport::sys::PlacedOrder;
    let held = |order_id: &str| PlacedOrder {
        order_id: order_id.into(),
        offer_id: "1".into(),
        account_id: "ACC".into(),
        rate: 1.0,
    };
    // Held in the fill-routing table.
    let mut unknown = unknown_with("c-1");
    let (mut placed, mut routes) = (OrderKeyIndex::default(), RouteTable::default());
    routes.insert("V-9".into(), key("c-2"));
    let evs = super::confirm_unknown(&mut unknown, &mut placed, &mut routes, key("c-1"), |_| {
        Ok(Some("V-9".into()))
    });
    assert!(evs.is_empty() && placed.is_empty(), "adopted a routed id: {evs:?}");
    assert!(
        unknown.as_key_index().contains_key(key("c-1")),
        "the row stays for the watchdog's next confirm"
    );
    assert_eq!(
        routes.routes().get(&OrderVenueId::new("V-9")).copied(),
        Some(key("c-2")),
        "route untouched"
    );

    // Held in the cancel map only.
    let mut unknown = unknown_with("c-1");
    let (mut placed, mut routes) = (OrderKeyIndex::default(), RouteTable::default());
    placed.insert(key("c-2"), held("V-9"));
    let evs = super::confirm_unknown(&mut unknown, &mut placed, &mut routes, key("c-1"), |_| {
        Ok(Some("V-9".into()))
    });
    assert!(evs.is_empty() && !placed.contains_key(key("c-1")), "adopted a placed id: {evs:?}");

    // Its own id again: fine.
    let mut unknown = unknown_with("c-1");
    let (mut placed, mut routes) = (OrderKeyIndex::default(), RouteTable::default());
    routes.insert("V-9".into(), key("c-1"));
    let evs = super::confirm_unknown(&mut unknown, &mut placed, &mut routes, key("c-1"), |_| {
        Ok(Some("V-9".into()))
    });
    assert_eq!(evs.len(), 1);
}

/// The unknown table is bounded FIFO: past the cap the OLDEST goes (not an arbitrary row), and a
/// removal takes the row once (that the queue and the map hold the same set is `FifoMap`'s own property).
#[test]
fn the_unknown_table_evicts_oldest_first_and_stays_consistent() {
    let mut t = UnknownTable::default();
    for i in 0..MAX_UNKNOWN + 2 {
        t.insert_key(key(&format!("c-{i}")), lost_placement());
    }
    assert_eq!(t.as_key_index().len(), MAX_UNKNOWN);
    assert!(
        !t.as_key_index().contains_key(key("c-0")) && !t.as_key_index().contains_key(key("c-1")),
        "the oldest two are gone"
    );
    assert!(
        t.as_key_index().contains_key(key("c-2"))
            && t.as_key_index().contains_key(key(&format!("c-{}", MAX_UNKNOWN + 1)))
    );
    assert!(t.remove_key(key("c-5")).is_some() && t.remove_key(key("c-5")).is_none());
    assert_eq!(t.as_key_index().len(), MAX_UNKNOWN - 1);
}

/// A lost modify reply is read back, and a STALE first read earns exactly one more look after the
/// pause: the broker may apply the edit late. A first read at the requested rate needs no pause.
#[test]
fn a_lost_modify_is_read_twice_when_the_first_read_is_stale() {
    let tick = 1e-5;
    let (calls, paused) = (std::cell::Cell::new(0usize), std::cell::Cell::new(false));
    let counter = &calls;
    let read = |reads: [Option<f64>; 2]| {
        move || {
            let i = counter.get();
            counter.set(i + 1);
            Ok(Some((reads[i.min(1)].expect("a rate"), tick)))
        }
    };
    // Stale, then applied: settled by the SECOND read.
    let res =
        super::settle_lost_modify(1.1025, "timeout", read([Some(1.1030), Some(1.1025)]), || {
            paused.set(true)
        });
    assert_eq!(res, Ok(()));
    assert!(paused.get() && calls.get() == 2);

    // Stale both times: NOT confirmed, never "settled".
    calls.set(0);
    let res =
        super::settle_lost_modify(1.1025, "timeout", read([Some(1.1030), Some(1.1030)]), || ());
    let why = res.expect_err("still the old rate");
    assert!(
        matches!(&why, crate::refusals::RefusalFxcmOrder::ModifyNotConfirmed { rate, .. } if *rate == 1.1030),
        "{why:?}"
    );
    assert!(why.to_string().contains("NOT confirmed") && calls.get() == 2, "{why}");

    // Applied at once: one read, no pause.
    calls.set(0);
    let res = super::settle_lost_modify(1.1025, "timeout", read([Some(1.1025), None]), || {
        panic!("no pause when the first read already shows the requested rate")
    });
    assert_eq!(res, Ok(()));
    assert_eq!(calls.get(), 1);
}

/// **A key the host's table did not give reaches nothing** (plan D's N5″-4): fxcm's own client, assembled over the host's
/// table as a start assembles it, refuses it at the door with `ORDER_KEY_NOT_IN_TABLE` before anything is queued, a
/// submit and a cancel alike, and publishes nothing for it; the gatewayhub's dispatcher answers that refusal with the
/// submit's terminal `OrderRejected` and the cancel's not-sent advisory (`crates/vike-gatewayhub/src/trade/dispatch.rs`'s
/// `key_refused`). The control: a key the table gave is queued, and the dead session's answers name it.
#[test]
fn a_key_the_hosts_table_did_not_give_is_refused_at_the_door_and_one_it_gave_is_answered_with_it() {
    use vike_execution::{ExecutionClient, ORDER_KEY_NOT_IN_TABLE};
    use vike_model::orders::client_id::{FOREIGN_SESSION, OrderIdSuffix};
    let stranger = OrderIdKey::from_numbers(FOREIGN_SESSION, 1_000_000, OrderIdSuffix::NONE)
        .expect("a foreign key carries no suffix");
    let sessions = &table();
    let (events, mut ingest) = vike_execution::event_channel(64);
    let config = crate::FxcmConfig {
        // An interior NUL: refused at the FFI boundary, so no login leaves the box, with a shim or without one.
        user: "not-a-real-login\0with-an-interior-nul".into(),
        password: vike_model::secret::Secret::new("not-a-real-password".into()),
        url: "http://127.0.0.1:1/Hosts.jsp".into(),
        connection: "Demo".into(),
        fx_clock: None,
    };
    let shared = std::sync::Arc::clone(sessions);
    let mut client = super::spawn(config, events, Default::default(), false, shared, None);
    let order = |order_client_id: &str| OrderRequest {
        order_client_id: vike_order_sessions::test_support::key(order_client_id),
        venue: Venue::Fxcm,
        symbol: "EURUSD".into(),
        side: 1,
        qty: 1000.0,
        order_type: vike_model::OrderType::Limit,
        timestamp: 7,
        ..Default::default()
    };
    let refused = Err(ORDER_KEY_NOT_IN_TABLE);
    let foreign = OrderRequest { order_client_id: stranger, ..order("fxcm-stranger") };
    assert_eq!(client.submit(&foreign, sessions), refused);
    assert_eq!(client.cancel(stranger, sessions, OrderCancelIntent::Unspecified), refused);

    let good = key("fxcm-keyed");
    client.submit(&order("fxcm-keyed"), sessions).expect("a key the table gave");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = Vec::new();
    while seen.len() < 2 && Instant::now() < deadline {
        seen.extend(drain_ready(|| ingest.try_recv().ok()));
        std::thread::sleep(Duration::from_millis(5));
    }
    client.detach();
    let said: Vec<&str> = seen
        .iter()
        .map(|event| match event {
            Event::OrderSubmitted(e) if e.order_client_id == good => "Submitted",
            Event::OrderRejected(e) if e.order_client_id == good => "Rejected",
            _ => "other",
        })
        .collect();
    assert_eq!(
        said,
        ["Submitted", "Rejected"],
        "nothing for the stranger, and the good key's answers name it: {seen:?}"
    );
}

// Here, not in `login`: `crates/vike-ops/tests/venues/submit_age_gate.rs` reads a bridge file not named `*_tests.rs` as
// production, and the `matches!` over `Submit(..)` below would read there as an arm that drops its stamp.
/// The FIRST login is not a retry: what queued behind it is served by the normal loop, exactly as
/// before the retry existed (nothing has refused or timed out anything yet).
#[test]
fn what_queued_behind_the_first_login_is_left_for_the_normal_loop() {
    let (events, mut ingest) = vike_execution::event_channel(8);
    let (tx, rx) = std::sync::mpsc::channel::<ExecutionClientActorCommand>();
    let (_confirm_tx, confirms) = std::sync::mpsc::channel::<ConfirmRequest>();
    let opened = open_session(
        || {
            tx.send(submit("c-first")).expect("the loop holds the receiver");
            Ok(())
        },
        &events,
        &rx,
        &confirms,
        |_| Duration::from_millis(30),
    );
    assert_eq!(opened, Some(()));
    assert!(
        drain_ready(|| ingest.try_recv().ok()).is_empty(),
        "nothing is refused when the first login works"
    );
    assert!(
        matches!(rx.try_recv(), Ok(ExecutionClientActorCommand::Submit(..))),
        "...and the command is still queued"
    );
}

#[path = "execution_tests/login.rs"]
#[cfg(test)]
mod login;

#[path = "execution_tests/closes.rs"]
#[cfg(test)]
mod closes;

#[path = "execution_tests/teaching.rs"]
#[cfg(test)]
mod teaching;

#[path = "execution_tests/subscription.rs"]
#[cfg(test)]
mod subscription;

#[path = "execution_tests/exits.rs"]
#[cfg(test)]
mod exits;

/// **An order signs on its LENT grid, and with none it is refused** (decision 0337 item 4): a buy limit of 1500 at
/// 1.083337 on a lent grid of a 0.00001 tick and a 1000 lot goes out at 1.08333 for 2000 (a buy's limit goes down a
/// tick, never up), two lots of a 1000 base unit;
/// a session thread handed no lender refuses it, nothing sent, the shared `GridNoLender` carried as this venue's
/// `Shared`.
#[test]
fn an_order_signs_on_its_lent_grid_and_with_none_is_refused() {
    use vike_bridge_core::grid_cell::{GridBookLent, lender_of};
    use vike_bridge_core::refusals::RefusalBridgeCoreOrder;
    let lent = vike_model::SymbolProperties {
        tick_size: 0.00001,
        step_size: 1000.0,
        ..Default::default()
    };
    let order = || OrderRequest {
        order_client_id: key("fxcm-grid"),
        venue: Venue::Fxcm,
        symbol: "EURUSD".into(),
        side: 1,
        qty: 1500.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(1.083337),
        ..Default::default()
    };
    let mut req = order();
    super::on_lent_grid(&mut GridBookLent::new(Some(lender_of(lent))), &mut req).expect("lent");
    assert_eq!((req.price, req.qty), (Some(1.08333), 2000.0));
    let lots = super::preflight_request(&req.order_type, req.qty, req.price, 1000.0);
    assert_eq!(lots, Ok(2), "the shim places the lent lot's whole lots");

    let mut unlent = order();
    let why = RefusalBridgeCoreOrder::GridNoLender { symbol: "EURUSD".into() };
    let refused = super::on_lent_grid(&mut GridBookLent::new(None), &mut unlent);
    assert_eq!(refused, Err(crate::refusals::RefusalFxcmOrder::Shared { why }));
    assert_eq!((unlent.price, unlent.qty), (Some(1.083337), 1500.0), "left as it was");
}
