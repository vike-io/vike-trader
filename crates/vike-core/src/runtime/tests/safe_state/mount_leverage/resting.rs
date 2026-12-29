//! **The mount LEVERAGE cap counts the mount's RESTING orders** (decision 0249's amendment of 2026-12-19,
//! В1 to В6): every order of the mount still resting is summed with the verb it judges (`leverage_refusal_on`'s set R:
//! the registry's, held OTO children, held releases, an emulated parent's unsent remainder, the core's arms, resting
//! combos leg by leg), the callback's verbs the drain already let through among them, in its lanes' order; what the
//! callback cancels, mass-cancels or shrinks counts as done first; an order whose cancel is out, a sibling's and the
//! verb's own unit never count. A modify is judged as its whole unit at its new terms, so no top-up and no exit grown
//! in steps ratchets past the cap. Refuse-only: the account rules cut after it (В6).
//!
//! The parent's rig: "sim"/BTCUSDT at 100, sizing equity 10 000, `first` capped at 2 (20 000), `second` uncapped; the
//! recording venue fills nothing, so what a mount sends rests.

use super::*;
use vike_order_sessions::OrderSessions;

/// A limit buy of `qty` at 100 on the mount's own symbol.
fn limit(qty: f64) -> impl FnOnce(&mut LiveBroker) + Send + 'static {
    placed("", 1, qty, OrderPlacement::Limit { price: 100.0 }, false)
}

/// How many orders of `side` · `qty` reached the venue.
fn sent_count(core: &CoreThread<RecordingClient<OrderSessions>>, side: i32, qty: f64) -> usize {
    core.hot.engine.client.submissions.iter().filter(|r| r.side == side && r.qty == qty).count()
}

/// A modify of the mount's order `n` to rest `qty`.
fn resize(n: u64, qty: f64) -> impl FnOnce(&mut LiveBroker) + Send + 'static {
    move |b: &mut LiveBroker| OrderBroker::modify(b, id(n), Some(qty), None, None)
}

/// A cancel of the mount's order `n`.
fn cancel(n: u64) -> impl FnOnce(&mut LiveBroker) + Send + 'static {
    move |b: &mut LiveBroker| OrderBroker::cancel(b, id(n))
}

/// Rows 1 and 2 against R: a limit buy of 150 rests from an earlier callback, so a market buy of 60 reaches 210
/// (refused, heard under its id) and one of 50 reaches 200 (at the cap, goes). Before, each was judged alone and 60
/// went.
#[test]
fn orders_resting_from_earlier_callbacks_count() {
    let (mut core, [first, _]) = rig();
    first.queue(limit(150.0));
    tick(&mut core, 1);
    first.queue(market(1, 60.0));
    tick(&mut core, 2);
    first.queue(market(1, 50.0));
    tick(&mut core, 3);
    assert!(!sent(&core, 1, 60.0) && sent(&core, 1, 50.0), "{:?}", first.denied());
    assert_eq!(first.denied_ids(), [Some(2)], "the buy of 60, under its id");
    assert_eq!(first.cap_refusals(), 1);
}

/// **Row 18, THE RATCHET.** A limit buy of 50 grown to 100, 150, 200 and 210 in four callbacks: each modify is judged
/// on the whole order it leaves resting, so 210 (21 000) is refused with `ModifyDenied` and the order rests at 200.
/// Before, each was judged on its growth beside the uncounted rest and every one went.
#[test]
fn repeated_top_up_modifies_cannot_ratchet() {
    let (mut core, [first, _]) = rig();
    first.queue(limit(50.0));
    tick(&mut core, 1);
    accept_last(&mut core);
    for (k, qty) in [100.0, 150.0, 200.0, 210.0].into_iter().enumerate() {
        first.queue(resize(1, qty));
        tick(&mut core, 2 + i64::try_from(k).unwrap_or_default());
    }
    assert_eq!(modifies_refused(&core), 1, "{:?}", core.hot.recent);
    assert!(
        grew(&core, 100.0) && !grew(&core, 210.0),
        "the top-ups go, 210 stays home: {:?}",
        core.hot.engine.client.modifies
    );
}

/// The venue accepts the last order sent (`OrderSubmitted`, `OrderAccepted`), as a bridge reports it: a modify of it
/// then leaves for the venue.
fn accept_last(core: &mut CoreThread<RecordingClient<OrderSessions>>) {
    let occ = core.hot.engine.client.submissions.last().expect("an order went out").order_client_id;
    let events = [
        Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: occ,
            timestamp: 1,
        }),
        Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: occ,
            venue_order_id: Some(
                format!("v-{}", vike_order_sessions::test_support::name(occ)).into(),
            ),
            timestamp: 1,
        }),
    ];
    for event in events {
        core.dispatch(Ingest::Event(event));
    }
    core.dispatch_applied_fills();
}

/// **Row 19, THE EXIT RATCHET.** Long 100 with a reduce-only sell of 100 at 110 resting (a covered exit), grown in
/// steps of 90: 190 and 280 reach 90 and 180 short past flat (9 900, 19 800: under the cap, judged and passed), 370
/// reaches 270 short (29 700), refused. Before, each step under the position passed as a covered reduce, unjudged.
#[test]
fn an_exit_cannot_ratchet_past_the_mounts_position() {
    let (mut core, [first, _]) = rig();
    book(&mut core, 0, "f1", 1, 100.0);
    first.queue(placed("", -1, 100.0, OrderPlacement::Limit { price: 110.0 }, true));
    tick(&mut core, 1);
    assert!(sent(&core, -1, 100.0), "PREMISE: the covered exit rests: {:?}", first.denied());
    for (k, qty) in [190.0, 280.0].into_iter().enumerate() {
        first.queue(resize(1, qty));
        tick(&mut core, 2 + i64::try_from(k).unwrap_or_default());
    }
    assert_eq!(modifies_refused(&core), 0, "under the cap: {:?}", core.hot.recent);
    first.queue(resize(1, 370.0));
    tick(&mut core, 4);
    assert_eq!(modifies_refused(&core), 1, "{:?}", core.hot.recent);
}

/// **Many orders of ONE callback fill the cap and refuse the rest**: ten limit buys of 30 in one callback, the drain
/// summing them in order: six go (18 000), the seventh to the tenth are refused (21 000 each), each heard `Denied`
/// under its own id, on the general drain whichever drain the core would pick.
#[test]
fn a_many_orders_callback_fills_the_cap_and_refuses_the_rest() {
    for general in [false, true] {
        let (mut core, [first, _]) = rig();
        core.cold.drain_general = general;
        for _ in 0..10 {
            first.queue(limit(30.0));
        }
        tick(&mut core, 1);
        assert_eq!(sent_count(&core, 1, 30.0), 6, "{general}: {:?}", first.denied());
        assert_eq!(first.cap_refusals(), 4, "{general}");
        assert_eq!(first.denied_ids(), [Some(7), Some(8), Some(9), Some(10)], "{general}");
    }
}

/// Section 4's order (В2): the submissions lane before the brackets', whatever the call order. A bracket of 150 and a
/// market buy of 100 in one callback: the market buy goes (10 000) and the bracket is refused (25 000), called first
/// or second; a bracket is an inherent verb's, so its refusal is the core's record.
#[test]
fn lanes_are_judged_in_drain_order_whatever_the_call_order() {
    for bracket_first in [true, false] {
        let (mut core, [first, _]) = rig();
        let bracket = |b: &mut LiveBroker| b.submit_bracket(1, 150.0, None, 90.0, 110.0);
        if bracket_first {
            first.queue(bracket);
            first.queue(market(1, 100.0));
        } else {
            first.queue(market(1, 100.0));
            first.queue(bracket);
        }
        tick(&mut core, 1);
        assert!(sent(&core, 1, 100.0) && !sent(&core, 1, 150.0), "{bracket_first}");
        assert_eq!(core_refusals(&core), 1, "{bracket_first}: {:?}", core.cold.denied_orders);
    }
}

/// Row 26 (a REPLACE, В2): a limit buy of 150 rests; one callback places a new buy of 150 and cancels the old one, in
/// either call order: the cancel counts as done before the place is judged, so the new one goes (15 000).
#[test]
fn a_cancel_in_the_same_callback_frees_its_room() {
    for cancel_first in [false, true] {
        let (mut core, [first, _]) = rig();
        first.queue(limit(150.0));
        tick(&mut core, 1);
        if cancel_first {
            first.queue(cancel(1));
            first.queue(limit(150.0));
        } else {
            first.queue(limit(150.0));
            first.queue(cancel(1));
        }
        tick(&mut core, 2);
        assert_eq!(sent_count(&core, 1, 150.0), 2, "{cancel_first}: {:?}", first.denied());
        assert_eq!(first.cap_refusals(), 0, "{cancel_first}");
    }
}

/// Row 25 (В2): a mass cancel in the same callback frees every order of the mount on its engine first: a limit buy of
/// 150 rests, and a callback that places another and mass-cancels lets the new one through the cap.
#[test]
fn a_mass_cancel_in_the_same_callback_frees_the_mounts_room() {
    let (mut core, [first, _]) = rig();
    first.queue(limit(150.0));
    tick(&mut core, 1);
    first.queue(limit(150.0));
    first.queue(|b: &mut LiveBroker| b.mass_cancel());
    tick(&mut core, 2);
    assert_eq!(sent_count(&core, 1, 150.0), 2, "{:?}", first.denied());
    assert_eq!(first.cap_refusals(), 0);
}

/// Row 20 (В2): a size-only decrease in the same callback counts as done first: a limit buy of 150 rests, and a
/// callback that shrinks it to 50 and buys 150 at market reaches 200 (goes); the same buy beside no shrink reaches
/// 300 (refused).
#[test]
fn a_size_down_modify_in_the_same_callback_frees_its_room() {
    for shrink in [true, false] {
        let (mut core, [first, _]) = rig();
        first.queue(limit(150.0));
        tick(&mut core, 1);
        if shrink {
            first.queue(resize(1, 50.0));
        }
        first.queue(market(1, 150.0));
        tick(&mut core, 2);
        let went = sent_count(&core, 1, 150.0) == 2;
        assert_eq!(went, shrink, "{:?}", first.denied());
        assert_eq!(first.cap_refusals(), usize::from(!shrink));
    }
}

/// В4: an order whose cancel is OUT does not count: a limit buy of 150 rests, a callback cancels it (the venue has
/// not answered yet: a local cancel moves no status), and the next callback's buy of 150 goes.
#[test]
fn an_order_pending_cancel_does_not_count() {
    let (mut core, [first, _]) = rig();
    first.queue(limit(150.0));
    tick(&mut core, 1);
    first.queue(cancel(1));
    tick(&mut core, 2);
    first.queue(limit(150.0));
    tick(&mut core, 3);
    assert_eq!(sent_count(&core, 1, 150.0), 2, "{:?}", first.denied());
    assert_eq!(first.cap_refusals(), 0);
}

/// Row 33's posture: a SIBLING's resting orders never count against the mount (the account's `RiskGate` holds the
/// account): `second` rests a buy of 300, and `first` buys 150 (15 000 on its own book).
#[test]
fn a_siblings_resting_orders_never_count() {
    let (mut core, [first, second]) = rig();
    second.queue(limit(300.0));
    tick(&mut core, 1);
    assert!(sent(&core, 1, 300.0), "PREMISE: the sibling's buy rests");
    first.queue(market(1, 150.0));
    tick(&mut core, 2);
    assert!(sent(&core, 1, 150.0), "{:?}", first.denied());
    assert_eq!(first.cap_refusals(), 0);
}

/// Row 8 (В5): an order the core HOLDS for its release counts from its intake, and is judged at its release without
/// itself: a market buy of 150 held until 5 000 makes a buy of 60 refused (210) and one of 50 go (200); at its release
/// it meets the buy of 50 resting and goes (200), where counting itself too would refuse it (350).
#[test]
fn a_held_release_counts_while_held_and_is_judged_at_its_release_without_itself() {
    let (mut core, [first, _]) = rig();
    let release = OrderRelease { at: 5_000, price: None };
    first.queue(move |b| b.submit_market_at(SymbolId::OWN, 1, 150.0, release));
    tick(&mut core, 1);
    assert_eq!(core.cold.held_releases.len(), 1, "PREMISE: held");
    first.queue(market(1, 60.0));
    tick(&mut core, 2);
    first.queue(market(1, 50.0));
    tick(&mut core, 3);
    assert!(!sent(&core, 1, 60.0) && sent(&core, 1, 50.0), "{:?}", first.denied());
    core.drive_due_timers(5_000);
    core.dispatch_applied_fills();
    assert!(core.cold.held_releases.is_empty(), "the hold ends");
    assert!(sent(&core, 1, 150.0), "released: {:?}", core.hot.recent);
    assert!(!not_released_over_leverage(&core), "{:?}", core.hot.recent);
}

/// Row 27: a stop entry the core holds (`submit_stop`, an arm) counts at its trigger: a buy of 150 armed at 101 makes
/// a buy of 60 reach 210 at 101 (refused) and one of 40 reach 190 (19 190, goes).
#[test]
fn a_core_held_arm_counts_at_its_trigger() {
    let (mut core, [first, _]) = rig();
    first.queue(|b: &mut LiveBroker| b.submit_stop(1, 150.0, 101.0));
    tick(&mut core, 1);
    assert_eq!(
        core.cold.emulated.order_emulation_arms.values().map(|b| b.iter().count()).sum::<usize>(),
        1
    );
    first.queue(market(1, 60.0));
    tick(&mut core, 2);
    first.queue(market(1, 40.0));
    tick(&mut core, 3);
    assert!(!sent(&core, 1, 60.0) && sent(&core, 1, 40.0), "{:?}", first.denied());
    assert_eq!(first.cap_refusals(), 1);
}

/// Row 7: an EMULATED parent counts its unsent remainder (its live child, if any, in the registry): a pegged buy of
/// 150 the core works on `sim` makes a buy of 60 refused and one of 50 go.
#[test]
fn an_emulated_parents_unsent_remainder_counts() {
    let (mut core, [first, _]) = rig();
    let peg = vike_model::OrderPeg { anchor: vike_model::OrderPegAnchor::Best, offset: 0.0 };
    first.queue(placed("", 1, 150.0, OrderPlacement::Pegged { peg }, false));
    tick(&mut core, 1);
    assert!(!core.cold.emulated.working.is_empty(), "PREMISE: the core works it");
    first.queue(market(1, 60.0));
    tick(&mut core, 2);
    first.queue(market(1, 50.0));
    tick(&mut core, 3);
    assert!(!sent(&core, 1, 60.0) && sent(&core, 1, 50.0), "{:?}", first.denied());
    assert_eq!(first.cap_refusals(), 1);
}

/// The two legs of the combo below, on `deribit` (`sim`'s row takes no combo).
const LEG_A: &str = "BTC-27MAR26-100000-C";
const LEG_B: &str = "BTC-27MAR26-120000-C";

/// Row 16 against R: a RESTING combo counts leg by leg, each on its own row of a mount that declares `LEG_B` (a mount
/// declaring no leg books every fill into its one row, `fill_row_is_own`, where the two legs net): a combo of 100 units
/// buying `LEG_A` and selling `LEG_B` rests (20 000, at the cap); then the cap refuses a buy of 1 `LEG_A` (20 100) and,
/// the combo left out, lets it through. Judged white-box (`leverage_refusal_on`), the strategy's verbs aside.
#[test]
fn a_resting_combo_counts_leg_by_leg() {
    let handles = Handles::default();
    let mount = Mount {
        controller_id: Some("first".to_string()),
        strategy: Box::new(Script(handles.clone())).into(),
        venue: vike_model::Venue::Deribit,
        symbols: vec![MountLeg::same_venue(LEG_B)],
        ..budget_mount(LEG_A)
    };
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        mount_budgets: [(vike_model::MountId::new("first"), capped(2.0))].into_iter().collect(),
        ..CoreConfig::default()
    };
    let engine = vike_execution::testing::engine_on(
        vike_model::Venue::Deribit,
        LEG_A,
        RecordingClient::<OrderSessions>::default(),
    );
    let mut core = crate::runtime::test_support::core_of(engine, Vec::new(), config);
    core.hot.engine.collect_applied_fills = true;
    for leg in [LEG_A, LEG_B] {
        let e = &mut core.hot.engine;
        e.account.set_mark_from(vike_model::Venue::Deribit, leg, 100.0, MarkSource::VenueMark, 0);
        e.price_board.set_mark(
            vike_model::InstrumentKey::new(vike_model::Venue::Deribit, leg),
            100.0,
            0,
        );
    }
    let deribit_tick = |core: &mut CoreThread<RecordingClient<OrderSessions>>, now| {
        core.drive_strategy_tick_named("deribit", LEG_A, 100.0, 100.0, now, |s, ctx| {
            s.on_tick_quote(ctx, &quote_tick())
        });
    };
    handles.queue(|b: &mut LiveBroker| {
        let leg = |symbol: &str, ratio| vike_model::OrderComboLeg {
            symbol: symbol.into(),
            ratio,
            limit: None,
        };
        b.submit_combo(1, 100.0, vec![leg(LEG_A, 1), leg(LEG_B, -1)], None);
    });
    deribit_tick(&mut core, 1);
    assert_eq!(
        core.hot.engine.client.submissions.len(),
        1,
        "PREMISE: the combo rests: {:?}",
        core.hot.recent
    );
    let combo = core
        .hot
        .engine
        .registry
        .live_numbered()
        .find_map(|(n, _, o)| n.filter(|_| !o.request.combo_legs.is_empty()))
        .expect("the combo rests, numbered");
    let buy = [vike_risk::MountLeverageLeg {
        side: 1,
        quantity: 1.0,
        price: Some(100.0),
        ..Default::default()
    }];
    let at = vike_model::InstrumentKey::new(vike_model::Venue::Deribit, LEG_A);
    let verb = |_: usize| (0, at, (0, 1));
    let refused = core.leverage_refusal_on(0, (1, &verb), &buy, &[]);
    let over =
        |w: &vike_risk::RefusalExecutionRisk| w.denial() == RefusalOrderDenial::OverMountLeverage;
    assert!(refused.as_ref().is_some_and(over), "20 100: {refused:?}");
    let without = core.leverage_refusal_on(0, (1, &verb), &buy, &[combo]);
    assert_eq!(without, None, "the combo left out: 100");
}

/// Row 14 against R: a resting OCO EXIT pair over the mount's long counts ONE exit (alternatives), so it adds nothing
/// inside the long: long 70 with a reduce-only sell of 70 at 200 OCO a stop of 70 at 50 resting, a buy of 70 of a
/// declared leg reaches 14 000 and goes; summed, the two exits would take the row 70 short at 200 (21 000).
#[test]
fn a_resting_oco_exit_pair_counts_one_exit() {
    let (mut core, [first, _]) = rig_with_legs(vec![MountLeg::same_venue("ETHUSDT")]);
    let eth = vike_model::InstrumentKey::new(vike_model::Venue::Sim, "ETHUSDT");
    core.hot.engine.price_board.set_mark(eth, 100.0, 0);
    book(&mut core, 0, "f1", 1, 70.0);
    let exit = |order: OrderPlacement, other: usize| OrderListLeg {
        reduce_only: true,
        contingency: Some(vike_model::ContingencyType::Oco),
        linked: vec![other],
        ..leg(-1, 70.0, order, None)
    };
    let pair = vec![
        ("x".into(), exit(OrderPlacement::Limit { price: 200.0 }, 1)),
        ("y".into(), exit(OrderPlacement::Stop { trigger: 50.0 }, 0)),
    ];
    first.queue(move |b| {
        b.place_group(SymbolId::OWN, pair);
    });
    tick(&mut core, 1);
    assert_eq!(sent_count(&core, -1, 70.0), 2, "PREMISE: the pair rests: {:?}", first.denied());
    first.queue(placed("ETHUSDT", 1, 70.0, OrderPlacement::Market, false));
    tick(&mut core, 2);
    assert!(sent(&core, 1, 70.0), "{:?} {:?}", first.denied(), first.errors());
}

/// Rows 11 and 32: a bracket's HELD exits count only where its resting entry fills: a market bracket of 150 (stop 90,
/// target 140) rests, then a sell of 60 opens short on the flat row (6 000) beside the entry's reach (15 000 long):
/// it goes. Counted as orders alone (as if the entry never filled first), the exits would take it 210 short.
#[test]
fn a_brackets_held_exits_add_nothing_past_its_entry() {
    let (mut core, [first, _]) = rig();
    first.queue(|b: &mut LiveBroker| b.submit_bracket(1, 150.0, None, 90.0, 140.0));
    tick(&mut core, 1);
    assert_eq!(core.cold.held_orders.len(), 2, "PREMISE: the exits wait for the entry");
    first.queue(market(-1, 60.0));
    tick(&mut core, 2);
    assert!(sent(&core, -1, 60.0), "{:?}", first.denied());
    assert_eq!(first.cap_refusals(), 0);
}

/// Section 5 with R1: the cap judges the ASKED size, and the next verb sees the CUT one resting. Under an open-risk
/// ceiling of 60 % (6 000: 60 units), a market buy of 250 is refused by the cap (25 000) though R1 would cut it;
/// then one callback buys 150 (the cap passes 15 000, R1 cuts it to 60) and 140: the cap sees the 60 resting (200,
/// passes) and R1 refuses it (`open-risk-full`); had the cap seen 150 it would have refused it itself (290).
#[test]
fn the_cap_judges_the_asked_size_and_the_next_verb_sees_the_cut_one() {
    let rules = vike_model::AccountRules {
        open_risk_percent_max: Some(60.0),
        ..vike_model::AccountRules::default()
    };
    let (mut core, [first, _]) =
        rig_over(Vec::new(), CoreConfig { account_rules: Some(rules), ..CoreConfig::default() });
    core.hot.engine.gate.limits.lot_size = Some(0.5);
    first.queue(market(1, 250.0));
    tick(&mut core, 1);
    assert_eq!(first.denied(), [RefusalOrderDenial::OverMountLeverage], "the asked size");
    first.queue(market(1, 150.0));
    first.queue(market(1, 140.0));
    tick(&mut core, 2);
    assert!(sent(&core, 1, 60.0), "cut to 60: {:?}", core.hot.engine.client.submissions);
    assert_eq!(
        first.denied(),
        [RefusalOrderDenial::OverMountLeverage, RefusalOrderDenial::OpenRiskFull],
        "the second verb meets R1, not the cap"
    );
}

/// **Step 40 of `r7_gate.rs`, the core's own now**: one callback sends an OCO pair of limit buys of 30 (an order list,
/// judged AFTER the submissions) and THEN a market buy of 30 on a declared leg, the mount long 170: the market buy goes
/// first (20 000, at the cap) and the pair is refused (23 000), each leg hearing it under its id; alone, the pair would
/// fit (20 000). The simulator judges them in the same order (decision 0300's amendment of 2026-12-21; its twin is
/// `crates/vike-simulator/tests/laws/mount_leverage_law.rs`'s `an_oco_pair_after_a_market_order_of_one_hook_is_refused`).
#[test]
fn an_oco_entry_pair_after_a_market_order_of_one_callback_is_refused() {
    let (mut core, [first, _]) = rig_with_legs(vec![MountLeg::same_venue("ETHUSDT")]);
    let eth = vike_model::InstrumentKey::new(vike_model::Venue::Sim, "ETHUSDT");
    core.hot.engine.price_board.set_mark(eth, 100.0, 0);
    book(&mut core, 0, "f1", 1, 170.0);
    let entry = |price: f64, other: usize| OrderListLeg {
        contingency: Some(vike_model::ContingencyType::Oco),
        linked: vec![other],
        ..leg(1, 30.0, OrderPlacement::Limit { price }, None)
    };
    // the pair is ids 1 and 2, the market buy id 3
    first.queue(move |b| {
        b.place_group(
            SymbolId::OWN,
            vec![("l".into(), entry(60.0, 1)), ("m".into(), entry(55.0, 0))],
        );
    });
    first.queue(placed("ETHUSDT", 1, 30.0, OrderPlacement::Market, false));
    tick(&mut core, 1);
    let on_eth =
        core.hot.engine.client.submissions.iter().any(|r| r.symbol == "ETHUSDT" && r.qty == 30.0);
    assert!(on_eth, "the market buy went first: {:?}", first.denied());
    assert_eq!(first.cap_refusals(), 2, "each leg of the pair: {:?}", first.denied());
    assert_eq!(first.denied_ids(), [Some(1), Some(2)]);
}

/// P7: the mount's resting orders come back with a restart, so the same verb meets the same verdict: a limit buy of 150
/// rests (accepted), a buy of 60 is refused before the restart and after it, and a buy of 50 goes after it. The order
/// comes back as a paper book's does at its boot (the journal's `Snapshot` and the ownership file,
/// `boot_restore::rest_restored_orders`); a venue's comes back at its first reconcile pass (decision 0120), and until
/// that pass adopts it the cap does not count it.
#[test]
fn resting_orders_judge_the_same_across_a_restart() {
    let dir = budget_journal_dir();
    let state = crate::scratch::Scratch::reserved("mount-leverage-resting-restart-owners");
    let tmp = crate::scratch::Scratch::created("mount-leverage-resting-restart-tmp");
    let journal = || Some(JournalConfig::at(dir.to_path_buf()));
    let journaled = || CoreConfig {
        journal: journal(),
        journal_fence_waits_out_stalls: true,
        order_owners: Some(Box::new(
            vike_tradehub_core::order_owners::OrderOwnerLog::in_state_dir(&state),
        )),
        restored_paper_orders_gone: true,
        ..CoreConfig::default()
    };
    let (mut core, [first, _]) = rig_over(Vec::new(), journaled());
    first.queue(limit(150.0));
    tick(&mut core, 1);
    accept_last(&mut core);
    first.queue(market(1, 60.0));
    tick(&mut core, 2);
    assert!(!sent(&core, 1, 60.0), "PREMISE: refused beside the resting buy");
    core.write_exit_snap(3);
    drop(core);

    let restore =
        crate::replay::restore_for_boot::<OrderSessions>(journal().as_ref(), &tmp, 7, &[])
            .expect("read");
    let mut config = journaled();
    restore.apply_to(&mut config);
    let client = RecordingClient::<OrderSessions> {
        rests_restored: true,
        ..RecordingClient::<OrderSessions>::default()
    };
    let (mut back, [first, _]) = rig_on(client, Vec::new(), config);
    assert_eq!(
        back.hot.engine.client.restored.len(),
        1,
        "PREMISE: rested again: {:?}",
        back.hot.recent
    );
    first.queue(market(1, 60.0));
    tick(&mut back, 10);
    first.queue(market(1, 50.0));
    tick(&mut back, 11);
    assert!(
        !sent(&back, 1, 60.0) && sent(&back, 1, 50.0),
        "{:?} {:?}",
        first.denied(),
        back.hot.recent
    );
    assert_eq!(first.cap_refusals(), 1, "the same verdict after the restart");
}

/// One bar step's verbs of [`BarSteps`].
type StepVerbs = fn(&mut LiveBroker);

/// Runs `steps[k]` on its k-th closed bar and keeps every refusal it hears: its kind and the id it names.
struct BarSteps {
    steps: Vec<StepVerbs>,
    k: usize,
    heard: Arc<Mutex<Vec<String>>>,
}

impl Strategy<LiveBroker<'_>> for BarSteps {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if let Some(step) = self.steps.get(self.k) {
            step(broker);
        }
        self.k += 1;
    }
    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        let word = match event.kind {
            vike_model::OrderEventKind::Denied { .. } => "denied",
            vike_model::OrderEventKind::ModifyDenied { .. } => "modify denied",
            _ => return,
        };
        let id = event.order_strategy_id.map(vike_model::OrderStrategyId::get);
        self.heard.lock().unwrap().push(format!("{word} {id:?}"));
    }
}

/// The ratchet, many orders of one callback and a replace, one bar step each: a limit buy of 50 (id 1) grown to 100,
/// 150, 200 and 210 (refused); then it is cancelled and ten buys of 30 placed (ids 2 to 11: six go, 8 to 11 are
/// refused); then id 2 is cancelled and two buys of 30 placed (12 goes in its room, 13 is refused).
fn ratchet_many_and_replace() -> Vec<StepVerbs> {
    let steps: [StepVerbs; 7] = [
        |b| {
            b.place(SymbolId::OWN, "", 1, 50.0, OrderPlacement::Limit { price: 100.0 }, false);
        },
        |b| OrderBroker::modify(b, id(1), Some(100.0), None, None),
        |b| OrderBroker::modify(b, id(1), Some(150.0), None, None),
        |b| OrderBroker::modify(b, id(1), Some(200.0), None, None),
        |b| OrderBroker::modify(b, id(1), Some(210.0), None, None),
        |b| {
            OrderBroker::cancel(b, id(1));
            for _ in 0..10 {
                b.place(SymbolId::OWN, "", 1, 30.0, OrderPlacement::Limit { price: 100.0 }, false);
            }
        },
        |b| {
            OrderBroker::cancel(b, id(2));
            for _ in 0..2 {
                b.place(SymbolId::OWN, "", 1, 30.0, OrderPlacement::Limit { price: 100.0 }, false);
            }
        },
    ];
    steps.to_vec()
}

/// The refusals [`ratchet_many_and_replace`] hears, on either core.
const RATCHET_MANY_AND_REPLACE_HEARD: [&str; 6] = [
    "modify denied Some(1)",
    "denied Some(8)",
    "denied Some(9)",
    "denied Some(10)",
    "denied Some(11)",
    "denied Some(13)",
];

/// Eight flat one-minute bars of "sim"/BTCUSDT at 100.
fn flat_bars() -> Vec<Bar> {
    (0..8).map(|k| Bar::ohlcv(k * 60_000, 100.0, 100.0, 100.0, 100.0, 1.0)).collect()
}

/// `first` running `steps`, capped at 2, over 10 000, as the history core and the live core both mount it.
fn bar_mount(steps: Vec<StepVerbs>, heard: &Arc<Mutex<Vec<String>>>) -> CoreConfig {
    let strategy = BarSteps { steps, k: 0, heard: Arc::clone(heard) };
    let mount = Mount {
        controller_id: Some("first".to_string()),
        strategy: Box::new(strategy).into(),
        ..budget_mount(SYM)
    };
    CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        mount_budgets: [(vike_model::MountId::new("first"), capped(2.0))].into_iter().collect(),
        ..CoreConfig::default()
    }
}

/// P1 and P2: **the history core (`CoreStepper`, the backtest on the core) refuses what the live core refuses**, one
/// drain and one gather: the ratchet, many orders of one callback and a replace, stepped bar by bar on each (the live
/// core journaling, as a live or paper node does), hear the same `Denied` and `ModifyDenied` under the same ids.
#[test]
fn the_history_core_refuses_what_the_live_core_refuses() {
    let key = vike_model::SeriesKey::from_words("sim", SYM, "1m").expect("roster words");
    let mark = vike_model::InstrumentKey::new(vike_model::Venue::Sim, SYM);

    let history: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut engine =
        crate::runtime::test_support::sim_engine_with(RecordingClient::<OrderSessions>::default());
    engine.price_board.set_mark(mark, 100.0, 0);
    let bars = flat_bars();
    let config = bar_mount(ratchet_many_and_replace(), &history);
    let mut stepper = crate::history::CoreStepper::new(engine, Vec::new(), config, 0);
    let series = stepper.series(key, Arc::new(bars.clone()));
    for bar in &bars {
        stepper.at(bar.timestamp + 60_000);
        stepper.moment(&[series]);
        stepper.boundary();
    }
    drop(stepper.finish());

    let live: Arc<Mutex<Vec<String>>> = Arc::default();
    let dir = budget_journal_dir();
    let config = CoreConfig {
        journal: Some(JournalConfig::at(dir.to_path_buf())),
        journal_fence_waits_out_stalls: true,
        ..bar_mount(ratchet_many_and_replace(), &live)
    };
    let mut core = core_with(config);
    core.hot.engine.collect_applied_fills = true;
    core.hot.engine.price_board.set_mark(mark, 100.0, 0);
    for bar in bars {
        core.dispatch(Ingest::BarClose(vike_execution::BarUpdate {
            venue: key.instrument.venue,
            symbol: key.instrument.symbol,
            interval: key.interval,
            bar,
            sides: None,
            lane: vike_execution::SeriesLaneNo::NONE,
        }));
        core.dispatch_applied_fills();
    }

    let (history, live) = (history.lock().unwrap().clone(), live.lock().unwrap().clone());
    assert_eq!(live, RATCHET_MANY_AND_REPLACE_HEARD, "the live core");
    assert_eq!(history, live, "the history core hears what the live core hears");
}

/// **The cap's working memory is REUSED** (the owner's rule, no allocation per order): once warm, a judged verb of one
/// shape (a market buy refused beside a resting limit buy of 150) leaves `CoreCold::leverage_scratch` exactly as large as
/// the one before it left it: every row, resting leg, link and the judge's memory refilled, none grown.
#[test]
fn the_caps_buffers_are_reused() {
    let (mut core, [first, _]) = rig();
    first.queue(limit(150.0));
    tick(&mut core, 1);
    for (now, qty) in [(2, 60.0), (3, 70.0)] {
        first.queue(market(1, qty));
        tick(&mut core, now);
    }
    let warm = core.cold.leverage_scratch.borrow().capacity();
    assert!(warm > 0, "PREMISE: the judged verbs used it");
    first.queue(market(1, 80.0));
    tick(&mut core, 4);
    assert_eq!(core.cold.leverage_scratch.borrow().capacity(), warm, "no buffer grew");
    assert_eq!(first.cap_refusals(), 3, "{:?}", first.denied());
}
