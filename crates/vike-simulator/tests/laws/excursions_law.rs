//! A trade's MAE and MFE are the shared excursion law's (`vike_analytics::excursions::mae_mfe`): non-negative fractions
//! of its entry over its bars from entry to exit, the exit bar included, measured after the run
//! (`OrderBrokerSimulator::measure_excursions`). So the forward test's merge of a position's pieces
//! (`vike_analytics::forward_test::round_trips`, which keeps the larger MAE) keeps the MOST adverse piece of a
//! simulator run, where the simulator's old negative MAE made it keep the least adverse.
//!
//! One symbol, no costs. 2 units bought at bar 1's open of 100; 1 sold at bar 2's open, 1 at bar 4's open. The first
//! piece meets bars 1 and 2 (lows 97 and 99, highs 104 and 106); the second also bar 3's fall to 90 and its 108.

use vike_marketdata::Bar;
use vike_model::Strategy;
use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

const SYM: &str = "AAA";
const T0: i64 = 1_700_000_000_000;

fn bar(i: i64, o: f64, h: f64, l: f64, c: f64) -> Bar {
    vike_simulator::test_support::bar(T0 + i * 60_000, o, h, l, c, 0.0)
}

/// Submits each `(step, side, size)` market order on its step, filled at the next bar's open.
struct Orders {
    plan: Vec<(usize, i32, f64)>,
}

impl Strategy<OrderBrokerSimulator> for Orders {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, _bar: &Bar) {
        for &(step, side, size) in &self.plan {
            if step == ctx.index {
                ctx.submit(SYM, side, size, 0.0, true, None);
            }
        }
    }
}

#[test]
fn a_forward_test_merge_keeps_the_most_adverse_piece_of_a_simulator_run() {
    let tape = vec![
        bar(0, 100.0, 100.0, 100.0, 100.0),
        bar(1, 100.0, 104.0, 97.0, 103.0),
        bar(2, 103.0, 106.0, 99.0, 105.0),
        bar(3, 104.0, 108.0, 90.0, 96.0),
        bar(4, 96.0, 97.0, 95.0, 96.0),
    ];
    let plan = Orders { plan: vec![(0, 1, 2.0), (1, -1, 1.0), (3, -1, 1.0)] };
    let params = StrategyEngineConfig { cash: 1_000.0, ..Default::default() };
    let r = StrategyEngine::new(vec![(SYM.to_string(), tape)], plan, params).run();
    let [first, second] = &r.trades[..] else { panic!("two pieces: {:?}", r.trades) };
    assert_eq!((first.entry_timestamp, second.entry_timestamp), (T0 + 60_000, T0 + 60_000));
    // the law's numbers: the piece out at bar 2 met 97 and 106, the piece out at bar 4 also 90 and 108
    assert_eq!((first.mae, first.mfe), (0.03, 0.06), "{first:?}");
    assert_eq!((second.mae, second.mfe), (0.1, 0.08), "{second:?}");
    let [whole] = &vike_analytics::forward_test::round_trips(&r.trades)[..] else {
        panic!("one position")
    };
    assert_eq!(
        (whole.mae, whole.mfe),
        (0.1, 0.08),
        "the most adverse and most favourable piece: {whole:?}"
    );
}

/// Cycles open, flip, close, open, reduce, close: one market order every `every` bars or quotes.
struct Cycle {
    every: usize,
    seen: usize,
    sent: usize,
}

impl Cycle {
    fn step(&mut self, ctx: &mut OrderBrokerSimulator) {
        const ORDERS: [(i32, f64); 6] =
            [(1, 1.0), (-1, 2.0), (1, 1.0), (1, 2.0), (-1, 1.0), (-1, 1.0)];
        self.seen += 1;
        if self.seen.is_multiple_of(self.every) {
            let (side, size) = ORDERS[self.sent % ORDERS.len()];
            self.sent += 1;
            ctx.submit(SYM, side, size, 0.0, true, None);
        }
    }
}

impl Strategy<OrderBrokerSimulator> for Cycle {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, _bar: &Bar) {
        self.step(ctx);
    }
    fn on_tick_quote(&mut self, ctx: &mut OrderBrokerSimulator, _q: &vike_marketdata::TickQuote) {
        self.step(ctx);
    }
}

/// Every trade's `(mae, mfe)` is, bit for bit, `mae_mfe` over the slot's WHOLE series on the trade's side.
fn assert_the_law(lane: &str, trades: &[vike_model::Trade], bars: &[Bar]) {
    assert!(trades.len() >= 6, "{lane}: the cycle traded: {}", trades.len());
    assert!(
        trades.iter().any(|t| t.mae > 0.0) && trades.iter().any(|t| t.mfe > 0.0),
        "{lane}: measured"
    );
    for t in trades {
        let (mae, mfe) =
            vike_analytics::excursions::mae_mfe(t, bars, Some(if t.is_long { 1 } else { -1 }));
        assert_eq!(
            (t.mae.to_bits(), t.mfe.to_bits()),
            (mae.to_bits(), mfe.to_bits()),
            "{lane}: {t:?}"
        );
    }
}

/// The window `measure_excursions` cuts from its hints is the law's own: a real run's excursions are `mae_mfe` over
/// the whole series, on the bar lane and on the tick lane (its bars handed beside its quotes).
#[test]
fn a_runs_excursions_are_the_law_over_the_whole_series() {
    let mid = |i: usize| 100.0 + 5.0 * (i as f64 * 0.37).sin() + 3.0 * (i as f64 * 0.11).sin();
    let tape: Vec<Bar> = (0..120)
        .map(|i| {
            let (o, c) = (mid(i), mid(i + 1));
            bar(i as i64, o, o.max(c) + 0.5, o.min(c) - 0.4, c)
        })
        .collect();
    let cycle = |every| Cycle { every, seen: 0, sent: 0 };
    let params = StrategyEngineConfig { cash: 10_000.0, ..Default::default() };
    let r = StrategyEngine::new(vec![(SYM.to_string(), tape.clone())], cycle(3), params).run();
    assert_the_law("bar lane", &r.trades, &tape);

    // 600 quotes a second apart; a 10-second bar of their mids beside each ten
    let quote = |i: usize| vike_marketdata::TickQuote {
        timestamp: T0 + i as i64 * 1_000,
        local_timestamp: 0,
        bid: mid(i) - 0.5,
        ask: mid(i) + 0.5,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: SYM.into(),
    };
    let ticks: Vec<vike_simulator::TickEvent> =
        (0..600).map(|i| vike_simulator::TickEvent::Quote(quote(i))).collect();
    let seeds: Vec<Bar> = (0..60)
        .map(|k| {
            let mids: Vec<f64> = (10 * k..10 * k + 10).map(mid).collect();
            let (h, l) = mids.iter().fold((f64::MIN, f64::MAX), |(h, l), &m| (h.max(m), l.min(m)));
            vike_simulator::test_support::bar(T0 + k as i64 * 10_000, mids[0], h, l, mids[9], 0.0)
        })
        .collect();
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        fill_model: vike_simulator::FillModelKind::Tick,
        ..Default::default()
    };
    let mut e = StrategyEngine::new(vec![(SYM.to_string(), seeds.clone())], cycle(23), params);
    let r = e.run_ticks(&[(SYM.to_string(), ticks)]);
    assert_the_law("tick lane", &r.trades, &seeds);
}
