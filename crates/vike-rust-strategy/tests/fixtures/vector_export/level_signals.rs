//! `level_signals` — the VECTOR EXPORT's fixture (`crates/vike-rust-strategy/tests/vector_export.rs`): a strategy
//! file that states `pub fn vector` beside its `events`.
//!
//! The test compiles THESE BYTES twice, as a module of the test binary (its `vector` called directly) and through
//! the real builder into a strategy file, and holds the bytes the host reads off the artifact to the function's
//! own signals, one for one.

use vike_marketdata::Bar;
use vike_model::params::{ParamValue, Params};
use vike_model::{OrderBroker, Strategy};
use vike_tactics::signal::Signal;

/// The file's event side: it trades nothing (the test asks the vector export alone).
pub struct Idle;

impl<B: OrderBroker> Strategy<B> for Idle {
    fn on_bar(&mut self, _broker: &mut B, _bar: &Bar) {}
}

pub fn events<B: OrderBroker + 'static>(_params: &Params) -> Box<dyn Strategy<B> + Send> {
    Box::new(Idle)
}

/// One signal a bar, every kind among them: hold on a bar with no volume, else long above `level`, short below
/// it and close at it. The test's own switches: `extra` signals more than bars (the host's length refusal) and
/// `panics` (its panic refusal).
pub fn vector(bars: &[Bar], params: &Params) -> Vec<Signal> {
    let level = params.get("level").and_then(ParamValue::as_float).unwrap_or(100.0);
    let extra = params.get("extra").and_then(ParamValue::as_integer).unwrap_or(0);
    if params.get("panics").and_then(ParamValue::as_bool).unwrap_or(false) {
        panic!("deliberate panic in a strategy file's vector");
    }
    let mut signals: Vec<Signal> = bars
        .iter()
        .map(|bar| {
            if bar.volume == 0.0 {
                Signal::Hold
            } else if bar.close > level {
                Signal::Long
            } else if bar.close < level {
                Signal::Short
            } else {
                Signal::Close
            }
        })
        .collect();
    signals.extend((0..extra).map(|_| Signal::Hold));
    signals
}
