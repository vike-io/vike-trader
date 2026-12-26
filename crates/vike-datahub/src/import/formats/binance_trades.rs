//! **Binance's daily single-fill trades zips (`binance-trades`).** The grammar, the zip reader, the day
//! key and the one-owner rule are `crates/vike-backfill/src/venues/binance_archive.rs`'s; this file maps
//! them onto the lane's seam and the wire. The operator's page is `docs/ops/binance-archive-import.md`.
//!
//! - **Single fills, never aggregated trades** (the owner's ruling of 2026-12-02: one tick is one single
//!   fill, the same in the backtest and live). The `binance-aggtrades` format it replaced is gone from
//!   the registry; the days it stored keep their keys, and this format refuses each of them as
//!   `Overlapped`, so no stored day is ever rewritten.
//! - **A dataset is the store's name of the perpetual** (`SOLUSDT.P`), the one grammar of both
//!   Binance formats (`vike_backfill::venues::binance_archive::archive_dataset`; BIN-2): the rows land
//!   under `venue=binance`, `symbol=SOLUSDT.P`, and the vendor's symbol (`SOLUSDT`, what its files are
//!   named by) is the dataset without the suffix. A bare `SOLUSDT` is the spot pair, whose trades
//!   this format does not read, so it is refused.
//! - **No bars**: a request naming `--bars` is refused before any directory is touched. Bars built from
//!   single fills are Binance's own candles, which `binance-klines` imports;
//!   `crates/vike-backfill/src/venues/binance_archive.rs`'s module doc carries the measurement.
//! - **Daily zips only.** The lane is built on one file per UTC day. A monthly zip's name is not the
//!   grammar's, so it counts as an other object and is never read, and the plan's admission line says
//!   so.
//! - **What a verify reports.** A day whose ids or times do not run on is stored as published,
//!   because a gap is a fact about the vendor's file, and no remedy would ever free such a day if it
//!   were refused. A day holding exact repeats of its rows has them dropped and counted. So `verify`
//!   answers either day `ArchiveDayResultWire::Verified` with the sentence in its `report` (`DecodedDay::report`),
//!   and an import stores the day, logs the same sentence and answers it in `ArchiveDayResultWire::Imported`'s
//!   `report`. ⚠ A skipped trade id alone goes to the log
//!   and no further: `crates/vike-backfill/src/venues/binance_archive/decode.rs`'s `is_broken` says why.
//!   A repeated id whose row differs refuses the day (`ContradictoryRepeat`), in a verify and an import.
//! - **Its own sentence for an empty file** (`EMPTY_FILE`), never Dukascopy's.

use std::sync::{Arc, Mutex, PoisonError};

use vike_backfill::archive_import::{ArchiveImport, ArchiveLane};
use vike_backfill::venues::binance_archive::decode::{
    AggEdge, AggLimits, DayContinuity, DecodedDay, LOCAL_HEADER_BYTES, TradeDataset,
    decode_daily_zip,
};
use vike_backfill::venues::binance_archive::{
    BinanceArchiveLane, NO_BARS, VENUE, archive_dataset, daily_member_name, daily_zip_day,
    trade_series_facts,
};
use vike_data::SeriesCoverage;
use vike_data::archive_day::{ArchiveDayRefusal, BINANCE_TRADES_FORMAT};
use vike_datahub_client::archive::{ArchiveDayClassWire, ArchiveDayResultWire, ImportSpec};
use vike_model::MS_PER_DAY;
use vike_store::HistoryStoreDataFusion;
use vike_venues::PERP_SUFFIX;

use super::binance_klines::read_zip_header;
use super::{ImportStep, empty_payload, wire_result};
use crate::import::{ArchiveFormat, ArchiveFormatLayoutFile, ImportSession};

/// What an `EmptyPayload` refusal says of a zip with no row. Nothing here knows why Binance would
/// publish one, so it says what was found and what to do.
const EMPTY_FILE: &str = "the file holds no row. Nothing was stored and no commit key was spent, \
                          so the day stays free: download the file again and check it with its \
                          .CHECKSUM.";

/// The vendor's symbol of a perpetual's dataset (`SOLUSDT.P` → `SOLUSDT`), or the refusal: this
/// format reads the vendor's `data/futures/um/` files only, and a bare name is the spot pair.
fn perpetual_of(dataset: &str) -> Result<&str, String> {
    match archive_dataset(dataset) {
        Some((vendor, true)) => Ok(vendor),
        Some((vendor, false)) => Err(format!(
            "`{dataset}` is the spot pair, and this format reads a USDⓈ-M perpetual's trades, \
             named as the store names it: {vendor}{PERP_SUFFIX}, from the folder \
             binance-trades/{vendor}{PERP_SUFFIX}/. A folder named {vendor} is renamed to \
             {vendor}{PERP_SUFFIX}; the days it already stored stay held."
        )),
        None => Err(format!(
            "this format reads a USDⓈ-M perpetual, named as the store names it: the vendor's \
             symbol with `{PERP_SUFFIX}`, such as SOLUSDT{PERP_SUFFIX}. A dated future's name is \
             not one."
        )),
    }
}

/// The last row of the file read before this one: what the next file's first row must follow.
#[derive(Debug, Clone)]
struct PreviousFile {
    dataset: String,
    day: i64,
    last: AggEdge,
}

/// Binance's daily single-fill trades zips, landing under `venue=binance`.
pub(super) struct BinanceTrades {
    store: Arc<HistoryStoreDataFusion>,
    /// The last file any request read. The client sends one request per calendar month, and this is
    /// what lets the first day of a month be checked against the last day of the month before.
    previous: Mutex<Option<PreviousFile>>,
}

impl BinanceTrades {
    pub(super) fn new(store: Arc<HistoryStoreDataFusion>) -> Self {
        Self { store, previous: Mutex::new(None) }
    }
}

impl ArchiveFormat for BinanceTrades {
    fn id(&self) -> &'static str {
        BINANCE_TRADES_FORMAT
    }

    fn venue(&self) -> &'static str {
        VENUE
    }

    fn admit(&self, dataset: &str) -> Result<String, String> {
        let vendor = perpetual_of(dataset)?;
        Ok(format!(
            "decimal prices as published, no scale to apply · stored as {VENUE} {dataset}, one row \
             per single fill, from the vendor's {vendor} files · no bars: import binance-klines for \
             the exchange's candles · a day the binance-aggtrades import stored keeps its \
             aggregated rows and is refused as overlapped · daily zips only: a monthly \
             {vendor}-trades-YYYY-MM.zip counts as an other object and is never read · a row \
             repeating an earlier row of its file exactly is dropped, and --verify says how many a \
             day held; a repeated id with a different row refuses the day"
        ))
    }

    /// The files sit in the dataset's own folder; a request naming bars is refused here, before any
    /// directory is touched.
    fn request_dir(&self, _dataset: &str, bars: &[String]) -> Result<Option<String>, String> {
        if bars.is_empty() { Ok(None) } else { Err(NO_BARS.to_string()) }
    }

    /// The vendor's daily files sit flat in one folder.
    fn accepts_dir(&self, _rel: &[&str], _now_ms: i64) -> bool {
        false
    }

    fn classify_file(&self, rel: &[&str], _now_ms: i64) -> ArchiveFormatLayoutFile {
        match rel {
            [name] => daily_zip_day(name)
                .map_or(ArchiveFormatLayoutFile::Other, ArchiveFormatLayoutFile::Daily),
            _ => ArchiveFormatLayoutFile::Other,
        }
    }

    fn max_file_bytes(&self) -> u64 {
        AggLimits::DEFAULT.max_file_bytes
    }

    fn header_len(&self) -> usize {
        LOCAL_HEADER_BYTES
    }

    fn read_header(&self, file_len: u64, prefix: &[u8]) -> Result<Option<u64>, ArchiveDayRefusal> {
        read_zip_header(AggLimits::DEFAULT.max_file_bytes, file_len, prefix)
    }

    fn session<'a>(
        &'a self,
        spec: &ImportSpec,
        now_ms: i64,
    ) -> Result<Box<dyn ImportSession + 'a>, String> {
        let symbol = spec.dataset.as_str();
        let vendor = perpetual_of(symbol)?;
        let hist: &'a HistoryStoreDataFusion = &self.store;
        let lane = BinanceArchiveLane::new(symbol);
        let store = if spec.writes() {
            ImportStep::Import(
                ArchiveImport::open(hist, lane, &spec.bars, now_ms).map_err(|e| e.to_string())?,
            )
        } else {
            let (coverage, keys) = trade_series_facts(hist, symbol).map_err(|e| e.to_string())?;
            ImportStep::Plan { owners: lane.owners(&keys), coverage, now_ms, replace: None }
        };
        Ok(Box::new(TradesSession {
            vendor: vendor.to_string(),
            store,
            memo: &self.previous,
            read_in_this_request: false,
        }))
    }
}

struct TradesSession<'h> {
    /// The vendor's symbol (`SOLUSDT`), what the zips' members are named by.
    vendor: String,
    store: ImportStep<'h, BinanceArchiveLane>,
    memo: &'h Mutex<Option<PreviousFile>>,
    read_in_this_request: bool,
}

/// Check `continuity`'s first row against the last file read, then remember this file.
///
/// Inside one request any earlier file counts, so a missing day shows as a gap. Across requests only
/// the day before does: a different window read earlier says nothing about the ids between the two.
fn note_previous_file(
    memo: &Mutex<Option<PreviousFile>>,
    read_in_this_request: &mut bool,
    dataset: &str,
    day: i64,
    continuity: &mut DayContinuity,
) {
    let mut memo = memo.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(previous) = memo.as_ref()
        && previous.dataset == dataset
        && previous.day < day
        && (*read_in_this_request || previous.day + MS_PER_DAY == day)
    {
        continuity.note_previous_file(previous.last);
    }
    if let Some(last) = continuity.last {
        *memo = Some(PreviousFile { dataset: dataset.to_string(), day, last });
        *read_in_this_request = true;
    }
}

impl ImportSession for TradesSession<'_> {
    fn series(&self) -> Option<SeriesCoverage> {
        let coverage = self.store.coverage();
        (coverage.rows > 0).then(|| coverage.clone())
    }

    fn classify(&self, day: i64) -> ArchiveDayClassWire {
        self.store.classify(day)
    }

    fn import_day(
        &mut self,
        day: i64,
        read: &mut dyn FnMut() -> Result<Vec<u8>, ArchiveDayRefusal>,
    ) -> Result<ArchiveDayResultWire, String> {
        let Self { vendor, store, memo, read_in_this_request } = self;
        let ImportStep::Import(import) = store else {
            return Err("a dry run's session cannot import — this is a lane defect".to_string());
        };
        let member = daily_member_name(vendor, day);
        let mut report = None;
        let result = import
            .import_day(day, || {
                let blob = read()?;
                let limits = &AggLimits::DEFAULT;
                let mut decoded =
                    decode_daily_zip(&blob, &member, day, limits, TradeDataset::Trades)?;
                drop(blob);
                let continuity = &mut decoded.continuity;
                note_previous_file(memo, read_in_this_request, vendor, day, continuity);
                log_day(&member, &decoded);
                report = decoded.report();
                Ok(decoded.trades)
            })
            .map_err(|e| e.to_string())?;
        let mut result = wire_result(result, EMPTY_FILE);
        if let ArchiveDayResultWire::Imported { report: slot, .. } = &mut result {
            *slot = report;
        }
        Ok(result)
    }

    /// Decode the day and check it, writing nothing. See the module doc for what a report is.
    fn verify_day(
        &mut self,
        day: i64,
        read: &mut dyn FnMut() -> Result<Vec<u8>, ArchiveDayRefusal>,
    ) -> Result<ArchiveDayResultWire, String> {
        let blob = match read() {
            Ok(blob) => blob,
            Err(refusal) => return Ok(ArchiveDayResultWire::Refused(refusal)),
        };
        let member = daily_member_name(&self.vendor, day);
        let decoding =
            decode_daily_zip(&blob, &member, day, &AggLimits::DEFAULT, TradeDataset::Trades);
        let mut decoded = match decoding {
            Ok(decoded) => decoded,
            Err(refusal) => return Ok(ArchiveDayResultWire::Refused(refusal)),
        };
        drop(blob);
        if decoded.trades.is_empty() {
            return Ok(ArchiveDayResultWire::Refused(empty_payload(EMPTY_FILE)));
        }
        note_previous_file(
            self.memo,
            &mut self.read_in_this_request,
            &self.vendor,
            day,
            &mut decoded.continuity,
        );
        log_day(&member, &decoded);
        Ok(ArchiveDayResultWire::Verified {
            ticks: decoded.trades.len() as u64,
            report: decoded.report(),
        })
    }
}

/// One line in the datahub's log for whatever the decode found: a warning with the verify's sentence
/// when an operator must read it, and otherwise the skipped trade ids a real file normally holds.
fn log_day(member: &str, decoded: &DecodedDay) {
    if let Some(report) = decoded.report() {
        tracing::warn!(%member, "{BINANCE_TRADES_FORMAT}: {report}");
    } else if let Some(report) = decoded.continuity.report() {
        tracing::info!(%member, "{BINANCE_TRADES_FORMAT}: {report}");
    }
}
