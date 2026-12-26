// sma_cross_exits — a starter: sma_cross whose long goes with a stop and a target that cancel each other.
//
// The header: every knob this file reads, with its type. A key it does not declare is refused.
// ```toml
// [strategy]
// starter = true   # offered by the template lists (Studio, MCP, `backtest templates`)
//
// [params.fast]
// type = "number"
// default = 5.0
// [params.slow]
// type = "number"
// default = 20.0
// [params.stop_pct]
// type = "number"
// default = 2.0
// [params.take_pct]
// type = "number"
// default = 4.0
// [params.size]
// type = "size"
// default = { percent_of_equity = 10 }
// ```

let fast = param("fast", 5.0);
let slow = param("slow", 20.0);
let stop_pct = param("stop_pct", 2.0);
let take_pct = param("take_pct", 4.0);
fn on_bar(strategy) {
    let f = sma(fast.to_int()); let s = sma(slow.to_int());
    if s.is_nan() { return; }
    if f > s && strategy.position() <= 0.0 {
        strategy.entry(Long);
        strategy.exit(Long).percent_stop(stop_pct).percent_take(take_pct);
    }
    if f < s && strategy.position() > 0.0 { strategy.close(Long); }
}
