//! **The opt-in exchange models on paper equal the simulator's, bit for bit** (owner 2026-12-15, «do 1-4, why not
//! all 1-7»): each builder of `vike_paper::ExecutionClientPaper` against the simulator knob it copies, and each off
//! state against today's book.
//!
//! - **order latency** (`ExecutionClientPaper::with_latency_model` = `StrategyEngineConfig::latency_model`, the
//!   simulator's TICK lane, the only one that arms it): the history stepper's live door (`CoreStepper::send` of each
//!   quote) over a paper book against `StrategyEngine::run_ticks`. A taker's market orders landing `entry()` late, a
//!   taker reading its position through a response leg, and a cancel sent too late to save its limit: the fills each
//!   strategy HEARS are the same on both, and each row is held to differ from the run without the model.
//! - **stale price** (`ExecutionClientPaper::with_price_staleness` = `StrategyEngineConfig::max_price_staleness_ms`,
//!   the bar lane): the SMA strategy over bars every third of which traded nothing.
//! - **maker law** (`ExecutionClientPaper::with_maker_law` = `StrategyEngineConfig::quotes_maker`, the bar lane):
//!   a two-sided quoter under a volume cap its quotes are outside of.
//! - **off**: every builder at its off value is the book of `backtest_equals_paper_core`.

use super::*;

use vike_core::history::CoreStepper;
use vike_execution::{Ingest, QuoteUpdate};
use vike_fills::latency::LatencyModelKind;
use vike_marketdata::{Symbol, TickQuote};
use vike_model::OrderStrategyId;
use vike_simulator::{FillModelKind, TickEvent};

/// The engine's SMA run over `bars` under `params`' models, its fills.
fn sma_engine(bars: &[Bar], params: StrategyEngineConfig) -> Vec<Fill> {
    let params = StrategyEngineConfig {
        cash: 10_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        ..params
    };
    let mut engine =
        StrategyEngine::new(vec![(SYMBOL.to_string(), bars.to_vec())], GateSma::default(), params);
    engine.run();
    engine.strategy.fills.clone()
}

fn paper_book() -> ExecutionClientPaper {
    ExecutionClientPaper::new(VENUE, SYMBOL, SLIPPAGE, MAKER, TAKER)
}

/// Whether two fill streams differ in any fill's time, side, size or price (or in their count).
fn differ(a: &[Fill], b: &[Fill]) -> bool {
    a.len() != b.len()
        || a.iter().zip(b).any(|(x, y)| {
            x.timestamp != y.timestamp || x.side != y.side || x.size != y.size || x.price != y.price
        })
}

// ---- off ----

/// **Every model off is today's book**: the three builders at their off values arm nothing, and the SMA run fills on
/// paper bit for bit as the engine with every knob at its default.
#[test]
fn the_exchange_models_off_fill_as_today() {
    let bars = vike_simulator::test_support::gen_bars(400, None);
    let engine_fills = sma_engine(&bars, StrategyEngineConfig::default());
    assert!(engine_fills.len() > 10, "the row needs real trading: {}", engine_fills.len());
    let client =
        paper_book().with_latency_model(None).with_price_staleness(None).with_maker_law(false);
    let paper = run_paper_client(client, &bars, Box::new(GateSma::default()), engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
}

// ---- stale price ----

/// **A stale price holds a market order the same on paper and in the engine**: every third bar traded nothing (no
/// volume, no quote), so at a bound of 0 an order due to fill on it waits for the next bar that traded, by the one law
/// (`vike_fills::staleness`).
#[test]
fn a_stale_price_waits_the_same_on_paper_and_in_the_engine() {
    const BOUND: i64 = 0;
    let mut bars = vike_simulator::test_support::gen_bars(400, None);
    for bar in bars.iter_mut().skip(1).step_by(3) {
        bar.volume = 0.0;
    }
    let engine_fills = sma_engine(
        &bars,
        StrategyEngineConfig {
            max_price_staleness_ms: Some(BOUND),
            ..StrategyEngineConfig::default()
        },
    );
    assert!(engine_fills.len() > 10, "the row needs real trading: {}", engine_fills.len());
    let unwaited = sma_engine(&bars, StrategyEngineConfig::default());
    assert!(differ(&engine_fills, &unwaited), "the wait held no order, so the row proves nothing");
    let client = paper_book().with_price_staleness(Some(BOUND));
    let paper = run_paper_client(client, &bars, Box::new(GateSma::default()), engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
}

// ---- maker law ----

/// PORTABLE: on every bar it pulls its two quotes and places a bid and an ask of 2 a tenth of a percent either side of
/// the close.
#[derive(Default)]
struct GateQuotes {
    quotes: Vec<OrderStrategyId>,
    fills: Vec<Fill>,
}

impl<B: OrderBroker> Strategy<B> for GateQuotes {
    fn on_bar(&mut self, broker: &mut B, bar: &Bar) {
        let symbol = bar.symbol.map_or(Some(SymbolId::OWN), |s| broker.symbol_id(s));
        let symbol = symbol.expect("the bar's symbol");
        for id in self.quotes.drain(..) {
            broker.cancel(id);
        }
        let away = bar.close * 0.001;
        for (side, price) in [(1, bar.close - away), (-1, bar.close + away)] {
            let id = broker.place(symbol, "", side, 2.0, OrderPlacement::Limit { price }, false);
            self.quotes.push(id);
        }
    }

    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        self.fills.push(fill.clone());
    }
}

/// **The maker law fills a quote the same on paper and in the engine**: whole at the touch, outside a volume cap that
/// cuts every one of them under the ordinary law (a share of 0.12 of the bars' 10 to 15 traded), each alone and in
/// book order.
#[test]
fn the_maker_law_fills_the_same_on_paper_and_in_the_engine() {
    const LIMIT: f64 = 0.12;
    let bars = vike_simulator::test_support::gen_bars(400, None);
    let engine = |quotes_maker: bool| {
        let params = StrategyEngineConfig {
            cash: 10_000.0,
            slippage: SLIPPAGE,
            maker_commission: Some(MAKER),
            taker_commission: Some(TAKER),
            volume_limit: Some(LIMIT),
            quotes_maker,
            ..StrategyEngineConfig::default()
        };
        let mut engine = StrategyEngine::new(
            vec![(SYMBOL.to_string(), bars.clone())],
            GateQuotes::default(),
            params,
        );
        engine.run();
        std::mem::take(&mut engine.strategy.fills)
    };
    let engine_fills = engine(true);
    assert!(engine_fills.len() > 10, "the row needs real trading: {}", engine_fills.len());
    assert!(engine_fills.iter().all(|f| f.size == 2.0 && f.is_maker), "whole, as maker");
    assert!(
        differ(&engine_fills, &engine(false)),
        "the law changed no fill, so the row proves nothing"
    );
    let client = paper_book().with_volume_limit(LIMIT).with_maker_law(true);
    let paper =
        run_paper_client(client, &bars, Box::new(GateQuotes::default()), engine_fills.len());
    assert_fills_identical(&paper, &engine_fills);
}

// ---- order latency (the tick lane) ----

/// 2020-01-01T00:00Z, the first quote's time.
const START: i64 = 1_577_836_800_000;
/// The spacing between two quotes.
const TICK_MS: i64 = 100;
const MS: i64 = 1_000_000;

/// `n` quotes of [`SYMBOL`], one every [`TICK_MS`], about 30 000 with a spread of 1.
fn tick_quotes(n: usize) -> Vec<TickQuote> {
    let (mut state, mut price) = (0x2545_f491_4f6c_dd1d_u64, 30_000.0);
    (0..n as i64)
        .map(|i| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let noise = (state >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
            price += 0.001 * (30_000.0 - price) + 0.0005 * price * noise;
            TickQuote {
                timestamp: START + i * TICK_MS,
                local_timestamp: 0,
                bid: price - 0.5,
                ask: price + 0.5,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: Symbol::from(SYMBOL),
            }
        })
        .collect()
}

/// The fills a strategy HEARD (`on_fill`), in the order it heard them.
type Heard = Arc<Mutex<Vec<Fill>>>;

/// The simulator's tick lane over `quotes` under `model`: what `strategy` heard.
fn tick_engine<S: Strategy<vike_simulator::OrderBrokerSimulator>>(
    quotes: &[TickQuote],
    model: Option<LatencyModelKind>,
    strategy: S,
    heard: &Heard,
) -> Vec<Fill> {
    let config = StrategyEngineConfig {
        cash: 100_000.0,
        slippage: SLIPPAGE,
        maker_commission: Some(MAKER),
        taker_commission: Some(TAKER),
        fill_model: FillModelKind::Tick,
        latency_model: model,
        ..StrategyEngineConfig::default()
    };
    let tape: Vec<TickEvent> = quotes.iter().cloned().map(TickEvent::Quote).collect();
    StrategyEngine::new(vec![(SYMBOL.to_string(), Vec::new())], strategy, config)
        .run_ticks(&[(SYMBOL.to_string(), &tape[..])]);
    heard.lock().unwrap().clone()
}

/// The live core on a paper book under `model`, each quote through the live door and a drain-loop boundary after it
/// (and any deadline before the next): what `strategy` heard.
fn tick_paper(
    quotes: &[TickQuote],
    model: Option<LatencyModelKind>,
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    heard: &Heard,
) -> Vec<Fill> {
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        paper_book().with_latency_model(model),
        VENUE,
        SYMBOL,
    );
    // a quote is a paper book's clock only on an engine STATED paper
    engine.set_tier(vike_model::AccountTier::Paper);
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYMBOL.to_string(),
        interval: "1h".to_string(),
        strategy: strategy.into(),
    };
    let config =
        CoreConfig { seed_cash: 100_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let mut core = CoreStepper::new(engine, Vec::new(), config, quotes[0].timestamp);
    for (i, q) in quotes.iter().enumerate() {
        core.at(q.timestamp);
        core.send(Ingest::Quote(QuoteUpdate {
            venue: VENUE,
            symbol: SYMBOL.into(),
            quote: q.clone(),
            lane: vike_execution::TickLaneNo::NONE,
        }));
        core.boundary();
        let next = quotes.get(i + 1).map_or(i64::MAX, |n| n.timestamp);
        while let Some(due) = core.next_deadline().filter(|&due| due < next) {
            core.at(due);
            core.boundary();
        }
    }
    assert_eq!(core.fault(), None, "the stepped core faulted");
    drop(core.finish());
    heard.lock().unwrap().clone()
}

/// PORTABLE: a market order of 1 on every `every`-th quote, buy and sell in turn (none in the last fifty quotes, so
/// every order lands and is heard before the tape ends).
struct TickTaker {
    every: usize,
    n: usize,
    last: usize,
    side: i32,
    heard: Heard,
}

impl<B: OrderBroker> Strategy<B> for TickTaker {
    fn on_tick_quote(&mut self, broker: &mut B, _quote: &TickQuote) {
        self.n += 1;
        if !self.n.is_multiple_of(self.every) || self.n > self.last {
            return;
        }
        self.side = -self.side;
        broker.place(SymbolId::OWN, "", self.side, 1.0, OrderPlacement::Market, false);
    }

    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        self.heard.lock().unwrap().push(fill.clone());
    }
}

/// PORTABLE: on every third quote, a market order to a target of +1 or -1 (turning every thirty quotes) from the
/// position it READS, so a fill it has not heard yet makes it order again.
struct TickTarget {
    n: usize,
    last: usize,
    heard: Heard,
}

impl<B: OrderBroker> Strategy<B> for TickTarget {
    fn on_tick_quote(&mut self, broker: &mut B, _quote: &TickQuote) {
        self.n += 1;
        if !self.n.is_multiple_of(3) || self.n > self.last {
            return;
        }
        let target = if (self.n / 30).is_multiple_of(2) { 1.0 } else { -1.0 };
        let delta = target - broker.position(SymbolId::OWN);
        if delta.abs() > 1e-12 {
            let side = if delta > 0.0 { 1 } else { -1 };
            broker.place(SymbolId::OWN, "", side, delta.abs(), OrderPlacement::Market, false);
        }
    }

    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        self.heard.lock().unwrap().push(fill.clone());
    }
}

/// **An order sent on a quote lands `entry()` later on paper as in the engine**: market orders every tenth quote
/// under an entry of 250 ms (they land on the third quote after) fill at the same quote, price and fee on both, where
/// the run without the model fills them sooner.
#[test]
fn the_entry_leg_lands_the_same_on_paper_and_in_the_engine() {
    let quotes = tick_quotes(600);
    let model = || Some(LatencyModelKind::constant(250 * MS, 0));
    let taker = |heard: &Heard| TickTaker {
        every: 10,
        n: 0,
        last: 550,
        side: -1,
        heard: Arc::clone(heard),
    };
    let heard = Heard::default();
    let engine_fills = tick_engine(&quotes, model(), taker(&heard), &heard);
    assert_eq!(engine_fills.len(), 55, "every order fills");
    let prompt = Heard::default();
    assert!(
        differ(&engine_fills, &tick_engine(&quotes, None, taker(&prompt), &prompt)),
        "the gate moved no fill"
    );
    let live = Heard::default();
    let paper = tick_paper(&quotes, model(), Box::new(taker(&live)), &live);
    assert_fills_identical(&paper, &engine_fills);
}

/// **A fill is heard `response()` after it filled on paper as in the engine**: a strategy that orders toward a target
/// from the position it reads, under an entry of 100 ms and a response of 250 ms, orders again while its fill is
/// unheard, the same orders on both.
#[test]
fn the_response_leg_is_heard_the_same_on_paper_and_in_the_engine() {
    let quotes = tick_quotes(600);
    let model = || Some(LatencyModelKind::constant(100 * MS, 250 * MS));
    let target = |heard: &Heard| TickTarget { n: 0, last: 550, heard: Arc::clone(heard) };
    let heard = Heard::default();
    let engine_fills = tick_engine(&quotes, model(), target(&heard), &heard);
    assert!(engine_fills.len() > 10, "the row needs real trading: {}", engine_fills.len());
    let prompt = Heard::default();
    let unlagged = tick_engine(&quotes, None, target(&prompt), &prompt);
    assert!(engine_fills.len() > unlagged.len(), "an unheard fill made it order again");
    let live = Heard::default();
    let paper = tick_paper(&quotes, model(), Box::new(target(&live)), &live);
    assert_fills_identical(&paper, &engine_fills);
}

/// PORTABLE: a buy limit of 1 at 29 990 on the second quote, cancelled on the third.
struct TickReflex {
    n: usize,
    id: Option<OrderStrategyId>,
    heard: Heard,
}

impl<B: OrderBroker> Strategy<B> for TickReflex {
    fn on_tick_quote(&mut self, broker: &mut B, _quote: &TickQuote) {
        self.n += 1;
        match self.n {
            2 => {
                let limit = OrderPlacement::Limit { price: 29_990.0 };
                self.id = Some(broker.place(SymbolId::OWN, "", 1, 1.0, limit, false));
            }
            3 => {
                if let Some(id) = self.id.take() {
                    broker.cancel(id);
                }
            }
            _ => {}
        }
    }

    fn on_fill(&mut self, _broker: &mut B, fill: &Fill) {
        self.heard.lock().unwrap().push(fill.clone());
    }
}

/// **A cancel sent too late cannot save its order, on paper as in the engine**: the limit sent on the second quote
/// lands at 250 ms, its cancel sent on the third lands at 350, and the ask falls through the limit on the fourth: it
/// fills on both; with no model the cancel wins and nothing fills.
#[test]
fn a_too_late_cancel_is_too_late_on_paper_and_in_the_engine() {
    let quote = |i: i64, ask: f64| TickQuote {
        timestamp: START + i * TICK_MS,
        local_timestamp: 0,
        bid: ask - 1.0,
        ask,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: Symbol::from(SYMBOL),
    };
    let quotes = [
        quote(0, 30_000.0),
        quote(1, 30_000.0),
        quote(2, 30_000.0),
        quote(3, 29_980.0),
        quote(4, 29_980.0),
    ];
    let model = || Some(LatencyModelKind::constant(150 * MS, 0));
    let reflex = |heard: &Heard| TickReflex { n: 0, id: None, heard: Arc::clone(heard) };
    let heard = Heard::default();
    let engine_fills = tick_engine(&quotes, model(), reflex(&heard), &heard);
    assert_eq!(engine_fills.len(), 1, "the cancel came too late");
    let prompt = Heard::default();
    assert!(
        tick_engine(&quotes, None, reflex(&prompt), &prompt).is_empty(),
        "with no model the cancel wins"
    );
    let live = Heard::default();
    let paper = tick_paper(&quotes, model(), Box::new(reflex(&live)), &live);
    assert_fills_identical(&paper, &engine_fills);
}
