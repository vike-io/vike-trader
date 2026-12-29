//! **An explicit order client id of the id space this core mints its own orders in, which no order holds, is refused
//! at the entry of every verb that brings one** (decision 0207's amendment of 2026-11-28;
//! `CoreThread::refuse_minted_space_ids`, reading `OrderIntent::order_client_ids_brought`): a v2 id of the core's own
//! sources (`S`, `E`) under the session's tag, a v1 id of the session's prefix. The generator may mint that very text
//! for one of its own orders later, which would take the explicit order's number and replace its registry record. A
//! client's id (its own source) passes; an id an order holds is the holder rules'; the core's own re-entries (a held
//! order's release, the modify successor `R<n>`) are not asked.

use super::*;
use vike_model::Venue;
use vike_model::orders::client_id::{
    OrderClientIdGenerator, OrderClientIdIntent, OrderClientIdLabels, OrderClientIdPlan,
    OrderClientIdSource, OrderClientIdStrategyCode,
};
use vike_model::{OrderStatus, OrderType, TimeInForce};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::test_support::key;

type Core = CoreThread<RecordingClient<OrderSessions>>;

/// The verbs that bring an order client id of their own, and the variants of a submit the core lowers its own way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verb {
    Submit,
    BatchLeg,
    ListLeg,
    Combo,
    BracketStem,
    /// A reduce-only stop on polymarket, whose row rests none: the core would hold it itself.
    CoreHeldStop,
    /// A submit held by the core until its release time.
    HeldRelease,
    /// A pegged order its venue does not hold: the core works it itself.
    Emulated,
}

const VERBS: [Verb; 8] = [
    Verb::Submit,
    Verb::BatchLeg,
    Verb::ListLeg,
    Verb::Combo,
    Verb::BracketStem,
    Verb::CoreHeldStop,
    Verb::HeldRelease,
    Verb::Emulated,
];

/// A core for `verb`: sim for the plain verbs, polymarket's engine for the core-held stop, deribit for the release,
/// bybit for the emulated order.
fn core_for(verb: Verb) -> Core {
    let engine = match verb {
        Verb::CoreHeldStop => {
            engine_on(Venue::Polymarket, "X", RecordingClient::<OrderSessions>::default())
        }
        Verb::HeldRelease => {
            engine_on(Venue::Deribit, "X", RecordingClient::<OrderSessions>::default())
        }
        Verb::Emulated => {
            engine_on(Venue::Bybit, "BTCUSDT", RecordingClient::<OrderSessions>::default())
        }
        _ => sim_engine_with(RecordingClient::<OrderSessions>::default()),
    };
    core_of(engine, vec![], CoreConfig::default())
}

/// An id of `c`'s own space: what its generator mints for an engine's order, far past its sequence.
fn ours(c: &Core) -> String {
    let mut ids =
        OrderClientIdGenerator::resume(c.hot.order_client_id_gen.session_str().into(), 1 << 20);
    OrderClientIdPlan::NEUTRAL.mint(&mut ids, OrderClientIdLabels::NEUTRAL).into()
}

/// An id the CLI minted under its own session and source.
fn a_clients() -> String {
    let mut ids = OrderClientIdGenerator::resume("W00000000beef".into(), 0);
    OrderClientIdPlan::NEUTRAL
        .mint(
            &mut ids,
            OrderClientIdLabels::new(
                OrderClientIdSource::Cli,
                OrderClientIdStrategyCode::NONE,
                OrderClientIdIntent::OpenLong,
            ),
        )
        .into()
}

/// A bracket stem of `c`'s own space, or a client's (`own: false`).
fn stem(c: &Core, own: bool) -> String {
    let (session, src) = if own {
        (c.hot.order_client_id_gen.session_str().to_string(), OrderClientIdSource::Engine)
    } else {
        ("W00000000beef".to_string(), OrderClientIdSource::Gui)
    };
    OrderClientIdPlan::NEUTRAL
        .generate_stem(
            &mut OrderClientIdGenerator::resume(session, 1 << 20),
            src,
            OrderClientIdStrategyCode::NONE,
        )
        .as_str()
        .expect("a v2 stem")
        .to_string()
}

fn limit(venue: &str, symbol: &str, order_client_id: &str) -> OrderRequest {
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

/// `verb` carrying `id` (a bracket's stem: `stem`); what the core returned.
fn send(c: &mut Core, verb: Verb, id: &str) -> Vec<String> {
    c.apply_intent(intent_of(verb, id), 1_000).into_iter().map(String::from).collect()
}

/// `verb` carrying `id` (a bracket's stem: `stem`).
fn intent_of(verb: Verb, id: &str) -> OrderIntent {
    match verb {
        Verb::Submit => OrderIntent::Submit(Box::new(limit("sim", "BTCUSDT", id))),
        Verb::BatchLeg => OrderIntent::SubmitBatch(vec![limit("sim", "BTCUSDT", id)]),
        Verb::ListLeg => {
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
                venue: vike_model::Venue::Sim,
                symbol: "BTCUSDT".into(),
                legs: vec![leg(95.0, 1, "freshleg0"), leg(90.0, 0, id)],
                account: None,
            }))
        }
        Verb::Combo => {
            let leg = |symbol: &str, ratio| vike_model::OrderComboLeg {
                symbol: symbol.into(),
                ratio,
                limit: None,
            };
            OrderIntent::Combo(Box::new(vike_model::OrderCombo {
                venue: vike_model::Venue::Sim,
                side: 1,
                qty: 1.0,
                legs: vec![leg("BTCUSDT-A", 1), leg("BTCUSDT-B", -1)],
                net_limit: Some(0.01),
                time_in_force: TimeInForce::Gtc,
                account: None,
                order_client_id: Some(key(id)),
            }))
        }
        Verb::BracketStem => OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 2.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
            // a stem as the tradehub's door types it: its row and `U`, no suffix
            order_client_id: Some(vike_order_sessions::test_support::stem_key(id)),
        })),
        Verb::CoreHeldStop => OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key(id),
            venue: vike_model::Venue::Polymarket,
            symbol: "X".into(),
            side: -1,
            qty: 1.0,
            order_type: OrderType::Stop,
            trigger_price: Some(90.0),
            reduce_only: true,
            ..Default::default()
        })),
        Verb::HeldRelease => OrderIntent::Submit(Box::new(OrderRequest {
            release: Some(vike_model::OrderRelease { at: 5_000, price: None }),
            ..limit("deribit", "X", id)
        })),
        Verb::Emulated => OrderIntent::Submit(Box::new(OrderRequest {
            order_type: OrderType::Pegged,
            price: None,
            peg: Some(vike_model::OrderPeg {
                anchor: vike_model::OrderPegAnchor::Best,
                offset: 0.0,
            }),
            ..limit("bybit", "BTCUSDT", id)
        })),
    }
}

/// What the core did with the verb: orders registered and sent, arms armed, orders it holds for a release or works
/// itself.
fn placed(c: &Core) -> (usize, usize, usize, usize, usize) {
    (
        c.hot.engine.registry.len(),
        c.hot.engine.client.submissions.len(),
        c.cold.emulated.cond_engine.len(),
        c.cold.held_releases.len(),
        c.cold.emulated.working.len(),
    )
}

/// Whether the ring refuses an id as of the space this node mints its own orders in
/// (`vike_model::RefusalOrderClientId::OfThisNodesSpace`).
fn space_said(c: &Core) -> bool {
    !said_notes(c, &[vike_model::RefusalOrderClientIdId::OfThisNodesSpace.word()]).is_empty()
}

/// **THE MATRIX: every verb, an id of the core's own space.** Refused: nothing returned under it, nothing sent, armed,
/// held or worked, and the ring says why (a group adds its own whole-refusal line).
#[test]
fn every_verb_that_brings_its_own_id_refuses_one_of_the_cores_own_space() {
    let mut failures = Vec::new();
    for verb in VERBS {
        let mut c = core_for(verb);
        let id = if verb == Verb::BracketStem { stem(&c, true) } else { ours(&c) };
        assert!(c.in_minted_space(&id) || verb == Verb::BracketStem, "premise {verb:?}: {id}");
        let returned = send(&mut c, verb, &id);
        let said = space_said(&c);
        let ok = returned.is_empty() && placed(&c) == (0, 0, 0, 0, 0) && said;
        if !ok {
            failures.push(format!(
                "{verb:?}: returned {returned:?}, placed {:?}, said {said}; ring {:?}",
                placed(&c),
                c.hot.recent
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} verb(s) not refused:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// **…and a client's id goes on as before** on every verb: the rule reads the source, and a client mints under its own.
#[test]
fn every_verb_takes_a_clients_id_as_before() {
    for verb in VERBS {
        let mut c = core_for(verb);
        let id = if verb == Verb::BracketStem { stem(&c, false) } else { a_clients() };
        assert!(!c.in_minted_space(&id), "premise {verb:?}: {id}");
        send(&mut c, verb, &id);
        assert!(
            !space_said(&c),
            "{verb:?}: a client's id is not refused by the space: {:?}",
            c.hot.recent
        );
        assert_ne!(
            placed(&c),
            (0, 0, 0, 0, 0),
            "{verb:?}: it was registered, armed, held or worked"
        );
    }
}

/// A v1 session's space is its prefix and a decimal.
#[test]
fn a_v1_sessions_own_prefix_is_refused() {
    let mut c = core_of(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        vec![],
        CoreConfig {
            order_client_id_session: Some(("deadbeef".into(), 0)),
            ..CoreConfig::default()
        },
    );
    assert!(send(&mut c, Verb::Submit, "deadbeef77").is_empty());
    assert!(c.hot.engine.client.submissions.is_empty());
    assert_eq!(
        send(&mut c, Verb::Submit, "mine-1"),
        ["mine-1"],
        "an id of the operator's own passes"
    );
}

/// The core's own re-entries are not asked: an order held for its release, minted by the core (so of its own space),
/// is sent at its release.
#[test]
fn a_held_orders_release_is_not_refused_by_the_space() {
    let mut c = core_for(Verb::HeldRelease);
    let id = send(&mut c, Verb::HeldRelease, "").pop().expect("held under a minted id");
    assert!(c.in_minted_space(&id), "premise: the core minted it in its own space");
    assert!(c.held_release_number(&OrderClientId::new(&id)).is_some());
    c.release_due(5_000);
    assert!(c.cold.held_releases.is_empty(), "released");
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "and sent: {:?}", c.hot.recent);
    assert!(!space_said(&c));
}

/// An id of the space an order HOLDS is the holder rules' business, as before: a mint can no longer reach it. Sent
/// again while the venue has not answered, it is the in-flight retry; once answered, it is refused in that order's
/// words.
#[test]
fn an_id_of_the_space_an_order_holds_is_the_holder_rules() {
    let mut c = core_for(Verb::Submit);
    let id = send(&mut c, Verb::Submit, "").remove(0);
    assert!(c.in_minted_space(&id), "premise: the core minted it in its own space");
    let retried = send(&mut c, Verb::Submit, &id);
    assert_eq!(retried, std::slice::from_ref(&id), "the in-flight retry passes");
    accept(&mut c, &OrderClientId::new(&id));
    assert!(send(&mut c, Verb::Submit, &id).is_empty(), "an answered order's id is refused");
    let used = vike_model::RefusalOrderClientId::UsedByLiveOrder {
        order: OrderClientId::new(&id),
        status: "ACCEPTED",
    };
    assert!(said(&c).contains(&used.error_code()), "in the holder's words: {:?}", c.hot.recent);
    assert!(!space_said(&c), "not the space's: {:?}", c.hot.recent);
}

/// One of every verb on `c`'s sim engine, carrying an id of `c`'s own space wherever the verb carries one (a
/// bracket: a stem of it).
fn every_verb(c: &Core) -> Vec<OrderIntent> {
    let (id, own_stem) = (ours(c), stem(c, true));
    let mut walk = Vec::new();
    for verb in [Verb::Submit, Verb::BatchLeg, Verb::ListLeg, Verb::Combo, Verb::BracketStem] {
        let carried = if verb == Verb::BracketStem { own_stem.as_str() } else { id.as_str() };
        walk.push(intent_of(verb, carried));
    }
    walk.extend([
        OrderIntent::Cancel(key(&id)),
        OrderIntent::CancelBatch(vec![key(&id)]),
        OrderIntent::Modify {
            order_client_id: key(&id),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        },
        OrderIntent::Confirm(key(&id)),
        OrderIntent::MassCancel {
            venue: Some(vike_model::Venue::Sim),
            symbol: None,
            account: None,
        },
        OrderIntent::Flatten {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            account: None,
        },
        OrderIntent::MarketExit { venue: None, account: None },
        OrderIntent::ArmConditional(vike_model::ConditionalIntent {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        OrderIntent::DisarmConditional { arm_id: key(&id) },
        OrderIntent::Exercise(Box::new(vike_model::ExerciseSpec {
            venue: vike_model::Venue::Sim,
            symbol: "BTC-27MAR26-100000-C".into(),
            qty: 1.0,
            account: None,
        })),
        // a rebalance carries no order client id: its label is words (the shared id's text here: a label is no
        // order id), and the core mints its children's
        OrderIntent::Rebalance(Box::new(vike_model::RebalanceRequest {
            label: id.clone(),
            legs: vec![vike_model::RebalanceLeg { leg: "BTCUSDT".into(), weight: 0.5 }],
            options: vike_model::RebalanceOptions::default(),
            id: None,
        })),
    ]);
    walk
}

/// **THE RULE'S VERB TABLE, WALKED** (the owner's architecture of 2026-11-28): every verb, carrying an id of the
/// core's own space wherever it carries one, goes to a fresh core, and the space's refusal is said for exactly the
/// verbs `OrderIntent::order_client_ids_brought` names an id for: the table the core asks is the table that fires.
#[test]
fn the_space_refusal_fires_for_exactly_the_verbs_its_table_names() {
    crate::runtime::test_support::assert_every_order_verb_once(&every_verb(&core_for(
        Verb::Submit,
    )));
    let mut brought = 0;
    for i in 0..crate::runtime::test_support::ORDER_VERBS {
        // each core mints under a session of its own, so each verb carries an id of its own core's space
        let mut c = core_for(Verb::Submit);
        let intent = every_verb(&c).into_iter().nth(i).expect("a verb");
        let named = intent.order_client_ids_brought(c.hot.engine.registry.sessions()).is_some();
        brought += usize::from(named);
        let verb = format!("{intent:?}");
        c.apply_intent(intent, 1_000);
        let said = space_said(&c);
        assert_eq!(said, named, "{verb}: refused exactly when the table names an id it brings");
    }
    assert_eq!(brought, 5, "a submit, a batch, an order list, a combo, a bracket");
}

/// THE COLLISION (`C:\Projects\worktrees\_plans\o06_lazy_name_index_verb_table.md` §0, case 2, red before the
/// change): an explicit id equal to the generator's NEXT mint was accepted, and the mint then took the explicit
/// order's number and replaced its registry record. Now the explicit id is refused, so no order holds the name.
#[test]
fn a_later_mint_never_names_an_order_an_explicit_id_in_the_namespace_placed() {
    let session = || CoreConfig {
        order_client_id_session: Some(("W00000000abcd".into(), 0)),
        ..CoreConfig::default()
    };
    let mut twin =
        core_of(sim_engine_with(RecordingClient::<OrderSessions>::default()), vec![], session());
    let future = send(&mut twin, Verb::Submit, "").remove(0);

    let mut c =
        core_of(sim_engine_with(RecordingClient::<OrderSessions>::default()), vec![], session());
    let placed = send(&mut c, Verb::Submit, &future);
    assert!(placed.is_empty(), "the explicit id of the core's own space is refused");
    let minted = send(&mut c, Verb::Submit, "");
    assert_eq!(minted, vec![future.clone()], "the generator mints it for its own order");
    assert_eq!(c.hot.engine.registry.len(), 1, "one order under the name");
    assert_eq!(
        c.hot.engine.registry.get(&key(&future)).map(|o| o.status),
        Some(OrderStatus::Initialized)
    );
}
