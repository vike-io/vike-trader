//! **What the engine found wrong with its data and ran anyway, as DATA**: the two lines this crate writes into
//! `vike_analytics::TradingRecord::data_warnings` (`OrderBrokerSimulator::data_warnings`), each a [`NoteSimulatorData`]
//! variant with its catalog id (decision 0319), built at its producer and kept as a `vike_analytics::record::DataWarning`
//! (its id and its words), so the backtest plane sends the id (the harness's own lines are
//! `vike_backtest`'s `NoteBacktestData`). Cold: each is said once a symbol a run.
//!
//! Each template is the line the producer's `format!` wrote before it was typed, byte for byte (`data_notes_tests.rs`
//! pins every variant). An id is part of the published contract: keep it when the text is reworded, and add a variant
//! rather than repurpose one.

vike_errors::error_enum! {
    /// One data warning the engine writes (the module doc).
    #[derive(Debug, Clone, PartialEq)]
    pub enum NoteSimulatorData with ids NoteSimulatorDataId {
        /// An expired option whose underlying had no price by `at`: held, and settled at the underlying's first price
        /// (`crates/vike-simulator/src/engine/settlement.rs`'s module doc).
        OptionUnsettled { symbol: String, expiry_ms: i64, underlying: String, at: i64 }
            => "simulator.data.option_unsettled":
            "{symbol}: expired at {expiry_ms} with no price of its underlying {underlying} by {at}, so it was NOT \
             settled then; it stays held, marked at its own last price, until the underlying's first price settles it",
        /// A strategy read `symbol`'s tick from its current kept row, the run reading no dated properties record.
        KeptTickUndated { symbol: String, tick: f64 } => "simulator.data.kept_tick_undated":
            "{symbol}: the instrument grid this run read carried tick {tick} from the current instrument list (the \
             run reads no dated properties record)",
        /// ... a snapping run, no properties record for these dates.
        KeptTickNoRecordForDates { symbol: String, tick: f64 } => "simulator.data.kept_tick_no_record_for_dates":
            "{symbol}: the instrument grid this run read carried tick {tick} from the current instrument list (no \
             properties record for these dates)",
        /// ... a run that does not snap, no properties record in force when these UTC days began.
        KeptTickNoRecordForDays { symbol: String, tick: f64 } => "simulator.data.kept_tick_no_record_for_days":
            "{symbol}: the instrument grid this run read carried tick {tick} from the current instrument list (no \
             properties record in force when these UTC days began)",
        /// ... the dated record states no tick.
        KeptTickRecordWithoutTick { symbol: String, tick: f64 } => "simulator.data.kept_tick_record_without_tick":
            "{symbol}: the instrument grid this run read carried tick {tick} from the current instrument list (the \
             dated record states no tick)",
        /// ... a snapping run, both: no record for some dates and no tick in the record for the others.
        KeptTickMixedDates { symbol: String, tick: f64 } => "simulator.data.kept_tick_mixed_dates":
            "{symbol}: the instrument grid this run read carried tick {tick} from the current instrument list (no \
             properties record for some of these dates, and the dated record states no tick for the others)",
        /// ... a run that does not snap, both.
        KeptTickMixedDays { symbol: String, tick: f64 } => "simulator.data.kept_tick_mixed_days":
            "{symbol}: the instrument grid this run read carried tick {tick} from the current instrument list (no \
             properties record in force when some of these UTC days began, and the dated record states no tick for \
             the others)",
    }
}

#[cfg(test)]
#[path = "data_notes_tests.rs"]
mod data_notes_tests;
