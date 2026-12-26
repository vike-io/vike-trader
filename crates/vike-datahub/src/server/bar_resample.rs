//! A bar read FOLDED into a coarser interval in the datahub (`Request::LoadBars`' `resample_to`,
//! `FEATURE_BAR_RESAMPLE`): the stored bars of `interval` over `[start, end]`, read a page at a time and
//! folded by `vike_marketdata::resample_in`, the one fold (per window: first open, highest high, lowest
//! low, last close, summed volume), each window cut by the series' MARKET's trading day (decision 0329: an
//! FX pair's day and `4h` from 17:00 New York, a series no kept row gives a calendar from 00:00 UTC, which is
//! `vike_marketdata::resample` itself). A chart zoomed out over years reads a thousand candles instead of a
//! million rows, and only this daemon reads the store (decision 0084).
//!
//! ⚠ **The window a page ends inside is CARRIED into the next page, never folded twice.** A page's last
//! window may go on in the next page, so its rows wait and are folded with the next page's. Only the fold
//! says where a window starts (the stamp of the bar it gives the window), so the carry is cut at that
//! stamp, and the answer is the fold of the whole range's rows, bit for bit
//! (`crates/vike-datahub-client/tests/remote_bar_resample.rs`).
//!
//! Answered WHOLE: both bounds are required, `limit` is refused, and the windows the range touches are
//! counted against `RESAMPLED_BARS_CEILING` before anything is read. The rows read are bounded by
//! `RESAMPLE_SCAN_CEILING`, each page by the page a columns read takes, all under the read's range-read place.

use vike_data::{HistoryStoreError, TimestampRange};
use vike_datahub_client::proto::RESAMPLED_BARS_CEILING;
use vike_datahub_client::refusals::RefusalDatahub;
use vike_marketdata::interval::{MarketDay, bar_open_in, bar_step_ms};
use vike_marketdata::{Bar, resample_in};

/// The bars of `interval` over `range` folded into bars of `to`, each window cut by `market`'s trading day, or
/// the refusal the read answers instead. `read(window, n)` is the bounded store read of one page
/// (`HistoryStore::load_bars_head`'s contract: a complete prefix of `window` holding at least `n` rows unless
/// it is the whole window).
pub(super) fn resampled_bars(
    interval: &str,
    range: TimestampRange,
    limit: Option<u32>,
    to: &str,
    page_rows: usize,
    scan_ceiling: usize,
    market: &dyn MarketDay,
    mut read: impl FnMut(TimestampRange, usize) -> Result<Vec<Bar>, HistoryStoreError>,
) -> Result<Vec<Bar>, RefusalDatahub> {
    let to = to.to_string();
    if limit.is_some() {
        return Err(RefusalDatahub::ResampleWithLimit { to });
    }
    let (Some(start), Some(end)) = (range.start, range.end) else {
        return Err(RefusalDatahub::ResampleOpenRange { to });
    };
    let interval = interval.to_string();
    let (Some(native), Some(step)) = (bar_step_ms(&interval), bar_step_ms(&to)) else {
        return Err(RefusalDatahub::ResampleUnmeasurable { interval, to });
    };
    if step < native || step % native != 0 {
        return Err(RefusalDatahub::ResampleNotAMultiple { interval, to });
    }
    if end < start {
        return Ok(Vec::new()); // an empty range holds no bar, the store's own answer
    }
    // A day of a market's clock may run 23 or 25 hours: the count is a bound, never short by more than one.
    let windows = (bar_open_in(end, step, market) - bar_open_in(start, step, market)) / step + 1;
    if windows > RESAMPLED_BARS_CEILING as i64 {
        return Err(RefusalDatahub::ResampleOverWindows {
            to,
            start,
            end,
            windows,
            ceiling: RESAMPLED_BARS_CEILING,
        });
    }
    let (mut out, mut carry, mut scanned) = (Vec::new(), Vec::<Bar>::new(), 0usize);
    let mut from = start;
    loop {
        let page =
            read(TimestampRange::of(from, end), page_rows).map_err(|e| RefusalDatahub::from(&e))?;
        let Some(last) = page.last().map(|b| b.timestamp) else { break };
        scanned += page.len();
        if scanned > scan_ceiling {
            return Err(RefusalDatahub::ResampleOverScan {
                interval,
                to,
                start,
                end,
                scan_ceiling,
            });
        }
        let whole = page.len() < page_rows;
        carry.extend(page);
        let mut folded = resample_in(&carry, step, market);
        // The last window may go on past this page: its rows are folded with the next page's.
        if let Some(open) = folded.pop() {
            let cut = carry.partition_point(|b| b.timestamp < open.timestamp);
            out.extend(folded);
            carry.drain(..cut);
        }
        if whole || last >= end {
            break;
        }
        from = last + 1;
    }
    out.extend(resample_in(&carry, step, market));
    Ok(out)
}

#[cfg(test)]
#[path = "bar_resample_tests.rs"]
mod bar_resample_tests;
