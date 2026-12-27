//! A converting history run's intake word (`CoreThread::run_intake_steps`): clear on each step every conversion's
//! answer stands through, so the run folds it plain, and set on each step an intake is due at.

use std::sync::Arc;

use vike_execution::{ConversionSeries, ExecutionClient};
use vike_marketdata::{Bar, Symbol};
use vike_model::{Strategy, Venue};

use super::core_thread::RARE_INTAKE_WORK;
use crate::history::{CoreRead, CoreStepper, StepSink};
use crate::testkit::mount_of;
use crate::{CoreConfig, LiveBroker};

const HOUR: i64 = 3_600_000;
const START: i64 = 1_700_000_000_000;

/// Hourly steps the run folds: past the pair's last bar by a whole interval and more.
const MOMENTS: i64 = 52;

/// Hears every bar and places nothing.
struct Quiet;

impl Strategy<LiveBroker<'_>> for Quiet {
    fn on_bar(&mut self, _broker: &mut LiveBroker, _bar: &Bar) {}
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
        symbols: vec!["BTCUSDT".into()],
        par_where_missing: par,
    };
    let mut engine = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        vike_paper::ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_model::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    engine.set_account_currency("USD").expect("told once");
    let symbol = Symbol::new("BTCUSDT");
    let base = engine.account.contract_value_of_key(symbol);
    let quote = engine.quote_asset;
    (engine.account.declare_quoted(symbol, series.quote_currency, base, quote))
        .expect("declared quoted in USDT");
    (engine.account.set_quote_rate_ttl_ms(2 * four)).expect("a foreign quote held");
    engine.sync_valuation_slots();
    let config = CoreConfig {
        seed_cash: 1_000_000.0,
        strategy: Some(mount_of(Venue::Sim, "BTCUSDT", "1h", Box::new(Quiet))),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
    stepper.conversion(series);
    let bar = |k: i64| Bar {
        timestamp: START + k * HOUR,
        open: 100.0,
        high: 100.0,
        low: 100.0,
        close: 100.0,
        volume: 1.0,
        symbol: Some(symbol),
    };
    let hourly = stepper.series(
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
        Arc::new((0..MOMENTS).map(bar).collect()),
    );
    let mut words = Words(Vec::new(), 0);
    stepper.run_sampled(&[hourly], &mut words);
    assert_eq!(stepper.fault(), None);
    assert_eq!(words.1, MOMENTS, "every step told");
    words.0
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
