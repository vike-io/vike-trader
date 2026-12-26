//! **A run's ESTIMATE, in CPU units** (decision 0330; 1 unit = 1 CPU-second of the research cloud's box): what
//! `Request::PriceRun` answers before anything runs, and the number a metered submit is checked by (a job estimated past
//! its tariff's cap, or past what its user has left, is refused, nothing queued).
//!
//! The estimate is the run's EVENT-PASSES (each instrument's events in the window times the passes over them: a search's
//! variants, a walk's windows; `vike_backtest::run::data_plan::run_events`) times the strategy's CPU per event-pass,
//! read off the user's own last runs of the same strategy file ([`PriceBasis::History`]), else a reference rate
//! measured on the box ([`PriceBasis::Reference`]), plus a build when the `.rs` text is not built yet. The backtesthub
//! computes it (`crates/vike-backtesthub/src/backtesthub_server/estimate.rs`); this module is only the answer's shape
//! and the reference table every client shows ([`REFERENCE`]), so the Studio and MCP read them with no engine linked.
//! A repeat answered from a saved run costs 0 whatever its estimate: only the run's dispatch knows that.

use serde::{Deserialize, Serialize};

/// What a run is estimated to spend: [`Self::units`] in all, how that was found, and each instrument's passes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct RunPrice {
    /// The estimate in CPU units, at least 1: the passes at [`Self::basis`]'s rate, rounded up once, plus
    /// [`Self::build_units`].
    pub units: u64,
    /// Where the rate came from.
    pub basis: PriceBasis,
    /// The run's event-passes: the sum of every [`RunPriceInstrument::passes`] (0 for a study, which is estimated
    /// whole).
    pub passes: u64,
    /// The units a build of a `.rs` text not built yet adds (0 when every text is built).
    pub build_units: u64,
    /// One row per instrument the run reads, in the plan's series order (empty for a study).
    pub per_instrument: Vec<RunPriceInstrument>,
}

/// Where an estimate's rate came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum PriceBasis {
    /// The user's own last `runs` runs of the same strategy file (of the same study), their CPU per event-pass.
    History { runs: u32 },
    /// No run of it yet: the reference rate of `case`, measured on the research cloud's box.
    Reference { case: ReferenceCase },
    /// A data plan answered in place of the run: nothing runs, 0 units.
    NothingRuns,
}

/// The reference RATE an estimate with no history takes (measured on the research cloud's box, 2026-12-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum ReferenceCase {
    /// A `.rs` strategy over bars: 3 µs per event-pass.
    RustBars,
    /// A `.rhai` strategy over bars: 10 µs per event-pass.
    RhaiBars,
    /// Any tick replay: 0.4 µs per event-pass (the engine's floor; a per-tick strategy's own CPU comes with its
    /// history).
    Ticks,
    /// A study with no run of it yet: 10 units whole.
    Study,
}

/// One row of [`REFERENCE`]: an example run and what it spends, `units_min` to `units_max` (one number when equal).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct ReferenceRow {
    /// The example.
    pub example: ReferenceExample,
    /// The fewest units it spends.
    pub units_min: u64,
    /// The most units it spends.
    pub units_max: u64,
}

/// The examples of the reference table ([`REFERENCE`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub enum ReferenceExample {
    /// A simple strategy over a year of hourly bars.
    SimpleHourlyYear,
    /// A simple strategy over a month of minute bars.
    SimpleMinuteMonth,
    /// A heavy strategy (a 1,458-line neural net) over a month of minute bars.
    HeavyMinuteMonth,
    /// One day of trades replayed tick by tick (3.66 M trades).
    TickDay,
    /// The build of a `.rs` text not built yet.
    Compile,
    /// An LSTM study over a year of hourly bars.
    LstmStudyHourlyYear,
    /// A repeat answered from a saved run.
    RepeatFromSavedRun,
    /// The first build after a new strategy SDK: the server's, never the user's.
    FirstBuildAfterNewSdk,
}

impl ReferenceExample {
    /// The example in words, for a person (the one display: the Studio, MCP and the CLI show these).
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            ReferenceExample::SimpleHourlyYear => "a simple strategy, 1h bars, 1 year",
            ReferenceExample::SimpleMinuteMonth => "a simple strategy, 1m bars, 1 month",
            ReferenceExample::HeavyMinuteMonth => {
                "a heavy strategy (a neural net), 1m bars, 1 month"
            }
            ReferenceExample::TickDay => "one day of ticks (3.66 M trades)",
            ReferenceExample::Compile => "the build of a new .rs text",
            ReferenceExample::LstmStudyHourlyYear => "an LSTM study, 1h bars, 1 year",
            ReferenceExample::RepeatFromSavedRun => "a repeat answered from a saved run",
            ReferenceExample::FirstBuildAfterNewSdk => {
                "the first build after a new SDK (the server's)"
            }
        }
    }
}

/// **The reference table every user sees** (decision 0330's evidence, measured on the research cloud's box on
/// 2026-12-15): what typical runs spend, in units. MCP's `quota` (`reference`), the Studio's price hint and
/// `vike-trader backend cloud` show it; the site's tariff page copies it.
pub const REFERENCE: [ReferenceRow; 8] = [
    ReferenceRow { example: ReferenceExample::SimpleHourlyYear, units_min: 1, units_max: 1 },
    ReferenceRow { example: ReferenceExample::SimpleMinuteMonth, units_min: 1, units_max: 1 },
    ReferenceRow { example: ReferenceExample::HeavyMinuteMonth, units_min: 12, units_max: 12 },
    ReferenceRow { example: ReferenceExample::TickDay, units_min: 2, units_max: 2 },
    ReferenceRow { example: ReferenceExample::Compile, units_min: 2, units_max: 5 },
    ReferenceRow { example: ReferenceExample::LstmStudyHourlyYear, units_min: 10, units_max: 10 },
    ReferenceRow { example: ReferenceExample::RepeatFromSavedRun, units_min: 0, units_max: 0 },
    ReferenceRow { example: ReferenceExample::FirstBuildAfterNewSdk, units_min: 0, units_max: 0 },
];

/// One instrument's share of a [`RunPrice`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ws-schema", derive(schemars::JsonSchema))]
pub struct RunPriceInstrument {
    /// Who its series are kept under (the store's `venue=` word on the wire).
    pub venue: vike_model::SeriesOrigin,
    /// Its symbol as the store names it.
    pub symbol: String,
    /// The events one pass of the run reads of it over the run's window: its bars, or its trades, quotes and book
    /// events, counted from the store's series facts (no bar is read to count them).
    pub events: u64,
    /// Its event-passes: its events times every variant and window of the run over it.
    pub passes: u64,
}
