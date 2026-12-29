//! The paths that escalate a change to the full matrix or the latency gate, and the exemptions.

/// The NON-crate files that fire the latency gate WHATEVER their change, on every event (decision
/// 0130: one rule for a pull request, a push to main and the merge queue). Deliberately much narrower
/// than [`GLOBAL_PREFIXES`], and each entry earns its place:
///
///   * `rust-toolchain` — the compiler, i.e. the codegen. The gate builds `--release`.
///   * `.cargo/` — the committed Windows-scoped cargo config: RUSTFLAGS / target-cpu / the linker
///     choice all live there. It carries no SETTING today (every knob measured so far is in its
///     rejected list), but a PATH is all this trigger can see, so a code edit to it fires the gate
///     (a `#`-comment-only edit does not: [`super::super::selection::comment_only_global`]).
///   * `scripts/latency_contention.sh` — the gate's own VERDICT: it reads `/proc/pressure/cpu`
///     around each attempt and decides the job's exit code (pass, fail, or "unmeasurable"). Only
///     the latency job runs it, so an edit to it is tested by nothing else that can re-measure —
///     `crates/vike-ops/tests/ci/latency_contention_gate.rs` runs its `--selftest` and pins its call
///     sites, but cannot run it against a real p99. `xtask/tests/ci_plan_gate/workflow_scripts.rs`
///     requires every script a pull-request job runs to keep a job on its own change, and this row
///     is how this one keeps the `latency` job.
///   * `scripts/latency_bytes.sh` — whether the job measures at all (decision 0130, verdict 10); only
///     that job runs it, so the same row is how an edit of it runs on its own change. Its own text is in
///     the key it compares, so that run measures.
///
/// `Cargo.lock` is NOT matched by name: a lockfile edit fires only when it changes a package entry
/// of the measured crates' normal closure ([`super::super::selection::latency_lock_moved`]).
///
/// EXCLUDED, with the reason (each was checked, not assumed):
///
///   * the root `Cargo.toml` by NAME — a row until decision 0130. It fires only when the text of its
///     `[profile.*]` tables changes ([`super::super::selection::latency_profile_moved`]); every other
///     edit of it matters only through the lock it resolves. ⚠ That leaves a feature-only
///     `[workspace.dependencies]` edit unmeasured until a later change fires the gate; the decision
///     record states it as an accepted risk.
///   * `.github/workflows/ci.yml` by NAME — a row until decision 0130. It fires only when the text
///     of its `latency:` job block changes ([`LATENCY_JOB_WORKFLOW`], [`LATENCY_JOB_KEY`],
///     [`super::super::selection::latency_job_moved`]): an edit of another job is not a change of
///     how the gate measures.
///   * `rustfmt.toml` — formatting; cannot reach codegen.
///   * `deny.toml` — read by `cargo deny`, never by rustc.
///   * `justfile` — local recipes. CI derives its own plan and does not read it.
///   * `xtask/` — the planner itself; it left with its row in `GLOBAL_PREFIXES`, which says why.
///   * every OTHER `scripts/` file — none of them is run by the latency job (`ci_feature_suite.sh`,
///     `ci_lockfile_gate.sh` and the rest drive other jobs). ⚠ This line read "`scripts/*` drive
///     OTHER jobs" while the latency job was running `latency_contention.sh` unnamed above.
///   * `.github/*` (other) — the other workflows (release/deny/jforex-bridge/ctrader-proto), plus
///     the `rust-ci-setup` composite action, which the `plan` job deliberately does NOT use.
///   * `docs/`, `CLAUDE.md`, `CODEOWNERS` — prose.
pub const LATENCY_GLOBAL_PREFIXES: &[&str] =
    &["rust-toolchain", ".cargo/", "scripts/latency_contention.sh", "scripts/latency_bytes.sh"];

/// The workflow that holds the latency gate's own job: an edit of it fires the gate only when the
/// text of that job's block moved ([`super::super::selection::latency_job_moved`]).
pub const LATENCY_JOB_WORKFLOW: &str = ".github/workflows/ci.yml";

/// The key of the latency gate's job in [`LATENCY_JOB_WORKFLOW`]: its block runs from the line
/// `  latency:` to the next non-blank line indented two spaces or less (the next job's key, or the
/// comment that opens it).
pub const LATENCY_JOB_KEY: &str = "latency";

/// Paths that invalidate the narrow selection entirely and escalate to the FULL crate matrix.
///
/// ⚠ `settings/` WAS here until 2026-10-06. It stood because a committed file there was a RUNTIME
/// input to every test with no crate of its own to select by: `vike_paths::state_path`'s
/// `project_settings_dir` walk, started anywhere inside the checkout, answered `<repo>/settings/`.
/// It left because decision 0086 made every settings file dead, `.gitignore` ignores `/settings/`
/// whole and #2544 deleted the four tracked TOMLs: nothing under `settings/` is tracked or read, so
/// a change there selects nothing because there is nothing it could break. Put it back if a
/// tracked file under `settings/` is ever read again.
///
/// ⚠ `xtask/` WAS here until 2026-10-06 — in this list AND in [`LATENCY_GLOBAL_PREFIXES`] — and the
/// owner took it out (*"WE NEED TO GET RID OF THIS - I DONT SEE VALUES FROM IT JUST TIME WASTING"*).
/// It stood for a SELF-REFERENCE: the planner plans its OWN pull request, so a bug that narrows the
/// selection narrows its own PR too, which goes green and conceals itself. What it cost: every
/// planner PR ran the full matrix and the ~11-minute pinned-core latency measurement, over a change
/// that cannot move a single p99.
///
/// What still holds the planner honest without the row: a planner PR plans `xtask` plus its dev hop
/// `vike-ops`, which IS the planner's integration suite (`xtask/tests/ci_plan_gate.rs`,
/// driven over planted git topologies). `release.yml` ran every suite and the whole roster on every tag
/// until 2026-12-27 (decision 0176's amendment of that day took the release's check jobs out). The risk this
/// accepts, stated: a planner bug that no `ci_plan_gate` test exercises and that narrows a LATER pull
/// request's plan is found by a later global escalation, no longer at the release. Put the row back if a
/// planner PR ever ships such a bug.
pub const GLOBAL_PREFIXES: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain",
    ".cargo/",
    ".github/",
    "rustfmt.toml",
    "clippy.toml",
    "deny.toml",
    "justfile",
    "scripts/",
];

/// The tracked file NAMES whose comment syntax is a whole-line `#` — together with
/// [`HASH_COMMENT_SUFFIXES`], the only files [`has_hash_comments`] lets a comment-only diff exempt.
///
/// A deliberately SHORT list, and the failure mode of a wrong row is a file whose `#` lines are
/// DATA being read as comments, so a file joins only when its grammar is known. Left out on purpose:
/// `rust-toolchain` (the legacy one-line format has no stated comment rule), `Cargo.lock` (cargo's
/// own, never hand-edited), `scripts/forbidden_tokens.ere` (a `grep -f` pattern file: a `#` line is
/// a PATTERN), `.ps1` and `.py` (their block comments and docstrings are not `#`-only).
pub const HASH_COMMENT_NAMES: &[&str] = &["justfile"];

/// The suffixes whose comment syntax is a whole-line `#`: TOML (`Cargo.toml`, `rustfmt.toml`,
/// `deny.toml`, `.cargo/config.toml`), YAML (`ci.yml`, the composite actions) and shell scripts.
pub const HASH_COMMENT_SUFFIXES: &[&str] = &[".toml", ".yml", ".yaml", ".sh"];

/// True for a YAML file (`ci.yml`, a composite action): its comment-only edits are judged by the
/// whole-text rule of decision 0148 (`xtask/src/ci/yaml_comments.rs`), not by the per-line diff reader.
pub fn is_yaml(f: &str) -> bool {
    f.ends_with(".yml") || f.ends_with(".yaml")
}

/// True when `f` is a file whose whole-line `#` comments mean nothing to any job — the precondition
/// for [`super::super::selection::comment_only_global`] to consult the diff at all. A PATH question;
/// the diff's content is [`super::super::git::comment_only_change`]'s.
pub fn has_hash_comments(f: &str) -> bool {
    HASH_COMMENT_NAMES.contains(&f) || HASH_COMMENT_SUFFIXES.iter().any(|s| f.ends_with(s))
}

/// `(prefix, suffix)` pairs that sit UNDER a [`GLOBAL_PREFIXES`] entry and do not earn its
/// escalation. A file matching one is treated as ordinary: it selects crates the normal way.
///
/// ⚠ **The only safe exemption is one where something ELSE already gates the file**, and that is
/// exactly why `.md` under `scripts/` qualifies. `gate_crates_for` force-adds [`super::gate_crates::DOC_GATE_CRATES`] on
/// any `.md` path anywhere ([`super::gate_crates::DOC_GATE_INPUT_SUFFIXES`]), and it does so from the RAW file list,
/// independently of this narrowing — so `crates/vike-ops/tests/docs/skills_gate.rs`,
/// `citation_gate.rs`, `publish_mirror_gate.rs` and `one_authority_gate.rs` still run. The gates
/// that actually care about these files are unaffected; only the 62-crate matrix goes away.
///
/// ⚠ These are NOT decorative files, and the exemption would be wrong if they were merely assumed
/// harmless. `scripts/skills/*.md` are the TEMPLATES rendered into `skills/*/SKILL.md`, which
/// `skills_gate` byte-compares; `scripts/mirror_readme.md` is rendered into the public mirror. They
/// are gated harder than most source — just not by compiling the workspace.
///
/// MEASURED over the 150 commits before this landed: 67 escalated to the full matrix, and 6 of them
/// were `scripts/` changes whose every file was `.md`. At 20-30 minutes each that is ~8% of all full
/// matrices, on a repository where 44% of commits trigger one.
///
/// ⚠ Deliberately a PAIR rather than a bare suffix. A bare `.md` exemption would also cover
/// `.github/**/*.md` — and a workflow's own README sits beside files that decide what CI runs, which
/// is not a claim this table is in a position to make.
///
/// ⚠ This is the ONLY pattern exemption, and it is not going to get a sibling. Everything else is
/// exempted BY NAME in [`GLOBAL_EXEMPT_FILES`]: a directory-wide pattern with a list of files it
/// must not cover is a carve-out whose failure mode is a NEW file — a script some CI job starts
/// running — inheriting the exemption without anybody deciding it should. Named, a new file stays
/// global until somebody adds it and the gate below has checked the job that runs it.
pub const GLOBAL_PREFIX_EXEMPT: &[(&str, &str)] = &[("scripts/", ".md")];

/// The files under [`GLOBAL_PREFIXES`] that do NOT escalate, BY NAME — matched by equality, so a
/// sibling, a subdirectory twin or a renamed copy is not covered. A file listed here selects crates
/// the normal way, and [`super::super::selection::lane_crates_for`] adds the crates whose tests read it to the test
/// LANE. A file NOT listed (and not markdown under `scripts/`) stays global: that is the default,
/// and it is the safe one.
///
/// ⚠ **The only safe exemption is one where something ELSE already gates the file.** For every name
/// below that "something" is the following, and each mechanism is required:
///
///   1. **The gate crate joins the lane.** Every listed file force-adds [`super::readers::EXEMPT_INPUT_GATE_CRATES`]
///      (vike-ops), the crate owning the gates that read or RUN these files —
///      `xtask/tests/local_gate_mirrors_ci.rs` (the justfile as a mirror of
///      `scripts/ci_feature_suite.sh`), `lockfile_gate_mirror.rs`, `api_docs_gate.rs`,
///      `publish_mirror_gate.rs`, `shell_backtick_gate.rs`, `latency_contention_gate.rs`,
///      `ci_slowest_tests_gate.rs`, `deploy_tool_table_gate.rs`, `container_image_gate.rs`,
///      `packaging_gate.rs`, `smoke_guard_gate.rs` and more. LANE only, never `affected`: vike-ops
///      triggers `light-consumers`, which no script edit can move.
///   2. **A reader OUTSIDE vike-ops joins the lane too** — [`super::readers::LANE_INPUT_READERS`], one row per file
///      another crate's test reads, plus [`super::gate_crates::DOCS_DATA_GATE_INPUTS`] for vike-docs. Lane only again:
///      `vike-fxcm` and `vike-dukascopy` trigger feature suites a script edit cannot move either.
///   3. **A script a WORKFLOW runs keeps the job that runs it.** `ci.yml`'s `plan` job runs
///      `scripts/ci_lockfile_gate.sh` and three selftests (`scripts/verify_branch.sh`,
///      `scripts/unit_drift.sh`, `scripts/assert_release_identity.sh`) on EVERY run — it has no
///      `if:` — which also covers the runs a pull request cannot reach: `unit_drift.sh` in
///      `deploy.yml`, and `assert_release_identity.sh` in a tag-only `release.yml` step; `scripts/ci_slowest_tests.sh`
///      runs in the `test` job, which mechanism 1 makes run; `scripts/latency_contention.sh`, which
///      only the latency job runs, is a [`LATENCY_GLOBAL_PREFIXES`] entry. `scripts/build_api_docs.sh` and
///      the two files its build executes run only in the dispatch-only `api-docs.yml` (decision 0282), so
///      mechanism 1 covers them like any other script of an off-pull-request workflow. A script only a tag-, dispatch- or
///      `workflow_run`-triggered workflow runs never ran under the full `ci.yml` matrix either, so
///      for those the gate crate of mechanism 1 is what tests the change, and each has one.
///   4. **A deleted or renamed-away file stays GLOBAL** ([`super::super::selection::escalates`] checks the path still
///      exists). Citations of these paths live in every crate —
///      `crates/vike-data/tests/series_cadence_gate.rs` resolves the ones its table's prose names —
///      so a deletion can break a test no row selects, while an EDIT cannot move an existence check.
///      Rare (two deleted files in the 150 commits measured below, both in one PR), so it costs
///      nothing.
///
/// `xtask/tests/ci_plan_gate.rs` holds this list BOTH WAYS: every name is a tracked file,
/// every tracked file under `scripts/` and `.github/` is either named here or in that file's list
/// of files that stay global (each with its reason), and every script ANY workflow or action runs
/// — directly, through a `just` recipe, or through another script — is named here only if
/// mechanism 3 holds for the job that runs it or a named gate crate covers it. It also derives
/// mechanism 2's reader set from the tree both ways.
///
/// MEASURED (2026-10-03, the 150 first-parent commits on `main` before this landed, each job costed
/// at its median over 32 real push runs): 73 escalated, `scripts/` was the commonest trigger (34),
/// and exempting `scripts/` + `justfile` turned 22 of them narrow on their own, saving ~17,800
/// runner-seconds. The pure-script PRs are the ones that feel it — #2382, two deploy scripts, ran a
/// 773 s full matrix where a vike-ops-only run takes ~90 s. The justfile alone saves ~0: it never
/// decided a commit by itself, and is exempt because nothing in CI reads it but two tests.
///
/// ⚠ **`.github/` is named file by file too, and two of its files are NOT named.**
/// `.github/workflows/ci.yml` defines how every job runs (and `crates/vike-core/tests/common/latency_line.rs`
/// reads it), and `.github/actions/rust-ci-setup` is the setup every build job runs — an edit to
/// either must re-run what it changes. Since decision 0142 that is read literally for `ci.yml`: the
/// planner re-runs the jobs whose block the edit moved ([`CI_WORKFLOW_JOBS`]) and escalates only what
/// can reach every job ([`NARROWED_GLOBAL_FILES`]); the action still escalates whole. Every OTHER workflow is a separate workflow: path-triggered
/// on its own file (brand-assets, content, coverage, ctrader-proto, deny, feature-matrix,
/// fonts-vendor, fuzz, jforex-bridge, mutants) or run only on a tag, by hand, on a schedule or
/// after `release` (agent-eval, api-docs, deploy, live-smokes, mcp-registry-publish, mirror-publish,
/// release-rerun, release, release-image). The full `ci.yml` matrix never ran one of them, so
/// escalating on their edit bought nothing — while their READERS (mechanism 2: vike-dukascopy and
/// vike-strategy-builder read `release.yml`, vike-dukascopy reads `jforex-bridge.yml`, vike-docs
/// through [`super::gate_crates::DOCS_DATA_GATE_INPUTS`]) and vike-ops' workflow gates (mechanism 1) still run.
/// MEASURED over the same 150 commits: 4 commits were held global by such a workflow alone
/// (~5,300 runner-seconds, three of them single-workflow PRs costing over 1,000 each), and 4 more
/// needed both this and the `scripts/` names (~2,900).
///
/// Three names here were exemptions before the rest, and their measurements are why the rule above
/// reads the way it does:
///   * `scripts/build_api_docs.sh` (CI run 34875966216: one changed file emitted 62 `-p` flags and
///     all 14 suite legs; 164 s instead of 492 s once exempt) — and the one that found mechanism 3:
///     the `api-docs` job was the only thing that ever EXECUTED it, and nothing ran it once it
///     stopped escalating until a table of that job's inputs named it. Since decision 0282 no CI or
///     release job runs it: only the dispatch-only `api-docs.yml` does, and `api_docs_gate` RUNS its
///     `--selftest` on its change.
///   * `scripts/verify_branch.sh` and its fixture harness (2026-09-22) — licensed by the `plan`
///     job's selftest step, and a measured warning about what happens without one: the fixture
///     suite had been RED on `main` while nothing invoked it. A fixture that is never run cannot
///     even go red.
///
/// ⚠ **`scripts/merge_lane.sh` and its selftest (2026-10-12)** are run by hand (`just merge-lane`), by no workflow; the
/// selftest is RUN by `crates/vike-ops/tests/ci/pr_queue_gate.rs`, which puts that gate crate in the lane.
///
/// ⚠ **`scripts/prod2_lane.sh` and its selftest** are piped to a box by `just the CI box`/`just the latency box`, by no workflow; the
/// selftest's cases are RUN by `crates/vike-ops/tests/ci/lane_script_gate.rs`, whose row selects it on their change.
///
/// ⚠ **The merge queue (2026-10-07) adds three names, and each argument is different.**
///   * `scripts/pr_queue_selftest.sh` — no workflow runs it; `crates/vike-ops/tests/ci/pr_queue_gate.rs` RUNS
///     it through `scripts/pr_queue.sh --selftest`, and mechanism 1 puts that gate crate in the lane.
///   * `.github/workflows/queue.yml` — a `pull_request_target`, `workflow_run` and `schedule` workflow runs
///     from the DEFAULT branch, so the full `ci.yml` matrix never ran it either, and the same gate holds
///     every security property of the file against its text (the trigger set, the expression allow-list,
///     the token, the checkout of the base branch only, the runner, the off switch).
///   * `scripts/pr_queue.sh`, `scripts/pr_merge.sh` and `scripts/pr_freshness.sh` are the scripts that
///     workflow RUNS. Their rows in [`GLOBAL_EXEMPT_FILES`] are not new for the last two; what is new is
///     that a workflow now runs them, and `xtask/tests/ci_plan_gate/workflow_scripts.rs`'s
///     `SCRIPT_GATES` is where each is tied to a test that RUNS its own proof, because a
///     `pull_request_target` job executes the BASE branch's copy: a change to the script is never what
///     that job runs on the pull request that makes it, so no job could have been scheduled on the
///     change and was not (the rule's own wording). The claim is conditional and derived from the tree:
///     `pr_triggered` treats such a workflow as base-only only while it reads no pull-request-controlled
///     expression and checks out nothing but `main`.
pub const GLOBAL_EXEMPT_FILES: &[&str] = &[
    ".github/CODEOWNERS",
    ".github/dependabot.yml",
    ".github/workflows/agent-eval.yml",
    ".github/workflows/api-docs.yml",
    ".github/workflows/brand-assets.yml",
    ".github/workflows/content.yml",
    ".github/workflows/coverage.yml",
    ".github/workflows/ctrader-proto.yml",
    ".github/workflows/deny.yml",
    ".github/workflows/deploy-commit.yml",
    ".github/workflows/deploy.yml",
    ".github/workflows/feature-matrix.yml",
    ".github/workflows/fonts-vendor.yml",
    ".github/workflows/fuzz.yml",
    ".github/workflows/jforex-bridge.yml",
    ".github/workflows/launch-template.yml",
    ".github/workflows/live-smokes.yml",
    ".github/workflows/mcp-registry-publish.yml",
    ".github/workflows/mirror-publish.yml",
    ".github/workflows/mutants.yml",
    ".github/workflows/queue.yml",
    ".github/workflows/release-image-assets.yml",
    ".github/workflows/release-image.yml",
    ".github/workflows/release-rerun.yml",
    ".github/workflows/release.yml",
    "justfile",
    "scripts/assert_release_identity.sh",
    "scripts/batch_prs.sh",
    "scripts/batch_prs_selftest.sh",
    "scripts/build_api_docs.sh",
    "scripts/changelog_release.sh",
    "scripts/changelog_release_selftest.sh",
    "scripts/ci_lockfile_gate.sh",
    "scripts/ci_one_runner_per_box_runbook.sh",
    "scripts/ci_slowest_tests.sh",
    "scripts/cli_mcp_smoke.sh",
    "scripts/creds_audit.sh",
    "scripts/deploy_commit.sh",
    "scripts/deploy_commit_selftest.sh",
    "scripts/deploy_inbox.sh",
    "scripts/fetch_release_tools.sh",
    "scripts/fonts_vendor_drift.sh",
    "scripts/forbidden_tokens.ere",
    "scripts/gen_skills.sh",
    "scripts/graphify_verify.py",
    "scripts/hooks/pre-commit",
    "scripts/latency_ab.sh",
    "scripts/latency_contention.sh",
    "scripts/latency_wait.sh",
    "scripts/lto_ab.sh",
    "scripts/marketing_shots.sh",
    "scripts/merge_lane.sh",
    "scripts/merge_lane_selftest.sh",
    "scripts/new_venue.sh",
    "scripts/nonfree_release_assets",
    "scripts/package_strategy_source.sh",
    "scripts/pr_freshness.sh",
    "scripts/pr_freshness_selftest.sh",
    "scripts/pr_merge.sh",
    "scripts/pr_merge_selftest.sh",
    "scripts/pr_queue.sh",
    "scripts/pr_queue_selftest.sh",
    "scripts/prod2_lane.sh",
    "scripts/prod2_lane_selftest.sh",
    "scripts/publish_book.sh",
    "scripts/publish_mirror.sh",
    "scripts/publish_starter_data.sh",
    "scripts/qa_judge.sh",
    "scripts/qa_judge_selftest.sh",
    "scripts/qa_shots.sh",
    "scripts/refuse_box_paths.sh",
    "scripts/refuse_live_credentials.sh",
    "scripts/release_container_image.sh",
    "scripts/release_container_image_selftest.sh",
    "scripts/release_fxcm_artifact.sh",
    "scripts/release_verify.sh",
    "scripts/release_verify_selftest.sh",
    "scripts/rename_runners_lanes_runbook.sh",
    "scripts/run_mutations.sh",
    "scripts/run_wf.sh",
    "scripts/seccomp_measure.sh",
    "scripts/shots_common.sh",
    "scripts/studio.ps1",
    "scripts/trace_test_reads.sh",
    "scripts/unit_drift.sh",
    "scripts/verify_branch.sh",
    "scripts/verify_branch_selftest.sh",
    "scripts/vike_tradehub_windows.ps1",
];

/// The workflow the planner judges JOB BY JOB (decision 0142): an edit of it escalates only when
/// [`super::super::global_parts::workflow_jobs_moved`] cannot name the jobs it moved; otherwise each moved
/// job's block fires that job's plan outputs ([`CI_WORKFLOW_JOBS`]) and nothing else.
pub const CI_WORKFLOW: &str = ".github/workflows/ci.yml";

/// The suite script the planner judges ARM BY ARM (decision 0142): an edit inside one suite's `case`
/// arm fires that suite, any other readable edit fires every suite
/// ([`super::super::global_parts::suite_arms_moved`]), and only a script it cannot read escalates.
pub const SUITE_SCRIPT: &str = "scripts/ci_feature_suite.sh";

/// The [`GLOBAL_PREFIXES`] files whose edit the planner judges PART BY PART (decision 0142, amending
/// 0123 and 0139). They stay global BY PATH ([`super::super::selection::escalates`] still answers
/// `true`, and `xtask/tests/ci_plan_gate/workflow_scripts.rs`'s `FILES_THAT_STAY_GLOBAL` names
/// them): the narrowing is a CONTENT exception, like the additive `Cargo.lock`, the
/// `[workspace.dependencies]` edit and the `#`-comment edit, and every doubt it meets is the
/// escalation it replaces. Each narrowed edit puts [`super::readers::EXEMPT_INPUT_GATE_CRATES`] and the
/// file's [`super::readers::LANE_INPUT_READERS`] in the lane, as an exempted file does.
pub const NARROWED_GLOBAL_FILES: &[&str] = &[CI_WORKFLOW, SUITE_SCRIPT];

/// A plan output a moved job block of [`CI_WORKFLOW`] fires. One variant per output of
/// `super::super::plan::Plan::render` that gates a job or a side job's part; the `if:` of each job in the
/// workflow reads the outputs its row names, and each step of a part the one its part reads
/// (`xtask/tests/ci_plan_gate/workflow_blocks.rs` holds them equal).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlanOutput {
    /// The `test` job (`any`): the WHOLE roster's tests and every `vike-ops` gate.
    Tests,
    /// The `app-check` part of `side-a` (`app`).
    App,
    /// Every feature suite (`suites`): the `features` part of `side-b`, ONE step for every key.
    Suites,
    /// The `datahub-all` part of `side-b` (`datahub`; `side-a`'s until 2026-12-29).
    Datahub,
    /// The `tradehub-all` part of `side-b` (`tradehub`).
    Tradehub,
    /// The the latency box latency gate (`core`).
    Core,
    /// The `lightgbm` part of `side-a` (`lightgbm`).
    Lightgbm,
}

impl PlanOutput {
    /// The key `Plan::render` writes, which an `if:` reads as `needs.plan.outputs.<key>`.
    pub fn key(self) -> &'static str {
        match self {
            PlanOutput::Tests => "any",
            PlanOutput::App => "app",
            PlanOutput::Suites => "suites",
            PlanOutput::Datahub => "datahub",
            PlanOutput::Tradehub => "tradehub",
            PlanOutput::Core => "core",
            PlanOutput::Lightgbm => "lightgbm",
        }
    }
}

/// What an edit of one job's block fires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobFires {
    /// The whole plan: the edit escalates as every `ci.yml` edit did before decision 0142.
    Everything,
    /// These outputs, and nothing else. Empty for a job that runs on every run anyway. With two or more,
    /// the job is a SIDE job whose steps are parts, each gated on one of them: an edit fires each output
    /// whose view of the block moved ([`super::super::global_parts::output_view`]), so an edit of one
    /// part's steps fires that part, and an edit of the rest of the block every part.
    Outputs(&'static [PlanOutput]),
}

/// Every job of [`CI_WORKFLOW`], by its key, and what an edit of its block fires (decision 0142). ONE
/// table for every job, the two that were read by their block before it (`latency`, decision 0130;
/// `lightgbm`, 0138) named by the keys those rules already read.
///
/// An edit of a job's block fires that job: it runs on the change, which is the proof the edit works.
/// The rows, each with what its job runs:
///   * `plan` — [`JobFires::Everything`]: its outputs and steps decide every other job;
///   * `test` — the whole roster's tests and every `vike-ops` gate, both halves;
///   * `latency` — that job;
///   * `side-a` — its parts `app-check` and `lightgbm` (2026-11-22: once jobs, with `datahub-all`), and
///     `side-b` — its parts `features` (every suite: ONE step for every key, so no key can be told from
///     another), `tradehub-all` and `datahub-all` (since 2026-12-29): each part whose steps the edit moved, every
///     part for the rest of the block;
///   * `merge-gate` — nothing: it runs on every run (`if: always()`), so its edit runs anyway.
///
/// A job missing here, a job added or removed, a job-level `needs:`/`if:` edit and an edit outside
/// every block (the `on:`/`env:`/`concurrency:`/`permissions:` header) escalate: see
/// [`super::super::global_parts::workflow_jobs_moved`].
pub const CI_WORKFLOW_JOBS: &[(&str, JobFires)] = &[
    ("plan", JobFires::Everything),
    ("test", JobFires::Outputs(&[PlanOutput::Tests])),
    ("side-a", JobFires::Outputs(&[PlanOutput::App, PlanOutput::Lightgbm])),
    ("side-b", JobFires::Outputs(&[PlanOutput::Suites, PlanOutput::Tradehub, PlanOutput::Datahub])),
    (LATENCY_JOB_KEY, JobFires::Outputs(&[PlanOutput::Core])),
    ("merge-gate", JobFires::Outputs(&[])),
];

/// True when `f` is NAMED in [`GLOBAL_EXEMPT_FILES`] or matches a [`GLOBAL_PREFIX_EXEMPT`] pair. A
/// PATH question only: whether the file still EXISTS is [`super::super::selection::escalates`]'s.
pub fn is_global_exempt(f: &str) -> bool {
    GLOBAL_EXEMPT_FILES.contains(&f)
        || GLOBAL_PREFIX_EXEMPT
            .iter()
            .any(|(prefix, suffix)| f.starts_with(prefix) && f.ends_with(suffix))
}
