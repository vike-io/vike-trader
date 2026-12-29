//! **The live boundary** (decision 0317, plan D's N5′), white-box on the test thread: a live core mints an order's KEY
//! alone (its text is rendered from it where read), and a venue's answer names its order by the key its reader parsed
//! (the event's own `order_client_id`, plan D's N5″-5), so the CORE THREAD parses no order client id: not at the mint,
//! not at the registration, not at the fold of an answer. Debug builds count every parse a thread makes
//! (`vike_order_sessions::parses_on_this_thread`), and the core here runs on the test thread.
#![cfg(debug_assertions)]

use super::*;
use crate::runtime::test_support::test_core;
use vike_execution::testing::RecordingClient;
use vike_execution::{Command, GatewayEvent};
use vike_model::events::{CancelCause, Event, OrderAccepted, OrderCanceled, OrderSubmitted};
use vike_model::{EventRingCursor, OrderIntent, OrderRequest, OrderStatus, OrderType};
use vike_order_sessions::OrderSessions;
use vike_order_sessions::parses_on_this_thread;

/// A venue's answer as the gateway reader sends it, its order named by key.
fn from_reader(
    core: &CoreThread<RecordingClient<OrderSessions>>,
    event: Event,
    sequence: u64,
) -> Ingest {
    Ingest::GatewayEvent(Box::new(GatewayEvent {
        event,
        route_key: core.hot.engine.route_key,
        cursor: EventRingCursor { gateway_epoch: 1, sequence, timestamp_ms: 0 },
    }))
}

#[test]
fn a_live_order_and_its_answers_parse_nothing_on_the_core_thread() {
    let mut core = test_core();
    assert!(!core.hot.engine.registry.frees_finished(), "a live core's registry files by key");
    let before = parses_on_this_thread();
    core.dispatch(Ingest::Command(Command::Order(OrderIntent::Submit(Box::new(OrderRequest {
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 1.0,
        price: Some(100.0),
        order_type: OrderType::Limit,
        ..Default::default()
    })))));
    assert_eq!(parses_on_this_thread(), before, "the mint and the registration parse nothing");
    let id = core
        .hot
        .engine
        .client
        .submissions
        .last()
        .expect("the order reached the client")
        .order_client_id;
    let answers = [
        Event::OrderSubmitted(OrderSubmitted { order_client_id: id, timestamp: 1 }),
        Event::OrderAccepted(OrderAccepted {
            order_client_id: id,
            venue_order_id: Some("v1".into()),
            timestamp: 2,
        }),
        Event::OrderCanceled(OrderCanceled {
            order_client_id: id,
            timestamp: 3,
            error: None,
            cause: CancelCause::Venue,
            filled_qty: None,
        }),
    ];
    for (sequence, answer) in (1..).zip(answers) {
        let message = from_reader(&core, answer, sequence);
        let mark = parses_on_this_thread();
        core.dispatch(message);
        assert_eq!(parses_on_this_thread(), mark, "answer {sequence} folded by its key");
    }
    assert_eq!(
        core.hot.engine.registry.get(&id).map(|o| o.status),
        Some(OrderStatus::Canceled),
        "every answer reached the order"
    );
}

/// A bracket's three legs come from one stem: their keys are minted with no text, and the lowering (the book, the held
/// exits, the entry's registration) parses nothing on the core thread either.
#[test]
fn a_live_brackets_legs_parse_nothing_on_the_core_thread() {
    let mut core = test_core();
    let before = parses_on_this_thread();
    core.dispatch(Ingest::Command(Command::Order(OrderIntent::Bracket(Box::new(
        vike_model::OrderBracket {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(100.0),
            stop_loss: 90.0,
            take_profit: 110.0,
            account: None,
            order_client_id: None,
        },
    )))));
    assert_eq!(core.hot.engine.client.submissions.len(), 1, "the entry went; its exits are held");
    assert_eq!(parses_on_this_thread(), before, "the bracket's lowering parsed nothing");
}

/// **A live core mints no text** (the generator-space PR's "Next"): with the facts' name index BUILT (a question by
/// name came, the state in which each mint's text was parsed again to file it), a plain order and a bracket's three
/// legs are filed by their keys alone. Nothing is parsed, the facts keep no text, each order is named by the text its
/// key renders and found by it, and the plain order's name is the very text the core's generator mints for it (a twin
/// generator from the same sequence). Every other key-only mint is checked the same way by its debug assertion
/// (`OrderClientIdPlan::mint_key_under`, `OrderClientIdStem::leg_key`).
#[test]
fn a_live_core_files_its_mints_by_their_keys_alone() {
    use vike_model::orders::client_id::{OrderClientIdGenerator, OrderClientIdLabels};
    let mut core = test_core();
    let limit = || {
        OrderIntent::Submit(Box::new(OrderRequest {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            price: Some(100.0),
            order_type: OrderType::Limit,
            ..Default::default()
        }))
    };
    let first = core.apply_intent(limit(), 1);
    assert!(core.hot.orders.id_of(&first[0]).is_some(), "the first order is found by its name");
    assert!(core.hot.orders.names_indexed(), "PREMISE: that question built the index");
    let (src, strat) = core.order_client_id_who(crate::runtime::EngineRoute::Payload);
    let intent = core.order_client_id_intent(0, 1, false, "BTCUSDT");
    let mut twin = OrderClientIdGenerator::resume(
        core.hot.order_client_id_gen.session_str().to_string(),
        core.hot.order_client_id_gen.sequence(),
    );
    let minted = core.hot.order_client_id_plans[0]
        .mint(&mut twin, OrderClientIdLabels::new(src, strat, intent));
    let before = parses_on_this_thread();
    let plain = core.apply_intent(limit(), 2);
    let bracket = core.apply_intent(
        OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(100.0),
            stop_loss: 90.0,
            take_profit: 110.0,
            account: None,
            order_client_id: None,
        })),
        3,
    );
    assert_eq!(parses_on_this_thread(), before, "a mint on a built index parses nothing");
    assert_eq!(plain, [minted], "the plain order is named the text its generator mints");
    assert_eq!(bracket.len(), 3, "the bracket's three legs");
    for name in plain.iter().chain(&bracket) {
        let order = core.hot.orders.id_of(name).expect("each order is found by its name");
        assert!(!core.hot.orders.keeps_text(order), "{name}: its facts keep no text");
        assert_eq!(core.name_of_number(order), *name, "{name}: its key renders its name");
    }
}
