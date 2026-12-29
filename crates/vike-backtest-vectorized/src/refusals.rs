//! The refusals this crate words for a person and the one line a sized run's record says of itself, declared once
//! (`vike_errors::error_enum!`, decision 0301): each variant carries its ONE text and its id, published in the
//! workspace's `refusals.json`.
//!
//! The doors keep their `String` answers (`crate::VectorBacktestEngine::run_over_bars_with_commissions`): each is
//! the variant's BARE text (`to_string()`), as a study file shows it. Decide on the variant, never on its words.

vike_errors::error_enum! {
    /// A refusal of a vector run's inputs: this module's doc.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RefusalBacktestVectorized with ids RefusalBacktestVectorizedId {
        /// A kept-row commission list that is neither empty nor one schedule a column (`crate::commission_schedules_of`).
        KeptRowCommissionsNotOneAColumn { given: usize, columns: usize }
            => "backtest_vectorized.kept_row_commissions_not_one_a_column":
            "{given} kept-row commission schedule(s) for {columns} column(s): one a column, or none",
        /// A sized run's sizes that are not one a column (`crate::VectorBacktestEngine::run_sized`).
        SizesNotOneAColumn { given: usize, columns: usize }
            => "backtest_vectorized.sizes_not_one_a_column":
            "{given} size(s) for {columns} column(s): one a column",
    }
}

vike_errors::error_enum! {
    /// One line a sized run adds to its record's data warnings (`vike_analytics::TradingRecord::data_warnings`):
    /// what the record holds less of than the run did.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum NoteBacktestVectorized with ids NoteBacktestVectorizedId {
        /// A sized run keeps its newest `kept` denials (`vike_execution::DENIED_ORDERS_KEPT`, the core's number);
        /// it denied `total`. The core's record says the same of its own in
        /// `backtest.events.core_denials_truncated`.
        DenialsTruncated { kept: usize, total: u64 } => "backtest_vectorized.denials_truncated":
            "the vectorized kernel denied {total} orders and keeps the newest {kept}, so of its denials the \
             record's dropped orders list those {kept} alone",
    }
}
