//! The week walk: which archive file holds which trading week, and the market's weekly calendar.

use std::collections::{BTreeMap, HashMap};

use vike_marketdata::Bar;
use vike_model::time::utc_weekday;
use vike_model::{MS_PER_DAY, MS_PER_HOUR};
use vike_utility::calendar::{civil_from_days, days_from_civil};

use crate::refusals::{RefusalFxcmArchiveFile, RefusalFxcmHistory};

use super::csv::ny_close_utc_hour;
use super::wire::{Wire, get_with_retries};
use super::{Answer, Attempt, Grain, WeekFloor, decode, fetch_failure};

// ------------------------------------------------------------------------------------------------
// the week walk: which file holds which week
// ------------------------------------------------------------------------------------------------

/// Finds each trading week's file WITHOUT trusting the number in its name (module doc, first trap).
pub(super) struct WeekWalk<'a, W: Wire> {
    wire: &'a mut W,
    /// The archive's base ([`KlineSourceFxcm::from_urls`]).
    archive: &'a str,
    grain: Grain,
    pair: &'a str,
    /// Downloaded weeks not yet used, by the Monday their OWN rows say. A candidate that held another
    /// week lands here, and is usually the next request's answer.
    cache: BTreeMap<i64, Vec<Bar>>,
    /// Every `(year, number)` URL asked so far: `None` = answered with usable rows (their week is in
    /// `cache` or already used), `Some(answer)` = no file, or unusable and why. Nothing is asked twice.
    asked: HashMap<(i64, u32), Option<Answer>>,
    /// The offset from the ISO week that worked last — tried first, so a regime costs one request a week.
    pub(super) offset: i32,
    /// What a file's kept rows must show to count as a week ([`Grain::week_floor`]).
    floor: WeekFloor,
}

/// What [`WeekWalk::week`] found: the week's kept rows, or the URLs tried that gave none.
#[derive(Debug)]
pub(super) enum Week {
    Rows(Vec<Bar>),
    Missing(Vec<Attempt>),
}

impl<'a, W: Wire> WeekWalk<'a, W> {
    pub(super) fn new(
        wire: &'a mut W,
        archive: &'a str,
        grain: Grain,
        pair: &'a str,
        floor: WeekFloor,
    ) -> Self {
        let (cache, asked) = (BTreeMap::new(), HashMap::new());
        Self { wire, archive, grain, pair, cache, asked, offset: 0, floor }
    }

    /// The kept rows of the trading week whose Monday is the UTC day `monday`, or — in
    /// [`Week::Missing`] — every candidate URL tried and what it answered. A transport failure is the
    /// `Err`; an ABSENT week is not, so the caller can go on and find every hole in one pass.
    pub(super) fn week(&mut self, monday: i64) -> Result<Week, RefusalFxcmHistory> {
        if let Some(bars) = self.cache.remove(&monday) {
            return Ok(Week::Rows(bars));
        }
        let mut tried: Vec<Attempt> = Vec::new();
        for (year, number, offset) in week_candidates(monday, self.offset) {
            let url = format!(
                "{}/{}/{}/{year}/{number}.csv.gz",
                self.archive,
                self.grain.dir(),
                self.pair
            );
            match self.asked.get(&(year, number)) {
                Some(None) => continue, // its week is cached under the Monday its own rows state
                Some(Some(answer)) => {
                    tried.push(Attempt { url, answer: answer.clone() });
                    continue;
                }
                None => {}
            }
            let Some(body) = get_with_retries(self.wire, &url)? else {
                self.asked.insert((year, number), Some(Answer::NoFile));
                tried.push(Attempt { url, answer: Answer::NoFile });
                continue;
            };
            // What was stamped while the market was shut is not kept, so the floor judges the week.
            let bars = open_rows(
                decode(&body, self.grain).map_err(|why| fetch_failure(&url, why))?,
                self.grain,
            );
            // A 200 is not proof of a whole week either: 2025/26 holds one Friday evening.
            if let Some(why) = self.floor.truncation(&bars) {
                self.asked.insert((year, number), Some(Answer::Unusable(why.clone())));
                tried.push(Attempt { url, answer: Answer::Unusable(why) });
                continue;
            }
            self.asked.insert((year, number), None);
            let (Some(first), Some(last)) = (bars.first(), bars.last()) else { continue };
            // THE FILE'S OWN DATES decide which week it is.
            let actual = trading_monday(first.timestamp);
            // Kept rows never fall on a Saturday, so one at or after the next Sunday's midnight is
            // the next week's open: the file spans two weeks and is not a weekly file.
            if last.timestamp >= (actual + 6) * MS_PER_DAY {
                return Err(fetch_failure(&url, RefusalFxcmArchiveFile::PastOneWeek));
            }
            tracing::debug!(
                target: "vike_fxcm::history",
                "{url}: holds the trading week of UTC day {actual} (asked for {monday})"
            );
            self.cache.entry(actual).or_insert(bars);
            if actual == monday {
                if let Some(offset) = offset {
                    self.offset = offset;
                }
                if let Some(bars) = self.cache.remove(&monday) {
                    return Ok(Week::Rows(bars));
                }
            }
        }
        Ok(Week::Missing(tried))
    }
}

/// `(year, number, offset)` of the URLs that may hold the trading week whose Monday is the UTC day
/// `monday`, most likely first.
///
/// * **The year-edge week, first, when it applies.** Measured: a week whose Sunday open falls in the
///   PREVIOUS calendar year but whose Monday is ISO week 1 (29 December .. 1 January) is filed under
///   the old year as number 53 — `2018/53`, `2019/53`, `2023/53` and `2025/53` — and the new year
///   has no `/1` for it (the README's own `2020/1` is that absence). `offset` is `None`: this is
///   not a drift of the ISO number and must not move [`WeekWalk`]'s memo.
/// * **The ISO week, and one either side**, `first` leading: 2020..2025 follow the ISO week of the
///   Monday (offset 0) and 2015 and 2026 are one lower (offset −1). A number outside the ISO year
///   wraps into the neighbouring year, as the ISO calendar does.
pub(super) fn week_candidates(monday: i64, first: i32) -> Vec<(i64, u32, Option<i32>)> {
    let (iso_year, iso_week) = iso_week_of(monday);
    let sunday_year = civil_from_days(monday - 1).0;
    let mut out = Vec::new();
    if sunday_year != iso_year {
        out.push((sunday_year, 53, None));
    }
    let mut offsets = vec![first];
    offsets.extend([0, -1, 1].into_iter().filter(|o| *o != first));
    for off in offsets {
        let (mut year, mut number) = (iso_year, i64::from(iso_week) + i64::from(off));
        if number < 1 {
            year -= 1;
            number += i64::from(weeks_in_iso_year(year));
        } else if number > i64::from(weeks_in_iso_year(year)) {
            number -= i64::from(weeks_in_iso_year(year));
            year += 1;
        }
        out.push((year, u32::try_from(number).unwrap_or(1), Some(off)));
    }
    out
}

/// Monday = 0 .. Sunday = 6 of a UTC day number.
pub(super) fn weekday(day: i64) -> i64 {
    i64::from(utc_weekday(day * MS_PER_DAY))
}

/// ISO year and week number of the week whose Monday is the UTC day `monday`.
pub(super) fn iso_week_of(monday: i64) -> (i64, u32) {
    let thursday = monday + 3;
    let year = civil_from_days(thursday).0;
    (year, u32::try_from((thursday - days_from_civil(year, 1, 1)) / 7 + 1).unwrap_or(1))
}

/// How many weeks the ISO year `year` has (52 or 53): the week of 28 December, which always lies in
/// the last one.
pub(super) fn weeks_in_iso_year(year: i64) -> u32 {
    let dec28 = days_from_civil(year, 12, 28);
    iso_week_of(dec28 - weekday(dec28)).1
}

/// The Monday (UTC day number) of the trading week a row at `ts` belongs to. A weekly file opens on
/// the Sunday evening before its Monday, so a Sunday belongs to the NEXT day's week.
pub(super) fn trading_monday(ts: i64) -> i64 {
    let day = ts.div_euclid(MS_PER_DAY);
    match weekday(day) {
        6 => day + 1,
        w => day - w,
    }
}

/// Whether the market is shut at `ts`: from the Friday close to the Sunday open, both 17:00 New York
/// (21:00 UTC while US daylight saving is in force, else 22:00; `ny_close_utc_hour`), and all of
/// Saturday. A bar stamped here is the archive's own frozen quote, not trading: `open_rows` drops it. Where the DST rule is unknown (before 2007) a Friday or Sunday instant is called open —
/// nothing is dropped on a guess; the archive starts in 2012.
pub(super) fn market_closed(ts: i64) -> bool {
    let day = ts.div_euclid(MS_PER_DAY);
    let time_of_day = ts.rem_euclid(MS_PER_DAY);
    let boundary = || ny_close_utc_hour(day).map(|hour| hour * MS_PER_HOUR);
    match weekday(day) {
        5 => true,
        4 => boundary().is_some_and(|close| time_of_day >= close),
        6 => boundary().is_some_and(|open| time_of_day < open),
        _ => false,
    }
}

/// The Monday of the first trading week that can hold a row at or after `start_ms`: the week of the
/// instant itself, or — when it falls in the closed window before the open — the Monday after.
fn week_from(start_ms: i64) -> i64 {
    let monday = trading_monday(start_ms);
    // A Sunday before the open already maps to the NEXT Monday; a Friday evening or a Saturday does not.
    let day = start_ms.div_euclid(MS_PER_DAY);
    if market_closed(start_ms) && weekday(day) != 6 { monday + 7 } else { monday }
}

/// The Monday of the last trading week that can hold a row at or before `end_ms`: the week of the
/// instant itself, or — when it falls before the Sunday open — the week before (a Sunday morning maps to
/// the NEXT Monday, whose first row is that evening).
pub(super) fn week_to(end_ms: i64) -> i64 {
    let monday = trading_monday(end_ms);
    let day = end_ms.div_euclid(MS_PER_DAY);
    if market_closed(end_ms) && weekday(day) == 6 { monday - 7 } else { monday }
}

/// The first and last Monday (UTC day numbers, a week apart from each other) of the trading weeks
/// whose files can hold a row of `[start_ms, end_ms)`, or `None` when the window lies wholly inside
/// the closed window and so holds nothing we keep. The end is EXCLUSIVE, so the last instant that can
/// hold a row is `end_ms - 1`: a window ending exactly at a Sunday open (22:00 UTC in winter, 21:00 in
/// summer) does not ask for the week that opens there, one ending at Monday 00:00 still asks for the
/// week whose Sunday evening it ends in.
pub(super) fn weeks_covering(start_ms: i64, end_ms: i64) -> Option<(i64, i64)> {
    let (first, last) = (week_from(start_ms), week_to(end_ms - 1));
    (first <= last).then_some((first, last))
}

/// Drop the rows that were stamped while the market was shut (`market_closed`), and from a `1d` file the
/// bars stamped on a Saturday UTC — the stamp is 17:00 New York, so a Saturday bar spans the closed
/// weekend, Saturday 17:00 to Sunday 17:00 New York (51 in the 2020 file). ⚠ Those are the WEEKEND GAP,
/// not slivers: each opens at the previous session's close and closes at the next (Sunday-stamped)
/// session's open, to the digit, so the range is the gap's own path (bid side: 17.6 pips on average, up
/// to 71.4). Dropping them keeps the Friday-to-Monday jump visible between the kept bars (the shape
/// OANDA's daily candles have) and no session loses its own OHLC, but the gap's extremes are not kept.
/// The Sunday-stamped bar is Monday's session and stays.
pub(super) fn open_rows(mut bars: Vec<Bar>, grain: Grain) -> Vec<Bar> {
    bars.retain(|bar| match grain {
        Grain::D1 => weekday(bar.timestamp.div_euclid(MS_PER_DAY)) != 5,
        Grain::M1 | Grain::H1 => !market_closed(bar.timestamp),
    });
    bars
}
