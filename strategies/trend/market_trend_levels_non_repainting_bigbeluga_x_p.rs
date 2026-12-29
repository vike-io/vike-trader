// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the MPL
// was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.
// Derived from the script by PineIndicators, https://www.tradingview.com/script/v0XszvRG/
// Changed: rewritten by hand in Rust for vike.
// The original states no licence: published on 2025-03-13, it is MPL-2.0 by the Terms of Use of the site that publishes it.

//! Long all of the account's worth when EMA(12) crosses up through EMA(25) while flat, closed when it crosses down; both fill at
//! the signal bar's close. 0.05% commission; starts with 100,000.
//!
//! The rule's seven filters are all off by default, and its other directions are inputs not taken. The levels it draws trade
//! nothing.
//!
//! ```toml
//! [strategy]
//! runs_on = "paper"
//! fill = "close"
//!
//! [run]
//! bound_exits = true
//!
//! [params.size]
//! type = "size"
//! default = { percent_of_equity = 100.0 }
//! ```

use vike_indicators::strategy_kit::IndicatorLine;
use vike_marketdata::Bar;
use vike_model::Commission;
use vike_model::OrderSide::Long;
use vike_model::params::Params;
use vike_tactics::signal::{Cross, Signal};
use vike_tactics::{Rule, RuleDefaults, Tactics};

struct S {
    fast: IndicatorLine,
    slow: IndicatorLine,
    cross: Cross,
}

pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(S {
        fast: IndicatorLine::new("ema", &[12.0]),
        slow: IndicatorLine::new("ema", &[25.0]),
        cross: Cross::new(),
    })
}

impl Rule for S {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults { commission: Commission::percent(0.05), ..RuleDefaults::PLAIN }
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        let sizing = strategy.sizing();
        let size = strategy.size();
        let fast = self.fast.next(bar)[0];
        let slow = self.slow.next(bar)[0];
        match self.cross.step(fast, slow) {
            Signal::Long if strategy.position() <= 0.0 => {
                strategy.entry(Long).size(sizing.order_units_for(size, bar.close));
            }
            Signal::Short if strategy.position() > 0.0 => {
                strategy.close(Long);
            }
            _ => {}
        }
    }
}
