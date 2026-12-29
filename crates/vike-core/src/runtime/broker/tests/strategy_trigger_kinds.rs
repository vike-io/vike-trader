//! A MOUNTED STRATEGY'S STOP-LIMIT AND TAKE-PROFIT (`LiveBrokerState::submit_stop_limit`,
//! `LiveBrokerState::submit_take_profit`): ORDERS through the capability row in decision 0237's shape, and the
//! drain's order-terms rule (`vike_model::order_terms_refusal`) in front of them. White-box, driven the way the
//! runtime drives a strategy (`drive_strategy_feed_status` -> the hook -> `drain_broker` ->
//! `apply_strategy_intent` -> `lower_submit`), so the verb, the drain, the preflight and the lifecycle the
//! strategy hears are all in the path.
//!
//! What each test pins:
//!
//! * the verbs buffer a plain (not reduce-only) order with no id on the mount's own symbol, in the ORDER lane
//!   (an inherent verb's order: no strategy hears an order event of it, decision 0313);
//! * a row that lists the kind gets it NATIVELY, with its trigger and its limit, owned by the mount;
//! * a row that does not refuses it by name, `TRIGGER_UNSUPPORTED`, as a terminal `Rejected` the
//!   registered under the mount, never a plain stop or a market;
//! * a stated `paper` engine sends it to the simulator where the row lists the kind, and is refused where it
//!   does not (decision 0201 relaxes the reduce-only axis alone);
//! * terms or a lifetime the drain's two rules refuse (`order_terms_refusal`, `lifetime_refusal`) are a
//!   `Denied` on the operator's list, before anything is minted, sent or registered; a lifetime they accept passes.

use std::sync::{Arc, Mutex};
use vike_model::Venue;
use vike_order_sessions::OrderSessions;

use super::*;
use vike_execution::testing::{RecordingClient, engine_on};
use vike_model::{
    AccountTier, OrderEvent, OrderEventKind, OrderStatus, OrderType, SymbolId, TimeInForce,
};

use crate::runtime::test_support::core_of;

type Core = CoreThread<RecordingClient<OrderSessions>>;
type Heard = Arc<Mutex<Vec<OrderEvent>>>;

const SYM: &str = "X";
const TRIGGER: f64 = 95.0;
const LIMIT: f64 = 94.5;
/// A `gtd` expiry far after any dispatch's `now` (2100-01-01).
const FAR: i64 = 4_102_444_800_000;

/// Which verb the strategy calls, with its prices.
#[derive(Clone, Copy, Debug)]
enum Verb {
    StopLimit {
        trigger: f64,
        limit: f64,
    },
    TakeProfit {
        trigger: f64,
        limit: Option<f64>,
    },
    /// `LiveBrokerState::submit_limit_time_in_force`, the one verb that names a lifetime and an expiry.
    LimitTimeInForce {
        price: f64,
        tif: TimeInForce,
        expiry: Option<i64>,
    },
}

impl Verb {
    /// What the buffered order is: its kind, its limit (`price`) and its trigger.
    fn terms(self) -> (OrderType, Option<f64>, Option<f64>) {
        match self {
            Verb::StopLimit { trigger, limit } => {
                (OrderType::StopLimit, Some(limit), Some(trigger))
            }
            Verb::TakeProfit { trigger, limit } => (OrderType::TakeProfit, limit, Some(trigger)),
            Verb::LimitTimeInForce { price, .. } => (OrderType::Limit, Some(price), None),
        }
    }
}

/// The verbs under test with good terms: a stop-limit, a limit-if-touched and a market-if-touched.
const GOOD: [Verb; 3] = [
    Verb::StopLimit { trigger: TRIGGER, limit: LIMIT },
    Verb::TakeProfit { trigger: TRIGGER, limit: Some(LIMIT) },
    Verb::TakeProfit { trigger: TRIGGER, limit: None },
];

/// Calls its ONE verb (a SELL of 2) on its first feed-status call, and records every lifecycle event it hears.
struct Places {
    verb: Verb,
    heard: Heard,
}

impl Strategy<LiveBroker<'_>> for Places {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        match self.verb {
            Verb::StopLimit { trigger, limit } => broker.submit_stop_limit(-1, 2.0, trigger, limit),
            Verb::TakeProfit { trigger, limit } => {
                broker.submit_take_profit(-1, 2.0, trigger, limit)
            }
            Verb::LimitTimeInForce { price, tif, expiry } => {
                broker.submit_limit_time_in_force(SymbolId::OWN, -1, 2.0, price, tif, expiry)
            }
        }
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &OrderEvent) {
        self.heard.lock().unwrap().push(*event);
    }
}

/// A core whose one engine is `venue`'s (a ROSTER venue, so its capability row is enforced), told `tier`
/// when one is given, with one mount on `X` running [`Places`]; then the strategy runs once and every
/// lifecycle event is delivered.
fn run(venue: Venue, tier: Option<AccountTier>, verb: Verb) -> (Core, Vec<OrderEvent>) {
    run_at(venue, tier, verb, None)
}

/// [`run`] with the core's clock set to `now` first, when one is given.
fn run_at(
    venue: Venue,
    tier: Option<AccountTier>,
    verb: Verb,
    now: Option<i64>,
) -> (Core, Vec<OrderEvent>) {
    let mut engine = engine_on(venue, SYM, RecordingClient::<OrderSessions>::default());
    if let Some(tier) = tier {
        engine.set_tier(tier);
    }
    let heard: Heard = Arc::new(Mutex::new(Vec::new()));
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("tk".to_string()),
        underlying_symbol: None,
        venue,
        symbol: SYM.into(),
        interval: "1m".into(),
        strategy: Box::new(Places { verb, heard: Arc::clone(&heard) }).into(),
    };
    let mut c =
        core_of(engine, Vec::new(), CoreConfig { strategy: Some(mount), ..CoreConfig::default() });
    // What `spawn_core` turns on for a mounted primary, which `core_of` does not: the lifecycle buffer.
    c.hot.engine.collect_applied_fills = true;
    if let Some(now) = now {
        c.hot.engine.now_ms = now;
    }
    c.drive_strategy_feed_status(venue, SYM.into(), FeedStatus::Disconnected);
    c.dispatch_applied_fills();
    let heard = heard.lock().unwrap().clone();
    (c, heard)
}

/// How many of the ring's `OrderRejected` twins carry the row's refusal of the trigger kind `kind` on polymarket
/// (`TRIGGER_UNSUPPORTED`), the delivered events drained in first as `handle` does.
fn trigger_refused(
    c: &mut CoreThread<RecordingClient<OrderSessions>>,
    kind: &vike_model::OrderType,
) -> usize {
    c.drain_delivered();
    let refused = vike_venues::PreflightDeny::Trigger {
        kind: kind.as_str().into(),
        venue: vike_model::Venue::Polymarket,
    };
    crate::runtime::test_support::twin_errors(c, vike_model::events::EventKind::OrderRejected)
        .iter()
        .filter(|e| **e == Some(refused.error_code()))
        .count()
}

fn armed(c: &Core) -> usize {
    c.cold.emulated.order_emulation_arms.values().map(|b| b.len()).sum()
}

/// The two verbs buffer an order with NO ID and no label on the mount's own symbol (the producer half of
/// `a_placing_verb_mints_the_id_and_carries_only_the_symbol_its_verb_named`'s sweep), plain, `Gtc`, in the order lane
/// and not the core's own conditional book: a stop-limit carries its limit as `price`, a take-profit its limit or none.
#[test]
fn the_verbs_buffer_a_plain_order_with_no_id_on_the_mounts_own_symbol() {
    let mut b = LiveBrokerState {
        ids: vike_model::OrderStrategyIds::default(),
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
        universe: None,
    };
    b.submit_stop_limit(-1, 2.0, TRIGGER, LIMIT);
    b.submit_take_profit(1, 3.0, TRIGGER, Some(LIMIT));
    b.submit_take_profit(1, 4.0, TRIGGER, None);

    assert!(b.order_emulation_arms.is_empty(), "not the core's own book");
    let got: Vec<_> = b
        .submissions
        .iter()
        .map(|s| (s.order_type.clone(), s.side, s.qty, s.price, s.trigger))
        .collect();
    assert_eq!(
        got,
        vec![
            (OrderType::StopLimit, -1, 2.0, Some(LIMIT), Some(TRIGGER)),
            (OrderType::TakeProfit, 1, 3.0, Some(LIMIT), Some(TRIGGER)),
            (OrderType::TakeProfit, 1, 4.0, None, Some(TRIGGER)),
        ]
    );
    for s in &b.submissions {
        let unnamed = s.symbol.is_none() && s.id.is_none() && s.label.is_empty();
        assert!(unnamed && !s.reduce_only, "{}", s.order_type);
        let expiry = BufferedSubmitTerms::of(s.terms.as_deref()).gtd_expiry;
        assert_eq!((s.time_in_force, expiry), (vike_model::TimeInForce::Gtc, None));
    }
}

/// **A row that lists the kind rests it NATIVELY** (deribit lists `stop_limit` and `take_profit`): the order
/// reaches the client as that kind with its trigger and its limit, not reduce-only, owned by the mount, and the
/// core arms nothing.
#[test]
fn on_a_row_that_lists_the_kind_the_order_is_native_and_the_mounts() {
    for verb in GOOD {
        let (c, heard) = run(Venue::Deribit, None, verb);
        let (kind, limit, trigger) = verb.terms();

        assert_eq!(armed(&c), 0, "{verb:?}: the venue holds it, not the core");
        let sent = &c.hot.engine.client.submissions;
        assert_eq!(sent.len(), 1, "{verb:?}: one native order: {sent:?}");
        let r = &sent[0];
        assert_eq!(
            (r.order_type.clone(), r.side, r.qty, r.price, r.trigger_price, r.reduce_only),
            (kind, -1, 2.0, limit, trigger, false),
            "{verb:?}"
        );
        assert_eq!(
            c.mount_of_name(&vike_order_sessions::test_support::name(r.order_client_id)),
            Some(0),
            "{verb:?}: the mount's own"
        );
        assert!(
            heard.iter().all(|e| !e.kind.is_terminal()),
            "{verb:?}: nothing ended it: {heard:?}"
        );
    }
}

/// **A row that does not list the kind REFUSES it by name** (polymarket takes market and limit only): nothing
/// reaches the venue, the order is registered `Rejected` under the mount and the ring says the row's words. The
/// order is an inherent verb's and has no id, so the strategy hears no order event of it (decision 0313). Never a
/// plain stop, never a market.
#[test]
fn on_a_row_that_does_not_list_the_kind_it_is_refused_by_name() {
    for verb in GOOD {
        let (mut c, heard) = run(Venue::Polymarket, None, verb);

        assert!(c.hot.engine.client.submissions.is_empty(), "{verb:?}: nothing reaches the venue");
        assert_eq!(armed(&c), 0, "{verb:?}: and the core holds nothing");
        let (order_client_id, mo) =
            c.hot.engine.registry.iter().next().expect("the refused order is registered");
        assert_eq!(mo.status, OrderStatus::Rejected, "{verb:?}: terminal: {mo:?}");
        assert_eq!(
            c.mount_of_name(&c.name_of_key(order_client_id)),
            Some(0),
            "{verb:?}: the mount's order"
        );
        assert_eq!(trigger_refused(&mut c, &verb.terms().0), 1, "{verb:?}: {:?}", c.hot.recent);
        assert!(
            heard.is_empty(),
            "{verb:?}: an order with no id is heard by no order event: {heard:?}"
        );
    }
}

/// **A stated PAPER engine sends it to the simulator** where the row lists the kind, with nothing to say
/// (the order is not reduce-only, so decision 0201's relaxation is not asked). Where the row does not list
/// the kind the paper engine refuses it too: the kinds are the venue's trading rules, which the simulator
/// models, and 0201 relaxes the reduce-only axis alone.
#[test]
fn a_stated_paper_engine_sends_it_to_the_simulator_where_the_row_lists_the_kind() {
    for verb in GOOD {
        let (c, _) = run(Venue::Deribit, Some(AccountTier::Paper), verb);
        let sent = &c.hot.engine.client.submissions;
        assert_eq!(sent.len(), 1, "{verb:?}: {sent:?}");
        let (kind, limit, trigger) = verb.terms();
        assert_eq!(
            (sent[0].order_type.clone(), sent[0].price, sent[0].trigger_price),
            (kind, limit, trigger)
        );
        let paper = [crate::runtime::NoteCoreOrderId::PaperLiveWouldRefuse.word()];
        let confessed = crate::runtime::test_support::said_notes(&c, &paper);
        assert!(confessed.is_empty(), "{verb:?}: nothing to say: {:?}", c.hot.recent);

        let (mut refused, _) = run(Venue::Polymarket, Some(AccountTier::Paper), verb);
        assert!(refused.hot.engine.client.submissions.is_empty(), "{verb:?}");
        assert_eq!(
            trigger_refused(&mut refused, &verb.terms().0),
            1,
            "{verb:?}: {:?}",
            refused.hot.recent
        );
    }
}

/// **Terms or a lifetime the rules refuse never reach the order path**: a trigger at or below zero, a limit
/// at or below zero on a stop-limit, a price that is no finite number (`order_terms_refusal`); a `gtd` with no
/// expiry or one not after the drain's `now`, an expiry on another lifetime (`lifetime_refusal`). On deribit,
/// so for the terms only the rule can refuse: nothing is sent, registered, armed or minted, and the core records
/// a `Denied` in the rule's own words, under a refusal id routed back to the mount; the order is an inherent verb's
/// and has no id, so the strategy hears none of it (decision 0313).
#[test]
fn terms_the_rule_refuses_are_denied_by_the_drain_before_anything_is_minted() {
    let refused = [
        Verb::StopLimit { trigger: 0.0, limit: LIMIT },
        Verb::StopLimit { trigger: TRIGGER, limit: 0.0 },
        Verb::StopLimit { trigger: TRIGGER, limit: f64::NAN },
        Verb::TakeProfit { trigger: -1.0, limit: None },
        Verb::TakeProfit { trigger: f64::INFINITY, limit: Some(LIMIT) },
        Verb::LimitTimeInForce { price: LIMIT, tif: TimeInForce::Gtd, expiry: None },
        Verb::LimitTimeInForce { price: LIMIT, tif: TimeInForce::Gtd, expiry: Some(0) },
        Verb::LimitTimeInForce { price: LIMIT, tif: TimeInForce::PostOnly, expiry: Some(FAR) },
        Verb::LimitTimeInForce { price: f64::NAN, tif: TimeInForce::Gtc, expiry: None },
    ];
    for verb in refused {
        let (c, heard) = run(Venue::Deribit, None, verb);
        let (kind, price, trigger) = verb.terms();
        let (tif, expiry) = match verb {
            Verb::LimitTimeInForce { tif, expiry, .. } => (tif, expiry),
            _ => (TimeInForce::Gtc, None),
        };
        let rule = vike_model::lifetime_refusal(&kind, tif, expiry, None, c.hot.engine.now_ms)
            .or_else(|| {
                vike_model::order_terms_refusal(&kind, price, trigger, None, None, None, None)
            })
            .unwrap_or_else(|| panic!("{verb:?}: the rules refuse these terms"));
        let words = rule.to_string();

        assert!(c.hot.engine.client.submissions.is_empty(), "{verb:?}: nothing reaches the venue");
        assert!(c.hot.engine.registry.is_empty(), "{verb:?}: nothing was registered");
        assert_eq!(armed(&c), 0, "{verb:?}");
        assert_eq!(
            c.hot.order_client_id_gen.state().1,
            0,
            "{verb:?}: validate-then-mint: no order client id burned"
        );
        assert!(
            heard.is_empty(),
            "{verb:?}: an order with no id is heard by no order event: {heard:?}"
        );
        let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
        let [denied] = listed else { panic!("{verb:?}: one refusal: {listed:?}") };
        assert_eq!(
            vike_execution::testing::said(
                denied.event.error.map(vike_errors::NestedError::written).as_ref(),
                ""
            ),
            words,
            "{verb:?}"
        );
        assert_eq!(
            denied.event.denial,
            Some(vike_model::RefusalOrderDenial::BrokenTerms),
            "{verb:?}"
        );
        // its error rides beside the words and renders back to them (`checked_error()` is `Some` only then)
        let error = rule.checked_error();
        assert!(error.is_some(), "{verb:?}: {words:?} renders back from its error");
        assert_eq!(
            denied.event.error.map(vike_errors::NestedError::written).as_ref(),
            error.as_ref(),
            "{verb:?}"
        );
        let refused = &denied.event.order_client_id;
        assert_eq!(
            c.mount_of_name(&vike_order_sessions::test_support::name(*refused)),
            Some(0),
            "{verb:?}: the mount's"
        );
    }
}

/// A deribit core with a mark of 100 on `X` and one mount running `strategy`, run once (its feed-status call)
/// with every lifecycle event delivered.
fn on_deribit_with_a_mark(strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>) -> Core {
    let mut engine = engine_on(Venue::Deribit, SYM, RecordingClient::<OrderSessions>::default());
    engine.account.set_mark_from(
        vike_model::Venue::Deribit,
        SYM,
        100.0,
        vike_execution::MarkSource::VenueMark,
        0,
    );
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: Some("tr".to_string()),
        underlying_symbol: None,
        venue: vike_model::Venue::Deribit,
        symbol: SYM.into(),
        interval: "1m".into(),
        strategy: strategy.into(),
    };
    let mut c =
        core_of(engine, Vec::new(), CoreConfig { strategy: Some(mount), ..CoreConfig::default() });
    c.hot.engine.collect_applied_fills = true;
    c.drive_strategy_feed_status(vike_model::Venue::Deribit, SYM.into(), FeedStatus::Disconnected);
    c.dispatch_applied_fills();
    c
}

/// Calls each core-book trailing verb with terms the doors refuse (a trail of zero, a negative trail, a
/// negative offset), and records what it hears.
struct BadTrails {
    heard: Heard,
}

impl Strategy<LiveBroker<'_>> for BadTrails {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        broker.submit_trailing(-1, 2.0, 0.0);
        broker.submit_trailing(-1, 2.0, -5.0);
        broker.submit_trailing_limit(-1, 2.0, 5.0, -1.0);
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &OrderEvent) {
        self.heard.lock().unwrap().push(*event);
    }
}

/// **The core-book trailing verbs are judged by the doors' terms rule**: a trail not above zero and a
/// negative offset arm NOTHING, and each is a `Denied` on the operator's list in `order_terms_refusal`'s words;
/// the verbs are inherent and mint no id, so the strategy hears none of them (decision 0313).
#[test]
fn a_trailing_arm_the_terms_rule_refuses_is_denied_and_arms_nothing() {
    let heard: Heard = Arc::new(Mutex::new(Vec::new()));
    let c = on_deribit_with_a_mark(Box::new(BadTrails { heard: Arc::clone(&heard) }));
    assert_eq!(armed(&c), 0, "nothing armed: {:?}", c.hot.recent);
    let rule = |kind, trail, offset| {
        vike_model::order_terms_refusal(&kind, None, None, Some(trail), offset, None, None)
            .expect("refused")
    };
    let rules = [
        rule(OrderType::Trailing, 0.0, None),
        rule(OrderType::Trailing, -5.0, None),
        rule(OrderType::TrailingLimit, 5.0, Some(-1.0)),
    ];
    let want: Vec<String> = rules.iter().map(ToString::to_string).collect();
    let listed = c.cold.denied_orders.as_deref().unwrap_or_default();
    let got: Vec<String> = listed
        .iter()
        .map(|d| {
            vike_execution::testing::said(
                d.event.error.map(vike_errors::NestedError::written).as_ref(),
                "",
            )
        })
        .collect();
    assert_eq!(got, want);
    // each error rides beside its words and renders back to them (`checked_error()` is `Some` only then)
    let errors: Vec<_> =
        listed.iter().map(|d| d.event.error.map(vike_errors::NestedError::written)).collect();
    let rendered: Vec<_> =
        rules.iter().map(|r| Some(r.checked_error().expect("renders back"))).collect();
    assert_eq!(errors, rendered);
    let terms = Some(vike_model::RefusalOrderDenial::BrokenTerms);
    assert!(listed.iter().all(|d| d.event.denial == terms), "{listed:?}");
    let heard = heard.lock().unwrap();
    let denied = heard.iter().filter(|e| matches!(e.kind, OrderEventKind::Denied { .. })).count();
    assert_eq!(denied, 0, "an order with no id is heard by no order event: {heard:?}");
}

/// Calls the two trailing verbs (a SELL of 2 each, trail 5, offset 1) on its first feed-status call.
struct Trails;

impl Strategy<LiveBroker<'_>> for Trails {
    fn on_feed_status(&mut self, broker: &mut LiveBroker, _status: FeedStatus) {
        broker.submit_trailing_limit(-1, 2.0, 5.0, 1.0);
        broker.submit_trailing_reduce(-1, 2.0, 5.0, None, Some(1.0));
    }
}

/// **The trailing verbs.** `submit_trailing_limit` arms a trailing-LIMIT in the core's own book (plain, the
/// mount's); `submit_trailing_reduce` is an ORDER through the row, and deribit's row takes no trailing-limit
/// (`TRIGGER_UNSUPPORTED`) but a reduce-only limit, so the CORE holds it as the mount's. Both trail from
/// the mark (100), nothing is sent or minted at the arm, and both fire LIMITs at 94 (the stop 95 less the
/// offset), never a market: the first closes the long of 2 reduce-only, the second opens the opposite position.
/// The held arm fires on the 94 tick; the plain one keeps the strategy's bar-close law (fired by the bar's close)
/// unless the profile's `guards.conditionals_on_ticks` puts it on ticks too, whatever else the core holds (R16).
#[test]
fn the_trailing_verbs_arm_in_the_core_and_fire_limits() {
    for on_ticks in [false, true] {
        let mut c = on_deribit_with_a_mark(Box::new(Trails));
        c.hot.config.conditionals_on_ticks = on_ticks;
        assert_eq!(armed(&c), 2, "both armed in the core: {:?}", c.hot.recent);
        assert!(c.hot.engine.client.submissions.is_empty() && c.hot.engine.registry.is_empty());
        let mut held: Vec<_> =
            c.cold.emulated.cond_engine.values().map(|a| (a.mount, a.reduce_only)).collect();
        held.sort_unstable();
        assert_eq!(
            held,
            vec![(Some(0), false), (Some(0), true)],
            "the mount's: one plain, one held"
        );

        c.hot.engine.account.positions.insert(
            (
                vike_model::InstrumentKey::new(vike_model::Venue::Deribit, SYM),
                vike_model::events::PositionSide::Both,
            ),
            vike_execution::PositionEntry { size: 2.0, average_price: 100.0, ..Default::default() },
        );
        c.fire_conditionals_at_price("deribit", SYM, 99.0, 1);
        assert!(c.hot.engine.client.submissions.is_empty(), "above the stop: nothing");
        c.fire_conditionals_at_price("deribit", SYM, 94.0, 2);
        let sent = |c: &Core| -> Vec<_> {
            c.hot
                .engine
                .client
                .submissions
                .iter()
                .map(|r| (r.order_type.clone(), r.price, r.side, r.reduce_only))
                .collect()
        };
        if !on_ticks {
            let held_alone = vec![(OrderType::Limit, Some(94.0), -1, true)];
            assert_eq!(
                sent(&c),
                held_alone,
                "the tick fires the held arm alone: {:?}",
                c.hot.recent
            );
            let bar = vike_marketdata::Bar::ohlcv(3, 96.0, 96.0, 94.0, 94.0, 1.0);
            c.fire_conditionals_bar("deribit", SYM, &bar);
        }
        // The held arm fires first and closes the long (reduce-only); its limit is in flight, so the plain arm
        // closes nothing and its whole 2 is the opening order behind it (only one stop closes).
        assert_eq!(
            sent(&c),
            vec![
                (OrderType::Limit, Some(94.0), -1, true),
                (OrderType::Limit, Some(94.0), -1, false)
            ],
            "on ticks {on_ticks}: {:?}",
            c.hot.recent
        );
    }
}

/// A lifetime the rule accepts passes the drain untouched: a `gtd` limit with an expiry after `now` reaches a
/// row that takes `gtd` (polymarket) with its lifetime and its expiry, and nothing is denied.
#[test]
fn a_lifetime_the_rule_accepts_passes_the_drain() {
    let (c, heard) = run(
        Venue::Polymarket,
        None,
        Verb::LimitTimeInForce { price: 0.45, tif: TimeInForce::Gtd, expiry: Some(FAR) },
    );
    let sent = &c.hot.engine.client.submissions;
    assert_eq!(sent.len(), 1, "{sent:?}: {:?}", c.hot.recent);
    assert_eq!(
        (sent[0].order_type.clone(), sent[0].price, sent[0].time_in_force, sent[0].gtd_expiry),
        (OrderType::Limit, Some(0.45), TimeInForce::Gtd, Some(FAR))
    );
    assert!(heard.iter().all(|e| !e.kind.is_terminal()), "{heard:?}");
}

/// THE ORDER'S BIRTH IS THE CORE'S CLOCK, written once per order where it can arrive (T2, the coordinator's ruling
/// of 2026-12-22): a strategy's order carries the stamp its DRAIN wrote at the hook's `now` (no verb lets a strategy
/// write one, and nothing below the drain stamps it again), and an operator's carries the core's `now` at the entry
/// (`CoreThread::enter_operator_order`, `dispatch`'s `Command::Order` arm), whatever its sender wrote: here a SECONDS
/// clock. A Friday 20:00 UTC clock, so neither reads as an unstamped `0`.
#[test]
fn a_strategys_order_carries_its_drains_stamp_and_an_operators_the_entrys() {
    let born = 20_651 * vike_model::MS_PER_DAY + 20 * 3_600_000;
    let verb = Verb::LimitTimeInForce { price: 0.45, tif: TimeInForce::Gtc, expiry: None };
    let (mut c, _) = run_at(Venue::Polymarket, None, verb, Some(born));
    let operator = vike_model::OrderRequest {
        venue: Venue::Polymarket,
        symbol: SYM.into(),
        side: 1,
        qty: 2.0,
        order_type: OrderType::Limit,
        price: Some(0.40),
        timestamp: born / 1_000,
        ..vike_model::OrderRequest::default()
    };
    c.hot.config.clock = Box::new(move || born + 60_000);
    c.dispatch(vike_execution::Ingest::Command(vike_execution::Command::Order(
        vike_model::OrderIntent::Submit(Box::new(operator)),
    )));
    let sent: Vec<_> =
        c.hot.engine.client.submissions.iter().map(|r| (r.side, r.timestamp)).collect();
    assert_eq!(sent, vec![(-1, born), (1, born + 60_000)], "{:?}", c.hot.recent);
}
