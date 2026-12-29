//! EMA cross, a FIXTURE strategy file (never shipped): long 1 when EMA(`fast`) of the close crosses up through
//! EMA(`slow`), short 1 when it crosses down, each reversing the other. The fixture study `ma_cross` backtests it
//! on one symbol (`crates/vike-strategy-sandbox/tests/study_child.rs`), so the lane builds a strategy file of its
//! own and never a shipped one: those compile only at the SDK cut.
//!
//! ```toml
//! [strategy]
//! runs_on = "backtest"
//!
//! [params.fast]
//! type = "integer"
//! default = 2
//!
//! [params.slow]
//! type = "integer"
//! default = 5
//! ```

use vike_indicators::indicators::Ema;
use vike_marketdata::Bar;
use vike_model::OrderSide::{Long, Short};
use vike_model::params::{ParamValue, Params};
use vike_tactics::signal::{Cross, Signal};
use vike_tactics::{Rule, RuleDefaults, Tactics};

struct S {
    fast: Ema,
    slow: Ema,
    cross: Cross,
}

pub fn events(params: &Params) -> Box<dyn Rule + Send> {
    let length = |key: &str, default: i64| {
        params.get(key).and_then(ParamValue::as_integer).unwrap_or(default).max(1) as f64
    };
    Box::new(S {
        fast: Ema::new(length("fast", 2)).expect("a valid length"),
        slow: Ema::new(length("slow", 5)).expect("a valid length"),
        cross: Cross::new(),
    })
}

impl Rule for S {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        let fast = self.fast.next_value(bar.close);
        let slow = self.slow.next_value(bar.close);
        match self.cross.step(fast, slow) {
            Signal::Long => {
                strategy.entry(Long).size(1.0);
            }
            Signal::Short => {
                strategy.entry(Short).size(1.0);
            }
            _ => {}
        }
    }
}
