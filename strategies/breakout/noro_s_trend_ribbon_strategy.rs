// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the MPL
// was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.
// Derived from "Noro's Trend Ribbon Strategy" by ROBO_Trading, https://www.tradingview.com/script/ZsKsLiUU/
// The original's notice: © noro
// Changed: rewritten by hand in Rust for vike.

//! A channel of the 20-bar SMA of the bar's mean price (open, high, low and close over four): its highest and lowest over 20
//! bars. Long all of the account's worth once the mean price is above the previous bar's highest, short all of it once below
//! the previous bar's lowest, holding the last side in between and reversing from the other. 0.1% commission; starts with
//! 100,000.
//!
//! The rule's date range (1900 to 2100) holds on every bar here, so its closing branches never fire.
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

use vike_indicators::indicators::{Donchian, Sma};
use vike_marketdata::Bar;
use vike_model::Commission;
use vike_model::OrderSide::{Long, Short};
use vike_model::params::Params;
use vike_tactics::{Rule, RuleDefaults, Tactics};

const LENGTH: f64 = 20.0;

struct S {
    average: Sma,
    channel: Donchian,
    /// The previous bar's `[highest, mid, lowest]` of the average.
    last: [f64; 3],
    trend: i32,
}

pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(S {
        average: Sma::new(LENGTH).expect("a valid length"),
        channel: Donchian::new(LENGTH).expect("a valid length"),
        last: [f64::NAN; 3],
        trend: 0,
    })
}

impl Rule for S {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults { commission: Commission::percent(0.1), ..RuleDefaults::PLAIN }
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        let sizing = strategy.sizing();
        let size = strategy.size();
        let price = (bar.open + bar.high + bar.low + bar.close) / 4.0;
        let average = self.average.next_value(price);
        let [highest, _, lowest] = self.last;
        if price > highest {
            self.trend = 1;
        } else if price < lowest {
            self.trend = -1;
        }
        self.last = self.channel.next_hl(average, average);
        match self.trend {
            1 => {
                strategy.entry(Long).size(sizing.order_units_for(size, bar.close));
            }
            -1 => {
                strategy.entry(Short).size(sizing.order_units_for(size, bar.close));
            }
            _ => {}
        }
    }
}
