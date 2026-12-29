//! A vector run's signals as the kernel reads them: one SIDE a bar (`vike_backtest_vectorized::VectorBacktestEngine::run_sized`).
//!
//! A [`Signal`] means here what it means under `vike_tactics::signal::SignalRule`, the event form of the same
//! strategy: `Long` and `Short` enter or reverse, `Close` flattens, `Hold` decides nothing. The kernel judges each
//! against the position that stands (the side already held decides nothing), so this module only spells the four
//! words as the four cells and holds the answer to one a bar.

use vike_tactics::signal::Signal;

use crate::HarnessError;
use crate::run::refusals::RefusalBacktestProfile;

/// One signal's cell: above zero long, below zero short, zero close all, `NaN` nothing.
fn side_of(signal: Signal) -> f64 {
    match signal {
        Signal::Long => 1.0,
        Signal::Short => -1.0,
        Signal::Close => 0.0,
        Signal::Hold => f64::NAN,
    }
}

/// `signals` (what `file`'s vector export answered) as the kernel's sides, one a bar of the run's `bars`.
///
/// # Errors
/// Another number of signals than bars: a signal a bar is the export's whole contract, and a shorter or longer answer
/// would decide other bars than the strategy meant.
pub(crate) fn sides_of(
    file: &str,
    signals: &[Signal],
    bars: usize,
) -> Result<Vec<f64>, HarnessError> {
    if signals.len() != bars {
        let (file, given) = (file.to_string(), signals.len());
        return Err(RefusalBacktestProfile::RunEngineVectorSignals { file, given, bars }.into());
    }
    Ok(signals.iter().copied().map(side_of).collect())
}

#[cfg(test)]
#[path = "signals_tests.rs"]
mod signals_tests;
