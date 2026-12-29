// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the MPL
// was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.
// Derived from "Custom Screener with Alerts [QuantNomad]" by QuantNomad, https://www.tradingview.com/script/QKgb0Fud/
// Changed: rewritten by hand in Rust for vike.
// The original states no licence: published on 2020-07-15, it is MPL-2.0 by the Terms of Use of the site that publishes it.

//! A placeholder rule that trades on every bar: long BTC on a bar whose bar before closed flat, and closed on a bar whose
//! bar before closed held. The original trades only from the first bar of the day it runs (`timenow`), the chart's last day;
//! a strategy has no last bar live, so a backtest trades every bar as a mount does. The RSIs of forty other symbols it
//! screens feed only a label. Version 4 with nothing stated: 1 BTC, no costs, 100,000.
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
//! default = { percent_of_equity = 10 }
//! ```

use vike_marketdata::Bar;
use vike_model::OrderSide::Long;
use vike_model::params::Params;
use vike_tactics::{Rule, RuleDefaults, Tactics};

struct S {
    /// The position as the bar before closed.
    held_before: f64,
}

pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(S { held_before: 0.0 })
}

impl Rule for S {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, _bar: &Bar) {
        // The original's end-of-chart rule removed: a strategy has no last bar live (owner 2026-11-26)
        if self.held_before == 0.0 {
            strategy.entry(Long);
        } else {
            strategy.close(Long);
        }
        self.held_before = strategy.position();
    }
}
