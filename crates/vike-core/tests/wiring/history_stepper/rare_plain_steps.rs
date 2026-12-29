//! A run folds as its moments do when a plain step or moment turns rare, and the step after a fill reads the fill.

use super::*;

/// Records [`Reads`] on every bar and places one market buy of 1 `symbol` on its `buy_on`-th bar (counted from 0).
struct ReadBuyOn {
    label: &'static str,
    symbol: &'static str,
    reads: Reads,
    buy_on: usize,
    seen: usize,
}

impl Strategy<LiveBroker<'_>> for ReadBuyOn {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        let (equity, position) = (vike_model::OrderBroker::equity(broker), broker.position_now().0);
        self.reads.lock().unwrap().push((self.label, bar.timestamp, equity.to_bits(), position));
        if self.seen == self.buy_on {
            let market = vike_model::OrderPlacement::Market;
            let own = vike_model::OrderBroker::symbol(broker, self.symbol).expect("its own symbol");
            vike_model::OrderBroker::place(broker, own, "", 1, 1.0, market, false);
        }
        self.seen += 1;
    }
}

/// **A one-series run folds as its moments do when its plain steps stop being plain** (`CoreThread::fold_run_plain`):
/// two mounts on one paper series, the first buying on its third bar (a plain step whose strategy buffers an order:
/// its end and the second mount's step are the rare rest's) and the book filling it at the next open (a plain step
/// whose open made a fill: the fill folds, then the rest of the step), the second reading its own share on every bar.
/// Run and bar by bar, every step reads the same share and the book makes the same fill: the buyer reads its long from
/// the fill's bar on, the reader, which bought nothing, reads none (a strategy sees only its own share).
#[test]
fn a_one_series_run_folds_as_its_moments_do_when_a_plain_step_turns_rare() {
    let fold = |door: Door| {
        let reads: Reads = Arc::default();
        let mount = |label: &'static str, buy_on| {
            let symbol = "BTCUSDT";
            let reads = Arc::clone(&reads);
            let strategy = Box::new(ReadBuyOn { label, symbol, reads, buy_on, seen: 0 });
            let mut mount = mount_of(Venue::Sim, symbol, "1h", strategy);
            mount.controller_id = Some(label.to_string());
            mount
        };
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount("buyer", 2)),
            extra_mounts: vec![mount("reader", usize::MAX)],
            ..CoreConfig::default()
        };
        let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, START);
        let series = stepper.series(
            vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
            bars_of("BTCUSDT", 6, |k| 100.0 + k as f64),
        );
        if door == Door::Run {
            stepper.run(&[series]);
        } else {
            for k in 0..6 {
                stepper.at(START + (k + 1) * HOUR);
                stepper.moment(&[series]);
                stepper.boundary();
            }
        }
        assert_eq!(stepper.fault(), None);
        let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
        let fills: Vec<(i64, u64, vike_model::FillMode)> =
            fills.iter().map(|f| (f.timestamp, f.price.to_bits(), f.mode)).collect();
        let reads = reads.lock().unwrap().clone();
        (reads, fills)
    };
    let (by_moment, fills) = fold(Door::Moment);
    assert_eq!(by_moment.len(), 12, "both mounts stepped on every bar: {by_moment:?}");
    assert_eq!(fills.len(), 1, "the buy filled once: {fills:?}");
    assert_eq!(
        (fills[0].0, fills[0].2),
        (START + 3 * HOUR, vike_model::FillMode::NextOpen),
        "at the fourth bar's open"
    );
    let positions: Vec<f64> = by_moment.iter().map(|r| r.3).collect();
    assert_eq!(
        positions,
        [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0, 0.0],
        "the buyer reads its share, the reader none"
    );
    assert_eq!(fold(Door::Run), (by_moment, fills), "the run reads and fills as the moments do");
}

/// What a [`BuyQuietly`] mount's order event hooks read: `(Debug of the kind, the equity's bits)`.
type EventEquities = Arc<std::sync::Mutex<Vec<(String, u64)>>>;

/// Asks no equity in its steps: places a market buy of 1 BTCUSDT on each bar `buy_on` names (counted from 0), and
/// records the equity each of its order events' hooks reads.
struct BuyQuietly {
    buy_on: &'static [usize],
    events: EventEquities,
    seen: usize,
}

impl Strategy<LiveBroker<'_>> for BuyQuietly {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if self.buy_on.contains(&self.seen) {
            let market = vike_model::OrderPlacement::Market;
            let own = vike_model::OrderBroker::symbol(broker, "BTCUSDT").expect("its own symbol");
            vike_model::OrderBroker::place(broker, own, "", 1, 1.0, market, false);
        }
        self.seen += 1;
    }
    fn on_order_event(&mut self, broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        let equity = vike_model::OrderBroker::equity(broker).to_bits();
        self.events.lock().unwrap().push((format!("{:?}", event.kind), equity));
    }
}

/// **A plain step whose strategy asks no equity keeps the one an earlier hearer of the step asked**
/// (`CoreThread::fold_run_plain`'s one strategy equity, `Engine::moment_equity`): two mounts on one paper series, the
/// first reading the account's equity on every bar, the second asking none in its steps and buying on its second and
/// fifth bars, so its second order is placed with a position open and the close moved since. The run's drain keeps the
/// first mount's figure for that order (`keep_step_equity`) and its events reuse it (`kept_step_equity`); bar by bar
/// each step values its own. Run and bar by bar, every read and every order event's equity is the same bits; the first
/// mount bought nothing, so its share reads flat throughout.
#[test]
fn a_plain_step_that_asks_no_equity_keeps_the_one_an_earlier_hearer_asked() {
    let fold = |door: Door| {
        let reads: Reads = Arc::default();
        let events = EventEquities::default();
        let symbol = "BTCUSDT";
        let reading = ReadBuyOn {
            label: "reader",
            symbol,
            reads: Arc::clone(&reads),
            buy_on: usize::MAX,
            seen: 0,
        };
        let mut reader = mount_of(Venue::Sim, symbol, "1h", Box::new(reading));
        reader.controller_id = Some("reader".to_string());
        let buying = BuyQuietly { buy_on: &[1, 4], events: Arc::clone(&events), seen: 0 };
        let mut buyer = mount_of(Venue::Sim, symbol, "1h", Box::new(buying));
        buyer.controller_id = Some("buyer".to_string());
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(reader),
            extra_mounts: vec![buyer],
            ..CoreConfig::default()
        };
        let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, START);
        let series = stepper.series(
            vike_model::SeriesKey::from_words("sim", symbol, "1h").expect("a roster venue"),
            bars_of(symbol, 6, |k| 100.0 + 3.0 * k as f64),
        );
        if door == Door::Run {
            stepper.run(&[series]);
        } else {
            for k in 0..6 {
                stepper.at(START + (k + 1) * HOUR);
                stepper.moment(&[series]);
                stepper.boundary();
            }
        }
        assert_eq!(stepper.fault(), None);
        let both = vike_model::events::PositionSide::Both;
        let fills = (
            stepper.engine(0).client.fills.lock().unwrap().len(),
            stepper.engine(0).position_size_of_key(symbol.into(), both),
        );
        let reads = reads.lock().unwrap().clone();
        let events = events.lock().unwrap().clone();
        (reads, events, fills)
    };
    let (by_moment, events, fills) = fold(Door::Moment);
    assert_eq!(fills, (2, 2.0), "both buys filled: the second was placed with a position open");
    let positions: Vec<f64> = by_moment.iter().map(|r| r.3).collect();
    assert_eq!(positions, [0.0; 6], "the reader bought nothing: its share is flat on every bar");
    assert!(!events.is_empty(), "the buys raised order events: {events:?}");
    assert_eq!(fold(Door::Run), (by_moment, events, fills), "the run reads as the moments do");
}

/// What a [`TradeOnPlan`] mount read: the position on every bar, and the position its fill hook was lent.
type PositionReads = Arc<std::sync::Mutex<(Vec<f64>, Vec<f64>)>>;

/// Reads its position on every bar, then places the market order its plan holds for that bar (side, size); records
/// the position each fill hook is lent.
struct TradeOnPlan {
    plan: &'static [(usize, i32, f64)],
    reads: PositionReads,
    seen: usize,
}

impl Strategy<LiveBroker<'_>> for TradeOnPlan {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        let own = vike_model::OrderBroker::symbol(broker, "BTCUSDT").expect("its own symbol");
        let position = vike_model::OrderBroker::position(broker, own);
        self.reads.lock().unwrap().0.push(position);
        if let Some(&(_, side, size)) = self.plan.iter().find(|(at, ..)| *at == self.seen) {
            let market = vike_model::OrderPlacement::Market;
            vike_model::OrderBroker::place(broker, own, "", side, size, market, false);
        }
        self.seen += 1;
    }
    fn on_fill(&mut self, broker: &mut LiveBroker, _fill: &vike_model::Fill) {
        let own = vike_model::OrderBroker::symbol(broker, "BTCUSDT").expect("its own symbol");
        let position = vike_model::OrderBroker::position(broker, own);
        self.reads.lock().unwrap().1.push(position);
    }
}

/// **A fill between two steps is read by the next step** (`StepReads::ledgers`, the mount's ledger row a step reads):
/// a paper series whose mount opens a long, reverses it, flattens it and opens it again, each order filled at the next
/// bar's open and delivered to its `on_fill` before that bar's step. Every step reads the share the fill left (the
/// account's position too: the mount is the account's one trader), bar by bar and by the run.
#[test]
fn the_step_after_a_fill_reads_the_position_the_fill_left() {
    const PLAN: &[(usize, i32, f64)] = &[(1, 1, 1.0), (3, -1, 2.0), (5, 1, 1.0), (6, 1, 0.5)];
    let fold = |door: Door| {
        let reads = PositionReads::default();
        let strategy = Box::new(TradeOnPlan { plan: PLAN, reads: Arc::clone(&reads), seen: 0 });
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount_of(Venue::Sim, "BTCUSDT", "1h", strategy)),
            ..CoreConfig::default()
        };
        let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, START);
        let series = stepper.series(
            vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
            bars_of("BTCUSDT", 8, |k| 100.0 + k as f64),
        );
        if door == Door::Run {
            stepper.run(&[series]);
        } else {
            for k in 0..8 {
                stepper.at(START + (k + 1) * HOUR);
                stepper.moment(&[series]);
                stepper.boundary();
            }
        }
        assert_eq!(stepper.fault(), None);
        reads.lock().unwrap().clone()
    };
    let (steps, fills) = fold(Door::Moment);
    assert_eq!(fills, [1.0, -1.0, 0.0, 0.5], "each fill hook is lent the position after its fill");
    assert_eq!(
        steps,
        [0.0, 0.0, 1.0, 1.0, -1.0, -1.0, 0.0, 0.5],
        "each step after a fill reads the position that fill left"
    );
    assert_eq!(fold(Door::Run), (steps, fills), "the run reads as the moments do");
}

/// **A run of several series folds as its moments do when its plain moments stop being plain**
/// (`CoreThread::fold_run_moment_plain`): two paper books, a BTCUSDT mount reading the account on every bar and an
/// ETHUSDT one that buys on its third bar (the second member's strategy buffers an order: its end and the rest of the
/// moment are the rare rest's) and whose book fills it at the next open (the second member's open makes a fill after
/// the first's took its bar). Run and bar by bar, every step reads the same account and each book makes the same fills.
/// Again with both buying on their third bar: the second member steps after the first's order was drained (its plain
/// step reads the account afresh), and the first member's open fills, the second's in the same fill scope.
#[test]
fn a_run_of_two_series_folds_as_its_moments_do_when_a_plain_moment_turns_rare() {
    let fold = |door: Door, buys: [usize; 2]| {
        let reads: Reads = Arc::default();
        let mount = |label: &'static str, symbol: &'static str, buy_on| {
            let reads = Arc::clone(&reads);
            let strategy = Box::new(ReadBuyOn { label, symbol, reads, buy_on, seen: 0 });
            let mut mount = mount_of(Venue::Sim, symbol, "1h", strategy);
            mount.controller_id = Some(label.to_string());
            mount
        };
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount("btc", "BTCUSDT", buys[0])),
            extra_mounts: vec![mount("eth", "ETHUSDT", buys[1])],
            ..CoreConfig::default()
        };
        let mut client = vike_paper::ExecutionClientPaperMulti::new();
        for symbol in ["BTCUSDT", "ETHUSDT"] {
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
            "BTCUSDT",
        );
        engine.share_sessions(vike_order_sessions::test_support::table());
        engine.set_extra_symbols(vec!["ETHUSDT".into()]);
        engine.set_tier(vike_model::AccountTier::Paper);
        let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
        let key = |symbol| {
            vike_model::SeriesKey::from_words("sim", symbol, "1h").expect("a roster venue")
        };
        let btc = stepper.series(key("BTCUSDT"), bars_of("BTCUSDT", 6, |k| 100.0 + k as f64));
        let eth =
            stepper.series(key("ETHUSDT"), bars_of("ETHUSDT", 6, |k| 200.0 + 10.0 * k as f64));
        let members = [btc, eth];
        if door == Door::Run {
            stepper.run(&members);
        } else {
            for k in 0..6 {
                stepper.at(START + (k + 1) * HOUR);
                stepper.moment(&members);
                stepper.boundary();
            }
        }
        assert_eq!(stepper.fault(), None);
        let fills = |symbol: &str| -> Vec<(i64, u64, vike_model::FillMode)> {
            let book = stepper
                .engine(0)
                .client
                .book(vike_marketdata::Symbol::new(symbol))
                .expect("a book of the symbol");
            let fills = book.fills.lock().unwrap();
            fills.iter().map(|f| (f.timestamp, f.price.to_bits(), f.mode)).collect()
        };
        let fills = [fills("BTCUSDT"), fills("ETHUSDT")];
        let reads = reads.lock().unwrap().clone();
        (reads, fills)
    };
    for buys in [[usize::MAX, 2], [2, 2]] {
        let (by_moment, fills) = fold(Door::Moment, buys);
        assert_eq!(by_moment.len(), 12, "both mounts stepped on every bar: {by_moment:?}");
        for (book, &buy_on) in fills.iter().zip(&buys) {
            let filled: &[_] = if buy_on == 2 {
                &[(START + 3 * HOUR, vike_model::FillMode::NextOpen)]
            } else {
                &[]
            };
            let got: Vec<_> = book.iter().map(|f| (f.0, f.2)).collect();
            assert_eq!(got, filled, "each buy filled once, at the fourth bar's open: {fills:?}");
        }
        assert_eq!(
            fold(Door::Run, buys),
            (by_moment, fills),
            "the run reads and fills as the moments do"
        );
    }
}

/// Records [`Reads`] on every bar and buys 1 on bars 0 and 11; each entry's fill has the CORE hold its exit (IG's row
/// refuses a reduce-only stop): the first a stop at 95, the second an adjustable stop resting at 90 that becomes a
/// stop at 102 once the price reaches 105.
struct ArmStops {
    reads: Reads,
    seen: usize,
    entries: usize,
}

impl Strategy<LiveBroker<'_>> for ArmStops {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        let (equity, position) = (vike_model::OrderBroker::equity(broker), broker.position_now().0);
        self.reads.lock().unwrap().push(("arms", bar.timestamp, equity.to_bits(), position));
        if self.seen == 0 || self.seen == 11 {
            let market = vike_model::OrderPlacement::Market;
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "", 1, 1.0, market, false);
        }
        self.seen += 1;
    }

    fn on_fill(&mut self, broker: &mut LiveBroker, fill: &vike_model::Fill) {
        if fill.side < 0 {
            return;
        }
        self.entries += 1;
        if self.entries == 1 {
            let stop = vike_model::OrderPlacement::Stop { trigger: 95.0 };
            let own = SymbolId::OWN;
            vike_model::OrderBroker::place_exit_leg(broker, own, None, "", -1, fill.size, stop);
        } else {
            let to = vike_model::OrderStopAdjustTo::Stop { stop: 102.0 };
            let adjust = vike_model::OrderStopAdjust { at: 105.0, to };
            broker.submit_stop_adjustable(-1, fill.size, 90.0, None, adjust, true);
        }
    }
}

/// **A run judges the stops the core holds as its moments do** (`CoreThread::run_bar_owes`, the gated step's word):
/// on a run whose plain steps ask P5's gate of their own bar, an [`ArmStops`] mount's stops rest through quiet bars,
/// the first fires (bar 6), none rests for four bars while the armed bit stays set, the second adjusts (bar 16), rests
/// unreached at its new level and fires (bar 19), then none rests again. Run and bar by bar (every step the rare fold,
/// `CoreThread::fold_moment_one`), every step reads the same account and the book makes the same fills.
#[test]
fn an_armed_run_judges_its_stops_as_its_moments_do() {
    // each 1h bar's (open, high, low, close): quiet unless named
    let mut ohlc = vec![(100.0, 101.0, 99.0, 100.0); 24];
    ohlc[6] = (100.0, 101.0, 94.0, 96.0);
    ohlc[16] = (100.0, 106.0, 99.0, 104.0);
    ohlc[17] = (104.0, 105.0, 103.0, 104.0);
    ohlc[18] = (104.0, 105.0, 103.0, 104.0);
    ohlc[19] = (104.0, 104.5, 101.0, 101.5);
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSD"));
    let bars: Arc<Vec<Bar>> = Arc::new(
        ohlc.iter()
            .zip(0..)
            .map(|(&(open, high, low, close), k)| Bar {
                timestamp: START + k * HOUR,
                open,
                high,
                low,
                close,
                volume: 1.0,
                symbol,
            })
            .collect(),
    );
    let fold = |door: Door| {
        let reads: Reads = Arc::default();
        let strategy = Box::new(ArmStops { reads: Arc::clone(&reads), seen: 0, entries: 0 });
        let mut client = vike_paper::ExecutionClientPaper::new(Venue::Ig, "BTCUSD", 0.0, 0.0, 0.0);
        // an IG symbol's unit, as a node states it to its paper book (unstated, the book refuses every order on it)
        let (own, unit) = (vike_marketdata::Symbol::new("BTCUSD"), Default::default());
        vike_execution::ExecutionClient::on_contract_value(&mut client, own, unit);
        let engine = vike_execution::Engine::new(
            vike_execution::Account::new(1.0, Venue::Ig, None, vike_execution::BalanceMode::Delta),
            vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
            client,
            Venue::Ig,
            "BTCUSD",
        );
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount_of(Venue::Ig, "BTCUSD", "1h", strategy)),
            ..CoreConfig::default()
        };
        let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
        let series = stepper.series(
            vike_model::SeriesKey::from_words("ig", "BTCUSD", "1h").expect("a roster venue"),
            Arc::clone(&bars),
        );
        if door == Door::Run {
            stepper.run(&[series]);
        } else {
            for k in 0..24 {
                stepper.at(START + (k + 1) * HOUR);
                stepper.moment(&[series]);
                stepper.boundary();
            }
        }
        assert_eq!(stepper.fault(), None);
        let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
        let fills: Vec<(i64, i32, u64)> =
            fills.iter().map(|f| (f.timestamp, f.side, f.price.to_bits())).collect();
        let reads = reads.lock().unwrap().clone();
        (reads, fills)
    };
    let (by_moment, fills) = fold(Door::Moment);
    assert_eq!(by_moment.len(), 24, "the mount stepped on every bar: {by_moment:?}");
    let sides: Vec<i32> = fills.iter().map(|f| f.1).collect();
    assert_eq!(sides, [1, -1, 1, -1], "two entries, each closed by its held stop: {fills:?}");
    assert!(
        (START + 6 * HOUR..=START + 7 * HOUR).contains(&fills[1].0),
        "the first stop fired on bar 6: {fills:?}"
    );
    assert!(
        (START + 19 * HOUR..=START + 20 * HOUR).contains(&fills[3].0),
        "the second fired on bar 19, at its adjusted level: {fills:?}"
    );
    assert_eq!(fold(Door::Run), (by_moment, fills), "the run reads and fills as the moments do");
}
