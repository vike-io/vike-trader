//! A backtest's `run.decide = "simultaneous"` on the core (`CoreStepper::cross_section`): a moment's members rank by
//! their instrument's place in the cross-section its driver files (the symbols by name), beside the slot of the mount
//! that hears them, so its fills at the open and its strategy's steps walk the instruments in that order and no
//! permutation of the symbols moves a bit; without it the slot rule (decision 0300) stands.

use vike_core::history::SeriesId;
use vike_execution::{Account, BalanceMode, Engine};
use vike_paper::{ExecutionClientPaper, ExecutionClientPaperMulti};

use super::*;

/// What [`BuyEach`] heard, in order: each bar's symbol, and each fill's symbol, time and price (bits).
#[derive(Debug, Default, PartialEq)]
struct Heard {
    bars: Vec<&'static str>,
    fills: Vec<(&'static str, i64, u64)>,
}

/// Buys one unit of each bar's symbol on its first bar of it, by the symbol's id in the mount's universe, and keeps
/// what it hears.
struct BuyEach {
    heard: Arc<std::sync::Mutex<Heard>>,
    bought: Vec<vike_marketdata::Symbol>,
}

impl Strategy<LiveBroker<'_>> for BuyEach {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        let symbol = bar.symbol.expect("a filed bar names its symbol");
        self.heard.lock().unwrap().bars.push(symbol.as_str());
        if !self.bought.contains(&symbol) {
            self.bought.push(symbol);
            let id = vike_model::OrderBroker::symbol_id(broker, symbol).expect("a mount's symbol");
            let market = vike_model::OrderPlacement::Market;
            vike_model::OrderBroker::place(broker, id, "", 1, 1.0, market, false);
        }
    }

    fn on_fill(&mut self, _broker: &mut LiveBroker, fill: &vike_model::Fill) {
        let made = (fill.symbol.as_str(), fill.timestamp, fill.price.to_bits());
        self.heard.lock().unwrap().fills.push(made);
    }
}

/// A run of three 1h bars of each of `symbols` (each its own closes, by name) as a backtest's `[strategy]` over them
/// runs: one paper book a symbol on one engine whose primary is the first, one [`BuyEach`] mount on it trading the
/// rest as legs, the series filed in that order; with `cross`, the cross-section by name filed first. What the mount
/// heard, and the account's equity at the end (bits).
fn cross_run(symbols: [&str; 3], cross: bool) -> (Heard, u64) {
    let mut client = ExecutionClientPaperMulti::new();
    for symbol in symbols {
        client.add_book(ExecutionClientPaper::new(Venue::Sim, symbol, 0.0, 0.0, 0.0));
    }
    let account = Account::new(1.0, Venue::Sim, None, BalanceMode::Delta);
    let gate = vike_risk::RiskGate::new(vike_model::RiskLimits::new());
    let mut engine = Engine::new(account, gate, client, Venue::Sim, symbols[0]);
    engine.set_extra_symbols(symbols[1..].iter().map(|&symbol| symbol.into()).collect());
    let heard: Arc<std::sync::Mutex<Heard>> = Arc::default();
    let strategy = BuyEach { heard: Arc::clone(&heard), bought: Vec::new() };
    let mut mount = mount_of(Venue::Sim, symbols[0], "1h", Box::new(strategy));
    mount.symbols =
        symbols[1..].iter().map(|&symbol| vike_core::MountLeg::same_venue(symbol)).collect();
    let config =
        CoreConfig { seed_cash: 100_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
    if cross {
        let mut names = symbols;
        names.sort_unstable();
        let order = names.map(|symbol| vike_model::InstrumentKey::new(Venue::Sim, symbol));
        stepper.cross_section(&order);
    }
    // closes a symbol's own, apart in their last bits, so the account's sums say the order they were taken in
    let step = |symbol: &str| match symbol {
        "BTCUSDT" => 0.137,
        "ETHUSDT" => 0.0291,
        _ => 0.00731,
    };
    let ids: Vec<SeriesId> = symbols
        .iter()
        .map(|&symbol| {
            let key =
                vike_model::SeriesKey::from_words("sim", symbol, "1h").expect("a roster venue");
            stepper.series(key, bars_of(symbol, 3, |k| 100.0 + step(symbol) * (k + 1) as f64))
        })
        .collect();
    stepper.run(&ids);
    assert_eq!(stepper.fault(), None);
    let engine = stepper.engine(0);
    let equity = engine.resolved_equity(engine.equity_seed, &engine.price_config).to_bits();
    let heard = std::mem::take(&mut *heard.lock().unwrap());
    (heard, equity)
}

/// The fills of one buy of each of `names`, in that order, at the second bar's open (100).
fn fills_of(names: [&'static str; 3]) -> Vec<(&'static str, i64, u64)> {
    names.iter().map(|&name| (name, START + HOUR, 100.0_f64.to_bits())).collect()
}

/// **Under the cross-section the moment walks the instruments by name**: a mount on ETHUSDT with BTCUSDT and SOLUSDT
/// as legs steps BTCUSDT, ETHUSDT, SOLUSDT at every close, and its three market buys fill at the next open in that
/// order.
#[test]
fn simultaneous_fills_the_cross_section_in_name_order() {
    let (heard, _) = cross_run(["ETHUSDT", "BTCUSDT", "SOLUSDT"], true);
    assert_eq!(heard.bars, ["BTCUSDT", "ETHUSDT", "SOLUSDT"].repeat(3), "the steps by name");
    assert_eq!(heard.fills, fills_of(["BTCUSDT", "ETHUSDT", "SOLUSDT"]), "the fills by name");
}

/// **Without the cross-section the rank is the slot rule** (decision 0300): the mount's own symbol, then its legs in
/// the order it declares them, for its steps and its fills alike.
#[test]
fn without_simultaneous_the_rank_is_the_slot_rule() {
    let (heard, _) = cross_run(["ETHUSDT", "BTCUSDT", "SOLUSDT"], false);
    assert_eq!(heard.bars, ["ETHUSDT", "BTCUSDT", "SOLUSDT"].repeat(3), "own, then the legs");
    assert_eq!(heard.fills, fills_of(["ETHUSDT", "BTCUSDT", "SOLUSDT"]), "own, then the legs");
}

/// **Under the cross-section no permutation of the symbols moves a bit**: the run over SOLUSDT, ETHUSDT, BTCUSDT steps,
/// fills and ends on the equity of the run over ETHUSDT, BTCUSDT, SOLUSDT, bit for bit.
#[test]
fn permuting_data_symbols_moves_no_bit_on_the_core() {
    let listed = cross_run(["ETHUSDT", "BTCUSDT", "SOLUSDT"], true);
    let permuted = cross_run(["SOLUSDT", "ETHUSDT", "BTCUSDT"], true);
    assert_eq!(permuted, listed);
}
