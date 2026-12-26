//! The Run VOCABULARY — what a Studio run is ASKED over (a [`DataSlice`] of a `ReplayKind`) and why it failed
//! ([`RunError`]), plus the store catalog folds the slice picker lists. Engine-free: **a Studio run IS a profile run on
//! the backtest server**, written by `crate::studio_profile` and sent through the profile verbs (the research-cloud
//! plan's row 5.4). The desktop links this crate and no engine
//! (`docs/decisions/0078-one-backtest-path-studios-local-backend-is-deleted.md`'s amendment of 2026-11-10).
//!
//! - **Data slice** — [`DataSlice`] carries a symbol LIST and a `ReplayKind`: bars at an interval,
//!   or the recorded quote/trade/book ticks the profile's tick lane replays.
//! - **Outcome** — [`RunError`] and [`spawn_outcome`], the one worker spawn the Studio waits on.

mod outcome;
mod slice;

pub use outcome::{RunError, spawn_outcome};
pub use slice::{
    DataSlice, SeriesLists, UNREPLAYABLE_TICK_KIND, bar_series, depth_only_series, series_lists,
    tick_series,
};
