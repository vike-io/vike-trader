use super::*;
use vike_model::Strategy;
use vike_model::run_request::decide::DecideMode;

mod liquidation_fold;

/// A deliberately SYMMETRIC portfolio strategy: it routes on the bar's own symbol tag and
/// asks for the same target weight on every instrument, holding no cross-symbol state of its
/// own. That symmetry is what makes the test a test — any asymmetry in the ANSWER is then the
/// engine's, which is the thing under examination.
struct TargetEach {
    percent: f64,
}

impl Strategy<OrderBrokerSimulator> for TargetEach {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, bar: &Bar) {
        let symbol = bar.symbol.expect("StrategyEngine::new tags every bar");
        ctx.strategy_order_target_percent(&symbol, self.percent);
    }
}

/// Six aligned bars whose level and drift are a function of `base`, so the three instruments
/// have genuinely different returns — without that, dropping a different one of them would
/// not move the account and the defect test below could not fire.
fn series(base: f64, drift: f64) -> Vec<Bar> {
    (0..6)
        .map(|i| {
            let px = base * (1.0 + drift * i as f64);
            Bar {
                timestamp: 1_700_000_000_000 + i as i64 * 60_000,
                open: px,
                high: px * 1.01,
                low: px * 0.99,
                close: px * 1.002,
                volume: 1_000_000.0,
                symbol: None,
            }
        })
        .collect()
}

fn bars_of(symbol: &str) -> Vec<Bar> {
    match symbol {
        "AAA" => series(100.0, 0.03),
        "BBB" => series(10.0, -0.01),
        "CCC" => series(1.0, 0.07),
        other => panic!("unknown fixture symbol {other:?}"),
    }
}

/// Run the same universe in the given LIST ORDER under the given mode.
///
/// `max_open_positions = 2` over three instruments that all want to open on the same step is
/// what makes the cross-section BIND: exactly one of the three is refused every run, and
/// which one is refused is precisely the allocator's tie-break — the decision
/// [`DecideMode`] is about. `cash_gate` is set on BOTH arms so the two differ in the
/// tie-break alone and not in which fill lane ran.
fn run_order(order: &[&str], decide: DecideMode) -> vike_analytics::TradingRecord {
    let loaded: Vec<(String, Vec<Bar>)> =
        order.iter().map(|s| ((*s).to_string(), bars_of(s))).collect();
    let p = StrategyEngineConfig {
        cash: 10_000.0,
        commission_rate: 0.001,
        slippage: 0.0005,
        cash_gate: true,
        max_open_positions: 2,
        decide,
        ..Default::default()
    };
    StrategyEngine::new(loaded, TargetEach { percent: 0.4 }, p).run()
}

/// Per-symbol PnL as a NAME-KEYED, name-sorted list — the comparison that is meaningful
/// across two different list orders. `TradingRecord::per_symbol_pnl` is emitted in `symbols`
/// order, so comparing it positionally across a permutation would compare different
/// instruments to each other and "fail" for a reason that is not the property under test.
fn pnl_by_name(r: &vike_analytics::TradingRecord) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> =
        r.per_symbol_pnl.iter().map(|(s, p)| (s.clone(), p.to_bits())).collect();
    v.sort();
    v
}

const FORWARD: &[&str] = &["AAA", "BBB", "CCC"];
const REVERSED: &[&str] = &["CCC", "BBB", "AAA"];

/// THE POINT OF THE MODE: the same universe, typed in two orders, answers identically —
/// bit-for-bit, not approximately. Equity is compared on its BITS deliberately: the f64
/// fold order of `OrderBrokerSimulator::equity_now` is one of the dependencies the mode closes, so a
/// tolerance here would hide exactly the failure this asserts against.
#[test]
fn simultaneous_is_invariant_under_a_symbol_list_permutation() {
    let a = run_order(FORWARD, DecideMode::Simultaneous);
    let b = run_order(REVERSED, DecideMode::Simultaneous);
    assert_eq!(
        a.final_equity.to_bits(),
        b.final_equity.to_bits(),
        "simultaneous: final equity moved with the symbol list order ({} vs {})",
        a.final_equity,
        b.final_equity
    );
    assert_eq!(a.n_trades, b.n_trades, "simultaneous: trade COUNT moved with the list order");
    assert_eq!(
        pnl_by_name(&a),
        pnl_by_name(&b),
        "simultaneous: per-symbol PnL moved with the list order"
    );
    assert_eq!(
        a.equity_curve.iter().map(|e| e.to_bits()).collect::<Vec<_>>(),
        b.equity_curve.iter().map(|e| e.to_bits()).collect::<Vec<_>>(),
        "simultaneous: the equity CURVE moved with the list order"
    );
}

/// THE DEFECT, pinned — and the proof that the test above is not vacuous.
///
/// Under the default mode the same universe in two orders answers DIFFERENTLY, because the
/// allocator's tie-break is the collection order and the open-position cap refuses whichever
/// instrument the operator happened to type last. If this ever passes, the fixture has stopped
/// reaching the mechanism and the invariance test beside it is proving nothing.
#[test]
fn sequential_is_order_dependent_the_defect_itself() {
    let a = run_order(FORWARD, DecideMode::Sequential);
    let b = run_order(REVERSED, DecideMode::Sequential);
    assert_ne!(
        pnl_by_name(&a),
        pnl_by_name(&b),
        "the default mode answered IDENTICALLY under both symbol orders, so this fixture no \
             longer reaches the list-order dependency and \
             simultaneous_is_invariant_under_a_symbol_list_permutation is now vacuous — give both \
             tests a fixture where the cross-section binds"
    );
}

/// The default mode is the FROZEN answer, not merely an equivalent one: naming
/// `DecideMode::Sequential` explicitly must produce the identical run to a profile that names
/// nothing, on every field a fixture compares. Cheap, and it is the assertion that would
/// catch the `cross_section` indirection having quietly changed a fold's order.
#[test]
fn naming_sequential_is_byte_identical_to_the_default() {
    let named = run_order(FORWARD, DecideMode::Sequential);
    let defaulted = run_order(FORWARD, DecideMode::default());
    assert_eq!(named.final_equity.to_bits(), defaulted.final_equity.to_bits());
    assert_eq!(named.n_trades, defaulted.n_trades);
    assert_eq!(pnl_by_name(&named), pnl_by_name(&defaulted));
}

/// Keeps the leverage ceiling its strategy last read on a bar.
struct ReadsCeiling(std::sync::Arc<std::sync::Mutex<Option<vike_model::LeverageCeiling>>>);

impl Strategy<OrderBrokerSimulator> for ReadsCeiling {
    fn on_bar(&mut self, ctx: &mut OrderBrokerSimulator, _bar: &Bar) {
        *self.0.lock().unwrap() = Some(vike_model::OrderBroker::leverage_ceiling(ctx));
    }
}

/// The run's leverage ceiling, READ ONLY (`OrderBroker::leverage_ceiling`): the run's mount cap as its judge reads
/// it (a figure under 1 is none) and the leverage its gate margins at: the gate's engine-wide rate, `leverage`
/// mapped to `1/L`, the clamp's own `leverage` when the clamp mounts no gate, none when nothing margins.
#[test]
fn a_run_answers_the_leverage_ceiling_it_holds() {
    let margined = |rate: f64| vike_model::RiskLimits {
        initial_margin_requirement: Some(rate),
        ..vike_model::RiskLimits::new()
    };
    let cases = [
        ((Some(3.0), Some(4.0), None, false), (Some(3.0), Some(4.0))),
        ((Some(0.5), None, None, false), (None, None)),
        ((None, None, Some(margined(0.5)), false), (None, Some(2.0))),
        ((None, Some(5.0), None, true), (None, Some(5.0))),
    ];
    for ((max_mount_leverage, leverage, risk_limits, clamp_to_leverage), (mount, account)) in cases
    {
        let seen = std::sync::Arc::default();
        let p = StrategyEngineConfig {
            cash: 10_000.0,
            max_mount_leverage,
            leverage,
            risk_limits,
            clamp_to_leverage,
            ..Default::default()
        };
        let strategy = ReadsCeiling(std::sync::Arc::clone(&seen));
        let _ = StrategyEngine::new(vec![("AAA".to_string(), bars_of("AAA"))], strategy, p).run();
        let want = vike_model::LeverageCeiling { mount, account };
        assert_eq!(*seen.lock().unwrap(), Some(want), "{max_mount_leverage:?} {leverage:?}");
    }
}

/// Places an opening limit buy in its `on_stop` and keeps the end the run files for it: a stopped strategy hears
/// no end, so it reads the one filed.
struct BuysOnStop(std::sync::Arc<std::sync::Mutex<Option<vike_model::OrderEventKind>>>);

impl Strategy<OrderBrokerSimulator> for BuysOnStop {
    fn on_stop(&mut self, ctx: &mut OrderBrokerSimulator) {
        let (own, limit) =
            (vike_model::SymbolId::OWN, vike_model::OrderPlacement::Limit { price: 50.0 });
        vike_model::OrderBroker::place(ctx, own, "more", 1, 1.0, limit, false);
        *self.0.lock().unwrap() = ctx.seam_ended.last().map(|e| e.kind);
    }
}

/// **A stopped mount's opening order is denied with the error live's drain carries**: its `Denied` is built from the
/// one typed refusal live's drain sends it by (`vike_core`'s `DrainRefusal::risk` of
/// `RefusalExecutionRisk::MountStopped`), never the denial's own error.
#[test]
fn a_stopped_mounts_opening_order_carries_live_drains_error() {
    let bars = bars_of("AAA");
    let halted = vike_model::TradingStatus::new(
        None,
        vike_model::TradingState::Halted,
        vike_model::TradingStatusCause::Operator,
        bars[2].timestamp,
    )
    .expect("the operator's cause halts");
    let p = StrategyEngineConfig {
        cash: 10_000.0,
        trading_status: vec![halted],
        not_active_policy: vike_model::NotActivePolicy::Stop,
        ..Default::default()
    };
    let filed = std::sync::Arc::default();
    let strategy = BuysOnStop(std::sync::Arc::clone(&filed));
    let _ = StrategyEngine::new(vec![("AAA".to_string(), bars)], strategy, p).run();
    let refusal = vike_risk::RefusalExecutionRisk::MountStopped;
    let live = vike_model::OrderEventKind::Denied {
        error: vike_errors::NestedError::new(refusal.code()),
        denial: refusal.denial(),
    };
    assert_eq!(*filed.lock().unwrap(), Some(live));
}
