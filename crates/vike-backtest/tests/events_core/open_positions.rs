//! **The open-position limits on the core** (RISK-10, PR 3): a backtest on the core judges `[risk]`'s
//! `open_positions_max`, `open_long_max` and `open_short_max` by the live gate's lane (`vike_risk::RiskGate`), so an
//! entry on a new symbol past a limit is an `OrderDrop` under its catalog id, a resting entry holds its slot, a close
//! placed in the same step as an entry frees no slot until it fills, and a backtest profile's `0` stays no limit.
//! Every run is a portfolio of [`super::Probe`]s, a mount a symbol, on [`super::hourly_store`]'s bars.

use super::*;

/// Every drop of `record` as `(symbol, catalog number)`, in time order.
fn drops(record: &TradingRecord) -> Vec<(String, u64)> {
    let TradingRecordSource::Backtest(counts) = &record.source else {
        panic!("not a backtest's record: {:?}", record.source)
    };
    counts.dropped.iter().map(|d| (d.symbol.as_str().to_string(), d.reason.id().0)).collect()
}

/// The catalog number of `denial`, as a drop carries it.
fn number(denial: vike_model::RefusalOrderDenial) -> u64 {
    denial.error_code().id.0
}

/// Three mounts on the core, one a symbol, each in its `mode`, `[risk]` stating `risk`.
fn three(tag: &str, modes: [&str; 3], risk: &str) -> TradingRecord {
    let symbols = ["AAAUSDT", "BBBUSDT", "CCCUSDT"];
    let mounts: String =
        symbols.iter().zip(modes).map(|(s, mode)| probe_mount(s, tag, mode)).collect();
    let text =
        probe_text_of(EventsEngine::Core, &symbols, 12, &mounts, &format!("[risk]\n{risk}\n"));
    run_backtest(&probe_profile(&text), hourly_store(&symbols, 12)).expect("the run on the core")
}

/// **Three entries, two slots**: the third mount's market buy on a new symbol is dropped by the account limit.
#[test]
fn the_core_refuses_the_entry_past_open_positions_max() {
    let record = three("op-all", ["lopsided"; 3], "open_positions_max = 2");
    let over = number(vike_model::RefusalOrderDenial::OverOpenPositions);
    assert_eq!(drops(&record), [("CCCUSDT".to_string(), over)]);
}

/// The long twin: two long slots, three buys.
#[test]
fn the_core_refuses_the_entry_past_open_long_max() {
    let record = three("op-long", ["lopsided"; 3], "open_long_max = 2");
    let over = number(vike_model::RefusalOrderDenial::OverOpenLong);
    assert_eq!(drops(&record), [("CCCUSDT".to_string(), over)]);
}

/// The short twin: two short slots, three sells; a buy takes no short slot.
#[test]
fn the_core_refuses_the_entry_past_open_short_max() {
    let record = three("op-short", ["lopsidedshort"; 3], "open_short_max = 2");
    let over = number(vike_model::RefusalOrderDenial::OverOpenShort);
    assert_eq!(drops(&record), [("CCCUSDT".to_string(), over)]);
    let longs = three("op-short-buys", ["lopsided"; 3], "open_short_max = 2");
    assert!(drops(&longs).is_empty(), "{:?}", drops(&longs));
}

/// **G1 on the core**: a buy limit far below the market rests unfilled and holds its slot the whole run, so the third
/// mount's resting entry is refused when it is placed.
#[test]
fn a_resting_entry_past_the_limit_is_refused_when_placed_on_the_core() {
    let record = three("op-rest", ["rest"; 3], "open_positions_max = 2");
    let over = number(vike_model::RefusalOrderDenial::OverOpenPositions);
    assert_eq!(drops(&record), [("CCCUSDT".to_string(), over)]);
}

/// **G2 on the core**: the first mount closes its symbol in the same step the third opens a new one, at the limit.
/// The close frees no slot until it fills, so that step's entry is dropped and the next bar's passes.
#[test]
fn a_same_step_swap_waits_for_the_close_on_the_core() {
    let record = three("op-swap", ["swapout", "lopsided", "swapin"], "open_positions_max = 2");
    let over = number(vike_model::RefusalOrderDenial::OverOpenPositions);
    assert_eq!(drops(&record), [("CCCUSDT".to_string(), over)], "only the same-step entry");
}

/// **A backtest profile's `0` is no limit** on the core as on the simulator (`ProfileBacktestRisk`'s three counts).
#[test]
fn a_zero_limit_in_a_backtest_profile_is_no_limit_on_the_core() {
    let record = three(
        "op-zero",
        ["lopsided"; 3],
        "open_positions_max = 0\nopen_long_max = 0\nopen_short_max = 0",
    );
    assert!(drops(&record).is_empty(), "{:?}", drops(&record));
}
