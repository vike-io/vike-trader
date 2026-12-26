// breakout — a starter: buy when the bar's high clears the `len`-bar average, sell when its low falls under it.
//
// It goes SHORT, so run it on a perpetual (`BTCUSDT.P`): on a spot pair (`BTCUSDT`) a sell past what the account
// holds is refused ("a spot account cannot sell more than it holds"), and it trades long-only.
//
// The header: every knob this file reads, with its type. A key it does not declare is refused.
// ```toml
// [strategy]
// starter = true   # offered by the template lists (Studio, MCP, `backtest templates`)
//
// [params.len]
// type = "number"
// default = 20.0
// [params.size]
// type = "size"
// default = { percent_of_equity = 10 }
// ```

let len = param("len", 20.0);
fn on_bar(strategy) {
    let h = sma(len.to_int());   // symmetric proxy. donchian is NOT bound: it is multi-output
                                 // (upper/mid/lower) and the bridge binds single-output indicators
                                 // only, so `donchian(len)` is a function-not-found at the first
                                 // call rather than a silent upper-band read.
    if h.is_nan() { return; }
    let held = strategy.position();
    // a step closes what is held, else opens the strategy's size (`[params.size]` above)
    let size = if held != 0.0 { held.abs() } else { strategy.size() };
    if high() > h && held <= 0.0 { strategy.order(Long).size(size); }
    if low() < h && held >= 0.0 { strategy.order(Short).size(size); }
}
