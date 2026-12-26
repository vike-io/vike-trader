//! **Every verb that buffers sets its broker's field** (step A1, the one door: `LiveBrokerState::buffer`). Each verb of
//! the order seam and each inherent verb, on a fresh broker, leaves it saying it buffered
//! (`LiveBrokerState::buffers_anything`) with a row in a buffer, the field and the nine agreeing; a sizing verb that
//! sizes nothing leaves neither; `LiveBrokerState::clear_buffers` takes both back. A verb added without a row here is
//! still caught by the debug check after every strategy call (`LiveBrokerState::debug_check_buffered`).

use super::*;
use vike_model::SymbolId;
use vike_model::{
    Forecast, LadderTarget, OrderAttributes, OrderBroker, OrderComboLeg, OrderListLeg, OrderPeg,
    OrderPegAnchor, OrderPlacement, OrderRelease, OrderStopAdjust, OrderStopAdjustTo,
    OrderStrategyId, OrderType, RebalanceOptions, TimeInForce,
};

/// One verb, called on a fresh broker.
type Verb = fn(&mut LiveBroker);

/// Flat at 100 with 10 000 of equity, quoted in the account's money, nothing buffered.
fn fresh() -> LiveBrokerState {
    let mut b = LiveBrokerState { price: 100.0, equity: 10_000.0, ..Default::default() };
    b.set_quote_rate(1.0);
    b
}

/// An unlinked `gtc` leg selling 1.
fn leg(order_type: OrderType, price: Option<f64>, trigger_price: Option<f64>) -> OrderListLeg {
    OrderListLeg {
        side: -1,
        qty: 1.0,
        order_type,
        price,
        trigger_price,
        trail: None,
        reduce_only: false,
        time_in_force: TimeInForce::Gtc,
        parent: None,
        contingency: None,
        linked: Vec::new(),
        order_client_id: None,
    }
}

fn sid(n: u64) -> OrderStrategyId {
    OrderStrategyId::new(n).expect("an id is above zero")
}

const PEG: OrderPeg = OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.0 };
const RELEASE: OrderRelease = OrderRelease { at: 5_000, price: None };

/// The order seam's verbs (`vike_model::OrderBroker` on `LiveBroker`), its defaults included.
const SEAM: &[(&str, Verb)] = &[
    ("place market", |b| {
        OrderBroker::place(b, SymbolId::OWN, "", 1, 1.0, OrderPlacement::Market, false);
    }),
    ("place limit", |b| {
        OrderBroker::place(
            b,
            SymbolId::OWN,
            "",
            1,
            1.0,
            OrderPlacement::Limit { price: 99.0 },
            false,
        );
    }),
    ("place stop", |b| {
        OrderBroker::place(
            b,
            SymbolId::OWN,
            "",
            -1,
            1.0,
            OrderPlacement::Stop { trigger: 95.0 },
            false,
        );
    }),
    ("place stop-limit", |b| {
        let order = OrderPlacement::StopLimit { trigger: 95.0, limit: 94.0 };
        OrderBroker::place(b, SymbolId::OWN, "", -1, 1.0, order, false);
    }),
    ("place take-profit", |b| {
        let order = OrderPlacement::TakeProfit { trigger: 105.0, limit: None };
        OrderBroker::place(b, SymbolId::OWN, "", -1, 1.0, order, false);
    }),
    ("place trailing", |b| {
        let order = OrderPlacement::Trailing { trail: 2.0, activation: None };
        OrderBroker::place(b, SymbolId::OWN, "", -1, 1.0, order, false);
    }),
    ("place pegged", |b| {
        OrderBroker::place(
            b,
            SymbolId::OWN,
            "",
            1,
            1.0,
            OrderPlacement::Pegged { peg: PEG },
            false,
        );
    }),
    ("place iceberg", |b| {
        let order = OrderPlacement::Iceberg { price: 99.0, display: 0.5 };
        OrderBroker::place(b, SymbolId::OWN, "", 1, 1.0, order, false);
    }),
    ("place reduce-only", |b| {
        OrderBroker::place(b, SymbolId::OWN, "", -1, 1.0, OrderPlacement::Market, true);
    }),
    ("place_exit_leg", |b| {
        let order = OrderPlacement::Stop { trigger: 95.0 };
        OrderBroker::place_exit_leg(b, SymbolId::OWN, None, "", -1, 1.0, order);
    }),
    // a broker whose book asked for the in-bar facts notes the leg's exit through the same door
    ("place_exit_leg noting its exit", |b| {
        b.in_bar_facts = true;
        let order = OrderPlacement::Stop { trigger: 95.0 };
        OrderBroker::place_exit_leg(b, SymbolId::OWN, None, "", -1, 1.0, order);
    }),
    ("place_exit_leg joining an exit", |b| {
        b.in_bar_facts = true;
        let order = OrderPlacement::Limit { price: 110.0 };
        OrderBroker::place_exit_leg(b, SymbolId::OWN, Some(sid(1)), "", -1, 1.0, order);
    }),
    ("place_at_close", |b| {
        OrderBroker::place_at_close(b, SymbolId::OWN, "", 1, 1.0, false);
    }),
    ("place_close_from_fill", |b| {
        OrderBroker::place_close_from_fill(b, SymbolId::OWN, "", -1, 1.0, 101.0);
    }),
    ("place_group", |b| {
        let legs = vec![
            ("tp".to_string(), leg(OrderType::Limit, Some(110.0), None)),
            ("sl".to_string(), leg(OrderType::Stop, None, Some(95.0))),
        ];
        OrderBroker::place_group(b, SymbolId::OWN, legs);
    }),
    ("modify", |b| OrderBroker::modify(b, sid(1), None, Some(98.0), None)),
    ("cancel", |b| OrderBroker::cancel(b, sid(1))),
    ("deny", |b| {
        OrderBroker::deny(
            b,
            SymbolId::OWN,
            "",
            1.0,
            vike_model::RefusalOrderDenial::StrategyRefused.error_code(),
        );
    }),
    ("rebalance", |b| {
        OrderBroker::rebalance(b, "basket", &[(SymbolId::OWN, 0.5)], RebalanceOptions::default());
    }),
    ("publish_forecast", |b| {
        let forecast = Forecast::new(0.5, 60_000, None).expect("a good forecast");
        OrderBroker::publish_forecast(b, SymbolId::OWN, forecast);
    }),
];

/// The inherent verbs: the sizing ones of `LiveBroker` (each where it sizes a delta) and those of `LiveBrokerState`.
const INHERENT: &[(&str, Verb)] = &[
    ("order_target", |b| b.order_target(1.0)),
    ("order_target_value", |b| b.order_target_value(1_000.0)),
    ("order_target_percent", |b| b.order_target_percent(0.1)),
    ("set_holdings on a lot grid", |b| {
        b.set_grid(1.0, 0.0, 0.0, 0.0);
        b.set_holdings(0.5);
    }),
    ("set_holdings with no grid", |b| b.set_holdings(0.5)),
    ("submit_market_reduce", |b| b.submit_market_reduce(-1, 1.0)),
    ("submit_stop_reduce", |b| b.submit_stop_reduce(-1, 1.0, 95.0)),
    ("submit_trailing_reduce", |b| b.submit_trailing_reduce(-1, 1.0, 2.0, None, None)),
    ("submit_stop_limit", |b| b.submit_stop_limit(-1, 1.0, 95.0, 94.0)),
    ("submit_take_profit", |b| b.submit_take_profit(-1, 1.0, 105.0, Some(105.5))),
    ("submit_limit_attributed", |b| {
        let attributes = OrderAttributes { all_or_none: true, ..Default::default() };
        b.submit_limit_attributed(1, 1.0, 99.0, attributes);
    }),
    ("submit_trailing_take_profit", |b| b.submit_trailing_take_profit(-1, 1.0, 2.0, None, true)),
    ("submit_trailing_percent", |b| {
        b.submit_trailing_percent(OrderType::Trailing, -1, 1.0, 2.0, None, None, true);
    }),
    ("submit_stop_adjustable", |b| {
        let adjust = OrderStopAdjust { at: 105.0, to: OrderStopAdjustTo::Stop { stop: 99.0 } };
        b.submit_stop_adjustable(-1, 1.0, 95.0, None, adjust, true);
    }),
    ("submit_limit_time_in_force", |b| {
        b.submit_limit_time_in_force(SymbolId::OWN, 1, 1.0, 99.0, TimeInForce::Day, None);
    }),
    ("submit_limit_post_only", |b| b.submit_limit_post_only(SymbolId::OWN, 1, 1.0, 99.0)),
    ("submit_market_at", |b| b.submit_market_at(SymbolId::OWN, 1, 1.0, RELEASE)),
    ("submit_limit_at", |b| {
        b.submit_limit_at(SymbolId::OWN, 1, 1.0, 99.0, TimeInForce::Gtc, None, RELEASE);
    }),
    ("submit_stop", |b| b.submit_stop(-1, 1.0, 95.0)),
    ("submit_trailing", |b| b.submit_trailing(-1, 1.0, 2.0)),
    ("submit_trailing_limit", |b| b.submit_trailing_limit(-1, 1.0, 2.0, 0.5)),
    ("mass_cancel", |b| b.mass_cancel()),
    ("submit_bracket", |b| b.submit_bracket(1, 1.0, None, 95.0, 105.0)),
    ("submit_group", |b| {
        b.submit_group(vec![leg(OrderType::Limit, Some(110.0), None)]);
    }),
    ("submit_oco", |b| {
        let (take_profit, stop_loss) =
            (leg(OrderType::Limit, Some(110.0), None), leg(OrderType::Stop, None, Some(95.0)));
        b.submit_oco(take_profit, stop_loss);
    }),
    ("submit_ladder", |b| {
        b.submit_ladder(1, 2.0, Some(100.0), 95.0, vec![LadderTarget { price: 105.0, qty: 2.0 }]);
    }),
    ("submit_combo", |b| {
        let legs = vec![
            OrderComboLeg { symbol: "A".into(), ratio: 1, limit: None },
            OrderComboLeg { symbol: "B".into(), ratio: -1, limit: None },
        ];
        b.submit_combo(1, 1.0, legs, Some(0.5));
    }),
];

/// The sizing verbs' branches that size nothing: at the position already held, and with no usable price.
const SIZES_NOTHING: &[(&str, Verb)] = &[
    ("order_target at the position held", |b| b.order_target(0.0)),
    ("order_target_value with no price", |b| {
        b.price = 0.0;
        b.order_target_value(1_000.0);
    }),
    ("order_target_percent with no price", |b| {
        b.price = 0.0;
        b.order_target_percent(0.1);
    }),
    ("set_holdings with no price", |b| {
        b.price = 0.0;
        b.set_holdings(0.5);
    }),
];

#[test]
fn every_buffering_verb_sets_the_buffered_field() {
    // the verbs that buffer past the submissions (the drain's one bit, `LiveBrokerState::buffered_past_submissions`)
    let mut past_submissions = 0;
    for (name, verb) in SEAM.iter().chain(INHERENT) {
        let mut state = fresh();
        verb(&mut LiveBroker::new(&mut state));
        assert!(state.buffers_anything(), "{name} buffered and its broker says nothing");
        assert!(!state.buffers_empty(), "{name} buffers a row");
        assert!(state.buffered, "{name}: the field says it");
        // the bit the drain's fast path reads says what the seven buffers past the submissions hold
        let quiet = state.brackets.is_empty()
            && state.order_lists.is_empty()
            && state.combos.is_empty()
            && state.modifications.is_empty()
            && state.cancels.is_empty()
            && state.order_emulation_arms.is_empty()
            && !*state.mass_cancel;
        assert_eq!(
            state.buffered_past_submissions, !quiet,
            "{name}: the bit for a verb past the submissions"
        );
        past_submissions += usize::from(!quiet);
        state.clear_buffers();
        assert!(
            !state.buffers_anything() && state.buffers_empty(),
            "{name}: clear_buffers takes the rows and the field back"
        );
        assert!(!state.buffered_past_submissions, "{name}: and the bit past the submissions");
    }
    assert_eq!(
        past_submissions, 12,
        "a group, a modify and a cancel of the seam; three arms, the mass cancel, a bracket, three lists and a combo"
    );
    assert_eq!(
        (SEAM.len(), INHERENT.len()),
        (20, 27),
        "a row per verb (set_holdings twice, place_exit_leg three times)"
    );
}

#[test]
fn a_sizing_verb_that_sizes_nothing_leaves_the_field_unset() {
    for (name, verb) in SIZES_NOTHING {
        let mut state = fresh();
        verb(&mut LiveBroker::new(&mut state));
        assert!(!state.buffers_anything() && state.buffers_empty(), "{name} buffered nothing");
    }
}
