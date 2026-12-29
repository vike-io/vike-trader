//! A conditional's arm, fire and disarm, the arm's refusals, and mass cancel of the conditional books.

use super::*;

#[test]
fn a_placed_submit_files_its_minted_order_client_id_under_its_id_for_modify() {
    let mut c = test_core();
    let id = vike_model::OrderStrategyId::new(1).expect("an id is above zero");
    // simulate what drain_broker does for a placed limit: apply Submit(empty order client id), then file it
    let order_client_ids = c.apply_intent(
        OrderIntent::Submit(Box::new(OrderRequest {
            order_client_id: Default::default(),
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            qty: 1.0,
            order_type: vike_model::OrderType::Limit,
            price: Some(100.0),
            timestamp: 0,
            ..Default::default()
        })),
        0,
    );
    c.file_id_named(0, id, order_client_ids[0].as_str());
    // resolve + modify by id (the drain's path)
    let order_client_id = c.id_named(0, id).unwrap();
    c.apply_intent(
        OrderIntent::Modify {
            order_client_id: key(&order_client_id),
            new_qty: Some(2.0),
            new_price: None,
            new_trigger_price: None,
        },
        0,
    );
    // the recording client saw exactly one submit; the modify targets the accepted order (no-op
    // pre-accept is fine — this asserts the id→order client id wiring, not the venue modify)
    assert_eq!(c.hot.engine.client.submissions.len(), 1);
    assert_eq!(
        c.hot.engine.client.submissions[0].order_client_id,
        vike_order_sessions::test_support::key(order_client_id.as_str())
    );
}

#[test]
fn conditional_fire_is_gated() {
    let mut c = test_core();
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    );
    // arm a stop that a downward bar crosses
    c.apply_intent(
        OrderIntent::ArmConditional(ConditionalIntent {
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        0,
    );
    c.hot.engine.trading_state = TradingState::Halted;
    // fire against a crossing bar via submit_fired's public entry (fire_conditionals_bar)
    let bar = mk_bar(1, 90.0, 92.0);
    c.fire_conditionals_bar("sim", "BTCUSDT", &bar);
    assert!(
        c.hot.engine.client.submissions.is_empty(),
        "a fired conditional still crosses RiskGate"
    );
}

#[test]
fn global_mass_cancel_clears_conditional_books() {
    let mut c = test_core();
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    );
    c.apply_intent(
        OrderIntent::ArmConditional(ConditionalIntent {
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        0,
    );
    c.apply_intent(OrderIntent::MassCancel { venue: None, symbol: None, account: None }, 0);
    // a bar that WOULD have crossed the stop now fires nothing (book cleared)
    let bar = mk_bar(1, 90.0, 92.0);
    c.fire_conditionals_bar("sim", "BTCUSDT", &bar);
    assert!(
        c.hot.engine.client.submissions.is_empty(),
        "global mass-cancel must clear armed conditionals"
    );
}

/// **What the position covers of a plain stop or trailing arm fires as a close**: unflagged, an exec thread stalled past
/// 20 s refused it for its age (`vike_bridge_core::exec_actor`'s `closes_at_once`), the stop was spent and the position
/// stayed open. Larger than the position, the part past it is a plain order of its own, with the size the stop asked; on
/// its side or on a flat book the arm can only open and stays plain.
#[test]
fn a_plain_arm_fires_what_the_position_covers_flagged_and_the_rest_plain() {
    for (position, side, qty, expect) in [
        (2.0, -1, 1.0, vec![(1.0, true)]),
        (2.0, -1, 2.0, vec![(2.0, true)]),
        (-2.0, 1, 2.0, vec![(2.0, true)]),
        (2.0, -1, 5.0, vec![(2.0, true), (3.0, false)]),
        (-2.0, 1, 3.0, vec![(2.0, true), (1.0, false)]),
        // A float's dust past the position is no second order.
        (3.0, -1, 3.000_000_000_000_000_4, vec![(3.0, true)]),
        (2.0, 1, 1.0, vec![(1.0, false)]),
        (0.0, -1, 1.0, vec![(1.0, false)]),
    ] {
        for trail in [None, Some(5.0)] {
            let mut c = test_core();
            c.hot.config.conditionals_on_ticks = true; // a plain arm meets the tick under the knob
            c.hot.engine.account.set_mark_from(
                vike_model::Venue::Sim,
                "BTCUSDT",
                100.0,
                MarkSource::VenueMark,
                0,
            );
            c.hot.engine.account.positions.insert(
                (
                    vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
                    vike_model::events::PositionSide::Both,
                ),
                vike_execution::PositionEntry {
                    size: position,
                    average_price: 100.0,
                    ..Default::default()
                },
            );
            let price = trail.is_none().then_some(if side < 0 { 95.0 } else { 105.0 });
            c.apply_intent(
                OrderIntent::ArmConditional(ConditionalIntent {
                    venue: Venue::Sim,
                    symbol: "BTCUSDT".into(),
                    side,
                    qty,
                    price,
                    trail,
                    trigger_by: None,
                    kind_terms: None,
                    account: None,
                }),
                0,
            );
            let through = if side < 0 { 90.0 } else { 110.0 };
            c.fire_conditionals_at_price("sim", "BTCUSDT", through, 1);
            let sent: Vec<(f64, bool)> =
                c.hot.engine.client.submissions.iter().map(|r| (r.qty, r.reduce_only)).collect();
            assert_eq!(sent, expect, "{position} {side} {qty} {trail:?}: {:?}", c.hot.recent);
            assert!(
                c.cold.emulated.cond_engine.is_empty()
                    && c.cold.emulated.order_emulation_arms.values().all(|b| b.is_empty())
            );
        }
    }
}

/// **A close is never refused by a check for opens.** A stop larger than the position, on an account that may only reduce,
/// used to be denied whole under a halt: the stop was spent with the position open. Now its close goes, and the part that
/// would open is left out and said, where the gate, still reading the whole position, would have let it through.
#[test]
fn a_stop_larger_than_the_position_closes_on_a_halted_account_and_opens_nothing() {
    for state in [TradingState::Halted, TradingState::Reducing] {
        let mut c = test_core();
        c.hot.config.conditionals_on_ticks = true; // a plain arm meets the tick under the knob
        c.hot.engine.account.set_mark_from(
            vike_model::Venue::Sim,
            "BTCUSDT",
            100.0,
            MarkSource::VenueMark,
            0,
        );
        c.hot.engine.account.positions.insert(
            (
                vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
                vike_model::events::PositionSide::Both,
            ),
            vike_execution::PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
        );
        c.apply_intent(
            OrderIntent::ArmConditional(ConditionalIntent {
                venue: Venue::Sim,
                symbol: "BTCUSDT".into(),
                side: -1,
                qty: 3.0,
                price: Some(95.0),
                trail: None,
                trigger_by: None,
                kind_terms: None,
                account: None,
            }),
            0,
        );
        c.hot.engine.trading_state = state;
        c.fire_conditionals_at_price("sim", "BTCUSDT", 90.0, 1);
        let sent: Vec<(f64, bool)> =
            c.hot.engine.client.submissions.iter().map(|r| (r.qty, r.reduce_only)).collect();
        assert_eq!(sent, vec![(2.0, true)], "{state:?}: {:?}", c.hot.recent);
        let past = said_notes(&c, &[NoteCoreHeldStopArmId::FirePastPositionLarger.word()]);
        let qty: Vec<_> = past.iter().map(|n| vike_execution::testing::figure(n, "qty")).collect();
        assert_eq!(qty, vec![Some(1.0)], "1 past it NOT sent: {state:?}: {:?}", c.hot.recent);
    }
}

/// The disarm verb (emulator PR-2): removing an arm by its minted id means the crossing bar
/// that would have fired it releases nothing, and the operator got a confirmation note.
#[test]
fn disarm_conditional_removes_the_arm_so_it_no_longer_fires() {
    let mut c = test_core();
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    );
    c.apply_intent(
        OrderIntent::ArmConditional(ConditionalIntent {
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        0,
    );
    // the runtime minted `{order_client_id_session}a0` for the first arm of this session
    let arm_id = format!("{}a0", c.hot.order_client_id_gen.state().0);
    c.apply_intent(OrderIntent::DisarmConditional { arm_id: key(&arm_id) }, 1);
    assert_eq!(
        last_said(&c),
        Some(NoteCoreConditional::Disarmed { arm: oid(&arm_id) }.error_code()),
        "the disarm is confirmed on the recent-events surface: {:?}",
        c.hot.recent
    );
    let bar = mk_bar(2, 90.0, 92.0); // would have crossed the 95 stop
    c.fire_conditionals_bar("sim", "BTCUSDT", &bar);
    assert!(c.hot.engine.client.submissions.is_empty(), "a disarmed conditional must not fire");
}

/// An unknown/stale arm id is a LOUD no-op — surfaced to recent-events, nothing disturbed,
/// never a panic (the stale-click tolerance the book's own `disarm` documents).
#[test]
fn disarm_unknown_arm_id_is_a_loud_noop_that_disturbs_nothing() {
    let mut c = test_core();
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    );
    c.apply_intent(
        OrderIntent::ArmConditional(ConditionalIntent {
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        0,
    );
    c.apply_intent(OrderIntent::DisarmConditional { arm_id: key("nope") }, 1);
    assert_eq!(
        last_said(&c),
        Some(NoteCoreConditional::UnknownArm { arm: oid("nope") }.error_code()),
        "the refusal must be loud: {:?}",
        c.hot.recent
    );
    // and the REAL arm is untouched — the crossing bar still fires it
    c.fire_conditionals_bar("sim", "BTCUSDT", &mk_bar(2, 90.0, 92.0));
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "the resting arm still fires");
    // the bar's fire went out through the core's own list, handed back empty with its room kept for the next bar
    let kept = &c.cold.emulated.fired;
    assert!(
        kept.is_empty() && kept.capacity() > 0,
        "the fires' list is the core's, kept across bars"
    );
}

/// The disarm routes across (venue, symbol) books by PROBING for the id (the intent carries
/// only `arm_id`), and targets exactly ONE arm — siblings on the same and other symbols keep
/// firing.
#[test]
fn disarm_targets_exactly_one_arm_across_books() {
    let mut c = test_core();
    for (symbol_name, px) in [("BTCUSDT", 95.0), ("BTCUSDT", 93.0), ("ETHUSDT", 95.0)] {
        c.apply_intent(
            OrderIntent::ArmConditional(ConditionalIntent {
                venue: Venue::Sim,
                symbol: symbol_name.into(),
                side: -1,
                qty: 1.0,
                price: Some(px),
                trail: None,
                trigger_by: None,
                kind_terms: None,
                account: None,
            }),
            0,
        );
    }
    // arms minted a0 (BTC@95), a1 (BTC@93), a2 (ETH@95); disarm the FIRST BTC one
    let session = c.hot.order_client_id_gen.state().0;
    c.apply_intent(OrderIntent::DisarmConditional { arm_id: key(&format!("{session}a0")) }, 1);
    // a bar crossing BOTH BTC stops fires only the surviving a1
    c.fire_conditionals_bar("sim", "BTCUSDT", &mk_bar(2, 90.0, 92.0));
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "only the surviving BTC arm fires");
    // and the ETH book was never touched
    c.fire_conditionals_bar("sim", "ETHUSDT", &mk_bar(3, 90.0, 92.0));
    assert_eq!(c.hot.engine.client.submissions.len(), 2, "the ETH arm still fires");
}

// ── the arm's refusals and its duplicate-id backstop ──────────────────────────────────────

/// One conditional on (sim, BTCUSDT): a SELL of 1, with exactly the terms the test names.
fn arm_on_btc(
    price: Option<f64>,
    trail: Option<f64>,
    trigger_by: Option<vike_model::TriggerBy>,
) -> OrderIntent {
    OrderIntent::ArmConditional(ConditionalIntent {
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: -1,
        qty: 1.0,
        price,
        trail,
        trigger_by,
        kind_terms: None,
        account: None,
    })
}

/// A TRAILING arm on a symbol with NO mark is REFUSED: a trailing stop ratchets from an extreme
/// that is seeded from the mark, and there is none to seed it with. Every other trailing test seeds
/// a mark first, so this branch of `crates/vike-core/src/runtime/cold/conditional.rs`'s
/// `arm_conditional` was reached by none of them.
///
/// The refusal happens BEFORE the arm id is minted (that function's comment: a refused arm that
/// burned an id would leave a gap in the sequence). The sentinel at the end proves both halves:
/// the identical arm, once the symbol has a mark, IS armed — and takes the FIRST id.
#[test]
fn a_trailing_arm_with_no_mark_is_refused_before_an_id_is_minted() {
    let mut c = test_core();
    assert_eq!(
        c.hot
            .engine
            .account_mark(vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT")),
        None,
        "precondition: the armed symbol has no mark"
    );

    c.apply_intent(arm_on_btc(None, Some(5.0), None), 0);

    assert_eq!(
        last_said(&c),
        Some(NoteCoreConditional::TrailingNoMark.error_code()),
        "the refusal is surfaced: {:?}",
        c.hot.recent
    );
    assert_eq!(armed_count(&c), 0, "nothing was armed");
    assert!(
        c.cold.emulated.cond_engine.is_empty(),
        "no account recorded for an arm that does not exist"
    );
    assert_eq!(c.cold.arm_sequence, 0, "refused before the mint: no arm id was spent");

    // SENTINEL: the same arm with a mark to seed from is armed, under the session's FIRST id.
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    );
    c.apply_intent(arm_on_btc(None, Some(5.0), None), 1);
    let first_id = format!("{}a0", c.hot.order_client_id_gen.state().0);
    let book = c
        .cold
        .emulated
        .order_emulation_arms
        .get(&vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"))
        .expect("armed once the symbol has a mark");
    assert_eq!(book.len(), 1);
    assert!(
        book.contains(vike_order_sessions::test_support::key(&first_id)),
        "the armed trailing stop took the first id, {first_id}"
    );
}

/// An arm naming NEITHER a stop price NOR a trail distance is not a conditional at all: it is
/// ignored, and says so. Nothing is minted, nothing is armed.
#[test]
fn an_arm_with_neither_price_nor_trail_is_ignored_and_arms_nothing() {
    let mut c = test_core();

    c.apply_intent(arm_on_btc(None, None, None), 0);

    assert_eq!(
        last_said(&c),
        Some(NoteCoreConditional::NoLevel.error_code()),
        "the no-op is surfaced: {:?}",
        c.hot.recent
    );
    assert_eq!(armed_count(&c), 0, "nothing was armed");
    assert!(c.cold.emulated.order_emulation_arms.is_empty(), "no book was even opened");
    assert!(c.cold.emulated.cond_engine.is_empty());
    assert_eq!(c.cold.arm_sequence, 0, "no arm id was spent");
}

/// An arm requesting the INDEX lane is refused (the core has no index lane, so it could never
/// fire), on the recent-events ring and before an id is minted.
/// `crates/vike-core/tests/journal/conditional_journal/widened_fence.rs`'s
/// `an_index_arm_is_refused_and_journals_no_arm` proves no arm is JOURNALED; this pins the
/// operator's side of the same refusal, and the id it does not spend.
#[test]
fn an_index_triggered_arm_is_refused_before_an_id_is_minted() {
    let mut c = test_core();
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    );

    c.apply_intent(arm_on_btc(Some(95.0), None, Some(vike_model::TriggerBy::Index)), 0);

    assert_eq!(
        last_said(&c),
        Some(NoteCoreConditional::IndexTrigger.error_code()),
        "the refusal is surfaced: {:?}",
        c.hot.recent
    );
    assert_eq!(armed_count(&c), 0, "nothing was armed");
    assert!(c.cold.emulated.cond_engine.is_empty());
    assert_eq!(c.cold.arm_sequence, 0, "refused before the mint: no arm id was spent");
}

/// The DUPLICATE-ID backstop, STOP branch. A live id cannot collide — `mint_arm_id` is a monotone
/// counter resumed from the `Snapshot` — so the only way here is a book that already holds the id the
/// core is about to mint, i.e. that resume contract broken upstream. This plants exactly that,
/// white-box, and pins what the arm does about it: the newcomer is refused BY NAME, the resting arm
/// keeps its terms (it is never replaced), and no account is recorded for an arm that never entered
/// a book.
///
/// ⚠ CHARACTERIZATION, not an endorsement: unlike the three refusals above, this branch has ALREADY
/// spent the id when the book says no (`arm_sequence` moved). On a journaled core it has also already
/// written that arm's `OrderEmulationArmed` record — this core has no journal, so that half is read
/// from the code, not asserted here.
#[test]
fn a_stop_arm_whose_minted_id_already_rests_is_refused_and_the_resting_arm_is_kept() {
    let mut c = test_core();
    let next_id = format!("{}a{}", c.hot.order_client_id_gen.state().0, c.cold.arm_sequence);
    let next = vike_order_sessions::test_support::key(&next_id);
    let key = vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT");
    assert!(
        c.cold.emulated.with(&mut c.rare, |e| e
            .order_emulation_arms
            .entry(key)
            .or_default()
            .add_stop(next, 1, 2.0, 50.0, None)),
        "plant: a BUY stop at 50 under the id the core mints next"
    );

    c.apply_intent(arm_on_btc(Some(95.0), None, None), 0);

    let refused = NoteCoreConditional::DuplicateArm { arm: oid(&next_id) }.error_code();
    assert_eq!(last_said(&c), Some(refused), "refused by name: {:?}", c.hot.recent);
    let book = &c.cold.emulated.order_emulation_arms[&key];
    assert_eq!(book.len(), 1, "the newcomer did not join the book");
    let (id, resting) = book.iter().next().expect("the planted arm");
    assert_eq!(
        (id, resting.order.side, resting.order.price),
        (next, 1, Some(50.0)),
        "the resting arm keeps ITS terms — never replaced by the SELL at 95"
    );
    assert!(
        c.cold.emulated.cond_engine.is_empty(),
        "no account recorded for an arm that never entered a book"
    );
    assert_eq!(c.cold.arm_sequence, 1, "the id was spent before the book refused it");
}

/// The DUPLICATE-ID backstop, TRAILING branch — the twin of the test above, through the other
/// `add_*` call (`arm_conditional` spells the refusal once per branch). A mark is seeded so the
/// arm gets past the no-mark refusal and reaches the book.
#[test]
fn a_trailing_arm_whose_minted_id_already_rests_is_refused_and_the_resting_arm_is_kept() {
    let mut c = test_core();
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    );
    let next_id = format!("{}a{}", c.hot.order_client_id_gen.state().0, c.cold.arm_sequence);
    let next = vike_order_sessions::test_support::key(&next_id);
    let key = vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT");
    assert!(
        c.cold.emulated.with(&mut c.rare, |e| e
            .order_emulation_arms
            .entry(key)
            .or_default()
            .add_stop(next, 1, 2.0, 50.0, None)),
        "plant: a BUY stop at 50 under the id the core mints next"
    );

    c.apply_intent(arm_on_btc(None, Some(5.0), None), 0);

    let refused = NoteCoreConditional::DuplicateArm { arm: oid(&next_id) }.error_code();
    assert_eq!(last_said(&c), Some(refused), "refused by name: {:?}", c.hot.recent);
    let book = &c.cold.emulated.order_emulation_arms[&key];
    assert_eq!(book.len(), 1, "the newcomer did not join the book");
    let (id, resting) = book.iter().next().expect("the planted arm");
    assert_eq!(
        (id, resting.order.price, resting.order.trail),
        (next, Some(50.0), None),
        "the resting arm is still the planted STOP — never replaced by the trailing newcomer"
    );
    assert!(
        c.cold.emulated.cond_engine.is_empty(),
        "no account recorded for an arm that never entered a book"
    );
    assert_eq!(c.cold.arm_sequence, 1, "the id was spent before the book refused it");
}

// ── mass cancel ───────────────────────────────────────────────────────────────────────────

/// ⚠ **A SYMBOL WITH NO VENUE CANCELS NOTHING.** `MassCancel { venue: None, symbol: Some(_) }` is
/// the one scope `crates/vike-core/src/runtime/cold/exit.rs`'s `lower_mass_cancel` does not guess
/// at: a symbol names no exchange, so it is ignored, and the ring says so. The replay fold's twin
/// of the rule is pinned by `crates/vike-journal/src/fold_tests.rs`'s
/// `mass_cancel_scoping_matches_the_live_arm`; the LIVE arm had no test.
///
/// Every store a mass-cancel reaches is populated first, on the very symbol the cancel names — a
/// resting venue order, a HELD OTO exit and an armed conditional — and the sentinel at the end
/// shows the same symbol WITH its venue reaching all three, so "untouched" is not vacuous.
#[test]
fn a_symbol_scoped_mass_cancel_without_a_venue_is_ignored_and_touches_nothing() {
    let mut c = test_core();
    c.apply_intent(OrderIntent::Submit(market_request("rest-1")), 0);
    c.apply_intent(OrderIntent::Submit(Box::new(held_child_request("held-1"))), 0);
    c.apply_intent(arm_on_btc(Some(95.0), None, None), 0);
    assert!(
        c.hot.engine.registry.get(&key("rest-1")).is_some_and(|mo| mo.status.is_live()),
        "precondition: rest-1 is live at the venue"
    );
    assert!(c.held_named(oid("held-1")), "precondition: held-1 is held off the venue");
    assert_eq!(armed_count(&c), 1, "precondition: one conditional armed");

    c.apply_intent(
        OrderIntent::MassCancel { venue: None, symbol: Some("BTCUSDT".into()), account: None },
        0,
    );

    assert!(
        c.hot.engine.client.cancels.is_empty(),
        "no venue order was cancelled: {:?}",
        c.hot.engine.client.cancels
    );
    assert!(
        c.held_named(oid("held-1")) && c.book_held_named(oid("held-1")),
        "the held exit is still held"
    );
    assert_eq!(armed_count(&c), 1, "the armed conditional still rests");
    assert_eq!(
        said(&c).last(),
        Some(&NoteCoreOrder::MassCancelSymbolWithoutVenue.error_code()),
        "the operator is told the cancel did nothing: {:?}",
        c.hot.recent
    );

    // SENTINEL: the same symbol WITH its venue reaches all three.
    c.apply_intent(
        OrderIntent::MassCancel {
            venue: Some(Venue::Sim),
            symbol: Some("BTCUSDT".into()),
            account: None,
        },
        0,
    );
    assert_eq!(
        c.hot.engine.client.cancels,
        vec!["rest-1".to_string()],
        "the resting order is cancelled"
    );
    assert!(!c.held_named(oid("held-1")), "the held exit is dropped");
    assert_eq!(armed_count(&c), 0, "the arm is cleared");
}

#[test]
fn scoped_mass_cancel_clears_only_its_book() {
    let mut c = test_core();
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "BTCUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    );
    c.apply_intent(
        OrderIntent::ArmConditional(ConditionalIntent {
            venue: Venue::Sim,
            symbol: "ETHUSDT".into(),
            side: -1,
            qty: 1.0,
            price: Some(95.0),
            trail: None,
            trigger_by: None,
            kind_terms: None,
            account: None,
        }),
        0,
    );
    c.hot.engine.account.set_mark_from(
        vike_model::Venue::Sim,
        "ETHUSDT",
        100.0,
        MarkSource::VenueMark,
        0,
    );
    c.apply_intent(
        OrderIntent::MassCancel {
            venue: Some(Venue::Sim),
            symbol: Some("BTCUSDT".into()),
            account: None,
        },
        0,
    );
    let bar = mk_bar(1, 90.0, 92.0);
    c.fire_conditionals_bar("sim", "ETHUSDT", &bar);
    assert_eq!(
        c.hot.engine.client.submissions.len(),
        1,
        "the untouched (sim,ETH) book still fires"
    );
}
