//! A moment's paper books: every mount reads the marked account, the fill modes, and when `after_fill` runs.

use super::*;
use vike_order_sessions::OrderSessions;

/// **A moment marks every member before any mount steps, ranks its members and reuses one equity.** A long ETHUSDT
/// position, a BTCUSDT mount (slot 0) and an ETHUSDT one (slot 1): the BTCUSDT mount steps first, whatever order
/// the door names the series in (decision 0300's slot rule), and already reads ETHUSDT at THIS close, as the
/// simulator's decision does; both mounts read the one equity of the moment. Folded one bar after another, the
/// first mount read ETHUSDT's previous close.
#[test]
fn every_mount_of_a_moment_reads_the_account_with_every_close_marked() {
    let reads: Reads = Arc::default();
    let reader = |label| Box::new(ReadAccount { label, reads: Arc::clone(&reads), buy: false });
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount_of(vike_model::Venue::Sim, "BTCUSDT", "1h", reader("btc"))),
        extra_mounts: vec![mount_of(vike_model::Venue::Sim, "ETHUSDT", "1h", reader("eth"))],
        ..CoreConfig::default()
    };
    let mut engine = sim_engine();
    engine.push_extra_symbol("ETHUSDT".into());
    let eth_key = (
        vike_model::InstrumentKey::new(vike_model::Venue::Sim, "ETHUSDT"),
        vike_model::events::PositionSide::Both,
    );
    let held = vike_execution::PositionEntry {
        size: 1.0,
        average_price: 100.0,
        ..vike_execution::PositionEntry::default()
    };
    engine.account.positions.insert(eth_key, held);
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
    let eth_close = |k: i64| 200.0 + 10.0 * k as f64;
    let btc = stepper.series(
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
        bars_of("BTCUSDT", 4, |k| 100.0 + k as f64),
    );
    let eth = stepper.series(
        vike_model::SeriesKey::from_words("sim", "ETHUSDT", "1h").expect("a roster venue"),
        bars_of("ETHUSDT", 4, eth_close),
    );
    for k in 0..4 {
        stepper.at(START + (k + 1) * HOUR);
        // named ETHUSDT first: the moment ranks its members itself
        stepper.moment(&[eth, btc]);
        stepper.boundary();
    }
    assert_eq!(stepper.fault(), None);
    let reads = reads.lock().unwrap().clone();
    assert_eq!(reads.len(), 8, "both mounts stepped on every bar: {reads:?}");
    for (k, pair) in reads.chunks(2).enumerate() {
        let k = k as i64;
        assert_eq!(
            (pair[0].0, pair[1].0),
            ("btc", "eth"),
            "the BTCUSDT mount steps first at bar {k}"
        );
        assert_eq!(pair[0].2, pair[1].2, "one equity for the moment's two steps at bar {k}");
        let equity = f64::from_bits(pair[0].2);
        let want = 10_000.0 + (eth_close(k) - 100.0);
        assert!((equity - want).abs() < 1e-9, "bar {k}: ETHUSDT at this close, {equity} != {want}");
    }
}

/// **A moment's paper book takes ONE bar of a symbol, the shortest interval's** (decision 0307 item 9, a defect): a
/// 4h bar beside a 1h one of the same symbol closing with it fills nothing, because its range spans prices from
/// before an order placed inside it. Both still mark and reach their mounts.
#[test]
fn a_moments_paper_book_takes_only_the_shortest_interval_of_a_symbol() {
    let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), CoreConfig::default(), START);
    let hourly = stepper.series(
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
        bars_of("BTCUSDT", 4, |k| 100.0 + k as f64),
    );
    let four = Bar { timestamp: START, close: 103.0, ..source_bars(1)[0].clone() };
    let four_hourly = stepper.series(
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", "4h").expect("a roster venue"),
        Arc::new(vec![four]),
    );
    for k in 0..4 {
        stepper.at(START + (k + 1) * HOUR);
        if k < 3 {
            stepper.moment(&[hourly]);
        } else {
            stepper.moment(&[four_hourly, hourly]);
        }
        stepper.boundary();
    }
    assert_eq!(stepper.fault(), None);
    let handed: Vec<i64> = stepper.engine(0).client.bars.iter().map(|b| b.timestamp).collect();
    assert_eq!(
        handed,
        (0..4).map(|k| START + k * HOUR).collect::<Vec<_>>(),
        "the 1h bars alone reach the book"
    );
}

/// Arms a sell stop at 95 on its first bar, then does nothing.
struct ArmStop(bool);

impl Strategy<LiveBroker<'_>> for ArmStop {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if !std::mem::replace(&mut self.0, true) {
            broker.submit_stop(-1, 1.0, 95.0);
        }
    }
}

/// BTCUSDT's 1h bars from `start` (high 101, close at the open), and the 4h one opened at hour 0 (low 90): a sell stop
/// at 95 armed after the first 1h bar (low 90) meets lows of 98, 97 and 99 up to hour 4, and 94 in the 04–05 bar.
fn stop_bars(start: i64) -> (Arc<Vec<Bar>>, Bar) {
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    let bar = |k: i64, open: f64, low: f64| Bar {
        symbol,
        ..Bar::ohlcv(start + k * HOUR, open, 101.0, low, open, 1.0)
    };
    let hourly =
        [(0, 100.0, 90.0), (1, 100.0, 98.0), (2, 100.0, 97.0), (3, 100.0, 99.0), (4, 99.0, 94.0)];
    (
        Arc::new(hourly.iter().map(|&(k, open, low)| bar(k, open, low)).collect()),
        bar(0, 100.0, 90.0),
    )
}

/// A stepper from `start` mounting [`ArmStop`] on BTCUSDT 1h and a reader on BTCUSDT 4h (whose steps land in `reads`).
fn stop_stepper(
    reads: &Reads,
    start: i64,
) -> CoreStepper<vike_execution::testing::RecordingClient<OrderSessions>> {
    let mut stop = mount_of(Venue::Sim, "BTCUSDT", "1h", Box::new(ArmStop(false)));
    stop.controller_id = Some("stop".to_string());
    let reader = Box::new(ReadAccount { label: "4h", reads: Arc::clone(reads), buy: false });
    let mut four = mount_of(Venue::Sim, "BTCUSDT", "4h", reader);
    four.controller_id = Some("four".to_string());
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(stop),
        extra_mounts: vec![four],
        ..CoreConfig::default()
    };
    CoreStepper::new(sim_engine(), Vec::new(), config, start)
}

/// BTCUSDT's series of `interval`, as a test files it.
fn btc(interval: &str) -> vike_model::SeriesKey {
    vike_model::SeriesKey::from_words("sim", "BTCUSDT", interval).expect("a roster venue")
}

/// **A moment's arms are judged on the bar its paper book takes, the shortest interval's** (decision 0307 item 9, audit
/// row R20): a 4h bar beside a 1h one of the same symbol closing with it fires no arm, because its range spans prices
/// from before an arm placed inside it, while the 4h mount still steps on it. The stop armed at hour 1 fires at hour 5,
/// on the first 1h bar through it, as the simulator's 1h run fires it.
#[test]
fn a_moments_arms_are_judged_on_the_shortest_interval_of_a_symbol() {
    let reads: Reads = Arc::default();
    let mut stepper = stop_stepper(&reads, START);
    let (hourly_bars, four_bar) = stop_bars(START);
    let hourly = stepper.series(btc("1h"), hourly_bars);
    let four_hourly = stepper.series(btc("4h"), Arc::new(vec![four_bar]));
    let mut fired = Vec::new();
    for k in 0..5 {
        stepper.at(START + (k + 1) * HOUR);
        if k == 3 {
            stepper.moment(&[four_hourly, hourly]);
        } else {
            stepper.moment(&[hourly]);
        }
        stepper.boundary();
        fired.push(stepper.engine(0).client.submissions.len());
    }
    assert_eq!(stepper.fault(), None);
    assert_eq!(fired, [0, 0, 0, 0, 1], "the stop fires on the 04–05 1h bar, never on the 4h one");
    assert_eq!(stepper.engine(0).client.submissions[0].side, -1, "the stop's sell");
    let stepped: Vec<(&str, i64)> = reads.lock().unwrap().iter().map(|r| (r.0, r.1)).collect();
    assert_eq!(stepped, [("4h", START)], "the 4h mount still steps on its bar");
}

/// **A longer bar that folds ALONE is input-only while a shorter interval of its symbol is filed** (decision 0307 item
/// 9, amended 2026-12-09): the paper book is the shortest interval FILED, not the shortest in the moment. With the 1h
/// bar of 03–04 missing, the 4h bar's moment holds it alone, in a backtest (the moment door) and live (a bar message
/// each: the moment waits for the 1h bar and goes at its timeout). The paper book takes no 4h bar and its range (low 90,
/// before the arm) fires no arm: the stop fires on the 04–05 1h bar, and the 4h mount still steps on its bar.
#[test]
fn a_longer_bar_alone_is_input_only_while_a_shorter_interval_is_filed() {
    // the 4h bar on its UTC grid, where a live moment expects it
    let start = START - START.rem_euclid(4 * HOUR);
    let (hourly_bars, four_bar) = stop_bars(start);
    let hourly_bars: Vec<Bar> =
        hourly_bars.iter().filter(|b| b.timestamp != start + 3 * HOUR).cloned().collect();
    for door in [Door::Moment, Door::Messages] {
        let label = if door == Door::Moment { "backtest" } else { "live" };
        let reads: Reads = Arc::default();
        let mut stepper = stop_stepper(&reads, start);
        let series = (door == Door::Moment).then(|| {
            let hourly = stepper.series(btc("1h"), Arc::new(hourly_bars.clone()));
            (hourly, stepper.series(btc("4h"), Arc::new(vec![four_bar.clone()])))
        });
        let mut hourly = hourly_bars.iter();
        let mut fired = Vec::new();
        for k in 0..5 {
            let close = start + (k + 1) * HOUR;
            stepper.at(close);
            let (interval, bar) = match k {
                3 => ("4h", &four_bar),
                _ => ("1h", hourly.next().expect("a 1h bar but the missing one")),
            };
            match series {
                Some((h, f)) => stepper.moment(&[if k == 3 { f } else { h }]),
                None => stepper.send(Ingest::BarClose(BarUpdate {
                    venue: Venue::Sim,
                    symbol: "BTCUSDT".into(),
                    interval: vike_marketdata::test_support::bar_interval(interval),
                    bar: Bar { symbol: None, ..bar.clone() },
                    sides: None,
                    lane: vike_execution::SeriesLaneNo::NONE,
                })),
            }
            stepper.boundary();
            while let Some(due) = stepper.next_deadline().filter(|&due| due < close + HOUR) {
                stepper.at(due);
                stepper.boundary();
            }
            fired.push(stepper.engine(0).client.submissions.len());
        }
        assert_eq!(stepper.fault(), None, "{label}");
        assert_eq!(fired, [0, 0, 0, 0, 1], "{label}: the stop fires on the 04–05 1h bar alone");
        let handed: Vec<i64> = stepper.engine(0).client.bars.iter().map(|b| b.timestamp).collect();
        let hours = [0, 1, 2, 4].map(|k| start + k * HOUR);
        assert_eq!(handed, hours, "{label}: the 1h bars alone reach the book");
        let stepped: Vec<(&str, i64)> = reads.lock().unwrap().iter().map(|r| (r.0, r.1)).collect();
        assert_eq!(stepped, [("4h", start)], "{label}: the 4h mount still steps on its bar");
    }
}

/// **A close fill of a mount on a longer bar that folded alone is stamped at its moment's close** (decision 0307 item
/// 9): its paper book took no 4h bar, so the 4h mount's buy at its bar's close fills at the close of the last bar the
/// book has (the 02–03 1h bar's 100; the 03–04 one is missing, so it does not exist at this moment), stamped at hour 4,
/// never at the end of that older bar.
#[test]
fn a_close_fill_on_a_longer_bar_alone_is_stamped_at_its_moments_close() {
    let start = START - START.rem_euclid(4 * HOUR);
    let (hourly_bars, four_bar) = stop_bars(start);
    let reader = Box::new(ReadAccount { label: "4h", reads: Reads::default(), buy: true });
    let mut four = mount_of(Venue::Sim, "BTCUSDT", "4h", reader);
    four.controller_id = Some("four".to_string());
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(four),
        mount_fills_at_close: [vike_model::MountId::new("four")].into_iter().collect(),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, start);
    let hourly = stepper.series(btc("1h"), Arc::new(hourly_bars[..3].to_vec()));
    let four_hourly = stepper.series(btc("4h"), Arc::new(vec![Bar { close: 99.5, ..four_bar }]));
    for k in 0..4 {
        stepper.at(start + (k + 1) * HOUR);
        stepper.moment(&[if k == 3 { four_hourly } else { hourly }]);
        stepper.boundary();
    }
    assert_eq!(stepper.fault(), None);
    let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
    let fills: Vec<_> = fills.iter().map(|f| (f.mode, f.timestamp, f.price)).collect();
    assert_eq!(fills, [(vike_model::FillMode::Close, start + 4 * HOUR, 100.0)]);
}

/// **A history core's `fill = "close"` mount fills at its bar's close on an engine nobody told its tier** (a
/// backtest's: `CoreThread::closes_on_paper` opens for a history core), and that engine still books NO paper funding
/// with funding charged and rates fed: the paper tier gates the funding-rate lane, and it stays untold (a backtest's
/// funding comes in as a stored schedule, `funding.rs`). The same run on an engine
/// told `paper` books the rate on the position the close fill opened.
#[test]
fn a_history_close_fill_needs_no_told_tier_and_the_untold_engine_books_no_funding() {
    let run = |told: bool| {
        let reader = Box::new(ReadAccount { label: "btc", reads: Reads::default(), buy: true });
        let mut mount = mount_of(Venue::Sim, "BTCUSDT", "1h", reader);
        mount.controller_id = Some("btc".to_string());
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(mount),
            mount_fills_at_close: [vike_model::MountId::new("btc")].into_iter().collect(),
            charge_paper_funding: true,
            ..CoreConfig::default()
        };
        let mut engine = untold_engine();
        if told {
            engine.set_tier(vike_model::AccountTier::Paper);
        }
        let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
        let hourly = stepper.series(btc("1h"), bars_of("BTCUSDT", 4, |k| 100.0 + k as f64));
        for k in 0..4 {
            stepper.at(START + (k + 1) * HOUR);
            stepper.moment(&[hourly]);
            stepper.boundary();
        }
        // a rate for a settlement, then the venue's roll past it: a paper engine books it at once
        for next in [START + 5 * HOUR, START + 13 * HOUR] {
            let funding = vike_marketdata::FundingRate {
                timestamp: START + 4 * HOUR,
                symbol: "BTCUSDT".to_string(),
                rate: 0.001,
                interval_ms: None,
                next_timestamp: Some(next),
                predicted: None,
                price: Some(100.0),
            };
            let symbol = vike_marketdata::Symbol::new("BTCUSDT");
            let update = vike_execution::FundingRateUpdate { venue: Venue::Sim, symbol, funding };
            stepper.send(Ingest::FundingRate(Box::new(update)));
        }
        assert_eq!(stepper.fault(), None);
        let engine = stepper.engine(0);
        let fills = engine.client.fills.lock().unwrap().clone();
        let fills: Vec<_> = fills.iter().map(|f| (f.mode, f.timestamp, f.price)).collect();
        (fills, engine.stated_tier(), engine.account.funding_paid, engine.funding_clocks().len())
    };
    let first_close = [(vike_model::FillMode::Close, START + HOUR, 100.0)];
    let (fills, tier, paid, clocks) = run(false);
    assert_eq!(fills, first_close, "the first bar's buy, at that bar's close");
    assert_eq!(tier, None, "the engine is still told no tier");
    assert_eq!((paid, clocks), (0.0, 0), "no funding clock and no funding booked");
    let (fills, tier, paid, _) = run(true);
    assert_eq!(fills, first_close, "the same fill on an engine told paper");
    assert_eq!(tier, Some(vike_model::AccountTier::Paper));
    // a long pays (`funding_paid` < 0): 1 lot × the stated price 100 × the rate 0.001
    assert!((paid + 0.1).abs() < 1e-9, "the same rates charge a told paper engine's long: {paid}");
}

/// `paper_engine`'s engine told no tier, as a backtest's is (`crates/vike-backtest/src/run/core_route.rs`'s `drive`).
pub(super) fn untold_engine() -> vike_execution::Engine<vike_paper::ExecutionClientPaper> {
    let mut engine = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        vike_paper::ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.0, 0.0),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine
}

/// Buys 1 on its first bar and rebalances its own symbol to -1 % of its equity on its third: a long flipped short,
/// two children of one rebalance (the reduction, then the release's increase).
struct Flip(usize);

impl Strategy<LiveBroker<'_>> for Flip {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        let own =
            vike_model::OrderBroker::symbol(broker, "BTCUSDT").expect("the mount's own symbol");
        match self.0 {
            0 => {
                let market = vike_model::OrderPlacement::Market;
                vike_model::OrderBroker::place(broker, own, "seed", 1, 1.0, market, false);
            }
            2 => {
                let options = vike_model::RebalanceOptions::default();
                vike_model::OrderBroker::rebalance(broker, "rb", &[(own, -0.01)], options);
            }
            _ => {}
        }
        self.0 += 1;
    }
}

/// Mount `btc` running [`Flip`] on a history core whose engine is told no tier, over six 1h BTCUSDT bars that open at
/// 100 and close at `100 + k`; with `close`, the mount declares `fill = "close"`. Every fill its book made, in order,
/// as `(side, mode, stamp, price)`.
fn flip_fills(close: bool) -> Vec<(i32, vike_model::FillMode, i64, f64)> {
    let mut mount = mount_of(Venue::Sim, "BTCUSDT", "1h", Box::new(Flip(0)));
    mount.controller_id = Some("btc".to_string());
    let closes = if close { vec![vike_model::MountId::new("btc")] } else { Vec::new() };
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        mount_fills_at_close: closes.into_iter().collect(),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(untold_engine(), Vec::new(), config, START);
    let hourly = stepper.series(btc("1h"), bars_of("BTCUSDT", 6, |k| 100.0 + k as f64));
    for k in 0..6 {
        stepper.at(START + (k + 1) * HOUR);
        stepper.moment(&[hourly]);
        stepper.boundary();
    }
    assert_eq!(stepper.fault(), None);
    assert_eq!(stepper.engine(0).stated_tier(), None, "PREMISE: the engine is told no tier");
    let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
    fills.iter().map(|f| (f.side, f.mode, f.timestamp, f.price)).collect()
}

/// **A history core's `fill = "close"` mount's rebalance children fill at the close of the bar it was decided on**, as
/// its own orders do (`CoreThread::closes_on_paper` and the rebalance's book hand-over ask one question): the
/// reduction and the release after it both at bar 2's close (102), stamped at its end, on an engine told no tier.
#[test]
fn a_history_close_mounts_rebalance_children_fill_at_its_decision_bars_close() {
    use vike_model::FillMode::Close;
    let fills = flip_fills(true);
    let children = [(-1, Close, START + 3 * HOUR, 102.0), (-1, Close, START + 3 * HOUR, 102.0)];
    assert_eq!(fills, [[(1, Close, START + HOUR, 100.0)].as_slice(), &children].concat());
}

/// **A history core's release fills at the open its reductions filled at** (spec §3.4), not one bar late, on an
/// engine told no tier: the reduction meets bar 3's open (the next after the decision on bar 2), and the increase the
/// boundary then releases is handed to the book to meet that same open.
#[test]
fn a_history_release_fills_at_the_open_its_reductions_filled_at() {
    use vike_model::FillMode::NextOpen;
    let fills = flip_fills(false);
    let children =
        [(-1, NextOpen, START + 3 * HOUR, 100.0), (-1, NextOpen, START + 3 * HOUR, 100.0)];
    assert_eq!(fills, [[(1, NextOpen, START + HOUR, 100.0)].as_slice(), &children].concat());
}

/// Arms a sell stop at 95 on its bar that opens at `.0`, then does nothing.
struct ArmStopAt(i64);

impl Strategy<LiveBroker<'_>> for ArmStopAt {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        if bar.timestamp == self.0 {
            broker.submit_stop(-1, 1.0, 95.0);
        }
    }
}

const MINUTE: i64 = 60_000;

/// BTCUSDT's twenty 1m bars from `start` (12:00 to 12:20, close 100, the 12:03 one's low 90, the rest's 98) and the
/// `1000t` bar over them (opened at 12:00, low 90, closing at `close`), whose last trade is at 12:19:59.9.
fn minute_and_count_bars(start: i64, close: f64) -> (Arc<Vec<Bar>>, Bar, i64) {
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    let minute = |k: i64| Bar {
        symbol,
        ..Bar::ohlcv(start + k * MINUTE, 100.0, 101.0, if k == 3 { 90.0 } else { 98.0 }, 100.0, 1.0)
    };
    let count = Bar { symbol, ..Bar::ohlcv(start, 100.0, 101.0, 90.0, close, 1000.0) };
    (Arc::new((0..20).map(minute).collect()), count, start + 20 * MINUTE - 100)
}

/// **A trade-count bar is input-only while a time series of its symbol is filed** (decision 0307 item 9, the owner's
/// ruling of 2026-12-09 on R20's gap 2): the paper book and the arms take the shortest TIME interval. BTC on 1m and
/// `1000t`, a stop at 95 armed at 12:10 (the 12:09 1m bar's close): the 12:00–12:20 count bar's low of 90 was made at
/// 12:03, before the arm, and fires nothing; the 1m lows after 12:10 stay at 98. Through the count bar's three doors (a
/// backtest's count moment and count run, a live count bar message). The paper book takes the 1m bars alone, and the
/// count mount still steps on its bar.
#[test]
fn a_count_bar_is_input_only_while_a_time_series_of_its_symbol_is_filed() {
    let start = START - START.rem_euclid(HOUR);
    let (minute_bars, count_bar, count_close) = minute_and_count_bars(start, 100.0);
    for door in ["count moment", "count run", "live"] {
        let reads: Reads = Arc::default();
        let mut stop =
            mount_of(Venue::Sim, "BTCUSDT", "1m", Box::new(ArmStopAt(start + 9 * MINUTE)));
        stop.controller_id = Some("stop".to_string());
        let reader =
            Box::new(ReadAccount { label: "1000t", reads: Arc::clone(&reads), buy: false });
        let mut count = mount_of(Venue::Sim, "BTCUSDT", "1000t", reader);
        count.controller_id = Some("count".to_string());
        let config = CoreConfig {
            seed_cash: 10_000.0,
            strategy: Some(stop),
            extra_mounts: vec![count],
            ..CoreConfig::default()
        };
        let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), config, start);
        let series = (door != "live").then(|| {
            let minutes = stepper.series(btc("1m"), Arc::clone(&minute_bars));
            let closes = Arc::new(vec![count_close]);
            (minutes, stepper.count_series(btc("1000t"), Arc::new(vec![count_bar.clone()]), closes))
        });
        // the 1m closes, and the count bar's between the last two
        let mut events: Vec<(i64, Option<usize>)> =
            (0..20).map(|k| (start + (k as i64 + 1) * MINUTE, Some(k))).collect();
        events.insert(19, (count_close, None));
        for (i, &(at, minute)) in events.iter().enumerate() {
            stepper.at(at);
            match (&series, minute) {
                (Some((minutes, _)), Some(_)) => stepper.moment(&[*minutes]),
                (Some((_, counted)), None) if door == "count run" => stepper.count_run(counted),
                (Some((_, counted)), None) => stepper.count_moment(counted),
                (None, Some(k)) => stepper.send(Ingest::BarClose(BarUpdate {
                    venue: Venue::Sim,
                    symbol: "BTCUSDT".into(),
                    interval: vike_marketdata::test_support::bar_interval("1m"),
                    bar: Bar { symbol: None, ..minute_bars[k].clone() },
                    sides: None,
                    lane: vike_execution::SeriesLaneNo::NONE,
                })),
                (None, None) => stepper.send(Ingest::CountBarClose {
                    update: Box::new(BarUpdate {
                        venue: Venue::Sim,
                        symbol: "BTCUSDT".into(),
                        interval: vike_marketdata::test_support::bar_interval("1000t"),
                        bar: Bar { symbol: None, ..count_bar.clone() },
                        sides: None,
                        lane: vike_execution::SeriesLaneNo::NONE,
                    }),
                    close_ms: count_close,
                }),
            }
            stepper.boundary();
            let next = events.get(i + 1).map_or(i64::MAX, |e| e.0);
            while let Some(due) = stepper.next_deadline().filter(|&due| due < next) {
                stepper.at(due);
                stepper.boundary();
            }
        }
        assert_eq!(stepper.fault(), None, "{door}");
        assert_eq!(
            stepper.engine(0).client.submissions.len(),
            0,
            "{door}: the count bar's low, made before the arm, fires no stop"
        );
        let handed: Vec<i64> = stepper.engine(0).client.bars.iter().map(|b| b.timestamp).collect();
        let minutes: Vec<i64> = minute_bars.iter().map(|b| b.timestamp).collect();
        assert_eq!(handed, minutes, "{door}: the 1m bars alone reach the book");
        let stepped: Vec<(&str, i64)> = reads.lock().unwrap().iter().map(|r| (r.0, r.1)).collect();
        assert_eq!(stepped, [("1000t", start)], "{door}: the count mount still steps on its bar");
    }
}

/// **A close fill of a mount on an input-only trade-count bar is stamped at the bar's close** (the owner's ruling of
/// 2026-12-09 on R20's gap 2): the paper book took no count bar, so the count mount's buy at its bar's close fills at
/// the close of the last 1m bar the book has (12:18–12:19, 100), stamped at the count bar's close, 12:19:59.9.
#[test]
fn a_close_fill_on_an_input_only_count_bar_is_stamped_at_its_close() {
    let start = START - START.rem_euclid(HOUR);
    let (minute_bars, count_bar, count_close) = minute_and_count_bars(start, 99.5);
    let reader = Box::new(ReadAccount { label: "1000t", reads: Reads::default(), buy: true });
    let mut count = mount_of(Venue::Sim, "BTCUSDT", "1000t", reader);
    count.controller_id = Some("count".to_string());
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(count),
        mount_fills_at_close: [vike_model::MountId::new("count")].into_iter().collect(),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, start);
    let minutes = stepper.series(btc("1m"), Arc::new(minute_bars[..19].to_vec()));
    let closes = Arc::new(vec![count_close]);
    let counted = stepper.count_series(btc("1000t"), Arc::new(vec![count_bar]), closes);
    for k in 0..19 {
        stepper.at(start + (k + 1) * MINUTE);
        stepper.moment(&[minutes]);
        stepper.boundary();
    }
    stepper.at(count_close);
    stepper.count_moment(&counted);
    stepper.boundary();
    assert_eq!(stepper.fault(), None);
    let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
    let fills: Vec<_> = fills.iter().map(|f| (f.mode, f.timestamp, f.price)).collect();
    assert_eq!(fills, [(vike_model::FillMode::Close, count_close, 100.0)]);
}

/// **A longer bar takes the book once the shorter interval of its symbol is GONE** (decision 0307 item 9, amended
/// 2026-12-09, the owner's fallback): a 1h series that missed more than `MAX_MISSING_BARS_HELD` (4) closes in a row is
/// asleep, and the 4h bar that opens at or after its last close fills the paper book and judges the arms. The 1h stops
/// after hour 2, with a stop at 95 armed at hour 1: the 00–04 4h bar (low 90) is input-only, the 1h two closes behind;
/// the 04–08 one (low 94) is the book's, the 1h six behind, and fires the stop. Through the moment door, the run door
/// and live bar messages; the 4h mount steps on both bars.
#[test]
fn a_longer_bar_takes_the_book_once_the_shorter_interval_is_gone() {
    let start = START - START.rem_euclid(4 * HOUR);
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    let bar = |k: i64, low: f64| Bar {
        symbol,
        ..Bar::ohlcv(start + k * HOUR, 100.0, 101.0, low, 100.0, 1.0)
    };
    let hourly = Arc::new(vec![bar(0, 98.0), bar(1, 98.0)]);
    let four = Arc::new(vec![bar(0, 90.0), bar(4, 94.0)]);
    // each bar's close (in hours from `start`), its interval and the bar
    let events =
        [(1, "1h", &hourly[0]), (2, "1h", &hourly[1]), (4, "4h", &four[0]), (8, "4h", &four[1])];
    for door in ["moment", "run", "live"] {
        let reads: Reads = Arc::default();
        let mut stepper = stop_stepper(&reads, start);
        let series = (door != "live").then(|| {
            let hours = stepper.series(btc("1h"), Arc::clone(&hourly));
            (hours, stepper.series(btc("4h"), Arc::clone(&four)))
        });
        for (i, &(hour, interval, bar)) in events.iter().enumerate() {
            match series {
                // the run door folds both 4h bars in one call, its own clock, boundaries and deadlines
                Some((_, f)) if door == "run" && interval == "4h" => {
                    if hour == 4 {
                        stepper.run(&[f]);
                    }
                    continue;
                }
                Some((h, f)) => {
                    stepper.at(start + hour * HOUR);
                    stepper.moment(&[if interval == "1h" { h } else { f }]);
                }
                None => {
                    stepper.at(start + hour * HOUR);
                    stepper.send(Ingest::BarClose(BarUpdate {
                        venue: Venue::Sim,
                        symbol: "BTCUSDT".into(),
                        interval: vike_marketdata::test_support::bar_interval(interval),
                        bar: Bar { symbol: None, ..bar.clone() },
                        sides: None,
                        lane: vike_execution::SeriesLaneNo::NONE,
                    }));
                }
            }
            stepper.boundary();
            // a live 4h moment waits for the 1h bar it expects, and goes at its timeout
            let next = events.get(i + 1).map_or(i64::MAX, |e| start + e.0 * HOUR);
            while let Some(due) = stepper.next_deadline().filter(|&due| due < next) {
                stepper.at(due);
                stepper.boundary();
            }
        }
        assert_eq!(stepper.fault(), None, "{door}");
        assert_eq!(
            stepper.engine(0).client.submissions.len(),
            1,
            "{door}: the 04–08 4h bar fires the stop"
        );
        let handed: Vec<i64> = stepper.engine(0).client.bars.iter().map(|b| b.timestamp).collect();
        assert_eq!(
            handed,
            [0, 1, 4].map(|k| start + k * HOUR),
            "{door}: the 00–04 4h bar is input-only, the 04–08 one the book's"
        );
        let stepped: Vec<(&str, i64)> = reads.lock().unwrap().iter().map(|r| (r.0, r.1)).collect();
        assert_eq!(
            stepped,
            [("4h", start), ("4h", start + 4 * HOUR)],
            "{door}: the 4h mount steps on both"
        );
    }
}

/// Arms a sell stop at 95 on its first bar, and reads the 1h series of its own symbol as an input.
struct ArmStopReadingHours(bool);

impl Strategy<LiveBroker<'_>> for ArmStopReadingHours {
    fn inputs(&self) -> Vec<String> {
        vec!["sim:BTCUSDT:1h".to_string()]
    }
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if !std::mem::replace(&mut self.0, true) {
            broker.submit_stop(-1, 1.0, 95.0);
        }
    }
}

/// **A shorter input of the traded symbol is its MAIN series in a backtest too** (the owner's ruling of 2026-12-09,
/// "main is always smaller tf; bigger tf is only as data"; backtest = live): a mount trading BTCUSDT 4h reads its 1h
/// series as an input. A run that files and steps that series, as a live core files its closes, hands the paper book
/// the 1h bars and judges the arms on them; the 4h bars are data and the mount's step clock. The stop armed at the 00–04
/// 4h bar's close fires on the 05–06 1h bar (low 94), never on the 04–08 4h bar.
#[test]
fn a_shorter_input_of_the_traded_symbol_is_its_main_series_in_a_backtest() {
    let start = START - START.rem_euclid(4 * HOUR);
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    let bar = |k: i64, low: f64| Bar {
        symbol,
        ..Bar::ohlcv(start + k * HOUR, 100.0, 101.0, low, 100.0, 1.0)
    };
    let mut four = mount_of(Venue::Sim, "BTCUSDT", "4h", Box::new(ArmStopReadingHours(false)));
    four.controller_id = Some("four".to_string());
    // its stored history: the hour before the run
    let stored = vec![bar(-1, 98.0)];
    let opener: vike_core::InputOpener = Box::new(move |_: &str, _: &str, _: &str, _: &str| {
        Ok(vike_core::InputRead {
            key: btc("1h"),
            interval_ms: HOUR,
            bars: stored.clone(),
            calendar: None,
            streamed: false,
            perp_metrics: None,
        })
    });
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(four),
        input_opener: Some(opener),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(sim_engine(), Vec::new(), config, start);
    let hourly: Vec<Bar> = (0..8).map(|k| bar(k, if k == 5 { 94.0 } else { 98.0 })).collect();
    let hours = stepper.series(btc("1h"), Arc::new(hourly));
    let fours = stepper.series(btc("4h"), Arc::new(vec![bar(0, 98.0), bar(4, 94.0)]));
    let mut fired = Vec::new();
    for k in 0..8 {
        stepper.at(start + (k + 1) * HOUR);
        if k % 4 == 3 {
            stepper.moment(&[hours, fours]);
        } else {
            stepper.moment(&[hours]);
        }
        stepper.boundary();
        fired.push(stepper.engine(0).client.submissions.len());
    }
    assert_eq!(stepper.fault(), None);
    assert_eq!(fired, [0, 0, 0, 0, 0, 1, 1, 1], "the stop fires on the 05–06 1h bar");
    let handed: Vec<i64> = stepper.engine(0).client.bars.iter().map(|b| b.timestamp).collect();
    assert_eq!(
        handed,
        (0..8).map(|k| start + k * HOUR).collect::<Vec<_>>(),
        "the 1h bars alone reach the book"
    );
}

/// **A `fill = "close"` step's orders fill after the moment's LAST step** (decision 0307, the owner's third answer):
/// a second mount on the same series, stepping after the first, does not see the first's close fill of that bar, as
/// in the simulator; the next bar sees it. The second holds no share of the first's buy, so it sees the fill through
/// the account's equity alone: the fill's commission, not booked yet in its step of that bar, booked by the next.
#[test]
fn a_close_fill_lands_after_every_step_of_its_moment() {
    let reads: Reads = Arc::default();
    // two mounts on one series, named apart (the derived id would collide)
    let mount = |label: &'static str, buy| {
        let strategy = Box::new(ReadAccount { label, reads: Arc::clone(&reads), buy });
        let mut mount = mount_of(vike_model::Venue::Sim, "BTCUSDT", "1h", strategy);
        mount.controller_id = Some(label.to_string());
        mount
    };
    let (closer, reader) = (mount("closer", true), mount("reader", false));
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(closer),
        extra_mounts: vec![reader],
        mount_fills_at_close: [vike_model::MountId::new("closer")].into_iter().collect(),
        ..CoreConfig::default()
    };
    let mut engine = vike_execution::Engine::new(
        vike_execution::Account::new(1.0, Venue::Sim, None, vike_execution::BalanceMode::Delta),
        vike_risk::RiskGate::new(vike_model::RiskLimits::new()),
        // a commission on both sides, so the fill moves the account's equity at its own price
        vike_paper::ExecutionClientPaper::new(Venue::Sim, "BTCUSDT", 0.0, 0.001, 0.001),
        Venue::Sim,
        "BTCUSDT",
    );
    engine.share_sessions(vike_order_sessions::test_support::table());
    engine.set_tier(vike_model::AccountTier::Paper);
    let mut stepper = CoreStepper::new(engine, Vec::new(), config, START);
    let series = stepper.series(
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
        bars_of("BTCUSDT", 2, |k| 100.0 + k as f64),
    );
    for k in 0..2 {
        stepper.at(START + (k + 1) * HOUR);
        stepper.moment(&[series]);
        stepper.boundary();
    }
    assert_eq!(stepper.fault(), None);
    let reads = reads.lock().unwrap().clone();
    let positions: Vec<(&str, f64)> = reads.iter().map(|r| (r.0, r.3)).collect();
    assert_eq!(
        positions,
        [("closer", 0.0), ("reader", 0.0), ("closer", 1.0), ("reader", 0.0)],
        "the buy filled at the first bar's close: the closer holds it, the reader holds no share of it"
    );
    let equities: Vec<f64> = reads.iter().map(|r| f64::from_bits(r.2)).collect();
    assert_eq!(
        equities[1], 10_000.0,
        "the reader's step of the first bar ran before the fill: no commission yet"
    );
    assert_eq!(equities[3], equities[2], "the next bar's steps read one account");
    assert!(
        equities[3] < 10_001.0,
        "the next bar's steps read the fill's commission booked: {equities:?}"
    );
}

/// Two 1h moments of BTCUSDT on a paper core mounting `strategy` as `buyer` (`fill = "close"` with `at_close`), and,
/// with `quote`, one quote between them: the core's fault, and the paper book's own record of its fills.
fn two_paper_moments(
    strategy: Box<dyn for<'a> Strategy<LiveBroker<'a>> + Send>,
    at_close: bool,
    quote: bool,
) -> Vec<vike_model::Fill> {
    let mut mount = mount_of(Venue::Sim, "BTCUSDT", "1h", strategy);
    mount.controller_id = Some("buyer".to_string());
    let closers = if at_close { vec![vike_model::MountId::new("buyer")] } else { Vec::new() };
    let config = CoreConfig {
        seed_cash: 10_000.0,
        strategy: Some(mount),
        mount_fills_at_close: closers.into_iter().collect(),
        ..CoreConfig::default()
    };
    let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, START);
    let series = stepper.series(
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", "1h").expect("a roster venue"),
        bars_of("BTCUSDT", 2, |k| 100.0 + k as f64),
    );
    stepper.at(START + HOUR);
    stepper.moment(&[series]);
    stepper.boundary();
    if quote {
        let at = START + HOUR + 1_000;
        stepper.at(at);
        stepper.send(Ingest::Quote(vike_execution::QuoteUpdate {
            venue: Venue::Sim,
            symbol: "BTCUSDT".into(),
            quote: vike_marketdata::TickQuote {
                timestamp: at,
                local_timestamp: at,
                bid: 100.5,
                ask: 101.5,
                bid_size: 1.0,
                ask_size: 1.0,
                symbol: "BTCUSDT".into(),
            },
            lane: vike_execution::TickLaneNo::NONE,
        }));
        stepper.boundary();
    }
    stepper.at(START + 2 * HOUR);
    stepper.moment(&[series]);
    stepper.boundary();
    assert_eq!(stepper.fault(), None);
    stepper.engine(0).client.fills.lock().unwrap().clone()
}

/// What a strategy hears of each fill: its mode and its stamp.
type Made = Arc<std::sync::Mutex<Vec<(vike_model::FillMode, i64)>>>;

/// Places one market buy of 1 on its first bar and records the mode and the stamp of each fill it hears.
struct BuyOnceHearing {
    made: Made,
    bought: bool,
}

impl Strategy<LiveBroker<'_>> for BuyOnceHearing {
    fn on_bar(&mut self, broker: &mut LiveBroker, _bar: &Bar) {
        if !std::mem::replace(&mut self.bought, true) {
            let market = vike_model::OrderPlacement::Market;
            let own = vike_model::OrderBroker::symbol(broker, "BTCUSDT").expect("its own symbol");
            vike_model::OrderBroker::place(broker, own, "", 1, 1.0, market, false);
        }
    }

    fn on_fill(&mut self, _broker: &mut LiveBroker, fill: &vike_model::Fill) {
        self.made.lock().unwrap().push((fill.mode, fill.timestamp));
    }
}

/// **The strategy hears the mode the paper book made its fill in** (S8, the owner's ruling of 2026-11-30): the book's
/// bar clock (P1 of the next moment) `NextOpen`, its close pass for a `fill = "close"` mount (P7) `Close`, stamped at
/// the bar's end, and a quote `Tick`. `FillEvent` carries no mode, so the core states it by the call that made the
/// fill (`CoreThread::pump_client_as`); each is held equal to the book's own record of it.
#[test]
fn the_strategy_hears_the_mode_the_paper_book_made_its_fill_in() {
    use vike_model::FillMode::{Close, NextOpen, Tick};
    let run = |at_close, quote| {
        let made: Made = Arc::default();
        let strategy = Box::new(BuyOnceHearing { made: Arc::clone(&made), bought: false });
        let book: Vec<(vike_model::FillMode, i64)> = two_paper_moments(strategy, at_close, quote)
            .iter()
            .map(|f| (f.mode, f.timestamp))
            .collect();
        let heard = made.lock().unwrap().clone();
        assert_eq!(heard, book, "the strategy hears what the book made");
        heard
    };
    assert_eq!(run(false, false), [(NextOpen, START + HOUR)], "the bar clock: bar 1's open");
    assert_eq!(
        run(true, false),
        [(Close, START + HOUR)],
        "the close pass: bar 0's close, at its end"
    );
    assert_eq!(run(false, true), [(Tick, START + HOUR + 1_000)], "the quote that came first");
}

/// Enters long once, on its first bar, and counts its `after_fill` runs.
struct EnterOnce {
    reruns: Arc<AtomicUsize>,
    entered: bool,
}

impl vike_tactics::Rule for EnterOnce {
    fn defaults(&self) -> vike_tactics::RuleDefaults {
        vike_tactics::RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, s: &mut vike_tactics::Tactics<'_>, _bar: &Bar) {
        if !std::mem::replace(&mut self.entered, true) {
            s.entry(vike_model::OrderSide::Long);
        }
    }

    fn after_fill(&mut self, _s: &mut vike_tactics::Tactics<'_>, _bar: &Bar) {
        self.reruns.fetch_add(1, Ordering::Relaxed);
    }
}

/// **`Rule::after_fill` runs after a fill on the next bar's walk and never after one at a close, on both books** (S8):
/// the simulator under `InBarRules::fill_at_close` with the bar length stated, and the paper core whose mount fills at
/// the close. The close fill and the next open's fill share a stamp (bar 0's end is bar 1's open), so the order
/// language tells them apart by the mode alone; before it, paper ran `after_fill` after a close fill.
#[test]
fn after_fill_runs_after_a_next_open_fill_and_never_after_a_close_fill_on_both_books() {
    let rule = |reruns: &Arc<AtomicUsize>| {
        let rule = EnterOnce { reruns: Arc::clone(reruns), entered: false };
        vike_tactics::RuleRun::new(rule, vike_marketdata::Symbol::new("BTCUSDT"))
            .trade_size(vike_model::order_units(1.0))
    };
    let simulator = |at_close: bool| {
        let reruns = Arc::new(AtomicUsize::new(0));
        let config = vike_simulator::StrategyEngineConfig {
            cash: 10_000.0,
            in_bar: vike_model::InBarRules {
                fill_at_close: at_close,
                ..vike_model::InBarRules::default()
            },
            inputs: vike_simulator::Inputs { bar_ms: HOUR, series: Vec::new() },
            ..vike_simulator::StrategyEngineConfig::default()
        };
        let bars = bars_of("BTCUSDT", 3, |k| 100.0 + k as f64).as_ref().clone();
        let mut engine = vike_simulator::StrategyEngine::new(
            vec![("BTCUSDT".into(), bars)],
            rule(&reruns),
            config,
        );
        engine.run();
        reruns.load(Ordering::Relaxed)
    };
    let paper = |at_close: bool| {
        let reruns = Arc::new(AtomicUsize::new(0));
        let fills = two_paper_moments(Box::new(rule(&reruns)), at_close, false);
        assert_eq!(fills.len(), 1, "the entry filled");
        reruns.load(Ordering::Relaxed)
    };
    assert_eq!((simulator(false), paper(false)), (1, 1), "after a fill on the next bar's walk");
    assert_eq!((simulator(true), paper(true)), (0, 0), "never after a fill at a close");
}
