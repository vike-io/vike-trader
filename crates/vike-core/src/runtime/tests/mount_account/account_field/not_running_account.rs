//! Decision 0156 item 2: an order to an account that does not run neither vanishes nor reaches a simulator, verb by verb.

use super::*;

/// The node's list of accounts it does NOT run (decision 0156): okx's DEFAULT account and binance's
/// `ALT`, each with the reason word the mount gave it.
fn not_running_list() -> Vec<vike_execution::ArmingNotRunningView> {
    use vike_model::accounts::account_keys::AccountNamed;
    vec![
        vike_execution::ArmingNotRunningView {
            account: AccountNamed::of(
                "okx",
                vike_model::accounts::account_keys::AccountLabel::Default,
            ),
            tier: Some(vike_model::AccountTier::Live),
            reason: "no credentials".to_string(),
            block: Some(vike_model::ArmingBlock::NoCredentials),
            refusal_id: None,
        },
        vike_execution::ArmingNotRunningView {
            account: AccountNamed::of(CANON.word(), alt()),
            tier: Some(vike_model::AccountTier::Demo),
            reason: "flags.tradehub_live off".to_string(),
            block: Some(vike_model::ArmingBlock::LiveSwitchOff),
            refusal_id: None,
        },
    ]
}

/// ⚠ **DECISION 0156 ITEM 2: AN ORDER TO AN ACCOUNT THAT DOES NOT RUN NEITHER VANISHES NOR REACHES
/// A SIMULATOR.** The node runs ONE engine (binance's default account, a recording client standing
/// in for whatever book it is); okx's default account and binance's `ALT` do not run. Before the
/// decision each of them had a PAPER engine standing in under its own name, and an order to one
/// was filled by that simulator. Now:
///
/// * an order NAMING `ALT` is refused before anything is minted — no order client id exists to vanish — and
///   the refusal says the account does not run and WHY (`flags.tradehub_live off`), on the surface
///   an operator reads;
/// * an ACCOUNT-LESS order for okx — whose default account does not run — is refused the same way,
///   naming its reason (`no credentials`). This is the arm the decision made reachable: a venue the
///   core holds no engine for used to route to engine 0 (`an_unknown_venue_still_routes_to_engine_zero`
///   keeps that for a venue nobody NAMED), which here would be BINANCE's book;
/// * nothing reaches ANY engine's client — not the one engine this node runs, and there is no
///   other.
///
/// CONTROL: the account that runs takes its order, so the refusals are the list's doing.
#[test]
fn an_order_to_an_account_that_does_not_run_neither_vanishes_nor_reaches_a_simulator() {
    let mut core = core_of(
        engine(CANON.word(), 1_000.0),
        Vec::new(),
        CoreConfig { seed_cash: 1_000.0, not_running: not_running_list(), ..CoreConfig::default() },
    );

    let order_client_ids =
        core.apply_intent(OrderIntent::Submit(Box::new(open_order_for(CANON.word(), alt()))), 1);
    assert!(
        order_client_ids.is_empty(),
        "refused before the mint, so no order client id can vanish: {order_client_ids:?}"
    );
    let note = refusal_note(&core).expect("the refusal is SAID");
    let not_running = vike_model::RefusalOrderAccount::NotRunning {
        verb: "submit",
        account: alt(),
        venue: CANON,
        reason: "flags.tradehub_live off".to_string(),
    };
    assert_eq!(note, not_running.error_code(), "names the account, says it does not run, and WHY");
    assert_eq!(submitted_anywhere(&core), 0, "nothing reached any venue client");

    let order_client_ids = core.apply_intent(OrderIntent::Submit(Box::new(open_order("okx"))), 2);
    assert!(
        order_client_ids.is_empty(),
        "an account-less order for okx is refused too: {order_client_ids:?}"
    );
    let words: Vec<&str> = vike_model::RefusalOrderAccountId::WORDS.to_vec();
    let note = crate::runtime::test_support::said_notes(&core, &words)
        .pop()
        .expect("the okx refusal is SAID");
    assert!(not_running_on(&note, Venue::Okx, "no credentials"), "{note:?}");
    assert_eq!(
        submitted_anywhere(&core),
        0,
        "…and it did NOT fall through to binance's book, the engine-0 fallback"
    );

    // CONTROL: the account that RUNS takes its order.
    let order_client_ids =
        core.apply_intent(OrderIntent::Submit(Box::new(open_order(CANON.word()))), 3);
    assert_eq!(order_client_ids.len(), 1, "binance's default account runs: {order_client_ids:?}");
    assert_eq!(core.engine(0).client.submissions.len(), 1, "…and its order reached its own book");
}

/// One of every verb on `venue`, naming no account.
fn every_verb_on(venue: &str) -> Vec<OrderIntent> {
    let tif = vike_model::TimeInForce::Gtc;
    let x = || vike_order_sessions::test_support::key("x1");
    let typed = vike_model::Venue::from_word(venue).expect("a roster venue");
    vec![
        OrderIntent::Submit(Box::new(open_order(venue))),
        OrderIntent::SubmitBatch(vec![open_order(venue)]),
        OrderIntent::Cancel(x()),
        OrderIntent::CancelBatch(vec![x()]),
        OrderIntent::Modify {
            order_client_id: x(),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        },
        OrderIntent::Confirm(x()),
        OrderIntent::MassCancel { venue: Some(typed), symbol: None, account: None },
        OrderIntent::Flatten { venue: typed, symbol: SYMBOL.into(), account: None },
        OrderIntent::MarketExit { venue: Some(typed), account: None },
        OrderIntent::Bracket(Box::new(vike_model::OrderBracket {
            venue: typed,
            ..bracket_for(None)
        })),
        OrderIntent::ArmConditional(vike_model::ConditionalIntent {
            venue: typed,
            symbol: SYMBOL.into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        OrderIntent::DisarmConditional { arm_id: vike_order_sessions::test_support::key("a1") },
        OrderIntent::Combo(Box::new(vike_model::OrderCombo {
            venue: typed,
            side: 1,
            qty: 1.0,
            legs: vec![
                vike_model::OrderComboLeg { symbol: "BTCUSDT".into(), ratio: 1, limit: None },
                vike_model::OrderComboLeg { symbol: "ETHUSDT".into(), ratio: -1, limit: None },
            ],
            net_limit: Some(0.01),
            time_in_force: tif,
            account: None,
            order_client_id: None,
        })),
        OrderIntent::OrderList(Box::new(vike_model::OrderList {
            venue: typed,
            symbol: SYMBOL.into(),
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
                order_client_id: None,
            }],
            account: None,
        })),
        OrderIntent::Exercise(Box::new(vike_model::ExerciseSpec {
            venue: typed,
            symbol: "BTC-27MAR26-100000-C".into(),
            qty: 1.0,
            account: None,
        })),
        OrderIntent::Rebalance(Box::new(vike_model::RebalanceRequest {
            label: "basket".into(),
            legs: vec![vike_model::RebalanceLeg { leg: SYMBOL.into(), weight: 0.5 }],
            options: vike_model::RebalanceOptions::default(),
            id: None,
        })),
    ]
}

/// **THE RULE'S VERB TABLE, WALKED** (the owner's A2 of 2026-11-29): every verb naming no account, on okx, whose
/// DEFAULT account does not run (`not_running_list`), goes to a fresh core running only binance's default account,
/// and the not-running refusal (`no credentials`) is said for exactly the verbs `OrderIntent::account_address` says
/// open on ONE book naming none (a batch's leg is one), none of which reaches binance's book. A bracket, an order
/// list, a combo, an arm and an exercise fell to engine 0 before, binance's book: the submit alone asked.
#[test]
fn the_default_not_running_refusal_fires_for_exactly_the_verbs_its_table_names() {
    use vike_model::OrderIntentAccount as A;
    let walk = every_verb_on("okx");
    crate::runtime::test_support::assert_every_order_verb_once(&walk);
    let mut failures = Vec::new();
    for intent in walk {
        // a rebalance's children each ask as a submit of their own (`EachLeg`), but a COMMAND carrying one is refused
        // whole before any account question: it is a strategy's verb (`apply_intent_routed`'s arm)
        let commanded_rebalance = matches!(intent, OrderIntent::Rebalance(_));
        let expected = !commanded_rebalance
            && matches!(intent.account_address(), A::OneBook { account: None, .. } | A::EachLeg);
        let verb = format!("{intent:?}");
        let mut core = core_of(
            engine(CANON.word(), 1_000.0),
            Vec::new(),
            CoreConfig {
                seed_cash: 1_000.0,
                not_running: not_running_list(),
                ..CoreConfig::default()
            },
        );
        core.apply_intent(intent, 1);
        let said = crate::runtime::test_support::said(&core)
            .iter()
            .any(|code| not_running_on(code, Venue::Okx, "no credentials"));
        let reached = submitted_anywhere(&core) > 0
            || !core.engine(0).registry.is_empty()
            || !core.cold.emulated.cond_engine.is_empty();
        if said != expected || (expected && reached) {
            failures.push(format!(
                "{verb}: said {said}, table {expected}, reached binance's book {reached}; ring {:?}",
                core.hot.recent
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
