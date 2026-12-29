//! A strategy panic: the run goes on halted, and a panic in a stretch folds as a guard per step.

use super::*;

/// Panics on its `n`-th bar.
struct PanicOnBar {
    n: usize,
    seen: Arc<AtomicUsize>,
}

impl Strategy<LiveBroker<'_>> for PanicOnBar {
    fn on_bar(&mut self, _broker: &mut LiveBroker, _bar: &Bar) {
        if self.seen.fetch_add(1, Ordering::Relaxed) + 1 == self.n {
            panic!("the strategy's own panic");
        }
    }
}

/// **A strategy's panic in a run is the live core's safe state**: the engine halts, the fault says why, and the run
/// folds every bar left (the panicked mount's slot empty, so it hears no more), as a live core goes on halted.
#[test]
fn a_history_run_goes_on_halted_after_a_strategy_panic() {
    let seen = Arc::new(AtomicUsize::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount_of(
            Venue::Sim,
            "BTCUSDT",
            "1h",
            Box::new(PanicOnBar { n: 2, seen: Arc::clone(&seen) }),
        )),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), config, START);
    let source = Arc::new(source_bars(5));
    let series = stepper.series(
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
        Arc::clone(&source),
    );
    stepper.run(&[series]);
    assert!(
        stepper.fault().is_some_and(|f| f.contains("the strategy's own panic")),
        "{:?}",
        stepper.fault()
    );
    assert_eq!(seen.load(Ordering::Relaxed), 2, "the panicked mount heard no bar after");
    assert_eq!(stepper.engine(0).now_ms, START + 5 * HOUR, "every bar left folded");
    let snap = stepper.finish();
    let key = vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a series");
    assert!(Arc::ptr_eq(&snap.bars[&key].closed, &source), "the whole source joined the series");
}

/// What a mount heard besides its bars: a line per fill and per order event.
type HeardLines = Arc<std::sync::Mutex<Vec<String>>>;

/// Records [`Reads`] on every bar and a line per fill and order event it hears, places one market buy of 1 `symbol` on
/// its `buy_on`-th bar and panics on its `panic_on`-th (both counted from 0; the bar's read is recorded first).
struct BuyThenPanic {
    label: &'static str,
    symbol: &'static str,
    reads: Reads,
    heard: HeardLines,
    buy_on: usize,
    panic_on: usize,
    seen: usize,
}

impl Strategy<LiveBroker<'_>> for BuyThenPanic {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        let (equity, position) = (vike_model::OrderBroker::equity(broker), broker.position_now().0);
        self.reads.lock().unwrap().push((self.label, bar.timestamp, equity.to_bits(), position));
        let seen = self.seen;
        self.seen += 1;
        if seen == self.panic_on {
            panic!("the strategy's own panic");
        }
        if seen == self.buy_on {
            let market = vike_model::OrderPlacement::Market;
            let own = vike_model::OrderBroker::symbol(broker, self.symbol).expect("its own symbol");
            vike_model::OrderBroker::place(broker, own, "", 1, 1.0, market, false);
        }
    }

    fn on_fill(&mut self, _broker: &mut LiveBroker, fill: &vike_model::Fill) {
        self.heard.lock().unwrap().push(format!("{} fill {fill:?}", self.label));
    }

    fn on_order_event(&mut self, _broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        self.heard.lock().unwrap().push(format!("{} order {event:?}", self.label));
    }
}

/// **A panic in a stretch of plain steps folds as a guard per step would** (decision 0302, amended 2026-12-08: the
/// history run guards a STRETCH of plain steps under one guard, `CoreStepper::run`). 1m bars on paper books, one
/// series (`run_one`'s stretch) and two (`run_moments`'): a `buyer` mount buys on its second bar and panics on its
/// eleventh, a `reader` reads the account on every bar it hears. The buy fills at the third bar's open; its order's
/// attribution entry ages out five minutes later (a step the word between plain steps, `run_owes_at`, takes off a
/// stretch); the plain steps after it are a stretch, which the panic cuts in its middle, and the run goes on halted.
/// Run (one guard a stretch) and bar by bar (`moment`, one guard a bar), every mount reads the same account and hears
/// the same fills and order events, each book makes the same fills, the same fault halts the core at the same clock,
/// and the engine ends in the same state (`vike_execution::state_hash`, the state a journal's snapshot fences: a
/// history core keeps no journal).
#[test]
fn a_panic_in_a_stretch_folds_as_a_guard_per_step() {
    const MINUTE: i64 = 60_000;
    const BARS: i64 = 16;
    let fold = |door: Door, symbols: &[&'static str]| {
        let reads: Reads = Arc::default();
        let heard: HeardLines = Arc::default();
        let mount = |label: &'static str, symbol: &'static str, buy_on, panic_on| {
            let (reads, heard) = (Arc::clone(&reads), Arc::clone(&heard));
            let strategy =
                Box::new(BuyThenPanic { label, symbol, reads, heard, buy_on, panic_on, seen: 0 });
            let mut mount = mount_of(Venue::Sim, symbol, "1m", strategy);
            mount.controller_id = Some(label.to_string());
            mount
        };
        // the buyer on the last symbol, the reader on the first (one series: both on it)
        let (first, last) = (symbols[0], symbols[symbols.len() - 1]);
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount("buyer", last, 1, 10)),
            extra_mounts: vec![mount("reader", first, usize::MAX, usize::MAX)],
            ..CoreConfig::default()
        };
        let mut client = vike_paper::ExecutionClientPaperMulti::new();
        for &symbol in symbols {
            client.add_book(vike_paper::ExecutionClientPaper::new(
                Venue::Sim,
                symbol,
                0.0,
                0.0,
                0.0,
            ));
        }
        let mut engine = vike_execution::Engine::new(
            vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
            vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
            client,
            Venue::Sim,
            first,
        );
        engine.share_sessions(vike_order_sessions::test_support::table());
        engine.set_extra_symbols(
            symbols[1..].iter().map(|s| vike_marketdata::Symbol::new(s)).collect(),
        );
        engine.set_tier(vike_model::AccountTier::Paper);
        let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
        let members: Vec<_> = symbols
            .iter()
            .map(|&symbol| {
                let hourly = bars_of(symbol, BARS, |k| 100.0 + k as f64);
                let bars = hourly
                    .iter()
                    .zip(0..)
                    .map(|(b, k)| Bar { timestamp: START + k * MINUTE, ..b.clone() });
                let key =
                    vike_model::SeriesKey::from_words("sim", symbol, "1m").expect("a roster venue");
                stepper.series(key, Arc::new(bars.collect()))
            })
            .collect();
        if door == Door::Run {
            stepper.run(&members);
        } else {
            for k in 0..BARS {
                stepper.at(START + (k + 1) * MINUTE);
                stepper.moment(&members);
                stepper.boundary();
            }
        }
        let engine = stepper.engine(0);
        let fills: Vec<(i64, u64, vike_model::FillMode)> = symbols
            .iter()
            .flat_map(|&symbol| {
                let book = engine
                    .client
                    .book(vike_marketdata::Symbol::new(symbol))
                    .expect("a book of the symbol");
                let fills = book.fills.lock().unwrap();
                fills.iter().map(|f| (f.timestamp, f.price.to_bits(), f.mode)).collect::<Vec<_>>()
            })
            .collect();
        let state = vike_order_sessions::test_support::in_table(|| {
            vike_execution::state_hash(&[engine.snapshot_state()])
        });
        let reads = reads.lock().unwrap().clone();
        let heard = heard.lock().unwrap().clone();
        let fault = stepper.fault();
        (reads, heard, fills, fault, engine.trading_state, engine.now_ms, state)
    };
    for symbols in [&["BTCUSDT"][..], &["BTCUSDT", "ETHUSDT"][..]] {
        let by_moment = fold(Door::Moment, symbols);
        let (reads, heard, fills, fault, ..) = &by_moment;
        assert!(
            fault.as_deref().is_some_and(|f| f.contains("the strategy's own panic")),
            "{symbols:?}: the buyer's panic halted the core: {fault:?}"
        );
        assert_eq!(fills.len(), 1, "{symbols:?}: the buy filled once: {fills:?}");
        assert_eq!(
            (fills[0].0, fills[0].2),
            (START + 2 * MINUTE, vike_model::FillMode::NextOpen),
            "{symbols:?}: at the third bar's open"
        );
        let buyer = reads.iter().filter(|r| r.0 == "buyer").count();
        assert_eq!(
            buyer, 11,
            "{symbols:?}: the buyer read every bar up to its panic, and none after"
        );
        assert!(
            heard.iter().any(|line| line.starts_with("buyer fill")),
            "{symbols:?}: the buyer heard its fill: {heard:?}"
        );
        assert_eq!(
            fold(Door::Run, symbols),
            by_moment,
            "{symbols:?}: the run's stretches fold as a guard per bar"
        );
    }
}
