//! Files no crate owns whose READERS must still run on their change: the lane and the LightGBM job.

/// The crate a change to ANY exempted path force-adds to the test lane — the owner of the gates
/// that read these files (mechanism 1 on [`super::escalation::GLOBAL_EXEMPT_FILES`]).
///
/// ⚠ **A SET since decision 0108's follow-up (2026-10-08): `vike-ops` and `xtask`.** Ten CI-derivation gates
/// moved into `xtask/tests/` and read the same non-crate inputs (manifests, `.github/`, `justfile`, `scripts/`,
/// docs, every `.rs` tree for `ci_plan_gate`'s reader scan), which no reverse-dependency closure reaches either;
/// a single crate here would have stopped them running on the very changes they exist for. The set is deliberately
/// the same for every input class — selecting the whole of `xtask` runs the same gates the PR ran before they
/// moved, so the move adds no test-seconds; narrowing it per gate is the per-gate trigger work, not this table.
pub const EXEMPT_INPUT_GATE_CRATES: &[&str] = &["vike-ops", "xtask"];

/// The crates OUTSIDE [`EXEMPT_INPUT_GATE_CRATES`] whose tests read a file that owns no crate,
/// keyed `(prefix, suffix)` the way [`super::escalation::GLOBAL_PREFIX_EXEMPT`] is (an exact path is a row whose
/// suffix is empty, and a directory row ends in `/`): a changed path matching a row
/// force-adds its crates to the test LANE ([`super::super::selection::lane_crates_for`]) — never to `affected`, so no
/// feature suite fires to buy a test run.
///
/// ⚠ **This table is DERIVED, then written down, and the gate holds the two equal.**
/// `xtask/tests/ci_plan_gate.rs` scans every crate's sources for the repo paths they
/// name and fails BOTH ways: a crate that reads one of these files without a row (the next
/// `include_str!` would otherwise lose its trigger in silence), and a row whose crate no longer
/// reads it. A row is the SET of crates for one input, so a second reader is one more name.
///
/// The rows, each with the read that put it there:
///   * `.github/workflows/ci.yml` — `crates/vike-core/tests/common/latency_line.rs` reads the latency
///     step's `series_append` awk guard and its marker (`the_required_key_set_still_matches_the_workflow`).
///     The row came with decision 0142: until then every `ci.yml` edit escalated, which ran vike-core's
///     tests anyway; a narrowed edit (one job's block) would not have, so a change moving what the test
///     reads still selects it. A GLOBAL file can carry a row: an escalating edit plans the roster, and a
///     row only matters to the edits the planner narrows ([`super::escalation::NARROWED_GLOBAL_FILES`]).
///   * `.github/workflows/jforex-bridge.yml` and `.github/workflows/release.yml` —
///     `crates/bridges/dukascopy/tests/jdk_pin_gate.rs` holds the JDK pin equal across the gate
///     workflow, the release that builds the jar people download, and the provisioners.
///   * `.github/workflows/release-image-assets.yml` — the same gate holds that the on-request workflow
///     that ships the JRE (decision 0178) obtains it through the pinned provisioner.
///   * `scripts/package_strategy_source.sh` — `crates/vike-strategy-builder/tests/build_errors.rs` holds
///     the SDK marker the release packaging step writes to the name the crate reads, and
///     `crates/vike-rust-strategy/tests/sdk_deploy.rs` runs it (`#[ignore]`d, lane-only) and verifies its archive.
///   * `deploy/docker/vikectl` — `crates/vike-rust-strategy/tests/sdk_deploy.rs` runs its SDK marker readers on the
///     core's own marker text (decision 0296); `crates/bridges/dukascopy/tests/jdk_pin_gate.rs` reads its
///     `IMAGE_TOOLS` row for the JRE, where and how it is installed.
///     (vike-docs reads `.github/workflows/release.yml`, through [`super::gate_crates::DOCS_DATA_GATE_INPUTS`].)
///   * `justfile` — `crates/bridges/fxcm/tests/fcsdk_packaging.rs` `include_str!`s it to hold the
///     `fxcm-package` recipe the runbook calls.
///   * `scripts/fetch_release_tools.sh` — `crates/bridges/dukascopy/tests/jdk_pin_gate.rs` reads its
///     `jre` row (the asset), so the installed JDK and the pinned one cannot disagree.
///   * `scripts/qa_shots.sh` — `crates/vike-app-core/tests/qa_shot_account.rs` reads the fixture
///     store the contact sheet seeds.
///   * `docs/ops/*.md` — `crates/vike-trader/src/surface/examples_tests.rs` parses every `vike-trader` line on every page
///     (its other pages are [`is_command_page`]'s).
///   * `docs/ops/config-unset.md` — `crates/vike-trader/tests/shipped_cli/argv_accepted_config.rs` reads the lines it tells an operator to type.
///   * `docs/ops/fxcm-forexconnect.md` — `crates/bridges/fxcm/tests/fxcm_login_triage_gate.rs` reads it.
///     (Moved there from vike-ops by decision 0108: a gate that moves out of `crates/vike-ops` is scanned by `ci_plan_gate`'s
///     forward rule, which skips vike-ops itself, so every file it names needs a row.)
///   * `docs/ops/graceful-stop.md` and `docs/ops/tradehub-windows.md` and `scripts/vike_tradehub_windows.ps1` —
///     `crates/vike-tradehub/tests/source_gates/windows_host_gate.rs`.
///   * `docs/reference/history-channels.md` — `crates/vike-datahub/tests/history_channels_gate.rs` reads it.
///   * `docs/superpowers/specs/2026-09-22-the-settings-store-plane-design.md` —
///     `crates/vike-secrets/tests/settings_store_ddl_gate.rs` reads it.
///   * `scripts/publish_starter_data.sh` — `crates/vike-datahub/tests/starter_dataset_gate.rs`.
///   * `content/book/` — `crates/vike-strategy-sandbox/tests/book_listings.rs` builds and runs every listing of the
///     book and compares its result with the page committed for it (a drift gate), so a listing, a recipe or a
///     generated page changed alone still runs it: `content/` owns no crate, so no closure reaches the reader.
///
/// ⚠ **The rows under `docs/`, `deploy/` and `skills/` close a hole that has nothing to do with the
/// global escalation**, and it is the same hole: those trees never escalated, they select only
/// [`super::gate_crates::DOC_GATE_CRATES`] (`docs/`, `deploy/`, any `.md`), so a test OUTSIDE vike-ops that reads one of
/// their files did not run on that file's own change — it ran, and failed, on the next unrelated
/// PR that happened to select its crate. MEASURED when these rows landed, with the reader scan the
/// gate runs: fifteen test files in nine crates, against the six an earlier grep had listed —
///   * `deploy/` units: `crates/vike-config/tests/removed.rs` reads EVERY `deploy/*.service` (no
///     unit may set a retired variable); `deploy/vike-tradehub.service` is read by
///     `crates/vike-trader/tests/cli_verbs/bootstrap_daemon_cli.rs`, `crates/vike-tradehub/src/tradehub_cli/tests/stop_and_deadlines.rs`
///     and `crates/vike-tradehub-core/tests/halt_default_path.rs` (the halt sentinel's grant);
///     `deploy/vike-datahub.service` by `crates/vike-datahub/src/recorder_tests.rs`'s
///     `the_whole_stop_fits_inside_the_units_stop_timeout`, which holds the recorder's whole teardown inside the unit's
///     `TimeoutStopSec=`, so a unit edit that lowers it cannot let SIGKILL cut the final flush. That file sits behind the
///     `record` feature, which the crate's self dev-dependency turns on in every test build. (`DATAHUB_ALL_JOB_INPUTS`
///     routed it to the `datahub-all` job until CI began testing each hub once, 2026-11-06: the table is gone.)
///     `deploy/jre/provision-jre.sh` by `crates/bridges/dukascopy/tests/jdk_pin_gate.rs`; `deploy/row-steps` by
///     `crates/vike-trader/src/surface/row_steps_tests.rs`, which parses every step through the `clap` tree.
///   * `docs/ops/`: `crates/vike-config/tests/ceilings_are_distinct.rs` reads `tradehub-the CI box.md` and
///     `kill-switches.md`; `crates/bridges/fxcm/tests/fcsdk_packaging.rs` reads `tradehub-the CI box.md`.
///   * `docs/**/*.md`: `crates/bridges/aster/tests/testnet_claim_gate.rs` walks all of it for a
///     banned testnet claim (that binary alone runs for it: [`LANE_INPUT_READER_BINARIES`]).
///   * `skills/`: `crates/vike-mcp/src/tests/manifest_and_skills.rs` reads every `SKILL.md` and `data_tests.rs`
///     one; `crates/vike-agent-evaluation/tests/scripted_pipeline.rs` lists the skills for its cases.
///
/// A `(prefix, suffix)` row narrower than the read it covers is a CLAIM, made deliberately where
/// the reading code filters (`.service`, `.toml`, `.md`); the gate cannot see a filter, so it only
/// asks that a directory-listing reader has some row inside the directory it lists.
pub const LANE_INPUT_READERS: &[(&str, &str, &[&str])] = &[
    (".github/workflows/ci.yml", "", &["vike-core"]),
    (".github/workflows/jforex-bridge.yml", "", &["vike-dukascopy"]),
    (".github/workflows/release-image-assets.yml", "", &["vike-dukascopy"]),
    (".github/workflows/release.yml", "", &["vike-dukascopy"]),
    ("content/book/", "", &["vike-strategy-sandbox"]),
    ("deploy/", ".service", &["vike-config"]),
    ("deploy/docker/entrypoint.sh", "", &["vike-config"]),
    ("deploy/docker/vikectl", "", &["vike-dukascopy", "vike-rust-strategy"]),
    ("deploy/jre/provision-jre.sh", "", &["vike-dukascopy"]),
    ("deploy/row-steps", "", &["vike-trader"]),
    ("deploy/vike-datahub.service", "", &["vike-datahub"]),
    ("deploy/vike-tradehub.service", "", &["vike-trader", "vike-tradehub-core", "vike-tradehub"]),
    ("docs/", ".md", &["vike-aster"]),
    ("docs/ops/", ".md", &["vike-trader"]),
    ("docs/ops/config-unset.md", "", &["vike-trader"]),
    ("docs/ops/fxcm-forexconnect.md", "", &["vike-fxcm"]),
    ("docs/ops/graceful-stop.md", "", &["vike-tradehub"]),
    ("docs/ops/kill-switches.md", "", &["vike-config"]),
    ("docs/ops/run-profile.md", "", &["vike-config"]),
    ("docs/ops/tradehub-the CI box.md", "", &["vike-fxcm"]),
    ("docs/ops/tradehub-windows.md", "", &["vike-tradehub"]),
    ("docs/reference/history-channels.md", "", &["vike-datahub"]),
    ("docs/superpowers/specs/2026-09-22-the-settings-store-plane-design.md", "", &["vike-secrets"]),
    ("justfile", "", &["vike-fxcm"]),
    ("scripts/fetch_release_tools.sh", "", &["vike-dukascopy"]),
    ("scripts/package_strategy_source.sh", "", &["vike-rust-strategy", "vike-strategy-builder"]),
    ("scripts/publish_starter_data.sh", "", &["vike-datahub"]),
    ("scripts/qa_shots.sh", "", &["vike-app-core"]),
    ("scripts/vike_tradehub_windows.ps1", "", &["vike-tradehub"]),
    ("skills/", "", &["vike-agent-evaluation", "vike-trader", "vike-mcp"]),
];

/// The [`LANE_INPUT_READERS`] pairs whose crate reads the row's files from ONE test binary,
/// `(prefix, suffix, crate, binary)`: when nothing else plans the crate, the lane runs that binary alone
/// (`tests=` narrows it to `(package(=crate) & (binary(=binary)))`), not the crate's every test.
///
/// The row: `docs/**/*.md` is read in vike-aster by `crates/bridges/aster/tests/testnet_claim_gate.rs`
/// alone, and the crate's other ~225 tests ran on every page of `docs/` for it. A pull request of docs alone
/// ran them all for one 2-test binary (the owner's «do», 2026-12-26).
///
/// ⚠ A row is a CLAIM that no other source of the crate reads the row's files. `xtask/tests/ci_plan_gate/lane_readers.rs`'s
/// reader scan holds it: every read of the row's files it finds in the crate is inside the binary
/// (`tests/<binary>.rs` or `tests/<binary>/`), and the pair is a [`LANE_INPUT_READERS`] row.
pub const LANE_INPUT_READER_BINARIES: &[(&str, &str, &str, &str)] =
    &[("docs/", ".md", "vike-aster", "testnet_claim_gate")];

/// The crate that parses the command lines of the pages [`is_command_page`] answers for:
/// `crates/vike-trader/src/surface/examples_tests.rs`. Lane only, like every [`LANE_INPUT_READERS`] row.
pub const COMMAND_PAGES_READER: &str = "vike-trader";

/// A crate's `CLAUDE.md`, or a page directly under `docs/`. A [`LANE_INPUT_READERS`] row cannot say
/// either: a `docs/` prefix matches every depth, so each decision record would buy this crate's tests,
/// and `crates/` is no root that table's gate scans.
pub fn is_command_page(file: &str) -> bool {
    (file.starts_with("crates/") && file.ends_with("/CLAUDE.md"))
        || file
            .strip_prefix("docs/")
            .is_some_and(|page| page.ends_with(".md") && !page.contains('/'))
}

/// The files OUTSIDE [`super::roster::LIGHTGBM_CRATES`] that the `lightgbm` job's suites compile and
/// run, or that the job itself runs, so an edit of one fires the job although its owner is not the
/// trigger crate ([`super::super::selection::lightgbm_affected`] reads this beside the changed set).
///
/// The three scripts are the job's own steps: `scripts/ci_lightgbm_suite.sh` (the driver),
/// `scripts/lightgbm_cache.sh` (the pinned binary's host cache) and `scripts/build_lightgbm.sh` (the
/// trainer build it falls back to). They still ESCALATE (`xtask/tests/ci_plan_gate/workflow_scripts.rs`'s
/// `FILES_THAT_STAY_GLOBAL`), but since decision 0138 an escalation no longer fires this job, so
/// each is named here; until then they fired it only as global files.
///
/// ⚠ **The `vike-paths` row is the whole of the evidence for narrowing the job to a direct edit.**
/// The model crates name no `vike-*` crate but each other (both in the trigger set); the three suites `scripts/ci_lightgbm_suite.sh` runs
/// (`lightgbm_cli_smoke`, `train_infer_equality`, `gbdt_learner_smoke`) reach their dev-dependencies
/// only for `vike_paths::scratch::ScratchDir`, the std-only self-deleting temp directory they create
/// (it was `vike-model`'s until the paths left that crate). So an edit outside the model crates can change
/// what those suites do through that one file and no other, and the job used to fire on every
/// `vike-model` edit anyway (14 of the last 30 pull requests; 3 once it reads the changed set).
/// `xtask/tests/ci_plan_gate.rs` holds the claim over the tree: the suites name
/// `vike_paths::scratch::` and, of `vike-model`, only `vike_model::test_support::corpus::` (the seeded
/// `lcg` a double-ML suite draws with, book W16: its own row), so a second reach is a red test that
/// sends the author here.
///
/// The other inputs need no row: a model-crate file is a direct edit, and `crates/vike-ml-training/src/pins.rs`
/// holds `PINNED_LIGHTGBM_TAG` (what `scripts/lightgbm_cache.sh` reads and the binary's `PROVENANCE`
/// is checked against) and is inside the crate. The workflow is NOT a row: a row would fire on every
/// edit of `ci.yml`, which is what decision 0138 removed; the job's own block is read by its TEXT
/// instead ([`LIGHTGBM_JOB_WORKFLOW`]).
pub const LIGHTGBM_JOB_INPUTS: &[&str] = &[
    "crates/vike-paths/src/scratch.rs",
    // `gbdt_learner_smoke`'s double-ML nuisance test (book W16) draws its data with `vike_model`'s `lcg`.
    "crates/vike-model/src/test_support/corpus.rs",
    "scripts/ci_lightgbm_suite.sh",
    "scripts/lightgbm_cache.sh",
    "scripts/build_lightgbm.sh",
];

/// The TREES whose files fire the `lightgbm` job too, by prefix: the book (`content/book/`), whose
/// listings `crates/vike-strategy-sandbox/tests/book_listings.rs` runs in that job with the pinned
/// trainer (decision 0138's amendment of 2026-11-16). A listing, its recipe, the market sample or a
/// generated page changes no crate, so no row of [`LIGHTGBM_JOB_INPUTS`] (exact files) could say it.
pub const LIGHTGBM_JOB_INPUT_TREES: &[&str] = &["content/book/"];

/// The workflow holding the `lightgbm` part, and the key of its job (half A's side job, since 2026-11-22;
/// the part was a `lightgbm:` job before). The part's OWN steps are its other input (decision 0138): an
/// edit of this workflow fires the part when its view of the job's block (its own steps and the rest of
/// the block, every other part's steps cut: `super::super::global_parts::output_moved`) differs between
/// the base and HEAD, fail safe (an unreadable workflow or a block missing on either side fires), as the
/// `latency:` block is read. An edit of another job or part, a workflow-level key or the comment above the
/// key does not.
pub const LIGHTGBM_JOB_WORKFLOW: &str = ".github/workflows/ci.yml";

/// See [`LIGHTGBM_JOB_WORKFLOW`].
pub const LIGHTGBM_JOB_KEY: &str = "side-a";

/// `.rs` files whose TEXT some build or test reads as data, so an edit of their comments alone can still
/// change what a crate other than the file's owner sees: the planner never drops a comment-only edit of one
/// of these from its reverse-dependency walk and jobs (`super::super::plan::compute`, decision 0139). The
/// latency gate still drops it: text a reader sees is data, never a measured instruction. Three
/// shapes put a file here:
///   * an `include_str!`/`include_bytes!` of it from a file of ANOTHER crate;
///   * an `include_str!`/`include_bytes!` of it from a file of its own crate that is not test-only (the
///     text is then a value the crate's dependents can read);
///   * a repository path (`"crates/…/x.rs"`) or a crate-relative one (`"../other/src/x.rs"`) naming it, as
///     a string literal in a crate other than its owner (outside `vike-ops` and `xtask`, whose gates are
///     selected by `super::gate_triggers::GATE_TRIGGERS` rows on every `.rs` edit).
///
/// A test of the file's OWN crate that reads it needs no row: a comment-only edit still runs its owner's
/// tests (the owner joins the lane). `xtask/tests/ci_plan_gate/comment_only_sources.rs`'s
/// `the_sources_read_as_text_are_exactly_what_the_tree_reads` holds this table equal to the tree both ways
/// (a path built at run time with `join` is invisible to it: the declared residual).
///
/// ⚠ **Each row names its READERS too**: the crates other than the owner, `vike-ops` and `xtask` (selected
/// by `super::gate_triggers::GATE_TRIGGERS`) whose files read it, held equal by the same gate both ways. A
/// change to the file force-adds them to the test LANE ([`super::super::selection::lane_crates_for`]), whatever
/// the edit, because a reader that reads by path needs no dependency edge to the owner: PR #3610 edited
/// the pre-trade gate (`crates/vike-risk/src/lib.rs` since decision 0322, its methods in `gate.rs` today), which `crates/vike-config/tests/ceilings_are_distinct.rs` reads from
/// below it (`RISK_GATE_FILES`), CI never ran vike-config's tests, and `main` stayed red until #3611. An
/// empty set is a row whose only readers are its own crate's non-test files or the gate crates.
pub const SOURCES_READ_AS_TEXT: &[(&str, &[&str])] = &[
    ("crates/vike-app-core/src/ui/windows/backend/mod.rs", &["vike-studio"]),
    ("crates/vike-app-core/src/ui/windows/settings.rs", &["vike-studio"]),
    ("crates/bridges/ctrader/src/authorize.rs", &["vike-buildinfo"]),
    ("crates/bridges/hyperliquid/src/bin/hyperliquid_builder_fee_approve.rs", &["vike-buildinfo"]),
    ("crates/bridges/ctrader/src/adapter.rs", &["vike-config"]),
    ("crates/bridges/deribit/src/feed/dvol.rs", &["vike-data"]),
    ("crates/bridges/hyperliquid/src/instrument/price.rs", &["vike-bridge-core"]),
    ("crates/bridges/hyperliquid/src/instrument/properties.rs", &["vike-bridge-core"]),
    ("crates/bridges/okx/src/execution/rest/mod.rs", &["vike-bridge-core"]),
    ("crates/bridges/polymarket/src/execution/heartbeat.rs", &["vike-config"]),
    ("crates/bridges/polymarket/src/settlement/auto_redeem.rs", &["vike-config"]),
    ("crates/bridges/polymarket/src/settlement/resolve.rs", &["vike-config"]),
    ("crates/bridges/vike-ibkr/src/instrument/any_symbol/socket.rs", &[]),
    ("crates/bridges/vike-ibkr/src/feed/socket/mod.rs", &[]),
    ("crates/bridges/vike-ibkr/src/instrument/properties.rs", &[]),
    // The `site` of each own loop and native session in `crates/vike-venues/src/venue_connection.rs`, held to
    // the tree by `crates/vike-venues/src/venue_connection_tests.rs`'s `every_driver_site_is_in_the_tree`.
    ("crates/bridges/dukascopy/src/execution/mod.rs", &["vike-bridge-core", "vike-venues"]),
    ("crates/bridges/dukascopy/src/feed.rs", &["vike-venues"]),
    ("crates/bridges/fxcm/src/execution/mod.rs", &["vike-venues"]),
    ("crates/bridges/ig/src/execution/user_data.rs", &["vike-venues"]),
    ("crates/bridges/vike-ibkr/src/transport/socket.rs", &["vike-venues"]),
    // The tests that prove the link harness's cells on their own seam, each found by name at run time
    // (`crates/vike-bridge-core/tests/link_conformance/sessions.rs`'s `ROWS`, and a covered row's `Cell::Proven`
    // in `crates/vike-bridge-core/tests/link_conformance/venues.rs` and
    // `crates/vike-bridge-core/tests/link_conformance/market.rs`).
    ("crates/bridges/alpaca/src/feed/connection_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/alpaca/src/feed/feed_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/aster/src/execution/user_data/perp.rs", &["vike-bridge-core"]),
    ("crates/bridges/binance/src/execution/user_data/perp.rs", &["vike-bridge-core"]),
    ("crates/bridges/binance/src/family/execution/user_data.rs", &["vike-bridge-core"]),
    ("crates/bridges/binance/tests/listenkey_stream_pin.rs", &["vike-bridge-core"]),
    ("crates/bridges/ig/tests/offline/quote_feed.rs", &["vike-bridge-core"]),
    ("crates/bridges/oanda/src/feed/feed_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/ctrader/src/transport/connection/connection_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/ctrader/tests/offline/connection_reconnect.rs", &["vike-bridge-core"]),
    ("crates/bridges/ctrader/tests/offline/connection_retry.rs", &["vike-bridge-core"]),
    ("crates/bridges/ctrader/tests/offline/execution_mapper.rs", &["vike-bridge-core"]),
    ("crates/bridges/ctrader/tests/offline/session_lapse.rs", &["vike-bridge-core"]),
    ("crates/bridges/dukascopy/src/reconcile/query.rs", &["vike-bridge-core"]),
    ("crates/bridges/dukascopy/tests/sidecar/dukascopy_exec.rs", &["vike-bridge-core"]),
    ("crates/bridges/dukascopy/tests/sidecar/dukascopy_restart.rs", &["vike-bridge-core"]),
    ("crates/bridges/fxcm/src/account/venue_link_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/ig/src/execution/user_data/retry_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/ig/src/execution/user_data_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/vike-ibkr/src/execution/event_mapper_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/vike-ibkr/src/transport/link_watch_tests.rs", &["vike-bridge-core"]),
    // `crates/vike-bridge-core/tests/bridge_conformance/confirm.rs`'s `CONFIRM_ROWS`: each venue's confirm form is
    // proven by named tests the row finds in these files (decision 0171's table, unit S12a).
    ("crates/bridges/aster/tests/offline/confirm_by_order_client_id.rs", &["vike-bridge-core"]),
    ("crates/bridges/binance/tests/offline/confirm_by_order_client_id.rs", &["vike-bridge-core"]),
    ("crates/bridges/bybit/tests/offline/confirm_by_order_client_id.rs", &["vike-bridge-core"]),
    ("crates/bridges/fxcm/src/execution/execution_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/hyperliquid/src/execution/confirm_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/ig/src/execution/execution_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/oanda/src/execution/execution_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/okx/tests/offline/confirm_by_order_client_id.rs", &["vike-bridge-core"]),
    ("crates/bridges/polymarket/src/execution/execution_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/vike-ibkr/src/transport/socket_tests.rs", &["vike-bridge-core"]),
    ("crates/bridges/vike-ibkr/tests/ibkr_lifecycle.rs", &["vike-bridge-core"]),
    ("crates/vike-gatewayhub/tests/trade/fxcm_reconnect.rs", &["vike-bridge-core"]),
    ("crates/vike-gatewayhub/tests/trade/ibkr_reconnect.rs", &["vike-bridge-core"]),
    ("crates/vike-gatewayhub/tests/trade/ibkr_reconnect/real_bridge.rs", &["vike-bridge-core"]),
    // The door's rows' consumption rows (`crates/vike-config/src/consumed/table.rs`) find their needles there, and
    // `crates/vike-boot/tests/one_owner.rs` its runtime re-read of the pass rows (`load_with_source`).
    ("crates/vike-accesshub/src/accesshub_cli.rs", &["vike-boot", "vike-config"]),
    ("crates/vike-analytics/src/record.rs", &["vike-backtest"]),
    ("crates/vike-app-core/src/backend/connection.rs", &["vike-desktop"]),
    ("crates/vike-app-core/src/backend/split_plane.rs", &["vike-desktop"]),
    ("crates/vike-app-core/src/ui/window/workspace/persist_tests/snapshot.rs", &["vike-desktop"]),
    ("crates/vike-backfill/src/bars_from_finer.rs", &["vike-data"]),
    ("crates/vike-backfill/src/bin/vikedata_backfill.rs", &["vike-config"]),
    ("crates/vike-backfill/src/cli.rs", &["vike-buildinfo"]),
    ("crates/vike-backfill/src/databento/ingest.rs", &["vike-data"]),
    ("crates/vike-backfill/src/events_api.rs", &["vike-data"]),
    ("crates/vike-backfill/src/execution_import/mod.rs", &["vike-data"]),
    ("crates/vike-backfill/src/funding_rate.rs", &["vike-data"]),
    ("crates/vike-backfill/src/klines.rs", &["vike-data"]),
    ("crates/vike-backfill/src/market_rules.rs", &["vike-data"]),
    // The option-trades lane's two declared keys (`option_trade:…`, `option_trade_chain:…`), read the same way.
    ("crates/vike-backfill/src/option_trades.rs", &["vike-data"]),
    ("crates/vike-backfill/src/pmxt/ingest.rs", &["vike-data"]),
    // `crates/vike-ops/tests/venues/store_kind_gate/shape.rs` reads the three declared `sec-…` commit keys out
    // of their producer.
    ("crates/vike-backfill/src/sec_edgar/store.rs", &["vike-data"]),
    ("crates/vike-backfill/src/tardis/ingest.rs", &["vike-data"]),
    ("crates/vike-backfill/src/text_scores.rs", &["vike-data"]),
    ("crates/vike-backfill/src/user_bars.rs", &["vike-data"]),
    ("crates/vike-backfill/src/venues/binance_archive.rs", &["vike-data"]),
    ("crates/vike-backfill/src/venues/binance_archive/klines.rs", &["vike-data"]),
    // Binance's option-market archive lanes (`binance-eohsummary:…`, `binance-bvolindex:…`), read the same way.
    ("crates/vike-backfill/src/venues/binance_archive/options/summary.rs", &["vike-data"]),
    ("crates/vike-backfill/src/venues/binance_archive/options/volatility_index.rs", &["vike-data"]),
    ("crates/vike-backfill/src/venues/dukascopy.rs", &["vike-data"]),
    ("crates/vike-backfill/src/venues/dukascopy/archive.rs", &["vike-data"]),
    ("crates/vike-backfill/src/vike_archive.rs", &["vike-data"]),
    ("crates/vike-backfill/src/vikedata/panel.rs", &["vike-data"]),
    ("crates/vike-backfill/src/vikedata_backfill_cli.rs", &["vike-config", "vike-data"]),
    ("crates/vike-backtesthub/src/backtest_cli/args.rs", &["vike-buildinfo"]),
    ("crates/vike-backtesthub/src/backtest_cli/run_record.rs", &["vike-backtest"]),
    ("crates/vike-backtesthub/src/backtest_cli/serve.rs", &["vike-config"]),
    ("crates/vike-backtesthub/src/bin/cheap_np_askgate/main.rs", &["vike-buildinfo"]),
    ("crates/vike-backtesthub/src/bin/cheap_np_depth.rs", &["vike-buildinfo"]),
    ("crates/vike-backtesthub/src/study_cli.rs", &["vike-buildinfo"]),
    // `vike-backtest`'s profile schema names it as the evidence file of the Studio strategy refusals
    // (`crates/vike-backtest/src/run/profile_surface/refusal_sites.rs`).
    ("crates/vike-backtesthub/src/studio_run/strategy.rs", &["vike-backtest"]),
    ("crates/vike-backtest/src/search/optimize.rs", &["vike-config"]),
    ("crates/vike-backtest/src/search/paramscan.rs", &["vike-config"]),
    // `compare/`'s strategy file: `vike_direct` reads its header as a door reads a file's (`FILE_TEXT`).
    ("crates/vike-bench/compare/strategies/trend/sma_10_50_long_short.rs", &[]),
    // `config.optional_writes_min_free_mib`'s consumption row (`crates/vike-config/src/consumed/table.rs`) finds
    // its needle in the one free-space floor (REVIEW-LIVE-MONEY H1).
    ("crates/vike-boot/src/disk_floor.rs", &["vike-config"]),
    // `flags.fence_required`'s consumption row finds its needle in the boot's fence step (row 1.3).
    ("crates/vike-boot/src/fence.rs", &["vike-config"]),
    ("crates/vike-catalog/examples/history_reference.rs", &["vike-datahub"]),
    ("crates/vike-catalog/src/history/render.rs", &["vike-datahub"]),
    ("crates/vike-catalog/src/provider.rs", &["vike-gatewayhub-client"]),
    ("crates/vike-catalog/src/session.rs", &[]),
    ("crates/vike-catalog/src/tab.rs", &["vike-gatewayhub-client"]),
    ("crates/vike-trader/src/boot.rs", &["vike-boot"]),
    // The door's rows' consumption rows (`crates/vike-config/src/consumed/table.rs`) find their needles in the
    // local pass's mint (row 10.3).
    ("crates/vike-trader/src/cmd/access/pass.rs", &["vike-config"]),
    ("crates/vike-trader/src/cmd/args.rs", &["vike-buildinfo"]),
    ("crates/vike-trader/src/cmd/config/check.rs", &["vike-boot"]),
    ("crates/vike-trader/src/cmd/secrets.rs", &["vike-mcp"]),
    ("crates/vike-trader/src/cmd/secrets/account.rs", &["vike-mcp"]),
    ("crates/vike-trader/src/cmd/secrets/delete.rs", &["vike-mcp"]),
    ("crates/vike-trader/src/cmd/secrets/set.rs", &["vike-mcp"]),
    ("crates/vike-client/src/hubkeys.rs", &["vike-mcp"]),
    ("crates/vike-client/src/order_gate.rs", &["vike-config"]),
    ("crates/vike-client/src/resolved.rs", &["vike-config"]),
    ("crates/vike-config/tests/policy_is_consumed.rs", &["vike-trader"]),
    ("crates/vike-tradehub-core/src/bin/replay_journal.rs", &["vike-buildinfo"]),
    // `vike_config::PRE_TRADE_CEILINGS`'s `mount_leverage_max` row finds its enforcement needle here.
    ("crates/vike-core/src/runtime/cold/broker_drain.rs", &["vike-config"]),
    ("crates/vike-data-manager/src/inventory/filter.rs", &["vike-app-core"]),
    ("crates/vike-data-manager/src/inventory/grid.rs", &["vike-app-core"]),
    ("crates/vike-data-manager/src/inventory/list.rs", &["vike-app-core"]),
    ("crates/vike-data-manager/src/inventory/mod.rs", &["vike-app-core"]),
    ("crates/vike-data-manager/src/inventory/partial_days.rs", &["vike-app-core"]),
    ("crates/vike-data-manager/src/inventory/table.rs", &["vike-app-core"]),
    ("crates/vike-data-manager/src/polymarket_proxy.rs", &["vike-app-core"]),
    // `crates/vike-backtest/src/run/profile_surface.rs`'s `profile_tables` names it as the file of
    // `[data] file_format` (`CsvBarsFormatWords`), whose field docs `profile.json` publishes.
    ("crates/vike-data/src/csv_bars/format_words.rs", &["vike-backtest"]),
    ("crates/vike-data/src/delivery.rs", &["vike-market-stream"]),
    ("crates/vike-data/src/demo.rs", &["vike-trader", "vike-datahub", "vike-store"]),
    ("crates/vike-data/src/source.rs", &["vike-gatewayhub-client"]),
    ("crates/vike-data/src/store/hist.rs", &["vike-backfill"]),
    ("crates/vike-datahub/src/datahub_cli.rs", &["vike-config"]),
    ("crates/vike-datahub/src/datahub_cli/boot.rs", &["vike-config"]),
    ("crates/vike-datahub/src/datahub_cli/lanes.rs", &["vike-config"]),
    ("crates/vike-datahub/src/datahub_cli/recording.rs", &["vike-config"]),
    ("crates/vike-datahub/src/execution_stream/sink.rs", &["vike-data"]),
    ("crates/vike-datahub/src/recording.rs", &["vike-data"]),
    // `crates/vike-ops/tests/venues/store_kind_gate/shape.rs` reads PM-2's two declared `token-facts:` commit keys
    // out of their producer.
    ("crates/vike-datahub/src/recording/token_facts.rs", &["vike-data"]),
    // The same gate reads the market-rules writer's declared `market-rules-recorded:` key out of its producer.
    ("crates/vike-datahub/src/recording/token_rules.rs", &["vike-data"]),
    // The same gate reads the text recorder's declared `text:` commit key out of its producer.
    ("crates/vike-datahub/src/tool_feeds/record.rs", &["vike-data"]),
    ("crates/vike-desktop/src/app_methods.rs", &["vike-config"]),
    ("crates/vike-desktop/src/main.rs", &["vike-config"]),
    ("crates/vike-docs/src/bin/docs_data.rs", &["vike-buildinfo"]),
    ("crates/vike-risk/src/gate.rs", &["vike-config"]),
    ("crates/vike-risk/src/lib.rs", &["vike-config"]),
    // `vike-backtest`'s profile schema names it as the evidence file of the cost params' refusals
    // (`crates/vike-backtest/src/run/profile_surface/refusal_sites.rs`).
    ("crates/vike-fills/src/costs.rs", &["vike-backtest"]),
    ("crates/vike-gatewayhub-client/src/trade/recon.rs", &["vike-bridge-core"]),
    ("crates/vike-gatewayhub/src/gatewayhub_cli.rs", &["vike-config"]),
    ("crates/vike-gatewayhub/src/gatewayhub_cli/vars.rs", &["vike-boot"]),
    // `vike_config::CONSUMPTION`'s four gatewayhub flag rows find their needles in `adapter_flags`, the one
    // line per field that copies `vike_config::Flags` into `AdapterFlags` (decision 0095's B5 amendment).
    ("crates/vike-gatewayhub/src/trade/adapters/contract.rs", &["vike-config"]),
    ("crates/vike-gatewayhub/src/trade/adapters/refreshed.rs", &[]),
    ("crates/vike-gatewayhub/src/trade/lane.rs", &[]),
    // `crates/vike-mcp/src/tests/credential_fence.rs`'s `the_cli_keyring_cannot_present_the_admin_scope`
    // reads the one home of the admin-key constructor (`HubKeys::with_admin`).
    ("crates/vike-hub-protocol/src/auth.rs", &["vike-mcp"]),
    // vike-tactics' language reference holds its `INDICATORS` rows to `IndicatorLine`'s methods, its `KNOBS` rows to
    // the params reads (`crates/vike-model/src/params.rs`) and its `LOW_LEVEL` rows to `Strategy`'s hooks and
    // `OrderBroker`'s order verbs (`crates/vike-model/src/strategy/mod.rs`), by their text
    // (`crates/vike-tactics/src/reference_tests.rs`).
    ("crates/vike-indicators/src/strategy_kit.rs", &["vike-tactics"]),
    // `crates/vike-rust-strategy/tests/sdk_adapter.rs`'s `reorder_bar` (decision 0296's step 6): a synthetic older
    // SDK copies this file with `Bar`'s fields reordered, so its text is the test's input. vike-tactics' language
    // reference holds its `BAR` rows to the struct's fields (`crates/vike-tactics/src/reference_tests.rs`).
    ("crates/vike-marketdata/src/bar.rs", &["vike-rust-strategy", "vike-tactics"]),
    // `crates/vike-indicators/tests/parity/variance_fold_gate.rs` classifies the squared-deviation folds of the
    // `vike-math` formulas the indicator cores call (decision 0294), reading their text.
    ("crates/vike-math/src/powers.rs", &["vike-indicators"]),
    ("crates/vike-math/src/regression.rs", &["vike-indicators"]),
    ("crates/vike-math/src/rolling.rs", &["vike-indicators"]),
    ("crates/vike-math/src/stationarity_tests.rs", &["vike-indicators"]),
    ("crates/vike-math/src/time_series.rs", &["vike-indicators"]),
    ("crates/vike-mcp/src/config.rs", &["vike-buildinfo"]),
    ("crates/vike-mcp/src/lib.rs", &["vike-buildinfo"]),
    // `crates/vike-gatewayhub-client/tests/wire_tag_fixtures.rs`'s `CREDENTIAL_SOURCE`: the wire-tag gate reads
    // `CredentialPresence`'s variant names out of their one home in vike-model, below every hub client (B1.26).
    ("crates/vike-model/src/accounts/credential_presence.rs", &["vike-gatewayhub-client"]),
    // `crates/vike-backtest/src/run/profile_surface.rs`'s `profile_tables` names them as the files of `[exchange]`,
    // its child tables and `[exchange.in_bar]`, whose field docs `profile.json` publishes; the engine-config gate
    // (`crates/vike-backtest/tests/engine_cfg_reaches_the_engine.rs`'s `SECTIONS`) reads `[exchange]`'s fields there.
    ("crates/vike-model/src/exchange/in_bar.rs", &["vike-backtest"]),
    ("crates/vike-model/src/exchange/profile.rs", &["vike-backtest"]),
    ("crates/vike-model/src/money/commissions.rs", &["vike-gatewayhub-client"]),
    // `crates/vike-backtest/src/run/profile_surface.rs`'s `profile_rosters` names it as the file of
    // `account.margin_mode`'s roster, whose words `profile.json` publishes.
    ("crates/vike-model/src/money/margin_mode.rs", &["vike-backtest"]),
    ("crates/vike-model/src/orders/cancel.rs", &["vike-gatewayhub-client"]),
    // `crates/vike-datahub-client/tests/execution_stream_wire.rs`'s `OWNERSHIP_SOURCE`: the wire-enum gate reads
    // `ExecutionOwnership`'s variants where the model declares them, since the wire carries the model's enum (B2.08).
    ("crates/vike-model/src/orders/execution_report.rs", &["vike-datahub-client"]),
    // `crates/vike-config/tests/ceilings_are_distinct.rs`'s `DENIAL_CATALOG_FILE`: the ceilings roster reads each
    // `RefusalOrderDenial` variant's word out of the refusal catalog (refusal step 2).
    ("crates/vike-model/src/orders/refusals.rs", &["vike-config"]),
    ("crates/vike-model/src/params.rs", &["vike-tactics"]),
    ("crates/vike-model/src/risk/grid.rs", &["vike-gatewayhub-client"]),
    // `crates/vike-config/src/ceilings.rs`'s `PRE_TRADE_CEILINGS` names it as the file of the `[risk]` rows.
    ("crates/vike-model/src/risk/profile.rs", &["vike-config"]),
    // `crates/vike-backtest/src/run/profile_surface.rs`'s `profile_rosters` names it as the file of
    // `data.kind`'s roster, whose docs `profile.json` publishes.
    ("crates/vike-model/src/run_request/replay.rs", &["vike-backtest"]),
    ("crates/vike-model/src/stream/label.rs", &["vike-market-stream"]),
    // vike-core's facts KATs (`crates/vike-core/src/runtime/broker/tests/in_bar_facts.rs`'s
    // `the_strategy_wrapper_forwards_every_strategy_method`) hold `StrategyInBarFacts` to the trait's methods, and
    // vike-backtest's (`crates/vike-backtest/src/run/core_route/warmup_floor_tests.rs`'s
    // `the_floor_wrapper_forwards_every_strategy_method`) its `StrategyWarmupFloor`.
    ("crates/vike-model/src/strategy/mod.rs", &["vike-backtest", "vike-core", "vike-tactics"]),
    // Its own `WALL_CLOCK_READERS` test reads the file it sits in (B1.23).
    ("crates/vike-model/src/time/clock.rs", &[]),
    ("crates/vike-model/src/venues/declaration.rs", &["vike-gatewayhub-client"]),
    ("crates/vike-model/src/venues/mod.rs", &["vike-tradehub-core"]),
    // The build cache keys a strategy file's build by the source the builder reads (BUILD-CACHE's `SOURCE_HASH`).
    // vike-tactics' language reference holds its file-entry rows to the names `exports` is asked about.
    ("crates/vike-strategy-builder/src/render.rs", &["vike-rust-strategy", "vike-tactics"]),
    ("crates/vike-tradehub-core/src/budget.rs", &["vike-config"]),
    ("crates/vike-tradehub-core/src/engine.rs", &["vike-config"]),
    ("crates/vike-tradehub-core/src/engine/assemble.rs", &["vike-config"]),
    ("crates/vike-tradehub-core/src/lib.rs", &["vike-config"]),
    ("crates/vike-tradehub-core/src/policy.rs", &["vike-config"]),
    ("crates/vike-config/src/settings/rows/bridges.rs", &["vike-aster"]),
    ("crates/vike-paths/src/state_path.rs", &["vike-boot"]),
    ("crates/vike-paths/src/state_path/project_dirs.rs", &["vike-boot"]),
    ("crates/vike-paths/src/state_path/project_root.rs", &["vike-boot"]),
    ("crates/vike-recorder/src/assembled.rs", &["vike-data"]),
    ("crates/vike-secrets/src/store_locator.rs", &["vike-boot", "vike-bridge-core"]),
    // `crates/vike-backtest/src/run/profile_surface.rs`'s `profile_tables` names it as the file of
    // `[risk.margin_call]`, whose field docs `profile.json` publishes.
    ("crates/vike-simulator/src/engine/sim_broker/knobs.rs", &["vike-backtest"]),
    ("crates/vike-store/src/live_rec/writer.rs", &["vike-data"]),
    // `vike-strategy-builder`'s `tests/build_jail.rs` `include_str!`s it (the normal-strategy build
    // proof), as `vike-rust-strategy`'s own `tests/equivalence.rs` already does within its crate.
    (
        "crates/vike-rust-strategy/tests/fixtures/equivalence/ma_cross.rs",
        &["vike-strategy-builder"],
    ),
    ("crates/vike-telegram/src/telegram_cli.rs", &["vike-config"]),
    ("crates/vike-tradehub-client/src/tradehub_handle/exchange.rs", &["vike-mcp"]),
    ("crates/vike-tradehub-client/src/wire.rs", &["vike-mcp"]),
    ("crates/vike-tradehub/src/hot_reload.rs", &["vike-boot"]),
    ("crates/vike-tradehub/src/reconcile_config.rs", &["vike-config"]),
    ("crates/vike-tradehub/src/server/control/notional.rs", &["vike-config"]),
    ("crates/vike-tradehub/src/tradehub_cli.rs", &["vike-config"]),
    ("crates/vike-tradehub/src/tradehub_cli/args.rs", &["vike-buildinfo"]),
    ("crates/vike-tradehub/src/tradehub_cli/banner.rs", &["vike-config"]),
    ("crates/vike-tradehub/src/tradehub_cli/live_runtime.rs", &["vike-config"]),
    ("crates/vike-tradehub/src/tradehub_cli/settings.rs", &["vike-config"]),
    ("crates/vike-tradehub/src/venue_arming/deadman.rs", &["vike-config"]),
    ("crates/vike-tradehub/src/venue_arming/mount_budget.rs", &["vike-config"]),
    ("crates/vike-backend/src/main.rs", &["vike-buildinfo"]),
];

/// The derive that writes a source's DOC COMMENTS into data a dependent reads: `schemars` turns every `///` of a
/// `JsonSchema` type into a `description`. A comment-only edit of a `.rs` file naming it still drops its owner's walk
/// (decision 0139), and puts [`DOC_DATA_READERS`] into the test LANE (decision 0139's reopening clause: the reader that
/// missed it is planned, not the whole walk back). PR #4757 changed one field doc in
/// `crates/vike-model/src/instrument/record.rs`, the plan ran vike-model alone, and `main` went red at
/// `crates/vike-accesshub/src/ws_schema_tests.rs`'s `the_committed_schema_is_the_render`. Matched as text, so a mere
/// mention plans the readers too (doubt is code).
pub const DOC_DATA_DERIVE: &str = "JsonSchema";

/// The crates that render a schema (`schemars::schema_for!`), so a doc comment of a [`DOC_DATA_DERIVE`] type can change
/// what their tests compare. `xtask/tests/ci_plan_gate/comment_only_sources.rs`'s
/// `the_doc_data_readers_are_every_crate_that_renders_a_schema` holds it equal to the tree.
pub const DOC_DATA_READERS: &[&str] =
    &["vike-accesshub", "vike-backtest", "vike-datahub-client", "vike-mcp"];
