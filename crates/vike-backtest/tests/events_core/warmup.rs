//! **`data.warmup` on the core** (plan B8's backtest half): the profile's floor on a strategy's warmup
//! (`vike_simulator::StrategyEngineConfig::warmup`, `max`, never lower) raises each mount's warmup on the core
//! (`crates/vike-backtest/src/run/core_route/warmup_floor.rs`'s `StrategyWarmupFloor`), so neither engine steps a
//! mount before the floor's bar, and `both` finds every figure it compares equal to the bit; each record's warmup
//! counter is the floor (`vike_analytics::TradingRecordSimulator::warmup`, what `vike_analytics::zero_trade` reads).
//! The probes declare no warmup of their own, so the floor alone holds them.

use super::*;

/// The floor, in bars: well inside the run, which the probes' rule trades through without it.
const FLOOR: usize = 1_000;
/// Each symbol's bars.
const BARS_RUN: usize = 5_000;

/// The probes in `mode` over `symbols` on `word`, tagged `tag`, `[data]` stating `warmup`.
fn run_with(
    word: EventsEngine,
    symbols: &[&str],
    tag: &str,
    warmup: &str,
) -> Result<TradingRecord, HarnessError> {
    let text = probe_text(word, symbols, BARS_RUN, tag, "cross", "");
    let text = text.replacen("kind = \"bar\"", &format!("kind = \"bar\"\n{warmup}"), 1);
    run_backtest(&probe_profile(&text), hourly_store(symbols, BARS_RUN))
}

/// The first fill `engine`'s mount of `symbol` heard in the test `tag`.
fn first_fill(engine: &str, tag: &str, symbol: &str) -> i64 {
    let heard = heard(engine, tag, symbol);
    let heard = heard.lock().unwrap_or_else(PoisonError::into_inner);
    heard.fills.first().map(|f| f.timestamp).expect("the mount traded")
}

/// **The floor holds every mount on both engines, and `both` agrees**: a run of one symbol and a portfolio of three,
/// each under `warmup = "1000bars"`: each mount heard the same fills and closed rows on the two engines, none before
/// the floor's bar (where the same run without the floor has filled already), `both` answers the core's record and
/// the agreement, and each engine's record says it gated on the floor.
#[test]
fn a_warmup_floor_holds_every_mount_until_its_bar_on_both_engines() {
    let floor = format!("warmup = \"{FLOOR}bars\"");
    let gate = START + FLOOR as i64 * HOUR;
    for (tag, symbols) in [("warmup-single", &["BTCUSDT"][..]), ("warmup-folio", &FOLIO[..])] {
        let run = |word, tag: &str| run_with(word, symbols, tag, &floor);
        assert_both_runs_agree(tag, symbols, false, "cross", run);
        for symbol in symbols {
            let first = first_fill("core", tag, symbol);
            assert!(first >= gate, "{tag}: {symbol} filled at {first}, before the floor's {gate}");
        }
        let free = format!("{tag}-free");
        run_with(EventsEngine::Core, symbols, &free, "").expect("the core runs without the floor");
        let unfloored = symbols.iter().map(|s| first_fill("core", &free, s)).min();
        assert!(unfloored < Some(gate), "{tag}: the floor holds back a fill: {unfloored:?}");
        for word in [EventsEngine::Simulator, EventsEngine::Core] {
            let record =
                run_with(word, symbols, &format!("{tag}-counted-{word}"), &floor).expect("the run");
            let counters = record.simulator().expect("a backtest's counters");
            assert_eq!(counters.warmup, FLOOR, "{tag}: the {word} record's warmup");
        }
    }
}
