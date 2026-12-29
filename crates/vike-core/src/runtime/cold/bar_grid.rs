//! COLD: whole, no hot half: the calendar grid of an input's series (behind `RARE_INPUTS`), of a live moment's
//! expected series at its open, of a strategy's set at a moment's close and of a restart's tail; no usual run's bar,
//! order or fill reaches it.
//!
//! A bar series' GRID under its market's trading calendar (decision 0271): which bar periods hold a bar, as
//! the series a venue stores them in does. The inputs read it to know the bar an input should get next and
//! when its market's open time ran past it (`runtime/cold/inputs.rs`), and a restart reads it to count the bar a
//! journaled fill fell in from the `Snapshot`'s bar clock (`runtime/mount/closed_trades.rs`).
//!
//! A bar opens on the grid of its length, from the series' own stamps (decision 0194: a venue's bar keeps its
//! stamp): a series whose bars lie on its market's CUT (`vike_marketdata::interval::bar_open_in` over the calendar,
//! decision 0329: an FX day from 17:00 New York in both seasons, a venue's four-hour bar from it) steps on that cut
//! (`bar_next_open`), the function every bar WE cut is cut by; any other (a day a venue rolls at UTC midnight or at
//! another fixed UTC hour, an hour) steps by the plain `interval_ms`. A period holds a bar when the market traded at
//! some minute of it (`SessionCalendar::is_open_civil`), so the market's closed hours hold none. Without a calendar
//! (a market open every minute, or one whose class no kept row states) every period holds a bar. Holidays are not
//! in the calendar: a holiday's periods count as traded.

use vike_marketdata::interval::{bar_next_open, bar_open_in};
use vike_venues::SessionCalendar;

/// Whether a bar opened at `open`, `interval_ms` long, lies on `calendar`'s cut: the series is one cut by its
/// market's day, and steps on that cut.
///
/// How often: once per step of the grid under a calendar ([`step`]), and once per [`first_traded`] whose period holds
/// no open.
fn on_cut(open: i64, interval_ms: i64, calendar: &SessionCalendar) -> bool {
    bar_open_in(open, interval_ms, calendar) == open
}

/// The open of the bar after the one opened at `open`, `interval_ms` long: the next of `calendar`'s cut for a bar on
/// it, else `open + interval_ms`.
///
/// How often: once or more per bar the grid walks: [`next_bar`], [`first_traded`], [`bar_at`].
fn step(open: i64, interval_ms: i64, calendar: Option<&SessionCalendar>) -> i64 {
    match calendar {
        Some(c) if on_cut(open, interval_ms, c) => bar_next_open(open, interval_ms, c),
        _ => open.saturating_add(interval_ms),
    }
}

/// The open of the first period at or after the one opened at `period` in which the market trades: `period`
/// itself without a calendar or while the market trades in it, else the period that holds its next open.
///
/// How often: once per [`next_bar`], and per traded period [`bar_at`] counts under a calendar.
fn first_traded(period: i64, interval_ms: i64, calendar: Option<&SessionCalendar>) -> i64 {
    let Some(c) = calendar else { return period };
    let end = step(period, interval_ms, calendar);
    let Some(open) = c.next_open_civil(period) else { return period };
    if open < end {
        return period;
    }
    if on_cut(period, interval_ms, c) {
        // On the market's cut: the bar of the cut that holds the open (the FX `4h` after a weekend of a change of
        // the clocks opens at the week's open, as OANDA's `H4` does, where a jump of whole periods would miss it).
        return bar_open_in(open, interval_ms, c);
    }
    if interval_ms < vike_model::MS_PER_DAY {
        // UTC-aligned: jump straight to the period that holds the open.
        return period.saturating_add((open - period).div_euclid(interval_ms) * interval_ms);
    }
    let mut p = period;
    while step(p, interval_ms, calendar) <= open {
        p = step(p, interval_ms, calendar);
    }
    p
}

/// **The bar a series whose newest bar opened at `last` should get next**, `(open, close)`: the bar of the first
/// period after it that the market trades in. A live moment closing then waits for it (`runtime/moment.rs`), and a
/// bar that arrives opened past its open shows a hole.
///
/// How often: once per bar of an input (`refresh_due`) and per stale test of an input behind its feed (`stale_at`),
/// once per series of the venue when a live moment opens (`expected_series`), once per series a released moment missed
/// (`release_moment`), and once per series of a strategy's set when a moment closes.
pub(in crate::runtime) fn next_bar(
    last: i64,
    interval_ms: i64,
    calendar: Option<&SessionCalendar>,
) -> (i64, i64) {
    let open = first_traded(step(last, interval_ms, calendar), interval_ms, calendar);
    (open, step(open, interval_ms, calendar))
}

/// **The instant from which a series whose newest bar CLOSED at `close` is STALE**: the plain rule (two of its
/// bars after the close) without a calendar; with one, once the market's OPEN time since the close passed two of
/// its bars (closed hours do not count, and a bar that is only late holds nothing before that). Walked a minute at
/// a time over the open time and jumped over the closed time.
///
/// How often: once per bar of an input.
pub(in crate::runtime) fn stale_from(
    close: i64,
    interval_ms: i64,
    calendar: Option<&SessionCalendar>,
) -> i64 {
    let margin = interval_ms.saturating_mul(2);
    let Some(c) = calendar else { return close.saturating_add(margin) };
    let (mut t, mut open_ms) = (close, 0_i64);
    while open_ms < margin {
        if c.is_open_civil(t) {
            open_ms += vike_model::MS_PER_MINUTE;
            t += vike_model::MS_PER_MINUTE;
        } else {
            match c.next_open_civil(t) {
                Some(next) if next > t => t = next,
                _ => return i64::MAX,
            }
        }
    }
    t
}

/// **The index of the bar a fill at `ts` falls in**, counted from a series' newest closed bar (opened at
/// `clock_ts`, index `clock_index`): `clock_index` plus every period after it, up to the one `ts` falls in, that
/// the market traded in (a series stores no bar for a closed period). What `closed_trades.rs`'s `bar_of` counts over
/// the series itself, without it.
///
/// How often: once per fill of a restart's tail.
pub(in crate::runtime) fn bar_at(
    (clock_ts, clock_index): (i64, usize),
    interval_ms: i64,
    calendar: Option<&SessionCalendar>,
    ts: i64,
) -> usize {
    if interval_ms <= 0 || ts < clock_ts {
        return clock_index;
    }
    if calendar.is_none() {
        let periods = usize::try_from((ts - clock_ts).div_euclid(interval_ms)).unwrap_or(0);
        return clock_index.saturating_add(periods);
    }
    let mut index = clock_index;
    let mut p = clock_ts;
    loop {
        let next = first_traded(step(p, interval_ms, calendar), interval_ms, calendar);
        if next > ts {
            return index;
        }
        index += 1;
        p = next;
    }
}
