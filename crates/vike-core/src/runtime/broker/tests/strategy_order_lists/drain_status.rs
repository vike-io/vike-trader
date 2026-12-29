//! The trading status at the drain: what each status, cause and account that does not run refuses before the mint.

use super::*;

// ---- the TRADING STATUS at the drain (decision 0305, `hot/status_gate.rs`, `cold/status_gate.rs`) --------------

/// A limit of `qty` at 100 on `side`, placed through the seam (it takes the mount's next id).
fn limit(b: &mut LiveBroker, label: &str, side: i32, qty: f64) {
    OrderBroker::place(
        b,
        SymbolId::OWN,
        label,
        side,
        qty,
        OrderPlacement::Limit { price: 100.0 },
        false,
    );
}

/// The catalog id of every refusal's typed denial the operator's list holds, oldest first.
fn listed_ids(c: &Core) -> Vec<Option<String>> {
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    listed.iter().map(|d| d.event.denial.map(|denial| denial.id().word().to_string())).collect()
}

fn halt(c: &mut Core) {
    c.hot.engine.trading_state = vike_model::TradingState::Halted;
}

fn reduce(c: &mut Core) {
    c.hot.engine.trading_state = vike_model::TradingState::Reducing;
}

/// The engine holds a long of 2 on the mount's symbol.
fn long_two(c: &mut Core) {
    let key = (vike_model::InstrumentKey::new(VENUE, SYM), vike_model::events::PositionSide::Both);
    let held =
        vike_execution::PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() };
    c.hot.engine.account.positions.insert(key, held);
}

/// The catalog id of `denial`, as the operator's list carries it.
fn id_of(denial: vike_model::RefusalOrderDenial) -> Option<String> {
    Some(denial.id().word().to_string())
}

/// **A halted account's opening order is `Denied` at the drain, before its id is minted and before any
/// journal record**: no `StrategySubmit`, no mint, nothing sent or registered; the strategy hears the gate's
/// own word under its order's id, and the operator's list carries the refusal id (routed back to the mount) and
/// the typed denial's catalog id.
#[test]
fn a_halted_accounts_opening_order_is_denied_before_the_mint() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-halted-place");
    let (c, heard, intents) = run_after(&dir, Vec::new(), halt, |b| limit(b, "bid", 1, 1.0));
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    assert_eq!(c.hot.order_client_id_gen.state().1, 0, "no order client id minted");
    assert!(c.hot.engine.client.submissions.is_empty() && c.hot.engine.registry.is_empty());
    let refused = denials(&heard);
    let [(order, reason)] = refused.as_slice() else { panic!("one denial: {heard:?}") };
    assert_eq!((*order, reason.as_str()), (Some(sid(1)), "halted"));
    let refusal = &the_listed_denial(&c).order_client_id;
    assert_eq!(
        c.mount_of_name(&vike_order_sessions::test_support::name(*refusal)),
        Some(0),
        "routed back to the mount"
    );
    assert_eq!(listed_ids(&c), [id_of(vike_model::RefusalOrderDenial::Halted)]);
}

/// **A covered exit passes the drain under `Halted`** and is journaled for the gate, which judges it again
/// after its lot rounding: the drain refuses only what the gate would.
#[test]
fn a_covered_exit_passes_the_drain_of_a_halted_account() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-halted-exit");
    let setup = |c: &mut Core| {
        halt(c);
        long_two(c);
    };
    let (_, heard, intents) = run_after(&dir, Vec::new(), setup, |b| limit(b, "ask", -1, 2.0));
    assert!(denials(&heard).is_empty(), "nothing denied at the drain: {heard:?}");
    assert_eq!(intents.len(), 1, "the exit reached the core: {intents:?}");
}

/// An OCO pair of the two reduce-only exits of [`pair`], labelled `tp` and `sl` (ids 1 and 2).
fn placed_pair(b: &mut LiveBroker) {
    let (take_profit, stop_loss) = pair();
    let oco = |leg: OrderListLeg, other| OrderListLeg {
        contingency: Some(ContingencyType::Oco),
        linked: vec![other],
        ..leg
    };
    let legs = vec![("tp".to_string(), oco(take_profit, 1)), ("sl".to_string(), oco(stop_loss, 0))];
    vike_model::OrderBroker::place_group(b, SymbolId::OWN, legs);
}

/// **An order list is judged WHOLE before the mint**: under `Halted` an OCO pair of reduce-only exits on a
/// flat book is refused whole, ONE refusal id for the list and one `Denied` per leg id, nothing journaled or
/// minted; under `Reducing` the same pair passes (the flag is trusted), and a ladder whose entry opens is
/// refused whole (an inherent verb's list: the operator's list holds it, no order event, decision 0313).
#[test]
fn an_order_list_is_judged_whole_under_one_refusal_id() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-list-halted");
    let (c, heard, intents) = run_after(&dir, Vec::new(), halt, placed_pair);
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    assert_eq!(c.hot.order_client_id_gen.state().1, 0, "no leg minted");
    let refused = denials(&heard);
    let ids: Vec<Option<OrderStrategyId>> = refused.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, [Some(sid(1)), Some(sid(2))], "each leg hears its id: {heard:?}");
    assert!(refused.iter().all(|(_, why)| why == "halted"), "the gate's word: {refused:?}");
    assert_eq!(listed_ids(&c).len(), 1, "one refusal id for the list");

    let dir = crate::scratch::Scratch::reserved("strategy-status-list-reducing");
    let (_, heard, intents) = run_after(&dir, Vec::new(), reduce, placed_pair);
    assert!(denials(&heard).is_empty(), "two reduce-only exits pass Reducing: {heard:?}");
    assert_eq!(intents.len(), 1, "as ONE list: {intents:?}");

    let dir = crate::scratch::Scratch::reserved("strategy-status-ladder-reducing");
    let (c, heard, intents) = run_after(&dir, Vec::new(), reduce, |b| {
        b.submit_ladder(1, 2.0, Some(100.0), 95.0, targets());
    });
    assert!(intents.is_empty(), "the opening ladder is refused whole: {intents:?}");
    assert_eq!(c.hot.order_client_id_gen.state().1, 0);
    assert!(denials(&heard).is_empty(), "an inherent verb's list is heard by no event: {heard:?}");
    let denied = the_listed_denial(&c);
    assert_eq!(
        vike_execution::testing::said(
            denied.error.map(vike_errors::NestedError::written).as_ref(),
            ""
        ),
        "reduce-only"
    );
}

/// **A budget-latched mount is `Reducing` with `MountBudgetLatch`** (decision 0249's latch, 0305's status), and
/// its drain is STRICTER than that `Reducing`: every order but a cancel is `Denied` by name before the mint, its
/// reduce-only close too (under `flatten` only the latch's own flatten closes the mount), where its whole output used to be
/// dropped without a word; its mass cancel passes.
#[test]
fn a_latched_mount_is_denied_every_order_but_a_cancel() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-latched");
    let setup = |c: &mut Core| {
        c.hot.mount_latched[0] = true;
        long_two(c);
    };
    let (c, heard, intents) = run_after(&dir, Vec::new(), setup, |b| {
        limit(b, "bid", 1, 1.0);
        b.submit_market_reduce(-1, 1.0);
        b.mass_cancel();
    });
    assert_eq!(c.mount_status(0).map(|s| s.state()), Some(vike_model::TradingState::Reducing));
    let refused = denials(&heard);
    let reasons: Vec<(Option<OrderStrategyId>, &str)> =
        refused.iter().map(|(id, r)| (*id, r.as_str())).collect();
    // the inherent verb's reduce is refused too (both are published) but heard by no order event: it has no id
    // (decision 0313)
    assert_eq!(reasons, [(Some(sid(1)), "mount-budget-latch")]);
    let latch = id_of(vike_model::RefusalOrderDenial::MountBudgetLatch);
    assert_eq!(listed_ids(&c), [latch.clone(), latch]);
    assert_eq!(c.hot.order_client_id_gen.state().1, 0, "nothing minted");
    let [OrderIntent::MassCancel { .. }] = intents.as_slice() else {
        panic!("only the mass cancel reached the core: {intents:?}")
    };
}

/// **A stopped account's strategy order is `Denied` at the drain** (decision 0169 as amended by 0305), before
/// the mint and the journal, where it used to be minted, journaled and answered a terminal `Rejected`; a
/// reduce too, since nothing leaves a stopped account.
#[test]
fn a_stopped_accounts_order_is_denied_before_the_mint() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-stopped");
    let stopped = |c: &mut Core| c.cold.retired_engines.with(&mut c.rare, |v| v.push(0));
    let (c, heard, intents) =
        run_after(&dir, Vec::new(), stopped, |b| b.submit_market_reduce(-1, 1.0));
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    assert_eq!(c.hot.order_client_id_gen.state().1, 0, "no order client id minted");
    // the reduce is an inherent verb's (no id): refused and published, heard by no order event (decision 0313)
    assert!(denials(&heard).is_empty(), "{heard:?}");
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    let [denied] = listed else { panic!("one denial: {listed:?}") };
    let stopped = vike_model::RefusalOrderDenial::AccountStopped;
    let words = format!("{stopped}: account={VENUE}");
    assert_eq!(
        vike_execution::testing::said(
            denied.event.error.map(vike_errors::NestedError::written).as_ref(),
            ""
        ),
        words,
        "the stopped account's words"
    );
    assert_eq!(listed_ids(&c), [Some("order.account_stopped".to_string())], "the published id");
}

/// **An account whose orders are held refuses even a covered exit at the drain** (nothing leaves it), under the
/// PUBLISHED id `order.orders_held` the client's hold already answers with.
#[test]
fn an_account_with_its_orders_held_refuses_a_covered_exit_under_the_published_id() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-orders-held");
    let held = |c: &mut Core| {
        long_two(c);
        let route_key = vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE);
        let fact = vike_execution::TradingStatusFact::OrdersHeld { route_key };
        c.dispatch(Ingest::TradingStatusFact(fact));
    };
    let (c, heard, intents) = run_after(&dir, Vec::new(), held, |b| limit(b, "ask", -1, 2.0));
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    let refused = denials(&heard);
    let [(order, reason)] = refused.as_slice() else { panic!("one denial: {heard:?}") };
    assert_eq!(*order, Some(sid(1)));
    assert_eq!(*reason, vike_model::RefusalOrderDenial::OrdersHeld.to_string());
    assert_eq!(listed_ids(&c), [Some("order.orders_held".to_string())], "the published id");
}

/// **The causes only the host knows are refused at the drain too** (decision 0305's defect 5: 0273's HALT check at
/// the drain): under the HALT file's mirror an opening order is `Denied`, and so is a covered exit that does not
/// assert `reduce_only`, exactly as the execution client judges it (by the flag alone: one law, no exit the core
/// passes that the client then refuses after the mint), while a flagged reduce passes; with the trade link to the
/// gatewayhub down nothing can leave, so the covered exit is `Denied` as well, naming the link.
#[test]
fn the_halt_file_and_a_down_trade_link_are_refused_at_the_drain() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-halt-file");
    let halt_file = |c: &mut Core| {
        c.hot.status.halt_file = true;
        long_two(c);
    };
    let (c, heard, intents) = run_after(&dir, Vec::new(), halt_file, |b| {
        limit(b, "bid", 1, 1.0);
        limit(b, "ask", -1, 2.0);
        b.submit_market_reduce(-1, 1.0);
    });
    let refused = denials(&heard);
    let ids: Vec<Option<OrderStrategyId>> = refused.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, [Some(sid(1)), Some(sid(2))], "the opening order and the unflagged exit");
    let word = vike_model::RefusalOrderDenial::HaltFile.to_string();
    assert!(refused.iter().all(|(_, r)| *r == word), "{refused:?}");
    let halted = Some("order.halted".to_string());
    assert_eq!(listed_ids(&c), [halted.clone(), halted], "the HALT file's published id");
    let [OrderIntent::Submit(sent)] = intents.as_slice() else { panic!("one sent: {intents:?}") };
    assert!(sent.reduce_only, "the flagged reduce reached the core");

    let dir = crate::scratch::Scratch::reserved("strategy-status-link-down");
    let link_down = |c: &mut Core| {
        long_two(c);
        c.dispatch(Ingest::TradeLink(Box::new(vike_execution::TradeLinkUpdate {
            route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE),
            venue: VENUE,
            up: false,
            at_timestamp_ms: 0,
        })));
    };
    let (c, heard, intents) = run_after(&dir, Vec::new(), link_down, |b| limit(b, "ask", -1, 2.0));
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    let refused = denials(&heard);
    let [(_, reason)] = refused.as_slice() else { panic!("one denial: {heard:?}") };
    assert_eq!(reason, "gateway-link-down");
    assert_eq!(listed_ids(&c), [id_of(vike_model::RefusalOrderDenial::GatewayLinkDown)]);
}

/// The trade link of the mount's account down, as its client files it.
fn trade_link_down(c: &mut Core) {
    c.dispatch(Ingest::TradeLink(Box::new(vike_execution::TradeLinkUpdate {
        route_key: vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE),
        venue: VENUE,
        up: false,
        at_timestamp_ms: 0,
    })));
}

/// **Every cause active on the route judges, not only the one the fold kept** (the step-3 review's S1): the
/// operator's `Halted` (which the fold keeps over a link cause, being harder to lift) together with a down trade
/// link refuses a covered exit as `gateway-link-down`, as the link alone does; and the gatewayhub's path to the
/// venue down refuses it as `venue-link-down`.
#[test]
fn two_causes_at_once_refuse_a_covered_exit_by_the_one_under_which_nothing_leaves() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-two-causes");
    let both = |c: &mut Core| {
        halt(c);
        long_two(c);
        trade_link_down(c);
    };
    let (c, heard, intents) = run_after(&dir, Vec::new(), both, |b| limit(b, "ask", -1, 2.0));
    let folded = c.mount_status(0).and_then(|s| s.cause());
    assert_ne!(folded, Some(vike_model::TradingStatusCause::GatewayLinkDown), "premise: hidden");
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    let refused = denials(&heard);
    let [(_, reason)] = refused.as_slice() else { panic!("one denial: {heard:?}") };
    assert_eq!(reason, "gateway-link-down");

    let dir = crate::scratch::Scratch::reserved("strategy-status-venue-link");
    let path_down = |c: &mut Core| {
        long_two(c);
        let route_key = vike_model::accounts::account_keys::AccountRef::sole_account_of(VENUE);
        let fact = vike_execution::TradingStatusFact::VenueLink { route_key, up: false, at_ms: 0 };
        c.dispatch(Ingest::TradingStatusFact(fact));
    };
    let (c, heard, intents) = run_after(&dir, Vec::new(), path_down, |b| limit(b, "ask", -1, 2.0));
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    let refused = denials(&heard);
    let [(_, reason)] = refused.as_slice() else { panic!("one denial: {heard:?}") };
    assert_eq!(reason, "venue-link-down");
    assert_eq!(listed_ids(&c), [id_of(vike_model::RefusalOrderDenial::VenueLinkDown)]);
}

/// **A leg named by its account whose account no engine runs is `Denied` with the row's reason** (the
/// `SYMBOL@venue/LABEL` path, decision 0293): nothing is minted, the strategy hears its order's id.
#[test]
fn a_leg_named_by_an_account_no_engine_runs_is_denied_with_its_reason() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-named-leg");
    let named = |c: &mut Core| {
        let leg = MountLeg::named("Y@bybit/ALT", VENUE).expect("a leg on another venue's account");
        c.hot.mount_symbols[0].push(leg);
        c.rare |= RARE_MOUNT_MULTI;
        // what every change of a mount's legs ends in: its universe names the leg
        c.rebuild_mount_numbers();
        let label = vike_model::accounts::account_keys::AccountLabel::parse("ALT").expect("label");
        let account = vike_model::accounts::account_keys::AccountNamed::of("bybit", label);
        c.hot.config.not_running.push(vike_execution::ArmingNotRunningView {
            account,
            tier: None,
            reason: "no credentials".to_string(),
            block: Some(vike_model::ArmingBlock::NoCredentials),
            refusal_id: None,
        });
    };
    let (c, heard, intents) = run_after(&dir, Vec::new(), named, |b| {
        let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
        let leg = vike_model::OrderBroker::symbol(b, "Y@bybit/ALT").expect("the named leg");
        vike_model::OrderBroker::place(b, leg, "hedge", -1, 1.0, limit, false);
    });
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    assert_eq!(c.hot.order_client_id_gen.state().1, 0, "no order client id minted");
    let refused = denials(&heard);
    let [(order, reason)] = refused.as_slice() else { panic!("one denial: {heard:?}") };
    assert_eq!((*order, reason.as_str()), (Some(sid(1)), "account-not-running"));
    assert_eq!(
        denial_texts(&heard),
        [["bybit#ALT", "no credentials"]],
        "the account and the row's reason"
    );
}

/// **An emulated order (decision 0275) is refused at the drain like any `place`**: a pegged order into a halted
/// account is `Denied` before the mint, never armed in the core's book.
#[test]
fn an_emulated_order_is_refused_at_the_drain() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-emulated");
    let (c, heard, intents) = run_after(&dir, Vec::new(), halt, |b| {
        let peg = vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Best, offset: 0.0 };
        OrderBroker::place(b, SymbolId::OWN, "peg", 1, 1.0, OrderPlacement::Pegged { peg }, false);
    });
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    assert!(c.cold.emulated.working.is_empty(), "nothing armed");
    let refused = denials(&heard);
    let [(order, reason)] = refused.as_slice() else { panic!("one denial: {heard:?}") };
    assert_eq!((*order, reason.as_str()), (Some(sid(1)), "halted"));
}

/// **Every drain refusal carries its typed id** (decision 0305: a strategy-facing refusal is an `RefusalOrderDenial`):
/// the strategy's own refusal, an undeclared symbol, an order's broken terms, a list and a combo the model
/// refuses, each listed for the operator under its catalog id, in the order the drain judged them.
#[test]
fn every_drain_refusal_carries_its_typed_id() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-typed-ids");
    let (c, heard, intents) = run(&dir, |b| {
        vike_model::OrderBroker::deny(
            b,
            SymbolId::OWN,
            "own",
            1.0,
            vike_model::RefusalOrderDenial::StrategyRefused.error_code(),
        );
        let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
        // `Z` is no symbol the mount declared: the first id past its universe
        let z = SymbolId::from_index(vike_model::OrderBroker::symbols(b).count());
        vike_model::OrderBroker::place(b, z, "other", 1, 1.0, limit, false);
        b.submit_stop_reduce(-1, 1.0, 0.0);
        let (take_profit, stop_loss) = pair();
        b.submit_group(vec![take_profit, stop_loss]);
        b.submit_combo(1, 1.0, spread_legs(None)[..1].to_vec(), None);
    });
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    // all five listed; the inherent verbs' stop, list and combo carry no id, so only the two seam orders are
    // heard (decision 0313)
    assert_eq!(denials(&heard).len(), 2, "{heard:?}");
    use vike_model::RefusalOrderDenial as D;
    let want =
        [D::StrategyRefused, D::UndeclaredSymbol, D::BrokenTerms, D::BrokenList, D::BrokenCombo];
    assert_eq!(listed_ids(&c), want.map(id_of));
}

/// The bybit default account, listed NOT RUNNING without credentials.
fn bybit_not_running(c: &mut Core) {
    let account = vike_model::accounts::account_keys::AccountNamed::of(
        "bybit",
        vike_model::accounts::account_keys::AccountLabel::Default,
    );
    c.hot.config.not_running.push(vike_execution::ArmingNotRunningView {
        account,
        tier: None,
        reason: "no credentials".to_string(),
        block: Some(vike_model::ArmingBlock::NoCredentials),
        refusal_id: None,
    });
}

/// **A strategy's order for an account that does not run is `Denied`, never dropped** (decision 0305's
/// defect 6): a leg on a venue whose default account the root listed NOT RUNNING used to reach
/// `refuse_unheld_account`, a note and an ERROR the strategy never heard.
#[test]
fn an_order_for_an_account_that_does_not_run_is_denied_not_dropped() {
    let dir = crate::scratch::Scratch::reserved("strategy-status-not-running");
    let legs = vec![MountLeg::at("Y", vike_model::Venue::Bybit)];
    let (c, heard, intents) = run_after(&dir, legs, bybit_not_running, |b| {
        let limit = vike_model::OrderPlacement::Limit { price: 100.0 };
        let leg = vike_model::OrderBroker::symbol(b, "Y").expect("the declared leg");
        vike_model::OrderBroker::place(b, leg, "hedge", -1, 1.0, limit, false);
    });
    assert!(intents.is_empty(), "nothing journaled: {intents:?}");
    assert_eq!(c.hot.order_client_id_gen.state().1, 0, "no order client id minted");
    let refused = denials(&heard);
    let [(order, reason)] = refused.as_slice() else { panic!("one denial: {heard:?}") };
    assert_eq!((*order, reason.as_str()), (Some(sid(1)), "account-not-running"));
    assert_eq!(denial_texts(&heard), [["bybit", "no credentials"]], "the row's reason too");
    assert_eq!(listed_ids(&c), [id_of(vike_model::RefusalOrderDenial::AccountNotRunning)]);
}
