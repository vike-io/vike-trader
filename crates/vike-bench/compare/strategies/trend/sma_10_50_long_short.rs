//! The SMA 10/50 crossover of the Performance page (`compare/README.md`), long AND short, stated for BOTH vike
//! engines: when the 10-bar simple average of the close crosses above the 50-bar one, go long the run's size,
//! reversing a short; when it crosses below, go short the same size, reversing the long. Orders fill at the next bar's
//! open (the header's default `fill`); the file states no costs, and the test's profile states a zero commission.
//!
//! `events` steps both averages bar by bar (`[run] events = "core"`); `vector` computes each average over the whole run
//! at once (`[run] engine = "vector"`). The same trades either way. Every vike row of the test runs THIS file: the
//! `vike_direct` engine compiles it in, `vike_cli` and `vike_mcp` install it in the project's strategy folder.
//!
//! ```toml
//! [strategy]
//! runs_on = "paper"
//!
//! [params.size]
//! type = "size"
//! default = { order_units = 1 }
//! ```
use vike_indicators::Indicator;
use vike_indicators::indicators::Sma;
use vike_marketdata::Bar;
use vike_model::params::Params;
use vike_tactics::Rule;
use vike_tactics::signal::{Cross, Signal, SignalRule, SignalSource};
/// The fast average's length, in bars.
pub const FAST: f64 = 10.0;
/// The slow average's length, in bars.
pub const SLOW: f64 = 50.0;
struct S {
    fast: Sma,
    slow: Sma,
    cross: Cross,
}
fn source() -> S {
    S {
        fast: Sma::new(FAST).expect("a valid length"),
        slow: Sma::new(SLOW).expect("a valid length"),
        cross: Cross::new(),
    }
}
impl SignalSource for S {
    fn signal(&mut self, bar: &Bar) -> Signal {
        // both averages step on every bar, before any branch
        let (fast, slow) = (self.fast.next(bar), self.slow.next(bar));
        self.cross.step(fast, slow)
    }
}
pub fn events(_params: &Params) -> Box<dyn Rule + Send> {
    Box::new(SignalRule(source()))
}
/// The whole run at once: each average is the indicator's BATCH form (`Indicator::vector`, the reference its `next`
/// reproduces bit for bit, `vike-indicators`' parity gate), then one pass of the same cross, one signal a bar.
pub fn vector(bars: &[Bar], _params: &Params) -> Vec<Signal> {
    let S { fast, slow, mut cross } = source();
    let (fast, slow) = (fast.vector(bars).swap_remove(0), slow.vector(bars).swap_remove(0));
    fast.iter().zip(&slow).map(|(&f, &s)| cross.step(f, s)).collect()
}
