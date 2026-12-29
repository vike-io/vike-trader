// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 PineForge contributors
// The script states no licence of its own: the source repository's LICENSE and LEGAL.md put it under Apache-2.0.
// Source: https://github.com/pineforge-4pass/pineforge-corpus/blob/adef1c63e650163a57408bcf3c97e7d5ecd4f697/validation/vwap-bands-mean-reversion-2sigma-01/strategy.pine
// Changed: rewritten by hand in Rust for vike. See NOTICE in the strategies folder.

//! Long when the close crosses down through the band two standard deviations below the daily VWAP of the close, close when it
//! crosses back up through that VWAP.
//!
//! ```toml
//! [strategy]
//! runs_on = "paper"
//!
//! [params.size]
//! type = "size"
//! default = { percent_of_equity = 10 }
//! ```

use vike_indicators::indicators::Vwap;
use vike_indicators::indicators::VwapSource;
use vike_marketdata::Bar;
use vike_model::params::Params;
use vike_tactics::Rule;
use vike_tactics::signal::{Cross, Signal, SignalRule, SignalSource};

struct S {
    bands: DailyVwapBands,
    against_lower: Cross,
    against_vwap: Cross,
}

pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(SignalRule(S {
        bands: DailyVwapBands::new(2.0),
        against_lower: Cross::new(),
        against_vwap: Cross::new(),
    }))
}

impl SignalSource for S {
    fn signal(&mut self, bar: &Bar) -> Signal {
        let (vwap, _, lower) = self.bands.next(bar);
        let stretched = self.against_lower.step(bar.close, lower);
        let recovered = self.against_vwap.step(bar.close, vwap);
        match (stretched, recovered) {
            (Signal::Short, _) => Signal::Long,
            (_, Signal::Long) => Signal::Close,
            _ => Signal::Hold,
        }
    }
}

/// Vike's `Vwap` of the close, restarted on each UTC day, and bands `width` of its volume-weighted standard deviation
/// (`Vwap::deviation`) either side.
struct DailyVwapBands {
    width: f64,
    vwap: Vwap,
}

impl DailyVwapBands {
    fn new(width: f64) -> Self {
        DailyVwapBands { width, vwap: Vwap::default().with_source(VwapSource::Close) }
    }

    /// The VWAP, its upper band and its lower band after this bar.
    fn next(&mut self, bar: &Bar) -> (f64, f64, f64) {
        // The bars carry float noise such as 52772.445999999996 for the venue's 0.001 volume grid. On a day's first bar the VWAP is
        // the close but for rounding, so that noise alone can decide a cross against it.
        let volume = (bar.volume * 1000.0).round() / 1000.0;
        let vwap = self.vwap.next_ts_hlcv(bar.timestamp, bar.high, bar.low, bar.close, volume);
        let reach = self.vwap.deviation() * self.width;
        (vwap, vwap + reach, vwap - reach)
    }
}
