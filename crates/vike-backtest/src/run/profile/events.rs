//! **Which event engine runs a backtest** — [`EventsEngine`], the profile's `[run] events` words, and the doors
//! that read it ([`EventsDoor`]).
//!
//! `simulator` (the default, and what an absent key means) is the event simulator every run takes today. `core` is
//! the live core on a history clock (`vike_core::history::CoreStepper`), and `both` runs the two on one set of data.
//! A door that reads the key answers [`refuse_unbuilt_events`] first, in words naming the word and the door, so no
//! door hands a `core` profile to the simulator unasked. The core's driver lands door by door: `core` and `both` run
//! at the bar door (`crate::run::core_route`), and every other door keeps this refusal for both words.
//!
//! ⚠ The key is `events`, never `engine`: `[run] engine` is reserved for the vectorized backtest
//! (`engine = "events" | "vector"`), which this key does not touch.

use std::fmt;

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
    /// until that door's driver is built.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum EventsDoor {
        /// One run over bars (`crate::run::run_backtest`'s bar lane).
        Bars => "bars",
        /// One run over ticks (`crate::run::run_backtest`'s tick lane).
        Ticks => "ticks",
        /// A walk-forward, fixed, searched or combinatorial (`crate::walkforward`).
        WalkForward => "walk_forward",
        /// A parameter sweep: `crate::search::optimize::optimize`, the one funnel `crate::search::driver::sweep`, the
        /// grid and TPE pass through, and `crate::search::euler::run_paramscan_euler_execution`, which spells the
        /// search's steps out and carries the refusal itself.
        Sweep => "sweep",
        /// A permutation test (`crate::permutation`).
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

/// The first line of every door's body: the engine the run takes where its driver is built at `door` (the
/// simulator everywhere, the core and both at [`EventsDoor::Bars`]), the refusal for a word whose driver is not.
pub(crate) fn refuse_unbuilt_events(
    raw: Option<&str>,
    door: EventsDoor,
) -> Result<EventsEngine, HarnessError> {
    match (events_mode(raw)?, door) {
        (EventsEngine::Simulator, _) => Ok(EventsEngine::Simulator),
        (word @ (EventsEngine::Core | EventsEngine::Both), EventsDoor::Bars) => Ok(word),
        // a word no door is wired for yet lands here too
        (word, door) => {
            Err(HarnessError::from(RefusalBacktestProfile::RunEventsNotBuilt { word, door }))
        }
    }
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod events_tests;
