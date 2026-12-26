//! **The mount leverage cap by the live core's law**, figure for figure (decision 0300's amendment of 2026-12-21):
//! each verb judged beside the mount's resting orders (`vike_risk::MountLeverageRow::resting`'s doc), a modify as
//! its whole order, and a hook's verbs in the live drain's order (the module doc of
//! `crates/vike-simulator/src/engine/sim_broker/mount_leverage.rs`). Every case is a cap of 2 on 10 000 at a price
//! near 100 (20 000): a resting limit topped up by modify to the cap and past it; an exit grown in steps past the
//! mount's row; two orders of one hook, each under the cap, together over it (and the same two split over two mounts,
//! where a sibling's order is not the mount's); the live core's
//! `an_oco_entry_pair_after_a_market_order_of_one_callback_is_refused` on one symbol, and with a dead id between; a
//! mass cancel still in flight; an emulated parent's slice, its remainder, and the parent under a mass cancel in
//! flight; and two orders released at one moment.

use vike_marketdata::Bar;
use vike_model::{
    ContingencyType, OrderBroker, OrderEvent, OrderEventKind, OrderListLeg, OrderPlacement,
    OrderRelease, OrderStrategyId, Strategy, SymbolId, TimeInForce,
};
use vike_simulator::test_support::{bar, flat_minute_bars};
use vike_simulator::{
    OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig, StrategyEngineMount,
};

#[derive(Clone, Copy)]
enum Verb {
    /// `(side, qty, order)` on the mount's own symbol, not reduce-only.
    Place(i32, f64, OrderPlacement),
    /// The k-th id this script was handed, to a new size.
    Modify(usize, f64),
    /// An OCO pair of limits `(side, qty, (first, other))`.
    Oco(i32, f64, (f64, f64)),
    /// A market `(side, qty)` on `A` held for its release at `at` ms.
    Release(i32, f64, i64),
    /// Every order resting on `A` pulled (`OrderBrokerSimulator::cancel_all`).
    CancelAll,
    /// A cancel of an id that names no order ([`dead`]).
    CancelDead,
    /// A modify to 5 of an id that names no order ([`dead`]).
    ModifyDead,
}

/// An id no order of these runs is placed under (the scripts mint a handful).
fn dead() -> OrderStrategyId {
    OrderStrategyId::new(1_000).expect("not 0")
}

/// A GTC limit leg OCO-linked to leg `other`.
fn oco_leg(side: i32, qty: f64, price: f64, other: usize) -> OrderListLeg {
    let (order_type, price, trigger_price, trail) = OrderPlacement::Limit { price }.request_terms();
    OrderListLeg {
        side,
        qty,
        order_type,
        price,
        trigger_price,
        trail,
        reduce_only: false,
        time_in_force: TimeInForce::Gtc,
        parent: None,
        contingency: Some(ContingencyType::Oco),
        linked: vec![other],
        order_client_id: None,
    }
}

/// A strategy acting its `script` (`(bar index, verb)`, in order within a bar), keeping every id it was handed and
/// every id it heard `Denied` or `ModifyDenied`, in the order heard.
#[derive(Default)]
struct Script {
    script: Vec<(usize, Verb)>,
    ids: Vec<OrderStrategyId>,
    denied: Vec<OrderStrategyId>,
}

fn script(script: Vec<(usize, Verb)>) -> Script {
    Script { script, ..Script::default() }
}

impl Strategy<OrderBrokerSimulator> for Script {
    fn on_bar(&mut self, b: &mut OrderBrokerSimulator, _bar: &Bar) {
        let due: Vec<Verb> =
            self.script.iter().filter(|(at, _)| *at == b.index).map(|&(_, v)| v).collect();
        for verb in due {
            match verb {
                Verb::Place(side, qty, order) => {
                    let id = OrderBroker::place(b, SymbolId::OWN, "", side, qty, order, false);
                    self.ids.push(id);
                }
                Verb::Modify(k, qty) => OrderBroker::modify(b, self.ids[k], Some(qty), None, None),
                Verb::Oco(side, qty, (first, other)) => {
                    let legs = vec![
                        (String::new(), oco_leg(side, qty, first, 1)),
                        (String::new(), oco_leg(side, qty, other, 0)),
                    ];
                    self.ids.extend(OrderBroker::place_group(b, SymbolId::OWN, legs));
                }
                Verb::Release(side, qty, at) => {
                    b.submit_market_at("A", side, qty, OrderRelease { at, price: None });
                }
                Verb::CancelAll => b.cancel_all("A"),
                Verb::CancelDead => OrderBroker::cancel(b, dead()),
                Verb::ModifyDead => OrderBroker::modify(b, dead(), Some(5.0), None, None),
            }
        }
    }

    fn on_order_event(&mut self, _b: &mut OrderBrokerSimulator, event: &OrderEvent) {
        let denied = matches!(
            event.kind,
            OrderEventKind::Denied { .. } | OrderEventKind::ModifyDenied { .. }
        );
        if let (Some(id), true) = (event.order_strategy_id, denied) {
            self.denied.push(id);
        }
    }
}

/// Bars on `A`, one a minute from minute 1, each `(open, high, low, close)`, volume 1 000.
fn path(ohlc: &[(f64, f64, f64, f64)]) -> Vec<(String, Vec<Bar>)> {
    let bars = ohlc
        .iter()
        .enumerate()
        .map(|(i, &(o, h, l, c))| bar(60_000 * (i as i64 + 1), o, h, l, c, 1_000.0))
        .collect();
    vec![("A".to_string(), bars)]
}

/// `n` flat bars at `px`.
fn at(px: f64, n: usize) -> Vec<(f64, f64, f64, f64)> {
    vec![(px, px, px, px); n]
}

fn flat(n: usize) -> Vec<(String, Vec<Bar>)> {
    vec![("A".to_string(), flat_minute_bars(n, 100.0, 1_000.0))]
}

fn capped_config() -> StrategyEngineConfig {
    StrategyEngineConfig { cash: 10_000.0, max_mount_leverage: Some(2.0), ..Default::default() }
}

/// What a run ends with: the position on `A`, the sizes resting there, the cap's refusals and the final equity.
struct Ended {
    position: f64,
    resting: Vec<f64>,
    capped: usize,
    equity: f64,
}

fn ended<S: Strategy<OrderBrokerSimulator>>(engine: &mut StrategyEngine<S>) -> Ended {
    let record = engine.run();
    let core = &engine.core;
    let refusal = vike_model::RefusalOrderDenialId::OverMountLeverage.template();
    let capped =
        core.dropped.iter().filter(|d| crate::said(&d.reason).starts_with(refusal)).count();
    Ended {
        position: core.position_of("A").size,
        resting: core.pending_of("A").iter().map(|o| o.size).collect(),
        capped,
        equity: record.final_equity,
    }
}

fn plain(
    series: Vec<(String, Vec<Bar>)>,
    config: StrategyEngineConfig,
    verbs: Vec<(usize, Verb)>,
) -> (Ended, StrategyEngine<Script>) {
    let mut engine = StrategyEngine::new(series, script(verbs), config);
    (ended(&mut engine), engine)
}

/// A resting limit buy of 100 at 99 topped up 50 a step: 150 and 200 (20 000, at the cap) go, 250 and 300 are refused
/// as the whole order they would rest, so 200 fills at 99 and ends 1 400 up at 106. Judged on its growth beside the
/// uncounted rest, every top-up went and 300 filled.
#[test]
fn a_top_up_by_modify_stops_at_the_cap() {
    let mut bars = at(100.0, 7);
    bars.push((100.0, 100.0, 98.0, 99.0));
    bars.extend((1..=6).map(|k| at(100.0 + f64::from(k), 1)[0]));
    let verbs = vec![
        (1, Verb::Place(1, 100.0, OrderPlacement::Limit { price: 99.0 })),
        (2, Verb::Modify(0, 150.0)),
        (3, Verb::Modify(0, 200.0)),
        (4, Verb::Modify(0, 250.0)),
        (5, Verb::Modify(0, 300.0)),
    ];
    let (end, _) = plain(path(&bars), capped_config(), verbs);
    assert_eq!((end.position, end.capped), (200.0, 2));
    assert!((end.equity - 11_400.0).abs() < 1e-6, "{}", end.equity);
}

/// Long 150, a plain sell limit of 100 at 110 grown in steps: 250 goes (100 short past the row), 400 and 550 are
/// refused (250 and 400 short), so 250 fills at 110 and the run ends 100 short, 12 500. Judged on its growth, the
/// exit reached 400 short.
#[test]
fn an_exit_grown_in_steps_stops_at_the_cap() {
    let mut bars = at(100.0, 8);
    bars.push((100.0, 111.0, 100.0, 110.0));
    bars.extend(at(100.0, 5));
    let verbs = vec![
        (1, Verb::Place(1, 150.0, OrderPlacement::Market)),
        (3, Verb::Place(-1, 100.0, OrderPlacement::Limit { price: 110.0 })),
        (4, Verb::Modify(1, 250.0)),
        (5, Verb::Modify(1, 400.0)),
        (6, Verb::Modify(1, 550.0)),
    ];
    let (end, _) = plain(path(&bars), capped_config(), verbs);
    assert_eq!((end.position, end.capped), (-100.0, 2));
    assert!((end.equity - 12_500.0).abs() < 1e-6, "{}", end.equity);
}

/// One hook places a limit buy of 120 at 99 and a stop buy of 120 at 101, each about 12 000, together 24 240: the
/// limit rests, the stop is refused beside it, so 120 fills at 99. Over two mounts, the first capped, each its own
/// order, a sibling's order is not the mount's: both go.
#[test]
fn two_orders_of_one_hook_are_summed_and_a_siblings_are_not() {
    let mut bars = at(100.0, 4);
    bars.push((100.0, 102.0, 100.0, 102.0));
    bars.push((102.0, 102.0, 98.0, 99.0));
    bars.extend(at(100.0, 4));
    let limit = (1, Verb::Place(1, 120.0, OrderPlacement::Limit { price: 99.0 }));
    let stop = (1, Verb::Place(1, 120.0, OrderPlacement::Stop { trigger: 101.0 }));
    let (end, _) = plain(path(&bars), capped_config(), vec![limit, stop]);
    assert_eq!((end.position, end.capped), (120.0, 1));
    assert!((end.equity - 10_120.0).abs() < 1e-6, "{}", end.equity);

    let budget = vike_model::MountBudget {
        max_loss: None,
        max_notional: None,
        loss_action: vike_model::MountLossAction::default(),
        max_leverage: Some(2.0),
    };
    let mount = |verbs, budget| StrategyEngineMount {
        strategy: Box::new(script(verbs)),
        symbols: vec!["A".to_string()],
        budget,
    };
    let mounts = vec![mount(vec![limit], Some(budget)), mount(vec![stop], None)];
    let config = StrategyEngineConfig { cash: 10_000.0, ..Default::default() };
    let mut engine = StrategyEngine::new_mounted(path(&bars), mounts, config);
    engine.run();
    let reports = engine.mount_reports();
    let rows: Vec<f64> = reports.iter().map(|r| r.rows[0].1.size).collect();
    let refusals: Vec<usize> = reports.iter().map(|r| r.leverage_refusals).collect();
    assert_eq!((rows, refusals), (vec![120.0, 120.0], vec![0, 0]));
}

/// The live core's `an_oco_entry_pair_after_a_market_order_of_one_callback_is_refused` on one symbol: long 170, one
/// hook sends an OCO entry pair of 30 (limits at 60 and 55) and THEN a market buy of 30. The live drain judges the
/// market buy first (20 000, at the cap: it fills) and the pair after it (23 000: refused, each leg hearing it); in
/// the order placed, the pair rested and the market buy was refused.
#[test]
fn an_oco_pair_after_a_market_order_of_one_hook_is_refused() {
    let verbs = vec![
        (1, Verb::Place(1, 170.0, OrderPlacement::Market)),
        (3, Verb::Oco(1, 30.0, (60.0, 55.0))),
        (3, Verb::Place(1, 30.0, OrderPlacement::Market)),
    ];
    let (end, engine) = plain(flat(6), capped_config(), verbs);
    assert_eq!(end.position, 200.0, "the market buy filled");
    assert!(end.resting.is_empty(), "the pair rests nowhere: {:?}", end.resting);
    assert_eq!(end.capped, 1, "the pair was refused by the cap, as one list");
    let s = &engine.strategy;
    assert_eq!(s.denied, s.ids[1..3], "each leg heard its refusal, the market buy none");
}

/// A cancel or a modify of an id naming no order, between the pair and the market buy of the case above, sends
/// nothing waiting early (sent then, the pair read 20 000 and rested, and the market buy was refused beside it); the
/// dead modify is denied after the pair, as live's drain sends its modifies after its lists.
#[test]
fn a_dead_id_sends_nothing_waiting() {
    for dead_verb in [Verb::CancelDead, Verb::ModifyDead] {
        let verbs = vec![
            (1, Verb::Place(1, 170.0, OrderPlacement::Market)),
            (3, Verb::Oco(1, 30.0, (60.0, 55.0))),
            (3, dead_verb),
            (3, Verb::Place(1, 30.0, OrderPlacement::Market)),
        ];
        let (end, engine) = plain(flat(6), capped_config(), verbs);
        assert_eq!((end.position, end.capped), (200.0, 1));
        let s = &engine.strategy;
        let mut heard = s.ids[1..3].to_vec();
        if matches!(dead_verb, Verb::ModifyDead) {
            heard.push(dead());
        }
        assert_eq!(s.denied, heard);
    }
}

/// A mass cancel still in flight under the latency model takes its orders out of the set, as live counts a mass cancel
/// done first: a resting limit buy of 150 at 90, then one hook's `cancel_all` and a market buy of 100 (10 000 alone;
/// beside the limit it read 25 000 and was refused).
#[test]
fn a_mass_cancel_in_flight_frees_its_orders() {
    let verbs = vec![
        (1, Verb::Place(1, 150.0, OrderPlacement::Limit { price: 90.0 })),
        (3, Verb::CancelAll),
        (3, Verb::Place(1, 100.0, OrderPlacement::Market)),
    ];
    let latency = vike_fills::latency::LatencyModelKind::constant(1_000_000, 0);
    let config = StrategyEngineConfig { latency_model: Some(latency), ..capped_config() };
    let (end, _) = plain(flat(8), config, verbs);
    assert_eq!((end.position, end.capped, end.resting), (100.0, 0, vec![]));
}

/// An emulated parent's law places its slices unjudged, as the live core lowers them: long 140 at 100, an iceberg buy
/// of 60 showing 50 at 100 goes (20 000, at the cap); the price falls to 90 (the cap 17 200) before its first slice,
/// which the cap refused before (17 600), and both slices fill.
#[test]
fn an_emulated_parents_slices_are_not_judged() {
    let mut bars = at(100.0, 2);
    bars.extend(at(90.0, 6));
    let verbs = vec![
        (0, Verb::Place(1, 140.0, OrderPlacement::Market)),
        (1, Verb::Place(1, 60.0, OrderPlacement::Iceberg { price: 100.0, display: 50.0 })),
    ];
    let config =
        StrategyEngineConfig { default_venue: Some("bybit".to_string()), ..capped_config() };
    let (end, _) = plain(path(&bars), config, verbs);
    assert_eq!((end.position, end.capped), (200.0, 0));
}

/// An emulated parent's REMAINDER rests and counts beside its slice, as the live core counts the parent whole: an
/// iceberg buy of 150 showing 50 at 90 (15 000 at the mark 100) rests, then a market buy of 60 reads 21 000 and is
/// refused. With only the slice counted, it read 11 000 and filled.
#[test]
fn an_emulated_parents_remainder_is_counted() {
    let verbs = vec![
        (1, Verb::Place(1, 150.0, OrderPlacement::Iceberg { price: 90.0, display: 50.0 })),
        (3, Verb::Place(1, 60.0, OrderPlacement::Market)),
    ];
    let config =
        StrategyEngineConfig { default_venue: Some("bybit".to_string()), ..capped_config() };
    let (end, _) = plain(flat(6), config, verbs);
    assert_eq!((end.position, end.capped, end.resting), (0.0, 1, vec![50.0]));
}

/// A mass cancel in flight spares an emulated parent's live child (a quote of its law, as `cancel_all` spares it), so
/// the parent still counts once and whole: the child in the set and off the remainder, the core's
/// `mount_resting_orders` figure for a live child. The iceberg above, then one hook's `cancel_all`: a market buy of 50
/// reads 20 000 (at the cap) and fills, one of 1 more reads 20 100 and is refused. NOT the core's verdict for a mass
/// cancel: its `lower_mass_cancel` clears the parent, so both buys pass there (`emulated_unsent`'s `shortcut:`).
#[test]
fn a_mass_cancel_in_flight_counts_an_emulated_parent_once() {
    let verbs = vec![
        (1, Verb::Place(1, 150.0, OrderPlacement::Iceberg { price: 90.0, display: 50.0 })),
        (3, Verb::CancelAll),
        (3, Verb::Place(1, 50.0, OrderPlacement::Market)),
        (3, Verb::Place(1, 1.0, OrderPlacement::Market)),
    ];
    let config = StrategyEngineConfig {
        default_venue: Some("bybit".to_string()),
        latency_model: Some(vike_fills::latency::LatencyModelKind::constant(1_000_000, 0)),
        ..capped_config()
    };
    let (end, _) = plain(flat(8), config, verbs);
    assert_eq!((end.position, end.capped), (50.0, 1));
}

/// Two orders released at one moment are judged one by one, the other still held and counted, as live's held releases
/// are: of a buy of 120 and one of 100 (each under the cap, together 22 000) the first is refused beside the second,
/// the second then goes. Each judged alone, 120 went and 100 was refused.
#[test]
fn orders_released_at_one_moment_count_each_other() {
    let verbs =
        vec![(1, Verb::Release(1, 120.0, 60_000 * 5)), (1, Verb::Release(1, 100.0, 60_000 * 5))];
    let (end, _) = plain(flat(8), capped_config(), verbs);
    assert_eq!((end.position, end.capped), (100.0, 1));
}
