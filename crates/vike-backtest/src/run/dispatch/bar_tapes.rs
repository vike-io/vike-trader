//! A SEARCH's loaded bars (the bars' twin of `crate::run::tick_replay::tapes`): what a bar run reads
//! (`super::load_profile_bars`: each series' bars, a trade-count series folded from its trades, the funding schedule;
//! `super::load_profile_detail_bars`: the intrabar detail tape), loaded ONCE per data input and handed to every point
//! of a parameter search as views of one held series (`vike_marketdata::BarSeriesShared`), tagged once. Until then
//! each point decoded its own `Vec<Bar>` per series, asked the store for its day stamps again, and a trade-count
//! point folded every trade of the window again: a search held one copy of its bars per worker.
//!
//! - **The key is everything those loads read** ([`BarKey`]): the profile's `[data]` slice (every field named, so a new
//!   one does not compile until it is put on one side), `run.attach_funding`, the operator's share splits and the
//!   profile's folder (a relative `data.file`); a bar is tagged with its bare symbol alone. A strategy param and the rest
//!   of the engine are the RUN's: two points with an equal key read the same bars over one store. ⚠ Anything those
//!   loads read later joins the key in the same change; `bar_tapes_tests.rs`'s `sweep_against_each_point_alone` is
//!   the guard.
//! - **The same answer a point's own load makes**: the same views, the same schedule, the same report lines in the
//!   same place (the memo is asked where the loads are made, so `run_backtest`'s refusal order holds), a split's line
//!   said once per run as the load says it.
//! - **Single flight.** The first point of a key loads it; the others wait on it and share it. A load that fails keeps
//!   nothing, and the next point loads again (and fails as it would alone).
//! - **One per request, never process-wide**: the search evaluator holds one
//!   (`crate::search::optimize::SearchEvaluatorStore`) over its one store, and it dies with the request. A single run
//!   holds none and loads its own bars; a portfolio (never a search point: `MountsBesideParamscan`) loads its own.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use vike_data::HistoryStore;
use vike_data::csv_bars::CsvBarsFormatWords;
use vike_marketdata::Bar;
use vike_model::StockSplit;

use super::FundingSchedule;
use crate::HarnessError;
use crate::run::kept_rows::SPLIT_ADJUSTED;
use crate::run::profile::{ProfileBacktest, ProfileData};
use crate::run::tick_replay::{ProfileDataReference, ProfileDataSeries};

/// Everything a bar load reads, over one store. Compared whole, not hashed: a search holds one key.
#[derive(PartialEq)]
struct BarKey {
    venue: Option<String>,
    symbols: Vec<String>,
    market: Option<String>,
    series: Vec<ProfileDataSeries>,
    /// A traded reference is one of the run's series (`ProfileData::resolved_series`).
    reference: Vec<ProfileDataReference>,
    interval: String,
    from: String,
    to: String,
    detail_interval: Option<String>,
    source: Option<String>,
    file: Option<String>,
    file_format: Option<CsvBarsFormatWords>,
    attach_funding: Option<bool>,
    splits: Vec<StockSplit>,
    /// Where a relative `data.file` resolves.
    base_dir: Option<PathBuf>,
}

impl BarKey {
    fn of(profile: &ProfileBacktest) -> BarKey {
        // Every field, named: a field added to `[data]` is put in the key or out of it here, or nothing builds.
        let ProfileData {
            venue,
            symbols,
            market,
            series,
            reference,
            interval,
            from,
            to,
            detail_interval,
            source,
            file,
            file_format,
            // the tick lane's; the memo is asked on the bar lane alone
            mark: _,
            feed_status: _,
            options: _,
            kind: _,
            // read by the data plan and the engine, never by the loads
            warmup: _,
            explain: _,
            require_coverage: _,
            max_gap: _,
            on_gap: _,
            universe: _,
        } = &profile.data;
        BarKey {
            venue: venue.clone(),
            symbols: symbols.clone(),
            market: market.clone(),
            series: series.clone(),
            reference: reference.clone(),
            interval: interval.clone(),
            from: from.clone(),
            to: to.clone(),
            detail_interval: detail_interval.clone(),
            source: source.clone(),
            file: file.clone(),
            file_format: file_format.clone(),
            attach_funding: profile.run.attach_funding,
            splits: profile.kept.splits.clone(),
            base_dir: profile.base_dir.clone(),
        }
    }
}

/// What a point's bar loads answered: each series as the engine holds it (tagged), the funding schedule, the detail
/// tape and the report lines the coarse load made.
pub(crate) struct LoadedBars {
    pub(crate) series: Vec<(String, vike_marketdata::BarSeriesShared)>,
    pub(crate) funding: FundingSchedule,
    pub(crate) detail: Vec<(String, Vec<Bar>)>,
    data_warnings: Vec<vike_analytics::record::DataWarning>,
}

impl LoadedBars {
    /// Put the load's report lines in `data_warnings` as the load itself puts them: a split's line once per run
    /// (`super::load_series_bars`, against every line already there: an input of the same series may have said it),
    /// every other line as it came.
    pub(crate) fn report_into(&self, data_warnings: &mut Vec<vike_analytics::record::DataWarning>) {
        for line in &self.data_warnings {
            if !line.words.starts_with(SPLIT_ADJUSTED) || !data_warnings.contains(line) {
                data_warnings.push(line.clone());
            }
        }
    }
}

/// One slot a key's bars are loaded into: locked while they load, so the points that need them wait.
type BarSlot = Arc<Mutex<Option<Arc<LoadedBars>>>>;

/// A search's loaded bars by [`BarKey`] (the module doc).
#[derive(Default)]
pub(crate) struct BarTapes {
    loaded: Mutex<Vec<(BarKey, BarSlot)>>,
}

impl BarTapes {
    /// `profile`'s bars over `store`, each tagged with its symbol: the ones an earlier point loaded, else loaded here
    /// and kept for the next. A failed load keeps nothing.
    pub(crate) fn bars(
        &self,
        profile: &ProfileBacktest,
        store: &Arc<dyn HistoryStore + Send + Sync>,
    ) -> Result<Arc<LoadedBars>, HarnessError> {
        let key = BarKey::of(profile);
        let slot = {
            let mut loaded = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
            match loaded.iter().find(|(k, _)| *k == key) {
                Some((_, slot)) => Arc::clone(slot),
                None => {
                    let slot = BarSlot::default();
                    loaded.push((key, Arc::clone(&slot)));
                    slot
                }
            }
        };
        // Held across the load: a second point of this key waits here, then shares. ⚠ So the load must not enter
        // the search's rayon pool (nothing it calls does), or a waiting worker could steal a point that locks it again.
        let mut held = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bars) = held.as_ref() {
            return Ok(Arc::clone(bars));
        }
        let bars = Arc::new(load(profile, store)?);
        *held = Some(Arc::clone(&bars));
        Ok(bars)
    }

    /// How many keys this search loaded and holds.
    #[cfg(test)]
    pub(crate) fn loaded(&self) -> usize {
        let loaded = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        loaded.iter().filter(|(_, slot)| slot.lock().is_ok_and(|b| b.is_some())).count()
    }
}

/// The run's own two loads, in its order, and each series tagged before any point holds a view of it (as a walk's
/// pre-flight tags its series): a shared view already tagged is run as it is (`BarSeriesShared::tagged`), so no point
/// copies a bar.
fn load(
    profile: &ProfileBacktest,
    store: &Arc<dyn HistoryStore + Send + Sync>,
) -> Result<LoadedBars, HarnessError> {
    let mut data_warnings = Vec::new();
    let (series, funding, closes) =
        super::load_profile_bars(profile, store, None, &mut data_warnings)?;
    let detail = super::load_profile_detail_bars(profile, store)?;
    let series = super::held_series(series, closes)
        .into_iter()
        .map(|(slot, bars)| {
            let tagged = bars.tagged(&slot);
            (slot, tagged)
        })
        .collect();
    Ok(LoadedBars { series, funding, detail, data_warnings })
}

#[path = "bar_tapes_tests.rs"]
#[cfg(test)]
mod bar_tapes_tests;
