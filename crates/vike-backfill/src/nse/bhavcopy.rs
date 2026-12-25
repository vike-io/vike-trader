//! **The two shapes of NSE's daily cash-market file and the pure parser that reads either into typed rows**:
//! [`BhavcopyFormat`] names the shape of a day and its URL, [`parse_zip`] reads a downloaded zip and
//! [`parse_csv`] its text. No network, no file and no store: bytes and a day in, [`BhavcopyDay`] or a typed
//! [`RefusalBackfillNse`] out. This module's parent, `crates/vike-backfill/src/nse.rs`, is the authority on the
//! archive, the kept series, the stamp and the continuity rule.
//!
//! # What a parse does, in order
//!
//! - strips a UTF-8 BOM, reads the header by column NAME (a column's place is never assumed) and trims every field;
//! - reads each row's series FIRST: a row whose series is not [`KeptSeries`]'s is skipped there, before its field
//!   count or any other column is judged (a shifted SME or bond row is no concern of this provider). For a row of a
//!   kept series the field count must equal the header's, else the day is refused (`crate::csvutil::split_line`
//!   keeps a comma inside a quoted name, and the count catches an unquoted one, which would shift every column
//!   after it). ⚠ The count is judged only once the series column has been read, so a shift is caught only from
//!   the series column ONWARD: a comma that shifts the series word itself (one in a symbol, or in a unified file's
//!   ISIN, both left of it) can make a kept row read as another series and be skipped without a signal;
//! - for a kept row: refuses a symbol no store path can hold, refuses a stated date other than the day asked for
//!   ([`RefusalBackfillNse::FileOfAnotherDay`]), and reads the prices, the previous close and the volume: a value
//!   that is no number, or is negative, refuses the day;
//! - refuses the day when a `(symbol, series)` pair of a kept series is listed twice ANYWHERE in the file, whatever
//!   the order and whatever sits between them, since nothing says which row is the right one (a pair of a series
//!   not kept is never looked at);
//! - sorts a kept row into one of three: UNTRADED (the traded volume is 0, or all four prices are 0: NSE printed no
//!   trade, the row is skipped), BROKEN (a volume above 0 with a zero open, high, low or close: the row did trade,
//!   but a candle with a zero low would wreck every indicator and a repair would invent data, so it is NOT stored
//!   and NOT dropped silently: its `(symbol, series)` is in [`BhavcopyDay::broken`] for the ingest report; one such
//!   row is measured on 2003-01-06 and 2003-01-07, `AMTEKAUTO` series `BE`: open, high and low `0`, close `193.7`,
//!   2,650 shares), or a [`BhavcopyRow`];
//! - keeps ONE row per symbol, the highest-priority series (`EQ`, then `BE`, then `BZ`);
//! - answers the rows sorted by symbol.
//!
//! A zip must hold exactly one member named `*.csv` ([`parse_zip`]); the member's own name is never read (NSE
//! zero-pads it on some days and not on others). The member is read through
//! `vike_utility::zip::ZipReader`, which checks its CRC-32 and length, so a cut or damaged download refuses the day
//! instead of reading as a short file.

use std::collections::HashSet;
use std::io::Read;

use vike_marketdata::Bar;
use vike_model::MS_PER_DAY;
use vike_model::time::epoch_ms_to_utc_date;
use vike_paths::store_path::refuse_a_path_hostile_symbol;
use vike_utility::calendar::{civil_from_days, days_from_civil, is_real_day};
use vike_utility::zip::{ZipError, ZipReader};

use super::RefusalBackfillNse;
use crate::csvutil::{Header, f64_of, header_and_rows, split_line};

/// 00:00 UTC of 1994-11-03, the cash market's first session and the first day its archive holds a file for.
pub const FIRST_DAY_MS: i64 = 783_820_800_000;

/// 00:00 UTC of 2024-07-08, the first day after the last old-format file (2024-07-05): from it on a day is
/// [`BhavcopyFormat::Udiff`]. NSE publishes the unified shape for 2024-07-05 too, but the old file stays that day's.
pub const UDIFF_FIRST_DAY_MS: i64 = 1_720_396_800_000;

/// The most one `.csv` member may decode to (a real day is under 1 MB): a bound on what a hostile or damaged zip
/// can make the parser hold.
const MAX_CSV_BYTES: u64 = 64 * 1024 * 1024;

/// The three-letter month words of the old file's names and dates, January first.
const MONTHS: [&str; 12] =
    ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];

/// The series the provider keeps, in PRIORITY order: a symbol listed in two keeps the first of them (the derived
/// `Ord` is the declaration order). `EQ` is the rolling-settlement equity series, `BE` the same stock moved to
/// trade-for-trade, `BZ` the trade-for-trade series of a surveilled one; a stock that moves between them must not
/// punch a hole in its series. Every other series (SME `SM`/`ST`, bonds, G-secs, gold bonds, InvITs, REITs)
/// stays out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeptSeries {
    /// `EQ`.
    Eq,
    /// `BE`.
    Be,
    /// `BZ`.
    Bz,
}

impl KeptSeries {
    /// The kept series NSE's `word` names (`EQ`, `BE`, `BZ`: exact, upper case), `None` for any other.
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "EQ" => Some(Self::Eq),
            "BE" => Some(Self::Be),
            "BZ" => Some(Self::Bz),
            _ => None,
        }
    }

    /// NSE's word for the series: the exact inverse of [`Self::from_word`].
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Eq => "EQ",
            Self::Be => "BE",
            Self::Bz => "BZ",
        }
    }
}

/// Which of the archive's two file shapes a day is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BhavcopyFormat {
    /// The old `cmDDMONYYYYbhav.csv`, from the first session up to and including 2024-07-05.
    Cm,
    /// The unified `BhavCopy_NSE_CM_0_0_0_YYYYMMDD_F_0000.csv`, from [`UDIFF_FIRST_DAY_MS`].
    Udiff,
}

/// The header names of one shape, by role. `LAST`/`LastPric` is deliberately absent: a bar closes at `CLOSE`.
struct Columns {
    symbol: &'static str,
    series: &'static str,
    open: &'static str,
    high: &'static str,
    low: &'static str,
    close: &'static str,
    previous_close: &'static str,
    volume: &'static str,
    date: &'static str,
    isin: &'static str,
}

const CM_COLUMNS: Columns = Columns {
    symbol: "SYMBOL",
    series: "SERIES",
    open: "OPEN",
    high: "HIGH",
    low: "LOW",
    close: "CLOSE",
    previous_close: "PREVCLOSE",
    volume: "TOTTRDQTY",
    date: "TIMESTAMP",
    isin: "ISIN",
};

const UDIFF_COLUMNS: Columns = Columns {
    symbol: "TckrSymb",
    series: "SctySrs",
    open: "OpnPric",
    high: "HghPric",
    low: "LwPric",
    close: "ClsPric",
    previous_close: "PrvsClsgPric",
    volume: "TtlTradgVol",
    date: "TradDt",
    isin: "ISIN",
};

impl BhavcopyFormat {
    /// The shape of the file of the day at `day_ms` (00:00 UTC): [`Self::Udiff`] from [`UDIFF_FIRST_DAY_MS`], else
    /// [`Self::Cm`].
    #[must_use]
    pub fn of_day(day_ms: i64) -> Self {
        if day_ms >= UDIFF_FIRST_DAY_MS { Self::Udiff } else { Self::Cm }
    }

    /// The URL of the day's zip under `base` (the `nse` `venue_url` row, with or without a trailing `/`).
    #[must_use]
    pub fn url(self, base: &str, day_ms: i64) -> String {
        let base = base.trim_end_matches('/');
        let (year, month, day) = civil_from_days(day_ms.div_euclid(MS_PER_DAY));
        match self {
            Self::Cm => {
                let mon = MONTHS[month as usize - 1];
                format!(
                    "{base}/content/historical/EQUITIES/{year:04}/{mon}/cm{day:02}{mon}{year:04}bhav.csv.zip"
                )
            }
            Self::Udiff => format!(
                "{base}/content/cm/BhavCopy_NSE_CM_0_0_0_{year:04}{month:02}{day:02}_F_0000.csv.zip"
            ),
        }
    }

    fn columns(self) -> &'static Columns {
        match self {
            Self::Cm => &CM_COLUMNS,
            Self::Udiff => &UDIFF_COLUMNS,
        }
    }

    /// The epoch-ms of 00:00 UTC of the date `text` states in this shape: `D-MON-YYYY` (`7-NOV-1994`,
    /// `05-JUL-2024`) for [`Self::Cm`], `YYYY-MM-DD` for [`Self::Udiff`]. `None` for anything else, a day that does
    /// not exist included.
    fn stated_day_ms(self, text: &str) -> Option<i64> {
        let mut parts = text.split('-');
        let (a, b, c) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let (year, month, day) = match self {
            Self::Cm => {
                let month = MONTHS.iter().position(|m| m.eq_ignore_ascii_case(b))? + 1;
                (c.parse::<i64>().ok()?, u32::try_from(month).ok()?, a.parse::<u32>().ok()?)
            }
            Self::Udiff => (a.parse::<i64>().ok()?, b.parse::<u32>().ok()?, c.parse::<u32>().ok()?),
        };
        is_real_day(year, month, day).then(|| days_from_civil(year, month, day) * MS_PER_DAY)
    }
}

/// One symbol's kept row of one day.
#[derive(Clone, Debug, PartialEq)]
pub struct BhavcopyRow {
    /// NSE's symbol, as the file spells it.
    pub symbol: String,
    /// Which kept series the row is of.
    pub series: KeptSeries,
    /// The security's ISIN, `None` for a file that has no ISIN column (old files before 2011-06-22) or an empty one.
    pub isin: Option<String>,
    /// The day's raw candle, stamped 00:00 UTC of the trade date, closing at NSE's official close.
    pub bar: Bar,
    /// NSE's previous-close column, the field a day's continuity is checked on.
    pub previous_close: f64,
}

/// One trading day's kept rows.
#[derive(Clone, Debug, PartialEq)]
pub struct BhavcopyDay {
    /// 00:00 UTC of the trade date.
    pub day_ms: i64,
    /// One row per symbol, sorted by symbol.
    pub rows: Vec<BhavcopyRow>,
    /// The kept-series rows that printed a trade (a volume above 0) with a zero open, high, low or close, as
    /// `(symbol, series)` sorted: not in `rows` and not repaired (the store holds NSE's raw prices), named so the
    /// ingest report can print them. This module's doc says why. ⚠ An entry can sit beside a WHOLE row of the same
    /// symbol in another series (a broken `BE` beside a good `EQ`): that symbol has its bar, so a report must check
    /// `rows` before calling an entry a hole in the symbol's series.
    pub broken: Vec<(String, KeptSeries)>,
}

/// Read a downloaded day's zip: exactly one `.csv` member, decoded (its CRC-32 and length checked) and parsed by
/// [`parse_csv`].
///
/// # Errors
/// [`RefusalBackfillNse::FileUnreadable`] for a zip that is cut, damaged or encrypted, that does not hold exactly one
/// `.csv` member, whose member is past 64 MiB or is not UTF-8, and every refusal of [`parse_csv`].
pub fn parse_zip(
    format: BhavcopyFormat,
    day_ms: i64,
    zip: &[u8],
) -> Result<BhavcopyDay, RefusalBackfillNse> {
    parse_zip_capped(format, day_ms, zip, MAX_CSV_BYTES)
}

/// [`parse_zip`] with the member's size bound a parameter, so a test can reach the refusal without a 64 MiB zip.
fn parse_zip_capped(
    format: BhavcopyFormat,
    day_ms: i64,
    zip: &[u8],
    max_bytes: u64,
) -> Result<BhavcopyDay, RefusalBackfillNse> {
    let unreadable =
        |why: String| RefusalBackfillNse::FileUnreadable { day: epoch_ms_to_utc_date(day_ms), why };
    let archive = ZipReader::new(zip).map_err(|e| unreadable(e.to_string()))?;
    let csvs: Vec<_> = archive
        .members()
        .iter()
        .filter(|m| m.name.to_ascii_lowercase().ends_with(".csv"))
        .collect();
    let [member] = csvs.as_slice() else {
        return Err(unreadable(format!(
            "the zip holds {} member(s), {} of them .csv, and exactly one .csv is wanted",
            archive.members().len(),
            csvs.len()
        )));
    };
    let mut body = Vec::new();
    archive
        .open(member)
        .and_then(|stream| stream.take(max_bytes + 1).read_to_end(&mut body).map_err(ZipError::Io))
        .map_err(|e| unreadable(e.to_string()))?;
    if body.len() as u64 > max_bytes {
        return Err(unreadable(format!("its .csv member is past {max_bytes} bytes")));
    }
    let text = String::from_utf8(body)
        .map_err(|e| unreadable(format!("its .csv member is not UTF-8: {e}")))?;
    parse_csv(format, day_ms, &text)
}

/// What one line of the file is, to the day's parse.
enum RowRead {
    /// A series the provider does not keep.
    NotKept,
    /// A kept series with no trade printed: the volume is 0, or all four prices are 0.
    Untraded,
    /// A kept series that traded (a volume above 0) with a zero open, high, low or close: [`BhavcopyDay::broken`].
    Broken(String, KeptSeries),
    /// The row.
    Row(BhavcopyRow),
}

/// What reading one row needs of its file.
struct Reading<'a> {
    format: BhavcopyFormat,
    day_ms: i64,
    day: &'a str,
    header: &'a Header,
}

impl Reading<'_> {
    fn unreadable(&self, why: impl Into<String>) -> RefusalBackfillNse {
        RefusalBackfillNse::FileUnreadable { day: self.day.to_string(), why: why.into() }
    }

    /// The trimmed text of column `name`, or the day's refusal when the header has no such column.
    fn text<'r>(&self, row: &[&'r str], name: &str) -> Result<&'r str, RefusalBackfillNse> {
        self.header
            .get(row, name)
            .ok_or_else(|| self.unreadable(format!("the header has no column `{name}`")))
    }

    /// Column `name` as a finite number that is not negative (every number read is a price or a volume), or the
    /// day's refusal naming the line and the text. One column lookup when the value reads.
    fn number(&self, row: &[&str], name: &str, line: usize) -> Result<f64, RefusalBackfillNse> {
        if let Some(value) = f64_of(row, self.header, name).filter(|v| v.is_finite() && *v >= 0.0) {
            return Ok(value);
        }
        let text = self.text(row, name)?;
        let fault = if text.parse::<f64>().is_ok_and(f64::is_finite) {
            "is negative"
        } else {
            "is no number"
        };
        Err(self.unreadable(format!("line {line}: {name} `{text}` {fault}")))
    }

    /// Read one split row. `seen` holds the `(symbol, series)` pairs of the kept rows before it.
    fn read_row(
        &self,
        row: &[&str],
        line: usize,
        seen: &mut HashSet<(String, KeptSeries)>,
    ) -> Result<RowRead, RefusalBackfillNse> {
        let columns = self.format.columns();
        // The series first: a row of a series not kept is skipped before its width or any other column is judged.
        let word = self.header.get(row, columns.series);
        let series = word.and_then(KeptSeries::from_word);
        if word.is_some() && series.is_none() {
            return Ok(RowRead::NotKept);
        }
        if row.len() != self.header.width() {
            return Err(self.unreadable(format!(
                "line {line} has {} fields and the header {}",
                row.len(),
                self.header.width()
            )));
        }
        let Some(series) = series else {
            return Err(self.unreadable(format!("the header has no column `{}`", columns.series)));
        };
        let symbol = self.text(row, columns.symbol)?;
        if symbol.is_empty() {
            return Err(self.unreadable(format!("line {line} names no symbol")));
        }
        refuse_a_path_hostile_symbol(symbol)
            .map_err(|why| self.unreadable(format!("line {line}: {why}")))?;
        if !seen.insert((symbol.to_string(), series)) {
            return Err(self.unreadable(format!(
                "line {line}: {symbol} is listed twice in series {}",
                series.word()
            )));
        }
        let stated = self.text(row, columns.date)?;
        let Some(stated_ms) = self.format.stated_day_ms(stated) else {
            return Err(
                self.unreadable(format!("line {line}: {} `{stated}` is no date", columns.date))
            );
        };
        if stated_ms != self.day_ms {
            return Err(RefusalBackfillNse::FileOfAnotherDay {
                day: self.day.to_string(),
                stated: epoch_ms_to_utc_date(stated_ms),
            });
        }
        let prices = [
            self.number(row, columns.open, line)?,
            self.number(row, columns.high, line)?,
            self.number(row, columns.low, line)?,
            self.number(row, columns.close, line)?,
        ];
        let previous_close = self.number(row, columns.previous_close, line)?;
        let volume = self.number(row, columns.volume, line)?;
        // `number` refuses a negative, so a price is 0 or above: a zero is a price NSE printed as 0.
        if volume == 0.0 || prices.iter().all(|price| *price == 0.0) {
            return Ok(RowRead::Untraded);
        }
        if prices.contains(&0.0) {
            return Ok(RowRead::Broken(symbol.to_string(), series));
        }
        let [open, high, low, close] = prices;
        Ok(RowRead::Row(BhavcopyRow {
            symbol: symbol.to_string(),
            series,
            isin: self.header.get(row, columns.isin).filter(|s| !s.is_empty()).map(str::to_string),
            bar: Bar::ohlcv(self.day_ms, open, high, low, close, volume),
            previous_close,
        }))
    }
}

/// Parse a day's `.csv` text (`format` names its columns): this module's doc is the rule list.
///
/// # Errors
/// [`RefusalBackfillNse::FileUnreadable`] for an empty file, a header with no data row, no `EQ`, `BE` or `BZ` row at
/// all, a kept row of another field count than the header, a column the header lacks, a stated date that does not
/// read, a number that is none or is negative, a symbol no store path can hold, and a `(symbol, series)` pair of a
/// kept series listed twice in the file;
/// [`RefusalBackfillNse::FileOfAnotherDay`] for a kept row stating another trade date than `day_ms`.
pub fn parse_csv(
    format: BhavcopyFormat,
    day_ms: i64,
    csv: &str,
) -> Result<BhavcopyDay, RefusalBackfillNse> {
    let day = epoch_ms_to_utc_date(day_ms);
    let csv = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    let Some((header, lines)) = header_and_rows(csv) else {
        return Err(RefusalBackfillNse::FileUnreadable {
            day,
            why: "the file is empty".to_string(),
        });
    };
    let reading = Reading { format, day_ms, day: &day, header: &header };
    let mut data_rows = 0usize;
    let mut kept_rows = 0usize;
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    let mut broken = Vec::new();
    for (index, line) in lines.enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let fields: Vec<&str> = split_line(line).into_iter().map(str::trim).collect();
        data_rows += 1;
        match reading.read_row(&fields, index + 2, &mut seen)? {
            RowRead::NotKept => {}
            RowRead::Untraded => kept_rows += 1,
            RowRead::Broken(symbol, series) => {
                kept_rows += 1;
                broken.push((symbol, series));
            }
            RowRead::Row(row) => {
                kept_rows += 1;
                rows.push(row);
            }
        }
    }
    if data_rows == 0 {
        return Err(reading.unreadable("the file holds a header and no data row"));
    }
    if kept_rows == 0 {
        return Err(reading.unreadable("the file holds no EQ, BE or BZ row"));
    }
    broken.sort();
    Ok(BhavcopyDay { day_ms, rows: one_row_per_symbol(rows), broken })
}

/// `rows` sorted by symbol, each symbol once: its highest-priority series (no `(symbol, series)` repeats by now).
fn one_row_per_symbol(mut rows: Vec<BhavcopyRow>) -> Vec<BhavcopyRow> {
    rows.sort_by(|a, b| a.symbol.cmp(&b.symbol).then(a.series.cmp(&b.series)));
    rows.dedup_by(|later, earlier| later.symbol == earlier.symbol);
    rows
}

#[cfg(test)]
#[path = "bhavcopy_tests.rs"]
mod bhavcopy_tests;
