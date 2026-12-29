//! A verb for a stopped account is refused and never reaches its client, for exactly the verbs its table names.

use super::*;
use vike_order_sessions::OrderSessions;

/// How many orders engine `index`'s client was sent since `before`.
fn sent_since(
    c: &CoreThread<RecordingClient<OrderSessions>>,
    index: usize,
    before: usize,
) -> usize {
    c.engine(index).client.submissions.len() - before
}

/// A BRACKET and a COMBO addressed to a stopped account are refused with a terminal lifecycle, like a
/// single order: the client is still attached until the detach, so anything it is sent rests at the venue
/// after the mass cancel. A mounted strategy reaches them through `EngineRoute::Mount`, not the edge.
#[test]
fn a_bracket_and_a_combo_for_a_stopped_account_never_reach_its_attached_client() {
    let mut c = two_accounts(CoreConfig::default());
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);
    let before = c.engine(1).client.submissions.len();

    let bracket = vike_model::OrderBracket {
        venue: VENUE,
        symbol: "ETHUSDT".into(),
        side: 1,
        qty: 1.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: None,
        order_client_id: None,
    };
    let order_client_ids = c.apply_intent_routed(
        OrderIntent::Bracket(Box::new(bracket)),
        11,
        OrderCancelIntent::Unspecified,
        EngineRoute::Engine(1),
    );
    assert_eq!(order_client_ids.len(), 3, "the refusal names the three legs it refused");
    assert_eq!(sent_since(&c, 1, before), 0, "the bracket entry was sent to the stopped client");
    assert!(
        order_client_ids.iter().all(|k| c
            .engine(1)
            .registry
            .get(&vike_order_sessions::test_support::key(k.as_str()))
            .is_some_and(|o| o.status.is_terminal())),
        "every leg is terminal, none vanished"
    );

    let combo = vike_model::OrderCombo {
        venue: VENUE,
        side: 1,
        qty: 1.0,
        legs: vec![
            vike_model::OrderComboLeg { symbol: "ETH-A".into(), ratio: 1, limit: None },
            vike_model::OrderComboLeg { symbol: "ETH-B".into(), ratio: -1, limit: None },
        ],
        net_limit: Some(-0.01),
        time_in_force: vike_model::TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };
    let order_client_ids = c.lower_combo(combo, 12, true, EngineRoute::Engine(1));
    assert_eq!(order_client_ids.len(), 1);
    assert_eq!(sent_since(&c, 1, before), 0, "the combo was sent to the stopped client");
    assert!(
        c.engine(1)
            .registry
            .get(&vike_order_sessions::test_support::key(order_client_ids[0].as_str()))
            .is_some_and(|o| o.status.is_terminal())
    );
}

/// A bracket NAMING the stopped account (the edge route: `EngineRoute::Payload` plus the spec's `account`)
/// resolves to the stopped engine, which a lookup keeps reachable for exactly this, and is refused whole
/// with a terminal lifecycle on every leg. It is never routed to ANOTHER account of the venue.
#[test]
fn a_bracket_naming_a_stopped_account_is_refused_whole_and_reaches_no_book() {
    let mut c = two_accounts(CoreConfig::default());
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);
    let (before_default, before_alt) =
        (c.engine(0).client.submissions.len(), c.engine(1).client.submissions.len());

    let bracket = vike_model::OrderBracket {
        venue: VENUE,
        symbol: "ETHUSDT".into(),
        side: 1,
        qty: 1.0,
        entry_price: Some(100.0),
        stop_loss: 95.0,
        take_profit: 110.0,
        account: Some(alt_label()),
        order_client_id: None,
    };
    let order_client_ids = c.apply_intent(OrderIntent::Bracket(Box::new(bracket)), 11);

    assert_eq!(order_client_ids.len(), 3, "the refusal names the three legs it refused");
    assert_eq!(sent_since(&c, 1, before_alt), 0, "the stopped client was sent nothing");
    assert_eq!(sent_since(&c, 0, before_default), 0, "and the default account was sent nothing");
    assert!(
        order_client_ids.iter().all(|k| c
            .engine(1)
            .registry
            .get(&vike_order_sessions::test_support::key(k.as_str()))
            .is_some_and(|o| o.status.is_terminal())),
        "every leg is terminal on the stopped account's engine, none vanished"
    );
}

/// A resting LIMIT `order_client_id` in the book of engine `index`, answered ACCEPTED as a venue answers it (a
/// modify changes only an answered order).
fn rest_accepted_limit(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    index: usize,
    order_client_id: &str,
    symbol: &str,
) {
    c.apply_intent_routed(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key(order_client_id),
            venue: VENUE,
            symbol: symbol.into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Limit,
            price: Some(100.0),
            ..Default::default()
        })),
        0,
        OrderCancelIntent::Unspecified,
        EngineRoute::Engine(index),
    );
    c.dispatch(Ingest::Event(Event::OrderSubmitted(vike_model::events::OrderSubmitted {
        order_client_id: key(order_client_id),
        timestamp: 0,
    })));
    c.dispatch(Ingest::Event(Event::OrderAccepted(vike_model::events::OrderAccepted {
        order_client_id: key(order_client_id),
        venue_order_id: Some(format!("v-{order_client_id}").into()),
        timestamp: 0,
    })));
    let id = vike_model::OrderClientId::from(order_client_id);
    let status = c
        .engine(index)
        .registry
        .get(&vike_order_sessions::test_support::key(id.as_str()))
        .map(|o| o.status);
    assert_eq!(status, Some(vike_model::OrderStatus::Accepted), "{order_client_id} rests answered");
}

/// A MODIFY of a stopped account's order is refused and never reaches its client (decision 0305's verb table,
/// `amend`: refused; the owner's A1 of 2026-11-29). The stop's mass cancel is sent and the venue has not answered
/// it, so the order still rests ACCEPTED, and the client stays attached only for that cancel: a modify sent now
/// could grow an order on an account nobody runs. The same modify of the running account's order beside it reaches
/// that client, so the silence is the refusal and not a modify that could not have gone anyway.
#[test]
fn a_modify_of_a_stopped_accounts_order_is_refused_and_never_reaches_its_client() {
    let native = || RecordingClient::<OrderSessions> {
        declared_modify_semantics: Some(vike_venues::ModifySemantics::InPlaceRemaining),
        ..RecordingClient::<OrderSessions>::default()
    };
    let mut alt = engine_on(VENUE, "ETHUSDT", native());
    alt.route_key = vike_execution::testing::account_key(ALT_KEY);
    let mut c =
        core_of(engine_on(VENUE, "BTCUSDT", native()), vec![(500.0, alt)], CoreConfig::default());
    rest_accepted_limit(&mut c, 0, "d2", "BTCUSDT");
    rest_accepted_limit(&mut c, 1, "a2", "ETHUSDT");
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);
    assert_eq!(
        c.engine(1).client.cancels,
        vec!["a2".to_string()],
        "the stop's cancel is on its way"
    );
    let modify = |order_client_id: &str| OrderIntent::Modify {
        order_client_id: key(order_client_id),
        new_qty: None,
        new_price: Some(101.0),
        new_trigger_price: None,
    };

    c.apply_intent(modify("a2"), 11);
    assert!(
        c.engine(1).client.modifies.is_empty(),
        "the modify reached the stopped account's client"
    );
    assert_eq!(c.engine(1).client.submissions.len(), 1, "no replacement was placed");
    c.drain_delivered();
    let stopped =
        crate::runtime::refusals::RefusalCoreOrder::AccountStopped { account: c.account_key(1) };
    let refused = crate::runtime::refusals::RefusalCoreOrder::ModifyAccountStopped {
        said: stopped.to_string(),
    };
    let modify_refusals = crate::runtime::test_support::twin_errors(
        &c,
        vike_model::events::EventKind::OrderModifyRejected,
    );
    assert!(
        modify_refusals.contains(&Some(refused.error_code())),
        "refused naming the account: {modify_refusals:?}"
    );

    c.apply_intent(modify("d2"), 12);
    assert_eq!(
        c.hot.engine.client.modifies.len(),
        1,
        "a running account's order is modified as before"
    );
}

/// Two accounts of the venue, each resting one ACCEPTED limit (`d2`, `a2`), and `ALT` then STOPPED with its cancel
/// unanswered; both clients modify in place.
fn alt_stopped_resting() -> CoreThread<RecordingClient<OrderSessions>> {
    let native = || RecordingClient::<OrderSessions> {
        declared_modify_semantics: Some(vike_venues::ModifySemantics::InPlaceRemaining),
        ..RecordingClient::<OrderSessions>::default()
    };
    let mut alt = engine_on(VENUE, "ETHUSDT", native());
    alt.route_key = vike_execution::testing::account_key(ALT_KEY);
    let mut c =
        core_of(engine_on(VENUE, "BTCUSDT", native()), vec![(500.0, alt)], CoreConfig::default());
    rest_accepted_limit(&mut c, 0, "d2", "BTCUSDT");
    rest_accepted_limit(&mut c, 1, "a2", "ETHUSDT");
    c.apply_account_change(AccountChange::StopEngine { not_running: stop_of_alt() }, 10);
    c
}

/// One of every verb on the stopped account's book (`ALT`, `ETHUSDT`), naming its resting `a2` wherever the verb
/// names an order.
fn every_verb_on_alt() -> Vec<OrderIntent> {
    let tif = vike_model::TimeInForce::Gtc;
    let limit = |order_client_id: &str| OrderRequest {
        order_client_id: key(order_client_id),
        venue: VENUE,
        symbol: "ETHUSDT".into(),
        side: 1,
        qty: 1.0,
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        ..Default::default()
    };
    let a2 = || key("a2");
    vec![
        OrderIntent::Submit(Box::new(limit("n1"))),
        OrderIntent::SubmitBatch(vec![limit("n2")]),
        OrderIntent::Cancel(a2()),
        OrderIntent::CancelBatch(vec![a2()]),
        OrderIntent::Modify {
            order_client_id: a2(),
            new_qty: None,
            new_price: Some(101.0),
            new_trigger_price: None,
        },
        OrderIntent::Confirm(a2()),
        OrderIntent::MassCancel { venue: Some(VENUE), symbol: None, account: Some(alt_label()) },
        OrderIntent::Flatten { venue: VENUE, symbol: "ETHUSDT".into(), account: None },
        OrderIntent::MarketExit { venue: Some(VENUE), account: None },
        OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: VENUE,
            symbol: "ETHUSDT".into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(100.0),
            stop_loss: 95.0,
            take_profit: 110.0,
            account: None,
            order_client_id: None,
        })),
        OrderIntent::ArmConditional(vike_model::ConditionalIntent {
            venue: VENUE,
            symbol: "ETHUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        OrderIntent::DisarmConditional { arm_id: key("a9") },
        OrderIntent::Combo(Box::new(vike_model::OrderCombo {
            venue: VENUE,
            side: 1,
            qty: 1.0,
            legs: vec![
                vike_model::OrderComboLeg { symbol: "ETH-A".into(), ratio: 1, limit: None },
                vike_model::OrderComboLeg { symbol: "ETH-B".into(), ratio: -1, limit: None },
            ],
            net_limit: Some(-0.01),
            time_in_force: tif,
            account: None,
            order_client_id: None,
        })),
        OrderIntent::OrderList(Box::new(vike_model::OrderList {
            venue: VENUE,
            symbol: "ETHUSDT".into(),
            // an OCO pair of limits, each linked to the other
            legs: [(95.0, 1), (105.0, 0)]
                .into_iter()
                .map(|(price, other)| vike_model::OrderListLeg {
                    side: 1,
                    qty: 1.0,
                    order_type: vike_model::OrderType::Limit,
                    price: Some(price),
                    trigger_price: None,
                    trail: None,
                    reduce_only: false,
                    time_in_force: tif,
                    parent: None,
                    contingency: Some(vike_model::ContingencyType::Oco),
                    linked: vec![other],
                    order_client_id: None,
                })
                .collect(),
            account: None,
        })),
        OrderIntent::Exercise(Box::new(vike_model::ExerciseSpec {
            venue: VENUE,
            symbol: "BTC-27MAR26-100000-C".into(),
            qty: 1.0,
            account: None,
        })),
        OrderIntent::Rebalance(Box::new(vike_model::RebalanceRequest {
            label: "basket".into(),
            legs: vec![vike_model::RebalanceLeg { leg: "BTCUSDT".into(), weight: 0.5 }],
            options: vike_model::RebalanceOptions::default(),
            id: None,
        })),
    ]
}

/// How many times the ring says the stopped-account refusal (`RefusalCoreOrder::AccountStopped`, `ACCOUNT_NOT_RUNNING`):
/// as a note or an order twin's error, itself, carried in another (an exercise's) or in a modify's refusal; a ring
/// line carries no words, so its typed twin is the one place it is said. The delivered events are drained in first, as
/// `handle` does.
fn stopped_said(c: &mut CoreThread<RecordingClient<OrderSessions>>) -> usize {
    use crate::runtime::refusals::RefusalCoreOrderId;
    c.drain_delivered();
    let id = crate::runtime::test_support::word_id;
    let ids = [
        id(RefusalCoreOrderId::AccountStopped.word()),
        id(RefusalCoreOrderId::ModifyAccountStopped.word()),
    ];
    let says = |code: &vike_errors::ErrorCode| {
        ids.contains(&code.id)
            || code.params().iter().any(|p| {
                matches!(p, vike_errors::ParamValue::Error(nested) if nested.get().is_some_and(|n| ids.contains(&n.id)))
            })
    };
    let twins = c.cold.recent_notes.iter().filter(|n| match &n.line {
        vike_execution::RecentLine::Order { error, .. } => {
            error.as_deref().is_some_and(|e| says(&vike_errors::KeptError::code(e)))
        }
        vike_execution::RecentLine::Runtime { says: note } => says(&note.code()),
        _ => false,
    });
    twins.count()
}

/// **THE RULE'S VERB TABLE, WALKED** (decision 0169; the owner's A1, A8 and A10 of 2026-11-29): every verb, on the
/// stopped account's book (`EngineRoute::Engine` of its tombstone), goes to a fresh core, and the stopped-account
/// refusal (`ACCOUNT_NOT_RUNNING: account=sim#ALT`) is said for exactly the verbs `OrderIntent::on_stopped_account`
/// says are `Refused`, none of which reaches the stopped client; a verb that `Passes` reaches it (a cancel, a confirm);
/// one answered `AsLowered` (a flatten, a market exit) lowers into nothing on the flat book. An arm on the stopped
/// account used to be armed, and an exercise refused only in the venue's words.
#[test]
fn the_stopped_account_refusal_fires_for_exactly_the_verbs_its_table_names() {
    use vike_model::OrderIntentOnStoppedAccount as S;
    let walk = every_verb_on_alt();
    crate::runtime::test_support::assert_every_order_verb_once(&walk);
    let mut failures = Vec::new();
    for intent in walk {
        let answer = intent.on_stopped_account();
        let verb = format!("{intent:?}");
        let mut c = alt_stopped_resting();
        // the refusal on an order's line or twin (`stopped_said`), or an arm's note that carries it
        let stopped = [NoteCoreConditionalId::AccountStopped.word()];
        let refusals = |c: &mut CoreThread<RecordingClient<OrderSessions>>| {
            stopped_said(c) + said_notes(c, &stopped).len()
        };
        let (said_before, sent_before) = (refusals(&mut c), c.engine(1).client.submissions.len());
        c.apply_intent_routed(intent, 11, OrderCancelIntent::Unspecified, EngineRoute::Engine(1));
        let said = refusals(&mut c) > said_before;
        let reached = c.engine(1).client.submissions.len() > sent_before
            || !c.engine(1).client.modifies.is_empty()
            || !c.cold.emulated.cond_engine.is_empty();
        let ok = match answer {
            S::Refused => said && !reached,
            S::Passes | S::AsLowered => !said,
        };
        if !ok {
            failures.push(format!("{verb}: {answer:?}, said {said}, reached {reached}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // a verb that passes reaches the stopped client: its cancel and its confirm are what it stays attached for
    let mut c = alt_stopped_resting();
    let a2 = key("a2");
    let cancels = c.engine(1).client.cancels.len();
    c.apply_intent(OrderIntent::Cancel(a2), 11);
    c.apply_intent(OrderIntent::Confirm(a2), 12);
    assert_eq!(c.engine(1).client.cancels.len(), cancels + 1, "the cancel reached the client");
    assert_eq!(c.engine(1).client.confirms, vec!["a2".to_string()], "and so did the confirm");
}

/// An order for a venue no engine claims goes to engine 0 (`unwrap_or(0)`); when engine 0 is a STOPPED
/// primary it is refused all the same.
#[test]
fn an_unrouted_order_that_falls_to_a_stopped_primary_is_refused() {
    let mut c = two_accounts(CoreConfig::default());
    c.apply_account_change(
        AccountChange::StopEngine {
            not_running: stop_of(vike_model::accounts::account_keys::AccountLabel::Default),
        },
        10,
    );
    assert!(c.is_retired(0));
    let before = c.engine(0).client.submissions.len();
    let order_client_ids = c.apply_intent_routed(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: key("orphan"),
            venue: vike_model::Venue::Deribit,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Market,
            ..Default::default()
        })),
        11,
        OrderCancelIntent::Unspecified,
        EngineRoute::Payload,
    );
    assert_eq!(order_client_ids, vec!["orphan".to_string()]);
    assert_eq!(sent_since(&c, 0, before), 0, "the stopped primary's client was sent the order");
}
