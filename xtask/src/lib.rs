//! The repository's build tooling, as a library — so the answer to "what does CI run" has ONE
//! implementation and three consumers (CI, the justfile, a developer at a prompt).
//!
//! # Why this crate exists
//!
//! The derivation used to live in three languages plus a hand copy: a 1,271-line Python script
//! derived the crate roster and the affected set, `scripts/ci_feature_suite.sh` (bash) was the
//! authority for the feature-lane set, and the `justfile`'s `ci_crates :=` was a hand-written copy of
//! the first, machine-checked against it by `xtask/tests/local_gate_mirrors_ci.rs`. Every
//! one of those files was correct on its own; what they could not be is ONE answer. And the Python
//! half was load-bearing in a tree whose standing rule is that there is no Python in it — which it
//! now again is not: the script was deleted in the change that pointed the workflows here.
//!
//! # What is here, and what is still elsewhere
//!
//! [`ci::plan::compute`] is the derivation, and its OUTPUT is a contract with
//! `.github/workflows/{ci,release}.yml`: the `key=value` lines [`ci::plan::Plan::render`] emits in a
//! fixed order (`crates/vike-ops/tests/release/api_docs_gate.rs` reads the set off its format string — this
//! sentence carried a count, and the count was one short), a `suites` JSON array whose order
//! becomes matrix-leg order, and one diagnostic line on stderr. Nothing else in the repository
//! re-derives any of it.
//!
//! The feature lanes' KEYS and TRIGGER SETS live here ([`ci::tables::feature_suites::FEATURE_SUITES`]); what a lane
//! RUNS is still `scripts/ci_feature_suite.sh`'s `case` arms, and the justfile's `clippy`/`features`
//! recipes are still gated as a 1:1 mirror of that script. Moving the lane COMMANDS in here is a
//! separate change with its own gate to rewrite; this crate owns the SELECTION only.
//!
//! # The one rule for editing this crate
//!
//! [`ci::tables`] is now the sole authority for the declared sets, so a new exclusion, feature lane
//! or trigger crate is ONE edit — and the argument for it belongs on the table, in that file, because
//! there is no longer a second copy to keep it in step with. `xtask/tests/ci_plan_gate.rs`
//! holds the behavioural half: the selection rules and the diff-base ladder, over planted git
//! topologies.

pub mod ci;
pub mod docs_bins;
pub mod errors_table;
#[cfg(test)]
mod errors_table_tests;
pub mod frame_tables;
pub mod frame_walk;
#[cfg(test)]
mod frame_walk_tests;
pub mod r5_check;
pub mod sdk;
