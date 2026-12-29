// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the MPL
// was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.
// Derived from "random" by SoftKill21, https://www.tradingview.com/script/FEJvYRkw/
// The original's notice: © SoftKill21
// Changed: rewritten by hand in Rust for vike.

//! Long only, on Heikin-Ashi candles of the chart's own bars: long all of the account's worth when the candle's close is above
//! its open and above the last candle's high, which itself rose above the one before; closed when the candle's close is
//! below its open and below the last candle's low. Orders fill at the next open, at the real price. 0.1% commission; starts
//! with 1,000.
//!
//! The candles are the rule's Heikin-Ashi ticker (`vike_indicators::strategy_kit::HeikinAshiCandles`): every price on the symbol's tick, candles from
//! the rule's first bar.
//!
//! ```toml
//! [strategy]
//! runs_on = "paper"
//!
//! [run]
//! bound_exits = true
//!
//! [params.size]
//! type = "size"
//! default = { percent_of_equity = 100.0 }
//! ```

use vike_indicators::strategy_kit::HeikinAshiCandles;
use vike_marketdata::Bar;
use vike_model::Commission;
use vike_model::OrderSide::Long;
use vike_model::params::Params;
use vike_tactics::{Rule, RuleDefaults, Tactics};

struct S {
    candles: HeikinAshiCandles,
    /// The last two candles' highs, newest first, and the last one's low.
    highs: [f64; 2],
    low: f64,
}

pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(S { candles: HeikinAshiCandles::default(), highs: [f64::NAN; 2], low: f64::NAN })
}

impl Rule for S {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults { commission: Commission::percent(0.1), ..RuleDefaults::PLAIN }
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        let sizing = strategy.sizing();
        let size = strategy.size();
        let Bar { open, high, low, close, .. } = self.candles.next(bar, strategy.tick());
        let [high1, high2] = self.highs;
        if close > high1 && close > open && high1 > high2 {
            strategy.entry(Long).size(sizing.order_units_for(size, bar.close));
        }
        if close < open && close < self.low {
            strategy.close(Long);
        }
        self.highs = [high, high1];
        self.low = low;
    }
}
