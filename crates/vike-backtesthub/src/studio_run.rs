//! What the backtesthub keeps of the Studio's run pipeline, beside the daemon that serves it: the strategy FILES a
//! run reads, saves and builds (`strategy`), and a run's whole typed answer, the cost stamp and the study entry
//! (`wire`).
//!
//! - **Strategy files** — a `.rhai` file is read and run in this process, a `.rs` file read here and handed to a
//!   sandboxed child ([`StrategyFiles`], [`RustFileBuild`]); the folder is also where a Studio's Save and a Studio's
//!   DRAFT of an unsaved editor buffer are written (`vike_strategy::file::draft`).
//! - **The answers** — `wire`'s `whole_answer` and `walkforward_answer` (what a summarized profile run is summarized
//!   from), [`to_wire_cost_model`], and [`run_study_local`], what `crate::backtesthub_server` answers `RunStudy` with.
//!
//! ⚠ **The Studio's own pipeline is gone** (the research-cloud plan's row 5.4, the owner's "yes" of 2026-12-09): the
//! slice's profile built here from the Studio's spec and slice DTOs (`slice_profile`), the single run, the sweep and
//! the walk-forward runners (`run_walkforward_slice_with_params` among them), and the `RunSlice`/`RunParamscan`/`RunWalkforward` entries. A Studio writes that profile
//! itself (`vike_studio_core::studio_profile`) and runs it through the profile verbs, so a Studio run and
//! `vike-trader backtest run` are one request, not two kept equal.
//!
//! ⚠ **This was `vike-studio-core`'s private `run` module until 2026-11-10**: it runs the harness, and that crate is
//! what the desktop links: the thin client links no engine
//! (`docs/decisions/0078-one-backtest-path-studios-local-backend-is-deleted.md`'s amendment of that day, held by
//! `crates/vike-ops/tests/architecture/named_run_closure_gate.rs`'s thin-client fence).

mod strategy;
mod wire;

pub(crate) use strategy::booted_home_dir;
pub use strategy::{
    LoadedMount, RustFileBuild, StrategyFileBuild, StrategyFileBuildCore, StrategyFileBuildVector,
    StrategyFileBuilds, StrategyFiles, declare_booted_settings_dir, loaded_file_builder,
    strategy_files_dir, strategy_roots,
};
pub use wire::{run_study_local, to_wire_cost_model};
pub(crate) use wire::{walkforward_answer, whole_answer};

#[cfg(test)]
mod tests;
