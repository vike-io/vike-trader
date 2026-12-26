//! A run's CONVERSION series (decision 0243 phase 2): the history of the pair a profile names for each
//! quote currency that is not its ledger's (`account.conversion`, read by
//! `crate::run::profile::resolve_conversions`), planned as a series of its own role
//! (`super::DataPlanSeriesRole::Conversion`, which `data.explain` lists), else of the pair the run picks on the
//! symbol's own venue (below, which `data.explain` does not list: it is known once the store is read), read and judged
//! before any price is read, and handed to the simulator as `vike_simulator::StrategyEngineConfig::conversions`,
//! whose `vike_execution::ConversionSeries::rate_at` is the rate of a moment.
//!
//! # The read
//!
//! Each pair is read through the store as an input is (`super::inputs`'s `read_series`), from one of
//! its bars before the window, because the close of the bar that closed as the window opened is the
//! rate of its first instant, to the last of its bars that closes by the run's last bar's close
//! (`super::inputs`'s `read_end`: a daily pair of a window that ends yesterday reads no bar of today's,
//! which would keep the run from being answered from saved). It is judged by an input's rule
//! (`super::inputs`'s `holes`): a span its bars do not cover is a hole past `data.max_gap` when
//! `data.require_coverage` arms it, and the closed time of its market's trading calendar, where its
//! name proves one, is not a hole. Its judged window opens one of ITS bars before the run's, for the
//! first rate. A bar whose close is no price is refused too: it would be a rate of nothing. Every pair
//! the store does not cover refuses the run in one sentence, each with the way to fill it.
//!
//! # USDT on a dollar ledger: automatic, and one-to-one wherever there is no rate (decision 0243, amended 2026-11-16)
//!
//! ONE declared exception ([`converts_one_to_one_where_missing`]): a USDT quote on a dollar ledger, by the owner's
//! rulings of 2026-11-16 ("users will not have the nightmare of downloading the Coinbase rate"). It needs no
//! setting. A run on the dollar ledger with a symbol quoted in USDT and no `account.conversion.USDT` row looks
//! for a USDT-USD daily series in the store itself ([`usdt_usd_found`]); a row that names one is read as before.
//! Either way, the pair is never refused for a missing rate: every moment it has none (before its first bar,
//! in a hole, past its last bar) one USDT is booked as one dollar
//! (`vike_execution::ConversionSeries::par_where_missing`), and a store that holds no such series books the
//! whole run one-to-one, converting nothing. The run's report says which ([`one_to_one_lines`], lines of
//! `TradingRecord::data_warnings`): `USDT→USD rate not found, booked 1:1`, or the pair and the run's days it
//! booked one-to-one. Nothing else changes: any other quote or ledger is read and refused as before, and a
//! close that is no price is refused here too.
//!
//! # A fiat quote with no row: the pair is picked on the symbol's own venue (decision 0243, amended 2026-12-21)
//!
//! A symbol whose fiat quote (`KeptRows::fiat_quote`) is not the ledger's, and whose quote no row names, is booked
//! through a pair the run picks itself ([`picked_quotes`], [`picked_conversions`]): among the series the store holds,
//! a time-bar series of the symbol's OWN venue (no lane, no market) named QUOTE+LEDGER or LEDGER+QUOTE
//! (`AccountPerQuoteLeg::of_pair_name`: `USDJPY` for a yen quote, `GBPUSD` for a pound quote, on a dollar ledger),
//! read and judged over the whole window by the rule a row's pair is (the read above). The stored intervals are tried
//! in one order ([`pick_order`]): the run's own bar length first, then the nearest in time, and of two equally near
//! the FINER (its rate is the fresher); the first that the judging passes books the quote. A symbol on two venues
//! tries its first venue's pairs first. The report names the pair (`NoteBacktestData::ConversionPicked`,
//! [`picked_lines`]) and the run's address records it as it records a row's. A venue that holds no usable pair
//! refuses the run in the ledger guard's words, each missing pair named. A row always wins; a quote that is the
//! ledger's, a USDT quote (the exception below) and a symbol of no known fiat quote are never picked for, so a run
//! with no foreign fiat quote reads nothing more than before.
//!
//! A profile that names no pair and trades nothing quoted in USDT on the dollar ledger or in a foreign fiat currency
//! reads nothing here.

use std::collections::BTreeMap;

use vike_backtesthub_client::data_plan::render_window;
use vike_data::{HistoryStore, PlannedRead, SeriesId, TimestampRange};
use vike_execution::ConversionSeries;
use vike_marketdata::interval::{BarInterval, TimeUnit};
use vike_model::StoreKindId;
use vike_model::run_request::replay::ReplayKind;
use vike_model::{AccountPerQuote, AccountPerQuoteLeg, Asset};

use super::inputs::{
    hole_tolerance, holes, read_end, read_series, series_read, series_spec, uncovered_lines,
};
use crate::HarnessError;
use crate::run::data_notes::NoteBacktestData;
use crate::run::profile::ProfileBacktest;
use crate::run::profile::{resolve_conversions, resolve_ledger_currency};

/// One `account.conversion` row, read against the ledger: the quote currency it converts, the series
/// it reads and which way the pair's name points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataPlanConversion {
    /// Upper-case (`vike_model::currency_code`): `JPY`, `USDT`.
    pub quote_currency: String,
    /// The series read, `kind=bar` at its interval and in its lane when the spelling names one.
    pub id: SeriesId,
    /// One bar's length in ms.
    pub interval_ms: i64,
    /// `vike_model::AccountPerQuoteLeg::of_pair_name` of the series' symbol against the ledger.
    pub leg: AccountPerQuoteLeg,
    /// Every moment the pair has no rate is booked one-to-one ([`converts_one_to_one_where_missing`]).
    pub par_where_missing: bool,
}

/// **Whether a pair converting `quote` into the `ledger` books every moment it has no rate ONE TO ONE**, and is
/// looked for in the store when no row names it (the module doc): a USDT quote on a dollar ledger alone, the
/// owner's rulings of 2026-11-16 (decision 0243's amendments: "USDT is 1 to 1 to USD"). Both are upper-case
/// codes (`vike_model::currency_code`). Every other pair has no rate there, and is refused, as before.
#[must_use]
pub fn converts_one_to_one_where_missing(quote: &str, ledger: &str) -> bool {
    quote == "USDT" && ledger == vike_model::DEFAULT_CURRENCY
}

/// The `1d` interval of the USDT-USD daily series [`usdt_usd_found`] takes.
const ONE_DAY: BarInterval = BarInterval::Time { count: 1, unit: TimeUnit::Day };

/// **The USDT-USD daily series a run on the dollar ledger converts at with no setting** (the module doc), among the
/// series a store holds (`held`), or `None`: none needed (another ledger, a coin ledger, a row that names the USDT
/// pair, no symbol quoted in USDT) or none held. One is a `kind=bar` `1d` series whose symbol reads as a USDT priced
/// in dollars either way round (`USDT-USD`, `USDTUSD`: `AccountPerQuoteLeg::of_pair_name`); of several, the
/// operator's own import (a `user-<label>` lane) first, then the first spelled, so one store always answers the same.
/// The run reads it (`load_conversions`) and the run's address records it as it records a pair a row names.
///
/// # Errors
/// [`resolve_conversions`]' refusals, and the ledger's and the coin ledger's (`resolve_ledger_currency`).
pub fn usdt_usd_found(
    profile: &ProfileBacktest,
    held: &[SeriesId],
) -> Result<Option<DataPlanConversion>, HarnessError> {
    if !finds_usdt_by_itself(profile, &resolve_conversions(profile)?)? {
        return Ok(None);
    }
    let candidate = |id: &&SeriesId| {
        id.kind == StoreKindId::Bar
            && id.group.is_none()
            && id.interval == Some(ONE_DAY)
            && AccountPerQuoteLeg::of_pair_name(&id.symbol, "USDT", vike_model::DEFAULT_CURRENCY)
                .is_some()
    };
    let user = |id: &SeriesId| id.source.as_deref().is_some_and(|lane| lane.starts_with("user-"));
    let found =
        held.iter().filter(candidate).min_by_key(|id| (!user(id), series_spec(id))).cloned();
    Ok(found.and_then(|id| {
        let leg =
            AccountPerQuoteLeg::of_pair_name(&id.symbol, "USDT", vike_model::DEFAULT_CURRENCY)?;
        let interval_ms = ONE_DAY.step_ms()?;
        Some(DataPlanConversion {
            quote_currency: "USDT".to_string(),
            id,
            interval_ms,
            leg,
            par_where_missing: true,
        })
    }))
}

/// Whether the run looks for its USDT rate with no setting (the module doc): the dollar ledger, no coin ledger, no
/// `account.conversion.USDT` row, and a symbol quoted in USDT.
fn finds_usdt_by_itself(
    profile: &ProfileBacktest,
    named: &[DataPlanConversion],
) -> Result<bool, HarnessError> {
    let ledger = resolve_ledger_currency(profile.account.account_currency.as_deref())?;
    if !converts_one_to_one_where_missing("USDT", ledger)
        || named.iter().any(|c| c.quote_currency == "USDT")
    {
        return Ok(false);
    }
    let usdt = ["USDT".to_string()];
    let quoted = profile
        .data
        .resolved_series()
        .iter()
        .any(|s| quoted_in(&profile.kept, &s.venue, &s.symbol, &usdt).is_some());
    Ok(quoted && crate::run::profile_run_ledger_coin(profile)?.is_none())
}

/// **The quote currencies a run picks a pair for by itself** (the module doc's "A fiat quote with no row"), each with
/// the venues of its symbols in first-seen order: every fiat quote (`KeptRows::fiat_quote`) of a symbol of the run
/// that is not the ledger's, that no row of `named` names, and that is no USDT on the dollar ledger
/// ([`converts_one_to_one_where_missing`] keeps its own rule). None for a run with no foreign fiat quote.
fn picked_quotes(
    profile: &ProfileBacktest,
    named: &[DataPlanConversion],
) -> Result<Vec<(String, Vec<String>)>, HarnessError> {
    let ledger = resolve_ledger_currency(profile.account.account_currency.as_deref())?;
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for s in profile.data.resolved_series() {
        let Some(vike_model::FiatQuote::Code(quote)) = profile.kept.fiat_quote(&s.venue, &s.symbol)
        else {
            continue;
        };
        if quote == ledger
            || converts_one_to_one_where_missing(quote, ledger)
            || named.iter().any(|c| c.quote_currency == quote)
        {
            continue;
        }
        match out.iter_mut().find(|(q, _)| q == quote) {
            Some((_, venues)) if venues.contains(&s.venue) => {}
            Some((_, venues)) => venues.push(s.venue),
            None => out.push((quote.to_string(), vec![s.venue])),
        }
    }
    Ok(out)
}

/// **The order a run tries a pair's stored intervals in** (the module doc), a sort key over one interval
/// (`interval_ms`) against the run's bar (`bar_ms`, [`pair_bar_ms`]): the run's own bar length first (distance 0),
/// then the nearest in time, and of two equally near the finer, whose rate is the fresher. The tick lane's bar is 0,
/// so it tries the finest first.
fn pick_order(interval_ms: i64, bar_ms: i64) -> (i64, i64) {
    (interval_ms.abs_diff(bar_ms).try_into().unwrap_or(i64::MAX), interval_ms)
}

/// What [`pick_pairs`] found: each picked pair with what it books by, and the lines refusing each quote it found none
/// for.
type Picked = (Vec<(DataPlanConversion, ConversionSeries)>, Vec<String>);

/// **The pair the run picks for each of `quotes`** ([`picked_quotes`]) among the series the store holds (`held`): a
/// `kind=bar` time-bar series of one of the quote's venues, with no lane, no market and no group, whose symbol is
/// QUOTE+LEDGER or LEDGER+QUOTE (`AccountPerQuoteLeg::of_pair_name`), tried venue by venue in [`pick_order`] and read
/// and judged as a row's pair is ([`judged_bars`]); the first that passes books the quote. A quote none passes for is
/// a line per venue naming both pairs, with what each one tried lacks.
///
/// # Errors
/// The ledger's refusal, and a read that failed.
fn pick_pairs(
    profile: &ProfileBacktest,
    store: &(dyn HistoryStore + Send + Sync),
    held: &[SeriesId],
    quotes: &[(String, Vec<String>)],
) -> Result<Picked, HarnessError> {
    let ledger = resolve_ledger_currency(profile.account.account_currency.as_deref())?;
    let bar_ms = pair_bar_ms(profile);
    let (mut picked, mut missing) = (Vec::new(), Vec::new());
    for (quote, venues) in quotes {
        let mut candidates: Vec<(usize, DataPlanConversion)> = held
            .iter()
            .filter(|id| {
                id.kind == StoreKindId::Bar
                    && id.group.is_none()
                    && id.source.is_none()
                    && id.market.is_none()
            })
            .filter_map(|id| {
                let rank = venues.iter().position(|v| v == id.venue.word())?;
                let interval_ms = id.interval?.step_ms()?;
                let leg = AccountPerQuoteLeg::of_pair_name(&id.symbol, quote, ledger)?;
                let par_where_missing = false;
                let id = id.clone();
                let quote_currency = quote.clone();
                Some((
                    rank,
                    DataPlanConversion { quote_currency, id, interval_ms, leg, par_where_missing },
                ))
            })
            .collect();
        candidates
            .sort_by_cached_key(|(rank, c)| (*rank, pick_order(c.interval_ms, bar_ms), c.spec()));
        let mut lacks: Vec<String> = Vec::new();
        let mut found = None;
        for (_, c) in candidates {
            match judged_bars(profile, store, &c)? {
                Ok(series) => {
                    found = Some((c, series));
                    break;
                }
                Err(lines) => lacks.extend(lines),
            }
        }
        if let Some(pair) = found {
            picked.push(pair);
            continue;
        }
        let range = profile.range()?;
        let window = render_window(range.start, range.end);
        for venue in venues {
            missing.push(format!(
                "{venue} holds neither {ledger}{quote} nor {quote}{ledger} as a bar series covering this run's \
                 window {window}, the pair a run books a {quote} quote through when account.conversion names \
                 none (decision 0243, amended 2026-12-21): import one, or name a pair as \
                 account.conversion.{quote} = \"<series>\""
            ));
        }
        missing.extend(lacks);
    }
    Ok((picked, missing))
}

/// **The pairs a run picks by itself for its foreign fiat quotes** (the module doc), as `load_conversions` picks them
/// over `held` (the series the store holds): what the run's ADDRESS records beside a row's pair and the USDT-USD
/// series [`usdt_usd_found`] finds (`vike-backtesthub`'s `collect_data_fingerprint`), so a later import is not hidden
/// by a stored result. A quote with no usable pair adds none: the run refuses it.
///
/// # Errors
/// [`resolve_conversions`]' refusals, the ledger's, and a pair's read that failed.
pub fn picked_conversions(
    profile: &ProfileBacktest,
    store: &(dyn HistoryStore + Send + Sync),
    held: &[SeriesId],
) -> Result<Vec<DataPlanConversion>, HarnessError> {
    let quotes = picked_quotes(profile, &resolve_conversions(profile)?)?;
    if quotes.is_empty() {
        return Ok(Vec::new());
    }
    Ok(pick_pairs(profile, store, held, &quotes)?.0.into_iter().map(|(c, _)| c).collect())
}

/// **The report's line for each pair the run picked by itself** (the module doc): `NoteBacktestData::ConversionPicked`
/// for each of `conversions` that no row names and that is no USDT on the dollar ledger (whose lines are
/// [`one_to_one_lines`]'). Nothing for every other run.
pub(crate) fn picked_lines(
    profile: &ProfileBacktest,
    conversions: &[ConversionSeries],
) -> Result<Vec<vike_analytics::record::DataWarning>, HarnessError> {
    let named = resolve_conversions(profile)?;
    let picked = conversions.iter().filter(|c| {
        !c.par_where_missing && !named.iter().any(|n| n.quote_currency == c.quote_currency.word())
    });
    let mut lines = Vec::new();
    for c in picked {
        let note = NoteBacktestData::ConversionPicked {
            quote: c.quote_currency.to_string(),
            ledger: resolve_ledger_currency(profile.account.account_currency.as_deref())?
                .to_string(),
            pair: c.pair.clone(),
        };
        lines.push(vike_analytics::record::DataWarning::of(&note));
    }
    Ok(lines)
}

/// **The report's lines for USDT on the dollar ledger** (the module doc): `NoteBacktestData::UsdtRateNotFound` when the run looked
/// for a USDT-USD series and the store holds none, and for each pair it converted at, the run's UTC days it had no
/// rate on and booked one-to-one (none when it had one every day). Nothing for every other run.
pub(crate) fn one_to_one_lines(
    profile: &ProfileBacktest,
    conversions: &[ConversionSeries],
) -> Result<Vec<vike_analytics::record::DataWarning>, HarnessError> {
    let usdt = conversions.iter().find(|c| c.quote_currency == Asset::USDT && c.par_where_missing);
    let Some(pair) = usdt else {
        let looked = finds_usdt_by_itself(profile, &resolve_conversions(profile)?)?;
        return Ok(if looked {
            vec![vike_analytics::record::DataWarning::of(&NoteBacktestData::UsdtRateNotFound)]
        } else {
            Vec::new()
        });
    };
    let range = profile.range()?;
    let (Some(start), Some(end)) = (range.start, range.end) else {
        let note = NoteBacktestData::UsdtParAlways { pair: pair.pair.clone() };
        return Ok(vec![vike_analytics::record::DataWarning::of(&note)]);
    };
    use vike_model::MS_PER_DAY;
    let day = |ms: i64| {
        vike_model::time::epoch_ms_to_utc_timestamp(ms).get(..10).unwrap_or_default().to_string()
    };
    // The run's UTC days whose opening rate is one-to-one, as ranges of consecutive days.
    let mut spans: Vec<(i64, i64)> = Vec::new();
    let mut d = start.div_euclid(MS_PER_DAY) * MS_PER_DAY;
    while d <= end {
        if pair.par_at(d.max(start)) {
            match spans.last_mut() {
                Some(last) if last.1 + MS_PER_DAY == d => last.1 = d,
                _ => spans.push((d, d)),
            }
        }
        d += MS_PER_DAY;
    }
    if spans.is_empty() {
        return Ok(Vec::new());
    }
    let days: i64 = spans.iter().map(|(a, b)| (b - a) / MS_PER_DAY + 1).sum();
    let listed: Vec<String> = spans
        .iter()
        .map(|&(a, b)| if a == b { day(a) } else { format!("{} to {}", day(a), day(b)) })
        .collect();
    let note =
        NoteBacktestData::UsdtParDays { pair: pair.pair.clone(), days, listed: listed.join(", ") };
    Ok(vec![vike_analytics::record::DataWarning::of(&note)])
}

impl DataPlanConversion {
    /// The series read, in the input grammar.
    pub fn spec(&self) -> String {
        series_spec(&self.id)
    }

    /// The start of the window the pair is judged over: one of its bars before the run's.
    pub(super) fn judged_from(&self, run_start: Option<i64>) -> Option<i64> {
        run_start.map(|s| s.saturating_sub(self.interval_ms))
    }
}

/// The run's bar length, by whose last close a pair is read as an input is (`super::inputs`'s `read_end`):
/// `data.interval`'s on the bar lane, none that does not parse, 0 on the tick lane.
fn pair_bar_ms(profile: &ProfileBacktest) -> i64 {
    match profile.data.kind {
        ReplayKind::Bar => {
            vike_marketdata::interval::interval_ms(&profile.data.interval).unwrap_or(0)
        }
        ReplayKind::Tick => 0,
    }
}

/// The window pair `c` is read over: from one of its bars before `range`, to its last bar that closes by the run's
/// last bar's close (`bar_ms`, [`read_end`]).
fn pair_window(c: &DataPlanConversion, range: TimestampRange, bar_ms: i64) -> TimestampRange {
    TimestampRange {
        start: c.judged_from(range.start),
        end: read_end(range.end, bar_ms, c.interval_ms),
    }
}

/// The reads [`load_conversions`] makes that wait on nothing read before them, named ahead (`super::planned_reads`):
/// `ListSeries` when the run looks for a pair itself (its USDT rate, or a foreign fiat quote's pair), then each pair a
/// row names. A pair `ListSeries` finds is not known before it answers, and is read by its verb alone.
pub(super) fn conversion_reads(profile: &ProfileBacktest) -> Vec<PlannedRead> {
    let (Ok(named), Ok(range)) = (resolve_conversions(profile), profile.range()) else {
        return Vec::new();
    };
    let mut reads = Vec::new();
    if finds_usdt_by_itself(profile, &named).unwrap_or(false)
        || picked_quotes(profile, &named).is_ok_and(|q| !q.is_empty())
    {
        reads.push(PlannedRead::ListSeries);
    }
    let bar_ms = pair_bar_ms(profile);
    reads.extend(named.iter().filter_map(|c| series_read(&c.id, pair_window(c, range, bar_ms))));
    reads
}

/// The series the store holds, when the run looks for a pair itself (`usdt`, or a quote of `picks`); none else, read
/// nothing. A store that cannot list them finds no USDT rate (the run books 1:1 and says so), and refuses a run
/// that looks for another quote's pair, in words.
fn held_series(
    store: &(dyn HistoryStore + Send + Sync),
    usdt: bool,
    picks: &[(String, Vec<String>)],
) -> Result<Vec<SeriesId>, HarnessError> {
    if !usdt && picks.is_empty() {
        return Ok(Vec::new());
    }
    // Every series and every `source=` lane the store holds (its inventory names no lane).
    match store.list_series() {
        Ok(held) => Ok(held),
        Err(_) if picks.is_empty() => Ok(Vec::new()),
        Err(e) => {
            let quotes: Vec<&str> = picks.iter().map(|(q, _)| q.as_str()).collect();
            let words = format!(
                "the store could not list its series, so the conversion pair of {} could not be looked \
                 for: {e}. Nothing ran.",
                quotes.join(", ")
            );
            Err(HarnessError::store_read(&e, words))
        }
    }
}

/// **Pair `c` read over the run's window and judged** (the module doc's "The read"): what the simulator books it by,
/// its bars in time order (the symbols it books are named once the run's are known, `book_conversions`), or the
/// lines that refuse it (a quote no `Asset` holds; a hole, but a USDT pair on the dollar ledger's; a close that is
/// no price).
///
/// # Errors
/// The range's and the tolerance's refusals, and [`HarnessError::Data`] for a read that failed.
fn judged_bars(
    profile: &ProfileBacktest,
    store: &(dyn HistoryStore + Send + Sync),
    c: &DataPlanConversion,
) -> Result<Result<ConversionSeries, Vec<String>>, HarnessError> {
    let quote = &c.quote_currency;
    // the code as a value, read once here; a row's key no `Asset` holds was refused by `resolve_conversions`
    let Some(quote_currency) = vike_model::currency_asset(quote) else {
        return Ok(Err(vec![format!(
            "conversion pair of {quote} {:?}: {quote} is no currency code an account books",
            c.spec()
        )]));
    };
    let range = profile.range()?;
    let tolerance = hole_tolerance(profile)?;
    let window = pair_window(c, range, pair_bar_ms(profile));
    let mut bars = read_series(store, &c.id, window).map_err(|e| {
        let words = format!(
            "the conversion pair of {quote} ({}) could not be read: {e}. Nothing ran.",
            c.spec()
        );
        HarnessError::store_read(&e, words)
    })?;
    bars.sort_by_key(|b| b.timestamp);
    let head = format!("conversion pair of {quote} {:?} (account.conversion.{quote})", c.spec());
    let kept = &profile.kept.rows;
    // The one exception (the module doc): a USDT pair on the dollar ledger books every moment it has no rate
    // one-to-one, so nothing it lacks is a hole.
    if !c.par_where_missing {
        let (spans, calendar) =
            holes(&bars, &c.id, kept, c.interval_ms, window.start, range.end, tolerance);
        if !spans.is_empty() {
            let place = format!("account.conversion.{quote}");
            let lines = uncovered_lines(&head, &c.id, &spans, calendar, kept, (place.as_str(), ""));
            return Ok(Err(lines));
        }
    }
    if let Some(bar) = bars.iter().find(|b| AccountPerQuote::of_mid(c.leg, b.close).is_err()) {
        return Ok(Err(vec![format!(
            "{head}: its bar at {} closes at {}, which is no price and so no rate",
            vike_model::time::epoch_ms_to_utc_timestamp(bar.timestamp),
            bar.close
        )]));
    }
    Ok(Ok(ConversionSeries {
        quote_currency,
        pair: c.spec(),
        leg: c.leg,
        interval_ms: c.interval_ms,
        bars: std::sync::Arc::new(bars),
        symbols: Vec::new(),
        par_where_missing: c.par_where_missing,
    }))
}

/// **Read and judge every conversion pair of a run, before its price lane is read**, into what the
/// simulator's booking reads (`vike_simulator::StrategyEngineConfig::conversions`): each row the profile names,
/// and, with no setting, the store's USDT-USD series for a USDT quote on the dollar ledger and the pair picked on its
/// symbol's venue for each other foreign fiat quote (the module doc). None for a profile that names none and needs
/// none.
///
/// # Errors
/// [`resolve_conversions`]' refusals; [`HarnessError::Data`] for a read that failed, for every pair
/// the store does not cover over the window (but a USDT pair on the dollar ledger) or that holds a close that is
/// no price (all of them in one sentence, each with its way out), and for a foreign fiat quote whose venue holds no
/// usable pair (the ledger guard's sentence, each missing pair named).
pub(crate) fn load_conversions(
    profile: &ProfileBacktest,
    store: &(dyn HistoryStore + Send + Sync),
) -> Result<Vec<ConversionSeries>, HarnessError> {
    let mut conversions = resolve_conversions(profile)?;
    let usdt = finds_usdt_by_itself(profile, &conversions)?;
    let picks = picked_quotes(profile, &conversions)?;
    let held = held_series(store, usdt, &picks)?;
    if usdt {
        conversions.extend(usdt_usd_found(profile, &held)?);
    }
    if conversions.is_empty() && picks.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(conversions.len() + picks.len());
    let mut refused: Vec<String> = Vec::new();
    for c in conversions {
        match judged_bars(profile, store, &c)? {
            Ok(series) => out.push(series),
            Err(lines) => refused.extend(lines),
        }
    }
    if !refused.is_empty() {
        return Err(HarnessError::Data(format!(
            "account.conversion names a conversion pair the store does not cover over this run's \
             window, so the run is refused before any price was read. Nothing ran.\n{}",
            refused.join("\n")
        )));
    }
    let (picked, missing) = pick_pairs(profile, store, &held, &picks)?;
    out.extend(picked.into_iter().map(|(_, series)| series));
    if !missing.is_empty() {
        // The ledger guard's own sentence over the symbols no pair books, as the run's guard says it where no pair
        // can be picked (`crate::run::refuse_off_ledger_series`), then each missing pair by name.
        let booked: Vec<String> = out.iter().map(|c| c.quote_currency.to_string()).collect();
        let series = profile.data.resolved_series();
        let unbooked = series
            .iter()
            .map(|s| (s.venue.as_str(), s.symbol.as_str()))
            .filter(|(v, s)| quoted_in(&profile.kept, v, s, &booked).is_none());
        let words = crate::run::refuse_off_ledger_series(profile, unbooked)
            .err()
            .map(|e| e.message())
            .into_iter()
            .chain(missing);
        return Err(HarnessError::Data(words.collect::<Vec<_>>().join("\n")));
    }
    Ok(out)
}

/// **Which of `quotes` (the currencies a pair books: [`conversion_quotes`]) `symbol` on `venue` is quoted in**,
/// or `None`: the ONE rule for which conversion books a symbol (decision 0243 phase 2). The fiat currency the
/// ledger guard reads for it (`KeptRows::fiat_quote`, `vike_catalog::kept_fiat_quote`: its KEPT row's quote, an
/// ibkr canonical's currency field (`USD.JPY.IDEALPRO` is JPY), else its name's: `USDJPY`, `EUR_JPY`,
/// `CS.D.GBPJPY.CFD.IP`), so the pair the guard's refusal names is the pair that books it; a broker's symbol of no
/// known currency, and a row quoted in a minor unit (`vike_model::FiatQuote::Unknown`, `Minor`), is booked by none.
/// Else a named code its name ENDS in, read on
/// its first `.`-token with `-`, `/` and `_` dropped (`BTCUSDT`, `BTC-USDT`, `BTCUSDT.P`, `HYPE/USDC`), which is
/// how a stablecoin quote is told: only against a code the profile named, so a currency nobody named is never
/// guessed (a name that states no quote keeps the crypto convention, the ledger's own unit).
pub(crate) fn quoted_in<'a>(
    kept: &crate::run::KeptRows,
    venue: &str,
    symbol: &str,
    quotes: &'a [String],
) -> Option<&'a str> {
    if quotes.is_empty() {
        return None;
    }
    let named = |code: &str| quotes.iter().find(|q| vike_model::same_currency(q, code));
    match kept.fiat_quote(venue, symbol) {
        Some(vike_model::FiatQuote::Code(fiat)) => return named(fiat).map(String::as_str),
        Some(vike_model::FiatQuote::Unknown | vike_model::FiatQuote::Minor(_)) => return None,
        None => {}
    }
    let head = symbol.trim().split('.').next().unwrap_or_default();
    let name: String = head
        .chars()
        .filter(|c| !matches!(c, '-' | '/' | '_'))
        .collect::<String>()
        .to_ascii_uppercase();
    quotes
        .iter()
        .find(|q| name.len() > q.len() && name.ends_with(q.to_ascii_uppercase().as_str()))
        .map(String::as_str)
}

/// **The quote currencies a pair books in this run**: each a profile names a conversion pair for (upper-case,
/// `resolve_conversions`), then each the run picks a pair for itself ([`picked_quotes`]: the pick is made, or the run
/// refused, by [`load_conversions`]), after refusing in words, before anything is read, a symbol one of them would book
/// but the booking does not value: a symbol bought for CASH on a venue that is not crypto-native, a cash purchase of a
/// foreign stock (decision 0243, item 4), which debits its principal in the foreign currency, the
/// per-asset ledger decision 0183 leaves to its own reopener. A margined one
/// (`account.margin_mode = "Cross"`) converts, and so does a crypto pair bought for cash in a stablecoin
/// (the owner's amendment of decision 0243). A row no symbol of the run is quoted in is refused too.
///
/// # Errors
/// [`resolve_conversions`]' refusals and the ledger's; [`HarnessError::Data`] naming the cash symbol or the idle row.
pub(crate) fn conversion_quotes(profile: &ProfileBacktest) -> Result<Vec<String>, HarnessError> {
    let named = resolve_conversions(profile)?;
    let rows = named.len();
    let mut quotes: Vec<String> = named.iter().map(|c| c.quote_currency.clone()).collect();
    quotes.extend(picked_quotes(profile, &named)?.into_iter().map(|(quote, _)| quote));
    if quotes.is_empty() {
        return Ok(quotes);
    }
    let series = profile.data.resolved_series();
    let cash = crate::run::profile::cash_symbols(profile.account.margin_mode, &series)?;
    for s in series.iter().filter(|s| cash.contains(&s.leg_name())) {
        let Some(quote) = quoted_in(&profile.kept, &s.venue, &s.symbol, &quotes) else { continue };
        if !vike_model::Venue::from_word(&s.venue)
            .is_some_and(vike_venues::session::is_crypto_native)
        {
            // A picked pair has no row to drop.
            let row = if quotes[..rows].iter().any(|q| q == quote) {
                format!(" and drop account.conversion.{quote}")
            } else {
                String::new()
            };
            return Err(HarnessError::Data(format!(
                "{} on {} is bought for cash and quoted in {quote}: a cash purchase of a foreign stock \
                 debits its principal in {quote}, a per-asset ledger the simulator does not keep \
                 (decision 0243, item 4), so the run is refused. Nothing ran. Trade it on margin \
                 (account.margin_mode = \"Cross\"), where its money converts, or state the ledger in \
                 {quote} (account.account_currency = \"{quote}\"){row}",
                s.symbol, s.venue
            )));
        }
    }
    // A row no symbol is quoted in converts nothing, and a misnamed one would leave the symbol it was
    // meant for at par: refused, as an `[inputs]` row naming no input is.
    let books = |q: &str| {
        series.iter().any(|s| quoted_in(&profile.kept, &s.venue, &s.symbol, &quotes) == Some(q))
    };
    let idle: Vec<&str> = quotes[..rows].iter().map(String::as_str).filter(|q| !books(q)).collect();
    if !idle.is_empty() {
        return Err(HarnessError::Data(format!(
            "account.conversion names a pair for {}, and no symbol of this run is quoted in it (a name \
             states its fiat quote, or ends in a code the table names: BTCUSDT in USDT), so the pair \
             would convert nothing. Nothing ran. Drop the row, or key it by the quote currency of the \
             symbol it is for",
            idle.join(", ")
        )));
    }
    Ok(quotes)
}

/// Whether one of `conversions` BOOKS `symbol` ([`ConversionSeries::symbols`]): what the ledger guard of
/// a door handed the pairs leaves out (the tick replay, a run over held bars).
pub(crate) fn books(conversions: &[ConversionSeries], symbol: &str) -> bool {
    conversions.iter().any(|c| c.symbols.iter().any(|s| s == symbol))
}

/// **Say which of the run's symbols each loaded pair BOOKS** ([`ConversionSeries::symbols`], by
/// [`quoted_in`]): the step that hands the simulator its booking (decision 0243 phase 2). A coin ledger
/// (`coin`: the run holds a coin-margined contract, whose money is the settle coin) converts nothing and
/// is refused in words. Every pair books a symbol: an idle row was refused before anything was read
/// (`conversion_quotes`).
///
/// # Errors
/// [`HarnessError::Data`] for a coin ledger that names a pair.
pub(crate) fn book_conversions(
    profile: &ProfileBacktest,
    conversions: &mut [ConversionSeries],
    coin: bool,
) -> Result<(), HarnessError> {
    if conversions.is_empty() {
        return Ok(());
    }
    if coin {
        return Err(HarnessError::Data(
            "account.conversion names a conversion pair, and this run holds a coin-margined contract: \
             its money is the settle coin, which converts nothing (decision 0258). Nothing ran. Drop \
             account.conversion, or backtest the linear symbols in a run of their own"
                .to_string(),
        ));
    }
    let quotes: Vec<String> = conversions.iter().map(|c| c.quote_currency.to_string()).collect();
    for s in profile.data.resolved_series() {
        let Some(quote) = quoted_in(&profile.kept, &s.venue, &s.symbol, &quotes) else { continue };
        if let Some(c) = conversions.iter_mut().find(|c| c.quote_currency.word() == quote) {
            // the simulator books a run's SLOT, a series naming its account by its leg's name
            c.symbols.push(s.leg_name());
        }
    }
    Ok(())
}

/// Refuse a profile that names a conversion pair (`rows` is its `account.conversion`) at a door that
/// was handed none to book: `door` names it (a run over held bars whose caller loaded no pair). A
/// profile that names none passes.
///
/// # Errors
/// [`HarnessError::Data`], naming the quote currencies and the door that does load them.
pub fn refuse_unplanned_conversions(
    rows: &BTreeMap<String, String>,
    door: &str,
) -> Result<(), HarnessError> {
    if rows.is_empty() {
        return Ok(());
    }
    let quotes: Vec<&str> = rows.keys().map(String::as_str).collect();
    Err(HarnessError::Data(format!(
        "{door} does not load the conversion pairs account.conversion names ({}), so it would book \
         each quote as the ledger's own money (decision 0243). Nothing ran. A profile backtest and a \
         walk-forward plan, read and check each pair before they start",
        quotes.join(", ")
    )))
}

#[cfg(test)]
#[path = "conversion_tests.rs"]
mod conversion_tests;

#[cfg(test)]
#[path = "conversion_picked_tests.rs"]
mod conversion_picked_tests;
