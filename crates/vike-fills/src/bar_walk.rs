//! **The walk of one bar**: the four straight stretches the in-bar path walk meets the resting orders along
//! (`vike_model::InBarRules::path_walk`), `[O]`, `[O→near]`, `[near→far]`, `[far→C]`
//! (`vike_marketdata::Bar::path_points`: the nearer extreme first, a tie low first). ONE definition for the
//! simulator's bar lane and the paper book, so the two walk a bar alike: each stretch stamped with the bar's own time
//! and carrying its volume and quotes, its symbol left to the reader (the simulator walks one symbol's book, the
//! paper book keeps the bar's).

use vike_marketdata::Bar;

/// `bar`'s path as four stretches stamped `ts`, each carrying `bar`'s volume and quotes.
#[inline]
#[must_use]
pub fn walk_of(bar: &Bar, ts: i64) -> [Bar; 4] {
    let [o, near, far, c] = bar.path_points();
    [
        stretch_of(bar, ts, o, o),
        stretch_of(bar, ts, o, near),
        stretch_of(bar, ts, near, far),
        stretch_of(bar, ts, far, c),
    ]
}

/// One straight stretch of `bar`'s walk, from `from` to `to`, stamped `ts`.
#[inline]
#[must_use]
pub fn stretch_of(bar: &Bar, ts: i64, from: f64, to: f64) -> Bar {
    Bar {
        timestamp: ts,
        open: from,
        high: from.max(to),
        low: from.min(to),
        close: to,
        volume: bar.volume,
        symbol: None,
    }
}
