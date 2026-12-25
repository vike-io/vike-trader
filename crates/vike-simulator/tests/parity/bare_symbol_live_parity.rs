//! **A bar names its instrument by its bare symbol in the backtest, as on the live core** (the owner's Q1 of
//! 2026-12-02; decision 0290, one name per instrument). A run that stated its venue (`StrategyEngineConfig::default_venue`,
//! which a profile's `exchange.snap_to_properties` sets) stamped every bar `"BTCUSDT.SIM"`, a port of the retired oracle's
//! packed id, where the live core stamps `"BTCUSDT"`: a strategy routing on `bar.symbol == "BTCUSDT"` never traded in
//! the backtest, and `broker.price` of a bar's own name panicked the simulator.
//!
//! One portable script (`impl<B: OrderBroker> Strategy<B>`) records every bar's symbol and, on the bare symbol alone,
//! reads the price by the id that name answers (`OrderBroker::symbol`) and buys at one decision and sells at a later one. The simulator stating its venue, the
//! live core with the bars filed in place (`vike_core::history::CoreStepper`, the core lane) and the same core hearing
//! each bar as the `Ingest::BarClose` message a live feed sends (the live lane) must record the same list.

use std::sync::{Arc, Mutex};

use vike_core::history::CoreStepper;
use vike_core::{CoreConfig, Mount};
use vike_execution::{Account, BalanceMode, BarUpdate, Engine, Ingest};
use vike_marketdata::Bar;
use vike_model::{Fill, OrderBroker, OrderPlacement, RiskLimits, Strategy, Venue};
use vike_paper::ExecutionClientPaper;
use vike_risk::RiskGate;
use vike_simulator::{StrategyEngine, StrategyEngineConfig};

const VENUE: Venue = Venue::Sim;
const SYMBOL: &str = "BTCUSDT";
/// `vike_simulator::test_support::gen_bars` steps a minute.
const INTERVAL: &str = "1m";
const MINUTE: i64 = 60_000;
const BARS: usize = 8;
/// At the k-th decision on the bare symbol, the market order sent: a buy, then the sell that closes it.
const SCRIPT: &[(usize, i32)] = &[(1, 1), (4, -1)];

/// What one hook heard: the hook, the symbol its event named, its time, and the price's bits (on a bar the broker's
/// price of the bar's own name, `0` for a name the script does not route on; on a fill the fill's).
type Heard = (&'static str, String, i64, u64);

/// PORTABLE: the backtest and the live core mount this very code.
struct Router {
    decisions: usize,
    heard: Arc<Mutex<Vec<Heard>>>,
}

impl<B: OrderBroker> Strategy<B> for Router {
    fn on_bar(&mut self, b: &mut B, bar: &Bar) {
        let symbol = bar.symbol.as_deref().unwrap_or_default();
        let id = (symbol == SYMBOL).then(|| b.symbol(symbol).expect("the bare symbol's id"));
        let price = id.map_or(0, |id| b.price(id).to_bits());
        self.heard.lock().unwrap().push(("bar", symbol.to_string(), bar.timestamp, price));
        let Some(id) = id else {
            return;
        };
        if let Some(&(_, side)) = SCRIPT.iter().find(|s| s.0 == self.decisions) {
            b.place(id, "", side, 1.0, OrderPlacement::Market, false);
        }
        self.decisions += 1;
    }
    fn on_fill(&mut self, _b: &mut B, fill: &Fill) {
        let heard = ("fill", fill.symbol.to_string(), fill.timestamp, fill.price.to_bits());
        self.heard.lock().unwrap().push(heard);
    }
}

fn router(heard: &Arc<Mutex<Vec<Heard>>>) -> Router {
    Router { decisions: 0, heard: Arc::clone(heard) }
}

/// The simulator stating its venue, as a snapping profile's run does.
fn backtest(bars: &[Bar]) -> Vec<Heard> {
    let heard = Arc::default();
    let params = StrategyEngineConfig {
        cash: 100_000.0,
        default_venue: Some(VENUE.word().to_string()),
        ..StrategyEngineConfig::default()
    };
    StrategyEngine::new(vec![(SYMBOL.to_string(), bars.to_vec())], router(&heard), params).run();
    heard.lock().unwrap().clone()
}

/// The live core over a paper book on the bar clock: each bar filed in place and folded as its close's moment, or
/// (`messages`) sent as the `Ingest::BarClose` a live feed sends; a boundary after each.
fn live(bars: &[Bar], messages: bool) -> Vec<Heard> {
    let heard = Arc::default();
    let engine = Engine::new(
        Account::new(1.0, VENUE, None, BalanceMode::Delta),
        RiskGate::new(RiskLimits::new()),
        ExecutionClientPaper::new(VENUE, SYMBOL, 0.0, 0.0, 0.0),
        VENUE,
        SYMBOL,
    );
    let mount = Mount {
        order_client_id_code: None,
        account: None,
        symbols: Vec::new(),
        controller_id: None,
        underlying_symbol: None,
        venue: VENUE,
        symbol: SYMBOL.to_string(),
        interval: INTERVAL.to_string(),
        strategy: Box::new(router(&heard)).into(),
    };
    let config =
        CoreConfig { seed_cash: 100_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let mut core = CoreStepper::new(engine, Vec::new(), config, bars[0].timestamp - 1_000);
    let key =
        vike_model::SeriesKey::from_words(VENUE.word(), SYMBOL, INTERVAL).expect("roster words");
    let series = (!messages).then(|| core.series(key, Arc::new(bars.to_vec())));
    for bar in bars {
        core.at(bar.timestamp + MINUTE);
        match series {
            Some(series) => core.moment(&[series]),
            None => {
                let bar = bar.clone();
                core.send(Ingest::BarClose(BarUpdate {
                    venue: key.instrument.venue,
                    symbol: key.instrument.symbol,
                    interval: key.interval,
                    bar,
                    sides: None,
                    lane: vike_execution::SeriesLaneNo::NONE,
                }))
            }
        }
        core.boundary();
    }
    assert_eq!(core.fault(), None);
    drop(core.finish());
    heard.lock().unwrap().clone()
}

/// **A strategy comparing `bar.symbol` with the bare symbol trades in a backtest that states its venue exactly as on
/// the live core**, and the broker answers the price of the name a bar carries; every fill names the bare symbol.
#[test]
fn a_bar_carries_the_bare_symbol_in_the_backtest_as_on_the_live_core() {
    let bars = vike_simulator::test_support::gen_bars(BARS, None);
    let reference = backtest(&bars);
    assert!(
        reference.iter().all(|(_, symbol, _, _)| symbol == SYMBOL),
        "every bar and fill names the bare symbol: {reference:#?}"
    );
    let fills: Vec<&Heard> = reference.iter().filter(|h| h.0 == "fill").collect();
    assert_eq!(fills.len(), SCRIPT.len(), "the script traded: {reference:#?}");
    assert_eq!(live(&bars, false), reference, "the core lane");
    assert_eq!(live(&bars, true), reference, "the live lane");
}
