//! **The simulator's open-position caps, pinned** (RISK-10, the owner's answer 2 of 2026-12-28: the default backtest
//! keeps its own softer rule and its numbers). A `[[mounts]]` portfolio over one simulated account whose `[risk]`
//! states `open_positions_max`, `open_long_max` and `open_short_max`, run on the default route (`[run] events`
//! absent: the simulator), its round trips, its equity curve, its per-symbol PnL and every dropped order compared byte
//! for byte with `tests/fixtures/open_position_limits_simulator.json`, generated on the tree before RISK-10. When the
//! open-position limits become a `vike_risk::RiskGate` lane for the core, this run must not move: the simulator
//! judges them at its fill lane alone, and `ProfileBacktestRisk::limits` leaves them out of its gate.
//!
//! Needs no concrete store: every series is the same rising hourly bars, and each mount is a `.rhai` text that opens
//! one side of its symbol at one bar (and, for two of them, closes it at another).

use std::sync::Arc;

use vike_analytics::TradingRecord;
use vike_backtest::run::{StrategySource, profile::ProfileBacktest, run_backtest};
use vike_data::{HistoryStore, HistoryStoreError, TimestampRange};
use vike_marketdata::Bar;
use vike_marketdata::interval::BarInterval;
use vike_model::SeriesOrigin;

/// Every series this store is asked for: the same bars.
struct SameBarsStore(Vec<Bar>);

impl HistoryStore for SameBarsStore {
    fn load_bars(
        &self,
        _v: SeriesOrigin,
        _s: &str,
        _i: BarInterval,
        _r: TimestampRange,
    ) -> Result<Vec<Bar>, HistoryStoreError> {
        Ok(self.0.clone())
    }
    vike_data::hist_store_stubs!(inert: writes, scan_quotes, scan_trades, scan_book_updates,
        scan_symbol_properties, scan_equity, scan_exec_fills, scan_exec_orders);
}

const HOUR: i64 = 3_600_000;

/// The pinned run's mounts, in mount order: `(symbol, the side it opens, the bar it opens at, the bar it closes at)`.
/// With three open symbols, two longs and two shorts allowed: CCC's long is the third long, EEE's short the fourth
/// open symbol, and GGG's short, after AAA and BBB closed, the third short.
const MOUNTS: [(&str, &str, i64, Option<i64>); 7] = [
    ("AAAUSDT", "Long", 0, Some(8)),
    ("BBBUSDT", "Long", 0, Some(8)),
    ("CCCUSDT", "Long", 1, None),
    ("DDDUSDT", "Short", 2, None),
    ("EEEUSDT", "Short", 3, None),
    ("FFFUSDT", "Short", 10, None),
    ("GGGUSDT", "Short", 11, None),
];

/// A mount's script: open `side` with one unit at bar `at`, and close it with the other side at bar `close`.
fn script(side: &str, at: i64, close: Option<i64>) -> String {
    let other = if side == "Long" { "Short" } else { "Long" };
    let close = close.map_or(String::new(), |c| {
        format!("if i == {c} {{ strategy.order({other}).label(\"out\").size(1.0); }}")
    });
    format!(
        "fn on_bar(strategy) {{\n    let i = index();\n    if i == {at} {{ \
         strategy.order({side}).label(\"in\").size(1.0); }}\n    {close}\n}}"
    )
}

/// The pinned profile: seven one-symbol mounts on one margin account, `[risk]` stating the three caps alone.
fn profile() -> ProfileBacktest {
    let symbols: Vec<String> = MOUNTS.iter().map(|(s, ..)| format!("\"{s}\"")).collect();
    let mut text = format!(
        "[data]\nvenue = \"user\"\nsymbols = [{}]\nkind = \"bar\"\ninterval = \"1h\"\nfrom = \"0\"\n\
         to = \"{}\"\n\n[account]\ninitial_capital = 10000.0\nmargin_mode = \"Cross\"\n\n[risk]\n\
         open_positions_max = 3\nopen_long_max = 2\nopen_short_max = 2\n",
        symbols.join(", "),
        23 * HOUR
    );
    for (i, (symbol, ..)) in MOUNTS.iter().enumerate() {
        text.push_str(&format!(
            "\n[[mounts]]\nsymbols = [\"{symbol}\"]\n[mounts.strategy]\nfile = \"test/m{i}.rhai\"\n"
        ));
    }
    let mut p = ProfileBacktest::from_toml_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    for (strategy, (_, side, at, close)) in p.strategies_mut().zip(MOUNTS) {
        strategy.source = Some(StrategySource::of(script(side, at, close)));
    }
    p
}

/// The run over 24 hourly bars priced `100 + i`.
fn run() -> TradingRecord {
    let bars = (0..24)
        .map(|i| {
            let price = 100.0 + i as f64;
            Bar {
                timestamp: i * HOUR,
                open: price,
                high: price,
                low: price,
                close: price,
                volume: 0.0,
                symbol: None,
            }
        })
        .collect();
    run_backtest(&profile(), Arc::new(SameBarsStore(bars))).expect("the pinned profile runs")
}

/// What the pin holds of a run, as canonical JSON (every number its shortest exact spelling, so bytes are bits).
fn pinned(record: &TradingRecord) -> String {
    let dropped = &record.simulator().expect("a backtest").dropped;
    let value = serde_json::json!({
        "trades": record.trades,
        "equity_curve": record.equity_curve,
        "equity_timestamp": record.equity_timestamp,
        "final_equity": record.final_equity,
        "per_symbol_pnl": record.per_symbol_pnl,
        "dropped": dropped,
    });
    serde_json::to_string_pretty(&value).expect("serializes") + "\n"
}

/// **The simulator route keeps its numbers with the open-position limits set** (pin: green on the tree before RISK-10
/// and after each of its PRs). Each cap keeps one mount out, so the pin is not vacuous: CCC (the long cap), EEE (the
/// open cap) and GGG (the short cap) never hold a position, while DDD and FFF do (every bar moves the price, so a held
/// position books a nonzero PnL).
#[test]
fn the_simulator_route_keeps_its_numbers_with_open_position_limits_set() {
    let record = run();
    let got = pinned(&record);
    let path =
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/open_position_limits_simulator.json");
    let want = std::fs::read_to_string(path).unwrap_or_default();
    assert!(want == got, "the simulator's run moved; it is now:\n{got}");
    let pnl =
        |symbol: &str| record.per_symbol_pnl.iter().find(|(s, _)| s == symbol).map(|(_, p)| *p);
    for kept_out in ["CCCUSDT", "EEEUSDT", "GGGUSDT"] {
        assert_eq!(pnl(kept_out), Some(0.0), "{kept_out}: a cap keeps it out");
    }
    for held in ["DDDUSDT", "FFFUSDT"] {
        assert!(pnl(held).is_some_and(|p| p != 0.0), "{held}: held under the caps");
    }
}
