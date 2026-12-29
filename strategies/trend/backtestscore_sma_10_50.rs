//! The SMA 10/50 crossover of the public backtest benchmark at https://www.backtestscore.com/benchmarks, long-only:
//! buy the strategy's size (100 units by the header) when the 10-bar simple average of the close crosses above the
//! 50-bar one, close the whole long when it crosses below, nothing else. Orders fill at the next bar's open (the
//! header's default `fill`); the file states no costs. `crates/vike-bench/benches/backtestscore.rs` runs it on the
//! simulator and on the core.
//!
//! ```toml
//! [strategy]
//! runs_on = "paper"
//!
//! [params.size]
//! type = "size"
//! default = { order_units = 100 }
//! ```

use vike_indicators::indicators::Sma;
use vike_marketdata::Bar;
use vike_model::OrderSide::Long;
use vike_model::params::Params;
use vike_tactics::signal::{Cross, Signal};
use vike_tactics::{Rule, RuleDefaults, Tactics};

/// The fast average's length, in bars.
pub const FAST: f64 = 10.0;
/// The slow average's length, in bars.
pub const SLOW: f64 = 50.0;

struct S {
    fast: Sma,
    slow: Sma,
    cross: Cross,
}

pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(S {
        fast: Sma::new(FAST).expect("a valid length"),
        slow: Sma::new(SLOW).expect("a valid length"),
        cross: Cross::new(),
    })
}

impl Rule for S {
    fn defaults(&self) -> RuleDefaults {
        RuleDefaults::PLAIN
    }

    fn on_bar(&mut self, strategy: &mut Tactics<'_>, bar: &Bar) {
        // both averages step on every bar, before any branch
        let (fast, slow) = (self.fast.next(bar), self.slow.next(bar));
        match self.cross.step(fast, slow) {
            Signal::Long => {
                strategy.entry(Long);
            }
            Signal::Short => {
                strategy.close(Long);
            }
            _ => {}
        }
    }
}
