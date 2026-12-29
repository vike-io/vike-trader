//! A lowered combo: leg fills, its one id, its account, leg limits, the option exercise and a rebalance.

use super::*;
use vike_order_sessions::OrderSessions;

/// REGRESSION (sibling #457 review, MAJOR — the fix belongs in the lowering). A combo's leg
/// fills arrive as bare `Event::Fill`s carrying LEG symbols — neither the engine's mounted
/// symbol nor (before this fix) in `extra_symbols` — so `on_event`'s account-wide-WS symbol
/// filter DROPPED them: the FSM reached Filled (the wraps route by order client id) while the Account
/// stayed flat and `Strategy::on_fill` never fired. Registration must admit every leg symbol
/// into the engine's scope.
#[test]
fn combo_leg_fills_fold_into_the_account_for_both_legs() {
    use vike_model::events::{Event, FillEvent, OrderAccepted, OrderFilled};
    let mut c = test_core_with(QueuedEventClient::default(), Vec::new());
    mark_combo_legs(&mut c, 100.0);
    c.hot.engine.collect_applied_fills = true; // a strategy is mounted: on_fill delivery matters

    let order_client_ids = c.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload);
    assert_eq!(
        order_client_ids.len(),
        1,
        "precondition: the combo was gated + registered + submitted"
    );
    let order_client_id = order_client_ids[0].clone();

    // the venue's leg-fill stream: ONE order client id, one bare Fill PER LEG carrying the LEG symbol
    // (distinct trade_ids — same-id fills are reconnect-deduped), then the terminal wrap
    let legs = combo_spec(2.0).legs;
    // `&'static str`: both call sites pass a source literal, so `TradeId: From<&'static str>`
    let mk_fill = |tid: &'static str, symbol_name: &str, side: i32| FillEvent {
        trade_id: tid.into(),
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue: Venue::Sim,
        symbol: symbol_name.into(),
        side,
        last_qty: 2.0,
        last_price: 10.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".to_string().into(),
        timestamp: 8,
        mark_price: Some(10.0),
        position_side: PositionSide::Both,
    };
    let f1 = mk_fill("t-leg1", &legs[0].symbol, 1); // ratio +1, combo bought ⇒ buy
    let f2 = mk_fill("t-leg2", &legs[1].symbol, -1); // ratio −1 ⇒ sell
    c.hot.engine.client.pending.push_back(Event::OrderAccepted(OrderAccepted {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        venue_order_id: Some("v-combo".to_string().into()),
        timestamp: 8,
    }));
    c.hot.engine.client.pending.push_back(Event::Fill(f1));
    c.hot.engine.client.pending.push_back(Event::Fill(f2.clone()));
    c.hot.engine.client.pending.push_back(Event::OrderFilled(OrderFilled {
        order_client_id: vike_order_sessions::test_support::key(order_client_id.as_str()),
        fill: f2,
        timestamp: 8,
    }));
    c.pump_client();

    // the Account gained BOTH leg positions — the whole point of the symbol admission
    assert_eq!(c.hot.engine.position_size_of_key(legs[0].symbol, PositionSide::Both), 2.0);
    assert_eq!(c.hot.engine.position_size_of_key(legs[1].symbol, PositionSide::Both), -2.0);
    // and the strategy actually HEARS its fills
    assert_eq!(c.hot.engine.applied_fills.len(), 2, "on_fill delivery for both leg fills");

    // idempotent: re-registering the same legs must not grow extra_symbols again
    let n = c.hot.engine.extra_symbols().len();
    let again = c.lower_combo(combo_spec(2.0), 9, true, EngineRoute::Payload);
    assert_eq!(again.len(), 1);
    assert_eq!(c.hot.engine.extra_symbols().len(), n, "leg symbols are admitted exactly once");
}

/// **A paper combo's two legs fill in ONE pump, and each leg's fill carries the status its own wrap left** (B9-2): the
/// paper book emits each leg's `Fill` and wrap, `OrderPartiallyFilled` but the last leg's `OrderFilled`
/// (`vike_paper`'s `emit_combo_fills`), so the fill lane ends the combo at its LAST leg alone. Each leg's fill used to
/// read the combo's status after the whole pump, `Filled`, and the lane ended it at its first leg. A combo mints no
/// strategy id (decision 0313), so no strategy hears its end on either form.
#[test]
fn a_paper_combos_two_legs_fill_in_one_pump_and_only_the_last_ends_it() {
    use vike_marketdata::test_support::{quote_sides, quoted_bar};
    use vike_model::OrderStatus::{Filled, PartiallyFilled};
    let paper = vike_paper::ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0);
    let mut c = test_core_with(paper, Vec::new());
    mark_combo_legs(&mut c, 100.0);
    c.hot.engine.collect_applied_fills = true; // a strategy is mounted: the fill lane reads the fills
    let order_client_ids = c.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload);
    assert_eq!(order_client_ids.len(), 1, "precondition: the combo rests on the paper book");
    // both legs quoted at 8: the net, 10.0 (the first leg's ask) − 10.5 (the second's bid), crosses the credit limit
    let legs = combo_spec(2.0).legs;
    for (leg, (bid, ask)) in legs.iter().zip([(9.9, 10.0), (10.5, 10.6)]) {
        let bar = quoted_bar(8, &leg.symbol, bid, ask);
        c.hot.engine.client.on_bar_sides(&bar, Some(&quote_sides(8, bid, ask)));
    }
    c.pump_client();
    let order = vike_order_sessions::test_support::key(order_client_ids[0].as_str());
    assert_eq!(c.hot.engine.registry[&order].status, Filled, "the combo filled whole");
    let heard: Vec<_> =
        c.hot.engine.applied_fills.iter().map(|af| (af.fill.symbol, af.status_after)).collect();
    assert_eq!(
        heard,
        [(legs[0].symbol, Some(PartiallyFilled)), (legs[1].symbol, Some(Filled))],
        "one pump, two leg fills: only the last leaves the combo `Filled`"
    );
}

/// A hand-built INVALID spec must refuse BEFORE the mint (adversarial review, minor #1): a
/// burned order client id would leave a sequence gap, and a gap is only diagnostic while ids that name
/// no order stay impossible — the same mint-after-validation rule the `ArmConditional` arm
/// documents.
#[test]
fn combo_invalid_spec_refuses_without_burning_an_order_client_id() {
    let mut c = test_core();
    let before_sequence = c.hot.order_client_id_gen.state().1;
    let mut spec = combo_spec(1.0);
    spec.legs.truncate(1); // < 2 legs: the constructor/Deserialize would refuse this
    let order_client_ids = c.lower_combo(spec, 7, true, EngineRoute::Payload);
    assert!(order_client_ids.is_empty());
    assert_eq!(
        c.hot.order_client_id_gen.state().1,
        before_sequence,
        "a refused spec must not burn an order client id"
    );
    assert!(c.hot.engine.client.submissions.is_empty());
    let refused =
        NoteCoreOrder::ComboRefused { refusal: vike_model::ComboError::TooFewLegs { legs: 1 } };
    assert_eq!(said(&c).last(), Some(&refused.error_code()));
}

/// A combo veto must reach `Strategy::on_order_event` exactly as a single-order veto does
/// (`gate_and_register` pushes a Denied `OrderEventOut` at its veto site) — routed by the
/// FIRST leg's symbol, because the combo request's own symbol is EMPTY by design
/// (adversarial review, minor #2).
#[test]
fn combo_denied_captures_an_order_event_for_the_strategy() {
    let mut c = test_core();
    mark_combo_legs(&mut c, 100.0);
    c.hot.engine.collect_applied_fills = true; // a strategy is mounted
    c.hot.engine.trading_state = TradingState::Halted;
    let order_client_ids = c.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload);
    assert_denied_combo(&c, &order_client_ids, "a halted gate");
    assert_eq!(c.hot.engine.order_events.len(), 1, "the veto must be captured for the strategy");
    let event = &c.hot.engine.order_events[0];
    assert_eq!(event.key.venue, Venue::Sim);
    assert_eq!(
        event.key.symbol,
        combo_spec(1.0).legs[0].symbol,
        "routed by the FIRST leg's symbol"
    );
    assert_matches!(
        &event.event.kind,
        vike_model::OrderEventKind::Denied { error, denial: vike_model::RefusalOrderDenial::Halted }
            if error.written() == vike_model::RefusalOrderDenial::Halted.error_code()
    );
}

/// A combo over legs quoted in ANOTHER currency than the account's: each leg's risk context carries
/// its rate and whether it has gone stale at the combo's own `now`, so the atomic crossing denies the
/// whole combo for a stale rate (`leg <symbol>: quote-rate-stale`, an opening structure) and admits
/// the identical combo while the rate is fresh. Legs admitted at rate 1/128 observed at 0.
#[test]
fn a_combo_over_foreign_quoted_legs_is_denied_for_a_stale_rate_and_passes_while_fresh() {
    let setup = || {
        let mut c = test_core();
        c.hot.engine.quote_asset = vike_model::Asset::USD;
        for leg in combo_spec(1.0).legs {
            let outcome = c.hot.engine.admit_symbol(&vike_execution::SymbolAdmission {
                route_key: vike_execution::testing::account_key("sim"),
                symbol: leg.symbol.to_string(),
                grid: vike_model::SymbolGrid {
                    tick_size: Some(0.25),
                    lot_size: Some(1.0),
                    ..vike_model::SymbolGrid::default()
                },
                contract_value: None,
                initial_mark: None,
                initial_mark_ms: None,
                quote_currency: vike_model::Asset::from_word("JPY"),
                quote_rate: Some(1.0 / 128.0),
                rate_as_of_ms: Some(0),
                initial_margin_requirement: None,
                release: false,
                margin_mode: None,
            });
            assert_eq!(outcome, vike_execution::AdmitOutcome::Admitted);
        }
        mark_combo_legs(&mut c, 100.0);
        c
    };

    // Fresh: the combo reaches the venue as ONE order.
    let mut fresh = setup();
    let order_client_ids = fresh.lower_combo(combo_spec(2.0), 1_000, true, EngineRoute::Payload);
    assert_eq!(order_client_ids.len(), 1);
    assert_eq!(fresh.hot.engine.client.submissions.len(), 1, "a fresh rate: the combo is admitted");

    // Stale: one millisecond past the window, the same combo is denied, by name, and never registered.
    let mut stale = setup();
    let now = vike_execution::DEFAULT_QUOTE_RATE_TTL_MS + 1;
    let order_client_ids = stale.lower_combo(combo_spec(2.0), now, true, EngineRoute::Payload);
    assert_denied_combo(&stale, &order_client_ids, "a combo over a stale rate");
    assert!(stale.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    let denial = twin_of(&mut stale, vike_model::events::EventKind::OrderDenied);
    let stale_leg = |leg: &vike_model::OrderComboLeg| vike_risk::RefusalExecutionRisk::Leg {
        symbol: leg.symbol,
        refusal: Box::new(vike_risk::RefusalExecutionRisk::Plain {
            denial: vike_model::RefusalOrderDenial::QuoteRateStale,
        }),
    };
    assert!(
        combo_spec(2.0).legs.iter().any(|leg| denial == Some(stale_leg(leg).code())),
        "the denial names the rate: {denial:?}"
    );
}

/// Two accounts of the `sim` venue: the default one at engine 0 and `sim#ALT` at engine 1.
fn two_account_core() -> CoreThread<RecordingClient<OrderSessions>> {
    let mut alt = sim_engine_with(RecordingClient::<OrderSessions>::default());
    alt.route_key = vike_execution::testing::account_key("sim#ALT");
    core_of(
        sim_engine_with(RecordingClient::<OrderSessions>::default()),
        vec![(1.0, alt)],
        CoreConfig::default(),
    )
}

/// Every order that reached a venue client, on every engine of `c`.
fn sent_anywhere(c: &CoreThread<RecordingClient<OrderSessions>>) -> usize {
    (0..=c.hot.extra_engines.len()).map(|i| c.engine(i).client.submissions.len()).sum()
}

/// [`combo_spec`] priced by its LEGS (`OrderComboLeg::limit`), no net limit.
fn leg_priced_spec() -> vike_model::OrderCombo {
    let mut spec = combo_spec(1.0);
    spec.net_limit = None;
    spec.legs[0].limit = Some(0.03);
    spec.legs[1].limit = Some(0.01);
    spec
}

/// Wave 6: a combo NAMING its account (decision 0254) is resolved BEFORE the ambiguity gate, so on a
/// venue of two accounts it reaches the named engine and only it, recorded against that engine; the
/// same combo naming none is still refused as ambiguous on that very core.
#[test]
fn a_combo_naming_an_account_reaches_that_engine_and_only_it() {
    let mut c = two_account_core();
    mark_combo_legs(&mut c, 100.0);
    let mut spec = combo_spec(1.0);
    spec.account = Some(alt());

    let order_client_ids = c.lower_combo(spec, 7, true, EngineRoute::Payload);

    assert_eq!(
        order_client_ids.len(),
        1,
        "a named account is not ambiguous: {:?}",
        c.hot.recent.back()
    );
    assert_eq!(c.engine(1).client.submissions.len(), 1, "the combo reached `sim#ALT`");
    assert_eq!(c.engine(1).client.submissions[0].account, Some(alt()), "the order carries it");
    assert_eq!(sent_anywhere(&c), 1, "exactly one book, never a fan-out");
    assert_eq!(c.row_of_name(&order_client_ids[0]), Some(1), "recorded against ALT's engine");
    assert!(
        c.engine(1)
            .registry
            .contains_key(&vike_order_sessions::test_support::key(order_client_ids[0].as_str()))
    );

    let bare = c.lower_combo(combo_spec(1.0), 8, true, EngineRoute::Payload);
    assert!(bare.is_empty(), "the account-less combo is still refused before the mint");
    let books = ["sim".to_string(), "sim#ALT".to_string()];
    let ambiguous = vike_model::accounts::account_ambiguity::refusal("combo", Venue::Sim, &books);
    assert_eq!(said(&c).last(), Some(&ambiguous.error_code()), "{:?}", c.hot.recent.back());
    assert_eq!(sent_anywhere(&c), 1);
}

/// Wave 6: a combo naming an account this node does not run is refused BY NAME before the mint, on a
/// two-account core and on a single-account one, where the venue's sole engine would otherwise answer.
#[test]
fn a_combo_naming_an_unheld_account_is_refused_in_words_and_mints_nothing() {
    let nosuch = AccountLabel::parse("NOSUCH").expect("a legal label");
    for (what, mut c) in [("two-account", two_account_core()), ("single-account", test_core())] {
        mark_combo_legs(&mut c, 100.0);
        let before_sequence = c.hot.order_client_id_gen.state().1;
        let mut spec = combo_spec(1.0);
        spec.account = Some(nosuch);

        let order_client_ids = c.lower_combo(spec, 7, true, EngineRoute::Payload);

        assert!(order_client_ids.is_empty(), "{what}: refused before the mint");
        assert_eq!(
            c.hot.order_client_id_gen.state().1,
            before_sequence,
            "{what}: nothing is minted"
        );
        assert_eq!(sent_anywhere(&c), 0, "{what}: nothing is sent");
        let refused = vike_model::RefusalOrderAccount::NotHeld {
            verb: "combo",
            account: nosuch,
            venue: Venue::Sim,
        };
        assert_eq!(said(&c).last(), Some(&refused.error_code()), "{what}: {:?}", c.hot.recent);
        assert_eq!(
            refused.id().failure_outcome(),
            vike_utility::errors::FailureOutcome::NotSent,
            "{what}"
        );
    }
}

/// Wave 6: a combo whose SENDER named its id is placed under it (nothing minted, the journal's
/// `MintedSubmit` carries it), and a RETRY under the same id places nothing new: refused whole before
/// anything is journaled or sent, in a single submit's words for a reused id and the combo's own line.
#[test]
fn a_combo_retried_under_its_own_id_places_nothing_new() {
    let dir = crate::scratch::Scratch::reserved("combo-given-id-retry");
    let journal = Some(crate::runtime::JournalConfig::at(dir.to_path_buf()));
    let mut c = core_with(CoreConfig {
        journal_fence_waits_out_stalls: true,
        journal,
        ..CoreConfig::default()
    });
    mark_combo_legs(&mut c, 100.0);
    let mut spec = combo_spec(1.0);
    spec.order_client_id = Some(vike_order_sessions::test_support::key("my-combo-1"));
    let before_sequence = c.hot.order_client_id_gen.state().1;

    assert_eq!(c.lower_combo(spec.clone(), 7, true, EngineRoute::Payload), ["my-combo-1"]);
    assert_eq!(
        c.hot.order_client_id_gen.state().1,
        before_sequence,
        "the sender's id: nothing is minted"
    );
    assert_eq!(c.hot.engine.client.submissions.len(), 1);
    assert_eq!(c.hot.engine.client.submissions[0].order_client_id, key("my-combo-1"));

    assert!(c.lower_combo(spec, 8, true, EngineRoute::Payload).is_empty(), "the retry");
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "nothing new is sent");
    assert_eq!(c.hot.engine.registry.len(), 1, "nothing new is registered");
    assert_eq!(c.hot.order_client_id_gen.state().1, before_sequence, "nor minted");
    let whole = NoteCoreOrder::ComboOrderIdInUse { venue: Venue::Sim, order: oid("my-combo-1") };
    assert_eq!(said(&c).last(), Some(&whole.error_code()), "{:?}", c.hot.recent);
    let reused = said_notes(&c, &vike_model::RefusalOrderClientIdId::WORDS);
    assert!(
        reused.iter().any(|code| texts(code).contains(&"my-combo-1".to_string())),
        "{reused:?}"
    );

    crate::testkit::waiting_out_stalls(|| c.cold.journal.get_mut().expect("journal").flush())
        .expect("flush");
    let minted: Vec<OrderClientId> =
        vike_journal::Journal::read_all(&dir, &vike_order_sessions::test_support::table())
            .expect("readable")
            .into_iter()
            .filter_map(|r| match r {
                vike_journal::JournalRecord::MintedSubmit { request: req, .. } => {
                    Some(vike_order_sessions::test_support::name(req.order_client_id))
                }
                _ => None,
            })
            .collect();
    assert_eq!(minted, ["my-combo-1"], "journaled once, under the sender's id");
}

/// Wave 6: the wire owes the grid multiple. A combo whose leg size (`|ratio| × qty`) is off the lot is
/// DENIED whole, naming the leg, and nothing reaches the venue or the paper book; the same combo on
/// the grid goes out as it was built.
#[test]
fn a_combo_with_an_off_lot_leg_is_denied_and_an_on_grid_one_goes_out_unchanged() {
    let core = || {
        let mut c = test_core();
        c.hot.engine.gate.limits.lot_size = Some(1.0);
        mark_combo_legs(&mut c, 100.0);
        c
    };
    let mut c = core();
    let order_client_ids = c.lower_combo(combo_spec(2.5), 7, true, EngineRoute::Payload);
    assert_denied_combo(&c, &order_client_ids, "an off-lot leg");
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    let denial = twin_of(&mut c, vike_model::events::EventKind::OrderDenied);
    let denial = denial.expect("the combo's OrderDenied carries its refusal");
    let admitted = vike_execution::testing::figure(&denial, "admitted").expect("the grid's size");
    let off_grid = vike_risk::RefusalExecutionRisk::LegOffGridQty {
        symbol: "BTC-27MAR26-100000-C".into(),
        qty: 2.5,
        admitted,
    };
    assert_eq!(denial, off_grid.code(), "the leg, off the grid");

    let mut c = core();
    assert_eq!(c.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload).len(), 1);
    assert_eq!(c.hot.engine.client.submissions.len(), 1, "{:?}", c.hot.recent.back());
    assert_eq!(c.hot.engine.client.submissions[0].qty, 2.0, "the combo's own size");
}

/// The spot rule meets every leg a combo SELLS (`Engine::combo_cash_denial`, ahead of the gate): the
/// sold leg a `Cash` symbol and nothing held, the combo is DENIED whole naming that leg and nothing is sent (on
/// margin the same combo goes out: `combo_passing_the_gate_mints_exactly_one_order_client_id_and_submits`).
#[test]
fn a_combo_selling_a_spot_leg_it_does_not_hold_is_denied_naming_the_leg() {
    let mut c = test_core();
    mark_combo_legs(&mut c, 100.0);
    c.hot
        .engine
        .account
        .admit_margin_mode("BTC-27MAR26-120000-C", Some(vike_model::MarginMode::Cash));
    let order_client_ids = c.lower_combo(combo_spec(2.0), 7, true, EngineRoute::Payload);
    assert_denied_combo(&c, &order_client_ids, "a spot leg sold past the holding");
    assert!(c.hot.engine.client.submissions.is_empty(), "nothing reaches the venue");
    let denial = twin_of(&mut c, vike_model::events::EventKind::OrderDenied);
    let oversell = vike_risk::RefusalExecutionRisk::Leg {
        symbol: "BTC-27MAR26-120000-C".into(),
        refusal: Box::new(vike_risk::RefusalExecutionRisk::CashOversell { free: 0.0, qty: 2.0 }),
    };
    assert_eq!(denial, Some(oversell.code()), "the sold leg, past what it holds");
}

/// Wave 6: a combo priced by its legs goes out on a STATED paper engine only (its book fills it by
/// `vike_model::combo_legs_cross`): a `Limit` with no net price, every leg's limit on the request. On
/// an engine nobody told its tier (the seed is no proof), a demo and a live one it is minted and
/// rejected TERMINAL in words (the no-combo-venue shape), and nothing is sent.
#[test]
fn a_leg_priced_combo_goes_out_on_a_paper_engine_only_and_is_rejected_in_words_elsewhere() {
    let mut paper = test_core();
    paper.hot.engine.set_tier(vike_model::AccountTier::Paper);
    mark_combo_legs(&mut paper, 100.0);
    let order_client_ids = paper.lower_combo(leg_priced_spec(), 7, true, EngineRoute::Payload);
    assert_eq!(order_client_ids.len(), 1);
    assert_eq!(paper.hot.engine.client.submissions.len(), 1, "{:?}", paper.hot.recent.back());
    let sent = &paper.hot.engine.client.submissions[0];
    assert_eq!(sent.order_type, vike_model::OrderType::Limit);
    assert_eq!(sent.price, None, "a combo priced by its legs states no net");
    let limits: Vec<Option<f64>> = sent.combo_legs.iter().map(|l| l.limit).collect();
    assert_eq!(limits, [Some(0.03), Some(0.01)]);

    for tier in [None, Some(vike_model::AccountTier::Demo), Some(vike_model::AccountTier::Live)] {
        let mut c = test_core();
        if let Some(t) = tier {
            c.hot.engine.set_tier(t);
        }
        mark_combo_legs(&mut c, 100.0);
        let before_sequence = c.hot.order_client_id_gen.state().1;

        let order_client_ids = c.lower_combo(leg_priced_spec(), 7, true, EngineRoute::Payload);

        assert_eq!(order_client_ids.len(), 1, "{tier:?}: the reject names the order it minted");
        assert_eq!(
            c.hot.order_client_id_gen.state().1,
            before_sequence + 1,
            "{tier:?}: one order client id"
        );
        assert!(c.hot.engine.client.submissions.is_empty(), "{tier:?}: nothing reaches the venue");
        assert_eq!(
            c.hot.engine.registry
                [&vike_order_sessions::test_support::key(order_client_ids[0].as_str())]
                .status,
            vike_model::OrderStatus::Rejected
        );
        let rejected = twin_of(&mut c, vike_model::events::EventKind::OrderRejected);
        let leg_limit =
            crate::runtime::refusals::RefusalCoreOrder::ComboLegLimit { venue: Venue::Sim };
        assert_eq!(
            rejected,
            Some(leg_limit.error_code()),
            "{tier:?}: no venue row takes a limit per leg"
        );
    }

    // A venue with no combo at all keeps its own words, leg limits or not.
    let mut c = test_core();
    mark_combo_legs(&mut c, 100.0);
    assert_eq!(c.lower_combo(leg_priced_spec(), 7, false, EngineRoute::Payload).len(), 1);
    let rejected = twin_of(&mut c, vike_model::events::EventKind::OrderRejected);
    let unsupported =
        crate::runtime::refusals::RefusalCoreOrder::ComboUnsupported { venue: Venue::Sim };
    assert_eq!(rejected, Some(unsupported.error_code()), "{:?}", c.hot.recent.back());
}

/// Wave 6: an option exercise is refused BY NAME on every venue, nothing minted or sent: deribit's
/// options are European, ibkr's stay closed (decision 0234), alpaca is deferred, any other venue
/// trades no option (`vike_venues::venue_caps::exercise_refusal`), an id off the roster is said by the
/// core. Its account resolves first (an unheld one is refused by name, a bare venue of two accounts as
/// ambiguous), and a spec whose terms are no exercise says so in its own words.
#[test]
fn an_option_exercise_is_refused_by_name_on_every_venue_and_sends_nothing() {
    let exercise = |venue: &str, qty: f64, account: Option<AccountLabel>| {
        OrderIntent::Exercise(Box::new(vike_model::ExerciseSpec {
            venue: Venue::from_word(venue).expect("a roster venue"),
            symbol: "BTC-27MAR26-100000-C".into(),
            qty,
            account,
        }))
    };
    let refused = |c: &mut CoreThread<RecordingClient<OrderSessions>>, intent: OrderIntent| {
        let before_sequence = c.hot.order_client_id_gen.state().1;
        assert!(c.apply_intent(intent, 7).is_empty(), "nothing is named");
        assert_eq!(c.hot.order_client_id_gen.state().1, before_sequence, "nothing is minted");
        assert_eq!(sent_anywhere(c), 0, "nothing is sent");
        said(c).pop().expect("the refusal is said")
    };
    let symbol: vike_marketdata::Symbol = "BTC-27MAR26-100000-C".into();

    for (venue, words) in [
        (Venue::Deribit, "European"),
        (Venue::Ibkr, "decision 0234"),
        (Venue::Alpaca, "deferred"),
        (Venue::Binance, "trades no option"),
    ] {
        let mut c = core_of(
            engine_on(venue, "X", RecordingClient::<OrderSessions>::default()),
            vec![],
            CoreConfig::default(),
        );
        let note = refused(&mut c, exercise(venue.word(), 1.0, None));
        let refusal =
            vike_venues::venue_caps::exercise_refusal(venue).expect("no roster venue exercises");
        assert!(refusal.to_string().contains(words), "{venue}: {refusal}");
        let head = NoteCoreOrder::ExerciseVenueRefused { qty: 1.0, symbol, venue, refusal };
        assert_eq!(note, head.error_code(), "{venue}");
    }

    let mut c = test_core();
    let note = refused(&mut c, exercise("sim", 0.0, None));
    let bad = vike_model::RefusalOrderExercise::BadQuantity { qty: 0.0, symbol };
    let own = NoteCoreOrder::ExerciseRefused { qty: 0.0, symbol, venue: Venue::Sim, refusal: bad };
    assert_eq!(note, own.error_code(), "the spec's own words");
    let nosuch = AccountLabel::parse("NOSUCH").expect("a legal label");
    let note = refused(&mut c, exercise("sim", 1.0, Some(nosuch)));
    let unheld = vike_model::RefusalOrderAccount::NotHeld {
        verb: "exercise",
        account: nosuch,
        venue: Venue::Sim,
    };
    assert_eq!(note, unheld.error_code());

    let mut c = two_account_core();
    let note = refused(&mut c, exercise("sim", 1.0, None));
    let books = ["sim".to_string(), "sim#ALT".to_string()];
    let ambiguous =
        vike_model::accounts::account_ambiguity::refusal("exercise", Venue::Sim, &books);
    assert_eq!(note, ambiguous.error_code(), "a bare venue of two accounts is ambiguous");
    let note = refused(&mut c, exercise("sim", 1.0, Some(alt())));
    let off_roster = vike_model::RefusalOrderExercise::NoRosterVenue { venue: Venue::Sim };
    let on_sim =
        NoteCoreOrder::ExerciseRefused { qty: 1.0, symbol, venue: Venue::Sim, refusal: off_roster };
    assert_eq!(note, on_sim.error_code(), "on sim, no roster venue");
}

/// **A rebalance a COMMAND carries is refused in words, nothing minted or sent**: it is a strategy's verb, worked by
/// its mount's drain, and no door builds one (v1).
#[test]
fn a_rebalance_a_command_carries_is_refused_in_words_and_sends_nothing() {
    let mut c = test_core();
    let before_sequence = c.hot.order_client_id_gen.state().1;
    let rebalance = OrderIntent::Rebalance(Box::new(vike_model::RebalanceRequest {
        label: "basket".into(),
        legs: vec![vike_model::RebalanceLeg { leg: "BTCUSDT".into(), weight: 0.5 }],
        options: vike_model::RebalanceOptions::default(),
        id: None,
    }));
    assert!(c.apply_intent(rebalance, 7).is_empty(), "nothing is named");
    assert_eq!(c.hot.order_client_id_gen.state().1, before_sequence, "nothing is minted");
    assert_eq!(sent_anywhere(&c), 0, "nothing is sent");
    let refused = NoteCoreOrder::RebalanceCommanded {
        rebalance: "rebalance basket".to_string(),
        denial: vike_model::RefusalOrderDenial::BrokenRebalance,
    };
    assert_eq!(said(&c).last(), Some(&refused.error_code()), "{:?}", c.hot.recent);
}

/// **The HOST hears an accepted combo's legs** (`CoreConfig::on_combo_legs`), once per combo and never for a
/// refused one. The core writes the legs into its engine with no `AdmitSymbol`, so this is the only way the
/// venue's reconcile client comes to read them (`vike-tradehub` commits each to the gatewayhub); before it, a
/// held leg was an `OrphanLocalPosition` on every pass once the bridge forgot the leg's fills. A leg on the
/// engine's OWN symbol is not named: the client reads that one already. The combo's id rides along, so the host can
/// tell a leg a resting combo still needs.
#[test]
fn an_accepted_combo_tells_the_host_its_legs_and_a_refused_one_tells_nothing() {
    type Heard = std::sync::Arc<
        std::sync::Mutex<
            Vec<(vike_model::accounts::account_keys::AccountRef, String, Vec<String>)>,
        >,
    >;
    let heard: Heard = Heard::default();
    let sink = std::sync::Arc::clone(&heard);
    let mut c = core_with(CoreConfig {
        on_combo_legs: Some(Box::new(
            move |route_key: vike_model::accounts::account_keys::AccountRef,
                  order_client_id: &str,
                  legs: &[String]| {
                sink.lock().unwrap().push((route_key, order_client_id.into(), legs.to_vec()));
            },
        )),
        ..CoreConfig::default()
    });
    mark_combo_legs(&mut c, 100.0);
    let legs: Vec<String> =
        combo_spec(1.0).legs.into_iter().map(|l| l.symbol.to_string()).collect();

    c.lower_combo(combo_spec(2.0), 7, false, EngineRoute::Payload);
    c.hot.engine.trading_state = TradingState::Halted;
    c.lower_combo(combo_spec(2.0), 8, true, EngineRoute::Payload);
    c.hot.engine.trading_state = TradingState::Active;
    assert!(heard.lock().unwrap().is_empty(), "a rejected and a denied combo name no leg");
    assert!(
        legs.iter().all(|leg| !c.hot.engine.accepts_symbol_key(leg.into())),
        "and admitted none"
    );

    let order_client_ids = c.lower_combo(combo_spec(2.0), 9, true, EngineRoute::Payload);
    assert_eq!(order_client_ids.len(), 1);
    assert!(
        legs.iter().all(|leg| c.hot.engine.accepts_symbol_key(leg.into())),
        "the engine took the legs"
    );
    let route_key = c.hot.engine.route_key;
    assert_eq!(
        *heard.lock().unwrap(),
        [(route_key, order_client_ids[0].to_string(), legs.clone())]
    );

    // A second combo on the same legs is heard again: the host de-duplicates (the lease knows what it told).
    c.lower_combo(combo_spec(1.0), 10, true, EngineRoute::Payload);
    assert_eq!(heard.lock().unwrap().len(), 2);

    // A leg on the engine's own symbol is left out of what the host hears.
    for i in 0..=c.hot.extra_engines.len() {
        let engine = c.engine_mut(i);
        engine.account.set_mark_from(
            vike_model::Venue::Sim,
            "BTCUSDT",
            100.0,
            MarkSource::VenueMark,
            0,
        );
        engine.price_board.set_mark(
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
            100.0,
            0,
        );
    }
    let mut own = combo_spec(1.0);
    own.legs[1].symbol = "BTCUSDT".into();
    let own_order_client_id = c.lower_combo(own, 11, true, EngineRoute::Payload);
    assert_eq!(own_order_client_id.len(), 1);
    assert_eq!(
        heard.lock().unwrap()[2],
        (route_key, own_order_client_id[0].to_string(), vec![legs[0].clone()])
    );
}
