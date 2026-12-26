//! Where a bar run's bars come from (`[data] source` / `[data] file`, decision 0268): the one read
//! `load_profile_bars` and `load_profile_detail_bars` make per series, and what the report says about it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use vike_data::csv_bars::CsvBarsColumns;
use vike_data::store::store_kind::FILE_SOURCE;
use vike_data::{HistoryStore, HistoryStoreCsv, PlannedRead, TimestampRange};
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::run_request::replay::ReplayKind;
use vike_model::{SeriesOrigin, StoreKindId};

use crate::HarnessError;
use crate::run::data_notes::NoteBacktestData;
use crate::run::profile::BarSource;
use crate::run::profile::ProfileBacktest;
use crate::run::refusals::RefusalBacktestProfile;

/// The bars of `(venue, symbol)` at `interval` in `range`, from where the profile says: the venue's own
/// candles (`HistoryStore::load_bars`, unchanged), a lane of `store` (`load_bars_sourced_capped`), or the
/// file (`HistoryStoreCsv`, read through the same sourced verb under [`FILE_SOURCE`]).
///
/// A read holding no bar in the window is REFUSED, whichever of the three it is: an empty run would read as a
/// strategy that did nothing. The venue's is [`RefusalBacktestProfile::DataSeriesNoBarsInWindow`] (it names the
/// series, the window and how to fetch it); a lane's or a file's is [`holds_no_bars`]. The venue's bars are
/// split-adjusted where the operator entered a split of the series (`KeptRows::adjust_for_splits`; each split's
/// report line is added to `split_lines` once). A lane's or a file's bars are read as they are: a file may come
/// adjusted already.
pub(crate) fn load_series_bars(
    profile: &ProfileBacktest,
    store: &Arc<dyn HistoryStore + Send + Sync>,
    venue: &str,
    symbol: &str,
    interval: &str,
    range: TimestampRange,
    split_lines: &mut Vec<vike_analytics::record::DataWarning>,
) -> Result<Vec<Bar>, HarnessError> {
    let data = |e: vike_data::HistoryStoreError| HarnessError::store_read(&e, e.to_string());
    // A provider's market (`data.market`) is read under the provider, from its market's leaves alone; `venue` stays
    // the venue the series is judged by (its splits below).
    let (market, read_venue) = match profile.data.read_market() {
        Some((provider, market)) => (Some(market), provider),
        None => (None, venue),
    };
    // The words a store read names, typed once per series (a file's are typed by its own door, `HistoryStoreCsv::open`).
    let typed = || Ok::<_, HarnessError>((bar_origin(read_venue)?, bar_interval(interval)?));
    let (bars, from) = match profile.data.bar_source()? {
        BarSource::Venue => {
            let (origin, typed_interval) = typed()?;
            let store = vike_data::reading_market(store.as_ref(), market).map_err(data)?;
            let mut bars = store.load_bars(origin, symbol, typed_interval, range).map_err(data)?;
            if bars.is_empty() {
                // An open end is spelled `…`, as the fetch's usage does.
                let bound = |b: &str| (if b.is_empty() { "…" } else { b }).to_string();
                return Err(HarnessError::from(RefusalBacktestProfile::DataSeriesNoBarsInWindow {
                    venue: read_venue.to_string(),
                    symbol: symbol.to_string(),
                    interval: interval.to_string(),
                    from: bound(&profile.data.from),
                    to: bound(&profile.data.to),
                }));
            }
            for line in profile.kept.adjust_for_splits(venue, symbol, &mut bars)? {
                if !split_lines.contains(&line) {
                    split_lines.push(line);
                }
            }
            return Ok(bars);
        }
        BarSource::Lane(lane) => {
            let (read_venue, interval) = typed()?;
            (
                vike_data::reading_market(store.as_ref(), market)
                    .and_then(|store| {
                        store.load_bars_sourced_capped(
                            read_venue, lane, symbol, interval, range, None,
                        )
                    })
                    .map_err(data)?,
                format!("the lane `{lane}`"),
            )
        }
        BarSource::File(written) => {
            let path = file_path(profile, written);
            let format = profile.data.csv_format()?;
            let file = HistoryStoreCsv::open(
                &path,
                &CsvBarsColumns::Header,
                &format,
                venue,
                symbol,
                interval,
            )
            .map_err(data)?;
            // The file's series as its door typed it; one with no interval reads nothing.
            let id = file.series();
            let bars = id
                .interval
                .map_or(Ok(Vec::new()), |interval| {
                    file.load_bars_sourced_capped(
                        id.venue,
                        FILE_SOURCE,
                        symbol,
                        interval,
                        range,
                        None,
                    )
                })
                .map_err(data)?;
            (bars, format!("the file {}", path.display()))
        }
    };
    if bars.is_empty() {
        return Err(holds_no_bars(&from, interval, venue, symbol));
    }
    Ok(bars)
}

/// The origin a bar read of the profile's venue word `venue` names, refused by the store's door
/// (`vike_data::series_origin`) when the word names none.
fn bar_origin(venue: &str) -> Result<SeriesOrigin, HarnessError> {
    vike_data::series_origin(StoreKindId::Bar, venue).map_err(|r| HarnessError::Data(r.rendered()))
}

/// The profile's interval word `interval` typed, refused by the store's door (`vike_data::series_interval`).
fn bar_interval(interval: &str) -> Result<BarInterval, HarnessError> {
    vike_data::series_interval(interval).map_err(|r| HarnessError::Data(r.rendered()))
}

/// The refusal of a read that holds no bar between `data.from` and `data.to`: `from` names where it read (a tick run's
/// trade-count seed says it too, `crate::run::tick_replay`).
pub(crate) fn holds_no_bars(from: &str, interval: &str, venue: &str, symbol: &str) -> HarnessError {
    HarnessError::Data(format!(
        "{from} holds no {interval} bars for ({venue:?}, {symbol:?}) between data.from and \
         data.to, so this run would trade nothing — check the window and the series it names"
    ))
}

/// The `n`-trade bars of `(venue, symbol)` in `range` (`interval` is their `<n>t` word) and, index for index, their
/// closes: the stored trades folded by the one law (`vike_marketdata::TradeCountFold`, decision 0315) from the
/// ordinal of the window's first trade in the series' ONE continuous count (`HistoryStore::trade_ordinal`, counted
/// by the datahub from the first live-recorded trade), so bar `k` holds the trades of ordinals `[k·n, (k+1)·n)`
/// whatever window reads it. The fold emits no partial bar: the bars kept open at or after `data.from` and close by
/// `data.to`. The trades are read one UTC day at a time (the backtesthub's cache keeps trades by day), so a run holds
/// its bars and one day of trades, never its window's.
///
/// A series with no live-recorded trade has no origin and is refused by name; a window that holds no whole bar is
/// refused as an empty read is ([`load_series_bars`]').
pub(crate) fn load_count_bars(
    store: &(dyn HistoryStore + Send + Sync),
    venue: &str,
    symbol: &str,
    interval: &str,
    n: u32,
    range: TimestampRange,
) -> Result<(Vec<Bar>, Vec<i64>), HarnessError> {
    use vike_model::{MS_PER_DAY, utc_day};
    let data = |e: vike_data::HistoryStoreError| HarnessError::store_read(&e, e.to_string());
    // An open end is refused beside a count word (`ProfileBacktest::refuse_beside_a_count_word`).
    let (Some(from), Some(to)) = (range.start, range.end) else {
        return Err(holds_no_bars("an open window", interval, venue, symbol));
    };
    let origin = vike_data::series_origin(StoreKindId::Trade, venue)
        .map_err(|r| HarnessError::Data(r.rendered()))?;
    let Some(first) = store.trade_ordinal(origin, symbol, from).map_err(data)? else {
        return Err(HarnessError::from(RefusalBacktestProfile::DataIntervalCountNoLiveTape {
            interval: interval.to_string(),
            venue: venue.to_string(),
            symbol: symbol.to_string(),
        }));
    };
    let mut fold = vike_marketdata::TradeCountFold::new(n, first);
    let (mut bars, mut closes) = (Vec::new(), Vec::new());
    let mut day = from;
    while day <= to {
        let end = (utc_day(day) + 1) * MS_PER_DAY - 1;
        let trades = store
            .scan_trades(origin, symbol, TimestampRange::of(day, end.min(to)))
            .map_err(data)?;
        for trade in &trades {
            if let Some((bar, close)) = fold.push(trade) {
                bars.push(bar);
                closes.push(close);
            }
        }
        day = end + 1;
    }
    if bars.is_empty() {
        return Err(holds_no_bars("the venue's stored trades", interval, venue, symbol));
    }
    Ok((bars, closes))
}

/// The store reads `load_profile_bars` makes through [`load_series_bars`], named ahead
/// (`crate::run::data_plan::planned_reads`'s rule): each series' bars over the window, from the venue or the lane.
/// None on the tick lane, and none for a file's bars, which no store reads.
pub(crate) fn price_reads(profile: &ProfileBacktest) -> Vec<PlannedRead> {
    let (ReplayKind::Bar, Ok(range), Ok(source), None) =
        (profile.data.kind, profile.range(), profile.data.bar_source(), profile.data.read_market())
    else {
        // shortcut: a market's reads are named ahead of no store (a `PlannedRead` names no market); each is still
        // made by its verb. Give `PlannedRead` a market when a provider's run wants its reads fetched at once.
        return Vec::new();
    };
    // A trade-count run reads trades a day at a time (`load_count_bars`), no bar series to name ahead; a word no
    // read can name is named ahead of nothing (each read is still made, and refused, by its verb).
    let Some(interval) = BarInterval::from_word(&profile.data.interval) else {
        return Vec::new();
    };
    if matches!(interval, BarInterval::Trades(_)) {
        return Vec::new();
    }
    profile
        .data
        .resolved_series()
        .into_iter()
        .filter_map(|s| {
            let venue = SeriesOrigin::of_kind(StoreKindId::Bar, &s.venue)?;
            let symbol = s.symbol;
            match source {
                BarSource::Venue => Some(PlannedRead::Bars { venue, symbol, interval, range }),
                BarSource::Lane(lane) => Some(PlannedRead::BarsSourcedCapped {
                    venue,
                    source: lane.to_string(),
                    symbol,
                    interval,
                    range,
                    budget: None,
                }),
                BarSource::File(_) => None,
            }
        })
        .collect()
}

/// The file `data.file` names: a relative path resolves against the profile's own directory, as
/// `[exchange.resolution] path` does.
fn file_path(profile: &ProfileBacktest, written: &str) -> PathBuf {
    match (Path::new(written).is_relative(), profile.base_dir.as_deref()) {
        (true, Some(dir)) => dir.join(written),
        _ => PathBuf::from(written),
    }
}

/// What the report says this run read, `None` for the venue's own candles: the lane, or `file:` and the
/// resolved path. The realism stamp's `data.source` value, and the subject of [`source_line`].
pub(crate) fn source_label(profile: &ProfileBacktest) -> Option<String> {
    match profile.data.bar_source().ok()? {
        BarSource::Venue => None,
        BarSource::Lane(lane) => Some(lane.to_string()),
        BarSource::File(written) => {
            Some(format!("{FILE_SOURCE}:{}", file_path(profile, written).display()))
        }
    }
}

/// The run's one report line naming where its bars came from, `None` for the venue's own candles.
pub(super) fn source_line(
    profile: &ProfileBacktest,
) -> Option<vike_analytics::record::DataWarning> {
    let note = match profile.data.bar_source().ok()? {
        BarSource::Venue => return None,
        BarSource::Lane(lane) => NoteBacktestData::BarsFromLane { lane: lane.to_string() },
        BarSource::File(written) => NoteBacktestData::BarsFromFile {
            path: file_path(profile, written).display().to_string(),
        },
    };
    Some(vike_analytics::record::DataWarning::of(&note))
}
