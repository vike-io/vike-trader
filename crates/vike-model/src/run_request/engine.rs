//! **Which KIND of backtest a run is**: [`RunEngine`], the profile's `run.engine` words (`events`, `vector`).
//!
//! Here, below the harness that forks on it (`crates/vike-backtest/src/run/profile/events.rs`'s `engine_mode`) and
//! the surfaces that show it (a result's stamp `run.engine`, `vike_analytics::realism::ENGINE_KEY`), so each reads one
//! roster instead of spelling the words. Not `run.events`, which picks the EVENT engine (the simulator or the live
//! core) of an `events` run: this key picks between an event run and the vectorized kernel, and what the kernel does
//! to a fill stays the kernel's (`vike_backtest_vectorized::VectorBacktestEngine`).

vike_utility::word_enum! {
    /// The kind of backtest: an event run, or the vectorized kernel over the same profile.
    ///
    /// A result's LABEL too (`vike_analytics::paramscan::ParamscanReport::engine`, the walk-forward report's and
    /// their wire twins): its word in a readable document (a saved run's JSON, `--json`), its place in a binary
    /// body (msgpack between our processes). A document with no such field is an event run ([`Self::is_events`]
    /// keeps the field out of one), so every result written before the label existed reads as it was.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "snake_case", remote = "Self")]
    #[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema), schemars(rename = "RunEngine"))]
    pub enum RunEngine {
        /// An event run, on the engine `run.events` names: what every run was before the key existed.
        #[default]
        Events => "events",
        /// The vectorized kernel: the strategy file's `vector` signals over the whole history at once, each filled at
        /// the next bar's open. History only, never live.
        Vector => "vector",
    }
}

// Its place on a binary wire, its word in JSON (`crate::binary_coded_enum!`; pinned in `engine_tests.rs`). A place is
// FORMAT: a new kind is appended, never inserted.
crate::binary_coded_enum!(RunEngine);

impl RunEngine {
    /// Whether this is an event run: the kind a result carries no label for (a field's `skip_serializing_if`).
    #[must_use]
    pub fn is_events(&self) -> bool {
        *self == RunEngine::Events
    }
}

impl std::fmt::Display for RunEngine {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.word())
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod engine_tests;
