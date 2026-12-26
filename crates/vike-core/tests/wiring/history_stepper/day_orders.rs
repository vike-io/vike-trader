//! A `day` order a bar step places is born at its bar's CLOSE, where the step decided (T2, the coordinator's ruling
//! of 2026-12-22, `CoreThread::drain_step_buffered`), on the history core and the live one alike: placed on a UTC
//! day's last bar it lives the next day, and a daily bar's lives the day after its bar, where a stop fired before the
//! step, where the order is placed from `on_order_event`, `on_trading_status` or `on_order_resized` and where a live
//! core heard the close early alike; an `on_fill`'s keeps its fill's day; a `gtd` order expires exactly at its
//! deadline.

use super::*;

/// A UTC midnight.
const DAY0: i64 = 20_650 * vike_model::MS_PER_DAY;

/// Places one buy limit of 1 at 95, of lifetime `.1` dated `.2`, on its bar that opens at `.0`.
struct LimitAt(i64, vike_model::TimeInForce, Option<i64>);

impl Strategy<LiveBroker<'_>> for LimitAt {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        if bar.timestamp == self.0 {
            broker.submit_limit_time_in_force(SymbolId::OWN, 1, 1.0, 95.0, self.1, self.2);
        }
    }
}

/// A `day` [`LimitAt`] on its bar that opens at `open_ms`.
fn day_at(open_ms: i64) -> LimitAt {
    LimitAt(open_ms, vike_model::TimeInForce::Day, None)
}

/// Buys 1 at market and arms its sell stop of 1 at 90 on its bar that opens at `.0`, then places a `day` buy limit of
/// 1 at 95 on its bar that opens at `.1`: the bar whose low fires the stop, so the moment lowers the stop's market
/// at that bar's OPEN, before the step.
struct StopThenDay(i64, i64);

impl Strategy<LiveBroker<'_>> for StopThenDay {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        if bar.timestamp == self.0 {
            let market = vike_model::OrderPlacement::Market;
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "", 1, 1.0, market, false);
            broker.submit_stop(-1, 1.0, 90.0);
        }
        if bar.timestamp == self.1 {
            let day = vike_model::TimeInForce::Day;
            broker.submit_limit_time_in_force(SymbolId::OWN, 1, 1.0, 95.0, day, None);
        }
    }
}

/// [`StopThenDay`] whose `day` limit is placed from `on_order_event`: it also rests a buy limit of 1 at 80 on its bar
/// that opens at `.0`, cancels it in `on_bar` on its bar that opens at `.1`, where the stop fires, and places the `day`
/// limit when it hears that cancel.
struct CancelThenDay(i64, i64, Option<vike_model::OrderStrategyId>);

impl Strategy<LiveBroker<'_>> for CancelThenDay {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        if bar.timestamp == self.0 {
            let market = vike_model::OrderPlacement::Market;
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "", 1, 1.0, market, false);
            broker.submit_stop(-1, 1.0, 90.0);
            let rest = vike_model::OrderPlacement::Limit { price: 80.0 };
            self.2 = Some(vike_model::OrderBroker::place(
                broker,
                SymbolId::OWN,
                "",
                1,
                1.0,
                rest,
                false,
            ));
        }
        if bar.timestamp == self.1
            && let Some(rest) = self.2
        {
            vike_model::OrderBroker::cancel(broker, rest);
        }
    }

    fn on_order_event(&mut self, broker: &mut LiveBroker, event: &vike_model::OrderEvent) {
        let canceled = matches!(event.kind, vike_model::OrderEventKind::Canceled { .. });
        if canceled && event.order_strategy_id == self.2 {
            let day = vike_model::TimeInForce::Day;
            broker.submit_limit_time_in_force(SymbolId::OWN, 1, 1.0, 95.0, day, None);
        }
    }
}

/// A `day` sell limit of 1 at 101: an exit on a bounce, against a long of 1.
fn day_exit(broker: &mut LiveBroker) {
    let day = vike_model::TimeInForce::Day;
    broker.submit_limit_time_in_force(SymbolId::OWN, -1, 1.0, 101.0, day, None);
}

/// A market buy of 1.
fn buy_one(broker: &mut LiveBroker) {
    let market = vike_model::OrderPlacement::Market;
    vike_model::OrderBroker::place(broker, SymbolId::OWN, "", 1, 1.0, market, false);
}

/// Buys 1 at market on its bar that opens at `.0`, and places [`day_exit`] at the first `Reducing` it is told (the
/// drawdown latch's, `.1` once placed).
struct LatchThenDay(i64, bool);

impl Strategy<LiveBroker<'_>> for LatchThenDay {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        if bar.timestamp == self.0 {
            buy_one(broker);
        }
    }

    fn on_trading_status(&mut self, broker: &mut LiveBroker, status: &vike_model::TradingStatus) {
        let reducing = status.state() == vike_model::TradingState::Reducing;
        if reducing && !std::mem::replace(&mut self.1, true) {
            day_exit(broker);
        }
    }
}

/// Buys 1 at market on its bar that opens at `.0`; when that buy fills, at the next bar's open, it rests a buy limit of
/// 20 at 80, which the account's open-risk ceiling cuts (`.1` once rested), and places [`day_exit`] when it hears the
/// cut (`on_order_resized`). Deaf to order events, so no delivery tells the cut before that bar's step.
struct CutThenDay(i64, bool);

impl Strategy<LiveBroker<'_>> for CutThenDay {
    fn hears_order_events(&self) -> bool {
        false
    }

    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        if bar.timestamp == self.0 {
            buy_one(broker);
        }
    }

    fn on_fill(&mut self, broker: &mut LiveBroker, _fill: &vike_model::Fill) {
        if !std::mem::replace(&mut self.1, true) {
            let rest = vike_model::OrderPlacement::Limit { price: 80.0 };
            vike_model::OrderBroker::place(broker, SymbolId::OWN, "", 1, 20.0, rest, false);
        }
    }

    fn on_order_resized(
        &mut self,
        broker: &mut LiveBroker,
        _order: vike_model::OrderStrategyId,
        _asked: f64,
        _sent: f64,
    ) {
        day_exit(broker);
    }
}

/// Buys 1 at market on its bar that opens at `.0`, and places a `day` buy limit of 1 at 95 when that buy fills, at the
/// next bar's open (`.1` once placed).
struct FillThenDay(i64, bool);

impl Strategy<LiveBroker<'_>> for FillThenDay {
    fn on_bar(&mut self, broker: &mut LiveBroker, bar: &Bar) {
        if bar.timestamp == self.0 {
            buy_one(broker);
        }
    }

    fn on_fill(&mut self, broker: &mut LiveBroker, _fill: &vike_model::Fill) {
        if !std::mem::replace(&mut self.1, true) {
            let day = vike_model::TimeInForce::Day;
            broker.submit_limit_time_in_force(SymbolId::OWN, 1, 1.0, 95.0, day, None);
        }
    }
}

/// The fills of [`StopThenDay`]'s (or [`CancelThenDay`]'s) `day` limit, at 95, of [`fills_of`]'s run; asserts its
/// entry and its stop filled (the run's two other fills).
fn day_fills_after_a_stop(fills: Vec<(i64, f64)>, label: &str) -> Vec<(i64, f64)> {
    let others = fills.iter().filter(|&&(_, px)| px != 95.0).count();
    assert_eq!(others, 2, "{label}: the entry and its stop filled: {fills:?}");
    fills.into_iter().filter(|&(_, px)| px == 95.0).collect()
}

/// A BTCUSDT bar opening at `open_ms` whose low is `low`, every other price 100.
fn bar_at(open_ms: i64, low: f64) -> Bar {
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    Bar { symbol, ..Bar::ohlcv(open_ms, 100.0, 101.0, low, 100.0, 1.0) }
}

/// A BTCUSDT bar opening at `open_ms` of `[open, high, low, close]`.
fn bar_of(open_ms: i64, [open, high, low, close]: [f64; 4]) -> Bar {
    let symbol = Some(vike_marketdata::Symbol::new("BTCUSDT"));
    Bar { symbol, ..Bar::ohlcv(open_ms, open, high, low, close, 1.0) }
}

/// The paper book's fills, `(timestamp, price)` each, of a run of `bars` of `interval` (`width` ms each) through
/// `door`, on a paper core mounting `strategy`, each bar heard at its close.
fn fills_of(
    door: Door,
    interval: &str,
    width: i64,
    bars: &[Bar],
    strategy: impl for<'a> Strategy<LiveBroker<'a>> + Send + 'static,
) -> Vec<(i64, f64)> {
    fills_heard_early(door, interval, width, bars, strategy, 0)
}

/// [`fills_of`] with each bar heard `early` ms before its close on the core's clock: a live source whose clock runs
/// ahead of the core's.
fn fills_heard_early(
    door: Door,
    interval: &str,
    width: i64,
    bars: &[Bar],
    strategy: impl for<'a> Strategy<LiveBroker<'a>> + Send + 'static,
    early: i64,
) -> Vec<(i64, f64)> {
    fills_under(door, interval, width, bars, strategy, early, CoreConfig::default())
}

/// [`fills_heard_early`] on a core configured as `base` (its risk), its mount and seed cash this module's.
fn fills_under(
    door: Door,
    interval: &str,
    width: i64,
    bars: &[Bar],
    strategy: impl for<'a> Strategy<LiveBroker<'a>> + Send + 'static,
    early: i64,
    base: CoreConfig,
) -> Vec<(i64, f64)> {
    let mut mount = mount_of(Venue::Sim, "BTCUSDT", interval, Box::new(strategy));
    mount.controller_id = Some("day".to_string());
    let config = CoreConfig { seed_cash: 10_000.0, strategy: Some(mount), ..base };
    let mut stepper = CoreStepper::new(paper_engine(), Vec::new(), config, bars[0].timestamp);
    let key =
        vike_model::SeriesKey::from_words("sim", "BTCUSDT", interval).expect("a roster venue");
    let series = (door == Door::Moment).then(|| stepper.series(key, Arc::new(bars.to_vec())));
    for (i, bar) in bars.iter().enumerate() {
        stepper.at(bar.timestamp + width - early);
        match series {
            Some(s) => stepper.moment(&[s]),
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
        let next = bars.get(i + 1).map_or(i64::MAX, |b| b.timestamp + width - early);
        while let Some(due) = stepper.next_deadline().filter(|&due| due < next) {
            stepper.at(due);
            stepper.boundary();
        }
    }
    assert_eq!(stepper.fault(), None);
    let fills = stepper.engine(0).client.fills.lock().unwrap().clone();
    fills.iter().map(|f| (f.timestamp, f.price)).collect()
}

/// The doors a test runs, with their words.
const DOORS: [(Door, &str); 2] = [(Door::Moment, "backtest"), (Door::Messages, "live")];

/// **A `day` order placed on a UTC day's LAST bar fills on the next day's first bar** (the T2 review's critical
/// finding): placed at the close of the 23:00 bar, midnight, it is born on the next day, so the 00:00 bar, whose low
/// reaches it, fills it. Born at its bar's open it was the old day's, and that bar expired it unfilled.
#[test]
fn a_day_order_on_a_days_last_bar_fills_on_the_next_days_first_bar() {
    let hour = |h: i64| DAY0 + h * HOUR;
    let bars = [bar_at(hour(22), 99.0), bar_at(hour(23), 99.0), bar_at(hour(24), 94.0)];
    for (door, label) in DOORS {
        assert_eq!(
            fills_of(door, "1h", HOUR, &bars, day_at(hour(23))),
            [(hour(24), 95.0)],
            "{label}"
        );
    }
}

/// **A `gtd` order expires exactly at its deadline** on both doors (its deadline kept once, at its birth, the owner's
/// «are you checking it on every bar?», 2026-12-22): dated at a bar's open, that bar, whose low reaches it, expires it
/// unfilled; dated one millisecond later, the same bar fills it.
#[test]
fn a_gtd_order_expires_exactly_at_its_deadline() {
    let hour = |h: i64| DAY0 + h * HOUR;
    let bars = [bar_at(hour(1), 99.0), bar_at(hour(2), 99.0), bar_at(hour(3), 94.0)];
    let gtd = |deadline: i64| LimitAt(hour(1), vike_model::TimeInForce::Gtd, Some(deadline));
    for (door, label) in DOORS {
        let at = fills_of(door, "1h", HOUR, &bars, gtd(hour(3)));
        assert!(at.is_empty(), "{label}: expired at its deadline, before the bar's fill: {at:?}");
        let after = fills_of(door, "1h", HOUR, &bars, gtd(hour(3) + 1));
        assert_eq!(after, [(hour(3), 95.0)], "{label}: alive one millisecond before it");
    }
}

/// **A daily bar's `day` order lives the day after its bar** (the T2 review's critical finding): placed at the close
/// of day 0's bar, day 1's midnight, it lives day 1, so day 1's bar fills it where its low reaches it; where it does
/// not, day 2's bar expires it before its low can. Born at its bar's open it was day 0's, and no daily strategy's
/// `day` order could ever fill.
#[test]
fn a_daily_bars_day_order_lives_the_day_after_its_bar() {
    let day = |d: i64| DAY0 + d * vike_model::MS_PER_DAY;
    let width = vike_model::MS_PER_DAY;
    for (door, label) in DOORS {
        let reached = [bar_at(day(0), 99.0), bar_at(day(1), 94.0), bar_at(day(2), 99.0)];
        let fills = fills_of(door, "1d", width, &reached, day_at(day(0)));
        assert_eq!(fills, [(day(1), 95.0)], "{label}: day 1 fills it");
        let missed = [bar_at(day(0), 99.0), bar_at(day(1), 96.0), bar_at(day(2), 94.0)];
        let fills = fills_of(door, "1d", width, &missed, day_at(day(0)));
        assert!(fills.is_empty(), "{label}: day 2 expires it first: {fills:?}");
    }
}

/// **A `day` order placed on the bar where the strategy's stop fired is still born at that bar's CLOSE** (the T2
/// round-3 re-review's C1): the stop's market, lowered at the 23:00 bar's OPEN before the step, moves no step's
/// clock, so the `day` limit placed on that bar lives the next day and the 00:00 bar fills it. Born at the open it
/// was the old day's, and the 00:00 bar expired it unfilled.
#[test]
fn a_day_order_placed_where_a_stop_fired_fills_on_the_next_days_first_bar() {
    let hour = |h: i64| DAY0 + h * HOUR;
    let bars = [
        bar_at(hour(21), 99.0),
        bar_at(hour(22), 99.0),
        bar_at(hour(23), 89.0),
        bar_at(hour(24), 94.0),
    ];
    for (door, label) in DOORS {
        let fills = fills_of(door, "1h", HOUR, &bars, StopThenDay(hour(21), hour(23)));
        assert_eq!(day_fills_after_a_stop(fills, label), [(hour(24), 95.0)], "{label}");
    }
}

/// **A `day` order placed from `on_order_event` on the bar where a stop fired is born at that bar's CLOSE too** (the
/// T2 round-4 re-review's I1): the strategy cancels a resting limit in `on_bar` and places the `day` limit when it
/// hears the cancel. Delivered at the clock the stop's market lowered at the 23:00 bar's OPEN, it was the old day's,
/// and the 00:00 bar expired it unfilled; delivered at the core clock, the close, the 00:00 bar fills it.
#[test]
fn a_day_order_placed_from_an_order_event_where_a_stop_fired_fills_on_the_next_day() {
    let hour = |h: i64| DAY0 + h * HOUR;
    let bars = [
        bar_at(hour(21), 99.0),
        bar_at(hour(22), 99.0),
        bar_at(hour(23), 89.0),
        bar_at(hour(24), 94.0),
    ];
    for (door, label) in DOORS {
        let fills = fills_of(door, "1h", HOUR, &bars, CancelThenDay(hour(21), hour(23), None));
        assert_eq!(day_fills_after_a_stop(fills, label), [(hour(24), 95.0)], "{label}");
    }
}

/// **A daily bar's `day` order placed where its stop fired lives the day after its bar** (C1's daily case): the stop
/// fires on day 0's bar, and the `day` limit placed on it fills on day 1's.
#[test]
fn a_daily_day_order_placed_where_a_stop_fired_lives_the_day_after() {
    let day = |d: i64| DAY0 + d * vike_model::MS_PER_DAY;
    let width = vike_model::MS_PER_DAY;
    let bars =
        [bar_at(day(-2), 99.0), bar_at(day(-1), 99.0), bar_at(day(0), 89.0), bar_at(day(1), 94.0)];
    for (door, label) in DOORS {
        let fills = fills_of(door, "1d", width, &bars, StopThenDay(day(-2), day(0)));
        assert_eq!(day_fills_after_a_stop(fills, label), [(day(1), 95.0)], "{label}");
    }
}

/// **A live core that hears a bar's close EARLY still dates its step's orders at the close** (the re-review's M2): its
/// source's clock runs a millisecond ahead of the core's, so the 23:00 bar's close is heard at 23:59:59.999; the
/// `day` order placed on it is born at midnight, never before its bar's close, and the 00:00 bar fills it.
#[test]
fn a_live_core_that_hears_a_close_early_dates_its_day_order_at_the_close() {
    let hour = |h: i64| DAY0 + h * HOUR;
    let bars = [bar_at(hour(22), 99.0), bar_at(hour(23), 99.0), bar_at(hour(24), 94.0)];
    let fills = fills_heard_early(Door::Messages, "1h", HOUR, &bars, day_at(hour(23)), 1);
    assert_eq!(fills, [(hour(24), 95.0)]);
}

/// **A `day` exit placed in `on_trading_status` where the drawdown latch tripped is born at the step's CLOSE** (the T2
/// round-5 re-review's I1), on both doors: long 1 from the 22:00 bar's open, the 23:00 bar closes at 90 and trips the
/// latch at its account checks, so the node goes `Reducing` and the step tells it; the `day` sell limit at 101 placed
/// there lives the next day and the 00:00 bar's 102 fills it. Told at the bar's open it was the old day's, and the
/// 00:00 bar expired it unfilled.
#[test]
fn a_day_exit_placed_where_the_drawdown_latch_tripped_fills_on_the_next_day() {
    let hour = |h: i64| DAY0 + h * HOUR;
    let flat = [100.0; 4];
    let bars = [
        bar_of(hour(21), flat),
        bar_of(hour(22), flat),
        bar_of(hour(23), [100.0, 100.0, 89.0, 90.0]),
        bar_of(hour(24), [90.0, 102.0, 89.0, 100.0]),
    ];
    for (door, label) in DOORS {
        let latch = CoreConfig { max_drawdown: Some(0.0005), ..CoreConfig::default() };
        let fills = fills_under(door, "1h", HOUR, &bars, LatchThenDay(hour(21), false), 0, latch);
        assert_eq!(fills, [(hour(22), 100.0), (hour(24), 101.0)], "{label}");
    }
}

/// **A `day` exit placed in `on_order_resized` is born at the step's CLOSE too** (I1's other hook), on both doors: the
/// entry fills at the 23:00 bar's open, its `on_fill` rests an opening limit the account's open-risk ceiling cuts,
/// and the step of that bar tells the cut; the `day` sell limit at 101 placed there lives the next day and the 00:00
/// bar's 102 fills it. Told at the bar's open it was the old day's, and the 00:00 bar expired it unfilled.
#[test]
fn a_day_exit_placed_where_an_order_was_cut_fills_on_the_next_day() {
    let hour = |h: i64| DAY0 + h * HOUR;
    let flat = [100.0; 4];
    let bars = [
        bar_of(hour(21), flat),
        bar_of(hour(22), flat),
        bar_of(hour(23), flat),
        bar_of(hour(24), [100.0, 102.0, 99.0, 100.0]),
    ];
    for (door, label) in DOORS {
        let rules = vike_model::AccountRules {
            open_risk_percent_max: Some(6.0),
            ..vike_model::AccountRules::default()
        };
        let ceiling = CoreConfig { account_rules: Some(rules), ..CoreConfig::default() };
        let fills = fills_under(door, "1h", HOUR, &bars, CutThenDay(hour(22), false), 0, ceiling);
        assert_eq!(fills, [(hour(23), 100.0), (hour(24), 101.0)], "{label}");
    }
}

/// **A live core whose source runs ahead of its clock dates a delivery's `day` order no earlier than the close it
/// heard** (the round-5 re-review's m1, the core clock's one floor): the 23:00 bar's close is heard 30 ms before
/// midnight, its `on_bar` cancels a resting limit, and the `day` limit placed when the cancel is heard is born at
/// midnight, the close of the newest bar its mount was lent, so the 00:00 bar fills it. Born at the arrival it was the
/// old day's, and it expired at midnight unfilled.
#[test]
fn a_live_core_ahead_of_its_clock_dates_a_deliverys_day_order_at_the_close() {
    let hour = |h: i64| DAY0 + h * HOUR;
    let bars = [
        bar_at(hour(21), 99.0),
        bar_at(hour(22), 99.0),
        bar_at(hour(23), 89.0),
        bar_at(hour(24), 94.0),
    ];
    let strategy = CancelThenDay(hour(21), hour(23), None);
    let fills = fills_heard_early(Door::Messages, "1h", HOUR, &bars, strategy, 30);
    assert_eq!(day_fills_after_a_stop(fills, "live"), [(hour(24), 95.0)]);
}

/// **An `on_fill`'s `day` order keeps its fill's day** (the coordinator's ruling: the floor is a no-op at a moment's
/// open), on both doors: the entry fills at the 23:00 bar's open, before that bar joins its series, so the `day` buy
/// limit its `on_fill` places is born at 23:00, on the old day, and the 00:00 bar expires it before its low of 94 can
/// fill it.
#[test]
fn an_on_fill_day_order_keeps_its_fills_day() {
    let hour = |h: i64| DAY0 + h * HOUR;
    let flat = [100.0; 4];
    let bars = [
        bar_of(hour(21), flat),
        bar_of(hour(22), flat),
        bar_of(hour(23), [100.0, 100.0, 99.0, 100.0]),
        bar_at(hour(24), 94.0),
    ];
    for (door, label) in DOORS {
        let fills = fills_of(door, "1h", HOUR, &bars, FillThenDay(hour(22), false));
        assert_eq!(fills, [(hour(23), 100.0)], "{label}: the day order expired at midnight");
    }
}
