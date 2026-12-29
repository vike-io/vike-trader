//! **The tick a strategy reads, carried to the core**: what the simulator answers a strategy's tick read with
//! (`vike_simulator::StrategyEngineConfig::kept_ticks`' precedence: the `[risk]` tick, then the current kept row's,
//! then none, the owner's ruling of 2026-12-28; under `run.attach_dated_ticks` the dated properties record of the UTC
//! day comes between the first two, his of 2026-11-19), written into the engine's grid, which the core's broker
//! answers that read from (`vike_core::LiveBroker`'s `instrument_grid`: a mount's own symbol and a declared leg each
//! from its own symbol's grid, `vike_model::RiskLimits::grid_for`).
//!
//! One tick a symbol for the whole run: the grid's scalars when every slot reads the same one (a run of one slot, or
//! every slot on one `[risk]` tick), else each slot's own row with the scalars' tick unset, so a slot with no tick
//! reads none, never another slot's. A leg's row holds its tick either way (a leg with no row reads no grid). Under
//! `run.attach_dated_ticks`, a slot whose tick changes inside the run (a dated record that starts or moves in it) is
//! refused by that reason, [`RefusalBacktestProfile::RunEventsCoreTickChanges`], never run on another tick; without
//! the key no dated record is read (`params.dated_ticks` is `None`), so a slot's tick is one for the whole run.
//!
//! A slot read at its kept row's tick says so in one data warning, the simulator's
//! (`vike_simulator::NoteSimulatorData`'s `KeptTick*`, by why no dated record answered): on the core the pre-trade gate
//! rounds every priced order on the grid, so the run reads the tick whether or not its strategy asks (under
//! `run.attach_dated_ticks`, the store's records of it, once before the first bar).
//!
//! ⚠ The pre-trade gate rounds a priced order onto the grid it reads (`vike_risk::RiskGate`), so a carried tick rounds
//! the core's limit and stop prices onto it, as the live core's venue grid does, where the simulator's gate reads the
//! `[risk]` tick alone.

use vike_analytics::record::DataWarning;
use vike_marketdata::{Bar, Symbol};
use vike_model::{RiskLimits, SymbolGrid};
use vike_simulator::{NoteSimulatorData, StrategyEngineConfig};

use crate::HarnessError;
use crate::run::profile::EventsEngine;
use crate::run::refusals::RefusalBacktestProfile;

/// Write into `limits` the tick each slot of `bars` (in filing order, the first the engine's own) is read at (the
/// module doc), and answer the data warnings of the slots read at their kept row's tick. `events` is the run's word,
/// which the refusal of a tick that changes names. `bars` are each slot's own series or a view of it.
pub(super) fn carry_ticks(
    params: &StrategyEngineConfig,
    limits: &mut RiskLimits,
    bars: &[(String, impl std::ops::Deref<Target = [Bar]>)],
    events: EventsEngine,
) -> Result<Vec<DataWarning>, HarnessError> {
    let ends = bars.iter().filter_map(|(_, b)| Some((b.first()?.timestamp, b.last()?.timestamp)));
    let span = ends.fold((i64::MAX, i64::MIN), |(from, to), (f, t)| (from.min(f), to.max(t)));
    let risk = limits.tick_size;
    let read = bars
        .iter()
        .map(|(slot, _)| tick_of(params, risk, slot, span, events))
        .collect::<Result<Vec<_>, _>>()?;
    let bits = |tick: Option<f64>| tick.map(f64::to_bits);
    let first = read.first().and_then(|(tick, _)| *tick);
    // one tick for every slot: the scalars hold it (the first slot's own needs no row)
    let one = read.iter().all(|(tick, _)| bits(*tick) == bits(first));
    for ((slot, _), (tick, _)) in bars.iter().zip(&read).skip(usize::from(one)) {
        if let Some(tick) = *tick {
            let symbol = Symbol::new(slot);
            let row = limits.symbol_rows.grid(symbol).cloned().unwrap_or_default();
            limits.symbol_rows.set_grid(symbol, SymbolGrid { tick_size: Some(tick), ..row });
        }
    }
    limits.tick_size = if one { first } else { None };
    Ok(read.into_iter().filter_map(|(_, kept)| kept).map(|note| DataWarning::of(&note)).collect())
}

/// The one tick `slot` is read at over `(from, to)` (epoch ms), `risk` the `[risk]` tick: each UTC day's answer, as
/// the simulator asks it at the day's start, the same every day; with the kept-tick warning when the kept row's tick
/// answered a day. Without `run.attach_dated_ticks` (`params.dated_ticks` is `None`) no day is asked: the kept row's
/// tick answers, said once. Under the key every UTC day of every slot is asked, on purpose: it runs once, before the
/// first bar, and a failed read must refuse the run, because the gate rounds every priced order on the tick it
/// answers. The asks cost no store read each: a slot's records are read once, by one scan
/// (`crates/vike-backtest/src/run/dispatch.rs`'s `dated_ticks`), where the store serves it.
fn tick_of(
    params: &StrategyEngineConfig,
    risk: Option<f64>,
    slot: &str,
    (from, to): (i64, i64),
    events: EventsEngine,
) -> Result<(Option<f64>, Option<NoteSimulatorData>), HarnessError> {
    let kept = params.kept_ticks.iter().find(|(s, _)| s == slot).map(|(_, tick)| *tick);
    let symbol = || slot.to_string();
    if risk.is_some() {
        return Ok((risk, None));
    }
    let Some(dated) = params.dated_ticks.as_deref() else {
        return Ok((
            kept,
            kept.map(|tick| NoteSimulatorData::KeptTickUndated { symbol: symbol(), tick }),
        ));
    };
    let mut seen: Option<Option<f64>> = None;
    // the days the kept row answered: one with no record in force, one whose record states no tick
    let (mut no_record, mut no_tick) = (false, false);
    for day in from.div_euclid(vike_model::MS_PER_DAY)..=to.div_euclid(vike_model::MS_PER_DAY) {
        let record = dated(slot, day * vike_model::MS_PER_DAY);
        let tick = match record.filter(|t| *t > 0.0) {
            Some(tick) => Some(tick),
            None => {
                no_record |= record.is_none();
                no_tick |= record.is_some();
                kept
            }
        };
        match seen {
            Some(was) if was.map(f64::to_bits) != tick.map(f64::to_bits) => {
                let refusal = RefusalBacktestProfile::RunEventsCoreTickChanges {
                    word: events,
                    symbol: symbol(),
                };
                return Err(refusal.into());
            }
            Some(_) => {}
            None => seen = Some(tick),
        }
    }
    let note = kept.and_then(|tick| match (no_record, no_tick) {
        (true, true) => Some(NoteSimulatorData::KeptTickMixedDays { symbol: symbol(), tick }),
        (true, false) => {
            Some(NoteSimulatorData::KeptTickNoRecordForDays { symbol: symbol(), tick })
        }
        (false, true) => {
            Some(NoteSimulatorData::KeptTickRecordWithoutTick { symbol: symbol(), tick })
        }
        (false, false) => None,
    });
    Ok((seen.unwrap_or(kept), note))
}

#[cfg(test)]
#[path = "ticks_tests.rs"]
mod ticks_tests;
