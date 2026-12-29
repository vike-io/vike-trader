//! The engine's order doors under the gate: the contract multiplier on every lane, a live order's
//! buying power (one order, a combo's legs), the modify refusals of a trailing or adjustable stop,
//! the journal fence, the unarmed gate's bare context and its kept answer, and the owned submit.

use super::*;
use crate::bus::EventHandler;
use crate::testing::denied_reason;
use indexmap::IndexMap;
use vike_model::OrderRecord;
use vike_order_sessions::OrderSessions;

// --- The contract multiplier is lane-independent (the #458 multiplier-in-context class): the
// gate's notional (`qty × ref_price × ctx.multiplier`) feeds min_notional AND
// max_notional_per_order whether or not the margin lane is armed, as in the backtest ctx. ---

/// Engine with floors/caps armed: floor 5, cap 100; optional per-symbol multiplier grid
/// and optional buying-power lane (`initial_margin_requirement`).
fn multiplier_gate_engine(
    grid_multiplier: Option<f64>,
    initial_margin: Option<f64>,
) -> Engine<RecordingClient<OrderSessions>> {
    let grid: Option<IndexMap<String, vike_model::ContractValue>> = grid_multiplier.map(|m| {
        [("BTCUSDT".to_string(), vike_model::ContractValue::linear(m))].into_iter().collect()
    });
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, grid, BalanceMode::Delta),
        RiskGate::new(RiskLimits {
            min_notional: Some(5.0),
            max_notional_per_order: Some(100.0),
            initial_margin_requirement: initial_margin,
            ..RiskLimits::new()
        }),
        RecordingClient::<OrderSessions>::default(),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.equity_seed = 1_000.0; // ample equity for the armed lane; ignored (0.0 ctx) unarmed
    engine
}

fn buy_limit(order_client_id: &str, qty: f64, px: f64) -> OrderRequest {
    OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty,
        order_type: vike_model::OrderType::Limit,
        price: Some(px),
        timestamp: 1,
        ..Default::default()
    }
}

/// Cap side: margin lane UNARMED + multiplier 100. qty·px = 5.0 sits on the floor and under
/// the 100 cap at multiplier 1.0, but the real notional is 5·100 = 500 > cap: DENIED.
#[test]
fn unarmed_lane_notional_cap_judged_with_contract_multiplier() {
    let mut engine = multiplier_gate_engine(Some(100.0), None);
    let mut outbox = EventBusOutbox::default();
    engine.submit_order(&buy_limit("cap", 0.5, 10.0), 1, &mut outbox);
    assert_eq!(denied_reason(&outbox).as_deref(), Some("over-max-notional"));
    assert!(engine.client.submissions.is_empty(), "over-cap notional must not reach the venue");
    assert!(!engine.registry.contains_key(&key("cap")), "a denied order never enters the registry");
}

/// Floor mirror: qty·px = 0.1 < floor 5 at multiplier 1.0, but the real notional 0.1·100 = 10
/// clears the floor and sits under the cap: ADMITTED.
#[test]
fn unarmed_lane_notional_floor_judged_with_contract_multiplier() {
    let mut engine = multiplier_gate_engine(Some(100.0), None);
    let mut outbox = EventBusOutbox::default();
    engine.submit_order(&buy_limit("floor", 0.01, 10.0), 1, &mut outbox);
    assert_eq!(denied_reason(&outbox), None);
    assert_eq!(engine.client.submissions.len(), 1, "real notional clears the floor → submitted");
    assert!(engine.registry.contains_key(&key("floor")));
}

/// THE COMPAT PIN: multiplier 1.0 (symbol absent from the grid). Verdicts are the raw qty·px
/// judgment in BOTH lanes.
#[test]
fn multiplier_one_verdicts_identical_across_lanes() {
    for initial_margin in [None, Some(0.001)] {
        // below the floor → denied, both lanes
        let mut engine = multiplier_gate_engine(None, initial_margin);
        let mut outbox = EventBusOutbox::default();
        engine.submit_order(&buy_limit("lo", 0.1, 10.0), 1, &mut outbox);
        assert_eq!(
            denied_reason(&outbox).as_deref(),
            Some("below-min-notional"),
            "im={initial_margin:?}"
        );
        // over the cap → denied, both lanes
        let mut engine = multiplier_gate_engine(None, initial_margin);
        let mut outbox = EventBusOutbox::default();
        engine.submit_order(&buy_limit("hi", 20.0, 10.0), 1, &mut outbox);
        assert_eq!(
            denied_reason(&outbox).as_deref(),
            Some("over-max-notional"),
            "im={initial_margin:?}"
        );
        // in-band → admitted, both lanes
        let mut engine = multiplier_gate_engine(None, initial_margin);
        let mut outbox = EventBusOutbox::default();
        engine.submit_order(&buy_limit("ok", 1.0, 10.0), 1, &mut outbox);
        assert_eq!(denied_reason(&outbox), None, "im={initial_margin:?}");
        assert_eq!(engine.client.submissions.len(), 1, "im={initial_margin:?}");
    }
}

/// THE ARMED-LANE PIN: same mult-100 over-cap order, margin lane ARMED, denies
/// over-max-notional; an in-band mult-100 order clears notional AND buying power
/// (notional 0.05·10·100 = 50 ∈ [5, 100]; initial margin = 50·0.01 = 0.5 ≤ equity 1000).
#[test]
fn armed_lane_multiplier_behavior_unchanged() {
    let mut engine = multiplier_gate_engine(Some(100.0), Some(0.01));
    let mut outbox = EventBusOutbox::default();
    engine.submit_order(&buy_limit("cap", 0.5, 10.0), 1, &mut outbox);
    assert_eq!(denied_reason(&outbox).as_deref(), Some("over-max-notional"));

    let mut engine = multiplier_gate_engine(Some(100.0), Some(0.01));
    let mut outbox = EventBusOutbox::default();
    engine.submit_order(&buy_limit("ok", 0.05, 10.0), 1, &mut outbox);
    assert_eq!(denied_reason(&outbox), None);
    assert_eq!(engine.client.submissions.len(), 1);
}

/// ⚠ **AN ORDER ALREADY IN FLIGHT MUST CONSUME BUYING POWER**, or a strategy that submits twice
/// before the first fill gets both admitted against the same equity (an un-filled order holds no
/// position). The backtest counts its pending orders (`OrderBrokerSimulator::margin_in_use_pending_aware`).
///
/// The numbers: equity 50, im 0.1, mark 100. One order of 3 commits 3·100·1·0.1 = 30, leaving
/// free 20. A second order of 3 needs 30 > 20 and must be DENIED.
///
/// NON-VACUOUS in both directions: the FIRST order is asserted to still be admitted (so the
/// term did not simply break the gate), and a size that fits inside the remaining 20 is
/// asserted to still pass (so the denial is the margin arithmetic, not a blanket refusal of any
/// second order).
#[test]
fn a_live_unfilled_order_consumes_buying_power() {
    let mk = || {
        let mut engine = Engine::new(
            Account::new(1.0, Venue::Sim, None, BalanceMode::Delta),
            RiskGate::new(RiskLimits {
                initial_margin_requirement: Some(0.1),
                ..RiskLimits::new()
            }),
            RecordingClient::<OrderSessions>::default(),
            Venue::Sim,
            "BTCUSDT",
        );
        engine.share_sessions(vike_order_sessions::test_support::table());
        engine.equity_seed = 50.0;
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
        engine
    };
    let order = |order_client_id: &str, qty: f64| OrderRequest {
        order_client_id: key(order_client_id),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty,
        timestamp: 1,
        ..Default::default()
    };

    let mut engine = mk();
    let mut outbox = EventBusOutbox::default();
    engine.submit_order(&order("c1", 3.0), 1, &mut outbox);
    assert_eq!(engine.client.submissions.len(), 1, "the first order is admitted: 30 <= 50");

    // The venue accepts it — live, un-filled, holding no position yet.
    engine.on_event(
        &Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: key("c1"),
            venue_order_id: None,
            timestamp: 1,
        }),
        &mut outbox,
    );

    // A second order of the same size needs 30 against a remaining 20.
    let mut ob2 = EventBusOutbox::default();
    engine.submit_order(&order("c2", 3.0), 2, &mut ob2);
    assert_eq!(
        engine.client.submissions.len(),
        1,
        "the second order must be DENIED — the first committed 30 of the 50 equity, and \
             counting positions alone made that commitment invisible"
    );
    assert!(
        ob2.0.iter().any(|e| matches!(e, Event::OrderDenied(_))),
        "and it denies through the normal veto path, not by vanishing"
    );

    // ...but one that FITS in the remaining 20 still passes, so this is the margin arithmetic
    // rather than a blanket refusal of any second order.
    let mut ob3 = EventBusOutbox::default();
    engine.submit_order(&order("c3", 1.0), 3, &mut ob3);
    assert_eq!(engine.client.submissions.len(), 2, "10 <= the remaining 20 is still admitted");
}

/// **What the exposure sum may count at an order's OWN price, and what stays unpriced** (A02): only the four kinds that
/// state a price (LIMIT, STOP, STOP-LIMIT, TAKE-PROFIT) and only a finite positive one. A MARKET order, a kind this
/// build does not know and a price that is zero, negative or not a number have none, so the sum stays unbounded for
/// them and the gate keeps denying `account-exposure-unpriced`. A limit wins over a trigger, the sizing the gate
/// gives the judged order.
#[test]
fn only_a_stated_finite_positive_price_counts_a_resting_order_when_its_market_is_closed() {
    use crate::execution_engine::valuation::resting_own_price;
    use vike_model::OrderType::{Limit, Market, Stop, StopLimit, TakeProfit, Unrecognized};
    let of = |order_type, price, trigger_price| {
        resting_own_price(&OrderRequest { order_type, price, trigger_price, ..Default::default() })
    };
    assert_eq!(of(Limit, Some(10.0), None), Some(10.0));
    assert_eq!(of(Stop, None, Some(11.0)), Some(11.0));
    assert_eq!(of(TakeProfit, None, Some(12.0)), Some(12.0));
    assert_eq!(of(StopLimit, Some(9.0), Some(11.0)), Some(9.0), "the limit before the trigger");
    assert_eq!(of(StopLimit, None, Some(11.0)), Some(11.0));
    assert_eq!(of(Limit, None, Some(13.0)), Some(13.0), "the gate's `price.or(trigger_price)`");

    assert_eq!(of(Market, Some(10.0), Some(10.0)), None, "a market order has no price of its own");
    assert_eq!(of(Unrecognized("iceberg".into()), Some(10.0), None), None);
    assert_eq!(of(Limit, None, None), None, "no price stated");
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(of(Limit, Some(bad), None), None, "{bad} is not a price");
        assert_eq!(of(Stop, None, Some(bad)), None, "{bad} is not a trigger");
    }
}

/// PIN for `counted_remaining`, the ONE rule of which orders `live_order_margin` and `live_order_notional`
/// (summed by `resolved_account_exposure_excluding`) charge: every order but the judged order client id whose status is live,
/// whose remaining quantity is finite and positive, and that is not a covered reduce. One counted order, then one
/// order per skip, each of which both walks would otherwise charge.
#[test]
fn both_live_order_walks_count_the_same_orders() {
    let mut engine_under_test = engine();
    engine_under_test.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
        100.0,
        0,
    );
    // a long 10, so a sell of 2 is a covered reduce
    engine_under_test.account.positions.insert(
        (
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "BTCUSDT"),
            vike_model::events::PositionSide::Both,
        ),
        crate::PositionEntry { size: 10.0, average_price: 100.0, ..Default::default() },
    );
    for (order_client_id, side, qty, filled, status) in [
        ("counted", 1, 3.0, 1.0, OrderStatus::PartiallyFilled), // 2 left: 2 x 100
        ("judged", 1, 5.0, 0.0, OrderStatus::Accepted),
        ("canceled", 1, 7.0, 0.0, OrderStatus::Canceled),
        ("liquidated", 1, 7.0, 0.0, OrderStatus::Liquidated),
        ("overfilled", 1, 4.0, 6.0, OrderStatus::Accepted),
        ("nan", 1, f64::NAN, 0.0, OrderStatus::Accepted),
        ("covered", -1, 2.0, 0.0, OrderStatus::Accepted),
    ] {
        let mut mo = OrderRecord::new(OrderRequest {
            order_client_id: key(order_client_id),
            venue: vike_model::Venue::Sim,
            symbol: "BTCUSDT".into(),
            side,
            qty,
            order_type: vike_model::OrderType::Limit,
            price: Some(100.0),
            timestamp: 1,
            ..Default::default()
        });
        mo.status = status;
        mo.filled_qty = filled;
        engine_under_test.registry.insert(key(order_client_id), mo);
    }
    let config = engine_under_test.price_config;
    assert_eq!(
        engine_under_test.live_order_margin(&config, 0.5, &key("judged")).to_bits(),
        100.0_f64.to_bits()
    );
    // the BTCUSDT position is the judged symbol's (the gate re-adds it projected): only the orders count
    let exposure =
        engine_under_test.resolved_account_exposure_excluding("BTCUSDT", &key("judged"), &config);
    assert_eq!(exposure.to_bits(), 200.0_f64.to_bits());
}

/// A live COMBO counts its LEGS in both walks (its own `symbol` is empty, `vike_model::build_combo`): each leg
/// `|ratio| x remaining` on the side `combo side x sign(ratio)` (`RiskGate::check_combo`'s law), at its own
/// symbol's price, contract value and initial margin. A covered-reduce leg is left out, as a plain one is; an unpriced leg is
/// skipped by the margin walk and makes the exposure sum infinite, the rule for a plain order with no price.
#[test]
fn a_live_combo_counts_each_leg_at_its_own_price() {
    let grid: IndexMap<String, vike_model::ContractValue> =
        [("LEGB".to_string(), vike_model::ContractValue::linear(10.0))].into_iter().collect();
    let mut engine = Engine::new(
        Account::new(1.0, Venue::Sim, Some(grid), BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        RecordingClient::<OrderSessions>::default(),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.gate.limits.symbol_rows.set_initial_margin(vike_marketdata::Symbol::new("LEGB"), 0.25);
    engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "LEGA"),
        100.0,
        0,
    );
    // SELL 2 combos: LEGA (+1) sells 2, LEGB (-2) buys 4. A credit net, the case that read as unpriced.
    let spec = vike_model::OrderCombo {
        venue: vike_model::Venue::Sim,
        side: -1,
        qty: 2.0,
        legs: vec![
            vike_model::OrderComboLeg { symbol: "LEGA".into(), ratio: 1, limit: None },
            vike_model::OrderComboLeg { symbol: "LEGB".into(), ratio: -2, limit: None },
        ],
        net_limit: Some(-3.0),
        time_in_force: vike_model::TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };
    let req = vike_model::build_combo(&spec, key("combo")).expect("a valid spec");
    engine.registry.insert(key("combo"), OrderRecord::new(req));
    let config = engine.price_config;

    // LEGB unpriced: the margin walk counts LEGA alone (2 x 100 x 0.5); the exposure sum is unbounded.
    assert_eq!(
        engine.live_order_margin(&config, 0.5, &vike_model::orders::client_id::OrderIdKey::EMPTY),
        100.0
    );
    assert_eq!(
        engine.resolved_account_exposure_excluding(
            "LEGA",
            &vike_model::orders::client_id::OrderIdKey::EMPTY,
            &config
        ),
        f64::INFINITY
    );

    // LEGB at 50: 4 x 50 x 10 = 2 000 of exposure, 500 of margin at its own 0.25.
    engine.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "LEGB"),
        50.0,
        0,
    );
    assert_eq!(
        engine.live_order_margin(&config, 0.5, &vike_model::orders::client_id::OrderIdKey::EMPTY),
        600.0
    );
    assert_eq!(
        engine.resolved_account_exposure_excluding(
            "LEGA",
            &vike_model::orders::client_id::OrderIdKey::EMPTY,
            &config
        ),
        2_200.0
    );

    // Long 5 LEGA: the LEGA leg (sell 2) is a covered reduce and commits nothing.
    engine.account.positions.insert(
        (
            vike_model::InstrumentKey::new(vike_model::Venue::Sim, "LEGA"),
            vike_model::events::PositionSide::Both,
        ),
        crate::PositionEntry { size: 5.0, average_price: 100.0, ..Default::default() },
    );
    assert_eq!(
        engine.live_order_margin(&config, 0.5, &vike_model::orders::client_id::OrderIdKey::EMPTY),
        500.0
    );
    assert_eq!(
        engine.resolved_account_exposure_excluding(
            "LEGA",
            &vike_model::orders::client_id::OrderIdKey::EMPTY,
            &config
        ),
        2_000.0
    );
}

/// **A partly filled combo's `filled_qty` must be COMBO units**, the unit of its `qty`, or both walks misjudge
/// what still rests. BUY 10 of a 2:-1 combo (LEGA +2, LEGB -1, both at 100); 3 combo units fill, delivered the
/// way the venue that rests a partial (deribit) and the paper book deliver them: a bare `Fill` plus an FSM wrap
/// per LEG row (LEGA 6, LEGB 3), then deribit's aggregate print under the combo instrument (3 at the net), which
/// books no position. 7 units rest: LEGA 14 x 100 + LEGB 7 x 100 = 2 100 of orders (1 050 of margin at 0.5),
/// plus the 900 the filled legs now hold as positions.
#[test]
fn a_partly_filled_combo_counts_its_remaining_combo_units() {
    let mut engine_under_test = engine();
    engine_under_test.set_extra_symbols(vec!["LEGA".into(), "LEGB".into()]);
    engine_under_test.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "LEGA"),
        100.0,
        0,
    );
    engine_under_test.price_board.set_mark(
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "LEGB"),
        100.0,
        0,
    );
    let spec = vike_model::OrderCombo {
        venue: vike_model::Venue::Sim,
        side: 1,
        qty: 10.0,
        legs: vec![
            vike_model::OrderComboLeg { symbol: "LEGA".into(), ratio: 2, limit: None },
            vike_model::OrderComboLeg { symbol: "LEGB".into(), ratio: -1, limit: None },
        ],
        net_limit: Some(100.0),
        time_in_force: vike_model::TimeInForce::Gtc,
        account: None,
        order_client_id: None,
    };
    engine_under_test.registry.insert(
        key("combo"),
        OrderRecord::new(vike_model::build_combo(&spec, key("combo")).expect("a valid spec")),
    );
    let mut outbox = EventBusOutbox::default();
    engine_under_test.on_event(
        &Event::OrderSubmitted(vike_model::events::OrderSubmitted {
            order_client_id: key("combo"),
            timestamp: 1,
        }),
        &mut outbox,
    );
    engine_under_test.on_event(
        &Event::OrderAccepted(vike_model::events::OrderAccepted {
            order_client_id: key("combo"),
            venue_order_id: Some("v-combo".into()),
            timestamp: 1,
        }),
        &mut outbox,
    );
    let row = |engine_under_test: &mut Engine<RecordingClient<OrderSessions>>,
               tid: &'static str,
               symbol: &str,
               side: i32,
               qty: f64| {
        let mut outbox = EventBusOutbox::default();
        let fill = FillEvent {
            trade_id: tid.into(),
            order_client_id: key("combo"),
            venue: Venue::Sim,
            symbol: symbol.into(),
            side,
            last_qty: qty,
            last_price: 100.0,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "taker".into(),
            timestamp: 2,
            mark_price: None,
            position_side: vike_model::events::PositionSide::Both,
        };
        engine_under_test.on_event(&Event::Fill(fill.clone()), &mut outbox);
        engine_under_test.on_event(
            &Event::OrderPartiallyFilled(vike_model::events::OrderPartiallyFilled {
                order_client_id: key("combo"),
                fill,
                timestamp: 2,
            }),
            &mut outbox,
        );
    };
    row(&mut engine_under_test, "t-a", "LEGA", 1, 6.0);
    row(&mut engine_under_test, "t-b", "LEGB", -1, 3.0);
    let config = engine_under_test.price_config;
    let seen = |engine_under_test: &Engine<RecordingClient<OrderSessions>>| {
        (
            engine_under_test.registry[&key("combo")].filled_qty,
            engine_under_test.live_order_margin(
                &config,
                0.5,
                &vike_model::orders::client_id::OrderIdKey::EMPTY,
            ),
            engine_under_test.resolved_account_exposure_excluding(
                "BTCUSDT",
                &vike_model::orders::client_id::OrderIdKey::EMPTY,
                &config,
            ),
        )
    };
    assert_eq!(engine_under_test.registry[&key("combo")].status, OrderStatus::PartiallyFilled);
    assert_eq!(
        seen(&engine_under_test),
        (3.0, 1_050.0, 3_000.0),
        "(filled, margin, exposure) after the legs"
    );
    row(&mut engine_under_test, "t-net", "SIM-COMBO-LEGA_LEGB", 1, 3.0);
    assert_eq!(
        seen(&engine_under_test),
        (3.0, 1_050.0, 3_000.0),
        "deribit's net print adds no unit"
    );
}

/// A trailing order is never modified at a venue: a price, an activation or a size change is refused in
/// `TRAILING_MODIFY_REASON`'s words before anything is sent, and no cancel-then-new is planned (it would
/// restart the trail). A client that declares its own modify convention (the paper book) still moves the
/// size in place, and nothing else.
#[test]
fn a_trailing_order_is_never_modified_at_a_venue_and_only_resized_in_place() {
    use vike_model::OrderType::{Trailing, TrailingLimit};
    let rest = |client: RecordingClient<OrderSessions>, order_type: vike_model::OrderType| {
        let mut engine = crate::testing::engine_on(Venue::Deribit, "BTCUSDT", client);
        let mut mo = OrderRecord::new(OrderRequest {
            order_client_id: key("t1"),
            venue: vike_model::Venue::Deribit,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 10.0,
            order_type,
            trail: Some(50.0),
            reduce_only: true,
            timestamp: 1,
            ..Default::default()
        });
        mo.status = OrderStatus::Accepted;
        engine.registry.insert(key("t1"), mo);
        engine
    };
    let refused = |outbox: &EventBusOutbox| {
        outbox.0.iter().any(|e| {
            matches!(e, Event::OrderModifyRejected(r)
                if crate::testing::said(r.error.map(vike_errors::NestedError::written).as_ref(), "")
                    == format!("deribit: {TRAILING_MODIFY_REASON}"))
        })
    };
    for order_type in [Trailing, TrailingLimit] {
        let mut engine = rest(RecordingClient::<OrderSessions>::default(), order_type.clone());
        for (qty, px, trig) in
            [(Some(5.0), None, None), (None, Some(99.0), None), (None, None, Some(1.0))]
        {
            let mut outbox = EventBusOutbox::default();
            engine.modify_order_with_trigger(key("t1"), qty, px, trig, 5, &mut outbox);
            assert!(refused(&outbox), "{order_type}: {qty:?} {px:?} {trig:?}");
        }
        let mut outbox = EventBusOutbox::default();
        assert!(
            engine.plan_replacement(key("t1"), Some(5.0), None, None, 5, &mut outbox).is_none()
        );
        assert!(refused(&outbox), "{order_type}: no replacement is planned");
        assert!(engine.client.modifies.is_empty() && engine.client.trigger_modifies.is_empty());

        let paper = RecordingClient::<OrderSessions> {
            declared_modify_semantics: Some(vike_venues::ModifySemantics::InPlaceRemaining),
            ..RecordingClient::<OrderSessions>::default()
        };
        let mut engine = rest(paper, order_type.clone());
        let mut outbox = EventBusOutbox::default();
        engine.modify_order_with_trigger(key("t1"), None, Some(99.0), None, 5, &mut outbox);
        assert!(refused(&outbox), "{order_type}: paper refuses a price too");
        let mut outbox = EventBusOutbox::default();
        engine.modify_order_with_trigger(key("t1"), Some(5.0), None, None, 5, &mut outbox);
        assert!(!refused(&outbox), "{order_type}: paper moves the size in place");
        assert_eq!(engine.client.modifies.len(), 1, "{order_type}: the size reached the client");
    }
}

/// The ONE law the engine and the simulator's seam judge a modify's prices by, as the simulator calls it (in place, its
/// trigger never fired): each of its four refusals, a size-only change of a trailing order and of an adjustable stop
/// passing, and a cancel-then-new refusing even that; a fired trigger kind takes no trigger.
#[test]
fn the_modify_prices_law_refuses_each_case_in_its_order() {
    use vike_model::OrderType as T;
    let venue = Venue::Sim;
    let seam = ModifyPricesCase { fired: false, in_place: true };
    let judge = |order: (&T, Option<f64>, bool), case, prices| {
        modify_prices_admitted(order, case, prices, venue)
    };
    let mit = (&T::TakeProfit, None, false);
    let trail = (&T::Trailing, None, false);
    let adj = (&T::Stop, None, true);
    let limit = (&T::Limit, Some(90.0), false);
    let refused = [
        (mit, (Some(110.0), None), RefusalExecutionOrder::MitPriceModify { venue }),
        (trail, (Some(90.0), None), RefusalExecutionOrder::TrailingModify { venue }),
        (trail, (None, Some(97.0)), RefusalExecutionOrder::TrailingModify { venue }),
        (adj, (Some(99.0), None), RefusalExecutionOrder::AdjustableModify { venue }),
        (limit, (None, Some(95.0)), RefusalExecutionOrder::TriggerModifyNoTrigger { venue }),
        (limit, (Some(96.0), Some(95.0)), RefusalExecutionOrder::TriggerModifyNoTrigger { venue }),
    ];
    for (order, prices, want) in refused {
        assert_eq!(judge(order, seam, prices), Err(want), "{order:?} {prices:?}");
    }
    for order in [trail, adj] {
        assert_eq!(
            judge(order, seam, (None, None)),
            Ok((None, None)),
            "{order:?}: a size-only change"
        );
        let replaced = ModifyPricesCase { in_place: false, ..seam };
        assert!(judge(order, replaced, (None, None)).is_err(), "{order:?}: never by a replacement");
    }
    assert_eq!(judge(limit, seam, (Some(96.0), None)), Ok((Some(96.0), None)));
    let fired = ModifyPricesCase { fired: true, ..seam };
    let stop_limit = (&T::StopLimit, Some(98.0), false);
    assert_eq!(
        judge(stop_limit, fired, (Some(99.0), Some(103.0))),
        Err(RefusalExecutionOrder::TriggerModifyNoTrigger { venue }),
        "a fired stop-limit has no trigger to move"
    );
}

/// An ADJUSTABLE stop is refused as a trailing order is (decision 0267, `ADJUSTABLE_MODIFY_REASON`): a
/// price, a trigger or (at a venue) a size change, natively or by cancel-then-new, since its adjustment may
/// already have made it another order; a client that moves it in place (the paper book) moves the size.
#[test]
fn an_adjustable_stop_is_never_repriced_and_only_resized_in_place() {
    let rest = |client: RecordingClient<OrderSessions>| {
        let mut engine = crate::testing::engine_on(Venue::Deribit, "BTCUSDT", client);
        let mut mo = OrderRecord::new(OrderRequest {
            order_client_id: key("a1"),
            venue: vike_model::Venue::Deribit,
            symbol: "BTCUSDT".into(),
            side: -1,
            qty: 10.0,
            order_type: vike_model::OrderType::Stop,
            trigger_price: Some(95.0),
            adjust: Some(vike_model::OrderStopAdjust {
                at: 105.0,
                to: vike_model::OrderStopAdjustTo::Stop { stop: 101.0 },
            }),
            timestamp: 1,
            ..Default::default()
        });
        mo.status = OrderStatus::Accepted;
        engine.registry.insert(key("a1"), mo);
        engine
    };
    let refused = |outbox: &EventBusOutbox| {
        outbox.0.iter().any(|e| {
            matches!(e, Event::OrderModifyRejected(r)
                if crate::testing::said(r.error.map(vike_errors::NestedError::written).as_ref(), "")
                    == format!("deribit: {ADJUSTABLE_MODIFY_REASON}"))
        })
    };
    let mut engine = rest(RecordingClient::<OrderSessions>::default());
    for (qty, px, trig) in
        [(Some(5.0), None, None), (None, Some(99.0), None), (None, None, Some(96.0))]
    {
        let mut outbox = EventBusOutbox::default();
        engine.modify_order_with_trigger(key("a1"), qty, px, trig, 5, &mut outbox);
        assert!(refused(&outbox), "{qty:?} {px:?} {trig:?}");
    }
    let mut outbox = EventBusOutbox::default();
    assert!(engine.plan_replacement(key("a1"), Some(5.0), None, None, 5, &mut outbox).is_none());
    assert!(refused(&outbox), "no replacement is planned");
    assert!(engine.client.modifies.is_empty() && engine.client.trigger_modifies.is_empty());

    let paper = RecordingClient::<OrderSessions> {
        declared_modify_semantics: Some(vike_venues::ModifySemantics::InPlaceRemaining),
        ..RecordingClient::<OrderSessions>::default()
    };
    let mut engine = rest(paper);
    let mut outbox = EventBusOutbox::default();
    engine.modify_order_with_trigger(key("a1"), None, None, Some(96.0), 5, &mut outbox);
    assert!(refused(&outbox), "paper refuses a trigger too");
    let mut outbox = EventBusOutbox::default();
    engine.modify_order_with_trigger(key("a1"), Some(5.0), None, None, 5, &mut outbox);
    assert!(!refused(&outbox), "paper moves the size in place");
    assert_eq!(engine.client.modifies.len(), 1, "the size reached the client");
}

/// **A fence the journal could not answer** (decision 0279's addendum of 2026-11-23): an order that can open risk is
/// NOT SENT and ends `Rejected` in the journal's words, single or in a batch; a modify is NOT SENT and the order keeps
/// its terms; a cancel, a confirm and an exit the position covers still leave.
#[test]
fn a_fence_that_cannot_record_refuses_what_opens_risk_and_sends_what_reduces_it() {
    let mut engine = engine();
    crate::testing::fold(
        &mut engine,
        &[Event::Fill(FillEvent {
            trade_id: "held".into(),
            order_client_id: Default::default(),
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            side: 1,
            last_qty: 2.0,
            last_price: 100.0,
            commission: 0.0,
            commission_asset: None,
            liquidity_side: "taker".into(),
            timestamp: 1,
            mark_price: Some(100.0),
            position_side: vike_model::events::PositionSide::Both,
        })],
    );
    assert_eq!(engine.gate_position_size_of_key("BTCUSDT".into()), 2.0, "a long of 2 to close");
    let resting = buy_limit("resting", 1.0, 90.0);
    engine.submit_order(&resting, 1, &mut EventBusOutbox::default());
    let mut accepted = std::collections::VecDeque::new();
    crate::testing::accept_submit(&mut accepted, &resting);
    crate::testing::fold(&mut engine, accepted.make_contiguous());

    engine.send_fence = Some(OrderSendFence::new(|| Err(JournalCannotWrite)));
    let sell = |id: &str| OrderRequest { side: -1, ..buy_limit(id, 1.0, 110.0) };
    let mut outbox = EventBusOutbox::default();
    engine.submit_order(&buy_limit("opening", 1.0, 95.0), 2, &mut outbox);
    engine.submit_order(&sell("exit"), 2, &mut outbox);
    engine.submit_order_batch(
        &[buy_limit("batch-opening", 1.0, 95.0), sell("batch-exit")],
        2,
        &mut outbox,
    );
    engine.modify_order(key("resting"), None, Some(91.0), 3, &mut outbox);
    engine.cancel_order(key("resting"));
    engine.confirm_order_of_key(key("resting"));

    let sent: Vec<OrderClientId> = engine
        .client
        .submissions
        .iter()
        .map(|r| vike_order_sessions::test_support::table().render(r.order_client_id))
        .collect();
    assert_eq!(sent, ["resting", "exit", "batch-exit"], "only the covered exits left");
    let refused: Vec<(String, String)> = outbox
        .0
        .iter()
        .filter_map(|e| match e {
            Event::OrderRejected(r) => Some((
                vike_order_sessions::test_support::table().render(r.order_client_id).to_string(),
                crate::testing::said(r.error.map(vike_errors::NestedError::written).as_ref(), ""),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        refused,
        [
            ("opening".to_string(), JOURNAL_CANNOT_WRITE_REASON.to_string()),
            ("batch-opening".to_string(), JOURNAL_CANNOT_WRITE_REASON.to_string())
        ]
    );
    let (submit_id, modify_id) = (
        RefusalExecutionOrder::JournalCannotWrite.error_code().id,
        RefusalExecutionOrder::ModifyJournalCannotWrite { venue: Venue::Sim }.error_code().id,
    );
    assert!(outbox.0.iter().all(|e| match e {
        Event::OrderRejected(r) => r.error.map(|e| e.written().id) == Some(submit_id),
        Event::OrderModifyRejected(r) => r.error.map(|e| e.written().id) == Some(modify_id),
        _ => true,
    }));
    assert!(engine.client.modifies.is_empty(), "the modify was not sent");
    let modify_refusal = format!("sim: {JOURNAL_CANNOT_WRITE_REASON}");
    assert!(outbox.0.iter().any(|e| matches!(e, Event::OrderModifyRejected(r)
        if r.order_client_id == key("resting")
            && crate::testing::said(r.error.map(vike_errors::NestedError::written).as_ref(), "") == modify_refusal)));
    assert_eq!(engine.client.cancels, ["resting"], "the cancel left");
    assert_eq!(engine.client.confirms, ["resting"], "the confirm left");
    let answers: Vec<Event> = outbox.0.drain(..).collect();
    crate::testing::fold(&mut engine, &answers);
    assert_eq!(
        engine.registry[&key("opening")].status,
        OrderStatus::Rejected,
        "a refusal is terminal"
    );
    assert_eq!(
        engine.registry[&key("resting")].request.price,
        Some(90.0),
        "the order keeps its terms"
    );
}

/// A gate that arms nothing judges the bare context (`Engine::bare_risk_context`) exactly as the full one: the same
/// admission or refusal, the same request, the same market-data flag, through a position, a reduce, a bad size, a bad
/// side and every trading state. One armed knob ends the shortcut.
#[test]
fn an_unarmed_gate_judges_the_bare_context_as_the_full_one() {
    let mut e = engine();
    assert!(e.gate.arms_nothing(), "the builder's gate arms nothing");
    let fill = FillEvent {
        trade_id: "t1".into(),
        order_client_id: Default::default(),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 2.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: Some(100.0),
        position_side: vike_model::events::PositionSide::Both,
    };
    e.on_event(&Event::Fill(fill), &mut EventBusOutbox::default());
    let request = |side: i32, qty: f64, reduce_only: bool| OrderRequest {
        order_client_id: vike_order_sessions::test_support::key("q"),
        venue: vike_model::Venue::Sim,
        symbol: "BTCUSDT".into(),
        side,
        qty,
        reduce_only,
        price: Some(99.5),
        ..Default::default()
    };
    let shapes = [
        request(1, 1.0, false),
        request(-1, 1.0, true),
        request(-1, 5.0, false),
        request(1, 0.0, false),
        request(0, 1.0, false),
    ];
    for state in [TradingState::Active, TradingState::Reducing, TradingState::Halted] {
        e.trading_state = state;
        for req in &shapes {
            let rows = e.gate.limits.symbol_limits(req.symbol);
            let full = e.risk_context(req, None, &rows, 5);
            let bare = e.bare_risk_context::<false, false>(req, None, 5);
            // the order's symbol handed over interned reads the same covered position as its text
            let key = Some(req.symbol);
            let keyed = (
                e.risk_context(req, key, &rows, 5),
                e.bare_risk_context::<false, false>(req, key, 5),
            );
            assert_eq!(keyed.0.position_size.to_bits(), full.position_size.to_bits());
            assert_eq!(keyed.1.position_size.to_bits(), bare.position_size.to_bits());
            let a = e.gate.check(req, &full);
            let a_market = e.gate.last_verdict_read_market_data();
            let b = e.gate.check(req, &bare);
            let b_market = e.gate.last_verdict_read_market_data();
            let what =
                format!("{state:?} side {} qty {} reduce {}", req.side, req.qty, req.reduce_only);
            assert_eq!(
                (a.ok, a.denial(), a.to_string()),
                (b.ok, b.denial(), b.to_string()),
                "{what}"
            );
            assert_eq!(a.request, b.request, "{what}");
            assert_eq!(a_market, b_market, "{what}");
        }
    }
    e.gate.limits.max_notional_per_order = Some(1e9);
    assert!(!e.gate.arms_nothing(), "an armed knob ends it");
    e.gate.limits.max_notional_per_order = None;
    e.gate.require_mark = true;
    assert!(!e.gate.arms_nothing(), "so does the mark floor");
}

/// **A knob written after the gate kept its "arms nothing" answer judges the very next order**: every write borrow
/// of the gate's limits forgets the kept answer (`vike_risk::GateLimits`). The market order is one the bare context
/// admits (it prices nothing), so a stale answer would let it through the cap.
#[test]
fn a_knob_written_after_the_kept_answer_judges_the_next_order() {
    let mut e = engine();
    e.account.set_mark_from(Venue::Sim, "BTCUSDT", 100.0, MarkSource::VenueMark, 0);
    e.price_board.set_mark(vike_model::InstrumentKey::new(Venue::Sim, "BTCUSDT"), 100.0, 0);
    let market = OrderRequest {
        order_client_id: key("m"),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        qty: 2.0,
        ..Default::default()
    };
    assert!(e.gate_verdict(&market, None, None, 5).ok, "admitted, the answer kept");
    assert!(e.gate.arms_nothing());

    e.gate.limits.max_notional_per_order = Some(100.0);
    let bare = e.bare_risk_context::<false, false>(&market, None, 5);
    assert!(e.gate.check(&market, &bare).ok, "a stale answer's bare context would admit it");
    assert_eq!(
        e.gate_verdict(&market, None, None, 5).denial(),
        Some(vike_model::RefusalOrderDenial::OverMaxNotional),
        "the cap written after the kept answer judges at the mark: 2 x 100 > 100"
    );

    e.gate.limits.max_notional_per_order = None;
    assert!(e.gate_verdict(&market, None, None, 5).ok, "lifted, admitted again");
    assert!(e.gate.arms_nothing(), "and the answer kept again");
    // a write through a method (an admission's, a restore's) forgets it too
    e.gate.limits.symbol_rows.set_initial_margin(vike_marketdata::Symbol::new("ETHUSDT"), 0.5);
    assert!(!e.gate.arms_nothing(), "a per-symbol row arms the gate");
}

/// **An order handed over (`Engine::submit_order_owned`) is registered and sent as one lent
/// (`Engine::submit_order_as`)**: over orders the gate admits off the grid and orders it refuses, the
/// registered record, its handle's names (handed over interned), the order the venue was sent, the captured order
/// events and the outbox are the same, and a refused order comes back exactly as it was handed over (a sent one's box
/// emptied).
#[test]
fn an_owned_submit_registers_and_sends_what_a_lent_one_does() {
    let limits = RiskLimits {
        tick_size: Some(0.5),
        lot_size: Some(0.01),
        min_notional: Some(10.0),
        ..RiskLimits::new()
    };
    let build = || {
        let mut e =
            EngineBuilder { limits: limits.clone(), ..Default::default() }.build::<OrderSessions>();
        e.collect_applied_fills = true;
        e
    };
    let (mut lent, mut owned) = (build(), build());
    for (n, (qty, price)) in
        [(0.333, 3_000.37), (0.004, 3_000.0), (2.0, 4.0), (1.0, 2_999.9)].into_iter().enumerate()
    {
        let order = OrderRequest {
            order_client_id: key(&format!("o{n}")),
            order_type: vike_model::OrderType::Limit,
            price: Some(price),
            timestamp: 7,
            ..crate::testing::market_order(vike_order_sessions::test_support::key("t1"), 1, qty)
        };
        let (mut a, mut b) = (EventBusOutbox::default(), EventBusOutbox::default());
        lent.submit_order_as(&order, None, 9, &mut a);
        // the owned order comes with its names interned, as a mount's does: its handle is the one the lent order's
        // registration interned
        let names = Some((order.venue, order.symbol));
        let back =
            owned.submit_order_owned(Box::new(order.clone()), None, names, None, false, 9, &mut b);
        let id = &order.order_client_id;
        if let (Some(at), Some(owned_at)) =
            (lent.registry.get_index_of(id), owned.registry.get_index_of(id))
        {
            let handle = |e: &Engine<RecordingClient<OrderSessions>>, at| {
                e.registry.handle(at).map(|h| (h.venue, h.symbol))
            };
            assert_eq!(handle(&lent, at), handle(&owned, owned_at), "{id:?}: the handle's names");
        }
        match back {
            Ok((spare, last)) => {
                assert_eq!(last, None, "{id:?}: not sent by return");
                assert!(lent.registry.contains_key(id), "{id:?}: admitted by both");
                assert_eq!(*spare, OrderRequest::default(), "{id:?}: its box comes back empty");
            }
            Err(refused) => {
                assert_eq!(*refused, order, "{id:?}: a refused order comes back as it was");
                assert!(!lent.registry.contains_key(id), "{id:?}: refused by both");
            }
        }
        assert_eq!(lent.registry.get(id), owned.registry.get(id), "{id:?}: the record");
        assert_eq!(format!("{:?}", a.0), format!("{:?}", b.0), "{id:?}: the outbox");
    }
    assert_eq!(lent.client.submissions, owned.client.submissions, "what the venue was sent");
    assert_eq!(lent.client.submissions.len(), 2, "two admitted, two refused");
    let events = |e: &Engine<RecordingClient<OrderSessions>>| format!("{:?}", e.order_events);
    assert_eq!(events(&lent), events(&owned), "the captured order events");
}

/// **Names handed over that are not the order's own stop a debug build at the registration**
/// (`OrderRegistry::insert_boxed_as`): the handle takes them as given, so the debug check is what catches a caller
/// whose kept names drifted from the orders it sends. Judged with no key (a strategy's denial path registers under
/// names its gate verdict did not read), so the registration's own check is the one that fires.
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "an order's kept names are not its own venue and symbol")]
fn kept_names_that_are_not_the_orders_own_stop_a_debug_build() {
    let mut e = EngineBuilder::default().build::<OrderSessions>();
    let order = OrderRequest {
        order_client_id: key("o1"),
        order_type: vike_model::OrderType::Limit,
        price: Some(100.0),
        ..crate::testing::market_order(vike_order_sessions::test_support::key("t1"), 1, 1.0)
    };
    let verdict = e.gate_verdict(&order, None, None, 9);
    assert!(verdict.ok, "{verdict:?}");
    let names = Some((order.venue, vike_marketdata::Symbol::new("OTHER")));
    e.submit_judged_as(&order, verdict, true, None, names, 9, &mut EventBusOutbox::default());
}

/// **A key that is not the order's own symbol stops a debug build at the gate** (`Engine::gate_judgement`): the rows are
/// read by the key and the gate's band lane by `request.symbol`, so a verdict has ONE handle for the order's symbol.
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "an order's interned key is not its own symbol")]
fn a_key_that_is_not_the_orders_own_symbol_stops_a_debug_build_at_the_gate() {
    let mut e = EngineBuilder::default().build::<OrderSessions>();
    let order = OrderRequest {
        order_client_id: key("o1"),
        ..crate::testing::market_order(vike_order_sessions::test_support::key("t1"), 1, 1.0)
    };
    let _ = e.gate_verdict(&order, Some(vike_marketdata::Symbol::new("OTHER")), None, 9);
}

/// A book that answers by return and has a plain door of its own (the paper book's shape): each order it is sent,
/// with the door it came by.
#[derive(Default)]
struct DoorClient {
    sent: Vec<(&'static str, OrderRequest)>,
}

type Sessions = std::sync::Arc<OrderSessions>;
type Born = Result<Option<vike_model::LifecycleStep>, &'static str>;

impl ExecutionClient for DoorClient {
    type Sessions = OrderSessions;

    fn submit(&mut self, request: &OrderRequest, _: &Sessions) -> Result<(), &'static str> {
        self.sent.push(("submit", request.clone()));
        Ok(())
    }
    fn cancel(
        &mut self,
        _: OrderIdKey,
        _: &Sessions,
        _: vike_model::OrderCancelIntent,
    ) -> Result<(), &'static str> {
        Ok(())
    }
    fn submit_born(
        &mut self,
        request: &OrderRequest,
        _: &Sessions,
        _: crate::OrderCoreId,
        _: vike_marketdata::Symbol,
    ) -> Born {
        self.sent.push(("born", request.clone()));
        Ok(None)
    }
    fn submit_born_plain(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        _: &Sessions,
        _: crate::OrderCoreId,
        _: vike_marketdata::Symbol,
    ) -> Born {
        self.sent.push(("plain", OrderRequest::clone(&request)));
        Ok(None)
    }
    fn submit_born_plain_reduce_only(
        &mut self,
        request: vike_model::OrderRequestPlain<&OrderRequest>,
        _: &Sessions,
        _: crate::OrderCoreId,
        _: vike_marketdata::Symbol,
    ) -> Born {
        self.sent.push(("plain-reduce-only", OrderRequest::clone(&request)));
        Ok(None)
    }
}

/// An engine over a [`DoorClient`] under `limits`, long 2 `BTCUSDT` for a sell to be judged against.
fn door_engine(limits: RiskLimits) -> Engine<DoorClient> {
    let mut e = EngineBuilder { limits, ..Default::default() }.build_with(DoorClient::default());
    e.collect_applied_fills = true;
    let fill = FillEvent {
        trade_id: "t1".into(),
        order_client_id: Default::default(),
        venue: Venue::Sim,
        symbol: "BTCUSDT".into(),
        side: 1,
        last_qty: 2.0,
        last_price: 100.0,
        commission: 0.0,
        commission_asset: None,
        liquidity_side: "taker".into(),
        timestamp: 1,
        mark_price: Some(100.0),
        position_side: vike_model::events::PositionSide::Both,
    };
    e.on_event(&Event::Fill(fill), &mut EventBusOutbox::default());
    assert_eq!(e.gate_position_size_of_key("BTCUSDT".into()), 2.0);
    e
}

/// **A plain order sent by the plain door (`Engine::submit_order_owned_plain`) is judged, registered and sent as the
/// full door (`Engine::submit_order_owned`) does it**: a market and a limit, both sides, reduce-only or not, against a
/// position, by a gate that arms nothing and by one that holds a grid, a floor and the reduce-only overshoot block,
/// admitted and refused. The answer with the box that comes back, the record, the outbox, the captured order events
/// and the order the client was sent are the same. A numbered order answered by return leaves by
/// `ExecutionClient::submit_born_plain` from the plain door (by `submit_born_plain_reduce_only` where it is reduce-only)
/// and by `submit_born` from the full one; an order with no number leaves both by `submit`.
#[test]
fn a_plain_submit_is_judged_registered_and_sent_as_the_full_door_does() {
    let grid = RiskLimits {
        tick_size: Some(0.5),
        lot_size: Some(0.01),
        min_notional: Some(10.0),
        block_reduce_only_overshoot: true,
        ..RiskLimits::new()
    };
    for limits in [RiskLimits::new(), grid] {
        let (mut full, mut plain) = (door_engine(limits.clone()), door_engine(limits));
        let (mut full_doors, mut plain_doors, mut refused) = (Vec::new(), Vec::new(), 0);
        let shapes = [
            (1, 0.333, Some(3_000.37), false),
            (-1, 1.0, None, false),
            (1, 0.004, Some(3_000.0), false),
            (-1, 5.0, Some(2_999.9), false),
            (1, 2.0, None, false),
            (1, 2.0, Some(4.0), false),
            (1, 0.0, None, false),
            (-1, 0.5, Some(101.3), false),
            // reduce-only, against the long of 2: covered, past it (the grid's block refuses it), and a buy
            (-1, 1.5, None, true),
            (-1, 1.0, Some(101.3), true),
            (-1, 5.0, None, true),
            (-1, 5.0, Some(101.3), true),
            (1, 0.5, None, true),
        ];
        for (n, (side, qty, price, reduce_only)) in shapes.into_iter().enumerate() {
            let written = OrderRequest {
                order_client_id: key(&format!("p{n}")),
                timestamp: 7,
                reduce_only,
                ..crate::testing::market_order(
                    vike_order_sessions::test_support::key("t1"),
                    side,
                    qty,
                )
            };
            // held plain by the one writer, as the core's lowering writes it
            let held = vike_model::OrderRequestPlain::write(Box::new(written), price)
                .expect("a market or a limit at a finite price");
            let order = OrderRequest::clone(&held);
            assert!(order.is_plain(), "{order:?}");
            // every other order numbered, as a history core's drain numbers its own
            let slot = u32::try_from(n).expect("a few orders");
            let id = (n % 2 == 0).then(|| crate::OrderCoreId::new(slot, 1));
            let names = Some((order.venue, order.symbol));
            let (mut a, mut b) = (EventBusOutbox::default(), EventBusOutbox::default());
            let by_full =
                full.submit_order_owned(Box::new(order.clone()), id, names, None, true, 9, &mut a);
            let by_plain = if reduce_only {
                plain.submit_order_owned_plain::<true>(held, id, names, None, true, 9, &mut b)
            } else {
                plain.submit_order_owned_plain::<false>(held, id, names, None, true, 9, &mut b)
            };
            assert_eq!(by_full, by_plain, "{order:?}: the answer and the box that comes back");
            let own = &order.order_client_id;
            assert_eq!(full.registry.get(own), plain.registry.get(own), "{order:?}: the record");
            assert_eq!(format!("{:?}", a.0), format!("{:?}", b.0), "{order:?}: the outbox");
            match by_full {
                Ok(_) => {
                    full_doors.push(if id.is_some() { "born" } else { "submit" });
                    plain_doors.push(match (id.is_some(), reduce_only) {
                        (true, true) => "plain-reduce-only",
                        (true, false) => "plain",
                        (false, _) => "submit",
                    });
                }
                Err(_) => refused += 1,
            }
        }
        let doors = |e: &Engine<DoorClient>| e.client.sent.iter().map(|s| s.0).collect::<Vec<_>>();
        let orders =
            |e: &Engine<DoorClient>| e.client.sent.iter().map(|s| s.1.clone()).collect::<Vec<_>>();
        assert_eq!(orders(&full), orders(&plain), "what the client was sent");
        assert_eq!((doors(&full), doors(&plain)), (full_doors, plain_doors.clone()), "the doors");
        assert!(
            ["plain", "plain-reduce-only", "submit"].iter().all(|door| plain_doors.contains(door)),
            "{plain_doors:?}"
        );
        assert!(refused > 0, "a refusal went through both doors too");
        let events = |e: &Engine<DoorClient>| format!("{:?}", e.order_events);
        assert_eq!(events(&full), events(&plain), "the captured order events");
    }
}

/// **A plain order NOT answered by return leaves by the door every order takes** (`Engine::send_registered`'s
/// `by_return`, which only a history core's drain submit says): numbered and sent with `by_return` false, a market
/// and a limit leave both engines by `submit` (the numbered default), never by `submit_born_plain`, whose answer by
/// return nobody would fold. The answer, the outbox and the order sent are the same.
///
/// ⚠ Mutation proof: let `send_registered`'s plain copy ignore `by_return` and the plain engine's doors read `plain`.
#[test]
fn a_plain_submit_not_answered_by_return_leaves_by_the_door_every_order_takes() {
    let (mut full, mut plain) = (door_engine(RiskLimits::new()), door_engine(RiskLimits::new()));
    for (n, (side, price)) in [(1, None), (-1, Some(101.5))].into_iter().enumerate() {
        let written = OrderRequest {
            order_client_id: key(&format!("q{n}")),
            timestamp: 7,
            ..crate::testing::market_order(vike_order_sessions::test_support::key("t1"), side, 1.0)
        };
        let held = vike_model::OrderRequestPlain::write(Box::new(written), price)
            .expect("a market or a limit at a finite price");
        let order = OrderRequest::clone(&held);
        let id = Some(crate::OrderCoreId::new(u32::try_from(n).expect("two orders"), 1));
        let names = Some((order.venue, order.symbol));
        let (mut a, mut b) = (EventBusOutbox::default(), EventBusOutbox::default());
        let by_full =
            full.submit_order_owned(Box::new(order.clone()), id, names, None, false, 9, &mut a);
        let by_plain =
            plain.submit_order_owned_plain::<false>(held, id, names, None, false, 9, &mut b);
        assert!(matches!(by_full, Ok((_, None))), "{order:?}: sent, no step by return");
        assert_eq!(by_full, by_plain, "{order:?}: the answer and the box that comes back");
        assert_eq!(format!("{:?}", a.0), format!("{:?}", b.0), "{order:?}: the outbox");
    }
    let doors = |e: &Engine<DoorClient>| e.client.sent.iter().map(|s| s.0).collect::<Vec<_>>();
    assert_eq!((doors(&full), doors(&plain)), (vec!["submit"; 2], vec!["submit"; 2]), "the doors");
    let orders =
        |e: &Engine<DoorClient>| e.client.sent.iter().map(|s| s.1.clone()).collect::<Vec<_>>();
    assert_eq!(orders(&full), orders(&plain), "what the client was sent");
}

/// **Under `Reducing` and under `Halted` the plain door answers what is WRITTEN here, and the full door the same**:
/// long 2. `Reducing` denies a buy `reduce-only` and sends a sell, past the position too, and a reduce-only buy (it
/// trusts the flag); `Halted` denies a buy, a reduce-only one too, and a sell past the position `halted`, and sends a
/// sell the position covers. A denied order reaches no client; a sent one leaves by `submit_born_plain` from the plain
/// door (by `submit_born_plain_reduce_only` where it is reduce-only) and by `submit_born` from the full one.
#[test]
fn a_plain_submit_under_reducing_and_halted_answers_what_is_written_here() {
    use TradingState::{Halted, Reducing};
    // state, reduce-only, side, size, limit price, the denial
    let rows = [
        (Reducing, false, 1, 1.0, None, Some("reduce-only")),
        (Reducing, true, 1, 1.0, None, None),
        (Reducing, false, -1, 5.0, Some(101.5), None),
        (Halted, false, 1, 1.0, Some(99.5), Some("halted")),
        (Halted, true, 1, 1.0, None, Some("halted")),
        (Halted, false, -1, 5.0, None, Some("halted")),
        (Halted, false, -1, 2.0, None, None),
        (Halted, true, -1, 2.0, None, None),
    ];
    for (n, (state, reduce_only, side, qty, price, denied)) in rows.into_iter().enumerate() {
        let (mut full, mut plain) =
            (door_engine(RiskLimits::new()), door_engine(RiskLimits::new()));
        (full.trading_state, plain.trading_state) = (state, state);
        let written = OrderRequest {
            order_client_id: key(&format!("s{n}")),
            timestamp: 7,
            reduce_only,
            ..crate::testing::market_order(vike_order_sessions::test_support::key("t1"), side, qty)
        };
        let held = vike_model::OrderRequestPlain::write(Box::new(written), price)
            .expect("a market or a limit at a finite price");
        let order = OrderRequest::clone(&held);
        let id = Some(crate::OrderCoreId::new(0, 1));
        let names = Some((order.venue, order.symbol));
        let (mut a, mut b) = (EventBusOutbox::default(), EventBusOutbox::default());
        let by_full = full.submit_order_owned(Box::new(order), id, names, None, true, 9, &mut a);
        let by_plain = if reduce_only {
            plain.submit_order_owned_plain::<true>(held, id, names, None, true, 9, &mut b)
        } else {
            plain.submit_order_owned_plain::<false>(held, id, names, None, true, 9, &mut b)
        };
        let what = format!("{state:?}, reduce-only {reduce_only}, side {side}, {qty} at {price:?}");
        let doors = |e: &Engine<DoorClient>| e.client.sent.iter().map(|s| s.0).collect::<Vec<_>>();
        // the door a sent order left by, none for a denied one
        let sent_by = if reduce_only { "plain-reduce-only" } else { "plain" };
        let plain_door: &[&str] = if denied.is_some() { &[] } else { &[sent_by] };
        let full_door: &[&str] = if denied.is_some() { &[] } else { &["born"] };
        // what is written
        assert_eq!(denied_reason(&b).as_deref(), denied, "{what}");
        assert_eq!(by_plain.is_err(), denied.is_some(), "{what}");
        assert_eq!(doors(&plain), plain_door, "{what}");
        // and the full door
        assert_eq!(by_full, by_plain, "{what}: the answer and the box that comes back");
        assert_eq!(format!("{:?}", a.0), format!("{:?}", b.0), "{what}: the outbox");
        assert_eq!(doors(&full), full_door, "{what}");
    }
}
