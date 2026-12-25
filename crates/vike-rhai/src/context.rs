//! Owned strategy-script state: `ScriptContext`, the shared, lock-guarded state the Rhai engine's host
//! functions (see `engine/` and `crate::tactics`) read/mutate. `ScriptContext` is OWNED by the strategy
//! (via `SharedContext = Arc<RwLock<ScriptContext>>`), never a borrowed `&mut B` — the Rhai closures
//! registered onto the engine each hold a cloned `Arc` so they can record calls without borrowing
//! the strategy itself.

use crate::engine::builtin::MAX_INDICATOR_ARITY;
use std::sync::{Arc, RwLock};
use vike_indicators::Indicator;
use vike_marketdata::Bar;

/// Owned by the strategy, captured (cloned Arc) by the engine's host fns. Not a borrowed `&mut B`.
/// `current_bar`/`position`/`price`/`equity`/`index`/`now`/`feed_status` are read by `engine::host::register_reads`,
/// `indicators`/`fed_this_bar` are read/fed by `engine::builtin::register_indicators`
/// (`indicator_value`), and `calls`/`reads` are the `strategy` object's
/// (`crate::tactics`) — every field is live in the plain lib build today.
pub(crate) struct ScriptContext {
    // reads snapshotted before each eval:
    pub current_bar: Bar,
    pub position: f64,
    pub price: f64,
    pub equity: f64,
    pub index: i64,
    pub now: i64,
    // `feed_status()`: the last status `RhaiStrategy::on_feed_status` heard, `Live` before any (the
    // engines tell a change, never a start, and a Rust strategy's latch starts unimpaired too)
    pub feed_status: vike_model::FeedStatus,
    // the MOUNT-WIDE right to trade (every route folded, what its orders are judged against): `trading_status()`
    pub trading_status: vike_model::TradingStatus,
    // Streaming indicator cache, fed once per bar on reference; an instance's place is its number.
    // Each is held under its real identity — the registry entry and the COERCED parameters — so
    // `sma(5)` and `sma(30)` are two instances while `sma()` and `sma(20)` are one (the registry
    // default coerces to the same slice). `indicator_calls` maps a call's RAW arguments to its
    // instance once, at its first call, so a bar's call compares numbers and builds no key; see
    // `engine::builtin::indicator_value`. The third field is the instance's lines: its `next` writes
    // this bar's into them and every call this bar reads them, so a bar allocates nothing.
    pub indicators: Vec<(IndicatorKey, Box<dyn Indicator + Send>, Vec<f64>)>,
    pub indicator_calls: Vec<(IndicatorKey, usize)>,
    // USER-written indicators (`user_data/indicators/`), held CONCRETE rather than boxed into
    // `indicators` above — `engine::user::register_user_indicators` explains why (the per-bar fault
    // has to be readable back out, and `Indicator` has no downcast). The key is the indicator and
    // its call-site arguments — the same (identity, not spelling) rule the built-ins use, so every
    // OUTPUT LINE of one indicator shares one entry and one feed. The lines are held beside it as for
    // `indicators`.
    pub user_indicators: Vec<(IndicatorKey, crate::RhaiIndicator, Vec<f64>)>,
    // The instances already fed this bar, built-in and user alike (a handful: a scan beats a hash).
    pub fed_this_bar: Vec<Fed>,
    // the `strategy` object (`crate::tactics`): the verbs a hook recorded, replayed onto the
    // language when it returns, and the reads it answers, taken as it started.
    pub calls: Vec<crate::tactics::Call>,
    pub reads: crate::tactics::Reads,
    // sweepable params: `overrides` injected before compile's one-time top-level run; `param()`
    // records each (name, default) into `params_seen` (first-seen wins) for discovery. Neither is
    // touched by compile's indicator clear — a swept value must persist and discovery reads
    // params_seen after compile.
    pub overrides: indexmap::IndexMap<String, f64>,
    pub params_seen: indexmap::IndexMap<String, f64>,
}

pub(crate) type SharedContext = Arc<RwLock<ScriptContext>>;

/// An indicator cache key: WHICH indicator (a built-in's place in `vike_indicators::registry()`, or a
/// user file's number) and the bits of its arguments, every NaN as one NaN, so two keys are equal
/// exactly when the old `"<name>:<args:?>"` texts were. Built from numbers per call: never formatted,
/// never hashed. Past [`MAX_INDICATOR_ARITY`] an argument list is not kept: no form takes more, and a
/// built-in's coerced tail past the arguments given is its registry defaults, the same for every call.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct IndicatorKey {
    who: usize,
    argc: usize,
    bits: [u64; MAX_INDICATOR_ARITY],
}

impl IndicatorKey {
    pub(crate) fn new(who: usize, args: &[f64]) -> Self {
        let mut bits = [0; MAX_INDICATOR_ARITY];
        for (b, a) in bits.iter_mut().zip(args) {
            *b = if a.is_nan() { f64::NAN.to_bits() } else { a.to_bits() };
        }
        Self { who, argc: args.len(), bits }
    }
}

/// One instance fed this bar: a built-in's place in `indicators`, or a user one's in `user_indicators`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fed {
    Builtin(usize),
    User(usize),
}

impl ScriptContext {
    /// Constructs a fresh, zeroed `SharedContext` — called once per [`crate::RhaiStrategy::compile`].
    pub(crate) fn new() -> SharedContext {
        Arc::new(RwLock::new(ScriptContext {
            current_bar: Bar::ohlcv(0, 0.0, 0.0, 0.0, 0.0, 0.0),
            position: 0.0,
            price: 0.0,
            equity: 0.0,
            index: 0,
            now: 0,
            feed_status: vike_model::FeedStatus::Live,
            trading_status: vike_model::TradingStatus::default(),
            indicators: Vec::new(),
            indicator_calls: Vec::new(),
            user_indicators: Vec::new(),
            fed_this_bar: Vec::new(),
            calls: Vec::new(),
            reads: crate::tactics::Reads::default(),
            overrides: indexmap::IndexMap::new(),
            params_seen: indexmap::IndexMap::new(),
        }))
    }
}
