//! The data slice a Run executes over, and the store catalog folds the slice picker lists.

use std::collections::HashSet;

use vike_data::{HistoryStore, HistoryStoreError, SeriesId, TimestampRange};
use vike_model::StoreKindId;
use vike_model::run_request::replay::ReplayKind;

#[cfg(doc)]
use super::RunError;

/// The data window a Run executes over.
///
/// `symbols` is a LIST (was a single `symbol`): `StrategyEngine::run`/`run_ticks` have always
/// accepted several series, and a cross-instrument strategy needs them together in one run. Use
/// [`DataSlice::bars`] for the single-symbol bar case — it is exactly the old struct literal.
#[derive(Debug, Clone, PartialEq)]
pub struct DataSlice {
    pub venue: String,
    /// One or more symbols, in the order the engine should register them.
    pub symbols: Vec<String>,
    /// Bar step (`"1m"`). Unused — and conventionally empty — for [`ReplayKind::Tick`].
    pub interval: String,
    pub range: TimestampRange,
    pub kind: ReplayKind,
}

impl DataSlice {
    /// A single-symbol BAR slice — the original `DataSlice { venue, symbol, interval, range }`.
    pub fn bars(
        venue: impl Into<String>,
        symbol: impl Into<String>,
        interval: impl Into<String>,
        range: TimestampRange,
    ) -> Self {
        DataSlice {
            venue: venue.into(),
            symbols: vec![symbol.into()],
            interval: interval.into(),
            range,
            kind: ReplayKind::Bar,
        }
    }

    /// A multi-symbol BAR slice. NB `StrategyEngine::new` asserts every symbol's bar series shares
    /// one length; the profile run refuses a misaligned pick first, a [`RunError::Data`] rather
    /// than the assert panicking a worker thread.
    pub fn multi_bars(
        venue: impl Into<String>,
        symbols: Vec<String>,
        interval: impl Into<String>,
        range: TimestampRange,
    ) -> Self {
        DataSlice {
            venue: venue.into(),
            symbols,
            interval: interval.into(),
            range,
            kind: ReplayKind::Bar,
        }
    }

    /// A TICK slice over the store's recorded quote/trade/book series.
    pub fn ticks(venue: impl Into<String>, symbols: Vec<String>, range: TimestampRange) -> Self {
        DataSlice {
            venue: venue.into(),
            symbols,
            interval: String::new(),
            range,
            kind: ReplayKind::Tick,
        }
    }

    /// The first symbol (`""` for the degenerate empty slice) — for the many single-symbol call
    /// sites that used to read `slice.symbol`.
    pub fn symbol(&self) -> &str {
        self.symbols.first().map(String::as_str).unwrap_or("")
    }

    /// A compact human label, e.g. `binance · BTCUSDT · 1m` or `polymarket · TKN+1 · ticks`.
    pub fn label(&self) -> String {
        let symbol = match self.symbols.len() {
            0 => "(no symbol)".to_string(),
            1 => self.symbols[0].clone(),
            n => format!("{}+{}", self.symbols[0], n - 1),
        };
        let tail = match self.kind {
            ReplayKind::Bar => self.interval.clone(),
            ReplayKind::Tick => "ticks".to_string(),
        };
        format!("{} · {symbol} · {tail}", self.venue)
    }
}

/// The `(venue, symbol, interval)` triples of every `kind=bar` series in the store, in
/// `list_series`'s stable sorted order (tick series — `interval == None` — are dropped). The ONE
/// place the "bars only, interval present" filter over [`HistoryStore::list_series`] lives —
/// the Studio's picker reaches it through [`series_lists`] rather than re-deriving the filter
/// (the retired `vike-mcp` `list_series` tool was the second caller; its successor,
/// `vike-mcp`, lists series over the datahub wire verb instead of a local store). Takes the
/// TRAIT (split-plane B12), so the Studio's picker enumerates a remote `HistoryStoreDatahub` exactly
/// like a local `HistoryStoreDataFusion`.
pub fn bar_series(
    store: &dyn HistoryStore,
) -> Result<Vec<(String, String, String)>, HistoryStoreError> {
    Ok(bar_rows(&store.list_series()?))
}

/// [`bar_series`]'s filter, over an ALREADY-listed catalog — the pure half, so [`series_lists`]
/// can fold one `list_series` answer three ways instead of asking three times.
///
/// A `source=` lane is skipped, as [`tick_rows`] skips one: a bar slice loads the series with no
/// source (`HistoryStore::load_bars` names none), so a lane beside it listed the same
/// `venue · symbol · interval` row twice in the picker, both running the one series. Rows are
/// distinct.
fn bar_rows(listed: &[SeriesId]) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    let mut seen = HashSet::new();
    for s in listed {
        // A provider's `market=` leaf too: the slice's read names no market, so it would load another series.
        if s.kind != StoreKindId::Bar || s.source.is_some() || s.market.is_some() {
            continue;
        }
        let Some(interval) = s.interval else { continue };
        let row = (s.venue.to_string(), s.symbol.clone(), interval.to_string());
        if seen.insert(row.clone()) {
            out.push(row);
        }
    }
    out
}

/// The store `kind=` values a tick slice can actually REPLAY: [`StoreKindId::TICK_LANES`], the list
/// `vike_backtest::run::tick_replay::SeriesKind::Tick`'s `store_kinds` answers with (`scan_quotes` /
/// `scan_trades` / `scan_book_updates`), read from `vike-data` because this crate links no harness.
/// [`tick_series`] filters by it and [`depth_only_series`] is its complement, so a lane the replay
/// gains is listed and disclosed with no edit here.
fn is_replayable(kind: StoreKindId) -> bool {
    StoreKindId::TICK_LANES.contains(&kind)
}

/// The store `kind=` this module lists as RECORDED-but-not-replayable — see [`depth_only_series`]
/// for the argument, which is the whole reason the value has a name here at all.
pub const UNREPLAYABLE_TICK_KIND: StoreKindId = StoreKindId::Depth;

/// The DISTINCT `(venue, symbol)` pairs that have any REPLAYABLE tick series
/// ([`StoreKindId::TICK_LANES`]), in `list_series`'s stable sorted order — the tick twin of
/// [`bar_series`], and what the Studio's slice picker lists under "ticks".
///
/// Deduplicated across kinds on purpose: `replay_ticks` scans all three kinds for a symbol and
/// merges them, so one picker row per `(venue, symbol)` is exactly one runnable slice. A symbol
/// recorded as quotes AND trades must not appear twice.
///
/// ⚠ **`kind=depth` is deliberately NOT admitted here, and its exclusion is REPORTED rather than
/// silent** — [`depth_only_series`] names the instruments it costs. The exclusion needs writing
/// down precisely because adding the arm would compile and run: `crates/vike-data/src/
/// store/store_kind.rs`'s `STORE_KINDS` marks `depth` a tick lane carrying the same `L2BookUpdate` rows
/// and the same codec as `book`, so the rows would drop straight into `merge_ticks`. Two
/// independent facts say no anyway:
///
/// - **The replay has no depth lane at all.** `vike_backtest::run::tick_replay::replay_ticks` reads
///   `scan_quotes`/`scan_trades`/`scan_book_updates` and never `scan_depth`, and its per-series
///   lane filter `vike_backtest::run::tick_replay::SeriesKind` has no depth variant to select one. A
///   depth-only row listed here would pick a slice that loads nothing and die as
///   [`RunError::Data`] — a broken arm, not a feature.
/// - **Folding depth into the book lane is the thing the store layout exists to prevent.** That
///   `STORE_KINDS` row states its own identity: depth is the CONFLATING L2 lane, a periodic full
///   snapshot with every intermediate book state discarded, kept a DIFFERENT series from `book`
///   on purpose because the path IS the disclosure. `crates/vike-store/src/live_rec.rs`'s
///   `l2_snapshot` carries the consequence of ignoring that — a market-making backtest run over
///   teleporting depth reports fills it could never have got. Routing depth rows into the `books`
///   slot would hand a strategy conflated snapshots under the name of a lossless book, silently,
///   which is a worse defect than the one this doc exists to close.
pub fn tick_series(store: &dyn HistoryStore) -> Result<Vec<(String, String)>, HistoryStoreError> {
    Ok(tick_rows(&store.list_series()?))
}

/// [`tick_series`]'s filter, over an ALREADY-listed catalog — the pure half (see [`bar_rows`]).
fn tick_rows(listed: &[SeriesId]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen = HashSet::new();
    for s in listed {
        // A `source=` lane is listed and no replay reads it: alone it would be a slice that loads nothing. A
        // `market=` leaf likewise: the replay's read names no market.
        if !is_replayable(s.kind) || s.source.is_some() || s.market.is_some() {
            continue;
        }
        let pair = (s.venue.to_string(), s.symbol.clone());
        if seen.insert(pair.clone()) {
            out.push(pair);
        }
    }
    out
}

/// The DISTINCT `(venue, symbol)` pairs whose ONLY recorded tick data is
/// [`UNREPLAYABLE_TICK_KIND`] — present in the store, listed by [`HistoryStore::list_series`], and
/// not replayable by any slice this module can build.
///
/// This is the disclosure half of [`tick_series`]'s filter, and it exists because that filter's
/// omission used to be invisible. `subscribe_depth` is an independently subscribable lane on
/// several bridges, so an instrument recorded through it alone is a real store state — and it
/// appeared in NO Studio list, which a human reads as the store's complete runnable inventory.
/// "There is no such data" and "the data is there and cannot be replayed" then looked the same,
/// and only the second one has an action attached to it (record `book`/`trade`/`quote` too).
///
/// A pair that ALSO has a replayable lane is excluded: it is already a pickable tick row, and its
/// depth series adds nothing the picker can offer separately. So the returned set is exactly the
/// instruments [`tick_series`] costs, never a second opinion about ones it already lists.
///
/// Ordering and dedup follow [`tick_series`]: `list_series`'s stable sorted order, one entry per
/// `(venue, symbol)`.
pub fn depth_only_series(
    store: &dyn HistoryStore,
) -> Result<Vec<(String, String)>, HistoryStoreError> {
    Ok(depth_only_rows(&store.list_series()?))
}

/// [`depth_only_series`]'s filter, over an ALREADY-listed catalog — the pure half (see
/// [`bar_rows`]).
fn depth_only_rows(listed: &[SeriesId]) -> Vec<(String, String)> {
    let mut depth: Vec<(String, String)> = Vec::new();
    let mut depth_seen = HashSet::new();
    let mut replayable = HashSet::new();
    for s in listed {
        let pair = || (s.venue.to_string(), s.symbol.clone());
        if s.kind == UNREPLAYABLE_TICK_KIND {
            if depth_seen.insert(pair()) {
                depth.push(pair());
            }
        } else if is_replayable(s.kind) {
            replayable.insert(pair());
        }
    }
    depth.retain(|pair| !replayable.contains(pair));
    depth
}

/// Every list the Studio's slice picker draws, folded from ONE [`HistoryStore::list_series`] call.
///
/// The three fields are exactly what [`bar_series`], [`tick_series`] and [`depth_only_series`]
/// return — same filters, same order, same dedup, because [`series_lists`] and those three
/// functions call the SAME pure folds ([`bar_rows`]/[`tick_rows`]/[`depth_only_rows`]). There is
/// no second reading of the catalog rules for the two shapes to drift apart in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeriesLists {
    /// `(venue, symbol, interval)` per `kind=bar` series — [`bar_series`]'s answer.
    pub bars: Vec<(String, String, String)>,
    /// `(venue, symbol)` per instrument with a replayable tick lane — [`tick_series`]'s answer.
    pub ticks: Vec<(String, String)>,
    /// `(venue, symbol)` per instrument recorded ONLY as `kind=depth` — [`depth_only_series`]'s
    /// answer, the disclosure half.
    pub depth_only: Vec<(String, String)>,
}

/// Fold the store's catalog into all three picker lists with a SINGLE [`HistoryStore::list_series`]
/// call.
///
/// The Studio's picker used to call [`bar_series`], then [`tick_series`], then
/// [`depth_only_series`] — three enumerations of one catalog, and on a `HistoryStoreDatahub` (which is
/// connect-per-read since split-plane B12) three fresh TCP connects for one Refresh click. The
/// three filters are pure functions of the SAME list, so asking three times bought nothing but
/// latency.
///
/// It also makes an existing claim literally true rather than nearly true:
/// `crates/vike-studio/src/panes/slice_picker.rs`'s picker — the sentence now lives on `StudioSlicePicker::apply`, the
/// fold `StudioSlicePicker::refresh` shares with the off-thread path — has always documented that "every filter folds the same
/// `list_series` call, so a mixed outcome — bars listed, ticks refused — is unreachable". With
/// three calls that held only because every impl in the tree answers the verb the same way twice
/// in a row; with one call it holds by construction.
///
/// It deliberately does NOT cache: this is a one-shot maintenance walk (open / Refresh), and a
/// cache would be a second answer that can disagree with the store.
pub fn series_lists(store: &dyn HistoryStore) -> Result<SeriesLists, HistoryStoreError> {
    let listed = store.list_series()?;
    Ok(SeriesLists {
        bars: bar_rows(&listed),
        ticks: tick_rows(&listed),
        depth_only: depth_only_rows(&listed),
    })
}

#[path = "slice_tests.rs"]
#[cfg(test)]
mod slice_tests;
