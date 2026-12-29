//! SMA cross, both ways: long when the `fast` average of the close crosses above the `slow` one, short when it
//! crosses below, so every cross after the first reverses the position. The vector door's END-TO-END fixture
//! (`crates/vike-backend/tests/strategy_file_vector.rs`): ONE signal source states both entries, `events` trading
//! it bar by bar and `vector` asking it every bar of the run at once.
//!
//! ```toml
//! [strategy]
//! runs_on = "paper"
//!
//! [params.fast]
//! type = "integer"
//! default = 5
//!
//! [params.slow]
//! type = "integer"
//! default = 20
//!
//! [params.size]
//! type = "size"
//! default = { percent_of_equity = 10 }
//! ```

use vike_indicators::indicators::Sma;
use vike_marketdata::Bar;
use vike_model::params::Params;
use vike_tactics::Rule;
use vike_tactics::signal::{Cross, Signal, SignalRule, SignalSource};

struct S {
    fast: Sma,
    slow: Sma,
    cross: Cross,
}

/// The source at the run's `fast` and `slow` (a search hands a number as it wrote it, so either kind is read).
fn source(params: &Params) -> S {
    let length = |key: &str, default: f64| {
        params.get(key).and_then(|v| v.as_f64()).unwrap_or(default).max(1.0)
    };
    S {
        fast: Sma::new(length("fast", 5.0)).expect("a valid length"),
        slow: Sma::new(length("slow", 20.0)).expect("a valid length"),
        cross: Cross::new(),
    }
}

impl SignalSource for S {
    fn signal(&mut self, bar: &Bar) -> Signal {
        // both averages step on every bar
        let (fast, slow) = (self.fast.next(bar), self.slow.next(bar));
        self.cross.step(fast, slow)
    }
}

pub fn events(params: &Params) -> Box<dyn Rule + Send> {
    Box::new(SignalRule(source(params)))
}

/// The vector export: the same source asked every bar of the run at once, one signal a bar.
pub fn vector(bars: &[Bar], params: &Params) -> Vec<Signal> {
    let mut source = source(params);
    bars.iter().map(|bar| source.signal(bar)).collect()
}
