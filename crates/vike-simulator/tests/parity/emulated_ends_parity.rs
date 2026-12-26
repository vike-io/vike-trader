//! **An emulated parent ends alike on both engines** (decision 0275, SPEC_NO_TEXT §2): the live core is the
//! reference (`crates/vike-core/src/runtime/cold/emulated.rs`'s `end_emulated`), and the simulator's half
//! (`crates/vike-simulator/src/engine/sim_broker/emulated.rs`) tells the strategy the same end under the same id: its
//! owner's cancel `Canceled` by its user, its law's end `Filled` when done. One portable strategy sends a pegged buy
//! (a chase, emulated on both: the run's venue holds no pegged order) on the tick lane, the simulator's tick law
//! against the history stepper's live door over a paper book (`CoreStepper`). The ENDS are compared: the core also
//! hears the parent's `Accepted`, which the simulator does not produce.

use std::sync::{Arc, Mutex};

use vike_core::history::CoreStepper;
use vike_core::{CoreConfig, LiveBroker, Mount};
use vike_execution::{Account, BalanceMode, Engine, Ingest, QuoteUpdate};
use vike_marketdata::{Symbol, TickQuote};
use vike_model::events::CancelCause;
use vike_model::{
    OrderBroker, OrderEvent, OrderEventKind, OrderPeg, OrderPegAnchor, OrderPlacement,
    OrderStrategyId, RiskLimits, Strategy, SymbolId, Venue,
};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_simulator::{
    EquitySampling, FillModelKind, StrategyEngine, StrategyEngineConfig, TickEvent,
};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
const TICK_MS: i64 = 100;

/// The ends a strategy heard, in order, each under its id.
type Ends = Arc<Mutex<Vec<(Option<OrderStrategyId>, OrderEventKind)>>>;

/// PORTABLE: both engines mount this very code. A pegged buy of 1 at its own best price on the first quote, its
/// owner's cancel on quote `cancel_on` (none: never).
struct Pegs {
    cancel_on: Option<usize>,
    quotes: usize,
    sent: Option<OrderStrategyId>,
    ends: Ends,
}

impl<B: OrderBroker> Strategy<B> for Pegs {
    fn on_tick_quote(&mut self, b: &mut B, _quote: &TickQuote) {
        self.quotes += 1;
        if self.quotes == 1 {
            let peg = OrderPeg { anchor: OrderPegAnchor::Best, offset: 0.0 };
            let order = OrderPlacement::Pegged { peg };
            self.sent = Some(b.place(SymbolId::OWN, "", 1, 1.0, order, false));
        }
        if Some(self.quotes) == self.cancel_on {
            b.cancel(self.sent.expect("sent on the first quote"));
        }
    }
    fn on_order_event(&mut self, _b: &mut B, event: &OrderEvent) {
        if event.kind.is_terminal() {
            self.ends.lock().unwrap().push((event.order_strategy_id, event.kind));
        }
    }
}

/// `(bid, ask)` per quote, one every [`TICK_MS`], a size of 1.0 a side.
fn quotes(touches: &[(f64, f64)]) -> Vec<TickQuote> {
    let quote = |(i, &(bid, ask)): (usize, &(f64, f64))| TickQuote {
        timestamp: 1_577_836_800_000 + i as i64 * TICK_MS,
        local_timestamp: 0,
        bid,
        ask,
        bid_size: 1.0,
        ask_size: 1.0,
        symbol: Symbol::from(SYMBOL),
    };
    touches.iter().enumerate().map(quote).collect()
}

fn pegs(cancel_on: Option<usize>, ends: &Ends) -> Pegs {
    Pegs { cancel_on, quotes: 0, sent: None, ends: Arc::clone(ends) }
}

/// The simulator's tick lane.
fn on_the_simulator(
    quotes: &[TickQuote],
    cancel_on: Option<usize>,
) -> Vec<(Option<OrderStrategyId>, OrderEventKind)> {
    let ends = Ends::default();
    let config = StrategyEngineConfig {
        cash: 100_000.0,
        equity_sampling: EquitySampling::Off,
        fill_model: FillModelKind::Tick,
        default_venue: Some(VENUE.word().to_string()),
        ..StrategyEngineConfig::default()
    };
    let tape: Vec<TickEvent> = quotes.iter().cloned().map(TickEvent::Quote).collect();
    let mut engine =
        StrategyEngine::new(vec![(SYMBOL.to_string(), Vec::new())], pegs(cancel_on, &ends), config);
    engine.run_ticks(&[(SYMBOL.to_string(), &tape[..])]);
    drop(engine);
    ends.lock().unwrap().clone()
}

/// The live core, each quote through the live door, over a paper book.
fn on_the_core(
    quotes: &[TickQuote],
    cancel_on: Option<usize>,
) -> Vec<(Option<OrderStrategyId>, OrderEventKind)> {
    let ends = Ends::default();
    let mut engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0),
        VENUE,
        SYMBOL,
    );
    // a quote is a paper book's clock only on an engine stated paper
    engine.set_tier(vike_model::AccountTier::Paper);
    let strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send> =
        Box::new(pegs(cancel_on, &ends));
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYMBOL.to_string(),
        interval: "1m".to_string(),
        strategy: strategy.into(),
    };
    let config =
        CoreConfig { seed_cash: 100_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let mut core = CoreStepper::new(engine, Vec::new(), config, quotes[0].timestamp);
    for q in quotes {
        core.at(q.timestamp);
        core.send(Ingest::Quote(QuoteUpdate {
            venue: VENUE,
            symbol: SYMBOL.into(),
            quote: q.clone(),
            lane: vike_execution::TickLaneNo::NONE,
        }));
        core.boundary();
    }
    assert_eq!(core.fault(), None);
    drop(core.finish());
    ends.lock().unwrap().clone()
}

/// **The owner's cancel of a working parent is `Canceled` by its user on both engines**, never the venue's: the
/// core's `cancel_emulated` ends it so, and so does the simulator's.
#[test]
fn an_owners_cancel_of_an_emulated_parent_ends_it_by_its_user_on_both_engines() {
    // a buy at the best bid of 100 that the ask of 101 never reaches
    let quotes = quotes(&[(100.0, 101.0); 6]);
    let sim = on_the_simulator(&quotes, Some(3));
    let by_its_user = OrderEventKind::Canceled { cause: CancelCause::User, error: None };
    assert_eq!(sim, [(OrderStrategyId::new(1), by_its_user)], "the simulator");
    assert_eq!(on_the_core(&quotes, Some(3)), sim, "the core hears the same end");
}

/// **A parent its law worked to done is `Filled` on both engines**: the ask comes down to the child's 100 and fills
/// it whole, the law places nothing more, and the parent ends.
#[test]
fn a_parent_its_law_filled_ends_filled_on_both_engines() {
    let mut touches = vec![(100.0, 101.0); 3];
    touches.extend([(99.5, 100.0), (99.5, 100.0), (99.5, 100.0)]);
    let quotes = quotes(&touches);
    let sim = on_the_simulator(&quotes, None);
    assert_eq!(sim, [(OrderStrategyId::new(1), OrderEventKind::Filled)], "the simulator");
    assert_eq!(on_the_core(&quotes, None), sim, "the core hears the same end");
}
