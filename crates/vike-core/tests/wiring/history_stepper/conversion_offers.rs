//! A history run's conversion series (decision 0243): what a moment offers its engine
//! (`vike_core::history::CoreStepper::conversion`), and the openings that stand on it.

use vike_core::history::{CoreRead, StepSink};

use super::*;

/// The pair's 4h bars open at these multiples of 4h from [`START`]: two, a hole of four (the bars that would close at
/// hours 12 to 24), five more, the last closing at hour 44.
const PAIR_BARS: [i64; 7] = [0, 1, 6, 7, 8, 9, 10];

/// Hourly moments the run folds: past the pair's last bar by a whole interval and more.
const MOMENTS: i64 = 52;

/// Buys 1 of its own symbol on every bar: an OPENING order every moment.
struct BuyEveryBar;

impl Strategy<LiveBroker<'_>> for BuyEveryBar {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        let own =
            vike_model::OrderBroker::symbol(broker, "BTCUSDT").expect("the mount's own symbol");
        let market = vike_model::OrderPlacement::Market;
        vike_model::OrderBroker::place(broker, own, "", 1, 1.0, market, false);
    }
}

/// The USDT pair of [`PAIR_BARS`], one-to-one where it has no rate when `par`.
fn usdt_pair(par: bool) -> vike_execution::ConversionSeries {
    let four = 4 * HOUR;
    let bar = |j: i64| Bar {
        timestamp: START + j * four,
        open: 1.0,
        high: 1.0,
        low: 1.0,
        close: 1.0 + j as f64 / 1024.0,
        volume: 1.0,
        symbol: None,
    };
    vike_execution::ConversionSeries {
        quote_currency: vike_model::Asset::USDT,
        pair: "user:USDT-USD:4h".into(),
        leg: vike_model::AccountPerQuoteLeg::QuoteIsBase,
        interval_ms: four,
        bars: Arc::new(PAIR_BARS.iter().map(|&j| bar(j)).collect()),
        symbols: vec!["BTCUSDT".into()],
        par_where_missing: par,
    }
}

/// [`BuyEveryBar`] over [`MOMENTS`] hourly BTCUSDT bars on a dollar account that books BTCUSDT through
/// [`usdt_pair`], built as a converting backtest builds it (`crates/vike-backtest/src/run/core_route.rs`'s `drive`:
/// told its currency, the symbol declared quoted in USDT, the window twice the pair's interval). Answers the moments
/// whose intake wrote the account's contract values (an offered rate the engine took), and the moment of each order
/// that filled (at the next bar's open), the bars folded through `door` (bar by bar, or by the history run).
fn offers_and_openings(par: bool, door: Door) -> (Vec<i64>, Vec<i64>) {
    let series = usdt_pair(par);
    let mut engine = paper_engine();
    engine.set_account_currency("USD").expect("told once");
    let symbol = vike_marketdata::Symbol::new("BTCUSDT");
    let base = engine.account.contract_value_of_key(symbol);
    let quote = engine.quote_asset;
    (engine.account.declare_quoted(symbol, series.quote_currency, base, quote))
        .expect("declared quoted in USDT");
    (engine.account.set_quote_rate_ttl_ms(2 * series.interval_ms)).expect("a foreign quote held");
    engine.sync_valuation_slots();
    let config = CoreConfig {
        seed_cash: 1_000_000.0,
        strategy: Some(mount_of(Venue::Sim, "BTCUSDT", "1h", Box::new(BuyEveryBar))),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
    stepper.conversion(series);
    let hourly = stepper.series(
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
        bars_of("BTCUSDT", MOMENTS, |k| 100.0 + k as f64),
    );
    let mut offered = Vec::new();
    if door == Door::Run {
        let mut epochs = Epochs(vec![stepper.engine(0).account.values_epoch()]);
        stepper.run_sampled(&[hourly], &mut epochs);
        offered =
            (0..).zip(epochs.0.windows(2)).filter(|(_, e)| e[0] != e[1]).map(|(k, _)| k).collect();
    } else {
        for k in 0..MOMENTS {
            let values = stepper.engine(0).account.values_epoch();
            stepper.at(START + (k + 1) * HOUR);
            stepper.moment(&[hourly]);
            stepper.boundary();
            if stepper.engine(0).account.values_epoch() != values {
                offered.push(k);
            }
        }
    }
    assert_eq!(stepper.fault(), None);
    let refusals = stepper.quote_rate_refusals();
    assert!(refusals.is_empty(), "every rate offered was taken: {refusals:?}");
    let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
    (offered, fills.iter().map(|f| (f.timestamp - START) / HOUR - 1).collect())
}

/// **A moment offers a rate only when the answer of its series moves, and the openings stand where they did.** The
/// pair (4h bars, the engine's window 8h, a decision judged at its step's close, hour `k + 1`):
/// - one-to-one where it has no rate (`par_where_missing`, a USDT pair): a bar's rate is offered once, at the moment its
///   bar closes (hours 4, 8, 28, 32, 36, 40, 44), and a one-to-one rate, stamped at the moment asked, at every moment
///   it answers (before the first close, hours 0 to 3; in the hole once the last close is a whole interval old, 12 to
///   27; past the last bar, 48 to 51), so it is never stale and every opening is taken;
/// - failing closed (any other pair): offered once per close, and an opening is denied while the pair has no rate
///   (hours 0 to 3) and once its last close is older than the window (16 to 27).
///
/// The last moment's order has no next bar to fill at.
#[test]
fn a_moment_offers_a_rate_only_when_its_answer_moves_and_openings_stand_where_they_did() {
    let closes = [4, 8, 28, 32, 36, 40, 44];
    let par_moments = (0..4).chain(12..28).chain(48..MOMENTS);
    let mut par_offers: Vec<i64> = par_moments.chain(closes).collect();
    par_offers.sort_unstable();
    let (offered, filled) = offers_and_openings(true, Door::Moment);
    assert_eq!(offered, par_offers, "one-to-one where missing: offered at");
    assert_eq!(filled, (0..MOMENTS - 1).collect::<Vec<_>>(), "one-to-one where missing: filled");

    let (offered, filled) = offers_and_openings(false, Door::Moment);
    assert_eq!(offered, closes, "failing closed: offered at");
    let taken: Vec<i64> = (4..16).chain(28..MOMENTS - 1).collect();
    assert_eq!(filled, taken, "failing closed: filled");
}

/// Each step's values epoch, the one before the run first (`CoreStepper::run_sampled`'s sink).
struct Epochs(Vec<u64>);

impl StepSink<vike_paper::ExecutionClientPaper> for Epochs {
    fn step(&mut self, _ts: i64, read: CoreRead<'_, vike_paper::ExecutionClientPaper>) {
        self.0.push(read.engine(0).account.values_epoch());
    }
}

/// **A history run offers each rate and takes each opening at the moment its moments do**
/// (`CoreStepper::run_sampled`, whose steps an answer stands through skip the intake: `CoreThread::run_intake_steps`).
#[test]
fn a_run_offers_and_opens_where_its_moments_do() {
    for par in [true, false] {
        let run = offers_and_openings(par, Door::Run);
        assert_eq!(run, offers_and_openings(par, Door::Moment), "par {par}");
    }
}
