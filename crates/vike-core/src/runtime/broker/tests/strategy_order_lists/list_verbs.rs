//! The list verbs (group, OCO, ladder) and the combo: buffered as one, lowered whole or refused whole in words.

use super::*;
use vike_order_sessions::OrderSessions;

/// Each verb buffers ONE list in the order-list lane and nothing in another: `submit_oco` links its two legs
/// OCO to each other (their own links replaced), `submit_ladder` buffers `vike_model::build_ladder`'s legs or
/// its refusal in words, `submit_group` its legs verbatim.
#[test]
fn each_verb_buffers_one_list_linked_as_it_says() {
    let mut b = LiveBrokerState {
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
    };
    let (take_profit, stop_loss) = pair();
    let stale = OrderListLeg {
        parent: Some(7),
        contingency: Some(ContingencyType::Ouo),
        linked: vec![3],
        ..stop_loss.clone()
    };
    b.submit_oco(take_profit.clone(), stale);
    b.submit_ladder(1, 2.0, Some(100.0), 95.0, targets());
    b.submit_ladder(1, 2.0, Some(100.0), 95.0, vec![LadderTarget { price: 105.0, qty: 3.0 }]);
    b.submit_group(vec![take_profit.clone(), stop_loss.clone()]);

    assert!(b.submissions.is_empty() && b.brackets.is_empty() && b.order_emulation_arms.is_empty());
    let [oco, good, past, group] = b.order_lists.as_slice() else {
        panic!("one list per verb call, got {}", b.order_lists.len())
    };
    let oco_to = |leg: &OrderListLeg, other| OrderListLeg {
        contingency: Some(ContingencyType::Oco),
        linked: vec![other],
        ..leg.clone()
    };
    assert_eq!(
        oco.legs,
        Ok(vec![oco_to(&take_profit, 1), oco_to(&stop_loss, 0)]),
        "the verb's links, not the leg's"
    );
    let want =
        vike_model::build_ladder(&ladder(Venue::Sim, "", targets())).expect("a good ladder").legs;
    assert_eq!(good.legs, Ok(want));
    let words = vike_model::build_ladder(&ladder(
        Venue::Sim,
        "",
        vec![LadderTarget { price: 105.0, qty: 3.0 }],
    ))
    .expect_err("targets past the entry's size");
    assert_eq!(past.legs, Err(words));
    assert_eq!(group.legs, Ok(vec![take_profit, stop_loss]), "verbatim");
    assert!(
        b.order_lists.iter().all(|l| l.ids.is_empty() && l.labels.is_empty()),
        "an inherent verb's list mints no id"
    );
}

/// **A buffered list reaches the core as ONE `OrderList`** (never one intent per leg), with the drain's venue
/// and symbol stamped and no account (the mount's route names it), and nothing is denied.
#[test]
fn a_buffered_list_reaches_the_core_as_one_order_list() {
    let dir = crate::scratch::Scratch::reserved("strategy-order-list-reaches-the-core");
    let (_, heard, intents) = run(&dir, |b| {
        let (take_profit, stop_loss) = pair();
        b.submit_oco(take_profit, stop_loss);
        b.submit_ladder(1, 2.0, Some(100.0), 95.0, targets());
    });

    let lists: Vec<&vike_model::OrderList> = intents
        .iter()
        .map(|i| match i {
            OrderIntent::OrderList(spec) => spec.as_ref(),
            other => panic!("only order lists were buffered: {other:?}"),
        })
        .collect();
    assert_eq!(lists.len(), 2, "one intent per list: {intents:?}");
    let (take_profit, stop_loss) = pair();
    let oco = vike_model::OrderList {
        venue: VENUE,
        symbol: SYM.into(),
        legs: vec![
            OrderListLeg {
                contingency: Some(ContingencyType::Oco),
                linked: vec![1],
                ..take_profit
            },
            OrderListLeg { contingency: Some(ContingencyType::Oco), linked: vec![0], ..stop_loss },
        ],
        account: None,
    };
    assert_eq!(*lists[0], oco);
    let want = vike_model::build_ladder(&ladder(VENUE, SYM, targets())).expect("a good ladder");
    assert_eq!(*lists[1], want, "the ladder, its venue and symbol stamped");
    assert!(
        heard.iter().all(|e| !matches!(e.kind, OrderEventKind::Denied { .. })),
        "nothing denied: {heard:?}"
    );
}

/// **A list trades the symbol `place_group` names** (one broker plan, step 12): on a mount that declares
/// `Y` beside its own `X`, a list naming `Y` reaches the core on `Y` (it used to trade the dispatching
/// series whatever it named), one naming nothing trades the mount's own, and one naming a symbol the mount
/// did not declare is refused before anything is minted, each leg hearing the id `place_group` returned for it.
#[test]
fn a_list_trades_the_declared_symbol_it_names() {
    let dir = crate::scratch::Scratch::reserved("strategy-order-list-names-its-symbol");
    let (_, heard, intents) = run_declaring(&dir, vec![MountLeg::same_venue("Y")], |b| {
        let (take_profit, stop_loss) = pair();
        let oco = |label_a: &str, label_b: &str| {
            vec![
                (
                    label_a.to_string(),
                    OrderListLeg {
                        contingency: Some(ContingencyType::Oco),
                        linked: vec![1],
                        ..take_profit.clone()
                    },
                ),
                (
                    label_b.to_string(),
                    OrderListLeg {
                        contingency: Some(ContingencyType::Oco),
                        linked: vec![0],
                        ..stop_loss.clone()
                    },
                ),
            ]
        };
        let y = vike_model::OrderBroker::symbol(b, "Y").expect("the declared leg");
        // `Z` is no symbol the mount declared: the first id past its universe
        let z = SymbolId::from_index(vike_model::OrderBroker::symbols(b).count());
        vike_model::OrderBroker::place_group(b, y, oco("y-tp", "y-sl"));
        vike_model::OrderBroker::place_group(b, SymbolId::OWN, oco("x-tp", "x-sl"));
        vike_model::OrderBroker::place_group(b, z, oco("z-tp", "z-sl"));
    });

    let symbols: Vec<&str> = intents
        .iter()
        .map(|i| match i {
            OrderIntent::OrderList(spec) => spec.symbol.as_str(),
            other => panic!("only order lists were buffered: {other:?}"),
        })
        .collect();
    assert_eq!(symbols, ["Y", SYM], "the named leg, then the mount's own; Z is not journaled");
    let refused: Vec<Option<OrderStrategyId>> = heard
        .iter()
        .filter(|e| matches!(e.kind, OrderEventKind::Denied { .. }))
        .map(|e| e.order_strategy_id)
        .collect();
    // the Y list took ids 1 and 2, the mount's own 3 and 4, the refused Z list 5 and 6
    assert_eq!(refused, [Some(sid(5)), Some(sid(6))], "each leg of the refused list hears its id");
}

/// **A list the rules refuse is `Denied` WHOLE, in words**: a ladder `build_ladder` refuses, a leg whose
/// terms (`order_terms_refusal`) or lifetime (`lifetime_refusal`: a leg carries no expiry) the submit lane's
/// rules refuse, named by its index, and links `build_order_list` cannot resolve. Nothing is journaled,
/// minted, sent or registered, and the operator's list holds one refusal in the rule's words under a refusal id
/// owned by the mount; an inherent verb's list minted no id, so no order event of it is heard (decision 0313).
#[test]
fn a_list_the_rules_refuse_is_denied_whole_in_words_before_anything_is_minted() {
    let past = vec![LadderTarget { price: 105.0, qty: 3.0 }];
    let unlinked = || {
        let (take_profit, stop_loss) = pair();
        vike_model::OrderList {
            venue: VENUE,
            symbol: SYM.into(),
            legs: vec![take_profit, stop_loss],
            account: None,
        }
    };
    let cases: Vec<(Calls, String)> = vec![
        (
            (|b: &mut LiveBroker| {
                let past = vec![LadderTarget { price: 105.0, qty: 3.0 }];
                b.submit_ladder(1, 2.0, Some(100.0), 95.0, past);
            }) as Calls,
            vike_model::build_ladder(&ladder(VENUE, SYM, past))
                .expect_err("past the entry's size")
                .to_string(),
        ),
        (
            (|b: &mut LiveBroker| {
                let (take_profit, stop_loss) = pair();
                b.submit_oco(take_profit, OrderListLeg { trigger_price: Some(0.0), ..stop_loss });
            }) as Calls,
            format!(
                "leg 1: {}",
                vike_model::order_terms_refusal(
                    &OrderType::Stop,
                    None,
                    Some(0.0),
                    None,
                    None,
                    None,
                    None
                )
                .expect("a stop at zero")
            ),
        ),
        (
            (|b: &mut LiveBroker| {
                let (take_profit, stop_loss) = pair();
                b.submit_oco(
                    OrderListLeg { time_in_force: TimeInForce::Gtd, ..take_profit },
                    stop_loss,
                );
            }) as Calls,
            format!(
                "leg 0: {}",
                vike_model::lifetime_refusal(&OrderType::Limit, TimeInForce::Gtd, None, None, 0)
                    .expect("a gtd with no expiry")
            ),
        ),
        (
            (|b: &mut LiveBroker| {
                let (take_profit, stop_loss) = pair();
                b.submit_group(vec![take_profit, stop_loss]);
            }) as Calls,
            vike_model::build_order_list(
                &unlinked(),
                &[key("a"), key("b")],
                &vike_order_sessions::test_support::table(),
            )
            .expect_err("two legs linked to nothing")
            .to_string(),
        ),
    ];
    for (n, (calls, words)) in cases.into_iter().enumerate() {
        let dir = crate::scratch::Scratch::reserved(&format!("strategy-order-list-refused-{n}"));
        let (c, heard, intents) = run(&dir, calls);

        assert!(intents.is_empty(), "{words}: nothing journaled: {intents:?}");
        assert!(c.hot.engine.client.submissions.is_empty(), "{words}: nothing reaches the venue");
        assert!(c.hot.engine.registry.is_empty(), "{words}: nothing was registered");
        assert_eq!(
            c.hot.order_client_id_gen.state().1,
            0,
            "{words}: validate-then-mint: no order client id burned"
        );
        assert!(
            heard.is_empty(),
            "{words}: an inherent verb's order is heard by no event: {heard:?}"
        );
        let denied = the_listed_denial(&c);
        assert_eq!(
            (
                vike_execution::testing::said(
                    denied.error.map(vike_errors::NestedError::written).as_ref(),
                    ""
                )
                .as_str(),
                denied.denial
            ),
            (words.as_str(), Some(vike_model::RefusalOrderDenial::BrokenList))
        );
        assert_eq!(
            c.mount_of_name(&vike_order_sessions::test_support::name(denied.order_client_id)),
            Some(0),
            "{words}: the mount's"
        );
    }
}

/// A list `place_group` sent that the rules refuse is heard WHOLE, one `Denied` per leg under the ids
/// `place_group` returned, in the rule's words (decision 0313: every refusal of a placing verb is heard).
#[test]
fn a_placed_group_the_rules_refuse_is_heard_under_each_legs_id() {
    let dir = crate::scratch::Scratch::reserved("strategy-order-list-refused-ids");
    let (c, heard, intents) = run(&dir, |b| {
        let (take_profit, stop_loss) = pair();
        OrderBroker::place_group(
            b,
            SymbolId::OWN,
            vec![("tp".into(), take_profit), ("sl".into(), stop_loss)],
        );
    });
    assert!(intents.is_empty() && c.hot.engine.client.submissions.is_empty());
    let refused: Vec<_> = heard
        .iter()
        .filter(|e| {
            matches!(&e.kind, OrderEventKind::Denied { denial, .. }
            if *denial == vike_model::RefusalOrderDenial::BrokenList)
        })
        .map(|e| e.order_strategy_id)
        .collect();
    assert_eq!(refused, [Some(sid(1)), Some(sid(2))], "{heard:?}");
}

/// A mounted strategy's list whose legs NAME their own order client ids is refused whole, in words, before
/// anything is minted or journaled: the core mints every strategy order's id so its strategy travels on it. The
/// inherent `submit_oco` minted no strategy id, so the refusal is the operator's list's, no order event.
#[test]
fn a_mounts_order_list_naming_leg_ids_is_refused_in_words() {
    let dir = crate::scratch::Scratch::reserved("strategy-order-list-named-leg-ids");
    let (c, heard, intents) = run(&dir, |b: &mut LiveBroker| {
        let (take_profit, stop_loss) = pair();
        b.submit_oco(
            OrderListLeg {
                order_client_id: Some(vike_order_sessions::test_support::key("mine1")),
                ..take_profit
            },
            OrderListLeg {
                order_client_id: Some(vike_order_sessions::test_support::key("mine2")),
                ..stop_loss
            },
        );
    });
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    assert!(c.hot.engine.client.submissions.is_empty() && c.hot.engine.registry.is_empty());
    assert_eq!(c.hot.order_client_id_gen.state().1, 0, "no order client id burned");
    assert!(heard.is_empty(), "no order event of an inherent verb's list: {heard:?}");
    let denied = the_listed_denial(&c);
    assert_eq!(
        (
            vike_execution::testing::said(
                denied.error.map(vike_errors::NestedError::written).as_ref(),
                ""
            )
            .as_str(),
            denied.denial
        ),
        (
            "a strategy's order list may not name its own leg ids: the core mints every strategy order's id so its \
             strategy travels on it",
            Some(vike_model::RefusalOrderDenial::BrokenList)
        )
    );
}

/// An OPERATOR's list (the control door, no mount) keeps the ids it names: they are its retry-safe handles,
/// and nothing is minted for it.
#[test]
fn an_operators_order_list_keeps_its_named_ids() {
    let mut spec = vike_model::build_ladder(&ladder(VENUE, SYM, targets())).expect("a ladder");
    for (i, leg) in spec.legs.iter_mut().enumerate() {
        leg.order_client_id = Some(vike_order_sessions::test_support::key(&format!("op{i}")));
    }
    let mut c = core_of(
        engine_on(VENUE, SYM, RecordingClient::<OrderSessions>::default()),
        Vec::new(),
        CoreConfig::default(),
    );
    c.apply_intent(OrderIntent::OrderList(Box::new(spec)), 0);
    let held: Vec<OrderClientId> =
        c.hot.engine.registry.keys().map(vike_order_sessions::test_support::name).collect();
    assert!(
        c.hot.engine.registry.contains_key(&key("op0")),
        "the entry under its named id: {held:?}"
    );
    assert_eq!(c.hot.order_client_id_gen.state().1, 0, "nothing minted");
}

// ---- the COMBO (wave 6) -----------------------------------------------------------------------------------------

/// **A buffered combo reaches the core as ONE `Combo`**, its venue stamped by the drain and no account on the spec
/// (the mount's route names the book, the bracket's way), its legs, ratios and limits verbatim. What the core then says
/// of it (its gate, its venue row) is the core's verdict, not the drain's.
#[test]
fn a_buffered_combo_reaches_the_core_as_one_combo() {
    let dir = crate::scratch::Scratch::reserved("strategy-combo-reaches-the-core");
    let (_, _, intents) = run(&dir, |b| {
        b.submit_combo(1, 2.0, spread_legs(None), Some(-0.03));
        b.submit_combo(-1, 1.0, spread_legs(Some((0.05, 0.02))), None);
    });
    let combos: Vec<&vike_model::OrderCombo> = intents
        .iter()
        .map(|i| match i {
            OrderIntent::Combo(spec) => spec.as_ref(),
            other => panic!("only combos were buffered: {other:?}"),
        })
        .collect();
    let want = |side, qty, limits, net_limit| vike_model::OrderCombo {
        venue: VENUE,
        side,
        qty,
        legs: spread_legs(limits),
        net_limit,
        time_in_force: TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };
    assert_eq!(
        combos,
        [&want(1, 2.0, None, Some(-0.03)), &want(-1, 1.0, Some((0.05, 0.02)), None)]
    );
}

/// **A combo the model refuses is `Denied` WHOLE, in its words and with its error**, before anything is journaled,
/// minted or sent: a net beside leg limits, and one leg. A combo is an inherent verb's order (no strategy id), so the
/// refusal is the operator's list's and no order event's (decision 0313).
#[test]
fn a_combo_the_model_refuses_is_denied_whole_before_anything_is_minted() {
    let cases: Vec<(Calls, vike_model::ComboError)> = vec![
        (
            (|b: &mut LiveBroker| {
                b.submit_combo(1, 1.0, spread_legs(Some((0.05, 0.02))), Some(0.03))
            }) as Calls,
            vike_model::ComboError::NetAndLegLimits,
        ),
        (
            (|b: &mut LiveBroker| b.submit_combo(1, 1.0, spread_legs(None)[..1].to_vec(), None))
                as Calls,
            vike_model::ComboError::TooFewLegs { legs: 1 },
        ),
    ];
    for (n, (calls, why)) in cases.into_iter().enumerate() {
        let words = why.to_string();
        let dir = crate::scratch::Scratch::reserved(&format!("strategy-combo-refused-{n}"));
        let (c, heard, intents) = run(&dir, calls);
        assert!(intents.is_empty(), "{words}: nothing journaled: {intents:?}");
        assert!(c.hot.engine.client.submissions.is_empty(), "{words}: nothing reaches the venue");
        assert_eq!(c.hot.order_client_id_gen.state().1, 0, "{words}: no order client id burned");
        assert!(heard.is_empty(), "{words}: no order event of an inherent verb: {heard:?}");
        let denied = the_listed_denial(&c);
        assert_eq!(
            (
                vike_execution::testing::said(
                    denied.error.map(vike_errors::NestedError::written).as_ref(),
                    ""
                )
                .as_str(),
                denied.denial
            ),
            (words.as_str(), Some(vike_model::RefusalOrderDenial::BrokenCombo))
        );
        assert_eq!(
            denied.error.map(vike_errors::NestedError::written).as_ref(),
            why.checked_error().as_ref(),
            "{words}: its error"
        );
    }
}
