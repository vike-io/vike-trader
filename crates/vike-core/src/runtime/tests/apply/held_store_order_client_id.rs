//! **An explicit order client id is free only when NO store of the node holds it** (decision 0207's amendment of
//! 2026-11-26). Every verb that brings an id of its own (a `Submit`, a submit batch's leg, an order-list leg, a
//! combo, a reduce-only stop the core holds itself) is refused, in words that name the holder, when the id is held
//! by a store no engine registry is: a bracket exit held until its entry fills (and, separately, a leg of the
//! contingency book), an order held for its release, a working emulated parent, a core-held stop (its arm id, the
//! operator's own id the arm keeps beside it, that id after its stop fired), an id of the core's own arm-id form. The
//! holder is left exactly as it was, nothing is sent and nothing is armed. One predicate answers for every verb
//! (`CoreThread::core_holds_key`, asked by `refuse_explicit_order_client_id` and by `order_key_in_use`); a bracket's
//! stem and the modify successor have their own cells below.
//!
//! # The defect these gate (D12)
//!
//! A plain `Submit` asked the registry, the late-retry memory and `held_releases` only, so the id of a held bracket
//! exit passed: the operator's fill then read as the exit's (its OCO sibling went), the exit's release registered
//! over the operator's order and the gatewayhub's dedup dropped it as a repeat, leaving a filled entry without its
//! stop. The id of a working emulated parent or of a core-held stop's arm passed every verb, and `cancel <id>` then
//! ended the wrong one (on the arm: the protective stop). A core-held reduce-only stop was armed BEFORE its explicit id
//! was asked and dropped it, so a retry of the same command armed a second stop.

use super::*;
use crate::runtime::unheld_cancel_tests::refusals_of;
use vike_execution::Command;
use vike_model::Venue;
use vike_model::events::PositionSide;
use vike_model::orders::client_id::{
    OrderClientIdAccountCode, OrderClientIdGenerator, OrderClientIdLegRole, OrderClientIdPlan,
    OrderClientIdShape, OrderClientIdSource, OrderClientIdStem, OrderClientIdStrategyCode,
    OrderIdKey,
};
use vike_model::{OrderStatus, OrderType, TimeInForce};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// Where the core holds an order that is in no engine registry (or holds an id no order may take).
#[derive(Clone, Copy, Debug)]
enum Store {
    /// A bracket's stop-loss, held until its entry fills (`held_orders`, its link in `contingency`).
    HeldExit,
    /// A held leg in `held_orders` alone (no `contingency` link): the `held_orders` clause on its own.
    HeldOnly,
    /// A bracket's ENTRY: a leg of the `contingency` book, in the registry still unanswered (`INITIALIZED`), so only
    /// the `contingency` clause refuses a submit's in-flight-exempt check.
    ContingencyLeg,
    /// An order held for its release time (`held_releases`).
    HeldRelease,
    /// A working emulated parent, a chase its venue does not hold (`emulated.working`).
    Emulated,
    /// A core-held reduce-only stop, named by its arm id (`emulated.cond_engine`).
    StopArm,
    /// The same stop, named by the explicit id the operator armed it under.
    StopOperatorId,
    /// That explicit id after its stop FIRED: spent for the node's life (`spent_order_client_ids`).
    SpentOperatorId,
    /// An id of the form the core mints its arms in, `{session}a{n}`, never minted (`is_core_arm_key`).
    ArmIdForm,
}

const STORES: [Store; 9] = [
    Store::HeldExit,
    Store::HeldOnly,
    Store::ContingencyLeg,
    Store::HeldRelease,
    Store::Emulated,
    Store::StopArm,
    Store::StopOperatorId,
    Store::SpentOperatorId,
    Store::ArmIdForm,
];

/// The verbs that bring an order client id of their own to the core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verb {
    Submit,
    BatchLeg,
    ListLeg,
    Combo,
    /// A reduce-only stop on polymarket, whose row rests none: the core would hold it itself.
    CoreHeldStop,
}

const VERBS: [Verb; 5] =
    [Verb::Submit, Verb::BatchLeg, Verb::ListLeg, Verb::Combo, Verb::CoreHeldStop];

/// One core holding one order (or one spent id) in a store, with what a test needs to aim a verb at it.
struct Held {
    core: Core,
    /// The id the operator would type.
    id: String,
    venue: &'static str,
    symbol: &'static str,
    /// Who holds it, as the refusal names it, for a verb on `venue`'s engine.
    holder: Holder,
    /// …and for the core-held stop, which lands on polymarket's engine (another registry for most stores).
    holder_for_stop: Holder,
}

/// The refusal that names a holder of the id: `vike_model::RefusalOrderClientId`'s variant, of the id.
type Holder = fn(OrderClientId) -> vike_model::RefusalOrderClientId;

impl Held {
    /// Whether the store still holds the order (or the id), as it held it.
    fn still_held(&self, store: Store) -> bool {
        let c = &self.core;
        let id = &oid(&self.id);
        match store {
            Store::HeldExit => c.held_named(id) && c.book_held_named(id),
            Store::HeldOnly => c.held_named(id) && !c.book_named(id),
            Store::ContingencyLeg => {
                c.book_named(id)
                    && !c.held_named(id)
                    && c.hot
                        .engine
                        .registry
                        .get(&vike_order_sessions::test_support::key(id.as_str()))
                        .map(|o| o.status)
                        == Some(OrderStatus::Initialized)
            }
            Store::HeldRelease => c.held_release_number(id).is_some(),
            Store::Emulated => c.emulated_parent_named(id).is_some(),
            Store::StopArm => c.arm_route(self.id.as_str()).is_some(),
            Store::StopOperatorId => c.arm_id_named_by(id.as_str()).is_some(),
            Store::SpentOperatorId => {
                c.spent_named(id.as_str()) && c.arm_id_named_by(id.as_str()).is_none()
            }
            Store::ArmIdForm => {
                c.is_core_arm_key(vike_order_sessions::test_support::key(id.as_str()))
                    && c.cold.emulated.cond_engine.is_empty()
            }
        }
    }

    /// Every order any engine's client was sent.
    fn sent(&self) -> usize {
        self.core.hot.engine.client.submissions.len()
            + self
                .core
                .hot
                .extra_engines
                .iter()
                .map(|(_, e)| e.client.submissions.len())
                .sum::<usize>()
    }
}

/// The operator's `submit polymarket X sell 1 --type stop --trigger 90 --reduce-only [--order-client-id <id>]`:
/// polymarket's row has no stop, so the core holds it.
fn core_held_stop(order_client_id: &str) -> Box<OrderRequest> {
    Box::new(OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Polymarket,
        symbol: "X".into(),
        side: -1,
        qty: 1.0,
        order_type: OrderType::Stop,
        trigger_price: Some(90.0),
        reduce_only: true,
        ..Default::default()
    })
}

fn polymarket() -> Core {
    core_of(
        engine_on(Venue::Polymarket, "X", RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig::default(),
    )
}

/// A core over `primary` and polymarket's engine, where a core-held stop lands.
fn beside_polymarket(primary: Engine<RecordingClient<OrderSessions>>) -> Core {
    core_of(
        primary,
        vec![(1.0, engine_on(Venue::Polymarket, "X", RecordingClient::<OrderSessions>::default()))],
        CoreConfig::default(),
    )
}

/// Polymarket's position in `X`, as the core's own book holds it.
fn set_position(c: &mut Core, size: f64) {
    let key =
        (vike_model::InstrumentKey::new(vike_model::Venue::Polymarket, "X"), PositionSide::Both);
    let book = &mut c.engine_mut(0).account.positions;
    if size == 0.0 {
        book.shift_remove(&key);
    } else {
        book.insert(
            key,
            vike_execution::PositionEntry { size, average_price: 100.0, ..Default::default() },
        );
    }
}

fn sim_bracket() -> vike_model::OrderBracket {
    vike_model::OrderBracket {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    }
}

const PARENT: Holder = |order| vike_model::RefusalOrderClientId::HeldByLeg { order };
const STOP: Holder = |order| vike_model::RefusalOrderClientId::HeldByStop { order };

/// A core holding one order (or one spent id) in `store`.
fn holding(store: Store) -> Held {
    let held =
        |core: Core, id: String, venue: &'static str, symbol: &'static str, holder: Holder| Held {
            core,
            id,
            venue,
            symbol,
            holder,
            holder_for_stop: holder,
        };
    match store {
        Store::HeldExit | Store::ContingencyLeg => {
            let mut core =
                beside_polymarket(sim_engine_with(RecordingClient::<OrderSessions>::default()));
            let legs = core.apply_intent(OrderIntent::Bracket(Box::new(sim_bracket())), 0);
            match store {
                Store::HeldExit => held(core, legs[1].to_string(), "sim", "BTCUSDT", PARENT),
                _ => Held {
                    holder: |order| vike_model::RefusalOrderClientId::UsedByLiveOrder {
                        order,
                        status: "INITIALIZED",
                    },
                    ..held(core, legs[0].to_string(), "sim", "BTCUSDT", PARENT)
                },
            }
        }
        Store::HeldOnly => {
            let mut core =
                beside_polymarket(sim_engine_with(RecordingClient::<OrderSessions>::default()));
            let req = OrderRequest {
                order_client_id: key("heldonly1"),
                venue: vike_model::Venue::Sim,
                symbol: "BTCUSDT".into(),
                side: -1,
                qty: 1.0,
                order_type: OrderType::Stop,
                trigger_price: Some(95.0),
                ..Default::default()
            };
            let n = core.numbered(vike_order_sessions::test_support::name(req.order_client_id));
            core.cold.held_orders.with(&mut core.rare, |s| s.insert(n, req));
            held(core, "heldonly1".into(), "sim", "BTCUSDT", PARENT)
        }
        Store::HeldRelease => {
            let mut core = beside_polymarket(engine_on(
                Venue::Deribit,
                "X",
                RecordingClient::<OrderSessions>::default(),
            ));
            let req = OrderRequest {
                venue: vike_model::Venue::Deribit,
                symbol: "X".into(),
                side: 1,
                qty: 1.0,
                order_type: OrderType::Limit,
                price: Some(100.0),
                release: Some(vike_model::OrderRelease { at: 5_000, price: None }),
                ..Default::default()
            };
            let id =
                core.apply_intent(OrderIntent::Submit(Box::new(req)), 1_000).pop().expect("held");
            held(core, id.into(), "deribit", "X", |order| {
                vike_model::RefusalOrderClientId::HeldForRelease { order }
            })
        }
        Store::Emulated => {
            let mut core = beside_polymarket(engine_on(
                Venue::Bybit,
                "BTCUSDT",
                RecordingClient::<OrderSessions>::default(),
            ));
            let req = OrderRequest {
                venue: vike_model::Venue::Bybit,
                symbol: "BTCUSDT".into(),
                side: 1,
                qty: 1.0,
                order_type: OrderType::Pegged,
                peg: Some(vike_model::OrderPeg {
                    anchor: vike_model::OrderPegAnchor::Best,
                    offset: 0.0,
                }),
                ..Default::default()
            };
            let id =
                core.apply_intent(OrderIntent::Submit(Box::new(req)), 1_000).pop().expect("armed");
            held(core, id.into(), "bybit", "BTCUSDT", |order| {
                vike_model::RefusalOrderClientId::HeldByEmulated { order }
            })
        }
        Store::StopArm => {
            let mut core = polymarket();
            assert!(core.apply_intent(OrderIntent::Submit(core_held_stop("")), 0).is_empty());
            let id = core.armed_ids().into_iter().next().expect("the stop is armed");
            held(core, id, "polymarket", "X", STOP)
        }
        Store::StopOperatorId => {
            let mut core = polymarket();
            assert!(
                core.apply_intent(OrderIntent::Submit(core_held_stop("opstop1")), 0).is_empty()
            );
            held(core, "opstop1".into(), "polymarket", "X", STOP)
        }
        Store::SpentOperatorId => {
            let mut core = polymarket();
            core.apply_intent(OrderIntent::Submit(core_held_stop("opspent1")), 0);
            // no position: the fire drops itself, and the arm is spent either way
            core.fire_conditionals_at_price("polymarket", "X", 89.0, 1);
            held(core, "opspent1".into(), "polymarket", "X", |order| {
                vike_model::RefusalOrderClientId::HeldBySpentStop { order }
            })
        }
        Store::ArmIdForm => {
            let core = polymarket();
            let id = format!("{}a99", core.hot.order_client_id_gen.session_str());
            held(core, id, "polymarket", "X", |order| {
                vike_model::RefusalOrderClientId::HeldByArmIdForm { order }
            })
        }
    }
}

/// A plain limit BUY of 1 at 100 on `venue`'s `symbol` under `order_client_id`.
fn limit_on(venue: &str, symbol: &str, order_client_id: &str) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::from_word(venue).expect("a venue word"),
        symbol: symbol.into(),
        side: 1,
        qty: 1.0,
        order_type: OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    }
}

/// `verb` carrying `id` on `venue`'s `symbol` (the core-held stop on polymarket's); what the core returned.
fn send(c: &mut Core, verb: Verb, venue: &str, symbol: &str, id: &str) -> Vec<OrderClientId> {
    let intent = match verb {
        Verb::Submit => OrderIntent::Submit(Box::new(limit_on(venue, symbol, id))),
        Verb::BatchLeg => OrderIntent::SubmitBatch(vec![limit_on(venue, symbol, id)]),
        Verb::ListLeg => {
            // An OCO pair whose second leg names the held id; the first is new.
            let leg = |price: f64, other: usize, order_client_id: &str| vike_model::OrderListLeg {
                side: 1,
                qty: 1.0,
                order_type: OrderType::Limit,
                price: Some(price),
                trigger_price: None,
                trail: None,
                reduce_only: false,
                time_in_force: TimeInForce::Gtc,
                parent: None,
                contingency: Some(vike_model::ContingencyType::Oco),
                linked: vec![other],
                order_client_id: Some(key(order_client_id)),
            };
            OrderIntent::OrderList(Box::new(vike_model::OrderList {
                venue: Venue::from_word(venue).expect("a roster venue"),
                symbol: symbol.into(),
                legs: vec![leg(95.0, 1, "freshleg0"), leg(90.0, 0, id)],
                account: None,
            }))
        }
        Verb::Combo => {
            let leg = |symbol: String, ratio| vike_model::OrderComboLeg {
                symbol: symbol.into(),
                ratio,
                limit: None,
            };
            OrderIntent::Combo(Box::new(vike_model::OrderCombo {
                venue: Venue::from_word(venue).expect("a roster venue"),
                side: 1,
                qty: 1.0,
                legs: vec![leg(format!("{symbol}-A"), 1), leg(format!("{symbol}-B"), -1)],
                net_limit: Some(0.01),
                time_in_force: TimeInForce::Gtc,
                account: None,
                order_client_id: Some(key(id)),
            }))
        }
        Verb::CoreHeldStop => OrderIntent::Submit(core_held_stop(id)),
    };
    c.apply_intent(intent, 2_000)
}

/// **THE MATRIX: every verb x every store.** The id is refused, nothing reaches a venue, nothing is armed, the store
/// still holds its order, and the ring names the holder in the single submit's sentence (a group adds its own line).
///
/// ⚠ KILL PROOF: delete any one clause of `CoreThread::core_holds_keyed` (`held_orders`, `contingency`, the emulated
/// parents, the arms, the spent ids) or `is_core_arm_key` from `core_holds_key`, and that store's `Submit`, batch and
/// stop cells go through; move `lower_submit`'s explicit-id check below `arm_core_held_stop`, and the stop column
/// arms a second holder of every id but the registry's.
#[test]
fn every_verb_that_brings_its_own_id_is_refused_when_any_store_of_the_node_holds_it() {
    let mut failures: Vec<String> = Vec::new();
    for store in STORES {
        for verb in VERBS {
            let mut held = holding(store);
            assert!(held.still_held(store), "premise {store:?}: the order is held");
            let (sent, armed) = (held.sent(), held.core.cold.emulated.cond_engine.len());
            let id = held.id.clone();
            let returned = send(&mut held.core, verb, held.venue, held.symbol, &id);
            let holder =
                if verb == Verb::CoreHeldStop { held.holder_for_stop } else { held.holder };
            let refusal = holder(oid(&id));
            let named = said(&held.core).contains(&refusal.error_code());
            let venue = Venue::from_word(held.venue).expect("a roster venue");
            let whole = match verb {
                Verb::Submit | Verb::BatchLeg | Verb::CoreHeldStop => true,
                Verb::ListLeg => said(&held.core).contains(
                    &NoteCoreOrder::ListOrderIdInUse {
                        legs: 2,
                        venue,
                        symbol: held.symbol.into(),
                        order: oid(&id),
                    }
                    .error_code(),
                ),
                Verb::Combo => said(&held.core).contains(
                    &NoteCoreOrder::ComboOrderIdInUse { venue, order: oid(&id) }.error_code(),
                ),
            };
            let ok = !returned.contains(&oid(&id))
                && held.sent() == sent
                && held.core.cold.emulated.cond_engine.len() == armed
                && held.still_held(store)
                && named
                && whole;
            if !ok {
                failures.push(format!(
                    "{store:?} x {verb:?}: returned {returned:?}, sent {} more, armed {} more, still held {}, \
                     said {named}, refused whole {whole}; ring {:?}",
                    held.sent() as i64 - sent as i64,
                    held.core.cold.emulated.cond_engine.len() as i64 - armed as i64,
                    held.still_held(store),
                    held.core.hot.recent.iter().collect::<Vec<_>>()
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} cell(s) not refused:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// **G4: a core-held stop asks its explicit id BEFORE it is armed.** An id the routed engine holds answered is the
/// reuse it always was: the stop is refused in that order's words and nothing is armed.
#[test]
fn a_core_held_stop_whose_explicit_id_an_answered_order_carries_arms_nothing() {
    let mut c = polymarket();
    let placed =
        c.apply_intent(OrderIntent::Submit(Box::new(limit_on("polymarket", "X", "used1"))), 0);
    assert_eq!(placed, vec!["used1"]);
    accept(&mut c, &oid("used1"));

    assert!(c.apply_intent(OrderIntent::Submit(core_held_stop("used1")), 0).is_empty());

    assert!(c.cold.emulated.cond_engine.is_empty(), "nothing was armed: {:?}", c.hot.recent);
    let used = vike_model::RefusalOrderClientId::UsedByLiveOrder {
        order: oid("used1"),
        status: "ACCEPTED",
    };
    assert!(said(&c).contains(&used.error_code()), "{:?}", c.hot.recent);
}

/// **…and an UNANSWERED one too**: the in-flight exemption is a submit's retry of its own order, and a stop the core
/// holds is never that, so a stop under the id of an order the venue has not answered yet arms nothing either.
#[test]
fn a_core_held_stop_whose_explicit_id_an_unanswered_order_carries_arms_nothing() {
    let mut c = polymarket();
    let placed =
        c.apply_intent(OrderIntent::Submit(Box::new(limit_on("polymarket", "X", "inflight1"))), 0);
    assert_eq!(placed, vec!["inflight1"]);

    assert!(c.apply_intent(OrderIntent::Submit(core_held_stop("inflight1")), 0).is_empty());

    assert!(c.cold.emulated.cond_engine.is_empty(), "nothing was armed: {:?}", c.hot.recent);
    let used = vike_model::RefusalOrderClientId::UsedByLiveOrder {
        order: oid("inflight1"),
        status: "INITIALIZED",
    };
    assert!(said(&c).contains(&used.error_code()), "{:?}", c.hot.recent);
}

/// **G4: a retry of a core-held stop under the same explicit id is refused and arms nothing** (option Б: the arm
/// keeps the operator's id beside its own arm id). Before, the arm dropped the id and the retry armed a second stop.
#[test]
fn a_repeat_of_a_core_held_stop_with_its_explicit_id_is_refused_and_arms_one_stop() {
    let mut c = polymarket();
    assert!(c.apply_intent(OrderIntent::Submit(core_held_stop("op1")), 0).is_empty());
    assert_eq!(c.cold.emulated.cond_engine.len(), 1, "premise: armed");

    assert!(c.apply_intent(OrderIntent::Submit(core_held_stop("op1")), 0).is_empty());

    assert_eq!(c.cold.emulated.cond_engine.len(), 1, "one stop, not two: {:?}", c.hot.recent);
    assert!(said(&c).contains(&STOP(oid("op1")).error_code()), "{:?}", c.hot.recent);
}

/// **G4: `cancel <the operator's id>` disarms the stop the operator armed under it**, as `cancel <arm id>` does,
/// through the operator's own command path: the cancel is not called "unheld" first (`report_unheld_cancel`), nothing
/// reaches the venue, and the id stays spent.
///
/// ⚠ KILL PROOF: drop the `arm_named_by` resolution from `core_held_arm_named`, which `order_location` asks for the
/// cancel and for `report_unheld_cancel` alike, and the dispatch says "cancel NOT sent" and the stop stays armed.
#[test]
fn a_cancel_by_the_operators_id_disarms_the_core_held_stop() {
    let mut c = polymarket();
    assert!(c.apply_intent(OrderIntent::Submit(core_held_stop("op1")), 0).is_empty());
    let arm_id = c.armed_ids().into_iter().next().expect("armed");
    let ring = c.hot.recent.len();
    c.report_unheld_cancel(&OrderIntent::Cancel(key("op1")));
    assert_eq!(
        c.hot.recent.len(),
        ring,
        "an armed stop's operator id is not an unheld row: nothing is said"
    );

    c.dispatch(Ingest::Command(Command::Order(OrderIntent::Cancel(key("op1")))));

    assert!(c.cold.emulated.cond_engine.is_empty(), "disarmed: {:?}", c.hot.recent);
    assert!(c.cold.emulated.order_emulation_arms.values().all(|b| b.is_empty()), "out of its book");
    assert!(c.hot.engine.client.cancels.is_empty(), "nothing went to the venue");
    assert!(refusals_of(&c, "op1").is_empty(), "the cancel is refused nowhere: {:?}", c.hot.recent);
    let disarmed = NoteCoreConditional::Disarmed { arm: oid(&arm_id) };
    let said = said_notes(&c, &[disarmed.id().word()]);
    assert_eq!(said, [disarmed.error_code()], "{:?}", c.hot.recent);
    assert!(!c.arms_tied(), "the tie left with its arm");
    assert!(c.spent_named("op1"), "…and the id stays spent");
}

/// The tie is LISTED: the published stop and the emulated row name the operator's id beside the arm id (`None` for a
/// stop armed with none), and the arm note says the stop is cancelled by either.
#[test]
fn the_operators_id_is_listed_beside_the_arm_and_named_in_its_note() {
    let mut c = polymarket();
    c.apply_intent(OrderIntent::Submit(core_held_stop("op1")), 0);
    c.apply_intent(OrderIntent::Submit(core_held_stop("")), 0);

    let mut named: Vec<Option<OrderIdKey>> =
        c.core_held_stop_views().into_iter().map(|s| s.order_client_id).collect();
    named.sort();
    assert_eq!(named, vec![None, Some(key("op1"))]);
    let mut rows: Vec<Option<OrderIdKey>> =
        c.emulated_views().into_iter().map(|e| e.order_client_id).collect();
    rows.sort();
    assert_eq!(rows, vec![None, Some(key("op1"))], "the emulated rows carry it too");
    let by_op1 = NoteCoreHeldStopTerm::CancelByIdOrNamed { named: oid("op1") };
    let by_op1 = vike_errors::ParamValue::error(by_op1.error_code());
    let armed = said_notes(&c, &[NoteCoreHeldStopArmId::Armed.word()]);
    assert!(armed.iter().any(|n| n.params().contains(&by_op1)), "{:?}", c.hot.recent);
}

/// The tie survives a RESTORE: an arm the `Snapshot` carries with the operator's id comes back tied and the id
/// spent, so a repeat of the id is refused and `cancel <it>` disarms the restored stop.
#[test]
fn a_restored_core_held_stop_keeps_the_operators_id() {
    let mut terms = vike_journal::OrderEmulationRecord::of_arm(
        Venue::Polymarket,
        "X".into(),
        &{
            let mut o = vike_model::OrderResting::new(vike_model::OrderKind::Stop, -1, 1.0);
            o.price = Some(90.0);
            o
        },
        None,
        true,
    );
    terms.order_client_id = Some(vike_order_sessions::test_support::key("op1"));
    let arm = vike_journal::JournalSnapshotOrderEmulationArm {
        arm_id: vike_order_sessions::test_support::key("cafef00da0"),
        terms,
        route_key: None,
        mount_id: None,
    };
    let mut c = core_of(
        engine_on(Venue::Polymarket, "X", RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig { order_emulation_arms: vec![arm], ..CoreConfig::default() },
    );
    assert_eq!(c.arm_id_named_by("op1").as_deref(), Some("cafef00da0"), "restored tied");
    assert!(c.spent_named("op1"), "…and spent");

    assert!(c.apply_intent(OrderIntent::Submit(core_held_stop("op1")), 0).is_empty());
    assert_eq!(
        c.cold.emulated.cond_engine.len(),
        1,
        "the repeat armed nothing: {:?}",
        c.hot.recent
    );
    c.apply_intent(OrderIntent::Cancel(key("op1")), 0);
    assert!(c.cold.emulated.cond_engine.is_empty(), "cancel by the operator's id disarmed it");
}

/// **Item 4 of the review: an arm held for an account that has not started yet** (`late_join.rs`'s
/// `AwaitingRestore::arms`) sits in no book, yet its operator's id is spent at the boot, so no order takes it while
/// the arm waits.
///
/// ⚠ KILL PROOF: drop the spend of `assemble_core`'s `restored_order_client_ids` and the submit below is placed.
#[test]
fn an_arm_waiting_for_its_account_keeps_its_operators_id_spent() {
    let mut terms = vike_journal::OrderEmulationRecord::of_arm(
        Venue::Ig,
        "X".into(),
        &{
            let mut o = vike_model::OrderResting::new(vike_model::OrderKind::Stop, -1, 1.0);
            o.price = Some(90.0);
            o
        },
        None,
        true,
    );
    terms.order_client_id = Some(vike_order_sessions::test_support::key("opwait1"));
    let arm = vike_journal::JournalSnapshotOrderEmulationArm {
        arm_id: vike_order_sessions::test_support::key("cafef00da0"),
        terms,
        route_key: None,
        mount_id: None,
    };
    let mut c = core_of(
        engine_on(Venue::Polymarket, "X", RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig {
            not_running: vec![vike_execution::ArmingNotRunningView {
                account: vike_model::accounts::account_keys::AccountNamed::of(
                    "ig",
                    vike_model::accounts::account_keys::AccountLabel::Default,
                ),
                tier: None,
                reason: "venue unreachable".to_string(),
                block: Some(vike_model::ArmingBlock::VenueUnreachable),
                refusal_id: None,
            }],
            order_emulation_arms: vec![arm],
            ..CoreConfig::default()
        },
    );
    assert_eq!(c.cold.awaiting.arms.len(), 1, "premise: the arm waits for its account");
    assert!(c.cold.emulated.cond_engine.is_empty(), "premise: in no book");

    let placed =
        c.apply_intent(OrderIntent::Submit(Box::new(limit_on("polymarket", "X", "opwait1"))), 0);

    assert!(placed.is_empty(), "refused: {:?}", c.hot.recent);
    assert!(c.hot.engine.client.submissions.is_empty());
}

/// A FIRED stop is spent and so is the operator's id: an order client id names one order for the node's life, as a
/// finished order's does, so a plain order under it is refused after the fire too (a replay core from any later
/// `Snapshot` holds it in `recent_order_client_ids`, so it refuses the same).
#[test]
fn a_fired_core_held_stops_operator_id_stays_spent() {
    let mut c = polymarket();
    c.apply_intent(OrderIntent::Submit(core_held_stop("op1")), 0);
    c.fire_conditionals_at_price("polymarket", "X", 89.0, 1);
    assert!(c.cold.emulated.cond_engine.is_empty(), "premise: the stop fired (or dropped itself)");
    assert!(!c.arms_tied(), "its tie went with its arm");

    let placed =
        c.apply_intent(OrderIntent::Submit(Box::new(limit_on("polymarket", "X", "op1"))), 2);
    assert!(placed.is_empty(), "{:?}", c.hot.recent);
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing sent");
}

/// **A RE-ARMED stop keeps the operator's id** (option Б: the re-armed stop is the same logical stop): a fire whose
/// close the venue refused is armed again under a new arm id, tied to the same operator id, so `cancel <it>` disarms
/// the re-armed stop.
///
/// ⚠ KILL PROOF: arm the re-arm with no id (`rearm_core_held_stop` passing `None`) and the cancel below disarms
/// nothing; forget the tie at the fire as the arm map does (`forget_arm`) and so does the fired stop's record.
#[test]
fn a_re_armed_stop_keeps_the_operators_id_and_its_cancel() {
    let mut c = polymarket();
    set_position(&mut c, 1.0);
    c.apply_intent(OrderIntent::Submit(core_held_stop("opre1")), 0);
    let first = c.arm_id_named_by("opre1").expect("tied");
    c.fire_conditionals_at_price("polymarket", "X", 89.0, 1);
    let close = c.hot.engine.client.submissions.last().expect("the close was sent").order_client_id;
    assert_eq!(c.arm_id_named_by("opre1"), None, "spent at the fire");
    let mo = c.engine_mut(0).registry.get_mut(&close).expect("registered");
    mo.status = OrderStatus::Rejected;

    c.sweep_core_held_stops(15_000);

    let again = c.arm_id_named_by("opre1").expect("re-armed and tied again");
    assert_ne!(again, first, "a new arm id");
    assert!(c.arm_route(&again).is_some());
    c.apply_intent(OrderIntent::Cancel(key("opre1")), 16_000);
    assert!(
        c.cold.emulated.cond_engine.is_empty(),
        "the re-armed stop is disarmed by the operator's id"
    );
    assert!(c.hot.engine.client.cancels.is_empty(), "nothing went to the venue");
}

/// **A cancel INSIDE THE FIRE WINDOW** (after the fire, before the sweep judges its close): the stop has no arm to
/// disarm, yet the cancel names it, by the operator's id or by the spent arm id. It withdraws the re-arm
/// (`withdraw_fired_stop`), says so in the stop's words and never that the id was never placed here, and the sweep
/// re-arms nothing when the close fails. A one-id cancel BATCH does the same: both verbs find the place through one
/// finder (`order_location`).
///
/// ⚠ KILL PROOF: drop the `withdraw_fired_stop` call from the `Cancel` arm (or from the `CancelBatch` arm's side
/// steps) and the sweep re-arms the stop behind the operator's cancel; drop the fired-stop match from
/// `report_unheld_cancel_of` and the dispatch refuses the cancel (an `OrderCancelRejected`, `refusals_of`).
#[test]
fn a_cancel_between_a_fire_and_its_re_arm_withdraws_the_re_arm() {
    for (by_arm_id, batch) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut c = polymarket();
        set_position(&mut c, 1.0);
        c.apply_intent(OrderIntent::Submit(core_held_stop("opfw1")), 0);
        let arm = c.arm_id_named_by("opfw1").expect("tied");
        c.fire_conditionals_at_price("polymarket", "X", 89.0, 1);
        assert_eq!(c.cold.fired_stops.len(), 1, "premise: the fired stop is watched");
        assert!(
            c.rare & crate::runtime::core_thread::RARE_FIRED_STOPS != 0,
            "the watch sets its bit"
        );
        let id = if by_arm_id { arm.clone() } else { "opfw1".to_string() };
        let cancel = if batch {
            OrderIntent::CancelBatch(vec![key(&id)])
        } else {
            OrderIntent::Cancel(key(&id))
        };

        c.dispatch(Ingest::Command(Command::Order(cancel)));

        assert!(c.cold.fired_stops.is_empty(), "{id} (batch {batch}): the re-arm is withdrawn");
        assert_eq!(
            c.rare & crate::runtime::core_thread::RARE_FIRED_STOPS,
            0,
            "{id}: and its bit cleared"
        );
        assert!(
            refusals_of(&c, &id).is_empty(),
            "{id}: the cancel is refused nowhere: {:?}",
            c.hot.recent
        );
        let close =
            c.hot.engine.client.submissions.last().expect("the close was sent").order_client_id;
        let withdrawn = crate::runtime::NoteCoreHeldStop::Withdrawn {
            id: id.as_str().into(),
            arm: arm.as_str().into(),
            venue: Venue::Polymarket,
            symbol: vike_marketdata::Symbol::new("X"),
            close: crate::runtime::NoteCoreHeldClose::VenuesOrder {
                closes: vike_errors::List::texts([c.name_of_key(close)]),
            },
        };
        assert_eq!(
            crate::runtime::test_support::said_times(&c, withdrawn.error_code()),
            1,
            "{id}: {:?}",
            c.hot.recent
        );
        c.engine_mut(0).registry.get_mut(&close).expect("registered").status =
            OrderStatus::Rejected;
        c.sweep_core_held_stops(15_000);
        assert!(c.cold.emulated.cond_engine.is_empty(), "{id}: no re-arm after the cancel");
    }
}

/// **`forget_arm` at the sweep's clear**: a stop whose position went away is cleared, and its tie with it.
#[test]
fn the_sweeps_clear_forgets_the_operators_tie() {
    let mut c = polymarket();
    set_position(&mut c, 1.0);
    c.apply_intent(OrderIntent::Submit(core_held_stop("opclr1")), 0);
    set_position(&mut c, 0.0);

    c.sweep_core_held_stops(1_000);

    assert!(c.cold.emulated.cond_engine.is_empty(), "cleared: {:?}", c.hot.recent);
    assert!(!c.arms_tied(), "…and its tie");
    assert!(c.spent_named("opclr1"), "the id stays spent");
}

/// **`forget_arm` at both branches of `clear_conditional_scope`**: the venue-wide clear and the narrowed one.
#[test]
fn both_scope_clears_forget_the_operators_tie() {
    for narrowed in [false, true] {
        let mut c = polymarket();
        c.apply_intent(OrderIntent::Submit(core_held_stop("opscope1")), 0);
        if narrowed {
            c.clear_conditional_scope(Some(vike_model::Venue::Polymarket), None, Some(&[0]), None);
        } else {
            c.clear_conditional_scope(None, None, None, None);
        }
        assert!(c.cold.emulated.cond_engine.is_empty(), "narrowed {narrowed}: cleared");
        assert!(!c.arms_tied(), "narrowed {narrowed}: and its tie");
    }
}

/// A MODIFY naming the operator's id is refused in the arm's words (`modify_resting` resolves the tie), never handed
/// to the engine as an unknown order.
#[test]
fn a_modify_by_the_operators_id_is_refused_in_the_stops_words() {
    let mut c = polymarket();
    c.apply_intent(OrderIntent::Submit(core_held_stop("opmod1")), 0);

    c.apply_intent(
        OrderIntent::Modify {
            order_client_id: key("opmod1"),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: Some(91.0),
        },
        1,
    );

    c.drain_delivered();
    let held =
        crate::runtime::refusals::RefusalCoreOrder::ModifyCoreHeldStop { id: "opmod1".to_string() };
    let refused = twin_errors(&c, vike_model::events::EventKind::OrderModifyRejected);
    assert!(
        refused.contains(&Some(held.error_code())),
        "a stop this node holds itself: {refused:?}"
    );
}

/// A BRACKET's stem whose leg a core-held store holds is in use (`stem_in_use` asks `order_key_in_use`, which asks
/// `core_holds_key`).
#[test]
fn a_bracket_stem_whose_leg_is_a_core_held_stops_id_is_in_use() {
    let plan = OrderClientIdPlan::new(OrderClientIdShape::FULL, OrderClientIdAccountCode::of_id(4));
    let stem = plan
        .generate_stem(
            &mut OrderClientIdGenerator::new_v2(None),
            OrderClientIdSource::Gui,
            OrderClientIdStrategyCode::NONE,
        )
        .as_str()
        .expect("a v2 session's stem")
        .to_string();
    let given = OrderClientIdStem::given(&stem).expect("a v2 stem");
    let leg = given.leg(
        &mut OrderClientIdGenerator::resume(String::new(), 0),
        vike_model::orders::client_id::OrderClientIdIntent::OpenLong,
        OrderClientIdLegRole::Entry,
    );
    let mut c = polymarket();
    let typed = vike_order_sessions::test_support::stem_key(&stem);
    assert_eq!(c.stem_in_use(0, typed, &OrderClientIdLegRole::BRACKET), None, "premise: free");
    c.apply_intent(OrderIntent::Submit(core_held_stop(leg.as_str())), 0);
    assert!(c.arm_id_named_by(leg.as_str()).is_some(), "premise: a stop is armed under the leg id");

    let found = c.stem_in_use(0, typed, &OrderClientIdLegRole::BRACKET);
    assert_eq!(found.map(|key| c.name_of_key(key)), Some(leg));
}

/// The MODIFY SUCCESSOR skips an `R<n>` a core-held store holds (`modify_successor` asks `order_key_in_use`). The
/// order is the operator's, under a client's id (an id of the core's own space may not be one: decision 0207's
/// amendment of 2026-11-28), so its `R1` is one the operator may arm a stop under.
#[test]
fn the_modify_successor_skips_an_id_a_core_held_stop_holds() {
    let mut c = polymarket();
    let client = OrderClientIdPlan::NEUTRAL.mint(
        &mut OrderClientIdGenerator::resume("W00000000beef".into(), 0),
        vike_model::orders::client_id::OrderClientIdLabels::new(
            OrderClientIdSource::Cli,
            OrderClientIdStrategyCode::NONE,
            vike_model::orders::client_id::OrderClientIdIntent::OpenLong,
        ),
    );
    let base = c
        .apply_intent(
            OrderIntent::Submit(Box::new(limit_on("polymarket", "X", client.as_str()))),
            0,
        )
        .pop()
        .expect("placed");
    let cap = c.hot.order_client_id_plans[0].shape().max_gen;
    let base = key(base.as_str());
    let r1 = base.next_generation(cap).expect("a v2 chain");
    let r2 = r1.next_generation(cap).expect("room for two");
    assert_eq!(c.modify_successor(0, base), Some(r1), "premise: R1 is free");
    let stop = vike_order_sessions::test_support::name(r1);
    c.apply_intent(OrderIntent::Submit(core_held_stop(stop.as_str())), 0);

    assert_eq!(c.modify_successor(0, base), Some(r2), "R1 names the stop, so the successor is R2");
}
