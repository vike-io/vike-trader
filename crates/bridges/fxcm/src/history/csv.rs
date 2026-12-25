//! One archive file's CSV rows: the strict parse, the mid, and the 17:00 New York stamp rule.

use vike_marketdata::Bar;
use vike_model::{MS_PER_DAY, MS_PER_HOUR};
use vike_utility::calendar::{civil_from_days, days_from_civil};
use vike_venues::session::new_york_utc_offset_min;

use crate::refusals::RefusalFxcmArchiveFile;

use super::{Grain, HEADER};

/// The mid bars of one file. Strict: a drifted header, a row that is not nine fields, a price that
/// is not a positive finite number, a time that is not strictly after the previous row's, and (D1) a
/// stamp that is not 17:00 New York each fail the WHOLE file, naming the row — a half-read file would
/// be stored under a spent commit key. Whitespace around a price is the one thing forgiven.
pub(super) fn parse_csv(text: &str, grain: Grain) -> Result<Vec<Bar>, RefusalFxcmArchiveFile> {
    let mut lines = text.lines();
    match lines.next() {
        Some(HEADER) => {}
        other => {
            let got = other.unwrap_or("").to_string();
            return Err(RefusalFxcmArchiveFile::UnexpectedHeader { got, want: HEADER });
        }
    }
    let mut bars: Vec<Bar> = Vec::new();
    for (n, line) in lines.enumerate().filter(|(_, l)| !l.is_empty()) {
        let row = n + 2;
        let fields: Vec<&str> = line.split(',').collect();
        let [stamp, prices @ ..] = fields.as_slice() else { unreachable!("split yields one") };
        if prices.len() != 8 {
            return Err(RefusalFxcmArchiveFile::FieldCount { row, fields: prices.len() + 1 });
        }
        let ts = parse_stamp(stamp)
            .ok_or_else(|| RefusalFxcmArchiveFile::BadTime { row, stamp: stamp.to_string() })?;
        let mut p = [0.0f64; 8];
        for (slot, raw) in p.iter_mut().zip(prices) {
            // The 2019 `D1` files pad every price with a leading space (`, 109.68400`).
            *slot =
                raw.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).ok_or_else(
                    || RefusalFxcmArchiveFile::BadPrice { row, raw: raw.to_string() },
                )?;
        }
        if bars.last().is_some_and(|previous| ts <= previous.timestamp) {
            return Err(RefusalFxcmArchiveFile::NotAfter { row, stamp: stamp.to_string() });
        }
        if grain == Grain::D1 && !is_new_york_close(ts) {
            return Err(RefusalFxcmArchiveFile::NotNewYorkClose { row, stamp: stamp.to_string() });
        }
        let mid = |bid: f64, ask: f64| (bid + ask) / 2.0;
        bars.push(Bar {
            timestamp: ts,
            open: mid(p[0], p[4]),
            high: mid(p[1], p[5]),
            low: mid(p[2], p[6]),
            close: mid(p[3], p[7]),
            volume: 0.0,
            symbol: None,
        });
    }
    Ok(bars)
}

/// `MM/DD/YYYY HH:MM:SS.mmm` (UTC, American order) → epoch milliseconds, or `None` for anything
/// else — including a date no calendar holds.
fn parse_stamp(s: &str) -> Option<i64> {
    let (date, time) = s.split_once(' ')?;
    let (hms, millis) = time.split_once('.')?;
    let number = |t: &str| {
        (!t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
            .then(|| t.parse::<i64>().ok())
            .flatten()
    };
    let mut d = date.split('/');
    let (month, day, year) = (number(d.next()?)?, number(d.next()?)?, number(d.next()?)?);
    let mut t = hms.split(':');
    let (hour, minute, second) = (number(t.next()?)?, number(t.next()?)?, number(t.next()?)?);
    let millis = if millis.len() == 3 { number(millis)? } else { return None };
    if d.next().is_some() || t.next().is_some() || !(1970..=2200).contains(&year) {
        return None;
    }
    let days = days_from_civil(year, u32::try_from(month).ok()?, u32::try_from(day).ok()?);
    // A date the calendar does not hold (31 February) rolls over; the round trip catches it.
    if civil_from_days(days) != (year, u32::try_from(month).ok()?, u32::try_from(day).ok()?) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    Some(days * MS_PER_DAY + ((hour * 60 + minute) * 60 + second) * 1000 + millis)
}

/// The UTC hour of 17:00 New York on the UTC calendar day `day`: 21 while US daylight saving is in
/// force (from the second Sunday of March, inclusive, to the first Sunday of November, exclusive —
/// 17:00 is after the 02:00 switch on both days), else 22. `None` before 2007, whose rule differed
/// (the shared `vike_venues::session::new_york_utc_offset_min` reads every year as 2007's). The rule
/// is asked at 21:00 UTC, the earlier of the two answers, which is after either day's switch.
pub(super) fn ny_close_utc_hour(day: i64) -> Option<i64> {
    (civil_from_days(day).0 >= 2007)
        .then(|| 17 + new_york_utc_offset_min(day * MS_PER_DAY + 21 * MS_PER_HOUR) / 60)
}

/// Whether `ts` is exactly 17:00 New York on its UTC day.
pub(super) fn is_new_york_close(ts: i64) -> bool {
    ny_close_utc_hour(ts.div_euclid(MS_PER_DAY))
        .is_some_and(|hour| ts.rem_euclid(MS_PER_DAY) == hour * 3_600_000)
}
