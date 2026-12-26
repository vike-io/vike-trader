//! `carry_ticks`: where each slot's tick lands in the engine's grid (the scalars, a slot's own row), the kept-tick
//! warning, and the one refusal left, a tick that changes inside the run.

use std::sync::Arc;

use vike_marketdata::test_support::flat_bar_unit_volume;

use super::*;

const DAY: i64 = vike_model::MS_PER_DAY;

/// Two days of one bar each for every slot of `slots`.
fn bars(slots: &[&str]) -> Vec<(String, Vec<Bar>)> {
    let two = vec![flat_bar_unit_volume(0, 100.0), flat_bar_unit_volume(DAY, 100.0)];
    slots.iter().map(|slot| (slot.to_string(), two.clone())).collect()
}

/// `kept` as the run's kept rows' ticks.
fn kept(kept: &[(&str, f64)]) -> StrategyEngineConfig {
    let kept_ticks = kept.iter().map(|(slot, tick)| (slot.to_string(), *tick)).collect();
    StrategyEngineConfig { kept_ticks, ..StrategyEngineConfig::default() }
}

/// Each of `slots`' tick as the grid answers it (`RiskLimits::grid_for`), bits.
fn grid(limits: &RiskLimits, slots: &[&str]) -> Vec<Option<u64>> {
    slots.iter().map(|s| limits.grid_for(Symbol::new(s)).tick_size.map(f64::to_bits)).collect()
}

fn bits(ticks: &[Option<f64>]) -> Vec<Option<u64>> {
    ticks.iter().map(|t| t.map(f64::to_bits)).collect()
}

/// The dated properties record a run reads: `read` answers a slot's tick on a UTC day's start.
type Dated = Arc<dyn Fn(&str, i64) -> Option<f64> + Send + Sync>;

fn dated(read: impl Fn(&str, i64) -> Option<f64> + Send + Sync + 'static) -> Option<Dated> {
    Some(Arc::new(read))
}

#[test]
fn one_tick_for_every_slot_is_the_scalars_and_a_legs_row() {
    let params = kept(&[("BTCUSDT", 0.5), ("ETHUSDT", 0.5)]);
    let mut limits = RiskLimits::default();
    let pair = bars(&["BTCUSDT", "ETHUSDT"]);
    let warnings = carry_ticks(&params, &mut limits, &pair, EventsEngine::Core).expect("held");
    assert_eq!(limits.tick_size, Some(0.5), "the scalars hold the one tick");
    assert_eq!(
        limits.symbol_rows.grid(Symbol::new("BTCUSDT")),
        None,
        "the first slot's own needs no row"
    );
    // the leg-row branch: a leg reads its own row, never the scalars
    let leg = limits.symbol_rows.grid(Symbol::new("ETHUSDT")).expect("the leg's row");
    assert_eq!(leg.tick_size, Some(0.5));
    assert_eq!(warnings.len(), 2, "each slot read at its kept row's tick says so: {warnings:?}");
}

#[test]
fn slots_on_two_ticks_each_read_their_own_row() {
    let params = kept(&[("BTCUSDT", 0.5), ("ETHUSDT", 0.01)]);
    let mut limits = RiskLimits::default();
    let slots = ["BTCUSDT", "ETHUSDT", "NOTICKUSDT"];
    carry_ticks(&params, &mut limits, &bars(&slots), EventsEngine::Core)
        .expect("a portfolio on two ticks runs");
    assert_eq!(limits.tick_size, None, "no scalar a slot with no tick could read");
    assert_eq!(grid(&limits, &slots), bits(&[Some(0.5), Some(0.01), None]));
}

#[test]
fn a_first_slot_with_no_tick_lends_none_to_the_others() {
    let params = kept(&[("ETHUSDT", 0.01)]);
    let mut limits = RiskLimits::default();
    let slots = ["BTCUSDT", "ETHUSDT"];
    carry_ticks(&params, &mut limits, &bars(&slots), EventsEngine::Core).expect("held");
    assert_eq!(grid(&limits, &slots), bits(&[None, Some(0.01)]));
}

#[test]
fn the_risk_tick_is_every_slots_and_no_warning() {
    let params = kept(&[("BTCUSDT", 0.5), ("ETHUSDT", 0.01)]);
    let mut limits = RiskLimits { tick_size: Some(0.1), ..RiskLimits::default() };
    let slots = ["BTCUSDT", "ETHUSDT"];
    let warnings =
        carry_ticks(&params, &mut limits, &bars(&slots), EventsEngine::Core).expect("held");
    assert_eq!(limits.tick_size, Some(0.1));
    assert_eq!(grid(&limits, &slots), bits(&[Some(0.1), Some(0.1)]));
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// The kept-tick warning names why no dated record answered: the simulator's words for each.
#[test]
fn a_kept_tick_says_why_no_dated_record_answered() {
    let tick = 0.5;
    let symbol = "BTCUSDT".to_string();
    let undated = carry_ticks(
        &kept(&[("BTCUSDT", tick)]),
        &mut RiskLimits::default(),
        &bars(&["BTCUSDT"]),
        EventsEngine::Core,
    );
    let note = NoteSimulatorData::KeptTickUndated { symbol: symbol.clone(), tick };
    assert_eq!(undated, Ok(vec![DataWarning::of(&note)]));
    let cases: [(Option<Dated>, NoteSimulatorData); 3] = [
        (
            dated(|_, _| None),
            NoteSimulatorData::KeptTickNoRecordForDays { symbol: symbol.clone(), tick },
        ),
        (
            dated(|_, _| Some(0.0)),
            NoteSimulatorData::KeptTickRecordWithoutTick { symbol: symbol.clone(), tick },
        ),
        (
            dated(|_, at| (at >= DAY).then_some(0.0)),
            NoteSimulatorData::KeptTickMixedDays { symbol: symbol.clone(), tick },
        ),
    ];
    for (dated_ticks, note) in cases {
        let params = StrategyEngineConfig { dated_ticks, ..kept(&[("BTCUSDT", tick)]) };
        let mut limits = RiskLimits::default();
        let warnings = carry_ticks(&params, &mut limits, &bars(&["BTCUSDT"]), EventsEngine::Core);
        assert_eq!(warnings, Ok(vec![DataWarning::of(&note)]));
        assert_eq!(limits.tick_size, Some(tick));
    }
    // a dated record's own tick answers every day: no warning
    let params = StrategyEngineConfig {
        dated_ticks: dated(|_, _| Some(0.25)),
        ..kept(&[("BTCUSDT", tick)])
    };
    let mut limits = RiskLimits::default();
    let held = carry_ticks(&params, &mut limits, &bars(&["BTCUSDT"]), EventsEngine::Core);
    assert_eq!(held, Ok(Vec::new()));
    assert_eq!(limits.tick_size, Some(0.25));
}

/// Under `core` and under `both` alike, the refusal names the word the run wrote.
#[test]
fn a_tick_that_changes_inside_the_run_is_refused() {
    let params = StrategyEngineConfig {
        dated_ticks: dated(|_, at| Some(if at < DAY { 0.5 } else { 0.25 })),
        ..StrategyEngineConfig::default()
    };
    for word in [EventsEngine::Core, EventsEngine::Both] {
        let refusal =
            RefusalBacktestProfile::RunEventsCoreTickChanges { word, symbol: "BTCUSDT".into() };
        let said = refusal.to_string();
        assert!(said.contains(&format!("run.events = \"{word}\" holds one tick")), "{said}");
        let answer = carry_ticks(&params, &mut RiskLimits::default(), &bars(&["BTCUSDT"]), word);
        assert_eq!(answer, Err(HarnessError::from(refusal)));
    }
}
