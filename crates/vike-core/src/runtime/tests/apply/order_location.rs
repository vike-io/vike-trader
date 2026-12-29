//! Where the order a cancel names lies (`crate::runtime::apply::modify`'s `OrderLocation`, found by
//! `CoreThread::order_location`), one test a place, `order_location_<place>`. Each finds the place, then sends the single
//! cancel and the one-key batch through the operator's door, each on its own fresh core built the same way
//! ([`cancelled_both_ways`]): the two verbs find one place and send, store and say the same. A test of a place of the
//! core's own also sends a modify, which keeps its own chain of the same stores (`hot/routed.rs`'s `Modify` arm), and
//! asserts the modify acts on the place the finder names; it walks the store's way in and out and asserts no other store
//! holds the key meanwhile ([`stores_holding`]). Every core is built on one fixed id session ([`core_on`]), so two
//! cores built alike mint the same ids and their places, sends and lines compare as they are.

use super::*;
use crate::runtime::apply::modify::OrderLocation;
use crate::runtime::refusals::RefusalCoreOrder;
use crate::runtime::unheld_cancel_tests::{hold, refusals_of, venue_order};
use vike_model::{OrderClientId, OrderStatus, OrderType};
use vike_order_sessions::OrderSessions;

use super::bracket_contingency::{bracket_spec, feed_full_fill};
use super::modify::{canceled, moved, place, remember, stop};

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// A core of one `RecordingClient` engine on `venue`'s `symbol`, on a fixed id session (a fresh one draws a random base,
/// so two cores would mint two names for one order).
fn core_on(venue: Venue, symbol: &str) -> Core {
    let config = CoreConfig {
        order_client_id_session: Some(("W00000000abcd".into(), 0)),
        ..CoreConfig::default()
    };
    core_of(
        engine_on(venue, symbol, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        config,
    )
}

/// The single cancel and the one-key batch of the id `build` names, each through the operator's door (where an unheld
/// cancel is said) on its own fresh core of `build`'s: the place `order_location` finds first, one on both cores, and
/// the two cores after, whose engines were sent the same cancels and whose rings say the same.
fn cancelled_both_ways(build: impl Fn() -> (Core, OrderIdKey)) -> (OrderLocation, [Core; 2]) {
    let [(at, single), (at_batch, batch)] = [false, true].map(|batch| {
        let (mut c, id) = build();
        let at = c.order_location(id);
        let verb = if batch { OrderIntent::CancelBatch(vec![id]) } else { OrderIntent::Cancel(id) };
        c.dispatch(Ingest::Command(Command::Order(verb)));
        (at, c)
    });
    assert_eq!(at, at_batch, "one place on both cores");
    let sent = |c: &Core| {
        (0..=c.hot.extra_engines.len())
            .map(|i| c.engine(i).client.cancels.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(sent(&single), sent(&batch), "both verbs send the same");
    let said = |c: &Core| c.hot.recent.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    assert_eq!(said(&single), said(&batch), "both verbs say the same");
    (at, [single, batch])
}

/// How many of the core's four stores hold `id` (a held exit, a held release, a core-held arm, a working emulated
/// parent), each asked through the helper the other verbs ask it by.
fn stores_holding(c: &Core, id: OrderIdKey) -> usize {
    let arm = c.rare & RARE_EMULATED_ARMS != 0 && c.core_held_arm_named(id).is_some();
    [
        c.held_leg_of_key(id).is_some(),
        c.held_release_of_key(id).is_some(),
        arm,
        c.emulated_parent_of_key(id).is_some(),
    ]
    .into_iter()
    .filter(|&b| b)
    .count()
}

/// `test_core`'s sim bracket, its two exits held: the core and its stop loss.
fn held_exit() -> (Core, OrderIdKey) {
    let mut c = test_core();
    let ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    (c, key(ids[1].as_str()))
}

/// **A held bracket exit lies in `held_orders`**: both verbs drop it off the store and the book and send nothing; a
/// modify edits it in place; once its parent fills it is released to the venue, and is in no store of the core's own
/// then. A history core's verb by number never reaches it (it is in no registry): the verb goes by its key.
#[test]
fn order_location_held_order() {
    let (c, stop_loss) = held_exit();
    let leg = c.number_of_key(None, stop_loss).expect("the exit is numbered");
    assert_eq!(stores_holding(&c, stop_loss), 1, "one store holds it");
    let (at, cores) = cancelled_both_ways(held_exit);
    assert_eq!(at, OrderLocation::HeldOrder(leg));
    for c in &cores {
        let exit = c.name_of_key(stop_loss);
        assert!(
            !c.held_named(&exit) && !c.book_named(&exit),
            "the exit left the store and the book"
        );
        assert!(c.hot.engine.client.cancels.is_empty(), "nothing reaches the venue");
        assert_eq!(c.cold.held_orders.len(), 1, "its sibling stays held");
    }

    let (mut c, stop_loss) = held_exit();
    let modify = OrderIntent::Modify {
        order_client_id: stop_loss,
        new_qty: Some(5.0),
        new_price: None,
        new_trigger_price: None,
    };
    c.apply_intent(modify, 0);
    assert_eq!(c.held_leg_of_key(stop_loss).map(|r| r.qty), Some(5.0), "edited in place");
    assert!(c.hot.engine.client.modifies.is_empty() && c.hot.engine.client.cancels.is_empty());

    let mut c = test_core();
    let ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let stop_loss = key(ids[1].as_str());
    feed_full_fill(&mut c, &ids[0], 1, 2.0, 100.0);
    assert_eq!(stores_holding(&c, stop_loss), 0, "released: in no store of the core's own");
    assert_eq!(c.order_location(stop_loss), OrderLocation::Live { engine: 0, order: stop_loss });

    let mut engine = sim_engine_with(RecordingClient::<OrderSessions>::default());
    engine.registry.free_finished();
    let mut history = core_of(engine, Vec::new(), CoreConfig::default());
    let ids = history.apply_intent(OrderIntent::Bracket(Box::new(bracket_spec())), 0);
    let leg = history.number_named(ids[1].as_str()).expect("the exit is numbered");
    assert!(
        !history.cancel_by_number(leg, vike_model::OrderCancelIntent::Routine),
        "a history core's verb by number takes no held exit"
    );
}

/// A deribit core holding a limit BUY for its release at 5 000: the core and the order.
fn held_release() -> (Core, OrderIdKey) {
    let mut c = core_on(Venue::Deribit, "X");
    let req = OrderRequest {
        venue: Venue::Deribit,
        symbol: "X".into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(100.0),
        release: Some(vike_model::OrderRelease { at: 5_000, price: None }),
        ..Default::default()
    };
    let id = c.apply_intent(OrderIntent::Submit(Box::new(req)), 1_000).pop().expect("an id");
    (c, key(id.as_str()))
}

/// **An order held for its release lies in `held_releases`**: both verbs end it there, sending nothing, register it
/// cancelled (as `crates/vike-core/src/runtime/tests/held_release/holding.rs`'s
/// `a_held_order_is_cancelled_modified_and_mass_cancelled_without_the_venue` asserts of the single cancel), and its
/// release time sends nothing after; a modify edits it in place; its release sends it, and it is in no store of the
/// core's own then.
#[test]
fn order_location_held_release() {
    let (c, id) = held_release();
    let order = c.held_release_of_key(id).expect("held");
    assert_eq!(stores_holding(&c, id), 1, "one store holds it");
    let (at, cores) = cancelled_both_ways(held_release);
    assert_eq!(at, OrderLocation::HeldRelease(order));
    for (mut c, verb) in cores.into_iter().zip(["single", "batch"]) {
        assert!(c.cold.held_releases.is_empty(), "{verb}: ended off the store");
        let status = c.hot.engine.registry.get(&id).map(|m| m.status);
        assert_eq!(status, Some(OrderStatus::Canceled), "{verb}: it ends where its owner hears it");
        c.drive_due_timers(5_000);
        let client = &c.hot.engine.client;
        assert!(
            client.cancels.is_empty() && client.submissions.is_empty(),
            "{verb}: no venue call, at its release neither"
        );
    }

    let (mut c, id) = held_release();
    let modify = OrderIntent::Modify {
        order_client_id: id,
        new_qty: Some(2.0),
        new_price: None,
        new_trigger_price: None,
    };
    c.apply_intent(modify, 1_000);
    assert_eq!(
        c.cold.held_releases.get(order).map(|h| h.request.qty),
        Some(2.0),
        "edited in place"
    );
    assert!(c.hot.engine.client.modifies.is_empty() && c.hot.engine.client.submissions.is_empty());

    let (mut c, id) = held_release();
    c.drive_due_timers(5_000);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "released");
    assert_eq!(stores_holding(&c, id), 0, "released: in no store of the core's own");
    assert_eq!(c.order_location(id), OrderLocation::Live { engine: 0, order: id });
}

/// The operator's reduce-only SELL stop of 2 on polymarket's `X` at 95, under the explicit id `opstop`: a venue with no
/// stop of its own, so the core holds it.
fn op_stop() -> OrderIntent {
    OrderIntent::Submit(Box::new(OrderRequest {
        order_client_id: key("opstop"),
        venue: Venue::Polymarket,
        symbol: "X".into(),
        side: -1,
        qty: 2.0,
        order_type: OrderType::Stop,
        trigger_price: Some(95.0),
        reduce_only: true,
        ..Default::default()
    }))
}

/// A polymarket core over a position of 2 in `X`, its core-held [`op_stop`] armed: the core and the operator's id.
fn armed() -> (Core, OrderIdKey) {
    let mut c = core_on(Venue::Polymarket, "X");
    c.hot.engine.account.positions.insert(
        (
            vike_model::InstrumentKey::new(Venue::Polymarket, "X"),
            vike_model::events::PositionSide::Both,
        ),
        vike_execution::PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
    );
    c.apply_intent(op_stop(), 0);
    (c, key("opstop"))
}

/// **An operator's core-held stop lies in the arm book**, named by its arm id and by the operator's id alike: both
/// verbs disarm it by either name and send nothing; a modify by either name is refused in the arm's words; a second
/// stop under the operator's id is refused (decision 0207), so no second store takes the id.
#[test]
fn order_location_emulated_arm() {
    let (c, op) = armed();
    let arm_id = c.arm_id_named_by("opstop").expect("armed under the operator's id");
    let arm = key(&arm_id);
    assert_eq!(c.order_location(op), OrderLocation::EmulatedArm(arm), "by the operator's id");
    assert_eq!(stores_holding(&c, op), 1, "one store holds it");
    for name in [arm_id.as_str(), "opstop"] {
        let (at, cores) = cancelled_both_ways(|| (armed().0, key(name)));
        assert_eq!(at, OrderLocation::EmulatedArm(arm), "{name}");
        for c in &cores {
            assert!(c.cold.emulated.cond_engine.is_empty(), "{name}: disarmed");
            assert!(c.hot.engine.client.cancels.is_empty(), "{name}: nothing reaches the venue");
            assert!(refusals_of(c, name).is_empty(), "{name}: not said unheld: {:?}", c.hot.recent);
        }

        let (mut c, _) = armed();
        let modify = OrderIntent::Modify {
            order_client_id: key(name),
            new_qty: None,
            new_price: Some(94.0),
            new_trigger_price: None,
        };
        c.apply_intent(modify, 1);
        c.drain_delivered();
        let held = RefusalCoreOrder::ModifyCoreHeldStop { id: name.to_string() };
        let refused = twin_errors(&c, vike_model::events::EventKind::OrderModifyRejected);
        assert!(refused.contains(&Some(held.error_code())), "{name}: {refused:?}");
        assert!(!c.cold.emulated.cond_engine.is_empty(), "{name}: still armed");
    }

    let (mut c, op) = armed();
    c.apply_intent(op_stop(), 1);
    assert_eq!(c.cold.emulated.cond_engine.len(), 1, "a second stop under its id arms nothing");
    assert_eq!(stores_holding(&c, op), 1, "still one store");
}

/// A bybit core working a pegged BUY at the best bid, its one child placed at the first touch: the core and the parent.
fn emulated() -> (Core, OrderIdKey) {
    let mut c = core_on(Venue::Bybit, "BTCUSDT");
    let pegged = OrderRequest {
        venue: Venue::Bybit,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Pegged,
        peg: Some(vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Best, offset: 0.0 }),
        ..Default::default()
    };
    let parent = c.apply_intent(OrderIntent::Submit(Box::new(pegged)), 1_000).pop().expect("an id");
    let pair = vike_model::InstrumentKey::new(Venue::Bybit, "BTCUSDT");
    c.hot.engine.price_board.set_quote(pair, 100.0, 101.0, 1);
    c.drive_emulated(1);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "PREMISE: its child rests");
    (c, key(parent.as_str()))
}

/// **A working emulated parent lies in the emulated book** (decision 0275): both verbs pull its child and end it
/// cancelled, in a registry only then; a modify of it is refused, its child untouched; while it works no other store
/// holds its id.
#[test]
fn order_location_emulated_working() {
    let (c, parent) = emulated();
    let number = c.emulated_parent_of_key(parent).expect("worked");
    let child = c.name_of_key(c.hot.engine.client.submissions[0].order_client_id);
    assert_eq!(stores_holding(&c, parent), 1, "one store holds it");
    let (at, cores) = cancelled_both_ways(emulated);
    assert_eq!(at, OrderLocation::EmulatedWorking(number));
    for c in &cores {
        assert_eq!(
            c.hot.engine.client.cancels,
            vec![child.to_string()],
            "the cancel pulls the child"
        );
        assert!(c.cold.emulated.working.is_empty(), "and ends the parent");
        assert_eq!(stores_holding(c, parent), 0, "in no store of the core's own after");
        let status = c.hot.engine.registry.get(&parent).map(|m| m.status);
        assert_eq!(status, Some(OrderStatus::Canceled), "listed once more, finished");
    }

    let (mut c, parent) = emulated();
    let modify = OrderIntent::Modify {
        order_client_id: parent,
        new_qty: Some(2.0),
        new_price: None,
        new_trigger_price: None,
    };
    c.apply_intent(modify, 1_000);
    let why = vike_execution::emulated::modify_refusal(c.name_of_key(parent).as_str());
    assert_eq!(
        said_notes(&c, &[why.id().word()]),
        [why.error_code()],
        "refused: {:?}",
        c.hot.recent
    );
    assert!(c.hot.engine.client.modifies.is_empty() && c.hot.engine.client.cancels.is_empty());
    assert_eq!(c.emulated_parent_of_key(parent), Some(number), "still worked");
}

/// **A live order lies in its engine's registry**: on a core of two engines, the order on the second is found there
/// and cancelled there alone, by both verbs; a member of a modify chain names the chain's live order, which both
/// cancel; on a history core the place is the same order its verb by number reaches.
#[test]
fn order_location_live() {
    let two_engines = || {
        let bin = engine_on(Venue::User, "BTCUSDT", RecordingClient::<OrderSessions>::default());
        let mut c = test_core_with(RecordingClient::<OrderSessions>::default(), vec![(1.0, bin)]);
        c.apply_intent(OrderIntent::Submit(market_request("on-sim")), 0);
        let mut on_bin = *market_request("on-bin");
        on_bin.venue = Venue::User;
        c.apply_intent(OrderIntent::Submit(Box::new(on_bin)), 0);
        (c, key("on-bin"))
    };
    let (at, cores) = cancelled_both_ways(two_engines);
    assert_eq!(at, OrderLocation::Live { engine: 1, order: key("on-bin") });
    for c in &cores {
        assert!(c.hot.engine.client.cancels.is_empty(), "engine 0 cancels nothing");
        assert_eq!(c.hot.extra_engines[0].1.client.cancels, vec!["on-bin".to_string()]);
    }

    let chain = || {
        let mut c = core_on(Venue::Binance, "BTCUSDT.P");
        let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
        let n = moved(&mut c, 0, &s1, 91_000.0, 10);
        (c, key(s1.as_str()), key(n.as_str()))
    };
    let (_, _, n) = chain();
    let (at, cores) = cancelled_both_ways(|| {
        let (c, s1, _) = chain();
        (c, s1)
    });
    assert_eq!(at, OrderLocation::Live { engine: 0, order: n }, "the chain's live order");
    for c in &cores {
        let last = c.hot.engine.client.cancels.last().cloned();
        assert_eq!(last, Some(c.name_of_key(n).to_string()), "it is cancelled");
    }

    let mut engine = sim_engine_with(RecordingClient::<OrderSessions>::default());
    engine.registry.free_finished();
    let mut history = core_of(engine, Vec::new(), CoreConfig::default());
    let id = history.apply_intent(OrderIntent::Submit(market_request("h-1")), 0).remove(0);
    let order = history.number_named(id.as_str()).expect("numbered");
    let at = history.order_location(key(id.as_str()));
    assert_eq!(at, OrderLocation::Live { engine: 0, order: key(id.as_str()) });
    assert!(
        history.cancel_by_number(order, vike_model::OrderCancelIntent::Routine),
        "by number too"
    );
    assert_eq!(history.hot.engine.client.cancels, vec![id.to_string()]);
}

/// **An order the venue reports and the node holds as an `UnknownOrder` row lies in that row**: both verbs send
/// nothing and say it, naming the row, in the words they always did.
#[test]
fn order_location_held_as_row() {
    let build = || {
        let mut c = core_on(Venue::Bybit, "BTCUSDT");
        let rows = hold(&mut c, vec![venue_order("v-1", "b6ibkrlim")]);
        assert_eq!(rows.len(), 1, "PREMISE: ONE UnknownOrder row");
        (c, key("b6ibkrlim"))
    };
    let (c, _) = build();
    let row = *c.cold.reconcile_alerts.keys().next().expect("the row");
    let (at, cores) = cancelled_both_ways(build);
    assert_eq!(at, OrderLocation::HeldAsRow { engine: 0, head: key("b6ibkrlim"), row });
    for c in &cores {
        assert!(c.hot.engine.client.cancels.is_empty(), "nothing sent");
        let detail = c.cold.reconcile_alerts[&row].detail.clone();
        let named = RefusalCoreOrder::CancelNotHeldRow { row, detail };
        assert_eq!(refusals_of(c, "b6ibkrlim"), [Some(named.error_code())], "said, naming the row");
    }
}

/// **An ended order lies where it ended**: one of no chain is the registry's finished order, which both verbs cancel by
/// sending nothing and saying nothing, as they always did; a member of a chain whose last order ended names that last
/// order, and both verbs say the chain ended.
#[test]
fn order_location_ended() {
    let filled = || {
        let mut c = test_core();
        let id = c.apply_intent(OrderIntent::Submit(market_request("f-1")), 0).remove(0);
        for event in fill_events(&id, "sim", "BTCUSDT", 1, 1.0, 100.0) {
            c.dispatch(Ingest::Event(event));
        }
        (c, key("f-1"))
    };
    let (at, cores) = cancelled_both_ways(filled);
    assert_eq!(at, OrderLocation::Ended { engine: 0, last: key("f-1"), chain: false });
    for c in &cores {
        assert!(c.hot.engine.client.cancels.is_empty(), "nothing sent");
        assert!(refusals_of(c, "f-1").is_empty(), "nothing said");
    }

    let chain = || {
        let mut c = core_on(Venue::Binance, "BTCUSDT.P");
        let s1 = place(&mut c, stop("binance", "BTCUSDT.P", true));
        let n = moved(&mut c, 0, &s1, 91_000.0, 10);
        canceled(&mut c, &n);
        (c, s1, n)
    };
    let (c, s1, n) = chain();
    let sent = c.hot.engine.client.cancels.len();
    let (at, cores) = cancelled_both_ways(|| {
        let (c, s1, _) = chain();
        (c, key(s1.as_str()))
    });
    assert_eq!(at, OrderLocation::Ended { engine: 0, last: key(n.as_str()), chain: true });
    for c in &cores {
        assert_eq!(c.hot.engine.client.cancels.len(), sent, "nothing sent");
        let ended = RefusalCoreOrder::CancelChainEnded { order: s1.clone(), last: n.clone() };
        assert_eq!(refusals_of(c, s1.as_str()), [Some(ended.error_code())], "said");
    }
}

/// **An order the ownership file remembers from before a restart, which no venue pass has adopted yet, lies in that
/// file's entry** (`cold.restored_orders`): both verbs send nothing and say it is not judged yet.
#[test]
fn order_location_not_adopted_yet() {
    let build = || {
        let mut c = core_on(Venue::Binance, "BTCUSDT.P");
        remember(&mut c, &OrderClientId::new("before-1"));
        (c, key("before-1"))
    };
    let (at, cores) = cancelled_both_ways(build);
    assert_eq!(at, OrderLocation::NotAdoptedYet { engine: 0, head: key("before-1") });
    for c in &cores {
        assert!(c.hot.engine.client.cancels.is_empty(), "nothing sent");
        let yet = RefusalCoreOrder::CancelNotHeldYet;
        assert_eq!(refusals_of(c, "before-1"), [Some(yet.error_code())], "said not judged yet");
    }
}

/// **An id nothing holds or remembers is unknown**, on the one engine a core of one has: both verbs send nothing and
/// say it was never placed here.
#[test]
fn order_location_unknown() {
    let (at, cores) = cancelled_both_ways(|| (test_core(), key("typo")));
    assert_eq!(at, OrderLocation::Unknown { engine: 0 });
    for c in &cores {
        assert!(c.hot.engine.client.cancels.is_empty(), "nothing sent");
        let unknown = RefusalCoreOrder::CancelNotHeldUnknown;
        assert_eq!(refusals_of(c, "typo"), [Some(unknown.error_code())], "said");
    }
}
