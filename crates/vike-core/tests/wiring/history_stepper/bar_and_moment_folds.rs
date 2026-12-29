//! The stepped core's bar fold, its boundary timer, and series, moments and history runs folding as their messages do.

use super::*;

/// Counts the bars it hears.
struct CountBars(Arc<AtomicUsize>);

impl Strategy<LiveBroker<'_>> for CountBars {
    fn on_bar(&mut self, _broker: &mut LiveBroker, _bar: &Bar) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn a_stepped_core_folds_every_bar_on_the_history_clock() {
    let heard = Arc::new(AtomicUsize::new(0));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount_of(
            vike_model::Venue::Sim,
            "BTCUSDT",
            "1h",
            Box::new(CountBars(Arc::clone(&heard))),
        )),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), config, START);
    for k in 0..5 {
        let close = START + (k + 1) * HOUR;
        stepper.at(close);
        stepper.send(bar_close(k));
        stepper.boundary();
        assert_eq!(stepper.engine(0).now_ms, close, "the message is stamped by the history clock");
    }
    assert_eq!(
        heard.load(Ordering::Relaxed),
        5,
        "the mount heard every bar, on the calling thread"
    );
    assert_eq!(stepper.next_deadline(), None, "nothing armed, nothing held");
    assert_eq!(stepper.fault(), None);
    let snap = stepper.finish();
    assert!(
        snap.recent_events.is_empty(),
        "the recent-events ring is off: {:?}",
        snap.recent_events
    );
    assert_eq!(snap.fault, None);
}

/// The risk clock is armed at `new` on the history clock, and a boundary at its deadline runs it and re-arms it one
/// cadence on: the stepper reaches a timer with no waker thread.
#[test]
fn a_boundary_timer_is_reached_through_next_deadline() {
    let config = CoreConfig {
        price_only: Some(PriceOnlyConfig {
            venues: Default::default(),
            sweep_interval: Duration::from_secs(30),
            max_price_age: Duration::from_secs(60),
            price_source: Default::default(),
        }),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), config, START);
    assert_eq!(stepper.next_deadline(), Some(START + 30_000));
    stepper.at(START + 30_000);
    stepper.boundary();
    assert_eq!(stepper.next_deadline(), Some(START + 60_000));
    assert_eq!(stepper.fault(), None);
}

/// What a strategy reads on each bar: its index, the history's length, the bar's open time, close and symbol.
type Heard = Vec<(usize, usize, i64, u64, String)>;

/// Records what it reads on each bar.
struct ReadBars(Arc<std::sync::Mutex<Heard>>);

impl Strategy<LiveBroker<'_>> for ReadBars {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        let history = vike_model::OrderBroker::bars(broker, SymbolId::OWN);
        assert_eq!(history.last(), Some(bar), "the history ends with the bar");
        let symbol = bar.symbol.map(|s| s.to_string()).unwrap_or_default();
        let row = (broker.index, history.len(), bar.timestamp, bar.close.to_bits(), symbol);
        self.0.lock().unwrap().push(row);
    }
}

/// A series filed with `series` and folded with `moment`, or by the history run, reads its source in place and folds
/// as the same bars sent as messages do: every step reads the same history, and the published series is the source
/// itself, not a copy.
#[test]
fn a_series_read_in_place_folds_as_its_messages_do() {
    let run = |door: Door| {
        let heard = Arc::new(std::sync::Mutex::new(Heard::new()));
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount_of(
                vike_model::Venue::Sim,
                "BTCUSDT",
                "1h",
                Box::new(ReadBars(Arc::clone(&heard))),
            )),
            ..CoreConfig::default()
        };
        let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), config, START);
        let source = Arc::new(source_bars(6));
        let series = (door != Door::Messages).then(|| {
            stepper.series(
                vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
                Arc::clone(&source),
            )
        });
        match series {
            Some(series) if door == Door::Run => stepper.run(&[series]),
            _ => {
                for (k, bar) in source.iter().enumerate() {
                    stepper.at(bar.timestamp + HOUR);
                    match series {
                        Some(series) => stepper.moment(&[series]),
                        None => stepper.send(Ingest::BarClose(BarUpdate {
                            venue: vike_model::Venue::Sim,
                            symbol: "BTCUSDT".into(),
                            interval: vike_marketdata::test_support::bar_interval("1h"),
                            bar: bar.clone(),
                            sides: None,
                            lane: vike_execution::SeriesLaneNo::NONE,
                        })),
                    }
                    stepper.boundary();
                    assert_eq!(
                        stepper.engine(0).now_ms,
                        bar.timestamp + HOUR,
                        "bar {k} on the history clock"
                    );
                }
            }
        }
        let last = source.last().map(|b| b.timestamp + HOUR);
        assert_eq!(
            Some(stepper.engine(0).now_ms),
            last,
            "the last bar's close on the history clock"
        );
        let snap = stepper.finish();
        let key = vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a series");
        let published = Arc::clone(&snap.bars[&key].closed);
        let heard = heard.lock().unwrap().clone();
        (heard, published, source)
    };
    let (by_message, sent, _) = run(Door::Messages);
    assert_eq!(by_message.len(), 6, "every bar stepped the mount");
    for door in [Door::Moment, Door::Run] {
        let (in_place, read, source) = run(door);
        assert_eq!(in_place, by_message, "the same reads, bar for bar");
        assert_eq!(*read, *sent, "the same published series");
        assert!(
            Arc::ptr_eq(&read, &source),
            "the published series IS the source: no bar was copied"
        );
    }
}

/// A moment of two series, each filed in place and heard by its own mount, folds as the same bars sent as one
/// message each, in the moment's order, bar by bar (`moment`) and by the history run alike: every step reads the same
/// history, and each published series is its source.
#[test]
fn a_moment_of_two_series_folds_as_their_bar_messages_do() {
    let btc = Arc::new(source_bars(6));
    let eth_symbol = Some(vike_marketdata::Symbol::new("ETHUSDT"));
    let eth: Arc<Vec<Bar>> = Arc::new(
        btc.iter().map(|b| Bar { close: b.close * 2.0, symbol: eth_symbol, ..b.clone() }).collect(),
    );
    let run = |door: Door| {
        let heard = [(); 2].map(|()| Arc::new(std::sync::Mutex::new(Heard::new())));
        let mount = |symbol: &str, k: usize| {
            mount_of(
                vike_model::Venue::Sim,
                symbol,
                "1h",
                Box::new(ReadBars(Arc::clone(&heard[k]))),
            )
        };
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount("BTCUSDT", 0)),
            extra_mounts: vec![mount("ETHUSDT", 1)],
            ..CoreConfig::default()
        };
        let mut engine = sim_engine();
        engine.push_extra_symbol("ETHUSDT".into());
        let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
        let members = (door != Door::Messages).then(|| {
            [
                stepper.series(
                    vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h")
                        .expect("a roster venue"),
                    Arc::clone(&btc),
                ),
                stepper.series(
                    vike_model::SeriesKey::from_words("sim", "ETHUSDT", "1h")
                        .expect("a roster venue"),
                    Arc::clone(&eth),
                ),
            ]
        });
        match members {
            Some(members) if door == Door::Run => stepper.run(&members),
            _ => {
                for (k, bar) in btc.iter().enumerate() {
                    stepper.at(bar.timestamp + HOUR);
                    match members {
                        Some(members) => stepper.moment(&members),
                        None => {
                            for (symbol, bar) in [("BTCUSDT", bar), ("ETHUSDT", &eth[k])] {
                                stepper.send(Ingest::BarClose(BarUpdate {
                                    venue: vike_model::Venue::Sim,
                                    symbol: symbol.into(),
                                    interval: vike_marketdata::test_support::bar_interval("1h"),
                                    bar: bar.clone(),
                                    sides: None,
                                    lane: vike_execution::SeriesLaneNo::NONE,
                                }));
                            }
                        }
                    }
                    stepper.boundary();
                }
            }
        }
        assert_eq!(stepper.fault(), None);
        let snap = stepper.finish();
        let published = |symbol: &str| {
            let key = vike_model::SeriesKey::from_words("sim", symbol, "1h").expect("a series");
            Arc::clone(&snap.bars[&key].closed)
        };
        let heard = heard.each_ref().map(|h| h.lock().unwrap().clone());
        (heard, [published("BTCUSDT"), published("ETHUSDT")])
    };
    let (by_message, sent) = run(Door::Messages);
    assert_eq!(by_message[0].len(), 6, "every bar stepped the BTCUSDT mount");
    assert_eq!(by_message[1].len(), 6, "every bar stepped the ETHUSDT mount");
    for door in [Door::Moment, Door::Run] {
        let (in_place, read) = run(door);
        assert_eq!(in_place, by_message, "the same reads, mount for mount and bar for bar");
        assert_eq!(read, sent, "the same published series");
        assert!(
            Arc::ptr_eq(&read[0], &btc) && Arc::ptr_eq(&read[1], &eth),
            "each published series IS its source"
        );
    }
}

/// **A history run folds as its moments do, the rare phases included**: the members named out of rank order (the
/// ETHUSDT mount's series first), a `fill = "close"` mount on BTCUSDT that buys on its first bar (the moment's tail,
/// P7), a mount on ETHUSDT that buys at the next open (P1), and a second interval of BTCUSDT closing with the first
/// (`60m` beside `1h`: its paper book takes the first-ranked's bar alone, P1). Every step reads the same account as
/// bar by bar, and each book made the same fills.
#[test]
fn a_history_run_folds_as_its_moments_do() {
    let fold = |door: Door| {
        let reads: Reads = Arc::default();
        let mount = |label: &'static str, symbol: &str, interval: &str, buy| {
            let strategy = Box::new(ReadAccount { label, reads: Arc::clone(&reads), buy });
            let mut mount = mount_of(Venue::Sim, symbol, interval, strategy);
            mount.controller_id = Some(label.to_string());
            mount
        };
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount("btc", "BTCUSDT", "1h", true)),
            extra_mounts: vec![
                mount("eth", "ETHUSDT", "1h", true),
                mount("btc60", "BTCUSDT", "60m", false),
            ],
            mount_fills_at_close: [vike_model::MountId::new("btc")].into_iter().collect(),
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
        let key = |symbol, interval| {
            vike_model::SeriesKey::from_words("sim", symbol, interval).expect("a roster venue")
        };
        let eth = stepper
            .series(key("ETHUSDT", "1h"), bars_of("ETHUSDT", 4, |k| 200.0 + 10.0 * k as f64));
        let btc = stepper.series(key("BTCUSDT", "1h"), bars_of("BTCUSDT", 4, |k| 100.0 + k as f64));
        let btc60 =
            stepper.series(key("BTCUSDT", "60m"), bars_of("BTCUSDT", 4, |k| 100.0 + k as f64));
        let members = [eth, btc60, btc];
        if door == Door::Run {
            stepper.run(&members);
        } else {
            for k in 0..4 {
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
    let (by_moment, fills) = fold(Door::Moment);
    assert_eq!(by_moment.len(), 12, "every mount stepped on every bar: {by_moment:?}");
    assert_eq!((fills[0].len(), fills[1].len()), (1, 1), "each buy filled once: {fills:?}");
    assert_eq!(fills[0][0].2, vike_model::FillMode::Close, "BTCUSDT's at its bar's close");
    assert_eq!(fills[1][0].2, vike_model::FillMode::NextOpen, "ETHUSDT's at the next open");
    assert_eq!(fold(Door::Run), (by_moment, fills), "the run reads and fills as the moments do");
}

/// A run's members close at one instant at every step, as a moment's do, while none has another interval of its
/// symbol filed beside it (a run beside one steps at each close: `detail_runs`).
#[test]
#[should_panic(expected = "a moment's members close at one instant")]
fn a_history_run_refuses_members_closing_apart() {
    let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), CoreConfig::default(), START);
    let hourly = stepper.series(
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
        bars_of("BTCUSDT", 2, |k| 100.0 + k as f64),
    );
    let four_hourly = stepper.series(
        vike_model::SeriesKey::from_words("sim", "ETHUSDT", "4h").expect("a roster venue"),
        bars_of("ETHUSDT", 2, |k| 100.0 + k as f64),
    );
    stepper.run(&[hourly, four_hourly]);
}

/// Arms a trailing sell stop, trail 5, on its first bar, then does nothing.
struct ArmTrailing(bool);

impl Strategy<LiveBroker<'_>> for ArmTrailing {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if !std::mem::replace(&mut self.0, true) {
            broker.submit_trailing(-1, 1.0, 5.0);
        }
    }
}

/// **Two series of one width are ONE bar of prices to an arm** (audit row R20): BTCUSDT "1h" and "60m" hold the same
/// bars, and the moment judges the trailing stop armed at 100 (trail 5) on the one its paper book takes. Bar 1
/// (105 / 110 / 104 / 108) only ratchets it to 110; judged again on the 60m copy, its prior extreme 110 put the stop
/// at 105 above that bar's own low and fired it on its own new high. It fires on bar 2 (low 100), by the moment door
/// and by the history run alike.
#[test]
fn equal_interval_copies_of_a_bar_judge_an_arm_once() {
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    let bar = |k: i64, o, h, l, c| Bar { symbol, ..Bar::ohlcv(START + k * HOUR, o, h, l, c, 1.0) };
    let bars = Arc::new(vec![
        bar(0, 100.0, 101.0, 99.0, 100.0),
        bar(1, 105.0, 110.0, 104.0, 108.0),
        bar(2, 108.0, 108.0, 100.0, 101.0),
    ]);
    let fold = |door: Door| {
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount_of(Venue::Sim, "BTCUSDT", "1h", Box::new(ArmTrailing(false)))),
            ..CoreConfig::default()
        };
        let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), config, START);
        let key = |interval| {
            vike_model::SeriesKey::from_words("sim", "BTCUSDT", interval).expect("a roster venue")
        };
        let members = [
            stepper.series(key("1h"), Arc::clone(&bars)),
            stepper.series(key("60m"), Arc::clone(&bars)),
        ];
        let mut fired = Vec::new();
        if door == Door::Run {
            stepper.run(&members);
        } else {
            for k in 0..3 {
                stepper.at(START + (k + 1) * HOUR);
                stepper.moment(&members);
                stepper.boundary();
                fired.push(stepper.engine(0).client.submissions.len());
            }
        }
        assert_eq!(stepper.fault(), None);
        let client = &stepper.engine(0).client;
        let sent: Vec<(i32, u64, i64)> =
            client.submissions.iter().map(|s| (s.side, s.qty.to_bits(), s.timestamp)).collect();
        (fired, sent)
    };
    let (fired, by_moment) = fold(Door::Moment);
    assert_eq!(fired, [0, 0, 1], "the stop fires once, on bar 2: {by_moment:?}");
    assert_eq!(fold(Door::Run).1, by_moment, "the run fires it where the moments do");
}

/// What one window's run left: each step's read of the account, the fills (time, price bits), the published series and
/// the equity's bits.
type WindowRun = (Vec<(&'static str, i64, u64, f64)>, Vec<(i64, u64)>, Arc<Vec<Bar>>, u64);

/// The history run of a paper core whose BTCUSDT 1h mount buys 1 on its first bar, over the series `file` files.
fn run_window(
    file: impl FnOnce(
        &mut CoreStepper<vike_paper::ExecutionClientPaper>,
        vike_model::SeriesKey,
    ) -> vike_core::history::SeriesId,
) -> WindowRun {
    let reads: Reads = Arc::default();
    let account = ReadAccount { label: "btc", reads: Arc::clone(&reads), buy: true };
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount_of(Venue::Sim, "BTCUSDT", "1h", Box::new(account))),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, START);
    let key = vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue");
    let series = file(&mut stepper, key);
    stepper.run(&[series]);
    assert_eq!(stepper.fault(), None);
    let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
    let fills = fills.iter().map(|f| (f.timestamp, f.price.to_bits())).collect();
    let snap = stepper.finish();
    let reads = reads.lock().unwrap().clone();
    (reads, fills, Arc::clone(&snap.bars[&key].closed), snap.portfolio.equity.to_bits())
}

/// **Walk-forward windows run on the core from ONE loaded series** (`CoreStepper::series_view`): an in-sample window
/// and the out-of-sample one after it, each a view of one shared series (`vike_marketdata::BarSeriesShared::slice`, as
/// the simulator's walk-forward cuts them), run on a stepper each, fold as the same bars loaded apart
/// (`CoreStepper::series` over a buffer of each window's own): every step's reads, the fills, the published series and
/// the equity. A view of the whole series is filed in place: its published series is the loaded one, no bar copied.
#[test]
fn windows_of_one_shared_series_fold_as_two_separate_loads() {
    let loaded = vike_marketdata::BarSeriesShared::from(source_bars(12));
    for window in [0..8, 8..12] {
        let viewed =
            run_window(|stepper, key| stepper.series_view(key, loaded.slice(window.clone())));
        let apart = run_window(|stepper, key| {
            stepper.series(key, Arc::new(source_bars(12)[window.clone()].to_vec()))
        });
        assert_eq!(viewed, apart, "window {window:?}: the view folds as its own load");
        let (reads, fills, published, _) = viewed;
        assert_eq!(reads.len(), window.len(), "window {window:?}: a step per bar, none before it");
        assert_eq!(reads[0].1, START + window.start as i64 * HOUR, "the window's first bar first");
        assert!(!fills.is_empty(), "window {window:?}: the buy filled");
        assert_eq!(*published, loaded[window.clone()], "window {window:?}: its bars alone");
    }
    let (_, _, published, _) = run_window(|stepper, key| stepper.series_view(key, loaded.clone()));
    assert_eq!(
        published.as_ptr(),
        loaded.as_ptr(),
        "the whole view is the loaded series: no bar copied"
    );
}
