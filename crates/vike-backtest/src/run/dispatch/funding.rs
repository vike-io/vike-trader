//! The stored market funding series turned into what a run reads: the engine's charges
//! ([`funding_charges`], applied by `vike_simulator::StrategyEngineConfig::funding_schedule`) and the
//! coverage holes a report names ([`funding_gaps`]). Pure: the store read is
//! `super::attach_funding_series`'s. A strategy reads the rates as a `perp_metrics` input (decision
//! 0328), never off its bars.
//!
//! **The schedule is the stored series' own timestamps, never a fixed interval.** A venue settles
//! each symbol on its own cadence (binance USDⓈ-M 4h, 8h or 1h by symbol and 1h at the rate cap,
//! bybit 8h, 4h or 1h, okx 1h to 8h, hyperliquid 1h) and re-cadences symbols over time; the history
//! lists every settlement, so a point IS a funding instant and nothing here assumes a spacing.

use vike_marketdata::FundingRatePoint;

use crate::run::data_notes::NoteBacktestData;

/// How a venue's stored funding point is owed, which decides how the run charges it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FundingAccrual {
    /// SETTLED at the point's timestamp on the position held at that instant (binance, bybit, okx,
    /// aster, hyperliquid): a position opened a second after pays nothing, one closed a second after
    /// pays the whole rate.
    AtSettlement,
    /// ACCRUED continuously over the `period_ms` ENDING at the point's timestamp, owed pro rata by
    /// whatever was held during it (deribit: `crates/bridges/deribit/src/history.rs`'s `FundingRateSourceDeribit`
    /// publishes the hour ending at each point). Charged in [`ACCRUAL_SLICE_MS`] slices.
    Continuous {
        /// How long one stored point accrues over.
        period_ms: i64,
    },
}

impl FundingAccrual {
    /// The accrual of `venue`'s stored funding series: the venue's row
    /// (`vike_venues::venue_history_facts::funding_history_for`'s `accrual_period_ms`, which the bridge's own
    /// history source reads too). Deribit is the one continuous venue, over the hour ending at each point.
    #[must_use]
    pub fn of_venue(venue: &str) -> Self {
        let accrual = vike_model::Venue::from_word(venue).and_then(|v| {
            vike_venues::venue_history_facts::funding_history_for(v).accrual_period_ms
        });
        match accrual {
            Some(period_ms) => FundingAccrual::Continuous { period_ms },
            None => FundingAccrual::AtSettlement,
        }
    }
}

/// Does `symbol` on `venue` name a PERPETUAL, by the spelling that venue's funding-history source
/// accepts (each refuses every other name before asking the venue): decision 0290's user name, `.P`
/// (`vike_venues::split_perp`) on every venue that publishes a funding history this tree reads
/// (`vike_venues::venue_history_facts::funding_history_for`'s `publishes_history`: binance, bybit, aster, okx, deribit,
/// hyperliquid; `BTCUSDT.P` is okx's `BTC-USDT-SWAP`, `BTCUSD.P` deribit's `BTC-PERPETUAL`, `XYZ:TSLAUSDC.P` a
/// hyperliquid builder-dex perpetual; a bare name is a spot pair). `false` on every other venue. It decides no charge
/// (that is `attaches_funding`); a report's funding words and the no-history line read it.
#[must_use]
pub fn names_a_perpetual(venue: &str, symbol: &str) -> bool {
    vike_model::Venue::from_word(venue)
        .is_some_and(|v| vike_venues::venue_history_facts::funding_history_for(v).publishes_history)
        && vike_venues::split_perp(symbol).1
}

/// Does a run read its series' stored funding: only when `attach_funding` (the `run.attach_funding`
/// key) is `true`, then for every series. ABSENT is OFF for every product (the owner's ruling of
/// 2026-11-21, decision 0063's amendment of that day; it meant ON for a perpetual before). The ONE home of
/// the rule: the run's read (`super::funding_for_series`, both doors), the data plan
/// (`ProfileBacktestRun::attaches_funding`) and the report's words all call it.
#[must_use]
pub(crate) fn attaches_funding(attach_funding: Option<bool>) -> bool {
    attach_funding == Some(true)
}

/// The slice a continuous accrual is cut into: one minute. A position held for part of an hour pays
/// that part to the minute, and a run on bars of a minute or coarser charges each bar the slices
/// that ended inside it.
pub(crate) const ACCRUAL_SLICE_MS: i64 = 60_000;

/// The engine's charges for one stored series of `(ts, rate, mark)` points, ascending: a settlement
/// venue's points as they are, a continuous venue's each cut into `period / ACCRUAL_SLICE_MS` equal
/// slices ending one slice apart up to the point's timestamp, each carrying the point's mark.
#[must_use]
pub(crate) fn funding_charges(
    points: &[(i64, f64, Option<f64>)],
    accrual: FundingAccrual,
) -> Vec<FundingRatePoint> {
    match accrual {
        FundingAccrual::AtSettlement => points
            .iter()
            .map(|&(ts_ms, rate, mark)| FundingRatePoint {
                timestamp_ms: ts_ms,
                rate,
                premium: None,
                mark,
            })
            .collect(),
        FundingAccrual::Continuous { period_ms } => {
            let n = (period_ms / ACCRUAL_SLICE_MS).max(1);
            let slice = period_ms / n;
            points
                .iter()
                .flat_map(|&(ts, rate, mark)| {
                    (1..=n).map(move |k| FundingRatePoint {
                        timestamp_ms: ts - period_ms + k * slice,
                        rate: rate / n as f64,
                        premium: None,
                        mark,
                    })
                })
                .collect()
        }
    }
}

/// The holes in a stored funding series over the run's window `[from, to]`, as report lines: an
/// interior spacing more than one and a half times the WIDER of its neighbouring spacings, and a
/// leading or trailing stretch more than one and a half times the first or last spacing. The
/// yardstick is the series' own local spacing, never a fixed interval, so a symbol re-cadenced from
/// 8h to 4h (or capped down to 1h) is not a hole, and a missing settlement on any schedule is. A hole
/// is charged nothing, so a run must say it has one. Empty when the series has fewer than two points
/// (no spacing to measure) or none is found. The rule is `vike_execution::funding_gap`, the live
/// catch-up's too.
#[must_use]
pub(crate) fn funding_gaps(
    symbol: &str,
    ts: &[i64],
    from: i64,
    to: i64,
) -> Vec<vike_analytics::record::DataWarning> {
    if ts.len() < 2 {
        return Vec::new();
    }
    let sp: Vec<i64> = ts.windows(2).map(|w| w[1] - w[0]).collect();
    let hole = |gap: i64, before: i64, after: i64| {
        vike_execution::funding_gap(gap, before, after).is_some()
    };
    let hours = |ms: i64| ms as f64 / vike_model::MS_PER_HOUR_F64;
    let interior: Vec<usize> = (0..sp.len())
        .filter(|&i| {
            let previous = if i > 0 { sp[i - 1] } else { 0 };
            hole(sp[i], previous, sp.get(i + 1).copied().unwrap_or(0))
        })
        .collect();
    let mut out = Vec::new();
    if let Some(&i) = interior.iter().max_by_key(|&&i| sp[i]) {
        let (gaps, widest, after) = (interior.len(), hours(sp[i]), ts[i]);
        let symbol = symbol.to_string();
        out.push(vike_analytics::record::DataWarning::of(&NoteBacktestData::FundingGaps {
            symbol,
            gaps,
            widest,
            after,
        }));
    }
    let (first, last) = (ts[0], ts[ts.len() - 1]);
    if hole(first - from, 0, sp[0]) {
        let (symbol, hours) = (symbol.to_string(), hours(first - from));
        out.push(vike_analytics::record::DataWarning::of(&NoteBacktestData::FundingStartsLate {
            symbol,
            hours,
            first,
        }));
    }
    if hole(to - last, sp[sp.len() - 1], 0) {
        let (symbol, hours) = (symbol.to_string(), hours(to - last));
        out.push(vike_analytics::record::DataWarning::of(&NoteBacktestData::FundingEndsEarly {
            symbol,
            hours,
            last,
        }));
    }
    out
}

#[cfg(test)]
#[path = "funding_tests.rs"]
mod funding_tests;
