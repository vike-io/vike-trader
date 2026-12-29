// SPDX-License-Identifier: Apache-2.0
// © PineForge contributors 2026
// Source: https://github.com/pineforge-4pass/pineforge-corpus/blob/adef1c63e650163a57408bcf3c97e7d5ecd4f697/validation/ta-macd-histogram-reversal-01/strategy.pine
// Changed: rewritten by hand in Rust for vike. See NOTICE in the strategies folder.

//! Long when the MACD(12,26,9) line of the close crosses up through its signal line, short when it crosses down. The
//! histogram only draws that same crossing: the rule never reads it.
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
    macd: IndicatorLine,
    cross: Cross,
}

pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(SignalRule(S {
        macd: IndicatorLine::new("macd", &[12.0, 26.0, 9.0]),
        cross: Cross::new(),
    }))
}

impl SignalSource for S {
    fn signal(&mut self, bar: &Bar) -> Signal {
        // The `macd` row's lines are macd, signal, hist.
        let lines = self.macd.next(bar);
        self.cross.step(lines[0], lines[1])
    }
}
