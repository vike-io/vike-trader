//! The benchmark a bar run's report compares it against (the profile's `report.benchmark`, the portfolio-backtest plan's
//! decision 6г): its points read off the run's OWN bars before the run takes them ([`points_of`]), then aligned to the
//! record's equity points after it ([`attach`]), so `vike_analytics::results::TradingResults::from_record` states the
//! comparison (`vike_analytics::benchmark::benchmark_stats`). A run that names none reads and attaches nothing.

use std::ops::Deref;

use vike_analytics::TradingRecord;
use vike_analytics::benchmark::{benchmark_aligned, benchmark_points};
use vike_marketdata::Bar;

use crate::run::profile::BENCHMARK_BASKET;

/// The benchmark `of` names (the profile's `report.benchmark`) over `slots`, each slot's name and bars: every slot for
/// the basket, else the one slot (`ProfileBacktest::validate` refused a name the run has no slot of). `None` when `of`
/// is.
pub(super) fn points_of<B: Deref<Target = [Bar]>>(
    of: Option<&str>,
    slots: &[(String, B)],
) -> Option<(String, Vec<(i64, f64)>)> {
    let of = of?;
    let held: Vec<&[Bar]> = slots
        .iter()
        .filter(|(slot, _)| of == BENCHMARK_BASKET || slot == of)
        .map(|(_, bars)| &**bars)
        .collect();
    Some((of.to_string(), benchmark_points(&held)))
}

/// `record` with its benchmark curve (`TradingRecord::benchmark_curve`): `points` at each of its equity points,
/// starting at its first equity. A record that kept no equity stamps keeps none, and `None` attaches nothing.
pub(super) fn attach(record: &mut TradingRecord, points: Option<(String, Vec<(i64, f64)>)>) {
    let Some((of, points)) = points else { return };
    let start = record.equity_curve.first().copied().unwrap_or_default();
    record.benchmark_curve =
        benchmark_aligned(&points, &record.equity_timestamp, start).map(|curve| (of, curve));
}
