// SPDX-License-Identifier: Apache-2.0
// © PineForge contributors 2026
// Source: https://github.com/pineforge-4pass/pineforge-corpus/blob/adef1c63e650163a57408bcf3c97e7d5ecd4f697/validation/composite-bracket-cap-range-pending-stop-01/strategy.pine
// Changed: rewritten by hand in Rust for vike. See NOTICE in the strategies folder.

//! When the previous bar's range passes the ATR(14) before it, a stop entry past that bar: over its high when it closed up, under its
//! low when it closed down. Otherwise that side's entry is pulled. While held, on every bar: a free closing limit and a free closing
//! stop 10 ticks either side of the average cost, each the size held, in one group; flat, both are pulled. Five fills a UTC day.
//!
//! ```toml
//! [strategy]
//! runs_on = "paper"
//!
//! [run]
//! fills_a_day = 5
//!
//! [params.size]
//! type = "size"
//! default = { percent_of_equity = 10 }
//! ```

use vike_indicators::strategy_kit::IndicatorLine;
use vike_marketdata::Bar;
use vike_model::OrderSide::{Long, Short};
use vike_model::params::Params;
use vike_tactics::{Part, Rule, RuleDefaults, Tactics};

vike_tactics::names!(Pair);

/// The free closing limit's part of its side's name, and the free closing stop's.
const TARGET: u32 = 2;
const STOP: u32 = 3;
const AWAY_TICKS: f64 = 10.0;

struct S {
    atr: IndicatorLine,
    previous_bar: Option<Bar>,
    previous_atr: f64,
}

pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(S {
        atr: IndicatorLine::new("atr", &[14.0]),
        previous_bar: None,
        previous_atr: f64::NAN,
    })
}

impl Rule for S {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        let Some(tick) = strategy.tick() else { return };
        let atr = self.atr.next(bar)[0];
        let previous_atr = std::mem::replace(&mut self.previous_atr, atr);
        let Some(previous) = self.previous_bar.replace(bar.clone()) else { return };
        let expanded = previous.high - previous.low > previous_atr;
        if expanded && previous.close > previous.open {
            strategy.entry(Long).stop(previous.high);
        } else {
            strategy.cancel(Long);
        }
        if expanded && previous.close < previous.open {
            strategy.entry(Short).stop(previous.low);
        } else {
            strategy.cancel(Short);
        }
        let held = strategy.position();
        if held == 0.0 {
            for side in [Long, Short] {
                strategy.cancel(side.part(TARGET));
                strategy.cancel(side.part(STOP));
            }
            return;
        }
        let (toward, closing, holding) =
            if held > 0.0 { (1.0, Short, Long) } else { (-1.0, Long, Short) };
        // a pair is named by the side it closes: the pair left from before a reversal goes, as one name's replace took it
        strategy.cancel(holding.part(TARGET));
        strategy.cancel(holding.part(STOP));
        let away = toward * AWAY_TICKS * tick;
        let cost = strategy.avg_entry_price();
        strategy
            .order(closing.part(TARGET))
            .label("target")
            .size(held.abs())
            .limit(cost + away)
            .group(Pair);
        strategy
            .order(closing.part(STOP))
            .label("stop")
            .size(held.abs())
            .stop(cost - away)
            .group(Pair);
    }
}
