//! **Each of the bar lane's gates drops under ITS OWN refusal** (`vike_model::RefusalBacktestOrder::GateOpenCap`,
//! `GateLongCap`, `GateShortCap`, end to end through `StrategyEngine`): a cap names the cap that fired, checked in the
//! order the lane checks them (the open-position cap, then the long one for a buy, then the short one for a sell). The
//! cash gate's own drop is `r4_parity`'s `gated` run and `fee_schedule_engine`.
//!
//! The caps live in the shared-cash lane (`fill_step_gated_on`), so the engine runs with `cash_gate` on and cash to spare:
//! a drop here is a cap, never the cash. Three symbols each send ONE market order of size 1 on the first bar; they fill on
//! the next one, in the symbols' order.

use vike_errors::KeptError;
use vike_marketdata::Bar;
use vike_model::{OrderKind, RefusalBacktestOrder, Strategy};
use vike_simulator::{OrderBrokerSimulator, StrategyEngine, StrategyEngineConfig};

const SYMBOLS: [&str; 3] = ["SYM0", "SYM1", "SYM2"];

/// Sends ONE market order of `side` and size 1 on each symbol's first bar.
struct OpenEach {
    side: i32,
    sent: Vec<String>,
}

impl Strategy<OrderBrokerSimulator> for OpenEach {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, bar: &Bar) {
        let symbol = bar.symbol.as_deref().unwrap_or("_").to_string();
        if !self.sent.contains(&symbol) {
            ctx.submit(&symbol, self.side, 1.0, 0.0, true, None);
            self.sent.push(symbol);
        }
    }
}

/// What a run of three symbols all opening on `side` under `caps` leaves: the reason of every drop, in order, and how
/// many symbols hold a position at the end.
fn run(side: i32, caps: StrategyEngineConfig) -> (Vec<KeptError>, usize) {
    let series = SYMBOLS
        .iter()
        .map(|s| (s.to_string(), vike_simulator::test_support::flat_minute_bars(3, 100.0, 1_000.0)))
        .collect();
    let params = StrategyEngineConfig { cash: 1_000_000.0, cash_gate: true, ..caps };
    let mut e = StrategyEngine::new(series, OpenEach { side, sent: Vec::new() }, params);
    let _ = e.run();
    let drops = e.core.dropped.iter().map(|d| d.reason.clone()).collect();
    let open = e.core.symbol.iter().filter(|s| s.pos.size != 0.0).count();
    (drops, open)
}

/// `refusal` as a drop holds it.
fn kept(refusal: RefusalBacktestOrder) -> KeptError {
    KeptError::from(refusal.error_code())
}

/// ⚠ THE OPEN CAP: `max_open_positions: 2` over three buys lets two fill and drops the third as `GateOpenCap`.
///
/// NON-VACUOUS: no cap drops nothing and opens all three.
#[test]
fn the_open_position_cap_drops_under_its_own_refusal() {
    let (drops, open) = run(1, StrategyEngineConfig::default());
    assert_eq!((drops, open), (vec![], 3), "without a cap all three open");

    let (drops, open) =
        run(1, StrategyEngineConfig { max_open_positions: 2, ..StrategyEngineConfig::default() });
    assert_eq!(drops, [kept(RefusalBacktestOrder::GateOpenCap { kind: OrderKind::Market })]);
    assert_eq!(open, 2);
}

/// ⚠ THE LONG CAP: `max_open_long: 1` over three buys lets one fill and drops the other two as `GateLongCap`.
#[test]
fn the_long_cap_drops_under_its_own_refusal() {
    let (drops, open) =
        run(1, StrategyEngineConfig { max_open_long: 1, ..StrategyEngineConfig::default() });
    let long_cap = kept(RefusalBacktestOrder::GateLongCap { kind: OrderKind::Market });
    assert_eq!(drops, [long_cap.clone(), long_cap]);
    assert_eq!(open, 1);
}

/// ⚠ THE SHORT CAP: `max_open_short: 1` over three sells lets one fill and drops the other two as `GateShortCap`.
#[test]
fn the_short_cap_drops_under_its_own_refusal() {
    let (drops, open) =
        run(-1, StrategyEngineConfig { max_open_short: 1, ..StrategyEngineConfig::default() });
    let short_cap = kept(RefusalBacktestOrder::GateShortCap { kind: OrderKind::Market });
    assert_eq!(drops, [short_cap.clone(), short_cap]);
    assert_eq!(open, 1);
}

/// A cap binds ITS side only: a long cap drops no sell and a short cap drops no buy, so the two refusals cannot stand in
/// for each other.
#[test]
fn a_cap_of_the_other_side_drops_nothing() {
    let (drops, open) =
        run(-1, StrategyEngineConfig { max_open_long: 1, ..StrategyEngineConfig::default() });
    assert_eq!((drops, open), (vec![], 3), "a long cap leaves three sells alone");

    let (drops, open) =
        run(1, StrategyEngineConfig { max_open_short: 1, ..StrategyEngineConfig::default() });
    assert_eq!((drops, open), (vec![], 3), "a short cap leaves three buys alone");
}

/// The lane checks the open cap FIRST: with the open cap and the long cap both reached, the drop is the open cap's.
#[test]
fn the_open_cap_is_checked_before_the_side_caps() {
    let both = StrategyEngineConfig {
        max_open_positions: 1,
        max_open_long: 1,
        ..StrategyEngineConfig::default()
    };
    let (drops, open) = run(1, both);
    let open_cap = kept(RefusalBacktestOrder::GateOpenCap { kind: OrderKind::Market });
    assert_eq!(drops, [open_cap.clone(), open_cap]);
    assert_eq!(open, 1);
}
