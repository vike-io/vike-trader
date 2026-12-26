//! The R7 replay driver: `replay_bars` pushes a bar list through the live ingest lane.

use vike_marketdata::interval::BarInterval;
use vike_marketdata::{Bar, Symbol};

/// The BacktestDataClient (plan R7): replay a bar list through the SAME lossless ingest
/// lane a live feed uses. The core fills + strategy-steps each close deterministically.
///
/// Takes the lane itself rather than the core handle it came from. That is the whole of what this
/// function ever used (`CoreHandle::bar_sender()` is a cheap `Clone` of exactly this sender), and
/// [`vike_execution::BarSender`] is the producer-side type venue bridges already hold — so the R7 replay
/// driver no longer names a `vike_core` type, which is what lets vike-backtest keep vike-core as a
/// DEV-dependency instead of a real one (see this crate's Cargo.toml). Live callers pass
/// `&handle.bar_sender()`; a test may equally pass the `vike_execution::event_channel()` twin's sender. The symbol
/// is interned once, here, the interval comes typed (the caller reads its word, `BarInterval::from_word`), and every
/// bar's message carries the typed key (`vike_model::SeriesKey`).
///
/// # Panics
/// When the core behind `sender` is gone.
pub fn replay_bars(
    sender: &vike_execution::BarSender,
    venue: vike_model::Venue,
    symbol: &str,
    interval: BarInterval,
    bars: &[Bar],
) {
    let symbol = Symbol::new(symbol);
    for bar in bars {
        sender
            .close(vike_execution::BarUpdate {
                venue,
                symbol,
                interval,
                bar: bar.clone(),
                sides: None,
                lane: vike_execution::SeriesLaneNo::NONE,
            })
            .expect("core alive during replay");
    }
}
