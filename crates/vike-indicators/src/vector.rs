//! Whole-history calls that write into a column the caller keeps: `vector::sma(&closes, 20.0, &mut out)`.
//!
//! One function per indicator, over a slice of closes or of bars ([`crate::Close`]). `out` is
//! cleared and refilled and keeps its allocation, so a caller that runs a history again pays for no
//! fresh memory: a fresh column of 250,000 values cost, in one measurement, three times the two
//! averages written into it (`docs/benchmarks/backtestscore.md`'s 2026-12-24 section). The numbers
//! are the streaming indicator's, bit for bit, and a `length` its registry row would not accept is a
//! [`crate::IndicatorParamError`].

use crate::{Close, IndicatorParamError};

/// Simple moving average over `length` values (registry range `1..=1000`) into `out`: one value per
/// element of `source`, `NaN` for the first `length - 1`. The same numbers as
/// [`crate::indicators::Sma`] stepped over `source`.
#[inline]
pub fn sma<T: Close>(
    source: &[T],
    length: f64,
    out: &mut Vec<f64>,
) -> Result<(), IndicatorParamError> {
    crate::typed::checked("sma", &[length])?;
    crate::roll::sma_run(source, length.round() as usize, T::close, out);
    Ok(())
}

/// Exponential moving average over `length` values (registry range `1..=1000`) into `out`, smoothing
/// `2 / (length + 1)`, seeded with the mean of the first `length`: one value per element of `source`,
/// `NaN` for the first `length - 1`. The same numbers as [`crate::indicators::Ema`] stepped over
/// `source`.
#[inline]
pub fn ema<T: Close>(
    source: &[T],
    length: f64,
    out: &mut Vec<f64>,
) -> Result<(), IndicatorParamError> {
    crate::typed::checked("ema", &[length])?;
    crate::roll::ema_run(crate::roll::EmaCore::new(length.round() as usize), source, T::close, out);
    Ok(())
}
