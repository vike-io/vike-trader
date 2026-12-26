//! **A venue's coarser bars built from its stored FINER bars**, with no tick and no download. ONE implementation over a
//! [`FinerSource`], the venue's finer series and the keys its writers spend:
//!
//! - **Dukascopy from `1m`** (the owner's «do», 2026-12-16): a day whose `1m` bars came in without ticks behind them
//!   (the HTTP lane's) never got its coarser intervals, because an import and a fetch build bars from stored TICKS only.
//! - **OANDA from `5s`** (the owner's «do», 2026-12-18): the one step its fetch stores, so a run at any coarser step
//!   found no series.
//!
//! The rules are the tick path's own, so a bar from either source is the same bar:
//!
//! - **A span is what the ticks' bars of it are keyed by**: a whole UTC day for a step that divides one, or ONE bar cut
//!   by the symbol's market's day (decision 0329: an FX pair's `4h` and `1d` open where its day opens, 17:00 New York),
//!   `crate::venues::dukascopy::market_day`'s `derive_market_bars` grid. A step must divide a UTC day and be a whole
//!   number of finer steps ([`FinerSource::builds`]).
//! - **A span is built only where every UTC day it touches is held whole by the finer series' settled keys**
//!   ([`FinerSource`]'s variants say which keys), the tick path's rule over its quote keys (`DayOwners::covered_ms`).
//!   A day short of its finer bars is a later run's. A span holding no finer bar (a weekend, a holiday) builds none.
//! - **The fold is `vike_marketdata::resample_in`**, on the epoch grid for a UTC day and on the market's day for a bar
//!   it cuts: first open, highest high, lowest low, last close, summed volume. A Dukascopy bar's volume is its TICK
//!   COUNT (`vike_marketdata::consolidate_quotes`) and an OANDA bar's its tick volume, both integers, so the sum of a
//!   span's finer volumes is exact and a Dukascopy bar equals the ticks' bar bit for bit (`bars_from_finer_tests.rs`).
//! - **A span already holding a bar of the interval is skipped, never replaced**: the ticks' bars, a fetch's, a
//!   rebuild's or this run's own.
//! - **Each built span's keys are spent FIRST** ([`FinerSource`]'s variants: the keys the span's OTHER writer would
//!   spend), so that writer never writes the same bars again beside these; then the stored bars are read again (a
//!   writer that got in between keeps its bars) and the rest go in ONE append per interval and piece under
//!   [`from_finer_commit_key`], a key of its own. A stop between the two leaves the keys spent and no bar, which the
//!   next run finds and builds.
//!
//! The day-owner lock every Dukascopy lane takes (`crate::archive_import::DayOwnerLock`) is held for a Dukascopy run;
//! OANDA's day-chunk ingest takes none, the store's series lock serialising each append.

use vike_data::store::store_kind::EMPTY_MARKER_SUFFIX;
use vike_data::{HistoryStore, SeriesId, TimestampRange};
use vike_marketdata::Bar;
use vike_marketdata::interval::{
    BarInterval, MarketDay, MarketDayUtc, TimeUnit, bar_next_open, bar_open_in,
};
use vike_model::{MS_PER_DAY, SeriesOrigin, StoreKindId, Venue};
use vike_store::HistoryStoreDataFusion;
use vike_venues::SessionCalendar;

use crate::archive_import::{DayOwnerKey, DayOwnerLock, DayOwnerRole, DayOwners};
use crate::error::CollectError;
use crate::klines::commit_key;
use crate::venues::dukascopy::day_owner::parse_bounds;
use crate::venues::dukascopy::market_day::cut_by_market_day;
use crate::venues::dukascopy::{ORIGIN, resample_commit_key};

/// How much of the window one read holds: a month of `1m` bars is about 45 000 rows, of `5s` bars about 540 000.
const PIECE_MS: i64 = 31 * MS_PER_DAY;

/// **Where a venue's built bars come from**: its finer bar series, and the keys the venue's writers spend on it and on
/// the coarser series. One variant per venue whose finer bars hold days no other path builds coarser bars of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinerSource {
    /// Dukascopy's `1m` bars. A UTC day is held by the `dukascopy-resample:` key of an import's day or a fetch's
    /// settled chunk (a provisional key is not settled); a span's other writer is the ticks' resample, under
    /// [`resample_commit_key`] of the span. Its import tops it up, and the import lane builds after it.
    Dukascopy1m,
    /// OANDA's `5s` bars, fetched a UTC day a chunk (`crate::klines`'s `ingest_klines_chunked`, one day wide for
    /// OANDA). A UTC day is held by its chunk key or by its empty marker; a span's other writer is a fetch of the
    /// coarser interval, under the chunk key of each UTC day the span touches. Its fetch tops it up
    /// ([`Self::of_fetch`]).
    Oanda5s,
}

impl FinerSource {
    /// The source of `venue`'s built bars, by its word: what `store bars-from-finer --venue` names.
    #[must_use]
    pub fn of_venue(venue: &str) -> Option<Self> {
        match Venue::from_word(venue)? {
            Venue::Dukascopy => Some(Self::Dukascopy1m),
            Venue::Oanda => Some(Self::Oanda5s),
            _ => None,
        }
    }

    /// The source a `Backfill` of `venue`'s `interval` series tops up, when the keep-fresh run builds its coarser bars
    /// right after that fetch: OANDA's `5s`. Dukascopy's `1m` is topped up by its import, whose lane builds them, so a
    /// fetch builds nothing here.
    #[must_use]
    pub fn of_fetch(venue: &str, interval: &str) -> Option<Self> {
        Self::of_venue(venue).filter(|source| {
            *source == Self::Oanda5s && source.interval().word().as_str() == interval
        })
    }

    /// The origin both the finer and the built series live under.
    #[must_use]
    pub const fn origin(self) -> SeriesOrigin {
        match self {
            Self::Dukascopy1m => ORIGIN,
            Self::Oanda5s => SeriesOrigin::venue(Venue::Oanda),
        }
    }

    /// The finer interval every bar is built from.
    #[must_use]
    pub const fn interval(self) -> BarInterval {
        match self {
            Self::Dukascopy1m => BarInterval::Time { count: 1, unit: TimeUnit::Minute },
            Self::Oanda5s => BarInterval::Time { count: 5, unit: TimeUnit::Second },
        }
    }

    /// Whether `interval` is built from this source: a whole number of finer steps, more than one, dividing a UTC day.
    #[must_use]
    pub fn builds(self, interval: BarInterval) -> bool {
        let Some(finer) = self.interval().step_ms() else { return false };
        interval
            .step_ms()
            .is_some_and(|step| step > finer && step % finer == 0 && MS_PER_DAY % step == 0)
    }

    /// The key a writer of `interval` spends over `[start, end]`: Dukascopy's resample key, OANDA's day-chunk key.
    fn writer_key(self, symbol: &str, interval: BarInterval, (start, end): (i64, i64)) -> String {
        let word = interval.word();
        match self {
            Self::Dukascopy1m => {
                resample_commit_key(symbol, word.as_str(), TimestampRange::of(start, end))
            }
            Self::Oanda5s => commit_key(self.origin().word(), symbol, word.as_str(), start, end),
        }
    }

    /// The keys spent before the bars of the span `[open, close)` of `interval` are written: what the span's other
    /// writer would spend (the variants' doc).
    fn span_keys(
        self,
        symbol: &str,
        interval: BarInterval,
        (open, close): (i64, i64),
    ) -> Vec<String> {
        match self {
            Self::Dukascopy1m => vec![self.writer_key(symbol, interval, (open, close - 1))],
            Self::Oanda5s => (open.div_euclid(MS_PER_DAY)..=(close - 1).div_euclid(MS_PER_DAY))
                .map(|d| {
                    self.writer_key(symbol, interval, (d * MS_PER_DAY, (d + 1) * MS_PER_DAY - 1))
                })
                .collect(),
        }
    }
}

/// The commit key of bars BUILT FROM a series' stored finer bars ([`bars_from_finer`]), over the opens of the first and
/// the last bar one append writes: a key of its own, never one another writer spends, so `--produced-by
/// dukascopy-from-1m` (or `oanda-from-5s`) names these rows.
#[must_use]
pub fn from_finer_commit_key(
    source: FinerSource,
    symbol: &str,
    interval: &str,
    first: i64,
    last: i64,
) -> String {
    match source {
        FinerSource::Dukascopy1m => {
            format!("dukascopy-from-1m:{symbol}:{interval}:{first}-{last}")
        }
        FinerSource::Oanda5s => format!("oanda-from-5s:{symbol}:{interval}:{first}-{last}"),
    }
}

/// What [`bars_from_finer`] found, would write and wrote for one interval of one symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarsFromFiner {
    /// The series it was built from.
    pub source: FinerSource,
    /// The series' symbol.
    pub symbol: String,
    /// The interval built.
    pub interval: BarInterval,
    /// The spans built (a rehearsal: that would be).
    pub spans: usize,
    /// Their bars: written, or in a rehearsal what would be.
    pub to_write: usize,
    /// The bars the store took: `0` for a rehearsal.
    pub written: usize,
    /// Spans holding finer bars that already hold a bar of the interval: skipped, never replaced.
    pub stored: usize,
    /// Spans holding finer bars a UTC day of which the finer series' settled keys do not cover whole: left for a
    /// later run.
    pub short: usize,
}

impl BarsFromFiner {
    /// One line for an operator.
    #[must_use]
    pub fn line(&self) -> String {
        let finer = self.source.interval();
        format!(
            "{} {} {} from {finer}: {} spans to build ({} bars), {} written; {} spans already hold {} bars \
             (kept), {} whose {finer} bars do not cover every UTC day (left)",
            self.source.origin().word(),
            self.symbol,
            self.interval,
            self.spans,
            self.to_write,
            self.written,
            self.stored,
            self.interval,
            self.short,
        )
    }
}

/// The intervals `symbol`'s sourceless bar series of `source`'s venue are stored at that [`FinerSource::builds`],
/// finest first: what a run builds when no interval is named.
///
/// # Errors
/// The store's series list did not read.
pub fn intervals_from_finer(
    hist: &HistoryStoreDataFusion,
    source: FinerSource,
    symbol: &str,
) -> Result<Vec<BarInterval>, CollectError> {
    let mut steps: Vec<(i64, BarInterval)> = hist
        .list_series()?
        .into_iter()
        .filter(|id| {
            id.kind == StoreKindId::Bar
                && id.venue == source.origin()
                && id.source.is_none()
                && id.group.is_none()
                && id.market.is_none()
                && id.symbol == symbol
        })
        .filter_map(|id| id.interval.filter(|iv| source.builds(*iv)))
        .filter_map(|iv| Some((iv.step_ms()?, iv)))
        .collect();
    steps.sort_by_key(|(step, _)| *step);
    steps.dedup_by_key(|(step, _)| *step);
    Ok(steps.into_iter().map(|(_, iv)| iv).collect())
}

/// **Build each of `intervals` over the UTC days `from_day..=to_day` from `symbol`'s stored finer bars of `source`**,
/// where the store lacks them (the module doc), or rehearse it when `dry_run`: one report per interval, in order. An
/// interval [`FinerSource::builds`] refuses is reported with nothing built. `from_day` and `to_day` may be any instant
/// of a day.
///
/// # Errors
/// A read, the key spend or the append failed; the intervals and pieces before it are stored.
pub fn bars_from_finer(
    hist: &HistoryStoreDataFusion,
    source: FinerSource,
    symbol: &str,
    market: &SessionCalendar,
    intervals: &[BarInterval],
    (from_day, to_day): (i64, i64),
    dry_run: bool,
) -> Result<Vec<BarsFromFiner>, CollectError> {
    let _owner = (source == FinerSource::Dukascopy1m).then(|| DayOwnerLock::acquire(hist, symbol));
    let held = held_days(hist, source, symbol)?;
    let from = from_day.div_euclid(MS_PER_DAY) * MS_PER_DAY;
    let to = to_day.div_euclid(MS_PER_DAY) * MS_PER_DAY + MS_PER_DAY - 1;
    let mut reports = Vec::with_capacity(intervals.len());
    for &interval in intervals {
        let mut report = BarsFromFiner {
            source,
            symbol: symbol.to_string(),
            interval,
            spans: 0,
            to_write: 0,
            written: 0,
            stored: 0,
            short: 0,
        };
        if source.builds(interval) {
            build(hist, &mut report, market, &held, (from, to), dry_run)?;
        }
        tracing::info!("{}", report.line());
        reports.push(report);
    }
    Ok(reports)
}

/// The finer series' settled keys (an empty marker's as its day's) as a one-owner table, whose `covered_ms` says how
/// much of a UTC day they hold. A key whose bounds do not parse holds nothing.
fn held_days(
    hist: &HistoryStoreDataFusion,
    source: FinerSource,
    symbol: &str,
) -> Result<DayOwners, CollectError> {
    let finer = source.interval();
    let series = SeriesId::per_symbol(StoreKindId::Bar, source.origin(), symbol, Some(finer));
    let (_, keys) = hist.series_facts(&series)?;
    let mut head = source.writer_key(symbol, finer, (0, 0));
    head.truncate(head.len() - "0-0".len());
    let keys = keys
        .into_iter()
        .filter_map(|key| {
            let bounds = key.strip_prefix(head.as_str())?;
            let range = parse_bounds(bounds.strip_suffix(EMPTY_MARKER_SUFFIX).unwrap_or(bounds))?;
            Some(DayOwnerKey { lane: DayOwnerRole::Http, range: Some(range), key })
        })
        .collect();
    // Only `covered_ms` is asked of it, which reads no publication margin.
    Ok(DayOwners::new(0, keys))
}

/// [`bars_from_finer`] for one interval over `[from, to]`, piece by piece.
fn build(
    hist: &HistoryStoreDataFusion,
    report: &mut BarsFromFiner,
    market: &SessionCalendar,
    held: &DayOwners,
    (from, to): (i64, i64),
    dry_run: bool,
) -> Result<(), CollectError> {
    let (source, symbol, interval) = (report.source, report.symbol.clone(), report.interval);
    let Some(step) = interval.step_ms() else { return Ok(()) };
    // The span the ticks' bars are keyed by: one bar cut by the market's day, else the UTC day.
    let (span_step, grid): (i64, &dyn MarketDay) =
        if cut_by_market_day(step, market) { (step, market) } else { (MS_PER_DAY, &MarketDayUtc) };
    let mut spans = Vec::new();
    let mut open = bar_open_in(from, span_step, grid);
    while open <= to {
        let close = bar_next_open(open, span_step, grid);
        if close <= open {
            break;
        }
        spans.push((open, close));
        open = close;
    }
    let whole = |open: i64, close: i64| {
        (open.div_euclid(MS_PER_DAY)..=(close - 1).div_euclid(MS_PER_DAY)).all(|d| {
            let day = d * MS_PER_DAY;
            held.covered_ms(day, day + MS_PER_DAY - 1) >= MS_PER_DAY
        })
    };
    let per_piece = usize::try_from(PIECE_MS / span_step).unwrap_or(1).max(1);
    for piece in spans.chunks(per_piece) {
        let (first, last) = (piece[0].0, piece[piece.len() - 1].1 - 1);
        let finer = hist.load_bars(
            source.origin(),
            &symbol,
            source.interval(),
            TimestampRange::of(first, last),
        )?;
        let stored = stored_opens(hist, source, &symbol, interval, step, (first, last))?;
        let mut plan: Vec<(i64, i64, Vec<Bar>)> = Vec::new();
        for &(open, close) in piece {
            let lo = finer.partition_point(|b| b.timestamp < open);
            let hi = finer.partition_point(|b| b.timestamp < close);
            if lo == hi {
                continue;
            }
            if taken(&stored, (open, close), step, grid) {
                report.stored += 1;
            } else if !whole(open, close) {
                report.short += 1;
            } else {
                plan.push((open, close, vike_marketdata::resample_in(&finer[lo..hi], step, grid)));
            }
        }
        if plan.is_empty() {
            continue;
        }
        if !dry_run {
            let mut keys: Vec<String> = plan
                .iter()
                .flat_map(|(open, close, _)| source.span_keys(&symbol, interval, (*open, *close)))
                .collect();
            keys.dedup();
            let series =
                SeriesId::per_symbol(StoreKindId::Bar, source.origin(), &symbol, Some(interval));
            hist.spend_keys_without_rows(
                &series,
                &keys.iter().map(String::as_str).collect::<Vec<_>>(),
            )?;
            // A writer that stored a span's bars since the read above keeps them: its key is the one just spent.
            let stored = stored_opens(hist, source, &symbol, interval, step, (first, last))?;
            plan.retain(|(open, close, _)| !taken(&stored, (*open, *close), step, grid));
        }
        report.spans += plan.len();
        let bars: Vec<Bar> = plan.into_iter().flat_map(|(_, _, bars)| bars).collect();
        report.to_write += bars.len();
        if !dry_run {
            report.written += append_bars_from_finer(hist, source, &symbol, interval, &bars)?;
        }
    }
    Ok(())
}

/// Store `bars`, built from the stored finer bars, in one append under [`from_finer_commit_key`]. Returns the bars
/// written.
fn append_bars_from_finer(
    hist: &HistoryStoreDataFusion,
    source: FinerSource,
    symbol: &str,
    interval: BarInterval,
    bars: &[Bar],
) -> Result<usize, CollectError> {
    let (Some(first), Some(last)) = (bars.first(), bars.last()) else { return Ok(0) };
    let word = interval.word();
    let key = from_finer_commit_key(source, symbol, word.as_str(), first.timestamp, last.timestamp);
    Ok(hist.append_bars(source.origin(), symbol, interval, bars, Some(&key))?)
}

/// The opens of `interval`'s stored bars that can meet `[first, last]`, ascending.
fn stored_opens(
    hist: &HistoryStoreDataFusion,
    source: FinerSource,
    symbol: &str,
    interval: BarInterval,
    step: i64,
    (first, last): (i64, i64),
) -> Result<Vec<i64>, CollectError> {
    let range = TimestampRange::of(first - 2 * step, last);
    let bars = hist.load_bars(source.origin(), symbol, interval, range)?;
    Ok(bars.iter().map(|b| b.timestamp).collect())
}

/// Whether a stored bar of `step` (its opens `stored`, ascending) meets the span `[open, close)`: one on `grid`'s cut
/// spans to the next bar of it, one off the cut (an old bar of the UTC day) its `step` from its open. A bar ends at
/// most an hour past its step (a day the clocks change), so only those opened inside two steps before can.
fn taken(stored: &[i64], (open, close): (i64, i64), step: i64, grid: &dyn MarketDay) -> bool {
    let end = |ts: i64| {
        if bar_open_in(ts, step, grid) == ts { bar_next_open(ts, step, grid) } else { ts + step }
    };
    let before = stored.partition_point(|&ts| ts < close);
    stored[..before].iter().rev().take_while(|&&ts| ts > open - 2 * step).any(|&ts| end(ts) > open)
}

#[path = "bars_from_finer_tests.rs"]
#[cfg(test)]
mod bars_from_finer_tests;
