//! **Which event engine runs a backtest** — [`EventsEngine`], the profile's `[run] events` words, and the doors
//! that read it ([`EventsDoor`]).
//!
//! `simulator` (the default, and what an absent key means) is the event simulator every run takes today. `core` is
//! the live core on a history clock (`vike_core::history::CoreStepper`), and `both` runs the two on one set of data.
//! A door that reads the key answers [`refuse_unbuilt_events`] first, in words naming the word and the door, so no
//! door hands a `core` profile to the simulator unasked. The core's driver lands door by door: `core` and `both` run
//! at the bar door (`crate::run::core_route`), `core` at the sweep, walk-forward and permutation doors too (each
//! point, window and history its own run on the core), and the tick door keeps this refusal for both words. `both`
//! answers one run's record and one line naming the first difference, so a door that runs many refuses it in its own
//! words (`RefusalBacktestProfile::RunEventsBothOneRun`).
//!
//! ⚠ The key is `events`, never `engine`: `[run] engine` picks the KIND of backtest (`engine = "events" | "vector"`,
//! [`engine_mode`]; `vector` is the vectorized kernel, `crate::run::vector_route`), which this key does not touch. A
//! door reads `engine` first, and a `vector` run states no `events`.

use std::fmt;

use vike_model::run_request::engine::RunEngine;

use crate::HarnessError;
use crate::run::refusals::RefusalBacktestProfile;

vike_utility::word_enum! {
    /// WHICH event engine a run takes (`[run] events`): resolved by [`events_mode`], which owns the unknown-word
    /// refusal.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub enum EventsEngine {
        /// The event simulator (`vike_simulator::StrategyEngine`): what every run took before the key existed.
        #[default]
        Simulator => "simulator",
        /// The live core on a history clock (`vike_core::history::CoreStepper`).
        Core => "core",
        /// Both engines over the same data: the core's record answers, with one line naming the first difference or
        /// the agreement (`crate::run::core_route::both`).
        Both => "both",
    }
}

vike_utility::word_enum! {
    /// A door a backtest enters by, named in the refusal that [`EventsEngine::Core`] and [`EventsEngine::Both`] get
    /// until that door's driver is built, and in the one `both` gets at a door that runs many.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum EventsDoor {
        /// One run over bars (`crate::run::run_backtest`'s bar lane).
        Bars => "bars",
        /// One run over ticks (`crate::run::run_backtest`'s tick lane).
        Ticks => "ticks",
        /// A walk-forward, fixed, searched or combinatorial (`crate::walkforward`). `core` runs here, each window and
        /// each training point its own run on the core over the walk's one load; `both` is refused.
        WalkForward => "walk_forward",
        /// A parameter sweep: `crate::search::optimize::optimize`, the one funnel `crate::search::driver::sweep`, the
        /// grid and TPE pass through, and `crate::search::euler::run_paramscan_euler_execution`, which spells the
        /// search's steps out and carries the refusal itself. `core` runs here, each point its own run on the core
        /// over the search's one load; `both` is refused.
        Sweep => "sweep",
        /// A permutation test (`crate::permutation`). `core` runs here, each history its own run on the core; `both`
        /// is refused.
        Permutation => "permutation",
    }
}

impl fmt::Display for EventsEngine {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.word())
    }
}

impl fmt::Display for EventsDoor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.word())
    }
}

/// Resolve [`crate::run::profile::ProfileBacktestRun::events`] to an [`EventsEngine`].
///
/// A FREE function taking the raw string, for [`crate::run::profile::decide_mode`]'s reason: the construction
/// gate reads `profile.run.events` as a whole identifier, so the call spells `events_mode(profile.run.events.as_deref())`.
///
/// Absent is [`EventsEngine::Simulator`], byte-identical to before the key existed. An unrecognised word is REFUSED,
/// never read as the default: a typo would otherwise run the simulator and report success.
pub(crate) fn events_mode(raw: Option<&str>) -> Result<EventsEngine, HarnessError> {
    let Some(raw) = raw else {
        return Ok(EventsEngine::Simulator);
    };
    let other = raw.trim().to_ascii_lowercase();
    EventsEngine::from_word(&other)
        .ok_or(HarnessError::from(RefusalBacktestProfile::RunEventsUnknown { other }))
}

/// Resolve [`crate::run::profile::ProfileBacktestRun::engine`] to a [`RunEngine`]: the KIND of backtest, read before
/// [`events_mode`] picks an event run's engine. A free function taking the raw string, for [`events_mode`]'s reason.
///
/// Absent is [`RunEngine::Events`], byte-identical to before the key existed. An unrecognised word is REFUSED, never
/// read as the default: a typo would otherwise run the events and report success.
pub(crate) fn engine_mode(raw: Option<&str>) -> Result<RunEngine, HarnessError> {
    let Some(raw) = raw else {
        return Ok(RunEngine::Events);
    };
    let other = raw.trim().to_ascii_lowercase();
    RunEngine::from_word(&other)
        .ok_or(HarnessError::from(RefusalBacktestProfile::RunEngineUnknown { other }))
}

/// The first line of every door's body: the engine the run takes where its driver is built at `door` (the
/// simulator everywhere, the core and both at [`EventsDoor::Bars`], the core at the doors that run many), the
/// refusal for a word whose driver is not, and `both`'s at a door that runs many.
pub(crate) fn refuse_unbuilt_events(
    raw: Option<&str>,
    door: EventsDoor,
) -> Result<EventsEngine, HarnessError> {
    match (events_mode(raw)?, door) {
        (EventsEngine::Simulator, _) => Ok(EventsEngine::Simulator),
        (word @ (EventsEngine::Core | EventsEngine::Both), EventsDoor::Bars) => Ok(word),
        (
            EventsEngine::Core,
            EventsDoor::Sweep | EventsDoor::WalkForward | EventsDoor::Permutation,
        ) => Ok(EventsEngine::Core),
        (
            EventsEngine::Both,
            door @ (EventsDoor::Sweep | EventsDoor::WalkForward | EventsDoor::Permutation),
        ) => Err(HarnessError::from(RefusalBacktestProfile::RunEventsBothOneRun { door })),
        // a word no door is wired for yet lands here too
        (word, door) => {
            Err(HarnessError::from(RefusalBacktestProfile::RunEventsNotBuilt { word, door }))
        }
    }
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod events_tests;
