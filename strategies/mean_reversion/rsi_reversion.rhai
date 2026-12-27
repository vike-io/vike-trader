// rsi_reversion — buy oversold, sell overbought.
//
// The opposite instinct to sma_cross: this one bets that a stretched market snaps back. Running
// both over the same slice is a quick way to see what a market has been doing lately.
//
// It goes SHORT, so run it on a perpetual (`BTCUSDT.P`): on a spot pair (`BTCUSDT`) a sell past what the account
// holds is refused ("a spot account cannot sell more than it holds"), and it trades long-only.
//
// ```toml
// [strategy]
// starter = true   # offered by the template lists (Studio, MCP, `backtest templates`)
//
// [params.len]
// type = "number"
// default = 14.0
// [params.lo]
// type = "number"
// default = 30.0
// [params.hi]
// type = "number"
// default = 70.0
// [params.size]
// type = "size"
// default = { percent_of_equity = 10 }
// ```
//
// Knobs:
let len = param("len", 14.0);
let lo  = param("lo", 30.0);   // below this: oversold, go long
let hi  = param("hi", 70.0);   // above this: overbought, go short

fn on_bar(strategy) {
    // ⚠ Read first, every bar, before any branch — see sma_cross.rhai for why this matters.
    let r = rsi(len.to_int());
    if r.is_nan() { return; }

    // The position guards keep this from stacking size: buy only from flat or short, sell only
    // from flat or long. `strategy.order` is one plain order: from the other side it closes the
    // position it holds, from flat it opens the strategy's size (`[params.size]` above).
    let held = strategy.position();
    let size = if held != 0.0 { held.abs() } else { strategy.size() };
    if r < lo && held <= 0.0 { strategy.order(Long).size(size); }
    if r > hi && held >= 0.0 { strategy.order(Short).size(size); }
}
