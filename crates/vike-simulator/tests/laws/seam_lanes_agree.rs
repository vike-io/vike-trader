//! **A label changes no fill.** Every order placed through `OrderBroker::place` takes the seam's ONE lane
//! (`crates/vike-simulator/src/engine/sim_broker/traits.rs`'s `place_keyed`, decision 0313's В3), whatever its label:
//! one placed with no label (`""`) and one placed under a fresh label give the same fills (under the same ids), the
//! same position and the same equity at every hook, the same order events and the same refusals, on the bar lane and
//! on the tick lane, over a run of many market and limit orders, buys and sells, some limits filling and some left
//! resting. With the maker law off (`StrategyEngineConfig::quotes_maker`, the default) and nothing
//! reduce-only, the run is also the old untagged lane's run (decision 0277's rule 2, retired): these two kinds are
//! all the shipped strategies that place with no label use.
//!
//! This is the guard the order-id work (the owner's ruling of 2026-12-01) keeps on the lane merge: an order is
//! addressed by the id `place` returns, so its label is words for people and may not pick the law it fills by.
//! `order_broker_law` pins each kind's one order against its labelled twin; this pins a whole run, on both lanes.

use vike_marketdata::{Bar, TickQuote};
use vike_model::SymbolId;
use vike_model::{Fill, OrderBroker, OrderEvent, OrderPlacement, OrderStrategyId, Strategy};
use vike_simulator::{
    EquitySampling, FillModelKind, StrategyEngine, StrategyEngineConfig, TickEvent,
};

const SYM: &str = "BTCUSDT";
const BARS: usize = 240;
/// An order pair every this many bars (or quotes, on the tick lane).
const BAR_EVERY: u64 = 3;
const TICKS: usize = 2_001;
const TICK_MS: i64 = 100;
const TICK_EVERY: u64 = 10;

/// PORTABLE: on every `every`-th hook, a market order of 1 and a limit of 1 `offset` away on the passive side (a buy
/// below the price, a sell above), buy and sell in turn; `labelled` places each under a fresh label, else with none
/// (`""`). Records every id its places returned, every fill and every order event, and, at every hook before it
/// places, the position and the equity.
struct Probe {
    labelled: bool,
    every: u64,
    seen: u64,
    side: i32,
    next_label: u64,
    placed: Vec<OrderStrategyId>,
    fills: Vec<Fill>,
    events: Vec<OrderEvent>,
    book: Vec<(f64, f64)>,
}

impl Probe {
    fn new(labelled: bool, every: u64) -> Self {
        Probe {
            labelled,
            every,
            seen: 0,
            side: -1,
            next_label: 0,
            placed: Vec::new(),
            fills: Vec::new(),
            events: Vec::new(),
            book: Vec::new(),
        }
    }

    /// The label of the next order: a fresh one, or none.
    fn label(&mut self) -> String {
        if !self.labelled {
            return String::new();
        }
        self.next_label += 1;
        format!("t{}", self.next_label)
    }

    fn step<B: OrderBroker>(&mut self, b: &mut B, bid: f64, ask: f64, offset: f64) {
        self.book.push((b.position(SymbolId::OWN), b.equity()));
        self.seen += 1;
        if !self.seen.is_multiple_of(self.every) {
            return;
        }
        self.side = -self.side;
        let market = self.label();
        self.placed.push(b.place(
            SymbolId::OWN,
            &market,
            self.side,
            1.0,
            OrderPlacement::Market,
            false,
        ));
        let price = if self.side > 0 { bid - offset } else { ask + offset };
        let limit = self.label();
        let order = OrderPlacement::Limit { price };
        self.placed.push(b.place(SymbolId::OWN, &limit, self.side, 1.0, order, false));
    }
}

impl<B: OrderBroker> Strategy<B> for Probe {
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        self.step(b, bar.close, bar.close, 0.002 * bar.close);
    }
    fn on_tick_quote(&mut self, b: &mut B, q: &TickQuote) {
        self.step(b, q.bid, q.ask, 5.0);
    }
    fn on_fill(&mut self, _b: &mut B, fill: &Fill) {
        self.fills.push(fill.clone());
    }
    fn on_order_event(&mut self, _b: &mut B, event: &OrderEvent) {
        self.events.push(*event);
    }
}

/// What one run left: the strategy's record and the run's refusals.
struct Ran {
    probe: Probe,
    dropped: Vec<String>,
}

fn bar_run(labelled: bool) -> Ran {
    let bars = vike_simulator::test_support::gen_bars(BARS, None);
    let config = StrategyEngineConfig { cash: 100_000.0, ..StrategyEngineConfig::default() };
    let mut engine =
        StrategyEngine::new(vec![(SYM.to_string(), bars)], Probe::new(labelled, BAR_EVERY), config);
    engine.run();
    let dropped = engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    Ran { probe: engine.strategy, dropped }
}

/// One symbol's quotes, a price walking around 30 000 (deterministic: an LCG), a spread of 1.0.
fn tape() -> Vec<TickEvent> {
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut price = 30_000.0;
    (0..TICKS as i64)
        .map(|i| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            price += 0.0005 * price * ((state >> 11) as f64 / (1u64 << 53) as f64 - 0.5);
            let ts = 1_577_836_800_000 + i * TICK_MS;
            vike_simulator::test_support::quote(SYM, ts, price - 0.5, price + 0.5, 1.0, 1.0)
        })
        .collect()
}

/// The simulator's tick lane, as the harness's tick replay configures it.
fn tick_run(labelled: bool) -> Ran {
    let tape = tape();
    let config = StrategyEngineConfig {
        cash: 100_000.0,
        equity_sampling: EquitySampling::Off,
        fill_model: FillModelKind::Tick,
        default_venue: Some(vike_model::Venue::Sim.word().to_string()),
        ..StrategyEngineConfig::default()
    };
    let mut engine = StrategyEngine::new(
        vec![(SYM.to_string(), Vec::new())],
        Probe::new(labelled, TICK_EVERY),
        config,
    );
    engine.run_ticks(&[(SYM.to_string(), &tape[..])]);
    let dropped = engine.core.dropped.iter().map(|d| crate::said(&d.reason)).collect();
    Ran { probe: engine.strategy, dropped }
}

/// Both runs traded (markets and limits filled), the ids ran 1, 2, 3, ... in place order, every fill names one of
/// them, and the two runs agree on every id, every fill, every event, every hook's position and equity, and every
/// refusal.
fn assert_lanes_agree(lane: &str, plain: Ran, labelled: Ran) {
    let markets = plain.probe.placed.len() / 2;
    assert!(markets > 10, "{lane}: the run trades: {markets} pairs placed");
    assert!(
        plain.probe.fills.len() > markets,
        "{lane}: some limits fill too: {} fills of {markets} markets",
        plain.probe.fills.len()
    );
    let in_order: Vec<u64> = (1..=plain.probe.placed.len() as u64).collect();
    let placed: Vec<u64> = plain.probe.placed.iter().map(|id| id.get()).collect();
    assert_eq!(placed, in_order, "{lane}: the n-th order placed is id n");
    assert!(
        plain
            .probe
            .fills
            .iter()
            .all(|f| f.order_strategy_id.is_some_and(|i| plain.probe.placed.contains(&i))),
        "{lane}: every fill names the order it came from"
    );
    assert!(!plain.probe.events.is_empty(), "{lane}: the orders placed with no label are heard");
    assert_eq!(labelled.probe.placed, plain.probe.placed, "{lane}: the same ids");
    assert_eq!(
        labelled.probe.fills, plain.probe.fills,
        "{lane}: the same fills, in the same order"
    );
    assert_eq!(labelled.probe.events, plain.probe.events, "{lane}: the same order events");
    assert_eq!(
        labelled.probe.book, plain.probe.book,
        "{lane}: the same position and equity at every hook"
    );
    assert_eq!(labelled.dropped, plain.dropped, "{lane}: the same refusals");
}

#[test]
fn a_plain_market_and_limit_fill_alike_with_and_without_a_label_on_the_bar_lane() {
    assert_lanes_agree("bar lane", bar_run(false), bar_run(true));
}

#[test]
fn a_plain_market_and_limit_fill_alike_with_and_without_a_label_on_the_tick_lane() {
    assert_lanes_agree("tick lane", tick_run(false), tick_run(true));
}
