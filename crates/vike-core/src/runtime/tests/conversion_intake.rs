//! A converting history run's intake word (`CoreThread::run_intake_steps`): clear on each step every conversion's
//! answer stands through, so the run folds it plain, and set on each step an intake is due at. And what an intake
//! leaves a declared mount to read: each symbol's value at the rate just offered.

use std::sync::{Arc, Mutex};

use vike_execution::{ConversionSeries, ExecutionClient};
use vike_marketdata::{Bar, Symbol};
use vike_model::{ContractValue, OrderBroker, Strategy, SymbolId, Venue};

use super::core_thread::RARE_INTAKE_WORK;
use crate::history::{CoreRead, CoreStepper, StepSink};
use crate::testkit::mount_of;
use crate::{CoreConfig, LiveBroker};

const HOUR: i64 = 3_600_000;
const START: i64 = 1_700_000_000_000;

/// Hourly steps the run folds: past the pair's last bar by a whole interval and more.
const MOMENTS: i64 = 52;

/// The leg [`Values`]'s mount declares beside its own symbol.
const LEG: &str = "ETHUSDT";

/// Hears every bar and places nothing.
struct Quiet;

impl Strategy<LiveBroker<'_>> for Quiet {
    fn on_bar(&mut self, _broker: &mut LiveBroker, _bar: &Bar) {}
}

/// Places nothing: the contract value of its own symbol and of [`LEG`], read on every bar.
struct Values(Arc<Mutex<Vec<[ContractValue; 2]>>>);

impl Strategy<LiveBroker<'_>> for Values {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        let leg = OrderBroker::symbol(&*broker, LEG).expect("the declared leg");
        let read = [SymbolId::OWN, leg].map(|s| OrderBroker::contract_value(&*broker, s));
        self.0.lock().unwrap().push(read.map(|value| value.expect("a symbol the mount trades")));
    }
}

/// The steps, counted from 0, the run told with its intake word set, and the steps told.
struct Words(Vec<i64>, i64);

impl<C: ExecutionClient> StepSink<C> for Words {
    fn step(&mut self, _ts: i64, read: CoreRead<'_, C>) {
        if read.core.rare & RARE_INTAKE_WORK != 0 {
            self.0.push(self.1);
        }
        self.1 += 1;
    }
}

/// [`Quiet`] run over [`MOMENTS`] hourly BTCUSDT bars on a dollar account that books BTCUSDT through a 4h USDT pair
/// (bars opening at 0, 4, 24, 28, 32, 36 and 40 hours: a hole of four), one-to-one where it has no rate when `par`,
/// built as a converting backtest builds it (`crates/vike-backtest/src/run/core_route.rs`'s `drive`). Answers the
/// steps told with the intake word set.
fn words(par: bool) -> Vec<i64> {
    let (words, told) = run_of(par, false, Box::new(Quiet));
    assert_eq!(told, MOMENTS, "every step told");
    words
}

/// [`words`]' run of `strategy`, and the steps it told; with `leg`, the mount declares [`LEG`] beside its own symbol,
/// on the same bars and booked through the same pair.
fn run_of(
    par: bool,
    leg: bool,
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
) -> (Vec<i64>, i64) {
    let traded: Vec<&str> = ["BTCUSDT"].into_iter().chain(leg.then_some(LEG)).collect();
    let four = 4 * HOUR;
    let pair_bar = |j: i64| Bar {
        timestamp: START + j * four,
        open: 1.0,
        high: 1.0,
        low: 1.0,
        close: 1.0 + j as f64 / 1024.0,
        volume: 1.0,
        symbol: None,
    };
    let series = ConversionSeries {
        quote_currency: vike_model::Asset::USDT,
        pair: "user:USDT-USD:4h".into(),
        leg: vike_model::AccountPerQuoteLeg::QuoteIsBase,
        interval_ms: four,
        bars: Arc::new([0, 1, 6, 7, 8, 9, 10].iter().map(|&j| pair_bar(j)).collect()),
        symbols: traded.iter().map(|&s| s.into()).collect(),
        par_where_missing: par,
    };
    let mut engine = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        vike_paper::ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    engine.set_account_currency("USD").expect("told once");
    engine.set_extra_symbols(traded[1..].iter().map(|&s| s.into()).collect());
    let quote = engine.quote_asset;
    for &name in &traded {
        let symbol = Symbol::new(name);
        let base = engine.account.contract_value_of_key(symbol);
        (engine.account.declare_quoted(symbol, series.quote_currency, base, quote))
            .expect("declared quoted in USDT");
    }
    (engine.account.set_quote_rate_ttl_ms(2 * four)).expect("a foreign quote held");
    engine.sync_valuation_slots();
    let mut mount = mount_of(Venue::Sim, "BTCUSDT", "1h", strategy);
    mount.symbols = traded[1..].iter().map(|&s| crate::MountLeg::same_venue(s)).collect();
    let config =
        CoreConfig { seed_cash: 1_000_000.0, strategy: Some(mount), ..CoreConfig::default() };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
    stepper.conversion(series);
    let hourly: Vec<_> = traded
        .iter()
        .map(|&name| {
            let bar = |k: i64| Bar {
                timestamp: START + k * HOUR,
                open: 100.0,
                high: 100.0,
                low: 100.0,
                close: 100.0,
                volume: 1.0,
                symbol: Some(Symbol::new(name)),
            };
            stepper.series(
                vike_model::SeriesKey::from_words("sim", name, "1h").expect("a roster venue"),
                Arc::new((0..MOMENTS).map(bar).collect()),
            )
        })
        .collect();
    let mut words = Words(Vec::new(), 0);
    stepper.run_sampled(&hourly, &mut words);
    assert_eq!(stepper.fault(), None);
    (words.0, words.1)
}

/// **A converting run clears its intake word on every step each answer stands through, so it folds plain there**: the
/// word is set exactly on the steps an intake is due at (the first, where the mount starts; a pair bar's close, hours
/// 4, 8, 28, 32, 36, 40 and 44; and, one-to-one where missing, every moment it answers one to one: before the first
/// close, in the hole once the last close is a whole interval old, past the last bar), the moments its rates are
/// offered at (`history_stepper/conversion_offers.rs`).
#[test]
fn a_converting_run_clears_its_intake_word_where_every_answer_stands() {
    let closes = [4, 8, 28, 32, 36, 40, 44];
    let mut par_due: Vec<i64> = (0..4).chain(12..28).chain(48..MOMENTS).chain(closes).collect();
    par_due.sort_unstable();
    assert_eq!(words(true), par_due, "one-to-one where missing");
    let closed_due: Vec<i64> = [0].into_iter().chain(closes).collect();
    assert_eq!(words(false), closed_due, "failing closed");
}

/// **A declared mount reads each symbol at the rate the run just offered**: its table of values
/// (`LiveBrokerState::leg_values`) is filed again where a rate is admitted (`CoreThread::moment_intake_work`), so its
/// own symbol and its leg, each one unit of USDT, read the pair's close after each of its bars (1 + j/1024 for the
/// bar opening at 4j hours), in the account's currency. Filed at assembly alone, both read the unit at no rate
/// through the whole run.
#[test]
fn a_declared_mount_reads_each_value_at_the_rate_a_converting_run_offers() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    run_of(false, true, Box::new(Values(Arc::clone(&seen))));
    let mut seen = std::mem::take(&mut *seen.lock().unwrap());
    seen.dedup();
    // before the first close no rate is held, and the first is one to one: the unit as it stands, then each close
    let closes = [0.0, 1.0, 6.0, 7.0, 8.0, 9.0, 10.0];
    assert_eq!(seen, closes.map(|j| [ContractValue::linear(1.0 + j / 1024.0); 2]));
}
