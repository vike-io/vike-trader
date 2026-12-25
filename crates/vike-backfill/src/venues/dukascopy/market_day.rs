//! The bars a UTC day of ticks cannot hold whole (decision 0329): a bar WE cut is cut by its market's trading day,
//! so an FX pair's `1d` runs from 17:00 New York across two UTC days of ticks (two `.bi5` files, two of the HTTP
//! lane's chunks) and its `4h` crosses midnight each evening, as OANDA's `H4` does. Such a bar is built from the
//! STORED ticks once every UTC day it spans holds its settled ticks, whichever lane stored them and in whatever
//! order, each under the resample key of its own span; a bar a day short of its ticks is left for the request
//! that brings them, never written short (a spent key is permanent).

use vike_data::{HistoryStore, SeriesCoverage, SeriesId, TimestampRange};
use vike_errors::List;
use vike_marketdata::Bar;
use vike_marketdata::interval::{BarInterval, MarketDay, bar_next_open, bar_open_in};
use vike_model::time::{epoch_ms_to_utc_date, epoch_ms_to_utc_timestamp};
use vike_model::{MS_PER_DAY, MS_PER_HOUR, StoreKindId};
use vike_store::HistoryStoreDataFusion;
use vike_venues::SessionCalendar;

use super::day_owner::key_head;
use super::{
    ORIGIN, provisional_quote_commit_key, quote_series, resample_commit_key, resample_market_span,
};
use crate::archive_import::DayOwners;
use crate::error::CollectError;

/// Whether bars of `step_ms` on `market` are cut by its trading day rather than the UTC grid: a market whose day
/// does not start at 00:00 UTC, a step over an hour (`vike_marketdata::interval::bar_open_in`'s rule).
pub(crate) fn cut_by_market_day(step_ms: i64, market: &SessionCalendar) -> bool {
    !market.starts_at_utc_midnight() && step_ms > MS_PER_HOUR
}

/// Build every bar of `interval` cut by `market`'s day that meets `[from, to]` and whose every UTC day holds its
/// SETTLED ticks (an archive day's key or the HTTP lane's settled one; a provisional key is not settled), from the
/// stored ticks, each under [`resample_commit_key`] of its own span; a spent key writes nothing. Returns the bars
/// written.
pub(crate) fn derive_market_bars(
    hist: &HistoryStoreDataFusion,
    symbol: &str,
    interval: BarInterval,
    market: &SessionCalendar,
    (from, to): (i64, i64),
) -> Result<usize, CollectError> {
    let Some(step) = interval.step_ms() else { return Ok(0) };
    let (_, keys) = hist.series_facts(&quote_series(symbol))?;
    let provisional = key_head(provisional_quote_commit_key, symbol);
    let settled: Vec<String> = keys.into_iter().filter(|k| !k.starts_with(&provisional)).collect();
    let owners = DayOwners::parse(symbol, &settled);
    let held = |first: i64, last: i64| {
        (first.div_euclid(MS_PER_DAY)..=last.div_euclid(MS_PER_DAY)).all(|d| {
            let day = d * MS_PER_DAY;
            owners.covered_ms(day, day + MS_PER_DAY - 1) >= MS_PER_DAY
        })
    };
    let bar_series = SeriesId::per_symbol(StoreKindId::Bar, ORIGIN, symbol, Some(interval));
    let word = interval.word();
    let mut written = 0;
    let mut open = bar_open_in(from, step, market);
    while open <= to {
        let close = bar_next_open(open, step, market);
        let span = TimestampRange::of(open, close - 1);
        let key = resample_commit_key(symbol, word.as_str(), span);
        if held(open, close - 1) && !hist.series_has_commit(&bar_series, &key)? {
            written += resample_market_span(hist, symbol, interval, span, market)?;
        }
        open = close;
    }
    Ok(written)
}

/// The finer series a rebuild reads, coarsest first: each divides an hour, so the market's day (on a whole hour) and
/// its grid cut none of their bars.
const REBUILD_SOURCES: [&str; 5] = ["1h", "30m", "15m", "5m", "1m"];

/// **The stored bars a rebuild that replaces them may leave meeting no bar it builds: one at each end of its source.**
/// A rebuild builds only the WHOLE bars of the market's day its source spans, so a stored bar meeting only the bar its
/// source starts or stops inside is left without one. Anywhere else a bar of the UTC day meets a bar of the market's
/// day: the two cuts differ in where a bar starts, never in which hours trade. A COUNT cannot be the guard: an FX
/// pair's Sunday evening, a UTC day of its own, folds into Monday's FX day, so the FX `1d` holds five bars a week
/// where the UTC day held six (its `4h` thirty where it held thirty-one), a sixth fewer bars with no hour lost. More
/// stored bars meeting none is a source with holes, and the rebuild is refused.
pub const STRANDED_ALLOWED: usize = 2;

vike_errors::error_enum! {
    /// Why `store market-days` builds nothing in place of a series' stored bars of the UTC day, or what the operator
    /// does next ([`rebuild_market_days`]'s two checks, [`MarketDayRebuild::line`]).
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBackfillMarketDay with ids RefusalBackfillMarketDayId {
        /// The series holds bars of the UTC day and no finer series is stored to rebuild them from.
        NoFinerSeries { bars: usize }
            => "backfill.market_days.no_finer_series":
               "{bars} bars are stored and no finer series (1h, 30m, 15m, 5m or 1m) to rebuild them from, so \
                nothing is built and the old series stays",
        /// No stored finer series reaches over the stored bars: a rebuild from any would be shorter than the series.
        NoCoveringSource { bars: usize, first: String, last: String, sources: List }
            => "backfill.market_days.no_covering_source":
               "no stored finer series reaches over the {bars} stored bars ({first}..{last}), and a rebuild would \
                lose the old bars outside its source: {sources}. Nothing is built and the old series stays; fetch \
                the finer bars of the whole span, then run this again",
        /// The plan leaves more than `allowed` stored bars meeting no bar it builds: its source has holes.
        WouldLoseBars { stranded: usize, first: String, source: String, allowed: usize }
            => "backfill.market_days.would_lose_bars":
               "{stranded} stored bars (the first opened {first}) would meet no bar built from {source}, and at \
                most {allowed} may (one at each end of the source, where only whole bars are built). Nothing is \
                built and the old series stays; fetch the {source} bars it lacks, then run this again",
        /// Bars of the UTC day are stored and the plan keeps every one: the operator's next step.
        Held { bars: usize, symbol: String, interval: String }
            => "backfill.market_days.held":
               "{bars} bars of the UTC day are stored, and nothing is written while they are. The plan keeps every \
                stored bar, so remove the old series on the owner's word (`vike-trader data history rm --kind bar \
                --venue dukascopy --symbol {symbol} --interval {interval}`), then run this again naming it \
                (`--symbol {symbol} --interval {interval}`): a removed series is no longer listed",
    }
}

vike_errors::error_enum! {
    /// One stored finer series of [`RefusalBackfillMarketDay::NoCoveringSource`]: its span and the stored bars
    /// outside it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteBackfillMarketDaySource with ids NoteBackfillMarketDaySourceId {
        /// A finer series, the UTC dates of its first and last bar, the stored bars its span does not reach.
        Span { interval: String, first: String, last: String, outside: usize }
            => "backfill.market_days.source_span":
               "{interval} holds {first}..{last} ({outside} stored bars outside it)",
    }
}

/// Why a rebuild reads the finer series it reads ([`MarketDaySource::choice`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarketDaySourceChoice {
    /// The coarsest stored finer series whose span reaches over every stored bar (a bar inside or before the first,
    /// inside or after the last) and whose plan keeps every one: the fewest rows to read that keep them. A span may
    /// hold holes, so each such series is planned coarsest first; none keeping every one, the one losing the fewest
    /// (refused). Judged on a stored bar's span, not on the market's day of its open: a bar of the UTC day is dated by
    /// its UTC open, a Sunday's in the weekend.
    ReachesOverTheStoredBars,
    /// The stored finer series of the most UTC days, the coarsest of equals: the series holds no bar of the UTC day
    /// (none was stored, or it was removed for this rebuild) and none reaches over the bars it holds, so the run
    /// replaces nothing and builds what the longest source holds.
    MostDays,
}

/// The finer series a rebuild reads ([`MarketDayRebuild::source`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarketDaySource {
    /// Its interval.
    pub interval: BarInterval,
    /// The opens of its first and its last stored bar.
    pub span: (i64, i64),
    /// Why it was chosen.
    pub choice: MarketDaySourceChoice,
}

/// **One Dukascopy bar series rebuilt by its market's day** (`vike-datahub store market-days`, decision 0329): what a
/// rebuild of `interval` (a step its market's day cuts: an FX pair's `1d` and `4h`) found, would write and wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketDayRebuild {
    /// The series' symbol.
    pub symbol: String,
    /// The series' interval.
    pub interval: BarInterval,
    /// The finer series the bars are built from ([`MarketDaySourceChoice`]), `None` when none is stored or none may
    /// replace the stored bars.
    pub source: Option<MarketDaySource>,
    /// The stored bars OFF the market's cut: the old bars of the UTC day. While one is held nothing is written, so
    /// a series never holds both cuts; the old series goes only on the owner's word.
    pub off_cut: usize,
    /// The stored bars already ON the cut (an import's, a fetch's, an earlier rebuild's).
    pub on_cut: usize,
    /// The opens of the first and the last stored bar, `None` when the series holds none.
    pub stored_span: Option<(i64, i64)>,
    /// The whole bars of the cut the source spans: what the series holds once the old one is removed and this runs.
    pub rebuilt: usize,
    /// The stored bars no bar of `rebuilt` meets: what removing the series for this rebuild would lose.
    pub stranded: usize,
    /// The whole bars of the cut the source spans that are not stored yet: what this run writes (a rehearsal:
    /// would write).
    pub to_write: usize,
    /// The bars the store took: `0` for a rehearsal, while an old bar is held and when refused.
    pub written: usize,
    /// The bars (written, or planned in a rehearsal) whose open, high, low, close or volume is not, bit for bit,
    /// the fold of the stored hours of their span (the `1h` series where it reaches over them, else the source).
    pub mismatched: usize,
    /// Why nothing may replace the stored bars of the UTC day: no source reaches over them, or the plan would leave
    /// more than [`STRANDED_ALLOWED`] meeting no bar it builds. `None` when the plan keeps every one.
    pub refusal: Option<RefusalBackfillMarketDay>,
}

impl MarketDayRebuild {
    /// The check held: every bar is the fold of its hours.
    #[must_use]
    pub fn verified(&self) -> bool {
        self.mismatched == 0
    }

    /// One line for an operator.
    #[must_use]
    pub fn line(&self) -> String {
        let day = epoch_ms_to_utc_date;
        let source = match self.source {
            None => "no finer series read".to_string(),
            Some(MarketDaySource { interval, span: (first, last), choice }) => {
                let why = match choice {
                    MarketDaySourceChoice::ReachesOverTheStoredBars => {
                        "the coarsest stored series reaching over the stored bars"
                    }
                    MarketDaySourceChoice::MostDays => {
                        "the stored series of the most days, no bar of the UTC day being stored"
                    }
                };
                format!("from {interval} ({}..{}), {why}", day(first), day(last))
            }
        };
        let stored =
            self.stored_span.map_or(String::new(), |(a, b)| format!(" ({}..{})", day(a), day(b)));
        let verdict = match (&self.refusal, self.verified(), self.off_cut) {
            (_, false, _) => "MISMATCH".to_string(),
            (Some(refusal), true, _) => refusal.rendered(),
            (None, true, 0) => "ok".to_string(),
            (None, true, bars) => {
                let held = RefusalBackfillMarketDay::Held {
                    bars,
                    symbol: self.symbol.clone(),
                    interval: self.interval.to_string(),
                };
                format!("HELD [{}]: {held}", held.id().word())
            }
        };
        format!(
            "dukascopy {} {}: {source}; {} bars of the UTC day and {} of the market's day stored{stored} → {} of \
             the market's day built, {} stored bars meeting none of them, {} to write, {} written, {} not the fold \
             of their hours — {verdict}",
            self.symbol,
            self.interval,
            self.off_cut,
            self.on_cut,
            self.rebuilt,
            self.stranded,
            self.to_write,
            self.written,
            self.mismatched,
        )
    }
}

/// Whether a source holding bars of `source_step` over `coverage` meets the stored bar of `step` opened at `open`
/// (its span `[open, open + step)`).
fn meets(coverage: &SeriesCoverage, source_step: i64, open: i64, step: i64) -> bool {
    coverage.first_timestamp < open + step && coverage.last_timestamp + source_step > open
}

/// The opens of the `stored` bars (ascending) no bar of `rebuilt` (ascending, cut by `market`'s day) meets: what
/// removing the series for the rebuild would lose. A stored bar of the UTC day spans its `step` from its open, one
/// already on the cut its bar of the market's day.
fn stranded_bars(
    stored: &[i64],
    rebuilt: &[vike_marketdata::Bar],
    step: i64,
    market: &SessionCalendar,
) -> Vec<i64> {
    let close = |open: i64| bar_next_open(open, step, market);
    stored
        .iter()
        .copied()
        .filter(|&open| {
            let end =
                if bar_open_in(open, step, market) == open { close(open) } else { open + step };
            let next = rebuilt.partition_point(|b| close(b.timestamp) <= open);
            rebuilt.get(next).is_none_or(|b| b.timestamp >= end)
        })
        .collect()
}

/// Rebuild `symbol`'s `interval` bars by `market`'s day from its stored finer bars ([`MarketDayRebuild`]), or rehearse
/// it when `dry_run`: `None` for an interval the market's day does not cut (it is the UTC grid's, nothing to
/// rebuild). The bars written are the whole bars of the cut the source spans that the series does not hold (a stored
/// bar keeps no bid or ask), in ONE append under `market_day_commit_key`, each bar's own
/// span key spent first (`resample_commit_key`, the key an import or a fetch of it would spend, so neither writes it
/// again). It NEVER deletes a bar, and writes nothing while the series holds a bar off the cut.
///
/// # The two checks before the old series may go
///
/// While the series holds bars of the UTC day the plan is what replaces them once the owner removes the old series,
/// so it must keep every one: its source is the coarsest stored finer series reaching over every stored bar whose
/// plan keeps them ([`MarketDaySourceChoice::ReachesOverTheStoredBars`]), never the first one stored (the CI box's `1h` of
/// EURUSD held four days beside eight years of `30m`, and the plan built three days in place of 2,949) nor the
/// coarsest spanning them (a day later that `1h` spanned 2015..2026 in 36 days), and at most
/// [`STRANDED_ALLOWED`] stored bars may meet no bar it builds. Either failing is [`MarketDayRebuild::refusal`]: nothing
/// is built and the line names the loss, so the operator is never told to remove the old series.
///
/// # Errors
/// A read, the key spend or the append failed.
pub fn rebuild_market_days(
    hist: &HistoryStoreDataFusion,
    symbol: &str,
    interval: BarInterval,
    market: &SessionCalendar,
    dry_run: bool,
) -> Result<Option<MarketDayRebuild>, CollectError> {
    let Some(step) = interval.step_ms().filter(|step| cut_by_market_day(*step, market)) else {
        return Ok(None);
    };
    let all = TimestampRange::all();
    let on_cut = |ts: i64| bar_open_in(ts, step, market) == ts;
    let stored: Vec<i64> =
        hist.load_bars(ORIGIN, symbol, interval, all)?.iter().map(|b| b.timestamp).collect();
    let held: std::collections::BTreeSet<i64> =
        stored.iter().copied().filter(|&ts| on_cut(ts)).collect();
    let mut report = MarketDayRebuild {
        symbol: symbol.to_string(),
        interval,
        source: None,
        off_cut: stored.iter().filter(|&&ts| !on_cut(ts)).count(),
        on_cut: held.len(),
        stored_span: stored.first().copied().zip(stored.last().copied()),
        rebuilt: 0,
        stranded: 0,
        to_write: 0,
        written: 0,
        mismatched: 0,
        refusal: None,
    };
    let mut candidates = Vec::new();
    for word in REBUILD_SOURCES {
        let finer = BarInterval::from_word(word)
            .and_then(|f| f.step_ms().filter(|s| *s < step).map(|s| (f, s)));
        let Some((finer, finer_step)) = finer else {
            continue;
        };
        let id = SeriesId::per_symbol(StoreKindId::Bar, ORIGIN, symbol, Some(finer));
        let (coverage, _) = hist.series_facts(&id)?;
        if coverage.rows > 0 {
            candidates.push((finer, finer_step, coverage));
        }
    }
    let reaching: Vec<_> = match report.stored_span {
        Some((first, last)) => candidates
            .iter()
            .filter(|(_, finer_step, coverage)| {
                meets(coverage, *finer_step, first, step)
                    && meets(coverage, *finer_step, last, step)
            })
            .collect(),
        None => Vec::new(),
    };
    let (sources, choice) = if !reaching.is_empty() {
        (reaching, MarketDaySourceChoice::ReachesOverTheStoredBars)
    } else if report.off_cut > 0 {
        let day = epoch_ms_to_utc_date;
        report.refusal = Some(match report.stored_span {
            Some((first, last)) if !candidates.is_empty() => {
                RefusalBackfillMarketDay::NoCoveringSource {
                    bars: stored.len(),
                    first: day(first),
                    last: day(last),
                    sources: List::of(candidates.iter().map(|(finer, finer_step, coverage)| {
                        NoteBackfillMarketDaySource::Span {
                            interval: finer.to_string(),
                            first: day(coverage.first_timestamp),
                            last: day(coverage.last_timestamp),
                            outside: stored
                                .iter()
                                .filter(|&&open| !meets(coverage, *finer_step, open, step))
                                .count(),
                        }
                    })),
                }
            }
            _ => RefusalBackfillMarketDay::NoFinerSeries { bars: stored.len() },
        });
        return Ok(Some(report));
    } else {
        // `rev`: `max_by_key` answers the LAST of equals, and the coarsest is the first.
        let most = candidates.iter().rev().max_by_key(|(_, _, coverage)| coverage.dates);
        (most.into_iter().collect(), MarketDaySourceChoice::MostDays)
    };
    // A span reaching over the stored bars may still hold holes (the CI box, 2026-12-16: EURUSD's `1h` spanned 2015..2026
    // in 36 days beside eight years of `30m`), so each is planned, coarsest first: the first keeping every stored bar
    // is read, else the one losing the fewest.
    let (mut best, mut fewest) = (None, usize::MAX);
    for source in &sources {
        let (finer, finer_step, coverage) = (source.0, source.1, &source.2);
        let bars = hist.load_bars(ORIGIN, symbol, finer, all)?;
        let (Some(first), Some(last)) = (bars.first(), bars.last()) else { continue };
        let (first, reach) = (first.timestamp, last.timestamp + finer_step);
        let rebuilt: Vec<_> = vike_marketdata::resample_in(&bars, step, market)
            .into_iter()
            .filter(|b| b.timestamp >= first && bar_next_open(b.timestamp, step, market) <= reach)
            .collect();
        let stranded = stranded_bars(&stored, &rebuilt, step, market);
        let keeps = stranded.len() <= STRANDED_ALLOWED;
        if stranded.len() < fewest {
            fewest = stranded.len();
            best = Some((finer, coverage, bars, rebuilt, stranded));
        }
        if keeps {
            break;
        }
    }
    let Some((finer, coverage, bars, rebuilt, stranded)) = best else { return Ok(Some(report)) };
    report.source = Some(MarketDaySource {
        interval: finer,
        span: (coverage.first_timestamp, coverage.last_timestamp),
        choice,
    });
    report.rebuilt = rebuilt.len();
    report.stranded = stranded.len();
    let planned: Vec<_> = rebuilt.into_iter().filter(|b| !held.contains(&b.timestamp)).collect();
    report.to_write = planned.len();
    if report.off_cut > 0 && stranded.len() > STRANDED_ALLOWED {
        report.refusal = Some(RefusalBackfillMarketDay::WouldLoseBars {
            stranded: stranded.len(),
            first: epoch_ms_to_utc_timestamp(stranded[0]),
            source: finer.to_string(),
            allowed: STRANDED_ALLOWED,
        });
        return Ok(Some(report));
    }
    // The check reads the stored hours where they reach over the bars it checks and are not the source itself, else
    // the source (a short `1h` beside a long `30m` would fail every bar outside its few days); inside that span each
    // bar falls back to the source where the hours hold holes (`is_the_fold_of_its_hours`).
    let one_hour = BarInterval::from_word("1h");
    let hour = candidates.iter().find(|(h, ..)| Some(*h) == one_hour && *h != finer);
    let hours = match (hour, planned.first(), planned.last()) {
        (Some((h, _, cover)), Some(a), Some(z))
            if cover.first_timestamp <= a.timestamp
                && cover.last_timestamp + MS_PER_HOUR
                    >= bar_next_open(z.timestamp, step, market) =>
        {
            Some(hist.load_bars(ORIGIN, symbol, *h, all)?)
        }
        _ => None,
    };
    let hours = hours.as_deref().unwrap_or(&bars);
    let checked = if dry_run || report.off_cut > 0 || planned.is_empty() {
        planned
    } else {
        report.written = super::store_market_day_bars(hist, symbol, interval, &planned, market)?;
        let (from, to) = (planned[0].timestamp, planned[planned.len() - 1].timestamp);
        let again = hist.load_bars(ORIGIN, symbol, interval, TimestampRange::of(from, to))?;
        let wrote: std::collections::BTreeSet<i64> = planned.iter().map(|b| b.timestamp).collect();
        again.into_iter().filter(|b| wrote.contains(&b.timestamp)).collect()
    };
    report.mismatched =
        checked.iter().filter(|b| !is_the_fold_of_its_hours(b, hours, &bars, step, market)).count();
    Ok(Some(report))
}

/// Whether `bar`'s open, high, low, close and volume are, bit for bit, the fold of the `hours` inside its span, or of
/// the `source` bars inside it where the hours miss an hour the source holds (a `1h` of 36 days spanning years of
/// `30m` holds none of most bars).
fn is_the_fold_of_its_hours(
    bar: &Bar,
    hours: &[Bar],
    source: &[Bar],
    step: i64,
    market: &SessionCalendar,
) -> bool {
    let end = bar_next_open(bar.timestamp, step, market);
    let inside = |bars: &[Bar]| {
        let lo = bars.partition_point(|h| h.timestamp < bar.timestamp);
        lo..bars.partition_point(|h| h.timestamp < end)
    };
    let (hours, source) = (&hours[inside(hours)], &source[inside(source)]);
    let held = source.iter().all(|b| {
        let hour = b.timestamp - b.timestamp.rem_euclid(MS_PER_HOUR);
        hours.binary_search_by_key(&hour, |h| h.timestamp).is_ok()
    });
    let bits =
        |b: &Bar| (b.timestamp, [b.open, b.high, b.low, b.close, b.volume].map(f64::to_bits));
    let read = if held { hours } else { source };
    matches!(vike_marketdata::resample_in(read, step, market).as_slice(), [one] if bits(one) == bits(bar))
}
