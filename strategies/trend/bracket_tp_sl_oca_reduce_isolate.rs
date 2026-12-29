// SPDX-License-Identifier: Apache-2.0
// © PineForge contributors 2026
// Source: https://github.com/pineforge-4pass/pineforge-corpus/blob/adef1c63e650163a57408bcf3c97e7d5ecd4f697/validation/bracket-tp-sl-oca-reduce-isolate-01/strategy.pine
// Changed: rewritten by hand in Rust for vike. See NOTICE in the strategies folder.

//! Long when SMA(9) crosses up through SMA(21) and not already long, short when it crosses down and not already short. While
//! held, on every bar: a free closing limit 10 ticks past and a free closing stop 10 ticks short of the average cost, each the size
//! held, in one group. They stay free, so one left resting by a reversal adds to the new position. Flat, both are pulled.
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
use vike_model::OrderSide::{Long, Short};
use vike_model::params::Params;
use vike_tactics::signal::{Cross, Signal};
use vike_tactics::{Part, Rule, RuleDefaults, Tactics};

vike_tactics::names!(Pair);

/// The free closing limit's part of its side's name, and the free closing stop's.
const TARGET: u32 = 2;
const STOP: u32 = 3;
const AWAY_TICKS: f64 = 10.0;

struct S {
    fast: IndicatorLine,
    slow: IndicatorLine,
    cross: Cross,
}

pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(S {
        fast: IndicatorLine::new("sma", &[9.0]),
        slow: IndicatorLine::new("sma", &[21.0]),
        cross: Cross::new(),
    })
}

impl Rule for S {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        let Some(tick) = strategy.tick() else { return };
        let fast = self.fast.next(bar)[0];
        let slow = self.slow.next(bar)[0];
        let signal = self.cross.step(fast, slow);
        let held = strategy.position();
        if matches!(signal, Signal::Long) && held <= 0.0 {
            strategy.entry(Long);
        }
        if matches!(signal, Signal::Short) && held >= 0.0 {
            strategy.entry(Short);
        }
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
