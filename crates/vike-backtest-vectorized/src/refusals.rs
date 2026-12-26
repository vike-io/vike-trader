//! The refusals this crate words for a person, declared once (`vike_errors::error_enum!`, decision 0301): each
//! variant carries its ONE text and its id, published in the workspace's `refusals.json`.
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
    }
}
