//! The SCHEDULED shape: which windows a timer is allowed to ask for — one piece of arithmetic, the
//! part of a periodic run of `crates/vike-backfill/src/bin/vikedata_backfill.rs` an operator must not
//! decide per firing — and the word a ladder is named by ([`Ladder`]). WHICH ladders, coins and
//! intervals are polled is the settings rows' (the last section).
//!
//! # ⚠ Why a THIRD window shape exists at all
//!
//! [`crate::vikedata::ingest::CohortWindow::trailing`] — the `--days N` shape — is the obvious thing
//! to put on a timer and it is the one shape that must never go on one. This store's idempotency is
//! BATCH-level on the commit key (`crates/vike-data/src/rec/cohort_rec.rs`'s `CohortFetch`), so:
//!
//!   * re-running the SAME command writes 0 rows (the key is spent), but
//!   * two OVERLAPPING windows are two DIFFERENT keys, and every hour they share lands TWICE.
//!
//! A trailing window slides with the clock. Fire `--days 30` at 04:00 and again at 05:00 and you
//! have two windows sharing 719 hours, two commit keys, and 719 hours of doubled notional in a
//! series whose whole purpose is a ratio. `crates/vike-backfill/src/vikedata/ingest_tests.rs`'s
//! `two_overlapping_windows_are_two_batches_and_the_shared_hours_land_twice` pins that consequence;
//! this module is the shape that cannot express it.
//!
//! # The grid, and why it makes the CADENCE irrelevant
//!
//! A scheduled window is a whole UTC DAY, aligned to the day grid: `[D 00:00, D 23:00]` inclusive,
//! and only for days that have already ENDED. [`scheduled_windows`] derives them from the clock, so
//! the operator supplies no boundary at all — and the two properties that follow are what make the
//! schedule safe rather than merely documented:
//!
//!   1. **Two firings inside the same UTC day emit the IDENTICAL window list**, so a re-run is the
//!      store's own no-op. The timer may fire hourly, daily, on boot, twice by accident, or be
//!      re-run by hand during an incident: none of it can double a row.
//!   2. **Two different days emit ADJACENT windows** — day D ends at `D 23:00` and day D+1 starts at
//!      `D+1 00:00`, one hour later. No shared hour (so no doubling), and no skipped hour (so no
//!      gap).
//!
//! Together: the CADENCE of the timer cannot cause a double-write, which is the property a comment
//! saying "please use non-overlapping windows" does not have.
//!
//! ⚠ **The still-filling day is never fetched.** A window ending inside the current day would be
//! stored under a key naming that whole day, and that key is then SPENT — the honest fetch of the
//! complete day afterwards is a silent no-op forever. Same hazard
//! `crates/vike-backfill/src/vikedata/ingest.rs`'s `walk_pages` refuses at its page ceiling, reached
//! by the clock instead of by the cursor.
//!
//! ⚠ **The day is also the store's own partition unit**, so one scheduled batch writes exactly one
//! `date=` partition rather than straddling two (`crates/vike-data/src/store/store_kind.rs`'s
//! `STORE_KINDS` is the layout authority). That is a consequence of the grid, not the reason for it.
//!
//! # The look-back, and what it costs
//!
//! [`DEFAULT_CATCH_UP`] is 1: the run fetches the day that just ended. A larger `catch_up` re-emits
//! the preceding days as SEPARATE grid cells, so a firing missed to an outage self-heals — the days
//! already stored cost one request each and write 0 rows, and the missing one lands. It is bounded
//! by [`MAX_CATCH_UP`] because every re-attempt is a real request against a METERED endpoint: the
//! spend of one firing is `catch_up × ladders`, and nothing here can tell in advance which of those
//! requests will write anything.
//!
//! # A refill is the same grid, from a day ([`windows_since`])
//!
//! A refill of months of cohorts by `--start`/`--end` is ONE window and so ONE commit key, and the
//! first firing of the timer after it asks for grid days that window already covered: two keys over
//! shared hours, the doubling above. [`windows_since`] answers the grid's own cells from a given day
//! instead, so a refill mints exactly the keys the timer mints, and a refill run twice, or met by
//! the timer, writes nothing twice. It has no [`MAX_CATCH_UP`]: it is typed once by hand, never fired.
//!
//! # ⚠ WHAT a firing polls is the settings rows', not this file's
//!
//! The collector is SUPPLY-driven: it pays for every ladder, coin and interval it is configured with,
//! on every firing, forever, whether or not anything reads the rows. The set is the operator's
//! (`config.vikedata_hl_cohorts`, `config.vikedata_hl_bars`, `config.vikedata_hl_funding`,
//! `config.vikedata_hl_open_interest`, each empty by default, read by `crates/vike-backfill/src/bin/vikedata_backfill.rs` alone), so adding a coin is
//! a `config set`, never a build. `tier` is not stored on any box yet (it answers since 2026-12;
//! until 2026-08 it did not). `pnl/realized-pit` is no ladder any more: data.vike.io removed that
//! grading on 2026-12-18, and a row still naming it refuses the run
//! (`crates/vike-backfill/src/vikedata_backfill_cli.rs`'s `polled`).

use crate::error::CollectError;
use crate::refusals::RefusalBackfillVikedata;
use crate::vikedata::client::{Axis, CTX, Grading};
use crate::vikedata::ingest::CohortWindow;
use vike_model::{SECONDS_PER_DAY, SECONDS_PER_HOUR};

/// How many complete UTC days one scheduled firing fetches when the operator names no number.
///
/// ONE: the day that just ended. Every extra day is a metered request that will usually write
/// nothing, so the default buys no self-healing and spends nothing — [`MAX_CATCH_UP`]'s doc carries
/// the trade for raising it.
pub const DEFAULT_CATCH_UP: u32 = 1;

/// The ceiling on the look-back, so a typo cannot spend a month of requests on every firing.
///
/// A scheduled firing issues `catch_up` requests per polled cohort ladder whatever it finds, because a spent
/// commit key is only discoverable AFTER the fetch — the store answers "0 rows written", not "do
/// not bother". 31 is a month of daily cells: enough to ride out any outage an operator would still
/// be gap-filling by schedule rather than with one `--start`/`--end` command, and small enough that
/// the worst firing is bounded and boring.
pub const MAX_CATCH_UP: u32 = 31;

/// Whole UTC days since the epoch. `div_euclid` so a pre-epoch instant floors DOWN, the same reason
/// `crates/vike-backfill/src/vikedata/mod.rs`'s `floor_to_hour` uses `rem_euclid`.
fn utc_day(secs: i64) -> i64 {
    secs.div_euclid(SECONDS_PER_DAY)
}

/// The `catch_up` most recently COMPLETED UTC days, as day-aligned windows, OLDEST FIRST.
///
/// Oldest first because the store is append-only per batch and a reader following the run's log
/// should see the series being filled forward; nothing depends on the order for correctness, since
/// every window is its own commit key.
///
/// ⚠ This is the whole of the scheduled window policy. A caller cannot pass a boundary, so it cannot
/// pass an overlapping one — see the module doc for why that is the point rather than a convenience.
pub fn scheduled_windows(now_secs: i64, catch_up: u32) -> Result<Vec<CohortWindow>, CollectError> {
    if catch_up == 0 {
        return Err(CollectError::Fetch(format!(
            "{CTX}: --catch-up must be at least 1 — a scheduled run that fetches no window at all \
             exits 0 having collected nothing, which is the one failure a timer cannot show you."
        ).into()));
    }
    if catch_up > MAX_CATCH_UP {
        return Err(CollectError::Fetch(format!(
            "{CTX}: --catch-up {catch_up} is past the {MAX_CATCH_UP}-day ceiling. Every day in the \
             look-back is a real request against a METERED endpoint on EVERY firing, spent whether \
             or not it writes a row. Fill a longer gap once with --since DAY instead."
        ).into()));
    }
    // The day the clock is IN is still filling and is never fetched; the newest complete day is the
    // one before it.
    let newest_complete = utc_day(now_secs) - 1;
    days(newest_complete + 1 - i64::from(catch_up), newest_complete)
}

/// The grid's cells from the UTC day holding `since_secs` through the day holding `until_secs` (both
/// INCLUSIVE; `None` is the newest complete day), OLDEST FIRST: [`scheduled_windows`]' cells, so a
/// refill mints the keys the timer mints (the module doc). A first day after the last, or a last day
/// the clock is still in, is refused: the still-filling day is never fetched.
pub fn windows_since(
    now_secs: i64,
    since_secs: i64,
    until_secs: Option<i64>,
) -> Result<Vec<CohortWindow>, CollectError> {
    let newest_complete = utc_day(now_secs) - 1;
    let (first, last) = (utc_day(since_secs), until_secs.map_or(newest_complete, utc_day));
    if last > newest_complete {
        let newest = vike_model::time::utc_rfc3339(newest_complete * SECONDS_PER_DAY);
        return Err(CollectError::Refused(
            RefusalBackfillVikedata::UntilNotComplete { newest }.carried(),
        ));
    }
    if first > last {
        return Err(CollectError::Refused(RefusalBackfillVikedata::SinceAfterLast.carried()));
    }
    days(first, last)
}

/// The day cells `first..=last` (whole UTC days since the epoch), each INCLUSIVE at both ends, so the
/// last hour of a cell is 23:00 and the next cell's first hour is the following 00:00 — adjacent,
/// sharing nothing.
fn days(first: i64, last: i64) -> Result<Vec<CohortWindow>, CollectError> {
    (first..=last)
        .map(|day| {
            let start = day * SECONDS_PER_DAY;
            CohortWindow::range(start, start + SECONDS_PER_DAY - SECONDS_PER_HOUR)
        })
        .collect()
}

/// One `(axis, grading)` ladder — the pair that decides both the REQUEST and two segments of the
/// commit key (`crates/vike-data/src/rec/cohort_rec.rs`'s `CohortFetch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ladder {
    pub axis: Axis,
    pub grading: Grading,
}

impl Ladder {
    /// `axis/grading` — what the run's per-ladder report line is keyed on, and the word a
    /// `config.vikedata_hl_cohorts` item names a ladder by.
    pub fn label(self) -> String {
        format!("{}/{}", self.axis.as_str(), self.grading.echoed())
    }

    /// [`Self::label`]'s inverse: `size/realized`, `pnl/unrealized`. `None` for any other word, and
    /// for a pair the client refuses before the wire (`size/unrealized`: a size ladder ranks no PnL).
    pub fn parse(word: &str) -> Option<Self> {
        let (axis, grading) = word.split_once('/')?;
        let ladder = Self { axis: Axis::parse(axis)?, grading: Grading::parse(grading)? };
        crate::vikedata::client::check_grading_applies(ladder.axis, ladder.grading).ok()?;
        Some(ladder)
    }
}

#[path = "schedule_tests.rs"]
#[cfg(test)]
mod schedule_tests;
