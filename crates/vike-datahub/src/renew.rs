//! **The KEEP-FRESH scheduler** — the datahub renews its own stored history once a day (the owner's ruling of
//! 2026-12-15): at `config.datahub_renew_at_utc` it walks the `config.datahub_renew` list one series after another,
//! through the SAME verbs a client's `vike-trader data history fetch` and `data history import dukascopy-bi5 … --fetch`
//! reach, never a second implementation (the rows' grammar is `vike_config::datahub_renew`'s):
//!
//! - a `fetch:` entry is one `Backfill` per series over the last `config.datahub_renew_days` days
//!   (`crate::server::backfill_unattended`: the verb's refusals, its registry and its read-back). The ingest skips what
//!   the series holds (the klines ingest drops every stored bar, the day-grid ingest every spent day, the funding
//!   ingest every held hour), so a repeat writes only what is new;
//! - an `import:` entry is, per Dukascopy instrument, the archive download over the same days
//!   ([`crate::import::fetch_archive_verb`], downloading) and then the import ([`crate::import::import_archive_verb`]),
//!   deriving EVERY bar interval the store already keeps of the instrument. One import request derives at most
//!   `IMPORT_MAX_BAR_INTERVALS` (the verb's bound on one synchronous request's resample work), so the intervals go in
//!   passes of that many, the finest first (`import_specs`): the first pass stores the days' ticks, each later one
//!   finds those days held and only derives its intervals from the stored ticks, decoding no file. The days END at the
//!   newest one past the format's publication margin ([`import_days`]: Dukascopy's two days), never at today: a younger
//!   day is refused `TooRecent`, so a window ending today asked only days no run could ever import;
//! - the `vikedata:hyperliquid` entry is data.vike.io's (a data PROVIDER, never a venue) — the SAME scheduled run
//!   `vike-backend vikedata --schedule` makes, in-process ([`VikedataPass`], `crate::backfill::vikedata_pass`): no
//!   verb serves its rows, so the one implementation is its collector's own. It fetches exactly what the four
//!   `config.vikedata_hl_*` rows name (the cohort ladders over each of the last `config.datahub_renew_days` complete
//!   UTC days, the bars, the settled funding and the hourly open interest over their span; funding only for the symbols
//!   `config.vikedata_hl_funding` lists), each fetch counted as one series. It has no deadline and no registry entry
//!   (`data history running` does not list it); each fetch writes only what its series lacks or its day's key has
//!   not spent;
//! - the `coinbase:USDT-USD:1d` entry is Coinbase's (a data PROVIDER, never a venue): one `Backfill` of the datahub's
//!   `coinbase` vendor row over the same days as a `fetch:` entry (`crate::server::backfill_unattended`, the verb
//!   `data history fetch coinbase:USDT-USD:1d` reaches), the USDT→USD rate's daily candles into the rate's lane; the
//!   row writes only the ended days the lane lacks.
//!
//! # What a `*` matches
//!
//! The store's own listing (`HistoryStore::list_series`), read at EACH run, so a series fetched by hand today is renewed
//! from tomorrow on. A `fetch:` wildcard is every `kind=bar` series of the venue at the interval (an interval `*`: at
//! every step the backfill takes) with no `source=`, `market=` or `group=` — never `funding` (`vike_config::datahub_renew`
//! refuses one beside a `*`, and an interval `*` skips it) and never another kind; an `import:` wildcard is every
//! Dukascopy instrument with such a sourceless series. A stored name goes back to its
//! instrument through the kept list (`vike_catalog::kept_row_of_store_name`): the backfill is asked by the row's user
//! name, the archive by its `.bi5` dataset (`vike_catalog::bi5_dataset_name`: `AAPL.CFD` is `AAPLUSUSD`). A `fetch:`
//! wildcard skips a stored series whose venue's kept list has no row of it (the venue delisted it, so no fetch could
//! answer): the run names those in one `info` line instead of failing each one every night, and keeps their history.
//!
//! # Bars built from finer bars
//!
//! After an instrument's import, its days that still lack an interval the store keeps and hold settled `1m` bars (bars
//! that came with no ticks behind them, which no import builds from) get it from those bars
//! ([`crate::import::ImportLane::bars_from_1m`], the code `vike-datahub store bars-from-finer` runs). After each
//! `fetch:` series, the same build runs over the fetch's window where that fetch tops up the finer series an interval
//! the store keeps is built from: OANDA's `5s`, whose `1m` to `1d` the store holds only as built bars
//! ([`crate::backfill::BackfillTable::bars_from_finer`]). So the row's `fetch:oanda:*:5s` keeps them current, and an
//! OANDA entry must stay at `5s`: an interval `*` would fetch the venue's own candles into the built series. A build
//! that fails is warned on its own line; the series counts as its import or fetch does.
//!
//! # One run
//!
//! Sequential, a pause of `config.datahub_renew_pause_ms` after every request, each series bounded by
//! [`SERIES_DEADLINE`], which is asked at a chunk, file or day boundary (a one-batch lane runs to its end). A series that
//! fails is logged at `warn` and the run goes on; the run ends in ONE `info` line. Nothing of a run is on the wire:
//! while one runs, `vike-trader data history running` lists its fetch (no peer) and `data history cancel` stops it.
//!
//! # What it reads
//!
//! No setting (the composition root hands it a [`RenewPlan`]: `datahub_cli/lanes.rs`'s `start_renew`) and no key: a
//! credentialed backfill's key is the gatewayhub's, the archive's AWS key pair is the download's own per-request
//! read, and data.vike.io's `VIKE_API_KEY` is its pass's, read at each run. A restart abandons a run between two
//! stored chunks, as a client that goes away does; the next run asks again.

use std::sync::Arc;
use std::time::{Duration, Instant};

use vike_config::datahub_renew::{
    DATAHUB_RENEW_COINBASE, DATAHUB_RENEW_COINBASE_SERIES, DATAHUB_RENEW_IMPORT_FORMAT,
    DATAHUB_RENEW_VIKEDATA, DEFAULT_DATAHUB_RENEW_DAYS, DEFAULT_DATAHUB_RENEW_PAUSE_MS,
    DatahubRenewEntry, DatahubRenewSymbols, parse_datahub_renew, parse_datahub_renew_at_utc,
};
use vike_data::{HistoryStore, SeriesId};
use vike_datahub_client::archive::{
    ArchiveDayResultWire, IMPORT_MAX_BAR_INTERVALS, ImportSpec, validate_import_bars,
};
use vike_datahub_client::archive_fetch::{FETCH_DEFAULT_CONCURRENCY, FetchSpec};
use vike_datahub_client::proto::Response;
use vike_marketdata::interval::{BarInterval, canonical_bar_step_ms};
use vike_model::{MS_PER_DAY, StoreKindId, Venue};

use crate::backfill::BackfillTable;
use crate::import::ImportLane;

/// How long one series may take before its request is told to stop at its next boundary: a few days of the finest
/// step a lane serves (OANDA's `5s`, a day a chunk) take a minute or two.
pub const SERIES_DEADLINE: Duration = Duration::from_secs(15 * 60);

/// The longest the scheduler sleeps before it reads the clock again, so a clock step moves a run by at most this.
const WAKE: Duration = Duration::from_secs(60);

/// Why a list arms nothing: it names no time to run at.
const NO_TIME: &str = "config.datahub_renew lists what to renew, but config.datahub_renew_at_utc names no time: set \
                       it (`vike-trader config set config.datahub_renew_at_utc 02:40`) and restart";

/// A time row the loader would have refused: the store changed under the boot.
const NOT_A_TIME: &str = "config.datahub_renew_at_utc is not HH:MM";

/// Why a run cannot backfill: the build mounts no collector table.
const NO_COLLECTOR_TABLE: &str = "this build mounts no collector table (`backfill-serve`)";

/// Why a run cannot import: the daemon mounts no archive import lane.
const NO_IMPORT_LANE: &str = "this daemon mounts no archive import lane";

/// Why a run cannot reach data.vike.io: the build mounts no collector table, so no pass either.
const NO_VIKEDATA_PASS: &str = "this build runs no data.vike.io pass (`backfill-serve`)";

/// **data.vike.io's pass** (the `vikedata:hyperliquid` entry; `crate::backfill::vikedata_pass` builds the real one):
/// asked with the run's clock (epoch ms) and its day count, it fetches what the `config.vikedata_hl_*` rows name, and
/// hands `report` each fetch's name and outcome (rows written, or why not) as it ends. `Err` is why it fetched nothing
/// at all (a row it cannot honour, no key).
pub type VikedataPass = Box<
    dyn Fn(i64, u32, &mut dyn FnMut(String, Result<u64, String>)) -> Result<(), String>
        + Send
        + Sync,
>;

/// What the four `config.datahub_renew*` rows say, typed: the scheduler's whole input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenewPlan {
    /// What to renew, in the order written.
    pub entries: Vec<DatahubRenewEntry>,
    /// The minute of the UTC day a run starts at.
    pub at_minute: u32,
    /// How many days each run re-asks.
    pub days: u32,
    /// The pause after every request.
    pub pause: Duration,
}

impl RenewPlan {
    /// The plan of the four rows as booted: `Ok(None)` when the list is absent or empty (every install's default:
    /// nothing is renewed), `Err` when the list names entries and no time does. The loader refused every row these
    /// parsers refuse, so their own `Err` fires on no stored row.
    pub fn from_rows(
        list: Option<&str>,
        at_utc: Option<&str>,
        days: Option<u32>,
        pause_ms: Option<u32>,
    ) -> Result<Option<Self>, String> {
        let entries =
            parse_datahub_renew(list.unwrap_or_default()).map_err(|refusal| refusal.to_string())?;
        if entries.is_empty() {
            return Ok(None);
        }
        let Some(at_utc) = at_utc else { return Err(NO_TIME.to_string()) };
        let at_minute = parse_datahub_renew_at_utc(at_utc).ok_or_else(|| NOT_A_TIME.to_string())?;
        Ok(Some(Self {
            entries,
            at_minute,
            days: days.unwrap_or(DEFAULT_DATAHUB_RENEW_DAYS),
            pause: Duration::from_millis(u64::from(
                pause_ms.unwrap_or(DEFAULT_DATAHUB_RENEW_PAUSE_MS),
            )),
        }))
    }

    /// The plan in one sentence, for the startup line.
    pub fn describe(&self) -> String {
        format!(
            "{} entries, daily at {:02}:{:02} UTC, the last {} days, {} ms between requests",
            self.entries.len(),
            self.at_minute / 60,
            self.at_minute % 60,
            self.days,
            self.pause.as_millis()
        )
    }
}

/// The epoch-ms of the first `at_minute` of a UTC day strictly after `now_ms`.
pub fn next_run_after(now_ms: i64, at_minute: u32) -> i64 {
    let at = now_ms.div_euclid(MS_PER_DAY) * MS_PER_DAY + i64::from(at_minute) * 60_000;
    if at > now_ms { at } else { at + MS_PER_DAY }
}

/// **The UTC days an `import:` run asks, `(first, last)` inclusive**, each the epoch-ms of its midnight: the `days` days
/// ending at the newest one SETTLED at `now_ms` under a publication margin of `margin_ms` (the import's rule,
/// `vike_backfill::archive_import`'s `settled_at`: a day's last millisecond more than `margin_ms` old). How often: once
/// per run.
#[must_use]
pub fn import_days(now_ms: i64, margin_ms: i64, days: u32) -> (i64, i64) {
    let last = (now_ms - margin_ms - MS_PER_DAY).div_euclid(MS_PER_DAY) * MS_PER_DAY;
    (last - i64::from(days.saturating_sub(1)) * MS_PER_DAY, last)
}

/// One venue series a run backfills, by the name the backfill is asked by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenewFetch {
    pub venue: Venue,
    pub symbol: String,
    pub interval: BarInterval,
}

/// One Dukascopy instrument a run downloads and imports: its stored name, and the bar intervals the store keeps of it
/// that an import can derive (each divides a UTC day; every one, the finest first: `import_specs` splits them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenewImport {
    pub stored: String,
    pub bars: Vec<String>,
}

/// A venue's own bar series as a backfill writes it: `kind=bar`, no `source=`, `market=` or `group=`.
fn plain_bar_series(id: &SeriesId, venue: Venue) -> bool {
    id.kind == StoreKindId::Bar && plain_series(id, venue)
}

/// A venue's own series of any kind, by instrument: no `source=`, `market=` or `group=`.
fn plain_series(id: &SeriesId, venue: Venue) -> bool {
    id.venue.word() == venue.word()
        && id.source.is_none()
        && id.market.is_none()
        && id.group.is_none()
        && !id.symbol.is_empty()
}

/// **The `fetch:` entries resolved against `listed`**, once each, in the order written. `request_name` turns a stored
/// name back into the name the backfill is asked by (the kept row's user name, in production). A named symbol at a
/// named interval is asked as written; a `*` of either is the venue's stored bar series it matches, and an interval
/// `*` never matches `funding` or a step the backfill refuses.
///
/// `request_name` answers `None` for a stored name whose venue's kept list has no row (the venue delisted it: the CI box's
/// five binance perps SETTLING since 2026-12-17). Nothing can be fetched for it, so it is not asked; the second list
/// names each such `venue:stored` once, for the run's one line. The stored history stays.
pub fn fetch_targets(
    entries: &[DatahubRenewEntry],
    listed: &[SeriesId],
    request_name: &dyn Fn(Venue, &str) -> Option<String>,
) -> (Vec<RenewFetch>, Vec<String>) {
    let mut out: Vec<RenewFetch> = Vec::new();
    let mut unlisted: Vec<String> = Vec::new();
    for entry in entries {
        let DatahubRenewEntry::Fetch { venue, symbols, interval } = entry else { continue };
        let found: Vec<(String, BarInterval)> = match (symbols, interval) {
            (DatahubRenewSymbols::One(name), Some(interval)) => vec![(name.clone(), *interval)],
            _ => listed
                .iter()
                .filter(|id| plain_bar_series(id, *venue))
                .filter_map(|id| {
                    let stored = id.interval?;
                    let wanted = match interval {
                        Some(interval) => stored == *interval,
                        None => {
                            stored != BarInterval::Funding
                                && canonical_bar_step_ms(stored.word().as_str()).is_some()
                        }
                    };
                    if !wanted {
                        return None;
                    }
                    let Some(symbol) = request_name(*venue, &id.symbol) else {
                        let gone = format!("{}:{}", venue.word(), id.symbol);
                        if !unlisted.contains(&gone) {
                            unlisted.push(gone);
                        }
                        return None;
                    };
                    let named = match symbols {
                        DatahubRenewSymbols::One(name) => symbol == *name,
                        DatahubRenewSymbols::Every => true,
                    };
                    named.then_some((symbol, stored))
                })
                .collect(),
        };
        for (symbol, interval) in found {
            let target = RenewFetch { venue: *venue, symbol, interval };
            if !out.contains(&target) {
                out.push(target);
            }
        }
    }
    (out, unlisted)
}

/// **The `import:` entries resolved against `listed`**: each Dukascopy instrument once, with the bar intervals the store
/// keeps of it.
pub fn import_targets(entries: &[DatahubRenewEntry], listed: &[SeriesId]) -> Vec<RenewImport> {
    let mut names: Vec<String> = Vec::new();
    for entry in entries {
        let DatahubRenewEntry::Import { symbols } = entry else { continue };
        let found: Vec<&str> = match symbols {
            DatahubRenewSymbols::One(name) => vec![name.as_str()],
            DatahubRenewSymbols::Every => listed
                .iter()
                .filter(|id| plain_series(id, Venue::Dukascopy))
                .map(|id| id.symbol.as_str())
                .collect(),
        };
        for name in found {
            if !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
    }
    names
        .into_iter()
        .map(|stored| {
            let mut steps: Vec<(i64, String)> = listed
                .iter()
                .filter(|id| plain_bar_series(id, Venue::Dukascopy) && id.symbol == stored)
                .filter_map(|id| {
                    let interval = id.interval?;
                    let word = interval.word().as_str().to_string();
                    validate_import_bars(std::slice::from_ref(&word)).ok()?;
                    Some((interval.step_ms()?, word))
                })
                .collect();
            steps.sort();
            steps.dedup();
            RenewImport { stored, bars: steps.into_iter().map(|(_, w)| w).collect() }
        })
        .collect()
}

/// **The import requests that renew `target` over the inclusive `days`**, in order: its bar intervals in passes of at
/// most `IMPORT_MAX_BAR_INTERVALS`, the finest first. The first stores the days' ticks; each later one finds those days
/// held, so the verb decodes no file and derives its intervals from the stored ticks (the same read-back a longer pass
/// would make). An instrument with no bar series is one request, its ticks alone.
fn import_specs(
    target: &RenewImport,
    dataset: &str,
    (from_day, to_day): (i64, i64),
) -> Vec<ImportSpec> {
    let passes: Vec<&[String]> = if target.bars.is_empty() {
        vec![&[]]
    } else {
        target.bars.chunks(IMPORT_MAX_BAR_INTERVALS).collect()
    };
    passes
        .into_iter()
        .map(|bars| ImportSpec {
            format: DATAHUB_RENEW_IMPORT_FORMAT.to_string(),
            dataset: dataset.to_string(),
            from_day: Some(from_day),
            to_day: Some(to_day),
            bars: bars.to_vec(),
            dry_run: false,
            verify: false,
            replace_holed: false,
            target: None,
        })
        .collect()
}

/// The name the backfill is asked by for a series the store keeps as `stored`: the user name of the venue's kept row
/// of that store name, or the stored name itself where the venue keeps no list or its row has no user name (a store
/// name is the user name but for a builder-dex `:`, `vike_paths::store_path::store_name_of_user_name`). `None` where
/// the venue keeps a list and it has no row of `stored`: the venue no longer lists the instrument. An unnamed row is
/// still asked, so a name a bug loses stays a refusal on the run's warning lines.
#[must_use]
pub fn kept_request_name(venue: Venue, stored: &str) -> Option<String> {
    let Some(rows) = vike_catalog::kept_list(venue.word()) else {
        return Some(stored.to_string());
    };
    let row = vike_catalog::kept_row_of_store_name(&rows, venue.word(), stored).ok()?;
    Some(vike_catalog::user_name_of_row(row).unwrap_or_else(|_| stored.to_string()))
}

/// The `.bi5` dataset (the vendor's folder) of the Dukascopy instrument the store keeps as `stored`, through its kept
/// row; `Err` names why there is none.
fn bi5_dataset(stored: &str) -> Result<String, String> {
    let venue = Venue::Dukascopy.word();
    let rows = vike_catalog::kept_list(venue).unwrap_or_default();
    let row = vike_catalog::kept_row_of_store_name(&rows, venue, stored)?;
    Ok(vike_catalog::bi5_dataset_name(&row.raw_symbol))
}

/// A verb's answer that is not its success, as the warning line says it.
fn failure_text(response: Response) -> String {
    match response {
        Response::Error(text) => text,
        Response::Refused(refusal) => refusal.to_string(),
        _ => "the verb answered with something other than its reply".to_string(),
    }
}

/// What one run did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RenewTally {
    /// Series asked.
    pub series: usize,
    /// Series that failed.
    pub failed: usize,
    /// Rows written: bars of a backfill, ticks of an import and the bars built from its `1m` bars, rows of a
    /// data.vike.io fetch.
    pub rows: u64,
}

/// The scheduler: its plan, and the handles the verbs it runs take — the SAME store, collector table and import lane
/// the server serves, and data.vike.io's pass over that store.
pub struct Renewer {
    pub plan: RenewPlan,
    pub store: Arc<dyn HistoryStore + Send + Sync>,
    pub backfill: Option<Arc<BackfillTable>>,
    pub import: Option<Arc<ImportLane>>,
    pub vikedata: Option<VikedataPass>,
    /// A stored name back to the name a `fetch:` is asked by, `None` for an instrument its venue no longer lists:
    /// [`kept_request_name`] in production. A field, because the kept lists are the process's (a test's held rows
    /// would reach every other test's run).
    pub request_name: fn(Venue, &str) -> Option<String>,
}

impl Renewer {
    /// **One run**, as of `now_ms`: every target once, in order, a pause after each, and the summary line.
    pub fn run_once(&self, now_ms: i64) -> RenewTally {
        let started = Instant::now();
        let mut tally = RenewTally::default();
        let listed = match self.store.list_series() {
            Ok(listed) => listed,
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "vike-datahub renew: the store's series list did not read, so this run renews nothing"
                );
                return RenewTally { failed: 1, ..tally };
            }
        };
        let window = (now_ms - i64::from(self.plan.days) * MS_PER_DAY, now_ms);
        let (fetches, unlisted) = fetch_targets(&self.plan.entries, &listed, &self.request_name);
        if !unlisted.is_empty() {
            tracing::info!(
                count = unlisted.len(),
                "vike-datahub renew: not renewed, the venue's kept list no longer has the instrument (its stored \
                 history stays): {}",
                unlisted.join(", ")
            );
        }
        for target in fetches {
            let interval = target.interval.word();
            let series = (target.venue.word(), target.symbol.as_str(), interval.as_str());
            let outcome = self.fetch(series, window);
            let built = self.bars_from_finer(series, window);
            let outcome = outcome.map(|rows| rows + built);
            tally.count(&outcome, || {
                format!("{}:{}:{}", target.venue.word(), target.symbol, interval.as_str())
            });
            std::thread::sleep(self.plan.pause);
        }
        if self.plan.entries.contains(&DatahubRenewEntry::Coinbase) {
            let outcome = self.fetch(DATAHUB_RENEW_COINBASE_SERIES, window);
            tally.count(&outcome, || DATAHUB_RENEW_COINBASE.into());
            std::thread::sleep(self.plan.pause);
        }
        let margin = self
            .import
            .as_deref()
            .map_or(0, |lane| lane.publication_margin_ms(DATAHUB_RENEW_IMPORT_FORMAT));
        let days = import_days(now_ms, margin, self.plan.days);
        for target in import_targets(&self.plan.entries, &listed) {
            let outcome = self.import(&target, days);
            let bars = self.bars_from_1m(&target, days);
            let outcome = outcome.map(|ticks| ticks + bars);
            tally.count(&outcome, || format!("{DATAHUB_RENEW_IMPORT_FORMAT}:{}", target.stored));
            std::thread::sleep(self.plan.pause);
        }
        if self.plan.entries.contains(&DatahubRenewEntry::Vikedata) {
            self.run_vikedata(now_ms, &mut tally);
        }
        tracing::info!(
            series = tally.series,
            failed = tally.failed,
            rows = tally.rows,
            secs = started.elapsed().as_secs(),
            "vike-datahub renew: the daily run finished — {} series asked, {} failed, {} rows written",
            tally.series,
            tally.failed,
            tally.rows
        );
        tally
    }

    /// One Dukascopy instrument's bars built from its stored `1m` bars over `days`, where the store lacks them, after
    /// its import: the bars written. With no import lane or no dataset it builds none (its import already said why); a
    /// build that fails is warned on its own line and leaves the import's outcome as it was.
    fn bars_from_1m(&self, target: &RenewImport, days: (i64, i64)) -> u64 {
        let (Some(lane), Ok(dataset)) = (self.import.as_deref(), bi5_dataset(&target.stored))
        else {
            return 0;
        };
        lane.bars_from_1m(DATAHUB_RENEW_IMPORT_FORMAT, &dataset, days).unwrap_or_else(|why| {
            tracing::warn!(
                series = %target.stored,
                "vike-datahub renew: building bars from the stored 1m bars failed: {why}"
            );
            0
        })
    }

    /// The coarser bars built over a `fetch:` series' `window` from the bars it just topped up, where they are built so
    /// (OANDA's `5s`: `crate::backfill::BackfillTable::bars_from_finer`): the bars written. With no collector table it
    /// builds none (the fetch already said why); a build that fails is warned on its own line and leaves the fetch's
    /// outcome as it was.
    fn bars_from_finer(
        &self,
        (venue, symbol, interval): (&str, &str, &str),
        window: (i64, i64),
    ) -> u64 {
        let Some(table) = self.backfill.as_deref() else { return 0 };
        let stored = vike_paths::store_path::store_name_of_user_name(symbol);
        table.bars_from_finer(venue, &stored, interval, window).unwrap_or_else(|why| {
            tracing::warn!(
                series = %format!("{venue}:{symbol}:{interval}"),
                "vike-datahub renew: building bars from the fetched bars failed: {why}"
            );
            0
        })
    }

    /// One series through the backfill verb, `(venue or vendor, symbol, interval)`: a `fetch:` series, or the Coinbase
    /// entry's vendor row.
    fn fetch(&self, series: (&str, &str, &str), window: (i64, i64)) -> Result<u64, String> {
        let Some(table) = self.backfill.as_deref() else {
            return Err(NO_COLLECTOR_TABLE.to_string());
        };
        let deadline = Instant::now() + SERIES_DEADLINE;
        match crate::server::backfill_unattended(series, window, table, &self.store, deadline) {
            Response::BackfillDone(done) => Ok(done.rows_written),
            other => Err(past_deadline(failure_text(other), deadline)),
        }
    }

    /// The `vikedata:hyperliquid` entry: data.vike.io's pass over the last `days` days, each fetch counted as one
    /// series and followed by the pause.
    fn run_vikedata(&self, now_ms: i64, tally: &mut RenewTally) {
        let Some(pass) = self.vikedata.as_deref() else {
            tally.count(&Err(NO_VIKEDATA_PASS.to_string()), || DATAHUB_RENEW_VIKEDATA.into());
            return;
        };
        let mut report = |name: String, outcome: Result<u64, String>| {
            tally.count(&outcome, || name.clone());
            std::thread::sleep(self.plan.pause);
        };
        if let Err(why) = pass(now_ms, self.plan.days, &mut report) {
            tally.count(&Err(why), || DATAHUB_RENEW_VIKEDATA.into());
        }
    }

    /// One Dukascopy instrument: the archive download of `days`' missing files, then their import, one request per pass
    /// of [`import_specs`].
    fn import(&self, target: &RenewImport, (from_day, to_day): (i64, i64)) -> Result<u64, String> {
        let Some(lane) = self.import.as_deref() else {
            return Err(NO_IMPORT_LANE.to_string());
        };
        let dataset = bi5_dataset(&target.stored)?;
        let deadline = Instant::now() + SERIES_DEADLINE;
        let should_stop = || Instant::now() >= deadline;
        let fetch = FetchSpec {
            format: DATAHUB_RENEW_IMPORT_FORMAT.to_string(),
            dataset: dataset.clone(),
            from_day,
            to_day,
            go: true,
            concurrency: FETCH_DEFAULT_CONCURRENCY,
        };
        let not_downloaded =
            match crate::import::fetch_archive_verb(&fetch, Some(lane), &should_stop) {
                Response::ArchiveFetched(done) => done.fetched.map_or(0, |got| got.failed.len()),
                other => return Err(past_deadline(failure_text(other), deadline)),
            };
        let mut ticks = 0;
        for spec in import_specs(target, &dataset, (from_day, to_day)) {
            ticks += match crate::import::import_archive_verb(&spec, Some(lane), &should_stop) {
                Response::ArchiveImported(done) => done.outcome.map_or(0, |outcome| {
                    outcome
                        .days
                        .iter()
                        .map(|day| match day.result {
                            ArchiveDayResultWire::Imported { ticks, .. } => ticks,
                            _ => 0,
                        })
                        .sum()
                }),
                other => return Err(past_deadline(failure_text(other), deadline)),
            };
        }
        match not_downloaded {
            0 => Ok(ticks),
            missing => Err(partly_downloaded(missing, ticks)),
        }
    }
}

/// What a run says of an instrument whose download left files out; the days that did arrive were imported.
fn partly_downloaded(missing: usize, ticks: u64) -> String {
    format!(
        "{missing} file(s) could not be downloaded (the next run asks again); {ticks} ticks were imported"
    )
}

/// `why`, with the deadline named when the series ran past it (its request was told to stop).
fn past_deadline(why: String, deadline: Instant) -> String {
    if Instant::now() >= deadline {
        format!("{why} (stopped at its {} s deadline)", SERIES_DEADLINE.as_secs())
    } else {
        why
    }
}

impl RenewTally {
    /// Count one series' outcome, warning with its name when it failed.
    fn count(&mut self, outcome: &Result<u64, String>, name: impl Fn() -> String) {
        self.series += 1;
        match outcome {
            Ok(rows) => self.rows += rows,
            Err(why) => {
                self.failed += 1;
                tracing::warn!(series = %name(), "vike-datahub renew: {why}");
            }
        }
    }
}

/// **Start the scheduler's thread**: it sleeps to the plan's next minute, runs, and sleeps again, for the life of the
/// process (the first run is the first such minute AFTER the start: a restart after it waits for the next day).
pub fn start(renewer: Renewer) -> std::io::Result<()> {
    std::thread::Builder::new().name("dh-renew".into()).spawn(move || {
        let mut next = next_run_after(vike_model::now_ms(), renewer.plan.at_minute);
        loop {
            let now = vike_model::now_ms();
            if now >= next {
                renewer.run_once(now);
                next = next_run_after(vike_model::now_ms(), renewer.plan.at_minute);
            } else {
                let wait = Duration::from_millis(u64::try_from(next - now).unwrap_or(0));
                std::thread::sleep(wait.min(WAKE));
            }
        }
    })?;
    Ok(())
}

#[path = "renew_tests.rs"]
#[cfg(test)]
mod renew_tests;
