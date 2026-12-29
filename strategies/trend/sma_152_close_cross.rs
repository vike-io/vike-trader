// SPDX-License-Identifier: Apache-2.0
// © PineForge contributors 2026
// Source: https://github.com/pineforge-4pass/pineforge-corpus/blob/adef1c63e650163a57408bcf3c97e7d5ecd4f697/validation/ta-sma-152-close-cross-01/strategy.pine
// Changed: rewritten by hand in Rust for vike. See NOTICE in the strategies folder.

//! Long when close crosses up through SMA(152), short when it crosses down.
//!
//! ```toml
//! [strategy]
//! runs_on = "paper"
//!
//! [params.size]
//! type = "size"
//! default = { percent_of_equity = 10 }
//! ```

use vike_indicators::strategy_kit::IndicatorLine;
use vike_marketdata::Bar;
use vike_model::params::Params;
use vike_tactics::Rule;
use vike_tactics::signal::{Cross, Signal, SignalRule, SignalSource};

struct S {
    sma: IndicatorLine,
    cross: Cross,
}

pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(SignalRule(S { sma: IndicatorLine::new("sma", &[152.0]), cross: Cross::new() }))
}

impl SignalSource for S {
    fn signal(&mut self, bar: &Bar) -> Signal {
        let sma = self.sma.next(bar)[0];
        self.cross.step(bar.close, sma)
    }
}
