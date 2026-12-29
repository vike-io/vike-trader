// sma_cross — the classic two-moving-average crossover, long or flat.
//
// Long while the fast average is above the slow one, flat while it is below. It never shorts, so it
// runs on a SPOT pair, where selling what you do not hold is refused, as well as on a perpetual.
//
// The header: every knob this file reads, with its type. A key it does not declare is refused.
// ```toml
// [strategy]
// starter = true   # offered by the template lists (Studio, MCP, `backtest templates`)
//
// [params.fast]
// type = "number"
// default = 10.0
// [params.slow]
// type = "number"
// default = 30.0
// [params.size]
// type = "size"
// default = { percent_of_equity = 10 }
// ```
//
// Knobs (override from a profile's [strategy.params], or grid them in a [paramscan]):
let fast = param("fast", 10.0);
let slow = param("slow", 30.0);

fn on_bar(strategy) {
    // ⚠ BOTH indicators are read here, on EVERY bar, before any branch or return. An indicator
    // only advances when the script calls it, so a call inside an `if` would skip bars and
    // quietly stop being an average of the last N. This ordering is the rule, not a style.
    let f = sma(fast.to_int());
    let s = sma(slow.to_int());

    // Warm-up: the slow average is NaN until it has `slow` bars. Nothing to decide yet.
    if s.is_nan() { return; }

    // The entry sends nothing while the long is held, and the close sends nothing while flat, so a
    // crossing is one order and every other bar is none.
    if f > s {
        strategy.entry(Long);   // no `.size(..)`: the strategy's size, `[params.size]` above
    } else {
        strategy.close(Long);
    }
}
