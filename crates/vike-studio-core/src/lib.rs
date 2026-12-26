//! Headless Studio vocabulary, with no GUI and NO ENGINE: what a Studio run is asked and what it
//! answers, the wire conversions between those and the backtesthub's DTOs, and what a study run IS as
//! every reader shows it. `vike-studio` (the egui shell the desktop mounts) and `vike-backtesthub` (the
//! server that runs every Studio backtest and every study) both link it.
//!
//! ⚠ **The study HOST is not here since 2026-11-19.** Studies run only on the backtest server (the
//! owner's ruling of that day) and this crate is what the desktop links, so the listing, the runner, the
//! tier dispatch and the interpreted tier went to `vike-study-runner`, a crate the desktop does not link
//! (`crates/vike-ops/tests/architecture/named_run_closure_gate/fences.rs`'s `THIN_CLIENT_FENCE`). What
//! stayed is [`study_run`]'s vocabulary, which the server writes and the desktop reads.
//!
//! ⚠ **The Run PIPELINE is not here since 2026-11-10.** It runs the harness, and this crate is what
//! the desktop links: the thin client links no engine
//! (`docs/decisions/0078-one-backtest-path-studios-local-backend-is-deleted.md`'s amendment of that
//! day; `crates/vike-ops/tests/architecture/named_run_closure_gate.rs`'s thin-client fence holds it).
//! `run_slice`, the sweep and walk-forward runners, the `*_local` wire entries, the cost stamp,
//! `harness_sim::HarnessSim` and the `vike-study` CLI are `vike_backtesthub`'s now (`studio_run`,
//! `harness_sim`, `study_cli`).
//!
//! The module map (each module's own `//!` carries its argument):
//!
//! - [`spec`] — [`StrategySpec`]: Rhai source (bare or at a params table), a strategy file of the server's
//!   folder, or a built strategy file.
//! - `run` (private; its names are re-exported below) — [`DataSlice`] (venue, symbol LIST and a
//!   `vike_model::run_request::replay::ReplayKind`: bars, or the recorded quote/trade/book
//!   ticks), the store catalog folds the picker lists, why a run failed ([`RunError`]) and
//!   [`spawn_outcome`], the one worker spawn.
//! - [`studio_profile`] — a Studio run AS the profile text it sends (the slice, the test conditions, a strategy
//!   FILE, a search's grid or a walk's table) and one point of a search as its own profile: the one writer of a
//!   Studio profile (the research-cloud plan's row 5.4).
//! - [`cost_model`] — what a run's cost stamp declares beyond its profile: the unpriced terms and
//!   the realised fill mix.
//! - [`wire_run`] — the walk-forward results' conversion onto the wire and a failure's line back to its
//!   [`RunError`].
//! - [`study_run`] — a study run's manifest vocabulary: its `kind`, its typed `detail`, one metric's
//!   shape and printed form, and the note every study run carries.
//!
//! The default build is DataFusion-free; `crates/vike-studio-core/CLAUDE.md` carries what keeps it so.

pub mod cost_model;
mod run;
pub mod spec;
pub mod studio_profile;
pub mod study_run;
/// The seeded walk and the Rhai strategies the unit tests and the integration binaries share
/// (`test-support` only: a default build never compiles it).
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
// Moved here from `vike-datahub` by ruling 7 of
// `docs/superpowers/specs/2026-09-09-datahub-market-data-wire-design.md`.
pub mod wire_run;

pub use cost_model::{FillMix, NOT_MODELLED};
pub use run::{
    DataSlice, RunError, SeriesLists, UNREPLAYABLE_TICK_KIND, bar_series, depth_only_series,
    series_lists, spawn_outcome, tick_series,
};
pub use spec::{StrategySpec, empty_params, params_from_rows};
pub use study_run::{STUDY_METRICS_NOTE, STUDY_RUN_KIND};
pub use wire_run::{from_wire_walkforward_result, to_wire_walkforward_result};
