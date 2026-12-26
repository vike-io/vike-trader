// ema_trend — hold while price is above its moving average, otherwise hold nothing.
//
// LONG-ONLY like sma_cross, against ONE average instead of two: price itself is the fast line, so
// it turns sooner and trades more. Running both over one slice shows what that costs.
//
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
//
// Knobs:
let len = param("len", 20.0);

fn on_bar(strategy) {
    // ⚠ Read first, every bar, before any branch — see sma_cross.rhai for why this matters.
    let e = ema(len.to_int());
    if e.is_nan() { return; }

    // Hold the strategy's size (`[params.size]` above) or nothing — never short. The entry sends nothing while
    // it is held, and the close sends nothing while flat.
    if close() > e {
        strategy.entry(Long);
    } else {
        strategy.close(Long);
    }
}
