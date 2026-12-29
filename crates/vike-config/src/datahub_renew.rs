//! **The keep-fresh rows** — `config.datahub_renew` (WHAT the data daemon renews once a day) and
//! `config.datahub_renew_at_utc` (WHEN), the one parser both the write and the load run, and the bounds of the two
//! number rows beside them, `config.datahub_renew_days` and `config.datahub_renew_pause_ms`.
//!
//! The renewal is the datahub's own (`crates/vike-datahub/src/renew.rs`): at the stated minute of every UTC day it runs
//! the SAME verbs `vike-trader data history fetch` and `vike-trader data history import dukascopy-bi5 … --fetch` reach,
//! one series after another. All four rows are absent on every install, and with no `config.datahub_renew` row the
//! daemon renews nothing.
//!
//! # `config.datahub_renew`
//!
//! Entries joined by commas (spaces around a comma ignored), at most [`DATAHUB_RENEW_MAX_ENTRIES`], none twice:
//!
//! - `fetch:VENUE:SYMBOL:INTERVAL` — one venue series through the datahub's backfill (`data history fetch`'s verb):
//!   `fetch:oanda:EURUSD:5s`. VENUE is a word of `vike_model::VENUES`; INTERVAL a canonical bar step the backfill
//!   accepts (a count and one of `s`, `m`, `h`, `d`: `1m`, `4h`), or `funding`. SYMBOL is the instrument's user name,
//!   or `*`: every series the store already keeps of that venue at that interval, read from the store at each run
//!   (`fetch:binance:*:1h`). INTERVAL `*` is every bar interval the store keeps of the matched series
//!   (`fetch:binance:*:*`: every binance bar series).
//! - `import:dukascopy-bi5:NAME` — one Dukascopy instrument through the archive download and import (`data history
//!   import dukascopy-bi5 … --fetch`'s two verbs), NAME being its stored name (`AAPL.CFD`), or `*`: every Dukascopy
//!   instrument the store keeps.
//! - `vikedata:hyperliquid` ([`DATAHUB_RENEW_VIKEDATA`]) — data.vike.io, a data PROVIDER (never a venue): the
//!   scheduled run of its collector (`vike-backend vikedata --schedule`'s) over the three `config.vikedata_hl_*` rows,
//!   the cohort ladders, bars and settled funding THEY name and nothing else; an unset row polls nothing. The entry
//!   adds no list of its own, and `hyperliquid` is the one exchange whose data data.vike.io serves.
//! - `coinbase:USDT-USD:1d` ([`DATAHUB_RENEW_COINBASE`]) — Coinbase Exchange's daily candles of `USDT-USD`, a data
//!   PROVIDER (never a venue): the USDT→USD rate a dollar-ledger backtest converts at when its profile names it,
//!   through the datahub's `coinbase` vendor row (`data history fetch coinbase:USDT-USD:1d`'s verb) over the same
//!   days as a `fetch:` entry. One exact entry: that one pair at `1d`, nothing else and no funding.
//!
//! ⚠ **A wildcard never renews funding** (the owner's rule: no funding is fetched unasked): `fetch:binance:*:funding`
//! is refused here, and a wildcard matches bar series only, never the `funding` interval or another kind. A funding
//! series is renewed only when its entry names both the symbol and `funding`, or, for data.vike.io, only for the
//! symbols `config.vikedata_hl_funding` names.
//!
//! # `config.datahub_renew_at_utc`
//!
//! `HH:MM`, the hour and minute of the UTC day the run starts at (`02:40`); [`parse_datahub_renew_at_utc`] answers the
//! minute of the day. The scheduler is armed only with this row AND a non-empty `config.datahub_renew`.
//!
//! The READER is the data daemon (`crates/vike-datahub/src/datahub_cli/lanes.rs`'s `start_renew`), which parses the
//! stored text again through these same functions; every refusal here applies at the write and at the load
//! (`Config::apply`), so a stored row the reader cannot parse does not exist.

use std::ops::RangeInclusive;

use vike_marketdata::interval::{BarInterval, canonical_bar_step_ms};
use vike_model::Venue;

use crate::refusals::RefusalConfig;

/// The one archive format an `import:` entry names: Dukascopy's daily `.bi5` files, the one format whose bucket the
/// datahub downloads bars' ticks from. Restated because this crate cannot name `vike_data::archive_day`'s
/// `DUKASCOPY_BI5_FORMAT`; `crates/vike-datahub/src/renew_tests.rs` holds the two equal.
pub const DATAHUB_RENEW_IMPORT_FORMAT: &str = "dukascopy-bi5";

/// The data.vike.io entry, whole: the data provider's scheduled run over the `config.vikedata_hl_*` rows.
pub const DATAHUB_RENEW_VIKEDATA: &str = "vikedata:hyperliquid";

/// The Coinbase entry, whole: the USDT→USD rate's daily candles through the datahub's `coinbase` vendor row.
pub const DATAHUB_RENEW_COINBASE: &str = "coinbase:USDT-USD:1d";

/// [`DATAHUB_RENEW_COINBASE`]'s backfill, `(vendor, symbol, interval)`: what the datahub's verb is asked. Restated
/// because this crate cannot name `vike_backfill::coinbase`'s `VENDOR`, `PRODUCT` and `INTERVAL`;
/// `crates/vike-datahub/src/renew_tests.rs` holds the three equal.
pub const DATAHUB_RENEW_COINBASE_SERIES: (&str, &str, &str) = ("coinbase", "USDT-USD", "1d");

/// The most entries `config.datahub_renew` may hold: a wildcard covers a venue's whole interval, so a list is short.
pub const DATAHUB_RENEW_MAX_ENTRIES: usize = 64;

/// The longest symbol an entry may name, in bytes: no user name is this long.
pub const DATAHUB_RENEW_SYMBOL_MAX_BYTES: usize = 64;

/// [`crate::Config::datahub_renew_days`]'s range: the days each run re-asks, counted back from the run. The ceiling is
/// the archive import's one-request cap (`vike_datahub_client::archive::IMPORT_MAX_DAYS`, restated; the data daemon's
/// `crates/vike-datahub/src/renew_tests.rs` holds the two equal), so one run asks each series once.
pub const DATAHUB_RENEW_DAYS: RangeInclusive<u32> = 1..=31;

/// [`crate::Config::datahub_renew_days`]'s default: three days, so a run that failed, or a day the archive had not
/// published yet, is asked again by the next two runs.
pub const DEFAULT_DATAHUB_RENEW_DAYS: u32 = 3;

/// [`crate::Config::datahub_renew_pause_ms`]'s range, in milliseconds: none to a minute between two requests.
pub const DATAHUB_RENEW_PAUSE_MS: RangeInclusive<u32> = 0..=60_000;

/// [`crate::Config::datahub_renew_pause_ms`]'s default: a second between two requests, far inside every venue's
/// published rate limit for one sequential caller.
pub const DEFAULT_DATAHUB_RENEW_PAUSE_MS: u32 = 1_000;

/// The longest an offending entry is repeated in a refusal, in characters.
const SHOWN_CHARS: usize = 48;

/// Which instruments an entry covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatahubRenewSymbols {
    /// `*`: every series the store keeps that the entry's other words match, read at each run.
    Every,
    /// One instrument, by its user (stored) name.
    One(String),
}

/// One entry of `config.datahub_renew`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatahubRenewEntry {
    /// `fetch:VENUE:SYMBOL:INTERVAL`: a venue series through the datahub's backfill.
    Fetch {
        /// The venue the backfill asks.
        venue: Venue,
        /// The series' instruments.
        symbols: DatahubRenewSymbols,
        /// The bar step, or [`BarInterval::Funding`] (never with [`DatahubRenewSymbols::Every`]); `None` is `*`, every
        /// bar interval the store keeps of the matched series, never `funding`.
        interval: Option<BarInterval>,
    },
    /// `import:dukascopy-bi5:NAME`: Dukascopy instruments through the archive download and import.
    Import {
        /// The instruments, by stored name.
        symbols: DatahubRenewSymbols,
    },
    /// `vikedata:hyperliquid`: data.vike.io's scheduled run over the `config.vikedata_hl_*` rows.
    Vikedata,
    /// `coinbase:USDT-USD:1d`: the USDT→USD rate's daily candles through the datahub's `coinbase` vendor row.
    Coinbase,
}

/// `s`, cut to [`SHOWN_CHARS`] characters with an ellipsis when it was longer.
fn shown(s: &str) -> String {
    if s.chars().count() <= SHOWN_CHARS {
        return s.to_string();
    }
    let head: String = s.chars().take(SHOWN_CHARS).collect();
    format!("{head}…")
}

/// **Parse `config.datahub_renew`**: one [`DatahubRenewEntry`] per entry, in the order written; empty for a blank
/// value (the scheduler then renews nothing). `Err` is the refusal, quoting the entry that failed.
pub fn parse_datahub_renew(text: &str) -> Result<Vec<DatahubRenewEntry>, RefusalConfig> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let words: Vec<&str> = text.split(',').map(str::trim).collect();
    if words.len() > DATAHUB_RENEW_MAX_ENTRIES {
        return Err(RefusalConfig::DatahubRenewTooMany {
            count: words.len(),
            max: DATAHUB_RENEW_MAX_ENTRIES,
        });
    }
    let mut entries = Vec::with_capacity(words.len());
    for (i, word) in words.iter().enumerate() {
        if word.is_empty() {
            return Err(RefusalConfig::DatahubRenewEmptyEntry);
        }
        if words[..i].contains(word) {
            return Err(RefusalConfig::DatahubRenewTwice { entry: shown(word) });
        }
        entries.push(parse_entry(word)?);
    }
    Ok(entries)
}

/// One entry, already trimmed and non-empty.
fn parse_entry(entry: &str) -> Result<DatahubRenewEntry, RefusalConfig> {
    let refuse =
        |why: &'static str| RefusalConfig::DatahubRenewBadEntry { entry: shown(entry), why };
    if let Some(rest) = entry.strip_prefix("fetch:") {
        // The symbol is the middle: a hyperliquid builder-dex user name holds a `:` itself (`XYZ:TSLAUSDC.P`).
        let (venue, symbol, interval) = rest
            .split_once(':')
            .and_then(|(venue, rest)| rest.rsplit_once(':').map(|(s, i)| (venue, s, i)))
            .ok_or_else(|| refuse(FETCH_SHAPE))?;
        let venue =
            Venue::from_word(venue).filter(|v| v.has_bridge()).ok_or_else(|| refuse(NO_VENUE))?;
        let interval = match interval {
            "*" => None,
            word => Some(
                BarInterval::from_word(word)
                    .filter(|iv| {
                        *iv == BarInterval::Funding || canonical_bar_step_ms(word).is_some()
                    })
                    .ok_or_else(|| refuse(NO_INTERVAL))?,
            ),
        };
        let symbols = symbols_of(symbol).ok_or_else(|| refuse(NO_SYMBOL))?;
        if symbols == DatahubRenewSymbols::Every && interval == Some(BarInterval::Funding) {
            return Err(refuse(FUNDING_BY_WILDCARD));
        }
        return Ok(DatahubRenewEntry::Fetch { venue, symbols, interval });
    }
    if let Some(rest) = entry.strip_prefix("import:") {
        let (format, name) = rest.split_once(':').ok_or_else(|| refuse(IMPORT_SHAPE))?;
        if format != DATAHUB_RENEW_IMPORT_FORMAT {
            return Err(refuse(IMPORT_SHAPE));
        }
        let symbols = symbols_of(name).ok_or_else(|| refuse(NO_SYMBOL))?;
        return Ok(DatahubRenewEntry::Import { symbols });
    }
    if entry == DATAHUB_RENEW_VIKEDATA {
        return Ok(DatahubRenewEntry::Vikedata);
    }
    if entry.starts_with("vikedata:") {
        return Err(refuse(VIKEDATA_SHAPE));
    }
    if entry == DATAHUB_RENEW_COINBASE {
        return Ok(DatahubRenewEntry::Coinbase);
    }
    if entry.starts_with("coinbase:") {
        return Err(refuse(COINBASE_SHAPE));
    }
    Err(refuse(NO_KIND))
}

// What a refused entry broke: the `why` of `RefusalConfig::DatahubRenewBadEntry`, one sentence each.
const FETCH_SHAPE: &str = "is not `fetch:VENUE:SYMBOL:INTERVAL`";
const IMPORT_SHAPE: &str =
    "is not `import:dukascopy-bi5:NAME` (the one archive the datahub renews)";
const VIKEDATA_SHAPE: &str =
    "is not `vikedata:hyperliquid` (data.vike.io serves the one exchange's data, Hyperliquid's)";
const COINBASE_SHAPE: &str = "is not `coinbase:USDT-USD:1d` (Coinbase is renewed for the one pair, \
                              the USDT→USD rate, at `1d`)";
const NO_KIND: &str = "is none of `fetch:VENUE:SYMBOL:INTERVAL`, `import:dukascopy-bi5:NAME`, \
                       `vikedata:hyperliquid` and `coinbase:USDT-USD:1d`";
const NO_VENUE: &str =
    "names no venue: VENUE is a word of the venue roster (`binance`, `hyperliquid`, `oanda`, …)";
const NO_INTERVAL: &str = "names no interval the backfill takes: a count and one of s, m, h, d (`1m`, `4h`), \
                           `funding`, or `*`";
const NO_SYMBOL: &str =
    "names no symbol: SYMBOL is `*` or one instrument's name, 1 to 64 bytes with no space";
const FUNDING_BY_WILDCARD: &str = "renews funding for every stored symbol: a `*` never renews funding, so name each \
                                   symbol whose funding the datahub renews (`fetch:binance:BTCUSDT.P:funding`)";

/// `*`, or one instrument's name: non-empty, no whitespace, at most [`DATAHUB_RENEW_SYMBOL_MAX_BYTES`].
fn symbols_of(word: &str) -> Option<DatahubRenewSymbols> {
    if word == "*" {
        return Some(DatahubRenewSymbols::Every);
    }
    let named = !word.is_empty()
        && word.len() <= DATAHUB_RENEW_SYMBOL_MAX_BYTES
        && !word.chars().any(|c| c.is_whitespace() || c.is_control() || c == '*');
    named.then(|| DatahubRenewSymbols::One(word.to_string()))
}

/// **Parse `config.datahub_renew_at_utc`**: `HH:MM` (two digits each, `00:00` to `23:59`) as the minute of the UTC
/// day, or `None` for any other text.
#[must_use]
pub fn parse_datahub_renew_at_utc(text: &str) -> Option<u32> {
    let (hours, minutes) = text.split_once(':')?;
    let two_digits = |s: &str| {
        (s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let (hours, minutes) = (two_digits(hours)?, two_digits(minutes)?);
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

#[path = "datahub_renew_tests.rs"]
#[cfg(test)]
mod datahub_renew_tests;
