//! [`HigherTimeframe`], a higher timeframe built as a series' bars come, and [`HigherTimeframePeriod`], its period (moved from
//! `vike-simulator`, decision 0271's strategy side): what a rule builds a week or a month from its daily input with
//! (`crate::Tactics::input`), or an hour from its own 30-minute bars.
//!
//! A frame of a [`HigherTimeframePeriod`] period (whole minutes on the epoch, or a UTC day, week, month or quarter), fed one
//! bar at a time. Every option is off by default, and then a higher bar is handed out on the bar whose close ends its period,
//! never while it is in progress, and the first one starts at the first bar fed. The options, each a reading a script
//! platform gives its higher-timeframe call, which the strategy lab measures:
//!
//! - **lookahead** ([`HigherTimeframe::looking_ahead`]): each higher bar is handed out on the first bar of its period, at
//!   its final values, so the base series handed in must hold the bars still to come: an input's WHOLE series
//!   (`crate::Tactics::input_whole`, which a backtest serves a file marked `runs_on = "backtest"` alone), as
//!   `crate::higher::HigherTimeframeSourceAhead` reads it;
//! - **the history before the window, per frame kind** ([`HigherTimeframeHistoryBefore`]): a frame that reaches back is built from the base
//!   series' bars before the first bar fed as well, a frame that does not starts at that bar;
//! - **frames from a base series**: the history and the lookahead read come from a series handed in on the first bar fed,
//!   whose bars tile the frame (30-minute bars for a 2- or 3-hour frame, daily bars for a week or a month), not from the
//!   bars fed.
//!
//! A higher bar keeps its period's first bar's `funding`, `bid`, `ask` and `symbol`.
//!
//! **A bar is filed under the period its CLOSE lies in**, unless it opens on a period's start (`period_of`): a venue's day
//! that opens before a UTC midnight (OANDA's and FXCM's at 17:00 New York, 21:00 or 22:00 UTC) belongs to the week and the
//! month of the date it closes on, so Monday's day, opened on Sunday evening, is Monday's week's and the first of April's,
//! opened on the 31st of March, is April's. A bar on the UTC grid (a day from 00:00 UTC, a 30-minute bar) opens and closes
//! in one period and is filed as it always was. A period is handed out on the bar after which the next bar of the same
//! length would be filed under another one; a market that stops before its period's end (a five-day week) hands it out
//! when its next period's first bar comes, as it always did. The stored bars keep the venue's stamps (decision 0194).
//! The lookahead read hands a higher bar out on the first chart bar that OPENS in its period: the chart is the rule's own
//! bars, on the UTC grid.
//!
//! **A frame cut by its market's day** ([`HigherTimeframe::in_market`], decision 0329): its periods are the market's
//! ([`HigherTimeframePeriod::start_in`]: a day from the market's day start, a week from its Monday's, a month from its
//! first's, minutes on a grid from the day start, so the FX `4h` is OANDA's `H4`), and a period is handed out as soon as
//! the market trades no more before its end, at the close of its last trading day (the FX week on Friday at 17:00 New
//! York, a share's on Friday's last bar), never with the next period's first bar. A market whose days start at 00:00
//! UTC and always trade (a coin; [`vike_marketdata::interval::MarketDayUtc`], the default) takes the UTC periods and the
//! rule above, bit for bit. The frames a strategy FILE builds through `crate::higher` are cut by the market its broker
//! names for its own symbol (`vike_model::OrderBroker::market_day`, read through `crate::TacticsInput::market_day`).

use vike_marketdata::Bar;
use vike_marketdata::interval::{MarketDay, MarketDayUtc, bar_next_open, bar_open_in};
use vike_model::time::{floor_ms_to_utc_day, utc_day, utc_parts, utc_weekday};
use vike_model::{MS_PER_DAY, MS_PER_MINUTE, MS_PER_WEEK};
use vike_utility::calendar::{civil_from_days, days_from_civil};

/// A higher timeframe's period, aligned on UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HigherTimeframePeriod {
    /// Whole minutes, aligned on the epoch (240: 00:00, 04:00, ... UTC).
    Minutes(i64),
    /// From 00:00 UTC.
    Day,
    /// From Monday 00:00 UTC.
    Week,
    /// From the first, 00:00 UTC.
    Month,
    /// Three months from the first of January, April, July or October, 00:00 UTC.
    Quarter,
}

impl HigherTimeframePeriod {
    /// The start of the period `ts` lies in.
    pub fn start(self, ts: i64) -> i64 {
        match self {
            HigherTimeframePeriod::Minutes(m) => ts - ts.rem_euclid(m * MS_PER_MINUTE),
            HigherTimeframePeriod::Day => floor_ms_to_utc_day(ts),
            HigherTimeframePeriod::Week => (utc_day(ts) - i64::from(utc_weekday(ts))) * MS_PER_DAY,
            HigherTimeframePeriod::Month => {
                let (y, m, ..) = utc_parts(ts);
                days_from_civil(y, m, 1) * MS_PER_DAY
            }
            HigherTimeframePeriod::Quarter => {
                let (y, m, ..) = utc_parts(ts);
                days_from_civil(y, (m - 1) / 3 * 3 + 1, 1) * MS_PER_DAY
            }
        }
    }

    /// The end of the period that starts at `start`.
    pub fn end(self, start: i64) -> i64 {
        let months_on = |months: u32| {
            let (y, m, ..) = utc_parts(start);
            let m = m - 1 + months;
            days_from_civil(y + i64::from(m / 12), m % 12 + 1, 1) * MS_PER_DAY
        };
        match self {
            HigherTimeframePeriod::Minutes(m) => start + m * MS_PER_MINUTE,
            HigherTimeframePeriod::Day => start + MS_PER_DAY,
            HigherTimeframePeriod::Week => start + MS_PER_WEEK,
            HigherTimeframePeriod::Month => months_on(1),
            HigherTimeframePeriod::Quarter => months_on(3),
        }
    }

    /// The start of the period `ts` lies in, CUT BY `market`'s TRADING DAY (the module doc): [`Self::start`] for a
    /// market whose days start at 00:00 UTC; otherwise minutes on [`bar_open_in`]'s grid, and a day, a week (from
    /// Monday's day), a month (from the first's) or a quarter by the market's date of `ts`.
    pub fn start_in(self, ts: i64, market: &dyn MarketDay) -> i64 {
        if market.starts_at_utc_midnight() {
            return self.start(ts);
        }
        let date = market.trading_date(ts);
        let first_of = |months_back: u32| {
            let (y, m, _) = civil_from_days(date);
            market.date_start(days_from_civil(y, m - (m - 1) % months_back, 1))
        };
        match self {
            HigherTimeframePeriod::Minutes(m) => bar_open_in(ts, m * MS_PER_MINUTE, market),
            HigherTimeframePeriod::Day => market.date_start(date),
            // A date's weekday: 1970-01-01 was a Thursday, Monday is 0.
            HigherTimeframePeriod::Week => market.date_start(date - (date + 3).rem_euclid(7)),
            HigherTimeframePeriod::Month => first_of(1),
            HigherTimeframePeriod::Quarter => first_of(3),
        }
    }

    /// The end of the period that starts at `start` ([`Self::start_in`] of `market`): [`Self::end`] for a market
    /// whose days start at 00:00 UTC; otherwise the start of the next one, by the market's dates.
    pub fn end_in(self, start: i64, market: &dyn MarketDay) -> i64 {
        if market.starts_at_utc_midnight() {
            return self.end(start);
        }
        let date = market.trading_date(start);
        let months_on = |months: u32| {
            let (y, m, _) = civil_from_days(date);
            let m = m - 1 + months;
            market.date_start(days_from_civil(y + i64::from(m / 12), m % 12 + 1, 1))
        };
        match self {
            HigherTimeframePeriod::Minutes(m) => bar_next_open(start, m * MS_PER_MINUTE, market),
            HigherTimeframePeriod::Day => market.date_start(date + 1),
            HigherTimeframePeriod::Week => market.date_start(date + 7),
            HigherTimeframePeriod::Month => months_on(1),
            HigherTimeframePeriod::Quarter => months_on(3),
        }
    }
}

/// Which frames reach back before the first chart bar, by kind: a frame that does is built from every bar of its base
/// series that closed before that bar as well. The default reaches back with none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HigherTimeframeHistoryBefore {
    /// A day, a week, a month and a quarter.
    pub calendar: bool,
    /// A frame of minutes.
    pub intraday: bool,
}

impl HigherTimeframeHistoryBefore {
    /// Whether a frame of `every` reaches back.
    pub fn reaches_back(self, every: HigherTimeframePeriod) -> bool {
        match every {
            HigherTimeframePeriod::Minutes(_) => self.intraday,
            HigherTimeframePeriod::Day
            | HigherTimeframePeriod::Week
            | HigherTimeframePeriod::Month
            | HigherTimeframePeriod::Quarter => self.calendar,
        }
    }
}

/// The higher bars of one timeframe, built as the chart's bars come (the module doc has the options).
#[derive(Clone, Debug)]
pub struct HigherTimeframe {
    every: HigherTimeframePeriod,
    /// The market whose day cuts the periods ([`MarketDayUtc`] unless [`Self::in_market`] says another).
    market: &'static dyn MarketDay,
    /// The length of a chart bar.
    chart_ms: i64,
    /// Each higher bar on the first chart bar of its period, at its final values.
    ahead: bool,
    history: HigherTimeframeHistoryBefore,
    /// Whether the first chart bar has come.
    started: bool,
    /// The higher bar in progress.
    building: Option<Bar>,
    /// When `ahead`: every higher bar the base series makes from where the frame starts, and how many are handed out.
    whole: Option<(Vec<Bar>, usize)>,
}

impl HigherTimeframe {
    /// A frame of `every` over a chart of `chart_ms` bars, every option off.
    pub fn new(every: HigherTimeframePeriod, chart_ms: i64) -> Self {
        assert!(chart_ms > 0, "a chart bar has a length");
        HigherTimeframe {
            every,
            market: &MarketDayUtc,
            chart_ms,
            ahead: false,
            history: HigherTimeframeHistoryBefore::default(),
            started: false,
            building: None,
            whole: None,
        }
    }

    /// The lookahead read when `on` (off by default): each higher bar handed out on the first chart bar of its period, at
    /// its final values.
    pub fn looking_ahead(self, on: bool) -> Self {
        HigherTimeframe { ahead: on, ..self }
    }

    /// The frame kinds that reach back before the first chart bar (none by default).
    pub fn with_history(self, history: HigherTimeframeHistoryBefore) -> Self {
        HigherTimeframe { history, ..self }
    }

    /// The frame cut by `market`'s trading day, and each period handed out at the close of its last trading day (the
    /// module doc); [`MarketDayUtc`] by default.
    pub fn in_market(self, market: &'static dyn MarketDay) -> Self {
        HigherTimeframe { market, ..self }
    }

    /// Whether this frame reaches back before the first chart bar.
    pub fn reaches_back(&self) -> bool {
        self.history.reaches_back(self.every)
    }

    /// Feeds one chart bar and returns the higher bars it may see, oldest first: without lookahead the ones closed by its
    /// close (on the first bar of a frame that reaches back, every one of the base series' history before it as well; the
    /// bar in progress then holds what of its period came before that bar), with lookahead each one whose period starts by
    /// this bar, at its final values.
    ///
    /// `base` is the series the frame is built from and its bar length, read on the first chart bar only (`None` there is
    /// an empty one): its bars before that bar when the frame reaches back, and with lookahead its whole frame, from its
    /// first bar when the frame reaches back and from the first chart bar when it does not. A frame without either reads
    /// none of it.
    pub fn next(&mut self, bar: &Bar, base: Option<(&[Bar], i64)>) -> Vec<Bar> {
        let mut closed = Vec::new();
        if !self.started {
            self.started = true;
            let (bars, span) = base.unwrap_or((&[], self.chart_ms));
            let back = self.reaches_back();
            let cut = (self.every, self.market);
            if self.ahead {
                let from = if back { i64::MIN } else { bar.timestamp };
                let all = whole(cut, &bars[bars.partition_point(|b| b.timestamp < from)..], span);
                self.whole = Some((all, 0));
            } else if back {
                assert_eq!(
                    bar_open_in(bar.timestamp, span, self.market),
                    bar.timestamp,
                    "the first chart bar starts a base bar"
                );
                for b in bars.iter().take_while(|b| b.timestamp + span <= bar.timestamp) {
                    add(cut, &mut self.building, b, span, &mut closed);
                }
            }
        }
        if let Some((all, given)) = &mut self.whole {
            let start = self.every.start_in(bar.timestamp, self.market);
            let from = *given;
            *given += all[from..].iter().take_while(|b| b.timestamp <= start).count();
            return all[from..*given].to_vec();
        }
        let cut = (self.every, self.market);
        add(cut, &mut self.building, bar, self.chart_ms, &mut closed);
        let (ts, len) = (bar.timestamp, self.chart_ms);
        let period = period_of(cut, ts, len);
        if period_of(cut, ts + len, len) != period || self.trades_no_more(period, ts + len) {
            closed.extend(self.building.take());
        }
        closed
    }

    /// Whether the market trades no more from `close` to the end of the period that starts at `period`: its last
    /// trading day closed (the FX week on Friday at 17:00 New York). Never for a market that always trades.
    fn trades_no_more(&self, period: i64, close: i64) -> bool {
        match self.market.next_open(close) {
            // Open at the close (every bar of a market that always trades): no end to work out.
            Some(open) if open == close => false,
            open => open.is_none_or(|open| open >= self.every.end_in(period, self.market)),
        }
    }
}

/// A frame's period and the market whose day cuts it.
type Cut = (HigherTimeframePeriod, &'static dyn MarketDay);

/// The start of the period a bar of `len` ms opening at `ts` is filed under (the module doc): the one it opens when it opens
/// on that period's start, else the one its close lies in.
fn period_of((every, market): Cut, ts: i64, len: i64) -> i64 {
    let start = every.start_in(ts, market);
    if start == ts { start } else { every.start_in(ts + len - 1, market) }
}

/// Adds a bar of `len` ms to `building`, the higher bar of its period, closing the one before into `closed` when it starts a
/// new period.
fn add(cut: Cut, building: &mut Option<Bar>, bar: &Bar, len: i64, closed: &mut Vec<Bar>) {
    let start = period_of(cut, bar.timestamp, len);
    if let Some(b) = building.as_mut().filter(|b| b.timestamp == start) {
        b.high = b.high.max(bar.high);
        b.low = b.low.min(bar.low);
        b.close = bar.close;
        b.volume += bar.volume;
    } else {
        closed.extend(building.replace(Bar { timestamp: start, ..bar.clone() }));
    }
}

/// Every higher bar `bars` of `len` ms make, the last one as far as they go.
fn whole(cut: Cut, bars: &[Bar], len: i64) -> Vec<Bar> {
    let (mut building, mut all) = (None, Vec::new());
    for b in bars {
        add(cut, &mut building, b, len, &mut all);
    }
    all.extend(building);
    all
}

#[cfg(test)]
mod tests {
    use super::{HigherTimeframe, HigherTimeframeHistoryBefore, HigherTimeframePeriod};
    use vike_marketdata::Bar;
    use vike_marketdata::interval::MarketDay;

    const DAY_MS: i64 = 86_400_000;
    const HALF_HOUR_MS: i64 = 1_800_000;
    const JAN_2025: i64 = 1_735_689_600_000;

    #[test]
    fn periods_align_on_utc() {
        assert_eq!(HigherTimeframePeriod::Month.start(JAN_2025 + 5 * DAY_MS), JAN_2025);
        assert_eq!(
            HigherTimeframePeriod::Week.start(JAN_2025),
            JAN_2025 - 2 * DAY_MS,
            "2025-01-01 is a Wednesday"
        );
        let feb_2024 = 1_706_745_600_000;
        assert_eq!(
            HigherTimeframePeriod::Month
                .end(HigherTimeframePeriod::Month.start(feb_2024 + 28 * DAY_MS)),
            feb_2024 + 29 * DAY_MS,
            "a leap February"
        );
        assert_eq!(
            HigherTimeframePeriod::Month.end(JAN_2025 - DAY_MS),
            JAN_2025,
            "December runs into January"
        );
        assert_eq!(HigherTimeframePeriod::Minutes(240).start(JAN_2025 + 3 * 3_600_000), JAN_2025);
        assert_eq!(
            HigherTimeframePeriod::Minutes(180).start(JAN_2025 + 5 * 3_600_000),
            JAN_2025 + 3 * 3_600_000
        );
        assert_eq!(HigherTimeframePeriod::Day.start(JAN_2025 + DAY_MS - 1), JAN_2025);
        assert_eq!(HigherTimeframePeriod::Day.start(-1), -DAY_MS, "before 1970 floors down");
        // 2025-03-31 lies in the first quarter, which ends on 2025-04-01 (31 + 28 + 31 days); the fourth
        // runs into January.
        let quarter = HigherTimeframePeriod::Quarter;
        assert_eq!(quarter.start(JAN_2025 + 89 * DAY_MS), JAN_2025);
        assert_eq!(quarter.end(JAN_2025), JAN_2025 + 90 * DAY_MS);
        assert_eq!(quarter.start(JAN_2025 + 90 * DAY_MS), JAN_2025 + 90 * DAY_MS);
        let oct_2024 = JAN_2025 - 92 * DAY_MS;
        assert_eq!(quarter.start(JAN_2025 - 1), oct_2024);
        assert_eq!(quarter.end(oct_2024), JAN_2025, "October to December runs into January");
    }

    fn bar(ts: i64, i: f64) -> Bar {
        Bar::ohlcv(ts, i, i + 1.0, i - 1.0, i, 1.0)
    }

    fn ohlcv(b: &Bar) -> (i64, f64, f64, f64, f64, f64) {
        (b.timestamp, b.open, b.high, b.low, b.close, b.volume)
    }

    /// A day and one bar of 30-minute bars from 2025-01-01.
    fn half_hours() -> Vec<Bar> {
        (0..49).map(|i: i32| bar(JAN_2025 + i64::from(i) * HALF_HOUR_MS, i.into())).collect()
    }

    /// Feeds `bars` to `frame`, `base` on the first bar.
    fn feed(frame: &mut HigherTimeframe, bars: &[Bar], base: (&[Bar], i64)) -> Vec<Vec<Bar>> {
        bars.iter().enumerate().map(|(i, b)| frame.next(b, (i == 0).then_some(base))).collect()
    }

    #[test]
    fn a_higher_bar_is_seen_once_closed() {
        let bars = half_hours();
        let fed = feed(
            &mut HigherTimeframe::new(HigherTimeframePeriod::Day, HALF_HOUR_MS),
            &bars,
            (&[], DAY_MS),
        );
        assert!(fed[..47].iter().all(Vec::is_empty), "nothing closes before the day's last bar");
        assert_eq!(
            fed[47].iter().map(ohlcv).collect::<Vec<_>>(),
            [(JAN_2025, 0.0, 48.0, -1.0, 47.0, 48.0)],
            "the day closes with its last 30-minute bar, which it holds"
        );
        assert!(fed[48].is_empty(), "the next day is in progress");
    }

    #[test]
    fn lookahead_hands_out_each_bar_on_its_period_s_first_chart_bar() {
        let bars = half_hours();
        let mut ahead =
            HigherTimeframe::new(HigherTimeframePeriod::Day, HALF_HOUR_MS).looking_ahead(true);
        let fed = feed(&mut ahead, &bars, (&bars, HALF_HOUR_MS));
        assert!(
            fed[0].len() == 1 && fed[0][0].close == 47.0 && fed[1..48].iter().all(Vec::is_empty),
            "lookahead on: the whole day on its first bar"
        );
        assert_eq!(fed[48].iter().map(ohlcv).collect::<Vec<_>>(), [ohlcv(&bars[48])]);
    }

    #[test]
    fn history_reaches_back_by_frame_kind() {
        let bars = half_hours();
        let calendar = HigherTimeframeHistoryBefore { calendar: true, intraday: false };
        // The day before reaches a daily frame that reaches back; none reaches one that does not.
        let before = [bar(JAN_2025 - DAY_MS, 7.0)];
        let mut day =
            HigherTimeframe::new(HigherTimeframePeriod::Day, HALF_HOUR_MS).with_history(calendar);
        assert_eq!(
            day.next(&bars[0], Some((&before, DAY_MS))).iter().map(ohlcv).collect::<Vec<_>>(),
            [ohlcv(&before[0])]
        );
        let mut day = HigherTimeframe::new(HigherTimeframePeriod::Day, HALF_HOUR_MS);
        assert!(day.next(&bars[0], Some((&before, DAY_MS))).is_empty());
        // A 2-hour frame built from 30-minute bars starts at the first chart bar unless intraday frames reach back.
        let earlier: Vec<Bar> =
            (1..=4).map(|i| bar(JAN_2025 - i * HALF_HOUR_MS, 9.0)).rev().collect();
        let mut hours = HigherTimeframe::new(HigherTimeframePeriod::Minutes(120), HALF_HOUR_MS)
            .with_history(calendar);
        let fed = feed(&mut hours, &bars[..4], (&earlier, HALF_HOUR_MS));
        assert!(fed[..3].iter().all(Vec::is_empty), "no 2-hour bar from before the window");
        assert_eq!(
            fed[3].iter().map(ohlcv).collect::<Vec<_>>(),
            [(JAN_2025, 0.0, 4.0, -1.0, 3.0, 4.0)]
        );
        let intraday = HigherTimeframeHistoryBefore { calendar: false, intraday: true };
        let mut hours = HigherTimeframe::new(HigherTimeframePeriod::Minutes(120), HALF_HOUR_MS)
            .with_history(intraday);
        let fed = feed(&mut hours, &bars[..4], (&earlier, HALF_HOUR_MS));
        assert_eq!(
            fed[0].iter().map(ohlcv).collect::<Vec<_>>(),
            [(JAN_2025 - 7_200_000, 9.0, 10.0, 8.0, 9.0, 4.0)],
            "the 2 hours before the window, closed on the first chart bar"
        );
    }

    const HOUR_MS: i64 = 3_600_000;

    /// The UTC day number of a date.
    fn date(y: i64, m: u32, d: u32) -> i64 {
        vike_utility::calendar::days_from_civil(y, m, d)
    }

    /// A venue's day dated `d` (a UTC day number) that opens at `hour` UTC the evening before, its prices its date's number.
    fn evening_day(d: i64, hour: i64) -> Bar {
        bar((d - 1) * DAY_MS + hour * HOUR_MS, d as f64)
    }

    /// What a frame of `every` over days hands out on each day fed, as `crate::higher::HigherTimeframeSourceCalendar`
    /// feeds its daily input.
    fn by_day(every: HigherTimeframePeriod, days: &[Bar]) -> Vec<Vec<Bar>> {
        let mut frame = HigherTimeframe::new(every, DAY_MS);
        days.iter().map(|d| frame.next(d, None)).collect()
    }

    /// Each higher bar handed out, with the date of the day it was handed out on; a higher bar of days built by
    /// [`evening_day`] or [`midnight_day`] opens at its first date's number and closes at its last's.
    fn handed(days: &[Bar], fed: &[Vec<Bar>]) -> Vec<(i64, (i64, f64, f64, f64))> {
        let date_of = |d: &Bar| d.close as i64;
        let higher = |b: &Bar| (b.timestamp / DAY_MS, b.open, b.close, b.volume);
        days.iter()
            .zip(fed)
            .flat_map(|(d, out)| out.iter().map(move |b| (date_of(d), higher(b))))
            .collect()
    }

    /// A day from 00:00 UTC dated `d`, its prices its date's number.
    fn midnight_day(d: i64) -> Bar {
        bar(d * DAY_MS, d as f64)
    }

    /// OANDA's and FXCM's days open at 17:00 New York the evening before (22:00 UTC in winter, 21:00 from the clocks'
    /// change on Sunday 2026-03-08): each week holds its Monday to its Friday and each month its own dates, Monday's day
    /// opened on Sunday and the first of April's opened on the 31st of March included. A week, and a month that ends on
    /// a weekend, is handed out with its next period's first day, as a five-day market's whose days open at 00:00 UTC
    /// is (the frame knows no weekend); a month that ends on a weekday, on its last day.
    #[test]
    fn a_venue_day_from_the_evening_before_is_filed_under_the_date_it_closes_on() {
        let dates: Vec<i64> = (date(2026, 1, 5)..=date(2026, 4, 3))
            .filter(|&d| super::utc_weekday(d * DAY_MS) < 5)
            .collect();
        let fx: Vec<Bar> = dates
            .iter()
            .map(|&d| evening_day(d, if d < date(2026, 3, 9) { 22 } else { 21 }))
            .collect();
        let weeks = handed(&fx, &by_day(HigherTimeframePeriod::Week, &fx));
        let monday = |n: i64| date(2026, 1, 5) + 7 * n;
        let want: Vec<_> = (0..12)
            .map(|n| (monday(n + 1), (monday(n), monday(n) as f64, (monday(n) + 4) as f64, 5.0)))
            .collect();
        assert_eq!(weeks, want, "Monday to Friday, handed out with the next Monday's day");

        let months = handed(&fx, &by_day(HigherTimeframePeriod::Month, &fx));
        let (jan, feb, mar) = (date(2026, 1, 1), date(2026, 2, 1), date(2026, 3, 1));
        assert_eq!(
            months,
            [
                (date(2026, 2, 2), (jan, date(2026, 1, 5) as f64, date(2026, 1, 30) as f64, 20.0)),
                (date(2026, 3, 2), (feb, date(2026, 2, 2) as f64, date(2026, 2, 27) as f64, 20.0)),
                (date(2026, 3, 31), (mar, date(2026, 3, 2) as f64, date(2026, 3, 31) as f64, 22.0)),
            ],
            "March is handed out on its last day, the 31st's opened on the 30th at 21:00 UTC; April's first day is the 1st's"
        );

        // A five-day market whose days open at 00:00 UTC hands out the same weeks and months on the same dates.
        let midnight: Vec<Bar> = dates.iter().map(|&d| midnight_day(d)).collect();
        assert_eq!(handed(&midnight, &by_day(HigherTimeframePeriod::Week, &midnight)), weeks);
        assert_eq!(handed(&midnight, &by_day(HigherTimeframePeriod::Month, &midnight)), months);
    }

    /// A seven-day market on New York days through both clock changes: Sunday 2026-03-08's day lasts 23 hours (22:00 to
    /// 21:00 UTC) and Sunday 2026-11-01's 25 (21:00 to 22:00 UTC). Each week still holds its Monday to its Sunday and is
    /// handed out on its Sunday's day; October is handed out on the 31st's day and November starts with the 1st's.
    #[test]
    fn a_clock_change_inside_a_week_moves_no_day_to_another_week() {
        let spring: Vec<Bar> = (date(2026, 3, 2)..=date(2026, 3, 16))
            .map(|d| evening_day(d, if d <= date(2026, 3, 8) { 22 } else { 21 }))
            .collect();
        let week = |mon: i64| (mon, mon as f64, (mon + 6) as f64, 7.0);
        assert_eq!(
            handed(&spring, &by_day(HigherTimeframePeriod::Week, &spring)),
            [
                (date(2026, 3, 8), week(date(2026, 3, 2))),
                (date(2026, 3, 15), week(date(2026, 3, 9)))
            ]
        );
        let autumn: Vec<Bar> = (date(2026, 10, 26)..=date(2026, 11, 2))
            .map(|d| evening_day(d, if d <= date(2026, 11, 1) { 21 } else { 22 }))
            .collect();
        assert_eq!(
            handed(&autumn, &by_day(HigherTimeframePeriod::Week, &autumn)),
            [(date(2026, 11, 1), week(date(2026, 10, 26)))]
        );
        let october = handed(&autumn, &by_day(HigherTimeframePeriod::Month, &autumn));
        assert_eq!(
            october,
            [(
                date(2026, 10, 31),
                (date(2026, 10, 1), date(2026, 10, 26) as f64, date(2026, 10, 31) as f64, 6.0)
            )]
        );
    }

    /// The frame before a bar was filed by its close: each bar by its open, a period closed when a bar's close reached
    /// its end, `history` added before the first chart bar. Returns what each chart bar handed out and the bar left in
    /// progress.
    fn by_open(
        every: HigherTimeframePeriod,
        chart_ms: i64,
        history: &[Bar],
        chart: &[Bar],
    ) -> (Vec<Vec<Bar>>, Option<Bar>) {
        let add = |building: &mut Option<Bar>, bar: &Bar, closed: &mut Vec<Bar>| {
            let start = every.start(bar.timestamp);
            match building.as_mut().filter(|b| b.timestamp == start) {
                Some(b) => {
                    b.high = b.high.max(bar.high);
                    b.low = b.low.min(bar.low);
                    b.close = bar.close;
                    b.volume += bar.volume;
                }
                None => closed.extend(building.replace(Bar { timestamp: start, ..bar.clone() })),
            }
        };
        let mut building = None;
        let fed = chart
            .iter()
            .enumerate()
            .map(|(i, bar)| {
                let mut closed = Vec::new();
                if i == 0 {
                    for b in history {
                        add(&mut building, b, &mut closed);
                    }
                }
                add(&mut building, bar, &mut closed);
                if bar.timestamp + chart_ms >= every.end(every.start(bar.timestamp)) {
                    closed.extend(building.take());
                }
                closed
            })
            .collect();
        (fed, building)
    }

    /// Bars on the UTC grid (days from 00:00 UTC, as binance, bybit, hyperliquid, dukascopy, yahoo and ibkr store them,
    /// and 30-minute, 4-hour and daily chart bars) give the very frames they gave when a bar was filed by its open, on
    /// every path: fed one by one, reaching back, and built whole for the lookahead read.
    #[test]
    fn bars_on_the_utc_grid_give_the_frames_they_always_gave() {
        use HigherTimeframePeriod::{Day, Minutes, Month, Quarter, Week};
        let first = date(2024, 1, 1);
        let held = |d: i64| d % 11 != 5 && !(300..315).contains(&(d - first));
        let weekday = |d: i64| super::utc_weekday(d * DAY_MS);
        // Every day (crypto), the weekdays (shares), and the weekdays with Sunday's stub (dukascopy's FX), with holes.
        let shapes: [&dyn Fn(i64) -> bool; 3] =
            [&|_: i64| true, &|d: i64| weekday(d) < 5 && d % 37 != 3, &|d: i64| weekday(d) != 5];
        for keep in shapes {
            let days: Vec<Bar> =
                (first..first + 900).filter(|&d| held(d) && keep(d)).map(midnight_day).collect();
            for every in [Day, Week, Month, Quarter] {
                let (fed, left) = by_open(every, DAY_MS, &[], &days);
                assert_eq!(by_day(every, &days), fed, "{every:?}");
                let all: Vec<Bar> = fed.into_iter().flatten().chain(left).collect();
                let utc =
                    (every, &vike_marketdata::interval::MarketDayUtc as &'static dyn MarketDay);
                assert_eq!(super::whole(utc, &days, DAY_MS), all, "{every:?} whole");
            }
        }
        let days: Vec<Bar> = (first..first + 120).filter(|&d| held(d)).map(midnight_day).collect();
        let stamps = |len: i64, n: i64| {
            let from = (first + 100) * DAY_MS;
            (0..n).filter(move |i| i % 13 != 4).map(move |i| from + i * len)
        };
        for (len, n) in [(HALF_HOUR_MS, 600), (4 * HOUR_MS, 200), (DAY_MS, 40)] {
            let chart: Vec<Bar> = stamps(len, n).map(|ts| bar(ts, (ts / len) as f64)).collect();
            for every in [Minutes(30), Minutes(60), Minutes(120), Minutes(240), Day, Week, Month] {
                let fed = feed(&mut HigherTimeframe::new(every, len), &chart, (&[], len));
                assert_eq!(fed, by_open(every, len, &[], &chart).0, "{every:?} over {len} ms");
                let calendar = HigherTimeframeHistoryBefore { calendar: true, intraday: false };
                let mut back = HigherTimeframe::new(every, len).with_history(calendar);
                if back.reaches_back() {
                    let before = &days
                        [..days.partition_point(|d| d.timestamp + DAY_MS <= chart[0].timestamp)];
                    let fed = feed(&mut back, &chart, (&days, DAY_MS));
                    assert_eq!(
                        fed,
                        by_open(every, len, before, &chart).0,
                        "{every:?} back over {len} ms"
                    );
                }
            }
        }
    }

    /// The FX week's market: `vike-venues`' calendar (a dev edge), the one a frame of an FX pair is cut by.
    const FX: &vike_venues::SessionCalendar = &vike_venues::session::FX_WEEK;

    /// The FX trading day dated `d` (a UTC day number), from 17:00 New York the evening before as OANDA and FXCM
    /// stamp it, its prices its date's number.
    fn fx_day(d: i64) -> Bar {
        bar(FX.date_start(d), d as f64)
    }

    /// What a frame of `every` over days, cut by `market`'s day, hands out on each day fed: `(the date of the day it
    /// was handed out on, the higher bar's stamp, open, close, volume)`.
    fn handed_in(
        every: HigherTimeframePeriod,
        market: &'static dyn MarketDay,
        days: &[Bar],
    ) -> Vec<(i64, i64, f64, f64, f64)> {
        let mut frame = HigherTimeframe::new(every, DAY_MS).in_market(market);
        days.iter()
            .flat_map(|d| {
                let on = d.close as i64;
                frame
                    .next(d, None)
                    .into_iter()
                    .map(move |b| (on, b.timestamp, b.open, b.close, b.volume))
            })
            .collect()
    }

    /// **The FX week and month, cut by the FX day, are handed out at the close of their last trading day** (decision
    /// 0329): each week runs from its Monday's day (Sunday 17:00 New York: 22:00 UTC in winter, 21:00 from the change
    /// on Sunday 2026-03-08) to its Friday's and is handed out on Friday's day, at Friday's 17:00 New York close, not
    /// with the next Monday's; January and February on their last Friday, March on Tuesday the 31st.
    #[test]
    fn an_fx_week_and_month_are_handed_out_at_the_close_of_their_last_trading_day() {
        let dates: Vec<i64> = (date(2026, 1, 5)..=date(2026, 4, 3))
            .filter(|&d| super::utc_weekday(d * DAY_MS) < 5)
            .collect();
        let fx: Vec<Bar> = dates.iter().map(|&d| fx_day(d)).collect();
        let monday = |n: i64| date(2026, 1, 5) + 7 * n;
        let want: Vec<_> = (0..13)
            .map(|n| {
                let m = monday(n);
                (m + 4, FX.date_start(m), m as f64, (m + 4) as f64, 5.0)
            })
            .collect();
        assert_eq!(handed_in(HigherTimeframePeriod::Week, FX, &fx), want);
        assert_eq!(FX.date_start(monday(9)), (date(2026, 3, 8)) * DAY_MS + 21 * HOUR_MS, "summer");
        let month = |first: i64, from: i64, to: i64, days: f64| {
            (to, FX.date_start(first), from as f64, to as f64, days)
        };
        assert_eq!(
            handed_in(HigherTimeframePeriod::Month, FX, &fx),
            [
                month(date(2026, 1, 1), date(2026, 1, 5), date(2026, 1, 30), 20.0),
                month(date(2026, 2, 1), date(2026, 2, 2), date(2026, 2, 27), 20.0),
                month(date(2026, 3, 1), date(2026, 3, 2), date(2026, 3, 31), 22.0),
            ]
        );
    }

    /// **Fed 30-minute bars, the FX week is handed out on the bar that closes at Friday's 17:00 New York** (22:00 UTC
    /// in winter, 21:00 in summer), and the FX `4h` frame opens at 22, 02 and 06 UTC in winter, where OANDA's `H4` does.
    #[test]
    fn on_half_hours_the_fx_week_closes_at_friday_17_new_york_and_the_4h_is_oanda_s() {
        for (sunday, close) in [
            (date(2026, 1, 4), date(2026, 1, 9) * DAY_MS + 22 * HOUR_MS),
            (date(2026, 7, 5), date(2026, 7, 10) * DAY_MS + 21 * HOUR_MS),
        ] {
            let open = FX.date_start(sunday + 1);
            let next_week = FX.date_start(sunday + 8);
            let mut chart: Vec<Bar> = (0..)
                .map(|i| open + i * HALF_HOUR_MS)
                .take_while(|&ts| ts < close)
                .map(|ts| bar(ts, 1.0))
                .collect();
            chart.push(bar(next_week, 2.0));
            let fed = feed(
                &mut HigherTimeframe::new(HigherTimeframePeriod::Week, HALF_HOUR_MS).in_market(FX),
                &chart,
                (&[], HALF_HOUR_MS),
            );
            let at: Vec<(usize, i64, f64)> = fed
                .iter()
                .enumerate()
                .flat_map(|(i, out)| out.iter().map(move |b| (i, b.timestamp, b.volume)))
                .collect();
            let last = chart.len() - 2;
            assert_eq!(at, [(last, open, (last + 1) as f64)], "handed out on Friday's last bar");
            assert_eq!(chart[last].timestamp + HALF_HOUR_MS, close);
        }
        let open = FX.date_start(date(2026, 1, 5));
        let chart: Vec<Bar> = (0..24).map(|i| bar(open + i * HALF_HOUR_MS, 1.0)).collect();
        let fed = feed(
            &mut HigherTimeframe::new(HigherTimeframePeriod::Minutes(240), HALF_HOUR_MS)
                .in_market(FX),
            &chart,
            (&[], HALF_HOUR_MS),
        );
        let hours: Vec<i64> =
            fed.iter().flatten().map(|b| b.timestamp.rem_euclid(DAY_MS) / HOUR_MS).collect();
        assert_eq!(hours, [22, 2, 6]);
    }

    /// **A coin's calendar cuts as the frame always did**: over every day shape and chart length of
    /// `bars_on_the_utc_grid_give_the_frames_they_always_gave`, a frame in the 24/7 market hands out the very bars of
    /// one in no market, call by call.
    #[test]
    fn a_frame_in_the_crypto_market_is_the_frame_in_none() {
        use HigherTimeframePeriod::{Day, Minutes, Month, Quarter, Week};
        let crypto: &'static dyn MarketDay = &vike_venues::session::CRYPTO_24_7;
        let first = date(2024, 1, 1);
        let days: Vec<Bar> =
            (first..first + 900).filter(|d| d % 11 != 5).map(midnight_day).collect();
        for every in [Day, Week, Month, Quarter] {
            let mut market = HigherTimeframe::new(every, DAY_MS).in_market(crypto);
            let plain = by_day(every, &days);
            let fed: Vec<Vec<Bar>> = days.iter().map(|d| market.next(d, None)).collect();
            assert_eq!(fed, plain, "{every:?}");
        }
        let chart: Vec<Bar> = (0..900)
            .filter(|i| i % 13 != 4)
            .map(|i| bar(first * DAY_MS + i * HALF_HOUR_MS, 1.0))
            .collect();
        for every in [Minutes(60), Minutes(240), Day, Week, Month] {
            let plain =
                feed(&mut HigherTimeframe::new(every, HALF_HOUR_MS), &chart, (&[], HALF_HOUR_MS));
            let mut market = HigherTimeframe::new(every, HALF_HOUR_MS).in_market(crypto);
            assert_eq!(feed(&mut market, &chart, (&[], HALF_HOUR_MS)), plain, "{every:?}");
        }
    }
}
