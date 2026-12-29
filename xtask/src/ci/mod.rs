//! Compute the CI test/clippy plan for a push or a PR — the ONE implementation of it.
//!
//! # The output contract
//!
//! [`plan::Plan::render`] emits, in this order, the `key=value` lines `.github/workflows/ci.yml`'s `plan`
//! job turns into job outputs (no count here: `crates/vike-ops/tests/release/api_docs_gate.rs` reads the set
//! off `render`'s format string, and a count written beside it rots):
//!
//!   * `any`      — "true" if there is anything to test this run (gates the `test` job)
//!   * `crates`   — a ready-to-use `-p a -p b …` fragment of the affected CI crates
//!   * `roster`   — the same fragment over the WHOLE derived roster ([`roster::ci_crates`]), whatever the
//!     change touched: what the `test` job BUILDS, documents and lints. See [`plan::Plan::roster`]. One
//!     exception: a pull request that changes no strategy-visible file builds it without
//!     [`tables::roster::STRATEGY_LAB_CRATE`] ([`selection::strategy_lab_touched`]), and says so on stderr
//!   * `tests`    — a nextest filterset selecting exactly the `crates` set's tests out of that
//!     build ([`roster::nextest_filter`]): what the `test` job RUNS. Empty when `crates` is empty
//!     (one crate's term may be narrowed to some of its gates: [`ops_gates`])
//!   * `halves`   — the `test` job's matrix, one line of JSON: per half of the workspace
//!     ([`tables::halves`]) with a test to run, its slice of `roster` to build, of `tests` to run and the runner
//!     label it runs on. A half with nothing to run has no row
//!   * `suites`   — JSON array of feature-suite MATRIX LEGS: each entry is one suite key, or
//!     several space-separated keys packed into one job by [`selection::pack_suites`] over
//!     [`tables::suite_rules::SUITE_COST_SECONDS`] (ci.yml passes the entry to `scripts/ci_feature_suite.sh`
//!     unquoted, so the shell hands the script one key per argument). A `pull_request` plan leaves out
//!     [`tables::suite_rules::POST_MERGE_SUITES`], except a suite whose own crates link a package the change moved
//!     ([`selection::post_merge_dropped`]); `push`, `merge_group`, `workflow_dispatch` and `CI_FULL=1` keep them
//!   * `datahub`  — the `datahub-all` job, the data side's feature job (the guards over the hubs' trees, the client's data
//!     half alone, the hist store's lints and vike-backfill's tests, the lints of vike-backtest and vike-backtesthub): a
//!     direct edit of one of [`tables::roster::DATAHUB_ALL_CRATES`], or a linkable edit of a crate the job only reads
//!     ([`tables::roster::DATAHUB_ALL_DEPENDENCY_CRATES`]) ([`selection::datahub_affected`])
//!   * `tradehub` — the `tradehub-all` job, the trading side's feature job (the guards over the shipped trees, the client's
//!     trade half alone, `cargo check --workspace --bins`): a linkable edit at or below
//!     one of [`tables::roster::TRADEHUB_ALL_CLOSURE_CRATES`] ([`selection::tradehub_affected`])
//!   * `core`     — the the latency box latency gate, one rule for every event: a source edit of a
//!     [`selection::measured_crates`] member, a `Cargo.lock` entry of their normal closure
//!     ([`selection::latency_lock_moved`]), the text of `ci.yml`'s `latency:` job
//!     ([`selection::latency_job_moved`]), the root manifest's `[profile.*]` tables
//!     ([`selection::latency_profile_moved`]), the toolchain pin, `.cargo/` or the verdict script. NOT
//!     "vike-core is affected" — see [`selection::latency_affected`]. A source edit that changes only
//!     comments is no edit to it ([`rust_comments`], decision 0139)
//!   * `latency_reuse` — on a pull request whose `core` holds, the receipt the job prints instead of
//!     measuring, when the same rule asked of the merge commit of that pull request's newest green
//!     measurement says nothing measured moved (decision 0130, verdict 9); empty = it measures
//!   * `app`     — the vike-desktop compile gate
//!   * `lightgbm` — the the CI box LightGBM job: a DIRECT edit of a [`tables::roster::LIGHTGBM_CRATES`]
//!     crate (`vike-ml-prediction`, `vike-ml-training`, `vike-strategy-sandbox`), of a
//!     [`tables::readers::LIGHTGBM_JOB_INPUTS`] file (its own scripts) or under a
//!     [`tables::readers::LIGHTGBM_JOB_INPUT_TREES`] tree (the book), or the text of its own
//!     steps in `ci.yml`'s `side-a` job ([`global_parts::output_moved`]), never the closure and never a global
//!     file alone ([`selection::lightgbm_affected`])
//!
//! No output plans the API reference: it is built ON DEMAND only (decision 0282), by
//! `.github/workflows/api-docs.yml` or `just api-docs`, and neither `ci.yml` nor `release.yml` builds it.
//!
//! After a RED run of the same pull request the plan may be INCREMENTAL (decision 0278, [`red_run`]): every
//! output is planned from the tree the red run tested instead of the base, `tests` also selects exactly the
//! tests that failed there ([`red_run::RedRun::filter`]), and `crates` names what the verdict COVERS: this plan's
//! crates plus the ordinary plan's, which `scripts/pr_freshness.sh`'s tier D reads. Any doubt is the ordinary plan.
//! A latency measurement is never carried: `core` also holds when the ordinary plan's does, and `latency_reuse`
//! is then that plan's, because a red run's `latency` job succeeds unmeasured behind a failed job on its box.
//!
//! Since decision 0142 each job-gating output (and `tests=`, as the whole roster) is also true when the
//! text of that job's own block in `ci.yml` moved ([`global_parts::workflow_jobs_moved`], one table:
//! [`tables::escalation::CI_WORKFLOW_JOBS`]), and a suite key when its own `case` arm moved
//! ([`global_parts::suite_arms_moved`]).
//!
//! ⚠ This output shape is a CONTRACT with `.github/workflows/{ci,release}.yml`, not an internal
//! detail: those files consume the lines by name and nothing else re-derives them. It was
//! developed to be byte-identical to the Python planner it replaced — measured over 58 hermetic
//! scenarios and 6 real-repository plans on Linux, stdout AND stderr, diagnostic included — which is
//! what made the switch a one-line diff in each workflow rather than a rewrite. That equivalence was
//! the migration's evidence and is now history: this file is the authority, and
//! `xtask/tests/ci_plan_gate.rs` holds what survived it.
//!
//! # Selection
//!
//! The same rule for a PR and for a push to main (a push just diffs against the pre-push SHA instead
//! of the PR's merge base):
//!
//!   * only the crates a changed file OWNS, plus every crate that (transitively) depends on them
//!     through a NORMAL dep — so a break downstream is never missed — intersected with the CI roster.
//!     Dev-dependents are added ONE hop (see [`graph::affected_from`]). A test-target source, a `cfg(test)`
//!     module and a crate document (`.md` inside a crate, [`graph::is_crate_document`]) select their crate
//!     without that walk. A `.rs` file whose edit changes only comments ([`rust_comments`], decision 0139)
//!     selects its crate into the LANE alone: no walk, no feature suite, no job, no latency run.
//!   * ESCALATIONS to the FULL roster, so narrowing can never silently under-test: a workspace-global
//!     file ([`selection::escalates`]: [`tables::escalation::GLOBAL_PREFIXES`] minus the still-present files
//!     [`tables::escalation::is_global_exempt`] exempts), EXCEPT a purely additive `Cargo.lock`-only change;
//!     a global file whose WHOLE change is whole-line `#` comments and blank lines is NOT a global edit
//!     ([`selection::comment_only_global`]: it plans the gate crate into the lane, no roster, suite or latency run);
//!     a root `Cargo.toml` change confined to `[workspace.dependencies]` (with its `Cargo.lock`) plans the members
//!     whose resolved closure holds a moved package instead ([`workspace_deps::consumers`]);
//!     an edit of `ci.yml` or of the feature-suite script that [`global_parts`] can split (decision 0142)
//!     fires the jobs whose block, or the suites whose `case` arm, it moved, plus the gate crates and the
//!     file's readers in the lane (the header, the `plan:` block, a `needs:`/`if:`, a job added or removed,
//!     and every doubt still escalate);
//!     an unresolvable diff base; or `CI_FULL=1`, the manual escape hatch.
//!   * INPUT READERS: a changed file that owns no crate but is READ by some crate's tests pulls
//!     that crate into the test LANE ([`selection::lane_crates_for`]) — never into `affected`, so it fires no
//!     feature suite. That is what an exempted `scripts/` path selects instead of the full roster. A reader
//!     whose read is ONE test binary ([`tables::readers::LANE_INPUT_READER_BINARIES`]) runs that binary alone
//!     when nothing else plans its crate ([`plan::Plan::lane_binaries`]; only `tests=` narrows).
//!   * PER-GATE TRIGGERS: `vike-ops` is a CRATE of gates (modules of one test binary per role folder), and the
//!     `test` job's filter may name only some of them ([`ops_gates::select`], rows in [`tables::gate_triggers::GATE_TRIGGERS`]). The
//!     crate stays in `crates=` and in the roster build either way; only `tests=` narrows, and only when
//!     the change is one the rows can judge (every doubt runs every gate); an edit of a crate also selects the
//!     gates whose code links it ([`tables::gate_triggers::GateTrigger::links`]).
//!   * THE SHIPPED-STRATEGIES CHECK ([`tables::roster::STRATEGY_LAB_CRATE`], whose build compiles every
//!     shipped strategy file) follows the strategy-visible surface, not the closure
//!     ([`selection::strategy_lab_touched`]; decision 0296: the lab's own code or the strategy boundary,
//!     never a shipped strategy file (the owner's ruling of 2026-11-19: the SDK cut checks those) nor a
//!     crate a strategy compiles against): a change on it plans the lab on every event, and a pull
//!     request with none leaves it out of `crates=`, `tests=` and `roster=` unless it escalates.
//!   * SPAWNED BINARIES are not a selection rule any more. A crate whose tests spawn another crate's
//!     shipped binary needs that binary BUILT, and the `test` job builds the whole roster
//!     ([`plan::Plan::roster`]) whatever it runs; [`tables::roster::BINARY_DRIVER_COMPANIONS`] records the edge
//!     cargo cannot see, and argues (with the measurement) why its old force-add into the lane went.
//!
//! The affected crates run in ONE `test` job with a leg per HALF of the workspace (`halves`, the owner's ruling
//! of 2026-11-22): each leg builds its half's slice of the roster and runs its slice of the filter on that half's
//! one runner, whose `target/` only that half builds. Parallelism inside a leg comes from cargo + nextest using
//! every CPU of the runner's slice.

pub mod git;
pub mod global_parts;
pub mod graph;
pub mod lockfile;
pub mod ops_gates;
pub mod plan;
pub mod red_run;
pub mod roster;
pub mod rust_comments;
pub mod selection;
// The strategy builder's source-hash walk, the SAME file its `build.rs` runs, compiled in by path (std
// only, so this crate still takes no `vike-*` dependency): the strategy lab's surface is what it watches
// (`selection::strategy_surface`, the boundary's half) and the SDK report reads (`crate::sdk`), never a
// second copy of the walk. `allow`, not `expect`: which of its items this crate leaves unread is the other
// file's business.
#[path = "../../../crates/vike-rust-strategy/build/source_hash.rs"]
#[allow(dead_code, clippy::allow_attributes)]
pub(crate) mod source_hash;
pub mod tables;
pub mod workspace_deps;
pub mod yaml_comments;

use std::collections::BTreeSet;

/// The prefix on the one diagnostic line this tool writes to stderr.
///
/// It read `ci_affected:` for as long as the Python planner existed, so the two could be compared
/// verbatim. That file is gone, and a prefix naming a deleted script sends the next reader of a CI
/// log looking for something that is not there — so it names the thing it IS.
pub const DIAG_PREFIX: &str = "ci-plan:";

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

#[cfg(test)]
mod docs_roster_tests;
#[cfg(test)]
mod red_run_tests;
