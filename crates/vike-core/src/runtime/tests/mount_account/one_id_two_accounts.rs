//! **One order client id on two accounts is two orders** (decision 0207's point 5 and its amendment of 2026-11-28):
//! the core's name index files each under its engine (`crates/vike-core/src/runtime/order_facts.rs`'s `CoreOrders`),
//! a venue event of the id takes the engine of the gateway ring it came out of, and a verb that names the order by
//! its text alone is refused in words while two accounts hold it, nothing sent.

use super::*;
use vike_execution::BalanceMode;
use vike_model::orders::client_id::{
    OrderClientIdGenerator, OrderClientIdIntent, OrderClientIdLabels, OrderClientIdPlan,
    OrderClientIdSource, OrderClientIdStrategyCode,
};
use vike_order_sessions::OrderSessions;

/// A perpetual on binance, whose STOP cannot be modified in place (the Algo Service).
const PERP: &str = "BTCUSDT.P";
/// The default account's route key (and the venue's word), and the labelled one's.
const DEFAULT_KEY: &str = "binance";
const ALT_KEY: &str = "binance#ALT";

fn perp_engine(route_key: &str) -> Engine<RecordingClient<OrderSessions>> {
    let mut e = Engine::new(
        Account::new(10_000.0, CANON, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        CANON,
        PERP,
    );
    e.share_sessions(vike_order_sessions::test_support::table());
    e.route_key = vike_execution::testing::account_key(route_key);
    e.collect_applied_fills = true;
    e
}

/// The default binance account (engine 0) and `binance#ALT` (engine 1).
fn two_accounts() -> CoreThread<RecordingClient<OrderSessions>> {
    core_of(
        perp_engine(DEFAULT_KEY),
        vec![(10_000.0, perp_engine(ALT_KEY))],
        CoreConfig { seed_cash: 10_000.0, ..CoreConfig::default() },
    )
}

/// A v2 id the CLI minted under ITS OWN session: the explicit id an operator's order carries (decision 0270).
fn cli_id() -> OrderClientId {
    let mut ids = OrderClientIdGenerator::resume("W00000000beef".into(), 0);
    OrderClientIdPlan::NEUTRAL.mint(
        &mut ids,
        OrderClientIdLabels::new(
            OrderClientIdSource::Cli,
            OrderClientIdStrategyCode::NONE,
            OrderClientIdIntent::of(-1, true, false, 0.0),
        ),
    )
}

/// A reduce-only sell stop of 1 on `account`, under the operator's `order_client_id`.
fn stop_on(account: AccountLabel, order_client_id: &OrderClientId) -> Box<OrderRequest> {
    Box::new(OrderRequest {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: vike_model::Venue::from_word(DEFAULT_KEY).expect("a venue word"),
        account: Some(account),
        symbol: PERP.into(),
        side: -1,
        qty: 1.0,
        order_type: vike_model::OrderType::Stop,
        trigger_price: Some(90_000.0),
        reduce_only: true,
        ..Default::default()
    })
}

/// A limit buy of 1 at 100 on `account`, under the operator's `order_client_id`.
fn limit_on(account: AccountLabel, order_client_id: &OrderClientId) -> Box<OrderRequest> {
    Box::new(OrderRequest {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: vike_model::Venue::from_word(DEFAULT_KEY).expect("a venue word"),
        account: Some(account),
        symbol: PERP.into(),
        side: 1,
        qty: 1.0,
        price: Some(100.0),
        order_type: vike_model::OrderType::Limit,
        ..Default::default()
    })
}

/// `event` as it arrives out of the gateway ring of the account `ring` names (a route key).
fn in_ring(ring: &str, sequence: u64, event: Event) -> Ingest {
    Ingest::GatewayEvent(Box::new(vike_execution::GatewayEvent {
        event,
        route_key: vike_execution::testing::account_key(ring),
        cursor: vike_model::EventRingCursor { gateway_epoch: 1, sequence, timestamp_ms: 0 },
    }))
}

/// The venue of the account `ring` names answers its order `order_client_id`, in that account's ring.
fn accept_in(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    ring: &str,
    order_client_id: &OrderClientId,
    sequence: u64,
) {
    let answers = [
        Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            timestamp: 0,
        }),
        Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
            venue_order_id: Some(format!("v-{ring}-{order_client_id}").into()),
            timestamp: 0,
        }),
    ];
    for (n, event) in answers.into_iter().enumerate() {
        c.dispatch(in_ring(ring, sequence + n as u64, event));
    }
}

/// The core's number of the order engine `engine`'s registry holds under `order_client_id`.
fn number_on(
    c: &CoreThread<RecordingClient<OrderSessions>>,
    engine: usize,
    order_client_id: &OrderClientId,
) -> Option<vike_execution::OrderCoreId> {
    let registry = &c.engine(engine).registry;
    let at =
        registry.get_index_of(&vike_order_sessions::test_support::key(order_client_id.as_str()))?;
    registry.handle(at)?.order_core_id
}

fn status_on(
    c: &CoreThread<RecordingClient<OrderSessions>>,
    engine: usize,
    order_client_id: &OrderClientId,
) -> Option<vike_model::OrderStatus> {
    c.engine(engine)
        .registry
        .get(&vike_order_sessions::test_support::key(order_client_id.as_str()))
        .map(|o| o.status)
}

/// Both accounts hold a resting limit under the one explicit id `x`, each answered by its own venue.
fn both_holding(x: &OrderClientId) -> CoreThread<RecordingClient<OrderSessions>> {
    let mut c = two_accounts();
    c.apply_intent(OrderIntent::Submit(limit_on(default_account(), x)), 0);
    c.apply_intent(OrderIntent::Submit(limit_on(alt(), x)), 0);
    accept_in(&mut c, DEFAULT_KEY, x, 1);
    accept_in(&mut c, ALT_KEY, x, 1);
    c
}

/// THE ROOT: one explicit id sent to two accounts (decision 0207's point 5: neither engine holds it for the other)
/// is two orders under two numbers. Before, `intern_order` found the name and gave the second order the first one's
/// number, so the two shared one set of facts (engine, row, mount, the strategy's address).
#[test]
fn one_explicit_id_on_two_accounts_is_two_orders_under_two_numbers() {
    let mut c = two_accounts();
    assert!(c.rare & RARE_MULTI_ACCOUNT != 0, "premise: two accounts of one exchange");
    let x = cli_id();
    assert_eq!(
        c.apply_intent(OrderIntent::Submit(stop_on(default_account(), &x)), 0),
        std::slice::from_ref(&x)
    );
    assert_eq!(
        c.apply_intent(OrderIntent::Submit(stop_on(alt(), &x)), 0),
        std::slice::from_ref(&x),
        "0207 point 5: ALT's engine holds no such id"
    );
    let (a, b) = (number_on(&c, 0, &x), number_on(&c, 1, &x));
    assert!(a.is_some() && b.is_some(), "premise: both orders are numbered: {a:?} {b:?}");
    assert_ne!(a, b, "two orders on two accounts under two numbers");
}

/// THE ROUTE: each account's answer and fill of its order, in its own ring, is folded into its own book. Before, the
/// order-client-id rung (asked before the ring) followed the one number's row to the account that numbered the name
/// last, and the default account's fill was booked into ALT's.
#[test]
fn a_fill_of_the_first_accounts_order_is_booked_into_the_first_account() {
    let x = cli_id();
    let mut c = both_holding(&x);
    assert_eq!(
        (status_on(&c, 0, &x), status_on(&c, 1, &x)),
        (Some(vike_model::OrderStatus::Accepted), Some(vike_model::OrderStatus::Accepted)),
        "each account's venue answered its own order"
    );
    let fill = vike_model::events::FillEvent {
        trade_id: vike_model::events::TradeId::prefixed("t-", format_args!("{x}-default")),
        order_client_id: vike_order_sessions::test_support::key(x.as_str()),
        venue: vike_model::Venue::from_word(DEFAULT_KEY).expect("a venue word"),
        symbol: PERP.into(),
        side: 1,
        last_qty: 1.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "maker".to_string().into(),
        timestamp: 0,
        mark_price: None,
        position_side: vike_model::events::PositionSide::Both,
    };
    c.dispatch(in_ring(DEFAULT_KEY, 3, Event::Fill(fill)));
    let held = |e: usize| {
        c.engine(e).position_size_of_key(PERP.into(), vike_model::events::PositionSide::Both)
    };
    assert_eq!((held(0), held(1)), (1.0, 0.0), "the default account's fill, in its own book");
}

/// An event of the shared id that came out of NO ring names neither account: it is folded into neither (the
/// UNATTRIBUTED lane), where before it went to the account that numbered the name last.
#[test]
fn an_event_of_a_shared_id_with_no_ring_folds_into_neither_account() {
    let mut c = two_accounts();
    let x = cli_id();
    c.apply_intent(OrderIntent::Submit(limit_on(default_account(), &x)), 0);
    c.apply_intent(OrderIntent::Submit(limit_on(alt(), &x)), 0);
    c.dispatch(Ingest::Event(Event::OrderAccepted(vike_model::events::OrderAccepted {
        order_client_id: vike_order_sessions::test_support::key(x.as_str()),
        venue_order_id: Some("v-1".into()),
        timestamp: 0,
    })));
    assert_eq!(
        (status_on(&c, 0, &x), status_on(&c, 1, &x)),
        (Some(vike_model::OrderStatus::Initialized), Some(vike_model::OrderStatus::Initialized)),
        "neither order took the answer"
    );
}

/// A verb that names the order by its text alone (Cancel, CancelBatch, Confirm, Modify:
/// `OrderIntent::order_client_ids_named_by_text`) while two accounts hold the id is refused in words and sends
/// nothing; a batch naming it is refused whole, its other ids included.
#[test]
fn a_verb_by_text_on_an_id_two_accounts_hold_is_refused_and_sends_nothing() {
    let x = cli_id();
    let mut c = both_holding(&x);
    c.apply_intent(OrderIntent::Submit(limit_on(alt(), &oid("alt-only"))), 0);
    accept_in(&mut c, ALT_KEY, &oid("alt-only"), 3);

    c.apply_intent(OrderIntent::Cancel(vike_order_sessions::test_support::key(x.as_str())), 1);
    c.apply_intent(
        OrderIntent::CancelBatch(vec![
            vike_order_sessions::test_support::key(x.as_str()),
            vike_order_sessions::test_support::key("alt-only"),
        ]),
        2,
    );
    c.apply_intent(OrderIntent::Confirm(vike_order_sessions::test_support::key(x.as_str())), 3);
    c.apply_intent(
        OrderIntent::Modify {
            order_client_id: vike_order_sessions::test_support::key(x.as_str()),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        },
        4,
    );

    for e in [0, 1] {
        let client = &c.engine(e).client;
        assert!(
            !client.cancels.iter().any(|c| *c == x),
            "engine {e}: no cancel of {x}: {:?}",
            client.cancels
        );
        assert!(client.confirms.is_empty(), "engine {e}: no confirm");
        assert!(client.modifies.is_empty(), "engine {e}: no modify");
    }
    assert!(
        !c.engine(1).client.cancels.contains(&"alt-only".to_string()),
        "the batch is refused whole"
    );
    assert_eq!(c.engine(0).client.submissions.len(), 1, "nothing placed in the default account");
    assert_eq!(c.engine(1).client.submissions.len(), 2, "nothing placed in ALT");
    let refusals = crate::runtime::test_support::said_notes(
        &c,
        &[vike_model::RefusalOrderClientIdId::OnSeveralAccounts.word()],
    );
    for verb in ["cancel", "cancel batch", "confirm", "modify"] {
        let several = vike_model::RefusalOrderClientId::OnSeveralAccounts {
            verb,
            order: x.clone(),
            books: vike_errors::List::texts([DEFAULT_KEY, ALT_KEY]),
        };
        let said = refusals.iter().filter(|r| **r == several.error_code()).count();
        assert!(said >= 1, "the {verb} is refused, naming both accounts: {:?}", c.hot.recent);
    }
}

/// **An operator's modify of an id two accounts hold, the first account's copy ENDED, is answered once** (review round
/// 12's M-1, `CoreThread::apply_answers_ended_modify`): the apply refuses it as on several accounts, and the unheld
/// modify's report says nothing of its own. Before, it also said `ReplaceNotResting` of the ended copy, while ALT's
/// still rests.
#[test]
fn a_modify_of_a_shared_id_whose_first_copy_ended_is_answered_once() {
    let x = cli_id();
    let mut c = both_holding(&x);
    let canceled = Event::OrderCanceled(vike_model::events::OrderCanceled {
        order_client_id: vike_order_sessions::test_support::key(x.as_str()),
        timestamp: 0,
        error: None,
        cause: vike_model::events::CancelCause::Venue,
        filled_qty: None,
    });
    c.dispatch(in_ring(DEFAULT_KEY, 3, canceled));
    assert_eq!(
        (status_on(&c, 0, &x), status_on(&c, 1, &x)),
        (Some(vike_model::OrderStatus::Canceled), Some(vike_model::OrderStatus::Accepted)),
        "PREMISE: the default account's copy ended, ALT's rests"
    );
    c.dispatch(Ingest::Command(Command::Order(OrderIntent::Modify {
        order_client_id: vike_order_sessions::test_support::key(x.as_str()),
        new_qty: None,
        new_price: Some(101.0),
        new_trigger_price: None,
    })));
    c.drain_delivered();
    let several = crate::runtime::test_support::said_notes(
        &c,
        &[vike_model::RefusalOrderClientIdId::OnSeveralAccounts.word()],
    );
    assert_eq!(several.len(), 1, "refused as on several accounts: {:?}", c.hot.recent);
    let modify_lines = crate::runtime::test_support::twin_errors(
        &c,
        vike_model::events::EventKind::OrderModifyRejected,
    );
    assert!(modify_lines.is_empty(), "and nothing else is said: {modify_lines:?}");
}

/// The same verbs on an id ONE account holds reach it as they always did.
#[test]
fn a_verb_by_text_on_an_id_one_account_holds_reaches_it() {
    let mut c = two_accounts();
    c.apply_intent(OrderIntent::Submit(limit_on(alt(), &oid("alt-only"))), 0);
    accept_in(&mut c, ALT_KEY, &oid("alt-only"), 1);
    c.apply_intent(OrderIntent::Confirm(vike_order_sessions::test_support::key("alt-only")), 1);
    c.apply_intent(OrderIntent::Cancel(vike_order_sessions::test_support::key("alt-only")), 2);
    assert_eq!(c.engine(1).client.confirms, ["alt-only"]);
    assert_eq!(c.engine(1).client.cancels, ["alt-only"]);
    assert!(c.engine(0).client.cancels.is_empty() && c.engine(0).client.confirms.is_empty());
}

/// THE SUCCESSOR (decision 0207's amendment of 2026-11-28): the default account's order is modified cancel-then-new
/// (its successor `…R1`), then ALT places the same explicit id. ALT's modify of it by text is refused, so no
/// successor of ALT's can take the default account's `…R1`; were one placed, it would be filed under ALT's engine
/// (a successor is numbered on the engine it is placed on).
#[test]
fn the_successor_of_a_shared_id_cannot_take_the_other_accounts_number() {
    let mut c = two_accounts();
    let x = cli_id();
    c.apply_intent(OrderIntent::Submit(stop_on(default_account(), &x)), 0);
    accept_in(&mut c, DEFAULT_KEY, &x, 1);
    c.apply_intent(
        OrderIntent::Modify {
            order_client_id: vike_order_sessions::test_support::key(x.as_str()),
            new_qty: None,
            new_price: Some(91_000.0),
            new_trigger_price: None,
        },
        10,
    );
    let r1 = c.engine(0).client.submissions.last().expect("the replacement").order_client_id;
    assert_ne!(
        r1,
        vike_order_sessions::test_support::key(x.as_str()),
        "premise: the default account's replacement was placed new-first"
    );
    let first = number_on(&c, 0, &vike_order_sessions::test_support::name(r1));
    assert!(first.is_some(), "premise: the successor is numbered");

    c.apply_intent(OrderIntent::Submit(stop_on(alt(), &x)), 20);
    accept_in(&mut c, ALT_KEY, &x, 1);
    c.apply_intent(
        OrderIntent::Modify {
            order_client_id: vike_order_sessions::test_support::key(x.as_str()),
            new_qty: None,
            new_price: Some(92_000.0),
            new_trigger_price: None,
        },
        30,
    );
    assert_eq!(c.engine(1).client.submissions.len(), 1, "ALT's modify by text places nothing");
    assert!(!c.engine(1).registry.contains_key(&r1));
    assert_eq!(
        number_on(&c, 0, &vike_order_sessions::test_support::name(r1)),
        first,
        "the default account's successor keeps its number"
    );
}

/// Every reader that knows the order's engine reads that engine's facts: its mount, and the row a seed files. A
/// release of one account's order leaves the other's number bound.
#[test]
fn each_accounts_facts_are_read_on_its_own_engine() {
    let x = cli_id();
    let mut c = both_holding(&x);
    let (a, b) = (number_on(&c, 0, &x).expect("numbered"), number_on(&c, 1, &x).expect("numbered"));
    for (id, mount) in [(a, 0), (b, 1)] {
        if let Some(f) = c.hot.orders.get_mut(id) {
            f.mount = Some(mount);
        }
    }
    assert_eq!(c.mount_of_name_on(Some(0), &x), Some(0));
    assert_eq!(c.mount_of_name_on(Some(1), &x), Some(1));
    assert_eq!(c.mount_of_name(&x), None, "the text alone names neither");
    assert_eq!(c.set_row_of_name(&x, 1), b, "a seed of ALT's row files ALT's order");
    assert_eq!(c.set_row_of_name(&x, 0), a, "…and the default account's its own");

    if let Some(f) = c.hot.orders.get_mut(b) {
        (f.mount, f.row) = (None, None);
    }
    assert!(c.release_order(b), "ALT's order is freed");
    assert_eq!(number_on(&c, 0, &x), Some(a), "the default account's number stays bound");
    assert_eq!(number_on(&c, 1, &x), None);
}

/// One of every verb, carrying `x` wherever the verb carries an order client id (or an arm id).
fn every_verb(x: &OrderClientId) -> Vec<OrderIntent> {
    let tif = vike_model::TimeInForce::Gtc;
    let combo_leg = |symbol: &str, ratio| vike_model::OrderComboLeg {
        symbol: symbol.into(),
        ratio,
        limit: None,
    };
    vec![
        OrderIntent::Submit(limit_on(default_account(), x)),
        OrderIntent::SubmitBatch(vec![*limit_on(alt(), x)]),
        OrderIntent::Cancel(vike_order_sessions::test_support::key(x.as_str())),
        OrderIntent::CancelBatch(vec![vike_order_sessions::test_support::key(x.as_str())]),
        OrderIntent::Modify {
            order_client_id: vike_order_sessions::test_support::key(x.as_str()),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        },
        OrderIntent::Confirm(vike_order_sessions::test_support::key(x.as_str())),
        OrderIntent::MassCancel {
            venue: Some(vike_model::Venue::Binance),
            symbol: Some(PERP.into()),
            account: None,
        },
        OrderIntent::Flatten {
            venue: vike_model::Venue::Binance,
            symbol: PERP.into(),
            account: None,
        },
        OrderIntent::MarketExit { venue: None, account: None },
        OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: vike_model::Venue::Binance,
            symbol: PERP.into(),
            side: 1,
            qty: 1.0,
            entry_price: Some(100.0),
            stop_loss: 90.0,
            take_profit: 110.0,
            account: Some(alt()),
            order_client_id: Some(vike_order_sessions::test_support::key(x.as_str())),
        })),
        OrderIntent::ArmConditional(vike_model::ConditionalIntent {
            venue: vike_model::Venue::Binance,
            symbol: PERP.into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        OrderIntent::DisarmConditional {
            arm_id: vike_order_sessions::test_support::key(x.as_str()),
        },
        OrderIntent::Combo(Box::new(vike_model::OrderCombo {
            venue: vike_model::Venue::Binance,
            side: 1,
            qty: 1.0,
            legs: vec![combo_leg("BTCUSDT", 1), combo_leg("ETHUSDT", -1)],
            net_limit: Some(0.01),
            time_in_force: tif,
            account: Some(alt()),
            order_client_id: Some(vike_order_sessions::test_support::key(x.as_str())),
        })),
        OrderIntent::OrderList(Box::new(vike_model::OrderList {
            venue: vike_model::Venue::Binance,
            symbol: PERP.into(),
            legs: vec![vike_model::OrderListLeg {
                side: 1,
                qty: 1.0,
                order_type: vike_model::OrderType::Limit,
                price: Some(95.0),
                trigger_price: None,
                trail: None,
                reduce_only: false,
                time_in_force: tif,
                parent: None,
                contingency: None,
                linked: Vec::new(),
                order_client_id: Some(vike_order_sessions::test_support::key(x.as_str())),
            }],
            account: Some(alt()),
        })),
        OrderIntent::Exercise(Box::new(vike_model::ExerciseSpec {
            venue: vike_model::Venue::Binance,
            symbol: "BTC-27MAR26-100000-C".into(),
            qty: 1.0,
            account: Some(alt()),
        })),
        // labelled with the shared id's text: a label is no order id
        OrderIntent::Rebalance(Box::new(vike_model::RebalanceRequest {
            label: x.as_str().into(),
            legs: vec![vike_model::RebalanceLeg { leg: PERP.into(), weight: 0.5 }],
            options: vike_model::RebalanceOptions::default(),
            id: None,
        })),
    ]
}

/// **THE RULE'S VERB TABLE, WALKED** (the owner's architecture of 2026-11-28): every verb, carrying the shared id
/// wherever it carries one, goes to a core whose two accounts both hold that id, and the several-accounts refusal is
/// said for exactly the verbs `OrderIntent::order_client_ids_named_by_text` names the id for: the table the core
/// asks is the table that fires.
#[test]
fn the_several_accounts_refusal_fires_for_exactly_the_verbs_its_table_names() {
    let x = cli_id();
    let every = every_verb(&x);
    crate::runtime::test_support::assert_every_order_verb_once(&every);
    let several = vike_model::RefusalOrderClientIdId::OnSeveralAccounts.word();
    for intent in every {
        let named = intent.order_client_ids_named_by_text().is_some_and(|(_, ids)| {
            ids.contains(&vike_order_sessions::test_support::key(x.as_str()))
        });
        let verb = format!("{intent:?}");
        let mut c = both_holding(&x);
        c.apply_intent(intent, 5);
        let said = crate::runtime::test_support::said_notes(&c, &[several])
            .iter()
            .any(|r| crate::runtime::test_support::texts(r).iter().any(|t| *t == *x.as_str()));
        assert_eq!(
            said, named,
            "{verb}: refused for the shared id exactly when the table names it"
        );
    }
    // the table names the id for the four text verbs, so the walk is not vacuous
    let named =
        every_verb(&x).iter().filter(|i| i.order_client_ids_named_by_text().is_some()).count();
    assert_eq!(named, 4, "cancel, cancel batch, modify, confirm");
}
