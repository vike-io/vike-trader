//! `backtest <sweep.toml>` — the ARTIFACT a parameter search leaves behind, `backtest trials <id>`
//! which reads it, and `--resume <id>` which continues it.
//!
//! Stage 5 of `docs/superpowers/specs/2026-09-12-backtest-cli-surface-design.md` (§6.4, §13b).
//! Before it, the sweep branch of `crates/vike-backtesthub/src/backtest_cli.rs`'s `run` returned
//! `ExitCode::SUCCESS` one statement before the clock read that mints a run id — so a grid, euler,
//! TPE or genetic search, the runs that cost hundreds of backtests and carry a seed and a budget,
//! wrote nothing at all. That was documented behaviour, not an oversight, which is why every test
//! here asserts a FILE or a stderr COUNT rather than an exit code: every search below exits 0 with
//! and without the feature.
//!
//! ⚠ **The store is EMPTY on purpose in all but one test**, exactly as
//! `crates/vike-backtesthub/tests/engine_cli/optimizer_cli.rs` leaves it: every method still runs its whole loop,
//! and the ledger still records one line per evaluation, which is the mechanics under test. The
//! exception is `a_resume_after_the_stores_contents_moved_is_refused_and_names_the_data`, which
//! seeds the demo tape BETWEEN a search and its resume precisely because the thing under test
//! there is the store's contents CHANGING — and an empty store that stays empty cannot exhibit it.
//! A test that needs a SINGLE run to succeed seeds the tape too: a single run over a store holding no
//! bar of its series is refused (`profile.data.series.no_bars_in_window`).
//!
//! ⚠ **Every project serves its store through a real, key-less datahub** (`tests/support/
//! local_datahub.rs`), started once per [`Project`] and dialled by every run in it: the binary
//! refuses `--store DIR` since the owner closed the local READ door on 2026-09-25 (decision 0084).
//! ONE hub per project is load-bearing rather than tidy — the search identity records the hub's
//! ADDRESS as the run's store, so a resume that dialled a second hub would be refused for a store
//! that did not change. The seed still WRITES the directory directly; writers keep `--store`.
//!
//! ⚠ **No test here asserts that a point FAILS**, and that is a correction rather than caution.
//! `optimizer_cli.rs`'s doc says an unseeded store makes every point carry an `error`; MEASURED on
//! the the CI box lane, these points instead complete as zero-trade backtests and carry a report. Both
//! are legitimate answers from a store with nothing in it, and the ledger's contract is the same
//! under either — `a_search_leaves_a_parent_run_with_a_ledger` asserts EXACTLY ONE of
//! `metrics`/`error`, which is `ParamscanRow`'s own never-both rule carried into the document.
//!
//! ⚠ **Every project is a `tests/support/engine.rs` `Scratch`**: a `tempfile` directory carrying a
//! `settings/` marker, which the CHILD runs in (`Command::current_dir`, never
//! `std::env::set_current_dir` in the test process — which is also what lets this file be a module
//! of the `engine_cli` group binary, per `crates/vike-backtest/CLAUDE.md`'s grouping rule) and which
//! is also named to it through
//! `VIKE_USER_DATA_DIR` and `VIKE_SETTINGS_DIR`. ⚠ This paragraph used to say the runs directory
//! "cannot be redirected with `VIKE_USER_DATA_DIR` alone", and that stopped being true when
//! `persist_run`'s declared residual closed: the override now wins over the walk outright. Both are
//! pinned anyway, for the reason that module's doc gives — the walk resolves more than the runs
//! directory, and a marker does not outrank a checkout's `[workspace]` manifest above it. That
//! helper is shared since 2026-09-26, when `optimizer_cli.rs` was found spawning the engine
//! unpinned and saving its runs into the checkout;
//! [`every_engine_spawn_goes_through_the_scratch_helper`] is what keeps a third file from doing the
//! same.
//!
//! ⚠ **The fixture's search section is `[sweep]`, and it stays that way ON PURPOSE now.** It was
//! written before the rename landed (this paragraph used to say so, and said the rename "has NOT
//! landed" — it has: `run::profile`'s field is `paramscan`). Keeping the OLD spelling here is
//! what exercises `#[serde(default, alias = "sweep")]`, which that field's doc calls permanent and
//! whose removal would be a breaking change to every profile ever written. `ProfileBacktest`
//! carries `#[serde(deny_unknown_fields)]`, so if the alias were ever dropped every test in this
//! file would fail at once with a message naming the section — which is exactly the warning this
//! fixture is worth.
//!
//! It spawns the `backtesthub` bin (`CARGO_BIN_EXE_backtesthub`) — it used to be
//! behind `#![cfg(feature = "datafusion-store")]` while the bin carried `required-features`, a gate that died with the feature.
//! With the gate gone it is plain, so it is a module of the `engine_cli` group binary
//! (`tests/engine_cli.rs`), which compiles the two shared helpers once.

use std::path::{Path, PathBuf};
use std::process::Output;

use vike_model::{DataProvider, SeriesOrigin};

use crate::{engine, local_datahub};

/// A search profile with a three-point grid — the smallest space in which ranking, a ledger and a
/// resume all mean something. Copied in shape from `optimizer_cli.rs`'s `PARAMSCAN_PROFILE`.
///
/// ⚠ The SECTION is spelled `[sweep]` — the permanent ALIAS, deliberately; see this file's
/// module doc. `[paramscan]` is the name the binary now PRINTS.
const PARAMSCAN_PROFILE: &str = r#"
name = "stage5-fixture"

[data]
venue = "synthetic"
symbols = ["BTCUSDT"]
kind = "bar"
interval = "1h"
from = "2025-01-01T00"
to = "2025-07-01T00"

[account]
initial_capital = 10000.0

[strategy]
file = "trend/buy_hold.rhai"
[strategy.params]
size = { order_units = 1.0 }
symbol = "BTCUSDT"

[paramscan]
size.order_units = [1.0, 2.0, 3.0]
"#;

/// The exact text Task 4's single-run fixture removes, so a `replace` that matched nothing is a
/// test failure rather than a silently-still-a-search profile.
const SWEEP_SECTION: &str = "[paramscan]\nsize.order_units = [1.0, 2.0, 3.0]\n";

/// A scratch PROJECT (`tests/support/engine.rs`'s `Scratch::project`, so the runs directory
/// resolves inside it), a profile, a store path that starts out unseeded (one test seeds it on
/// purpose — see the module doc), and the datahub serving that store, whose address every run in the
/// project dials.
struct Project {
    scratch: engine::Scratch,
    hub: String,
}

impl Project {
    fn new() -> Self {
        let scratch = engine::Scratch::project();
        std::fs::write(scratch.path().join("sweep.toml"), PARAMSCAN_PROFILE).expect("the profile");
        let hub = local_datahub::serve(&scratch.path().join("store"));
        Project { scratch, hub }
    }

    fn path(&self) -> &Path {
        self.scratch.path()
    }

    /// Every run directory under `user_data/runs`, sorted — the listing a Studio Research tab would
    /// build, and what a flood would show up in.
    fn run_dirs(&self) -> Vec<PathBuf> {
        self.scratch.run_dirs()
    }

    /// The ONE run directory, asserting there is exactly one.
    fn only_run(&self) -> PathBuf {
        let dirs = self.run_dirs();
        assert_eq!(dirs.len(), 1, "exactly one run directory, got {dirs:?}");
        dirs.into_iter().next().expect("one")
    }

    fn only_run_id(&self) -> String {
        self.only_run().file_name().expect("a directory name").to_string_lossy().into_owned()
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_via(&self.hub, args)
    }

    /// [`Project::run`], dialling `hub` rather than this project's own — for the one test whose
    /// subject is two processes reading ONE shared store.
    fn run_via(&self, hub: &str, args: &[&str]) -> Output {
        self.scratch.dial(hub);
        self.scratch
            .engine()
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("run backtest {args:?}: {e}"))
    }

    fn search(&self, extra: &[&str]) -> Output {
        let mut args = vec!["sweep.toml"];
        args.extend_from_slice(extra);
        self.run(&args)
    }
}

fn stderr_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

fn stdout_of(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// The JSON document at `path`, `<run's address>/<name>`: one of the run's documents (`vike_runs::read_document`) or a
/// file it keeps (`vike_runs::read_run_file`, the search's `search.json`).
fn read_json(path: &Path) -> serde_json::Value {
    let (dir, name) = (path.parent().expect("a run"), path.file_name().expect("a name"));
    let name = name.to_str().expect("a plain name");
    let read = if vike_runs::RUN_DOCUMENTS.contains(&name) {
        vike_runs::read_document(dir, name)
    } else {
        vike_runs::read_run_file(dir, name)
    };
    let text = read.unwrap_or_else(|e| panic!("read {path:?}: {e}"));
    serde_json::from_slice(&text).unwrap_or_else(|e| panic!("parse {path:?}: {e}"))
}

/// The text of the file `name` the run at `dir` keeps (`vike_runs::read_run_file`).
fn run_file(dir: &Path, name: &str) -> String {
    let bytes =
        vike_runs::read_run_file(dir, name).unwrap_or_else(|e| panic!("{dir:?}'s {name}: {e}"));
    String::from_utf8(bytes).expect("text")
}

/// The run in `dir`'s `report.json`, made from its sections (`vike_runs::read_document`).
fn report_json(dir: &Path) -> serde_json::Value {
    let text = vike_runs::read_document(dir, vike_runs::REPORT_FILE)
        .unwrap_or_else(|e| panic!("read {dir:?}'s report: {e}"));
    serde_json::from_slice(&text).unwrap_or_else(|e| panic!("parse {dir:?}'s report: {e}"))
}

fn ledger_lines(dir: &Path) -> Vec<serde_json::Value> {
    run_file(dir, "trials.jsonl")
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("a ledger line"))
        .collect()
}

// ───────────────────────────────────────────────────── §13b: the artifact

/// §13b, end to end: a search that wrote NOTHING now leaves a parent run holding its header, its ledger, its report
/// and its manifest.
#[test]
fn a_search_leaves_a_parent_run_with_a_ledger() {
    let proj = Project::new();
    let out = proj.search(&[]);
    let stderr = stderr_of(&out);
    assert!(out.status.success(), "a search still exits 0; stderr: {stderr:?}");

    let dir = proj.only_run();
    for file in ["search.json", "trials.jsonl"] {
        assert!(vike_runs::read_run_file(&dir, file).is_ok(), "{file} must be kept by {dir:?}");
    }
    assert!(vike_runs::read_manifest(&dir).is_ok(), "and it finished");
    assert!(vike_runs::read_document(&dir, vike_runs::REPORT_FILE).is_ok(), "and its report reads");
    assert!(
        stderr.contains("search saved to") && stderr.contains(&dir.display().to_string()),
        "…and the operator is TOLD where, on stderr so --json stdout stays a document: {stderr:?}"
    );

    let manifest = read_json(&dir.join("manifest.json"));
    assert_eq!(manifest["kind"], "search", "a search is its own kind, not a backtest");
    assert_eq!(manifest["produced_by"], "backtesthub");
    assert_eq!(
        manifest["detail"]["trials"]["file"], "trials.jsonl",
        "the manifest names the ledger so a reader never has to know the constant"
    );
    assert_eq!(
        manifest["detail"]["search"]["optimizer"], "grid",
        "…and what a LISTING needs to render a search row without opening the ledger"
    );
    // The runs list (decision 0331): a search over its profile's slice, no curve (no row keeps one) and no units (no
    // job ran it). Its numbers are its best row's, absent when that row failed over this unseeded store.
    let filter = vike_runs::RunFilter::default();
    let list = vike_runs::list_runs(&proj.scratch.runs_root(), &filter, Default::default(), 0, 10);
    let row = list.expect("the runs list").runs.remove(0);
    assert_eq!(row.run_kind, Some(vike_runs::RunKind::Paramscan));
    let series = vike_runs::RunDataSeries { venue: "synthetic".into(), symbol: "BTCUSDT".into() };
    assert_eq!(row.listing.series, [series]);
    assert_eq!(row.listing.interval_ms, Some(3_600_000));
    assert_eq!(
        (row.listing.from_ms, row.listing.to_ms),
        (Some(1_735_689_600_000), Some(1_751_328_000_000))
    );
    assert_eq!((row.listing.units, row.listing.figures.curve.len()), (None, 0));

    let ledger = run_file(&dir, "trials.jsonl");
    assert_eq!(ledger.lines().count(), 3, "one line per grid point: {ledger:?}");
    let first: serde_json::Value = serde_json::from_str(ledger.lines().next().unwrap()).unwrap();
    assert_eq!(first["n"], 0, "n is the 0-based EVALUATION index");
    assert!(first["overrides"].is_array(), "…and it records WHAT was tried: {first}");
    // ⚠ The invariant is EXACTLY ONE of the two, which is `ParamscanRow`'s own rule ("either its
    // TradingResults (success) or the stringified HarnessError (failure) — never both") carried
    // into the ledger. This deliberately does NOT assert which: over an unseeded store a point runs
    // a zero-trade backtest on THIS box and fails outright on one whose store layer refuses an
    // absent series, and the mechanics under test are the same either way. An earlier draft
    // asserted the failing branch, and it was wrong here.
    assert_ne!(
        first["metrics"].is_object(),
        first["error"].is_string(),
        "exactly one of metrics/error, never both and never neither: {first}"
    );
    // ⚠ Asserted on the KEY SET, not with `first["score"]`. `serde_json`'s `Index<&str>` answers
    // `Null` for a MISSING key, so `first["score"].is_null()` passes on a record that dropped the
    // field entirely — the one thing this line claims to guard is the one thing that spelling
    // cannot see.
    let keys = first.as_object().expect("a ledger line is a JSON object");
    for key in ["n", "overrides", "score", "metrics", "error"] {
        assert!(keys.contains_key(key), "every ledger line carries `{key}`: {first}");
    }
    assert!(
        keys["score"].is_null() || keys["score"].is_number(),
        "…and `score` is a number or `null` for UNRANKABLE: {first}"
    );
}

/// ⚠ **A SEARCH RUN ADDRESSES ITS INPUTS, and until the `series_facts` merge it could not.**
///
/// A search's `manifest.json` carried `fingerprint: null` and a pid-form run id, so
/// `vike-trader runs diff` could attribute nothing about a search and `runs gate` could find no
/// comparable baseline for one — the two most expensive runs this engine produces were the two
/// nothing could be compared against. The cause was arithmetic rather than principle:
/// `collect_data_fingerprint` asked the store for coverage and for commit keys separately and each
/// call parsed the same manifest, which a search about to run hundreds of backtests would not pay.
/// `vike_store::HistoryStoreDataFusion::series_facts` answers both from ONE parse — the parse the search was
/// already spending on its resume witness — so the address now costs it nothing new.
///
/// This asserts BOTH places the address lands: the manifest field and the run id, which is what a
/// human and a selector each read. It also asserts the RECORD under `detail.data.fingerprint`,
/// because the address is a hash and a hash alone tells an investigator nothing about which series
/// moved.
#[test]
fn a_search_run_carries_an_input_address_in_its_manifest_and_in_its_directory_name() {
    let proj = Project::new();
    let out = proj.search(&[]);
    assert!(out.status.success(), "a search still exits 0; stderr: {}", stderr_of(&out));

    let dir = proj.only_run();
    let manifest = read_json(&dir.join("manifest.json"));
    let addr = manifest["fingerprint"]
        .as_str()
        .unwrap_or_else(|| panic!("a search run must carry an input address: {manifest}"))
        .to_string();
    assert_eq!(
        addr.len(),
        64,
        "lowercase hex SHA-256, as `input_fingerprint` renders it: {addr:?}"
    );
    assert!(
        addr.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "…and nothing but lowercase hex: {addr:?}"
    );

    // ⚠ The ID half, which is what makes the change visible to a person and to a selector.
    // `vike_runs::run_id_at` takes the first `ID_FINGERPRINT_LEN` ASCII-alphanumeric
    // characters of the address, and every character of a hex digest qualifies — so the id's middle
    // segment IS that prefix. The pid form this replaces could never contain it.
    let id = proj.only_run_id();
    assert!(
        id.contains(&addr[..16]),
        "the run id must carry the address, not the pid: id {id:?}, address {addr:?}"
    );

    // The RECORD beside the ADDRESS. `run_detail_data` nests it under `data`, and it names every
    // series the profile resolved to — one `bar` series here, which the empty store does not hold.
    // The replay kind's word, `vike_model`'s `ReplayKind::word`, byte for byte what manifests on disk hold.
    assert_eq!(manifest["detail"]["data"]["kind"], "bar", "{manifest}");
    let record = &manifest["detail"]["data"]["fingerprint"];
    assert!(
        record["series"].is_array(),
        "the manifest carries the data RECORD, not only the hash of it: {manifest}"
    );
    assert_eq!(
        record["series"].as_array().map(Vec::len),
        Some(1),
        "the fixture's bar profile resolves to exactly one series: {record}"
    );
}

/// ⚠ **The address must be a function of the INPUTS, and this is the pair of assertions that makes
/// that falsifiable.** Either half alone passes on a broken implementation: "two searches agree"
/// passes on a CONSTANT, and "a moved store disagrees" passes on a per-run nonce. Together they
/// pin the property — same inputs, same address; different data, different address.
///
/// ⚠ The two projects are separate temp directories with separate store paths, and they must STILL
/// agree. `run_fingerprint::DataFingerprint::canonical` deliberately excludes the store PATH (a
/// baseline that a move to another box orphans is not a baseline), so two boxes running one profile
/// over equivalent data address the same. A test that shared one directory would prove none of it.
#[test]
fn two_searches_over_the_same_inputs_address_the_same_and_a_moved_store_does_not() {
    fn address_of(proj: &Project) -> String {
        let out = proj.search(&[]);
        assert!(out.status.success(), "a search exits 0; stderr: {}", stderr_of(&out));
        read_json(&proj.only_run().join("manifest.json"))["fingerprint"]
            .as_str()
            .expect("an input address")
            .to_string()
    }

    // ⚠ Each project searches EXACTLY ONCE. `Project::only_run` asserts there is one run directory,
    // so calling `address_of` twice on one project would fail on the count rather than on the
    // address — a failure that says nothing about what this test claims.
    let a = Project::new();
    let unseeded = address_of(&a);
    let b = Project::new();
    assert_eq!(
        unseeded,
        address_of(&b),
        "one profile over one (empty) data slice is one address, whatever directory it ran in"
    );

    // …and now MOVE the data under a third project. The demo tape holds the very series this
    // profile resolves to, so the slice goes from ABSENT to held — the same state change
    // `a_resume_after_the_stores_contents_moved_is_refused_and_names_the_data` drives the witness
    // with.
    let c = Project::new();
    local_datahub::seed_demo(&c.path().join("store"));
    assert_ne!(
        address_of(&c),
        unseeded,
        "a search over a store that HOLDS the slice must not address the same as one over a store \
         that does not — an address that cannot move is not an address"
    );
}

/// ⚠ The row that makes the layout decision falsifiable: 3 trials must be 1 run directory, not 4.
/// Sibling directories named `<id>#<n>` would have put one row per trial into
/// `crates/vike-study-runner/src/listing.rs`'s `list_runs`, which enumerates every folder in the
/// runs root and knows nothing about parenthood.
#[test]
fn trials_are_lines_in_one_directory_not_directories_of_their_own() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    assert_eq!(proj.run_dirs().len(), 1, "three trials, ONE run: {:?}", proj.run_dirs());
    assert!(
        vike_runs::read_run_file(&proj.run_dirs()[0], "trials.jsonl").is_ok(),
        "and no run per trial either — the ledger is a FILE of the one run"
    );
}

/// `--keep-trials none` keeps the parent and drops the ledger. The parent still records what the
/// search SPENT, so "this search kept no trials" is an answer rather than an absence.
#[test]
fn keep_trials_none_writes_the_parent_and_no_ledger() {
    let proj = Project::new();
    assert!(proj.search(&["--keep-trials", "none"]).status.success());

    let dir = proj.only_run();
    assert!(vike_runs::read_run_file(&dir, "trials.jsonl").is_err(), "no ledger");
    assert!(vike_runs::read_manifest(&dir).is_ok(), "…but the run is still recorded");

    let report = report_json(&dir);
    assert_eq!(report["keep_trials"], "none");
    assert_eq!(report["evaluated"], 3, "…and it still says what the search cost");
    assert_eq!(report["trials"].as_array().map(|a| a.len()), Some(0));
}

/// ⚠ PERSISTENCE CHANGES NO OUTPUT — asserted against a search that persists NOTHING AT ALL.
///
/// ⚠ **This test used to compare `--json` against `--json --keep-trials none`, and that comparison
/// was weaker than its own name.** Both of those mint a parent, write a `search.json` and drive the
/// evaluator through `TrialRecorder`; they differ only in whether a ledger file is appended. So it
/// proved the two PERSISTENCE MODES agree, which is not the claim. The second run here is in a
/// scratch with NO project marker, where `open_search_run` fails, no parent is minted, no document
/// is written and the recorder holds no ledger path — the closest reachable thing to the
/// pre-stage-5 binary, and the strongest comparison available from outside the process.
///
/// ⚠ Both runs name the SAME ABSOLUTE store, so a failure string naming the store path cannot make
/// them differ for a reason that has nothing to do with persistence. The profile is spelled
/// identically (`sweep.toml`, relative) in both.
///
/// The remaining half — that the recorder itself is TRANSPARENT, handing the inner evaluator the
/// original batch verbatim — is `search::trials`'s
/// `an_empty_cache_passes_the_batch_through_unchanged`, which can see the inner call and this
/// cannot.
#[test]
fn the_shipped_json_report_is_unchanged_by_persistence() {
    let shared = tempfile::tempdir().expect("a shared store");
    // ONE hub over the shared store, dialled by BOTH runs — the store they read must be the same one.
    let hub = local_datahub::serve(&shared.path().join("store"));

    let persisting = Project::new();
    let with = persisting.run_via(&hub, &["sweep.toml", "--json"]);

    // No `user_data/` a run can be written under: nothing is minted, nothing is written, no ledger
    // path reaches the recorder.
    let bare = engine::Scratch::outside_any_project();
    std::fs::write(bare.path().join("sweep.toml"), PARAMSCAN_PROFILE).expect("the profile");
    bare.dial(&hub);
    let without = bare.engine().args(["sweep.toml", "--json"]).output().expect("run backtest");

    assert!(with.status.success() && without.status.success());
    assert!(!persisting.run_dirs().is_empty(), "the first run DID persist — precondition");
    assert!(
        stderr_of(&without).contains("search NOT saved"),
        "…and the second persisted nothing at all — precondition: {:?}",
        stderr_of(&without)
    );
    assert_eq!(
        stdout_of(&with),
        stdout_of(&without),
        "the search's own document must not depend on whether anything was saved"
    );
    let doc: serde_json::Value = serde_json::from_str(&stdout_of(&with)).expect("valid JSON");
    assert!(doc["rows"].is_array() && doc["rank_by"].is_string(), "still a ParamscanReport: {doc}");
}

/// The identity `--resume` compares is written BEFORE the search, which is the only reason an
/// interrupted run has one at all — `manifest.json` is written LAST as the completion marker.
#[test]
fn the_search_header_records_the_identity_the_resume_will_check() {
    let proj = Project::new();
    assert!(proj.search(&["--optimizer", "tpe", "--trials", "4", "--seed", "9"]).status.success());

    let header = read_json(&proj.only_run().join("search.json"));
    assert_eq!(header["identity"]["method"], "tpe");
    assert_eq!(header["identity"]["seed"], 9);
    assert_eq!(header["identity"]["budget"], 4);
    assert_eq!(header["identity"]["rank_by"], "sharpe", "the default rank label is recorded too");
    assert_eq!(header["keep_trials"], "scalars");
    assert!(header["schema"].is_number(), "a schema version shipped WITH the document, not after");
    let hash = header["identity"]["profile_fnv1a64"].as_str().expect("a profile hash");
    assert_eq!(hash.len(), 16, "FNV-1a 64 as hex: {hash}");
    assert_ne!(hash, "unreadable", "the profile was readable, so it was read");

    // ⚠ The DATA witness is part of the identity, not just the store path. A search over an unseeded
    // store witnesses its series as ABSENT — which is a real state, and the one a later seed or
    // backfill moves away from.
    let identity = header["identity"].as_object().expect("an identity object");
    let data = identity["store_data"].as_str().expect("a data witness");
    assert_ne!(data, "unreadable", "the store was listable, so it was witnessed");
    assert!(
        data.contains("bar synthetic BTCUSDT") && data.contains("absent"),
        "one line per resolved series, saying what the store held: {data:?}"
    );
    assert!(
        identity.contains_key("build"),
        "the BINARY is part of the identity — null from the standalone engine, which is its own \
         declared residual, but the KEY is always written: {identity:?}"
    );
    // The store is the DATAHUB the run read through, named by its address — not a path, which the
    // search identity recorded (unopened, on a wire run) until the local READ door closed.
    let store = identity["store"].as_str().expect("a store");
    assert_eq!(
        store,
        format!("the datahub at {}", proj.hub),
        "the identity names the datahub this project's runs dialled: {store:?}"
    );
}

/// A search that cannot persist still SEARCHES, and says why on stderr. Persisting is additive.
#[test]
fn a_search_outside_a_project_still_runs_and_names_the_failure() {
    // A scratch whose project has no `user_data/` a run can be written under.
    let dir = engine::Scratch::outside_any_project();
    std::fs::write(dir.path().join("sweep.toml"), PARAMSCAN_PROFILE).expect("the profile");
    let hub = local_datahub::serve(&dir.path().join("store"));
    dir.dial(&hub);
    let out = dir.engine().args(["sweep.toml"]).output().expect("run backtest");

    assert!(out.status.success(), "a filesystem that cannot take a run must not fail the search");
    let stderr = stderr_of(&out);
    assert!(
        stderr.contains("search NOT saved"),
        "and it is NAMED rather than swallowed: {stderr:?}"
    );
    assert!(
        !stdout_of(&out).is_empty(),
        "…while the numbers the search computed still reach stdout"
    );
}

// ───────────────────────────────────────────────────── `backtest trials <id>`

/// The verb reads the ARTIFACT: no store, no profile, no network. `--store` is not even passed.
#[test]
fn trials_reads_a_finished_search_with_no_store() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    let id = proj.only_run_id();

    let out = proj.run(&["trials", &id]);
    let stdout = stdout_of(&out);
    assert!(out.status.success(), "exit 0; stderr: {}", stderr_of(&out));
    assert!(stdout.contains(&id), "the table names the search it read: {stdout:?}");
    assert!(stdout.contains("grid"), "…and the method: {stdout:?}");
    for addr in ["#0", "#1", "#2"] {
        assert!(stdout.contains(addr), "one row per trial, addressed {addr}: {stdout:?}");
    }
}

/// `--json` is a DOCUMENT — the same `TrialLedgerDocument` the run persisted, so a consumer that reads
/// `report.json` and one that pipes this verb see one schema.
#[test]
fn trials_json_is_the_same_document_the_run_persisted() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();

    let out = proj.run(&["trials", &id, "--json"]);
    assert!(out.status.success());
    let printed: serde_json::Value = serde_json::from_str(&stdout_of(&out)).expect("valid JSON");
    let stored = report_json(&dir);

    assert_eq!(printed["schema"], stored["schema"]);
    assert_eq!(printed["run_id"], stored["run_id"]);
    assert_eq!(printed["identity"], stored["identity"]);
    assert_eq!(printed["evaluated"], stored["evaluated"]);
    assert_eq!(
        printed["trials"].as_array().map(|a| a.len()),
        stored["trials"].as_array().map(|a| a.len())
    );
}

/// `--top N` truncates and `--sort` reorders — and the ARRAY ORDER is the rank, so no `rank` key is
/// invented.
#[test]
fn trials_top_and_sort_shape_the_answer() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    let id = proj.only_run_id();

    let out = proj.run(&["trials", &id, "--json", "--top", "2"]);
    let doc: serde_json::Value = serde_json::from_str(&stdout_of(&out)).expect("valid JSON");
    assert_eq!(doc["trials"].as_array().unwrap().len(), 2, "--top truncates");
    assert_eq!(
        doc["evaluated"], 3,
        "…and the COUNTS still describe the whole search, not the page"
    );

    let out = proj.run(&["trials", &id, "--json", "--sort", "n"]);
    let doc: serde_json::Value = serde_json::from_str(&stdout_of(&out)).expect("valid JSON");
    let ns: Vec<i64> =
        doc["trials"].as_array().unwrap().iter().map(|t| t["n"].as_i64().unwrap()).collect();
    assert_eq!(ns, vec![0, 1, 2], "--sort n is the ledger's own order");

    let out = proj.run(&["trials", &id, "--sort", "nonsense"]);
    assert_eq!(out.status.code(), Some(2), "an unknown sort field is a usage refusal");
    let stderr = stderr_of(&out);
    assert!(stderr.contains("nonsense") && stderr.contains("score"), "names both: {stderr:?}");
}

/// The selector grammar is ONE implementation and it is not this verb's to invent, so a prefix or
/// an `@last` is refused by NAME rather than half-supported.
#[test]
fn trials_refuses_a_selector_it_does_not_own() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());

    for spelling in ["@last", "1756"] {
        let out = proj.run(&["trials", spelling]);
        assert_eq!(out.status.code(), Some(2), "{spelling} is refused");
        let stderr = stderr_of(&out);
        assert!(stderr.contains(spelling), "echoes what was typed: {stderr:?}");
        assert!(
            stderr.contains("full run id"),
            "…and says what this verb takes rather than failing on an open: {stderr:?}"
        );
    }

    let out = proj.run(&["trials", "1756000000-1-0"]);
    assert_eq!(out.status.code(), Some(2), "a well-formed id that does not exist is also a 2");
    assert!(
        stderr_of(&out).contains("1756000000-1-0"),
        "naming the id, because that is the thing the operator can check"
    );
}

/// A run that is not a SEARCH is refused by name — `backtest trials` over a single backtest would
/// otherwise report an empty table, which reads as "the search found nothing".
#[test]
fn trials_refuses_a_run_that_is_not_a_search() {
    let proj = Project::new();
    // ⚠ The literal must match `PARAMSCAN_PROFILE`'s section BYTE FOR BYTE. A `replace` that matched
    // nothing would leave a SEARCH profile here and this test would then be asserting about the
    // wrong kind of run while still passing its exit-code check, so the replacement is VERIFIED.
    let single = PARAMSCAN_PROFILE.replace(SWEEP_SECTION, "");
    assert!(
        !single.contains("[paramscan]") && single.len() < PARAMSCAN_PROFILE.len(),
        "the grid must actually be removed — this test is about a run that is NOT a search"
    );
    std::fs::write(proj.path().join("single.toml"), single).expect("a single-run profile");
    // A single run over a store holding no bar of its series is refused: it reads the demo tape.
    local_datahub::seed_demo(&proj.path().join("store"));
    assert!(proj.run(&["single.toml"]).status.success());

    let id = proj.only_run_id();
    let out = proj.run(&["trials", &id]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = stderr_of(&out);
    // ⚠ The QUOTED kinds, not the bare words. Every diagnostic this binary prints is prefixed
    // `backtest: `, so `contains("backtest")` passes whatever kind was found — it cannot fail for
    // the reason it claims. The message renders both kinds with `{:?}`, so the quotes are what make
    // these two assertions about the KINDS rather than about the prefix.
    assert!(
        stderr.contains("is a \"backtest\" run"),
        "names the kind it FOUND, in the message's own rendering: {stderr:?}"
    );
    assert!(stderr.contains("not a \"search\""), "…and the kind it NEEDS: {stderr:?}");
}

/// `--export-params` closes the loop: the winning trial's overrides, as a TOML fragment a profile
/// can take.
#[test]
fn export_params_writes_the_winning_overrides_as_toml() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    let id = proj.only_run_id();
    let out_path = proj.path().join("best.toml");

    let out = proj.run(&["trials", &id, "--export-params", out_path.to_str().unwrap()]);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));

    let text = std::fs::read_to_string(&out_path).expect("the fragment");
    assert!(text.contains("[strategy.params]"), "the table a profile merges: {text:?}");
    assert!(text.contains("size.order_units = "), "the swept key, its winning value: {text:?}");
    assert!(text.contains(&id), "…and a provenance comment naming the search: {text:?}");
    assert!(
        toml::from_str::<toml::Value>(&text).is_ok(),
        "and it PARSES as TOML — a fragment that does not is a paste that fails later: {text:?}"
    );
}

// ───────────────────────────────────────────────────── `--resume`

/// Keep the first `k` lines of a run's ledger and drop the rest, plus its report and manifest — a
/// hand-made INTERRUPTED search. Killing a real one mid-flight is not reproducible in a test, and
/// the thing under test is what resume does with what the run kept.
fn truncate_ledger(dir: &Path, k: usize) {
    let text = run_file(dir, "trials.jsonl");
    let kept: Vec<String> = text.lines().take(k).map(str::to_string).collect();
    interrupted(dir, &kept);
}

/// The run at `dir` made an INTERRUPTED search keeping `lines` as its ledger: removed, and minted again under its id
/// (its second and its address), its header and `lines` written back, no report and no manifest — the manifest is
/// the completion marker, and an interrupted run has none.
fn interrupted(dir: &Path, lines: &[String]) {
    let (root, id) = (dir.parent().expect("a runs database"), dir.file_name().expect("an id"));
    let id = id.to_str().expect("a plain id");
    let header = vike_runs::read_run_file(dir, "search.json").expect("the header");
    vike_runs::remove_run(root, id).expect("the finished run removed");
    let (second, rest) = id.split_once('-').expect("<second>-<address>-<seq>");
    let (address, _) = rest.rsplit_once('-').expect("<second>-<address>-<seq>");
    let second = second.parse().expect("its second");
    let again = vike_runs::create_run_dir(root, second, Some(address)).expect("minted again");
    assert_eq!(again.run_id, id, "the same id, minted again");
    vike_runs::write_run_file(dir, "search.json", &header).expect("the header");
    let mut ledger = lines.join("\n");
    ledger.push('\n');
    vike_runs::append_run_file(dir, "trials.jsonl", ledger.as_bytes()).expect("the ledger");
}

/// THE deliverable: an interrupted search picks up where it stopped, and the ledger it ends with is
/// the one it would have had.
#[test]
fn resume_evaluates_only_what_the_ledger_is_missing() {
    let proj = Project::new();
    assert!(proj.search(&["--optimizer", "tpe", "--trials", "5", "--seed", "3"]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();
    let full: Vec<String> = ledger_lines(&dir).iter().map(|l| l["overrides"].to_string()).collect();
    assert_eq!(full.len(), 5);

    truncate_ledger(&dir, 2);

    let out = proj.search(&["--optimizer", "tpe", "--trials", "5", "--seed", "3", "--resume", &id]);
    let stderr = stderr_of(&out);
    assert!(out.status.success(), "stderr: {stderr:?}");
    assert!(
        stderr.contains("resumed") && stderr.contains("2 reused") && stderr.contains("3 evaluated"),
        "the counts are REPORTED — without them the assertions below would pass on a binary that \
         ignored --resume entirely: {stderr:?}"
    );

    assert_eq!(proj.run_dirs().len(), 1, "a resume CONTINUES the run, it does not mint a second");
    let after: Vec<String> =
        ledger_lines(&dir).iter().map(|l| l["overrides"].to_string()).collect();
    assert_eq!(
        after, full,
        "the resumed ledger holds the same candidates in the same order as the uninterrupted one — \
         the searcher is seed-deterministic and the warm cache fed it the original scores"
    );
    let ns: Vec<i64> = ledger_lines(&dir).iter().map(|l| l["n"].as_i64().unwrap()).collect();
    assert_eq!(ns, vec![0, 1, 2, 3, 4], "and n stayed the EVALUATION index across the seam");
}

/// The negative control that makes the test above falsifiable: a ledger whose candidates do not
/// match reuses NOTHING, and says so.
#[test]
fn a_ledger_whose_candidates_do_not_match_reuses_nothing() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();

    // Same identity, different candidates — only the overrides are rewritten.
    let rewritten: Vec<String> = ledger_lines(&dir)
        .into_iter()
        .map(|mut l| {
            l["overrides"] = serde_json::json!([["size", 99.0]]);
            l.to_string()
        })
        .collect();
    interrupted(&dir, &rewritten);

    let out = proj.search(&["--resume", &id]);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let stderr = stderr_of(&out);
    assert!(
        stderr.contains("0 reused") && stderr.contains("3 evaluated"),
        "reuse is keyed on the CANDIDATE, not on the line count: {stderr:?}"
    );
}

/// A resume whose inputs differ is REFUSED and names which one — reusing a score computed for a
/// different profile, store, method, seed or budget would be a wrong answer, silently.
#[test]
fn resume_refuses_a_search_that_is_not_the_same_search() {
    let proj = Project::new();
    assert!(proj.search(&["--optimizer", "tpe", "--trials", "4", "--seed", "1"]).status.success());
    let id = proj.only_run_id();

    let out = proj.search(&["--optimizer", "tpe", "--trials", "4", "--seed", "2", "--resume", &id]);
    assert_eq!(out.status.code(), Some(2), "a different seed is a refusal, not a fresh search");
    let stderr = stderr_of(&out);
    assert!(stderr.contains("seed"), "names the field that differs: {stderr:?}");
    assert!(stderr.contains('1') && stderr.contains('2'), "and both values: {stderr:?}");

    // …and the profile itself.
    let mut text = std::fs::read_to_string(proj.path().join("sweep.toml")).unwrap();
    text.push_str("\n# an edit\n");
    std::fs::write(proj.path().join("sweep.toml"), text).unwrap();
    let out = proj.search(&["--optimizer", "tpe", "--trials", "4", "--seed", "1", "--resume", &id]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_of(&out).contains("profile"), "an edited profile is named: {}", stderr_of(&out));
}

/// A resume prints the LEDGER rather than the sweep report, because a reused row has no
/// `TradingResults` to render and `ParamscanReport`'s Display would print it as `FAILED`.
#[test]
fn a_resumed_run_prints_the_trials_document() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();
    truncate_ledger(&dir, 1);

    let out = proj.search(&["--resume", &id, "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_of(&out));
    let doc: serde_json::Value = serde_json::from_str(&stdout_of(&out)).expect("valid JSON");
    assert!(doc["trials"].is_array(), "a TrialLedgerDocument: {doc}");
    assert!(doc["rank_by"].is_null(), "…and NOT a ParamscanReport, whose top-level key that is");
    assert_eq!(doc["reused"], 1);
    assert_eq!(doc["trials"].as_array().unwrap().len(), 3, "the WHOLE search, not this leg of it");
}

/// A resume against a run that kept no trials is refused by name — there is nothing to resume, and
/// silently re-running the whole search is not what was asked for.
#[test]
fn resume_refuses_a_search_that_kept_no_trials() {
    let proj = Project::new();
    assert!(proj.search(&["--keep-trials", "none"]).status.success());
    let id = proj.only_run_id();

    let out = proj.search(&["--resume", &id]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = stderr_of(&out);
    assert!(stderr.contains("keep-trials"), "names the reason: {stderr:?}");
    assert!(stderr.contains(&id), "and the run: {stderr:?}");
}

/// ⚠ **THE REVERT-PROOF for the data witness, end to end.** Drop `store_data` from
/// `SearchIdentity` or from `differences()` and this test goes red: the resume below would SUCCEED
/// and reuse three scores computed when the store held nothing, against a store that now holds a
/// real tape.
///
/// The store is changed the cheap, decisive way — the search runs against an EMPTY store, then
/// the demo tape the profile's own `synthetic/BTCUSDT/1h` series names is written into it,
/// then the resume is attempted. Same profile bytes, same store PATH, same method, same seed, same
/// budget; only what the store HELD moved. That is the coordinator's backfill scenario with the two
/// states swapped, and it needs no store internals and no second dataset.
#[test]
fn a_resume_after_the_stores_contents_moved_is_refused_and_names_the_data() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();
    truncate_ledger(&dir, 1);

    // The store's CONTENTS move; its path does not.
    let seeded = local_datahub::seed_demo(&proj.path().join("store"));
    assert!(seeded > 0, "precondition: the demo tape was written");

    let out = proj.search(&["--resume", &id]);
    let stderr = stderr_of(&out);
    assert_eq!(
        out.status.code(),
        Some(2),
        "a resume over data that MOVED must be refused, not resolved; stderr: {stderr:?}"
    );
    assert!(
        stderr.contains("data:"),
        "…and the refusal must NAME the data, because 'the search changed' sends an operator to \
         the wrong knob: {stderr:?}"
    );
    assert!(
        stderr.contains("MOVED"),
        "the message says what happened rather than only that something differs: {stderr:?}"
    );
    assert!(
        !stderr.contains("store:"),
        "the store PATH did not change — naming it would be a second, false cause: {stderr:?}"
    );
    assert_eq!(
        ledger_lines(&dir).len(),
        1,
        "nothing was appended: the refusal happens before a single candidate is evaluated"
    );
}

/// …and the other half of the same gate: an UNCHANGED store still resumes. Without this,
/// `a_resume_after_the_stores_contents_moved_is_refused_and_names_the_data` would also pass on a
/// build whose data witness refused EVERYTHING, which would make `--resume` useless rather than
/// sound.
#[test]
fn an_unchanged_store_still_resumes() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();
    truncate_ledger(&dir, 1);

    let out = proj.search(&["--resume", &id]);
    let stderr = stderr_of(&out);
    assert!(out.status.success(), "an unchanged store is not a difference; stderr: {stderr:?}");
    assert!(stderr.contains("1 reused"), "…and the cached trial was reused: {stderr:?}");
}

/// [`Project::new`] with its profile rewritten by `edit`, for a test about a key the shared fixture
/// does not set.
fn project_with(edit: impl FnOnce(&str) -> String) -> Project {
    let proj = Project::new();
    let profile = edit(PARAMSCAN_PROFILE);
    assert_ne!(profile, PARAMSCAN_PROFILE, "the fixture's text moved");
    std::fs::write(proj.path().join("sweep.toml"), profile).expect("the profile");
    proj
}

/// The profile with `run.attach_funding` on, so the run also reads the funding history.
fn with_funding(toml: &str) -> String {
    toml.replace(
        "initial_capital = 10000.0\n",
        "initial_capital = 10000.0\n\n[run]\nattach_funding = true\n",
    )
}

/// A resume over data the run read and the witness did not name is what the two tests below stop:
/// the scores ranked together are computed on two different inputs, with no error and no field a
/// reader could tell it from afterwards.
fn assert_resume_is_refused_over_moved_data(proj: &Project, dir: &Path, id: &str) {
    let out = proj.search(&["--resume", id]);
    let stderr = stderr_of(&out);
    assert_eq!(out.status.code(), Some(2), "must be refused, not resolved; stderr: {stderr:?}");
    assert!(stderr.contains("data:") && stderr.contains("MOVED"), "names the data: {stderr:?}");
    assert_eq!(ledger_lines(dir).len(), 1, "nothing was evaluated before the refusal");
}

#[test]
fn a_resume_after_a_funding_backfill_is_refused_and_names_the_data() {
    let proj = project_with(with_funding);
    assert!(proj.search(&[]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();
    truncate_ledger(&dir, 1);

    let store = proj.path().join("store");
    local_datahub::write_funding(
        &store,
        SeriesOrigin::Data(DataProvider::Synthetic),
        "BTCUSDT",
        0.0001,
        "backfill-1",
    );

    assert_resume_is_refused_over_moved_data(&proj, &dir, &id);
}

#[test]
fn a_resume_after_the_winners_file_was_corrected_is_refused_and_names_the_data() {
    let proj = project_with(|toml| {
        format!(
            "{toml}\n[exchange.resolution]\nkind = \"binary_outcome\"\npath = \"winners.csv\"\n"
        )
    });
    let winners = proj.path().join("winners.csv");
    std::fs::write(&winners, "slug,winning_index\nbtc-updown-5m-1735689600,0\n").unwrap();
    assert!(proj.search(&[]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();
    truncate_ledger(&dir, 1);

    std::fs::write(&winners, "slug,winning_index\nbtc-updown-5m-1735689600,1\n").unwrap();

    assert_resume_is_refused_over_moved_data(&proj, &dir, &id);
}

/// …and the other half: the same input, unchanged, still resumes. Without this the two above would
/// pass on a witness that refused everything once the key was set.
#[test]
fn an_unchanged_funding_history_and_winners_file_still_resume() {
    let proj = project_with(|toml| {
        format!(
            "{}\n[exchange.resolution]\nkind = \"binary_outcome\"\npath = \"winners.csv\"\n",
            with_funding(toml)
        )
    });
    std::fs::write(proj.path().join("winners.csv"), "slug,winning_index\n").unwrap();
    let store = proj.path().join("store");
    local_datahub::write_funding(
        &store,
        SeriesOrigin::Data(DataProvider::Synthetic),
        "BTCUSDT",
        0.0001,
        "backfill-1",
    );
    assert!(proj.search(&[]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();
    truncate_ledger(&dir, 1);

    let out = proj.search(&["--resume", &id]);
    let stderr = stderr_of(&out);
    assert!(out.status.success(), "nothing moved; stderr: {stderr:?}");
    assert!(stderr.contains("1 reused"), "…and the cached trial was reused: {stderr:?}");
}

/// **A resume that dials a DIFFERENT datahub is refused and names the store**, although both hold the
/// same nothing: the address is the provenance a search records, the one store identity left once
/// `--archive` is gone, and two addresses are two stores.
#[test]
fn resume_refuses_a_search_recorded_against_another_datahub() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();
    truncate_ledger(&dir, 1);

    let elsewhere = tempfile::tempdir().expect("a second store's directory");
    let other = local_datahub::serve(&elsewhere.path().join("store"));
    let out = proj.run_via(&other, &["sweep.toml", "--resume", &id]);
    let stderr = stderr_of(&out);
    assert_eq!(out.status.code(), Some(2), "stderr: {stderr:?}");
    assert!(stderr.contains("store:"), "names the field that differs: {stderr:?}");
    assert!(stderr.contains(&proj.hub) && stderr.contains(&other), "and both: {stderr:?}");
    assert_eq!(ledger_lines(&dir).len(), 1, "the refusal comes before any candidate is evaluated");
}

/// **A search an `--archive` run recorded is refused, never resumed over a datahub.** Such a run wrote
/// its archive's path as the store and could not witness its data, so `SearchIdentity::differences`
/// had no way to prove it unchanged even before the flag was deleted: dropping the flag loses no
/// resume that ever worked. The header is rewritten by hand to what that run left on disk.
#[test]
fn resume_refuses_a_search_recorded_from_an_archive() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();
    truncate_ledger(&dir, 1);

    let mut header = read_json(&dir.join("search.json"));
    header["identity"]["store"] = serde_json::json!("/downloads/archive-days");
    header["identity"]["store_data"] = serde_json::json!("unreadable");
    vike_runs::write_run_file(&dir, "search.json", header.to_string().as_bytes())
        .expect("the rewritten header");

    let out = proj.search(&["--resume", &id]);
    let stderr = stderr_of(&out);
    assert_eq!(out.status.code(), Some(2), "stderr: {stderr:?}");
    assert!(stderr.contains("store:"), "the recorded path is named: {stderr:?}");
    assert!(stderr.contains("data:"), "and the data nobody could witness: {stderr:?}");
    assert_eq!(ledger_lines(&dir).len(), 1, "the refusal comes before any candidate is evaluated");
}

/// ⚠ `--resume` with `--keep-trials none` REFUSED BY NAME, before any I/O. The combination would
/// overwrite the resumed run's `search.json` to say it kept no ledger while `trials.jsonl` sat
/// intact beside it — after which every later `--resume` of that id is refused for a reason that is
/// not true, and the only stated remedy is re-running the whole search.
#[test]
fn resume_with_keep_trials_none_is_refused_and_the_artifact_survives() {
    let proj = Project::new();
    assert!(proj.search(&[]).status.success());
    let dir = proj.only_run();
    let id = proj.only_run_id();
    let header_before = run_file(&dir, "search.json");

    let out = proj.search(&["--resume", &id, "--keep-trials", "none"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = stderr_of(&out);
    assert!(
        stderr.contains("--resume") && stderr.contains("--keep-trials"),
        "names both: {stderr:?}"
    );

    assert_eq!(
        run_file(&dir, "search.json"),
        header_before,
        "⚠ THE DAMAGE THIS PREVENTS: the header must be byte-identical. A rewritten one saying \
         `keep_trials: none` makes every later --resume of this id refuse with a reason that is false"
    );
    assert_eq!(ledger_lines(&dir).len(), 3, "and the ledger is untouched");

    // …and the artifact is still resumable, which is the property the refusal exists to protect.
    truncate_ledger(&dir, 1);
    let after = proj.search(&["--resume", &id]);
    assert!(after.status.success(), "stderr: {}", stderr_of(&after));
    assert!(stderr_of(&after).contains("1 reused"), "{}", stderr_of(&after));
}

/// A resume naming a run that does not exist is a usage refusal that names it — never a fresh
/// search under a new id, which would look like success and quietly redo the work.
#[test]
fn resume_refuses_an_id_that_names_nothing() {
    let proj = Project::new();
    let out = proj.search(&["--resume", "1756000000-1-0"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_of(&out).contains("1756000000-1-0"));
    assert!(proj.run_dirs().is_empty(), "…and nothing was minted");
}

// ───────────────────────────────────────────────────── where a test's runs land

/// ⚠ **Every spawn of the engine in this crate's tests goes through `tests/support/engine.rs`** —
/// the one spelling that runs the child in a scratch project, so the runs it saves never land in the
/// checkout. `optimizer_cli.rs` spawned it bare until 2026-09-26 and had filled every lane checkout
/// with its runs; the pin existed in THIS file the whole time and simply was not shared.
///
/// A TEXT gate, over every `.rs` file under this crate's `tests/`: a line of CODE naming the engine
/// binary's `CARGO_BIN_EXE_` variable anywhere but the helper fails it. Comment lines are skipped,
/// because several module docs explain the feature gate by quoting that very `env!` — prose about
/// a spawn is not a spawn. The needle is assembled with `concat!` so this file's own source never
/// carries it whole.
///
/// ⚠ The helper MUST carry it, and that is asserted: a scan that finds no spelling anywhere passes
/// on a tree where the token was renamed out from under it, which is a gate looking for nothing.
#[test]
fn every_engine_spawn_goes_through_the_scratch_helper() {
    const NEEDLE: &str = concat!("CARGO_BIN_EXE_", "backtesthub");
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let helper = tests.join("support").join("engine.rs");

    let mut helper_spells_it = false;
    let mut offenders: Vec<String> = Vec::new();
    let mut pending = vec![tests.clone()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {dir:?}: {e}")) {
            let path = entry.unwrap_or_else(|e| panic!("list {dir:?}: {e}")).path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
            let spells_it =
                text.lines().any(|l| !l.trim_start().starts_with("//") && l.contains(NEEDLE));
            if path == helper {
                helper_spells_it = spells_it;
            } else if spells_it {
                offenders.push(path.strip_prefix(&tests).unwrap_or(&path).display().to_string());
            }
        }
    }

    assert!(
        helper_spells_it,
        "{} must spawn the engine itself — without that this scan is looking for a token nobody \
         writes, and passes on anything",
        helper.display()
    );
    assert!(
        offenders.is_empty(),
        "these test files spawn the `backtesthub` engine directly instead of through \
         `tests/support/engine.rs`'s `Scratch::engine`: {offenders:?}. A child spawned without it \
         inherits `cargo test`'s working directory, resolves the CHECKOUT as its project and saves \
         every run it finishes into `<checkout>/user_data/runs`. Use the helper (`crate::engine` \
         in the `engine_cli` group, or `#[path = \"support/engine.rs\"] mod engine;` in a binary of \
         its own) and spawn through a `Scratch`."
    );
}
